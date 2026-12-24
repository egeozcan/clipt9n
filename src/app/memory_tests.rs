//! The translation memory in the app: its states, the window, and that
//! nothing happens while it is off.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::flow_tests::{ctx, frame, frame_focus, key_event, new_app, tab_to};
use super::memory::{AppMemory, MemoryState};
use super::*;
use crate::memory::examples::{corrected, sentence};
use crate::memory::store_tests::{Keys, LONG};
use crate::memory::{Entry, Event, Memory, MemoryError};
use crate::ui::memory::{Attempt, MemoryModel, Notice, Status};

const SWITCH: &str = "Remember the texts you copy from Review";

struct Rig {
    dir: tempfile::TempDir,
    app: ClipApp,
    keys: Arc<Keys>,
    ctx: egui::Context,
}

impl Rig {
    fn new() -> Self {
        let (dir, mut app, _) = new_app();
        let keys = Keys::beside(&dir.path().join("memory.db"));
        app.memory = AppMemory::new(&app.cfg_path, Arc::clone(&keys) as _, &app.repaint_ctx);
        Self {
            dir,
            app,
            keys,
            ctx: ctx(),
        }
    }

    /// Turned on, with `entries`.
    fn with(entries: Vec<Entry>) -> Self {
        let mut rig = Self::new();
        rig.app.memory.turn_on();
        rig.settle();
        rig.learn(entries);
        rig
    }

    /// As after quitting and starting the app.
    fn start_again(&mut self) {
        self.app.memory.close();
        self.app.memory = self.fresh();
        self.settle();
    }

    fn fresh(&self) -> AppMemory {
        let keys = Arc::clone(&self.keys) as _;
        AppMemory::new(&self.app.cfg_path, keys, &self.app.repaint_ctx)
    }

    fn until(&mut self, done: impl Fn(&AppMemory) -> bool) {
        let start = Instant::now();
        while !done(&self.app.memory) {
            assert!(start.elapsed() < LONG, "{:?}", self.status());
            std::thread::sleep(Duration::from_millis(2));
            self.app.drain_memory();
        }
    }

    fn settle(&mut self) {
        self.until(|memory| !matches!(memory.state, MemoryState::Opening));
    }

    fn memory(&self) -> &Arc<Memory> {
        match &self.app.memory.state {
            MemoryState::On(memory) => memory,
            _ => panic!("{:?}", self.status()),
        }
    }

    /// Store `entries` as if they were copied now.
    fn learn(&self, mut entries: Vec<Entry>) {
        let now = memory::now();
        for entry in &mut entries {
            (entry.created, entry.used) = (now, now);
        }
        self.memory()
            .remember(entries, false, now, self.memory().deletions());
    }

    fn status(&self) -> Status {
        self.app.memory.status()
    }

    fn open_window(&mut self) {
        let ctx = self.ctx.clone();
        self.app.summon_memory(&ctx);
        self.frame(vec![]);
        self.frame(vec![]);
    }

    fn frame(&mut self, events: Vec<egui::Event>) {
        self.app.drain_memory();
        frame(&mut self.app, &self.ctx, events);
    }

    fn press(&mut self, key: egui::Key) {
        self.press_with(key, egui::Modifiers::NONE);
    }

    fn press_with(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        for pressed in [true, false] {
            self.frame(vec![key_event(key, pressed, modifiers)]);
        }
    }

    /// Reach a control with Tab and press it.
    fn push(&mut self, label: &str) {
        tab_to(&mut self.app, &self.ctx, label);
        self.press(egui::Key::Space);
    }

    fn model(&self) -> &MemoryModel {
        match &self.app.app_state {
            AppState::ShowingMemory { model, .. } => model,
            other => panic!("the window is closed: {}", other.label()),
        }
    }

    fn sources(&self) -> Vec<String> {
        let entries = self.memory().entries();
        entries.iter().map(|(_, e)| e.source.clone()).collect()
    }
}

fn contract() -> Vec<Entry> {
    vec![
        corrected(
            "Der Mietvertrag endet. Die Kaution bleibt.",
            "The lease ends. The deposit stays.",
        ),
        sentence("Der Mietvertrag endet.", "The lease ends."),
    ]
}

#[test]
fn while_it_is_off_there_is_no_file_and_no_question_to_the_keychain() {
    let mut rig = Rig::new();
    assert_eq!(rig.status(), Status::Off { stored: 0 });
    rig.open_window();
    rig.press(egui::Key::Escape);
    let ctx = rig.ctx.clone();
    rig.app.quit_now(&ctx);
    assert!(!rig.dir.path().join("memory.db").exists());
    assert_eq!(rig.keys.calls(), 0);
}

#[test]
fn turned_on_in_the_window_it_is_on_at_the_next_start() {
    let mut rig = Rig::new();
    rig.open_window();
    rig.push(SWITCH);
    rig.settle();
    assert_eq!(rig.status(), Status::On { stored: 0 });
    rig.learn(contract());
    rig.frame(vec![]);
    assert_eq!(rig.model().status, Status::On { stored: 2 });
    assert!(rig.model().selected().is_some(), "the list follows");

    // Quitting waits for what is still to be written.
    let ctx = rig.ctx.clone();
    rig.app.quit_now(&ctx);
    rig.app.memory = rig.fresh();
    rig.settle();
    assert_eq!(rig.status(), Status::On { stored: 2 });
}

#[test]
fn without_a_keychain_it_stays_off_and_says_why() {
    let mut rig = Rig::new();
    rig.keys.lock();
    rig.open_window();
    rig.push(SWITCH);
    rig.settle();
    rig.frame(vec![]);
    let model = rig.model();
    assert_eq!(model.status, Status::Off { stored: 0 });
    assert!(matches!(
        model.notice,
        Some(Notice::Refused(Attempt::TurnOn, MemoryError::Keychain(_)))
    ));
    assert!(!rig.dir.path().join("memory.db").exists());

    // The reason goes away with the next try.
    rig.keys.unlock();
    rig.push(SWITCH);
    rig.settle();
    rig.frame(vec![]);
    assert_eq!(rig.model().status, Status::On { stored: 0 });
    assert_eq!(rig.model().notice, None);
}

#[test]
fn while_another_clipt9n_has_it_it_is_paused() {
    let rig = Rig::with(contract());
    let mut second = Rig {
        dir: tempfile::tempdir().unwrap(),
        app: new_app().1,
        keys: Arc::clone(&rig.keys),
        ctx: ctx(),
    };
    second.app.memory = rig.fresh();
    second.settle();
    assert_eq!(second.status(), Status::Paused(MemoryError::InUse));
    second.open_window();
    rig.app.memory.close();
    second.push("Try again");
    second.settle();
    assert_eq!(second.status(), Status::On { stored: 2 });
}

#[test]
fn with_a_locked_keychain_it_is_paused_and_can_be_turned_off() {
    let mut rig = Rig::with(contract());
    rig.keys.lock();
    rig.start_again();
    assert!(matches!(
        rig.status(),
        Status::Paused(MemoryError::Keychain(_))
    ));
    rig.open_window();
    rig.push(SWITCH);
    rig.settle();
    assert_eq!(rig.status(), Status::Off { stored: 2 });
    // It isn't asked for again at the next start.
    let calls = rig.keys.calls();
    rig.start_again();
    assert_eq!(rig.status(), Status::Off { stored: 2 });
    assert_eq!(rig.keys.calls(), calls);
}

#[test]
fn a_lost_key_leaves_only_a_new_beginning_after_a_question() {
    let mut rig = Rig::with(contract());
    rig.app.memory.close();
    for id in rig.keys.ids() {
        std::fs::remove_file(rig.dir.path().join("keys").join(id)).unwrap();
    }
    rig.start_again();
    assert_eq!(rig.status(), Status::Paused(MemoryError::Unreadable));
    rig.open_window();
    rig.push("Delete all and start again");
    assert!(rig.model().has_modal());
    rig.press(egui::Key::Escape);
    assert!(!rig.model().has_modal());
    assert_eq!(rig.status(), Status::Paused(MemoryError::Unreadable));

    // Nothing is deleted if there is no key for the new file.
    rig.keys.lock();
    rig.push("Delete all and start again");
    rig.push("Delete all");
    rig.settle();
    assert_eq!(rig.status(), Status::Paused(MemoryError::Unreadable));
    rig.frame(vec![]);
    assert!(rig.model().notice.is_some());

    rig.keys.unlock();
    rig.push("Delete all and start again");
    rig.push("Delete all");
    rig.settle();
    assert_eq!(rig.status(), Status::On { stored: 0 });
}

#[test]
fn a_deleted_text_can_be_brought_back_for_a_few_seconds() {
    let mut rig = Rig::with(contract());
    rig.learn(vec![corrected("Frist", "Notice")]);
    rig.open_window();
    // From nothing focused, the first entry is the latest.
    assert_eq!(rig.model().selected().unwrap().1.source, "Frist");
    rig.press(egui::Key::ArrowDown);
    rig.push("Delete");
    assert_eq!(rig.sources(), ["Frist"], "its sentence goes with the text");
    rig.frame(vec![]);
    assert_eq!(rig.model().deleted, 2);
    assert_eq!(rig.model().selected().unwrap().1.source, "Frist");

    let undo = egui::Modifiers::COMMAND;
    rig.press_with(egui::Key::Z, undo);
    assert_eq!(rig.memory().len(), 3);
    rig.frame(vec![]);
    let selected = rig.model().selected().unwrap().1.source.clone();
    assert_eq!(selected, contract()[0].source, "it is selected again");

    // Once the time is over it is final, also in the file.
    for _ in 0..30 {
        // Another Delete at once would count as a double click.
        rig.frame(vec![]);
    }
    rig.push("Delete");
    let mut model = MemoryModel::default();
    let later = Instant::now() + Duration::from_secs(7);
    rig.app.memory.show_in(&mut model, later);
    assert_eq!(model.deleted, 0);
    rig.press_with(egui::Key::Z, undo);
    assert_eq!(rig.sources(), ["Frist"]);
    rig.start_again();
    assert_eq!(rig.sources(), ["Frist"]);
}

#[test]
fn the_focus_survives_deleting_and_undo() {
    let texts = ["Eins", "Zwei", "Drei"].map(|text| corrected(text, "x"));
    let mut rig = Rig::with(texts.into());
    rig.open_window();
    let focused = |rig: &mut Rig| frame_focus(&mut rig.app, &rig.ctx.clone(), vec![]);
    rig.push("Delete");
    rig.frame(vec![]);
    assert_eq!(rig.sources(), ["Zwei", "Eins"]);
    assert_eq!(focused(&mut rig).as_deref(), Some("Delete"));
    rig.push("Undo");
    rig.frame(vec![]);
    assert_eq!(rig.memory().len(), 3);
    let row = focused(&mut rig);
    assert_eq!(row.as_deref(), Some("Corrected, Drei, just now"));
}

#[test]
fn undo_ends_with_the_window() {
    let mut rig = Rig::with(contract());
    rig.open_window();
    rig.push("Delete");
    rig.press(egui::Key::Escape);
    assert!(matches!(rig.app.app_state, AppState::Idle));
    rig.open_window();
    assert_eq!(rig.model().deleted, 0);
    rig.press_with(egui::Key::Z, egui::Modifiers::COMMAND);
    assert!(rig.memory().is_empty());
}

#[test]
fn delete_all_asks_and_takes_the_key_along() {
    let mut rig = Rig::with(contract());
    let old = rig.keys.ids();
    rig.open_window();
    rig.push("Delete all…");
    // The question starts on the safe answer.
    rig.press(egui::Key::Enter);
    assert_eq!(rig.memory().len(), 2);
    rig.push("Delete all…");
    rig.push("Delete all");
    assert!(rig.memory().is_empty(), "at once");
    rig.until(|memory| memory.notice().is_some());
    rig.frame(vec![]);
    assert_eq!(rig.model().notice, Some(Notice::Deleted));
    // The keychain is asked only after the texts are gone.
    let keys = Arc::clone(&rig.keys);
    rig.until(|_| matches!(&keys.ids()[..], [new] if *new != old[0]));
    // It is still on.
    rig.learn(vec![corrected("Frist", "Notice")]);
    rig.start_again();
    assert_eq!(rig.sources(), ["Frist"]);
}

#[test]
fn turned_off_it_keeps_the_texts_until_they_are_deleted() {
    let mut rig = Rig::with(contract());
    let memory = Arc::clone(rig.memory());
    rig.open_window();
    rig.push(SWITCH);
    assert_eq!(rig.status(), Status::Off { stored: 2 });
    // Something that still holds it finds nothing and stores nothing.
    memory.remember(
        vec![corrected("Frist", "Notice")],
        false,
        memory::now(),
        memory.deletions(),
    );
    assert!(memory.is_empty());
    assert!(memory.close(LONG));

    rig.push("Delete all…");
    rig.push("Delete all");
    rig.settle();
    rig.frame(vec![]);
    assert_eq!(rig.model().status, Status::Off { stored: 0 });
    assert_eq!(rig.model().notice, Some(Notice::Deleted));
    assert!(rig.keys.ids().is_empty(), "nothing left in the keychain");
}

/// Turned off just before quitting, it must not be on again.
#[test]
fn quitting_waits_until_it_is_off() {
    for paused in [false, true] {
        let mut rig = Rig::with(contract());
        if paused {
            rig.keys.lock();
            rig.start_again();
        }
        rig.open_window();
        if !paused {
            // It still has something to write when it is turned off.
            for n in 0..20 {
                rig.learn(vec![corrected("Frist", &n.to_string())]);
            }
        }
        rig.push(SWITCH);
        let ctx = rig.ctx.clone();
        rig.app.quit_now(&ctx);
        rig.app.memory = rig.fresh();
        rig.settle();
        let stored = if paused { 2 } else { 3 };
        assert_eq!(rig.status(), Status::Off { stored }, "{paused}");
    }
}

/// What the window says is true: until everything is gone it says that it is
/// being deleted, and not until the keychain has given a new key.
#[test]
fn nothing_is_stored_as_soon_as_the_window_says_so() {
    let mut rig = Rig::with(contract());
    let memory = Arc::clone(rig.memory());
    rig.app.memory.turn_off();
    assert!(memory.close(LONG));
    rig.app.memory.delete_all();
    assert_eq!(rig.status(), Status::Deleting { on: false });
    rig.settle();
    assert_eq!(rig.status(), Status::Off { stored: 0 });

    let mut rig = Rig::with(contract());
    rig.open_window();
    let memory = Arc::clone(rig.memory());
    let keys = Arc::clone(&rig.keys);
    let asks = keys.ask();
    rig.app.memory.delete_all();
    assert_eq!(rig.status(), Status::Deleting { on: true });
    rig.until(|memory| memory.notice() == Some(&Notice::Deleted));
    assert_eq!(rig.status(), Status::On { stored: 0 });
    drop(asks);
    assert!(memory.close(LONG));
    rig.app.memory = rig.fresh();
    rig.settle();
    assert_eq!(rig.status(), Status::On { stored: 0 });
}

#[test]
fn a_switch_that_can_not_be_turned_off_says_why() {
    let rig = Rig::with(contract());
    let mut second = Rig {
        dir: tempfile::tempdir().unwrap(),
        app: new_app().1,
        keys: Arc::clone(&rig.keys),
        ctx: ctx(),
    };
    second.app.memory = rig.fresh();
    second.settle();
    second.open_window();
    second.push(SWITCH);
    second.settle();
    second.frame(vec![]);
    let model = second.model();
    assert_eq!(model.status, Status::Paused(MemoryError::InUse));
    let refused = Notice::Refused(Attempt::TurnOff, MemoryError::InUse);
    assert_eq!(model.notice, Some(refused));
}

#[test]
fn news_about_a_file_that_was_closed_say_nothing_about_the_new_one() {
    let mut rig = Rig::with(contract());
    rig.app.memory.close();
    rig.app.memory.tell_as(0, Event::Off { stored: 9 });
    rig.app.drain_memory();
    assert!(matches!(rig.status(), Status::On { .. }));
    rig.app.memory.tell_as(1, Event::Failed(MemoryError::InUse));
    rig.app.drain_memory();
    assert_eq!(rig.status(), Status::Paused(MemoryError::InUse));
}

#[test]
fn enter_does_nothing_and_escape_clears_the_search_first() {
    let mut rig = Rig::with(contract());
    rig.open_window();
    rig.press(egui::Key::Enter);
    rig.press_with(egui::Key::F, egui::Modifiers::COMMAND);
    rig.frame(vec![]);
    rig.frame(vec![egui::Event::Text("kaution".into())]);
    rig.press(egui::Key::Enter);
    assert_eq!(rig.model().selected().unwrap().0, 1);
    // Backspace is for the text of the search.
    rig.press(egui::Key::Backspace);
    assert_eq!(rig.memory().len(), 2);
    // Held on, Escape doesn't go on to close the window.
    let escape = |pressed| key_event(egui::Key::Escape, pressed, egui::Modifiers::NONE);
    for _ in 0..3 {
        rig.frame(vec![escape(true)]);
        rig.model();
    }
    rig.frame(vec![escape(false)]);
    rig.press(egui::Key::Escape);
    assert!(matches!(rig.app.app_state, AppState::Idle));
}

#[test]
fn the_list_is_used_with_the_keyboard_alone() {
    let texts = ["Eins", "Zwei", "Drei"].map(|text| corrected(text, "x"));
    let mut rig = Rig::with(texts.into());
    rig.open_window();
    // Tab goes from the switches over the search to the rows.
    let tab = |on| key_event(egui::Key::Tab, on, egui::Modifiers::NONE);
    let mut seen = Vec::new();
    for _ in 0..4 {
        seen.extend(frame_focus(
            &mut rig.app,
            &rig.ctx,
            vec![tab(true), tab(false)],
        ));
    }
    let examples = "Also send similar corrections as examples";
    assert_eq!(seen[..3], [SWITCH, examples, "Search stored translations"]);
    assert_eq!(seen[3], "Corrected, Drei, just now");
    rig.press(egui::Key::ArrowDown);
    rig.press(egui::Key::Backspace);
    assert_eq!(rig.sources(), ["Drei", "Eins"]);
    // The focus is on the row that took its place.
    rig.frame(vec![]);
    let focused = frame_focus(&mut rig.app, &rig.ctx, vec![]);
    assert_eq!(focused.as_deref(), Some("Corrected, Eins, just now"));
}

#[test]
fn debugging_output_of_the_window_has_no_stored_text() {
    let mut rig = Rig::with(contract());
    rig.open_window();
    assert!(rig.model().selected().is_some());
    let shown = format!("{:?}", rig.app.app_state);
    for word in ["Mietvertrag", "lease", "deposit"] {
        assert!(!shown.contains(word), "{word}");
    }
}

#[test]
fn settings_and_history_know_what_is_stored() {
    let mut rig = Rig::with(contract());
    rig.app.app_state = AppState::Settings {
        model: Box::new(rig.app.build_settings_model()),
    };
    rig.frame(vec![]);
    let AppState::Settings { model } = &rig.app.app_state else {
        panic!("Settings closed");
    };
    assert_eq!(model.memory.summary(), "On, 2 stored");

    rig.app.app_state = AppState::ShowingHistory {
        model: Default::default(),
    };
    rig.frame(vec![]);
    let AppState::ShowingHistory { model } = &rig.app.app_state else {
        panic!("History closed");
    };
    assert_eq!(model.in_memory, 2);
}

#[test]
fn settings_open_the_window_after_asking_about_changes() {
    for dirty in [false, true] {
        let mut rig = Rig::new();
        let mut model = Box::new(rig.app.build_settings_model());
        model.tab = crate::ui::settings::SettingsTab::Behavior;
        if dirty {
            model.cfg.history.confirm_clear ^= true;
        }
        rig.app.app_state = AppState::Settings { model };
        rig.push("Open translation memory…");
        if dirty {
            assert!(matches!(rig.app.app_state, AppState::Settings { .. }));
            rig.push("Discard");
        }
        rig.model();
    }
}

#[test]
fn open_work_is_not_replaced_by_the_window() {
    let (_dir, mut app, _, ctx) = super::flow_tests::review_app();
    app.summon_memory(&ctx);
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));
}
