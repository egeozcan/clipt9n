//! Review result window (design plan §4.4). Shown when review was on
//! (checkbox or Shift), and wherever a clipboard write failed.
//!
//! Header "Review result · <action>", an optional banner (copy failure,
//! "you copied something else meanwhile"), the buttons that work on the
//! result ([`Tools`]), a scrollable result card in a reading style, a
//! collapsible **Source** (collapsed by default, remembered for the
//! session), and a footer with **Discard** (danger ghost), **Later**
//! (secondary) and **Copy** (primary). Enter = Copy, Esc = Later — Esc is
//! never destructive; only Discard drops a result.

mod changes;
mod tools;

use egui::{Context, Id, Stroke};

pub use changes::Changes;
pub use tools::{Next, Refine, Refinement, Tools};

use crate::ui::theme::{self, size, space, text, RADIUS_CARD};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// View model for the Review result window.
#[derive(Debug, Clone, Default)]
pub struct ResultModel {
    /// `result_text` is the text from before a replacement, not a result:
    /// it has no source of its own to show.
    pub original: bool,
    /// The result text. Typing into the open editor changes it.
    pub result_text: String,
    /// The action that produced it ("Translate to Deutsch").
    pub action_label: String,
    /// Character count of the source text.
    pub source_char_count: usize,
    /// The source text (shown under the collapsible Source).
    pub source_text: String,
    /// Error / notice above the result. `None` → no banner.
    pub banner: Option<String>,
    /// The held result shown: scroll state is keyed by it, so a new
    /// result opens at the top and reopening this one keeps its place.
    pub item_id: u64,
    /// The buttons that work on the result. An original has none.
    pub tools: Option<Tools>,
}

/// Banner text for a failed clipboard write (spec §4.4, B7).
pub const COPY_FAILED: &str =
    "Couldn't write to the clipboard. Try again, or select the text and copy it manually.";

/// Banner text when an automatic copy was skipped because the clipboard
/// changed after the source was captured (spec §5).
pub const CLIPBOARD_CHANGED: &str = "You copied something else meanwhile — result held";

/// Banner over the text that an unconfirmed replacement was made from.
pub const BEFORE_REPLACEMENT: &str = "This is the text before the last replacement.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultOutcome {
    /// Copy the result to the clipboard and dismiss.
    Copy,
    /// Hide without losing anything: the result goes to Held work.
    Later,
    /// Explicitly drop the result.
    Discard,
    /// Show what was changed, or only the text.
    Changes(bool),
    /// Open or close the editor.
    Edit(bool),
    /// Show another version of the text, counted from 0.
    Show(usize),
    /// Let the service change the text.
    Refine(Refinement),
}

fn source_open_id() -> Id {
    Id::unique("clipt9n.review.source_open")
}

fn copy_enabled_id() -> Id {
    Id::unique("clipt9n.review.copy_enabled")
}

/// Whether the last [`draw`] showed the whole Review content — banner,
/// result card and Source row — inside the window. Until it does (the
/// first frame can still have the previous view's smaller size), Copy and
/// Enter→Copy stay off: the user must see what they are about to copy.
pub fn copy_enabled(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(copy_enabled_id()))
        .unwrap_or(false)
}

/// Whether the last [`draw`] had room for the [`Tools`].
fn tools_shown_id() -> Id {
    Id::unique("clipt9n.review.tools_shown")
}

fn source_open(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(source_open_id()).unwrap_or(false))
}

/// Height of the expanded Source block, and what is left of it in a window
/// that is too small.
const SOURCE_BLOCK: f32 = 84.0;
const SOURCE_BLOCK_MIN: f32 = 40.0;

/// Least height of the card with the result, its margins included.
const CARD_MIN: f32 = 48.0;
/// The card's margins and border, above and below together.
const CARD_FRAME: f32 = 22.0;

/// The heights of the rows between the header and the footer.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rows {
    /// Whether there is room for the tools.
    tools: bool,
    card: f32,
    /// The Source block, if it is open.
    source: f32,
}

/// Divide the body's `height`. If it is not enough, the Source block gets
/// smaller first, then the tools go: what is left is never more than before
/// there were any, so they are no reason for Copy to be off.
fn divide(ctx: &Context, model: &ResultModel, width: f32, height: f32) -> Rows {
    let width = width - 2.0 * space::L;
    let below = |height: f32| height + space::S;
    let banner = |text: &String| below(widgets::banner_height(ctx, width, text));
    let source_row = if model.original {
        0.0
    } else {
        below(theme::control_height(ctx))
    };
    let free =
        height - space::M - space::S - model.banner.as_ref().map_or(0.0, banner) - source_row;
    let open = !model.original && source_open(ctx);
    let tools = model.tools.as_ref();
    let tools = tools.map(|tools| below(tools.height(ctx, width)));

    let split = |tools: f32| {
        let left = free - tools;
        let source = if open {
            (left - CARD_MIN - space::S).clamp(SOURCE_BLOCK_MIN, SOURCE_BLOCK)
        } else {
            0.0
        };
        let card = left - if open { below(source) } else { 0.0 };
        (source, card)
    };
    let (source, card) = split(tools.unwrap_or(0.0));
    if tools.is_some() && card >= CARD_MIN {
        return Rows {
            tools: true,
            card,
            source,
        };
    }
    let (source, card) = split(0.0);
    Rows {
        tools: false,
        card: card.max(CARD_MIN),
        source,
    }
}

/// Typing changes `model.result_text`; the caller compares.
pub fn draw(ui: &mut egui::Ui, model: &mut ResultModel) -> Option<ResultOutcome> {
    let mut clicked = None;
    widgets::transient_window(ui, |ui| {
        let title = if model.original {
            "Original text"
        } else {
            "Review result"
        };
        widgets::header(ui, title, Some(&model.action_label), |_| {});
        let body_size = ui.available_size() - egui::vec2(0.0, widgets::footer_height(ui.ctx()));
        let rows = divide(ui.ctx(), model, body_size.x, body_size.y);
        ui.ctx()
            .data_mut(|d| d.insert_temp(tools_shown_id(), rows.tools));
        let editing = model.tools.as_ref().is_some_and(|t| t.editing.is_some());
        let hints: &[widgets::Hint<'_>] = if editing {
            &[("Cmd+Enter", "copy"), ("Esc", "done")]
        } else if rows.tools {
            &[("Enter", "copy"), ("E", "edit"), ("Esc", "later")]
        } else {
            &[("Enter", "copy"), ("Esc", "later")]
        };
        let mut tool = None;
        widgets::with_footer(
            ui,
            hints,
            |ui| tool = body(ui, model, rows),
            |ui| {
                if widgets::button(ui, Kind::DangerGhost, "Discard", None).clicked() {
                    clicked = Some(ResultOutcome::Discard);
                }
                if widgets::button(ui, Kind::Secondary, "Later", None).clicked() {
                    clicked = Some(ResultOutcome::Later);
                }
                // The body is laid out first: this pass's fit is in place.
                let copy = ui.add_enabled_ui(copy_enabled(ui.ctx()), |ui| {
                    widgets::button(ui, Kind::Primary, "Copy", Some(Icon::Copy))
                });
                if copy.inner.clicked() {
                    clicked = Some(ResultOutcome::Copy);
                }
            },
        );
        clicked = clicked.or(tool);
    });
    clicked
}

/// What a letter typed in this pass does: it presses its button, if that is
/// on screen. Call after [`draw`].
pub fn typed(ctx: &Context, model: &ResultModel) -> Option<ResultOutcome> {
    let shown = ctx.data(|d| d.get_temp::<bool>(tools_shown_id())) == Some(true);
    model.tools.as_ref().filter(|_| shown)?.typed(ctx)
}

/// Lays out the body and records whether all of it fits inside the body
/// rect (above the pinned footer) for [`copy_enabled`].
fn body(ui: &mut egui::Ui, model: &mut ResultModel, rows: Rows) -> Option<ResultOutcome> {
    let p = theme::palette(ui);
    let limit = ui.max_rect();
    let mut clicked = None;
    let frame = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: space::L as i8,
            right: space::L as i8,
            top: space::M as i8,
            bottom: space::S as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            if let Some(banner) = &model.banner {
                widgets::banner(ui, Tone::Bad, banner);
            }
            if let Some(tools) = model.tools.as_ref().filter(|_| rows.tools) {
                clicked = tools.draw(ui);
            }
            card(ui, model, rows.card);
            if model.original {
                return;
            }
            let mut open = source_open(ui.ctx());
            let toggle = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let toggle = widgets::button(
                    ui,
                    Kind::Ghost,
                    "Source",
                    Some(if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    }),
                );
                if toggle.clicked() {
                    open = !open;
                    ui.ctx().data_mut(|d| d.insert_temp(source_open_id(), open));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(
                            text::caption(format!(
                                "{} → {} chars",
                                model.source_char_count,
                                model.result_text.chars().count()
                            ))
                            .color(p.ink_3),
                        )
                        .selectable(false),
                    );
                });
                toggle.id
            });
            let toggle = toggle.inner;
            // Opened just now, it gets its room in the next pass.
            let source = (open && rows.source > 0.0).then(|| {
                egui::ScrollArea::vertical()
                    .id_salt(("clipt9n.review.source", model.item_id))
                    .max_height(rows.source)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(text::body(&model.source_text).color(p.ink_2))
                                .wrap()
                                .selectable(true),
                        )
                        .id
                    })
                    .inner
            });
            // A disclosure: expose its state, and the text it reveals.
            widgets::mark_disclosure(ui.ctx(), toggle, open);
            if let Some(source) = source {
                ui.ctx().accesskit_node_builder(toggle, |node| {
                    node.push_controlled(source.accesskit_id());
                });
            }
        });
    let content = frame.response.rect;
    let fits = content.top() >= limit.top() - 0.5 && content.bottom() <= limit.bottom() + 0.5;
    let fits = fits && content.right() <= limit.right() + 0.5;
    // Everything was deleted: nothing to copy.
    let copy = fits && !model.result_text.trim().is_empty();
    ui.ctx()
        .data_mut(|d| d.insert_temp(copy_enabled_id(), copy));
    clicked
}

/// The result, to read or to edit.
fn card(ui: &mut egui::Ui, model: &mut ResultModel, height: f32) {
    let p = theme::palette(ui);
    let width = ui.available_width();
    let editor = model.tools.as_ref().and_then(|tools| tools.editing);
    let changes = model.tools.as_ref().and_then(Tools::open_changes);
    let place = model.tools.as_ref().map_or(0, |tools| tools.edited_from);
    let shown = egui::Frame::new()
        .fill(if editor.is_some() {
            p.input_fill()
        } else {
            p.surface_2
        })
        .stroke(Stroke::new(
            1.0,
            if editor.is_some() {
                p.control_border
            } else {
                p.border_soft
            },
        ))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(space::M as i8, 10))
        .show(ui, |ui| {
            // Inner size = outer − margins − the 1 px stroke each side.
            ui.set_width(width - 2.0 * space::M - 2.0);
            let height = height - CARD_FRAME;
            egui::ScrollArea::vertical()
                .id_salt((
                    "clipt9n.review.result",
                    model.item_id,
                    place,
                    changes.is_some(),
                ))
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| match (editor, changes) {
                    (Some(id), _) => edit(ui, &mut model.result_text, id, height),
                    (None, Some(changes)) => changes.draw(ui, &model.result_text),
                    (None, None) => {
                        ui.add(
                            egui::Label::new(text::reading(&model.result_text).color(p.ink))
                                .wrap()
                                .selectable(true),
                        );
                    }
                });
        });
    if editor.is_some_and(|id| ui.memory(|m| m.has_focus(id))) {
        ui.painter().rect_stroke(
            shown.response.rect,
            RADIUS_CARD,
            Stroke::new(2.0, p.accent_text),
            egui::StrokeKind::Inside,
        );
    }
}

/// The text field, which gets the focus when it opens.
fn edit(ui: &mut egui::Ui, text: &mut String, id: Id, height: f32) {
    let p = theme::palette(ui);
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
        let mut job = egui::text::LayoutJob::simple(
            text.as_str().to_owned(),
            egui::FontId::proportional(size::READING),
            p.ink,
            width,
        );
        job.keep_trailing_whitespace = true;
        for section in &mut job.sections {
            section.format.line_height = Some(size::READING_LINE);
        }
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let response = ui.add(
        egui::TextEdit::multiline(text)
            .id(id)
            .layouter(&mut layouter)
            .frame(egui::Frame::NONE)
            // The whole card takes a click.
            .min_size(egui::vec2(0.0, height))
            .desired_width(f32::INFINITY)
            .desired_rows(1)
            // From the start: a long text stays where it was.
            .cursor_at_end(false)
            // Esc closes the editor, which is not the field's business.
            .event_filter(egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
                tab: false,
            }),
    );
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_label("Result"));

    let last_id = Id::unique("clipt9n.review.last_editor");
    let pass = ui.ctx().cumulative_pass_nr();
    let last: Option<(Id, u64)> = ui.data(|d| d.get_temp(last_id));
    let was_open = last.is_some_and(|(last, at)| last == id && at + 1 >= pass);
    ui.data_mut(|d| d.insert_temp(last_id, (id, pass)));
    if !was_open {
        widgets::focus_and_reveal(ui, &response);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::{NodeT, Queryable};
    use egui_kittest::Harness;
    use std::sync::{Arc, Mutex};

    fn run(model: ResultModel, button: &str) -> Option<ResultOutcome> {
        let out = Arc::new(Mutex::new(None));
        let out2 = Arc::clone(&out);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                if let Some(o) = draw(ui, &mut model.clone()) {
                    *out2.lock().unwrap() = Some(o);
                }
            });
        harness.run();
        harness.get_by_label(button).click();
        harness.run();
        let o = *out.lock().unwrap();
        o
    }

    /// Round-9 finding: the first Review frame can still have Translating's
    /// 520×176 size, where the clipboard-changed banner pushes the result
    /// into the footer clip. Copy (and Enter→Copy) stay off until the
    /// whole content fits; at the Review size they're on.
    #[test]
    fn copy_waits_until_the_review_content_fits_the_window() {
        let model = ResultModel {
            result_text: "Good morning. Please send me the invoice.".into(),
            action_label: "Translate to English".into(),
            source_char_count: 40,
            source_text: "Guten Morgen.".into(),
            banner: Some(CLIPBOARD_CHANGED.into()),
            item_id: 1,
            original: false,
            tools: None,
        };
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 176.0))
            .build_ui_state(
                |ui, m: &mut ResultModel| {
                    let _ = draw(ui, m);
                },
                model,
            );
        harness.run_steps(1);
        let enabled =
            |h: &Harness<'_, ResultModel>| !h.get_by_label("Copy").accesskit_node().is_disabled();
        assert!(
            !enabled(&harness),
            "Copy is off while the result is clipped"
        );
        assert!(!copy_enabled(&harness.ctx));
        harness.set_size(egui::vec2(520.0, 380.0));
        harness.run_steps(2);
        assert!(enabled(&harness), "Copy is on at the Review size");
        assert!(copy_enabled(&harness.ctx));
        harness.get_by_label("Source").click();
        harness.run_steps(2);
        assert!(enabled(&harness), "an expanded Source still fits");
    }

    /// Round-8 finding: one scroll id served every result, so a new long
    /// result opened deep in the previous one's offset. Keyed by the held
    /// id: a new result starts at the top, the same one keeps its place.
    #[test]
    fn scroll_state_is_per_result() {
        let long = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(120);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui_state(
                |ui, m: &mut ResultModel| {
                    let _ = draw(ui, m);
                },
                ResultModel {
                    result_text: long,
                    action_label: "Translate to English".into(),
                    item_id: 1,
                    ..Default::default()
                },
            );
        harness.run();
        let text = |h: &Harness<'_, ResultModel>| h.get_by_label_contains("Lorem ipsum").rect();
        let top0 = text(&harness);
        harness.hover_at(top0.left_top() + egui::vec2(20.0, 20.0));
        for _ in 0..10 {
            harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -200.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run();
        }
        let scrolled = text(&harness);
        assert!(scrolled.top() < top0.top() - 100.0, "the result scrolled");

        harness.state_mut().item_id = 2;
        harness.run();
        assert_eq!(
            text(&harness).top(),
            top0.top(),
            "a new result opens at the top"
        );

        harness.state_mut().item_id = 1;
        harness.run();
        assert_eq!(
            text(&harness).top(),
            scrolled.top(),
            "reopening keeps its place"
        );
    }

    fn model(banner: Option<&str>) -> ResultModel {
        ResultModel {
            result_text: "Hallo".into(),
            action_label: "Translate to Deutsch".into(),
            source_char_count: 5,
            source_text: "Hello".into(),
            banner: banner.map(String::from),
            item_id: 1,
            original: false,
            tools: None,
        }
    }

    #[test]
    fn review_offers_discard_later_and_copy() {
        assert_eq!(run(model(None), "Copy"), Some(ResultOutcome::Copy));
        assert_eq!(run(model(None), "Later"), Some(ResultOutcome::Later));
        assert_eq!(run(model(None), "Discard"), Some(ResultOutcome::Discard));
    }

    #[test]
    fn copy_failure_banner_keeps_copy_enabled() {
        let out = Arc::new(Mutex::new(None));
        let out2 = Arc::clone(&out);
        let m = model(Some(COPY_FAILED));
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                if let Some(o) = draw(ui, &mut m.clone()) {
                    *out2.lock().unwrap() = Some(o);
                }
            });
        harness.run();
        harness.get_by_label(COPY_FAILED);
        harness.get_by_label("5 → 5 chars");
        harness.get_by_label("Copy").click();
        harness.run();
        assert_eq!(*out.lock().unwrap(), Some(ResultOutcome::Copy));
    }

    #[test]
    fn source_is_collapsed_by_default_and_expands() {
        let m = model(None);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.clone());
            });
        harness.run();
        assert!(harness.query_by_label("Hello").is_none());
        harness.get_by_label("Source").click();
        harness.run();
        harness.get_by_label("Hello");
    }

    /// Round-4 finding: with Discard focused the footer still said
    /// "↵ copy", but Enter discards. The hint follows the focused control.
    #[test]
    fn the_enter_hint_follows_the_focused_button() {
        let m = model(None);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.clone());
            });
        harness.run();
        assert!(harness.query_by_label("copy").is_some(), "default: ↵ copy");
        harness.get_by_label("Discard").focus();
        harness.run();
        harness.run();
        assert!(harness.query_by_label("copy").is_none(), "no longer ↵ copy");
        assert!(harness.query_by_label("discard").is_some(), "↵ discard");
        harness.get_by_label("Later").focus();
        harness.run();
        harness.run();
        assert_eq!(
            harness.query_all_by_label("later").count(),
            2,
            "↵ later next to Esc later"
        );
    }

    /// Review round 6: the Source disclosure changed its chevron but
    /// exposed no expanded/collapsed state to assistive tech.
    #[test]
    fn the_source_disclosure_exposes_its_expanded_state_and_region() {
        use egui_kittest::kittest::NodeT;
        let m = model(None);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.clone());
            });
        harness.run();
        let node = harness.get_by_label("Source");
        assert_eq!(node.accesskit_node().data().is_expanded(), Some(false));
        node.click();
        harness.run();
        let node = harness.get_by_label("Source");
        assert_eq!(node.accesskit_node().data().is_expanded(), Some(true));
        let controlled = node.accesskit_node().data().controls().to_vec();
        let region = harness.get_by_label("Hello");
        assert_eq!(controlled, vec![region.accesskit_node().locate().0]);
    }
}
