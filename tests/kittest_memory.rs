//! egui_kittest tests for the Translation memory window (`src/ui/memory.rs`):
//! what it says in each state, and its keys. Keys go through `route_keys` and
//! `apply_command` first, as in the app.

use std::sync::{Arc, Mutex};

use clipt9n::memory::{Entry, Kind, MemoryError, Suggestion};
use clipt9n::ui::history::{route_keys, HistoryFocus};
use clipt9n::ui::memory::{
    apply_command, draw, Attempt, MemoryModel, MemoryOutcome, Notice, Status,
};
use egui::accesskit::{Role, Toggled};
use egui::{Key, Modifiers, Vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;

#[path = "common/memory.rs"]
mod memory;
use memory::entry;

fn in_state(status: Status) -> MemoryModel {
    let mut model = MemoryModel::default();
    model.status = status;
    model
}

fn whole(source: &str, target: &str, corrected: bool) -> Arc<Entry> {
    Arc::new(entry(Kind::Whole, corrected, source, target))
}

/// Switched on, with `n` texts. The latest is `Text <n>`.
fn stored(n: i64) -> MemoryModel {
    let mut model = in_state(Status::On { stored: n as usize });
    let text = |id| {
        let source = format!("Text {id}");
        let result = format!("Result {id}");
        (id, whole(&source, &result, id % 2 == 1))
    };
    model.set_entries((1..=n).rev().map(text).collect());
    model
}

struct Rig {
    window: Harness<'static>,
    model: Arc<Mutex<MemoryModel>>,
    outcomes: Arc<Mutex<Vec<MemoryOutcome>>>,
}

impl Rig {
    fn new(model: MemoryModel) -> Self {
        Self::sized(model, Vec2::new(720.0, 640.0))
    }

    fn sized(model: MemoryModel, size: Vec2) -> Self {
        let model = Arc::new(Mutex::new(model));
        let outcomes = Arc::new(Mutex::new(Vec::new()));
        let (m, o) = (Arc::clone(&model), Arc::clone(&outcomes));
        let mut window = Harness::builder()
            .with_size(size)
            // Two clicks are a double click.
            .with_step_dt(0.02)
            .with_context_setup(clipt9n::ui::theme::install)
            .allow_missing_glyphs()
            .build_ui(move |ui| {
                let rect = ui.ctx().content_rect();
                let mut whole = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                whole.set_clip_rect(rect);
                o.lock()
                    .unwrap()
                    .extend(draw(&mut whole, &mut m.lock().unwrap()));
            });
        window.run();
        Self {
            window,
            model,
            outcomes,
        }
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) {
        let focus = self.model.lock().unwrap().focus;
        let mut events = vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }];
        for command in route_keys(focus, false, &mut events) {
            let mut model = self.model.lock().unwrap();
            let outcome = apply_command(&self.window.ctx, &mut model, command);
            self.outcomes.lock().unwrap().extend(outcome);
        }
        self.window.input_mut().events.extend(events);
        self.window.run();
    }

    fn click(&mut self, label: &str) {
        self.window.get_by_label(label).click();
        self.window.run();
    }

    fn took(&self) -> Vec<MemoryOutcome> {
        std::mem::take(&mut self.outcomes.lock().unwrap())
    }

    fn selected(&self) -> i64 {
        self.model
            .lock()
            .unwrap()
            .selected()
            .expect("a selection")
            .0
    }

    fn says(&self, text: &str) -> bool {
        self.window.query_by_label(text).is_some()
    }
}

const SWITCH: &str = "Remember the texts you copy from Review";

fn enabled(rig: &Rig, label: &str) -> bool {
    let node = rig.window.get_by_label(label);
    let disabled = node.accesskit_node().is_disabled();
    !disabled
}

#[test]
fn each_state_says_what_it_is_and_offers_what_helps() {
    let off = |stored| Status::Off { stored };
    let paused = Status::Paused;
    let file = || MemoryError::File("disk full".into());
    let keychain = || MemoryError::Keychain("locked".into());
    // State, what it says, the switch, its button.
    let states = [
        (off(0), "Nothing is stored", false, None),
        (off(1), "1 translation is still stored.", false, None),
        (off(124), "124 translations are still stored.", false, None),
        (Status::Opening, "Opening…", true, None),
        (Status::TurningOff, "Turning off…", false, None),
        (Status::Deleting { on: true }, "Deleting…", true, None),
        (Status::Deleting { on: false }, "Deleting…", false, None),
        (
            Status::On { stored: 0 },
            "Texts you copy from Review appear here.",
            true,
            None,
        ),
        (
            paused(MemoryError::InUse),
            "Paused: another clipt9n is using it.",
            true,
            Some(("Try again", MemoryOutcome::TryAgain)),
        ),
        (
            paused(keychain()),
            "Paused: the system's keychain can't be read. Translating works as usual, without \
             memory.",
            true,
            Some(("Try again", MemoryOutcome::TryAgain)),
        ),
        (
            paused(file()),
            "Paused: its file can't be read or written. Translating works as usual, without \
             memory.",
            true,
            Some(("Try again", MemoryOutcome::TryAgain)),
        ),
        (
            paused(MemoryError::Full),
            "Paused: the disk is full. Make room and try again. Translating works as usual, \
             without memory.",
            true,
            Some(("Try again", MemoryOutcome::TryAgain)),
        ),
        (
            paused(MemoryError::Newer),
            "Paused: a newer version of clipt9n stored these translations. Update clipt9n to \
             use them.",
            true,
            None,
        ),
        (
            paused(MemoryError::Unreadable),
            "The stored translations can't be read any more.",
            true,
            Some(("Try again", MemoryOutcome::TryAgain)),
        ),
        (
            paused(MemoryError::Unreadable),
            "The stored translations can't be read any more.",
            true,
            Some(("Delete all and start again", MemoryOutcome::StartAgain)),
        ),
    ];
    for (status, says, on, button) in states {
        let mut rig = Rig::new(in_state(status.clone()));
        assert!(rig.says(says), "{status:?}");
        let switch = rig.window.get_by_label(SWITCH);
        let toggled = switch.accesskit_node().toggled();
        assert_eq!(toggled, Some(Toggled::from(on)), "{status:?}");
        assert_eq!(enabled(&rig, SWITCH), !status.is_busy());
        assert_eq!(enabled(&rig, "Delete all…"), status.stored() > 0);
        assert!(!enabled(&rig, "Delete"));
        assert!(rig.took().is_empty());

        if let Some((label, outcome)) = button {
            rig.click(label);
            if outcome == MemoryOutcome::StartAgain {
                assert!(rig.took().is_empty(), "a question first");
                rig.click("Delete all");
            }
            assert_eq!(rig.took(), [outcome]);
        }
        if !status.is_busy() {
            rig.click(SWITCH);
            let other = if on {
                MemoryOutcome::TurnOff
            } else {
                MemoryOutcome::TurnOn
            };
            assert_eq!(rig.took(), [other]);
        }
    }
}

#[test]
fn a_click_without_effect_is_explained() {
    let keychain = |what| Notice::Refused(what, MemoryError::Keychain("locked".into()));
    let file = || MemoryError::File("read-only".into());
    let not_off = |why| Notice::Refused(Attempt::TurnOff, why);
    let (off, lost) = (
        Status::Off { stored: 0 },
        Status::Paused(MemoryError::Unreadable),
    );
    for (notice, status, says) in [
        (
            keychain(Attempt::TurnOn),
            off.clone(),
            "Your system's keychain isn't available, so translations can't be stored \
             encrypted. Memory stays off.",
        ),
        (
            keychain(Attempt::TurnOn),
            Status::Off { stored: 3 },
            "Your system's keychain isn't available, so translations can't be stored \
             encrypted. Memory stays off.",
        ),
        (
            keychain(Attempt::Delete),
            lost.clone(),
            "Your system's keychain isn't available, so translations can't be stored \
             encrypted. Nothing was deleted.",
        ),
        (
            Notice::Refused(Attempt::TurnOn, file()),
            off.clone(),
            "The file can't be written: read-only. Memory stays off.",
        ),
        (
            Notice::Refused(Attempt::Delete, MemoryError::InUse),
            Status::Off { stored: 3 },
            "Another clipt9n is using it. Nothing was deleted.",
        ),
        (
            not_off(MemoryError::InUse),
            Status::Paused(MemoryError::InUse),
            "Memory can't be turned off while another clipt9n is using it. Turn it off there, \
             or close that one and try again.",
        ),
        (
            not_off(MemoryError::Newer),
            Status::Paused(MemoryError::Newer),
            "Memory can't be turned off here, because a newer version of clipt9n stored the \
             translations. Update clipt9n first.",
        ),
        (
            not_off(MemoryError::Unreadable),
            lost,
            "Memory can't be turned off, because its file is damaged. Delete all and start \
             again, then turn it off.",
        ),
        (
            not_off(file()),
            Status::Paused(file()),
            "The file can't be written: read-only. Memory is still on.",
        ),
        (Notice::Deleted, off.clone(), "Everything is deleted."),
        (
            Notice::DeletedAndOff(MemoryError::Keychain("locked".into())),
            off,
            "Everything is deleted. Your system's keychain isn't available, so memory is off \
             now.",
        ),
    ] {
        let mut model = in_state(status);
        model.notice = Some(notice);
        let rig = Rig::new(model);
        assert!(rig.says(says), "{says}");
    }
}

#[test]
fn the_latest_is_first_and_a_text_stands_before_its_sentences() {
    let mut model = stored(0);
    model.status = Status::On { stored: 4 };
    let sentence = |source: &str| {
        let mut sentence = entry(Kind::Sentence, true, source, "x");
        sentence.from = Some(2);
        Arc::new(sentence)
    };
    model.set_entries(vec![
        (4, sentence("Zweitens")),
        (3, sentence("Erstens")),
        (2, whole("Erstens. Zweitens", "x", true)),
        (1, whole("Alt", "Old", false)),
    ]);
    let rig = Rig::new(model);
    let rows = rig.window.get_all_by_role(Role::ListBoxOption);
    let names: Vec<_> = rows
        .map(|row| row.accesskit_node().label().unwrap())
        .collect();
    let days = names[0].rsplit(", ").next().unwrap();
    let expected = [
        "Corrected, Erstens. Zweitens",
        "Sentence, Erstens",
        "Sentence, Zweitens",
        "Confirmed, Alt",
    ];
    assert_eq!(names, expected.map(|name| format!("{name}, {days}")));
    assert_eq!(rig.selected(), 2);
    assert!(rig.says(&format!(
        "Corrected · DE → English (formal) · stored {days}"
    )));
}

#[test]
fn arrows_and_backspace_work_where_the_focus_is() {
    let mut rig = Rig::new(stored(5));
    // From nowhere and from the search the selection moves.
    rig.press(Key::ArrowDown, Modifiers::NONE);
    rig.press(Key::F, Modifiers::COMMAND);
    rig.press(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(rig.selected(), 3);
    assert_eq!(rig.model.lock().unwrap().focus, HistoryFocus::Search);
    // There Backspace belongs to the text.
    rig.press(Key::Backspace, Modifiers::NONE);
    assert!(rig.took().is_empty());
    // One Tab further is the selected row.
    rig.press(Key::Tab, Modifiers::NONE);
    rig.window.run();
    assert_eq!(rig.model.lock().unwrap().focus, HistoryFocus::List);
    rig.press(Key::ArrowUp, Modifiers::NONE);
    rig.press(Key::Backspace, Modifiers::NONE);
    assert_eq!(rig.took(), [MemoryOutcome::Delete(4)]);
    // And one more leaves the list.
    rig.press(Key::Tab, Modifiers::NONE);
    rig.window.run();
    assert_eq!(rig.model.lock().unwrap().focus, HistoryFocus::Button);
}

#[test]
fn a_clicked_row_has_the_focus() {
    let mut rig = Rig::new(stored(3));
    let row = rig.window.get_all_by_role(Role::ListBoxOption).last();
    row.unwrap().click();
    rig.window.run();
    assert_eq!(rig.selected(), 1);
    assert_eq!(rig.model.lock().unwrap().focus, HistoryFocus::List);
    rig.press(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.took(), [MemoryOutcome::Delete(1)]);
}

#[test]
fn a_double_click_on_delete_takes_one_entry() {
    let mut rig = Rig::new(stored(3));
    rig.click("Delete");
    rig.click("Delete");
    assert_eq!(rig.took(), [MemoryOutcome::Delete(3)]);
}

#[test]
fn after_deleting_the_selection_is_on_what_took_its_place() {
    let mut model = stored(4);
    let left = |ids: &[i64]| {
        let text = |id: &i64| (*id, whole(&format!("Text {id}"), "x", true));
        ids.iter().map(text).collect::<Vec<_>>()
    };
    model.select(3);
    model.set_entries(left(&[4, 2, 1]));
    assert_eq!(model.selected().unwrap().0, 2);
    model.select(1);
    model.set_entries(left(&[4, 2]));
    assert_eq!(model.selected().unwrap().0, 2);
    model.set_entries(Vec::new());
    assert!(model.selected().is_none());
}

#[test]
fn the_search_looks_at_both_texts_and_the_language() {
    let mut rig = Rig::new(stored(12));
    let rows = |rig: &Rig| rig.window.query_all_by_role(Role::ListBoxOption).count();
    for (query, found) in [
        ("text 1", 4),
        ("RESULT 12", 1),
        ("formal", 12),
        ("nothing like it", 0),
    ] {
        rig.press(Key::F, Modifiers::COMMAND);
        rig.press(Key::Escape, Modifiers::NONE);
        assert!(rig.took().iter().all(|o| *o == MemoryOutcome::Close));
        rig.window.get_by_role(Role::TextInput).type_text(query);
        rig.window.run();
        assert_eq!(rows(&rig), found, "{query}");
    }
    assert!(rig.says("No matches for 'nothing like it'"));
    assert!(!enabled(&rig, "Delete"));
    // Two buttons say it: the one in the field and the one below the message.
    let below = rig.window.get_all_by_label("Clear search").last();
    below.unwrap().click();
    rig.window.run();
    assert_eq!(rows(&rig), 12);
}

#[test]
fn undo_is_offered_and_announced() {
    let mut model = stored(2);
    model.deleted = 3;
    let mut rig = Rig::new(model);
    let said = rig.window.get_by_label("3 deleted ·");
    let live = said.accesskit_node().live();
    assert_eq!(live, egui::accesskit::Live::Polite);
    assert!(rig.window.query_by_label("Delete all…").is_none());
    rig.click("Undo");
    rig.press(Key::Z, Modifiers::COMMAND);
    assert_eq!(rig.took(), [MemoryOutcome::Undo, MemoryOutcome::Undo]);
}

/// The name of what has the focus.
fn focused(rig: &Rig) -> Option<String> {
    let node = rig.window.query_by(|node| node.is_focused());
    node.and_then(|node| node.accesskit_node().label())
}

impl Rig {
    fn tab_to(&mut self, label: &str) {
        for _ in 0..12 {
            if focused(self).as_deref() == Some(label) {
                return;
            }
            self.press(Key::Tab, Modifiers::NONE);
        }
        panic!("Tab doesn't reach {label}, but {:?}", focused(self));
    }

    fn set(&mut self, change: impl FnOnce(&mut MemoryModel)) {
        change(&mut self.model.lock().unwrap());
        self.window.run();
    }
}

/// Undo comes and goes beside the other buttons.
#[test]
fn the_focus_stays_where_it_was_when_undo_comes_and_goes() {
    let mut rig = Rig::new(stored(3));
    for label in ["Delete", "Close"] {
        rig.tab_to(label);
        for deleted in [1, 2, 0] {
            rig.set(|model| model.deleted = deleted);
            assert_eq!(focused(&rig).as_deref(), Some(label), "{deleted}");
        }
    }
    // Undo itself is gone: on with the list, not from the top.
    rig.set(|model| model.deleted = 1);
    rig.tab_to("Undo");
    rig.set(|model| model.deleted = 0);
    let row = focused(&rig).unwrap();
    assert!(row.starts_with("Corrected, Text 3"), "{row}");
    // Delete took the last one.
    rig.tab_to("Delete");
    rig.set(|model| {
        model.set_entries(Vec::new());
        model.status = Status::On { stored: 0 };
        model.deleted = 1;
    });
    assert_eq!(focused(&rig).as_deref(), Some("Undo"));
}

/// Whoever aims at Undo a moment too late, or clicks it twice, doesn't mean
/// what stands there then.
#[test]
fn delete_all_takes_no_click_that_was_meant_for_undo() {
    let mut rig = Rig::new(stored(3));
    assert!(enabled(&rig, "Delete all…"));
    rig.set(|model| model.deleted = 1);
    rig.set(|model| model.deleted = 0);
    assert!(!enabled(&rig, "Delete all…"));
    rig.click("Delete all…");
    assert!(!rig.model.lock().unwrap().has_modal());
    rig.window.run_steps(90);
    assert!(enabled(&rig, "Delete all…"));
    rig.click("Delete all…");
    assert!(rig.model.lock().unwrap().has_modal());
}

#[test]
fn a_long_result_is_read_with_the_keyboard() {
    let long: String = (1..=60).map(|n| format!("Line {n}\n")).collect();
    for size in [Vec2::new(720.0, 640.0), Vec2::new(480.0, 300.0)] {
        let mut model = in_state(Status::On { stored: 2 });
        model.set_entries(vec![
            (2, whole("The end", &long, false)),
            (1, whole("x", "y", true)),
        ]);
        let mut rig = Rig::sized(model, size);
        rig.tab_to("Result and source");
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let text = rig.window.get_by_label("Result and source").rect();
        assert!(window.contains_rect(text), "{size:?} {text:?}");
        let source = |rig: &Rig| {
            rig.window
                .get_by(|node| {
                    node.role() == Role::Label && node.value().as_deref() == Some("The end")
                })
                .rect()
        };
        assert!(!text.intersects(source(&rig)), "{size:?}");
        rig.press(Key::End, Modifiers::NONE);
        assert!(text.contains_rect(source(&rig)), "{size:?}");
        rig.press(Key::PageUp, Modifiers::NONE);
        assert!(!text.contains_rect(source(&rig)), "{size:?}");
        rig.press(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(rig.selected(), 2, "the arrows move the text here");
        assert_eq!(focused(&rig).as_deref(), Some("Result and source"));
    }
}

#[test]
fn the_list_has_the_keys_for_long_ways() {
    let mut rig = Rig::new(stored(30));
    let steps = [
        (Key::PageDown, 24),
        (Key::End, 1),
        (Key::PageUp, 7),
        (Key::Home, 30),
        (Key::PageUp, 30),
    ];
    for (key, selected) in steps {
        rig.press(key, Modifiers::NONE);
        assert_eq!(rig.selected(), selected, "{key:?}");
    }
    // In the search they belong to the text.
    rig.press(Key::F, Modifiers::COMMAND);
    rig.press(Key::End, Modifiers::NONE);
    assert_eq!(rig.selected(), 30);
}

#[test]
fn the_window_says_what_confirmed_means() {
    let mut model = in_state(Status::On { stored: 1 });
    model.set_entries(vec![(1, whole("Alt", "Old", false))]);
    let rig = Rig::new(model);
    let about = rig
        .window
        .query_by_label_contains("Confirmed, copied without changes · DE");
    assert!(about.is_some());
}

fn suggestion(source: &str, target: &str, count: usize) -> Suggestion {
    Suggestion {
        lang: "de".into(),
        code: "en".into(),
        source: source.into(),
        target: target.into(),
        instead: "process".into(),
        count,
    }
}

/// With `n` suggestions, "Wort 1 → word 1" is the first.
fn suggesting(n: usize) -> MemoryModel {
    let one = |n| suggestion(&format!("Wort {n}"), &format!("word {n}"), 3);
    let mut model = stored(5);
    model.suggestions = (1..=n).map(one).collect();
    model
}

#[test]
fn suggestions_say_the_term_the_languages_and_how_often() {
    let mut model = suggesting(0);
    let mut rig = Rig::new(model.clone());
    assert!(rig.window.query_by_label_contains("Glossary").is_none());

    let chinese = Suggestion {
        lang: "zh".into(),
        ..suggestion("合同", "agreement", 4)
    };
    model.suggestions = vec![chinese, suggestion("Vorgang", "case", 3)];
    rig.set(|m| *m = model);
    assert!(rig.says("Glossary suggestions"));
    assert!(rig.says("合同 → agreement, Chinese to English, 4 corrections"));
    assert!(rig.says("Vorgang → case, German to English, 3 corrections"));
    rig.click("Add to glossary… Vorgang → case");
    rig.click("Dismiss 合同 → agreement");
    let took = [MemoryOutcome::AddToGlossary(1), MemoryOutcome::Dismiss(0)];
    assert_eq!(rig.took(), took);
}

#[test]
fn three_suggestions_are_shown_at_a_time() {
    let mut rig = Rig::new(suggesting(3));
    assert!(rig.says("Glossary suggestions"));
    rig.set(|model| *model = suggesting(7));
    assert!(rig.says("Glossary suggestions, 3 of 7"));
    let shown = rig.window.get_all_by_label_contains("Dismiss Wort");
    assert_eq!(shown.count(), 3);
    // They leave the room to the translations.
    let search = rig.window.get_by_label("Search stored translations");
    assert!(search.rect().top() < 260.0, "{}", search.rect());
}

/// The second click lands on the one that has moved up.
#[test]
fn a_double_click_dismisses_one_suggestion() {
    let mut rig = Rig::new(suggesting(4));
    for _ in 0..2 {
        // As the app does it.
        let first = rig.model.lock().unwrap().suggestions[0].source.clone();
        let n = first.strip_prefix("Wort ").unwrap();
        rig.window
            .get_by_label(&format!("Dismiss Wort {n} → word {n}"))
            .click();
        rig.window.run_steps(1);
        for outcome in rig.took() {
            assert_eq!(outcome, MemoryOutcome::Dismiss(0));
            rig.model.lock().unwrap().suggestions.remove(0);
        }
        rig.window.run_steps(1);
    }
    assert_eq!(rig.model.lock().unwrap().suggestions.len(), 3);
    // Later it is meant.
    rig.window.run_steps(90);
    rig.click("Dismiss Wort 2 → word 2");
    assert_eq!(rig.took(), [MemoryOutcome::Dismiss(0)]);
}

/// The focus goes on to the next one, and in the end to what is below.
#[test]
fn suggestions_are_answered_with_the_keyboard() {
    let mut rig = Rig::new(suggesting(3));
    rig.tab_to("Dismiss Wort 2 → word 2");
    for (row, next) in [
        (1, "Dismiss Wort 3 → word 3"),
        (1, "Dismiss Wort 1 → word 1"),
        (0, "Search stored translations"),
    ] {
        rig.press(Key::Space, Modifiers::NONE);
        assert_eq!(rig.took(), [MemoryOutcome::Dismiss(row)]);
        rig.set(|model| {
            model.suggestions.remove(row);
        });
        assert_eq!(focused(&rig).as_deref(), Some(next));
        rig.window.run_steps(90);
    }
    // In the order in which they are read.
    let mut rig = Rig::new(suggesting(1));
    for label in [
        SWITCH,
        "Add to glossary… Wort 1 → word 1",
        "Dismiss Wort 1 → word 1",
        "Search stored translations",
    ] {
        rig.press(Key::Tab, Modifiers::NONE);
        assert_eq!(focused(&rig).as_deref(), Some(label));
    }
}

#[test]
fn a_long_suggestion_leaves_its_buttons_in_the_window() {
    for size in [Vec2::new(720.0, 640.0), Vec2::new(384.0, 336.0)] {
        let mut model = suggesting(0);
        let long = "General Data Protection Regulation and Supervisory Authority";
        model.suggestions = vec![suggestion("Datenschutz-Grundverordnung", long, 12)];
        let rig = Rig::sized(model, size);
        let about =
            format!("Datenschutz-Grundverordnung → {long}, German to English, 12 corrections");
        let mut left = rig.window.get_by_label(&about).rect().right();
        for button in ["Add to glossary…", "Dismiss"] {
            let button = rig.window.get_by_label_contains(button).rect();
            assert!(button.left() >= left && button.right() <= size.x, "{size}");
            left = button.right();
        }
    }
}

/// The buttons below stand over rows that are scrolled out of view.
#[test]
fn the_focus_below_the_list_does_not_scroll_it() {
    for size in [Vec2::new(720.0, 640.0), Vec2::new(480.0, 420.0)] {
        let mut rig = Rig::sized(stored(60), size);
        let latest = |rig: &Rig| {
            let row = rig.window.get_by(|node| {
                node.role() == Role::ListBoxOption
                    && node.label().is_some_and(|label| label.contains("Text 60"))
            });
            row.rect()
        };
        let place = latest(&rig);
        rig.tab_to("Close");
        assert_eq!(latest(&rig), place, "{size:?}");
        let mut seen = 0;
        for _ in 0..4 {
            rig.press(Key::Tab, Modifiers::SHIFT);
            assert_eq!(latest(&rig), place, "{size:?} {:?}", focused(&rig));
            seen += usize::from(focused(&rig).as_deref() == Some("Delete"));
        }
        assert_eq!(seen, 1, "{size:?}");
    }
}

/// Also in the smallest window at 125 %.
#[test]
fn everything_can_be_reached_in_a_small_window() {
    for size in [Vec2::new(480.0, 420.0), Vec2::new(384.0, 336.0)] {
        let mut model = stored(30);
        model.deleted = 12;
        let rig = Rig::sized(model, size);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let buttons = ["Undo", "Delete", "Close"].map(|label| rig.window.get_by_label(label));
        let mut right = 0.0;
        for button in buttons {
            let rect = button.rect();
            assert!(window.contains_rect(rect), "{size:?} {rect:?}");
            assert!(rect.left() >= right, "{size:?} overlap");
            right = rect.right();
        }
        assert!(window.contains_rect(rig.window.get_by_label(SWITCH).rect()));
    }
}
