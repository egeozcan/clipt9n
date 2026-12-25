//! Size confirmation before sending a large source (design plan §4.5).
//! Pure render layer; Enter / Esc are handled by the app.
//!
//! Warning banner with the size, one sentence naming the action and the
//! destination, a 3-line preview, and what happens to the result (copied
//! vs. reviewed — fixed at this point, not editable here).

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{pos2, vec2, Align, FontId, Layout, Rect, Sense, Stroke, StrokeKind, UiBuilder};

use crate::ui::memory::earlier_corrections;
use crate::ui::prompt::SourceKind;
use crate::ui::theme::{self, size, space, text, RADIUS_CARD};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// Maximum source-text length passed as the preview.
const PREVIEW_MAX_CHARS: usize = 300;

/// What the window shows.
#[derive(Debug, Clone, Default)]
pub struct SizeConfirmModel {
    /// Character count of the pending source.
    pub char_count: usize,
    /// Truncated preview (`format_preview`), not the raw source.
    pub preview: String,
    /// The action that runs on Send ("Translate to Deutsch").
    pub action_label: String,
    /// Provider origin the text goes to ("api.anthropic.com").
    pub destination: String,
    /// The result will be reviewed before it's copied.
    pub review: bool,
    /// Where the text comes from.
    pub source: SourceKind,
    /// It was to replace the selection, but this window took the focus from
    /// there, so nothing is replaced.
    pub replaces: bool,
    /// It is a result that the action changes, from wherever its source came.
    pub refines: bool,
    /// Over the size threshold (the "Large …" banner). A retry whose
    /// origin changed asks even when it isn't.
    pub large: bool,
    /// How many parts are sent, and how many the text has, if it is cut
    /// into several. One that is finished already isn't sent again.
    pub parts: Option<(usize, usize)>,
    /// A retry whose connection (provider, base URL or key) differs from
    /// the failed request's: `(previous, now)`, stated before Send.
    pub origin_change: Option<(String, String)>,
    /// How many earlier corrections go along as examples.
    pub examples: usize,
    /// Identity of this confirmation: salts the preview's scroll state,
    /// so a new confirmation never inherits an earlier one's offset.
    pub confirm_id: u64,
}

/// Warning for a retry whose connection changed since it failed.
pub fn origin_change_text(previous: &str, now: &str) -> String {
    format!(
        "The provider connection changed. This request went to {previous}; Send retries it at \
         {now} (your text and API key go there)."
    )
}

/// The same for a result that is to be changed.
pub fn refine_origin_change_text(previous: &str, now: &str) -> String {
    format!(
        "The provider connection changed. This result came from {previous}; Send sends it to {now} \
         (your text and API key go there)."
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeConfirmOutcome {
    Confirm,
    Cancel,
}

/// Truncate the preview to ≤`PREVIEW_MAX_CHARS` chars with an ellipsis.
pub fn format_preview(text: &str) -> String {
    if text.chars().count() <= PREVIEW_MAX_CHARS {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(PREVIEW_MAX_CHARS).collect();
        out.push('…');
        out
    }
}

/// `4560` → `"4,560"`.
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Banner text ("Large clipboard — 40,000 characters in 12 parts").
pub fn banner_text(model: &SizeConfirmModel) -> String {
    let parts = match model.parts {
        Some((missing, parts)) if missing == parts => format!(" in {parts} parts"),
        Some((missing, parts)) => format!(", {missing} of {parts} parts left"),
        None => String::new(),
    };
    format!(
        "Large {} — {} characters{parts}",
        match model.source {
            _ if model.refines => "text",
            SourceKind::Selection | SourceKind::LastHighlighted | SourceKind::MaybeUnselected => {
                "selection"
            }
            SourceKind::Clipboard => "clipboard",
            SourceKind::Screen => "screen text",
        },
        thousands(model.char_count)
    )
}

/// The words around the destination: what is sent there, and in how many
/// requests. There can be more of them, since a part is asked for again if
/// its result looks damaged.
fn sends(parts: Option<(usize, usize)>) -> (&'static str, String) {
    match parts {
        Some((missing, parts)) => {
            let what = if missing == parts {
                " sends this text to "
            } else {
                " sends the rest of this text to "
            };
            let s = if missing == 1 { "" } else { "s" };
            (what, format!(" in at least {missing} request{s}."))
        }
        None => (" sends this text to ", ".".into()),
    }
}

/// Result line under the actions.
pub fn result_line(review: bool) -> &'static str {
    if review {
        "You'll review the result before it's copied"
    } else {
        "Result is copied to your clipboard"
    }
}

/// Also says what becomes of a selection that was to be replaced: with this
/// window open, the focus isn't there any more.
fn result_text(model: &SizeConfirmModel) -> String {
    let line = match (model.replaces, model.review) {
        (true, false) => "The result is copied to your clipboard",
        (_, review) => result_line(review),
    };
    if model.replaces {
        format!("The selection stays as it is. {line}")
    } else {
        line.to_string()
    }
}

/// What the last frame of confirmation `confirm_id` measured.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Measured {
    /// The destination sentence was entirely inside the visible body.
    destination_visible: bool,
    /// Inner window height that shows every part without scrolling.
    needed_height: f32,
}

fn measured_id(confirm_id: u64) -> egui::Id {
    egui::Id::unique(("clipt9n.size_confirm.measured", confirm_id))
}

fn measured(ctx: &egui::Context, confirm_id: u64) -> Measured {
    ctx.data(|d| d.get_temp::<Measured>(measured_id(confirm_id)))
        .unwrap_or_default()
}

/// Whether confirmation `confirm_id`'s destination sentence was fully in
/// view when last drawn. Send — by click *or* Enter — needs it: the user
/// must be able to read where the text and key go.
pub fn destination_visible(ctx: &egui::Context, confirm_id: u64) -> bool {
    measured(ctx, confirm_id).destination_visible
}

/// Inner height confirmation `confirm_id` needs to show its warnings,
/// destination and preview without scrolling (0 before its first frame).
/// The window grows to it, within the work area.
pub fn needed_height(ctx: &egui::Context, confirm_id: u64) -> f32 {
    measured(ctx, confirm_id).needed_height
}

pub fn draw(ui: &mut egui::Ui, model: &SizeConfirmModel) -> Option<SizeConfirmOutcome> {
    let mut clicked = None;
    widgets::transient_window(ui, |ui| {
        widgets::header(ui, "Confirm send", None, |_| {});
        // The body is drawn before the footer: its answer gates Send.
        let dest_visible = std::cell::Cell::new(false);
        widgets::with_footer(
            ui,
            &[("Enter", "send"), ("Esc", "cancel")],
            |ui| dest_visible.set(body(ui, model)),
            |ui| {
                if widgets::button(ui, Kind::Secondary, "Cancel", None).clicked() {
                    clicked = Some(SizeConfirmOutcome::Cancel);
                }
                let send = ui
                    .add_enabled_ui(dest_visible.get(), |ui| {
                        widgets::button(ui, Kind::Primary, "Send", None)
                    })
                    .inner;
                if send.clicked() {
                    clicked = Some(SizeConfirmOutcome::Confirm);
                }
            },
        );
    });
    clicked
}

/// Returns whether the destination sentence is fully visible.
fn body(ui: &mut egui::Ui, model: &SizeConfirmModel) -> bool {
    let p = theme::palette(ui);
    let full = ui.max_rect();
    // The result line is pinned to the bottom of the body, right-aligned
    // under the Send button. The warnings and the destination sentence
    // are pinned to the top — never scrolled out of view while Send is
    // clickable; only the preview below them scrolls if space is short.
    let line_h = 24.0;
    let line = Rect::from_min_max(pos2(full.left(), full.bottom() - line_h), full.max);
    let rest = Rect::from_min_max(full.min, pos2(full.right(), line.top()));
    let mut top = ui.new_child(
        UiBuilder::new()
            .max_rect(rest)
            .layout(Layout::top_down(Align::Min)),
    );
    top.shrink_clip_rect(rest);
    // The pinned part scrolls on its own when it can't fit (long tenant
    // URLs in a short window): the preview's scroll can never reveal it.
    let mut dest_rect = Rect::NOTHING;
    let pinned_out = egui::ScrollArea::vertical()
        .id_salt(("clipt9n.size_confirm.pinned", model.confirm_id))
        .max_height(rest.height())
        .auto_shrink([false, true])
        .show(&mut top, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: space::L as i8,
                    right: space::L as i8,
                    top: space::M as i8,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::S + 2.0;
                    if let Some((previous, now)) = &model.origin_change {
                        let text = if model.refines {
                            refine_origin_change_text(previous, now)
                        } else {
                            origin_change_text(previous, now)
                        };
                        widgets::banner(ui, Tone::Warn, &text);
                    }
                    if model.large {
                        widgets::banner(ui, Tone::Warn, &banner_text(model));
                    }
                    // "**Translate to English** sends this text to **origin**."
                    let strong = theme::strong_font(ui.ctx(), size::BODY);
                    let plain = FontId::proportional(size::BODY);
                    let (what, requests) = sends(model.parts);
                    let mut job = LayoutJob::default();
                    job.append(
                        &model.action_label,
                        0.0,
                        TextFormat::simple(strong.clone(), p.ink),
                    );
                    job.append(what, 0.0, TextFormat::simple(plain.clone(), p.ink_2));
                    job.append(&model.destination, 0.0, TextFormat::simple(strong, p.ink));
                    let mut rest = requests;
                    if model.examples > 0 {
                        let along = earlier_corrections(model.examples);
                        rest.push_str(&format!(" Also sends {along}."));
                    }
                    job.append(&rest, 0.0, TextFormat::simple(plain, p.ink_2));
                    job.wrap.max_width = ui.available_width();
                    dest_rect = ui.add(egui::Label::new(job).selectable(false)).rect;
                });
        });
    // `inner_rect` is the space offered; the area shrinks to its content.
    let pinned = Rect::from_min_size(
        pinned_out.inner_rect.min,
        vec2(
            pinned_out.inner_rect.width(),
            pinned_out
                .inner_rect
                .height()
                .min(pinned_out.content_size.y),
        ),
    );
    let dest_visible = dest_rect.is_positive() && pinned.contains_rect(dest_rect);
    let preview_rect = Rect::from_min_max(
        pos2(rest.left(), pinned.bottom().min(rest.bottom())),
        rest.max,
    );
    let mut sui = ui.new_child(UiBuilder::new().max_rect(preview_rect));
    sui.shrink_clip_rect(preview_rect);
    let preview_out = egui::ScrollArea::vertical()
        .id_salt(("clipt9n.size_confirm.preview", model.confirm_id))
        .auto_shrink([false, false])
        .show(&mut sui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: space::L as i8,
                    right: space::L as i8,
                    top: (space::S + 2.0) as i8,
                    bottom: space::XS as i8,
                })
                .show(ui, |ui| preview_card(ui, &model.preview));
        });
    // Everything outside this body (header, footer) plus what the body
    // needs to show pinned part, preview and result line unscrolled.
    let content = ui.ctx().content_rect();
    let chrome =
        (full.top() - content.top()).max(0.0) + (content.bottom() - full.bottom()).max(0.0);
    let needed = chrome + pinned_out.content_size.y + preview_out.content_size.y + line_h;
    let now = Measured {
        destination_visible: dest_visible,
        needed_height: needed.ceil(),
    };
    let id = measured_id(model.confirm_id);
    let before = ui.ctx().data(|d| d.get_temp::<Measured>(id));
    if before != Some(now) {
        ui.ctx().data_mut(|d| d.insert_temp(id, now));
        // The window size and Send both follow this; settle next frame.
        ui.ctx().request_repaint();
    }
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(line.shrink2(vec2(space::L, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(
                egui::Label::new(text::small(result_text(model)).color(p.ink_3)).selectable(false),
            );
            widgets::icon(
                ui,
                if model.review { Icon::Eye } else { Icon::Copy },
                14.0,
                p.ink_3,
            );
        },
    );
    dest_visible
}

fn preview_card(ui: &mut egui::Ui, preview: &str) {
    let p = theme::palette(ui);
    let w = ui.available_width();
    let flat = preview.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut job = LayoutJob::single_section(
        flat.clone(),
        TextFormat::simple(FontId::proportional(size::BODY), p.ink_2),
    );
    job.wrap = TextWrapping {
        max_width: w - 2.0 * space::M,
        max_rows: 3,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let h = galley.size().y.max(18.0) + 20.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    ui.painter().rect(
        rect,
        RADIUS_CARD,
        p.surface_2,
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.min + vec2(space::M, 10.0), galley, p.ink_2);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &flat));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_under_limit_returns_unchanged() {
        let s = "short input";
        assert_eq!(format_preview(s), s);
    }

    #[test]
    fn preview_over_limit_truncates_with_ellipsis() {
        let s = "x".repeat(PREVIEW_MAX_CHARS + 100);
        let p = format_preview(&s);
        assert_eq!(p.chars().count(), PREVIEW_MAX_CHARS + 1);
        assert!(p.ends_with('…'));
    }

    #[test]
    fn thousands_separators() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(4560), "4,560");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn banner_and_result_lines() {
        let mut m = SizeConfirmModel {
            char_count: 4560,
            ..Default::default()
        };
        assert_eq!(banner_text(&m), "Large clipboard — 4,560 characters");
        m.source = SourceKind::Selection;
        assert_eq!(banner_text(&m), "Large selection — 4,560 characters");
        m.parts = Some((12, 12));
        assert_eq!(
            banner_text(&m),
            "Large selection — 4,560 characters in 12 parts"
        );
        m.parts = Some((6, 12));
        assert_eq!(
            banner_text(&m),
            "Large selection — 4,560 characters, 6 of 12 parts left"
        );
        m.source = SourceKind::Screen;
        m.parts = None;
        assert_eq!(banner_text(&m), "Large screen text — 4,560 characters");
        assert_eq!(result_line(false), "Result is copied to your clipboard");
        assert_eq!(
            result_line(true),
            "You'll review the result before it's copied"
        );
        assert_eq!(result_text(&m), result_line(false));
        m.replaces = true;
        assert_eq!(
            result_text(&m),
            "The selection stays as it is. The result is copied to your clipboard"
        );
        m.review = true;
        assert_eq!(
            result_text(&m),
            "The selection stays as it is. You'll review the result before it's copied"
        );
    }

    #[test]
    fn the_enter_hint_follows_the_focused_button() {
        use egui_kittest::kittest::Queryable;
        let m = SizeConfirmModel {
            char_count: 10,
            preview: "hello".into(),
            action_label: "Translate to English".into(),
            destination: "api.anthropic.com".into(),
            review: false,
            source: SourceKind::Clipboard,
            replaces: false,
            refines: false,
            large: true,
            parts: None,
            origin_change: None,
            examples: 0,
            confirm_id: 0,
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 340.0))
            .build_ui(move |ui| {
                let _ = draw(ui, &m);
            });
        harness.run();
        assert!(harness.query_by_label("send").is_some());
        harness.get_by_label("Cancel").focus();
        harness.run();
        harness.run();
        assert!(harness.query_by_label("send").is_none());
        assert_eq!(
            harness.query_all_by_label("cancel").count(),
            2,
            "↵ cancel next to Esc cancel"
        );
    }

    /// Review round 6: a retry confirmation reopened with the previous
    /// one's scroll offset, the connection warning above the clip while
    /// Send stayed clickable. The warnings and destination are pinned
    /// outside the scrolling preview, whose scroll state is per
    /// confirmation.
    #[test]
    fn warnings_stay_pinned_and_each_confirmation_starts_unscrolled() {
        use egui_kittest::kittest::Queryable;
        let long = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(20);
        let model = SizeConfirmModel {
            char_count: long.len(),
            preview: format_preview(&long),
            action_label: "Translate to English".into(),
            destination: "gateway.example.com/tenant-b".into(),
            large: true,
            origin_change: Some((
                "gateway.example.com/tenant-a".into(),
                "gateway.example.com/tenant-b".into(),
            )),
            confirm_id: 1,
            ..Default::default()
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, HEIGHT))
            .build_ui_state(
                |ui, m: &mut SizeConfirmModel| {
                    let _ = draw(ui, m);
                },
                model,
            );
        harness.run();
        let warning = |h: &egui_kittest::Harness<'_, SizeConfirmModel>| {
            h.get_by_label_contains("The provider connection changed")
                .rect()
        };
        let preview = |h: &egui_kittest::Harness<'_, SizeConfirmModel>| {
            h.get_by_label_contains("Lorem ipsum").rect()
        };
        let warning0 = warning(&harness);
        let preview0 = preview(&harness);
        harness.hover_at(preview0.left_top() + egui::vec2(20.0, -4.0));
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
        let scrolled = preview(&harness);
        assert!(
            scrolled.top() < preview0.top() - 1.0,
            "the preview scrolled"
        );
        assert_eq!(warning(&harness), warning0, "the warning is pinned");
        assert!(warning0.top() >= 0.0);

        // Cancel, then another confirmation: no inherited offset.
        harness.state_mut().confirm_id = 2;
        harness.run();
        assert_eq!(preview(&harness).top(), preview0.top());
    }

    const HEIGHT: f32 = 300.0;

    /// Review round 7: at the standard 520×400 retry size, two long tenant
    /// URLs pushed the destination sentence below the pinned region's clip
    /// — unreachable by scrolling the preview — while Send stayed
    /// clickable. Send is now enabled only while the destination sentence
    /// is fully in view, and the pinned region scrolls to reveal it.
    #[test]
    fn send_needs_the_destination_in_view_with_long_tenant_urls() {
        use egui_kittest::kittest::{NodeT, Queryable};
        let a = format!(
            "https://gateway.example-enterprise.com/v1/tenants/{}-a",
            "x".repeat(140)
        );
        let b = format!(
            "https://gateway.example-enterprise.com/v1/tenants/{}-b",
            "y".repeat(140)
        );
        let long = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(20);
        let model = SizeConfirmModel {
            char_count: long.len(),
            preview: format_preview(&long),
            action_label: "Translate to English".into(),
            destination: b.clone(),
            large: true,
            origin_change: Some((a, b)),
            confirm_id: 7,
            ..Default::default()
        };
        let clicked = std::sync::Arc::new(std::sync::Mutex::new(None));
        let sink = std::sync::Arc::clone(&clicked);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 400.0))
            .build_ui(move |ui| {
                if let Some(o) = draw(ui, &model) {
                    *sink.lock().unwrap() = Some(o);
                }
            });
        harness.run_steps(4);
        let visible_bottom = |h: &egui_kittest::Harness<'_>| {
            h.get_by_label("Result is copied to your clipboard")
                .rect()
                .top()
        };
        let dest =
            |h: &egui_kittest::Harness<'_>| h.get_by_label_contains("sends this text to").rect();
        let send_enabled =
            |h: &egui_kittest::Harness<'_>| !h.get_by_label("Send").accesskit_node().is_disabled();
        let in_view = |h: &egui_kittest::Harness<'_>| {
            let r = dest(h);
            r.top() >= 0.0 && r.bottom() <= visible_bottom(h)
        };
        assert!(
            !in_view(&harness),
            "fixture: the destination starts out of view at 520×400"
        );
        assert!(
            !send_enabled(&harness),
            "Send while the destination is hidden"
        );
        harness.get_by_label("Send").click();
        harness.run();
        assert_eq!(
            *clicked.lock().unwrap(),
            None,
            "a disabled Send does nothing"
        );

        // The pinned region scrolls on its own to reveal the destination.
        harness.hover_at(egui::pos2(260.0, 120.0));
        for _ in 0..20 {
            harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -200.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run();
        }
        assert!(in_view(&harness), "scrolling reveals the destination");
        assert!(send_enabled(&harness));
        assert!(destination_visible(&harness.ctx, 7));
    }
}
