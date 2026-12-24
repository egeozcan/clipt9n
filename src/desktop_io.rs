//! Safe, testable boundary for selected-text capture and in-place
//! replacement.
//!
//! The rule for every write into another app: the same window (and the
//! same control, where the OS names it) still has the focus, and the text
//! selected there was read again and equals the captured source. On Windows
//! and X11, no key may be held either that would change the keystroke; on
//! macOS a keystroke brings its own modifiers, so that isn't asked.
//! Whatever can't be established counts as "no".

use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::error::TranslateError;
use crate::markup::Template;
use crate::platform::selection::with_lf;
use crate::platform::{
    Chord, ChordResult, CopiedHtml, DestinationIdentity, Gestures, NativeSelection, NativeWrite,
    NoWrite, Platform, RichClipboard, SelectionRead,
};
use crate::state::SelectionMode;

mod own_keys;
#[cfg(test)]
mod selection_tests;

pub use own_keys::may_be_own_keystroke;

/// Where a selection was captured, and how to make sure it is still there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopTarget {
    identity: Option<DestinationIdentity>,
    recheck: Recheck,
    /// The text came from a copy whose HTML has paragraphs.
    has_paragraphs: bool,
}

/// How the selected text is read a second time before anything is written.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Recheck {
    /// Through the OS; text and range must match.
    Native { range: Option<(usize, usize)> },
    /// By another synthetic copy; the text must match.
    Copy,
    /// Not at all: nothing may be written here.
    Never(NoWrite),
}

impl DesktopTarget {
    /// Where something may be written, if that place can be found again.
    fn exact_identity(&self) -> Option<&DestinationIdentity> {
        self.identity
            .as_ref()
            .filter(|identity| identity.is_exact())
    }

    /// Whether an empty line at the end of the text may stand for the space
    /// after a paragraph.
    pub fn has_paragraphs(&self) -> bool {
        self.has_paragraphs
    }

    /// The app this is in, for things to be said once per app.
    pub fn app_key(&self) -> Option<u64> {
        self.identity.as_ref().map(DestinationIdentity::app_key)
    }

    #[cfg(test)]
    pub(crate) fn for_test(process_id: i32, destination_id: u64) -> Self {
        Self {
            identity: Some(DestinationIdentity::for_test(process_id, destination_id)),
            recheck: Recheck::Copy,
            has_paragraphs: false,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_paragraphs_for_test(process_id: i32, destination_id: u64) -> Self {
        Self {
            has_paragraphs: true,
            ..Self::for_test(process_id, destination_id)
        }
    }

    /// Read through the OS, so checked that way.
    #[cfg(test)]
    pub(crate) fn native_for_test(process_id: i32, destination_id: u64) -> Self {
        Self {
            recheck: Recheck::Native { range: None },
            ..Self::for_test(process_id, destination_id)
        }
    }

    #[cfg(test)]
    pub(crate) fn unsupported() -> Self {
        Self {
            identity: None,
            recheck: Recheck::Copy,
            has_paragraphs: false,
        }
    }
}

/// What the captured text is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePurpose {
    /// The picker shows it first; nothing is written into the app.
    Picker,
    /// It is sent at once and replaced.
    Replace,
    /// The shortcut of an action. Unless the text may be the line of a
    /// caret, it is sent at once.
    Action { replaces: bool },
}

impl CapturePurpose {
    fn replaces(self) -> bool {
        matches!(self, Self::Replace | Self::Action { replaces: true })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub selected_text: String,
    /// The HTML that came with the copy of a text that is to be replaced.
    pub html: Option<String>,
    pub target: DesktopTarget,
    /// The last highlighted text (X11's `PRIMARY`), not known to be
    /// selected now. The user must see it before it goes anywhere.
    pub last_highlighted: bool,
    /// This may be the line of the caret, which some editors copy when
    /// nothing is selected. Never set for [`CapturePurpose::Picker`].
    pub maybe_unselected: bool,
}

impl SelectionSnapshot {
    /// The formatting of the text, if there is any that can be kept, and
    /// whether the user will miss the one that can't.
    pub fn formatting(&self) -> (Option<Arc<Template>>, bool) {
        let Some(html) = self.html.as_deref() else {
            return (None, false);
        };
        let formatting = crate::markup::parse(html, &self.selected_text);
        let is_missed = formatting.is_none() && crate::markup::says_something(html);
        tracing::info!(
            formatted = formatting.is_some(),
            is_missed,
            "the selection came with HTML"
        );
        (formatting.map(Arc::new), is_missed)
    }
}

/// Whether the captured text is still what a replacement would hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionCheck {
    Same,
    /// Another window, control or selection, or a key is held.
    Different,
    No(NoWrite),
    /// Another app wrote to the clipboard during the check.
    ClipboardChanged,
}

/// What [`DesktopIo::check_selection`] found, and what it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked {
    pub selection: SelectionCheck,
    /// The clipboard's revision after its contents were put back, which
    /// counts as a change of its own. `None`: the check changed nothing,
    /// or there are no revisions.
    pub put_back_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteDisposition {
    /// Sent, and the app no longer has the source selected.
    Confirmed,
    /// Sent; the app can't say what became of it.
    Sent,
    /// Sent, but the app still has the source selected.
    NotAccepted,
    /// Not sent: another program has the clipboard open, so the app couldn't
    /// have read it.
    ClipboardInUse,
    /// Not sent: something newer than the result is on the clipboard.
    ClipboardChanged,
    TargetChanged,
    Unsupported,
}

pub trait DesktopIo: Send {
    fn capture_selection(
        &mut self,
        purpose: CapturePurpose,
        copy_delay: Duration,
    ) -> Result<SelectionSnapshot, TranslateError>;

    /// Replace `source` in place through the OS, without the clipboard,
    /// where the control allows it.
    fn write_selection(
        &mut self,
        target: &DesktopTarget,
        source: &str,
        result: &str,
    ) -> NativeWrite;

    /// Read the selection again and compare it with `source`.
    fn check_selection(
        &mut self,
        target: &DesktopTarget,
        source: &str,
        copy_delay: Duration,
    ) -> Checked;

    fn write_clipboard(&mut self, text: &str) -> Result<(), TranslateError>;

    /// The same `text` for apps that take it formatted and for all others.
    fn write_clipboard_html(&mut self, text: &str, html: &str) -> Result<(), TranslateError>;

    /// Current clipboard text. Errors (non-text, unreadable) are the
    /// caller's to interpret.
    fn read_clipboard_text(&mut self) -> Result<String, TranslateError>;

    /// Platform clipboard revision (see `Platform::clipboard_revision`).
    fn clipboard_revision(&self) -> Option<i64>;

    /// What the clipboard holds now, for platforms without a revision.
    /// `None` = it couldn't be read, so nothing can be said about it.
    fn clipboard_print(&mut self) -> Option<ClipboardPrint> {
        self.read_clipboard_text().ok().map(ClipboardPrint::Text)
    }

    /// Paste over `source`. Only right after [`Self::check_selection`] said
    /// [`SelectionCheck::Same`]; checks once more where the keys would go.
    /// `written`: the revision that writing the result led to, where there
    /// is one. Nothing newer is pasted.
    fn paste_if_target_current(
        &mut self,
        target: &DesktopTarget,
        source: &str,
        written: Option<i64>,
    ) -> Result<PasteDisposition, TranslateError>;
}

/// Enough of the clipboard's contents to tell whether the user copied
/// something else since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardPrint {
    /// No text, picture or files.
    Empty,
    Text(String),
    /// Hash of a picture or a file list (compared within this run only).
    Other(u64),
}

/// Production desktop adapter. Clipboard handles are opened per operation so
/// app construction remains infallible in headless or pre-login sessions.
pub struct SystemDesktopIo {
    mode: SelectionMode,
    /// On X11 an app serves what it wrote to the clipboard itself, and with
    /// the last handle that ends. So one stays open from the first write
    /// on.
    kept_open: Option<arboard::Clipboard>,
}

impl SystemDesktopIo {
    pub fn new(mode: SelectionMode) -> Self {
        crate::platform::current().note_stuck_keys();
        Self {
            mode,
            kept_open: None,
        }
    }

    /// Every operation that may write opens the clipboard with this.
    fn open(
        kept_open: &mut Option<arboard::Clipboard>,
    ) -> Result<ArboardDesktopClipboard, TranslateError> {
        if kept_open.is_none() {
            *kept_open = arboard::Clipboard::new().ok();
        }
        ArboardDesktopClipboard::new()
    }
}

impl DesktopIo for SystemDesktopIo {
    fn capture_selection(
        &mut self,
        purpose: CapturePurpose,
        copy_delay: Duration,
    ) -> Result<SelectionSnapshot, TranslateError> {
        own_keys::count_from_the_end(|| {
            capture_with(
                || Self::open(&mut self.kept_open),
                &crate::platform::current(),
                purpose,
                self.mode,
                copy_delay,
            )
        })
    }

    fn write_selection(
        &mut self,
        target: &DesktopTarget,
        source: &str,
        result: &str,
    ) -> NativeWrite {
        write_selection_with(&crate::platform::current(), target, source, result)
    }

    fn check_selection(
        &mut self,
        target: &DesktopTarget,
        source: &str,
        copy_delay: Duration,
    ) -> Checked {
        own_keys::count_from_the_end(|| {
            check_selection_with(
                || Self::open(&mut self.kept_open),
                &crate::platform::current(),
                target,
                source,
                copy_delay,
            )
        })
    }

    fn write_clipboard(&mut self, text: &str) -> Result<(), TranslateError> {
        Self::open(&mut self.kept_open)?.write_text(text)
    }

    fn write_clipboard_html(&mut self, text: &str, html: &str) -> Result<(), TranslateError> {
        Self::open(&mut self.kept_open)?
            .inner
            .set_html(html, Some(text))
            .map_err(|error| clipboard_error("writing formatted text to", error))
    }

    fn read_clipboard_text(&mut self) -> Result<String, TranslateError> {
        if !crate::platform::current().clipboard_answers() {
            return Err(TranslateError::InvalidClipboard(
                "the app that holds the clipboard doesn't answer".into(),
            ));
        }
        ArboardDesktopClipboard::new()?.read_copied_text()
    }

    fn clipboard_revision(&self) -> Option<i64> {
        crate::platform::current().clipboard_revision()
    }

    fn clipboard_print(&mut self) -> Option<ClipboardPrint> {
        if !crate::platform::current().clipboard_answers() {
            return None;
        }
        ArboardDesktopClipboard::new().ok()?.print()
    }

    fn paste_if_target_current(
        &mut self,
        target: &DesktopTarget,
        source: &str,
        written: Option<i64>,
    ) -> Result<PasteDisposition, TranslateError> {
        let platform = crate::platform::current();
        own_keys::count_from_the_end(|| {
            Ok(
                match paste_if_target_current_with(&platform, target, written)? {
                    PasteDisposition::Sent => paste_outcome(
                        &platform,
                        target,
                        source,
                        &mut std::thread::sleep,
                        &Instant::now,
                    ),
                    not_sent => not_sent,
                },
            )
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ClipboardContents {
    Empty,
    Text(String),
    Image {
        width: usize,
        height: usize,
        bytes: Vec<u8>,
    },
}

pub(crate) trait DesktopClipboard {
    fn snapshot(&mut self) -> Result<ClipboardContents, TranslateError>;
    fn read_copied_text(&mut self) -> Result<String, TranslateError>;
    /// The HTML next to the copied text.
    fn read_copied_html(&mut self) -> CopiedHtml {
        CopiedHtml::None
    }
    fn restore(&mut self, contents: ClipboardContents) -> Result<(), TranslateError>;
    fn write_text(&mut self, text: &str) -> Result<(), TranslateError>;
}

struct ArboardDesktopClipboard {
    inner: arboard::Clipboard,
}

impl ArboardDesktopClipboard {
    fn new() -> Result<Self, TranslateError> {
        arboard::Clipboard::new()
            .map(|inner| Self { inner })
            .map_err(|error| clipboard_error("opening", error))
    }

    fn print(&mut self) -> Option<ClipboardPrint> {
        use arboard::Error::ContentNotAvailable;
        let text = match self.inner.get_text() {
            Ok(text) => return Some(ClipboardPrint::Text(text)),
            Err(error) => error,
        };
        // Ask for the rest even after an unexpected error: `xclip` answers
        // a text request with the wrong type while it holds a picture.
        let image = match self.inner.get_image() {
            Ok(image) => return Some(print_of(&(image.width, image.height, image.bytes))),
            Err(error) => error,
        };
        let files = match self.inner.get().file_list() {
            Ok(files) => return Some(print_of(&files)),
            Err(error) => error,
        };
        let empty = [text, image, files]
            .iter()
            .all(|error| matches!(error, ContentNotAvailable));
        empty.then_some(ClipboardPrint::Empty)
    }
}

fn print_of(contents: &impl std::hash::Hash) -> ClipboardPrint {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    contents.hash(&mut hasher);
    ClipboardPrint::Other(hasher.finish())
}

impl DesktopClipboard for ArboardDesktopClipboard {
    fn snapshot(&mut self) -> Result<ClipboardContents, TranslateError> {
        let text = match self.inner.get_text() {
            Ok(text) => return Ok(ClipboardContents::Text(text)),
            Err(error) => error,
        };
        // Ask for a picture even after an unexpected error: `xclip` answers
        // a text request with the wrong type while it holds one.
        match (self.inner.get_image(), text) {
            (Ok(image), _) => Ok(ClipboardContents::Image {
                width: image.width,
                height: image.height,
                bytes: image.bytes.into_owned(),
            }),
            (Err(arboard::Error::ContentNotAvailable), arboard::Error::ContentNotAvailable) => {
                Ok(ClipboardContents::Empty)
            }
            (Err(arboard::Error::ContentNotAvailable), error) => {
                Err(clipboard_error("reading text from", error))
            }
            (Err(error), _) => Err(clipboard_error("reading image from", error)),
        }
    }

    fn read_copied_text(&mut self) -> Result<String, TranslateError> {
        self.inner.get_text().map_err(|error| match error {
            arboard::Error::ContentNotAvailable => TranslateError::EmptyOrNonTextClipboard,
            other => clipboard_error("reading copied text from", other),
        })
    }

    fn read_copied_html(&mut self) -> CopiedHtml {
        match self.inner.get().html() {
            Ok(html) => CopiedHtml::Html(html),
            Err(arboard::Error::ContentNotAvailable) => CopiedHtml::None,
            // Asked for what it hasn't offered, Qt says yes and then gives
            // nothing.
            Err(_) if crate::platform::current().clipboard_is_plain() == Some(true) => {
                CopiedHtml::None
            }
            Err(_) => CopiedHtml::Unreadable,
        }
    }

    fn restore(&mut self, contents: ClipboardContents) -> Result<(), TranslateError> {
        match contents {
            ClipboardContents::Empty => self
                .inner
                .clear()
                .map_err(|error| clipboard_error("clearing", error)),
            ClipboardContents::Text(text) => self
                .inner
                .set_text(text)
                .map_err(|error| clipboard_error("restoring text to", error)),
            ClipboardContents::Image {
                width,
                height,
                bytes,
            } => self
                .inner
                .set_image(arboard::ImageData {
                    width,
                    height,
                    bytes: Cow::Owned(bytes),
                })
                .map_err(|error| clipboard_error("restoring image to", error)),
        }
    }

    fn write_text(&mut self, text: &str) -> Result<(), TranslateError> {
        self.inner
            .set_text(text)
            .map_err(|error| clipboard_error("writing text to", error))
    }
}

fn clipboard_error(action: &str, error: arboard::Error) -> TranslateError {
    TranslateError::InvalidClipboard(format!("{action} clipboard: {error}"))
}

/// The clipboard as it was before the synthetic copy.
enum Saved {
    Contents(ClipboardContents),
    /// More than plain text, but every part of it can be put back.
    Rich(RichClipboard),
}

struct ClipboardRestoreGuard<'a, C: DesktopClipboard, P: Platform + ?Sized> {
    clipboard: &'a mut C,
    platform: &'a P,
    original: Option<Saved>,
    put_back_at: &'a Cell<Option<i64>>,
}

impl<'a, C: DesktopClipboard, P: Platform + ?Sized> ClipboardRestoreGuard<'a, C, P> {
    fn new(
        clipboard: &'a mut C,
        platform: &'a P,
        original: Saved,
        put_back_at: &'a Cell<Option<i64>>,
    ) -> Self {
        Self {
            clipboard,
            platform,
            original: Some(original),
            put_back_at,
        }
    }

    /// Leave the clipboard as it is now (someone else wrote to it).
    fn disarm(mut self) {
        self.original = None;
    }

    fn restore_now(mut self) -> Result<(), TranslateError> {
        let original = self.original.take().expect("restore guard is armed");
        self.put_back(original)
    }

    fn put_back(&mut self, original: Saved) -> Result<(), TranslateError> {
        let result = match original {
            Saved::Contents(contents) => self.clipboard.restore(contents),
            Saved::Rich(rich) => self.platform.restore_rich_clipboard(&rich),
        };
        self.put_back_at.set(self.platform.clipboard_revision());
        result
    }
}

impl<C: DesktopClipboard, P: Platform + ?Sized> Drop for ClipboardRestoreGuard<'_, C, P> {
    fn drop(&mut self) {
        let Some(original) = self.original.take() else {
            return;
        };
        if let Err(error) = self.put_back(original) {
            tracing::warn!(%error, "failed to restore clipboard after selected-text capture");
        }
    }
}

fn selection_probe_text() -> String {
    let mut random = [0u8; 16];
    rand::TryRng::try_fill_bytes(&mut rand::rngs::SysRng, &mut random)
        .expect("OS random number generator failed");
    let suffix: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("clipt9n-selection-probe-{suffix}")
}

/// How long the keys of the shortcut may take to come up, and how often to
/// look.
const KEYS_RELEASED_POLL: Duration = Duration::from_millis(10);
const KEYS_RELEASED_MAX_WAITS: usize = 50;

/// Wait until no key is down that would change what a synthetic keystroke
/// means. `false`: one was held for the whole time.
///
/// This comes before anything else is looked at. The focus can move while
/// it waits (letting go of Alt+Tab is what switches the window), so every
/// check has to follow it.
fn wait_for_keys(mut keys_released: impl FnMut() -> bool, mut sleep: impl FnMut(Duration)) -> bool {
    for wait in 0..=KEYS_RELEASED_MAX_WAITS {
        if keys_released() {
            return true;
        }
        if wait < KEYS_RELEASED_MAX_WAITS {
            sleep(KEYS_RELEASED_POLL);
        }
    }
    false
}

/// [`wait_for_keys`], unless they are stuck.
fn keys_come_up<P: Platform + ?Sized>(platform: &P) -> bool {
    wait_for_keys(|| platform.keys_released(), std::thread::sleep) || platform.held_keys_are_stuck()
}

/// [`keys_come_up`] for reading the selection, and the destination then. It
/// waits three times as long: whoever still holds the shortcut is still
/// waiting for it. But by then the user may have gone somewhere else, where
/// nobody asked for anything, so the destination must be that of the
/// shortcut.
fn destination_after_shortcut<P: Platform + ?Sized>(
    platform: &P,
) -> Result<(bool, Option<DestinationIdentity>), TranslateError> {
    if platform.keys_released() {
        return Ok((true, platform.active_destination_identity()));
    }
    let at_shortcut = platform.active_destination_identity();
    let wait = || wait_for_keys(|| platform.keys_released(), std::thread::sleep);
    if wait() {
        return Ok((true, platform.active_destination_identity()));
    }
    let released = wait() || wait() || platform.held_keys_are_stuck();
    let now = platform.active_destination_identity();
    if now != at_shortcut {
        tracing::info!("another window has the focus since the shortcut");
        return Err(TranslateError::NoSelectedText);
    }
    Ok((released, now))
}

/// Every keystroke goes through here, so that a shortcut it may set off is
/// not taken for the user's.
fn send_chord<P: Platform + ?Sized>(
    platform: &P,
    chord: Chord,
    expected: Option<&DestinationIdentity>,
) -> Result<ChordResult, TranslateError> {
    own_keys::during(
        || platform.send_chord(chord, expected),
        |result| match result {
            Ok(ChordResult::KeysHeld | ChordResult::FocusChanged) => None,
            // After an error, some of it may have been sent.
            Ok(ChordResult::Sent) | Err(_) => Some(Instant::now()),
        },
    )
}

/// How long an app may take to act on a synthetic copy, if that takes
/// longer than the configured delay, and how often to look.
const COPY_ARRIVES: Duration = Duration::from_millis(500);
const COPY_ARRIVES_POLL: Duration = Duration::from_millis(10);
/// Between the first sign of a late copy and its last format.
const COPY_SETTLES: Duration = Duration::from_millis(50);

/// Wait for a synthetic copy to reach the clipboard. A copy that came after
/// the clipboard was put back would take its place for good.
fn wait_for_copy(delay: Duration, arrived: &dyn Fn() -> bool, sleep: &mut dyn FnMut(Duration)) {
    sleep(delay);
    if arrived() {
        return;
    }
    let mut waited = delay;
    while waited < COPY_ARRIVES {
        sleep(COPY_ARRIVES_POLL);
        waited += COPY_ARRIVES_POLL;
        if arrived() {
            sleep(COPY_SETTLES);
            return;
        }
    }
}

/// Whether two readings of a selection are the same text. Apps differ in
/// line endings, and in whether a line's own break belongs to it.
pub(crate) fn same_text(a: &str, b: &str) -> bool {
    let normalized = |text: &str| {
        let text = with_lf(text);
        text.strip_suffix('\n').map(str::to_string).unwrap_or(text)
    };
    normalized(a) == normalized(b)
}

/// Read the selected text of the focused app: through the OS where it
/// reports the live selection, otherwise by a synthetic copy. The clipboard
/// is opened only for the copy.
pub(crate) fn capture_with<C: DesktopClipboard, P: Platform + ?Sized>(
    open_clipboard: impl FnOnce() -> Result<C, TranslateError>,
    platform: &P,
    purpose: CapturePurpose,
    mode: SelectionMode,
    copy_delay: Duration,
) -> Result<SelectionSnapshot, TranslateError> {
    platform.ensure_selection_access()?;
    // The app that is judged below is the one that gets the keystroke: the
    // wait comes first, and the copy goes to nobody else.
    let (released, from) = destination_after_shortcut(platform)?;
    let read = match mode {
        SelectionMode::Auto => platform.read_selection(),
        SelectionMode::Copy => SelectionRead::Unavailable,
    };
    let copy = |with_html, expected: Option<&str>| {
        if !released {
            return Err(TranslateError::KeysHeld);
        }
        copy_selection(
            &mut open_clipboard()?,
            platform,
            copy_delay,
            CopyRequest {
                from: from.as_ref(),
                with_html,
                expected,
                unchanged_since: None,
                put_back_at: &Cell::new(None),
            },
        )
    };
    let (route, captured) = match read {
        SelectionRead::Protected => ("protected", Err(TranslateError::ProtectedField)),
        SelectionRead::Text(live) if live.focused => {
            capture_live(copy, platform, purpose, from.clone(), live)
        }
        SelectionRead::Text(highlighted) => {
            capture_by_copy(copy, platform, purpose, Hint::Highlighted(highlighted.text))
        }
        SelectionRead::Empty => capture_by_copy(copy, platform, purpose, Hint::Empty),
        SelectionRead::Unavailable
            if mode == SelectionMode::Auto && platform.announces_selections() =>
        {
            capture_by_copy(copy, platform, purpose, Hint::NotAnnounced)
        }
        SelectionRead::Unavailable => capture_by_copy(copy, platform, purpose, Hint::None),
    };
    platform.note_released_keys();
    let captured = captured.map_err(|error| match error {
        TranslateError::EmptyOrNonTextClipboard => TranslateError::NoSelectedText,
        other => other,
    });
    match &captured {
        Ok(snapshot) => {
            tracing::info!(route, ?purpose, recheck = ?snapshot.target.recheck, "selection read");
        }
        Err(error) => {
            tracing::info!(route, ?purpose, reason = %error.category(), "selection not read");
        }
    }
    captured
}

type Captured = (&'static str, Result<SelectionSnapshot, TranslateError>);

/// The OS reported the live selection of the focused control.
fn capture_live<P: Platform + ?Sized>(
    copy: impl FnOnce(bool, Option<&str>) -> Result<Copied, TranslateError>,
    platform: &P,
    purpose: CapturePurpose,
    from: Option<DestinationIdentity>,
    live: NativeSelection,
) -> Captured {
    if live.may_be_cut && (!purpose.replaces() || platform.gestures() != Gestures::CopyAndPaste) {
        return capture_by_copy(copy, platform, purpose, Hint::None);
    }
    if live.text.trim().is_empty() && !live.may_be_cut {
        return ("native", Err(TranslateError::NoSelectedText));
    }
    let snapshot = |text: String, html: Option<String>, identity, recheck| {
        let target = DesktopTarget {
            identity,
            recheck,
            has_paragraphs: html.as_deref().is_some_and(crate::markup::has_paragraphs),
        };
        Ok(SelectionSnapshot {
            selected_text: text,
            html,
            target,
            last_highlighted: false,
            maybe_unselected: false,
        })
    };
    if !purpose.replaces() {
        // Nothing will be written, so nothing has to be found again.
        let recheck = Recheck::Never(NoWrite::Unsafe);
        return ("native", snapshot(live.text, None, None, recheck));
    }
    let native = Recheck::Native { range: live.range };
    let recheck = match platform.gestures() {
        _ if live.writable => native,
        Gestures::CopyOnly(why) => Recheck::Never(why),
        Gestures::Neither => Recheck::Never(NoWrite::Unsafe),
        Gestures::CopyAndPaste => {
            if !live.web {
                native
            } else {
                match copy(true, Some(&live.text)) {
                    Ok(copied) => {
                        let recheck = if same_text(&copied.text, &live.text) {
                            native
                        } else {
                            Recheck::Copy
                        };
                        let (html, recheck) = without_objects(&copied.text, copied.html, recheck);
                        // A browser may add a line break that isn't selected.
                        let text = match recheck {
                            Recheck::Native { .. } => live.text,
                            _ => copied.text,
                        };
                        return ("copy", snapshot(text, html, copied.from, recheck));
                    }
                    // Half a selection isn't what the user asked to send.
                    Err(error) if live.may_be_cut => return ("copy", Err(error)),
                    // The text says nothing about a picture in between.
                    Err(_) => Recheck::Never(NoWrite::Unsafe),
                }
            }
        }
    };
    let (_, recheck) = without_objects(&live.text, CopiedHtml::None, recheck);
    ("native", snapshot(live.text, None, from, recheck))
}

/// What the OS can say about a selection that it can't name.
#[derive(Debug, PartialEq)]
enum Hint {
    None,
    /// Nothing is selected. Some apps say so wrongly.
    Empty,
    /// The app has not announced any selection, but it would have.
    NotAnnounced,
    /// The text highlighted last. It need not be selected any more.
    Highlighted(String),
}

impl Hint {
    /// Whether this copy may be the line of a caret, without any selection.
    fn allows_caret_line(&self, copied: &str, html: &CopiedHtml) -> bool {
        match self {
            Self::Highlighted(text) if with_lf(text) == with_lf(copied) => false,
            Self::None => is_whole_line(copied),
            Self::Empty | Self::NotAnnounced | Self::Highlighted(_) => {
                is_whole_line(copied) || (is_one_line(copied) && *html == CopiedHtml::None)
            }
        }
    }
}

/// The OS can't name the live selection.
fn capture_by_copy<P: Platform + ?Sized>(
    copy: impl FnOnce(bool, Option<&str>) -> Result<Copied, TranslateError>,
    platform: &P,
    purpose: CapturePurpose,
    hint: Hint,
) -> Captured {
    let use_highlighted = |text| {
        Ok(SelectionSnapshot {
            selected_text: text,
            html: None,
            target: DesktopTarget {
                identity: None,
                recheck: Recheck::Never(NoWrite::Unsafe),
                has_paragraphs: false,
            },
            last_highlighted: true,
            maybe_unselected: false,
        })
    };
    let gestures = platform.gestures();
    if gestures == Gestures::Neither {
        return match hint {
            Hint::Highlighted(text) => ("highlighted", use_highlighted(text)),
            _ => ("none", Err(TranslateError::NoSelectedText)),
        };
    }
    let expected = match &hint {
        Hint::Highlighted(text) => Some(text.as_str()),
        _ => None,
    };
    let sent_unseen = purpose != CapturePurpose::Picker;
    // Whether HTML comes with it also tells a selection from a caret's line.
    let with_html = purpose.replaces() || (sent_unseen && hint != Hint::None);
    let copied = match (copy(with_html, expected), hint) {
        (Err(TranslateError::ClipboardNotPlain), Hint::Highlighted(text))
            if !purpose.replaces() =>
        {
            return ("highlighted", use_highlighted(text));
        }
        (Err(error), _) => return ("copy", Err(error)),
        (Ok(copied), hint) => {
            let may_be_caret_line =
                sent_unseen && hint.allows_caret_line(&copied.text, &copied.html);
            if may_be_caret_line && hint == Hint::Empty && purpose == CapturePurpose::Replace {
                return ("copy", Err(TranslateError::AppReportsNoSelection));
            }
            let maybe_unselected = may_be_caret_line && hint != Hint::None;
            let recheck = match gestures {
                Gestures::CopyOnly(why) => Recheck::Never(why),
                // Selecting the text makes the app announce it.
                _ if maybe_unselected => Recheck::Never(NoWrite::NotAnnounced),
                _ if may_be_caret_line => Recheck::Never(NoWrite::Unsafe),
                _ => Recheck::Copy,
            };
            let (html, recheck) = without_objects(&copied.text, copied.html, recheck);
            let html = html.filter(|_| purpose.replaces());
            SelectionSnapshot {
                selected_text: copied.text,
                target: DesktopTarget {
                    identity: copied.from,
                    recheck,
                    has_paragraphs: html.as_deref().is_some_and(crate::markup::has_paragraphs),
                },
                html,
                last_highlighted: false,
                maybe_unselected,
            }
        }
    };
    ("copy", Ok(copied))
}

/// Editors copy the caret's line when nothing is selected. Pasting would
/// then insert the result instead of replacing anything.
fn is_whole_line(copied: &str) -> bool {
    with_lf(copied).strip_suffix('\n').is_some_and(is_one_line)
}

/// CodeMirror copies that line without its break, and as plain text.
fn is_one_line(copied: &str) -> bool {
    !copied.contains(['\n', '\r'])
}

/// Nothing may be written over a selection that holds more than text.
fn without_objects(text: &str, html: CopiedHtml, recheck: Recheck) -> (Option<String>, Recheck) {
    let (html, unknown) = match html {
        CopiedHtml::Html(html) => (Some(html), false),
        CopiedHtml::None => (None, false),
        CopiedHtml::Unreadable => (None, true),
    };
    let recheck = match recheck {
        Recheck::Never(why) => Recheck::Never(why),
        _ if crate::markup::loses_content(text, html.as_deref()) => {
            Recheck::Never(NoWrite::Objects)
        }
        _ if unknown => Recheck::Never(NoWrite::Unsafe),
        checkable => checkable,
    };
    (html, recheck)
}

/// Whether the captured text still is what a replacement would hit.
/// No keystroke goes to an app the user has moved to.
pub(crate) fn check_selection_with<C: DesktopClipboard, P: Platform + ?Sized>(
    open_clipboard: impl FnOnce() -> Result<C, TranslateError>,
    platform: &P,
    target: &DesktopTarget,
    source: &str,
    copy_delay: Duration,
) -> Checked {
    let put_back_at = Cell::new(None);
    let selection = compare_selection(
        open_clipboard,
        platform,
        target,
        source,
        copy_delay,
        &put_back_at,
    );
    Checked {
        selection,
        put_back_at: put_back_at.get(),
    }
}

fn compare_selection<C: DesktopClipboard, P: Platform + ?Sized>(
    open_clipboard: impl FnOnce() -> Result<C, TranslateError>,
    platform: &P,
    target: &DesktopTarget,
    source: &str,
    copy_delay: Duration,
    put_back_at: &Cell<Option<i64>>,
) -> SelectionCheck {
    if let Recheck::Never(why) = target.recheck {
        return SelectionCheck::No(why);
    }
    let Some(identity) = target.exact_identity() else {
        return SelectionCheck::No(NoWrite::Unsafe);
    };
    let revision = platform.clipboard_revision();
    if !keys_come_up(platform) {
        return SelectionCheck::Different;
    }
    match platform.active_destination_identity() {
        None => return SelectionCheck::No(NoWrite::Unsafe),
        // It did name its control at capture.
        Some(current) if !current.is_exact() => return SelectionCheck::No(NoWrite::NoAnswer),
        Some(current) if current != *identity => return SelectionCheck::Different,
        Some(_) => {}
    }
    // Asked again: the first time the focus may still have been moving.
    match platform.gestures() {
        Gestures::CopyAndPaste => {}
        Gestures::CopyOnly(why) => return SelectionCheck::No(why),
        Gestures::Neither => return SelectionCheck::No(NoWrite::Unsafe),
    }
    match target.recheck {
        Recheck::Never(why) => SelectionCheck::No(why),
        Recheck::Native { range } => {
            let read = match platform.read_selection() {
                SelectionRead::Unavailable => platform.read_selection_patiently(),
                answer => answer,
            };
            match read {
                SelectionRead::Text(now)
                    if now.focused && now.range == range && same_text(&now.text, source) =>
                {
                    SelectionCheck::Same
                }
                // It did answer at capture.
                SelectionRead::Unavailable => SelectionCheck::No(NoWrite::NoAnswer),
                _ => SelectionCheck::Different,
            }
        }
        Recheck::Copy => {
            // The paste follows right after this copy.
            let copy_delay = clear_of(copy_delay, platform.clipboard_is_looked_at());
            let copied = open_clipboard().and_then(|mut clipboard| {
                copy_selection(
                    &mut clipboard,
                    platform,
                    copy_delay,
                    CopyRequest {
                        from: Some(identity),
                        with_html: false,
                        expected: Some(source),
                        unchanged_since: revision,
                        put_back_at,
                    },
                )
            });
            match copied {
                Ok(copied) if same_text(&copied.text, source) => SelectionCheck::Same,
                Ok(_)
                | Err(
                    TranslateError::EmptyOrNonTextClipboard
                    | TranslateError::NoSelectedText
                    | TranslateError::KeysHeld,
                ) => SelectionCheck::Different,
                // It could be put back at capture, so it isn't the same one.
                Err(
                    TranslateError::ClipboardChangedDuringCapture
                    | TranslateError::ClipboardNotPlain,
                ) => SelectionCheck::ClipboardChanged,
                Err(error) => {
                    tracing::warn!(%error, "couldn't read the selection again");
                    SelectionCheck::No(NoWrite::Unsafe)
                }
            }
        }
    }
}

/// `delay`, or the end of `looked_at` if it is in there.
fn clear_of(delay: Duration, looked_at: Option<Range<Duration>>) -> Duration {
    match looked_at {
        Some(looked_at) if looked_at.contains(&delay) => looked_at.end,
        _ => delay,
    }
}

/// Replace `source` through the OS, if everything about it is as captured.
/// `Refused` also goes for a paste.
pub(crate) fn write_selection_with<P: Platform + ?Sized>(
    platform: &P,
    target: &DesktopTarget,
    source: &str,
    result: &str,
) -> NativeWrite {
    let may_be_written = !matches!(target.recheck, Recheck::Never(_));
    if may_be_written
        && with_lf(result).contains('\n')
        && target
            .exact_identity()
            .is_some_and(|at| platform.takes_one_line(at))
    {
        return NativeWrite::Refused(NoWrite::OneLine);
    }
    let (Recheck::Native { range }, Some(identity)) = (&target.recheck, target.exact_identity())
    else {
        return NativeWrite::NotWritten;
    };
    if !keys_come_up(platform) || platform.active_destination_identity().as_ref() != Some(identity)
    {
        return NativeWrite::NotWritten;
    }
    match platform.read_selection() {
        SelectionRead::Text(now)
            if now.focused && now.writable && now.range == *range && now.text == source =>
        {
            platform.write_selection(identity, source, result)
        }
        _ => NativeWrite::NotWritten,
    }
}

/// How long an app may take to act on a paste, and how often to look.
const PASTE_SETTLES: Duration = Duration::from_millis(300);
const PASTE_SETTLES_POLL: Duration = Duration::from_millis(25);
/// An app that is slow to answer doesn't get all those looks. One that has
/// begun may still take as long as the OS waits for an answer, so all of
/// it can last 1.5 s.
const PASTE_ANSWER_LIMIT: Duration = Duration::from_millis(500);

/// What became of a paste that was sent. Only the OS is asked: another
/// synthetic copy could overtake a slow paste. An app that doesn't answer
/// has confirmed nothing.
fn paste_outcome<P: Platform + ?Sized>(
    platform: &P,
    target: &DesktopTarget,
    source: &str,
    sleep: &mut dyn FnMut(Duration),
    now: &dyn Fn() -> Instant,
) -> PasteDisposition {
    let Recheck::Native { range } = target.recheck else {
        return PasteDisposition::Sent;
    };
    let started = now();
    let mut outcome = PasteDisposition::Sent;
    let polls = PASTE_SETTLES.as_millis() / PASTE_SETTLES_POLL.as_millis();
    for _ in 0..polls {
        sleep(PASTE_SETTLES_POLL);
        let seen = match platform.read_selection() {
            SelectionRead::Text(now) if now.focused => {
                if now.range == range && same_text(&now.text, source) {
                    PasteDisposition::NotAccepted
                } else {
                    PasteDisposition::Confirmed
                }
            }
            // It had the source selected before.
            SelectionRead::Empty => PasteDisposition::Confirmed,
            _ => PasteDisposition::Sent,
        };
        if now() - started > PASTE_ANSWER_LIMIT {
            break;
        }
        if platform.active_destination_identity() != target.identity {
            // Whatever was read may belong to another app.
            return PasteDisposition::Sent;
        }
        outcome = seen;
        if outcome == PasteDisposition::Confirmed {
            break;
        }
    }
    outcome
}

struct CopyRequest<'a> {
    /// Copy only if this destination has the focus; `None`: the OS can't
    /// name it.
    from: Option<&'a DestinationIdentity>,
    with_html: bool,
    /// What the copy should bring, if that is known. Something else, from
    /// another app, is a copy that the user or that app has just made.
    expected: Option<&'a str>,
    /// Copy only if the clipboard still is at this revision: what the user
    /// has copied while the keys were waited for is theirs.
    unchanged_since: Option<i64>,
    /// Where to note the revision that putting the clipboard back led to.
    put_back_at: &'a Cell<Option<i64>>,
}

struct Copied {
    text: String,
    html: CopiedHtml,
    from: Option<DestinationIdentity>,
}

/// [`copy_selection`] from whatever has the focus, as a snapshot.
#[cfg(test)]
pub(crate) fn capture_selection_with<C: DesktopClipboard, P: Platform + ?Sized>(
    clipboard: &mut C,
    platform: &P,
    copy_delay: Duration,
) -> Result<SelectionSnapshot, TranslateError> {
    let request = CopyRequest {
        from: None,
        with_html: false,
        expected: None,
        unchanged_since: None,
        put_back_at: &Cell::new(None),
    };
    copy_selection(clipboard, platform, copy_delay, request).map(|copied| SelectionSnapshot {
        selected_text: copied.text,
        html: None,
        target: DesktopTarget {
            identity: copied.from,
            recheck: Recheck::Copy,
            has_paragraphs: false,
        },
        last_highlighted: false,
        maybe_unselected: false,
    })
}

/// Read the selection by a synthetic copy: snapshot, copy, read, restore.
///
/// Guards (B21, best-effort):
/// - Where the platform can inspect formats, a clipboard holding more
///   than one plain-text item (or anything it can't inspect) is refused
///   *before* the copy, unless the platform can put back every part of
///   it: restoring it through text/image snapshots would degrade it. The
///   inspection and the snapshot must see the same revision, else the
///   capture is refused too.
/// - Where one copy moves the revision by exactly one, a larger jump
///   across the copy delay means another app wrote meanwhile: the
///   restore *and* the send are skipped (success and error paths alike),
///   so that write isn't clobbered. A revision can't say *who* wrote — a
///   no-op copy plus one foreign write looks like a copy — so no
///   attribution is claimed (backlog §9).
/// - Where the revision can't count writes but the platform can name the
///   clipboard owner (Windows), the copy is attributed instead: the owner
///   after the delay must be the process that owned the foreground window
///   before the copy. A mismatch or an unknown owner fails closed the same
///   way (no restore, no send).
fn copy_selection<C: DesktopClipboard, P: Platform + ?Sized>(
    clipboard: &mut C,
    platform: &P,
    copy_delay: Duration,
    request: CopyRequest<'_>,
) -> Result<Copied, TranslateError> {
    if !keys_come_up(platform) {
        return Err(TranslateError::KeysHeld);
    }
    if request.unchanged_since.is_some() && platform.clipboard_revision() != request.unchanged_since
    {
        return Err(TranslateError::ClipboardChangedDuringCapture);
    }
    // Destination identity must be captured before Copy: Copy itself can
    // trigger focus changes in applications with custom clipboard handling.
    let from = match request.from {
        Some(expected) => Some(expected.clone()),
        None => platform.active_destination_identity(),
    };
    let attribute = platform.clipboard_owner_attribution();
    let copy_targets = if attribute {
        platform.copy_target_processes()
    } else {
        Vec::new()
    };
    let (before_change_count, original) = if attribute {
        // Windows: formats, contents and the revision come from one
        // locked snapshot. Reading delayed-rendered text materializes it
        // (the owner renders it on demand), which legitimately advances
        // the revision; the baseline is the revision after that render,
        // exactly as the post-copy reader accounts for it.
        let Some(baseline) = platform.read_clipboard_baseline() else {
            return Err(TranslateError::ClipboardChangedDuringCapture);
        };
        if baseline.plain {
            let original = match baseline.text {
                Some(text) => ClipboardContents::Text(text),
                None => ClipboardContents::Empty,
            };
            (Some(baseline.revision), Saved::Contents(original))
        } else {
            // Read in one locked snapshot again, so its own revision is
            // the baseline.
            let Some((rich, Some(revision))) = platform.snapshot_rich_clipboard() else {
                return Err(TranslateError::ClipboardNotPlain);
            };
            if platform.clipboard_revision() != Some(revision) {
                return Err(TranslateError::ClipboardChangedDuringCapture);
            }
            (Some(revision), Saved::Rich(rich))
        }
    } else {
        let before_change_count = platform.clipboard_revision();
        let original = if platform.clipboard_is_plain() == Some(false) {
            match platform.snapshot_rich_clipboard() {
                None => return Err(TranslateError::ClipboardNotPlain),
                Some((_, revision)) if revision != before_change_count => {
                    return Err(TranslateError::ClipboardChangedDuringCapture);
                }
                Some((rich, _)) => Saved::Rich(rich),
            }
        } else {
            let contents = clipboard.snapshot()?;
            if matches!(contents, ClipboardContents::Empty)
                && platform.clipboard_is_empty() == Some(false)
            {
                // What it holds didn't come out in time.
                return Err(TranslateError::ClipboardNotPlain);
            }
            Saved::Contents(contents)
        };
        if platform.clipboard_revision() != before_change_count {
            // The inspection and the snapshot saw different clipboards.
            return Err(TranslateError::ClipboardChangedDuringCapture);
        }
        (before_change_count, original)
    };
    let restore = ClipboardRestoreGuard::new(clipboard, platform, original, request.put_back_at);
    // Linux does not expose a clipboard generation through the platform
    // seam (and Windows can report none without clipboard access). Put a
    // unique non-secret probe on the clipboard before Copy so a no-op
    // gesture is distinguishable even when the selected text happens to
    // equal the user's original clipboard. The restore guard puts the
    // original contents back on every exit path.
    let probe = if before_change_count.is_none() {
        let probe = selection_probe_text();
        if let Err(e) = restore.clipboard.write_text(&probe) {
            // Nothing of ours reached the clipboard: leave it alone.
            restore.disarm();
            return Err(e);
        }
        Some(probe)
    } else {
        None
    };

    let mark = platform.clipboard_mark();
    let sent = match send_chord(platform, Chord::Copy, from.as_ref()) {
        Ok(ChordResult::Sent) => Ok(()),
        Ok(ChordResult::KeysHeld) => Err(TranslateError::KeysHeld),
        Ok(ChordResult::FocusChanged) => Err(TranslateError::NoSelectedText),
        Err(error) => Err(error),
    };
    if let Err(e) = sent {
        // The gesture failed. Another app may have written meanwhile:
        // restore only when the clipboard provably still holds what we
        // left there — never over a newer copy.
        if clipboard_still_ours(
            restore.clipboard,
            platform,
            before_change_count,
            probe.as_deref(),
        ) {
            restore.restore_now()?;
        } else {
            tracing::warn!("clipboard changed while the copy gesture failed; skipping restore");
            restore.disarm();
        }
        return Err(e);
    }
    // Where nothing tells, there is only the delay.
    let arrived = || mark.is_none() || platform.clipboard_mark() != mark;
    wait_for_copy(copy_delay, &arrived, &mut std::thread::sleep);
    if before_change_count.is_some() && platform.clipboard_revision() == before_change_count {
        // Nothing was copied, so there is nothing to put back.
        restore.disarm();
        return Err(TranslateError::EmptyOrNonTextClipboard);
    }
    if attribute {
        return finish_attributed_capture(
            restore,
            platform,
            before_change_count,
            &copy_targets,
            probe,
            CopyRequest {
                from: from.as_ref(),
                ..request
            },
        );
    }
    let read = restore.clipboard.read_copied_text();
    let is_expected = |expected: &str| {
        read.as_ref()
            .is_ok_and(|text| same_text(text, expected) || probe.as_deref() == Some(text))
    };
    if request.expected.is_some_and(|text| !is_expected(text))
        && from
            .as_ref()
            .is_some_and(|from| platform.clipboard_is_foreign(from))
    {
        tracing::warn!("another app copied something meanwhile; skipping restore and send");
        restore.disarm();
        return Err(TranslateError::ClipboardChangedDuringCapture);
    }
    let html = if request.with_html && read.is_ok() {
        restore.clipboard.read_copied_html()
    } else {
        CopiedHtml::None
    };
    let after_change_count = platform.clipboard_revision();
    if let (Some(before), Some(after)) = (before_change_count, after_change_count) {
        if platform.clipboard_revision_counts_writes() && after - before > 1 {
            tracing::warn!(
                before,
                after,
                "clipboard written by another app during selection capture; skipping restore and send"
            );
            restore.disarm();
            return Err(TranslateError::ClipboardChangedDuringCapture);
        }
    }
    let selected_text = read?;
    let copy_changed = match (before_change_count, after_change_count) {
        (Some(before), Some(after)) => after != before,
        _ => probe.as_deref() != Some(selected_text.as_str()),
    };
    if selected_text.trim().is_empty() || !copy_changed {
        return Err(TranslateError::EmptyOrNonTextClipboard);
    }

    restore.restore_now()?;
    Ok(Copied {
        text: selected_text,
        html,
        from,
    })
}

/// Whether the clipboard provably still holds what the capture left there
/// before the copy gesture: the same revision as the snapshot where the
/// platform has one, otherwise our probe text (and, where the platform can
/// name the owner, our process owning it). Anything unprovable is `false`.
fn clipboard_still_ours<C: DesktopClipboard, P: Platform + ?Sized>(
    clipboard: &mut C,
    platform: &P,
    before: Option<i64>,
    probe: Option<&str>,
) -> bool {
    if let Some(before) = before {
        return platform.clipboard_revision() == Some(before);
    }
    let Some(probe) = probe else {
        return false;
    };
    if platform.clipboard_owner_attribution() {
        match platform.clipboard_owner_process() {
            Some(owner) if owner != std::process::id() => return false,
            _ => {}
        }
    }
    clipboard.read_copied_text().ok().as_deref() == Some(probe)
}

/// The attributed end of a capture (Windows), where a revision jump can't
/// reveal a foreign write. The text that would be sent, its owner and its
/// revision come from **one** snapshot (`read_attributed_clipboard_text`):
/// the bytes must have been written by the process the copy was sent to
/// (one of those that had the focus before the copy), and the clipboard
/// must still be at that revision when it is restored. An unchanged
/// revision means nothing was written (restoring is harmless); our own
/// ownership means only the probe is there. Anything else — an
/// inconsistent read, another owner, an unknown owner, a later write —
/// skips both the restore and the send.
fn finish_attributed_capture<C: DesktopClipboard, P: Platform + ?Sized>(
    restore: ClipboardRestoreGuard<'_, C, P>,
    platform: &P,
    before: Option<i64>,
    copy_targets: &[u32],
    probe: Option<String>,
    request: CopyRequest<'_>,
) -> Result<Copied, TranslateError> {
    let fail_closed = |restore: ClipboardRestoreGuard<'_, C, P>, why: &str| {
        tracing::warn!(?copy_targets, why, "skipping clipboard restore and send");
        restore.disarm();
        Err(TranslateError::ClipboardChangedDuringCapture)
    };
    let Some(snapshot) = platform.read_attributed_clipboard_text(request.with_html) else {
        return fail_closed(
            restore,
            "clipboard text, owner and revision not read consistently",
        );
    };
    let written = before != Some(snapshot.revision);
    let ours = snapshot.owner == Some(std::process::id());
    if written
        && !(ours && probe.is_some())
        && !snapshot
            .owner
            .is_some_and(|owner| platform.copies_for(owner, copy_targets))
    {
        return fail_closed(restore, "clipboard owner isn't the copied-from app");
    }
    let selected = match snapshot.text {
        None => Err(TranslateError::EmptyOrNonTextClipboard),
        Some(text) => {
            let copy_changed = if probe.is_some() {
                probe.as_deref() != Some(text.as_str())
            } else {
                written
            };
            if text.trim().is_empty() || !copy_changed {
                Err(TranslateError::EmptyOrNonTextClipboard)
            } else {
                Ok(text)
            }
        }
    };
    // Restore only over exactly what was read: a write since the snapshot
    // (even by the copied-from app) is left alone, and nothing is sent.
    if platform.clipboard_revision() != Some(snapshot.revision) {
        return fail_closed(restore, "clipboard changed after the attributed read");
    }
    match selected {
        Ok(text) => {
            restore.restore_now()?;
            Ok(Copied {
                text,
                html: snapshot.html,
                from: request.from.cloned(),
            })
        }
        // Nothing usable was copied: the guard puts the original back.
        Err(e) => Err(e),
    }
}

/// Send the paste keystroke, if `target` still has the focus and no key is
/// held. The selection was checked a moment ago, so nothing is waited for
/// but the clipboard: an app that can't open it drops the paste without a
/// word.
pub(crate) fn paste_if_target_current_with<P: Platform + ?Sized>(
    platform: &P,
    target: &DesktopTarget,
    written: Option<i64>,
) -> Result<PasteDisposition, TranslateError> {
    let (Some(identity), Recheck::Native { .. } | Recheck::Copy) =
        (target.exact_identity(), &target.recheck)
    else {
        return Ok(PasteDisposition::Unsupported);
    };
    let free = platform.clipboard_comes_free();
    if written.is_some() && platform.clipboard_revision() != written {
        return Ok(PasteDisposition::ClipboardChanged);
    }
    if !free {
        return Ok(PasteDisposition::ClipboardInUse);
    }
    Ok(match send_chord(platform, Chord::Paste, Some(identity))? {
        ChordResult::Sent => PasteDisposition::Sent,
        // With Alt down, for example, a window switch is under way.
        ChordResult::KeysHeld | ChordResult::FocusChanged => PasteDisposition::TargetChanged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{DestinationIdentity, Platform};
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum FakeContents {
        Empty,
        Text(String),
        Image {
            width: usize,
            height: usize,
            bytes: Vec<u8>,
        },
    }

    struct FakeClipboard {
        contents: FakeContents,
        copy_result: Result<String, TranslateError>,
        read_current_contents: bool,
        restore_count: usize,
    }

    impl FakeClipboard {
        fn with_text(text: &str) -> Self {
            Self {
                contents: FakeContents::Text(text.to_string()),
                copy_result: Ok("selected".to_string()),
                read_current_contents: false,
                restore_count: 0,
            }
        }
    }

    impl DesktopClipboard for FakeClipboard {
        fn snapshot(&mut self) -> Result<ClipboardContents, TranslateError> {
            Ok(match &self.contents {
                FakeContents::Empty => ClipboardContents::Empty,
                FakeContents::Text(text) => ClipboardContents::Text(text.clone()),
                FakeContents::Image {
                    width,
                    height,
                    bytes,
                } => ClipboardContents::Image {
                    width: *width,
                    height: *height,
                    bytes: bytes.clone(),
                },
            })
        }

        fn read_copied_text(&mut self) -> Result<String, TranslateError> {
            if self.read_current_contents {
                return match &self.contents {
                    FakeContents::Text(text) => Ok(text.clone()),
                    FakeContents::Empty | FakeContents::Image { .. } => {
                        Err(TranslateError::EmptyOrNonTextClipboard)
                    }
                };
            }
            std::mem::replace(&mut self.copy_result, Ok("selected".to_string()))
        }

        fn restore(&mut self, contents: ClipboardContents) -> Result<(), TranslateError> {
            self.restore_count += 1;
            self.contents = match contents {
                ClipboardContents::Empty => FakeContents::Empty,
                ClipboardContents::Text(text) => FakeContents::Text(text),
                ClipboardContents::Image {
                    width,
                    height,
                    bytes,
                } => FakeContents::Image {
                    width,
                    height,
                    bytes,
                },
            };
            Ok(())
        }

        fn write_text(&mut self, text: &str) -> Result<(), TranslateError> {
            self.contents = FakeContents::Text(text.to_string());
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakePlatform {
        current_destination: RefCell<Option<DestinationIdentity>>,
        paste_count: Cell<usize>,
        change_count: Cell<i64>,
        suppress_copy_change: Cell<bool>,
        generation_available: Cell<bool>,
        /// What `clipboard_is_plain` reports.
        plain: Cell<Option<bool>>,
        /// Extra revision bumps another app makes during the copy delay.
        foreign_writes: Cell<i64>,
        /// Bump the revision while the clipboard is being inspected.
        write_during_inspection: Cell<bool>,
        /// Fail the copy gesture (after any foreign writes landed).
        fail_copy: Cell<bool>,
    }

    impl Platform for FakePlatform {
        fn copy_selection_to_clipboard(&self) -> Result<(), TranslateError> {
            if !self.suppress_copy_change.get() {
                self.change_count.set(self.change_count.get() + 1);
            }
            self.change_count
                .set(self.change_count.get() + self.foreign_writes.get());
            if self.fail_copy.get() {
                return Err(TranslateError::Internal("modifiers held".into()));
            }
            Ok(())
        }

        fn clipboard_is_plain(&self) -> Option<bool> {
            if self.write_during_inspection.get() {
                self.change_count.set(self.change_count.get() + 1);
            }
            self.plain.get()
        }

        fn clipboard_revision_counts_writes(&self) -> bool {
            true
        }

        fn paste_from_clipboard(&self) -> Result<(), TranslateError> {
            self.paste_count.set(self.paste_count.get() + 1);
            Ok(())
        }

        fn active_destination_identity(&self) -> Option<DestinationIdentity> {
            self.current_destination.borrow().clone()
        }

        fn clipboard_revision(&self) -> Option<i64> {
            self.generation_available
                .get()
                .then(|| self.change_count.get())
        }
    }

    #[test]
    fn capture_restores_original_clipboard_when_selected_text_is_empty() {
        let mut clipboard = FakeClipboard::with_text("saved");
        clipboard.copy_result = Ok(String::new());
        let platform = FakePlatform::default();

        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);

        assert!(matches!(
            result,
            Err(TranslateError::EmptyOrNonTextClipboard)
        ));
        assert_eq!(clipboard.contents, FakeContents::Text("saved".into()));
        assert_eq!(clipboard.restore_count, 1);
    }

    #[test]
    fn capture_restores_initially_empty_clipboard() {
        let mut clipboard = FakeClipboard {
            contents: FakeContents::Empty,
            copy_result: Ok("selected".into()),
            read_current_contents: false,
            restore_count: 0,
        };
        let platform = FakePlatform::default();

        let snapshot = capture_selection_with(&mut clipboard, &platform, Duration::ZERO).unwrap();

        assert_eq!(snapshot.selected_text, "selected");
        assert_eq!(clipboard.contents, FakeContents::Empty);
        assert_eq!(clipboard.restore_count, 1);
    }

    #[test]
    fn capture_restores_supported_non_text_clipboard() {
        let image = FakeContents::Image {
            width: 1,
            height: 1,
            bytes: vec![1, 2, 3, 4],
        };
        let mut clipboard = FakeClipboard {
            contents: image.clone(),
            copy_result: Ok("selected".into()),
            read_current_contents: false,
            restore_count: 0,
        };
        let platform = FakePlatform::default();

        capture_selection_with(&mut clipboard, &platform, Duration::ZERO).unwrap();

        assert_eq!(clipboard.contents, image);
        assert_eq!(clipboard.restore_count, 1);
    }

    #[test]
    fn capture_restores_after_clipboard_read_failure() {
        let mut clipboard = FakeClipboard::with_text("saved");
        clipboard.copy_result = Err(TranslateError::InvalidClipboard("read failed".into()));
        let platform = FakePlatform::default();

        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);

        assert!(matches!(result, Err(TranslateError::InvalidClipboard(_))));
        assert_eq!(clipboard.contents, FakeContents::Text("saved".into()));
        assert_eq!(clipboard.restore_count, 1);
    }

    /// Round-4 finding: a failed gesture (`?` before the revision check)
    /// restored the snapshot over a copy another app made meanwhile.
    #[test]
    fn a_failed_gesture_never_restores_over_a_foreign_write() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = FakePlatform {
            generation_available: Cell::new(true),
            suppress_copy_change: Cell::new(true),
            foreign_writes: Cell::new(1),
            fail_copy: Cell::new(true),
            ..Default::default()
        };
        clipboard.contents = FakeContents::Text("newer copy".into());
        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);
        assert!(matches!(result, Err(TranslateError::Internal(_))));
        assert_eq!(clipboard.restore_count, 0);
        assert_eq!(clipboard.contents, FakeContents::Text("newer copy".into()));
    }

    #[test]
    fn a_failed_gesture_restores_an_unchanged_revision() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = FakePlatform {
            generation_available: Cell::new(true),
            suppress_copy_change: Cell::new(true),
            fail_copy: Cell::new(true),
            ..Default::default()
        };
        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);
        assert!(result.is_err());
        assert_eq!(clipboard.restore_count, 1);
        assert_eq!(clipboard.contents, FakeContents::Text("saved".into()));
    }

    #[test]
    fn a_failed_gesture_without_revisions_restores_only_over_our_probe() {
        // Probe still there → put the original back.
        let mut clipboard = FakeClipboard::with_text("saved");
        clipboard.read_current_contents = true;
        let platform = FakePlatform {
            fail_copy: Cell::new(true),
            ..Default::default()
        };
        assert!(capture_selection_with(&mut clipboard, &platform, Duration::ZERO).is_err());
        assert_eq!(clipboard.restore_count, 1);
        assert_eq!(clipboard.contents, FakeContents::Text("saved".into()));

        // Something else replaced the probe → leave it.
        let mut clipboard = FakeClipboard::with_text("saved");
        clipboard.copy_result = Ok("someone else's copy".into());
        assert!(capture_selection_with(&mut clipboard, &platform, Duration::ZERO).is_err());
        assert_eq!(clipboard.restore_count, 0);
    }

    #[test]
    fn capture_returns_text_and_originating_target() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = FakePlatform {
            current_destination: RefCell::new(Some(DestinationIdentity::for_test(41, 7))),
            ..Default::default()
        };

        let snapshot = capture_selection_with(&mut clipboard, &platform, Duration::ZERO).unwrap();

        assert_eq!(snapshot.selected_text, "selected");
        assert_eq!(snapshot.target, DesktopTarget::for_test(41, 7));
    }

    #[test]
    fn capture_rejects_copy_that_did_not_change_the_clipboard_without_generation_counter() {
        let mut clipboard = FakeClipboard::with_text("saved");
        clipboard.read_current_contents = true;
        let platform = FakePlatform {
            suppress_copy_change: Cell::new(true),
            ..Default::default()
        };

        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);

        assert!(matches!(
            result,
            Err(TranslateError::EmptyOrNonTextClipboard)
        ));
        assert_eq!(clipboard.contents, FakeContents::Text("saved".into()));
    }

    #[test]
    fn capture_accepts_same_text_without_generation_counter_when_copy_succeeds() {
        let mut clipboard = FakeClipboard::with_text("same text");
        clipboard.copy_result = Ok("same text".into());
        let platform = FakePlatform::default();

        let snapshot = capture_selection_with(&mut clipboard, &platform, Duration::ZERO).unwrap();

        assert_eq!(snapshot.selected_text, "same text");
        assert_eq!(clipboard.contents, FakeContents::Text("same text".into()));
    }

    fn counting_platform() -> FakePlatform {
        FakePlatform {
            generation_available: Cell::new(true),
            plain: Cell::new(Some(true)),
            ..Default::default()
        }
    }

    #[test]
    fn a_rich_clipboard_is_refused_before_anything_is_copied() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = counting_platform();
        platform.plain.set(Some(false));

        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);

        assert!(matches!(result, Err(TranslateError::ClipboardNotPlain)));
        assert_eq!(platform.change_count.get(), 0, "no copy was sent");
        assert_eq!(clipboard.restore_count, 0);
    }

    #[test]
    fn an_uninspectable_platform_keeps_capturing() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = counting_platform();
        platform.plain.set(None);

        let snapshot = capture_selection_with(&mut clipboard, &platform, Duration::ZERO).unwrap();

        assert_eq!(snapshot.selected_text, "selected");
    }

    #[test]
    fn inspection_and_snapshot_must_share_a_revision() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = counting_platform();
        platform.write_during_inspection.set(true);

        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);

        assert!(matches!(
            result,
            Err(TranslateError::ClipboardChangedDuringCapture)
        ));
        assert_eq!(clipboard.restore_count, 0);
    }

    #[test]
    fn a_foreign_write_during_the_copy_delay_skips_the_restore_on_success() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = counting_platform();
        platform.foreign_writes.set(1);

        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);

        assert!(matches!(
            result,
            Err(TranslateError::ClipboardChangedDuringCapture)
        ));
        assert_eq!(clipboard.restore_count, 0, "the other app's write stays");
    }

    #[test]
    fn a_foreign_write_during_the_copy_delay_skips_the_restore_on_error() {
        let mut clipboard = FakeClipboard::with_text("saved");
        clipboard.copy_result = Err(TranslateError::EmptyOrNonTextClipboard);
        let platform = counting_platform();
        platform.foreign_writes.set(1);

        let result = capture_selection_with(&mut clipboard, &platform, Duration::ZERO);

        assert!(matches!(
            result,
            Err(TranslateError::ClipboardChangedDuringCapture)
        ));
        assert_eq!(clipboard.restore_count, 0);
    }

    #[test]
    fn a_single_copy_still_restores() {
        let mut clipboard = FakeClipboard::with_text("saved");
        let platform = counting_platform();

        let snapshot = capture_selection_with(&mut clipboard, &platform, Duration::ZERO).unwrap();

        assert_eq!(snapshot.selected_text, "selected");
        assert_eq!(clipboard.restore_count, 1);
    }

    #[test]
    fn paste_is_refused_after_same_process_destination_changes() {
        let platform = FakePlatform {
            current_destination: RefCell::new(Some(DestinationIdentity::for_test(41, 99))),
            ..Default::default()
        };
        let original = DesktopTarget::for_test(41, 7);

        let result = paste_if_target_current_with(&platform, &original, None).unwrap();

        assert_eq!(result, PasteDisposition::TargetChanged);
        assert_eq!(platform.paste_count.get(), 0);
    }

    #[test]
    fn paste_succeeds_for_same_target() {
        let platform = FakePlatform {
            current_destination: RefCell::new(Some(DestinationIdentity::for_test(41, 7))),
            ..Default::default()
        };
        let original = DesktopTarget::for_test(41, 7);

        let result = paste_if_target_current_with(&platform, &original, None).unwrap();

        assert_eq!(result, PasteDisposition::Sent);
        assert_eq!(platform.paste_count.get(), 1);
    }

    #[test]
    fn paste_is_unsupported_without_verifiable_target() {
        let platform = FakePlatform::default();
        let original = DesktopTarget::unsupported();

        let result = paste_if_target_current_with(&platform, &original, None).unwrap();

        assert_eq!(result, PasteDisposition::Unsupported);
        assert_eq!(platform.paste_count.get(), 0);
    }
}
