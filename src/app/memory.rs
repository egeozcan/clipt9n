//! The translation memory in the running app: opening it in the background,
//! the state it is in, and its window.
//!
//! The file and the keychain can make a caller wait, so everything that
//! opens the file runs on a thread of its own and reports back through a
//! channel that [`super::ClipApp::drain_memory`] reads.

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, RwLock};
use std::time::{Duration, Instant};

use egui::ViewportCommand;

use super::atomic::fnv1a;
use super::examples::Looking;
use super::held::origin_of;
use super::history::UNDO_WINDOW;
use super::suggested::{After, Made, Suggested};
use super::{pure, AppState};
use crate::glossary::Glossary;
pub(super) use crate::memory::now;
use crate::memory::{Entry, Event, KeyStore, Memory, MemoryError, Notify, Opened, Suggestion};
use crate::platform::Platform;
use crate::ui::history::HistoryCommand;
use crate::ui::memory::{self as view, Attempt, MemoryModel, MemoryOutcome, Status};

/// Next to history.db.
const FILE: &str = "memory.db";
/// Quitting waits this long at most for what is still to be written.
const CLOSING: Duration = Duration::from_secs(3);

pub(super) enum MemoryState {
    Off {
        stored: usize,
    },
    /// A thread has the file.
    Opening,
    On(Arc<Memory>),
    /// The user has it on, but it can't be used now.
    Paused(MemoryError),
}

/// What a thread does with the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Task {
    Open,
    TurnOn,
    TurnOff,
    StartAgain,
    /// While it is off.
    DeleteAll,
}

pub(super) enum News {
    Done(Task, Result<Opened, MemoryError>),
    Event(Event),
    Suggested(Made, Vec<Suggestion>),
    /// Of the search with this number: the examples for each row.
    Examples(u64, Vec<Vec<i64>>),
}

/// A moment in the life of what is stored: another one after the user deleted
/// something, turned the memory off, or opened it again. Work that waited
/// since before that doesn't bring anything back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Since {
    round: u64,
    pub(super) deletions: u64,
}

#[cfg(test)]
impl Since {
    pub(super) fn for_test(deletions: u64) -> Self {
        Self {
            round: 1,
            deletions,
        }
    }
}

/// What Undo brings back.
struct Deleted {
    entries: Vec<(i64, Arc<Entry>)>,
    until: Instant,
}

/// The same in Review, for as long as it shows the text.
pub(super) struct Forgotten {
    /// The result.
    pub(super) item: u64,
    /// The text that was on screen then.
    pub(super) text: u64,
    entries: Vec<(i64, Arc<Entry>)>,
    /// Whether its tick was off before.
    pub(super) was_unticked: bool,
}

pub(super) struct AppMemory {
    pub(super) state: MemoryState,
    /// What the state alone doesn't say: why the last click had no effect, or
    /// that it had.
    notice: Option<view::Notice>,
    deleted: Option<Deleted>,
    pub(super) forgotten: Option<Forgotten>,
    path: PathBuf,
    keys: Arc<dyn KeyStore>,
    ctx: egui::Context,
    tell: mpsc::Sender<(u64, News)>,
    news: mpsc::Receiver<(u64, News)>,
    /// Counts the tasks: news of an earlier one are about a file that is
    /// closed.
    round: u64,
    /// Before the last task, in case it has no effect.
    stored: usize,
    /// What the thread of [`MemoryState::Opening`] does.
    task: Task,
    /// "Delete all" was clicked, and the file isn't empty yet.
    deleting: bool,
    /// Turned off, and the file isn't given back yet.
    leaving: Option<Arc<Memory>>,
    /// The user turned examples off. If that couldn't be written, the file
    /// says something else when it is opened again.
    no_examples: bool,
    pub(super) suggested: Suggested,
    pub(super) looking: Looking,
}

impl AppMemory {
    /// Without a file nothing else happens: no thread, no keychain.
    pub(super) fn new(config: &Path, keys: Arc<dyn KeyStore>, ctx: &egui::Context) -> Self {
        let path = config.with_file_name(FILE);
        let (tell, news) = mpsc::channel();
        let mut memory = Self {
            state: MemoryState::Off { stored: 0 },
            notice: None,
            deleted: None,
            forgotten: None,
            path,
            keys,
            ctx: ctx.clone(),
            tell,
            news,
            round: 0,
            stored: 0,
            task: Task::Open,
            deleting: false,
            leaving: None,
            no_examples: false,
            suggested: Suggested::default(),
            looking: Looking::default(),
        };
        if memory.path.exists() {
            memory.begin(Task::Open);
        }
        memory
    }

    fn begin(&mut self, task: Task) {
        self.stored = self.stored();
        self.state = MemoryState::Opening;
        self.notice = None;
        self.deleted = None;
        self.deleting = false;
        self.suggested.clear();
        self.task = task;
        self.round += 1;
        let (round, tell, ctx) = (self.round, self.tell.clone(), self.ctx.clone());
        let notify: Notify = {
            let (tell, ctx) = (tell.clone(), ctx.clone());
            Box::new(move |event| {
                let _ = tell.send((round, News::Event(event)));
                ctx.request_repaint();
            })
        };
        let (path, keys) = (self.path.clone(), Arc::clone(&self.keys));
        let work = move || {
            let now = now();
            let done = match task {
                Task::Open => Memory::open(&path, keys, now, notify),
                Task::TurnOn => Memory::turn_on(&path, keys, now, notify).map(Opened::On),
                Task::StartAgain => Memory::start_again(&path, keys, now, notify).map(Opened::On),
                Task::TurnOff => {
                    Memory::turn_off_closed(&path).map(|stored| Opened::Off { stored })
                }
                Task::DeleteAll => Memory::delete_while_off(&path, keys.as_ref())
                    .map(|()| Opened::Off { stored: 0 }),
            };
            let _ = tell.send((round, News::Done(task, done)));
            ctx.request_repaint();
        };
        // Not a runtime task: the app would wait for it when it quits, and
        // the keychain may be waiting for the user.
        let started = std::thread::Builder::new()
            .name("clipt9n-memory-file".into())
            .spawn(work);
        if let Err(e) = started {
            self.state = MemoryState::Paused(MemoryError::File(e.to_string()));
        }
    }

    fn stored(&self) -> usize {
        match &self.state {
            MemoryState::Off { stored } => *stored,
            MemoryState::On(memory) => memory.len(),
            MemoryState::Opening | MemoryState::Paused(_) => self.stored,
        }
    }

    fn drain(&mut self) {
        while let Ok((round, news)) = self.news.try_recv() {
            if round != self.round {
                continue;
            }
            match news {
                News::Done(_, Ok(Opened::On(memory))) => {
                    if self.no_examples {
                        memory.set_sends(false);
                    }
                    self.state = MemoryState::On(Arc::new(memory));
                }
                News::Done(task, Ok(Opened::Off { stored })) => {
                    self.state = MemoryState::Off { stored };
                    if task == Task::DeleteAll {
                        self.notice = Some(view::Notice::Deleted);
                    }
                }
                News::Done(task, Err(e)) => self.refused(task, e),
                News::Event(event) => self.happened(event),
                News::Suggested(made, list) => {
                    if let MemoryState::On(memory) = &self.state {
                        self.suggested.found(made, memory.revision(), list);
                    }
                }
                News::Examples(number, found) => self.looking.ended(number, found),
            }
        }
    }

    /// Look for suggestions, on a thread of its own, if there may be others
    /// than the last time. `None`: the glossary isn't used.
    fn suggest(&mut self, glossary: Option<&RwLock<Glossary>>) {
        let (MemoryState::On(memory), Some(glossary)) = (&self.state, glossary) else {
            return self.suggested.clear();
        };
        if memory.is_empty() {
            return self.suggested.clear();
        }
        let Some(made) = self.suggested.wanted(memory.revision()) else {
            return;
        };
        let (terms, glossary) = (memory.terms(), Glossary::read_shared(glossary).clone());
        let look = move || News::Suggested(made, terms.suggest(&glossary));
        if !self.on_a_thread("clipt9n-suggest", look) {
            self.suggested.failed();
        }
    }

    /// Look for something in what is stored now. Returns whether it began.
    pub(super) fn on_a_thread(
        &self,
        name: &str,
        look: impl FnOnce() -> News + Send + 'static,
    ) -> bool {
        let (round, tell, ctx) = (self.round, self.tell.clone(), self.ctx.clone());
        let work = move || {
            let _ = tell.send((round, look()));
            ctx.request_repaint();
        };
        let started = std::thread::Builder::new().name(name.into()).spawn(work);
        if let Err(e) = &started {
            tracing::warn!(thread = name, error = %e, "nothing is looked for in the memory");
        }
        started.is_ok()
    }

    pub(super) fn dismiss(&mut self, suggestion: &Suggestion) {
        if let MemoryState::On(memory) = &self.state {
            memory.dismiss(suggestion);
            self.suggested.retain(|one| one != suggestion);
        }
    }

    fn refused(&mut self, task: Task, e: MemoryError) {
        tracing::warn!(?task, error = %e, "the translation memory can't be used");
        let off = MemoryState::Off {
            stored: self.stored,
        };
        let no_access = matches!(
            e,
            MemoryError::Keychain(_) | MemoryError::File(_) | MemoryError::Full
        );
        // It stays as it was.
        let (state, attempt) = match task {
            Task::TurnOn if no_access => (off, Attempt::TurnOn),
            Task::DeleteAll if e != MemoryError::Unreadable => (off, Attempt::Delete),
            Task::StartAgain if no_access => (
                MemoryState::Paused(MemoryError::Unreadable),
                Attempt::Delete,
            ),
            Task::TurnOff => (MemoryState::Paused(e.clone()), Attempt::TurnOff),
            _ => {
                self.state = MemoryState::Paused(e);
                return;
            }
        };
        self.state = state;
        self.notice = Some(view::Notice::Refused(attempt, e));
    }

    fn happened(&mut self, event: Event) {
        let was_deleting = std::mem::take(&mut self.deleting);
        let was_turned_off = matches!(self.state, MemoryState::Off { .. });
        match event {
            Event::Failed(e) => {
                (self.deleted, self.forgotten) = (None, None);
                let attempt = match (was_deleting, was_turned_off) {
                    (true, _) => Some(Attempt::Delete),
                    (_, true) => Some(Attempt::TurnOff),
                    _ => None,
                };
                self.notice = attempt.map(|what| view::Notice::Refused(what, e.clone()));
                self.state = MemoryState::Paused(e);
            }
            Event::Off { stored } => self.state = MemoryState::Off { stored },
            Event::AllDeleted => self.notice = Some(view::Notice::Deleted),
            Event::NoNewKey(e) => {
                self.state = MemoryState::Off { stored: 0 };
                self.notice = Some(view::Notice::DeletedAndOff(e));
            }
        }
        if !matches!(self.state, MemoryState::On(_)) {
            self.leaving = None;
        }
    }

    /// The memory, if it can be used now.
    pub(super) fn get(&self) -> Option<(&Arc<Memory>, Since)> {
        let MemoryState::On(memory) = &self.state else {
            return None;
        };
        let (round, deletions) = (self.round, memory.deletions());
        Some((memory, Since { round, deletions }))
    }

    pub(super) fn since(&self) -> Option<Since> {
        self.get().map(|(_, since)| since)
    }

    pub(super) fn turn_on(&mut self) {
        if matches!(self.state, MemoryState::Off { .. }) {
            self.begin(Task::TurnOn);
        }
    }

    pub(super) fn try_again(&mut self) {
        self.begin(Task::Open);
    }

    pub(super) fn turn_off(&mut self) {
        match &self.state {
            MemoryState::On(memory) => {
                let stored = memory.len();
                memory.turn_off();
                self.leaving = Some(Arc::clone(memory));
                self.state = MemoryState::Off { stored };
                self.notice = None;
                (self.deleted, self.forgotten) = (None, None);
            }
            MemoryState::Paused(_) => self.begin(Task::TurnOff),
            MemoryState::Off { .. } | MemoryState::Opening => {}
        }
    }

    /// Whether corrections may go along as examples.
    pub(super) fn send_examples(&mut self, on: bool) {
        self.no_examples = !on;
        if let MemoryState::On(memory) = &self.state {
            memory.set_sends(on);
        }
    }

    pub(super) fn delete_all(&mut self) {
        match &self.state {
            MemoryState::On(memory) => {
                memory.delete_all();
                self.notice = None;
                (self.deleted, self.forgotten) = (None, None);
                self.deleting = true;
            }
            MemoryState::Off { .. } => self.begin(Task::DeleteAll),
            MemoryState::Opening | MemoryState::Paused(_) => {}
        }
    }

    /// Whether entry `id` is still there, as far as anybody can tell.
    pub(super) fn has(&self, id: i64) -> bool {
        match &self.state {
            MemoryState::On(memory) => memory.get(id).is_some(),
            _ => true,
        }
    }

    /// Delete the entry that the result `item` came from. `text` is on screen.
    pub(super) fn forget(&mut self, id: i64, item: u64, text: &str, was_unticked: bool) {
        if let MemoryState::On(memory) = &self.state {
            self.forgotten = Some(Forgotten {
                item,
                text: fnv1a(text.as_bytes()),
                entries: memory.delete(id),
                was_unticked,
            });
        }
    }

    /// Put it back as it was. Returns whether its tick was off.
    pub(super) fn undo_forget(&mut self, item: u64) -> Option<bool> {
        let forgotten = self.forgotten.take().filter(|f| f.item == item)?;
        let MemoryState::On(memory) = &self.state else {
            return None;
        };
        memory.restore(forgotten.entries);
        Some(forgotten.was_unticked)
    }

    fn delete(&mut self, id: i64, now: Instant) {
        let MemoryState::On(memory) = &self.state else {
            return;
        };
        let deleted = memory.delete(id);
        self.notice = None;
        let until = now + UNDO_WINDOW;
        let entries = Vec::new();
        let batch = self.deleted.get_or_insert(Deleted { entries, until });
        batch.entries.extend(deleted);
        batch.until = until;
    }

    /// The first entry that came back.
    fn undo(&mut self) -> Option<i64> {
        let deleted = self.deleted.take()?.entries;
        let MemoryState::On(memory) = &self.state else {
            return None;
        };
        let first = deleted.first().map(|(id, _)| *id);
        memory.restore(deleted);
        first
    }

    pub(super) fn status(&self) -> Status {
        match &self.state {
            MemoryState::Off { stored } => Status::Off { stored: *stored },
            MemoryState::Opening => match self.task {
                Task::DeleteAll => Status::Deleting { on: false },
                Task::TurnOff => Status::TurningOff,
                Task::Open | Task::TurnOn | Task::StartAgain => Status::Opening,
            },
            MemoryState::On(_) if self.deleting => Status::Deleting { on: true },
            MemoryState::On(memory) => Status::On {
                stored: memory.len(),
            },
            MemoryState::Paused(why) => Status::Paused(why.clone()),
        }
    }

    /// Before the app ends. What isn't written by then is lost, never half
    /// written.
    pub(super) fn close(&self) {
        let is_done = match &self.state {
            MemoryState::On(memory) => memory.close(CLOSING),
            // Otherwise it would be on again at the next start.
            MemoryState::Off { .. } => match &self.leaving {
                Some(memory) => memory.close(CLOSING),
                None => true,
            },
            MemoryState::Opening => match self.task {
                Task::TurnOff | Task::DeleteAll => self.wait_for_task(),
                // These may wait for the user.
                Task::Open | Task::TurnOn | Task::StartAgain => true,
            },
            MemoryState::Paused(_) => true,
        };
        if !is_done {
            tracing::warn!("the translation memory wasn't written completely");
        }
    }

    fn wait_for_task(&self) -> bool {
        let until = Instant::now() + CLOSING;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.news.recv_timeout(left) {
                Ok((round, News::Done(..))) if round == self.round => return true,
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }

    #[cfg(test)]
    pub(super) fn notice(&self) -> Option<&view::Notice> {
        self.notice.as_ref()
    }

    /// As the file that was opened as number `round` would.
    #[cfg(test)]
    pub(super) fn tell_as(&self, round: u64, event: Event) {
        self.tell.send((round, News::Event(event))).unwrap();
    }

    /// Bring the window up to date.
    pub(super) fn show_in(&mut self, model: &mut MemoryModel, now: Instant) {
        if self.deleted.as_ref().is_some_and(|d| d.until <= now) {
            self.deleted = None;
        }
        model.deleted = self.deleted.as_ref().map_or(0, |d| d.entries.len());
        model.notice.clone_from(&self.notice);
        model.status = self.status();
        // Another opening may count from the same number.
        let seen = match &self.state {
            MemoryState::On(memory) => Some((self.round, memory.revision())),
            _ => None,
        };
        if model.seen != seen {
            let entries = match &self.state {
                MemoryState::On(memory) => memory.entries(),
                _ => Vec::new(),
            };
            model.set_entries(entries);
            model.seen = seen;
        }
        if model.suggestions != self.suggested.list() {
            model.suggestions = self.suggested.list().to_vec();
        }
    }
}

impl super::ClipApp {
    pub(super) fn drain_memory(&mut self) {
        self.memory.drain();
        self.let_go_of_forgotten();
        self.mark_example_rows();
        let glossary = self.cfg.glossary.enabled.then_some(&*self.glossary);
        self.memory.suggest(glossary);
        if matches!(self.app_state, AppState::ShowingMemory { .. }) {
            return;
        }
        // Undo is offered only in the window.
        self.memory.deleted = None;
        let status = self.memory.status();
        let waits = self.held.iter().any(|item| item.waits_for_memory());
        match &mut self.app_state {
            AppState::ShowingResult { item, .. } if item.waits_for_memory() => {
                let notice = self.memory.notice.take();
                let refused = match &status {
                    Status::Opening => return,
                    Status::Paused(why) => Some(view::paused(why).to_owned()),
                    _ => notice.map(|notice| view::notice(&notice).1),
                };
                item.answered(refused);
            }
            // It says so when it is on screen again.
            _ if waits => {}
            AppState::Translating {
                retry_of: Some(item),
                ..
            } if item.waits_for_memory() => {}
            _ => self.memory.notice = None,
        }
    }

    /// Open "Translation memory". Open work is focused instead.
    pub(super) fn summon_memory(&mut self, ctx: &egui::Context) {
        if !matches!(self.app_state, AppState::ShowingMemory { .. }) {
            if self.guard_open_work(ctx, "translation memory") {
                return;
            }
            self.after_memory = None;
            self.app_state = AppState::ShowingMemory {
                model: MemoryModel::default(),
                over_picker: false,
            };
        }
        self.show_memory_window(ctx);
    }

    /// The state is set: showing the window applies its chrome and size.
    pub(super) fn show_memory_window(&mut self, ctx: &egui::Context) {
        pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        crate::platform::current().activate_app();
    }

    /// Bring the memory's window up to date.
    pub(super) fn show_memory_in(&mut self, model: &mut MemoryModel, now: Instant) {
        let had = model.seen;
        self.memory.show_in(model, now);
        let Some((memory, _)) = self.memory.get() else {
            return;
        };
        model.examples.on = memory.sends();
        if model.seen != had {
            let to = self.recipient_of(&self.cfg, memory);
            model.examples.address = origin_of(&self.cfg)
                .trim_start_matches("https://")
                .to_owned();
            model.count_examples(&to);
        }
    }

    fn close_memory(&mut self, ctx: &egui::Context, over_picker: bool) {
        let result = self.after_memory.take().and_then(|id| self.take_held(id));
        if let Some(item) = result {
            self.show_item(item, None);
            self.bring_to_front(ctx);
        } else if over_picker && self.picker_text_is_current() {
            // What it has for the text may be deleted by now.
            self.fill_picker_rows();
            self.show_picker_again(ctx);
        } else {
            self.dismiss_history_to_idle(ctx);
        }
    }

    /// The window can stay open for long. Whoever has copied something else
    /// since wants to translate that, but a text from the screen is nowhere
    /// else.
    fn picker_text_is_current(&mut self) -> bool {
        let mark = self.source_mark.clone();
        self.prompt_model.is_from_screen() || !self.clipboard_changed(&mark)
    }

    pub(super) fn update_showing_memory(
        &mut self,
        ui: &mut egui::Ui,
        mut model: MemoryModel,
        over_picker: bool,
    ) {
        let ctx = &ui.ctx().clone();
        let now = Instant::now();
        self.show_memory_in(&mut model, now);
        if over_picker || self.after_memory.is_some() {
            // The glossary editor doesn't lead back to what is behind this.
            model.suggestions.clear();
        }
        if let Some(deleted) = &self.memory.deleted {
            ctx.request_repaint_after(deleted.until.saturating_duration_since(now));
        }
        let native_close = self.take_native_close(ctx) && !model.has_modal();
        // As in History: the keys were taken out before this pass and are
        // looked at after the search field has its text.
        let commands = self.take_commands();
        let clicked = view::draw(ui, &mut model);
        let mut outcome = native_close.then_some(MemoryOutcome::Close);
        let mut escaped = false;
        for command in commands {
            let super::keys::Command::History(command) = command else {
                continue;
            };
            escaped |= command == HistoryCommand::Escape;
            outcome = outcome.or(view::apply_command(ctx, &mut model, command));
            ctx.request_repaint();
        }
        let outcome = outcome.or(clicked);
        if outcome.is_none() && escaped {
            // It cleared the search: held on, it must not close the window.
            let _ = self.execute(ctx);
        }
        let outcome = outcome.filter(|_| self.execute(ctx));
        match outcome {
            Some(MemoryOutcome::Close) => return self.close_memory(ctx, over_picker),
            Some(MemoryOutcome::TurnOn) => self.answer_memory_question(true),
            Some(MemoryOutcome::TurnOff) => {
                self.answer_memory_question(false);
                self.memory.turn_off();
            }
            Some(MemoryOutcome::SendExamples(on)) => self.memory.send_examples(on),
            Some(MemoryOutcome::TryAgain) => self.memory.try_again(),
            Some(MemoryOutcome::StartAgain) => self.memory.begin(Task::StartAgain),
            Some(MemoryOutcome::DeleteAll) => self.memory.delete_all(),
            Some(MemoryOutcome::Delete(id)) => self.memory.delete(id, now),
            Some(MemoryOutcome::Undo) => {
                if let Some(id) = self.memory.undo() {
                    self.show_memory_in(&mut model, now);
                    model.select(id);
                }
            }
            Some(MemoryOutcome::Dismiss(n)) => {
                if let Some(one) = model.suggestions.get(n) {
                    self.memory.dismiss(one);
                }
            }
            Some(MemoryOutcome::AddToGlossary(n)) => {
                if let Some(one) = model.suggestions.get(n) {
                    return self.add_to_glossary(ctx, one, After::Memory);
                }
            }
            None => {
                self.app_state = AppState::ShowingMemory { model, over_picker };
                return;
            }
        }
        self.app_state = AppState::ShowingMemory { model, over_picker };
        ctx.request_repaint();
    }
}
