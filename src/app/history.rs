//! Encrypted history viewer — summon, render, keyboard navigation,
//! and dismissal. Extracted from `app/mod.rs` Step 3 of the improvement
//! plan.

use std::time::{Duration, Instant};

use egui::ViewportCommand;

use super::pure;
use crate::history::store::HistoryEntry;
use crate::platform::Platform;

/// How long "Entry deleted · Undo" stays up (plan §4.6).
pub(super) const UNDO_WINDOW: Duration = Duration::from_secs(6);

/// History entries deleted in the viewer but not yet in the store: one
/// batch per toast. Every Delete while the toast is up joins the batch
/// (and restarts the toast), so a quick second Delete never makes the
/// first deletion final behind the user's back — Undo restores them all.
/// (A double-click is one activation: the viewer ignores the repeat.)
#[derive(Debug)]
pub(super) struct PendingDelete {
    /// In deletion order, each with where it sat in the viewer's list at
    /// the time (so restoring in reverse order puts every row back).
    pub(super) entries: Vec<(HistoryEntry, usize)>,
    pub(super) deadline: Instant,
}

impl PendingDelete {
    pub(super) fn contains(&self, id: i64) -> bool {
        self.entries.iter().any(|(e, _)| e.id == id)
    }

    /// Put every entry back into `entries` where it was.
    fn restore_into(self, entries: &mut Vec<HistoryEntry>) -> Vec<i64> {
        let mut ids = Vec::new();
        for (entry, index) in self.entries.into_iter().rev() {
            if entries.iter().any(|e| e.id == entry.id) {
                continue;
            }
            ids.push(entry.id);
            let at = index.min(entries.len());
            entries.insert(at, entry);
        }
        ids
    }
}

impl super::ClipApp {
    /// Open the history viewer. Queries the store, builds a model,
    /// resizes the viewport to 680×540, and transitions to
    /// `ShowingHistory`. If history is disabled (config or corruption),
    /// the viewer still opens but with a warning banner; this lets the
    /// user verify the toast and explore an empty (or partially
    /// readable) database.
    ///
    /// Guarded by `guard_open_work`. The gate lives here rather than at
    /// the call sites so no summon path can forget it — the tray's "Open
    /// history…" once did, and replaced an open editor along with the
    /// work in it.
    pub(super) fn summon_history(&mut self, ctx: &egui::Context) {
        // Re-entrant: a second summon refocuses the viewer it already
        // has instead of re-querying, which would drop the user's
        // selection and scroll position.
        if matches!(self.app_state, super::AppState::ShowingHistory { .. }) {
            pure::reset_focus_loss_latch(&mut self.has_been_focused);
            self.set_window_visible(ctx, true);
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            crate::platform::current().activate_app();
            return;
        }
        // Open work is focused instead of replaced (`guard_open_work`);
        // anything else (picker, held list, a clean editor) gives way.
        if self.guard_open_work(ctx, "history") {
            return;
        }

        let mut model = crate::ui::history::HistoryModel {
            ask_before_clear: self.cfg.history.confirm_clear,
            history_off: !self.cfg.history.enabled,
            // The shortcut that registered at launch, not a later edit.
            prompt_hotkey: if self.prompt_hotkey_id.is_some() {
                let hk = &self.startup_hotkeys;
                crate::config::hotkey_combo_display(&hk.modifier, hk.option, hk.shift, &hk.key)
            } else {
                String::new()
            },
            ..Default::default()
        };
        let disabled = self
            .history_disabled
            .load(std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.history.as_ref() {
            match h.query(
                &crate::history::store::QueryFilter::default(),
                self.cfg.history.max_entries,
            ) {
                Ok(result) => {
                    model.entries = result.entries;
                    if matches!(
                        result.health,
                        crate::history::store::HistoryHealth::Corrupt { .. }
                    ) {
                        self.history_disabled
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "history query failed; viewer will show empty");
                    self.history_disabled
                        .store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        // The store is enabled but couldn't be read: persistent banner.
        model.unreadable = self.cfg.history.enabled
            && self
                .history_disabled
                .load(std::sync::atomic::Ordering::Relaxed);
        // First time? Show banner. Latch via the App-level warned flag.
        if (disabled
            || self
                .history_disabled
                .load(std::sync::atomic::Ordering::Relaxed))
            && !self
                .history_warned
                .load(std::sync::atomic::Ordering::Relaxed)
        {
            model.show_corruption_banner = true;
            self.history_warned
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }

        // State first: showing the window applies the editor's chrome
        // and size (`app/window.rs`) before `Visible(true)`.
        self.app_state = super::AppState::ShowingHistory { model };
        pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(ViewportCommand::Focus);
    }

    pub(super) fn update_showing_history(
        &mut self,
        ui: &mut egui::Ui,
        mut model: crate::ui::history::HistoryModel,
    ) {
        use crate::ui::history::{HistoryCommand, HistoryOutcome, HistoryStatus};
        let ctx = &ui.ctx().clone();
        self.settle_history_delete_if(Instant::now(), true);
        // A delete that failed (here, in `logic`, or when another delete
        // committed it) puts its row back with the reason.
        self.restore_failed_history_delete(&mut model);
        self.sync_undo(&mut model);
        model.in_memory = self.memory.status().stored();
        if let Some(pending) = &self.history_pending_delete {
            // Wake when the toast expires so the delete commits on time.
            ctx.request_repaint_after(pending.deadline.saturating_duration_since(Instant::now()));
        }
        // Native close closes (History holds no typed work to protect).
        let native_close = self.take_native_close(ctx) && !model.has_modal();
        // Keyboard commands were taken out of the raw input before this
        // pass (`keys::route_keys`), so no widget acts on their keys. They
        // are *resolved* after the widgets ran: the search field has then
        // applied this batch's text and the selection follows it, so an
        // Enter typed right after the last character copies the entry
        // that query selects, not the one before it.
        let commands = self.take_commands();
        let click_outcome = crate::ui::history::draw(ui, &mut model);
        // Banner is one-shot per session — clear AFTER the first draw
        // renders it, so subsequent frames don't re-render it.
        model.show_corruption_banner = false;
        let mut outcome = native_close.then_some(HistoryOutcome::Close);
        // Esc that only clears the search is still a command: a held Esc
        // must not go on to close History (committing a pending delete).
        let escaped = commands
            .iter()
            .any(|c| matches!(c, super::keys::Command::History(HistoryCommand::Escape)));
        if !commands.is_empty() {
            for command in commands {
                let super::keys::Command::History(command) = command else {
                    continue;
                };
                let o = crate::ui::history::apply_command(ctx, &mut model, command);
                outcome = outcome.or(o);
            }
            // Selection / search focus changed after painting: show it.
            ctx.request_repaint();
        }
        let outcome = outcome.or(click_outcome);
        if outcome.is_none() && escaped {
            let _ = self.execute(ctx);
        }
        if outcome.is_some() && !self.execute(ctx) {
            // Another command already ran this pass.
            self.app_state = super::AppState::ShowingHistory { model };
            return;
        }

        match outcome {
            Some(HistoryOutcome::Close) => {
                self.dismiss_history_to_idle(ctx);
            }
            Some(HistoryOutcome::CopyResult(id)) => {
                let text = model
                    .entries
                    .iter()
                    .find(|e| e.id == id)
                    .and_then(|e| e.result.as_ref())
                    .map(|r| r.as_str().to_owned());
                match text.map(|t| self.copy_to_clipboard(&t)) {
                    Some(Ok(())) => self.dismiss_history_to_idle(ctx),
                    Some(Err(e)) => {
                        // B13: a failed copy keeps the window and the
                        // selection, with the reason inline.
                        model.status = Some(HistoryStatus::Error(format!("Couldn't copy: {e}")));
                        self.app_state = super::AppState::ShowingHistory { model };
                    }
                    None => {
                        model.status = Some(HistoryStatus::Error(
                            "This entry's text isn't stored.".into(),
                        ));
                        self.app_state = super::AppState::ShowingHistory { model };
                    }
                }
            }
            Some(HistoryOutcome::CopySource(id)) => {
                let text = model
                    .entries
                    .iter()
                    .find(|e| e.id == id)
                    .and_then(|e| e.source.as_ref())
                    .map(|s| s.as_str().to_owned());
                model.status = Some(match text.map(|t| self.copy_to_clipboard(&t)) {
                    Some(Ok(())) => HistoryStatus::Info("Source copied".into()),
                    Some(Err(e)) => HistoryStatus::Error(format!("Couldn't copy: {e}")),
                    None => HistoryStatus::Error("This entry's text isn't stored.".into()),
                });
                // Stay open; user may want to copy more.
                self.app_state = super::AppState::ShowingHistory { model };
            }
            Some(HistoryOutcome::Delete(id)) => {
                self.stage_history_delete(&mut model, id, Instant::now());
                self.app_state = super::AppState::ShowingHistory { model };
            }
            Some(HistoryOutcome::Undo) => {
                self.undo_history_delete(&mut model);
                self.app_state = super::AppState::ShowingHistory { model };
            }
            Some(HistoryOutcome::ClearAll) => {
                // Clear all removes the pending entry too.
                self.history_pending_delete = None;
                self.sync_undo(&mut model);
                model.status = None;
                if let Some(h) = self.history.as_ref() {
                    if let Err(e) = h.clear_all() {
                        tracing::warn!(error = %e, "history clear_all failed");
                        model.status = Some(HistoryStatus::Error(format!("Couldn't clear: {e}")));
                    }
                }
                self.refresh_history_model(&mut model);
                self.app_state = super::AppState::ShowingHistory { model };
            }
            Some(HistoryOutcome::OpenSettings) => {
                self.app_state = super::AppState::Idle;
                self.dispatch_open_settings(ctx);
            }
            None => {
                self.app_state = super::AppState::ShowingHistory { model };
            }
        }
    }

    /// The toast's state follows the pending batch.
    fn sync_undo(&self, model: &mut crate::ui::history::HistoryModel) {
        model.deleted_count = self
            .history_pending_delete
            .as_ref()
            .map_or(0, |p| p.entries.len());
        model.undo_available = model.deleted_count > 0;
    }

    /// Delete: the row disappears now (the next row is selected) and the
    /// toast offers Undo; the store delete waits for
    /// [`Self::settle_history_delete`]. A delete still pending (its toast
    /// is up) is not committed: this one joins its batch, the toast
    /// restarts and Undo restores both.
    pub(super) fn stage_history_delete(
        &mut self,
        model: &mut crate::ui::history::HistoryModel,
        id: i64,
        now: Instant,
    ) {
        model.status = None;
        // An expired toast is final before a new batch starts.
        self.settle_history_delete_if(now, true);
        self.restore_failed_history_delete(model);
        let filtered = crate::ui::history::filter_entries(&model.entries, &model.query);
        let next = filtered
            .iter()
            .position(|e| e.id == id)
            .and_then(|i| {
                filtered
                    .get(i + 1)
                    .or_else(|| i.checked_sub(1).and_then(|p| filtered.get(p)))
            })
            .map(|e| e.id);
        let Some(index) = model.entries.iter().position(|e| e.id == id) else {
            return;
        };
        let entry = model.entries.remove(index);
        let pending = self
            .history_pending_delete
            .get_or_insert_with(|| PendingDelete {
                entries: Vec::new(),
                deadline: now,
            });
        pending.entries.push((entry, index));
        pending.deadline = now + UNDO_WINDOW;
        self.sync_undo(model);
        if model.selected_id == Some(id) || model.selected_id.is_none() {
            model.selected_id = next;
        }
        crate::ui::history::ensure_visible_selection(model);
        model.scroll_to_selected = true;
    }

    /// Undo: every entry of the batch comes back where it was; the first
    /// one deleted is selected.
    pub(super) fn undo_history_delete(&mut self, model: &mut crate::ui::history::HistoryModel) {
        let Some(pending) = self.history_pending_delete.take() else {
            return;
        };
        let first = pending.entries.first().map(|(e, _)| e.id);
        pending.restore_into(&mut model.entries);
        if first.is_some() {
            model.selected_id = first;
        }
        model.scroll_to_selected = true;
        self.sync_undo(model);
        model.status = None;
    }

    /// Make a pending delete final if its toast expired or History is no
    /// longer open (closed, replaced, or blurred away to another view).
    /// Returns the store error, if the delete failed.
    pub(super) fn settle_history_delete(&mut self, now: Instant) -> Option<String> {
        let open = matches!(self.app_state, super::AppState::ShowingHistory { .. });
        if !open {
            // History closed before it could show a failure: say so.
            if self.history_failed_delete.take().is_some() {
                notify_delete_failed();
            }
        }
        self.settle_history_delete_if(now, open)
    }

    /// [`Self::settle_history_delete`] for a caller that knows whether
    /// History is open (its update loop has the state moved out).
    fn settle_history_delete_if(&mut self, now: Instant, open: bool) -> Option<String> {
        let pending = self.history_pending_delete.as_ref()?;
        if open && now < pending.deadline {
            return None;
        }
        self.commit_history_delete_with(open)
    }

    /// Delete the pending entry from the store now. A failure is never
    /// swallowed: the entry is kept as `history_failed_delete` so an open
    /// viewer puts its row back with the error
    /// ([`Self::restore_failed_history_delete`]); with History closed the
    /// user is notified (the row is back anyway on the next open, since
    /// the viewer re-queries the store).
    pub(super) fn commit_history_delete(&mut self) -> Option<String> {
        let open = matches!(self.app_state, super::AppState::ShowingHistory { .. });
        self.commit_history_delete_with(open)
    }

    /// [`Self::commit_history_delete`] for a caller that knows whether
    /// History stays open (its update loop has the state moved out).
    fn commit_history_delete_with(&mut self, open: bool) -> Option<String> {
        let pending = self.history_pending_delete.take()?;
        let h = self.history.as_ref()?;
        let mut failed = Vec::new();
        let mut message = None;
        for (entry, index) in pending.entries {
            let id = entry.id;
            match h.delete(id) {
                Ok(()) => tracing::info!(id, "history entry deleted"),
                Err(e) => {
                    tracing::warn!(error = %e, id, "history delete failed");
                    message.get_or_insert_with(|| e.to_string());
                    failed.push((entry, index));
                }
            }
        }
        let message = message?;
        if open {
            let failed = PendingDelete {
                entries: failed,
                deadline: pending.deadline,
            };
            // A failure still waiting to be shown keeps its rows too.
            match &mut self.history_failed_delete {
                Some((earlier, _)) => earlier.entries.extend(failed.entries),
                None => self.history_failed_delete = Some((failed, message.clone())),
            }
        } else {
            notify_delete_failed();
        }
        Some(message)
    }

    /// Put a row whose store delete failed back where it was, selected,
    /// with the error in the status line.
    pub(super) fn restore_failed_history_delete(
        &mut self,
        model: &mut crate::ui::history::HistoryModel,
    ) {
        let Some((failed, message)) = self.history_failed_delete.take() else {
            return;
        };
        let first = failed.entries.first().map(|(e, _)| e.id);
        failed.restore_into(&mut model.entries);
        if first.is_some() {
            model.selected_id = first;
        }
        model.scroll_to_selected = true;
        self.sync_undo(model);
        model.status = Some(crate::ui::history::HistoryStatus::Error(format!(
            "Couldn't delete: {message}"
        )));
    }

    fn refresh_history_model(&self, model: &mut crate::ui::history::HistoryModel) {
        if let Some(h) = self.history.as_ref() {
            match h.query(
                &crate::history::store::QueryFilter::default(),
                self.cfg.history.max_entries,
            ) {
                Ok(result) => {
                    model.entries = result.entries;
                    // A pending delete stays hidden until it's final.
                    if let Some(p) = &self.history_pending_delete {
                        model.entries.retain(|e| !p.contains(e.id));
                    }
                    if matches!(
                        result.health,
                        crate::history::store::HistoryHealth::Corrupt { .. }
                    ) {
                        self.history_disabled
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        model.show_corruption_banner = true;
                    }
                    crate::ui::history::ensure_visible_selection(model);
                }
                Err(e) => tracing::warn!(error = %e, "history re-query failed"),
            }
        }
    }

    pub(super) fn dismiss_history_to_idle(&mut self, ctx: &egui::Context) {
        // No resize here: the editor keeps its (user-resized) size while
        // hidden; the next transient state sends its own size and chrome
        // (`app/window.rs`).
        self.app_state = super::AppState::Idle;
        self.set_window_visible(ctx, false);
    }
}

/// History is closed: the failure is reported by notification (the row
/// is back on the next open, since the viewer re-queries the store).
/// Fixed text: the store error stays in the log, not the OS notification.
fn notify_delete_failed() {
    if let Err(e) = crate::notify::held_work(
        "History entry not deleted",
        "The entry couldn't be deleted. It is still in History.",
    ) {
        tracing::warn!(error = %e, "notification failed");
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::test_app;
    use super::super::{AppState, ClipApp};

    /// An app parked in `state`, with a glossary path that exists so
    /// nothing in the summon path has to touch a real store.
    fn app_in(state: AppState) -> (tempfile::TempDir, ClipApp) {
        let dir = tempfile::tempdir().unwrap();
        let glossary_path = dir.path().join("glossary.toml");
        std::fs::write(&glossary_path, "").unwrap();
        let mut app = test_app(glossary_path);
        app.app_state = state;
        (dir, app)
    }

    fn glossary_editor_with_unsaved_work(app: &ClipApp) -> AppState {
        let mut model = app.build_glossary_model();
        model.entries.push(crate::glossary::GlossaryEntry {
            source: "unsaved".into(),
            target: "work".into(),
            languages: vec!["*".into()],
            note: None,
        });
        AppState::ShowingGlossary { model }
    }

    #[test]
    fn summoning_history_does_not_clobber_the_open_glossary_editor() {
        let (_dir, mut app) = app_in(AppState::Idle);
        app.app_state = glossary_editor_with_unsaved_work(&app);

        app.summon_history(&egui::Context::default());

        match &app.app_state {
            AppState::ShowingGlossary { model } => assert!(
                model.dirty(),
                "the history viewer must not discard typed glossary entries"
            ),
            other => panic!("history replaced the glossary editor: {}", other.label()),
        }
    }

    #[test]
    fn summoning_history_does_not_clobber_the_open_settings_editor() {
        let (_dir, mut app) = app_in(AppState::Idle);
        let mut model = Box::new(app.build_settings_model());
        // Unsaved typing is what the open-work guard protects.
        model.cfg.provider.model.push_str("-edited");
        app.app_state = AppState::Settings { model };

        app.summon_history(&egui::Context::default());

        assert!(
            matches!(app.app_state, AppState::Settings { .. }),
            "the history viewer must not replace an open settings editor"
        );
    }

    #[test]
    fn summoning_history_from_idle_opens_the_viewer() {
        let (_dir, mut app) = app_in(AppState::Idle);

        app.summon_history(&egui::Context::default());

        assert!(matches!(app.app_state, AppState::ShowingHistory { .. }));
    }
}
