//! Streamed replies, read from a server that sends exactly the bytes a
//! test gives it, when it gives them. Times are either injected or far
//! longer than a busy machine needs.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clipt9n::config::{Config, ProviderEndpoint};
use clipt9n::error::TranslateError;
use clipt9n::glossary::Glossary;
use clipt9n::llm::anthropic::AnthropicProvider;
use clipt9n::llm::openai::OpenAiCompatibleProvider;
use clipt9n::llm::templates::Templates;
use clipt9n::llm::{ChatReply, ChatRequest, LlmProvider, MaxWait, Repeats, StreamEvent};
use clipt9n::translator::{Action, JobParts, Translator};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use zeroize::Zeroizing;

const TIMEOUT: Duration = Duration::from_secs(20);
/// For tests in which the server stays silent.
const SHORT_TIMEOUT: Duration = Duration::from_secs(2);

// ===================================================================
// The server
// ===================================================================

#[derive(Clone)]
enum Step {
    /// Status line and headers; what follows is sent in chunks.
    Head(&'static str),
    Send(String),
    Wait(Duration),
    /// A keep-alive every few milliseconds until the client leaves.
    PingForever,
    /// Nothing until the client leaves.
    Hold,
    /// The regular end of the reply. Without it the connection just closes.
    End,
}
use Step::{End, Head, Hold, PingForever, Send, Wait};

const OK: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream";

struct Server {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    /// Notified when a client has closed a connection held open.
    left: Arc<Notify>,
}

impl Server {
    /// One script per request, in order.
    async fn start(scripts: Vec<Vec<Step>>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            requests: Arc::default(),
            left: Arc::default(),
        };
        let scripts = Arc::new(Mutex::new(VecDeque::from(scripts)));
        let (requests, left) = (server.requests.clone(), server.left.clone());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let scripts = scripts.clone();
                let (requests, left) = (requests.clone(), left.clone());
                tokio::spawn(async move {
                    let Some(body) = read_request(&mut socket).await else {
                        return;
                    };
                    requests.lock().unwrap().push(body);
                    let script = scripts.lock().unwrap().pop_front();
                    let script = script.expect("one request more than expected");
                    if play(&mut socket, script).await.is_err() {
                        left.notify_one();
                    }
                });
            }
        });
        server
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    fn openai(&self, timeout: Duration) -> OpenAiCompatibleProvider {
        let endpoint = ProviderEndpoint::parse(&self.url, true).unwrap();
        let key = Zeroizing::new("sk-test".into());
        OpenAiCompatibleProvider::new(endpoint, key, "gpt-5", timeout)
            .unwrap()
            .with_backoffs(vec![Duration::from_millis(1); 2])
    }

    fn anthropic(&self, timeout: Duration) -> AnthropicProvider {
        let endpoint = ProviderEndpoint::parse(&self.url, true).unwrap();
        let key = Zeroizing::new("sk-ant-test".into());
        AnthropicProvider::new(endpoint, key, "claude-haiku-4-5", timeout)
            .unwrap()
            .with_backoffs(vec![Duration::from_millis(1); 2])
    }
}

async fn read_request(socket: &mut TcpStream) -> Option<Value> {
    let mut bytes = Vec::new();
    loop {
        let mut buffer = [0; 4096];
        let count = socket.read(&mut buffer).await.ok().filter(|n| *n > 0)?;
        bytes.extend_from_slice(&buffer[..count]);
        let text = String::from_utf8_lossy(&bytes);
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let head = head.to_lowercase();
        let length = head.split("content-length: ").nth(1)?;
        let length: usize = length.lines().next()?.trim().parse().ok()?;
        if body.len() >= length {
            return serde_json::from_str(body).ok();
        }
    }
}

/// An error once the client has gone.
async fn play(socket: &mut TcpStream, script: Vec<Step>) -> std::io::Result<()> {
    for step in script {
        match step {
            Head(head) => {
                let head =
                    format!("{head}\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n");
                socket.write_all(head.as_bytes()).await?;
            }
            Send(text) => send(socket, &text).await?,
            Wait(time) => tokio::time::sleep(time).await,
            PingForever => loop {
                send(socket, ": ping\n\n").await?;
                tokio::time::sleep(Duration::from_millis(5)).await;
            },
            Hold => {
                let mut buffer = [0; 1];
                while socket.read(&mut buffer).await? > 0 {}
                return Err(std::io::ErrorKind::ConnectionAborted.into());
            }
            End => socket.write_all(b"0\r\n\r\n").await?,
        }
        socket.flush().await?;
    }
    socket.shutdown().await
}

async fn send(socket: &mut TcpStream, text: &str) -> std::io::Result<()> {
    let chunk = format!("{:x}\r\n{text}\r\n", text.len());
    socket.write_all(chunk.as_bytes()).await
}

// ===================================================================
// Replies
// ===================================================================

fn data(event: Value) -> Step {
    Send(format!("data: {event}\n\n"))
}

fn done() -> Step {
    Send("data: [DONE]\n\n".into())
}

fn openai_text(text: &str) -> Step {
    data(json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}]}))
}

/// From a server that never says why a reply ends.
fn openai_only_text(text: &str) -> Step {
    data(json!({"choices": [{"index": 0, "delta": {"content": text}}]}))
}

fn openai_stop(reason: &str) -> Step {
    data(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]}))
}

/// Anthropic names every event twice.
fn event(kind: &str, mut event: Value) -> Step {
    event["type"] = kind.into();
    Send(format!("event: {kind}\ndata: {event}\n\n"))
}

fn anthropic_text(text: &str) -> Step {
    let delta = json!({"type": "text_delta", "text": text});
    event("content_block_delta", json!({"index": 1, "delta": delta}))
}

fn anthropic_stop(reason: &str) -> Vec<Step> {
    let delta = json!({"delta": {"stop_reason": reason}, "usage": {"output_tokens": 9}});
    vec![
        event("message_delta", delta),
        event("message_stop", json!({})),
    ]
}

fn openai_reply() -> Vec<Step> {
    vec![
        Head(OK),
        data(json!({"choices": [{"index": 0, "delta": {"role": "assistant", "content": ""}}]})),
        openai_text("Hallo, "),
        openai_text("Welt."),
        openai_stop("stop"),
        // Tokens are counted after the reply, in an event without choices.
        data(json!({"choices": [], "usage": {"prompt_tokens": 5, "completion_tokens": 3}})),
        done(),
        End,
    ]
}

fn anthropic_reply() -> Vec<Step> {
    let thinking = json!({"type": "thinking", "thinking": "", "signature": ""});
    let thoughts = json!({"type": "thinking_delta", "thinking": "A greeting."});
    let signature = json!({"type": "signature_delta", "signature": "x"});
    let mut steps = vec![
        Head(OK),
        event(
            "message_start",
            json!({"message": {"usage": {"input_tokens": 5}}}),
        ),
        event(
            "content_block_start",
            json!({"index": 0, "content_block": thinking}),
        ),
        event("ping", json!({})),
        event(
            "content_block_delta",
            json!({"index": 0, "delta": thoughts}),
        ),
        event(
            "content_block_delta",
            json!({"index": 0, "delta": signature}),
        ),
        event("content_block_stop", json!({"index": 0})),
        event(
            "content_block_start",
            json!({"index": 1, "content_block": {"type": "text", "text": ""}}),
        ),
        anthropic_text("Hallo, "),
        anthropic_text("Welt."),
        event("content_block_stop", json!({"index": 1})),
    ];
    steps.extend(anthropic_stop("end_turn"));
    steps.push(End);
    steps
}

fn no_events(_: StreamEvent) {}

fn sure(text: &str) -> ChatReply {
    text.to_string().into()
}

fn request() -> ChatRequest<'static> {
    ChatRequest::new("system", "user")
}

async fn openai_result(script: Vec<Step>) -> Result<String, TranslateError> {
    let server = Server::start(vec![script]).await;
    let result = server.openai(TIMEOUT).complete("system", "user").await;
    assert_eq!(server.requests().len(), 1);
    result
}

async fn anthropic_result(script: Vec<Step>) -> Result<String, TranslateError> {
    let server = Server::start(vec![script]).await;
    let result = server.anthropic(TIMEOUT).complete("system", "user").await;
    assert_eq!(server.requests().len(), 1);
    result
}

// ===================================================================
// Whole replies
// ===================================================================

#[tokio::test]
async fn openai_puts_a_streamed_reply_together() {
    let server = Server::start(vec![openai_reply()]).await;
    let chars = Mutex::new(Vec::new());
    let on = |event| match event {
        StreamEvent::Text(count) => chars.lock().unwrap().push(count),
        StreamEvent::Waiting { .. } | StreamEvent::Resumed => panic!("nothing to wait for"),
    };
    let request = ChatRequest {
        earlier: &[("Good morning.", "Guten Morgen.")],
        ..request()
    };
    let reply = server.openai(TIMEOUT).stream(&request, &on).await.unwrap();
    assert_eq!(reply, sure("Hallo, Welt."));
    let chars = chars.into_inner().unwrap();
    assert!(chars.is_sorted() && chars.last() == Some(&12), "{chars:?}");
    assert_eq!(
        server.requests(),
        [json!({
            "model": "gpt-5",
            "messages": [
                {"role": "system", "content": "system"},
                {"role": "user", "content": "Good morning."},
                {"role": "assistant", "content": "Guten Morgen."},
                {"role": "user", "content": "user"},
            ],
            "stream": true,
        })]
    );
}

#[tokio::test]
async fn anthropic_puts_a_streamed_reply_together() {
    let server = Server::start(vec![anthropic_reply()]).await;
    let request = ChatRequest {
        earlier: &[("Good morning.", "Guten Morgen.")],
        ..request()
    };
    let provider = server.anthropic(TIMEOUT);
    let reply = provider.stream(&request, &no_events).await.unwrap();
    assert_eq!(reply, sure("Hallo, Welt."));
    assert_eq!(
        server.requests(),
        [json!({
            "model": "claude-haiku-4-5",
            "max_tokens": 16_000,
            "system": "system",
            "messages": [
                {"role": "user", "content": "Good morning."},
                {"role": "assistant", "content": "Guten Morgen."},
                {"role": "user", "content": "user"},
            ],
            "stream": true,
        })]
    );
}

#[tokio::test]
async fn setup_does_not_ask_for_a_stream() {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json";
    let openai = json!({"choices": [{"message": {"content": "OK"}}]});
    let anthropic = json!({"content": [{"type": "text", "text": "OK"}]});
    let script = |body: Value| vec![Head(head), Send(body.to_string()), End];
    let server = Server::start(vec![script(openai), script(anthropic)]).await;
    server.openai(TIMEOUT).verify_sample().await.unwrap();
    server.anthropic(TIMEOUT).verify_sample().await.unwrap();
    for request in server.requests() {
        assert!(request.get("stream").is_none(), "{request}");
    }
}

/// Some servers forget `[DONE]`, keep the connection open, or send neither.
#[tokio::test]
async fn a_reply_is_complete_once_the_model_has_stopped() {
    let stopped = || vec![Head(OK), openai_text("Hallo."), openai_stop("stop")];
    for rest in [vec![End], vec![], vec![Hold], vec![PingForever]] {
        let server = Server::start(vec![[stopped(), rest].concat()]).await;
        let provider = server
            .openai(TIMEOUT)
            .with_patience(TIMEOUT, Duration::from_millis(30));
        let reply = provider.complete("system", "user").await;
        assert_eq!(reply.unwrap(), "Hallo.");
    }
    // From a server that never gives a reason the end is enough.
    let script = vec![Head(OK), openai_only_text("Hallo."), done(), Hold];
    assert_eq!(openai_result(script).await.unwrap(), "Hallo.");
    // What a server gets wrong after the reply doesn't matter.
    let mut script = stopped();
    script.push(data(json!({"error": {"message": "late"}})));
    script.push(Send("data: {broken\n\n".into()));
    script.push(End);
    assert_eq!(openai_result(script).await.unwrap(), "Hallo.");
}

#[tokio::test]
async fn a_reply_that_must_not_be_used_is_an_error() {
    let text = || openai_text("Hal");
    for (steps, incomplete) in [
        (vec![text(), openai_stop("length")], true),
        (vec![text(), openai_stop("content_filter")], false),
        (
            vec![
                data(json!({"choices": [{"delta": {"content": "", "refusal": null}}]})),
                data(json!({"choices": [{"delta": {"refusal": "I can't"}}]})),
                openai_stop("stop"),
                done(),
            ],
            false,
        ),
        (
            vec![
                text(),
                data(json!({"choices": [{"delta": {"refusal": "I can't"}}]})),
                openai_stop("stop"),
            ],
            false,
        ),
        (
            vec![Send(
                json!({"choices": [{"message": {"content": "Hal", "refusal": "I can't"}}]})
                    .to_string(),
            )],
            false,
        ),
    ] {
        let script = [vec![Head(OK)], steps, vec![End]].concat();
        let error = openai_result(script).await.unwrap_err();
        assert_eq!(matches!(error, TranslateError::IncompleteReply), incomplete);
        assert_eq!(matches!(error, TranslateError::Declined), !incomplete);
    }
    for (reason, incomplete) in [
        ("max_tokens", true),
        ("model_context_window_exceeded", true),
        ("refusal", false),
    ] {
        let steps = vec![Head(OK), anthropic_text("Hal")];
        let script = [steps, anthropic_stop(reason), vec![End]].concat();
        let error = anthropic_result(script).await.unwrap_err();
        assert_eq!(matches!(error, TranslateError::IncompleteReply), incomplete);
        assert_eq!(matches!(error, TranslateError::Declined), !incomplete);
    }
}

#[tokio::test]
async fn an_empty_refusal_is_none() {
    let delta = json!({"content": "Hallo.", "refusal": ""});
    let stream = vec![
        data(json!({"choices": [{"delta": delta}]})),
        openai_stop("stop"),
    ];
    let document = json!({"choices": [{"message": delta, "finish_reason": "stop"}]});
    for steps in [stream, vec![Send(document.to_string())]] {
        let script = [vec![Head(OK)], steps, vec![End]].concat();
        assert_eq!(openai_result(script).await.unwrap(), "Hallo.");
    }
}

/// The same in a stream and in one document.
#[tokio::test]
async fn the_reason_for_the_end_decides_what_a_reply_is_worth() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Worth {
        Good,
        Doubtful,
        CutOff,
        Declined,
        /// Worth another try.
        Failed,
    }
    use Worth::{CutOff, Declined, Doubtful, Failed, Good};
    let read = |result: Result<ChatReply, TranslateError>| match result {
        Ok(reply) => {
            assert_eq!(reply.text, "Hallo.");
            [Doubtful, Good][usize::from(reply.sure)]
        }
        Err(TranslateError::IncompleteReply) => CutOff,
        Err(TranslateError::Declined) => Declined,
        Err(TranslateError::Provider { status: 503, .. }) => Failed,
        Err(error) => panic!("{error:?}"),
    };
    for (reason, worth) in [
        ("stop", Good),
        ("STOP", Good),
        ("eos", Good),
        ("eos_token", Good),
        ("COMPLETE", Good),
        ("end_turn", Good),
        ("stop_sequence", Good),
        ("length", CutOff),
        ("MAX_TOKENS", CutOff),
        ("maxTokens", CutOff),
        ("model_length", CutOff),
        ("model_context_window_exceeded", CutOff),
        ("repetition", CutOff),
        ("content_filter", Declined),
        ("content_filter: SAFETY", Declined),
        ("Content-Filter", Declined),
        ("RECITATION", Declined),
        ("PROHIBITED_CONTENT", Declined),
        ("sensitive", Declined),
        ("error", Failed),
        ("insufficient_system_resource", Failed),
        ("abort", Failed),
        ("tool_calls", Doubtful),
        ("OTHER", Doubtful),
        ("something new", Doubtful),
    ] {
        let openai = json!({"message": {"content": "Hallo."}, "finish_reason": reason});
        let openai = json!({ "choices": [openai] }).to_string();
        let openai = [
            vec![Head(OK), openai_text("Hallo."), openai_stop(reason), End],
            vec![Head(OK), Send(openai), End],
        ];
        let anthropic =
            json!({"content": [{"type": "text", "text": "Hallo."}], "stop_reason": reason});
        let stream = vec![Head(OK), anthropic_text("Hallo.")];
        let anthropic = [
            [stream, anthropic_stop(reason), vec![End]].concat(),
            vec![Head(OK), Send(anthropic.to_string()), End],
        ];
        let requests = if worth == Failed { 3 } else { 1 };
        for script in openai {
            let server = Server::start(vec![script; requests]).await;
            let reply = server.openai(TIMEOUT).stream(&request(), &no_events).await;
            assert_eq!(read(reply), worth, "{reason}");
            assert_eq!(server.requests().len(), requests, "{reason}");
        }
        for script in anthropic {
            let server = Server::start(vec![script; requests]).await;
            let provider = server.anthropic(TIMEOUT);
            assert_eq!(
                read(provider.stream(&request(), &no_events).await),
                worth,
                "{reason}"
            );
            assert_eq!(server.requests().len(), requests, "{reason}");
        }
    }
}

/// A gateway that has lost the model still writes `[DONE]`.
#[tokio::test]
async fn the_end_of_a_stream_without_a_reason_is_no_end_of_the_reply() {
    let closed = |error| match error {
        TranslateError::Network(message) => {
            assert_eq!(message, "connection closed before the reply was complete");
        }
        error => panic!("{error:?}"),
    };
    for not_yet in [json!(null), json!(""), json!("null")] {
        let choice = json!({"delta": {"content": "Hal"}, "finish_reason": not_yet});
        let first = data(json!({ "choices": [choice] }));
        let script = vec![Head(OK), first, openai_only_text("lo"), done(), End];
        closed(openai_result(script).await.unwrap_err());
    }
    let start = json!({"message": {"stop_reason": null, "usage": {"input_tokens": 5}}});
    let script = vec![
        Head(OK),
        event("message_start", start),
        anthropic_text("Hal"),
        event("message_stop", json!({})),
        End,
    ];
    closed(anthropic_result(script).await.unwrap_err());
}

/// Some servers give a reason with every piece.
#[tokio::test]
async fn text_after_a_reason_belongs_to_the_reply() {
    let piece = |text: &str, reason: &str| {
        data(json!({"choices": [{"delta": {"content": text}, "finish_reason": reason}]}))
    };
    let pieces = |rest: Vec<Step>| {
        let pause = || Wait(Duration::from_millis(300));
        let text = vec![
            Head(OK),
            piece("Hallo ", "stop"),
            pause(),
            piece("Anna, ", "stop"),
            pause(),
        ];
        [text, rest].concat()
    };
    let last = || piece("bis bald.", "STOP");
    let whole = "Hallo Anna, bis bald.";
    let result = |script: Vec<Step>, timeout| async move {
        let server = Server::start(vec![script]).await;
        let provider = server.openai(timeout);
        // The pauses are longer than what a lone reason is given.
        let provider = provider.with_patience(TIMEOUT, Duration::from_millis(20));
        provider.stream(&request(), &no_events).await
    };
    for rest in [vec![last(), done(), Hold], vec![last(), End]] {
        assert_eq!(result(pieces(rest), TIMEOUT).await.unwrap(), sure(whole));
    }
    // The last word counts.
    let cut = result(pieces(vec![piece("bis", "length"), End]), TIMEOUT).await;
    assert!(matches!(cut, Err(TranslateError::IncompleteReply)));
    let failed = data(json!({"error": {"message": "lost the model"}}));
    let failed = result(pieces(vec![failed, End]), TIMEOUT).await;
    assert!(matches!(failed, Err(TranslateError::Provider { .. })));
    // The connection breaks, or stays open: that may be all, or not.
    for (rest, timeout) in [(vec![last()], TIMEOUT), (vec![last(), Hold], SHORT_TIMEOUT)] {
        let reply = result(pieces(rest), timeout).await.unwrap();
        assert_eq!(reply.text, whole);
        assert!(!reply.sure);
    }
}

#[tokio::test]
async fn an_empty_reply_is_its_own_error() {
    let null = json!({"choices": [{"message": {"content": null}, "finish_reason": "stop"}]});
    for script in [
        vec![Head(OK), openai_text(""), openai_stop("stop"), done(), End],
        vec![Head(OK), openai_stop("stop"), done(), End],
        vec![Head(OK), Send(null.to_string()), End],
    ] {
        let error = openai_result(script).await.unwrap_err();
        assert!(matches!(error, TranslateError::EmptyReply), "{error:?}");
    }
    let document = json!({"content": [], "stop_reason": "end_turn"});
    for script in [
        [vec![Head(OK)], anthropic_stop("end_turn"), vec![End]].concat(),
        vec![Head(OK), Send(document.to_string()), End],
    ] {
        let error = anthropic_result(script.clone()).await.unwrap_err();
        assert!(matches!(error, TranslateError::EmptyReply), "{error:?}");
        // Setup explains it as an answer that is of no use.
        let server = Server::start(vec![script]).await;
        let error = server.anthropic(TIMEOUT).verify_sample().await.unwrap_err();
        assert!(clipt9n::llm::is_wrong_shape(&error), "{error:?}");
    }
}

/// Local servers send the thoughts of a model as part of its text.
#[tokio::test]
async fn thoughts_in_the_text_have_their_own_limit() {
    let thoughts = format!("<think>\n{}</think>\n\n", "Hm, let me see. ".repeat(1_000));
    let limited = |text: String, max_reply_chars: usize| async move {
        // In pieces that cut the marks.
        let letters: Vec<char> = text.chars().collect();
        let pieces = letters
            .chunks(5)
            .map(|piece| openai_text(&piece.iter().collect::<String>()));
        let end = [openai_stop("stop"), done(), End];
        let stream: Vec<Step> = [Head(OK)].into_iter().chain(pieces).chain(end).collect();
        let document = json!({"choices": [{"message": {"content": text}}]});
        let document = vec![Head(OK), Send(document.to_string()), End];
        let mut results = Vec::new();
        for script in [stream, document] {
            let server = Server::start(vec![script]).await;
            let seen = Mutex::new(0);
            let on = |event| {
                if let StreamEvent::Text(chars) = event {
                    *seen.lock().unwrap() = chars;
                }
            };
            let request = ChatRequest {
                max_reply_chars,
                ..request()
            };
            let result = server.openai(TIMEOUT).stream(&request, &on).await;
            results.push((result, seen.into_inner().unwrap()));
        }
        results
    };
    let text = format!("{thoughts}Hallo Anna.");
    let results = limited(text.clone(), 2_000).await;
    // The progress counts the answer only.
    assert_eq!(results[0].1, "\n\nHallo Anna.".len());
    for (result, _) in results {
        assert_eq!(result.unwrap(), sure(&text));
    }
    for text in [
        format!("{thoughts}{}", "Hallo Anna. ".repeat(200)),
        "Hallo Anna. ".repeat(200),
        format!("<think>{}", "Hm. ".repeat(101_000)),
    ] {
        for (result, _) in limited(text, 2_000).await {
            assert!(matches!(result, Err(TranslateError::IncompleteReply)));
        }
    }
    // Some templates write the first mark themselves. Until the second one
    // comes nobody knows that these are thoughts.
    let unopened = thoughts.trim_start_matches("<think>");
    let answer = "Hallo Anna. ".repeat(1_000);
    let text = format!("{unopened}{answer}");
    for (result, _) in limited(text.clone(), 17_000).await {
        assert_eq!(result.unwrap(), sure(&text));
    }
    for text in [format!("{unopened}{answer}{answer}"), answer.repeat(2)] {
        for (result, _) in limited(text, 17_000).await {
            assert!(matches!(result, Err(TranslateError::IncompleteReply)));
        }
    }
}

/// The user gets the answer, for one request.
#[tokio::test]
async fn a_short_text_can_have_long_thoughts() {
    for length in [500, 3_000, 15_000] {
        let thoughts = "Hm, let me see.\n".repeat(length / 16);
        let server = Server::start(vec![vec![
            Head(OK),
            openai_text(&thoughts),
            openai_text("</th"),
            openai_text("ink>\n\nHallo zusammen."),
            openai_stop("stop"),
            done(),
            End,
        ]])
        .await;
        let provider = server.openai(TIMEOUT);
        let (config, templates) = (Config::default(), Templates::built_in());
        let glossary = Glossary::empty();
        let translator = Translator::new(&config, &provider, &templates, &glossary);
        let action = Action::Translate {
            code: "de".into(),
            label: None,
        };
        let parts = JobParts::default();
        let result = translator
            .run(&action, "Hello everyone.", None, &parts)
            .await;
        assert_eq!(result.unwrap(), "Hallo zusammen.".into());
        assert_eq!(server.requests().len(), 1);
    }
}

/// Fields that only feed the log can hold anything.
#[tokio::test]
async fn an_odd_side_field_does_not_cost_the_reply() {
    let usage = json!({"prompt_tokens": null, "completion_tokens": 1.5});
    let odd = json!({"content": null, "reasoning": {"text": "hm"}, "reasoning_content": ["hm"]});
    let script = vec![
        Head(OK),
        data(json!({"choices": [{"delta": odd, "finish_reason": null}], "usage": "none"})),
        openai_text("Hallo."),
        openai_stop("stop"),
        data(json!({"choices": null, "usage": usage})),
        done(),
        End,
    ];
    assert_eq!(openai_result(script).await.unwrap(), "Hallo.");
    let thoughts = json!({"type": "thinking_delta", "thinking": null});
    let stop = json!({"stop_reason": "end_turn"});
    let script = vec![
        Head(OK),
        event("message_start", json!({"message": {"usage": null}})),
        event(
            "content_block_delta",
            json!({"index": 0, "delta": thoughts}),
        ),
        anthropic_text("Hallo."),
        event(
            "message_delta",
            json!({"delta": stop, "usage": {"input_tokens": null}}),
        ),
        event("message_stop", json!({})),
        End,
    ];
    assert_eq!(anthropic_result(script).await.unwrap(), "Hallo.");
}

#[tokio::test]
async fn a_document_instead_of_a_stream_is_read_too() {
    let openai = json!({"choices": [{"message": {"content": "Hallo."}}]});
    // The content type says "stream", the body says otherwise.
    let script = vec![Head(OK), Send(format!("\n {openai}")), End];
    assert_eq!(openai_result(script).await.unwrap(), "Hallo.");
    let anthropic = json!({"content": [{"type": "text", "text": "Hallo."}]});
    let script = vec![Head(OK), Send(anthropic.to_string()), End];
    assert_eq!(anthropic_result(script).await.unwrap(), "Hallo.");
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/plain";
    let script = vec![
        Head(head),
        Send("\u{feff}".into()),
        openai_only_text("Hallo."),
        done(),
        End,
    ];
    assert_eq!(openai_result(script).await.unwrap(), "Hallo.");
}

#[tokio::test]
async fn anything_else_is_the_wrong_format() {
    for body in [
        "<html>Welcome</html>",
        "event: ping\n\n",
        "data: secret text\n\n",
        "",
    ] {
        let body = match body {
            "" => vec![],
            body => vec![Send(body.into())],
        };
        let script = [vec![Head(OK)], body, vec![End]].concat();
        let error = openai_result(script).await.unwrap_err();
        assert!(clipt9n::llm::is_wrong_shape(&error), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("parsing response"), "{message}");
        assert!(!message.contains("secret"), "{message}");
    }
}

// ===================================================================
// Errors
// ===================================================================

#[tokio::test]
async fn an_error_inside_a_stream_counts_like_its_status() {
    let error = json!({"error": {"type": "overloaded_error", "message": "Overloaded"}});
    let overloaded = vec![Head(OK), anthropic_text("Hal"), event("error", error), End];
    let server = Server::start(vec![overloaded, anthropic_reply()]).await;
    let reply = server.anthropic(TIMEOUT).complete("system", "user").await;
    assert_eq!(reply.unwrap(), "Hallo, Welt.");

    let bad_gateway = json!({"error": {"code": 502, "message": "Provider returned error"}});
    let bad_gateway = vec![Head(OK), data(bad_gateway), End];
    let server = Server::start(vec![bad_gateway; 3]).await;
    let error = server.openai(TIMEOUT).complete("system", "user").await;
    let error = error.unwrap_err();
    assert!(matches!(
        error,
        TranslateError::Provider { status: 502, .. }
    ));

    let limited = json!({"error": {"type": "rate_limit_error", "message": "slow down"}});
    let script = vec![Head(OK), event("error", limited), End];
    let error = anthropic_result(script).await.unwrap_err();
    assert!(matches!(error, TranslateError::RateLimited), "{error:?}");

    for (error, status) in [
        (
            json!({"type": "invalid_request_error", "message": "too long"}),
            400,
        ),
        (json!({"code": "strange", "message": "too long"}), 200),
        (json!("too long"), 200),
    ] {
        let script = vec![Head(OK), data(json!({"error": error})), End];
        match openai_result(script).await.unwrap_err() {
            TranslateError::Provider { status: s, message } => {
                assert_eq!((s, message.as_str()), (status, "too long"));
            }
            error => panic!("{error:?}"),
        }
    }
}

/// A reply that broke off was paid for. A server that didn't even begin
/// one costs nothing.
#[tokio::test]
async fn a_job_limits_how_often_a_reply_may_break_off() {
    let failed = || vec![Head(OK), openai_text("Ha"), openai_stop("error"), End];
    let busy = |status: &'static str| vec![Head(status), Send("busy".into()), End];
    let unavailable = || busy("HTTP/1.1 503 Service Unavailable");
    let gateway = || busy("HTTP/1.1 504 Gateway Timeout");
    for (script, may_repeat, requests, left) in [
        (failed as fn() -> Vec<Step>, 0, 1, 0),
        (failed, 1, 2, 0),
        // The last attempt isn't followed by one.
        (failed, 5, 3, 3),
    ] {
        let server = Server::start(vec![script(), script(), script()]).await;
        let repeats = Repeats::new(may_repeat);
        let request = ChatRequest {
            repeats: Some(&repeats),
            ..request()
        };
        let provider = server.openai(TIMEOUT);
        let error = provider.stream(&request, &no_events).await.unwrap_err();
        assert!(matches!(error, TranslateError::Provider { .. }));
        assert_eq!(server.requests().len(), requests);
        assert_eq!(repeats.left(), left);
    }
    for (script, requests) in [(unavailable(), 3), (gateway(), 1)] {
        let server = Server::start(vec![script; 3]).await;
        let repeats = Repeats::new(0);
        let request = ChatRequest {
            repeats: Some(&repeats),
            ..request()
        };
        let provider = server.anthropic(TIMEOUT);
        provider.stream(&request, &no_events).await.unwrap_err();
        assert_eq!(server.requests().len(), requests);
    }
}

/// Every reply breaks off twice before one arrives or the connection does.
#[tokio::test]
async fn the_worst_server_is_paid_for_a_few_requests() {
    let part = |name: &str| {
        let line = format!("On page 4,752 the {name} chapter tells how they walked. ");
        vec![line.repeat(7).trim_end().to_string(); 7].join("\n")
    };
    let parts = ["first", "second", "third", "fourth"].map(part);
    let failed = || vec![Head(OK), openai_text("On"), openai_stop("error"), End];
    let dropped = || vec![Head(OK), openai_text("On")];
    let reply = |text: &str| {
        vec![
            Head(OK),
            openai_text(text),
            openai_stop("stop"),
            done(),
            End,
        ]
    };
    let nine = |part: &String| {
        let wrong = part.replace("4,752", "7,452");
        let mut scripts = Vec::new();
        for last in [dropped(), reply(&wrong), reply(part)] {
            scripts.extend([failed(), failed(), last]);
        }
        scripts
    };
    let server = Server::start(parts.iter().flat_map(nine).collect()).await;
    let provider = server.openai(TIMEOUT);
    let (config, templates) = (Config::default(), Templates::built_in());
    let glossary = Glossary::empty();
    let translator = Translator::new(&config, &provider, &templates, &glossary)
        .with_pauses(Duration::from_millis(1));
    let finished = JobParts::default();
    let text = parts.join("\n\n");
    let result = translator.run(&Action::FixGrammar, &text, None, &finished);
    let error = result.await.unwrap_err();
    assert!(matches!(
        error,
        TranslateError::Provider { .. } | TranslateError::Network(_)
    ));
    // At most one for each part, and four and six again.
    assert_eq!(server.requests().len(), 12);
    assert_eq!(finished.progress().finished, 1);
}

#[tokio::test]
async fn a_server_that_refuses_streams_is_asked_without() {
    let refused = "HTTP/1.1 400 Bad Request";
    let refuse = |text: &str| vec![Head(refused), Send(text.into()), End];
    for head in [
        "HTTP/1.1 404 Not Found",
        "HTTP/1.1 415 Unsupported Media Type",
        "HTTP/1.1 501 Not Implemented",
    ] {
        let refuse = vec![Head(head), Send("streaming is not supported".into()), End];
        let server = Server::start(vec![refuse, openai_reply()]).await;
        let reply = server.openai(TIMEOUT).complete("system", "user").await;
        assert_eq!(reply.unwrap(), "Hallo, Welt.");
    }
    let document = json!({"choices": [{"message": {"content": "Hallo."}}]});
    let whole = vec![Head(OK), Send(document.to_string()), End];
    let scripts = vec![
        refuse("Unsupported parameter: 'Stream'"),
        whole.clone(),
        whole,
    ];
    let server = Server::start(scripts).await;
    let provider = server.openai(TIMEOUT);
    for _ in 0..2 {
        let reply = provider.complete("system", "user").await;
        assert_eq!(reply.unwrap(), "Hallo.");
    }
    let streamed = |request: &Value| request.get("stream").is_some();
    let streamed: Vec<bool> = server.requests().iter().map(streamed).collect();
    assert_eq!(streamed, [true, false, false]);

    // The word can also be part of another problem. Then nothing is learned.
    let other = || refuse("no upstream for this model");
    let server = Server::start(vec![other(), other(), openai_reply()]).await;
    let provider = server.openai(TIMEOUT);
    provider.complete("system", "user").await.unwrap_err();
    provider.complete("system", "user").await.unwrap();
    assert!(streamed_last(&server.requests()));
}

fn streamed_last(requests: &[Value]) -> bool {
    requests.last().unwrap()["stream"] == json!(true)
}

#[tokio::test]
async fn a_partial_reply_is_never_a_result() {
    for end in [vec![End], vec![]] {
        let script = [vec![Head(OK), openai_text("Hallo")], end].concat();
        match openai_result(script).await.unwrap_err() {
            TranslateError::Network(message) => {
                assert_eq!(message, "connection closed before the reply was complete");
            }
            error => panic!("{error:?}"),
        }
    }
    let script = vec![Head(OK), Send("{\"choices\": [{\"mess".into())];
    let error = openai_result(script).await.unwrap_err();
    assert!(matches!(error, TranslateError::Network(_)), "{error:?}");
    let error = openai_result(vec![]).await.unwrap_err();
    assert!(matches!(error, TranslateError::Network(_)), "{error:?}");
}

#[tokio::test]
async fn a_reply_without_an_end_is_given_up() {
    let text = "again and ".repeat(20);
    let script = vec![Head(OK), openai_text(&text), openai_text(&text), Hold];
    let server = Server::start(vec![script]).await;
    let request = ChatRequest {
        max_reply_chars: 300,
        ..request()
    };
    let provider = server.openai(TIMEOUT);
    let error = provider.stream(&request, &no_events).await.unwrap_err();
    assert!(
        matches!(error, TranslateError::IncompleteReply),
        "{error:?}"
    );
    server.left.notified().await;
}

// ===================================================================
// Time
// ===================================================================

#[tokio::test]
async fn a_slow_reply_may_take_longer_than_the_timeout() {
    let mut script = vec![Head(OK)];
    for _ in 0..16 {
        script.push(Wait(SHORT_TIMEOUT / 5));
        script.push(openai_text("a"));
    }
    script.extend([openai_stop("stop"), done(), End]);
    let server = Server::start(vec![script]).await;
    let begin = Instant::now();
    let reply = server
        .openai(SHORT_TIMEOUT)
        .complete("system", "user")
        .await;
    assert_eq!(reply.unwrap(), "a".repeat(16));
    assert!(begin.elapsed() > SHORT_TIMEOUT * 3);
}

#[tokio::test]
async fn silence_ends_a_request_and_it_is_not_sent_again() {
    for script in [
        vec![Hold],
        vec![Head(OK), Hold],
        vec![Head(OK), openai_text("Hal"), Hold],
    ] {
        let server = Server::start(vec![script]).await;
        let provider = server.openai(SHORT_TIMEOUT);
        let error = provider.complete("system", "user").await.unwrap_err();
        assert!(
            matches!(error, TranslateError::NoReply { seconds: 2 }),
            "{error:?}"
        );
        assert_eq!(server.requests().len(), 1);
    }
}

#[tokio::test]
async fn keep_alives_alone_are_not_enough() {
    let script = vec![Head(OK), openai_text("Hal"), PingForever];
    let server = Server::start(vec![script]).await;
    let provider = server
        .openai(TIMEOUT)
        .with_patience(Duration::from_millis(1_500), TIMEOUT);
    let error = provider.complete("system", "user").await.unwrap_err();
    assert!(
        matches!(error, TranslateError::NoReply { seconds: 1 }),
        "{error:?}"
    );
}

/// Reasoning is a sign of life, however long it takes to the first word.
#[tokio::test]
async fn reasoning_keeps_a_request_alive() {
    let mut script = vec![Head(OK)];
    for name in ["reasoning", "reasoning_content"].repeat(6) {
        script.push(Wait(Duration::from_millis(400)));
        script.push(data(json!({"choices": [{"delta": {(name): "hm"}}]})));
    }
    script.extend([openai_text("Hallo."), openai_stop("stop"), done(), End]);
    let server = Server::start(vec![script]).await;
    let provider = server
        .openai(TIMEOUT)
        .with_patience(Duration::from_secs(3), TIMEOUT);
    let reply = provider.complete("system", "user").await;
    assert_eq!(reply.unwrap(), "Hallo.");
}

/// The connection was never made, so the provider has nothing to answer.
#[tokio::test]
async fn a_server_that_cannot_be_reached_is_no_silent_one() {
    // Takes the connection, but says nothing during the TLS handshake.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let provider = |url: String| {
        let endpoint = ProviderEndpoint::parse(&url, true).unwrap();
        let key = Zeroizing::new("sk-test".into());
        OpenAiCompatibleProvider::new(endpoint, key, "gpt-5", SHORT_TIMEOUT).unwrap()
    };
    let silent = provider(format!("https://{address}"));
    let error = silent.complete("system", "user").await.unwrap_err();
    assert!(matches!(error, TranslateError::Timeout), "{error:?}");
    drop(listener);
    let gone = provider(format!("http://{address}"));
    let error = gone.complete("system", "user").await.unwrap_err();
    assert!(matches!(error, TranslateError::Network(_)), "{error:?}");
}

/// The wait the server asked for: what is announced, and whether the
/// request fails at once. Nothing here waits for it.
#[tokio::test]
async fn a_requested_wait_is_capped_or_taken_in_full() {
    let minute = Duration::from_secs(60);
    for (max_wait, announced, fails) in [
        (MaxWait::Capped(minute / 2), minute / 2, false),
        (MaxWait::Full(minute * 2), minute, false),
        (MaxWait::Full(minute / 2), minute, true),
    ] {
        let limited = "HTTP/1.1 429 Too Many Requests\r\nretry-after: 60";
        let server = Server::start(vec![vec![Head(limited), End]]).await;
        let provider = server.openai(TIMEOUT);
        let request = ChatRequest {
            max_wait,
            ..request()
        };
        let waiting = Notify::new();
        let until = Mutex::new(None);
        let on = |event| {
            if let StreamEvent::Waiting { until: time } = event {
                *until.lock().unwrap() = Some(time);
                waiting.notify_one();
            }
        };
        let begin = Instant::now();
        let mut result = Box::pin(provider.stream(&request, &on));
        let result = tokio::select! {
            biased;
            result = &mut result => Some(result),
            () = waiting.notified() => None,
        };
        let until = until.lock().unwrap().expect("a time to wait for");
        assert!(until >= begin + announced);
        assert!(until <= Instant::now() + announced);
        assert_eq!(result.is_some(), fails);
        if let Some(result) = result {
            assert!(matches!(result, Err(TranslateError::RateLimited)));
        }
    }
}

#[tokio::test]
async fn the_end_of_a_wait_is_told() {
    let limited = "HTTP/1.1 429 Too Many Requests\r\nretry-after: 0";
    let server = Server::start(vec![vec![Head(limited), End], openai_reply()]).await;
    let events = Mutex::new(Vec::new());
    let on = |event| events.lock().unwrap().push(event);
    let reply = server.openai(TIMEOUT).stream(&request(), &on).await;
    assert_eq!(reply.unwrap(), sure("Hallo, Welt."));
    let events = events.into_inner().unwrap();
    assert!(matches!(events[0], StreamEvent::Waiting { .. }));
    assert_eq!(events[1], StreamEvent::Resumed);
    let text = |event: &StreamEvent| matches!(event, StreamEvent::Text(_));
    assert!(events.len() > 2 && events[2..].iter().all(text));
}

#[tokio::test]
async fn cancelling_closes_the_connection() {
    let script = vec![Head(OK), openai_text("Hal"), Hold];
    let server = Server::start(vec![script]).await;
    let provider = server.openai(TIMEOUT);
    let started = Arc::new(Notify::new());
    let task = tokio::spawn({
        let started = started.clone();
        async move {
            let on = move |_| started.notify_one();
            provider.stream(&request(), &on).await
        }
    });
    started.notified().await;
    task.abort();
    server.left.notified().await;
}
