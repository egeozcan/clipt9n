//! `Shorter` and `More formal`: what is sent, that nothing is sent twice or
//! unasked, and that the text survives whatever happens to the request.

use std::time::{Duration, Instant};

use egui::{Key, Modifiers};

use super::action_tests::app_on_file;
use super::flow_tests::{blur, focus, frame, held_kinds, job, key_event, native_close, new_app};
use super::golden_tests::settle;
use super::held::{HeldKind, Job};
use super::review_tests::{all_texts, down, Review};
use super::translation::TranslationOutcome;
use super::{AppState, ClipApp};
use crate::error::TranslateError;
use crate::glossary::{Glossary, GlossaryEntry};
use crate::translator::{Action, Translated};
use crate::ui::held::HeldListOutcome;
use crate::ui::size_confirm::SizeConfirmOutcome;

/// The request that is under way.
pub(super) fn request(app: &ClipApp) -> &Job {
    let state = match &app.app_state {
        AppState::ConfirmingQuit {
            running: Some(running),
            ..
        } => running,
        state => state,
    };
    match state {
        AppState::Translating { job, .. } => job,
        other => panic!("nothing was sent: {}", other.label()),
    }
}

fn instruction(job: &Job) -> &str {
    match &job.action {
        Action::Custom { instruction } => instruction,
        other => panic!("{other:?}"),
    }
}

/// The service answers the request that is under way.
fn answer(app: &mut ClipApp, ctx: &egui::Context, result: Result<&str, TranslateError>) {
    let outcome = TranslationOutcome {
        result: result.map(Translated::from),
        gen: app.dispatch_gen,
        job: request(app).clone(),
        target: None,
    };
    app.handle_translation_done(outcome, ctx);
}

impl Review {
    pub(super) fn answer(&mut self, result: Result<&str, TranslateError>) {
        let ctx = self.ctx.clone();
        answer(&mut self.app, &ctx, result);
    }

    /// Some time goes by, so that another request isn't a double press, and
    /// letters work on a new text.
    fn wait(&mut self) {
        self.app.last_translation_at = None;
        self.pause(500);
    }

    fn banner(&mut self) -> Option<String> {
        let labels = self.labels();
        labels
            .into_iter()
            .find(|label| label.starts_with("Couldn't change"))
    }
}

/// A result with an edit: `Hello`, and `xHello` on screen.
fn edited() -> Review {
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    review.escape();
    review
}

fn unreachable() -> TranslateError {
    TranslateError::Timeout
}

// ---------------------------------------------------------------------
// What is sent, and what comes back
// ---------------------------------------------------------------------

/// The text on screen goes out, never the source; the answer is a new
/// version, and B goes back.
#[test]
fn the_text_on_screen_is_changed_and_can_be_brought_back() {
    let mut review = edited();
    review.letter('s');
    let sent = request(&review.app);
    assert_eq!(sent.source_text, "xHello");
    assert_eq!(instruction(sent), crate::actions::SHORTEN.1);
    assert_eq!(sent.overlay_label, "Shortening…");
    assert!(!instruction(sent).contains("Hallo"));
    assert!(!sent.cfg.glossary.enabled);

    review.answer(Ok("Hi"));
    review.frame(vec![]);
    assert_eq!(review.text(), "Hi");
    assert_eq!(review.all_texts(), ["Hello", "xHello", "Hi"]);
    assert_eq!(review.item().job.source_text, "Hallo");

    // What was changed, against the text before.
    assert!(!review.shows_changes(), "the new text is there to be read");
    review.pause(500);
    review.letter('c');
    let labels = review.labels();
    let spoken = "Mostly rewritten. “xHello” replaced with “Hi”";
    assert!(labels.iter().any(|label| label == spoken), "{labels:?}");

    review.letter('b');
    assert_eq!(review.text(), "xHello");
    review.letter('b');
    assert_eq!(review.text(), "Hi");

    review.wait();
    review.letter('f');
    let sent = request(&review.app);
    assert_eq!(sent.source_text, "Hi");
    assert_eq!(instruction(sent), crate::actions::MORE_FORMAL.1);
    review.answer(Ok("Good day"));
    review.frame(vec![]);
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), ["Good day"]);
}

/// It isn't an action that the user picked: the one that is offered next
/// time stays, and History has the source with the final text.
#[test]
fn a_refinement_is_no_action_of_its_own() {
    let mut review = Review::of("Hello");
    let store = review.keep_history();
    let last = review.app.state.clone();
    review.letter('s');
    review.answer(Ok("Hi"));
    review.frame(vec![]);
    assert_eq!(format!("{:?}", review.app.state), format!("{last:?}"));
    review.press(Key::Enter, "");

    let entries = review.history(&store);
    let [entry] = entries.as_slice() else {
        panic!("{} entries", entries.len());
    };
    assert_eq!(entry.source.as_deref().map(String::as_str), Some("Hallo"));
    assert_eq!(entry.result.as_deref().map(String::as_str), Some("Hi"));
    assert_eq!(entry.action, "translate");
}

/// Terms that the glossary asked for stay, if the text still has them.
#[test]
fn glossary_terms_are_kept() {
    let entry = |source: &str, target: &str| GlossaryEntry {
        source: source.into(),
        target: target.into(),
        languages: vec!["*".into()],
        note: None,
    };
    let glossary = Glossary::from_entries(vec![
        entry("Fall", "case"),
        entry("Frist", "due date"),
        entry("Akte", "file"),
        entry("Kunde", "client"),
        entry("Der", "he"),
    ]);
    let glossary = glossary.unwrap();
    let source = "Der Fall und die Frist und die Akte";
    // Switched off for the job, or since then.
    let kept = " Keep these terms: case, due date.";
    for (enabled, still, end) in [(true, true, kept), (false, true, ""), (true, false, "")] {
        let mut job = job(source, true);
        let mut cfg = crate::config::Config::default();
        cfg.glossary.enabled = enabled;
        job.cfg = std::sync::Arc::new(cfg);
        // The user changed "file". "he" is only a part of "the".
        let mut review = Review::of_job(job, "The Case and the due date and the folder");
        *review.app.glossary.write().unwrap() = glossary.clone();
        review.app.cfg.glossary.enabled = still;
        review.letter('s');
        let expected = format!("{}{end}", crate::actions::SHORTEN.1);
        assert_eq!(instruction(request(&review.app)), expected);
    }
}

// ---------------------------------------------------------------------
// Never twice, never unasked
// ---------------------------------------------------------------------

/// Held down, or pressed twice, also when the answer comes at once and also
/// where S is another key.
#[test]
fn one_press_sends_once() {
    for physical in [None, Some(Key::Semicolon)] {
        let mut review = Review::of("Hello");
        let before = review.app.dispatch_gen;
        let s = |repeat| {
            let mut events = down(Key::S, physical, Modifiers::NONE, "s");
            if let egui::Event::Key { repeat: r, .. } = &mut events[0] {
                *r = repeat;
            }
            events
        };
        review.frame(s(false));
        assert_eq!(review.app.dispatch_gen, before + 1);
        review.frame(s(true));
        review.answer(Ok("Hi"));
        // Even if the system doesn't mark the repeats.
        review.wait();
        for repeat in [true, false, true, false] {
            review.frame(s(repeat));
        }
        assert_eq!(review.app.dispatch_gen, before + 1, "{physical:?}");
        let mut release = key_event(Key::S, false, Modifiers::NONE);
        if let egui::Event::Key { physical_key, .. } = &mut release {
            *physical_key = physical;
        }
        review.frame(vec![release]);
        assert_eq!(review.text(), "Hi");

        // The second press of a double press comes after the answer.
        // Ahead of now, so that it is recent however slow the machine is.
        review.app.last_translation_at = Some(Instant::now() + Duration::from_secs(60));
        review.letter('s');
        assert_eq!(review.app.dispatch_gen, before + 1);
        assert_eq!(review.text(), "Hi");
        let labels = review.labels();
        assert!(
            labels
                .iter()
                .all(|label| label != super::translation::TOO_FAST),
            "nothing to complain about"
        );

        review.wait();
        review.letter('s');
        assert_eq!(review.app.dispatch_gen, before + 2, "meant this time");
    }
}

/// Enter on the button sends once; held, it doesn't copy the answer.
#[test]
fn a_held_enter_on_the_button_does_nothing_more() {
    let mut review = Review::of("Hello");
    let before = review.app.dispatch_gen;
    super::flow_tests::tab_to(&mut review.app, &review.ctx, "Shorter");
    review.frame(vec![key_event(Key::Enter, true, Modifiers::NONE)]);
    assert_eq!(review.app.dispatch_gen, before + 1);
    review.answer(Ok("Hi"));
    review.wait();
    for _ in 0..5 {
        review.frame(vec![key_event(Key::Enter, true, Modifiers::NONE)]);
    }
    assert_eq!(review.app.dispatch_gen, before + 1);
    assert!(review.copied().is_empty());
    review.frame(vec![key_event(Key::Enter, false, Modifiers::NONE)]);
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), ["Hi"]);
}

/// Letters go into the open editor; the button works, with what was typed.
#[test]
fn the_button_works_from_the_editor() {
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("sf");
    assert_eq!(review.text(), "sfHello");
    review.click("Shorter");
    assert_eq!(request(&review.app).source_text, "sfHello");
    review.escape();
    assert_eq!(review.all_texts(), ["Hello", "sfHello"]);
    assert!(!review.editing());
}

/// The usual question: nothing is sent before the answer, and no answer
/// loses the text.
#[test]
fn a_long_text_asks_first() {
    type Way = fn(&mut Review);
    let held: [(&str, Way); 2] = [
        ("another app", |r| {
            focus(&mut r.app, true);
            blur(&mut r.app);
        }),
        ("closing the window", |r| {
            let ctx = r.ctx.clone();
            native_close(&mut r.app, &ctx);
        }),
    ];
    let back: [(&str, Way); 2] = [("Esc", Review::escape), ("Cancel", |r| r.click("Cancel"))];
    let long = "word ".repeat(500);
    let asked = || {
        let mut review = Review::of(&long);
        review.letter('e');
        review.write("x");
        review.escape();
        let before = review.app.dispatch_gen;
        // A key held from the press answers nothing.
        for _ in 0..3 {
            review.frame(down(Key::S, None, Modifiers::NONE, "s"));
        }
        review.frame(vec![key_event(Key::S, false, Modifiers::NONE)]);
        let AppState::ConfirmingSize { .. } = review.app.app_state else {
            panic!("not asked: {}", review.app.app_state.label());
        };
        assert_eq!(review.app.dispatch_gen, before, "nothing was sent");
        review
    };
    let texts = [long.clone(), format!("x{long}")];

    for (way, run) in back {
        let mut review = asked();
        let labels = review.labels();
        let large = "Large text — 2,501 characters";
        assert!(labels.iter().any(|label| label == large), "{labels:?}");
        run(&mut review);
        assert_eq!(review.all_texts(), texts, "{way}");
        assert!(review.app.held.is_empty(), "{way}");
    }
    for (way, run) in held {
        let mut review = asked();
        run(&mut review);
        assert_eq!(held_kinds(&review.app), ["result"], "{way}");
        assert_eq!(all_texts(&review.app.held[0]), texts, "{way}");
    }
    let mut review = asked();
    review
        .app
        .apply_size_confirm(&review.ctx, SizeConfirmOutcome::Confirm);
    assert_eq!(request(&review.app).source_text, texts[1]);
}

/// The connection isn't the one that the result came from any more: both
/// are named before anything is sent, once.
#[test]
fn another_connection_is_asked_about_once() {
    let mut before = job("Hallo", true);
    before.origin = "https://old.example.com".into();
    before.connection.base_url = "https://old.example.com/v1".into();
    let mut review = Review::of_job(before, "Hello");
    review.letter('s');
    let labels = review.labels();
    let asks = "This result came from https://old.example.com/v1; Send sends it to";
    assert!(
        labels.iter().any(|label| label.contains(asks)),
        "{labels:?}"
    );
    review
        .app
        .apply_size_confirm(&review.ctx, SizeConfirmOutcome::Confirm);
    review.answer(Ok("Hi"));
    review.wait();
    review.frame(vec![]);
    review.letter('f');
    assert_eq!(request(&review.app).source_text, "Hi");
}

/// An action with a provider of its own: a change of its result goes there,
/// too, with that model and key, and never to the main one. What was saved
/// since then counts.
#[test]
fn an_action_keeps_its_own_provider() {
    const OWN: &str = r#"
[[action]]
id = "own"
name = "Tidy"
does = "instruction"
instruction = "Tidy up."
output = "review"
provider = "openai"
model = "small"

[[connection]]
type = "openai"
[connection.api_key]
source = "env"
env_var = "CLIPT9N_REFINE_KEY"
"#;
    std::env::set_var("CLIPT9N_REFINE_KEY", "sk-own");
    let mut f = app_on_file(OWN);
    let ctx = super::flow_tests::ctx();
    f.pick(1);
    settle(&mut f.app);
    for (letter, model) in [(Key::S, "small"), (Key::F, "large")] {
        if model != "small" {
            f.write(&OWN.replace("small", model));
        }
        f.app.last_translation_at = None;
        frame(&mut f.app, &ctx, vec![]);
        f.app.key_arming.let_pass(Duration::from_millis(500));
        let text = &letter.name().to_lowercase();
        frame(&mut f.app, &ctx, down(letter, None, Modifiers::NONE, text));
        assert_eq!(request(&f.app).cfg.provider.model, model);
        settle(&mut f.app);
        let sent = f.sent();
        let last = sent.last().unwrap();
        assert_eq!(
            (&*last.to, &*last.model, &*last.key),
            ("https://api.openai.com/v1", model, "sk-own")
        );
    }
    assert_eq!(f.sent().len(), 3);
}

/// Off, with the reason: the letters send nothing either.
#[test]
fn what_cannot_be_changed_is_not_sent() {
    let too_long = "字".repeat(1_501);
    let gone = |app: &mut ClipApp| {
        let AppState::ShowingResult { item, .. } = &mut app.app_state else {
            panic!("no Review");
        };
        item.job.action_id = "deleted".into();
        let mut cfg = crate::config::Config::default();
        cfg.provider.base_url = "https://old.example.com/v1".into();
        item.job.cfg = std::sync::Arc::new(cfg);
    };
    let fine = |_: &mut ClipApp| {};
    type Prepare<'a> = &'a dyn Fn(&mut ClipApp);
    let cases: [(&str, Prepare<'_>, &str); 3] = [
        (&too_long, &fine, "Too long to change in one step"),
        ("Hello", &gone, "was deleted"),
        (" \n", &fine, "There is no text"),
    ];
    for (text, prepare, why) in cases {
        let mut review = Review::of(text);
        prepare(&mut review.app);
        review.frame(vec![]);
        let before = review.app.dispatch_gen;
        for letter in ['s', 'f'] {
            review.letter(letter);
            review.pause(1_500);
        }
        assert_eq!(review.text(), text);
        assert_eq!(review.app.dispatch_gen, before, "{why}");
        let described = review.descriptions();
        assert!(
            described.iter().filter(|d| d.contains(why)).count() == 2,
            "{described:?}"
        );
    }
    let mut review = Review::of(&"字".repeat(1_500));
    review.letter('s');
    assert!(matches!(
        review.app.app_state,
        AppState::Translating { .. } | AppState::ConfirmingSize { .. }
    ));
}

/// Where the text goes is said before anything is pressed.
#[test]
fn the_destination_is_named_beforehand() {
    let mut review = Review::of("Hello");
    let described = review.descriptions();
    let where_to = "Sends this text to api.anthropic.com";
    assert_eq!(described.iter().filter(|d| *d == where_to).count(), 2);
    let labels = review.labels();
    assert!(labels.iter().any(|l| l == "Sends to api.anthropic.com"));
}

// ---------------------------------------------------------------------
// Whatever happens, the text is still there
// ---------------------------------------------------------------------

#[test]
fn cancel_brings_the_review_back_as_it_was() {
    type Way = fn(&mut Review);
    let ways: [(&str, Way); 3] = [
        ("Esc", Review::escape),
        ("Cancel", |r| r.click("Cancel")),
        ("the tray", |r| {
            let ctx = r.ctx.clone();
            r.app.dispatch_cancel_job(&ctx);
        }),
    ];
    for (way, cancel) in ways {
        let mut review = edited();
        if let AppState::ShowingResult { banner, .. } = &mut review.app.app_state {
            *banner = Some("a notice".into());
        }
        review.letter('s');
        cancel(&mut review);
        assert_eq!(review.all_texts(), ["Hello", "xHello"], "{way}");
        assert_eq!(review.text(), "xHello", "{way}");
        assert!(review.app.held.is_empty(), "{way}");
        assert!(review.labels().contains(&"a notice".to_string()), "{way}");
        assert!(review.copied().is_empty(), "{way}");
    }

    // With the window hidden, it is held.
    let mut review = edited();
    review.letter('s');
    review.app.hide_job(&review.ctx);
    let ctx = review.ctx.clone();
    review.app.dispatch_cancel_job(&ctx);
    assert_eq!(all_texts(&review.app.held[0]), ["Hello", "xHello"]);
    assert!(matches!(review.app.app_state, AppState::Idle));
}

#[test]
fn a_failure_leaves_the_text_and_says_why() {
    let provider = |status| TranslateError::Provider {
        status,
        message: "xHello was refused".into(),
    };
    for (error, why) in [
        (unreachable(), "the connection to api.anthropic.com failed"),
        (
            TranslateError::NoReply { seconds: 30 },
            "api.anthropic.com sent nothing for 30 s",
        ),
        (provider(503), "api.anthropic.com had a server error (503)"),
        (provider(401), "api.anthropic.com rejected the API key"),
        (provider(404), "model or endpoint not found"),
        (provider(429), "rate limited or out of credits"),
        (provider(400), "the provider rejected the request (400)"),
        (
            TranslateError::EmptyReply,
            "the model returned an empty reply",
        ),
    ] {
        let mut review = edited();
        review.letter('s');
        review.answer(Err(error));
        review.frame(vec![]);
        let expected = format!("Couldn't change the text: {why}. Your text is unchanged.");
        assert_eq!(review.banner(), Some(expected));
        assert_eq!(review.all_texts(), ["Hello", "xHello"]);
        assert_eq!(review.text(), "xHello");

        // It is about that attempt: gone when the user goes on, or when it
        // is closed, which changes nothing else.
        let failed = review.item().clone();
        review.click("Close message");
        assert_eq!(review.banner(), None);
        assert_eq!(review.text(), "xHello");
        review.app.show_item(failed, None);
        review.frame(vec![]);
        assert!(review.banner().is_some());
        review.pause(500);
        review.letter('b');
        assert_eq!(review.banner(), None);
        review.press(Key::Enter, "");
        assert_eq!(review.copied(), ["Hello"]);
    }
}

/// The user went to another app meanwhile: the answer waits as held work.
#[test]
fn an_answer_to_a_hidden_window_is_held() {
    for (result, texts, shown) in [
        (Ok("Hi"), vec!["Hello", "xHello", "Hi"], "Hi"),
        (Err(unreachable()), vec!["Hello", "xHello"], "xHello"),
    ] {
        let failed = result.is_err();
        let mut review = edited();
        let id = review.item().id;
        review.letter('s');
        focus(&mut review.app, true);
        blur(&mut review.app);
        assert!(matches!(
            review.app.app_state,
            AppState::Translating { visible: false, .. }
        ));
        review.answer(result);
        assert!(matches!(review.app.app_state, AppState::Idle));
        let [item] = review.app.held.as_slice() else {
            panic!("held: {:?}", held_kinds(&review.app));
        };
        assert_eq!(
            (item.id, all_texts(item)),
            (id, texts.iter().map(|t| t.to_string()).collect())
        );
        assert_eq!(item.text(), Some(shown));
        assert!(review.copied().is_empty());

        review.app.open_held_list(false);
        review
            .app
            .apply_held_list_outcome(&review.ctx, HeldListOutcome::Show(id));
        review.frame(vec![]);
        assert_eq!(review.banner().is_some(), failed);
    }
}

/// While the request is under way, nothing replaces it or quits.
#[test]
fn nothing_takes_the_text_away_while_it_is_sent() {
    type Way = fn(&mut ClipApp, &egui::Context);
    let ways: [(&str, Way); 4] = [
        ("Quit", |app, ctx| app.request_quit(ctx)),
        ("History", |app, ctx| app.summon_history(ctx)),
        ("held work", |app, ctx| app.dispatch_open_held(ctx)),
        ("closing the window", |app, ctx| native_close(app, ctx)),
    ];
    for (way, run) in ways {
        let mut review = edited();
        review.letter('s');
        let ctx = review.ctx.clone();
        run(&mut review.app, &ctx);
        assert!(!review.app.quitting, "{way}");
        if let AppState::ConfirmingQuit { model, .. } = &review.app.app_state {
            let question = "Quit, stop Shorter and discard 1 held result or failed request?";
            assert_eq!(model.body, question);
        }
        review.answer(Ok("Hi"));
        let texts = match &review.app.app_state {
            AppState::ShowingResult { item, .. } => all_texts(item),
            _ => all_texts(&review.app.held[0]),
        };
        assert_eq!(texts, ["Hello", "xHello", "Hi"], "{way}");
    }
}

/// The clipboard changed while the first request ran. That is still so
/// after a refinement; a copy that failed isn't.
#[test]
fn only_a_notice_that_still_holds_stays() {
    use crate::ui::result::{CLIPBOARD_CHANGED, COPY_FAILED};
    for (notice, stays) in [(CLIPBOARD_CHANGED, true), (COPY_FAILED, false)] {
        let mut review = Review::of("Hello");
        if let AppState::ShowingResult { banner, .. } = &mut review.app.app_state {
            *banner = Some(notice.into());
        }
        review.letter('s');
        review.answer(Ok("Hi"));
        let labels = review.labels();
        assert_eq!(labels.iter().any(|label| label == notice), stays);
    }

    // A failed copy after a failed refinement: the last thing counts.
    let mut review = Review::of("Hello");
    review.letter('s');
    review.answer(Err(unreachable()));
    review.frame(vec![]);
    review.desktop.lock().unwrap().fail_writes = true;
    review.press(Key::Enter, "");
    assert_eq!(review.banner(), None);
    assert!(review.labels().iter().any(|label| label == COPY_FAILED));
}

/// What was finished of a long text says nothing about this request: its
/// progress window would begin at the end.
#[test]
fn a_refinement_counts_its_own_parts() {
    let mut review = Review::of("Hello");
    let first = std::sync::Arc::clone(&review.item().job.parts);
    review.letter('s');
    assert!(!std::sync::Arc::ptr_eq(&first, &request(&review.app).parts));
    review.answer(Ok("Hi"));
    assert!(std::sync::Arc::ptr_eq(&first, &review.item().job.parts));
}

/// A held Problem is retried as before: it never becomes a version.
#[test]
fn a_retried_problem_is_no_refinement() {
    let (_dir, mut app, _) = new_app();
    let ctx = super::flow_tests::ctx();
    super::flow_tests::translating(&mut app, job("Hallo", true), true);
    answer(&mut app, &ctx, Err(unreachable()));
    app.apply_problem_outcome(&ctx, crate::ui::held::ProblemOutcome::Retry);
    answer(&mut app, &ctx, Ok("Hello"));
    let AppState::ShowingResult { item, .. } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    let HeldKind::Result { draft, .. } = &item.kind else {
        panic!("not a result");
    };
    assert!(draft.newer.is_empty());
}
