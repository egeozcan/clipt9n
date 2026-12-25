//! Long texts and results that look damaged, through the real app and the
//! real `Translator` with a provider that answers from a script.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use super::action_tests::{app_with, ctx, Fixture};
use super::channels::HotkeyAction;
use super::flow_tests::{blur, frame, key_event};
use super::golden_tests::settle;
use super::held::{HeldKind, ProblemCause};
use super::providers::ProviderCache;
use super::refine_tests::request;
use super::translation::notification_body;
use super::{AppState, ClipApp};
use crate::checks::{Finding, Issue};
use crate::error::TranslateError;
use crate::glossary::{Glossary, GlossaryEntry};
use crate::llm::templates::{TemplateKind, Templates};
use crate::llm::{ChatReply, ChatRequest, OnEvent, StreamEvent};
use crate::ui::held::{HeldListOutcome, ProblemOutcome};
use crate::ui::prompt::SourceKind;
use crate::ui::result::{ResultOutcome, CLIPBOARD_CHANGED};
use crate::ui::size_confirm::SizeConfirmOutcome;
use crate::ui::translating::{ProgressView, Step};

enum Reply {
    /// A result with nothing missing.
    Good,
    Text(&'static str),
    Fails(u16),
    /// It never comes.
    Silence,
    /// The provider asks to wait for so many seconds.
    Busy(u64),
    Panics,
}
use Reply::{Busy, Fails, Good, Panics, Silence, Text};

/// Where a request went, and its text.
type Sent = (String, String);

#[derive(Default)]
struct Shared {
    replies: Mutex<VecDeque<Reply>>,
    sent: Mutex<Vec<Sent>>,
}

struct Scripted {
    /// Address and model.
    to: String,
    shared: Arc<Shared>,
}

#[async_trait]
impl crate::llm::LlmProvider for Scripted {
    async fn complete(&self, _: &str, _: &str) -> Result<String, TranslateError> {
        unreachable!("the app streams")
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        let user = request.user;
        let sent = (self.to.clone(), user.to_string());
        self.shared.sent.lock().unwrap().push(sent);
        let reply = self.shared.replies.lock().unwrap().pop_front();
        match reply.unwrap_or(Good) {
            Good => Ok(translated(user).into()),
            Text(text) => Ok(text.to_string().into()),
            Fails(status) => Err(TranslateError::Provider {
                status,
                message: String::new(),
            }),
            Silence => std::future::pending().await,
            Busy(seconds) => {
                let until = Instant::now() + Duration::from_secs(seconds);
                on(StreamEvent::Waiting { until });
                std::future::pending().await
            }
            Panics => panic!("scripted"),
        }
    }
}

/// Other words, as many and as long.
fn translated(text: &str) -> String {
    let turned = |c: char, a: u8| char::from((c as u8 - a + 13) % 26 + a);
    text.chars()
        .map(|c| match c {
            'a'..='z' => turned(c, b'a'),
            'A'..='Z' => turned(c, b'A'),
            c => c,
        })
        .collect()
}

/// About 3,000 letters each, so that every one becomes a part.
fn chapters(names: &[&str]) -> String {
    let chapter = |name: &&str| {
        let sentence =
            format!("The {name} chapter tells how the two of them walked along the river. ");
        vec![sentence.repeat(6).trim_end().to_string(); 7].join("\n")
    };
    names.iter().map(chapter).collect::<Vec<_>>().join("\n\n")
}

const FIVE: [&str; 5] = ["first", "second", "third", "fourth", "fifth"];

/// Its number is in no reply but a good one.
const PRICE: &str = "The laptop costs 1,234 euros in the shop on the corner.";
const WRONG_PRICE: &str = "Der Laptop kostet 1,324 Euro in dem Laden an der Ecke.";

const OWN: &str = r#"
[[action]]
id = "slot_2"
provider = "openai"
model = "small"

[[action]]
id = "slot_3"

[[connection]]
type = "openai"
[connection.api_key]
source = "env"
env_var = "CLIPT9N_LONG_TEXT_KEY"
"#;
const OWN_ADDRESS: &str = "https://api.openai.com/v1 small";

struct Long {
    f: Fixture,
    shared: Arc<Shared>,
    /// For all frames: a command counts once per pass.
    ctx: egui::Context,
}

fn long(replies: impl IntoIterator<Item = Reply>) -> Long {
    std::env::set_var("CLIPT9N_LONG_TEXT_KEY", "sk-own");
    let mut f = app_with(OWN);
    let shared = Arc::new(Shared::default());
    let scripted = |to: String, shared: &Arc<Shared>| {
        let shared = Arc::clone(shared);
        Arc::new(Scripted { to, shared })
    };
    f.app.provider = Some(scripted("main".into(), &shared));
    let own = Arc::clone(&shared);
    f.app.providers = Arc::new(ProviderCache::new(move |cfg, _| {
        let to = format!("{} {}", cfg.provider.base_url, cfg.provider.model);
        Ok(scripted(to, &own))
    }));
    let long = Long {
        f,
        shared,
        ctx: ctx(),
    };
    long.then(replies);
    long
}

impl Long {
    fn app(&mut self) -> &mut ClipApp {
        &mut self.f.app
    }

    /// These come next.
    fn then(&self, replies: impl IntoIterator<Item = Reply>) {
        self.shared.replies.lock().unwrap().extend(replies);
    }

    /// Run the action at `position` on `text` and answer the size question.
    fn send(&mut self, position: u8, text: &str) {
        self.f.desktop.lock().unwrap().external_copy(text);
        self.f.pick(position);
        self.confirm();
    }

    fn confirm(&mut self) {
        if matches!(self.f.app.app_state, AppState::ConfirmingSize { .. }) {
            self.f
                .app
                .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
        }
    }

    /// The same with a text that was read from the screen, up to the size
    /// question.
    fn pick_for_screen_text(&mut self, position: u8, text: &str) {
        let app = &mut self.f.app;
        app.prompt_model.source_kind = SourceKind::Screen;
        app.prompt_model.clipboard_text = text.into();
        app.source_mark = app.capture_clipboard_mark();
        app.last_translation_at = None;
        app.prepare_picker();
        app.dispatch(&ctx(), position);
    }

    /// Start an inline replacement of `text`.
    fn replace(&mut self, text: &str) {
        self.f.app.cfg.ui.confirm_size_threshold = usize::MAX;
        self.f.desktop.lock().unwrap().selection = Some(text.into());
        self.f.app.on_hotkey(&ctx(), HotkeyAction::Replace);
        assert!(
            matches!(self.f.app.app_state, AppState::TranslatingInline { .. }),
            "{}",
            self.label()
        );
    }

    fn settle(&mut self) {
        settle(&mut self.f.app);
    }

    /// Let the job run until `n` requests went out.
    fn until_sent(&mut self, n: usize) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while self.shared.sent.lock().unwrap().len() < n {
            assert!(Instant::now() < deadline, "not sent");
            self.f
                .app
                .runtime
                .block_on(async { tokio::time::sleep(Duration::from_millis(2)).await });
        }
    }

    /// Everything sent since the last call.
    fn sent(&self) -> Vec<Sent> {
        std::mem::take(&mut self.shared.sent.lock().unwrap())
    }

    /// The first words of what was sent since the last call.
    fn texts(&self) -> Vec<String> {
        let sent = self.sent().into_iter();
        sent.map(|(_, text)| text.split(' ').take(2).collect::<Vec<_>>().join(" "))
            .collect()
    }

    fn label(&self) -> &'static str {
        self.f.app.app_state.label()
    }

    fn writes(&self) -> Vec<String> {
        self.f.desktop.lock().unwrap().writes.clone()
    }

    fn retry(&mut self) {
        self.app().last_translation_at = None;
        self.app()
            .apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
        self.confirm();
        assert_eq!(self.label(), "translating");
    }

    fn press(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            let event = key_event(key, pressed, egui::Modifiers::NONE);
            frame(&mut self.f.app, &self.ctx, vec![event]);
        }
    }

    /// The Problem on screen: its cause and how much is finished.
    fn problem(&self) -> (ProblemCause, Option<String>) {
        let AppState::ShowingProblem { item, .. } = &self.f.app.app_state else {
            panic!("{}", self.label());
        };
        let HeldKind::Problem { cause, .. } = &item.kind else {
            panic!("not a problem");
        };
        (cause.clone(), item.job.finished_parts())
    }

    /// What the progress window shows after `seconds`.
    fn progress_in(&self, seconds: u64) -> ProgressView {
        let (AppState::Translating { job, .. } | AppState::TranslatingInline { job, .. }) =
            &self.f.app.app_state
        else {
            panic!("{}", self.label());
        };
        let now = Instant::now() + Duration::from_secs(seconds);
        super::prompt::progress_view(job, &self.f.app.templates, now)
    }

    fn findings(&self) -> Vec<Finding> {
        match &self.f.app.app_state {
            AppState::ShowingResult { item, .. } => match &item.kind {
                HeldKind::Result { findings, .. } => findings.clone(),
                _ => panic!("not a result"),
            },
            _ => panic!("{}", self.label()),
        }
    }
}

// ---------------------------------------------------------------------
// Nothing that was paid for gets lost
// ---------------------------------------------------------------------

#[test]
fn a_retry_sends_only_the_missing_parts() {
    let text = chapters(&FIVE);
    let mut t = long([Good, Good, Fails(400)]);
    t.send(2, &text);
    t.settle();
    assert_eq!(t.texts(), ["The first", "The second", "The third"]);
    assert_eq!(t.problem().1.as_deref(), Some("2 of 5 parts are"));

    // Held and reopened, it still knows them.
    t.app().apply_problem_outcome(&ctx(), ProblemOutcome::Later);
    assert_eq!(t.label(), "idle");
    let id = t.f.app.held[0].id;
    t.app().open_held_list(false);
    t.app()
        .apply_held_list_outcome(&ctx(), HeldListOutcome::Show(id));
    t.retry();
    t.settle();
    assert_eq!(t.texts(), ["The third", "The fourth", "The fifth"]);
    assert_eq!(t.writes(), [translated(&text)]);
    assert!(t.f.app.held.is_empty());
}

/// Recognised text exists nowhere else: a cancelled job leads back to it,
/// unless parts of the result are finished, which hold it as well.
#[test]
fn a_screen_text_goes_in_parts_like_any_other() {
    let text = chapters(&FIVE);
    for finished in [0, 1] {
        let mut t = long(Vec::from_iter((0..finished).map(|_| Good)));
        t.then([Silence]);
        t.pick_for_screen_text(2, &text);
        let AppState::ConfirmingSize { parts, .. } = &t.f.app.app_state else {
            panic!("{}", t.label());
        };
        assert_eq!(*parts, Some((5, 5)));
        t.confirm();
        t.until_sent(finished + 1);
        t.app().cancel_translation(&ctx());
        if finished == 0 {
            assert_eq!(t.label(), "showing");
            assert_eq!(t.f.app.prompt_model.source_kind, SourceKind::Screen);
            assert_eq!(t.f.app.prompt_model.clipboard_text, text);
            continue;
        }
        let kept = Some("1 of 5 parts is".into());
        assert_eq!(t.problem(), (ProblemCause::Stopped, kept));
        t.retry();
        t.settle();
        assert!(t.writes() == [translated(&text)], "{}", t.label());
    }
}

#[test]
fn a_result_of_a_screen_text_that_looks_damaged_is_shown() {
    let mut t = long([Text(WRONG_PRICE), Text(WRONG_PRICE)]);
    t.pick_for_screen_text(2, PRICE);
    t.settle();
    assert_eq!(t.label(), "showing_result");
    assert!(!t.findings().is_empty());
    assert!(t.writes().is_empty());
}

/// Every part, second attempt and retry goes where the action says, also
/// when the main connection changed in between.
#[test]
fn an_actions_own_connection_and_model_are_kept_for_every_part() {
    let mut t = long([
        Good,
        Text("The first chapter is not translated."),
        Good,
        Good,
        Fails(400),
    ]);
    t.f.desktop.lock().unwrap().external_copy(&chapters(&FIVE));
    t.f.pick(1);
    let AppState::ConfirmingSize { job, parts, .. } = &t.f.app.app_state else {
        panic!("{}", t.label());
    };
    assert_eq!(*parts, Some((5, 5)));
    assert_eq!(job.origin, "https://api.openai.com");
    t.confirm();
    t.settle();
    let sent = t.sent();
    assert_eq!(sent.len(), 5, "four parts and one second attempt");
    assert!(sent.iter().all(|(to, _)| to == OWN_ADDRESS), "{sent:?}");

    t.app().cfg.provider.base_url = "https://elsewhere.example.com/v1".into();
    t.app().cfg.provider.model = "another".into();
    t.retry();
    t.settle();
    let sent = t.sent();
    assert_eq!(sent.len(), 2);
    assert!(sent.iter().all(|(to, _)| to == OWN_ADDRESS), "{sent:?}");
}

/// Finished parts have passed the checks, whoever made them.
#[test]
fn a_retry_over_another_connection_keeps_the_finished_parts() {
    let mut t = long([Good, Good, Fails(400)]);
    t.send(1, &chapters(&FIVE));
    t.settle();
    t.sent();
    t.f.write(&OWN.replace("model = \"small\"", "model = \"large\""));
    t.retry();
    // They may have been sent with another key: what is learned from the
    // text depends on it.
    let maker = request(&t.f.app).maker.clone().unwrap();
    t.settle();
    let sent = t.sent();
    assert_eq!(sent.len(), 3);
    let large = OWN_ADDRESS.replace("small", "large");
    assert!(sent.iter().all(|(to, _)| *to == large), "{sent:?}");
    let before = maker.before.expect("who made the finished parts");
    assert!(before.provider.is_some());
}

/// A part counts as done only if the model would be told the same again.
#[test]
fn what_retry_sends_is_told_after_a_changed_glossary_or_template() {
    let text = chapters(&FIVE);
    let mut t = long([Good, Good, Good, Good, Fails(400)]);
    t.send(2, &text);
    t.settle();
    t.sent();
    t.app().apply_problem_outcome(&ctx(), ProblemOutcome::Later);
    let told = |t: &Long| {
        let app = &t.f.app;
        let line = app.problem_model(&app.held[0], None).kept_line.unwrap();
        (
            line,
            app.held_list_model(false).items[0].destination.clone(),
        )
    };
    let kept = |parts: &str| format!("{parts} done and kept. Retry continues from there.");
    let (line, destination) = told(&t);
    assert_eq!(line, kept("4 of 5 parts are"));
    assert!(
        destination.starts_with("Retry sends the rest to https://")
            && destination.ends_with(" (4 of 5 parts are done)"),
        "{destination}"
    );

    let entry = GlossaryEntry {
        source: "second".into(),
        target: "zweite".into(),
        languages: vec!["*".into()],
        note: None,
    };
    let glossary = Glossary::from_entries(vec![entry]).unwrap();
    t.app().install_glossary("glossary.toml".into(), glossary);
    assert_eq!(told(&t).0, kept("3 of 5 parts are"));

    let built_in = Arc::clone(&t.f.app.templates);
    let kind = TemplateKind::Translate;
    let source = format!("{}\nBe brief.", kind.built_in_source());
    let edited = built_in.with_source(kind, &source, "x".as_ref());
    t.app().templates = Arc::new(edited.unwrap());
    let (line, destination) = told(&t);
    assert_eq!(
        line,
        "The glossary or a template has changed, so Retry sends the whole text again."
    );
    assert!(
        destination.starts_with("sends to https://"),
        "{destination}"
    );

    // It is true.
    t.app().templates = built_in;
    assert_eq!(told(&t).0, kept("3 of 5 parts are"));
    let item = t.app().held.remove(0);
    t.app().show_item(item, None);
    t.retry();
    t.settle();
    let mut texts = t.texts();
    texts.dedup();
    assert_eq!(texts, ["The second", "The fifth"]);
}

/// The last part had come, but its result was never handled.
#[test]
fn a_retry_that_sends_nothing_doesnt_ask() {
    let text = chapters(&FIVE);
    let mut t = long([]);
    t.send(2, &text);
    t.until_sent(5);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let (AppState::Translating { job, .. }, true) =
            (&t.f.app.app_state, Instant::now() < deadline)
        else {
            panic!("{}", t.label());
        };
        if job.parts.progress().finished == 5 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    // A frame could handle the result first.
    t.app().dispatch_cancel_job(&ctx());
    assert_eq!(
        t.problem(),
        (ProblemCause::Stopped, Some("5 of 5 parts are".into()))
    );
    t.sent();
    t.app().last_translation_at = None;
    t.app().apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
    assert_eq!(t.label(), "translating");
    // The result of the cancelled job may come first and is ignored.
    while t.label() == "translating" {
        t.settle();
    }
    assert_eq!(t.sent(), []);
    assert!(t.writes() == [translated(&text)]);
}

#[test]
fn cancel_keeps_the_finished_parts_within_reach() {
    let text = chapters(&FIVE);
    let mut t = long([Good, Good, Silence]);
    t.send(2, &text);
    t.until_sent(3);
    t.press(egui::Key::Escape);
    assert_eq!(
        t.problem(),
        (ProblemCause::Stopped, Some("2 of 5 parts are".into()))
    );
    // Esc again: later.
    t.press(egui::Key::Escape);
    assert_eq!(t.label(), "idle");
    assert_eq!(
        t.f.app.held_button_label().as_deref(),
        Some("Translation stopped")
    );

    t.sent();
    let item = t.app().held.remove(0);
    t.app().show_item(item, None);
    t.retry();
    t.settle();
    assert_eq!(t.texts(), ["The third", "The fourth", "The fifth"]);
    assert_eq!(t.writes(), [translated(&text)]);
}

#[test]
fn cancel_before_the_first_part_is_done_leaves_nothing_behind() {
    for text in [&chapters(&FIVE), "Hallo Welt"] {
        let mut t = long([Silence]);
        t.send(2, text);
        t.until_sent(1);
        t.press(egui::Key::Escape);
        assert_eq!(t.label(), "idle");
        assert!(t.f.app.held.is_empty());
    }
}

#[test]
fn a_cancelled_retry_goes_back_with_the_parts_it_added() {
    let mut t = long([Good, Fails(400), Good, Good, Silence]);
    t.send(2, &chapters(&FIVE));
    t.settle();
    t.retry();
    t.until_sent(5);
    t.press(egui::Key::Escape);
    assert_eq!(t.label(), "idle");
    let [item] = &t.f.app.held[..] else {
        panic!("one held problem");
    };
    assert_eq!(
        item.job.finished_parts().as_deref(),
        Some("3 of 5 parts are")
    );
}

/// From the tray menu, with the window hidden: nothing pops up.
#[test]
fn a_hidden_job_that_is_cancelled_is_held() {
    let mut t = long([Good, Silence]);
    t.send(2, &chapters(&FIVE));
    t.until_sent(2);
    blur(t.app());
    t.app().dispatch_cancel_job(&ctx());
    assert_eq!(t.label(), "idle");
    assert_eq!(t.f.app.held[0].status(), "Stopped");

    // The question whether to quit goes with the job.
    t.then([Good, Silence]);
    t.send(2, &chapters(&FIVE));
    t.until_sent(4);
    blur(t.app());
    t.app().request_quit(&ctx());
    t.app().dispatch_cancel_job(&ctx());
    assert_eq!(t.label(), "idle");
    assert_eq!(t.f.app.last_sent_visible, Some(false));
    assert_eq!(t.f.app.held.len(), 2);
}

/// Nobody sees the window, so the notification says what is left.
#[test]
fn the_notification_about_a_hidden_job_names_the_kept_parts() {
    let body = |t: &Long| notification_body(&t.f.app.held[0], None);
    let mut t = long([Good, Good, Fails(400)]);
    t.send(2, &chapters(&FIVE));
    blur(t.app());
    t.settle();
    let failed = body(&t);
    assert!(
        failed.starts_with("Translate to Deutsch (formell) failed — "),
        "{failed}"
    );
    assert!(
        failed.ends_with(". 2 of 5 parts are kept in Held work."),
        "{failed}"
    );

    let mut t = long([Good, Silence]);
    t.send(2, &chapters(&FIVE));
    t.until_sent(2);
    blur(t.app());
    t.app().dispatch_cancel_job(&ctx());
    assert_eq!(
        body(&t),
        "Translate to Deutsch (formell) — 1 of 5 parts is kept in Held work"
    );
}

#[test]
fn a_crash_keeps_the_finished_parts() {
    let mut t = long([Good, Good, Good, Panics]);
    t.send(2, &chapters(&FIVE));
    t.settle();
    assert_eq!(t.problem().1.as_deref(), Some("3 of 5 parts are"));
}

/// The selection may be gone by then, so a retry only copies.
#[test]
fn a_long_replacement_keeps_its_parts_and_copies_after_a_retry() {
    let text = chapters(&FIVE);
    for (reply, status) in [(Fails(400), "Request failed"), (Fails(401), "Key rejected")] {
        let mut t = long([Good, Good, reply]);
        t.replace(&text);
        t.settle();
        assert_eq!(t.label(), "idle");
        let item = t.app().held.remove(0);
        assert_eq!(item.status(), status);
        assert!(item.job.replaces, "the size question says so");
        t.sent();
        t.app().show_item(item, None);
        t.retry();
        t.settle();
        assert_eq!(t.texts(), ["The third", "The fourth", "The fifth"]);
        assert_eq!(t.writes(), [translated(&text)]);
        assert_eq!(t.f.desktop.lock().unwrap().pastes, 0);
    }
}

#[test]
fn a_long_replacement_that_is_cancelled_keeps_its_parts() {
    let mut t = long([Good, Silence]);
    t.replace(&chapters(&FIVE));
    t.until_sent(2);
    t.app().on_hotkey(&ctx(), HotkeyAction::Prompt);
    t.press(egui::Key::Escape);
    assert_eq!(
        t.problem(),
        (ProblemCause::Stopped, Some("1 of 5 parts is".into()))
    );
}

/// Nothing is paid for, and the text is still selected.
#[test]
fn a_short_replacement_that_fails_is_only_told() {
    let mut t = long([Fails(400)]);
    t.replace("Hallo Welt");
    t.settle();
    assert_eq!(t.label(), "idle");
    assert!(t.f.app.held.is_empty());
}

#[test]
fn the_size_question_counts_the_requests() {
    let parts = |t: &Long| match &t.f.app.app_state {
        AppState::ConfirmingSize { parts, .. } => *parts,
        _ => panic!("{}", t.label()),
    };
    let preview = |t: &Long| match &t.f.app.app_state {
        AppState::ConfirmingSize { preview, .. } => preview.clone(),
        _ => panic!("{}", t.label()),
    };
    let mut t = long([Good, Good, Fails(400)]);
    t.app().cfg.ui.confirm_size_threshold = 100;
    let text = chapters(&FIVE);
    t.f.desktop.lock().unwrap().external_copy(&text);
    t.f.pick(2);
    assert_eq!(parts(&t), Some((5, 5)));
    assert!(preview(&t).starts_with("The first chapter"));
    t.confirm();
    t.settle();
    t.app().last_translation_at = None;
    t.app().apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
    assert_eq!(parts(&t), Some((3, 5)));
    assert!(preview(&t).starts_with("…The third chapter"));

    t.f.desktop.lock().unwrap().external_copy(&PRICE.repeat(4));
    t.app().app_state = AppState::Idle;
    t.f.pick(2);
    assert_eq!(parts(&t), None, "one request, as ever");
}

// ---------------------------------------------------------------------
// Progress
// ---------------------------------------------------------------------

#[test]
fn the_progress_window_follows_the_parts() {
    let mut t = long([
        Good,
        Good,
        Text("The third chapter is not translated."),
        Silence,
    ]);
    t.send(2, &chapters(&FIVE));
    t.until_sent(4);
    let view = t.progress_in(0);
    assert_eq!((view.step, view.part), (Step::Again, Some((3, 5))));
    let two_of_five = view.fraction.unwrap();
    assert!((0.3..0.6).contains(&two_of_five), "{two_of_five}");
    t.press(egui::Key::Escape);

    // It goes on where it was.
    t.then([Good, Silence]);
    t.retry();
    t.until_sent(6);
    let view = t.progress_in(0);
    assert_eq!((view.step, view.part), (Step::Working, Some((4, 5))));
    assert!(view.fraction.unwrap() > two_of_five);
}

/// Cancel works during the wait too, and a wait that is over isn't counted
/// below zero.
#[test]
fn a_wait_is_counted_down_and_can_be_cancelled() {
    let mut t = long([Good, Busy(600)]);
    t.send(2, &chapters(&FIVE));
    t.until_sent(2);
    let deadline = Instant::now() + Duration::from_secs(20);
    let seconds = loop {
        if let Step::Waiting { seconds } = t.progress_in(0).step {
            break seconds;
        }
        assert!(Instant::now() < deadline, "no wait");
        std::thread::sleep(Duration::from_millis(2));
    };
    assert!((500..=600).contains(&seconds), "{seconds}");
    assert_eq!(t.progress_in(601).step, Step::Working);
    t.press(egui::Key::Escape);
    assert_eq!(t.problem().1.as_deref(), Some("1 of 5 parts is"));
}

/// Nobody knows how long the result of an own instruction or template gets.
#[test]
fn only_a_text_of_some_length_has_a_bar() {
    let sentence = "The two of them walked along the river. ";
    for (text, bar) in [(sentence.repeat(2), false), (sentence.repeat(30), true)] {
        for edited in [false, true] {
            let mut t = long([Silence]);
            t.app().cfg.ui.confirm_size_threshold = usize::MAX;
            if edited {
                let kind = TemplateKind::Translate;
                let source = format!("{}\nBe brief.", kind.built_in_source());
                let edited = Templates::built_in().with_source(kind, &source, "x".as_ref());
                t.app().templates = Arc::new(edited.unwrap());
            }
            t.send(2, &text);
            let view = t.progress_in(0);
            assert_eq!((view.step, view.part), (Step::Working, None));
            assert_eq!(view.fraction.is_some(), bar && !edited);
        }
    }
}

// ---------------------------------------------------------------------
// Results that look damaged
// ---------------------------------------------------------------------

fn wrong_price() -> Vec<Finding> {
    vec![Finding {
        issue: Issue::Number("1,234".into()),
        near: Some("The laptop costs 1,234 euros in the…".into()),
    }]
}

#[test]
fn a_damaged_result_waits_for_a_copy_by_the_user() {
    let mut t = long([Text(WRONG_PRICE), Text(WRONG_PRICE)]);
    t.send(2, PRICE);
    t.settle();
    assert_eq!(t.findings()[0].issue, wrong_price()[0].issue);
    assert!(t.writes().is_empty());
    t.app().apply_result_outcome(&ctx(), ResultOutcome::Copy);
    assert_eq!(t.label(), "idle");
    assert_eq!(t.writes(), [WRONG_PRICE]);
}

#[test]
fn a_damaged_result_of_a_hidden_job_is_held_under_its_own_name() {
    let mut t = long([Text(WRONG_PRICE), Text(WRONG_PRICE)]);
    t.send(2, PRICE);
    blur(t.app());
    t.settle();
    assert_eq!(t.label(), "idle");
    assert!(t.writes().is_empty());
    assert_eq!(t.f.app.held_button_label().as_deref(), Some("Check result"));
    // The warning is there again when it is opened.
    let id = t.f.app.held[0].id;
    t.app().open_held_list(false);
    t.app()
        .apply_held_list_outcome(&ctx(), HeldListOutcome::Show(id));
    assert_eq!(t.findings().len(), 1);
}

/// Not written, not pasted, not even copied.
#[test]
fn a_damaged_replacement_touches_nothing() {
    let mut t = long([Text(WRONG_PRICE), Text(WRONG_PRICE)]);
    t.replace(PRICE);
    t.settle();
    assert_eq!(t.label(), "idle");
    assert_eq!(t.f.app.held[0].status(), "Check result");
    assert!(t.writes().is_empty());
    let desktop = t.f.desktop.lock().unwrap();
    assert_eq!(desktop.pastes, 0);
    assert_eq!(desktop.offered_in_place, None);
}

/// Both matter: what Copy would replace, and what looks damaged.
#[test]
fn a_damaged_result_and_a_newer_clipboard_are_both_told() {
    let mut t = long([Text(WRONG_PRICE), Text(WRONG_PRICE)]);
    t.send(2, PRICE);
    t.f.desktop.lock().unwrap().external_copy("newer");
    t.settle();
    assert_eq!(t.findings().len(), 1);
    let AppState::ShowingResult { banner, .. } = &t.f.app.app_state else {
        panic!("{}", t.label());
    };
    assert_eq!(banner.as_deref(), Some(CLIPBOARD_CHANGED));
}

#[test]
fn an_undamaged_result_is_delivered_without_a_word_about_the_check() {
    let mut t = long([Good]);
    t.send(2, PRICE);
    t.settle();
    assert_eq!(t.label(), "idle");
    assert_eq!(t.writes(), [translated(PRICE)]);
    assert_eq!(t.sent().len(), 1);
}

/// Using a result without a glossary term says that the term doesn't fit
/// here.
#[test]
fn an_accepted_term_is_no_reason_to_warn_until_the_glossary_changes() {
    let entry = GlossaryEntry {
        source: "laptop".into(),
        target: "Klapprechner".into(),
        languages: vec!["*".into()],
        note: None,
    };
    let glossary = || Glossary::from_entries(vec![entry.clone()]).unwrap();
    let mut t = long([]);
    let path = t.f.app.glossary_path.clone();
    t.app().install_glossary(path.clone(), glossary());

    // Another finding beside it says nothing about the term.
    t.send(2, PRICE);
    t.settle();
    assert_eq!(t.findings().len(), 1);
    if let AppState::ShowingResult { item, .. } = &mut t.app().app_state {
        if let HeldKind::Result { findings, .. } = &mut item.kind {
            findings.extend(wrong_price());
        }
    }
    t.app().apply_result_outcome(&ctx(), ResultOutcome::Copy);
    t.send(2, PRICE);
    t.settle();
    assert_eq!(t.findings().len(), 1);
    t.app().apply_result_outcome(&ctx(), ResultOutcome::Copy);

    t.send(2, PRICE);
    t.settle();
    assert_eq!(t.label(), "idle", "copied without a question");

    t.app().install_glossary(path, glossary());
    t.send(2, PRICE);
    t.settle();
    assert_eq!(t.findings().len(), 1);
}

// ---------------------------------------------------------------------
// Quit
// ---------------------------------------------------------------------

fn question(app: &ClipApp) -> &str {
    let AppState::ConfirmingQuit { model, .. } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    &model.body
}

#[test]
fn quit_asks_while_a_job_runs_and_the_job_goes_on() {
    let mut t = long([Silence]);
    t.send(2, PRICE);
    t.until_sent(1);
    t.app().request_quit(&ctx());
    assert_eq!(
        question(&t.f.app),
        "Quit and stop Translate to Deutsch (formell)? It isn't finished yet."
    );
    assert!(t.f.app.compute_tray_activity().translating);
    t.app().request_quit(&ctx());
    assert!(!t.f.app.quitting, "only the button is an answer");
    t.press(egui::Key::Escape);
    assert_eq!(t.label(), "translating");
    assert!(t.f.app.job_abort.is_some(), "it runs");

    t.app().request_quit(&ctx());
    t.app().quit_now(&ctx());
    assert!(t.f.app.quitting);
    assert!(t.f.app.job_abort.is_none());
}

#[test]
fn quit_names_held_work_and_the_job() {
    let mut t = long([Fails(400), Silence]);
    t.send(2, PRICE);
    t.settle();
    t.app().apply_problem_outcome(&ctx(), ProblemOutcome::Later);
    t.send(2, PRICE);
    t.app().request_quit(&ctx());
    assert_eq!(
        question(&t.f.app),
        "Quit, stop Translate to Deutsch (formell) and discard 1 held result or failed request?"
    );
}

/// The job was hidden, and is again after Cancel, a click elsewhere or a
/// native close.
#[test]
fn leaving_the_question_hides_a_job_that_was_hidden() {
    type Leave = fn(&mut Long);
    let leaves: [Leave; 3] = [
        |t| t.press(egui::Key::Escape),
        |t| blur(t.app()),
        |t| {
            let mut input = egui::RawInput::default();
            let window = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            window.events.push(egui::ViewportEvent::Close);
            let app = &mut t.f.app;
            let mut out = t.ctx.run_ui(input, |ui| app.render(ui));
            out.textures_delta.clear();
        },
    ];
    for leave in leaves {
        let mut t = long([Silence]);
        t.send(2, PRICE);
        blur(t.app());
        t.app().request_quit(&ctx());
        assert_eq!(t.f.app.last_sent_visible, Some(true));
        leave(&mut t);
        assert!(matches!(
            t.f.app.app_state,
            AppState::Translating { visible: false, .. }
        ));
        assert_eq!(t.f.app.last_sent_visible, Some(false));
    }
}

/// Other ways to the job, or past it, while the question is up.
#[test]
fn the_job_behind_the_question_is_never_lost() {
    type Entry = fn(&mut ClipApp, &egui::Context);
    let entries: [Entry; 7] = [
        |app, ctx| app.dispatch_show_job(ctx),
        |app, ctx| app.dispatch_open_settings(ctx),
        |app, ctx| app.dispatch_hide_tray_request(ctx),
        |app, ctx| app.dispatch_edit_glossary(ctx),
        |app, ctx| app.dispatch_edit_templates(ctx),
        |app, ctx| app.dispatch_rerun_wizard(ctx),
        |app, ctx| app.summon_history(ctx),
    ];
    for entry in entries {
        let mut t = long([Silence]);
        t.send(2, PRICE);
        blur(t.app());
        t.app().request_quit(&ctx());
        entry(t.app(), &ctx());
        assert!(
            matches!(
                t.f.app.app_state,
                AppState::Translating { visible: true, .. }
            ),
            "{}",
            t.label()
        );
    }
}

#[test]
fn a_result_that_comes_during_the_question_is_delivered() {
    let mut t = long([Good, Text(WRONG_PRICE), Text(WRONG_PRICE)]);
    t.send(2, PRICE);
    t.app().request_quit(&ctx());
    t.settle();
    assert_eq!(t.label(), "idle");
    assert_eq!(t.writes(), [translated(PRICE)]);

    // Where the user looks already.
    t.send(2, PRICE);
    blur(t.app());
    t.app().request_quit(&ctx());
    t.settle();
    assert_eq!(t.findings().len(), 1);
}

#[test]
fn a_replacement_behind_the_question_still_replaces() {
    let mut t = long([Good]);
    t.replace(PRICE);
    t.app().request_quit(&ctx());
    t.settle();
    assert_eq!(t.label(), "idle");
    assert_eq!(t.f.desktop.lock().unwrap().pastes, 1);
}
