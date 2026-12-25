//! The picker with a list of the user's own: names, marks and room for
//! every row, at both widths and in a short window.

use clipt9n::actions::Actions;
use clipt9n::config::Config;
use clipt9n::ui::prompt::{
    draw_searching, draw_with_held, last_compression, picker_size, Compression, PromptModel,
    PromptOutcome, Search,
};
use clipt9n::ui::theme;
use egui::accesskit::{Action, Role, Toggled};
use egui::{Rect, Vec2};
use egui_kittest::kittest::{by, NodeT, Queryable};
use egui_kittest::Harness;
use std::sync::{Arc, Mutex};

const SOURCE: &str = "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist. \
    Danke und viele Grüße aus Berlin! Wir sehen uns am Donnerstag im Büro.";

const OPENAI: &str = "[[connection]]\ntype = \"openai\"\n[connection.api_key]\nsource = \"file\"\n";

fn config(compact: bool) -> Config {
    let mut cfg = Config::default();
    if compact {
        cfg.ui.density = "compact".into();
    }
    cfg
}

fn model(toml: &str, cfg: &Config) -> PromptModel {
    let actions = Actions::parse(toml, std::path::Path::new("/config"), cfg).unwrap();
    PromptModel {
        clipboard_text: SOURCE.into(),
        detected_lang: Some("de".into()),
        last_slot: Some(1),
        actions: actions.rows_for_picker(cfg),
        ..Default::default()
    }
}

/// `n` actions: translations and instructions in turns of four.
fn list(n: usize) -> String {
    (1..=n)
        .map(|i| {
            let does = if (i - 1) / 4 % 2 == 0 {
                "does = \"translate\"\nlanguage = \"Polish\"\ncode = \"pl\""
            } else {
                "does = \"instruction\"\ninstruction = \"Shorten it.\""
            };
            format!("[[action]]\nid = \"own-{i}\"\nname = \"Own {i}\"\n{does}\n")
        })
        .collect()
}

fn natural_size(cfg: &Config, model: &PromptModel) -> Vec2 {
    let ctx = egui::Context::default();
    theme::install(&ctx);
    ctx.run_ui(Default::default(), |_| {})
        .textures_delta
        .clear();
    picker_size(&ctx, cfg, model)
}

fn show(cfg: Config, model: PromptModel, size: Vec2) -> Harness<'static> {
    let mut first = true;
    let mut h = Harness::builder()
        .with_size(size)
        .with_context_setup(theme::install)
        .build_ui(move |ui| {
            let rect = ui.ctx().content_rect();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.set_clip_rect(rect);
            let target = std::mem::take(&mut first).then_some(1);
            let _ = draw_with_held(&mut child, &cfg, &model, None, target, &mut None);
        });
    h.set_size(size);
    for _ in 0..3 {
        h.run();
    }
    h
}

fn row(h: &Harness<'_>, name: &str) -> Rect {
    h.get(by().role(Role::Button).label(name)).rect()
}

#[test]
fn a_short_list_gets_a_window_that_fits_it() {
    for compact in [false, true] {
        for n in [1, 8, 9] {
            let cfg = config(compact);
            let model = model(&list(n), &cfg);
            let size = natural_size(&cfg, &model);
            for height in [size.y, 480.0] {
                let h = show(cfg.clone(), model.clone(), Vec2::new(size.x, height));
                let mut previous: Option<Rect> = None;
                for i in 1..=n {
                    let rect = row(&h, &format!("Own {i}"));
                    assert!(
                        rect.top() >= 44.0 && rect.bottom() <= height - 36.0,
                        "row {i} of {n} at {rect:?} in {height}"
                    );
                    if let Some(previous) = previous {
                        assert_eq!(rect.height(), previous.height());
                        assert!(rect.top() >= previous.bottom() - 0.5);
                    }
                    previous = Some(rect);
                }
                h.get_by_label("Review before copying");
            }
        }
    }
}

#[test]
fn headers_follow_the_order_up_to_three_groups() {
    let cfg = config(false);
    let show_list = |n| {
        let model = model(&list(n), &cfg);
        let size = natural_size(&cfg, &model);
        show(cfg.clone(), model, size)
    };
    let h = show_list(9);
    assert_eq!(h.get_all_by_label("Translate to").count(), 2);
    assert_eq!(h.get_all_by_label("Transform").count(), 1);
    let instructions = "[[action]]\nid = \"fix_grammar\"\n[[action]]\nid = \"slot_1\"\n";
    let mixed =
        instructions.to_owned() + "[[action]]\nid = \"rewrite\"\n[[action]]\nid = \"slot_2\"\n";
    let model = model(&mixed, &cfg);
    let size = natural_size(&cfg, &model);
    let h = show(cfg, model, size);
    assert!(h.query_by_label("Transform").is_none());
    assert!(h.query_by_label("Translate to").is_none());
}

/// A row is named by what the user can't see otherwise; the standard ones
/// keep exactly the name they had.
#[test]
fn row_names_say_what_is_special() {
    let cfg = config(false);
    let toml = format!(
        "[[action]]\nid = \"slot_1\"\n\
         [[action]]\nid = \"fix_grammar\"\nprovider = \"openai\"\n\
         [[action]]\nid = \"b\"\nname = \"Bullet points\"\ndoes = \"instruction\"\n\
         instruction = \"x\"\noutput = \"review\"\n\
         [[action]]\nid = \"k\"\nname = \"Kundenmail DE\"\ndoes = \"translate\"\n\
         language = \"German\"\nprovider = \"gemini\"\n{OPENAI}"
    );
    let model = model(&toml, &cfg);
    let size = natural_size(&cfg, &model);
    let h = show(cfg, model, size);
    let shortcut = |name: &str| {
        let node = h.get(by().role(Role::Button).label(name));
        assert!(node.accesskit_node().data().supports_action(Action::Focus));
        let shortcut = node.accesskit_node().data().keyboard_shortcut();
        shortcut.unwrap_or_default().to_owned()
    };
    assert_eq!(shortcut("English"), "1");
    assert_eq!(shortcut("Fix grammar, sends to api.openai.com"), "2");
    assert_eq!(shortcut("Bullet points, opens Review"), "3");
    assert_eq!(shortcut("Kundenmail DE, not available"), "4");
    let blocked = h.get_by_label("Kundenmail DE, not available");
    assert!(blocked.accesskit_node().is_disabled());
    assert_eq!(
        blocked.accesskit_node().data().description(),
        Some("Kundenmail DE can't run: Gemini isn't set up. Open Settings, Actions.")
    );
    h.get_by_label("Sends to api.anthropic.com, or where marked →");
}

/// A row with a saved translation says that it sends nothing, and the line
/// about it is there, whatever the size of the window.
#[test]
fn rows_with_a_saved_translation_say_so() {
    for compact in [false, true] {
        let cfg = config(compact);
        let toml = format!(
            "[[action]]\nid = \"slot_1\"\n\
             [[action]]\nid = \"k\"\nname = \"Kundenmail DE\"\ndoes = \"translate\"\n\
             language = \"German\"\nprovider = \"openai\"\n{OPENAI}\n{}",
            list(6)
        );
        let mut model = model(&toml, &cfg);
        let without = natural_size(&cfg, &model);
        model.earlier = Some(true);
        for row in &mut model.actions[..2] {
            row.saved = true;
        }
        let natural = natural_size(&cfg, &model);
        assert!(natural.y > without.y, "the line has room of its own");
        for height in [natural.y, 480.0, 360.0] {
            let size = Vec2::new(natural.x, height);
            let (mut h, state) = searching(cfg.clone(), model.clone(), size);
            for name in ["English", "Kundenmail DE"] {
                let name = format!("{name}, uses your saved translation, sends nothing");
                row(&h, &name);
            }
            row(&h, "Own 1");
            h.get_by_label("run now");
            h.get_by_label("uses your earlier text, sends nothing");
            let is_full = last_compression(&h.ctx) == Some(Compression::Full);
            assert_eq!(is_full, height == natural.y, "{size}");
            let shown = h.get(by().role(Role::CheckBox).label("Use earlier translations"));
            assert_eq!(shown.accesskit_node().toggled(), Some(Toggled::True));
            shown.click();
            settle(&mut h);
            let outcome = state.lock().unwrap().outcome.take();
            assert_eq!(outcome, Some(PromptOutcome::UseEarlier(false)));
            h.get(by().role(Role::Button).label("Show earlier translations"))
                .click();
            settle(&mut h);
            let outcome = state.lock().unwrap().outcome.take();
            assert_eq!(outcome, Some(PromptOutcome::ShowEarlier));
        }

        // Left out for this text: the rows send, and the line stays to take
        // that back.
        model.earlier = Some(false);
        for row in &mut model.actions {
            row.saved = false;
        }
        let (h, _) = searching(cfg.clone(), model.clone(), natural);
        row(&h, "Kundenmail DE, sends to api.openai.com");
        let tick = h.get(by().role(Role::CheckBox).label("Use earlier translations"));
        assert_eq!(tick.accesskit_node().toggled(), Some(Toggled::False));
        assert!(h.query_by_label("Show earlier translations").is_none());

        // The picker with an edited text comes back after the other window.
        model.earlier = Some(true);
        model.actions[0].saved = true;
        model.source_edited = true;
        let (h, _) = searching(cfg, model, natural);
        h.get_by_label("Use earlier translations");
        h.get_by_label("Show earlier translations");
    }
}

/// Whatever the size, a row that sends corrections along says how many, and a
/// screen reader hears to whom.
#[test]
fn rows_say_which_corrections_go_along() {
    for compact in [false, true] {
        let cfg = config(compact);
        let toml = format!(
            "[[action]]\nid = \"slot_1\"\n[[action]]\nid = \"slot_2\"\n\
             [[action]]\nid = \"k\"\nname = \"Kundenmail DE\"\ndoes = \"translate\"\n\
             language = \"German\"\nprovider = \"openai\"\n{OPENAI}\n{}",
            list(6)
        );
        let mut model = model(&toml, &cfg);
        // The line is there while they are looked for: it moves nothing.
        model.earlier = Some(true);
        model.is_looking = true;
        let natural = natural_size(&cfg, &model);
        let none = "None for this text";
        let (h, _) = searching(cfg.clone(), model.clone(), natural);
        assert!(h.query_by_label(none).is_none(), "nobody knows yet");
        let before = row(&h, "English");
        model.is_looking = false;
        let (h, _) = searching(cfg.clone(), model.clone(), natural);
        h.get_by_label(none);
        assert!(h.query_by_label("Show earlier translations").is_none());

        model.actions[0].examples = vec![7, 8];
        model.actions[1].saved = true;
        model.actions[2].examples = vec![7];
        assert_eq!(natural_size(&cfg, &model), natural);
        for size in [natural, Vec2::new(480.0, 480.0), Vec2::new(480.0, 360.0)] {
            let (h, _) = searching(cfg.clone(), model.clone(), size);
            let english = row(
                &h,
                "English, also sends 2 earlier corrections to api.anthropic.com",
            );
            row(&h, "Deutsch, uses your saved translation, sends nothing");
            let own = "Kundenmail DE, sends to api.openai.com, with 1 earlier correction";
            assert!(row(&h, own).right() <= size.x);
            assert!(h.query_by_label(none).is_none());
            if size == natural {
                assert_eq!(english, before);
                h.get_by_label("Show earlier translations");
            }
        }
    }
}

/// The texts on screen that say that corrections go along.
fn painted_marks(h: &Harness<'_>) -> usize {
    let shapes = h.output().shapes.iter();
    let marks = shapes.filter(|clipped| match &clipped.shape {
        egui::Shape::Text(text) => {
            let is_mark = text.galley.text().contains(" example");
            let rect = text.galley.rect.translate(text.pos.to_vec2());
            is_mark && clipped.clip_rect.expand(0.5).contains_rect(rect)
        }
        _ => false,
    });
    marks.count()
}

/// The line that declines them is the last to go in a low window: the list
/// scrolls instead. Without it, no row offers any.
#[test]
fn examples_are_offered_only_beside_the_line_that_declines_them() {
    let sizes = [
        (520.0, 748.0),
        (520.0, 380.0),
        (464.0, 308.0),
        (480.0, 300.0),
    ];
    for (n, elsewhere) in [(8, false), (8, true), (13, false), (13, true)] {
        for (width, height) in sizes {
            let mut cfg = config(width < 500.0);
            if elsewhere {
                cfg.provider.base_url = "http://127.0.0.1:19400".into();
            }
            let mut model = model(&list(n), &cfg);
            model.earlier = Some(true);
            for at in [0, 1, n - 1] {
                model.actions[at].examples = vec![7, 8];
            }
            let size = Vec2::new(width, height);
            let (h, state) = searching(cfg, model, size);
            let line = by().role(Role::CheckBox).label("Use earlier translations");
            let line = h.query(line).is_some();
            let announced = state.lock().unwrap().search.announced.clone();
            // Beside the search field there is no row left to choose from.
            assert_eq!(line, n == 8 || height > 308.0, "{n} {size}");
            let offers = h
                .query_all_by_label_contains("also sends 2 earlier")
                .count();
            assert_eq!(offers, if line { 3 } else { 0 }, "{n} {size}");
            assert_eq!(painted_marks(&h), announced.len(), "{n} {size}");
            // The last row is out of sight unless the whole list fits.
            let in_sight: &[usize] = match (line, n == 8 && height > 700.0) {
                (false, _) => &[],
                (true, false) => &[0, 1],
                (true, true) => &[0, 1, 7],
            };
            assert_eq!(announced, in_sight, "{n} {size}");
        }
    }

    // Used last and without a digit, it is there once more.
    let cfg = config(false);
    let mut model = model(&list(13), &cfg);
    model.earlier = Some(true);
    model.last_slot = Some(13);
    model.actions[12].examples = vec![7];
    let (h, state) = searching(cfg, model, Vec2::new(520.0, 380.0));
    assert_eq!(state.lock().unwrap().search.announced, [12]);
    row(
        &h,
        "Own 13, also sends 1 earlier correction to api.anthropic.com, last used",
    );
}

/// The mark is painted, whatever else the row has, and nothing runs into it.
#[test]
fn a_mark_for_corrections_never_gives_way() {
    let cfg = config(false);
    let long = "Kundenmail für die Hausverwaltung mit freundlicher Anrede";
    let toml = format!(
        "[[action]]\nid = \"k\"\nname = \"{long}\"\ndoes = \"translate\"\n\
         language = \"German\"\ncode = \"de\"\nprovider = \"openai\"\n\
         output = \"review\"\n{OPENAI}"
    );
    let mut model = model(&toml, &cfg);
    model.earlier = Some(true);
    model.actions[0].examples = vec![7, 8];
    for width in [natural_size(&cfg, &model).x, 480.0, 400.0] {
        let h = show(cfg.clone(), model.clone(), Vec2::new(width, 480.0));
        let mut painted = Vec::new();
        for clipped in &h.output().shapes {
            if let egui::Shape::Text(text) = &clipped.shape {
                let rect = text.galley.rect.translate(text.pos.to_vec2());
                painted.push((text.galley.text().to_owned(), rect, clipped.clip_rect));
            }
        }
        let find = |what: &str| {
            let mut all = painted.iter().filter(|(text, ..)| text.contains(what));
            all.next().unwrap_or_else(|| panic!("{what}: {painted:?}"))
        };
        let (_, mark, clip) = find("+2 examples");
        assert!(clip.contains_rect(*mark) && mark.right() < width);
        let (_, name, _) = find("Kundenmail");
        assert!(name.right() <= mark.left(), "{name:?} {mark:?}");
        let (_, to, _) = find("api.openai.com");
        assert!(!to.intersects(*mark), "{to:?} {mark:?}");
    }
}

/// Without the pointer: what Enter does on a row is said below the list, all
/// of it on screen.
#[test]
fn the_footer_says_what_a_saved_translation_is() {
    let cfg = config(false);
    let mut model = model(&list(12), &cfg);
    // The last one has no digit: a line above the list repeats it.
    model.last_slot = Some(12);
    for at in [0, 11] {
        model.actions[at].saved = true;
    }
    let natural = natural_size(&cfg, &model);
    let (saved, usual) = ("uses your earlier text, sends nothing", "runs focused");
    for size in [natural, Vec2::new(480.0, 300.0)] {
        let mut h = show(cfg.clone(), model.clone(), size);
        for (name, says, not) in [
            (
                "Own 1, uses your saved translation, sends nothing",
                saved,
                usual,
            ),
            ("Own 2", usual, saved),
            (
                "Own 12, uses your saved translation, sends nothing, last used",
                saved,
                usual,
            ),
            ("Own 3", usual, saved),
            (
                "Own 12, uses your saved translation, sends nothing",
                saved,
                usual,
            ),
        ] {
            let mut rows = h.get_all(by().role(Role::Button).label(name));
            rows.next().unwrap().focus();
            drop(rows);
            h.run();
            let hint = h.get_by_label(says).rect();
            assert!(hint.right() <= size.x - 16.0 && hint.bottom() <= size.y);
            assert!(hint.height() < 24.0, "one line");
            assert!(h.query_by_label(not).is_none(), "{size}, {name}");
        }
    }
}

#[test]
fn a_notice_about_the_file_is_announced() {
    let cfg = config(true);
    let mut model = model(&list(3), &cfg);
    let text = "actions.toml has an error. Using the last version that worked.";
    model.list_notice = Some(text.into());
    let size = natural_size(&cfg, &model);
    let h = show(cfg, model, size);
    let node = h.get(by().role(Role::Status).label(text));
    assert!(node.rect().right() <= size.x);
}

// --- more actions than digits ---

struct State {
    search: Search,
    focus_target: Option<u8>,
    focused: Option<u8>,
    outcome: Option<PromptOutcome>,
}

/// The picker with its search field, as the app draws it.
fn searching(cfg: Config, model: PromptModel, size: Vec2) -> (Harness<'static>, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State {
        search: Search::default(),
        focus_target: model.last_slot,
        focused: None,
        outcome: None,
    }));
    let s2 = Arc::clone(&state);
    let mut h = Harness::builder()
        .with_size(size)
        .with_context_setup(theme::install)
        .build_ui(move |ui| {
            let rect = ui.ctx().content_rect();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.set_clip_rect(rect);
            let s = &mut *s2.lock().unwrap();
            let target = s.focus_target.take();
            s.focused = None;
            let outcome = draw_searching(
                &mut child,
                &cfg,
                &model,
                None,
                &mut s.search,
                target,
                &mut s.focused,
            );
            s.outcome = outcome.or(s.outcome);
        });
    h.set_size(size);
    settle(&mut h);
    (h, state)
}

fn settle(h: &mut Harness<'_>) {
    for _ in 0..8 {
        h.run();
    }
}

fn type_text(h: &mut Harness<'_>, text: &str) {
    h.event(egui::Event::Text(text.into()));
    settle(h);
}

fn status(h: &Harness<'_>) -> String {
    let node = h.get(by().role(Role::Status));
    let label = node.accesskit_node().data().label().map(str::to_owned);
    label.unwrap_or_default()
}

fn tops(h: &Harness<'_>, n: usize) -> Vec<f32> {
    (1..=n).map(|i| row(h, &format!("Own {i}")).top()).collect()
}

#[test]
fn a_long_list_keeps_field_line_and_destination_in_every_size() {
    for compact in [false, true] {
        for n in [10, 12, 40] {
            let cfg = config(compact);
            let model = model(&list(n), &cfg);
            let natural = natural_size(&cfg, &model);
            assert!(natural.y <= 800.0, "{n}: {natural:?}");
            for height in [natural.y, 480.0] {
                let size = Vec2::new(natural.x, height);
                let (mut h, state) = searching(cfg.clone(), model.clone(), size);
                let what = format!("{n} actions, compact {compact}, {height}");
                let field = h
                    .get(by().role(Role::TextInput).label("Find an action"))
                    .rect();
                let line = h
                    .get(by().role(Role::Status).label(&format!("{n} actions")))
                    .rect();
                assert!(field.bottom() <= line.top() + 0.5, "{what}");
                let first = row(&h, "Own 1");
                assert!(line.bottom() <= first.top() + 0.5, "{what}");
                assert!(
                    field.top() >= h.get_by_label("Review before copying").rect().bottom() - 0.5
                );
                if height == natural.y {
                    assert_eq!(last_compression(&h.ctx), Some(Compression::Full), "{what}");
                    for i in 1..=n.min(12) {
                        let r = row(&h, &format!("Own {i}"));
                        assert!(r.bottom() <= height - 36.0, "row {i} of {what}: {r:?}");
                    }
                }
                // Every row can be reached with the arrows, inside the list.
                for i in 2..=n {
                    h.key_press(egui::Key::ArrowDown);
                    settle(&mut h);
                    assert_eq!(state.lock().unwrap().focused, Some(i as u8), "{what}");
                    let r = row(&h, &format!("Own {i}"));
                    assert!(
                        r.top() >= line.bottom() - 0.5 && r.bottom() <= height - 36.0,
                        "row {i} of {what} at {r:?}"
                    );
                }
            }
        }
    }
}

/// An action without a digit that was used last is offered once more below
/// the field. Nothing else moves.
#[test]
fn rows_stay_in_place_whatever_was_used_last() {
    let cfg = config(false);
    let mut model = model(&list(14), &cfg);
    let size = natural_size(&cfg, &model);
    let (h, state) = searching(cfg.clone(), model.clone(), size);
    let before = tops(&h, 9);
    assert_eq!(state.lock().unwrap().focused, Some(1));
    assert_eq!(status(&h), "14 actions");

    model.last_slot = Some(13);
    assert_eq!(natural_size(&cfg, &model), size);
    let (mut h, state) = searching(cfg, model, size);
    assert_eq!(tops(&h, 9), before);
    let line = h.get(by().role(Role::Button).label("Own 13, last used"));
    assert!(line.is_focused());
    assert_eq!(state.lock().unwrap().focused, Some(13));
    assert!(h.query_by_role(Role::Status).is_none());
    h.key_press(egui::Key::Enter);
    settle(&mut h);
    assert_eq!(state.lock().unwrap().outcome, Some(PromptOutcome::Pick(13)));
}

const NAMES: &str = r#"
[[action]]
id = "slot_4"
[[action]]
id = "slot_1"
[[action]]
id = "a"
name = "Kundenmail DE"
does = "translate"
language = "German"
[[action]]
id = "b"
name = "Reply to Kundenmail"
does = "instruction"
instruction = "x"
"#;

fn named_list() -> String {
    NAMES.to_owned() + &list(9)
}

#[test]
fn typing_finds_actions_and_says_what_it_found() {
    let cfg = config(false);
    let model = model(&named_list(), &cfg);
    let size = natural_size(&cfg, &model);
    let (mut h, state) = searching(cfg, model, size);
    let field = by().role(Role::TextInput).label("Find an action");
    assert!(!h.get(field.clone()).is_focused());

    type_text(&mut h, "k");
    type_text(&mut h, "un");
    assert!(
        h.get(field.clone()).is_focused(),
        "typing goes to the field"
    );
    assert_eq!(state.lock().unwrap().search.query, "kun");
    assert_eq!(state.lock().unwrap().search.shown, [2, 3]);
    assert_eq!(status(&h), "2 actions. First: Kundenmail DE");
    let shortcut = |h: &Harness<'_>, name: &str| {
        let node = h.get(by().role(Role::Button).label(name));
        node.accesskit_node()
            .data()
            .keyboard_shortcut()
            .map(str::to_owned)
    };
    assert_eq!(shortcut(&h, "Kundenmail DE").as_deref(), Some("1"));
    assert_eq!(shortcut(&h, "Reply to Kundenmail").as_deref(), Some("2"));
    assert!(h.query_by_label("English").is_none(), "matches only");
    assert!(h.query_by_label("Translate to").is_none(), "no groups");

    // Accents and case don't matter; one match doesn't run by itself.
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    type_text(&mut h, "TURK");
    assert_eq!(status(&h), "1 action: Türkçe");
    assert_eq!(state.lock().unwrap().outcome, None);

    type_text(&mut h, "xyz");
    assert_eq!(status(&h), "No action matches \"TURKxyz\"");
    assert_eq!(state.lock().unwrap().search.shown, Vec::<usize>::new());

    // Back to all of them with the field's own button.
    h.get_by_label("Clear search").click();
    settle(&mut h);
    assert_eq!(state.lock().unwrap().search.shown.len(), 13);
    assert_eq!(status(&h), "13 actions");
}

/// From a row, typing goes on where the search text ends, and Backspace
/// takes its last letter.
#[test]
fn typing_continues_from_the_list() {
    let cfg = config(false);
    let model = model(&named_list(), &cfg);
    let size = natural_size(&cfg, &model);
    let (mut h, state) = searching(cfg, model, size);
    type_text(&mut h, "own");
    assert_eq!(state.lock().unwrap().search.shown.len(), 9);
    state.lock().unwrap().search.into_list = true;
    settle(&mut h);
    assert_eq!(state.lock().unwrap().focused, Some(5), "the first match");
    h.key_press(egui::Key::ArrowDown);
    settle(&mut h);
    assert_eq!(state.lock().unwrap().focused, Some(6));
    type_text(&mut h, " 7");
    assert_eq!(state.lock().unwrap().search.query, "own 7");
    assert_eq!(status(&h), "1 action: Own 7");
    state.lock().unwrap().search.into_list = true;
    settle(&mut h);
    h.key_press(egui::Key::Backspace);
    settle(&mut h);
    assert_eq!(state.lock().unwrap().search.query, "own ");
}

/// What the footer says about Enter is what Enter does.
#[test]
fn the_footer_says_what_enter_does_now() {
    let cfg = config(false);
    let model = model(&named_list(), &cfg);
    let size = natural_size(&cfg, &model);
    let (mut h, state) = searching(cfg, model, size);
    let has = |h: &Harness<'_>, label: &str| h.query_by_label(label).is_some();
    settle(&mut h);
    assert!(has(&h, "sends focused"));
    assert!(has(&h, "close"), "Esc, also with the search field");
    type_text(&mut h, "own");
    assert!(has(&h, "runs the first") && !has(&h, "sends focused"));
    state.lock().unwrap().search.enter_selects = true;
    settle(&mut h);
    assert!(has(&h, "selects the first") && !has(&h, "runs the first"));
    state.lock().unwrap().search.enter_selects = false;
    state.lock().unwrap().search.into_list = true;
    settle(&mut h);
    assert_eq!(state.lock().unwrap().focused, Some(5));
    assert!(has(&h, "sends focused") && !has(&h, "runs the first"));
    assert!(has(&h, "clears the search"));

    // Enter was heard, but only selected the row. Screen readers hear it too.
    let spoken = "Press Enter again to run.";
    assert!(!has(&h, spoken));
    state.lock().unwrap().search.enter_again = true;
    settle(&mut h);
    assert!(has(&h, "again to run") && !has(&h, "sends focused"));
    assert!(has(&h, "clears the search"));
    let node = h.get_by_label(spoken);
    let node = node.accesskit_node();
    assert_eq!(node.role(), egui::accesskit::Role::Status);
    assert_eq!(node.live(), egui::accesskit::Live::Polite);
    // The rows under it can still be clicked, and the row has the focus.
    assert_eq!(state.lock().unwrap().focused, Some(5));
}

#[test]
fn the_footer_does_not_promise_to_run_what_cannot() {
    let cfg = config(false);
    let toml = format!(
        "{}[[action]]\nid = \"z\"\nname = \"Zusammenfassung\"\ndoes = \"rewrite\"\n\
         provider = \"gemini\"\n",
        list(10)
    );
    let model = model(&toml, &cfg);
    let size = natural_size(&cfg, &model);
    let (mut h, _state) = searching(cfg, model, size);
    type_text(&mut h, "zus");
    assert_eq!(status(&h), "1 action: Zusammenfassung");
    let has = |label: &str| h.query_all_by_label(label).count();
    assert_eq!(has("shows why not"), 2, "the digit and Enter");
    assert_eq!(has("runs the first") + has("send now"), 0);
}

#[test]
fn the_window_keeps_its_size_while_searching() {
    let cfg = config(false);
    let model = model(&list(12), &cfg);
    let size = natural_size(&cfg, &model);
    let (mut h, _) = searching(cfg, model, size);
    let line = h.get_by_label("12 actions").rect();
    type_text(&mut h, "own 1");
    let after = h.get(by().role(Role::Status)).rect();
    assert_eq!((line.top(), line.bottom()), (after.top(), after.bottom()));
    // Own 1, Own 10, Own 11, Own 12: the first one takes the first place.
    let first = row(&h, "Own 1");
    assert!(
        (first.top() - after.bottom() - 4.0).abs() < 1.0,
        "{first:?}"
    );
}
