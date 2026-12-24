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
use super::exchange::{exchange, lenient, present, stop_event, Api, Call, Event, Patience};
use super::{ChatReply, ChatRequest, Learned, LlmProvider, OnEvent};
use crate::config::ProviderEndpoint;
use crate::error::TranslateError;
use crate::memory::{KeyMark, Memory};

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
    /// Empty or `null` in the last event, which only counts tokens.
    #[serde(default)]
    choices: Option<Vec<OpenAiChunkChoice>>,
    #[serde(default, deserialize_with = "lenient")]
    usage: Option<OpenAiUsage>,
    #[serde(default)]
    error: Option<OpenAiError>,
}

#[derive(Deserialize)]
struct OpenAiChunkChoice {
    #[serde(default)]
    delta: Option<OpenAiDelta>,
    #[serde(default, deserialize_with = "present")]
    finish_reason: Option<Option<String>>,
}

#[derive(Deserialize)]
struct OpenAiDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
    /// DeepSeek
    #[serde(default)]
    reasoning_content: serde_json::Value,
    /// Ollama, OpenRouter
    #[serde(default)]
    reasoning: serde_json::Value,
}

#[derive(Deserialize)]
struct OpenAiUsage {
    #[serde(default, deserialize_with = "lenient")]
    prompt_tokens: u64,
    #[serde(default, deserialize_with = "lenient")]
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

/// Usually a text. Whatever else it is shows that the model is working.
fn size_of_thoughts(thoughts: &serde_json::Value) -> usize {
    match thoughts {
        serde_json::Value::Null => 0,
        serde_json::Value::String(text) => text.chars().count(),
        other => other.to_string().chars().count(),
    }
}

/// Some servers always send the field, empty if there is none.
fn refusal(text: Option<String>) -> Option<Event> {
    let text = text.unwrap_or_default();
    (!text.trim().is_empty()).then_some(Event::Refusal)
}

impl Api for OpenAiCompatibleProvider {
    fn post(&self, body: Vec<u8>) -> RequestBuilder {
        self.http
            .post(self.endpoint.request_url("chat/completions"))
            .header("authorization", format!("Bearer {}", &**self.api_key))
            .header("content-type", "application/json")
            .body(body)
    }

    fn document(body: &[u8], status: u16) -> Result<Vec<Event>, TranslateError> {
        let reply: OpenAiResponse = super::exchange::parse(body, status)?;
        let Some(choice) = reply.choices.into_iter().next() else {
            return Err(TranslateError::Provider {
                status,
                message: "no choices in response".into(),
            });
        };
        let mut events = Vec::new();
        events.extend(choice.message.content.map(Event::Text));
        events.extend(refusal(choice.message.refusal));
        events.push(stop_event(choice.finish_reason.as_deref()));
        Ok(events)
    }

    fn events(data: &str) -> Result<Vec<Event>, serde_json::Error> {
        if data.trim() == "[DONE]" {
            return Ok(vec![Event::End]);
        }
        let chunk: OpenAiChunk = serde_json::from_str(data)?;
        let mut events = Vec::new();
        events.extend(chunk.error.map(Event::from));
        if let Some(choice) = chunk.choices.into_iter().flatten().next() {
            if let Some(delta) = choice.delta {
                for thoughts in [delta.reasoning_content, delta.reasoning] {
                    events.push(Event::Thoughts(size_of_thoughts(&thoughts)));
                }
                events.extend(delta.content.map(Event::Text));
                events.extend(refusal(delta.refusal));
            }
            let reason = choice.finish_reason;
            events.extend(reason.map(|reason| stop_event(reason.as_deref())));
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
        let request = ChatRequest::new(system, user);
        Ok(self.stream(&request, &|_| {}).await?.text)
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        self.send(request, &self.backoffs, true, on).await
    }

    fn learned(&self) -> Option<&Learned> {
        Some(&self.learned)
    }

    fn key_mark(&self, memory: &Memory) -> KeyMark {
        memory.mark(&self.api_key)
    }

    /// One attempt and **no** token cap: o-series models reject
    /// `max_tokens` and count reasoning tokens in its replacement, so the
    /// tiny prompt is what keeps the reply short.
    async fn verify_sample(&self) -> Result<String, TranslateError> {
        let request = ChatRequest::new(super::VERIFY_SYSTEM, super::VERIFY_PROMPT);
        super::verified(self.send(&request, &[], false, &|_| {}).await)
    }
}

impl OpenAiCompatibleProvider {
    async fn send(
        &self,
        request: &ChatRequest<'_>,
        backoffs: &[Duration],
        stream: bool,
        on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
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
            repeats: request.repeats,
            on,
        };
        exchange(self, &call, body).await
    }
}
