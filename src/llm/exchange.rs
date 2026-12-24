//! One request to a provider and its reply: what both APIs have in common.
//!
//! The reply is streamed, so that a long one isn't taken for silence. A
//! server that ignores `stream` and answers with one JSON document, or
//! refuses it, works as well.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use reqwest::{RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use tokio::time::Instant;

use super::client::{
    bounded_provider_error, retry_after, sanitize_provider_error, with_retry_notify, AttemptOutcome,
};
use super::sse::SseDecoder;
use super::{ChatReply, Learned, MaxWait, OnEvent, Repeats, StreamEvent};
use crate::error::TranslateError;

/// More reasoning than any model needs, in characters.
const MAX_THOUGHTS: usize = 400_000;
/// More than any reply in one document, in bytes.
const MAX_DOCUMENT: usize = 32 * 1024 * 1024;

/// What differs between the providers.
pub(super) trait Api: Sync {
    fn post(&self, body: Vec<u8>) -> RequestBuilder;

    /// What a reply that is one JSON document says.
    fn document(body: &[u8], status: u16) -> Result<Vec<Event>, TranslateError>;

    /// What one event of a streamed reply says.
    fn events(data: &str) -> Result<Vec<Event>, serde_json::Error>;
}

/// A piece of a reply.
#[derive(Debug)]
pub(super) enum Event {
    Text(String),
    /// Reasoning, by its length.
    Thoughts(usize),
    /// The model says why it won't answer.
    Refusal,
    /// The server says when a reply is finished, and it isn't yet.
    NotYet,
    /// The reply is finished, for this reason.
    Stop(String),
    /// Nothing follows.
    End,
    Usage {
        input: u64,
        output: u64,
    },
    Error {
        /// `overloaded_error`
        kind: String,
        /// An HTTP status, from some gateways.
        code: Option<u16>,
        message: String,
    },
}

/// How long to wait.
#[derive(Debug, Clone, Copy)]
pub(super) struct Patience {
    /// For any sign of life: the user's timeout.
    pub(super) silence: Duration,
    /// For text or reasoning, while only keep-alives arrive.
    pub(super) idle: Duration,
    /// For the end of the stream after a reason that came without text.
    pub(super) after_stop: Duration,
}

impl Patience {
    pub(super) fn new(timeout: Duration) -> Self {
        Self {
            silence: timeout,
            idle: timeout.max(Duration::from_secs(300)),
            after_stop: Duration::from_secs(2),
        }
    }
}

pub(super) struct Call<'a> {
    pub(super) backoffs: &'a [Duration],
    pub(super) patience: Patience,
    pub(super) learned: &'a Learned,
    /// Ask for a streamed reply.
    pub(super) stream: bool,
    pub(super) max_reply_chars: usize,
    pub(super) max_wait: MaxWait,
    pub(super) repeats: Option<&'a Repeats>,
    pub(super) on: OnEvent<'a>,
}

/// Send the request and read its reply. `body`: the request with and
/// without `stream`.
pub(super) async fn exchange<A: Api>(
    api: &A,
    call: &Call<'_>,
    body: impl Fn(bool) -> serde_json::Result<Vec<u8>>,
) -> Result<ChatReply, TranslateError> {
    let serialized = |stream| {
        body(stream).map_err(|e| TranslateError::Provider {
            status: 0,
            message: format!("serialising request: {e}"),
        })
    };
    let bodies = [serialized(false)?, serialized(true)?];
    let waited = AtomicBool::new(false);
    let on_wait = |until| {
        waited.store(true, Ordering::Relaxed);
        (call.on)(StreamEvent::Waiting { until });
    };
    let attempts = AtomicUsize::new(0);
    let again = || {
        if waited.swap(false, Ordering::Relaxed) {
            (call.on)(StreamEvent::Resumed);
        }
        let last = attempts.fetch_add(1, Ordering::Relaxed) == call.backoffs.len();
        attempt(api, call, &bodies, last)
    };
    with_retry_notify(call.backoffs, &on_wait, again).await
}

type Outcome = AttemptOutcome<ChatReply, TranslateError>;

/// `last`: a failure isn't followed by another attempt.
async fn attempt<A: Api>(api: &A, call: &Call<'_>, bodies: &[Vec<u8>; 2], last: bool) -> Outcome {
    // The model has worked on this one, and will on the next.
    let paid = |outcome| match outcome {
        Outcome::Retry(error) if !last && !call.repeats.is_none_or(Repeats::take) => {
            Outcome::Fatal(error)
        }
        outcome => outcome,
    };
    let no_stream = &call.learned.no_stream;
    let mut stream = call.stream && !no_stream.load(Ordering::Relaxed);
    loop {
        let body = bodies[usize::from(stream)].clone();
        let response = match api.post(body).send().await {
            Ok(response) => response,
            Err(error) => return Outcome::Fatal(send_error(&error, call.patience.silence)),
        };
        let status = response.status();
        if status.is_success() {
            if call.stream && !stream {
                no_stream.store(true, Ordering::Relaxed);
            }
            return paid(read::<A>(call, response).await);
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return rate_limited(call, retry_after(response.headers().get("Retry-After")));
        }
        let message = bounded_provider_error(response).await;
        if stream && refuses_stream(status.as_u16(), &message) {
            stream = false;
            continue;
        }
        let outcome = provider_error(status.as_u16(), message);
        // Only the gateway has stopped waiting.
        return match status.as_u16() {
            504 | 524 => paid(outcome),
            _ => outcome,
        };
    }
}

/// Whether the server can't send a reply in pieces. Asking once more is
/// cheap, so a hint is enough.
fn refuses_stream(status: u16, message: &str) -> bool {
    matches!(status, 400 | 404 | 415 | 422 | 501) && message.to_ascii_lowercase().contains("stream")
}

fn provider_error(status: u16, message: String) -> Outcome {
    let error = TranslateError::Provider { status, message };
    match status {
        500.. => Outcome::Retry(error),
        _ => Outcome::Fatal(error),
    }
}

fn rate_limited(call: &Call<'_>, wait: Option<Duration>) -> Outcome {
    match (wait, call.max_wait) {
        (None, _) => Outcome::Fatal(TranslateError::RateLimited),
        (Some(wait), MaxWait::Capped(most)) => {
            Outcome::RetryAfter(wait.min(most), TranslateError::RateLimited)
        }
        (Some(wait), MaxWait::Full(most)) if wait <= most => {
            Outcome::RetryAfter(wait, TranslateError::RateLimited)
        }
        (Some(wait), MaxWait::Full(_)) => {
            let now = std::time::Instant::now();
            let until = now.checked_add(wait).unwrap_or(now);
            (call.on)(StreamEvent::Waiting { until });
            Outcome::Fatal(TranslateError::RateLimited)
        }
    }
}

/// Why nothing came back. Before the connection stands, the server can't
/// be reached; after that it has the text and says nothing or hangs up.
fn send_error(error: &reqwest::Error, timeout: Duration) -> TranslateError {
    match (error.is_timeout(), error.is_connect()) {
        (true, true) => TranslateError::Timeout,
        (true, false) => no_reply(timeout),
        (false, false) if error.is_request() => TranslateError::BrokeOff,
        _ => TranslateError::Network(error.to_string()),
    }
}

fn no_reply(waited: Duration) -> TranslateError {
    TranslateError::NoReply {
        seconds: waited.as_secs().max(1),
    }
}

fn unreadable(status: u16) -> TranslateError {
    TranslateError::Provider {
        status,
        message: "parsing response: not in this provider's format".into(),
    }
}

/// The error doesn't quote the reply, which can hold the user's text.
pub(super) fn parse<T: DeserializeOwned>(body: &[u8], status: u16) -> Result<T, TranslateError> {
    serde_json::from_slice(body).map_err(|_| unreadable(status))
}

/// The body so far.
enum Body {
    /// Only blanks yet.
    Unknown,
    Document(Vec<u8>),
    Events(SseDecoder),
}

impl Body {
    /// Tell by the first character: gateways get the content type wrong.
    fn starting_with(byte: u8) -> Self {
        match byte {
            // data, event, id, retry, or a comment
            b'd' | b'e' | b'i' | b'r' | b':' => Self::Events(SseDecoder::default()),
            _ => Self::Document(Vec::new()),
        }
    }
}

async fn read<A: Api>(call: &Call<'_>, mut response: Response) -> Outcome {
    let status = response.status().as_u16();
    let mut body = Body::Unknown;
    let mut reply = Reply::new(status);
    let mut deadline = Instant::now() + call.patience.idle;
    while !reply.ended {
        if Instant::now() >= deadline {
            break;
        }
        // Waiting is over after the deadline, reading a chunk that is
        // there already isn't.
        let chunk = match tokio::time::timeout_at(deadline, response.chunk()).await {
            Err(_) => break,
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => {
                return at_end::<A>(call, reply, body);
            }
            Ok(Err(_)) if reply.finished() => break,
            Ok(Err(error)) if error.is_timeout() => {
                return Outcome::Fatal(no_reply(call.patience.silence));
            }
            // A partial reply is never a result.
            Ok(Err(_)) => return Outcome::Fatal(TranslateError::BrokeOff),
        };
        let mut chunk = &chunk[..];
        if let Body::Unknown = body {
            chunk = without_blanks(chunk);
            match chunk.first() {
                Some(first) => body = Body::starting_with(*first),
                None => continue,
            }
        }
        let news = match &mut body {
            Body::Unknown => false,
            Body::Document(document) => {
                document.extend_from_slice(chunk);
                if document.len() > MAX_DOCUMENT {
                    return Outcome::Fatal(unreadable(status));
                }
                !chunk.is_empty()
            }
            Body::Events(decoder) => {
                let Ok(events) = decoder.push(chunk) else {
                    return Outcome::Fatal(unreadable(status));
                };
                match reply.take::<A>(events, call) {
                    Ok(news) => news,
                    Err(outcome) => return outcome,
                }
            }
        };
        if reply.is_settled() {
            deadline = *reply
                .leave_at
                .get_or_insert_with(|| Instant::now() + call.patience.after_stop);
        } else if news {
            reply.leave_at = None;
            let wait = if reply.finished() {
                call.patience.silence
            } else {
                call.patience.idle
            };
            deadline = Instant::now() + wait;
        }
    }
    if reply.may_end() {
        let broke_off = !reply.ended;
        reply.finish(broke_off)
    } else if reply.ended {
        Outcome::Fatal(TranslateError::BrokeOff)
    } else {
        Outcome::Fatal(no_reply(call.patience.idle))
    }
}

/// The server has closed the stream.
fn at_end<A: Api>(call: &Call<'_>, mut reply: Reply, body: Body) -> Outcome {
    let mut decoder = match body {
        Body::Unknown => return Outcome::Fatal(unreadable(reply.status)),
        Body::Document(document) => {
            let taken = A::document(&document, reply.status)
                .map_err(Outcome::Fatal)
                .and_then(|events| reply.take_all(events))
                .and_then(|()| reply.within_limits(call));
            return match taken {
                Ok(()) => reply.finish(false),
                Err(outcome) => outcome,
            };
        }
        Body::Events(decoder) => decoder,
    };
    if let Err(outcome) = reply.take::<A>(decoder.finish().into_iter().collect(), call) {
        return outcome;
    }
    if reply.may_end() {
        reply.finish(false)
    } else if reply.any {
        Outcome::Fatal(TranslateError::BrokeOff)
    } else {
        Outcome::Fatal(unreadable(reply.status))
    }
}

/// Without spaces, line ends and the byte order mark in front.
fn without_blanks(bytes: &[u8]) -> &[u8] {
    let blank = |b: &u8| b.is_ascii_whitespace() || [0xef, 0xbb, 0xbf].contains(b);
    let blanks = bytes.iter().take_while(|b| blank(b)).count();
    &bytes[blanks..]
}

/// What the server has said about the end of the reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    /// Nothing. Some servers never give a reason.
    Nothing,
    NotYet,
    /// It is finished.
    Finished {
        /// For a reason that means a complete reply.
        known: bool,
        /// No text came with the reason or after it. Otherwise the server
        /// may give one with every piece, and more can follow.
        last: bool,
    },
}

/// What a reply has brought so far.
struct Reply {
    status: u16,
    text: Option<String>,
    chars: usize,
    thoughts: usize,
    /// Whether the text begins with thoughts.
    think: Think,
    refused: bool,
    /// There was an event.
    any: bool,
    said: Said,
    /// Nothing follows.
    ended: bool,
    /// Don't wait for the end any longer than this.
    leave_at: Option<Instant>,
}

/// Local servers without a parser for it send `<think>…</think>` as text.
/// The templates of some models write the first mark themselves, and the
/// reply has only the second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Think {
    /// Too short to tell.
    Unknown,
    /// Everything up to the second mark is thoughts.
    Open,
    /// The text doesn't begin with the first mark. Everything before the
    /// second one is thoughts if it still comes.
    Silent,
    Done,
}

impl Reply {
    fn new(status: u16) -> Self {
        Self {
            status,
            text: None,
            chars: 0,
            thoughts: 0,
            think: Think::Unknown,
            refused: false,
            any: false,
            said: Said::Nothing,
            ended: false,
            leave_at: None,
        }
    }

    fn finished(&self) -> bool {
        matches!(self.said, Said::Finished { .. })
    }

    /// Nothing that comes now can change the reply.
    fn is_settled(&self) -> bool {
        matches!(self.said, Said::Finished { last: true, .. })
    }

    /// Whether the stream may be over: `[DONE]` alone is enough only from
    /// a server that never gives a reason. From any other it means that
    /// the reply broke off.
    fn may_end(&self) -> bool {
        self.finished() || (self.ended && self.said == Said::Nothing)
    }

    fn length(&self) -> usize {
        self.text.as_ref().map_or(0, String::len)
    }

    /// Whether the events brought text, reasoning or the end, or how the
    /// attempt ends.
    fn take<A: Api>(&mut self, events: Vec<String>, call: &Call<'_>) -> Result<bool, Outcome> {
        let before = (self.chars, self.thoughts, self.said);
        for data in events {
            self.any = true;
            match A::events(&data) {
                Ok(events) => self.take_all(events)?,
                Err(_) if self.is_settled() => {}
                Err(_) => return Err(Outcome::Fatal(unreadable(self.status))),
            }
        }
        self.within_limits(call)?;
        if self.chars > before.0 {
            (call.on)(StreamEvent::Text(self.chars));
        }
        Ok((self.chars, self.thoughts, self.said) != before)
    }

    /// Everything that came at once.
    fn take_all(&mut self, events: Vec<Event>) -> Result<(), Outcome> {
        let before = self.length();
        for event in events {
            self.take_one(event)?;
        }
        if let Said::Finished { last, .. } = &mut self.said {
            if self.text.as_ref().map_or(0, String::len) > before {
                *last = false;
            }
        }
        Ok(())
    }

    fn take_one(&mut self, event: Event) -> Result<(), Outcome> {
        match event {
            Event::Usage { input, output } => {
                tracing::debug!(input, output, "tokens used");
            }
            Event::End => self.ended = true,
            Event::Text(text) => self.add(&text),
            Event::Thoughts(length) => self.thoughts += length,
            Event::Refusal => self.refused = true,
            Event::NotYet => {
                if self.said == Said::Nothing {
                    self.said = Said::NotYet;
                }
            }
            Event::Stop(reason) => {
                let known = match Stop::of(&reason) {
                    Stop::Complete => true,
                    Stop::Unknown => {
                        warn_unknown(&reason);
                        false
                    }
                    Stop::CutOff => return Err(Outcome::Fatal(TranslateError::IncompleteReply)),
                    Stop::Declined => return Err(Outcome::Fatal(TranslateError::Declined)),
                    Stop::Failed => {
                        let message = "the provider stopped in the middle of the reply";
                        return Err(provider_error(503, message.into()));
                    }
                };
                self.said = Said::Finished { known, last: known };
            }
            Event::Error { .. } if self.is_settled() => {}
            Event::Error {
                kind,
                code,
                message,
            } => return Err(event_error(&kind, code, &message)),
        }
        Ok(())
    }

    /// Add to the text. Thoughts in it have their own, higher limit.
    fn add(&mut self, piece: &str) {
        const OPEN: &str = "<think>";
        const CLOSE: &str = "</think>";
        let text = self.text.get_or_insert_default();
        // The mark can have begun in the piece before.
        let mut from = text.len().saturating_sub(CLOSE.len() - 1);
        while !text.is_char_boundary(from) {
            from -= 1;
        }
        text.push_str(piece);
        self.chars += piece.chars().count();
        if self.think == Think::Unknown {
            let start = text.trim_start();
            if start.starts_with(OPEN) {
                self.think = Think::Open;
                from = 0;
            } else if !OPEN.starts_with(start) {
                self.think = Think::Silent;
                from = 0;
            }
        }
        if matches!(self.think, Think::Open | Think::Silent) {
            let close = text[from..].find(CLOSE);
            let answer = match close {
                Some(at) => text[from + at + CLOSE.len()..].chars().count(),
                None if self.think == Think::Open => 0,
                None => return,
            };
            if close.is_some() {
                self.think = Think::Done;
            }
            self.thoughts += self.chars - answer;
            self.chars = answer;
        }
    }

    fn within_limits(&self, call: &Call<'_>) -> Result<(), Outcome> {
        if self.chars > call.max_reply_chars || self.thoughts > MAX_THOUGHTS {
            return Err(Outcome::Fatal(TranslateError::IncompleteReply));
        }
        Ok(())
    }

    /// `broke_off`: nobody said that nothing follows.
    fn finish(self, broke_off: bool) -> Outcome {
        let sure = match self.said {
            Said::Finished { known, last } => known && (last || !broke_off),
            Said::Nothing | Said::NotYet => true,
        };
        Outcome::Fatal(match self.text {
            // The model can change its mind in the middle of the text.
            _ if self.refused => TranslateError::Declined,
            Some(text) if !text.is_empty() => return Outcome::Done(ChatReply { text, sure }),
            None if !self.finished() => TranslateError::Provider {
                status: self.status,
                message: "no text content in response".into(),
            },
            _ => TranslateError::EmptyReply,
        })
    }
}

/// What the reason for the end of a reply means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Complete,
    /// The text is only the start of the answer.
    CutOff,
    Declined,
    /// The server gave up. It may work the next time.
    Failed,
    Unknown,
}

impl Stop {
    /// One list for all servers, since gateways pass on the words of
    /// others, in any spelling: `MAX_TOKENS`, `content_filter: SAFETY`.
    fn of(reason: &str) -> Self {
        const DECLINED: [&str; 11] = [
            "contentfilter",
            "refusal",
            "safety",
            "sensitive",
            "recitation",
            "prohibitedcontent",
            "blocklist",
            "spii",
            "toxic",
            "guardrail",
            "moderation",
        ];
        let letters = reason.chars().filter(|c| c.is_alphanumeric());
        let word: String = letters.flat_map(char::to_lowercase).collect();
        match word.as_str() {
            "stop" | "endturn" | "stopsequence" | "eos" | "eostoken" | "complete" => Self::Complete,
            // The last one stands for a model that repeats itself.
            "length"
            | "maxtokens"
            | "modellength"
            | "modelcontextwindowexceeded"
            | "continuation"
            | "repetition" => Self::CutOff,
            "error"
            | "networkerror"
            | "insufficientsystemresource"
            | "abort"
            | "serverinterrupted" => Self::Failed,
            word if DECLINED.iter().any(|part| word.contains(part)) => Self::Declined,
            _ => Self::Unknown,
        }
    }
}

/// The reason helps to complete the list above. It is logged only if it
/// looks like one.
fn warn_unknown(reason: &str) {
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let name = reason.len() <= 40 && reason.chars().all(is_name);
    let reason = if name { reason } else { "" };
    tracing::warn!(reason, "the provider ended a reply for an unknown reason");
}

/// What the field for the reason says. Some servers fill it in only at the
/// end, others write an empty or a `"null"` one until then.
pub(super) fn stop_event(reason: Option<&str>) -> Event {
    match reason {
        None | Some("" | "null") => Event::NotYet,
        Some(reason) => Event::Stop(reason.into()),
    }
}

/// For fields that only feed the log: anything unexpected in one must not
/// cost the reply.
pub(super) fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// Tells a field that is `null` from one that isn't there.
pub(super) fn present<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

/// An error after the status 200, treated like the status it would have
/// had before the stream began.
fn event_error(kind: &str, code: Option<u16>, message: &str) -> Outcome {
    let known = match kind {
        "invalid_request_error" => 400,
        "authentication_error" => 401,
        "billing_error" => 402,
        "permission_error" => 403,
        "not_found_error" => 404,
        "request_too_large" => 413,
        "rate_limit_error" | "rate_limit_exceeded" | "insufficient_quota" => 429,
        "api_error" | "server_error" | "internal_error" | "internal_server_error" => 500,
        "timeout_error" => 504,
        "overloaded_error" => 529,
        _ => 200,
    };
    let status = code.filter(|code| (400..600).contains(code));
    match status.unwrap_or(known) {
        429 => Outcome::Fatal(TranslateError::RateLimited),
        status => provider_error(status, sanitize_provider_error(message)),
    }
}
