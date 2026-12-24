//! egui_kittest tests for the history viewer (`src/ui/history.rs`):
//! the AccessKit tree its `draw` produces, and its keyboard contract.
//! Keyboard events are passed through `route_keys` + `apply_command`
//! first, as the app's `raw_input_hook` does (kittest skips that hook).
use clipt9n::history::store::HistoryEntry;
use clipt9n::ui::history::{draw, HistoryModel, HistoryOutcome};
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use zeroize::Zeroizing;

fn fixture(id: i64, action: &str, source: &str, result: &str) -> HistoryEntry {
    HistoryEntry {
        id,
        created_at: 1_700_000_000,
        action: action.into(),
        source_lang: Some("en".into()),
        target_lang: Some("de".into()),
        char_count: source.chars().count() as i64,
        source: Some(Zeroizing::new(source.into())),
        result: Some(Zeroizing::new(result.into())),
    }
}

fn entries(n: usize) -> Vec<HistoryEntry> {
    (0..n)
        .map(|i| {
            fixture(
                i as i64 + 1,
                "translate",
                &format!("source-{i}"),
                &format!("result-{i}"),
            )
        })
        .collect()
}

#[test]
fn modal_opens_then_cancel_button_dismisses_without_clearing() {
    use std::sync::{Arc, Mutex};

    let model = Arc::new(Mutex::new(HistoryModel {
        entries: entries(1),
        ..Default::default()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    // First frame: paint normally. No modal.
    harness.run();
    // Try to check if modal is absent
    let modal_absent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Clear all history?")
    }))
    .is_err();
    assert!(modal_absent, "modal should be hidden initially");

    // Open the modal the way the "Clear all…" button does with
    // `confirm_clear` on.
    {
        let mut m = model.lock().unwrap();
        m.confirm_clear = true;
    }
    harness.run();
    // If get_by_label succeeds (doesn't panic), the element exists
    let _modal = harness.get_by_label("Clear all history?");

    // Dismiss via the Cancel button. (The Esc keyboard path lives in
    // app.rs::handle_keys_history and is out of scope for this draw-only test.)
    harness.get_by_label("Cancel").click();
    harness.run();
    {
        let m = model.lock().unwrap();
        assert!(!m.confirm_clear);
        assert_eq!(m.entries.len(), 1, "rows must be untouched");
    }
}

#[test]
fn modal_clear_button_emits_clear_all_outcome() {
    use std::sync::{Arc, Mutex};

    let model = Arc::new(Mutex::new(HistoryModel {
        entries: entries(3),
        confirm_clear: true,
        ..Default::default()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            // Stash the outcome on the model via a side-channel.
            if let Some(HistoryOutcome::ClearAll) = draw(ui, &mut m) {
                m.query = "__clear_all__".into();
            }
        });

    harness.run();
    harness.get_by_label("Clear all").click();
    harness.run();

    {
        let m = model.lock().unwrap();
        assert_eq!(
            m.query, "__clear_all__",
            "ClearAll outcome should have been emitted"
        );
        assert!(!m.confirm_clear, "modal should auto-dismiss after click");
    }
}

#[test]
fn enter_inside_modal_emits_clear_all_via_keyboard_path() {
    use std::sync::{Arc, Mutex};

    // Keyboard activation path (distinct from Test 2's mouse-click path).
    // We focus the "Clear all" button via AccessKit and dispatch a
    // Key::Enter press after `Node::focus()`, so the KeyDown+KeyUp events
    // land on the focused node. This proves the AccessKit tree exposes the danger button as
    // both focus-acquirable AND keyboard-activatable, which is a real
    // assistive-tech (AT) concern beyond mouse activation.
    //
    // Note: in production, `app.rs::handle_keys_history` catches a
    // global Key::Enter and emits ClearAll directly without going
    // through the button at all. This test exercises the button's
    // keyboard contract, which is what the AccessKit tree promises to
    // screen-reader / keyboard-only users.

    let model = Arc::new(Mutex::new(HistoryModel {
        entries: entries(3),
        confirm_clear: true,
        ..Default::default()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            if let Some(HistoryOutcome::ClearAll) = draw(ui, &mut m) {
                m.query = "__clear_all__".into();
            }
        });

    harness.run();
    // Focus the node through AccessKit, then send Enter (KeyDown + KeyUp)
    // — no mouse click involved.
    harness.get_by_label("Clear all").focus();
    harness.key_press(egui::Key::Enter);
    harness.run();

    let m = model.lock().unwrap();
    assert_eq!(m.query, "__clear_all__");
    assert!(
        !m.confirm_clear,
        "modal should auto-dismiss after keyboard activation"
    );
}

#[test]
fn typing_into_search_field_propagates_to_model_query() {
    use std::sync::{Arc, Mutex};

    // Verifies the TextEdit binding contract: typing into the focused search
    // field propagates the typed characters into model.query. This is the
    // draw-layer prerequisite for the App layer's defense in
    // handle_keys_history (app.rs:989-1001), which inspects egui::Event::Text
    // events to suppress the global 's'/'d' shortcuts when the user is
    // actively typing into search.
    //
    // ADAPTATION (kittest 0.31.1): The Role enum lives at `egui::accesskit::Role`
    // (re-exported from accesskit via egui; egui_kittest does NOT re-export it).
    // We focus the TextInput by accesskit role, then push a Text event into
    // the input queue and assert model.query reflects the typed string.

    let model = Arc::new(Mutex::new(HistoryModel {
        entries: entries(2),
        ..Default::default()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    harness.run();

    // Focus the TextEdit via its accesskit role.
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();

    // Type "smart" into the focused field by pushing a Text event.
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("smart".into()));
    harness.run();

    // The TextEdit's binding to `model.query` should have captured the text.
    {
        let m = model.lock().unwrap();
        assert_eq!(
            m.query, "smart",
            "TextEdit binding should propagate typed text into model.query"
        );
        assert_eq!(m.entries.len(), 2, "entries should be unmodified");
    }
}

#[test]
fn typing_a_query_filters_the_list_and_clamps_selected() {
    use std::sync::{Arc, Mutex};

    let mut initial_entries = entries(5);
    // Make one of them stand out so a filter actually narrows.
    initial_entries[2] = fixture(3, "rewrite", "rewriting source", "the rewritten output");
    initial_entries[4] = fixture(5, "rewrite", "another rewrite case", "..");

    let model = Arc::new(Mutex::new(HistoryModel {
        entries: initial_entries,
        selected_id: Some(2), // hidden by the filter below
        ..Default::default()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    harness.run();

    // Focus the TextEdit and type "rewr" into it. The viewer's draw applies
    // the filter and clamps model.selected if it would exceed the new list length.
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .focus();
    harness.run();
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("rewr".into()));
    harness.run();

    // After filter, only 2 entries match. The viewer's draw clamps
    // model.selected to 0 if it would otherwise exceed the filtered
    // list length (lines 197-199 in history.rs).
    {
        let m = model.lock().unwrap();
        assert_eq!(m.query, "rewr", "TextEdit should have captured typed text");
        assert_eq!(
            m.selected_id,
            Some(3),
            "a hidden selection moves to the first visible match"
        );
    }
}

#[test]
fn the_selected_row_is_announced_as_selected() {
    use egui_kittest::kittest::{by, NodeT};
    use std::sync::{Arc, Mutex};

    // The App moves `selected_id` (arrow keys); the row that matches is
    // the one AccessKit reports as selected (accent fill + left bar on
    // screen), at interior and boundary positions.
    let model = Arc::new(Mutex::new(HistoryModel {
        entries: entries(3),
        selected_id: Some(1),
        ..Default::default()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    let selected_rows = |h: &Harness<'_>| -> Vec<String> {
        h.query_all(by().role(egui::accesskit::Role::ListBoxOption))
            .filter(|n| n.accesskit_node().is_selected() == Some(true))
            .map(|n| n.accesskit_node().label().unwrap_or_default())
            .collect()
    };

    harness.run();
    assert_eq!(selected_rows(&harness).len(), 1);
    assert!(selected_rows(&harness)[0].contains("source-0"));

    for (id, source) in [(3, "source-2"), (2, "source-1")] {
        model.lock().unwrap().selected_id = Some(id);
        harness.run();
        let rows = selected_rows(&harness);
        assert_eq!(rows.len(), 1, "exactly one selected row");
        assert!(rows[0].contains(source), "{rows:?}");
    }
}

// ---------------------------------------------------------------------
// Keyboard: events pass through `route_keys` (what `raw_input_hook`
// does in the app; kittest skips that hook) before `harness.run()`.
// ---------------------------------------------------------------------

use clipt9n::ui::history::{apply_command, route_keys, HistoryStatus};
use std::sync::{Arc, Mutex};

type Rig = (
    Harness<'static>,
    Arc<Mutex<HistoryModel>>,
    Arc<Mutex<Vec<HistoryOutcome>>>,
);

fn rig(model: HistoryModel) -> Rig {
    let model = Arc::new(Mutex::new(model));
    let outcomes = Arc::new(Mutex::new(Vec::new()));
    let (m, o) = (Arc::clone(&model), Arc::clone(&outcomes));
    let harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = m.lock().unwrap();
            if let Some(out) = draw(ui, &mut m) {
                o.lock().unwrap().push(out);
            }
        });
    (harness, model, outcomes)
}

/// Feed `events` like the app's raw-input hook: route, apply, run.
fn press(rig: &mut Rig, events: Vec<egui::Event>) {
    let (harness, model, outcomes) = rig;
    let mut events = events;
    let focus = model.lock().unwrap().focus;
    for command in route_keys(focus, false, &mut events) {
        if let Some(o) = apply_command(&harness.ctx, &mut model.lock().unwrap(), command) {
            outcomes.lock().unwrap().push(o);
        }
    }
    harness.input_mut().events.extend(events);
    harness.run();
}

fn key(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn arrows_select_by_id_and_enter_copies_the_selection_from_search() {
    let mut r = rig(HistoryModel {
        entries: entries(3),
        ..Default::default()
    });
    r.0.run();
    r.0.get_by_role(egui::accesskit::Role::TextInput).focus();
    r.0.run();
    press(
        &mut r,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
    );
    press(
        &mut r,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
    );
    assert_eq!(r.1.lock().unwrap().selected_id, Some(3));
    press(&mut r, vec![key(egui::Key::ArrowUp, egui::Modifiers::NONE)]);
    assert_eq!(r.1.lock().unwrap().selected_id, Some(2));

    press(&mut r, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    press(&mut r, vec![key(egui::Key::Enter, egui::Modifiers::SHIFT)]);
    assert_eq!(
        *r.2.lock().unwrap(),
        [HistoryOutcome::CopyResult(2), HistoryOutcome::CopySource(2)]
    );
    assert_eq!(
        r.1.lock().unwrap().focus,
        clipt9n::ui::history::HistoryFocus::Search,
        "Enter doesn't take focus out of search"
    );
}

/// Round-4 finding: with the first row focused, Down moved the selection
/// and detail to row 2 but left AccessKit focus on row 1. Focus now moves
/// with the selection when navigating from the list.
#[test]
fn arrows_in_the_list_move_focus_with_the_selection() {
    let mut r = rig(HistoryModel {
        entries: entries(3),
        ..Default::default()
    });
    r.0.run();
    let rows = |h: &Harness<'_>| {
        h.get_all_by_role(egui::accesskit::Role::ListBoxOption)
            .map(|n| n.is_focused())
            .collect::<Vec<_>>()
    };
    r.0.get_all_by_role(egui::accesskit::Role::ListBoxOption)
        .next()
        .unwrap()
        .focus();
    r.0.run();
    r.0.run();
    assert_eq!(rows(&r.0), [true, false, false]);
    assert_eq!(
        r.1.lock().unwrap().focus,
        clipt9n::ui::history::HistoryFocus::List
    );
    press(
        &mut r,
        vec![key(egui::Key::ArrowDown, egui::Modifiers::NONE)],
    );
    r.0.run();
    let selected = r.1.lock().unwrap().selected_id;
    assert_eq!(selected, Some(2));
    assert_eq!(rows(&r.0), [false, true, false], "focus follows selection");
    press(&mut r, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert_eq!(*r.2.lock().unwrap(), [HistoryOutcome::CopyResult(2)]);
}

#[test]
fn bare_s_and_d_type_into_search_instead_of_acting() {
    let mut r = rig(HistoryModel {
        entries: entries(2),
        ..Default::default()
    });
    r.0.run();
    r.0.get_by_role(egui::accesskit::Role::TextInput).focus();
    r.0.run();
    press(
        &mut r,
        vec![
            key(egui::Key::S, egui::Modifiers::NONE),
            egui::Event::Text("s".into()),
            key(egui::Key::D, egui::Modifiers::NONE),
            egui::Event::Text("d".into()),
        ],
    );
    assert_eq!(r.1.lock().unwrap().query, "sd");
    assert!(r.2.lock().unwrap().is_empty(), "no copy, no delete");
}

#[test]
fn escape_clears_the_search_then_closes() {
    let mut r = rig(HistoryModel {
        entries: entries(2),
        query: "source-1".into(),
        ..Default::default()
    });
    r.0.run();
    press(&mut r, vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
    assert_eq!(r.1.lock().unwrap().query, "");
    assert!(r.2.lock().unwrap().is_empty());
    press(&mut r, vec![key(egui::Key::Escape, egui::Modifiers::NONE)]);
    assert_eq!(*r.2.lock().unwrap(), [HistoryOutcome::Close]);
}

#[test]
fn cmd_f_focuses_search() {
    let mut r = rig(HistoryModel {
        entries: entries(2),
        ..Default::default()
    });
    r.0.run();
    press(&mut r, vec![key(egui::Key::F, egui::Modifiers::COMMAND)]);
    r.0.run();
    assert_eq!(
        r.1.lock().unwrap().focus,
        clipt9n::ui::history::HistoryFocus::Search
    );
}

#[test]
fn delete_is_a_button_and_the_toast_offers_undo() {
    let mut r = rig(HistoryModel {
        entries: entries(2),
        selected_id: Some(2),
        ..Default::default()
    });
    r.0.run();
    assert!(r.0.query_by_label("Undo").is_none(), "no toast yet");
    // No confirmation modal: the delete is undoable instead.
    r.0.get_by_label("Delete").click();
    r.0.run();
    assert!(r.0.query_by_label("Delete this entry?").is_none());
    assert_eq!(*r.2.lock().unwrap(), [HistoryOutcome::Delete(2)]);

    r.1.lock().unwrap().undo_available = true;
    r.0.run();
    r.0.get_by_label("Entry deleted ·");
    r.0.get_by_label("Undo").click();
    r.0.run();
    assert_eq!(
        *r.2.lock().unwrap(),
        [HistoryOutcome::Delete(2), HistoryOutcome::Undo]
    );
}

/// Round-9 finding: Delete/Backspace on a focused list row run the same
/// undoable delete as the button; a second press within the gesture
/// window is the same gesture (it never takes the row that moved up);
/// in search, Backspace edits the query and deletes nothing.
#[test]
fn delete_keys_on_a_focused_row_delete_the_entry_but_never_from_search() {
    let mut r = rig(HistoryModel {
        entries: entries(3),
        ..Default::default()
    });
    r.0.run();
    r.0.get_all_by_role(egui::accesskit::Role::ListBoxOption)
        .next()
        .unwrap()
        .focus();
    r.0.run();
    r.0.run();
    assert_eq!(
        r.1.lock().unwrap().focus,
        clipt9n::ui::history::HistoryFocus::List
    );
    let selected = r.1.lock().unwrap().selected_id.unwrap();
    press(&mut r, vec![key(egui::Key::Delete, egui::Modifiers::NONE)]);
    // Same gesture: a second press right after is ignored.
    press(
        &mut r,
        vec![key(egui::Key::Backspace, egui::Modifiers::NONE)],
    );
    assert_eq!(*r.2.lock().unwrap(), [HistoryOutcome::Delete(selected)]);

    // After the gesture window a new press deletes again (kittest's
    // clock is simulated: age the last delete instead of sleeping).
    r.1.lock().unwrap().last_delete_at = Some(-10.0);
    press(
        &mut r,
        vec![key(egui::Key::Backspace, egui::Modifiers::NONE)],
    );
    let after = r.2.lock().unwrap().clone();
    assert_eq!(after.len(), 2, "{after:?}");

    // In search, Backspace edits the query.
    r.2.lock().unwrap().clear();
    r.1.lock().unwrap().query = "source".into();
    r.0.run();
    r.0.get_by_role(egui::accesskit::Role::TextInput).focus();
    r.0.run();
    r.0.run();
    assert_eq!(
        r.1.lock().unwrap().focus,
        clipt9n::ui::history::HistoryFocus::Search
    );
    press(
        &mut r,
        vec![key(egui::Key::Backspace, egui::Modifiers::NONE)],
    );
    press(&mut r, vec![key(egui::Key::Delete, egui::Modifiers::NONE)]);
    assert!(r.2.lock().unwrap().is_empty(), "no delete from search");
}

#[test]
fn a_focused_button_keeps_enter() {
    let mut r = rig(HistoryModel {
        entries: entries(2),
        selected_id: Some(1),
        ..Default::default()
    });
    r.0.run();
    r.0.get_by_label("Copy source").focus();
    r.0.run();
    r.0.run();
    let mut events = vec![key(egui::Key::Enter, egui::Modifiers::NONE)];
    let focus = r.1.lock().unwrap().focus;
    assert!(route_keys(focus, false, &mut events).is_empty());
    r.0.key_press(egui::Key::Enter);
    r.0.run();
    assert_eq!(
        *r.2.lock().unwrap(),
        [HistoryOutcome::CopySource(1)],
        "the button fired, not the window's copy-result command"
    );
}

#[test]
fn the_status_line_shows_copy_results() {
    let mut r = rig(HistoryModel {
        entries: entries(1),
        status: Some(HistoryStatus::Info("Source copied".into())),
        ..Default::default()
    });
    r.0.run();
    assert!(r.0.query_by_label("Source copied").is_some());
    r.1.lock().unwrap().status = Some(HistoryStatus::Error("Couldn't copy: denied".into()));
    r.0.run();
    assert!(r.0.query_by_label("Couldn't copy: denied").is_some());
}

/// Finding: at the 480×420 minimum the Undo toast was laid out between the
/// footer groups whether or not it fit, overlapping Close / Copy result.
#[test]
fn the_undo_toast_never_overlaps_footer_controls_at_the_minimum_size() {
    for size in [egui::vec2(480.0, 420.0), egui::vec2(720.0, 580.0)] {
        let model = Arc::new(Mutex::new(HistoryModel {
            entries: entries(3),
            selected_id: Some(2),
            undo_available: true,
            ..Default::default()
        }));
        let m = Arc::clone(&model);
        let mut harness = Harness::builder()
            .with_size(size)
            .with_context_setup(clipt9n::ui::theme::install)
            .allow_missing_glyphs()
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.lock().unwrap());
            });
        harness.run();
        harness.run();
        let undo = harness.get_by_label("Undo").rect();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        assert!(window.contains_rect(undo), "Undo at {undo:?} in {size:?}");
        for other in ["Close", "Copy result", "Delete", "Clear all…"] {
            let r = harness.get_by_label(other).rect();
            assert!(
                !r.intersects(undo),
                "{size:?}: Undo {undo:?} overlaps {other} {r:?}"
            );
        }
        let toast = harness.get_by_label("Entry deleted ·").rect();
        assert!(!toast.intersects(harness.get_by_label("Close").rect()));
    }
}

#[test]
fn clear_all_says_that_the_translation_memory_is_kept() {
    let question = "2 entries will be permanently removed. The encryption key stays in place.";
    let kept = " Your translation memory (124) is separate and is kept.";
    for (in_memory, says) in [(0, question.to_owned()), (124, format!("{question}{kept}"))] {
        let (mut harness, ..) = rig(HistoryModel {
            entries: entries(2),
            confirm_clear: true,
            in_memory,
            ..Default::default()
        });
        harness.run();
        harness.get_by_label(&says);
    }
}
