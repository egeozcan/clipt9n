//! OpenAI-compatible Chat Completions provider.
//!
//! Works with: OpenAI, Google Gemini (via OpenAI-compat endpoint), DeepSeek,
//! local Ollama. Distinct from Anthropic's `/messages` shape — uses
//! `/chat/completions` with messages-array system+user split.

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::client::default_backoffs;
use super::exchange::{exchange, Api, Call, Event, Patience};
use super::{ChatRequest, Learned, LlmProvider, OnEvent};
use crate::config::ProviderEndpoint;
use crate::error::TranslateError;

pub struct OpenAiCompatibleProvider {
    http: Client,
    endpoint: ProviderEndpoint,
    api_key: Zeroizing<String>,
    model: String,
    backoffs: Vec<Duration>,
    patience: Patience,
    learned: Learned,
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
            patience: Patience::new(timeout),
            learned: Learned::default(),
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

    /// Tests shorten these: how long keep-alives alone are enough, and how
    /// long to wait for the end of the stream after the reply.
    #[doc(hidden)]
    pub fn with_patience(mut self, idle: Duration, after_stop: Duration) -> Self {
        self.patience.idle = idle;
        self.patience.after_stop = after_stop;
        self
    }
}

#[derive(Serialize)]
struct OpenAiRequest<'a> {
    model: &'a str,
    messages: Vec<OpenAiMessage<'a>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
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

/// One event of a streamed reply.
#[derive(Deserialize)]
struct OpenAiChunk {
    /// Empty in the last event, which only counts tokens.
    #[serde(default)]
    choices: Vec<OpenAiChunkChoice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
    #[serde(default)]
    error: Option<OpenAiError>,
}

#[derive(Deserialize)]
struct OpenAiChunkChoice {
    #[serde(default)]
    delta: Option<OpenAiDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
    /// DeepSeek
    #[serde(default)]
    reasoning_content: Option<String>,
    /// Ollama, OpenRouter
    #[serde(default)]
    reasoning: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
}

/// `code` is a name or a number, depending on the gateway.
#[derive(Deserialize)]
#[serde(untagged)]
enum OpenAiError {
    Object {
        #[serde(default)]
        message: String,
        #[serde(default, rename = "type")]
        kind: Option<String>,
        #[serde(default)]
        code: serde_json::Value,
    },
    Message(String),
}

impl From<OpenAiError> for Event {
    fn from(error: OpenAiError) -> Self {
        let (message, kind, code) = match error {
            OpenAiError::Object {
                message,
                kind,
                code,
            } => (message, kind, code),
            OpenAiError::Message(message) => (message, None, serde_json::Value::Null),
        };
        Self::Error {
            kind: kind
                .or_else(|| code.as_str().map(String::from))
                .unwrap_or_default(),
            code: code.as_u64().and_then(|code| u16::try_from(code).ok()),
            message,
        }
    }
}

impl Api for OpenAiCompatibleProvider {
    fn post(&self, body: Vec<u8>) -> RequestBuilder {
        self.http
            .post(self.endpoint.request_url("chat/completions"))
            .header("authorization", format!("Bearer {}", &**self.api_key))
            .header("content-type", "application/json")
            .body(body)
    }

    fn document(body: &[u8], status: u16) -> Result<String, TranslateError> {
        let reply: OpenAiResponse = super::exchange::parse(body, status)?;
        match reply.choices.into_iter().next() {
            Some(choice) => choice.into_text(status),
            None => Err(TranslateError::Provider {
                status,
                message: "no choices in response".into(),
            }),
        }
    }

    fn events(data: &str) -> Result<Vec<Event>, serde_json::Error> {
        if data.trim() == "[DONE]" {
            return Ok(vec![Event::End]);
        }
        let chunk: OpenAiChunk = serde_json::from_str(data)?;
        let mut events = Vec::new();
        events.extend(chunk.error.map(Event::from));
        if let Some(choice) = chunk.choices.into_iter().next() {
            if let Some(delta) = choice.delta {
                for thoughts in [delta.reasoning_content, delta.reasoning] {
                    let length = thoughts.map(|text| text.chars().count());
                    events.extend(length.map(Event::Thoughts));
                }
                events.extend(delta.content.map(Event::Text));
                events.extend(delta.refusal.map(|_| Event::Refusal));
            }
            events.extend(match choice.finish_reason.as_deref() {
                // Some servers send an empty one with every event.
                None | Some("") => None,
                Some("length") => Some(Event::Stop(Err(TranslateError::IncompleteReply))),
                Some("content_filter") => Some(Event::Stop(Err(TranslateError::Declined))),
                Some(_) => Some(Event::Stop(Ok(()))),
            });
        }
        events.extend(chunk.usage.map(|usage| Event::Usage {
            input: usage.prompt_tokens,
            output: usage.completion_tokens,
        }));
        Ok(events)
    }
}

#[async_trait]
impl LlmProvider for OpenAiCompatibleProvider {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
        self.stream(&ChatRequest::new(system, user), &|_| {}).await
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        on: OnEvent<'_>,
    ) -> Result<String, TranslateError> {
        self.send(request, &self.backoffs, true, on).await
    }

    fn learned(&self) -> Option<&Learned> {
        Some(&self.learned)
    }

    /// One attempt and **no** token cap: o-series models reject
    /// `max_tokens` and count reasoning tokens in its replacement, so the
    /// tiny prompt is what keeps the reply short.
    async fn verify_sample(&self) -> Result<String, TranslateError> {
        let request = ChatRequest::new(super::VERIFY_SYSTEM, super::VERIFY_PROMPT);
        let reply = self.send(&request, &[], false, &|_| {}).await?;
        super::non_empty_reply(reply, 200)
    }
}

impl OpenAiCompatibleProvider {
    async fn send(
        &self,
        request: &ChatRequest<'_>,
        backoffs: &[Duration],
        stream: bool,
        on: OnEvent<'_>,
    ) -> Result<String, TranslateError> {
        let message = |role, content| OpenAiMessage { role, content };
        let body = |stream| {
            let mut messages = vec![message("system", request.system)];
            for (user, assistant) in request.earlier {
                messages.push(message("user", user));
                messages.push(message("assistant", assistant));
            }
            messages.push(message("user", request.user));
            serde_json::to_vec(&OpenAiRequest {
                model: &self.model,
                messages,
                stream,
            })
        };
        let call = Call {
            backoffs,
            patience: self.patience,
            learned: &self.learned,
            stream,
            max_reply_chars: request.max_reply_chars,
            max_wait: request.max_wait,
            on,
        };
        exchange(self, &call, body).await
    }
}
