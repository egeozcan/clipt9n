#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use super::selection::{is_editor_with_terminal, is_remote_desktop, is_terminal};
use super::{Gestures, NoWrite, Platform};

mod edit_text;

#[cfg(target_os = "windows")]
mod clipboard;
#[cfg(all(target_os = "windows", test))]
mod control_tests;
#[cfg(target_os = "windows")]
mod edit;
#[cfg(target_os = "windows")]
mod focus;
#[cfg(target_os = "windows")]
mod uia;

#[cfg(target_os = "windows")]
#[link(name = "Kernel32")]
extern "system" {
    fn MoveFileExW(existing_file_name: *const u16, new_file_name: *const u16, flags: u32) -> i32;
}

#[cfg(target_os = "windows")]
const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
#[cfg(target_os = "windows")]
const MOVEFILE_WRITE_THROUGH: u32 = 0x8;

const VK_SHIFT_VALUE: u16 = 0x10;
const VK_CONTROL_VALUE: u16 = 0x11;
const VK_ALT_VALUE: u16 = 0x12;
const VK_C_VALUE: u16 = 0x43;
const VK_V_VALUE: u16 = 0x56;
const VK_LEFT_WINDOWS_VALUE: u16 = 0x5b;
const VK_RIGHT_WINDOWS_VALUE: u16 = 0x5c;
const MODIFIER_KEYS: [u16; 5] = [
    VK_CONTROL_VALUE,
    VK_ALT_VALUE,
    VK_SHIFT_VALUE,
    VK_LEFT_WINDOWS_VALUE,
    VK_RIGHT_WINDOWS_VALUE,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeyboardInputSpec {
    virtual_key: u16,
    key_up: bool,
}

impl KeyboardInputSpec {
    const fn key_down(virtual_key: u16) -> Self {
        Self {
            virtual_key,
            key_up: false,
        }
    }

    const fn key_up(virtual_key: u16) -> Self {
        Self {
            virtual_key,
            key_up: true,
        }
    }
}

fn keyboard_chord_inputs(key: u16) -> [KeyboardInputSpec; 4] {
    [
        KeyboardInputSpec::key_down(VK_CONTROL_VALUE),
        KeyboardInputSpec::key_down(key),
        KeyboardInputSpec::key_up(key),
        KeyboardInputSpec::key_up(VK_CONTROL_VALUE),
    ]
}

fn copy_chord_inputs() -> [KeyboardInputSpec; 4] {
    keyboard_chord_inputs(VK_C_VALUE)
}

fn paste_chord_inputs() -> [KeyboardInputSpec; 4] {
    keyboard_chord_inputs(VK_V_VALUE)
}

fn cleanup_for_inserted_prefix(
    inputs: &[KeyboardInputSpec],
    inserted: usize,
) -> Vec<KeyboardInputSpec> {
    let mut logically_down = Vec::new();
    for input in inputs.iter().take(inserted.min(inputs.len())) {
        if input.key_up {
            if let Some(position) = logically_down
                .iter()
                .rposition(|key| *key == input.virtual_key)
            {
                logically_down.remove(position);
            }
        } else if !logically_down.contains(&input.virtual_key) {
            logically_down.push(input.virtual_key);
        }
    }
    logically_down
        .into_iter()
        .rev()
        .map(KeyboardInputSpec::key_up)
        .collect()
}

fn send_keyboard_inputs_with(
    inputs: &[KeyboardInputSpec],
    mut insert: impl FnMut(&[KeyboardInputSpec]) -> usize,
) -> Result<(), crate::error::TranslateError> {
    let inserted = insert(inputs);
    if inserted == inputs.len() {
        return Ok(());
    }
    let cleanup = cleanup_for_inserted_prefix(inputs, inserted);
    let cleanup_inserted = if cleanup.is_empty() {
        0
    } else {
        insert(&cleanup)
    };
    Err(crate::error::TranslateError::Internal(format!(
        "SendInput inserted {inserted} of {} keyboard events; cleanup inserted \
         {cleanup_inserted} of {} key-release events. Release any stuck keys and try again",
        inputs.len(),
        cleanup.len()
    )))
}

#[cfg(target_os = "windows")]
fn native_modifiers_are_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    MODIFIER_KEYS.iter().any(|key| {
        // SAFETY: GetAsyncKeyState accepts any virtual-key code. The high bit
        // is set while the key is physically down.
        unsafe { GetAsyncKeyState(i32::from(*key)) < 0 }
    })
}

#[cfg(target_os = "windows")]
fn insert_native_keyboard_inputs(inputs: &[KeyboardInputSpec]) -> usize {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    };

    let native_inputs: Vec<INPUT> = inputs
        .iter()
        .map(|input| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: input.virtual_key,
                    wScan: 0,
                    dwFlags: if input.key_up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        })
        .collect();
    // SAFETY: `native_inputs` is a contiguous initialized INPUT array and
    // remains alive for the duration of the call.
    unsafe {
        SendInput(
            native_inputs.len() as u32,
            native_inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        ) as usize
    }
}

fn send_keyboard_inputs(inputs: &[KeyboardInputSpec]) -> Result<(), crate::error::TranslateError> {
    #[cfg(target_os = "windows")]
    {
        send_keyboard_inputs_with(inputs, insert_native_keyboard_inputs)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = inputs;
        unreachable!("Windows keyboard input is only active on Windows")
    }
}

/// Window classes of terminals. Some set theirs on the outer window only,
/// some on the control that takes the keys.
const TERMINAL_CLASSES: &[&str] = &[
    "CASCADIA_HOSTING_WINDOW_CLASS",
    "ConsoleWindowClass",
    "mintty",
    "PuTTY",
    "KiTTY",
    "VirtualConsoleClass",
    "Alacritty",
    "org.wezfurlong.wezterm",
];

/// The control of Windows' own Remote Desktop, which other programs (those
/// that manage many connections) show in their windows.
const REMOTE_DESKTOP_CLASS: &str = "IHWindowClass";

/// Keystrokes that are harmless in an app, by the classes of its window and
/// of the focused control, and the names of their programs. One fact alone
/// is not enough: Windows Terminal says it only on its outer window,
/// terminals made with Electron look like any other app but for the name,
/// and a control may belong to another program than the window around it.
fn app_kind(classes: [&str; 2], programs: [Option<&str>; 2]) -> Gestures {
    let is_terminal_class = |class: &str| {
        TERMINAL_CLASSES
            .iter()
            .any(|t| t.eq_ignore_ascii_case(class))
    };
    let shows_remote_desktop = classes
        .into_iter()
        .any(|class| class.eq_ignore_ascii_case(REMOTE_DESKTOP_CLASS));
    let any = |is: fn(&str) -> bool| programs.into_iter().flatten().any(is);
    if classes.into_iter().any(is_terminal_class) || any(is_terminal) {
        // Ctrl+C interrupts whatever runs there.
        Gestures::Neither
    } else if programs.contains(&None) || shows_remote_desktop || any(is_remote_desktop) {
        Gestures::CopyOnly(NoWrite::Unsafe)
    } else if any(is_editor_with_terminal) {
        Gestures::CopyOnly(NoWrite::BuiltInTerminal)
    } else {
        Gestures::CopyAndPaste
    }
}

#[cfg(target_os = "windows")]
fn gestures_at(focus: focus::Focus) -> Gestures {
    let programs = focus
        .processes()
        .map(|process| process.and_then(focus::program_name));
    app_kind(
        [&focus.window_class(), &focus.control_class()],
        programs.each_ref().map(Option::as_deref),
    )
}

/// Edge's web view, the process of an app's own that copies for it. If the
/// app draws the view itself, as those made with WinUI do, no window of
/// that process has the focus.
fn is_web_view(program: &str) -> bool {
    program.eq_ignore_ascii_case("msedgewebview2")
}

/// How the selection of a control is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlKind {
    /// By window messages.
    Edit(edit_text::LineBreaks),
    /// Not at all. Being asked can switch a browser engine into a mode for
    /// screen readers, which changes how VS Code's editor works.
    Browser,
    /// Through UI Automation.
    Other,
}

fn control_kind(class: &str) -> ControlKind {
    let class = class.to_ascii_lowercase();
    // Windows Forms puts its own name around that of the control:
    // "WindowsForms10.EDIT.app.0.141b42a_r8_ad1".
    let own = match class.strip_prefix("windowsforms10.") {
        Some(rest) => rest.split('.').next().unwrap_or_default(),
        None => &class,
    };
    if own == "edit" {
        ControlKind::Edit(edit_text::LineBreaks::TwoUnits)
    } else if own.contains("richedit") || own == "richtextwndclass" {
        ControlKind::Edit(edit_text::LineBreaks::OneUnit)
    } else if own.starts_with("chrome_") || own == "mozillawindowclass" {
        ControlKind::Browser
    } else {
        ControlKind::Other
    }
}

/// The name of a program without folder and `.exe`.
fn program_name_in(path: &str) -> Option<&str> {
    let file = path.rsplit(['\\', '/']).next()?;
    let name = match file.char_indices().rev().nth(3) {
        Some((at, _)) if file[at..].eq_ignore_ascii_case(".exe") => &file[..at],
        _ => file,
    };
    (!name.is_empty()).then_some(name)
}

/// Where a selection was captured: the focused control, as exactly as
/// Windows can tell.
#[cfg(target_os = "windows")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Destination {
    focus: focus::Focus,
    process: u32,
    control: Control,
}

/// Which control inside the focused window.
#[cfg(target_os = "windows")]
#[derive(Clone, Debug, PartialEq, Eq)]
enum Control {
    /// The window handle names it already. Also for browser engines, where
    /// the whole page is one window to us.
    Window,
    /// UI Automation's id of it.
    Id(Vec<i32>),
    /// The app doesn't say.
    Unknown,
}

#[cfg(target_os = "windows")]
impl Destination {
    fn now() -> Option<Self> {
        let focus = focus::Focus::now()?;
        let process = focus.process()?;
        let control = match control_kind(&focus.control_class()) {
            ControlKind::Edit(_) | ControlKind::Browser => Control::Window,
            // Asking may take a second. If the focus has moved by then, the
            // id may be that of a control in another window.
            ControlKind::Other => uia::focused_element_id()
                .filter(|_| focus::Focus::now() == Some(focus))
                .map_or(Control::Unknown, Control::Id),
        };
        Some(Self {
            focus,
            process,
            control,
        })
    }

    pub(super) fn is_exact(&self) -> bool {
        self.control != Control::Unknown
    }

    /// Whether the focus is still here, as far as that can be told.
    fn has_the_focus(&self) -> bool {
        // Asked last: finding out the control's name may take a while.
        let same_control = !self.is_exact() || Self::now().as_ref() == Some(self);
        same_control && focus::Focus::now() == Some(self.focus)
    }

    pub(super) fn app_key(&self) -> u64 {
        self.process.into()
    }
}

#[cfg(target_os = "windows")]
fn read_focused_selection(patience: std::time::Duration) -> super::SelectionRead {
    let Some(focus) = focus::Focus::now() else {
        return super::SelectionRead::Unavailable;
    };
    let read = match control_kind(&focus.control_class()) {
        ControlKind::Edit(breaks) => edit::EditControl::new(focus.control, breaks).read(),
        ControlKind::Browser => super::SelectionRead::Unavailable,
        ControlKind::Other => uia::read_selection(uia::At::Focus, patience),
    };
    // What was read belongs to a control that has the focus.
    if focus::Focus::now() == Some(focus) {
        read
    } else {
        super::SelectionRead::Unavailable
    }
}

fn wide_null_terminated(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(target_os = "windows")]
fn wide_path_null_terminated(path: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[derive(Default)]
pub struct WindowsPlatform;

impl Platform for WindowsPlatform {
    fn replace_file(
        &self,
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> Result<(), std::io::Error> {
        #[cfg(target_os = "windows")]
        {
            let source = wide_path_null_terminated(source);
            let destination = wide_path_null_terminated(destination);
            // SAFETY: both buffers are owned, NUL-terminated UTF-16 paths and
            // remain alive for the duration of the call.
            let replaced = unsafe {
                MoveFileExW(
                    source.as_ptr(),
                    destination.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            };
            if replaced == 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (source, destination);
            unreachable!("WindowsPlatform::replace_file is only active on Windows")
        }
    }

    fn open_path(&self, path: &std::path::Path) -> Result<(), crate::error::TranslateError> {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::Shell::ShellExecuteW;
            use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

            let operation = wide_null_terminated("open");
            let target = wide_path_null_terminated(path);
            // SAFETY: all pointers reference null-terminated buffers that
            // remain alive for the call; optional parameters are null.
            let result = unsafe {
                ShellExecuteW(
                    std::ptr::null_mut(),
                    operation.as_ptr(),
                    target.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                )
            };
            if result as isize > 32 {
                Ok(())
            } else {
                Err(crate::error::TranslateError::Internal(format!(
                    "ShellExecuteW failed with code {}",
                    result as isize
                )))
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = path;
            unreachable!("WindowsPlatform::open_path is only active on Windows")
        }
    }

    fn event_waited(&self) -> std::time::Duration {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::System::SystemInformation::GetTickCount;
            use windows_sys::Win32::UI::WindowsAndMessaging::GetMessageTime;
            // SAFETY: no arguments. The time is that of the message this
            // thread took last, which is the one it is handling.
            let (now, posted) = unsafe { (GetTickCount(), GetMessageTime()) };
            // Both start over after 49 days. A message a moment "newer" than
            // now, or an absurd age, is no age.
            let age = now.wrapping_sub(posted as u32);
            std::time::Duration::from_millis(if age < 60_000 { age.into() } else { 0 })
        }
        #[cfg(not(target_os = "windows"))]
        {
            std::time::Duration::ZERO
        }
    }

    fn keys_released(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            !native_modifiers_are_down()
        }
        #[cfg(not(target_os = "windows"))]
        {
            true
        }
    }

    #[cfg(target_os = "windows")]
    fn active_destination_identity(&self) -> Option<super::DestinationIdentity> {
        Destination::now().map(super::DestinationIdentity::from_windows)
    }

    #[cfg(target_os = "windows")]
    fn ensure_selection_access(&self) -> Result<(), crate::error::TranslateError> {
        if focus::is_open_to_us() {
            return Ok(());
        }
        Err(crate::error::TranslateError::SelectionUnsupported(
            "this app runs as administrator, so Windows doesn't let clipt9n read its selection",
        ))
    }

    #[cfg(target_os = "windows")]
    fn read_selection(&self) -> super::SelectionRead {
        read_focused_selection(uia::READ)
    }

    #[cfg(target_os = "windows")]
    fn read_selection_patiently(&self) -> super::SelectionRead {
        read_focused_selection(uia::PATIENT)
    }

    #[cfg(target_os = "windows")]
    fn write_selection(
        &self,
        at: &super::DestinationIdentity,
        expected: &str,
        replacement: &str,
    ) -> super::NativeWrite {
        let Some(at) = at.windows() else {
            return super::NativeWrite::NotWritten;
        };
        match control_kind(&at.focus.control_class()) {
            ControlKind::Edit(breaks) => {
                edit::EditControl::new(at.focus.control, breaks).replace(expected, replacement)
            }
            ControlKind::Browser | ControlKind::Other => super::NativeWrite::NotWritten,
        }
    }

    #[cfg(target_os = "windows")]
    fn takes_one_line(&self, at: &super::DestinationIdentity) -> bool {
        at.windows()
            .is_some_and(|at| match control_kind(&at.focus.control_class()) {
                ControlKind::Edit(breaks) => {
                    edit::EditControl::new(at.focus.control, breaks).takes_one_line()
                }
                ControlKind::Browser | ControlKind::Other => false,
            })
    }

    #[cfg(target_os = "windows")]
    fn gestures(&self) -> Gestures {
        // Without a focus, whichever window gets the keys can't be checked.
        focus::Focus::now().map_or(Gestures::Neither, gestures_at)
    }

    /// As the default, but the focus is looked at once more right before the
    /// keystroke: naming the control may take a while. If the app didn't
    /// name it at first, only the windows are compared.
    #[cfg(target_os = "windows")]
    fn send_chord(
        &self,
        chord: super::Chord,
        expected: Option<&super::DestinationIdentity>,
    ) -> Result<super::ChordResult, crate::error::TranslateError> {
        use super::{Chord, ChordResult};
        let expected = expected.map(super::DestinationIdentity::windows);
        if expected.is_some_and(|at| !at.is_some_and(Destination::has_the_focus)) {
            return Ok(ChordResult::FocusChanged);
        }
        if !self.keys_released() {
            return Ok(ChordResult::KeysHeld);
        }
        if let Some(expected) = expected {
            if focus::Focus::now() != expected.map(|destination| destination.focus) {
                return Ok(ChordResult::FocusChanged);
            }
        } else if self.gestures() == Gestures::Neither {
            // The control has no name to compare, but a terminal that has
            // taken the focus since is noticed.
            return Ok(ChordResult::FocusChanged);
        }
        match chord {
            Chord::Copy => self.copy_selection_to_clipboard()?,
            Chord::Paste => self.paste_from_clipboard()?,
        }
        Ok(ChordResult::Sent)
    }

    #[cfg(target_os = "windows")]
    fn clipboard_comes_free(&self) -> bool {
        clipboard::Open::soon().is_some()
    }

    /// The service of the clipboard history opens it 200 to 220 ms after a
    /// change, for about half a millisecond, even if the history isn't
    /// turned on. The room is for the time that the app needs to copy and to
    /// paste.
    #[cfg(target_os = "windows")]
    fn clipboard_is_looked_at(&self) -> Option<std::ops::Range<std::time::Duration>> {
        use std::time::Duration;
        Some(Duration::from_millis(150)..Duration::from_millis(280))
    }

    #[cfg(target_os = "windows")]
    fn snapshot_rich_clipboard(&self) -> Option<(super::RichClipboard, Option<i64>)> {
        clipboard::snapshot().map(|(saved, revision)| (saved, Some(revision)))
    }

    #[cfg(target_os = "windows")]
    fn restore_rich_clipboard(
        &self,
        saved: &super::RichClipboard,
    ) -> Result<(), crate::error::TranslateError> {
        if clipboard::restore(saved) {
            Ok(())
        } else {
            Err(crate::error::TranslateError::Internal(
                "the clipboard didn't take its contents back".into(),
            ))
        }
    }

    fn copy_selection_to_clipboard(&self) -> Result<(), crate::error::TranslateError> {
        send_keyboard_inputs(&copy_chord_inputs())
    }

    fn paste_from_clipboard(&self) -> Result<(), crate::error::TranslateError> {
        send_keyboard_inputs(&paste_chord_inputs())
    }

    /// `GetClipboardSequenceNumber` — bumped by every clipboard change in
    /// this window station. It returns 0 when the process has no
    /// `WINSTA_ACCESSCLIPBOARD` access, which says nothing about the
    /// clipboard, so 0 maps to `None` (callers then compare text).
    fn clipboard_revision(&self) -> Option<i64> {
        #[cfg(target_os = "windows")]
        {
            // SAFETY: no arguments, no preconditions; reads a counter.
            let sequence =
                unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() };
            (sequence != 0).then_some(i64::from(sequence))
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// `EnumClipboardFormats` under `OpenClipboard`. Fails closed: a
    /// clipboard we can't open, or an enumeration that disagrees with
    /// `CountClipboardFormats`, counts as not plain.
    fn clipboard_is_plain(&self) -> Option<bool> {
        #[cfg(target_os = "windows")]
        {
            Some(clipboard_formats().is_some_and(|formats| formats_are_plain(&formats)))
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    // `clipboard_revision_counts_writes` stays `false`: an app may bump
    // the sequence number once per `SetClipboardData`, so "moved by more
    // than the synthetic copy" can't be told apart from a multi-format
    // copy. The format check above still applies, and the copy is
    // attributed by clipboard owner instead (below).

    fn clipboard_owner_attribution(&self) -> bool {
        cfg!(target_os = "windows")
    }

    #[cfg(target_os = "windows")]
    fn copy_target_processes(&self) -> Vec<u32> {
        let Some(focus) = focus::Focus::now() else {
            return Vec::new();
        };
        focus.processes().into_iter().flatten().collect()
    }

    #[cfg(target_os = "windows")]
    fn copies_for(&self, process: u32, targets: &[u32]) -> bool {
        targets.contains(&process)
            || (focus::program_name(process).is_some_and(|program| is_web_view(&program))
                && focus::parent(process).is_some_and(|parent| targets.contains(&parent)))
    }

    fn clipboard_owner_process(&self) -> Option<u32> {
        #[cfg(target_os = "windows")]
        {
            // SAFETY: no arguments; NULL when the clipboard has no owner
            // window (e.g. written with `OpenClipboard(NULL)`).
            let hwnd = unsafe { windows_sys::Win32::System::DataExchange::GetClipboardOwner() };
            window_process(hwnd)
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    fn read_attributed_clipboard_text(
        &self,
        with_html: bool,
    ) -> Option<super::AttributedClipboardText> {
        #[cfg(target_os = "windows")]
        {
            attributed_clipboard_text(with_html)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = with_html;
            None
        }
    }

    fn read_clipboard_baseline(&self) -> Option<super::ClipboardBaseline> {
        #[cfg(target_os = "windows")]
        {
            let (formats, read) = locked_clipboard_read(true, false)?;
            Some(super::ClipboardBaseline {
                plain: formats.is_some_and(|formats| formats_are_plain(&formats)),
                text: read.text,
                owner: read.owner,
                revision: read.revision,
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    fn work_area_at(&self, point: egui::Pos2, window_scale: f32) -> Option<egui::Rect> {
        #[cfg(target_os = "windows")]
        {
            work_area_containing(&monitors()?, point, window_scale)
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (point, window_scale);
            None
        }
    }
}

/// Owning process of `hwnd`; `None` for NULL or a window that's gone.
#[cfg(target_os = "windows")]
fn window_process(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    if hwnd.is_null() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: `hwnd` is non-null (a stale handle makes the call return 0)
    // and `pid` is a valid out-pointer for the call's duration.
    let thread = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    (thread != 0 && pid != 0).then_some(pid)
}

#[cfg(target_os = "windows")]
use super::monitors::{work_area_containing, MonitorRects};

/// Every display's rectangles in physical pixels (`EnumDisplayMonitors` +
/// `GetMonitorInfoW`); fitting converts them with the window's own scale
/// (`monitors::work_area_containing`).
#[cfg(target_os = "windows")]
fn monitors() -> Option<Vec<MonitorRects>> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    };

    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _hdc: HDC,
        _clip: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: `data` is the `&mut Vec<MonitorRects>` passed below,
        // alive for the whole synchronous enumeration.
        let out = unsafe { &mut *(data as *mut Vec<MonitorRects>) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `monitor` comes from the enumeration; `info` is a
        // correctly sized, writable MONITORINFO.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return 1; // skip this one, keep enumerating
        }
        let rect = |r: RECT| [r.left, r.top, r.right, r.bottom];
        out.push(MonitorRects {
            monitor: rect(info.rcMonitor),
            work: rect(info.rcWork),
        });
        1
    }

    let mut out: Vec<MonitorRects> = Vec::new();
    // SAFETY: NULL HDC and clip rect enumerate every display; the callback
    // only touches `out` through the LPARAM, which outlives the call.
    let ok = unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect),
            &mut out as *mut Vec<MonitorRects> as LPARAM,
        )
    };
    (ok != 0 && !out.is_empty()).then_some(out)
}

/// Plain = no formats at all, or only text formats. Everything else (RTF,
/// HTML, files, bitmaps, registered formats) means that the clipboard holds
/// more than plain text.
fn formats_are_plain(formats: &[u32]) -> bool {
    formats
        .iter()
        .all(|f| super::formats::WINDOWS_TEXT.contains(f))
}

/// `CF_UNICODETEXT` text, the owner's process and the sequence number in
/// one `OpenClipboard` session. While it is open no other process can
/// write; the owner is read before and after the text and must be the
/// same window. The revision is taken *after* the text is materialized:
/// `GetClipboardData` on a delayed-rendered format makes the owner render
/// it (`WM_RENDERFORMAT` → `SetClipboardData`), which legitimately bumps
/// the sequence number — that is the expected app's copy, not a foreign
/// write. After closing, the sequence number must still be that revision
/// (nothing written since the read), and the caller re-checks it again
/// right before restoring. Fails closed (`None`) on any error, including
/// text that is announced but can't be read.
#[cfg(target_os = "windows")]
fn attributed_clipboard_text(with_html: bool) -> Option<super::AttributedClipboardText> {
    locked_clipboard_read(false, with_html).map(|(_, read)| read)
}

/// [`attributed_clipboard_text`]'s locked read, optionally enumerating the
/// formats in the same session (the pre-copy baseline: formats, text,
/// owner and post-materialization revision as one snapshot). The outer
/// formats `None` means they weren't requested or the enumeration
/// disagreed with `CountClipboardFormats` (treated as not plain).
/// `with_html` reads the HTML in the same session too.
#[cfg(target_os = "windows")]
fn locked_clipboard_read(
    with_formats: bool,
    with_html: bool,
) -> Option<(Option<Vec<u32>>, super::AttributedClipboardText)> {
    use windows_sys::Win32::System::DataExchange::{
        GetClipboardData, GetClipboardOwner, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;

    /// Reads `CF_UNICODETEXT` while the clipboard is open.
    ///
    /// Safety: the caller holds the clipboard open.
    unsafe fn read_unicode_text() -> Option<String> {
        // SAFETY (whole fn): the clipboard is open (caller contract); the
        // handle it returns stays valid until `CloseClipboard`, and is
        // locked for the duration of the copy below.
        unsafe {
            let handle = GetClipboardData(CF_UNICODETEXT);
            if handle.is_null() {
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let units = GlobalSize(handle) / std::mem::size_of::<u16>();
            let slice = std::slice::from_raw_parts(ptr, units);
            let len = slice.iter().position(|&u| u == 0).unwrap_or(units);
            let text = String::from_utf16_lossy(&slice[..len]);
            GlobalUnlock(handle);
            Some(text)
        }
    }

    /// A registered format, while the clipboard is open. The inner `None`:
    /// it is there, but can't be read.
    fn read_format(open: &clipboard::Open, name: &str) -> Option<Option<Vec<u8>>> {
        // SAFETY: a plain getter.
        let format = clipboard::registered(name)
            .filter(|f| unsafe { IsClipboardFormatAvailable(*f) } != 0)?;
        // SAFETY: the formats asked for here are blocks of bytes.
        Some(unsafe { open.bytes(format, super::formats::MAX_BYTES) })
    }

    fn read_html(open: &clipboard::Open) -> super::CopiedHtml {
        use super::formats::{cf_html_fragment, rtf_has_objects};
        if let Some(html) = read_format(open, "HTML Format") {
            return match html.and_then(|html| cf_html_fragment(&html)) {
                Some(html) => super::CopiedHtml::Html(html),
                None => super::CopiedHtml::Unreadable,
            };
        }
        // Apps without HTML say it in RTF, if they say it at all.
        match read_format(open, "Rich Text Format") {
            Some(rtf) if rtf_has_objects(rtf.as_deref()) => super::CopiedHtml::Unreadable,
            _ => super::CopiedHtml::None,
        }
    }

    // SAFETY: plain Win32 clipboard calls; the clipboard is open until
    // `open` is dropped.
    unsafe {
        let open = clipboard::Open::soon()?;
        let owner_window = GetClipboardOwner();
        // Formats first: materializing a delayed format below renders an
        // announced format, it doesn't add one.
        let formats = with_formats.then(|| open.formats());
        // Outer `None`: text announced but unreadable (fail closed).
        let text = if IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 {
            read_unicode_text().map(Some)
        } else {
            Some(None)
        };
        let html = if with_html {
            read_html(&open)
        } else {
            super::CopiedHtml::None
        };
        // Under the same lock, after materializing: rendering a delayed
        // format keeps the owner and may advance the sequence number.
        let same_owner = GetClipboardOwner() == owner_window;
        let owner = window_process(owner_window);
        let revision = GetClipboardSequenceNumber();
        drop(open);
        if !same_owner || revision == 0 || GetClipboardSequenceNumber() != revision {
            return None;
        }
        Some((
            formats.flatten(),
            super::AttributedClipboardText {
                text: text?,
                html,
                owner,
                revision: i64::from(revision),
            },
        ))
    }
}

#[cfg(target_os = "windows")]
fn clipboard_formats() -> Option<Vec<u32>> {
    clipboard::Open::soon()?.formats()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_text_formats_or_none_are_plain() {
        assert!(formats_are_plain(&[]));
        assert!(formats_are_plain(&[13, 1, 7, 16]));
        assert!(!formats_are_plain(&[13, 49_161])); // + registered "HTML Format"
        assert!(!formats_are_plain(&[2])); // CF_BITMAP
        assert!(!formats_are_plain(&[15])); // CF_HDROP
    }
    use std::cell::{Cell, RefCell};

    #[test]
    fn partial_insertion_attempts_key_up_cleanup_and_reports_counts() {
        let inputs = copy_chord_inputs();
        let batches = RefCell::new(Vec::<Vec<KeyboardInputSpec>>::new());
        let calls = Cell::new(0);

        let error = send_keyboard_inputs_with(&inputs, |batch| {
            batches.borrow_mut().push(batch.to_vec());
            let call = calls.get();
            calls.set(call + 1);
            if call == 0 {
                2
            } else {
                batch.len()
            }
        })
        .unwrap_err();

        assert_eq!(
            batches.into_inner(),
            vec![
                inputs.to_vec(),
                vec![
                    KeyboardInputSpec::key_up(VK_C_VALUE),
                    KeyboardInputSpec::key_up(VK_CONTROL_VALUE),
                ],
            ]
        );
        assert!(error.to_string().contains("inserted 2 of 4"));
        assert!(error.to_string().contains("cleanup inserted 2 of 2"));
    }

    #[test]
    fn copy_chord_constructs_balanced_native_keyboard_inputs() {
        assert_eq!(
            copy_chord_inputs(),
            [
                KeyboardInputSpec::key_down(VK_CONTROL_VALUE),
                KeyboardInputSpec::key_down(VK_C_VALUE),
                KeyboardInputSpec::key_up(VK_C_VALUE),
                KeyboardInputSpec::key_up(VK_CONTROL_VALUE),
            ]
        );
    }

    #[test]
    fn paste_chord_constructs_balanced_native_keyboard_inputs() {
        assert_eq!(
            paste_chord_inputs(),
            [
                KeyboardInputSpec::key_down(VK_CONTROL_VALUE),
                KeyboardInputSpec::key_down(VK_V_VALUE),
                KeyboardInputSpec::key_up(VK_V_VALUE),
                KeyboardInputSpec::key_up(VK_CONTROL_VALUE),
            ]
        );
    }

    #[test]
    fn windows_desktop_io_has_no_process_launch_path() {
        let source = concat!(
            include_str!("windows.rs"),
            include_str!("windows/clipboard.rs"),
            include_str!("windows/edit.rs"),
            include_str!("windows/edit_text.rs"),
            include_str!("windows/focus.rs"),
            include_str!("windows/uia.rs"),
        );
        let process_launch = ["Command", "::new"].concat();
        let legacy_shell = ["power", "shell"].concat();
        let command_shell = ["cmd", ".exe"].concat();
        assert!(!source.contains(&process_launch));
        assert!(!source.contains(&legacy_shell));
        assert!(!source.contains(&command_shell));
    }

    #[test]
    fn shell_execute_path_preserves_shell_metacharacters_as_data() {
        let path = r#"C:\A & B\pipe | name\quoted \"file\".txt"#;
        let encoded = wide_null_terminated(path);
        let decoded = String::from_utf16(&encoded[..encoded.len() - 1]).unwrap();

        assert_eq!(decoded, path);
        assert_eq!(encoded.last(), Some(&0));
    }

    const TERMINAL: Gestures = Gestures::Neither;
    const EDITOR: Gestures = Gestures::CopyOnly(NoWrite::BuiltInTerminal);
    const UNKNOWN: Gestures = Gestures::CopyOnly(NoWrite::Unsafe);
    const ORDINARY: Gestures = Gestures::CopyAndPaste;

    #[test]
    fn terminals_and_editors_are_known_by_any_of_three_facts() {
        let electron = "Chrome_WidgetWin_1";
        for (window, control, program, expected) in [
            // The outer window's class.
            (
                "CASCADIA_HOSTING_WINDOW_CLASS",
                "Windows.UI.Composition.DesktopWindowContentBridge",
                None,
                TERMINAL,
            ),
            (
                "ConsoleWindowClass",
                "ConsoleWindowClass",
                Some("cmd"),
                TERMINAL,
            ),
            ("mintty", "mintty", Some("something"), TERMINAL),
            ("PuTTY", "PuTTY", Some("something"), TERMINAL),
            ("KiTTY", "KiTTY", Some("something"), TERMINAL),
            ("Alacritty", "Alacritty", Some("something"), TERMINAL),
            ("org.wezfurlong.wezterm", "x", Some("something"), TERMINAL),
            // The focused control's.
            ("SomeIde", "VirtualConsoleClass", Some("ide"), TERMINAL),
            ("SomeIde", "consolewindowclass", Some("ide"), TERMINAL),
            // The program's name.
            (electron, electron, Some("Hyper"), TERMINAL),
            (electron, electron, Some("Tabby"), TERMINAL),
            (electron, electron, Some("Wave"), TERMINAL),
            (electron, electron, Some("electerm"), TERMINAL),
            (electron, electron, Some("Termius"), TERMINAL),
            ("x", "x", Some("WindowsTerminal"), TERMINAL),
            ("x", "x", Some("OpenConsole"), TERMINAL),
            ("x", "x", Some("conhost"), TERMINAL),
            ("x", "x", Some("mintty"), TERMINAL),
            ("x", "x", Some("PUTTY"), TERMINAL),
            ("x", "x", Some("kitty"), TERMINAL),
            ("x", "x", Some("alacritty"), TERMINAL),
            ("x", "x", Some("wezterm-gui"), TERMINAL),
            ("x", "x", Some("ConEmu"), TERMINAL),
            ("x", "x", Some("ConEmu64"), TERMINAL),
            ("x", "x", Some("Warp"), TERMINAL),
            ("x", "x", Some("Rio"), TERMINAL),
            ("x", "x", Some("FluentTerminal.App"), TERMINAL),
            ("x", "x", Some("MobaXterm"), TERMINAL),
            ("x", "x", Some("SecureCRT"), TERMINAL),
            ("x", "x", Some("Xshell"), TERMINAL),
            // Editors with a terminal pane.
            (electron, electron, Some("Code"), EDITOR),
            (electron, electron, Some("Code - Insiders"), EDITOR),
            (electron, electron, Some("Cursor"), EDITOR),
            ("SunAwtFrame", "SunAwtFrame", Some("idea64"), EDITOR),
            ("HwndWrapper", "x", Some("devenv"), EDITOR),
            // Ordinary apps.
            (electron, electron, Some("slack"), ORDINARY),
            (
                electron,
                "Chrome_RenderWidgetHostHWND",
                Some("chrome"),
                ORDINARY,
            ),
            ("Notepad", "RichEditD2DPT", Some("Notepad"), ORDINARY),
            ("OpusApp", "_WwG", Some("WINWORD"), ORDINARY),
            // Other systems in a window, with whatever runs there.
            (
                "TscShellContainerClass",
                "IHWindowClass",
                Some("mstsc"),
                UNKNOWN,
            ),
            ("x", "IHWindowClass", Some("mRemoteNG"), UNKNOWN),
            ("x", "x", Some("VirtualBoxVM"), UNKNOWN),
            ("x", "x", Some("vmconnect"), UNKNOWN),
            // Nothing is known about it.
            ("x", "x", None, UNKNOWN),
        ] {
            let kind = app_kind([window, control], [program; 2]);
            assert_eq!(kind, expected, "{window} {control} {program:?}");
        }
    }

    #[test]
    fn a_control_of_another_program_is_judged_with_the_window_around_it() {
        for (window, control, expected) in [
            (Some("MobaXterm"), Some("child"), TERMINAL),
            (Some("ide"), Some("conhost"), TERMINAL),
            (None, Some("cmd"), TERMINAL),
            (Some("Code"), Some("msedgewebview2"), EDITOR),
            (Some("Code"), Some("mstsc"), UNKNOWN),
            (Some("olk"), None, UNKNOWN),
            (None, Some("msedgewebview2"), UNKNOWN),
            (Some("olk"), Some("msedgewebview2"), ORDINARY),
        ] {
            for programs in [[window, control], [control, window]] {
                assert_eq!(app_kind(["x"; 2], programs), expected, "{programs:?}");
            }
        }
    }

    #[test]
    fn the_controls_class_decides_how_it_is_read() {
        use edit_text::LineBreaks::{OneUnit, TwoUnits};
        for (class, kind) in [
            ("Edit", ControlKind::Edit(TwoUnits)),
            ("EDIT", ControlKind::Edit(TwoUnits)),
            (
                "WindowsForms10.EDIT.app.0.141b42a_r8_ad1",
                ControlKind::Edit(TwoUnits),
            ),
            ("RichEdit20W", ControlKind::Edit(OneUnit)),
            ("RICHEDIT50W", ControlKind::Edit(OneUnit)),
            ("RichEditD2DPT", ControlKind::Edit(OneUnit)),
            (
                "WindowsForms10.RichEdit20W.app.0.1",
                ControlKind::Edit(OneUnit),
            ),
            // Delphi, Visual Basic 6.
            ("TRichEdit", ControlKind::Edit(OneUnit)),
            ("RichTextWndclass", ControlKind::Edit(OneUnit)),
            ("Chrome_RenderWidgetHostHWND", ControlKind::Browser),
            ("Chrome_WidgetWin_1", ControlKind::Browser),
            ("MozillaWindowClass", ControlKind::Browser),
            ("_WwG", ControlKind::Other),
            ("Scintilla", ControlKind::Other),
            ("WindowsForms10.Window.8.app.0.1", ControlKind::Other),
            ("EditorPane", ControlKind::Other),
            ("", ControlKind::Other),
        ] {
            assert_eq!(control_kind(class), kind, "{class}");
        }
    }

    #[test]
    fn a_programs_name_has_no_folder_and_no_extension() {
        for (path, name) in [
            (r"C:\Program Files\Slack\slack.exe", Some("slack")),
            (
                r"\\?\C:\Apps\FluentTerminal.App.EXE",
                Some("FluentTerminal.App"),
            ),
            ("Code - Insiders.exe", Some("Code - Insiders")),
            (r"C:\tools\ünï.exe", Some("ünï")),
            (r"C:\odd\program", Some("program")),
            (r"C:\odd\.exe", None),
            ("", None),
        ] {
            assert_eq!(program_name_in(path), name, "{path}");
        }
    }
}
