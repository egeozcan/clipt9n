//! The memory as the app uses it.
//!
//! Looking up and changing happen at once, in memory. A thread that owns the
//! file writes the changes in the order they were made, so a deleted entry
//! can't be used any more from the moment of the click, and nothing waits
//! for the disk or the keychain.
//!
//! If a change can't be written, the memory stops: [`Event::Failed`]. What
//! the file really holds is known when it is opened again.

use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use super::index::{Change, Index, Question};
use super::keys::{self, KeyStore, Secret};
use super::store::{self, Loaded, Store};
use super::{Entry, Found, KeyMark, Kind, MemoryError, Row};
use crate::checks::{self, Issue, Level, Scope};
use crate::glossary::Glossary;

/// What happened to the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The memory has stopped and gave the file back.
    Failed(MemoryError),
    /// It is turned off, and this many entries are still stored.
    Off { stored: usize },
    /// Everything is deleted, and there is a new key.
    AllDeleted,
    /// Everything is deleted. The keychain gave no new key, so the memory is
    /// off now.
    AllDeletedAndOff,
}

/// Called by the thread that writes.
pub type Notify = Box<dyn Fn(Event) + Send>;

pub enum Opened {
    /// The user has it off.
    Off {
        stored: usize,
    },
    On(Memory),
}

pub struct Memory {
    index: Arc<RwLock<Index>>,
    /// `None` when the memory has stopped.
    secret: Arc<RwLock<Option<Secret>>>,
    /// Used only while `index` is locked for writing, so that the file gets
    /// the changes in the same order.
    tasks: Sender<Task>,
}

enum Task {
    Write(Change),
    TurnOff,
    DeleteAll,
    Close(Sender<()>),
}

impl Memory {
    /// Open the file, if there is one and the user has the memory on. Can
    /// wait for another process and for the keychain. So can the others that
    /// take a path.
    pub fn open(
        path: &Path,
        keys: Arc<dyn KeyStore>,
        now: i64,
        notify: Notify,
    ) -> Result<Opened, MemoryError> {
        Ok(match Store::open(path, keys)? {
            store::Opened::Off { stored } => Opened::Off { stored },
            store::Opened::On(loaded) => Opened::On(Self::start(*loaded, now, notify)),
        })
    }

    /// Turn the memory on.
    pub fn turn_on(
        path: &Path,
        keys: Arc<dyn KeyStore>,
        now: i64,
        notify: Notify,
    ) -> Result<Self, MemoryError> {
        Store::turn_on(path, keys).map(|loaded| Self::start(loaded, now, notify))
    }

    /// Delete a file that can't be read any more and begin a new one.
    pub fn start_again(
        path: &Path,
        keys: Arc<dyn KeyStore>,
        now: i64,
        notify: Notify,
    ) -> Result<Self, MemoryError> {
        Store::start_again(path, keys).map(|loaded| Self::start(loaded, now, notify))
    }

    /// Turn a memory off that couldn't be opened. Returns how many entries are
    /// still stored.
    pub fn turn_off_closed(path: &Path) -> Result<usize, MemoryError> {
        Store::turn_off_closed(path)
    }

    /// Delete what is still stored while the memory is off.
    pub fn delete_while_off(path: &Path, keys: &dyn KeyStore) -> Result<(), MemoryError> {
        Store::delete_while_off(path, keys)
    }

    fn start(loaded: Loaded, now: i64, notify: Notify) -> Self {
        let Loaded {
            store,
            entries,
            next_id,
        } = loaded;
        let (tasks, queue) = mpsc::channel();
        let memory = Self {
            index: Arc::new(RwLock::new(Index::new(entries, next_id))),
            secret: Arc::new(RwLock::new(Some(store.secret().clone()))),
            tasks,
        };
        let writer = Writer {
            index: Arc::clone(&memory.index),
            secret: Arc::clone(&memory.secret),
            notify,
        };
        std::thread::Builder::new()
            .name("clipt9n-memory".into())
            .spawn(move || writer.run(store, &queue))
            .expect("a thread for the memory");
        memory.change(|index| Change {
            gone: index.prune(now),
            ..Change::default()
        });
        memory
    }

    /// What the memory has for each of `rows` when `text` is picked.
    pub fn find(&self, text: &str, rows: &[Row<'_>], glossary: &Glossary) -> Vec<Option<Found>> {
        let index = self.index();
        let find = |row: &Row<'_>| {
            let id = index.answer(&Question {
                kind: Kind::Whole,
                source: text,
                code: row.code,
                label: row.label,
                template: row.template,
            })?;
            agrees(index.get(id)?, row, glossary).then_some(Found::Saved(id))
        };
        rows.iter().map(find).collect()
    }

    /// `None` if it was deleted meanwhile.
    pub fn get(&self, id: i64) -> Option<Arc<Entry>> {
        self.index().get(id).cloned()
    }

    /// Everything, the latest first.
    pub fn entries(&self) -> Vec<(i64, Arc<Entry>)> {
        let index = self.index();
        let all = index.entries().iter().rev();
        all.map(|(id, entry)| (*id, Arc::clone(entry))).collect()
    }

    /// Another number whenever [`Self::entries`] has something else to say.
    pub fn revision(&self) -> u64 {
        self.index().revision()
    }

    pub fn len(&self) -> usize {
        self.index().entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Store what a copy taught: the whole text, if it may be stored, and
    /// then its corrected sentences. `again`: the user saw what was stored
    /// for this text and asked for another translation.
    pub fn remember(&self, learned: Vec<Entry>, again: bool, now: i64) {
        self.change(|index| {
            let mut change = index.remember(learned, again);
            let old = index.prune(now);
            change.put.retain(|(id, _)| !old.contains(id));
            change.gone.extend(old);
            change
        });
    }

    /// Entry `id` was useful.
    pub fn used(&self, id: i64, now: i64) {
        self.change(|index| index.used(id, now));
    }

    /// Delete an entry, and with a whole text the sentences from it. Returns
    /// what [`Self::restore`] needs.
    pub fn delete(&self, id: i64) -> Vec<(i64, Arc<Entry>)> {
        let mut deleted = Vec::new();
        self.change(|index| {
            deleted = index.delete(id);
            Change {
                gone: deleted.iter().map(|(id, _)| *id).collect(),
                ..Change::default()
            }
        });
        deleted
    }

    pub fn restore(&self, deleted: Vec<(i64, Arc<Entry>)>) {
        self.change(|index| index.restore(deleted));
    }

    /// Delete everything, and the key. [`Event::AllDeleted`] says when the
    /// file is empty too.
    pub fn delete_all(&self) {
        self.clear_and(Task::DeleteAll);
    }

    /// Stop. What is stored stays in the file.
    pub fn turn_off(&self) {
        self.clear_and(Task::TurnOff);
    }

    /// Tells `api_key` from others in what is stored from now on.
    pub fn mark(&self, api_key: &str) -> KeyMark {
        let secret = self.secret.read().unwrap_or_else(PoisonError::into_inner);
        secret
            .as_ref()
            .map_or(KeyMark::Unknown, |secret| keys::mark(secret, api_key))
    }

    /// Write what is left and give the file back. Waits for that, at most for
    /// `limit`: whether it is done.
    pub fn close(&self, limit: Duration) -> bool {
        let (closed, wait) = mpsc::channel();
        self.clear_and(Task::Close(closed));
        // Without a sender the file was closed before.
        !matches!(wait.recv_timeout(limit), Err(RecvTimeoutError::Timeout))
    }

    fn index(&self) -> RwLockReadGuard<'_, Index> {
        self.index.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Index) -> Change) {
        let mut index = lock(&self.index);
        if index.is_closed() {
            return;
        }
        let change = change(&mut index);
        if !(change.gone.is_empty() && change.put.is_empty()) {
            self.send(Task::Write(change));
        }
    }

    /// Nothing is found any more from here on.
    fn clear_and(&self, task: Task) {
        let mut index = lock(&self.index);
        if matches!(task, Task::DeleteAll) {
            index.clear();
        } else {
            index.close();
        }
        self.send(task);
    }

    /// It fails only after the memory stopped, which the app was told.
    fn send(&self, task: Task) {
        let _ = self.tasks.send(task);
    }
}

fn lock(index: &RwLock<Index>) -> RwLockWriteGuard<'_, Index> {
    index.write().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the entry uses the terms the glossary has today.
fn agrees(entry: &Entry, row: &Row<'_>, glossary: &Glossary) -> bool {
    let lang = entry.lang.as_deref();
    let terms = glossary.matching_entries(&entry.source, lang, Some(row.code), row.glossary);
    if terms.is_empty() {
        return true;
    }
    let scope = Scope {
        level: Level::Translate,
        source: lang,
        target: Some(row.code.to_lowercase()),
        terms,
    };
    let checked = checks::check(&entry.source, &entry.target, &scope);
    let is_term = |issue: &Issue| matches!(issue, Issue::Term { .. });
    !checked.findings.iter().any(|f| is_term(&f.issue))
}

/// The thread that owns the file.
struct Writer {
    index: Arc<RwLock<Index>>,
    secret: Arc<RwLock<Option<Secret>>>,
    notify: Notify,
}

/// Why the writer ended.
enum End {
    /// The app has let go of the memory.
    Dropped,
    Closed(Sender<()>),
    Stopped(Event),
}

impl Writer {
    fn run(self, store: Store, queue: &Receiver<Task>) {
        let end = self.write(store, queue);
        // The file is closed by now, so that the memory can be opened again as
        // soon as the app hears of the end.
        self.set_secret(None);
        lock(&self.index).close();
        match end {
            End::Dropped => {}
            End::Closed(closed) => {
                let _ = closed.send(());
            }
            End::Stopped(last) => {
                if let Event::Failed(e) = &last {
                    tracing::warn!(error = %e, "the translation memory stopped");
                }
                (self.notify)(last);
            }
        }
    }

    fn write(&self, mut store: Store, queue: &Receiver<Task>) -> End {
        let failed = |e| End::Stopped(Event::Failed(e));
        while let Ok(task) = queue.recv() {
            match task {
                Task::Write(change) => {
                    if let Err(e) = store.write(&change.gone, &change.put) {
                        return failed(e);
                    }
                }
                Task::DeleteAll => match store.delete_all() {
                    Ok(Some(emptied)) => {
                        store = emptied;
                        self.set_secret(Some(store.secret().clone()));
                        (self.notify)(Event::AllDeleted);
                    }
                    Ok(None) => return End::Stopped(Event::AllDeletedAndOff),
                    Err(e) => return failed(e),
                },
                Task::TurnOff => {
                    return match store.turn_off() {
                        Ok(stored) => End::Stopped(Event::Off { stored }),
                        Err(e) => failed(e),
                    }
                }
                Task::Close(closed) => return End::Closed(closed),
            }
        }
        End::Dropped
    }

    fn set_secret(&self, secret: Option<Secret>) {
        *self.secret.write().unwrap_or_else(PoisonError::into_inner) = secret;
    }
}
