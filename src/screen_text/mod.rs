//! Reading text from a part of the screen.
//!
//! The user drags over an area, a tool or an overlay of the system takes the
//! picture, and an engine on this device recognises the text. This module
//! holds everything that decides *what* is read. It is portable;
//! `platform::screen` takes the picture and asks one engine once, and
//! `system.rs` puts the two together.
//!
//! Neither the picture nor the text may reach a log. Only durations, sizes,
//! counts and names of tools do.

pub mod languages;
pub mod layout;
mod numbers;
#[cfg(test)]
pub(crate) mod page_tests;
pub mod picture;
pub mod read;
mod system;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::error::TranslateError;
pub use picture::{Area, Grey, Rgb};
pub use system::SystemScreenReader;

/// Box of a word in pixels, origin at the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl Rect {
    fn overlaps(&self, other: &Rect) -> bool {
        self.r.min(other.r) > self.l.max(other.l) && self.b.min(other.b) > self.t.max(other.t)
    }

    /// How much of their width two boxes share. Below zero: the gap between them.
    fn shared_width(&self, other: &Rect) -> f32 {
        self.r.min(other.r) - self.l.max(other.l)
    }

    /// How much of their height two boxes share. Below zero: the gap between them.
    fn shared_height(&self, other: &Rect) -> f32 {
        self.b.min(other.b) - self.t.max(other.t)
    }

    /// Whether one stands below the other in a column.
    fn shares_column(&self, other: &Rect) -> bool {
        let narrower = (self.r - self.l).min(other.r - other.l);
        self.shared_height(other) <= 0.0 && self.shared_width(other) > 0.5 * narrower
    }

    fn grown(&self, by: f32) -> Rect {
        Rect {
            l: self.l - by,
            t: self.t - by,
            r: self.r + by,
            b: self.b + by,
        }
    }
}

/// How sure the engine is of a word. Each engine sets its own limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quality {
    Good,
    Doubtful,
    Bad,
    /// The engine doesn't say. Counts as readable.
    Unknown,
}

impl Quality {
    fn is_readable(self) -> bool {
        matches!(self, Quality::Good | Quality::Unknown)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OcrWord {
    pub text: String,
    pub rect: Rect,
    pub quality: Quality,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub words: Vec<OcrWord>,
    /// The only entry of `words` is a box around the whole line, as from
    /// Vision, not around the letters of one word.
    pub whole: bool,
}

/// One text recogniser of the system.
pub trait Engine {
    /// ISO 639-1 codes of the languages it can read now.
    fn installed(&self) -> Result<Vec<String>, ScreenTextError>;

    /// Languages one call can take. `usize::MAX` means that the engine finds
    /// the language by itself, so asking again in another order is pointless.
    fn at_once(&self) -> usize;

    /// Longest side of a picture it accepts.
    fn max_side(&self) -> usize {
        usize::MAX
    }

    /// Whether words come with a quality other than [`Quality::Unknown`].
    fn tells_quality(&self) -> bool {
        true
    }

    /// Dark text on a light page → words with boxes in pixels of `picture`.
    fn recognise(
        &mut self,
        picture: &Grey,
        languages: &[String],
    ) -> Result<Vec<OcrLine>, ScreenTextError>;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReadRequest {
    /// Languages of the system, then those of the picker. ISO 639-1.
    pub preferred: Vec<String>,
    /// Pixels per point of the display.
    pub scale: f32,
    /// Wait until the keys of the shortcut are up: a held key can disturb the
    /// capture tool.
    pub from_shortcut: bool,
    /// Time for our window or the tray menu to disappear from the screen.
    pub settle: Duration,
}

/// Handed to the worker that reads.
pub struct ReadControl {
    cancelled: Arc<AtomicBool>,
    captured: Box<dyn Fn() + Send>,
}

impl ReadControl {
    pub fn new(cancelled: Arc<AtomicBool>, captured: impl Fn() + Send + 'static) -> Self {
        Self {
            cancelled,
            captured: Box::new(captured),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancelled
    }

    /// The user has chosen the area; what follows needs no pointer.
    pub fn captured(&self) {
        (self.captured)();
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ScreenText {
    pub text: String,
    /// At least a tenth of the characters are doubtful.
    pub doubtful: bool,
    /// Letters are left that no look could read, or the time was over.
    pub missing: bool,
    /// The language of the text, if it was detected and can't be read here.
    pub not_installed: Option<String>,
}

impl std::fmt::Debug for ScreenText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenText")
            .field("chars", &self.text.chars().count())
            .field("doubtful", &self.doubtful)
            .field("missing", &self.missing)
            .field("not_installed", &self.not_installed)
            .finish()
    }
}

/// Something to install, and the command where the distribution is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub what: String,
    pub command: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Capture,
    Recognise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenTextError {
    Cancelled,
    /// macOS: the user hasn't allowed the app to read the screen.
    NoAccess,
    NoCaptureTool(Install),
    NoTextEngine(Install),
    /// Tesseract is there, but no language for it.
    NoTextLanguage(Install),
    NoLanguages,
    NothingFound {
        looked_for: Vec<String>,
    },
    Unreadable {
        installed: Vec<String>,
    },
    TimedOut,
    /// The window of the screenshot tool was open already.
    ToolIsOpen,
    /// A key other than Esc ended the selection. The tool on X11 takes any.
    KeyPressed,
    Failed(Stage),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenAccess {
    Allowed,
    Missing,
}

/// What the app needs from the system to read the screen.
pub trait ScreenReader: Send + Sync {
    /// Always [`ScreenAccess::Allowed`] on Windows and Linux.
    fn access(&self) -> ScreenAccess;

    /// macOS: the system's dialog, then its settings page.
    fn request_access(&self);

    fn open_language_settings(&self) -> Result<(), TranslateError>;

    /// Which window is in front, only good for comparing. `None` if unknown.
    fn front_window(&self) -> Option<u64>;

    /// Whether our own window gets the focus when it is shown next.
    fn wants_focus(&self, wants: bool);

    /// Give our own window the focus, which can be seen already.
    fn take_focus(&self);

    /// Whether our own window is the one in front. `None` if the system
    /// doesn't tell, or if winit is never wrong about it there.
    fn is_in_front(&self) -> Option<bool>;

    /// `false` as long as a key is known to be down.
    fn keys_released(&self) -> bool;

    /// Let the user choose an area and read it. Blocks until the text is there.
    fn read(
        &self,
        request: &ReadRequest,
        control: &ReadControl,
    ) -> Result<ScreenText, ScreenTextError>;
}

// ---------------------------------------------------------------- messages

/// The systems differ in what the user can do when something goes wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    MacOs,
    Windows,
    Linux,
}

/// What a button of the picker asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenAction {
    /// Choose an area, for the first time or again.
    Start,
    /// Ask macOS for access and open its settings page.
    AllowAccess,
    CopyCommand,
    OpenLanguageSettings,
}

/// Why there is no text, shown in the empty picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenProblem {
    pub title: &'static str,
    pub body: String,
    /// Shell command that solves it.
    pub command: Option<String>,
    /// Buttons with their labels, the most helpful one first.
    pub actions: Vec<(ScreenAction, &'static str)>,
}

const TRY_AGAIN: (ScreenAction, &str) = (ScreenAction::Start, "Try again");

impl ScreenProblem {
    /// `None` if the user cancelled: there is nothing to explain.
    /// `access_asked` is whether macOS has been asked in this run.
    pub fn new(error: &ScreenTextError, system: System, access_asked: bool) -> Option<Self> {
        let problem = |title, body: &str, first: Option<(ScreenAction, &'static str)>| Self {
            title,
            body: body.to_string(),
            command: None,
            actions: first.into_iter().chain([TRY_AGAIN]).collect(),
        };
        let install = |title, install: &Install| {
            let (body, copy) = match &install.command {
                Some(command) => (
                    format!("Install {}, then try again: {command}", install.what),
                    Some((ScreenAction::CopyCommand, "Copy command")),
                ),
                None => (format!("Install {}, then try again.", install.what), None),
            };
            Self {
                command: install.command.clone(),
                ..problem(title, &body, copy)
            }
        };
        Some(match error {
            ScreenTextError::Cancelled => return None,
            ScreenTextError::NoAccess if !access_asked => Self {
                actions: vec![(ScreenAction::AllowAccess, "Allow screen access…")],
                ..problem(
                    "Allow clipt9n to read the screen",
                    "macOS calls this Screen Recording, or Screen & System Audio Recording. \
                     clipt9n takes one picture of the area you drag over, reads the text on \
                     this Mac and deletes the picture. It is never sent or saved.",
                    None,
                )
            },
            ScreenTextError::NoAccess => problem(
                "Screen access is still off",
                "Turn on clipt9n in System Settings, Privacy & Security, Screen & System Audio \
                 Recording (on older versions Screen Recording). If it is already on, remove it \
                 with − and add it again with +. Then quit clipt9n and open it again.",
                Some((ScreenAction::AllowAccess, "Open System Settings")),
            ),
            ScreenTextError::NoCaptureTool(tool) => install("A screenshot tool is missing", tool),
            ScreenTextError::NoTextEngine(tool) => install("Text recognition is missing", tool),
            ScreenTextError::NoTextLanguage(language) => {
                install("Text recognition has no language", language)
            }
            ScreenTextError::NoLanguages => problem(
                "Windows can't read text yet",
                "Add a language with optical character recognition in Windows language \
                 settings, then try again.",
                Some((ScreenAction::OpenLanguageSettings, "Open language settings")),
            ),
            ScreenTextError::NothingFound { looked_for } => {
                let mut body =
                    "Drag closely around the words. If they are small, zoom in first.".to_string();
                if system != System::MacOs && !looked_for.is_empty() {
                    let names = languages::listed(looked_for);
                    body.push_str(&format!(" clipt9n looked for {names}."));
                }
                problem("No text found", &body, None)
            }
            ScreenTextError::Unreadable { installed } => {
                let body = if system == System::MacOs {
                    "It may be too small or blurred, or in a language macOS can't read. Zoom in \
                     and try again."
                        .to_string()
                } else {
                    format!(
                        "It may be too small or blurred, or in a language that isn't installed \
                         for text recognition (installed: {}).",
                        languages::listed(installed)
                    )
                };
                problem("The text couldn't be read", &body, None)
            }
            ScreenTextError::TimedOut => {
                problem("Reading took too long", "Try a smaller area.", None)
            }
            ScreenTextError::ToolIsOpen => problem(
                "The screen couldn't be read",
                "Close the open screenshot window, then try again.",
                None,
            ),
            ScreenTextError::KeyPressed => {
                problem("A key stopped the selection", "Drag again.", None)
            }
            ScreenTextError::Failed(stage) => {
                let what = match stage {
                    Stage::Capture => "screenshot tool",
                    Stage::Recognise => "text recognition",
                };
                problem(
                    "The screen couldn't be read",
                    &format!("The {what} stopped unexpectedly. Try again."),
                    None,
                )
            }
        })
    }
}

impl ScreenText {
    /// The line in warning colour under the preview.
    pub fn note(&self, system: System) -> Option<String> {
        let mut note = match &self.not_installed {
            Some(code) => {
                let name = languages::name(code);
                if system == System::MacOs {
                    return Some(format!(
                        "This macOS version can't read {name}. Words may be wrong or missing."
                    ));
                } else {
                    format!(
                        "{name} isn't installed for text recognition, so some letters may be \
                         wrong."
                    )
                }
            }
            None if self.doubtful => {
                "Some words were hard to read. Check them before you send.".to_string()
            }
            None => String::new(),
        };
        if self.missing {
            if !note.is_empty() {
                note.push(' ');
            }
            note.push_str("Some text may be missing.");
        }
        (!note.is_empty()).then_some(note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(list: &str) -> Vec<String> {
        list.split_whitespace().map(ToString::to_string).collect()
    }

    fn problem(error: ScreenTextError, system: System) -> ScreenProblem {
        ScreenProblem::new(&error, system, false).unwrap()
    }

    fn labels(problem: &ScreenProblem) -> Vec<&str> {
        problem.actions.iter().map(|(_, label)| *label).collect()
    }

    #[test]
    fn nothing_found_names_the_languages_where_they_can_be_installed() {
        let error = ScreenTextError::NothingFound {
            looked_for: codes("en de"),
        };
        let linux = problem(error.clone(), System::Linux);
        assert_eq!(linux.title, "No text found");
        assert_eq!(
            linux.body,
            "Drag closely around the words. If they are small, zoom in first. clipt9n looked \
             for English and German."
        );
        assert_eq!(labels(&linux), ["Try again"]);
        assert_eq!(problem(error.clone(), System::Windows), linux);
        assert_eq!(
            problem(error, System::MacOs).body,
            "Drag closely around the words. If they are small, zoom in first."
        );
    }

    #[test]
    fn unreadable_text() {
        let error = ScreenTextError::Unreadable {
            installed: codes("en de"),
        };
        let linux = problem(error.clone(), System::Linux);
        assert_eq!(linux.title, "The text couldn't be read");
        assert_eq!(
            linux.body,
            "It may be too small or blurred, or in a language that isn't installed for text \
             recognition (installed: English and German)."
        );
        assert_eq!(
            problem(error, System::MacOs).body,
            "It may be too small or blurred, or in a language macOS can't read. Zoom in and try \
             again."
        );
    }

    #[test]
    fn screen_access_before_and_after_asking() {
        let before = ScreenProblem::new(&ScreenTextError::NoAccess, System::MacOs, false).unwrap();
        assert_eq!(before.title, "Allow clipt9n to read the screen");
        assert_eq!(
            before.actions,
            [(ScreenAction::AllowAccess, "Allow screen access…")]
        );
        assert!(before.body.ends_with("It is never sent or saved."));
        let after = ScreenProblem::new(&ScreenTextError::NoAccess, System::MacOs, true).unwrap();
        assert_eq!(after.title, "Screen access is still off");
        assert_eq!(labels(&after), ["Open System Settings", "Try again"]);
        assert!(after.body.contains("remove it with − and add it again"));
    }

    #[test]
    fn missing_tools_come_with_the_command_if_it_is_known() {
        let maim = Install {
            what: "maim".into(),
            command: Some("sudo apt install maim".into()),
        };
        let shown = problem(ScreenTextError::NoCaptureTool(maim.clone()), System::Linux);
        assert_eq!(shown.title, "A screenshot tool is missing");
        assert_eq!(
            shown.body,
            "Install maim, then try again: sudo apt install maim"
        );
        assert_eq!(shown.command.as_deref(), Some("sudo apt install maim"));
        assert_eq!(labels(&shown), ["Copy command", "Try again"]);
        let unknown = Install {
            command: None,
            ..maim
        };
        let shown = problem(ScreenTextError::NoTextEngine(unknown), System::Linux);
        assert_eq!(shown.title, "Text recognition is missing");
        assert_eq!(shown.body, "Install maim, then try again.");
        assert_eq!(labels(&shown), ["Try again"]);
        let language = Install {
            what: "a language for Tesseract".into(),
            command: Some("sudo apt install tesseract-ocr-eng".into()),
        };
        let shown = problem(ScreenTextError::NoTextLanguage(language), System::Linux);
        assert_eq!(shown.title, "Text recognition has no language");
        assert_eq!(
            shown.body,
            "Install a language for Tesseract, then try again: \
             sudo apt install tesseract-ocr-eng"
        );
        assert_eq!(labels(&shown), ["Copy command", "Try again"]);
    }

    #[test]
    fn the_other_problems_say_what_to_do() {
        let languages = problem(ScreenTextError::NoLanguages, System::Windows);
        assert_eq!(languages.title, "Windows can't read text yet");
        assert_eq!(labels(&languages), ["Open language settings", "Try again"]);
        let late = problem(ScreenTextError::TimedOut, System::Linux);
        assert_eq!(
            (late.title, late.body.as_str()),
            ("Reading took too long", "Try a smaller area.")
        );
        let open = problem(ScreenTextError::ToolIsOpen, System::Linux);
        assert_eq!(
            open.body,
            "Close the open screenshot window, then try again."
        );
        let key = problem(ScreenTextError::KeyPressed, System::Linux);
        assert_eq!(key.title, "A key stopped the selection");
        assert_eq!(labels(&key), ["Try again"]);
        for (stage, what) in [
            (Stage::Capture, "The screenshot tool"),
            (Stage::Recognise, "The text recognition"),
        ] {
            let failed = problem(ScreenTextError::Failed(stage), System::Linux);
            assert_eq!(failed.title, "The screen couldn't be read");
            assert_eq!(
                failed.body,
                format!("{what} stopped unexpectedly. Try again.")
            );
        }
        let cancelled = ScreenTextError::Cancelled;
        assert_eq!(ScreenProblem::new(&cancelled, System::Linux, false), None);
    }

    #[test]
    fn notes_under_the_preview() {
        let read = |not_installed: Option<&str>, doubtful, missing| ScreenText {
            text: "text".into(),
            doubtful,
            missing,
            not_installed: not_installed.map(Into::into),
        };
        let note = |read: ScreenText| read.note(System::Linux);
        assert_eq!(note(read(None, false, false)), None);
        assert_eq!(
            note(read(None, true, false)).unwrap(),
            "Some words were hard to read. Check them before you send."
        );
        assert_eq!(
            note(read(None, false, true)).unwrap(),
            "Some text may be missing."
        );
        assert_eq!(
            note(read(Some("de"), true, true)).unwrap(),
            "German isn't installed for text recognition, so some letters may be wrong. Some \
             text may be missing."
        );
        for missing in [false, true] {
            assert_eq!(
                read(Some("tr"), true, missing).note(System::MacOs).unwrap(),
                "This macOS version can't read Turkish. Words may be wrong or missing."
            );
        }
    }

    #[test]
    fn debug_output_contains_no_text() {
        let read = ScreenText {
            text: "secret".into(),
            doubtful: false,
            missing: false,
            not_installed: None,
        };
        assert!(!format!("{read:?}").contains("secret"));
    }
}
