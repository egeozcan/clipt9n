//! macOS-specific platform integration.
//!
//! Provides Accessibility-permission detection so the app can surface a tray
//! warning when the global hotkey can't be registered.
//!
//! We call the Accessibility APIs directly via FFI rather than going through
//! the `objc2-application-services` wrapper. The prompt variant is best-effort
//! and paired with opening System Settings because local ad-hoc app rebuilds
//! can leave stale TCC entries behind.

mod ax;
mod objc;
mod pasteboard;
#[cfg(test)]
mod textedit;

use std::ffi::c_void;
use std::os::raw::{c_char, c_long};
use std::process::Command;

pub(super) use ax::MacOsDestinationIdentity;

use super::selection::{is_mac_remote_desktop, is_mac_terminal};
use super::{
    DestinationIdentity, Gestures, NativeWrite, NoWrite, Platform, RichClipboard, SelectionRead,
};
use crate::error::TranslateError;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
    fn CGEventCreateKeyboardEvent(
        source: *const c_void,
        virtual_key: u16,
        key_down: bool,
    ) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    static kCFBooleanTrue: *const c_void;
    static kAXTrustedCheckOptionPrompt: *const c_void;
}

// AppKit is used for `[NSApplication sharedApplication]
// setActivationPolicy:]`. The lib-name link is what pulls the framework
// in; the actual symbol lookup goes through the Objective-C runtime
// below.
#[link(name = "AppKit", kind = "framework")]
extern "C" {}

#[link(name = "objc")]
extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    // Declared as a bare `fn()` because objc_msgSend has no fixed
    // signature on arm64 — callers transmute it to the per-call
    // signature at the call site (the standard Rust idiom for
    // direct objc FFI without the `objc2` crate).
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
    #[cfg(not(target_arch = "aarch64"))]
    fn objc_msgSend_stret();
}

#[derive(Default)]
pub struct MacOsPlatform;

impl Platform for MacOsPlatform {
    fn ensure_hotkey_permissions(&self) -> Result<(), TranslateError> {
        accessibility_probe_result(is_process_trusted_with_prompt())
    }

    fn reduced_motion(&self) -> bool {
        // stderr is intentionally discarded: `domain ... does not exist` fires
        // for users who have never toggled NSReduceMotionEnabled and is the
        // expected case, not an error worth logging.
        match Command::new("defaults")
            .args(["read", "-g", "NSReduceMotionEnabled"])
            .output()
        {
            Ok(out) if out.status.success() => {
                let s = String::from_utf8_lossy(&out.stdout);
                parse_reduce_motion_output(&s)
            }
            // Any failure (key unset, defaults missing, sandbox denied)
            // → assume reduce-motion is off. Spec a11y baseline accepts
            // false-negative > false-positive here.
            _ => false,
        }
    }

    fn open_path(&self, path: &std::path::Path) -> Result<(), crate::error::TranslateError> {
        Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| crate::error::TranslateError::Internal(format!("open: {e}")))
    }

    fn set_dock_visible(&self, visible: bool) {
        // Must be called on the main thread after NSApplication is
        // initialized — main.rs invokes this from the eframe creator
        // closure, which winit guarantees runs on the main thread
        // post-NSApp init.
        let policy = if visible {
            NS_APPLICATION_ACTIVATION_POLICY_REGULAR
        } else {
            NS_APPLICATION_ACTIVATION_POLICY_ACCESSORY
        };
        unsafe { set_activation_policy(policy) };
    }

    fn activate_app(&self) {
        unsafe { activate_ignoring_other_apps() };
    }

    fn open_accessibility_settings(&self) -> Result<(), TranslateError> {
        Command::new("open")
            .arg(ACCESSIBILITY_SETTINGS_URL)
            .spawn()
            .map(|_| ())
            .map_err(|e| TranslateError::Internal(format!("open accessibility settings: {e}")))
    }

    fn copy_selection_to_clipboard(&self) -> Result<(), TranslateError> {
        post_cmd(KEY_C)
    }

    fn paste_from_clipboard(&self) -> Result<(), TranslateError> {
        post_cmd(KEY_V)
    }

    fn clipboard_revision(&self) -> Option<i64> {
        pasteboard::change_count()
    }

    fn clipboard_is_plain(&self) -> Option<bool> {
        // Fail closed: anything we can't inspect counts as "not plain".
        Some(pasteboard::types().is_some_and(|items| pasteboard::is_plain(&items)))
    }

    fn snapshot_rich_clipboard(&self) -> Option<(RichClipboard, Option<i64>)> {
        pasteboard::snapshot().map(|(saved, revision)| (saved, Some(revision)))
    }

    fn restore_rich_clipboard(&self, saved: &RichClipboard) -> Result<(), TranslateError> {
        if pasteboard::restore(saved) {
            Ok(())
        } else {
            Err(TranslateError::Internal(
                "the pasteboard didn't take its contents back".into(),
            ))
        }
    }

    fn clipboard_revision_counts_writes(&self) -> bool {
        // `changeCount` moves once per `clearContents`, i.e. once per copy.
        true
    }

    fn active_destination_identity(&self) -> Option<DestinationIdentity> {
        ax::focused_destination().map(DestinationIdentity::from_macos)
    }

    fn ensure_selection_access(&self) -> Result<(), TranslateError> {
        accessibility_probe_result(is_process_trusted())
    }

    fn read_selection(&self) -> SelectionRead {
        ax::read_selection(ax::READ_BUDGET, is_terminal)
    }

    fn read_selection_patiently(&self) -> SelectionRead {
        ax::read_selection(ax::PATIENT_BUDGET, is_terminal)
    }

    fn write_selection(
        &self,
        at: &DestinationIdentity,
        expected: &str,
        replacement: &str,
    ) -> NativeWrite {
        match at.macos() {
            Some(at) => ax::write_selection(at, expected, replacement),
            None => NativeWrite::NotWritten,
        }
    }

    fn gestures(&self) -> Gestures {
        let focused = ax::focused_process().or_else(|| self.frontmost_app_pid());
        let is_risky = |process| {
            is_app(process, |id, name| {
                is_mac_terminal(id, name) || is_mac_remote_desktop(id, name)
            })
        };
        if focused.is_some_and(is_risky) {
            // Cmd+C is harmless in a terminal, but a paste goes to the
            // shell. In a window into another computer, even Cmd+C may be
            // an interrupt.
            Gestures::CopyOnly(NoWrite::Unsafe)
        } else {
            Gestures::CopyAndPaste
        }
    }

    fn configure_notifications(&self) -> Result<(), TranslateError> {
        notify_rust::set_application(notification_bundle_identifier())
            .map_err(|e| TranslateError::Config(format!("notification failed: {e}")))
    }

    fn frontmost_app_pid(&self) -> Option<i32> {
        unsafe { frontmost_application_pid() }
    }

    fn activate_pid(&self, pid: i32) {
        unsafe { activate_running_application(pid) };
    }

    fn work_area_at(&self, point: egui::Pos2, _window_scale: f32) -> Option<egui::Rect> {
        // Cocoa screen frames are already in the same points as `point`
        // on every display; no physical-pixel step needed.
        // SAFETY: NSScreen class methods are main-thread only; the app
        // calls this from `eframe::App::logic` / `ui`, i.e. the main thread.
        let screens = unsafe { screen_frames() }?;
        work_area_containing(&screens, point)
    }
}

/// `frame` and `visibleFrame` of one `NSScreen`, in Cocoa coordinates
/// (bottom-left origin at the primary screen's bottom-left).
#[derive(Clone, Copy, Debug, PartialEq)]
struct ScreenFrames {
    frame: CgRect,
    visible: CgRect,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct CgRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// Map Cocoa screen frames to a top-left-origin work area containing
/// `point` (falling back to the primary screen when no screen does).
fn work_area_containing(screens: &[ScreenFrames], point: egui::Pos2) -> Option<egui::Rect> {
    let primary_h = screens.first()?.frame.h;
    let flip = |r: CgRect| {
        egui::Rect::from_min_size(
            egui::pos2(r.x as f32, (primary_h - (r.y + r.h)) as f32),
            egui::vec2(r.w as f32, r.h as f32),
        )
    };
    let screen = screens
        .iter()
        .find(|s| flip(s.frame).contains(point))
        .or_else(|| screens.first())?;
    Some(flip(screen.visible))
}

/// `[[NSScreen screens] ...]` frames, primary first.
///
/// Safety: main thread only.
unsafe fn screen_frames() -> Option<Vec<ScreenFrames>> {
    let cls: Class = objc_getClass(c"NSScreen".as_ptr());
    if cls.is_null() {
        return None;
    }
    let screens_sel: Sel = sel_registerName(c"screens".as_ptr());
    let screens_fn: extern "C" fn(Class, Sel) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    let array = screens_fn(cls, screens_sel);
    if array.is_null() {
        return None;
    }
    let count_sel: Sel = sel_registerName(c"count".as_ptr());
    let count_fn: extern "C" fn(Id, Sel) -> usize = std::mem::transmute(objc_msgSend as *const ());
    let at_sel: Sel = sel_registerName(c"objectAtIndex:".as_ptr());
    let at_fn: extern "C" fn(Id, Sel, usize) -> Id = std::mem::transmute(objc_msgSend as *const ());
    let frame_sel: Sel = sel_registerName(c"frame".as_ptr());
    let visible_sel: Sel = sel_registerName(c"visibleFrame".as_ptr());
    let n = count_fn(array, count_sel);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let screen = at_fn(array, at_sel, i);
        if screen.is_null() {
            continue;
        }
        out.push(ScreenFrames {
            frame: rect_msg(screen, frame_sel),
            visible: rect_msg(screen, visible_sel),
        });
    }
    (!out.is_empty()).then_some(out)
}

/// Send a message returning an `NSRect`. On arm64 a 4×f64 struct comes
/// back in registers through plain `objc_msgSend`; on x86_64 it needs
/// the `_stret` variant.
unsafe fn rect_msg(obj: Id, sel: Sel) -> CgRect {
    #[cfg(target_arch = "aarch64")]
    {
        let f: extern "C" fn(Id, Sel) -> CgRect = std::mem::transmute(objc_msgSend as *const ());
        f(obj, sel)
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        let mut r = CgRect::default();
        let f: extern "C" fn(*mut CgRect, Id, Sel) =
            std::mem::transmute(objc_msgSend_stret as *const ());
        f(&mut r, obj, sel);
        r
    }
}

const NOTIFICATION_BUNDLE_ID: &str = "dev.egecan.clipt9n";
const ACCESSIBILITY_SETTINGS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

fn notification_bundle_identifier() -> &'static str {
    NOTIFICATION_BUNDLE_ID
}

// NSApplicationActivationPolicy values from AppKit/NSApplication.h.
const NS_APPLICATION_ACTIVATION_POLICY_REGULAR: c_long = 0;
const NS_APPLICATION_ACTIVATION_POLICY_ACCESSORY: c_long = 1;

type Id = *mut c_void;
type Sel = *mut c_void;
type Class = *mut c_void;

/// Resolve `[NSApplication sharedApplication]`. Safe to call from any
/// thread (lazily creates the singleton if missing), but anything
/// downstream of the returned id must be on the main thread.
unsafe fn shared_application() -> Id {
    let cls: Class = objc_getClass(c"NSApplication".as_ptr());
    let shared_sel: Sel = sel_registerName(c"sharedApplication".as_ptr());
    let shared: extern "C" fn(Class, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    shared(cls, shared_sel)
}

/// Call `[[NSApplication sharedApplication] setActivationPolicy: policy]`.
///
/// Safety: must be called on the main thread.
unsafe fn set_activation_policy(policy: c_long) {
    let app: Id = shared_application();
    let policy_sel: Sel = sel_registerName(c"setActivationPolicy:".as_ptr());
    let set_policy: extern "C" fn(Id, Sel, c_long) -> bool =
        std::mem::transmute(objc_msgSend as *const ());
    let _ = set_policy(app, policy_sel, policy);
}

/// Call `[[NSApplication sharedApplication] activateIgnoringOtherApps:YES]`.
/// Required for accessory-policy apps to come to the foreground.
///
/// Safety: must be called on the main thread.
unsafe fn activate_ignoring_other_apps() {
    let app: Id = shared_application();
    let activate_sel: Sel = sel_registerName(c"activateIgnoringOtherApps:".as_ptr());
    let activate: extern "C" fn(Id, Sel, bool) = std::mem::transmute(objc_msgSend as *const ());
    activate(app, activate_sel, true);
}

/// Returns true if the current process has Accessibility permission.
fn is_process_trusted() -> bool {
    // Safety: `AXIsProcessTrusted` is a documented Apple C API in
    // ApplicationServices.framework. It takes no arguments, returns a Boolean,
    // and is safe to call from any thread.
    unsafe { AXIsProcessTrusted() }
}

fn is_process_trusted_with_prompt() -> bool {
    if is_process_trusted() {
        return true;
    }

    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let options = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            std::ptr::null(),
            std::ptr::null(),
        );
        if options.is_null() {
            return false;
        }
        let trusted = AXIsProcessTrustedWithOptions(options);
        CFRelease(options);
        trusted
    }
}

// Virtual key codes from HIToolbox/Events.h.
const KEY_C: u16 = 0x08;
const KEY_V: u16 = 0x09;

/// Press and release `key` with Cmd.
fn post_cmd(key: u16) -> Result<(), TranslateError> {
    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 1 << 20;

    unsafe {
        let down = CGEventCreateKeyboardEvent(std::ptr::null(), key, true);
        let up = CGEventCreateKeyboardEvent(std::ptr::null(), key, false);
        if down.is_null() || up.is_null() {
            if !down.is_null() {
                CFRelease(down.cast_const());
            }
            if !up.is_null() {
                CFRelease(up.cast_const());
            }
            return Err(TranslateError::Internal(
                "creating a keyboard event failed".into(),
            ));
        }
        CGEventSetFlags(down, K_CG_EVENT_FLAG_MASK_COMMAND);
        CGEventSetFlags(up, K_CG_EVENT_FLAG_MASK_COMMAND);
        CGEventPost(K_CG_HID_EVENT_TAP, down);
        CGEventPost(K_CG_HID_EVENT_TAP, up);
        CFRelease(down.cast_const());
        CFRelease(up.cast_const());
    }

    Ok(())
}

/// Whether the app of this process is a terminal.
fn is_terminal(process_id: i32) -> bool {
    is_app(process_id, is_mac_terminal)
}

/// Whether `is` says so of the app's bundle id and name.
fn is_app(process_id: i32, is: impl Fn(Option<&str>, Option<&str>) -> bool) -> bool {
    use objc::{class, non_null, send, send1, text_of, Pool};
    let _pool = Pool::new();
    // SAFETY: a class method that takes a pid_t and returns an
    // NSRunningApplication, or nil if there is no such app.
    let app: Option<Id> = class(c"NSRunningApplication").and_then(|class| unsafe {
        let message = c"runningApplicationWithProcessIdentifier:";
        non_null(send1(class, message, process_id))
    });
    app.is_some_and(|app| {
        // SAFETY: both return an NSString or nil.
        let (bundle_id, name) =
            unsafe { (send(app, c"bundleIdentifier"), send(app, c"localizedName")) };
        is(text_of(bundle_id).as_deref(), text_of(name).as_deref())
    })
}

/// Return the PID of the frontmost (focused) application via
/// `[[NSWorkspace sharedWorkspace] frontmostApplication]`.
unsafe fn frontmost_application_pid() -> Option<i32> {
    let cls: Class = objc_getClass(c"NSWorkspace".as_ptr());
    if cls.is_null() {
        return None;
    }
    let shared_sel: Sel = sel_registerName(c"sharedWorkspace".as_ptr());
    let shared: extern "C" fn(Class, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    let workspace = shared(cls, shared_sel);
    if workspace.is_null() {
        return None;
    }
    let frontmost_sel: Sel = sel_registerName(c"frontmostApplication".as_ptr());
    let frontmost: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    let app = frontmost(workspace, frontmost_sel);
    if app.is_null() {
        return None;
    }
    let pid_sel: Sel = sel_registerName(c"processIdentifier".as_ptr());
    let pid_fn: extern "C" fn(Id, Sel) -> c_long = std::mem::transmute(objc_msgSend as *const ());
    let pid = pid_fn(app, pid_sel) as i32;
    if pid <= 0 {
        return None;
    }
    Some(pid)
}

/// Activate the application with the given PID using
/// `[NSRunningApplication runningApplicationWithProcessIdentifier:]
///  activateWithOptions: NSApplicationActivateIgnoringOtherApps]`.
///
/// Safety: must be called on the main thread.
unsafe fn activate_running_application(pid: i32) {
    let cls: Class = objc_getClass(c"NSRunningApplication".as_ptr());
    if cls.is_null() {
        return;
    }
    let running_sel: Sel = sel_registerName(c"runningApplicationWithProcessIdentifier:".as_ptr());
    let running: extern "C" fn(Class, Sel, c_long) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    let app = running(cls, running_sel, pid as c_long);
    if app.is_null() {
        return;
    }
    // NSApplicationActivateIgnoringOtherApps = 1
    let activate_sel: Sel = sel_registerName(c"activateWithOptions:".as_ptr());
    let activate: extern "C" fn(Id, Sel, c_long) = std::mem::transmute(objc_msgSend as *const ());
    activate(app, activate_sel, 1);
}

fn accessibility_probe_result(is_trusted: bool) -> Result<(), TranslateError> {
    if is_trusted {
        Ok(())
    } else {
        Err(TranslateError::AccessibilityPermissionDenied)
    }
}

/// Parse `defaults read -g NSReduceMotionEnabled` output. Treats "1" as
/// true; anything else (including missing-key, "0", garbage) as false.
fn parse_reduce_motion_output(s: &str) -> bool {
    s.trim() == "1"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_process_trusted_does_not_panic() {
        let _ = is_process_trusted();
    }

    #[test]
    fn parse_defaults_output_handles_known_values() {
        assert!(parse_reduce_motion_output("1\n"));
        assert!(parse_reduce_motion_output(" 1 "));
        assert!(!parse_reduce_motion_output("0\n"));
        assert!(!parse_reduce_motion_output("garbage"));
        assert!(!parse_reduce_motion_output(""));
    }

    #[test]
    fn accessibility_probe_is_side_effect_free() {
        assert!(accessibility_probe_result(true).is_ok());
        assert!(matches!(
            accessibility_probe_result(false),
            Err(TranslateError::AccessibilityPermissionDenied)
        ));
    }

    #[test]
    fn accessibility_settings_url_is_stable() {
        assert_eq!(
            ACCESSIBILITY_SETTINGS_URL,
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        );
    }

    #[test]
    fn notifications_use_app_bundle_identifier() {
        assert_eq!(notification_bundle_identifier(), "dev.egecan.clipt9n");
    }

    // Shells out to `defaults` on macOS; <50ms on real hardware but may slow
    // or fail in sandboxed CI environments. Mark `#[ignore]` if that happens.
    #[test]
    fn work_area_flips_cocoa_coordinates_and_picks_the_screen_under_the_point() {
        let primary = ScreenFrames {
            frame: CgRect {
                x: 0.0,
                y: 0.0,
                w: 1440.0,
                h: 900.0,
            },
            visible: CgRect {
                x: 0.0,
                y: 70.0,
                w: 1440.0,
                h: 805.0,
            },
        };
        // A second display above-right of the primary.
        let second = ScreenFrames {
            frame: CgRect {
                x: 1440.0,
                y: 900.0,
                w: 1920.0,
                h: 1080.0,
            },
            visible: CgRect {
                x: 1440.0,
                y: 900.0,
                w: 1920.0,
                h: 1055.0,
            },
        };
        let screens = [primary, second];
        let wa = work_area_containing(&screens, egui::pos2(100.0, 100.0)).unwrap();
        // Menu bar (25pt) on top, Dock (70pt) at the bottom.
        assert_eq!(
            wa,
            egui::Rect::from_min_size(egui::pos2(0.0, 25.0), egui::vec2(1440.0, 805.0))
        );
        let wa = work_area_containing(&screens, egui::pos2(2000.0, -500.0)).unwrap();
        assert_eq!(wa.min, egui::pos2(1440.0, -1055.0));
        // Off every screen → primary.
        let wa = work_area_containing(&screens, egui::pos2(-5000.0, 0.0)).unwrap();
        assert_eq!(wa.min.y, 25.0);
        assert!(work_area_containing(&[], egui::pos2(0.0, 0.0)).is_none());
    }

    #[test]
    fn macos_reduced_motion_does_not_panic() {
        let _ = MacOsPlatform.reduced_motion();
    }

    #[test]
    fn focused_destination_capture_is_safe_when_available_or_unsupported() {
        if let Some(identity) = MacOsPlatform.active_destination_identity() {
            assert_eq!(identity, identity.clone());
        }
    }

    #[test]
    fn only_a_single_plain_text_item_or_an_empty_pasteboard_is_plain() {
        let v = |types: &[&str]| types.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        assert!(pasteboard::is_plain(&[]));
        assert!(pasteboard::is_plain(&[v(&[
            "public.utf8-plain-text",
            "NSStringPboardType"
        ])]));
        assert!(!pasteboard::is_plain(&[v(&[
            "public.utf8-plain-text",
            "public.rtf"
        ])]));
        assert!(!pasteboard::is_plain(&[v(&["public.png"])]));
        assert!(!pasteboard::is_plain(&[
            v(&["public.utf8-plain-text"]),
            v(&["public.utf8-plain-text"])
        ]));
        assert!(!pasteboard::is_plain(&[v(&[
            "public.utf8-plain-text",
            "org.nspasteboard.ConcealedType"
        ])]));
        assert!(!pasteboard::is_plain(&[v(&[])]));
    }

    #[test]
    fn clipboard_inspection_does_not_panic() {
        let _ = MacOsPlatform.clipboard_is_plain();
    }
}
