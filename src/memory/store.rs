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
use super::{Entry, MemoryError};
use crate::history::crypto;

/// Of the layout. A higher one was written by a later version.
const VERSION: i64 = 1;

/// How long to wait for a clipt9n that is just closing.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 3 });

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
        let conn = connect(path, false)?;
        let plain = Plain::read(&conn)?;
        delete_old_keys(&conn, keys.as_ref());
        match plain.id {
            Some(id) if plain.remember => {
                Self::load(conn, &id, keys).map(|loaded| Opened::On(Box::new(loaded)))
            }
            _ => Ok(Opened::Off {
                stored: count(&conn)?,
            }),
        }
    }

    /// Turn the memory on, with what is still stored.
    pub fn turn_on(path: &Path, keys: Arc<dyn KeyStore>) -> Result<Loaded, MemoryError> {
        if exists(path)? {
            let conn = connect(path, false)?;
            if let Some(id) = Plain::read(&conn)?.id {
                let loaded = Self::load(conn, &id, keys)?;
                let conn = &loaded.store.conn;
                set(conn, "remember", "1").map_err(failed)?;
                return Ok(loaded);
            }
        }
        // The key first: without one there is nothing to turn on, and there
        // must be no file then.
        let (id, key) = keys::create(keys.as_ref())?;
        reached("key");
        let made = Self::create(path, &id, &key, Arc::clone(&keys));
        if made.is_err() {
            let _ = keys.delete(&id);
        }
        made
    }

    /// Delete a file that can't be read any more, together with its key, and
    /// begin a new one.
    pub fn start_again(path: &Path, keys: Arc<dyn KeyStore>) -> Result<Loaded, MemoryError> {
        if !exists(path)? {
            return Self::turn_on(path, keys);
        }
        // Not while another clipt9n has it.
        match connect(path, false) {
            Ok(_) | Err(MemoryError::Unreadable) => {}
            Err(other) => return Err(other),
        }
        let (id, key) = keys::create(keys.as_ref())?;
        let old = std::fs::read(path).map_err(unusable)?;
        let mut left = keys::ids_in(&old);
        left.retain(|old| keys.delete(old).is_err());
        let made = remove(path).and_then(|()| Self::create(path, &id, &key, Arc::clone(&keys)));
        if made.is_err() {
            let _ = keys.delete(&id);
        }
        let made = made?;
        remember_old_keys(&made.store.conn, left).map_err(failed)?;
        Ok(made)
    }

    fn create(
        path: &Path,
        id: &str,
        key: &Secret,
        keys: Arc<dyn KeyStore>,
    ) -> Result<Loaded, MemoryError> {
        let mut conn = connect(path, true)?;
        // It is still empty. SQLite gives its journal the same permissions.
        crate::platform::make_private(path).map_err(unusable)?;
        reached("file");
        let write = |tx: &Transaction<'_>| {
            tx.execute_batch(&format!(
                "PRAGMA user_version = {VERSION};
                 CREATE TABLE IF NOT EXISTS plain
                     (name TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE IF NOT EXISTS sealed
                     (name TEXT PRIMARY KEY, data BLOB NOT NULL, nonce BLOB NOT NULL);
                 CREATE TABLE IF NOT EXISTS entries
                     (id INTEGER PRIMARY KEY AUTOINCREMENT, data BLOB NOT NULL, nonce BLOB NOT NULL);"
            ))?;
            begin(tx, id, key)
        };
        in_transaction(&mut conn, write)?;
        reached("tables");
        Self::load(conn, id, keys)
    }

    fn load(conn: Connection, id: &str, keys: Arc<dyn KeyStore>) -> Result<Loaded, MemoryError> {
        let key = keys::load(keys.as_ref(), id)?;
        let check = conn
            .query_row(
                "SELECT data, nonce FROM sealed WHERE name = 'check'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(damaged)?;
        let is_ours = check
            .and_then(|(data, nonce)| unseal(&key, data, nonce))
            .is_some_and(|check| check.as_slice() == CHECK);
        if !is_ours {
            return Err(MemoryError::Unreadable);
        }
        let mut store = Self { conn, key, keys };
        let (entries, broken) = store.entries().map_err(damaged)?;
        if !broken.is_empty() {
            // Nobody could see or delete them otherwise.
            tracing::warn!(rows = broken.len(), "removing unreadable memory entries");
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
        Ok(Loaded {
            store,
            entries,
            next_id,
        })
    }

    /// The entries, and the ids of those that can't be decrypted.
    fn entries(&self) -> rusqlite::Result<(Rows, Vec<i64>)> {
        let (mut entries, mut broken) = (Vec::new(), Vec::new());
        let mut rows = self.conn.prepare("SELECT id, data, nonce FROM entries")?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let entry = unseal(&self.key, row.get(1)?, row.get(2)?)
                .and_then(|json| serde_json::from_slice(&json).ok());
            match entry {
                Some(entry) => entries.push((id, entry)),
                None => broken.push(id),
            }
        }
        Ok((entries, broken))
    }

    pub fn secret(&self) -> &Secret {
        &self.key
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
        in_transaction(&mut self.conn, write)
    }

    /// Keep what is stored, but don't open the file at the next start.
    pub fn turn_off(self) -> Result<usize, MemoryError> {
        set(&self.conn, "remember", "0").map_err(failed)?;
        count(&self.conn)
    }

    /// Turn it off when it couldn't be opened, which needs no key: otherwise
    /// a lost keychain would be asked for at every start.
    pub fn turn_off_closed(path: &Path) -> Result<usize, MemoryError> {
        if !exists(path)? {
            return Ok(0);
        }
        let conn = connect(path, false)?;
        if version(&conn)? == 0 {
            return Ok(0);
        }
        set(&conn, "remember", "0").map_err(failed)?;
        count(&conn)
    }

    /// Delete every entry and the key. A backup of the file can then only be
    /// read by somebody who also has a backup of the keychain.
    ///
    /// `None` if the keychain gave no new key: everything is deleted all the
    /// same, and the memory is off.
    pub fn delete_all(mut self) -> Result<Option<Self>, MemoryError> {
        let new = keys::create(self.keys.as_ref());
        reached("new key");
        if let Err(e) = &new {
            tracing::warn!(error = %e, "turning the memory off, there is no new key");
        }
        let new = new.ok();
        if let Err(e) = wipe(&mut self.conn, new.as_ref()) {
            if let Some((id, _)) = new {
                let _ = self.keys.delete(&id);
            }
            return Err(e);
        }
        delete_old_keys(&self.conn, self.keys.as_ref());
        Ok(new.map(|(_, key)| Self { key, ..self }))
    }

    /// [`Self::delete_all`] while the memory is off.
    pub fn delete_while_off(path: &Path, keys: &dyn KeyStore) -> Result<(), MemoryError> {
        if !exists(path)? {
            return Ok(());
        }
        let mut conn = connect(path, false)?;
        if version(&conn)? > 0 {
            wipe(&mut conn, None)?;
            delete_old_keys(&conn, keys);
        }
        Ok(())
    }
}

/// Delete everything and note the key as one to be deleted. With a `new` id
/// and key the memory goes on, otherwise it is off.
fn wipe(conn: &mut Connection, new: Option<&(String, Secret)>) -> Result<(), MemoryError> {
    let write = |tx: &Transaction<'_>| {
        let plain = Plain::read_rows(tx)?;
        let old = plain.old_ids.into_iter().chain(plain.id);
        tx.execute_batch("DELETE FROM entries; DELETE FROM sealed; DELETE FROM plain;")?;
        remember_old_keys(tx, old.collect())?;
        match new {
            Some((id, key)) => begin(tx, id, key),
            None => set(tx, "remember", "0"),
        }
    };
    in_transaction(conn, write)?;
    reached("deleted");
    // The rows are overwritten already. This only gives the space back.
    if let Err(e) = conn.execute_batch("VACUUM") {
        tracing::warn!(error = %e, "couldn't shrink the memory file");
    }
    reached("shrunk");
    Ok(())
}

/// The rows every file that is on has.
fn begin(tx: &Transaction<'_>, id: &str, key: &Secret) -> rusqlite::Result<()> {
    let (data, nonce) = crypto::encrypt(key, CHECK)
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    tx.execute(
        "INSERT OR REPLACE INTO sealed (name, data, nonce) VALUES ('check', ?1, ?2)",
        (data, nonce.as_slice()),
    )?;
    set(tx, "id", id)?;
    set(tx, "remember", "1")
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
                "id" => plain.id = Some(value),
                "old_id" => plain.old_ids = value.split(' ').map(String::from).collect(),
                _ => {}
            }
        }
        Ok(plain)
    }
}

/// Open the file and take the lock, before anything in it is read.
fn connect(path: &Path, create: bool) -> Result<Connection, MemoryError> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let conn = Connection::open_with_flags(path, flags).map_err(failed)?;
    conn.busy_timeout(PATIENCE).map_err(failed)?;
    // The mode alone locks nothing, and after a read the others could still
    // read. A transaction that was allowed to write keeps them out.
    conn.execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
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

fn set(conn: &Connection, name: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO plain (name, value) VALUES (?1, ?2)",
        (name, value),
    )
    .map(|_| ())
}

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

type Sealed = (Vec<u8>, [u8; 12]);

fn seal_entry(key: &Secret, entry: &Entry) -> Result<Sealed, MemoryError> {
    let unusable = |e: &dyn std::fmt::Display| MemoryError::File(e.to_string());
    let mut json = Zeroizing::new(serde_json::to_vec(entry).map_err(|e| unusable(&e))?);
    let size = json.len().next_multiple_of(PADDING);
    json.resize(size, b' ');
    crypto::encrypt(key, &json).map_err(|e| unusable(&e))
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
