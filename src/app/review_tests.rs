//! Review by keyboard: Enter copies and does nothing else, letters press
//! their button and nothing more, and no edit is ever lost.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{Event, ImeEvent, Key, Modifiers};

use super::channels::HotkeyAction;
use super::flow_tests::{
    blur, enter, finish, finish_with, focus, frame, frame_focus, held_kinds, job, key_event,
    native_close, new_app, tab_to, translating,
};
use super::held::{HeldKind, HeldWork};
use super::test_support::FakeDesktop;
use super::{AppState, ClipApp};
use crate::history::store::{History, HistoryEntry, QueryFilter};
use crate::translator::Translated;
use crate::ui::held::HeldListOutcome;

/// Review on screen for a result of `Hallo`.
pub(super) struct Review {
    _dir: tempfile::TempDir,
    pub(super) app: ClipApp,
    pub(super) desktop: Arc<Mutex<FakeDesktop>>,
    pub(super) ctx: egui::Context,
}

impl Review {
    pub(super) fn of(result: &str) -> Self {
        Self::of_job(job("Hallo", true), result)
    }

    pub(super) fn of_job(job: super::held::Job, result: &str) -> Self {
        Self::of_reply(job, result.to_string().into())
    }

    pub(super) fn of_reply(job: super::held::Job, reply: Translated) -> Self {
        let (dir, mut app, desktop) = new_app();
        translating(&mut app, job, true);
        finish_with(&mut app, Ok(reply));
        let mut review = Self {
            _dir: dir,
            app,
            desktop,
            ctx: super::flow_tests::ctx(),
        };
        // Letters wait until the user can have seen it.
        review.pause(500);
        review
    }

    pub(super) fn frame(&mut self, events: Vec<Event>) {
        frame(&mut self.app, &self.ctx, events);
    }

    /// Press and release `key`, which writes `text`.
    pub(super) fn press(&mut self, key: Key, text: &str) {
        self.frame(down(key, None, Modifiers::NONE, text));
        self.frame(vec![key_event(key, false, Modifiers::NONE)]);
    }

    /// Press and release the key of a letter.
    pub(super) fn letter(&mut self, letter: char) {
        self.press(letter_key(letter), &letter.to_string());
    }

    /// As a keyboard does it, one frame per press and release.
    pub(super) fn write(&mut self, text: &str) {
        for c in text.chars() {
            match c {
                '\n' => self.press(Key::Enter, ""),
                _ => self.press(letter_key(c), &c.to_string()),
            }
        }
    }

    /// Nothing is pressed for `ms`, with what the last key did on screen.
    pub(super) fn pause(&mut self, ms: u64) {
        self.frame(vec![]);
        self.app.key_arming.let_pass(Duration::from_millis(ms));
    }

    pub(super) fn escape(&mut self) {
        self.press(Key::Escape, "");
    }

    pub(super) fn command_enter(&mut self) {
        self.frame(down(Key::Enter, None, Modifiers::COMMAND, ""));
        self.frame(vec![key_event(Key::Enter, false, Modifiers::COMMAND)]);
    }

    /// Where the control labelled `label` is.
    pub(super) fn place(&mut self, label: &str) -> egui::Rect {
        self.ctx.enable_accesskit();
        let mut input = egui::RawInput::default();
        self.app.preprocess_input(&mut input);
        let mut output = self.ctx.run_ui(input, |ui| self.app.render(ui));
        output.textures_delta.clear();
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        let (_, node) = nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap_or_else(|| panic!("no {label}"));
        let bounds = node.bounds().unwrap();
        egui::Rect::from_min_max(
            egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
            egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
        )
    }

    /// Click the control labelled `label`.
    pub(super) fn click(&mut self, label: &str) {
        let pos = self.place(label).center();
        let button = |pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(pos)]);
        self.frame(vec![button(true)]);
        self.frame(vec![button(false)]);
    }

    pub(super) fn item(&self) -> &HeldWork {
        match &self.app.app_state {
            AppState::ShowingResult { item, .. } => item,
            other => panic!("Review is gone: {}", other.label()),
        }
    }

    pub(super) fn text(&self) -> &str {
        self.item().text().unwrap()
    }

    pub(super) fn editing(&self) -> bool {
        self.item().is_edited_now()
    }

    /// Whether what was changed is on screen instead of the text.
    pub(super) fn shows_changes(&self) -> bool {
        matches!(&self.item().kind, HeldKind::Result { draft, .. } if draft.changes())
    }

    /// What a screen reader finds in the window.
    pub(super) fn labels(&mut self) -> Vec<String> {
        self.nodes(|node| node.label().or(node.value()))
    }

    pub(super) fn descriptions(&mut self) -> Vec<String> {
        self.nodes(|node| node.description())
    }

    fn nodes(&mut self, read: impl Fn(&egui::accesskit::Node) -> Option<&str>) -> Vec<String> {
        self.ctx.enable_accesskit();
        let mut input = egui::RawInput::default();
        self.app.preprocess_input(&mut input);
        let mut output = self.ctx.run_ui(input, |ui| self.app.render(ui));
        output.textures_delta.clear();
        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        nodes
            .iter()
            .filter_map(|(_, node)| read(node).map(String::from))
            .collect()
    }

    pub(super) fn copied(&self) -> Vec<String> {
        self.desktop.lock().unwrap().writes.clone()
    }

    /// Turn History on, in memory.
    pub(super) fn keep_history(&mut self) -> Arc<History> {
        let store = History::in_memory(zeroize::Zeroizing::new([7u8; 32])).unwrap();
        let store = Arc::new(store);
        self.app.history = Some(Arc::clone(&store));
        self.app.history_disabled = Arc::default();
        self.app.cfg.history.enabled = true;
        store
    }

    /// What `store` has, once there is something.
    pub(super) fn history(&mut self, store: &History) -> Vec<HistoryEntry> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let found = store.query(&QueryFilter::default(), 10).unwrap().entries;
            if !found.is_empty() || Instant::now() > deadline {
                return found;
            }
            // The insert runs on the app's runtime.
            let wait = async { tokio::time::sleep(Duration::from_millis(5)).await };
            self.app.runtime.block_on(wait);
        }
    }

    /// Every text that is still there.
    pub(super) fn all_texts(&self) -> Vec<String> {
        all_texts(self.item())
    }
}

pub(super) fn all_texts(item: &HeldWork) -> Vec<String> {
    let HeldKind::Result { text, draft, .. } = &item.kind else {
        panic!("not a result");
    };
    let newer = draft.newer.iter().map(|version| version.text.clone());
    std::iter::once(text.clone()).chain(newer).collect()
}

pub(super) fn letter_key(c: char) -> Key {
    Key::from_name(&c.to_ascii_uppercase().to_string()).unwrap_or(Key::Space)
}

/// What a press sends: the key, and right behind it the text it writes.
pub(super) fn down(
    key: Key,
    physical_key: Option<Key>,
    modifiers: Modifiers,
    text: &str,
) -> Vec<Event> {
    let mut events = vec![Event::Key {
        key,
        physical_key,
        pressed: true,
        repeat: false,
        modifiers,
    }];
    if !text.is_empty() {
        events.push(Event::Text(text.into()));
    }
    events
}

// ---------------------------------------------------------------------
// Enter and Esc
// ---------------------------------------------------------------------

#[test]
fn edit_and_copy_by_keyboard_alone() {
    let mut review = Review::of("Hello Tom");
    review.letter('e');
    assert!(review.editing());
    review.press(Key::End, "");
    review.write("my");
    assert_eq!(review.text(), "Hello Tommy", "the letters are typed");
    review.press(Key::Enter, "");
    review.write("bye");
    assert_eq!(review.text(), "Hello Tommy\nbye", "Enter is a new line");
    assert!(review.copied().is_empty());

    review.command_enter();
    assert_eq!(review.copied(), ["Hello Tommy\nbye"]);
    assert!(matches!(review.app.app_state, AppState::Idle));
}

#[test]
fn esc_closes_the_editor_and_only_the_next_one_the_window() {
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    // Held: its repeats don't go on to the window.
    for _ in 0..5 {
        review.frame(vec![key_event(Key::Escape, true, Modifiers::NONE)]);
    }
    assert!(!review.editing());
    assert_eq!(review.text(), "xHello", "the edit stays");
    review.frame(vec![key_event(Key::Escape, false, Modifiers::NONE)]);

    review.press(Key::Enter, "");
    assert_eq!(review.copied(), ["xHello"], "Enter copies again");

    let mut review = Review::of("Hello");
    review.escape();
    assert_eq!(held_kinds(&review.app), ["result"]);
}

/// Enter copies unless a button or the editor has the focus, whatever was
/// clicked before.
#[test]
fn enter_copies_after_every_way_to_get_there() {
    type Step = fn(&mut Review);
    let ways: [(&str, Step); 7] = [
        ("nothing", |_| {}),
        ("the editor closed by Esc", |r| {
            r.letter('e');
            r.write("x");
            r.escape();
        }),
        ("the editor closed by its button", |r| {
            r.click("Edit");
            r.write("x");
            r.click("Edit");
        }),
        ("the editor open, but not focused", |r| {
            r.letter('e');
            r.write("x");
            r.click("Source");
        }),
        ("the previous version by letter", |r| {
            r.letter('e');
            r.write("x");
            r.escape();
            r.letter('b');
        }),
        ("the previous version by its button", |r| {
            r.letter('e');
            r.write("x");
            r.click("Previous version");
        }),
        ("the source opened and closed", |r| {
            r.click("Source");
            r.click("Source");
        }),
    ];
    for (way, step) in ways {
        let mut review = Review::of("Hello");
        step(&mut review);
        let shown = review.text().to_string();
        assert!(review.copied().is_empty(), "{way}: nothing copied yet");
        review.press(Key::Enter, "");
        assert_eq!(review.copied(), [shown], "{way}");
    }
}

#[test]
fn an_empty_text_is_not_copied() {
    let mut review = Review::of("a");
    review.letter('e');
    review.press(Key::Delete, "");
    assert_eq!(review.text(), "");
    review.command_enter();
    review.escape();
    review.press(Key::Enter, "");
    assert!(review.copied().is_empty());
    assert_eq!(review.all_texts(), ["a", ""]);

    // From the list neither: Review opens, with the way back.
    review.escape();
    let id = review.app.held[0].id;
    review.app.open_held_list(false);
    review
        .app
        .apply_held_list_outcome(&review.ctx, HeldListOutcome::Copy(id));
    review.frame(vec![]);
    assert!(review.copied().is_empty());
    review.pause(500);
    review.letter('b');
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), ["a"]);
}

// ---------------------------------------------------------------------
// Letters
// ---------------------------------------------------------------------

/// Ctrl+S after editing is a habit, not a wish for another text.
#[test]
fn letters_with_a_modifier_do_nothing() {
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    review.escape();
    let before = review.item().clone();
    for modifiers in [
        Modifiers::CTRL,
        Modifiers::COMMAND,
        Modifiers::MAC_CMD | Modifiers::COMMAND,
        Modifiers::ALT,
        Modifiers::SHIFT,
        Modifiers::CTRL | Modifiers::ALT,
    ] {
        for letter in ['c', 'e', 's', 'f', 'b'] {
            let key = letter_key(letter);
            // Some systems send the text as well.
            for text in ["", &letter.to_string(), &letter.to_uppercase().to_string()] {
                review.frame(down(key, None, modifiers, text));
                // Ctrl is let go first: the letter repeats without it.
                for _ in 0..3 {
                    review.frame(down(key, None, Modifiers::NONE, &letter.to_string()));
                }
                review.frame(vec![key_event(key, false, Modifiers::NONE)]);
                assert!(!review.editing(), "{modifiers:?} {letter}");
                assert_eq!(review.text(), before.text().unwrap());
                assert_eq!(review.all_texts(), all_texts(&before));
            }
        }
    }
    assert!(review.copied().is_empty());
}

/// What the key writes counts, not where it is.
#[test]
fn a_letter_is_what_the_key_writes() {
    let opens = |key, physical, text: &str| {
        let mut review = Review::of("Hello");
        review.frame(down(key, Some(physical), Modifiers::NONE, text));
        review.frame(vec![]);
        review.editing()
    };
    assert!(opens(Key::E, Key::E, "e"));
    assert!(opens(Key::E, Key::E, "E"), "Caps Lock");
    assert!(opens(Key::E, Key::D, "e"), "Dvorak");
    assert!(!opens(Key::Period, Key::E, "."), "Dvorak, where E is");
    // No Latin letters: the place, as for Ctrl+C.
    assert!(opens(Key::E, Key::E, "у"));
    // AltGr isn't among the modifiers on Linux.
    assert!(!opens(Key::E, Key::E, "€"));
    assert!(!opens(Key::E, Key::E, "ę"));
    // A dead key writes nothing yet.
    assert!(!opens(Key::E, Key::E, ""));
}

/// The key that opens the editor is still down when the field has the
/// focus. It types nothing until it was released, however long the system
/// waits before it repeats.
#[test]
fn a_held_e_types_nothing() {
    for physical in [Key::E, Key::D] {
        let mut review = Review::of("Hello");
        let press = down(Key::E, Some(physical), Modifiers::NONE, "e");
        for _ in 0..60 {
            review.frame(press.clone());
        }
        assert!(review.editing());
        assert_eq!(review.text(), "Hello");
        let release = Event::Key {
            key: Key::E,
            physical_key: Some(physical),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        review.frame(vec![release]);
        review.frame(press.clone());
        assert_eq!(review.text(), "eHello", "typed after its release");
    }
}

/// A letter held since before the window showed the result.
#[test]
fn a_letter_held_from_the_progress_window_does_nothing() {
    let (_dir, mut app, _desktop) = new_app();
    let ctx = super::flow_tests::ctx();
    translating(&mut app, job("Hallo", true), true);
    let held = down(Key::E, None, Modifiers::NONE, "e");
    frame(&mut app, &ctx, held.clone());
    let mut input = egui::RawInput {
        events: held.clone(),
        ..Default::default()
    };
    app.preprocess_input(&mut input);
    finish(&mut app, Ok("Hello".into()));
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
    for _ in 0..5 {
        frame(&mut app, &ctx, held.clone());
    }
    let AppState::ShowingResult { item, .. } = &app.app_state else {
        panic!("no Review: {}", app.app_state.label());
    };
    assert!(!item.is_edited_now());
}

/// Of a letter and Enter in one frame, the first counts. Behind the letter,
/// Enter can be the end of a word.
#[test]
fn a_letter_and_enter_in_one_frame_are_one_command() {
    let letter = || down(Key::E, None, Modifiers::NONE, "e");
    let mut review = Review::of("Hello");
    review.frame([vec![enter(true)], letter()].concat());
    assert_eq!(review.copied(), ["Hello"]);

    let mut review = Review::of("Hello");
    review.frame([letter(), vec![enter(true)]].concat());
    assert!(review.copied().is_empty());
    assert!(review.editing());
    review.frame(vec![enter(false)]);
    assert_eq!(review.text(), "Hello");
}

/// The result appears while somebody writes: what they end with Enter is
/// not this text. But who waited for it copies it at once.
#[test]
fn enter_copies_at_once_but_not_for_somebody_who_types() {
    let appear = |typed: &str, before: u64, after: u64| {
        let (dir, mut app, desktop) = new_app();
        translating(&mut app, job("Hallo", true), true);
        let ctx = super::flow_tests::ctx();
        frame(&mut app, &ctx, vec![]);
        app.key_arming.let_pass(Duration::from_secs(5));
        for c in typed.chars() {
            let key = letter_key(c);
            frame(
                &mut app,
                &ctx,
                down(key, None, Modifiers::NONE, &c.to_string()),
            );
            frame(&mut app, &ctx, vec![key_event(key, false, Modifiers::NONE)]);
        }
        app.key_arming.let_pass(Duration::from_millis(before));
        finish(&mut app, Ok("Hello".into()));
        let mut review = Review {
            _dir: dir,
            app,
            desktop,
            ctx,
        };
        review.frame(vec![]);
        review.app.key_arming.let_pass(Duration::from_millis(after));
        review
    };
    for (typed, before, after, copies) in [
        ("", 0, 0, true),
        ("", 1_000, 0, true),
        ("wor", 100, 100, false),
        ("wor", 0, 400, false),
        ("wor", 400, 0, false),
        ("wor", 300, 300, true),
        ("wor", 600, 0, true),
    ] {
        let mut review = appear(typed, before, after);
        review.press(Key::Enter, "");
        let case = format!("{typed:?} {before} {after}");
        if copies {
            assert_eq!(review.copied(), ["Hello"], "{case}");
            continue;
        }
        assert!(review.copied().is_empty(), "{case}");
        // The window says so, and the next one copies.
        let labels = review.labels();
        let hint = labels.iter().any(|label| label.contains("after a pause"));
        assert!(hint, "{case}: {labels:?}");
        review.pause(500);
        review.press(Key::Enter, "");
        assert_eq!(review.copied(), ["Hello"], "{case}");
    }

    // A letter that did something is no typing, and typing here counts, too.
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    review.letter('c');
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), [RIGHT]);
    let mut review = Review::of("Hello");
    review.letter('x');
    review.press(Key::Enter, "");
    assert!(review.copied().is_empty());
}

// ---------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------

const BOLD: &str = "<b>Hel</b>lo";

/// The result of a text that is partly bold.
fn formatted(html: Option<&str>) -> Review {
    let mut job = job("Hallo", true);
    job.markup = crate::markup::parse("<p><b>Hal</b>lo</p>", "Hallo").map(Arc::new);
    assert!(job.markup.is_some());
    let reply = Translated {
        text: "Hello".into(),
        html: html.map(String::from),
        ..Translated::default()
    };
    Review::of_reply(job, reply)
}

fn says_plain(review: &mut Review) -> bool {
    let labels = review.labels();
    labels.iter().any(|l| l == "Copies without formatting")
}

/// A reply is copied with its formatting, whatever way is taken. What the
/// user or the service makes of it has none, and the window says so.
#[test]
fn only_the_reply_as_it_came_keeps_its_formatting() {
    let edit = |review: &mut Review| {
        review.letter('e');
        review.write("x");
    };
    let shorten = |review: &mut Review| {
        review.letter('s');
        review.answer(Ok("Hi"));
        review.pause(500);
    };
    type Step<'a> = &'a dyn Fn(&mut Review);
    let ways: [(&str, Step, &str); 9] = [
        ("as it came", &|_| {}, "Hello"),
        ("the editor open", &|r| r.letter('e'), "Hello"),
        ("in the editor", &edit, "xHello"),
        (
            "typed and deleted",
            &|r| {
                edit(r);
                r.press(Key::Backspace, "");
            },
            "Hello",
        ),
        (
            "edited",
            &|r| {
                edit(r);
                r.escape();
            },
            "xHello",
        ),
        (
            "edited, and back",
            &|r| {
                edit(r);
                r.escape();
                r.letter('b');
            },
            "Hello",
        ),
        ("refined", &shorten, "Hi"),
        (
            "refined, and back",
            &|r| {
                shorten(r);
                r.letter('b');
            },
            "Hello",
        ),
        (
            "refined, back and there again",
            &|r| {
                shorten(r);
                r.letter('b');
                r.letter('b');
            },
            "Hi",
        ),
    ];
    let copies: [Way; 4] = [
        ("Enter", |r| {
            if r.editing() {
                r.escape();
            }
            r.press(Key::Enter, "");
        }),
        ("Ctrl+Enter", |r| match r.editing() {
            true => r.command_enter(),
            false => r.press(Key::Enter, ""),
        }),
        ("Copy", |r| r.click("Copy")),
        ("held work", |r| {
            let ctx = r.ctx.clone();
            native_close(&mut r.app, &ctx);
            let copy = HeldListOutcome::Copy(r.app.held[0].id);
            r.app.open_held_list(false);
            r.app.apply_held_list_outcome(&ctx, copy);
        }),
    ];
    for (way, step, text) in ways {
        for (how, copy) in copies {
            let case = format!("{way}, {how}");
            let mut review = formatted(Some(BOLD));
            step(&mut review);
            review.pause(500);
            let html = (text == "Hello").then_some(BOLD);
            assert_eq!(review.text(), text, "{case}");
            assert_eq!(review.item().html(), html, "{case}");
            assert_eq!(says_plain(&mut review), html.is_none(), "{case}");
            copy(&mut review);
            assert_eq!(review.copied(), [text], "{case}");
            let on_clipboard = review.desktop.lock().unwrap().html.clone();
            assert_eq!(on_clipboard.as_deref(), html, "{case}");
        }
    }
}

/// Only who had formatting misses it.
#[test]
fn the_window_says_if_the_formatting_is_lost() {
    assert!(says_plain(&mut formatted(None)));
    let mut review = Review::of("Hello");
    assert!(!says_plain(&mut review));
    review.letter('e');
    review.write("x");
    assert!(!says_plain(&mut review));
    // It was too complex from the start.
    let mut job = job("Hallo", true);
    job.misses_formatting = true;
    assert!(says_plain(&mut Review::of_job(job, "Hello")));
}

/// The service gets the text on screen, with nothing in it that isn't.
#[test]
fn a_formatted_text_is_changed_without_its_tags() {
    let mut review = formatted(Some(BOLD));
    review.letter('s');
    let AppState::Translating { job, .. } = &review.app.app_state else {
        panic!("{}", review.app.app_state.label());
    };
    assert_eq!(job.source_text, "Hello");
    assert!(job.markup.is_none() && !job.misses_formatting);
    // Whatever comes back.
    let ctx = review.ctx.clone();
    let outcome = super::translation::TranslationOutcome {
        result: Ok(Translated {
            text: "Hi".into(),
            html: Some("<b>Hi</b>".into()),
            ..Translated::default()
        }),
        gen: review.app.dispatch_gen,
        job: job.clone(),
        target: None,
    };
    review.app.handle_translation_done(outcome, &ctx);
    review.frame(vec![]);
    assert_eq!((review.text(), review.item().html()), ("Hi", None));
    assert!(says_plain(&mut review));
}

/// What was changed is told by the words, never by the tags.
#[test]
fn the_changes_of_a_formatted_text_have_no_tags() {
    let source = "I has went home yesterday.";
    let html = "<p>I <b>has went</b> home yesterday.</p>";
    let mut job = grammar(source);
    job.markup = crate::markup::parse(html, source).map(Arc::new);
    assert!(job.markup.is_some());
    let reply = Translated {
        text: "I went home yesterday.".into(),
        html: Some("I <b>went</b> home yesterday.".into()),
        ..Translated::default()
    };
    let mut review = Review::of_reply(job, reply);
    assert!(review.shows_changes());
    let labels = review.labels();
    assert!(labels.iter().any(|label| label.contains("1 change")));
    assert!(!labels.iter().any(|label| label.contains(['<', '>'])));
}

// ---------------------------------------------------------------------
// Input methods
// ---------------------------------------------------------------------

/// Enter accepts a candidate, Esc takes the composition back: neither
/// belongs to the window.
#[test]
fn an_input_method_has_the_keys_while_it_writes() {
    let preedit = |text: &str| {
        Event::Ime(ImeEvent::Preedit {
            text: text.into(),
            active_range_chars: None,
        })
    };
    let mut review = Review::of("です");
    review.letter('e');
    review.frame(vec![preedit("かいぎ")]);
    // The Enter that accepts may come with the text, in either order.
    review.frame(vec![
        Event::Ime(ImeEvent::Commit("会議".into())),
        enter(true),
    ]);
    review.frame(vec![enter(false)]);
    assert_eq!(review.text(), "会議です");
    assert!(review.editing() && review.copied().is_empty());

    review.frame(vec![preedit("かい")]);
    review.frame(vec![
        preedit(""),
        key_event(Key::Escape, true, Modifiers::NONE),
    ]);
    review.frame(vec![key_event(Key::Escape, false, Modifiers::NONE)]);
    assert!(review.editing(), "Esc only took the composition back");
    review.write("a");
    assert_eq!(
        review.text(),
        "会議aです",
        "and the field still has the focus"
    );

    // Cmd+Enter that arrives with the input method's own events is its own.
    review.frame(vec![preedit("かい")]);
    let mut events = vec![preedit("かいぎ")];
    events.extend(down(Key::Enter, None, Modifiers::COMMAND, ""));
    review.frame(events);
    assert!(review.copied().is_empty());
}

// ---------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------

#[test]
fn b_goes_back_and_forth_and_loses_nothing() {
    let mut review = Review::of("Hello");
    review.letter('b');
    assert_eq!(review.text(), "Hello", "nothing to go back to");
    review.pause(1_500);
    review.letter('e');
    review.write("x");
    review.escape();
    review.letter('b');
    assert_eq!(review.text(), "Hello");
    review.letter('b');
    assert_eq!(review.text(), "xHello");
    review.letter('b');
    review.pause(500);

    // An edit of the older version becomes the newest, and what it was made
    // from comes before it.
    review.letter('e');
    review.write("y");
    review.escape();
    assert_eq!(review.text(), "yHello");
    assert_eq!(review.all_texts(), ["Hello", "xHello", "yHello"]);
    review.letter('b');
    assert_eq!(review.text(), "Hello");
    review.click("Previous version");
    assert_eq!(review.text(), "xHello", "the other one is still there");
    review.pause(500);
    review.letter('b');
    review.letter('b');
    assert_eq!(review.text(), "xHello", "B twice changes nothing");
}

// ---------------------------------------------------------------------
// Somebody types on
// ---------------------------------------------------------------------

/// Written for another app or without looking, while the request runs and
/// on into Review: nothing of it sends, edits or switches anything.
#[test]
fn text_that_somebody_types_on_presses_nothing() {
    // Each letter that has a button comes first once.
    for text in ["thanks for the reply", "best cases", "some offer", "fees"] {
        for in_progress in 1..text.len() {
            for gap in [30, 120, 400] {
                let (dir, mut app, desktop) = new_app();
                translating(&mut app, grammar(WRONG), true);
                let ctx = super::flow_tests::ctx();
                let mut review = Review {
                    _dir: dir,
                    app,
                    desktop,
                    ctx,
                };
                review.frame(vec![]);
                let (before, after) = text.split_at(in_progress);
                for c in before.chars() {
                    review.write(&c.to_string());
                    review.pause(gap);
                }
                finish(&mut review.app, Ok(RIGHT.into()));
                review.frame(vec![]);
                let gen = review.app.dispatch_gen;
                for c in after.chars() {
                    review.write(&c.to_string());
                    review.pause(gap);
                }
                let case = format!("{before}|{after}, {gap} ms");
                assert_eq!(review.app.dispatch_gen, gen, "{case}");
                assert_eq!(review.all_texts(), [RIGHT], "{case}");
                assert!(!review.editing() && review.shows_changes(), "{case}");
            }
        }
    }
}

/// A letter arrives together with the result. It is dropped, and it is one
/// of a word all the same.
#[test]
fn a_letter_in_the_frame_of_the_result_counts_as_typed() {
    let (dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", true), true);
    let ctx = super::flow_tests::ctx();
    frame(&mut app, &ctx, vec![]);
    let mut input = egui::RawInput {
        events: down(Key::T, None, Modifiers::NONE, "t"),
        ..Default::default()
    };
    app.preprocess_input(&mut input);
    finish(&mut app, Ok("Hello".into()));
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
    let mut review = Review {
        _dir: dir,
        app,
        desktop,
        ctx,
    };
    review.pause(120);
    review.letter('e');
    assert!(!review.editing());
}

/// The window comes to the front between two letters for another app.
#[test]
fn text_for_the_app_before_presses_nothing() {
    for gap in [30, 120, 400] {
        let mut review = Review::of_job(grammar(WRONG), RIGHT);
        review.pause(5_000);
        for focused in [false, true] {
            review.frame(vec![Event::WindowFocused(focused)]);
        }
        let gen = review.app.dispatch_gen;
        for c in "scenes before".chars() {
            review.pause(gap);
            review.write(&c.to_string());
        }
        assert_eq!(review.app.dispatch_gen, gen);
        assert!(!review.editing() && review.shows_changes(), "{gap}");
    }
}

/// Who presses one button after the other isn't slowed down.
#[test]
fn letters_that_press_buttons_need_no_pause() {
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    review.letter('c');
    assert!(!review.shows_changes());
    review.letter('c');
    assert!(review.shows_changes());
    review.letter('e');
    assert!(review.editing());
    review.write("x");
    review.escape();
    review.letter('b');
    assert_eq!(review.text(), RIGHT, "right after the editor");
    review.letter('b');
    assert_ne!(review.text(), RIGHT, "and back again");
    review.pause(500);
    let gen = review.app.dispatch_gen;
    review.letter('s');
    assert!(review.app.dispatch_gen > gen);
}

type Way = (&'static str, fn(&mut Review));

/// The ways to get another text on screen, for one that has an edit.
fn ways_to_another_text() -> [Way; 5] {
    let answer = |review: &mut Review| {
        let gen = review.app.dispatch_gen;
        review.letter('s');
        assert!(review.app.dispatch_gen > gen);
        review.answer(Ok("Hi"));
    };
    [
        ("a refinement", answer),
        ("a cancelled one", |review| {
            review.letter('s');
            review.escape();
        }),
        ("held work", |review| {
            let ctx = review.ctx.clone();
            native_close(&mut review.app, &ctx);
            let id = review.app.held[0].id;
            review.app.open_held_list(false);
            review.frame(vec![]);
            let open = HeldListOutcome::Show(id);
            review.app.apply_held_list_outcome(&ctx, open);
        }),
        ("B", |review| review.letter('b')),
        ("the button", |review| review.click("Previous version")),
    ]
}

/// Whoever goes on typing after a pause doesn't know yet that there is
/// another text.
#[test]
fn letters_wait_when_another_text_appears() {
    for (name, show) in ways_to_another_text() {
        for (wait, sends) in [(0, false), (400, false), (500, true)] {
            let mut review = Review::of("Hello");
            review.letter('e');
            review.write("x");
            review.escape();
            review.pause(5_000);
            show(&mut review);
            review.app.last_translation_at = None;
            review.frame(vec![]);
            assert_eq!(review.app.app_state.label(), "showing_result", "{name}");
            review.pause(wait);
            let gen = review.app.dispatch_gen;
            review.letter('s');
            assert_eq!(review.app.dispatch_gen > gen, sends, "{name}, {wait}");
        }
    }
    // In the frame after B, which is the first with the other text.
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    review.escape();
    review.pause(5_000);
    let gen = review.app.dispatch_gen;
    review.frame(down(Key::B, None, Modifiers::NONE, "b"));
    review.frame(down(Key::S, None, Modifiers::NONE, "s"));
    assert_eq!(review.text(), "Hello");
    assert_eq!(review.app.dispatch_gen, gen);

    // The first result: `Review::of` waits by itself.
    let (dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", true), true);
    let ctx = super::flow_tests::ctx();
    frame(&mut app, &ctx, vec![]);
    app.key_arming.let_pass(Duration::from_secs(5));
    finish(&mut app, Ok("Hello".into()));
    let mut review = Review {
        _dir: dir,
        app,
        desktop,
        ctx,
    };
    review.frame(vec![]);
    review.pause(400);
    review.letter('e');
    assert!(!review.editing());
}

/// The app was busy, and all of a word comes at once.
#[test]
fn only_the_first_key_of_a_batch_is_a_command() {
    for (word, edits) in [("ae", false), ("5e", false), (" e", false), ("ea", true)] {
        let mut review = Review::of("Hello");
        review.pause(3_000);
        let events = word.chars().flat_map(|c| {
            let key = if c == ' ' { Key::Space } else { letter_key(c) };
            down(key, None, Modifiers::NONE, &c.to_string())
        });
        review.frame(events.collect());
        assert_eq!(review.editing(), edits, "{word}");
    }
}

/// S is off for an empty or a very long text. Who presses it looks at this
/// window all the same.
#[test]
fn a_letter_whose_button_is_off_blocks_nothing() {
    let mut review = Review::of(&"word ".repeat(5_000));
    let gen = review.app.dispatch_gen;
    review.letter('s');
    review.letter('e');
    assert!(review.editing());
    assert_eq!(review.app.dispatch_gen, gen);
}

/// A letter that did nothing is explained for as long as they do nothing.
#[test]
fn the_window_says_why_a_letter_does_nothing() {
    let mut review = Review::of("Hello");
    let hint = |review: &mut Review| review.labels().iter().any(|l| l.contains("after a pause"));
    review.letter('x');
    assert!(!hint(&mut review), "X never does anything");
    review.letter('e');
    assert!(!review.editing());
    assert!(hint(&mut review));
    review.pause(1_500);
    assert!(!hint(&mut review));
    review.letter('e');
    assert!(review.editing());
}

/// The system reports a copy instead of the C: with Ctrl let go first, the
/// rest of the press is no C of its own.
#[test]
fn ctrl_c_never_switches_the_changes() {
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    review.frame(vec![Event::Copy]);
    for repeat in 0..20 {
        review.pause(if repeat == 0 { 1_800 } else { 80 });
        review.frame(down(Key::C, None, Modifiers::NONE, "c"));
        assert!(review.shows_changes());
    }
    review.frame(vec![key_event(Key::C, false, Modifiers::NONE)]);
    review.pause(1_500);
    review.letter('c');
    assert!(!review.shows_changes());
}

/// The release of a letter that got lost doesn't leave its key dead.
#[test]
fn a_lost_release_ends_with_the_next_key() {
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    review.frame(down(Key::C, None, Modifiers::NONE, "c"));
    assert!(!review.shows_changes());
    review.frame(down(Key::ArrowDown, None, Modifiers::NONE, ""));
    review.frame(down(Key::C, None, Modifiers::NONE, "c"));
    assert!(review.shows_changes());
    // Or when it was silent for longer than any system waits.
    review.pause(1_900);
    review.frame(down(Key::C, None, Modifiers::NONE, "c"));
    assert!(review.shows_changes(), "that can be a held key");
    review.pause(2_100);
    review.frame(down(Key::C, None, Modifiers::NONE, "c"));
    assert!(!review.shows_changes());
}

/// Each time the editor was open is a version, and Undo isn't needed.
#[test]
fn an_edit_is_not_overwritten_by_the_next_one() {
    let mut review = Review::of("Hello");
    for text in ["x", "y"] {
        review.letter('e');
        review.write(text);
        review.escape();
    }
    assert_eq!(review.all_texts(), ["Hello", "xHello", "yxHello"]);
    review.letter('b');
    assert_eq!(review.text(), "xHello");
}

/// The editor has one character for the end of a line.
#[test]
fn an_edited_text_has_no_stray_line_ends() {
    let mut review = Review::of("one\r\ntwo");
    review.letter('e');
    review.escape();
    assert_eq!(review.all_texts(), ["one\r\ntwo"], "looking is no edit");
    review.letter('e');
    review.press(Key::End, "");
    review.write("x");
    review.press(Key::Delete, "");
    review.command_enter();
    assert_eq!(review.copied(), ["onextwo"]);
}

/// Put away while it is edited: the next time it is there to be read, and an
/// edit that was taken back is none.
#[test]
fn a_held_result_is_no_longer_in_the_editor() {
    for (typed, versions) in [("x", 2), ("", 1)] {
        let mut review = Review::of("Hello");
        review.letter('e');
        review.write("x");
        if typed.is_empty() {
            review.press(Key::Backspace, "");
        }
        let item = review.item().clone();
        review.app.hold(item);
        let held = &review.app.held[0];
        assert!(!held.is_edited_now());
        assert_eq!(all_texts(held).len(), versions);
    }
}

/// Whoever doesn't see the text hears that there is another one.
#[test]
fn a_screen_reader_is_told_what_is_shown() {
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    fn said(review: &mut Review) -> String {
        let live = review.nodes(|node| {
            let live = node.live() == Some(egui::accesskit::Live::Polite);
            live.then(|| node.label()).flatten()
        });
        let [said] = live.as_slice() else {
            panic!("{live:?}");
        };
        said.clone()
    }
    assert_eq!(said(&mut review), "Fix grammar, 1 change");
    review.letter('c');
    assert_eq!(said(&mut review), "Fix grammar");
    review.letter('e');
    review.write("x");
    review.escape();
    assert_eq!(said(&mut review), "Your edit");
    review.letter('b');
    assert_eq!(said(&mut review), "Fix grammar");
}

/// A window manager can take the keyboard to move the window. That is no
/// click on another one.
#[test]
fn moving_the_window_does_not_close_it() {
    // Its empty part.
    const HEADER: egui::Pos2 = egui::pos2(400.0, 20.0);
    let press = |pressed| Event::PointerButton {
        pos: HEADER,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let focus = |review: &mut Review, focused: bool, time: f64| {
        let input = egui::RawInput {
            focused,
            time: Some(time),
            ..Default::default()
        };
        let app = &mut review.app;
        let ctx = &review.ctx;
        let mut output = ctx.run_pass(input, |ctx| app.handle_focus_change(ctx));
        output.textures_delta.clear();
    };
    for (lost_after, stays) in [(0.1, true), (1.5, false)] {
        let mut review = Review::of("Hello");
        focus(&mut review, true, 100.0);
        review.frame(vec![Event::PointerMoved(HEADER)]);
        review.frame(vec![press(true)]);
        let now = review.ctx.input(|i| i.time);
        focus(&mut review, true, now + 0.05);
        focus(&mut review, false, now + lost_after);
        let shows = |review: &Review| review.app.app_state.label() == "showing_result";
        assert_eq!(shows(&review), stays, "{lost_after}");
        if stays {
            // As long as it takes. Afterwards, everything is as before.
            focus(&mut review, false, now + 60.0);
            assert!(shows(&review));
            focus(&mut review, true, now + 61.0);
            focus(&mut review, false, now + 61.1);
            assert!(!shows(&review));
        }
        assert_eq!(held_kinds(&review.app), ["result"]);
    }
}

/// Two versions can have the same name, and no key does nothing in silence.
#[test]
fn a_screen_reader_hears_of_every_version_and_of_letters_that_wait() {
    let mut review = Review::of("Hello");
    let says = |review: &mut Review, text: &str| {
        let live = review.nodes(|node| {
            let live = node.live() == Some(egui::accesskit::Live::Polite);
            live.then(|| node.label()).flatten()
        });
        live.iter().any(|label| label == text)
    };
    for said in ["Shorter", "Shorter, version 3"] {
        assert!(!says(&mut review, said));
        review.app.last_translation_at = None;
        review.letter('s');
        review.answer(Ok("Hi"));
        review.pause(500);
        assert!(says(&mut review, said), "{said}");
    }
    let waits = "Letters work after a pause";
    review.letter('x');
    assert!(!says(&mut review, waits));
    review.letter('e');
    assert!(says(&mut review, waits));
    review.pause(1_500);
    assert!(!says(&mut review, waits));
}

/// Undo in the editor never brings back the text of another version.
#[test]
fn undo_stays_within_a_version() {
    let undo = |review: &mut Review| {
        review.frame(down(Key::Z, None, Modifiers::COMMAND, ""));
        review.frame(vec![key_event(Key::Z, false, Modifiers::COMMAND)]);
    };
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    review.escape();
    review.letter('b');
    review.pause(500);
    review.letter('e');
    review.write("y");
    for _ in 0..5 {
        undo(&mut review);
    }
    assert_eq!(review.text(), "Hello");
    review.escape();
    assert_eq!(review.all_texts(), ["Hello", "xHello"]);
}

/// The keyboard focus stays on a button when the pressed one disappears:
/// with it nowhere, pressing Enter once more would copy.
#[test]
fn going_back_by_enter_on_the_button_never_copies() {
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    review.escape();
    tab_to(&mut review.app, &review.ctx, "Previous version");
    review.press(Key::Enter, "");
    assert_eq!(review.text(), "Hello");
    let focused = frame_focus(&mut review.app, &review.ctx, vec![]);
    assert_eq!(focused.as_deref(), Some("Your edits"));
    review.press(Key::Enter, "");
    assert_eq!(review.text(), "xHello");
    let focused = frame_focus(&mut review.app, &review.ctx, vec![]);
    assert_eq!(focused.as_deref(), Some("Previous version"));
    assert!(review.copied().is_empty());
}

// ---------------------------------------------------------------------
// Changes
// ---------------------------------------------------------------------

const WRONG: &str = "I has went to the office.";
const RIGHT: &str = "I went to the office.";

fn grammar(source: &str) -> super::held::Job {
    super::held::Job {
        action: crate::translator::Action::FixGrammar,
        action_label: "Fix grammar".into(),
        ..job(source, true)
    }
}

/// What was corrected is on screen, and Enter copies the result without the
/// words that are struck out.
#[test]
fn enter_copies_the_result_from_the_changes() {
    let spoken = "1 change. I removed “has” went to the office.".to_string();
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    assert!(review.shows_changes());
    let labels = review.labels();
    assert!(labels.contains(&spoken), "{labels:?}");
    review.press(Key::Enter, "");
    assert_eq!(review.copied(), [RIGHT]);

    // The letter switches to the text and back.
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    review.letter('c');
    assert!(!review.shows_changes());
    let labels = review.labels();
    assert!(labels.iter().any(|label| label == RIGHT), "{labels:?}");
    review.letter('c');
    assert!(review.labels().contains(&spoken));
}

/// Ctrl+C copies selected text, and here there is none.
#[test]
fn copying_a_selection_of_the_changes_copies_nothing() {
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    let drag = |review: &mut Review| {
        let at = |x: f32, y: f32| egui::pos2(x, y);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        review.frame(vec![Event::PointerMoved(at(40.0, 105.0))]);
        review.frame(vec![button(at(40.0, 105.0), true)]);
        review.frame(vec![Event::PointerMoved(at(400.0, 160.0))]);
        review.frame(vec![button(at(400.0, 160.0), false)]);
        let input = egui::RawInput {
            events: vec![Event::Copy],
            ..Default::default()
        };
        let mut output = review.ctx.run_ui(input, |ui| review.app.render(ui));
        output.textures_delta.clear();
        output.platform_output.commands.iter().any(
            |command| matches!(command, egui::OutputCommand::CopyText(text) if !text.is_empty()),
        )
    };
    assert!(!drag(&mut review));
    review.letter('c');
    assert!(drag(&mut review), "the text itself can be selected");
    review.letter('c');
    assert!(!drag(&mut review), "and its selection doesn't stay");
}

/// The editor opens on the text, and the changes come back with the edits.
#[test]
fn editing_from_the_changes() {
    let mut review = Review::of_job(grammar(WRONG), RIGHT);
    review.letter('e');
    assert!(review.editing());
    review.write("c");
    assert_eq!(review.text(), format!("c{RIGHT}"), "C is typed");
    review.escape();
    assert!(review.shows_changes());
    let labels = review.labels();
    let spoken = "1 change. “I has” replaced with “cI” went to the office.";
    assert!(labels.iter().any(|label| label == spoken), "{labels:?}");

    // The button closes the editor as well.
    review.letter('e');
    review.click("Changes");
    assert!(!review.editing() && review.shows_changes());
}

#[test]
fn a_translation_has_no_changes_to_show() {
    let mut review = Review::of("Hello");
    review.letter('c');
    assert!(!review.shows_changes());
    let labels = review.labels();
    assert!(!labels.iter().any(|label| label == "Changes"), "{labels:?}");
}

// ---------------------------------------------------------------------
// No edit is lost
// ---------------------------------------------------------------------

/// Copy after editing: the clipboard and History get the edited text, and
/// so they do later, from the list of held work.
#[test]
fn history_stores_what_was_copied() {
    for later in [false, true] {
        let mut review = Review::of("Hello");
        let store = review.keep_history();
        review.letter('e');
        review.write("x");
        if later {
            review.escape();
            review.escape();
            let [item] = review.app.held.as_slice() else {
                panic!("held: {:?}", held_kinds(&review.app));
            };
            let id = item.id;
            assert_eq!(all_texts(item), ["Hello", "xHello"]);
            let list = review.app.held_list_model(true);
            assert_eq!(list.items[0].snippet, "xHello", "the list shows it too");
            review.app.open_held_list(false);
            review
                .app
                .apply_held_list_outcome(&review.ctx, HeldListOutcome::Copy(id));
        } else {
            review.command_enter();
        }
        assert_eq!(review.copied(), ["xHello"]);

        let entries = review.history(&store);
        let results: Vec<_> = entries
            .iter()
            .map(|entry| entry.result.as_deref().map(String::as_str))
            .collect();
        assert_eq!(results, [Some("xHello")]);
    }
}

/// Another app gets the focus: the open editor stays, like Custom, and
/// without it the result is held.
#[test]
fn blur_keeps_the_editor_and_holds_a_result_that_is_only_shown() {
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    blur(&mut review.app);
    assert!(review.editing());
    assert_eq!(review.text(), "xHello");
    assert_eq!(review.app.last_sent_on_top, Some(false), "not over others");
    focus(&mut review.app, true);
    assert_eq!(review.app.last_sent_on_top, Some(true));

    review.escape();
    blur(&mut review.app);
    let [item] = review.app.held.as_slice() else {
        panic!("held: {:?}", held_kinds(&review.app));
    };
    assert_eq!(item.text(), Some("xHello"));
}

/// Whatever would replace or close the window while a text is edited.
#[test]
fn nothing_else_takes_an_open_editor_away() {
    type Way = fn(&mut ClipApp, &egui::Context);
    let ways: [(&str, Way); 6] = [
        ("the main shortcut", |app, ctx| {
            app.on_hotkey(ctx, HotkeyAction::Prompt);
        }),
        ("select and replace", |app, ctx| {
            app.on_hotkey(ctx, HotkeyAction::Replace);
        }),
        ("Quit", |app, ctx| app.request_quit(ctx)),
        ("History", |app, ctx| app.summon_history(ctx)),
        ("held work", |app, ctx| app.dispatch_open_held(ctx)),
        ("closing the window", |app, ctx| native_close(app, ctx)),
    ];
    for (way, run) in ways {
        let mut review = Review::of("Hello");
        review.desktop.lock().unwrap().text = Some("another text".into());
        review.letter('e');
        review.write("x");
        let ctx = review.ctx.clone();
        run(&mut review.app, &ctx);
        let texts = match &review.app.app_state {
            AppState::ShowingResult { item, .. } => all_texts(item),
            _ => all_texts(&review.app.held[0]),
        };
        assert_eq!(texts, ["Hello", "xHello"], "{way}");
        assert!(!review.app.quitting, "{way}");
        assert!(review.copied().is_empty(), "{way}");
    }
}

/// Typing and a click on Copy that reach the app in one frame.
#[test]
fn text_typed_in_the_frame_of_the_click_is_copied() {
    let mut review = Review::of("Hello");
    review.letter('e');
    let mut events = vec![Event::Text("x".into())];
    events.extend(down(Key::Enter, None, Modifiers::COMMAND, ""));
    review.frame(events);
    assert_eq!(review.copied(), ["xHello"]);
}

/// The clipboard is busy: the editor and the text are still there.
#[test]
fn a_failed_copy_keeps_the_edits() {
    let mut review = Review::of("Hello");
    review.letter('e');
    review.write("x");
    review.desktop.lock().unwrap().fail_writes = true;
    review.command_enter();
    assert_eq!(review.text(), "xHello");
    assert!(review.editing());
    review.write("y");
    review.desktop.lock().unwrap().fail_writes = false;
    review.command_enter();
    assert_eq!(review.copied(), ["xyHello"]);
}

// ---------------------------------------------------------------------
// The window
// ---------------------------------------------------------------------

/// It grows for what has to be seen and never jumps back while it is open.
#[test]
fn the_window_grows_and_never_shrinks_while_open() {
    let height = |review: &mut Review| {
        let ctx = review.ctx.clone();
        let app = &mut review.app;
        let mut output = ctx.run_pass(egui::RawInput::default(), |ctx| app.apply_window_size(ctx));
        output.textures_delta.clear();
        let size = app.last_sent_size.unwrap();
        assert_eq!(size.x, 520.0);
        size.y
    };
    let mut review = Review::of("Hello");
    let first = height(&mut review);
    assert_eq!(first, 420.0);

    // The source takes its room from the text.
    review.click("Source");
    assert_eq!(height(&mut review), first);

    // A notice adds its own.
    let notice = "A notice that takes several lines. ".repeat(12);
    if let AppState::ShowingResult { banner, .. } = &mut review.app.app_state {
        *banner = Some(notice);
    }
    let grown = height(&mut review);
    assert!(grown > first + 40.0, "{grown}");
    if let AppState::ShowingResult { banner, .. } = &mut review.app.app_state {
        *banner = None;
    }
    assert_eq!(height(&mut review), grown);

    // Opened again, it starts anew, with the source that is open by now.
    review.escape();
    let id = review.app.held[0].id;
    review.app.open_held_list(false);
    height(&mut review);
    review
        .app
        .apply_held_list_outcome(&review.ctx, HeldListOutcome::Show(id));
    let again = height(&mut review);
    assert!(first < again && again < grown, "{first} {again} {grown}");
}
