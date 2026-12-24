//! X11: which window has the focus, the keystrokes for copy and paste, the
//! last highlighted text, and what the clipboard offers.
//!
//! X11 names only the focused window. Fields inside it look alike, and no
//! app reports its live selection, so a selection is read again by copying
//! it a second time.
//!
//! Each call opens its own connection. For a keystroke that is part of the
//! safety: the server is grabbed, and the end of the connection releases it
//! whatever happens.

mod keymap;
mod targets;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use arboard::{GetExtLinux, LinuxClipboardKind};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::{ReplyError, ReplyOrIdError};
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ConnectionExt as _, CreateWindowAux, ModMask, Window, WindowClass, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT,
};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::selection::{is_editor_with_terminal, is_remote_desktop, is_terminal};
use super::{Chord, ChordResult, Gestures, NoWrite, RichClipboard};
use crate::error::TranslateError;
use keymap::{Beyond, Key, Keymap};
use targets::Offer;

fn failed(doing: &str, error: impl std::fmt::Display) -> TranslateError {
    TranslateError::Internal(format!("X11: {doing}: {error}"))
}

fn connect() -> Result<(RustConnection, usize), TranslateError> {
    x11rb::connect(None).map_err(|error| failed("connecting", error))
}

const NO_SERVER: &str = "clipt9n can't connect to the X server, so it can't read a selection";
const NO_KEYSTROKES: &str =
    "this X server doesn't let apps send keystrokes (no XTEST or XKB), so clipt9n can't read a selection";
const NO_KEYS: &str =
    "the keyboard layout has no keys for Ctrl+C and Ctrl+V, so clipt9n can't read or replace a selection";

/// Whether there is a server, and one that takes keystrokes from an app.
pub(super) fn ensure_usable() -> Result<(), TranslateError> {
    let (conn, _) = connect().map_err(|error| {
        tracing::warn!(%error, "no X server");
        TranslateError::SelectionUnsupported(NO_SERVER)
    })?;
    ensure_extensions(&conn)
}

fn ensure_extensions(conn: &RustConnection) -> Result<(), TranslateError> {
    for name in [xkb::X11_EXTENSION_NAME, xtest::X11_EXTENSION_NAME] {
        let found = conn
            .extension_information(name)
            .map_err(|error| failed("asking for extensions", error))?;
        if found.is_none() {
            return Err(TranslateError::SelectionUnsupported(NO_KEYSTROKES));
        }
    }
    Ok(())
}

/// A focused window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Focus {
    window: Window,
    /// The part of the window's id that all windows of its app share.
    client: u32,
}

impl Focus {
    pub(super) fn app_key(&self) -> u64 {
        self.client.into()
    }
}

/// The part of a resource id that names the client it belongs to.
fn client_of(conn: &RustConnection, resource: u32) -> u32 {
    resource & !conn.setup().resource_id_mask
}

fn focus(conn: &RustConnection) -> Result<Option<Focus>, ReplyError> {
    let window = conn.get_input_focus()?.reply()?.focus;
    // Nothing, or whatever is under the pointer (`PointerRoot`).
    if window <= 1 {
        return Ok(None);
    }
    Ok(Some(Focus {
        window,
        client: client_of(conn, window),
    }))
}

pub(super) fn focused() -> Option<Focus> {
    let (conn, _) = connect().ok()?;
    focus(&conn).ok()?
}

/// What the window manager's panels leave free of the root window, as
/// `[left, top, right, bottom]`.
pub(super) fn work_area() -> Option<[i32; 4]> {
    let (conn, screen) = connect().ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let numbers = |name: &[u8]| -> Option<Vec<u32>> {
        let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
        let property = conn.get_property(false, root, atom, AtomEnum::CARDINAL, 0, 1024);
        let property = property.ok()?.reply().ok()?;
        let numbers = property.value32()?.collect();
        Some(numbers)
    };
    let desktop = numbers(b"_NET_CURRENT_DESKTOP").and_then(|d| d.first().copied());
    area_of(&numbers(b"_NET_WORKAREA")?, desktop.unwrap_or(0))
}

/// `areas` holds x, y, width and height for each desktop, or only once.
fn area_of(areas: &[u32], desktop: u32) -> Option<[i32; 4]> {
    let mut each = areas.chunks_exact(4);
    let first = each.clone().next();
    let area = each.nth(usize::try_from(desktop).ok()?).or(first)?;
    let end = |start: u32, length: u32| i32::try_from(start.checked_add(length)?).ok();
    let (left, top) = (i32::try_from(area[0]).ok()?, i32::try_from(area[1]).ok()?);
    Some([left, top, end(area[0], area[2])?, end(area[1], area[3])?])
}

// --------------------------------------------------------------------
// Keys
// --------------------------------------------------------------------

/// One bit per keycode, as in `QueryKeymap`.
type Keys = [u8; 32];

/// A stuck key must not block every shortcut.
static WATCHED: Mutex<Watched> = Mutex::new(Watched {
    stuck: [0; 32],
    suspected: [0; 32],
});

/// Keys that were down at some time and at every look since.
struct Watched {
    /// At the start of the app, or during two waits for the keys.
    stuck: Keys,
    /// At the end of one such wait. The user may just have been slow.
    suspected: Keys,
}

impl Watched {
    /// Whether a key is down that isn't stuck.
    fn any_held(&mut self, down: &Keys) -> bool {
        let mut held = false;
        for (at, down) in down.iter().enumerate() {
            self.stuck[at] &= down;
            self.suspected[at] &= down;
            held |= down & !self.stuck[at] != 0;
        }
        held
    }

    /// A wait for the keys was in vain. `down` is without the modifiers.
    fn waited_in_vain(&mut self, down: &Keys) {
        for (at, down) in down.iter().enumerate() {
            self.stuck[at] |= self.suspected[at] & down;
            self.suspected[at] = *down;
        }
    }
}

fn is_down(keys: &Keys, code: u8) -> bool {
    keys[usize::from(code / 8)] >> (code % 8) & 1 == 1
}

fn lift(keys: &mut Keys, code: u8) {
    keys[usize::from(code / 8)] &= !(1 << (code % 8));
}

/// Remember the keys that are down now, at the start of the app.
pub(super) fn note_stuck_keys() {
    let down = down_but_modifiers().map(|(_, others)| others);
    let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    watched.stuck = down.unwrap_or_default();
}

pub(super) fn held_keys_are_stuck() -> bool {
    let Ok((down, others)) = down_but_modifiers() else {
        return false;
    };
    let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    watched.waited_in_vain(&others);
    !watched.any_held(&down)
}

/// The keys that are down, all of them and without the modifiers. Those
/// never count as stuck: they would change what a synthetic keystroke means.
fn down_but_modifiers() -> Result<(Keys, Keys), TranslateError> {
    let (conn, _) = connect()?;
    let asking = |error: ReplyError| failed("asking for the keys", error);
    let down = keys_down(&conn).map_err(asking)?;
    let modifiers = conn
        .get_modifier_mapping()
        .map_err(ReplyError::from)
        .and_then(|cookie| cookie.reply())
        .map_err(asking)?;
    let mut others = down;
    for code in modifiers.keycodes {
        lift(&mut others, code);
    }
    Ok((down, others))
}

fn keys_down(conn: &RustConnection) -> Result<Keys, ReplyError> {
    Ok(conn.query_keymap()?.reply()?.keys)
}

/// Whether a key is down that isn't stuck.
fn any_held(down: &Keys) -> bool {
    let mut watched = WATCHED.lock().unwrap_or_else(|e| e.into_inner());
    watched.any_held(down)
}

/// No key at all may be down: as long as the shortcut's own key is, its
/// grab swallows synthetic keystrokes too. Without an answer nothing is
/// known to be up.
pub(super) fn keys_released() -> bool {
    let released = || -> Result<bool, ReplyError> {
        let Ok((conn, _)) = connect() else {
            return Ok(false);
        };
        Ok(!any_held(&keys_down(&conn)?))
    };
    released().unwrap_or(false)
}

/// Whether the user has pressed a key, and it isn't Esc. Without an answer
/// nobody has.
pub(super) fn is_typing() -> bool {
    const XK_ESCAPE: u32 = 0xff1b;
    let typing = || -> Result<bool, ReplyError> {
        let Ok((conn, _)) = connect() else {
            return Ok(false);
        };
        let down = keys_down(&conn)?;
        let (first, last) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let map = conn
            .get_keyboard_mapping(first, last - first + 1)?
            .reply()?;
        let esc = (first..=last)
            .zip(map.keysyms.chunks(map.keysyms_per_keycode.max(1).into()))
            .any(|(code, symbols)| is_down(&down, code) && symbols.contains(&XK_ESCAPE));
        Ok(!esc && any_held(&down))
    };
    typing().unwrap_or(false)
}

/// Modifiers that would turn `Ctrl+C` into another shortcut. Caps Lock
/// (`LOCK`) and Num Lock (`M2`) don't.
fn changes_shortcuts(mods: ModMask) -> bool {
    let others = ModMask::SHIFT | ModMask::CONTROL | ModMask::M1 | ModMask::M4 | ModMask::M5;
    u16::from(mods) & u16::from(others) != 0
}

/// While this lives, no other program is served: the focus, the keys and
/// the keymap stay what they were read as. Dropping it, also during a
/// panic, puts the layout back and lets the others go on.
///
/// Only this connection may be used meanwhile. A request on any other one
/// would wait for the grab forever.
struct ServerGrab<'c> {
    conn: &'c RustConnection,
    switched_from: Option<xkb::Group>,
}

impl<'c> ServerGrab<'c> {
    fn new(conn: &'c RustConnection) -> Result<Self, ReplyError> {
        conn.grab_server()?.ignore_error();
        Ok(Self {
            conn,
            switched_from: None,
        })
    }

    fn lock_layout(&self, layout: xkb::Group) -> Result<(), ReplyError> {
        let none = ModMask::from(0u16);
        self.conn
            .xkb_latch_lock_state(
                xkb::ID::USE_CORE_KBD.into(),
                none,
                none,
                true,
                layout,
                none,
                false,
                0,
            )?
            .ignore_error();
        Ok(())
    }

    fn switch_layout(&mut self, to: u8, back_to: xkb::Group) -> Result<(), ReplyError> {
        self.switched_from = Some(back_to);
        self.lock_layout(xkb::Group::from(to))
    }
}

impl Drop for ServerGrab<'_> {
    fn drop(&mut self) {
        // Nothing can be done about a failure here: then the connection is
        // gone, and the grab with it.
        if let Some(layout) = self.switched_from {
            let _ = self.lock_layout(layout);
        }
        if let Ok(ungrabbed) = self.conn.ungrab_server() {
            ungrabbed.ignore_error();
        }
        let _ = self.conn.sync();
    }
}

fn press(conn: &RustConnection, event: u8, code: u8) -> Result<(), ReplyError> {
    conn.xtest_fake_input(event, code, CURRENT_TIME, NONE, 0, 0, 0)?
        .ignore_error();
    Ok(())
}

/// The keymap of the keyboard that spoke last.
fn current_keymap(conn: &RustConnection) -> Result<Keymap, ReplyError> {
    let none = xkb::MapPart::from(0u16);
    let reply = conn
        .xkb_get_map(
            xkb::ID::USE_CORE_KBD.into(),
            xkb::MapPart::KEY_SYMS,
            none,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            xkb::VMod::from(0u16),
            0,
            0,
            0,
            0,
            0,
            0,
        )?
        .reply()?;
    let keys = reply.map.syms_rtrn.unwrap_or_default();
    let keys = keys.iter().map(|key| Key {
        // Layout by layout, `width` symbols each, the unshifted one first.
        symbols: (0..usize::from(key.group_info & 0x0f))
            .map(|layout| layout * usize::from(key.width))
            .map(|at| key.syms.get(at).copied().unwrap_or(NONE))
            .collect(),
        beyond: Beyond::from_group_info(key.group_info),
    });
    Ok(Keymap {
        first: reply.first_key_sym,
        keys: keys.collect(),
    })
}

/// Send `chord` to the focused window, if that is still `expected` and no
/// key is held. All of it is one step for every other program.
pub(super) fn send(chord: Chord, expected: Option<&Focus>) -> Result<ChordResult, TranslateError> {
    let (conn, _) = connect()?;
    let asking = |error: ReplyError| failed("sending a keystroke", error);
    // Everything that isn't needed inside the grab comes before it.
    ensure_extensions(&conn)?;
    let supported = conn
        .xkb_use_extension(1, 0)
        .map_err(ReplyError::from)
        .and_then(|cookie| cookie.reply())
        .map_err(asking)?
        .supported;
    if !supported {
        return Err(TranslateError::SelectionUnsupported(NO_KEYSTROKES));
    }
    send_grabbed(&conn, chord, expected)
        .map_err(asking)?
        .ok_or(TranslateError::SelectionUnsupported(NO_KEYS))
}

/// `None`: the keymap has no keys for it.
fn send_grabbed(
    conn: &RustConnection,
    chord: Chord,
    expected: Option<&Focus>,
) -> Result<Option<ChordResult>, ReplyError> {
    let mut grab = ServerGrab::new(conn)?;
    if expected.is_some() && focus(conn)?.as_ref() != expected {
        return Ok(Some(ChordResult::FocusChanged));
    }
    let down = keys_down(conn)?;
    if any_held(&down) {
        return Ok(Some(ChordResult::KeysHeld));
    }
    // Synthetic keys come from a keyboard of their own, which may have
    // another keymap, and the server turns to it at its first event. No app
    // sees the release of a key that is up, but from here on state and
    // keymap are those that the keystroke will be read with.
    let setup = conn.setup();
    let idle = (setup.min_keycode..=setup.max_keycode).find(|code| !is_down(&down, *code));
    if let Some(idle) = idle {
        press(conn, KEY_RELEASE_EVENT, idle)?;
    }
    let state = conn.xkb_get_state(xkb::ID::USE_CORE_KBD.into())?.reply()?;
    if changes_shortcuts(state.mods) {
        // Sticky keys: nothing is pressed, but the next key would count
        // as pressed together with it.
        return Ok(Some(ChordResult::KeysHeld));
    }
    let active = usize::from(u8::from(state.group));
    let Some(keys) = keymap::stroke(&current_keymap(conn)?, active, chord) else {
        return Ok(None);
    };
    if let Some(layout) = keys.switch_to {
        // Back to the locked layout, not to the effective one, which also
        // counts a layout that is only on while its key is held.
        grab.switch_layout(layout, state.locked_group)?;
    }
    press(conn, KEY_PRESS_EVENT, keys.control)?;
    press(conn, KEY_PRESS_EVENT, keys.letter)?;
    press(conn, KEY_RELEASE_EVENT, keys.letter)?;
    press(conn, KEY_RELEASE_EVENT, keys.control)?;
    Ok(Some(ChordResult::Sent))
}

// --------------------------------------------------------------------
// The focused app
// --------------------------------------------------------------------

/// Keystrokes that are harmless in the focused app.
pub(super) fn gestures() -> Gestures {
    let Ok((conn, _)) = connect() else {
        return Gestures::Neither;
    };
    match focus(&conn) {
        Ok(Some(focus)) => gestures_for(&wm_class(&conn, &focus).unwrap_or_default()),
        // Whichever window gets the keys, it can't be checked.
        Ok(None) | Err(_) => Gestures::Neither,
    }
}

fn gestures_for(names: &[String]) -> Gestures {
    if names.iter().any(|name| is_terminal(name)) {
        // Ctrl+C interrupts whatever runs there.
        Gestures::Neither
    } else if names.is_empty() || names.iter().any(|name| is_remote_desktop(name)) {
        // An app without a name may be a terminal, too.
        Gestures::CopyOnly(NoWrite::Unsafe)
    } else if names.iter().any(|name| is_editor_with_terminal(name)) {
        Gestures::CopyOnly(NoWrite::BuiltInTerminal)
    } else {
        Gestures::CopyAndPaste
    }
}

/// How deep a toolkit may nest the window that takes the keys.
const MAX_DEPTH: usize = 16;

/// Instance and class name of the app. Only its top window has them, and
/// the focus may be in a window inside it.
fn wm_class(conn: &RustConnection, focus: &Focus) -> Result<Vec<String>, ReplyError> {
    let mut window = focus.window;
    for _ in 0..MAX_DEPTH {
        let class = conn
            .get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::ANY, 0, 256)?
            .reply()?
            .value;
        let names: Vec<String> = class
            .split(|byte| *byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .collect();
        if !names.is_empty() {
            return Ok(names);
        }
        window = conn.query_tree(window)?.reply()?.parent;
        // The window manager's frame says nothing about the app.
        if window == NONE || client_of(conn, window) != focus.client {
            break;
        }
    }
    Ok(Vec::new())
}

/// The text highlighted last (`PRIMARY`), if the focused app highlighted
/// it. It need not be selected any more.
pub(super) fn highlighted_text() -> Option<String> {
    let (conn, _) = connect().ok()?;
    let focus = focus(&conn).ok()??;
    let owner = conn.get_selection_owner(AtomEnum::PRIMARY.into()).ok()?;
    let owner = owner.reply().ok()?.owner;
    if owner == NONE || client_of(&conn, owner) != focus.client {
        return None;
    }
    // Reading below waits four seconds for each kind of text.
    if matches!(offer_of("PRIMARY"), Owner::Silent) {
        return None;
    }
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let text = clipboard
        .get()
        .clipboard(LinuxClipboardKind::Primary)
        .text()
        .ok()?;
    (!text.trim().is_empty() && !is_masked(&text)).then_some(text)
}

/// What a password field shows.
fn is_masked(text: &str) -> bool {
    text.trim().chars().all(|c| matches!(c, '●' | '•' | '*'))
}

// --------------------------------------------------------------------
// The clipboard
// --------------------------------------------------------------------

/// How long an owner may take to name its formats.
const TARGETS_TIMEOUT: Duration = Duration::from_secs(1);
const TARGETS_POLL: Duration = Duration::from_millis(1);

/// Whether the clipboard belongs to another app than the one `at` which it
/// was copied.
pub(super) fn clipboard_is_foreign(at: &Focus) -> bool {
    let Ok((conn, _)) = connect() else {
        return false;
    };
    clipboard_owner().is_some_and(|owner| owner != NONE && client_of(&conn, owner) != at.client)
}

/// The window that owns the clipboard. It changes as soon as another app
/// copies.
pub(super) fn clipboard_owner() -> Option<u32> {
    let owner = |conn: &RustConnection| -> Result<u32, ReplyError> {
        let clipboard = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        Ok(conn.get_selection_owner(clipboard)?.reply()?.owner)
    };
    let (conn, _) = connect().ok()?;
    owner(&conn).ok()
}

/// What the owner of a selection (in X11's sense) says about it.
enum Owner {
    None,
    Offers(Vec<String>),
    /// It is too old for the question.
    Refuses,
    /// It is busy or hangs.
    Silent,
}

fn offer_of(selection: &str) -> Owner {
    ask_owner(selection).unwrap_or_else(|error| {
        tracing::debug!(%error, selection, "couldn't ask for the formats");
        Owner::Silent
    })
}

/// `None`: what there is can't be told.
fn offer() -> Option<Offer> {
    match offer_of("CLIPBOARD") {
        Owner::None => Some(Offer::Nothing),
        Owner::Offers(targets) => Some(targets::classify(&targets)),
        Owner::Refuses => None,
        // There is something, and it can't be read now.
        Owner::Silent => Some(Offer::Other),
    }
}

fn ask_owner(selection: &str) -> Result<Owner, ReplyOrIdError> {
    let Ok((conn, screen)) = connect() else {
        return Ok(Owner::None);
    };
    let atom = |name: &[u8]| -> Result<u32, ReplyError> {
        Ok(conn.intern_atom(false, name)?.reply()?.atom)
    };
    let selection = atom(selection.as_bytes())?;
    let targets = atom(b"TARGETS")?;
    let answer = atom(b"CLIPT9N_TARGETS")?;
    if conn.get_selection_owner(selection)?.reply()?.owner == NONE {
        return Ok(Owner::None);
    }
    // The answer arrives as a property of this window, which goes away
    // with the connection.
    let window = conn.generate_id()?;
    conn.create_window(
        0,
        window,
        conn.setup().roots[screen].root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new(),
    )?
    .check()?;
    conn.convert_selection(window, selection, targets, answer, CURRENT_TIME)?
        .check()?;
    let deadline = Instant::now() + TARGETS_TIMEOUT;
    let property = loop {
        match conn.poll_for_event()? {
            Some(Event::SelectionNotify(event)) if event.requestor == window => {
                break event.property;
            }
            Some(_) => {}
            None if Instant::now() >= deadline => return Ok(Owner::Silent),
            None => std::thread::sleep(TARGETS_POLL),
        }
    };
    if property == NONE {
        return Ok(Owner::Refuses);
    }
    let reply = conn
        .get_property(true, window, property, NONE, 0, 1024)?
        .reply()?;
    let Some(atoms) = reply.value32() else {
        return Ok(Owner::Refuses);
    };
    let asked: Result<Vec<_>, _> = atoms.map(|atom| conn.get_atom_name(atom)).collect();
    let mut names = Vec::new();
    for cookie in asked? {
        let name = cookie.reply()?.name;
        names.push(String::from_utf8_lossy(&name).into_owned());
    }
    Ok(Owner::Offers(names))
}

/// Whether text or a picture is all that the clipboard holds.
pub(super) fn clipboard_is_plain() -> Option<bool> {
    offer().map(|offer| matches!(offer, Offer::Nothing | Offer::Text | Offer::Picture))
}

pub(super) fn clipboard_answers() -> bool {
    !matches!(offer_of("CLIPBOARD"), Owner::Silent)
}

/// `Some(false)`: something is there, also if it can't be read.
pub(super) fn clipboard_is_empty() -> Option<bool> {
    match offer_of("CLIPBOARD") {
        Owner::None => Some(true),
        Owner::Offers(targets) => Some(targets::classify(&targets) == Offer::Nothing),
        Owner::Refuses | Owner::Silent => Some(false),
    }
}

const TEXT: &str = "text/plain";
const HTML: &str = "text/html";

/// Text with its HTML, if that is all that would be lost.
pub(super) fn snapshot_formatted_text() -> Option<RichClipboard> {
    if offer()? != Offer::Formatted {
        return None;
    }
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let text = clipboard.get_text().ok()?;
    let html = clipboard.get().html().ok()?;
    Some(RichClipboard(vec![
        (TEXT.into(), text.into_bytes()),
        (HTML.into(), html.into_bytes()),
    ]))
}

pub(super) fn restore_formatted_text(saved: &RichClipboard) -> Result<(), TranslateError> {
    let part = |name: &str| {
        let part = saved.0.iter().find(|(format, _)| format == name);
        part.map(|(_, bytes)| String::from_utf8_lossy(bytes))
            .ok_or_else(|| TranslateError::Internal(format!("no {name} to put back")))
    };
    let (text, html) = (part(TEXT)?, part(HTML)?);
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_html(html, Some(text)))
        .map_err(|error| {
            TranslateError::InvalidClipboard(format!("restoring HTML to clipboard: {error}"))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gestures_of(names: &[&str]) -> Gestures {
        let names: Vec<String> = names.iter().map(|name| name.to_string()).collect();
        gestures_for(&names)
    }

    #[test]
    fn the_work_area_is_that_of_the_current_desktop() {
        let two = [0, 0, 1366, 728, 40, 30, 1326, 738];
        assert_eq!(area_of(&two, 0), Some([0, 0, 1366, 728]));
        assert_eq!(area_of(&two, 1), Some([40, 30, 1366, 768]));
        assert_eq!(area_of(&two[..4], 3), Some([0, 0, 1366, 728]));
        assert_eq!(area_of(&two[..3], 0), None);
        assert_eq!(area_of(&[0, 0, u32::MAX, 1], 0), None);
        assert_eq!(area_of(&[9, 0, u32::MAX, 1], 0), None);
    }

    #[test]
    fn the_apps_name_decides_which_keys_it_gets() {
        let terminals: [&[&str]; 9] = [
            &["xterm", "XTerm"],
            &["gnome-terminal-server", "Gnome-terminal"],
            &["konsole", "konsole"],
            &["kitty", "kitty"],
            &["Alacritty", "Alacritty"],
            &["st-256color", "st-256color"],
            &["org.wezfurlong.wezterm", "org.wezfurlong.wezterm"],
            &["hyper", "Hyper"],
            &["tabby", "tabby"],
        ];
        for names in terminals {
            assert_eq!(gestures_of(names), Gestures::Neither, "{names:?}");
        }
        let editors: [&[&str]; 6] = [
            &["code", "Code"],
            &["code - insiders", "Code - Insiders"],
            &["jetbrains-idea-ce", "jetbrains-idea-ce"],
            &["kate", "kate"],
            &["dev.zed.Zed", "dev.zed.Zed"],
            &["emacs", "Emacs"],
        ];
        for names in editors {
            assert_eq!(
                gestures_of(names),
                Gestures::CopyOnly(NoWrite::BuiltInTerminal),
                "{names:?}"
            );
        }
        let others: [&[&str]; 5] = [
            &["google-chrome", "Google-chrome"],
            &["Navigator", "firefox"],
            &["slack", "Slack"],
            &["gedit", "Gedit"],
            &["libreoffice", "libreoffice-writer"],
        ];
        for names in others {
            assert_eq!(gestures_of(names), Gestures::CopyAndPaste, "{names:?}");
        }
        assert_eq!(gestures_of(&[]), Gestures::CopyOnly(NoWrite::Unsafe));
    }

    #[test]
    fn a_password_fields_dots_are_no_text() {
        assert!(is_masked("●●●●●"));
        assert!(is_masked("••••\n"));
        assert!(is_masked("****"));
        assert!(!is_masked("**bold**"));
    }

    #[test]
    fn a_stuck_key_counts_again_once_it_came_up() {
        let keys = |codes: &[u8]| {
            let mut keys = Keys::default();
            for code in codes {
                keys[usize::from(code / 8)] |= 1 << (code % 8);
            }
            keys
        };
        let at_the_start = |codes| Watched {
            stuck: keys(codes),
            suspected: keys(&[]),
        };
        let mut watched = at_the_start(&[30, 200]);
        assert!(!watched.any_held(&keys(&[])) && !watched.any_held(&keys(&[])));

        let mut watched = at_the_start(&[30, 200]);
        assert!(!watched.any_held(&keys(&[30, 200])));
        assert!(watched.any_held(&keys(&[30, 54])), "another key");
        assert!(!watched.any_held(&keys(&[30])));
        assert!(
            watched.any_held(&keys(&[30, 200])),
            "200 came up in between"
        );

        // Later: held at the end of a wait, and through all
        // of the next one.
        let mut watched = at_the_start(&[]);
        watched.waited_in_vain(&keys(&[54]));
        assert!(watched.any_held(&keys(&[54])), "it may just be slow");
        watched.waited_in_vain(&keys(&[54, 30]));
        assert!(!watched.any_held(&keys(&[54])));
        assert!(watched.any_held(&keys(&[54, 30])), "30 is new");
        assert!(!watched.any_held(&keys(&[])));

        let mut watched = at_the_start(&[]);
        watched.waited_in_vain(&keys(&[54]));
        assert!(!watched.any_held(&keys(&[])), "it came up");
        watched.waited_in_vain(&keys(&[54]));
        assert!(watched.any_held(&keys(&[54])));
    }

    #[test]
    fn only_shortcut_modifiers_get_in_the_way() {
        let lock = ModMask::LOCK | ModMask::M2 | ModMask::M3;
        assert!(!changes_shortcuts(lock));
        for held in [
            ModMask::SHIFT,
            ModMask::CONTROL,
            ModMask::M1,
            ModMask::M4,
            ModMask::M5,
        ] {
            assert!(changes_shortcuts(held | lock));
        }
    }

    /// Needs a display with nothing else going on, like the tests in
    /// `tests/x11_selection.rs`.
    #[test]
    fn a_panic_during_a_keystroke_frees_the_server() {
        const NAME: &str = "a_panic_during_a_keystroke_frees_the_server";
        if std::env::var("CLIPT9N_DESKTOP_TESTS").as_deref() != Ok("1") {
            println!("X11: SKIPPED {NAME}, CLIPT9N_DESKTOP_TESTS is not 1");
            return;
        }
        println!("X11: RAN {NAME}");
        let set_layouts = |layouts| {
            let mut setxkbmap = std::process::Command::new("setxkbmap");
            let status = setxkbmap.args(["-layout", layouts]).status();
            assert!(status.expect("setxkbmap is installed").success());
        };
        set_layouts("us,ru");
        let (conn, _) = connect().unwrap();
        conn.xkb_use_extension(1, 0).unwrap().reply().unwrap();
        let locked = || {
            let state = conn.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).unwrap();
            u8::from(state.reply().unwrap().locked_group)
        };
        let russian = ServerGrab::new(&conn).unwrap();
        russian.lock_layout(xkb::Group::M2).unwrap();
        drop(russian);
        assert_eq!(locked(), 1);

        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut grab = ServerGrab::new(&conn).unwrap();
            grab.switch_layout(0, xkb::Group::M2).unwrap();
            assert_eq!(locked(), 0);
            panic!("in the middle of a keystroke");
        }));
        assert!(caught.is_err());

        // The connection is still open, so only the guard can have done it.
        let (done, answered) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (other, _) = connect().unwrap();
            other.sync().unwrap();
            let _ = done.send(());
        });
        answered
            .recv_timeout(Duration::from_secs(20))
            .expect("the server is still grabbed");
        assert_eq!(locked(), 1, "the user's layout is back");
        set_layouts("us");
    }
}
