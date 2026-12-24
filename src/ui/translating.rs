//! In-flight request window (design plan §4.3, 520×176): header naming
//! the action, a stock spinner in `accent_text` next to "Working…"
//! (static label under reduced motion), muted `provider · model ·
//! elapsed`, and a footer with Esc / Cancel. Pure render layer; Esc is
//! handled by the app.

use std::time::Duration;

use egui::{Align, Layout};

use crate::ui::theme::{self, space, text};
use crate::ui::widgets::{self, Kind};

/// Repaint cadence while a request runs (elapsed counter, spinner).
pub const TICK_MS: u64 = 80;

/// What the window shows.
#[derive(Debug, Clone)]
pub struct TranslatingModel {
    /// Verb-form label ("Translating to Deutsch…", "Fixing grammar…").
    pub overlay_label: String,
    /// `provider · model` ("Anthropic · claude-sonnet-4-5").
    pub provider_model: String,
    /// Wall time since dispatch.
    pub elapsed: Duration,
    /// OS reduced-motion preference: no spinner, static label.
    pub reduced_motion: bool,
}

/// Click-dispatched outcomes. Esc is caller-handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslatingOutcome {
    Cancel,
}

/// Elapsed time with one decimal ("0.4s", "12.3s").
pub fn format_elapsed(elapsed: Duration) -> String {
    let secs = elapsed.as_millis() as f32 / 1000.0;
    format!("{secs:.1}s")
}

/// Human name of a provider kind ("openai" → "OpenAI").
pub fn provider_display(kind: &str) -> String {
    match kind {
        "anthropic" => "Anthropic".into(),
        "openai" => "OpenAI".into(),
        "gemini" => "Gemini".into(),
        "ollama" => "Ollama".into(),
        "deepseek" => "DeepSeek".into(),
        other => other.to_owned(),
    }
}

/// The window title for an overlay label: "Translating to English…" →
/// "Translating to English".
pub fn title_for(overlay_label: &str) -> &str {
    overlay_label.trim_end_matches('…').trim_end_matches("...")
}

/// Render the window. Returns `Some(Cancel)` when Cancel was clicked.
pub fn draw(ui: &mut egui::Ui, model: &TranslatingModel) -> Option<TranslatingOutcome> {
    let detail = format!(
        "{} · {}",
        model.provider_model,
        format_elapsed(model.elapsed)
    );
    let cancelled = draw_progress(
        ui,
        &Progress {
            title: title_for(&model.overlay_label),
            status: "Working…",
            status_name: "Translation in progress",
            detail: &detail,
            reduced_motion: model.reduced_motion,
        },
    );
    cancelled.then_some(TranslatingOutcome::Cancel)
}

/// A small window that shows that something is going on.
pub(crate) struct Progress<'a> {
    pub(crate) title: &'a str,
    /// Next to the spinner.
    pub(crate) status: &'a str,
    /// What screen readers hear for it.
    pub(crate) status_name: &'a str,
    /// Muted line below.
    pub(crate) detail: &'a str,
    pub(crate) reduced_motion: bool,
}

/// Returns whether Cancel was clicked.
pub(crate) fn draw_progress(ui: &mut egui::Ui, model: &Progress<'_>) -> bool {
    let mut cancelled = false;
    widgets::transient_window(ui, |ui| {
        widgets::header(ui, model.title, None, |_| {});
        widgets::with_footer(
            ui,
            &[("Esc", "cancel")],
            |ui| {
                let p = theme::palette(ui);
                egui::ScrollArea::vertical()
                    .id_salt("clipt9n.translating.body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(space::L as i8, space::M as i8))
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = space::XS;
                                let status = ui
                                    .horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = space::S;
                                        if !model.reduced_motion {
                                            ui.add(
                                                egui::Spinner::new()
                                                    .size(16.0)
                                                    .color(p.accent_text),
                                            );
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                text::body_strong(model.status).color(p.ink),
                                            )
                                            .selectable(false),
                                        )
                                    })
                                    .inner;
                                // Screen readers hear what's going on, with
                                // or without the animation (WCAG 4.1.3).
                                status.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Label,
                                        true,
                                        model.status_name,
                                    )
                                });
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.add_space(if model.reduced_motion { 0.0 } else { 24.0 });
                                    ui.add(
                                        egui::Label::new(text::small(model.detail).color(p.ink_3))
                                            .truncate()
                                            .selectable(false),
                                    );
                                });
                            });
                    });
            },
            |ui| cancelled = widgets::button(ui, Kind::Secondary, "Cancel", None).clicked(),
        );
    });
    cancelled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_elapsed_renders_one_decimal() {
        assert_eq!(format_elapsed(Duration::from_millis(0)), "0.0s");
        // 0.45_f32 is ≈0.4499998807, so {:.1} rounds down.
        assert_eq!(format_elapsed(Duration::from_millis(450)), "0.4s");
        assert_eq!(format_elapsed(Duration::from_secs(2)), "2.0s");
        assert_eq!(format_elapsed(Duration::from_millis(12345)), "12.3s");
    }

    #[test]
    fn titles_drop_the_trailing_ellipsis() {
        assert_eq!(
            title_for("Translating to English…"),
            "Translating to English"
        );
        assert_eq!(title_for("Fixing grammar..."), "Fixing grammar");
        assert_eq!(title_for("Rewriting"), "Rewriting");
    }

    #[test]
    fn provider_names() {
        assert_eq!(provider_display("openai"), "OpenAI");
        assert_eq!(provider_display("custom"), "custom");
    }

    #[test]
    fn cancel_button_cancels() {
        use egui_kittest::kittest::Queryable;
        let out = std::sync::Arc::new(std::sync::Mutex::new(None));
        let o2 = std::sync::Arc::clone(&out);
        let model = TranslatingModel {
            overlay_label: "Translating to English…".into(),
            provider_model: "Anthropic · claude".into(),
            elapsed: Duration::from_millis(1400),
            reduced_motion: true,
        };
        let mut h = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 176.0))
            .build_ui(move |ui| {
                if let Some(o) = draw(ui, &model) {
                    *o2.lock().unwrap() = Some(o);
                }
            });
        h.run();
        h.get_by_label("Translating to English");
        h.get_by_label("Anthropic · claude · 1.4s");
        h.get_by_label("Cancel").click();
        h.run();
        assert_eq!(*out.lock().unwrap(), Some(TranslatingOutcome::Cancel));
    }
}
