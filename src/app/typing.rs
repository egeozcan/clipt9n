//! Whether somebody is typing, maybe not for this window.
//!
//! Where a letter presses a button, a result can appear under the hands of
//! somebody who goes on writing. Those letters must not send or change
//! anything, and Enter must not copy a result whose warning nobody has read.

use std::time::{Duration, Instant};

use egui::{Event, Key};

use crate::ui::widgets::{is_key_press, is_writing};

/// A letter acts only this long after the last key.
const PAUSE: Duration = Duration::from_millis(500);
/// After a letter that did nothing: a word is being written, slowly maybe.
const PAUSE_IN_A_WORD: Duration = Duration::from_millis(1_500);

#[derive(Debug, Default)]
pub(super) struct Typing {
    /// Until then letters do nothing.
    until: Option<Instant>,
    /// Whether the first key of the last batch came after a pause. `None`:
    /// it had no key.
    after_pause: Option<bool>,
    /// A text field takes the letters: they do what they are for.
    in_field: bool,
    /// When the last key came that did nothing here.
    last_key: Option<Instant>,
    /// Whether the first key of the last batch came right behind another.
    goes_on: bool,
    /// A letter that has a button did nothing.
    held_back: bool,
    /// Nor did Enter.
    enter_held_back: bool,
    /// Nobody has seen the text yet that comes on screen next.
    another_text: bool,
    /// The user went to another version, and no other key was pressed since:
    /// [`SWITCH`] goes back at once.
    switched: bool,
}

/// The letter that switches between two versions of a text. Pressing it
/// twice changes nothing.
const SWITCH: Key = Key::B;

impl Typing {
    pub(super) fn new_batch(&mut self) {
        self.after_pause = None;
        self.goes_on = false;
    }

    /// What the user did, if it wasn't dropped.
    pub(super) fn event(&mut self, event: &Event, now: Instant) {
        if self.in_field {
            return;
        }
        let pause = match event {
            Event::Text(text) if text.contains(char::is_alphabetic) => PAUSE_IN_A_WORD,
            Event::Ime(_) if is_writing(event) => PAUSE_IN_A_WORD,
            _ if is_writing(event) => PAUSE,
            // A key to read with, but not yet: in a terminal, the arrow keys
            // often come right before Enter.
            _ if is_key_press(event) && self.until.is_some_and(|until| now < until) => {
                self.until = self.until.max(Some(now + PAUSE));
                self.last_key = Some(now);
                return;
            }
            _ => return,
        };
        if let Event::Key { key, .. } = event {
            self.switched &= *key == SWITCH;
        }
        let paused = self.switched || self.until.is_none_or(|until| now >= until);
        if self.after_pause.is_none() {
            self.after_pause = Some(paused);
            self.goes_on = self.last_key.is_some_and(|last| now < last + PAUSE);
        }
        self.last_key = Some(now);
        if paused {
            (self.held_back, self.enter_held_back) = (false, false);
        }
        self.until = self.until.max(Some(now + pause));
    }

    /// The window has the keyboard now. Whoever types on doesn't know yet.
    pub(super) fn focused(&mut self, now: Instant) {
        self.until = self.until.max(Some(now + PAUSE));
    }

    /// The window is going to show another text.
    pub(super) fn another_text(&mut self) {
        self.another_text = true;
    }

    /// The same, because the user went to another version.
    pub(super) fn switched(&mut self) {
        self.another_text();
        self.switched = true;
    }

    /// The window shows its text now. If it is another one, nothing that was
    /// typed until now was meant for it.
    pub(super) fn text_on_screen(&mut self, now: Instant) {
        if std::mem::take(&mut self.another_text) {
            self.focused(now);
            self.after_pause = self.after_pause.map(|_| false);
        }
    }

    /// What the user pressed did something: it was meant for this window.
    pub(super) fn acted(&mut self) {
        if self.after_pause.is_some() {
            (self.until, self.last_key) = (None, None);
            (self.held_back, self.enter_held_back) = (false, false);
        }
    }

    /// End of a pass: whether a text field has the focus.
    pub(super) fn set_in_field(&mut self, in_field: bool) {
        self.in_field = in_field;
        if in_field {
            self.last_key = None;
        }
    }

    /// The last key pressed the button that has the focus.
    pub(super) fn pressed_button(&mut self) {
        self.last_key = None;
    }

    /// Whether the first key of the last batch may do what it does here. If
    /// not, the window says so: see [`Self::held_back`].
    pub(super) fn lets_act(&mut self) -> bool {
        let acts = self.after_pause != Some(false);
        self.held_back |= !acts;
        acts
    }

    /// Whether the first key of the last batch belongs to what somebody
    /// types. Unlike [`Self::lets_act`], this doesn't ask how long the text
    /// has been on screen: who waited for it may press Enter at once.
    pub(super) fn goes_on(&self) -> bool {
        self.goes_on
    }

    /// Enter would have done something, but the user is typing.
    pub(super) fn hold_back_enter(&mut self) {
        (self.held_back, self.enter_held_back) = (true, true);
    }

    /// Whether [`Self::held_back`] is about Enter, too.
    pub(super) fn is_enter_held_back(&self) -> bool {
        self.enter_held_back
    }

    /// For how long letters still do nothing, if one was pressed that would
    /// have done something.
    pub(super) fn held_back(&self, now: Instant) -> Option<Duration> {
        let left = self.until?.checked_duration_since(now)?;
        (self.held_back && !left.is_zero()).then_some(left)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;

    struct Keyboard {
        typing: Typing,
        start: Instant,
    }

    impl Keyboard {
        fn new() -> Self {
            Self {
                typing: Typing::default(),
                start: Instant::now(),
            }
        }

        fn at(&self, ms: u64) -> Instant {
            self.start + Duration::from_millis(ms)
        }

        /// Whether a letter pressed then may act; `writes` is empty for a
        /// key without text.
        fn press(&mut self, ms: u64, key: Key, writes: &str) -> bool {
            let at = self.at(ms);
            self.typing.new_batch();
            let press = Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            };
            self.typing.event(&press, at);
            if !writes.is_empty() {
                self.typing.event(&Event::Text(writes.into()), at);
            }
            self.typing.lets_act()
        }
    }

    #[test]
    fn a_letter_acts_after_a_pause_only() {
        let mut keys = Keyboard::new();
        assert!(keys.press(0, Key::S, "s"), "nothing was typed before");
        // It did nothing, so a word is being written.
        assert!(!keys.press(120, Key::E, "e"));
        assert!(!keys.press(120 + 1_499, Key::E, "e"));
        assert!(keys.press(120 + 1_499 + 1_500, Key::E, "e"));

        // The space after the word doesn't shorten the wait.
        let mut keys = Keyboard::new();
        keys.press(0, Key::R, "r");
        keys.press(100, Key::Space, " ");
        assert!(!keys.press(1_499, Key::S, "s"));

        for key in [Key::Num1, Key::Backspace, Key::Enter, Key::Comma] {
            for (wait, acts) in [(499, false), (500, true)] {
                let mut keys = Keyboard::new();
                keys.press(0, key, "1");
                assert_eq!(keys.press(wait, Key::S, "s"), acts, "{key:?} {wait}");
            }
        }
    }

    /// Enter asks only this: a text that has just appeared doesn't matter.
    #[test]
    fn a_key_right_behind_another_goes_on() {
        let mut keys = Keyboard::new();
        keys.typing.another_text();
        keys.typing.text_on_screen(keys.at(0));
        keys.press(10, Key::Enter, "");
        assert!(!keys.typing.goes_on(), "the first key");
        for (ms, goes_on) in [(400, true), (899, true), (1_399, false), (1_800, true)] {
            keys.press(ms, Key::Enter, "");
            assert_eq!(keys.typing.goes_on(), goes_on, "{ms}");
        }
        // Not behind a key that did something, or one to read with.
        keys.typing.acted();
        keys.press(1_900, Key::ArrowDown, "");
        keys.press(1_950, Key::Enter, "");
        assert!(!keys.typing.goes_on());
        // But an arrow key in the middle of it is no reading.
        keys.press(2_300, Key::ArrowUp, "");
        keys.press(2_700, Key::Enter, "");
        assert!(keys.typing.goes_on());
        // A batch without a key goes on with nothing.
        keys.typing.new_batch();
        assert!(!keys.typing.goes_on());
        // What a button or a text field took was meant for it.
        keys.typing.pressed_button();
        keys.press(2_800, Key::Enter, "");
        assert!(!keys.typing.goes_on());
        keys.typing.set_in_field(true);
        keys.press(2_900, Key::X, "x");
        keys.typing.set_in_field(false);
        keys.press(3_000, Key::Enter, "");
        assert!(!keys.typing.goes_on());
    }

    #[test]
    fn what_acted_or_only_moved_does_not_count() {
        let mut keys = Keyboard::new();
        assert!(keys.press(0, Key::C, "c"));
        keys.typing.acted();
        assert!(keys.press(60, Key::S, "s"), "C and then S");

        let mut keys = Keyboard::new();
        for (ms, key) in [(0, Key::ArrowDown), (30, Key::PageDown), (60, Key::Tab)] {
            keys.press(ms, key, "");
        }
        assert!(keys.press(90, Key::S, "s"));

        // A click is no key: who typed before it may still be typing.
        let mut keys = Keyboard::new();
        keys.press(0, Key::A, "a");
        keys.typing.new_batch();
        keys.typing.acted();
        assert!(!keys.press(300, Key::S, "s"));
    }

    /// Only what one reads with here doesn't count. The others are more often
    /// pressed in a text that somebody writes elsewhere, some of them right
    /// before Enter.
    #[test]
    fn every_other_key_counts_as_writing() {
        let shift_arrow = Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        };
        let commit = Event::Ime(egui::ImeEvent::Commit("字".into()));
        for (event, pause) in [
            (Event::Copy, PAUSE),
            (Event::Cut, PAUSE),
            (Event::Paste("text".into()), PAUSE),
            (shift_arrow, PAUSE),
            (commit, PAUSE_IN_A_WORD),
        ] {
            let mut keys = Keyboard::new();
            keys.typing.new_batch();
            keys.typing.event(&event, keys.at(0));
            let pause = pause.as_millis() as u64;
            assert!(!keys.press(pause - 1, Key::Enter, ""), "{event:?}");
            let mut keys = Keyboard::new();
            keys.typing.event(&event, keys.at(0));
            assert!(keys.press(pause, Key::Enter, ""), "{event:?}");
        }
        for key in [Key::End, Key::Home, Key::ArrowLeft, Key::ArrowRight] {
            let mut keys = Keyboard::new();
            keys.press(0, key, "");
            assert!(!keys.press(499, Key::Enter, ""), "{key:?}");
        }
        // Shift alone writes nothing.
        let mut keys = Keyboard::new();
        keys.press(0, Key::ShiftLeft, "");
        assert!(keys.press(30, Key::S, "s"));
    }

    /// In a terminal, `↑` and Enter are one command.
    #[test]
    fn a_key_to_read_with_ends_no_pause() {
        let mut keys = Keyboard::new();
        keys.typing.focused(keys.at(0));
        keys.press(400, Key::ArrowUp, "");
        assert!(!keys.press(600, Key::Enter, ""));
        let mut keys = Keyboard::new();
        keys.typing.focused(keys.at(0));
        keys.press(600, Key::ArrowUp, "");
        assert!(keys.press(700, Key::Enter, ""));
    }

    #[test]
    fn letters_for_a_field_do_not_count() {
        let mut keys = Keyboard::new();
        keys.typing.set_in_field(true);
        keys.press(0, Key::A, "a");
        keys.typing.set_in_field(false);
        assert!(keys.press(40, Key::S, "s"));
    }

    /// Typed for another app, whose window lost the keyboard to this one.
    #[test]
    fn the_first_letters_after_the_focus_do_nothing() {
        let mut keys = Keyboard::new();
        keys.typing.focused(keys.at(0));
        assert!(!keys.press(80, Key::S, "s"));
        assert!(!keys.press(700, Key::E, "e"));
        let mut keys = Keyboard::new();
        keys.typing.focused(keys.at(0));
        assert!(keys.press(500, Key::S, "s"));
    }

    #[test]
    fn a_held_back_letter_is_told_until_letters_act_again() {
        let mut keys = Keyboard::new();
        keys.press(0, Key::A, "a");
        let left = |keys: &Keyboard, ms| keys.typing.held_back(keys.at(ms));
        assert_eq!(left(&keys, 10), None, "nothing was held back yet");
        assert!(!keys.press(100, Key::S, "s"));
        assert_eq!(left(&keys, 600), Some(Duration::from_millis(1_000)));
        assert_eq!(left(&keys, 1_600), None);
        assert!(keys.press(1_600, Key::S, "s"));
        keys.typing.acted();
        assert_eq!(left(&keys, 1_600), None);
    }
}
