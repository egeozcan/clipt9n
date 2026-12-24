//! The picker with a text that was read from the screen, the messages when
//! there is none, and the window while it is being read, as a keyboard or
//! screen-reader user meets them.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use clipt9n::config::Config;
use clipt9n::screen_text::{Install, ScreenAction, ScreenProblem, ScreenTextError, Stage, System};
use clipt9n::ui;
use clipt9n::ui::prompt::{draw, picker_size, PromptModel, PromptOutcome, SourceKind};
use egui::accesskit::Role;
use egui::Vec2;
use egui_kittest::kittest::{by, NodeT, Queryable};
use egui_kittest::Harness;

type Clicked = Arc<Mutex<Option<PromptOutcome>>>;

fn text_of(lines: usize) -> String {
    let lines: Vec<String> = (1..=lines).map(|n| format!("Zeile {n}")).collect();
    lines.join("\n")
}

fn screen_model(text: &str) -> PromptModel {
    PromptModel {
        clipboard_text: text.into(),
        source_kind: SourceKind::Screen,
        ..Default::default()
    }
}

/// A picker of the size it asks for, or of `height`.
fn picker<'a>(cfg: Config, model: PromptModel, height: Option<f32>) -> (Harness<'a>, Clicked) {
    let ctx = egui::Context::default();
    ui::theme::install(&ctx);
    let input = egui::RawInput::default();
    ctx.run_ui(input, |_| {}).textures_delta.clear();
    let mut size = picker_size(&ctx, &cfg, &model);
    size.y = height.unwrap_or(size.y);
    let clicked = Clicked::default();
    let sink = Arc::clone(&clicked);
    let mut first = true;
    let mut harness = Harness::builder()
        .with_context_setup(ui::theme::install)
        .with_size(size)
        .build_ui(move |ui| {
            let rect = ui.ctx().content_rect();
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            let focus = std::mem::take(&mut first).then_some(1);
            if let Some(outcome) = draw(&mut ui, &cfg, &model, focus, &mut None) {
                *sink.lock().unwrap() = Some(outcome);
            }
        });
    harness.run();
    (harness, clicked)
}

fn has(harness: &Harness<'_>, label: &str) -> bool {
    harness.query_by_label(label).is_some()
}

fn problems() -> Vec<ScreenTextError> {
    let install = Install {
        what: "maim".into(),
        command: Some("sudo apt install maim".into()),
    };
    let languages = vec!["en".to_string(), "de".to_string()];
    vec![
        ScreenTextError::NothingFound {
            looked_for: languages.clone(),
        },
        ScreenTextError::Unreadable {
            installed: languages,
        },
        ScreenTextError::NoAccess,
        ScreenTextError::NoCaptureTool(install.clone()),
        ScreenTextError::NoTextEngine(install.clone()),
        ScreenTextError::NoTextLanguage(install),
        ScreenTextError::NoLanguages,
        ScreenTextError::ToolIsOpen,
        ScreenTextError::TimedOut,
        ScreenTextError::Failed(Stage::Recognise),
    ]
}

#[test]
fn a_long_text_shows_six_lines_and_counts_the_rest() {
    let (h, _) = picker(Config::default(), screen_model(&text_of(20)), None);
    assert!(has(&h, "Screen text"));
    assert!(has(&h, "+14 more lines"));
    // Screen readers get all of it.
    assert!(has(&h, &text_of(20)));
}

#[test]
fn empty_lines_take_no_room() {
    let (h, _) = picker(Config::default(), screen_model("a\n\nb\n\nc\n\nd"), None);
    assert!(h.query_by_label_contains("more line").is_none());
    let (h, _) = picker(Config::default(), screen_model(&text_of(7)), None);
    assert!(has(&h, "+1 more line"));
}

#[test]
fn a_shorter_window_shows_fewer_lines_and_all_actions() {
    let full = picker(Config::default(), screen_model(&text_of(20)), None)
        .0
        .ctx
        .content_rect()
        .height();
    let mut seen = Vec::new();
    let mut height = full;
    while height > full - 130.0 {
        let (h, _) = picker(Config::default(), screen_model(&text_of(20)), Some(height));
        let hidden = [14, 17, 19]
            .into_iter()
            .find(|n| has(&h, &format!("+{n} more lines")))
            .expect("some lines are shown");
        if seen.last() != Some(&hidden) {
            seen.push(hidden);
        }
        height -= 5.0;
    }
    assert_eq!(seen, [14, 17, 19]);
}

#[test]
fn the_text_is_shown_even_if_previews_are_off() {
    let mut cfg = Config::default();
    cfg.ui.show_preview = false;
    let (h, _) = picker(cfg.clone(), screen_model("Außer Betrieb"), None);
    assert!(has(&h, "Außer Betrieb"));
    let clipboard = PromptModel {
        clipboard_text: "Außer Betrieb".into(),
        ..Default::default()
    };
    let (h, _) = picker(cfg, clipboard, None);
    assert!(!has(&h, "Außer Betrieb"));
}

#[test]
fn even_the_smallest_window_shows_what_would_be_sent() {
    let (h, _) = picker(
        Config::default(),
        screen_model("Außer Betrieb"),
        Some(170.0),
    );
    assert!(has(&h, "Außer Betrieb"));
}

#[test]
fn a_note_about_the_text_is_read_out() {
    let note = "Some words were hard to read. Check them before you send.";
    let model = PromptModel {
        source_note: Some(note.into()),
        ..screen_model("Außer Betrieb")
    };
    let (h, _) = picker(Config::default(), model, None);
    assert!(has(&h, note));
}

#[test]
fn the_hint_about_a_shortcut_gives_way_to_a_note() {
    let hint = "Turn on a shortcut for this in Settings.";
    let note = "Some text may be missing.";
    let mut model = PromptModel {
        screen_hint: true,
        ..screen_model("Außer Betrieb")
    };
    let (h, _) = picker(Config::default(), model.clone(), None);
    assert!(has(&h, hint));
    model.source_note = Some(note.into());
    let (h, _) = picker(Config::default(), model, None);
    assert!(has(&h, note) && !has(&h, hint));
}

#[test]
fn every_message_has_its_text_and_buttons_in_the_window_it_asks_for() {
    for system in [System::MacOs, System::Windows, System::Linux] {
        for error in problems() {
            for asked in [false, true] {
                let problem = ScreenProblem::new(&error, system, asked).unwrap();
                let model = PromptModel {
                    screen_problem: Some(problem.clone()),
                    ..Default::default()
                };
                let (h, clicked) = picker(Config::default(), model, None);
                let what = format!("{system:?} {error:?}");
                assert!(has(&h, problem.title), "{what}");
                assert!(has(&h, &problem.body), "{what}");
                assert!(!problem.actions.is_empty(), "{what}");
                let window = h.ctx.content_rect();
                for (i, (action, label)) in problem.actions.iter().enumerate() {
                    let button = h.get(by().role(Role::Button).label(label));
                    assert!(window.contains_rect(button.rect()), "{what} {label}");
                    assert_eq!(button.accesskit_node().is_focused(), i == 0, "{what}");
                    let _ = action;
                }
                drop(h);
                assert_eq!(*clicked.lock().unwrap(), None);
            }
        }
    }
}

#[test]
fn the_buttons_of_a_message_do_what_they_say() {
    let error = ScreenTextError::NoCaptureTool(Install {
        what: "maim".into(),
        command: Some("sudo apt install maim".into()),
    });
    let problem = ScreenProblem::new(&error, System::Linux, false).unwrap();
    for (action, label) in problem.actions.clone() {
        let model = PromptModel {
            screen_problem: Some(problem.clone()),
            ..Default::default()
        };
        let (mut h, clicked) = picker(Config::default(), model, None);
        h.get(by().role(Role::Button).label(label)).click();
        h.run();
        assert_eq!(
            *clicked.lock().unwrap(),
            Some(PromptOutcome::Screen(action)),
            "{label}"
        );
    }
}

#[test]
fn enter_presses_the_first_button_of_a_message() {
    let problem = ScreenProblem::new(&ScreenTextError::TimedOut, System::Linux, false);
    let model = PromptModel {
        screen_problem: problem,
        // A text underneath is not armed.
        ..screen_model("Außer Betrieb")
    };
    let (mut h, clicked) = picker(Config::default(), model, None);
    assert!(!has(&h, "Außer Betrieb"));
    assert!(has(&h, "back"), "Esc goes back to the text");
    h.key_press(egui::Key::Enter);
    h.run();
    let outcome = *clicked.lock().unwrap();
    assert_eq!(outcome, Some(PromptOutcome::Screen(ScreenAction::Start)));
}

#[test]
fn the_empty_picker_offers_it() {
    let (mut h, clicked) = picker(Config::default(), PromptModel::default(), None);
    h.get(by().role(Role::Button).label("Translate from screen…"))
        .click();
    h.run();
    let outcome = *clicked.lock().unwrap();
    assert_eq!(outcome, Some(PromptOutcome::Screen(ScreenAction::Start)));
}

#[test]
fn the_text_can_be_edited_from_its_card() {
    let (mut h, clicked) = picker(Config::default(), screen_model(&text_of(20)), None);
    h.get(by().role(Role::Button).label("Edit text")).click();
    h.run();
    assert_eq!(*clicked.lock().unwrap(), Some(PromptOutcome::EditSource));
    // The clipboard is edited where it comes from.
    let clipboard = PromptModel {
        source_kind: SourceKind::Clipboard,
        ..screen_model(&text_of(20))
    };
    let (h, _) = picker(Config::default(), clipboard, None);
    assert!(!has(&h, "Edit text"));
}

/// The first row of the card can hold a language, a count, two warnings and
/// a button. What has no room is left out or shortened.
#[test]
fn the_first_row_of_the_card_has_room_for_all_it_shows() {
    let hit = clipt9n::ui::prompt::GlossaryHit {
        source: "Zeile".into(),
        target: "line".into(),
    };
    let model = PromptModel {
        detected_lang: Some("de".into()),
        glossary_hits: vec![hit],
        ..screen_model(&text_of(1_200))
    };
    let mut wide = Config::default();
    wide.ui.density = "normal".into();
    let mut narrow = Config::default();
    narrow.ui.density = "compact".into();
    for (cfg, height) in [(&wide, 480.0), (&wide, 700.0), (&narrow, 480.0)] {
        let (h, _) = picker(cfg.clone(), model.clone(), Some(height));
        let button = h.get(by().role(Role::Button).label("Edit text")).rect();
        let name = |n: &egui_kittest::Node<'_>| {
            let node = n.accesskit_node();
            node.label().or(node.value()).unwrap_or_default()
        };
        let mut row: Vec<_> = h
            .get_all(by().predicate(|n| n.label().is_some() || n.value().is_some()))
            .filter(|n| n.rect().height() < 30.0)
            .filter(|n| button.y_range().contains(n.rect().center().y))
            .map(|n| (n.rect(), name(&n)))
            .collect();
        row.sort_by(|a, b| a.0.left().total_cmp(&b.0.left()));
        assert!(row.iter().any(|(_, l)| l.starts_with("Large")), "{row:?}");
        for pair in row.windows(2) {
            assert!(pair[0].0.right() <= pair[1].0.left(), "{pair:?}");
        }
    }
}

#[test]
fn the_editor_starts_at_the_top_and_has_the_keyboard() {
    let model = ui::screen_text::SourceEditModel {
        text: text_of(200),
        focus: true,
        ..Default::default()
    };
    let edited = Arc::new(Mutex::new((model, false)));
    let sink = Arc::clone(&edited);
    let mut h = Harness::builder()
        .with_context_setup(ui::theme::install)
        .with_size(ui::custom_prompt::SIZE)
        .build_ui(move |ui| {
            let mut edited = sink.lock().unwrap();
            if ui::screen_text::draw_editor(ui, &mut edited.0) {
                edited.1 = true;
            }
        });
    h.run();
    let field = h.get_by_role(Role::MultilineTextInput);
    assert!(field.is_focused());
    assert_eq!(
        field.accesskit_node().label().as_deref(),
        Some("Text read from the screen")
    );
    assert!(field.rect().top() > ui::widgets::HEADER_HEIGHT, "scrolled");
    assert!(has(&h, "keep and go back"));
    h.event(egui::Event::Text("Neu: ".into()));
    h.run();
    assert!(edited.lock().unwrap().0.text.starts_with("Neu: Zeile 1\n"));
    assert!(!edited.lock().unwrap().1);
    h.get(by().role(Role::Button).label("Done")).click();
    h.run();
    assert!(edited.lock().unwrap().1);
}

#[test]
fn the_progress_window_says_what_is_going_on() {
    for reduced_motion in [false, true] {
        let cancelled = Arc::new(Mutex::new(false));
        let sink = Arc::clone(&cancelled);
        let mut h = Harness::builder()
            .with_context_setup(ui::theme::install)
            .with_size(Vec2::new(520.0, 176.0))
            .build_ui(move |ui| {
                if ui::screen_text::draw_reading(ui, Duration::from_millis(1400), reduced_motion) {
                    *sink.lock().unwrap() = true;
                }
            });
        h.run_steps(3);
        assert!(has(&h, "Reading the text…"));
        assert!(has(&h, "Reading the text on this device"));
        // The spinner is the only thing that moves.
        let spinner = h.query_by_role(Role::ProgressIndicator).is_some();
        assert_eq!(spinner, !reduced_motion);
        h.get(by().role(Role::Button).label("Cancel")).click();
        h.run_steps(3);
        assert!(*cancelled.lock().unwrap());
    }
}
