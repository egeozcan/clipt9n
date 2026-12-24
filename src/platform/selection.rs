//! The seam for the selected text of the focused app: reading it, replacing
//! it, and the keystrokes that do either through the clipboard.
//!
//! Only types and logic without OS calls live here, so all of it is tested
//! on every OS. The per-OS modules supply the calls.

use std::time::{Duration, Instant};

/// Selected text as the OS reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeSelection {
    pub text: String,
    /// UTF-16 (start, length) in the control, where the OS reports it.
    pub range: Option<(usize, usize)>,
    /// The OS says the text is selected in the focused control now. False
    /// for X11's `PRIMARY`, which holds the last highlighted text.
    pub focused: bool,
    /// `Platform::write_selection` may be tried here.
    pub writable: bool,
    /// Web content, or text with something embedded in it: only a copy
    /// shows what else is selected, and what HTML there is.
    pub web: bool,
    /// `text` may be a part of the selection. Editors in web pages (Ace,
    /// Monaco) keep the focus in a hidden field with only some of its lines,
    /// and only a copy has all of them.
    pub may_be_cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionRead {
    Text(NativeSelection),
    /// A password field: nothing may be read, copied or pasted.
    Protected,
    /// The focused control answers that nothing is selected. Some apps say
    /// so although something is, so a capture asks again by copying.
    Empty,
    /// The OS can't say. Not the same as "nothing is selected".
    Unavailable,
}

/// Keystrokes that are harmless in the focused app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gestures {
    CopyAndPaste,
    /// Copy once; never a second time and never paste.
    CopyOnly(NoWrite),
    /// Ctrl+C may be an interrupt here.
    Neither,
}

/// Why nothing may be written; picks the notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoWrite {
    /// A terminal, or no way to check what a paste would hit.
    Unsafe,
    /// An editor whose terminal pane looks the same from outside.
    BuiltInTerminal,
    /// The selection contains more than text.
    Objects,
    /// The app was asked again what is selected, and stayed silent.
    NoAnswer,
    /// Maybe nothing is selected, and an editor copied the line of the
    /// caret. The app has not announced this text, as it does when the user
    /// selects it (X11's `PRIMARY`).
    NotAnnounced,
    /// The field takes one line. Of a text with several, a paste would put
    /// in the first and drop the others without a word.
    OneLine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeWrite {
    /// Read back and found.
    Replaced,
    /// Provably unchanged; a paste may follow.
    NotWritten,
    /// Provably unchanged, and a paste would do harm.
    Refused(NoWrite),
    /// Sent, outcome unknown; nothing more may be written.
    Unconfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chord {
    Copy,
    Paste,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordResult {
    Sent,
    /// A key that would change the chord's meaning is down.
    KeysHeld,
    /// Another window or control has the focus.
    FocusChanged,
}

/// A clipboard with more than plain text that can be put back:
/// (format name, bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RichClipboard(pub Vec<(String, Vec<u8>)>);

/// The HTML that came with a copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CopiedHtml {
    /// None was offered, or nobody asked.
    #[default]
    None,
    Html(String),
    /// Offered but not readable, so what the selection holds is unknown.
    Unreadable,
}

/// What a single write call reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteCall {
    Done,
    Refused,
    /// The call timed out: the app may still act on it.
    MayStillArrive,
}

/// A native text field, addressed in UTF-16 units.
pub(crate) trait TextControl {
    /// (start, length) of the selection.
    fn selection(&self) -> Option<(usize, usize)>;
    /// Length of the whole text.
    fn len(&self) -> Option<usize>;
    fn text_in(&self, start: usize, len: usize) -> Option<String>;
    fn set_selected_text(&self, text: &str) -> WriteCall;
}

/// How long a write may take to show up in the control, and how often to
/// look.
const READ_BACK: Duration = Duration::from_millis(250);
const READ_BACK_POLL: Duration = Duration::from_millis(10);

/// Replace the selection of `control` if it still is `expected`, and find
/// out whether that worked.
///
/// At most one write is ever made. Reading selection, length and text
/// first also proves that the control's offsets mean what we think.
pub(crate) fn replace_verified(
    control: &dyn TextControl,
    expected: &str,
    replacement: &str,
    sleep: &mut dyn FnMut(Duration),
) -> NativeWrite {
    let (Some((start, len)), Some(total)) = (control.selection(), control.len()) else {
        return NativeWrite::NotWritten;
    };
    let selected_as_expected = |start, len| {
        // Otherwise the control counts in other units than we do.
        len > 0
            && len == utf16_len(expected)
            && control
                .text_in(start, len)
                .is_some_and(|text| text == expected)
    };
    if !selected_as_expected(start, len) {
        return NativeWrite::NotWritten;
    }
    let Some(rest) = total.checked_sub(len) else {
        return NativeWrite::NotWritten;
    };
    let call = control.set_selected_text(replacement);
    let new_len = utf16_len(replacement);
    let replaced = || {
        control.len() == Some(rest + new_len)
            && control
                .text_in(start, new_len)
                .is_some_and(|text| text == replacement)
    };
    let untouched = || {
        control.selection() == Some((start, len))
            && control.len() == Some(total)
            && selected_as_expected(start, len)
    };
    let polls = READ_BACK.as_millis() / READ_BACK_POLL.as_millis();
    for poll in 0..=polls {
        if replaced() {
            return NativeWrite::Replaced;
        }
        // An app that says no has nothing on its way.
        if call == WriteCall::Refused && untouched() {
            return NativeWrite::NotWritten;
        }
        if poll < polls {
            sleep(READ_BACK_POLL);
        }
    }
    // Reported as done, but nothing happened: some apps do that.
    if call != WriteCall::MayStillArrive && untouched() {
        return NativeWrite::NotWritten;
    }
    NativeWrite::Unconfirmed
}

/// How long an app may take over one replacement, on the thread that has to
/// wait for it. The write has the time it is given. What it did may be
/// looked at for a while longer, because an app that was too slow to answer
/// may have done it all the same.
#[derive(Clone, Copy)]
pub(crate) struct Allowance {
    write_until: Instant,
    read_until: Instant,
}

const TO_LOOK_AFTERWARDS: Duration = Duration::from_millis(500);

impl Allowance {
    pub(crate) fn new(now: Instant, to_write: Duration) -> Self {
        let write_until = now + to_write;
        Self {
            write_until,
            read_until: write_until + TO_LOOK_AFTERWARDS,
        }
    }

    /// For a call that only reads, at most `limit`.
    pub(crate) fn to_read(self, now: Instant, limit: Duration) -> Duration {
        self.read_until.saturating_duration_since(now).min(limit)
    }

    /// For the write, at most `limit`.
    pub(crate) fn to_write(self, now: Instant, limit: Duration) -> Duration {
        self.write_until.saturating_duration_since(now).min(limit)
    }
}

pub(crate) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// With LF as the only line break.
pub(crate) fn with_lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Terminals, by exe name on Windows and `WM_CLASS` on X11. `Ctrl+C` is an
/// interrupt in all of them.
const TERMINALS: &[&str] = &[
    "alacritty",
    "blackbox",
    "cmd",
    "conemu",
    "conemu64",
    "conhost",
    "console",
    "contour",
    "foot",
    "footclient",
    "ghostty",
    "guake",
    "hyper",
    "kgx",
    "kitty",
    "konsole",
    "mintty",
    "openconsole",
    "powershell",
    "ptyxis",
    "putty",
    "pwsh",
    "rio",
    "rxvt",
    "sakura",
    "securecrt",
    "st",
    "st-256color",
    "tabby",
    "terminator",
    "terminology",
    "termite",
    "termius",
    "tilda",
    "tilix",
    "urxvt",
    "warp",
    "wave",
    "wezterm-gui",
    "xshell",
    "yakuake",
];

/// Editors with a built-in terminal. The OS names only their window, so a
/// second `Ctrl+C` might interrupt a command in a terminal pane that the
/// user has moved to.
const EDITORS_WITH_TERMINAL: &[&str] = &[
    "antigravity",
    "builder",
    "clion64",
    "code",
    "code - insiders",
    "code - oss",
    "code-insiders",
    "code-oss",
    "codium",
    "cursor",
    "datagrip64",
    "devenv",
    "dolphin",
    "eclipse",
    "emacs",
    "fleet",
    "geany",
    "gnome-builder",
    "goland64",
    "gvim",
    "idea64",
    "jetbrains_client64",
    "kate",
    "kdevelop",
    "kiro",
    "neovide",
    "phpstorm64",
    "positron",
    "powershell_ise",
    "pulsar",
    "pycharm64",
    "rider64",
    "rstudio",
    "rubymine64",
    "rustrover64",
    "studio64",
    "trae",
    "vscodium",
    "webstorm64",
    "windsurf",
    "zed",
];

/// Programs that show another computer in a window, or a virtual one. What
/// is focused in there can't be told from outside, and it may well be a
/// terminal.
const REMOTE_DESKTOPS: &[&str] = &[
    "anydesk",
    "gnome-boxes",
    "gnome-connections",
    "krdc",
    "msrdc",
    "mstsc",
    "nxplayer.bin",
    "parsec",
    "parsecd",
    "rdesktop",
    "remmina",
    "remote-viewer",
    "rustdesk",
    "teamviewer",
    "tigervnc viewer",
    "vinagre",
    "virt-manager",
    "virt-viewer",
    "virtualbox machine",
    "virtualboxvm",
    "vmconnect",
    "vmplayer",
    "vmware",
    "vmware-view",
    "vmware-vmx",
    "vncviewer",
    "wfica",
    "wfica32",
    "wfica32_x64",
    "wlfreerdp",
    "x2goagent",
    "x2goclient",
    "xtightvncviewer",
    "xtigervncviewer",
];

/// Ignoring case, and with or without a prefix like `org.kde.`.
fn is_listed(app: &str, names: &[&str]) -> bool {
    let own_name = app.rsplit('.').next().unwrap_or(app);
    names
        .iter()
        .any(|name| name.eq_ignore_ascii_case(app) || name.eq_ignore_ascii_case(own_name))
}

pub(crate) fn is_terminal(app: &str) -> bool {
    let lower = app.to_ascii_lowercase();
    // gnome-terminal-server, WindowsTerminal; xterm, cool-retro-term.
    lower.contains("terminal") || lower.ends_with("term") || is_listed(app, TERMINALS)
}

/// How the bundle ids of other terminals start: iTerm2, Panic's Prompt,
/// Termius, Warp.
const MAC_TERMINALS: &[&str] = &[
    "com.googlecode.iterm2",
    "com.panic.prompt",
    "com.termius",
    "dev.warp.",
];

/// A macOS app by its bundle id, or by its name if it runs without a
/// bundle. Pasting there would type the result into the shell.
pub(crate) fn is_mac_terminal(bundle_id: Option<&str>, name: Option<&str>) -> bool {
    let Some(id) = bundle_id else {
        return name.is_some_and(is_terminal);
    };
    let lower = id.to_ascii_lowercase();
    is_terminal(id) || MAC_TERMINALS.iter().any(|start| lower.starts_with(start))
}

/// How the bundle ids of other such programs start: Screen Sharing, Citrix,
/// Parallels, VMware Fusion, Windows App, UTM.
const MAC_REMOTE_DESKTOPS: &[&str] = &[
    "com.apple.remotedesktop",
    "com.apple.screensharing",
    "com.citrix.",
    "com.microsoft.rdc.",
    "com.parallels.",
    "com.utmapp.",
    "com.vmware.",
    "org.vmware.",
];

pub(crate) fn is_remote_desktop(app: &str) -> bool {
    let lower = app.to_ascii_lowercase();
    // xfreerdp3; qemu-system-x86_64.
    lower.starts_with("xfreerdp")
        || lower.starts_with("qemu-system-")
        || is_listed(app, REMOTE_DESKTOPS)
}

/// A macOS app, like [`is_mac_terminal`].
pub(crate) fn is_mac_remote_desktop(bundle_id: Option<&str>, name: Option<&str>) -> bool {
    let Some(id) = bundle_id else {
        return name.is_some_and(is_remote_desktop);
    };
    let lower = id.to_ascii_lowercase();
    is_remote_desktop(id)
        || MAC_REMOTE_DESKTOPS
            .iter()
            .any(|start| lower.starts_with(start))
}

pub(crate) fn is_editor_with_terminal(app: &str) -> bool {
    app.to_ascii_lowercase().starts_with("jetbrains-") || is_listed(app, EDITORS_WITH_TERMINAL)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[test]
    fn apps_are_known_by_name_whatever_the_case_or_prefix() {
        for app in ["XTerm", "WindowsTerminal", "org.gnome.Ptyxis", "Hyper"] {
            assert!(is_terminal(app), "{app}");
            assert!(!is_editor_with_terminal(app), "{app}");
        }
        for app in [
            "Code",
            "VSCodium",
            "jetbrains-pycharm",
            "org.kde.kate",
            "rstudio",
            "powershell_ise",
        ] {
            assert!(is_editor_with_terminal(app), "{app}");
            assert!(!is_terminal(app), "{app}");
        }
        for app in ["chrome", "slack", "WINWORD", "codeblocks", "firefox", ""] {
            assert!(!is_terminal(app) && !is_editor_with_terminal(app), "{app}");
        }
    }

    #[test]
    fn mac_terminals_are_known_by_bundle_id() {
        for id in [
            "com.apple.Terminal",
            "com.googlecode.iterm2",
            "org.alacritty",
            "net.kovidgoyal.kitty",
            "com.github.wez.wezterm",
            "com.mitchellh.ghostty",
            "dev.warp.Warp-Stable",
            "co.zeit.hyper",
            "org.tabby",
            "com.termius-dmg.mac",
            "com.termius.mac",
            "com.vandyke.SecureCRT",
            "com.panic.prompt.3",
            "com.panic.Prompt",
        ] {
            assert!(is_mac_terminal(Some(id), None), "{id}");
        }
        for id in [
            "com.apple.TextEdit",
            "com.apple.Notes",
            "com.apple.Safari",
            "com.google.Chrome",
            "com.tinyspeck.slackmacgap",
            "com.microsoft.VSCode",
            "com.microsoft.Word",
            "com.panic.Nova",
        ] {
            // The name can be anything if there is an id.
            assert!(!is_mac_terminal(Some(id), Some("kitty")), "{id}");
        }
        assert!(is_mac_terminal(None, Some("alacritty")));
        assert!(!is_mac_terminal(None, Some("java")));
        assert!(!is_mac_terminal(None, None));
    }

    #[test]
    fn windows_into_other_computers_are_known_by_name() {
        for app in [
            // Windows
            "mstsc",
            "msrdc",
            "vmconnect",
            "vmware",
            "VirtualBoxVM",
            "wfica32",
            "TeamViewer",
            "AnyDesk",
            "rustdesk",
            "parsecd",
            "vncviewer",
            // X11
            "org.remmina.Remmina",
            "remmina",
            "xfreerdp",
            "xfreerdp3",
            "krdc",
            "Remote-viewer",
            "Virt-manager",
            "gnome-connections",
            "TigerVNC Viewer",
            "VirtualBox Machine",
            "Qemu-system-x86_64",
        ] {
            assert!(is_remote_desktop(app), "{app}");
            assert!(!is_terminal(app) && !is_editor_with_terminal(app), "{app}");
        }
        for app in [
            "chrome",
            "slack",
            "WINWORD",
            "VirtualBox Manager",
            "Code",
            "",
        ] {
            assert!(!is_remote_desktop(app), "{app}");
        }
        for id in [
            "com.apple.ScreenSharing",
            "com.apple.RemoteDesktop",
            "com.microsoft.rdc.macos",
            "com.vmware.fusion",
            "com.parallels.desktop.console",
            "org.virtualbox.app.VirtualBoxVM",
            "com.citrix.receiver.icaviewer.mac",
            "com.teamviewer.TeamViewer",
            "com.philandro.anydesk",
            "com.carriez.rustdesk",
            "com.utmapp.UTM",
            "com.realvnc.vncviewer",
        ] {
            assert!(is_mac_remote_desktop(Some(id), None), "{id}");
        }
        for id in [
            "com.apple.TextEdit",
            "com.microsoft.Word",
            "com.apple.Terminal",
        ] {
            assert!(!is_mac_remote_desktop(Some(id), Some("mstsc")), "{id}");
        }
        assert!(is_mac_remote_desktop(None, Some("qemu-system-aarch64")));
        assert!(!is_mac_remote_desktop(None, None));
    }

    #[derive(Clone, Copy, PartialEq)]
    enum Behaviour {
        /// Inserts the text after this many read-back pauses.
        Applies {
            after: usize,
        },
        /// Reports success and does nothing.
        Lies,
        Refuses,
        /// Keeps only the first characters.
        Truncates,
        /// Changes what it was given.
        Corrects,
        /// Times out; the text arrives after this many pauses.
        TimesOut {
            lands_after: Option<usize>,
        },
        /// Times out after inserting only a part.
        TimesOutHalfway,
    }

    struct Field {
        units: RefCell<Vec<u16>>,
        selection: Cell<(usize, usize)>,
        behaviour: Behaviour,
        writes: Cell<usize>,
        pauses: Cell<usize>,
        pending: RefCell<Option<(usize, String)>>,
        /// Added to every offset the field is asked for.
        skew: usize,
    }

    impl Field {
        fn new(text: &str, selected: &str, behaviour: Behaviour) -> Self {
            let at = text.find(selected).expect("selected text is in the field");
            Self {
                units: RefCell::new(text.encode_utf16().collect()),
                selection: Cell::new((utf16_len(&text[..at]), utf16_len(selected))),
                behaviour,
                writes: Cell::new(0),
                pauses: Cell::new(0),
                pending: RefCell::new(None),
                skew: 0,
            }
        }

        fn insert(&self, text: &str) {
            let (start, len) = self.selection.get();
            let new: Vec<u16> = text.encode_utf16().collect();
            let caret = start + new.len();
            self.units.borrow_mut().splice(start..start + len, new);
            self.selection.set((caret, 0));
        }

        fn text(&self) -> String {
            String::from_utf16_lossy(&self.units.borrow())
        }

        fn pause(&self) {
            self.pauses.set(self.pauses.get() + 1);
            let due = matches!(&*self.pending.borrow(), Some((at, _)) if *at <= self.pauses.get());
            if due {
                let (_, text) = self.pending.take().unwrap();
                self.insert(&text);
            }
        }

        fn replace(&self, expected: &str, replacement: &str) -> NativeWrite {
            let outcome = replace_verified(self, expected, replacement, &mut |_| self.pause());
            assert!(self.writes.get() <= 1, "at most one write");
            outcome
        }
    }

    impl TextControl for Field {
        fn selection(&self) -> Option<(usize, usize)> {
            Some(self.selection.get())
        }

        fn len(&self) -> Option<usize> {
            Some(self.units.borrow().len())
        }

        fn text_in(&self, start: usize, len: usize) -> Option<String> {
            let units = self.units.borrow();
            let start = start + self.skew;
            units.get(start..start + len).map(String::from_utf16_lossy)
        }

        fn set_selected_text(&self, text: &str) -> WriteCall {
            self.writes.set(self.writes.get() + 1);
            match self.behaviour {
                Behaviour::Applies { after: 0 } => self.insert(text),
                Behaviour::Applies { after } => {
                    *self.pending.borrow_mut() = Some((after, text.to_string()));
                }
                Behaviour::Lies => {}
                Behaviour::Refuses => return WriteCall::Refused,
                Behaviour::Truncates => {
                    self.insert(&text.chars().take(2).collect::<String>());
                }
                Behaviour::Corrects => self.insert(&text.to_uppercase()),
                Behaviour::TimesOut { lands_after } => {
                    *self.pending.borrow_mut() = lands_after.map(|at| (at, text.to_string()));
                    return WriteCall::MayStillArrive;
                }
                Behaviour::TimesOutHalfway => {
                    self.insert(&text.chars().take(1).collect::<String>());
                    return WriteCall::MayStillArrive;
                }
            }
            WriteCall::Done
        }
    }

    #[test]
    fn a_well_behaved_control_is_confirmed_at_once() {
        let field = Field::new(
            "a Guten Morgen b",
            "Guten Morgen",
            Behaviour::Applies { after: 0 },
        );
        assert_eq!(field.replace("Guten Morgen", "Hi"), NativeWrite::Replaced);
        assert_eq!(field.text(), "a Hi b");
        assert_eq!(field.pauses.get(), 0);
    }

    #[test]
    fn a_write_that_shows_up_late_is_still_confirmed() {
        // 100 ms later.
        let field = Field::new("a Tag b", "Tag", Behaviour::Applies { after: 10 });
        assert_eq!(field.replace("Tag", "Day"), NativeWrite::Replaced);
        assert_eq!(field.pauses.get(), 10);
    }

    #[test]
    fn a_control_that_does_nothing_leaves_room_for_a_paste() {
        for behaviour in [Behaviour::Lies, Behaviour::Refuses] {
            let field = Field::new("a Tag b", "Tag", behaviour);
            assert_eq!(field.replace("Tag", "Day"), NativeWrite::NotWritten);
            assert_eq!(field.text(), "a Tag b");
            assert_eq!(field.writes.get(), 1);
        }
        // A refusal needs no waiting; a silent failure does.
        let field = Field::new("a Tag b", "Tag", Behaviour::Refuses);
        field.replace("Tag", "Day");
        assert_eq!(field.pauses.get(), 0);
    }

    #[test]
    fn a_control_that_changes_the_text_is_never_written_to_again() {
        for behaviour in [Behaviour::Truncates, Behaviour::Corrects] {
            let field = Field::new("a Guten Tag b", "Guten Tag", behaviour);
            assert_eq!(
                field.replace("Guten Tag", "Good day"),
                NativeWrite::Unconfirmed
            );
            assert_eq!(field.writes.get(), 1);
        }
    }

    #[test]
    fn a_call_that_timed_out_is_unconfirmed_unless_the_text_is_found() {
        let outcome = |behaviour| Field::new("a Tag b", "Tag", behaviour).replace("Tag", "Day");
        assert_eq!(
            outcome(Behaviour::TimesOut {
                lands_after: Some(10)
            }),
            NativeWrite::Replaced
        );
        // Never, or after we stopped looking: it may still arrive.
        for lands_after in [None, Some(1000)] {
            assert_eq!(
                outcome(Behaviour::TimesOut { lands_after }),
                NativeWrite::Unconfirmed
            );
        }
        assert_eq!(
            outcome(Behaviour::TimesOutHalfway),
            NativeWrite::Unconfirmed
        );
    }

    /// An app that needs a while for the write, and answers nothing
    /// meanwhile. The clock is its own.
    struct BusyApp {
        field: Field,
        write_takes: Duration,
        allowance: Allowance,
        now: Cell<Instant>,
        done_at: Cell<Option<Instant>>,
    }

    impl BusyApp {
        /// What it makes of a replacement, and how long that took.
        fn replace(write_takes: Duration) -> (NativeWrite, Duration) {
            let start = Instant::now();
            let app = BusyApp {
                field: Field::new("a Tag b", "Tag", Behaviour::Applies { after: 0 }),
                write_takes,
                allowance: Allowance::new(start, Duration::from_secs(2)),
                now: Cell::new(start),
                done_at: Cell::new(None),
            };
            let sleep = &mut |time| app.now.set(app.now.get() + time);
            let outcome = replace_verified(&app, "Tag", "Day", sleep);
            assert!(app.field.writes.get() <= 1);
            (outcome, app.now.get() - start)
        }

        /// Whether it answers within `patience`.
        fn answers(&self, patience: Duration) -> bool {
            let now = self.now.get();
            let free = self.done_at.get().unwrap_or(now).max(now);
            let answers = !patience.is_zero() && free <= now + patience;
            self.now.set(if answers { free } else { now + patience });
            if answers && self.done_at.take().is_some() {
                self.field.set_selected_text("Day");
            }
            answers
        }

        fn reads(&self) -> bool {
            let limit = Duration::from_millis(300);
            self.answers(self.allowance.to_read(self.now.get(), limit))
        }
    }

    impl TextControl for BusyApp {
        fn selection(&self) -> Option<(usize, usize)> {
            self.reads().then(|| self.field.selection())?
        }

        fn len(&self) -> Option<usize> {
            self.reads().then(|| self.field.len())?
        }

        fn text_in(&self, start: usize, len: usize) -> Option<String> {
            self.reads().then(|| self.field.text_in(start, len))?
        }

        fn set_selected_text(&self, _: &str) -> WriteCall {
            self.done_at.set(Some(self.now.get() + self.write_takes));
            let patience = self.allowance.to_write(self.now.get(), Duration::MAX);
            if self.answers(patience) {
                WriteCall::Done
            } else {
                WriteCall::MayStillArrive
            }
        }
    }

    #[test]
    fn a_write_that_outlasts_its_time_is_still_looked_for() {
        for (takes, outcome) in [
            (0, NativeWrite::Replaced),
            (1_900, NativeWrite::Replaced),
            // The write has been given up on by then.
            (2_100, NativeWrite::Replaced),
            (2_400, NativeWrite::Replaced),
            (2_600, NativeWrite::Unconfirmed),
            (60_000, NativeWrite::Unconfirmed),
        ] {
            let (is, took) = BusyApp::replace(Duration::from_millis(takes));
            assert_eq!(is, outcome, "{takes} ms");
            assert!(took < Duration::from_millis(3_000), "{took:?}");
        }
    }

    #[test]
    fn nothing_is_written_unless_the_expected_text_is_selected() {
        let never = |field: &Field, expected| {
            assert_eq!(field.replace(expected, "Day"), NativeWrite::NotWritten);
            assert_eq!(field.writes.get(), 0);
        };
        let field = || Field::new("a Tag b", "Tag", Behaviour::Applies { after: 0 });
        never(&field(), "Nacht");
        // Exactly: case and white space count.
        never(&field(), "tag");
        never(&field(), "Tag ");
        // Nothing selected.
        let caret = field();
        caret.selection.set((2, 0));
        never(&caret, "");
        // Offsets that count something else than we do.
        let skewed = Field { skew: 1, ..field() };
        never(&skewed, "Tag");
        // A selection longer than the text.
        let broken = field();
        broken.selection.set((2, 30));
        never(&broken, "Tag");
    }

    #[test]
    fn a_control_that_answers_nothing_is_not_written_to() {
        struct Silent(Cell<usize>);
        impl TextControl for Silent {
            fn selection(&self) -> Option<(usize, usize)> {
                None
            }
            fn len(&self) -> Option<usize> {
                None
            }
            fn text_in(&self, _: usize, _: usize) -> Option<String> {
                None
            }
            fn set_selected_text(&self, _: &str) -> WriteCall {
                self.0.set(self.0.get() + 1);
                WriteCall::Done
            }
        }
        let silent = Silent(Cell::new(0));
        assert_eq!(
            replace_verified(&silent, "a", "b", &mut |_| {}),
            NativeWrite::NotWritten
        );
        assert_eq!(silent.0.get(), 0);
    }

    #[test]
    fn astral_characters_and_line_breaks_count_in_utf16_units() {
        let field = Field::new(
            "😀 eins\nzwei 😀 b",
            "eins\nzwei 😀",
            Behaviour::Applies { after: 0 },
        );
        assert_eq!(field.selection.get(), (3, 12));
        assert_eq!(
            field.replace("eins\nzwei 😀", "👩‍👩‍👧\none\r\ntwo"),
            NativeWrite::Replaced
        );
        assert_eq!(field.text(), "😀 👩‍👩‍👧\none\r\ntwo b");
    }
}
