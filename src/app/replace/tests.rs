//! What becomes of a selection and its result, through the real app over an
//! in-memory desktop.

use std::sync::{Arc, Mutex};

use crate::app::channels::HotkeyAction;
use crate::app::flow_tests::job;
use crate::app::held::{HeldKind, Job};
use crate::app::test_support::{test_app_with_desktop, FakeDesktop};
use crate::app::{AppState, ClipApp};
use crate::desktop_io::{DesktopTarget, PasteDisposition, SelectionCheck};
use crate::markup::parse;
use crate::notify::Replacement;
use crate::platform::{Gestures, NativeSelection, NativeWrite, NoWrite, SelectionRead};
use crate::translator::Translated;
use crate::ui::held::HeldListOutcome;
use crate::ui::prompt::SourceKind;
use crate::ui::result::{BEFORE_REPLACEMENT, CLIPBOARD_CHANGED, COPY_FAILED};
use crate::ui::size_confirm::SizeConfirmOutcome;

struct Fixture {
    _dir: tempfile::TempDir,
    app: ClipApp,
    desktop: Arc<Mutex<FakeDesktop>>,
    history: Arc<crate::history::store::History>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let glossary = dir.path().join("glossary.toml");
    std::fs::write(&glossary, "").unwrap();
    let (mut app, desktop) = test_app_with_desktop(glossary);
    let history = Arc::new(
        crate::history::store::History::in_memory(zeroize::Zeroizing::new([7u8; 32])).unwrap(),
    );
    app.history = Some(Arc::clone(&history));
    app.history_disabled
        .store(false, std::sync::atomic::Ordering::Relaxed);
    app.cfg.history.enabled = true;
    desktop.lock().unwrap().text = Some("mine".into());
    Fixture {
        _dir: dir,
        app,
        desktop,
        history,
    }
}

impl Fixture {
    fn set(&self, change: impl FnOnce(&mut FakeDesktop)) {
        change(&mut self.desktop.lock().unwrap());
    }

    /// Deliver "Hello" for the source "Hallo" into window 7.
    fn deliver(&mut self) -> Replacement {
        self.deliver_to(7)
    }

    fn deliver_to(&mut self, window: u64) -> Replacement {
        let mut job = job("Hallo", false);
        job.clipboard_mark.revision = self.desktop.lock().unwrap().revision;
        let target = DesktopTarget::for_test(41, window);
        self.app.deliver_replacement(job, "Hello".into(), &target)
    }

    fn clipboard(&self) -> Option<String> {
        self.desktop.lock().unwrap().text.clone()
    }

    fn html(&self) -> Option<String> {
        self.desktop.lock().unwrap().html.clone()
    }

    fn calls(&self) -> Vec<&'static str> {
        self.desktop.lock().unwrap().calls.clone()
    }

    fn held(&self) -> Vec<&'static str> {
        self.app
            .held
            .iter()
            .map(|item| match item.kind {
                HeldKind::Original => "original",
                HeldKind::Result { .. } => "result",
                HeldKind::Problem { .. } => "problem",
            })
            .collect()
    }

    /// Results recorded in History, newest first. The rows are written by
    /// tasks on the app's runtime.
    fn recorded(&self) -> Vec<String> {
        self.app.runtime.block_on(async {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
        });
        self.history
            .query(&crate::history::store::QueryFilter::default(), 100)
            .unwrap()
            .entries
            .into_iter()
            .map(|entry| entry.result.unwrap().to_string())
            .collect()
    }

    fn tray_offers_original(&self) -> bool {
        self.app.compute_tray_activity().replaced
    }
}

fn ctx() -> egui::Context {
    egui::Context::default()
}

fn held_because(reason: &'static str) -> Replacement {
    Replacement::Held {
        action: "Translate to English".into(),
        reason,
    }
}

// --------------------------------------------------------------------
// In place
// --------------------------------------------------------------------

#[test]
fn a_replacement_in_place_leaves_a_newer_clipboard_alone() {
    let mut f = fixture();
    let job = job("Hallo", false);
    f.set(|d| {
        d.native_write = NativeWrite::Replaced;
        d.external_copy("newer");
    });
    let target = DesktopTarget::for_test(41, 7);
    let outcome = f.app.deliver_replacement(job, "Hello".into(), &target);
    assert_eq!(outcome, Replacement::InPlace);
    assert_eq!(f.clipboard().as_deref(), Some("newer"));
    assert_eq!(f.calls(), ["write"], "neither checked nor pasted");
    assert!(f.app.held.is_empty());
    assert_eq!(f.recorded(), ["Hello"]);
}

#[test]
fn an_unconfirmed_write_is_never_pasted_and_holds_the_original() {
    let mut f = fixture();
    f.set(|d| d.native_write = NativeWrite::Unconfirmed);
    assert_eq!(
        f.deliver(),
        Replacement::Unconfirmed {
            result_copied: true
        }
    );
    assert_eq!(f.calls(), ["write"]);
    assert_eq!(f.clipboard().as_deref(), Some("Hello"));
    assert_eq!(f.held(), ["original"]);
    assert_eq!(f.recorded(), ["Hello"]);
    assert!(!f.tray_offers_original(), "it is in held work already");

    // Quitting would lose it, so it asks.
    f.app.request_quit(&ctx());
    assert!(matches!(f.app.app_state, AppState::ConfirmingQuit { .. }));
}

#[test]
fn an_unconfirmed_write_holds_the_result_too_over_a_newer_copy() {
    let mut f = fixture();
    let job = job("Hallo", false);
    f.set(|d| {
        d.native_write = NativeWrite::Unconfirmed;
        d.external_copy("newer");
    });
    let target = DesktopTarget::for_test(41, 7);
    assert_eq!(
        f.app.deliver_replacement(job, "Hello".into(), &target),
        Replacement::Unconfirmed {
            result_copied: false
        }
    );
    assert_eq!(f.clipboard().as_deref(), Some("newer"));
    let mut held = f.held();
    held.sort_unstable();
    assert_eq!(held, ["original", "result"]);
    let ids: std::collections::HashSet<_> = f.app.held.iter().map(|item| item.id).collect();
    assert_eq!(ids.len(), 2, "two items, not one replacing the other");
    assert!(f.recorded().is_empty(), "nothing was delivered");
}

#[test]
fn a_held_original_can_be_shown_and_copied_and_is_no_result() {
    let mut f = fixture();
    f.set(|d| d.native_write = NativeWrite::Unconfirmed);
    f.deliver();
    assert_eq!(f.recorded().len(), 1);

    let id = f.app.held[0].id;
    let model = f.app.held_list_model(false);
    assert_eq!(model.items[0].status, "Original text");
    f.app.app_state = AppState::ShowingHeld {
        expanded: false,
        from_picker: false,
    };
    f.app
        .apply_held_list_outcome(&ctx(), HeldListOutcome::Show(id));
    let AppState::ShowingResult { banner, item } = &f.app.app_state else {
        panic!("not shown: {}", f.app.app_state.label());
    };
    assert_eq!(banner.as_deref(), Some(BEFORE_REPLACEMENT));
    assert_eq!(item.text(), Some("Hallo"));

    let item = item.clone();
    f.app.copy_result(&ctx(), item);
    assert_eq!(f.clipboard().as_deref(), Some("Hallo"));
    assert_eq!(f.recorded().len(), 1, "an original is not a result");
}

// --------------------------------------------------------------------
// Through the clipboard
// --------------------------------------------------------------------

#[test]
fn a_paste_is_checked_first_and_offers_the_original_in_the_tray() {
    let mut f = fixture();
    assert!(!f.tray_offers_original());
    f.set(|d| d.disposition = PasteDisposition::Confirmed);
    assert_eq!(f.deliver(), Replacement::Pasted);
    assert_eq!(f.calls(), ["write", "check", "paste"]);
    assert_eq!(f.clipboard().as_deref(), Some("Hello"));
    assert_eq!(f.recorded(), ["Hello"], "one row per delivery");
    assert!(f.app.held.is_empty(), "a confirmed one leaves no work");

    assert!(f.tray_offers_original());
    f.app.copy_last_replaced();
    assert_eq!(f.clipboard().as_deref(), Some("Hallo"));
    assert_eq!(f.recorded().len(), 1);
}

#[test]
fn a_failed_copy_of_the_last_replaced_text_keeps_it() {
    let mut f = fixture();
    f.deliver();
    f.set(|d| d.fail_writes = true);
    f.app.copy_last_replaced();
    assert!(f.tray_offers_original());
    f.set(|d| d.fail_writes = false);
    f.app.copy_last_replaced();
    assert_eq!(f.clipboard().as_deref(), Some("Hallo"));
}

#[test]
fn an_app_that_cannot_confirm_a_paste_is_mentioned_once() {
    let mut f = fixture();
    assert_eq!(f.deliver(), Replacement::PasteSent { hint: true });
    assert_eq!(f.deliver(), Replacement::PasteSent { hint: false });
    // Another window of the same app.
    assert_eq!(f.deliver_to(8), Replacement::PasteSent { hint: false });
    // Another app.
    let other = DesktopTarget::for_test(42, 7);
    let mut job = job("Hallo", false);
    job.clipboard_mark.revision = f.desktop.lock().unwrap().revision;
    assert_eq!(
        f.app.deliver_replacement(job, "Hello".into(), &other),
        Replacement::PasteSent { hint: true }
    );
}

#[test]
fn a_selection_that_may_not_be_replaced_gets_a_copied_result() {
    let rows = [
        (SelectionCheck::Different, Replacement::Changed),
        (
            SelectionCheck::No(NoWrite::Objects),
            Replacement::NotHere(NoWrite::Objects),
        ),
        (
            SelectionCheck::No(NoWrite::BuiltInTerminal),
            Replacement::NotHere(NoWrite::BuiltInTerminal),
        ),
        (
            SelectionCheck::No(NoWrite::NoAnswer),
            Replacement::NotHere(NoWrite::NoAnswer),
        ),
        (
            SelectionCheck::No(NoWrite::Unsafe),
            Replacement::NotHere(NoWrite::Unsafe),
        ),
    ];
    for (check, expected) in rows {
        let mut f = fixture();
        f.set(|d| d.check = check);
        assert_eq!(f.deliver(), expected);
        assert_eq!(f.calls(), ["write", "check"], "never pasted");
        assert_eq!(f.clipboard().as_deref(), Some("Hello"));
        assert_eq!(f.recorded(), ["Hello"]);
        assert!(!f.tray_offers_original(), "nothing was replaced");
        assert!(f.app.held.is_empty());
    }
}

#[test]
fn what_the_field_would_cut_off_is_not_pasted() {
    let mut f = fixture();
    f.set(|d| {
        d.native_write = NativeWrite::Refused(NoWrite::OneLine);
        d.disposition = PasteDisposition::Confirmed;
    });
    assert_eq!(f.deliver(), Replacement::NotHere(NoWrite::OneLine));
    assert_eq!(f.calls(), ["write"]);
    assert_eq!(f.clipboard().as_deref(), Some("Hello"));
    assert_eq!(f.recorded(), ["Hello"]);
    assert!(!f.tray_offers_original());
}

#[test]
fn a_paste_that_did_not_happen_is_no_replacement() {
    let rows = [
        (PasteDisposition::TargetChanged, Replacement::Changed),
        (
            PasteDisposition::ClipboardInUse,
            Replacement::ClipboardInUse,
        ),
        (
            PasteDisposition::Unsupported,
            Replacement::NotHere(NoWrite::Unsafe),
        ),
    ];
    for (disposition, expected) in rows {
        let mut f = fixture();
        f.set(|d| d.disposition = disposition);
        assert_eq!(f.deliver(), expected);
        assert_eq!(f.clipboard().as_deref(), Some("Hello"));
        assert_eq!(f.recorded(), ["Hello"]);
        assert!(!f.tray_offers_original());
    }
}

#[test]
fn a_newer_copy_is_not_pasted_and_the_result_is_held() {
    let mut f = fixture();
    f.set(|d| d.disposition = PasteDisposition::ClipboardChanged);
    let outcome = f.deliver();
    assert!(matches!(outcome, Replacement::Held { .. }), "{outcome:?}");
    assert_eq!(f.app.held.len(), 1);
    assert!(f.recorded().is_empty(), "copying it from there records it");
    assert!(!f.tray_offers_original());
}

#[test]
fn a_paste_that_may_still_arrive_keeps_the_original() {
    let mut f = fixture();
    f.set(|d| d.disposition = PasteDisposition::NotAccepted);
    assert_eq!(f.deliver(), Replacement::NotAccepted);
    assert_eq!(f.calls(), ["write", "check", "paste"], "pasted once");
    assert_eq!(f.clipboard().as_deref(), Some("Hello"));
    assert_eq!(f.recorded(), ["Hello"]);
    assert!(f.tray_offers_original());
}

#[test]
fn a_copy_made_before_or_during_the_check_holds_the_result() {
    // Before: the app isn't even asked for its selection again.
    let mut f = fixture();
    let earlier = job("Hallo", false);
    f.set(|d| d.external_copy("newer"));
    let target = DesktopTarget::for_test(41, 7);
    assert_eq!(
        f.app.deliver_replacement(earlier, "Hello".into(), &target),
        held_because(CLIPBOARD_CHANGED)
    );
    assert_eq!(f.calls(), ["write"]);
    assert_eq!(f.clipboard().as_deref(), Some("newer"));
    assert_eq!(f.held(), ["result"]);

    // During.
    let mut f = fixture();
    f.set(|d| {
        d.copy_during_check = Some("newer".into());
        d.check = SelectionCheck::ClipboardChanged;
    });
    assert_eq!(f.deliver(), held_because(CLIPBOARD_CHANGED));
    assert_eq!(f.calls(), ["write", "check"]);
    assert_eq!(f.clipboard().as_deref(), Some("newer"));
    assert_eq!(f.held(), ["result"]);
    assert!(f.recorded().is_empty());
}

#[test]
fn the_space_around_the_selection_stays() {
    for (source, expected) in [
        ("Hallo\n", "Hello\n"),
        ("Hallo\r\n", "Hello\r\n"),
        ("\t  Hallo \n\n", "\t  Hello \n\n"),
        ("Hallo", "Hello"),
        ("\u{a0}Hallo", "\u{a0}Hello"),
    ] {
        let deliver = |change: &dyn Fn(&mut FakeDesktop)| {
            let mut f = fixture();
            f.set(change);
            let target = DesktopTarget::for_test(41, 7);
            let outcome = f
                .app
                .deliver_replacement(job(source, false), "Hello".into(), &target);
            let offered = f.desktop.lock().unwrap().offered_in_place.clone();
            assert_eq!(offered.as_deref(), Some(expected));
            // What is shown and kept is the result alone.
            assert_eq!(f.recorded(), ["Hello"]);
            (outcome, f.clipboard().unwrap())
        };
        let (outcome, _) = deliver(&|d| d.native_write = NativeWrite::Replaced);
        assert_eq!(outcome, Replacement::InPlace);
        for disposition in [
            PasteDisposition::Sent,
            PasteDisposition::Confirmed,
            PasteDisposition::NotAccepted,
        ] {
            let (_, clipboard) = deliver(&|d| d.disposition = disposition);
            assert_eq!(clipboard, expected, "it may still be read");
        }

        // Not pasted: a result for the user to paste.
        let (outcome, clipboard) = deliver(&|d| d.disposition = PasteDisposition::TargetChanged);
        assert_eq!(
            (outcome, clipboard.as_str()),
            (Replacement::Changed, "Hello")
        );
        let (outcome, clipboard) = deliver(&|d| d.check = SelectionCheck::Different);
        assert_eq!(
            (outcome, clipboard.as_str()),
            (Replacement::Changed, "Hello")
        );
    }

    // The same words with the same space around them are no change.
    let mut f = fixture();
    let target = DesktopTarget::for_test(41, 7);
    let outcome = f
        .app
        .deliver_replacement(job("  Hallo\n", false), "Hallo".into(), &target);
    assert!(matches!(outcome, Replacement::NothingToChange { .. }));
    assert!(f.calls().is_empty());
}

#[test]
fn line_breaks_become_those_of_the_source() {
    let plain = DesktopTarget::for_test(41, 7);
    let paragraphs = DesktopTarget::with_paragraphs_for_test(41, 7);
    for (source, result, target, expected) in [
        ("a\r\nb\r\n", "c\nd", &plain, "c\r\nd\r\n"),
        ("a\r\nb", "c\r\nd\n", &plain, "c\r\nd"),
        ("a\nb", "c\r\nd", &plain, "c\nd"),
        // Paragraphs are copied with an empty line after them.
        ("a\n\n", "c", &paragraphs, "c\n"),
        ("a\r\n\r\n", "c", &paragraphs, "c\r\n"),
        ("a \n \n", "c", &paragraphs, "c \n"),
        ("a\n\nb", "c\n\nd", &paragraphs, "c\n\nd"),
        ("\n a ", "c", &paragraphs, "\n c "),
        // Elsewhere, the user has selected the empty line.
        ("a\n\n", "c", &plain, "c\n\n"),
    ] {
        let mut f = fixture();
        f.app
            .deliver_replacement(job(source, false), result.into(), target);
        let offered = f.desktop.lock().unwrap().offered_in_place.clone();
        assert_eq!(offered.as_deref(), Some(expected), "{source:?}");
        assert_eq!(f.clipboard().as_deref(), Some(expected));
    }

    // The empty line alone is no change.
    let mut f = fixture();
    let outcome = f
        .app
        .deliver_replacement(job("Hallo\n\n", false), "Hallo".into(), &paragraphs);
    assert!(matches!(outcome, Replacement::NothingToChange { .. }));
    assert!(f.calls().is_empty());
}

#[test]
fn a_newer_copy_wins_whatever_the_check_finds() {
    for revision in [Some(1), None] {
        for check in [
            SelectionCheck::Same,
            SelectionCheck::Different,
            SelectionCheck::No(NoWrite::Unsafe),
        ] {
            for check_copies in [false, true] {
                let mut f = fixture();
                f.set(|d| {
                    d.revision = revision;
                    d.check = check;
                    d.check_copies = check_copies;
                    d.copy_during_check = Some("newer".into());
                });
                let mut job = job("Hallo", false);
                job.clipboard_mark = f.app.capture_clipboard_mark();
                let target = DesktopTarget::for_test(41, 7);
                let outcome = f.app.deliver_replacement(job, "Hello".into(), &target);
                assert_eq!(outcome, held_because(CLIPBOARD_CHANGED), "{check:?}");
                assert_eq!(f.clipboard().as_deref(), Some("newer"));
                assert_eq!(f.calls(), ["write", "check"]);
                assert_eq!(f.held(), ["result"]);
            }
        }
    }
}

#[test]
fn the_checks_own_copy_is_no_newer_copy() {
    for revision in [Some(1), None] {
        let mut f = fixture();
        f.set(|d| {
            d.revision = revision;
            d.check_copies = true;
        });
        let mut job = job("Hallo", false);
        job.clipboard_mark = f.app.capture_clipboard_mark();
        let target = DesktopTarget::for_test(41, 7);
        let outcome = f.app.deliver_replacement(job, "Hello".into(), &target);
        assert_eq!(outcome, Replacement::PasteSent { hint: true });
        assert_eq!(f.clipboard().as_deref(), Some("Hello"));
    }
}

#[test]
fn a_copy_during_a_check_through_the_os_is_noticed_as_well() {
    // That check doesn't touch the clipboard, so the mark from the capture
    // still counts afterwards.
    let mut f = fixture();
    f.set(|d| d.copy_during_check = Some("newer".into()));
    let target = DesktopTarget::native_for_test(41, 7);
    let outcome = f
        .app
        .deliver_replacement(job("Hallo", false), "Hello".into(), &target);
    assert_eq!(outcome, held_because(CLIPBOARD_CHANGED));
    assert_eq!(f.clipboard().as_deref(), Some("newer"));
    assert_eq!(f.desktop.lock().unwrap().pastes, 0);
}

#[test]
fn a_result_that_cannot_be_copied_is_held_and_not_pasted() {
    let mut f = fixture();
    f.set(|d| d.fail_writes = true);
    assert_eq!(f.deliver(), held_because(COPY_FAILED));
    assert_eq!(f.calls(), ["write", "check"]);
    assert_eq!(f.held(), ["result"]);
    assert!(f.recorded().is_empty());
}

#[test]
fn a_result_equal_to_the_source_changes_nothing() {
    for result in ["Hallo", "Hallo\n", "Hallo\r\n"] {
        let mut f = fixture();
        let target = DesktopTarget::for_test(41, 7);
        let outcome = f
            .app
            .deliver_replacement(job("Hallo", false), result.into(), &target);
        assert_eq!(
            outcome,
            Replacement::NothingToChange {
                action: "Translate to English".into()
            }
        );
        assert!(f.calls().is_empty());
        assert_eq!(f.clipboard().as_deref(), Some("mine"));
        assert_eq!(f.recorded(), [result]);
        assert!(!f.tray_offers_original());
    }
}

// --------------------------------------------------------------------
// Formatting
// --------------------------------------------------------------------

const BOLD: &str = "<b>Hel</b>lo";

/// The job of [`Fixture::deliver`] for a text that is partly bold.
fn job_in_bold(f: &Fixture) -> Job {
    let mut job = job("Hallo", false);
    job.markup = parse("<p><b>Hal</b>lo</p>", "Hallo").map(Arc::new);
    assert!(job.markup.is_some());
    job.clipboard_mark.revision = f.desktop.lock().unwrap().revision;
    job
}

fn in_bold() -> Translated {
    Translated {
        text: "Hello".into(),
        html: Some(BOLD.into()),
        ..Translated::default()
    }
}

#[test]
fn a_formatted_result_is_on_the_clipboard_wherever_it_goes() {
    let hello = Some("Hello".to_string());
    let bold = Some(BOLD.to_string());
    let deliver = |change: &dyn Fn(&mut FakeDesktop)| {
        let mut f = fixture();
        f.set(change);
        let job = job_in_bold(&f);
        let target = DesktopTarget::for_test(41, 7);
        let outcome = f.app.deliver_replacement(job, in_bold(), &target);
        assert_eq!((f.clipboard(), f.html()), (hello.clone(), bold.clone()));
        (outcome, f)
    };
    // Pasted, and for the user to paste
    let (outcome, mut f) = deliver(&|d| d.disposition = PasteDisposition::Confirmed);
    assert_eq!(outcome, Replacement::Pasted);
    // The selected text is only kept as text.
    f.app.copy_last_replaced();
    assert_eq!(
        (f.clipboard().as_deref(), f.html()),
        (Some("Hallo"), None),
        "nothing of the result is left"
    );
    let (outcome, _) = deliver(&|d| d.disposition = PasteDisposition::TargetChanged);
    assert_eq!(outcome, Replacement::Changed);
    let (outcome, _) = deliver(&|d| d.check = SelectionCheck::Different);
    assert_eq!(outcome, Replacement::Changed);
    let (_, f) = deliver(&|d| d.native_write = NativeWrite::Unconfirmed);
    assert_eq!(f.held(), ["original"]);
}

#[test]
fn a_formatted_result_without_the_space_around_it_is_still_formatted() {
    for (disposition, expected) in [
        (PasteDisposition::Sent, "Hello\n"),
        (PasteDisposition::TargetChanged, "Hello"),
    ] {
        let mut f = fixture();
        f.set(|d| d.disposition = disposition);
        let mut job = job_in_bold(&f);
        job.source_text = "Hallo\n".into();
        let target = DesktopTarget::for_test(41, 7);
        f.app.deliver_replacement(job, in_bold(), &target);
        assert_eq!(f.clipboard().as_deref(), Some(expected));
        assert_eq!(f.html().as_deref(), Some(BOLD));
    }
}

#[test]
fn a_held_result_keeps_its_formatting() {
    let target = DesktopTarget::for_test(41, 7);
    // Another copy, a clipboard that can't be written, and damaged text
    let newer = {
        let mut f = fixture();
        let job = job_in_bold(&f);
        f.set(|d| d.external_copy("newer"));
        f.app.deliver_replacement(job, in_bold(), &target);
        f
    };
    let refused = {
        let mut f = fixture();
        let job = job_in_bold(&f);
        f.set(|d| d.fail_writes = true);
        f.app.deliver_replacement(job, in_bold(), &target);
        f.set(|d| d.fail_writes = false);
        f
    };
    let flagged = {
        let mut f = fixture();
        let job = job_in_bold(&f);
        let lost = crate::checks::Finding {
            issue: crate::checks::Issue::Number("40".into()),
            near: None,
        };
        finish_inline(
            &mut f,
            job,
            Translated {
                findings: vec![lost],
                ..in_bold()
            },
        );
        assert_eq!(f.calls(), [""; 0]);
        f
    };
    for (why, mut f) in [("newer", newer), ("refused", refused), ("flagged", flagged)] {
        assert_eq!(f.held(), ["result"], "{why}");
        assert_eq!(f.html(), None, "{why}");
        let item = f.app.held[0].clone();
        f.app.copy_result(&ctx(), item);
        assert_eq!(f.clipboard().as_deref(), Some("Hello"), "{why}");
        assert_eq!(f.html().as_deref(), Some(BOLD), "{why}");
    }
}

/// `result` arrives for a job of the Replace shortcut.
fn finish_inline(f: &mut Fixture, job: Job, result: Translated) {
    let target = DesktopTarget::for_test(41, 7);
    f.app.app_state = AppState::TranslatingInline {
        gen: f.app.dispatch_gen,
        job: job.clone(),
        started_at: std::time::Instant::now(),
        target: target.clone(),
        visible: false,
    };
    let outcome = crate::app::translation::TranslationOutcome {
        result: Ok(result),
        gen: f.app.dispatch_gen,
        job,
        target: Some(target),
    };
    f.app.handle_translation_done(outcome, &ctx());
}

#[test]
fn a_copied_result_says_if_the_formatting_is_lost() {
    let mut f = fixture();
    let mut job = job_in_bold(&f);
    assert_eq!(job.copied_label(Some(BOLD)), "Translate to English");
    assert_eq!(
        job.copied_label(None),
        "Translate to English — formatting not kept"
    );
    // It is pasted all the same.
    finish_inline(&mut f, job.clone(), "Hello".into());
    assert_eq!(f.calls(), ["write", "check", "paste"]);
    assert_eq!((f.clipboard().as_deref(), f.html()), (Some("Hello"), None));
    // Nothing to lose
    job.markup = None;
    assert_eq!(job.copied_label(None), "Translate to English");
    // Too complex from the start
    job.misses_formatting = true;
    assert_eq!(
        job.copied_label(None),
        "Translate to English — formatting not kept"
    );
}

// --------------------------------------------------------------------
// The shortcut
// --------------------------------------------------------------------

/// The app has a selection of this many characters.
fn selecting(f: &Fixture, characters: usize) {
    f.set(|d| d.selection = Some("a".repeat(characters)));
}

fn replace(f: &mut Fixture) {
    f.app.last_translation_at = None;
    f.app.on_hotkey(&ctx(), HotkeyAction::Replace);
}

#[test]
fn a_selection_over_the_threshold_asks_first_and_is_then_copied() {
    let mut f = fixture();
    assert_eq!(f.app.cfg.ui.confirm_size_threshold, 2000);
    f.app.state.last_slot = Some(2);
    selecting(&f, 2000);
    replace(&mut f);
    assert!(
        matches!(f.app.app_state, AppState::TranslatingInline { .. }),
        "2,000 characters don't ask: {}",
        f.app.app_state.label()
    );

    let mut f = fixture();
    f.app.state.last_slot = Some(2);
    selecting(&f, 2001);
    replace(&mut f);
    let AppState::ConfirmingSize {
        job, char_count, ..
    } = &f.app.app_state
    else {
        panic!("2,001 characters ask: {}", f.app.app_state.label());
    };
    assert_eq!((job.slot, *char_count), (2, 2001));
    assert!(job.replaces, "the question says that the selection stays");
    assert_eq!(f.clipboard().as_deref(), Some("mine"));
    assert_eq!(f.app.dispatch_gen, 0, "nothing sent yet");

    f.app
        .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
    assert_eq!(f.app.dispatch_gen, 1, "sent once");
    let AppState::Translating { job, gen, .. } = &f.app.app_state else {
        panic!("an ordinary job: {}", f.app.app_state.label());
    };
    let outcome = crate::app::translation::TranslationOutcome {
        result: Ok("Hello".into()),
        gen: *gen,
        job: job.clone(),
        target: None,
    };
    f.app.handle_translation_done(outcome, &ctx());
    assert_eq!(f.clipboard().as_deref(), Some("Hello"));
    assert!(f.calls().is_empty(), "the selection is left alone");
}

#[test]
fn a_selection_knows_if_its_formatting_will_be_missed() {
    // An unknown element, so none of it can be kept.
    for (html, is_missed) in [
        ("<p>Hallo <b>Anna</b></p><details></details>", true),
        (
            "<p style=\"color:red\">Hallo Anna</p><details></details>",
            false,
        ),
        ("<p>Hallo <b>Anna</b></p>", false),
    ] {
        let mut f = fixture();
        f.set(|d| {
            d.selection = Some("Hallo Anna".into());
            d.selection_html = Some(html.into());
        });
        replace(&mut f);
        let AppState::TranslatingInline { job, .. } = &f.app.app_state else {
            panic!("{}", f.app.app_state.label());
        };
        assert_eq!(job.misses_formatting, is_missed, "{html}");
        assert_eq!(job.markup.is_some(), !html.contains("details"), "{html}");
    }
}

#[test]
fn a_long_formatted_selection_is_copied_with_its_formatting() {
    let words = "ab ".repeat(700).trim().to_string();
    for review in [false, true] {
        let mut f = fixture();
        f.app.prompt_model.review = review;
        f.set(|d| {
            d.selection = Some(words.clone());
            d.selection_html = Some(format!("<p>{words}</p><ul><li><b>c</b></li></ul>"));
            d.selection.as_mut().unwrap().push_str("\nc");
        });
        replace(&mut f);
        f.app
            .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
        let AppState::Translating { job, gen, .. } = &f.app.app_state else {
            panic!("{}", f.app.app_state.label());
        };
        assert!(job.markup.is_some());
        let outcome = crate::app::translation::TranslationOutcome {
            result: Ok(in_bold()),
            gen: *gen,
            job: job.clone(),
            target: None,
        };
        f.app.handle_translation_done(outcome, &ctx());
        if review {
            assert_eq!(f.clipboard().as_deref(), Some("mine"));
            let AppState::ShowingResult { item, .. } = &f.app.app_state else {
                panic!("{}", f.app.app_state.label());
            };
            let item = item.clone();
            f.app.copy_result(&ctx(), item);
        }
        assert_eq!(f.clipboard().as_deref(), Some("Hello"));
        assert_eq!(f.html().as_deref(), Some(BOLD));
    }
}

/// The picker's "Review before copying" holds for a result that is copied.
#[test]
fn a_long_selection_keeps_the_choice_to_review_first() {
    for review in [false, true] {
        let mut f = fixture();
        f.app.prompt_model.review = review;
        selecting(&f, 2001);
        replace(&mut f);
        let AppState::ConfirmingSize { job, .. } = &f.app.app_state else {
            panic!("{}", f.app.app_state.label());
        };
        assert_eq!(job.review, review);

        // One that is replaced can't be reviewed.
        f.app.app_state = AppState::Idle;
        selecting(&f, 2000);
        replace(&mut f);
        let state = &f.app.app_state;
        assert!(matches!(state, AppState::TranslatingInline { .. }));
    }
}

#[test]
fn esc_on_the_question_for_a_long_selection_sends_nothing() {
    let mut f = fixture();
    selecting(&f, 2001);
    replace(&mut f);
    f.app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
    assert!(matches!(f.app.app_state, AppState::Idle));
    assert_eq!(f.app.dispatch_gen, 0);
    assert_eq!(f.clipboard().as_deref(), Some("mine"));

    // The question for a picker job later says nothing about a selection.
    f.app.last_translation_at = None;
    f.app.prompt_model.clipboard_text = "a".repeat(2001);
    let job = job(&"a".repeat(2001), false);
    f.app.submit_job(&ctx(), job, None, None);
    let AppState::ConfirmingSize { job, .. } = &f.app.app_state else {
        panic!("{}", f.app.app_state.label());
    };
    assert!(!job.replaces);
}

fn native(text: &str, focused: bool) -> SelectionRead {
    SelectionRead::Text(NativeSelection {
        text: text.into(),
        range: None,
        focused,
        writable: false,
        web: false,
        may_be_cut: false,
    })
}

#[test]
fn text_highlighted_last_opens_the_picker_and_sends_nothing() {
    for action in [HotkeyAction::Replace, HotkeyAction::Selection] {
        let mut f = fixture();
        f.set(|d| {
            d.gestures = Gestures::Neither;
            d.native = native("ls -l", false);
        });
        f.app.on_hotkey(&ctx(), action);
        assert!(matches!(f.app.app_state, AppState::Showing));
        assert_eq!(f.app.prompt_model.clipboard_text, "ls -l");
        assert_eq!(f.app.prompt_model.source_kind, SourceKind::LastHighlighted);
        assert_eq!(f.app.dispatch_gen, 0);
        assert_eq!(f.clipboard().as_deref(), Some("mine"));
    }
}

/// Replace always means one of the standard actions, so Enter does too,
/// whatever ran last.
#[test]
fn replace_in_a_terminal_starts_on_the_action_it_would_have_run() {
    let default = crate::config::Config::default().hotkey.replace.default_slot;
    for (last, row) in [(Some(3), 3), (Some(8), default), (None, default)] {
        let mut f = fixture();
        f.app.state.last_slot = last;
        f.app.state.last_action = Some("custom".into());
        f.set(|d| {
            d.gestures = Gestures::Neither;
            d.native = native("ls -l", false);
        });
        f.app.on_hotkey(&ctx(), HotkeyAction::Replace);
        assert!(matches!(f.app.app_state, AppState::Showing));
        assert_eq!(f.app.picker_focus, Some(row), "{last:?}");
        // The other shortcut starts where the picker always does.
        f.app.dismiss_to_idle(&ctx());
        f.app.on_hotkey(&ctx(), HotkeyAction::Selection);
        assert_eq!(f.app.picker_focus, None);
    }
}

#[test]
fn a_missing_permission_is_not_called_a_missing_selection() {
    let f = fixture();
    let denied = crate::error::TranslateError::AccessibilityPermissionDenied;
    let notice = f.app.selection_failed_notice(&denied, true);
    assert!(notice.contains("Accessibility permission"), "{notice}");
    assert!(!notice.contains("Select the text"), "{notice}");
}

#[test]
fn a_session_without_the_means_is_no_internal_error() {
    let f = fixture();
    for why in ["Log in elsewhere. Thanks.", "log in elsewhere"] {
        let error = crate::error::TranslateError::SelectionUnsupported(why);
        let notice = f.app.selection_failed_notice(&error, true);
        assert!(notice.starts_with("Log in elsewhere"), "{notice}");
        assert!(notice.ends_with('.') && !notice.ends_with(".."), "{notice}");
        assert!(!notice.contains("Select the text"), "{notice}");
        // The notification of the other shortcut.
        assert!(error.category().to_lowercase().starts_with("log in"));
        assert!(!error.category().contains("internal"));
    }
}

#[test]
fn a_protected_field_says_so_and_sends_nothing() {
    let mut f = fixture();
    f.set(|d| {
        d.native = SelectionRead::Protected;
        d.selection = Some("secret".into());
    });
    f.app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(matches!(f.app.app_state, AppState::Showing));
    assert_eq!(f.app.prompt_model.clipboard_text, "");
    assert_eq!(
        f.app.prompt_model.notice.as_deref(),
        Some("This field is protected, so its text was not read.")
    );
    f.app.dismiss_to_idle(&ctx());

    replace(&mut f);
    assert!(matches!(f.app.app_state, AppState::Idle));
    assert_eq!(f.app.dispatch_gen, 0);
    assert_eq!(f.clipboard().as_deref(), Some("mine"));
}
