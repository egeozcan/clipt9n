//! egui_kittest tests for the setup wizard (`src/ui/setup.rs`).
//! Tasks 7–9 each add tests; this file collects all five before the
//! M6 milestone closes.

use clipt9n::ui::setup::{draw, SetupOutcome, SetupWizardModel, Storage, WizardPhase};
use egui::accesskit::Role;
use egui_kittest::kittest::{by, NodeT, Queryable};
use egui_kittest::Harness;
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

fn entry_model() -> SetupWizardModel {
    SetupWizardModel::new("anthropic", true, None)
}

/// Verify that the env-var hint label under the Env storage radio reflects
/// the currently active provider.
///
/// kittest 0.31.1 adaptations applied here:
///
/// 1. `Harness::new_state` does not exist — Arc<Mutex<_>> shared between
///    closure and test body is used instead (same pattern as kittest_history.rs).
///
/// 2. `harness.try_get_by_label` does not exist — presence is asserted via
///    `std::panic::catch_unwind(AssertUnwindSafe(...))` wrapping `get_by_label`.
///
/// 3. `harness.state()` does not exist — model is read back through the Arc.
///
/// 4. Provider-card click: the cards are rendered as egui Frames with
///    `interact(Sense::click())` applied to the whole frame rect. The inner
///    Label nodes are not Buttons in the AccessKit tree, so an AccessKit-
///    targeted `.click()` does not propagate through egui's hit-test to the
///    Frame's `resp.clicked()` check. Instead, we inject raw pixel-level
///    `PointerMoved` + `PointerButton` events at the Label node's
///    `rect()` center — the same technique used in kittest_prompt.rs
///    for the M4 slot-row regression. These events flow through egui's
///    hit-test priority queue and register as a click on the Frame's
///    interaction rect.
#[test]
fn switching_provider_updates_env_var_hint_under_env_radio() {
    let model = Arc::new(Mutex::new(SetupWizardModel {
        storage: Storage::Env, // force the env-var hint to render in col[1]
        ..entry_model()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    // First frame: paint with "anthropic" selected.
    harness.run();

    // "$ANTHROPIC_API_KEY" must be present in the AccessKit tree.
    let hint_present = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("$ANTHROPIC_API_KEY")
    }))
    .is_ok();
    assert!(
        hint_present,
        "env-var hint must show $ANTHROPIC_API_KEY when provider=anthropic"
    );

    // Find the "OpenAI" Label node and get its pixel bounding rect.
    // We use include_labels() so Label-role nodes are included in the result.
    let label_node = harness.get(by().role(Role::Label).label("OpenAI").include_labels());
    let center = label_node.rect().center();

    // Inject raw pointer events at the Label's center. These flow through
    // egui's hit-test and register a click on the provider card Frame's
    // interact(Sense::click()) rect, which sets model.provider = "openai".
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

    // The model must now reflect "openai".
    {
        let m = model.lock().unwrap();
        assert_eq!(
            m.provider, "openai",
            "raw-pointer click on the OpenAI card must set provider = \"openai\""
        );
    }

    // And the env-var hint must now read "$OPENAI_API_KEY".
    let hint_updated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("$OPENAI_API_KEY")
    }))
    .is_ok();
    assert!(
        hint_updated,
        "after picking OpenAI, the env-var hint should update to $OPENAI_API_KEY"
    );
}

/// Verify that the show/hide toggle on the password field flips the
/// `show_key` flag when the button is clicked.
#[test]
fn show_hide_toggle_flips_show_key_flag() {
    let model = Arc::new(Mutex::new(SetupWizardModel {
        key: Zeroizing::new("sk-ant-secret".into()),
        ..entry_model()
    }));

    let model_clone = Arc::clone(&model);
    // The wizard's own size: the key row is in view, not under the
    // pinned test strip (a pointer click lands on what's on top).
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .with_size(clipt9n::ui::setup::SETUP_WIZARD_INNER_SIZE)
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    harness.run();
    {
        let m = model.lock().unwrap();
        assert!(!m.show_key, "default is hidden");
    }

    // M7.B: the show/hide toggle's AccessKit label is the descriptive
    // hover_text, not the short "show"/"hide" toggle token. The Button
    // is now directly clickable via .click() — no raw-pixel fallback
    // needed since the Button itself (not an inner Label node) is the
    // primary AccessKit target.
    harness
        .get_by_label("Show key (reveal as plain text)")
        .click();

    harness.run();
    {
        let m = model.lock().unwrap();
        assert!(m.show_key, "show button must reveal the key");
    }

    // Now toggle back to hidden — the AccessKit label flips with show_key.
    let button_clicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Hide key (mask as password)").click();
    }));

    if button_clicked.is_err() {
        // Defensive fallback: raw pixel events on the inner "hide"
        // visible-text label. egui keeps that as a child Label node
        // even after the parent Button's widget_info override.
        let label_node = harness.get(by().label("hide").include_labels());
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
    }

    harness.run();
    {
        let m = model.lock().unwrap();
        assert!(!m.show_key, "hide button must remask");
    }
}

/// Declining the test turns the Primary into `Finish without testing`
/// and says the key and model weren't tested.
#[test]
fn declining_the_test_request_offers_finish_without_testing() {
    let model = Arc::new(Mutex::new(SetupWizardModel {
        key: Zeroizing::new("sk-ant-test".into()),
        ..entry_model()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .with_size(clipt9n::ui::setup::SETUP_WIZARD_INNER_SIZE)
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    harness.run();
    let _ = harness.get_by_label("Verify");
    let _ = harness.get_by_label("Send a test request");

    model.lock().unwrap().test_translation = false;
    harness.run();

    let _ = harness.get_by_label("Finish without testing");
    let _ = harness.get_by_label("Key and model not tested.");
    let verify_absent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Verify")
    }))
    .is_err();
    assert!(verify_absent, "Verify yields to Finish without testing");
}

/// Env storage has no key field; its status row names the variable and
/// Verify stays disabled while it is unset (B11).
#[test]
fn env_storage_shows_a_status_row_instead_of_a_key_field() {
    std::env::remove_var("DEEPSEEK_API_KEY");
    let mut m = SetupWizardModel::new("deepseek", true, None);
    m.select_storage(Storage::Env);
    let model = Arc::new(Mutex::new(m));
    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .with_size(clipt9n::ui::setup::SETUP_WIZARD_INNER_SIZE)
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });
    harness.run();

    let key_field_absent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("API key")
    }))
    .is_err();
    assert!(key_field_absent, "no key field under Env storage");
    let _ = harness.get_by_label(
        "$DEEPSEEK_API_KEY isn't set in clipt9n's environment. Set it where clipt9n is \
         launched from, then relaunch clipt9n.",
    );
    assert!(harness
        .get_by_label("Verify")
        .accesskit_node()
        .is_disabled());
}

/// Verify that the Save-and-start button is only visible and the Verify
/// button is hidden when phase == Done.
#[test]
fn save_and_start_button_only_visible_in_done_phase() {
    let model = Arc::new(Mutex::new(SetupWizardModel {
        key: Zeroizing::new("sk-ant-test-12345".into()),
        ..entry_model()
    }));

    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });

    harness.run();
    // Phase is Entry — only Verify button is visible.
    let verify_present = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Verify")
    }))
    .is_ok();
    assert!(
        verify_present,
        "Verify button must be visible in Entry phase"
    );

    let save_absent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Save & finish")
    }))
    .is_err();
    assert!(save_absent, "Save button must be absent in Entry phase");

    // Mutate the model to phase=Done. In real usage, the App's
    // update_setup_wizard handler flips this when both check1 and
    // check2 reach Ok status.
    {
        let mut m = model.lock().unwrap();
        m.verification_scope = Some(clipt9n::ui::setup::SetupVerificationScope::capture(&m));
        m.phase = WizardPhase::Done;
    }
    harness.run();

    let verify_absent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Verify")
    }))
    .is_err();
    assert!(verify_absent, "Verify must yield to Save in Done phase");

    let save_present = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Save & finish")
    }))
    .is_ok();
    assert!(save_present, "Save button must be visible in Done phase");
}

/// Verify that clicking "Verify" emits `SetupOutcome::Verify`.
///
/// kittest 0.31.1 adaptations:
/// - `Harness::new_state` / `harness.state()` don't exist — we use
///   `Arc<Mutex<_>>` shared between the closure and the test body.
/// - `.click()` is tried first on the button node; if the AccessKit click
///   doesn't propagate through egui's hit-test (the button is `add_enabled`
///   and the node may be reported as disabled), we fall back to raw pixel
///   events at the button's `rect()` center (same pattern as Test 1).
#[test]
fn verify_button_click_does_not_panic_when_check_handler_is_absent() {
    use std::sync::{Arc, Mutex};

    let model = Arc::new(Mutex::new(SetupWizardModel {
        key: Zeroizing::new("sk-ant-test".into()),
        ..entry_model()
    }));

    // We stash the emitted outcome into model.err_msg as a sentinel string
    // so we can read it back through the Arc.
    let model_clone = Arc::clone(&model);
    // Render at the real wizard window size: at kittest's 800x600 default
    // the Verify button lays out just below the viewport.
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .allow_missing_glyphs()
        .with_size(clipt9n::ui::setup::SETUP_WIZARD_INNER_SIZE)
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            if let Some(o) = draw(ui, &mut m) {
                m.err_msg = format!("__outcome:{o:?}");
            }
        });

    // Initial render so AccessKit tree is populated.
    harness.run();

    // Try AccessKit .click() first.
    let click_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        harness.get_by_label("Verify").click();
    }));

    if click_result.is_err() {
        // Fallback: raw pixel events at the Verify button's bounds center.
        let label_node = harness.get(by().role(Role::Label).label("Verify").include_labels());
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
    }

    harness.run();

    let err_msg = model.lock().unwrap().err_msg.clone();
    assert!(
        err_msg.contains("Verify"),
        "Verify outcome should have been emitted, got err_msg={err_msg:?}"
    );
    // Keep the import used.
    let _ = SetupOutcome::Verify;
}

/// Clicking the "Get your API key" link emits `OpenProviderKeyUrl`
/// scoped to the selected provider — Gemini in this case.
#[test]
fn provider_key_link_emits_url_outcome_for_selected_provider() {
    let model = Arc::new(Mutex::new(SetupWizardModel {
        provider: "gemini".into(),
        ..entry_model()
    }));
    let outcome: Arc<Mutex<Option<SetupOutcome>>> = Arc::new(Mutex::new(None));

    let model_clone = Arc::clone(&model);
    let outcome_clone = Arc::clone(&outcome);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            if let Some(o) = draw(ui, &mut m) {
                *outcome_clone.lock().unwrap() = Some(o);
            }
        });
    harness.run();

    // The link is a `Link`-role label named without its decorative ↗.
    // Inject a raw pointer click at it — the existing pattern in this
    // file.
    let link_node = harness.get(by().role(Role::Link).label("Get an API key"));
    let center = link_node.rect().center();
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

    let got = *outcome.lock().unwrap();
    assert_eq!(
        got,
        Some(SetupOutcome::OpenProviderKeyUrl(
            "https://aistudio.google.com/app/apikey",
        )),
        "Gemini provider should produce the Gemini dashboard URL outcome"
    );
}

/// Finding: at a short height the Test section (the disclosure and the
/// opt-out) scrolled below the fold while the enabled Verify was pinned,
/// so the test request could be sent without seeing where it goes. Both
/// are pinned right above the footer — at the 480×420 minimum and at
/// 125% zoom (the same window in 1.25× larger points).
#[test]
fn the_test_disclosure_and_opt_out_stay_next_to_verify_at_min_size_and_zoom() {
    for size in [
        egui::vec2(480.0, 420.0),
        egui::vec2(480.0 / 1.25, 420.0 / 1.25),
    ] {
        let model = Arc::new(Mutex::new(SetupWizardModel {
            key: Zeroizing::new("sk-ant-test".into()),
            ..entry_model()
        }));
        let m = Arc::clone(&model);
        let mut harness = Harness::builder()
            .with_context_setup(clipt9n::ui::theme::install)
            .with_size(size)
            .allow_missing_glyphs()
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.lock().unwrap());
            });
        harness.run();
        harness.run();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let verify = harness.get_by_label("Verify").rect();
        let disclosure = harness
            .get(
                by().label_contains("Sends one short test request to")
                    .include_labels(),
            )
            .rect();
        let opt_out = harness.get_by_label("Send a test request").rect();
        for (name, r) in [("disclosure", disclosure), ("opt-out", opt_out)] {
            assert!(window.contains_rect(r), "{size:?}: {name} at {r:?}");
            assert!(
                r.bottom() <= verify.top() + 0.5,
                "{size:?}: {name} {r:?} is above Verify {verify:?}"
            );
            assert!(
                verify.top() - r.bottom() < 120.0,
                "{size:?}: {name} sits next to the footer, not up in the body"
            );
        }
        let _ = harness.get(
            by().label_contains("test request to claude")
                .label_contains("api.anthropic.com")
                .include_labels(),
        );
    }
}

/// Sibling of the review-round-6 Source finding: the Advanced disclosure
/// exposes its expanded/collapsed state, not just a chevron.
#[test]
fn the_advanced_disclosure_exposes_its_expanded_state() {
    let model = Arc::new(Mutex::new(entry_model()));
    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .with_size(clipt9n::ui::setup::SETUP_WIZARD_INNER_SIZE)
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });
    harness.run();
    let expanded = |h: &Harness<'_>| {
        h.get_by_label("Advanced")
            .accesskit_node()
            .data()
            .is_expanded()
    };
    assert_eq!(expanded(&harness), Some(false));
    model.lock().unwrap().advanced_open = true;
    harness.run();
    assert_eq!(expanded(&harness), Some(true));
}

/// Round-7 finding (Setup sibling): undo in the key field must not restore
/// a key typed for the previous provider after a provider switch cleared it.
#[test]
fn undo_in_the_key_field_cannot_restore_another_providers_key() {
    let model = Arc::new(Mutex::new(entry_model()));
    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .allow_missing_glyphs()
        .with_size(egui::vec2(720.0, 900.0))
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });
    harness.run();
    key_field(&harness).focus();
    harness.run_steps(2);
    harness.event(egui::Event::Text("sk-ant-typed".into()));
    harness.run_steps(12);
    assert_eq!(model.lock().unwrap().key.as_str(), "sk-ant-typed");

    model.lock().unwrap().select_provider("openai");
    harness.run_steps(2);
    assert!(model.lock().unwrap().key.is_empty());
    key_field(&harness).focus();
    harness.run_steps(2);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run_steps(2);
    assert!(
        model.lock().unwrap().key.is_empty(),
        "undo restored {:?} for OpenAI",
        model.lock().unwrap().key.as_str()
    );
}

fn key_field<'a>(harness: &'a Harness<'static>) -> egui_kittest::Node<'a> {
    harness
        .query_all(by().label("API key"))
        .find(|n| n.accesskit_node().role() != Role::Label)
        .expect("the key field")
}

/// Round-9 finding: at 600×480 Tab reached the API key field while it sat
/// below the pinned test strip. Every control focused by keyboard must be
/// scrolled into the body's clip rect, focus ring included.
#[test]
fn tab_focus_scrolls_each_control_into_the_body_clip_rect() {
    let size = egui::vec2(600.0, 480.0);
    let model = Arc::new(Mutex::new(entry_model()));
    let m = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .with_size(size)
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let _ = draw(ui, &mut m.lock().unwrap());
        });
    harness.run();
    harness.run();
    // The pinned strip starts at the test disclosure's top.
    let strip_top = harness
        .get(
            by().label_contains("Sends one short test request to")
                .include_labels(),
        )
        .rect()
        .top()
        .min(harness.get_by_label("Send a test request").rect().top());
    // The pinned strip and footer controls (fixed; visible by construction).
    let pinned: Vec<egui::Rect> = ["Send a test request", "Verify", "Cancel"]
        .iter()
        .filter_map(|l| harness.query_by_label(l).map(|n| n.rect()))
        .collect();
    let mut reached_key = false;
    for _ in 0..30 {
        harness.key_press(egui::Key::Tab);
        harness.run_steps(4);
        let focused = harness.ctx.memory(|m| m.focused());
        let Some(id) = focused else { continue };
        let Some(resp) = harness.ctx.read_response(id) else {
            continue;
        };
        let rect = resp.rect.expand(clipt9n::ui::widgets::FOCUS_RING_OUTSET);
        if pinned.contains(&resp.rect) {
            continue;
        }
        assert!(
            rect.top() >= -0.5 && rect.bottom() <= strip_top + 0.5,
            "focused {id:?} at {rect:?} is outside the body (strip at {strip_top})"
        );
        if key_field(&harness).rect() == resp.rect {
            reached_key = true;
        }
    }
    assert!(reached_key, "Tab never reached the API key field");
}

/// What the window hands to a clipboard while all of the focused field is
/// selected, copied and cut.
fn handed_out(harness: &mut Harness<'static>) -> Vec<egui::OutputCommand> {
    let select_all = egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    let mut handed_out = Vec::new();
    for event in [select_all, egui::Event::Copy, egui::Event::Cut] {
        harness.event(event);
        // Only the last pass can be looked at, and each event gets its own.
        for _ in 0..3 {
            harness.step();
            let output = &harness.output().platform_output;
            handed_out.extend(output.commands.iter().cloned());
        }
    }
    handed_out
}

#[test]
fn the_api_key_never_reaches_a_clipboard() {
    for show_key in [false, true] {
        let model = Arc::new(Mutex::new(SetupWizardModel {
            key: Zeroizing::new("sk-ant-secret".into()),
            show_key,
            ..entry_model()
        }));
        let shown = Arc::clone(&model);
        let mut harness = Harness::builder()
            .with_context_setup(clipt9n::ui::theme::install)
            .with_size(clipt9n::ui::setup::SETUP_WIZARD_INNER_SIZE)
            .allow_missing_glyphs()
            .build_ui(move |ui| {
                let _ = draw(ui, &mut shown.lock().unwrap());
            });
        harness.run();
        harness.get(by().role(Role::PasswordInput)).focus();
        harness.run();
        assert_eq!(handed_out(&mut harness), [], "shown: {show_key}");
        assert_eq!(&**model.lock().unwrap().key, "sk-ant-secret");

        // It is all selected, and pasting is what the field is for.
        harness.event(egui::Event::Paste("sk-ant-new".into()));
        harness.run();
        assert_eq!(&**model.lock().unwrap().key, "sk-ant-new");
    }
}
