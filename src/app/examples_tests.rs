//! Corrections that go along with a request, from the marks in the picker to
//! what the service gets.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use egui::{Key, Modifiers};

use super::action_tests::{app_with, Fixture};
use super::channels::HotkeyAction;
use super::draft::TICK_SEEN;
use super::examples::Looking;
use super::flow_tests::{frame, key_event};
use super::golden_tests::settle;
use super::held::HeldKind;
use super::memory::MemoryState;
use super::providers::ProviderCache;
use super::remember_tests::{self, give_memory, labels, memory, put, turn_on};
use super::{AppState, ClipApp};
use crate::error::TranslateError;
use crate::llm::{ChatReply, ChatRequest, LlmProvider, OnEvent};
use crate::memory::examples::{boats, confirmed, BOAT, OTHER_BOAT, OTHER_FERRY};
use crate::memory::store_tests::LONG;
use crate::memory::{Entry, KeyMark, Memory, MemoryError, Recipient};
use crate::ui::held::ProblemOutcome;
use crate::ui::result::{Refinement, ResultOutcome};
use crate::ui::size_confirm::SizeConfirmOutcome;

/// Both sentences resemble a stored one.
const GOOD: &str = "The boat is in Emden marina. The ferry has been at the wharf since today.";

const LIST: &str = r#"
[[action]]
id = "slot_1"

[[action]]
id = "slot_2"

[[action]]
id = "own"
name = "Elsewhere"
does = "translate"
language = "English"
code = "en"
provider = "openai"
model = "small"

[[connection]]
type = "openai"
[connection.api_key]
source = "env"
env_var = "CLIPT9N_EXAMPLES_KEY"
"#;

fn text() -> String {
    format!("{OTHER_BOAT} {OTHER_FERRY}")
}

/// Where a request went, how many turns came before the text, and the text.
#[derive(Debug, Clone, PartialEq)]
struct Sent {
    to: String,
    earlier: Vec<(String, String)>,
    text: String,
}

#[derive(Default)]
struct Shared {
    replies: Mutex<VecDeque<Result<&'static str, u16>>>,
    sent: Mutex<Vec<Sent>>,
    /// What the user does while the first request is on its way.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

/// It has a key, and its replies come from a script.
struct Service {
    to: String,
    key: Arc<Mutex<String>>,
    shared: Arc<Shared>,
}

#[async_trait]
impl LlmProvider for Service {
    async fn complete(&self, _: &str, _: &str) -> Result<String, TranslateError> {
        unreachable!("the app streams")
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        _: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        let earlier = request.earlier.iter();
        self.shared.sent.lock().unwrap().push(Sent {
            to: self.to.clone(),
            earlier: earlier
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            text: request.user.into(),
        });
        if let Some(meanwhile) = self.shared.meanwhile.lock().unwrap().take() {
            meanwhile();
        }
        let reply = self.shared.replies.lock().unwrap().pop_front();
        match reply.unwrap_or(Ok(GOOD)) {
            Ok(text) => Ok(text.to_string().into()),
            Err(status) => Err(TranslateError::Provider {
                status,
                message: String::new(),
            }),
        }
    }

    fn key_mark(&self, memory: &Memory) -> KeyMark {
        memory.mark(&self.key.lock().unwrap())
    }
}

struct Harbour {
    f: Fixture,
    ctx: egui::Context,
    /// Of the window. Without one it has room for everything.
    size: Option<egui::Vec2>,
    shared: Arc<Shared>,
    /// Of the main connection.
    key: Arc<Mutex<String>>,
}

/// With both corrections in the memory, made by the main connection, and
/// examples turned on.
fn harbour() -> Harbour {
    harbour_with(LIST)
}

/// The same with another list of actions.
fn harbour_with(list: &str) -> Harbour {
    std::env::set_var("CLIPT9N_EXAMPLES_KEY", "sk-own");
    let mut f = app_with(list);
    let shared = Arc::new(Shared::default());
    let key = Arc::new(Mutex::new("sk-main".to_string()));
    f.app.provider = Some(Arc::new(Service {
        to: "main".into(),
        key: Arc::clone(&key),
        shared: Arc::clone(&shared),
    }));
    let own = Arc::clone(&shared);
    f.app.providers = Arc::new(ProviderCache::new(move |cfg, key| {
        Ok(Arc::new(Service {
            to: cfg.provider.base_url.clone(),
            key: Arc::new(Mutex::new(key.to_string())),
            shared: Arc::clone(&own),
        }))
    }));
    give_memory(&mut f.app);
    turn_on(&mut f.app);
    let main = f.app.recipient_of(&f.app.cfg, &memory(&f.app));
    put(&f.app, made_by(&main));
    memory(&f.app).set_sends(true);
    Harbour {
        f,
        ctx: egui::Context::default(),
        size: None,
        shared,
        key,
    }
}

fn made_by(maker: &Recipient) -> Vec<Entry> {
    let mut entries = boats();
    for entry in &mut entries {
        entry.made_by = maker.clone();
    }
    entries
}

impl Harbour {
    fn app(&mut self) -> &mut ClipApp {
        &mut self.f.app
    }

    fn draw(&mut self) {
        self.draw_after(vec![]);
    }

    fn draw_after(&mut self, events: Vec<egui::Event>) {
        let screen_rect = self
            .size
            .map(|size| egui::Rect::from_min_size(egui::Pos2::ZERO, size));
        let mut input = egui::RawInput {
            screen_rect,
            events,
            ..Default::default()
        };
        self.f.app.preprocess_input(&mut input);
        let mut output = self.ctx.run_ui(input, |ui| self.f.app.render(ui));
        output.textures_delta.clear();
    }

    /// Open the picker on `text`, before anything is found.
    fn open(&mut self, text: &str) {
        self.f.desktop.lock().unwrap().external_copy(text);
        self.f.app.last_translation_at = None;
        let ctx = self.ctx.clone();
        self.f.app.dismiss_to_idle(&ctx);
        self.f.app.on_hotkey(&ctx, HotkeyAction::Prompt);
        self.draw();
    }

    /// The search is over, and what it found is on screen.
    fn find(&mut self) {
        let start = Instant::now();
        while self.f.app.prompt_model.is_looking {
            assert!(start.elapsed() < LONG, "still looking");
            std::thread::sleep(Duration::from_millis(2));
            self.f.app.drain_memory();
        }
        self.draw();
        self.f.app.memory.looking.shown_earlier(TICK_SEEN);
    }

    fn picker(&mut self) {
        self.open(&text());
        self.find();
    }

    fn marks(&self) -> Vec<usize> {
        let rows = self.f.app.prompt_model.actions.iter();
        rows.map(|row| row.examples.len()).collect()
    }

    fn pick(&mut self, position: u8) {
        self.f.app.last_translation_at = None;
        let ctx = self.ctx.clone();
        self.f.app.dispatch(&ctx, position);
    }

    fn act(&mut self, outcome: ResultOutcome) {
        self.f.app.last_translation_at = None;
        let ctx = self.ctx.clone();
        self.f.app.apply_result_outcome(&ctx, outcome);
    }

    fn then(&self, replies: &[Result<&'static str, u16>]) {
        self.shared.replies.lock().unwrap().extend(replies);
    }

    /// The sources of the examples in each request since the last call.
    fn sent(&self) -> Vec<Vec<String>> {
        let sent = std::mem::take(&mut *self.shared.sent.lock().unwrap());
        let sources = |sent: Sent| sent.earlier.into_iter().map(|(source, _)| source).collect();
        sent.into_iter().map(sources).collect()
    }

    fn press(&mut self, key: Key) {
        let ctx = self.ctx.clone();
        for pressed in [true, false] {
            let event = key_event(key, pressed, Modifiers::NONE);
            frame(&mut self.f.app, &ctx, vec![event]);
        }
    }

    fn labels(&mut self) -> Vec<String> {
        let ctx = self.ctx.clone();
        labels(&mut self.f.app, &ctx)
    }

    fn has(&mut self, label: &str) -> bool {
        self.labels().iter().any(|shown| shown == label)
    }

    /// The line of a Problem that says what Retry does.
    fn retry_line(&self) -> String {
        let AppState::ShowingProblem { item, .. } = &self.f.app.app_state else {
            panic!("{}", self.f.app.app_state.label());
        };
        self.f.app.problem_model(item, None).retry_line
    }

    fn retry(&mut self) {
        self.f.app.last_translation_at = None;
        let ctx = self.ctx.clone();
        self.f
            .app
            .apply_problem_outcome(&ctx, ProblemOutcome::Retry);
        if matches!(self.f.app.app_state, AppState::ConfirmingSize { .. }) {
            // Another service.
            let confirm = SizeConfirmOutcome::Confirm;
            self.f.app.apply_size_confirm(&ctx, confirm);
        }
        settle(&mut self.f.app);
    }
}

const BOTH: usize = 2;

// ---------------------------------------------------------------------
// Announced
// ---------------------------------------------------------------------

#[test]
fn the_picker_says_what_goes_along_and_review_what_did() {
    let mut harbour = harbour();
    harbour.picker();
    assert_eq!(harbour.marks(), [BOTH, 0, 0]);
    let named = harbour.labels();
    let row = named.iter().find(|name| name.starts_with("English, also"));
    let row = row.expect("the row says so");
    let to = "also sends 2 earlier corrections to api.anthropic.com";
    assert!(row.contains(to), "{row}");
    assert!(harbour.has("Use earlier translations"));

    harbour.app().pending_preview = true;
    harbour.pick(1);
    settle(harbour.app());
    let sent = harbour.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].len(), BOTH);
    assert!(harbour.has("Sent with 2 earlier corrections."));
    for (_, entry) in memory(harbour.app()).entries() {
        assert_eq!(entry.sent, 1);
        assert_eq!(entry.sent_to.as_deref(), Some("https://api.anthropic.com"));
    }

    // And leads there and back.
    harbour.act(ResultOutcome::ShowSent);
    assert!(harbour.has("Only the 2 sent with this text"));
    harbour.press(Key::Escape);
    assert_eq!(harbour.f.app.app_state.label(), "showing_result");

    // Another version is made without any.
    harbour.act(ResultOutcome::Refine(Refinement::Shorter));
    settle(harbour.app());
    assert_eq!(harbour.sent(), [Vec::<String>::new()]);
}

/// The user may have pressed the key before there was a mark to see.
#[test]
fn what_was_not_on_screen_does_not_go_along() {
    // While it is looked for.
    let mut harbour = harbour();
    harbour.open(&text());
    assert!(harbour.f.app.prompt_model.is_looking);
    harbour.pick(1);
    settle(harbour.app());
    assert_eq!(harbour.sent(), [Vec::<String>::new()]);

    // In the moment that brings the marks.
    let mut harbour = self::harbour();
    harbour.open(&text());
    let start = Instant::now();
    while harbour.f.app.memory.looking.is_searching() {
        assert!(start.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(2));
    }
    harbour.press(Key::Num1);
    settle(harbour.app());
    assert_eq!(harbour.sent(), [Vec::<String>::new()]);

    // And a little later.
    for (longer, sent) in [(TICK_SEEN / 100, 0), (TICK_SEEN, BOTH)] {
        let mut harbour = self::harbour();
        harbour.picker();
        // Another picker, and the marks are there at once.
        harbour.f.app.memory.looking = Looking::default();
        harbour.draw();
        harbour.f.app.memory.looking.shown_earlier(longer);
        assert_eq!(harbour.f.app.announced_examples(1).len(), sent);
    }
}

/// What can't be declined isn't sent: the line for that has no room in this
/// window, or the row with the mark isn't on screen.
#[test]
fn examples_that_nobody_was_shown_stay_here() {
    let own = |n: usize| {
        format!(
            "[[action]]\nid = \"own-{n}\"\nname = \"Own {n}\"\n\
             does = \"instruction\"\ninstruction = \"Shorten it.\"\n"
        )
    };
    let others: String = (1..=9).map(own).collect();
    let first = format!("{LIST}{others}");
    let last = format!("{others}{LIST}");
    for (list, position, height, sent) in [
        (&first, 1, 700.0, BOTH),
        (&first, 1, 380.0, BOTH),
        // The row is there, the line isn't.
        (&first, 1, 330.0, 0),
        (&first, 1, 200.0, 0),
        (&last, 10, 700.0, BOTH),
        (&last, 10, 380.0, 0),
    ] {
        let mut harbour = harbour_with(list);
        harbour.size = Some(egui::vec2(520.0, height));
        harbour.picker();
        assert_eq!(harbour.marks()[usize::from(position) - 1], BOTH);
        harbour.pick(position);
        settle(harbour.app());
        let along: Vec<_> = harbour.sent().iter().map(Vec::len).collect();
        assert_eq!(along, [sent], "row {position} at {height}");
    }
}

/// The row is far down in the list, and only the search brings it up. Whoever
/// types and presses Enter at once has seen its name, but hardly the mark.
#[test]
fn a_mark_counts_from_when_its_row_is_in_sight() {
    let own = |n: usize| {
        format!(
            "[[action]]\nid = \"own-{n}\"\nname = \"Own {n}\"\n\
             does = \"instruction\"\ninstruction = \"Shorten it.\"\n"
        )
    };
    let list: String = (1..=18).map(own).collect();
    let zebra = "[[action]]\nid = \"last\"\nname = \"Zebra\"\ndoes = \"translate\"\n\
                 language = \"English\"\ncode = \"en\"\n";
    let list = list + zebra;
    let letters = || egui::Event::Text("zeb".into());
    let enter = |pressed| key_event(Key::Enter, pressed, Modifiers::NONE);
    for (case, waits, sent) in [
        ("in one frame", None, 0),
        ("in the next", Some(false), 0),
        ("once it was there", Some(true), BOTH),
    ] {
        let mut harbour = harbour_with(&list);
        harbour.size = Some(egui::vec2(520.0, 760.0));
        harbour.picker();
        // Long enough for every row that was in sight.
        harbour.app().memory.looking.shown_earlier(LONG);
        harbour.app().key_arming.let_pass(LONG);
        harbour.app().last_translation_at = None;
        assert_eq!(harbour.marks()[18], BOTH);
        assert_eq!(harbour.f.app.picker_search.announced, [0; 0]);
        match waits {
            None => harbour.draw_after(vec![letters(), enter(true)]),
            Some(wait) => {
                harbour.draw_after(vec![letters()]);
                assert_eq!(harbour.f.app.picker_search.announced, [18]);
                match wait {
                    true => harbour.app().memory.looking.shown_earlier(TICK_SEEN),
                    false => harbour.app().memory.looking.shown_just_now(),
                }
                harbour.draw_after(vec![enter(true)]);
            }
        }
        harbour.draw_after(vec![enter(false)]);
        settle(harbour.app());
        let along: Vec<_> = harbour.sent().iter().map(Vec::len).collect();
        assert_eq!(along, [sent], "{case}");
    }
}

/// Nothing is shown before these send.
#[test]
fn only_the_picker_sends_examples() {
    let mut harbour = harbour();
    harbour.f.app.cfg.ui.confirm_size_threshold = usize::MAX;
    harbour.f.desktop.lock().unwrap().selection = Some(text());
    let ctx = harbour.ctx.clone();
    harbour.app().on_hotkey(&ctx, HotkeyAction::Replace);
    settle(harbour.app());
    assert_eq!(harbour.sent(), [Vec::<String>::new()], "in place");

    // "Translate again" is for another translation than the memory's.
    let mut harbour = self::harbour();
    let to = harbour
        .f
        .app
        .recipient_of(&harbour.f.app.cfg, &memory(&harbour.f.app));
    let mut saved = confirmed(&text(), GOOD);
    saved.made_by = to;
    put(&harbour.f.app, vec![saved]);
    harbour.picker();
    assert_eq!(harbour.marks(), [0, 0, 0], "it sends nothing");
    assert!(harbour.f.app.prompt_model.actions[0].saved);
    harbour.app().pending_preview = true;
    harbour.pick(1);
    assert!(harbour.sent().is_empty());
    harbour.act(ResultOutcome::TranslateAgain);
    settle(harbour.app());
    assert_eq!(harbour.sent(), [Vec::<String>::new()], "again");
    assert_eq!(harbour.f.app.app_state.label(), "showing_result");
    assert!(!harbour.has("Sent with 2 earlier corrections."));
}

#[test]
fn without_a_yes_nothing_goes_along() {
    // The switch is off, or this text has none.
    for case in ["the switch", "this text", "another text"] {
        let mut harbour = harbour();
        match case {
            "the switch" => {
                memory(harbour.app()).set_sends(false);
                harbour.picker();
                assert!(!harbour.has("Use earlier translations"));
            }
            "this text" => {
                harbour.picker();
                harbour.app().use_earlier(false);
                harbour.find();
                assert!(harbour.has("Use earlier translations"), "to change it back");
            }
            _ => {
                harbour.open("Morgen kommt der Maler und streicht den Flur.");
                harbour.find();
                assert!(harbour.has("None for this text"));
            }
        }
        assert_eq!(harbour.marks(), [0, 0, 0], "{case}");
        harbour.pick(1);
        settle(harbour.app());
        assert_eq!(harbour.sent(), [Vec::<String>::new()], "{case}");
    }

    // Asked for again, they are found again.
    let mut harbour = harbour();
    harbour.picker();
    harbour.app().use_earlier(false);
    harbour.app().use_earlier(true);
    harbour.find();
    assert_eq!(harbour.marks(), [BOTH, 0, 0]);
}

/// "Off" couldn't be written, for example because the disk was full.
#[test]
fn turned_off_it_is_off_when_the_memory_opens_again() {
    let mut harbour = harbour();
    let app = harbour.app();
    assert!(memory(app).close(LONG), "the file says that it is on");
    app.memory.send_examples(false);
    for _ in 0..2 {
        app.memory.state = MemoryState::Paused(MemoryError::Full);
        app.memory.try_again();
        remember_tests::settle(app);
        assert!(!memory(app).sends());
        assert_eq!(memory(app).len(), 2);
        assert!(memory(app).close(LONG));
    }
}

/// What another service saw stays there, also if it has the same address.
#[test]
fn a_row_marks_only_what_its_own_service_made() {
    let mut harbour = harbour();
    *harbour.key.lock().unwrap() = "sk-another".into();
    harbour.picker();
    assert_eq!(harbour.marks(), [0, 0, 0], "another key");

    // The row with a connection of its own. Its key is known once it was
    // used.
    let mut harbour = self::harbour();
    harbour.picker();
    assert_eq!(harbour.marks(), [BOTH, 0, 0]);
    harbour.pick(3);
    settle(harbour.app());
    assert_eq!(harbour.sent(), [Vec::<String>::new()]);
    harbour.picker();
    assert_eq!(harbour.marks(), [BOTH, 0, 0], "it didn't make them");
    let app = harbour.app();
    let run = app.actions.prepare_row(2, &app.cfg).unwrap().unwrap();
    let own = app.recipient_of(&run.cfg, &memory(app));
    assert!(matches!(own.key_mark, KeyMark::Known(_)));
    // Not "Delete all", after which a key has another mark.
    for (id, _) in memory(app).entries() {
        memory(app).delete(id);
    }
    put(app, made_by(&own));
    harbour.picker();
    assert_eq!(harbour.marks(), [0, 0, BOTH]);
    harbour.pick(3);
    settle(harbour.app());
    assert_eq!(harbour.sent()[0].len(), BOTH);
}

/// The next text of the picker has nothing of the one before.
#[test]
fn a_search_counts_only_for_its_text() {
    let mut harbour = harbour();
    harbour.open(&text());
    harbour.open("Morgen kommt der Maler und streicht den Flur.");
    harbour.find();
    assert_eq!(harbour.marks(), [0, 0, 0]);
    harbour.picker();
    assert_eq!(harbour.marks(), [BOTH, 0, 0]);
    harbour.open("Morgen kommt der Maler und streicht den Flur.");
    assert_eq!(harbour.marks(), [0, 0, 0]);
}

// ---------------------------------------------------------------------
// Sent
// ---------------------------------------------------------------------

type Change = fn(&mut Harbour);

/// A request that failed waits, and the user changes their mind.
#[test]
fn a_retry_sends_what_its_line_says() {
    let with_both = "https://api.anthropic.com, with 2 earlier corrections";
    let changes: [(&str, Change, usize); 7] = [
        ("nothing", |_| {}, BOTH),
        (
            "one is deleted",
            |h| {
                let memory = memory(h.app());
                drop(memory.delete(memory.entries()[0].0));
            },
            1,
        ),
        ("all are deleted", |h| memory(h.app()).delete_all(), 0),
        ("the switch", |h| memory(h.app()).set_sends(false), 0),
        ("the memory", |h| h.app().memory.turn_off(), 0),
        (
            "another key",
            |h| *h.key.lock().unwrap() = "sk-new".into(),
            0,
        ),
        (
            "another service",
            |h| {
                h.app().cfg.provider.base_url = "https://other.example".into();
            },
            0,
        ),
    ];
    for (case, change, left) in changes {
        let mut harbour = harbour();
        harbour.picker();
        harbour.then(&[Err(401)]);
        harbour.pick(1);
        settle(harbour.app());
        assert_eq!(harbour.sent()[0].len(), BOTH);
        assert!(harbour.retry_line().ends_with(with_both), "{case}");
        change(&mut harbour);
        let line = harbour.retry_line();
        match left {
            0 => assert!(!line.contains("correction"), "{case}: {line}"),
            1 => assert!(line.ends_with("with 1 earlier correction"), "{line}"),
            _ => assert!(line.ends_with(with_both), "{line}"),
        }
        harbour.retry();
        let sent = harbour.sent();
        assert_eq!(sent[0].len(), left, "{case}");
    }
}

/// A text has had all of its examples: Retry sends no more, and says so.
#[test]
fn a_retry_says_how_many_are_left() {
    for (before, left) in [(4, 2), (5, 1), (6, 0)] {
        let mut harbour = harbour();
        harbour.picker();
        harbour.then(&[Err(401)]);
        harbour.pick(1);
        settle(harbour.app());
        assert_eq!(harbour.sent()[0].len(), BOTH);
        let AppState::ShowingProblem { item, .. } = &harbour.f.app.app_state else {
            panic!("{}", harbour.f.app.app_state.label());
        };
        item.job.parts.count_examples(before);
        let line = harbour.retry_line();
        match left {
            0 => assert!(!line.contains("correction"), "{line}"),
            1 => assert!(line.ends_with("with 1 earlier correction"), "{line}"),
            n => assert!(
                line.ends_with(&format!("with {n} earlier corrections")),
                "{line}"
            ),
        }
        harbour.retry();
        assert_eq!(harbour.sent()[0].len(), left, "{before}");
    }
}

/// Between two parts of a long text.
#[test]
fn what_is_deleted_during_a_job_does_not_go_with_its_next_part() {
    let paragraph = "Am Abend sitzen alle zusammen und erzählen von früher. ".repeat(15);
    let long = |n| format!("{n}. {paragraph}{OTHER_BOAT}\n\n");
    let long: String = (1..=12).map(long).collect();
    type Change = fn(&Memory);
    let ways: [(&str, Change); 3] = [
        ("nothing", |_| {}),
        ("one", |memory| {
            for (id, _) in memory.entries() {
                memory.delete(id);
            }
        }),
        ("the switch", |memory| memory.set_sends(false)),
    ];
    for (case, change) in ways {
        let mut harbour = harbour();
        harbour.f.app.cfg.ui.confirm_size_threshold = usize::MAX;
        harbour.open(&long);
        harbour.find();
        assert_eq!(harbour.marks(), [1, 0, 0], "the ferry isn't in it");
        let memory = memory(harbour.app());
        let meanwhile = Box::new(move || change(&memory));
        *harbour.shared.meanwhile.lock().unwrap() = Some(meanwhile);
        harbour.pick(1);
        settle(harbour.app());
        let mut sent = std::mem::take(&mut *harbour.shared.sent.lock().unwrap());
        // A reply that looks wrong is asked for again, without examples.
        sent.dedup_by(|again, first| again.text == first.text);
        assert!(sent.len() > 2, "{case}");
        let boats = sent.iter().map(|sent| {
            assert!(sent.text.contains(OTHER_BOAT));
            let boats = sent.earlier.iter().filter(|(source, _)| source == BOAT);
            boats.count()
        });
        let boats: Vec<_> = boats.collect();
        let after = usize::from(case == "nothing");
        assert_eq!(boats[0], 1, "{case}");
        assert!(boats[1..].iter().all(|n| *n == after), "{case}: {boats:?}");
    }
}

/// Of a part that comes back copied, nobody gets to see the copy.
#[test]
fn a_repeated_example_is_never_delivered() {
    let copy = "The boat is in Kiel marina. The ferry has been at the wharf since yesterday.";
    let mut harbour = harbour();
    harbour.picker();
    harbour.then(&[Ok(copy), Ok(GOOD)]);
    harbour.pick(1);
    settle(harbour.app());
    let sent = harbour.sent();
    assert_eq!(sent.iter().map(Vec::len).collect::<Vec<_>>(), [BOTH, 0]);
    let writes = harbour.f.desktop.lock().unwrap().writes.clone();
    assert_eq!(writes, [GOOD]);

    let mut harbour = self::harbour();
    harbour.picker();
    harbour.then(&[Ok(copy), Err(401)]);
    harbour.pick(1);
    settle(harbour.app());
    assert_eq!(harbour.f.app.app_state.label(), "showing_problem");
    assert!(harbour.f.desktop.lock().unwrap().writes.is_empty());
    let AppState::ShowingProblem { item, .. } = &harbour.f.app.app_state else {
        unreachable!();
    };
    assert!(matches!(item.kind, HeldKind::Problem { .. }));
    assert!(!format!("{:?}", item.kind).contains("Kiel"));
}

/// The question before a long text says it, and what is deleted while it is
/// open doesn't go.
#[test]
fn the_size_question_says_what_goes_along() {
    let mut harbour = harbour();
    harbour.f.app.cfg.ui.confirm_size_threshold = 10;
    harbour.picker();
    harbour.pick(1);
    assert_eq!(harbour.f.app.app_state.label(), "confirming_size");
    let says = |harbour: &mut Harbour, what: &str| {
        harbour.labels().iter().any(|label| label.contains(what))
    };
    assert!(says(&mut harbour, "Also sends 2 earlier corrections."));
    let memory = memory(harbour.app());
    drop(memory.delete(memory.entries()[0].0));
    assert!(says(&mut harbour, "Also sends 1 earlier correction."));
    let ctx = harbour.ctx.clone();
    harbour
        .app()
        .apply_size_confirm(&ctx, SizeConfirmOutcome::Confirm);
    settle(harbour.app());
    assert_eq!(harbour.sent()[0].len(), 1);
}
