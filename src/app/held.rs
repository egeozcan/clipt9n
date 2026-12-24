//! Held work, the jobs it comes from, and the guards that keep open
//! work from being replaced (plan §5 "Focus loss never loses work",
//! "Held work", "Open work is protected").
//!
//! Invariant: a result or a failed request is never dropped implicitly.
//! It is either on screen (Review result / Problem view), in
//! `ClipApp::held`, or removed by an explicit user action (Copy succeeded,
//! Discard, or quitting after the one-time confirmation). `held` is
//! in-memory only — consistent with "History stores only copied results".

use std::sync::Arc;

use egui::ViewportCommand;

use crate::actions::{Actions, Intent, Prepared};
use crate::checks::{Finding, Issue};
use crate::config::{Config, GlossaryConfig};
use crate::desktop_io::ClipboardPrint;
use crate::error::TranslateError;
use crate::llm::templates::Templates;
use crate::markup::Template;
use crate::memory::send::Sent;
use crate::platform::Platform;
use crate::translator::{Action, JobParts, PartCount, Translated};
use crate::ui::held::{
    HeldItemView, HeldListModel, HeldListOutcome, ProblemModel, ProblemOutcome, ProblemPrimary,
    QuitModel, QuitOutcome,
};
use crate::ui::memory::earlier_corrections;
use crate::ui::prompt::SourceKind;
use crate::ui::result::{BEFORE_REPLACEMENT, COPY_FAILED};

use super::draft::Draft;
use super::pure;
use super::remember::{Asking, Maker, Saved};
use super::AppState;

/// What the clipboard looked like when the source was captured. Before an
/// *automatic* result write the app re-reads it; a mismatch means the user
/// copied something newer meanwhile and the result is held instead of
/// clobbering it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ClipboardMark {
    /// Platform revision (`NSPasteboard.changeCount`, Windows sequence
    /// number). Preferred whenever the platform has one.
    pub(super) revision: Option<i64>,
    /// Fallback when there is no revision: what the clipboard held at
    /// capture. `None` = unreadable then → any automatic write is held.
    pub(super) print: Option<ClipboardPrint>,
}

/// One dispatched (or about-to-be-dispatched) request: everything needed
/// to deliver it, hold it, or retry it later with the same source.
#[derive(Debug, Clone)]
pub(super) struct Job {
    pub(super) source_text: String,
    pub(super) action: Action,
    pub(super) action_label: String,
    pub(super) overlay_label: String,
    /// Picker slot (1–8) for `last_slot` bookkeeping; 0 = unknown.
    pub(super) slot: u8,
    pub(super) detected_source_lang: Option<String>,
    /// Review before copying (Shift held at pick). Locked at dispatch.
    pub(super) review: bool,
    pub(super) clipboard_mark: ClipboardMark,
    /// Provider origin the request went (or goes) to, for display.
    pub(super) origin: String,
    /// The exact connection (provider, base URL, credential identity) the
    /// request used: a 401 is a repair prompt only while this is still
    /// the running connection.
    pub(super) connection: crate::config::ConnectionId,
    /// Set when this job retries a held Problem or changes a result: its
    /// outcome takes that item's place instead of becoming a new one.
    pub(super) held_id: Option<u64>,
    /// The action this ran ([`crate::actions::Entry::id`]): a retry uses
    /// the connection that action has by then.
    pub(super) action_id: String,
    /// The config the request runs with: the action's connection, model
    /// and glossary choice. Never holds a key.
    pub(super) cfg: Arc<Config>,
    /// Whether sending makes this the last used action.
    pub(super) remember: bool,
    /// It was to replace the selection: said when it is asked about, since
    /// the result is copied then.
    pub(super) replaces: bool,
    /// What is finished of a long text. Every copy of the job shares it, so
    /// a retry sends only the rest.
    pub(super) parts: Arc<JobParts>,
    /// Who translates it. Set when it is sent.
    pub(super) maker: Option<Maker>,
    /// The memory has the translation, and nothing is sent.
    pub(super) saved: Option<Saved>,
    /// It translates the source of a result again.
    pub(super) again: bool,
    /// Corrections in the memory that go along as examples, as the user was
    /// told. Only their ids: they can be deleted while the job waits.
    pub(super) examples: Vec<i64>,
    /// Those that did. Every copy of the job shares it.
    pub(super) sent: Arc<Sent>,
    /// The formatting of a selection that was to be replaced, if the source
    /// has any that can come back.
    pub(super) markup: Option<Arc<Template>>,
    /// It has some that can't, and that the user will miss.
    pub(super) misses_formatting: bool,
}

/// What a job sends, and what the windows call it.
#[derive(Debug, Clone)]
pub(super) struct Request {
    pub(super) action: Action,
    pub(super) action_label: String,
    pub(super) overlay_label: String,
}

/// The provider origin `cfg` sends to (full: scheme, host, port), for
/// display and for telling a retry's origin change.
pub(super) fn origin_of(cfg: &Config) -> String {
    cfg.provider_endpoint()
        .map(|endpoint| endpoint.origin_full())
        .unwrap_or_else(|_| cfg.provider.base_url.clone())
}

impl Job {
    pub(super) fn new(
        run: &Prepared,
        request: Request,
        source_text: String,
        clipboard_mark: ClipboardMark,
    ) -> Self {
        Self {
            detected_source_lang: crate::glossary::detect_source_lang(&source_text)
                .as_deref()
                .and_then(crate::glossary::iso3_to_iso2)
                .map(String::from),
            source_text,
            action: request.action,
            action_label: request.action_label,
            overlay_label: request.overlay_label,
            slot: run.slot,
            review: false,
            clipboard_mark,
            origin: origin_of(&run.cfg),
            connection: run.cfg.connection_id(),
            held_id: None,
            action_id: run.id.clone(),
            cfg: Arc::clone(&run.cfg),
            // An action that asks is never a repeatable default.
            remember: !matches!(run.intent, Intent::EnterCustom),
            replaces: false,
            parts: Arc::default(),
            maker: None,
            saved: None,
            again: false,
            examples: Vec::new(),
            sent: Arc::default(),
            markup: None,
            misses_formatting: false,
        }
    }

    /// Whether the selection had formatting that its result, with `html`,
    /// is without.
    pub(super) fn has_lost_formatting(&self, html: Option<&str>) -> bool {
        (self.markup.is_some() || self.misses_formatting) && html.is_none()
    }

    /// What was copied, for the notification.
    pub(super) fn copied_label(&self, html: Option<&str>) -> String {
        let label = &self.action_label;
        if self.has_lost_formatting(html) {
            format!("{label} — formatting not kept")
        } else {
            label.clone()
        }
    }

    /// "6 of 12 parts are": what is finished of a text with several parts,
    /// if anything is.
    pub(super) fn finished_parts(&self) -> Option<String> {
        let progress = self.parts.progress();
        (progress.finished > 0).then(|| parts_are(progress.finished, progress.parts))
    }

    /// Send over `cfg`'s connection from now on.
    pub(super) fn route_over(&mut self, cfg: Arc<Config>) {
        self.origin = origin_of(&cfg);
        self.connection = cfg.connection_id();
        self.cfg = cfg;
    }
}

fn parts_are(some: usize, parts: usize) -> String {
    format!(
        "{some} of {parts} parts {}",
        if some == 1 { "is" } else { "are" }
    )
}

/// How much of a held text would be sent, and what that depends on besides
/// the glossary. The views ask in every frame, and a long text takes a
/// while to count.
#[derive(Debug)]
pub(super) struct Counted {
    item: u64,
    finished: usize,
    settings: GlossaryConfig,
    templates: Arc<Templates>,
    count: Option<PartCount>,
}

/// Why a request failed, reduced to what the user can do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ProblemCause {
    /// 401/403 — the provider rejected the key.
    KeyRejected,
    /// The connection has no key yet; nothing was sent.
    KeyMissing,
    /// 404 — wrong model or endpoint.
    NotFound,
    /// 429 — rate limited or out of credits.
    RateLimited,
    /// It was never made, or broke off in the middle of the reply.
    ConnectionFailed,
    /// 5xx
    ServerError { status: u16 },
    /// The provider took the request and stayed silent.
    NoReply { seconds: u64 },
    /// The user cancelled it when some of its parts were finished.
    Stopped,
    /// Anything else (template, internal, …). `message` is display-safe
    /// for the in-app Problem view; `category` is the fixed, content-free
    /// text used for anything that leaves the window (OS notifications).
    Other { message: String, category: String },
}

impl ProblemCause {
    pub(super) fn from_error(error: &TranslateError) -> Self {
        match error {
            TranslateError::Provider {
                status: 401 | 403, ..
            } => Self::KeyRejected,
            TranslateError::MissingApiKey { .. } => Self::KeyMissing,
            TranslateError::Provider { status: 404, .. } => Self::NotFound,
            TranslateError::Provider { status: 429, .. } | TranslateError::RateLimited => {
                Self::RateLimited
            }
            TranslateError::Provider { status, .. } if *status >= 500 => {
                Self::ServerError { status: *status }
            }
            TranslateError::Network(_) | TranslateError::Timeout => Self::ConnectionFailed,
            TranslateError::NoReply { seconds } => Self::NoReply { seconds: *seconds },
            other => Self::Other {
                message: other.to_string(),
                category: other.category(),
            },
        }
    }

    /// Plain cause line for the Problem view.
    pub(super) fn describe(&self, origin: &str) -> String {
        match self {
            Self::KeyRejected => format!("{origin} rejected the API key"),
            Self::KeyMissing => format!(
                "No API key for {} yet",
                origin.trim_start_matches("https://")
            ),
            Self::NotFound => "Model or endpoint not found".into(),
            Self::RateLimited => "Rate limited or out of credits".into(),
            Self::ConnectionFailed => format!("The connection to {origin} failed"),
            Self::ServerError { status } => format!("{origin} had a server error ({status})"),
            Self::NoReply { seconds } => format!(
                "{} sent nothing for {seconds} s. If this model needs longer, raise Timeout in Settings.",
                origin.trim_start_matches("https://")
            ),
            Self::Stopped => "Cancelled before it was finished".into(),
            Self::Other { message, .. } => format!("The request failed: {message}"),
        }
    }

    /// Fixed category for an OS notification: never a provider response
    /// body or any source/result text (those may echo the user's text).
    pub(super) fn notification_category(&self) -> String {
        match self {
            Self::KeyRejected => "the provider rejected the API key".into(),
            Self::KeyMissing => "no API key is set".into(),
            Self::NotFound => "the model or endpoint was not found".into(),
            Self::RateLimited => "rate limited or out of credits".into(),
            Self::ConnectionFailed => "the connection to the provider failed".into(),
            Self::ServerError { status } => format!("the provider had a server error ({status})"),
            Self::NoReply { seconds } => format!("the provider sent nothing for {seconds} s"),
            Self::Stopped => "cancelled".into(),
            Self::Other { category, .. } => category.clone(),
        }
    }

    /// Short status naming a single held item on the picker control.
    pub(super) fn status(&self) -> &'static str {
        match self {
            Self::KeyRejected => "Key rejected",
            Self::KeyMissing => "No API key",
            Self::NotFound => "Model not found",
            Self::RateLimited => "Rate limited",
            Self::NoReply { .. } => "No reply",
            Self::Stopped => "Stopped",
            Self::ConnectionFailed | Self::ServerError { .. } | Self::Other { .. } => {
                "Request failed"
            }
        }
    }

    pub(super) fn primary(&self) -> ProblemPrimary {
        match self {
            Self::KeyRejected | Self::KeyMissing | Self::NotFound => ProblemPrimary::OpenSettings,
            Self::RateLimited
            | Self::ConnectionFailed
            | Self::ServerError { .. }
            | Self::NoReply { .. }
            | Self::Stopped
            | Self::Other { .. } => ProblemPrimary::Retry,
        }
    }

    pub(super) fn needs_settings(&self) -> bool {
        matches!(self, Self::KeyRejected | Self::KeyMissing | Self::NotFound)
    }
}

#[derive(Debug, Clone)]
pub(super) enum HeldKind {
    /// A finished result that wasn't copied (review-mode completion after
    /// blur, clipboard changed meanwhile, copy failure, Later).
    Result {
        text: String,
        /// The text with the formatting of the selection, if it has any.
        html: Option<String>,
        /// Why it wasn't copied automatically (`CLIPBOARD_CHANGED`,
        /// `COPY_FAILED`), when there was a reason: Review shows it again
        /// as its banner whenever the result is reopened from Held work.
        reason: Option<String>,
        /// What the user made of `text`.
        draft: Box<Draft>,
        /// What looks damaged in `text`; the versions in `draft` have their
        /// own. The user sees that before the text goes anywhere, and
        /// `reason` doesn't replace it.
        findings: Vec<Finding>,
    },
    /// A failed request with its original source.
    Problem {
        cause: ProblemCause,
        /// Inline-replace failures: Retry would need the old paste
        /// target, so only repair (Open Settings) is offered.
        repair_only: bool,
    },
    /// The text before a replacement that the app didn't confirm: the
    /// job's source.
    Original,
}

impl HeldKind {
    pub(super) fn result(result: Translated, reason: Option<&str>) -> Self {
        let Translated {
            text,
            findings,
            html,
        } = result;
        Self::Result {
            text,
            html,
            reason: reason.map(String::from),
            findings,
            draft: Box::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct HeldWork {
    pub(super) id: u64,
    pub(super) job: Job,
    pub(super) kind: HeldKind,
}

impl HeldWork {
    pub(super) fn status(&self) -> &'static str {
        match &self.kind {
            HeldKind::Result { .. } if self.is_damaged() => "Check result",
            HeldKind::Result { .. } => "Result ready",
            HeldKind::Problem { cause, .. } => cause.status(),
            HeldKind::Original => "Original text",
        }
    }

    fn is_stopped(&self) -> bool {
        let stopped = |cause: &ProblemCause| *cause == ProblemCause::Stopped;
        matches!(&self.kind, HeldKind::Problem { cause, .. } if stopped(cause))
    }

    /// A result that looks damaged.
    pub(super) fn is_damaged(&self) -> bool {
        !self.findings().is_empty()
    }

    /// The text that Review shows and Copy copies; a Problem has none.
    pub(super) fn text(&self) -> Option<&str> {
        match &self.kind {
            HeldKind::Result { text, draft, .. } => Some(draft.text(text)),
            HeldKind::Original => Some(&self.job.source_text),
            HeldKind::Problem { .. } => None,
        }
    }

    /// Whether its text is open for editing.
    pub(super) fn is_edited_now(&self) -> bool {
        matches!(&self.kind, HeldKind::Result { draft, .. } if draft.editing)
    }

    /// The user turned the memory on here and hasn't seen what became of it.
    pub(super) fn waits_for_memory(&self) -> bool {
        matches!(
            &self.kind,
            HeldKind::Result { draft, .. } if draft.asking == Some(Asking::TurningOn)
        )
    }

    /// The memory is on after the question, or `refused` says why not.
    pub(super) fn answered(&mut self, refused: Option<String>) {
        if let HeldKind::Result { draft, .. } = &mut self.kind {
            draft.asking = None;
            draft.failure = refused;
        }
    }

    /// Whether the user is asked if texts are to be remembered.
    pub(super) fn asks(&self) -> bool {
        matches!(&self.kind, HeldKind::Result { draft, .. } if draft.asking.is_some())
    }

    /// The same with its formatting, if there is any: a reply has it, but
    /// not what the user or the service made of it.
    pub(super) fn html(&self) -> Option<&str> {
        match &self.kind {
            HeldKind::Result {
                text, html, draft, ..
            } => html.as_deref().filter(|_| draft.is_as_it_came(text)),
            HeldKind::Original | HeldKind::Problem { .. } => None,
        }
    }

    pub(super) fn can_retry(&self) -> bool {
        matches!(
            self.kind,
            HeldKind::Problem {
                repair_only: false,
                ..
            }
        )
    }
}

/// Record on a held Result why it wasn't copied (`banner`), so reopening
/// it from Held work explains it again. A Review without a banner keeps
/// the reason it already carried.
pub(super) fn with_reason(mut item: HeldWork, banner: Option<String>) -> HeldWork {
    if let (HeldKind::Result { reason, .. }, Some(banner)) = (&mut item.kind, banner) {
        *reason = Some(banner);
    }
    item
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}

/// One-line, bounded snippet of a text for list rows and the Problem view.
fn snippet(text: &str) -> String {
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 120 {
        line
    } else {
        let mut out: String = line.chars().take(119).collect();
        out.push('…');
        out
    }
}

/// `running`: the action of the job that is stopped by it.
fn quit_question(running: Option<&str>, held: usize) -> String {
    let held = match held {
        0 => None,
        1 => Some("discard 1 held result or failed request".to_string()),
        n => Some(format!("discard {n} held results or failed requests")),
    };
    match (running, held) {
        (Some(action), None) => format!("Quit and stop {action}? It isn't finished yet."),
        (Some(action), Some(held)) => format!("Quit, stop {action} and {held}?"),
        (None, held) => format!("Quit and {}?", held.unwrap_or_default()),
    }
}

/// What a blur does to the current state (plan §5 state table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlurAction {
    /// Editors, Custom (and its size-confirm), History, a result that is
    /// being edited: stay put.
    Stay,
    /// Transient pickers/modals: hide, nothing is lost.
    Dismiss,
    /// Visible Translating: hide, forget the previous app, keep the job.
    HideJob,
    /// Review result / Problem view (and a retry's size-confirm): hide
    /// and keep the item as held work.
    Later,
}

/// `source` is where the text in the picker comes from: one that was read
/// from the screen exists nowhere else and stays.
pub(super) fn blur_action(state: &AppState, source: SourceKind) -> BlurAction {
    match state {
        AppState::Settings { .. }
        | AppState::SetupWizard { .. }
        | AppState::ShowingGlossary { .. }
        | AppState::ShowingTemplates { .. }
        | AppState::ShowingHistory { .. }
        | AppState::ShowingMemory { .. }
        | AppState::ReadingScreen { .. }
        | AppState::EditingSource { .. }
        | AppState::EnteringCustom { .. }
        | AppState::ConfirmingSize {
            custom_draft: Some(_),
            ..
        } => BlurAction::Stay,
        AppState::ShowingResult { item, .. } if item.is_edited_now() || item.asks() => {
            BlurAction::Stay
        }
        AppState::ConfirmingSize {
            retry_of: Some(_), ..
        }
        | AppState::ShowingResult { .. }
        | AppState::ShowingProblem { .. } => BlurAction::Later,
        AppState::Translating { visible: true, .. }
        | AppState::TranslatingInline { visible: true, .. }
        | AppState::ConfirmingQuit {
            running: Some(_), ..
        } => BlurAction::HideJob,
        AppState::Translating { visible: false, .. }
        | AppState::Idle
        | AppState::TranslatingInline { visible: false, .. } => BlurAction::Stay,
        AppState::Showing
        | AppState::ConfirmingSize { retry_of: None, .. }
        | AppState::ShowingHeld {
            from_picker: true, ..
        } if source == SourceKind::Screen => BlurAction::Stay,
        AppState::Showing
        | AppState::ShowingHeld { .. }
        | AppState::ConfirmingSize { .. }
        | AppState::ConfirmingTrayHide { .. }
        | AppState::ConfirmingQuit { .. } => BlurAction::Dismiss,
    }
}

/// Custom is an editor that must not float over other apps while
/// unfocused, so it (and its size-confirm) drops always-on-top on blur. The
/// same for a result that is being edited, and for everything that stays
/// because its text is from the screen.
fn floats_only_when_focused(state: &AppState, source: SourceKind) -> bool {
    match state {
        AppState::ShowingResult { item, .. } => item.is_edited_now(),
        AppState::EnteringCustom { .. }
        | AppState::ReadingScreen { .. }
        | AppState::EditingSource { .. }
        | AppState::ConfirmingSize {
            custom_draft: Some(_),
            ..
        } => true,
        AppState::Showing
        | AppState::ConfirmingSize { retry_of: None, .. }
        | AppState::ShowingHeld {
            from_picker: true, ..
        } => source == SourceKind::Screen,
        _ => false,
    }
}

/// Turn `model` to the connection of an action that a request failed on.
/// `false` if there is none like that in the list.
fn repair_action_connection(
    model: &mut crate::ui::settings::SettingsModel,
    cause: &ProblemCause,
    origin: &str,
    connection: &crate::config::ConnectionId,
) -> bool {
    use crate::ui::settings::{key_missing_banner, key_rejected_banner, KeyStorage, SettingsTab};
    let storage = KeyStorage::from_source(&connection.storage);
    let var = &connection.credential;
    let banner = match cause {
        ProblemCause::KeyRejected => key_rejected_banner(origin, storage, var),
        ProblemCause::KeyMissing => key_missing_banner(origin, storage, var),
        _ => format!(
            "{origin}: model or endpoint not found (404). Check the model and the address, then \
             Save."
        ),
    };
    let key = matches!(cause, ProblemCause::KeyRejected | ProblemCause::KeyMissing)
        && storage != KeyStorage::Env;
    let found = model.actions.repair(connection, banner, key);
    if found {
        model.tab = SettingsTab::Actions;
    }
    found
}

impl super::ClipApp {
    // ------------------------------------------------------------------
    // Capture & jobs
    // ------------------------------------------------------------------

    /// Mark the clipboard as it is *now*. Called when a source is captured
    /// (after the selection path restored the previous clipboard); a retry
    /// keeps the mark taken at capture.
    pub(super) fn capture_clipboard_mark(&mut self) -> ClipboardMark {
        let revision = self.desktop_io.clipboard_revision();
        let print = if revision.is_some() {
            None
        } else {
            self.desktop_io.clipboard_print()
        };
        ClipboardMark { revision, print }
    }

    /// Whether the clipboard still matches `mark` (best-effort: the check
    /// and the following write aren't atomic across processes, but the
    /// window is milliseconds). Unknown → `false`, i.e. hold.
    pub(super) fn clipboard_unchanged(&mut self, mark: &ClipboardMark) -> bool {
        match mark.revision {
            Some(revision) => self.desktop_io.clipboard_revision() == Some(revision),
            None => mark.print.is_some() && self.desktop_io.clipboard_print() == mark.print,
        }
    }

    /// Whether the clipboard is known to differ from `mark`. Not the opposite
    /// of [`Self::clipboard_unchanged`]: unknown is `false` here too, so a
    /// text on screen isn't replaced on a guess.
    pub(super) fn clipboard_changed(&mut self, mark: &ClipboardMark) -> bool {
        match (mark.revision, &mark.print) {
            (Some(revision), _) => self
                .desktop_io
                .clipboard_revision()
                .is_some_and(|now| now != revision),
            (None, Some(print)) => self
                .desktop_io
                .clipboard_print()
                .is_some_and(|now| now != *print),
            (None, None) => false,
        }
    }

    /// The origin of the main connection.
    pub(super) fn current_origin(&self) -> String {
        origin_of(&self.cfg)
    }

    /// The standard action of `slot` (1–8) as config.toml alone defines
    /// it: over the main connection, whatever the list says about it.
    pub(super) fn standard_run(&self, slot: u8) -> Option<Prepared> {
        Actions::standard()
            .prepare_row(usize::from(slot).checked_sub(1)?, &self.cfg)?
            .ok()
    }

    /// Build a job for the picker's current source.
    pub(super) fn job_for_current_source(
        &self,
        run: &Prepared,
        request: Request,
        review: bool,
    ) -> Job {
        Job {
            review,
            ..Job::new(
                run,
                request,
                self.prompt_model.clipboard_text.clone(),
                self.source_mark.clone(),
            )
        }
    }

    /// Where a retry of `job` goes now, or why it can't.
    pub(super) fn retry_config(&self, job: &Job) -> Result<Arc<Config>, String> {
        self.actions
            .config_for_retry(&job.action_id, &job.action_label, &job.cfg, &self.cfg)
    }

    /// ", with 2 earlier corrections": what goes along if `job` is sent with
    /// `cfg` now. Empty if nothing does.
    fn along(&self, job: &Job, cfg: Arc<Config>) -> String {
        if job.examples.is_empty() {
            return String::new();
        }
        let mut job = job.clone();
        job.route_over(cfg);
        match self.examples_of(&job).len() {
            0 => String::new(),
            n => format!(", with {}", earlier_corrections(n)),
        }
    }

    /// "6 of 12 parts are": those of a held job that don't have to be sent
    /// again; `None` if everything is sent. A part counts as long as the
    /// model would be told the same about it, so with a changed glossary or
    /// template it can be less than what was finished.
    fn parts_kept(&self, item: u64, job: &Job, cfg: &Config) -> Option<String> {
        let finished = job.parts.progress().finished;
        if finished == 0 {
            return None;
        }
        let mut counted = self.counted.borrow_mut();
        let known = counted.iter().find(|known| {
            (known.item, known.finished) == (item, finished)
                && known.settings == cfg.glossary
                && Arc::ptr_eq(&known.templates, &self.templates)
        });
        let count = match known {
            Some(known) => known.count,
            None => {
                let is_held = |id: u64| self.held.iter().any(|held| held.id == id);
                counted.retain(|old| old.item != item && is_held(old.item));
                let count = self.parts_to_send(job, cfg);
                counted.push(Counted {
                    item,
                    finished,
                    settings: cfg.glossary.clone(),
                    templates: Arc::clone(&self.templates),
                    count,
                });
                count
            }
        };
        count
            .filter(|count| count.missing < count.parts)
            .map(|count| parts_are(count.parts - count.missing, count.parts))
    }

    /// What Retry does with the parts that are finished, if any are.
    fn kept_line(&self, item: u64, job: &Job) -> Option<String> {
        job.finished_parts()?;
        // Another application may have the focus by then.
        let then = if job.replaces {
            " and copies the result"
        } else {
            ""
        };
        Some(match self.parts_kept(item, job, &job.cfg) {
            Some(kept) => format!("{kept} done and kept. Retry continues from there{then}."),
            None => format!(
                "The glossary or a template has changed, so Retry sends the whole text \
                 again{then}."
            ),
        })
    }

    fn next_held_id(&mut self) -> u64 {
        self.next_held_id += 1;
        self.next_held_id
    }

    /// Wrap a finished job as held work, reusing the id of the Problem it
    /// retried so a retry updates that item in place.
    pub(super) fn held_item(&mut self, job: Job, mut kind: HeldKind) -> HeldWork {
        if let HeldKind::Result { text, draft, .. } = &mut kind {
            **draft = Draft::new(&job.action, &job.source_text, text);
        }
        let id = match job.held_id {
            Some(id) => id,
            None => self.next_held_id(),
        };
        HeldWork { id, job, kind }
    }

    /// Put an item into held work, keeping id order (oldest first). An
    /// item with the same id is replaced — that's a retry's outcome.
    pub(super) fn hold(&mut self, mut item: HeldWork) {
        self.finish_check(&mut item);
        if let HeldKind::Result { text, draft, .. } = &mut item.kind {
            draft.close_editor(text);
            // What becomes of a yes is still to be said.
            draft.asking = draft.asking.filter(|asking| *asking != Asking::Open);
        }
        if let Some(existing) = self.held.iter_mut().find(|h| h.id == item.id) {
            *existing = item;
            return;
        }
        let at = self.held.partition_point(|h| h.id < item.id);
        self.held.insert(at, item);
    }

    pub(super) fn take_held(&mut self, id: u64) -> Option<HeldWork> {
        let at = self.held.iter().position(|h| h.id == id)?;
        Some(self.held.remove(at))
    }

    /// Label for the picker's held-work control, if anything is held.
    pub(super) fn held_button_label(&self) -> Option<String> {
        // On its own it could mean the app.
        let status = |item: &HeldWork| match item.is_stopped() {
            true => "Translation stopped",
            false => item.status(),
        };
        crate::ui::held::held_button_label(self.held.len(), self.held.first().map(status))
    }

    /// A rejected key is waiting somewhere (held or on screen): the tray
    /// mirrors it as a warning until the item is resolved.
    pub(super) fn has_key_problem(&self) -> bool {
        let is_key = |item: &HeldWork| {
            matches!(
                item.kind,
                HeldKind::Problem {
                    cause: ProblemCause::KeyRejected,
                    ..
                }
            )
        };
        self.held.iter().any(is_key)
            || matches!(&self.app_state, AppState::ShowingProblem { item, .. } if is_key(item))
    }

    // ------------------------------------------------------------------
    // Focus loss
    // ------------------------------------------------------------------

    /// Apply the blur column of the §5 state table. Runs in `logic()`
    /// *before* channels are drained, so a completion arriving in the same
    /// pass as the blur already sees `previous_app_pid` cleared and never
    /// re-activates an app the user deliberately left.
    pub(super) fn handle_focus_change(&mut self, ctx: &egui::Context) {
        if !super::wants_window(&self.app_state) {
            self.sync_window_level(ctx, true);
            return;
        }
        let focused = ctx.input(|i| i.focused);
        let focused = crate::ui::widgets::moving_took_focus(ctx) || focused;
        self.sync_window_level(ctx, focused);
        if !pure::update_focus_loss_latch(focused, &mut self.has_been_focused) {
            return;
        }
        match blur_action(&self.app_state, self.prompt_model.blur_kind()) {
            BlurAction::Stay => {}
            BlurAction::Dismiss => {
                // The user clicked away on purpose — don't yank them back.
                self.previous_app_pid = None;
                self.dismiss_to_idle(ctx);
            }
            BlurAction::HideJob => {
                self.hide_job(ctx);
                tracing::info!("blur while translating — window hidden, job continues");
            }
            BlurAction::Later => {
                self.previous_app_pid = None;
                self.later(ctx);
            }
        }
    }

    /// Drop always-on-top while an unfocused Custom editor is up; restore
    /// it everywhere else. A window that opened without the focus stays on
    /// top until it had it, or it could be behind the one in use. Sends only on change (see `last_sent_visible`
    /// for why per-frame viewport commands are a CPU trap).
    fn sync_window_level(&mut self, ctx: &egui::Context, focused: bool) {
        // Editor windows sit at the normal level on every platform
        // (`app/window.rs`), with or without native chrome.
        let editor = super::window::EditorKind::of(&self.app_state).is_some();
        let source = self.prompt_model.blur_kind();
        let on_top = !editor
            && (focused
                || !self.has_been_focused
                || !floats_only_when_focused(&self.app_state, source));
        if self.last_sent_on_top == Some(on_top) {
            return;
        }
        self.last_sent_on_top = Some(on_top);
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(if on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }));
    }

    /// "Later": hide whatever is on screen without losing it.
    pub(super) fn later(&mut self, ctx: &egui::Context) {
        match std::mem::replace(&mut self.app_state, AppState::Idle) {
            AppState::ShowingResult { item, banner } => self.hold(with_reason(item, banner)),
            AppState::ShowingProblem { item, .. } => self.hold(item),
            AppState::ConfirmingSize {
                retry_of: Some(item),
                ..
            } => self.hold(*item),
            other => self.app_state = other,
        }
        self.dismiss_to_idle(ctx);
    }

    /// Hide a running job's window; the job keeps going (blur, native
    /// close). The app it was summoned from is forgotten.
    pub(super) fn hide_job(&mut self, ctx: &egui::Context) {
        self.resume_job();
        self.previous_app_pid = None;
        match &mut self.app_state {
            AppState::Translating { visible, .. } | AppState::TranslatingInline { visible, .. } => {
                *visible = false
            }
            _ => {}
        }
        self.set_window_visible(ctx, false);
    }

    /// Re-show a running job's Translating window (progress, Cancel). An
    /// inline replacement is shown too, but nothing is re-armed: its
    /// paste stays bound to the destination captured at the hotkey (and
    /// its own target check), and no previous app is recorded for it.
    pub(super) fn reshow_job(&mut self, ctx: &egui::Context) {
        match &mut self.app_state {
            AppState::Translating { visible, .. } => {
                *visible = true;
                self.capture_previous_app();
            }
            AppState::TranslatingInline { visible, .. } => *visible = true,
            _ => return,
        }
        self.bring_to_front(ctx);
    }

    /// Summon (either hotkey, tray "Translate…"): a hidden running job —
    /// picker or inline — is re-shown; Idle opens the picker via `open`;
    /// anything else is focused. Returns without calling `open` unless
    /// the app was Idle.
    pub(super) fn summon(&mut self, ctx: &egui::Context, open: impl FnOnce(&mut Self)) {
        match &self.app_state {
            AppState::Translating { visible: false, .. }
            | AppState::TranslatingInline { visible: false, .. } => self.reshow_job(ctx),
            AppState::Idle => {
                self.refresh_actions();
                open(self);
            }
            _ => self.bring_to_front(ctx),
        }
    }

    // ------------------------------------------------------------------
    // Open-work guard
    // ------------------------------------------------------------------

    /// One guard for every entry point that replaces the window (tray
    /// Hide icon, Settings, Setup, Glossary, Templates, History, Quit).
    ///
    /// Open work — a dirty editor, the setup wizard, a visible Review
    /// result, a Custom draft (also while it sits in a size-confirm), a
    /// retry waiting in size-confirm, or a job in flight — is focused
    /// instead and `true` ("blocked") is returned. Ownership decides, not
    /// the window name: a Custom draft that moved into `ConfirmingSize` is
    /// still the user's draft. Held (hidden) work never blocks; a visible
    /// Problem view is moved to held work so the caller can replace it.
    pub(super) fn guard_open_work(&mut self, ctx: &egui::Context, entry: &'static str) -> bool {
        self.resume_job();
        let owner = match &self.app_state {
            AppState::Translating { .. } | AppState::TranslatingInline { .. } => {
                Some("a translation is in flight")
            }
            AppState::EnteringCustom { .. }
            | AppState::ConfirmingSize {
                custom_draft: Some(_),
                ..
            } => Some("a custom instruction is open"),
            AppState::ConfirmingSize {
                retry_of: Some(_), ..
            } => Some("a retry is waiting for confirmation"),
            AppState::ShowingResult { .. } => Some("a result is waiting for review"),
            AppState::SetupWizard { .. } => Some("the setup wizard is open"),
            AppState::Settings { model } if crate::ui::settings::settings_dirty(model) => {
                Some("the settings editor has unsaved changes")
            }
            AppState::ShowingGlossary { model } if model.dirty() => {
                Some("the glossary editor has unsaved changes")
            }
            AppState::ShowingTemplates { model } if model.dirty() => {
                Some("the template editor has unsaved changes")
            }
            _ if self.screen_work_is_open() => Some("an edited screen text is open"),
            _ => None,
        };
        if let Some(reason) = owner {
            tracing::info!(entry, reason, "request ignored; focusing open work");
            match self.app_state {
                // A hidden job (picker or inline) comes back as its
                // progress view: the way out is Cancel, right there.
                AppState::Translating { visible: false, .. }
                | AppState::TranslatingInline { visible: false, .. } => self.reshow_job(ctx),
                _ => {
                    self.bring_to_front(ctx);
                    crate::platform::current().activate_app();
                }
            }
            return true;
        }
        if matches!(self.app_state, AppState::ShowingProblem { .. }) {
            if let AppState::ShowingProblem { item, .. } =
                std::mem::replace(&mut self.app_state, AppState::Idle)
            {
                self.hold(item);
            }
        }
        false
    }

    // ------------------------------------------------------------------
    // Quit
    // ------------------------------------------------------------------

    /// Tray Quit. Open work is focused instead (guard); with held work or a
    /// running job the user is asked once; otherwise the app quits.
    pub(super) fn request_quit(&mut self, ctx: &egui::Context) {
        if matches!(self.app_state, AppState::ConfirmingQuit { .. }) {
            // The question is already up: bring it back. Only its own
            // Quit button discards held work — a repeated tray click is
            // not an answer.
            self.bring_to_front(ctx);
            crate::platform::current().activate_app();
            return;
        }
        let (running, retried) = match &self.app_state {
            AppState::Translating { job, retry_of, .. } => {
                (Some(job.action_label.clone()), retry_of.is_some())
            }
            AppState::TranslatingInline { job, .. } => (Some(job.action_label.clone()), false),
            _ => (None, false),
        };
        if running.is_none() && self.guard_open_work(ctx, "quit") {
            self.say_that_edits_are_open();
            return;
        }
        if running.is_none() && self.held.is_empty() {
            self.quit_now(ctx);
            return;
        }
        // What the job retries or changes is lost with it.
        let held = self.held.len() + usize::from(retried);
        let body = quit_question(running.as_deref(), held);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(
            crate::ui::tray_modal::TRAY_HIDE_MODAL_SIZE,
        ));
        self.bring_to_front(ctx);
        crate::platform::current().activate_app();
        let before = std::mem::replace(&mut self.app_state, AppState::Idle);
        self.app_state = AppState::ConfirmingQuit {
            model: QuitModel { body },
            running: running.map(|_| Box::new(before)),
        };
    }

    /// Put the running job back in place of the question whether to quit.
    pub(super) fn resume_job(&mut self) {
        if let AppState::ConfirmingQuit { running, .. } = &mut self.app_state {
            if let Some(job) = running.take() {
                self.app_state = *job;
            }
        }
    }

    pub(super) fn update_confirming_quit(
        &mut self,
        ui: &mut egui::Ui,
        model: QuitModel,
        running: Option<Box<AppState>>,
    ) {
        let ctx = &ui.ctx().clone();
        let click = crate::ui::held::draw_quit(ui, &model);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        self.app_state = AppState::ConfirmingQuit { model, running };
        match click
            .or(esc.then_some(QuitOutcome::Cancel))
            .filter(|_| self.execute(ctx))
        {
            Some(QuitOutcome::Quit) => self.quit_now(ctx),
            Some(QuitOutcome::Cancel) => self.cancel_modal(ctx),
            None => {}
        }
    }

    /// Cancel in a modal: hide, or go back to the job that runs behind it.
    pub(super) fn cancel_modal(&mut self, ctx: &egui::Context) {
        if matches!(
            self.app_state,
            AppState::ConfirmingQuit {
                running: Some(_),
                ..
            }
        ) {
            self.resume_job();
            let visible = super::wants_window(&self.app_state);
            self.set_window_visible(ctx, visible);
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(
            crate::ui::prompt_default_inner_size(&self.cfg.ui),
        ));
        self.dismiss_to_idle(ctx);
    }

    // ------------------------------------------------------------------
    // Held work list
    // ------------------------------------------------------------------

    pub(super) fn open_held_list(&mut self, from_picker: bool) {
        self.app_state = AppState::ShowingHeld {
            expanded: false,
            from_picker,
        };
    }

    pub(super) fn held_list_model(&self, expanded: bool) -> HeldListModel {
        HeldListModel {
            items: self
                .held
                .iter()
                .rev()
                .map(|item| {
                    let (is_problem, can_open_settings) = match &item.kind {
                        HeldKind::Result { .. } | HeldKind::Original => (false, false),
                        HeldKind::Problem { cause, .. } => (true, cause.needs_settings()),
                    };
                    let text = item.text().unwrap_or(&item.job.source_text);
                    let destination = match self.retry_config(&item.job) {
                        Ok(cfg) => {
                            let kept = is_problem
                                .then(|| self.parts_kept(item.id, &item.job, &cfg))
                                .flatten();
                            let origin = origin_of(&cfg);
                            let along = is_problem.then(|| self.along(&item.job, cfg));
                            let along = along.unwrap_or_default();
                            match kept {
                                Some(kept) => {
                                    format!("Retry sends the rest to {origin}{along} ({kept} done)")
                                }
                                None => format!("sends to {origin}{along}"),
                            }
                        }
                        Err(_) => "can't be sent right now".into(),
                    };
                    HeldItemView {
                        id: item.id,
                        status: item.status().to_string(),
                        action_label: item.job.action_label.clone(),
                        snippet: snippet(text),
                        is_problem,
                        check: item.is_damaged(),
                        stopped: item.is_stopped(),
                        can_retry: item.can_retry(),
                        can_open_settings,
                        destination,
                    }
                })
                .collect(),
            expanded,
        }
    }

    pub(super) fn update_showing_held(
        &mut self,
        ui: &mut egui::Ui,
        expanded: bool,
        from_picker: bool,
    ) {
        let ctx = &ui.ctx().clone();
        let model = self.held_list_model(expanded);
        let click = crate::ui::held::draw_list(ui, &model);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let outcome = click.or(esc.then_some(HeldListOutcome::Back));
        self.app_state = AppState::ShowingHeld {
            expanded,
            from_picker,
        };
        // Every action goes through `execute`, including those that keep
        // this view (Discard, Copy original): the key that triggered it is
        // disarmed, so its repeats can't act on the next card.
        if let Some(outcome) = outcome.filter(|_| self.execute(ctx)) {
            self.apply_held_list_outcome(ctx, outcome);
        }
    }

    /// Effects of the held list, separated from drawing for tests.
    pub(super) fn apply_held_list_outcome(
        &mut self,
        ctx: &egui::Context,
        outcome: HeldListOutcome,
    ) {
        let AppState::ShowingHeld {
            expanded,
            from_picker,
        } = self.app_state
        else {
            return;
        };
        match outcome {
            HeldListOutcome::Back => self.leave_held_list(ctx, from_picker),
            HeldListOutcome::ShowOlder => {
                self.app_state = AppState::ShowingHeld {
                    expanded: true,
                    from_picker,
                };
            }
            HeldListOutcome::Show(id) => {
                if let Some(item) = self.take_held(id) {
                    self.show_item(item, None);
                }
            }
            HeldListOutcome::Copy(id) => {
                let Some(item) = self.take_held(id) else {
                    return;
                };
                match &item.kind {
                    // Everything in it was deleted: nothing to copy.
                    HeldKind::Result { .. } if item.text().is_none_or(is_blank) => {
                        self.show_item(item, None);
                    }
                    HeldKind::Result { .. } if item.is_damaged() => self.show_item(item, None),
                    HeldKind::Result { .. } | HeldKind::Original => self.copy_result(ctx, item),
                    HeldKind::Problem { .. } => {
                        if let Err(e) = self.desktop_io.write_clipboard(&item.job.source_text) {
                            tracing::warn!(error = %e, "copy original text failed");
                            self.show_item(item, Some(COPY_FAILED.into()));
                            return;
                        }
                        self.hold(item);
                        self.app_state = AppState::ShowingHeld {
                            expanded,
                            from_picker,
                        };
                    }
                }
            }
            HeldListOutcome::Retry(id) => {
                if let Some(item) = self.take_held(id) {
                    self.retry(ctx, item);
                }
            }
            HeldListOutcome::OpenSettings(id) => {
                let cause = self
                    .held
                    .iter()
                    .find(|h| h.id == id)
                    .and_then(|h| match &h.kind {
                        HeldKind::Problem { cause, .. } => Some((
                            cause.clone(),
                            h.job.origin.clone(),
                            h.job.connection.clone(),
                        )),
                        HeldKind::Result { .. } | HeldKind::Original => None,
                    });
                if let Some((cause, origin, connection)) = cause {
                    self.open_settings_for_repair(ctx, &cause, &origin, &connection);
                }
            }
            HeldListOutcome::Discard(id) => {
                self.take_held(id);
                if self.held.is_empty() {
                    self.leave_held_list(ctx, from_picker);
                }
            }
        }
    }

    /// Back / Esc: return to the picker session it came from (same source;
    /// focus goes back to the slot list), or hide.
    fn leave_held_list(&mut self, ctx: &egui::Context, from_picker: bool) {
        if from_picker {
            self.initial_focus_pending = true;
            self.app_state = AppState::Showing;
        } else {
            self.dismiss_to_idle(ctx);
        }
    }

    /// Put one item on screen: Review result or Problem view. A Result
    /// reopened without a fresh banner shows why it was held.
    pub(super) fn show_item(&mut self, mut item: HeldWork, banner: Option<String>) {
        self.key_arming.typing.another_text();
        if let HeldKind::Result { draft, .. } = &mut item.kind {
            draft.tick_comes_back();
        }
        self.app_state = match &item.kind {
            HeldKind::Result { reason, .. } => AppState::ShowingResult {
                banner: banner.or_else(|| reason.clone()),
                item,
            },
            HeldKind::Original => AppState::ShowingResult {
                banner: banner.or_else(|| Some(BEFORE_REPLACEMENT.into())),
                item,
            },
            HeldKind::Problem { .. } => AppState::ShowingProblem {
                item,
                status: banner,
            },
        };
    }

    /// Copy a Result or an Original. Success: notify, history (an Original
    /// is no result), hide. Failure: the Review window with the copy-failed
    /// banner (Copy stays enabled) — B7.
    pub(super) fn copy_result(&mut self, ctx: &egui::Context, mut item: HeldWork) {
        self.finish_check(&mut item);
        let Some(text) = item.text() else {
            return;
        };
        match self.copy_formatted(text, item.html()) {
            Ok(()) => {
                self.accept_terms(&item);
                self.learn_from(&item);
                let job = &item.job;
                let notified = if matches!(item.kind, HeldKind::Original) {
                    crate::notify::original_copied(&job.action_label)
                } else {
                    // History only after a successful copy.
                    self.schedule_history_insert(job, text);
                    crate::notify::result_copied(&job.action, &job.copied_label(item.html()), text)
                };
                if let Err(e) = notified {
                    tracing::warn!(error = %e, "notification failed");
                }
                self.dismiss_to_idle(ctx);
            }
            Err(e) => {
                tracing::error!(error = %e, "clipboard write failed; result kept for review");
                if let HeldKind::Result { draft, .. } = &mut item.kind {
                    draft.failure = None;
                }
                self.app_state = AppState::ShowingResult {
                    item,
                    banner: Some(COPY_FAILED.into()),
                };
                pure::reset_focus_loss_latch(&mut self.has_been_focused);
                self.set_window_visible(ctx, true);
            }
        }
    }

    /// The request that was to retry or change `item` was cancelled: a
    /// result is back on screen as it was, if the window is; anything else
    /// is held work again.
    pub(super) fn put_back(&mut self, ctx: &egui::Context, item: HeldWork, visible: bool) {
        if visible && matches!(item.kind, HeldKind::Result { .. }) {
            self.show_item(item, None);
        } else {
            self.hold(item);
            self.dismiss_to_idle(ctx);
        }
    }

    /// A result was used although it only lacked glossary terms: the user
    /// doesn't want these here, so they are no reason to warn again.
    fn accept_terms(&mut self, item: &HeldWork) {
        let terms = item.findings().iter().map(|finding| match &finding.issue {
            Issue::Term { source, target } => Some((source.clone(), target.clone())),
            _ => None,
        });
        if let Some(terms) = terms.collect::<Option<Vec<_>>>() {
            self.quiet_terms.extend(terms);
        }
    }

    // ------------------------------------------------------------------
    // Problem view
    // ------------------------------------------------------------------

    pub(super) fn problem_model(&self, item: &HeldWork, status: Option<String>) -> ProblemModel {
        let HeldKind::Problem { cause, .. } = &item.kind else {
            return ProblemModel::default();
        };
        // The full routing identity, not just the origin: two tenants on
        // one gateway share it (`retry_origin_change`, which Retry uses).
        let mut now_job = item.job.clone();
        let (retry_line, origin_change) = match self.retry_config(&item.job) {
            Ok(cfg) => {
                now_job.route_over(cfg);
                let change =
                    super::prompt::retry_origin_change(&now_job, Some(item)).map(|(was, now)| {
                        format!("This request originally went to {was}; a retry sends it to {now}.")
                    });
                let along = self.along(&item.job, Arc::clone(&now_job.cfg));
                let line = format!(
                    "Retry {} — sends to {}{along}",
                    item.job.action_label, now_job.origin
                );
                (line, change)
            }
            Err(why) => (why, None),
        };
        ProblemModel {
            action_label: item.job.action_label.clone(),
            snippet: snippet(&item.job.source_text),
            cause: cause.describe(&item.job.origin),
            primary: Some(cause.primary()),
            can_retry: item.can_retry(),
            retry_line,
            origin_change,
            kept_line: self.kept_line(item.id, &now_job),
            stopped: *cause == ProblemCause::Stopped,
            status,
            item_id: item.id,
        }
    }

    pub(super) fn update_showing_problem(
        &mut self,
        ui: &mut egui::Ui,
        item: HeldWork,
        status: Option<String>,
    ) {
        let ctx = &ui.ctx().clone();
        let model = self.problem_model(&item, status.clone());
        let click = crate::ui::held::draw_problem(ui, &model);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        self.app_state = AppState::ShowingProblem { item, status };
        if let Some(outcome) = click
            .or(esc.then_some(ProblemOutcome::Later))
            .filter(|_| self.execute(ctx))
        {
            self.apply_problem_outcome(ctx, outcome);
        }
    }

    pub(super) fn apply_problem_outcome(&mut self, ctx: &egui::Context, outcome: ProblemOutcome) {
        let AppState::ShowingProblem { item, status } =
            std::mem::replace(&mut self.app_state, AppState::Idle)
        else {
            return;
        };
        match outcome {
            ProblemOutcome::Later => {
                self.app_state = AppState::ShowingProblem { item, status };
                self.later(ctx);
            }
            ProblemOutcome::Discard => {
                tracing::info!("problem discarded");
                self.dismiss_to_idle(ctx);
            }
            ProblemOutcome::Retry if item.can_retry() => self.retry(ctx, item),
            ProblemOutcome::Retry => self.app_state = AppState::ShowingProblem { item, status },
            ProblemOutcome::OpenSettings => {
                let HeldKind::Problem { cause, .. } = &item.kind else {
                    return;
                };
                let (cause, origin, connection) = (
                    cause.clone(),
                    item.job.origin.clone(),
                    item.job.connection.clone(),
                );
                // The Problem stays held: nothing is re-sent automatically.
                self.hold(item);
                self.open_settings_for_repair(ctx, &cause, &origin, &connection);
            }
            ProblemOutcome::CopyOriginal => {
                let status = match self.desktop_io.write_clipboard(&item.job.source_text) {
                    Ok(()) => "Original text copied.".to_string(),
                    Err(e) => {
                        tracing::warn!(error = %e, "copy original text failed");
                        COPY_FAILED.to_string()
                    }
                };
                self.app_state = AppState::ShowingProblem {
                    item,
                    status: Some(status),
                };
            }
        }
    }

    /// Retry a held Problem through the same rules as a fresh send: the
    /// current destination and the size-confirm for large text. Only ever
    /// runs on an explicit user action. The job keeps its *original*
    /// capture mark: anything copied since the source was captured is the
    /// user's newer clipboard, so a completion that no longer matches it is
    /// held for Review instead of overwriting it.
    pub(super) fn retry(&mut self, ctx: &egui::Context, item: HeldWork) {
        if !item.can_retry() || self.provider.is_none() {
            self.hold(item);
            return;
        }
        let mut job = item.job.clone();
        job.held_id = Some(item.id);
        // Another copy of the app may have saved another address.
        self.refresh_actions();
        match self.retry_config(&item.job) {
            Ok(cfg) => job.route_over(cfg),
            Err(why) => {
                // Never sent somewhere the user didn't choose: the text
                // stays, with the reason.
                self.app_state = AppState::ShowingProblem {
                    item,
                    status: Some(why),
                };
                return;
            }
        }
        self.submit_job(ctx, job, None, Some(Box::new(item)));
    }

    /// Bind a repair to the connection that failed — the running one.
    /// When config.toml no longer matches it, the form shows the running
    /// settings and opens on the file-conflict banner: Overwrite saves the
    /// repair over the file, Reload edits the file's version instead —
    /// and any origin other than the running one still needs the explicit
    /// origin-change confirmation (`origin_anchor`).
    fn bind_repair_to_running(&self, model: &mut crate::ui::settings::SettingsModel) {
        model.origin_anchor = Some(self.cfg.clone());
        let same = toml::to_string(&model.cfg).ok() == toml::to_string(&self.cfg).ok();
        if same {
            return;
        }
        let disk = model.baseline;
        let label = self
            .config_path()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config.toml".into());
        model.cfg = self.cfg.clone();
        model.original = self.cfg.clone();
        model.key_storage =
            crate::ui::settings::KeyStorage::from_source(&self.cfg.provider.api_key.source);
        // Save can't replace the file until the user picks Overwrite (or
        // Reload): nothing on disk matches this baseline.
        model.baseline = super::atomic::FileBaseline::of_bytes(b"\0running-config", None);
        let mut conflict = crate::ui::conflict::FileConflict::new(disk, label.clone());
        conflict.detail = Some(format!(
            "{label} was changed since clipt9n loaded it and no longer matches the running \
             connection. This window shows the running settings; Overwrite saves them (and a \
             new key) over the file, Reload edits the file's version instead."
        ));
        model.conflict = Some(conflict);
    }

    /// Open Settings › Provider against the *current* connection with a
    /// repair banner (B6). Keychain/file: key field focused. Env: explain
    /// the variable + relaunch, offer "Use Keychain instead".
    pub(super) fn open_settings_for_repair(
        &mut self,
        ctx: &egui::Context,
        cause: &ProblemCause,
        origin: &str,
        connection: &crate::config::ConnectionId,
    ) {
        if self.guard_open_work(ctx, "settings (repair)") {
            return;
        }
        let mut model = self.build_settings_model();
        if *connection != self.cfg.connection_id()
            && repair_action_connection(&mut model, cause, origin, connection)
        {
            self.show_settings_model(ctx, Box::new(model));
            return;
        }
        self.bind_repair_to_running(&mut model);
        model.tab = crate::ui::settings::SettingsTab::Provider;
        let now = self.current_origin();
        let running = self.cfg.connection_id();
        // The banner and its actions are about the connection on screen
        // now; they're dropped if the form moves to another one.
        model.repair_for = Some(model.draft_connection());
        model.repair_origin = origin.to_string();
        if *connection != running {
            // The failure came from a connection that's no longer the
            // running one — another provider, base URL (two tenants on one
            // gateway share an origin) or credential. Its key belongs to
            // that connection: prompting for a replacement here would
            // store it for the running one and send it there. Say so, and
            // leave the form as an ordinary edit of the running connection.
            model.repair_banner =
                crate::ui::settings::historical_failure_banner(origin, &now, connection, &running);
            model.offer_keychain_switch = false;
            model.focus_key_field = false;
            self.show_settings_model(ctx, Box::new(model));
            return;
        }
        match cause {
            ProblemCause::KeyRejected => {
                let storage = model.key_storage;
                model.repair_banner = crate::ui::settings::key_rejected_banner(
                    origin,
                    storage,
                    &model.cfg.provider.api_key.env_var,
                );
                let env = storage == crate::ui::settings::KeyStorage::Env;
                model.offer_keychain_switch = env;
                model.focus_key_field = !env;
            }
            ProblemCause::KeyMissing => {
                let storage = model.key_storage;
                model.repair_banner = crate::ui::settings::key_missing_banner(
                    origin,
                    storage,
                    &model.cfg.provider.api_key.env_var,
                );
                let env = storage == crate::ui::settings::KeyStorage::Env;
                model.offer_keychain_switch = env;
                model.focus_key_field = !env;
            }
            _ => {
                model.repair_banner = format!(
                    "{origin}: model or endpoint not found (404). Check the model and base URL, then Save."
                );
            }
        }
        self.show_settings_model(ctx, Box::new(model));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held Problem's OS notification names the action and a fixed
    /// category; a 422 body that echoes the source text never reaches it.
    #[test]
    fn problem_notification_omits_provider_body() {
        let err = TranslateError::Provider {
            status: 422,
            message: "invalid request: messages[0].content='secret patient note'".into(),
        };
        let cause = ProblemCause::from_error(&err);
        let body =
            crate::notify::failure_body("Translate to English", &cause.notification_category());
        assert_eq!(
            body,
            "Translate to English failed — the provider rejected the request (422)"
        );
        assert!(!body.contains("secret"));
        for cause in [
            ProblemCause::KeyRejected,
            ProblemCause::NotFound,
            ProblemCause::RateLimited,
            ProblemCause::ConnectionFailed,
            ProblemCause::ServerError { status: 503 },
        ] {
            assert!(!cause.notification_category().is_empty());
        }
    }

    #[test]
    fn errors_map_to_actionable_causes() {
        let provider = |status| TranslateError::Provider {
            status,
            message: String::new(),
        };
        assert_eq!(
            ProblemCause::from_error(&provider(401)),
            ProblemCause::KeyRejected
        );
        assert_eq!(
            ProblemCause::from_error(&provider(403)),
            ProblemCause::KeyRejected
        );
        assert_eq!(
            ProblemCause::from_error(&provider(404)),
            ProblemCause::NotFound
        );
        assert_eq!(
            ProblemCause::from_error(&provider(429)),
            ProblemCause::RateLimited
        );
        assert_eq!(
            ProblemCause::from_error(&provider(503)),
            ProblemCause::ServerError { status: 503 }
        );
        assert_eq!(
            ProblemCause::from_error(&TranslateError::Timeout),
            ProblemCause::ConnectionFailed
        );
        assert_eq!(
            ProblemCause::KeyRejected.primary(),
            ProblemPrimary::OpenSettings
        );
        for cause in [
            ProblemCause::ConnectionFailed,
            ProblemCause::ServerError { status: 503 },
        ] {
            assert_eq!(cause.primary(), ProblemPrimary::Retry);
        }
    }

    /// The connection may have broken off in the middle of a reply, and a
    /// server with an error has answered: neither was out of reach.
    #[test]
    fn nobody_is_said_to_be_out_of_reach() {
        for (cause, view, notification) in [
            (
                ProblemCause::ConnectionFailed,
                "The connection to https://api.openai.com failed",
                "the connection to the provider failed",
            ),
            (
                ProblemCause::ServerError { status: 503 },
                "https://api.openai.com had a server error (503)",
                "the provider had a server error (503)",
            ),
        ] {
            assert_eq!(cause.describe("https://api.openai.com"), view);
            assert_eq!(cause.notification_category(), notification);
        }
    }

    /// The provider can be reached, so "couldn't reach" would send the
    /// user looking in the wrong place.
    #[test]
    fn silence_is_its_own_cause() {
        let cause = ProblemCause::from_error(&TranslateError::NoReply { seconds: 30 });
        assert_eq!(
            cause.describe("https://api.openai.com"),
            "api.openai.com sent nothing for 30 s. If this model needs longer, raise Timeout in Settings."
        );
        assert_eq!(
            cause.notification_category(),
            "the provider sent nothing for 30 s"
        );
        assert_eq!(cause.status(), "No reply");
        assert_eq!(cause.primary(), ProblemPrimary::Retry);
        assert!(!cause.needs_settings());
    }
}
