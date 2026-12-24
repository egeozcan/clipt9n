//! Telling the user's shortcuts from the keystrokes that clipt9n sends.
//!
//! The system reports both as the same event. A shortcut on the copy or
//! paste keys, or one that a modifier turns them into at the last moment,
//! would start an action nobody asked for, and send text to its provider.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};

/// How long after a keystroke its event may still come. On X11 it is only
/// looked for every 50 ms. On Windows and macOS it waits until the thread
/// that sent the keystroke gets back to its events; see [`count_from_the_end`].
const STILL_ON_ITS_WAY: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Keys {
    being_sent: bool,
    /// The last ones.
    sent: Option<Instant>,
}

const NONE_YET: Keys = Keys {
    being_sent: false,
    sent: None,
};

struct OwnKeys(Mutex<Keys>);

static OWN_KEYS: OwnKeys = OwnKeys(Mutex::new(NONE_YET));

impl OwnKeys {
    fn keys(&self) -> MutexGuard<'_, Keys> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Run `send`, which says when it has sent keys, if it has. If not, the
    /// event of an earlier keystroke may still be on its way.
    fn during<T>(
        &self,
        send: impl FnOnce() -> T,
        sent_at: impl FnOnce(&T) -> Option<Instant>,
    ) -> T {
        /// Ends it also if `send` panics.
        struct Sending<'a>(&'a OwnKeys);
        impl Drop for Sending<'_> {
            fn drop(&mut self) {
                self.0.keys().being_sent = false;
            }
        }
        self.keys().being_sent = true;
        let _sending = Sending(self);
        let result = send();
        if let Some(at) = sent_at(&result) {
            self.keys().sent = Some(at);
        }
        result
    }

    /// Run `work`. If it sends keys, their events may still come for the
    /// usual time after its end.
    fn count_from_the_end<T>(&self, work: impl FnOnce() -> T) -> T {
        let started = Instant::now();
        let result = work();
        let mut keys = self.keys();
        if keys.sent.is_some_and(|at| at >= started) {
            keys.sent = Some(Instant::now());
        }
        drop(keys);
        result
    }

    fn may_cause_an_event(&self, now: Instant) -> bool {
        let keys = *self.keys();
        let on_its_way = |at| now.saturating_duration_since(at) < STILL_ON_ITS_WAY;
        keys.being_sent || keys.sent.is_some_and(on_its_way)
    }
}

pub(super) fn during<T>(
    send: impl FnOnce() -> T,
    sent_at: impl FnOnce(&T) -> Option<Instant>,
) -> T {
    OWN_KEYS.during(send, sent_at)
}

/// For everything on the app's main thread that may send keys and then goes
/// on waiting, for a copy to arrive, for example. On Windows and macOS that
/// thread also reports the shortcuts, but only once it has nothing else to
/// do.
pub(super) fn count_from_the_end<T>(work: impl FnOnce() -> T) -> T {
    OWN_KEYS.count_from_the_end(work)
}

/// Whether `shortcut` (its id), which is reported now, may come from a
/// keystroke of clipt9n's own. To be asked when the event arrives, not when
/// it is handled: the app may be busy in between.
pub fn may_be_own_keystroke(shortcut: u32) -> bool {
    is_on_our_keys(shortcut) && OWN_KEYS.may_cause_an_event(Instant::now())
}

/// Whether a shortcut is on one of the keys that clipt9n presses, with
/// whatever modifiers: the user may press some at the last moment. All
/// others are the user's, however soon they come.
fn is_on_our_keys(shortcut: u32) -> bool {
    const MODIFIERS: [Modifiers; 4] = [
        Modifiers::SHIFT,
        Modifiers::CONTROL,
        Modifiers::ALT,
        Modifiers::META,
    ];
    (0..1 << MODIFIERS.len()).any(|set| {
        let chosen = (0..).zip(MODIFIERS).filter(|(bit, _)| set >> bit & 1 == 1);
        let modifiers = chosen.fold(Modifiers::empty(), |all, (_, modifier)| all | modifier);
        [Code::KeyC, Code::KeyV]
            .into_iter()
            .any(|key| HotKey::new(Some(modifiers), key).id() == shortcut)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_count_as_our_own_during_and_shortly_after_a_keystroke() {
        let keys = OwnKeys(Mutex::new(NONE_YET));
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
    fn the_time_starts_again_when_the_work_around_a_keystroke_ends() {
        const WORK: Duration = Duration::from_millis(20);
        let keys = OwnKeys(Mutex::new(NONE_YET));
        let sent = keys.count_from_the_end(|| {
            let sent = Instant::now();
            keys.during(|| (), |()| Some(sent));
            std::thread::sleep(WORK);
            sent
        });
        // The first moment at which the event can come.
        assert!(keys.may_cause_an_event(sent + STILL_ON_ITS_WAY));
        assert!(keys.keys().sent.unwrap() >= sent + WORK);

        // Work without a keystroke says nothing about an earlier one.
        keys.keys().sent = Some(sent);
        keys.count_from_the_end(|| ());
        assert_eq!(keys.keys().sent, Some(sent));
        *keys.keys() = NONE_YET;
        keys.count_from_the_end(|| ());
        assert!(!keys.may_cause_an_event(Instant::now()));
    }

    #[test]
    fn only_shortcuts_on_the_copy_and_paste_keys_can_be_ours() {
        let on = |modifiers, key| is_on_our_keys(HotKey::new(Some(modifiers), key).id());
        for modifiers in [
            Modifiers::CONTROL,
            Modifiers::META,
            Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT | Modifiers::META,
            Modifiers::empty(),
        ] {
            assert!(on(modifiers, Code::KeyC), "{modifiers:?}");
            assert!(on(modifiers, Code::KeyV), "{modifiers:?}");
            for key in [Code::KeyE, Code::KeyX, Code::Digit1, Code::F12] {
                assert!(!on(modifiers, key), "{modifiers:?} {key:?}");
            }
        }
    }

    #[test]
    fn nothing_sent_means_that_the_user_pressed_it() {
        let keys = OwnKeys(Mutex::new(NONE_YET));
        keys.during(|| (), |()| None);
        assert!(!keys.may_cause_an_event(Instant::now()));

        // Unless an earlier one is still on its way: a copy, then a paste
        // that isn't sent because a key is held.
        let sent = Instant::now();
        keys.during(|| (), |()| Some(sent));
        keys.during(|| (), |()| None);
        assert!(keys.may_cause_an_event(sent));
        assert!(!keys.may_cause_an_event(sent + STILL_ON_ITS_WAY));
    }

    #[test]
    fn a_panic_does_not_silence_all_shortcuts() {
        let keys = OwnKeys(Mutex::new(NONE_YET));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            keys.during(|| panic!("while sending"), |()| None)
        }));
        assert!(result.is_err());
        assert!(!keys.may_cause_an_event(Instant::now()));
    }
}
