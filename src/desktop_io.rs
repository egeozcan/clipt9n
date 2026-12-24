//! Safe, testable boundary for selected-text capture and inline paste.

use std::borrow::Cow;
use std::time::Duration;

use crate::error::TranslateError;
use crate::platform::{DestinationIdentity, Platform};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopTarget(Option<DestinationIdentity>);

impl DesktopTarget {
    fn from_identity(identity: Option<DestinationIdentity>) -> Self {
        Self(identity)
    }

    #[cfg(test)]
    pub(crate) fn for_test(process_id: i32, destination_id: u64) -> Self {
        Self(Some(DestinationIdentity::for_test(
            process_id,
            destination_id,
        )))
    }

    #[cfg(test)]
    pub(crate) fn unsupported() -> Self {
        Self(None)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub selected_text: String,
    pub target: DesktopTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteDisposition {
    Pasted,
    TargetChanged,
    Unsupported,
}

pub trait DesktopIo: Send {
    fn capture_selection(
        &mut self,
        copy_delay: Duration,
    ) -> Result<SelectionSnapshot, TranslateError>;

    fn write_clipboard(&mut self, text: &str) -> Result<(), TranslateError>;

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

    fn paste_if_target_current(
        &mut self,
        target: &DesktopTarget,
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
#[derive(Default)]
pub struct SystemDesktopIo;

impl DesktopIo for SystemDesktopIo {
    fn capture_selection(
        &mut self,
        copy_delay: Duration,
    ) -> Result<SelectionSnapshot, TranslateError> {
        let mut clipboard = ArboardDesktopClipboard::new()?;
        capture_selection_with(&mut clipboard, &crate::platform::current(), copy_delay)
    }

    fn write_clipboard(&mut self, text: &str) -> Result<(), TranslateError> {
        ArboardDesktopClipboard::new()?.write_text(text)
    }

    fn read_clipboard_text(&mut self) -> Result<String, TranslateError> {
        ArboardDesktopClipboard::new()?.read_copied_text()
    }

    fn clipboard_revision(&self) -> Option<i64> {
        crate::platform::current().clipboard_revision()
    }

    fn clipboard_print(&mut self) -> Option<ClipboardPrint> {
        ArboardDesktopClipboard::new().ok()?.print()
    }

    fn paste_if_target_current(
        &mut self,
        target: &DesktopTarget,
    ) -> Result<PasteDisposition, TranslateError> {
        // Let the destination observe the clipboard ownership change before
        // sending Paste, then verify focus at the last possible moment.
        std::thread::sleep(Duration::from_millis(20));
        paste_if_target_current_with(&crate::platform::current(), target)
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
        match self.inner.get_text() {
            Ok(text) => Ok(ClipboardContents::Text(text)),
            Err(arboard::Error::ContentNotAvailable) => match self.inner.get_image() {
                Ok(image) => Ok(ClipboardContents::Image {
                    width: image.width,
                    height: image.height,
                    bytes: image.bytes.into_owned(),
                }),
                Err(arboard::Error::ContentNotAvailable) => Ok(ClipboardContents::Empty),
                Err(error) => Err(clipboard_error("reading image from", error)),
            },
            Err(error) => Err(clipboard_error("reading text from", error)),
        }
    }

    fn read_copied_text(&mut self) -> Result<String, TranslateError> {
        self.inner.get_text().map_err(|error| match error {
            arboard::Error::ContentNotAvailable => TranslateError::EmptyOrNonTextClipboard,
            other => clipboard_error("reading copied text from", other),
        })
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

struct ClipboardRestoreGuard<'a, C: DesktopClipboard> {
    clipboard: &'a mut C,
    original: Option<ClipboardContents>,
}

impl<'a, C: DesktopClipboard> ClipboardRestoreGuard<'a, C> {
    fn new(clipboard: &'a mut C, original: ClipboardContents) -> Self {
        Self {
            clipboard,
            original: Some(original),
        }
    }

    /// Leave the clipboard as it is now (someone else wrote to it).
    fn disarm(mut self) {
        self.original = None;
    }

    fn restore_now(mut self) -> Result<(), TranslateError> {
        let original = self.original.take().expect("restore guard is armed");
        self.clipboard.restore(original)
    }
}

impl<C: DesktopClipboard> Drop for ClipboardRestoreGuard<'_, C> {
    fn drop(&mut self) {
        let Some(original) = self.original.take() else {
            return;
        };
        if let Err(error) = self.clipboard.restore(original) {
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

/// Selected-text capture: snapshot, synthetic copy, read, restore.
///
/// Guards (B21, best-effort):
/// - Where the platform can inspect formats, a clipboard holding more
///   than one plain-text item (or anything it can't inspect) is refused
///   *before* the copy — restoring it through text/image snapshots would
///   degrade it. The inspection and the snapshot must see the same
///   revision, else the capture is refused too.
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
pub(crate) fn capture_selection_with<C: DesktopClipboard, P: Platform + ?Sized>(
    clipboard: &mut C,
    platform: &P,
    copy_delay: Duration,
) -> Result<SelectionSnapshot, TranslateError> {
    // Destination identity must be captured before Copy: Copy itself can
    // trigger focus changes in applications with custom clipboard handling.
    let target = DesktopTarget::from_identity(platform.active_destination_identity());
    let attribute = platform.clipboard_owner_attribution();
    let copy_target = if attribute {
        platform.copy_target_process()
    } else {
        None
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
        if !baseline.plain {
            return Err(TranslateError::ClipboardNotPlain);
        }
        let original = match baseline.text {
            Some(text) => ClipboardContents::Text(text),
            None => ClipboardContents::Empty,
        };
        (Some(baseline.revision), original)
    } else {
        let before_change_count = platform.clipboard_revision();
        if platform.clipboard_is_plain() == Some(false) {
            return Err(TranslateError::ClipboardNotPlain);
        }
        let original = clipboard.snapshot()?;
        if platform.clipboard_revision() != before_change_count {
            // The inspection and the snapshot saw different clipboards.
            return Err(TranslateError::ClipboardChangedDuringCapture);
        }
        (before_change_count, original)
    };
    let restore = ClipboardRestoreGuard::new(clipboard, original);
    // Linux does not expose a clipboard generation through the platform
    // seam (and Windows can report none without clipboard access). Put a unique non-secret probe on the clipboard
    // before Copy so a no-op gesture is distinguishable even when the selected
    // text happens to equal the user's original clipboard. The restore guard
    // puts text, image, or empty contents back on every exit path.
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

    if let Err(e) = platform.copy_selection_to_clipboard() {
        // The gesture failed (e.g. Windows timed out waiting for the
        // hotkey modifiers). Another app may have written meanwhile:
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
    std::thread::sleep(copy_delay);
    if attribute {
        return finish_attributed_capture(
            restore,
            platform,
            before_change_count,
            copy_target,
            probe,
            target,
        );
    }
    let read = restore.clipboard.read_copied_text();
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
    Ok(SelectionSnapshot {
        selected_text,
        target,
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
/// (the foreground process captured before the copy), and the clipboard
/// must still be at that revision when it is restored. An unchanged
/// revision means nothing was written (restoring is harmless); our own
/// ownership means only the probe is there. Anything else — an
/// inconsistent read, another owner, an unknown owner, a later write —
/// skips both the restore and the send.
fn finish_attributed_capture<C: DesktopClipboard, P: Platform + ?Sized>(
    restore: ClipboardRestoreGuard<'_, C>,
    platform: &P,
    before: Option<i64>,
    copy_target: Option<u32>,
    probe: Option<String>,
    target: DesktopTarget,
) -> Result<SelectionSnapshot, TranslateError> {
    let fail_closed = |restore: ClipboardRestoreGuard<'_, C>, why: &str| {
        tracing::warn!(?copy_target, why, "skipping clipboard restore and send");
        restore.disarm();
        Err(TranslateError::ClipboardChangedDuringCapture)
    };
    let Some(snapshot) = platform.read_attributed_clipboard_text() else {
        return fail_closed(
            restore,
            "clipboard text, owner and revision not read consistently",
        );
    };
    let written = before != Some(snapshot.revision);
    let ours = snapshot.owner == Some(std::process::id());
    if written
        && !(ours && probe.is_some())
        && (copy_target.is_none() || snapshot.owner != copy_target)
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
        Ok(selected_text) => {
            restore.restore_now()?;
            Ok(SelectionSnapshot {
                selected_text,
                target,
            })
        }
        // Nothing usable was copied: the guard puts the original back.
        Err(e) => Err(e),
    }
}

fn paste_if_target_current_with<P: Platform>(
    platform: &P,
    target: &DesktopTarget,
) -> Result<PasteDisposition, TranslateError> {
    let Some(expected_destination) = target.0.as_ref() else {
        return Ok(PasteDisposition::Unsupported);
    };
    let Some(current_destination) = platform.active_destination_identity() else {
        return Ok(PasteDisposition::Unsupported);
    };
    if &current_destination != expected_destination {
        return Ok(PasteDisposition::TargetChanged);
    }

    platform.paste_from_clipboard()?;
    Ok(PasteDisposition::Pasted)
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

        let result = paste_if_target_current_with(&platform, &original).unwrap();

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

        let result = paste_if_target_current_with(&platform, &original).unwrap();

        assert_eq!(result, PasteDisposition::Pasted);
        assert_eq!(platform.paste_count.get(), 1);
    }

    #[test]
    fn paste_is_unsupported_without_verifiable_target() {
        let platform = FakePlatform::default();
        let original = DesktopTarget::unsupported();

        let result = paste_if_target_current_with(&platform, &original).unwrap();

        assert_eq!(result, PasteDisposition::Unsupported);
        assert_eq!(platform.paste_count.get(), 0);
    }
}
