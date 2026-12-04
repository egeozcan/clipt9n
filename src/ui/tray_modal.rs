//! Hide-icon confirmation (design plan §4.11). Rendered when
//! `AppState::ConfirmingTrayHide` is active. On Confirm the app persists
//! `state.tray.visible = false` and drops the tray; on Cancel it returns
//! to Idle. Esc cancels, Enter confirms.

use egui::{vec2, Vec2};

use crate::ui::theme::{self, space, text};
use crate::ui::widgets::{self, Icon, Kind};

/// What the confirmation states about reaching clipt9n without the icon.
#[derive(Debug, Clone)]
pub struct TrayHideModel {
    /// A picker shortcut that is registered in this process right now
    /// ("Cmd+Option+T"). `None` when no picker shortcut registered (off,
    /// invalid, or owned by another app): hiding is then refused — the
    /// icon would be the only way back to held work.
    pub hotkey_display: Option<String>,
}

/// Why Hide is unavailable when no picker shortcut is registered.
pub const NO_SHORTCUT_TEXT: &str = "No clipt9n shortcut is active right now, so the menu bar \
     icon is the only way to reach clipt9n and any held work. Enable or fix a shortcut in \
     Settings, then restart clipt9n to hide the icon.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayHideOutcome {
    Confirm,
    Cancel,
}

/// Window size of this confirmation (also used by "Quit and discard?").
pub const TRAY_HIDE_MODAL_SIZE: Vec2 = Vec2::new(440.0, 230.0);

/// The command that brings the icon back.
pub const SHOW_TRAY_COMMAND: &str = "clipt9n --show-tray";

/// Paint the confirmation. Returns at most one outcome per frame.
pub fn draw(ui: &mut egui::Ui, model: &TrayHideModel) -> Option<TrayHideOutcome> {
    let ctx = ui.ctx().clone();
    let mut outcome = None;
    widgets::transient_window(ui, |ui| {
        widgets::header(ui, "Hide tray icon?", None, |_| {});
        widgets::with_footer(
            ui,
            &[("Esc", "cancel")],
            |ui| {
                let p = theme::palette(ui);
                egui::ScrollArea::vertical()
                    .id_salt("clipt9n.tray_hide.body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(space::L as i8, space::M as i8))
                            .show(ui, |ui| {
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = space::M;
                                    let (r, _) = ui.allocate_exact_size(
                                        vec2(32.0, 32.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(r.center(), 16.0, p.surface_3);
                                    widgets::paint_icon(
                                        ui.painter(),
                                        Icon::EyeOff,
                                        egui::Rect::from_center_size(r.center(), vec2(16.0, 16.0)),
                                        p.ink_2,
                                    );
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = space::XS + 2.0;
                                        let Some(hotkey) = &model.hotkey_display else {
                                            ui.add(
                                                egui::Label::new(
                                                    text::body(NO_SHORTCUT_TEXT).color(p.ink),
                                                )
                                                .wrap()
                                                .selectable(false),
                                            );
                                            return;
                                        };
                                        ui.add(
                                            egui::Label::new(
                                                text::body(format!(
                                                    "You can still summon clipt9n with {hotkey}."
                                                ))
                                                .color(p.ink),
                                            )
                                            .wrap()
                                            .selectable(false),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                text::small("To show the icon again, run")
                                                    .color(p.ink_3),
                                            )
                                            .selectable(false),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            code_pill(ui, SHOW_TRAY_COMMAND);
                                            ui.add(
                                                egui::Label::new(
                                                    text::small("or edit state.toml.")
                                                        .color(p.ink_3),
                                                )
                                                .selectable(false),
                                            );
                                        });
                                    });
                                });
                            });
                    });
            },
            |ui| {
                if widgets::button(ui, Kind::Secondary, "Cancel", None).clicked() {
                    outcome = Some(TrayHideOutcome::Cancel);
                }
                let can_hide = model.hotkey_display.is_some();
                let hide = ui
                    .add_enabled_ui(can_hide, |ui| {
                        widgets::button(ui, Kind::Primary, "Hide icon", None)
                    })
                    .inner
                    .on_disabled_hover_text(NO_SHORTCUT_TEXT);
                if can_hide && hide.clicked() {
                    outcome = Some(TrayHideOutcome::Confirm);
                }
            },
        );
    });

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        outcome = Some(TrayHideOutcome::Cancel);
    }
    // A focused button owns Enter (Cancel must stay Cancel).
    if outcome.is_none() && model.hotkey_display.is_some() && widgets::unowned_enter(&ctx) {
        outcome = Some(TrayHideOutcome::Confirm);
    }
    outcome
}

/// Monospace command in a subtle rounded chip (selectable, so it can be
/// copied).
fn code_pill(ui: &mut egui::Ui, code: &str) {
    let p = theme::palette(ui);
    egui::Frame::new()
        .fill(p.surface_3)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.add(egui::Label::new(text::mono(code).color(p.ink)));
        });
}
