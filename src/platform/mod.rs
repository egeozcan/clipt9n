//! Cross-platform abstraction layer. Per the design doc, all
//! `#[cfg(target_os = …)]` and `#[cfg(unix)]` blocks in the codebase live
//! inside this module (M8 grep-lint enforces this).

use std::ops::Range;
use std::time::Duration;

use crate::error::TranslateError;

pub mod front;
pub mod screen;
#[allow(dead_code)] // Each system uses its own part.
pub(crate) mod selection;
pub use selection::{
    Chord, ChordResult, CopiedHtml, Gestures, NativeSelection, NativeWrite, NoWrite, RichClipboard,
    SelectionRead,
};

/// Opaque identity for the desktop destination that currently owns keyboard
/// focus, as exact as the OS can tell. On macOS this retains the
/// Accessibility focused-window and focused-UI-element identities. Where
/// two fields of one window look the same to the OS, so do their
/// identities; replacing text therefore also needs the selection check
/// (`desktop_io`). Platforms that cannot provide a reliable identity return
/// `None` instead of constructing this value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DestinationIdentity(DestinationIdentityInner);

#[derive(Clone, Debug, PartialEq, Eq)]
enum DestinationIdentityInner {
    #[cfg(target_os = "macos")]
    MacOs(macos::MacOsDestinationIdentity),
    #[cfg(target_os = "linux")]
    X11(x11::Focus),
    #[cfg(target_os = "windows")]
    Windows(windows::Destination),
    #[cfg(test)]
    Test {
        process_id: i32,
        destination_id: u64,
        exact: bool,
    },
}

impl DestinationIdentity {
    #[cfg(target_os = "macos")]
    fn from_macos(identity: macos::MacOsDestinationIdentity) -> Self {
        Self(DestinationIdentityInner::MacOs(identity))
    }

    #[cfg(target_os = "macos")]
    fn macos(&self) -> Option<&macos::MacOsDestinationIdentity> {
        match &self.0 {
            DestinationIdentityInner::MacOs(identity) => Some(identity),
            #[cfg(test)]
            DestinationIdentityInner::Test { .. } => None,
        }
    }

    #[cfg(target_os = "linux")]
    fn from_x11(focus: x11::Focus) -> Self {
        Self(DestinationIdentityInner::X11(focus))
    }

    #[cfg(target_os = "linux")]
    fn x11(&self) -> Option<&x11::Focus> {
        match &self.0 {
            DestinationIdentityInner::X11(focus) => Some(focus),
            #[cfg(test)]
            DestinationIdentityInner::Test { .. } => None,
        }
    }

    #[cfg(target_os = "windows")]
    fn from_windows(destination: windows::Destination) -> Self {
        Self(DestinationIdentityInner::Windows(destination))
    }

    #[cfg(target_os = "windows")]
    fn windows(&self) -> Option<&windows::Destination> {
        match &self.0 {
            DestinationIdentityInner::Windows(destination) => Some(destination),
            #[cfg(test)]
            DestinationIdentityInner::Test { .. } => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(process_id: i32, destination_id: u64) -> Self {
        Self(DestinationIdentityInner::Test {
            process_id,
            destination_id,
            exact: true,
        })
    }

    #[cfg(test)]
    pub(crate) fn inexact_for_test(process_id: i32, destination_id: u64) -> Self {
        Self(DestinationIdentityInner::Test {
            process_id,
            destination_id,
            exact: false,
        })
    }

    /// Whether it is as exact as this OS can be. Otherwise the app didn't
    /// name its control: a copy may go there, but nothing may be written,
    /// because another control of the same window would look the same.
    pub fn is_exact(&self) -> bool {
        match self.0 {
            #[cfg(target_os = "macos")]
            DestinationIdentityInner::MacOs(_) => true,
            #[cfg(target_os = "linux")]
            DestinationIdentityInner::X11(_) => true,
            #[cfg(target_os = "windows")]
            DestinationIdentityInner::Windows(ref destination) => destination.is_exact(),
            #[cfg(test)]
            DestinationIdentityInner::Test { exact, .. } => exact,
        }
    }

    /// Names the app for the rest of this session, however many of its
    /// windows get the focus.
    pub fn app_key(&self) -> u64 {
        match self.0 {
            #[cfg(target_os = "macos")]
            DestinationIdentityInner::MacOs(ref identity) => identity.app_key(),
            #[cfg(target_os = "linux")]
            DestinationIdentityInner::X11(ref focus) => focus.app_key(),
            #[cfg(target_os = "windows")]
            DestinationIdentityInner::Windows(ref destination) => destination.app_key(),
            #[cfg(test)]
            DestinationIdentityInner::Test { process_id, .. } => process_id as u64,
        }
    }
}

/// The clipboard's text, its owner and its revision, read as **one**
/// consistent snapshot (Windows: under a single `OpenClipboard`, with the
/// sequence number unchanged from before the read to after it). Selection
/// capture attributes the bytes it sends with it — an owner read separately
/// from the text can belong to a later write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributedClipboardText {
    /// The text; `None` when the clipboard holds no text format.
    pub text: Option<String>,
    /// The HTML next to it, if it was asked for.
    pub html: CopiedHtml,
    /// Process owning the clipboard (its owner window's process).
    pub owner: Option<u32>,
    /// `clipboard_revision` the text and owner belong to.
    pub revision: i64,
}

/// The clipboard before a selection capture, read as **one** snapshot
/// (Windows: formats, text, owner and the revision *after* reading the
/// text, under a single `OpenClipboard`). Reading delayed-rendered text
/// makes its owner render it, which legitimately advances the revision;
/// the baseline is that post-render revision, not a pre-read one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardBaseline {
    /// No formats, or only plain-text ones (see `clipboard_is_plain`).
    pub plain: bool,
    /// The text; `None` when the clipboard holds no text format.
    pub text: Option<String>,
    /// Process owning the clipboard.
    pub owner: Option<u32>,
    /// `clipboard_revision` the formats and text belong to.
    pub revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionAutomation {
    Supported,
    Unsupported(&'static str),
}

/// Behavior an OS may need to provide to the rest of the app. Per-OS impls
/// in `macos.rs`, `linux.rs`, `windows.rs`. Defaults are no-ops.
pub trait Platform {
    /// Verify the OS-level prerequisites for registering a global hotkey.
    /// On macOS this checks Accessibility permission. On Linux/Windows this
    /// is a no-op. Returns an error with user-actionable messaging if the
    /// prereq is missing.
    fn ensure_hotkey_permissions(&self) -> Result<(), TranslateError> {
        Ok(())
    }

    /// Whether the user has requested reduced motion at the OS level.
    /// Default `false`. macOS reads `defaults read -g NSReduceMotionEnabled`;
    /// if the key is absent (most users) or the query fails, returns `false`.
    /// Other OSes use the default until a per-platform query is added.
    fn reduced_motion(&self) -> bool {
        false
    }

    /// Open a path in the OS default handler. macOS shells out to `open`,
    /// Linux to `xdg-open`, and Windows uses native `ShellExecuteW` (never a
    /// command shell). Best-effort; callers log failures and stay open.
    fn open_path(&self, path: &std::path::Path) -> Result<(), TranslateError> {
        let _ = path;
        Err(TranslateError::Internal(
            "open_path not implemented on this platform".into(),
        ))
    }

    /// Hide or show the app's Dock / taskbar / app-switcher presence.
    /// Menu-bar / tray-only apps call this with `false` at startup.
    /// macOS sets `NSApplicationActivationPolicyAccessory`. Windows
    /// taskbar suppression is handled at viewport-construction time
    /// via `ViewportBuilder::with_taskbar(false)`. Linux is a no-op
    /// because tray-only apps don't create top-level windows that
    /// would appear in the WM's task list. Best-effort: failures log
    /// at warn and are not propagated, since this is purely cosmetic.
    fn set_dock_visible(&self, visible: bool) {
        let _ = visible;
    }

    /// Bring the app to the foreground. Required for accessory-policy
    /// macOS apps that have no Dock icon — without this, sending
    /// `ViewportCommand::Focus` to a window when the user has tabbed
    /// away to another app does nothing because the OS keeps the other
    /// app activated. Calls `[NSApp activateIgnoringOtherApps:YES]` on
    /// macOS; no-op on Linux/Windows where window-level focus is
    /// sufficient.
    fn activate_app(&self) {}

    /// Open the OS settings page where the user can grant global hotkey /
    /// accessibility permission. macOS opens the Accessibility privacy pane;
    /// other platforms return an actionable unsupported error.
    fn open_accessibility_settings(&self) -> Result<(), TranslateError> {
        Err(TranslateError::Internal(
            "accessibility settings are not available on this platform".into(),
        ))
    }

    /// Whether copy/paste gesture automation is available in this desktop
    /// session. Native Wayland is explicitly unsupported until a portal or
    /// compositor adapter joins the X11-only path.
    fn selection_automation(&self) -> SelectionAutomation {
        SelectionAutomation::Supported
    }

    /// Whether selections can be read and keystrokes sent at all: the user
    /// allows it (macOS), and the session has the means (Linux). Otherwise
    /// every other question here goes unanswered, as if nothing were
    /// selected. Asked before the clipboard is touched. Never opens a
    /// dialog.
    fn ensure_selection_access(&self) -> Result<(), TranslateError> {
        Ok(())
    }

    /// Read the selected text of the focused app through the OS, without
    /// touching the clipboard. Bounded: an app that doesn't answer in time
    /// is `Unavailable`.
    fn read_selection(&self) -> SelectionRead {
        SelectionRead::Unavailable
    }

    /// The same for an app that has answered before: worth a longer wait.
    fn read_selection_patiently(&self) -> SelectionRead {
        self.read_selection()
    }

    /// Whether apps announce what the user selects (X11's `PRIMARY`), so
    /// that a copy without such an announcement may be something else.
    fn announces_selections(&self) -> bool {
        false
    }

    /// Which keystrokes are harmless in the focused app.
    fn gestures(&self) -> Gestures {
        Gestures::CopyAndPaste
    }

    /// Whether the control `at` would drop everything after the first line
    /// of a text, as far as the OS knows. Also of one that is pasted.
    fn takes_one_line(&self, at: &DestinationIdentity) -> bool {
        let _ = at;
        false
    }

    /// Replace the selected text of the control `at` through the OS, if it
    /// still is `expected`. Never writes more than once.
    fn write_selection(
        &self,
        at: &DestinationIdentity,
        expected: &str,
        replacement: &str,
    ) -> NativeWrite {
        let _ = (at, expected, replacement);
        NativeWrite::NotWritten
    }

    /// Every format of a clipboard that holds more than plain text, with
    /// the revision it was read at. `None` when a part of it couldn't be
    /// put back exactly; it must then be left alone.
    fn snapshot_rich_clipboard(&self) -> Option<(RichClipboard, Option<i64>)> {
        None
    }

    /// Put back what [`Self::snapshot_rich_clipboard`] saved.
    fn restore_rich_clipboard(&self, saved: &RichClipboard) -> Result<(), TranslateError> {
        let _ = saved;
        Err(TranslateError::Internal(
            "restoring formatted clipboard content is not implemented on this platform".into(),
        ))
    }

    /// Called once at the start: a key that is down now and stays down is
    /// stuck, and [`Self::keys_released`] ignores it.
    fn note_stuck_keys(&self) {}

    /// Whether no key is down that would change what a synthetic keystroke
    /// means (or, on X11, keep it from arriving).
    fn keys_released(&self) -> bool {
        true
    }

    /// How long the system's event that is being handled has waited for this
    /// thread. Zero where that isn't known.
    fn event_waited(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }

    /// Look at the keys now: one that is up isn't stuck. Called between the
    /// waits for them, because a key that is down in two waits and wasn't
    /// seen to come up in between counts as stuck.
    fn note_released_keys(&self) {}

    /// Asked after a wait for the keys that was in vain: whether the ones
    /// that are down are stuck. They are if they have been down since the
    /// end of an earlier such wait. From then on,
    /// [`Self::keys_released`] ignores them.
    fn held_keys_are_stuck(&self) -> bool {
        false
    }

    /// Send the copy or paste keystroke, but only to `expected` and only
    /// with no other key held. Never waits: waiting between the check and
    /// the keystroke would give the focus time to move. `expected` is
    /// `None` only for a first copy where the OS can't name the window, and
    /// where no app is harmed by that keystroke.
    fn send_chord(
        &self,
        chord: Chord,
        expected: Option<&DestinationIdentity>,
    ) -> Result<ChordResult, TranslateError> {
        if expected.is_some() && self.active_destination_identity().as_ref() != expected {
            return Ok(ChordResult::FocusChanged);
        }
        if !self.keys_released() {
            return Ok(ChordResult::KeysHeld);
        }
        match chord {
            Chord::Copy => self.copy_selection_to_clipboard()?,
            Chord::Paste => self.paste_from_clipboard()?,
        }
        Ok(ChordResult::Sent)
    }

    /// Ask the foreground app to copy its current selection to the system
    /// clipboard. This intentionally performs only the copy gesture; callers
    /// decide whether and how to restore prior clipboard contents. Use
    /// [`Self::send_chord`], which checks first where the keystroke goes.
    fn copy_selection_to_clipboard(&self) -> Result<(), TranslateError> {
        Err(TranslateError::Internal(
            "selected-text capture is not implemented on this platform".into(),
        ))
    }

    /// Ask the foreground app to paste from the system clipboard. Use
    /// [`Self::send_chord`], which checks first where the keystroke goes.
    fn paste_from_clipboard(&self) -> Result<(), TranslateError> {
        Err(TranslateError::Internal(
            "clipboard paste is not implemented on this platform".into(),
        ))
    }

    /// Platform clipboard generation, when available: macOS
    /// `NSPasteboard.changeCount`, Windows `GetClipboardSequenceNumber`,
    /// `None` elsewhere. Two uses: selection capture distinguishes "copy
    /// produced the same text" from "copy did nothing", and an automatic
    /// result write checks that nobody copied something newer since the
    /// source was captured (best-effort — read and write aren't atomic
    /// across processes).
    fn clipboard_revision(&self) -> Option<i64> {
        None
    }

    /// Something that changes as soon as an app copies, and can be asked for
    /// often. Where there is no revision (X11), the clipboard's owner.
    fn clipboard_mark(&self) -> Option<i64> {
        self.clipboard_revision()
    }

    /// Whether an app that pastes now can open the clipboard. Waits a moment
    /// for another program that has it open. Only Windows locks everybody
    /// else out.
    fn clipboard_comes_free(&self) -> bool {
        true
    }

    /// When after a copy the system itself opens the clipboard, with some
    /// room around it. `None`: never, or it is in nobody's way.
    fn clipboard_is_looked_at(&self) -> Option<Range<Duration>> {
        None
    }

    /// Whether the clipboard holds nothing a synthetic copy + restore
    /// could degrade: `Some(true)` for a genuinely empty clipboard or a
    /// single plain-text item, `Some(false)` for anything else **or
    /// anything that couldn't be inspected** (fail closed). `None` means
    /// this platform can't inspect at all and keeps the pre-check
    /// behaviour (Linux). macOS reads `NSPasteboard.pasteboardItems`,
    /// Windows `EnumClipboardFormats`.
    fn clipboard_is_plain(&self) -> Option<bool> {
        None
    }

    /// Whether nothing is on the clipboard. `Some(false)` also for contents
    /// that can't be read; `None`: this platform can't tell.
    fn clipboard_is_empty(&self) -> Option<bool> {
        None
    }

    /// Whether the app that has to hand out the clipboard's contents does
    /// so in reasonable time. Reading them may take very long otherwise.
    fn clipboard_answers(&self) -> bool {
        true
    }

    /// Whether the clipboard belongs to another app than the one it was
    /// just copied `at`, where that can be told without a revision (X11).
    /// A clipboard manager that has taken it over counts as another app.
    fn clipboard_is_foreign(&self, at: &DestinationIdentity) -> bool {
        let _ = at;
        false
    }

    /// Whether one copy moves [`Self::clipboard_revision`] by exactly one,
    /// so a larger jump across the copy delay means another app wrote
    /// meanwhile. True on macOS (`changeCount` moves per
    /// `clearContents`); false where a copy may bump it several times.
    fn clipboard_revision_counts_writes(&self) -> bool {
        false
    }

    /// Whether selection capture must attribute the copied clipboard to
    /// the process the synthetic copy was sent to, failing closed when it
    /// can't (Windows, where the revision can't tell a multi-format copy
    /// from a foreign write — see `clipboard_revision_counts_writes`).
    fn clipboard_owner_attribution(&self) -> bool {
        false
    }

    /// Processes that the synthetic copy goes to: the one of the focused
    /// control, and the one of the window around it. They differ in apps
    /// built on a web view, where the browser's own process copies.
    /// Captured before the copy.
    fn copy_target_processes(&self) -> Vec<u32> {
        Vec::new()
    }

    /// Whether what `process` wrote to the clipboard is the answer to a copy
    /// sent to `targets`.
    fn copies_for(&self, process: u32, targets: &[u32]) -> bool {
        targets.contains(&process)
    }

    /// Process that owns the clipboard now. Windows: `GetClipboardOwner`
    /// → `GetWindowThreadProcessId`; `None` when the owner is unknown
    /// (no owner window), which attribution treats as a mismatch.
    fn clipboard_owner_process(&self) -> Option<u32> {
        None
    }

    /// Text (with the HTML next to it, if asked for), owner and revision
    /// as one snapshot ([`AttributedClipboardText`]).
    /// `None` when they can't be read consistently (the clipboard changed
    /// during the read, couldn't be opened, or its text couldn't be read);
    /// attribution then fails closed. Only consulted where
    /// [`Self::clipboard_owner_attribution`] is true.
    fn read_attributed_clipboard_text(&self, with_html: bool) -> Option<AttributedClipboardText> {
        let _ = with_html;
        None
    }

    /// The pre-copy clipboard as one snapshot ([`ClipboardBaseline`]).
    /// `None` when it can't be read consistently; capture then fails
    /// closed. Only consulted where [`Self::clipboard_owner_attribution`]
    /// is true.
    fn read_clipboard_baseline(&self) -> Option<ClipboardBaseline> {
        None
    }

    /// Identity of the focused paste destination, as exact as the OS can
    /// tell, when it can be captured and revalidated reliably. Replacing
    /// also needs the selection check. Returning `None` makes inline
    /// replacement clipboard-only; callers must never fall back to a PID.
    fn active_destination_identity(&self) -> Option<DestinationIdentity> {
        None
    }

    /// Configure OS notification delivery for the app. macOS needs the
    /// bundle identifier registered with `notify-rust`; other platforms
    /// use the default notification backend behavior.
    fn configure_notifications(&self) -> Result<(), TranslateError> {
        Ok(())
    }

    /// Return the PID (process identifier) of the currently frontmost
    /// (focused) application. Used so clipt9n can restore focus to the
    /// app the user was in before summoning the prompt window. Returns
    /// `None` on platforms where this isn't available or when the query
    /// fails.
    fn frontmost_app_pid(&self) -> Option<i32> {
        None
    }

    /// Usable area (excluding menu bar / Dock / taskbar) of the display
    /// containing `point`, in the **window's** logical points with a
    /// top-left origin — the space the window's outer rect is reported in
    /// and outgoing position / size commands are converted from.
    /// `point` is in the window's logical points and `window_scale` is
    /// the window's current scale factor (physical px per logical point),
    /// so a platform with per-monitor scales decides in physical pixels:
    /// it picks the display there (monitor rectangles don't overlap) and
    /// converts its physical work area with the *window's* scale, not the
    /// display's (`monitors::work_area_containing`).
    /// `None` where the system names none (Linux); callers then take the
    /// whole display. macOS reports one global point space for every screen.
    fn work_area_at(&self, _point: egui::Pos2, _window_scale: f32) -> Option<egui::Rect> {
        None
    }

    /// The part of the desktop that panels leave free, in physical pixels
    /// (`[left, top, right, bottom]`): one for all displays together, as X11
    /// window managers name it. `None` elsewhere.
    fn desktop_work_area(&self) -> Option<[i32; 4]> {
        None
    }

    /// Activate (bring to foreground) the application with the given PID.
    /// Used after translation completes so the user lands back in their
    /// previous app automatically. No-op on unsupported platforms.
    fn activate_pid(&self, _pid: i32) {}

    /// Atomically replace `destination` with the same-filesystem `source`.
    /// Unix rename has replacement semantics; Windows overrides this with
    /// `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`.
    fn replace_file(
        &self,
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> Result<(), std::io::Error> {
        std::fs::rename(source, destination)
    }

    /// Make a completed atomic replacement durable in its containing
    /// directory. Unix directory entries require an explicit fsync; Windows'
    /// native replacement uses `MOVEFILE_WRITE_THROUGH` and keeps the default.
    fn sync_parent_directory(&self, parent: &std::path::Path) -> Result<(), std::io::Error> {
        #[cfg(unix)]
        {
            unix::sync_directory(parent)
        }
        #[cfg(not(unix))]
        {
            let _ = parent;
            Ok(())
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", test))]
#[allow(dead_code)] // Each system uses its own part.
mod formats;

#[cfg(any(target_os = "macos", test))]
mod focused;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::MacOsPlatform as ActivePlatform;

#[cfg(any(target_os = "linux", test))]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::LinuxPlatform as ActivePlatform;
#[cfg(target_os = "linux")]
mod x11;

pub(crate) mod monitors;
#[cfg(any(target_os = "windows", test))]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::WindowsPlatform as ActivePlatform;

#[cfg(unix)]
mod unix;

/// Construct the active platform impl for this build.
pub fn current() -> ActivePlatform {
    // Per-OS impls start as unit structs but may grow fields; using `default()`
    // keeps the call site stable.
    #[allow(clippy::default_constructed_unit_structs)]
    ActivePlatform::default()
}

/// Resolve logical "cmd" to the OS-native hotkey modifier.
pub fn cmd_modifier() -> crate::config::NativeModifier {
    cmd_modifier_impl()
}

#[cfg(target_os = "macos")]
fn cmd_modifier_impl() -> crate::config::NativeModifier {
    crate::config::NativeModifier::Meta
}

#[cfg(not(target_os = "macos"))]
fn cmd_modifier_impl() -> crate::config::NativeModifier {
    crate::config::NativeModifier::Ctrl
}

/// Give a tray builder its icon. On macOS the icon is drawn as a
/// template so the menu bar tints it; tray-icon only offers the
/// templated setter there, so other platforms use the plain one.
pub fn tray_builder_with_icon(
    builder: tray_icon::TrayIconBuilder,
    icon: tray_icon::Icon,
) -> tray_icon::TrayIconBuilder {
    #[cfg(target_os = "macos")]
    {
        builder.with_icon_templated(icon)
    }
    #[cfg(not(target_os = "macos"))]
    {
        builder.with_icon(icon)
    }
}

/// The system recolours the tray icon to match its bar (macOS template
/// images). Elsewhere the icon is shown as it is drawn.
pub const TRAY_ICON_IS_TINTED: bool = cfg!(target_os = "macos");

/// Replace a live tray icon, keeping macOS template rendering. The
/// plain setter there draws a non-template icon, which would render the
/// menu-bar glyph as opaque black after every status change.
pub fn set_tray_icon(tray: &tray_icon::TrayIcon, icon: tray_icon::Icon) -> tray_icon::Result<()> {
    #[cfg(target_os = "macos")]
    {
        tray.set_icon_templated(Some(icon))
    }
    #[cfg(not(target_os = "macos"))]
    {
        tray.set_icon(Some(icon))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // failure stages are constructed only by cfg(test) injection helpers
pub(crate) enum SecureWriteFailure {
    None,
    Permission,
    Rename,
}

/// Atomically replace a regular file with owner-only contents. Platforms
/// without enforceable owner-only creation semantics fail closed.
pub(crate) fn secure_atomic_write(
    path: &std::path::Path,
    contents: &[u8],
) -> Result<(), std::io::Error> {
    secure_atomic_write_impl(path, contents, SecureWriteFailure::None)
}

/// Let only the current user read and write an existing file. Follows a
/// symlink the user made. Elsewhere the per-user config folder protects it.
#[cfg(unix)]
pub(crate) fn make_private(path: &std::path::Path) -> Result<(), std::io::Error> {
    unix::set_owner_only_permissions(&path.canonicalize()?)
}

#[cfg(not(unix))]
pub(crate) fn make_private(_path: &std::path::Path) -> Result<(), std::io::Error> {
    Ok(())
}

#[cfg(unix)]
pub(crate) fn secure_read_file(path: &std::path::Path) -> Result<Vec<u8>, std::io::Error> {
    unix::secure_read_file(path)
}

#[cfg(not(unix))]
pub(crate) fn secure_read_file(_path: &std::path::Path) -> Result<Vec<u8>, std::io::Error> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "secure file-backed secret storage is unavailable on this platform; use the OS keychain",
    ))
}

/// Probe an optional legacy secret file without making keychain-only first
/// run depend on file-backed secret support. `Ok(None)` means the path is
/// absent; an existing path that cannot be read securely is an error.
#[cfg(unix)]
pub(crate) fn probe_secure_legacy_file(
    path: &std::path::Path,
) -> Result<Option<Vec<u8>>, std::io::Error> {
    match secure_read_file(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(not(unix))]
pub(crate) fn probe_secure_legacy_file(
    path: &std::path::Path,
) -> Result<Option<Vec<u8>>, std::io::Error> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!(
                "legacy secret exists at {} but secure file-backed secret storage is unavailable on this platform; move it to a Unix host for recovery",
                path.display()
            ),
        )),
        Err(e) => Err(e),
    }
}

#[cfg(unix)]
fn secure_atomic_write_impl(
    path: &std::path::Path,
    contents: &[u8],
    failure: SecureWriteFailure,
) -> Result<(), std::io::Error> {
    unix::secure_atomic_write(path, contents, failure)
}

#[cfg(not(unix))]
fn secure_atomic_write_impl(
    _path: &std::path::Path,
    _contents: &[u8],
    _failure: SecureWriteFailure,
) -> Result<(), std::io::Error> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "secure file-backed secret storage is unavailable on this platform; use the OS keychain",
    ))
}

#[cfg(unix)]
pub(crate) fn rename_legacy_key_to_recovery(
    source: &std::path::Path,
    recovery: &std::path::Path,
) -> Result<(), std::io::Error> {
    unix::rename_legacy_key_to_recovery(source, recovery)
}

#[cfg(not(unix))]
pub(crate) fn rename_legacy_key_to_recovery(
    _source: &std::path::Path,
    _recovery: &std::path::Path,
) -> Result<(), std::io::Error> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "safe legacy-key recovery rename is unavailable on this platform",
    ))
}

#[cfg(test)]
pub(crate) fn secure_atomic_write_with_failure_for_test(
    path: &std::path::Path,
    contents: &[u8],
    failure: SecureWriteFailure,
) -> Result<(), std::io::Error> {
    secure_atomic_write_impl(path, contents, failure)
}

#[cfg(all(test, unix))]
pub(crate) fn create_file_symlink_for_test(
    target: &std::path::Path,
    link: &std::path::Path,
) -> Result<(), std::io::Error> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(all(test, windows))]
pub(crate) fn create_file_symlink_for_test(
    target: &std::path::Path,
    link: &std::path::Path,
) -> Result<(), std::io::Error> {
    std::os::windows::fs::symlink_file(target, link)
}

pub(crate) const fn secure_file_storage_supported() -> bool {
    cfg!(unix)
}

#[cfg(test)]
pub(crate) fn secure_file_storage_supported_for_test() -> bool {
    secure_file_storage_supported()
}

#[cfg(test)]
pub(crate) fn owner_only_permissions_are_enforced_for_test(
    path: &std::path::Path,
) -> Result<bool, std::io::Error> {
    owner_only_permissions_are_enforced_for_test_impl(path)
}

#[cfg(all(test, unix))]
fn owner_only_permissions_are_enforced_for_test_impl(
    path: &std::path::Path,
) -> Result<bool, std::io::Error> {
    use std::os::unix::fs::PermissionsExt;

    let mode = std::fs::metadata(path)?.permissions().mode() & 0o777;
    Ok(mode == 0o600)
}

#[cfg(all(test, not(unix)))]
fn owner_only_permissions_are_enforced_for_test_impl(
    _path: &std::path::Path,
) -> Result<bool, std::io::Error> {
    Ok(true)
}

/// Install a SIGHUP-driven reload listener. On Unix (Linux/macOS) this
/// spawns a tokio task that forwards every SIGHUP delivery to `tx`. On
/// Windows this is a no-op (signal model differs; tray-menu "Reload
/// glossary" is the equivalent affordance there in M7).
///
/// Infallible: signal-install errors on Unix are logged inside the
/// spawned task rather than propagated. Callers can rely on this not
/// being a startup failure mode.
#[cfg(unix)]
pub fn install_sighup_reload(
    rt: &tokio::runtime::Runtime,
    tx: crossbeam_channel::Sender<()>,
    wake: impl Fn() + Send + 'static,
) {
    unix::install(rt, tx, wake);
}

#[cfg(not(unix))]
pub fn install_sighup_reload(
    _rt: &tokio::runtime::Runtime,
    _tx: crossbeam_channel::Sender<()>,
    _wake: impl Fn() + Send + 'static,
) {
}

/// The clipboard that clipt9n's own text fields use. Without a feature of
/// eframe it is one that no other app knows of.
#[cfg(test)]
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn text_field_clipboard() -> egui_winit::clipboard::Clipboard {
    // SAFETY: there is no display handle that would have to stay valid.
    unsafe { egui_winit::clipboard::Clipboard::new(None) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_platform_constructs() {
        let _ = current();
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn cmd_modifier_resolves_to_macos_meta() {
        assert_eq!(cmd_modifier(), crate::config::NativeModifier::Meta);
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn cmd_modifier_resolves_to_ctrl_off_macos() {
        assert_eq!(cmd_modifier(), crate::config::NativeModifier::Ctrl);
    }

    #[test]
    fn no_op_default_succeeds() {
        struct Stub;
        impl Platform for Stub {}
        assert!(Stub.ensure_hotkey_permissions().is_ok());
    }

    #[test]
    fn default_reduced_motion_is_false() {
        struct Stub;
        impl Platform for Stub {}
        assert!(!Stub.reduced_motion());
    }

    // Shells out to `defaults` on macOS; <50ms on real hardware but may slow
    // or fail in sandboxed CI environments. Mark `#[ignore]` if that happens.
    #[test]
    fn current_platform_reduced_motion_does_not_panic() {
        // Whatever the OS reports, we just need a clean call.
        let _ = current().reduced_motion();
    }

    #[test]
    fn current_platform_atomically_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("candidate.tmp");
        let destination = dir.path().join("config.toml");
        std::fs::write(&source, "new").unwrap();
        std::fs::write(&destination, "old").unwrap();

        current().replace_file(&source, &destination).unwrap();

        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "new");
        assert!(!source.exists());
    }

    #[test]
    #[cfg(not(unix))]
    fn optional_legacy_probe_distinguishes_absent_from_unsupported_existing_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join(".history-key");
        assert_eq!(probe_secure_legacy_file(&path).unwrap(), None);

        std::fs::write(&path, [7u8; 32]).unwrap();
        let err = probe_secure_legacy_file(&path).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
        assert!(err.to_string().contains("legacy secret exists"));
    }

    #[test]
    fn install_sighup_reload_does_not_panic_on_current_platform() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let (tx, _rx) = crossbeam_channel::unbounded::<()>();
        // Infallible — Unix installs a real listener, Windows is no-op.
        install_sighup_reload(&rt, tx, || {});
    }
}
