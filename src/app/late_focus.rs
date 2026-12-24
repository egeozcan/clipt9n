//! Whether letters typed for the picker can have gone to another app.
//!
//! The system reports a shortcut at once, but gives the new window the
//! keyboard only after it is drawn, the first time after a fifth of a
//! second or more. What is typed in between is lost: of "re" the search
//! gets "e", and its first match may be another action, with another
//! provider. If it gets nothing at all, Enter would run the row that has
//! the focus.

use std::time::{Duration, Instant};

/// Faster than most people type after letting go of a shortcut. Openings
/// after the first take 50 to 120 ms (X11, without a GPU), few of them
/// longer. At 130 ms a letter was seen to be lost.
const PROMPT_FOCUS: Duration = Duration::from_millis(120);
/// A first key that comes later than this after the focus was pressed with
/// the window in sight.
const TYPED_BLIND: Duration = Duration::from_millis(250);

/// What is known about the shortcut that opened the window.
#[derive(Debug, Default)]
pub(super) struct LateFocus {
    /// Pressed, or let go if that was before the focus: until then letters
    /// go nowhere.
    shortcut: Option<Instant>,
    focus: Option<Instant>,
    letter: Option<Instant>,
}

impl LateFocus {
    pub(super) fn shortcut_pressed(&mut self, at: Instant) {
        *self = Self {
            shortcut: Some(at),
            ..Self::default()
        };
    }

    /// Nothing is typed while a shortcut is held, so nothing is lost if the
    /// window has the keyboard by then.
    pub(super) fn shortcut_released(&mut self, at: Instant) {
        let in_time = self.focus.is_some_and(|focus| focus <= at);
        self.shortcut = self
            .shortcut
            .filter(|_| !in_time)
            .map(|pressed| pressed.max(at));
    }

    pub(super) fn window_focused(&mut self, focused: bool, now: Instant) {
        if focused {
            self.focus.get_or_insert(now);
        } else if self.focus.is_some() {
            *self = Self::default();
        }
    }

    pub(super) fn typed(&mut self, now: Instant) {
        if self.focus.is_some() {
            self.letter.get_or_insert(now);
        }
    }

    /// Whether the letters that arrived may not be the first ones typed.
    pub(super) fn letters_may_be_missing(&self) -> bool {
        self.letter.is_some_and(|letter| self.typed_blind(letter))
    }

    /// Whether something pressed at this time may follow a key that was
    /// lost.
    pub(super) fn typed_blind(&self, at: Instant) -> bool {
        let (Some(shortcut), Some(focus)) = (self.shortcut, self.focus) else {
            return false;
        };
        focus.saturating_duration_since(shortcut) > PROMPT_FOCUS
            && at.saturating_duration_since(focus) < TYPED_BLIND
    }

    /// The user has seen what is selected, or starts again.
    pub(super) fn settled(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Milliseconds after the press: the release, the focus and the first
    /// letter that arrives.
    fn doubt(released: Option<u64>, focus: u64, letter: u64) -> bool {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut late = LateFocus::default();
        late.shortcut_pressed(at(0));
        let mut events = vec![(focus, 'f'), (letter, 'l')];
        events.extend(released.map(|ms| (ms, 'r')));
        events.sort_unstable();
        for (ms, what) in events {
            match what {
                'f' => late.window_focused(true, at(ms)),
                'l' => late.typed(at(ms)),
                _ => late.shortcut_released(at(ms)),
            }
        }
        late.letters_may_be_missing()
    }

    #[test]
    fn only_a_late_focus_loses_letters() {
        // The first opening: 170 to 280 ms after the shortcut was let go. A
        // letter 80 or 150 ms after it was lost, the next one arrives.
        for focus in [230, 260, 300, 340] {
            for letter in [focus, focus + 40, focus + 150, focus + 249] {
                assert!(doubt(Some(60), focus, letter), "{focus} {letter}");
            }
            // Typed with the window in sight.
            assert!(!doubt(Some(60), focus, focus + 250), "{focus}");
        }
        // Later openings: 48 to 120 ms.
        for focus in [108, 140, 180] {
            for letter in [focus, focus + 30, focus + 200] {
                assert!(!doubt(Some(60), focus, letter), "{focus} {letter}");
            }
        }
        // A slow later one, in which the first of two letters was lost.
        assert!(doubt(Some(60), 60 + 130, 60 + 130));
        // No report of a release: only the press is known.
        assert!(!doubt(None, 80, 90));
        assert!(doubt(None, 260, 300));
    }

    /// The window opens while the shortcut is held, and gets the keyboard
    /// when it is let go.
    #[test]
    fn a_held_shortcut_loses_no_letters() {
        for held in [300, 1_000, 3_000] {
            for focus in [held - 40, held, held + 48, held + 80] {
                for letter in [held + 81, held + 150] {
                    assert!(!doubt(Some(held), focus, letter), "{held} {focus}");
                }
            }
            // The report can come after the first letter.
            assert!(!doubt(Some(held + 50), held + 5, held + 30));
        }
    }

    #[test]
    fn each_opening_is_looked_at_on_its_own() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut late = LateFocus::default();
        // Not opened by a shortcut.
        late.window_focused(true, at(300));
        late.typed(at(310));
        assert!(!late.letters_may_be_missing());
        assert!(!late.typed_blind(at(310)));
        late.window_focused(false, at(400));

        // A window on its way up can lose the keyboard once more.
        late.shortcut_pressed(at(1_000));
        late.window_focused(false, at(1_050));
        late.window_focused(true, at(1_300));
        assert!(!late.letters_may_be_missing(), "none arrived");
        assert!(late.typed_blind(at(1_549)));
        assert!(!late.typed_blind(at(1_550)));
        late.typed(at(1_310));
        late.typed(at(2_000));
        assert!(late.letters_may_be_missing());

        // Dismissed, then opened from the tray.
        late.window_focused(false, at(2_100));
        late.window_focused(true, at(9_000));
        late.typed(at(9_010));
        assert!(!late.letters_may_be_missing());
    }
}
