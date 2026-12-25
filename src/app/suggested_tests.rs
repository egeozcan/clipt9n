//! Suggestions for the glossary, from the third correction to the entry in the
//! file.

use std::time::{Duration, Instant};

use egui::Key;

use super::flow_tests::{finish, held_kinds, translating};
use super::held::{HeldKind, Job};
use super::memory::MemoryState;
use super::remember::Saved;
use super::remember_tests::{give_memory, has, made, memory, put, stored, turn_on};
use super::review_tests::Review;
use super::suggested::After;
use super::{AppState, ClipApp};
use crate::checks::{Finding, Issue};
use crate::glossary::{Glossary, GlossaryEntry};
use crate::memory::examples::corrected;
use crate::memory::store_tests::LONG;
use crate::memory::{Entry, Suggestion};
use crate::ui::glossary::GlossaryModel;
use crate::ui::result::ResultOutcome;

const LETTER: &str = "Der Vertrag und die Rechnung liegen bei.";
const RESULT: &str = "The contract and the bill are enclosed.";
const TICK: &str = "Remember this translation";
const CONTRACT: &str = "You often write “agreement” for “Vertrag”.";
const BILL: &str = "You often write “invoice” for “Rechnung”.";
const ADD: &str = "Add to glossary…";
const DISMISS: &str = "Dismiss";

/// `times` corrections of `old` to `new` in translations of `term`.
fn corrections(term: &str, old: &str, new: &str, times: usize) -> Vec<Entry> {
    let texts = [
        ("Wo ist {}?", "Where is the {}?"),
        ("Bitte {} senden.", "Please send the {}."),
        ("{} fehlt noch immer.", "The {} is still missing."),
        (
            "Morgen kommt {} per Post.",
            "The {} will arrive by mail tomorrow.",
        ),
    ];
    let entry = |(source, target): &(&str, &str)| {
        let mut entry = corrected(&source.replace("{}", term), &target.replace("{}", new));
        entry.replaced = vec![(old.into(), new.into())];
        entry
    };
    texts[..times].iter().map(entry).collect()
}

/// "contract" four times and "bill" three times.
fn both() -> Vec<Entry> {
    let mut all = corrections("Vertrag", "contract", "agreement", 4);
    all.extend(corrections("Rechnung", "bill", "invoice", 3));
    all
}

fn letter() -> Job {
    Job {
        detected_source_lang: Some("de".into()),
        ..made(LETTER)
    }
}

/// Until the search in the background is done.
fn find(app: &mut ClipApp) {
    let start = Instant::now();
    loop {
        app.drain_memory();
        if !app.memory.suggested.is_looking() {
            return;
        }
        assert!(start.elapsed() < LONG);
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn review_with(job: Job, entries: Vec<Entry>) -> Review {
    let mut review = Review::of_job(job, RESULT);
    give_memory(&mut review.app);
    turn_on(&mut review.app);
    put(&review.app, entries);
    find(&mut review.app);
    review.pause(500);
    review
}

fn review() -> Review {
    review_with(letter(), both())
}

fn editor(app: &ClipApp) -> &GlossaryModel {
    let AppState::ShowingGlossary { model } = &app.app_state else {
        panic!("the glossary editor isn't open: {}", app.app_state.label());
    };
    model
}

fn in_file(app: &ClipApp) -> Vec<GlossaryEntry> {
    let glossary = Glossary::load(&app.glossary_path).unwrap();
    glossary.entries().to_vec()
}

fn vertrag() -> GlossaryEntry {
    GlossaryEntry {
        source: "Vertrag".into(),
        target: "agreement".into(),
        languages: vec!["de->en".into()],
        note: None,
    }
}

/// The most frequent one, and it takes nothing away.
#[test]
fn review_suggests_what_the_user_keeps_changing() {
    let mut review = review();
    assert!(has(&mut review, CONTRACT));
    assert!(!has(&mut review, BILL));
    assert!(has(&mut review, TICK));
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), [RESULT]);
    assert_eq!(stored(&mut review.app).len(), 8);
    assert!(in_file(&review.app).is_empty());
}

/// They were satisfied with the other word this time.
#[test]
fn a_copy_without_the_correction_speaks_against_the_suggestion() {
    let mut review = review();
    review.press(Key::Enter, "");
    assert_eq!(stored(&mut review.app).len(), 8);
    find(&mut review.app);
    assert!(review.app.memory.suggested.list().is_empty());
}

#[test]
fn a_suggestion_belongs_to_a_language_pair_and_a_term() {
    let other = |code: &str, lang: &str, source: &str| {
        let mut job = letter();
        job.source_text = source.into();
        job.detected_source_lang = Some(lang.into());
        job.action = crate::translator::Action::Translate {
            code: code.into(),
            label: Some("English".into()),
        };
        job
    };
    for (job, suggests) in [
        (other("en", "de", LETTER), true),
        (other("en", "de", "Alle VERTRÄGE sind da."), true),
        (other("en", "de", "Die Vertragsstrafe ist hoch."), false),
        (other("en", "nl", LETTER), false),
        (other("fr", "de", LETTER), false),
    ] {
        let case = format!("{:?} {}", job.action, job.source_text);
        let mut review = review_with(job, both());
        assert_eq!(has(&mut review, CONTRACT), suggests, "{case}");
        assert_eq!(has(&mut review, DISMISS), suggests, "{case}");
    }
    let mut review = review_with(letter(), corrections("Vertrag", "contract", "agreement", 2));
    assert!(!has(&mut review, CONTRACT), "twice may be chance");
}

/// Edited, the result waits until the entry is saved, and is there again.
#[test]
fn a_suggested_term_is_added_and_the_result_comes_back() {
    let mut review = review();
    review.click(TICK);
    review.click(ADD);
    let ctx = review.ctx.clone();
    assert_eq!(held_kinds(&review.app), ["result"]);
    let model = editor(&review.app);
    assert_eq!(model.entries, [vertrag()]);
    assert_eq!(
        (model.editing, model.lang_buf.as_str()),
        (Some(0), "de->en")
    );
    assert!(model.dirty() && in_file(&review.app).is_empty());
    let mut model = model.clone();
    assert!(has(
        &mut review,
        "Enter the basic form, for example the singular."
    ));
    let source = model.field_id(0, "Source");
    review.frame(vec![]);
    assert_eq!(ctx.memory(|m| m.focused()), Some(source));

    review.click("Save");
    assert_eq!(in_file(&review.app), [vertrag()]);
    assert!(review.app.held.is_empty());
    assert_eq!(review.text(), RESULT);
    review.pause(500);
    assert!(!has(&mut review, CONTRACT), "at once");
    assert!(!has(&mut review, BILL), "one for each result");
    find(&mut review.app);
    review.frame(vec![]);
    assert!(!has(&mut review, CONTRACT) && !has(&mut review, BILL));
    let AppState::ShowingResult { item, .. } = &review.app.app_state else {
        panic!("Review is gone");
    };
    assert!(item.job.source_text == LETTER);
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), [RESULT]);
    assert_eq!(stored(&mut review.app).len(), 7, "it is still unticked");
}

/// Whoever has to look at a warning doesn't get anything else to look at.
#[test]
fn nothing_is_suggested_beside_a_warning() {
    let mut review = review();
    assert!(has(&mut review, CONTRACT));
    for is_open in [true, false] {
        let AppState::ShowingResult { item, .. } = &mut review.app.app_state else {
            panic!("Review is gone");
        };
        let HeldKind::Result { findings, .. } = &mut item.kind else {
            panic!("no result");
        };
        findings.clear();
        findings.extend(is_open.then(|| Finding {
            issue: Issue::Number("14".into()),
            near: None,
        }));
        review.pause(500);
        assert_eq!(has(&mut review, CONTRACT), !is_open);
    }
}

/// A slow second click on "Forget" would dismiss a term for good.
#[test]
fn nothing_is_suggested_for_what_was_just_deleted() {
    let mut review = review();
    let first = stored(&mut review.app)[0].clone();
    let id = memory(&review.app).entries()[0].0;
    let AppState::ShowingResult { item, .. } = &mut review.app.app_state else {
        panic!("Review is gone");
    };
    item.job.saved = Some(Saved::new(id, &first));
    review.pause(500);
    assert!(!has(&mut review, CONTRACT));
    let place = review.place("Forget");
    review.click("Forget");
    assert!(!has(&mut review, CONTRACT) && !has(&mut review, DISMISS));
    assert!(!review.place("Undo").contains(place.center()));
    review.click("Undo");
    assert!(!has(&mut review, CONTRACT) && has(&mut review, "Forget"));
}

#[test]
fn what_is_not_saved_is_suggested_again() {
    let mut review = review();
    review.click(ADD);
    review.click("Cancel");
    review.click("Discard");
    assert_eq!(review.text(), RESULT);
    assert!(review.app.held.is_empty());
    assert!(in_file(&review.app).is_empty());
    review.pause(500);
    assert!(has(&mut review, CONTRACT));
}

/// The file can have the term by now without the app having read it again.
#[test]
fn a_term_that_the_file_has_by_now_is_opened_and_not_added() {
    let is_known = [
        ("Vertrag", "contract", true),
        ("Mietvertrag", "lease", false),
    ];
    for (source, target, is_known) in is_known {
        let mut review = review();
        assert!(has(&mut review, CONTRACT));
        let entry = |source: &str, target: &str| GlossaryEntry {
            source: source.into(),
            target: target.into(),
            ..vertrag()
        };
        let file = [entry("Rechnung", "invoice"), entry(source, target)];
        let text = Glossary::from_entries(file.to_vec()).unwrap().to_toml();
        std::fs::write(&review.app.glossary_path, text.unwrap()).unwrap();
        review.click(ADD);
        let model = editor(&review.app);
        if is_known {
            assert_eq!(model.entries, file);
            assert_eq!((model.editing, model.dirty()), (Some(1), false));
            assert!(has(
                &mut review,
                "Your glossary already has this term. You often write “agreement” for “Vertrag”."
            ));
        } else {
            assert_eq!(model.entries.len(), 3, "another term");
        }
    }
}

/// Saying that it has "offene Rechnung" would be wrong. If it has both, the
/// term itself is what the user wants to change.
#[test]
fn a_part_that_the_file_has_is_named() {
    let entry = |source: &str, target: &str| GlossaryEntry {
        source: source.into(),
        target: target.into(),
        ..vertrag()
    };
    let part = entry("Rechnung", "bill");
    let term = entry("offene Rechnung", "open bill");
    let often = "You often write “outstanding invoice” for “offene Rechnung”.";
    let files = [
        (vec![part.clone()], 0, "“Rechnung”"),
        (vec![part, term], 1, "this term"),
    ];
    let one = Suggestion {
        lang: "de".into(),
        code: "en".into(),
        source: "offene Rechnung".into(),
        target: "outstanding invoice".into(),
        instead: "open bill".into(),
        count: 3,
    };
    for (file, row, known) in files {
        let mut review = review();
        let text = Glossary::from_entries(file.clone()).unwrap().to_toml();
        std::fs::write(&review.app.glossary_path, text.unwrap()).unwrap();
        let ctx = review.ctx.clone();
        review.app.add_to_glossary(&ctx, &one, After::Memory);
        review.pause(500);
        let model = editor(&review.app);
        assert_eq!(model.entries, file);
        assert_eq!((model.editing, model.dirty()), (Some(row), false));
        let says = format!("Your glossary already has {known}. {often}");
        assert!(has(&mut review, &says), "{says}");
    }
}

/// Whoever opens the glossary later stays there.
#[test]
fn the_editor_leads_back_only_to_where_it_was_opened() {
    let mut review = review();
    review.click(ADD);
    let ctx = review.ctx.clone();
    review.app.app_state = AppState::Idle;
    review.app.dispatch_edit_glossary(&ctx);
    assert!(editor(&review.app).entries.is_empty());
    review.click("Cancel");
    assert!(matches!(review.app.app_state, AppState::Idle));
    assert_eq!(held_kinds(&review.app), ["result"]);

    // Copied or discarded meanwhile: there is nothing to go back to.
    let item = review.app.held.remove(0);
    review.app.show_item(item, None);
    review.pause(500);
    review.click(ADD);
    review.app.held.clear();
    review.click("Cancel");
    review.click("Discard");
    assert!(matches!(review.app.app_state, AppState::Idle));
}

/// Saved with the new entry only, the file would lose all others.
#[test]
fn a_glossary_that_can_not_be_read_gets_no_entry() {
    let mut review = review();
    std::fs::write(&review.app.glossary_path, "[[entry]\nbroken").unwrap();
    review.click(ADD);
    let model = editor(&review.app);
    assert!(model.load_error.is_some());
    assert!(model.entries.is_empty() && !model.dirty());
    review.click("Cancel");
    assert_eq!(review.text(), RESULT);
}

/// The next one doesn't take its place, or a second click would dismiss it.
#[test]
fn a_dismissed_suggestion_is_gone_and_the_others_wait() {
    let mut review = review();
    review.click(DISMISS);
    review.frame(vec![]);
    assert!(!has(&mut review, CONTRACT) && !has(&mut review, BILL));
    assert!(has(&mut review, TICK));
    find(&mut review.app);
    review.pause(500);
    assert!(!has(&mut review, CONTRACT) && !has(&mut review, BILL));
    let ctx = review.ctx.clone();
    let again = ResultOutcome::DismissSuggestion;
    review.app.apply_result_outcome(&ctx, again);
    // Remembered, the copy would speak against the other one.
    review.click(TICK);
    review.click("Copy");
    assert_eq!(stored(&mut review.app).len(), 7);

    translating(&mut review.app, letter(), true);
    finish(&mut review.app, Ok(RESULT.into()));
    find(&mut review.app);
    review.pause(500);
    assert!(has(&mut review, BILL));
    assert!(!has(&mut review, CONTRACT));
}

#[test]
fn there_are_none_without_the_glossary_or_the_memory() {
    type Step = fn(&mut Review);
    let cases: [(&str, Step); 3] = [
        ("the glossary isn't used", |r| {
            r.app.cfg.glossary.enabled = false;
        }),
        ("turned off", |r| r.app.memory.turn_off()),
        ("deleted", |r| r.app.memory.delete_all()),
    ];
    for (case, step) in cases {
        let mut review = review();
        assert!(has(&mut review, CONTRACT));
        step(&mut review);
        // At once, before any search.
        review.app.drain_memory();
        review.frame(vec![]);
        assert!(!has(&mut review, CONTRACT), "{case}");
        assert!(!has(&mut review, DISMISS), "{case}");
    }
}

/// A search takes a moment, and the user goes on meanwhile.
#[test]
fn a_search_brings_nothing_back() {
    let mut review = review();
    let app = &mut review.app;
    put(app, vec![corrected("Hallo.", "Hello.")]);
    app.drain_memory();
    assert!(app.memory.suggested.is_looking());
    let one = app.memory.suggested.list()[0].clone();
    app.memory.dismiss(&one);
    assert_eq!(app.memory.suggested.list().len(), 1);
    find(app);
    assert_eq!(app.memory.suggested.list().len(), 1);
    assert_ne!(app.memory.suggested.list()[0], one);

    memory(app).delete_all();
    assert!(!app.memory.suggested.list().is_empty());
    app.drain_memory();
    assert!(app.memory.suggested.list().is_empty());
    std::thread::sleep(Duration::from_millis(50));
    app.drain_memory();
    assert!(app.memory.suggested.list().is_empty());
}

/// The window of the memory has them all.
#[test]
fn the_window_leads_to_the_editor_and_back() {
    let mut review = review();
    review.click("Discard");
    let ctx = review.ctx.clone();
    review.app.summon_memory(&ctx);
    find(&mut review.app);
    review.pause(500);
    let contract = "Vertrag → agreement, German to English, 4 corrections";
    let bill = "Rechnung → invoice, German to English, 3 corrections";
    assert!(has(&mut review, contract) && has(&mut review, bill));

    review.click("Dismiss Rechnung → invoice");
    review.frame(vec![]);
    assert!(has(&mut review, contract) && !has(&mut review, bill));
    review.click("Add to glossary… Vertrag → agreement");
    assert_eq!(editor(&review.app).entries, [vertrag()]);
    review.click("Save");
    assert_eq!(in_file(&review.app), [vertrag()]);
    let is_back = matches!(review.app.app_state, AppState::ShowingMemory { .. });
    assert!(is_back, "{}", review.app.app_state.label());
    review.pause(500);
    assert!(!has(&mut review, contract));
    assert!(matches!(review.app.memory.state, MemoryState::On(_)));
    review.click("Close");
    assert!(matches!(review.app.app_state, AppState::Idle));
}
