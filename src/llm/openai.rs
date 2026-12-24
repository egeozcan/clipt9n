//! OpenAI-compatible Chat Completions provider.
//!
//! Works with: OpenAI, Google Gemini (via OpenAI-compat endpoint), DeepSeek,
//! local Ollama. Distinct from Anthropic's `/messages` shape — uses
//! `/chat/completions` with messages-array system+user split.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::client::{default_backoffs, with_retry, AttemptOutcome};
use super::LlmProvider;
use crate::config::ProviderEndpoint;
use crate::error::TranslateError;

pub struct OpenAiCompatibleProvider {
    http: Client,
    endpoint: ProviderEndpoint,
    api_key: Zeroizing<String>,
    model: String,
    backoffs: Vec<Duration>,
}

impl OpenAiCompatibleProvider {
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
    /// `#[doc(hidden)]` (not `#[cfg(test)]`) so integration tests in `tests/`
    /// can call this — those compile without `cfg(test)`.
    #[doc(hidden)]
    pub fn with_backoffs(mut self, backoffs: Vec<Duration>) -> Self {
        self.backoffs = backoffs;
        self
    }
}

#[derive(Serialize)]
struct OpenAiRequest<'a> {
    model: &'a str,
    messages: Vec<OpenAiMessage<'a>>,
}

#[derive(Serialize)]
struct OpenAiMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct OpenAiResponse {
    choices: Vec<OpenAiChoice>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    message: OpenAiResponseMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

impl OpenAiChoice {
    /// The reply text, or why this choice must not be used as a result.
    /// `length` means the text is only the start of the answer.
    fn into_text(self, status: u16) -> Result<String, TranslateError> {
        match self.finish_reason.as_deref() {
            Some("length") => return Err(TranslateError::IncompleteReply),
            Some("content_filter") => return Err(TranslateError::Declined),
            _ => {}
        }
        match (self.message.content, self.message.refusal) {
            (Some(content), _) => Ok(content),
            (None, Some(_)) => Err(TranslateError::Declined),
            (None, None) => Err(TranslateError::Provider {
                status,
                message: "no text content in response".into(),
            }),
        }
    }
}

#[derive(Deserialize)]
struct OpenAiResponseMessage {
    /// `null` when the model declined or produced no text.
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
}

#[async_trait]
impl LlmProvider for OpenAiCompatibleProvider {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
        self.send(system, user, &self.backoffs).await
    }

    /// One attempt and **no** token cap: o-series models reject
    /// `max_tokens` and count reasoning tokens in its replacement, so the
    /// tiny prompt is what keeps the reply short.
    async fn verify_sample(&self) -> Result<String, TranslateError> {
        let reply = self
            .send(super::VERIFY_SYSTEM, super::VERIFY_PROMPT, &[])
            .await?;
        super::non_empty_reply(reply, 200)
    }
}

impl OpenAiCompatibleProvider {
    async fn send(
        &self,
        system: &str,
        user: &str,
        backoffs: &[Duration],
    ) -> Result<String, TranslateError> {
        let url = self.endpoint.request_url("chat/completions");
        let body = OpenAiRequest {
            model: &self.model,
            messages: vec![
                OpenAiMessage {
                    role: "system",
                    content: system,
                },
                OpenAiMessage {
                    role: "user",
                    content: user,
                },
            ],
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
                    .header("authorization", format!("Bearer {}", &**api_key))
                    .header("content-type", "application/json")
                    .body(body_bytes)
                    .send()
                    .await
                {
                    Ok(resp) => {
                        let status = resp.status();
                        if status.is_success() {
                            match resp.json::<OpenAiResponse>().await {
                                Ok(parsed) => match parsed.choices.into_iter().next() {
                                    Some(c) => match c.into_text(status.as_u16()) {
                                        Ok(text) => AttemptOutcome::Done(text),
                                        Err(e) => AttemptOutcome::Fatal(e),
                                    },
                                    None => AttemptOutcome::Fatal(TranslateError::Provider {
                                        status: status.as_u16(),
                                        message: "no choices in response".into(),
                                    }),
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
