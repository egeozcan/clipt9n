//! The picker with a list of the user's own: names, marks and room for
//! every row, at both widths and in a short window.

use clipt9n::actions::Actions;
use clipt9n::config::Config;
use clipt9n::ui::prompt::{draw_with_held, picker_size, PromptModel};
use clipt9n::ui::theme;
use egui::accesskit::{Action, Role};
use egui::{Rect, Vec2};
use egui_kittest::kittest::{by, NodeT, Queryable};
use egui_kittest::Harness;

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
