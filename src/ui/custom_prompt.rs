//! Slot-8 Custom instruction editor (design plan §4.2). Pure render
//! layer: Cmd/Ctrl+Enter and Esc are handled by the app; the view mutates
//! the draft (`instruction`, `review`) and returns clicks.
//!
//! Layout: header · instruction field · preset pills · "Applies to"
//! preview (a scroll body) · a pinned `Sends to …` / review checkbox row
//! · footer with Close / Send.

use egui::{pos2, vec2, Align, Layout, Rect, Sense, Stroke, StrokeKind, UiBuilder};

use crate::ui::theme::{self, size, space, text, RADIUS_CARD};
use crate::ui::widgets::{self, Kind, Tone};

/// Maximum source-text length rendered in the preview before truncation.
const PREVIEW_MAX_CHARS: usize = 200;

/// Preset instructions, rendered as pills. Order is meaningful.
pub const PRESETS: &[&str] = &[
    "translate to formal Spanish",
    "make this sound more diplomatic",
    "explain like I'm five",
    "summarize in one sentence",
    "convert to bullet points",
];

/// Draft state of the Custom instruction editor. Owned by the app; a new
/// one is built on every entry so a previous instruction is never
/// recalled (privacy rule).
#[derive(Debug, Clone, Default)]
pub struct CustomPromptModel {
    /// This entry into Custom: the instruction field's id is keyed by it,
    /// so its undo history can't recall an earlier entry's instruction.
    pub session: crate::ui::widgets::EditorSession,
    /// Source text (read-only; shown in "Applies to").
    pub clipboard_text: String,
    /// Live editor contents.
    pub instruction: String,
    /// Set on entry; the view focuses the field once and clears it.
    pub focus_textarea_next_frame: bool,
    /// "Review before copying" — seeded from the picker (checkbox, or on
    /// when Shift was held on 8); editable until Send.
    pub review: bool,
    /// Provider origin requests go to ("api.anthropic.com").
    pub destination: String,
    /// Short status in the header (e.g. a rate-limited Send).
    pub notice: Option<String>,
    /// The action that asked: what Send runs, and over which connection.
    /// `None` is the standard one over the main connection.
    pub run: Option<Box<crate::actions::Prepared>>,
}

impl CustomPromptModel {
    /// A preset pill was picked: fill the instruction and hand keyboard
    /// focus back to it (caret at the end), so a refinement typed right
    /// after the click lands in the field.
    pub fn apply_preset(&mut self, index: usize) {
        if let Some(preset) = PRESETS.get(index) {
            self.instruction = (*preset).into();
            self.focus_textarea_next_frame = true;
        }
    }
}

/// Click-dispatched outcomes. Cmd+Enter / Esc are caller-handled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomPromptOutcome {
    /// The Send button.
    Submit,
    /// A preset pill: fill the field with `PRESETS[i]`.
    PresetPicked(usize),
    /// The Close button (same as Esc: discards the draft).
    Close,
}

/// Truncate source text to `PREVIEW_MAX_CHARS` chars with an ellipsis.
pub fn preview_truncate(text: &str) -> String {
    if text.chars().count() <= PREVIEW_MAX_CHARS {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(PREVIEW_MAX_CHARS).collect();
        out.push('…');
        out
    }
}

/// Send is enabled iff the trimmed instruction is non-empty.
pub fn submit_enabled(instruction: &str) -> bool {
    !instruction.trim().is_empty()
}

/// Window size: the body fits a 3-row field, three rows of presets and
/// a 2-line preview without scrolling.
pub const SIZE: egui::Vec2 = egui::Vec2::new(520.0, 440.0);

/// Height of the pinned destination / review row above the footer.
const DEST_LINE: f32 = 32.0;

fn details_id() -> egui::Id {
    egui::Id::unique("clipt9n.custom.destination_details")
}

fn details_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(details_id()).unwrap_or(false))
}

fn review_width_id() -> egui::Id {
    egui::Id::unique("clipt9n.custom.review_width")
}

/// Render the editor. Mutates the draft; returns click outcomes.
pub fn draw(ui: &mut egui::Ui, model: &mut CustomPromptModel) -> Option<CustomPromptOutcome> {
    let mut clicked = None;
    widgets::transient_window(ui, |ui| {
        // Its own name tells which of several actions asks.
        let name = model.run.as_ref().and_then(|run| run.name.as_deref());
        let title = name.unwrap_or("Custom instruction");
        widgets::header(ui, title, model.notice.as_deref(), |_| {});
        let enabled = submit_enabled(&model.instruction);
        let body_click = widgets::with_footer(
            ui,
            &[("Cmd+Enter", "send"), ("Esc", "close")],
            |ui| {
                let mut clicked = None;
                let p = theme::palette(ui);
                let body = ui.max_rect();
                let label = format!("Sends to {}", model.destination);
                let line_w = body.width() - 2.0 * space::L;
                // A destination too long for its row gets a focusable
                // Details disclosure (as in the picker) that shows it in
                // full above the row — keyboard users can read it before
                // sending, not just pointer hover and screen readers.
                let full_w = ui
                    .painter()
                    .layout_no_wrap(
                        label.clone(),
                        egui::FontId::proportional(size::SMALL),
                        p.ink_3,
                    )
                    .size()
                    .x;
                let review_w_guess = ui
                    .data(|d| d.get_temp::<f32>(review_width_id()))
                    .unwrap_or(170.0);
                let truncated = full_w > line_w - review_w_guess - space::M;
                let open = truncated && details_open(ui.ctx());
                let full_galley = open.then(|| {
                    ui.painter().layout(
                        model.destination.clone(),
                        egui::FontId::monospace(size::MONO),
                        p.ink_2,
                        line_w,
                    )
                });
                let full_h = full_galley.as_ref().map_or(0.0, |g| g.size().y + space::S);
                let dest_rect = Rect::from_min_max(
                    pos2(body.left(), body.bottom() - DEST_LINE - full_h),
                    body.max,
                );
                let scroll_rect = Rect::from_min_max(body.min, pos2(body.right(), dest_rect.top()));
                let mut sui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(scroll_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                sui.shrink_clip_rect(scroll_rect);
                egui::ScrollArea::vertical()
                    // Per source: a new draft opens at the top; returning
                    // to this one (size-confirm Cancel) keeps its place.
                    .id_salt(("clipt9n.custom.body", model.clipboard_text.as_str()))
                    .auto_shrink([false, false])
                    .show(&mut sui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: space::L as i8,
                                right: space::L as i8,
                                top: space::M as i8,
                                bottom: space::S as i8,
                            })
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = space::S;
                                body_contents(ui, model, &mut clicked);
                            });
                        crate::ui::widgets::reveal_keyboard_focus(ui);
                    });
                if let Some(g) = full_galley {
                    let mut full_ui = ui.new_child(
                        UiBuilder::new()
                            .max_rect(Rect::from_min_size(
                                pos2(
                                    dest_rect.left() + space::L,
                                    dest_rect.top() + space::S / 2.0,
                                ),
                                vec2(line_w, g.size().y),
                            ))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    full_ui.add(egui::Label::new(g).selectable(false));
                }
                // Pinned row: destination left, review checkbox right (as
                // in the picker), so neither scrolls out of view.
                let line = Rect::from_min_max(
                    pos2(dest_rect.left(), dest_rect.bottom() - DEST_LINE),
                    dest_rect.max,
                )
                .shrink2(vec2(space::L, 0.0));
                let mut review_ui = ui.new_child(
                    UiBuilder::new()
                        .max_rect(line)
                        .layout(Layout::right_to_left(Align::Center)),
                );
                let review_w =
                    widgets::checkbox(&mut review_ui, &mut model.review, "Review before copying")
                        .on_hover_text("You see the result after it's sent, before it's copied")
                        .rect
                        .width();
                if (review_w - review_w_guess).abs() > 0.5 {
                    ui.data_mut(|d| d.insert_temp(review_width_id(), review_w));
                }
                let mut text_right = line.right() - review_w - space::M;
                if truncated {
                    let mut det_ui = ui.new_child(
                        UiBuilder::new()
                            .max_rect(Rect::from_min_max(
                                pos2(line.left(), line.top()),
                                pos2(text_right, line.bottom()),
                            ))
                            .layout(Layout::right_to_left(Align::Center)),
                    );
                    let details = widgets::button(
                        &mut det_ui,
                        Kind::Ghost,
                        "Details",
                        Some(if open {
                            widgets::Icon::ChevronDown
                        } else {
                            widgets::Icon::ChevronRight
                        }),
                    )
                    .on_hover_text("Show the full destination");
                    if details.clicked() {
                        ui.ctx().data_mut(|d| d.insert_temp(details_id(), !open));
                    }
                    widgets::mark_disclosure(ui.ctx(), details.id, open != details.clicked());
                    text_right = details.rect.left() - space::S;
                }
                let text_rect = line.with_max_x(text_right);
                let mut job = egui::text::LayoutJob::single_section(
                    label.clone(),
                    egui::TextFormat::simple(egui::FontId::proportional(size::SMALL), p.ink_3),
                );
                job.wrap = egui::text::TextWrapping::truncate_at_width(text_rect.width().max(1.0));
                let g = ui.painter().layout_job(job);
                let y = line.center().y - g.size().y / 2.0;
                ui.painter().galley(pos2(line.left(), y), g, p.ink_3);
                ui.interact(text_rect, ui.scope_id().with("destination"), Sense::hover())
                    .on_hover_text(&label)
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
                clicked
            },
            |ui| {
                if widgets::button(ui, Kind::Secondary, "Close", None).clicked() {
                    clicked = Some(CustomPromptOutcome::Close);
                }
                let send = ui
                    .add_enabled_ui(enabled, |ui| {
                        widgets::button(ui, Kind::Primary, "Send", None)
                    })
                    .inner;
                if send.clicked() && enabled {
                    clicked = Some(CustomPromptOutcome::Submit);
                }
            },
        );
        if clicked.is_none() {
            clicked = body_click;
        }
    });
    clicked
}

fn body_contents(
    ui: &mut egui::Ui,
    model: &mut CustomPromptModel,
    clicked: &mut Option<CustomPromptOutcome>,
) {
    let p = theme::palette(ui);
    let label = ui.add(
        egui::Label::new(text::caption_strong("Instruction").color(p.ink_3)).selectable(false),
    );
    let response = ui.add(
        egui::TextEdit::multiline(&mut model.instruction)
            .id(model.session.field_id("instruction"))
            .hint_text(text::body("Describe what to do with the text…").color(p.ink_3))
            .font(egui::FontId::proportional(size::BODY))
            .desired_rows(3)
            .margin(egui::Margin::symmetric(10, 8))
            .desired_width(f32::INFINITY),
    );
    let response = response.labelled_by(label.id);
    if model.focus_textarea_next_frame {
        crate::ui::widgets::focus_and_reveal(ui, &response);
        // Caret at the end of whatever the field holds (a preset's text).
        let mut state = egui::TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
        let end = egui::text::CCursor::new(model.instruction.chars().count());
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ui.ctx(), response.id);
        model.focus_textarea_next_frame = false;
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Custom instruction")
    });

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (i, preset) in PRESETS.iter().enumerate() {
            if widgets::pill_button(ui, Tone::Neutral, preset).clicked() {
                *clicked = Some(CustomPromptOutcome::PresetPicked(i));
            }
        }
    });

    ui.add_space(space::XS);
    ui.add(egui::Label::new(text::caption_strong("Applies to").color(p.ink_3)).selectable(false));
    let preview = preview_truncate(&model.clipboard_text);
    let flat = preview.split_whitespace().collect::<Vec<_>>().join(" ");
    let w = ui.available_width();
    let mut job = egui::text::LayoutJob::single_section(
        flat.clone(),
        egui::TextFormat::simple(egui::FontId::proportional(size::BODY), p.ink_2),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: w - 2.0 * space::M,
        max_rows: 2,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let h = galley.size().y.max(18.0) + 2.0 * 9.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    ui.painter().rect(
        rect,
        RADIUS_CARD,
        p.surface_2,
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    ui.painter()
        .galley(rect.min + vec2(space::M, 9.0), galley, p.ink_2);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &flat));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round-5 finding: a long destination was truncated next to the
    /// Review checkbox with no keyboard way to read it. A focusable
    /// Details disclosure shows it in full.
    #[test]
    fn a_truncated_destination_has_a_keyboard_details_disclosure() {
        use egui_kittest::kittest::Queryable;
        let long = "https://llm-gateway.platform.internal.example.com:8443/tenants/finance-emea";
        let mut harness = egui_kittest::Harness::builder()
            .with_size(SIZE)
            .with_context_setup(theme::install)
            .build_ui_state(
                |ui, model: &mut CustomPromptModel| {
                    let _ = draw(ui, model);
                },
                CustomPromptModel {
                    clipboard_text: "Hallo".into(),
                    instruction: "be brief".into(),
                    destination: long.into(),
                    ..Default::default()
                },
            );
        harness.run();
        assert!(
            harness.query_by_label(long).is_none(),
            "folded: only the truncated row"
        );
        // Keyboard only: Tab to Details, activate with Space.
        let mut focused_details = false;
        for _ in 0..20 {
            harness.key_press(egui::Key::Tab);
            harness.run();
            if harness.get_by_label("Details").is_focused() {
                focused_details = true;
                break;
            }
        }
        assert!(focused_details, "Details is reachable with Tab");
        harness.key_press(egui::Key::Space);
        harness.run();
        harness.run();
        harness.get_by_label(long);

        // A short destination needs none.
        let mut harness = egui_kittest::Harness::builder()
            .with_size(SIZE)
            .with_context_setup(theme::install)
            .build_ui_state(
                |ui, model: &mut CustomPromptModel| {
                    let _ = draw(ui, model);
                },
                CustomPromptModel {
                    destination: "api.anthropic.com".into(),
                    ..Default::default()
                },
            );
        harness.run();
        assert!(harness.query_by_label("Details").is_none());
    }

    #[test]
    fn preview_under_limit_returns_unchanged() {
        let s = "short input";
        assert_eq!(preview_truncate(s), s);
    }

    #[test]
    fn preview_over_limit_truncates_with_ellipsis() {
        let s = "x".repeat(PREVIEW_MAX_CHARS + 100);
        let p = preview_truncate(&s);
        assert_eq!(p.chars().count(), PREVIEW_MAX_CHARS + 1);
        assert!(p.ends_with('…'));
    }

    #[test]
    fn submit_disabled_for_empty_instruction() {
        assert!(!submit_enabled(""));
        assert!(!submit_enabled("   "));
        assert!(!submit_enabled("\n\t"));
    }

    #[test]
    fn submit_enabled_for_nontrivial_instruction() {
        assert!(submit_enabled("translate to formal Spanish"));
        assert!(submit_enabled("  hello  "));
    }

    #[test]
    fn presets_are_five_items() {
        assert_eq!(PRESETS.len(), 5);
    }

    #[test]
    fn custom_prompt_model_default_is_empty() {
        let m = CustomPromptModel::default();
        assert!(m.clipboard_text.is_empty());
        assert!(m.instruction.is_empty());
        assert!(!m.focus_textarea_next_frame);
        assert!(!m.review);
    }

    /// Round-10 audit: the instruction field had one fixed id, so its
    /// undo history outlived the entry — Undo in a new Custom could
    /// recall the previous (private) instruction. Each entry is its own
    /// session now.
    #[test]
    fn undo_never_recalls_an_earlier_entrys_instruction() {
        let fresh = || CustomPromptModel {
            clipboard_text: "Hallo".into(),
            focus_textarea_next_frame: true,
            ..Default::default()
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(SIZE)
            .build_ui_state(
                |ui, m: &mut CustomPromptModel| {
                    let _ = draw(ui, m);
                },
                fresh(),
            );
        harness.run();
        for word in ["secret ", "patient ", "note"] {
            harness.event(egui::Event::Text(word.into()));
            // Let the edit settle into its own undo point.
            harness.run_steps(12);
        }
        assert_eq!(harness.state().instruction, "secret patient note");

        *harness.state_mut() = fresh();
        harness.run();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run();
        assert_eq!(harness.state().instruction, "", "nothing recalled");
    }

    fn run_click(label: &str, instruction: &str) -> (Option<CustomPromptOutcome>, bool) {
        use egui_kittest::kittest::Queryable;
        use std::sync::{Arc, Mutex};
        let state = Arc::new(Mutex::new((
            CustomPromptModel {
                clipboard_text: "Hallo Welt".into(),
                instruction: instruction.into(),
                destination: "api.anthropic.com".into(),
                ..Default::default()
            },
            None,
        )));
        let s2 = Arc::clone(&state);
        let mut h = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(SIZE)
            .build_ui(move |ui| {
                let mut g = s2.lock().unwrap();
                let (m, out) = &mut *g;
                if let Some(o) = draw(ui, m) {
                    *out = Some(o);
                }
            });
        h.run();
        h.get_by_label("Sends to api.anthropic.com");
        h.get_by_label(label).click();
        h.run();
        let g = state.lock().unwrap();
        (g.1.clone(), g.0.review)
    }

    #[test]
    fn send_close_presets_and_review_checkbox() {
        assert_eq!(
            run_click("Send", "be brief").0,
            Some(CustomPromptOutcome::Submit)
        );
        assert_eq!(run_click("Send", "  ").0, None, "empty draft can't be sent");
        assert_eq!(run_click("Close", "").0, Some(CustomPromptOutcome::Close));
        assert_eq!(
            run_click(PRESETS[2], "").0,
            Some(CustomPromptOutcome::PresetPicked(2))
        );
        assert!(run_click("Review before copying", "").1);
    }
}
