//! Guarded file commits, shared by every editor that writes its own file
//! (Settings and Setup via `config_commit`, Glossary, Templates).
//!
//! **No silent overwrite of external edits** (plan §5, B18/B20). Each
//! editor keeps a [`FileBaseline`] captured from the bytes it actually
//! *loaded or last committed* — not from the moment a window opened. Every
//! write and every delete goes through one serialized [`commit`] that
//! re-checks the baseline immediately before the rename/remove. On a
//! mismatch nothing is written and the caller gets
//! [`CommitError::Conflict`] with the disk version it saw, so a later
//! "Overwrite" can be limited to exactly that version.
//!
//! Residual risk, by design: an external write landing in the instant
//! between the re-check and the rename is not detected — the same window
//! every text editor has (plan §9 backlog). Closing it needs OS-level
//! locking that external editors don't honour anyway.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::error::TranslateError;
use crate::platform::Platform;

/// Content identity of a file as the app last saw it: a hash of the exact
/// bytes plus their length (absent file = no hash), and the mtime for
/// diagnostics. Equality of *content* is what decides conflicts — a
/// `touch` that changes only the mtime is not an edit worth refusing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileBaseline {
    bytes_hash: Option<u64>,
    len: u64,
    mtime: Option<SystemTime>,
}

impl Default for FileBaseline {
    fn default() -> Self {
        Self::absent()
    }
}

impl FileBaseline {
    /// Baseline of a file that doesn't exist.
    pub fn absent() -> Self {
        Self {
            bytes_hash: None,
            len: 0,
            mtime: None,
        }
    }

    /// Baseline of `bytes` (as loaded or as just written).
    pub fn of_bytes(bytes: &[u8], mtime: Option<SystemTime>) -> Self {
        Self {
            bytes_hash: Some(fnv1a(bytes)),
            len: bytes.len() as u64,
            mtime,
        }
    }

    pub fn exists(&self) -> bool {
        self.bytes_hash.is_some()
    }

    pub fn mtime(&self) -> Option<SystemTime> {
        self.mtime
    }

    /// Same bytes (or both absent). mtime is ignored on purpose.
    pub fn same_content(&self, other: &FileBaseline) -> bool {
        self.bytes_hash == other.bytes_hash && self.len == other.len
    }

    /// Whether `bytes` are the content this baseline describes.
    pub fn matches_bytes(&self, bytes: Option<&[u8]>) -> bool {
        match bytes {
            Some(b) => self.bytes_hash == Some(fnv1a(b)) && self.len == b.len() as u64,
            None => self.bytes_hash.is_none(),
        }
    }
}

/// 64-bit FNV-1a. Not cryptographic — it only has to tell "the file the
/// user loaded" from "a different file", where an adversary isn't racing
/// the user's own editor. Stable across runs and platforms.
pub(super) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Read `path` and its baseline together. A missing file is `(None,
/// absent)`, not an error.
pub fn read_with_baseline(path: &Path) -> std::io::Result<(Option<Vec<u8>>, FileBaseline)> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            let baseline = FileBaseline::of_bytes(&bytes, mtime);
            Ok((Some(bytes), baseline))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((None, FileBaseline::absent())),
        Err(e) => Err(e),
    }
}

/// The baseline of whatever is on disk right now.
pub fn current_baseline(path: &Path) -> std::io::Result<FileBaseline> {
    read_with_baseline(path).map(|(_, b)| b)
}

/// What [`commit`] does once the baseline re-check passes.
#[derive(Debug, Clone, Copy)]
pub enum CommitOp<'a> {
    Write(&'a [u8]),
    Remove,
}

#[derive(Debug)]
pub enum CommitError {
    /// Disk no longer matches the caller's baseline; nothing was written.
    /// `disk` is what is there now — the version a conflict banner shows
    /// and the only one an explicit Overwrite may replace.
    Conflict { disk: FileBaseline },
    /// I/O failure before anything became visible (temp file, rename,
    /// remove). Disk is unchanged.
    Io(String),
}

impl CommitError {
    /// Map into the caller's error domain. Conflicts always become
    /// [`TranslateError::FileConflict`] so every editor can recognise them.
    pub fn into_translate(self, path: &Path, wrap: fn(String) -> TranslateError) -> TranslateError {
        match self {
            CommitError::Conflict { .. } => {
                TranslateError::FileConflict(path.display().to_string())
            }
            CommitError::Io(m) => wrap(m),
        }
    }
}

/// A completed commit. The new content is visible; `dir_sync` reports
/// whether the directory entry was made durable (callers that promise
/// durability — the config — roll back on `Err`).
#[derive(Debug)]
pub struct Committed {
    pub baseline: FileBaseline,
    pub dir_sync: Result<(), std::io::Error>,
}

/// One commit at a time, process-wide: two editors (or an editor and a
/// rollback) must not interleave check-and-rename on the same file.
static COMMIT_LOCK: Mutex<()> = Mutex::new(());
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Write or remove `path`, but only while disk still matches `baseline`.
///
/// Write: stage a same-directory temp file (written + fsynced), re-check
/// the baseline, atomically replace, then sync the directory. Remove:
/// re-check, remove, sync. The re-check happens *after* the slow staging
/// so the unchecked window is as short as the filesystem allows.
pub fn commit<P: Platform + ?Sized>(
    path: &Path,
    baseline: &FileBaseline,
    op: CommitOp<'_>,
    platform: &P,
) -> Result<Committed, CommitError> {
    let _guard = COMMIT_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let parent = path
        .parent()
        .ok_or_else(|| CommitError::Io(format!("{} has no parent directory", path.display())))?;

    let check = || -> Result<(), CommitError> {
        let disk = current_baseline(path)
            .map_err(|e| CommitError::Io(format!("reading {}: {e}", path.display())))?;
        if disk.same_content(baseline) {
            Ok(())
        } else {
            Err(CommitError::Conflict { disk })
        }
    };

    match op {
        CommitOp::Write(bytes) => {
            std::fs::create_dir_all(parent)
                .map_err(|e| CommitError::Io(format!("creating {}: {e}", parent.display())))?;
            let temp_path = stage_temp(parent, path, bytes)?;
            let applied = (|| {
                check()?;
                platform.replace_file(&temp_path, path).map_err(|e| {
                    CommitError::Io(format!(
                        "replacing {} with {}: {e}",
                        path.display(),
                        temp_path.display()
                    ))
                })
            })();
            if let Err(e) = applied {
                let _ = std::fs::remove_file(&temp_path);
                return Err(e);
            }
            let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
            Ok(Committed {
                baseline: FileBaseline::of_bytes(bytes, mtime),
                dir_sync: platform.sync_parent_directory(parent),
            })
        }
        CommitOp::Remove => {
            check()?;
            match std::fs::remove_file(path) {
                Ok(()) => Ok(Committed {
                    baseline: FileBaseline::absent(),
                    dir_sync: platform.sync_parent_directory(parent),
                }),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Committed {
                    baseline: FileBaseline::absent(),
                    dir_sync: Ok(()),
                }),
                Err(e) => Err(CommitError::Io(format!("removing {}: {e}", path.display()))),
            }
        }
    }
}

/// Whether rewriting `disk` from parsed values would lose something a
/// person wrote: comments, or text that isn't TOML at all.
fn rewrite_loses_text(disk: &[u8]) -> bool {
    match std::str::from_utf8(disk) {
        Ok(text) => {
            crate::glossary::contains_comments(text) || text.parse::<toml::Table>().is_err()
        }
        Err(_) => true,
    }
}

/// Where [`backup`] keeps `disk`: `<file>.bak`, or `<file>.2.bak`, … when
/// that name holds something else. `true` means the copy is there already.
fn backup_slot(path: &Path, disk: &[u8]) -> std::io::Result<(PathBuf, bool)> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other(format!("{} has no file name", path.display())))?
        .to_string_lossy()
        .into_owned();
    for n in 1..=9_999u32 {
        let candidate = path.with_file_name(match n {
            1 => format!("{name}.bak"),
            n => format!("{name}.{n}.bak"),
        });
        match std::fs::symlink_metadata(&candidate) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((candidate, false)),
            Err(e) => return Err(e),
            Ok(meta) if meta.is_file() && std::fs::read(&candidate)? == disk => {
                return Ok((candidate, true));
            }
            Ok(_) => {}
        }
    }
    Err(std::io::Error::other(format!(
        "too many backups of {name}; remove some first"
    )))
}

/// The backup a rewrite of `path` (holding `disk`) will leave, for telling
/// the user beforehand. `None` when nothing would be lost.
pub fn planned_backup(path: &Path, disk: &[u8]) -> Option<PathBuf> {
    if !rewrite_loses_text(disk) {
        return None;
    }
    backup_slot(path, disk).ok().map(|(slot, _)| slot)
}

/// Keep the exact bytes of `path` next to it. Never replaces a backup that
/// holds something else; a copy that exists already is reused.
pub fn backup(path: &Path, disk: &[u8]) -> std::io::Result<PathBuf> {
    let (slot, exists) = backup_slot(path, disk)?;
    if exists {
        return Ok(slot);
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&slot)?;
    let written = file
        .write_all(disk)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&slot);
        return Err(e);
    }
    // Readable by the same people as the original.
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&slot, meta.permissions());
    }
    tracing::info!(path = %slot.display(), "kept a copy of the file before rewriting it");
    Ok(slot)
}

/// Before a rewrite that would drop comments or text that isn't TOML:
/// saves the exact bytes as `<file>.bak` (see [`backup`]). An error must
/// stop the save.
pub fn backup_if_lossy(path: &Path, disk: &[u8]) -> std::io::Result<Option<PathBuf>> {
    if rewrite_loses_text(disk) {
        backup(path, disk).map(Some)
    } else {
        Ok(None)
    }
}

fn stage_temp(parent: &Path, destination: &Path, bytes: &[u8]) -> Result<PathBuf, CommitError> {
    let file_name = destination
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("clipt9n-write");
    for _ in 0..32 {
        let seq = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(".{file_name}.{}.{seq}.tmp", std::process::id()));
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(CommitError::Io(format!(
                    "creating {}: {e}",
                    temp_path.display()
                )))
            }
        };
        let written = file
            .write_all(bytes)
            .and_then(|()| file.flush())
            .and_then(|()| file.sync_all());
        if let Err(e) = written {
            let _ = std::fs::remove_file(&temp_path);
            return Err(CommitError::Io(format!(
                "writing {}: {e}",
                temp_path.display()
            )));
        }
        return Ok(temp_path);
    }
    Err(CommitError::Io(
        "could not allocate a unique temporary file".into(),
    ))
}

/// `commit` against the real platform, mapped into the caller's error
/// domain. A directory-sync failure is logged, not fatal: for glossary and
/// template files the new bytes are already visible and valid.
pub(crate) fn commit_text(
    path: &Path,
    baseline: &FileBaseline,
    op: CommitOp<'_>,
    wrap: fn(String) -> TranslateError,
) -> Result<FileBaseline, TranslateError> {
    commit_text_with(path, baseline, op, wrap, &crate::platform::current())
}

pub(crate) fn commit_text_with<P: Platform + ?Sized>(
    path: &Path,
    baseline: &FileBaseline,
    op: CommitOp<'_>,
    wrap: fn(String) -> TranslateError,
    platform: &P,
) -> Result<FileBaseline, TranslateError> {
    let committed =
        commit(path, baseline, op, platform).map_err(|e| e.into_translate(path, wrap))?;
    if let Err(e) = committed.dir_sync {
        tracing::warn!(path = %path.display(), error = %e, "directory sync after commit failed");
    }
    Ok(committed.baseline)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    fn wrap(m: String) -> TranslateError {
        TranslateError::Internal(m)
    }

    type Hook<F> = RefCell<Option<Box<F>>>;

    /// Platform double: real renames, plus a hook that runs before every
    /// replace (to simulate an external save racing the commit).
    #[derive(Default)]
    pub(crate) struct HookPlatform {
        pub(crate) before_replace: Hook<dyn FnMut(usize)>,
        pub(crate) replaces: Cell<usize>,
        pub(crate) fail_sync: bool,
        pub(crate) on_sync: Hook<dyn FnMut()>,
    }

    impl Platform for HookPlatform {
        fn replace_file(&self, source: &Path, destination: &Path) -> Result<(), std::io::Error> {
            let n = self.replaces.get();
            self.replaces.set(n + 1);
            if let Some(hook) = self.before_replace.borrow_mut().as_mut() {
                hook(n);
            }
            std::fs::rename(source, destination)
        }

        fn sync_parent_directory(&self, _parent: &Path) -> Result<(), std::io::Error> {
            if let Some(hook) = self.on_sync.borrow_mut().as_mut() {
                hook();
            }
            if self.fail_sync {
                Err(std::io::Error::other("injected directory sync failure"))
            } else {
                Ok(())
            }
        }
    }

    fn no_temps_left(dir: &Path) -> bool {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .all(|e| !e.file_name().to_string_lossy().ends_with(".tmp"))
    }

    #[test]
    fn a_backup_keeps_the_exact_bytes_under_a_free_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let text = b"# mine\r\nkey = 1 \t\r\n";
        std::fs::write(&path, text).unwrap();
        assert_eq!(
            planned_backup(&path, text),
            Some(dir.path().join("config.toml.bak"))
        );

        let first = backup_if_lossy(&path, text).unwrap().unwrap();
        assert_eq!(first, dir.path().join("config.toml.bak"));
        assert_eq!(std::fs::read(&first).unwrap(), text);

        // The same bytes again: one copy is enough.
        assert_eq!(backup_if_lossy(&path, text).unwrap().unwrap(), first);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

        // Other bytes never replace an earlier copy.
        let second = backup_if_lossy(&path, b"# other\n").unwrap().unwrap();
        assert_eq!(second, dir.path().join("config.toml.2.bak"));
        assert_eq!(std::fs::read(&first).unwrap(), text);
        let third = backup_if_lossy(&path, b"# third\n").unwrap().unwrap();
        assert_eq!(third, dir.path().join("config.toml.3.bak"));
    }

    #[test]
    fn only_a_rewrite_that_drops_something_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for kept in [&b""[..], b"key = \"C# notes\"\n[table]\n"] {
            assert_eq!(backup_if_lossy(&path, kept).unwrap(), None);
            assert_eq!(planned_backup(&path, kept), None);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        // Text that isn't TOML, and bytes that aren't text.
        for lost in [&b"[broken"[..], b"key = \"caf\xe9\"\n"] {
            let copy = backup_if_lossy(&path, lost).unwrap().unwrap();
            assert_eq!(std::fs::read(copy).unwrap(), lost);
        }
    }

    #[test]
    fn writes_over_the_loaded_baseline_and_returns_the_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.txt");
        std::fs::write(&path, "old").unwrap();
        let (_, loaded) = read_with_baseline(&path).unwrap();
        let next = commit_text(&path, &loaded, CommitOp::Write(b"new"), wrap).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert!(next.matches_bytes(Some(b"new")));
        assert!(no_temps_left(dir.path()));
        // The returned baseline is good for the next save.
        commit_text(&path, &next, CommitOp::Write(b"newer"), wrap).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "newer");
    }

    #[test]
    fn creates_a_missing_file_and_parent_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/deeper/out.txt");
        commit_text(&path, &FileBaseline::absent(), CommitOp::Write(b"hi"), wrap).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hi");
    }

    #[test]
    fn an_external_edit_is_a_conflict_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.txt");
        std::fs::write(&path, "loaded").unwrap();
        let (_, loaded) = read_with_baseline(&path).unwrap();
        std::fs::write(&path, "theirs").unwrap();

        let err = commit(
            &path,
            &loaded,
            CommitOp::Write(b"mine"),
            &crate::platform::current(),
        )
        .unwrap_err();
        let CommitError::Conflict { disk } = err else {
            panic!("expected a conflict, got {err:?}");
        };
        assert!(disk.matches_bytes(Some(b"theirs")));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "theirs");
        assert!(no_temps_left(dir.path()));

        // Overwrite is allowed only over the version the banner showed.
        commit_text(&path, &disk, CommitOp::Write(b"mine"), wrap).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");
    }

    #[test]
    fn a_file_created_externally_conflicts_with_an_absent_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.txt");
        std::fs::write(&path, "theirs").unwrap();
        let err = commit_text(
            &path,
            &FileBaseline::absent(),
            CommitOp::Write(b"mine"),
            wrap,
        )
        .unwrap_err();
        assert!(matches!(err, TranslateError::FileConflict(_)), "{err:?}");
    }

    #[test]
    fn remove_rechecks_the_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.txt");
        std::fs::write(&path, "loaded").unwrap();
        let (_, loaded) = read_with_baseline(&path).unwrap();
        std::fs::write(&path, "edited").unwrap();
        assert!(commit_text(&path, &loaded, CommitOp::Remove, wrap).is_err());
        assert!(path.exists(), "an edited file must not be removed");

        let (_, now) = read_with_baseline(&path).unwrap();
        let after = commit_text(&path, &now, CommitOp::Remove, wrap).unwrap();
        assert!(!path.exists());
        assert!(!after.exists());
    }

    #[test]
    fn an_external_save_during_staging_is_caught_by_the_recheck() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.txt");
        std::fs::write(&path, "loaded").unwrap();
        let (_, loaded) = read_with_baseline(&path).unwrap();
        // The re-check runs after staging; an edit before it must win.
        // (The hook fires inside `replace_file`, i.e. after the check, so
        // emulate "during staging" by editing before the call instead.)
        std::fs::write(&path, "racing").unwrap();
        let platform = HookPlatform::default();
        assert!(commit(&path, &loaded, CommitOp::Write(b"mine"), &platform).is_err());
        assert_eq!(platform.replaces.get(), 0, "no rename after a failed check");
    }

    #[test]
    fn touch_without_a_content_change_is_not_a_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.txt");
        std::fs::write(&path, "same").unwrap();
        let (_, loaded) = read_with_baseline(&path).unwrap();
        std::fs::write(&path, "same").unwrap();
        commit_text(&path, &loaded, CommitOp::Write(b"next"), wrap).unwrap();
    }

    #[test]
    fn io_errors_use_the_callers_domain() {
        let path = Path::new("/");
        let err = commit_text(
            path,
            &FileBaseline::absent(),
            CommitOp::Write(b"x"),
            TranslateError::Template,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                TranslateError::Template(_) | TranslateError::FileConflict(_)
            ),
            "{err:?}"
        );
    }
}
