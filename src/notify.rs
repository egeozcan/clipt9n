//! OS notifications.

use crate::{error::TranslateError, platform::Platform, translator::Action};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

const ERROR_PRESENTATION_MAX_CHARS: usize = 512;
const INLINE_MANUAL_PASTE_BODY: &str =
    "The original destination could not be verified. Paste the result manually.";

static NOTIFICATION_APPLICATION_RESULT: OnceLock<Result<(), String>> = OnceLock::new();

/// "Translation" for one, "Result" for what any other action makes.
fn outcome_name(action: &Action) -> &'static str {
    match action {
        Action::Translate { .. } => "Translation",
        _ => "Result",
    }
}

/// Show a "Translation copied" toast, "Result copied" for actions that
/// don't translate. The body is a short identifier of the action just
/// performed (e.g., "Translate to Deutsch", "Fix grammar"). Failures are
/// non-fatal — caller logs and continues.
pub fn result_copied(
    action: &Action,
    action_label: &str,
    translated: &str,
) -> Result<(), TranslateError> {
    show(
        &format!("{} copied", outcome_name(action)),
        &translation_copied_body(action_label, translated, false),
        3500,
    )
}

/// Show a toast for a failed request: the action plus a fixed error
/// category — never the provider's response body, which may echo the
/// source text back.
pub fn request_failed(
    action: &Action,
    action_label: &str,
    err: &TranslateError,
) -> Result<(), TranslateError> {
    let summary = match action {
        Action::Translate { .. } => "Translation failed",
        _ => "Request failed",
    };
    show(summary, &failure_body(action_label, &err.category()), 4000)
}

/// "<action> failed — <category>": the only shape a failure notification
/// body takes. `category` must be fixed text (`TranslateError::category`
/// or `ProblemCause::notification_category`), never dynamic content.
pub(crate) fn failure_body(action_label: &str, category: &str) -> String {
    error_presentation_text(&format!("{action_label} failed — {category}"))
}

/// Tell the user a hidden job's result or failure is waiting as held work
/// (one notification per hidden completion that needs action). The body
/// names the action, never the text.
pub fn held_work(summary: &str, body: &str) -> Result<(), TranslateError> {
    show(summary, body, 4000)
}

/// Show a selected-text capture failure toast.
pub fn selection_capture_failed(err: &TranslateError) -> Result<(), TranslateError> {
    show(
        "No selected text copied",
        &capitalize(&err.category()),
        3000,
    )
}

/// Tell the user an inline result is ready but its original target could not
/// be verified safely (either it changed or verification is unsupported).
pub fn inline_result_ready_for_manual_paste() -> Result<(), TranslateError> {
    show("Inline result copied", INLINE_MANUAL_PASTE_BODY, 4000)
}

/// The shortcut of an action that can't run now. `why` names the action
/// and the way out.
pub fn action_not_run(why: &str) -> Result<(), TranslateError> {
    show("Nothing was sent", why, 4000)
}

/// Show a notification when inline replacement failed because slot is not inlineable.
pub fn inline_replace_not_inlineable(
    slot: u8,
    action_label: Option<&str>,
) -> Result<(), TranslateError> {
    let body = if let Some(label) = action_label {
        format!("Slot {slot} ({label}) is not inlineable.")
    } else {
        format!("Slot {slot} is not inlineable.")
    };
    show("Inline Replacement Skipped", &body, 3000)
}

fn show(summary: &str, body: &str, timeout_ms: u32) -> Result<(), TranslateError> {
    ensure_notification_application()?;
    notify_rust::Notification::new()
        .summary(summary)
        .body(body)
        .appname("clipt9n")
        .timeout(notify_rust::Timeout::Milliseconds(timeout_ms))
        .show()
        .map(|_| ())
        .map_err(notification_error)
}

fn notification_error<E: std::fmt::Display>(e: E) -> TranslateError {
    TranslateError::Config(format!("notification failed: {e}"))
}

fn translation_copied_body(
    action_label: &str,
    _translated: &str,
    _include_preview: bool,
) -> String {
    action_label.to_string()
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub(crate) fn error_presentation(err: &TranslateError) -> String {
    error_presentation_text(&err.to_string())
}

fn error_presentation_text(text: &str) -> String {
    let sanitized = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if sanitized.chars().count() <= ERROR_PRESENTATION_MAX_CHARS {
        sanitized
    } else {
        let bounded: String = sanitized
            .chars()
            .take(ERROR_PRESENTATION_MAX_CHARS.saturating_sub(1))
            .collect();
        format!("{bounded}…")
    }
}

/// Once-per-session warning flag. Set to true when `configure_notifications`
/// fails so the warn log fires exactly once, not on every notification attempt.
static NOTIFICATION_WARNED: AtomicBool = AtomicBool::new(false);

fn ensure_notification_application() -> Result<(), TranslateError> {
    let result = NOTIFICATION_APPLICATION_RESULT.get_or_init(|| {
        crate::platform::current()
            .configure_notifications()
            .map_err(|e| e.to_string())
    });
    match result {
        Ok(()) => Ok(()),
        Err(e) => {
            if !NOTIFICATION_WARNED.swap(true, Ordering::Relaxed) {
                tracing::warn!(error = %e, "notifications unavailable for this session");
            }
            Err(notification_error(e.clone()))
        }
    }
}

#[cfg(test)]
mod tests {
    // Notifications are inherently a side-effect on the user's session;
    // there's no headless way to assert delivery. We only verify that the
    // function compiles and the call doesn't panic when invoked from a
    // headless test runner. (`show()` may fail in CI; we accept that.)
    #[test]
    fn translation_copied_does_not_panic() {
        let action = crate::translator::Action::FixGrammar;
        let _ = super::result_copied(&action, "Fix grammar", "Fixed text.");
    }

    #[test]
    fn translation_notification_omits_result_text_by_default() {
        let body =
            super::translation_copied_body("Translate to Deutsch", "private medical text", false);
        assert_eq!(body, "Translate to Deutsch");
        assert!(!body.contains("medical"));
    }

    #[test]
    fn error_presentation_is_bounded_and_sanitized() {
        let message = format!("{}\u{1b}[31m\u{7}", "x".repeat(100 * 1024));
        let err = crate::error::TranslateError::Provider {
            status: 500,
            message,
        };
        let presented = super::error_presentation(&err);

        assert_eq!(
            presented.chars().count(),
            super::ERROR_PRESENTATION_MAX_CHARS
        );
        assert!(!presented
            .chars()
            .any(|c| c.is_control() && !c.is_whitespace()));
    }

    /// A 422 from an OpenAI-compatible gateway that echoes the request
    /// must never reach a notification: only the action and the status.
    #[test]
    fn failure_notification_never_includes_provider_body() {
        let err = crate::error::TranslateError::Provider {
            status: 422,
            message: r#"{"detail":"invalid input: 'my private diagnosis text'"}"#.into(),
        };
        let body = super::failure_body("Translate to English", &err.category());
        assert_eq!(
            body,
            "Translate to English failed — the provider rejected the request (422)"
        );
        assert!(!body.contains("private"));
        let selection = super::capitalize(&err.category());
        assert!(!selection.contains("private"));
    }

    #[test]
    fn only_a_translation_is_called_one() {
        use crate::translator::Action;
        let translate = Action::Translate {
            code: "de".into(),
            label: None,
        };
        assert_eq!(super::outcome_name(&translate), "Translation");
        for other in [
            Action::FixGrammar,
            Action::Rewrite,
            Action::Custom {
                instruction: "Shorten.".into(),
            },
        ] {
            assert_eq!(super::outcome_name(&other), "Result");
        }
    }

    #[test]
    fn inline_manual_paste_copy_is_neutral_about_why_verification_failed() {
        assert_eq!(
            super::INLINE_MANUAL_PASTE_BODY,
            "The original destination could not be verified. Paste the result manually."
        );
    }
}
