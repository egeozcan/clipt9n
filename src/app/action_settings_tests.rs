//! Saving in Settings with a list of actions next to config.toml: each
//! file is written only if its own part changed, and both or neither.

use std::collections::BTreeSet;
use std::path::Path;

use super::golden_tests::{files, start, CASES};
use super::{AppState, ClipApp};
use crate::actions::{Actions, Item, FILE, LAST_GOOD_FILE};
use crate::ui::conflict::ConflictAction;
use crate::ui::settings::{SettingsModel, SettingsTab};

const BROKEN: &str = "[[action]\nid = \"slot_1\" # mine\n";

fn ctx() -> egui::Context {
    egui::Context::default()
}

fn read(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name)).ok()
}

/// Settings, freshly opened.
fn open(app: &ClipApp) -> Box<SettingsModel> {
    Box::new(app.build_settings_model())
}

/// What the form does when the first two rows are swapped.
fn swap_first_two(model: &mut SettingsModel) {
    let mut list = model.actions.list().clone();
    list.rows.swap(0, 1);
    model.actions.set_list(list);
}

fn change_theme(model: &mut SettingsModel) {
    model.cfg.ui.theme = "light".into();
}

/// Settings stayed open: the form as it is now.
fn still_open(app: &mut ClipApp) -> Box<SettingsModel> {
    match std::mem::replace(&mut app.app_state, AppState::Idle) {
        AppState::Settings { model } => model,
        other => panic!("Settings should be open, not {}", other.label()),
    }
}

fn saved(app: &ClipApp) {
    assert!(
        matches!(app.app_state, AppState::Idle),
        "{}",
        app.app_state.label()
    );
}

fn names(app: &ClipApp) -> Vec<String> {
    let rows = app.actions.rows_for_picker(&app.cfg);
    rows.into_iter().map(|row| row.name).collect()
}

/// Every key of a TOML file, with the tables it is in.
fn keys(text: &str) -> BTreeSet<String> {
    fn walk(table: &toml::Table, prefix: &str, out: &mut BTreeSet<String>) {
        for (key, value) in table {
            let path = format!("{prefix}{key}");
            if let Some(inner) = value.as_table() {
                walk(inner, &format!("{path}."), out);
            }
            out.insert(path);
        }
    }
    let mut out = BTreeSet::new();
    walk(&text.parse().unwrap(), "", &mut out);
    out
}

/// A setting of config.toml never creates actions.toml or touches one,
/// not even one that is broken.
#[test]
fn a_save_without_a_changed_list_leaves_actions_toml_alone() {
    for case in CASES {
        let (dir, mut app, ..) = start(case);
        let mut model = open(&app);
        change_theme(&mut model);
        app.save_settings(&ctx(), model, None);
        saved(&app);
        assert_eq!(app.cfg.ui.theme, "light", "{case}");
        assert_eq!(read(dir.path(), FILE), None, "{case}");
        assert_eq!(read(dir.path(), LAST_GOOD_FILE), None, "{case}");

        std::fs::write(dir.path().join(FILE), BROKEN).unwrap();
        let mut model = open(&app);
        model.cfg.ui.theme = "dark".into();
        app.save_settings(&ctx(), model, None);
        saved(&app);
        assert_eq!(read(dir.path(), FILE).as_deref(), Some(BROKEN), "{case}");
    }
}

/// The other way round: a changed list writes only actions.toml, and
/// doesn't need the main key.
#[test]
fn a_save_of_the_list_leaves_config_toml_alone() {
    for case in CASES {
        let (dir, mut app, ..) = start(case);
        app.cfg.provider.api_key.env_var = "CLIPT9N_NOT_SET".into();
        let before = files(dir.path());
        let first = names(&app)[1].clone();
        let mut model = open(&app);
        swap_first_two(&mut model);
        app.save_settings(&ctx(), model, None);
        saved(&app);
        assert_eq!(names(&app)[0], first, "{case}: in use at once");
        let mut after = files(dir.path());
        after.retain(|(path, _)| path != Path::new(FILE) && path != Path::new(LAST_GOOD_FILE));
        assert_eq!(before, after, "{case}");
        assert!(read(dir.path(), FILE).unwrap().contains("slot_2"));
    }
}

/// The languages stay where 0.2.0 looks for them, and no key is added that
/// it would refuse to start on.
#[test]
fn a_changed_language_is_written_for_0_2_0() {
    let known = {
        let (dir, ..) = start("default");
        keys(&read(dir.path(), "config.toml").unwrap())
    };
    for case in CASES {
        let (dir, mut app, ..) = start(case);
        let known: BTreeSet<String> = known
            .union(&keys(&read(dir.path(), "config.toml").unwrap()))
            .cloned()
            .collect();
        let mut model = open(&app);
        model.cfg.languages.slot_2.label = "Schwäbisch".into();
        app.save_settings(&ctx(), model, None);
        saved(&app);
        let written = read(dir.path(), "config.toml").unwrap();
        let new: Vec<_> = keys(&written).difference(&known).cloned().collect();
        assert!(new.is_empty(), "{case}: {new:?}");
        assert!(written.contains("Schwäbisch"));
        assert_eq!(read(dir.path(), FILE), None, "{case}");
        assert_eq!(names(&app)[1], "Schwäbisch", "{case}");
    }
}

#[test]
fn a_file_that_changed_meanwhile_stops_the_save_before_anything_is_written() {
    // actions.toml: named on its own page, the other edits stay.
    let (dir, mut app, ..) = start("default");
    let mut model = open(&app);
    swap_first_two(&mut model);
    change_theme(&mut model);
    model.tab = SettingsTab::Appearance;
    let theirs = "[[action]]\nid = \"rewrite\"\n";
    std::fs::write(dir.path().join(FILE), theirs).unwrap();
    let before = files(dir.path());
    app.save_settings(&ctx(), model, None);
    let model = still_open(&mut app);
    let mut after = files(dir.path());
    // Reading the file for the banner keeps a copy of it.
    after.retain(|(path, _)| path != Path::new(LAST_GOOD_FILE));
    assert_eq!(before, after);
    assert_eq!(model.tab, SettingsTab::Actions);
    assert!(model.conflict.is_none());
    let conflict = model.actions.conflict.as_ref().expect("the banner");
    assert!(conflict
        .message()
        .starts_with("actions.toml was changed by another program"));
    assert_eq!(model.cfg.ui.theme, "light", "the edit is still there");
    app.settle_actions_conflict(&ctx(), model, ConflictAction::Overwrite);
    saved(&app);
    assert_eq!(app.cfg.ui.theme, "light");
    assert_eq!(names(&app).len(), 8);

    // config.toml: the list isn't written either.
    let (dir, mut app, ..) = start("default");
    let mut model = open(&app);
    swap_first_two(&mut model);
    change_theme(&mut model);
    let config = dir.path().join("config.toml");
    let theirs = std::fs::read_to_string(&config).unwrap() + "\n# theirs\n";
    std::fs::write(&config, &theirs).unwrap();
    app.save_settings(&ctx(), model, None);
    let model = still_open(&mut app);
    assert_eq!(read(dir.path(), "config.toml"), Some(theirs));
    assert_eq!(read(dir.path(), FILE), None);
    assert!(model.actions.conflict.is_none());
    let over = model.conflict.as_ref().expect("the banner").disk;
    app.save_settings(&ctx(), model, Some(over));
    saved(&app);
    assert_eq!(names(&app)[..2], ["Deutsch", "English"]);
}

/// Both files, or neither: the main key can't be stored, so config.toml
/// isn't written and actions.toml is as it was.
#[test]
fn a_failing_config_toml_takes_the_list_back() {
    if !crate::platform::secure_file_storage_supported_for_test() {
        return;
    }
    for existing in [
        None,
        Some("# mine\n[[action]]\nid = \"slot_1\"\n[[action]]\nid = \"custom\"\n"),
    ] {
        let (dir, mut app, ..) = start("default");
        if let Some(text) = existing {
            std::fs::write(dir.path().join(FILE), text).unwrap();
            app.reload_actions();
        }
        let config = read(dir.path(), "config.toml");
        let last_good = read(dir.path(), LAST_GOOD_FILE);
        let rows = names(&app);
        let mut model = open(&app);
        swap_first_two(&mut model);
        std::fs::write(dir.path().join("a-file"), "").unwrap();
        model.key_storage = crate::ui::settings::KeyStorage::File;
        model.cfg.provider.api_key.path =
            dir.path().join("a-file/key").to_string_lossy().into_owned();
        model.api_key = zeroize::Zeroizing::new("sk-new".into());
        model.key_draft_for = Some(model.draft_connection());
        app.save_settings(&ctx(), model, None);
        let model = still_open(&mut app);
        assert!(!model.err_msg.is_empty());
        assert!(model.actions.dirty(), "the edit is still there");
        assert_eq!(read(dir.path(), "config.toml"), config);
        assert_eq!(read(dir.path(), FILE).as_deref(), existing);
        assert_eq!(read(dir.path(), LAST_GOOD_FILE), last_good);
        // Proof that the list was written first: its comment went to a copy.
        assert_eq!(read(dir.path(), "actions.toml.bak").as_deref(), existing);
        assert_eq!(names(&app), rows);
    }
}

/// Edits to the list have to settle a broken file first; it is replaced
/// only when that is asked for, and a copy is kept.
#[test]
fn a_broken_file_is_replaced_only_when_asked_and_kept_as_a_copy() {
    let (dir, mut app, ..) = start("default");
    std::fs::write(dir.path().join(FILE), BROKEN).unwrap();
    let mut model = open(&app);
    assert!(model.actions.conflict.is_some(), "said at once");
    swap_first_two(&mut model);
    model.actions.conflict = None;
    app.save_settings(&ctx(), model, None);
    let model = still_open(&mut app);
    assert_eq!(read(dir.path(), FILE).as_deref(), Some(BROKEN));
    assert!(model
        .actions
        .conflict
        .as_ref()
        .is_some_and(|c| c.parse_error.is_some()));

    app.settle_actions_conflict(&ctx(), model, ConflictAction::Overwrite);
    saved(&app);
    assert_eq!(names(&app)[..2], ["Deutsch", "English"]);
    assert_eq!(app.actions_problem, None);
    assert_eq!(
        read(dir.path(), "actions.toml.bak").as_deref(),
        Some(BROKEN)
    );

    // Without any edit, replacing it settles it too.
    std::fs::write(dir.path().join(FILE), BROKEN).unwrap();
    let model = open(&app);
    app.settle_actions_conflict(&ctx(), model, ConflictAction::Overwrite);
    saved(&app);
    assert_eq!(
        names(&app)[..2],
        ["Deutsch", "English"],
        "the last good list"
    );
    assert!(Actions::parse(&read(dir.path(), FILE).unwrap(), dir.path(), &app.cfg).is_ok());
}

/// Conflict › Reload reads the file again, and Copy my version puts the
/// list on the clipboard.
#[test]
fn a_repaired_file_is_reloaded() {
    let (dir, mut app, desktop, _) = start("default");
    std::fs::write(dir.path().join(FILE), BROKEN).unwrap();
    let model = open(&app);
    app.settle_actions_conflict(&ctx(), model, ConflictAction::CopyMine);
    let model = still_open(&mut app);
    let copied = desktop.lock().unwrap().text.clone().unwrap();
    assert!(copied.contains("[[action]]") && copied.contains("slot_5"));
    std::fs::write(dir.path().join(FILE), "[[action]]\nid = \"slot_5\"\n").unwrap();
    app.settle_actions_conflict(&ctx(), model, ConflictAction::Reload);
    let model = still_open(&mut app);
    assert!(model.actions.conflict.is_none());
    assert_eq!(model.actions.list().rows.len(), 1);
}

#[test]
fn a_deleted_file_is_brought_back_or_given_up_at_once() {
    let list = "[[action]]\nid = \"rewrite\"\n[[connection]]\ntype = \"openai\"\n";
    for bring_back in [true, false] {
        let (dir, mut app, ..) = start("default");
        std::fs::write(dir.path().join(FILE), list).unwrap();
        app.reload_actions();
        std::fs::remove_file(dir.path().join(FILE)).unwrap();
        app.refresh_actions();
        assert_eq!(names(&app).len(), 8);
        let mut model = open(&app);
        change_theme(&mut model);
        if bring_back {
            app.bring_back_actions(&mut model);
            assert_eq!(names(&app), ["Rewrite"]);
            assert_eq!(model.actions.list().connections.len(), 1);
        } else {
            app.write_actions_at_once(&mut model, Actions::standard());
            assert_eq!(names(&app).len(), 8);
        }
        assert_eq!(model.err_msg, "");
        assert_eq!(model.actions.problem, None);
        assert!(!model.actions.dirty());
        assert_eq!(model.cfg.ui.theme, "light", "other edits wait for Save");
        assert_ne!(app.cfg.ui.theme, "light");
        assert!(read(dir.path(), FILE).is_some());
        app.refresh_actions();
        assert_eq!(app.actions_problem, None);
    }
}

/// A comment is dropped by the rewrite: said beforehand, kept as a copy.
/// What this version doesn't understand is written back.
#[test]
fn a_rewrite_keeps_comments_in_a_copy_and_unknown_entries_in_the_file() {
    let text = "# my list\n[[action]]\nid = \"slot_1\"\ncolour = \"red\"\n\
                [[action]]\nid = \"x\"\ndoes = \"sing\"\n[later]\non = true\n";
    let (dir, mut app, ..) = start("default");
    std::fs::write(dir.path().join(FILE), text).unwrap();
    let mut model = open(&app);
    assert_eq!(
        model.actions.backup_note.as_deref(),
        Some("actions.toml has comments. Saving keeps a copy as actions.toml.bak.")
    );
    swap_first_two(&mut model);
    app.save_settings(&ctx(), model, None);
    saved(&app);
    assert_eq!(read(dir.path(), "actions.toml.bak").as_deref(), Some(text));
    let written = read(dir.path(), FILE).unwrap();
    for kept in [
        "colour = \"red\"",
        "does = \"sing\"",
        "[later]",
        "on = true",
    ] {
        assert!(written.contains(kept), "{kept} is missing in {written}");
    }
    assert!(matches!(app.actions.rows[0], Item::Broken { .. }));
    assert_eq!(open(&app).actions.backup_note, None);
}
