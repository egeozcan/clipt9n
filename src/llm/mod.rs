//! LLM provider abstraction, built-in templates, and HTTP client retry helper.

pub mod anthropic;
pub mod client;
mod exchange;
pub mod factory;
pub mod openai;
pub mod profiles;
pub mod prompts;
mod sse;
pub mod templates;

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use crate::error::TranslateError;
use crate::memory::{KeyMark, Memory};

/// System prompt of the setup wizard's one test request.
pub const VERIFY_SYSTEM: &str = "You are checking that an API connection works.";
/// User prompt of the setup wizard's one test request.
pub const VERIFY_PROMPT: &str = "Reply with: OK";

/// One request for a text.
pub struct ChatRequest<'a> {
    pub system: &'a str,
    /// Earlier turns: what was sent, what came back.
    pub earlier: &'a [(&'a str, &'a str)],
    pub user: &'a str,
    /// A longer reply is taken for a model that repeats itself.
    pub max_reply_chars: usize,
    pub max_wait: MaxWait,
    /// What a job may still repeat. A single request only has the
    /// provider's own limit.
    pub repeats: Option<&'a Repeats>,
}

impl<'a> ChatRequest<'a> {
    /// A request on its own, with the limits for any length of text.
    pub fn new(system: &'a str, user: &'a str) -> Self {
        Self {
            system,
            earlier: &[],
            user,
            max_reply_chars: MAX_REPLY_CHARS,
            max_wait: MaxWait::Capped(client::MAX_RETRY_AFTER),
            repeats: None,
        }
    }
}

/// How many requests a job may still send again although the one before was
/// probably paid for: because the reply broke off or is damaged. One number
/// for all reasons, or they would multiply.
#[derive(Debug)]
pub struct Repeats(AtomicUsize);

impl Repeats {
    pub fn new(most: usize) -> Self {
        Self(AtomicUsize::new(most))
    }

    /// Use up one of them. False if there is none left.
    pub fn take(&self) -> bool {
        let less = |left: usize| left.checked_sub(1);
        let before = self
            .0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, less);
        if before == Ok(1) {
            tracing::warn!("this job pays for no more repeated requests");
        }
        before.is_ok()
    }

    pub fn left(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

/// The longest reply to a request of which nothing is known.
pub const MAX_REPLY_CHARS: usize = 200_000;

/// What to do if the server asks to wait (429 with `Retry-After`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaxWait {
    /// Wait, but no longer than this.
    Capped(Duration),
    /// Wait as long as it asks, or not at all if that is longer than this.
    Full(Duration),
}

/// A finished reply. `Debug` shows its size only.
#[derive(Clone, PartialEq, Eq)]
pub struct ChatReply {
    pub text: String,
    /// False if the reply ended in a way that doesn't tell whether it is
    /// complete. The user has to be told.
    pub sure: bool,
}

impl From<String> for ChatReply {
    fn from(text: String) -> Self {
        Self { text, sure: true }
    }
}

impl std::fmt::Debug for ChatReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChatReply")
            .field("chars", &self.text.chars().count())
            .field("sure", &self.sure)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamEvent {
    /// The reply has this many characters so far. Starts again at a low
    /// number after a server error.
    Text(usize),
    /// The server asked to wait until then. If that is too long the
    /// request fails at once.
    Waiting { until: Instant },
    /// The wait is over, and the request goes out again.
    Resumed,
}

pub type OnEvent<'a> = &'a (dyn Fn(StreamEvent) + Send + Sync);

/// What a provider instance has found out about its server and model.
#[derive(Debug, Default)]
pub struct Learned {
    /// The server refuses streamed replies.
    no_stream: AtomicBool,
    /// How many times in a row the model joined lines although it was
    /// asked to keep them.
    lines_in_vain: AtomicU8,
}

impl Learned {
    /// Whether it is worth asking this model to keep every line. Some
    /// never do, and would cost a second request every time.
    pub fn keeps_lines(&self) -> bool {
        self.lines_in_vain.load(Ordering::Relaxed) < 2
    }

    /// It was asked to: whether it did.
    pub fn note_lines(&self, kept: bool) {
        if kept {
            self.lines_in_vain.store(0, Ordering::Relaxed);
        } else {
            self.lines_in_vain.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[async_trait]
pub trait LlmProvider: Send + Sync {
    /// The text alone, without a word about [`ChatReply::sure`].
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError>;

    /// Like [`Self::complete`], with earlier turns, limits and news of its
    /// progress. The default is for test doubles.
    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        _on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        let text = self.complete(request.system, request.user).await?;
        Ok(text.into())
    }

    fn learned(&self) -> Option<&Learned> {
        None
    }

    /// What tells its API key from others in the translation memory. The key
    /// itself stays here.
    fn key_mark(&self, _memory: &Memory) -> KeyMark {
        KeyMark::Unknown
    }

    /// The setup wizard's single test request (plan §4.7): fixed built-in
    /// prompt ([`VERIFY_PROMPT`]), no user templates or glossary, **no
    /// retry policy**, decoded by the production decoder. Success needs a
    /// non-empty reply. A 2xx answer that doesn't decode (HTML, another
    /// API's shape) or is empty comes back as `Provider { status: 2xx }`,
    /// which `is_wrong_shape` recognises.
    ///
    /// Token caps are adapter-specific; the default (test doubles) just
    /// calls `complete`.
    async fn verify_sample(&self) -> Result<String, TranslateError> {
        let reply = self.complete(VERIFY_SYSTEM, VERIFY_PROMPT).await?;
        non_empty_reply(reply, 200)
    }
}

/// Whether `error` is a 2xx answer that wasn't a usable reply — the
/// endpoint exists but doesn't speak this provider's API.
pub fn is_wrong_shape(error: &TranslateError) -> bool {
    matches!(error, TranslateError::Provider { status, .. } if (200..300).contains(status))
}

/// The reply to the test request, which must not be empty either way a
/// provider reports that.
fn verified(reply: Result<ChatReply, TranslateError>) -> Result<String, TranslateError> {
    let text = match reply {
        Err(TranslateError::EmptyReply) => String::new(),
        reply => reply?.text,
    };
    non_empty_reply(text, 200)
}

pub(crate) fn non_empty_reply(reply: String, status: u16) -> Result<String, TranslateError> {
    if reply.trim().is_empty() {
        Err(TranslateError::Provider {
            status,
            message: "the reply was empty".into(),
        })
    } else {
        Ok(reply)
    }
}
