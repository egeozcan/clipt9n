use clipt9n::secrets::{KeychainSecrets, Secrets};
use zeroize::Zeroizing;

struct KeychainEntryCleanup {
    service: &'static str,
    account: String,
}

impl KeychainEntryCleanup {
    fn new(service: &'static str, account: &str) -> Self {
        Self {
            service,
            account: account.to_string(),
        }
    }
}

impl Drop for KeychainEntryCleanup {
    fn drop(&mut self) {
        if let Ok(entry) = keyring::Entry::new(self.service, &self.account) {
            let _ = entry.delete_credential();
        }
    }
}

#[test]
#[ignore = "requires an interactive OS keychain available to the test process"]
fn keychain_round_trip() {
    // Test binaries get an in-memory keychain unless they opt in.
    std::env::set_var(clipt9n::secrets::ALLOW_REAL_KEYCHAIN_ENV, "1");
    let account = format!("integration-{}", std::process::id());
    let secrets = KeychainSecrets::new("clipt9n-test", &account);
    assert!(
        secrets.keychain_available(),
        "OS keychain must be available"
    );

    secrets
        .set_api_key(Zeroizing::new("sk-test-keychain-roundtrip".to_string()))
        .unwrap();
    let _cleanup = KeychainEntryCleanup::new("clipt9n-test", &account);

    let key = secrets
        .get_api_key()
        .expect("keychain readback must succeed after a successful write");
    assert_eq!(&*key, "sk-test-keychain-roundtrip");
}

#[test]
#[ignore = "requires an interactive OS keychain available to the test process"]
fn the_keychain_keeps_the_key_of_a_memory_file() {
    use clipt9n::memory::{Event, KeyStore, Keychain, Memory, Notify, Opened};
    use std::sync::Arc;
    use std::time::Duration;

    std::env::set_var(clipt9n::secrets::ALLOW_REAL_KEYCHAIN_ENV, "1");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("memory.db");
    let wait = Duration::from_secs(60);
    let (tell, events) = std::sync::mpsc::channel();
    let keys = || -> Arc<dyn KeyStore> { Arc::new(Keychain) };
    let notify = || -> Notify {
        let tell = tell.clone();
        Box::new(move |event| drop(tell.send(event)))
    };

    let memory = Memory::turn_on(&path, keys(), 1, notify()).expect("a key is made");
    assert!(memory.close(wait));
    let opened = Memory::open(&path, keys(), 1, notify());
    let Ok(Opened::On(memory)) = opened else {
        panic!("the key was not found again");
    };
    // Leaves nothing in the keychain.
    memory.turn_off();
    assert_eq!(events.recv_timeout(wait), Ok(Event::Off { stored: 0 }));
    let id = |file: &[u8]| {
        let file = String::from_utf8_lossy(file).into_owned();
        let at = file.find("idx").expect("the id of the file") + 2;
        file[at..at + 33].to_string()
    };
    let id = id(&std::fs::read(&path).unwrap());
    assert!(Keychain.read(&id).unwrap().is_some());
    Memory::delete_while_off(&path, &Keychain).unwrap();
    assert!(Keychain.read(&id).unwrap().is_none());
}
