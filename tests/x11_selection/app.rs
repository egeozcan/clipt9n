//! A small X11 app: two windows with two text fields each. It selects,
//! copies and pastes like a toolkit does, and writes down every key.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

pub const PATIENCE: Duration = Duration::from_secs(20);

/// Wait for something that another program does.
#[track_caller]
pub fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub fn atom(conn: &RustConnection, name: &str) -> Atom {
    let cookie = conn.intern_atom(false, name.as_bytes()).unwrap();
    cookie.reply().unwrap().atom
}

/// What a keymap says, read like an app reads it.
#[derive(Debug)]
pub struct Symbols {
    first: u8,
    keys: Vec<xkb::KeySymMap>,
}

impl Symbols {
    pub fn read(conn: &RustConnection) -> Self {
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
                0u16.into(),
                0,
                0,
                0,
                0,
                0,
                0,
            )
            .unwrap()
            .reply()
            .unwrap();
        Self {
            first: reply.first_key_sym,
            keys: reply.map.syms_rtrn.unwrap(),
        }
    }

    /// The unshifted symbol of a key in a layout. A key with fewer layouts
    /// wraps around, which is what every layout in these tests asks for.
    pub fn unshifted(&self, code: u8, layout: usize) -> u32 {
        let key = &self.keys[usize::from(code - self.first)];
        let layouts = usize::from(key.group_info & 0x0f);
        if layouts == 0 {
            return NONE;
        }
        key.syms[layout % layouts * usize::from(key.width)]
    }
}

#[derive(Clone, Debug, Default)]
pub struct Field {
    pub text: String,
    pub selected: Range<usize>,
}

impl Field {
    pub fn selection(&self) -> &str {
        &self.text[self.selected.clone()]
    }

    fn insert(&mut self, text: &str) {
        self.text.replace_range(self.selected.clone(), text);
        let caret = self.selected.start + text.len();
        self.selected = caret..caret;
    }
}

/// One key as the app understood it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pressed {
    pub window: usize,
    pub code: u8,
    /// `ctrl+c`, `x`, `U6d3`.
    pub meaning: String,
}

type Formats = Vec<(&'static str, Vec<u8>)>;

#[derive(Default)]
pub struct State {
    pub fields: [[Field; 2]; 2],
    /// The field with the caret, per window.
    pub active: [usize; 2],
    pub pressed: Vec<Pressed>,
    /// HTML that a copy carries next to the text.
    pub html: Option<&'static str>,
    pub clipboard: Formats,
    pub primary: Formats,
    /// Answer a request for any format with the first one, like `xclip`.
    pub careless: bool,
    /// Say yes to a request for any format, but give nothing for those that
    /// aren't there, like Qt.
    pub agreeable: bool,
    /// Offer this format, but then don't have it.
    pub loses: Option<&'static str>,
    /// Answer nothing at all.
    pub silent: bool,
    /// How long an answer takes.
    pub answer_takes: Duration,
    /// How long a copy takes.
    pub copy_takes: Duration,
    /// A copy without a selection takes the caret's line, like CodeMirror.
    pub copies_caret_line: bool,
}

pub struct App {
    pub conn: Arc<RustConnection>,
    pub windows: [Window; 2],
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl App {
    /// Two windows of `class` on the screen, the first one focused, with
    /// "Guten Morgen" selected in its first field.
    pub fn start(class: &str) -> Self {
        let (conn, screen) = x11rb::connect(None).expect("an X server");
        let screen = conn.setup().roots[screen].clone();
        conn.xkb_use_extension(1, 0).unwrap().reply().unwrap();
        let events = xkb::EventType::NEW_KEYBOARD_NOTIFY | xkb::EventType::MAP_NOTIFY;
        conn.xkb_select_events(
            xkb::ID::USE_CORE_KBD.into(),
            0u16.into(),
            events,
            0xffu16.into(),
            0xffu16.into(),
            &xkb::SelectEventsAux::new(),
        )
        .unwrap()
        .check()
        .unwrap();
        let windows = [0, 1].map(|n| {
            let window = conn.generate_id().unwrap();
            conn.create_window(
                COPY_DEPTH_FROM_PARENT,
                window,
                screen.root,
                10 + 220 * n,
                10,
                200,
                100,
                0,
                WindowClass::INPUT_OUTPUT,
                0,
                &CreateWindowAux::new()
                    // No window manager has to agree to anything.
                    .override_redirect(1)
                    .event_mask(EventMask::KEY_PRESS | EventMask::STRUCTURE_NOTIFY),
            )
            .unwrap();
            let name = format!("{class}\0{class}\0");
            conn.change_property8(
                PropMode::REPLACE,
                window,
                AtomEnum::WM_CLASS,
                AtomEnum::STRING,
                name.as_bytes(),
            )
            .unwrap();
            conn.map_window(window).unwrap().check().unwrap();
            window
        });
        let conn = Arc::new(conn);
        let state = Arc::new(Mutex::new(State::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let mut client = Client {
                symbols: Symbols::read(&conn),
                conn: Arc::clone(&conn),
                windows,
                state: Arc::clone(&state),
                paste: atom(&conn, "TEST_PASTE"),
                clipboard: atom(&conn, "CLIPBOARD"),
                targets: atom(&conn, "TARGETS"),
                utf8: atom(&conn, "UTF8_STRING"),
            };
            let stop = Arc::clone(&stop);
            move || {
                while !stop.load(Ordering::Relaxed) {
                    match client.conn.poll_for_event().unwrap() {
                        Some(event) => client.handle(event),
                        None => std::thread::sleep(Duration::from_millis(1)),
                    }
                }
            }
        });
        let app = Self {
            conn,
            windows,
            state,
            stop,
            thread: Some(thread),
        };
        app.focus(0);
        app.select(0, 0, "Guten Morgen");
        app
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Give the focus to a window, and wait until it has it.
    pub fn focus(&self, window: usize) {
        until("the window gets the focus", || {
            self.try_focus(window);
            let focus = self.conn.get_input_focus().unwrap().reply().unwrap();
            focus.focus == self.windows[window]
        });
    }

    pub fn try_focus(&self, window: usize) {
        self.conn
            .set_input_focus(InputFocus::PARENT, self.windows[window], CURRENT_TIME)
            .unwrap()
            .ignore_error();
        self.conn.flush().unwrap();
    }

    /// Fill a field with `text`, all of it selected. Like the toolkits, it
    /// announces that as `PRIMARY`, which keeps what it had if nothing is
    /// selected.
    pub fn select(&self, window: usize, field: usize, text: &str) {
        self.put(window, field, text, 0..text.len());
        if !text.is_empty() {
            self.own_primary(text);
        }
    }

    /// Fill a field with `text`, with the caret in the middle of it.
    pub fn only_caret(&self, window: usize, field: usize, text: &str) {
        self.put(window, field, text, text.len() / 2..text.len() / 2);
    }

    fn put(&self, window: usize, field: usize, text: &str, selected: Range<usize>) {
        let mut state = self.state();
        state.active[window] = field;
        state.fields[window][field] = Field {
            text: text.into(),
            selected,
        };
    }

    /// Highlight something with the mouse.
    pub fn own_primary(&self, text: &str) {
        self.state().primary = vec![("UTF8_STRING", text.as_bytes().to_vec())];
        self.own(AtomEnum::PRIMARY.into());
    }

    /// Put something on the clipboard, as another app would.
    pub fn own_clipboard(&self, formats: Formats) {
        self.state().clipboard = formats;
        self.own(atom(&self.conn, "CLIPBOARD"));
    }

    fn own(&self, selection: Atom) {
        self.conn
            .set_selection_owner(self.windows[0], selection, CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
    }

    pub fn text(&self, window: usize, field: usize) -> String {
        self.state().fields[window][field].text.clone()
    }

    /// Everything the app was told so far has been handled.
    pub fn settle(&self) {
        self.conn.sync().unwrap();
        std::thread::sleep(Duration::from_millis(60));
    }

    pub fn meanings(&self) -> Vec<String> {
        let state = self.state();
        state.pressed.iter().map(|p| p.meaning.clone()).collect()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let ended = self.thread.take().unwrap().join();
        if !std::thread::panicking() {
            ended.unwrap();
        }
    }
}

struct Client {
    conn: Arc<RustConnection>,
    windows: [Window; 2],
    state: Arc<Mutex<State>>,
    symbols: Symbols,
    paste: Atom,
    clipboard: Atom,
    targets: Atom,
    utf8: Atom,
}

impl Client {
    fn window(&self, id: Window) -> usize {
        self.windows.iter().position(|w| *w == id).unwrap()
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::XkbNewKeyboardNotify(_) | Event::XkbMapNotify(_) => {
                self.symbols = Symbols::read(&self.conn);
            }
            Event::KeyPress(event) => self.key(&event),
            Event::SelectionRequest(event) => self.answer(&event),
            Event::SelectionNotify(event) if event.property == self.paste => {
                let window = self.window(event.requestor);
                let reply = self
                    .conn
                    .get_property(true, event.requestor, self.paste, AtomEnum::ANY, 0, 1 << 20)
                    .unwrap()
                    .reply()
                    .unwrap();
                let text = String::from_utf8(reply.value).unwrap();
                let mut state = self.state.lock().unwrap();
                let field = state.active[window];
                state.fields[window][field].insert(&text);
            }
            _ => {}
        }
    }

    fn key(&mut self, event: &KeyPressEvent) {
        let state = u16::from(event.state);
        let layout = usize::from(state >> 13 & 3);
        let symbol = self.symbols.unshifted(event.detail, layout);
        if (0xffe1..=0xffee).contains(&symbol) {
            return; // Ctrl, Shift, Alt and so on by themselves.
        }
        let mut meaning = String::new();
        for (bit, name) in [(4, "ctrl+"), (1, "shift+"), (8, "alt+"), (64, "super+")] {
            if state & bit != 0 {
                meaning.push_str(name);
            }
        }
        match char::from_u32(symbol) {
            Some(letter) if symbol < 0x100 => meaning.push(letter),
            _ => meaning.push_str(&format!("U{symbol:x}")),
        }
        let window = self.window(event.event);
        let mut state = self.state.lock().unwrap();
        state.pressed.push(Pressed {
            window,
            code: event.detail,
            meaning: meaning.clone(),
        });
        let field = state.active[window];
        match meaning.as_str() {
            "ctrl+c" => {
                let source = &state.fields[window][field];
                let mut text = source.selection().to_string();
                if text.is_empty() && state.copies_caret_line {
                    text = source.text.clone();
                }
                if text.is_empty() {
                    return;
                }
                std::thread::sleep(state.copy_takes);
                state.clipboard = vec![("UTF8_STRING", text.into_bytes())];
                if let Some(html) = state.html {
                    state.clipboard.push(("text/html", html.into()));
                }
                self.conn
                    .set_selection_owner(event.event, self.clipboard, event.time)
                    .unwrap();
            }
            "ctrl+v" => {
                self.conn
                    .convert_selection(
                        event.event,
                        self.clipboard,
                        self.utf8,
                        self.paste,
                        event.time,
                    )
                    .unwrap();
            }
            typed if typed.chars().count() == 1 => state.fields[window][field].insert(typed),
            _ => {}
        }
        self.conn.flush().unwrap();
    }

    fn answer(&self, request: &SelectionRequestEvent) {
        let answer_takes = self.state.lock().unwrap().answer_takes;
        std::thread::sleep(answer_takes);
        let state = self.state.lock().unwrap();
        if state.silent {
            return;
        }
        let formats = if request.selection == self.clipboard {
            &state.clipboard
        } else {
            &state.primary
        };
        let offered = |target: Atom| {
            let found = formats
                .iter()
                .filter(|(name, _)| state.loses != Some(name))
                .find(|(name, _)| atom(&self.conn, name) == target);
            found.or(formats.first().filter(|_| state.careless))
        };
        let mut property = request.property;
        if request.target == self.targets {
            let mut atoms = vec![self.targets];
            atoms.extend(formats.iter().map(|(name, _)| atom(&self.conn, name)));
            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    AtomEnum::ATOM,
                    &atoms,
                )
                .unwrap();
        } else if let Some((_, bytes)) = offered(request.target) {
            self.conn
                .change_property8(
                    PropMode::REPLACE,
                    request.requestor,
                    property,
                    request.target,
                    bytes,
                )
                .unwrap();
        } else if !state.agreeable {
            property = NONE;
        }
        let answer = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property,
        };
        // The requestor may be gone by now.
        self.conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, answer)
            .unwrap()
            .ignore_error();
        self.conn.flush().unwrap();
    }
}
