//! Telling the user's shortcuts from the keystrokes that clipt9n sends.
//!
//! The system reports both as the same event. A shortcut on the copy or
//! paste keys, or one that a modifier turns them into at the last moment,
//! would start an action nobody asked for, and send text to its provider.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long after a keystroke its event may still come. On X11 it is only
/// looked for every 50 ms.
const STILL_ON_ITS_WAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keys {
    /// None, or long ago.
    Quiet,
    BeingSent,
    Sent(Instant),
}

struct OwnKeys(Mutex<Keys>);

static OWN_KEYS: OwnKeys = OwnKeys(Mutex::new(Keys::Quiet));

impl OwnKeys {
    fn set(&self, keys: Keys) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = keys;
    }

    /// Run `send`, which says when it has sent keys, if it has.
    fn during<T>(
        &self,
        send: impl FnOnce() -> T,
        sent_at: impl FnOnce(&T) -> Option<Instant>,
    ) -> T {
        /// Ends it also if `send` panics.
        struct Sending<'a>(&'a OwnKeys, Keys);
        impl Drop for Sending<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        self.set(Keys::BeingSent);
        let mut sending = Sending(self, Keys::Quiet);
        let result = send();
        sending.1 = sent_at(&result).map_or(Keys::Quiet, Keys::Sent);
        result
    }

    fn may_cause_an_event(&self, now: Instant) -> bool {
        match *self.0.lock().unwrap_or_else(PoisonError::into_inner) {
            Keys::Quiet => false,
            Keys::BeingSent => true,
            Keys::Sent(at) => now.saturating_duration_since(at) < STILL_ON_ITS_WAY,
        }
    }
}

pub(super) fn during<T>(
    send: impl FnOnce() -> T,
    sent_at: impl FnOnce(&T) -> Option<Instant>,
) -> T {
    OWN_KEYS.during(send, sent_at)
}

/// Whether a shortcut that is reported now may come from a keystroke of
/// clipt9n's own. To be asked when the event arrives, not when it is
/// handled: the app may be busy in between.
pub fn may_be_own_keystroke() -> bool {
    OWN_KEYS.may_cause_an_event(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_count_as_our_own_during_and_shortly_after_a_keystroke() {
        let keys = OwnKeys(Mutex::new(Keys::Quiet));
        let start = Instant::now();
        assert!(!keys.may_cause_an_event(start));
        keys.during(
            || assert!(keys.may_cause_an_event(start + Duration::from_secs(60))),
            |()| Some(start),
        );
        for (after, own) in [(0, true), (299, true), (300, false), (60_000, false)] {
            let now = start + Duration::from_millis(after);
            assert_eq!(keys.may_cause_an_event(now), own, "{after} ms");
        }
    }

    #[test]
    fn nothing_sent_means_that_the_user_pressed_it() {
        let keys = OwnKeys(Mutex::new(Keys::Sent(Instant::now())));
        keys.during(|| (), |()| None);
        assert!(!keys.may_cause_an_event(Instant::now()));
    }

    #[test]
    fn a_panic_does_not_silence_all_shortcuts() {
        let keys = OwnKeys(Mutex::new(Keys::Quiet));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            keys.during(|| panic!("while sending"), |()| None)
        }));
        assert!(result.is_err());
        assert!(!keys.may_cause_an_event(Instant::now()));
    }
}
