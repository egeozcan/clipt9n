//! One request to a provider and its reply: what both APIs have in common.
//!
//! The reply is streamed, so that a long one isn't taken for silence. A
//! server that ignores `stream` and answers with one JSON document, or
//! refuses it, works as well.

use std::sync::atomic::Ordering;
use std::time::Duration;

use reqwest::{RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use tokio::time::Instant;

use super::client::{
    bounded_provider_error, retry_after, sanitize_provider_error, with_retry_notify, AttemptOutcome,
};
use super::sse::SseDecoder;
use super::{Learned, MaxWait, OnEvent, StreamEvent};
use crate::error::TranslateError;

/// More reasoning than any model needs, in characters.
const MAX_THOUGHTS: usize = 400_000;
/// More than any reply in one document, in bytes.
const MAX_DOCUMENT: usize = 32 * 1024 * 1024;

/// What differs between the providers.
pub(super) trait Api: Sync {
    fn post(&self, body: Vec<u8>) -> RequestBuilder;

    /// The text of a reply that is one JSON document.
    fn document(body: &[u8], status: u16) -> Result<String, TranslateError>;

    /// What one event of a streamed reply says.
    fn events(data: &str) -> Result<Vec<Event>, serde_json::Error>;
}

/// A piece of a streamed reply.
#[derive(Debug)]
pub(super) enum Event {
    Text(String),
    /// Reasoning, by its length.
    Thoughts(usize),
    /// The model says why it won't answer.
    Refusal,
    /// The model has finished, or an error if its text must not be used.
    Stop(Result<(), TranslateError>),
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
    /// For the end of the stream once the reply is complete.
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
    pub(super) on: OnEvent<'a>,
}

/// Send the request and read its reply. `body`: the request with and
/// without `stream`.
pub(super) async fn exchange<A: Api>(
    api: &A,
    call: &Call<'_>,
    body: impl Fn(bool) -> serde_json::Result<Vec<u8>>,
) -> Result<String, TranslateError> {
    let serialized = |stream| {
        body(stream).map_err(|e| TranslateError::Provider {
            status: 0,
            message: format!("serialising request: {e}"),
        })
    };
    let bodies = [serialized(false)?, serialized(true)?];
    let on_wait = |until| (call.on)(StreamEvent::Waiting { until });
    with_retry_notify(call.backoffs, &on_wait, || attempt(api, call, &bodies)).await
}

type Outcome = AttemptOutcome<String, TranslateError>;

async fn attempt<A: Api>(api: &A, call: &Call<'_>, bodies: &[Vec<u8>; 2]) -> Outcome {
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
            return read::<A>(call, response).await;
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return rate_limited(call, retry_after(response.headers().get("Retry-After")));
        }
        let message = bounded_provider_error(response).await;
        let refused = matches!(status.as_u16(), 400 | 422);
        if stream && refused && message.to_ascii_lowercase().contains("stream") {
            stream = false;
            continue;
        }
        return provider_error(status.as_u16(), message);
    }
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
/// be reached; after that it has the text and says nothing.
fn send_error(error: &reqwest::Error, timeout: Duration) -> TranslateError {
    match (error.is_timeout(), error.is_connect()) {
        (true, true) => TranslateError::Timeout,
        (true, false) => no_reply(timeout),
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

/// A partial reply is never a result.
fn cut_off() -> TranslateError {
    TranslateError::Network("connection closed before the reply was complete".into())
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
            Ok(Err(_)) if reply.stopped => break,
            Ok(Err(error)) if error.is_timeout() => {
                return Outcome::Fatal(no_reply(call.patience.silence));
            }
            Ok(Err(_)) => return Outcome::Fatal(cut_off()),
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
        if reply.stopped {
            deadline = *reply
                .leave_at
                .get_or_insert_with(|| Instant::now() + call.patience.after_stop);
        } else if news {
            deadline = Instant::now() + call.patience.idle;
        }
    }
    if reply.stopped || reply.ended {
        reply.finish()
    } else {
        Outcome::Fatal(no_reply(call.patience.idle))
    }
}

/// The server has closed the stream.
fn at_end<A: Api>(call: &Call<'_>, mut reply: Reply, body: Body) -> Outcome {
    let mut decoder = match body {
        Body::Unknown => return Outcome::Fatal(unreadable(reply.status)),
        Body::Document(document) => {
            return match A::document(&document, reply.status) {
                Ok(text) => Outcome::Done(text),
                Err(error) => Outcome::Fatal(error),
            }
        }
        Body::Events(decoder) => decoder,
    };
    if let Err(outcome) = reply.take::<A>(decoder.finish().into_iter().collect(), call) {
        return outcome;
    }
    if reply.stopped || reply.ended {
        reply.finish()
    } else if reply.any {
        Outcome::Fatal(cut_off())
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

/// What a streamed reply has brought so far.
struct Reply {
    status: u16,
    text: Option<String>,
    chars: usize,
    thoughts: usize,
    refused: bool,
    /// There was an event.
    any: bool,
    /// The model has finished.
    stopped: bool,
    /// The stream has, too.
    ended: bool,
    /// Don't wait for its end any longer than this.
    leave_at: Option<Instant>,
}

impl Reply {
    fn new(status: u16) -> Self {
        Self {
            status,
            text: None,
            chars: 0,
            thoughts: 0,
            refused: false,
            any: false,
            stopped: false,
            ended: false,
            leave_at: None,
        }
    }

    /// Whether the events brought text or reasoning, or how the attempt
    /// ends.
    fn take<A: Api>(&mut self, events: Vec<String>, call: &Call<'_>) -> Result<bool, Outcome> {
        let before = (self.chars, self.thoughts);
        for data in events {
            self.any = true;
            let events = match A::events(&data) {
                Ok(events) => events,
                // Nothing after the stop can change the reply.
                Err(_) if self.stopped => continue,
                Err(_) => return Err(Outcome::Fatal(unreadable(self.status))),
            };
            for event in events {
                self.take_one(event)?;
            }
        }
        if self.chars > call.max_reply_chars || self.thoughts > MAX_THOUGHTS {
            return Err(Outcome::Fatal(TranslateError::IncompleteReply));
        }
        if self.chars > before.0 {
            (call.on)(StreamEvent::Text(self.chars));
        }
        Ok((self.chars, self.thoughts) != before)
    }

    fn take_one(&mut self, event: Event) -> Result<(), Outcome> {
        match event {
            Event::Usage { input, output } => {
                tracing::debug!(input, output, "tokens used");
            }
            Event::End => self.ended = true,
            _ if self.stopped => {}
            Event::Text(text) => {
                self.chars += text.chars().count();
                self.text.get_or_insert_default().push_str(&text);
            }
            Event::Thoughts(length) => self.thoughts += length,
            Event::Refusal => self.refused = true,
            Event::Stop(Ok(())) => self.stopped = true,
            Event::Stop(Err(error)) => return Err(Outcome::Fatal(error)),
            Event::Error {
                kind,
                code,
                message,
            } => return Err(event_error(&kind, code, &message)),
        }
        Ok(())
    }

    fn finish(self) -> Outcome {
        match self.text {
            Some(text) if !text.is_empty() || !self.refused => Outcome::Done(text),
            _ if self.refused => Outcome::Fatal(TranslateError::Declined),
            _ => Outcome::Fatal(TranslateError::Provider {
                status: self.status,
                message: "no text content in response".into(),
            }),
        }
    }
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
