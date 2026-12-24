//! The shortcuts of the user's own actions: which ones are registered
//! while the list changes, and what a press does in every state of the
//! app. The system's side is a list in memory.

use std::sync::{Arc, Mutex};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};

use super::action_tests::{app_on_file, ctx, Fixture, Sent, TEXT};
use super::channels::HotkeyAction;
use super::flow_tests::{frame, just_now, key_event};
use super::golden_tests::settle;
use super::held::HeldKind;
use super::screen::ScreenState;
use super::test_support::{FakeReader, FakeScreen};
use super::AppState;
use crate::actions::Actions;
use crate::desktop_io::{CapturePurpose, PasteDisposition, SelectionCheck};
use crate::hotkeys::{HotkeyEvent, HotkeyRegistrar};
use crate::platform::SelectionRead;
use crate::platform::{Gestures, NativeSelection, NativeWrite, NoWrite, SelectionAutomation};
use crate::screen_text::ScreenText;
use crate::state::State;
use crate::tray::{TrayStatus, WarnReason};
use crate::ui::prompt::SourceKind;
use crate::ui::result::CLIPBOARD_CHANGED;
use crate::ui::settings::{SettingsModel, SettingsTab};
use crate::ui::size_confirm::SizeConfirmOutcome;

const SELECTED: &str = "Guten Tag";

/// What the system knows, by the letter of each shortcut.
#[derive(Default)]
struct System {
    registered: Vec<HotKey>,
    /// Held by another app.
    foreign: String,
    /// Every registration that was tried.
    tried: usize,
}

struct FakeRegistrar(Arc<Mutex<System>>);

fn letter(hotkey: &HotKey) -> String {
    hotkey.key.to_string().trim_start_matches("Key").to_string()
}

impl HotkeyRegistrar for FakeRegistrar {
    fn register(&mut self, hotkey: HotKey) -> Result<(), String> {
        let mut system = self.0.lock().unwrap();
        system.tried += 1;
        assert!(
            !system.registered.contains(&hotkey),
            "{hotkey} is registered already"
        );
        if system.foreign.contains(&letter(&hotkey)) {
            return Err("already registered".into());
        }
        system.registered.push(hotkey);
        Ok(())
    }

    fn unregister(&mut self, hotkey: HotKey) {
        let mut system = self.0.lock().unwrap();
        let before = system.registered.len();
        system.registered.retain(|k| *k != hotkey);
        assert_eq!(system.registered.len() + 1, before, "{hotkey} wasn't there");
    }
}

fn hotkey(letter: &str) -> String {
    format!("hotkey = {{ modifier = \"cmd\", option = true, shift = true, key = \"{letter}\" }}\n")
}

/// An own action `mail` on the letter K, with more keys, and Rewrite.
fn mail(more: &str) -> String {
    format!(
        "[[action]]\nid = \"mail\"\nname = \"Mail\"\ndoes = \"instruction\"\n\
         instruction = \"Shorten it.\"\n{}{more}[[action]]\nid = \"rewrite\"\n",
        hotkey("K")
    )
}

/// Three actions on these letters.
fn three(letters: [&str; 3]) -> String {
    let ids = ["fix_grammar", "rewrite", "slot_1"];
    ids.iter()
        .zip(letters)
        .map(|(id, l)| format!("[[action]]\nid = \"{id}\"\n{}", hotkey(l)))
        .collect()
}

/// An app with this list, registered with a system where other apps hold
/// the letters `foreign`.
fn app(actions: &str, foreign: &str) -> (Fixture, Arc<Mutex<System>>) {
    let mut f = app_on_file(actions);
    let system = Arc::new(Mutex::new(System {
        foreign: foreign.into(),
        ..System::default()
    }));
    let registrar = Box::new(FakeRegistrar(Arc::clone(&system)));
    f.app
        .attach_hotkeys_in(registrar, SelectionAutomation::Supported);
    assert!(f.app.register_waiting(None));
    f.desktop.lock().unwrap().selection = Some(SELECTED.into());
    (f, system)
}

fn letters(system: &Arc<Mutex<System>>) -> String {
    let system = system.lock().unwrap();
    let mut letters: Vec<String> = system.registered.iter().map(letter).collect();
    letters.sort_unstable();
    letters.concat()
}

impl Fixture {
    /// Press the only registered shortcut, long after the last request.
    fn press_shortcut(&mut self) {
        self.app.last_translation_at = None;
        self.press_again();
    }

    fn press_again(&mut self) {
        let id = self.app.action_hotkeys.ids()[0];
        self.app.on_hotkey(&ctx(), HotkeyAction::Action(id));
    }

    fn texts(&self) -> Vec<String> {
        self.sent()
            .into_iter()
            .map(|sent: Sent| sent.text)
            .collect()
    }

    fn clipboard(&self) -> Option<String> {
        self.desktop.lock().unwrap().text.clone()
    }

    fn pastes(&self) -> usize {
        self.desktop.lock().unwrap().pastes
    }

    fn state(&self) -> &'static str {
        self.app.app_state.label()
    }
}

// --- what a press does ---

#[test]
fn copy_works_in_the_background_and_copies() {
    let (mut f, _) = app(&mail(""), "");
    f.press_shortcut();
    assert!(matches!(
        f.app.app_state,
        AppState::Translating { visible: false, .. }
    ));
    assert_eq!(f.app.last_sent_visible, None, "no window");
    assert_eq!(f.clipboard().as_deref(), Some(TEXT), "as it was before");
    settle(&mut f.app);
    assert_eq!(f.texts(), [SELECTED]);
    assert_eq!(f.clipboard().as_deref(), Some("done by main"));
    assert_eq!(f.pastes(), 0);
    assert!(matches!(f.app.app_state, AppState::Idle));
    assert!(f.app.held.is_empty());
    assert!(f.app.activated_pids.is_empty(), "the focus never moved");
    assert_eq!(State::load(&f.app.state_path).last_action, None);
}

#[test]
fn review_shows_the_progress_and_then_the_result() {
    let (mut f, _) = app(&mail("output = \"review\"\n"), "");
    f.press_shortcut();
    assert!(matches!(
        f.app.app_state,
        AppState::Translating { visible: true, .. }
    ));
    assert_eq!(f.app.last_sent_visible, Some(true));
    settle(&mut f.app);
    assert!(matches!(f.app.app_state, AppState::ShowingResult { .. }));
    assert_eq!(f.clipboard().as_deref(), Some(TEXT), "nothing copied yet");
}

#[test]
fn replace_puts_the_result_in_the_place_of_the_selection() {
    let (mut f, _) = app(&mail("output = \"replace\"\n"), "");
    f.press_shortcut();
    assert!(matches!(
        f.app.app_state,
        AppState::TranslatingInline { visible: false, .. }
    ));
    settle(&mut f.app);
    assert_eq!(f.texts(), [SELECTED]);
    assert_eq!(f.clipboard().as_deref(), Some("done by main"));
    assert_eq!(f.pastes(), 1);

    // Where pasting isn't possible the result is copied.
    f.desktop.lock().unwrap().disposition = PasteDisposition::Unsupported;
    f.press_shortcut();
    settle(&mut f.app);
    assert_eq!(f.clipboard().as_deref(), Some("done by main"));
    assert_eq!(f.pastes(), 1, "no second one");
    assert!(matches!(f.app.app_state, AppState::Idle));
}

#[test]
fn only_a_replacement_keeps_the_formatting() {
    for (output, sent, main, html) in [
        (
            "output = \"replace\"\n",
            "Guten <1>Tag</1>",
            "<1>main</1>",
            Some("done by <b>main</b>"),
        ),
        ("", SELECTED, "main", None),
    ] {
        let (mut f, _) = app(&mail(output), "");
        f.connect_to(main);
        f.desktop.lock().unwrap().selection_html = Some("<p>Guten <b>Tag</b></p>".into());
        f.press_shortcut();
        settle(&mut f.app);
        assert_eq!(f.texts(), [sent]);
        let desktop = f.desktop.lock().unwrap();
        assert_eq!(desktop.text.as_deref(), Some("done by main"));
        assert_eq!(desktop.html.as_deref(), html);
    }
}

/// This model knows no tags.
#[test]
fn a_reply_without_the_tags_is_pasted_as_text() {
    let (mut f, _) = app(&mail("output = \"replace\"\n"), "");
    f.desktop.lock().unwrap().selection_html = Some("<p>Guten <b>Tag</b></p>".into());
    f.press_shortcut();
    settle(&mut f.app);
    assert_eq!(f.texts(), ["Guten <1>Tag</1>"]);
    assert_eq!(f.clipboard().as_deref(), Some("done by main"));
    assert_eq!(f.desktop.lock().unwrap().html, None);
    assert_eq!(f.pastes(), 1);
}

#[test]
fn only_a_replacement_misses_the_formatting_that_cant_be_kept() {
    for (output, is_missed) in [("output = \"replace\"\n", true), ("", false)] {
        let (mut f, _) = app(&mail(output), "");
        let html = "<p>Guten <b>Tag</b></p><details></details>";
        f.desktop.lock().unwrap().selection_html = Some(html.into());
        f.press_shortcut();
        let (AppState::TranslatingInline { job, .. } | AppState::Translating { job, .. }) =
            &f.app.app_state
        else {
            panic!("{}", f.app.app_state.label());
        };
        assert!(job.markup.is_none());
        assert_eq!(job.misses_formatting, is_missed, "{output}");
    }
}

/// The rules for a safe replacement are those of the Replace shortcut.
#[test]
fn an_action_replaces_as_safely_as_the_replace_shortcut() {
    let replacing = |set: &dyn Fn(&mut super::test_support::FakeDesktop)| {
        let (mut f, _) = app(&mail("output = \"replace\"\n"), "");
        set(&mut f.desktop.lock().unwrap());
        f.press_shortcut();
        settle(&mut f.app);
        assert_eq!(f.texts(), [SELECTED]);
        assert!(matches!(f.app.app_state, AppState::Idle));
        f
    };
    // In place, without the clipboard.
    let f = replacing(&|d| d.native_write = NativeWrite::Replaced);
    assert_eq!(f.clipboard().as_deref(), Some(TEXT));
    assert_eq!(f.pastes(), 0);
    assert_eq!(f.app.last_replaced.as_deref(), Some(SELECTED));

    // Somewhere else by now, or not a place to paste.
    for check in [
        SelectionCheck::Different,
        SelectionCheck::No(NoWrite::BuiltInTerminal),
    ] {
        let f = replacing(&|d| d.check = check);
        assert_eq!(f.clipboard().as_deref(), Some("done by main"));
        assert_eq!(f.pastes(), 0, "{check:?}");
        assert_eq!(f.app.last_replaced, None);
    }

    // Pasted, but the app can't say so: the user hears it once per app.
    let f = replacing(&|d| d.disposition = PasteDisposition::Sent);
    assert_eq!(f.pastes(), 1);
    assert_eq!(f.app.paste_hinted.len(), 1);
    assert_eq!(f.app.last_replaced.as_deref(), Some(SELECTED));

    // The app couldn't have read the clipboard: the result stays there.
    let f = replacing(&|d| d.disposition = PasteDisposition::ClipboardInUse);
    assert_eq!(f.clipboard().as_deref(), Some("done by main"));
    assert_eq!(f.pastes(), 0);
    assert_eq!(f.app.last_replaced, None);
    assert!(f.app.held.is_empty() && f.app.paste_hinted.is_empty());

    // The user copied something at the last moment: the result is held under
    // the name of the action.
    let f = replacing(&|d| d.disposition = PasteDisposition::ClipboardChanged);
    assert_eq!(f.pastes(), 0);
    assert_eq!(f.app.last_replaced, None);
    let held = f.app.held.last().expect("the result is kept");
    assert_eq!(held.job.action_label, "Mail");
    assert_eq!(held.text(), Some("done by main"));
    let HeldKind::Result { reason, .. } = &held.kind else {
        panic!("{:?}", held.kind);
    };
    assert_eq!(reason.as_deref(), Some(CLIPBOARD_CHANGED));

    // Unconfirmed: the original is kept.
    let f = replacing(&|d| d.native_write = NativeWrite::Unconfirmed);
    assert_eq!(f.clipboard().as_deref(), Some("done by main"));
    let held = f.app.held.last().expect("the original is kept");
    assert!(matches!(held.kind, HeldKind::Original));
    assert_eq!(held.text(), Some(SELECTED));
}

/// In a terminal on X11 only the text highlighted last is known, which may
/// be old: the user sees it first. Enter then runs this action.
#[test]
fn text_highlighted_last_is_shown_before_an_action_gets_it() {
    for output in ["", "output = \"review\"\n", "output = \"replace\"\n"] {
        let (mut f, _) = app(
            &mail(output).replace(
                "[[action]]\nid = \"mail\"",
                "[[action]]\nid = \"slot_1\"\n[[action]]\nid = \"mail\"",
            ),
            "",
        );
        {
            let mut desktop = f.desktop.lock().unwrap();
            desktop.gestures = Gestures::Neither;
            desktop.native = SelectionRead::Text(NativeSelection {
                text: "ls -l".into(),
                range: None,
                focused: false,
                writable: false,
                web: false,
                may_be_cut: false,
            });
        }
        f.press_shortcut();
        assert!(matches!(f.app.app_state, AppState::Showing), "{output}");
        assert_eq!(f.app.prompt_model.clipboard_text, "ls -l");
        assert_eq!(f.app.prompt_model.source_kind, SourceKind::LastHighlighted);
        assert_eq!(
            f.desktop.lock().unwrap().captures,
            0,
            "no keys in a terminal"
        );
        assert!(f.sent().is_empty(), "{output}");

        let ctx = ctx();
        frame(&mut f.app, &ctx, vec![]);
        frame(&mut f.app, &ctx, vec![]);
        f.press(&ctx, egui::Key::Enter);
        settle(&mut f.app);
        assert_eq!(f.texts(), ["ls -l"]);
        let sent = f.sent().remove(0);
        assert!(sent.system.contains("Shorten it."), "{}", sent.system);
        assert_eq!(f.pastes(), 0);
    }
}

/// Editors copy the line of the caret when nothing is selected. If that
/// can't be ruled out, the user sees the text before an action gets it.
#[test]
fn a_line_that_may_not_be_selected_is_shown_before_an_action_gets_it() {
    let ask = "does = \"ask\"\n";
    for output in ["", "output = \"review\"\n", "output = \"replace\"\n", ask] {
        for line in ["password = hunter2", "password = hunter2\n"] {
            let mut list = mail(output).replace(
                "[[action]]\nid = \"mail\"",
                "[[action]]\nid = \"slot_1\"\n[[action]]\nid = \"mail\"",
            );
            if output == ask {
                let instruction = "does = \"instruction\"\ninstruction = \"Shorten it.\"\n";
                list = list.replace(instruction, "");
            }
            let (mut f, _) = app(&list, "");
            {
                let mut desktop = f.desktop.lock().unwrap();
                desktop.native = SelectionRead::Empty;
                desktop.selection = Some(line.into());
            }
            f.press_shortcut();
            let case = format!("{output:?} {line:?}");
            assert!(matches!(f.app.app_state, AppState::Showing), "{case}");
            assert_eq!(f.app.prompt_model.clipboard_text, line);
            assert_eq!(f.app.prompt_model.source_kind, SourceKind::MaybeUnselected);
            assert_eq!(f.clipboard().as_deref(), Some(TEXT));
            assert!(f.sent().is_empty(), "{case}");

            // Enter runs this action, Esc none.
            let ctx = ctx();
            frame(&mut f.app, &ctx, vec![]);
            frame(&mut f.app, &ctx, vec![]);
            f.press(&ctx, egui::Key::Enter);
            if output == ask {
                assert_eq!(f.state(), "entering_custom", "{case}");
                continue;
            }
            settle(&mut f.app);
            let sent = f.sent().remove(0);
            assert!(sent.system.contains("Shorten it."), "{}", sent.system);
            assert_eq!(f.pastes(), 0);
        }
    }
    // Several lines are a selection, whatever the app says.
    let (mut f, _) = app(&mail(""), "");
    f.desktop.lock().unwrap().native = SelectionRead::Empty;
    f.desktop.lock().unwrap().selection = Some("a\nb".into());
    f.press_shortcut();
    settle(&mut f.app);
    assert_eq!(f.texts(), ["a\nb"]);
}

/// Pictures and tables, for example, only matter where text is replaced.
#[test]
fn a_selection_is_read_for_what_becomes_of_the_result() {
    for (output, replaces) in [
        ("", false),
        ("output = \"review\"\n", false),
        ("output = \"replace\"\n", true),
    ] {
        let (mut f, _) = app(&mail(output), "");
        f.press_shortcut();
        let purpose = f.desktop.lock().unwrap().purpose;
        assert_eq!(purpose, Some(CapturePurpose::Action { replaces }));
    }
}

#[test]
fn a_protected_field_is_not_sent_anywhere() {
    let (mut f, _) = app(&mail(""), "");
    f.desktop.lock().unwrap().native = SelectionRead::Protected;
    f.press_shortcut();
    assert!(matches!(f.app.app_state, AppState::Idle));
    assert_eq!(f.desktop.lock().unwrap().captures, 0);
    assert!(f.sent().is_empty());
}

#[test]
fn an_action_that_asks_opens_its_window_with_the_selection() {
    let ask = format!("[[action]]\nid = \"custom\"\n{}", hotkey("K"));
    let (mut f, _) = app(&ask, "");
    f.press_shortcut();
    let AppState::EnteringCustom { model } = &mut f.app.app_state else {
        panic!("{}", f.state());
    };
    assert_eq!(model.clipboard_text, SELECTED);
    assert_eq!(f.app.last_sent_visible, Some(true));
    assert!(f.sent().is_empty());

    // The letter of the shortcut, held a moment too long.
    let ctx = ctx();
    let k = |pressed| key_event(egui::Key::K, pressed, egui::Modifiers::NONE);
    for _ in 0..3 {
        let held = vec![k(true), egui::Event::Text("k".into())];
        frame(&mut f.app, &ctx, held);
    }
    frame(&mut f.app, &ctx, vec![k(false)]);
    let typed = vec![k(true), egui::Event::Text("k".into()), k(false)];
    frame(&mut f.app, &ctx, typed);
    let AppState::EnteringCustom { model } = &f.app.app_state else {
        panic!("{}", f.state());
    };
    assert_eq!(model.instruction, "k", "typed once");
}

/// Whatever is on the clipboard was not asked for.
#[test]
fn nothing_selected_sends_nothing_at_all() {
    for output in ["", "output = \"review\"\n", "output = \"replace\"\n"] {
        let (mut f, _) = app(&mail(output), "");
        f.desktop.lock().unwrap().selection = None;
        f.press_shortcut();
        assert!(f.sent().is_empty(), "{output}");
        assert!(matches!(f.app.app_state, AppState::Idle), "{}", f.state());
        assert_eq!(f.clipboard().as_deref(), Some(TEXT));
    }
}

/// A picture on the clipboard couldn't be put back.
#[test]
fn a_clipboard_that_cannot_be_restored_is_left_alone() {
    let (mut f, _) = app(&mail(""), "");
    f.desktop.lock().unwrap().plain = Some(false);
    f.press_shortcut();
    assert!(f.sent().is_empty());
    assert!(matches!(f.app.app_state, AppState::Idle));
    assert_eq!(f.clipboard().as_deref(), Some(TEXT));
}

#[test]
fn a_long_selection_is_asked_about_first() {
    let threshold = crate::config::Config::default().ui.confirm_size_threshold;
    assert_eq!(threshold, 2_000);
    for (output, state) in [
        ("", "translating"),
        ("output = \"review\"\n", "translating"),
        ("output = \"replace\"\n", "translating_inline"),
    ] {
        let (mut f, _) = app(&mail(output), "");
        f.desktop.lock().unwrap().selection = Some("ä".repeat(2_000));
        f.press_shortcut();
        assert_eq!(f.state(), state, "2,000 characters: {output}");
        settle(&mut f.app);
        assert_eq!(f.sent().len(), 1);
        f.app.app_state = AppState::Idle;
        let pastes = f.pastes();

        f.desktop.lock().unwrap().selection = Some("ä".repeat(2_001));
        f.press_shortcut();
        let AppState::ConfirmingSize {
            job, char_count, ..
        } = &f.app.app_state
        else {
            panic!("{}: {output}", f.state());
        };
        assert_eq!(*char_count, 2_001);
        assert_eq!(job.origin, "https://api.anthropic.com");
        assert_eq!(job.replaces, output.contains("replace"));
        assert_eq!(f.app.last_sent_visible, Some(true));
        assert_eq!(f.sent().len(), 1, "nothing before the answer");

        f.app
            .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
        settle(&mut f.app);
        assert_eq!(f.sent().len(), 2);
        assert_eq!(f.pastes(), pastes, "the selection stays as it is");
        let reviewed = matches!(f.app.app_state, AppState::ShowingResult { .. });
        assert_eq!(reviewed, output.contains("review"));
        if !reviewed {
            assert_eq!(f.clipboard().as_deref(), Some("done by main"));
        }
    }
}

#[test]
fn a_long_selection_that_is_not_sent_leaves_everything_as_it_was() {
    let (mut f, _) = app(&mail("output = \"replace\"\n"), "");
    f.desktop.lock().unwrap().selection = Some("x".repeat(3_000));
    f.press_shortcut();
    f.app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
    assert!(matches!(f.app.app_state, AppState::Idle));
    assert!(f.sent().is_empty() && f.app.held.is_empty());
    assert_eq!(f.clipboard().as_deref(), Some(TEXT));
}

#[test]
fn a_running_request_is_shown_and_nothing_new_is_sent() {
    for output in ["", "output = \"replace\"\n"] {
        let (mut f, _) = app(&mail(output), "");
        f.press_shortcut();
        let copies = f.desktop.lock().unwrap().restores;
        f.press_shortcut();
        assert!(matches!(
            f.app.app_state,
            AppState::Translating { visible: true, .. }
                | AppState::TranslatingInline { visible: true, .. }
        ));
        assert_eq!(f.desktop.lock().unwrap().restores, copies, "not read again");
        settle(&mut f.app);
        assert_eq!(f.sent().len(), 1);
    }
}

#[test]
fn an_open_window_stays_as_it_is() {
    let (mut f, _) = app(&mail(""), "");
    f.app.on_hotkey(&ctx(), HotkeyAction::Prompt);
    f.press_shortcut();
    assert!(matches!(f.app.app_state, AppState::Showing));

    let model = Box::new(f.app.build_settings_model());
    f.app.app_state = AppState::Settings { model };
    f.press_shortcut();
    assert!(matches!(f.app.app_state, AppState::Settings { .. }));
    assert!(f.sent().is_empty());
    assert_eq!(f.desktop.lock().unwrap().restores, 0, "nothing was copied");
}

/// A shortcut hit twice: the second press neither reads the selection
/// again nor opens the progress window of the first.
#[test]
fn a_second_press_right_after_the_first_is_ignored() {
    let (mut f, _) = app(&mail(""), "");
    f.press_shortcut();
    f.app.last_translation_at = Some(just_now());
    f.press_again();
    assert!(matches!(
        f.app.app_state,
        AppState::Translating { visible: false, .. }
    ));
    settle(&mut f.app);
    f.app.last_translation_at = Some(just_now());
    f.press_again();
    assert!(matches!(f.app.app_state, AppState::Idle), "{}", f.state());
    assert_eq!(f.sent().len(), 1);
    assert_eq!(f.desktop.lock().unwrap().restores, 1);
}

#[test]
fn a_copy_made_meanwhile_is_not_overwritten() {
    for output in ["", "output = \"replace\"\n"] {
        let (mut f, _) = app(&mail(output), "");
        f.press_shortcut();
        f.desktop.lock().unwrap().external_copy("newer");
        settle(&mut f.app);
        assert_eq!(f.clipboard().as_deref(), Some("newer"));
        assert_eq!(f.pastes(), 0);
        let held = f.app.held.last().expect("the result is kept");
        assert!(matches!(&held.kind, HeldKind::Result { text, .. } if text == "done by main"));
    }
}

/// The same rule as in the picker: no other connection steps in.
#[test]
fn an_action_that_cannot_run_reads_nothing() {
    let (mut f, system) = app(&mail("provider = \"gemini\"\n"), "");
    assert_eq!(letters(&system), "K");
    f.press_shortcut();
    assert!(f.sent().is_empty());
    assert_eq!(f.desktop.lock().unwrap().restores, 0);
    assert!(matches!(f.app.app_state, AppState::Idle));
}

#[test]
fn a_missing_key_keeps_the_selection_for_later() {
    std::env::remove_var("CLIPT9N_SHORTCUT_NO_KEY");
    let connection = "provider = \"openai\"\noutput = \"replace\"\n";
    let list = format!(
        "{}[[connection]]\ntype = \"openai\"\n[connection.api_key]\nsource = \"env\"\n\
         env_var = \"CLIPT9N_SHORTCUT_NO_KEY\"\n",
        mail(connection)
    );
    let (mut f, _) = app(&list, "");
    f.press_shortcut();
    settle(&mut f.app);
    assert!(f.sent().is_empty());
    let held = f.app.held.last().expect("the text is kept");
    assert_eq!(held.job.source_text, SELECTED);
    assert_eq!(held.job.origin, "https://api.openai.com");
}

// --- which shortcuts are registered ---

#[test]
fn a_hand_edit_moves_the_shortcuts_along() {
    let (mut f, system) = app(&three(["K", "L", "M"]), "");
    assert_eq!(letters(&system), "KLM");
    let pressed = f.app.action_hotkeys.ids()[0];

    f.write(&(three(["N", "L", "M"]) + "# longer\n"));
    // Read when it is pressed; the shortcut is gone then.
    f.app.on_hotkey(&ctx(), HotkeyAction::Action(pressed));
    assert!(f.sent().is_empty(), "no other action runs instead");
    assert_eq!(f.desktop.lock().unwrap().restores, 0);
    assert_eq!(letters(&system), "LMN");
    assert_eq!(system.lock().unwrap().tried, 4, "only the new one");

    // A list that can't be read leaves everything as it was.
    f.write("[[action]\n");
    f.app.refresh_actions();
    assert_eq!(letters(&system), "LMN");
}

#[test]
fn a_shortcut_of_another_app_turns_the_tray_amber_until_it_is_gone() {
    let warn = TrayStatus::Warn(WarnReason::HotkeyInUse);
    let (mut f, system) = app(&three(["K", "L", "M"]), "L");
    f.app.set_glossary_malformed(false);
    assert_eq!(letters(&system), "KM", "the others work");
    assert_eq!(f.app.compute_tray_status(), warn);

    f.write(&(three(["K", "N", "M"]) + "# longer\n"));
    f.app.refresh_actions();
    assert_eq!(f.app.compute_tray_status(), TrayStatus::Ready);
}

/// X11 takes its time for each, so the start doesn't wait for them.
#[test]
fn at_the_start_shortcuts_are_registered_bit_by_bit() {
    let mut f = app_on_file(&three(["K", "L", "M"]));
    let system = Arc::new(Mutex::new(System::default()));
    f.app.attach_hotkeys_in(
        Box::new(FakeRegistrar(Arc::clone(&system))),
        SelectionAutomation::Supported,
    );
    assert_eq!(letters(&system), "");
    let slice = Some(std::time::Duration::ZERO);
    assert!(!f.app.register_waiting(slice));
    assert_eq!(letters(&system), "K", "in the order of the list");
    assert!(!f.app.register_waiting(slice));

    // The list changes before all are there.
    f.write(&(three(["N", "L", "M"]) + "# longer\n"));
    f.app.refresh_actions();
    assert_eq!(letters(&system), "LMN");
    assert!(f.app.register_waiting(slice));
    assert_eq!(system.lock().unwrap().tried, 4);
}

#[test]
fn settings_that_opened_before_the_shortcuts_were_tried_hear_of_a_refusal() {
    let mut f = app_on_file(&three(["K", "L", "M"]));
    let system = System {
        foreign: "L".into(),
        ..System::default()
    };
    f.app.attach_hotkeys_in(
        Box::new(FakeRegistrar(Arc::new(Mutex::new(system)))),
        SelectionAutomation::Supported,
    );
    let model = Box::new(f.app.build_settings_model());
    assert!(model.actions.refused.is_empty());
    f.app.app_state = AppState::Settings { model };
    f.app.register_some_hotkeys(&ctx());
    let AppState::Settings { model } = &f.app.app_state else {
        panic!("{}", f.state());
    };
    assert_eq!(model.actions.refused.len(), 1);
}

/// Registering one can report success there.
#[test]
fn a_session_without_shortcuts_registers_none_and_warns_of_nothing() {
    let mut f = app_on_file(&mail(""));
    f.app.set_glossary_malformed(false);
    let system = Arc::new(Mutex::new(System::default()));
    f.app.attach_hotkeys_in(
        Box::new(FakeRegistrar(Arc::clone(&system))),
        SelectionAutomation::Unsupported("Wayland"),
    );
    assert!(f.app.register_waiting(None));
    assert_eq!(system.lock().unwrap().tried, 0);
    assert_eq!(f.app.compute_tray_status(), TrayStatus::Ready);
    assert!(f.app.build_settings_model().actions.no_shortcuts);
}

// --- Save in Settings ---

impl Fixture {
    fn settings_with(&self, list: &str) -> Box<SettingsModel> {
        let mut model = Box::new(self.app.build_settings_model());
        let list = Actions::parse(list, self.dir.path(), &model.cfg).unwrap();
        model.actions.set_list(list);
        model
    }

    fn save_and_look(&mut self, model: Box<SettingsModel>) -> Option<Box<SettingsModel>> {
        std::env::set_var("CLIPT9N_SHORTCUT_MAIN_KEY", "k");
        self.app.save_settings(&ctx(), model, None);
        match std::mem::replace(&mut self.app.app_state, AppState::Idle) {
            AppState::Settings { model } => {
                assert_eq!(model.err_msg, "");
                Some(model)
            }
            _ => None,
        }
    }
}

#[test]
fn save_applies_shortcuts_at_once_and_two_can_swap() {
    let (mut f, system) = app(&three(["K", "L", "M"]), "");
    let model = f.settings_with(&three(["L", "K", "N"]));
    assert!(f.save_and_look(model).is_none(), "closed");
    assert_eq!(letters(&system), "KLN");
    let action = |f: &Fixture, l: &str| {
        let system = system.lock().unwrap();
        let hotkey = system.registered.iter().find(|k| letter(k) == l).unwrap();
        f.app.action_hotkeys.action(hotkey.id()).map(String::from)
    };
    assert_eq!(action(&f, "L").as_deref(), Some("fix_grammar"));
    assert_eq!(action(&f, "K").as_deref(), Some("rewrite"));
}

#[test]
fn a_refused_shortcut_keeps_settings_open_with_everything_saved() {
    let (mut f, system) = app(&three(["K", "L", "M"]), "X");
    let model = f.settings_with(&three(["K", "X", "M"]));
    let model = f.save_and_look(model).expect("Settings stays open");
    assert_eq!(model.tab, SettingsTab::Actions);
    assert!(!crate::ui::settings::settings_dirty(&model), "it is saved");
    assert!(model.actions.is_open(1));
    assert_eq!(model.actions.refused.len(), 1);
    assert_eq!(letters(&system), "KM");
    let file = std::fs::read_to_string(f.dir.path().join("actions.toml")).unwrap();
    assert!(file.contains("\"X\""), "{file}");

    // Nothing to do with shortcuts: not asked about again.
    let mut model = Box::new(f.app.build_settings_model());
    model.cfg.provider.api_key.source = "env".into();
    model.cfg.provider.api_key.env_var = "CLIPT9N_SHORTCUT_MAIN_KEY".into();
    model.key_storage = crate::ui::settings::KeyStorage::Env;
    assert!(f.save_and_look(model).is_none());

    let model = f.settings_with(&three(["K", "Y", "M"]));
    assert!(f.save_and_look(model).is_none());
    assert_eq!(letters(&system), "KMY");
}

/// The four of config.toml change at the next start only, so both the old
/// and the new keys are off limits.
#[test]
fn a_shortcut_given_up_on_the_hotkeys_page_is_free_after_a_restart() {
    let (mut f, system) = app(&three(["K", "L", "M"]), "");
    let mut model = Box::new(f.app.build_settings_model());
    model.cfg.provider.api_key.source = "env".into();
    model.cfg.provider.api_key.env_var = "CLIPT9N_SHORTCUT_MAIN_KEY".into();
    model.key_storage = crate::ui::settings::KeyStorage::Env;
    model.cfg.hotkey.replace = crate::config::Config::default().hotkey.replace;
    model.cfg.hotkey.replace.enabled = true;
    model.cfg.hotkey.replace.modifier = "cmd".into();
    model.cfg.hotkey.replace.option = true;
    model.cfg.hotkey.replace.shift = true;
    model.cfg.hotkey.replace.key = "L".into();
    let hotkeys = model.cfg.hotkey.clone();
    assert!(f.save_and_look(model).is_none());
    assert_eq!(letters(&system), "KM", "kept free for it");

    f.app.startup_hotkeys = hotkeys;
    let mut model = Box::new(f.app.build_settings_model());
    model.cfg.hotkey.replace.enabled = false;
    assert!(
        f.save_and_look(model).is_none(),
        "not a refusal of the system"
    );
    assert_eq!(letters(&system), "KM", "still held by Replace");
}

const GATEWAY: &str = "https://gateway.example/v1";

/// "Private" on K with its own provider, and two actions of the main
/// provider on the letters the app presses itself.
fn private(output: &str) -> String {
    format!(
        "[[action]]\nid = \"private\"\nname = \"Private\"\ndoes = \"rewrite\"\n\
         provider = \"openai\"\nmodel = \"small\"\n{output}{}\
         [[action]]\nid = \"fix_grammar\"\n{}[[action]]\nid = \"rewrite\"\n{}\
         [[connection]]\ntype = \"openai\"\nbase_url = \"{GATEWAY}\"\n\
         [connection.api_key]\nsource = \"env\"\nenv_var = \"CLIPT9N_OWN_KEYS_KEY\"\n",
        hotkey("K"),
        hotkey("C"),
        hotkey("V"),
    )
}

/// Replace always sends to the main provider. In a terminal the picker opens
/// instead: if the standard action it means is gone, Enter must not run the
/// user's own one that ran last, which sends somewhere else.
#[test]
fn replace_in_a_terminal_starts_on_no_row_that_sends_elsewhere() {
    use egui::Key::{ArrowDown, Backspace, Enter};
    std::env::set_var("CLIPT9N_OWN_KEYS_KEY", "sk-private");
    let list = private("");
    let at = list.find("[[connection]]").unwrap();
    let connection = &list[at..];
    let elsewhere = "provider = \"openai\"\nmodel = \"small\"\n";
    let own = |n: usize| -> String {
        let one = |i| {
            format!(
                "[[action]]\nid = \"own-{i}\"\nname = \"Own {i}\"\ndoes = \"rewrite\"\n{elsewhere}"
            )
        };
        (1..=n).map(one).collect()
    };
    let open = |rows: &str| {
        let (mut f, _) = app(&format!("{rows}{connection}"), "");
        f.app.state.last_action = Some("own-1".into());
        f.app.state.last_slot = Some(7);
        {
            let mut desktop = f.desktop.lock().unwrap();
            desktop.gestures = Gestures::Neither;
            desktop.native = SelectionRead::Text(NativeSelection {
                text: "ls -l".into(),
                range: None,
                focused: false,
                writable: false,
                web: false,
                may_be_cut: false,
            });
        }
        let ctx = ctx();
        // The last session left the focus on the first row.
        f.open_picker(&ctx);
        frame(&mut f.app, &ctx, vec![]);
        assert_eq!(f.app.picker_focus, Some(1));
        f.app.dismiss_to_idle(&ctx);
        f.app.on_hotkey(&ctx, HotkeyAction::Replace);
        assert!(matches!(f.app.app_state, AppState::Showing));
        frame(&mut f.app, &ctx, vec![]);
        frame(&mut f.app, &ctx, vec![]);
        (f, ctx)
    };
    let standard = |id: &str, more: &str| format!("[[action]]\nid = \"{id}\"\n{more}");
    let (rewrite, grammar) = (standard("rewrite", ""), standard("fix_grammar", ""));
    let rewrite_elsewhere = standard("rewrite", elsewhere);
    for (rows, row) in [
        (own(2) + &grammar + &rewrite, 4),
        // Deleted, or sent somewhere else by the user.
        (own(2) + &grammar, 3),
        (own(2) + &rewrite_elsewhere + &grammar, 4),
    ] {
        let (mut f, ctx) = open(&rows);
        assert_eq!(f.app.picker_focus, Some(row), "{rows}");
        f.press(&ctx, Enter);
        settle(&mut f.app);
        assert_eq!(f.sent().remove(0).to, "main", "{rows}");
    }

    // None is left: Enter runs nothing until the user has chosen a row.
    for (rows, n) in [
        (own(2), 2),
        (own(2) + &rewrite_elsewhere, 3),
        // With the search field.
        (own(12), 12),
    ] {
        let (mut f, ctx) = open(&rows);
        assert_eq!(f.app.prompt_model.actions.len(), n);
        assert_eq!(f.app.picker_focus, None, "{n}");
        f.press(&ctx, Enter);
        if n == 12 {
            // Searched, and erased again.
            let key = |pressed| key_event(egui::Key::O, pressed, egui::Modifiers::NONE);
            let o = vec![key(true), egui::Event::Text("o".into()), key(false)];
            frame(&mut f.app, &ctx, o);
            assert_eq!(f.app.picker_search.query, "o");
            f.press(&ctx, Backspace);
            f.press(&ctx, Enter);
        }
        // Held work and back.
        f.app.initial_focus_pending = true;
        frame(&mut f.app, &ctx, vec![]);
        f.press(&ctx, Enter);
        assert_eq!(f.app.dispatch_gen, 0, "{n}");
        assert!(matches!(f.app.app_state, AppState::Showing), "{n}");

        f.press(&ctx, ArrowDown);
        assert_eq!(f.app.picker_focus, Some(1), "{n}");
        f.press(&ctx, ArrowDown);
        assert_eq!(f.app.picker_focus, Some(2), "{n}");
        f.press(&ctx, Enter);
        settle(&mut f.app);
        assert_eq!(f.sent().remove(0).to, GATEWAY);
        // The next session starts as always.
        f.open_picker(&ctx);
        frame(&mut f.app, &ctx, vec![]);
        assert_eq!(f.app.picker_focus, f.app.prompt_model.last_slot);
    }
}

/// A system on which the shortcuts are pressed for real: the ids of K, C
/// and V, and where their events go.
struct Pressed {
    f: Fixture,
    system: crossbeam_channel::Sender<HotkeyEvent>,
    k: u32,
    c: u32,
    v: u32,
}

fn pressed(actions: &str) -> Pressed {
    std::env::set_var("CLIPT9N_OWN_KEYS_KEY", "sk-private");
    let (mut f, _) = app(actions, "");
    let (system, events) = crossbeam_channel::unbounded();
    f.app.hotkey_rx = events;
    let ids = f.app.action_hotkeys.ids();
    let id_of = |action: &str| {
        let is = |id: &&u32| f.app.action_hotkeys.action(**id) == Some(action);
        *ids.iter().find(is).unwrap()
    };
    let (k, c, v) = (id_of("private"), id_of("fix_grammar"), id_of("rewrite"));
    Pressed { f, system, k, c, v }
}

impl Pressed {
    /// The next keys the app presses set off this shortcut.
    fn sets_off(&mut self, id: u32) {
        self.f.desktop.lock().unwrap().fires = Some((self.system.clone(), id));
    }

    fn press(&mut self, id: u32) {
        self.press_at(id, std::time::Instant::now());
    }

    fn press_at(&mut self, id: u32, at: std::time::Instant) {
        let state = HotKeyState::Pressed;
        let event = GlobalHotKeyEvent { id, state };
        self.system.send(HotkeyEvent { event, at }).unwrap();
        self.f.app.drain_channels(&ctx());
    }

    fn release(&mut self, id: u32) {
        let state = HotKeyState::Released;
        let event = GlobalHotKeyEvent { id, state };
        self.system.send(HotkeyEvent::now(event)).unwrap();
        self.f.app.drain_channels(&ctx());
    }

    fn receivers(&self) -> Vec<String> {
        self.f.sent().into_iter().map(|sent| sent.to).collect()
    }
}

/// What the app writes to the log of this thread.
#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A name or an instruction can say what the user works on.
#[test]
fn no_name_of_an_action_is_in_the_log() {
    let written = Written::default();
    let writer = written.clone();
    let log = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // While there is only one, a log line that another test reaches first
    // is switched off for every thread.
    let _second = tracing::Dispatch::new(tracing_subscriber::registry());
    let _logging = tracing::subscriber::set_default(log);
    let secret = "Project Falcon";
    let list = |more: &str| {
        mail(more)
            .replace("\"Mail\"", &format!("\"{secret}\""))
            .replace("Shorten it.", &format!("{secret}: shorten it."))
    };
    for (more, foreign) in [
        ("", ""),
        ("", "K"),
        ("output = \"review\"\n", ""),
        ("output = \"replace\"\n", ""),
        // No connection of that type: it can't run.
        ("provider = \"openai\"\nmodel = \"m\"\n", ""),
    ] {
        let (mut f, _) = app(&list(more), foreign);
        if foreign.is_empty() {
            f.press_shortcut();
            if !more.starts_with("provider") {
                settle(&mut f.app);
            }
            // Nothing is selected.
            f.desktop.lock().unwrap().selection = None;
            f.app.app_state = AppState::Idle;
            f.press_shortcut();
        }
        f.app.app_state = AppState::Idle;
        f.pick(1);
    }
    let log = String::from_utf8(written.0.lock().unwrap().clone()).unwrap();
    for part in ["actions loaded", "shortcut unavailable", "can't run"] {
        assert!(log.contains(part), "{part}: {log}");
    }
    assert!(!log.contains("Falcon"), "{log}");
}

/// Whatever the keys of the app itself set off in the system is not the
/// user's shortcut on C.
#[test]
fn the_apps_own_copy_keys_run_no_other_action() {
    for selected in [None, Some(SELECTED)] {
        let mut p = pressed(&private(""));
        p.f.desktop.lock().unwrap().selection = selected.map(String::from);
        p.sets_off(p.c);
        p.press(p.k);
        p.f.app.drain_channels(&ctx());
        assert_eq!(p.f.desktop.lock().unwrap().captures, 1, "{selected:?}");
        if selected.is_some() {
            settle(&mut p.f.app);
        }
        let expected = selected.map(|_| GATEWAY.to_string());
        assert_eq!(p.receivers(), Vec::from_iter(expected));
    }
}

/// The shortcuts of config.toml read the selection the same way.
#[test]
fn the_copy_keys_of_the_built_in_shortcuts_run_no_action() {
    for replace in [true, false] {
        let mut p = pressed(&private(""));
        let id = Some(77);
        if replace {
            p.f.app.replace_hotkey_id = id;
        } else {
            p.f.app.selection_hotkey_id = id;
        }
        p.f.desktop.lock().unwrap().selection = None;
        p.sets_off(p.c);
        p.press(77);
        p.f.app.app_state = AppState::Idle;
        p.f.app.drain_channels(&ctx());
        assert_eq!(p.f.desktop.lock().unwrap().captures, 1);
        assert_eq!(p.receivers(), Vec::<String>::new());
    }
}

/// The paste comes when the user may be holding a shortcut again.
#[test]
fn the_apps_own_paste_keys_run_no_other_action() {
    let mut p = pressed(&private("output = \"replace\"\n"));
    p.press(p.k);
    p.f.app.last_translation_at = None;
    p.sets_off(p.v);
    settle(&mut p.f.app);
    p.f.app.drain_channels(&ctx());
    assert_eq!(p.f.pastes(), 1);
    assert!(matches!(p.f.app.app_state, AppState::Idle));
    assert_eq!(p.f.desktop.lock().unwrap().captures, 1);
    assert_eq!(p.receivers(), [GATEWAY]);
}

/// The key repeats, and without Shift it is another shortcut on the same
/// letter, with another provider.
#[test]
fn the_rest_of_a_held_shortcut_runs_no_other_action() {
    let list = private("").replacen("key = \"C\"", "key = \"K\"", 1);
    let without_shift = hotkey("K").replace("shift = true", "shift = false");
    let at = list.find("fix_grammar").unwrap();
    let list = format!(
        "{}{}",
        &list[..at],
        list[at..].replacen(&hotkey("K"), &without_shift, 1)
    );
    let mut p = pressed(&list);
    // Held until the app gave up, then Shift came up first.
    p.f.desktop.lock().unwrap().selection = None;
    p.press(p.k);
    p.f.desktop.lock().unwrap().selection = Some(SELECTED.into());
    p.press(p.c);
    assert!(matches!(p.f.app.app_state, AppState::Idle));
    // Now the letter too: the system reports both.
    p.release(p.k);
    p.release(p.c);
    p.press(p.c);
    settle(&mut p.f.app);
    assert_eq!(p.receivers(), ["main"]);
}

/// Pressed twice, then the user went to another window: the second press
/// was not meant for what is selected there.
#[test]
fn a_press_from_before_the_end_of_a_capture_reads_nothing() {
    let mut p = pressed(&private(""));
    p.f.app.replace_hotkey_id = Some(77);
    p.f.app.selection_hotkey_id = Some(78);
    p.f.app.prompt_hotkey_id = Some(79);
    let earlier = std::time::Instant::now();
    p.f.desktop.lock().unwrap().selection = None;
    p.press(p.k);
    p.f.desktop.lock().unwrap().selection = Some(SELECTED.into());
    let captures = p.f.desktop.lock().unwrap().captures;
    for id in [p.k, p.c, 77, 78] {
        p.press_at(id, earlier);
        assert!(matches!(p.f.app.app_state, AppState::Idle), "{id}");
    }
    assert_eq!(p.f.desktop.lock().unwrap().captures, captures);
    assert_eq!(p.receivers(), Vec::<String>::new());
    // The picker with the clipboard's text reads no window.
    p.press_at(79, earlier);
    assert!(matches!(p.f.app.app_state, AppState::Showing));
    p.f.app.dismiss_to_idle(&ctx());
    p.press(p.k);
    settle(&mut p.f.app);
    assert_eq!(p.receivers(), [GATEWAY]);
}

/// Whoever lets go of the keys too late, or has nothing selected, tries
/// again at once, or opens the picker instead.
#[test]
fn a_shortcut_works_right_after_a_try_that_read_nothing() {
    let mut p = pressed(&private(""));
    p.f.desktop.lock().unwrap().selection = None;
    p.press(p.k);
    assert_eq!(p.receivers(), Vec::<String>::new());
    p.f.app.prompt_hotkey_id = Some(78);
    p.press(78);
    assert!(matches!(p.f.app.app_state, AppState::Showing));
    p.f.app.dismiss_to_idle(&ctx());

    p.f.desktop.lock().unwrap().selection = Some(SELECTED.into());
    p.press(p.k);
    settle(&mut p.f.app);
    assert_eq!(p.receivers(), [GATEWAY]);
}

// --- over a text from the screen ---

#[test]
fn a_shortcut_takes_the_selection_and_not_the_screen_text() {
    for more in ["", "output = \"review\"\n", "output = \"replace\"\n"] {
        for selected in [Some(SELECTED), None] {
            let (mut f, _) = app(&mail(more), "");
            f.app.prompt_model.source_kind = SourceKind::Screen;
            f.app.prompt_model.clipboard_text = "from the screen".into();
            f.app.prepare_picker();
            f.desktop.lock().unwrap().selection = selected.map(String::from);
            f.press_shortcut();
            if selected.is_some() {
                settle(&mut f.app);
            }
            assert_eq!(f.texts(), Vec::from_iter(selected), "{more:?}");
            if selected.is_none() {
                assert_eq!(f.state(), "showing");
                assert_eq!(f.app.prompt_model.source_kind, SourceKind::Screen);
                assert_eq!(f.app.prompt_model.clipboard_text, "from the screen");
            }
        }
    }
    // The question about a long one is about the selection.
    let (mut f, _) = app(&mail(""), "");
    f.app.prompt_model.source_kind = SourceKind::Screen;
    f.app.prompt_model.source_note = Some("Check the words.".into());
    f.app.prepare_picker();
    f.app.cfg.ui.confirm_size_threshold = 3;
    f.press_shortcut();
    assert!(matches!(f.app.app_state, AppState::ConfirmingSize { .. }));
    assert_eq!(f.app.prompt_model.source_kind, SourceKind::Selection);
    assert_eq!(f.app.prompt_model.source_note, None);
}

// --- translating from the screen ---

fn screen(letter: &str) -> String {
    format!("[screen]\n{}", hotkey(letter))
}

/// Press the shortcut that translates from the screen, like the system.
fn press_for_screen(f: &mut Fixture) {
    let (tx, rx) = crossbeam_channel::unbounded();
    f.app.hotkey_rx = rx;
    let id = f.app.action_hotkeys.screen().expect("registered");
    for state in [HotKeyState::Pressed, HotKeyState::Released] {
        let event = GlobalHotKeyEvent { id, state };
        tx.send(HotkeyEvent::now(event)).unwrap();
    }
    f.app.drain_channels(&ctx());
}

fn with_reader(f: &mut Fixture) -> Arc<Mutex<FakeScreen>> {
    let reader = FakeReader::default();
    let screen = Arc::clone(&reader.0);
    f.app.screen = ScreenState::new(Arc::new(reader));
    screen
}

#[test]
fn the_shortcut_for_the_screen_starts_a_reading_and_sends_nothing() {
    let (mut f, system) = app(&(mail("") + &screen("T")), "");
    assert_eq!(letters(&system), "KT");
    let reader = with_reader(&mut f);
    press_for_screen(&mut f);
    assert_eq!(f.state(), "reading_screen");
    let start = std::time::Instant::now();
    while reader.lock().unwrap().requests.is_empty() {
        assert!(start.elapsed().as_secs() < 30, "never asked");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(reader.lock().unwrap().requests[0].from_shortcut);
    assert!(f.sent().is_empty());
    assert_eq!(f.desktop.lock().unwrap().captures, 0, "no selection read");

    // The action has its own shortcut still.
    f.app.dismiss_to_idle(&ctx());
    f.press_shortcut();
    settle(&mut f.app);
    assert_eq!(f.texts(), [SELECTED]);
}

/// The window opens under the hand that still holds the shortcut.
#[test]
fn the_letter_of_the_shortcut_for_the_screen_is_not_typed_into_the_message() {
    let (mut f, _) = app(&(mail("") + &screen("T")), "");
    with_reader(&mut f).lock().unwrap().no_access = true;
    press_for_screen(&mut f);
    assert_eq!(f.state(), "showing");
    assert!(f.app.prompt_model.screen_problem.is_some());
    assert_eq!(
        f.app.letter_of(HotkeyAction::Screen),
        Some(egui::Key::T),
        "known, so it is held back"
    );
}

#[test]
fn a_hand_edit_moves_the_shortcut_for_the_screen_along() {
    let (mut f, system) = app(&(mail("") + &screen("T")), "");
    let before = f.app.action_hotkeys.screen();
    f.write(&(mail("") + &screen("N") + "# longer\n"));
    f.app.refresh_actions();
    assert_eq!(letters(&system), "KN");
    assert_ne!(f.app.action_hotkeys.screen(), before);
    f.write(&mail(""));
    f.app.refresh_actions();
    assert_eq!(letters(&system), "K");
    assert_eq!(f.app.action_hotkeys.screen(), None);
}

/// Turned on in Settings by someone who has no actions.toml.
#[test]
fn turning_the_shortcut_for_the_screen_on_writes_the_standard_list_with_it() {
    let (mut f, system) = app(&mail(""), "");
    std::fs::remove_file(f.dir.path().join("actions.toml")).unwrap();
    std::fs::remove_file(f.dir.path().join(crate::actions::LAST_GOOD_FILE)).unwrap();
    f.app.reload_actions();
    assert_eq!(letters(&system), "");
    let config = || std::fs::read(f.app.config_path()).ok();
    let config_before = config();

    let mut list = Actions::standard();
    list.set_screen_hotkey(Some(crate::actions::ActionHotkey::for_screen()));
    let mut model = Box::new(f.app.build_settings_model());
    model.actions.set_list(list.clone());
    assert!(f.save_and_look(model).is_none(), "closed");
    assert_eq!(letters(&system), "T", "works right after Save");
    assert_eq!(std::fs::read(f.app.config_path()).ok(), config_before);
    let loaded = Actions::load(f.dir.path(), &f.app.cfg);
    assert_eq!(loaded.problem, None);
    assert_eq!(loaded.actions, list);
    assert!(loaded.actions.is_standard_order(), "the picker as it was");

    // And off again.
    let mut model = Box::new(f.app.build_settings_model());
    model.actions.set_list(Actions::standard());
    assert!(f.save_and_look(model).is_none());
    assert_eq!(letters(&system), "");
}

#[test]
fn a_refused_shortcut_for_the_screen_keeps_the_hotkeys_page_open() {
    let (mut f, system) = app(&mail(""), "X");
    f.app.set_glossary_malformed(false);
    let model = f.settings_with(&(mail("") + &screen("X")));
    let model = f.save_and_look(model).expect("Settings stays open");
    assert_eq!(model.tab, SettingsTab::Hotkeys);
    assert!(!crate::ui::settings::settings_dirty(&model), "it is saved");
    assert_eq!(letters(&system), "K", "the others work");
    assert_eq!(
        f.app.compute_tray_status(),
        TrayStatus::Warn(WarnReason::HotkeyInUse)
    );
}

/// The rest of Settings has nothing to do with that file.
#[test]
fn a_broken_file_stops_a_change_of_the_shortcut_for_the_screen_only() {
    let (mut f, system) = app(&(mail("") + &screen("T")), "");
    f.write("[[action]\n");
    f.app.refresh_actions();
    assert_eq!(letters(&system), "KT", "the last version that worked");

    let model = f.settings_with(&(mail("") + &screen("N")));
    let model = f.save_and_look(model).expect("Settings stays open");
    assert_eq!(model.tab, SettingsTab::Actions);
    assert!(model.actions.conflict.is_some());
    assert_eq!(letters(&system), "KT");

    let mut model = Box::new(f.app.build_settings_model());
    model.cfg.provider.api_key.source = "env".into();
    model.cfg.provider.api_key.env_var = "CLIPT9N_SHORTCUT_MAIN_KEY".into();
    model.key_storage = crate::ui::settings::KeyStorage::Env;
    model.cfg.ui.confirm_size_threshold = 777;
    assert!(f.save_and_look(model).is_none(), "saved");
    assert_eq!(f.app.cfg.ui.confirm_size_threshold, 777);
}

/// Open the picker with this text from the screen.
fn read_screen(f: &mut Fixture, reader: &Mutex<FakeScreen>, text: &str, doubtful: bool) {
    reader.lock().unwrap().results.push_back(Ok(ScreenText {
        text: text.into(),
        doubtful,
        missing: false,
        not_installed: None,
    }));
    f.app.translate_from_screen(&ctx(), false);
    let start = std::time::Instant::now();
    while f.state() == "reading_screen" {
        assert!(start.elapsed().as_secs() < 30, "still reading");
        f.app.follow_screen_read(&ctx(), start);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(f.state(), "showing");
    assert_eq!(f.app.prompt_model.source_kind, SourceKind::Screen);
}

/// The hint is there after a text was read by a command without a shortcut.
fn hinted(f: &mut Fixture, reader: &Mutex<FakeScreen>, doubtful: bool) -> bool {
    let text = "Der Aufzug ist heute außer Betrieb.";
    read_screen(f, reader, text, doubtful);
    f.app.prompt_model.screen_hint
}

/// It is only words, whatever they look like: no tags are explained to the
/// model or taken out of its answer, and the size is that of the words.
#[test]
fn a_text_from_the_screen_has_no_formatting() {
    let text = "<p>Guten <b>Tag</b></p> oder <1>Tag</1>";
    for asks in [false, true] {
        let (mut f, _) = app(&mail(""), "");
        let reader = with_reader(&mut f);
        f.connect_to("<1>main</1");
        // What the selection has is none of its business.
        f.desktop.lock().unwrap().selection_html = Some("<p>Guten <b>Tag</b></p>".into());
        f.app.cfg.ui.confirm_size_threshold = text.len() - usize::from(asks);
        read_screen(&mut f, &reader, text, false);
        f.app.dispatch(&ctx(), 1);
        if asks {
            let AppState::ConfirmingSize { char_count, .. } = f.app.app_state else {
                panic!("{}", f.state());
            };
            assert_eq!(char_count, text.len());
            f.app
                .apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
        }
        let AppState::Translating { job, .. } = &f.app.app_state else {
            panic!("{}", f.state());
        };
        assert!(job.markup.is_none() && !job.misses_formatting);
        settle(&mut f.app);
        assert_eq!(f.texts(), [text]);
        assert!(!f.sent()[0].system.contains("numbered tags"));
        assert_eq!(f.clipboard().as_deref(), Some("done by <1>main</1"));
        assert_eq!(f.desktop.lock().unwrap().html, None);
    }
}

#[test]
fn a_shortcut_for_the_screen_is_mentioned_once() {
    let (mut f, _) = app(&mail(""), "");
    let reader = with_reader(&mut f);
    assert!(!hinted(&mut f, &reader, true), "the note is more important");
    assert!(hinted(&mut f, &reader, false));
    let state = || State::load(&f.dir.path().join("state.toml"));
    assert!(state().screen_hint_shown, "also after a restart");
    assert!(!hinted(&mut f, &reader, false));
}

#[test]
fn no_shortcut_is_mentioned_where_there_is_one_or_can_be_none() {
    let on = mail("") + &screen("T");
    let foreign = "T";
    for (actions, foreign) in [(&on, ""), (&on, foreign)] {
        let (mut f, _) = app(actions, foreign);
        let reader = with_reader(&mut f);
        assert!(!hinted(&mut f, &reader, false));
        assert!(!f.app.state.screen_hint_shown);
    }
    let mut f = app_on_file(&mail(""));
    f.app.attach_hotkeys_in(
        Box::new(FakeRegistrar(Default::default())),
        SelectionAutomation::Unsupported("Wayland"),
    );
    let reader = with_reader(&mut f);
    assert!(!hinted(&mut f, &reader, false));

    // It goes when the shortcut is turned on.
    let (mut f, _) = app(&mail(""), "");
    let reader = with_reader(&mut f);
    assert!(hinted(&mut f, &reader, false));
    f.write(&on);
    f.app.reload_actions();
    f.app.prepare_picker();
    assert!(!f.app.prompt_model.screen_hint);
}
