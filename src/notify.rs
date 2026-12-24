//! OS notifications.

use crate::error::TranslateError;
use crate::platform::{NoWrite, Platform};
use crate::translator::Action;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

const ERROR_PRESENTATION_MAX_CHARS: usize = 512;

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

/// Body for a result that looks damaged. What looks damaged is part of the
/// user's text, so only the window shows it.
pub(crate) fn check_body(action_label: &str) -> String {
    format!("{action_label} — check it in Held work before you use it")
}

/// Tell the user a hidden job's result or failure is waiting as held work
/// (one notification per hidden completion that needs action). The body
/// names the action, never the text.
pub fn held_work(summary: &str, body: &str) -> Result<(), TranslateError> {
    show(summary, body, 4000)
}

/// Show a selected-text capture failure toast.
pub fn selection_capture_failed(err: &TranslateError) -> Result<(), TranslateError> {
    show("No selected text read", &capitalize(&err.category()), 3000)
}

/// The text before a replacement was copied from held work.
pub fn original_copied(action_label: &str) -> Result<(), TranslateError> {
    show("Original text copied", action_label, 3500)
}

/// "Copy last replaced text" didn't reach the clipboard.
pub fn original_not_copied() -> Result<(), TranslateError> {
    show(
        "Original text not copied",
        "Couldn't write to the clipboard. Try again.",
        4000,
    )
}

/// How an inline replacement ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Replacement {
    /// Written through the OS and read back.
    InPlace,
    /// The app no longer has the old text selected.
    Pasted,
    /// The keystroke was sent, but the app can't confirm that it took the
    /// text. `hint`: the user wasn't told so yet.
    PasteSent {
        hint: bool,
    },
    /// Written through the OS, but the text wasn't found afterwards. The
    /// original is in held work.
    Unconfirmed {
        result_copied: bool,
    },
    /// The old text was still selected a moment after the paste. The app
    /// ignored it, or is slow.
    NotAccepted,
    // For all others, the selection is untouched.
    /// Another window or selection, or a key is held.
    Changed,
    /// Another program had the clipboard open, so nothing was pasted.
    ClipboardInUse,
    NotHere(NoWrite),
    NothingToChange {
        action: String,
    },
    Held {
        action: String,
        reason: &'static str,
    },
    /// The result looks damaged. It is held, and the clipboard is untouched
    /// as well.
    Flagged {
        action: String,
    },
}

impl Replacement {
    /// For the log.
    pub fn name(&self) -> &'static str {
        match self {
            Self::InPlace => "replaced in place",
            Self::Pasted => "pasted",
            Self::PasteSent { .. } => "paste sent, not confirmed",
            Self::Unconfirmed { .. } => "written, not confirmed",
            Self::Changed => "copied: window or selection changed",
            Self::ClipboardInUse => "copied: clipboard in use",
            Self::NotHere(NoWrite::Unsafe) => "copied: no safe way to write",
            Self::NotHere(NoWrite::BuiltInTerminal) => "copied: app with a built-in terminal",
            Self::NotHere(NoWrite::Objects) => "copied: selection holds more than text",
            Self::NotHere(NoWrite::NoAnswer) => "copied: app didn't answer",
            Self::NotHere(NoWrite::NotAnnounced) => "copied: maybe nothing is selected",
            Self::NotHere(NoWrite::OneLine) => "copied: several lines, one-line field",
            Self::NotAccepted => "pasted, old text still selected",
            Self::NothingToChange { .. } => "result equals the source",
            Self::Held { .. } => "held",
            Self::Flagged { .. } => "held: maybe damaged",
        }
    }

    /// Title and body, without a word of the source or the result. `None`:
    /// the user sees it happen.
    fn notification(&self) -> Option<(&'static str, String)> {
        let copied = |why: &str| {
            let body = format!("{why} Paste the result where you need it.");
            Some(("Result copied", body))
        };
        match self {
            Self::InPlace | Self::Pasted | Self::PasteSent { hint: false } => None,
            Self::PasteSent { hint: true } => Some((
                "Check the replaced text",
                "This app can't confirm a paste. If the text did not change, paste it yourself. The result is on your clipboard."
                    .into(),
            )),
            Self::Unconfirmed { result_copied } => Some((
                "Check the replaced text",
                if *result_copied {
                    "The app did not confirm the change. The result is on your clipboard, the original text is in Held work."
                } else {
                    "The app did not confirm the change. The result and the original text are in Held work."
                }
                .into(),
            )),
            Self::Changed => {
                copied("The window or the selection changed, so nothing was replaced.")
            }
            Self::ClipboardInUse => {
                copied("Another program was using the clipboard, so nothing was replaced.")
            }
            Self::NotHere(NoWrite::Objects) => {
                copied("The selection contains pictures or tables that replacing would delete.")
            }
            Self::NotHere(NoWrite::BuiltInTerminal) => {
                copied("This app has a built-in terminal, so clipt9n doesn't paste here.")
            }
            Self::NotHere(NoWrite::NoAnswer) => {
                copied("The app didn't answer, so nothing was replaced.")
            }
            Self::NotHere(NoWrite::NotAnnounced) => Some((
                "Result copied",
                "clipt9n can't tell whether this text is selected. Select the text again with the mouse or keyboard and repeat, or paste the result yourself."
                    .into(),
            )),
            Self::NotHere(NoWrite::OneLine) => {
                copied("The result has several lines, but this field takes only one.")
            }
            Self::NotHere(NoWrite::Unsafe) => copied("clipt9n can't safely replace text here."),
            Self::NotAccepted => Some((
                "Check the replaced text",
                "The app may not have accepted the paste. If the old text is still there, paste the result yourself."
                    .into(),
            )),
            Self::NothingToChange { action } => Some((
                "Nothing to change",
                format!("{action}: the text stays as it is."),
            )),
            Self::Held { action, reason } => Some(("Result held", format!("{action} — {reason}"))),
            Self::Flagged { action } => Some(("Result not pasted", check_body(action))),
        }
    }

    /// The same for a result without the formatting of the selection. Of a
    /// held one the user is told when they copy it.
    fn notification_without_formatting(&self) -> Option<(&'static str, String)> {
        match self {
            Self::InPlace
            | Self::NothingToChange { .. }
            | Self::Held { .. }
            | Self::Flagged { .. }
            | Self::Unconfirmed { .. } => self.notification(),
            _ => Some(match self.notification() {
                Some((title, body)) => (title, format!("{body} Its formatting could not be kept.")),
                None => (
                    "Replaced without formatting",
                    "The formatting or links of the text could not be kept. Undo brings the original back."
                        .into(),
                ),
            }),
        }
    }
}

/// Tell the user how a replacement ended, unless they see it.
pub fn replacement(outcome: &Replacement, lost_formatting: bool) -> Result<(), TranslateError> {
    let notification = if lost_formatting {
        outcome.notification_without_formatting()
    } else {
        outcome.notification()
    };
    match notification {
        Some((title, body)) => show(title, &body, 5000),
        None => Ok(()),
    }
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

pub(crate) fn capitalize(text: &str) -> String {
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
    fn a_replacement_says_if_the_formatting_is_lost() {
        use super::Replacement::*;
        let action = || "Fix grammar".to_string();
        for outcome in [Pasted, PasteSent { hint: false }] {
            assert_eq!(outcome.notification(), None);
            let (title, body) = outcome.notification_without_formatting().unwrap();
            assert_eq!(title, "Replaced without formatting");
            assert_eq!(
                body,
                "The formatting or links of the text could not be kept. Undo brings the original \
                 back."
            );
        }
        for outcome in [PasteSent { hint: true }, Changed, ClipboardInUse] {
            let (title, body) = outcome.notification().unwrap();
            let expected = (title, format!("{body} Its formatting could not be kept."));
            assert_eq!(outcome.notification_without_formatting(), Some(expected));
        }
        // Nothing was replaced, or not yet.
        for outcome in [
            InPlace,
            NothingToChange { action: action() },
            Flagged { action: action() },
        ] {
            let plain = outcome.notification();
            assert_eq!(outcome.notification_without_formatting(), plain);
        }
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
    fn every_replacement_outcome_has_its_text_or_is_silent() {
        use super::{NoWrite, Replacement};
        let action = || "Fix grammar".to_string();
        let table = [
            (Replacement::InPlace, None),
            (Replacement::Pasted, None),
            (Replacement::PasteSent { hint: false }, None),
            (
                Replacement::PasteSent { hint: true },
                Some((
                    "Check the replaced text",
                    "This app can't confirm a paste. If the text did not change, paste it yourself. The result is on your clipboard.",
                )),
            ),
            (
                Replacement::Unconfirmed { result_copied: true },
                Some((
                    "Check the replaced text",
                    "The app did not confirm the change. The result is on your clipboard, the original text is in Held work.",
                )),
            ),
            (
                Replacement::Unconfirmed { result_copied: false },
                Some((
                    "Check the replaced text",
                    "The app did not confirm the change. The result and the original text are in Held work.",
                )),
            ),
            (
                Replacement::Changed,
                Some((
                    "Result copied",
                    "The window or the selection changed, so nothing was replaced. Paste the result where you need it.",
                )),
            ),
            (
                Replacement::ClipboardInUse,
                Some((
                    "Result copied",
                    "Another program was using the clipboard, so nothing was replaced. Paste the result where you need it.",
                )),
            ),
            (
                Replacement::NotHere(NoWrite::Objects),
                Some((
                    "Result copied",
                    "The selection contains pictures or tables that replacing would delete. Paste the result where you need it.",
                )),
            ),
            (
                Replacement::NotHere(NoWrite::BuiltInTerminal),
                Some((
                    "Result copied",
                    "This app has a built-in terminal, so clipt9n doesn't paste here. Paste the result where you need it.",
                )),
            ),
            (
                Replacement::NotHere(NoWrite::NoAnswer),
                Some((
                    "Result copied",
                    "The app didn't answer, so nothing was replaced. Paste the result where you need it.",
                )),
            ),
            (
                Replacement::NotHere(NoWrite::NotAnnounced),
                Some((
                    "Result copied",
                    "clipt9n can't tell whether this text is selected. Select the text again with the mouse or keyboard and repeat, or paste the result yourself.",
                )),
            ),
            (
                Replacement::NotHere(NoWrite::OneLine),
                Some((
                    "Result copied",
                    "The result has several lines, but this field takes only one. Paste the result where you need it.",
                )),
            ),
            (
                Replacement::NotHere(NoWrite::Unsafe),
                Some((
                    "Result copied",
                    "clipt9n can't safely replace text here. Paste the result where you need it.",
                )),
            ),
            (
                Replacement::NotAccepted,
                Some((
                    "Check the replaced text",
                    "The app may not have accepted the paste. If the old text is still there, paste the result yourself.",
                )),
            ),
            (
                Replacement::NothingToChange { action: action() },
                Some(("Nothing to change", "Fix grammar: the text stays as it is.")),
            ),
            (
                Replacement::Held {
                    action: action(),
                    reason: crate::ui::result::CLIPBOARD_CHANGED,
                },
                Some((
                    "Result held",
                    "Fix grammar — You copied something else meanwhile — result held",
                )),
            ),
            (
                Replacement::Flagged { action: action() },
                Some((
                    "Result not pasted",
                    "Fix grammar — check it in Held work before you use it",
                )),
            ),
        ];
        for (outcome, expected) in table {
            let shown = outcome.notification();
            let shown = shown.as_ref().map(|(title, body)| (*title, body.as_str()));
            assert_eq!(shown, expected, "{}", outcome.name());
        }
    }
}
