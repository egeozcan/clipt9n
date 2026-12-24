//! Keyboard precedence and one-command-per-press (plan §5 "Keyboard
//! precedence", B14).
//!
//! Both pieces run in `eframe::App::raw_input_hook`, before egui sees
//! the frame's events:
//!
//! - [`KeyArming`] keeps its **own** set of physically-down keys from the
//!   raw events (egui's `keys_down` only sees what survives filtering).
//!   Whenever a command executes (`ClipApp::execute`), every commit key
//!   that is down is *disarmed*: its presses — native repeats included —
//!   are dropped until its release. So a held Enter can't pick a slot,
//!   then confirm the size dialog, then copy the review.
//! - [`route_keys`] hands window commands to the view that owns them
//!   (History today), removing those events so stock widgets never
//!   synthesize a click from them. Commands are queued with the view id
//!   that accepted them and dropped if the view changed before they ran.
//!
//! egui_kittest skips `raw_input_hook`; tests feed events through
//! [`KeyArming::filter`] / [`route_keys`] directly.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::{Event, ImeEvent, Key, Modifiers};

use crate::ui::history::{HistoryCommand, HistoryFocus};

/// Keys that can trigger a window command or a view change: activation
/// keys, Esc (cancel / back / close), picker digits and the delete keys.
/// Review's letters are [`is_command_letter`]s.
/// Tab and arrows only move focus or selection and keep repeating.
pub(crate) fn is_command_key(key: Key) -> bool {
    matches!(
        key,
        Key::Enter
            | Key::Space
            | Key::Escape
            | Key::Num1
            | Key::Num2
            | Key::Num3
            | Key::Num4
            | Key::Num5
            | Key::Num6
            | Key::Num7
            | Key::Num8
            | Key::Num9
            | Key::Delete
            | Key::Backspace
    )
}

/// The letters that press a button in Review. By what they write, not by
/// their place on the keyboard: on Dvorak, S is where O is on QWERTY.
fn is_command_letter(key: Key) -> bool {
    matches!(key, Key::B | Key::C | Key::E | Key::F | Key::S)
}

/// Whether the user does something with this, beyond moving the pointer.
pub(crate) fn is_press(event: &Event) -> bool {
    matches!(
        event,
        Event::Text(_)
            | Event::Key { pressed: true, .. }
            | Event::PointerButton { pressed: true, .. }
    )
}

/// Longest gap between two presses of a key that is still one held key's
/// auto-repeat stream. OS repeat intervals are ~30–80 ms (the initial
/// delay up to ~250–500 ms on the slowest common settings is covered by
/// the press that started it), so a longer silence means the key went
/// up somewhere we couldn't see.
pub(crate) const REPEAT_GAP: Duration = Duration::from_millis(500);

/// The longest time a system waits before a held key starts to repeat: up
/// to 660 ms on X11, 1 s on Windows and 1.8 s on macOS. A letter pressed
/// again after a longer silence was released in between: an input method can
/// keep a release for itself, and the letter must not stay dead because of
/// that.
const REPEAT_DELAY: Duration = Duration::from_secs(2);

/// A key's identity for arming: the physical key when the platform
/// reports one (Shift+1 is logical `!` but physical `1`, and a release
/// after Shift went up is logical `1` — the physical key is the same on
/// press and release), else the logical key.
pub(crate) fn key_id(key: Key, physical_key: Option<Key>) -> Key {
    physical_key.unwrap_or(key)
}

/// Tells egui about a release that the system didn't report. Without it,
/// egui takes the next press for a repeat.
fn release(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

/// Per-key arming state, maintained from raw events.
#[derive(Debug, Default)]
pub(crate) struct KeyArming {
    /// Keys physically down, per the raw events (before any filtering),
    /// by [`key_id`].
    down: HashMap<Key, Down>,
    /// Keys whose presses are dropped until their release.
    disarmed: HashSet<Key>,
    /// Keys `down` still lists across a window focus boundary. egui keeps
    /// no key down across one (it clears `keys_down` on focus loss and
    /// egui-winit drops winit's synthetic focus-gain presses), and a
    /// release made while another app had focus never reaches us.
    /// egui-winit 0.38 also reports native auto-repeats as
    /// `repeat: false`, so a press alone can't say "still held". Timing
    /// does: a key held through the boundary keeps auto-repeating, every
    /// press within [`REPEAT_GAP`] of the previous one (or of the
    /// boundary); it stays suppressed. A press after a longer silence is
    /// a new press whose release was missed — it is re-armed and acts. An
    /// observed release settles it either way.
    unconfirmed: HashSet<Key>,
    /// IME preedit is non-empty (tracked from `Preedit`/`Commit`; native
    /// forwarding doesn't send `Enabled`/`Disabled`, so a cancelled
    /// composition may never clear it — [`Self::sync_ime_owner`] does).
    preedit: bool,
    /// The text field that held focus while composing. Composition
    /// belongs to it: when focus leaves it, the window blurs or the view
    /// changes, the latch is dropped.
    preedit_owner: Option<egui::Id>,
    /// The pass number in which a command last executed, for the
    /// same-frame dedupe.
    executed_in_pass: Option<u64>,
    /// The shortcut that opened the window: held a moment too long, its
    /// letter would type ([`Self::mute_letter`]).
    muted: Option<Muted>,
    /// Whether letters typed right after a shortcut can be missing.
    pub(super) late_focus: super::late_focus::LateFocus,
    /// Whether a letter may press its button.
    pub(super) typing: super::typing::Typing,
    /// A control (button, checkbox, row — not a text field) held focus at
    /// the end of the last pass: Enter/Space activate it.
    control_focused: bool,
    /// The app's tests render whole frames, which a busy machine can
    /// stretch past [`REPEAT_GAP`]. Their batches arrive on this clock.
    #[cfg(test)]
    test_clock: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
struct Down {
    /// When its last press — or the last focus boundary — was seen.
    seen: Instant,
    /// What it means on this keyboard layout.
    key: Key,
}

impl Down {
    fn is_letter(&self) -> bool {
        is_command_letter(self.key)
    }
}

/// The letter of a shortcut that may still be held.
#[derive(Debug, Clone, Copy)]
struct Muted {
    letter: Key,
    /// When it was last known to be down.
    seen: Instant,
    /// The window has seen it repeat, so it will see the release as well.
    repeats: bool,
}

impl Muted {
    fn is(&self, key: Key, physical_key: Option<Key>) -> bool {
        key == self.letter || physical_key == Some(self.letter)
    }
}

impl KeyArming {
    /// Whether IME preedit is non-empty after the last filtered batch.
    pub(crate) fn ime_preedit(&self) -> bool {
        self.preedit
    }

    /// Forget any composition (window hidden or blurred).
    pub(crate) fn reset_ime(&mut self) {
        self.preedit = false;
        self.preedit_owner = None;
    }

    /// End of a UI pass: keep the preedit latch only while the field it
    /// started in still has focus, in the same view, in a focused window.
    /// A composition cancelled without a commit or an empty preedit (e.g.
    /// Windows' `Ime::Disabled`, which egui-winit doesn't forward) would
    /// otherwise keep swallowing Enter and arrows everywhere.
    pub(crate) fn sync_ime_owner(
        &mut self,
        focused: Option<egui::Id>,
        window_focused: bool,
        view_changed: bool,
    ) {
        if !self.preedit {
            self.preedit_owner = None;
            return;
        }
        let moved = self
            .preedit_owner
            .is_some_and(|owner| Some(owner) != focused);
        if view_changed || !window_focused || focused.is_none() || moved {
            self.reset_ime();
        } else {
            self.preedit_owner = focused;
        }
    }

    /// End of a UI pass: whether keyboard focus sits on a control rather
    /// than in a text field.
    pub(crate) fn set_control_focused(&mut self, focused: bool) {
        self.control_focused = focused;
    }

    /// A shortcut opened the window: presses of its letter, by meaning or
    /// by place on the keyboard, don't reach it until the key was released
    /// ([`Self::release_letter`] if the window can't see that) or was silent
    /// for longer than [`REPEAT_GAP`].
    pub(crate) fn mute_letter(&mut self, letter: Key) {
        let now = self.now();
        self.mute_letter_at(letter, now);
    }

    fn mute_letter_at(&mut self, letter: Key, now: Instant) {
        self.muted = Some(Muted {
            letter,
            seen: now,
            repeats: false,
        });
    }

    /// The system says that the shortcut with this letter was released: the
    /// next press is typed. Not when its repeats already came to the
    /// window: the last of them may still be on their way, and the release
    /// follows them.
    pub(crate) fn release_letter(&mut self, letter: Key) {
        self.muted
            .take_if(|muted| muted.letter == letter && !muted.repeats);
    }

    /// Whether this press is the muted letter still held.
    fn still_muted(&mut self, key: Key, physical_key: Option<Key>, now: Instant) -> bool {
        let Some(muted) = self.muted.filter(|muted| muted.is(key, physical_key)) else {
            return false;
        };
        let held = now.saturating_duration_since(muted.seen) <= REPEAT_GAP;
        self.muted = held.then_some(Muted {
            seen: now,
            repeats: true,
            ..muted
        });
        held
    }

    #[cfg(test)]
    pub(crate) fn is_disarmed(&self, key: Key) -> bool {
        self.disarmed.contains(&key)
    }

    /// A command executed: disarm every command key that's down now.
    /// Returns `false` if a command already executed in `pass` — the
    /// first command of a frame wins and the caller drops this one.
    pub(crate) fn execute(&mut self, pass: u64) -> bool {
        let first = self.spend_keys(pass);
        if first {
            self.typing.acted();
        }
        first
    }

    /// [`Self::execute`] when it wasn't the user who did something: the keys
    /// that are down were meant for what is gone.
    pub(crate) fn spend_keys(&mut self, pass: u64) -> bool {
        if self.executed_in_pass == Some(pass) {
            return false;
        }
        self.executed_in_pass = Some(pass);
        self.disarmed.extend(
            self.down
                .iter()
                .filter(|(id, down)| is_command_key(**id) || down.is_letter())
                .map(|(id, _)| *id),
        );
        true
    }

    /// Filter one raw batch in place.
    ///
    /// 1. The down set is updated from every key event first.
    /// 2. Presses of a disarmed key are dropped (native repeats are
    ///    presses without a release, so they're covered too).
    /// 3. An IME `Commit` in the batch means its Enter accepted a
    ///    candidate: every Enter press in the batch (either order) is
    ///    dropped and Enter is disarmed through its release.
    /// 4. While preedit is non-empty, Enter and arrows belong to the IME —
    ///    when the batch carries an IME event. One arriving on its own
    ///    proves the composition is over (cancelled without an event), so
    ///    the latch expires and the key acts.
    /// 5. An ambiguous batch — a focus change (Tab, pointer press) plus
    ///    Enter/Space — drops the Enter/Space and disarms it, so holding
    ///    it can't activate the newly focused control on repeat.
    /// 6. A dropped press takes the text it wrote with it: egui-winit puts
    ///    that right behind the key.
    /// 7. Enter/Space on a focused control is one activation per press:
    ///    the press passes and the key is disarmed until released — the
    ///    backstop for in-view actions that don't reach
    ///    `ClipApp::execute` (Add entry, Reset, Use Keychain …). Text
    ///    fields keep their repeats (held Enter in a multi-line editor).
    pub(crate) fn filter(&mut self, events: &mut Vec<Event>) {
        #[cfg(not(test))]
        let now = Instant::now();
        #[cfg(test)]
        let now = self.next_test_frame();
        self.filter_at(events, now);
    }

    /// Take Enter and Space away from the picker's focused row as long as
    /// letters typed before them may be lost: "tr" and Enter, of which only
    /// Enter arrives, must not run it. The next Enter does. Without a search
    /// field nobody types letters. Returns whether it waits for that Enter.
    pub(crate) fn hold_back_blind_keys(
        &mut self,
        focus: FocusKind,
        events: &mut Vec<Event>,
    ) -> bool {
        let FocusKind::Picker { field_focused, .. } = focus else {
            return false;
        };
        let now = self.now();
        if !self.late_focus.typed_blind(now) {
            return false;
        }
        let mut in_field = field_focused;
        let (mut dropped, mut enter, mut again) = (false, false, false);
        events.retain(|event| {
            let after_dropped = std::mem::take(&mut dropped);
            match event {
                Event::Text(_) if after_dropped => return false,
                // A letter goes to the field, and Enter with it.
                Event::Text(text) => {
                    in_field |= !text.trim().is_empty();
                    again = false;
                }
                Event::Key {
                    key: key @ (Key::Enter | Key::Space),
                    physical_key,
                    pressed: true,
                    ..
                } if !in_field => {
                    // Not if its release came in the same batch.
                    let id = key_id(*key, *physical_key);
                    if self.down.contains_key(&id) {
                        self.disarmed.insert(id);
                    }
                    again = *key == Key::Enter;
                    enter |= again;
                    dropped = true;
                    return false;
                }
                _ => {}
            }
            true
        });
        if enter {
            self.late_focus.settled();
        }
        again
    }

    /// Now, on the clock of the frames.
    #[cfg(not(test))]
    pub(super) fn now(&self) -> Instant {
        Instant::now()
    }

    #[cfg(test)]
    pub(super) fn now(&mut self) -> Instant {
        *self.test_clock.get_or_insert_with(Instant::now)
    }

    /// Nothing happens for as long as this.
    #[cfg(test)]
    pub(super) fn pass_time(&mut self, time: Duration) {
        self.test_clock = Some(self.now() + time);
    }

    /// 60 frames a second, whatever the machine does.
    #[cfg(test)]
    fn next_test_frame(&mut self) -> Instant {
        let now = self
            .test_clock
            .map_or_else(Instant::now, |last| last + Duration::from_millis(16));
        self.test_clock = Some(now);
        now
    }

    /// [`Self::filter`] with the batch's arrival time.
    pub(crate) fn filter_at(&mut self, events: &mut Vec<Event>, now: Instant) {
        let ime_commit = events
            .iter()
            .any(|e| matches!(e, Event::Ime(ImeEvent::Commit(_))));
        // Keys the IME processes never reach egui (winit doesn't emit them
        // on macOS / Linux; egui-winit drops Windows' VK_PROCESSKEY ones),
        // and the IME answers them with a Preedit/Commit in the same batch.
        // So an Enter/arrow arriving with no IME event at all was not
        // composed: the composition ended without telling us (Windows'
        // `Ime::Disabled` isn't forwarded by egui-winit 0.38) and the
        // latch is stale.
        let ime_in_batch = events.iter().any(|e| matches!(e, Event::Ime(_)));
        let focus_change = events.iter().any(|e| {
            matches!(
                e,
                Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    ..
                } | Event::PointerButton { pressed: true, .. }
            )
        });
        let mut preedit = self.preedit;
        let mut dropped = false;
        let mut kept = Vec::with_capacity(events.len());
        self.typing.new_batch();
        for event in events.drain(..) {
            let after_dropped = std::mem::take(&mut dropped);
            match &event {
                Event::Text(_) if after_dropped => continue,
                Event::Ime(ImeEvent::Preedit { text, .. }) => {
                    preedit = !text.is_empty();
                    self.late_focus.typed(now);
                }
                Event::Ime(ImeEvent::Commit(_)) => preedit = false,
                Event::WindowFocused(focused) => {
                    self.late_focus.window_focused(*focused, now);
                    if *focused {
                        self.typing.focused(now);
                    } else {
                        preedit = false;
                    }
                    // Focus boundary: nothing in `down` is known to be
                    // held any more (see `unconfirmed`); its repeat
                    // stream, if any, is timed from here.
                    for (id, down) in &mut self.down {
                        self.unconfirmed.insert(*id);
                        down.seen = down.seen.max(now);
                    }
                    if let Some(muted) = &mut self.muted {
                        muted.seen = muted.seen.max(now);
                    }
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed: false,
                    ..
                } => {
                    let id = key_id(*key, *physical_key);
                    self.down.remove(&id);
                    self.disarmed.remove(&id);
                    self.unconfirmed.remove(&id);
                    self.muted.take_if(|muted| muted.is(*key, *physical_key));
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat,
                    ..
                } => {
                    let key = *key;
                    let id = key_id(key, *physical_key);
                    let silent_for = |gap| {
                        self.down
                            .get(&id)
                            .is_none_or(|down| now.saturating_duration_since(down.seen) > gap)
                    };
                    // Its release was missed, while unfocused or at all:
                    // this is a new press, not the old one still held.
                    let missed = self.unconfirmed.contains(&id) && silent_for(REPEAT_GAP)
                        || is_command_letter(key) && silent_for(REPEAT_DELAY);
                    if missed && !*repeat {
                        self.unconfirmed.remove(&id);
                        self.disarmed.remove(&id);
                        kept.push(release(key));
                    }
                    // Only the key pressed last repeats: before a letter is
                    // pressed again after another key, it was released,
                    // whether that is reported or not.
                    if !*repeat {
                        let (down, disarmed) = (&self.down, &mut self.disarmed);
                        disarmed.retain(|other| {
                            let letter = down.get(other).filter(|down| down.is_letter());
                            let released = letter.filter(|_| *other != id);
                            kept.extend(released.map(|down| release(down.key)));
                            released.is_none()
                        });
                    }
                    self.down.insert(id, Down { seen: now, key });
                    let ime_key = matches!(
                        key,
                        Key::Enter
                            | Key::ArrowUp
                            | Key::ArrowDown
                            | Key::ArrowLeft
                            | Key::ArrowRight
                    );
                    if preedit && ime_key && !ime_in_batch {
                        preedit = false;
                        self.preedit_owner = None;
                    }
                    let drop = if self.still_muted(key, *physical_key, now)
                        || self.disarmed.contains(&id)
                    {
                        true
                    } else if key == Key::Enter && (ime_commit || preedit) {
                        self.disarmed.insert(id);
                        true
                    } else if preedit
                        && matches!(
                            key,
                            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight
                        )
                    {
                        true
                    } else if focus_change && matches!(key, Key::Enter | Key::Space) {
                        self.disarmed.insert(id);
                        true
                    } else {
                        if self.control_focused && matches!(key, Key::Enter | Key::Space) {
                            self.disarmed.insert(id);
                        }
                        false
                    };
                    if drop {
                        dropped = true;
                        continue;
                    }
                    self.typing.event(&event, now);
                }
                Event::Text(_) => {
                    self.late_focus.typed(now);
                    self.typing.event(&event, now);
                }
                // Reported instead of the press of C. If Ctrl is released
                // first, the first repeat would seem to be one of its own.
                Event::Copy => {
                    self.mute_letter_at(Key::C, now + (REPEAT_DELAY - REPEAT_GAP));
                }
                _ => {}
            }
            kept.push(event);
        }
        // A disarmed key released later in the same batch is re-armed by
        // the release branch above; one still held stays disarmed.
        *events = kept;
        self.preedit = preedit;
    }
}

/// While a modal is open it owns the keyboard: drop every window shortcut
/// press (⌘/Ctrl combos — Save, Undo, Find, ⌘↵ —, digits, Delete and
/// Backspace) and clipboard commands, so nothing runs behind the dialog.
/// Its own keys — Tab, arrows, Enter, Space, Esc — and every release
/// pass through.
pub(crate) fn strip_window_shortcuts(events: &mut Vec<Event>) {
    events.retain(|event| match event {
        Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } => {
            let combo = modifiers.command || modifiers.ctrl || modifiers.mac_cmd;
            let bare = [*key, key_id(*key, *physical_key)].iter().any(|key| {
                matches!(
                    key,
                    Key::Num0
                        | Key::Num1
                        | Key::Num2
                        | Key::Num3
                        | Key::Num4
                        | Key::Num5
                        | Key::Num6
                        | Key::Num7
                        | Key::Num8
                        | Key::Num9
                        | Key::Delete
                        | Key::Backspace
                )
            });
            !(combo || bare)
        }
        Event::Copy | Event::Cut | Event::Paste(_) => false,
        _ => true,
    });
}

/// Input addressed to the view on screen: key presses, text, clipboard
/// commands, IME and AccessKit actions. Releases, pointer motion and focus
/// changes are state, not commands, and stay.
pub(crate) fn is_view_input(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { pressed: true, .. }
            | Event::Text(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::Ime(_)
            | Event::AccessKitActionRequest(_)
    )
}

/// The view a queued command was accepted by (`AppState::label`).
pub(crate) type ViewId = &'static str;

/// A window command routed out of the raw input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Command {
    History(HistoryCommand),
    Picker(PickerKey),
}

/// Where focus sat at the end of the previous pass, per view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FocusKind {
    History(HistoryFocus),
    /// The picker while it has its search field.
    Picker {
        /// The field has something in it.
        searching: bool,
        field_focused: bool,
    },
    /// Views without routed commands.
    Other,
}

/// Route the batch's window commands for the current view. Events
/// assigned to a command are removed from `events`.
pub(crate) fn route_keys(
    view: ViewId,
    focus: FocusKind,
    ime_preedit: bool,
    events: &mut Vec<Event>,
) -> Vec<(ViewId, Command)> {
    match focus {
        FocusKind::History(focus) => crate::ui::history::route_keys(focus, ime_preedit, events)
            .into_iter()
            .map(|c| (view, Command::History(c)))
            .collect(),
        FocusKind::Picker {
            searching,
            field_focused,
        } if !ime_preedit => route_picker(searching, field_focused, events)
            .into_iter()
            .map(|key| (view, Command::Picker(key)))
            .collect(),
        FocusKind::Picker { .. } => Vec::new(),
        FocusKind::Other => Vec::new(),
    }
}

/// What a key asks for in a picker with a search field. It is resolved
/// against the rows on screen *after* the field took the batch's text, so
/// a last letter and Enter that arrive together use the new list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PickerKey {
    /// Run the row with this digit.
    Run { n: u8, review: bool },
    /// Run the first match.
    RunFirst { review: bool },
    /// Move from the field to the first row.
    IntoList,
}

/// The digit row's key for rows 1–9.
fn digit_key(key: Key) -> Option<u8> {
    [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
    ]
    .iter()
    .position(|k| *k == key)
    .map(|i| i as u8 + 1)
}

/// Which row a digit key runs while searching. What it *writes* decides:
/// many keyboards have letters on the digit row. A key that writes nothing
/// starts an accent. `None` leaves the key to the field.
fn digit_while_searching(n: u8, written: Option<&str>, shift: bool) -> Option<u8> {
    let c = written?.chars().next()?;
    match c.to_digit(10) {
        Some(digit) => (digit > 0).then_some(digit as u8),
        // `٣` runs a row like `3` does; `!` is Shift+1.
        None => (c.is_numeric() || (shift && !c.is_alphabetic())).then_some(n),
    }
}

/// Take the picker's own keys out of the batch: digits, and Enter and `↓`
/// in the field. In batch order; a run drops the input behind it. Text is
/// left for the field, which the view focuses for it. Space and Enter stay
/// with a focused row or control.
pub(crate) fn route_picker(
    searching: bool,
    field_focused: bool,
    events: &mut Vec<Event>,
) -> Option<PickerKey> {
    let (mut searching, mut in_field) = (searching, field_focused);
    let mut command = None;
    let mut kept = Vec::with_capacity(events.len());
    let mut batch = events.drain(..).peekable();
    while let Some(event) = batch.next() {
        if command.is_some() && is_view_input(&event) {
            continue;
        }
        match &event {
            Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } => {
                let review = modifiers.shift;
                if let Some(n) = digit_key(key_id(*key, *physical_key)) {
                    let written = match batch.peek() {
                        Some(Event::Text(text)) => Some(text.as_str()),
                        _ => None,
                    };
                    let run = if searching || in_field {
                        digit_while_searching(n, written, review)
                    } else {
                        Some(n)
                    };
                    if let Some(n) = run {
                        command = Some(PickerKey::Run { n, review });
                        continue;
                    }
                }
                match key {
                    Key::Enter if in_field => {
                        command = searching.then_some(PickerKey::RunFirst { review });
                        continue;
                    }
                    Key::ArrowDown if in_field && !modifiers.any() => {
                        command = Some(PickerKey::IntoList);
                        continue;
                    }
                    Key::Backspace if searching => in_field = true,
                    _ => {}
                }
            }
            // The space a focused row was activated with.
            Event::Text(text) if !in_field && text.trim().is_empty() => continue,
            Event::Text(_) => (searching, in_field) = (true, true),
            _ => {}
        }
        kept.push(event);
    }
    drop(batch);
    *events = kept;
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Modifiers;

    pub(crate) fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn repeat_of(k: Key) -> Event {
        Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: egui::Modifiers::default(),
        }
    }

    /// Round-4 finding: Enter copied from Review, released after focus
    /// returned to the previous app — clipt9n never saw the release, so
    /// the next Review dropped the first fresh Enter. A press after a
    /// silence longer than any repeat interval is fresh.
    #[test]
    fn a_release_missed_while_unfocused_doesnt_swallow_the_next_fresh_press() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut arming = KeyArming::default();
        let mut down = vec![key(Key::Enter, true)];
        arming.filter_at(&mut down, ms(0));
        assert!(arming.execute(1));
        assert!(arming.is_disarmed(Key::Enter));
        // Focus leaves; the release happens elsewhere; focus returns.
        let mut boundary = vec![Event::WindowFocused(false)];
        arming.filter_at(&mut boundary, ms(100));
        let mut boundary = vec![Event::WindowFocused(true)];
        arming.filter_at(&mut boundary, ms(3_000));
        let mut fresh = vec![key(Key::Enter, true)];
        arming.filter_at(
            &mut fresh,
            ms(3_000) + REPEAT_GAP + Duration::from_millis(1),
        );
        assert_eq!(presses(&fresh), vec![Key::Enter], "a fresh press acts");
    }

    /// Round-5 finding: egui-winit 0.38 reports native repeats as
    /// `repeat: false`. Enter held from Review (copy), through the hide,
    /// into a re-summoned picker must stay suppressed — its repeats
    /// arrive within the repeat interval of the refocus and of each other.
    #[test]
    fn a_key_held_through_a_focus_boundary_stays_suppressed() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut arming = KeyArming::default();
        let mut down = vec![key(Key::Enter, true)];
        arming.filter_at(&mut down, ms(0));
        assert!(arming.execute(1));
        let mut blur = vec![Event::WindowFocused(false)];
        arming.filter_at(&mut blur, ms(50));
        // Re-summoned two seconds later, Enter still held.
        let mut refocus = vec![Event::WindowFocused(true)];
        arming.filter_at(&mut refocus, ms(2_000));
        // Native-shaped repeats (`repeat: false`), and `repeat: true` ones.
        for (i, t) in (2_040..3_500).step_by(40).enumerate() {
            let mut held = vec![if i % 2 == 0 {
                key(Key::Enter, true)
            } else {
                repeat_of(Key::Enter)
            }];
            arming.filter_at(&mut held, ms(t));
            assert!(presses(&held).is_empty(), "held through: still disarmed");
        }
        let mut up = vec![key(Key::Enter, false)];
        arming.filter_at(&mut up, ms(3_520));
        let mut again = vec![key(Key::Enter, true)];
        arming.filter_at(&mut again, ms(3_600));
        assert_eq!(
            presses(&again),
            vec![Key::Enter],
            "an observed release re-arms"
        );
    }

    /// Round-5 finding: Shift+1 is logical `!` on physical `1`; its
    /// release after Shift went up is logical `1`. Arming follows the
    /// physical key, so the release re-arms what the press disarmed.
    #[test]
    fn arming_follows_the_physical_key() {
        let shifted = |pressed| Event::Key {
            key: Key::Exclamationmark,
            physical_key: Some(Key::Num1),
            pressed,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        };
        let plain_release = Event::Key {
            key: Key::Num1,
            physical_key: Some(Key::Num1),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let mut arming = KeyArming::default();
        let mut batch = vec![shifted(true)];
        arming.filter(&mut batch);
        assert!(arming.execute(1));
        assert!(arming.is_disarmed(Key::Num1), "a picker digit, disarmed");
        let mut repeat = vec![shifted(true)];
        arming.filter(&mut repeat);
        assert!(presses(&repeat).is_empty());
        let mut up = vec![plain_release];
        arming.filter(&mut up);
        assert!(!arming.is_disarmed(Key::Num1));

        // A modal strips the shifted digit too.
        let mut events = vec![shifted(true)];
        strip_window_shortcuts(&mut events);
        assert!(events.is_empty());
    }

    /// Round-5 finding: Esc changes views (size-confirm → Custom →
    /// closed); it is disarmed with the other command keys.
    #[test]
    fn execute_disarms_a_held_escape() {
        let mut arming = KeyArming::default();
        let mut batch = vec![key(Key::Escape, true), key(Key::Tab, true)];
        arming.filter(&mut batch);
        assert!(arming.execute(1));
        assert!(arming.is_disarmed(Key::Escape));
        assert!(!arming.is_disarmed(Key::Tab), "focus moves keep repeating");
    }

    fn presses(events: &[Event]) -> Vec<Key> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Key {
                    key, pressed: true, ..
                } => Some(*key),
                _ => None,
            })
            .collect()
    }

    pub(crate) fn preedit(text: &str) -> Event {
        Event::Ime(ImeEvent::Preedit {
            text: text.into(),
            active_range_chars: None,
        })
    }

    #[test]
    fn a_held_key_is_dropped_through_native_repeats_until_release() {
        let mut arming = KeyArming::default();
        let mut batch = vec![key(Key::Enter, true)];
        arming.filter(&mut batch);
        assert_eq!(presses(&batch), [Key::Enter], "first press passes");
        assert!(arming.execute(1));

        // Native-shaped repeats: pressed again without a release.
        for _ in 0..3 {
            let mut repeat = vec![key(Key::Enter, true)];
            arming.filter(&mut repeat);
            assert!(presses(&repeat).is_empty());
        }

        let mut release = vec![key(Key::Enter, false)];
        arming.filter(&mut release);
        assert_eq!(release.len(), 1, "the release itself passes");
        let mut again = vec![key(Key::Enter, true)];
        arming.filter(&mut again);
        assert_eq!(presses(&again), [Key::Enter], "re-armed by the release");
    }

    #[test]
    fn execute_disarms_only_commit_keys_that_are_down() {
        let mut arming = KeyArming::default();
        let mut batch = vec![
            key(Key::Num3, true),
            key(Key::A, true),
            key(Key::Space, true),
            key(Key::Space, false),
        ];
        arming.filter(&mut batch);
        arming.execute(7);
        assert!(arming.is_disarmed(Key::Num3));
        assert!(!arming.is_disarmed(Key::A), "not a commit key");
        assert!(!arming.is_disarmed(Key::Space), "already released");
    }

    /// Review's letters go by what they write, their release by the key.
    #[test]
    fn a_letter_that_acted_types_nothing_until_it_is_released() {
        let t0 = Instant::now();
        // Dvorak: S is on the key that is ; on QWERTY.
        let press = || {
            let key = Event::Key {
                key: Key::S,
                physical_key: Some(Key::Semicolon),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            vec![key, Event::Text("s".into())]
        };
        let typed = |arming: &mut KeyArming, after: Duration| {
            let mut batch = press();
            arming.filter_at(&mut batch, t0 + after);
            texts(&batch)
        };
        let ms = Duration::from_millis;

        let mut arming = KeyArming::default();
        assert_eq!(typed(&mut arming, ms(0)), "s", "the press itself");
        arming.execute(1);
        // The slowest first repeat, then a steady stream.
        for after in [1_800, 1_880, 1_960] {
            assert_eq!(typed(&mut arming, ms(after)), "");
        }
        let mut release = vec![Event::Key {
            key: Key::S,
            physical_key: Some(Key::Semicolon),
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }];
        arming.filter_at(&mut release, t0 + ms(2_000));
        assert_eq!(typed(&mut arming, ms(2_050)), "s", "a new press");

        // An input method kept the release: the letter comes back anyway.
        arming.execute(2);
        assert_eq!(typed(&mut arming, ms(2_100)), "");
        assert_eq!(typed(&mut arming, ms(4_200)), "s");
    }

    #[test]
    fn enter_on_a_focused_control_is_one_activation_per_press() {
        let mut arming = KeyArming::default();
        arming.set_control_focused(true);
        let mut batch = vec![key(Key::Space, true)];
        arming.filter(&mut batch);
        assert_eq!(presses(&batch), [Key::Space], "the press itself acts");
        let mut repeat = vec![key(Key::Space, true)];
        arming.filter(&mut repeat);
        assert!(presses(&repeat).is_empty(), "its repeats don't");
        let mut release = vec![key(Key::Space, false), key(Key::Space, true)];
        arming.filter(&mut release);
        assert_eq!(presses(&release), [Key::Space], "a fresh press does");

        // In a text field, held Enter keeps repeating (new lines).
        let mut arming = KeyArming::default();
        arming.set_control_focused(false);
        for _ in 0..3 {
            let mut batch = vec![key(Key::Enter, true)];
            arming.filter(&mut batch);
            assert_eq!(presses(&batch), [Key::Enter]);
        }
    }

    #[test]
    fn the_first_command_of_a_pass_wins() {
        let mut arming = KeyArming::default();
        assert!(arming.execute(4));
        assert!(!arming.execute(4));
        assert!(arming.execute(5));
    }

    #[test]
    fn an_ime_commit_swallows_its_enter_in_either_order() {
        for commit_first in [true, false] {
            let mut arming = KeyArming::default();
            let commit = Event::Ime(ImeEvent::Commit("日本".into()));
            let mut batch = if commit_first {
                vec![commit, key(Key::Enter, true)]
            } else {
                vec![key(Key::Enter, true), commit]
            };
            arming.filter(&mut batch);
            assert!(presses(&batch).is_empty(), "commit_first={commit_first}");
            assert!(arming.is_disarmed(Key::Enter));
            // A repeat in the next frame can't act either.
            let mut repeat = vec![key(Key::Enter, true)];
            arming.filter(&mut repeat);
            assert!(presses(&repeat).is_empty());
        }
    }

    /// A key as egui-winit delivers it: the press, then what it wrote.
    fn typed(logical: Key, physical: Key, text: &str, modifiers: Modifiers) -> Vec<Event> {
        let mut events = vec![Event::Key {
            key: logical,
            physical_key: Some(physical),
            pressed: true,
            repeat: false,
            modifiers,
        }];
        if !text.is_empty() {
            events.push(Event::Text(text.into()));
        }
        events
    }

    fn texts(events: &[Event]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// Held ⌘T: the window opens, the modifiers go up first, and the `t`s
    /// that follow must not start a search.
    #[test]
    fn the_shortcuts_letter_doesnt_type_until_it_was_released() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let t = || typed(Key::T, Key::T, "t", Modifiers::NONE);
        let feed = |arming: &mut KeyArming, mut events: Vec<Event>, at| {
            arming.filter_at(&mut events, ms(at));
            texts(&events)
        };
        let release = || vec![key(Key::T, false)];

        // Repeats are dropped with their text; a release ends it.
        let mut arming = KeyArming::default();
        arming.mute_letter_at(Key::T, ms(0));
        for at in [400, 440, 480, 900, 1_300] {
            assert_eq!(feed(&mut arming, t(), at), "", "at {at}");
        }
        // Another letter passes meanwhile.
        let k = typed(Key::K, Key::K, "k", Modifiers::NONE);
        assert_eq!(feed(&mut arming, k, 1_310), "k");
        assert_eq!(feed(&mut arming, release(), 1_320), "");
        assert_eq!(feed(&mut arming, t(), 1_330), "t");

        // The release went to the other app: a pause ends it too.
        let mut arming = KeyArming::default();
        arming.mute_letter_at(Key::T, ms(0));
        let focus = vec![Event::WindowFocused(true)];
        feed(&mut arming, focus, 600);
        assert_eq!(feed(&mut arming, t(), 650), "", "timed from the focus");
        assert_eq!(feed(&mut arming, t(), 1_200), "t", "a new press");
        assert_eq!(feed(&mut arming, t(), 1_240), "t");

        // The system reports it: what comes next is typed, however soon,
        // and although the window gets the focus only now.
        for wait in [150, 450] {
            let mut arming = KeyArming::default();
            arming.mute_letter_at(Key::T, ms(0));
            arming.release_letter(Key::G);
            assert!(arming.muted.is_some(), "another shortcut's");
            arming.release_letter(Key::T);
            feed(&mut arming, vec![Event::WindowFocused(true)], wait - 10);
            assert_eq!(feed(&mut arming, t(), wait), "t", "after {wait} ms");
        }

        // Held for two seconds, with repeats in the window: the report may
        // overtake the last of them.
        let mut arming = KeyArming::default();
        arming.mute_letter_at(Key::T, ms(0));
        for at in (400..2_000).step_by(40) {
            assert_eq!(feed(&mut arming, t(), at), "", "at {at}");
        }
        arming.release_letter(Key::T);
        assert_eq!(feed(&mut arming, t(), 2_000), "");
        assert_eq!(feed(&mut arming, release(), 2_010), "");
        assert_eq!(feed(&mut arming, t(), 2_160), "t");

        // By place: on AZERTY the A key writes q.
        let mut arming = KeyArming::default();
        arming.mute_letter_at(Key::A, ms(0));
        let q = typed(Key::Q, Key::A, "q", Modifiers::NONE);
        assert_eq!(feed(&mut arming, q, 40), "");
    }

    /// A digit held after it ran a row must not type itself into whatever
    /// has the keyboard next.
    #[test]
    fn a_dropped_press_takes_its_text_along() {
        let mut arming = KeyArming::default();
        let mut batch = typed(Key::Num3, Key::Num3, "3", Modifiers::NONE);
        arming.filter(&mut batch);
        assert_eq!(texts(&batch), "3");
        arming.execute(1);
        let mut batch = typed(Key::Num3, Key::Num3, "3", Modifiers::NONE);
        batch.extend(typed(Key::K, Key::K, "k", Modifiers::NONE));
        arming.filter(&mut batch);
        assert_eq!(texts(&batch), "k");
    }

    /// What a digit-row key does by keyboard layout: event, then what it
    /// does with an empty field nobody is in, and while searching.
    #[test]
    fn digit_keys_run_or_type_by_what_they_write() {
        #[derive(Debug, PartialEq)]
        enum Does {
            Run(u8),
            RunReview(u8),
            Type,
            Nothing,
        }
        use Does::*;
        let route = |searching, field, events: &[Event]| {
            let mut events = events.to_vec();
            let command = route_picker(searching, field, &mut events);
            match command {
                Some(PickerKey::Run { n, review }) => {
                    assert_eq!(texts(&events), "", "a run types nothing");
                    if review {
                        RunReview(n)
                    } else {
                        Run(n)
                    }
                }
                Some(other) => panic!("{other:?}"),
                None if texts(&events).is_empty() => Nothing,
                None => Type,
            }
        };
        let plain = Modifiers::NONE;
        let shift = Modifiers::SHIFT;
        for (what, events, idle, searching) in [
            (
                "US 2",
                typed(Key::Num2, Key::Num2, "2", plain),
                Run(2),
                Run(2),
            ),
            (
                "keypad 2",
                typed(Key::Num2, Key::Num2, "2", plain),
                Run(2),
                Run(2),
            ),
            (
                "US !",
                typed(Key::Exclamationmark, Key::Num1, "!", shift),
                RunReview(1),
                RunReview(1),
            ),
            (
                "AZERTY é",
                typed(Key::Num2, Key::Num2, "é", plain),
                Run(2),
                Type,
            ),
            (
                "AZERTY -",
                typed(Key::Minus, Key::Num6, "-", plain),
                Run(6),
                Type,
            ),
            (
                "AZERTY Shift 2",
                typed(Key::Num2, Key::Num2, "2", shift),
                RunReview(2),
                RunReview(2),
            ),
            (
                "Czech č",
                typed(Key::Num4, Key::Num4, "č", plain),
                Run(4),
                Type,
            ),
            (
                "Lithuanian Ą",
                typed(Key::Num1, Key::Num1, "Ą", shift),
                RunReview(1),
                Type,
            ),
            (
                "Arabic ٣",
                typed(Key::Num3, Key::Num3, "٣", plain),
                Run(3),
                Run(3),
            ),
            (
                "an accent key",
                typed(Key::Num7, Key::Num7, "", plain),
                Run(7),
                Nothing,
            ),
            ("US 0", typed(Key::Num0, Key::Num0, "0", plain), Type, Type),
        ] {
            assert_eq!(route(false, false, &events), idle, "{what}, not searching");
            assert_eq!(route(true, true, &events), searching, "{what}, searching");
            assert_eq!(route(true, false, &events), searching, "{what}, from a row");
            assert_eq!(
                route(false, true, &events),
                searching,
                "{what}, in the empty field"
            );
        }
    }

    #[test]
    fn enter_runs_the_first_match_only_from_the_field() {
        let enter = |modifiers| typed(Key::Enter, Key::Enter, "", modifiers);
        let run = |searching, field, mut events: Vec<Event>| {
            let command = route_picker(searching, field, &mut events);
            (command, presses(&events))
        };
        let first = |review| Some(PickerKey::RunFirst { review });
        assert_eq!(
            run(true, true, enter(Modifiers::NONE)),
            (first(false), vec![])
        );
        assert_eq!(
            run(true, true, enter(Modifiers::SHIFT)),
            (first(true), vec![])
        );
        assert_eq!(run(false, true, enter(Modifiers::NONE)), (None, vec![]));
        // A focused row keeps its Enter and its Space.
        let row = run(true, false, enter(Modifiers::NONE));
        assert_eq!(row, (None, vec![Key::Enter]));
        let mut space = typed(Key::Space, Key::Space, " ", Modifiers::NONE);
        assert_eq!(route_picker(true, false, &mut space), None);
        assert_eq!(
            (presses(&space), texts(&space)),
            (vec![Key::Space], String::new())
        );
        // In the field a space is a space.
        let mut space = typed(Key::Space, Key::Space, " ", Modifiers::NONE);
        assert_eq!(route_picker(true, true, &mut space), None);
        assert_eq!(texts(&space), " ");
        // ↓ goes to the first row, once in the list it moves as always.
        let down = typed(Key::ArrowDown, Key::ArrowDown, "", Modifiers::NONE);
        assert_eq!(
            run(true, true, down.clone()),
            (Some(PickerKey::IntoList), vec![])
        );
        assert_eq!(run(true, false, down), (None, vec![Key::ArrowDown]));
    }

    /// Fast typing puts several keys into one frame.
    #[test]
    fn keys_of_one_batch_count_in_their_order() {
        let plain = Modifiers::NONE;
        let mut batch = typed(Key::K, Key::K, "k", plain);
        batch.extend(typed(Key::Num2, Key::Num2, "é", plain));
        assert_eq!(route_picker(false, false, &mut batch), None);
        assert_eq!(texts(&batch), "ké");

        let mut batch = typed(Key::K, Key::K, "k", plain);
        batch.push(key(Key::K, false));
        batch.extend(typed(Key::Enter, Key::Enter, "", plain));
        batch.extend(typed(Key::X, Key::X, "x", plain));
        batch.push(key(Key::Enter, false));
        let command = route_picker(false, false, &mut batch);
        assert_eq!(command, Some(PickerKey::RunFirst { review: false }));
        assert_eq!(texts(&batch), "k", "what follows a run is dropped");
        assert_eq!(batch.len(), 4, "releases stay");
    }

    #[test]
    fn preedit_owns_enter_and_arrows() {
        let mut arming = KeyArming::default();
        let mut batch = vec![
            preedit("にほ"),
            key(Key::ArrowDown, true),
            key(Key::Enter, true),
        ];
        arming.filter(&mut batch);
        assert!(presses(&batch).is_empty());
        assert!(arming.ime_preedit());
        let mut cleared = vec![preedit("")];
        arming.filter(&mut cleared);
        assert!(!arming.ime_preedit());
    }

    /// Round-4 finding: Windows ends a cancelled composition with only
    /// `Ime::Disabled`, which egui-winit 0.38 doesn't forward. In the same
    /// History search field, arrows and Enter kept being swallowed. A key
    /// the IME didn't process (no IME event in its batch) ends the latch.
    #[test]
    fn a_composition_cancelled_in_the_same_field_releases_arrows_and_enter() {
        let field = egui::Id::unique("search");
        let mut arming = KeyArming::default();
        let mut batch = vec![preedit("にほ")];
        arming.filter(&mut batch);
        arming.sync_ime_owner(Some(field), true, false);
        assert!(arming.ime_preedit());
        // Composition cancelled: no Commit, no empty Preedit, same field.
        arming.sync_ime_owner(Some(field), true, false);
        let mut down = vec![key(Key::ArrowDown, true), key(Key::ArrowDown, false)];
        arming.filter(&mut down);
        assert_eq!(
            presses(&down),
            vec![Key::ArrowDown],
            "arrows navigate again"
        );
        assert!(!arming.ime_preedit());
        let mut enter = vec![key(Key::Enter, true)];
        arming.filter(&mut enter);
        assert_eq!(presses(&enter), vec![Key::Enter]);
    }

    #[test]
    fn a_cancelled_composition_never_outlives_its_field_view_or_window_focus() {
        let field = egui::Id::unique("field");
        let start = |arming: &mut KeyArming| {
            let mut batch = vec![preedit("にほ")];
            arming.filter(&mut batch);
            arming.sync_ime_owner(Some(field), true, false);
            assert!(arming.ime_preedit());
        };
        let enter_passes = |arming: &mut KeyArming| {
            let mut batch = vec![key(Key::Enter, true), key(Key::Enter, false)];
            arming.filter(&mut batch);
            presses(&batch) == [Key::Enter]
        };

        // Focus left the field (no commit, no empty preedit).
        let mut arming = KeyArming::default();
        start(&mut arming);
        arming.sync_ime_owner(Some(field), true, false);
        assert!(arming.ime_preedit(), "still composing in the same field");
        arming.sync_ime_owner(Some(egui::Id::unique("button")), true, false);
        assert!(!arming.ime_preedit());
        assert!(enter_passes(&mut arming));

        // Nothing focused any more.
        let mut arming = KeyArming::default();
        start(&mut arming);
        arming.sync_ime_owner(None, true, false);
        assert!(enter_passes(&mut arming));

        // The window blurred.
        let mut arming = KeyArming::default();
        start(&mut arming);
        arming.sync_ime_owner(Some(field), false, false);
        assert!(enter_passes(&mut arming));

        // The view changed.
        let mut arming = KeyArming::default();
        start(&mut arming);
        arming.sync_ime_owner(Some(field), true, true);
        assert!(enter_passes(&mut arming));

        // A window-blur event in the batch ends it too.
        let mut arming = KeyArming::default();
        start(&mut arming);
        let mut batch = vec![Event::WindowFocused(false)];
        arming.filter(&mut batch);
        assert!(enter_passes(&mut arming));
    }

    #[test]
    fn a_focus_change_and_enter_in_one_batch_drops_and_disarms_enter() {
        let mut arming = KeyArming::default();
        let mut batch = vec![key(Key::Tab, true), key(Key::Enter, true)];
        arming.filter(&mut batch);
        assert_eq!(presses(&batch), [Key::Tab]);
        assert!(arming.is_disarmed(Key::Enter));
        let mut repeat = vec![key(Key::Enter, true)];
        arming.filter(&mut repeat);
        assert!(
            presses(&repeat).is_empty(),
            "held Enter can't hit the new focus"
        );
    }

    #[test]
    fn history_routing_takes_arrows_and_enter_but_yields_to_buttons_and_shift() {
        let shift = |k: Key| Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        };
        let mut batch = vec![
            key(Key::ArrowDown, true),
            shift(Key::ArrowUp),
            shift(Key::Enter),
        ];
        let cmds = route_keys(
            "history",
            FocusKind::History(HistoryFocus::Search),
            false,
            &mut batch,
        );
        assert_eq!(
            cmds,
            [
                ("history", Command::History(HistoryCommand::Move(1))),
                ("history", Command::History(HistoryCommand::CopySource)),
            ]
        );
        assert_eq!(batch.len(), 1, "Shift+↑ stays for text selection");

        let mut on_button = vec![key(Key::Enter, true), key(Key::Space, true)];
        let cmds = route_keys(
            "history",
            FocusKind::History(HistoryFocus::Button),
            false,
            &mut on_button,
        );
        assert!(cmds.is_empty());
        assert_eq!(on_button.len(), 2, "the focused button keeps Enter/Space");

        let mut modal = vec![key(Key::Escape, true), key(Key::Enter, true)];
        assert!(route_keys(
            "history",
            FocusKind::History(HistoryFocus::Modal),
            false,
            &mut modal
        )
        .is_empty());
        assert_eq!(modal.len(), 2, "a modal owns every key");

        let mut ime = vec![key(Key::Enter, true)];
        assert!(route_keys(
            "history",
            FocusKind::History(HistoryFocus::Search),
            true,
            &mut ime
        )
        .is_empty());
    }
}
