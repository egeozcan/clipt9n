//! The memory as the app uses it.
//!
//! Looking up and changing happen at once, in memory. A thread that owns the
//! file writes the changes in the order they were made, so a deleted entry
//! can't be used any more from the moment of the click, and nothing waits
//! for the disk or the keychain.
//!
//! If a change can't be written, the memory stops: [`Event::Failed`]. What
//! the file really holds is known when it is opened again.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::Duration;

use super::choose::{agrees, Job, Similar};
use super::index::{Change, Index, Question};
use super::keys::{self, KeyStore, Secret};
use super::send::Sources;
use super::store::{self, Loaded, Store};
use super::suggest::{Dismissed, Suggestion, Terms};
use super::{Entry, KeyMark, Kind, MemoryError, Recipient, Row};
use crate::glossary::Glossary;

/// What happened to the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The memory has stopped and gave the file back.
    Failed(MemoryError),
    /// It is turned off, and this many entries are still stored.
    Off { stored: usize },
    /// Everything is deleted. The key is changed next, for which the keychain
    /// may ask the user.
    AllDeleted,
    /// After [`Self::AllDeleted`]: there is no new key, so the memory is off
    /// now.
    NoNewKey(MemoryError),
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
    /// The clock at the opening before this one, `None` for a new file.
    opened_before: Option<i64>,
    /// For [`Self::examples`] only.
    sources: Box<Mutex<Sources>>,
}

enum Task {
    Write(Change),
    /// All terms that the user dismissed.
    Dismiss(Vec<Dismissed>),
    /// Whether corrections may go along as examples.
    Send(bool),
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
            dismissed,
            sends,
        } = loaded;
        let opened_before = store.opened(now);
        let (tasks, queue) = mpsc::channel();
        let mut index = Index::new(entries, next_id, dismissed);
        index.set_sends(sends);
        let memory = Self {
            index: Arc::new(RwLock::new(index)),
            secret: Arc::new(RwLock::new(Some(store.secret().clone()))),
            tasks,
            opened_before,
            sources: Box::default(),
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
            gone: index.prune(memory.today(now)),
            ..Change::default()
        });
        memory
    }

    /// The entry that has the translation for each of `rows` when `text` is
    /// picked.
    pub fn find(&self, text: &str, rows: &[Row<'_>], glossary: &Glossary) -> Vec<Option<i64>> {
        let index = self.index();
        let find = |row: &Row<'_>| {
            let id = index.answer(&Question {
                kind: Kind::Whole,
                source: text,
                code: row.code,
                label: row.label,
                template: row.template,
            })?;
            agrees(index.get(id)?, row, glossary).then_some(id)
        };
        rows.iter().map(find).collect()
    }

    /// Whether corrections may go along as examples.
    pub fn sends(&self) -> bool {
        self.index().sends()
    }

    /// Off counts at once, also for work that already waits or runs.
    pub fn set_sends(&self, on: bool) {
        let mut index = lock(&self.index);
        if index.is_closed() || index.sends() == on {
            return;
        }
        index.set_sends(on);
        self.send(Task::Send(on));
    }

    /// The corrections that would go along with the `parts` of a text, for
    /// each of `jobs`. Takes up to seconds for a long text, so it is never
    /// for the thread of the window. It stops, with nothing found, when the
    /// answer isn't `wanted` any more.
    pub fn examples(
        &self,
        parts: &[&str],
        jobs: &[Job<'_>],
        wanted: impl Fn() -> bool,
    ) -> Vec<Vec<i64>> {
        let nothing = || vec![Vec::new(); jobs.len()];
        let entries = {
            let index = self.index();
            if !index.sends() {
                return nothing();
            }
            index.entries().clone()
        };
        let mut similar = Vec::with_capacity(parts.len());
        {
            let mut sources = self.sources.lock().unwrap_or_else(PoisonError::into_inner);
            sources.follow(&entries);
            for part in parts {
                if !wanted() {
                    return nothing();
                }
                similar.push(Similar::find(part, sources.index()));
            }
        }
        let get = |id: i64| entries.get(&id).map(|entry| &**entry);
        let chosen = jobs.iter().map(|job| {
            let chosen = wanted().then(|| job.for_text(&similar, get));
            chosen.unwrap_or_default()
        });
        chosen.collect()
    }

    /// Whether there may be a correction for `row`, whatever the text. This
    /// takes no time.
    pub fn may_have_examples(&self, row: &Row<'_>) -> bool {
        let index = self.index();
        let mut entries = index.entries().values().filter(|_| index.sends());
        entries.any(|entry| row.may_use(entry))
    }

    /// Those of `ids` that are there and may go along with a request `to`
    /// this service now.
    pub fn may_send(&self, ids: &[i64], to: &Recipient) -> BTreeMap<i64, Arc<Entry>> {
        let index = self.index();
        let ids = ids.iter().filter(|_| index.sends());
        ids.filter_map(|id| Some((*id, Arc::clone(index.get(*id)?))))
            .filter(|(_, entry)| entry.made_by.same(to))
            .collect()
    }

    /// The entries go along with a request to `to`.
    pub(super) fn sent(&self, ids: &[i64], to: &str, now: i64) {
        self.change(|index| index.sent(ids, to, now));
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

    /// Another number whenever the user deleted something. Work that began
    /// before that must not bring anything back.
    pub fn deletions(&self) -> u64 {
        self.index().deletions()
    }

    /// Store what a copy taught: the whole text, if it may be stored, and
    /// then its corrected sentences. `again`: the user saw what was stored
    /// for this text and asked for another translation.
    ///
    /// `since` is [`Self::deletions`] at the time of the copy: nothing is
    /// stored if the user has deleted something meanwhile.
    pub fn remember(&self, mut learned: Vec<Entry>, again: bool, now: i64, since: u64) {
        for entry in &mut learned {
            // With a clock that is far behind they would be the first to go.
            entry.used = entry.used.max(self.opened_before.unwrap_or(i64::MIN));
        }
        self.change(|index| {
            if index.deletions() != since {
                return Change::default();
            }
            let mut change = index.remember(learned, again);
            let old = index.prune(self.today(now));
            change.put.retain(|(id, _)| !old.contains(id));
            change.gone.extend(old);
            change
        });
    }

    /// What counts as today when old entries are deleted: at most the opening
    /// before this one, so that one start with a clock that is wrong deletes
    /// nothing.
    fn today(&self, now: i64) -> i64 {
        self.opened_before
            .map_or(i64::MIN, |before| before.min(now))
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

    /// What [`Terms::suggest`] needs, as of now.
    pub fn terms(&self) -> Terms {
        let index = self.index();
        Terms {
            entries: index.entries().values().cloned().collect(),
            dismissed: index.dismissed().to_vec(),
        }
    }

    /// Don't suggest this any more.
    pub fn dismiss(&self, suggestion: &Suggestion) {
        let mut index = lock(&self.index);
        if index.is_closed() {
            return;
        }
        index.dismiss(suggestion);
        self.send(Task::Dismiss(index.dismissed().to_vec()));
    }

    /// Delete everything, and the key. Nothing is found from now on;
    /// [`Event::AllDeleted`] says when the file is empty too.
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
        // Whoever is reading it now takes them out the next time.
        if let Ok(mut sources) = self.sources.try_lock() {
            *sources = Sources::default();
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
                if let Event::Failed(e) | Event::NoNewKey(e) = &last {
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
                Task::Dismiss(all) => {
                    if let Err(e) = store.dismiss(&all) {
                        return failed(e);
                    }
                }
                Task::Send(on) => {
                    if let Err(e) = store.set_sends(on) {
                        return failed(e);
                    }
                }
                Task::DeleteAll => {
                    if let Err(e) = store.delete_all() {
                        return failed(e);
                    }
                    self.set_secret(None);
                    (self.notify)(Event::AllDeleted);
                    store = match store.renew() {
                        Ok(renewed) => renewed,
                        Err(e) => return End::Stopped(Event::NoNewKey(e)),
                    };
                    self.set_secret(Some(store.secret().clone()));
                }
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
