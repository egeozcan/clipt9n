//! Which window and control has the focus, and what kind of app it is in.

use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, HWND, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, PostMessageW,
    RegisterWindowMessageW, GUITHREADINFO,
};

use super::window_process;

/// The windows that keystrokes go to. Handles are kept as numbers: they
/// are only compared, or handed back to Windows, which knows stale ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Focus {
    pub(super) foreground: isize,
    /// The control inside it, or the window itself if it has none.
    pub(super) control: isize,
}

impl Focus {
    /// `None`: no window is in the foreground.
    pub(super) fn now() -> Option<Self> {
        // SAFETY: no arguments; NULL when no window is in the foreground.
        Self::within(unsafe { GetForegroundWindow() })
    }

    pub(super) fn within(foreground: HWND) -> Option<Self> {
        if foreground.is_null() {
            return None;
        }
        // SAFETY: a stale handle makes the call return 0; the process id
        // isn't asked for.
        let thread = unsafe { GetWindowThreadProcessId(foreground, std::ptr::null_mut()) };
        if thread == 0 {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // This fails for every classic console window, not only for odd
        // ones: Windows says that it belongs to a thread of the program
        // inside (`cmd`), which has no windows. Its class still tells that
        // it is a terminal, so the window counts as its own control.
        // SAFETY: `info` is writable and says how large it is.
        let known = unsafe { GetGUIThreadInfo(thread, &mut info) } != 0;
        let control = if !known || info.hwndFocus.is_null() {
            foreground
        } else {
            info.hwndFocus
        };
        Some(Self {
            foreground: foreground as isize,
            control: control as isize,
        })
    }

    /// The process that the focused control belongs to.
    pub(super) fn process(&self) -> Option<u32> {
        window_process(self.control as HWND)
    }

    /// Those of the window and of the control, which may be another
    /// program's.
    pub(super) fn processes(&self) -> [Option<u32>; 2] {
        [window_process(self.foreground as HWND), self.process()]
    }

    pub(super) fn control_class(&self) -> String {
        class_name(self.control)
    }

    pub(super) fn window_class(&self) -> String {
        class_name(self.foreground)
    }
}

/// Whether Windows takes messages from this program for the window in the
/// foreground. It doesn't if that program has more rights, because it runs
/// as administrator. Keystrokes then vanish without an error.
pub(super) fn is_open_to_us() -> bool {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    // Some messages pass everywhere, but not one with a name of its own. No
    // other program knows it, and those that don't ignore it.
    let message = *MESSAGE.get_or_init(|| {
        let name = super::wide_null_terminated("clipt9n-are-you-open-to-us");
        // SAFETY: a string that ends with a zero.
        unsafe { RegisterWindowMessageW(name.as_ptr()) }
    });
    if message == 0 {
        return true;
    }
    // SAFETY: the message carries nothing, and nobody waits for it. NULL if
    // no window is in the foreground.
    unsafe {
        let window = GetForegroundWindow();
        window.is_null()
            || PostMessageW(window, message, 0, 0) != 0
            || GetLastError() != ERROR_ACCESS_DENIED
    }
}

/// Empty if the window is gone.
pub(super) fn class_name(window: isize) -> String {
    // Class names have at most 256 characters.
    let mut name = [0u16; 257];
    // SAFETY: `name` is writable, and its length is given. A stale handle
    // makes the call return 0.
    let len = unsafe { GetClassNameW(window as HWND, name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)])
}

/// The name of a process' program, without folder and `.exe`.
pub(super) fn program_name(process: u32) -> Option<String> {
    let mut path = vec![0u16; 32_768];
    let mut len = path.len() as u32;
    // SAFETY: the handle is checked, used once and closed. `path` is
    // writable, and `len` says how long it is.
    let ok = unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process);
        if handle.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        ok
    };
    if ok == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(path.get(..len as usize)?);
    super::program_name_in(&path).map(str::to_string)
}

/// The process that started this one.
pub(super) fn parent(process: u32) -> Option<u32> {
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the handle is checked and closed. `entry` is writable and says
    // how large it is.
    unsafe {
        let processes = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if processes == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut more = Process32FirstW(processes, &mut entry) != 0;
        while more && entry.th32ProcessID != process {
            more = Process32NextW(processes, &mut entry) != 0;
        }
        CloseHandle(processes);
        more.then_some(entry.th32ParentProcessID)
    }
}
