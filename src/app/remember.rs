//! What Review has to do with the translation memory: what a copy teaches,
//! and what the window says about it.
//!
//! Invariant: nothing is stored that the user didn't leave with a tick on
//! screen, and nothing after they deleted something meanwhile.

use std::sync::Arc;
use std::time::Instant;

use super::atomic::fnv1a;
use super::draft::{Draft, Ticked};
use super::held::{HeldKind, HeldWork, Job};
use super::memory::{self, AppMemory};
use super::AppState;
use crate::config::ConnectionId;
use crate::llm::templates::{TemplateKind, Templates};
use crate::llm::LlmProvider;
use crate::memory::learn::{same_text, Copied, Verdict};
use crate::memory::{Entry, KeyMark, Memory, Recipient, Suggestion};
use crate::translator::Action;
use crate::ui::history::ago_label;
use crate::ui::memory::Status;
use crate::ui::result::{self, MemoryRow, Says};

/// Copies in which the question may stand unanswered.
const ASKED: u8 = 3;

/// Tells the user's template for translations from others and from ours.
pub(super) fn template_id(templates: &Templates) -> String {
    if templates.is_built_in(TemplateKind::Translate) {
        return "built-in".into();
    }
    let source = templates.source(TemplateKind::Translate);
    format!("{:016x}", fnv1a(source.as_bytes()))
}

/// Who translated a text.
#[derive(Clone)]
pub(super) struct Maker {
    pub(super) connection: ConnectionId,
    pub(super) template: String,
    /// It has the key that was used. Settings may have another one by the
    /// time the user copies the text. `None` until the request starts.
    pub(super) provider: Option<Arc<dyn LlmProvider>>,
    /// Who made the parts that were finished before a retry.
    pub(super) before: Option<Box<Maker>>,
}

impl Maker {
    /// A text belongs to a service and a key only if all of it was sent there.
    fn recipient(&self, memory: &Memory) -> Recipient {
        let mark = self.provider.as_ref().map(|p| p.key_mark(memory));
        let mut recipient = Recipient {
            connection: self.connection.clone(),
            key_mark: mark.unwrap_or(KeyMark::Unknown),
        };
        if let Some(before) = &self.before {
            if !before.recipient(memory).same(&recipient) {
                recipient.key_mark = KeyMark::Unknown;
            }
        }
        recipient
    }
}

impl std::fmt::Debug for Maker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Maker")
            .field("connection", &self.connection)
            .field("template", &self.template)
            .finish_non_exhaustive()
    }
}

/// Which entry of the memory a result is. Its text isn't here: the user can
/// delete the entry while the result waits.
#[derive(Debug, Clone)]
pub(super) struct Saved {
    pub(super) id: i64,
    pub(super) created: i64,
    made_by: Recipient,
    template: String,
}

impl Saved {
    pub(super) fn new(id: i64, entry: &Entry) -> Self {
        Self {
            id,
            created: entry.created,
            made_by: entry.made_by.clone(),
            template: entry.template.clone(),
        }
    }
}

/// Who made the text that the user corrected.
#[derive(Debug, Clone)]
enum By {
    Service(Maker),
    /// The memory. The service that made the entry has seen the text.
    Saved(Saved),
}

/// The translation in Review, as something to learn from.
pub(super) struct Translation<'a> {
    job: &'a Job,
    code: &'a str,
    label: &'a str,
    by: By,
    /// The entry that it came from is still in the memory.
    is_stored: bool,
    /// The user saw what was saved for this text and asked for another one.
    again: bool,
    offered: &'a str,
    copied: &'a str,
    warned: bool,
}

impl<'a> Translation<'a> {
    /// `None` if the text isn't a translation, or if the service changed it
    /// afterwards: then nobody can tell what is a correction.
    pub(super) fn of(item: &'a HeldWork, memory: &AppMemory) -> Option<Self> {
        let (HeldKind::Result { text, draft, .. }, Action::Translate { code, label }) =
            (&item.kind, &item.job.action)
        else {
            return None;
        };
        let job = &item.job;
        let (version, maker) = draft.translation()?;
        let by = match (version, &job.saved) {
            (0, Some(saved)) => By::Saved(saved.clone()),
            (0, None) => By::Service(job.maker.clone()?),
            _ => By::Service(maker?.clone()),
        };
        Some(Self {
            job,
            code,
            label: label.as_deref().unwrap_or_default(),
            is_stored: matches!(&by, By::Saved(saved) if memory.has(saved.id)),
            by,
            again: version > 0,
            offered: draft.version(version, text),
            copied: draft.text(text),
            warned: item.is_damaged(),
        })
    }

    /// The entry that the text is, or was, letter for letter.
    pub(super) fn saved(&self) -> Option<&Saved> {
        match &self.by {
            By::Saved(saved) if !self.is_edited() => Some(saved),
            _ => None,
        }
    }

    /// Whether its source has the term, in the same two languages.
    pub(super) fn has(&self, one: &Suggestion) -> bool {
        self.code == one.code
            && self.job.detected_source_lang.as_ref() == Some(&one.lang)
            && one.is_about(&self.job.source_text)
    }

    fn is_edited(&self) -> bool {
        !same_text(self.offered, self.copied)
    }

    /// Two letters.
    fn language(&self) -> String {
        self.code.chars().take(2).collect::<String>().to_lowercase()
    }

    fn verdict(&self) -> Verdict {
        Copied {
            language: &self.language(),
            source: &self.job.source_text,
            offered: self.offered,
            copied: self.copied,
            refined: false,
            warned: self.warned,
        }
        .verdict()
    }

    fn to_learn(&self) -> ToLearn {
        ToLearn {
            language: self.language(),
            source: self.job.source_text.clone(),
            offered: self.offered.to_string(),
            copied: self.copied.to_string(),
            warned: self.warned,
            lang: self.job.detected_source_lang.clone(),
            code: self.code.to_string(),
            label: self.label.to_string(),
            by: self.by.clone(),
            again: self.again,
        }
    }
}

/// The same for the thread that learns from it.
struct ToLearn {
    language: String,
    source: String,
    offered: String,
    copied: String,
    warned: bool,
    lang: Option<String>,
    code: String,
    label: String,
    by: By,
    again: bool,
}

impl ToLearn {
    /// Takes up to 0.2 s.
    fn entries(&self, memory: &Memory, now: i64) -> Vec<Entry> {
        let copied = Copied {
            language: &self.language,
            source: &self.source,
            offered: &self.offered,
            copied: &self.copied,
            refined: false,
            warned: self.warned,
        };
        let lessons = copied.lessons();
        if lessons.is_empty() {
            return Vec::new();
        }
        let (made_by, template) = match &self.by {
            By::Service(maker) => (maker.recipient(memory), &maker.template),
            By::Saved(saved) => (saved.made_by.clone(), &saved.template),
        };
        let entry = |lesson: crate::memory::learn::Lesson| Entry {
            kind: lesson.kind,
            corrected: lesson.corrected,
            source: lesson.source,
            target: lesson.target,
            lang: self.lang.clone(),
            code: self.code.clone(),
            label: self.label.clone(),
            template: template.clone(),
            made_by: made_by.clone(),
            replaced: lesson.replaced,
            from: None,
            created: now,
            used: now,
            sent: 0,
            sent_to: None,
            sent_at: None,
        };
        lessons.into_iter().map(entry).collect()
    }
}

/// The verdict on the text in Review, which is asked for in every frame.
pub(super) struct Judged {
    item: u64,
    offered: String,
    copied: String,
    warned: bool,
    verdict: Verdict,
}

impl Judged {
    fn is_for(&self, item: u64, translation: &Translation<'_>) -> bool {
        self.item == item
            && self.warned == translation.warned
            && self.copied == translation.copied
            && self.offered == translation.offered
    }
}

/// How far the user is with the question whether to remember texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Asking {
    /// The question is on screen.
    Open,
    /// They said yes, and the keychain may ask them something, too.
    TurningOn,
}

/// What Review says about the translation `item`. `suggested`: a term in it for
/// the glossary. `may_ask`: the memory is off, and the user was never asked.
fn memory_row(
    item: u64,
    translation: &Translation<'_>,
    draft: &Draft,
    verdict: Verdict,
    memory: &AppMemory,
    suggested: Option<Suggestion>,
    may_ask: bool,
) -> MemoryRow {
    let is_on = matches!(memory.status(), Status::On { .. });
    let (saved, is_gone) = match &translation.by {
        By::Saved(saved) if translation.is_stored => {
            let stored = ago_label(saved.created, None);
            (Some(Says::Saved { stored, is_on }), false)
        }
        By::Saved(_) => (None, true),
        By::Service(_) => (None, false),
    };
    let forgotten = memory.forgotten.as_ref();
    let forgotten = forgotten.filter(|forgotten| is_gone && forgotten.item == item);
    let can_undo = forgotten.is_some();
    // The answer to the click, also about a text that the user had edited.
    // With the next change there are other things to say.
    let text = fnv1a(translation.copied.as_bytes());
    let answers = forgotten.is_some_and(|forgotten| forgotten.text == text);
    let gone = Says::Forgotten { can_undo };
    // Those of the first translation: another one was made without any.
    let sent = Some(translation.job.sent.ids()).filter(|ids| !ids.is_empty() && !translation.again);
    let sent = sent.map(|ids| Says::SentWith {
        count: ids.len(),
        can_show: is_on && ids.iter().any(|id| memory.has(*id)),
    });
    let kept_out = match verdict {
        Verdict::Credential => Some(Says::Secret),
        Verdict::Private => Some(Says::Private),
        Verdict::Remember | Verdict::No => None,
    };
    let asks = may_ask && translation.is_edited() && verdict == Verdict::Remember;
    let says = saved
        .or(answers.then(|| gone.clone()))
        .or(kept_out.filter(|_| is_on))
        .or(sent)
        .or((draft.asking == Some(Asking::TurningOn)).then_some(Says::TurningOn))
        .or((is_gone && !translation.is_edited()).then_some(gone))
        .or(suggested.map(Says::Often))
        .or(asks.then_some(Says::Ask));
    MemoryRow {
        says,
        tick: (is_on && verdict == Verdict::Remember).then_some(!draft.unticked),
        question: draft.asking == Some(Asking::Open),
    }
}

/// What the user can see of the memory line once a pass is over.
pub(super) struct Saw {
    item: u64,
    has_tick: bool,
    ticked: Option<Ticked>,
    asked: bool,
    suggested: Option<Suggestion>,
}

impl HeldWork {
    /// What a pass drew at `now`.
    pub(super) fn saw_memory(&mut self, saw: Saw, now: Instant) {
        if self.id != saw.item {
            return;
        }
        if let HeldKind::Result { draft, .. } = &mut self.kind {
            draft.saw_tick(saw.has_tick, saw.ticked, now);
            draft.asked |= saw.asked;
            if let Some(one) = &saw.suggested {
                draft.saw_suggestion(one);
            }
        }
    }
}

impl super::ClipApp {
    /// Who will have translated what is sent with `connection` now.
    pub(super) fn maker(&self, connection: &ConnectionId) -> Maker {
        Maker {
            connection: connection.clone(),
            template: template_id(&self.templates),
            provider: None,
            before: None,
        }
    }

    /// Who will have translated `job` when it is sent now. A retry doesn't
    /// send the parts again that are finished.
    pub(super) fn maker_of(&self, job: &Job) -> Maker {
        let kept = job.parts.progress().finished > 0;
        let before = job.maker.clone().filter(|_| kept).map(Box::new);
        Maker {
            before,
            ..self.maker(&job.connection)
        }
    }

    pub(super) fn memory_row(&mut self, item: &HeldWork) -> MemoryRow {
        let (Some(translation), HeldKind::Result { draft, .. }) =
            (Translation::of(item, &self.memory), &item.kind)
        else {
            return MemoryRow::default();
        };
        let status = self.memory.status();
        let may_ask = status == Status::Off { stored: 0 }
            && self.state.memory_question < ASKED
            && self.cfg.history.enabled
            && self.cfg.history.store_text;
        let looks = may_ask || matches!(status, Status::On { .. });
        let verdict = match &self.judged {
            _ if !looks || translation.saved().is_some() => Verdict::No,
            Some(judged) if judged.is_for(item.id, &translation) => judged.verdict,
            _ => {
                let verdict = translation.verdict();
                self.judged = Some(Judged {
                    item: item.id,
                    offered: translation.offered.into(),
                    copied: translation.copied.into(),
                    warned: translation.warned,
                    verdict,
                });
                verdict
            }
        };
        // A warning comes first.
        let suggested = match translation.warned {
            true => None,
            false => self.suggestion_for(item.id, &translation, draft.suggested),
        };
        memory_row(
            item.id,
            &translation,
            draft,
            verdict,
            &self.memory,
            suggested,
            may_ask,
        )
    }

    /// What of `row` was drawn with the text of `item` in this pass.
    pub(super) fn saw_memory_row(
        &self,
        ctx: &egui::Context,
        item: &HeldWork,
        row: &MemoryRow,
    ) -> Option<Saw> {
        let HeldKind::Result { text, draft, .. } = &item.kind else {
            return None;
        };
        let seen = result::memory_seen(ctx);
        let since = self.memory.since();
        let has_tick = seen.tick && row.tick.is_some();
        let since = since.filter(|_| has_tick && row.tick == Some(true));
        let says = row.says.as_ref().filter(|_| seen.says);
        Some(Saw {
            item: item.id,
            has_tick,
            ticked: since.map(|since| draft.tick(text, since)),
            asked: matches!(says, Some(Says::Ask)),
            suggested: match says {
                Some(Says::Often(one)) => Some(one.clone()),
                _ => None,
            },
        })
    }

    /// The user answered the question.
    pub(super) fn answer_memory_question(&mut self, turn_on: bool) {
        self.set_memory_question(ASKED);
        if turn_on {
            self.memory.turn_on();
        }
    }

    /// The user doesn't want the saved translation on screen any more. Its
    /// text stays there, and its tick is off: nothing may bring back what was
    /// just deleted unless the user says so.
    pub(super) fn forget_saved(&mut self, ctx: &egui::Context) {
        let AppState::ShowingResult { item, .. } = &self.app_state else {
            return;
        };
        if let (Some(saved), HeldKind::Result { draft, text, .. }) = (&item.job.saved, &item.kind) {
            let shown = draft.text(text);
            self.memory.forget(saved.id, item.id, shown, draft.unticked);
            self.change_draft(ctx, |draft, _| draft.unticked = true);
        }
    }

    /// The user wants it back after all.
    pub(super) fn undo_forget(&mut self, ctx: &egui::Context) {
        let AppState::ShowingResult { item, .. } = &self.app_state else {
            return;
        };
        if let Some(was_unticked) = self.memory.undo_forget(item.id) {
            self.change_draft(ctx, |draft, _| draft.unticked = was_unticked);
        }
    }

    /// What was deleted in Review is gone for good when it shows something
    /// else.
    pub(super) fn let_go_of_forgotten(&mut self) {
        let shown = match &self.app_state {
            AppState::ShowingResult { item, .. } => Some(item.id),
            _ => None,
        };
        let forgotten = &mut self.memory.forgotten;
        if forgotten.as_ref().map(|forgotten| forgotten.item) != shown {
            *forgotten = None;
        }
    }

    pub(super) fn set_memory_question(&mut self, asked: u8) {
        if self.state.memory_question == asked {
            return;
        }
        self.state.memory_question = asked;
        if let Err(e) = self.state.save(&self.state_path) {
            tracing::warn!(error = %e, "state.toml save failed");
        }
    }

    /// The result of `job` was copied. If the memory had it, it was useful.
    pub(super) fn used_saved(&self, job: &Job) {
        if let (Some(saved), Some((memory, _))) = (&job.saved, self.memory.get()) {
            memory.used(saved.id, memory::now());
        }
    }

    /// `item` was copied.
    pub(super) fn learn_from(&mut self, item: &HeldWork) {
        let HeldKind::Result { text, draft, .. } = &item.kind else {
            return;
        };
        if draft.asked {
            let asked = self.state.memory_question.saturating_add(1);
            self.set_memory_question(asked.min(ASKED));
        }
        let translation = Translation::of(item, &self.memory);
        let (Some(translation), Some((memory, since))) = (translation, self.memory.get()) else {
            return;
        };
        if translation.saved().is_some() {
            self.used_saved(&item.job);
            return;
        }
        if !draft.is_ticked(text, since) {
            return;
        }
        let (memory, to_learn) = (Arc::clone(memory), translation.to_learn());
        let before = self.learning.take();
        let learn = move || {
            // In the order of the copies: the last one counts. And who waits
            // for this one waits for all.
            join(before);
            let now = memory::now();
            let entries = to_learn.entries(&memory, now);
            memory.remember(entries, to_learn.again, now, since.deletions);
        };
        let started = std::thread::Builder::new()
            .name("clipt9n-learn".into())
            .spawn(learn);
        match started {
            Ok(learning) => self.learning = Some(learning),
            Err(e) => tracing::warn!(error = %e, "a copy isn't remembered"),
        }
    }

    /// Wait for all that was just copied, which takes a moment only. Before the
    /// memory is closed.
    pub(super) fn finish_learning(&mut self) {
        join(self.learning.take());
    }
}

fn join(learning: Option<std::thread::JoinHandle<()>>) {
    if learning.is_some_and(|learning| learning.join().is_err()) {
        tracing::warn!("learning from a copy failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_template_is_known_by_what_it_says() {
        let built_in = Templates::built_in();
        assert_eq!(template_id(&built_in), "built-in");
        let own = |text: &str| {
            let source = |kind| built_in.source(kind);
            let own = Templates::from_sources_for_test(
                text,
                source(TemplateKind::FixGrammar),
                source(TemplateKind::Rewrite),
                source(TemplateKind::Custom),
            );
            template_id(&own.unwrap())
        };
        let id = own("Translate to {{ target_language }}.");
        assert_eq!(id, own("Translate to {{ target_language }}."));
        assert_ne!(id, own("Translate into {{ target_language }}."));
        assert_eq!(id.len(), 16);
        assert_eq!(own(built_in.source(TemplateKind::Translate)), "built-in");
    }
}
