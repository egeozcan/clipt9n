//! The key of a memory file. It is in the system's keychain and nowhere
//! else: if there is no keychain, there is no memory.

use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

use super::{KeyMark, MemoryError};
use crate::history::crypto::os_random;
use crate::secrets::KeyEntry;

pub type Secret = Zeroizing<[u8; 32]>;

const SERVICE: &str = "clipboard-translator";

/// Where the keys are. Each file has an id, so that two `--config` folders
/// never share a key.
pub trait KeyStore: Send + Sync {
    /// `None` if the keychain works but has no such key.
    fn read(&self, id: &str) -> Result<Option<Zeroizing<Vec<u8>>>, String>;
    fn write(&self, id: &str, key: &[u8]) -> Result<(), String>;
    /// It is fine if there is none.
    fn delete(&self, id: &str) -> Result<(), String>;
}

/// The system's keychain.
pub struct Keychain;

impl Keychain {
    fn entry(id: &str) -> Result<KeyEntry, String> {
        KeyEntry::new(SERVICE, &format!("memory-key-{id}")).map_err(|e| e.to_string())
    }
}

impl KeyStore for Keychain {
    fn read(&self, id: &str) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        match Self::entry(id)?.get_secret() {
            Ok(key) => Ok(Some(Zeroizing::new(key))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write(&self, id: &str, key: &[u8]) -> Result<(), String> {
        Self::entry(id)?.set_secret(key).map_err(|e| e.to_string())
    }

    fn delete(&self, id: &str) -> Result<(), String> {
        match Self::entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Make a key for a new file and return it with the file's id.
pub(super) fn create(keys: &dyn KeyStore) -> Result<(String, Secret), MemoryError> {
    let id = new_id();
    let mut key = Secret::new([0; 32]);
    os_random(key.as_mut());
    keys.write(&id, key.as_slice())
        .map_err(MemoryError::Keychain)?;
    // macOS accepts the write of an unsigned app and may not keep it.
    match keys.read(&id).map_err(MemoryError::Keychain)? {
        Some(kept) if kept.as_slice() == key.as_slice() => Ok((id, key)),
        _ => {
            let _ = keys.delete(&id);
            Err(MemoryError::Keychain("it didn't keep the key".into()))
        }
    }
}

/// The key of file `id`.
pub(super) fn load(keys: &dyn KeyStore, id: &str) -> Result<Secret, MemoryError> {
    let kept = keys.read(id).map_err(MemoryError::Keychain)?;
    let kept = kept.ok_or(MemoryError::Unreadable)?;
    let key: [u8; 32] = kept
        .as_slice()
        .try_into()
        .map_err(|_| MemoryError::Unreadable)?;
    Ok(Secret::new(key))
}

const ID_DIGITS: usize = 32;

/// An `x`, which is no hexadecimal digit, and 32 of them: [`ids_in`] finds
/// that in a file that SQLite can't read any more.
fn new_id() -> String {
    let mut random = [0; ID_DIGITS / 2];
    os_random(&mut random);
    let digits = random.iter().map(|byte| format!("{byte:02x}"));
    format!("x{}", digits.collect::<String>())
}

/// Every id that stands somewhere in `file`, so that their keys can be
/// deleted together with a file that is damaged.
pub(super) fn ids_in(file: &[u8]) -> Vec<String> {
    let is_id = |piece: &[u8]| {
        piece[0] == b'x'
            && piece[1..]
                .iter()
                .all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
    };
    let mut ids: Vec<_> = file
        .windows(ID_DIGITS + 1)
        .filter(|piece| is_id(piece))
        .map(|piece| String::from_utf8_lossy(piece).into_owned())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Tells `api_key` from other keys without storing anything it could be
/// guessed from: the salt is secret, and API keys are random, so the
/// smallest settings do.
pub(super) fn mark(secret: &Secret, api_key: &str) -> KeyMark {
    let mut mark = [0; 16];
    let made = Params::new(Params::MIN_M_COST, 1, 1, Some(mark.len()))
        .map(|params| Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
        .and_then(|argon| {
            argon.hash_password_into(api_key.as_bytes(), secret.as_slice(), &mut mark)
        });
    match made {
        Ok(()) => KeyMark::Known(mark),
        Err(_) => KeyMark::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keychain_keeps_one_key_for_each_file() {
        // Test binaries have a keychain of their own, in memory.
        let (a, key_a) = create(&Keychain).unwrap();
        let (b, key_b) = create(&Keychain).unwrap();
        assert_ne!(a, b);
        assert_ne!(key_a, key_b);
        assert_eq!(load(&Keychain, &a).unwrap(), key_a);

        Keychain.delete(&a).unwrap();
        Keychain.delete(&a).unwrap();
        assert_eq!(load(&Keychain, &a), Err(MemoryError::Unreadable));
        assert_eq!(load(&Keychain, &b).unwrap(), key_b);
    }

    #[test]
    fn a_key_the_keychain_did_not_keep_is_not_used() {
        struct Forgetful;
        impl KeyStore for Forgetful {
            fn read(&self, _: &str) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
                Ok(None)
            }
            fn write(&self, _: &str, _: &[u8]) -> Result<(), String> {
                Ok(())
            }
            fn delete(&self, _: &str) -> Result<(), String> {
                Ok(())
            }
        }
        let made = create(&Forgetful);
        assert!(matches!(made, Err(MemoryError::Keychain(_))));
    }

    #[test]
    fn an_id_is_found_between_other_bytes() {
        let (one, two) = (new_id(), new_id());
        // As SQLite writes it: name and value without anything between.
        let file = [
            b"\x00id",
            one.as_bytes(),
            b"dold_id",
            two.as_bytes(),
            b"x01",
        ]
        .concat();
        let mut expected = vec![one, two];
        expected.sort();
        assert_eq!(ids_in(&file), expected);
        assert!(ids_in(b"").is_empty());
    }

    #[test]
    fn a_mark_tells_keys_apart_and_depends_on_the_file() {
        let one = Secret::new([1; 32]);
        let marked = mark(&one, "sk-a");
        assert!(marked.same(&mark(&one, "sk-a")));
        assert!(!marked.same(&mark(&one, "sk-b")));
        assert!(!marked.same(&mark(&Secret::new([2; 32]), "sk-a")));
        assert!(
            mark(&one, "").same(&mark(&one, "")),
            "a service without a key"
        );
    }
}
