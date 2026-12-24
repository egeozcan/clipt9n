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

use super::examples::examples_for;
use super::held::{ClipboardMark, HeldKind, HeldWork, Job, ProblemCause, Request};
use super::providers::ProviderCache;
use super::pure;
use crate::actions::Prepared;
use crate::config::Config;
use crate::desktop_io::DesktopTarget;
use crate::error::TranslateError;
use crate::history::store::NewEntry;
use crate::llm::LlmProvider;
use crate::notify::Replacement;
use crate::translator::{Action, PartCount, Translated, Translator};
use crate::ui::result::{CLIPBOARD_CHANGED, COPY_FAILED};

/// Outcome from a translation worker. Sent from the tokio runtime to the
/// main thread via `result_tx` / `result_rx`.
#[derive(Debug)]
pub(super) struct TranslationOutcome {
    pub(super) result: Result<Translated, TranslateError>,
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
        examples: Vec<i64>,
    ) {
        let review = std::mem::take(&mut self.pending_preview);
        let job = Job {
            examples,
            ..self.job_for_current_source(run, request, review)
        };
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
                self.show_item(*item, notice);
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
        let asks = pure::requires_size_confirm(&job.source_text, &self.cfg) || origin_changed;
        // Cancelled when its last part had just come: nothing goes anywhere.
        let is_done = job.finished_parts().is_some()
            && self
                .parts_to_send(&job, &job.cfg)
                .is_some_and(|count| count.missing == 0);
        if asks && !is_done {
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
        let count = self.parts_to_send(&job, &job.cfg);
        let from = count.map_or(0, |count| count.from);
        let mut preview = crate::ui::size_confirm::format_preview(&job.source_text[from..]);
        if from > 0 {
            preview.insert(0, '…');
        }
        let char_count = job.source_text.chars().count();
        let parts = count.map(|count| (count.missing, count.parts));
        // A new confirmation: its preview starts scrolled to the top.
        self.size_confirm_seq = self.size_confirm_seq.wrapping_add(1);
        self.app_state = super::AppState::ConfirmingSize {
            job,
            char_count,
            preview,
            custom_draft,
            parts,
            retry_of,
        };
    }

    /// What of `job` will be sent with `cfg`, if it is cut into several
    /// parts.
    pub(super) fn parts_to_send(&self, job: &Job, cfg: &Config) -> Option<PartCount> {
        // They are only counted, so the provider doesn't matter.
        let provider = self.provider.as_ref()?;
        let glossary = crate::glossary::Glossary::read_shared(&self.glossary);
        let count = Translator::new(cfg, provider.as_ref(), &self.templates, &glossary)
            .count_parts(&job.action, &job.source_text, &job.parts);
        // The request will say what is wrong.
        count.ok().filter(|count| count.parts > 1)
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
        self.record_use(&job);
        let job = Job {
            maker: Some(self.maker_of(&job)),
            // Never more than what was said before.
            examples: self.examples_of(&job),
            ..job
        };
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

    /// The action of `job` is the last used one from now on.
    pub(super) fn record_use(&mut self, job: &Job) {
        if job.remember {
            self.state.record_action(&job.action_id, job.slot);
            if let Err(e) = self.state.save(&self.state_path) {
                tracing::warn!(error = %e, "state.toml save failed");
            }
        }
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
        let quiet = self.quiet_terms.clone();
        let memory = self.memory.get().map(|(memory, _)| Arc::clone(memory));
        let tx = self.result_tx.clone();
        let ctx_for_repaint = ctx.clone();
        let job_for_panic = job.clone();
        let target_for_panic = target.clone();
        let mut job = job;
        let worker = self.runtime.spawn(async move {
            let result = match provider.resolve(&job.cfg).await {
                Ok(provider) => {
                    if let Some(maker) = &mut job.maker {
                        maker.provider = Some(Arc::clone(&provider));
                    }
                    // Take a read snapshot of the glossary at dispatch time.
                    // If a SIGHUP-driven reload arrives mid-translation, the
                    // running worker uses the snapshot it captured here; the
                    // next dispatch sees the new entries.
                    let g_snapshot = crate::glossary::Glossary::read_shared(&glossary).clone();
                    let examples = examples_for(&job, memory, provider.as_ref(), &g_snapshot);
                    let mut translator =
                        Translator::new(&job.cfg, provider.as_ref(), &templates, &g_snapshot)
                            .with_quiet_terms(quiet);
                    if let Some(examples) = &examples {
                        translator = translator.with_examples(examples);
                    }
                    translator
                        .run(
                            &job.action,
                            &job.source_text,
                            job.markup.as_deref(),
                            &job.parts,
                        )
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
        let job = Job {
            maker: Some(self.maker_of(&job)),
            ..job
        };
        self.dispatch_gen = pure::next_gen(self.dispatch_gen);
        let gen = self.dispatch_gen;
        self.app_state = super::AppState::TranslatingInline {
            gen,
            job: job.clone(),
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
        // The question whether to quit has no job behind it any more. Its
        // window is on screen, so the outcome is shown there.
        if let super::AppState::ConfirmingQuit {
            running: Some(job), ..
        } = &mut self.app_state
        {
            if let super::AppState::Translating { gen, visible, .. }
            | super::AppState::TranslatingInline { gen, visible, .. } = &mut **job
            {
                if *gen == outcome.gen {
                    *visible = true;
                    self.resume_job();
                }
            }
        }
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
        let state = std::mem::replace(&mut self.app_state, super::AppState::Idle);
        let TranslationOutcome { result, job, .. } = outcome;
        if let super::AppState::Translating {
            retry_of: Some(item),
            ..
        } = state
        {
            if super::review::refines(Some(&item)) {
                self.finish_refinement(ctx, *item, job, result, visible);
                return;
            }
        }
        match result {
            Ok(result) => self.deliver_result(ctx, job, result, visible),
            Err(e) => self.deliver_problem(ctx, job, &e, visible),
        }
    }

    /// Successful picker-path result. Visible: Review (review mode, a text
    /// that looks damaged, a changed clipboard, or a failed copy) or
    /// copy-and-hide. Hidden: copy + notify when safe, otherwise hold +
    /// notify.
    pub(super) fn deliver_result(
        &mut self,
        ctx: &egui::Context,
        job: Job,
        result: Translated,
        visible: bool,
    ) {
        let damaged = !result.findings.is_empty();
        tracing::info!(slot = job.slot, damaged, "translation complete");
        if job.review || damaged {
            // Copy is the user's decision then, and without Review they
            // didn't expect to make one: say what it would replace.
            let newer = !job.review && !self.clipboard_unchanged(&job.clipboard_mark);
            let item = self.held_item(job, HeldKind::result(result, None));
            let banner = newer.then_some(CLIPBOARD_CHANGED);
            self.present_or_hold(ctx, item, banner, visible, result_summary(damaged));
            return;
        }
        match self.write_result_if_unchanged(&job.clipboard_mark, &result.text, &result.html) {
            Ok(()) => {
                self.schedule_history_insert(&job, &result.text);
                self.used_saved(&job);
                let label = job.copied_label(result.html.as_deref());
                if let Err(e) = crate::notify::result_copied(&job.action, &label, &result.text) {
                    tracing::warn!(error = %e, "notification failed");
                }
                self.dismiss_to_idle(ctx);
            }
            Err(reason) => {
                let item = self.held_item(job, HeldKind::result(result, None));
                self.present_or_hold(ctx, item, Some(reason), visible, "Result held");
            }
        }
    }

    /// The one automatic result write, shared by the picker path and
    /// inline replacement: only when the clipboard still holds what it
    /// held when the source was captured (`mark`). Otherwise the reason
    /// the result must be held (`CLIPBOARD_CHANGED` / `COPY_FAILED`) is
    /// returned and nothing was written. History is the caller's: one row
    /// per delivery, however it was made.
    pub(super) fn write_result_if_unchanged(
        &mut self,
        mark: &ClipboardMark,
        text: &str,
        html: &Option<String>,
    ) -> Result<(), &'static str> {
        if !self.clipboard_unchanged(mark) {
            tracing::info!("clipboard changed since capture; result held");
            return Err(CLIPBOARD_CHANGED);
        }
        if let Err(e) = self.copy_formatted(text, html.as_deref()) {
            tracing::error!(error = %e, "clipboard write failed; result kept");
            return Err(COPY_FAILED);
        }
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
    pub(super) fn present_or_hold(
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
        let body = notification_body(&item, banner);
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
            Ok(result) => {
                let slot = job.slot;
                let plain = job.has_lost_formatting(result.html.as_deref());
                let outcome = if result.findings.is_empty() {
                    self.deliver_replacement(job, result, &target)
                } else {
                    // Nobody would see the damage before it is in place, and
                    // with it the only visible copy of the source is gone.
                    let action = job.action_label.clone();
                    let item = self.held_item(job, HeldKind::result(result, None));
                    self.hold(item);
                    Replacement::Flagged { action }
                };
                tracing::info!(
                    slot,
                    outcome = outcome.name(),
                    formatting_lost = plain,
                    "inline replacement finished"
                );
                if let Err(e) = crate::notify::replacement(&outcome, plain) {
                    tracing::warn!(error = %e, "notification failed");
                }
            }
            Err(e) => {
                tracing::error!(category = %e.category(), "inline translation failed");
                tracing::debug!(error = %e, "inline translation failure detail");
                let cause = ProblemCause::from_error(&e);
                let kept = job.finished_parts().is_some();
                let key = matches!(cause, ProblemCause::KeyRejected | ProblemCause::KeyMissing);
                if !key && !kept {
                    // The text is still selected, and nothing is paid for.
                    if let Err(e) =
                        crate::notify::request_failed(&job.action, &job.action_label, &e)
                    {
                        tracing::warn!(error = %e, "notification failed");
                    }
                    return;
                }
                // Inline never re-pastes: a Retry copies its result. After a
                // rejected key it needs a reason, which finished parts are.
                let repair_only = cause == ProblemCause::KeyRejected && !kept;
                let job = Job {
                    replaces: true,
                    ..job
                };
                let kind = HeldKind::Problem {
                    cause: cause.clone(),
                    repair_only,
                };
                let item = self.held_item(job, kind);
                let (summary, body) = match cause {
                    ProblemCause::KeyRejected => (
                        "API key rejected",
                        "API key rejected — open Settings".into(),
                    ),
                    ProblemCause::KeyMissing => {
                        ("No API key", "No API key yet — open Settings".into())
                    }
                    _ => ("Request failed", notification_body(&item, None)),
                };
                self.hold(item);
                if let Err(e) = crate::notify::held_work(summary, &body) {
                    tracing::warn!(error = %e, "notification failed");
                }
            }
        }
    }

    /// Record a delivered result: once per delivery, after it succeeded.
    /// Best-effort, never in the way of the delivery itself.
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

/// The title of the notification about a result that waits.
pub(super) fn result_summary(damaged: bool) -> &'static str {
    if damaged {
        "Check the result"
    } else {
        "Result ready"
    }
}

/// What the notification about `item` says besides its title. It names the
/// action, never the text.
pub(super) fn notification_body(item: &HeldWork, banner: Option<&str>) -> String {
    let label = &item.job.action_label;
    match &item.kind {
        HeldKind::Result { .. } if item.is_damaged() => crate::notify::check_body(label),
        HeldKind::Problem { cause, .. } => {
            let kept = item.job.finished_parts();
            let kept = kept.map(|parts| format!("{parts} kept in Held work"));
            match (cause, kept) {
                (ProblemCause::Stopped, Some(kept)) => format!("{label} — {kept}"),
                (cause, kept) => {
                    let failed = crate::notify::failure_body(label, &cause.notification_category());
                    kept.map_or(failed.clone(), |kept| format!("{failed}. {kept}."))
                }
            }
        }
        HeldKind::Result { .. } | HeldKind::Original => match banner {
            Some(banner) => format!("{label} — {banner}"),
            None => label.clone(),
        },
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
