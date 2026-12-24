//! Keys of the connections that only actions use: where Settings stores
//! them, when it deletes them, and that a failed save changes none. The
//! keychain is the in-memory one of test binaries; every test has a
//! service name of its own in it.

use super::action_tests::{app_on_file, ctx, Fixture};
use super::golden_tests::settle;
use super::AppState;
use crate::actions::{Actions, FILE, LAST_GOOD_FILE};
use crate::config_commit::{Fault, FAULT};
use crate::secrets::{KeychainSecrets, Secrets};
use crate::ui::conflict::ConflictAction;
use crate::ui::held::ProblemOutcome;
use crate::ui::settings::{KeyStorage, SettingsModel, SettingsTab};
use crate::ui::size_confirm::SizeConfirmOutcome;

const OPENAI: &str = "https://api.openai.com/v1";
const GATEWAY: &str = "https://llm.example.com/v1";

/// Fix grammar over a connection of its own.
fn list(address: &str, source: &str) -> String {
    format!(
        "[[action]]\nid = \"fix_grammar\"\nprovider = \"openai\"\n\
         [[action]]\nid = \"rewrite\"\n\
         [[connection]]\ntype = \"openai\"\nbase_url = \"{address}\"\n\
         [connection.api_key]\nsource = \"{source}\"\nenv_var = \"CLIPT9N_ACTION_KEY\"\n"
    )
}

fn app(service: &str, toml: &str) -> Fixture {
    std::env::set_var("CLIPT9N_ACTION_KEY", "sk-from-the-variable");
    std::env::set_var("CLIPT9N_ACTION_MAIN_KEY", "sk-main");
    let mut f = app_on_file(toml);
    let key = &mut f.app.cfg.provider.api_key;
    key.service = service.into();
    key.source = "env".into();
    key.env_var = "CLIPT9N_ACTION_MAIN_KEY".into();
    std::fs::write(&f.app.cfg_path, toml::to_string(&f.app.cfg).unwrap()).unwrap();
    f.app.reload_actions();
    f
}

fn keychain(service: &str, account: &str) -> KeychainSecrets {
    KeychainSecrets::new(service, account)
}

fn stored(service: &str, account: &str) -> Option<String> {
    let key = keychain(service, account).snapshot_api_key().unwrap();
    key.map(|key| key.to_string())
}

fn store(service: &str, account: &str, key: &str) {
    keychain(service, account)
        .restore_api_key(Some(zeroize::Zeroizing::new(key.into())))
        .unwrap();
}

impl Fixture {
    fn settings(&self) -> Box<SettingsModel> {
        Box::new(self.app.build_settings_model())
    }

    fn edit(&self, model: &mut SettingsModel, toml: &str) {
        let list = Actions::parse(toml, self.dir.path(), &model.cfg).unwrap();
        model.actions.set_list(list);
    }

    fn save(&mut self, model: Box<SettingsModel>) {
        self.app.save_settings(&ctx(), model, None);
        let label = self.app.app_state.label();
        if let AppState::Settings { model } = &self.app.app_state {
            panic!("{label}: {}", model.err_msg);
        }
    }

    /// The reason a save was refused with.
    fn refused(&mut self, model: Box<SettingsModel>) -> String {
        self.app.save_settings(&ctx(), model, None);
        match std::mem::replace(&mut self.app.app_state, AppState::Idle) {
            AppState::Settings { model } => model.err_msg,
            other => panic!("saved: {}", other.label()),
        }
    }

    /// A new main key for a place that can't be written: the last part of
    /// the save fails.
    fn main_key_cannot_be_stored(&self, model: &mut SettingsModel) {
        std::fs::write(self.dir.path().join("a-file"), "").unwrap();
        model.key_storage = KeyStorage::File;
        let path = self.dir.path().join("a-file/key");
        model.cfg.provider.api_key.path = path.to_string_lossy().into_owned();
        model.api_key = zeroize::Zeroizing::new("sk-main-new".into());
        model.key_draft_for = Some(model.draft_connection());
    }

    fn file(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(name)).ok()
    }

    /// Where the action at `position` sent, and with which key.
    fn run(&mut self, position: u8) -> (String, String) {
        self.pick(position);
        settle(&mut self.app);
        let sent = self.sent().pop().expect("something was sent");
        (sent.to, sent.key)
    }
}

#[test]
fn a_typed_key_goes_to_a_place_of_its_own() {
    let service = "clipt9n-own-place";
    store(service, "openai", "sk-of-a-gateway");
    let mut f = app(service, "[[action]]\nid = \"fix_grammar\"\n");
    let mut model = f.settings();
    f.edit(&mut model, &list(OPENAI, "keychain"));
    let config = f.file("config.toml");
    let why = f.refused(model.clone());
    assert!(
        why.ends_with("OpenAI: Enter the key for api.openai.com."),
        "{why}"
    );
    assert_eq!(stored(service, "openai-actions"), None);

    model.actions.type_key("openai", "sk-own");
    f.save(model);
    assert_eq!(stored(service, "openai-actions").unwrap(), "sk-own");
    assert_eq!(stored(service, "openai").unwrap(), "sk-of-a-gateway");
    assert_eq!(f.file("config.toml"), config);
    let written = f.file(FILE).unwrap();
    for secret in ["sk-own", "account", "service", "path"] {
        assert!(!written.contains(secret), "{secret} in {written}");
    }
    assert_eq!(f.run(1), (OPENAI.into(), "sk-own".into()));
}

/// Two addresses never see each other's key, whatever the storage is.
#[test]
fn a_new_address_starts_without_the_old_key() {
    let service = "clipt9n-new-address";
    store(service, "openai-actions", "sk-old");
    let mut f = app(service, &list(OPENAI, "keychain"));
    assert_eq!(f.run(1), (OPENAI.into(), "sk-old".into()));

    let mut model = f.settings();
    f.edit(&mut model, &list(GATEWAY, "keychain"));
    model.actions.type_key("openai", "sk-typed");
    f.edit(&mut model, &list(GATEWAY, "env"));
    f.save(model);
    assert_eq!(stored(service, "openai-actions"), None, "deleted");
    assert_eq!(
        f.run(1),
        (GATEWAY.into(), "sk-from-the-variable".into()),
        "a key typed for another storage isn't stored"
    );

    // Back to the first address, whose key is gone.
    let mut model = f.settings();
    f.edit(&mut model, &list(OPENAI, "keychain"));
    assert!(!f.refused(model).is_empty());
}

#[test]
fn a_key_file_is_deleted_with_its_address() {
    if !crate::platform::secure_file_storage_supported_for_test() {
        return;
    }
    let mut f = app("clipt9n-key-file", &list(OPENAI, "file"));
    let mut model = f.settings();
    model.actions.type_key("openai", "sk-file");
    f.save(model);
    assert_eq!(f.file("api-key-openai-actions").unwrap().trim(), "sk-file");
    assert_eq!(f.run(1), (OPENAI.into(), "sk-file".into()));

    let mut model = f.settings();
    f.edit(&mut model, "[[action]]\nid = \"fix_grammar\"\n");
    f.save(model);
    assert_eq!(f.file("api-key-openai-actions"), None);
}

/// Everything is as before if one part can't be written.
#[test]
fn a_failed_save_puts_the_keys_back() {
    if !crate::platform::secure_file_storage_supported_for_test() {
        return;
    }
    let service = "clipt9n-keys-back";
    store(service, "openai-actions", "sk-old");
    let mut f = app(service, &list(OPENAI, "keychain"));
    let before = (f.file(FILE), f.file("config.toml"));
    let mut model = f.settings();
    f.edit(&mut model, &list(GATEWAY, "keychain"));
    model.actions.type_key("openai", "sk-new");
    f.main_key_cannot_be_stored(&mut model);
    assert!(!f.refused(model).is_empty());
    assert_eq!(stored(service, "openai-actions").unwrap(), "sk-old");
    assert_eq!((f.file(FILE), f.file("config.toml")), before);
    assert_eq!(f.run(1), (OPENAI.into(), "sk-old".into()));
}

/// A new key for the same address goes back out too: the save it came with
/// failed.
#[test]
fn a_failed_save_puts_a_key_of_the_same_address_back() {
    if !crate::platform::secure_file_storage_supported_for_test() {
        return;
    }
    let service = "clipt9n-key-back";
    store(service, "openai-actions", "sk-old");
    let mut f = app(service, &list(OPENAI, "keychain"));
    let mut model = f.settings();
    model.actions.type_key("openai", "sk-new");
    f.main_key_cannot_be_stored(&mut model);
    assert!(!f.refused(model).is_empty());
    assert_eq!(stored(service, "openai-actions").unwrap(), "sk-old");
}

/// The same address keeps its key; a new key alone rewrites no file.
#[test]
fn a_new_key_for_the_same_address_leaves_the_file_alone() {
    let service = "clipt9n-key-alone";
    store(service, "openai-actions", "sk-old");
    let text = format!("# mine\n{}", list(OPENAI, "keychain"));
    let mut f = app(service, &text);
    assert_eq!(f.run(1).1, "sk-old");
    let mut model = f.settings();
    model.actions.type_key("openai", "sk-new");
    f.save(model);
    assert_eq!(f.file(FILE).unwrap(), text);
    assert_eq!(f.file("actions.toml.bak"), None);
    assert_eq!(f.run(1).1, "sk-new", "used at once");

    let mut model = f.settings();
    f.edit(
        &mut model,
        &list(OPENAI, "keychain").replace("base_url", "model = \"big\"\nbase_url"),
    );
    f.save(model);
    assert_eq!(f.run(1).1, "sk-new");
}

#[test]
fn an_edited_connection_needs_a_key() {
    let mut f = app("clipt9n-no-key", &list(OPENAI, "keychain"));
    let mut model = f.settings();
    f.edit(
        &mut model,
        &list(OPENAI, "keychain").replace("base_url", "model = \"big\"\nbase_url"),
    );
    assert!(f
        .refused(model)
        .ends_with("OpenAI: there is no key for api.openai.com yet. Enter one."));
    // Something else on the page doesn't.
    let mut model = f.settings();
    f.edit(
        &mut model,
        &list(OPENAI, "keychain").replace("\"rewrite\"", "\"rewrite\"\nname = \"Clearer\""),
    );
    f.save(model);
    assert!(f.file(FILE).unwrap().contains("Clearer"));
}

/// A key can be entered where the request failed, and the text that was
/// held goes out after that.
#[test]
fn open_settings_leads_to_the_connection_that_failed() {
    let service = "clipt9n-repair";
    let mut f = app(service, &list(OPENAI, "keychain"));
    f.pick(1);
    settle(&mut f.app);
    f.app
        .apply_problem_outcome(&ctx(), ProblemOutcome::OpenSettings);
    let AppState::Settings { mut model } = std::mem::replace(&mut f.app.app_state, AppState::Idle)
    else {
        panic!("{}", f.app.app_state.label());
    };
    assert_eq!(model.tab, SettingsTab::Actions);
    assert_eq!(model.repair_banner, "", "not about the main connection");
    model.actions.type_key("openai", "sk-late");
    f.save(model);
    assert!(f.sent().is_empty(), "nothing is sent by itself");
    let held = f.app.held.last().expect("the text is kept").id;
    let item = f.app.take_held(held).unwrap();
    f.app.last_translation_at = None;
    f.app.retry(&ctx(), item);
    settle(&mut f.app);
    let sent = f.sent();
    assert_eq!((&*sent[0].to, &*sent[0].key), (OPENAI, "sk-late"));
}

/// Fixed to a provider, an action never follows the main connection to
/// another one, and runs again when that comes back.
#[test]
fn an_action_waits_for_its_provider_to_come_back() {
    let mut f = app(
        "clipt9n-away",
        "[[action]]\nid = \"fix_grammar\"\nprovider = \"anthropic\"\nmodel = \"big\"\n",
    );
    let anthropic = "https://api.anthropic.com/v1".to_string();
    assert_eq!(f.run(1), (anthropic.clone(), "sk-main".into()));
    let switch = |f: &mut Fixture, kind: &str| {
        let mut model = f.settings();
        crate::ui::settings::switch_provider(&mut model, kind);
        model.cfg.provider.api_key.env_var = "CLIPT9N_ACTION_MAIN_KEY".into();
        model.provider_origin_change_confirmed = true;
        f.save(model);
    };
    let list = f.file(FILE);
    switch(&mut f, "openai");
    let row = &f.app.actions.rows_for_picker(&f.app.cfg)[0];
    assert_eq!(
        row.blocked.as_deref(),
        Some("Fix grammar can't run: Anthropic isn't set up. Open Settings, Actions.")
    );
    let sent = f.sent().len();
    f.pick(1);
    assert_eq!(f.sent().len(), sent, "nothing goes to the new provider");
    f.app.app_state = AppState::Idle;
    switch(&mut f, "anthropic");
    assert_eq!(f.run(1), (anthropic, "sk-main".into()));
    assert_eq!(f.file(FILE), list);
}

/// The file is gone: its keys belong to the last list that worked.
#[test]
fn giving_up_a_deleted_list_deletes_its_keys() {
    let service = "clipt9n-given-up";
    store(service, "openai-actions", "sk-old");
    let mut f = app(service, &list(OPENAI, "keychain"));
    std::fs::remove_file(f.dir.path().join(FILE)).unwrap();
    f.app.refresh_actions();
    let mut model = f.settings();
    f.app.bring_back_actions(&mut model);
    assert_eq!(model.err_msg, "");
    assert_eq!(stored(service, "openai-actions").unwrap(), "sk-old");
    assert_eq!(f.run(1), (OPENAI.into(), "sk-old".into()));

    std::fs::remove_file(f.dir.path().join(FILE)).unwrap();
    f.app.refresh_actions();
    let mut model = f.settings();
    f.app.write_actions_at_once(&mut model, Actions::standard());
    assert_eq!(model.err_msg, "");
    assert_eq!(stored(service, "openai-actions"), None);
    assert!(f.file(LAST_GOOD_FILE).is_some());
}

/// How the main connection becomes another one.
#[derive(Debug, Clone, Copy, PartialEq)]
enum By {
    Settings,
    Setup,
    /// 0.2.0 saved it, and this version starts on what it left.
    OldVersion,
}

impl Fixture {
    /// The main connection is `kind` at `address` from now on, with a new
    /// key in the place 0.2.0 has always used for that provider.
    fn switch_main(&mut self, by: By, storage: &str, kind: &str, address: &str, key: &str) {
        let service = self.app.cfg.provider.api_key.service.clone();
        let var = format!("CLIPT9N_SWITCH_{}", service.replace('-', "_"));
        if storage == "env" {
            std::env::set_var(&var, key);
        }
        match by {
            By::Settings => {
                let mut model = self.settings();
                crate::ui::settings::switch_provider(&mut model, kind);
                model.cfg.provider.base_url = address.into();
                model.key_storage = KeyStorage::from_source(storage);
                if storage == "env" {
                    model.cfg.provider.api_key.env_var = var;
                } else {
                    model.api_key = zeroize::Zeroizing::new(key.into());
                    model.key_draft_for = Some(model.draft_connection());
                }
                model.provider_origin_change_confirmed = true;
                self.save(model);
            }
            By::Setup => {
                let mut model = self.app.rerun_setup_model(true);
                model.provider = kind.into();
                model.base_url = address.into();
                model.model_name = "m".into();
                model.test_translation = false;
                if storage == "env" {
                    // Setup keeps the variable of the same provider only.
                    let seed = model.file_seed.as_mut().unwrap();
                    seed.cfg.provider.kind = kind.into();
                    seed.cfg.provider.api_key.env_var = var;
                    model.storage = crate::ui::setup::Storage::Env;
                } else {
                    model.storage = crate::ui::setup::Storage::Keychain;
                    model.key = zeroize::Zeroizing::new(key.into());
                }
                let mut candidate = self.app.cfg.clone();
                candidate.provider.kind = kind.into();
                candidate.provider.base_url = address.into();
                model.origin_consent = Some(crate::ui::prompt::destination(&candidate).origin);
                self.app.persist_setup_completion(&model, None).unwrap();
            }
            By::OldVersion => {
                let mut cfg = crate::config::Config::load(&self.app.cfg_path).unwrap();
                cfg.provider.kind = kind.into();
                cfg.provider.base_url = address.into();
                let place = &mut cfg.provider.api_key;
                place.source = storage.into();
                place.account = kind.into();
                place.env_var = var;
                let file = self.dir.path().join(format!("api-key-{kind}"));
                place.path = file.to_string_lossy().into_owned();
                match storage {
                    "keychain" => store(&service, kind, key),
                    "file" => crate::secrets::FileSecrets::new(file)
                        .set_api_key(zeroize::Zeroizing::new(key.into()))
                        .unwrap(),
                    _ => {}
                }
                std::fs::write(&self.app.cfg_path, toml::to_string(&cfg).unwrap()).unwrap();
                self.app.cfg = crate::config::Config::load(&self.app.cfg_path).unwrap();
                self.app.providers.clear();
                self.app.reload_actions();
            }
        }
    }
}

/// OpenAI for one action, then OpenAI at a company gateway as the main
/// provider: the gateway's key and the text sent with it stay there.
#[test]
fn the_key_of_a_new_main_connection_never_goes_to_the_address_of_an_action() {
    let files = crate::platform::secure_file_storage_supported_for_test();
    for by in [By::Settings, By::Setup, By::OldVersion] {
        for storage in ["keychain", "file", "env"] {
            // Setup stores keys in the keychain or reads a variable.
            if storage == "file" && (by == By::Setup || !files) {
                continue;
            }
            let case = format!("{by:?}, {storage}");
            let service = format!("clipt9n-switch-{by:?}-{storage}").to_lowercase();
            // The worst case for a variable: it is the same one.
            let var = format!("CLIPT9N_SWITCH_{}", service.replace('-', "_"));
            std::env::set_var(&var, "sk-own");
            let list = list(OPENAI, storage).replace("CLIPT9N_ACTION_KEY", &var);
            let mut f = app(&service, &list);
            if storage != "env" {
                let mut model = f.settings();
                model.actions.type_key("openai", "sk-own");
                f.save(model);
            }
            let own = (OPENAI.to_string(), "sk-own".to_string());
            assert_eq!(f.run(1), own, "{case}");

            f.switch_main(by, storage, "openai", GATEWAY, "sk-gateway");
            assert_eq!(f.app.cfg.provider.base_url, GATEWAY, "{case}");
            if storage == "env" {
                let sent = f.sent().len();
                f.pick(1);
                assert_eq!(f.sent().len(), sent, "{case}: {}", f.app.app_state.label());
                let row = &f.app.actions.rows_for_picker(&f.app.cfg)[0];
                let why = row.blocked.as_deref().unwrap_or_default();
                assert!(why.contains("Name another variable"), "{case}: {why}");
                continue;
            }
            assert_eq!(f.run(1), own, "{case}");

            let anthropic = "https://api.anthropic.com/v1";
            f.switch_main(by, storage, "anthropic", anthropic, "sk-main-2");
            f.switch_main(by, storage, "openai", GATEWAY, "sk-gateway-2");
            assert_eq!(f.run(1), own, "{case}, second switch");
            let leaked = f.sent().into_iter().any(|sent| sent.key != "sk-own");
            assert!(!leaked, "{case}");
        }
    }
}

/// Another running copy moved the connection and saved the new address's
/// key while Settings was open here; then this version replaces that one.
#[test]
fn overwriting_another_copys_connection_never_uses_its_key() {
    for source in ["keychain", "file"] {
        if source == "file" && !crate::platform::secure_file_storage_supported_for_test() {
            continue;
        }
        let service = format!("clipt9n-overwrite-{source}");
        let mut f = app(&service, &list(OPENAI, source));
        let mut model = f.settings();
        model.actions.type_key("openai", "sk-openai");
        f.save(model);
        let mut mine = f.settings();
        let renamed = list(OPENAI, source).replace("\"rewrite\"", "\"rewrite\"\nname = \"Mine\"");
        f.edit(&mut mine, &renamed);

        let mut other = app(&service, &list(OPENAI, source));
        other.app.cfg_path = f.app.cfg_path.clone();
        other.app.reload_actions();
        let mut theirs = other.settings();
        other.edit(&mut theirs, &list(GATEWAY, source));
        theirs.actions.type_key("openai", "sk-gateway");
        other.save(theirs);
        drop(other);

        f.app.save_settings(&ctx(), mine, None);
        let AppState::Settings { model } = std::mem::replace(&mut f.app.app_state, AppState::Idle)
        else {
            panic!("{}", f.app.app_state.label());
        };
        assert!(model.actions.conflict.is_some());
        f.app
            .settle_actions_conflict(&ctx(), model, ConflictAction::Overwrite);
        // Its key is gone with its address, so this one's is asked for.
        let AppState::Settings { mut model } =
            std::mem::replace(&mut f.app.app_state, AppState::Idle)
        else {
            let sent = f.run(1);
            panic!("saved, and then sent {sent:?}");
        };
        assert!(
            model
                .err_msg
                .ends_with("OpenAI: Enter the key for api.openai.com."),
            "{}",
            model.err_msg
        );
        model.actions.type_key("openai", "sk-openai");
        f.save(model);
        assert!(f.file(FILE).unwrap().contains("Mine"));
        assert_eq!(f.run(1), (OPENAI.into(), "sk-openai".into()), "{source}");
    }
}

/// A key left in the keychain by an earlier address, while the file names
/// a variable: choosing the keychain again doesn't bring it back.
#[test]
fn a_leftover_key_is_not_taken_for_another_address() {
    let service = "clipt9n-leftover";
    store(service, "openai-actions", "sk-of-openai");
    let mut f = app(service, &list(GATEWAY, "env"));
    let mut model = f.settings();
    f.edit(&mut model, &list(GATEWAY, "keychain"));
    let why = f.refused(model.clone());
    assert!(
        why.ends_with("OpenAI: Enter the key for https://llm.example.com."),
        "{why}"
    );
    model.actions.type_key("openai", "sk-gateway");
    f.save(model);
    assert_eq!(f.run(1), (GATEWAY.into(), "sk-gateway".into()));

    // The other way round, the key goes when it is no longer used.
    let mut model = f.settings();
    f.edit(&mut model, &list(GATEWAY, "env"));
    f.save(model);
    assert_eq!(stored(service, "openai-actions"), None);
}

/// A move to another address, with its key typed.
fn moving(f: &Fixture) -> Box<SettingsModel> {
    let mut model = f.settings();
    f.edit(&mut model, &list(GATEWAY, "keychain"));
    model.actions.type_key("openai", "sk-gateway");
    model
}

/// Killed in the middle of a save, the app never leaves an address with
/// the key of another one.
#[test]
fn a_save_that_is_cut_short_leaves_no_key_at_the_wrong_address() {
    let service = "clipt9n-cut-short";
    store(service, "openai-actions", "sk-openai");
    let mut f = app(service, &list(OPENAI, "keychain"));
    let model = moving(&f);
    FAULT.set(Some(Fault::Die));
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f.save(model)));
    FAULT.set(None);
    assert!(killed.is_err());
    assert_eq!(stored(service, "openai-actions").unwrap(), "sk-gateway");
    f.app.app_state = AppState::Idle;
    f.app.reload_actions();
    assert_eq!(f.run(1), (GATEWAY.into(), "sk-gateway".into()));
}

#[test]
fn a_key_that_cannot_be_stored_saves_nothing() {
    let service = "clipt9n-refused";
    store(service, "openai-actions", "sk-openai");
    let mut f = app(service, &list(OPENAI, "keychain"));
    let before = f.file(FILE);
    let model = moving(&f);
    FAULT.set(Some(Fault::Refuse));
    let why = f.refused(model);
    FAULT.set(None);
    assert!(
        why.contains("nothing was saved: storing the key for OpenAI failed"),
        "{why}"
    );
    assert_eq!(f.file(FILE), before);
    assert_eq!(f.run(1), (OPENAI.into(), "sk-openai".into()));
}

impl Fixture {
    /// Another running copy of the app saves another address and its key.
    fn other_copy_saves(&self, service: &str, toml: &str, key: &str) {
        self.write(toml);
        store(service, "openai-actions", key);
    }
}

/// While a problem is on screen, or held, the connection moves: Retry says
/// where it goes now, and never takes the new key to the old address.
#[test]
fn a_retry_follows_the_connection_to_its_new_address() {
    let service = "clipt9n-moved-retry";
    let mut f = app(service, &list(OPENAI, "keychain"));
    f.pick(1);
    settle(&mut f.app);
    f.other_copy_saves(service, &list(GATEWAY, "keychain"), "sk-gateway");
    f.app.last_translation_at = None;
    f.app.apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
    assert!(
        matches!(f.app.app_state, AppState::ConfirmingSize { .. }),
        "asked first: {}",
        f.app.app_state.label()
    );
    assert_eq!(f.sent(), []);
    f.app
        .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
    settle(&mut f.app);
    let sent = f.sent();
    assert_eq!((&*sent[0].to, &*sent[0].key), (GATEWAY, "sk-gateway"));
}

/// The same while the picker is open: the list is shown again.
#[test]
fn a_connection_that_moved_under_the_picker_is_shown_before_anything_is_sent() {
    let service = "clipt9n-moved-picker";
    store(service, "openai-actions", "sk-openai");
    let mut f = app(service, &list(OPENAI, "keychain"));
    f.app
        .on_hotkey(&ctx(), super::channels::HotkeyAction::Prompt);
    let renamed = list(GATEWAY, "keychain").replace("\"rewrite\"", "\"rewrite\"\nname = \"New\"");
    f.other_copy_saves(service, &renamed, "sk-gateway");
    f.app.dispatch(&ctx(), 1);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert_eq!(f.sent(), []);
    assert_eq!(f.rows()[1], "New");
    assert_eq!(
        f.app.prompt_model.notice.as_deref(),
        Some("The connection of this action was just changed. Choose again.")
    );
    f.app.dispatch(&ctx(), 1);
    settle(&mut f.app);
    let sent = f.sent();
    assert_eq!((&*sent[0].to, &*sent[0].key), (GATEWAY, "sk-gateway"));
}

/// Even when the request is already on its way to read its key.
#[test]
fn a_key_is_not_used_for_an_address_the_file_no_longer_has() {
    let service = "clipt9n-moved-late";
    store(service, "openai-actions", "sk-openai");
    let mut f = app(service, &list(OPENAI, "keychain"));
    f.desktop
        .lock()
        .unwrap()
        .external_copy(&"long ".repeat(1_000));
    f.pick(1);
    assert!(matches!(f.app.app_state, AppState::ConfirmingSize { .. }));
    f.other_copy_saves(service, &list(GATEWAY, "keychain"), "sk-gateway");
    f.app
        .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
    settle(&mut f.app);
    assert_eq!(f.sent(), []);
    let AppState::ShowingProblem { item, .. } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    assert!(item.can_retry());
}

/// An action with another model on the main connection reads the main key
/// again, and config.toml may have moved too.
#[test]
fn another_model_on_a_main_connection_that_moved_sends_nothing() {
    let service = "clipt9n-moved-main";
    let toml = "[[action]]\nid = \"fix_grammar\"\nprovider = \"anthropic\"\nmodel = \"big\"\n";
    let mut f = app(service, toml);
    f.app.cfg.provider.api_key.source = "keychain".into();
    let account = f.app.cfg.provider.api_key.account.clone();
    store(service, &account, "sk-main");
    let write = |f: &Fixture, cfg: &crate::config::Config| {
        std::fs::write(&f.app.cfg_path, toml::to_string(cfg).unwrap()).unwrap();
    };
    write(&f, &f.app.cfg);
    assert_eq!(f.run(1).1, "sk-main");
    f.app.providers.clear();

    let mut moved = f.app.cfg.clone();
    moved.provider.base_url = GATEWAY.into();
    write(&f, &moved);
    store(service, &account, "sk-gateway");
    let sent = f.sent().len();
    f.pick(1);
    settle(&mut f.app);
    assert_eq!(f.sent().len(), sent);
}
