//! Running the user's own actions: which connection a request uses, what
//! happens without a key, and what a retry does. Drives `ClipApp` with
//! in-memory doubles; no network and no real keychain.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use crossbeam_channel::Sender;
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};

use super::channels::HotkeyAction;
use super::flow_tests::{frame, frame_focus, key_event};
use super::golden_tests::settle;
use super::held::ProblemCause;
use super::providers::ProviderCache;
use super::test_support::{test_app_with_desktop, FakeDesktop};
use super::{AppState, ClipApp};
use crate::actions::Actions;
use crate::error::TranslateError;
use crate::hotkeys::HotkeyEvent;
use crate::ui::held::ProblemOutcome;

pub(super) const TEXT: &str = "Hallo Welt";

/// One request as the provider saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Sent {
    /// `main`, or the base URL of an action's own connection.
    pub(super) to: String,
    pub(super) model: String,
    pub(super) key: String,
    pub(super) system: String,
    pub(super) text: String,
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

pub(super) struct Fixture {
    pub(super) app: ClipApp,
    pub(super) desktop: Arc<Mutex<FakeDesktop>>,
    log: Log,
    pub(super) dir: tempfile::TempDir,
}

pub(super) fn ctx() -> egui::Context {
    egui::Context::default()
}

/// An app with this actions.toml, the clipboard holding [`TEXT`], and
/// fakes for the main connection and for every other one.
pub(super) fn app_with(actions: &str) -> Fixture {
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
        dir,
    }
}

/// The same with the list in the file, read the way the app does it.
pub(super) fn app_on_file(actions: &str) -> Fixture {
    let mut f = app_with("[[action]]\nid = \"slot_1\"");
    f.write(actions);
    f.app.reload_actions();
    f
}

/// `n` actions called `Own 1`… with the instruction `Do 1.`…
fn own(n: usize) -> String {
    (1..=n)
        .map(|i| {
            format!(
                "[[action]]\nid = \"own-{i}\"\nname = \"Own {i}\"\ndoes = \"instruction\"\n\
                 instruction = \"Do {i}.\"\n"
            )
        })
        .collect()
}

impl Fixture {
    /// Open the picker and run the action at `position`.
    pub(super) fn pick(&mut self, position: u8) {
        self.app.last_translation_at = None;
        self.app.on_hotkey(&ctx(), HotkeyAction::Prompt);
        self.app.dispatch(&ctx(), position);
    }

    /// Have the main connection reply `done by ` and this.
    pub(super) fn connect_to(&mut self, to: &str) {
        self.app.provider = Some(Arc::new(Fake {
            to: to.into(),
            model: "main".into(),
            key: "main".into(),
            log: Arc::clone(&self.log),
        }));
    }

    pub(super) fn sent(&self) -> Vec<Sent> {
        self.log.lock().unwrap().clone()
    }

    pub(super) fn write(&self, actions: &str) {
        std::fs::write(self.dir.path().join("actions.toml"), actions).unwrap();
    }

    /// The system reports the shortcut 7, at the time of the last frame.
    fn reports(&mut self, system: &Sender<HotkeyEvent>, state: HotKeyState) {
        let event = GlobalHotKeyEvent { id: 7, state };
        let at = self.app.key_arming.now();
        system.send(HotkeyEvent { event, at }).unwrap();
    }

    /// Press and release `key` in the window.
    pub(super) fn press(&mut self, ctx: &egui::Context, key: egui::Key) {
        for pressed in [true, false] {
            let event = key_event(key, pressed, egui::Modifiers::NONE);
            frame(&mut self.app, ctx, vec![event]);
        }
    }

    pub(super) fn rows(&self) -> Vec<&str> {
        let rows = &self.app.prompt_model.actions;
        rows.iter().map(|row| row.name.as_str()).collect()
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
    // The first result is an address; losing it would count as damage.
    f.desktop.lock().unwrap().external_copy(TEXT);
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

#[test]
fn digits_run_the_first_nine_rows_whatever_they_are() {
    let mut f = app_on_file(&own(9));
    let ctx = ctx();
    for digit in 1..=9 {
        f.app.last_translation_at = None;
        f.desktop.lock().unwrap().external_copy(TEXT);
        f.app.on_hotkey(&ctx, HotkeyAction::Prompt);
        frame(&mut f.app, &ctx, vec![]);
        f.press(&ctx, egui::Key::from_name(&digit.to_string()).unwrap());
        settle(&mut f.app);
        assert!(matches!(f.app.app_state, AppState::Idle), "digit {digit}");
        let sent = f.sent();
        assert_eq!(sent.len(), digit, "one request per digit");
        let request = format!("{}{}", sent[digit - 1].system, sent[digit - 1].text);
        assert!(request.contains(&format!("Do {digit}.")), "{request}");
    }
}

#[test]
fn a_digit_without_a_row_does_nothing() {
    let mut f = app_on_file(&own(2));
    let ctx = ctx();
    f.app.on_hotkey(&ctx, HotkeyAction::Prompt);
    frame(&mut f.app, &ctx, vec![]);
    f.press(&ctx, egui::Key::Num3);
    assert!(matches!(f.app.app_state, AppState::Showing));
    f.press(&ctx, egui::Key::Num2);
    settle(&mut f.app);
    assert_eq!(f.sent().len(), 1);
}

#[test]
fn an_action_set_to_open_in_review_does() {
    let mut f = app_on_file(&own(1).replace("does =", "output = \"review\"\ndoes ="));
    f.pick(1);
    settle(&mut f.app);
    assert!(matches!(f.app.app_state, AppState::ShowingResult { .. }));
    assert!(f.desktop.lock().unwrap().writes.is_empty());
}

/// Replacing needs the action's own shortcut: the picker's text usually
/// comes from the clipboard, so there is no selection.
#[test]
fn an_action_set_to_replace_copies_from_the_picker() {
    let mut f = app_on_file(&own(1).replace("does =", "output = \"replace\"\ndoes ="));
    f.pick(1);
    settle(&mut f.app);
    assert!(matches!(f.app.app_state, AppState::Idle));
    let desktop = f.desktop.lock().unwrap();
    assert_eq!(desktop.writes, ["done by main"]);
    assert_eq!(desktop.pastes, 0);
}

/// The tray's Translate and the shortcuts read a changed file; an open
/// picker keeps its rows.
#[test]
fn a_hand_edit_applies_from_the_next_picker_on() {
    let mut f = app_on_file(&own(2));
    let ctx = ctx();
    f.app.on_hotkey(&ctx, HotkeyAction::Prompt);
    frame(&mut f.app, &ctx, vec![]);
    assert_eq!(f.rows(), ["Own 1", "Own 2"]);
    assert_eq!(f.app.prompt_model.list_notice, None);

    // Edited while the picker is open: digits keep their meaning.
    f.write("[[action]]\nid = \"rewrite\"\n");
    f.press(&ctx, egui::Key::Num2);
    settle(&mut f.app);
    assert!(f.sent()[0].text.contains("Do 2.") || f.sent()[0].system.contains("Do 2."));

    let tray_translate = |f: &mut Fixture, ctx: &egui::Context| {
        f.app.dismiss_to_idle(ctx);
        f.app.summon(ctx, |app| app.show_window(ctx));
        frame(&mut f.app, ctx, vec![]);
    };
    f.desktop.lock().unwrap().external_copy(TEXT);
    tray_translate(&mut f, &ctx);
    assert_eq!(f.rows(), ["Rewrite"]);

    // A typing mistake: the last list that worked, and it says so.
    f.write("[[action]\nid = \"slot_1\"");
    tray_translate(&mut f, &ctx);
    assert_eq!(f.rows(), ["Rewrite"]);
    assert_eq!(
        f.app.prompt_model.list_notice.as_deref(),
        Some("actions.toml has an error. Using the last version that worked.")
    );

    std::fs::remove_file(f.dir.path().join("actions.toml")).unwrap();
    f.app.dismiss_to_idle(&ctx);
    f.app.on_hotkey(&ctx, HotkeyAction::Prompt);
    assert_eq!(f.rows().len(), 8);
    assert_eq!(
        f.app.prompt_model.list_notice.as_deref(),
        Some("actions.toml is gone. Showing the standard actions.")
    );

    f.write(&own(1));
    tray_translate(&mut f, &ctx);
    assert_eq!(f.rows(), ["Own 1"]);
    assert_eq!(f.app.prompt_model.list_notice, None);
}

#[test]
fn a_row_that_cant_run_keeps_its_digit_and_says_why() {
    let mut f = app_on_file(&format!(
        "[[action]]\nid = \"own-0\"\nname = \"Kundenmail DE\"\ndoes = \"summarize\"\n{}",
        own(1)
    ));
    let ctx = ctx();
    f.app.on_hotkey(&ctx, HotkeyAction::Prompt);
    frame(&mut f.app, &ctx, vec![]);
    f.press(&ctx, egui::Key::Num1);
    assert!(matches!(f.app.app_state, AppState::Showing));
    let notice = f.app.prompt_model.notice.clone().unwrap();
    assert!(
        notice.starts_with("Kundenmail DE can't run: ")
            && notice.ends_with(". Open Settings, Actions."),
        "{notice}"
    );
    assert!(f.sent().is_empty());
    f.press(&ctx, egui::Key::Num2);
    settle(&mut f.app);
    assert_eq!(f.sent().len(), 1, "the next row still is number 2");
}

#[test]
fn the_picker_starts_on_the_action_used_last() {
    let mut f = app_on_file(&format!("[[action]]\nid = \"slot_2\"\n{}", own(2)));
    f.pick(1);
    settle(&mut f.app);
    f.pick(3);
    settle(&mut f.app);
    let state = crate::state::State::load(&f.app.state_path);
    assert_eq!(state.last_action.as_deref(), Some("own-2"));
    assert_eq!(state.last_slot, Some(2), "for the Replace shortcut");

    let focus = |f: &mut Fixture| {
        let ctx = ctx();
        f.app.state = crate::state::State::load(&f.app.state_path);
        f.app.dismiss_to_idle(&ctx);
        f.app.on_hotkey(&ctx, HotkeyAction::Prompt);
        frame_focus(&mut f.app, &ctx, vec![])
    };
    assert_eq!(focus(&mut f).as_deref(), Some("Own 2"));
    // Moved: the mark follows the action, not the number.
    f.write(&format!("{}[[action]]\nid = \"slot_2\"\n", own(2)));
    assert_eq!(focus(&mut f).as_deref(), Some("Own 2"));
    // Deleted: back to the standard action used last.
    f.write(&format!("{}[[action]]\nid = \"slot_2\"\n", own(1)));
    assert_eq!(focus(&mut f).as_deref(), Some("Deutsch"));
    f.write(&own(1));
    assert_eq!(focus(&mut f).as_deref(), Some("Own 1"));
}

// --- more actions than digits ---

/// A key with the text it writes, as egui-winit delivers it.
fn types(key: egui::Key, text: &str) -> Vec<egui::Event> {
    vec![
        key_event(key, true, egui::Modifiers::NONE),
        egui::Event::Text(text.into()),
        key_event(key, false, egui::Modifiers::NONE),
    ]
}

impl Fixture {
    pub(super) fn open_picker(&mut self, ctx: &egui::Context) {
        self.app.last_translation_at = None;
        self.desktop.lock().unwrap().external_copy(TEXT);
        self.app.on_hotkey(ctx, HotkeyAction::Prompt);
        frame(&mut self.app, ctx, vec![]);
    }

    /// The instruction of the request sent last.
    fn last_done(&self) -> String {
        let sent = self.sent();
        let last = sent.last().expect("nothing was sent");
        let all = format!("{}{}", last.system, last.text);
        let from = all.find("Do ").expect("an own instruction");
        all[from..].split_inclusive('.').next().unwrap().to_owned()
    }
}

/// Fourteen own actions, the last two with names to look for.
fn long_list() -> String {
    own(14)
        .replace("\"Own 13\"", "\"Kürzen\"")
        .replace("\"Own 14\"", "\"Kundenmail DE\"")
}

/// Fast typing: letters and Enter in one frame, with nothing in the field
/// before. The new first match runs, not the row that had the focus.
#[test]
fn a_last_letter_and_enter_in_one_batch_run_the_new_first_match() {
    let mut f = app_on_file(&long_list());
    let ctx = ctx();
    f.open_picker(&ctx);
    let mut batch = types(egui::Key::K, "k");
    batch.extend(types(egui::Key::U, "u"));
    batch.extend(types(egui::Key::N, "n"));
    batch.push(key_event(egui::Key::Enter, true, egui::Modifiers::NONE));
    frame(&mut f.app, &ctx, batch);
    settle(&mut f.app);
    assert_eq!(f.sent().len(), 1);
    assert_eq!(f.last_done(), "Do 14.");
    assert_eq!(f.app.state.last_action.as_deref(), Some("own-14"));
}

#[test]
fn digits_run_the_matches_and_letters_never_send() {
    let mut f = app_on_file(&long_list());
    let ctx = ctx();
    // Without a search the digits are the rows.
    f.open_picker(&ctx);
    frame(&mut f.app, &ctx, types(egui::Key::Num2, "2"));
    settle(&mut f.app);
    assert_eq!(f.last_done(), "Do 2.");

    f.open_picker(&ctx);
    frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
    frame(&mut f.app, &ctx, vec![]);
    assert_eq!(f.app.picker_search.shown, [12, 13]);
    assert!(matches!(f.app.app_state, AppState::Showing));
    frame(&mut f.app, &ctx, types(egui::Key::Num2, "2"));
    settle(&mut f.app);
    assert_eq!(f.last_done(), "Do 14.", "the second match");

    // A digit without a match, and Enter without any.
    f.open_picker(&ctx);
    assert_eq!(f.app.picker_search.query, "", "every picker starts empty");
    frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
    frame(&mut f.app, &ctx, types(egui::Key::Num3, "3"));
    frame(&mut f.app, &ctx, types(egui::Key::X, "x"));
    f.press(&ctx, egui::Key::Enter);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert_eq!(f.app.picker_search.query, "kx");
    assert_eq!(f.sent().len(), 2);
}

#[test]
fn shift_opens_review_from_the_search_too() {
    let mut f = app_on_file(&long_list());
    let ctx = ctx();
    for events in [
        vec![key_event(egui::Key::Enter, true, egui::Modifiers::SHIFT)],
        vec![
            egui::Event::Key {
                key: egui::Key::Exclamationmark,
                physical_key: Some(egui::Key::Num1),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            },
            egui::Event::Text("!".into()),
        ],
    ] {
        f.app.app_state = AppState::Idle;
        f.open_picker(&ctx);
        frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
        frame(&mut f.app, &ctx, events);
        frame(
            &mut f.app,
            &ctx,
            vec![
                key_event(egui::Key::Enter, false, egui::Modifiers::NONE),
                key_event(egui::Key::Num1, false, egui::Modifiers::NONE),
            ],
        );
        settle(&mut f.app);
        assert_eq!(f.last_done(), "Do 13.");
        assert!(matches!(f.app.app_state, AppState::ShowingResult { .. }));
    }
}

/// Esc clears the search first and goes back to the row the picker opened
/// on; held down, it doesn't close the window as well.
#[test]
fn esc_clears_the_search_then_closes() {
    let mut f = app_on_file(&long_list());
    f.app.state.last_action = Some("own-3".into());
    let ctx = ctx();
    f.open_picker(&ctx);
    let opened_on = frame_focus(&mut f.app, &ctx, vec![]);
    assert_eq!(opened_on.as_deref(), Some("Own 3"));
    let typed = frame_focus(&mut f.app, &ctx, types(egui::Key::K, "k"));
    assert_eq!(typed.as_deref(), Some("Find an action"));
    let esc = |pressed| key_event(egui::Key::Escape, pressed, egui::Modifiers::NONE);
    frame(&mut f.app, &ctx, vec![esc(true)]);
    frame(&mut f.app, &ctx, vec![esc(true)]);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert_eq!(f.app.picker_search.query, "");
    assert_eq!(frame_focus(&mut f.app, &ctx, vec![esc(false)]), opened_on);
    frame(&mut f.app, &ctx, vec![esc(true)]);
    assert!(matches!(f.app.app_state, AppState::Idle));
}

/// The footer says so: Enter sends the focused row.
#[test]
fn enter_runs_the_opening_row_after_the_search_was_erased() {
    let mut f = app_on_file(&long_list());
    let ctx = ctx();
    let backspace = |pressed| key_event(egui::Key::Backspace, pressed, egui::Modifiers::NONE);
    f.open_picker(&ctx);
    let opened_on = frame_focus(&mut f.app, &ctx, vec![]);
    frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
    frame(&mut f.app, &ctx, vec![backspace(true), backspace(false)]);
    assert_eq!(f.app.picker_search.query, "");
    assert_eq!(frame_focus(&mut f.app, &ctx, vec![]), opened_on);
    // Typing starts another search from there.
    frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
    assert_eq!(f.app.picker_search.query, "k");
    frame(&mut f.app, &ctx, vec![backspace(true), backspace(false)]);
    frame(&mut f.app, &ctx, vec![]);
    f.press(&ctx, egui::Key::Enter);
    settle(&mut f.app);
    assert_eq!(f.last_done(), "Do 1.");

    // All of it in one pass, on a slow computer; the picker opens on the
    // action used last.
    f.app.state.last_action = Some("own-3".into());
    f.open_picker(&ctx);
    frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
    let enter = key_event(egui::Key::Enter, true, egui::Modifiers::NONE);
    frame(
        &mut f.app,
        &ctx,
        vec![backspace(true), backspace(false), enter],
    );
    settle(&mut f.app);
    assert_eq!(f.last_done(), "Do 3.");
    assert_eq!(f.sent().len(), 2);
}

#[test]
fn the_arrows_move_from_the_field_into_the_list() {
    let mut f = app_on_file(&long_list());
    let ctx = ctx();
    f.open_picker(&ctx);
    frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
    let arrow = |pressed| key_event(egui::Key::ArrowDown, pressed, egui::Modifiers::NONE);
    let first = frame_focus(&mut f.app, &ctx, vec![arrow(true), arrow(false)]);
    assert_eq!(first.as_deref(), Some("Kürzen"));
    frame(&mut f.app, &ctx, vec![arrow(true), arrow(false)]);
    let second = frame_focus(&mut f.app, &ctx, vec![]);
    assert_eq!(second.as_deref(), Some("Kundenmail DE"));
    f.press(&ctx, egui::Key::Enter);
    settle(&mut f.app);
    assert_eq!(f.last_done(), "Do 14.", "Enter runs the focused row");
}

/// The picker's shortcut held a moment too long.
#[test]
fn the_shortcuts_letter_starts_no_search() {
    let mut f = app_on_file(&long_list());
    let ctx = ctx();
    f.open_picker(&ctx);
    let t = |pressed| key_event(egui::Key::T, pressed, egui::Modifiers::NONE);
    for _ in 0..3 {
        let held = vec![t(true), egui::Event::Text("t".into())];
        frame(&mut f.app, &ctx, held);
    }
    assert_eq!(f.app.picker_search.query, "");
    frame(&mut f.app, &ctx, vec![t(false)]);
    frame(&mut f.app, &ctx, types(egui::Key::T, "t"));
    assert_eq!(f.app.picker_search.query, "t");
}

/// The picker's shortcut pressed and let go, as the system reports it, and
/// typed on right away: what was typed is what is looked for.
#[test]
fn a_letter_typed_after_the_shortcut_was_let_go_is_kept() {
    let translate = own(14).replace("\"Own 13\"", "\"Translate slang\"");
    let list = translate.replace("\"Own 14\"", "\"Rewrite\"");
    // Frames of 16 ms: 0.15 s and 0.45 s.
    for (frames, reported) in [(9, true), (28, true), (9, false)] {
        let mut f = app_on_file(&list);
        let (system, events) = crossbeam_channel::unbounded();
        f.app.hotkey_rx = events;
        f.app.prompt_hotkey_id = Some(7);
        let ctx = ctx();
        f.reports(&system, HotKeyState::Pressed);
        f.app.drain_channels(&ctx);
        assert!(matches!(f.app.app_state, AppState::Showing));
        for i in 0..frames {
            if i == 3 && reported {
                f.reports(&system, HotKeyState::Released);
            }
            // The window is given the focus late.
            let focus = (i == 6).then_some(egui::Event::WindowFocused(true));
            frame(&mut f.app, &ctx, Vec::from_iter(focus));
        }
        frame(&mut f.app, &ctx, types(egui::Key::T, "t"));
        frame(&mut f.app, &ctx, types(egui::Key::R, "r"));
        if !reported {
            // Without a report the letter may still be the shortcut's.
            assert_eq!(f.app.picker_search.query, "r");
            continue;
        }
        assert_eq!(f.app.picker_search.query, "tr", "after {frames} frames");
        f.press(&ctx, egui::Key::Enter);
        settle(&mut f.app);
        assert_eq!(f.last_done(), "Do 13.");
    }
}

/// The first letter was typed before the window had the keyboard, and the
/// second one finds another action first: its name is seen before anything
/// is sent.
#[test]
fn enter_only_selects_when_letters_can_be_missing() {
    // "Rewrite" was meant.
    let list = own(14).replace("\"Own 13\"", "\"Rewrite\"");
    let list = list.replace("\"Own 9\"", "\"English\"");
    // Frames of 16 ms: from the release to the focus, and from there to the
    // first letter that arrives.
    for (to_focus, to_letter, doubtful) in [
        (13, 1, true),
        (17, 8, true),
        (13, 20, false),
        (3, 1, false),
        (5, 6, false),
    ] {
        let mut f = app_on_file(&list);
        let (system, events) = crossbeam_channel::unbounded();
        f.app.hotkey_rx = events;
        f.app.prompt_hotkey_id = Some(7);
        let ctx = ctx();
        f.reports(&system, HotKeyState::Pressed);
        f.app.drain_channels(&ctx);
        f.reports(&system, HotKeyState::Released);
        for i in 0..to_focus + to_letter {
            let focus = (i == to_focus).then_some(egui::Event::WindowFocused(true));
            frame(&mut f.app, &ctx, Vec::from_iter(focus));
        }
        frame(&mut f.app, &ctx, types(egui::Key::E, "e"));
        f.press(&ctx, egui::Key::Enter);
        let case = format!("focus after {to_focus} frames, letter after {to_letter}");
        if doubtful {
            assert!(matches!(f.app.app_state, AppState::Showing), "{case}");
            // Enter held down isn't a second one.
            let enter = |pressed| key_event(egui::Key::Enter, pressed, egui::Modifiers::NONE);
            assert_eq!(f.sent().len(), 0, "{case}");
            assert_eq!(f.app.picker_focus, Some(9), "{case}");
            assert!(f.app.picker_search.enter_again, "{case}");
            frame(&mut f.app, &ctx, vec![enter(true)]);
            frame(&mut f.app, &ctx, vec![enter(false)]);
        }
        settle(&mut f.app);
        assert_eq!(f.last_done(), "Do 9.", "{case}");
    }
}

/// All that was typed is lost, only Enter arrives: it would run the row
/// that has the focus.
#[test]
fn enter_only_selects_when_all_letters_can_be_missing() {
    use egui::Key::{Enter, Num2, Space};
    // Without a search field nobody types letters: every key runs at once.
    // Frames as above.
    for rows in [14, 9, 5] {
        for (to_focus, to_key, key, sure) in [
            (13, 1, Enter, false),
            (13, 14, Enter, false),
            (13, 1, Space, false),
            (13, 20, Enter, true),
            (3, 1, Enter, true),
            (3, 1, Space, true),
            (13, 1, Num2, true),
        ] {
            let mut f = app_on_file(&own(rows));
            let (system, events) = crossbeam_channel::unbounded();
            f.app.hotkey_rx = events;
            f.app.prompt_hotkey_id = Some(7);
            let ctx = ctx();
            f.reports(&system, HotKeyState::Pressed);
            f.app.drain_channels(&ctx);
            f.reports(&system, HotKeyState::Released);
            for i in 0..to_focus + to_key {
                let focus = (i == to_focus).then_some(egui::Event::WindowFocused(true));
                frame(&mut f.app, &ctx, Vec::from_iter(focus));
            }
            let case = format!("{rows} rows, {key:?} {to_key} frames after {to_focus}");
            let runs = sure || rows < 10;
            let event = |key, pressed| key_event(key, pressed, egui::Modifiers::NONE);
            // Held down, with its repeats.
            for _ in 0..30 {
                frame(&mut f.app, &ctx, vec![event(key, true)]);
            }
            frame(&mut f.app, &ctx, vec![event(key, false)]);
            let shows = matches!(f.app.app_state, AppState::Showing);
            assert_eq!(shows, !runs, "{case}");
            // The footer says so, and stays quiet otherwise.
            assert_eq!(f.app.picker_search.enter_again, !runs && key == Enter);
            if !runs {
                assert_eq!(f.sent().len(), 0, "{case}");
                assert_eq!(f.app.picker_focus, Some(1), "{case}");
                f.press(&ctx, Enter);
            }
            settle(&mut f.app);
            assert_eq!(f.sent().len(), 1, "{case}");
            let ran = if key == Num2 { "Do 2." } else { "Do 1." };
            assert_eq!(f.last_done(), ran, "{case}");
        }
    }
}

/// In a slow frame the press and the release arrive together.
#[test]
fn an_enter_that_only_selected_does_not_block_the_next_one() {
    let mut f = app_on_file(&own(14));
    let ctx = ctx();
    f.open_picker(&ctx);
    let now = f.app.key_arming.now();
    let late_focus = &mut f.app.key_arming.late_focus;
    late_focus.shortcut_pressed(now - std::time::Duration::from_millis(300));
    let tap = [true, false].map(|p| key_event(egui::Key::Enter, p, egui::Modifiers::NONE));
    let mut first = vec![egui::Event::WindowFocused(true)];
    first.extend(tap.clone());
    frame(&mut f.app, &ctx, first);
    assert!(matches!(f.app.app_state, AppState::Showing));
    frame(&mut f.app, &ctx, tap.to_vec());
    settle(&mut f.app);
    assert_eq!(f.sent().len(), 1);
}

/// "fix gr", of which " gr" arrives: the space runs nothing, and what the
/// rest finds is only selected.
#[test]
fn a_space_after_lost_letters_runs_nothing() {
    let mut f = app_on_file(&own(14));
    let ctx = ctx();
    f.open_picker(&ctx);
    let now = f.app.key_arming.now();
    let late_focus = &mut f.app.key_arming.late_focus;
    late_focus.shortcut_pressed(now - std::time::Duration::from_millis(300));
    late_focus.window_focused(true, now);
    frame(&mut f.app, &ctx, types(egui::Key::Space, " "));
    frame(&mut f.app, &ctx, types(egui::Key::W, "w"));
    assert_eq!(f.app.picker_search.query, "w");
    assert!(!f.app.picker_search.enter_again);
    f.press(&ctx, egui::Key::Enter);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert_eq!(f.sent().len(), 0);
    f.press(&ctx, egui::Key::Enter);
    settle(&mut f.app);
    assert_eq!(f.sent().len(), 1);
}

/// Whoever goes on typing after that has seen the list.
#[test]
fn enter_selects_only_once_and_not_while_held() {
    let mut f = app_on_file(&own(14));
    let ctx = ctx();
    f.open_picker(&ctx);
    let late = |f: &mut Fixture| {
        let now = f.app.key_arming.now();
        let late_focus = &mut f.app.key_arming.late_focus;
        late_focus.shortcut_pressed(now - std::time::Duration::from_millis(300));
        late_focus.window_focused(true, now);
    };
    let enter = |pressed| key_event(egui::Key::Enter, pressed, egui::Modifiers::NONE);
    late(&mut f);
    frame(&mut f.app, &ctx, types(egui::Key::W, "w"));
    // One long press, with its repeats.
    for _ in 0..40 {
        frame(&mut f.app, &ctx, vec![enter(true)]);
    }
    frame(&mut f.app, &ctx, vec![enter(false)]);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert_eq!(f.sent().len(), 0);
    assert!(f.app.picker_search.enter_again);
    // Back in the field, one Enter is enough.
    frame(&mut f.app, &ctx, types(egui::Key::N, "n"));
    assert!(!f.app.picker_search.enter_again);
    assert_eq!(f.app.picker_search.query, "wn");
    f.press(&ctx, egui::Key::Enter);
    settle(&mut f.app);
    assert_eq!(f.last_done(), "Do 1.");

    // Erased and typed again: nothing is missing.
    f.open_picker(&ctx);
    late(&mut f);
    frame(&mut f.app, &ctx, types(egui::Key::W, "w"));
    f.press(&ctx, egui::Key::Escape);
    frame(&mut f.app, &ctx, types(egui::Key::W, "w"));
    f.press(&ctx, egui::Key::Enter);
    settle(&mut f.app);
    assert_eq!(f.sent().len(), 2);
}

/// The release and the letter reach the app in the same frame.
#[test]
fn a_letter_in_the_frame_of_the_release_is_kept() {
    let mut f = app_on_file(&long_list());
    let (system, events) = crossbeam_channel::unbounded();
    f.app.hotkey_rx = events;
    f.app.prompt_hotkey_id = Some(7);
    let ctx = ctx();
    f.open_picker(&ctx);
    f.reports(&system, HotKeyState::Released);
    let mut both = types(egui::Key::T, "t");
    both.extend(types(egui::Key::W, "w"));
    frame(&mut f.app, &ctx, both);
    assert_eq!(f.app.picker_search.query, "tw");
}

/// Up to nine actions nothing listens to letters.
#[test]
fn a_short_list_has_no_search() {
    let mut f = app_on_file(&own(9));
    let ctx = ctx();
    f.open_picker(&ctx);
    frame(&mut f.app, &ctx, types(egui::Key::K, "k"));
    f.press(&ctx, egui::Key::Num9);
    settle(&mut f.app);
    assert_eq!(f.app.picker_search.query, "");
    assert_eq!(f.last_done(), "Do 9.");
}
