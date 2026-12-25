//! egui_kittest tests for the settings editor (`src/ui/settings.rs`).
//! Same shape as `kittest_setup.rs` / `kittest_tray.rs`: an
//! `Arc<Mutex<_>>` shared between the harness closure and the test body
//! so state can be inspected between frames, and `catch_unwind` around
//! `get_by_label` for presence probes (it panics rather than returning
//! `Option` in kittest 0.31).

use clipt9n::config::{hotkey_combo_display, Config};
use clipt9n::ui::settings::{draw, KeyStorage, SettingsModel, SettingsOutcome, SettingsTab};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;
use std::sync::{Arc, Mutex};

#[path = "common/clipboard.rs"]
mod clipboard;
#[path = "common/menus.rs"]
mod menus;

fn model_on(tab: SettingsTab) -> SettingsModel {
    let mut cfg = Config::default();
    // The fixture stores the key in the keychain; keep `original` in
    // agreement so a fresh model is clean.
    cfg.provider.api_key.source = "keychain".into();
    SettingsModel {
        original: cfg.clone(),
        cfg,
        tab,
        key_storage: KeyStorage::Keychain,
        keychain_available: true,
        has_stored_key: true,
        config_path_display: "/tmp/clipt9n/config.toml".into(),
        ..Default::default()
    }
}

/// A harness plus handles on the state it paints and the outcomes it
/// has emitted.
type Rig = (
    Harness<'static>,
    Arc<Mutex<SettingsModel>>,
    Arc<Mutex<Option<SettingsOutcome>>>,
);

/// Build a harness that paints `model` and records the outcome of every
/// frame that produced one.
fn harness_for(model: SettingsModel) -> Rig {
    let model = Arc::new(Mutex::new(model));
    let outcome: Arc<Mutex<Option<SettingsOutcome>>> = Arc::new(Mutex::new(None));
    let model_clone = Arc::clone(&model);
    let outcome_clone = Arc::clone(&outcome);
    let harness = Harness::builder()
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            if let Some(o) = draw(ui, &mut m) {
                *outcome_clone.lock().unwrap() = Some(o);
            }
        });
    (harness, model, outcome)
}

/// Accessible name of a row on the Actions page.
fn row(name: &str, position: usize, of: usize) -> String {
    format!("{name}, position {position} of {of}")
}

fn label_exists(harness: &Harness<'static>, label: &str) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| harness.get_by_label(label))).is_ok()
}

#[test]
fn cancel_button_dispatches_cancel_outcome() {
    let (mut harness, _model, outcome) = harness_for(model_on(SettingsTab::Provider));
    harness.run();
    harness.get_by_label("Cancel").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), Some(SettingsOutcome::Cancel));
}

#[test]
fn save_button_dispatches_save_outcome() {
    let mut m = model_on(SettingsTab::Provider);
    m.cfg.provider.model = "edited-model".into();
    let (mut harness, _model, outcome) = harness_for(m);
    harness.run();
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), Some(SettingsOutcome::Save));
}

#[test]
fn provider_origin_change_requires_visible_confirmation_before_save() {
    let mut m = model_on(SettingsTab::Provider);
    m.cfg.provider.base_url = "https://proxy.example.com/v1".into();
    let (mut harness, _model, outcome) = harness_for(m);
    harness.run();

    let confirmation = "I confirm sending API credentials and text to this new provider origin";
    assert!(label_exists(&harness, confirmation));
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), None);

    harness.get_by_label(confirmation).click();
    harness.run();
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), Some(SettingsOutcome::Save));
}

#[test]
fn open_config_button_dispatches_open_config_outcome() {
    let (mut harness, _model, outcome) = harness_for(model_on(SettingsTab::Provider));
    harness.run();
    harness.get_by_label("Open config.toml").click();
    harness.run();
    assert_eq!(
        *outcome.lock().unwrap(),
        Some(SettingsOutcome::OpenConfigFile)
    );
}

#[test]
fn clicking_a_tab_switches_the_visible_body() {
    let (mut harness, model, _outcome) = harness_for(model_on(SettingsTab::Provider));
    harness.run();
    // The Provider tab owns the base-URL row; Actions owns the languages.
    assert!(label_exists(&harness, "Base URL"));
    assert!(!label_exists(&harness, "Language"));

    harness.get_by_label("Actions").click();
    harness.run();
    assert_eq!(model.lock().unwrap().tab, SettingsTab::Actions);
    harness.get_by_label(&row("English", 1, 8)).click();
    harness.run();

    assert!(label_exists(&harness, "Language"));
    assert!(label_exists(&harness, "Code"));
    assert!(!label_exists(&harness, "Base URL"));
}

#[test]
fn hotkey_conflict_blocks_save_and_shows_the_reason() {
    let mut m = model_on(SettingsTab::Hotkeys);
    // Point the history hotkey at the prompt hotkey's combination.
    m.cfg.hotkey.history.modifier = m.cfg.hotkey.modifier.clone();
    m.cfg.hotkey.history.option = m.cfg.hotkey.option;
    m.cfg.hotkey.history.shift = m.cfg.hotkey.shift;
    m.cfg.hotkey.history.key = m.cfg.hotkey.key.clone();

    let (mut harness, _model, outcome) = harness_for(m);
    harness.run();

    assert!(
        label_exists(
            &harness,
            &format!(
                "Conflict: Prompt window and History both use {}",
                hotkey_combo_display("cmd", true, false, "T")
            )
        ),
        "the conflict should be named, not just silently disable Save"
    );

    // A disabled Save must not emit an outcome even when clicked.
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), None);
}

#[test]
fn unregisterable_key_is_named_and_blocks_save() {
    let mut m = model_on(SettingsTab::Hotkeys);
    // Saving this used to be a one-click way to make the next launch
    // abort before the window or the tray icon existed.
    m.cfg.hotkey.key = "F5".into();

    let (mut harness, _model, outcome) = harness_for(m);
    harness.run();
    assert!(label_exists(
        &harness,
        "Prompt window key \"F5\" is not a single letter A–Z"
    ));

    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), None);
}

#[test]
fn changed_hotkey_surfaces_the_restart_notice() {
    let (mut harness, model, _outcome) = harness_for(model_on(SettingsTab::Hotkeys));
    harness.run();
    assert!(
        !label_exists(&harness, "Takes effect on next launch: hotkey changes."),
        "an untouched config should not claim a restart is needed"
    );

    model.lock().unwrap().cfg.hotkey.key = "J".into();
    harness.run();

    assert!(label_exists(
        &harness,
        "Takes effect on next launch: hotkey changes."
    ));
}

#[test]
fn escape_dispatches_cancel() {
    let (mut harness, _model, outcome) = harness_for(model_on(SettingsTab::Provider));
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), Some(SettingsOutcome::Cancel));
}

#[test]
fn missing_key_is_called_out_on_the_provider_tab() {
    let mut m = model_on(SettingsTab::Provider);
    m.has_stored_key = false;
    let (mut harness, _model, _outcome) = harness_for(m);
    harness.run();
    assert!(label_exists(
        &harness,
        "No key resolves for the current settings — enter one before saving."
    ));
}

#[test]
fn escape_on_a_dirty_form_asks_before_discarding() {
    let mut m = model_on(SettingsTab::Provider);
    m.cfg.provider.model = "edited-model".into();
    let (mut harness, model, outcome) = harness_for(m);
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert_eq!(
        *outcome.lock().unwrap(),
        None,
        "a dirty form doesn't close on Esc"
    );
    assert!(model.lock().unwrap().confirm_discard);
    assert!(label_exists(&harness, "Discard unsaved changes?"));
    assert!(label_exists(&harness, "Keep editing"));
    harness.get_by_label("Discard").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), Some(SettingsOutcome::Cancel));
}

#[test]
fn save_is_disabled_on_a_clean_form() {
    use egui_kittest::kittest::NodeT;
    let (mut harness, _model, outcome) = harness_for(model_on(SettingsTab::Provider));
    harness.run();
    assert!(harness.get_by_label("Save").accesskit_node().is_disabled());
    assert!(!label_exists(&harness, "Unsaved changes"));
    harness.get_by_label("Save").click();
    harness.run();
    assert_eq!(*outcome.lock().unwrap(), None);
}

#[test]
fn a_dirty_form_shows_the_unsaved_pill() {
    let mut m = model_on(SettingsTab::Appearance);
    m.cfg.ui.theme = "light".into();
    let (mut harness, _model, _outcome) = harness_for(m);
    harness.run();
    assert!(label_exists(&harness, "Unsaved changes"));
}

#[test]
fn the_replace_card_states_where_the_selection_goes() {
    let (mut harness, _model, _outcome) = harness_for(model_on(SettingsTab::Hotkeys));
    harness.run();
    assert!(label_exists(
        &harness,
        "Sends the selected text to api.anthropic.com and puts the result in its place. Runs the \
         standard action you last used in the picker, or the one below if there is none, always \
         with the main provider and model. Your own actions replace with their own shortcuts."
    ));
}

#[test]
fn a_narrow_window_swaps_the_nav_for_a_page_selector() {
    let model = Arc::new(Mutex::new(model_on(SettingsTab::Provider)));
    let model_clone = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(480.0, 420.0))
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = model_clone.lock().unwrap();
            let _ = draw(ui, &mut m);
        });
    harness.run();
    assert!(label_exists(&harness, "Settings page"));
    // The footer stays inside the window at the minimum size.
    let save = harness.get_by_label("Save");
    let r = save.rect();
    assert!(r.max.y <= 420.0 && r.max.x <= 480.0, "Save at {r:?}");
}

/// Every combo box closes when an item is chosen with Enter or Space, and
/// has the focus again after that.
#[test]
fn choosing_by_keyboard_closes_the_menu() {
    use egui::accesskit::Role::ComboBox;
    for (tab, button, item) in [
        (SettingsTab::Provider, "Provider", "OpenAI"),
        (SettingsTab::Provider, "Stored in", "Environment variable"),
        (SettingsTab::Hotkeys, "Prompt window modifier key", "Super"),
        (SettingsTab::Hotkeys, "Otherwise run", "Rewrite"),
    ] {
        let mut model = model_on(tab);
        model.cfg.hotkey.replace.enabled = true;
        let (mut harness, model, _) = harness_for(model);
        harness.run();
        menus::choose(&mut harness, ComboBox, button, item);
        assert_eq!(menus::focused(&harness), button);
        let model = model.lock().unwrap();
        let chosen = match button {
            "Provider" => model.cfg.provider.kind == "openai",
            "Stored in" => model.key_storage == KeyStorage::Env,
            "Otherwise run" => model.cfg.hotkey.replace.default_slot == 7,
            _ => model.cfg.hotkey.modifier == "super",
        };
        assert!(chosen, "{button}");
    }
}

#[test]
fn choosing_a_page_by_keyboard_closes_the_menu() {
    let model = Arc::new(Mutex::new(model_on(SettingsTab::Provider)));
    let shared = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(480.0, 420.0))
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let _ = draw(ui, &mut shared.lock().unwrap());
        });
    harness.run();
    let role = egui::accesskit::Role::ComboBox;
    menus::choose(&mut harness, role, "Settings page", "Hotkeys");
    assert_eq!(model.lock().unwrap().tab, SettingsTab::Hotkeys);
}

/// Esc in an open menu closes the menu, not the window behind it.
#[test]
fn escape_closes_an_open_menu_first() {
    let mut model = model_on(SettingsTab::Provider);
    model.cfg.ui.theme = "light".into();
    let (mut harness, model, outcome) = harness_for(model);
    harness.run();
    let role = egui::accesskit::Role::ComboBox;
    menus::open_at(&mut harness, role, "Provider", "OpenAI");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!egui::Popup::is_any_open(&harness.ctx));
    assert_eq!(menus::focused(&harness), "Provider");
    assert!(!model.lock().unwrap().confirm_discard);
    assert_eq!(*outcome.lock().unwrap(), None);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(model.lock().unwrap().confirm_discard);
}

/// Finding: with config.toml pointing at another origin than the running
/// one, a save from a non-Provider page switched origins unconfirmed. The
/// confirmation is shown on every page, and Save waits for it.
#[test]
fn an_origin_change_is_confirmed_from_any_page() {
    let mut model = model_on(SettingsTab::Appearance);
    model.origin_anchor = Some(model.cfg.clone());
    model.cfg.provider.base_url = "https://proxy.example.com/v1".into();
    model.original = model.cfg.clone();
    model.cfg.ui.theme = "light".into();
    let (mut harness, model, _outcome) = harness_for(model);
    harness.run();
    let confirm = "I confirm sending API credentials and text to this new provider origin";
    assert!(label_exists(&harness, confirm));
    assert!(
        harness.get_by_label("Save").accesskit_node().is_disabled(),
        "Save waits for the confirmation"
    );
    harness.get_by_label(confirm).click();
    harness.run();
    assert!(model.lock().unwrap().provider_origin_change_confirmed);
}

/// Round-7 finding: a key typed for one keychain account became an undo
/// checkpoint; after switching account (which clears the draft), Cmd+Z in
/// **New key** restored it into the other account's draft.
#[test]
fn undo_in_new_key_cannot_restore_a_key_typed_for_another_connection() {
    let mut m = model_on(SettingsTab::Provider);
    m.focus_key_field = true;
    let (mut harness, model, _outcome) = harness_for(m);
    harness.run();
    harness.event(egui::Event::Text("sk-typed-for-old".into()));
    // Let the typed text settle into an undo checkpoint.
    harness.run_steps(12);
    assert_eq!(model.lock().unwrap().api_key.as_str(), "sk-typed-for-old");

    model.lock().unwrap().cfg.provider.api_key.account = "another-account".into();
    harness.run_steps(2);
    assert!(model.lock().unwrap().api_key.is_empty(), "draft dropped");

    model.lock().unwrap().focus_key_field = true;
    harness.run_steps(2);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run_steps(2);
    assert!(
        model.lock().unwrap().api_key.is_empty(),
        "undo restored {:?} into the new account's draft",
        model.lock().unwrap().api_key.as_str()
    );
}

/// Round-7 finding: in a 700×480 repair window **New key** got keyboard
/// focus below the pinned footer; typing went into a field the user could
/// not see. Programmatic focus now scrolls the field, focus ring included,
/// into the visible body.
#[test]
fn repair_focus_scrolls_the_new_key_field_into_view() {
    let mut m = model_on(SettingsTab::Provider);
    m.repair_banner = clipt9n::ui::settings::key_rejected_banner(
        "https://api.anthropic.com",
        KeyStorage::Keychain,
        "",
    );
    m.focus_key_field = true;
    let model = Arc::new(Mutex::new(m));
    let model_clone = Arc::clone(&model);
    let size = egui::vec2(700.0, 480.0);
    let mut harness = Harness::builder()
        .with_context_setup(clipt9n::ui::theme::install)
        .allow_missing_glyphs()
        .with_size(size)
        .build_ui(move |ui| {
            let rect = ui.ctx().content_rect();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.set_clip_rect(rect);
            let _ = draw(&mut child, &mut model_clone.lock().unwrap());
        });
    harness.run_steps(30);
    let field = harness
        .query_all(egui_kittest::kittest::by().role(egui::accesskit::Role::PasswordInput))
        .next()
        .expect("New key field");
    assert!(field.is_focused(), "New key has keyboard focus");
    let ring = field.rect().expand(4.0);
    let footer_top = harness.get_by_label("Save").rect().min.y;
    assert!(
        ring.min.y >= 0.0 && ring.max.y <= footer_top - 4.0,
        "field + ring {ring:?} not inside the body above the footer (Save at y={footer_top})"
    );
}

/// Round-10 audit: Settings fields had positional (auto) ids, so a
/// reopened form shared each field's undo history with the last session:
/// Undo in a fresh Slot 1 label recalled text typed in a discarded one.
/// Fields are keyed by session and field now.
#[test]
fn undo_never_recalls_a_discarded_sessions_text() {
    let (mut harness, model, _) = harness_for(model_on(SettingsTab::Actions));
    harness.run();
    harness.get_by_label(&row("English", 1, 8)).click();
    harness.run();
    let original = model.lock().unwrap().cfg.languages.slot_1.label.clone();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, "Language")
        .click();
    harness.run();
    harness.key_press(egui::Key::End);
    for word in [" discarded", " draft"] {
        harness.event(egui::Event::Text(word.into()));
        harness.run_steps(12);
    }
    assert_eq!(
        model.lock().unwrap().cfg.languages.slot_1.label,
        format!("{original} discarded draft")
    );

    // Discard; open the form again.
    *model.lock().unwrap() = model_on(SettingsTab::Actions);
    harness.run();
    harness.get_by_label(&row("English", 1, 8)).click();
    harness.run();
    harness
        .get_by_role_and_label(egui::accesskit::Role::TextInput, "Language")
        .click();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(
        model.lock().unwrap().cfg.languages.slot_1.label,
        original,
        "nothing recalled"
    );
}

/// Round-10 audit (Setup P2, same rule here): a revealed key field is
/// re-masked whenever the credential storage changes, so the next key
/// pasted never appears in plain text.
#[test]
fn switching_key_storage_re_masks_the_key_field() {
    let mut m = model_on(SettingsTab::Provider);
    m.show_key = true;
    let (mut harness, model, _) = harness_for(m);
    harness.run();
    harness.get_by_value("System keychain").click();
    harness.run();
    harness.get_by_label("Environment variable").click();
    harness.run();
    let m = model.lock().unwrap();
    assert_eq!(m.key_storage, KeyStorage::Env, "fixture: storage switched");
    assert!(!m.show_key, "re-masked");
}

#[test]
fn a_new_api_key_never_reaches_a_clipboard() {
    for show_key in [false, true] {
        let mut model = model_on(SettingsTab::Provider);
        model.api_key = zeroize::Zeroizing::new("sk-secret".into());
        model.show_key = show_key;
        model.focus_key_field = true;
        let (mut harness, model, _) = harness_for(model);
        harness.run();
        assert_eq!(clipboard::handed_out(&mut harness), [], "shown: {show_key}");
        assert_eq!(&**model.lock().unwrap().api_key, "sk-secret");
        harness.event(egui::Event::Paste("sk-new".into()));
        harness.run();
        assert_eq!(&**model.lock().unwrap().api_key, "sk-new");
    }
}

/// So the test above would see it.
#[test]
fn other_fields_can_be_copied_from() {
    let (mut harness, model, _) = harness_for(model_on(SettingsTab::Provider));
    harness.run();
    harness.get_by_label("Model").focus();
    harness.run();
    let name = model.lock().unwrap().cfg.provider.model.clone();
    let copied = egui::OutputCommand::CopyText(name.clone());
    let selected = egui::OutputCommand::TextSelectionSettled(name);
    assert_eq!(
        clipboard::handed_out(&mut harness),
        [selected, copied.clone(), copied]
    );
    assert_eq!(model.lock().unwrap().cfg.provider.model, "");
}

/// A save rewrites config.toml without its comments: said next to Save,
/// once there is something to save.
#[test]
fn a_dirty_form_says_that_comments_go_to_a_copy() {
    let note = "config.toml has comments. Saving keeps a copy as config.toml.bak.";
    let mut m = model_on(SettingsTab::Appearance);
    m.backup_note = Some(note.into());
    let (mut harness, model, _) = harness_for(m);
    harness.run();
    assert!(!label_exists(&harness, note));
    model.lock().unwrap().cfg.ui.theme = "light".into();
    harness.run();
    assert!(label_exists(&harness, note));
}

#[test]
fn behavior_tells_the_state_of_the_translation_memory() {
    use clipt9n::memory::MemoryError;
    use clipt9n::ui::memory::Status;
    let still = "Translation memory is still on (124 stored).";
    for (memory, says) in [
        (Status::Off { stored: 0 }, "Off"),
        (Status::Off { stored: 124 }, "Off, 124 still stored"),
        (Status::Opening, "On"),
        (Status::On { stored: 124 }, "On, 124 stored"),
        (Status::Paused(MemoryError::InUse), "Paused"),
    ] {
        for history in [true, false] {
            let mut model = model_on(SettingsTab::Behavior);
            model.memory = memory.clone();
            model.cfg.history.enabled = history;
            model.original = model.cfg.clone();
            let (mut harness, _, outcome) = harness_for(model);
            harness.set_size(egui::vec2(700.0, 1200.0));
            harness.run();
            assert!(label_exists(&harness, says), "{memory:?}");
            // Turning History off doesn't turn this off.
            let is_on = matches!(memory, Status::On { .. });
            assert_eq!(label_exists(&harness, still), is_on && !history);
            harness.get_by_label("Open translation memory…").click();
            harness.run();
            assert_eq!(*outcome.lock().unwrap(), Some(SettingsOutcome::OpenMemory));
        }
    }
}
