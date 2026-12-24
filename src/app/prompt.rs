//! Prompt windows — show, render, keyboard handling, size-confirm
//! modal, and translating overlay. Extracted from `app/mod.rs` Step 5
//! of the improvement plan.

use std::time::{Duration, Instant};

use egui::Key;

use crate::checks::{Level, Scope};
use crate::desktop_io::{CapturePurpose, SelectionSnapshot};
use crate::llm::templates::Templates;
use crate::translator::{Action, Phase};
use crate::ui::check::CheckView;
use crate::ui::translating::{ProgressView, Step};
use crate::ui::{custom_prompt as prompt_custom, prompt, result, size_confirm, translating};

use super::held::{HeldKind, HeldWork, Job, ProblemCause, Request};
use super::keys::{Command, KeyRest, PickerKey};
use super::pure;
use super::AppState;

impl super::ClipApp {
    pub(super) fn show_window(&mut self, ctx: &egui::Context) {
        self.load_clipboard_source();
        self.capture_previous_app();
        self.show_window_with_current_prompt_text(ctx);
    }

    /// The clipboard's plain text becomes the picker's source, marked
    /// against the clipboard as it is now.
    fn load_clipboard_source(&mut self) {
        self.prompt_model.forget_screen();
        self.prompt_model.notice = None;
        self.prompt_model.clipboard_offer = false;
        // Revision first, then text: a copy landing in between makes the
        // revision look stale, which errs on the side of holding.
        self.source_mark = super::held::ClipboardMark {
            revision: self.desktop_io.clipboard_revision(),
            print: None,
        };
        self.prompt_model.clipboard_text = self.snapshot_clipboard();
        self.prompt_model.source_kind = prompt::SourceKind::Clipboard;
        if self.source_mark.revision.is_none() {
            self.source_mark.print = Some(crate::desktop_io::ClipboardPrint::Text(
                self.prompt_model.clipboard_text.clone(),
            ));
        }
    }

    /// **Use clipboard text** on the empty fallback picker: an explicit
    /// choice to translate the clipboard after selection capture refused
    /// or failed. Armed like a normal clipboard summon (the previous app
    /// captured at summon stays the paste target).
    fn use_clipboard_text(&mut self, ctx: &egui::Context) {
        self.load_clipboard_source();
        self.show_window_with_current_prompt_text(ctx);
    }

    /// Read the selection for a shortcut.
    pub(super) fn capture(
        &mut self,
        purpose: CapturePurpose,
        copy_delay_ms: u64,
    ) -> Result<SelectionSnapshot, crate::error::TranslateError> {
        let copy_delay = Duration::from_millis(copy_delay_ms);
        let captured = self.desktop_io.capture_selection(purpose, copy_delay);
        self.captured_at = Some(std::time::Instant::now());
        captured
    }

    pub(super) fn show_window_from_selection(&mut self, ctx: &egui::Context) {
        self.prompt_model.forget_screen();
        self.prompt_model.notice = None;
        self.prompt_model.clipboard_offer = false;
        match self.capture(
            CapturePurpose::Picker,
            self.cfg.hotkey.selection.copy_delay_ms,
        ) {
            Ok(snapshot) => self.open_picker_with(ctx, snapshot),
            Err(e) => {
                // Fail closed, but never silently: nothing is armed
                // against the clipboard (the picker opens empty), and the
                // banner says why and how to go on. Opening the picker on
                // *every* failure also keeps held work reachable when the
                // tray is hidden and this is the only shortcut.
                // The clipboard's own plain text is offered, never armed:
                // **Use clipboard text** is an explicit choice.
                let offer = self
                    .desktop_io
                    .read_clipboard_text()
                    .is_ok_and(|t| !t.trim().is_empty());
                let notice = if matches!(e, crate::error::TranslateError::ClipboardNotPlain) {
                    tracing::info!("selection capture skipped: clipboard can't be put back");
                    self.keep_clipboard_notice(offer)
                } else {
                    tracing::warn!(error = %e, "selected text capture failed");
                    self.selection_failed_notice(&e, offer)
                };
                self.source_mark = self.capture_clipboard_mark();
                self.prompt_model.clipboard_text.clear();
                self.prompt_model.notice = Some(notice);
                self.prompt_model.clipboard_offer = offer;
                self.capture_previous_app();
                self.show_window_with_current_prompt_text(ctx);
            }
        }
    }

    /// The picker with captured text, which is marked against the
    /// clipboard as it is now.
    pub(super) fn open_picker_with(&mut self, ctx: &egui::Context, snapshot: SelectionSnapshot) {
        self.prompt_model.forget_screen();
        self.prompt_model.notice = None;
        self.prompt_model.clipboard_offer = false;
        self.prompt_model.clipboard_text = snapshot.selected_text;
        self.prompt_model.source_kind = if snapshot.last_highlighted {
            prompt::SourceKind::LastHighlighted
        } else if snapshot.maybe_unselected {
            prompt::SourceKind::MaybeUnselected
        } else {
            prompt::SourceKind::Selection
        };
        // The capture restored the previous clipboard; mark *that* so a
        // copy made later (e.g. while drafting Custom) counts.
        self.source_mark = self.capture_clipboard_mark();
        self.capture_previous_app();
        self.show_window_with_current_prompt_text(ctx);
    }

    /// Banner for a selected-text capture that failed for any reason other
    /// than a rich clipboard: what happened, then the way forward.
    pub(super) fn selection_failed_notice(
        &self,
        e: &crate::error::TranslateError,
        offer: bool,
    ) -> String {
        if matches!(
            e,
            crate::error::TranslateError::ProtectedField
                | crate::error::TranslateError::SelectionUnsupported(_)
        ) {
            // Selecting it again would change nothing.
            let why = crate::notify::capitalize(&e.to_string());
            return format!("{}.", why.trim_end_matches('.'));
        }
        if matches!(
            e,
            crate::error::TranslateError::AccessibilityPermissionDenied
        ) {
            return "No selected text was read, because clipt9n doesn't have the Accessibility \
                    permission. Turn it on in System Settings → Privacy & Security → Accessibility."
                .into();
        }
        format!(
            "No selected text was read ({}). Select the text and try again — {}",
            crate::notify::error_presentation(e),
            lowercase_first(&self.keep_clipboard_notice(offer))
        )
    }

    pub(super) fn replace_selection_inline(&mut self, ctx: &egui::Context) {
        match self.capture(
            CapturePurpose::Replace,
            self.cfg.hotkey.replace.copy_delay_ms,
        ) {
            // Not known to be selected now: the user sees it first, and
            // Enter does what this shortcut would have done, if it is in the
            // list.
            Ok(snapshot) if snapshot.last_highlighted => {
                let slot = pure::inline_slot(self.state.last_slot, &self.cfg);
                self.open_picker_with(ctx, snapshot);
                self.picker_focus = self.row_for_replace(slot);
                self.picker_starts_without_row = self.picker_focus.is_none();
            }
            Ok(snapshot) => {
                let slot = pure::inline_slot(self.state.last_slot, &self.cfg);
                let run = self.standard_run(slot);
                match run.as_ref().map(|run| (run, run.intent.clone())) {
                    Some((
                        run,
                        pure::Intent::Translate {
                            action,
                            action_label,
                            overlay_label,
                        },
                    )) => {
                        // The capture restored the previous clipboard:
                        // mark *that*, so a copy made while the request
                        // runs is never overwritten (or pasted over).
                        let mark = self.capture_clipboard_mark();
                        let request = Request {
                            action,
                            action_label,
                            overlay_label,
                        };
                        // The result of a long text is only copied, as after
                        // the picker.
                        let long = pure::requires_size_confirm(&snapshot.selected_text, &self.cfg);
                        let job = Job {
                            replaces: true,
                            review: long && self.prompt_model.review,
                            ..Job::new(run, request, snapshot.selected_text, mark)
                        };
                        self.send_selection(ctx, job, snapshot.target);
                    }
                    _ => {
                        tracing::warn!(
                            "replace_selection_inline: intent for slot {slot} is not inlineable"
                        );
                        let label = match slot {
                            8 => Some("Custom Prompt"),
                            _ => None,
                        };
                        if let Err(notify_err) =
                            crate::notify::inline_replace_not_inlineable(slot, label)
                        {
                            tracing::warn!(error = %notify_err, "notification failed");
                        }
                    }
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "replace selection inline text capture failed");
                if let Err(notify_err) = crate::notify::selection_capture_failed(&e) {
                    tracing::warn!(error = %notify_err, "notification failed");
                }
            }
        }
    }

    /// "To keep your clipboard intact, copy the text yourself (⌘C), then
    /// <a way back that exists>." — plus the **Use clipboard text** action
    /// when the picker offers it (`offer`).
    pub(super) fn keep_clipboard_notice(&self, offer: bool) -> String {
        let copy = if cfg!(target_os = "macos") {
            "⌘C"
        } else {
            "Ctrl+C"
        };
        let mut notice = match self.reopen_hint() {
            Some(then) => {
                format!(
                    "To keep your clipboard intact, copy the text yourself ({copy}), then {then}."
                )
            }
            None => format!("To keep your clipboard intact, copy the text yourself ({copy})."),
        };
        if offer {
            notice.push_str(" Or choose Use clipboard text to translate what it holds now.");
        }
        notice
    }

    /// How to bring the picker back, naming only controls that exist in
    /// this process: a registered shortcut (as written at launch) or the
    /// menu-bar icon while it's shown.
    pub(super) fn reopen_hint(&self) -> Option<String> {
        let hk = &self.startup_hotkeys;
        if self.prompt_hotkey_id.is_some() {
            let combo =
                crate::config::hotkey_combo_display(&hk.modifier, hk.option, hk.shift, &hk.key);
            return Some(format!("press {combo}"));
        }
        if self.tray.is_some() {
            return Some("open clipt9n from the menu bar".to_string());
        }
        self.selection_hotkey_id.is_some().then(|| {
            let s = &hk.selection;
            let combo = crate::config::hotkey_combo_display(&s.modifier, s.option, s.shift, &s.key);
            format!("press {combo} again")
        })
    }

    /// The empty picker's how-to line, from controls that exist.
    fn empty_hint(&self) -> String {
        let hk = &self.startup_hotkeys;
        if self.selection_hotkey_id.is_some() {
            let s = &hk.selection;
            let combo = crate::config::hotkey_combo_display(&s.modifier, s.option, s.shift, &s.key);
            return format!("Copy some text, or select text and press {combo}.");
        }
        match self.reopen_hint() {
            Some(then) => format!("Copy some text, then {then}."),
            None => "Copy some text first.".to_string(),
        }
    }

    pub(super) fn show_window_with_current_prompt_text(&mut self, ctx: &egui::Context) {
        self.prepare_picker();
        self.bring_to_front(ctx);
    }

    /// A new picker session for the text in the model, not visible yet.
    pub(super) fn prepare_picker(&mut self) {
        self.pending_preview = false;
        self.prompt_model.empty_hint = Some(self.empty_hint());
        self.fill_picker_rows();

        // Compute pair-agnostic glossary hits for the chip strip preview.
        // The translator applies pair scoping correctly at execute time;
        // this preview is informational only.
        let detected_iso3 = crate::glossary::detect_source_lang(&self.prompt_model.clipboard_text);
        let source_iso2 = detected_iso3
            .as_deref()
            .and_then(crate::glossary::iso3_to_iso2);
        self.prompt_model.detected_lang = source_iso2.map(String::from);
        let g = crate::glossary::Glossary::read_shared(&self.glossary);
        self.prompt_model.glossary_hits = g
            .preview_entries(
                &self.prompt_model.clipboard_text,
                source_iso2,
                &self.cfg.glossary,
            )
            .into_iter()
            .map(|e| prompt::GlossaryHit {
                source: e.source.clone(),
                target: e.target.clone(),
            })
            .collect();
        drop(g); // release the read lock before mutating other state.

        self.initial_focus_pending = true;
        // A new picker session: focus starts on the last-used slot.
        self.picker_focus = None;
        self.picker_starts_without_row = false;
        self.picker_search = prompt::Search::default();
        // State before visibility: `set_window_visible` sizes the window
        // for the state it is about to show.
        self.app_state = AppState::Showing;
    }

    pub(super) fn update_showing(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        // prompt_model was snapshotted at show_window(); we re-draw it each
        // frame against the same snapshot so the user sees a stable view
        // until they dismiss or pick a slot.
        //
        // On the first frame after summon, request_focus on the action the
        // user sent last (or row 1 by default). With focus pre-set,
        // Enter on that row directly fires Pick(n) via egui's built-in
        // Sense::click handling.
        //
        // Arrow-key navigation between slots uses egui's native spatial
        // focus system (ArrowUp/Down → find_widget_in_direction).  The
        // slot list uses a manually-scrolled clipped area (no ScrollArea)
        // so there is no invisible Sense::drag() widget below the last
        // slot to steal focus.
        // Back from Held work restores the slot that had focus.
        let focus_target = if self.initial_focus_pending {
            self.initial_focus_pending = false;
            let target = self.picker_focus.or_else(|| self.first_row());
            if target.is_none() {
                // Not on what had it in the last session either.
                if let Some(old) = ctx.memory(|m| m.focused()) {
                    ctx.memory_mut(|m| m.surrender_focus(old));
                }
            }
            target
        } else {
            None
        };
        // The way to held work doesn't come back here, and an edited text
        // would be gone. The next picker has it again.
        let held_label = if self.prompt_model.source_edited {
            None
        } else {
            self.held_button_label()
        };
        let caution = self.key_rest.as_ref().and_then(KeyRest::says);
        if caution.is_some() && caution != self.prompt_model.caution {
            // The newer of the two is shown.
            self.prompt_model.notice = None;
        }
        self.prompt_model.caution = caution;
        let mut focused_slot = None;
        // One command per pass; the picker's keys come routed out of the
        // input while it has the search field.
        let key = self.take_commands().into_iter().find_map(|c| match c {
            Command::Picker(key) => Some(key),
            Command::History(_) => None,
        });
        // With letters missing, the first match may not be what was meant.
        let missing = self.key_arming.late_focus.letters_may_be_missing();
        let typing = self.key_rest.as_ref().is_some_and(KeyRest::is_typing);
        self.picker_search.enter_selects = missing || typing;
        let key = match key {
            Some(PickerKey::RunFirst { .. }) if missing => {
                self.key_arming.late_focus.settled();
                // This Enter, still held, doesn't run the row either.
                let _ = self.execute(ctx);
                self.picker_search.enter_again = true;
                Some(PickerKey::IntoList)
            }
            key => key,
        };
        // With nothing selected yet, the arrow has nowhere to go from.
        let enters = self.picker_starts_without_row
            && ctx.memory(|m| m.focused().is_none())
            && ctx.input(|i| i.key_pressed(Key::ArrowDown));
        if enters {
            // To the first row, not on to the second.
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        }
        self.picker_search.into_list = enters || key == Some(PickerKey::IntoList);
        let searched = !self.picker_search.query.is_empty();
        let click = prompt::draw_searching(
            ui,
            &self.cfg,
            &self.prompt_model,
            held_label.as_deref(),
            &mut self.picker_search,
            focus_target,
            &mut focused_slot,
        );
        let routed = key.and_then(|key| self.picked_by_key(key));
        // The search was erased: Enter runs the row the picker opened on
        // again. Not while an input method composes, it needs the field.
        let composes = ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))));
        if searched && self.picker_search.query.is_empty() && !composes {
            self.key_arming.late_focus.settled();
            focused_slot = None;
            self.picker_focus = None;
            self.initial_focus_pending = true;
            ctx.request_repaint();
        }
        // Kept while focus sits elsewhere (the Held control, the Review
        // toggle): the last slot focused is the one to come back to.
        if focused_slot.is_some() {
            self.picker_focus = focused_slot;
        }
        // Shift+pick means "show the result in Review" instead of copying.
        // Read off the event that activated the pick — not the end-of-pass
        // modifier state, which has already lost a Shift released in the
        // same input batch.
        let (outcome, shift_held) = match (click, routed) {
            (Some(click), _) => (
                Some(click),
                crate::ui::widgets::activation_modifiers(ctx).shift,
            ),
            (None, Some((n, review))) => (Some(prompt::PromptOutcome::Pick(n)), review),
            (None, None) => match self.handle_keys_showing(ctx) {
                Some((key, modifiers)) => (Some(key), modifiers.shift),
                None => (None, false),
            },
        };
        // Every activation goes through the choke point first — also one
        // that keeps the picker (a rate-limited pick, the Review toggle),
        // so a held key can't send on a later repeat.
        let outcome = outcome.filter(|_| self.execute(ctx));
        // The search has taken its Enter out of the input.
        let enter = matches!(key, Some(PickerKey::RunFirst { .. }))
            || ctx.input(|i| i.key_pressed(Key::Enter));
        let outcome = outcome.filter(|outcome| self.is_meant(ctx, *outcome, enter));
        match outcome {
            Some(prompt::PromptOutcome::Pick(n)) => {
                // dispatch() may transition to any of the new states; restore
                // Showing only if dispatch didn't transition.
                self.app_state = AppState::Showing;
                // Shift forces review for this pick; it never turns the
                // session's "Review before copying" off.
                self.pending_preview =
                    (shift_held || self.prompt_model.review) && self.prompt_model.is_armed();
                self.dispatch(ctx, n);
            }
            Some(prompt::PromptOutcome::Cancel) => {
                if self.back_from_screen_problem() {
                    self.app_state = AppState::Showing;
                } else {
                    self.dismiss_to_idle(ctx);
                }
            }
            Some(prompt::PromptOutcome::OpenHeld) => self.open_held_list(true),
            Some(prompt::PromptOutcome::ClearSearch) => {
                self.app_state = AppState::Showing;
                self.picker_search = prompt::Search::default();
                self.key_arming.late_focus.settled();
                // Back to the row it opened on.
                self.picker_focus = None;
                self.initial_focus_pending = true;
                ctx.request_repaint();
            }
            Some(prompt::PromptOutcome::UseClipboard) => {
                self.app_state = AppState::Showing;
                self.use_clipboard_text(ctx);
            }
            Some(prompt::PromptOutcome::Screen(action)) => {
                self.app_state = AppState::Showing;
                self.on_screen_action(ctx, action);
            }
            Some(prompt::PromptOutcome::EditSource) => self.edit_screen_text(),
            Some(prompt::PromptOutcome::SetReview(on)) => {
                self.prompt_model.review = on;
                self.app_state = AppState::Showing;
            }
            None => {
                self.app_state = AppState::Showing;
            }
        }
    }

    /// Whether what was done in the picker counts. While the user may be
    /// typing for another app, a key only chooses, see [`KeyRest`].
    fn is_meant(
        &mut self,
        ctx: &egui::Context,
        outcome: prompt::PromptOutcome,
        enter: bool,
    ) -> bool {
        use prompt::PromptOutcome::{Cancel, ClearSearch, Pick, SetReview};
        let Some(rest) = &mut self.key_rest else {
            return true;
        };
        if matches!(outcome, Cancel | ClearSearch | SetReview(_)) || rest.runs(outcome, enter) {
            return true;
        }
        if let Pick(slot) = outcome {
            self.picker_focus = Some(slot);
            self.initial_focus_pending = true;
        }
        // To say so.
        ctx.request_repaint();
        false
    }

    pub(super) fn update_entering_custom(
        &mut self,
        ui: &mut egui::Ui,
        mut model: prompt_custom::CustomPromptModel,
    ) {
        let ctx = &ui.ctx().clone();
        // Refresh clipboard text in case the user pasted something else
        // between summoning and entering custom mode. Cheap.
        if model.clipboard_text != self.prompt_model.clipboard_text {
            model.clipboard_text = self.prompt_model.clipboard_text.clone();
        }

        // Shortcuts route before the text widget runs (it would otherwise
        // see the ⌘↵ press first).
        let key_outcome = self.handle_keys_entering_custom(ctx, &model);
        let click = prompt_custom::draw(ui, &mut model);
        // Every activation goes through the choke point (`update_showing`).
        let (click, key_outcome) =
            if (click.is_some() || key_outcome.is_some()) && !self.execute(ctx) {
                (None, None)
            } else {
                (click, key_outcome)
            };

        // Apply preset click before dispatch so the user sees the chip's
        // text in the textarea even if they then press Esc.
        if let Some(prompt_custom::CustomPromptOutcome::PresetPicked(i)) = click {
            model.apply_preset(i);
            self.app_state = AppState::EnteringCustom { model };
            return;
        }

        let submit = matches!(click, Some(prompt_custom::CustomPromptOutcome::Submit))
            || key_outcome == Some(super::CustomKey::Submit);
        let cancel = key_outcome == Some(super::CustomKey::Cancel)
            || matches!(click, Some(prompt_custom::CustomPromptOutcome::Close));

        if cancel {
            self.dismiss_to_idle(ctx);
            return;
        }
        if submit && prompt_custom::submit_enabled(&model.instruction) {
            let instruction = model.instruction.trim().to_string();
            let action = Action::Custom { instruction };
            let run = match &model.run {
                Some(run) => run.as_ref().clone(),
                None => self.standard_run(8).expect("Custom is a standard action"),
            };
            let request = Request {
                action_label: run
                    .name
                    .clone()
                    .unwrap_or_else(|| pure::action_label_for(&action, &run.cfg)),
                overlay_label: run
                    .name
                    .as_deref()
                    .map(crate::actions::overlay_label)
                    .unwrap_or_else(|| pure::overlay_label_for(&action)),
                action,
            };
            let job = self.job_for_current_source(&run, request, model.review);
            // The draft rides along: Cancel on a size-confirm returns here.
            self.submit_job(ctx, job, Some(model), None);
            return;
        }
        // Otherwise stay in EnteringCustom with the (possibly mutated) model.
        self.app_state = AppState::EnteringCustom { model };
    }

    pub(super) fn update_confirming_size(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let AppState::ConfirmingSize {
            job,
            char_count,
            preview,
            parts,
            retry_of,
            ..
        } = &self.app_state
        else {
            return;
        };
        let model = size_confirm::SizeConfirmModel {
            char_count: *char_count,
            preview: preview.clone(),
            action_label: job.action_label.clone(),
            // Destination stated up front, for fresh sends and retries.
            destination: job.origin.clone(),
            review: job.review,
            source: self.prompt_model.source_kind,
            replaces: job.replaces,
            large: pure::requires_size_confirm(&job.source_text, &self.cfg),
            parts: *parts,
            origin_change: retry_origin_change(job, retry_of.as_deref()),
            confirm_id: self.size_confirm_seq,
        };
        // Click takes priority over key: when a button is Tab-focused and
        // the user presses Enter, egui's button click handler fires the
        // focused button's outcome; only fall back to global Esc/Enter
        // shortcuts when no button consumed the keystroke.
        let click = size_confirm::draw(ui, &model);
        let key = if ctx.input(|i| i.key_pressed(Key::Escape)) {
            Some(size_confirm::SizeConfirmOutcome::Cancel)
        } else if crate::ui::widgets::unowned_enter(ctx)
            // Enter sends only what Send would: never while the
            // destination sentence is out of view.
            && size_confirm::destination_visible(ctx, model.confirm_id)
        {
            Some(size_confirm::SizeConfirmOutcome::Confirm)
        } else {
            None
        };
        if let Some(outcome) = click.or(key).filter(|_| self.execute(ctx)) {
            self.apply_size_confirm(ctx, outcome);
        }
    }

    /// Effects of the size-confirm, separated from drawing for tests.
    pub(super) fn apply_size_confirm(
        &mut self,
        ctx: &egui::Context,
        outcome: size_confirm::SizeConfirmOutcome,
    ) {
        let AppState::ConfirmingSize {
            job,
            custom_draft,
            retry_of,
            ..
        } = std::mem::replace(&mut self.app_state, AppState::Idle)
        else {
            return;
        };
        match outcome {
            size_confirm::SizeConfirmOutcome::Confirm => {
                self.start_translation(ctx, job, retry_of);
            }
            size_confirm::SizeConfirmOutcome::Cancel => {
                if let Some(mut model) = custom_draft {
                    // Back to the editor, draft intact, typing where it
                    // left off: the instruction field takes focus (and
                    // scrolls into view) again.
                    model.focus_textarea_next_frame = true;
                    self.app_state = AppState::EnteringCustom { model };
                    return;
                }
                if let Some(item) = retry_of {
                    self.hold(*item);
                } else if self.is_screen_job(&job) {
                    self.show_picker_again(ctx);
                    return;
                }
                self.dismiss_to_idle(ctx);
            }
        }
    }

    pub(super) fn update_translating(
        &mut self,
        ui: &mut egui::Ui,
        gen: u64,
        job: Job,
        started_at: std::time::Instant,
        visible: bool,
        retry_of: Option<Box<HeldWork>>,
    ) {
        let ctx = &ui.ctx().clone();
        // Tighter repaint cadence so the bar animates smoothly; with
        // Reduce Motion there is no animation, but the elapsed time still
        // ticks once a second.
        ctx.request_repaint_after(translating_repaint_interval(self.reduced_motion));

        let model = translating::TranslatingModel {
            overlay_label: job.overlay_label.clone(),
            provider_model: provider_model(&job.cfg),
            elapsed: started_at.elapsed(),
            reduced_motion: self.reduced_motion,
            progress: progress_view(&job, &self.templates, Instant::now()),
        };
        let click = translating::draw(ui, &model);
        let cancelled_by_key = ctx.input(|i| i.key_pressed(Key::Escape));

        self.app_state = AppState::Translating {
            gen,
            job,
            started_at,
            visible,
            retry_of,
        };
        if (click == Some(translating::TranslatingOutcome::Cancel) || cancelled_by_key)
            && self.execute(ctx)
        {
            self.cancel_translation(ctx);
        }
    }

    /// A running inline replacement, summoned into view: progress and
    /// Cancel. Nothing here touches its paste target.
    pub(super) fn update_translating_inline(
        &mut self,
        ui: &mut egui::Ui,
        gen: u64,
        job: Job,
        started_at: std::time::Instant,
        target: crate::desktop_io::DesktopTarget,
        visible: bool,
    ) {
        let ctx = &ui.ctx().clone();
        ctx.request_repaint_after(translating_repaint_interval(self.reduced_motion));
        let model = translating::TranslatingModel {
            overlay_label: job.action_label.clone(),
            provider_model: provider_model(&job.cfg),
            elapsed: started_at.elapsed(),
            reduced_motion: self.reduced_motion,
            progress: progress_view(&job, &self.templates, Instant::now()),
        };
        let click = translating::draw(ui, &model);
        let cancelled_by_key = ctx.input(|i| i.key_pressed(Key::Escape));
        self.app_state = AppState::TranslatingInline {
            gen,
            job,
            started_at,
            target,
            visible,
        };
        if (click == Some(translating::TranslatingOutcome::Cancel) || cancelled_by_key)
            && self.execute(ctx)
        {
            self.cancel_translation(ctx);
        }
    }

    /// Cancel the running job (picker or inline). Bumping the generation
    /// drops its outcome on arrival. A retried Problem goes back to held
    /// work; any other job becomes one if parts of it are finished, because
    /// these are paid for.
    pub(super) fn cancel_translation(&mut self, ctx: &egui::Context) {
        let state = std::mem::replace(&mut self.app_state, AppState::Idle);
        let (gen, job, visible, retry_of) = match state {
            AppState::Translating {
                gen,
                job,
                visible,
                retry_of,
                ..
            } => (gen, job, visible, retry_of),
            AppState::TranslatingInline {
                gen, job, visible, ..
            } => {
                let replaces = true;
                (gen, Job { replaces, ..job }, visible, None)
            }
            other => {
                self.app_state = other;
                return;
            }
        };
        self.dispatch_gen = pure::next_gen(self.dispatch_gen);
        // Stop the worker itself, not just its outcome: a Retry-After or
        // backoff sleep must not wake up and send the text again.
        self.abort_job();
        tracing::info!(
            cancelled_gen = gen,
            new_gen = self.dispatch_gen,
            "user cancelled translation"
        );
        if let Some(item) = retry_of {
            self.hold(*item);
        } else if job.finished_parts().is_some() {
            let kind = HeldKind::Problem {
                cause: ProblemCause::Stopped,
                repair_only: false,
            };
            let item = self.held_item(job, kind);
            self.present_or_hold(ctx, item, None, visible, "Stopped");
            return;
        } else if self.is_screen_job(&job) {
            self.show_picker_again(ctx);
            return;
        }
        self.dismiss_to_idle(ctx);
    }

    pub(super) fn update_showing_result(
        &mut self,
        ui: &mut egui::Ui,
        item: HeldWork,
        banner: Option<String>,
    ) {
        let ctx = &ui.ctx().clone();
        let Some(text) = item.text() else {
            self.show_item(item, banner);
            return;
        };
        let model = result::ResultModel {
            original: matches!(item.kind, HeldKind::Original),
            result_text: text.to_string(),
            action_label: item.job.action_label.clone(),
            source_char_count: item.job.source_text.chars().count(),
            source_text: item.job.source_text.clone(),
            banner: banner.clone(),
            check: match &item.kind {
                HeldKind::Result { findings, .. } => CheckView::new(findings),
                _ => None,
            },
            item_id: item.id,
        };
        let click = result::draw(ui, &model);
        // Esc is never destructive: the result goes to Held work. Enter
        // copies only when no focused control (Source, a button) owns it.
        let key = if ctx.input(|i| i.key_pressed(Key::Escape)) {
            Some(result::ResultOutcome::Later)
        } else if result::copy_enabled(ctx) && crate::ui::widgets::unowned_enter(ctx) {
            // Enter copies only once the result is actually visible.
            Some(result::ResultOutcome::Copy)
        } else {
            None
        };
        self.app_state = AppState::ShowingResult { item, banner };
        // `execute` even when the view stays (a failed Copy): the key is
        // disarmed, so a held Enter doesn't retry the copy on repeat.
        if let Some(outcome) = click.or(key).filter(|_| self.execute(ctx)) {
            self.apply_result_outcome(ctx, outcome);
        }
    }

    /// Effects of the Review result window, separated from drawing.
    pub(super) fn apply_result_outcome(
        &mut self,
        ctx: &egui::Context,
        outcome: result::ResultOutcome,
    ) {
        match outcome {
            result::ResultOutcome::Later => self.later(ctx),
            result::ResultOutcome::Discard => {
                tracing::info!("result discarded");
                self.dismiss_to_idle(ctx);
            }
            result::ResultOutcome::Copy => {
                if let AppState::ShowingResult { item, .. } =
                    std::mem::replace(&mut self.app_state, AppState::Idle)
                {
                    self.copy_result(ctx, item);
                }
            }
        }
    }

    /// The row a routed key runs, and whether it opens Review: looked up in
    /// the rows on screen after the field took this pass's text.
    fn picked_by_key(&self, key: PickerKey) -> Option<(u8, bool)> {
        let search = &self.picker_search;
        let (at, review) = match key {
            PickerKey::Run { n, review } => (usize::from(n) - 1, review),
            // Erased in this very pass: the row that gets the focus back.
            PickerKey::RunFirst { review } if search.query.is_empty() => {
                return Some((self.first_row()?, review));
            }
            PickerKey::RunFirst { review } => (search.is_active().then_some(0)?, review),
            PickerKey::IntoList => return None,
        };
        let row = *search.shown.get(at).filter(|_| at < 9)?;
        Some((u8::try_from(row + 1).ok()?, review))
    }

    /// The row the picker starts on.
    fn first_row(&self) -> Option<u8> {
        let row = self.prompt_model.last_slot.unwrap_or(1);
        (!self.picker_starts_without_row).then_some(row)
    }

    /// The picker's own keys, with the modifiers of the event that fired.
    fn handle_keys_showing(
        &self,
        ctx: &egui::Context,
    ) -> Option<(prompt::PromptOutcome, egui::Modifiers)> {
        ctx.input(|i| {
            if i.key_pressed(Key::Escape) {
                let outcome = if self.picker_search.query.is_empty() {
                    prompt::PromptOutcome::Cancel
                } else {
                    prompt::PromptOutcome::ClearSearch
                };
                return Some((outcome, i.modifiers));
            }
            // No global Enter handler: a slot row is focused after
            // show_window (initial_focus_pending), or none is meant, and egui's Sense::click
            // handling fires the focused row's clicked() on Enter. The
            // digits run the first nine rows directly.
            for (key, n) in [
                (Key::Num1, 1u8),
                (Key::Num2, 2),
                (Key::Num3, 3),
                (Key::Num4, 4),
                (Key::Num5, 5),
                (Key::Num6, 6),
                (Key::Num7, 7),
                (Key::Num8, 8),
                (Key::Num9, 9),
            ] {
                if !self.prompt_model.is_armed() || prompt::searchable(&self.prompt_model) {
                    break;
                }
                // The physical key when reported: Shift+1 arrives as
                // logical `!` on physical `1` (and is a Review pick).
                let press = i.events.iter().find_map(|e| match e {
                    egui::Event::Key {
                        key: k,
                        physical_key,
                        pressed: true,
                        modifiers,
                        ..
                    } if super::keys::key_id(*k, *physical_key) == key => Some(*modifiers),
                    _ => None,
                });
                if let Some(modifiers) = press {
                    return Some((prompt::PromptOutcome::Pick(n), modifiers));
                }
            }
            None
        })
    }

    fn handle_keys_entering_custom(
        &self,
        ctx: &egui::Context,
        _model: &prompt_custom::CustomPromptModel,
    ) -> Option<super::CustomKey> {
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            return Some(super::CustomKey::Cancel);
        }
        // Cmd+Enter (macOS) or Ctrl+Enter (Linux/Windows) submits — from
        // the instruction field, not over a focused button or checkbox.
        crate::ui::widgets::take_command_enter(ctx).then_some(super::CustomKey::Submit)
    }
}

/// "OpenAI · gpt-5": what a progress window says a request runs on.
pub(super) fn provider_model(cfg: &crate::config::Config) -> String {
    format!(
        "{} · {}",
        translating::provider_display(&cfg.provider.kind),
        cfg.provider.model
    )
}

/// Letters from which on a single request is worth a progress bar.
const BAR_FROM: usize = 1_000;

/// How far `job` is, for its progress window.
pub(super) fn progress_view(job: &Job, templates: &Templates, now: Instant) -> ProgressView {
    let progress = job.parts.progress();
    let step = match progress.phase {
        Phase::Waiting { until } if until > now => Step::Waiting {
            seconds: (until - now).as_secs_f32().ceil() as u64,
        },
        Phase::Again => Step::Again,
        Phase::Working | Phase::Waiting { .. } => Step::Working,
    };
    let part = (progress.parts > 1).then_some((progress.part, progress.parts));
    // Nobody knows how long the result of an own instruction gets.
    let level = Scope::of(&job.action, templates, None, Vec::new()).level;
    let known = !matches!(level, Level::OwnTemplate | Level::Custom);
    let long = job.source_text.chars().nth(BAR_FROM - 1).is_some();
    ProgressView {
        step,
        part,
        fraction: (known && long).then_some(progress.fraction),
    }
}

/// `(previous, now)` when `job` retries a held Problem whose routing
/// identity changed since it failed — provider, normalized base URL (two
/// tenants on one gateway share an origin) or credential — described so
/// the difference shows.
pub(super) fn retry_origin_change(
    job: &Job,
    retry_of: Option<&HeldWork>,
) -> Option<(String, String)> {
    let item = retry_of?;
    let (was, now) = (&item.job.connection, &job.connection);
    if was == now && item.job.origin == job.origin {
        return None;
    }
    Some((
        endpoint_label(&item.job, was, now),
        endpoint_label(job, now, was),
    ))
}

/// One side of a connection change: the base URL (the origin when it
/// has none), with the provider and the key source when those differ
/// from `other`.
pub(super) fn endpoint_label(
    job: &Job,
    this: &crate::config::ConnectionId,
    other: &crate::config::ConnectionId,
) -> String {
    let mut label = if this.base_url.is_empty() {
        job.origin.clone()
    } else {
        this.base_url.clone()
    };
    if this.provider != other.provider {
        label.push_str(&format!(" ({})", this.provider));
    }
    if (this.storage.as_str(), this.credential.as_str())
        != (other.storage.as_str(), other.credential.as_str())
    {
        label.push_str(&format!(" with the key from {}", key_source(this)));
    }
    label
}

fn key_source(c: &crate::config::ConnectionId) -> String {
    match c.storage.as_str() {
        "keychain" => format!("Keychain item {}", c.credential),
        "file" => format!("file {}", c.credential),
        _ => format!("${}", c.credential),
    }
}

/// "To keep…" → "to keep…" (for joining sentences).
fn lowercase_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// How soon Translating repaints: the animation tick, or — with Reduce
/// Motion (no spinner) — once a second for the elapsed time.
pub(super) fn translating_repaint_interval(reduced_motion: bool) -> Duration {
    if reduced_motion {
        Duration::from_secs(1)
    } else {
        Duration::from_millis(translating::TICK_MS)
    }
}
