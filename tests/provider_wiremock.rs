use std::time::Duration;

use clipt9n::config::ProviderEndpoint;
use clipt9n::error::TranslateError;
use clipt9n::llm::anthropic::AnthropicProvider;
use clipt9n::llm::openai::OpenAiCompatibleProvider;
use clipt9n::llm::LlmProvider;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zeroize::Zeroizing;

#[allow(dead_code)]
const ANTHROPIC_SUCCESS_BODY: &str = r#"{
    "content": [{"type": "text", "text": "Hallo, Welt."}]
}"#;

const OPENAI_SUCCESS_BODY: &str = r#"{
    "choices": [{"message": {"role": "assistant", "content": "Hallo, Welt."}}]
}"#;

fn fast_backoffs() -> Vec<Duration> {
    vec![Duration::from_millis(1), Duration::from_millis(2)]
}

fn anthropic_provider(server: &MockServer) -> AnthropicProvider {
    AnthropicProvider::new(
        ProviderEndpoint::parse(&server.uri(), true).unwrap(),
        Zeroizing::new("sk-ant-test".into()),
        "claude-haiku-4-5",
        Duration::from_secs(10),
    )
    .unwrap()
    .with_backoffs(fast_backoffs())
}

fn openai_provider(server: &MockServer) -> OpenAiCompatibleProvider {
    OpenAiCompatibleProvider::new(
        ProviderEndpoint::parse(&server.uri(), true).unwrap(),
        Zeroizing::new("sk-test".into()),
        "gpt-5",
        Duration::from_secs(10),
    )
    .unwrap()
    .with_backoffs(fast_backoffs())
}

#[tokio::test]
async fn openai_redirect_does_not_send_request_to_another_origin() {
    let destination = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/sink"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OPENAI_SUCCESS_BODY))
        .mount(&destination)
        .await;
    let source = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("Location", format!("{}/sink", destination.uri())),
        )
        .expect(1)
        .mount(&source)
        .await;

    let _ = openai_provider(&source).complete("system", "user").await;

    assert!(destination.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn anthropic_redirect_does_not_send_request_to_another_origin() {
    let destination = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/sink"))
        .respond_with(ResponseTemplate::new(200).set_body_string(ANTHROPIC_SUCCESS_BODY))
        .mount(&destination)
        .await;
    let source = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(
            ResponseTemplate::new(307)
                .insert_header("Location", format!("{}/sink", destination.uri())),
        )
        .expect(1)
        .mount(&source)
        .await;

    let _ = anthropic_provider(&source).complete("system", "user").await;

    assert!(destination.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn openai_retries_once_on_429_with_retry_after_zero_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "0"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OPENAI_SUCCESS_BODY))
        .expect(1)
        .mount(&server)
        .await;

    let p = openai_provider(&server);
    assert_eq!(p.complete("system", "user").await.unwrap(), "Hallo, Welt.");
}

#[tokio::test]
async fn anthropic_429_without_retry_after_is_rate_limited() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(ResponseTemplate::new(429))
        .expect(1)
        .mount(&server)
        .await;

    let p = anthropic_provider(&server);
    assert!(matches!(
        p.complete("system", "user").await.unwrap_err(),
        TranslateError::RateLimited
    ));
}

#[tokio::test]
async fn openai_empty_choices_is_provider_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"choices":[]}"#))
        .expect(1)
        .mount(&server)
        .await;

    let p = openai_provider(&server);
    match p.complete("system", "user").await.unwrap_err() {
        TranslateError::Provider { status, message } => {
            assert_eq!(status, 200);
            assert!(message.contains("no choices"), "message: {message}");
        }
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn openai_malformed_json_is_provider_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{bad"))
        .expect(1)
        .mount(&server)
        .await;

    let p = openai_provider(&server);
    match p.complete("system", "user").await.unwrap_err() {
        TranslateError::Provider { status, message } => {
            assert_eq!(status, 200);
            assert!(message.contains("parsing response"), "message: {message}");
        }
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn anthropic_skips_thinking_block_without_text_field() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"content":[{"type":"thinking","thinking":"","signature":"sig"},{"type":"text","text":"Hallo, Welt."}]}"#,
        ))
        .expect(1)
        .mount(&server)
        .await;

    let p = anthropic_provider(&server);
    assert_eq!(p.complete("system", "user").await.unwrap(), "Hallo, Welt.");
}

#[tokio::test]
async fn anthropic_no_text_content_is_provider_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"{"content":[{"type":"tool_use","text":""}]}"#),
        )
        .expect(1)
        .mount(&server)
        .await;

    let p = anthropic_provider(&server);
    match p.complete("system", "user").await.unwrap_err() {
        TranslateError::Provider { status, message } => {
            assert_eq!(status, 200);
            assert!(message.contains("no text content"), "message: {message}");
        }
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn anthropic_403_body_is_preserved() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(header("x-api-key", "sk-ant-test"))
        .respond_with(ResponseTemplate::new(403).set_body_string("permission denied"))
        .expect(1)
        .mount(&server)
        .await;

    let p = anthropic_provider(&server);
    match p.complete("system", "user").await.unwrap_err() {
        TranslateError::Provider { status, message } => {
            assert_eq!(status, 403);
            assert!(message.contains("permission denied"), "message: {message}");
        }
        other => panic!("expected Provider 403, got {other:?}"),
    }
}

#[tokio::test]
async fn openai_error_body_is_read_and_reported_with_fixed_bounds() {
    let server = MockServer::start().await;
    let oversized = format!("{}SECRET_AFTER_LIMIT", "x".repeat(16 * 1024));
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(400).set_body_string(oversized))
        .expect(1)
        .mount(&server)
        .await;

    match openai_provider(&server)
        .complete("system", "user")
        .await
        .unwrap_err()
    {
        TranslateError::Provider { status, message } => {
            assert_eq!(status, 400);
            assert!(
                message.chars().count() <= 2_000,
                "length: {}",
                message.len()
            );
            assert!(!message.contains("SECRET_AFTER_LIMIT"));
        }
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn anthropic_error_body_strips_controls_but_preserves_newline_and_tab() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(
            ResponseTemplate::new(403).set_body_string("denied\u{1b}[31m\u{7}\nretry\tcarefully"),
        )
        .expect(1)
        .mount(&server)
        .await;

    match anthropic_provider(&server)
        .complete("system", "user")
        .await
        .unwrap_err()
    {
        TranslateError::Provider { status, message } => {
            assert_eq!(status, 403);
            assert!(message.contains('\n'));
            assert!(message.contains('\t'));
            assert!(!message.chars().any(|character| {
                character.is_control() && character != '\n' && character != '\t'
            }));
        }
        other => panic!("expected Provider error, got {other:?}"),
    }
}

#[tokio::test]
async fn openai_gives_up_after_three_5xx_attempts() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(502).set_body_string("bad gateway"))
        .expect(3)
        .mount(&server)
        .await;

    let p = openai_provider(&server);
    match p.complete("system", "user").await.unwrap_err() {
        TranslateError::Provider { status, message } => {
            assert_eq!(status, 502);
            assert!(message.contains("bad gateway"), "message: {message}");
        }
        other => panic!("expected Provider 502, got {other:?}"),
    }
}

// ---------------------------------------------------------------------
// Setup wizard: one-shot verify_sample (plan §4.7)
// ---------------------------------------------------------------------

#[tokio::test]
async fn anthropic_verify_sample_sends_the_fixed_prompt_with_a_small_cap() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(wiremock::matchers::body_partial_json(serde_json::json!({
            "max_tokens": 1024,
            "messages": [{"role": "user", "content": clipt9n::llm::VERIFY_PROMPT}]
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "content": [{"type": "text", "text": "OK"}]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let reply = anthropic_provider(&server).verify_sample().await.unwrap();
    assert_eq!(reply, "OK");
}

#[tokio::test]
async fn openai_verify_sample_sends_no_token_cap() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(OPENAI_SUCCESS_BODY))
        .expect(1)
        .mount(&server)
        .await;

    openai_provider(&server).verify_sample().await.unwrap();

    let requests = server.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert!(body.get("max_tokens").is_none(), "{body}");
    assert!(body.get("max_completion_tokens").is_none(), "{body}");
    assert_eq!(body["messages"][1]["content"], clipt9n::llm::VERIFY_PROMPT);
}

#[tokio::test]
async fn verify_sample_does_not_retry_a_server_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;

    let err = openai_provider(&server).verify_sample().await.unwrap_err();
    assert!(
        matches!(err, TranslateError::Provider { status: 503, .. }),
        "{err:?}"
    );
}

#[tokio::test]
async fn verify_sample_flags_an_html_200_as_the_wrong_shape() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html")
                .set_body_string("<html><body>Welcome to nginx</body></html>"),
        )
        .mount(&server)
        .await;

    let err = openai_provider(&server).verify_sample().await.unwrap_err();
    assert!(clipt9n::llm::is_wrong_shape(&err), "{err:?}");
}

#[tokio::test]
async fn verify_sample_needs_non_empty_text() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "content": [{"type": "text", "text": "   "}]
        })))
        .mount(&server)
        .await;

    let err = anthropic_provider(&server)
        .verify_sample()
        .await
        .unwrap_err();
    assert!(clipt9n::llm::is_wrong_shape(&err), "{err:?}");
}

#[tokio::test]
async fn verify_sample_reports_a_rejected_key_as_401() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/messages"))
        .and(header("x-api-key", "sk-ant-test"))
        .respond_with(ResponseTemplate::new(401).set_body_string("invalid x-api-key"))
        .expect(1)
        .mount(&server)
        .await;

    let err = anthropic_provider(&server)
        .verify_sample()
        .await
        .unwrap_err();
    assert!(
        matches!(err, TranslateError::Provider { status: 401, .. }),
        "{err:?}"
    );
}

// ---------------------------------------------------------------------------
// Partial or declined replies are errors, never short results
// ---------------------------------------------------------------------------

async fn respond_with(body: serde_json::Value, endpoint: &str) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(endpoint))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        // Retrying would only buy the same partial answer again.
        .expect(1)
        .mount(&server)
        .await;
    server
}

#[tokio::test]
async fn anthropic_reply_cut_off_at_the_token_limit_is_not_a_result() {
    for reason in ["max_tokens", "model_context_window_exceeded"] {
        let server = respond_with(
            serde_json::json!({
                "content": [{"type": "text", "text": "Hallo, We"}],
                "stop_reason": reason,
            }),
            "/messages",
        )
        .await;
        let result = anthropic_provider(&server).complete("sys", "Hello").await;
        assert!(
            matches!(result, Err(TranslateError::IncompleteReply)),
            "{reason}: {result:?}"
        );
    }
}

/// The whole budget can go to thinking, leaving no text at all. That is
/// still "cut off", not a malformed response.
#[tokio::test]
async fn anthropic_cut_off_before_any_text_is_reported_as_cut_off() {
    let server = respond_with(
        serde_json::json!({
            "content": [{"type": "thinking", "thinking": "", "signature": "s"}],
            "stop_reason": "max_tokens",
        }),
        "/messages",
    )
    .await;
    let result = anthropic_provider(&server).complete("sys", "Hello").await;
    assert!(matches!(result, Err(TranslateError::IncompleteReply)));
}

#[tokio::test]
async fn anthropic_refusal_is_declined() {
    let server = respond_with(
        serde_json::json!({"content": [], "stop_reason": "refusal"}),
        "/messages",
    )
    .await;
    let result = anthropic_provider(&server).complete("sys", "Hello").await;
    assert!(matches!(result, Err(TranslateError::Declined)));
}

#[tokio::test]
async fn anthropic_joins_every_text_block() {
    let server = respond_with(
        serde_json::json!({
            "content": [
                {"type": "thinking", "thinking": "", "signature": "s"},
                {"type": "text", "text": "Hallo, "},
                {"type": "text", "text": "Welt."},
            ],
            "stop_reason": "end_turn",
        }),
        "/messages",
    )
    .await;
    let result = anthropic_provider(&server).complete("sys", "Hello").await;
    assert_eq!(result.unwrap(), "Hallo, Welt.");
}

#[tokio::test]
async fn openai_reply_cut_off_at_the_token_limit_is_not_a_result() {
    let server = respond_with(
        serde_json::json!({"choices": [{
            "message": {"role": "assistant", "content": "Hallo, We"},
            "finish_reason": "length",
        }]}),
        "/chat/completions",
    )
    .await;
    let result = openai_provider(&server).complete("sys", "Hello").await;
    assert!(matches!(result, Err(TranslateError::IncompleteReply)));
}

#[tokio::test]
async fn openai_declined_replies_are_declined() {
    let filtered = serde_json::json!({"choices": [{
        "message": {"role": "assistant", "content": "Hal"},
        "finish_reason": "content_filter",
    }]});
    let refused = serde_json::json!({"choices": [{
        "message": {"role": "assistant", "content": null, "refusal": "I can't help."},
        "finish_reason": "stop",
    }]});
    for body in [filtered, refused] {
        let server = respond_with(body, "/chat/completions").await;
        let result = openai_provider(&server).complete("sys", "Hello").await;
        assert!(
            matches!(result, Err(TranslateError::Declined)),
            "{result:?}"
        );
    }
}
