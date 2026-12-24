//! Anthropic Messages API provider. Spec §5.5 request shape.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::client::{default_backoffs, with_retry, AttemptOutcome};
use super::LlmProvider;
use crate::config::ProviderEndpoint;
use crate::error::TranslateError;

/// Output cap for a normal request (required by the Messages API). Current
/// models think by default and those tokens count against it, so it has to
/// be well above the length of the longest expected translation. Hitting it
/// is an error ([`TranslateError::IncompleteReply`]), never a short result.
const MAX_OUTPUT_TOKENS: u32 = 16_000;
/// Cap for Setup's one-word test request: room for a model that thinks
/// before it answers, small enough that the test stays cheap.
const VERIFY_MAX_OUTPUT_TOKENS: u32 = 1_024;

pub struct AnthropicProvider {
    http: Client,
    endpoint: ProviderEndpoint,
    api_key: Zeroizing<String>,
    model: String,
    backoffs: Vec<Duration>,
}

impl AnthropicProvider {
    pub fn new(
        endpoint: ProviderEndpoint,
        api_key: Zeroizing<String>,
        model: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, TranslateError> {
        let http = super::client::provider_http_client(timeout)?;
        Ok(Self {
            http,
            endpoint,
            api_key,
            model: model.into(),
            backoffs: default_backoffs(),
        })
    }

    /// Tests inject custom backoffs to keep the test suite fast.
    #[doc(hidden)]
    pub fn with_backoffs(mut self, backoffs: Vec<Duration>) -> Self {
        self.backoffs = backoffs;
        self
    }
}

#[derive(Serialize)]
struct AnthropicRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: &'a str,
    messages: Vec<AnthropicMessage<'a>>,
}

#[derive(Serialize)]
struct AnthropicMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct AnthropicResponse {
    content: Vec<AnthropicContent>,
    #[serde(default)]
    stop_reason: Option<String>,
}

impl AnthropicResponse {
    /// The reply text, or why this response must not be used as a result.
    /// `stop_reason` is checked before the content: at the output limit
    /// the text is a well-formed *prefix* of the answer, which nothing
    /// downstream could tell from a complete one.
    fn into_text(self, status: u16) -> Result<String, TranslateError> {
        match self.stop_reason.as_deref() {
            Some("max_tokens" | "model_context_window_exceeded") => {
                return Err(TranslateError::IncompleteReply)
            }
            Some("refusal") => return Err(TranslateError::Declined),
            // `end_turn`, `stop_sequence`, absent, or a value added later.
            _ => {}
        }
        let mut blocks = self.content.into_iter().filter(|c| c.kind == "text");
        let Some(first) = blocks.next() else {
            return Err(TranslateError::Provider {
                status,
                message: "no text content in response".into(),
            });
        };
        Ok(blocks.fold(first.text, |text, block| text + &block.text))
    }
}

#[derive(Deserialize)]
struct AnthropicContent {
    #[serde(rename = "type")]
    kind: String,
    /// Absent on non-text blocks (e.g. `thinking`, which current Claude
    /// models emit by default), so it must not be required.
    #[serde(default)]
    text: String,
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
        self.send(system, user, MAX_OUTPUT_TOKENS, &self.backoffs)
            .await
    }

    /// One attempt with a small cap (required by the Messages API).
    async fn verify_sample(&self) -> Result<String, TranslateError> {
        let reply = self
            .send(
                super::VERIFY_SYSTEM,
                super::VERIFY_PROMPT,
                VERIFY_MAX_OUTPUT_TOKENS,
                &[],
            )
            .await?;
        super::non_empty_reply(reply, 200)
    }
}

impl AnthropicProvider {
    async fn send(
        &self,
        system: &str,
        user: &str,
        max_tokens: u32,
        backoffs: &[Duration],
    ) -> Result<String, TranslateError> {
        let url = self.endpoint.request_url("messages");
        let body = AnthropicRequest {
            model: &self.model,
            max_tokens,
            system,
            messages: vec![AnthropicMessage {
                role: "user",
                content: user,
            }],
        };
        let body_bytes = serde_json::to_vec(&body).map_err(|e| TranslateError::Provider {
            status: 0,
            message: format!("serialising request: {e}"),
        })?;

        with_retry(backoffs, || {
            let body_bytes = body_bytes.clone();
            let url = url.clone();
            let api_key = self.api_key.clone();
            let http = self.http.clone();
            async move {
                match http
                    .post(url)
                    .header("x-api-key", &**api_key)
                    .header("anthropic-version", "2023-06-01")
                    .header("content-type", "application/json")
                    .body(body_bytes)
                    .send()
                    .await
                {
                    Ok(resp) => {
                        let status = resp.status();
                        if status.is_success() {
                            match resp.json::<AnthropicResponse>().await {
                                Ok(parsed) => match parsed.into_text(status.as_u16()) {
                                    Ok(text) => AttemptOutcome::Done(text),
                                    Err(e) => AttemptOutcome::Fatal(e),
                                },
                                Err(e) => AttemptOutcome::Fatal(TranslateError::Provider {
                                    status: status.as_u16(),
                                    message: format!("parsing response: {e}"),
                                }),
                            }
                        } else if status == StatusCode::TOO_MANY_REQUESTS {
                            if let Some(delay) =
                                super::client::parse_retry_after(resp.headers().get("Retry-After"))
                            {
                                AttemptOutcome::RetryAfter(delay, TranslateError::RateLimited)
                            } else {
                                AttemptOutcome::Fatal(TranslateError::RateLimited)
                            }
                        } else if status.is_server_error() {
                            AttemptOutcome::Retry(TranslateError::Provider {
                                status: status.as_u16(),
                                message: super::client::bounded_provider_error(resp).await,
                            })
                        } else {
                            AttemptOutcome::Fatal(TranslateError::Provider {
                                status: status.as_u16(),
                                message: super::client::bounded_provider_error(resp).await,
                            })
                        }
                    }
                    Err(e) if e.is_timeout() => AttemptOutcome::Fatal(TranslateError::Timeout),
                    Err(e) => AttemptOutcome::Fatal(TranslateError::Network(e.to_string())),
                }
            }
        })
        .await
    }
}
