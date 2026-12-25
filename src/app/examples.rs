//! Corrections that go along with a request as examples.
//!
//! - Only the picker brings a job any, because its rows say so before
//!   anything is sent. Replacing the selection, shortcuts of actions, the
//!   changes in Review and the command line have none.
//! - A job gets the entries that its row had a mark for, and only if that
//!   mark was on screen for a moment, together with the line that declines
//!   them. In a window without room for that line nothing goes along.
//! - Whether each may still go is looked at whenever it is said again, and
//!   before each request (`memory/send.rs`).
//! - Looking for them can take seconds for a long text, so that is done on a
//!   thread of its own.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;
use std::time::Instant;

use super::draft::TICK_SEEN;
use super::held::Job;
use super::memory::News;
use super::remember::template_id;
use super::saved::Asked;
use crate::config::Config;
use crate::glossary::{detect_source_lang, iso3_to_iso2, Glossary};
use crate::llm::LlmProvider;
use crate::memory::send::Examples;
use crate::memory::{choose, KeyMark, Memory, Recipient};
use crate::translator::{pieces_of, Action};

/// The search for the rows of the picker.
#[derive(Default)]
pub(super) struct Looking {
    /// Another number for each search. One whose number is out of date stops.
    number: Arc<AtomicU64>,
    /// The rows that the last one is for.
    rows: Vec<usize>,
    /// What it found for each of them.
    found: Option<Vec<Vec<i64>>>,
    /// The rows with a mark on screen, and since when.
    shown_since: Vec<(usize, Instant)>,
}

impl Looking {
    /// Nothing that is found from now on is of use any more.
    pub(super) fn stop(&mut self) -> u64 {
        self.found = None;
        self.shown_since.clear();
        self.number.fetch_add(1, Ordering::Relaxed) + 1
    }

    #[cfg(test)]
    pub(super) fn is_searching(&self) -> bool {
        Arc::strong_count(&self.number) > 1
    }

    /// As if the marks had been there for that much longer.
    #[cfg(test)]
    pub(super) fn shown_earlier(&mut self, by: Duration) {
        for (_, since) in &mut self.shown_since {
            *since -= by;
        }
    }

    /// As if they had only just come, however slow the machine is.
    #[cfg(test)]
    pub(super) fn shown_just_now(&mut self) {
        for (_, since) in &mut self.shown_since {
            *since = Instant::now() + Duration::from_secs(60);
        }
    }

    pub(super) fn ended(&mut self, number: u64, found: Vec<Vec<i64>>) {
        if self.number.load(Ordering::Relaxed) == number {
            self.found = Some(found);
        }
    }
}

impl super::ClipApp {
    /// The service that a request with `cfg` goes to now, with its key.
    /// Without one that is in use already, the key isn't known: only a
    /// request reads it, see [`super::providers`].
    pub(super) fn recipient_of(&self, cfg: &Config, memory: &Memory) -> Recipient {
        let provider: Option<Arc<dyn LlmProvider>> = if cfg.provider == self.cfg.provider {
            self.provider.clone()
        } else {
            self.providers.in_use(cfg)
        };
        let key_mark = provider.map_or(KeyMark::Unknown, |provider| provider.key_mark(memory));
        Recipient {
            connection: cfg.connection_id(),
            key_mark,
        }
    }

    /// Look for corrections that resemble the picker's text, for the rows of
    /// `asked`. Returns whether there may be any.
    pub(super) fn look_for_examples(&mut self, asked: Vec<(usize, Asked)>) -> bool {
        let number = self.memory.looking.stop();
        let Some((memory, _)) = self.memory.get().filter(|(memory, _)| memory.sends()) else {
            return false;
        };
        let memory = Arc::clone(memory);
        let template = template_id(&self.templates);
        let mut asked = asked;
        for (_, asked) in &mut asked {
            asked.to = self.recipient_of(&asked.cfg, &memory);
        }
        asked.retain(|(_, asked)| memory.may_have_examples(&asked.row(&template)));
        if asked.is_empty() {
            return false;
        }
        let (rows, asked): (Vec<usize>, Vec<Asked>) = asked.into_iter().unzip();
        self.memory.looking.rows = rows;
        let is_current = {
            let current = Arc::clone(&self.memory.looking.number);
            move || current.load(Ordering::Relaxed) == number
        };
        let text = self.prompt_model.clipboard_text.clone();
        let (templates, glossary) = (self.templates.clone(), self.glossary.clone());
        self.memory.on_a_thread("clipt9n-examples", move || {
            let glossary = Glossary::read_shared(&glossary).clone();
            let lang = detect_source_lang(&text);
            let jobs: Vec<_> = asked
                .iter()
                .map(|asked| choose::Job {
                    row: asked.row(&template),
                    lang: lang.as_deref().and_then(iso3_to_iso2),
                    glossary: &glossary,
                })
                .collect();
            // They are cut in the same way for every language.
            let action = Action::Translate {
                code: asked[0].code.clone(),
                label: Some(asked[0].label.clone()),
            };
            let parts = pieces_of(&action, &templates, &text);
            let parts: Vec<&str> = parts.iter().map(|(part, _)| *part).collect();
            News::Examples(number, memory.examples(&parts, &jobs, is_current))
        })
    }

    /// Mark the rows of the picker that examples were found for.
    pub(super) fn mark_example_rows(&mut self) {
        let looking = &mut self.memory.looking;
        let Some(found) = looking.found.take() else {
            return;
        };
        let model = &mut self.prompt_model;
        model.is_looking = false;
        for (row, ids) in looking.rows.iter().zip(found) {
            for id in &ids {
                if !model.marked.contains(id) {
                    model.marked.push(*id);
                }
            }
            if let Some(row) = model.actions.get_mut(*row) {
                row.examples = ids;
            }
        }
    }

    /// The picker was drawn.
    pub(super) fn picker_shown(&mut self) {
        let rows = &self.picker_search.announced;
        let shown = &mut self.memory.looking.shown_since;
        shown.retain(|(row, _)| rows.contains(row));
        for row in rows {
            if !shown.iter().any(|(other, _)| other == row) {
                shown.push((*row, Instant::now()));
            }
        }
    }

    /// The examples that go along with row `position`: those it has a mark
    /// for. None if that isn't on screen, or has only just appeared: the user
    /// may have pressed the key without having seen it.
    pub(super) fn announced_examples(&self, position: u8) -> Vec<i64> {
        let mut shown = self.memory.looking.shown_since.iter();
        let is_picked = |row: usize| row + 1 == usize::from(position);
        let shown = shown.find(|(row, since)| is_picked(*row) && since.elapsed() >= TICK_SEEN);
        let row = shown.and_then(|(row, _)| self.prompt_model.actions.get(*row));
        row.map(|row| row.examples.clone()).unwrap_or_default()
    }

    /// Those of the examples of `job` that go along if it is sent now: at
    /// most as many, if a part isn't sent again or the glossary has changed.
    pub(super) fn examples_of(&self, job: &Job) -> Vec<i64> {
        let Some((memory, _)) = self.memory.get().filter(|_| !job.examples.is_empty()) else {
            return Vec::new();
        };
        let to = self.recipient_of(&job.cfg, memory);
        let there = memory.may_send(&job.examples, &to);
        let ids = job.examples.iter().copied();
        ids.filter(|id| there.contains_key(id)).collect()
    }

    /// How many the user is told about before `job` is sent.
    pub(super) fn examples_along(&self, job: &Job) -> usize {
        let left = job.parts.examples_left();
        self.examples_of(job).len().min(left)
    }
}

/// What the worker of `job` sends along. `provider` is the one it uses.
pub(super) fn examples_for<'a>(
    job: &Job,
    memory: Option<Arc<Memory>>,
    provider: &dyn LlmProvider,
    terms: &'a Glossary,
) -> Option<Examples<'a>> {
    let Action::Translate { code, label } = &job.action else {
        return None;
    };
    let memory = memory.filter(|_| !job.examples.is_empty())?;
    Some(Examples {
        ids: job.examples.clone(),
        lang: job.detected_source_lang.clone(),
        code: code.clone(),
        label: label.clone().unwrap_or_default(),
        template: job.maker.as_ref()?.template.clone(),
        glossary: job.cfg.glossary.clone(),
        terms,
        to: Recipient {
            connection: job.connection.clone(),
            key_mark: provider.key_mark(&memory),
        },
        address: job.origin.clone(),
        sent: Arc::clone(&job.sent),
        memory,
    })
}
