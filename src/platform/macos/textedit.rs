//! Reading and replacing in a real app: TextEdit.
//!
//! It takes over the desktop, so it runs only with
//! `CLIPT9N_DESKTOP_TESTS=1`, and only if the test process has the
//! Accessibility permission. It says which of these happened.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::{ax, is_process_trusted, post_cmd, MacOsPlatform};
use crate::desktop_io::{
    CapturePurpose, DesktopIo, PasteDisposition, SelectionCheck, SystemDesktopIo,
};
use crate::platform::{NativeSelection, NativeWrite, Platform, SelectionRead};
use crate::state::SelectionMode;

const KEY_Z: u16 = 0x06;
const COPY_DELAY: Duration = Duration::from_millis(500);

const BEFORE: &str = "Hallo 🌍, Guten Morgen!\nZweite Zeile\n";
const AFTER: &str = "Hallo 🌍, Good morning!\nZweite Zeile\n";
/// "Guten Morgen" in UTF-16 units.
const WORDS: (usize, usize) = (10, 12);

/// The system names the app with the focus only to a process that has loaded
/// AppKit. clipt9n itself always has.
fn load_appkit() {
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        fn NSApplicationLoad() -> bool;
    }
    // SAFETY: takes nothing and may be called more than once.
    assert!(unsafe { NSApplicationLoad() }, "AppKit");
}

/// Also a notice in the summary of a GitHub workflow, which wants it at the
/// start of a line.
fn say(what: &str) {
    println!("\n::notice title=TextEdit::TEXTEDIT: {what}");
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        if Instant::now() > deadline {
            panic!("never happened: {what}\n{}", what_is_there());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Which app is in front, and what it says about its focus. Its text may be
/// somebody's own, so only a comparison is shown.
fn what_is_there() -> String {
    let front = Command::new("/bin/sh")
        .args(["-c", "lsappinfo info -only bundleid,name,pid $(lsappinfo front); lsappinfo visibleProcessList"])
        .output();
    let front = front.map(|front| String::from_utf8_lossy(&front.stdout).into_owned());
    let textedit = textedit_processes();
    let pids: Vec<i32> = textedit.iter().flat_map(|pid| pid.parse()).collect();
    let ascii = |text: &str| text.replace(|c: char| !c.is_ascii(), "");
    let text = ax::test_support::whole_text().map(|text| {
        let (len, same) = (text.chars().count(), ascii(&text) == ascii(BEFORE));
        format!("{len} characters, as expected but for the encoding: {same}")
    });
    format!(
        "front: {front:?}\nfocused text: {text:?}\nTextEdit: {pids:?}\n{}",
        ax::test_support::describe_focus(&pids)
    )
}

fn textedit_processes() -> Vec<String> {
    let found = Command::new("pgrep").args(["-x", "TextEdit"]).output();
    let found = String::from_utf8(found.expect("pgrep").stdout).unwrap();
    found.lines().map(str::to_string).collect()
}

/// The document, and TextEdit if it wasn't running before.
struct Document {
    path: PathBuf,
    running_before: Vec<String>,
}

impl Document {
    fn open(path: &Path) -> Self {
        std::fs::write(path, BEFORE).unwrap();
        // Without it, TextEdit guesses the encoding of a plain text.
        let status = Command::new("xattr")
            .args(["-w", "com.apple.TextEncoding", "utf-8;134217984"])
            .arg(path)
            .status();
        assert!(status.expect("xattr").success());
        let document = Self {
            path: path.into(),
            running_before: textedit_processes(),
        };
        document.bring_to_front();
        document
    }

    fn bring_to_front(&self) {
        let status = Command::new("open")
            .args(["-a", "TextEdit"])
            .arg(&self.path)
            .status();
        assert!(status.expect("open").success());
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        for pid in textedit_processes() {
            if !self.running_before.contains(&pid) {
                let _ = Command::new("kill").arg(pid).status();
            }
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

fn select_words() {
    assert!(ax::test_support::select(WORDS.0, WORDS.1), "selecting");
}

fn shows(text: &str) -> bool {
    ax::test_support::whole_text().as_deref() == Some(text)
}

#[test]
fn textedit_is_read_and_replaced_in_place_and_by_pasting() {
    if std::env::var("CLIPT9N_DESKTOP_TESTS").as_deref() != Ok("1") {
        println!("TEXTEDIT: SKIPPED, CLIPT9N_DESKTOP_TESTS is not 1");
        return;
    }
    if !is_process_trusted() {
        say("SKIPPED, no Accessibility permission");
        return;
    }
    load_appkit();
    let name = format!("clipt9n-textedit-{}.txt", std::process::id());
    let document = Document::open(&std::env::temp_dir().join(name));
    let mut looks = 0;
    wait_until("the document has the focus", || {
        looks += 1;
        if looks % 50 == 0 {
            // Another window may have come up after it.
            println!("{}", what_is_there());
            document.bring_to_front();
        }
        shows(BEFORE)
    });

    // In place, without the clipboard.
    let platform = MacOsPlatform;
    let revision = platform.clipboard_revision();
    select_words();
    let expected = SelectionRead::Text(NativeSelection {
        text: "Guten Morgen".into(),
        range: Some(WORDS),
        focused: true,
        writable: true,
        web: false,
        may_be_cut: false,
    });
    wait_until("the selection is read", || {
        platform.read_selection() == expected
    });
    let target = platform.active_destination_identity().expect("a focus");
    assert_eq!(
        platform.write_selection(&target, "Guten Abend", "Good evening"),
        NativeWrite::NotWritten,
        "another text is selected"
    );
    assert_eq!(
        platform.write_selection(&target, "Guten Morgen", "Good morning"),
        NativeWrite::Replaced
    );
    assert!(shows(AFTER));
    assert_eq!(platform.clipboard_revision(), revision, "no clipboard");

    // macOS doesn't promise that this can be undone, so it is only noted.
    post_cmd(KEY_Z).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !shows(BEFORE) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    let undone = shows(BEFORE);
    if !undone {
        assert!(ax::test_support::select(WORDS.0, "Good morning".len()));
        let back = platform.write_selection(&target, "Good morning", "Guten Morgen");
        assert_eq!(back, NativeWrite::Replaced);
    }

    // The same by copying and pasting.
    let mut io = SystemDesktopIo::new(SelectionMode::Copy);
    io.write_clipboard("mine").unwrap();
    select_words();
    let snapshot = io
        .capture_selection(CapturePurpose::Replace, COPY_DELAY)
        .unwrap();
    assert_eq!(snapshot.selected_text, "Guten Morgen");
    assert_eq!(io.read_clipboard_text().unwrap(), "mine");
    let (target, source) = (&snapshot.target, &snapshot.selected_text);
    assert_eq!(
        io.check_selection(target, source, COPY_DELAY).selection,
        SelectionCheck::Same
    );
    io.write_clipboard("Good morning").unwrap();
    let written = io.clipboard_revision();
    assert_eq!(
        io.paste_if_target_current(target, source, written).unwrap(),
        PasteDisposition::Sent
    );
    wait_until("the paste arrives", || shows(AFTER));

    // With its formatting, for apps that take it. The next copy puts it back.
    let html = "<p>Café 🌍 <b>heute</b></p>";
    io.write_clipboard_html("Café 🌍 heute", html).unwrap();
    let is_there = |io: &mut SystemDesktopIo| {
        let there = arboard::Clipboard::new().unwrap().get().html().unwrap();
        assert!(there.contains(html), "{there}");
        assert_eq!(io.read_clipboard_text().unwrap(), "Café 🌍 heute");
    };
    is_there(&mut io);
    select_words();
    let snapshot = io
        .capture_selection(CapturePurpose::Picker, COPY_DELAY)
        .unwrap();
    assert_eq!(snapshot.selected_text, "Good morning");
    is_there(&mut io);

    // The app's own text fields copy and paste through the same clipboard.
    io.write_clipboard("Good morning").unwrap();
    let written = io.clipboard_revision();
    let mut field = super::super::text_field_clipboard();
    assert_eq!(field.get().as_deref(), Some("Good morning"));
    field.set_text("from a field".into());
    assert_eq!(io.read_clipboard_text().unwrap(), "from a field");
    assert_ne!(io.clipboard_revision(), written, "it counts as a copy");

    let undone = if undone { "undoes" } else { "doesn't undo" };
    say(&format!("RAN, Cmd+Z {undone} a replacement in place"));
}
