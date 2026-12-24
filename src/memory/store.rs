//! The file of the memory: `memory.db`, next to history.db.
//!
//! Readable in it are two switches, a random id and the number of entries;
//! each entry is one encrypted blob. Only one process at a time has the
//! file, even for reading: a second one would go on using entries that were
//! deleted in the first.
//!
//! The lock belongs to the process and ends with it. On Unix, closing any
//! handle of a file gives up all the locks the process has on it, so nothing
//! else in the app may open this file while it is in use.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction};
use zeroize::Zeroizing;

use super::keys::{self, KeyStore, Secret};
use super::suggest::Dismissed;
use super::{Entry, MemoryError};
use crate::history::crypto;

/// Of the layout. A higher one was written by a later version.
const VERSION: i64 = 1;

/// How long to wait for a clipt9n that is just closing.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 3 });

/// Three tables, and nothing in them.
const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS plain
        (name TEXT PRIMARY KEY, value TEXT NOT NULL);
    CREATE TABLE IF NOT EXISTS sealed
        (name TEXT PRIMARY KEY, data BLOB NOT NULL, nonce BLOB NOT NULL);
    CREATE TABLE IF NOT EXISTS entries
        (id INTEGER PRIMARY KEY AUTOINCREMENT, data BLOB NOT NULL, nonce BLOB NOT NULL);";

/// Entries are padded to a multiple of this, so that the size of the blob
/// doesn't tell the length of a text.
const PADDING: usize = 256;

/// Decrypts only with the file's own key.
const CHECK: &[u8] = b"clipt9n-memory";

type Rows = Vec<(i64, Entry)>;

pub(super) struct Store {
    conn: Connection,
    key: Secret,
    keys: Arc<dyn KeyStore>,
}

/// A file that is open, with what is in it.
pub(super) struct Loaded {
    pub store: Store,
    pub entries: Rows,
    pub dismissed: Vec<Dismissed>,
    /// Whether corrections may go along as examples.
    pub sends: bool,
    /// Higher than every id the file ever had.
    pub next_id: i64,
}

pub(super) enum Opened {
    /// The user has it off. The file is closed again.
    Off {
        stored: usize,
    },
    On(Box<Loaded>),
}

/// What anybody can read in the file.
#[derive(Default)]
struct Plain {
    remember: bool,
    /// Corrections may go along as examples.
    send: bool,
    /// `None` when nothing was ever stored, or everything was deleted.
    id: Option<String>,
    /// Ids of keys that couldn't be deleted yet.
    old_ids: Vec<String>,
}

impl Store {
    /// Open the file if there is one and the user wants it. Otherwise the
    /// keychain isn't touched.
    pub fn open(path: &Path, keys: Arc<dyn KeyStore>) -> Result<Opened, MemoryError> {
        if !exists(path)? {
            return Ok(Opened::Off { stored: 0 });
        }
        let conn = connect(path)?;
        let plain = Plain::read(&conn)?;
        delete_old_keys(&conn, keys.as_ref());
        if !plain.remember {
            return Ok(Opened::Off {
                stored: count(&conn)?,
            });
        }
        let loaded = match plain.id {
            Some(id) => Self::load(conn, &id, keys)?,
            // Everything was deleted, and the app ended before there was a
            // new key.
            None => Self::begin(conn, keys::create(keys.as_ref())?, keys)?,
        };
        Ok(Opened::On(Box::new(loaded)))
    }

    /// Turn the memory on, with what is still stored.
    pub fn turn_on(path: &Path, keys: Arc<dyn KeyStore>) -> Result<Loaded, MemoryError> {
        if exists(path)? {
            let mut conn = connect(path)?;
            return match Plain::read(&conn)?.id {
                Some(id) => {
                    let mut loaded = Self::load(conn, &id, keys)?;
                    switch(&mut loaded.store.conn, true)?;
                    Ok(loaded)
                }
                None => {
                    let new = keys::create(keys.as_ref())?;
                    make_tables(&mut conn).inspect_err(|_| forget(&new.0, keys.as_ref()))?;
                    Self::begin(conn, new, keys)
                }
            };
        }
        // The key first: without one there is nothing to turn on, and there
        // must be no file then.
        let new = keys::create(keys.as_ref())?;
        reached("key");
        let conn = make_file(path).and_then(|()| connect(path));
        // The keychain may have waited for the user, and another clipt9n was
        // turned on meanwhile. Its entries need its key.
        let is_new = conn.and_then(|conn| Ok((Plain::read(&conn)?.id.is_none(), conn)));
        match is_new {
            Ok((true, mut conn)) => {
                make_tables(&mut conn).inspect_err(|_| forget(&new.0, keys.as_ref()))?;
                Self::begin(conn, new, keys)
            }
            Ok((false, conn)) => {
                drop(conn);
                forget(&new.0, keys.as_ref());
                Self::turn_on(path, keys)
            }
            Err(e) => {
                forget(&new.0, keys.as_ref());
                Err(e)
            }
        }
    }

    /// Delete a file that can't be read any more, together with its key, and
    /// begin a new one.
    pub fn start_again(path: &Path, keys: Arc<dyn KeyStore>) -> Result<Loaded, MemoryError> {
        if !exists(path)? {
            return Self::turn_on(path, keys);
        }
        let old = old_ids(path)?;
        let new = keys::create(keys.as_ref())?;
        reached("key");
        // The keychain may have waited for the user. Another clipt9n that
        // began a new file meanwhile may have stored something in it.
        let now = old_ids(path).inspect_err(|_| forget(&new.0, keys.as_ref()))?;
        if now != old {
            forget(&new.0, keys.as_ref());
            return Self::turn_on(path, keys);
        }
        let mut left = old;
        left.retain(|old| keys.delete(old).is_err());
        let made = remove(path)
            .and_then(|()| make_file(path))
            .and_then(|()| connect(path))
            .and_then(|mut conn| {
                make_tables(&mut conn)?;
                remember_old_keys(&conn, left).map_err(failed)?;
                Ok(conn)
            });
        let conn = made.inspect_err(|_| forget(&new.0, keys.as_ref()))?;
        Self::begin(conn, new, keys)
    }

    fn begin(
        mut conn: Connection,
        new: (String, Secret),
        keys: Arc<dyn KeyStore>,
    ) -> Result<Loaded, MemoryError> {
        give_key(&mut conn, &new, keys.as_ref())?;
        Self::load(conn, &new.0, keys)
    }

    fn load(conn: Connection, id: &str, keys: Arc<dyn KeyStore>) -> Result<Loaded, MemoryError> {
        let key = keys::load(keys.as_ref(), id)?;
        let check = sealed_row(&conn, &key, "check").map_err(damaged)?;
        if check.is_none_or(|check| check.as_slice() != CHECK) {
            return Err(MemoryError::Unreadable);
        }
        let mut store = Self { conn, key, keys };
        let (entries, broken) = store.entries().map_err(damaged)?;
        if !broken.is_empty() {
            // Nobody could see or delete them otherwise.
            tracing::warn!(rows = broken.len(), "removing damaged memory entries");
            store.write(&broken, &[])?;
        }
        let next_id = store
            .conn
            .query_row(
                "SELECT max(coalesce((SELECT seq FROM sqlite_sequence WHERE name = 'entries'), 0),
                            coalesce((SELECT max(id) FROM entries), 0)) + 1",
                [],
                |row| row.get(0),
            )
            .map_err(damaged)?;
        let plain = Plain::read_rows(&store.conn).map_err(damaged)?;
        Ok(Loaded {
            dismissed: store.dismissed(),
            sends: plain.send,
            store,
            entries,
            next_id,
        })
    }

    /// The entries, and the ids of those that can't be decrypted. What can be
    /// decrypted but not understood, a later version wrote: it stays.
    fn entries(&self) -> rusqlite::Result<(Rows, Vec<i64>)> {
        let (mut entries, mut broken, mut unknown) = (Vec::new(), Vec::new(), 0);
        let mut rows = self.conn.prepare("SELECT id, data, nonce FROM entries")?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            match unseal(&self.key, row.get(1)?, row.get(2)?) {
                Some(json) => match serde_json::from_slice(&json) {
                    Ok(entry) => entries.push((id, entry)),
                    Err(_) => unknown += 1,
                },
                None => broken.push(id),
            }
        }
        if unknown > 0 {
            tracing::warn!(rows = unknown, "memory entries of a later version");
        }
        Ok((entries, broken))
    }

    pub fn secret(&self) -> &Secret {
        &self.key
    }

    /// Note that the file is opened at `now`. Returns when that was the time
    /// before.
    pub fn opened(&self, now: i64) -> Option<i64> {
        let before = sealed_row(&self.conn, &self.key, "opened").unwrap_or_default();
        if let Err(e) = seal_row(&self.conn, &self.key, "opened", now.to_string().as_bytes()) {
            // Reading works all the same, for example with a full disk.
            tracing::warn!(error = %e, "couldn't note the opening of the memory");
        }
        std::str::from_utf8(&before?).ok()?.parse().ok()
    }

    /// The terms that [`Self::dismiss`] wrote.
    fn dismissed(&self) -> Vec<Dismissed> {
        let row = sealed_row(&self.conn, &self.key, "dismissed").unwrap_or_default();
        let read = row.map(|json| serde_json::from_slice(&json));
        read.and_then(|read| {
            read.inspect_err(|_| tracing::warn!("the dismissed terms can't be read"))
                .ok()
        })
        .unwrap_or_default()
    }

    /// Write all terms that aren't to be suggested any more.
    pub fn dismiss(&mut self, all: &[Dismissed]) -> Result<(), MemoryError> {
        let json = padded_json(&all)?;
        let key = self.key.clone();
        in_transaction(&mut self.conn, |tx| seal_row(tx, &key, "dismissed", &json))
    }

    /// Remove the rows `gone` and write `put`, all or nothing.
    pub fn write(&mut self, gone: &[i64], put: &[(i64, Arc<Entry>)]) -> Result<(), MemoryError> {
        let sealed: Vec<_> = put
            .iter()
            .map(|(id, entry)| Ok((*id, seal_entry(&self.key, entry)?)))
            .collect::<Result<_, MemoryError>>()?;
        let write = |tx: &Transaction<'_>| {
            for id in gone {
                tx.execute("DELETE FROM entries WHERE id = ?1", [id])?;
            }
            for (id, (data, nonce)) in &sealed {
                tx.execute(
                    "INSERT OR REPLACE INTO entries (id, data, nonce) VALUES (?1, ?2, ?3)",
                    (id, data, nonce.as_slice()),
                )?;
            }
            Ok(())
        };
        if put.is_empty() {
            delete(&mut self.conn, write)
        } else {
            in_transaction(&mut self.conn, write)
        }
    }

    /// Whether corrections may go along as examples from now on.
    pub fn set_sends(&mut self, on: bool) -> Result<(), MemoryError> {
        let write = |tx: &Transaction<'_>| set(tx, "send", if on { "1" } else { "0" });
        if on {
            in_transaction(&mut self.conn, write)
        } else {
            delete(&mut self.conn, write)
        }
    }

    /// Keep what is stored, but don't open the file at the next start.
    pub fn turn_off(mut self) -> Result<usize, MemoryError> {
        switch(&mut self.conn, false)?;
        count(&self.conn)
    }

    /// Turn it off when it couldn't be opened, which needs no key: otherwise
    /// a lost keychain would be asked for at every start.
    pub fn turn_off_closed(path: &Path) -> Result<usize, MemoryError> {
        if !exists(path)? {
            return Ok(0);
        }
        let mut conn = connect(path)?;
        if version(&conn)? == 0 {
            return Ok(0);
        }
        switch(&mut conn, false)?;
        count(&conn)
    }

    /// Delete every entry. The key follows with [`Self::renew`]: the keychain
    /// may ask the user first, and what they wanted deleted must be gone by
    /// then, whatever they answer.
    pub fn delete_all(&mut self) -> Result<(), MemoryError> {
        wipe(&mut self.conn, true)
    }

    /// Change the key after [`Self::delete_all`]. A backup of the file can
    /// then only be read by somebody who also has a backup of the keychain.
    ///
    /// Without a new key the memory is off.
    pub fn renew(mut self) -> Result<Self, MemoryError> {
        delete_old_keys(&self.conn, self.keys.as_ref());
        let new = keys::create(self.keys.as_ref()).and_then(|new| {
            reached("new key");
            give_key(&mut self.conn, &new, self.keys.as_ref())?;
            Ok(new)
        });
        match new {
            Ok((_, key)) => Ok(Self { key, ..self }),
            Err(e) => {
                switch(&mut self.conn, false)?;
                Err(e)
            }
        }
    }

    /// [`Self::delete_all`] and the key, while the memory is off.
    pub fn delete_while_off(path: &Path, keys: &dyn KeyStore) -> Result<(), MemoryError> {
        if !exists(path)? {
            return Ok(());
        }
        let mut conn = connect(path)?;
        if version(&conn)? > 0 {
            wipe(&mut conn, false)?;
            delete_old_keys(&conn, keys);
        }
        Ok(())
    }
}

/// Delete everything and note the key as one to be deleted. The memory stays
/// `on` without a key, or it is off.
fn wipe(conn: &mut Connection, on: bool) -> Result<(), MemoryError> {
    let write = |tx: &Transaction<'_>| {
        let plain = Plain::read_rows(tx)?;
        let send = plain.send;
        let old = plain.old_ids.into_iter().chain(plain.id);
        tx.execute_batch("DELETE FROM entries; DELETE FROM sealed; DELETE FROM plain;")?;
        remember_old_keys(tx, old.collect())?;
        if on && send {
            set(tx, "send", "1")?;
        }
        set(tx, "remember", if on { "1" } else { "0" })
    };
    delete(conn, write)?;
    reached("deleted");
    // The rows are overwritten already. This only gives the space back.
    if let Err(e) = conn.execute_batch("VACUUM") {
        tracing::warn!(error = %e, "couldn't shrink the memory file");
    }
    reached("shrunk");
    Ok(())
}

/// Turn on a file without entries, with this id and key.
fn give_key(
    conn: &mut Connection,
    (id, key): &(String, Secret),
    keys: &dyn KeyStore,
) -> Result<(), MemoryError> {
    let write = |tx: &Transaction<'_>| {
        seal_row(tx, key, "check", CHECK)?;
        set(tx, "id", id)?;
        set(tx, "remember", "1")
    };
    in_transaction(conn, write).inspect_err(|_| forget(id, keys))?;
    reached("tables");
    Ok(())
}

/// Either way nothing is sent: whoever turns the memory on is told so, and
/// has to turn that on, too.
fn switch(conn: &mut Connection, on: bool) -> Result<(), MemoryError> {
    delete(conn, |tx| {
        set(tx, "send", "0")?;
        set(tx, "remember", if on { "1" } else { "0" })
    })
}

/// A key that no file has.
fn forget(id: &str, keys: &dyn KeyStore) {
    if keys.delete(id).is_err() {
        tracing::warn!("a memory key that nothing uses stays in the keychain");
    }
}

/// The ids of the keys of a file that can't be read, unless another clipt9n
/// has it or a later version wrote it.
fn old_ids(path: &Path) -> Result<Vec<String>, MemoryError> {
    match connect(path) {
        Ok(_) | Err(MemoryError::Unreadable) => {}
        Err(other) => return Err(other),
    }
    Ok(keys::ids_in(&std::fs::read(path).map_err(unusable)?))
}

/// Delete the keys of what was deleted. Those the keychain doesn't give up
/// now stay noted for the next time.
fn delete_old_keys(conn: &Connection, keys: &dyn KeyStore) {
    let old = Plain::read_rows(conn).unwrap_or_default().old_ids;
    if old.is_empty() {
        return;
    }
    let left: Vec<_> = old
        .iter()
        .filter(|id| keys.delete(id).is_err())
        .cloned()
        .collect();
    reached("old key");
    if !left.is_empty() {
        tracing::warn!("couldn't delete an old memory key; trying again at the next start");
    }
    if left.len() < old.len() {
        if let Err(e) = remember_old_keys(conn, left) {
            tracing::warn!(error = %e, "couldn't update the memory file");
        }
    }
}

fn remember_old_keys(conn: &Connection, ids: Vec<String>) -> rusqlite::Result<()> {
    if ids.is_empty() {
        conn.execute("DELETE FROM plain WHERE name = 'old_id'", [])
            .map(|_| ())
    } else {
        set(conn, "old_id", &ids.join(" "))
    }
}

impl Plain {
    fn read(conn: &Connection) -> Result<Self, MemoryError> {
        match version(conn)? {
            // Nothing was written yet: the app was stopped while the memory
            // was turned on.
            0 => Ok(Self::default()),
            _ => Self::read_rows(conn).map_err(damaged),
        }
    }

    fn read_rows(conn: &Connection) -> rusqlite::Result<Self> {
        let mut plain = Self::default();
        let mut rows = conn.prepare("SELECT name, value FROM plain")?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            let value: String = row.get(1)?;
            match row.get::<_, String>(0)?.as_str() {
                "remember" => plain.remember = value == "1",
                "send" => plain.send = value == "1",
                "id" => plain.id = Some(value),
                "old_id" => plain.old_ids = value.split(' ').map(String::from).collect(),
                _ => {}
            }
        }
        Ok(plain)
    }
}

/// An empty file that only the user can read. SQLite gives its journal the
/// same permissions, so it must have them before SQLite opens it.
fn make_file(path: &Path) -> Result<(), MemoryError> {
    let mut create = std::fs::OpenOptions::new();
    let file = create.create(true).append(true).open(path);
    drop(file.map_err(unusable)?);
    crate::platform::make_private(path).map_err(unusable)?;
    reached("file");
    Ok(())
}

fn make_tables(conn: &mut Connection) -> Result<(), MemoryError> {
    let write = |tx: &Transaction<'_>| {
        tx.pragma_update(None, "user_version", VERSION)?;
        tx.execute_batch(TABLES)
    };
    in_transaction(conn, write)?;
    reached("empty tables");
    Ok(())
}

/// Open the file and take the lock, before anything in it is read.
fn connect(path: &Path) -> Result<Connection, MemoryError> {
    connect_within(path, PATIENCE)
}

pub(super) fn connect_within(path: &Path, patience: Duration) -> Result<Connection, MemoryError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(failed)?;
    conn.busy_timeout(patience).map_err(failed)?;
    // The mode alone locks nothing. Set before the transaction, it would keep
    // even the shared lock of an attempt that failed: two that start at the
    // same time would block each other.
    conn.execute_batch("BEGIN EXCLUSIVE; PRAGMA locking_mode = EXCLUSIVE; COMMIT;")
        .map_err(failed)?;
    if version(&conn)? > VERSION {
        return Err(MemoryError::Newer);
    }
    // Deleted entries are overwritten, also in the journal: in exclusive mode
    // every other journal keeps the old pages.
    conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA journal_mode = TRUNCATE;")
        .map_err(failed)?;
    Ok(conn)
}

fn version(conn: &Connection) -> Result<i64, MemoryError> {
    let version = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(failed)?;
    if version == 0 {
        let tables: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
            .map_err(failed)?;
        if tables > 0 {
            // Some other database.
            return Err(MemoryError::Unreadable);
        }
    }
    Ok(version)
}

fn in_transaction(
    conn: &mut Connection,
    write: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<()>,
) -> Result<(), MemoryError> {
    let tx = conn.transaction().map_err(failed)?;
    write(&tx).map_err(failed)?;
    tx.commit().map_err(failed)
}

/// A change that must also work when the disk is full. It only overwrites
/// what is there, but the journal needs room: without that, it is kept in
/// memory this once. If the computer stops in that moment, the file can be
/// damaged.
fn delete(
    conn: &mut Connection,
    write: impl Fn(&Transaction<'_>) -> rusqlite::Result<()>,
) -> Result<(), MemoryError> {
    let done = in_transaction(conn, &write);
    if done != Err(MemoryError::Full) {
        return done;
    }
    tracing::warn!("the disk is full; changing the memory without a journal");
    conn.execute_batch("PRAGMA journal_mode = MEMORY")
        .map_err(failed)?;
    let done = in_transaction(conn, &write);
    conn.execute_batch("PRAGMA journal_mode = TRUNCATE")
        .map_err(failed)?;
    done
}

fn set(conn: &Connection, name: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO plain (name, value) VALUES (?1, ?2)",
        (name, value),
    )
    .map(|_| ())
}

/// Also those of a later version, which this one doesn't show: they are
/// stored all the same, and "Delete all" takes them along.
fn count(conn: &Connection) -> Result<usize, MemoryError> {
    if version(conn)? == 0 {
        return Ok(0);
    }
    conn.query_row("SELECT count(*) FROM entries", [], |row| {
        row.get::<_, i64>(0)
    })
    .map(|n| usize::try_from(n).unwrap_or_default())
    .map_err(damaged)
}

/// A row of `sealed`, if it is there and is of this key.
fn sealed_row(
    conn: &Connection,
    key: &Secret,
    name: &str,
) -> rusqlite::Result<Option<Zeroizing<Vec<u8>>>> {
    let row = conn
        .query_row(
            "SELECT data, nonce FROM sealed WHERE name = ?1",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(data, nonce)| unseal(key, data, nonce)))
}

fn seal_row(conn: &Connection, key: &Secret, name: &str, what: &[u8]) -> rusqlite::Result<()> {
    let (data, nonce) = crypto::encrypt(key, what)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    conn.execute(
        "INSERT OR REPLACE INTO sealed (name, data, nonce) VALUES (?1, ?2, ?3)",
        (name, data, nonce.as_slice()),
    )
    .map(|_| ())
}

type Sealed = (Vec<u8>, [u8; 12]);

fn seal_entry(key: &Secret, entry: &Entry) -> Result<Sealed, MemoryError> {
    crypto::encrypt(key, &padded_json(entry)?).map_err(|e| MemoryError::File(e.to_string()))
}

/// The length tells less about the text.
fn padded_json(what: &impl serde::Serialize) -> Result<Zeroizing<Vec<u8>>, MemoryError> {
    let json = serde_json::to_vec(what).map_err(|e| MemoryError::File(e.to_string()))?;
    let mut json = Zeroizing::new(json);
    let size = json.len().next_multiple_of(PADDING);
    json.resize(size, b' ');
    Ok(json)
}

fn unseal(key: &Secret, data: Vec<u8>, nonce: Vec<u8>) -> Option<Zeroizing<Vec<u8>>> {
    let nonce = nonce.try_into().ok()?;
    crypto::decrypt(key, &data, &nonce).ok()
}

fn exists(path: &Path) -> Result<bool, MemoryError> {
    path.try_exists().map_err(unusable)
}

fn remove(path: &Path) -> Result<(), MemoryError> {
    let mut journal = path.as_os_str().to_owned();
    journal.push("-journal");
    // The journal first: it would be taken for that of the new file.
    for file in [Path::new(&journal), path] {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(unusable(e)),
            _ => {}
        }
    }
    Ok(())
}

fn unusable(e: std::io::Error) -> MemoryError {
    MemoryError::File(e.to_string())
}

fn failed(e: rusqlite::Error) -> MemoryError {
    match e.sqlite_error_code() {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => MemoryError::InUse,
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => MemoryError::Unreadable,
        Some(ErrorCode::DiskFull) => MemoryError::Full,
        _ => MemoryError::File(e.to_string()),
    }
}

/// An error while reading what this app has written: a missing table or a
/// value of another type is damage too.
fn damaged(e: rusqlite::Error) -> MemoryError {
    match (e.sqlite_error_code(), failed(e)) {
        (None | Some(ErrorCode::Unknown), _) => MemoryError::Unreadable,
        (_, error) => error,
    }
}

/// Tests stop the process at these places.
#[cfg(not(test))]
fn reached(_step: &str) {}

#[cfg(test)]
use super::store_tests::reached;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::examples::corrected;
    use crate::memory::store_tests::Keys;

    fn store(folder: &Path) -> Store {
        let path = folder.join("memory.db");
        let mut store = Store::turn_on(&path, Keys::beside(&path)).unwrap().store;
        let entry = Arc::new(corrected("Ja.", "Yes."));
        store.write(&[], &[(1, entry)]).unwrap();
        store
    }

    #[test]
    fn a_full_disk_takes_nothing_new_and_gives_the_old_back() {
        let folder = tempfile::tempdir().unwrap();
        let mut store = store(folder.path());
        let pages: i64 = store
            .conn
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .unwrap();
        store
            .conn
            .execute_batch(&format!("PRAGMA max_page_count = {pages}"))
            .unwrap();
        let long = Arc::new(corrected(&"Ein Satz. ".repeat(4000), "Long."));
        assert_eq!(store.write(&[1], &[(2, long)]), Err(MemoryError::Full));
        let (left, _) = store.entries().unwrap();
        let left: Vec<_> = left.iter().map(|(id, _)| *id).collect();
        assert_eq!(left, [1], "all or nothing");
        store.write(&[1], &[]).unwrap();
        assert_eq!(count(&store.conn), Ok(0));
    }

    /// What the user deletes must go, also from a full disk.
    #[test]
    fn deleting_works_without_room_for_the_journal() {
        let folder = tempfile::tempdir().unwrap();
        let mut store = store(folder.path());
        let mode = |conn: &Connection| -> String {
            let mode = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0));
            mode.unwrap()
        };
        let modes = std::cell::RefCell::new(Vec::new());
        delete(&mut store.conn, |tx| {
            modes.borrow_mut().push(mode(tx));
            tx.execute("DELETE FROM entries", [])?;
            if modes.borrow().len() == 1 {
                let full = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL);
                return Err(rusqlite::Error::SqliteFailure(full, None));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(modes.into_inner(), ["truncate", "memory"]);
        assert_eq!(count(&store.conn), Ok(0));
        assert_eq!(mode(&store.conn), "truncate", "the next one has it again");
    }
}
