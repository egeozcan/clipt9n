//! Running the user's own actions: which connection a request uses, what
//! happens without a key, and what a retry does. Drives `ClipApp` with
//! in-memory doubles; no network and no real keychain.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::channels::HotkeyAction;
use super::flow_tests::{frame, key_event};
use super::golden_tests::settle;
use super::held::ProblemCause;
use super::providers::ProviderCache;
use super::test_support::{test_app_with_desktop, FakeDesktop};
use super::{AppState, ClipApp};
use crate::actions::Actions;
use crate::error::TranslateError;
use crate::ui::held::ProblemOutcome;

const TEXT: &str = "Hallo Welt";

/// One request as the provider saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Sent {
    /// `main`, or the base URL of an action's own connection.
    to: String,
    model: String,
    key: String,
    system: String,
    text: String,
}

type Log = Arc<Mutex<Vec<Sent>>>;

struct Fake {
    to: String,
    model: String,
    key: String,
    log: Log,
}

#[async_trait]
impl crate::llm::LlmProvider for Fake {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
        self.log.lock().unwrap().push(Sent {
            to: self.to.clone(),
            model: self.model.clone(),
            key: self.key.clone(),
            system: system.into(),
            text: user.into(),
        });
        Ok(format!("done by {}", self.to))
    }
}

struct Fixture {
    app: ClipApp,
    desktop: Arc<Mutex<FakeDesktop>>,
    log: Log,
    _dir: tempfile::TempDir,
}

fn ctx() -> egui::Context {
    egui::Context::default()
}

/// An app with this actions.toml, the clipboard holding [`TEXT`], and
/// fakes for the main connection and for every other one.
fn app_with(actions: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, desktop) = test_app_with_desktop(dir.path().join("glossary.toml"));
    app.actions = Actions::parse(actions, dir.path(), &app.cfg).unwrap();
    let log = Log::default();
    app.provider = Some(Arc::new(Fake {
        to: "main".into(),
        model: "main".into(),
        key: "main".into(),
        log: Arc::clone(&log),
    }));
    let for_cache = Arc::clone(&log);
    app.providers = Arc::new(ProviderCache::new(move |cfg, key| {
        Ok(Arc::new(Fake {
            to: cfg.provider.base_url.clone(),
            model: cfg.provider.model.clone(),
            key: key.to_string(),
            log: Arc::clone(&for_cache),
        }))
    }));
    desktop.lock().unwrap().external_copy(TEXT);
    Fixture {
        app,
        desktop,
        log,
        _dir: dir,
    }
}

impl Fixture {
    /// Open the picker and run the action at `position`.
    fn pick(&mut self, position: u8) {
        self.app.last_translation_at = None;
        self.app.on_hotkey(&ctx(), HotkeyAction::Prompt);
        self.app.dispatch(&ctx(), position);
    }

    fn sent(&self) -> Vec<Sent> {
        self.log.lock().unwrap().clone()
    }
}

const OWN: &str = r#"
[[action]]
id = "fix_grammar"
provider = "openai"
model = "small"

[[action]]
id = "slot_1"

[[connection]]
type = "openai"
[connection.api_key]
source = "env"
env_var = "CLIPT9N_OWN_KEY"
"#;

#[test]
fn an_action_with_its_own_connection_never_reaches_the_main_one() {
    std::env::set_var("CLIPT9N_OWN_KEY", "sk-own");
    let mut f = app_with(OWN);
    f.pick(1);
    let AppState::Translating { job, .. } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    assert_eq!(job.origin, "https://api.openai.com");
    assert_eq!(super::prompt::provider_model(&job.cfg), "OpenAI · small");
    settle(&mut f.app);
    f.pick(2);
    settle(&mut f.app);
    let sent = f.sent();
    assert_eq!(sent.len(), 2);
    assert_eq!(
        (&*sent[0].to, &*sent[0].model, &*sent[0].key, &*sent[0].text),
        ("https://api.openai.com/v1", "small", "sk-own", TEXT)
    );
    assert_eq!(sent[1].to, "main");
    assert_eq!(
        f.desktop.lock().unwrap().writes,
        ["done by https://api.openai.com/v1", "done by main"]
    );
}

#[test]
fn a_missing_key_holds_the_text_until_there_is_one() {
    std::env::remove_var("CLIPT9N_LATE_KEY");
    let mut f = app_with(&OWN.replace("CLIPT9N_OWN_KEY", "CLIPT9N_LATE_KEY"));
    f.pick(1);
    settle(&mut f.app);
    let AppState::ShowingProblem { item, .. } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    let model = f.app.problem_model(item, None);
    assert_eq!(model.cause, "No API key for api.openai.com yet");
    assert_eq!(
        model.primary,
        Some(crate::ui::held::ProblemPrimary::OpenSettings)
    );
    assert!(model.can_retry);
    assert!(f.sent().is_empty(), "nothing was sent anywhere");
    assert!(!f.app.has_key_problem(), "the main key is fine");

    f.app.apply_problem_outcome(&ctx(), ProblemOutcome::Later);
    assert_eq!(f.app.held_button_label().as_deref(), Some("No API key"));
    std::env::set_var("CLIPT9N_LATE_KEY", "sk-late");
    f.app.last_translation_at = None;
    let item = f.app.held.remove(0);
    f.app.retry(&ctx(), item);
    settle(&mut f.app);
    assert_eq!(f.sent().len(), 1);
    assert_eq!(f.sent()[0].key, "sk-late");
    assert!(f.app.held.is_empty());
}

#[test]
fn a_rejected_key_is_read_again() {
    std::env::set_var("CLIPT9N_CHANGED_KEY", "sk-1");
    let mut f = app_with(&OWN.replace("CLIPT9N_OWN_KEY", "CLIPT9N_CHANGED_KEY"));
    f.pick(1);
    settle(&mut f.app);
    std::env::set_var("CLIPT9N_CHANGED_KEY", "sk-2");
    f.pick(1);
    settle(&mut f.app);
    f.pick(1);
    let AppState::Translating { gen, job, .. } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    let rejected = super::translation::TranslationOutcome {
        result: Err(TranslateError::Provider {
            status: 401,
            message: String::new(),
        }),
        gen: *gen,
        job: job.clone(),
        target: None,
    };
    f.app.abort_job();
    f.app.handle_translation_done(rejected, &ctx());
    f.pick(1);
    settle(&mut f.app);
    let keys: Vec<String> = f.sent().into_iter().map(|s| s.key).collect();
    assert_eq!(keys.first().unwrap(), "sk-1");
    assert_eq!(keys.last().unwrap(), "sk-2");
    assert_eq!(keys[1], "sk-1", "read once while it works");
}

/// The Replace shortcut runs the standard action over the main
/// connection, whatever the list says about that action.
#[test]
fn the_replace_shortcut_ignores_an_actions_own_connection() {
    std::env::set_var("CLIPT9N_OWN_KEY", "sk-own");
    let mut f = app_with(OWN);
    f.app.state.last_slot = Some(6);
    f.desktop.lock().unwrap().selection = Some("Helo".into());
    f.app.on_hotkey(&ctx(), HotkeyAction::Replace);
    settle(&mut f.app);
    let sent = f.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!((&*sent[0].to, &*sent[0].text), ("main", "Helo"));
    assert!(sent[0].system.contains("grammar"));
    assert_eq!(f.desktop.lock().unwrap().pastes, 1);
}

#[test]
fn an_action_that_cannot_run_says_why_and_sends_nothing() {
    let mut f = app_with("[[action]]\nid = \"rewrite\"\nprovider = \"gemini\"\n");
    f.pick(1);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert_eq!(
        f.app.prompt_model.notice.as_deref(),
        Some("Rewrite can't run: Gemini isn't set up. Open Settings, Actions.")
    );
    assert!(f.app.last_translation_at.is_none());
}

/// The connection can disappear while a request waits: the text stays,
/// and is not sent over another one.
#[test]
fn a_retry_without_a_connection_keeps_the_text() {
    std::env::remove_var("CLIPT9N_GONE_KEY");
    let mut f = app_with(&OWN.replace("CLIPT9N_OWN_KEY", "CLIPT9N_GONE_KEY"));
    f.pick(1);
    settle(&mut f.app);
    f.app.apply_problem_outcome(&ctx(), ProblemOutcome::Later);
    f.app.actions = Actions::standard();
    f.app.actions.rows.remove(5);
    assert_eq!(
        f.app.held_list_model(false).items[0].destination,
        "can't be sent right now"
    );
    f.app.last_translation_at = None;
    let item = f.app.held.remove(0);
    f.app.retry(&ctx(), item);
    let AppState::ShowingProblem { item, status } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    assert_eq!(item.job.source_text, TEXT);
    assert!(status.as_deref().unwrap().starts_with(
        "Fix grammar was deleted, and its connection to api.openai.com isn't set up any more."
    ));
    assert!(f.sent().is_empty());
}

/// An action that asks sends the typed instruction over its connection,
/// also after the size question gave the draft back.
#[test]
fn an_action_that_asks_keeps_its_connection_and_name() {
    std::env::set_var("CLIPT9N_OWN_KEY", "sk-own");
    let mut f = app_with(&OWN.replace(
        "id = \"slot_1\"",
        "id = \"ask-me\"\nname = \"Ask me\"\ndoes = \"ask\"\nprovider = \"openai\"",
    ));
    f.app.cfg.ui.confirm_size_threshold = 3;
    f.pick(2);
    // One context: a command counts once per pass.
    let egui = ctx();
    let submit = |app: &mut ClipApp| {
        let AppState::EnteringCustom { model } = &mut app.app_state else {
            panic!("{}", app.app_state.label());
        };
        assert_eq!(model.destination, "https://api.openai.com");
        model.instruction = "Shout.".into();
        for pressed in [true, false] {
            let key = key_event(egui::Key::Enter, pressed, egui::Modifiers::COMMAND);
            frame(app, &egui, vec![key]);
        }
    };
    submit(&mut f.app);
    use crate::ui::size_confirm::SizeConfirmOutcome;
    f.app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
    f.app.last_translation_at = None;
    submit(&mut f.app);
    let AppState::ConfirmingSize { job, .. } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    assert_eq!(job.action_label, "Ask me");
    assert_eq!(job.origin, "https://api.openai.com");
    f.app
        .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
    settle(&mut f.app);
    assert_eq!(f.sent()[0].to, "https://api.openai.com/v1");
    assert!(f.sent()[0].system.contains("Shout."));
}

#[test]
fn a_missing_key_reads_as_missing_not_as_rejected() {
    let missing = TranslateError::MissingApiKey {
        env_var: "X".into(),
    };
    let cause = ProblemCause::from_error(&missing);
    assert_eq!(cause, ProblemCause::KeyMissing);
    assert!(cause.needs_settings());
    assert_eq!(cause.notification_category(), "no API key is set");
}
