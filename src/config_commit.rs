//! Transactional configuration and credential commit flow.

use std::path::{Path, PathBuf};

use zeroize::Zeroizing;

use crate::app::atomic::{
    backup, backup_if_lossy, commit, read_with_baseline, CommitError, CommitOp, FileBaseline,
};
use crate::config::Config;
use crate::error::TranslateError;
use crate::platform::Platform;
use crate::secrets::Secrets;

#[derive(Debug)]
pub enum Credential {
    Keep,
    Store(Zeroizing<String>),
}

pub struct CommittedConfig {
    pub config: Config,
}

pub trait AtomicConfigStore {
    fn replace(&self, candidate: &Config) -> Result<(), TranslateError>;
}

pub trait CredentialStore {
    /// Opaque, zeroizing state sufficient to undo a completed credential
    /// write if the following config replacement fails.
    type Rollback;

    fn store(
        &self,
        candidate: &mut Config,
        credential: Credential,
    ) -> Result<Self::Rollback, TranslateError>;

    fn rollback(&self, rollback: Self::Rollback) -> Result<(), TranslateError>;
}

pub struct ConfigCommitter<F, S> {
    fs: F,
    credentials: S,
}

impl<F, S> ConfigCommitter<F, S>
where
    F: AtomicConfigStore,
    S: CredentialStore,
{
    pub fn new(fs: F, credentials: S) -> Self {
        Self { fs, credentials }
    }

    /// The file store, e.g. to read back the baseline it committed.
    pub fn store(&self) -> &F {
        &self.fs
    }

    pub fn commit(
        &self,
        mut candidate: Config,
        credential: Credential,
    ) -> Result<CommittedConfig, TranslateError> {
        candidate.validate_for_commit()?;
        let rollback = self.credentials.store(&mut candidate, credential)?;
        if let Err(validation_error) = candidate.validate_for_commit() {
            return match self.credentials.rollback(rollback) {
                Ok(()) => Err(validation_error),
                Err(rollback_error) => Err(TranslateError::Config(format!(
                    "credential-adjusted config validation failed ({validation_error}); restoring the previous credential also failed ({rollback_error})"
                ))),
            };
        }
        if let Err(commit_error) = self.fs.replace(&candidate) {
            return match self.credentials.rollback(rollback) {
                Ok(()) => Err(commit_error),
                Err(rollback_error) => Err(TranslateError::Config(format!(
                    "config replacement failed ({commit_error}); restoring the previous credential also failed ({rollback_error})"
                ))),
            };
        }
        Ok(CommittedConfig { config: candidate })
    }
}

/// Disk-backed config store. With a baseline (`guarded`) every write is an
/// `app::atomic::commit` that refuses to replace a file edited since the
/// baseline was captured; without one (`new`, CLI `persist`) it writes over
/// whatever is there.
#[derive(Debug)]
pub struct DiskAtomicConfig {
    path: PathBuf,
    baseline: Option<FileBaseline>,
    /// Baseline of the bytes this store last committed, for the editor's
    /// next save.
    committed: std::sync::Mutex<Option<FileBaseline>>,
}

impl DiskAtomicConfig {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            baseline: None,
            committed: std::sync::Mutex::new(None),
        }
    }

    /// Only replace the file while it still matches `baseline` — the bytes
    /// the editor loaded or last committed.
    pub fn guarded(path: impl Into<PathBuf>, baseline: FileBaseline) -> Self {
        Self {
            baseline: Some(baseline),
            ..Self::new(path)
        }
    }

    /// Baseline of the last successful write, if any.
    pub fn committed_baseline(&self) -> Option<FileBaseline> {
        *self.committed.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The file is written from parsed values, which drops comments; a
    /// file that isn't a valid config is dropped whole ("Replace with
    /// these settings"). Its exact bytes are kept first.
    fn keep_what_a_rewrite_drops(&self, bytes: &[u8]) -> Result<(), TranslateError> {
        let readable = std::str::from_utf8(bytes)
            .is_ok_and(|text| Config::from_toml_str(text, &self.path).is_ok());
        let kept = if readable {
            backup_if_lossy(&self.path, bytes)
        } else {
            backup(&self.path, bytes).map(Some)
        };
        kept.map(|_| ()).map_err(|e| {
            TranslateError::Config(format!(
                "nothing was saved: keeping a copy of {} failed ({e})",
                self.path.display()
            ))
        })
    }

    fn replace_with_platform<P: Platform + ?Sized>(
        &self,
        candidate: &Config,
        platform: &P,
    ) -> Result<(), TranslateError> {
        let contents = toml::to_string_pretty(candidate)
            .map_err(|e| TranslateError::Config(format!("serializing config: {e}")))?;
        let (previous, disk) = read_with_baseline(&self.path).map_err(|e| {
            TranslateError::Config(format!(
                "snapshotting existing config {}: {e}",
                self.path.display()
            ))
        })?;
        // Unguarded writes adopt whatever is there now as the baseline.
        let baseline = self.baseline.unwrap_or(disk);
        if !baseline.same_content(&disk) {
            return Err(TranslateError::FileConflict(
                self.path.display().to_string(),
            ));
        }
        if let Some(bytes) = previous.as_deref() {
            self.keep_what_a_rewrite_drops(bytes)?;
        }
        let committed = commit(
            &self.path,
            &baseline,
            CommitOp::Write(contents.as_bytes()),
            platform,
        )
        .map_err(|e| e.into_translate(&self.path, TranslateError::Config))?;
        if let Err(sync_error) = committed.dir_sync {
            let parent = self.path.parent().unwrap_or(&self.path).display();
            // Roll back through the same guarded commit, over the bytes just
            // written: if another program saved the file in the meantime,
            // its version stays and we only report.
            let restore = match previous.as_deref() {
                Some(bytes) => CommitOp::Write(bytes),
                None => CommitOp::Remove,
            };
            return match commit(&self.path, &committed.baseline, restore, platform) {
                Ok(_) => Err(TranslateError::Config(format!(
                    "syncing config directory {parent}: {sync_error}; previous config was restored"
                ))),
                Err(CommitError::Conflict { .. }) => Err(TranslateError::Config(format!(
                    "syncing config directory {parent}: {sync_error}; config.toml was changed by another program meanwhile, so it was left as is — check it before saving again"
                ))),
                Err(CommitError::Io(restore_error)) => Err(TranslateError::Config(format!(
                    "syncing config directory {parent}: {sync_error}; restoring the previous config also failed ({restore_error})"
                ))),
            };
        }
        *self.committed.lock().unwrap_or_else(|p| p.into_inner()) = Some(committed.baseline);
        Ok(())
    }
}

impl AtomicConfigStore for DiskAtomicConfig {
    fn replace(&self, candidate: &Config) -> Result<(), TranslateError> {
        self.replace_with_platform(candidate, &crate::platform::current())
    }
}

#[derive(Debug, Clone)]
pub struct SystemCredentialStore {
    config_dir: PathBuf,
    /// Name in the key file written when the keychain doesn't keep a key.
    /// `None`: the provider's, which is the main connection's.
    place: Option<String>,
}

impl SystemCredentialStore {
    pub fn new(config_dir: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: config_dir.into(),
            place: None,
        }
    }

    fn fallback_file(&self, provider: &str) -> PathBuf {
        let place = self.place.as_deref().unwrap_or(provider);
        crate::secrets::FileSecrets::keyfile_path(&self.config_dir, place)
    }

    /// Delete what the keychain account and the key file called `place`
    /// hold.
    fn forget(
        &self,
        service: &str,
        place: &str,
    ) -> Result<SystemCredentialRollback, TranslateError> {
        let entry = crate::secrets::KeychainSecrets::new(service, place);
        // Without a keychain nothing can be stored in it, or read from it.
        let reachable = crate::secrets::keychain_probe(service);
        let previous = if reachable {
            entry.snapshot_api_key()?
        } else {
            None
        };
        let had_key = previous.is_some();
        let file = if crate::platform::secure_file_storage_supported() {
            let path = crate::secrets::FileSecrets::keyfile_path(&self.config_dir, place);
            snapshot_secret_file(&path)?.map(|bytes| (path, Some(bytes)))
        } else {
            None
        };
        let path = file.as_ref().map(|(path, _)| path.clone());
        let rollback = if had_key {
            SystemCredentialRollbackState::Keychain {
                service: service.into(),
                account: place.into(),
                previous,
                fallback: file,
            }
        } else {
            match file {
                Some((path, previous)) => SystemCredentialRollbackState::File { path, previous },
                None => SystemCredentialRollbackState::None,
            }
        };
        let rollback = SystemCredentialRollback(rollback);
        let deleted = (|| {
            if had_key {
                entry.restore_api_key(None)?;
            }
            match path {
                Some(path) => restore_secret_file(&path, None),
                None => Ok(()),
            }
        })();
        match deleted {
            Ok(()) => Ok(rollback),
            Err(error) => Err(after_rollback(error, self.rollback(rollback))),
        }
    }
}

fn after_rollback(error: TranslateError, rollback: Result<(), TranslateError>) -> TranslateError {
    match rollback {
        Ok(()) => error,
        Err(rollback_error) => TranslateError::Config(format!(
            "{error}; restoring the previous credential also failed ({rollback_error})"
        )),
    }
}

/// What goes wrong in this test when an action's key is stored.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Fault {
    Refuse,
    Die,
}

#[cfg(test)]
thread_local! {
    pub(crate) static FAULT: std::cell::Cell<Option<Fault>> = const { std::cell::Cell::new(None) };
}

/// The key changes one save makes for the connections of actions
/// (`actions::credential_place`), so that they can be taken back when a
/// file can't be written.
pub struct ActionKeys {
    store: SystemCredentialStore,
    done: Vec<SystemCredentialRollback>,
}

impl ActionKeys {
    pub fn new(config_dir: impl Into<PathBuf>) -> Self {
        Self {
            store: SystemCredentialStore::new(config_dir),
            done: Vec::new(),
        }
    }

    /// Delete the stored key of provider type `kind`: it belongs to an
    /// address the type no longer has.
    pub fn forget(&mut self, service: &str, kind: &str) -> Result<(), TranslateError> {
        let place = crate::actions::credential_place(kind);
        let rollback = self.store.forget(service, &place)?;
        self.done.push(rollback);
        Ok(())
    }

    /// Store `key` for `connection`. If the keychain doesn't keep it, it
    /// goes to a key file and the connection says so afterwards.
    pub fn store(
        &mut self,
        connection: &mut crate::config::ProviderConfig,
        key: Zeroizing<String>,
    ) -> Result<(), TranslateError> {
        self.store.place = Some(crate::actions::credential_place(&connection.kind));
        let mut candidate = Config {
            provider: connection.clone(),
            ..Config::default()
        };
        #[cfg(test)]
        if FAULT.get() == Some(Fault::Refuse) {
            return Err(TranslateError::Internal("refused".into()));
        }
        let rollback = self.store.store(&mut candidate, Credential::Store(key))?;
        #[cfg(test)]
        assert_ne!(FAULT.get(), Some(Fault::Die), "killed after storing a key");
        self.done.push(rollback);
        *connection = candidate.provider;
        Ok(())
    }

    /// Put every key back, the last change first. All are tried.
    pub fn undo(self) -> Result<(), TranslateError> {
        let Self { store, done } = self;
        let mut result = Ok(());
        for rollback in done.into_iter().rev() {
            if let Err(error) = store.rollback(rollback) {
                result = Err(error);
            }
        }
        result
    }
}

enum SystemCredentialRollbackState {
    None,
    File {
        path: PathBuf,
        previous: Option<Zeroizing<Vec<u8>>>,
    },
    Keychain {
        service: String,
        account: String,
        previous: Option<Zeroizing<String>>,
        fallback: Option<(PathBuf, Option<Zeroizing<Vec<u8>>>)>,
    },
}

/// Opaque rollback snapshot for [`SystemCredentialStore`]. Secret material is
/// zeroized on drop and is never exposed through the public commit interface.
#[doc(hidden)]
pub struct SystemCredentialRollback(SystemCredentialRollbackState);

fn snapshot_secret_file(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, TranslateError> {
    match crate::platform::secure_read_file(path) {
        Ok(bytes) => Ok(Some(Zeroizing::new(bytes))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(TranslateError::Internal(format!(
            "secure credential snapshot {}: {error}",
            path.display()
        ))),
    }
}

fn restore_secret_file(
    path: &Path,
    previous: Option<Zeroizing<Vec<u8>>>,
) -> Result<(), TranslateError> {
    match previous {
        Some(bytes) => crate::platform::secure_atomic_write(path, &bytes).map_err(|error| {
            TranslateError::Internal(format!(
                "secure credential rollback write {}: {error}",
                path.display()
            ))
        }),
        None => match crate::platform::secure_read_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(TranslateError::Internal(format!(
                "secure credential rollback check {}: {error}",
                path.display()
            ))),
            Ok(mut bytes) => {
                zeroize::Zeroize::zeroize(&mut bytes);
                std::fs::remove_file(path).map_err(|error| {
                    TranslateError::Internal(format!(
                        "secure credential rollback remove {}: {error}",
                        path.display()
                    ))
                })?;
                if let Some(parent) = path.parent() {
                    crate::platform::current()
                        .sync_parent_directory(parent)
                        .map_err(|error| {
                            TranslateError::Internal(format!(
                                "syncing credential directory {} after rollback: {error}",
                                parent.display()
                            ))
                        })?;
                }
                Ok(())
            }
        },
    }
}

impl CredentialStore for SystemCredentialStore {
    type Rollback = SystemCredentialRollback;

    fn store(
        &self,
        candidate: &mut Config,
        credential: Credential,
    ) -> Result<Self::Rollback, TranslateError> {
        let Credential::Store(key) = credential else {
            return Ok(SystemCredentialRollback(
                SystemCredentialRollbackState::None,
            ));
        };
        match candidate.provider.api_key.source.as_str() {
            "keychain" => {
                let service = candidate.provider.api_key.service.clone();
                let account = candidate.provider.api_key.account.clone();
                let entry = crate::secrets::KeychainSecrets::new(&service, &account);
                let previous = entry.snapshot_api_key()?;
                let fallback = if crate::platform::secure_file_storage_supported() {
                    let path = self.fallback_file(&candidate.provider.kind);
                    let previous = snapshot_secret_file(&path)?;
                    Some((path, previous))
                } else {
                    None
                };
                let rollback = SystemCredentialRollback(
                    SystemCredentialRollbackState::Keychain {
                        service,
                        account,
                        previous,
                        fallback,
                    },
                );

                let write_result = (|| {
                    entry.set_api_key(key.clone())?;
                    let readback_ok = matches!(entry.get_api_key(), Ok(read) if *read == *key);
                    if !readback_ok {
                        if !crate::platform::secure_file_storage_supported() {
                            return Err(TranslateError::SetupWizard(
                                "keychain write did not persist and secure file fallback is unavailable on this platform".into(),
                            ));
                        }
                        let keyfile = self.fallback_file(&candidate.provider.kind);
                        crate::secrets::FileSecrets::new(keyfile.clone()).set_api_key(key)?;
                        candidate.provider.api_key.source = "file".into();
                        candidate.provider.api_key.path = keyfile.to_string_lossy().into_owned();
                        tracing::warn!(
                            path = %keyfile.display(),
                            "keychain write didn't persist; fell back to 0600 keyfile"
                        );
                    }
                    Ok(())
                })();
                if let Err(write_error) = write_result {
                    return match self.rollback(rollback) {
                        Ok(()) => Err(write_error),
                        Err(rollback_error) => Err(TranslateError::Config(format!(
                            "credential write failed ({write_error}); restoring the previous credential also failed ({rollback_error})"
                        ))),
                    };
                }
                Ok(rollback)
            }
            "file" => {
                let path = PathBuf::from(&candidate.provider.api_key.path);
                let previous = snapshot_secret_file(&path)?;
                crate::secrets::FileSecrets::new(path.clone()).set_api_key(key)?;
                Ok(SystemCredentialRollback(
                    SystemCredentialRollbackState::File { path, previous },
                ))
            }
            "env" | "prompt" => Err(TranslateError::Config(format!(
                "cannot save a typed API key to environment storage; set {} and clear the key field",
                candidate.provider.api_key.env_var
            ))),
            other => Err(TranslateError::Config(format!(
                "unsupported credential storage '{other}'"
            ))),
        }
    }

    fn rollback(&self, rollback: Self::Rollback) -> Result<(), TranslateError> {
        match rollback.0 {
            SystemCredentialRollbackState::None => Ok(()),
            SystemCredentialRollbackState::File { path, previous } => {
                restore_secret_file(&path, previous)
            }
            SystemCredentialRollbackState::Keychain {
                service,
                account,
                previous,
                fallback,
            } => {
                let entry = crate::secrets::KeychainSecrets::new(service, account);
                let keychain_result = entry.restore_api_key(previous);
                let fallback_result = match fallback {
                    Some((path, previous)) => restore_secret_file(&path, previous),
                    None => Ok(()),
                };
                match (keychain_result, fallback_result) {
                    (Ok(()), Ok(())) => Ok(()),
                    (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
                    (Err(keychain_error), Err(file_error)) => Err(TranslateError::Config(format!(
                        "keychain rollback failed ({keychain_error}); fallback-file rollback also failed ({file_error})"
                    ))),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use std::cell::Cell;
    use std::sync::{Arc, Mutex};
    use zeroize::Zeroizing;

    #[derive(Clone)]
    struct MemoryAtomicConfig {
        contents: Arc<Mutex<String>>,
        fail_replace: bool,
    }

    impl MemoryAtomicConfig {
        fn containing(contents: impl Into<String>) -> Self {
            Self {
                contents: Arc::new(Mutex::new(contents.into())),
                fail_replace: false,
            }
        }

        fn fail_rename(contents: impl Into<String>) -> Self {
            Self {
                contents: Arc::new(Mutex::new(contents.into())),
                fail_replace: true,
            }
        }

        fn contents(&self) -> String {
            self.contents.lock().unwrap().clone()
        }
    }

    impl AtomicConfigStore for MemoryAtomicConfig {
        fn replace(&self, candidate: &Config) -> Result<(), TranslateError> {
            if self.fail_replace {
                return Err(TranslateError::Config("rename denied".into()));
            }
            *self.contents.lock().unwrap() = toml::to_string_pretty(candidate).unwrap();
            Ok(())
        }
    }

    struct FailingCredentialStore;

    impl CredentialStore for FailingCredentialStore {
        type Rollback = ();

        fn store(
            &self,
            _candidate: &mut Config,
            _credential: Credential,
        ) -> Result<Self::Rollback, TranslateError> {
            Err(TranslateError::SetupWizard("denied".into()))
        }

        fn rollback(&self, _rollback: Self::Rollback) -> Result<(), TranslateError> {
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct MemoryCredentialStore {
        secret: Arc<Mutex<Option<Zeroizing<String>>>>,
        store_calls: Arc<Mutex<usize>>,
        rollback_calls: Arc<Mutex<usize>>,
    }

    impl MemoryCredentialStore {
        fn containing(value: Option<&str>) -> Self {
            Self {
                secret: Arc::new(Mutex::new(
                    value.map(|value| Zeroizing::new(value.to_string())),
                )),
                ..Default::default()
            }
        }

        fn value(&self) -> Option<String> {
            self.secret
                .lock()
                .unwrap()
                .as_ref()
                .map(|value| value.to_string())
        }
    }

    impl CredentialStore for MemoryCredentialStore {
        type Rollback = Option<Zeroizing<String>>;

        fn store(
            &self,
            _candidate: &mut Config,
            credential: Credential,
        ) -> Result<Self::Rollback, TranslateError> {
            let Credential::Store(key) = credential else {
                return Ok(self.secret.lock().unwrap().clone());
            };
            *self.store_calls.lock().unwrap() += 1;
            Ok(self.secret.lock().unwrap().replace(key))
        }

        fn rollback(&self, rollback: Self::Rollback) -> Result<(), TranslateError> {
            *self.rollback_calls.lock().unwrap() += 1;
            *self.secret.lock().unwrap() = rollback;
            Ok(())
        }
    }

    fn candidate() -> Config {
        let mut candidate = Config::default();
        candidate.provider.kind = "openai".into();
        candidate.provider.model = "gpt-6-luna".into();
        candidate
    }

    fn credential() -> Credential {
        Credential::Store(Zeroizing::new("sk-new".into()))
    }

    #[test]
    fn failed_secret_write_preserves_old_config_file() {
        let old_toml = "[provider]\ntype = \"anthropic\"\n";
        let fs = MemoryAtomicConfig::containing(old_toml);
        let result = ConfigCommitter::new(fs.clone(), FailingCredentialStore)
            .commit(candidate(), credential());
        assert!(result.is_err());
        assert_eq!(fs.contents(), old_toml);
    }

    #[test]
    fn failed_config_replace_restores_the_previous_credential() {
        let old_toml = "[provider]\ntype = \"anthropic\"\n";
        let fs = MemoryAtomicConfig::fail_rename(old_toml);
        let credentials = MemoryCredentialStore::containing(Some("sk-old"));
        let result =
            ConfigCommitter::new(fs.clone(), credentials.clone()).commit(candidate(), credential());
        assert!(result.is_err());
        assert_eq!(fs.contents(), old_toml);
        assert_eq!(credentials.value().as_deref(), Some("sk-old"));
        assert_eq!(*credentials.rollback_calls.lock().unwrap(), 1);
    }

    #[test]
    fn failed_config_replace_removes_a_newly_created_credential() {
        let old_toml = "[provider]\ntype = \"anthropic\"\n";
        let fs = MemoryAtomicConfig::fail_rename(old_toml);
        let credentials = MemoryCredentialStore::containing(None);

        let result =
            ConfigCommitter::new(fs, credentials.clone()).commit(candidate(), credential());

        assert!(result.is_err());
        assert_eq!(credentials.value(), None);
        assert_eq!(*credentials.rollback_calls.lock().unwrap(), 1);
    }

    #[derive(Default)]
    struct RecordingFilePlatform {
        parent_syncs: Cell<usize>,
        replacements: Cell<usize>,
        fail_sync: bool,
    }

    impl Platform for RecordingFilePlatform {
        fn replace_file(&self, source: &Path, destination: &Path) -> Result<(), std::io::Error> {
            self.replacements.set(self.replacements.get() + 1);
            std::fs::rename(source, destination)
        }

        fn sync_parent_directory(&self, _parent: &Path) -> Result<(), std::io::Error> {
            self.parent_syncs.set(self.parent_syncs.get() + 1);
            if self.fail_sync {
                Err(std::io::Error::other("injected directory sync failure"))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn disk_atomic_config_replaces_existing_config_file_and_syncs_parent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[provider]\ntype = \"anthropic\"\n").unwrap();
        let platform = RecordingFilePlatform::default();

        DiskAtomicConfig::new(&path)
            .replace_with_platform(&candidate(), &platform)
            .unwrap();

        let persisted = Config::load(&path).unwrap();
        assert_eq!(persisted.provider.kind, "openai");
        assert_eq!(persisted.provider.model, "gpt-6-luna");
        assert_eq!(platform.parent_syncs.get(), 1);
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "temporary file should be renamed, not left behind"
        );
    }

    const COMMENTED: &str = "# work account\n[provider]\ntype = \"anthropic\"\n";

    #[test]
    fn comments_are_kept_in_a_backup_before_the_rewrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, COMMENTED).unwrap();
        DiskAtomicConfig::new(&path).replace(&candidate()).unwrap();
        assert_eq!(Config::load(&path).unwrap().provider.kind, "openai");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml.bak")).unwrap(),
            COMMENTED
        );
        // The rewritten file has none: the next save adds no copy.
        DiskAtomicConfig::new(&path).replace(&candidate()).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// Valid TOML that isn't a valid config is replaced whole, so it is
    /// kept too, comments or not.
    #[test]
    fn a_file_that_is_not_a_config_is_kept_before_it_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let unknown = "[provider]\ntype = \"anthropic\"\nmodle = \"x\"\n";
        std::fs::write(&path, unknown).unwrap();
        DiskAtomicConfig::new(&path).replace(&candidate()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("config.toml.bak")).unwrap(),
            unknown
        );
    }

    #[test]
    fn a_backup_that_fails_stops_the_save() {
        let dir = tempfile::tempdir().unwrap();
        // A name so long that "<name>.bak" is refused by the filesystem.
        let path = dir.path().join(format!("{}.toml", "c".repeat(248)));
        std::fs::write(&path, COMMENTED).unwrap();
        let store = DiskAtomicConfig::new(&path);
        let error = store.replace(&candidate()).unwrap_err();
        assert!(error.to_string().contains("nothing was saved"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), COMMENTED);
        assert!(store.committed_baseline().is_none());
    }

    #[test]
    fn a_refused_save_leaves_no_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, COMMENTED).unwrap();
        let store = DiskAtomicConfig::guarded(&path, FileBaseline::absent());
        assert!(store.replace(&candidate()).is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn directory_sync_failure_restores_the_previous_visible_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let old_toml = "[provider]\ntype = \"anthropic\"\n";
        std::fs::write(&path, old_toml).unwrap();
        let platform = RecordingFilePlatform {
            fail_sync: true,
            ..Default::default()
        };

        let error = DiskAtomicConfig::new(&path)
            .replace_with_platform(&candidate(), &platform)
            .unwrap_err();

        assert!(error.to_string().contains("syncing config directory"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old_toml);
        assert_eq!(platform.replacements.get(), 2);
    }

    #[test]
    fn an_external_save_between_write_and_rollback_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[provider]\ntype = \"anthropic\"\n").unwrap();
        let theirs = "# saved by another editor\n";
        let hook_path = path.clone();
        let platform = crate::app::atomic::tests::HookPlatform {
            fail_sync: true,
            ..Default::default()
        };
        let fired = std::cell::Cell::new(false);
        *platform.on_sync.borrow_mut() = Some(Box::new(move || {
            if !fired.replace(true) {
                std::fs::write(&hook_path, theirs).unwrap();
            }
        }));

        let error = DiskAtomicConfig::new(&path)
            .replace_with_platform(&candidate(), &platform)
            .unwrap_err();

        assert!(error.to_string().contains("left as is"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), theirs);
    }

    #[test]
    fn a_guarded_store_refuses_a_file_edited_since_its_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[provider]\ntype = \"anthropic\"\n").unwrap();
        let (_, loaded) = crate::app::atomic::read_with_baseline(&path).unwrap();
        std::fs::write(&path, "[ui]\ndensity = \"compact\"\n").unwrap();

        let store = DiskAtomicConfig::guarded(&path, loaded);
        let error = store.replace(&candidate()).unwrap_err();

        assert!(
            matches!(error, TranslateError::FileConflict(_)),
            "{error:?}"
        );
        assert!(std::fs::read_to_string(&path).unwrap().contains("compact"));
        assert!(store.committed_baseline().is_none());
    }

    #[test]
    fn a_guarded_store_reports_the_baseline_it_committed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let store = DiskAtomicConfig::guarded(&path, crate::app::atomic::FileBaseline::absent());
        store.replace(&candidate()).unwrap();
        let committed = store.committed_baseline().unwrap();
        assert!(committed.matches_bytes(Some(&std::fs::read(&path).unwrap())));
    }

    #[test]
    fn system_file_store_restores_existing_secret_after_config_failure() {
        if !crate::platform::secure_file_storage_supported_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("api-key");
        crate::platform::secure_atomic_write(&key_path, b"sk-old").unwrap();
        let mut candidate = candidate();
        candidate.provider.api_key.source = "file".into();
        candidate.provider.api_key.path = key_path.to_string_lossy().into_owned();
        let fs = MemoryAtomicConfig::fail_rename("old config");

        let result = ConfigCommitter::new(fs, SystemCredentialStore::new(dir.path()))
            .commit(candidate, credential());

        assert!(result.is_err());
        assert_eq!(
            crate::platform::secure_read_file(&key_path).unwrap(),
            b"sk-old"
        );
    }

    #[test]
    fn system_file_store_removes_new_secret_after_config_failure() {
        if !crate::platform::secure_file_storage_supported_for_test() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let key_path = dir.path().join("api-key");
        let mut candidate = candidate();
        candidate.provider.api_key.source = "file".into();
        candidate.provider.api_key.path = key_path.to_string_lossy().into_owned();
        let fs = MemoryAtomicConfig::fail_rename("old config");

        let result = ConfigCommitter::new(fs, SystemCredentialStore::new(dir.path()))
            .commit(candidate, credential());

        assert!(result.is_err());
        assert!(!key_path.exists());
    }

    #[test]
    fn successful_commit_returns_the_persisted_candidate() {
        let fs = MemoryAtomicConfig::containing(String::new());
        let committed = ConfigCommitter::new(fs.clone(), MemoryCredentialStore::default())
            .commit(candidate(), credential())
            .unwrap();
        assert_eq!(committed.config.provider.kind, "openai");
        assert!(fs.contents().contains("type = \"openai\""));
    }

    /// When the keychain doesn't keep a key, the file it goes to instead is
    /// never the main connection's.
    #[test]
    fn the_fallback_file_belongs_to_the_connection() {
        let mut store = SystemCredentialStore::new("/config");
        let name = |store: &SystemCredentialStore| store.fallback_file("openai");
        assert_eq!(name(&store), Path::new("/config/api-key-openai"));
        store.place = Some(crate::actions::credential_place("openai"));
        assert_eq!(name(&store), Path::new("/config/api-key-openai-actions"));
    }

    #[test]
    fn action_keys_are_put_back_in_reverse_order() {
        let service = "clipt9n-action-keys";
        let entry = crate::secrets::KeychainSecrets::new(service, "openai-actions");
        entry.set_api_key(Zeroizing::new("sk-old".into())).unwrap();
        let mut connection = Config::default().provider;
        connection.kind = "openai".into();
        connection.api_key.source = "keychain".into();
        connection.api_key.service = service.into();
        connection.api_key.account = "openai-actions".into();

        let dir = tempfile::tempdir().unwrap();
        let mut keys = ActionKeys::new(dir.path());
        keys.forget(service, "openai").unwrap();
        assert!(entry.get_api_key().is_err());
        for key in ["sk-new", "sk-newer"] {
            let key = Zeroizing::new(key.to_string());
            keys.store(&mut connection, key).unwrap();
        }
        assert_eq!(*entry.get_api_key().unwrap(), "sk-newer");
        keys.undo().unwrap();
        assert_eq!(*entry.get_api_key().unwrap(), "sk-old");
    }
}
