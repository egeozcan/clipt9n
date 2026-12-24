//! How high the Review window wants to be, and which rows give way when the
//! screen has no room for it.
//!
//! Copy and Enter work only while everything fits ([`super::copy_enabled`]),
//! so no row that was added for convenience may be the one that doesn't.

use egui::{Context, Id};

use super::tools::Shown;
use super::{MemoryRow, ResultModel};
use crate::ui::check::{self, CheckView};
use crate::ui::theme::{self, size, space};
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
/// What it keeps of the warning's room while the text is edited, also if all
/// findings are listed: four lines.
const CARD_EDITED: f32 = CARD_FRAME + 4.0 * size::READING_LINE;

/// The heights of the rows between the header and the footer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rows {
    /// Whether there is only one line for the notice.
    pub(super) short_notice: bool,
    /// The warning. Solved in the open editor, it leaves its room.
    pub(super) check: f32,
    pub(super) tools: Shown,
    pub(super) card: f32,
    /// Whether there is room for the Source row.
    pub(super) source_row: bool,
    /// The Source block, if it is open.
    pub(super) source: f32,
    /// Whether there is room for the line about the memory.
    pub(super) memory: bool,
}

/// Heights of the rows around the card, each with the space below it.
#[derive(Debug, Clone, Copy)]
struct Fixed {
    /// The body's margins.
    around: f32,
    /// The notice, whole and as one line.
    notice: [f32; 2],
    /// The tools, if there are any: all, and those that send nothing.
    tools: Option<[f32; 2]>,
    /// The row with the button for the source. An original has none.
    source_row: Option<f32>,
    /// The line about the memory, if there is one.
    memory: f32,
}

/// Measure them for a window of `width`.
fn fixed(ctx: &Context, model: &ResultModel, width: f32) -> Fixed {
    let width = width - 2.0 * space::L;
    let below = |height: f32| height + space::S;
    let notice = model.banner.as_ref().map_or([0.0; 2], |banner| {
        let width = match model.can_close_banner {
            true => width - super::close_width(ctx),
            false => width,
        };
        let line = widgets::banner_height(ctx, f32::INFINITY, "x");
        [
            below(widgets::banner_height(ctx, width, banner)),
            below(line),
        ]
    });
    let tools = model.tools.as_ref();
    let tools = tools.map(|tools| {
        [Shown::All, Shown::Local].map(|shown| below(tools.height(ctx, width, shown)))
    });
    Fixed {
        around: space::M + space::S,
        notice,
        tools,
        source_row: (!model.original).then(|| below(theme::control_height(ctx))),
        memory: match model.memory.has_line() {
            true => below(MemoryRow::height(ctx)),
            false => 0.0,
        },
    }
}

/// The warning when the editor was opened, or as it is since then.
#[derive(Clone)]
struct Kept {
    editor: Id,
    /// Whether all findings were listed.
    listed: bool,
    view: Option<CheckView>,
    height: f32,
}

fn kept_id() -> Id {
    Id::unique("clipt9n.review.kept_check")
}

/// The height of the warning as long as the text is edited: what the user
/// solves there takes no line away, or the text would move under the
/// pointer.
fn kept_height(ctx: &Context, model: &ResultModel) -> Option<f32> {
    let editor = model.tools.as_ref()?.editing?;
    let kept: Kept = ctx.data(|d| d.get_temp(kept_id()))?;
    let is_same = kept.editor == editor && kept.listed == check::is_open(ctx, model.item_id);
    // Unchanged, it follows the window.
    (is_same && kept.view != model.check && kept.height > 0.0).then_some(kept.height)
}

/// Remember the height that the warning got while the text is edited.
pub(super) fn keep_height(ctx: &Context, model: &ResultModel, rows: Rows) {
    let editor = model.tools.as_ref().and_then(|tools| tools.editing);
    let Some(editor) = editor.filter(|_| kept_height(ctx, model).is_none()) else {
        return;
    };
    let kept = Kept {
        editor,
        listed: check::is_open(ctx, model.item_id),
        view: model.check.clone(),
        height: rows.check,
    };
    ctx.data_mut(|d| d.insert_temp(kept_id(), kept));
}

/// Divide the body's `height`. If it is not enough, the Source block gets
/// smaller first, then the warning, then the tools go, then the line about
/// the memory. Where only the tools or the closed Source row fit, the tools
/// get the place: they do more, and the memory's tick gets the line then.
///
/// While the text is edited, the line about the memory takes what everything
/// above the text leaves: it can come and go with each key, and nothing may
/// move then. Always so do a tick alone, because there is a place for it beside
/// the source, and a suggestion, which can wait
/// ([`MemoryRow::comes_last`]).
///
/// Without room for the warnings and the result, Copy would be off, so in
/// the end the notice has one line only.
pub(super) fn divide(ctx: &Context, model: &ResultModel, width: f32, height: f32) -> Rows {
    let fixed = fixed(ctx, model, width);
    let kept = kept_height(ctx, model);
    let has_check = model.check.is_some() || kept.is_some();
    let mut left = height - fixed.around;
    // The warning takes at least this much.
    let check = if has_check {
        check::wanted_height(ctx, model.item_id) + space::S
    } else {
        0.0
    };
    let [notice, line] = fixed.notice;
    let short_notice = left - notice < check + CARD_MIN;
    left -= if short_notice { line } else { notice };

    let editing = model.tools.as_ref().is_some_and(|t| t.editing.is_some());
    let is_last = editing || model.memory.comes_last();
    let fits = |left: f32, height: f32| left - height >= check + CARD_MIN;
    let wants_open = source_open(ctx);
    let source_row = fixed
        .source_row
        // With room for a line of the source, or its button would go when
        // it is pressed.
        .filter(|row| fits(left, row + space::S + SOURCE_BLOCK_MIN));
    let source_wanted = |row: Option<f32>| match row {
        Some(row) if wants_open => row + space::S + SOURCE_BLOCK_WANTED,
        row => row.unwrap_or(0.0),
    };
    let mut memory =
        fixed.memory > 0.0 && !is_last && fits(left, source_wanted(source_row) + fixed.memory);
    if memory {
        left -= fixed.memory;
    }

    let width = width - 2.0 * space::L;
    // Next to the Source row, which has room for the address, and without it.
    let tools = model.tools.as_ref().zip(fixed.tools);
    let tools = tools.map(|(tools, [all, local])| {
        let alone = match tools.needs_room_for_note(ctx, width) {
            true => (Shown::Local, local),
            false => (Shown::All, all),
        };
        [(Shown::All, all), alone]
    });
    let source_row = source_row.filter(|row| {
        tools.is_none_or(|[(_, beside), (_, alone)]| fits(left, row + beside) || !fits(left, alone))
    });
    let open = source_row.is_some() && wants_open;
    left -= source_row.unwrap_or(0.0) + if open { space::S } else { 0.0 };
    let source_wanted = if open { SOURCE_BLOCK_WANTED } else { 0.0 };

    let tools = tools.map(|[beside, alone]| match source_row {
        Some(_) => beside,
        None => alone,
    });
    let tools = tools.filter(|(_, height)| fits(left, height + source_wanted));
    let (tools, tools_height) = tools.unwrap_or_default();
    left -= tools_height;

    let card = if editing {
        CARD_EDITED
    } else if check::is_open(ctx, model.item_id) {
        // Who opens the list wants to read it.
        CARD_MIN
    } else {
        CARD_WANTED
    };
    let most = left - card - source_wanted - space::S;
    let most = most.max(check::least_height(ctx));
    let height = |view: &CheckView, most| check::height(ctx, view, model.item_id, width, most);
    let check = match (&model.check, kept.map(|kept| kept.min(most))) {
        (Some(view), Some(kept)) => height(view, kept).max(kept),
        (Some(view), None) => height(view, most),
        (None, kept) => kept.unwrap_or(0.0),
    };
    if has_check {
        left -= check + space::S;
    }
    // Without the place beside the source, it is needed more.
    let least = match source_row {
        None if !editing && !model.memory.line(false).can_be_left_out() => CARD_MIN,
        _ => CARD_EDITED + source_wanted,
    };
    if fixed.memory > 0.0 && is_last && left - fixed.memory >= least {
        memory = true;
        left -= fixed.memory;
    }

    let source = if open {
        let source = (left - CARD_WANTED).clamp(SOURCE_BLOCK_WANTED, SOURCE_BLOCK);
        source.min(left - CARD_MIN).max(SOURCE_BLOCK_MIN)
    } else {
        0.0
    };
    Rows {
        short_notice,
        check,
        tools,
        card: (left - source).max(CARD_MIN),
        source_row: source_row.is_some(),
        source,
        memory,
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
    let tools = fixed.tools.map_or(0.0, |[all, _]| all);
    let around = fixed.around + fixed.notice[0] + check + tools + fixed.memory;
    let rows = around + fixed.source_row.unwrap_or(0.0) + source + CARD_FRAME + TEXT;
    let window = widgets::HEADER_HEIGHT + rows + widgets::footer_height(ctx);
    window.max(MIN_HEIGHT).ceil()
}

#[cfg(test)]
mod tests {
    use super::super::COPY_FAILED;
    use super::super::{copy_enabled, draw, memory_seen, Next, Refine, Says, Seen, Tools};
    use super::*;
    use crate::checks::{Finding, Issue};
    use crate::ui::check::CheckView;
    use crate::ui::widgets::{Icon, Kind, Tone};
    use egui::vec2;
    use egui_kittest::kittest::{NodeT, Queryable};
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
                let most = ui.available_height() - others;
                let width = ui.available_width();
                let height = check::height(ctx, view, model.item_id, width, most);
                check::banner(ui, view, model.item_id, height);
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
            memory: MemoryRow::default(),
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

    fn suggestion() -> crate::memory::Suggestion {
        crate::memory::Suggestion {
            lang: "de".into(),
            code: "en".into(),
            source: "Datenschutz-Grundverordnung".into(),
            target: "General Data Protection Regulation".into(),
            instead: "Basic Data Protection Ordinance".into(),
            count: 3,
        }
    }

    /// A tick alone, what is said without one, and both: there the tick
    /// stands in the row of the source. The last has the most buttons.
    fn memory_rows() -> [MemoryRow; 4] {
        let says = |says, tick| MemoryRow {
            says: Some(says),
            tick,
            question: false,
        };
        let (stored, is_on) = ("12 months ago".into(), true);
        [
            MemoryRow {
                tick: Some(true),
                ..MemoryRow::default()
            },
            says(Says::Ask, None),
            says(Says::Saved { stored, is_on }, Some(true)),
            says(Says::Often(suggestion()), Some(true)),
        ]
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
                        let shown = now.ctx.data(|d| d.get_temp::<Shown>(shown));
                        let is_hidden = shown == Some(Shown::None);
                        hidden += usize::from(is_hidden && copy_enabled(&now.ctx));
                    }
                }
            }
        }
        assert!(on > 500, "{on}: the old window is really measured");
        assert!(hidden > 20, "{hidden}: and the rows do give way");
    }

    /// Only the tools give way to the memory, or the Source row in their
    /// place. Copy is on as without it. A tick counts as seen only where it is,
    /// and wherever there is a place for one, it is there.
    #[test]
    fn the_memory_only_takes_what_is_left() {
        let (mut lines, mut ticks, mut none) = (0, 0, 0);
        let heights = || (200..=520).step_by(20).map(|height| height as f32);
        for (width, banner, found) in [
            (416.0, None, 0),
            (416.0, Some(COPY_FAILED), 3),
            (520.0, None, 0),
            (520.0, None, 1),
            (520.0, Some(COPY_FAILED), 20),
        ] {
            for (editing, source) in [(false, false), (false, true), (true, false)] {
                let mut without = ResultModel {
                    check: CheckView::new(&findings(found), false),
                    ..model(banner)
                };
                without.tools.as_mut().unwrap().editing = editing.then(|| Id::unique("a"));
                let at = |view: &mut View<'_>, height| {
                    let size = vec2(width, height);
                    set_source_open(&view.ctx, source);
                    view.set_size(size + AROUND);
                    view.run_steps(2);
                    (copy_enabled(&view.ctx), rows(view, size))
                };
                let any = vec2(width, 300.0);
                let mut plain = view(without.clone(), any);
                let before: Vec<_> = heights().map(|h| at(&mut plain, h)).collect();
                assert_eq!(memory_seen(&plain.ctx), Seen::default());
                for memory in memory_rows() {
                    let with = ResultModel {
                        memory: memory.clone(),
                        ..without.clone()
                    };
                    let mut with = view(with, any);
                    for (height, (could_copy, then)) in heights().zip(&before) {
                        let (can_copy, now) = at(&mut with, height);
                        let case = format!(
                            "{width} x {height}, {banner:?}, {found} findings, \
                             editing {editing}, source {source}, {memory:?}"
                        );
                        assert_eq!(can_copy, *could_copy, "{case}");
                        if editing || !now.memory {
                            assert_eq!(now.source_row, then.source_row, "{case}");
                        } else if now.source_row != then.source_row {
                            // One of the two is there, as before.
                            assert_eq!(now.source_row, now.tools == Shown::None, "{case}");
                        }
                        assert!(!editing || now.tools == then.tools, "{case}");
                        assert!(!editing || now.check == then.check, "{case}");

                        let seen = memory_seen(&with.ctx);
                        assert_eq!(seen.line, now.memory, "{case}");
                        let tick = with.query_by_label("Remember this translation");
                        assert_eq!(tick.is_some(), seen.tick, "{case}");
                        let has_place = now.source_row || now.memory;
                        assert_eq!(seen.tick, has_place && memory.tick.is_some(), "{case}");
                        if !editing && !has_place {
                            let line = MemoryRow::height(&with.ctx) + space::S;
                            assert!(now.card < CARD_MIN + line, "{case}: {}", now.card);
                        }
                        if let Some(tick) = tick {
                            assert!(tick.rect().right() <= width + 8.0 - space::L, "{case}");
                        }
                        lines += usize::from(seen.line);
                        ticks += usize::from(seen.tick);
                        none += usize::from(can_copy && seen == Seen::default());
                    }
                }
            }
        }
        assert!(
            lines > 300 && ticks > 300 && none > 20,
            "{lines}, {ticks}, {none}"
        );
    }

    /// In the smallest windows, the buttons and the tick both have a place,
    /// also where the Source row had to go for the buttons. A warning takes the
    /// tick's, but then there is none. It is there when the warning is solved
    /// and the editor closed.
    #[test]
    fn a_small_window_has_the_tools_and_the_tick() {
        for size in [vec2(480.0, 300.0), vec2(464.0, 308.0)] {
            for (few, memory) in [true, false]
                .into_iter()
                .flat_map(|few| memory_rows().map(|memory| (few, memory)))
            {
                let mut model = model(None);
                if few {
                    let tools = model.tools.as_mut().unwrap();
                    (tools.previous, tools.next, tools.changes) = (None, None, None);
                }
                let case = format!("{size}, few {few}, {memory:?}");
                let mut view = view(model, size);
                let check = |view: &View<'_>, tick: Option<bool>| {
                    let shown = rows(view, size);
                    assert!(copy_enabled(&view.ctx), "{case}");
                    // Two lines of them may not fit below a warning.
                    let may_go = !few && shown.check > 0.0;
                    assert!(may_go || shown.tools == Shown::All, "{case}");
                    assert_eq!(memory_seen(&view.ctx).tick, tick.is_some(), "{case}");
                    shown
                };
                set_findings(&mut view, 1);
                let warned = check(&view, None);
                set_editing(&mut view, Some("a"));
                assert_eq!(check(&view, None), warned, "{case}");
                set_findings(&mut view, 0);
                assert_eq!(check(&view, None), warned, "{case}");
                set_editing(&mut view, None);
                view.state_mut().memory = memory.clone();
                view.run();
                check(&view, memory.tick);
            }
        }
    }

    /// A line of its own for the tick would cost the result a line, and
    /// beside the source there is a place for it.
    #[test]
    fn the_tick_takes_no_line_from_a_short_result() {
        let [tick, ..] = memory_rows();
        for width in [416.0, 480.0, 520.0] {
            let mut beside = 0;
            for height in (240..=520).step_by(10) {
                let size = vec2(width, height as f32);
                let mut view = view(model(None), size);
                let card = rows(&view, size).card;
                view.state_mut().memory = tick.clone();
                view.run();
                let now = rows(&view, size);
                let case = format!("{size}");
                assert!(now.card >= card.min(CARD_EDITED), "{case}: {}", now.card);
                assert_eq!(memory_seen(&view.ctx).tick, now.source_row, "{case}");
                beside += usize::from(now.source_row && !now.memory);
            }
            assert!(beside > 2, "{width}: {beside}");
        }
    }

    /// A suggestion can wait for the next time, and what the tick says is as
    /// important when the text isn't remembered. With a suggestion, the
    /// buttons, the warning, the source and the tick are where they are
    /// without it.
    #[test]
    fn what_can_wait_takes_no_place_from_anything_else() {
        let [tick, .., suggested] = memory_rows();
        let sent = Says::SentWith {
            count: 2,
            can_show: true,
        };
        let sent = MemoryRow {
            says: Some(sent),
            ..tick.clone()
        };
        let secret = MemoryRow {
            says: Some(Says::Secret),
            ..MemoryRow::default()
        };
        let (mut lines, mut none, mut beside) = (0, 0, 0);
        for width in [416.0, 464.0, 480.0, 520.0] {
            for (found, height) in [0, 2]
                .into_iter()
                .flat_map(|found| (240..=520).step_by(10).map(move |height| (found, height)))
            {
                let size = vec2(width, height as f32);
                let without = ResultModel {
                    check: CheckView::new(&findings(found), false),
                    ..model(None)
                };
                let mut view = view(without, size);
                let mut with = |memory: &MemoryRow| {
                    view.state_mut().memory = memory.clone();
                    view.run();
                    let not_remembered = "Not remembered: may contain a password or key";
                    let says = view.query_by_label(not_remembered).is_some();
                    let add = view.query_by_label("Add to glossary…").is_some();
                    let show = view.query_by_label("Show").is_some();
                    (rows(&view, size), memory_seen(&view.ctx), says, add || show)
                };
                let (nothing, ..) = with(&MemoryRow::default());
                let (ticked, tick_seen, ..) = with(&tick);
                let (now, seen, _, add) = with(&suggested);
                let (kept_out, _, says, _) = with(&secret);
                // As high as a suggestion, and it can be left out as well.
                assert_eq!(with(&sent), (now, seen, false, add), "{size}");
                let case = format!("{size}, {found} findings");
                for rows in [ticked, now, kept_out] {
                    assert_eq!(rows.tools, nothing.tools, "{case}");
                    assert_eq!(rows.source_row, nothing.source_row, "{case}");
                    assert_eq!(rows.check, nothing.check, "{case}");
                }
                assert_eq!(seen.tick, tick_seen.tick, "{case}");
                assert_eq!(add, seen.says, "{case}");
                assert!(!add || now.card >= CARD_EDITED, "{case}: {}", now.card);
                if nothing.source_row {
                    let least = nothing.card.min(CARD_EDITED);
                    assert!(kept_out.card >= least, "{case}: {}", kept_out.card);
                    assert!(says, "{case}");
                    beside += usize::from(!kept_out.memory);
                }
                lines += usize::from(add);
                none += usize::from(!add);
            }
        }
        assert!(
            lines > 50 && none > 50 && beside > 20,
            "{lines}, {none}, {beside}"
        );
    }

    /// It comes and goes with each key while the user writes: a password can
    /// be on its way.
    #[test]
    fn the_editor_keeps_its_place_when_the_memory_says_something() {
        for size in [
            (520.0, 520.0),
            (416.0, 420.0),
            (480.0, 300.0),
            (464.0, 308.0),
        ] {
            let size = egui::Vec2::from(size);
            for found in [0, 3] {
                let mut view = view(model(None), size);
                set_findings(&mut view, found);
                set_editing(&mut view, Some("a"));
                let editor = |view: &View<'_>| view.get_by_label("Result").rect().left_top();
                let place = editor(&view);
                let source = view.query_by_label("Source").map(|s| s.rect().left_top());
                for memory in memory_rows().into_iter().chain([MemoryRow::default()]) {
                    view.state_mut().memory = memory.clone();
                    view.run();
                    assert_eq!(editor(&view), place, "{size}, {found}, {memory:?}");
                    assert!(copy_enabled(&view.ctx));
                    let now = view.query_by_label("Source").map(|s| s.rect().left_top());
                    assert_eq!(now, source, "{size}, {found}, {memory:?}");
                }
            }
        }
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
            let memory = memory_rows().into_iter().chain([MemoryRow::default()]);
            for (memory, source) in memory.flat_map(|m| [(m.clone(), false), (m, true)]) {
                let has_line = memory.has_line();
                let model = ResultModel {
                    can_close_banner,
                    check: CheckView::new(&findings(found), false),
                    memory,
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
                assert!(copy_enabled(&view.ctx), "{case}");
                assert_eq!(
                    (rows.tools, rows.short_notice, rows.memory),
                    (Shown::All, false, has_line),
                    "{case}"
                );
                assert!(rows.card - CARD_FRAME >= TEXT, "{case}");
                if height > MIN_HEIGHT {
                    assert!(rows.card - CARD_FRAME < TEXT + 1.0, "{case}");
                }
                set_source_open(&view.ctx, true);
                view.run();
                let rows = divide(&view.ctx, &model, WIDTH, body);
                assert!(copy_enabled(&view.ctx), "{case}");
                assert_eq!(
                    (rows.tools, rows.source, rows.memory),
                    (Shown::All, SOURCE_BLOCK, has_line),
                    "{case}"
                );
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
                view.ctx.data(|d| d.get_temp::<Shown>(id)) != Some(Shown::None)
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

    type View<'a> = Harness<'a, ResultModel>;

    /// The harness has this margin around the window.
    const AROUND: egui::Vec2 = egui::Vec2::splat(16.0);

    fn view<'a>(model: ResultModel, size: egui::Vec2) -> View<'a> {
        let mut view = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(size + AROUND)
            .build_ui_state(
                |ui, model: &mut ResultModel| {
                    draw(ui, model);
                },
                model,
            );
        view.run();
        view
    }

    fn resize(view: &mut View<'_>, size: egui::Vec2) {
        view.set_size(size + AROUND);
        view.run();
    }

    /// The rows of the window as it is now.
    fn rows(view: &View<'_>, size: egui::Vec2) -> Rows {
        let around = widgets::HEADER_HEIGHT + widgets::footer_height(&view.ctx);
        divide(&view.ctx, view.state(), size.x, size.y - around)
    }

    fn set_editing(view: &mut View<'_>, editor: Option<&str>) {
        let editor = editor.map(|name| Id::unique(("editor", name)));
        view.state_mut().tools.as_mut().unwrap().editing = editor;
        view.run();
    }

    fn set_findings(view: &mut View<'_>, count: usize) {
        view.state_mut().check = CheckView::new(&findings(count), true);
        view.run();
    }

    /// The text doesn't move under the pointer when the user solves what the
    /// warning says, or takes the solution back.
    #[test]
    fn the_editor_keeps_its_place_when_a_warning_is_solved() {
        let sizes = [
            (520.0, 520.0),
            (416.0, 420.0),
            (416.0, 700.0),
            (480.0, 300.0),
        ];
        for (size, found, listed) in sizes.into_iter().flat_map(|(width, height)| {
            [(1, false), (3, false), (9, false), (9, true)]
                .map(|(found, listed)| (vec2(width, height), found, listed))
        }) {
            let case = format!("{size}, {found}, {listed}");
            let mut view = view(model(None), size);
            set_findings(&mut view, found);
            if listed {
                view.get_by_label_contains("Show ").click();
                view.run();
            }
            set_editing(&mut view, Some("a"));
            let top = |view: &View<'_>| view.get_by_label("Result").rect().top();
            let place = top(&view);
            for left in [found - 1, 0, found, 0] {
                set_findings(&mut view, left);
                assert_eq!(top(&view), place, "{case}: {left} left");
                assert!(copy_enabled(&view.ctx), "{case}: {left} left");
                let solved = view.query_by_label("Solved");
                assert_eq!(solved.is_some(), left == 0, "{case}: {left} left");
                if let Some(solved) = solved {
                    let live = solved.accesskit_node().live();
                    assert_eq!(live, egui::accesskit::Live::Polite, "{case}");
                }
            }
            // In a smaller window it gives way like the warning itself.
            resize(&mut view, vec2(size.x, 284.0));
            assert!(copy_enabled(&view.ctx), "{case}");
            resize(&mut view, size);
            assert_eq!(top(&view), place, "{case}");

            // The room is the text's again when the editor closes, and the
            // next one starts without it.
            set_editing(&mut view, None);
            assert!(view.query_by_label("Solved").is_none(), "{case}");
            assert_eq!(rows(&view, size).check, 0.0, "{case}");
            set_editing(&mut view, Some("b"));
            assert!(view.query_by_label("Solved").is_none(), "{case}");
            assert_eq!(rows(&view, size).check, 0.0, "{case}");
        }
    }

    /// A warning that comes back while the text is edited has a row again.
    #[test]
    fn a_warning_that_comes_back_is_shown() {
        let size = vec2(WIDTH, 520.0);
        let mut view = view(model(None), size);
        set_editing(&mut view, Some("a"));
        set_findings(&mut view, 2);
        let height = rows(&view, size).check;
        assert_eq!(height, whole_height(&view, size));
        set_findings(&mut view, 1);
        assert_eq!(rows(&view, size).check, height);
    }

    /// The height of the warning with all that it says.
    fn whole_height(view: &View<'_>, size: egui::Vec2) -> f32 {
        let (check, width) = (view.state().check.as_ref(), size.x - 2.0 * space::L);
        check::height(
            &view.ctx,
            check.unwrap(),
            view.state().item_id,
            width,
            1_000.0,
        )
    }

    /// Only what the user solves leaves the warning's height as it is. A
    /// larger window shows more of it, and so does the list.
    #[test]
    fn an_unsolved_warning_follows_the_window_and_the_list() {
        let (small, large) = (vec2(WIDTH, 340.0), vec2(WIDTH, 760.0));
        let mut view = view(model(None), small);
        set_findings(&mut view, 3);
        set_editing(&mut view, Some("a"));
        let whole = whole_height(&view, large);
        assert!(rows(&view, small).check < whole);
        resize(&mut view, large);
        assert_eq!(rows(&view, large).check, whole);

        set_findings(&mut view, 9);
        set_editing(&mut view, None);
        set_editing(&mut view, Some("b"));
        set_findings(&mut view, 8);
        let before = rows(&view, large).check;
        view.get_by_label_contains("Show all").click();
        view.run();
        assert!(rows(&view, large).check > before + 40.0);
    }

    /// All findings are listed, and the text to correct is still there.
    #[test]
    fn the_editor_has_some_lines_beside_the_list() {
        for size in [vec2(WIDTH, 520.0), vec2(416.0, 520.0), vec2(WIDTH, 420.0)] {
            let mut view = view(model(None), size);
            set_findings(&mut view, 20);
            view.get_by_label_contains("Show all").click();
            view.run();
            let list = rows(&view, size);
            set_editing(&mut view, Some("a"));
            let edited = rows(&view, size);
            assert!(edited.card >= CARD_EDITED, "{size}: {edited:?}");
            assert!(edited.check < list.check, "{size}: {edited:?}");
            assert!(copy_enabled(&view.ctx));
        }
    }

    /// The line that is being written stays in sight when a row above the
    /// editor comes or goes.
    #[test]
    fn the_cursor_stays_in_sight_when_the_editor_gets_smaller() {
        let size = vec2(WIDTH, 420.0);
        let mut view = view(model(None), size);
        set_editing(&mut view, Some("a"));
        // To the last visible line of the text.
        let cursor = |view: &View<'_>| {
            let editor = view.get_by_label("Result").rect();
            let ime = view.output().platform_output.ime.unwrap();
            (ime.cursor_rect, editor)
        };
        let before = rows(&view, size).card;
        loop {
            view.key_press(egui::Key::ArrowDown);
            view.run();
            let (line, editor) = cursor(&view);
            if line.bottom() + 2.0 * size::READING_LINE > editor.top() + before {
                break;
            }
        }
        set_findings(&mut view, 3);
        let card = rows(&view, size).card;
        assert!(card < before - 40.0);
        let (line, _) = cursor(&view);
        let bottom = view.get_by_label("Source").rect().top();
        assert!(line.bottom() < bottom - space::S, "{line:?}, {bottom}");
        assert!(line.top() > bottom - card, "{line:?}, {bottom}");
    }

    /// The notice has only one line where all of it would take the last room
    /// of the result. Nothing of it is lost.
    #[test]
    fn a_long_notice_never_switches_copy_off() {
        let long = "Couldn't change the text: the connection to llm-gateway.example.com failed, \
                    because its certificate isn't valid. Your text is unchanged. Try again later.";
        let size = vec2(480.0, 300.0);
        for (found, can_close_banner) in [(0, true), (1, true), (3, true), (3, false)] {
            let model = ResultModel {
                can_close_banner,
                check: CheckView::new(&findings(found), false),
                ..model(Some(long))
            };
            let mut view = view(model, size);
            let case = format!("{found}, {can_close_banner}");
            assert!(copy_enabled(&view.ctx), "{case}");
            assert_eq!(rows(&view, size).short_notice, found > 0, "{case}");
            let notice = view.get_by_label(long).rect();
            assert!(notice.right() <= size.x + 8.0 - space::L + 0.5, "{case}");
            resize(&mut view, vec2(480.0, 520.0));
            assert!(!rows(&view, vec2(480.0, 520.0)).short_notice, "{case}");
            assert!(view.get_by_label(long).rect().height() > notice.height() - 0.5);
        }
    }

    /// A window that gets higher takes no button away, not even for the
    /// Source row.
    #[test]
    fn more_height_never_costs_the_tools() {
        for (width, found) in [416.0, 464.0, 520.0]
            .map(|w| [(w, 0), (w, 1), (w, 3)])
            .concat()
        {
            let mut few = model(None);
            let tools = few.tools.as_mut().unwrap();
            (tools.previous, tools.next, tools.changes) = (None, None, None);
            for model in [model(None), few] {
                let model = ResultModel {
                    check: CheckView::new(&findings(found), false),
                    ..model
                };
                let mut view = view(model, vec2(width, 420.0));
                let mut had = false;
                for height in (240..=520).step_by(4) {
                    let size = vec2(width, height as f32);
                    resize(&mut view, size);
                    let has = rows(&view, size).tools != Shown::None;
                    assert!(has || !had, "{width}×{height}, {found} findings");
                    had = has;
                }
                assert!(had);
            }
        }
    }

    /// Whoever edits a formatted text is told that Copy leaves the formatting
    /// behind, also where the address has its place in the same row.
    #[test]
    fn a_lost_formatting_is_told_at_every_width() {
        let mut short = 0;
        for width in (416..=560).step_by(8) {
            for with_versions in [false, true] {
                let mut model = model(None);
                let tools = model.tools.as_mut().unwrap();
                tools.is_plain = true;
                if !with_versions {
                    (tools.previous, tools.next) = (None, None);
                }
                let mut view = view(model, vec2(width as f32, 420.0));
                view.run();
                let case = format!("{width}, {with_versions}");
                let told = ["Copies without formatting", "No formatting"]
                    .map(|label| view.query_by_label(label).is_some());
                assert!(told[0] != told[1], "{case}: {told:?}");
                assert!(view.query_by_label("Sends to api.anthropic.com").is_some());
                assert!(view.query_by_label_contains(" chars").is_none(), "{case}");
                assert!(copy_enabled(&view.ctx), "{case}");
                short += usize::from(told[1]);
            }
        }
        assert!(short > 0);
    }

    /// The tick beside them gives up its label first, but not its place.
    #[test]
    fn a_lost_formatting_is_told_beside_the_tick() {
        let (mut boxes, mut labels) = (0, 0);
        let sizes = (416..=560).step_by(8).map(|width| (width, 420));
        for (width, height) in sizes.chain([(464, 308), (480, 300)]) {
            for memory in memory_rows() {
                let mut model = model(None);
                let tools = model.tools.as_mut().unwrap();
                tools.is_plain = true;
                (tools.previous, tools.next, tools.changes) = (None, None, None);
                model.memory = memory.clone();
                let size = vec2(width as f32, height as f32);
                let view = view(model, size);
                let case = format!("{size}, {memory:?}");
                if !rows(&view, size).source_row {
                    continue;
                }
                let told = ["Copies without formatting", "No formatting"]
                    .map(|label| view.query_by_label(label).is_some());
                assert!(told[0] != told[1], "{case}: {told:?}");
                assert!(view.query_by_label("Sends to api.anthropic.com").is_some());
                assert!(copy_enabled(&view.ctx), "{case}");
                let tick = view.query_by_label("Remember this translation");
                assert_eq!(tick.is_some(), memory.tick.is_some(), "{case}");
                if let Some(tick) = tick.filter(|_| memory_seen(&view.ctx).says) {
                    let is_box = tick.rect().width() < 20.0;
                    boxes += usize::from(is_box);
                    labels += usize::from(!is_box);
                }
            }
        }
        assert!(boxes > 0 && labels > 0, "{boxes}, {labels}");
    }

    /// Nothing is sent without the user seeing where: the buttons that send
    /// are there only together with the address, and so are their letters.
    #[test]
    fn the_buttons_that_send_need_the_address() {
        let (mut local, mut all) = (0, 0);
        for refine in [
            Refine::To("api.anthropic.com".into()),
            Refine::Off("Too long to change in one step".into()),
        ] {
            let note = match &refine {
                Refine::To(origin) => format!("Sends to {origin}"),
                Refine::Off(why) => why.clone(),
            };
            for (width, found) in [416.0, 480.0, 520.0].map(|w| [(w, 0), (w, 3)]).concat() {
                let mut model = ResultModel {
                    check: CheckView::new(&findings(found), false),
                    ..model(None)
                };
                model.tools.as_mut().unwrap().refine = refine.clone();
                let mut view = view(model, vec2(width, 420.0));
                for height in (240..=520).step_by(8) {
                    resize(&mut view, vec2(width, height as f32));
                    let case = format!("{width}×{height}, {found}, {note}");
                    let sends = view.query_by_label("Shorter").is_some();
                    let shown = rows(&view, vec2(width, height as f32)).tools;
                    assert_eq!(sends, view.query_by_label(&note).is_some(), "{case}");
                    assert_eq!(sends, shown == Shown::All, "{case}");
                    let edits = view.query_by_label("Edit").is_some();
                    assert_eq!(edits, shown != Shown::None, "{case}");
                    local += usize::from(shown == Shown::Local);
                    all += usize::from(sends);
                    for (key, text, acts) in
                        [(egui::Key::S, "s", sends), (egui::Key::E, "e", edits)]
                    {
                        let event = |pressed| egui::Event::Key {
                            key,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        };
                        let write = egui::Event::Text(text.into());
                        let input = egui::RawInput {
                            events: vec![event(true), write, event(false)],
                            ..Default::default()
                        };
                        let mut typed = None;
                        let ctx = view.ctx.clone();
                        let model = view.state().clone();
                        let _ =
                            ctx.run_ui(input, |ui| typed = super::super::typed(ui.ctx(), &model));
                        assert_eq!(typed.is_some(), acts, "{case}: {text}");
                    }
                }
            }
        }
        assert!(local > 5 && all > 100, "{local}, {all}");
    }
}
