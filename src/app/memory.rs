//! The translation memory in the running app: opening it in the background,
//! the state it is in, and its window.
//!
//! The file and the keychain can make a caller wait, so everything that
//! opens the file runs on a thread of its own and reports back through a
//! channel that [`super::ClipApp::drain_memory`] reads.

use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use egui::ViewportCommand;

use super::history::UNDO_WINDOW;
use super::{pure, AppState};
use crate::memory::{Entry, Event, KeyStore, Memory, MemoryError, Notify, Opened};
use crate::platform::Platform;
use crate::ui::history::HistoryCommand;
use crate::ui::memory::{self as view, MemoryModel, MemoryOutcome, Status};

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
enum Task {
    Open,
    TurnOn,
    TurnOff,
    StartAgain,
    /// While it is off.
    DeleteAll,
}

enum News {
    Done(Task, Result<Opened, MemoryError>),
    Event(Event),
}

/// What Undo brings back.
struct Deleted {
    entries: Vec<(i64, Arc<Entry>)>,
    until: Instant,
}

pub(super) struct AppMemory {
    pub(super) state: MemoryState,
    /// What the state alone doesn't say: why the last click had no effect, or
    /// that it had.
    notice: Option<view::Notice>,
    deleted: Option<Deleted>,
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
            path,
            keys,
            ctx: ctx.clone(),
            tell,
            news,
            round: 0,
            stored: 0,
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
            }
        }
    }

    fn refused(&mut self, task: Task, e: MemoryError) {
        tracing::warn!(?task, error = %e, "the translation memory can't be used");
        match (task, &e) {
            // It stays as it was.
            (Task::TurnOn | Task::DeleteAll, MemoryError::Keychain(_) | MemoryError::File(_)) => {
                let stored = self.stored;
                self.state = MemoryState::Off { stored };
                self.notice = Some(view::Notice::Refused(e));
            }
            (Task::StartAgain, MemoryError::Keychain(_) | MemoryError::File(_)) => {
                self.state = MemoryState::Paused(MemoryError::Unreadable);
                self.notice = Some(view::Notice::Refused(e));
            }
            _ => self.state = MemoryState::Paused(e),
        }
    }

    fn happened(&mut self, event: Event) {
        match event {
            Event::Failed(e) => {
                self.deleted = None;
                self.state = MemoryState::Paused(e);
            }
            Event::Off { stored } => self.state = MemoryState::Off { stored },
            Event::AllDeleted => self.notice = Some(view::Notice::Deleted),
            Event::AllDeletedAndOff => {
                self.state = MemoryState::Off { stored: 0 };
                self.notice = Some(view::Notice::DeletedAndOff);
            }
        }
    }

    pub(super) fn turn_on(&mut self) {
        if matches!(self.state, MemoryState::Off { .. }) {
            self.begin(Task::TurnOn);
        }
    }

    fn turn_off(&mut self) {
        match &self.state {
            MemoryState::On(memory) => {
                let stored = memory.len();
                memory.turn_off();
                self.state = MemoryState::Off { stored };
                self.notice = None;
                self.deleted = None;
            }
            MemoryState::Paused(_) => self.begin(Task::TurnOff),
            MemoryState::Off { .. } | MemoryState::Opening => {}
        }
    }

    fn delete_all(&mut self) {
        match &self.state {
            MemoryState::On(memory) => {
                memory.delete_all();
                self.notice = None;
                self.deleted = None;
            }
            MemoryState::Off { .. } => self.begin(Task::DeleteAll),
            MemoryState::Opening | MemoryState::Paused(_) => {}
        }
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
            MemoryState::Opening => Status::Opening,
            MemoryState::On(memory) => Status::On {
                stored: memory.len(),
            },
            MemoryState::Paused(why) => Status::Paused(why.clone()),
        }
    }

    /// Before the app ends. What isn't written by then is lost, never half
    /// written.
    pub(super) fn close(&self) {
        if let MemoryState::On(memory) = &self.state {
            if !memory.close(CLOSING) {
                tracing::warn!("the translation memory wasn't written completely");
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
    }
}

/// Unix time in seconds.
pub(super) fn now() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

impl super::ClipApp {
    pub(super) fn drain_memory(&mut self) {
        self.memory.drain();
        // Undo is offered only in the window.
        if !matches!(self.app_state, AppState::ShowingMemory { .. }) {
            self.memory.deleted = None;
            self.memory.notice = None;
        }
    }

    /// Open "Translation memory". Open work is focused instead.
    pub(super) fn summon_memory(&mut self, ctx: &egui::Context) {
        if !matches!(self.app_state, AppState::ShowingMemory { .. }) {
            if self.guard_open_work(ctx, "translation memory") {
                return;
            }
            // State first: showing the window applies its chrome and size.
            self.app_state = AppState::ShowingMemory {
                model: MemoryModel::default(),
            };
        }
        pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        crate::platform::current().activate_app();
    }

    pub(super) fn update_showing_memory(&mut self, ui: &mut egui::Ui, mut model: MemoryModel) {
        let ctx = &ui.ctx().clone();
        let now = Instant::now();
        self.memory.show_in(&mut model, now);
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
            Some(MemoryOutcome::Close) => return self.dismiss_history_to_idle(ctx),
            Some(MemoryOutcome::TurnOn) => self.memory.turn_on(),
            Some(MemoryOutcome::TurnOff) => self.memory.turn_off(),
            Some(MemoryOutcome::TryAgain) => self.memory.begin(Task::Open),
            Some(MemoryOutcome::StartAgain) => self.memory.begin(Task::StartAgain),
            Some(MemoryOutcome::DeleteAll) => self.memory.delete_all(),
            Some(MemoryOutcome::Delete(id)) => self.memory.delete(id, now),
            Some(MemoryOutcome::Undo) => {
                if let Some(id) = self.memory.undo() {
                    self.memory.show_in(&mut model, now);
                    model.select(id);
                }
            }
            None => {
                self.app_state = AppState::ShowingMemory { model };
                return;
            }
        }
        self.app_state = AppState::ShowingMemory { model };
        ctx.request_repaint();
    }
}
