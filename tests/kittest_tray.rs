//! egui_kittest tests for the tray hide-confirm modal
//! (`src/ui/tray_modal.rs`). Mirrors the M6 kittest_setup.rs shape:
//! Arc<Mutex<Model>> shared across the harness closure and the test
//! body for state inspection between frames.

use clipt9n::ui::tray_modal::{draw, TrayHideModel, TrayHideOutcome};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use std::sync::{Arc, Mutex};

fn entry_model() -> TrayHideModel {
    TrayHideModel {
        hotkey_display: Some("Cmd+Option+T".into()),
    }
}

#[test]
fn cancel_dispatches_cancel_outcome() {
    let outcome: Arc<Mutex<Option<TrayHideOutcome>>> = Arc::new(Mutex::new(None));
    let model = entry_model();

    let outcome_clone = Arc::clone(&outcome);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let result = draw(ui, &model);
            if let Some(o) = result {
                *outcome_clone.lock().unwrap() = Some(o);
            }
        });

    harness.run();
    let cancel_btn = harness.get_by_label("Cancel");
    cancel_btn.click();
    harness.run();

    let recorded = outcome.lock().unwrap();
    assert_eq!(*recorded, Some(TrayHideOutcome::Cancel));
}

#[test]
fn hide_button_dispatches_confirm_outcome() {
    let outcome: Arc<Mutex<Option<TrayHideOutcome>>> = Arc::new(Mutex::new(None));
    let model = entry_model();

    let outcome_clone = Arc::clone(&outcome);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let result = draw(ui, &model);
            if let Some(o) = result {
                *outcome_clone.lock().unwrap() = Some(o);
            }
        });

    harness.run();
    let hide_btn = harness.get_by_label("Hide icon");
    hide_btn.click();
    harness.run();

    let recorded = outcome.lock().unwrap();
    assert_eq!(*recorded, Some(TrayHideOutcome::Confirm));
}

#[test]
fn modal_displays_configured_hotkey() {
    let model = TrayHideModel {
        hotkey_display: Some("Ctrl+Shift+Z".into()),
    };
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let _ = draw(ui, &model);
        });
    harness.run();

    // The modal renders a label containing the configured hotkey as part of
    // "You can still summon clipt9n with Ctrl+Shift+Z."
    // We use catch_unwind (established kittest pattern from kittest_setup.rs)
    // since get_by_label panics on not-found rather than returning Option.
    let probe = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("You can still summon clipt9n with Ctrl+Shift+Z.")
    }));
    assert!(
        probe.is_ok(),
        "the modal should render the configured hotkey"
    );
}

#[test]
fn esc_key_dispatches_cancel() {
    let outcome: Arc<Mutex<Option<TrayHideOutcome>>> = Arc::new(Mutex::new(None));
    let model = entry_model();

    let outcome_clone = Arc::clone(&outcome);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let result = draw(ui, &model);
            if let Some(o) = result {
                *outcome_clone.lock().unwrap() = Some(o);
            }
        });

    harness.run();
    // Inject a raw Escape key event using the established kittest pattern
    // (input_mut().events.push) since egui_kittest 0.31 doesn't have a
    // top-level key_press convenience method.
    {
        let input = harness.input_mut();
        input.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run();

    let recorded = outcome.lock().unwrap();
    assert_eq!(*recorded, Some(TrayHideOutcome::Cancel));
}

/// Review round 6: without a registered picker shortcut the icon is the
/// only way back to held work — Hide is disabled, says why, and Enter
/// does not confirm.
#[test]
fn hide_is_disabled_and_explained_without_a_registered_shortcut() {
    let outcome: Arc<Mutex<Option<TrayHideOutcome>>> = Arc::new(Mutex::new(None));
    let model = TrayHideModel {
        hotkey_display: None,
    };
    let outcome_clone = Arc::clone(&outcome);
    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            if let Some(o) = draw(ui, &model) {
                *outcome_clone.lock().unwrap() = Some(o);
            }
        });
    harness.run();
    assert!(harness
        .get_by_label("Hide icon")
        .accesskit_node()
        .is_disabled());
    assert!(harness
        .query_by_label_contains("No clipt9n shortcut is active")
        .is_some());
    assert!(harness
        .query_by_label_contains("You can still summon")
        .is_none());
    harness.get_by_label("Hide icon").click();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), None);
}
