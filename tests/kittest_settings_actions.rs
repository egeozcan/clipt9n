//! egui_kittest tests for Settings › Actions (`src/ui/settings/actions.rs`).

use std::path::Path;
use std::sync::{Arc, Mutex};

use clipt9n::actions::{Actions, Output, FILE, LAST_GOOD_FILE, PRESETS};
use clipt9n::config::{hotkey_combo_display, option_key_name, Config, Modifier};
use clipt9n::hotkeys::Runs;
use clipt9n::ui::settings::{
    draw, settings_dirty, ActionsForm, KeyStorage, SettingsModel, SettingsOutcome, SettingsTab,
};
use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::Harness;

#[path = "common/clipboard.rs"]
mod clipboard;
#[path = "common/menus.rs"]
mod menus;

struct Rig {
    harness: Harness<'static>,
    model: Arc<Mutex<SettingsModel>>,
    outcome: Arc<Mutex<Option<SettingsOutcome>>>,
}

/// The page for a folder that holds `files`.
fn page(files: &[(&str, &str)]) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    for (name, contents) in files {
        std::fs::write(dir.path().join(name), contents).unwrap();
    }
    let mut cfg = Config::default();
    cfg.provider.api_key.source = "keychain".into();
    rig(SettingsModel {
        actions: ActionsForm::new(Actions::load(dir.path(), &cfg)),
        original: cfg.clone(),
        cfg,
        tab: SettingsTab::Actions,
        key_storage: KeyStorage::Keychain,
        keychain_available: true,
        has_stored_key: true,
        ..Default::default()
    })
}

fn rig(model: SettingsModel) -> Rig {
    let model = Arc::new(Mutex::new(model));
    let outcome = Arc::new(Mutex::new(None));
    let (m, o) = (Arc::clone(&model), Arc::clone(&outcome));
    let mut harness = Harness::builder()
        .with_size(egui::vec2(700.0, 1400.0))
        .with_context_setup(clipt9n::ui::theme::install)
        .build_ui(move |ui| {
            if let Some(got) = draw(ui, &mut m.lock().unwrap()) {
                *o.lock().unwrap() = Some(got);
            }
        });
    harness.run();
    Rig {
        harness,
        model,
        outcome,
    }
}

impl Rig {
    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.run();
    }

    fn row(&mut self, name: &str, position: usize) {
        let of = self.names().len();
        self.click(&format!("{name}, position {position} of {of}"));
    }

    fn press(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run();
    }

    fn type_text(&mut self, text: &str) {
        self.harness.event(egui::Event::Text(text.into()));
        self.harness.run();
    }

    fn has(&self, label: &str) -> bool {
        self.harness.query_by_label(label).is_some()
    }

    fn enabled(&self, button: &str) -> bool {
        !self
            .harness
            .get_by_role_and_label(Role::Button, button)
            .accesskit_node()
            .is_disabled()
    }

    fn focused(&self) -> String {
        self.harness
            .query_all(By::new().predicate(|node| node.is_focused()))
            .next()
            .and_then(|n| {
                let node = n.accesskit_node();
                node.label()
                    .or_else(|| node.labelled_by().next().and_then(|l| l.value()))
            })
            .unwrap_or_default()
    }

    fn says(&self, message: &str) -> bool {
        self.harness
            .query_all_by_role(Role::Status)
            .any(|n| n.accesskit_node().label().as_deref() == Some(message))
    }

    fn list(&self) -> Actions {
        let model = self.model.lock().unwrap();
        model.actions.candidate(&model.cfg)
    }

    fn names(&self) -> Vec<String> {
        let cfg = self.model.lock().unwrap().cfg.clone();
        self.list()
            .rows_for_picker(&cfg)
            .into_iter()
            .map(|row| row.name)
            .collect()
    }

    fn dirty(&self) -> bool {
        settings_dirty(&self.model.lock().unwrap())
    }
}

const STANDARD: [&str; 8] = [
    "English",
    "Deutsch",
    "Deutsch (formell)",
    "Türkçe",
    "Türkçe (resmî)",
    "Fix grammar",
    "Rewrite",
    "Custom…",
];

#[test]
fn a_filled_in_action_is_added_at_the_end_and_opened() {
    let mut page = page(&[]);
    assert_eq!(page.names(), STANDARD);
    for (i, (name, instruction)) in PRESETS.into_iter().enumerate() {
        page.click("Add action");
        page.click(name);
        assert!(page.says(&format!("Added at position {}", 9 + i)));
        assert_eq!(page.focused(), "Name");
        let list = page.list();
        let entry = list.rows[8 + i].ok().unwrap();
        assert_eq!(entry.display_name(&Config::default()), name);
        assert_eq!(entry.instruction.as_deref(), Some(instruction));
        assert!(!entry.uses_glossary(), "off for new actions");
    }
    // The ids come from the names.
    let ids: Vec<String> = page.list().rows[8..]
        .iter()
        .map(|row| row.ok().unwrap().id.clone())
        .collect();
    assert_eq!(
        ids,
        [
            "shorten",
            "more-formal",
            "bullet-points",
            "explain-simply",
            "reply-politely"
        ]
    );
    page.click("Save");
    assert_eq!(*page.outcome.lock().unwrap(), Some(SettingsOutcome::Save));
}

/// An action that isn't complete blocks Save, and what is missing is said
/// at the row and, once that is out of sight, above the footer.
#[test]
fn an_incomplete_action_blocks_save_and_says_what_is_missing() {
    let mut page = page(&[]);
    page.click("Add action");
    page.click("Translate to a language");
    assert_eq!(page.focused(), "Language");
    assert!(page.has("It has no language."));
    assert!(!page.enabled("Save"));

    page.click("Hotkeys");
    assert!(page.has("Translate: It has no language. Fix it on the Actions page."));
    assert!(!page.enabled("Save"));

    page.click("Actions");
    page.harness
        .get_by_role_and_label(Role::TextInput, "Language")
        .click();
    page.harness.run();
    page.type_text("Polski");
    assert!(!page.has("It has no language."));
    assert!(page.enabled("Save"));
    assert_eq!(page.names()[8], "Polski");
    assert_eq!(page.list().rows[8].ok().unwrap().id, "polski");

    page.click("Add action");
    page.click("Your own instruction");
    assert_eq!(page.focused(), "Name");
    assert!(page.has("It has no instruction."));
    // It has no name yet, not the one it is stored under.
    page.row("New action", 10);
    page.click("Provider");
    assert!(page.has("New action: It has no instruction. Fix it on the Actions page."));
}

/// A standard action brought back twice would be there twice, with one id:
/// the second can't run.
#[test]
fn undo_after_restore_leaves_one_of_each() {
    let mut page = page(&[]);
    page.row("English", 1);
    page.click("Delete");
    page.click("Restore standard actions");
    assert_eq!(page.names()[7], "English");
    page.click("Undo");
    assert_eq!(page.names(), STANDARD);
    assert!(!page.dirty());
    assert_eq!(page.focused(), "English, position 1 of 8");

    // Changed since: neither of the two is lost.
    page.row("Rewrite", 7);
    page.click("Delete");
    page.click("Restore standard actions");
    page.row("Rewrite", 8);
    page.click("Open in Review");
    page.click("Undo");
    assert_eq!(page.names()[6..], ["Rewrite copy", "Custom…", "Rewrite"]);
    assert!(page.enabled("Save"));
    let list = page.list();
    assert_eq!(list.rows[6].ok().unwrap().id, "rewrite-copy");
    assert_eq!(list.rows[8].ok().unwrap().output, Output::Review);
}

#[test]
fn a_duplicate_is_an_own_action_without_the_shortcut() {
    let toml = "[[action]]\nid = \"slot_3\"\noutput = \"replace\"\n\
                hotkey = { modifier = \"cmd\", option = true, key = \"K\" }\n\
                [[action]]\nid = \"custom\"\n";
    let mut page = page(&[(FILE, toml)]);
    let row = "Deutsch (formell), shortcut Control+Alt+K, position 1 of 2";
    page.click(if cfg!(target_os = "macos") {
        "Deutsch (formell), shortcut Command+Option+K, position 1 of 2"
    } else {
        row
    });
    page.click("Duplicate");
    assert!(page.says("Added at position 3"));
    let list = page.list();
    let copy = list.rows[2].ok().unwrap();
    assert_eq!(copy.id, "deutsch-formell-copy");
    assert_eq!(copy.language.as_deref(), Some("Deutsch (formell)"));
    assert_eq!(copy.code.as_deref(), Some("de"));
    assert_eq!(copy.hotkey, None);
    assert_eq!(copy.output, Output::Copy, "nothing to replace without one");

    // Custom adds glossary terms, and so does its copy.
    page.row("Custom…", 2);
    page.click("Duplicate");
    let list = page.list();
    let copy = list.rows[3].ok().unwrap();
    assert_eq!(copy.display_name(&Config::default()), "Custom copy");
    assert!(copy.uses_glossary());
}

#[test]
fn moving_renumbers_the_rows_and_keeps_the_focus_on_the_row() {
    let mut page = page(&[]);
    page.row("Deutsch", 2);
    page.harness.get_by_label("Move down").focus();
    page.press(Modifiers::NONE, Key::Enter);
    assert_eq!(page.names()[1..3], ["Deutsch (formell)", "Deutsch"]);
    assert!(page.says("Deutsch, position 3 of 8"));
    assert_eq!(page.focused(), "Move down", "press it again to go on");
    page.harness.get_by_label("Move up").focus();
    page.press(Modifiers::NONE, Key::Enter);
    page.press(Modifiers::NONE, Key::Enter);
    assert!(!page.enabled("Move up"), "it is the first now");
    assert_eq!(page.focused(), "Deutsch, position 1 of 8");
    page.click("Move down");
    page.click("Move down");

    page.harness
        .get_by_role_and_label(Role::Button, "Deutsch, position 3 of 8")
        .focus();
    page.harness.run();
    page.press(Modifiers::ALT, Key::ArrowDown);
    page.press(Modifiers::ALT, Key::ArrowDown);
    assert_eq!(page.focused(), "Deutsch, position 5 of 8");
    page.press(Modifiers::ALT, Key::ArrowUp);
    assert_eq!(page.focused(), "Deutsch, position 4 of 8");
    page.press(Modifiers::NONE, Key::ArrowDown);
    assert_ne!(page.focused(), "Deutsch, position 4 of 8", "just the focus");
    assert_eq!(page.names()[3], "Deutsch");
}

#[test]
fn undo_brings_back_every_deleted_action() {
    let mut page = page(&[]);
    page.row("Türkçe", 4);
    page.click("Delete");
    assert!(page.has("Deleted Türkçe."));
    assert!(page.says("Deleted Türkçe"));
    assert_eq!(page.focused(), "Undo");
    page.row("English", 1);
    page.click("Delete");
    page.row("Custom…", 6);
    page.click("Delete");
    assert_eq!(page.names().len(), 5);
    assert!(page.dirty());

    page.press(Modifiers::NONE, Key::Enter);
    assert!(page.says("Custom…, position 6 of 6"));
    assert_eq!(page.focused(), "Undo", "there is more to undo");
    page.press(Modifiers::NONE, Key::Enter);
    page.press(Modifiers::NONE, Key::Enter);
    assert_eq!(page.names(), STANDARD);
    assert!(!page.dirty(), "nothing changed in the end");
    assert_eq!(page.focused(), "Türkçe, position 4 of 8");
    assert!(!page.has("Undo"));
}

#[test]
fn the_last_action_stays_and_standard_ones_can_be_restored() {
    let mut page = page(&[(FILE, "[[action]]\nid = \"rewrite\"\nname = \"Clearer\"\n")]);
    page.row("Clearer", 1);
    assert!(!page.enabled("Delete"));
    assert!(page.has("The list needs at least one action."));

    page.click("Restore standard actions");
    assert!(page.says("7 actions added at the end"));
    assert_eq!(page.focused(), "English, position 2 of 8");
    assert_eq!(page.names()[0], "Clearer");
    assert_eq!(page.names()[1..7], STANDARD[..6]);
    assert_eq!(page.names()[7], "Custom…");
    assert!(!page.enabled("Restore standard actions"));
}

/// What a person wrote is never dropped: a broken entry stays where it is,
/// says why, and can be moved or deleted, not edited.
#[test]
fn a_broken_entry_says_why_and_keeps_its_place() {
    let toml = "[[action]]\nid = \"slot_1\"\n\
                [[action]]\nid = \"x\"\nname = \"Typo\"\ndoes = \"transalte\"\n\
                [[action]]\nid = \"slot_2\"\ncolour = \"red\"\n";
    let mut page = page(&[(FILE, toml)]);
    assert!(page.has("\"does\" can't be \"transalte\" in this version."));
    assert!(page.has("Not known to this version: colour."));
    page.click("Typo, not available, position 2 of 3");
    assert!(!page.has("Duplicate"));
    assert!(!page.has("Name"));
    page.harness
        .get_all_by_label("Open actions.toml")
        .next()
        .unwrap()
        .click();
    page.harness.run();
    assert_eq!(
        *page.outcome.lock().unwrap(),
        Some(SettingsOutcome::OpenActionsFile)
    );
    page.click("Move down");
    let written = page.list().to_toml().unwrap();
    assert!(written.contains("transalte") && written.contains("colour"));
    assert!(page.enabled("Save"), "it was broken before");
}

#[test]
fn replacing_the_selection_needs_a_shortcut() {
    let mut page = page(&[]);
    page.row("Rewrite", 7);
    assert!(page.has("Needs a shortcut"));
    page.click("Replace the selection");
    assert!(!page.dirty());
    page.click("Open in Review");
    assert_eq!(page.list().rows[6].ok().unwrap().output, Output::Review);

    let toml = "[[action]]\nid = \"rewrite\"\n\
                hotkey = { modifier = \"cmd\", shift = true, key = \"K\" }\n";
    let mut page = self::page(&[(FILE, toml)]);
    page.model.lock().unwrap().actions.open_row(0);
    page.harness.run();
    assert!(!page.has("Needs a shortcut"));
    page.click("Replace the selection");
    assert_eq!(page.list().rows[0].ok().unwrap().output, Output::Replace);
    assert!(page.has(
        "Replaces the selection when you use the shortcut. From the picker, the result is copied."
    ));
}

/// The window that asks for the instruction has the focus by then.
#[test]
fn an_action_that_asks_never_offers_to_replace() {
    const NOTE: &str = "Its result is copied. Only an action with a saved instruction can \
                        replace the selection.";
    let toml = "[[action]]\nid = \"custom\"\noutput = \"replace\"\n\
                hotkey = { modifier = \"cmd\", shift = true, key = \"K\" }\n";
    let mut page = page(&[(FILE, toml)]);
    assert!(page.has(NOTE), "also on the closed row");
    page.model.lock().unwrap().actions.open_row(0);
    page.harness.run();
    assert!(page.has("Needs a saved instruction"));
    assert!(page.has("Copies the result to the clipboard."));
    page.click("Replace the selection");
    assert!(!page.dirty());
    page.click("Copy");
    assert!(!page.has(NOTE));
    assert_eq!(page.list().rows[0].ok().unwrap().output, Output::Copy);
}

/// The language of a standard action is config.toml's, not the list's.
#[test]
fn a_standard_language_is_edited_in_the_config() {
    let mut page = page(&[]);
    page.row("English", 1);
    page.harness
        .get_by_role_and_label(Role::TextInput, "Language")
        .click();
    page.harness.run();
    page.press(Modifiers::NONE, Key::End);
    page.type_text(" (UK)");
    assert_eq!(page.names()[0], "English (UK)", "the row follows");
    assert!(page.has("English (UK), position 1 of 8"));
    let model = page.model.lock().unwrap();
    assert_eq!(model.cfg.languages.slot_1.label, "English (UK)");
    assert!(!model.actions.dirty());
}

#[test]
fn a_deleted_file_can_be_brought_back_or_given_up() {
    let last = "[[action]]\nid = \"slot_2\"\n";
    for (button, outcome) in [
        (
            "Bring back the last list",
            SettingsOutcome::BringBackActions,
        ),
        (
            "Keep the standard actions",
            SettingsOutcome::KeepStandardActions,
        ),
    ] {
        let mut page = page(&[(LAST_GOOD_FILE, last)]);
        assert!(page.has("actions.toml is gone. Showing the standard actions."));
        page.click(button);
        assert_eq!(*page.outcome.lock().unwrap(), Some(outcome));
    }
    // With edits of its own, the list is settled by Save.
    let mut page = page(&[(LAST_GOOD_FILE, last)]);
    page.row("English", 1);
    page.click("Delete");
    assert!(page.has("actions.toml is gone. Showing the standard actions."));
    assert!(!page.has("Bring back the last list"));
}

#[test]
fn a_file_with_an_error_offers_to_open_reload_or_replace_it() {
    let mut page = page(&[(FILE, "[[action]\n")]);
    assert!(page.has(
        "actions.toml has an error: line 1, column 10: unclosed array table, expected `]`. This \
         window shows the standard actions. Open the file to fix it (then Reload), or replace it \
         with these settings (a copy of it is kept)."
    ));
    page.click("Replace with these settings");
    assert_eq!(
        *page.outcome.lock().unwrap(),
        Some(SettingsOutcome::ActionsConflict(
            clipt9n::ui::conflict::ConflictAction::Overwrite
        ))
    );
}

/// The whole page without a mouse: open a row, change it, add an action
/// from the menu, save.
#[test]
fn the_page_works_by_keyboard() {
    let mut page = page(&[]);
    let tab_to = |page: &mut Rig, label: &str| {
        for _ in 0..80 {
            if page.focused() == label {
                return;
            }
            page.press(Modifiers::NONE, Key::Tab);
        }
        panic!("{label} can't be reached; focus is on {:?}", page.focused());
    };
    tab_to(&mut page, "Fix grammar, position 6 of 8");
    page.press(Modifiers::NONE, Key::Enter);
    let row = page.harness.get_by_label("Fix grammar, position 6 of 8");
    assert_eq!(row.accesskit_node().data().is_expanded(), Some(true));
    tab_to(&mut page, "Name");
    page.type_text("Korrektur");
    tab_to(&mut page, "Open in Review");
    page.press(Modifiers::NONE, Key::Space);
    tab_to(&mut page, "Move up");
    page.press(Modifiers::NONE, Key::Enter);
    tab_to(&mut page, "Add action");
    page.press(Modifiers::NONE, Key::Enter);
    tab_to(&mut page, "Shorten");
    page.press(Modifiers::NONE, Key::Enter);
    assert_eq!(page.focused(), "Name");
    let entry = page.list().rows[4].ok().unwrap().clone();
    assert_eq!(entry.name.as_deref(), Some("Korrektur"));
    assert_eq!(entry.output, Output::Review);
    assert_eq!(page.names()[8], "Shorten");
    page.press(Modifiers::COMMAND, Key::S);
    assert_eq!(*page.outcome.lock().unwrap(), Some(SettingsOutcome::Save));
}

/// Every menu of the page closes when an item is chosen with Enter or
/// Space.
#[test]
fn choosing_by_keyboard_closes_the_menu() {
    let toml = "[[action]]\nid = \"mail\"\nname = \"Mail\"\ndoes = \"rewrite\"\n\
                provider = \"openai\"\n[[connection]]\ntype = \"openai\"\n\
                [connection.api_key]\nsource = \"keychain\"\n";
    for (button, item) in [
        ("Send to", "DeepSeek"),
        ("Shortcut", "Super"),
        ("Stored in", "Environment variable"),
    ] {
        let mut page = page(&[(FILE, toml)]);
        page.click(match button {
            "Stored in" => {
                "OpenAI connection, sends to https://api.openai.com/v1, used by 1 action"
            }
            _ => "Mail, sends to https://api.openai.com/v1, position 1 of 1",
        });
        menus::choose(&mut page.harness, Role::ComboBox, button, item);
        if button != "Shortcut" {
            // That one goes on to the letter when it is new.
            assert_eq!(page.focused(), button);
        }
        let list = page.list();
        let mail = list.entry("mail").unwrap();
        let chosen = match button {
            "Send to" => mail.provider.as_deref() == Some("deepseek"),
            "Shortcut" => mail.hotkey.as_ref().unwrap().modifier == "super",
            _ => list.connection("openai").unwrap().api_key.source == "env",
        };
        assert!(chosen, "{button}");
    }
    let mut page = page(&[]);
    menus::choose(
        &mut page.harness,
        Role::Button,
        "Add action",
        "Your own instruction",
    );
    assert_eq!(page.names().len(), 10, "once with each key");
}

/// The list is limited to what the picker shows.
#[test]
fn a_full_list_takes_no_more_actions() {
    let toml: String = (0..99)
        .map(|i| format!("[[action]]\nid = \"a{i}\"\nname = \"A{i}\"\ndoes = \"rewrite\"\n"))
        .collect();
    let mut page = page(&[(FILE, &toml)]);
    assert!(page.has("The list is full (99 actions)."));
    assert!(!page.enabled("Add action"));
    assert!(!page.enabled("Restore standard actions"));
    page.row("A0", 1);
    assert!(!page.enabled("Duplicate"));
}

/// Fixtures in this file parse where the app does.
#[test]
fn the_page_keeps_connections_it_does_not_show() {
    let toml = "[[action]]\nid = \"slot_1\"\n[[connection]]\ntype = \"openai\"\n";
    let parsed = Actions::parse(toml, Path::new("/c"), &Config::default()).unwrap();
    let page = page(&[(FILE, toml)]);
    assert_eq!(page.list().connections.len(), parsed.connections.len());
}

// --- where actions send, and with which key ---

/// A page whose main connection reads `var` for `address`.
fn page_with_main_variable(var: &str, address: &str, toml: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(FILE), toml).unwrap();
    let mut cfg = Config::default();
    cfg.provider.kind = "openai".into();
    cfg.provider.base_url = address.into();
    cfg.provider.api_key.source = "env".into();
    cfg.provider.api_key.env_var = var.into();
    rig(SettingsModel {
        actions: ActionsForm::new(Actions::load(dir.path(), &cfg)),
        original: cfg.clone(),
        cfg,
        tab: SettingsTab::Actions,
        key_storage: KeyStorage::Env,
        keychain_available: true,
        ..Default::default()
    })
}

impl Rig {
    fn choose(&mut self, field: &str, option: &str) {
        self.harness
            .get_by_role_and_label(Role::ComboBox, field)
            .click();
        self.harness.run();
        self.click(option);
    }

    /// Replace the text of a field.
    fn fill(&mut self, field: &str, text: &str) {
        self.input(field).focus();
        self.harness.run();
        self.press(Modifiers::COMMAND, Key::A);
        if text.is_empty() {
            self.press(Modifiers::NONE, Key::Backspace);
        } else {
            self.type_text(text);
        }
    }

    fn input<'a>(&'a self, field: &'a str) -> egui_kittest::Node<'a> {
        [
            Role::TextInput,
            Role::PasswordInput,
            Role::MultilineTextInput,
        ]
        .into_iter()
        .find_map(|role| self.harness.query_by_role_and_label(role, field))
        .unwrap_or_else(|| panic!("no field {field}"))
    }

    fn connection(&self, kind: &str) -> Option<clipt9n::config::ProviderConfig> {
        self.list().connection(kind).cloned()
    }

    /// Kinds of the keys a Save would store.
    fn typed_keys(&self) -> Vec<String> {
        let mut model = self.model.lock().unwrap();
        let keys = model.actions.typed_keys();
        keys.into_iter().map(|(kind, _)| kind).collect()
    }
}

#[test]
fn choosing_a_new_provider_asks_for_its_own_key_in_place() {
    let mut page = page(&[]);
    page.row("Fix grammar", 6);
    page.choose("Send to", "OpenAI");
    let connection = page.connection("openai").unwrap();
    assert_eq!(connection.base_url, "https://api.openai.com/v1");
    assert_eq!(connection.api_key.source, "keychain", "as the main key");
    assert_eq!(connection.api_key.account, "openai-actions");
    assert!(page.has("Enter the key for api.openai.com."));
    assert!(!page.enabled("Save"));
    page.click("Hotkeys");
    assert!(page.has("OpenAI: Enter the key for api.openai.com. Fix it on the Actions page."));
    page.click("Actions");

    page.fill("Key", "sk-own");
    assert!(page.enabled("Save"));
    assert_eq!(page.typed_keys(), ["openai"]);
    assert!(page.has("Fix grammar, sends to https://api.openai.com/v1, position 6 of 8"));
    assert!(page.has("OpenAI connection, sends to https://api.openai.com/v1, used by 1 action"));

    // A model of its own, only for this action.
    page.fill("Model", "gpt-big");
    assert_eq!(
        page.list().entry("fix_grammar").unwrap().model.as_deref(),
        Some("gpt-big")
    );
    assert_eq!(page.connection("openai").unwrap().model, "gpt-6-luna");

    // Another provider takes its place; nothing is left of the first.
    page.choose("Send to", "DeepSeek");
    assert!(page.connection("openai").is_none());
    assert!(page.connection("deepseek").is_some());
    assert_eq!(page.list().entry("fix_grammar").unwrap().model, None);
    assert!(page.typed_keys().is_empty());
    page.choose("Send to", "Same as Provider (api.anthropic.com)");
    assert!(page.list().connections.is_empty());
    assert!(!page.dirty());
}

#[test]
fn another_address_needs_consent_and_drops_what_was_typed_for_the_old_one() {
    const CONSENT: &str = "I confirm sending API credentials and text to this new provider origin";
    let mut page = page(&[]);
    page.row("Fix grammar", 6);
    page.choose("Send to", "OpenAI");
    page.fill("Key", "sk-own");
    page.fill("Base URL", "https://llm.example.com/openai");
    assert!(page.typed_keys().is_empty(), "typed for another address");
    assert!(page.has("Texts and the key will go to https://llm.example.com."));
    page.fill("Key", "sk-gateway");
    assert!(!page.enabled("Save"));
    page.click(CONSENT);
    assert!(page.enabled("Save"));
    // Another tenant behind the same host is another address.
    page.fill("Base URL", "https://llm.example.com/other");
    page.fill("Key", "sk-other");
    assert!(!page.enabled("Save"), "agreed to for the first one only");
    page.fill("Base URL", "http://llm.example.com/");
    assert!(page.has("The address must use HTTPS for remote hosts."));
    assert!(!page.enabled("Save"));
}

/// An instruction can be pasted and copied; a key only pasted, and stored
/// without the line break that came with it.
#[test]
fn the_key_of_a_connection_never_reaches_a_clipboard() {
    let mut page = page(&[]);
    page.row("Fix grammar", 6);
    page.choose("Send to", "OpenAI");
    page.input("Key").focus();
    page.harness.run();
    page.harness.event(egui::Event::Paste("sk-pasted\n".into()));
    page.harness.run();
    let key = |page: &Rig| {
        let keys = page.model.lock().unwrap().actions.typed_keys();
        keys.first().map(|(_, key)| key.to_string())
    };
    for show in [false, true] {
        if show {
            page.click("Show key (reveal as plain text)");
        }
        page.input("Key").focus();
        page.harness.run();
        assert_eq!(clipboard::handed_out(&mut page.harness), [], "{show}");
        assert_eq!(key(&page).as_deref(), Some("sk-pasted"));
    }

    page.click("Add action");
    page.click("Your own instruction");
    page.input("Instruction").focus();
    page.harness.run();
    page.harness.event(egui::Event::Paste("Be brief".into()));
    page.harness.run();
    let copied = egui::OutputCommand::CopyText("Be brief".into());
    assert!(clipboard::handed_out(&mut page.harness).contains(&copied));
}

const OPENAI: &str = "[[action]]\nid = \"fix_grammar\"\nprovider = \"openai\"\n\
                      [[action]]\nid = \"rewrite\"\n\
                      [[connection]]\ntype = \"openai\"\n";

/// Its key is kept as long as the address stays.
#[test]
fn a_connection_is_edited_at_the_end_of_the_page() {
    let toml = format!("{OPENAI}[connection.api_key]\nsource = \"keychain\"\n");
    let mut page = page(&[(FILE, &toml)]);
    page.click("Fix grammar, sends to https://api.openai.com/v1, position 1 of 2");
    page.click("Edit the OpenAI connection");
    let head = "OpenAI connection, sends to https://api.openai.com/v1, used by 1 action";
    assert_eq!(page.focused(), head);
    page.fill("Model", "gpt-big");
    assert!(page.enabled("Save"), "the stored key stays");
    assert!(!page.enabled("Remove"));
    assert!(page.has("Used by Fix grammar, so it can't be removed."));
    page.fill("Base URL", "https://eu.api.openai.com/v1");
    assert!(page.has("Texts and the key will go to https://eu.api.openai.com."));
    page.click("I confirm sending API credentials and text to this new provider origin");
    assert!(page.has("Enter the key for https://eu.api.openai.com."));
    assert!(!page.enabled("Save"));
}

#[test]
fn an_unused_connection_can_be_removed() {
    let toml = OPENAI.replace("provider = \"openai\"\n", "");
    let mut page = page(&[(FILE, &toml)]);
    page.click("OpenAI connection, sends to https://api.openai.com/v1, not used");
    page.click("Remove");
    assert!(page.list().connections.is_empty());
    assert!(page.says("Removed the connection"));
    assert_eq!(page.focused(), "Rewrite, position 2 of 2");
    assert!(page.enabled("Save"));
}

/// Two for one provider: neither is used until one is gone.
#[test]
fn one_of_two_equal_connections_can_be_removed() {
    let toml = format!("{OPENAI}[[connection]]\ntype = \"openai\"\nmodel = \"other\"\n");
    let mut page = page(&[(FILE, &toml)]);
    assert!(page.list().connection("openai").is_none());
    let broken = "OpenAI connection, not available, used by 1 action";
    page.harness
        .get_all_by_label(broken)
        .next()
        .unwrap()
        .click();
    page.harness.run();
    page.click("Remove");
    assert_eq!(page.connection("openai").unwrap().model, "other");
}

/// The variable of the main connection never serves a second address.
#[test]
fn a_variable_shared_with_the_main_connection_is_refused() {
    std::env::set_var("CLIPT9N_KITTEST_KEY", "sk-gateway");
    let mut page = page_with_main_variable(
        "CLIPT9N_KITTEST_KEY",
        "https://llm.example.com/v1",
        "[[action]]\nid = \"rewrite\"\nprovider = \"openai\"\n",
    );
    page.click("Rewrite, position 1 of 1");
    assert!(page.has("Uses the connection and the key of the Provider page."));
    page.click("Use another address or key");
    assert_eq!(page.focused(), "Base URL", "its fields are right below");
    page.fill("Variable", "CLIPT9N_KITTEST_KEY");
    assert!(page.has(
        "CLIPT9N_KITTEST_KEY is also used for https://llm.example.com. Name another variable."
    ));
    assert!(!page.enabled("Save"));
    std::env::set_var("CLIPT9N_KITTEST_OTHER_KEY", "sk-own");
    page.fill("Variable", "CLIPT9N_KITTEST_OTHER_KEY");
    assert!(page.enabled("Save"));
    page.fill("Variable", "CLIPT9N_KITTEST_NOT_SET");
    assert!(page.has(
        "$CLIPT9N_KITTEST_NOT_SET isn't set in clipt9n's environment. Set it where clipt9n is \
         launched from, then relaunch clipt9n."
    ));
    assert!(!page.enabled("Save"));
}

#[test]
fn local_ollama_needs_no_key() {
    let mut page = page(&[]);
    page.row("Rewrite", 7);
    page.choose("Send to", "Ollama (local)");
    assert!(page.has("Local Ollama needs no key."));
    assert!(page.enabled("Save"));
}

/// Switching the main provider leaves actions fixed to the old one
/// without a connection: said on both pages, with a way to set it up.
#[test]
fn a_provider_that_is_no_longer_set_up_is_named() {
    let toml = "[[action]]\nid = \"fix_grammar\"\nprovider = \"anthropic\"\n\
                [[action]]\nid = \"rewrite\"\nprovider = \"anthropic\"\nmodel = \"x\"\n";
    let mut page = page(&[(FILE, toml)]);
    assert!(!page.has("Set up Anthropic"), "it is the main provider");
    page.click("Provider");
    page.choose("Provider", "OpenAI");
    assert!(page.has(
        "2 actions are fixed to Anthropic. They can't run until it is set up on the Actions page."
    ));
    page.click("Actions");
    assert!(page
        .has("2 actions are fixed to Anthropic. They can't run until it is set up on this page."));
    page.click("Set up Anthropic");
    assert_eq!(
        page.focused(),
        "Anthropic connection, sends to https://api.anthropic.com/v1, used by 2 actions"
    );
    assert!(!page.has("Set up Anthropic"));
    page.click("Provider");
    page.choose("Provider", "Anthropic (Claude)");
    assert_eq!(page.list().connections.len(), 1, "what was added stays");
}

#[test]
fn base_prompts_open_after_unsaved_changes_were_asked_about() {
    use clipt9n::llm::templates::TemplateKind;
    let mut page = page(&[]);
    page.row("Custom…", 8);
    assert!(page.has("Uses the \"Custom\" base prompt."));
    page.click("Edit base prompts…");
    let open = Some(SettingsOutcome::EditTemplates(TemplateKind::Custom));
    assert_eq!(*page.outcome.lock().unwrap(), open);

    *page.outcome.lock().unwrap() = None;
    page.fill("Name", "Ask");
    page.click("Edit base prompts…");
    assert!(page.has("Discard unsaved changes?"));
    page.click("Keep editing");
    assert_eq!(*page.outcome.lock().unwrap(), None);
    // Esc asks the same question, but leads to a plain close.
    page.press(Modifiers::NONE, Key::Escape);
    page.click("Discard");
    assert_eq!(*page.outcome.lock().unwrap(), Some(SettingsOutcome::Cancel));
    page.click("Edit base prompts…");
    page.click("Discard");
    assert_eq!(*page.outcome.lock().unwrap(), open);
}

// --- shortcuts ---

/// The user's own action with `hotkey`, and Rewrite.
fn with_shortcut(hotkey: &str) -> String {
    format!(
        "[[action]]\nid = \"mail-de\"\nname = \"Kundenmail DE\"\ndoes = \"translate\"\n\
         language = \"German\"\nhotkey = {hotkey}\n[[action]]\nid = \"rewrite\"\n"
    )
}

/// How this system writes that shortcut with `key`.
fn combo(key: &str) -> String {
    hotkey_combo_display("cmd", true, true, key)
}

const CMD_K: &str = "{ modifier = \"cmd\", option = true, shift = true, key = \"K\" }";

#[test]
fn a_shortcut_starts_with_the_usual_keys_and_asks_for_a_letter() {
    let mut page = page(&[]);
    page.row("Rewrite", 7);
    assert!(page.has("Runs this action on the selected text, without the picker."));
    assert!(page.has("Needs a shortcut"));
    page.choose("Shortcut", Modifier::Cmd.display());
    assert_eq!(page.focused(), "Shortcut letter");
    assert!(page.has("The shortcut needs a letter, A–Z."));
    assert!(page.has("Needs a shortcut"), "there is none yet");
    assert!(!page.enabled("Save"));

    page.type_text("k");
    let shortcut = page.list().entry("rewrite").unwrap().hotkey.clone();
    assert_eq!(shortcut.unwrap().display(), combo("K"));
    assert!(page.enabled("Save"));
    assert!(page.has("Sends the selected text to api.anthropic.com right away."));
    let spoken = if cfg!(target_os = "macos") {
        "Command+Option+Shift+K"
    } else {
        "Control+Alt+Shift+K"
    };
    assert!(page.has(&format!("Rewrite, shortcut {spoken}, position 7 of 8")));
    // Another letter takes its place.
    page.type_text("j");
    let shortcut = page.list().entry("rewrite").unwrap().hotkey.clone();
    assert_eq!(shortcut.unwrap().key, "J");

    // One more key than a letter and a modifier.
    page.click(option_key_name());
    assert!(page.enabled("Save"));
    page.click("Shift");
    let why = format!("The shortcut needs {} or Shift as well.", option_key_name());
    assert!(page.has(&why));
    assert!(!page.enabled("Save"));
    page.click("Hotkeys");
    assert!(page.has(&format!("Rewrite: {why} Fix it on the Actions page.")));
}

/// Without a shortcut nothing could be replaced.
#[test]
fn removing_the_shortcut_sets_the_result_back_to_copy() {
    let toml = with_shortcut(CMD_K).replace("[[action]]\nid = \"rewrite\"", "output = \"replace\"");
    let mut page = page(&[(FILE, &toml)]);
    let row = page.harness.get_by_label_contains("Kundenmail DE, ");
    row.click();
    page.harness.run();
    assert!(!page.has("Needs a shortcut"));
    page.choose("Shortcut", "None");
    let entry = page.list().entry("mail-de").unwrap().clone();
    assert_eq!((entry.output, entry.hotkey), (Output::Copy, None));
    assert!(page.says("Result is now Copy"));
    assert!(page.has("Needs a shortcut"));
}

#[test]
fn a_shortcut_that_is_taken_names_both_and_blocks_save() {
    let mut page = page(&[(FILE, &with_shortcut(CMD_K))]);
    page.click("Rewrite, position 2 of 2");
    page.choose("Shortcut", Modifier::Cmd.display());
    page.type_text("K");
    let taken = format!("Rewrite and Kundenmail DE both use {}.", combo("K"));
    assert!(page.has(&taken));
    assert!(!page.enabled("Save"));
    page.type_text("Y");
    assert!(page.enabled("Save"));

    // Taken by one of the four, on the other page.
    page.click("Hotkeys");
    page.model.lock().unwrap().cfg.hotkey.history = {
        let mut history = Config::default().hotkey.history;
        history.enabled = true;
        history.modifier = "cmd".into();
        (history.option, history.shift) = (true, true);
        history.key = "Y".into();
        history
    };
    page.harness.run();
    let clash = format!("Rewrite and History both use {}.", combo("Y"));
    assert!(page.has(&clash), "it can be fixed right here");
    assert!(!page.enabled("Save"));
    page.click("Behavior");
    assert!(page.has(&format!("{clash} Fix it on the Actions page.")));
}

/// A clash that is in the files already stops only what has to do with it.
#[test]
fn a_clash_in_the_files_blocks_no_other_setting() {
    let mut page = page(&[(FILE, &with_shortcut(CMD_K))]);
    {
        let mut model = page.model.lock().unwrap();
        model.cfg.hotkey.history.enabled = true;
        model.cfg.hotkey.history.modifier = "cmd".into();
        model.cfg.hotkey.history.option = true;
        model.cfg.hotkey.history.shift = true;
        model.cfg.hotkey.history.key = "K".into();
        model.original = model.cfg.clone();
    }
    page.harness.run();
    let clash = format!("Kundenmail DE and History both use {}.", combo("K"));
    assert!(page.has(&clash));
    page.model.lock().unwrap().cfg.ui.theme = "dark".into();
    page.harness.run();
    assert!(page.enabled("Save"));
    page.model.lock().unwrap().cfg.hotkey.history.option = false;
    page.harness.run();
    assert!(page.enabled("Save"));
    assert!(
        page.has(&format!(
            "{} is free after a restart. Until then this action works in the picker only.",
            combo("K")
        )),
        "still registered"
    );
}

#[test]
fn a_shortcut_refused_by_the_system_is_said_where_it_can_be_changed() {
    let mut page = page(&[(FILE, &with_shortcut(CMD_K))]);
    let why = &format!(
        "{} is used by another app. This action works in the picker only.",
        combo("K")
    );
    {
        let mut model = page.model.lock().unwrap();
        let entry = model.actions.list().entry("mail-de").unwrap().clone();
        model.actions.refused = vec![entry.usable_hotkey().unwrap().native().unwrap()];
    }
    page.harness.run();
    assert!(page.has(why), "in the closed row");

    page.model
        .lock()
        .unwrap()
        .actions
        .open_refused(&Runs::Action("mail-de".into()));
    page.harness.run();
    assert_eq!(page.focused(), "Shortcut");
    assert!(page.has(&format!("Saved. {why}")));
    page.click("Shortcut letter");
    page.type_text("J");
    assert!(!page.has(why) && !page.has(&format!("Saved. {why}")));
    page.type_text("K");
    assert!(page.has(&format!("Saved. {why}")), "as it is in the file");
    page.fill("Name", "Mail");
    assert!(page.has(why), "not saved any more");
}

/// The reason Settings is still open has to be on the screen.
#[test]
fn a_refused_shortcut_is_scrolled_into_view_with_its_message() {
    let mut page = page(&[(FILE, &with_shortcut(CMD_K))]);
    {
        let mut model = page.model.lock().unwrap();
        let entry = model.actions.list().entry("mail-de").unwrap().clone();
        model.actions.refused = vec![entry.usable_hotkey().unwrap().native().unwrap()];
        model.actions.open_refused(&Runs::Action("mail-de".into()));
    }
    page.harness.set_size(egui::vec2(480.0, 420.0));
    page.harness.run();
    let below = page.harness.get_by_label("Save").rect().top();
    let note = page.harness.get_by_label_contains("Saved. ").rect();
    let field = page
        .harness
        .get_by_role_and_label(Role::ComboBox, "Shortcut")
        .rect();
    assert!(field.top() > 72.0, "below the page's title: {field}");
    assert!(note.bottom() < below, "above the footer: {note}");
}

#[test]
fn a_shortcut_that_is_invalid_in_the_file_is_kept_and_named() {
    let f5 = CMD_K.replace("\"K\"", "\"F5\"");
    let mut page = page(&[(FILE, &with_shortcut(&f5))]);
    assert!(page.has("The shortcut key \"F5\" is not a single letter A–Z."));
    page.click("Rewrite, position 2 of 2");
    page.fill("Name", "Clearer");
    assert!(page.enabled("Save"));

    let unread = page_with_unread_shortcut();
    let mut page = unread;
    page.click("Kundenmail DE, position 1 of 2");
    page.choose("Shortcut", "Ctrl");
    page.type_text("K");
    assert!(page.enabled("Save"));
    let text = page.list().to_toml().unwrap();
    assert_eq!(text.matches("hotkey").count(), 1, "{text}");
}

fn page_with_unread_shortcut() -> Rig {
    page(&[(FILE, &with_shortcut("\"cmd+k\""))])
}

/// There the desktop's own settings run it.
#[test]
fn a_wayland_session_gets_the_command_instead() {
    let mut page = page(&[]);
    page.model.lock().unwrap().actions.no_shortcuts = true;
    page.click("Add action");
    page.click("Shorten");
    assert!(page.has(
        "Shortcuts don't work in Wayland sessions. Add one in your desktop's keyboard settings \
         instead. It uses the text you copied, not the selection. Command: \
         clipt9n --action shorten"
    ));
}

/// A variable that isn't set is no key that could be kept.
#[test]
fn another_place_for_the_key_asks_for_it() {
    let toml = format!(
        "{OPENAI}[connection.api_key]\nsource = \"env\"\nenv_var = \"CLIPT9N_NOT_SET_ANYWHERE\"\n"
    );
    let mut page = page(&[(FILE, &toml)]);
    page.click("OpenAI connection, sends to https://api.openai.com/v1, used by 1 action");
    page.choose("Stored in", KeyStorage::Keychain.label());
    assert!(page.has("Enter the key for api.openai.com."));
    let hint = page
        .input("Key")
        .accesskit_node()
        .data()
        .placeholder()
        .map(str::to_owned);
    assert_eq!(hint.as_deref(), Some("sk-…"), "nothing to leave as it is");
    assert!(!page.enabled("Save"));
    page.fill("Key", "sk-new");
    assert!(page.enabled("Save"));
}

// --- the card on the Hotkeys page that is saved in actions.toml ---

const SCREEN_KEY: &str = "Translate from the screen key";

fn hotkeys_page(actions: &str) -> Rig {
    let files = [(FILE, actions)];
    let mut page = page(if actions.is_empty() { &[] } else { &files });
    page.click("Hotkeys");
    page
}

impl Rig {
    /// The checkbox of the card, which is the last one of its name.
    fn toggle_screen(&mut self) {
        let boxes = self.harness.get_all_by_label("Enabled");
        boxes.last().unwrap().click();
        self.harness.run();
    }

    fn screen_keys(&self) -> Option<String> {
        self.list().screen_hotkey().map(|keys| keys.display())
    }

    fn type_screen_key(&mut self, letter: &str) {
        self.harness.get_by_label(SCREEN_KEY).focus();
        self.harness.run();
        self.type_text(letter);
    }
}

fn screen_table(hotkey: &str) -> String {
    with_shortcut(CMD_K) + &format!("[screen]\nhotkey = {hotkey}\n")
}

#[test]
fn the_shortcut_for_the_screen_is_off_and_starts_with_usable_keys() {
    let mut page = hotkeys_page("");
    assert_eq!(page.screen_keys(), None);
    assert!(page.has("Works right after Save."));
    page.toggle_screen();
    assert_eq!(page.screen_keys(), Some(combo("T")));
    assert!(page.dirty() && page.enabled("Save"));
    assert!(
        !page.has("Takes effect on next launch: hotkey changes."),
        "this one doesn't need it"
    );
    page.type_screen_key("j");
    assert_eq!(page.screen_keys(), Some(combo("J")), "takes its place");
    page.toggle_screen();
    assert!(!page.dirty(), "as it was");
    page.toggle_screen();
    assert_eq!(page.screen_keys(), Some(combo("J")), "not forgotten");
}

#[test]
fn the_card_for_the_screen_names_who_has_its_keys() {
    let mut page = hotkeys_page(&screen_table(&CMD_K.replace("\"K\"", "\"T\"")));
    assert_eq!(page.screen_keys(), Some(combo("T")));
    assert!(!page.dirty());

    // An action has to give way, and is named here.
    page.type_screen_key("K");
    let clash = format!(
        "Kundenmail DE and Translate from the screen both use {}.",
        combo("K")
    );
    assert!(page.has(&clash));
    assert!(!page.enabled("Save"));
    page.click("Actions");
    assert!(page.says(&clash));
    page.click("Behavior");
    assert!(page.has(&format!("{clash} Fix it on the Actions page.")));

    // It gives way itself to the four of config.toml.
    page.click("Hotkeys");
    page.type_screen_key("Y");
    page.model.lock().unwrap().cfg.hotkey.selection.shift = true;
    page.harness.run();
    let clash = format!(
        "Translate from the screen and Selection both use {}.",
        combo("Y")
    );
    assert!(page.has(&clash));
    assert!(!page.enabled("Save"));
    for other in ["Actions", "Behavior"] {
        page.click(other);
        assert!(page.has(&format!("{clash} Fix it on the Hotkeys page.")));
    }
}

#[test]
fn a_key_that_no_shortcut_can_have_blocks_save_unless_the_file_has_it() {
    let mut page = hotkeys_page(&screen_table(&CMD_K.replace("\"K\"", "\"F5\"")));
    let why = "The shortcut key \"F5\" is not a single letter A–Z.";
    assert!(page.has(why));
    page.click("Behavior");
    page.model.lock().unwrap().cfg.ui.confirm_size_threshold = 5;
    page.harness.run();
    assert!(page.enabled("Save"));
    page.click("Hotkeys");
    page.type_screen_key("5");
    assert!(page.has("The shortcut key \"5\" is not a single letter A–Z."));
    assert!(!page.enabled("Save"));
    page.click("Behavior");
    assert!(page.has(
        "Translate from the screen: The shortcut key \"5\" is not a single letter A–Z. Fix it on \
         the Hotkeys page."
    ));
}

#[test]
fn a_table_for_the_screen_that_cannot_be_read_is_kept_until_it_is_set() {
    let mut page = hotkeys_page(&screen_table("\"cmd+t\""));
    let why = "The shortcut in actions.toml can't be read: ";
    let named = |page: &Rig| page.harness.query_by_label_contains(why).is_some();
    assert!(named(&page));
    assert!(!page.dirty(), "looking at it changes nothing");
    page.toggle_screen();
    assert!(!named(&page));
    assert_eq!(page.screen_keys(), Some(combo("T")));
}

#[test]
fn a_refused_shortcut_for_the_screen_is_said_on_its_card() {
    let mut page = hotkeys_page(&screen_table(&CMD_K.replace("\"K\"", "\"T\"")));
    {
        let mut model = page.model.lock().unwrap();
        let keys = model.actions.list().usable_screen_hotkey().unwrap();
        let keys = keys.native().unwrap();
        model.actions.refused = vec![keys];
        model.actions.open_refused(&Runs::Screen);
    }
    page.harness.set_size(egui::vec2(480.0, 420.0));
    page.harness.run();
    assert_eq!(page.focused(), SCREEN_KEY);
    let why = format!(
        "Saved. {} is used by another app. Choose other keys, or use the tray menu.",
        combo("T")
    );
    let below = page.harness.get_by_label("Save").rect().top();
    let note = page.harness.get_by_label(&why).rect();
    assert!(note.bottom() < below, "above the footer: {note}");
}

#[test]
fn where_no_shortcut_works_the_card_says_what_does() {
    let mut page = hotkeys_page(&screen_table(CMD_K));
    page.model.lock().unwrap().actions.no_shortcuts = true;
    page.harness.run();
    assert!(page.has("Shortcuts don't work in Wayland sessions. Use the tray menu."));
    assert!(!page.has("Works right after Save."));
}

#[test]
fn a_broken_file_is_named_on_the_card_that_is_saved_in_it() {
    let page = hotkeys_page("[[action]\n");
    assert!(page.has(
        "actions.toml has an error. Showing the standard actions. Settle it on the Actions page."
    ));
}

#[test]
fn restoring_the_standard_actions_keeps_the_shortcut_for_the_screen() {
    let mut page = page(&[(FILE, &screen_table(&CMD_K.replace("\"K\"", "\"T\"")))]);
    page.click("Restore standard actions");
    assert_eq!(page.names().len(), 9);
    assert_eq!(page.screen_keys(), Some(combo("T")));
}
