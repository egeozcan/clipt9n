//! The memory in Review and in the picker: what is stored, only with a tick
//! on screen, and what a saved translation does.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Key, Modifiers};

use super::action_tests::{app_on_file, app_with, Fixture};
use super::channels::HotkeyAction;
use super::flow_tests::{blur, finish, frame, held_kinds, job, key_event, new_app, translating};
use super::held::{HeldKind, Job};
use super::memory::{AppMemory, MemoryState};
use super::refine_tests::request;
use super::remember::{Maker, Saved};
use super::review_tests::Review;
use super::{AppState, ClipApp};
use crate::checks::{Finding, Issue};
use crate::error::TranslateError;
use crate::memory::examples::{confirmed, corrected};
use crate::memory::store_tests::{Keys, LONG};
use crate::memory::{Entry, KeyMark, Kind, Memory};
use crate::translator::Translated;
use crate::ui::held::HeldListOutcome;
use crate::ui::result::ResultOutcome;

const LETTER: &str = "Der Vertrag beginnt im Mai. Bitte senden Sie die Unterlagen.";
const OFFERED: &str = "The contract starts in May. Please send the documents.";
const TICK: &str = "Remember this translation";
const ASKS: &str = "Remember the texts you copy here?";

// ---------------------------------------------------------------------
// Set-up
// ---------------------------------------------------------------------

/// A memory of its own for `app`, turned off.
pub(super) fn give_memory(app: &mut ClipApp) -> Arc<Keys> {
    let keys = Keys::beside(&app.cfg_path.with_file_name("memory.db"));
    app.memory = AppMemory::new(&app.cfg_path, Arc::clone(&keys) as _, &app.repaint_ctx);
    keys
}

pub(super) fn settle(app: &mut ClipApp) {
    let start = Instant::now();
    while matches!(app.memory.state, MemoryState::Opening) {
        assert!(start.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(2));
        app.drain_memory();
    }
}

pub(super) fn turn_on(app: &mut ClipApp) {
    app.memory.turn_on();
    settle(app);
}

pub(super) fn memory(app: &ClipApp) -> Arc<Memory> {
    Arc::clone(app.memory.get().expect("the memory is on").0)
}

/// What is stored, the oldest first, once the last copy is learned.
pub(super) fn stored(app: &mut ClipApp) -> Vec<Arc<Entry>> {
    app.finish_learning();
    let entries = memory(app).entries().into_iter().rev();
    entries.map(|(_, entry)| entry).collect()
}

fn texts(app: &mut ClipApp) -> Vec<(String, bool)> {
    let entries = stored(app).into_iter();
    entries.map(|e| (e.target.clone(), e.corrected)).collect()
}

/// Store `entries` as if they were copied now.
pub(super) fn put(app: &ClipApp, mut entries: Vec<Entry>) {
    let now = super::memory::now();
    for entry in &mut entries {
        (entry.created, entry.used) = (now, now);
    }
    let memory = memory(app);
    memory.remember(entries, false, now, memory.deletions());
}

pub(super) fn made(source: &str) -> Job {
    let job = job(source, true);
    let maker = Maker {
        connection: job.connection.clone(),
        template: "built-in".into(),
        provider: None,
        before: None,
    };
    Job {
        maker: Some(maker),
        ..job
    }
}

/// Review of [`OFFERED`] with the memory on.
fn review() -> Review {
    review_of(OFFERED)
}

fn review_of(result: &str) -> Review {
    let mut review = off(result);
    turn_on(&mut review.app);
    review.pause(500);
    review
}

/// The same with the memory off.
fn off(result: &str) -> Review {
    let mut review = Review::of_job(made(LETTER), result);
    give_memory(&mut review.app);
    review.frame(vec![]);
    review
}

/// The user writes "agreement" for "contract".
fn correct(review: &mut Review) {
    review.letter('e');
    replace(review, "contract", "agreement");
}

/// As if the user had typed it into the open editor.
fn replace(review: &mut Review, old: &str, new: &str) {
    let text = review.text().replace(old, new);
    let now = review.app.key_arming.now();
    let AppState::ShowingResult { item, .. } = &mut review.app.app_state else {
        panic!("Review is gone");
    };
    item.edit(&text, now);
    review.pause(500);
}

pub(super) fn has(review: &mut Review, label: &str) -> bool {
    review.labels().iter().any(|shown| shown == label)
}

fn copy_held(review: &mut Review) {
    let id = review.app.held[0].id;
    let ctx = review.ctx.clone();
    review.app.open_held_list(false);
    review
        .app
        .apply_held_list_outcome(&ctx, HeldListOutcome::Copy(id));
}

// ---------------------------------------------------------------------
// What is stored
// ---------------------------------------------------------------------

/// Clipboard, History and memory have the same text.
#[test]
fn an_edited_translation_is_remembered_as_it_was_copied() {
    let mut review = review();
    let history = review.keep_history();
    correct(&mut review);
    review.command_enter();

    let text = OFFERED.replace("contract", "agreement");
    assert_eq!(review.copied(), std::slice::from_ref(&text));
    let row = review.history(&history).remove(0);
    assert_eq!(row.result.as_deref(), Some(&text));
    let stored = stored(&mut review.app);
    let [whole, sentence] = stored.as_slice() else {
        panic!("{stored:?}");
    };
    assert_eq!(
        (whole.source.as_str(), whole.target.as_str()),
        (LETTER, &*text)
    );
    assert_eq!((whole.kind, whole.corrected), (Kind::Whole, true));
    assert_eq!((&*whole.code, &*whole.label), ("en", "English"));
    assert_eq!(whole.template, "built-in");
    assert_eq!(sentence.kind, Kind::Sentence);
    assert_eq!(sentence.source, "Der Vertrag beginnt im Mai.");
    assert_eq!(sentence.target, "The agreement starts in May.");
    let replaced = [("contract".to_string(), "agreement".to_string())];
    assert_eq!(sentence.replaced, replaced);
    assert!(sentence.from.is_some());
}

#[test]
fn an_unchanged_copy_only_confirms_the_whole_text() {
    let mut review = review();
    assert!(has(&mut review, TICK));
    review.press(Key::Enter, "");
    assert_eq!(texts(&mut review.app), [(OFFERED.to_string(), false)]);
}

/// The user sees nothing about it, and nothing is stored.
#[test]
fn some_texts_have_no_tick() {
    type Step = fn(&mut Review);
    let cases: [(&str, Step); 4] = [
        ("refined", |r| {
            r.letter('s');
            r.answer(Ok("The contract starts in May. Send the documents."));
            r.pause(500);
        }),
        ("refined, then edited", |r| {
            r.letter('s');
            r.answer(Ok("The contract starts in May. Send the documents."));
            r.pause(500);
            correct(r);
        }),
        ("a warning", |r| {
            let AppState::ShowingResult { item, .. } = &mut r.app.app_state else {
                panic!();
            };
            let HeldKind::Result { findings, .. } = &mut item.kind else {
                panic!();
            };
            let issue = Issue::Term {
                source: "Vertrag".into(),
                target: "deed".into(),
            };
            findings.push(Finding { issue, near: None });
            r.pause(500);
        }),
        ("emptied", |r| {
            r.letter('e');
            let text = r.text().to_string();
            replace(r, &text, "");
        }),
    ];
    for (case, step) in cases {
        let mut review = review();
        review.app.last_translation_at = None;
        step(&mut review);
        assert!(!has(&mut review, TICK), "{case}");
        review.command_enter();
        review.press(Key::Enter, "");
        assert!(stored(&mut review.app).is_empty(), "{case}");
    }
}

/// The version from the service can be copied after a refinement, too.
#[test]
fn going_back_from_a_refinement_brings_the_tick_back() {
    let mut review = review();
    review.app.last_translation_at = None;
    review.letter('s');
    review.answer(Ok("The contract starts in May."));
    review.pause(500);
    assert!(!has(&mut review, TICK));
    review.letter('b');
    assert!(has(&mut review, TICK));
    review.pause(500);
    review.press(Key::Enter, "");
    assert_eq!(texts(&mut review.app), [(OFFERED.to_string(), false)]);
}

#[test]
fn a_password_is_never_remembered_and_the_user_is_told() {
    let secret = "Das Passwort ist Tulpe!77.";
    let mut review = Review::of_job(made(secret), "The password is Tulpe!77.");
    give_memory(&mut review.app);
    turn_on(&mut review.app);
    review.pause(500);
    let says = "Not remembered: may contain a password or key";
    assert!(has(&mut review, says));
    assert!(!has(&mut review, TICK));
    review.press(Key::Enter, "");
    assert_eq!(review.copied().len(), 1);
    assert!(stored(&mut review.app).is_empty());
}

/// It counts for this text only.
#[test]
fn an_unticked_text_is_not_remembered() {
    let mut review = review();
    review.click(TICK);
    review.pause(500);
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), [OFFERED]);
    assert!(stored(&mut review.app).is_empty());

    translating(&mut review.app, made("Guten Morgen, Tom."), true);
    finish(&mut review.app, Ok("Good morning, Tom.".into()));
    review.pause(500);
    review.press(Key::Enter, "");
    assert_eq!(stored(&mut review.app).len(), 1);
}

/// The key of the tick itself: Space, and Enter copies.
#[test]
fn the_tick_works_by_keyboard() {
    let mut review = review();
    super::flow_tests::tab_to(&mut review.app, &review.ctx.clone(), TICK);
    review.press(Key::Space, "");
    let AppState::ShowingResult { item, .. } = &review.app.app_state else {
        panic!("Review is gone");
    };
    assert!(matches!(&item.kind, HeldKind::Result { draft, .. } if draft.unticked));
}

/// In a window without room for the tick, nothing is stored either.
#[test]
fn without_room_for_the_tick_nothing_is_stored() {
    let (mut with, mut without) = (0, 0);
    for height in (200..=420).step_by(20) {
        let mut review = review();
        let size = egui::vec2(416.0, height as f32);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
        let ctx = review.ctx.clone();
        for _ in 0..3 {
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            review.app.preprocess_input(&mut input);
            let mut output = ctx.run_ui(input, |ui| review.app.render(ui));
            output.textures_delta.clear();
        }
        let seen = crate::ui::result::memory_seen(&ctx).tick;
        review.app.apply_result_outcome(&ctx, ResultOutcome::Copy);
        let stored = stored(&mut review.app).len();
        assert_eq!(stored, usize::from(seen), "{height}");
        *(if seen { &mut with } else { &mut without }) += 1;
    }
    assert!(with > 0 && without > 0, "{with}, {without}");
}

// ---------------------------------------------------------------------
// Held work
// ---------------------------------------------------------------------

#[test]
fn a_text_from_the_held_list_is_remembered_if_its_tick_was_seen() {
    let mut review = review();
    correct(&mut review);
    review.escape();
    review.escape();
    assert_eq!(held_kinds(&review.app), ["result"]);
    copy_held(&mut review);
    assert_eq!(review.copied(), [OFFERED.replace("contract", "agreement")]);
    assert_eq!(stored(&mut review.app).len(), 2);

    // Nobody has seen this one.
    let mut review = Review::of("Hello");
    give_memory(&mut review.app);
    turn_on(&mut review.app);
    let ctx = review.ctx.clone();
    review.app.dismiss_to_idle(&ctx);
    translating(&mut review.app, made(LETTER), false);
    finish(&mut review.app, Ok(OFFERED.into()));
    copy_held(&mut review);
    assert_eq!(review.copied(), [OFFERED]);
    assert!(stored(&mut review.app).is_empty());
}

/// A result with a warning isn't remembered, until the user has solved what
/// it is about.
#[test]
fn a_solved_warning_is_no_reason_to_forget_the_correction() {
    let source = "Der Vertrag beginnt am 14. Mai. Bitte senden Sie die Unterlagen.";
    let right = "The contract starts on 14 May. Please send the documents.";
    let wrong = right.replace("14 ", "");
    let open = || {
        let reply = Translated {
            text: wrong.clone(),
            findings: vec![Finding {
                issue: Issue::Number("14".into()),
                near: None,
            }],
            ..Translated::default()
        };
        let mut review = Review::of_reply(made(source), reply);
        give_memory(&mut review.app);
        turn_on(&mut review.app);
        review.pause(500);
        assert!(!has(&mut review, TICK), "it is still open");
        review.letter('e');
        review
    };
    let mut solved = open();
    replace(&mut solved, "on May", "on 14 May");
    assert!(has(&mut solved, TICK));
    solved.pause(500);
    solved.command_enter();
    assert_eq!(solved.copied(), [right]);
    let whole = &stored(&mut solved.app)[0];
    assert_eq!((&whole.target[..], whole.corrected), (right, true));

    // Something else was changed.
    let mut unsolved = open();
    replace(&mut unsolved, "documents", "papers");
    assert!(!has(&mut unsolved, TICK));
    unsolved.command_enter();
    // Nor if it is taken back and copied before it is checked again.
    let mut taken_back = open();
    replace(&mut taken_back, "on May", "on 14 May");
    assert!(has(&mut taken_back, TICK));
    let now = taken_back.app.key_arming.now();
    let AppState::ShowingResult { item, .. } = &mut taken_back.app.app_state else {
        panic!("Review is gone");
    };
    item.edit(&wrong, now);
    taken_back.command_enter();
    for mut review in [unsolved, taken_back] {
        assert_eq!(review.copied().len(), 1);
        assert!(stored(&mut review.app).is_empty());
    }
}

/// The memory has the words only, whatever the text is copied with.
#[test]
fn nothing_of_the_formatting_is_remembered() {
    let html = "<p>Der <b>Vertrag</b> beginnt im Mai. Bitte senden Sie die Unterlagen.</p>";
    let reply = "The <b>contract</b> starts in May. Please send the documents.";
    for corrects in [false, true] {
        let mut job = made(LETTER);
        job.markup = crate::markup::parse(html, LETTER).map(Arc::new);
        assert!(job.markup.is_some());
        let mut review = Review::of_reply(
            job,
            Translated {
                text: OFFERED.into(),
                html: Some(reply.into()),
                ..Translated::default()
            },
        );
        give_memory(&mut review.app);
        turn_on(&mut review.app);
        review.pause(500);
        if corrects {
            correct(&mut review);
        }
        review.command_enter();
        let copied = match corrects {
            true => OFFERED.replace("contract", "agreement"),
            false => OFFERED.into(),
        };
        let on_clipboard = review.desktop.lock().unwrap().html.clone();
        assert_eq!(on_clipboard.as_deref(), (!corrects).then_some(reply));
        let entries = stored(&mut review.app);
        assert_eq!(entries.len(), 1 + usize::from(corrects));
        assert_eq!(
            (&entries[0].source, &entries[0].target),
            (&LETTER.into(), &copied)
        );
        let all = format!(
            "{:?}",
            entries
                .iter()
                .map(|e| (&e.source, &e.target))
                .collect::<Vec<_>>()
        );
        assert!(!all.contains(['<', '>']), "{all}");

        // What is copied from there has none.
        let ctx = review.ctx.clone();
        review.desktop.lock().unwrap().external_copy(LETTER);
        review.app.on_hotkey(&ctx, HotkeyAction::Prompt);
        let row = review
            .app
            .prompt_model
            .actions
            .iter()
            .position(|row| row.saved);
        review
            .app
            .dispatch(&ctx, row.expect("a saved row") as u8 + 1);
        assert_eq!(review.copied().last(), Some(&copied));
        assert_eq!(review.desktop.lock().unwrap().html, None);
    }
}

/// The user sees why there is no tick.
#[test]
fn what_belongs_to_a_person_is_never_remembered_and_the_user_is_told() {
    let says = "Not remembered: may contain an email address, phone or account number";
    for private in [
        "DE89 3704 0044 0532 0130 00",
        "030 1234567",
        "tom@example.com",
    ] {
        let source = format!("Bitte notieren Sie {private}.");
        let result = format!("Please write down {private}.");
        let mut review = Review::of_job(made(&source), &result);
        give_memory(&mut review.app);
        review.frame(vec![]);
        assert!(!has(&mut review, says), "the memory is off");
        turn_on(&mut review.app);
        review.pause(500);
        assert!(has(&mut review, says), "{private}");
        assert!(!has(&mut review, TICK));
        review.press(Key::Enter, "");
        assert_eq!(review.copied().len(), 1);
        assert!(stored(&mut review.app).is_empty());
    }
}

/// The user corrected a saved text and had it translated again. The answer
/// came while the window was gone, so nobody saw it.
#[test]
fn a_translation_that_nobody_saw_is_not_remembered() {
    let mut review = review_of_saved();
    let ctx = review.ctx.clone();
    correct(&mut review);
    assert!(has(&mut review, TICK));
    review.app.last_translation_at = None;
    review.click("Translate again");
    blur(&mut review.app);
    let AppState::Translating { gen, job, .. } = &review.app.app_state else {
        panic!("nothing was sent");
    };
    let outcome = super::translation::TranslationOutcome {
        result: Ok("The lease begins in May.".into()),
        gen: *gen,
        job: job.clone(),
        target: None,
    };
    review.app.handle_translation_done(outcome, &ctx);
    copy_held(&mut review);
    assert_eq!(review.copied(), ["The lease begins in May."]);
    assert_eq!(texts(&mut review.app), [(OFFERED.to_string(), false)]);
}

/// The click on the tick, and the window is gone before the next frame.
#[test]
fn unticked_at_the_last_moment_it_is_not_remembered() {
    let mut review = review();
    review.click(TICK);
    blur(&mut review.app);
    copy_held(&mut review);
    assert_eq!(review.copied(), [OFFERED]);
    assert!(stored(&mut review.app).is_empty());
}

#[test]
fn ticked_at_the_last_moment_it_is_remembered() {
    let mut review = review();
    review.click(TICK);
    review.pause(500);
    review.click(TICK);
    blur(&mut review.app);
    copy_held(&mut review);
    assert_eq!(texts(&mut review.app), [(OFFERED.to_string(), false)]);
}

/// Nobody has seen the tick when they press Enter in the very frame that
/// brings it: when the text appears, when the memory opens, and when the
/// text comes back. Nor right after that.
#[test]
fn enter_that_comes_with_the_tick_only_copies() {
    for (wait, is_stored) in [(None, false), (Some(100), false), (Some(400), true)] {
        let mut new = review();
        translating(&mut new.app, made(LETTER), true);
        finish(&mut new.app, Ok(OFFERED.into()));
        let mut off = off(OFFERED);
        off.pause(500);
        turn_on(&mut off.app);
        let mut back = review();
        back.pause(500);
        blur(&mut back.app);
        let item = back.app.held.pop().expect("it waits");
        back.app.show_item(item, None);
        for (case, mut review) in [("new", new), ("off", off), ("back", back)] {
            review.app.key_arming.let_pass(Duration::from_millis(1000));
            if let Some(wait) = wait {
                review.pause(wait);
            }
            review.press(Key::Enter, "");
            assert_eq!(review.copied(), [OFFERED], "{case}, {wait:?}");
            let is_there = !stored(&mut review.app).is_empty();
            assert_eq!(is_there, is_stored, "{case}, {wait:?}");
        }
    }
}

/// Also without a key: the window asks for a frame when the time is over.
#[test]
fn a_tick_that_was_there_long_enough_counts_when_the_window_is_gone() {
    for (wait, is_stored) in [(200, false), (300, true)] {
        let mut review = review();
        translating(&mut review.app, made(LETTER), true);
        finish(&mut review.app, Ok(OFFERED.into()));
        review.pause(wait);
        review.frame(vec![]);
        blur(&mut review.app);
        copy_held(&mut review);
        assert_eq!(review.copied(), [OFFERED]);
        assert_eq!(!stored(&mut review.app).is_empty(), is_stored, "{wait}");
    }
}

/// "Dear Tom" was right on that day only, whatever else was changed.
#[test]
fn a_changed_name_is_never_copied_without_review() {
    let source = "Liebe Anna,\nbitte senden Sie die Unterlagen.";
    let offered = "Dear Anna,\nplease send the documents.";
    for (copied, opens) in [
        ("Dear Anna,\nplease send the papers.", false),
        ("Dear Maria,\nplease send the papers.", true),
        ("Dear Maria,\nplease send the documents.", true),
    ] {
        let mut review = Review::of_job(made(source), offered);
        give_memory(&mut review.app);
        turn_on(&mut review.app);
        review.pause(500);
        review.letter('e');
        replace(&mut review, offered, copied);
        review.command_enter();
        assert!(stored(&mut review.app).len() > usize::from(!opens));

        let ctx = review.ctx.clone();
        review.desktop.lock().unwrap().external_copy(source);
        review.app.on_hotkey(&ctx, HotkeyAction::Prompt);
        let rows = &review.app.prompt_model.actions;
        let row = rows.iter().position(|row| row.saved).expect("a saved row");
        assert_eq!(rows[row].review, opens, "{copied}");
        review.app.dispatch(&ctx, row as u8 + 1);
        let state = review.app.app_state.label();
        assert_eq!(state == "showing_result", opens, "{copied}: {state}");
    }
}

/// Work on the memory that lasts until the sender is dropped.
fn hold(app: &mut ClipApp) -> std::sync::mpsc::Sender<()> {
    let (gate, wait) = std::sync::mpsc::channel::<()>();
    app.learning = Some(std::thread::spawn(move || wait.recv().unwrap_or(())));
    gate
}

/// Whoever waits for the last copy, as when the app quits, has them all.
#[test]
fn quick_copies_are_learned_one_after_the_other() {
    let mut review = review();
    let gate = hold(&mut review.app);
    review.press(Key::Enter, "");
    for (source, result) in [
        ("Guten Tag, Herr Meier.", "Good day, Mr Meier."),
        (LETTER, "The lease starts in May."),
    ] {
        translating(&mut review.app, made(source), true);
        finish(&mut review.app, Ok(result.into()));
        review.pause(500);
        review.pause(500);
        review.press(Key::Enter, "");
    }
    assert_eq!(review.copied().len(), 3);
    assert_eq!(memory(&review.app).len(), 0);
    drop(gate);
    let of_both = [
        ("Good day, Mr Meier.".to_string(), false),
        ("The lease starts in May.".to_string(), false),
    ];
    assert_eq!(texts(&mut review.app), of_both, "the last one counts");
}

/// What the user deletes doesn't come back with a text that waited. Seen
/// again with its tick, that text counts again.
#[test]
fn deleting_and_turning_off_count_for_waiting_work() {
    type Step = fn(&mut Review);
    let cases: [(&str, Step); 3] = [
        ("one entry deleted", |r| {
            let memory = memory(&r.app);
            let (id, _) = memory.entries()[0].clone();
            memory.delete(id);
        }),
        ("everything deleted", |r| memory(&r.app).delete_all()),
        ("turned off and on", |r| {
            memory(&r.app).turn_off();
            let start = Instant::now();
            while !matches!(r.app.memory.state, MemoryState::Off { .. }) {
                assert!(start.elapsed() < LONG);
                std::thread::sleep(Duration::from_millis(2));
                r.app.drain_memory();
            }
            turn_on(&mut r.app);
        }),
    ];
    for (case, step) in cases {
        for looks_again in [false, true] {
            let mut review = review();
            put(&review.app, vec![confirmed("Guten Tag.", "Good day.")]);
            review.frame(vec![]);
            review.escape();
            step(&mut review);
            let before = stored(&mut review.app).len();
            if looks_again {
                let item = review.app.held.remove(0);
                review.app.show_item(item, None);
                review.pause(500);
                review.press(Key::Enter, "");
            } else {
                copy_held(&mut review);
            }
            assert_eq!(review.copied(), [OFFERED], "{case}");
            let now = stored(&mut review.app).len();
            assert_eq!(now - before, usize::from(looks_again), "{case}");
        }
    }
}

// ---------------------------------------------------------------------
// The question
// ---------------------------------------------------------------------

#[test]
fn the_question_comes_after_a_correction_and_only_then() {
    let mut review = off(OFFERED);
    review.pause(500);
    assert!(!has(&mut review, ASKS));
    correct(&mut review);
    assert!(has(&mut review, ASKS));
    assert!(!has(&mut review, TICK));

    let settings: [fn(&mut ClipApp); 3] = [
        |app| app.cfg.history.enabled = false,
        |app| app.cfg.history.store_text = false,
        |app| app.state.memory_question = 3,
    ];
    for set in settings {
        let mut review = off(OFFERED);
        set(&mut review.app);
        correct(&mut review);
        assert!(!has(&mut review, ASKS));
    }
}

/// Nothing was stored when it was asked, and Enter still copies.
#[test]
fn ignored_three_times_it_is_never_asked_again() {
    let mut review = off(OFFERED);
    for n in 1..=3_u8 {
        correct(&mut review);
        assert!(has(&mut review, ASKS), "{n}");
        review.escape();
        review.press(Key::Enter, "");
        assert_eq!(review.copied().len(), usize::from(n));
        assert_eq!(review.app.state.memory_question, n);
        translating(&mut review.app, made(LETTER), true);
        finish(&mut review.app, Ok(OFFERED.into()));
        review.pause(500);
    }
    correct(&mut review);
    assert!(!has(&mut review, ASKS));
    let state = crate::state::State::load(&review.app.state_path);
    assert_eq!(state.memory_question, 3, "also after a restart");
    assert!(!review.app.cfg_path.with_file_name("memory.db").exists());
}

/// Enter in the question is its safe answer, and blur doesn't take it away.
#[test]
fn the_question_can_be_answered_by_keyboard() {
    let mut review = off(OFFERED);
    correct(&mut review);
    review.escape();
    review.click("How it works…");
    assert!(has(&mut review, "Not now"));
    blur(&mut review.app);
    assert!(review.item().asks());
    review.letter('e');
    assert!(!review.editing(), "letters do nothing");
    read_question(&mut review);
    review.press(Key::Enter, "");
    assert!(review.copied().is_empty(), "it answered the question");
    assert!(!has(&mut review, "Not now"));
    assert!(!has(&mut review, ASKS));
    assert_eq!(review.app.state.memory_question, 3);
    assert!(matches!(
        review.app.memory.state,
        MemoryState::Off { stored: 0 }
    ));
    review.press(Key::Enter, "");
    assert_eq!(review.copied().len(), 1);
}

/// A frame half a second later: the user has read the question.
fn read_question(review: &mut Review) {
    review.frame(vec![]);
    let mut input = egui::RawInput {
        time: Some(review.ctx.input(|i| i.time) + 0.6),
        ..egui::RawInput::default()
    };
    review.app.preprocess_input(&mut input);
    let mut output = review.ctx.run_ui(input, |ui| review.app.render(ui));
    output.textures_delta.clear();
}

/// It may come again with the next correction, three times in all.
#[test]
fn closing_the_question_is_no_answer() {
    let mut review = off(OFFERED);
    correct(&mut review);
    review.escape();
    // A double click.
    review.click("How it works…");
    review.click("How it works…");
    assert!(review.item().asks());
    read_question(&mut review);
    review.escape();
    assert!(!review.item().asks());
    assert!(has(&mut review, ASKS), "it can be opened again");
    assert_eq!(review.app.state.memory_question, 0);
    review.press(Key::Enter, "");
    assert_eq!(review.copied().len(), 1);
    assert_eq!(review.app.state.memory_question, 1);

    translating(&mut review.app, made(LETTER), true);
    finish(&mut review.app, Ok(OFFERED.into()));
    review.pause(500);
    correct(&mut review);
    review.escape();
    review.click("How it works…");
    read_question(&mut review);
    review.click("Not now");
    assert!(!has(&mut review, ASKS));
    assert_eq!(review.app.state.memory_question, 3, "this is an answer");
}

#[test]
fn turned_on_from_the_question_this_very_text_is_remembered() {
    let mut review = off(OFFERED);
    correct(&mut review);
    review.escape();
    review.click("How it works…");
    read_question(&mut review);
    review.click("Turn on");
    settle(&mut review.app);
    review.app.drain_memory();
    review.pause(500);
    assert!(!review.item().asks());
    assert!(has(&mut review, TICK));
    review.press(Key::Enter, "");
    assert_eq!(stored(&mut review.app).len(), 2);
}

#[test]
fn without_a_keychain_the_user_is_told_and_the_text_stays() {
    let mut review = Review::of_job(made(LETTER), OFFERED);
    let keys = give_memory(&mut review.app);
    keys.lock();
    correct(&mut review);
    review.escape();
    review.click("How it works…");
    read_question(&mut review);
    review.click("Turn on");
    settle(&mut review.app);
    review.app.drain_memory();
    review.pause(500);
    let told = "Your system's keychain isn't available, so translations can't be stored \
                encrypted. Memory stays off.";
    let labels = review.labels();
    assert!(
        labels.iter().any(|label| label.contains(told)),
        "{labels:?}"
    );
    assert!(!has(&mut review, TICK));
    review.click("Close message");
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), [OFFERED.replace("contract", "agreement")]);
}

/// The keychain asks the user something, and the window is gone when the
/// answer comes.
#[test]
fn why_it_stays_off_is_said_when_the_result_is_back() {
    let mut review = Review::of_job(made(LETTER), OFFERED);
    let keys = give_memory(&mut review.app);
    keys.lock();
    correct(&mut review);
    review.escape();
    review.click("How it works…");
    read_question(&mut review);
    review.click("Turn on");
    let ctx = review.ctx.clone();
    review.app.later(&ctx);
    settle(&mut review.app);
    review.app.drain_memory();
    let item = review.app.held.remove(0);
    review.app.show_item(item, None);
    review.app.drain_memory();
    let told = "Your system's keychain isn't available";
    let is_told = |review: &mut Review| review.labels().iter().any(|l| l.contains(told));
    assert!(is_told(&mut review));
    review.click("Close message");
    review.app.drain_memory();
    assert!(!is_told(&mut review));
    assert!(review.app.memory.notice().is_none());
}

// ---------------------------------------------------------------------
// The key
// ---------------------------------------------------------------------

/// An entry belongs to the key that its translation was made with, whatever
/// Settings has when the text is copied.
#[test]
fn an_entry_has_the_mark_of_the_key_that_was_used() {
    let mut review = review();
    let AppState::ShowingResult { item, .. } = &mut review.app.app_state else {
        panic!("Review is gone");
    };
    let key = |key: &str| zeroize::Zeroizing::new(key.to_string());
    let provider =
        crate::llm::factory::build_provider(&review.app.cfg, key("sk-first"), None).unwrap();
    let maker = item.job.maker.as_mut().unwrap();
    maker.provider = Some(provider);
    assert!(!format!("{maker:?}").contains("sk-first"));
    let connection = maker.connection.clone();
    review.app.provider =
        Some(crate::llm::factory::build_provider(&review.app.cfg, key("sk-second"), None).unwrap());
    review.press(Key::Enter, "");

    let entry = stored(&mut review.app).remove(0);
    let memory = memory(&review.app);
    assert_eq!(entry.made_by.connection, connection);
    assert!(entry.made_by.key_mark.same(&memory.mark("sk-first")));
    assert!(!entry.made_by.key_mark.same(&memory.mark("sk-second")));
}

/// The first part of a long text was made with one key and the rest with
/// another, after a retry: nobody else than both may see it again.
#[test]
fn parts_of_two_makers_belong_to_neither() {
    let mut review = review();
    let key = |key: &str| {
        let key = zeroize::Zeroizing::new(key.to_string());
        crate::llm::factory::build_provider(&crate::config::Config::default(), key, None).unwrap()
    };
    let memory = memory(&review.app);
    for (before, kept, mark) in [
        ("sk-first", 0, Some("sk-second")),
        ("sk-first", 1, None),
        ("sk-second", 1, Some("sk-second")),
    ] {
        let mut job = made(LETTER);
        job.maker.as_mut().unwrap().provider = Some(key(before));
        job.parts.update(|progress| {
            progress.parts = 2;
            progress.finished = kept;
        });
        let mut maker = review.app.maker_of(&job);
        assert!(maker.provider.is_none(), "the worker knows it");
        maker.provider = Some(key("sk-second"));
        job.maker = Some(maker);
        // Once more, with the same key.
        job.maker = Some(Maker {
            provider: Some(key("sk-second")),
            ..review.app.maker_of(&job)
        });
        translating(&mut review.app, job, true);
        finish(&mut review.app, Ok(OFFERED.into()));
        review.pause(500);
        review.pause(500);
        review.press(Key::Enter, "");
        let entry = stored(&mut review.app).pop().unwrap();
        for key in ["sk-first", "sk-second"] {
            let is_marked = entry.made_by.key_mark.same(&memory.mark(key));
            assert_eq!(is_marked, mark == Some(key), "{before}, {kept}, {key}");
        }
        memory.delete_all();
    }
}

/// The worker is the one that knows the provider.
#[test]
fn a_request_notes_who_answers_it() {
    let mut f = app_with("[[action]]\nid = \"slot_1\"");
    f.pick(1);
    let Ok(outcome) = received(&mut f) else {
        panic!("no answer");
    };
    let maker = outcome.job.maker.expect("the maker");
    assert_eq!(maker.connection, f.app.cfg.connection_id());
    assert_eq!(maker.template, "built-in");
    assert!(Arc::ptr_eq(
        maker.provider.as_ref().unwrap(),
        f.app.provider.as_ref().unwrap()
    ));
    // Test doubles have no key to tell.
    give_memory(&mut f.app);
    turn_on(&mut f.app);
    let mark = maker.provider.unwrap().key_mark(&memory(&f.app));
    assert!(matches!(mark, KeyMark::Unknown));
}

fn received(
    f: &mut Fixture,
) -> Result<super::translation::TranslationOutcome, std::sync::mpsc::RecvTimeoutError> {
    let start = Instant::now();
    loop {
        let wait = async { tokio::time::sleep(Duration::from_millis(5)).await };
        f.app.runtime.block_on(wait);
        match f.app.result_rx.recv_timeout(Duration::ZERO) {
            Err(e) if start.elapsed() > LONG => return Err(e),
            Err(_) => {}
            Ok(outcome) => return Ok(outcome),
        }
    }
}

// ---------------------------------------------------------------------
// The picker
// ---------------------------------------------------------------------

/// The standard translation to English and to German.
const LIST: &str = "[[action]]\nid = \"slot_1\"\n[[action]]\nid = \"slot_2\"\n\
                    [[action]]\nid = \"fix_grammar\"";

/// `entry` is stored for the text of [`Fixture`].
fn with_memory(entry: impl FnOnce(&str) -> Entry) -> Fixture {
    let mut f = app_on_file(LIST);
    give_memory(&mut f.app);
    turn_on(&mut f.app);
    put(&f.app, vec![entry(super::action_tests::TEXT)]);
    f
}

/// And the picker is open on that text.
fn picker(entry: impl FnOnce(&str) -> Entry) -> (Fixture, egui::Context) {
    let mut f = with_memory(entry);
    let ctx = egui::Context::default();
    f.open_picker(&ctx);
    (f, ctx)
}

fn english(source: &str) -> Entry {
    confirmed(source, "Saved for you.")
}

pub(super) fn labels(app: &mut ClipApp, ctx: &egui::Context) -> Vec<String> {
    ctx.enable_accesskit();
    let mut input = egui::RawInput::default();
    app.preprocess_input(&mut input);
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
    let nodes = output.platform_output.accesskit_update.unwrap().nodes;
    let label =
        |(_, node): &(_, egui::accesskit::Node)| node.label().or(node.value()).map(String::from);
    nodes.iter().filter_map(label).collect()
}

#[test]
fn a_saved_row_says_so_and_copies_without_sending() {
    let (mut f, ctx) = picker(english);
    let shown = labels(&mut f.app, &ctx);
    let name = "English, uses your saved translation, sends nothing";
    assert!(shown.iter().any(|label| label == name), "{shown:?}");
    assert!(shown
        .iter()
        .any(|label| label == "Use earlier translations"));
    let marked: Vec<_> = f.app.prompt_model.actions.iter().map(|r| r.saved).collect();
    assert_eq!(marked, [true, false, false]);
    let (id, before) = memory(&f.app).entries()[0].clone();

    f.app.dispatch(&ctx, 1);
    assert!(matches!(f.app.app_state, AppState::Idle));
    assert!(f.app.job_abort.is_none(), "nothing was sent");
    assert!(f.sent().is_empty());
    assert_eq!(f.desktop.lock().unwrap().writes, ["Saved for you."]);
    assert_eq!(f.app.state.last_action.as_deref(), Some("slot_1"));
    assert!(memory(&f.app).get(id).unwrap().used >= before.used);
    assert_eq!(memory(&f.app).len(), 1);

    // The other row does as always.
    f.open_picker(&ctx);
    f.app.dispatch(&ctx, 2);
    assert!(matches!(f.app.app_state, AppState::Translating { .. }));
}

/// Something newer on the clipboard is never overwritten.
#[test]
fn a_saved_translation_respects_a_newer_clipboard() {
    let (mut f, ctx) = picker(english);
    f.desktop.lock().unwrap().external_copy("newer");
    f.app.dispatch(&ctx, 1);
    assert!(f.desktop.lock().unwrap().writes.is_empty());
    assert!(matches!(f.app.app_state, AppState::ShowingResult { .. }));
}

/// The user changed more than the wording, maybe a name for that day: they
/// see it first. The row says so, too.
#[test]
fn some_saved_translations_open_review() {
    let (mut f, ctx) = picker(|source| corrected(source, "Saved for you."));
    let shown = labels(&mut f.app, &ctx);
    let name = "English, uses your saved translation, sends nothing, opens Review";
    assert!(shown.iter().any(|label| label == name), "{shown:?}");
    f.app.dispatch(&ctx, 1);
    assert!(f.desktop.lock().unwrap().writes.is_empty());
    assert!(matches!(f.app.app_state, AppState::ShowingResult { .. }));

    // Not after a change of the wording alone, unless the user asks for it.
    let reworded = |source: &str| {
        let mut entry = corrected(source, "Saved for you.");
        entry.replaced = vec![("Kept".into(), "Saved".into())];
        entry
    };
    for asks in [false, true] {
        let (mut f, ctx) = picker(reworded);
        f.app.pending_preview = asks;
        f.app.dispatch(&ctx, 1);
        let is_open = matches!(f.app.app_state, AppState::ShowingResult { .. });
        assert_eq!(is_open, asks);
    }
}

/// Without the tick, for this text only, everything is as without memory.
#[test]
fn earlier_translations_can_be_left_out() {
    let (mut f, ctx) = picker(english);
    f.app.use_earlier(false);
    let shown = labels(&mut f.app, &ctx);
    assert!(shown.iter().any(|label| label == "English"));
    assert!(shown
        .iter()
        .any(|label| label == "Use earlier translations"));
    f.app.dispatch(&ctx, 1);
    assert!(matches!(f.app.app_state, AppState::Translating { .. }));

    let (mut f, ctx) = picker(english);
    f.app.use_earlier(false);
    f.app.use_earlier(true);
    assert!(f.app.prompt_model.actions[0].saved);
    f.app.use_earlier(false);
    f.app.dismiss_to_idle(&ctx);
    f.open_picker(&ctx);
    assert!(f.app.prompt_model.actions[0].saved, "the next text");
}

/// The row said that it sends nothing, and the translation is gone.
#[test]
fn a_deleted_translation_is_never_replaced_by_a_request() {
    let (mut f, ctx) = picker(english);
    memory(&f.app).delete_all();
    f.app.dispatch(&ctx, 1);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert!(f.app.prompt_model.notice.is_some());
    assert!(!f.app.prompt_model.actions[0].saved);
    assert!(f.app.job_abort.is_none());
    f.app.dispatch(&ctx, 1);
    assert!(matches!(f.app.app_state, AppState::Translating { .. }));
}

#[test]
fn show_opens_the_memory_on_the_translation() {
    let (mut f, ctx) = picker(english);
    put(&f.app, vec![confirmed("Neuer.", "Newer.")]);
    f.app.show_earlier(&ctx);
    frame(&mut f.app, &ctx, vec![]);
    let AppState::ShowingMemory { model, .. } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    let (_, entry) = model.selected().unwrap();
    assert_eq!(entry.target, "Saved for you.");
}

/// They show nothing beforehand.
#[test]
fn shortcuts_and_replacing_always_send() {
    let mut f = with_memory(english);
    let ctx = egui::Context::default();
    f.app.state.last_slot = Some(1);
    f.desktop.lock().unwrap().external_copy("something else");
    f.desktop.lock().unwrap().selection = Some(super::action_tests::TEXT.into());
    f.app.on_hotkey(&ctx, HotkeyAction::Replace);
    let is_sent = matches!(f.app.app_state, AppState::TranslatingInline { .. });
    assert!(is_sent, "{}", f.app.app_state.label());
}

// ---------------------------------------------------------------------
// A saved translation in Review
// ---------------------------------------------------------------------

/// A saved translation is open in Review.
fn saved_review(entry: impl FnOnce(&str) -> Entry) -> (Fixture, egui::Context) {
    let (mut f, ctx) = picker(entry);
    f.app.pending_preview = true;
    f.app.dispatch(&ctx, 1);
    for _ in 0..2 {
        frame(&mut f.app, &ctx, vec![]);
        f.app.key_arming.let_pass(Duration::from_millis(500));
    }
    (f, ctx)
}

fn answer(f: &mut Fixture, ctx: &egui::Context, result: Result<&str, TranslateError>) {
    let outcome = super::translation::TranslationOutcome {
        result: result.map(Translated::from),
        gen: f.app.dispatch_gen,
        job: request(&f.app).clone(),
        target: None,
    };
    f.app.handle_translation_done(outcome, ctx);
    frame(&mut f.app, ctx, vec![]);
}

fn command_enter(f: &mut Fixture, ctx: &egui::Context) {
    let event = |pressed| key_event(Key::Enter, pressed, Modifiers::NONE);
    f.app.key_arming.let_pass(Duration::from_millis(500));
    frame(&mut f.app, ctx, vec![event(true)]);
    frame(&mut f.app, ctx, vec![event(false)]);
}

#[test]
fn a_saved_translation_says_where_it_is_from_and_isnt_stored_twice() {
    let (mut f, ctx) = saved_review(english);
    let shown = labels(&mut f.app, &ctx);
    let says = "Your saved translation, stored just now. Nothing was sent.";
    assert!(shown.iter().any(|label| label == says), "{shown:?}");
    assert!(!shown.iter().any(|label| label == TICK));
    command_enter(&mut f, &ctx);
    assert_eq!(f.desktop.lock().unwrap().writes, ["Saved for you."]);
    assert_eq!(texts(&mut f.app), [("Saved for you.".to_string(), false)]);
}

/// The source goes out, not the saved text. The new translation replaces the
/// saved one when it is copied, even one that the user corrected.
#[test]
fn translate_again_replaces_what_was_saved() {
    let (mut f, ctx) = saved_review(|source| corrected(source, "Saved for you."));
    f.app.last_translation_at = None;
    f.app
        .apply_result_outcome(&ctx, ResultOutcome::TranslateAgain);
    let sent = request(&f.app);
    assert_eq!(sent.source_text, super::action_tests::TEXT);
    assert!(sent.saved.is_none());
    answer(&mut f, &ctx, Ok("Fresh from the service."));
    let shown = labels(&mut f.app, &ctx);
    assert!(shown.iter().any(|label| label == TICK), "{shown:?}");
    assert!(shown.iter().any(|label| label == "Previous version"));
    command_enter(&mut f, &ctx);
    let now = [("Fresh from the service.".to_string(), false)];
    assert_eq!(texts(&mut f.app), now);
}

/// Neither a failure nor going back changes what is saved.
#[test]
fn a_saved_translation_survives_a_failed_new_one() {
    let (mut f, ctx) = saved_review(english);
    f.app.last_translation_at = None;
    f.app
        .apply_result_outcome(&ctx, ResultOutcome::TranslateAgain);
    answer(&mut f, &ctx, Err(TranslateError::Timeout));
    let shown = labels(&mut f.app, &ctx);
    let failed = |label: &String| label.starts_with("Couldn't translate it again: ");
    assert!(shown.iter().any(failed), "{shown:?}");
    f.app
        .apply_result_outcome(&ctx, ResultOutcome::TranslateAgain);
    f.app.last_translation_at = None;
    f.app
        .apply_result_outcome(&ctx, ResultOutcome::TranslateAgain);
    answer(&mut f, &ctx, Ok("Fresh from the service."));
    f.app.apply_result_outcome(&ctx, ResultOutcome::Show(0));
    frame(&mut f.app, &ctx, vec![]);
    command_enter(&mut f, &ctx);
    assert_eq!(f.desktop.lock().unwrap().writes, ["Saved for you."]);
    assert_eq!(texts(&mut f.app), [("Saved for you.".to_string(), false)]);
}

/// Review of the text that the memory has for [`LETTER`].
fn review_of_saved() -> Review {
    let mut review = review();
    put(&review.app, vec![confirmed(LETTER, OFFERED)]);
    let (id, entry) = memory(&review.app).entries()[0].clone();
    let AppState::ShowingResult { item, .. } = &mut review.app.app_state else {
        panic!("Review is gone");
    };
    item.job.saved = Some(Saved::new(id, &entry));
    review.pause(500);
    review
}

const FORGOTTEN: &str = "Deleted from the translation memory";

#[test]
fn a_saved_translation_can_be_forgotten_in_review() {
    for edits in [false, true] {
        let mut review = review_of_saved();
        review.click("Forget");
        assert!(has(&mut review, FORGOTTEN));
        assert!(!has(&mut review, "Forget"));
        assert!(!has(&mut review, TICK), "it is what was just deleted");
        assert!(stored(&mut review.app).is_empty());
        assert_eq!(review.text(), OFFERED, "the text stays");
        if edits {
            correct(&mut review);
            assert!(has(&mut review, TICK));
            assert!(!has(&mut review, FORGOTTEN));
            review.command_enter();
        } else {
            review.press(Key::Enter, "");
        }
        assert_eq!(review.copied().len(), 1);
        assert!(stored(&mut review.app).is_empty(), "the tick is off");
    }
}

/// Also after an edit, and whatever else there would be to say about it.
#[test]
fn forgetting_an_edited_saved_text_is_answered() {
    let secret = "The new password is hunter2!Blue.";
    for edited in ["The agreement starts in May.", secret] {
        let mut review = review_of_saved();
        review.letter('e');
        replace(&mut review, OFFERED, edited);
        review.click("Forget");
        assert!(has(&mut review, FORGOTTEN), "{edited}");
        assert!(stored(&mut review.app).is_empty());
        review.click("Undo");
        assert!(has(&mut review, "Forget") && !has(&mut review, FORGOTTEN));
        assert_eq!(stored(&mut review.app).len(), 1);
        review.click("Forget");
        assert_eq!(review.text(), edited);
        replace(&mut review, edited, "The agreement begins in May.");
        assert!(!has(&mut review, FORGOTTEN));
        assert!(has(&mut review, TICK));
        review.command_enter();
        assert_eq!(review.copied(), ["The agreement begins in May."]);
        assert!(stored(&mut review.app).is_empty(), "its tick is off");
    }
}

/// As it was, with its number, its dates and who made it, and as long as
/// Review shows the text.
#[test]
fn what_was_forgotten_can_be_brought_back() {
    let entries = |app: &ClipApp| memory(app).entries();
    for is_unticked in [false, true] {
        let mut review = review_of_saved();
        let before = entries(&review.app);
        assert_eq!(before.len(), 1);
        let ctx = review.ctx.clone();
        let tick = ResultOutcome::Remember(!is_unticked);
        review.app.apply_result_outcome(&ctx, tick);
        review.click("Forget");
        assert!(stored(&mut review.app).is_empty());
        review.click("Undo");
        assert!(has(&mut review, "Forget") && !has(&mut review, "Undo"));
        assert!(!has(&mut review, FORGOTTEN));
        assert_eq!(stored(&mut review.app).len(), 1, "in the file, too");
        let after = entries(&review.app);
        assert_eq!(after[0].0, before[0].0);
        assert!(Arc::ptr_eq(&after[0].1, &before[0].1));
        correct(&mut review);
        assert!(has(&mut review, TICK));
        review.command_enter();
        let ticked = stored(&mut review.app).iter().any(|entry| entry.corrected);
        assert_eq!(ticked, !is_unticked, "the tick is as it was");
    }
}

#[test]
fn what_was_forgotten_is_gone_when_review_closes() {
    type Leave = fn(&mut Review, &egui::Context);
    let ways: [Leave; 4] = [
        |review, ctx| review.app.later(ctx),
        |review, _| review.press(Key::Enter, ""),
        |review, _| review.app.memory.delete_all(),
        |review, _| review.app.memory.turn_off(),
    ];
    for leave in ways {
        let mut review = review_of_saved();
        review.click("Forget");
        assert!(review.app.memory.forgotten.is_some());
        let ctx = review.ctx.clone();
        leave(&mut review, &ctx);
        review.app.drain_memory();
        assert!(review.app.memory.forgotten.is_none());
        if let Some(item) = review.app.held.pop() {
            review.app.show_item(item, None);
        }
        if matches!(review.app.app_state, AppState::ShowingResult { .. }) {
            review.pause(500);
            assert!(!has(&mut review, "Undo"));
        }
        review.app.undo_forget(&ctx);
        if review.app.memory.get().is_some() {
            assert!(stored(&mut review.app).is_empty());
        }
    }
}

/// Neither from a copy that is still being learned nor from a result that
/// waits.
#[test]
fn what_is_forgotten_does_not_come_back_from_waiting_work() {
    let mut review = review_of_saved();
    correct(&mut review);
    assert!(has(&mut review, TICK));
    let ctx = review.ctx.clone();
    let AppState::ShowingResult { item, .. } = &review.app.app_state else {
        panic!("Review is gone");
    };
    let saved = item.job.saved.clone();
    let gate = hold(&mut review.app);
    review.command_enter();
    assert_eq!(review.copied().len(), 1);

    // Another text waits with its tick on.
    translating(&mut review.app, made("Guten Tag, Herr Meier."), true);
    finish(&mut review.app, Ok("Good day, Mr Meier.".into()));
    review.pause(500);
    review.pause(500);
    assert!(has(&mut review, TICK));
    review.app.later(&ctx);

    // The first one again.
    let job = Job {
        saved,
        ..made(LETTER)
    };
    translating(&mut review.app, job, true);
    finish(&mut review.app, Ok(OFFERED.into()));
    review.pause(500);
    review.click("Forget");
    drop(gate);
    assert!(stored(&mut review.app).is_empty());
    copy_held(&mut review);
    assert_eq!(review.copied().len(), 2);
    assert!(stored(&mut review.app).is_empty());
}

/// Nothing was saved for a text whose entry the user deleted meanwhile.
#[test]
fn a_waiting_saved_translation_doesnt_come_back_after_deleting() {
    let (mut f, ctx) = saved_review(english);
    f.app.later(&ctx);
    memory(&f.app).delete_all();
    let id = f.app.held[0].id;
    f.app.open_held_list(false);
    f.app
        .apply_held_list_outcome(&ctx, HeldListOutcome::Copy(id));
    assert_eq!(f.desktop.lock().unwrap().writes, ["Saved for you."]);
    assert!(stored(&mut f.app).is_empty());
}

#[test]
fn nothing_of_it_happens_without_memory() {
    let (dir, mut app, _) = new_app();
    let keys = give_memory(&mut app);
    translating(&mut app, made(LETTER), true);
    finish(&mut app, Ok(OFFERED.into()));
    let ctx = egui::Context::default();
    for _ in 0..2 {
        frame(&mut app, &ctx, vec![]);
    }
    app.apply_result_outcome(&ctx, ResultOutcome::Copy);
    app.finish_learning();
    assert_eq!(keys.calls(), 0);
    assert!(!dir.path().join("memory.db").exists());
}
