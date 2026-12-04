//! Integration tests for the selected-text capture path (Item 9 of the
//! improvement plan). Exercises the prompt window UI state that follows a
//! successful selection capture: clipboard text display, character count,
//! language-detection chip, and slot-row interactivity.
//!
//! These tests exercise the *visible* half of the selection hotkey path.
//! The platform-level `copy_selection_to_clipboard()` and clipboard
//! restore logic are inherently side-effectful and tested indirectly
//! through `selected_text_after_copy` unit tests in `src/app/pure.rs`.

use clipt9n::config::Config;
use clipt9n::ui::prompt::{draw, GlossaryHit, PromptModel, PromptOutcome, SourceKind};
use egui::accesskit::Role;
use egui_kittest::kittest::{by, Queryable};
use egui_kittest::Harness;
use std::sync::{Arc, Mutex};

struct PromptHarnessState {
    cfg: Config,
    model: PromptModel,
    /// Most-recent outcome, captured by the harness closure.
    outcome: Option<PromptOutcome>,
}

fn state_after_selection_capture(text: &str, detected_lang: &str) -> PromptHarnessState {
    PromptHarnessState {
        cfg: Config::default(),
        model: PromptModel {
            clipboard_text: text.into(),
            detected_lang: Some(detected_lang.into()),
            last_slot: Some(1),
            glossary_hits: vec![],
            source_kind: SourceKind::Selection,
            ..Default::default()
        },
        outcome: None,
    }
}

/// After a successful selection capture of German text, the prompt window
/// must show the clipboard text, its character count, and the detected-
/// language chip (DE) — all queryable through AccessKit.
#[test]
fn selection_capture_prompt_shows_clipboard_text_and_language_chip() {
    let state = Arc::new(Mutex::new(state_after_selection_capture(
        "Guten Tag, wie geht es Ihnen?",
        "de",
    )));
    let state_clone = Arc::clone(&state);

    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut s = state_clone.lock().unwrap();
            if let Some(o) = draw(ui, &s.cfg, &s.model, None, &mut None) {
                s.outcome = Some(o);
            }
        });
    harness.run();

    // The source card names where the text came from — a selection,
    // not the clipboard (the capture restored the old clipboard) — and
    // exposes the preview text itself.
    let _ = harness.get_by_label("Selected text");
    assert!(harness.query_by_label("Clipboard").is_none());
    let _ = harness.get_by_label("Guten Tag, wie geht es Ihnen?");

    // Character count. "Guten Tag, wie geht es Ihnen?" is 29 characters.
    let _ = harness.get_by_label("29 chars");

    // The language chip renders the uppercase ISO code.
    let _ = harness.get_by_label("DE");
}

/// When the detected language is unknown, no language pill is shown (a
/// "??" chip said nothing useful). The prompt must still render the text.
#[test]
fn unknown_language_shows_fallback_chip_and_still_renders_text() {
    let state = Arc::new(Mutex::new(PromptHarnessState {
        cfg: Config::default(),
        model: PromptModel {
            clipboard_text: "12345 !@#$%".into(),
            detected_lang: None, // whatlang confidence below threshold
            last_slot: None,
            glossary_hits: vec![],
            ..Default::default()
        },
        outcome: None,
    }));
    let state_clone = Arc::clone(&state);

    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut s = state_clone.lock().unwrap();
            if let Some(o) = draw(ui, &s.cfg, &s.model, None, &mut None) {
                s.outcome = Some(o);
            }
        });
    harness.run();

    // Source kind is always visible.
    let _ = harness.get_by_label("Clipboard");

    // No language pill without a confident detection.
    assert!(harness.query_by_label("??").is_none());

    // Character count: "12345 !@#$%" is 11 characters.
    let _ = harness.get_by_label("11 chars");
}

/// Clicking a slot row after selection capture fires the Pick outcome.
/// This simulates the user pressing a slot after selecting text with
/// the selection hotkey.
#[test]
fn clicking_slot_after_selection_capture_fires_pick() {
    let state = Arc::new(Mutex::new(state_after_selection_capture(
        "Hello world!",
        "en",
    )));
    let state_clone = Arc::clone(&state);

    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut s = state_clone.lock().unwrap();
            if let Some(o) = draw(ui, &s.cfg, &s.model, None, &mut None) {
                s.outcome = Some(o);
            }
        });
    harness.run();

    // Find slot 4 (Fix grammar) — it renders as a clickable row.
    // Use raw pixel events on the inner Label, same pattern as
    // kittest_prompt.rs for the M4 regression.
    let label_node = harness.get(by().role(Role::Label).label("Fix grammar").include_labels());
    let center = label_node.rect().center();

    let modifiers = egui::Modifiers::default();
    {
        let input = harness.input_mut();
        input.events.push(egui::Event::PointerMoved(center));
        input.events.push(egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        });
        input.events.push(egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        });
    }
    harness.run();

    let s = state.lock().unwrap();
    assert_eq!(
        s.outcome,
        Some(PromptOutcome::Pick(6)),
        "clicking slot 6 ('Fix grammar') after selection capture must fire Pick(6)"
    );
}

/// The glossary line is rendered between the source card and the
/// destination row when glossary entries match the text. It says
/// "possible" matches: they are pre-pair-scoping, not a promise.
#[test]
fn glossary_chips_render_after_selection_capture() {
    let hit = GlossaryHit {
        source: "Welt".into(),
        target: "world".into(),
    };
    let state = Arc::new(Mutex::new(PromptHarnessState {
        cfg: Config::default(),
        model: PromptModel {
            clipboard_text: "Hallo Welt!".into(),
            detected_lang: Some("de".into()),
            last_slot: Some(2),
            glossary_hits: vec![hit],
            ..Default::default()
        },
        outcome: None,
    }));
    let state_clone = Arc::clone(&state);

    let mut harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut s = state_clone.lock().unwrap();
            if let Some(o) = draw(ui, &s.cfg, &s.model, None, &mut None) {
                s.outcome = Some(o);
            }
        });
    harness.run();

    let _ = harness.get_by_label("Possible glossary matches: Welt → world");
}
