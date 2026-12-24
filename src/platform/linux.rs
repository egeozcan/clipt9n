#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::SelectionAutomation;
#[cfg(target_os = "linux")]
use super::{
    x11, Chord, ChordResult, DestinationIdentity, Gestures, NativeSelection, Platform,
    RichClipboard, SelectionRead,
};
#[cfg(target_os = "linux")]
use crate::error::TranslateError;

const WAYLAND_UNSUPPORTED: &str = "Selected-text copy/paste automation is unavailable on native Wayland. Log in to an X11 session to use these shortcuts.";

fn selection_automation_for_session(
    session_type: Option<&str>,
    wayland_display: Option<&str>,
) -> SelectionAutomation {
    let native_wayland = session_type
        .map(|value| value.eq_ignore_ascii_case("wayland"))
        .unwrap_or_else(|| wayland_display.is_some());
    if native_wayland {
        SelectionAutomation::Unsupported(WAYLAND_UNSUPPORTED)
    } else {
        SelectionAutomation::Supported
    }
}

#[derive(Default)]
pub struct LinuxPlatform;

#[cfg(target_os = "linux")]
impl LinuxPlatform {
    /// Whether the X server can be asked about other apps at all. Under
    /// Wayland it only knows those that run through XWayland.
    fn has_x11(&self) -> bool {
        self.selection_automation() == SelectionAutomation::Supported
    }
}

#[cfg(target_os = "linux")]
impl Platform for LinuxPlatform {
    fn selection_automation(&self) -> SelectionAutomation {
        selection_automation_for_session(
            std::env::var("XDG_SESSION_TYPE").ok().as_deref(),
            std::env::var("WAYLAND_DISPLAY").ok().as_deref(),
        )
    }

    fn open_path(&self, path: &std::path::Path) -> Result<(), TranslateError> {
        std::process::Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| TranslateError::Internal(format!("xdg-open: {e}")))
    }

    fn ensure_selection_access(&self) -> Result<(), TranslateError> {
        match self.selection_automation() {
            SelectionAutomation::Supported => x11::ensure_usable(),
            SelectionAutomation::Unsupported(why) => Err(TranslateError::SelectionUnsupported(why)),
        }
    }

    fn note_stuck_keys(&self) {
        if self.has_x11() {
            x11::note_stuck_keys();
        }
    }

    fn note_released_keys(&self) {
        if self.has_x11() {
            x11::keys_released();
        }
    }

    fn desktop_work_area(&self) -> Option<[i32; 4]> {
        self.has_x11().then(x11::work_area).flatten()
    }

    fn held_keys_are_stuck(&self) -> bool {
        self.has_x11() && x11::held_keys_are_stuck()
    }

    fn keys_released(&self) -> bool {
        !self.has_x11() || x11::keys_released()
    }

    fn active_destination_identity(&self) -> Option<DestinationIdentity> {
        if !self.has_x11() {
            return None;
        }
        x11::focused().map(DestinationIdentity::from_x11)
    }

    fn gestures(&self) -> Gestures {
        if self.has_x11() {
            x11::gestures()
        } else {
            // The keystroke itself says what is missing.
            Gestures::CopyAndPaste
        }
    }

    fn read_selection(&self) -> SelectionRead {
        let highlighted = self.has_x11().then(x11::highlighted_text).flatten();
        match highlighted {
            Some(text) => SelectionRead::Text(NativeSelection {
                text,
                range: None,
                focused: false,
                writable: false,
                web: false,
                may_be_cut: false,
            }),
            None => SelectionRead::Unavailable,
        }
    }

    fn announces_selections(&self) -> bool {
        self.has_x11()
    }

    fn send_chord(
        &self,
        chord: Chord,
        expected: Option<&DestinationIdentity>,
    ) -> Result<ChordResult, TranslateError> {
        if let SelectionAutomation::Unsupported(why) = self.selection_automation() {
            return Err(TranslateError::SelectionUnsupported(why));
        }
        x11::send(chord, expected.and_then(DestinationIdentity::x11))
    }

    fn clipboard_mark(&self) -> Option<i64> {
        self.has_x11()
            .then(x11::clipboard_owner)
            .flatten()
            .map(i64::from)
    }

    fn clipboard_is_foreign(&self, at: &DestinationIdentity) -> bool {
        self.has_x11() && at.x11().is_some_and(x11::clipboard_is_foreign)
    }

    fn clipboard_is_empty(&self) -> Option<bool> {
        self.has_x11().then(x11::clipboard_is_empty).flatten()
    }

    fn clipboard_answers(&self) -> bool {
        !self.has_x11() || x11::clipboard_answers()
    }

    fn clipboard_is_plain(&self) -> Option<bool> {
        self.has_x11().then(x11::clipboard_is_plain).flatten()
    }

    fn snapshot_rich_clipboard(&self) -> Option<(RichClipboard, Option<i64>)> {
        x11::snapshot_formatted_text().map(|saved| (saved, None))
    }

    fn restore_rich_clipboard(&self, saved: &RichClipboard) -> Result<(), TranslateError> {
        x11::restore_formatted_text(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With tray-icon's GTK backend this panics ("GTK has not been
    /// initialized"), and the app runs without a tray icon. This module's
    /// tests also run on other systems, where a tray icon is something else.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_tray_icon_needs_no_running_gui_toolkit() {
        let tray = crate::tray::TrayHandle::build(Default::default(), &egui::Context::default());
        // Without a session bus, as in CI, there is nowhere to show it.
        if let Err(error) = tray {
            assert!(error.to_string().contains("D-Bus"), "{error}");
        }
    }

    #[test]
    fn native_wayland_reports_actionable_unsupported_capability() {
        let capability = selection_automation_for_session(Some("wayland"), Some("wayland-0"));

        let super::SelectionAutomation::Unsupported(message) = capability else {
            panic!("native Wayland must not claim to support synthetic keystrokes");
        };
        assert!(message.contains("Wayland"));
        assert!(message.contains("X11"));
    }

    #[test]
    fn x11_session_supports_synthetic_keystrokes() {
        assert_eq!(
            selection_automation_for_session(Some("x11"), None),
            super::SelectionAutomation::Supported
        );
    }
}
