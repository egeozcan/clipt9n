//! The Review window: what its keys and buttons do to the result.

use std::sync::Arc;

use egui::{Event, Key};

use super::draft::editable;
use super::held::{with_reason, HeldKind, HeldWork, Job, ProblemCause};
use super::remember::Asking;
use super::translation::result_summary;
use super::AppState;
use crate::actions;
use crate::config::{Config, GlossaryConfig};
use crate::error::TranslateError;
use crate::glossary::{self, Glossary};
use crate::split;
use crate::translator::{Action, JobParts, Translated};
use crate::ui::check::CheckView;
use crate::ui::result::{
    self, Changes, MemoryRow, Next, Refine, Refinement, ResultModel, ResultOutcome, Tools, Typed,
    COPY_FAILED,
};
use crate::ui::widgets;

/// The longest text that the service changes in one step, by
/// [`split::weight`]: about four pages. The answer to more would be cut
/// off or leave things out.
const MAX_REFINED: usize = 6_000;

/// The Review window while it is open.
#[derive(Debug, Clone, Copy)]
pub(super) struct ReviewWindow {
    item_id: u64,
    /// Whether the source was open when it opened.
    source: bool,
    pub(super) height: f32,
}

/// What Review shows of `item`; `waits` is whether letters do nothing now,
/// and Enter.
fn result_model(
    item: &HeldWork,
    banner: Option<String>,
    refine: Refine,
    memory: MemoryRow,
    [waits, enter_waits]: [bool; 2],
) -> Option<ResultModel> {
    let tools = match &item.kind {
        HeldKind::Result { text, draft, .. } => Some(Tools {
            changes: draft
                .compared_with(&item.job.source_text, text)
                .map(|(from, limit)| Changes {
                    from: from.to_string(),
                    mostly_from: limit,
                    open: draft.changes(),
                }),
            refine,
            editing: draft.editing.then(|| draft.field_id()),
            shown: draft.label().map(String::from),
            version: draft.number(),
            edited_from: draft.edited_from(),
            previous: draft.previous(),
            next: draft.next().map(|version| match draft.is_edit(version) {
                true => Next::User(version),
                false => Next::Service(version),
            }),
            switches_to_next: draft.switches_to_next(),
            waits,
            enter_waits,
            is_plain: item.job.has_lost_formatting(item.html()),
        }),
        HeldKind::Original => None,
        HeldKind::Problem { .. } => return None,
    };
    let failure = match &item.kind {
        HeldKind::Result { draft, .. } => draft.failure.clone(),
        _ => None,
    };
    let edited = match &item.kind {
        HeldKind::Result { draft, .. } => draft.editing || draft.is_edit(draft.shown),
        _ => false,
    };
    let text = item.text()?;
    Some(ResultModel {
        original: tools.is_none(),
        result_text: match item.is_edited_now() {
            true => editable(text).into(),
            false => text.into(),
        },
        action_label: item.job.action_label.clone(),
        source_char_count: item.job.source_text.chars().count(),
        source_text: item.job.source_text.clone(),
        can_close_banner: failure.is_some(),
        banner: failure.or(banner),
        check: CheckView::new(item.findings(), edited),
        item_id: item.id,
        tools,
        memory,
    })
}

/// Esc and Cmd/Ctrl+Enter, before the editor sees them. Not while an input
/// method writes: they accept or cancel its text.
fn early_key(ctx: &egui::Context, editing: bool) -> Option<ResultOutcome> {
    if ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Ime(_)))) {
        return None;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        // Esc is never destructive: it closes the editor, or the result
        // goes to Held work.
        return Some(if editing {
            ResultOutcome::Edit(false)
        } else {
            ResultOutcome::Later
        });
    }
    (editing && widgets::take_command_enter(ctx)).then_some(ResultOutcome::Copy)
}

/// Whether a request with `retry_of` changes the text of a result; else it
/// retries a Problem, or is a new one.
pub(super) fn refines(retry_of: Option<&HeldWork>) -> bool {
    retry_of.is_some_and(|item| matches!(item.kind, HeldKind::Result { .. }))
}

/// The translations that the glossary asked for and the text still has.
/// `cfg` is how it is used now, which may be not at all.
fn terms_to_keep(item: &HeldWork, glossary: &Glossary, cfg: &GlossaryConfig) -> Vec<String> {
    let job = &item.job;
    let now = item.text().unwrap_or_default();
    let mut terms: Vec<String> = Vec::new();
    if !cfg.enabled {
        return terms;
    }
    let from = job.detected_source_lang.as_deref();
    let to = super::pure::target_lang_for(&job.action);
    // Whole words, where a language has spaces between them.
    let words = glossary::default_strategy(&glossary::resolve_iso3(now, to.as_deref().or(from)));
    for entry in glossary.matching_entries(&job.source_text, from, to.as_deref(), &job.cfg.glossary)
    {
        let kept = glossary::term_matches(now, &entry.target, false, words);
        if kept && !terms.contains(&entry.target) {
            terms.push(entry.target.clone());
        }
    }
    terms
}

/// The job that changes the text of `item`, sent over the connection of
/// `cfg`. It is a Custom instruction for the text on screen: the source
/// stays here.
fn refine_job(
    item: &HeldWork,
    refinement: Refinement,
    cfg: &Config,
    terms: &[String],
) -> Option<Job> {
    let (preset, overlay_label) = match refinement {
        Refinement::Shorter => (actions::SHORTEN, "Shortening…"),
        Refinement::MoreFormal => (actions::MORE_FORMAL, "Making it more formal…"),
    };
    let mut instruction = preset.1.to_string();
    if !terms.is_empty() {
        instruction.push_str(&format!(" Keep these terms: {}.", terms.join(", ")));
    }
    // The glossary has terms of the source's language, which the result only
    // has by chance.
    let mut cfg = cfg.clone();
    cfg.glossary.enabled = false;
    let mut job = Job {
        source_text: item.text()?.to_string(),
        action: Action::Custom { instruction },
        action_label: refinement.label().into(),
        overlay_label: overlay_label.into(),
        detected_source_lang: None,
        review: true,
        held_id: Some(item.id),
        remember: false,
        replaces: false,
        // The text on screen has no tags, and the reply gets none.
        markup: None,
        misses_formatting: false,
        // What is finished of the other request isn't a part of this one.
        parts: Arc::new(JobParts::default()),
        saved: None,
        again: false,
        examples: Vec::new(),
        sent: Arc::default(),
        ..item.job.clone()
    };
    job.route_over(Arc::new(cfg));
    Some(job)
}

/// The job that translates the source of `item`, a saved translation, over
/// the connection of `cfg`. Without examples: the user wants another
/// translation than the memory's.
fn job_again(item: &HeldWork, cfg: Arc<Config>) -> Job {
    let mut job = Job {
        review: true,
        held_id: Some(item.id),
        saved: None,
        again: true,
        examples: Vec::new(),
        sent: Arc::default(),
        ..item.job.clone()
    };
    job.route_over(cfg);
    job
}

/// Why the service didn't change the text, or translate its source `again`.
/// Never holds any of it.
fn failure_text(cause: &ProblemCause, origin: &str, again: bool) -> String {
    let why = match cause {
        ProblemCause::ConnectionFailed => format!("the connection to {origin} failed"),
        ProblemCause::ServerError { status } => format!("{origin} had a server error ({status})"),
        ProblemCause::NoReply { seconds } => format!("{origin} sent nothing for {seconds} s"),
        ProblemCause::Stopped => "cancelled".into(),
        ProblemCause::KeyRejected => format!("{origin} rejected the API key"),
        ProblemCause::KeyMissing => format!("there is no API key for {origin} yet"),
        ProblemCause::NotFound => "model or endpoint not found".into(),
        ProblemCause::RateLimited => "rate limited or out of credits".into(),
        ProblemCause::Other { category, .. } => category.clone(),
    };
    let what = if again {
        "translate it again"
    } else {
        "change the text"
    };
    format!("Couldn't {what}: {why}. Your text is unchanged.")
}

impl super::ClipApp {
    /// The config that a change of `item`'s text runs with, or why it can't
    /// be changed now.
    fn refine_config(&self, item: &HeldWork) -> Result<Arc<Config>, String> {
        let text = item.text().unwrap_or_default();
        if text.trim().is_empty() {
            return Err("There is no text".into());
        }
        if split::weight(text) > MAX_REFINED {
            return Err("Too long to change in one step".into());
        }
        self.config_for(item)
    }

    /// The config that a request about `item` runs with, or why there can't
    /// be one now.
    fn config_for(&self, item: &HeldWork) -> Result<Arc<Config>, String> {
        let cfg = self.retry_config(&item.job)?;
        if cfg.provider == self.cfg.provider && self.provider.is_none() {
            return Err("No provider is set up".into());
        }
        Ok(cfg)
    }

    /// Send the text on screen to be changed. What is on screen now comes
    /// back whatever happens.
    fn refine(&mut self, ctx: &egui::Context, refinement: Refinement) {
        self.send_from_review(ctx, |app, item| {
            let cfg = app.refine_config(item).ok()?;
            let glossary = Glossary::read_shared(&app.glossary);
            let terms = terms_to_keep(item, &glossary, &app.cfg.glossary);
            refine_job(item, refinement, &cfg, &terms)
        });
    }

    /// Send the source of a saved translation. The saved one stays, too.
    fn translate_again(&mut self, ctx: &egui::Context) {
        self.send_from_review(ctx, |app, item| {
            Some(job_again(item, app.config_for(item).ok()?))
        });
    }

    fn send_from_review(
        &mut self,
        ctx: &egui::Context,
        job: impl FnOnce(&Self, &HeldWork) -> Option<Job>,
    ) {
        // The second half of a double press: the first one was sent.
        if self.sent_just_now() {
            tracing::info!("request from Review rate-limited");
            return;
        }
        // Another copy of the app may have saved another address.
        self.refresh_actions();
        self.change_draft(ctx, |draft, first| draft.close_editor(first));
        let AppState::ShowingResult { item, .. } = &self.app_state else {
            return;
        };
        let Some(job) = job(self, item) else {
            return;
        };
        if let AppState::ShowingResult { item, banner } =
            std::mem::replace(&mut self.app_state, AppState::Idle)
        {
            // The next Enter is for the text that comes back, also if the
            // button had the focus.
            ctx.memory_mut(|m| {
                if let Some(button) = m.focused() {
                    m.surrender_focus(button);
                }
            });
            // Cancel brings the banner back, too.
            let item = with_reason(item, banner);
            self.submit_job(ctx, job, None, Some(Box::new(item)));
        }
    }

    /// The service answered `job`, which was to change the text of `item` or
    /// to translate its source again.
    pub(super) fn finish_refinement(
        &mut self,
        ctx: &egui::Context,
        mut item: HeldWork,
        job: Job,
        result: Result<Translated, TranslateError>,
        visible: bool,
    ) {
        let maker = job.again.then(|| {
            let maker = job.maker.clone();
            maker.unwrap_or_else(|| self.maker(&job.connection))
        });
        let result = result.map(|Translated { text, findings, .. }| {
            let findings = match maker {
                Some(_) => findings,
                None => self.findings_after_refining(&item, &text, findings),
            };
            (text, findings)
        });
        let HeldKind::Result { draft, reason, .. } = &mut item.kind else {
            return;
        };
        match result {
            Ok((text, findings)) => {
                let damaged = !findings.is_empty();
                tracing::info!(damaged, "result changed");
                match maker {
                    Some(maker) => draft.translated(text, maker, findings),
                    None => draft.refined(text, &job.action_label, findings),
                }
                // Nobody tried to copy the new text.
                reason.take_if(|why| why == COPY_FAILED);
                // The user agreed to send it there: not asked again.
                (item.job.origin, item.job.connection) = (job.origin, job.connection);
                self.present_or_hold(ctx, item, None, visible, result_summary(damaged));
            }
            Err(e) => {
                tracing::error!(category = %e.category(), "changing the result failed");
                tracing::debug!(error = %e, "result change failure detail");
                let cause = ProblemCause::from_error(&e);
                let origin = actions::origin_label(&job.cfg.provider);
                draft.failure = Some(failure_text(&cause, &origin, job.again));
                if visible {
                    self.show_item(item, None);
                    return;
                }
                self.hold(item);
                let body =
                    crate::notify::failure_body(&job.action_label, &cause.notification_category());
                if let Err(e) = crate::notify::held_work("Request failed", &body) {
                    tracing::warn!(error = %e, "notification failed");
                }
                self.dismiss_to_idle(ctx);
            }
        }
    }

    /// Keep the height of the Review window: it grows when a row or a
    /// notice is added and never shrinks while it is open, so nothing jumps
    /// away from the pointer.
    pub(super) fn measure_review(&mut self, ctx: &egui::Context) {
        let state = std::mem::replace(&mut self.app_state, AppState::Idle);
        let shown = match &state {
            AppState::ShowingResult { item, banner } => {
                let memory = self.memory_row(item);
                let refine = Refine::default();
                let model = result_model(item, banner.clone(), refine, memory, [false; 2]);
                Some((item.id, model))
            }
            _ => None,
        };
        self.app_state = state;
        let Some((item_id, model)) = shown else {
            self.review_window = None;
            (self.judged, self.fits) = (None, None);
            return;
        };
        let Some(model) = model else {
            return;
        };
        let open = self.review_window.filter(|open| open.item_id == item_id);
        let (source, before) = match open {
            Some(open) => (open.source, open.height),
            None => (result::source_open(ctx), 0.0),
        };
        self.review_window = Some(ReviewWindow {
            item_id,
            source,
            height: result::wanted_height(ctx, &model, source).max(before),
        });
    }

    pub(super) fn update_showing_result(
        &mut self,
        ui: &mut egui::Ui,
        mut item: HeldWork,
        banner: Option<String>,
    ) {
        let ctx = &ui.ctx().clone();
        let refine = match self.refine_config(&item) {
            Ok(cfg) => Refine::To(actions::origin_label(&cfg.provider)),
            Err(why) => Refine::Off(why),
        };
        let now = self.key_arming.now();
        if let HeldKind::Result { draft, .. } = &mut item.kind {
            draft.tick_stayed(now);
        }
        if item.check_due(now).is_some_and(|left| left.is_zero()) {
            self.finish_check(&mut item);
        }
        let waits = self.key_arming.typing.held_back(now);
        if let Some(left) = waits {
            ctx.request_repaint_after(left);
        }
        let memory = self.memory_row(&item);
        let asks = memory.question;
        let warned = !item.findings().is_empty();
        let enter_waits = warned || self.key_arming.typing.is_enter_held_back();
        let waits = [waits.is_some(), waits.is_some() && enter_waits];
        let model = result_model(&item, banner.clone(), refine, memory, waits);
        let Some(mut model) = model else {
            self.show_item(item, banner);
            return;
        };
        let editing = item.is_edited_now();
        self.key_arming.typing.text_on_screen(now);
        // The question has all keys.
        let early = (!asks).then(|| early_key(ctx, editing)).flatten();
        let click = result::draw(ui, &mut model);
        let saw = self.saw_memory_row(ctx, &item, &model.memory);
        // Before the outcome: what was typed in the same pass belongs to it.
        item.edit(&model.result_text, now);
        if let Some(left) = item.check_due(now) {
            ctx.request_repaint_after(left);
        }

        // Copy only once the result is actually visible. Enter copies only
        // when nothing with the focus owns it: a button, or the editor.
        let copies = result::copy_enabled(ctx) && !asks;
        let key = match early {
            Some(ResultOutcome::Copy) => copies.then_some(ResultOutcome::Copy),
            None if copies && widgets::unowned_enter(ctx) => {
                // The original was opened by the user a moment ago.
                let copy = model.tools.is_none() || self.enter_acts(ctx, &item);
                copy.then_some(ResultOutcome::Copy)
            }
            early => early,
        };
        self.app_state = AppState::ShowingResult { item, banner };
        // `execute` even when the view stays (a failed Copy, the editor
        // that opens): the key is disarmed, so holding it doesn't do more.
        let mut outcome = click.or(key);
        if outcome.is_none() && !asks {
            if let Some(typed) = result::typed(ctx, &model) {
                let typing = &mut self.key_arming.typing;
                match typed {
                    // Of somebody who goes on typing.
                    _ if !typing.lets_act() => ctx.request_repaint(),
                    Typed::Does(does) => outcome = Some(does),
                    // It was meant for this window all the same.
                    Typed::Off => typing.acted(),
                }
            }
        }
        if let Some(outcome) = outcome.filter(|_| self.execute(ctx)) {
            self.apply_result_outcome(ctx, outcome);
        }
        // After it: nobody could see what this pass drew when they pressed
        // the key that came with it.
        if let (AppState::ShowingResult { item, .. }, Some(saw)) = (&mut self.app_state, saw) {
            item.saw_memory(saw, now);
            if let HeldKind::Result { draft, .. } = &item.kind {
                // So that it counts when the window goes away without a key.
                if let Some(left) = draft.tick_waits() {
                    ctx.request_repaint_after(left);
                }
            }
        }
    }

    /// Whether Enter may copy a result: not at the end of a word that
    /// somebody types, and with a warning not in the moment it appears.
    fn enter_acts(&mut self, ctx: &egui::Context, item: &HeldWork) -> bool {
        let is_first = ctx.input(|i| {
            let first = widgets::first_written(&i.events);
            let first = first.and_then(|at| i.events.get(at));
            matches!(
                first,
                Some(Event::Key {
                    key: Key::Enter,
                    ..
                })
            )
        });
        let typing = &mut self.key_arming.typing;
        let acts = is_first
            && if item.findings().is_empty() {
                !typing.goes_on()
            } else {
                typing.lets_act()
            };
        if !acts {
            typing.hold_back_enter();
            ctx.request_repaint();
        }
        acts
    }

    /// Effects of the Review result window, separated from drawing.
    pub(super) fn apply_result_outcome(&mut self, ctx: &egui::Context, outcome: ResultOutcome) {
        self.act_on(ctx, outcome);
        self.let_go_of_forgotten();
    }

    fn act_on(&mut self, ctx: &egui::Context, outcome: ResultOutcome) {
        match outcome {
            ResultOutcome::Later => self.later(ctx),
            ResultOutcome::Discard => {
                tracing::info!("result discarded");
                self.dismiss_to_idle(ctx);
            }
            ResultOutcome::Copy => {
                if let AppState::ShowingResult { item, .. } =
                    std::mem::replace(&mut self.app_state, AppState::Idle)
                {
                    self.copy_result(ctx, item);
                }
            }
            ResultOutcome::Changes(open) => self.change_draft(ctx, |draft, first| {
                draft.close_editor(first);
                draft.show_changes(open);
            }),
            ResultOutcome::Edit(open) => self.change_draft(ctx, |draft, first| {
                if open {
                    draft.editing = true;
                } else {
                    draft.close_editor(first);
                }
            }),
            ResultOutcome::Show(version) => {
                self.change_draft(ctx, |draft, first| {
                    draft.close_editor(first);
                    draft.show(version);
                });
                self.key_arming.typing.switched();
            }
            ResultOutcome::CloseNotice => self.change_draft(ctx, |_, _| {}),
            ResultOutcome::Refine(refinement) => self.refine(ctx, refinement),
            ResultOutcome::TranslateAgain => self.translate_again(ctx),
            ResultOutcome::ShowSent => self.show_sent(ctx),
            ResultOutcome::AddToGlossary => self.add_from_review(ctx),
            ResultOutcome::DismissSuggestion => self.dismiss_in_review(),
            ResultOutcome::Remember(on) => {
                let since = self.memory.since();
                self.change_draft(ctx, |draft, first| draft.set_tick(first, since, on));
            }
            ResultOutcome::AskAboutMemory => self.change_draft(ctx, |draft, _| {
                draft.asking = Some(Asking::Open);
            }),
            ResultOutcome::CloseQuestion => self.change_draft(ctx, |draft, _| draft.asking = None),
            ResultOutcome::Forget => self.forget_saved(ctx),
            ResultOutcome::UndoForget => self.undo_forget(ctx),
            ResultOutcome::TurnMemoryOn(on) => {
                self.answer_memory_question(on);
                self.change_draft(ctx, |draft, _| {
                    draft.asking = on.then_some(Asking::TurningOn);
                    draft.asked = false;
                });
            }
        }
    }

    /// Change the versions of the result on screen; `change` also gets the
    /// first one.
    pub(super) fn change_draft(
        &mut self,
        ctx: &egui::Context,
        change: impl FnOnce(&mut super::draft::Draft, &str),
    ) {
        let state = std::mem::replace(&mut self.app_state, AppState::Idle);
        self.app_state = match state {
            AppState::ShowingResult { mut item, banner } => {
                self.finish_check(&mut item);
                if let HeldKind::Result { text, draft, .. } = &mut item.kind {
                    draft.failure = None;
                    change(draft, text);
                }
                AppState::ShowingResult { item, banner }
            }
            other => other,
        };
        ctx.request_repaint();
    }
}
