//! Saved translations in the picker: which rows have one, and what happens
//! when such a row is picked. Nothing is sent then.
//!
//! Only the picker uses them, because it says so before anything happens.
//! Replacing the selection, shortcuts of actions and the command line don't.

use std::sync::Arc;

use super::held::{with_reason, Request};
use super::remember::{template_id, Saved};
use super::AppState;
use crate::actions::{Intent, Prepared};
use crate::config::Config;
use crate::glossary::Glossary;
use crate::memory::{Entry, KeyMark, Recipient, Row};
use crate::translator::{Action, Translated};
use crate::ui::memory::MemoryModel;
use crate::ui::prompt::SourceKind;

/// A row of the picker that translates.
pub(super) struct Asked {
    pub(super) code: String,
    pub(super) label: String,
    pub(super) to: Recipient,
    pub(super) cfg: Arc<Config>,
}

impl Asked {
    fn of(run: &Prepared) -> Option<Self> {
        let Intent::Translate {
            action: Action::Translate { code, label },
            ..
        } = &run.intent
        else {
            return None;
        };
        Some(Self {
            code: code.clone(),
            label: label.clone().unwrap_or_default(),
            to: Recipient {
                connection: run.cfg.connection_id(),
                key_mark: KeyMark::Unknown,
            },
            cfg: Arc::clone(&run.cfg),
        })
    }

    pub(super) fn row<'a>(&'a self, template: &'a str) -> Row<'a> {
        Row {
            code: &self.code,
            label: &self.label,
            template,
            to: &self.to,
            glossary: &self.cfg.glossary,
        }
    }
}

/// Whether the user has to see a saved translation before it is copied: they
/// changed more in it than the wording, maybe a name or a number that was
/// right on that day only.
fn needs_review(entry: &Entry) -> bool {
    entry.corrected && entry.replaced.is_empty()
}

impl super::ClipApp {
    /// What is saved for the picker's text, for each of `runs`.
    fn saved_for(&self, runs: &[Prepared]) -> Vec<Option<(i64, Arc<Entry>)>> {
        let nothing = || vec![None; runs.len()];
        let text = &self.prompt_model.clipboard_text;
        let Some((memory, _)) = self.memory.get().filter(|_| !text.trim().is_empty()) else {
            return nothing();
        };
        let template = template_id(&self.templates);
        let asked: Vec<_> = runs.iter().map(Asked::of).collect();
        let rows = asked.iter().flatten().map(|asked| asked.row(&template));
        let rows: Vec<_> = rows.collect();
        let glossary = Glossary::read_shared(&self.glossary);
        let mut found = memory.find(text, &rows, &glossary).into_iter();
        let saved = asked.iter().map(|asked| {
            asked.as_ref()?;
            let id = found.next()??;
            Some((id, memory.get(id)?))
        });
        saved.collect()
    }

    /// Mark the rows that have a saved translation, and look for examples for
    /// the others.
    pub(super) fn mark_saved_rows(&mut self) {
        self.memory.looking.stop();
        let model = &mut self.prompt_model;
        model.marked = Vec::new();
        model.is_looking = false;
        if model.earlier == Some(false) {
            return;
        }
        let rows = 0..self.prompt_model.actions.len();
        let runs = rows.map(|row| self.actions.prepare_row(row, &self.cfg)?.ok());
        let runs: Vec<_> = runs.collect();
        let (at, runs): (Vec<_>, Vec<_>) = runs
            .into_iter()
            .enumerate()
            .filter_map(|(row, run)| Some((row, run?)))
            .unzip();
        let saved = self.saved_for(&runs);
        let model = &mut self.prompt_model;
        model.earlier = None;
        let mut others = Vec::new();
        for ((row, saved), run) in at.into_iter().zip(saved).zip(&runs) {
            let Some((id, entry)) = saved else {
                others.extend(Asked::of(run).map(|asked| (row, asked)));
                continue;
            };
            model.earlier = Some(true);
            model.marked.push(id);
            let row = &mut model.actions[row];
            row.saved = true;
            row.review |= needs_review(&entry);
        }
        if !self.prompt_model.clipboard_text.trim().is_empty() && self.look_for_examples(others) {
            // The line about them is there from the beginning: nothing may
            // move under the pointer when they are found.
            self.prompt_model.is_looking = true;
            self.prompt_model.earlier = Some(true);
        }
    }

    /// The user wants, or doesn't want, saved translations for this text.
    pub(super) fn use_earlier(&mut self, on: bool) {
        self.prompt_model.earlier = Some(on);
        self.fill_picker_rows();
    }

    /// Open the memory's window on what the picker's marks stand for.
    pub(super) fn show_earlier(&mut self, ctx: &egui::Context) {
        let mut model = MemoryModel::default();
        self.show_memory_in(&mut model, std::time::Instant::now());
        self.after_memory = None;
        let marked = &self.prompt_model.marked;
        if self.prompt_model.has_examples() {
            model.show_only("for this text", marked);
        } else if let Some(id) = marked.first() {
            model.select(*id);
        }
        self.app_state = AppState::ShowingMemory {
            model,
            over_picker: self.prompt_model.source_kind == SourceKind::Screen,
        };
        self.show_memory_window(ctx);
    }

    /// Open the memory's window on the corrections that went along with the
    /// text in Review. It waits in Held work and comes back afterwards.
    pub(super) fn show_sent(&mut self, ctx: &egui::Context) {
        let AppState::ShowingResult { item, banner } =
            std::mem::replace(&mut self.app_state, AppState::Idle)
        else {
            return;
        };
        let (id, sent) = (item.id, item.job.sent.ids());
        self.hold(with_reason(item, banner));
        let mut model = MemoryModel::default();
        self.show_memory_in(&mut model, std::time::Instant::now());
        model.show_only("sent with this text", &sent);
        self.after_memory = Some(id);
        self.app_state = AppState::ShowingMemory {
            model,
            over_picker: false,
        };
        self.show_memory_window(ctx);
    }

    /// Row `position` was picked. If it is marked, its saved translation is
    /// used and nothing is sent. Returns whether that is all.
    pub(super) fn pick_saved(
        &mut self,
        ctx: &egui::Context,
        position: u8,
        run: &Prepared,
        request: &Request,
    ) -> bool {
        let row = usize::from(position).checked_sub(1);
        let row = row.and_then(|row| self.prompt_model.actions.get(row));
        if !row.is_some_and(|row| row.saved) {
            return false;
        }
        let saved = self.saved_for(std::slice::from_ref(run)).pop().flatten();
        let asks_for_review = std::mem::take(&mut self.pending_preview);
        let Some((id, entry)) = saved else {
            // The row said that it sends nothing.
            tracing::info!("a saved translation is gone");
            self.fill_picker_rows();
            self.prompt_model.notice =
                Some("The saved translation isn't there any more. Choose again.".into());
            return true;
        };
        let review = asks_for_review || needs_review(&entry);
        let mut job = self.job_for_current_source(run, request.clone(), review);
        job.saved = Some(Saved::new(id, &entry));
        self.record_use(&job);
        let result = Translated {
            text: entry.target.clone(),
            findings: Vec::new(),
            html: None,
        };
        self.deliver_result(ctx, job, result, true);
        true
    }
}
