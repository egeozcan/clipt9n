//! Reading text from a real X11 screen: a window with a picture whose text is
//! known, `maim` with a pointer that drags over it, and Tesseract.
//!
//! These tests move the pointer and press keys, so they only run with
//! `CLIPT9N_DESKTOP_TESTS=1`, on a display of their own:
//!
//! ```sh
//! CLIPT9N_DESKTOP_TESTS=1 xvfb-run -a -s "-screen 0 1280x800x24 -noreset" \
//!     cargo test --test screen_text_x11 -- --nocapture
//! ```
//!
//! Needs `maim`, `openbox`, and `tesseract` with eng, deu, tur and jpn. Each
//! test prints `X11: RAN` or `X11: SKIPPED`.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use clipt9n::platform::front::OurWindow;
use clipt9n::platform::screen::TextEngine;
use clipt9n::screen_text::picture::crop;
use clipt9n::screen_text::read::{read, Watch};
use clipt9n::screen_text::{
    Area, Grey, ReadControl, ReadRequest, Rgb, ScreenReader, ScreenText, ScreenTextError,
    SystemScreenReader,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::EventLoopExtPumpEvents as _;
use winit::platform::x11::EventLoopBuilderExtX11 as _;
use winit::window::{WindowAttributes, WindowId};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_FROM_PARENT, CURRENT_TIME, NONE};

const ESC: u32 = 0xff1b;
const LETTER_T: u32 = 0x74;
/// Longer than anything here takes, also on a busy computer.
const LONG: Duration = Duration::from_secs(120);
/// A selection that nobody ends counts as cancelled after two minutes.
const UNATTENDED: Duration = Duration::from_secs(110);

fn runs(test: &str) -> bool {
    if std::env::var("CLIPT9N_DESKTOP_TESTS").as_deref() != Ok("1") {
        println!("X11: SKIPPED {test}, CLIPT9N_DESKTOP_TESTS is not 1");
        return false;
    }
    println!("X11: RAN {test}");
    true
}

/// There is one pointer and one keyboard.
struct Screen {
    conn: RustConnection,
    root: Window,
    depth: u8,
    _alone: MutexGuard<'static, ()>,
}

fn screen(test: &str) -> Option<Screen> {
    static ONE: Mutex<()> = Mutex::new(());
    if !runs(test) {
        return None;
    }
    let alone = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let (conn, number) = x11rb::connect(None).expect("an X server");
    let root = &conn.setup().roots[number];
    let (root, depth) = (root.root, root.root_depth);
    Some(Screen {
        conn,
        root,
        depth,
        _alone: alone,
    })
}

impl Screen {
    /// A window with `picture`, 40 pixels of its background around it.
    fn show(&self, picture: &Grey) -> Shown {
        const AROUND: usize = 40;
        const AT: i16 = 60;
        let conn = &self.conn;
        let (w, h) = (picture.w as u16, picture.h as u16);
        let page = u32::from(*picture.px.last().unwrap());
        let window = conn.generate_id().unwrap();
        let around = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(page * 0x01_01_01);
        conn.create_window(
            COPY_FROM_PARENT as u8,
            window,
            self.root,
            AT,
            AT,
            w + 2 * AROUND as u16,
            h + 2 * AROUND as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &around,
        )
        .unwrap();
        // An inner window keeps its picture without anybody repainting it.
        let pixmap = conn.generate_id().unwrap();
        conn.create_pixmap(self.depth, pixmap, self.root, w, h)
            .unwrap();
        let gc = conn.generate_id().unwrap();
        conn.create_gc(gc, pixmap, &CreateGCAux::new()).unwrap();
        for (y, row) in picture.px.chunks_exact(picture.w).enumerate() {
            let row: Vec<u8> = row.iter().flat_map(|&g| [g, g, g, 0]).collect();
            conn.put_image(
                ImageFormat::Z_PIXMAP,
                pixmap,
                gc,
                w,
                1,
                0,
                y as i16,
                0,
                self.depth,
                &row,
            )
            .unwrap();
        }
        let inner = conn.generate_id().unwrap();
        conn.create_window(
            COPY_FROM_PARENT as u8,
            inner,
            window,
            AROUND as i16,
            AROUND as i16,
            w,
            h,
            0,
            WindowClass::INPUT_OUTPUT,
            COPY_FROM_PARENT,
            &CreateWindowAux::new().background_pixmap(pixmap),
        )
        .unwrap();
        conn.map_subwindows(window).unwrap();
        conn.map_window(window).unwrap();
        conn.sync().unwrap();
        let left = AT + AROUND as i16;
        Shown {
            window,
            from: (left - 4, left - 4),
            to: (left + w as i16 + 4, left + h as i16 + 4),
        }
    }

    fn event(&self, kind: u8, detail: u8, (x, y): (i16, i16)) {
        self.conn
            .xtest_fake_input(kind, detail, CURRENT_TIME, NONE, x, y, 0)
            .unwrap()
            .check()
            .unwrap();
        // The tool looks at the pointer once per frame.
        std::thread::sleep(Duration::from_millis(80));
    }

    fn drag(&self, (x0, y0): (i16, i16), (x1, y1): (i16, i16)) {
        self.event(MOTION_NOTIFY_EVENT, 0, (x0, y0));
        self.event(BUTTON_PRESS_EVENT, 1, (0, 0));
        let half = ((x0 + x1) / 2, (y0 + y1) / 2);
        self.event(MOTION_NOTIFY_EVENT, 0, half);
        self.event(MOTION_NOTIFY_EVENT, 0, (x1, y1));
        self.event(BUTTON_RELEASE_EVENT, 1, (0, 0));
    }

    fn keycode(&self, symbol: u32) -> u8 {
        let setup = self.conn.setup();
        let count = setup.max_keycode - setup.min_keycode + 1;
        let map = self
            .conn
            .get_keyboard_mapping(setup.min_keycode, count)
            .unwrap()
            .reply()
            .unwrap();
        let per_key = usize::from(map.keysyms_per_keycode);
        let place = map
            .keysyms
            .chunks(per_key)
            .position(|symbols| symbols.contains(&symbol))
            .expect("a key with this symbol");
        setup.min_keycode + place as u8
    }

    /// The tool has the pointer: the user can drag now.
    fn wait_for_selection(&self) {
        let start = Instant::now();
        loop {
            let grab = self
                .conn
                .grab_pointer(
                    false,
                    self.root,
                    EventMask::NO_EVENT,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    NONE,
                    NONE,
                    CURRENT_TIME,
                )
                .unwrap()
                .reply()
                .unwrap();
            if grab.status == GrabStatus::ALREADY_GRABBED {
                // It asks for the keyboard next.
                std::thread::sleep(Duration::from_millis(300));
                return;
            }
            self.conn.ungrab_pointer(CURRENT_TIME).unwrap();
            self.conn.sync().unwrap();
            assert!(start.elapsed() < LONG, "no selection on the screen");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A window manager for one test. Without one, nobody says which window is in
/// front.
struct WindowManager(std::process::Child);

impl WindowManager {
    fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let ready = folder.path().join("ready");
        let openbox = Command::new("openbox")
            .args(["--sm-disable", "--startup"])
            .arg(format!("touch {}", ready.display()))
            .spawn();
        let openbox = Self(openbox.expect("openbox is installed"));
        // A window that is shown before that doesn't get the focus.
        let start = Instant::now();
        while !ready.exists() {
            assert!(start.elapsed() < LONG, "openbox doesn't start");
            std::thread::sleep(Duration::from_millis(20));
        }
        openbox
    }
}

impl Drop for WindowManager {
    fn drop(&mut self) {
        // It tidies up when it is asked to end.
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}

/// A window of the kind that clipt9n has, and the keys that arrive in it.
#[derive(Default)]
struct WinitWindow {
    window: Option<winit::window::Window>,
    keys: usize,
}

impl ApplicationHandler for WinitWindow {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        let hidden = WindowAttributes::default().with_visible(false);
        self.window = Some(events.create_window(hidden).unwrap());
    }

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let WindowEvent::KeyboardInput {
            event,
            is_synthetic: false,
            ..
        } = event
        {
            self.keys += usize::from(event.state.is_pressed());
        }
    }
}

struct Shown {
    window: Window,
    from: (i16, i16),
    to: (i16, i16),
}

fn picture(name: &str) -> Grey {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/screen/pictures/{name}.png"));
    let grey = image::open(path).unwrap().into_luma8();
    Grey {
        w: grey.width() as usize,
        h: grey.height() as usize,
        px: grey.into_raw(),
    }
}

/// The sentences of a picture. The rest, such as the labels of its buttons,
/// is read a little differently whenever the area starts at another pixel.
fn sentences(name: &str) -> &'static [&'static str] {
    match name {
        "dialog" => &[
            "Do you want to save the changes you made to “Quarterly report.docx”?",
            "Your changes will be lost if you don’t save them. A recovery copy is kept for seven \
             days in the folder that you chose under Settings.",
            "Don't ask me again",
        ],
        "darkmail" => &[
            "Garage Holm",
            "Your car is ready",
            "The train to Lisbon leaves at seven in the evening from platform nine. Please be \
             there twenty minutes earlier with a valid passport.",
            "Show ticket",
        ],
        _ => panic!("no sentences for {name}"),
    }
}

fn assert_read(read: Read, name: &str) {
    let text = read.expect(name).text;
    for sentence in sentences(name) {
        assert!(text.contains(sentence), "{sentence} in {text}");
    }
}

fn request(from_shortcut: bool) -> ReadRequest {
    ReadRequest {
        preferred: vec!["en".into(), "de".into(), "tr".into()],
        scale: 1.0,
        from_shortcut,
        settle: Duration::ZERO,
    }
}

type Read = Result<ScreenText, ScreenTextError>;

/// Read, while `user` does something with the pointer or the keyboard.
fn reading(reader: &SystemScreenReader, from_shortcut: bool, user: impl FnOnce() + Send) -> Read {
    let control = ReadControl::new(Arc::new(AtomicBool::new(false)), || {});
    std::thread::scope(|scope| {
        scope.spawn(user);
        reader.read(&request(from_shortcut), &control)
    })
}

#[test]
fn dragging_over_a_window_gives_its_text() {
    let Some(screen) = screen("dragging_over_a_window_gives_its_text") else {
        return;
    };
    let reader = SystemScreenReader::new(|| true);
    for name in ["dialog", "darkmail"] {
        let shown = screen.show(&picture(name));
        let read = reading(&reader, false, || {
            screen.wait_for_selection();
            screen.drag(shown.from, shown.to);
        });
        assert_read(read, name);
        screen.conn.destroy_window(shown.window).unwrap();
        screen.conn.sync().unwrap();
    }
}

#[test]
fn an_area_without_text_says_so() {
    let Some(screen) = screen("an_area_without_text_says_so") else {
        return;
    };
    let shown = screen.show(&Grey::new(300, 200, 230));
    let read = reading(&SystemScreenReader::new(|| true), false, || {
        screen.wait_for_selection();
        screen.drag(shown.from, shown.to);
    });
    screen.conn.destroy_window(shown.window).unwrap();
    assert!(
        matches!(read, Err(ScreenTextError::NothingFound { .. })),
        "{read:?}"
    );
}

#[test]
fn a_click_without_a_drag_chooses_nothing() {
    let Some(screen) = screen("a_click_without_a_drag_chooses_nothing") else {
        return;
    };
    let shown = screen.show(&picture("dialog"));
    let clicked = |moved: i16| {
        reading(&SystemScreenReader::new(|| true), false, || {
            screen.wait_for_selection();
            let (x, y) = (shown.from.0 + 40, shown.from.1 + 40);
            screen.drag((x, y), (x + moved, y + moved));
        })
    };
    let read = [0, 1, 5].map(clicked);
    screen.conn.destroy_window(shown.window).unwrap();
    assert_eq!(read, [const { Err(ScreenTextError::Cancelled) }; 3]);
}

#[test]
fn esc_cancels() {
    let Some(screen) = screen("esc_cancels") else {
        return;
    };
    let esc = screen.keycode(ESC);
    let start = Instant::now();
    let read = reading(&SystemScreenReader::new(|| true), false, || {
        screen.wait_for_selection();
        screen.event(KEY_PRESS_EVENT, esc, (0, 0));
        screen.event(KEY_RELEASE_EVENT, esc, (0, 0));
    });
    assert_eq!(read, Err(ScreenTextError::Cancelled));
    assert!(start.elapsed() < UNATTENDED);
}

#[test]
fn a_key_that_isnt_esc_is_told_apart() {
    let Some(screen) = screen("a_key_that_isnt_esc_is_told_apart") else {
        return;
    };
    let reader = SystemScreenReader::new(|| true);
    for (symbol, expected) in [
        (LETTER_T, ScreenTextError::KeyPressed),
        (ESC, ScreenTextError::Cancelled),
    ] {
        let key = screen.keycode(symbol);
        let read = reading(&reader, false, || {
            screen.wait_for_selection();
            screen.event(KEY_PRESS_EVENT, key, (0, 0));
        });
        screen.event(KEY_RELEASE_EVENT, key, (0, 0));
        assert_eq!(read, Err(expected));
    }
}

/// Another command of the user ends a selection, and the next one works.
#[test]
fn a_cancelled_selection_makes_way_for_the_next() {
    let Some(screen) = screen("a_cancelled_selection_makes_way_for_the_next") else {
        return;
    };
    let reader = SystemScreenReader::new(|| true);
    let shown = screen.show(&picture("dialog"));
    let cancelled = Arc::new(AtomicBool::new(false));
    let control = ReadControl::new(Arc::clone(&cancelled), || {});
    std::thread::scope(|scope| {
        let first = scope.spawn({
            let reader = &reader;
            move || reader.read(&request(false), &control)
        });
        screen.wait_for_selection();
        cancelled.store(true, Ordering::Release);
        // Right away, while the first may still be on the screen.
        let second = reading(&reader, false, || {
            assert_eq!(first.join().unwrap(), Err(ScreenTextError::Cancelled));
            screen.wait_for_selection();
            screen.drag(shown.from, shown.to);
        });
        assert_read(second, "dialog");
    });
    screen.conn.destroy_window(shown.window).unwrap();
}

/// While the key of a global shortcut is down, the X server gives the keyboard
/// to nobody else. A tool that starts then never notices Esc.
#[test]
fn a_held_shortcut_does_not_disturb_the_selection() {
    fn keys_released() -> bool {
        let (conn, _) = x11rb::connect(None).unwrap();
        let keys = conn.query_keymap().unwrap().reply().unwrap().keys;
        keys.iter().all(|&k| k == 0)
    }
    let Some(screen) = screen("a_held_shortcut_does_not_disturb_the_selection") else {
        return;
    };
    let shown = screen.show(&picture("dialog"));
    let key = screen.keycode(LETTER_T);
    let grab = |conn: &RustConnection| {
        conn.grab_key(
            false,
            screen.root,
            ModMask::ANY,
            key,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )
        .unwrap()
        .check()
        .unwrap();
    };
    grab(&screen.conn);
    let reader = SystemScreenReader::new(keys_released);
    let hold = |time| {
        std::thread::sleep(time);
        screen.event(KEY_RELEASE_EVENT, key, (0, 0));
        screen.wait_for_selection();
    };

    // As long as a slow press.
    let esc = screen.keycode(ESC);
    let start = Instant::now();
    screen.event(KEY_PRESS_EVENT, key, (0, 0));
    let cancelled = reading(&reader, true, || {
        hold(Duration::from_millis(250));
        screen.event(KEY_PRESS_EVENT, esc, (0, 0));
        screen.event(KEY_RELEASE_EVENT, esc, (0, 0));
    });
    let took = start.elapsed();
    // Longer than it is waited for.
    screen.event(KEY_PRESS_EVENT, key, (0, 0));
    let read = reading(&reader, true, || {
        hold(Duration::from_secs(2));
        screen.drag(shown.from, shown.to);
    });

    screen
        .conn
        .ungrab_key(key, screen.root, ModMask::ANY)
        .unwrap();
    screen.conn.destroy_window(shown.window).unwrap();
    assert_eq!(cancelled, Err(ScreenTextError::Cancelled));
    assert!(took < UNATTENDED, "Esc wasn't noticed");
    assert_read(read, "dialog");
}

/// The programs are looked up in `PATH`, so this needs a process of its own.
/// The picker opens without the focus if the user has gone on elsewhere. Then
/// winit can be wrong about who has it, and wouldn't ask for it.
#[test]
fn our_window_gets_the_focus_only_when_the_user_wants_it() {
    let Some(screen) = screen("our_window_gets_the_focus_only_when_the_user_wants_it") else {
        return;
    };
    let _openbox = WindowManager::start();
    let mut events = EventLoop::builder().with_any_thread(true).build().unwrap();
    let mut app = WinitWindow::default();
    let mut wait_for = |app: &mut WinitWindow, what: &str, is: &dyn Fn(&WinitWindow) -> bool| {
        let start = Instant::now();
        while !is(app) {
            assert!(start.elapsed() < LONG, "{what}");
            events.pump_app_events(Some(Duration::from_millis(10)), app);
        }
    };
    wait_for(&mut app, "a window", &|app| app.window.is_some());
    let ours = OurWindow::of(app.window.as_ref().unwrap());
    let show = |app: &WinitWindow, visible| app.window.as_ref().unwrap().set_visible(visible);

    let users = screen.conn.generate_id().unwrap();
    let look = CreateWindowAux::new().event_mask(EventMask::KEY_PRESS);
    let (depth, class) = (COPY_FROM_PARENT as u8, WindowClass::INPUT_OUTPUT);
    let conn = &screen.conn;
    conn.create_window(
        depth,
        users,
        screen.root,
        0,
        0,
        300,
        200,
        0,
        class,
        COPY_FROM_PARENT,
        &look,
    )
    .unwrap();
    conn.map_window(users).unwrap();
    conn.sync().unwrap();
    let users_is_in_front = || clipt9n::platform::front::in_front() == Some(u64::from(users));
    let key = screen.keycode(LETTER_T);
    let press = || {
        screen.event(KEY_PRESS_EVENT, key, (0, 0));
        screen.event(KEY_RELEASE_EVENT, key, (0, 0));
    };
    wait_for(&mut app, "the user's window is in front", &|_| {
        users_is_in_front()
    });

    // As always: it takes the focus, and gives it back when it is hidden.
    show(&app, true);
    wait_for(&mut app, "ours opens in front", &|_| {
        ours.is_in_front() == Some(true)
    });
    show(&app, false);
    wait_for(&mut app, "the user's is in front again", &|_| {
        users_is_in_front()
    });

    // The user stays where they are, and types there.
    ours.wants_focus(false);
    show(&app, true);
    let start = Instant::now();
    wait_for(&mut app, "time goes by", &|_| {
        start.elapsed() > Duration::from_secs(1)
    });
    assert_eq!(ours.is_in_front(), Some(false));
    assert!(users_is_in_front());
    press();
    let typed = || matches!(conn.poll_for_event(), Ok(Some(Event::KeyPress(_))));
    wait_for(&mut app, "the key arrives in the user's window", &|_| {
        typed()
    });
    assert_eq!(app.keys, 0);
    println!(
        "X11: without the focus, winit says {}",
        app.window.as_ref().unwrap().has_focus()
    );

    // Then they ask for it.
    ours.take_focus();
    wait_for(&mut app, "ours is in front", &|_| {
        ours.is_in_front() == Some(true)
    });
    press();
    wait_for(&mut app, "the key arrives in ours", &|app| app.keys == 1);

    conn.destroy_window(users).unwrap();
    conn.sync().unwrap();
}

#[test]
fn missing_programs_are_named_before_anybody_drags() {
    const NAME: &str = "missing_programs_are_named_before_anybody_drags";
    if let Ok(what) = std::env::var("CLIPT9N_TEST_MISSING") {
        let control = ReadControl::new(Arc::new(AtomicBool::new(false)), || {});
        let read = SystemScreenReader::new(|| true).read(&request(false), &control);
        let missing = match read {
            Err(ScreenTextError::NoCaptureTool(install)) if what == "maim" => install,
            Err(ScreenTextError::NoTextEngine(install)) if what == "tesseract" => install,
            other => panic!("{other:?}"),
        };
        let command = missing.command.expect("a distribution we know");
        assert!(command.contains(&what), "{command}");
        return;
    }
    if !runs(NAME) {
        return;
    }
    let nothing = tempfile::tempdir().unwrap();
    let only_maim = tempfile::tempdir().unwrap();
    let maim = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|folder| folder.join("maim"))
        .find(|file| file.is_file())
        .expect("maim is installed");
    std::os::unix::fs::symlink(maim, only_maim.path().join("maim")).unwrap();
    for (path, what) in [(&nothing, "maim"), (&only_maim, "tesseract")] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env("PATH", path.path())
            .env("CLIPT9N_TEST_MISSING", what)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{what}: {said}");
        assert!(said.contains("1 passed"), "{said}");
    }
}

fn recognise(picture: &Grey) -> Read {
    let control = ReadControl::new(Arc::new(AtomicBool::new(false)), || {});
    let mut engine = TextEngine::find(&control)?;
    let deadline = Instant::now() + Duration::from_secs(60);
    engine.end_by(deadline);
    let watch = Watch {
        cancelled: control.cancel_flag(),
        time_over: &|| Instant::now() >= deadline,
    };
    read(picture, 1.0, &request(false).preferred, &mut engine, &watch)
}

/// Where exactly the drag starts must not decide what is found on small
/// coloured labels. One crop for each pixel of a cell of the measurement.
#[test]
fn labels_are_found_wherever_the_drag_starts() {
    if !runs("labels_are_found_wherever_the_drag_starts") {
        return;
    }
    let board = picture("board");
    let rgb = Rgb {
        w: board.w,
        h: board.h,
        px: board.px.iter().flat_map(|&g| [g, g, g]).collect(),
    };
    for start in 0..8 {
        let area = Area {
            x: start,
            y: start,
            w: board.w - 8,
            h: board.h - 8,
        };
        let text = recognise(&crop(&rgb, area).unwrap()).unwrap().text;
        for label in ["Office", "Urgent", "Text", "Outside", "Safety"] {
            assert!(text.contains(label), "{label} at {start}: {text}");
        }
    }
}

/// Two threads of Tesseract wait for each other in a busy loop. On a busy
/// computer they get nowhere.
#[test]
fn a_busy_computer_only_makes_it_slower() {
    if !runs("a_busy_computer_only_makes_it_slower") {
        return;
    }
    let pictures = ["board", "chat", "dialog"].map(picture);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let threads = 2 * std::thread::available_parallelism().map_or(2, |n| n.get());
        for _ in 0..threads {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let start = Instant::now();
        let texts = pictures.each_ref().map(recognise);
        stop.store(true, Ordering::Relaxed);
        println!("read three pictures in {:?}", start.elapsed());
        for text in texts {
            // A note would say that the time was over before all looks.
            assert!(!text.unwrap().missing);
        }
    });
}
