//! The file, its lock and its key, also with a second process that is killed.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Barrier, Mutex, MutexGuard};
use std::time::Duration;

use zeroize::Zeroizing;

use super::choose::{Job, PER_JOB};
use super::examples::{boats, corrected, sentence, BOAT, FERRY, NOW, OTHER_BOAT, OTHER_FERRY};
use super::send::{Examples, Sent};
use super::store::{connect_within, Opened as File, Store};
use super::*;
use crate::glossary::Glossary;

/// Longer than any healthy wait.
pub(crate) const LONG: Duration = Duration::from_secs(60);

/// Keys in a folder, so that a second process has them too.
pub(crate) struct Keys {
    dir: PathBuf,
    calls: AtomicUsize,
    prompt: Mutex<()>,
}

impl Keys {
    pub(crate) fn beside(memory: &Path) -> Arc<Self> {
        let dir = memory.with_file_name("keys");
        std::fs::create_dir_all(&dir).unwrap();
        Arc::new(Self {
            dir,
            calls: AtomicUsize::new(0),
            prompt: Mutex::default(),
        })
    }

    /// The keychain asks the user something, who doesn't answer until this is
    /// dropped.
    pub(crate) fn ask(&self) -> MutexGuard<'_, ()> {
        self.prompt.lock().unwrap()
    }

    /// How often the app asked for something.
    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    pub(crate) fn ids(&self) -> Vec<String> {
        let files = std::fs::read_dir(&self.dir).unwrap();
        let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
        let mut ids: Vec<_> = names.filter(|name| name != "locked").collect();
        ids.sort();
        ids
    }

    pub(crate) fn lock(&self) {
        std::fs::write(self.dir.join("locked"), "").unwrap();
    }

    pub(crate) fn unlock(&self) {
        std::fs::remove_file(self.dir.join("locked")).unwrap();
    }

    fn reach(&self, id: &str) -> Result<PathBuf, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        drop(self.prompt.lock().unwrap());
        if self.dir.join("locked").exists() {
            return Err("it is locked".into());
        }
        Ok(self.dir.join(id))
    }
}

impl KeyStore for Keys {
    fn read(&self, id: &str) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(std::fs::read(self.reach(id)?).ok().map(Zeroizing::new))
    }

    fn write(&self, id: &str, key: &[u8]) -> Result<(), String> {
        std::fs::write(self.reach(id)?, key).map_err(|e| e.to_string())
    }

    fn delete(&self, id: &str) -> Result<(), String> {
        let _ = std::fs::remove_file(self.reach(id)?);
        Ok(())
    }
}

/// A folder with a memory file, whose name is in the tests as `path`.
struct Folder {
    _dir: tempfile::TempDir,
    path: PathBuf,
    keys: Arc<Keys>,
}

impl Folder {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.db");
        let keys = Keys::beside(&path);
        Self {
            _dir: dir,
            path,
            keys,
        }
    }

    fn keys(&self) -> Arc<dyn KeyStore> {
        Arc::clone(&self.keys) as _
    }

    /// Turned on, with `entries`.
    fn with(entries: Vec<Entry>) -> Self {
        let folder = Self::new();
        let (memory, _) = folder.turn_on();
        memory.remember(entries, false, NOW, memory.deletions());
        close(&memory);
        folder
    }

    fn turn_on(&self) -> (Memory, Receiver<Event>) {
        let (notify, events) = events();
        let memory = Memory::turn_on(&self.path, self.keys(), NOW, notify).unwrap();
        (memory, events)
    }

    fn open(&self) -> Result<Opened, MemoryError> {
        Memory::open(&self.path, self.keys(), NOW, events().0)
    }

    fn opened(&self) -> (Memory, Receiver<Event>) {
        let (notify, events) = events();
        match Memory::open(&self.path, self.keys(), NOW, notify) {
            Ok(Opened::On(memory)) => (memory, events),
            Ok(Opened::Off { stored }) => panic!("it is off with {stored} entries"),
            Err(e) => panic!("{e}"),
        }
    }

    /// The sources that are stored, oldest first.
    fn stored(&self) -> Vec<String> {
        let (memory, _) = self.opened();
        let stored = sources(&memory);
        close(&memory);
        stored
    }

    fn off(&self) -> usize {
        match self.open() {
            Ok(Opened::Off { stored }) => stored,
            Ok(Opened::On(_)) => panic!("it is on"),
            Err(e) => panic!("{e}"),
        }
    }

    /// Everything SQLite wrote.
    fn bytes(&self) -> Vec<u8> {
        let journal = self.path.with_file_name("memory.db-journal");
        let mut bytes = std::fs::read(&self.path).unwrap();
        bytes.extend(std::fs::read(journal).unwrap_or_default());
        bytes
    }

    fn sql(&self, sql: &str) {
        let conn = rusqlite::Connection::open(&self.path).unwrap();
        conn.execute_batch(sql).unwrap();
    }
}

fn events() -> (Notify, Receiver<Event>) {
    let (tell, events) = mpsc::channel();
    (Box::new(move |event| drop(tell.send(event))), events)
}

fn close(memory: &Memory) {
    assert!(memory.close(LONG), "the file is still open");
}

fn sources(memory: &Memory) -> Vec<String> {
    let entries = memory.entries();
    entries
        .iter()
        .rev()
        .map(|(_, e)| e.source.clone())
        .collect()
}

fn contract() -> Vec<Entry> {
    vec![
        corrected(
            "Der Mietvertrag endet. Die Kaution bleibt.",
            "The tenancy ends. The deposit stays.",
        ),
        sentence("Der Mietvertrag endet.", "The tenancy ends."),
        sentence("Die Kaution bleibt.", "The deposit stays."),
    ]
}

// ---------------------------------------------------------------------
// On and off
// ---------------------------------------------------------------------

#[test]
fn off_means_no_file_and_no_keychain() {
    let folder = Folder::new();
    assert_eq!(folder.off(), 0);
    assert!(!folder.path.exists());
    assert_eq!(folder.keys.calls(), 0);
}

#[test]
fn what_is_stored_is_there_after_the_next_start() {
    let folder = Folder::with(contract());
    let (memory, _) = folder.opened();
    let entries = memory.entries();
    assert_eq!(entries.len(), 3);
    let whole = entries.iter().find(|(_, e)| e.kind == Kind::Whole).unwrap();
    assert_eq!(whole.1.target, "The tenancy ends. The deposit stays.");
    assert!(whole.1.made_by.same(&contract()[0].made_by));
    for (_, sentence) in entries.iter().filter(|(_, e)| e.kind == Kind::Sentence) {
        assert_eq!(sentence.from, Some(whole.0));
    }
    close(&memory);
}

#[test]
fn turned_off_it_keeps_the_entries_and_leaves_the_keychain_alone() {
    let folder = Folder::with(contract());
    let (memory, events) = folder.opened();
    memory.turn_off();
    assert!(memory.is_empty(), "nothing is found from the click on");
    memory.remember(
        vec![corrected("Zu spät.", "Too late.")],
        false,
        NOW,
        memory.deletions(),
    );
    assert!(memory.is_empty(), "and nothing is taken");
    assert_eq!(events.recv_timeout(LONG), Ok(Event::Off { stored: 3 }));

    let calls = folder.keys.calls();
    assert_eq!(folder.off(), 3);
    assert_eq!(folder.keys.calls(), calls);

    let (memory, _) = folder.turn_on();
    assert_eq!(memory.len(), 3);
    close(&memory);
    assert_eq!(folder.stored().len(), 3, "it stays on");
}

#[test]
fn without_a_keychain_it_can_not_be_turned_on() {
    let folder = Folder::new();
    folder.keys.lock();
    let refused = Memory::turn_on(&folder.path, folder.keys(), NOW, events().0);
    assert_eq!(
        refused.err(),
        Some(MemoryError::Keychain("it is locked".into()))
    );
    assert!(!folder.path.exists(), "and there is no file");
}

#[test]
fn a_folder_that_can_not_be_written_leaves_no_key() {
    let mut folder = Folder::new();
    folder.path = folder.path.with_file_name("missing").join("memory.db");
    let refused = Memory::turn_on(&folder.path, folder.keys(), NOW, events().0);
    assert!(matches!(refused.err(), Some(MemoryError::File(_))));
    assert!(folder.keys.ids().is_empty());
}

// ---------------------------------------------------------------------
// What is in the file
// ---------------------------------------------------------------------

#[test]
fn the_file_tells_no_word_and_no_address() {
    let folder = Folder::new();
    let (memory, _) = folder.turn_on();
    let mut whole = contract().remove(0);
    whole.replaced = vec![("lease".into(), "tenancy".into())];
    whole.sent_to = Some("api.example.com".into());
    memory.remember(vec![whole], false, NOW, memory.deletions());
    let id = memory.entries()[0].0;
    memory.used(id, NOW + 1);
    memory.remember(contract(), false, NOW, memory.deletions());
    memory.delete(id);
    memory.remember(contract(), false, NOW, memory.deletions());
    close(&memory);

    assert!(crate::platform::owner_only_permissions_are_enforced_for_test(&folder.path).unwrap());
    let file = String::from_utf8_lossy(&folder.bytes()).to_lowercase();
    assert!(file.contains("remember"), "the switch can be read");
    for word in [
        "mietvertrag",
        "kaution",
        "tenancy",
        "deposit",
        "lease",
        "example",
        "https",
        "english",
        "built-in",
        "whole",
        "corrected",
    ] {
        assert!(!file.contains(word), "{word}");
    }
}

/// The blob of each entry as it is in the file.
fn blobs(folder: &Folder) -> Vec<Vec<u8>> {
    let conn = rusqlite::Connection::open(&folder.path).unwrap();
    let mut rows = conn
        .prepare("SELECT data FROM entries ORDER BY id")
        .unwrap();
    let blobs = rows.query_map([], |row| row.get(0)).unwrap();
    blobs.map(Result::unwrap).collect()
}

#[test]
fn the_size_of_an_entry_does_not_tell_its_length() {
    let folder = Folder::with(vec![
        corrected("Ja.", "Yes."),
        corrected("Nein, nie.", "No, never."),
    ]);
    let sizes: Vec<_> = blobs(&folder).iter().map(Vec::len).collect();
    assert_eq!(sizes[0], sizes[1]);
    // 16 bytes prove that nobody changed it.
    assert_eq!((sizes[0] - 16) % 256, 0);
}

#[test]
fn a_deleted_entry_is_overwritten() {
    let folder = Folder::with(contract());
    let blobs = blobs(&folder);
    let is_there = |blob: &[u8]| {
        let piece = &blob[blob.len() - 64..];
        folder.bytes().windows(64).any(|bytes| bytes == piece)
    };
    assert!(blobs.iter().all(|blob| is_there(blob)));

    let Ok(File::On(mut opened)) = Store::open(&folder.path, folder.keys()) else {
        panic!("it isn't on");
    };
    opened.store.write(&[1, 2, 3], &[]).unwrap();
    // Also in the journal, which stays as long as the file is open.
    assert!(!blobs.iter().any(|blob| is_there(blob)));
}

#[test]
fn a_damaged_entry_does_not_harm_the_others() {
    let folder = Folder::with(contract());
    folder.sql("UPDATE entries SET data = zeroblob(272) WHERE id = 2");
    assert_eq!(folder.stored().len(), 2);
    let conn = rusqlite::Connection::open(&folder.path).unwrap();
    let left: i64 = conn
        .query_row("SELECT count(*) FROM entries", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 2, "nobody could delete it otherwise");
}

/// The app that wrote it may be back tomorrow.
#[test]
fn an_entry_of_a_later_version_stays() {
    let folder = Folder::with(contract());
    let Ok(File::On(opened)) = Store::open(&folder.path, folder.keys()) else {
        panic!("it isn't on");
    };
    let json = b"{\"kind\":\"Paragraph\"}";
    let (data, nonce) = crate::history::crypto::encrypt(opened.store.secret(), json).unwrap();
    drop(opened);
    let conn = rusqlite::Connection::open(&folder.path).unwrap();
    let insert = "INSERT INTO entries (id, data, nonce) VALUES (9, ?1, ?2)";
    conn.execute(insert, (data, nonce.as_slice())).unwrap();
    drop(conn);
    assert_eq!(folder.stored().len(), 3);
    assert_eq!(blobs(&folder).len(), 4);
    // Turned off, the window counts what is in the file.
    let (memory, events) = folder.opened();
    assert_eq!(memory.len(), 3);
    memory.turn_off();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::Off { stored: 4 }));
    close(&memory);
    // It goes with everything else.
    let (memory, events) = folder.turn_on();
    memory.delete_all();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::AllDeleted));
    close(&memory);
    assert!(blobs(&folder).is_empty());
}

#[test]
fn only_the_user_can_read_the_file_and_its_journal() {
    let folder = Folder::new();
    let (memory, _) = folder.turn_on();
    for name in ["memory.db", "memory.db-journal"] {
        let path = folder.path.with_file_name(name);
        let is_private = crate::platform::owner_only_permissions_are_enforced_for_test(&path);
        assert!(is_private.unwrap(), "{name}");
    }
    close(&memory);
}

/// It is opened while the clock says `now`.
fn opened_at(folder: &Folder, now: i64) -> Memory {
    match Memory::open(&folder.path, folder.keys(), now, events().0) {
        Ok(Opened::On(memory)) => memory,
        _ => panic!("it isn't on"),
    }
}

/// How many entries are left when it is opened at `now`.
fn left_at(folder: &Folder, now: i64) -> usize {
    let memory = opened_at(folder, now);
    let left = memory.len();
    close(&memory);
    left
}

#[test]
fn one_start_with_a_wrong_clock_deletes_nothing() {
    const YEAR: i64 = 365 * 24 * 60 * 60;
    let folder = Folder::with(contract());
    assert_eq!(left_at(&folder, NOW + YEAR + 5), 3, "far ahead");
    assert_eq!(left_at(&folder, NOW + 1), 3);

    // Far behind, and something is used and copied.
    let memory = opened_at(&folder, 0);
    memory.used(memory.entries()[0].0, 0);
    let mut new = corrected("Neu.", "New.");
    (new.created, new.used) = (0, 0);
    memory.remember(vec![new], false, 0, memory.deletions());
    close(&memory);
    assert_eq!(left_at(&folder, NOW + 2), 4);
    assert_eq!(left_at(&folder, NOW + 3), 4);

    // What wasn't used for a year goes at the second start.
    assert_eq!(left_at(&folder, NOW + YEAR + 9), 4);
    assert_eq!(left_at(&folder, NOW + YEAR + 10), 0);
}

#[test]
fn an_id_is_never_used_twice() {
    let folder = Folder::with(contract());
    let (memory, _) = folder.opened();
    let last = memory.entries()[0].0;
    memory.delete(last);
    close(&memory);
    let (memory, events) = folder.opened();
    memory.remember(
        vec![corrected("Neu.", "New.")],
        false,
        NOW,
        memory.deletions(),
    );
    let new = memory.entries()[0].0;
    assert!(new > last);
    memory.delete_all();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::AllDeleted));
    memory.remember(
        vec![corrected("Neuer.", "Newer.")],
        false,
        NOW,
        memory.deletions(),
    );
    assert!(memory.entries()[0].0 > new);
    close(&memory);
}

#[test]
fn a_translation_against_a_term_of_today_is_not_offered() {
    let folder = Folder::with(contract());
    let (memory, _) = folder.opened();
    let text = " Der Mietvertrag endet. Die Kaution bleibt.\r\n";
    let to = &contract()[0].made_by;
    let (on, off) = (GlossaryConfig::default(), GlossaryConfig::default());
    let off = GlossaryConfig {
        enabled: false,
        ..off
    };
    let row = |label: &'static str, glossary| Row {
        code: "en",
        label,
        template: "built-in",
        to,
        glossary,
    };
    let rows = [
        row("English", &on),
        row("English (formal)", &on),
        row("English", &off),
    ];
    let find = |terms: &str| {
        let found = memory.find(text, &rows, &Glossary::load_str(terms).unwrap());
        found.iter().map(Option::is_some).collect::<Vec<_>>()
    };
    let term = |source: &str, target: &str| {
        format!("[[entry]]\nsource = \"{source}\"\ntarget = \"{target}\"\nlanguages = [\"de->en\"]")
    };
    assert_eq!(find(""), [true, false, true]);
    assert_eq!(find(&term("Mietvertrag", "tenancy")), [true, false, true]);
    assert_eq!(find(&term("Zins", "interest")), [true, false, true]);
    // An action that doesn't use the glossary keeps it.
    assert_eq!(find(&term("Mietvertrag", "lease")), [false, false, true]);

    let whole = memory.entries().last().unwrap().0;
    assert_eq!(
        memory.find(text, &rows[..1], &Glossary::empty()),
        [Some(whole)]
    );
    memory.delete(whole);
    assert!(memory.get(whole).is_none());
    assert_eq!(find(""), [false; 3]);
    close(&memory);
}

// ---------------------------------------------------------------------
// It can't be read
// ---------------------------------------------------------------------

fn start_again(folder: &Folder) {
    let begun = Memory::start_again(&folder.path, folder.keys(), NOW, events().0).unwrap();
    assert!(begun.is_empty());
    begun.remember(
        vec![corrected("Neu.", "New.")],
        false,
        NOW,
        begun.deletions(),
    );
    close(&begun);
    assert_eq!(folder.stored(), ["Neu."]);
    assert_eq!(folder.keys.ids().len(), 1, "the old key is deleted");
}

#[test]
fn a_locked_keychain_only_pauses() {
    let folder = Folder::with(contract());
    folder.keys.lock();
    let refused = folder.open().err();
    assert_eq!(refused, Some(MemoryError::Keychain("it is locked".into())));
    folder.keys.unlock();
    assert_eq!(folder.stored().len(), 3);
}

#[test]
fn a_memory_without_its_keychain_can_be_turned_off() {
    let folder = Folder::with(contract());
    folder.keys.lock();
    assert!(folder.open().is_err());
    assert_eq!(Memory::turn_off_closed(&folder.path), Ok(3));
    let calls = folder.keys.calls();
    assert_eq!(folder.off(), 3);
    assert_eq!(folder.keys.calls(), calls, "no more questions");
    folder.keys.unlock();
    let (memory, _) = folder.turn_on();
    assert_eq!(memory.len(), 3);
    close(&memory);
}

#[test]
fn without_its_key_only_a_new_file_helps() {
    let folder = Folder::with(contract());
    let id = folder.keys.ids().remove(0);
    folder.keys.delete(&id).unwrap();
    assert_eq!(folder.open().err(), Some(MemoryError::Unreadable));
    start_again(&folder);
}

#[test]
fn with_a_wrong_key_only_a_new_file_helps() {
    let folder = Folder::with(contract());
    let id = folder.keys.ids().remove(0);
    folder.keys.write(&id, &[1; 32]).unwrap();
    assert_eq!(folder.open().err(), Some(MemoryError::Unreadable));
    folder.keys.write(&id, &[1; 5]).unwrap();
    assert_eq!(folder.open().err(), Some(MemoryError::Unreadable));
    assert_eq!(
        blobs(&folder).len(),
        3,
        "nothing is deleted without a click"
    );
    start_again(&folder);
}

#[test]
fn a_damaged_file_goes_together_with_its_key() {
    let folder = Folder::with(contract());
    let mut bytes = std::fs::read(&folder.path).unwrap();
    bytes[..100].fill(0x55);
    std::fs::write(&folder.path, &bytes).unwrap();
    assert_eq!(folder.open().err(), Some(MemoryError::Unreadable));
    start_again(&folder);
}

#[test]
fn a_file_of_something_else_is_not_ours() {
    let folder = Folder::new();
    folder.sql("CREATE TABLE notes (text); INSERT INTO notes VALUES ('x');");
    assert_eq!(folder.open().err(), Some(MemoryError::Unreadable));
    let refused = Memory::turn_on(&folder.path, folder.keys(), NOW, events().0);
    assert_eq!(refused.err(), Some(MemoryError::Unreadable));
}

#[test]
fn a_file_of_a_later_version_is_left_as_it_is() {
    let folder = Folder::with(contract());
    folder.sql("PRAGMA user_version = 2");
    let before = folder.bytes();
    assert_eq!(folder.open().err(), Some(MemoryError::Newer));
    let refused = Memory::turn_on(&folder.path, folder.keys(), NOW, events().0);
    assert_eq!(refused.err(), Some(MemoryError::Newer));
    let refused = Memory::start_again(&folder.path, folder.keys(), NOW, events().0);
    assert_eq!(refused.err(), Some(MemoryError::Newer));
    assert_eq!(
        Memory::delete_while_off(&folder.path, folder.keys.as_ref()),
        Err(MemoryError::Newer)
    );
    assert!(folder.bytes() == before);
}

#[test]
fn a_change_that_can_not_be_written_stops_the_memory() {
    let folder = Folder::with(contract());
    // As if the disk were full.
    folder
        .sql("CREATE TRIGGER full BEFORE INSERT ON entries BEGIN SELECT RAISE(ABORT, 'full'); END");
    let (memory, events) = folder.opened();
    memory.remember(
        vec![corrected("Neu.", "New.")],
        false,
        NOW,
        memory.deletions(),
    );
    let failed = events.recv_timeout(LONG).unwrap();
    assert!(
        matches!(failed, Event::Failed(MemoryError::File(_))),
        "{failed:?}"
    );
    assert!(memory.is_empty(), "what the file holds isn't certain");
    assert!(memory.close(LONG));
    // It gave the file back.
    assert_eq!(folder.stored().len(), 3);
}

// ---------------------------------------------------------------------
// Deleting
// ---------------------------------------------------------------------

#[test]
fn deleting_undone_and_done_again_leaves_no_sentence() {
    let folder = Folder::with(contract());
    let (memory, _) = folder.opened();
    let whole = memory.entries().last().unwrap().0;
    let deleted = memory.delete(whole);
    assert_eq!(deleted.len(), 3);
    assert!(memory.is_empty());
    memory.restore(deleted);
    assert_eq!(memory.len(), 3);
    close(&memory);

    let (memory, _) = folder.opened();
    assert_eq!(memory.delete(whole).len(), 3);
    assert!(memory.is_empty());
    close(&memory);
    assert!(folder.stored().is_empty());
}

/// The user copied a text, and deleted something while it was looked at.
#[test]
fn nothing_comes_back_after_deleting() {
    let folder = Folder::with(contract());
    let (memory, _) = folder.opened();
    let id = memory.entries()[0].0;
    for delete in [
        |memory: &Memory, id| drop(memory.delete(id)),
        |memory: &Memory, _| memory.delete_all(),
    ] {
        let before = memory.deletions();
        delete(&memory, id);
        let left = memory.len();
        memory.remember(contract(), false, NOW, before);
        assert_eq!(memory.len(), left);
        assert_ne!(memory.deletions(), before);
    }
    let deletions = memory.deletions();
    memory.remember(contract(), false, NOW, deletions);
    assert_eq!(memory.len(), contract().len());
    assert_eq!(memory.deletions(), deletions, "storing isn't deleting");
}

// ---------------------------------------------------------------------
// Examples
// ---------------------------------------------------------------------

/// What `memory` finds for the parts of a text that goes to `to`.
fn found_for(memory: &Memory, parts: &[&str], to: &Recipient) -> Vec<i64> {
    let settings = GlossaryConfig::default();
    let job = Job {
        row: Row {
            code: "en",
            label: "English",
            template: "built-in",
            to,
            glossary: &settings,
        },
        lang: Some("de"),
        glossary: &Glossary::empty(),
    };
    let found = memory.examples(parts, &[job], || true).remove(0);
    let may_have = memory.may_have_examples(&job.row);
    assert!(may_have || found.is_empty(), "the picker wouldn't look");
    found
}

fn examples_of<'a>(
    memory: &Arc<Memory>,
    ids: &[i64],
    to: &Recipient,
    terms: &'a Glossary,
) -> Examples<'a> {
    Examples {
        memory: Arc::clone(memory),
        ids: ids.to_vec(),
        lang: Some("de".into()),
        code: "en".into(),
        label: "English".into(),
        template: "built-in".into(),
        glossary: GlossaryConfig::default(),
        terms,
        to: to.clone(),
        address: "api.example.com".into(),
        sent: Arc::new(Sent::default()),
    }
}

fn sources_of(examples: &[Example]) -> Vec<&str> {
    examples.iter().map(|e| e.source.as_str()).collect()
}

#[test]
fn examples_are_off_until_the_user_turns_them_on() {
    let folder = Folder::with(boats());
    let to = &boats()[0].made_by;
    let (memory, _) = folder.opened();
    assert!(!memory.sends());
    assert!(found_for(&memory, &[OTHER_BOAT], to).is_empty());
    let ids: Vec<i64> = memory.entries().iter().map(|(id, _)| *id).collect();
    assert!(memory.may_send(&ids, to).is_empty());
    memory.set_sends(true);
    assert_eq!(found_for(&memory, &[OTHER_BOAT], to).len(), 1);
    assert_eq!(memory.may_send(&ids, to).len(), 2);
    close(&memory);

    let (memory, _) = folder.opened();
    assert!(memory.sends(), "after a restart");
    memory.delete_all();
    assert!(memory.sends(), "the switch is still on");
    close(&memory);

    let (memory, _) = folder.opened();
    assert!(memory.sends());
    memory.set_sends(false);
    assert!(!memory.sends());
    close(&memory);
    let (memory, _) = folder.opened();
    assert!(!memory.sends());

    // Turning the memory off and on is no yes to this.
    memory.set_sends(true);
    memory.turn_off();
    assert!(!memory.sends());
    memory.set_sends(true);
    assert!(!memory.sends(), "it is closed");
    close(&memory);
    let (memory, _) = folder.turn_on();
    assert!(!memory.sends());
    close(&memory);
}

/// Also if the file can't be written: it counts at once, and the memory stops.
#[test]
fn turning_examples_off_never_fails_quietly() {
    let folder = Folder::with(boats());
    let (memory, _) = folder.opened();
    memory.set_sends(true);
    close(&memory);
    folder.sql(
        "CREATE TRIGGER full BEFORE INSERT ON plain BEGIN SELECT RAISE(ABORT, 'full'); END;
         CREATE TRIGGER full2 BEFORE UPDATE ON plain BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    let (memory, events) = folder.opened();
    memory.set_sends(false);
    assert!(!memory.sends());
    let failed = events.recv_timeout(LONG).unwrap();
    assert!(matches!(failed, Event::Failed(_)), "{failed:?}");
    assert!(memory.close(LONG));
}

#[test]
fn examples_go_only_to_who_made_them() {
    let folder = Folder::with(boats());
    let to = boats()[0].made_by.clone();
    let (memory, _) = folder.opened();
    memory.set_sends(true);
    let ids: Vec<i64> = memory.entries().iter().map(|(id, _)| *id).collect();
    let other_key = Recipient {
        key_mark: KeyMark::Known([8; 16]),
        ..to.clone()
    };
    let unknown = Recipient {
        key_mark: KeyMark::Unknown,
        ..to.clone()
    };
    let mut elsewhere = to.clone();
    elsewhere.connection.base_url = "http://localhost:1234".into();
    for other in [&other_key, &unknown, &elsewhere] {
        assert!(found_for(&memory, &[OTHER_BOAT], other).is_empty());
        assert!(memory.may_send(&ids, other).is_empty());
    }

    // An unknown key is not even the same as itself.
    let mut entry = boats().remove(0);
    entry.made_by = unknown.clone();
    memory.delete_all();
    memory.remember(vec![entry], false, NOW, memory.deletions());
    let id = memory.entries()[0].0;
    assert!(found_for(&memory, &[OTHER_BOAT], &unknown).is_empty());
    assert!(memory.may_send(&[id], &unknown).is_empty());
    assert!(memory.may_send(&[id], &to).is_empty());
    close(&memory);
}

#[test]
fn a_search_for_examples_follows_what_is_stored() {
    let folder = Folder::with(Vec::new());
    let to = &boats()[0].made_by;
    let (memory, _) = folder.opened();
    memory.set_sends(true);
    let texts = [OTHER_BOAT, OTHER_FERRY];
    assert!(found_for(&memory, &texts, to).is_empty());
    memory.remember(boats(), false, NOW, memory.deletions());
    let found = found_for(&memory, &texts, to);
    assert_eq!(found.len(), 2);
    let source = |id: &i64| memory.get(*id).unwrap().source.clone();
    assert_eq!(found.iter().map(source).collect::<Vec<_>>(), [BOAT, FERRY]);

    let deleted = memory.delete(found[0]);
    assert_eq!(found_for(&memory, &texts, to), [found[1]]);
    memory.restore(deleted);
    assert_eq!(found_for(&memory, &texts, to), found);

    let settings = GlossaryConfig::default();
    let row = Row {
        code: "en",
        label: "English",
        template: "built-in",
        to,
        glossary: &settings,
    };
    let job = Job {
        row,
        lang: Some("de"),
        glossary: &Glossary::empty(),
    };
    let stopped = memory.examples(&texts, &[job, job], || false);
    assert_eq!(stopped, [Vec::<i64>::new(), Vec::new()], "nobody waits");
    let other_label = Row {
        label: "English (formal)",
        ..row
    };
    assert!(memory.may_have_examples(&row));
    assert!(!memory.may_have_examples(&other_label));
    close(&memory);
}

#[test]
fn what_goes_along_is_counted_and_was_announced() {
    let folder = Folder::with(boats());
    let to = &boats()[0].made_by;
    let (memory, _) = folder.opened();
    let memory = Arc::new(memory);
    memory.set_sends(true);
    let both = found_for(&memory, &[OTHER_BOAT, OTHER_FERRY], to);
    let (boat, ferry) = (both[0], both[1]);
    let terms = Glossary::empty();
    let part = format!("{OTHER_BOAT} {OTHER_FERRY}");

    let examples = examples_of(&memory, &both, to, &terms);
    let mut sent = examples.for_part(&part, 0, PER_JOB);
    sent.sort_by(|a, b| a.source.cmp(&b.source));
    assert_eq!(sources_of(&sent), [BOAT, FERRY]);
    assert_eq!(sent[0].target, "The boat is in Kiel marina.");
    assert_eq!(examples.for_part(&part, 0, 1).len(), 1, "no more than that");
    let first = memory.get(boat).unwrap();
    assert_eq!(first.sent_to.as_deref(), Some("api.example.com"));
    assert!(first.sent >= 1 && first.sent_at.is_some() && first.used > NOW);
    let mut ids = both.clone();
    ids.sort_unstable();
    assert_eq!(examples.sent.ids(), ids);

    // Only what the user was told about.
    let examples = examples_of(&memory, &[ferry], to, &terms);
    assert_eq!(sources_of(&examples.for_part(&part, 0, PER_JOB)), [FERRY]);
    assert!(examples.for_part(OTHER_BOAT, 0, PER_JOB).is_empty());
    assert_eq!(examples.sent.ids(), [ferry]);

    // Not with a term of today that says something else.
    let entry = "[[entry]]\nsource = \"Kai\"\ntarget = \"dock\"\nlanguages = [\"de->en\"]";
    let today = Glossary::load_str(entry).unwrap();
    let examples = examples_of(&memory, &both, to, &today);
    assert_eq!(sources_of(&examples.for_part(&part, 0, PER_JOB)), [BOAT]);
    let times = memory.get(boat).unwrap().sent;
    close(&memory);
    let (memory, _) = folder.opened();
    assert_eq!(memory.get(boat).unwrap().sent, times, "it is in the file");
    close(&memory);
}

/// While a job runs, between two of its parts.
#[test]
fn what_is_deleted_or_turned_off_goes_along_no_more() {
    type Change = fn(&Memory, i64);
    let ways: [(&str, Change); 5] = [
        ("the entry", |memory, id| drop(memory.delete(id))),
        ("all", |memory, _| memory.delete_all()),
        ("the switch", |memory, _| memory.set_sends(false)),
        ("the memory", |memory, _| memory.turn_off()),
        ("quit", |memory, _| close(memory)),
    ];
    for (case, change) in ways {
        let folder = Folder::with(boats());
        let to = &boats()[0].made_by;
        let memory = Arc::new(folder.opened().0);
        memory.set_sends(true);
        let ids = found_for(&memory, &[OTHER_BOAT], to);
        let terms = Glossary::empty();
        let examples = examples_of(&memory, &ids, to, &terms);
        assert_eq!(examples.for_part(OTHER_BOAT, 0, PER_JOB).len(), 1, "{case}");
        change(&memory, ids[0]);
        assert!(
            examples.for_part(OTHER_BOAT, 0, PER_JOB).is_empty(),
            "{case}"
        );
        assert!(found_for(&memory, &[OTHER_BOAT], to).is_empty(), "{case}");
        close(&memory);
    }
}

/// The user made the same correction in three texts.
fn lease() -> Vec<Entry> {
    let entry = |source: &str, target: &str| {
        let mut entry = corrected(source, target);
        entry.replaced = vec![("lease".into(), "tenancy agreement".into())];
        entry
    };
    vec![
        entry(
            "Der Mietvertrag endet im Mai.",
            "The tenancy agreement ends in May.",
        ),
        entry(
            "Wir schicken Ihnen den Mietvertrag.",
            "We will send you the tenancy agreement.",
        ),
        entry(
            "Bitte lesen Sie den Mietvertrag.",
            "Please read the tenancy agreement.",
        ),
    ]
}

fn suggested(memory: &Memory) -> Vec<String> {
    let found = memory.terms().suggest(&Glossary::empty()).into_iter();
    found
        .map(|one| format!("{} {} {}", one.pair(), one.source, one.target))
        .collect()
}

const LEASE: &str = "de->en Mietvertrag tenancy agreement";

#[test]
fn a_dismissed_term_comes_back_only_after_delete_all() {
    let folder = Folder::with(lease());
    let (memory, _) = folder.opened();
    assert_eq!(suggested(&memory), [LEASE]);
    let revision = memory.revision();
    memory.dismiss(&memory.terms().suggest(&Glossary::empty())[0]);
    assert!(suggested(&memory).is_empty(), "from the click on");
    assert_ne!(memory.revision(), revision);
    assert_eq!(memory.len(), 3);
    close(&memory);

    let file = String::from_utf8_lossy(&folder.bytes()).to_lowercase();
    for word in ["mietvertrag", "tenancy", "dismissed\":"] {
        assert!(!file.contains(word), "{word}");
    }
    let (memory, events) = folder.opened();
    assert!(suggested(&memory).is_empty(), "also after a restart");
    // Another dismissal keeps this one.
    let other = Suggestion {
        lang: "de".into(),
        code: "en".into(),
        source: "Vorgang".into(),
        target: "case".into(),
        instead: "process".into(),
        count: 3,
    };
    memory.dismiss(&other);
    memory.turn_off();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::Off { stored: 3 }));
    let (memory, events) = folder.turn_on();
    assert!(suggested(&memory).is_empty(), "also after turning it off");

    memory.delete_all();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::AllDeleted));
    memory.remember(lease(), false, NOW, memory.deletions());
    assert_eq!(suggested(&memory), [LEASE]);
    close(&memory);
    let (memory, _) = folder.opened();
    assert_eq!(suggested(&memory), [LEASE]);
    close(&memory);
}

/// Without them the user is only asked again.
#[test]
fn unreadable_dismissed_terms_harm_nothing() {
    let folder = Folder::with(lease());
    let (memory, _) = folder.opened();
    memory.dismiss(&memory.terms().suggest(&Glossary::empty())[0]);
    close(&memory);
    folder.sql("UPDATE sealed SET data = zeroblob(272) WHERE name = 'dismissed'");
    let (memory, _) = folder.opened();
    assert_eq!(memory.len(), 3);
    assert_eq!(suggested(&memory), [LEASE]);
    close(&memory);
}

/// The glossary has pairs of two letters only.
#[test]
fn only_pairs_of_the_glossary_are_suggested() {
    for (lang, code, count) in [
        (Some("de"), "en", 1),
        (None, "en", 0),
        (Some("de"), "en-GB", 0),
    ] {
        let mut entries = lease();
        for entry in &mut entries {
            entry.lang = lang.map(str::to_string);
            entry.code = code.into();
        }
        let folder = Folder::with(entries);
        let (memory, _) = folder.opened();
        assert_eq!(suggested(&memory).len(), count, "{lang:?} {code}");
        close(&memory);
    }
}

#[test]
fn delete_all_takes_the_key_along() {
    let folder = Folder::with(contract());
    let old = folder.keys.ids();
    let (memory, events) = folder.opened();
    let mark = memory.mark("sk-1");
    memory.delete_all();
    assert!(memory.is_empty(), "from the click on");
    assert_eq!(events.recv_timeout(LONG), Ok(Event::AllDeleted));
    assert!(
        !memory.mark("sk-1").same(&mark),
        "it depends on the new key"
    );
    memory.remember(
        vec![corrected("Neu.", "New.")],
        false,
        NOW,
        memory.deletions(),
    );
    close(&memory);

    let new = folder.keys.ids();
    assert_eq!(new.len(), 1);
    assert_ne!(new, old);
    assert_eq!(folder.stored(), ["Neu."]);
}

#[test]
fn delete_all_deletes_also_when_the_keychain_is_locked() {
    let folder = Folder::with(contract());
    let old = folder.keys.ids();
    let (memory, events) = folder.opened();
    folder.keys.lock();
    memory.delete_all();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::AllDeleted));
    let locked = MemoryError::Keychain("it is locked".into());
    assert_eq!(events.recv_timeout(LONG), Ok(Event::NoNewKey(locked)));
    assert_eq!(folder.off(), 0);
    assert!(blobs(&folder).is_empty());
    assert_eq!(folder.keys.ids(), old, "the keychain didn't give it up");

    folder.keys.unlock();
    assert_eq!(folder.off(), 0);
    assert!(folder.keys.ids().is_empty(), "it does at the next start");
    let calls = folder.keys.calls();
    assert_eq!(folder.off(), 0);
    assert_eq!(folder.keys.calls(), calls, "and then no more");
}

/// The keychain asks for the new key, and the user quits without an answer.
#[test]
fn delete_all_does_not_wait_for_the_keychain() {
    let folder = Folder::with(contract());
    let blobs = blobs(&folder);
    let (memory, events) = folder.opened();
    let asks = folder.keys.ask();
    memory.delete_all();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::AllDeleted));
    let bytes = folder.bytes();
    for blob in &blobs {
        let piece = &blob[blob.len() - 64..];
        assert!(!bytes.windows(64).any(|bytes| bytes == piece));
    }
    assert!(matches!(memory.mark("sk-1"), KeyMark::Unknown));

    // What is copied meanwhile is stored when there is a key.
    memory.remember(
        vec![corrected("Neu.", "New.")],
        false,
        NOW,
        memory.deletions(),
    );
    drop(asks);
    close(&memory);
    assert_eq!(folder.stored(), ["Neu."]);
    assert_eq!(folder.keys.ids().len(), 1);
}

#[test]
fn what_is_left_can_be_deleted_while_it_is_off() {
    let folder = Folder::with(contract());
    let (memory, events) = folder.opened();
    memory.turn_off();
    events.recv_timeout(LONG).unwrap();
    Memory::delete_while_off(&folder.path, folder.keys.as_ref()).unwrap();
    assert_eq!(folder.off(), 0);
    assert!(folder.keys.ids().is_empty());
    let (memory, _) = folder.turn_on();
    assert!(memory.is_empty());
    close(&memory);
}

#[test]
fn delete_all_in_one_folder_leaves_the_other_alone() {
    let (one, other) = (Folder::with(contract()), Folder::with(contract()));
    // As in the real keychain, all keys are in one place.
    let keys = one.keys();
    let id = other.keys.ids().remove(0);
    keys.write(&id, &other.keys.read(&id).unwrap().unwrap())
        .unwrap();
    let (memory, events) = one.opened();
    memory.delete_all();
    assert_eq!(events.recv_timeout(LONG), Ok(Event::AllDeleted));
    close(&memory);
    assert!(keys.read(&id).unwrap().is_some());
    assert_eq!(other.stored().len(), 3);
}

// ---------------------------------------------------------------------
// A second process
// ---------------------------------------------------------------------

const TASK: &str = "CLIPT9N_TEST_MEMORY_TASK";
const FILE: &str = "CLIPT9N_TEST_MEMORY_FILE";
const STOP: &str = "CLIPT9N_TEST_MEMORY_STOP";
const HERE: &str = "waiting to be killed";

/// The store calls this at every step a crash may separate from the next.
pub(super) fn reached(step: &str) {
    if std::env::var(STOP).is_ok_and(|stop| stop == step) {
        wait_to_be_killed();
    }
}

fn wait_to_be_killed() -> ! {
    say_here();
    std::thread::sleep(LONG);
    panic!("nobody killed this process");
}

fn say_here() {
    let mut out = std::io::stdout().lock();
    writeln!(out, "\n{HERE}").unwrap();
    out.flush().unwrap();
}

/// Not a test of its own: the others start it.
#[test]
#[ignore = "runs as the second process of other tests"]
fn second_process() {
    let Ok(task) = std::env::var(TASK) else {
        return;
    };
    let path = PathBuf::from(std::env::var(FILE).unwrap());
    let keys = Keys::beside(&path);
    let open = || match Store::open(&path, keys.clone()).unwrap() {
        File::On(loaded) => loaded.store,
        File::Off { .. } => panic!("it is off"),
    };
    match task.as_str() {
        "hold" => {
            let _store = open();
            wait_to_be_killed();
        }
        "write" => {
            let mut store = open();
            for n in 1.. {
                let text = format!("{n} ").repeat(900);
                let entry = Arc::new(corrected(&text, &text));
                // Two rows that belong together, and one that goes.
                let put = [(2 * n, Arc::clone(&entry)), (2 * n + 1, entry)];
                store.write(&[2 * n - 40, 2 * n - 39], &put).unwrap();
                if n == 30 {
                    say_here();
                }
            }
        }
        "turn on" => drop(Store::turn_on(&path, keys).unwrap()),
        "delete all" => {
            let mut store = open();
            store.delete_all().unwrap();
            drop(store.renew().unwrap());
        }
        "start again" => drop(Store::start_again(&path, keys).unwrap()),
        other => panic!("{other}?"),
    }
}

/// Start it and come back when it waits, or after its 30th write.
fn start(folder: &Folder, task: &str, stop: &str) -> Child {
    let module = module_path!().split_once("::").unwrap().1;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("{module}::second_process"),
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(TASK, task)
        .env(FILE, &folder.path)
        .env(STOP, stop)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let waits = lines.any(|line| line.unwrap() == HERE);
    assert!(waits, "{task} ended before it reached {stop:?}");
    child
}

/// `kill -9`, or what Windows has for it.
fn kill(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn only_one_process_has_the_file_until_it_is_killed() {
    let folder = Folder::with(contract());
    let first = start(&folder, "hold", "");
    assert_eq!(folder.open().err(), Some(MemoryError::InUse));
    let refused = Memory::turn_on(&folder.path, folder.keys(), NOW, events().0);
    assert_eq!(refused.err(), Some(MemoryError::InUse));
    let refused = Memory::start_again(&folder.path, folder.keys(), NOW, events().0);
    assert_eq!(refused.err(), Some(MemoryError::InUse));
    assert_eq!(
        Memory::delete_while_off(&folder.path, folder.keys.as_ref()),
        Err(MemoryError::InUse)
    );
    kill(first);
    assert_eq!(folder.stored().len(), 3);
    assert_eq!(folder.keys.ids().len(), 1, "no key is left of the attempts");
}

/// The other one starts, stores something and quits while the keychain of
/// this one still waits for the user.
#[test]
fn what_another_clipt9n_stored_meanwhile_is_not_overwritten() {
    type Begin = fn(&Path, Arc<dyn KeyStore>, i64, Notify) -> Result<Memory, MemoryError>;
    let cases: [(&str, Begin); 2] = [
        ("turned on", Memory::turn_on),
        ("began again", Memory::start_again),
    ];
    for (case, begin) in cases {
        let folder = Folder::new();
        if case == "began again" {
            std::fs::write(&folder.path, "no database").unwrap();
        }
        let slow = Keys::beside(&folder.path);
        let asks = slow.ask();
        std::thread::scope(|scope| {
            let (keys, path) = (Arc::clone(&slow), &folder.path);
            let ours = scope.spawn(move || begin(path, keys, NOW, events().0).unwrap());
            while slow.calls() == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            let theirs = begin(&folder.path, folder.keys(), NOW, events().0).unwrap();
            theirs.remember(contract(), false, NOW, theirs.deletions());
            close(&theirs);
            drop(asks);
            let ours = ours.join().unwrap();
            assert_eq!(ours.len(), 3, "{case}");
            close(&ours);
        });
        assert_eq!(folder.stored().len(), 3, "{case}");
        assert_eq!(folder.keys.ids().len(), 1, "{case}: no key is left over");
    }
}

/// The second gets the file as soon as the first is done.
#[test]
fn two_that_start_at_once_do_not_block_each_other() {
    let folder = Folder::with(contract());
    let start = Barrier::new(2);
    let open = || {
        start.wait();
        connect_within(&folder.path, LONG / 6).err()
    };
    for n in 0..60 {
        let refused = std::thread::scope(|scope| {
            let both = [scope.spawn(open), scope.spawn(open)];
            both.map(|one| one.join().unwrap())
        });
        assert_eq!(refused, [None, None], "{n}");
    }
}

#[test]
fn a_process_killed_while_it_writes_leaves_whole_transactions() {
    let folder = Folder::with(Vec::new());
    for _ in 0..5 {
        kill(start(&folder, "write", ""));
        let (memory, _) = folder.opened();
        let ids: Vec<_> = memory.entries().iter().rev().map(|(id, _)| *id).collect();
        assert!(ids.len() >= 40, "{ids:?}");
        assert_eq!(ids[0] % 2, 0, "{ids:?}");
        assert!(ids.chunks(2).all(|pair| pair[1] == pair[0] + 1), "{ids:?}");
        close(&memory);
    }
}

#[test]
fn killed_while_it_was_turned_on_it_can_be_turned_on() {
    for step in ["key", "file", "empty tables", "tables"] {
        let folder = Folder::new();
        kill(start(&folder, "turn on", step));
        assert_eq!(folder.path.exists(), step != "key", "{step}");
        if step == "tables" {
            assert!(folder.stored().is_empty());
        } else {
            assert_eq!(folder.off(), 0, "{step}");
        }
        let (memory, _) = folder.turn_on();
        memory.remember(contract(), false, NOW, memory.deletions());
        close(&memory);
        assert_eq!(folder.stored().len(), 3, "{step}");
    }
}

#[test]
fn killed_during_delete_all_it_has_deleted_everything() {
    for step in ["deleted", "shrunk", "old key", "new key", "tables"] {
        let folder = Folder::with(contract());
        let old = folder.keys.ids().remove(0);
        kill(start(&folder, "delete all", step));
        assert!(folder.stored().is_empty(), "{step}");
        let has_old = folder.keys.ids().contains(&old);
        assert!(!has_old, "{step}: the old key goes at the next start");
        assert!(folder.stored().is_empty(), "{step}: it is still on");
    }
}

#[test]
fn killed_while_a_damaged_file_was_replaced_it_can_be_turned_on() {
    for step in ["file", "empty tables", "tables"] {
        let folder = Folder::with(contract());
        let old = folder.keys.ids().remove(0);
        folder.keys.write(&old, &[1; 32]).unwrap();
        kill(start(&folder, "start again", step));
        assert!(!folder.keys.ids().contains(&old), "{step}");
        let (memory, _) = folder.turn_on();
        assert!(memory.is_empty());
        close(&memory);
    }
}
