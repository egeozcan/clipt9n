//! Text from the screen in the app: every way in and out of a reading, the
//! picker with a text nobody has seen before, and the other shortcuts while
//! such a text is open. The reader is a double; no picture is ever taken.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use global_hotkey::{GlobalHotKeyEvent, HotKeyState};

use super::channels::HotkeyAction;
use super::flow_tests::{frame, frame_focus, held_kinds, key_event, native_close, new_app, tab_to};
use super::held::{blur_action, BlurAction, ClipboardMark, HeldKind, HeldWork};
use super::keys::KeyRest;
use super::screen::{goes_down, ReadPhase, ReadStep, ScreenState, PROGRESS_AFTER};
use super::test_support::{FakeDesktop, FakeReader, FakeScreen};
use super::translation::TranslationOutcome;
use super::{AppState, ClipApp};
use crate::checks::{Finding, Issue};
use crate::desktop_io::ClipboardPrint;
use crate::hotkeys::HotkeyEvent;
use crate::platform::screen::SYSTEM;
use crate::screen_text::{
    Install, ScreenAction, ScreenProblem, ScreenText, ScreenTextError, Stage, System,
};
use crate::translator::Translated;
use crate::ui::prompt::{Caution, SourceKind};
use crate::ui::result::CLIPBOARD_CHANGED;
use crate::ui::size_confirm::SizeConfirmOutcome;

const TEXT: &str = "Der Aufzug ist heute außer Betrieb.\nBitte die Treppe benutzen.";
const USERS_APP: i32 = 4242;

struct Test {
    _dir: tempfile::TempDir,
    app: ClipApp,
    desktop: Arc<Mutex<FakeDesktop>>,
    screen: Arc<Mutex<FakeScreen>>,
    /// Passes are counted per context, and the app counts on that.
    window: egui::Context,
}

fn read_of(text: &str) -> ScreenText {
    ScreenText {
        text: text.into(),
        doubtful: false,
        missing: false,
        not_installed: None,
    }
}

/// A context in which our window has the focus, or not.
fn ctx(focused: bool) -> egui::Context {
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        focused,
        ..Default::default()
    };
    ctx.run_ui(input, |_| {}).textures_delta.clear();
    ctx
}

const IN_FRONT: bool = true;
const BEHIND: bool = false;

impl Test {
    fn new() -> Self {
        let (dir, mut app, desktop) = new_app();
        let reader = FakeReader::default();
        let screen = Arc::clone(&reader.0);
        app.screen = ScreenState::new(Arc::new(reader));
        desktop.lock().unwrap().text = Some("from the clipboard".into());
        Self {
            _dir: dir,
            app,
            desktop,
            screen,
            window: egui::Context::default(),
        }
    }

    /// The next reading ends with this.
    fn next(&self, result: Result<ScreenText, ScreenTextError>) {
        self.screen.lock().unwrap().results.push_back(result);
    }

    /// Until the reading has ended.
    fn wait(&mut self) {
        let start = Instant::now();
        while matches!(self.app.app_state, AppState::ReadingScreen { .. }) {
            assert!(start.elapsed() < Duration::from_secs(30), "still reading");
            // A fixed time: a slow machine must not bring up the progress
            // window.
            self.app.follow_screen_read(&ctx(BEHIND), start);
            std::thread::sleep(Duration::from_millis(1));
        }
        if self.app.key_rest.as_ref().is_some_and(KeyRest::is_typing) {
            self.look_for(Duration::from_millis(600));
            assert_eq!(self.caution(), Some(Caution::Choose));
        } else {
            self.look();
        }
    }

    /// The user looks at the window that opened, without touching a key.
    fn look(&mut self) {
        self.look_for(Duration::from_millis(600));
        let caution = self.caution();
        assert!(
            matches!(caution, None | Some(Caution::OnlyEnter)),
            "the keyboard is dead"
        );
    }

    fn look_for(&mut self, time: Duration) {
        for _ in 0..2 {
            frame(&mut self.app, &self.window, Vec::new());
            self.app.key_arming.let_pass(time);
        }
        frame(&mut self.app, &self.window, Vec::new());
    }

    fn caution(&self) -> Option<Caution> {
        self.app.key_rest.as_ref().and_then(KeyRest::says)
    }

    /// Until the worker has asked the reader `n` times in all.
    fn wait_for_requests(&self, n: usize) {
        let start = Instant::now();
        while self.screen.lock().unwrap().requests.len() < n {
            assert!(start.elapsed() < Duration::from_secs(30), "never asked");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn requests(&self) -> usize {
        self.screen.lock().unwrap().requests.len()
    }

    /// A screen text in the picker, read from the user's app.
    fn with_text(text: &str) -> Self {
        let mut t = Self::new();
        t.next(Ok(read_of(text)));
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.wait();
        t.app.previous_app_pid = Some(USERS_APP);
        t.assert_text(text);
        t
    }

    /// The same, with the size question on top.
    fn with_size_question() -> Self {
        let mut t = Self::with_text(TEXT);
        t.app.cfg.ui.confirm_size_threshold = 10;
        t.app.dispatch(&ctx(IN_FRONT), 1);
        assert!(matches!(t.app.app_state, AppState::ConfirmingSize { .. }));
        t
    }

    fn assert_text(&self, text: &str) {
        assert!(
            matches!(self.app.app_state, AppState::Showing),
            "{}",
            self.app.app_state.label()
        );
        assert_eq!(self.app.prompt_model.source_kind, SourceKind::Screen);
        assert_eq!(self.app.prompt_model.clipboard_text, text);
        assert_eq!(self.app.prompt_model.screen_problem, None);
    }

    fn problem(&self) -> &ScreenProblem {
        assert!(matches!(self.app.app_state, AppState::Showing));
        self.app.prompt_model.screen_problem.as_ref().unwrap()
    }

    fn state(&self) -> &'static str {
        self.app.app_state.label()
    }

    fn press(&mut self, key: egui::Key) {
        if key.name().parse::<u8>().is_ok() {
            return self.types(key.name());
        }
        for pressed in [true, false] {
            let event = key_event(key, pressed, egui::Modifiers::NONE);
            frame(&mut self.app, &self.window, vec![event]);
        }
    }

    /// A click on the control with this name.
    fn click(&mut self, name: &str) {
        self.window.enable_accesskit();
        let mut bounds = None;
        for _ in 0..3 {
            let mut input = egui::RawInput::default();
            self.app.preprocess_input(&mut input);
            let mut out = self.window.run_ui(input, |ui| self.app.render(ui));
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            let found = nodes.iter().find(|(_, n)| n.label() == Some(name));
            bounds = found.and_then(|(_, n)| n.bounds());
        }
        let bounds = bounds.expect("a control with this name");
        let pos = egui::pos2(
            (bounds.x0 + bounds.x1) as f32 / 2.0,
            (bounds.y0 + bounds.y1) as f32 / 2.0,
        );
        for pressed in [true, false] {
            let button = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let events = vec![egui::Event::PointerMoved(pos), button];
            frame(&mut self.app, &self.window, events);
        }
    }

    fn blur(&mut self) {
        let ctx = egui::Context::default();
        for focused in [true, false] {
            let input = egui::RawInput {
                focused,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| self.app.handle_focus_change(ui.ctx()));
            out.textures_delta.clear();
        }
    }

    /// A step of the reading that is running, without the reader.
    fn step(&mut self, step: ReadStep, now: Instant) {
        let AppState::ReadingScreen { gen, .. } = self.app.app_state else {
            panic!("not reading: {}", self.state());
        };
        self.app.screen.tx.send((gen, step)).unwrap();
        self.app.follow_screen_read(&ctx(BEHIND), now);
    }

    /// The user has chosen an area.
    fn captured(&mut self, now: Instant) {
        let front = self.screen.lock().unwrap().front;
        self.step(ReadStep::Captured(front), now);
    }

    /// The names of everything in the window.
    fn labels(&mut self) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut labels = Vec::new();
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| self.app.render(ui));
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.unwrap().nodes;
            labels = nodes
                .iter()
                .filter_map(|(_, n)| n.label().map(str::to_string))
                .collect();
        }
        labels
    }

    /// What a screen reader says by itself in the next frame.
    fn read_out(&mut self) -> Vec<String> {
        self.window.enable_accesskit();
        let mut input = egui::RawInput::default();
        self.app.preprocess_input(&mut input);
        let mut out = self.window.run_ui(input, |ui| self.app.render(ui));
        out.textures_delta.clear();
        let nodes = out.platform_output.accesskit_update.unwrap().nodes;
        let live = nodes.iter().filter(|(_, n)| n.live().is_some());
        live.filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string))
            .collect()
    }

    fn copy(&self, text: &str) {
        self.desktop.lock().unwrap().external_copy(text);
    }

    /// The text that would be sent to the provider now.
    fn sent(&self) -> &str {
        match &self.app.app_state {
            AppState::Translating { job, .. } => &job.source_text,
            other => panic!("nothing sent: {}", other.label()),
        }
    }
}

// ---------------------------------------------------------------------
// Starting, choosing, reading
// ---------------------------------------------------------------------

#[test]
fn a_text_opens_in_the_picker_and_a_digit_sends_it() {
    let mut t = Test::new();
    t.next(Ok(ScreenText {
        doubtful: true,
        ..read_of(TEXT)
    }));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    assert_eq!(t.state(), "reading_screen");
    assert_eq!(t.app.last_sent_visible, Some(false), "nothing in the way");
    t.wait();
    t.assert_text(TEXT);
    assert_eq!(t.app.last_sent_visible, Some(true));
    assert_eq!(
        t.app.prompt_model.source_note.as_deref(),
        Some("Some words were hard to read. Check them before you send.")
    );
    t.press(egui::Key::Num1);
    assert_eq!(t.sent(), TEXT);
}

#[test]
fn the_request_names_the_languages_and_what_to_wait_for() {
    let mut t = Test::with_text(TEXT);
    // From the picker: its window has to disappear first.
    t.next(Err(ScreenTextError::Cancelled));
    t.app.on_screen_action(&ctx(IN_FRONT), ScreenAction::Start);
    t.wait();
    let screen = t.screen.lock().unwrap();
    let [shortcut, button] = screen.requests.as_slice() else {
        panic!("{:?}", screen.requests);
    };
    assert!(shortcut.from_shortcut);
    assert_eq!(shortcut.settle, Duration::ZERO, "no window was open");
    assert!(!button.from_shortcut);
    // The menu of the tray fades out on Windows.
    let settle = if SYSTEM == System::Windows { 400 } else { 200 };
    assert_eq!(button.settle, Duration::from_millis(settle));
    assert_eq!(shortcut.preferred[..3], ["en", "de", "tr"], "each once");
}

#[test]
fn nothing_is_read_without_being_asked_for() {
    let mut t = Test::new();
    for action in [
        HotkeyAction::Prompt,
        HotkeyAction::Selection,
        HotkeyAction::Replace,
        HotkeyAction::History,
    ] {
        t.app.app_state = AppState::Idle;
        t.app.on_hotkey(&ctx(BEHIND), action);
        t.app.follow_screen_read(&ctx(BEHIND), Instant::now());
        frame(&mut t.app, &egui::Context::default(), Vec::new());
    }
    assert_eq!(t.requests(), 0);
}

#[test]
fn cancelling_the_selection_leaves_the_focus_where_it_was() {
    let mut t = Test::new();
    t.next(Err(ScreenTextError::Cancelled));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.app.previous_app_pid = Some(USERS_APP);
    t.wait();
    assert_eq!(t.state(), "idle");
    assert!(t.app.activated_pids.is_empty());
    assert_eq!(t.app.previous_app_pid, None);

    // Started with the button of the empty picker, the focus was ours.
    t.app.show_window(&ctx(BEHIND));
    t.app.prompt_model.clipboard_text.clear();
    t.app.previous_app_pid = Some(USERS_APP);
    t.next(Err(ScreenTextError::Cancelled));
    t.app.on_screen_action(&ctx(IN_FRONT), ScreenAction::Start);
    t.wait();
    assert_eq!(t.state(), "idle");
    assert_eq!(t.app.activated_pids, [USERS_APP]);
}

#[test]
fn a_picker_with_a_text_comes_back_when_the_selection_is_cancelled() {
    let mut t = Test::new();
    t.app.show_window(&ctx(BEHIND));
    t.next(Err(ScreenTextError::Cancelled));
    t.app.translate_from_screen(&ctx(IN_FRONT), false);
    t.wait();
    assert_eq!(t.state(), "showing");
    assert_eq!(t.app.prompt_model.source_kind, SourceKind::Clipboard);
    assert_eq!(t.app.prompt_model.clipboard_text, "from the clipboard");

    let mut t = Test::with_size_question();
    t.next(Err(ScreenTextError::Cancelled));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    t.assert_text(TEXT);
}

#[test]
fn a_new_reading_replaces_the_text_only_when_it_succeeds() {
    let mut t = Test::with_text(TEXT);
    let nothing = ScreenTextError::NothingFound {
        looked_for: vec!["en".into()],
    };
    t.next(Err(nothing));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    assert_eq!(t.problem().title, "No text found");
    // Nothing is armed under a message.
    t.press(egui::Key::Num1);
    assert_eq!(t.problem().title, "No text found");
    // Esc goes back to the text, and from there out.
    t.press(egui::Key::Escape);
    t.assert_text(TEXT);
    t.next(Ok(read_of("Second text")));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    t.assert_text("Second text");
    t.press(egui::Key::Escape);
    assert_eq!(t.state(), "idle");
}

#[test]
fn a_held_shortcut_starts_one_selection() {
    let mut t = Test::new();
    for _ in 0..5 {
        t.app.translate_from_screen(&ctx(BEHIND), true);
    }
    t.wait_for_requests(1);
    assert_eq!(t.state(), "reading_screen");
    t.app.cancel_screen_read(&ctx(BEHIND));
    assert_eq!(t.requests(), 1);
}

#[test]
fn open_work_comes_to_the_front_instead() {
    let mut t = Test::with_text(TEXT);
    t.app.prompt_model.source_edited = true;
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.assert_text(TEXT);
    let mut settings = Test::new();
    settings.app.app_state = AppState::Settings {
        model: Box::default(),
    };
    settings.app.translate_from_screen(&ctx(BEHIND), false);
    assert_eq!(settings.state(), "settings");
    let mut job = Test::with_text(TEXT);
    job.app.dispatch(&ctx(IN_FRONT), 1);
    job.app.hide_job(&ctx(BEHIND));
    job.app.translate_from_screen(&ctx(BEHIND), true);
    assert!(matches!(
        job.app.app_state,
        AppState::Translating { visible: true, .. }
    ));
    assert_eq!(
        (t.requests(), settings.requests(), job.requests()),
        (1, 0, 1)
    );
}

#[test]
fn any_other_command_ends_the_selection_first() {
    let start = || {
        let mut t = Test::new();
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.wait_for_requests(1);
        t
    };
    let mut t = start();
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
    assert_eq!(t.state(), "showing");
    assert_eq!(t.app.prompt_model.clipboard_text, "from the clipboard");

    let mut t = start();
    t.desktop.lock().unwrap().selection = Some("the selection".into());
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Selection);
    assert_eq!(t.app.prompt_model.clipboard_text, "the selection");

    let mut t = start();
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::History);
    assert_eq!(t.state(), "showing_history");

    // A text it was started from is still there.
    let mut t = Test::with_text(TEXT);
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait_for_requests(2);
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
    t.assert_text(TEXT);
}

#[test]
fn what_a_cancelled_reading_still_says_is_dropped() {
    let mut t = Test::new();
    t.app.translate_from_screen(&ctx(BEHIND), true);
    let AppState::ReadingScreen { gen: old, .. } = t.app.app_state else {
        panic!();
    };
    t.app.cancel_screen_read(&ctx(BEHIND));
    let late = |t: &Test| {
        let step = ReadStep::Done(Ok(read_of("late")));
        t.app.screen.tx.send((old, step)).unwrap();
    };
    late(&t);
    t.app.follow_screen_read(&ctx(BEHIND), Instant::now());
    assert_eq!(t.state(), "idle");
    t.app.translate_from_screen(&ctx(BEHIND), true);
    late(&t);
    t.app.follow_screen_read(&ctx(BEHIND), Instant::now());
    assert_eq!(t.state(), "reading_screen");
}

#[test]
fn a_reader_that_panics_ends_in_a_message() {
    struct Broken;
    impl crate::screen_text::ScreenReader for Broken {
        fn access(&self) -> crate::screen_text::ScreenAccess {
            crate::screen_text::ScreenAccess::Allowed
        }
        fn request_access(&self) {}
        fn open_language_settings(&self) -> Result<(), crate::error::TranslateError> {
            Ok(())
        }
        fn front_window(&self) -> Option<u64> {
            None
        }
        fn wants_focus(&self, _: bool) {}
        fn take_focus(&self) {}
        fn is_in_front(&self) -> Option<bool> {
            None
        }
        fn keys_released(&self) -> bool {
            true
        }
        fn read(
            &self,
            _: &crate::screen_text::ReadRequest,
            _: &crate::screen_text::ReadControl,
        ) -> Result<ScreenText, ScreenTextError> {
            panic!("expected in this test")
        }
    }
    let mut t = Test::new();
    t.app.screen = ScreenState::new(Arc::new(Broken));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    assert_eq!(t.problem().title, "The screen couldn't be read");
}

#[test]
fn quitting_ends_the_selection() {
    let mut t = Test::new();
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait_for_requests(1);
    t.app.quit_now(&ctx(BEHIND));
    assert_eq!(t.screen.lock().unwrap().stopped, 1);
}

#[test]
fn the_progress_window_waits() {
    let mut t = Test::new();
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.app.previous_app_pid = Some(USERS_APP);
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    // However long the user takes to choose.
    t.app.follow_screen_read(&ctx(BEHIND), at(60_000));
    assert_eq!(t.app.last_sent_visible, Some(false));
    t.captured(at(70_000));
    t.app.follow_screen_read(&ctx(BEHIND), at(70_700));
    assert_eq!(t.app.last_sent_visible, Some(false));
    assert!(PROGRESS_AFTER > Duration::from_millis(700));
    t.app.follow_screen_read(&ctx(BEHIND), at(70_900));
    assert_eq!(t.app.last_sent_visible, Some(true));
    assert!(matches!(
        t.app.app_state,
        AppState::ReadingScreen {
            phase: ReadPhase::Reading { .. },
            visible: true,
            ..
        }
    ));
    t.blur();
    assert_eq!(t.state(), "reading_screen", "it stays");
    // Esc cancels and gives the focus back.
    t.look();
    t.press(egui::Key::Escape);
    assert_eq!(t.state(), "idle");
    assert_eq!(t.app.activated_pids, [USERS_APP]);
}

#[test]
fn closing_the_progress_window_cancels() {
    let mut t = Test::with_text(TEXT);
    t.app.translate_from_screen(&ctx(BEHIND), true);
    let start = Instant::now();
    t.captured(start);
    t.app
        .follow_screen_read(&ctx(BEHIND), start + 2 * PROGRESS_AFTER);
    native_close(&mut t.app, &egui::Context::default());
    t.assert_text(TEXT);
}

// ---------------------------------------------------------------------
// A window that opens by itself
// ---------------------------------------------------------------------

/// What the user is typing for another app while the reading goes on.
const TYPED: &str = "we need 2 or 3 chairs for the meeting, thank you";

/// The batches of a typist: a key goes down with its text and up again.
fn typing(text: &str) -> Vec<Vec<egui::Event>> {
    text.chars()
        .flat_map(|c| {
            let key = if c == ' ' {
                egui::Key::Space
            } else {
                egui::Key::from_name(&c.to_uppercase().to_string()).unwrap_or(egui::Key::Quote)
            };
            [
                vec![
                    key_event(key, true, egui::Modifiers::NONE),
                    egui::Event::Text(c.into()),
                ],
                vec![key_event(key, false, egui::Modifiers::NONE)],
            ]
        })
        .collect()
}

/// Whether the app asks for the focus when it takes in what the worker said.
fn asks_for_focus(t: &mut Test, focused: bool, now: Instant) -> bool {
    let window = ctx(focused);
    let input = egui::RawInput {
        focused,
        ..Default::default()
    };
    let mut out = window.run_ui(input, |ui| t.app.follow_screen_read(ui.ctx(), now));
    out.textures_delta.clear();
    out.viewport_output[&egui::ViewportId::ROOT]
        .commands
        .contains(&egui::ViewportCommand::Focus)
}

#[test]
fn what_is_typed_for_another_app_sends_nothing() {
    // Without and with the progress window; a letter every 60 to 240 ms.
    for (slow, pace) in [(false, 60), (false, 240), (true, 60), (true, 240)] {
        for opens_after in [0, 1, 7, 8, 9, 20] {
            let mut t = Test::new();
            t.app.translate_from_screen(&ctx(BEHIND), true);
            let start = Instant::now();
            t.captured(start);
            if slow {
                t.app
                    .follow_screen_read(&ctx(BEHIND), start + 2 * PROGRESS_AFTER);
            }
            let batches = typing(TYPED).into_iter().chain([
                vec![key_event(egui::Key::Enter, true, egui::Modifiers::NONE)],
                vec![key_event(egui::Key::Enter, false, egui::Modifiers::NONE)],
            ]);
            for (i, batch) in batches.enumerate() {
                if i == opens_after {
                    t.step(ReadStep::Done(Ok(read_of(TEXT))), start);
                }
                let gap = if i % 2 == 0 { pace } else { 40 };
                t.app.key_arming.let_pass(Duration::from_millis(gap));
                if t.app.last_sent_visible == Some(true) {
                    frame(&mut t.app, &t.window, batch);
                    frame(&mut t.app, &t.window, Vec::new());
                }
            }
            t.assert_text(TEXT);
            // Now the user looks at it, and moves the selection.
            t.look_for(Duration::from_millis(600));
            assert!(t.app.key_rest.as_ref().is_some_and(KeyRest::is_typing));
            t.press(egui::Key::Enter);
            t.assert_text(TEXT);
            t.move_down();
            t.press(egui::Key::Enter);
            assert_eq!(t.sent(), TEXT);
            assert_eq!(t.app.state.last_slot, Some(2));
        }
    }
}

/// An open picker, and a letter that was typed there after the first look.
fn typed_into_the_picker() -> Test {
    let mut t = Test::with_text(TEXT);
    t.types("a");
    assert_eq!(t.caution(), Some(Caution::Ignored));
    t
}

#[test]
fn after_a_letter_the_picker_says_what_the_keys_do() {
    let mut t = typed_into_the_picker();
    let says = |t: &mut Test, caution: Caution| {
        assert_eq!(t.caution(), Some(caution));
        assert_eq!(t.read_out(), Vec::from_iter(caution.text()));
    };
    let row = t.app.picker_focus;
    for key in ["enter", "enter", "3", " ", "enter", "5", "enter"] {
        says(&mut t, Caution::Ignored);
        t.look_for(Duration::from_secs(3));
        match key {
            "enter" => t.press(egui::Key::Enter),
            text => t.types(text),
        }
        t.assert_text(TEXT);
        assert_eq!(t.app.picker_focus, row, "{key} has chosen another row");
    }
    t.move_down();
    says(&mut t, Caution::OnlyEnter);
    // Any text takes that back, a digit as well.
    t.press(egui::Key::Num1);
    t.assert_text(TEXT);
    says(&mut t, Caution::Ignored);
    t.look_for(Duration::from_secs(3));
    t.press(egui::Key::Enter);
    t.assert_text(TEXT);
    t.move_down();
    t.press(egui::Key::Enter);
    assert_eq!(t.sent(), TEXT);
}

/// What a message goes on or ends with after a break.
#[test]
fn the_first_key_can_be_a_sign_or_a_correction() {
    for many in [false, true] {
        for first in [".", ",", ")", "?", " ", "0", "backspace", "delete"] {
            let mut t = if many {
                Test::with_many_actions(TEXT)
            } else {
                Test::with_text(TEXT)
            };
            match first {
                "backspace" => t.press(egui::Key::Backspace),
                "delete" => t.press(egui::Key::Delete),
                text => t.types(text),
            }
            for rest in [" see", "", "", " 5", ""] {
                t.look_for(Duration::from_millis(1700));
                t.types(rest);
                t.press(egui::Key::Enter);
                t.assert_text(TEXT);
            }
        }
    }
}

impl Test {
    /// More actions than digits, so the picker has its search field.
    fn with_many_actions(text: &str) -> Self {
        let mut t = Self::new();
        let list: String = (1..=12).map(|i| own_action(&format!("Own {i}"))).collect();
        t.write_actions(&(list + &own_action("Kundenmail")));
        t.next(Ok(read_of(text)));
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.wait();
        t.assert_text(text);
        t
    }

    fn write_actions(&mut self, toml: &str) {
        let dir = self.app.cfg_path.parent().unwrap();
        std::fs::write(dir.join(crate::actions::FILE), toml).unwrap();
    }

    fn types(&mut self, text: &str) {
        for batch in typing(text) {
            frame(&mut self.app, &self.window, batch);
        }
    }

    /// The user looks for a moment, and then moves the selection.
    fn move_down(&mut self) {
        self.look_for(Duration::from_millis(500));
        self.press(egui::Key::ArrowDown);
        assert_eq!(self.caution(), Some(Caution::OnlyEnter));
    }
}

fn own_action(name: &str) -> String {
    format!(
        "[[action]]\nid = \"{name}\"\nname = \"{name}\"\ndoes = \"instruction\"\n\
         instruction = \"Do it.\"\n"
    )
}

#[test]
fn letters_search_in_a_screen_text_and_an_arrow_key_chooses() {
    let mut t = Test::with_many_actions(TEXT);
    t.types("kund");
    assert_eq!(t.app.picker_search.query, "kund");
    assert_eq!(t.caution(), Some(Caution::Choose));
    for _ in 0..3 {
        t.press(egui::Key::Enter);
        t.assert_text(TEXT);
        t.look_for(Duration::from_secs(2));
    }
    t.move_down();
    assert_eq!(t.app.picker_focus, Some(13));
    t.press(egui::Key::Enter);
    assert_eq!(t.sent(), TEXT);
    assert_eq!(t.app.state.last_action.as_deref(), Some("Kundenmail"));

    // More letters take the choice back, and so does Esc.
    for undo in ["o", "esc"] {
        let mut t = Test::with_many_actions(TEXT);
        t.types("o");
        t.move_down();
        if undo == "esc" {
            t.press(egui::Key::Escape);
            assert_eq!(t.app.picker_search.query, "");
            t.types("2");
        } else {
            t.types(undo);
        }
        t.look_for(Duration::from_secs(2));
        t.press(egui::Key::Enter);
        t.assert_text(TEXT);
    }
}

#[test]
fn what_is_typed_for_another_app_only_searches() {
    for pause in [600, 1500, 3000] {
        let mut t = Test::with_many_actions(TEXT);
        // Sentence after sentence, the first letter of each after a pause.
        for sentence in [TYPED, "ok", "own 5", "k", TYPED] {
            t.look_for(Duration::from_millis(pause));
            for batch in typing(sentence) {
                t.app.key_arming.let_pass(Duration::from_millis(60));
                frame(&mut t.app, &t.window, batch);
            }
            t.press(egui::Key::Enter);
            t.assert_text(TEXT);
        }
    }
    // A pasted text and Enter.
    for mut t in [Test::with_many_actions(TEXT), Test::with_text(TEXT)] {
        frame(
            &mut t.app,
            &t.window,
            vec![egui::Event::Paste("own".into())],
        );
        t.look_for(Duration::from_millis(100));
        t.press(egui::Key::Enter);
        t.assert_text(TEXT);
    }
}

/// The rule for a window that opens too late for its shortcut has nothing to
/// say about one that opens by itself.
#[test]
fn the_shortcut_that_started_a_reading_asks_for_no_second_enter() {
    let mut t = Test::new();
    t.write_actions(&Test::with_many_actions(TEXT).app.actions.to_toml().unwrap());
    t.next(Ok(read_of(TEXT)));
    let pressed = t.app.key_arming.now();
    t.app.key_arming.late_focus.shortcut_pressed(pressed);
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.app.key_arming.let_pass(Duration::from_secs(5));
    while matches!(t.app.app_state, AppState::ReadingScreen { .. }) {
        t.app.follow_screen_read(&ctx(BEHIND), Instant::now());
        std::thread::sleep(Duration::from_millis(1));
    }
    let focus = egui::Event::WindowFocused(true);
    frame(&mut t.app, &t.window, vec![focus]);
    t.look();
    t.types("kund");
    t.press(egui::Key::Enter);
    assert!(!t.app.picker_search.enter_again);
    t.move_down();
    t.press(egui::Key::Enter);
    assert_eq!(t.sent(), TEXT);
}

#[test]
fn why_an_action_cannot_run_is_not_hidden_by_the_caution() {
    let mut t = Test::new();
    let empty = |id: &str| format!("[[action]]\nid = \"{id}\"\ndoes = \"instruction\"\n");
    t.write_actions(&(empty("nothing") + &empty("nothing_2")));
    t.next(Ok(read_of(TEXT)));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    t.press(egui::Key::Num1);
    let why = t.app.prompt_model.notice.clone().expect("the reason");
    assert_eq!(t.read_out(), [why]);
    // It hasn't run, so what comes now can be the rest of a sentence.
    t.look_for(Duration::from_millis(600));
    t.press(egui::Key::Enter);
    t.assert_text(TEXT);
    t.types("a");
    assert_eq!(t.read_out(), [Caution::Ignored.text().unwrap()]);
    t.move_down();
    t.press(egui::Key::Enter);
    let why = t.app.prompt_model.notice.clone().expect("the reason");
    assert_eq!(t.read_out(), [why]);
    // What is said after that is newer.
    t.types("a");
    assert_eq!(t.read_out(), [Caution::Ignored.text().unwrap()]);
}

#[test]
fn a_click_or_the_picker_shortcut_ends_the_caution() {
    let mut t = typed_into_the_picker();
    // On nothing in particular.
    let click = egui::Event::PointerButton {
        pos: egui::pos2(3.0, 100.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut t.app, &t.window, vec![click]);
    assert_eq!(t.caution(), None);
    t.press(egui::Key::Num1);
    assert_eq!(t.sent(), TEXT);

    let mut t = typed_into_the_picker();
    t.app.summon_picker(&ctx(IN_FRONT));
    t.press(egui::Key::Num1);
    assert_eq!(t.sent(), TEXT);

    // Esc closes it as always.
    let mut t = typed_into_the_picker();
    t.look_for(Duration::from_millis(600));
    t.press(egui::Key::Escape);
    assert_eq!(t.state(), "idle");
}

/// The first key the window sees can be a digit after a pause.
#[test]
fn who_typed_while_the_reading_went_on_is_known() {
    let start = Instant::now();
    for typed in [false, true] {
        let mut t = Test::new();
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.captured(start);
        if typed {
            t.step(ReadStep::Typing(start), start);
        }
        t.step(ReadStep::Done(Ok(read_of(TEXT))), start);
        t.look_for(Duration::from_millis(1500));
        t.press(egui::Key::Num1);
        t.look_for(Duration::from_millis(1500));
        if typed {
            t.assert_text(TEXT);
            // A reading later nobody types.
            t.app.dismiss_to_idle(&ctx(IN_FRONT));
            t.app.translate_from_screen(&ctx(BEHIND), true);
            t.step(ReadStep::Done(Ok(read_of(TEXT))), start);
            t.look();
            t.press(egui::Key::Num1);
        }
        assert_eq!(t.sent(), TEXT);
    }
}

/// Only the window itself tells of a key that was pressed in it, where the
/// system doesn't say which keys are down.
#[test]
fn a_key_in_the_progress_window_is_typing_too() {
    for typed in ["x", ""] {
        let mut t = Test::new();
        t.app.translate_from_screen(&ctx(BEHIND), true);
        let start = Instant::now();
        t.captured(start);
        t.app
            .follow_screen_read(&ctx(BEHIND), start + 2 * PROGRESS_AFTER);
        assert_eq!(t.app.last_sent_visible, Some(true));
        t.look_for(Duration::from_millis(600));
        t.types(typed);
        let AppState::ReadingScreen { gen, .. } = t.app.app_state else {
            panic!("not reading: {}", t.state());
        };
        let done = ReadStep::Done(Ok(read_of(TEXT)));
        t.app.screen.tx.send((gen, done)).unwrap();
        t.app.follow_screen_read(&ctx(IN_FRONT), start);
        t.look_for(Duration::from_millis(1500));
        t.press(egui::Key::Num1);
        assert_eq!(t.state() == "translating", typed.is_empty(), "{typed:?}");
    }
}

/// Whoever wonders why nothing happens presses the shortcut again.
#[test]
fn the_shortcut_pressed_again_is_no_typing() {
    let ms = Duration::from_millis;
    let start = Instant::now();
    // The keys are seen between two looks at them. When all were last up, and
    // whether the app hears of that before it hears of the shortcut.
    for (up, before, sends) in [
        (480, true, true),
        (480, false, true),
        // Typed on after that.
        (700, true, false),
        (700, false, false),
    ] {
        let mut t = Test::new();
        let (system, events) = crossbeam_channel::unbounded();
        t.app.hotkey_rx = events;
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.captured(start);
        let typed = ReadStep::Typing(start + ms(up));
        let mut typed = Some(typed);
        if before {
            t.step(typed.take().unwrap(), start);
        }
        for (state, at) in [(HotKeyState::Pressed, 500), (HotKeyState::Released, 600)] {
            let event = GlobalHotKeyEvent { id: 7, state };
            let at = start + ms(at);
            system.send(HotkeyEvent { event, at }).unwrap();
        }
        t.app.drain_channels(&ctx(BEHIND));
        if let Some(typed) = typed {
            t.step(typed, start);
        }
        t.step(ReadStep::Done(Ok(read_of(TEXT))), start);
        t.look_for(ms(1500));
        t.press(egui::Key::Num1);
        assert_eq!(t.state() == "translating", sends, "{up} {before}");
    }
}

#[test]
fn a_key_that_goes_down_during_the_reading_is_noticed() {
    let notices = |up: &[bool]| {
        let ended = AtomicBool::new(false);
        let mut looks = up.iter();
        let mut look = || {
            ended.store(looks.len() == 1, Ordering::Release);
            *looks.next().unwrap()
        };
        goes_down(&mut look, &ended).is_some()
    };
    assert!(!notices(&[true, true, true]));
    assert!(notices(&[true, true, false, true]));
    // The Enter that ended the selection is still down at first.
    assert!(!notices(&[false, false, true, true]));
    assert!(notices(&[false, false, true, false]));
}

#[test]
fn the_first_digit_after_a_short_look_sends() {
    let open = || {
        let mut t = Test::new();
        t.app.translate_from_screen(&ctx(BEHIND), true);
        let now = Instant::now();
        t.captured(now);
        t.step(ReadStep::Done(Ok(read_of(TEXT))), now);
        frame(&mut t.app, &t.window, Vec::new());
        t
    };
    let mut t = open();
    t.app.key_arming.let_pass(Duration::from_millis(400));
    t.press(egui::Key::Num1);
    t.assert_text(TEXT);

    let mut t = open();
    t.app.key_arming.let_pass(Duration::from_millis(500));
    frame(&mut t.app, &t.window, Vec::new());
    t.press(egui::Key::Num1);
    assert_eq!(t.sent(), TEXT);
}

#[test]
fn a_click_works_unless_it_was_meant_for_what_is_covered_now() {
    let mut t = Test::new();
    t.app.translate_from_screen(&ctx(BEHIND), true);
    let start = Instant::now();
    t.captured(start);
    t.step(ReadStep::Done(Ok(read_of(TEXT))), start);
    t.click("Edit text");
    t.assert_text(TEXT);
    assert!(t.app.key_rest.is_some());
    t.app.key_arming.let_pass(Duration::from_millis(300));
    t.click("Edit text");
    assert_eq!(t.state(), "editing_source");
    // And the user can type where they clicked.
    frame(&mut t.app, &t.window, Vec::new());
    frame(&mut t.app, &t.window, vec![egui::Event::Text("!".into())]);
    let AppState::EditingSource { model } = &t.app.app_state else {
        panic!("{}", t.state());
    };
    assert_ne!(model.text, TEXT);
}

#[test]
fn a_message_that_opens_by_itself_ignores_the_keyboard_too() {
    let mut t = Test::new();
    t.app.translate_from_screen(&ctx(BEHIND), true);
    let nothing = ScreenTextError::NothingFound {
        looked_for: Vec::new(),
    };
    t.step(ReadStep::Done(Err(nothing)), Instant::now());
    // Enter would press "Try again", Esc close it.
    t.press(egui::Key::Enter);
    t.press(egui::Key::Escape);
    assert_eq!(t.problem().title, "No text found");
    assert_eq!(t.requests(), 1);
    t.look();
    t.press(egui::Key::Escape);
    assert_eq!(t.state(), "idle");
}

#[test]
fn the_picker_shortcut_makes_the_keyboard_work() {
    let mut t = Test::new();
    t.app.translate_from_screen(&ctx(BEHIND), true);
    let now = Instant::now();
    t.captured(now);
    t.step(ReadStep::Done(Ok(read_of(TEXT))), now);
    t.app.summon_picker(&ctx(BEHIND));
    t.press(egui::Key::Num1);
    assert_eq!(t.sent(), TEXT);
}

/// The reading ends with a text. Returns whether the app asked for the focus.
fn finishes(t: &mut Test, focused: bool, now: Instant) -> bool {
    let AppState::ReadingScreen { gen, .. } = t.app.app_state else {
        panic!("not reading: {}", t.state());
    };
    let done = ReadStep::Done(Ok(read_of(TEXT)));
    t.app.screen.tx.send((gen, done)).unwrap();
    let focus = asks_for_focus(t, focused, now);
    t.assert_text(TEXT);
    assert_eq!(t.app.last_sent_visible, Some(true), "visible in any case");
    assert!(t.app.key_rest.is_some());
    focus
}

#[test]
fn who_has_gone_on_elsewhere_keeps_the_focus() {
    const EDITOR: Option<u64> = Some(1);
    const MAIL: Option<u64> = Some(2);
    let start = Instant::now();
    // In front at the command, at the end of the drag and of the reading.
    let opens_with_focus = |fronts: [Option<u64>; 3]| {
        let mut t = Test::new();
        let show = |t: &Test, front| t.screen.lock().unwrap().front = front;
        show(&t, fronts[0]);
        t.app.translate_from_screen(&ctx(BEHIND), true);
        show(&t, fronts[1]);
        t.captured(start);
        show(&t, fronts[2]);
        let focus = finishes(&mut t, BEHIND, start);
        let told = t.screen.lock().unwrap().shown_without_focus;
        assert_eq!(told, !focus, "{fronts:?}");
        // It stays on top although it doesn't have the focus.
        t.app.handle_focus_change(&ctx(BEHIND));
        assert_eq!(t.app.last_sent_on_top, Some(true));
        // The next time it opens as always.
        t.app.set_window_visible(&ctx(BEHIND), false);
        assert!(!t.screen.lock().unwrap().shown_without_focus);
        focus
    };
    assert!(opens_with_focus([EDITOR, EDITOR, EDITOR]));
    assert!(!opens_with_focus([EDITOR, EDITOR, MAIL]));
    // The drag can bring another window to the front, or the overlay is still
    // closing.
    assert!(opens_with_focus([EDITOR, MAIL, MAIL]));
    assert!(opens_with_focus([EDITOR, MAIL, EDITOR]));
    // Where nobody tells, only the keyboard rests.
    assert!(opens_with_focus([None, None, None]));
    assert!(opens_with_focus([None, None, MAIL]));
    assert!(opens_with_focus([EDITOR, EDITOR, None]));
}

#[test]
fn who_leaves_the_progress_window_keeps_the_focus() {
    let start = Instant::now();
    let slow = start + 2 * PROGRESS_AFTER;
    let reading = |front| {
        let mut t = Test::new();
        t.screen.lock().unwrap().front = Some(1);
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.captured(start);
        t.screen.lock().unwrap().front = Some(front);
        let focus = asks_for_focus(&mut t, BEHIND, slow);
        assert_eq!(t.app.last_sent_visible, Some(true));
        (t, focus)
    };
    // The progress window took the focus and still has it.
    let (mut t, focus) = reading(1);
    assert!(focus);
    t.app.handle_focus_change(&ctx(IN_FRONT));
    t.screen.lock().unwrap().front = Some(99);
    assert!(finishes(&mut t, IN_FRONT, slow));
    // The user went back to the same app and types there.
    let (mut t, _) = reading(1);
    t.blur();
    assert!(!finishes(&mut t, BEHIND, slow));
    // The user had gone on before the progress window came.
    let (mut t, focus) = reading(2);
    assert!(!focus);
    assert!(!finishes(&mut t, BEHIND, slow));
}

/// The user has gone on in another window, so the picker opened without the
/// focus. winit believes that it has it, as it does on X11.
fn opened_behind_the_focus() -> Test {
    let start = Instant::now();
    let mut t = Test::new();
    t.screen.lock().unwrap().front = Some(1);
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.captured(start);
    t.screen.lock().unwrap().front = Some(2);
    assert!(!finishes(&mut t, BEHIND, start));
    t.screen.lock().unwrap().in_front = Some(false);
    t
}

#[test]
fn every_command_gives_the_window_the_focus_it_doesnt_have() {
    type Command = fn(&mut ClipApp, &egui::Context);
    let commands: [(&str, Command); 8] = [
        ("picker", |app, ctx| {
            app.on_hotkey(ctx, HotkeyAction::Prompt)
        }),
        ("history", |app, ctx| {
            app.on_hotkey(ctx, HotkeyAction::History)
        }),
        ("settings", ClipApp::dispatch_open_settings),
        ("glossary", ClipApp::dispatch_edit_glossary),
        ("templates", ClipApp::dispatch_edit_templates),
        ("held work", ClipApp::dispatch_open_held),
        ("hiding the icon", ClipApp::dispatch_hide_tray_request),
        ("clipboard", ClipApp::summon_picker),
    ];
    for (name, command) in commands {
        let mut t = opened_behind_the_focus();
        t.app.hold(held_result());
        let window = t.window.clone();
        frame(&mut t.app, &window, Vec::new());
        assert!(!t.app.window_has_focus(&window), "{name}");
        assert_eq!(t.screen.lock().unwrap().took_focus, 0);
        command(&mut t.app, &window);
        assert_eq!(t.screen.lock().unwrap().took_focus, 1, "{name}");
        assert!(t.app.key_rest.is_none(), "{name}");
        assert_eq!(t.app.last_sent_visible, Some(true), "{name}");

        // As soon as it has the focus, winit is right again.
        t.screen.lock().unwrap().in_front = Some(true);
        frame(&mut t.app, &window, Vec::new());
        assert!(t.app.window_has_focus(&window), "{name}");
        assert!(!t.screen.lock().unwrap().shown_without_focus, "{name}");
    }
}

/// The user isn't in a picker without the focus: Replace and the selection
/// shortcut are meant for the window in front.
#[test]
fn replace_and_the_selection_are_meant_for_the_window_in_front() {
    for (action, state) in [
        (HotkeyAction::Selection, "showing"),
        (HotkeyAction::Replace, "translating_inline"),
    ] {
        let mut t = opened_behind_the_focus();
        t.desktop.lock().unwrap().selection = Some("the selection".into());
        t.app.cfg.ui.confirm_size_threshold = 1000;
        let window = t.window.clone();
        frame(&mut t.app, &window, Vec::new());
        t.app.on_hotkey(&window, action);
        assert_eq!(t.state(), state);
        let replaced = t.app.prompt_model.clipboard_text != TEXT;
        assert_eq!(replaced, action == HotkeyAction::Selection);
    }
}

#[test]
fn a_progress_window_that_only_seems_to_have_the_focus_doesnt_take_it() {
    let start = Instant::now();
    let slow = start + 2 * PROGRESS_AFTER;
    let mut t = Test::new();
    t.screen.lock().unwrap().front = Some(1);
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.captured(start);
    t.screen.lock().unwrap().front = Some(2);
    assert!(!asks_for_focus(&mut t, BEHIND, slow));
    t.screen.lock().unwrap().in_front = Some(false);

    let mut input = egui::RawInput::default();
    assert!(input.focused);
    t.app.preprocess_input(&mut input);
    assert!(!input.focused);
    assert!(!finishes(&mut t, input.focused, slow));
}

// ---------------------------------------------------------------------
// Problems
// ---------------------------------------------------------------------

#[test]
fn every_problem_is_shown_with_its_buttons() {
    let maim = Install {
        what: "maim".into(),
        command: Some("sudo apt install maim".into()),
    };
    let english = || vec!["en".to_string()];
    for error in [
        ScreenTextError::NothingFound {
            looked_for: english(),
        },
        ScreenTextError::Unreadable {
            installed: english(),
        },
        ScreenTextError::NoAccess,
        ScreenTextError::NoCaptureTool(maim.clone()),
        ScreenTextError::NoTextEngine(maim.clone()),
        ScreenTextError::NoTextLanguage(maim),
        ScreenTextError::NoLanguages,
        ScreenTextError::ToolIsOpen,
        ScreenTextError::KeyPressed,
        ScreenTextError::TimedOut,
        ScreenTextError::Failed(Stage::Capture),
    ] {
        let mut t = Test::new();
        t.next(Err(error.clone()));
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.wait();
        let expected = ScreenProblem::new(&error, SYSTEM, false).unwrap();
        assert_eq!(*t.problem(), expected);
        assert!(!t.app.prompt_model.is_armed());
        // Follow the advice elsewhere, come back, and try again.
        t.blur();
        assert_eq!(*t.problem(), expected);
        t.next(Ok(read_of(TEXT)));
        t.app.on_screen_action(&ctx(IN_FRONT), ScreenAction::Start);
        t.wait();
        t.assert_text(TEXT);
    }
}

#[test]
fn permission_is_explained_before_the_system_asks() {
    let mut t = Test::new();
    t.screen.lock().unwrap().no_access = true;
    t.app.translate_from_screen(&ctx(BEHIND), true);
    assert_eq!(t.problem().title, "Allow clipt9n to read the screen");
    assert_eq!(t.requests(), 0);
    assert_eq!(t.screen.lock().unwrap().asked_for_access, 0);

    t.app
        .on_screen_action(&ctx(IN_FRONT), ScreenAction::AllowAccess);
    assert_eq!(t.screen.lock().unwrap().asked_for_access, 1);
    assert_eq!(t.problem().title, "Screen access is still off");

    // macOS may go on saying no after the user allowed it, so it is tried.
    t.next(Ok(read_of(TEXT)));
    t.app.on_screen_action(&ctx(IN_FRONT), ScreenAction::Start);
    t.wait();
    t.assert_text(TEXT);
    // A picture without the windows has no text.
    t.next(Err(ScreenTextError::NothingFound {
        looked_for: vec!["en".into()],
    }));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    assert_eq!(t.problem().title, "Screen access is still off");
}

#[test]
fn the_other_buttons_of_a_problem() {
    let mut t = Test::new();
    t.next(Err(ScreenTextError::NoCaptureTool(Install {
        what: "maim".into(),
        command: Some("sudo apt install maim".into()),
    })));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    t.app
        .on_screen_action(&ctx(IN_FRONT), ScreenAction::CopyCommand);
    assert_eq!(
        t.desktop.lock().unwrap().writes,
        ["sudo apt install maim".to_string()]
    );
    assert_eq!(
        t.app.prompt_model.notice.as_deref(),
        Some("Command copied.")
    );
    // The notice comes above the buttons, and the first keeps the keyboard.
    for _ in 0..2 {
        let focused = frame_focus(&mut t.app, &t.window, Vec::new());
        assert_eq!(focused.as_deref(), Some("Copy command"));
    }
    t.app
        .on_screen_action(&ctx(IN_FRONT), ScreenAction::OpenLanguageSettings);
    assert_eq!(t.screen.lock().unwrap().opened_languages, 1);
}

#[test]
fn a_message_is_no_obstacle_for_the_picker_shortcut() {
    let mut t = Test::new();
    t.next(Err(ScreenTextError::TimedOut));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
    assert_eq!(t.app.prompt_model.clipboard_text, "from the clipboard");
    assert_eq!(t.app.prompt_model.source_kind, SourceKind::Clipboard);
    assert!(t.app.prompt_model.is_armed());
    t.blur();
    assert_eq!(t.state(), "idle", "a clipboard picker closes as ever");
}

// ---------------------------------------------------------------------
// The text waits
// ---------------------------------------------------------------------

#[test]
fn a_screen_text_survives_a_click_elsewhere() {
    let mut t = Test::with_text(TEXT);
    t.blur();
    t.assert_text(TEXT);
    assert_eq!(t.app.last_sent_on_top, Some(false), "but it doesn't float");
    t.app.prompt_model.source_edited = true;
    t.blur();
    t.assert_text(TEXT);
    // Also behind the list of held work.
    t.app.open_held_list(true);
    t.blur();
    assert_eq!(t.state(), "showing_held");

    let mut t = Test::with_size_question();
    t.blur();
    assert_eq!(t.state(), "confirming_size");
    assert_eq!(t.app.last_sent_on_top, Some(false));

    for kind in [SourceKind::Clipboard, SourceKind::Selection] {
        assert_eq!(blur_action(&AppState::Showing, kind), BlurAction::Dismiss);
    }
    // A question about held work is not about the text in the picker.
    let AppState::ConfirmingSize {
        job,
        char_count,
        preview,
        ..
    } = t.app.app_state
    else {
        panic!();
    };
    let work = HeldWork {
        id: 1,
        job: job.clone(),
        kind: HeldKind::Result {
            text: "done".into(),
            html: None,
            reason: None,
            findings: Vec::new(),
            draft: Box::default(),
        },
    };
    let retry = AppState::ConfirmingSize {
        job,
        char_count,
        preview,
        parts: None,
        custom_draft: None,
        retry_of: Some(Box::new(work)),
    };
    assert_eq!(blur_action(&retry, SourceKind::Screen), BlurAction::Later);
}

#[test]
fn closing_the_window_closes_an_unedited_text_only() {
    let mut t = Test::with_text(TEXT);
    native_close(&mut t.app, &egui::Context::default());
    assert_eq!(t.state(), "idle");
    assert_eq!(t.app.activated_pids, [USERS_APP]);
    let mut t = Test::with_text(TEXT);
    t.app.prompt_model.source_edited = true;
    native_close(&mut t.app, &egui::Context::default());
    t.assert_text(TEXT);
    let closes = "Your edited text is still open. Esc closes it.";
    assert_eq!(t.app.prompt_model.notice.as_deref(), Some(closes));
    // The list of held work belongs to the picker it was opened from.
    let mut t = Test::with_text(TEXT);
    t.app.open_held_list(true);
    native_close(&mut t.app, &egui::Context::default());
    assert_eq!(t.state(), "idle");
}

#[test]
fn quit_says_why_it_waits_for_an_edited_text() {
    let mut t = Test::with_text(TEXT);
    t.app.prompt_model.source_edited = true;
    t.app.request_quit(&ctx(BEHIND));
    t.assert_text(TEXT);
    assert!(!t.app.quitting);
    assert!(t.app.prompt_model.notice.is_some());

    let mut t = Test::with_text(TEXT);
    t.app.edit_screen_text();
    let AppState::EditingSource { model } = &mut t.app.app_state else {
        panic!("{}", t.state());
    };
    assert_eq!(model.notice, None);
    model.text = "Edited".into();
    t.app.request_quit(&ctx(BEHIND));
    let AppState::EditingSource { model } = &t.app.app_state else {
        panic!("{}", t.state());
    };
    assert_eq!(model.notice, Some("Your edited text is still open."));
}

/// It exists nowhere else, so it must not go with the question or the job.
#[test]
fn cancelling_what_was_sent_brings_the_text_back() {
    for edited in [false, true] {
        let mut t = Test::with_size_question();
        t.app.prompt_model.source_edited = edited;
        t.press(egui::Key::Escape);
        t.assert_text(TEXT);
        assert_eq!(t.app.prompt_model.source_edited, edited);
        assert_eq!(t.app.last_sent_visible, Some(true));

        let mut t = Test::with_text(TEXT);
        t.app.prompt_model.source_edited = edited;
        t.press(egui::Key::Num1);
        assert_eq!(t.state(), "translating");
        t.press(egui::Key::Escape);
        t.assert_text(TEXT);
        // And it can be sent again.
        t.app.last_translation_at = None;
        t.press(egui::Key::Num1);
        assert_eq!(t.state(), "translating");
    }
    // A text from the clipboard is still there, so the window closes as ever.
    let mut t = Test::new();
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
    t.press(egui::Key::Num1);
    assert_eq!(t.state(), "translating");
    t.press(egui::Key::Escape);
    assert_eq!(t.state(), "idle");
}

/// A password manager clears the clipboard after a while.
#[test]
fn an_emptied_clipboard_doesnt_drop_the_text() {
    for mut t in resting() {
        let before = t.state();
        t.blur();
        let mut desktop = t.desktop.lock().unwrap();
        desktop.text = None;
        desktop.revision = desktop.revision.map(|n| n + 1);
        drop(desktop);
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
        assert_eq!(t.state(), before);
        assert_eq!(t.app.prompt_model.clipboard_text, TEXT);
    }
}

#[test]
fn a_large_text_asks_and_says_what_it_is() {
    let mut t = Test::with_size_question();
    let labels = t.labels();
    let chars = TEXT.chars().count();
    let expected = format!("Large screen text — {chars} characters");
    assert!(labels.contains(&expected), "{labels:?}");
    t.app
        .apply_size_confirm(&ctx(IN_FRONT), SizeConfirmOutcome::Confirm);
    assert_eq!(t.sent(), TEXT);
}

/// Translate the text, and take in the result.
fn finish(t: &mut Test) {
    t.app.dispatch(&ctx(IN_FRONT), 1);
    let AppState::Translating { gen, job, .. } = &t.app.app_state else {
        panic!("{}", t.state());
    };
    let outcome = TranslationOutcome {
        result: Ok("The lift is out of order today.".into()),
        gen: *gen,
        job: job.clone(),
        target: None,
    };
    t.app.handle_translation_done(outcome, &ctx(IN_FRONT));
}

/// A picture that was copied is a copy, an emptied clipboard isn't, nor one
/// that was emptied by copying nothing.
#[test]
fn only_an_emptied_clipboard_takes_the_result_all_the_same() {
    for (text, non_text, copied) in [
        (None, ClipboardPrint::Empty, true),
        (Some(String::new()), ClipboardPrint::Empty, true),
        (None, ClipboardPrint::Other(7), false),
    ] {
        for revision in [None, Some(1)] {
            let mut t = Test::new();
            t.desktop.lock().unwrap().revision = revision;
            t.next(Ok(read_of(TEXT)));
            t.app.translate_from_screen(&ctx(BEHIND), true);
            t.wait();
            let mut desktop = t.desktop.lock().unwrap();
            desktop.text = text.clone();
            desktop.non_text = Some(non_text.clone());
            desktop.revision = revision.map(|n| n + 1);
            drop(desktop);
            t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
            t.assert_text(TEXT);
            finish(&mut t);
            let writes = t.desktop.lock().unwrap().writes.len();
            assert_eq!(writes == 1, copied, "{non_text:?} {revision:?}");
        }
    }
}

#[test]
fn a_copy_made_later_wins() {
    // While the picker is open.
    let mut t = Test::with_text(TEXT);
    t.copy("newer");
    finish(&mut t);
    assert!(t.desktop.lock().unwrap().writes.is_empty());
    // While the text was being read.
    let mut t = Test::new();
    t.app.translate_from_screen(&ctx(BEHIND), true);
    let now = Instant::now();
    t.captured(now);
    t.copy("newer");
    t.step(ReadStep::Done(Ok(read_of(TEXT))), now);
    t.assert_text(TEXT);
    finish(&mut t);
    assert!(t.desktop.lock().unwrap().writes.is_empty());
    let AppState::ShowingResult { item, banner } = &t.app.app_state else {
        panic!("{} {:?}", t.state(), held_kinds(&t.app));
    };
    assert!(matches!(item.kind, HeldKind::Result { .. }));
    assert_eq!(banner.as_deref(), Some(CLIPBOARD_CHANGED));
    // Without one, the result goes to the clipboard.
    let mut t = Test::with_text(TEXT);
    finish(&mut t);
    assert_eq!(t.desktop.lock().unwrap().writes.len(), 1);
    assert_eq!(t.app.activated_pids, [USERS_APP]);
}

/// From here on it is a result like any other: the picker keeps only what
/// concerns the source.
#[test]
fn a_result_with_a_warning_is_reviewed_like_any_other() {
    let mut t = Test::with_text(TEXT);
    t.app.dispatch(&ctx(IN_FRONT), 1);
    let answer = |t: &mut Test, text: &str, findings: Vec<Finding>| {
        let AppState::Translating { gen, job, .. } = &t.app.app_state else {
            panic!("{}", t.state());
        };
        let outcome = TranslationOutcome {
            result: Ok(Translated {
                findings,
                ..text.into()
            }),
            gen: *gen,
            job: job.clone(),
            target: None,
        };
        t.app.handle_translation_done(outcome, &ctx(IN_FRONT));
        t.look_for(Duration::from_millis(600));
    };
    let missing = Finding {
        issue: Issue::Missing,
        near: None,
    };
    answer(&mut t, "The lift is out of order.", vec![missing]);
    assert_eq!(t.state(), "showing_result");
    assert!(t.desktop.lock().unwrap().writes.is_empty());

    // A click elsewhere holds it, with the text that was read.
    t.blur();
    assert_eq!(t.state(), "idle");
    let item = t.app.held.remove(0);
    assert_eq!(item.job.source_text, TEXT);
    t.app.show_item(item, None);
    t.look_for(Duration::from_millis(600));

    // Edited, and changed by the service: the text on screen is sent, and
    // cancelling that leads back here, not to the picker.
    let text = |t: &Test| match &t.app.app_state {
        AppState::ShowingResult { item, .. } => item.text().unwrap().to_string(),
        other => panic!("{}", other.label()),
    };
    t.types("e");
    t.types("x");
    t.press(egui::Key::Escape);
    let edited = "xThe lift is out of order.";
    assert_eq!(text(&t), edited);
    for cancel in [true, false] {
        t.app.last_translation_at = None;
        t.types("f");
        assert_eq!(t.sent(), edited);
        if cancel {
            t.press(egui::Key::Escape);
            assert_eq!(text(&t), edited);
            t.look_for(Duration::from_millis(600));
        }
    }
    answer(&mut t, "The elevator is currently unavailable.", Vec::new());
    t.press(egui::Key::Enter);
    let written = t.desktop.lock().unwrap().writes.clone();
    assert_eq!(written, ["The elevator is currently unavailable."]);
    assert_eq!(t.state(), "idle");
}

#[test]
fn the_log_says_nothing_about_the_text() {
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let read_twice = || {
        let mut t = Test::with_text(TEXT);
        t.next(Err(ScreenTextError::TimedOut));
        t.app.translate_from_screen(&ctx(BEHIND), true);
        t.wait();
    };
    // `tracing` asks who listens when a message is first reached. If another
    // test got there while this one listens, the answer would be nobody.
    read_twice();
    let log = Log::default();
    let sink = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || sink.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, read_twice);
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(log.contains("text read from the screen"), "{log}");
    for word in TEXT.split_whitespace() {
        assert!(!log.contains(word), "{word} in {log}");
    }
}

// ---------------------------------------------------------------------
// One shortcut at a time, with a screen text in the background
// ---------------------------------------------------------------------

/// Each kind of view a screen text can rest in.
fn resting() -> [Test; 4] {
    let mut held = Test::with_text(TEXT);
    held.app.open_held_list(true);
    let mut memory = Test::with_text(TEXT);
    memory.app.show_earlier(&ctx(IN_FRONT));
    let picker = Test::with_text(TEXT);
    [picker, Test::with_size_question(), held, memory]
}

/// The window of the memory opens from the picker and leads back to it.
#[test]
fn a_screen_text_waits_behind_the_memory() {
    for edited in [false, true] {
        let open = || {
            let mut t = Test::with_text(TEXT);
            t.app.prompt_model.source_edited = edited;
            t.app.show_earlier(&t.window.clone());
            frame(&mut t.app, &t.window.clone(), vec![]);
            assert_eq!(t.state(), "showing_memory");
            t
        };
        let mut t = open();
        t.blur();
        assert_eq!(t.state(), "showing_memory");
        t.press(egui::Key::Escape);
        t.assert_text(TEXT);
        assert_eq!(t.app.prompt_model.source_edited, edited);
        assert_eq!(t.app.last_sent_visible, Some(true));
        // What it leads to is as ever, back to the user's app.
        t.app.last_translation_at = None;
        t.press(egui::Key::Num1);
        assert_eq!(t.state(), "translating");
        assert_eq!(t.app.previous_app_pid, Some(USERS_APP));

        let mut t = open();
        native_close(&mut t.app, &ctx(IN_FRONT));
        frame(&mut t.app, &t.window.clone(), vec![]);
        t.assert_text(TEXT);
    }
    // An edited text doesn't make way.
    let mut t = Test::with_text(TEXT);
    t.app.prompt_model.source_edited = true;
    t.app.show_earlier(&ctx(IN_FRONT));
    t.app.summon_history(&ctx(IN_FRONT));
    assert_eq!(t.state(), "showing_memory");
    t.copy("just copied");
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
    assert_eq!(t.state(), "showing_memory");
    t.app.request_quit(&ctx(BEHIND));
    t.assert_text(TEXT);
    let notice = t.app.prompt_model.notice.as_deref();
    assert_eq!(
        notice,
        Some("Your edited text is still open. Esc closes it.")
    );

    // A text from the clipboard waits as well, until another one is copied.
    for is_newer in [false, true] {
        let mut t = Test::new();
        t.copy("copied before");
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
        t.app.previous_app_pid = Some(USERS_APP);
        t.app.show_earlier(&t.window.clone());
        frame(&mut t.app, &t.window.clone(), vec![]);
        t.blur();
        assert_eq!(t.state(), "showing_memory");
        if is_newer {
            t.copy("copied since");
        }
        t.press(egui::Key::Escape);
        if is_newer {
            assert_eq!(t.state(), "idle");
            continue;
        }
        assert_eq!(t.state(), "showing");
        assert_eq!(t.app.prompt_model.clipboard_text, "copied before");
        t.app.last_translation_at = None;
        t.press(egui::Key::Num1);
        assert_eq!(t.sent(), "copied before");
        assert_eq!(t.app.previous_app_pid, Some(USERS_APP));
    }
}

#[test]
fn picker_shortcut_brings_an_unedited_text_back_until_something_is_copied() {
    for mut t in resting() {
        let before = t.state();
        t.blur();
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
        assert_eq!(t.state(), before);
        assert_eq!(t.app.prompt_model.clipboard_text, TEXT);
        t.copy("just copied");
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
        assert_eq!(t.state(), "showing");
        assert_eq!(t.app.prompt_model.clipboard_text, "just copied");
        t.app.cfg.ui.confirm_size_threshold = 1000;
        t.app.last_translation_at = None;
        t.press(egui::Key::Num2);
        assert_eq!(t.sent(), "just copied");
    }
}

#[test]
fn an_unknown_clipboard_keeps_the_text() {
    for mut t in resting() {
        t.app.source_mark = ClipboardMark::default();
        t.copy("just copied");
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
        assert_eq!(t.app.prompt_model.clipboard_text, TEXT);
    }
}

#[test]
fn clipboard_changed_needs_to_know_both_sides() {
    let mut t = Test::new();
    let print = |text: &str| ClipboardMark {
        revision: None,
        print: Some(ClipboardPrint::Text(text.into())),
    };
    let revision = |n| ClipboardMark {
        revision: Some(n),
        print: None,
    };
    assert!(!t.app.clipboard_changed(&revision(1)));
    assert!(t.app.clipboard_changed(&revision(2)));
    assert!(!t.app.clipboard_changed(&print("from the clipboard")));
    assert!(t.app.clipboard_changed(&print("something else")));
    assert!(!t.app.clipboard_changed(&ClipboardMark::default()));
    t.desktop.lock().unwrap().revision = None;
    assert!(!t.app.clipboard_changed(&revision(1)));
    t.desktop.lock().unwrap().text = None;
    assert!(!t.app.clipboard_changed(&print("something else")));
}

#[test]
fn with_the_focus_in_our_window_the_users_app_is_remembered() {
    for mut t in resting() {
        t.copy("just copied");
        t.app.on_hotkey(&ctx(IN_FRONT), HotkeyAction::Prompt);
        assert_eq!(t.app.prompt_model.clipboard_text, "just copied");
        assert_eq!(t.app.previous_app_pid, Some(USERS_APP));
    }
}

#[test]
fn selection_shortcut_passes_a_resting_text() {
    for mut t in resting() {
        t.desktop.lock().unwrap().selection = Some("the selection".into());
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Selection);
        assert_eq!(t.state(), "showing");
        assert_eq!(t.app.prompt_model.source_kind, SourceKind::Selection);
        assert_eq!(t.app.prompt_model.clipboard_text, "the selection");
    }
}

#[test]
fn replace_shortcut_passes_a_resting_text() {
    for mut t in resting() {
        t.desktop.lock().unwrap().selection = Some("the selection".into());
        t.app.cfg.ui.confirm_size_threshold = 1000;
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Replace);
        assert_eq!(t.state(), "translating_inline");
        assert_eq!(t.app.last_sent_visible, Some(false));
    }
}

/// The rows of a text that is open keep their numbers, unless the list was
/// read again for a shortcut.
#[test]
fn a_changed_list_is_the_one_that_is_shown() {
    let mut t = Test::with_text(TEXT);
    t.write_actions(&(own_action("One") + &own_action("Two")));
    t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Prompt);
    assert_eq!(t.app.prompt_model.actions.len(), 8);
    t.app
        .past_screen_text(&ctx(BEHIND), |app| app.refresh_actions());
    t.assert_text(TEXT);
    assert_eq!(t.app.prompt_model.actions.len(), 2);
    t.look();
    t.press(egui::Key::Num2);
    assert_eq!(t.app.state.last_action.as_deref(), Some("Two"));

    // The next reading has the list as it is by then.
    let mut t = Test::new();
    t.write_actions(&own_action("One"));
    t.next(Ok(read_of(TEXT)));
    t.app.translate_from_screen(&ctx(BEHIND), true);
    t.wait();
    assert_eq!(t.app.prompt_model.actions.len(), 1);
}

#[test]
fn a_large_selection_to_replace_is_not_taken_for_the_screen_text() {
    for mut t in resting() {
        t.desktop.lock().unwrap().selection = Some("the selection".into());
        t.app.cfg.ui.confirm_size_threshold = 10;
        t.app.last_translation_at = None;
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Replace);
        let AppState::ConfirmingSize { job, .. } = &t.app.app_state else {
            panic!("{}", t.state());
        };
        assert_eq!(job.source_text, "the selection");
        assert!(job.replaces);
        assert_eq!(t.app.prompt_model.source_kind, SourceKind::Selection);
        assert_eq!(t.app.prompt_model.source_note, None);
        assert_eq!(t.desktop.lock().unwrap().pastes, 0);
    }
}

#[test]
fn a_shortcut_that_does_nothing_leaves_everything_as_it_was() {
    for mut t in resting() {
        let state = t.state();
        let mark = t.app.source_mark.clone();
        // No selection to replace.
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::Replace);
        assert_eq!(t.state(), state);
        assert_eq!(t.app.prompt_model.clipboard_text, TEXT);
        assert_eq!(t.app.prompt_model.source_kind, SourceKind::Screen);
        assert_eq!(t.app.source_mark, mark);
        assert_eq!(t.app.previous_app_pid, Some(USERS_APP));
        // One that gets as far as taking another source, and then fails.
        t.app.past_screen_text(&ctx(BEHIND), |app| {
            app.prompt_model.forget_screen();
            app.prompt_model.clipboard_text = "the selection".into();
            app.source_mark = ClipboardMark::default();
            app.previous_app_pid = None;
        });
        assert_eq!(t.state(), state);
        assert_eq!(t.app.prompt_model.clipboard_text, TEXT);
        assert_eq!(t.app.prompt_model.source_kind, SourceKind::Screen);
        assert_eq!(t.app.source_mark, mark);
        assert_eq!(t.app.previous_app_pid, Some(USERS_APP));
    }
}

#[test]
fn with_the_focus_in_our_window_there_is_no_selection_to_take() {
    for mut t in resting() {
        let state = t.state();
        t.desktop.lock().unwrap().selection = Some("the selection".into());
        for action in [HotkeyAction::Selection, HotkeyAction::Replace] {
            t.app.on_hotkey(&ctx(IN_FRONT), action);
            assert_eq!(t.state(), state);
            assert_eq!(t.app.prompt_model.clipboard_text, TEXT);
        }
        assert_eq!(t.desktop.lock().unwrap().restores, 0, "nothing captured");
    }
}

// ---------------------------------------------------------------------
// Editing the text
// ---------------------------------------------------------------------

impl Test {
    /// The editor, opened with the keyboard.
    fn with_editor() -> Self {
        let mut t = Self::with_text(TEXT);
        frame(&mut t.app, &t.window, vec![]);
        tab_to(&mut t.app, &t.window, "Edit text");
        t.press(egui::Key::Enter);
        assert_eq!(t.state(), "editing_source");
        // The field takes the keyboard.
        frame(&mut t.app, &t.window, vec![]);
        t
    }

    fn type_text(&mut self, text: &str) {
        frame(
            &mut self.app,
            &self.window,
            vec![egui::Event::Text(text.into())],
        );
    }
}

#[test]
fn every_way_out_of_the_editor_keeps_the_text() {
    type Leave = fn(&mut Test);
    let ways: [(&str, Leave); 4] = [
        ("Esc", |t| t.press(egui::Key::Escape)),
        ("Cmd+Enter", |t| {
            for pressed in [true, false] {
                let enter = key_event(egui::Key::Enter, pressed, egui::Modifiers::COMMAND);
                frame(&mut t.app, &t.window, vec![enter]);
            }
        }),
        ("Done", |t| {
            tab_to(&mut t.app, &t.window, "Done");
            t.press(egui::Key::Enter);
        }),
        ("closing the window", |t| {
            native_close(&mut t.app, &egui::Context::default());
        }),
    ];
    let edited = format!("Achtung: {TEXT}");
    for (name, leave) in ways {
        let mut t = Test::with_editor();
        // Typing starts at the beginning of the text.
        t.type_text("Achtung: ");
        leave(&mut t);
        t.assert_text(&edited);
        assert!(t.app.prompt_model.source_edited, "{name}");
        t.press(egui::Key::Num1);
        assert_eq!(t.sent(), edited, "{name}");
    }
}

#[test]
fn shift_tab_leads_back_to_the_button() {
    let mut t = Test::with_text(TEXT);
    frame(&mut t.app, &t.window, vec![]);
    let shift = egui::Modifiers::SHIFT;
    let mut focused = |events| frame_focus(&mut t.app, &t.window, events);
    // As with a real keyboard: Shift goes down first and up last, and each
    // of it is a pass of its own.
    let mut names = Vec::new();
    for _ in 0..2 {
        focused(vec![egui::Event::ModifiersChanged(shift)]);
        focused(vec![key_event(egui::Key::Tab, true, shift)]);
        focused(vec![key_event(egui::Key::Tab, false, shift)]);
        focused(vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
        names.push(focused(vec![]).unwrap_or_default());
    }
    assert_eq!(names, ["Review before copying", "Edit text"]);
}

#[test]
fn letters_and_digits_in_the_editor_are_text() {
    let mut t = Test::with_editor();
    for (key, text) in [(egui::Key::Num1, "1"), (egui::Key::Enter, "\n")] {
        let press = key_event(key, true, egui::Modifiers::NONE);
        let mut events = vec![press];
        if key != egui::Key::Enter {
            events.push(egui::Event::Text(text.into()));
        }
        frame(&mut t.app, &t.window, events);
        let release = key_event(key, false, egui::Modifiers::NONE);
        frame(&mut t.app, &t.window, vec![release]);
    }
    assert_eq!(t.state(), "editing_source");
    t.press(egui::Key::Escape);
    t.assert_text(&format!("1\n{TEXT}"));
}

#[test]
fn a_look_into_the_editor_is_no_edit() {
    let mut t = Test::with_editor();
    t.press(egui::Key::Escape);
    t.assert_text(TEXT);
    assert!(!t.app.prompt_model.source_edited);
    assert!(t.app.screen_source_rests());
    // What was typed and taken back is none either.
    let mut t = Test::with_editor();
    t.type_text("x");
    t.press(egui::Key::Backspace);
    t.press(egui::Key::Escape);
    t.assert_text(TEXT);
    assert!(!t.app.prompt_model.source_edited);
}

#[test]
fn language_and_glossary_follow_the_edited_text() {
    let mut t = Test::with_text(TEXT);
    assert_eq!(t.app.prompt_model.detected_lang.as_deref(), Some("de"));
    t.app.edit_screen_text();
    let AppState::EditingSource { model } = &mut t.app.app_state else {
        panic!();
    };
    model.text = "The lift is out of order today. Please use the stairs instead.".into();
    t.press(egui::Key::Escape);
    assert_eq!(t.app.prompt_model.detected_lang.as_deref(), Some("en"));
}

#[test]
fn a_text_that_was_deleted_leaves_the_empty_picker() {
    let mut t = Test::with_text(TEXT);
    t.app.prompt_model.source_edited = true;
    t.app.prompt_model.source_note = Some("Some text may be missing.".into());
    t.app.edit_screen_text();
    let AppState::EditingSource { model } = &mut t.app.app_state else {
        panic!();
    };
    model.text = " \n".into();
    t.press(egui::Key::Escape);
    t.assert_text("");
    assert!(!t.app.prompt_model.is_armed());
    assert_eq!(t.app.prompt_model.source_note, None);
    // Its button starts a new selection.
    t.next(Ok(read_of("another text")));
    t.app.on_screen_action(&ctx(IN_FRONT), ScreenAction::Start);
    t.wait();
    t.assert_text("another text");
}

#[test]
fn the_editor_stays_open_behind_other_windows() {
    let mut t = Test::with_editor();
    t.type_text("Achtung: ");
    t.blur();
    assert_eq!(t.state(), "editing_source");
    assert_eq!(t.app.last_sent_on_top, Some(false));
    // Nor does a new selection take its place.
    t.app.translate_from_screen(&ctx(BEHIND), true);
    assert_eq!(t.state(), "editing_source");
    assert_eq!(t.requests(), 1);
}

fn held_result() -> HeldWork {
    HeldWork {
        id: 1,
        job: super::flow_tests::job("something else", false),
        kind: HeldKind::Result {
            text: "done".into(),
            html: None,
            reason: None,
            findings: Vec::new(),
            draft: Box::default(),
        },
    }
}

#[test]
fn an_edited_text_is_not_lost_to_held_work() {
    let mut t = Test::with_text(TEXT);
    t.app.hold(held_result());
    let label = t.app.held_button_label().unwrap();
    assert!(t.labels().contains(&label));
    t.app.prompt_model.source_edited = true;
    assert!(!t.labels().contains(&label));
    // The tray's way there is closed by the guard.
    t.app.dispatch_open_held(&ctx(BEHIND));
    t.assert_text(TEXT);
}

/// Everything the user can have typed for a screen text.
fn typed() -> Vec<Test> {
    let mut edited = Test::with_text(TEXT);
    edited.app.prompt_model.source_edited = true;
    let mut edited_question = Test::with_size_question();
    edited_question.app.prompt_model.source_edited = true;
    let mut editor = Test::with_text(TEXT);
    editor.app.edit_screen_text();
    let custom = || {
        let mut t = Test::with_text(TEXT);
        t.app.dispatch(&ctx(IN_FRONT), 8);
        let AppState::EnteringCustom { model } = &mut t.app.app_state else {
            panic!();
        };
        model.instruction = "make it rhyme".into();
        t
    };
    let mut draft_question = custom();
    draft_question.app.cfg.ui.confirm_size_threshold = 10;
    let AppState::EnteringCustom { model } = draft_question.app.app_state.clone() else {
        panic!();
    };
    let job = super::flow_tests::job(TEXT, false);
    draft_question
        .app
        .submit_job(&ctx(IN_FRONT), job, Some(model), None);
    assert_eq!(draft_question.state(), "confirming_size");
    vec![edited, edited_question, editor, custom(), draft_question]
}

#[test]
fn what_the_user_typed_comes_to_the_front_of_every_shortcut() {
    for mut t in typed() {
        let state = format!("{:?}", t.app.app_state);
        t.copy("just copied");
        t.desktop.lock().unwrap().selection = Some("the selection".into());
        t.blur();
        for action in [
            HotkeyAction::Prompt,
            HotkeyAction::Selection,
            HotkeyAction::Replace,
            HotkeyAction::History,
        ] {
            for place in [BEHIND, IN_FRONT] {
                t.app.has_been_focused = true;
                t.app.on_hotkey(&ctx(place), action);
                assert_eq!(format!("{:?}", t.app.app_state), state, "{action:?}");
                assert_eq!(t.app.prompt_model.clipboard_text, TEXT);
                assert_eq!(t.app.last_sent_visible, Some(true));
            }
        }
        assert_eq!(t.desktop.lock().unwrap().restores, 0, "nothing captured");
        assert!(t.app.guard_open_work(&ctx(BEHIND), "test"));
    }
}

#[test]
fn settings_and_history_take_the_place_of_an_unedited_text() {
    for mut t in resting() {
        t.app.on_hotkey(&ctx(BEHIND), HotkeyAction::History);
        assert_eq!(t.state(), "showing_history");
    }
}
