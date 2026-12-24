//! LLM provider abstraction, built-in templates, and HTTP client retry helper.

pub mod anthropic;
pub mod client;
pub mod factory;
pub mod openai;
pub mod profiles;
pub mod prompts;
pub mod templates;

use async_trait::async_trait;

use crate::error::TranslateError;

/// System prompt of the setup wizard's one test request.
pub const VERIFY_SYSTEM: &str = "You are checking that an API connection works.";
/// User prompt of the setup wizard's one test request.
pub const VERIFY_PROMPT: &str = "Reply with: OK";

#[async_trait]
pub trait LlmProvider: Send + Sync {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError>;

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
