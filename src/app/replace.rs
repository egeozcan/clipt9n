//! What becomes of the result of an inline replacement: written in place,
//! pasted, copied or held. Every outcome but a confirmed one is told to the
//! user, and the original text stays within reach.

use std::time::Duration;

use super::held::{HeldKind, Job};
use crate::desktop_io::{
    same_text, Checked, DesktopTarget, PasteDisposition, SelectionCheck, SelectionSnapshot,
};
use crate::notify::Replacement;
use crate::platform::selection::with_lf;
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
        if same_text(text.trim(), job.source_text.trim()) {
            self.schedule_history_insert(&job, &text);
            return Replacement::NothingToChange {
                action: job.action_label,
            };
        }
        let in_place = as_in(&job.source_text, &text, target.has_paragraphs());
        let refused = match self
            .desktop_io
            .write_selection(target, &job.source_text, &in_place)
        {
            NativeWrite::Replaced => {
                // The clipboard was never involved, whatever is on it now.
                self.schedule_history_insert(&job, &text);
                self.last_replaced = Some(job.source_text);
                return Replacement::InPlace;
            }
            NativeWrite::Unconfirmed => return self.keep_original(job, text),
            NativeWrite::Refused(why) => Some(why),
            NativeWrite::NotWritten => None,
        };
        // From here on the result goes through the clipboard: never over a
        // copy the user made while the request ran.
        if !self.clipboard_unchanged(&job.clipboard_mark) {
            return self.hold_replacement(job, text, CLIPBOARD_CHANGED);
        }
        let copy_delay = Duration::from_millis(self.cfg.hotkey.replace.copy_delay_ms);
        let check = match refused {
            Some(why) => Checked {
                selection: SelectionCheck::No(why),
                put_back_at: None,
            },
            None => self
                .desktop_io
                .check_selection(target, &job.source_text, copy_delay),
        };
        if check.selection == SelectionCheck::ClipboardChanged {
            return self.hold_replacement(job, text, CLIPBOARD_CHANGED);
        }
        // Only the check's own change is let through. Whatever else has
        // moved the clipboard meanwhile is a copy of the user.
        if check.put_back_at.is_some() {
            job.clipboard_mark.revision = check.put_back_at;
        }
        // Only what is pasted needs the space around it.
        let to_copy = match check.selection {
            SelectionCheck::Same => &in_place,
            _ => &text,
        };
        if let Err(reason) = self.write_result_if_unchanged(&job.clipboard_mark, to_copy) {
            return self.hold_replacement(job, text, reason);
        }
        let not_pasted = match check.selection {
            SelectionCheck::Same => None,
            SelectionCheck::No(why) => Some(Replacement::NotHere(why)),
            SelectionCheck::Different | SelectionCheck::ClipboardChanged => {
                Some(Replacement::Changed)
            }
        };
        if let Some(outcome) = not_pasted {
            self.schedule_history_insert(&job, &text);
            return outcome;
        }
        let written = self.capture_clipboard_mark();
        let pasted =
            self.desktop_io
                .paste_if_target_current(target, &job.source_text, written.revision);
        if matches!(pasted, Ok(PasteDisposition::ClipboardChanged)) {
            return self.hold_replacement(job, text, CLIPBOARD_CHANGED);
        }
        self.schedule_history_insert(&job, &text);
        let sent = matches!(
            pasted,
            Ok(PasteDisposition::Confirmed
                | PasteDisposition::Sent
                | PasteDisposition::NotAccepted)
        );
        if !sent && in_place != text {
            // Now it is for the user to paste. After a paste it stays as it
            // is, because the app may still be about to read it.
            let _ = self.write_result_if_unchanged(&written, &text);
        }
        match pasted {
            Ok(PasteDisposition::Confirmed) => {
                self.last_replaced = Some(job.source_text);
                Replacement::Pasted
            }
            Ok(PasteDisposition::Sent) => {
                self.last_replaced = Some(job.source_text);
                let hint = target
                    .app_key()
                    .is_none_or(|app| self.paste_hinted.insert(app));
                Replacement::PasteSent { hint }
            }
            Ok(PasteDisposition::NotAccepted) => {
                // It may still arrive.
                self.last_replaced = Some(job.source_text);
                Replacement::NotAccepted
            }
            Ok(PasteDisposition::ClipboardInUse) => Replacement::ClipboardInUse,
            Ok(PasteDisposition::TargetChanged | PasteDisposition::ClipboardChanged) => {
                Replacement::Changed
            }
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

/// `text` with the white space that `source` has around it, and with its
/// kind of line breaks. A provider's reply comes without that space: in
/// place of a whole line it would be joined with the next one.
fn as_in(source: &str, text: &str, has_paragraphs: bool) -> String {
    let has_crlf = source.contains("\r\n");
    let source = with_lf(source);
    let after_start = source.trim_start();
    let start = &source[..source.len() - after_start.len()];
    let mut end = &after_start[after_start.trim_end().len()..];
    if has_paragraphs {
        // They are copied with an empty line after them, which would come
        // back as an empty paragraph.
        end = end.find('\n').map_or(end, |at| &end[..=at]);
    }
    let text = format!("{start}{}{end}", with_lf(text.trim()));
    if has_crlf {
        text.replace('\n', "\r\n")
    } else {
        text
    }
}

#[cfg(test)]
mod tests;
