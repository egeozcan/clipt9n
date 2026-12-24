//! Translation worker — spawn, outcome handling, history insertion.
//! Extracted from `app/mod.rs` Step 2 of the improvement plan.
//!
//! Completion follows the §5 state table: nothing a job produces is ever
//! dropped. A visible job shows its result (Review / Problem view); a
//! hidden one (blurred away) is copied automatically when that is safe or
//! held — with one notification — when it isn't.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::held::{HeldKind, HeldWork, Job, ProblemCause, Request};
use super::providers::ProviderCache;
use super::pure;
use crate::actions::Prepared;
use crate::config::Config;
use crate::desktop_io::{DesktopTarget, PasteDisposition};
use crate::error::TranslateError;
use crate::history::store::NewEntry;
use crate::llm::LlmProvider;
use crate::translator::{Action, Translator};
use crate::ui::result::{CLIPBOARD_CHANGED, COPY_FAILED};

/// Outcome from a translation worker. Sent from the tokio runtime to the
/// main thread via `result_tx` / `result_rx`.
#[derive(Debug)]
pub(super) struct TranslationOutcome {
    pub(super) result: Result<String, TranslateError>,
    /// Dispatch-generation that produced this outcome. If `App.dispatch_gen`
    /// has advanced since dispatch, this outcome is stale (user cancelled).
    pub(super) gen: u64,
    /// The job as dispatched: source, action, labels, review flag and
    /// clipboard mark. A failure keeps all of it so it can be retried.
    pub(super) job: Job,
    /// Originating destination for inline replacement. Non-inline outcomes
    /// carry `None`.
    pub(super) target: Option<DesktopTarget>,
}

enum JobProvider {
    /// The main connection's, already built.
    Main(Arc<dyn LlmProvider>),
    /// An action's own: built in the worker, because reading its key can
    /// block.
    Own(Arc<ProviderCache>, PathBuf),
}

impl JobProvider {
    async fn resolve(self, cfg: &Arc<Config>) -> Result<Arc<dyn LlmProvider>, TranslateError> {
        match self {
            Self::Main(provider) => Ok(provider),
            Self::Own(cache, cfg_path) => {
                let cfg = Arc::clone(cfg);
                tokio::task::spawn_blocking(move || cache.get(&cfg, &cfg_path))
                    .await
                    .map_err(|e| TranslateError::Internal(format!("reading the key failed: {e}")))?
            }
        }
    }
}

/// Minimum interval between consecutive dispatches, to stop rapid-fire
/// bursts (e.g. alternating hotkey presses and dismissals).
const MIN_TRANSLATION_INTERVAL: Duration = Duration::from_millis(500);
/// Shown where a rate-limited send was refused.
pub(super) const TOO_FAST: &str = "Too fast — try again.";

impl super::ClipApp {
    /// Picker entry: build the job for the current source and submit it.
    pub(super) fn dispatch_translate(
        &mut self,
        ctx: &egui::Context,
        run: &Prepared,
        request: Request,
    ) {
        let review = std::mem::take(&mut self.pending_preview);
        let job = self.job_for_current_source(run, request, review);
        self.submit_job(ctx, job, None, None);
    }

    /// Single fork point for "we know what to send; should we ask the user
    /// to confirm the size first?". Fresh picks, Custom sends and held
    /// retries all come through here, so they share the same rules.
    pub(super) fn submit_job(
        &mut self,
        ctx: &egui::Context,
        job: Job,
        custom_draft: Option<crate::ui::custom_prompt::CustomPromptModel>,
        retry_of: Option<Box<HeldWork>>,
    ) {
        if self.sent_just_now() {
            // Rate-limited: give back whatever the caller handed over
            // rather than losing a draft or a held Problem, and say
            // why nothing was sent. The activation was already
            // consumed (`ClipApp::execute`): a held key can't send
            // on a repeat once the cooldown has passed.
            tracing::info!("dispatch rate-limited");
            let notice = Some(TOO_FAST.to_string());
            if let Some(mut model) = custom_draft {
                model.notice = notice;
                self.app_state = super::AppState::EnteringCustom { model };
            } else if let Some(item) = retry_of {
                self.app_state = super::AppState::ShowingProblem {
                    item: *item,
                    status: notice,
                };
            } else {
                self.prompt_model.notice = notice;
                if matches!(self.app_state, super::AppState::Idle) {
                    self.app_state = super::AppState::Showing;
                }
            }
            return;
        }
        self.last_translation_at = Some(std::time::Instant::now());

        // Large sources ask first; so does a retry whose provider origin
        // changed since it failed, whatever its size — both origins are
        // stated before anything is resent.
        let origin_changed =
            super::prompt::retry_origin_change(&job, retry_of.as_deref()).is_some();
        if pure::requires_size_confirm(&job.source_text, &self.cfg) || origin_changed {
            self.confirm_size(job, custom_draft, retry_of);
            return;
        }
        self.start_translation(ctx, job, retry_of);
    }

    /// Whether a request started less than [`MIN_TRANSLATION_INTERVAL`] ago.
    pub(super) fn sent_just_now(&self) -> bool {
        self.last_translation_at
            .is_some_and(|last| last.elapsed() < MIN_TRANSLATION_INTERVAL)
    }

    /// Ask before `job` is sent.
    pub(super) fn confirm_size(
        &mut self,
        job: Job,
        custom_draft: Option<crate::ui::custom_prompt::CustomPromptModel>,
        retry_of: Option<Box<HeldWork>>,
    ) {
        let preview = crate::ui::size_confirm::format_preview(&job.source_text);
        let char_count = job.source_text.chars().count();
        // A new confirmation: its preview starts scrolled to the top.
        self.size_confirm_seq = self.size_confirm_seq.wrapping_add(1);
        self.app_state = super::AppState::ConfirmingSize {
            job,
            char_count,
            preview,
            custom_draft,
            retry_of,
        };
    }

    pub(super) fn start_translation(
        &mut self,
        ctx: &egui::Context,
        job: Job,
        retry_of: Option<Box<HeldWork>>,
    ) {
        self.start_job(ctx, job, retry_of, true);
    }

    /// Send `job`. Without `visible` it runs in the background, as if its
    /// progress window had been left.
    pub(super) fn start_job(
        &mut self,
        ctx: &egui::Context,
        job: Job,
        retry_of: Option<Box<HeldWork>>,
        visible: bool,
    ) {
        // B19: what was used last is recorded only here, when a send is
        // actually dispatched — never on pick, never for a cancelled
        // size-confirm.
        if job.remember {
            self.state.record_action(&job.action_id, job.slot);
            if let Err(e) = self.state.save(&self.state_path) {
                tracing::warn!(error = %e, "state.toml save failed");
            }
        }

        self.dispatch_gen = pure::next_gen(self.dispatch_gen);
        let gen = self.dispatch_gen;
        self.app_state = super::AppState::Translating {
            gen,
            job: job.clone(),
            started_at: std::time::Instant::now(),
            visible,
            retry_of,
        };
        ctx.request_repaint();
        self.spawn_worker(ctx, gen, job, None);
    }

    /// Where the worker gets the provider for `cfg` from.
    fn provider_for(&self, cfg: &Config) -> JobProvider {
        if cfg.provider != self.cfg.provider {
            return JobProvider::Own(Arc::clone(&self.providers), self.cfg_path.clone());
        }
        JobProvider::Main(
            self.provider
                .as_ref()
                .expect(
                    "provider must be Some; None is unreachable when a request starts \
                     (hotkey + tray ID_TRANSLATE both gate on AppState::Idle, which \
                     implies the wizard completed successfully and provider was rebuilt)",
                )
                .clone(),
        )
    }

    /// Spawn the worker plus its panic watcher. The watcher guarantees
    /// `tx.send` fires exactly once, so the overlay never gets stuck; a
    /// panic still carries the job, so the failure becomes a retryable
    /// Problem rather than lost text.
    fn spawn_worker(
        &mut self,
        ctx: &egui::Context,
        gen: u64,
        job: Job,
        target: Option<DesktopTarget>,
    ) {
        let provider = self.provider_for(&job.cfg);
        let templates = self.templates.clone();
        let glossary = self.glossary.clone();
        let tx = self.result_tx.clone();
        let ctx_for_repaint = ctx.clone();
        let job_for_panic = job.clone();
        let target_for_panic = target.clone();
        let worker = self.runtime.spawn(async move {
            let result = match provider.resolve(&job.cfg).await {
                Ok(provider) => {
                    // Take a read snapshot of the glossary at dispatch time.
                    // If a SIGHUP-driven reload arrives mid-translation, the
                    // running worker uses the snapshot it captured here; the
                    // next dispatch sees the new entries.
                    let g_snapshot = crate::glossary::Glossary::read_shared(&glossary).clone();
                    Translator::new(&job.cfg, provider.as_ref(), &templates, &g_snapshot)
                        .execute(&job.action, &job.source_text)
                        .await
                }
                Err(e) => Err(e),
            };
            TranslationOutcome {
                result,
                gen,
                job,
                target,
            }
        });
        // One worker at a time: a superseded one stops, and Cancel / Quit
        // can stop this one (`abort_job`).
        self.abort_job();
        self.job_abort = Some((gen, worker.abort_handle()));
        self.runtime.spawn(async move {
            let outcome = match worker.await {
                Ok(o) => o,
                // Cancelled on purpose: its outcome is unwanted.
                Err(join_err) if join_err.is_cancelled() => return,
                Err(join_err) => {
                    tracing::error!(error = %join_err, "translation worker panicked");
                    TranslationOutcome {
                        result: Err(TranslateError::Internal(format!(
                            "translation worker crashed: {join_err}"
                        ))),
                        gen,
                        job: job_for_panic,
                        target: target_for_panic,
                    }
                }
            };
            let _ = tx.send(outcome);
            ctx_for_repaint.request_repaint();
        });
    }

    /// Run `job` in the background; its result replaces the selection
    /// `target` describes.
    pub(super) fn start_translation_inline(
        &mut self,
        ctx: &egui::Context,
        job: Job,
        target: DesktopTarget,
    ) {
        self.dispatch_gen = pure::next_gen(self.dispatch_gen);
        let gen = self.dispatch_gen;
        self.app_state = super::AppState::TranslatingInline {
            gen,
            action_label: job.action_label.clone(),
            provider_model: super::prompt::provider_model(&job.cfg),
            started_at: std::time::Instant::now(),
            target: target.clone(),
            visible: false,
        };
        ctx.request_repaint();
        self.spawn_worker(ctx, gen, job, Some(target));
    }

    pub(super) fn handle_translation_done(
        &mut self,
        outcome: TranslationOutcome,
        ctx: &egui::Context,
    ) {
        // Stale outcome from a cancelled translation; drop silently.
        let (current_gen, inline_target, visible) = match &self.app_state {
            super::AppState::Translating { gen, visible, .. } => (Some(*gen), None, *visible),
            super::AppState::TranslatingInline { gen, target, .. } => {
                (Some(*gen), Some(target.clone()), false)
            }
            _ => (None, None, false),
        };
        if Some(outcome.gen) != current_gen || outcome.target != inline_target {
            tracing::debug!(
                outcome_gen = outcome.gen,
                current_gen = ?current_gen,
                "dropping stale translation outcome"
            );
            return;
        }
        if matches!(
            outcome.result,
            Err(TranslateError::Provider {
                status: 401 | 403,
                ..
            })
        ) {
            self.providers.forget(&outcome.job.connection);
        }
        if let Some(target) = inline_target {
            self.finish_inline(outcome, target, ctx);
            return;
        }
        // The job is settled from here on; the retried Problem (if any) is
        // superseded by this outcome, which reuses its id.
        self.app_state = super::AppState::Idle;
        let TranslationOutcome { result, job, .. } = outcome;
        match result {
            Ok(text) => self.deliver_result(ctx, job, text, visible),
            Err(e) => self.deliver_problem(ctx, job, &e, visible),
        }
    }

    /// Successful picker-path result. Visible: Review (review mode, or a
    /// changed clipboard, or a failed copy) or copy-and-hide. Hidden:
    /// copy + notify when safe, otherwise hold + notify.
    fn deliver_result(&mut self, ctx: &egui::Context, job: Job, text: String, visible: bool) {
        tracing::info!(slot = job.slot, action = %job.action_label, "translation complete");
        let review = job.review;
        let item = self.held_item(job, HeldKind::Result { text, reason: None });
        if review {
            self.present_or_hold(ctx, item, None, visible, "Result ready");
            return;
        }
        match self.write_result_if_unchanged(&item) {
            Ok(()) => {
                if let HeldKind::Result { text, .. } = &item.kind {
                    if let Err(e) = crate::notify::translation_copied(&item.job.action_label, text)
                    {
                        tracing::warn!(error = %e, "notification failed");
                    }
                }
                self.dismiss_to_idle(ctx);
            }
            Err(reason) => {
                self.present_or_hold(ctx, item, Some(reason), visible, "Result held");
            }
        }
    }

    /// The one automatic result write, shared by the picker path and
    /// inline replacement: only when the clipboard still holds what it
    /// held when the source was captured (`job.clipboard_mark`). Success
    /// notifies and records history; otherwise the reason the result
    /// must be held (`CLIPBOARD_CHANGED` / `COPY_FAILED`) is returned and
    /// nothing was written.
    fn write_result_if_unchanged(&mut self, item: &HeldWork) -> Result<(), &'static str> {
        let HeldKind::Result { text, .. } = &item.kind else {
            unreachable!("only results are written");
        };
        if !self.clipboard_unchanged(&item.job.clipboard_mark) {
            tracing::info!("clipboard changed since capture; result held");
            return Err(CLIPBOARD_CHANGED);
        }
        if let Err(e) = self.desktop_io.write_clipboard(text) {
            tracing::error!(error = %e, "clipboard write failed; result kept");
            return Err(COPY_FAILED);
        }
        // History insert: best-effort, AFTER clipboard write succeeds,
        // NEVER blocks the user's primary outcome.
        self.schedule_history_insert(&item.job, text);
        Ok(())
    }

    /// Failed picker-path request: a Problem, on screen or held.
    fn deliver_problem(
        &mut self,
        ctx: &egui::Context,
        job: Job,
        error: &TranslateError,
        visible: bool,
    ) {
        // Routine log: the fixed category only. The provider body may echo
        // the source text; it stays at debug.
        tracing::error!(category = %error.category(), "translation failed");
        tracing::debug!(error = %error, "translation failure detail");
        let cause = ProblemCause::from_error(error);
        let item = self.held_item(
            job,
            HeldKind::Problem {
                cause,
                repair_only: false,
            },
        );
        self.present_or_hold(ctx, item, None, visible, "Request failed");
    }

    /// Visible job: put the item on screen. Hidden job: hold it and send
    /// one notification — held work never steals focus.
    fn present_or_hold(
        &mut self,
        ctx: &egui::Context,
        item: HeldWork,
        banner: Option<&str>,
        visible: bool,
        summary: &str,
    ) {
        let item = super::held::with_reason(item, banner.map(String::from));
        if visible {
            self.show_item(item, None);
            return;
        }
        let body = match (&item.kind, banner) {
            (_, Some(banner)) => format!("{} — {banner}", item.job.action_label),
            (HeldKind::Problem { cause, .. }, None) => {
                crate::notify::failure_body(&item.job.action_label, &cause.notification_category())
            }
            (HeldKind::Result { .. }, None) => item.job.action_label.clone(),
        };
        self.hold(item);
        if let Err(e) = crate::notify::held_work(summary, &body) {
            tracing::warn!(error = %e, "notification failed");
        }
        self.dismiss_to_idle(ctx);
    }

    /// Inline replacement outcome. The job settles to Idle *before* any
    /// notification, so a failure can never leave the app stuck in
    /// `TranslatingInline` (where every other entry point refuses).
    fn finish_inline(
        &mut self,
        outcome: TranslationOutcome,
        target: DesktopTarget,
        ctx: &egui::Context,
    ) {
        self.dismiss_to_idle(ctx);
        let TranslationOutcome { result, job, .. } = outcome;
        match result {
            Ok(translated) => {
                tracing::info!(
                    slot = job.slot,
                    action = %job.action_label,
                    "inline replacement complete"
                );
                let item = self.held_item(
                    job,
                    HeldKind::Result {
                        text: translated,
                        reason: None,
                    },
                );
                // Same rule as the picker path: never overwrite a copy
                // the user made while the request ran — and with the
                // clipboard not holding the result, nothing is pasted.
                if let Err(reason) = self.write_result_if_unchanged(&item) {
                    let body = format!("{} — {reason}", item.job.action_label);
                    self.hold(super::held::with_reason(item, Some(reason.to_string())));
                    if let Err(e) = crate::notify::held_work("Result held", &body) {
                        tracing::warn!(error = %e, "notification failed");
                    }
                    return;
                }
                let pasted = self.desktop_io.paste_if_target_current(&target);
                self.after_own_keys();
                match pasted {
                    Ok(PasteDisposition::Pasted) => {}
                    Ok(PasteDisposition::TargetChanged | PasteDisposition::Unsupported) => {
                        if let Err(e) = crate::notify::inline_result_ready_for_manual_paste() {
                            tracing::warn!(error = %e, "notification failed");
                        }
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "inline replacement paste failed");
                    }
                }
            }
            Err(e) => {
                tracing::error!(category = %e.category(), "inline translation failed");
                tracing::debug!(error = %e, "inline translation failure detail");
                let cause = ProblemCause::from_error(&e);
                if cause == ProblemCause::KeyRejected {
                    // Repair-only: a Retry would need the old paste target,
                    // and inline never re-pastes.
                    let item = self.held_item(
                        job,
                        HeldKind::Problem {
                            cause,
                            repair_only: true,
                        },
                    );
                    self.hold(item);
                    if let Err(e) = crate::notify::held_work(
                        "API key rejected",
                        "API key rejected — open Settings",
                    ) {
                        tracing::warn!(error = %e, "notification failed");
                    }
                } else if cause == ProblemCause::KeyMissing {
                    // Nothing was sent yet: with a key, Retry sends it, and
                    // the result is copied.
                    let item = self.held_item(
                        job,
                        HeldKind::Problem {
                            cause,
                            repair_only: false,
                        },
                    );
                    self.hold(item);
                    if let Err(e) =
                        crate::notify::held_work("No API key", "No API key yet — open Settings")
                    {
                        tracing::warn!(error = %e, "notification failed");
                    }
                } else if let Err(notify_err) =
                    crate::notify::translation_failed(&job.action_label, &e)
                {
                    tracing::warn!(error = %notify_err, "notification failed");
                }
            }
        }
    }

    pub(super) fn schedule_history_insert(&self, job: &Job, translated: &str) {
        let entry = build_history_entry(
            &job.source_text,
            translated,
            &job.action,
            job.detected_source_lang.as_deref(),
            self.cfg.history.store_text,
        );
        self.schedule_history_insert_from_entry(entry);
    }

    pub(super) fn schedule_history_insert_from_entry(&self, entry: NewEntry) {
        // Short-circuit if history is disabled (config or corruption).
        // The *effective* setting, read at insert time: an opt-out saved
        // in Settings (or adopted from config.toml by that save) stops
        // recording at once, even though the store opened at startup
        // stays open until relaunch.
        if !self.cfg.history.enabled {
            return;
        }
        let Some(history) = self.history.clone() else {
            return;
        };
        if self
            .history_disabled
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            return;
        }
        let max_entries = self.cfg.history.max_entries;

        let inner = self.runtime.spawn(async move {
            if let Err(e) = history.insert_with_cap(entry, max_entries) {
                tracing::warn!(error = %e, "history insert failed; row dropped");
            }
        });
        self.runtime.spawn(async move {
            if let Err(join_err) = inner.await {
                tracing::warn!(
                    error = %join_err,
                    "history insert panicked; row dropped"
                );
            }
        });
    }
}

/// Build a `NewEntry` for history insertion from explicit fields.
/// Used by `schedule_history_insert` for every successful copy.
pub(super) fn build_history_entry(
    source_text: &str,
    result_text: &str,
    action: &Action,
    detected_source_lang: Option<&str>,
    store_text: bool,
) -> NewEntry {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    NewEntry {
        created_at: now,
        action: pure::action_kind_str(action).to_string(),
        source_lang: detected_source_lang.map(String::from),
        target_lang: pure::target_lang_for(action),
        char_count: source_text.chars().count() as i64,
        source: if store_text {
            Some(source_text.to_string())
        } else {
            None
        },
        result: if store_text {
            Some(result_text.to_string())
        } else {
            None
        },
    }
}
