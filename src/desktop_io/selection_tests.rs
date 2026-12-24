//! The decisions around a selection: how it is read, how it is checked
//! before anything is written, and in which order.

use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const SOURCE: &str = "Guten Morgen";

/// The window of an app that no key may be sent to.
const TERMINAL: u64 = 1;

/// One app with a selection, its clipboard and the OS in between. Every
/// look and every keystroke is logged.
#[derive(Clone)]
struct Desk(Rc<DeskState>);

struct DeskState {
    log: RefCell<Vec<&'static str>>,
    /// Focused destination; `None`: the OS can't name it.
    focus: Cell<Option<u64>>,
    /// The app names its control.
    exact: Cell<bool>,
    /// The control has room for one line only.
    one_line: Cell<bool>,
    /// `keys_released` says no this many times.
    keys_held_for: Cell<usize>,
    /// The focus moves here once the keys are up.
    focus_after_keys: Cell<Option<u64>>,
    /// The user copies this just before the keys are up.
    copied_before_release: RefCell<Option<String>>,
    /// The focus moves here after the app was asked for its selection.
    focus_after_read: Cell<Option<u64>>,
    /// Keys go down again after this many looks at them.
    keys_down_after: Cell<Option<usize>>,
    /// What the OS says is selected.
    read: RefCell<SelectionRead>,
    /// Apps announce what the user selects.
    announces: Cell<bool>,
    /// The same, if it is asked again with more patience.
    read_patiently: RefCell<Option<SelectionRead>>,
    /// How long the OS needs for that, on the clock of the paste.
    read_takes: Cell<Duration>,
    now: Cell<Instant>,
    /// The keys that are held are stuck.
    keys_stuck: Cell<bool>,
    gestures: Cell<Gestures>,
    /// What a copy puts on the clipboard; `None`: it does nothing.
    copied: RefCell<Option<(String, CopiedHtml)>>,
    /// The copy arrives when the clipboard is looked at this many times.
    copy_takes: Cell<usize>,
    copy_on_its_way: RefCell<Option<(String, CopiedHtml)>>,
    /// Another app writes right after the copy.
    foreign_write: Cell<bool>,
    clipboard: RefCell<String>,
    clipboard_html: RefCell<CopiedHtml>,
    /// The clipboard holds something that can't be read.
    gives_nothing_out: Cell<bool>,
    /// Another app than the focused one owns the clipboard.
    foreign_owner: Cell<bool>,
    revision: Cell<i64>,
    plain: Cell<bool>,
    rich: RefCell<Option<RichClipboard>>,
    /// The clipboard changes while its formats are read.
    write_during_rich_snapshot: Cell<bool>,
    native_write: Cell<NativeWrite>,
    /// The user lets the app read selections.
    permission: Cell<bool>,
    /// What the OS says is selected after a paste.
    read_after_paste: RefCell<Option<SelectionRead>>,
    /// The focus moves here with the paste.
    focus_after_paste: Cell<Option<u64>>,
    /// Another program has the clipboard open.
    clipboard_in_use: Cell<bool>,
    /// It writes this until the clipboard is free.
    written_until_free: RefCell<Option<String>>,
}

fn desk() -> Desk {
    Desk(Rc::new(DeskState {
        log: RefCell::default(),
        focus: Cell::new(Some(7)),
        exact: Cell::new(true),
        one_line: Cell::new(false),
        keys_held_for: Cell::new(0),
        focus_after_keys: Cell::new(None),
        copied_before_release: RefCell::new(None),
        focus_after_read: Cell::new(None),
        keys_down_after: Cell::new(None),
        read: RefCell::new(SelectionRead::Unavailable),
        announces: Cell::new(false),
        read_patiently: RefCell::new(None),
        read_takes: Cell::new(Duration::ZERO),
        now: Cell::new(Instant::now()),
        keys_stuck: Cell::new(false),
        gestures: Cell::new(Gestures::CopyAndPaste),
        copied: RefCell::new(Some((SOURCE.into(), CopiedHtml::None))),
        copy_takes: Cell::new(0),
        copy_on_its_way: RefCell::new(None),
        foreign_write: Cell::new(false),
        clipboard: RefCell::new("mine".into()),
        clipboard_html: RefCell::default(),
        gives_nothing_out: Cell::new(false),
        foreign_owner: Cell::new(false),
        revision: Cell::new(1),
        plain: Cell::new(true),
        rich: RefCell::new(None),
        write_during_rich_snapshot: Cell::new(false),
        native_write: Cell::new(NativeWrite::Replaced),
        permission: Cell::new(true),
        read_after_paste: RefCell::new(None),
        focus_after_paste: Cell::new(None),
        clipboard_in_use: Cell::new(false),
        written_until_free: RefCell::new(None),
    }))
}

impl std::ops::Deref for Desk {
    type Target = DeskState;
    fn deref(&self) -> &DeskState {
        &self.0
    }
}

impl DeskState {
    fn note(&self, what: &'static str) {
        self.log.borrow_mut().push(what);
    }

    fn count(&self, what: &str) -> usize {
        self.log.borrow().iter().filter(|w| **w == what).count()
    }

    fn write(&self, text: &str, html: CopiedHtml) {
        *self.clipboard.borrow_mut() = text.into();
        *self.clipboard_html.borrow_mut() = html;
        self.revision.set(self.revision.get() + 1);
    }

    fn selects(&self, live: NativeSelection) -> &Self {
        *self.read.borrow_mut() = SelectionRead::Text(live);
        self
    }

    fn copies(&self, text: &str, html: CopiedHtml) -> &Self {
        *self.copied.borrow_mut() = Some((text.into(), html));
        self
    }
}

impl Desk {
    fn capture(&self, purpose: CapturePurpose) -> Result<SelectionSnapshot, TranslateError> {
        self.capture_in(SelectionMode::Auto, purpose)
    }

    fn capture_in(
        &self,
        mode: SelectionMode,
        purpose: CapturePurpose,
    ) -> Result<SelectionSnapshot, TranslateError> {
        let open = || {
            self.note("open clipboard");
            Ok(self.clone())
        };
        capture_with(open, self, purpose, mode, Duration::ZERO)
    }

    fn check(&self, target: &DesktopTarget) -> SelectionCheck {
        self.checked(target).selection
    }

    fn checked(&self, target: &DesktopTarget) -> Checked {
        self.log.borrow_mut().clear();
        let open = || Ok(self.clone());
        check_selection_with(open, self, target, SOURCE, Duration::ZERO)
    }

    /// Send the paste, then look at what became of it.
    fn paste(&self, target: &DesktopTarget) -> PasteDisposition {
        self.log.borrow_mut().clear();
        let written = Some(self.revision.get());
        match paste_if_target_current_with(self, target, written).unwrap() {
            PasteDisposition::Sent => {
                let sleep = &mut |time| self.now.set(self.now.get() + time);
                paste_outcome(self, target, SOURCE, sleep, &|| self.now.get())
            }
            not_sent => not_sent,
        }
    }
}

impl DesktopClipboard for Desk {
    fn snapshot(&mut self) -> Result<ClipboardContents, TranslateError> {
        if self.gives_nothing_out.get() {
            return Ok(ClipboardContents::Empty);
        }
        Ok(ClipboardContents::Text(self.clipboard.borrow().clone()))
    }

    fn read_copied_text(&mut self) -> Result<String, TranslateError> {
        Ok(self.clipboard.borrow().clone())
    }

    fn read_copied_html(&mut self) -> CopiedHtml {
        self.note("read html");
        self.clipboard_html.borrow().clone()
    }

    fn restore(&mut self, contents: ClipboardContents) -> Result<(), TranslateError> {
        self.note("restore");
        let ClipboardContents::Text(text) = contents else {
            panic!("the fake only holds text");
        };
        self.write(&text, CopiedHtml::None);
        Ok(())
    }

    fn write_text(&mut self, text: &str) -> Result<(), TranslateError> {
        self.write(text, CopiedHtml::None);
        Ok(())
    }
}

impl Platform for Desk {
    fn ensure_selection_access(&self) -> Result<(), TranslateError> {
        if self.permission.get() {
            Ok(())
        } else {
            Err(TranslateError::AccessibilityPermissionDenied)
        }
    }

    fn read_selection(&self) -> SelectionRead {
        self.note("read");
        self.now.set(self.now.get() + self.read_takes.get());
        let read = self.read.borrow().clone();
        if let Some(focus) = self.focus_after_read.take() {
            self.focus.set(Some(focus));
        }
        read
    }

    fn read_selection_patiently(&self) -> SelectionRead {
        self.note("read patiently");
        let patient = self.read_patiently.borrow().clone();
        patient.unwrap_or_else(|| self.read.borrow().clone())
    }

    fn announces_selections(&self) -> bool {
        self.announces.get()
    }

    fn gestures(&self) -> Gestures {
        if self.focus.get() == Some(TERMINAL) {
            return Gestures::Neither;
        }
        self.gestures.get()
    }

    fn takes_one_line(&self, _: &DestinationIdentity) -> bool {
        self.one_line.get()
    }

    fn write_selection(&self, _: &DestinationIdentity, _: &str, _: &str) -> NativeWrite {
        self.note("write");
        self.native_write.get()
    }

    fn snapshot_rich_clipboard(&self) -> Option<(RichClipboard, Option<i64>)> {
        let revision = self.revision.get();
        if self.write_during_rich_snapshot.get() {
            self.revision.set(revision + 1);
        }
        self.rich
            .borrow()
            .clone()
            .map(|rich| (rich, Some(revision)))
    }

    fn restore_rich_clipboard(&self, saved: &RichClipboard) -> Result<(), TranslateError> {
        self.note("restore rich");
        assert_eq!(Some(saved), self.rich.borrow().as_ref());
        self.write("mine", CopiedHtml::None);
        Ok(())
    }

    fn keys_released(&self) -> bool {
        self.note("keys");
        if let Some(left) = self.keys_down_after.get() {
            self.keys_down_after.set(left.checked_sub(1));
            if left == 0 {
                self.keys_held_for.set(usize::MAX);
            }
        }
        let held_for = self.keys_held_for.get();
        if held_for > 0 {
            self.keys_held_for.set(held_for - 1);
            return false;
        }
        if let Some(text) = self.copied_before_release.take() {
            self.write(&text, CopiedHtml::None);
        }
        if let Some(focus) = self.focus_after_keys.take() {
            self.focus.set(Some(focus));
        }
        true
    }

    fn held_keys_are_stuck(&self) -> bool {
        if self.keys_stuck.get() {
            self.keys_held_for.set(0);
        }
        self.keys_stuck.get()
    }

    fn copy_selection_to_clipboard(&self) -> Result<(), TranslateError> {
        self.note("ctrl+c");
        let copied = self.copied.borrow().clone();
        if self.copy_takes.get() > 0 {
            *self.copy_on_its_way.borrow_mut() = copied;
        } else if let Some((text, html)) = copied {
            self.write(&text, html);
        }
        if self.foreign_write.get() {
            self.write("theirs", CopiedHtml::None);
        }
        Ok(())
    }

    fn paste_from_clipboard(&self) -> Result<(), TranslateError> {
        self.note("ctrl+v");
        if let Some(read) = self.read_after_paste.take() {
            *self.read.borrow_mut() = read;
        }
        if let Some(focus) = self.focus_after_paste.take() {
            self.focus.set(Some(focus));
        }
        Ok(())
    }

    fn active_destination_identity(&self) -> Option<DestinationIdentity> {
        self.note("identity");
        let name = if self.exact.get() {
            DestinationIdentity::for_test
        } else {
            DestinationIdentity::inexact_for_test
        };
        self.focus.get().map(|id| name(41, id))
    }

    fn clipboard_revision(&self) -> Option<i64> {
        if self.copy_on_its_way.borrow().is_some() {
            self.copy_takes.set(self.copy_takes.get() - 1);
            if self.copy_takes.get() == 0 {
                let (text, html) = self.copy_on_its_way.take().unwrap();
                self.write(&text, html);
            }
        }
        Some(self.revision.get())
    }

    fn clipboard_comes_free(&self) -> bool {
        self.note("clipboard free?");
        if let Some(text) = self.written_until_free.take() {
            self.write(&text, CopiedHtml::None);
        }
        !self.clipboard_in_use.get()
    }

    fn clipboard_is_empty(&self) -> Option<bool> {
        Some(false)
    }

    fn clipboard_is_foreign(&self, _: &DestinationIdentity) -> bool {
        self.foreign_owner.get()
    }

    fn clipboard_is_plain(&self) -> Option<bool> {
        Some(self.plain.get())
    }

    fn clipboard_revision_counts_writes(&self) -> bool {
        true
    }
}

fn live(text: &str) -> NativeSelection {
    NativeSelection {
        text: text.into(),
        range: Some((3, 12)),
        focused: true,
        writable: false,
        web: false,
        may_be_cut: false,
    }
}

fn target(recheck: Recheck) -> DesktopTarget {
    DesktopTarget {
        identity: Some(DestinationIdentity::for_test(41, 7)),
        recheck,
        has_paragraphs: false,
    }
}

fn with_paragraphs(recheck: Recheck) -> DesktopTarget {
    DesktopTarget {
        has_paragraphs: true,
        ..target(recheck)
    }
}

fn native() -> Recheck {
    Recheck::Native {
        range: Some((3, 12)),
    }
}

fn never(why: NoWrite) -> Recheck {
    Recheck::Never(why)
}

// --------------------------------------------------------------------
// Waiting for the keys. These count looks and pauses, never real time.
// --------------------------------------------------------------------

fn wait_counting(mut held: impl FnMut(usize) -> bool) -> (bool, usize, usize) {
    let (looks, sleeps) = (Cell::new(0), Cell::new(0));
    let released = wait_for_keys(
        || {
            let look = looks.get();
            looks.set(look + 1);
            !held(look)
        },
        |pause| {
            assert_eq!(pause, KEYS_RELEASED_POLL);
            sleeps.set(sleeps.get() + 1);
        },
    );
    (released, looks.get(), sleeps.get())
}

#[test]
fn already_released_keys_need_no_sleep() {
    assert_eq!(wait_counting(|_| false), (true, 1, 0));
}

#[test]
fn keys_released_before_the_timeout_end_the_wait() {
    assert_eq!(wait_counting(|look| look < 2), (true, 3, 2));
}

#[test]
fn keys_held_for_the_whole_wait_give_an_actionable_error_without_a_keystroke() {
    let (released, looks, sleeps) = wait_counting(|_| true);
    assert!(!released);
    assert_eq!(looks, KEYS_RELEASED_MAX_WAITS + 1);
    assert_eq!(sleeps, KEYS_RELEASED_MAX_WAITS);
    assert_eq!(
        KEYS_RELEASED_POLL * sleeps as u32,
        Duration::from_millis(500)
    );

    let desk = desk();
    desk.keys_held_for.set(usize::MAX);
    let error = desk.capture(CapturePurpose::Replace).unwrap_err();
    assert!(matches!(error, TranslateError::KeysHeld));
    assert_eq!(
        error.to_string(),
        "a key is still pressed; release all keys and try again"
    );
    assert_eq!(desk.count("ctrl+c"), 0);
    assert_eq!(*desk.clipboard.borrow(), "mine");
    assert_eq!(desk.revision.get(), 1, "the clipboard was not touched");

    desk.keys_stuck.set(true);
    assert!(desk.capture(CapturePurpose::Replace).is_ok());
}

#[test]
fn the_capture_waits_before_it_looks_at_the_focus() {
    let desk = desk();
    desk.keys_held_for.set(2);
    desk.focus_after_keys.set(Some(9));
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(
        snapshot.target,
        DesktopTarget::for_test(41, 9),
        "the window that has the focus once the keys are up"
    );
    // Once more after the wait, and before anything else.
    let log = desk.log.borrow();
    assert_eq!(
        log[..6],
        ["keys", "identity", "keys", "keys", "identity", "read"]
    );
}

/// The keys come up after 0.6 or 1.4 s.
#[test]
fn whoever_holds_the_shortcut_longer_means_the_window_it_was_pressed_in() {
    for (held_for, purpose) in [(60, CapturePurpose::Picker), (140, CapturePurpose::Replace)] {
        let desk = desk();
        desk.keys_held_for.set(held_for);
        let snapshot = desk.capture(purpose).unwrap();
        assert_eq!(snapshot.selected_text, SOURCE);
        assert_eq!(desk.count("ctrl+c"), 1);

        // Another window has the focus by then: nothing in it is read.
        for other in [9, TERMINAL] {
            let desk = self::desk();
            desk.selects(live(SOURCE));
            desk.keys_held_for.set(held_for);
            desk.focus_after_keys.set(Some(other));
            assert!(matches!(
                desk.capture(purpose),
                Err(TranslateError::NoSelectedText)
            ));
            assert_eq!(desk.count("ctrl+c") + desk.count("read"), 0);
            assert_eq!(desk.revision.get(), 1, "the clipboard was not touched");
        }
    }
}

#[test]
fn the_app_that_gets_the_copy_is_the_one_that_was_judged() {
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        // Alt+Tab from a browser to a terminal, right after the shortcut.
        let desk = desk();
        desk.keys_held_for.set(3);
        desk.focus_after_keys.set(Some(TERMINAL));
        assert!(matches!(
            desk.capture(purpose),
            Err(TranslateError::NoSelectedText)
        ));
        assert_eq!(desk.count("ctrl+c"), 0);
        assert_eq!(*desk.clipboard.borrow(), "mine");

        // Or while the app is asked for its selection.
        let desk = self::desk();
        desk.focus_after_read.set(Some(TERMINAL));
        assert!(desk.capture(purpose).is_err());
        assert_eq!(desk.count("ctrl+c"), 0);
        assert_eq!(*desk.clipboard.borrow(), "mine");
    }
}

#[test]
fn a_window_switch_during_the_wait_sends_no_key() {
    for recheck in [Recheck::Copy, native()] {
        let desk = desk();
        desk.selects(live(SOURCE));
        // Alt+Tab: the other window gets the focus as Alt goes up.
        desk.keys_held_for.set(3);
        desk.focus_after_keys.set(Some(9));
        let target = target(recheck);
        assert_eq!(desk.check(&target), SelectionCheck::Different);
        assert_eq!(desk.count("ctrl+c"), 0);
        assert_eq!(desk.paste(&target), PasteDisposition::TargetChanged);
        assert_eq!(desk.count("ctrl+v"), 0);
        assert_eq!(desk.revision.get(), 1);
    }
}

#[test]
fn a_key_pressed_after_the_wait_counts_as_changed() {
    // Between the check's look at the focus and its copy. The copy waits
    // once more, then gives up.
    let desk = desk();
    desk.keys_down_after.set(Some(1));
    assert_eq!(
        desk.check(&target(Recheck::Copy)),
        SelectionCheck::Different
    );
    assert_eq!(desk.count("ctrl+c"), 0);
    assert_eq!(*desk.clipboard.borrow(), "mine");

    // Between that wait and the keystroke: no more waiting.
    let desk = self::desk();
    desk.keys_down_after.set(Some(2));
    assert_eq!(
        desk.check(&target(Recheck::Copy)),
        SelectionCheck::Different
    );
    assert_eq!(desk.count("keys"), 3);
    assert_eq!(desk.count("ctrl+c"), 0);
    assert_eq!(*desk.clipboard.borrow(), "mine");

    // Between the check and the paste.
    let desk = self::desk();
    assert_eq!(desk.check(&target(Recheck::Copy)), SelectionCheck::Same);
    desk.keys_held_for.set(1);
    assert_eq!(
        desk.paste(&target(Recheck::Copy)),
        PasteDisposition::TargetChanged
    );
    let looks = ["clipboard free?", "identity", "keys"];
    assert_eq!(*desk.log.borrow(), looks, "one look, no key");
}

#[test]
fn a_check_tells_its_own_change_of_the_clipboard_from_the_users() {
    // Copied and put back.
    let desk = desk();
    let checked = desk.checked(&target(Recheck::Copy));
    assert_eq!(checked.selection, SelectionCheck::Same);
    assert_eq!(checked.put_back_at, Some(desk.revision.get()));
    assert_ne!(desk.revision.get(), 1);

    // Nothing was copied, or it wasn't even asked for.
    let untouched = |change: &dyn Fn(&DeskState), at: &DesktopTarget, expected| {
        let desk = self::desk();
        change(&desk);
        let checked = desk.checked(at);
        assert_eq!(checked.selection, expected);
        assert_eq!(checked.put_back_at, None);
    };
    let (copy, changed) = (&target(Recheck::Copy), SelectionCheck::Different);
    untouched(&|desk| *desk.copied.borrow_mut() = None, copy, changed);
    untouched(&|desk| desk.focus.set(Some(9)), copy, changed);
    untouched(&|desk| desk.keys_held_for.set(usize::MAX), copy, changed);
    untouched(
        &|desk| {
            desk.selects(live(SOURCE));
        },
        &target(native()),
        SelectionCheck::Same,
    );

    // The user's own copy, with the keys that are waited for.
    let desk = self::desk();
    desk.keys_held_for.set(3);
    *desk.copied_before_release.borrow_mut() = Some("newer".into());
    let checked = desk.checked(&target(Recheck::Copy));
    assert_eq!(checked.selection, SelectionCheck::ClipboardChanged);
    assert_eq!(checked.put_back_at, None);
    assert_eq!(desk.count("ctrl+c"), 0);
    assert_eq!(*desk.clipboard.borrow(), "newer");
}

#[test]
fn keys_held_through_the_check_count_as_changed() {
    let desk = desk();
    desk.keys_held_for.set(usize::MAX);
    assert_eq!(
        desk.check(&target(Recheck::Copy)),
        SelectionCheck::Different
    );
    assert_eq!(desk.count("ctrl+c"), 0);
}

#[test]
fn a_paste_only_looks_then_sends() {
    let desk = desk();
    assert_eq!(desk.paste(&target(Recheck::Copy)), PasteDisposition::Sent);
    // What may take a moment comes first.
    assert_eq!(
        *desk.log.borrow(),
        ["clipboard free?", "identity", "keys", "ctrl+v"]
    );
}

#[test]
fn nothing_is_pasted_that_the_app_could_not_read_or_that_is_not_the_result() {
    for (in_use, newer, expected) in [
        (true, None, PasteDisposition::ClipboardInUse),
        (false, Some("theirs"), PasteDisposition::ClipboardChanged),
        (true, Some("theirs"), PasteDisposition::ClipboardChanged),
    ] {
        let desk = desk();
        desk.clipboard_in_use.set(in_use);
        *desk.written_until_free.borrow_mut() = newer.map(str::to_string);
        assert_eq!(desk.paste(&target(Recheck::Copy)), expected);
        assert_eq!(desk.count("ctrl+v"), 0);
    }
}

#[test]
fn a_copy_delay_keeps_the_paste_away_from_when_the_system_looks() {
    let ms = Duration::from_millis;
    for (delay, expected) in [(80, 80), (149, 149), (150, 280), (279, 280), (280, 280)] {
        assert_eq!(clear_of(ms(delay), Some(ms(150)..ms(280))), ms(expected));
        assert_eq!(clear_of(ms(delay), None), ms(delay));
    }
}

// --------------------------------------------------------------------
// Capture
// --------------------------------------------------------------------

/// A capture that needs no keystroke. The app is named before anything else
/// is asked about it.
const LOOKED: [&str; 3] = ["keys", "identity", "read"];

#[test]
fn a_protected_field_is_neither_copied_nor_read() {
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        let desk = desk();
        *desk.read.borrow_mut() = SelectionRead::Protected;
        assert!(matches!(
            desk.capture(purpose),
            Err(TranslateError::ProtectedField)
        ));
        assert_eq!(*desk.log.borrow(), LOOKED);
    }
}

#[test]
fn without_the_permission_the_user_is_told_so() {
    let desk = desk();
    desk.permission.set(false);
    // Whatever else would be said about the clipboard.
    desk.plain.set(false);
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        assert!(matches!(
            desk.capture(purpose),
            Err(TranslateError::AccessibilityPermissionDenied)
        ));
    }
    assert!(desk.log.borrow().is_empty(), "nothing is read or sent");
}

#[test]
fn a_live_selection_opens_no_clipboard_for_the_picker() {
    // Whatever the control allows.
    for (writable, web) in [(false, false), (true, false), (false, true)] {
        let desk = desk();
        desk.selects(NativeSelection {
            writable,
            web,
            ..live(SOURCE)
        });
        desk.gestures.set(Gestures::Neither);
        let snapshot = desk.capture(CapturePurpose::Picker).unwrap();
        assert_eq!(snapshot.selected_text, SOURCE);
        assert!(!snapshot.last_highlighted);
        assert_eq!(*desk.log.borrow(), LOOKED);
    }
}

#[test]
fn a_live_selection_is_replaced_without_the_clipboard_where_the_app_allows_it() {
    let row = |writable, gestures| {
        let desk = desk();
        desk.selects(NativeSelection {
            writable,
            ..live(SOURCE)
        });
        desk.gestures.set(gestures);
        let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
        assert_eq!(snapshot.selected_text, SOURCE);
        assert_eq!(snapshot.html, None);
        assert_eq!(*desk.log.borrow(), LOOKED, "no clipboard");
        snapshot.target
    };
    assert_eq!(row(true, Gestures::CopyAndPaste), target(native()));
    // A write needs no keystroke.
    assert_eq!(row(true, Gestures::Neither), target(native()));
    assert_eq!(row(false, Gestures::CopyAndPaste), target(native()));
    assert_eq!(
        row(false, Gestures::CopyOnly(NoWrite::BuiltInTerminal)),
        target(never(NoWrite::BuiltInTerminal))
    );
    assert_eq!(
        row(false, Gestures::Neither),
        target(never(NoWrite::Unsafe))
    );
}

#[test]
fn an_app_that_says_nothing_is_selected_is_asked_by_copying() {
    let html = CopiedHtml::Html("<b>Guten</b> Morgen".into());
    // Some say so wrongly.
    for (text, html) in [("a\nb", CopiedHtml::None), (SOURCE, html.clone())] {
        let desk = desk();
        *desk.read.borrow_mut() = SelectionRead::Empty;
        desk.copies(text, html);
        let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
        assert_eq!(snapshot.selected_text, text);
        assert_eq!(snapshot.target.recheck, Recheck::Copy);
        assert_eq!(desk.count("ctrl+c"), 1);
    }
    // But this is the line that an editor copies for its caret.
    for (text, html) in [(SOURCE, CopiedHtml::None), ("let a = 1;\n", html)] {
        let desk = desk();
        *desk.read.borrow_mut() = SelectionRead::Empty;
        desk.copies(text, html);
        // The user may see a selection, so it is said who says otherwise.
        assert!(matches!(
            desk.capture(CapturePurpose::Replace),
            Err(TranslateError::AppReportsNoSelection)
        ));
        assert_eq!(*desk.clipboard.borrow(), "mine");
        // The picker shows it before anything is sent.
        let snapshot = desk.capture(CapturePurpose::Picker).unwrap();
        assert_eq!(snapshot.selected_text, text);
    }
    // Neither the app nor a copy has anything.
    let desk = desk();
    *desk.read.borrow_mut() = SelectionRead::Empty;
    *desk.copied.borrow_mut() = None;
    assert!(matches!(
        desk.capture(CapturePurpose::Replace),
        Err(TranslateError::NoSelectedText)
    ));
}

#[test]
fn a_line_that_the_app_did_not_announce_may_be_that_of_the_caret() {
    // Where apps announce what the user selects.
    let recheck = |read: SelectionRead, copied: &str, html: CopiedHtml| {
        let desk = desk();
        desk.announces.set(true);
        *desk.read.borrow_mut() = read;
        desk.copies(copied, html);
        let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
        assert_eq!(snapshot.selected_text, copied);
        snapshot.target.recheck
    };
    let announced = |text| SelectionRead::Text(highlighted(text));
    let nothing = SelectionRead::Unavailable;
    let html = CopiedHtml::Html("<b>Guten</b> Morgen".into());
    for (read, copied, html, expected) in [
        (announced(SOURCE), SOURCE, CopiedHtml::None, Recheck::Copy),
        (
            nothing.clone(),
            SOURCE,
            CopiedHtml::None,
            never(NoWrite::NotAnnounced),
        ),
        // Selected earlier.
        (
            announced("Guten"),
            SOURCE,
            CopiedHtml::None,
            never(NoWrite::NotAnnounced),
        ),
        // No editor copies its line like this.
        (nothing.clone(), SOURCE, html, Recheck::Copy),
        (nothing.clone(), "a\nb", CopiedHtml::None, Recheck::Copy),
    ] {
        assert_eq!(recheck(read.clone(), copied, html), expected, "{read:?}");
    }

    // Without asking the OS there is nothing to compare with.
    let desk = desk();
    desk.announces.set(true);
    let snapshot = desk
        .capture_in(SelectionMode::Copy, CapturePurpose::Replace)
        .unwrap();
    assert_eq!(snapshot.target.recheck, Recheck::Copy);
}

/// An action's shortcut sends the text at once, so it says when this may be
/// the line of the caret, whatever becomes of the result.
#[test]
fn an_action_hears_that_maybe_nothing_is_selected() {
    let html = || CopiedHtml::Html("<b>Guten</b> Morgen".into());
    let announced = |text| SelectionRead::Text(highlighted(text));
    for replaces in [false, true] {
        for (read, announces, copied, copied_html, expected) in [
            // Says that nothing is selected.
            (SelectionRead::Empty, false, SOURCE, CopiedHtml::None, true),
            (SelectionRead::Empty, false, "a = 1;\n", html(), true),
            (SelectionRead::Empty, false, SOURCE, html(), false),
            (SelectionRead::Empty, false, "a\nb", CopiedHtml::None, false),
            // Would have announced it.
            (
                SelectionRead::Unavailable,
                true,
                SOURCE,
                CopiedHtml::None,
                true,
            ),
            (SelectionRead::Unavailable, true, SOURCE, html(), false),
            (
                SelectionRead::Unavailable,
                true,
                "a\nb",
                CopiedHtml::None,
                false,
            ),
            (announced("Guten"), true, SOURCE, CopiedHtml::None, true),
            (announced(SOURCE), true, SOURCE, CopiedHtml::None, false),
            // Nothing is known.
            (
                SelectionRead::Unavailable,
                false,
                SOURCE,
                CopiedHtml::None,
                false,
            ),
        ] {
            let what = format!("{read:?} {copied:?} {copied_html:?}, replaces: {replaces}");
            let desk = desk();
            desk.announces.set(announces);
            *desk.read.borrow_mut() = read;
            desk.copies(copied, copied_html);
            let snapshot = desk.capture(CapturePurpose::Action { replaces }).unwrap();
            assert_eq!(snapshot.selected_text, copied);
            assert_eq!(snapshot.maybe_unselected, expected, "{what}");
            assert!(replaces || snapshot.html.is_none(), "{what}");
            assert_eq!(*desk.clipboard.borrow(), "mine");
            // The picker shows any text first.
            let snapshot = desk.capture(CapturePurpose::Picker).unwrap();
            assert!(!snapshot.maybe_unselected);
        }
    }
    // Reading the HTML takes time: only if it tells anything.
    let desk = desk();
    desk.copies(SOURCE, html());
    desk.capture(CapturePurpose::Action { replaces: false })
        .unwrap();
    assert_eq!(desk.count("read html"), 0);
}

/// Apart from that, an action reads like the shortcut that does the same.
#[test]
fn an_action_reads_like_the_picker_or_like_replace() {
    let html = CopiedHtml::Html("Guten <img src=\"x\"> Morgen".into());
    let reads: [&dyn Fn(&DeskState); 5] = [
        &|desk| {
            desk.copies(SOURCE, html.clone());
        },
        &|desk| {
            desk.selects(live(SOURCE));
        },
        &|desk| {
            desk.selects(web(SOURCE)).copies(SOURCE, html.clone());
        },
        &|desk| {
            desk.gestures.set(Gestures::Neither);
            desk.selects(highlighted("ls -l"));
        },
        &|desk| {
            desk.selects(highlighted("old"));
            desk.plain.set(false);
        },
    ];
    for (at, prepare) in reads.iter().enumerate() {
        for (replaces, same_as) in [
            (false, CapturePurpose::Picker),
            (true, CapturePurpose::Replace),
        ] {
            let captured = [CapturePurpose::Action { replaces }, same_as].map(|purpose| {
                let desk = desk();
                prepare(&desk);
                let captured = desk.capture(purpose);
                let log = desk.log.borrow().clone();
                (captured.map_err(|e| e.to_string()), log)
            });
            assert_eq!(captured[0], captured[1], "case {at}, replaces: {replaces}");
        }
    }
}

#[test]
fn a_live_selection_of_white_space_is_no_text() {
    let desk = desk();
    desk.selects(live(" \n"));
    assert!(matches!(
        desk.capture(CapturePurpose::Replace),
        Err(TranslateError::NoSelectedText)
    ));
    assert_eq!(*desk.log.borrow(), LOOKED);
}

fn web(text: &str) -> NativeSelection {
    NativeSelection {
        web: true,
        ..live(text)
    }
}

#[test]
fn web_content_is_copied_for_its_html_and_checked_through_the_os() {
    let desk = desk();
    let html = "<p><b>Guten</b> Morgen</p>";
    desk.selects(web(SOURCE))
        .copies("Guten Morgen\r\n", CopiedHtml::Html(html.into()));
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.html.as_deref(), Some(html));
    assert_eq!(snapshot.selected_text, SOURCE, "without the copy's break");
    assert_eq!(snapshot.target, with_paragraphs(native()));
    assert_eq!(*desk.clipboard.borrow(), "mine");

    // The copy says something else than the OS: check it by copying.
    let desk = self::desk();
    desk.selects(web(SOURCE)).copies("Guten", CopiedHtml::None);
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, "Guten");
    assert_eq!(snapshot.target, target(Recheck::Copy));
}

#[test]
fn web_content_without_a_copy_is_never_replaced() {
    // It may hold a picture that the text doesn't show.
    // The clipboard can't be put back, or nothing was copied.
    for (plain, copied) in [(false, true), (true, false)] {
        let desk = desk();
        desk.selects(web(SOURCE));
        desk.plain.set(plain);
        if !copied {
            *desk.copied.borrow_mut() = None;
        }
        let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
        assert_eq!(snapshot.selected_text, SOURCE);
        assert_eq!(snapshot.html, None);
        assert_eq!(snapshot.target, target(never(NoWrite::Unsafe)));
        assert_eq!(*desk.clipboard.borrow(), "mine");
    }
}

#[test]
fn a_text_that_may_be_cut_is_never_used_without_a_copy() {
    const ALL: &str = "eins\nzwei\ndrei";
    let editor = |seen: &str| NativeSelection {
        may_be_cut: true,
        ..web(seen)
    };
    // Some of its lines, or nothing but a line break in place of a long one.
    for seen in ["drei", "\n"] {
        for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
            let desk = desk();
            desk.selects(editor(seen)).copies(ALL, CopiedHtml::None);
            let snapshot = desk.capture(purpose).unwrap();
            assert_eq!(snapshot.selected_text, ALL, "{purpose:?} {seen:?}");
            assert_eq!(snapshot.target, target(Recheck::Copy));
            assert_eq!(*desk.clipboard.borrow(), "mine");

            // Also where nothing may be pasted.
            desk.gestures.set(Gestures::CopyOnly(NoWrite::Unsafe));
            let snapshot = desk.capture(purpose).unwrap();
            assert_eq!(snapshot.selected_text, ALL, "{purpose:?} {seen:?}");
            assert_eq!(snapshot.target.recheck, never(NoWrite::Unsafe));

            // Without a copy the user hears why, and nothing is sent.
            let plain = desk.plain.replace(false);
            assert!(matches!(
                desk.capture(purpose),
                Err(TranslateError::ClipboardNotPlain)
            ));
            desk.gestures.set(Gestures::CopyAndPaste);
            assert!(matches!(
                desk.capture(purpose),
                Err(TranslateError::ClipboardNotPlain)
            ));
            desk.plain.set(plain);
            *desk.copied.borrow_mut() = None;
            assert!(matches!(
                desk.capture(purpose),
                Err(TranslateError::NoSelectedText)
            ));
        }
    }
    // All of it was there after all.
    let desk = desk();
    desk.selects(editor(SOURCE));
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.target, target(native()));
}

fn highlighted(text: &str) -> NativeSelection {
    NativeSelection {
        range: None,
        focused: false,
        ..live(text)
    }
}

#[test]
fn a_terminal_gets_no_keystroke_and_offers_the_highlighted_text() {
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        let desk = desk();
        desk.gestures.set(Gestures::Neither);
        desk.selects(highlighted("ls -l"));
        let snapshot = desk.capture(purpose).unwrap();
        assert_eq!(snapshot.selected_text, "ls -l");
        assert!(snapshot.last_highlighted, "never sent unseen");
        assert_eq!(snapshot.target.recheck, never(NoWrite::Unsafe));
        assert_eq!(*desk.log.borrow(), LOOKED);

        *desk.read.borrow_mut() = SelectionRead::Unavailable;
        assert!(matches!(
            desk.capture(purpose),
            Err(TranslateError::NoSelectedText)
        ));
        assert_eq!(desk.count("ctrl+c"), 0);
    }
}

#[test]
fn highlighted_text_stands_in_only_for_a_copy_that_is_impossible() {
    // The clipboard can't be put back: the picker may show it.
    let desk = desk();
    desk.selects(highlighted("old"));
    desk.plain.set(false);
    let snapshot = desk.capture(CapturePurpose::Picker).unwrap();
    assert_eq!(snapshot.selected_text, "old");
    assert!(snapshot.last_highlighted);
    // Replacing may not use it.
    assert!(matches!(
        desk.capture(CapturePurpose::Replace),
        Err(TranslateError::ClipboardNotPlain)
    ));

    // Nothing copied, another app's copy, keys held: no stand-in.
    let refuses = |change: &dyn Fn(&DeskState)| {
        let desk = self::desk();
        desk.selects(highlighted("old"));
        change(&desk);
        desk.capture(CapturePurpose::Picker).unwrap_err()
    };
    assert!(matches!(
        refuses(&|desk| *desk.copied.borrow_mut() = None),
        TranslateError::NoSelectedText
    ));
    assert!(matches!(
        refuses(&|desk| desk.foreign_write.set(true)),
        TranslateError::ClipboardChangedDuringCapture
    ));
    assert!(matches!(
        refuses(&|desk| desk.keys_held_for.set(usize::MAX)),
        TranslateError::KeysHeld
    ));

    // A copy that works wins over it.
    let desk = self::desk();
    desk.selects(highlighted("old"));
    let snapshot = desk.capture(CapturePurpose::Picker).unwrap();
    assert_eq!(snapshot.selected_text, SOURCE);
    assert!(!snapshot.last_highlighted);
}

#[test]
fn a_copy_asks_for_html_only_to_replace() {
    let html = CopiedHtml::Html("<i>Guten Morgen</i>".into());
    let desk = desk();
    desk.copies(SOURCE, html.clone());
    let snapshot = desk.capture(CapturePurpose::Picker).unwrap();
    assert_eq!(snapshot.html, None);
    assert_eq!(desk.count("read html"), 0);

    desk.copies(SOURCE, html);
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.html.as_deref(), Some("<i>Guten Morgen</i>"));
    assert_eq!(snapshot.target, target(Recheck::Copy));

    desk.copies(SOURCE, CopiedHtml::Html("<p>Guten Morgen</p>".into()));
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.target, with_paragraphs(Recheck::Copy));
}

#[test]
fn an_app_that_may_only_be_copied_from_once_is_never_checked_or_written_to() {
    for why in [NoWrite::Unsafe, NoWrite::BuiltInTerminal] {
        let desk = desk();
        desk.gestures.set(Gestures::CopyOnly(why));
        let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
        assert_eq!(snapshot.target, target(never(why)));
        assert_eq!(desk.count("ctrl+c"), 1);

        assert_eq!(desk.check(&snapshot.target), SelectionCheck::No(why));
        assert_eq!(
            desk.paste(&snapshot.target),
            PasteDisposition::Unsupported,
            "also if someone asks for it"
        );
        assert!(desk.log.borrow().is_empty());
    }
}

#[test]
fn a_whole_line_copy_may_come_from_nothing_selected() {
    let recheck = |copied: &str, read: Option<NativeSelection>| {
        let desk = desk();
        desk.copies(copied, CopiedHtml::None);
        if let Some(read) = read {
            desk.selects(read);
        }
        let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
        assert_eq!(snapshot.selected_text, copied);
        snapshot.target.recheck
    };
    for line in ["let a = 1;\n", "let a = 1;\r\n"] {
        assert_eq!(recheck(line, None), never(NoWrite::Unsafe), "{line:?}");
    }
    // Several lines, or a part of one, are a selection.
    for text in ["let a = 1;", "a\nb\n", "\n\nb"] {
        assert_eq!(recheck(text, None), Recheck::Copy, "{text:?}");
    }
    // Highlighted with the mouse, line break included.
    assert_eq!(
        recheck("let a = 1;\n", Some(highlighted("let a = 1;\n"))),
        Recheck::Copy
    );
    // Highlighted earlier: the same words, but not this line.
    assert_eq!(
        recheck("let a = 1;\n", Some(highlighted("let a = 1;"))),
        never(NoWrite::NotAnnounced)
    );
}

#[test]
fn a_selection_with_more_than_text_is_never_replaced() {
    let recheck = |desk: &Desk| {
        let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
        snapshot.target.recheck
    };
    let table = || CopiedHtml::Html("<table><tr><td>Guten Morgen</table>".into());
    // Copied.
    let desk = desk();
    desk.copies(SOURCE, table());
    assert_eq!(recheck(&desk), never(NoWrite::Objects));
    // Web content that the OS can read as well.
    desk.selects(web(SOURCE));
    assert_eq!(recheck(&desk), never(NoWrite::Objects));
    // Native, also where the control could be written to.
    for writable in [false, true] {
        let desk = self::desk();
        desk.selects(NativeSelection {
            writable,
            ..live("a \u{fffc} b")
        });
        assert_eq!(recheck(&desk), never(NoWrite::Objects));
    }
    // An earlier reason stays.
    let desk = self::desk();
    desk.copies(SOURCE, table());
    desk.gestures
        .set(Gestures::CopyOnly(NoWrite::BuiltInTerminal));
    assert_eq!(recheck(&desk), never(NoWrite::BuiltInTerminal));
    // HTML that can't be read may hold anything.
    let desk = self::desk();
    desk.copies(SOURCE, CopiedHtml::Unreadable);
    assert_eq!(recheck(&desk), never(NoWrite::Unsafe));
}

#[test]
fn a_clipboard_that_was_never_used_is_as_good_as_any() {
    let desk = desk();
    desk.revision.set(0);
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, SOURCE);
    assert_eq!(*desk.clipboard.borrow(), "mine", "put back");

    desk.revision.set(0);
    assert_eq!(desk.check(&snapshot.target), SelectionCheck::Same);
}

#[test]
fn a_rich_clipboard_is_put_back_through_the_platform() {
    let desk = desk();
    desk.plain.set(false);
    *desk.rich.borrow_mut() = Some(RichClipboard(vec![(
        "public.html".into(),
        b"<b>mine</b>".to_vec(),
    )]));
    let snapshot = desk.capture(CapturePurpose::Picker).unwrap();
    assert_eq!(snapshot.selected_text, SOURCE);
    assert_eq!(desk.count("restore rich"), 1);
    assert_eq!(desk.count("restore"), 0);
    assert_eq!(*desk.clipboard.borrow(), "mine");

    // Nothing was copied: it is still there, and isn't touched.
    *desk.copied.borrow_mut() = None;
    let before = desk.revision.get();
    assert!(desk.capture(CapturePurpose::Picker).is_err());
    assert_eq!(desk.count("restore rich"), 1);
    assert_eq!(desk.revision.get(), before);

    // Not over another app's copy.
    desk.foreign_write.set(true);
    desk.copies(SOURCE, CopiedHtml::None);
    assert!(matches!(
        desk.capture(CapturePurpose::Picker),
        Err(TranslateError::ClipboardChangedDuringCapture)
    ));
    assert_eq!(desk.count("restore rich"), 1);
    assert_eq!(*desk.clipboard.borrow(), "theirs");
}

#[test]
fn contents_that_do_not_come_out_are_not_taken_for_an_empty_clipboard() {
    let desk = desk();
    desk.gives_nothing_out.set(true);
    assert!(matches!(
        desk.capture(CapturePurpose::Replace),
        Err(TranslateError::ClipboardNotPlain)
    ));
    assert_eq!(desk.count("ctrl+c"), 0);
    assert_eq!(desk.revision.get(), 1);
}

#[test]
fn a_clipboard_of_another_app_is_new_unless_it_holds_the_expected_text() {
    let check = |copied: &str| {
        let desk = desk();
        desk.foreign_owner.set(true);
        desk.copies(copied, CopiedHtml::None);
        let selection = desk.check(&target(Recheck::Copy));
        let clipboard = desk.clipboard.borrow().clone();
        (selection, clipboard)
    };
    let newer = (SelectionCheck::ClipboardChanged, "newer".to_string());
    assert_eq!(check("newer"), newer, "left there");
    // A clipboard manager has taken over the copy.
    assert_eq!(check(SOURCE), (SelectionCheck::Same, "mine".to_string()));

    // The same at capture, if the text is known from its announcement.
    let desk = self::desk();
    desk.foreign_owner.set(true);
    desk.selects(highlighted(SOURCE));
    assert!(desk.capture(CapturePurpose::Replace).is_ok());
    desk.copies("newer", CopiedHtml::None);
    assert!(matches!(
        desk.capture(CapturePurpose::Replace),
        Err(TranslateError::ClipboardChangedDuringCapture)
    ));
    assert_eq!(*desk.clipboard.borrow(), "newer");
}

/// How long each pause was, for a copy that takes as many milliseconds.
fn pauses(delay: u64, takes: u64) -> Vec<u64> {
    let waited = Cell::new(0);
    let pauses = RefCell::new(Vec::new());
    wait_for_copy(
        Duration::from_millis(delay),
        &|| waited.get() >= takes,
        &mut |time| {
            let time = time.as_millis() as u64;
            waited.set(waited.get() + time);
            pauses.borrow_mut().push(time);
        },
    );
    pauses.into_inner()
}

#[test]
fn a_late_copy_is_waited_for_but_not_forever() {
    assert_eq!(pauses(80, 5), [80], "the usual case takes no longer");
    assert_eq!(pauses(80, 80), [80]);
    // Then some time for the rest of it.
    assert_eq!(pauses(80, 95), [80, 10, 10, 50]);
    let gave_up = pauses(80, u64::MAX);
    assert_eq!(gave_up.iter().sum::<u64>(), 500);
    assert_eq!(pauses(900, u64::MAX), [900], "the longer delay is over");
}

#[test]
fn a_late_copy_is_read_and_the_clipboard_put_back_after_it() {
    let desk = desk();
    desk.copy_takes.set(5);
    let snapshot = desk.capture(CapturePurpose::Replace).unwrap();
    assert_eq!(snapshot.selected_text, SOURCE);
    assert!(desk.copy_on_its_way.borrow().is_none());
    assert_eq!(*desk.clipboard.borrow(), "mine");
}

#[test]
fn a_rich_clipboard_that_cannot_be_put_back_is_left_alone() {
    // A format that can't be restored.
    let desk = desk();
    desk.plain.set(false);
    assert!(matches!(
        desk.capture(CapturePurpose::Replace),
        Err(TranslateError::ClipboardNotPlain)
    ));
    // Changed while its formats were read.
    *desk.rich.borrow_mut() = Some(RichClipboard(vec![]));
    desk.write_during_rich_snapshot.set(true);
    assert!(matches!(
        desk.capture(CapturePurpose::Replace),
        Err(TranslateError::ClipboardChangedDuringCapture)
    ));
    assert_eq!(desk.count("ctrl+c") + desk.count("restore rich"), 0);
}

#[test]
fn copy_mode_never_asks_the_os() {
    let desk = desk();
    desk.selects(NativeSelection {
        writable: true,
        ..live("something else")
    });
    let snapshot = desk
        .capture_in(SelectionMode::Copy, CapturePurpose::Replace)
        .unwrap();
    assert_eq!(snapshot.selected_text, SOURCE);
    assert_eq!(snapshot.target, target(Recheck::Copy));
    assert_eq!(desk.count("read"), 0);
    // So nothing is written through it either.
    assert_eq!(
        write_selection_with(&desk, &snapshot.target, SOURCE, "Good morning"),
        NativeWrite::NotWritten
    );
    assert_eq!(desk.count("write"), 0);
}

// --------------------------------------------------------------------
// Check, write, paste
// --------------------------------------------------------------------

#[test]
fn the_same_text_may_differ_in_line_endings_and_a_last_break() {
    assert!(same_text("a\r\nb", "a\nb"));
    assert!(same_text("a\rb\n", "a\nb"));
    assert!(same_text("a", "a\r\n"));
    assert!(!same_text("a", "a\n\n"));
    assert!(!same_text("a", "a "));
    assert!(!same_text("a", "A"));
}

#[test]
fn a_check_by_copy_compares_and_puts_the_clipboard_back() {
    let target = target(Recheck::Copy);
    let desk = desk();
    assert_eq!(desk.check(&target), SelectionCheck::Same);
    assert_eq!(*desk.clipboard.borrow(), "mine");
    assert_eq!(desk.count("ctrl+c"), 1);

    desk.copies("Guten Abend", CopiedHtml::None);
    assert_eq!(desk.check(&target), SelectionCheck::Different);
    assert_eq!(*desk.clipboard.borrow(), "mine");

    // Nothing selected any more.
    *desk.copied.borrow_mut() = None;
    assert_eq!(desk.check(&target), SelectionCheck::Different);
    assert_eq!(*desk.clipboard.borrow(), "mine");

    // Another app writes meanwhile: its copy stays.
    desk.copies(SOURCE, CopiedHtml::None);
    desk.foreign_write.set(true);
    assert_eq!(desk.check(&target), SelectionCheck::ClipboardChanged);
    assert_eq!(*desk.clipboard.borrow(), "theirs");
}

#[test]
fn a_clipboard_that_could_be_put_back_at_capture_and_cannot_now_has_changed() {
    let desk = desk();
    desk.plain.set(false);
    assert_eq!(
        desk.check(&target(Recheck::Copy)),
        SelectionCheck::ClipboardChanged
    );
    assert_eq!(desk.count("ctrl+c"), 0);
}

#[test]
fn a_native_check_needs_the_same_text_at_the_same_place() {
    let target = target(native());
    let check = |read: SelectionRead| {
        let desk = desk();
        *desk.read.borrow_mut() = read;
        let answer = desk.check(&target);
        assert_eq!(desk.revision.get(), 1, "no clipboard");
        assert_eq!(desk.count("ctrl+c"), 0);
        answer
    };
    let text = SelectionRead::Text;
    assert_eq!(check(text(live(SOURCE))), SelectionCheck::Same);
    assert_eq!(check(text(live("Guten Abend"))), SelectionCheck::Different);
    let elsewhere = NativeSelection {
        range: Some((40, 12)),
        ..live(SOURCE)
    };
    assert_eq!(check(text(elsewhere)), SelectionCheck::Different);
    assert_eq!(check(text(highlighted(SOURCE))), SelectionCheck::Different);
    assert_eq!(check(SelectionRead::Empty), SelectionCheck::Different);
    assert_eq!(check(SelectionRead::Protected), SelectionCheck::Different);
    // Silence says nothing about the selection.
    assert_eq!(
        check(SelectionRead::Unavailable),
        SelectionCheck::No(NoWrite::NoAnswer)
    );
}

#[test]
fn an_app_that_is_busy_at_the_check_gets_a_second_chance() {
    let desk = desk();
    *desk.read_patiently.borrow_mut() = Some(SelectionRead::Text(live(SOURCE)));
    assert_eq!(desk.check(&target(native())), SelectionCheck::Same);
    assert_eq!(desk.count("read patiently"), 1);
    *desk.read_patiently.borrow_mut() = Some(SelectionRead::Empty);
    assert_eq!(desk.check(&target(native())), SelectionCheck::Different);
    // An answer is an answer.
    *desk.read.borrow_mut() = SelectionRead::Empty;
    assert_eq!(desk.check(&target(native())), SelectionCheck::Different);
    assert_eq!(desk.count("read patiently"), 0);
}

#[test]
fn an_app_that_turns_out_to_be_a_terminal_gets_no_key() {
    for recheck in [Recheck::Copy, native()] {
        for (gestures, why) in [
            (Gestures::Neither, NoWrite::Unsafe),
            (Gestures::CopyOnly(NoWrite::Unsafe), NoWrite::Unsafe),
            (
                Gestures::CopyOnly(NoWrite::BuiltInTerminal),
                NoWrite::BuiltInTerminal,
            ),
        ] {
            let desk = desk();
            desk.selects(live(SOURCE));
            desk.gestures.set(gestures);
            let answer = desk.check(&target(recheck.clone()));
            assert_eq!(answer, SelectionCheck::No(why));
            assert_eq!(desk.count("ctrl+c"), 0);
        }
    }
}

#[test]
fn no_key_goes_to_an_app_the_user_moved_to_or_that_has_no_name() {
    for recheck in [Recheck::Copy, native()] {
        let desk = desk();
        desk.focus.set(Some(8));
        assert_eq!(
            desk.check(&target(recheck.clone())),
            SelectionCheck::Different
        );
        desk.focus.set(None);
        assert_eq!(
            desk.check(&target(recheck.clone())),
            SelectionCheck::No(NoWrite::Unsafe)
        );
        let nameless = DesktopTarget {
            identity: None,
            ..target(recheck)
        };
        assert_eq!(desk.check(&nameless), SelectionCheck::No(NoWrite::Unsafe));
        assert_eq!(desk.count("ctrl+c"), 0);
        assert_eq!(desk.revision.get(), 1);
    }
}

#[test]
fn an_app_that_does_not_name_its_control_is_only_copied_from() {
    for purpose in [CapturePurpose::Picker, CapturePurpose::Replace] {
        let desk = desk();
        desk.exact.set(false);
        let snapshot = desk.capture(purpose).unwrap();
        assert_eq!(snapshot.selected_text, SOURCE);

        // The user has moved on to another app with a selection, while the
        // slow one was asked.
        desk.log.borrow_mut().clear();
        desk.focus_after_read.set(Some(8));
        assert!(matches!(
            desk.capture(purpose),
            Err(TranslateError::NoSelectedText)
        ));
        assert_eq!(desk.count("ctrl+c"), 0);
    }
    for recheck in [Recheck::Copy, native()] {
        let desk = desk();
        let unnamed = DesktopTarget {
            identity: Some(DestinationIdentity::inexact_for_test(41, 7)),
            ..target(recheck.clone())
        };
        // Whether or not it says it now.
        for exact in [false, true] {
            desk.exact.set(exact);
            desk.selects(NativeSelection {
                writable: true,
                ..live(SOURCE)
            });
            assert_eq!(desk.check(&unnamed), SelectionCheck::No(NoWrite::Unsafe));
            assert_eq!(
                write_selection_with(&desk, &unnamed, SOURCE, "Good morning"),
                NativeWrite::NotWritten
            );
            assert_eq!(desk.paste(&unnamed), PasteDisposition::Unsupported);
        }
        // It did at capture, but not now.
        desk.exact.set(false);
        let named = target(recheck);
        assert_eq!(desk.check(&named), SelectionCheck::No(NoWrite::NoAnswer));
        assert_eq!(
            write_selection_with(&desk, &named, SOURCE, "Good morning"),
            NativeWrite::NotWritten
        );
        assert_eq!(desk.paste(&named), PasteDisposition::TargetChanged);
        for key in ["ctrl+c", "ctrl+v", "write"] {
            assert_eq!(desk.count(key), 0, "{key}");
        }
    }
}

#[test]
fn several_lines_never_go_to_a_field_for_one() {
    let desk = desk();
    desk.one_line.set(true);
    desk.selects(NativeSelection {
        writable: true,
        ..live(SOURCE)
    });
    let write = |recheck, result: &str| {
        let outcome = write_selection_with(&desk, &target(recheck), SOURCE, result);
        (outcome, desk.log.take().contains(&"write"))
    };
    let refused = (NativeWrite::Refused(NoWrite::OneLine), false);
    let left_to_paste = (NativeWrite::NotWritten, false);
    // Whichever way it was read: a paste would be cut as well.
    for recheck in [native(), Recheck::Copy] {
        for result in ["Good\nmorning", "Good\r\nmorning", "Good\rmorning"] {
            assert_eq!(write(recheck.clone(), result), refused, "{result:?}");
        }
    }
    assert_eq!(
        write(native(), "Good morning"),
        (NativeWrite::Replaced, true)
    );
    assert_eq!(write(Recheck::Copy, "Good morning"), left_to_paste);
    // For another reason, which is the one to tell.
    let recheck = never(NoWrite::BuiltInTerminal);
    assert_eq!(write(recheck, "Good\nmorning"), left_to_paste);

    desk.one_line.set(false);
    assert_eq!(write(Recheck::Copy, "Good\nmorning"), left_to_paste);
}

#[test]
fn a_write_in_place_needs_focus_range_and_the_exact_text() {
    let writable = || NativeSelection {
        writable: true,
        ..live(SOURCE)
    };
    let written = |change: &dyn Fn(&DeskState), recheck: Recheck| {
        let desk = desk();
        desk.selects(writable());
        change(&desk);
        let outcome = write_selection_with(&desk, &target(recheck), SOURCE, "Good morning");
        assert_eq!(
            outcome == NativeWrite::Replaced,
            desk.count("write") == 1,
            "asked exactly when it may"
        );
        outcome
    };
    let nothing: &dyn Fn(&DeskState) = &|_| {};
    assert_eq!(written(nothing, native()), NativeWrite::Replaced);

    let refused = NativeWrite::NotWritten;
    assert_eq!(written(nothing, Recheck::Copy), refused);
    assert_eq!(written(nothing, never(NoWrite::Objects)), refused);
    assert_eq!(written(&|desk| desk.focus.set(Some(8)), native()), refused);
    assert_eq!(written(&|desk| desk.focus.set(None), native()), refused);
    assert_eq!(
        written(&|desk| desk.keys_held_for.set(usize::MAX), native()),
        refused
    );
    for changed in [
        live(SOURCE),
        highlighted(SOURCE),
        NativeSelection {
            text: "Guten Morgen\n".into(),
            ..writable()
        },
        NativeSelection {
            range: Some((4, 12)),
            ..writable()
        },
    ] {
        let change = |desk: &DeskState| {
            desk.selects(changed.clone());
        };
        assert_eq!(written(&change, native()), refused, "{changed:?}");
    }
}

#[test]
fn after_a_paste_the_os_says_whether_the_text_is_gone() {
    let target = target(native());
    let outcome = |after: SelectionRead| {
        let desk = desk();
        desk.selects(live(SOURCE));
        *desk.read_after_paste.borrow_mut() = Some(after);
        let outcome = desk.paste(&target);
        assert_eq!(desk.count("ctrl+v"), 1);
        assert_eq!(desk.count("ctrl+c"), 0, "a copy could overtake the paste");
        outcome
    };
    assert_eq!(outcome(SelectionRead::Empty), PasteDisposition::Confirmed);
    assert_eq!(
        outcome(SelectionRead::Text(live("something else"))),
        PasteDisposition::Confirmed
    );
    assert_eq!(
        outcome(SelectionRead::Unavailable),
        PasteDisposition::Sent,
        "no answer is no confirmation"
    );
    assert_eq!(
        outcome(SelectionRead::Text(live(SOURCE))),
        PasteDisposition::NotAccepted
    );

    // A slow app gets fewer looks, and what it said counts.
    let desk = desk();
    desk.selects(live(SOURCE));
    desk.read_takes.set(Duration::from_millis(200));
    assert_eq!(desk.paste(&target), PasteDisposition::NotAccepted);
    assert_eq!(desk.count("read"), 3);
    // Its focus is unknown by the time this one answers.
    desk.read_takes.set(Duration::from_millis(600));
    assert_eq!(desk.paste(&target), PasteDisposition::Sent);
    assert_eq!(desk.count("read"), 1);

    // The user has moved on: nothing can be said about this app.
    let desk = self::desk();
    desk.selects(live(SOURCE));
    desk.focus_after_paste.set(Some(9));
    assert_eq!(desk.paste(&target), PasteDisposition::Sent);
}
