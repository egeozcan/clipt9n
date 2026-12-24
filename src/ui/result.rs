//! Review result window (design plan §4.4). Shown when review was on
//! (checkbox or Shift), and wherever a clipboard write failed.
//!
//! Header "Review result · <action>", a warning if the result looks
//! damaged ([`check`]), an optional banner (copy failure,
//! "you copied something else meanwhile"), a scrollable result card in a
//! reading style, a collapsible **Source** (collapsed by default,
//! remembered for the session), and a footer with **Discard** (danger
//! ghost), **Later** (secondary) and **Copy** (primary). Enter = Copy,
//! Esc = Later — Esc is never destructive; only Discard drops a result.

use egui::{Id, Stroke};

use crate::ui::check::{self, CheckView};
use crate::ui::theme::{self, space, text, RADIUS_CARD};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// View model for the Review result window.
#[derive(Debug, Clone, Default)]
pub struct ResultModel {
    /// `result_text` is the text from before a replacement, not a result:
    /// it has no source of its own to show.
    pub original: bool,
    /// The result text.
    pub result_text: String,
    /// The action that produced it ("Translate to Deutsch").
    pub action_label: String,
    /// Character count of the source text.
    pub source_char_count: usize,
    /// The source text (shown under the collapsible Source).
    pub source_text: String,
    /// Error / notice above the result. `None` → no banner.
    pub banner: Option<String>,
    /// What looks damaged in the result. `None` → nothing is said.
    pub check: Option<CheckView>,
    /// The held result shown: scroll state is keyed by it, so a new
    /// result opens at the top and reopening this one keeps its place.
    pub item_id: u64,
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

/// Height of the expanded Source block, if there is room for it, and what
/// it keeps as long as the result card can be shorter. The least is one row.
const SOURCE_BLOCK: f32 = 84.0;
const SOURCE_BLOCK_WANTED: f32 = 40.0;
const SOURCE_BLOCK_MIN: f32 = 20.0;
/// Smallest height of the result card, and what it keeps as long as the
/// warning and Source can be shorter.
const CARD_MIN: f32 = 48.0;
const CARD_WANTED: f32 = 72.0;

pub fn draw(ui: &mut egui::Ui, model: &ResultModel) -> Option<ResultOutcome> {
    let mut clicked = None;
    widgets::transient_window(ui, |ui| {
        let title = if model.original {
            "Original text"
        } else {
            "Review result"
        };
        widgets::header(ui, title, Some(&model.action_label), |_| {});
        widgets::with_footer(
            ui,
            &[("Enter", "copy"), ("Esc", "later")],
            |ui| body(ui, model),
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
    });
    clicked
}

/// Lays out the body and records whether all of it fits inside the body
/// rect (above the pinned footer) for [`copy_enabled`].
fn body(ui: &mut egui::Ui, model: &ResultModel) {
    let p = theme::palette(ui);
    let limit = ui.max_rect();
    let frame = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: space::L as i8,
            right: space::L as i8,
            top: space::M as i8,
            bottom: space::S as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            let mut open = ui
                .ctx()
                .data(|d| d.get_temp::<bool>(source_open_id()).unwrap_or(false));
            let width = ui.available_width();
            let banner_h = model.banner.as_ref().map_or(0.0, |banner| {
                widgets::banner_height(ui.ctx(), width, banner) + space::S
            });
            let check_h = model.check.as_ref().map_or(0.0, |_| {
                check::wanted_height(ui.ctx(), model.item_id) + space::S
            });
            // The rows below the result card, without the text of Source.
            let source_row = theme::control_height(ui.ctx()) + space::S;
            // In a very low window both banners take its place: without the
            // room for them and the result, Copy would be off.
            let least = check_h + banner_h + CARD_MIN + source_row + space::S;
            let has_source = !model.original && ui.available_height() >= least + SOURCE_BLOCK_MIN;
            open &= has_source;
            let mut below = if has_source { source_row } else { 0.0 };
            below += if open { space::S } else { 0.0 };
            if let Some(view) = &model.check {
                // Who opens the list wants to read it.
                let wanted = if check::is_open(ui.ctx(), model.item_id) {
                    CARD_MIN
                } else {
                    CARD_WANTED
                };
                let source = if open { SOURCE_BLOCK_WANTED } else { 0.0 };
                let others = banner_h + wanted + below + source + space::S;
                let height = ui.available_height() - others;
                check::banner(ui, view, model.item_id, height);
            }
            if let Some(banner) = &model.banner {
                widgets::banner(ui, Tone::Bad, banner);
            }
            let mut source_h = 0.0;
            if open {
                let left = ui.available_height() - below;
                source_h = (left - CARD_WANTED).clamp(SOURCE_BLOCK_WANTED, SOURCE_BLOCK);
                source_h = source_h.min(left - CARD_MIN).max(SOURCE_BLOCK_MIN);
            }
            let card_h = (ui.available_height() - below - source_h).max(CARD_MIN);
            let w = ui.available_width();
            egui::Frame::new()
                .fill(p.surface_2)
                .stroke(Stroke::new(1.0, p.border_soft))
                .corner_radius(RADIUS_CARD)
                .inner_margin(egui::Margin::symmetric(space::M as i8, 10))
                .show(ui, |ui| {
                    // Inner size = outer − margins − the 1 px stroke each side.
                    ui.set_width(w - 2.0 * space::M - 2.0);
                    egui::ScrollArea::vertical()
                        .id_salt(("clipt9n.review.result", model.item_id))
                        .max_height(card_h - 22.0)
                        .min_scrolled_height(card_h - 22.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(text::reading(&model.result_text).color(p.ink))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                });
            if !has_source {
                return;
            }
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
            let source = open.then(|| {
                egui::ScrollArea::vertical()
                    .id_salt(("clipt9n.review.source", model.item_id))
                    .max_height(source_h)
                    .min_scrolled_height(source_h)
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
    ui.ctx()
        .data_mut(|d| d.insert_temp(copy_enabled_id(), fits));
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
                if let Some(o) = draw(ui, &model) {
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
            check: None,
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
            check: None,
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
                if let Some(o) = draw(ui, &m) {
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
                let _ = draw(ui, &m);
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
                let _ = draw(ui, &m);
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
                let _ = draw(ui, &m);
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
