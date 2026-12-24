//! Keyboard precedence and one-command-per-press (plan §5 "Keyboard
//! precedence", B14).
//!
//! All of it runs in `eframe::App::raw_input_hook`, before egui sees
//! the frame's events:
//!
//! - [`KeyArming`] keeps its **own** set of physically-down keys from the
//!   raw events (egui's `keys_down` only sees what survives filtering).
//!   Whenever a command executes (`ClipApp::execute`), every commit key
//!   that is down is *disarmed*: its presses — native repeats included —
//!   are dropped until its release. So a held Enter can't pick a slot,
//!   then confirm the size dialog, then copy the review.
//! - [`KeyRest`] swallows the whole keyboard in a window that opened by
//!   itself, and keeps who types on without looking from running anything.
//! - [`route_keys`] hands window commands to the view that owns them
//!   (History today), removing those events so stock widgets never
//!   synthesize a click from them. Commands are queued with the view id
//!   that accepted them and dropped if the view changed before they ran.
//!
//! egui_kittest skips `raw_input_hook`; tests feed events through
//! `KeyArming::filter` / [`route_keys`] directly.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use egui::{Event, ImeEvent, Key, Modifiers};

use crate::ui::history::{HistoryCommand, HistoryFocus};
use crate::ui::prompt::Caution;
use crate::ui::widgets::{is_key_press, moves};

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
const LONGEST_REPEAT_DELAY: Duration = Duration::from_secs(2);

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

/// Silence after which the keyboard acts in a window that opened by itself.
/// Nobody reads a text and decides in less.
const QUIET: Duration = Duration::from_millis(500);
/// Longest usual delay before a held key starts to repeat.
const REPEAT_DELAY: Duration = Duration::from_secs(1);
/// How often to ask whether a key is still down.
const STILL_DOWN: Duration = Duration::from_millis(50);
/// A click that comes sooner was meant for what the window now covers.
const COVERED: Duration = Duration::from_millis(300);

/// A finished reading opens the picker while the user may be typing for
/// another app, and in the picker a digit sends a text nobody has looked at.
/// This stands between them until the user clicks or asks for the picker.
///
/// At first the keyboard rests: every key is dropped until none has arrived for
/// [`QUIET`] in the focused window. That is all for someone who just waits.
///
/// But no pause is long enough for someone who types on without looking. So
/// every key is typing, whether it writes something or not, except the few that
/// belong to the list: a digit as the very first key, Enter and Esc, and what
/// moves the selection. While the user types, no key runs anything, however
/// often it comes. Only what nobody does by chance when they go on typing ends
/// it: `↑`, `↓` or Tab after another rest. Then Enter works, until the next
/// key that is typing. A search field takes what is typed, but that changes
/// nothing else.
///
/// [`KeyArming::late_focus`] is about the opposite: a window that a shortcut
/// has opened, and that gets fewer keys than were meant for it. Only one of
/// the two is at work, see `ClipApp::rest_keys`.
#[derive(Debug)]
pub(crate) struct KeyRest {
    resting: bool,
    typing: bool,
    /// The search field takes what is typed, also during a rest.
    finds: bool,
    /// Something was dropped.
    ignored: bool,
    /// No key has gone down here yet.
    untouched: bool,
    /// The last batch has typed something.
    typed: bool,
    /// Its key can run something.
    acts: bool,
    /// The first batch in the focused window, and the last one with a key.
    focused: Option<Instant>,
    heard: Option<Instant>,
    /// A key went down here since the last news of the focus.
    pressed: bool,
    /// Keys that went down meanwhile.
    held: HashSet<Key>,
    /// When the last batch arrived.
    last: Option<Instant>,
    /// Clicks are dropped until then.
    covered: Option<Instant>,
}

impl KeyRest {
    /// `typing`: the user is known to type for another app.
    pub(crate) fn new(typing: bool) -> Self {
        Self {
            resting: true,
            typing,
            finds: false,
            ignored: false,
            untouched: !typing,
            typed: false,
            acts: false,
            focused: None,
            heard: None,
            pressed: false,
            held: HashSet::new(),
            last: None,
            covered: None,
        }
    }

    pub(crate) fn is_typing(&self) -> bool {
        self.typing
    }

    /// Take note of `input`. Afterwards [`Self::drops`] tells which of its
    /// events are not for this window. `keys_released` tells whether all keys
    /// are up, as far as the system says so, for one that went down before the
    /// window had the focus and hasn't repeated yet.
    ///
    /// Only a batch without keys ends a rest: after a slow frame, what was
    /// typed during it arrives late. So passes have to run, see
    /// [`Self::next_pass`].
    pub(crate) fn follow(
        &mut self,
        input: &egui::RawInput,
        focus: FocusKind,
        now: Instant,
        keys_released: &dyn Fn() -> bool,
    ) {
        self.last = Some(now);
        (self.typed, self.acts) = (false, false);
        let covered = *self.covered.get_or_insert(now + COVERED);
        if now < covered && input.events.iter().any(is_mouse_press) {
            // The second click of a double-click isn't for this window either.
            self.covered = Some(now + COVERED);
        }
        let searchable = matches!(focus, FocusKind::Picker { .. });
        let alone = input.events.iter().filter(|e| is_key_press(e)).count() == 1;
        let mut events = input.events.iter().peekable();
        while let Some(event) = events.next() {
            match event {
                Event::WindowFocused(_) => {
                    // Nobody tells what goes up in another window.
                    self.held.clear();
                    self.focused = None;
                    self.pressed = false;
                }
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    modifiers,
                    ..
                } => {
                    let id = key_id(*key, *physical_key);
                    if !*pressed {
                        self.held.remove(&id);
                        continue;
                    }
                    self.held.insert(id);
                    self.pressed = true;
                    if !is_key_press(event) {
                        continue;
                    }
                    let first = std::mem::take(&mut self.untouched);
                    let plain = !modifiers.any() || modifiers.shift_only();
                    self.ignored |= self.resting && !self.finds;
                    match key {
                        _ if digit_key(id).is_some() => {
                            let writes = events.next_if(|next| is_digit(next)).is_some();
                            if first && alone && writes && plain && !self.resting {
                                // What follows is typing, should it not run.
                                (self.typing, self.acts) = (true, true);
                            } else {
                                self.type_on(searchable);
                            }
                        }
                        // In a terminal, `↑` often comes right after it.
                        Key::Enter if self.typing => self.resting = true,
                        Key::Enter if plain => self.acts = !self.resting,
                        Key::Escape => {}
                        _ if moves(*key, *modifiers) => {
                            if !self.resting {
                                self.typing = false;
                                self.ignored = false;
                            }
                        }
                        _ => self.type_on(searchable),
                    }
                }
                Event::Text(_) => self.type_on(searchable),
                Event::Ime(ImeEvent::Commit(text) | ImeEvent::Preedit { text, .. })
                    if !text.is_empty() =>
                {
                    self.type_on(searchable);
                }
                // Nobody does that in a list, but it is often the last thing
                // before Enter elsewhere.
                Event::Copy | Event::Cut | Event::Paste(_) => self.type_on(searchable),
                _ => {}
            }
        }
        if self.resting {
            let heard = input.events.iter().any(is_keyboard);
            self.resting = self.rests_on(input.focused, heard, now, keys_released);
        }
    }

    fn rests_on(
        &mut self,
        focused: bool,
        heard: bool,
        now: Instant,
        keys_released: &dyn Fn() -> bool,
    ) -> bool {
        // Only the window with the focus is told that a key goes down. So this
        // says the same, should the news of the focus be missing: otherwise
        // the keyboard would rest for ever. A release doesn't, it can be made
        // up when the focus is lost.
        if !focused && !self.pressed {
            self.focused = None;
            return true;
        }
        let first = self.focused.is_none();
        let focused = *self.focused.get_or_insert(now);
        if first || heard {
            self.heard = Some(now);
            return true;
        }
        let silence = now.saturating_duration_since(self.heard.unwrap_or(focused));
        let needed = if self.held.is_empty() {
            QUIET
        } else {
            REPEAT_DELAY
        };
        silence < needed
            || (now.saturating_duration_since(focused) < REPEAT_DELAY && !keys_released())
    }

    /// `searchable`: the picker has a search field.
    fn type_on(&mut self, searchable: bool) {
        (self.typing, self.typed) = (true, true);
        (self.untouched, self.acts) = (false, false);
        self.finds = searchable && (self.finds || !self.resting);
        self.ignored = !self.finds;
        self.resting = true;
    }

    /// Whether `event`, of the last batch, is not for this window.
    pub(crate) fn drops(&self, event: &Event) -> bool {
        if is_mouse_press(event) {
            return self.last < self.covered;
        }
        let for_field = match event {
            Event::Key { key, modifiers, .. } => *key != Key::Enter && !moves(*key, *modifiers),
            _ => true,
        };
        self.resting && is_keyboard(event) && !(self.finds && for_field)
    }

    /// Whether what a key has done in the picker counts.
    pub(crate) fn runs(&self) -> bool {
        self.acts || !self.typing
    }

    /// Whether the last batch has typed something.
    pub(crate) fn has_typed(&self) -> bool {
        self.typed
    }

    /// How long after the last batch the next pass has to run for the rest to
    /// end. `None` while another window has the focus: getting it is a pass.
    pub(crate) fn next_pass(&self) -> Option<Duration> {
        self.focused.filter(|_| self.resting)?;
        let silence = self.last?.saturating_duration_since(self.heard?);
        Some(QUIET.saturating_sub(silence).max(STILL_DOWN))
    }

    /// What the keys do now, if it isn't what they always do.
    pub(crate) fn says(&self) -> Option<Caution> {
        if self.acts {
            None
        } else if self.ignored && (self.typing || self.resting) {
            Some(Caution::Ignored)
        } else if self.typing {
            Some(Caution::Choose)
        } else {
            (!self.untouched && !self.resting).then_some(Caution::OnlyEnter)
        }
    }
}

/// The text of a digit key. On many keyboards it is a letter or a sign, which
/// a sentence can go on with.
fn is_digit(event: &Event) -> bool {
    matches!(event, Event::Text(text) if text.chars().all(char::is_numeric))
}

fn is_mouse_press(event: &Event) -> bool {
    matches!(event, Event::PointerButton { pressed: true, .. })
}

/// A mouse button that goes down, or a click by assistive software.
pub(crate) fn is_click(event: &Event) -> bool {
    match event {
        Event::AccessKitActionRequest(request) => request.action == egui::accesskit::Action::Click,
        event => is_mouse_press(event),
    }
}

/// Everything that comes from the keyboard, releases too.
pub(crate) fn is_keyboard(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { .. }
            | Event::Text(_)
            | Event::Copy
            | Event::Cut
            | Event::Paste(_)
            | Event::Ime(_)
    )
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

    /// [`Self::filter_at`] with a batch that arrives now.
    #[cfg(test)]
    pub(crate) fn filter(&mut self, events: &mut Vec<Event>) {
        let now = self.batch_arrives();
        self.filter_at(events, now);
    }

    /// The time of a batch that arrives now.
    #[cfg(not(test))]
    pub(crate) fn batch_arrives(&mut self) -> Instant {
        Instant::now()
    }

    /// 60 frames a second, whatever the machine does.
    #[cfg(test)]
    pub(crate) fn batch_arrives(&mut self) -> Instant {
        self.let_pass(Duration::from_millis(16))
    }

    /// `time` goes by without a batch.
    #[cfg(test)]
    pub(crate) fn let_pass(&mut self, time: Duration) -> Instant {
        let now = self
            .test_clock
            .map_or_else(Instant::now, |last| last + time);
        self.test_clock = Some(now);
        now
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

    /// Filter one raw batch in place, which arrived at `now`.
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
                    self.typing.event(&event, now);
                }
                Event::Ime(ImeEvent::Commit(_)) => {
                    preedit = false;
                    self.typing.event(&event, now);
                }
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
                        || is_command_letter(key) && silent_for(LONGEST_REPEAT_DELAY);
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
                    if self.control_focused && matches!(key, Key::Enter | Key::Space) {
                        self.typing.pressed_button();
                    }
                }
                Event::Text(_) => {
                    self.late_focus.typed(now);
                    self.typing.event(&event, now);
                }
                // Reported instead of the press of C. If Ctrl is released
                // first, the first repeat would seem to be one of its own.
                Event::Copy => {
                    self.mute_letter_at(Key::C, now + (LONGEST_REPEAT_DELAY - REPEAT_GAP));
                    self.typing.event(&event, now);
                }
                _ => self.typing.event(&event, now),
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

    /// Whether the keyboard still rests after `ms`, with these events.
    struct Rest {
        rest: KeyRest,
        start: Instant,
        focus: FocusKind,
        focused: bool,
        released: bool,
    }

    impl Rest {
        fn new() -> Self {
            Self {
                rest: KeyRest::new(false),
                start: Instant::now(),
                focus: FocusKind::Other,
                focused: true,
                released: true,
            }
        }

        fn at(&mut self, ms: u64, events: Vec<Event>) -> bool {
            let input = egui::RawInput {
                focused: self.focused,
                events,
                ..Default::default()
            };
            let released = self.released;
            let now = self.start + Duration::from_millis(ms);
            self.rest.follow(&input, self.focus, now, &|| released);
            self.rest.resting
        }

        /// The same for one key. Whether it runs the focused row, or the one
        /// it stands for.
        fn runs(&mut self, ms: u64, events: Vec<Event>) -> bool {
            let down = events[0].clone();
            self.at(ms, events);
            !self.rest.drops(&down) && self.rest.runs()
        }
    }

    #[test]
    fn the_keyboard_rests_until_it_was_quiet() {
        let mut rest = Rest::new();
        assert!(rest.at(0, vec![]));
        assert_eq!(rest.rest.says(), None, "nobody has pressed anything");
        assert!(rest.at(499, vec![]));
        assert_eq!(rest.rest.next_pass(), Some(STILL_DOWN));
        // Every kind of key counts.
        assert!(rest.at(520, vec![key(Key::ArrowDown, true)]));
        assert_eq!(rest.rest.next_pass(), Some(QUIET));
        assert_eq!(rest.rest.says(), Some(Caution::Ignored));
        assert!(rest.at(600, vec![key(Key::ArrowDown, false)]));
        // A slow pass: what was pressed during it comes late, all at once.
        assert!(rest.at(3000, press(Key::Enter)));
        assert!(rest.at(3400, vec![]));
        assert!(!rest.at(3500, vec![]));
        assert_eq!(rest.rest.next_pass(), None);
        // A digit wouldn't be the first key any more.
        assert_eq!(rest.rest.says(), Some(Caution::OnlyEnter));
        assert!(rest.runs(4000, press(Key::Enter)));
    }

    fn press(k: Key) -> Vec<Event> {
        vec![key(k, true), key(k, false)]
    }

    fn digit(k: Key, text: &str) -> Vec<Event> {
        vec![key(k, true), Event::Text(text.into()), key(k, false)]
    }

    fn with(modifiers: Modifiers, mut events: Vec<Event>) -> Vec<Event> {
        for event in &mut events {
            if let Event::Key {
                modifiers: held, ..
            } = event
            {
                *held = modifiers;
            }
        }
        events
    }

    /// What people press between words. None of it writes anything.
    fn at_the_caret() -> Vec<Vec<Event>> {
        let mut keys: Vec<_> = [
            Key::Home,
            Key::End,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::PageUp,
            Key::PageDown,
            Key::Insert,
            Key::F5,
        ]
        .map(press)
        .into();
        keys.extend([
            // Save, a word further, the next paragraph, the next tab, send.
            with(Modifiers::CTRL, press(Key::S)),
            with(Modifiers::COMMAND, press(Key::S)),
            with(Modifiers::CTRL, press(Key::ArrowRight)),
            with(Modifiers::CTRL, press(Key::ArrowDown)),
            with(Modifiers::CTRL, press(Key::Tab)),
            with(Modifiers::CTRL, press(Key::Enter)),
            with(Modifiers::COMMAND, press(Key::Enter)),
            with(Modifiers::ALT, press(Key::Enter)),
            // Select a line, go back to the last mark.
            with(Modifiers::SHIFT, press(Key::ArrowDown)),
            with(Modifiers::ALT, press(Key::ArrowUp)),
            // Another tab. Only with Alt does it write its digit.
            with(Modifiers::CTRL, press(Key::Num2)),
            with(Modifiers::ALT, digit(Key::Num2, "2")),
        ]);
        keys
    }

    fn letter(text: &str) -> Vec<Event> {
        digit(Key::A, text)
    }

    /// A window that has been there for a while without a key.
    fn quiet_window() -> Rest {
        let mut rest = Rest::new();
        assert!(rest.at(0, vec![]));
        assert!(!rest.at(500, vec![]));
        rest
    }

    #[test]
    fn who_just_waits_runs_an_action_with_the_first_key() {
        for first in [
            digit(Key::Num3, "3"),
            digit(Key::Num3, "٣"),
            [vec![key(Key::ShiftLeft, true)], digit(Key::Num3, "3")].concat(),
            press(Key::Enter),
        ] {
            let mut rest = quiet_window();
            rest.at(600, first.clone());
            assert!(!rest.rest.drops(&first[0]) && rest.rest.runs(), "{first:?}");
            assert_eq!(rest.rest.says(), None);
        }
        for moves in [Key::ArrowDown, Key::ArrowUp, Key::Tab] {
            let mut rest = quiet_window();
            assert!(!rest.at(600, press(moves)));
            assert_eq!(rest.rest.says(), Some(Caution::OnlyEnter));
            assert!(rest.runs(700, press(Key::Enter)), "{moves:?}");
        }
    }

    #[test]
    fn everything_but_a_digit_as_the_first_key_is_typing() {
        for first in [
            letter("a"),
            letter("."),
            letter("0"),
            digit(Key::Space, " "),
            press(Key::Backspace),
            press(Key::Delete),
            // The keys of digits, on a German and on a French keyboard.
            digit(Key::Num2, "\""),
            digit(Key::Num2, "é"),
            // One that starts an accent.
            press(Key::Num2),
            // An amount, or a message, in a slow pass.
            [digit(Key::Num1, "1"), digit(Key::Num2, "2")].concat(),
            [digit(Key::Num5, "5"), press(Key::Enter)].concat(),
            // Without a key.
            vec![Event::Text("5".into())],
            vec![Event::Ime(ImeEvent::Commit("字".into()))],
            vec![Event::Copy],
            vec![Event::Cut],
            vec![Event::Paste("5".into())],
        ] {
            let mut rest = quiet_window();
            assert!(rest.at(2000, first.clone()), "{first:?}");
            assert!(first.iter().all(|event| rest.rest.drops(event)));
            assert!(!rest.rest.runs());
            assert_eq!(rest.rest.says(), Some(Caution::Ignored));
            assert_nothing_runs(&mut rest, 2000);
        }
        // Typed too soon, or before the window was there.
        let mut rest = Rest::new();
        assert!(rest.at(0, vec![]));
        assert!(rest.at(300, digit(Key::Num5, "5")));
        assert_nothing_runs(&mut rest, 300);
        let mut rest = quiet_window();
        rest.rest = KeyRest::new(true);
        assert!(rest.at(1000, vec![]));
        assert_eq!(
            rest.rest.says(),
            Some(Caution::Choose),
            "nothing was ignored"
        );
        assert_nothing_runs(&mut rest, 1000);
        // A digit that had no action, or one that couldn't run.
        let mut rest = quiet_window();
        assert!(rest.runs(1000, digit(Key::Num7, "7")));
        assert_nothing_runs(&mut rest, 1000);
        // The end of an input method.
        let mut rest = quiet_window();
        assert!(!rest.at(2000, vec![Event::Ime(ImeEvent::Commit(String::new()))]));
        assert!(rest.runs(2100, digit(Key::Num3, "3")));
    }

    /// The end of a line, a new one, and a file that is saved.
    #[test]
    fn a_key_that_moves_the_caret_is_typing_too() {
        let picker = FocusKind::Picker {
            searching: false,
            field_focused: false,
        };
        for focus in [FocusKind::Other, picker] {
            for first in at_the_caret() {
                let mut rest = quiet_window();
                rest.focus = focus;
                assert!(!rest.runs(1200, first.clone()), "{first:?}");
                assert_nothing_runs(&mut rest, 1200);
                // Also after the selection was moved.
                let mut rest = quiet_window();
                rest.focus = focus;
                assert!(!rest.at(1200, press(Key::ArrowDown)));
                assert!(!rest.runs(1300, first.clone()), "{first:?}");
                assert_nothing_runs(&mut rest, 1300);
            }
        }
        // Esc and a key that only changes others are not.
        for first in [Key::Escape, Key::ShiftLeft, Key::CapsLock, Key::Fn] {
            let mut rest = quiet_window();
            assert!(!rest.at(1200, press(first)), "{first:?}");
            assert!(!rest.rest.is_typing(), "{first:?}");
        }
    }

    /// After this no pause and no repetition makes a key run something.
    fn assert_nothing_runs(rest: &mut Rest, mut now: u64) {
        for pause in [100, 700, 1700, 10_000] {
            for next in [
                press(Key::Enter),
                press(Key::Enter),
                digit(Key::Num5, "5"),
                press(Key::Enter),
                digit(Key::Space, " "),
                digit(Key::Num5, "5"),
                digit(Key::Num5, "5"),
            ] {
                rest.at(now + pause / 2, vec![]);
                now += pause;
                assert!(!rest.runs(now, next.clone()), "{pause} ms, {next:?}");
            }
        }
        // Until the selection is moved.
        assert!(rest.at(now + 100, press(Key::ArrowDown)), "too soon");
        assert!(!rest.runs(now + 200, press(Key::Enter)));
        assert!(!rest.at(now + 700, vec![]));
        assert!(rest.rest.is_typing());
        assert!(!rest.at(now + 800, press(Key::ArrowDown)));
        assert_eq!(rest.rest.says(), Some(Caution::OnlyEnter));
        assert!(rest.runs(now + 900, press(Key::Enter)));
        // And any text starts it again.
        for text in [digit(Key::Num5, "5"), digit(Key::Space, " ")] {
            assert!(!rest.at(now + 1500, vec![]));
            assert!(!rest.at(now + 1600, press(Key::Tab)));
            assert!(!rest.runs(now + 1700, text));
            assert!(!rest.at(now + 2300, vec![]));
            assert!(!rest.runs(now + 2400, press(Key::Enter)));
            now += 1500;
        }
    }

    #[test]
    fn a_search_field_takes_what_is_typed_and_runs_nothing_either() {
        let mut rest = quiet_window();
        rest.focus = FocusKind::Picker {
            searching: false,
            field_focused: false,
        };
        let passes = |rest: &mut Rest, ms, events: Vec<Event>| {
            rest.at(ms, events.clone());
            events.iter().all(|event| !rest.rest.drops(event))
        };
        assert!(passes(&mut rest, 1000, letter("a")));
        assert_eq!(rest.rest.says(), Some(Caution::Choose));
        // Its own keys, without a rest.
        for (at, own) in [Key::Backspace, Key::ArrowLeft, Key::Home, Key::Escape]
            .into_iter()
            .enumerate()
        {
            assert!(passes(&mut rest, 1010 + at as u64, press(own)), "{own:?}");
            assert_eq!(rest.rest.says(), Some(Caution::Choose));
        }
        assert!(passes(&mut rest, 1100, digit(Key::Space, " ")));
        assert!(passes(&mut rest, 1200, digit(Key::Num5, "5")));
        assert!(!rest.rest.runs());
        // "cd pro", Tab, Enter.
        assert!(rest.at(1300, press(Key::Tab)));
        assert!(rest.rest.drops(&key(Key::Tab, true)));
        assert!(!rest.runs(1400, press(Key::Enter)));
        assert!(!rest.at(1900, vec![]));
        assert!(!rest.at(2000, press(Key::ArrowDown)));
        assert!(rest.runs(2100, press(Key::Enter)));
        // What came too soon isn't for the field either.
        let mut rest = Rest::new();
        rest.focus = FocusKind::Picker {
            searching: false,
            field_focused: false,
        };
        assert!(rest.at(100, letter("a")));
        assert!(rest.rest.drops(&letter("a")[0]));
    }

    #[test]
    fn a_click_that_comes_too_soon_is_not_for_this_window() {
        let click = Event::PointerButton {
            pos: egui::Pos2::ZERO,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        };
        for (clicks, last_counts) in [
            (&[0, 299][..], false),
            (&[300], true),
            // A double-click.
            (&[250, 400], false),
            (&[250, 551], true),
        ] {
            let mut rest = Rest::new();
            rest.at(0, vec![]);
            for (i, at) in clicks.iter().enumerate() {
                rest.at(*at, vec![click.clone()]);
                let counts = last_counts && i == clicks.len() - 1;
                assert_eq!(rest.rest.drops(&click), !counts, "{clicks:?}");
            }
        }
    }

    /// People who type on without looking: words, signs, digits, mistakes, a
    /// line sent once or twice, a list completed with Tab, the caret at another
    /// place, a file saved, and pauses anywhere.
    /// The picker opens at any moment.
    #[test]
    fn who_types_on_without_looking_sends_nothing() {
        // Any numbers that are the same in every run.
        let mut state = 1u64;
        let mut below = |n: usize| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as usize % n
        };
        let mut looks = 0;
        let caret = at_the_caret();
        for run in 0..20_000 {
            let pace = [60, 160, 250, 400][run % 4];
            let pauses = [4, 10, 40][run % 3];
            let mut rest = quiet_window();
            if run % 2 == 0 {
                rest.focus = FocusKind::Picker {
                    searching: false,
                    field_focused: false,
                };
            }
            let mut now = 600;
            // What the window sees first may be a digit, or Enter, only of
            // somebody who is known to type.
            let mut known = run % 5 == 0;
            if known {
                rest = Rest::new();
                rest.rest = KeyRest::new(true);
                rest.at(0, vec![]);
            }
            let mut moved = false;
            for _ in 0..60 {
                let pause = if below(pauses) == 0 {
                    100 + below(5000)
                } else {
                    pace / 2 + below(pace)
                } as u64;
                let looked = now + pause.min(500);
                rest.at(looked, vec![]);
                if !rest.rest.resting {
                    looks += 1;
                }
                rest.at(now + pause, vec![]);
                now += pause + 1;
                let next = match below(44) {
                    0..=19 => letter(["a", "e", "n", "s"][below(4)]),
                    20..=25 => digit(Key::Space, " "),
                    26..=28 => letter([".", ",", "?", ")"][below(4)]),
                    29 | 30 => press([Key::Backspace, Key::Delete][below(2)]),
                    // The first key on purpose, and the selection moved on
                    // purpose, look the same.
                    31..=33 if known => {
                        let text = ["1", "2", "5"][below(3)];
                        digit(Key::from_name(text).unwrap(), text)
                    }
                    34..=37 if known && !moved => press(Key::Enter),
                    38 | 39 if known => press([Key::Tab, Key::ArrowUp][below(2)]),
                    40..=43 => caret[below(caret.len())].clone(),
                    _ => letter("t"),
                };
                let selects = matches!(
                    &next[0],
                    Event::Key { key, modifiers, .. } if moves(*key, *modifiers)
                );
                assert!(
                    selects || !rest.runs(now, next.clone()),
                    "run {run} at {now}: {next:?}"
                );
                if selects {
                    rest.at(now, next);
                    moved = !rest.rest.is_typing();
                } else {
                    moved = false;
                }
                known = true;
            }
        }
        assert!(looks > 100_000, "{looks}: the keyboard always rested");
    }

    #[test]
    fn a_held_key_keeps_the_keyboard_at_rest() {
        let mut rest = Rest::new();
        assert!(rest.at(0, vec![key(Key::Num1, true)]));
        // It repeats after a while.
        assert!(rest.at(700, vec![]));
        for ms in (720..3000).step_by(33) {
            assert!(rest.at(ms, vec![key(Key::Num1, true)]));
        }
        assert!(rest.at(3000, vec![key(Key::Num1, false)]));
        assert!(!rest.at(3500, vec![]));

        // It went down before the window had the focus, and nobody has told
        // the window. Only the system knows.
        let mut rest = Rest::new();
        rest.released = false;
        assert!(rest.at(0, vec![]));
        assert!(rest.at(660, vec![]));
        rest.released = true;
        assert!(!rest.at(700, vec![]));

        // A key that hangs doesn't make the window useless.
        let mut rest = Rest::new();
        rest.released = false;
        assert!(rest.at(0, vec![]));
        assert!(!rest.at(1000, vec![]));
    }

    #[test]
    fn the_rest_begins_with_the_focus() {
        let mut rest = Rest::new();
        rest.focused = false;
        assert!(rest.at(0, vec![]));
        assert!(rest.at(5000, vec![]));
        assert_eq!(rest.rest.next_pass(), None, "nothing to wait for");
        rest.focused = true;
        assert!(rest.at(6000, vec![Event::WindowFocused(true)]));
        assert!(rest.at(6400, vec![]));
        assert!(!rest.at(6500, vec![]));
    }

    #[test]
    fn a_key_that_goes_down_here_is_as_good_as_the_focus() {
        let mut rest = Rest::new();
        rest.focused = false;
        assert!(rest.at(0, vec![]));
        assert!(rest.at(1000, vec![key(Key::A, true)]));
        assert_eq!(rest.rest.next_pass(), Some(QUIET));
        assert!(rest.at(1100, vec![key(Key::A, false)]));
        assert!(rest.at(1500, vec![]));
        assert!(!rest.at(1600, vec![]));

        // Until the focus is known to be elsewhere. What goes up then says
        // nothing.
        let mut rest = Rest::new();
        assert!(rest.at(0, vec![key(Key::A, true)]));
        rest.focused = false;
        let lost = vec![Event::WindowFocused(false), key(Key::A, false)];
        assert!(rest.at(100, lost));
        assert!(rest.at(5000, vec![]));
        assert_eq!(rest.rest.next_pass(), None);
    }
}
