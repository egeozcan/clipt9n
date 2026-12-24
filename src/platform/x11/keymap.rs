//! Which keys type `Ctrl+C` and `Ctrl+V` in a keymap.
//!
//! A synthetic keystroke is a key, not a letter: the app reads it in the
//! active layout. A key that has "c" only in some other layout may be
//! "paste", "reload" or "close" in this one.

use super::super::Chord;

const CONTROL_L: u32 = 0xffe3;
const CONTROL_R: u32 = 0xffe4;
/// XKB knows four layouts at most.
const MAX_LAYOUTS: usize = 4;

/// The unshifted symbols of one key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Key {
    /// One per layout. A key may have fewer layouts than the keymap.
    pub(super) symbols: Vec<u32>,
    pub(super) beyond: Beyond,
}

/// The layout of its own that a key uses while a layout is active that it
/// doesn't have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Beyond {
    Wrap,
    Clamp,
    Redirect(usize),
}

impl Beyond {
    /// From the `groupInfo` byte of XKB.
    pub(super) fn from_group_info(info: u8) -> Self {
        match info & 0xc0 {
            0x40 => Self::Clamp,
            0x80 => Self::Redirect(usize::from((info & 0x30) >> 4)),
            _ => Self::Wrap,
        }
    }
}

impl Key {
    /// What the key types while `layout` is active.
    fn types(&self, layout: usize) -> Option<u32> {
        let count = self.symbols.len();
        let own = match self.beyond {
            _ if layout < count => layout,
            _ if count == 0 => return None,
            Beyond::Clamp => count - 1,
            Beyond::Redirect(to) if to < count => to,
            Beyond::Redirect(_) => 0,
            Beyond::Wrap => layout % count,
        };
        Some(self.symbols[own])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Keymap {
    /// Keycode of the first key.
    pub(super) first: u8,
    pub(super) keys: Vec<Key>,
}

impl Keymap {
    fn find(&self, matches: impl Fn(&Key) -> bool) -> Option<u8> {
        let index = self.keys.iter().position(matches)?;
        u8::try_from(usize::from(self.first) + index).ok()
    }

    fn typed_by(&self, code: u8, layout: usize) -> Option<u32> {
        let index = code.checked_sub(self.first)?;
        self.keys.get(usize::from(index))?.types(layout)
    }

    fn typing(&self, symbol: u32, layout: usize) -> Option<u8> {
        self.find(|key| key.types(layout) == Some(symbol))
    }
}

/// The keycodes of a keystroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Stroke {
    pub(super) control: u8,
    pub(super) letter: u8,
    /// The layout that has the letter, if the active one doesn't. It must
    /// be active while the keys are pressed.
    pub(super) switch_to: Option<u8>,
}

/// The keys for `chord`. `None` without a `Ctrl` key, because the letter
/// alone would be typed over the selection, or if the only key left for the
/// letter stands for another shortcut.
pub(super) fn stroke(keymap: &Keymap, active: usize, chord: Chord) -> Option<Stroke> {
    // Latin letters are their own keysyms. The usual positions are those
    // of a PC keyboard, where the user's own Ctrl+C is as well if no
    // layout has the letter at all.
    let (symbol, usual) = match chord {
        Chord::Copy => (u32::from(b'c'), 54),
        Chord::Paste => (u32::from(b'v'), 55),
    };
    let elsewhere = || {
        (0..MAX_LAYOUTS).find_map(|layout| {
            let letter = keymap.find(|key| key.symbols.get(layout) == Some(&symbol))?;
            Some((letter, Some(layout)))
        })
    };
    let (letter, switch_to) = keymap
        .typing(symbol, active)
        .map(|letter| (letter, None))
        .or_else(elsewhere)
        .or_else(|| {
            let typed = keymap.typed_by(usual, active);
            // Indic IPA: a Latin "m" there, but no "c" anywhere.
            let another = typed.is_some_and(|symbol| (0x21..0x7f).contains(&symbol));
            (!another).then_some((usual, None))
        })?;
    let layout = switch_to.unwrap_or(active);
    Some(Stroke {
        // The left one may switch layouts, or be some other key.
        control: keymap
            .typing(CONTROL_L, layout)
            .or_else(|| keymap.typing(CONTROL_R, layout))?,
        letter,
        switch_to: switch_to.map(|layout| layout as u8),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHIFT_L: u32 = 0xffe1;
    const CAPS_LOCK: u32 = 0xffe5;
    const ISO_NEXT_GROUP: u32 = 0xfe08;
    const CYRILLIC_ES: u32 = 0x6d3;
    const CYRILLIC_EM: u32 = 0x6cd;

    /// Keys 24 to 66 of a keyboard with these layouts, of which only the
    /// interesting ones have symbols: `(keycode, symbol per layout)`.
    fn keymap(keys: &[(u8, &[u32])]) -> Keymap {
        let mut all = vec![
            Key {
                symbols: vec![],
                beyond: Beyond::Wrap,
            };
            43
        ];
        for (code, symbols) in keys {
            all[usize::from(*code) - 24].symbols = symbols.to_vec();
        }
        Keymap {
            first: 24,
            keys: all,
        }
    }

    fn l(letter: char) -> u32 {
        u32::from(letter)
    }

    /// (letter key, Ctrl key, layout switched to) of copy and paste.
    fn both(keymap: &Keymap, active: usize) -> [(u8, u8, Option<u8>); 2] {
        [Chord::Copy, Chord::Paste].map(|chord| {
            let stroke = stroke(keymap, active, chord).expect("has a Ctrl key");
            (stroke.letter, stroke.control, stroke.switch_to)
        })
    }

    const CTRL: (u8, &[u32]) = (37, &[CONTROL_L]);

    #[test]
    fn the_letter_is_looked_up_in_the_active_layout_first() {
        // Turkish F has "v" where us has "c", and "c" on key 55.
        let us_tr = keymap(&[CTRL, (54, &[l('c'), l('v')]), (55, &[l('v'), l('c')])]);
        assert_eq!(both(&us_tr, 0), [(54, 37, None), (55, 37, None)]);
        assert_eq!(both(&us_tr, 1), [(55, 37, None), (54, 37, None)]);

        // Neo has "c" on key 27, which is "r" (reload) in German.
        let de_neo = keymap(&[
            CTRL,
            (25, &[l('w'), l('v')]),
            (27, &[l('r'), l('c')]),
            (54, &[l('c'), l('a')]),
            (55, &[l('v'), l('p')]),
        ]);
        assert_eq!(both(&de_neo, 0), [(54, 37, None), (55, 37, None)]);
        assert_eq!(both(&de_neo, 1), [(27, 37, None), (25, 37, None)]);
    }

    #[test]
    fn a_layout_without_the_letter_borrows_one_that_has_it() {
        let us_ru = keymap(&[
            CTRL,
            (54, &[l('c'), CYRILLIC_ES]),
            (55, &[l('v'), CYRILLIC_EM]),
        ]);
        assert_eq!(both(&us_ru, 0), [(54, 37, None), (55, 37, None)]);
        assert_eq!(both(&us_ru, 1), [(54, 37, Some(0)), (55, 37, Some(0))]);

        // Dvorak has "c" on key 31, and "j" and "k" on keys 54 and 55.
        let dvorak_ru = keymap(&[
            CTRL,
            (31, &[l('c'), 0x6db]),
            (54, &[l('j'), CYRILLIC_ES]),
            (55, &[l('k'), CYRILLIC_EM]),
            (60, &[l('v'), 0x6c0]),
        ]);
        assert_eq!(both(&dvorak_ru, 1), [(31, 37, Some(0)), (60, 37, Some(0))]);
        // The other way round, the borrowed layout isn't the first one.
        let ru_us = keymap(&[
            CTRL,
            (54, &[CYRILLIC_ES, l('c')]),
            (55, &[CYRILLIC_EM, l('v')]),
        ]);
        assert_eq!(both(&ru_us, 0), [(54, 37, Some(1)), (55, 37, Some(1))]);
    }

    #[test]
    fn without_the_letter_anywhere_its_usual_position_is_pressed() {
        let ru = keymap(&[CTRL, (54, &[CYRILLIC_ES]), (55, &[CYRILLIC_EM])]);
        assert_eq!(both(&ru, 0), [(54, 37, None), (55, 37, None)]);

        // Unless that is another shortcut there, as in Indic IPA.
        let iipa = keymap(&[CTRL, (54, &[l('m')]), (55, &[l('n')])]);
        assert_eq!(stroke(&iipa, 0, Chord::Copy), None);
        assert_eq!(stroke(&iipa, 0, Chord::Paste), None);
    }

    #[test]
    fn ctrl_is_found_by_its_symbol() {
        let swapped = keymap(&[
            (37, &[CAPS_LOCK]),
            (54, &[l('c')]),
            (55, &[l('v')]),
            (66, &[CONTROL_L]),
        ]);
        assert_eq!(both(&swapped, 0), [(54, 66, None), (55, 66, None)]);

        // Ctrl of the layout in use while the keys are pressed.
        let per_layout = keymap(&[
            (37, &[CONTROL_L, CAPS_LOCK]),
            (54, &[l('c'), CYRILLIC_ES]),
            (55, &[l('v'), CYRILLIC_EM]),
            (66, &[CAPS_LOCK, CONTROL_L]),
        ]);
        assert_eq!(both(&per_layout, 1), [(54, 37, Some(0)), (55, 37, Some(0))]);

        // The left one switches layouts (`grp:lctrl_toggle`).
        let right = keymap(&[
            (37, &[ISO_NEXT_GROUP]),
            (54, &[l('c')]),
            (55, &[l('v')]),
            (66, &[CONTROL_R]),
        ]);
        assert_eq!(both(&right, 0), [(54, 66, None), (55, 66, None)]);

        let none = keymap(&[(37, &[SHIFT_L]), (54, &[l('c')]), (55, &[l('v')])]);
        assert_eq!(stroke(&none, 0, Chord::Copy), None);
        assert_eq!(stroke(&none, 0, Chord::Paste), None);
    }

    #[test]
    fn a_key_with_fewer_layouts_follows_its_own_rule() {
        let key = |beyond| Key {
            symbols: vec![10, 20],
            beyond,
        };
        let typed = |beyond| [0, 1, 2, 3].map(|layout| key(beyond).types(layout).unwrap());
        assert_eq!(typed(Beyond::Wrap), [10, 20, 10, 20]);
        assert_eq!(typed(Beyond::Clamp), [10, 20, 20, 20]);
        assert_eq!(typed(Beyond::Redirect(1)), [10, 20, 20, 20]);
        assert_eq!(typed(Beyond::Redirect(3)), [10, 20, 10, 10]);

        assert_eq!(Beyond::from_group_info(0x02), Beyond::Wrap);
        assert_eq!(Beyond::from_group_info(0x42), Beyond::Clamp);
        assert_eq!(Beyond::from_group_info(0x92), Beyond::Redirect(1));
    }

    #[test]
    fn an_empty_keymap_sends_nothing() {
        let empty = Keymap {
            first: 8,
            keys: vec![],
        };
        assert_eq!(stroke(&empty, 0, Chord::Copy), None);
    }
}
