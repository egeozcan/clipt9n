use std::fmt;

/// Maximum number of characters emitted when an error is formatted for a
/// user-facing surface or structured log field.
pub const ERROR_DISPLAY_MAX_CHARS: usize = 512;

/// Unified error type for all translator operations.
///
/// Dynamic values remain available structurally for programmatic handling,
/// while `Display` is bounded and control-character sanitized because it is
/// used directly by notifications, stderr, and tracing fields.
#[derive(Debug)]
pub enum TranslateError {
    EmptyOrNonTextClipboard,
    MissingApiKey {
        env_var: String,
    },
    Config(String),
    Template(String),
    Network(String),
    Provider {
        status: u16,
        message: String,
    },
    RateLimited,
    /// No connection within the time limit.
    Timeout,
    /// The provider has the request, but sent nothing for this long.
    NoReply {
        seconds: u64,
    },
    /// The provider took the request, but the connection ended before the
    /// reply was complete.
    BrokeOff,
    /// The model stopped at its output limit, so the reply is only the
    /// first part of the answer. Never delivered as a result.
    IncompleteReply,
    /// The model (or the provider's content filter) declined the request.
    Declined,
    /// The model answered with nothing.
    EmptyReply,
    UnsupportedLanguage(String),
    InvalidClipboard(String),
    AccessibilityPermissionDenied,
    Internal(String),
    Glossary(String),
    History(String),
    SetupWizard(String),
    /// A file the app was about to write or remove changed on disk since
    /// it was loaded (`app::atomic`). Nothing was written; the payload is
    /// the path for display.
    FileConflict(String),
    /// Selection capture refused before copying: the clipboard holds
    /// something (files, several items, an app's own format) that a copy
    /// and restore would degrade.
    ClipboardNotPlain,
    /// Another app wrote to the clipboard while the selection was being
    /// copied. Neither the restore nor the send happened.
    ClipboardChangedDuringCapture,
    /// The focused field hides its text (a password field).
    ProtectedField,
    NoSelectedText,
    /// The app says that nothing is selected, yet a copy brought one line.
    /// Editors copy the line of the caret like that, so it is not replaced.
    /// But an app may also be wrong about its selection.
    AppReportsNoSelection,
    /// Selections can't be read or replaced here at all. The text says why,
    /// is fixed, and may be shown anywhere.
    SelectionUnsupported(&'static str),
    /// A key of the shortcut was held for too long to send another
    /// keystroke.
    KeysHeld,
}

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let raw = match self {
            Self::EmptyOrNonTextClipboard => "clipboard is empty or not text".to_string(),
            Self::MissingApiKey { env_var } => {
                format!("API key not found: set {env_var} or run setup wizard")
            }
            Self::Config(message) => format!("config error: {message}"),
            Self::Template(message) => format!("template error: {message}"),
            Self::Network(message) => format!("network error: {message}"),
            Self::Provider { status, message } => {
                format!("provider error ({status}): {message}")
            }
            Self::RateLimited => "rate limited; try again later".to_string(),
            Self::Timeout => "translation timed out".to_string(),
            Self::NoReply { seconds } => format!(
                "the provider sent nothing for {seconds} s; if this model needs longer, raise Timeout in Settings"
            ),
            Self::BrokeOff => {
                "the connection to the provider broke off before the reply was complete".to_string()
            }
            Self::IncompleteReply => "the reply was cut off at the model's length limit, so it was not used; try again with a shorter text".to_string(),
            Self::Declined => "the provider declined to process this text".to_string(),
            Self::EmptyReply => {
                "the model returned an empty reply, so nothing was copied".to_string()
            }
            Self::UnsupportedLanguage(code) => format!(
                "unsupported language code '{code}'; add a slot to [languages] in config.toml"
            ),
            Self::InvalidClipboard(message) => {
                format!("invalid clipboard contents: {message}")
            }
            Self::AccessibilityPermissionDenied => "macOS Accessibility permission not granted; the global hotkey cannot be registered without it. Open System Settings → Privacy & Security → Accessibility and enable clipt9n.".to_string(),
            Self::Internal(message) => format!("internal error: {message}"),
            Self::Glossary(message) => format!("glossary error: {message}"),
            Self::History(message) => format!("history error: {message}"),
            Self::SetupWizard(message) => format!("setup wizard error: {message}"),
            Self::FileConflict(path) => format!(
                "{path} changed on disk since it was loaded; nothing was saved"
            ),
            Self::ClipboardNotPlain => "the clipboard holds content that clipt9n can't put back, so it was left untouched".to_string(),
            Self::ClipboardChangedDuringCapture => "another app changed the clipboard while the selection was being copied; nothing was sent and the clipboard was left as is".to_string(),
            Self::ProtectedField => "this field is protected, so its text was not read".to_string(),
            Self::NoSelectedText => "no text is selected".to_string(),
            Self::AppReportsNoSelection => "the app says that nothing is selected; if that is wrong, copy the text yourself".to_string(),
            Self::SelectionUnsupported(why) => why.to_string(),
            Self::KeysHeld => "a key is still pressed; release all keys and try again".to_string(),
        };
        f.write_str(&bounded_sanitized(&raw))
    }
}

impl std::error::Error for TranslateError {}

impl TranslateError {
    /// A fixed, content-free category for surfaces that leave the app's
    /// own windows (OS notifications) or routine logs. Never includes a
    /// provider response body, source/result text, or any other dynamic
    /// payload — only the HTTP status code, which is a number.
    pub fn category(&self) -> String {
        match self {
            Self::EmptyOrNonTextClipboard => "the clipboard is empty or not text".into(),
            Self::MissingApiKey { .. } => "no API key is set".into(),
            Self::Config(_) => "the configuration is invalid".into(),
            Self::Template(_) => "the prompt template is invalid".into(),
            Self::Network(_) => "the provider couldn't be reached".into(),
            Self::Provider {
                status: 401 | 403, ..
            } => "the provider rejected the API key".into(),
            Self::Provider { status: 404, .. } => {
                "the model or endpoint was not found (404)".into()
            }
            Self::Provider { status: 429, .. } | Self::RateLimited => {
                "rate limited or out of credits".into()
            }
            Self::Provider { status, .. } if *status >= 500 => {
                format!("the provider had a server error ({status})")
            }
            Self::Provider { status, .. } => {
                format!("the provider rejected the request ({status})")
            }
            Self::Timeout => "the request timed out".into(),
            Self::NoReply { seconds } => format!("the provider sent nothing for {seconds} s"),
            Self::BrokeOff => "the connection to the provider broke off".into(),
            Self::IncompleteReply => "the reply was cut off at the model's length limit".into(),
            Self::Declined => "the provider declined to process the text".into(),
            Self::EmptyReply => "the model returned an empty reply".into(),
            Self::UnsupportedLanguage(_) => "the language is not configured".into(),
            Self::InvalidClipboard(_) => "the clipboard contents are invalid".into(),
            Self::AccessibilityPermissionDenied => "Accessibility permission is not granted".into(),
            Self::Internal(_) => "an internal error occurred".into(),
            Self::Glossary(_) => "the glossary could not be used".into(),
            Self::History(_) => "History could not be updated".into(),
            Self::SetupWizard(_) => "setup could not finish".into(),
            Self::FileConflict(_) => "a file changed on disk; nothing was saved".into(),
            Self::ClipboardNotPlain => {
                "the clipboard holds content that clipt9n can't put back".into()
            }
            Self::ClipboardChangedDuringCapture => {
                "another app changed the clipboard during the copy".into()
            }
            Self::ProtectedField => "the field is protected".into(),
            Self::NoSelectedText => "no text is selected".into(),
            Self::AppReportsNoSelection => {
                "the app says that nothing is selected; if that is wrong, copy the text yourself"
                    .into()
            }
            Self::SelectionUnsupported(why) => why.trim_end_matches('.').into(),
            Self::KeysHeld => "a key was still pressed".into(),
        }
    }
}

fn bounded_sanitized(text: &str) -> String {
    let sanitized = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if sanitized.chars().count() <= ERROR_DISPLAY_MAX_CHARS {
        sanitized
    } else {
        let bounded: String = sanitized
            .chars()
            .take(ERROR_DISPLAY_MAX_CHARS.saturating_sub(1))
            .collect();
        format!("{bounded}…")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_display_is_bounded_and_has_no_non_whitespace_controls() {
        let err = TranslateError::Provider {
            status: 500,
            message: format!("{}\u{1b}[31m\u{7}", "x".repeat(100 * 1024)),
        };

        let displayed = err.to_string();

        assert_eq!(displayed.chars().count(), ERROR_DISPLAY_MAX_CHARS);
        assert!(!displayed
            .chars()
            .any(|c| c.is_control() && !c.is_whitespace()));
        assert!(displayed.starts_with("provider error (500):"));
    }

    #[test]
    fn display_strings_are_user_facing() {
        assert_eq!(
            TranslateError::EmptyOrNonTextClipboard.to_string(),
            "clipboard is empty or not text"
        );
        assert_eq!(
            TranslateError::MissingApiKey {
                env_var: "ANTHROPIC_API_KEY".into()
            }
            .to_string(),
            "API key not found: set ANTHROPIC_API_KEY or run setup wizard"
        );
        assert_eq!(
            TranslateError::Provider {
                status: 503,
                message: "service unavailable".into()
            }
            .to_string(),
            "provider error (503): service unavailable"
        );
        assert_eq!(
            TranslateError::UnsupportedLanguage("fr".into()).to_string(),
            "unsupported language code 'fr'; add a slot to [languages] in config.toml"
        );
        assert_eq!(
            TranslateError::Glossary("malformed entry at line 5".into()).to_string(),
            "glossary error: malformed entry at line 5"
        );
        assert_eq!(
            TranslateError::History("encrypted db unreadable".into()).to_string(),
            "history error: encrypted db unreadable"
        );
        assert_eq!(
            TranslateError::SetupWizard("keychain unavailable".into()).to_string(),
            "setup wizard error: keychain unavailable"
        );
    }
}
