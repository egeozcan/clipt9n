//! The overlay on a real desktop, driven by messages, and the text recogniser.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
};

use super::super::live;
use super::*;

/// Longer than any test may take.
const LONG: Duration = Duration::from_secs(60);

/// The tests find the overlay by its class, so there can be only one.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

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
        let alike = live::alike(&live::expected(page), &read.text);
        println!("Windows OCR: read the fixture {page}, {alike:.3} alike, {read:?}");
        // The text of these pages is invented.
        assert!(alike > 0.9, "{page}:\n{}", read.text);
        any = true;
    }
    if !any {
        println!("Windows OCR: NOT RUN, no language installed");
    }
}
