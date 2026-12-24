//! How high the Review window wants to be, and which rows give way when the
//! screen has no room for it.
//!
//! Copy and Enter work only while everything fits ([`super::copy_enabled`]),
//! so no row that was added for convenience may be the one that doesn't.

use egui::{Context, Id};

use super::ResultModel;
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

/// Height of the expanded Source block, and what is left of it in a window
/// that is too small.
const SOURCE_BLOCK: f32 = 84.0;
const SOURCE_BLOCK_MIN: f32 = 40.0;

/// Least height of the card with the result, its margins included.
const CARD_MIN: f32 = 48.0;
/// The card's margins and border, above and below together.
pub(super) const CARD_FRAME: f32 = 22.0;

/// The heights of the rows between the header and the footer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rows {
    /// Whether there is room for the tools.
    pub(super) tools: bool,
    pub(super) card: f32,
    /// The Source block, if it is open.
    pub(super) source: f32,
}

/// Heights of the rows around the card, each with the space below it.
#[derive(Debug, Clone, Copy)]
struct Fixed {
    /// The body's margins, the banner and the Source row.
    around: f32,
    /// The tools, if there are any.
    tools: Option<f32>,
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
    if !model.original {
        around += below(theme::control_height(ctx));
    }
    let tools = model.tools.as_ref();
    Fixed {
        around,
        tools: tools.map(|tools| below(tools.height(ctx, width))),
    }
}

/// Divide the body's `height`. If it is not enough, the Source block gets
/// smaller first, then the tools go: what is left is never more than before
/// there were any, so they are no reason for Copy to be off.
pub(super) fn divide(ctx: &Context, model: &ResultModel, width: f32, height: f32) -> Rows {
    let fixed = fixed(ctx, model, width);
    let free = height - fixed.around;
    let open = !model.original && source_open(ctx);

    let split = |tools: f32| {
        let left = free - tools;
        let source = if open {
            (left - CARD_MIN - space::S).clamp(SOURCE_BLOCK_MIN, SOURCE_BLOCK)
        } else {
            0.0
        };
        let card = left - if open { source + space::S } else { 0.0 };
        (source, card)
    };
    if let Some(tools) = fixed.tools {
        let (source, card) = split(tools);
        if card >= CARD_MIN {
            return Rows {
                tools: true,
                card,
                source,
            };
        }
    }
    let (source, card) = split(0.0);
    Rows {
        tools: false,
        card: card.max(CARD_MIN),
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
    let rows = fixed.around + fixed.tools.unwrap_or(0.0) + source + CARD_FRAME + TEXT;
    let window = widgets::HEADER_HEIGHT + rows + widgets::footer_height(ctx);
    window.max(MIN_HEIGHT).ceil()
}

#[cfg(test)]
mod tests {
    use super::super::{copy_enabled, draw, Next, Refine, Tools, COPY_FAILED};
    use super::*;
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
            if let Some(banner) = &model.banner {
                widgets::banner(ui, Tone::Bad, banner);
            }
            let open = source_open(ui.ctx());
            let below = theme::control_height(ui.ctx())
                + space::S
                + if open { 84.0 + space::S } else { 0.0 };
            let card = (ui.available_height() - below).max(48.0);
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
            ui.horizontal(|ui| {
                widgets::button(ui, Kind::Ghost, "Source", Some(Icon::ChevronRight));
            });
            if open {
                egui::ScrollArea::vertical()
                    .id_salt("source before")
                    .max_height(84.0)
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
        let check = "Die Frist steht im Original, fehlt aber in der Übersetzung. ".repeat(8);
        let both = format!("{COPY_FAILED} {check}");
        let mut on = 0;
        let mut hidden = 0;
        for width in [416.0, 520.0] {
            for banner in [None, Some(COPY_FAILED), Some(&check), Some(&both)] {
                for open in [false, true] {
                    let before = std::cell::Cell::new(false);
                    let model = model(banner);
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
                    set_source_open(&now.ctx, open);
                    set_source_open(&then.ctx, open);
                    for height in (200..=760).step_by(8) {
                        for view in [&mut now, &mut then] {
                            view.set_size(vec2(width, height as f32));
                            view.run_steps(2);
                        }
                        let case = format!("{width}×{height}, {banner:?}, source {open}");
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
        for (banner, can_close_banner) in [
            (None, false),
            (Some(COPY_FAILED), false),
            (Some(COPY_FAILED), true),
            (Some(&long), false),
            (Some(&long), true),
        ] {
            for source in [false, true] {
                let model = ResultModel {
                    can_close_banner,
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
                let case = format!("{banner:?}, source {source}: {height}, {rows:?}");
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
