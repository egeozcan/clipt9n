//! Streamed replies, read from a server that sends exactly the bytes a
//! test gives it, when it gives them. Times are either injected or far
//! longer than a busy machine needs.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clipt9n::config::ProviderEndpoint;
use clipt9n::error::TranslateError;
use clipt9n::llm::anthropic::AnthropicProvider;
use clipt9n::llm::openai::OpenAiCompatibleProvider;
use clipt9n::llm::{ChatRequest, LlmProvider, MaxWait, StreamEvent};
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
        StreamEvent::Waiting { .. } => panic!("nothing to wait for"),
    };
    let request = ChatRequest {
        earlier: &[("Good morning.", "Guten Morgen.")],
        ..request()
    };
    let reply = server.openai(TIMEOUT).stream(&request, &on).await.unwrap();
    assert_eq!(reply, "Hallo, Welt.");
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
    assert_eq!(reply, "Hallo, Welt.");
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
    // The end of the stream also tells, without a reason.
    let script = vec![Head(OK), openai_text("Hallo."), done(), Hold];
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
    let script = [vec![Head(OK)], anthropic_stop("end_turn"), vec![End]].concat();
    let error = anthropic_result(script).await.unwrap_err();
    assert!(error.to_string().contains("no text content"), "{error}");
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
        openai_text("Hallo."),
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

#[tokio::test]
async fn a_server_that_refuses_streams_is_asked_without() {
    let refused = "HTTP/1.1 400 Bad Request";
    let refuse = |text: &str| vec![Head(refused), Send(text.into()), End];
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
