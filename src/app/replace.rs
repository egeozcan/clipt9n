//! What becomes of the result of an inline replacement: written in place,
//! pasted, copied or held. Every outcome but a confirmed one is told to the
//! user, and the original text stays within reach.

use std::time::Duration;

use super::held::{HeldKind, Job};
use crate::desktop_io::{
    same_text, DesktopTarget, PasteDisposition, SelectionCheck, SelectionSnapshot,
};
use crate::notify::Replacement;
use crate::platform::{NativeWrite, NoWrite};
use crate::translator::Action;
use crate::ui::result::CLIPBOARD_CHANGED;

impl super::ClipApp {
    /// Put `text` in place of the captured selection if that is safe,
    /// otherwise on the clipboard, otherwise into held work. Returns what
    /// happened; the caller tells the user.
    pub(super) fn deliver_replacement(
        &mut self,
        mut job: Job,
        text: String,
        target: &DesktopTarget,
    ) -> Replacement {
        if same_text(&text, &job.source_text) {
            self.schedule_history_insert(&job, &text);
            return Replacement::NothingToChange {
                action: job.action_label,
            };
        }
        match self
            .desktop_io
            .write_selection(target, &job.source_text, &text)
        {
            NativeWrite::Replaced => {
                // The clipboard was never involved, whatever is on it now.
                self.schedule_history_insert(&job, &text);
                self.last_replaced = Some(job.source_text);
                return Replacement::InPlace;
            }
            NativeWrite::Unconfirmed => return self.keep_original(job, text),
            NativeWrite::NotWritten => {}
        }
        // From here on the result goes through the clipboard: never over a
        // copy the user made while the request ran.
        if !self.clipboard_unchanged(&job.clipboard_mark) {
            return self.hold_replacement(job, text, CLIPBOARD_CHANGED);
        }
        let copy_delay = Duration::from_millis(self.cfg.hotkey.replace.copy_delay_ms);
        let check = self
            .desktop_io
            .check_selection(target, &job.source_text, copy_delay);
        if check.selection == SelectionCheck::ClipboardChanged {
            return self.hold_replacement(job, text, CLIPBOARD_CHANGED);
        }
        // Only the check's own change is let through. Whatever else has
        // moved the clipboard meanwhile is a copy of the user.
        if check.put_back_at.is_some() {
            job.clipboard_mark.revision = check.put_back_at;
        }
        if let Err(reason) = self.write_result_if_unchanged(&job.clipboard_mark, &text) {
            return self.hold_replacement(job, text, reason);
        }
        self.schedule_history_insert(&job, &text);
        match check.selection {
            SelectionCheck::Same => {}
            SelectionCheck::No(why) => return Replacement::NotHere(why),
            SelectionCheck::Different | SelectionCheck::ClipboardChanged => {
                return Replacement::Changed;
            }
        }
        match self
            .desktop_io
            .paste_if_target_current(target, &job.source_text)
        {
            Ok(PasteDisposition::Confirmed) => {
                self.last_replaced = Some(job.source_text);
                Replacement::Pasted { hint: false }
            }
            Ok(PasteDisposition::Pasted) => {
                self.last_replaced = Some(job.source_text);
                let hint = target
                    .app_key()
                    .is_none_or(|app| self.paste_hinted.insert(app));
                Replacement::Pasted { hint }
            }
            Ok(PasteDisposition::NotAccepted) => {
                // It may still arrive.
                self.last_replaced = Some(job.source_text);
                Replacement::NotAccepted
            }
            Ok(PasteDisposition::TargetChanged) => Replacement::Changed,
            Ok(PasteDisposition::Unsupported) => Replacement::NotHere(NoWrite::Unsafe),
            Err(error) => {
                tracing::error!(%error, "paste keystroke failed");
                Replacement::NotHere(NoWrite::Unsafe)
            }
        }
    }

    /// The app may or may not have taken the text, and may have changed
    /// it: the original is kept until the user lets go of it.
    fn keep_original(&mut self, job: Job, text: String) -> Replacement {
        let original = self.held_item(job.clone(), HeldKind::Original);
        self.hold(original);
        match self.write_result_if_unchanged(&job.clipboard_mark, &text) {
            Ok(()) => {
                self.schedule_history_insert(&job, &text);
                Replacement::Unconfirmed {
                    result_copied: true,
                }
            }
            Err(reason) => {
                self.hold_replacement(job, text, reason);
                Replacement::Unconfirmed {
                    result_copied: false,
                }
            }
        }
    }

    fn hold_replacement(&mut self, job: Job, text: String, reason: &'static str) -> Replacement {
        let action = job.action_label.clone();
        let kind = HeldKind::Result {
            text,
            reason: Some(reason.to_string()),
        };
        let item = self.held_item(job, kind);
        self.hold(item);
        Replacement::Held { action, reason }
    }

    /// Tray "Copy last replaced text".
    pub(super) fn copy_last_replaced(&mut self) {
        let Some(original) = &self.last_replaced else {
            return;
        };
        if let Err(error) = self.desktop_io.write_clipboard(original) {
            tracing::warn!(%error, "copying the last replaced text failed");
            if let Err(e) = crate::notify::original_not_copied() {
                tracing::warn!(error = %e, "notification failed");
            }
        }
    }

    /// A selection over the size threshold is never sent without asking.
    /// The question takes the focus away from the selection, so its result
    /// can only be copied: from here on it is an ordinary picker job.
    pub(super) fn confirm_large_replacement(
        &mut self,
        ctx: &egui::Context,
        snapshot: SelectionSnapshot,
        slot: u8,
        action: Action,
        action_label: String,
        overlay_label: String,
    ) {
        self.open_picker_with(ctx, snapshot);
        let review = self.prompt_model.review;
        let job = self.job_for_current_source(slot, action, action_label, overlay_label, review);
        self.submit_job(ctx, job, None, None);
        if matches!(self.app_state, super::AppState::ConfirmingSize { .. }) {
            self.replace_confirm = Some(self.size_confirm_seq);
        }
    }
}

#[cfg(test)]
mod tests;
