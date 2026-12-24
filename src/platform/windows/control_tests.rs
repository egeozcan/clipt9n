//! The calls of this folder against real controls and the real clipboard.
//!
//! The controls live in another process, because the messages carry
//! pointers that Windows has to translate on the way. Inside one process
//! the tests would prove nothing. That process is this test program,
//! started again with [`control_host`] as its only test.

use std::io::{BufRead, BufReader};
use std::num::NonZeroIsize;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetActiveWindow, SendInput, INPUT, INPUT_MOUSE,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, FindWindowExW, GetForegroundWindow,
    GetWindowTextW, IsWindowVisible, PeekMessageW, PostMessageW, SendMessageTimeoutW, ShowWindow,
    MSG, PM_REMOVE, SMTO_NORMAL, SW_SHOW, SW_SHOWNOACTIVATE, WM_APP, WM_CLOSE, WM_COPY, WM_PASTE,
    WM_SETTEXT, WM_USER, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW,
};

use super::super::front::OurWindow;
use super::clipboard::{restore, snapshot};
use super::edit::{EditControl, EM_SELECTIONTYPE, SEL_OBJECT};
use super::edit_text::LineBreaks;
use super::{focus::Focus, gestures_at, uia, wide_null_terminated, WindowsPlatform};
use crate::desktop_io::{
    CapturePurpose, DesktopIo, PasteDisposition, SelectionCheck, SystemDesktopIo,
};
use crate::platform::selection::{replace_verified, with_lf, TextControl, WriteCall};
use crate::platform::{
    AttributedClipboardText, CopiedHtml, Gestures, NativeSelection, NativeWrite, NoWrite, Platform,
    RichClipboard, SelectionRead,
};
use crate::state::SelectionMode;

const EM_SETSEL: u32 = 0x00b1;
const EM_UNDO: u32 = 0x00c7;

/// Stop answering for `wparam` milliseconds.
const HANG: u32 = WM_APP + 1;
/// Take the foreground, with the focus in control number `wparam`.
const COME_FORWARD: u32 = WM_APP + 2;
/// Keep the clipboard open for `wparam` milliseconds.
const HOLD_CLIPBOARD: u32 = WM_APP + 3;

const HOST_VARIABLE: &str = "CLIPT9N_CONTROL_HOST";

// The controls, by their number.
const EDIT: usize = 0;
const ONE_LINE: usize = 1;
const READ_ONLY: usize = 2;
const PASSWORD: usize = 3;
const RICH_EDIT: usize = 4;
/// What Windows Forms uses. It treats tables and links in its own ways.
const OLD_RICH_EDIT: usize = 5;

/// A shortcut pressed while the app is busy says how long ago that was.
#[test]
fn a_message_that_waited_is_as_old_as_it_is() {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, PM_REMOVE,
    };
    let mut message = MSG::default();
    let thread_messages = -1 as _;
    // SAFETY: `message` outlives the calls. The first one makes the queue.
    unsafe {
        PeekMessageW(&mut message, thread_messages, 0, 0, PM_NOREMOVE);
        assert_ne!(PostThreadMessageW(GetCurrentThreadId(), WM_APP, 0, 0), 0);
        std::thread::sleep(Duration::from_millis(300));
        assert_ne!(
            PeekMessageW(&mut message, thread_messages, 0, 0, PM_REMOVE),
            0
        );
    }
    let waited = WindowsPlatform.event_waited();
    // The clock moves in steps of 16 ms.
    assert!(waited >= Duration::from_millis(270), "{waited:?}");
    assert!(waited < Duration::from_secs(30), "{waited:?}");
}

#[test]
#[ignore = "the other process of the tests in this file"]
fn control_host() {
    if std::env::var(HOST_VARIABLE).as_deref() == Ok("1") {
        host::run();
    }
}

mod host {
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows_sys::Win32::Foundation::{GetLastError, SetLastError, LRESULT};
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, OpenClipboard};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use super::*;

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut std::ffi::c_void;
    }

    static CONTROLS: [AtomicIsize; 6] = [const { AtomicIsize::new(0) }; 6];
    /// What handled their messages before [`control_procedure`].
    static PROCEDURES: [AtomicIsize; 6] = [const { AtomicIsize::new(0) }; 6];

    /// Tells the test which keys and pastes arrive. A control that can't
    /// open the clipboard drops a paste without a word.
    unsafe extern "system" fn control_procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let at = CONTROLS
            .iter()
            .position(|control| control.load(Ordering::Relaxed) == window as isize)
            .unwrap();
        // SAFETY: the procedure that the control had, with the arguments as
        // they came.
        unsafe {
            let procedure = PROCEDURES[at].load(Ordering::Relaxed);
            let procedure = std::mem::transmute::<isize, WNDPROC>(procedure);
            SetLastError(0);
            let result = CallWindowProcW(procedure, window, message, wparam, lparam);
            let error = GetLastError();
            match message {
                WM_KEYDOWN => println!("\nEVENT key {wparam:#x} in control {at}"),
                WM_PASTE => println!("\nEVENT paste in control {at}, error {error}"),
                _ => {}
            }
            result
        }
    }

    unsafe extern "system" fn window_procedure(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match message {
            HANG => std::thread::sleep(Duration::from_millis(wparam as u64)),
            // SAFETY: windows of this thread.
            COME_FORWARD => unsafe {
                if SetForegroundWindow(window) == 0 {
                    // Coming back from the taskbar is allowed more often.
                    ShowWindow(window, SW_MINIMIZE);
                    ShowWindow(window, SW_RESTORE);
                }
                SetFocus(CONTROLS[wparam].load(Ordering::Relaxed) as HWND);
            },
            HOLD_CLIPBOARD => {
                let window = window as isize;
                let (opened, wait) = mpsc::channel();
                std::thread::spawn(move || {
                    // SAFETY: a window of this process. The clipboard is
                    // closed by the thread that opened it.
                    unsafe {
                        let _ = opened.send(OpenClipboard(window as HWND) != 0);
                        std::thread::sleep(Duration::from_millis(wparam as u64));
                        CloseClipboard();
                    }
                });
                return LRESULT::from(wait.recv() == Ok(true));
            }
            // SAFETY: ends the loop of this thread.
            WM_DESTROY => unsafe { PostQuitMessage(0) },
            // SAFETY: the arguments as they came.
            _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
        0
    }

    pub(super) fn run() {
        // SAFETY: a window with controls on this thread, which then handles
        // their messages until the window is closed. All strings end with a
        // zero and outlive the calls.
        unsafe {
            for library in ["Msftedit.dll", "Riched20.dll"] {
                let library = wide_null_terminated(library);
                assert!(!LoadLibraryW(library.as_ptr()).is_null(), "RichEdit");
            }
            let class = wide_null_terminated("clipt9n-control-host");
            let registered = RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(window_procedure),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            });
            assert_ne!(registered, 0);
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                50,
                50,
                400,
                500,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            assert!(!window.is_null());
            let lines = ES_MULTILINE | ES_AUTOVSCROLL;
            for (at, (class, style)) in [
                ("EDIT", lines),
                ("EDIT", ES_AUTOHSCROLL),
                ("EDIT", lines | ES_READONLY),
                ("EDIT", ES_PASSWORD | ES_AUTOHSCROLL),
                ("RICHEDIT50W", lines),
                ("RichEdit20W", lines),
            ]
            .into_iter()
            .enumerate()
            {
                let class = wide_null_terminated(class);
                let control = CreateWindowExW(
                    0,
                    class.as_ptr(),
                    null(),
                    WS_CHILD | WS_VISIBLE | style as u32,
                    10,
                    10 + 70 * at as i32,
                    350,
                    60,
                    window,
                    null_mut(),
                    null_mut(),
                    null(),
                );
                assert!(!control.is_null());
                const EM_EXLIMITTEXT: u32 = WM_USER + 53;
                const EM_SETLIMITTEXT: u32 = 0x00c5;
                if [RICH_EDIT, OLD_RICH_EDIT].contains(&at) {
                    SendMessageW(control, EM_EXLIMITTEXT, 0, 10_000_000);
                } else {
                    SendMessageW(control, EM_SETLIMITTEXT, 0, 0);
                }
                CONTROLS[at].store(control as isize, Ordering::Relaxed);
                let procedure = GetWindowLongPtrW(control, GWLP_WNDPROC);
                PROCEDURES[at].store(procedure, Ordering::Relaxed);
                SetWindowLongPtrW(
                    control,
                    GWLP_WNDPROC,
                    control_procedure as *const () as isize,
                );
            }
            ShowWindow(window, SW_SHOWNOACTIVATE);
            let handles = CONTROLS.each_ref().map(|c| c.load(Ordering::Relaxed));
            println!("\nHANDLES {} {handles:?}", window as isize);

            let window = window as isize;
            std::thread::spawn(move || {
                // Ends when the test program does, however it ends.
                let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
                PostMessageW(window as HWND, WM_CLOSE, 0, 0);
            });
            let mut message = MSG::default();
            while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

struct Host {
    /// What has arrived at the controls, and when.
    events: Arc<Mutex<Vec<(Instant, String)>>>,
    child: Child,
    window: isize,
    controls: Vec<isize>,
    _desktop: MutexGuard<'static, ()>,
}

impl Host {
    fn start() -> Self {
        Self::start_as(&std::env::current_exe().unwrap())
    }

    /// `program` is this one, maybe under another name.
    fn start_as(program: &std::path::Path) -> Self {
        let desktop = desktop();
        let mut child = Command::new(program)
            .args(["--ignored", "--exact", "--nocapture"])
            .arg("platform::windows::control_tests::control_host")
            .env(HOST_VARIABLE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let (found, handles) = mpsc::channel();
        let events = Arc::new(Mutex::new(Vec::new()));
        let arrived = Arc::clone(&events);
        // To its end: someone has to read what else it prints.
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                if let Some(handles) = line.strip_prefix("HANDLES ") {
                    let _ = found.send(handles.to_string());
                } else if let Some(event) = line.strip_prefix("EVENT ") {
                    let event = (Instant::now(), event.to_string());
                    arrived.lock().unwrap().push(event);
                }
            }
        });
        let Ok(handles) = handles.recv_timeout(Duration::from_secs(60)) else {
            let _ = child.kill();
            panic!("the other process doesn't show its controls");
        };
        let mut numbers = handles
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .filter_map(|number| number.parse::<isize>().ok());
        Self {
            events,
            child,
            window: numbers.next().unwrap(),
            controls: numbers.collect(),
            _desktop: desktop,
        }
    }

    fn control(&self, at: usize) -> EditControl {
        EditControl::new(self.controls[at], breaks(at))
    }

    fn send(&self, window: isize, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
        let window = window as HWND;
        let mut answer = 0;
        // SAFETY: the callers pass what the message takes, with pointers
        // that are valid during the call.
        let sent = unsafe {
            SendMessageTimeoutW(
                window,
                message,
                wparam,
                lparam,
                SMTO_NORMAL,
                30_000,
                &mut answer,
            )
        };
        assert_ne!(sent, 0, "message {message:#x} got no answer");
        answer as isize
    }

    /// Give a control its text, with `[` and `]` around the selection.
    fn fill(&self, at: usize, marked: &str) {
        let text = wide_null_terminated(&marked.replace(['[', ']'], ""));
        self.send(self.controls[at], WM_SETTEXT, 0, text.as_ptr() as LPARAM);
        let count = |part: &str| {
            let part = part.replace('[', "");
            let part = match breaks(at) {
                LineBreaks::TwoUnits => part,
                LineBreaks::OneUnit => part.replace("\r\n", "\r"),
            };
            part.encode_utf16().count()
        };
        let start = count(marked.split('[').next().unwrap());
        let end = count(marked.split(']').next().unwrap());
        self.send(self.controls[at], EM_SETSEL, start, end as LPARAM);
    }

    fn text(&self, at: usize) -> String {
        // A paste that arrives in the middle of a read makes it invalid.
        let mut text = None;
        until("the control shows its text", || {
            let control = self.control(at);
            text = control.len().and_then(|len| control.text_in(0, len));
            text.is_some()
        });
        text.unwrap()
    }

    /// Whether this desktop lets a test have the focus.
    fn come_forward(&self, at: usize) -> bool {
        (0..20).any(|_| {
            self.send(self.window, COME_FORWARD, at, 0);
            std::thread::sleep(Duration::from_millis(100));
            Focus::now().map(|focus| focus.control) == Some(self.controls[at])
        })
    }

    /// Another program than the test has the clipboard open for that long.
    fn hold_clipboard_for(&self, time: Duration) {
        let held = three_times(|| {
            let time = time.as_millis() as usize;
            (self.send(self.window, HOLD_CLIPBOARD, time, 0) == 1).then_some(())
        });
        held.expect("the clipboard can be opened");
    }

    /// Wait until `at` shows `text`. If it never does, say what happened
    /// instead since `sent`.
    fn until_it_shows(&self, at: usize, text: &str, sent: Instant) {
        if within(Duration::from_secs(30), || self.text(at) == text) {
            return;
        }
        let events: Vec<String> = self
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|(when, event)| {
                let when = when.saturating_duration_since(sent).as_millis();
                format!("{when} ms: {event}")
            })
            .collect();
        let focus = Focus::now().map(|focus| focus.control);
        panic!(
            "never happened: the paste arrives. Control {at} shows {:?}. Arrived after the keystroke: {events:?}. Focus in control {:?}. The clipboard {}.",
            self.text(at),
            self.controls.iter().position(|control| Some(*control) == focus),
            match SystemDesktopIo::new(SelectionMode::Auto).read_clipboard_text() {
                Ok(now) if text.contains(&now) => "holds the result".to_string(),
                Ok(_) => "holds another text".to_string(),
                Err(error) => format!("can't be read: {error}"),
            }
        );
    }

    fn hang_for(&self, time: Duration) {
        // SAFETY: a message without pointers.
        let posted =
            unsafe { PostMessageW(self.window as HWND, HANG, time.as_millis() as usize, 0) };
        assert_ne!(posted, 0);
        // Handled before anything that is sent later.
        std::thread::sleep(Duration::from_millis(200));
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn breaks(at: usize) -> LineBreaks {
    if [RICH_EDIT, OLD_RICH_EDIT].contains(&at) {
        LineBreaks::OneUnit
    } else {
        LineBreaks::TwoUnits
    }
}

/// What `marked` should be read as.
fn selected(marked: &str, writable: bool) -> SelectionRead {
    let marked = with_lf(marked);
    let start = marked.find('[').unwrap();
    let text = &marked[start + 1..marked.find(']').unwrap()];
    let units = |text: &str| text.encode_utf16().count();
    SelectionRead::Text(NativeSelection {
        text: text.into(),
        range: Some((units(&marked[..start]), units(text))),
        focused: true,
        writable,
        web: false,
        may_be_cut: false,
    })
}

fn within(time: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + time;
    while !done() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

fn until(what: &str, done: impl FnMut() -> bool) {
    let happened = within(Duration::from_secs(30), done);
    assert!(happened, "never happened: {what}");
}

/// Another program may hold the clipboard for a moment, to look at what is
/// new on it. The output says how often that was, because an attempt that
/// always fails would be a fault.
#[track_caller]
fn three_times<T>(mut attempt: impl FnMut() -> Option<T>) -> Option<T> {
    let line = std::panic::Location::caller().line();
    let (attempts, result) = (1..=3)
        .find_map(|number| {
            std::thread::sleep(Duration::from_millis(300 * (number - 1)));
            Some((number, Some(attempt()?)))
        })
        .unwrap_or((3, None));
    let end = if result.is_some() { "worked" } else { "failed" };
    println!("\nWINDOWS: the clipboard {end} at attempt {attempts} of 3, line {line}");
    result
}

/// Run a test that needs the focus. A failure says nothing about clipt9n if
/// another window has taken it meanwhile.
fn with_the_focus(host: &Host, what: &str, test: impl FnOnce()) {
    match catch_unwind(AssertUnwindSafe(test)) {
        Ok(()) => say(&format!("RAN {what}")),
        Err(_) if Focus::now().is_none_or(|focus| focus.foreground != host.window) => {
            say(&format!("SKIPPED {what}, another window took the focus"));
        }
        Err(failure) => resume_unwind(failure),
    }
}

#[test]
fn a_selection_in_another_process_is_read_replaced_and_undone() {
    let host = Host::start();
    // 100,000 characters.
    let line = "ä 🌍 ".repeat(12) + "\r\n";
    let long = format!("{0}[Guten Morgen]{0}", line.repeat(1_000));
    for at in [EDIT, RICH_EDIT] {
        for marked in [
            "[Guten Morgen]",
            "Hallo 🌍,\r\n[Guten Morgen]!\r\nZweite Zeile\r\n",
            "a\r\n[🌍 eins\r\nzwei]\r\nb",
            &long,
        ] {
            let shown: String = marked.chars().take(40).collect();
            host.fill(at, marked);
            let before = host.text(at);
            assert_eq!(before, with_lf(&marked.replace(['[', ']'], "")));
            let read = host.control(at).read();
            assert_eq!(read, selected(marked, true), "{at} {shown:?}");
            let SelectionRead::Text(read) = read else {
                unreachable!()
            };
            assert_eq!(
                host.control(at).replace("something else", "x"),
                NativeWrite::NotWritten
            );
            assert_eq!(host.text(at), before);

            let result = "Good\r\nmorning 🌍";
            assert_eq!(
                host.control(at).replace(&read.text, result),
                NativeWrite::Replaced,
                "{at} {shown:?}"
            );
            let after = before.replacen(&read.text, &with_lf(result), 1);
            assert_eq!(host.text(at), after);
            host.send(host.controls[at], EM_UNDO, 0, 0);
            assert_eq!(host.text(at), before, "undone at once: {at} {shown:?}");
        }
        host.fill(at, "nothing[] selected");
        assert_eq!(host.control(at).read(), SelectionRead::Empty);
    }
}

#[test]
fn everything_is_selected_and_replaced() {
    let host = Host::start();
    for at in [EDIT, RICH_EDIT] {
        host.fill(at, "[]Guten Morgen,\r\nEge");
        // Like Ctrl+A. A RichEdit then also selects the end of the last
        // paragraph.
        host.send(host.controls[at], EM_SETSEL, 0, -1);
        let all = "[Guten Morgen,\nEge]";
        assert_eq!(host.control(at).read(), selected(all, true), "{at}");
        assert_eq!(
            host.control(at)
                .replace("Guten Morgen,\nEge", "Good morning"),
            NativeWrite::Replaced,
            "{at}"
        );
        assert_eq!(host.text(at), "Good morning");
    }
}

#[test]
fn protected_and_read_only_controls_stay_as_they_are() {
    let host = Host::start();
    host.fill(PASSWORD, "[secret]");
    assert_eq!(host.control(PASSWORD).read(), SelectionRead::Protected);

    let marked = "a [fixed] text";
    host.fill(READ_ONLY, marked);
    assert_eq!(host.control(READ_ONLY).read(), selected(marked, false));
    assert_eq!(
        host.control(READ_ONLY).replace("fixed", "changed"),
        NativeWrite::NotWritten
    );
    assert_eq!(host.text(READ_ONLY), "a fixed text");

    let marked = "one [line] only";
    host.fill(ONE_LINE, marked);
    assert_eq!(host.control(ONE_LINE).read(), selected(marked, true));
    assert_eq!(
        host.control(ONE_LINE).replace("line", "two\nlines"),
        NativeWrite::Refused(NoWrite::OneLine)
    );
    assert_eq!(host.text(ONE_LINE), "one line only");
    for at in 0..host.controls.len() {
        let one_line = [ONE_LINE, PASSWORD].contains(&at);
        assert_eq!(host.control(at).takes_one_line(), one_line, "{at}");
    }
    assert_eq!(
        host.control(ONE_LINE).replace("line", "row"),
        NativeWrite::Replaced
    );
    assert_eq!(host.text(ONE_LINE), "one row only");
}

/// Everything in the control, which has nothing but this.
fn paste_and_select(host: &Host, at: usize, rtf: &str) {
    let window = host.controls[at];
    let empty = [0u16];
    host.send(window, WM_SETTEXT, 0, empty.as_ptr() as LPARAM);
    put(&rich(&[("Rich Text Format", rtf.as_bytes())]));
    host.send(window, WM_PASTE, 0, 0);
    host.send(window, EM_SETSEL, 0, -1);
}

#[test]
fn a_picture_in_the_selection_is_noticed() {
    let host = Host::start();
    // Pictures of other kinds become objects. The control drops them unless
    // its app gives it a place for them (`IRichEditOleCallback`), and the
    // older control does that with this one as well.
    const RTF: &str = "{\\rtf1 Guten {\\pict\\pngblip\\picw1\\pich1\\picwgoal300\\pichgoal300 \
        89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c489\
        0000000d49444154789c63f8cfc0f01f0005000201af2a7ad50000000049454e44ae426082} Morgen}";
    // As another app would find it.
    put(&rich(&[
        ("#13", &utf16("Guten Morgen")),
        ("Rich Text Format", RTF.as_bytes()),
    ]));
    assert_eq!(copied().html, CopiedHtml::Unreadable);

    paste_and_select(&host, RICH_EDIT, RTF);
    let window = host.controls[RICH_EDIT];
    let control = || host.control(RICH_EDIT);
    let kinds = host.send(window, EM_SELECTIONTYPE, 0, 0) as usize;
    assert_ne!(kinds & SEL_OBJECT, 0, "the picture is there");
    assert!(control().has_objects_selected());
    // "Guten ", the picture, " Morgen".
    let all = 14;
    let has_a_place = control().len() == Some(all);
    match control().read() {
        // The copy tells, as above.
        SelectionRead::Text(read) if has_a_place => {
            assert_eq!(read.range, Some((0, all)));
            assert!(read.web && !read.writable, "{read:?}");
        }
        // Its text has less than its offsets say.
        read => assert!(
            !has_a_place && read == SelectionRead::Unavailable,
            "{read:?}"
        ),
    }

    // Next to it.
    host.send(window, EM_SETSEL, 0, 5);
    assert!(!control().has_objects_selected());
    if has_a_place {
        assert_eq!(
            control().read(),
            SelectionRead::Text(NativeSelection {
                text: "Guten".into(),
                range: Some((0, 5)),
                focused: true,
                writable: true,
                web: false,
                may_be_cut: false,
            })
        );
    }
}

#[test]
fn a_table_is_not_taken_for_text() {
    let host = Host::start();
    for at in [RICH_EDIT, OLD_RICH_EDIT] {
        let table = r"{\rtf1 a\par\trowd\cellx1000\cellx2000 x\intbl\cell y\cell\row\pard b}";
        paste_and_select(&host, at, table);
        match host.control(at).read() {
            SelectionRead::Text(read) => assert!(read.web && !read.writable, "{read:?}"),
            read => assert_eq!(read, SelectionRead::Unavailable),
        }
        host.send(host.controls[at], WM_COPY, 0, 0);
        assert_eq!(copied().html, CopiedHtml::Unreadable, "{at}");
    }

    // Tabs in a text without any formatting are just that.
    let window = host.controls[RICH_EDIT];
    let empty = [0u16];
    host.send(window, WM_SETTEXT, 0, empty.as_ptr() as LPARAM);
    const EM_SETTEXTMODE: u32 = WM_USER + 89;
    const TM_PLAINTEXT: usize = 1;
    host.send(window, EM_SETTEXTMODE, TM_PLAINTEXT, 0);
    let marked = "a [b\tc] d";
    host.fill(RICH_EDIT, marked);
    assert_eq!(host.control(RICH_EDIT).read(), selected(marked, true));
}

#[test]
fn the_address_of_a_link_is_not_taken_for_text() {
    let host = Host::start();
    let link = r#"{\rtf1 a {\field{\*\fldinst HYPERLINK "https://x.example"}{\fldrslt link}} b}"#;
    for (at, seen) in [
        (RICH_EDIT, "a link b"),
        (OLD_RICH_EDIT, "a link <https://x.example> b"),
    ] {
        paste_and_select(&host, at, link);
        match host.control(at).read() {
            // This one does show the address.
            SelectionRead::Text(read) => assert_eq!(read.text, seen),
            read => assert_eq!(read, SelectionRead::Unavailable),
        }
        host.send(host.controls[at], WM_COPY, 0, 0);
        assert_eq!(copied().text.as_deref(), Some(seen), "{at}");
    }
}

#[test]
fn an_app_that_does_not_answer_is_not_waited_for() {
    let host = Host::start();
    host.fill(EDIT, "[Guten Morgen]");
    host.hang_for(Duration::from_secs(8));
    let started = Instant::now();
    assert_eq!(host.control(EDIT).read(), SelectionRead::Unavailable);
    assert_eq!(
        host.control(EDIT).replace("Guten Morgen", "x"),
        NativeWrite::NotWritten
    );
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(6), "{waited:?}");
}

/// The app stops answering just before the write.
struct HangsAtTheWrite<'a>(&'a Host, EditControl);

impl TextControl for HangsAtTheWrite<'_> {
    fn selection(&self) -> Option<(usize, usize)> {
        self.1.selection()
    }
    fn len(&self) -> Option<usize> {
        self.1.len()
    }
    fn text_in(&self, start: usize, len: usize) -> Option<String> {
        self.1.text_in(start, len)
    }
    fn set_selected_text(&self, text: &str) -> WriteCall {
        self.0.hang_for(Duration::from_secs(8));
        self.1.set_selected_text(text)
    }
}

#[test]
fn a_write_without_an_answer_may_still_arrive() {
    let host = Host::start();
    host.fill(EDIT, "[Guten Morgen]");
    let control = HangsAtTheWrite(&host, host.control(EDIT));
    let sleep = &mut std::thread::sleep;
    assert_eq!(
        replace_verified(&control, "Guten Morgen", "Good morning", sleep),
        NativeWrite::Unconfirmed,
        "nobody knows yet"
    );
    // Whether it lands is up to Windows. It never lands twice.
    until("the app answers again", || {
        host.control(EDIT).len().is_some()
    });
    let text = host.text(EDIT);
    assert!(["Guten Morgen", "Good morning"].contains(&text.as_str()));
}

/// Copy, cut and paste in clipt9n's own windows.
#[test]
fn text_fields_share_the_clipboard_with_other_apps() {
    let _desktop = desktop();
    let mut field = crate::platform::text_field_clipboard();
    let mut io = SystemDesktopIo::new(SelectionMode::Auto);
    let pasted = three_times(|| {
        io.write_clipboard("from another app").ok()?;
        (field.get()? == "from another app").then_some(())
    });
    pasted.expect("a field pastes what another app copied");
    let before = io.clipboard_revision();
    let copied = three_times(|| {
        field.set_text("from a field".into());
        (io.read_clipboard_text().ok()? == "from a field").then_some(())
    });
    copied.expect("another app gets what a field copied");
    assert_ne!(io.clipboard_revision(), before, "it counts as a copy");
}

#[test]
fn ui_automation_reads_the_selection_of_another_process() {
    let host = Host::start();
    for at in [EDIT, RICH_EDIT] {
        host.fill(at, "Hallo 🌍,\r\n[Guten Morgen]!");
        let window = uia::At::Window(host.controls[at]);
        let mut read = SelectionRead::Unavailable;
        // It may have to start first.
        if !within(Duration::from_secs(60), || {
            read = uia::read_selection(window, uia::PATIENT);
            read != SelectionRead::Unavailable
        }) {
            say("SKIPPED UI Automation, it doesn't answer");
            return;
        }
        let SelectionRead::Text(read) = read else {
            panic!("{at}: {read:?}");
        };
        assert_eq!(read.text, "Guten Morgen");
        assert!(read.focused && !read.writable);
    }
    host.fill(PASSWORD, "[secret]");
    let window = uia::At::Window(host.controls[PASSWORD]);
    until("the password field is recognized", || {
        uia::read_selection(window, uia::PATIENT) == SelectionRead::Protected
    });
    say("RAN UI Automation");
}

#[test]
fn ui_automation_names_the_focused_control() {
    let host = Host::start();
    if !host.come_forward(EDIT) {
        say("SKIPPED the control's id, the test's window didn't get the focus");
        return;
    }
    let mut id = None;
    // It may have to start first.
    if !within(Duration::from_secs(60), || {
        id = uia::focused_element_id();
        id.is_some()
    }) {
        say("SKIPPED the control's id, UI Automation doesn't answer");
        return;
    }
    with_the_focus(&host, "the control's id", || {
        let mut ids = Vec::new();
        for at in [EDIT, RICH_EDIT, EDIT] {
            assert!(host.come_forward(at));
            until("UI Automation names the control", || {
                id = uia::focused_element_id();
                id.is_some()
            });
            ids.push(id.take());
        }
        assert_ne!(ids[0], ids[1]);
        assert_eq!(ids[0], ids[2]);
    });
}

/// Windows says that such a window belongs to the program inside it.
#[test]
fn a_classic_console_is_known_as_a_terminal() {
    let _desktop = desktop();
    let program = wide_null_terminated("conhost.exe");
    let arguments = wide_null_terminated(&format!("cmd.exe /k title {CONSOLE}"));
    // Not with `Command`, which hands on its standard handles. With any of
    // them, conhost serves a terminal and opens no window of its own.
    // SAFETY: strings that end with a zero and outlive the call.
    let started = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            std::ptr::null(),
            program.as_ptr(),
            arguments.as_ptr(),
            std::ptr::null(),
            SW_SHOWNOACTIVATE,
        )
    };
    if started as isize <= 32 {
        say("SKIPPED the console, conhost.exe doesn't start");
        return;
    }
    let mut window = None;
    within(Duration::from_secs(30), || {
        window = console_window();
        window.is_some()
    });
    let Some(window) = window else {
        say("SKIPPED the console, its window didn't appear");
        return;
    };
    let kind = Focus::within(window).map(gestures_at);
    // SAFETY: a message without pointers.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    assert_eq!(kind, Some(Gestures::Neither));
    say("RAN the console");
}

const CONSOLE: &str = "clipt9n-console-test";

/// The console that has [`CONSOLE`] in its title. There may be others.
fn console_window() -> Option<HWND> {
    let class = wide_null_terminated("ConsoleWindowClass");
    let mut window = std::ptr::null_mut();
    loop {
        // SAFETY: the class name ends with a zero, and the window is NULL or
        // was there a moment ago. If it is gone, the search ends.
        window = unsafe {
            FindWindowExW(
                std::ptr::null_mut(),
                window,
                class.as_ptr(),
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return None;
        }
        let mut title = [0u16; 256];
        // SAFETY: `title` is writable, and its length is given.
        let len = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
        let title = String::from_utf16_lossy(&title[..usize::try_from(len).unwrap_or(0)]);
        // An administrator's says so before it.
        if title.contains(CONSOLE) {
            return Some(window);
        }
    }
}

/// Also a notice in the summary of a GitHub workflow, which wants it at the
/// start of a line.
fn say(what: &str) {
    println!("\n::notice title=Windows::WINDOWS: {what}");
}

/// One test at a time: there is one clipboard and one foreground, and a new
/// window may take it.
pub(super) fn desktop() -> MutexGuard<'static, ()> {
    static DESKTOP: Mutex<()> = Mutex::new(());
    DESKTOP.lock().unwrap_or_else(|e| e.into_inner())
}

fn rich(formats: &[(&str, &[u8])]) -> RichClipboard {
    let owned = formats
        .iter()
        .map(|(name, bytes)| (name.to_string(), bytes.to_vec()));
    RichClipboard(owned.collect())
}

#[test]
fn a_web_view_copies_for_the_app_that_started_it() {
    let copies = |host: &Host, target: u32| WindowsPlatform.copies_for(host.child.id(), &[target]);
    let ours = std::process::id();
    let host = Host::start();
    assert!(copies(&host, host.child.id()));
    assert!(!copies(&host, ours), "any other program is on its own");
    drop(host);

    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("msedgewebview2.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let host = Host::start_as(&program);
    assert!(copies(&host, ours));
    assert!(!copies(&host, 4), "it was started by another app");
}

/// Put it on the clipboard.
fn put(contents: &RichClipboard) {
    let done = three_times(|| restore(contents).then_some(()));
    done.expect("the clipboard takes it");
}

/// What a copy brought, with its HTML.
fn copied() -> AttributedClipboardText {
    let read = three_times(|| WindowsPlatform.read_attributed_clipboard_text(true));
    read.expect("a consistent read")
}

fn utf16(text: &str) -> Vec<u8> {
    let units = wide_null_terminated(text);
    units.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

const PAGE: &str = "Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000152\r\n\
    StartFragment:0000000118\r\nEndFragment:0000000137\r\n<html><body> <b>Guten Morgen</b> </body></html>";

#[test]
fn formatted_text_on_the_clipboard_comes_back() {
    let _desktop = desktop();
    let text = utf16("Guten Morgen 🌍");
    let contents = rich(&[
        ("Chromium internal source URL", b"https://x.example"),
        ("#13", &text),
        ("HTML Format", PAGE.as_bytes()),
        ("Rich Text Format", b"{\\rtf1 Guten Morgen}"),
    ]);
    put(&contents);
    let (saved, revision) = three_times(snapshot).expect("all of it can be kept");
    for format in &contents.0 {
        assert!(saved.0.contains(format), "{}", format.0);
    }
    assert_eq!(WindowsPlatform.clipboard_revision(), Some(revision));
    assert_eq!(WindowsPlatform.clipboard_is_plain(), Some(false));

    // The HTML of a copy is read together with its text.
    let read = copied();
    assert_eq!(read.text.as_deref(), Some("Guten Morgen 🌍"));
    assert_eq!(read.html, CopiedHtml::Html("<b>Guten Morgen</b>".into()));

    // A copy takes its place, then it comes back.
    put(&rich(&[("#13", &utf16("something else"))]));
    assert_eq!(WindowsPlatform.clipboard_is_plain(), Some(true));
    assert_eq!(copied().html, CopiedHtml::None);
    assert_ne!(WindowsPlatform.clipboard_revision(), Some(revision));
    put(&saved);
    assert_eq!(three_times(snapshot).unwrap().0, saved);
}

/// A result with its formatting, read like the copy of any other app.
#[test]
fn a_formatted_result_is_there_for_every_app() {
    let _desktop = desktop();
    let (text, html) = ("Café 🌍 heute", "<p>Café 🌍 <b>heute</b></p>");
    let mut io = SystemDesktopIo::new(SelectionMode::Auto);
    let written = three_times(|| io.write_clipboard_html(text, html).ok());
    written.expect("the clipboard takes it");
    let is_there = || {
        let read = copied();
        assert_eq!(read.text.as_deref(), Some(text));
        assert_eq!(read.html, CopiedHtml::Html(html.into()));
    };
    is_there();
    let (saved, _) = three_times(snapshot).expect("all of it can be kept");
    put(&rich(&[("#13", &utf16("something else"))]));
    put(&saved);
    is_there();
}

#[test]
fn a_clipboard_that_would_lose_something_is_not_taken() {
    let _desktop = desktop();
    let text = utf16("secret");
    for other in ["ExcludeClipboardContentFromMonitorProcessing", "FileNameW"] {
        put(&rich(&[("#13", &text), (other, b"1")]));
        assert!(snapshot().is_none(), "{other}");
    }
    let live = rich(&[("#13", &text), ("DataObject", b"1")]);
    put(&live);
    let (saved, _) = three_times(snapshot).expect("the text stands on its own");
    assert!(saved.0.iter().all(|(name, _)| name != "DataObject"));

    let broken = rich(&[("#13", &text), ("HTML Format", b"<b>no header</b>")]);
    put(&broken);
    assert_eq!(copied().html, CopiedHtml::Unreadable);
}

/// The counter of the clipboard is 0 before the first copy, and also without
/// access to the clipboard. A window station has a clipboard of its own, so a
/// new one is like a session that has just begun. It belongs to a whole
/// process: this test, started once more.
#[test]
fn an_untouched_clipboard_is_told_from_a_refused_one() {
    #[link(name = "user32")]
    extern "system" {
        fn CreateWindowStationW(
            name: *const u16,
            flags: u32,
            access: u32,
            security: *const std::ffi::c_void,
        ) -> isize;
        fn SetProcessWindowStation(station: isize) -> i32;
    }
    /// `WINSTA_ALL_ACCESS`, and in it the right to use the clipboard.
    const ALL: u32 = 0x37f;
    const CLIPBOARD: u32 = 0x4;

    const VARIABLE: &str = "CLIPT9N_NEW_STATION";
    if std::env::var_os(VARIABLE).is_none() {
        let run = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg("platform::windows::control_tests::an_untouched_clipboard_is_told_from_a_refused_one")
            .env(VARIABLE, "1")
            .output()
            .unwrap();
        let output = String::from_utf8_lossy(&run.stdout) + String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{output}");
        assert!(output.contains("1 passed"), "{output}");
        return;
    }
    // Without a name, the second call opens the station of the first.
    let enter = |access| {
        // SAFETY: no pointers but null ones, which stand for the defaults.
        unsafe {
            let station = CreateWindowStationW(std::ptr::null(), 0, access, std::ptr::null());
            assert_ne!(station, 0);
            assert_ne!(SetProcessWindowStation(station), 0);
        }
    };
    let revisions = || {
        let baseline = WindowsPlatform.read_clipboard_baseline();
        (
            WindowsPlatform.clipboard_revision(),
            baseline.map(|baseline| (baseline.plain, baseline.text, baseline.revision)),
            snapshot().map(|(_, revision)| revision),
        )
    };
    enter(ALL);
    assert_eq!(revisions(), (Some(0), Some((true, None, 0)), Some(0)));
    enter(ALL & !CLIPBOARD);
    assert_eq!(revisions(), (None, None, None));

    enter(ALL);
    let mut io = SystemDesktopIo::new(SelectionMode::Copy);
    io.write_clipboard("mine").unwrap();
    let now = io.clipboard_revision().unwrap();
    assert!(now > 0);
    let text = Some("mine".to_string());
    assert_eq!(revisions(), (Some(now), Some((true, text, now)), Some(now)));
    enter(ALL & !CLIPBOARD);
    assert_eq!(revisions(), (None, None, None));
}

/// Only for a session in which nothing has been copied yet: the workflow
/// runs it before all others.
#[test]
fn the_first_copy_of_a_session_is_read() {
    let host = Host::start();
    if WindowsPlatform.clipboard_revision() != Some(0) {
        println!("something has been copied in this session");
        return;
    }
    host.fill(EDIT, "Hallo,\r\n[Guten Morgen]!");
    if !host.come_forward(EDIT) {
        say("SKIPPED the first copy, the test's window didn't get the focus");
        return;
    }
    with_the_focus(&host, "the first copy", || {
        let captured = SystemDesktopIo::new(SelectionMode::Copy)
            .capture_selection(CapturePurpose::Replace, Duration::from_millis(500));
        assert_eq!(captured.unwrap().selected_text, "Guten Morgen");
        assert_eq!(WindowsPlatform.clipboard_is_plain(), Some(true));
        let now = WindowsPlatform.read_clipboard_baseline().unwrap();
        assert_eq!(now.text, None, "empty, as it was");
    });
}

/// With the focus and real keystrokes, if this desktop lets a test have
/// them. It says which of these happened.
#[test]
fn a_selection_is_replaced_in_place_and_by_pasting() {
    let host = Host::start();
    host.fill(EDIT, "Hallo,\r\n[Guten Morgen]!");
    if !host.come_forward(EDIT) {
        say("SKIPPED the keystrokes, the test's window didn't get the focus");
        return;
    }
    with_the_focus(&host, "the keystrokes", || replace_with_keystrokes(&host));
}

/// The result of a reading opens like this while the user is in another
/// program.
#[test]
fn our_window_opens_without_taking_the_focus() {
    let host = Host::start();
    // Windows doesn't always let a program take the focus from another one, but
    // it does make the window the active one of its thread, which gets the keys
    // as soon as the program has the focus.
    let (usual, active) = opens_over(&host, false);
    println!("\nWINDOWS: shown as usual, a window is {usual:?}");
    assert_ne!(active, Some(false), "this is what has to be avoided");
    let (mut told, active) = opens_over(&host, true);
    assert_ne!(active, Some(true));
    assert_ne!(told, Opened::InFront);
    if told == Opened::BehindAnother {
        told = opens_over(&host, true).0;
    }
    say(match told {
        Opened::WithoutFocus => "RAN the window without the focus",
        _ => "SKIPPED the window without the focus, another window took it",
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opened {
    InFront,
    WithoutFocus,
    /// Neither it nor the window of the other process has the focus.
    BehindAnother,
}

/// Open a window of this process while the one of `host` has the focus, the
/// way the app does it. `told`: it isn't to take the focus. Also returns
/// whether it is the active window of this thread now. `None`: the other window
/// didn't get the focus, so ours wasn't opened.
fn opens_over(host: &Host, told: bool) -> (Opened, Option<bool>) {
    let class = wide_null_terminated("STATIC");
    // SAFETY: a class of the system, whose name ends with a zero and outlives
    // the call. The window belongs to this thread, like all that follows.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            class.as_ptr(),
            class.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            60,
            60,
            200,
            150,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    assert!(!window.is_null());
    let in_front = || {
        let mut message = MSG::default();
        // SAFETY: only writes to `message`.
        unsafe {
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&message);
            }
            GetForegroundWindow()
        }
    };
    let mut opened = Opened::BehindAnother;
    let mut active = None;
    if host.come_forward(EDIT) {
        // Whoever had the last input may take the focus. This is a mouse that
        // moves by nothing, so that Windows has no reason to refuse.
        let input = INPUT {
            r#type: INPUT_MOUSE,
            ..Default::default()
        };
        // SAFETY: one input, which outlives the call.
        unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) };
        if told {
            OurWindow(NonZeroIsize::new(window as isize)).wants_focus(false);
        }
        // SAFETY: a window of this thread. This is what winit does.
        unsafe { ShowWindow(window, SW_SHOW) };
        opened = if within(Duration::from_secs(1), || in_front() == window) {
            Opened::InFront
        } else if in_front() as isize == host.window {
            Opened::WithoutFocus
        } else {
            Opened::BehindAnother
        };
        // SAFETY: as above.
        assert_ne!(unsafe { IsWindowVisible(window) }, 0, "it can be seen");
        // SAFETY: takes nothing and returns a window that is only compared.
        active = Some(unsafe { GetActiveWindow() } == window);
    }
    // SAFETY: as above.
    unsafe { DestroyWindow(window) };
    (opened, active)
}

fn replace_with_keystrokes(host: &Host) {
    let write = |io: &mut SystemDesktopIo, text: &str| {
        let written = three_times(|| io.write_clipboard(text).ok());
        written.expect("the clipboard takes it");
    };
    let capture = |io: &mut SystemDesktopIo, delay: Duration| {
        let captured = three_times(|| {
            let captured = io.capture_selection(CapturePurpose::Replace, delay);
            captured.inspect_err(|error| println!("{error}")).ok()
        });
        captured.expect("the selection is read")
    };
    assert_eq!(
        WindowsPlatform.read_selection(),
        selected("Hallo,\n[Guten Morgen]!", true)
    );
    let identity = WindowsPlatform.active_destination_identity().unwrap();
    assert_eq!(identity.app_key(), u64::from(host.child.id()));
    assert_eq!(
        WindowsPlatform.active_destination_identity(),
        Some(identity)
    );

    const COPY_DELAY: Duration = Duration::from_millis(500);
    let mut io = SystemDesktopIo::new(SelectionMode::Auto);
    write(&mut io, "mine");
    let revision = io.clipboard_revision();
    let snapshot = capture(&mut io, COPY_DELAY);
    assert_eq!(
        io.write_selection(&snapshot.target, "Guten Morgen", "Good morning"),
        NativeWrite::Replaced
    );
    assert_eq!(host.text(EDIT), "Hallo,\nGood morning!");
    assert_eq!(io.clipboard_revision(), revision, "no clipboard");

    // The same by copying and pasting.
    let mut io = SystemDesktopIo::new(SelectionMode::Copy);
    host.fill(EDIT, "Hallo,\r\n[Guten Morgen]!");
    let snapshot = capture(&mut io, COPY_DELAY);
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    assert_eq!(io.read_clipboard_text().unwrap(), "mine");
    // A copy that takes a while.
    host.hang_for(Duration::from_millis(300));
    let late = capture(&mut io, Duration::from_millis(80));
    assert_eq!(late, snapshot);
    assert_eq!(io.read_clipboard_text().unwrap(), "mine");
    let (target, source) = (&snapshot.target, &snapshot.selected_text);
    assert_eq!(
        io.check_selection(target, source, COPY_DELAY).selection,
        SelectionCheck::Same
    );
    write(&mut io, "Good morning");
    let written = io.clipboard_revision();
    // Another control of the same window.
    assert!(host.come_forward(ONE_LINE));
    assert_eq!(
        io.paste_if_target_current(target, source, written).unwrap(),
        PasteDisposition::TargetChanged
    );
    assert!(host.come_forward(EDIT));
    // As the app does it: checked, written and pasted without a pause. About
    // 200 ms after a change Windows itself opens the clipboard, and a copy
    // or paste that arrives just then is lost. What was written before is out
    // of the way after a pause.
    let write_and_paste = |io: &mut SystemDesktopIo, delay: Duration, hold: Option<Duration>| {
        std::thread::sleep(Duration::from_millis(300));
        host.fill(EDIT, "Hallo,\r\n[Guten Morgen]!");
        assert_eq!(
            io.check_selection(target, source, delay).selection,
            SelectionCheck::Same
        );
        write(io, "Good morning");
        let written = io.clipboard_revision();
        if let Some(hold) = hold {
            host.hold_clipboard_for(hold);
        }
        let sent = Instant::now();
        host.events.lock().unwrap().clear();
        let outcome = io.paste_if_target_current(target, source, written);
        (outcome.unwrap(), sent)
    };
    // The last one would put the paste there.
    for delay in [500, 80, 200] {
        let (outcome, sent) = write_and_paste(&mut io, Duration::from_millis(delay), None);
        assert_eq!(outcome, PasteDisposition::Sent);
        host.until_it_shows(EDIT, "Hallo,\nGood morning!", sent);
    }

    // Another program has the clipboard open.
    let hold = Some(Duration::from_millis(100));
    let (outcome, sent) = write_and_paste(&mut io, COPY_DELAY, hold);
    assert_eq!(outcome, PasteDisposition::Sent, "waited for");
    host.until_it_shows(EDIT, "Hallo,\nGood morning!", sent);
    let hold = Some(Duration::from_millis(1000));
    let (outcome, _) = write_and_paste(&mut io, COPY_DELAY, hold);
    assert_eq!(outcome, PasteDisposition::ClipboardInUse);
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(host.text(EDIT), "Hallo,\nGuten Morgen!", "nothing was sent");
    assert_eq!(host.text(ONE_LINE), "");
}
