//! Tray icon — status computation, hide-modal lifecycle, and
//! dismissal-to-idle for tray-specific modals. Extracted from
//! `app/mod.rs` Step 6b of the improvement plan.

use super::pure;
use super::AppState;
use crate::platform::Platform;

impl super::ClipApp {
    pub(super) fn dispatch_hide_tray_request(&mut self, ctx: &egui::Context) {
        if self.guard_open_work(ctx, "hide tray icon") {
            return;
        }
        let hotkey_display = self.registered_picker_hotkey();
        let model = crate::ui::tray_modal::TrayHideModel { hotkey_display };
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
            crate::ui::tray_modal::TRAY_HIDE_MODAL_SIZE,
        ));
        pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.app_state = AppState::ConfirmingTrayHide { model };
    }

    pub(super) fn update_confirming_tray_hide(
        &mut self,
        ui: &mut egui::Ui,
        model: crate::ui::tray_modal::TrayHideModel,
    ) {
        let ctx = &ui.ctx().clone();
        let outcome = crate::ui::tray_modal::draw(ui, &model).filter(|_| self.execute(ctx));
        match outcome {
            Some(crate::ui::tray_modal::TrayHideOutcome::Cancel) => {
                self.dismiss_tray_modal_to_idle(ctx);
            }
            Some(crate::ui::tray_modal::TrayHideOutcome::Confirm)
                if self.registered_picker_hotkey().is_none() =>
            {
                // Without a registered picker shortcut the icon is the
                // only way back (held work included): never hide it.
                self.app_state = AppState::ConfirmingTrayHide { model };
            }
            Some(crate::ui::tray_modal::TrayHideOutcome::Confirm) => {
                // Persist state, drop the tray, dismiss to idle.
                self.state.tray.visible = false;
                if let Err(e) = self.state.save(&self.state_path) {
                    tracing::warn!(error = %e, "failed to persist tray.visible=false");
                }
                self.tray = None; // Drop = remove from menu bar
                tracing::info!(
                    "tray hidden via user confirmation; relaunch with --show-tray to restore"
                );
                self.dismiss_tray_modal_to_idle(ctx);
            }
            None => {
                // Modal still open — re-store the state for next frame.
                self.app_state = AppState::ConfirmingTrayHide { model };
            }
        }
    }

    /// The picker shortcut that actually registered in this process
    /// (prompt first, then selected-text), as the user wrote it at
    /// launch — edits saved since take effect only after a restart.
    pub(super) fn registered_picker_hotkey(&self) -> Option<String> {
        let hk = &self.startup_hotkeys;
        if self.prompt_hotkey_id.is_some() {
            return Some(crate::config::hotkey_combo_display(
                &hk.modifier,
                hk.option,
                hk.shift,
                &hk.key,
            ));
        }
        self.selection_hotkey_id.is_some().then(|| {
            let s = &hk.selection;
            format!(
                "{} (selected text)",
                crate::config::hotkey_combo_display(&s.modifier, s.option, s.shift, &s.key)
            )
        })
    }

    /// Compute the appropriate `TrayStatus` for the current app state.
    /// Called every frame from `update()`; the per-frame cost is one
    /// match plus a cheap atomic load.
    ///
    /// Priority (highest first): NoApiKey > Warn(KeychainStaleKey) >
    /// Warn(AccessibilityPermissionRevoked) > Warn(HotkeyInUse) >
    /// Warn(GlossaryMalformed) > Ready.
    ///
    /// Warn(KeychainStaleKey) is derived from held work: a 401/403 becomes
    /// a Problem (shown or held), and the warning lasts while it exists.
    pub(super) fn compute_tray_status(&self) -> crate::tray::TrayStatus {
        // Highest priority: missing API key (the wizard would be open
        // anyway, but tray status mirrors the underlying state).
        if matches!(self.app_state, AppState::SetupWizard { .. }) {
            return crate::tray::TrayStatus::NoApiKey;
        }
        // A rejected key is waiting as held work / on screen: keep the
        // warning up until the user resolves or discards it.
        if self.has_key_problem() {
            return crate::tray::TrayStatus::Warn(crate::tray::WarnReason::KeychainStaleKey);
        }
        if self.accessibility_revoked {
            return crate::tray::TrayStatus::Warn(
                crate::tray::WarnReason::AccessibilityPermissionRevoked,
            );
        }
        if self.hotkey_in_use || !self.action_hotkeys.refused().is_empty() {
            return crate::tray::TrayStatus::Warn(crate::tray::WarnReason::HotkeyInUse);
        }
        if self.glossary_was_malformed_at_startup() {
            return crate::tray::TrayStatus::Warn(crate::tray::WarnReason::GlossaryMalformed);
        }
        crate::tray::TrayStatus::Ready
    }

    /// Whether the M4 startup glossary load fell back to empty due to
    /// a parse error. M4 logs a warn but doesn't surface to the UI;
    /// M7 bridges that into the tray status. Backed by a cached
    /// AtomicBool set once at startup (and cleared by a successful
    /// non-empty SIGHUP reload).
    fn glossary_was_malformed_at_startup(&self) -> bool {
        self.glossary_malformed
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Install a test status sink so refresh behavior is observable without
    /// constructing a native tray icon.
    #[cfg(test)]
    pub(super) fn set_tray_status_observer_for_test(
        &mut self,
        observer: impl FnMut(crate::tray::TrayStatus) + 'static,
    ) {
        self.tray_status_observer = Some(Box::new(observer));
    }

    /// Live work the tray menu mirrors (plan §5): a job in flight, held
    /// work and the original of the last replacement.
    pub(super) fn compute_tray_activity(&self) -> crate::tray::TrayActivity {
        crate::tray::TrayActivity {
            translating: matches!(
                self.app_state,
                AppState::Translating { .. }
                    | AppState::TranslatingInline { .. }
                    | AppState::ConfirmingQuit {
                        running: Some(_),
                        ..
                    }
            ),
            held: self.held.len(),
            replaced: self.last_replaced.is_some(),
        }
    }

    /// Push the current status (and menu activity) to the tray. No-op if
    /// no tray.
    pub(super) fn refresh_tray_status(&mut self) {
        let status = self.compute_tray_status();
        let activity = self.compute_tray_activity();
        #[cfg(test)]
        if let Some(observer) = self.tray_status_observer.as_mut() {
            observer(status);
        }
        if let Some(tray) = self.tray.as_mut() {
            if let Err(e) = tray.set_status(status) {
                tracing::warn!(error = %e, "tray status refresh failed");
            }
            if let Err(e) = tray.set_activity(activity) {
                tracing::warn!(error = %e, "tray activity refresh failed");
            }
        }
    }

    /// Tray "Translating… — Show": bring a running job's window back.
    pub(super) fn dispatch_show_job(&mut self, ctx: &egui::Context) {
        self.resume_job();
        match &self.app_state {
            AppState::Translating { visible: false, .. }
            | AppState::TranslatingInline { visible: false, .. } => self.reshow_job(ctx),
            AppState::Translating { visible: true, .. }
            | AppState::TranslatingInline { visible: true, .. } => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                crate::platform::current().activate_app();
            }
            _ => {}
        }
    }

    /// Tray "Cancel translation" — a picker job or an inline replacement.
    pub(super) fn dispatch_cancel_job(&mut self, ctx: &egui::Context) {
        self.resume_job();
        if matches!(
            self.app_state,
            AppState::Translating { .. } | AppState::TranslatingInline { .. }
        ) {
            self.cancel_translation(ctx);
        }
    }

    /// Tray "Held work (N)…": open the held-work list. Open work (a dirty
    /// editor, a Review, a draft, a job) is focused instead, like every
    /// other window-replacing entry point.
    pub(super) fn dispatch_open_held(&mut self, ctx: &egui::Context) {
        if self.held.is_empty() {
            return;
        }
        if matches!(self.app_state, AppState::ShowingHeld { .. }) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            crate::platform::current().activate_app();
            return;
        }
        if self.guard_open_work(ctx, "held work") {
            return;
        }
        // From the picker, Back returns to it; from anywhere else it closes.
        let from_picker = matches!(self.app_state, AppState::Showing);
        if !super::wants_window(&self.app_state) {
            self.capture_previous_app();
        }
        self.open_held_list(from_picker);
        super::pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        crate::platform::current().activate_app();
    }

    fn dismiss_tray_modal_to_idle(&mut self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
            crate::ui::prompt_default_inner_size(&self.cfg.ui),
        ));
        self.app_state = AppState::Idle;
        self.set_window_visible(ctx, false);
    }
}
