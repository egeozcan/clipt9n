//! The overlay on a real desktop, driven by messages, and the text recogniser.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};

use super::super::live;
use super::*;

/// Longer than any test may take.
const LONG: Duration = Duration::from_secs(60);

/// The tests find the overlay by its class, so there can be only one.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[track_caller]
fn until<T>(mut found: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = found() {
            return found;
        }
        assert!(start.elapsed() < LONG, "it didn't happen");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const W: usize = 320;
const H: usize = 240;

/// Four colours, one in each quarter.
fn colours() -> Rgb {
    let colour = |x: usize, y: usize| match (x < W / 2, y < H / 2) {
        (true, true) => [240, 80, 16],
        (false, true) => [16, 200, 80],
        (true, false) => [32, 64, 240],
        (false, false) => [250, 250, 250],
    };
    let px = (0..H).flat_map(|y| (0..W).flat_map(move |x| colour(x, y)));
    Rgb {
        w: W,
        h: H,
        px: px.collect(),
    }
}

type Chosen = Result<(Area, f32), ScreenTextError>;

/// An overlay on a thread of its own, as in the app.
struct Shown {
    window: usize,
    cancelled: Arc<AtomicBool>,
    thread: JoinHandle<Chosen>,
}

impl Shown {
    fn new(time: Duration) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let deadline = Instant::now() + time;
        let thread = std::thread::spawn(move || select_area(&colours(), &flag, deadline));
        let window = until(|| {
            // SAFETY: the class name is a constant with its zero; a window
            // that has gone in the meantime is only not visible.
            unsafe {
                let window = FindWindowW(CLASS, null());
                (!window.is_null() && IsWindowVisible(window) != 0).then_some(window as usize)
            }
        });
        Self {
            window,
            cancelled,
            thread,
        }
    }

    fn send(&self, message: u32, wparam: WPARAM, (x, y): (i32, i32)) {
        let lparam = (y << 16) | (x & 0xFFFF);
        // SAFETY: only numbers are sent.
        let sent = unsafe { PostMessageW(self.window as HWND, message, wparam, lparam as LPARAM) };
        assert_ne!(sent, 0);
    }

    fn drag(&self, from: (i32, i32), to: (i32, i32)) {
        self.send(WM_LBUTTONDOWN, 1, from);
        self.send(WM_MOUSEMOVE, 1, to);
        self.send(WM_LBUTTONUP, 0, to);
    }

    fn chosen(self) -> Chosen {
        until(|| self.thread.is_finished().then_some(()));
        self.thread.join().unwrap()
    }
}

#[test]
fn dragging_chooses_an_area_and_a_click_does_not() {
    let _alone = alone();
    let overlay = Shown::new(LONG);
    overlay.drag((50, 50), (54, 53));
    overlay.drag((200, 150), (20, 30));
    let (area, scale) = overlay.chosen().unwrap();
    let expected = Area {
        x: 20,
        y: 30,
        w: 180,
        h: 120,
    };
    assert_eq!(area, expected);
    assert!((1.0..=5.0).contains(&scale));
}

#[test]
fn everything_that_should_close_it_does() {
    let _alone = alone();
    let overlay = Shown::new(LONG);
    overlay.send(WM_KEYDOWN, usize::from(VK_ESCAPE), (0, 0));
    assert_eq!(overlay.chosen(), Err(ScreenTextError::Cancelled));

    let overlay = Shown::new(LONG);
    overlay.send(WM_LBUTTONDOWN, 1, (10, 10));
    overlay.send(WM_RBUTTONUP, 1, (50, 50));
    assert_eq!(overlay.chosen(), Err(ScreenTextError::Cancelled));

    let overlay = Shown::new(LONG);
    overlay.cancelled.store(true, Ordering::Release);
    assert_eq!(overlay.chosen(), Err(ScreenTextError::Cancelled));

    let ended = select_area(&colours(), &AtomicBool::new(false), Instant::now());
    assert_eq!(ended, Err(ScreenTextError::Cancelled));
}

fn class_in_front() -> String {
    let mut name = [0; 100];
    // SAFETY: writes no more than the length that goes with the buffer, and
    // nothing if there is no such window.
    let len = unsafe { GetClassNameW(GetForegroundWindow(), name.as_mut_ptr(), 100) };
    String::from_utf16_lossy(&name[..len as usize])
}

/// A window of this thread.
struct Other(HWND);

impl Other {
    fn new(more: WINDOW_EX_STYLE, shown: WINDOW_STYLE) -> Self {
        // SAFETY: a class of the system, no pointers but the constant names.
        let window = unsafe {
            CreateWindowExW(
                more,
                w!("STATIC"),
                w!("clipt9n test"),
                WS_OVERLAPPEDWINDOW | shown,
                30,
                30,
                200,
                150,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!window.is_null());
        Self(window)
    }

    /// Windows gives the foreground only to a program that had the last input.
    /// In the app that is the click or the shortcut that starts the overlay;
    /// here it is a mouse that moves by nothing.
    fn come_forward(&self) {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            ..Default::default()
        };
        let start = Instant::now();
        while in_front() != self.0 {
            let front = class_in_front();
            assert!(start.elapsed() < LONG, "{front} stays in front");
            // SAFETY: one input, which outlives the call, and a window of this
            // thread.
            unsafe {
                SendInput(1, &input, size_of::<INPUT>() as i32);
                SetForegroundWindow(self.0);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        // SAFETY: a window of this thread.
        unsafe { DestroyWindow(self.0) };
    }
}

/// The overlay's thread waits for the one with the other windows to take part
/// in the change, so this answers what they are asked.
fn in_front() -> HWND {
    let mut message = MSG::default();
    // SAFETY: only writes to `message`.
    unsafe {
        while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
            DispatchMessageW(&message);
        }
        GetForegroundWindow()
    }
}

/// The overlay opens, takes the focus and is cancelled.
fn open_and_cancel() {
    let cancelled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let choice = scope.spawn(|| select_area(&colours(), &cancelled, Instant::now() + LONG));
        until(|| {
            // SAFETY: as in `Shown::new`.
            let overlay = unsafe { FindWindowW(CLASS, null()) };
            (!overlay.is_null() && in_front() == overlay).then_some(())
        });
        cancelled.store(true, Ordering::Release);
        until(|| {
            in_front();
            choice.is_finished().then_some(())
        });
    });
}

/// Closing a window lets Windows choose the next one, and it prefers one that
/// is always on top: a video in a small window would get what the user types.
#[test]
fn the_focus_goes_back_to_where_it_was() {
    let _alone = alone();
    let users = Other::new(0, WS_VISIBLE);
    let _on_top = Other::new(WS_EX_TOPMOST, WS_VISIBLE);
    users.come_forward();
    open_and_cancel();
    until(|| (in_front() == users.0).then_some(()));
}

/// The menu of the tray icon gives the focus to such a window.
#[test]
fn the_focus_does_not_go_back_to_an_invisible_window() {
    let _alone = alone();
    let _users = Other::new(0, WS_VISIBLE);
    let invisible = Other::new(0, 0);
    invisible.come_forward();
    open_and_cancel();
    // SAFETY: takes any window, also none.
    until(|| (unsafe { IsWindowVisible(in_front()) } != 0).then_some(()));
}

/// The colour of the screen where the overlay has its point `x`, `y`.
fn seen(x: usize, y: usize) -> [i32; 3] {
    let screen = copy_screen().expect("a copy of the screen");
    let at = (y * screen.w + x) * 3;
    [0, 1, 2].map(|i| i32::from(screen.px[at + i]))
}

fn is_about(is: [i32; 3], expected: [i32; 3]) -> bool {
    is.iter().zip(expected).all(|(a, b)| (a - b).abs() <= 3)
}

/// Covers `copy_screen` too: it has to see what the overlay draws.
#[test]
fn the_chosen_part_is_bright_and_the_rest_dimmed() {
    let _alone = alone();
    let overlay = Shown::new(LONG);
    // The dimmed copy has 120 of 256 parts of the light.
    let dimmed = [112, 37, 7];
    until(|| is_about(seen(12, 100), dimmed).then_some(()));
    overlay.send(WM_LBUTTONDOWN, 1, (40, 40));
    overlay.send(WM_MOUSEMOVE, 1, (300, 200));
    until(|| is_about(seen(60, 60), [240, 80, 16]).then_some(()));
    assert!(is_about(seen(12, 100), dimmed));
    assert!(is_about(seen(250, 60), [16, 200, 80]));
    assert!(is_about(seen(39, 100), [200, 255, 94]), "the frame");
    // Smaller again: what was bright is dimmed.
    overlay.send(WM_MOUSEMOVE, 1, (100, 100));
    until(|| is_about(seen(250, 60), [7, 93, 37]).then_some(()));
    overlay.send(WM_RBUTTONUP, 0, (0, 0));
    assert_eq!(overlay.chosen(), Err(ScreenTextError::Cancelled));
}

#[test]
fn no_handles_are_left() {
    let _alone = alone();
    let handles = || {
        // SAFETY: counts for this process; nothing is passed that can be wrong.
        unsafe {
            let process = GetCurrentProcess();
            (
                GetGuiResources(process, GR_GDIOBJECTS),
                GetGuiResources(process, GR_USEROBJECTS),
            )
        }
    };
    let once = || {
        assert!(copy_screen().is_some());
        let overlay = Shown::new(LONG);
        overlay.drag((20, 30), (200, 150));
        assert!(overlay.chosen().is_ok());
    };
    // The first one loads fonts and cursors that stay.
    once();
    let before = handles();
    for _ in 0..50 {
        once();
    }
    let after = handles();
    if after == (0, 0) {
        // Wine has no such counters.
        println!("Windows handles: NOT COUNTED by this system");
        return;
    }
    // One that is left each time would make 50. Others may use a few.
    assert!(after.0 < before.0 + 25, "{before:?} {after:?}");
    assert!(after.1 < before.1 + 25, "{before:?} {after:?}");
}

/// Which languages there are depends on the computer, so it says what it did.
#[test]
fn the_recogniser_reads_the_pictures_it_has_a_language_for() {
    let control = ReadControl::new(Default::default(), || {});
    let mut engine = match TextEngine::find(&control) {
        Ok(engine) => engine,
        Err(error) => {
            println!("Windows OCR: NOT RUN, there is no text recogniser ({error:?})");
            return;
        }
    };
    engine.end_by(Instant::now() + Duration::from_secs(300));
    let installed = engine.installed().unwrap();
    println!("Windows OCR: languages {}", engine.supported.join(" "));
    println!("Windows OCR: longest side {}", engine.max_side);
    let mut any = false;
    for (page, language) in [
        ("paper", "en"),
        ("chat", "en"),
        ("de", "de"),
        ("trnews", "tr"),
        ("jnews", "ja"),
    ] {
        if !installed.iter().any(|code| code == language) {
            continue;
        }
        let read = live::read_picture(page, &[language], &mut engine).unwrap();
        let expected = live::expected(page);
        let alike = live::alike(&expected, &read.text);
        let exactly = live::alike_to_the_sign(&expected, &read.text);
        println!(
            "Windows OCR: read the fixture {page}, {alike:.3} alike, {exactly:.3} with signs \
             and line breaks, {read:?}"
        );
        // The text of these pages is invented.
        assert!(alike > 0.9 && exactly > 0.85, "{page}:\n{}", read.text);
        any = true;
    }
    if !any {
        println!("Windows OCR: NOT RUN, no language installed");
    }
}
