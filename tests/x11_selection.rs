//! Selecting and replacing against a real X server, with a real second app.
//!
//! These tests type, take the focus and use the clipboard, so they run only
//! with `CLIPT9N_DESKTOP_TESTS=1`, on a display of their own:
//!
//! ```text
//! CLIPT9N_DESKTOP_TESTS=1 xvfb-run -a -s "-screen 0 1280x800x24 -noreset" \
//!     cargo test --test x11_selection -- --nocapture
//! ```
//!
//! Without `-noreset` the server forgets the keyboard layout whenever its
//! last client leaves. Each test prints `X11: RAN` or `X11: SKIPPED`.
#![cfg(target_os = "linux")]

#[path = "x11_selection/app.rs"]
mod app;
#[path = "x11_selection/field.rs"]
mod field;

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use app::{until, App, Symbols};
use arboard::{GetExtLinux, LinuxClipboardKind};
use clipt9n::desktop_io::{
    may_be_own_keystroke, CapturePurpose, DesktopIo, PasteDisposition, SelectionCheck,
    SelectionSnapshot, SystemDesktopIo,
};
use clipt9n::error::TranslateError;
use clipt9n::hotkeys::{HeldShortcut, HotkeyEvent};
use clipt9n::platform::{Chord, ChordResult, NoWrite, Platform, SelectionRead};
use clipt9n::state::SelectionMode;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, GrabMode, InputFocus, ModMask, PropMode, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

/// Far more than an app needs to copy, also on a busy machine.
const COPY_DELAY: Duration = Duration::from_millis(300);

/// Key codes of a PC keyboard.
const CTRL: u8 = 37;
const RIGHT_CTRL: u8 = 105;
const SHIFT: u8 = 50;
const ALT: u8 = 64;
const KEY_A: u8 = 38;
const KEY_C: u8 = 54;
const KEY_V: u8 = 55;
const KEY_Y: u8 = 29;
const KEY_K: u8 = 45;
const F9: u8 = 75;

static DESKTOP: Mutex<()> = Mutex::new(());

/// One test at a time: there is one keyboard, one focus, one clipboard.
/// `None` (with the reason printed) unless they may be used.
fn desktop(test: &str) -> Option<MutexGuard<'static, ()>> {
    if std::env::var("CLIPT9N_DESKTOP_TESTS").as_deref() != Ok("1") {
        println!("X11: SKIPPED {test}, CLIPT9N_DESKTOP_TESTS is not 1");
        return None;
    }
    let guard = DESKTOP.lock().unwrap_or_else(|e| e.into_inner());
    println!("X11: RAN {test}");
    let conn = connect();
    for code in [CTRL, SHIFT, ALT, KEY_Y, F9] {
        key(&conn, KEY_RELEASE_EVENT, code);
    }
    set_layouts(&conn, "us", "", "", false, 0);
    Some(guard)
}

fn connect() -> RustConnection {
    let (conn, _) = x11rb::connect(None).expect("an X server");
    conn.xkb_use_extension(1, 0).unwrap().reply().unwrap();
    conn
}

fn key(conn: &RustConnection, event: u8, code: u8) {
    conn.xtest_fake_input(event, code, CURRENT_TIME, NONE, 0, 0, 0)
        .unwrap()
        .check()
        .unwrap();
}

/// The first keyboard that isn't the one of synthetic keys.
fn physical_keyboard(conn: &RustConnection) -> u8 {
    conn.xinput_xi_query_version(2, 2).unwrap().reply().unwrap();
    let devices = conn
        .xinput_xi_query_device(u16::from(xinput::Device::ALL))
        .unwrap()
        .reply()
        .unwrap();
    let keyboard = devices.infos.iter().find(|device| {
        device.type_ == xinput::DeviceType::SLAVE_KEYBOARD
            && !String::from_utf8_lossy(&device.name).contains("XTEST")
    });
    u8::try_from(keyboard.expect("a keyboard besides XTEST").deviceid).unwrap()
}

/// Press and release a harmless key on the physical keyboard. From then on
/// the server uses that keyboard's keymap.
fn tap_physical(conn: &RustConnection) {
    let device = physical_keyboard(conn);
    let extension = conn
        .extension_information(xinput::X11_EXTENSION_NAME)
        .unwrap();
    let first = extension.expect("the XInput extension").first_event;
    // DeviceKeyPress and DeviceKeyRelease.
    for event in [first + 1, first + 2] {
        conn.xtest_fake_input(event, SHIFT, CURRENT_TIME, NONE, 0, 0, device)
            .unwrap()
            .check()
            .unwrap();
    }
}

fn locked_layout(conn: &RustConnection) -> u8 {
    let state = conn
        .xkb_get_state(xkb::ID::USE_CORE_KBD.into())
        .unwrap()
        .reply()
        .unwrap();
    state.locked_group.into()
}

fn set_layouts(
    conn: &RustConnection,
    layouts: &str,
    variants: &str,
    options: &str,
    only_physical: bool,
    active: u8,
) {
    let setxkbmap = |device: Option<u8>, layouts: &str, variants: &str, options: &str| {
        let mut command = Command::new("setxkbmap");
        if let Some(device) = device {
            command.args(["-device", &device.to_string()]);
        }
        // The empty option first: it clears the ones before.
        command.args(["-option", "", "-layout", layouts, "-variant", variants]);
        if !options.is_empty() {
            command.args(["-option", options]);
        }
        let status = command.status().expect("setxkbmap is installed");
        assert!(status.success(), "setxkbmap {layouts} {variants} {options}");
    };
    setxkbmap(None, "us", "", "");
    if only_physical {
        let device = physical_keyboard(conn);
        setxkbmap(Some(device), layouts, variants, options);
    } else if (layouts, options) != ("us", "") {
        setxkbmap(None, layouts, variants, options);
    }
    tap_physical(conn);
    let none = ModMask::from(0u16);
    conn.xkb_latch_lock_state(
        xkb::ID::USE_CORE_KBD.into(),
        none,
        none,
        true,
        xkb::Group::from(active),
        none,
        false,
        0,
    )
    .unwrap()
    .check()
    .unwrap();
}

/// Shortcuts of the user, handled as the app does it.
struct Shortcuts {
    manager: GlobalHotKeyManager,
    /// All that is reported, releases included.
    reported: Receiver<HotkeyEvent>,
    /// Which one, and whether it may be a keystroke of clipt9n's own.
    pressed: Receiver<(u32, bool)>,
}

impl Shortcuts {
    fn register(shortcuts: &[HotKey]) -> Self {
        // The library keeps the first handler that it gets.
        static PRESSED: Mutex<Option<Sender<(u32, bool)>>> = Mutex::new(None);
        static REPORTED: Mutex<Option<Sender<HotkeyEvent>>> = Mutex::new(None);
        GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
            if let Some(reported) = &*REPORTED.lock().unwrap() {
                let _ = reported.send(HotkeyEvent::now(event));
            }
            if event.state == HotKeyState::Released {
                clipt9n::platform::current().note_released_keys();
            } else if let Some(pressed) = &*PRESSED.lock().unwrap() {
                let _ = pressed.send((event.id, may_be_own_keystroke(event.id)));
            }
        }));
        let (sender, pressed) = channel();
        *PRESSED.lock().unwrap() = Some(sender);
        let (sender, reported) = channel();
        *REPORTED.lock().unwrap() = Some(sender);
        let manager = GlobalHotKeyManager::new().unwrap();
        manager.register_all(shortcuts).unwrap();
        Self {
            manager,
            reported,
            pressed,
        }
    }

    fn next(&self) -> (u32, bool) {
        self.pressed.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    /// The next test needs the keys, and the library gives them back some
    /// time after it was told to. `letter` is the first one registered.
    fn give_up(self, keyboard: &RustConnection, letter: u8) {
        drop(self.manager);
        let root = keyboard.setup().roots[0].root;
        let (now, all, control) = (GrabMode::ASYNC, false, ModMask::CONTROL);
        until("the shortcut is given up", || {
            let grab = keyboard.grab_key(all, root, control, letter, now, now);
            grab.unwrap().check().is_ok()
        });
        let free = keyboard.ungrab_key(letter, root, control);
        free.unwrap().check().unwrap();
    }
}

fn system() -> SystemDesktopIo {
    SystemDesktopIo::new(SelectionMode::Auto)
}

fn capture(
    io: &mut SystemDesktopIo,
    purpose: CapturePurpose,
) -> Result<SelectionSnapshot, TranslateError> {
    io.capture_selection(purpose, COPY_DELAY)
}

/// The clipboard's text, read by an app of its own.
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().unwrap().get_text().ok()
}

fn text(content: &str) -> Vec<(&'static str, Vec<u8>)> {
    vec![("UTF8_STRING", content.as_bytes().to_vec())]
}

/// Another program still gets its answers.
fn assert_server_is_free() {
    let (done, answered) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let conn = connect();
        conn.sync().unwrap();
        let _ = done.send(());
    });
    answered
        .recv_timeout(Duration::from_secs(20))
        .expect("the server is still grabbed");
}

#[test]
fn a_selection_is_read_checked_and_replaced() {
    let Some(_desktop) = desktop("a_selection_is_read_checked_and_replaced") else {
        return;
    };
    let app = App::start("test-app");
    let other = App::start("other-app");
    other.own_clipboard(text("mine"));
    app.focus(0);
    app.state().html = Some("<b>Guten</b> Morgen");
    let mut io = system();

    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    assert_eq!(snapshot.html.as_deref(), Some("<b>Guten</b> Morgen"));
    assert!(!snapshot.last_highlighted);
    assert_eq!(clipboard_text().as_deref(), Some("mine"));

    let source = &snapshot.selected_text;
    let target = &snapshot.target;
    assert_eq!(
        io.check_selection(target, source, COPY_DELAY).selection,
        SelectionCheck::Same
    );
    assert_eq!(clipboard_text().as_deref(), Some("mine"));
    io.write_clipboard("Good morning").unwrap();
    assert_eq!(
        io.paste_if_target_current(target, source, None).unwrap(),
        PasteDisposition::Sent
    );
    until("the paste arrives", || app.text(0, 0) == "Good morning");
    assert_eq!(app.meanings(), ["ctrl+c", "ctrl+c", "ctrl+v"]);
    assert_eq!(
        clipboard_text().as_deref(),
        Some("Good morning"),
        "the result stays there for another app"
    );
    assert_server_is_free();
}

#[test]
fn a_formatted_result_is_there_for_every_app() {
    let Some(_desktop) = desktop("a_formatted_result_is_there_for_every_app") else {
        return;
    };
    let app = App::start("test-app");
    app.focus(0);
    app.state().html = Some("<b>Guten</b> Morgen");
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    let formatting = snapshot.formatting().0.expect("it is simple");
    assert_eq!(formatting.tagged(), "<1>Guten</1> Morgen");
    let (html, plain) = formatting.merge("<1>Good</1> morning").unwrap();
    io.write_clipboard_html(&plain, &html).unwrap();
    let (target, source) = (&snapshot.target, &snapshot.selected_text);
    assert_eq!(
        io.paste_if_target_current(target, source, None).unwrap(),
        PasteDisposition::Sent
    );
    // This app takes only text.
    until("the paste arrives", || app.text(0, 0) == "Good morning");

    let is_there = || {
        let html = String::from_utf8(read_clipboard(&app, "text/html")).unwrap();
        assert!(html.contains("<b>Good</b> morning"), "{html}");
        assert_eq!(clipboard_text().as_deref(), Some("Good morning"));
    };
    is_there();
    // It is put back like that of any other app.
    app.select(0, 1, "Abend");
    app.state().html = None;
    app.focus(0);
    capture(&mut io, CapturePurpose::Picker).unwrap();
    is_there();
}

#[test]
fn an_app_that_agrees_to_give_html_but_has_none_is_replaced() {
    let Some(_desktop) = desktop("an_app_that_agrees_to_give_html_but_has_none_is_replaced") else {
        return;
    };
    let app = App::start("test-app");
    app.state().agreeable = true;
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.html, None);
    let (target, source) = (&snapshot.target, &snapshot.selected_text);
    assert_eq!(
        io.check_selection(target, source, COPY_DELAY).selection,
        SelectionCheck::Same
    );

    // It offers something else, and doesn't give it: maybe a picture.
    app.state().html = Some("");
    app.state().loses = Some("text/html");
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    let checked = io.check_selection(&snapshot.target, source, COPY_DELAY);
    assert_eq!(checked.selection, SelectionCheck::No(NoWrite::Unsafe));
}

#[test]
fn a_slow_copy_is_waited_for_and_does_not_take_the_clipboard() {
    let Some(_desktop) = desktop("a_slow_copy_is_waited_for_and_does_not_take_the_clipboard")
    else {
        return;
    };
    let app = App::start("test-app");
    let other = App::start("other-app");
    other.own_clipboard(text("mine"));
    app.focus(0);
    app.state().copy_takes = COPY_DELAY + Duration::from_millis(150);
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    app.settle();
    assert_eq!(clipboard_text().as_deref(), Some("mine"));
}

#[test]
fn a_changed_selection_or_window_is_noticed() {
    let Some(_desktop) = desktop("a_changed_selection_or_window_is_noticed") else {
        return;
    };
    let app = App::start("test-app");
    app.own_clipboard(text("mine"));
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    let (source, target) = (&snapshot.selected_text, &snapshot.target);

    // Another field of the same window: X11 sees no difference.
    app.select(0, 1, "something else");
    assert_eq!(
        io.check_selection(target, source, COPY_DELAY).selection,
        SelectionCheck::Different
    );
    // Nothing selected.
    app.state().fields[0][1].selected = 0..0;
    assert_eq!(
        io.check_selection(target, source, COPY_DELAY).selection,
        SelectionCheck::Different
    );
    let copies = app.meanings().len();

    // Another window gets no key at all.
    app.select(1, 0, "Guten Morgen");
    app.focus(1);
    assert_eq!(
        io.check_selection(target, source, COPY_DELAY).selection,
        SelectionCheck::Different
    );
    assert_eq!(
        io.paste_if_target_current(target, source, None).unwrap(),
        PasteDisposition::TargetChanged
    );
    app.settle();
    assert_eq!(app.meanings().len(), copies);
    assert_eq!(clipboard_text().as_deref(), Some("mine"));
}

#[test]
fn old_highlighted_text_never_stands_in_for_a_selection() {
    let Some(_desktop) = desktop("old_highlighted_text_never_stands_in_for_a_selection") else {
        return;
    };
    let app = App::start("test-app");
    app.own_primary("highlighted long ago");
    app.select(0, 0, "");
    let mut io = system();
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        assert!(matches!(
            capture(&mut io, purpose),
            Err(TranslateError::NoSelectedText)
        ));
    }
    // A copy that works wins.
    app.select(0, 0, "Guten Morgen");
    let snapshot = capture(&mut io, CapturePurpose::Picker).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    assert!(!snapshot.last_highlighted);
}

#[test]
fn the_line_of_a_caret_is_no_selection() {
    let Some(_desktop) = desktop("the_line_of_a_caret_is_no_selection") else {
        return;
    };
    let app = App::start("test-app");
    let other = App::start("other-app");
    app.focus(0);
    app.state().copies_caret_line = true;
    let mut io = system();
    app.only_caret(0, 0, "Guten Morgen Welt");
    // Highlighted in another app, then in this one.
    for highlighted_in in [&other, &app] {
        highlighted_in.own_primary("Morgen");
        let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
        assert_eq!(snapshot.selected_text, "Guten Morgen Welt");
        for replaces in [false, true] {
            let purpose = CapturePurpose::Action { replaces };
            let snapshot = capture(&mut io, purpose).unwrap();
            assert_eq!(snapshot.selected_text, "Guten Morgen Welt");
            assert!(snapshot.maybe_unselected, "shown before it is sent");
        }
        let (target, source) = (&snapshot.target, &snapshot.selected_text);
        assert_eq!(
            io.check_selection(target, source, COPY_DELAY).selection,
            SelectionCheck::No(NoWrite::NotAnnounced)
        );
        assert_eq!(
            io.paste_if_target_current(target, source, None).unwrap(),
            PasteDisposition::Unsupported
        );
    }
    app.settle();
    assert_eq!(app.text(0, 0), "Guten Morgen Welt");
    assert!(!app.meanings().contains(&"ctrl+v".to_string()));
}

#[test]
fn a_terminal_gets_no_key_and_offers_only_its_own_highlighted_text() {
    let Some(_desktop) = desktop("a_terminal_gets_no_key_and_offers_only_its_own_highlighted_text")
    else {
        return;
    };
    let terminal = App::start("xterm");
    let other = App::start("other-app");
    let mut io = system();

    other.own_primary("from the other app");
    terminal.focus(0);
    assert!(matches!(
        capture(&mut io, CapturePurpose::Replace),
        Err(TranslateError::NoSelectedText)
    ));

    terminal.own_primary("ls -l");
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        let snapshot = capture(&mut io, purpose).unwrap();
        assert_eq!(snapshot.selected_text, "ls -l");
        assert!(snapshot.last_highlighted);
    }
    // A password field's dots are not worth sending.
    terminal.own_primary("••••••");
    assert_eq!(
        clipt9n::platform::current().read_selection(),
        SelectionRead::Unavailable
    );
    terminal.settle();
    assert_eq!(terminal.meanings(), [""; 0]);
}

#[test]
fn an_editor_with_a_terminal_is_copied_from_once_and_never_pasted_into() {
    let Some(_desktop) =
        desktop("an_editor_with_a_terminal_is_copied_from_once_and_never_pasted_into")
    else {
        return;
    };
    let editor = App::start("code");
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    assert_eq!(
        io.check_selection(&snapshot.target, &snapshot.selected_text, COPY_DELAY)
            .selection,
        SelectionCheck::No(clipt9n::platform::NoWrite::BuiltInTerminal)
    );
    editor.settle();
    assert_eq!(editor.meanings(), ["ctrl+c"]);
}

#[test]
fn formatted_text_on_the_clipboard_is_put_back() {
    let Some(_desktop) = desktop("formatted_text_on_the_clipboard_is_put_back") else {
        return;
    };
    let app = App::start("test-app");
    let browser = App::start("browser");
    browser.own_clipboard(vec![
        ("chromium/x-internal-source-rfh-token", vec![1, 2, 3]),
        ("UTF8_STRING", b"a link".to_vec()),
        (
            "text/html",
            b"<a href='https://x.example'>a link</a>".to_vec(),
        ),
    ]);
    app.focus(0);
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Picker).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    let mut clipboard = arboard::Clipboard::new().unwrap();
    assert_eq!(clipboard.get_text().unwrap(), "a link");
    assert_eq!(
        clipboard.get().html().unwrap(),
        "<a href='https://x.example'>a link</a>"
    );
}

#[test]
fn a_clipboard_that_cannot_be_put_back_is_left_alone() {
    let Some(_desktop) = desktop("a_clipboard_that_cannot_be_put_back_is_left_alone") else {
        return;
    };
    let app = App::start("test-app");
    let files = App::start("files");
    let uri = b"file:///tmp/a.txt".to_vec();
    files.own_clipboard(vec![
        ("text/uri-list", uri.clone()),
        ("UTF8_STRING", uri.clone()),
    ]);
    app.focus(0);
    let mut io = system();
    assert!(matches!(
        capture(&mut io, CapturePurpose::Replace),
        Err(TranslateError::ClipboardNotPlain)
    ));
    app.settle();
    assert_eq!(app.meanings(), [""; 0], "not even copied");
    // The files are still there: the first app still owns the clipboard.
    let clipboard = app::atom(&files.conn, "CLIPBOARD");
    let owner = files.conn.get_selection_owner(clipboard).unwrap();
    assert_eq!(owner.reply().unwrap().owner, files.windows[0]);

    // What was highlighted is good enough for the picker, which shows it.
    app.own_primary("Guten Morgen");
    let snapshot = capture(&mut io, CapturePurpose::Picker).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    assert!(snapshot.last_highlighted);
}

#[test]
fn a_picture_comes_back_pixel_for_pixel() {
    let Some(_desktop) = desktop("a_picture_comes_back_pixel_for_pixel") else {
        return;
    };
    // PNG bytes, made by the clipboard library itself.
    let (width, height) = (31, 17);
    let bytes: Vec<u8> = (0..width * height * 4)
        .map(|n| if n % 4 == 3 { 255 } else { (n * 7 % 251) as u8 })
        .collect();
    let picture = arboard::ImageData {
        width,
        height,
        bytes: bytes.clone().into(),
    };
    let app = App::start("test-app");
    let screenshot = App::start("screenshot");
    let mut maker = arboard::Clipboard::new().unwrap();
    maker.set_image(picture).unwrap();
    let png = read_clipboard(&screenshot, "image/png");
    // A tool that answers every request with the picture.
    screenshot.state().careless = true;
    screenshot.own_clipboard(vec![("image/png", png)]);
    assert!(maker.get_text().is_err(), "fixture: not text");

    app.focus(0);
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    let back = arboard::Clipboard::new().unwrap().get_image().unwrap();
    assert_eq!((back.width, back.height), (width, height));
    assert_eq!(back.bytes.as_ref(), bytes);
}

/// Read one format of the clipboard, past the clipboard library.
fn read_clipboard(app: &App, format: &str) -> Vec<u8> {
    let conn = connect();
    let root = conn.setup().roots[0].root;
    let property = app::atom(&conn, "TEST_READ");
    let window = conn.generate_id().unwrap();
    conn.create_window(
        0,
        window,
        root,
        0,
        0,
        1,
        1,
        0,
        x11rb::protocol::xproto::WindowClass::INPUT_ONLY,
        0,
        &Default::default(),
    )
    .unwrap();
    conn.convert_selection(
        window,
        app::atom(&app.conn, "CLIPBOARD"),
        app::atom(&conn, format),
        property,
        CURRENT_TIME,
    )
    .unwrap();
    conn.flush().unwrap();
    let mut bytes = Vec::new();
    until("the clipboard's owner answers", || {
        let reply = conn
            .get_property(false, window, property, NONE, 0, 1 << 20)
            .unwrap()
            .reply()
            .unwrap();
        bytes = reply.value;
        !bytes.is_empty()
    });
    bytes
}

/// Reading the contents by itself would wait for 24 seconds and more.
const NOT_LONG: Duration = Duration::from_secs(12);

#[test]
fn an_owner_that_never_answers_blocks_nothing_for_long() {
    let Some(_desktop) = desktop("an_owner_that_never_answers_blocks_nothing_for_long") else {
        return;
    };
    let app = App::start("test-app");
    let owner = App::start("other-app");
    owner.own_clipboard(text("mine"));
    app.focus(0);
    let still_mine = || {
        let clipboard = app::atom(&owner.conn, "CLIPBOARD");
        let owner_now = owner.conn.get_selection_owner(clipboard).unwrap();
        assert_eq!(owner_now.reply().unwrap().owner, owner.windows[0]);
    };

    // It never answers.
    owner.state().silent = true;
    assert_eq!(
        clipt9n::platform::current().clipboard_is_plain(),
        Some(false),
        "something is there"
    );
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        let started = Instant::now();
        let mut io = system();
        let captured = capture(&mut io, purpose);
        assert_eq!(io.clipboard_print(), None);
        assert!(started.elapsed() < NOT_LONG, "{:?}", started.elapsed());
        match captured {
            // The picker shows what is highlighted.
            Ok(snapshot) => assert!(snapshot.last_highlighted),
            Err(error) => assert!(matches!(error, TranslateError::ClipboardNotPlain)),
        }
        still_mine();
    }
    app.settle();
    assert_eq!(app.meanings(), [""; 0], "not even copied");

    // It is only busy.
    owner.state().silent = false;
    owner.state().answer_takes = Duration::from_millis(1_500);
    assert!(matches!(
        capture(&mut system(), CapturePurpose::Replace),
        Err(TranslateError::ClipboardNotPlain)
    ));
    still_mine();
    owner.state().answer_takes = Duration::ZERO;
    until("the late answers are out", || {
        clipt9n::platform::current().clipboard_answers()
    });
    assert_eq!(clipboard_text().as_deref(), Some("mine"));
}

/// Press and release a key while Ctrl is down.
fn press_with_ctrl(conn: &RustConnection, code: u8) {
    key(conn, KEY_PRESS_EVENT, CTRL);
    key(conn, KEY_PRESS_EVENT, code);
    key(conn, KEY_RELEASE_EVENT, code);
    key(conn, KEY_RELEASE_EVENT, CTRL);
}

/// Copy, cut and paste in clipt9n's own windows. Without a feature of
/// eframe, egui does it with a clipboard that no other app knows of.
#[test]
fn a_text_field_shares_the_clipboard_with_other_apps() {
    let Some(_desktop) = desktop("a_text_field_shares_the_clipboard_with_other_apps") else {
        return;
    };
    let app = App::start("test-app");
    let keyboard = connect();
    let field = field::FieldWindow::start();
    let focus_field = || {
        until("the field gets the focus", || {
            let focus = keyboard.set_input_focus(InputFocus::PARENT, field.id, CURRENT_TIME);
            focus.unwrap().ignore_error();
            let focus = keyboard.get_input_focus().unwrap().reply().unwrap();
            focus.focus == field.id
        });
    };

    app.own_clipboard(text("Grüße"));
    focus_field();
    press_with_ctrl(&keyboard, KEY_V);
    until("the text of the app is pasted", || field.text() == "Grüße");

    // A picture is no text, and does no harm.
    app.own_clipboard(vec![("image/png", vec![1, 2, 3])]);
    press_with_ctrl(&keyboard, KEY_V);
    key(&keyboard, KEY_PRESS_EVENT, KEY_K);
    key(&keyboard, KEY_RELEASE_EVENT, KEY_K);
    until("the field goes on", || field.text() == "Grüßek");

    press_with_ctrl(&keyboard, KEY_A);
    until("what is selected can be pasted with the mouse", || {
        let mut clipboard = arboard::Clipboard::new().unwrap();
        let primary = clipboard.get().clipboard(LinuxClipboardKind::Primary);
        primary.text().is_ok_and(|text| text == "Grüßek")
    });
    // It belongs to clipt9n, so it isn't what another app highlighted.
    let selection = clipt9n::platform::current().read_selection();
    assert_eq!(selection, SelectionRead::Unavailable);
    press_with_ctrl(&keyboard, KEY_C);
    until("the text is copied", || {
        clipboard_text().as_deref() == Some("Grüßek")
    });

    // Reading a selection puts back what came from the field.
    app.focus(0);
    app.select(0, 0, "Guten Morgen");
    let snapshot = capture(&mut system(), CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    app.select(0, 0, "");
    press_with_ctrl(&keyboard, KEY_V);
    until("the app pastes it", || app.text(0, 0) == "Grüßek");
}

/// A Wayland session, as far as the environment says. The X server is there
/// nevertheless, like XWayland. In a process of its own, because the
/// environment belongs to all tests.
#[test]
fn a_wayland_session_leaves_the_clipboard_alone() {
    const NAME: &str = "a_wayland_session_leaves_the_clipboard_alone";
    const INSIDE: &str = "CLIPT9N_TEST_INSIDE_WAYLAND";
    if std::env::var_os(INSIDE).is_some() {
        for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
            let error = capture(&mut system(), purpose).unwrap_err();
            assert!(matches!(error, TranslateError::SelectionUnsupported(_)));
            assert!(error.category().contains("X11 session"), "{error}");
        }
        return;
    }
    let Some(_desktop) = desktop(NAME) else {
        return;
    };
    let app = App::start("test-app");
    let copied = vec![
        ("text/uri-list", b"file:///tmp/a.txt".to_vec()),
        ("UTF8_STRING", b"file:///tmp/a.txt".to_vec()),
    ];
    app.own_clipboard(copied);
    let passed = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture"])
        .env(INSIDE, "1")
        .env("XDG_SESSION_TYPE", "wayland")
        .status()
        .unwrap()
        .success();
    assert!(passed);
    let clipboard = app::atom(&app.conn, "CLIPBOARD");
    let owner = app.conn.get_selection_owner(clipboard).unwrap();
    assert_eq!(owner.reply().unwrap().owner, app.windows[0]);
    app.settle();
    assert_eq!(app.meanings(), [""; 0]);
}

#[test]
fn a_focused_app_that_hangs_blocks_nothing_for_long() {
    let Some(_desktop) = desktop("a_focused_app_that_hangs_blocks_nothing_for_long") else {
        return;
    };
    // It owns what was highlighted last.
    let app = App::start("test-app");
    app.state().silent = true;
    let started = Instant::now();
    assert_eq!(
        clipt9n::platform::current().read_selection(),
        SelectionRead::Unavailable
    );
    assert!(started.elapsed() < NOT_LONG, "{:?}", started.elapsed());
}

#[test]
fn a_copy_of_another_app_during_the_check_is_kept() {
    let Some(_desktop) = desktop("a_copy_of_another_app_during_the_check_is_kept") else {
        return;
    };
    let app = App::start("test-app");
    let other = App::start("other-app");
    other.own_clipboard(text("mine"));
    app.focus(0);
    app.select(0, 0, "Guten Morgen");
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    let picture = vec![("image/png", vec![1, 2, 3])];
    for newer in [text("newer"), picture] {
        app.state().pressed.clear();
        let checked = std::thread::scope(|scope| {
            scope.spawn(|| {
                until("the check copies", || app.meanings() == ["ctrl+c"]);
                app.settle();
                other.own_clipboard(newer.clone());
            });
            // Long enough for that.
            let delay = Duration::from_millis(1_500);
            io.check_selection(&snapshot.target, &snapshot.selected_text, delay)
        });
        assert_eq!(checked.selection, SelectionCheck::ClipboardChanged);
        let clipboard = app::atom(&other.conn, "CLIPBOARD");
        let owner = other.conn.get_selection_owner(clipboard).unwrap();
        assert_eq!(owner.reply().unwrap().owner, other.windows[0]);
        assert_eq!(other.state().clipboard, newer);
        other.own_clipboard(text("mine"));
    }

    // A clipboard manager takes over what was copied: that is no news.
    app.state().pressed.clear();
    let checked = std::thread::scope(|scope| {
        scope.spawn(|| {
            until("the check copies", || app.meanings() == ["ctrl+c"]);
            app.settle();
            other.own_clipboard(text("Guten Morgen"));
        });
        let delay = Duration::from_millis(1_500);
        io.check_selection(&snapshot.target, &snapshot.selected_text, delay)
    });
    assert_eq!(checked.selection, SelectionCheck::Same);
    assert_eq!(clipboard_text().as_deref(), Some("mine"));
}

/// A shortcut like clipt9n's own: Ctrl+Shift+Y, grabbed while it is down.
fn grab_shortcut(conn: &RustConnection) {
    let root = conn.setup().roots[0].root;
    conn.grab_key(
        false,
        root,
        ModMask::CONTROL | ModMask::SHIFT,
        KEY_Y,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
    )
    .unwrap()
    .check()
    .unwrap();
}

#[test]
fn a_shortcut_that_is_still_held_is_waited_for() {
    let Some(_desktop) = desktop("a_shortcut_that_is_still_held_is_waited_for") else {
        return;
    };
    let app = App::start("test-app");
    app.own_clipboard(text("mine"));
    let mut io = system();
    let keyboard = connect();
    grab_shortcut(&keyboard);
    for code in [CTRL, SHIFT, KEY_Y] {
        key(&keyboard, KEY_PRESS_EVENT, code);
    }
    assert!(!clipt9n::platform::current().keys_released());

    // Held on: no keystroke, no change.
    assert!(matches!(
        capture(&mut io, CapturePurpose::Replace),
        Err(TranslateError::KeysHeld)
    ));
    assert_eq!(clipboard_text().as_deref(), Some("mine"));

    // Let go while the capture waits.
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        for code in [KEY_Y, SHIFT, CTRL] {
            key(&keyboard, KEY_RELEASE_EVENT, code);
        }
    });
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    letting_go.join().unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    app.settle();
    assert_eq!(app.meanings(), ["ctrl+c"]);
}

#[test]
fn a_key_that_gets_stuck_is_given_up_on_at_the_second_try() {
    let Some(_desktop) = desktop("a_key_that_gets_stuck_is_given_up_on_at_the_second_try") else {
        return;
    };
    let app = App::start("test-app");
    let mut io = system();
    let keyboard = connect();
    let mut works = || match capture(&mut io, CapturePurpose::Replace) {
        Ok(snapshot) => {
            assert_eq!(snapshot.selected_text, "Guten Morgen");
            true
        }
        Err(TranslateError::KeysHeld) => false,
        Err(error) => panic!("{error}"),
    };
    key(&keyboard, KEY_PRESS_EVENT, F9);
    assert!(!works(), "the user may just be slow");
    assert!(works());
    assert!(clipt9n::platform::current().keys_released());
    assert!(works());

    // It comes up after all, and counts like any other key again.
    key(&keyboard, KEY_RELEASE_EVENT, F9);
    assert!(works());
    key(&keyboard, KEY_PRESS_EVENT, F9);
    assert!(!works());
    key(&keyboard, KEY_RELEASE_EVENT, F9);
    assert!(works());
    key(&keyboard, KEY_PRESS_EVENT, F9);
    assert!(!works(), "it was up in between");
    key(&keyboard, KEY_RELEASE_EVENT, F9);

    // A modifier would change what Ctrl+C means, stuck or not.
    key(&keyboard, KEY_PRESS_EVENT, SHIFT);
    for _ in 0..3 {
        assert!(!works());
    }
    key(&keyboard, KEY_RELEASE_EVENT, SHIFT);
    assert!(works());
    app.settle();
    let meanings = app.meanings();
    assert!(
        meanings.iter().all(|key| key == "ctrl+c" || key == "Uffc6"),
        "{meanings:?}"
    );
}

/// The user has a shortcut on K, and others on C and V with some of the same
/// modifiers. As long as one of those is down, a synthetic `Ctrl+C` would
/// set off another shortcut, and its action would send the text elsewhere.
#[test]
fn a_held_shortcut_never_sets_off_another_one() {
    let Some(_desktop) = desktop("a_held_shortcut_never_sets_off_another_one") else {
        return;
    };
    let shortcuts = connect();
    let root = shortcuts.setup().roots[0].root;
    let (control, alt, shift) = (ModMask::CONTROL, ModMask::M1, ModMask::SHIFT);
    for mods in [
        control | alt | shift,
        control | alt,
        control | shift,
        alt | shift,
        alt,
        shift,
    ] {
        for code in [KEY_K, KEY_C, KEY_V] {
            let (now, all) = (GrabMode::ASYNC, false);
            let grab = shortcuts.grab_key(all, root, mods, code, now, now);
            grab.unwrap().check().unwrap();
        }
    }
    let set_off = || {
        let _ = shortcuts.get_input_focus().unwrap().reply();
        let mut others = Vec::new();
        while let Some(event) = shortcuts.poll_for_event().unwrap() {
            match event {
                Event::KeyPress(key) if key.detail != KEY_K => others.push(key.detail),
                _ => {}
            }
        }
        others
    };

    let app = App::start("test-app");
    let keyboard = connect();
    let hold = |release: [u8; 4], time: u64| {
        for code in [CTRL, ALT, SHIFT, KEY_K] {
            key(&keyboard, KEY_PRESS_EVENT, code);
        }
        let keyboard = &keyboard;
        move || {
            std::thread::sleep(Duration::from_millis(time));
            for code in release {
                key(keyboard, KEY_RELEASE_EVENT, code);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };
    for release in [
        [KEY_K, SHIFT, ALT, CTRL],
        [CTRL, ALT, SHIFT, KEY_K],
        [SHIFT, CTRL, KEY_K, ALT],
        [ALT, KEY_K, CTRL, SHIFT],
    ] {
        for time in [50, 200, 1_000, 2_000] {
            let what = format!("released {release:?} after {time} ms");
            let mut io = system();
            app.own_clipboard(text("mine"));
            let captured = std::thread::scope(|scope| {
                scope.spawn(hold(release, time));
                capture(&mut io, CapturePurpose::Replace)
            });
            app.settle();
            assert_eq!(set_off(), [0; 0], "copying, {what}");
            let copies = match captured {
                Ok(_) => 1,
                Err(TranslateError::KeysHeld) => 0,
                Err(error) => panic!("{error}, {what}"),
            };
            assert_eq!(app.meanings(), vec!["ctrl+c"; copies], "{what}");
            assert_eq!(clipboard_text().as_deref(), Some("mine"), "{what}");
            assert_eq!(copies == 0, time > 1_500, "it gives up in the end: {what}");

            // The next one is pressed just before the result is pasted.
            let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
            app.settle();
            let copies = app.meanings().len();
            let (target, source) = (&snapshot.target, &snapshot.selected_text);
            let pasted = std::thread::scope(|scope| {
                scope.spawn(hold(release, time));
                io.paste_if_target_current(target, source, None).unwrap()
            });
            app.settle();
            assert_eq!(set_off(), [0; 0], "pasting, {what}");
            assert_eq!(pasted, PasteDisposition::TargetChanged, "{what}");
            assert_eq!(app.meanings().len(), copies, "nothing was sent, {what}");
            app.state().pressed.clear();
        }
    }
}

/// The same for another shortcut on the letter K itself: the held key
/// repeats, and without Shift it is that one.
#[test]
fn the_rest_of_a_held_shortcut_is_not_another_one() {
    let Some(_desktop) = desktop("the_rest_of_a_held_shortcut_is_not_another_one") else {
        return;
    };
    let on_k = |modifiers| HotKey::new(Some(modifiers), Code::KeyK);
    let control_alt = Modifiers::CONTROL | Modifiers::ALT;
    let (long, short) = (on_k(control_alt | Modifiers::SHIFT), on_k(control_alt));
    let shortcuts = Shortcuts::register(&[on_k(Modifiers::CONTROL), long, short]);
    let keyboard = connect();
    let press = |codes: &[u8], event: u8| {
        for code in codes {
            key(&keyboard, event, *code);
        }
    };
    let mut held = HeldShortcut::default();
    // What the system reports as pressed, and what the app makes of it.
    let mut pressed = || {
        // It is looked for every 50 ms.
        std::thread::sleep(Duration::from_millis(300));
        let (mut all, mut new) = (Vec::new(), Vec::new());
        for reported in shortcuts.reported.try_iter() {
            let id = reported.event.id;
            if reported.event.state == HotKeyState::Released {
                held.released(id);
                continue;
            }
            all.push(id);
            new.extend(held.is_new_press(reported).then_some(id));
        }
        (all, new)
    };
    for _ in 0..3 {
        press(&[CTRL, ALT, SHIFT, KEY_K], KEY_PRESS_EVENT);
        // Until the key repeats.
        std::thread::sleep(Duration::from_millis(1_000));
        press(&[SHIFT], KEY_RELEASE_EVENT);
        std::thread::sleep(Duration::from_millis(200));
        press(&[KEY_K], KEY_RELEASE_EVENT);
        let (long, short) = (long.id(), short.id());
        assert_eq!(pressed(), (vec![long, short], vec![long]));
        // Pressed for real, right after that.
        press(&[KEY_K], KEY_PRESS_EVENT);
        press(&[KEY_K, ALT, CTRL], KEY_RELEASE_EVENT);
        assert_eq!(pressed(), (vec![short], vec![short]));
    }
    shortcuts.give_up(&keyboard, KEY_K);
}

/// Whatever the user has a shortcut on, the app's own `Ctrl+C` is not one of
/// their key presses.
#[test]
fn a_shortcut_on_the_copy_keys_is_known_as_our_own() {
    let Some(_desktop) = desktop("a_shortcut_on_the_copy_keys_is_known_as_our_own") else {
        return;
    };
    let app = App::start("test-app");
    app.own_clipboard(text("mine"));
    let copy = HotKey::new(Some(Modifiers::CONTROL), Code::KeyC);
    let other = HotKey::new(Some(Modifiers::CONTROL), Code::KeyK);
    let shortcuts = Shortcuts::register(&[copy, other]);
    let next = || shortcuts.next();

    // The shortcut takes the keystroke, so the app doesn't get it.
    assert!(capture(&mut system(), CapturePurpose::Replace).is_err());
    // The user is quick, but not on these keys.
    let keyboard = connect();
    let press = |letter: u8| {
        for (event, code) in [
            (KEY_PRESS_EVENT, CTRL),
            (KEY_PRESS_EVENT, letter),
            (KEY_RELEASE_EVENT, letter),
            (KEY_RELEASE_EVENT, CTRL),
        ] {
            key(&keyboard, event, code);
        }
    };
    press(KEY_K);
    assert_eq!(next(), (copy.id(), true));
    assert_eq!(next(), (other.id(), false));
    assert_eq!(app.meanings(), [""; 0]);

    // The same keys, pressed by the user.
    std::thread::sleep(Duration::from_millis(600));
    press(KEY_C);
    assert_eq!(next(), (copy.id(), false));

    shortcuts.give_up(&keyboard, KEY_C);
    assert!(capture(&mut system(), CapturePurpose::Replace).is_ok());
}

#[test]
fn a_shortcut_that_is_held_too_long_again_and_again_is_not_stuck() {
    let Some(_desktop) = desktop("a_shortcut_that_is_held_too_long_again_and_again_is_not_stuck")
    else {
        return;
    };
    let app = App::start("test-app");
    let shortcut = HotKey::new(Some(Modifiers::CONTROL), Code::KeyK);
    let shortcuts = Shortcuts::register(&[shortcut]);
    let keyboard = connect();
    // Like the app, it sees at the start that no key is down.
    let mut io = system();
    // Press it, and let go of each key after that many milliseconds.
    let mut press = |ctrl_for: u64, letter_for: u64| {
        std::thread::scope(|scope| {
            key(&keyboard, KEY_PRESS_EVENT, CTRL);
            key(&keyboard, KEY_PRESS_EVENT, KEY_K);
            for (code, held_for) in [(CTRL, ctrl_for), (KEY_K, letter_for)] {
                let keyboard = &keyboard;
                scope.spawn(move || {
                    std::thread::sleep(Duration::from_millis(held_for));
                    key(keyboard, KEY_RELEASE_EVENT, code);
                });
            }
            assert_eq!(shortcuts.next().0, shortcut.id());
            capture(&mut io, CapturePurpose::Replace)
        })
    };
    for (ctrl_for, letter_for) in [(2200, 2200), (50, 2000)] {
        for time in 1..=2 {
            let slow = press(ctrl_for, letter_for);
            assert!(matches!(slow, Err(TranslateError::KeysHeld)), "{time}");
            // The library looks for the event of the release every 50 ms.
            std::thread::sleep(Duration::from_millis(500));
        }
        let selected = press(50, 200).expect("held no longer than usual");
        assert_eq!(selected.selected_text, "Guten Morgen");
        std::thread::sleep(Duration::from_millis(500));
    }
    app.settle();
    assert_eq!(app.meanings(), ["ctrl+c"; 2]);
    shortcuts.give_up(&keyboard, KEY_K);
}

#[test]
fn a_window_switch_while_alt_is_held_sends_no_key_anywhere() {
    let Some(_desktop) = desktop("a_window_switch_while_alt_is_held_sends_no_key_anywhere") else {
        return;
    };
    let app = App::start("test-app");
    let mut io = system();
    let snapshot = capture(&mut io, CapturePurpose::Replace).unwrap();
    app.select(1, 0, "Guten Morgen");
    app.settle();
    app.state().pressed.clear();

    // Alt+Tab: the other window gets the focus as Alt goes up.
    let keyboard = connect();
    key(&keyboard, KEY_PRESS_EVENT, ALT);
    let check = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(100));
            app.focus(1);
            key(&keyboard, KEY_RELEASE_EVENT, ALT);
        });
        io.check_selection(&snapshot.target, &snapshot.selected_text, COPY_DELAY)
            .selection
    });
    assert_eq!(check, SelectionCheck::Different);
    assert_eq!(
        io.paste_if_target_current(&snapshot.target, &snapshot.selected_text, None)
            .unwrap(),
        PasteDisposition::TargetChanged
    );

    // Alt goes down again after the check: the paste doesn't wait for it.
    app.focus(0);
    key(&keyboard, KEY_PRESS_EVENT, ALT);
    assert_eq!(
        io.paste_if_target_current(&snapshot.target, &snapshot.selected_text, None)
            .unwrap(),
        PasteDisposition::TargetChanged
    );
    key(&keyboard, KEY_RELEASE_EVENT, ALT);
    app.settle();
    assert_eq!(app.meanings(), [""; 0]);
}

#[test]
fn a_terminal_that_gets_the_focus_during_the_capture_gets_no_key() {
    let Some(_desktop) = desktop("a_terminal_that_gets_the_focus_during_the_capture_gets_no_key")
    else {
        return;
    };
    let terminal = App::start("xterm");
    let editor = App::start("code");
    let app = App::start("test-app");
    app.own_clipboard(text("mine"));
    let keyboard = connect();
    for (other, copies) in [(&terminal, 0), (&editor, 1)] {
        for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
            app.focus(0);
            app.settle();
            app.state().pressed.clear();
            other.state().pressed.clear();
            let mut io = system();
            // Alt+Tab right after the shortcut.
            key(&keyboard, KEY_PRESS_EVENT, ALT);
            let captured = std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(100));
                    other.focus(0);
                    key(&keyboard, KEY_RELEASE_EVENT, ALT);
                });
                capture(&mut io, purpose)
            });
            app.settle();
            other.settle();
            assert_eq!(app.meanings(), [""; 0]);
            assert_eq!(other.meanings(), vec!["ctrl+c"; copies]);
            if let Ok(snapshot) = captured {
                // The app that was copied from is the one that was judged.
                let check = io
                    .check_selection(&snapshot.target, &snapshot.selected_text, COPY_DELAY)
                    .selection;
                assert!(matches!(check, SelectionCheck::No(_)), "{check:?}");
            }
            other.settle();
            assert_eq!(other.meanings().len(), copies, "not copied from again");
        }
    }
}

#[test]
fn a_window_switch_while_the_shortcut_is_held_sends_no_key_anywhere() {
    let Some(_desktop) =
        desktop("a_window_switch_while_the_shortcut_is_held_sends_no_key_anywhere")
    else {
        return;
    };
    let terminal = App::start("xterm");
    let editor = App::start("code");
    let app = App::start("test-app");
    app.own_clipboard(text("mine"));
    let keyboard = connect();
    // The last one is another window of the same app.
    for (other, window) in [(&terminal, 0), (&editor, 0), (&app, 1)] {
        for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
            app.focus(0);
            app.settle();
            app.state().pressed.clear();
            other.state().pressed.clear();
            let mut io = system();
            key(&keyboard, KEY_PRESS_EVENT, CTRL);
            let captured = std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(1_000));
                    other.focus(window);
                    std::thread::sleep(Duration::from_millis(200));
                    key(&keyboard, KEY_RELEASE_EVENT, CTRL);
                });
                capture(&mut io, purpose)
            });
            assert!(matches!(captured, Err(TranslateError::NoSelectedText)));
            app.settle();
            other.settle();
            assert_eq!(app.meanings(), [""; 0]);
            assert_eq!(other.meanings(), [""; 0]);
            assert_eq!(clipboard_text().as_deref(), Some("mine"));
        }
    }
}

#[test]
fn without_a_focused_window_no_key_is_sent() {
    let Some(_desktop) = desktop("without_a_focused_window_no_key_is_sent") else {
        return;
    };
    let app = App::start("test-app");
    app.own_clipboard(text("mine"));
    let conn = connect();
    // Then the keys go to nobody, or to what is under the pointer.
    for focus in [InputFocus::NONE, InputFocus::POINTER_ROOT] {
        conn.set_input_focus(InputFocus::NONE, u32::from(focus), CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
        assert!(matches!(
            capture(&mut system(), CapturePurpose::Replace),
            Err(TranslateError::NoSelectedText)
        ));
        app.settle();
        assert_eq!(app.meanings(), [""; 0]);
        assert_eq!(clipboard_text().as_deref(), Some("mine"));
    }
}

#[test]
fn every_keystroke_reaches_the_window_that_was_checked() {
    let Some(_desktop) = desktop("every_keystroke_reaches_the_window_that_was_checked") else {
        return;
    };
    let app = App::start("test-app");
    let platform = clipt9n::platform::current();
    let target = platform.active_destination_identity().unwrap();
    let stop = AtomicBool::new(false);
    let mut sent = 0;
    let mut refused = 0;
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut window = 1;
            while !stop.load(Ordering::Relaxed) {
                app.try_focus(window);
                window = 1 - window;
                std::thread::sleep(Duration::from_micros(700));
            }
        });
        while sent < 200 {
            match platform.send_chord(Chord::Paste, Some(&target)).unwrap() {
                ChordResult::Sent => sent += 1,
                ChordResult::FocusChanged => refused += 1,
                ChordResult::KeysHeld => panic!("no key is held"),
            }
        }
        stop.store(true, Ordering::Relaxed);
    });
    println!("X11: {sent} pastes sent, {refused} refused");
    assert!(refused > 0, "the focus moved");
    until("every paste arrives", || app.state().pressed.len() >= sent);
    app.settle();
    let state = app.state();
    assert_eq!(state.pressed.len(), sent);
    let astray = state.pressed.iter().filter(|p| p.window != 0).count();
    assert_eq!(
        astray, 0,
        "{astray} of {sent} pastes reached the other window"
    );
}

struct Layouts {
    layouts: &'static str,
    variants: &'static str,
    options: &'static str,
    /// Set as `xorg.conf.d` does, not as `setxkbmap` at login does.
    only_physical: bool,
    active: u8,
    /// What keys 54 and 55 type, to be sure that the layout is in use.
    here: [u32; 2],
    /// The keys expected for copy and paste.
    keys: [u8; 2],
    /// What the app reads. Without the letter on any layout, that is the
    /// letter at its usual position.
    meanings: [&'static str; 2],
}

#[test]
fn the_right_keys_are_pressed_in_every_layout() {
    let Some(_desktop) = desktop("the_right_keys_are_pressed_in_every_layout") else {
        return;
    };
    const C: u32 = 'c' as u32;
    const V: u32 = 'v' as u32;
    const LATIN: [&str; 2] = ["ctrl+c", "ctrl+v"];
    let usual = Layouts {
        layouts: "us",
        variants: "",
        options: "",
        only_physical: false,
        active: 0,
        here: [C, V],
        keys: [KEY_C, KEY_V],
        meanings: LATIN,
    };
    let rows = [
        Layouts {
            layouts: "us,tr",
            variants: ",f",
            ..usual
        },
        Layouts {
            layouts: "us,tr",
            variants: ",f",
            active: 1,
            here: [V, C],
            keys: [55, 54],
            ..usual
        },
        Layouts {
            layouts: "de,de",
            variants: ",neo",
            ..usual
        },
        Layouts {
            layouts: "de,de",
            variants: ",neo",
            active: 1,
            here: [0xe4, 'p' as u32],
            keys: [27, 25],
            ..usual
        },
        Layouts {
            layouts: "us,us",
            variants: ",dvorak",
            ..usual
        },
        Layouts {
            layouts: "us,us",
            variants: ",dvorak",
            active: 1,
            here: ['j' as u32, 'k' as u32],
            keys: [31, 60],
            ..usual
        },
        Layouts {
            layouts: "us,ru",
            variants: ",",
            ..usual
        },
        // Russian types "es" and "em" there.
        Layouts {
            layouts: "us,ru",
            variants: ",",
            active: 1,
            here: [0x6d3, 0x6cd],
            ..usual
        },
        Layouts {
            layouts: "us,ru",
            variants: "dvorak,",
            here: ['j' as u32, 'k' as u32],
            keys: [31, 60],
            ..usual
        },
        Layouts {
            layouts: "us,ru",
            variants: "dvorak,",
            active: 1,
            here: [0x6d3, 0x6cd],
            keys: [31, 60],
            ..usual
        },
        Layouts {
            layouts: "ru",
            here: [0x6d3, 0x6cd],
            meanings: ["ctrl+U6d3", "ctrl+U6cd"],
            ..usual
        },
        Layouts {
            options: "ctrl:swapcaps",
            ..usual
        },
        // The left Ctrl key is something else there.
        Layouts {
            options: "ctrl:lctrl_meta",
            ..usual
        },
        Layouts {
            layouts: "us,ru",
            variants: ",",
            options: "grp:lctrl_toggle",
            active: 1,
            here: [0x6d3, 0x6cd],
            ..usual
        },
        // The keyboard of synthetic keys still has the us layout.
        Layouts {
            layouts: "tr",
            variants: "f",
            only_physical: true,
            here: [V, C],
            ..usual
        },
        Layouts {
            options: "ctrl:swapcaps",
            only_physical: true,
            ..usual
        },
    ];
    let conn = connect();
    let platform = clipt9n::platform::current();
    for row in &rows {
        let name = format!(
            "{} ({}) {}, layout {}{}",
            row.layouts,
            row.variants,
            row.options,
            row.active,
            if row.only_physical {
                ", physical keyboard only"
            } else {
                ""
            }
        );
        for (nth, chord) in [Chord::Copy, Chord::Paste].into_iter().enumerate() {
            set_layouts(
                &conn,
                row.layouts,
                row.variants,
                row.options,
                row.only_physical,
                row.active,
            );
            let app = App::start("test-app");
            app.own_clipboard(text("pasted"));
            assert_eq!(locked_layout(&conn), row.active, "{name}: not active");
            let symbols = Symbols::read(&conn);
            let active = usize::from(row.active);
            let here = [KEY_C, KEY_V].map(|code| symbols.unshifted(code, active));
            assert_eq!(here, row.here, "{name}: this layout is not in use");
            let swapped = row.options == "ctrl:swapcaps";
            assert_eq!(symbols.unshifted(CTRL, active) == 0xffe5, swapped, "{name}");

            let target = platform.active_destination_identity().unwrap();
            assert_eq!(
                platform.send_chord(chord, Some(&target)).unwrap(),
                ChordResult::Sent,
                "{name}"
            );
            until("the key arrives", || !app.state().pressed.is_empty());
            app.settle();
            let pressed = app.state().pressed.clone();
            assert_eq!(pressed.len(), 1, "{name}: {pressed:?}");
            assert_eq!(pressed[0].meaning, row.meanings[nth], "{name}");
            assert_eq!(pressed[0].code, row.keys[nth], "{name}");
            assert_eq!(locked_layout(&conn), row.active, "{name}: layout changed");
            assert_server_is_free();
        }
        println!("X11: layout ok: {name}");
    }
    set_layouts(&conn, "us", "", "", false, 0);
}

#[test]
fn a_layout_without_the_letters_gets_no_other_shortcut() {
    let Some(_desktop) = desktop("a_layout_without_the_letters_gets_no_other_shortcut") else {
        return;
    };
    let conn = connect();
    // It types "m" and "n" there.
    set_layouts(&conn, "in", "iipa", "", false, 0);
    let app = App::start("test-app");
    let platform = clipt9n::platform::current();
    let target = platform.active_destination_identity().unwrap();
    for chord in [Chord::Copy, Chord::Paste] {
        assert!(matches!(
            platform.send_chord(chord, Some(&target)),
            Err(TranslateError::SelectionUnsupported(_))
        ));
    }
    app.settle();
    assert_eq!(app.meanings(), [""; 0]);
    set_layouts(&conn, "us", "", "", false, 0);
}

#[test]
fn a_keyboard_without_ctrl_gets_no_key_and_frees_the_server() {
    let Some(_desktop) = desktop("a_keyboard_without_ctrl_gets_no_key_and_frees_the_server") else {
        return;
    };
    let conn = connect();
    set_layouts(&conn, "us,ru", ",", "", false, 1);
    let app = App::start("test-app");
    app.own_clipboard(text("mine"));
    // Take the symbol from both Ctrl keys.
    for control in [CTRL, RIGHT_CTRL] {
        let per_key = conn
            .get_keyboard_mapping(control, 1)
            .unwrap()
            .reply()
            .unwrap()
            .keysyms_per_keycode;
        let nothing = vec![NONE; usize::from(per_key)];
        conn.change_keyboard_mapping(1, control, per_key, &nothing)
            .unwrap()
            .check()
            .unwrap();
    }
    let mut io = system();
    let error = capture(&mut io, CapturePurpose::Replace).unwrap_err();
    assert!(error.to_string().contains("no keys for Ctrl+C"), "{error}");
    assert_server_is_free();
    app.settle();
    assert_eq!(app.meanings(), [""; 0]);
    assert_eq!(app.text(0, 0), "Guten Morgen", "nothing typed over it");
    assert_eq!(clipboard_text().as_deref(), Some("mine"));
    set_layouts(&conn, "us", "", "", false, 0);
}

#[test]
fn a_latched_modifier_counts_as_held() {
    let Some(_desktop) = desktop("a_latched_modifier_counts_as_held") else {
        return;
    };
    let app = App::start("test-app");
    let conn = connect();
    let lock = |mods: ModMask| {
        let every = ModMask::from(0xffu16);
        let none = ModMask::from(0u16);
        conn.xkb_latch_lock_state(
            xkb::ID::USE_CORE_KBD.into(),
            every,
            mods,
            false,
            xkb::Group::M1,
            none,
            false,
            0,
        )
        .unwrap()
        .check()
        .unwrap();
    };
    let platform = clipt9n::platform::current();
    lock(ModMask::SHIFT);
    let sent = platform.send_chord(Chord::Copy, None);
    assert_eq!(sent.unwrap(), ChordResult::KeysHeld);
    // Caps Lock and Num Lock are none of its business.
    lock(ModMask::LOCK | ModMask::M2);
    let sent = platform.send_chord(Chord::Copy, None);
    lock(ModMask::from(0u16));
    assert_eq!(sent.unwrap(), ChordResult::Sent);
    until("the key arrives", || !app.state().pressed.is_empty());
    assert_eq!(app.meanings(), ["ctrl+c"]);
}

/// The window manager says what its panels leave free.
#[test]
fn the_work_area_comes_from_the_window_manager() {
    let Some(_desktop) = desktop("the_work_area_comes_from_the_window_manager") else {
        return;
    };
    let conn = connect();
    let root = conn.setup().roots[0].root;
    let atom = |name: &[u8]| conn.intern_atom(false, name).unwrap().reply().unwrap().atom;
    let (area, current) = (atom(b"_NET_WORKAREA"), atom(b"_NET_CURRENT_DESKTOP"));
    let set = |property, numbers: &[u32]| {
        let (mode, kind) = (PropMode::REPLACE, AtomEnum::CARDINAL);
        let set = conn.change_property32(mode, root, property, kind, numbers);
        set.unwrap().check().unwrap();
    };
    let named = || clipt9n::platform::current().desktop_work_area();
    set(area, &[0, 0, 1280, 760, 0, 30, 1280, 770]);
    assert_eq!(named(), Some([0, 0, 1280, 760]));
    set(current, &[1]);
    assert_eq!(named(), Some([0, 30, 1280, 800]));
    for property in [area, current] {
        conn.delete_property(root, property)
            .unwrap()
            .check()
            .unwrap();
    }
    assert_eq!(named(), None);
}
