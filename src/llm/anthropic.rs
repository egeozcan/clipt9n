//! Anthropic Messages API provider. Spec §5.5 request shape.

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
    patience: Patience,
    learned: Learned,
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
            patience: Patience::new(timeout),
            learned: Learned::default(),
        })
    }

    /// Tests inject custom backoffs to keep the test suite fast.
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
struct AnthropicRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    system: &'a str,
    messages: Vec<AnthropicMessage<'a>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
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

#[derive(Deserialize)]
struct AnthropicContent {
    #[serde(rename = "type")]
    kind: String,
    /// Absent on non-text blocks (e.g. `thinking`, which current Claude
    /// models emit by default), so it must not be required.
    #[serde(default)]
    text: String,
}

/// One event of a streamed reply. `ping` and the ends of blocks say
/// nothing, and more kinds may come.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicEvent {
    MessageStart {
        #[serde(default, deserialize_with = "lenient")]
        message: AnthropicStart,
    },
    ContentBlockStart {
        content_block: AnthropicContent,
    },
    ContentBlockDelta {
        delta: AnthropicDelta,
    },
    MessageDelta {
        delta: AnthropicStop,
        #[serde(default, deserialize_with = "lenient")]
        usage: AnthropicUsage,
    },
    MessageStop,
    Error {
        error: AnthropicError,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize, Default)]
struct AnthropicStart {
    #[serde(default, deserialize_with = "present")]
    stop_reason: Option<Option<String>>,
    #[serde(default, deserialize_with = "lenient")]
    usage: AnthropicUsage,
}

#[derive(Deserialize, Default)]
struct AnthropicUsage {
    #[serde(default, deserialize_with = "lenient")]
    input_tokens: u64,
    #[serde(default, deserialize_with = "lenient")]
    output_tokens: u64,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicDelta {
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        #[serde(default, deserialize_with = "lenient")]
        thinking: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct AnthropicStop {
    #[serde(default, deserialize_with = "present")]
    stop_reason: Option<Option<String>>,
}

#[derive(Deserialize)]
struct AnthropicError {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    message: String,
}

impl Api for AnthropicProvider {
    fn post(&self, body: Vec<u8>) -> RequestBuilder {
        self.http
            .post(self.endpoint.request_url("messages"))
            .header("x-api-key", &**self.api_key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .body(body)
    }

    fn document(body: &[u8], status: u16) -> Result<Vec<Event>, TranslateError> {
        let reply: AnthropicResponse = super::exchange::parse(body, status)?;
        let blocks = reply.content.into_iter().filter(|c| c.kind == "text");
        let mut events: Vec<Event> = blocks.map(|block| Event::Text(block.text)).collect();
        events.push(stop_event(reply.stop_reason.as_deref()));
        Ok(events)
    }

    fn events(data: &str) -> Result<Vec<Event>, serde_json::Error> {
        let usage = |usage: AnthropicUsage| Event::Usage {
            input: usage.input_tokens,
            output: usage.output_tokens,
        };
        let stop = |reason: Option<Option<String>>| {
            reason.map(|reason: Option<String>| stop_event(reason.as_deref()))
        };
        Ok(match serde_json::from_str(data)? {
            AnthropicEvent::MessageStart { message } => {
                let mut events = vec![usage(message.usage)];
                events.extend(stop(message.stop_reason));
                events
            }
            AnthropicEvent::ContentBlockStart { content_block } => {
                let is_text = content_block.kind == "text";
                let text = is_text.then_some(Event::Text(content_block.text));
                text.into_iter().collect()
            }
            AnthropicEvent::ContentBlockDelta { delta } => match delta {
                AnthropicDelta::TextDelta { text } => vec![Event::Text(text)],
                AnthropicDelta::ThinkingDelta { thinking } => {
                    vec![Event::Thoughts(thinking.chars().count())]
                }
                AnthropicDelta::Other => Vec::new(),
            },
            AnthropicEvent::MessageDelta { delta, usage: used } => {
                let mut events = vec![usage(used)];
                events.extend(stop(delta.stop_reason));
                events
            }
            AnthropicEvent::MessageStop => vec![Event::End],
            AnthropicEvent::Error { error } => vec![Event::Error {
                kind: error.kind,
                code: None,
                message: error.message,
            }],
            AnthropicEvent::Other => Vec::new(),
        })
    }
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
        let request = ChatRequest::new(system, user);
        Ok(self.stream(&request, &|_| {}).await?.text)
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        self.send(request, MAX_OUTPUT_TOKENS, &self.backoffs, true, on)
            .await
    }

    fn learned(&self) -> Option<&Learned> {
        Some(&self.learned)
    }

    fn key_mark(&self, memory: &Memory) -> KeyMark {
        memory.mark(&self.api_key)
    }

    /// One attempt with a small cap (required by the Messages API).
    async fn verify_sample(&self) -> Result<String, TranslateError> {
        let request = ChatRequest::new(super::VERIFY_SYSTEM, super::VERIFY_PROMPT);
        let max_tokens = VERIFY_MAX_OUTPUT_TOKENS;
        let reply = self.send(&request, max_tokens, &[], false, &|_| {});
        super::verified(reply.await)
    }
}

impl AnthropicProvider {
    async fn send(
        &self,
        request: &ChatRequest<'_>,
        max_tokens: u32,
        backoffs: &[Duration],
        stream: bool,
        on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        let message = |role, content| AnthropicMessage { role, content };
        let body = |stream| {
            let mut messages = Vec::new();
            for (user, assistant) in request.earlier {
                messages.push(message("user", user));
                messages.push(message("assistant", assistant));
            }
            messages.push(message("user", request.user));
            serde_json::to_vec(&AnthropicRequest {
                model: &self.model,
                max_tokens,
                system: request.system,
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
