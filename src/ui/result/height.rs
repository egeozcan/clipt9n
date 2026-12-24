//! How high the Review window wants to be, and which rows give way when the
//! screen has no room for it.
//!
//! Copy and Enter work only while everything fits ([`super::copy_enabled`]),
//! so no row that was added for convenience may be the one that doesn't.

use egui::{Context, Id};

use super::ResultModel;
use crate::ui::check;
use crate::ui::theme::{self, space};
use crate::ui::widgets;

/// Width of the window.
pub const WIDTH: f32 = 520.0;
/// The window is never lower than this, unless the screen is.
const MIN_HEIGHT: f32 = 420.0;
/// Height for the text of the result.
const TEXT: f32 = 160.0;

pub(super) fn source_open_id() -> Id {
    Id::unique("clipt9n.review.source_open")
}

/// Whether the Source block is open.
pub fn source_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(source_open_id()).unwrap_or(false))
}

/// Height of the expanded Source block, if there is room for it, and what
/// it keeps as long as the result card can be shorter. The least is one row.
const SOURCE_BLOCK: f32 = 84.0;
const SOURCE_BLOCK_WANTED: f32 = 40.0;
const SOURCE_BLOCK_MIN: f32 = 20.0;

/// Least height of the card with the result, its margins included, and what
/// it keeps as long as the warning and Source can be shorter.
const CARD_MIN: f32 = 48.0;
const CARD_WANTED: f32 = 72.0;
/// The card's margins and border, above and below together.
pub(super) const CARD_FRAME: f32 = 22.0;

/// The heights of the rows between the header and the footer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rows {
    /// The warning, if there is one.
    pub(super) check: f32,
    /// Whether there is room for the tools.
    pub(super) tools: bool,
    pub(super) card: f32,
    /// Whether there is room for the Source row.
    pub(super) source_row: bool,
    /// The Source block, if it is open.
    pub(super) source: f32,
}

/// Heights of the rows around the card, each with the space below it.
#[derive(Debug, Clone, Copy)]
struct Fixed {
    /// The body's margins and the banner.
    around: f32,
    /// The tools, if there are any.
    tools: Option<f32>,
    /// The row with the button for the source. An original has none.
    source_row: Option<f32>,
}

/// Measure them for a window of `width`.
fn fixed(ctx: &Context, model: &ResultModel, width: f32) -> Fixed {
    let width = width - 2.0 * space::L;
    let below = |height: f32| height + space::S;
    let mut around = space::M + space::S;
    if let Some(banner) = &model.banner {
        let width = match model.can_close_banner {
            true => width - super::close_width(ctx),
            false => width,
        };
        around += below(widgets::banner_height(ctx, width, banner));
    }
    let tools = model.tools.as_ref();
    Fixed {
        around,
        tools: tools.map(|tools| below(tools.height(ctx, width))),
        source_row: (!model.original).then(|| below(theme::control_height(ctx))),
    }
}

/// Divide the body's `height`. If it is not enough, the Source block gets
/// smaller first, then the warning, then the tools go. If there is no room
/// for the Source row either, the tools get its place as long as they fit.
/// Without room for the warnings and the result, Copy would be off.
pub(super) fn divide(ctx: &Context, model: &ResultModel, width: f32, height: f32) -> Rows {
    let fixed = fixed(ctx, model, width);
    let mut left = height - fixed.around;
    // The warning takes at least this much.
    let check = model
        .check
        .as_ref()
        .map_or(0.0, |_| check::wanted_height(ctx, model.item_id) + space::S);

    let source_row = fixed
        .source_row
        // With room for a line of the source, or its button would go when
        // it is pressed.
        .filter(|row| left >= check + CARD_MIN + row + space::S + SOURCE_BLOCK_MIN);
    let open = source_row.is_some() && source_open(ctx);
    left -= source_row.unwrap_or(0.0) + if open { space::S } else { 0.0 };
    let source_wanted = if open { SOURCE_BLOCK_WANTED } else { 0.0 };

    let tools = fixed
        .tools
        .filter(|tools| left - tools >= check + CARD_MIN + source_wanted);
    left -= tools.unwrap_or(0.0);

    let check = model.check.as_ref().map_or(0.0, |view| {
        // Who opens the list wants to read it.
        let card = if check::is_open(ctx, model.item_id) {
            CARD_MIN
        } else {
            CARD_WANTED
        };
        let most = left - card - source_wanted - space::S;
        check::height(ctx, view, model.item_id, width - 2.0 * space::L, most)
    });
    if model.check.is_some() {
        left -= check + space::S;
    }

    let source = if open {
        let source = (left - CARD_WANTED).clamp(SOURCE_BLOCK_WANTED, SOURCE_BLOCK);
        source.min(left - CARD_MIN).max(SOURCE_BLOCK_MIN)
    } else {
        0.0
    };
    Rows {
        check,
        tools: tools.is_some(),
        card: (left - source).max(CARD_MIN),
        source_row: source_row.is_some(),
        source,
    }
}

/// The height that shows everything and leaves [`TEXT`] for the result.
/// `source` is whether the Source block counts: opened later, it takes its
/// room from the text instead of making the window jump.
pub fn wanted_height(ctx: &Context, model: &ResultModel, source: bool) -> f32 {
    let fixed = fixed(ctx, model, WIDTH);
    let source = if source && !model.original {
        SOURCE_BLOCK + space::S
    } else {
        0.0
    };
    let check = model.check.as_ref().map_or(0.0, |view| {
        check::usual_height(ctx, view, WIDTH - 2.0 * space::L) + space::S
    });
    let around = fixed.around + check + fixed.tools.unwrap_or(0.0);
    let rows = around + fixed.source_row.unwrap_or(0.0) + source + CARD_FRAME + TEXT;
    let window = widgets::HEADER_HEIGHT + rows + widgets::footer_height(ctx);
    window.max(MIN_HEIGHT).ceil()
}

#[cfg(test)]
mod tests {
    use super::super::{copy_enabled, draw, Next, Refine, Tools, COPY_FAILED};
    use super::*;
    use crate::checks::{Finding, Issue};
    use crate::ui::check::CheckView;
    use crate::ui::widgets::{Icon, Kind, Tone};
    use egui::vec2;
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;

    /// The window as it was before there were tools: whether everything
    /// fitted, so that Copy was on.
    fn fitted_before(ui: &mut egui::Ui, model: &ResultModel) -> bool {
        let mut fits = false;
        widgets::transient_window(ui, |ui| {
            widgets::header(ui, "Review result", Some(&model.action_label), |_| {});
            widgets::with_footer(
                ui,
                &[("Enter", "copy"), ("Esc", "later")],
                |ui| fits = body_before(ui, model),
                |ui| {
                    widgets::button(ui, Kind::DangerGhost, "Discard", None);
                    widgets::button(ui, Kind::Secondary, "Later", None);
                    widgets::button(ui, Kind::Primary, "Copy", Some(Icon::Copy));
                },
            );
        });
        fits
    }

    fn body_before(ui: &mut egui::Ui, model: &ResultModel) -> bool {
        let limit = ui.max_rect();
        let margin = egui::Margin {
            left: space::L as i8,
            right: space::L as i8,
            top: space::M as i8,
            bottom: space::S as i8,
        };
        let frame = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            let ctx = &ui.ctx().clone();
            let banner_h = model.banner.as_ref().map_or(0.0, |banner| {
                widgets::banner_height(ctx, ui.available_width(), banner) + space::S
            });
            let check_h = model
                .check
                .as_ref()
                .map_or(0.0, |_| check::wanted_height(ctx, model.item_id) + space::S);
            let source_row = theme::control_height(ctx) + space::S;
            let least = check_h + banner_h + 48.0 + source_row + space::S;
            let has_source = ui.available_height() >= least + 20.0;
            let open = has_source && source_open(ctx);
            let mut below = if has_source { source_row } else { 0.0 };
            below += if open { space::S } else { 0.0 };
            if let Some(view) = &model.check {
                let listed = check::is_open(ctx, model.item_id);
                let wanted = if listed { 48.0 } else { 72.0 };
                let source = if open { 40.0 } else { 0.0 };
                let others = banner_h + wanted + below + source + space::S;
                check::banner(ui, view, model.item_id, ui.available_height() - others);
            }
            if let Some(banner) = &model.banner {
                widgets::banner(ui, Tone::Bad, banner);
            }
            let mut source_h = 0.0;
            if open {
                let left = ui.available_height() - below;
                source_h = (left - 72.0).clamp(40.0, 84.0);
                source_h = source_h.min(left - 48.0).max(20.0);
            }
            let card = (ui.available_height() - below - source_h).max(48.0);
            let width = ui.available_width();
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, egui::Color32::WHITE))
                .inner_margin(egui::Margin::symmetric(space::M as i8, 10))
                .show(ui, |ui| {
                    ui.set_width(width - 2.0 * space::M - 2.0);
                    egui::ScrollArea::vertical()
                        .id_salt("before")
                        .max_height(card - 22.0)
                        .min_scrolled_height(card - 22.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(&model.result_text).wrap());
                        });
                });
            if !has_source {
                return;
            }
            ui.horizontal(|ui| {
                widgets::button(ui, Kind::Ghost, "Source", Some(Icon::ChevronRight));
            });
            if open {
                egui::ScrollArea::vertical()
                    .id_salt("source before")
                    .max_height(source_h)
                    .min_scrolled_height(source_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(&model.source_text).wrap());
                    });
            }
        });
        let content = frame.response.rect;
        content.top() >= limit.top() - 0.5
            && content.bottom() <= limit.bottom() + 0.5
            && content.right() <= limit.right() + 0.5
    }

    /// So many findings, each of about two rows.
    fn findings(count: usize) -> Vec<Finding> {
        let finding = |n| Finding {
            issue: Issue::Term {
                source: format!("Datenschutzgrundverordnung {n}"),
                target: "General Data Protection Regulation".into(),
            },
            near: Some("Die Frist steht im Original, fehlt aber…".into()),
        };
        (1..=count).map(finding).collect()
    }

    /// The most buttons there can be, for which 416 pt need two lines.
    fn model(banner: Option<&str>) -> ResultModel {
        let text = "I went to the office yesterday, and the meeting was cancelled. ".repeat(20);
        ResultModel {
            result_text: text.clone(),
            action_label: "Fix grammar".into(),
            source_char_count: text.len(),
            source_text: text,
            banner: banner.map(String::from),
            can_close_banner: false,
            check: None,
            item_id: 1,
            original: false,
            tools: Some(Tools {
                changes: Some(super::super::Changes {
                    from: "Something else".into(),
                    mostly_from: 0.5,
                    open: false,
                }),
                refine: Refine::To("api.anthropic.com".into()),
                previous: Some(0),
                next: Some(Next::User(2)),
                switches_to_next: true,
                ..Default::default()
            }),
        }
    }

    fn set_source_open(ctx: &Context, open: bool) {
        ctx.data_mut(|d| d.insert_temp(source_open_id(), open));
    }

    /// Whatever the size: where Copy was on without the tools, it is on
    /// with them.
    #[test]
    fn the_tools_never_switch_copy_off() {
        // Seven lines at 520 pt: more than any message of today.
        let long = "Die Frist steht im Original, fehlt aber in der Übersetzung. ".repeat(8);
        let banners = [
            (None, 0),
            (Some(COPY_FAILED), 0),
            (Some(long.as_str()), 0),
            (None, 1),
            (None, 3),
            (None, 20),
            (Some(COPY_FAILED), 20),
        ];
        let mut on = 0;
        let mut hidden = 0;
        for width in [416.0, 520.0] {
            for (banner, found) in banners {
                for (open, listed) in [(false, false), (true, false), (true, true)] {
                    if listed && found < 20 {
                        continue;
                    }
                    let before = std::cell::Cell::new(false);
                    let model = ResultModel {
                        check: CheckView::new(&findings(found), false),
                        ..model(banner)
                    };
                    let mut now = Harness::builder()
                        .with_context_setup(crate::ui::theme::install)
                        .with_size(vec2(width, 760.0))
                        .build_ui(|ui| {
                            draw(ui, &mut model.clone());
                        });
                    let mut then = Harness::builder()
                        .with_context_setup(crate::ui::theme::install)
                        .with_size(vec2(width, 760.0))
                        .build_ui(|ui| before.set(fitted_before(ui, &model)));
                    for view in [&mut now, &mut then] {
                        set_source_open(&view.ctx, open);
                        if listed {
                            view.get_by_label_contains("Show all").click();
                            view.run_steps(2);
                        }
                    }
                    for height in (200..=760).step_by(8) {
                        for view in [&mut now, &mut then] {
                            view.set_size(vec2(width, height as f32));
                            view.run_steps(2);
                        }
                        let case = format!(
                            "{width}×{height}, {banner:?}, {found} findings, listed {listed}, \
                             source {open}"
                        );
                        if before.get() {
                            on += 1;
                            assert!(copy_enabled(&now.ctx), "{case}");
                        }
                        let shown = super::super::tools_shown_id();
                        let shown = now.ctx.data(|d| d.get_temp::<bool>(shown));
                        hidden += usize::from(shown == Some(false) && copy_enabled(&now.ctx));
                    }
                }
            }
        }
        assert!(on > 500, "{on}: the old window is really measured");
        assert!(hidden > 20, "{hidden}: and the rows do give way");
    }

    /// At the height it asks for, everything is there and the text has its
    /// room. Opening the source later leaves enough of it.
    #[test]
    fn the_wanted_height_leaves_room_for_the_text() {
        let long = "Die Frist steht im Original, fehlt aber in der Übersetzung. ".repeat(8);
        for (banner, can_close_banner, found) in [
            (None, false, 0),
            (Some(COPY_FAILED), false, 0),
            (Some(COPY_FAILED), true, 0),
            (Some(&long), false, 0),
            (Some(&long), true, 0),
            (None, false, 1),
            (Some(COPY_FAILED), true, 3),
            (None, false, 20),
        ] {
            for source in [false, true] {
                let model = ResultModel {
                    can_close_banner,
                    check: CheckView::new(&findings(found), false),
                    ..model(banner)
                };
                let mut view = Harness::builder()
                    .with_context_setup(crate::ui::theme::install)
                    .with_size(vec2(WIDTH, 300.0))
                    .build_ui(|ui| {
                        draw(ui, &mut model.clone());
                    });
                view.run();
                let height = wanted_height(&view.ctx, &model, source);
                assert!(height >= MIN_HEIGHT);
                view.set_size(vec2(WIDTH, height));
                set_source_open(&view.ctx, source);
                view.run();
                let body = height - widgets::HEADER_HEIGHT - widgets::footer_height(&view.ctx);
                let rows = divide(&view.ctx, &model, WIDTH, body);
                let case = format!("{banner:?}, {found}, source {source}: {height}, {rows:?}");
                assert!(rows.tools && copy_enabled(&view.ctx), "{case}");
                assert!(rows.card - CARD_FRAME >= TEXT, "{case}");
                if height > MIN_HEIGHT {
                    assert!(rows.card - CARD_FRAME < TEXT + 1.0, "{case}");
                }
                set_source_open(&view.ctx, true);
                view.run();
                let rows = divide(&view.ctx, &model, WIDTH, body);
                assert!(rows.tools && copy_enabled(&view.ctx), "{case}");
                assert_eq!(rows.source, SOURCE_BLOCK, "{case}");
            }
        }
    }

    /// Rows come and go around the button that has the focus. It keeps it:
    /// without, the next Enter would copy instead of closing the source.
    #[test]
    fn the_source_button_keeps_the_focus() {
        let small = vec2(464.0, 284.0);
        for (size, banner) in [(small, None), (vec2(WIDTH, 420.0), Some(COPY_FAILED))] {
            let mut model = model(banner);
            // One line of buttons.
            model.tools.as_mut().unwrap().next = None;
            let mut view = Harness::builder()
                .with_context_setup(crate::ui::theme::install)
                .with_size(size)
                .build_ui_state(
                    |ui, model: &mut ResultModel| {
                        draw(ui, model);
                    },
                    model,
                );
            view.run();
            let shown = |view: &Harness<'_, ResultModel>| {
                let id = super::super::tools_shown_id();
                view.ctx.data(|d| d.get_temp::<bool>(id)).unwrap()
            };
            assert!(shown(&view));
            view.get_by_label("Source").focus();
            view.run();
            for open in [true, false] {
                view.key_press(egui::Key::Enter);
                view.run();
                assert_eq!(source_open(&view.ctx), open);
                assert!(view.get_by_label("Source").is_focused(), "{size}, {open}");
            }
            if size == small {
                view.key_press(egui::Key::Enter);
                view.run();
                assert!(!shown(&view), "no room for both");
            }
            view.state_mut().banner = None;
            view.run();
            assert!(view.get_by_label("Source").is_focused(), "{size}");
        }
    }
}
