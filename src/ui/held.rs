//! Held work: results and failed requests that are waiting for the user.
//!
//! Three small views, all pure (no app state, no side effects — the
//! caller owns every effect, same split as the other windows):
//!
//! - [`draw_list`]: the **Held work** list opened from the picker's
//!   `Held (N)` control.
//! - [`draw_problem`]: the **Problem view** for one failed request — a
//!   plain cause, one primary action, and Later / Discard / Copy original
//!   text.
//! - [`draw_quit`]: the one-time "Quit and discard …?" confirmation.
//!
//! Same visual language as the other transient windows: header, scroll
//! body, footer with Discard (danger ghost) · Later · one Primary.

use crate::ui::theme::{self, space, text, RADIUS_CARD};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// How many held items the list shows before the "+N older" expander.
pub const LIST_VISIBLE: usize = 5;

/// Explanatory line under the list title (spec §5 "Getting back to it").
pub const LIST_EXPLAINER: &str =
    "Results and failed requests wait here until you copy, retry or discard them.";

/// Note on the Problem view: sources are only kept in memory. It matters
/// for the Env-var key path, which needs a relaunch to pick up a new key.
pub const MEMORY_NOTE: &str =
    "The original text is kept in memory only — quitting clipt9n discards it.";

/// One row of the held-work list. Built by the app from a `HeldWork`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldItemView {
    pub id: u64,
    /// "Result ready" / "Key rejected" / "Request failed" …
    pub status: String,
    /// The action that produced it ("Translate to English").
    pub action_label: String,
    /// Short, single-line snippet of the source (or result).
    pub snippet: String,
    pub is_problem: bool,
    /// A result that looks damaged: Review shows what, so that is where it
    /// is copied from.
    pub check: bool,
    /// Cancelled by the user: nothing went wrong.
    pub stopped: bool,
    /// Retry is offered (problems from the picker path, never inline).
    pub can_retry: bool,
    /// Open Settings is offered (key / endpoint problems).
    pub can_open_settings: bool,
    /// "sends to api.openai.com" — Retry always states the destination
    /// first, so the row renders this before the Retry button.
    pub destination: String,
}

#[derive(Debug, Clone, Default)]
pub struct HeldListModel {
    /// Newest first.
    pub items: Vec<HeldItemView>,
    /// "+N older" was expanded.
    pub expanded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldListOutcome {
    Show(u64),
    Copy(u64),
    Retry(u64),
    OpenSettings(u64),
    Discard(u64),
    ShowOlder,
    Back,
}

/// Label of the picker control for `count` held items. One item names
/// itself ("Result ready" / "Key rejected"); more show a count.
pub fn held_button_label(count: usize, single_status: Option<&str>) -> Option<String> {
    match count {
        0 => None,
        1 => Some(single_status.unwrap_or("Held (1)").to_string()),
        n => Some(format!("Held ({n})")),
    }
}

/// Render the held-work list.
pub fn draw_list(ui: &mut egui::Ui, model: &HeldListModel) -> Option<HeldListOutcome> {
    let mut outcome = None;
    widgets::transient_window(ui, |ui| {
        let n = model.items.len();
        let sub = if n == 1 {
            "1 item".to_owned()
        } else {
            format!("{n} items")
        };
        widgets::header(ui, "Held work", Some(&sub), |_| {});
        let mut back = None;
        let body_out = widgets::with_footer(
            ui,
            &[("Esc", "back")],
            |ui| {
                let mut outcome = None;
                let p = theme::palette(ui);
                egui::ScrollArea::vertical()
                    .id_salt("clipt9n.held.list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(space::L as i8, space::M as i8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = space::S;
                                ui.add(
                                    egui::Label::new(text::small(LIST_EXPLAINER).color(p.ink_3))
                                        .wrap()
                                        .selectable(false),
                                );
                                let shown = if model.expanded {
                                    n
                                } else {
                                    n.min(LIST_VISIBLE)
                                };
                                for item in &model.items[..shown] {
                                    // Keyed by the held item, not its
                                    // position: focus on a removed card's
                                    // button can't land on the next card.
                                    ui.push_id(("clipt9n.held.item", item.id), |ui| {
                                        draw_item(ui, item, &mut outcome);
                                    });
                                }
                                let older = n - shown;
                                if older > 0
                                    && widgets::button(
                                        ui,
                                        Kind::Ghost,
                                        &format!("+{older} older"),
                                        Some(Icon::ChevronDown),
                                    )
                                    .clicked()
                                {
                                    outcome = Some(HeldListOutcome::ShowOlder);
                                }
                            });
                        // Tab / Shift+Tab never lands on a card's action
                        // outside the list's clip (it could be Discard).
                        widgets::reveal_keyboard_focus(ui);
                    });
                outcome
            },
            |ui| {
                if widgets::button(ui, Kind::Secondary, "Back", None).clicked() {
                    back = Some(HeldListOutcome::Back);
                }
            },
        );
        outcome = body_out.or(back);
    });
    outcome
}

fn draw_item(ui: &mut egui::Ui, item: &HeldItemView, outcome: &mut Option<HeldListOutcome>) {
    let p = theme::palette(ui);
    egui::Frame::new()
        .fill(p.surface_2)
        .stroke(egui::Stroke::new(1.0_f32, p.border_soft))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(space::M as i8, 10))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                widgets::pill(
                    ui,
                    match (item.is_problem, item.check) {
                        (true, _) if item.stopped => Tone::Neutral,
                        (true, _) => Tone::Bad,
                        (false, true) => Tone::Warn,
                        (false, false) => Tone::Good,
                    },
                    &item.status,
                );
                ui.add(
                    egui::Label::new(text::body_strong(&item.action_label).color(p.ink))
                        .truncate()
                        .selectable(false),
                );
            });
            ui.add(
                egui::Label::new(text::small(&item.snippet).color(p.ink_2))
                    .truncate()
                    .selectable(false),
            );
            if item.can_retry {
                ui.add(
                    egui::Label::new(text::caption(&item.destination).color(p.ink_3))
                        .truncate()
                        .selectable(false),
                );
            }
            let copy_label = if item.is_problem {
                "Copy original text"
            } else {
                "Copy"
            };
            // The card's actions, left to right. After a repair (Open
            // Settings) the preserved request is resent with an explicit
            // Retry; an origin change since the failure is confirmed
            // before anything is sent.
            let mut actions: Vec<(Kind, &str, Option<Icon>, HeldListOutcome)> = vec![(
                Kind::Secondary,
                "Show",
                None,
                HeldListOutcome::Show(item.id),
            )];
            if !item.check {
                actions.push((
                    Kind::Ghost,
                    copy_label,
                    Some(Icon::Copy),
                    HeldListOutcome::Copy(item.id),
                ));
            }
            if item.can_open_settings {
                actions.push((
                    Kind::Ghost,
                    "Open Settings",
                    None,
                    HeldListOutcome::OpenSettings(item.id),
                ));
            }
            if item.can_retry {
                actions.push((Kind::Ghost, "Retry", None, HeldListOutcome::Retry(item.id)));
            }
            // Plan the row before drawing it: Discard sits at the right
            // edge only when everything fits on one line; otherwise it gets
            // its own row (and the others wrap), so no two hit areas ever
            // overlap — a click on Retry must never discard the request.
            const GAP: f32 = 6.0;
            let width: f32 = actions
                .iter()
                .map(|(k, l, i, _)| widgets::button_width(ui, *k, l, *i) + GAP)
                .sum::<f32>()
                + widgets::button_width(ui, Kind::DangerGhost, "Discard", None);
            let one_row = width <= ui.available_width();
            let draw_actions = |ui: &mut egui::Ui, outcome: &mut Option<HeldListOutcome>| {
                ui.spacing_mut().item_spacing.x = GAP;
                for (kind, label, icon, out) in &actions {
                    if widgets::button(ui, *kind, label, *icon).clicked() {
                        *outcome = Some(*out);
                    }
                }
            };
            let discard = |ui: &mut egui::Ui, outcome: &mut Option<HeldListOutcome>| {
                if widgets::button(ui, Kind::DangerGhost, "Discard", None).clicked() {
                    *outcome = Some(HeldListOutcome::Discard(item.id));
                }
            };
            // Every action row has a bounded height (one control): in
            // the list's unbounded scroll content, an unbounded
            // right-to-left row would place Discard by the height of
            // everything below it.
            let row = egui::vec2(ui.available_width(), theme::control_height(ui.ctx()));
            let right = egui::Layout::right_to_left(egui::Align::Center);
            if one_row {
                ui.allocate_ui_with_layout(
                    row,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        draw_actions(ui, outcome);
                        ui.with_layout(right, |ui| discard(ui, outcome));
                    },
                );
            } else {
                ui.horizontal_wrapped(|ui| draw_actions(ui, outcome));
                ui.allocate_ui_with_layout(row, right, |ui| discard(ui, outcome));
            }
        });
}

/// The single primary action of a Problem view (spec §5 "Problem view").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemPrimary {
    OpenSettings,
    Retry,
}

#[derive(Debug, Clone, Default)]
pub struct ProblemModel {
    pub action_label: String,
    pub snippet: String,
    /// Plain cause ("api.anthropic.com rejected the API key").
    pub cause: String,
    pub primary: Option<ProblemPrimary>,
    /// Retry offered at all (inline problems are repair-only).
    pub can_retry: bool,
    /// "Retry Translate to English — sends to api.openai.com".
    pub retry_line: String,
    /// Set when the provider origin changed since the failed attempt:
    /// both origins are stated before the user retries.
    pub origin_change: Option<String>,
    /// "6 of 12 parts are done and kept. …", if some are.
    pub kept_line: Option<String>,
    /// The user cancelled it; nothing failed.
    pub stopped: bool,
    /// Result of the last "Copy original text" (success or failure text).
    pub status: Option<String>,
    /// The held Problem shown: scroll state is keyed by it.
    pub item_id: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemOutcome {
    Retry,
    OpenSettings,
    Later,
    Discard,
    CopyOriginal,
}

/// Render one failed request. Esc (caller-handled) = Later.
///
/// Where a Retry would send the text — the destination line, and any
/// connection change since the failure — sits in a strip pinned right
/// above the footer's Retry, outside the scrolling body: a verbose
/// provider error can never push it out of view. Retry is enabled only
/// while that strip is shown in full.
pub fn draw_problem(ui: &mut egui::Ui, model: &ProblemModel) -> Option<ProblemOutcome> {
    let mut outcome = None;
    widgets::transient_window(ui, |ui| {
        let title = if model.stopped {
            "Stopped"
        } else {
            "Request failed"
        };
        widgets::header(ui, title, Some(&model.action_label), |_| {});
        let mut footer_out = None;
        // The body is drawn before the footer: its answer gates Retry.
        let retry_visible = std::cell::Cell::new(false);
        let body_out = widgets::with_footer(
            ui,
            &[("Esc", "later")],
            |ui| {
                let (out, visible) = problem_body(ui, model);
                retry_visible.set(visible);
                out
            },
            |ui| {
                let outcome = &mut footer_out;
                if widgets::button(ui, Kind::DangerGhost, "Discard", None).clicked() {
                    *outcome = Some(ProblemOutcome::Discard);
                }
                if widgets::button(ui, Kind::Secondary, "Later", None).clicked() {
                    *outcome = Some(ProblemOutcome::Later);
                }
                let retry_enabled = retry_visible.get();
                // Open Settings stays primary for key / endpoint problems;
                // once repaired, the preserved request needs a way back.
                if model.primary == Some(ProblemPrimary::OpenSettings)
                    && model.can_retry
                    && ui
                        .add_enabled_ui(retry_enabled, |ui| {
                            widgets::button(ui, Kind::Secondary, "Retry", None)
                        })
                        .inner
                        .clicked()
                {
                    *outcome = Some(ProblemOutcome::Retry);
                }
                let primary_action = match model.primary {
                    Some(ProblemPrimary::OpenSettings) => {
                        Some(("Open Settings", ProblemOutcome::OpenSettings, true))
                    }
                    Some(ProblemPrimary::Retry) if model.can_retry => {
                        Some(("Retry", ProblemOutcome::Retry, retry_enabled))
                    }
                    _ => None,
                };
                if let Some((label, action, enabled)) = primary_action {
                    if ui
                        .add_enabled_ui(enabled, |ui| {
                            widgets::button(ui, Kind::Primary, label, None)
                        })
                        .inner
                        .clicked()
                    {
                        *outcome = Some(action);
                    }
                }
            },
        );
        outcome = body_out.or(footer_out);
    });
    outcome
}

/// First-frame height of the pinned destination strip (re-measured).
const DESTINATION_STRIP_GUESS: f32 = 64.0;

/// The Problem body: the scrolling cause / original text / copy, and —
/// when Retry is offered — the pinned destination strip below it.
/// Returns the body's outcome and whether the strip is shown in full.
fn problem_body(ui: &mut egui::Ui, model: &ProblemModel) -> (Option<ProblemOutcome>, bool) {
    let p = theme::palette(ui);
    let full = ui.max_rect();
    let strip_id = egui::Id::unique(("clipt9n.problem.destination", model.item_id));
    let strip_h = if model.can_retry {
        ui.ctx()
            .data(|d| d.get_temp::<f32>(strip_id))
            .unwrap_or(DESTINATION_STRIP_GUESS)
            .min(full.height())
    } else {
        0.0
    };
    let split = full.bottom() - strip_h;
    let scroll_rect = egui::Rect::from_min_max(full.min, egui::pos2(full.right(), split));
    let strip_rect = egui::Rect::from_min_max(egui::pos2(full.left(), split), full.max);

    let mut outcome = None;
    let mut sui = ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect));
    sui.shrink_clip_rect(scroll_rect);
    egui::ScrollArea::vertical()
        .id_salt(("clipt9n.problem.body", model.item_id))
        .auto_shrink([false, false])
        .show(&mut sui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(space::L as i8, space::M as i8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::S;
                    let tone = if model.stopped {
                        Tone::Neutral
                    } else {
                        Tone::Bad
                    };
                    widgets::banner(ui, tone, &model.cause);
                    egui::Frame::new()
                        .fill(p.surface_2)
                        .stroke(egui::Stroke::new(1.0_f32, p.border_soft))
                        .corner_radius(RADIUS_CARD)
                        .inner_margin(egui::Margin::symmetric(space::M as i8, 10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.add(
                                egui::Label::new(
                                    text::caption_strong("Original text").color(p.ink_3),
                                )
                                .selectable(false),
                            );
                            ui.add(
                                egui::Label::new(text::body(&model.snippet).color(p.ink_2)).wrap(),
                            );
                        });
                    ui.horizontal(|ui| {
                        if widgets::button(ui, Kind::Ghost, "Copy original text", Some(Icon::Copy))
                            .clicked()
                        {
                            outcome = Some(ProblemOutcome::CopyOriginal);
                        }
                        if let Some(status) = &model.status {
                            ui.add(
                                egui::Label::new(text::small(status).color(p.ink_2))
                                    .selectable(false),
                            );
                        }
                    });
                    ui.add(
                        egui::Label::new(text::caption(MEMORY_NOTE).color(p.ink_3))
                            .wrap()
                            .selectable(false),
                    );
                });
            widgets::reveal_keyboard_focus(ui);
        });

    if !model.can_retry {
        return (outcome, true);
    }
    let mut strip = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(strip_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    strip.shrink_clip_rect(strip_rect);
    strip.painter().hline(
        strip_rect.x_range(),
        strip_rect.top() + 0.5,
        egui::Stroke::new(1.0, p.border_soft),
    );
    let content = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: space::L as i8,
            right: space::L as i8,
            top: space::S as i8,
            bottom: space::S as i8,
        })
        .show(&mut strip, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            if let Some(change) = &model.origin_change {
                widgets::banner(ui, Tone::Warn, change);
            }
            if let Some(kept) = &model.kept_line {
                ui.add(
                    egui::Label::new(text::body(kept).color(p.ink))
                        .wrap()
                        .selectable(false),
                );
            }
            ui.add(
                egui::Label::new(text::body(&model.retry_line).color(p.ink))
                    .wrap()
                    .selectable(false),
            );
        })
        .response
        .rect;
    let needed = content.height().ceil();
    if ui.ctx().data(|d| d.get_temp::<f32>(strip_id)) != Some(needed) {
        ui.ctx().data_mut(|d| d.insert_temp(strip_id, needed));
        // Re-lay out at the measured height.
        ui.ctx().request_repaint();
    }
    let visible = strip_rect.contains_rect(content.shrink(0.5)) && content.top() >= full.top();
    (outcome, visible)
}

#[derive(Debug, Clone, Default)]
pub struct QuitModel {
    /// "2 held results or failed requests will be discarded."
    pub body: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitOutcome {
    Cancel,
    Quit,
}

/// One-time quit confirmation. Esc (caller-handled) = Cancel.
pub fn draw_quit(ui: &mut egui::Ui, model: &QuitModel) -> Option<QuitOutcome> {
    let mut outcome = None;
    widgets::transient_window(ui, |ui| {
        widgets::header(ui, "Quit clipt9n?", None, |_| {});
        widgets::with_footer(
            ui,
            &[("Esc", "cancel")],
            |ui| {
                let p = theme::palette(ui);
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(space::L as i8, space::M as i8))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(text::body(&model.body).color(p.ink))
                                .wrap()
                                .selectable(false),
                        );
                    });
            },
            |ui| {
                if widgets::button(ui, Kind::Secondary, "Cancel", None).clicked() {
                    outcome = Some(QuitOutcome::Cancel);
                }
                if widgets::button(ui, Kind::Danger, "Quit and discard", None).clicked() {
                    outcome = Some(QuitOutcome::Quit);
                }
            },
        );
    });
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_item_names_itself_and_more_show_a_count() {
        assert_eq!(held_button_label(0, None), None);
        assert_eq!(
            held_button_label(1, Some("Key rejected")).as_deref(),
            Some("Key rejected")
        );
        assert_eq!(held_button_label(3, Some("x")).as_deref(), Some("Held (3)"));
    }

    fn click(model: ProblemModel, label: &str) -> Option<ProblemOutcome> {
        use egui_kittest::kittest::Queryable;
        let out = std::sync::Arc::new(std::sync::Mutex::new(None));
        let out2 = std::sync::Arc::clone(&out);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .build_ui(move |ui| {
                if let Some(o) = draw_problem(ui, &model) {
                    *out2.lock().unwrap() = Some(o);
                }
            });
        harness.run();
        harness.get_by_label(label).click();
        harness.run();
        let o = *out.lock().unwrap();
        o
    }

    /// Round-8 audit: the Problem body's scroll state is per held item —
    /// another Problem opens at the top, the same one keeps its place.
    #[test]
    fn problem_scroll_state_is_per_item() {
        use egui_kittest::kittest::Queryable;
        let mut model = problem(ProblemPrimary::Retry, true);
        model.cause = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(30);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 260.0))
            .build_ui_state(
                |ui, m: &mut ProblemModel| {
                    let _ = draw_problem(ui, m);
                },
                model,
            );
        harness.run();
        let cause = |h: &egui_kittest::Harness<'_, ProblemModel>| {
            h.get_by_label_contains("Lorem ipsum").rect()
        };
        let top0 = cause(&harness);
        harness.hover_at(top0.left_top() + egui::vec2(20.0, 10.0));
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
        let scrolled = cause(&harness);
        assert!(scrolled.top() < top0.top() - 50.0, "the body scrolled");
        harness.state_mut().item_id = 2;
        harness.run();
        assert_eq!(cause(&harness).top(), top0.top());
        harness.state_mut().item_id = 1;
        harness.run();
        assert_eq!(cause(&harness).top(), scrolled.top());
    }

    fn problem(primary: ProblemPrimary, can_retry: bool) -> ProblemModel {
        ProblemModel {
            action_label: "Translate to English".into(),
            snippet: "Hallo".into(),
            cause: "api.openai.com rejected the API key".into(),
            primary: Some(primary),
            can_retry,
            retry_line: "Retry Translate to English — sends to api.openai.com".into(),
            origin_change: None,
            kept_line: None,
            stopped: false,
            status: None,
            item_id: 1,
        }
    }

    #[test]
    fn problem_view_offers_one_primary_plus_later_discard_and_copy() {
        let key = problem(ProblemPrimary::OpenSettings, true);
        assert_eq!(
            click(key.clone(), "Open Settings"),
            Some(ProblemOutcome::OpenSettings)
        );
        assert_eq!(click(key.clone(), "Later"), Some(ProblemOutcome::Later));
        assert_eq!(click(key.clone(), "Discard"), Some(ProblemOutcome::Discard));
        assert_eq!(
            click(key, "Copy original text"),
            Some(ProblemOutcome::CopyOriginal)
        );
        let net = problem(ProblemPrimary::Retry, true);
        assert_eq!(click(net, "Retry"), Some(ProblemOutcome::Retry));
    }

    #[test]
    fn a_settings_problem_also_offers_an_explicit_retry() {
        let key = problem(ProblemPrimary::OpenSettings, true);
        assert_eq!(click(key, "Retry"), Some(ProblemOutcome::Retry));
    }

    #[test]
    fn a_held_settings_problem_card_offers_retry_next_to_open_settings() {
        use egui_kittest::kittest::Queryable;
        let model = HeldListModel {
            items: vec![HeldItemView {
                id: 3,
                status: "Key rejected".into(),
                action_label: "Translate to English".into(),
                snippet: "Hallo".into(),
                is_problem: true,
                check: false,
                stopped: false,
                can_retry: true,
                can_open_settings: true,
                destination: "sends to https://api.openai.com".into(),
            }],
            expanded: false,
        };
        let out = std::sync::Arc::new(std::sync::Mutex::new(None));
        let out2 = std::sync::Arc::clone(&out);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 420.0))
            .build_ui(move |ui| {
                if let Some(o) = draw_list(ui, &model) {
                    *out2.lock().unwrap() = Some(o);
                }
            });
        harness.run();
        assert!(harness.query_by_label("Open Settings").is_some());
        harness.get_by_label("Retry").click();
        harness.run();
        assert_eq!(*out.lock().unwrap(), Some(HeldListOutcome::Retry(3)));
    }

    /// Round-10 finding: at 520×380 a verbose HTTP 400 error pushed the
    /// destination line below the body while Retry (which sends at once)
    /// stayed enabled. The destination is pinned above Retry now; Retry
    /// is enabled only while it is shown in full.
    #[test]
    fn retry_destination_stays_in_view_above_a_verbose_error() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let run = |size: egui::Vec2, origin_change: Option<String>| {
            let mut model = problem(ProblemPrimary::Retry, true);
            model.cause = format!(
                "The request failed: provider rejected the request (400): {}",
                "{\"error\":{\"message\":\"Invalid value for 'messages[0]': lorem ipsum dolor \
                 sit amet\",\"type\":\"invalid_request_error\"}} "
                    .repeat(6)
            );
            model.origin_change = origin_change;
            let out = std::sync::Arc::new(std::sync::Mutex::new(None));
            let sink = std::sync::Arc::clone(&out);
            let mut harness = egui_kittest::Harness::builder()
                .with_context_setup(crate::ui::theme::install)
                .with_size(size)
                .build_ui(move |ui| {
                    if let Some(o) = draw_problem(ui, &model) {
                        *sink.lock().unwrap() = Some(o);
                    }
                });
            harness.run();
            let footer_top = size.y - widgets::footer_height(&harness.ctx);
            let line = harness.get_by_label_contains("— sends to").rect();
            let in_view = line.top() >= widgets::HEADER_HEIGHT && line.bottom() <= footer_top;
            let enabled = !harness.get_by_label("Retry").accesskit_node().is_disabled();
            harness.get_by_label("Retry").click();
            harness.run();
            let clicked = *out.lock().unwrap() == Some(ProblemOutcome::Retry);
            (in_view, enabled, clicked)
        };
        let (in_view, enabled, clicked) = run(egui::vec2(520.0, 380.0), None);
        assert!(in_view, "the destination is in view");
        assert!(enabled && clicked, "and Retry works");

        // Too short for even the pinned strip (a long connection change
        // in a tiny window): Retry waits.
        let change = format!(
            "This request originally went to https://{}.example.com; a retry sends it to \
             https://{}.example.com.",
            "a".repeat(120),
            "b".repeat(120)
        );
        let (_, enabled, clicked) = run(egui::vec2(520.0, 170.0), Some(change));
        assert!(
            !enabled && !clicked,
            "no Retry while the destination is cut off"
        );
    }

    /// Round-10 finding: at the shipped 520×460 size, Tab reached the next
    /// card's actions below the list's clip — a keyboard user could
    /// activate Discard without seeing it. Keyboard focus is now always
    /// scrolled into the list's viewport.
    #[test]
    fn tab_never_focuses_a_held_action_outside_the_list() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let items = (1..=5)
            .map(|id| HeldItemView {
                id,
                status: "Request failed".into(),
                action_label: format!("Translate to English #{id}"),
                snippet: "Lorem ipsum dolor sit amet, consectetur adipiscing elit".into(),
                is_problem: true,
                check: false,
                stopped: false,
                can_retry: true,
                can_open_settings: true,
                destination: "sends to https://api.openai.com".into(),
            })
            .collect();
        let model = HeldListModel {
            items,
            expanded: false,
        };
        let size = egui::vec2(520.0, 460.0);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(size)
            .build_ui(move |ui| {
                let _ = draw_list(ui, &model);
            });
        harness.run();
        let footer_top = size.y - widgets::footer_height(&harness.ctx);
        let mut checked = 0;
        for _ in 0..40 {
            harness.key_press(egui::Key::Tab);
            harness.run();
            let Some(node) = harness.query_all_by(|n| n.is_focused()).next() else {
                continue;
            };
            let r = node.rect();
            if r.top() >= footer_top - 1.0 {
                continue; // the footer's Back
            }
            checked += 1;
            assert!(
                r.top() >= widgets::HEADER_HEIGHT - 1.0 && r.bottom() <= footer_top + 1.0,
                "focused {:?} at {r:?} is outside the list (header {} … footer {footer_top})",
                node.accesskit_node().label(),
                widgets::HEADER_HEIGHT
            );
        }
        assert!(checked > 10, "Tab walked the cards ({checked})");
    }

    #[test]
    fn repair_only_problems_never_render_retry() {
        use egui_kittest::kittest::Queryable;
        let model = problem(ProblemPrimary::Retry, false);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .build_ui(move |ui| {
                let _ = draw_problem(ui, &model);
            });
        harness.run();
        assert!(harness.query_by_label("Retry").is_none());
    }
}
