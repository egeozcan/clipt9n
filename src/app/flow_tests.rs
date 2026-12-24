//! Translation-flow behaviour (plan §5): focus loss, held work, copy
//! failures, the clipboard revision check, 401 repair, the open-work
//! guard and `last_slot` bookkeeping. These drive `ClipApp` directly
//! with in-memory doubles; no real clipboard, window or network.

use std::sync::{Arc, Mutex};

use super::channels::HotkeyAction;
use super::held::{BlurAction, ClipboardMark, HeldKind, Job, ProblemCause};
use super::test_support::{test_app_with_desktop, FakeDesktop};
use super::translation::TranslationOutcome;
use super::{AppState, ClipApp};
use crate::desktop_io::ClipboardPrint;
use crate::error::TranslateError;
use crate::translator::{Action, Translated};
use crate::ui::held::{HeldListOutcome, ProblemOutcome};
use crate::ui::prompt::SourceKind;
use crate::ui::result::{ResultOutcome, CLIPBOARD_CHANGED, COPY_FAILED};
use crate::ui::size_confirm::SizeConfirmOutcome;

pub(super) const GEN: u64 = 5;

/// A picker job for `source`, marked against the fake desktop's default
/// clipboard (revision 1).
pub(super) fn job(source: &str, review: bool) -> Job {
    Job {
        source_text: source.into(),
        action: Action::Translate {
            code: "en".into(),
            label: Some("English".into()),
        },
        action_label: "Translate to English".into(),
        overlay_label: "Translating to English…".into(),
        slot: 1,
        detected_source_lang: None,
        review,
        clipboard_mark: ClipboardMark {
            revision: Some(1),
            print: None,
        },
        origin: default_origin(),
        connection: crate::config::Config::default().connection_id(),
        held_id: None,
        action_id: "slot_1".into(),
        cfg: Arc::default(),
        remember: true,
        replaces: false,
        parts: Arc::default(),
        maker: None,
        saved: None,
        again: false,
        examples: Vec::new(),
        sent: Arc::default(),
        markup: None,
        misses_formatting: false,
    }
}

/// What Send in the Custom editor builds.
fn custom_job(app: &ClipApp, action: Action) -> Job {
    let request = super::held::Request {
        action,
        action_label: "Custom prompt".into(),
        overlay_label: "…".into(),
    };
    app.job_for_current_source(&app.standard_run(8).unwrap(), request, false)
}

/// Where the default config sends requests (the job fixture's origin).
fn default_origin() -> String {
    crate::config::Config::default()
        .provider_endpoint()
        .unwrap()
        .origin_full()
}

pub(super) fn new_app() -> (tempfile::TempDir, ClipApp, Arc<Mutex<FakeDesktop>>) {
    let dir = tempfile::tempdir().unwrap();
    let glossary_path = dir.path().join("glossary.toml");
    std::fs::write(&glossary_path, "").unwrap();
    let (app, desktop) = test_app_with_desktop(glossary_path);
    (dir, app, desktop)
}

pub(super) fn ctx() -> egui::Context {
    egui::Context::default()
}

pub(super) fn translating(app: &mut ClipApp, job: Job, visible: bool) {
    app.dispatch_gen = GEN;
    app.app_state = AppState::Translating {
        gen: GEN,
        job,
        started_at: std::time::Instant::now(),
        visible,
        retry_of: None,
    };
}

pub(super) fn finish(app: &mut ClipApp, result: Result<String, TranslateError>) {
    finish_with(app, result.map(Into::into));
}

pub(super) fn finish_with(app: &mut ClipApp, result: Result<Translated, TranslateError>) {
    let AppState::Translating { job, .. } = &app.app_state else {
        panic!("not translating: {}", app.app_state.label());
    };
    let outcome = TranslationOutcome {
        result,
        gen: GEN,
        job: job.clone(),
        target: None,
    };
    app.handle_translation_done(outcome, &ctx());
}

fn provider_error(status: u16) -> TranslateError {
    TranslateError::Provider {
        status,
        message: "nope".into(),
    }
}

/// Run one pass with the window focused / unfocused.
pub(super) fn focus(app: &mut ClipApp, focused: bool) {
    let ctx = ctx();
    let input = egui::RawInput {
        focused,
        ..Default::default()
    };
    let mut output = ctx.run_pass(input, |ctx| app.handle_focus_change(ctx));
    output.textures_delta.clear();
}

pub(super) fn blur(app: &mut ClipApp) {
    focus(app, true);
    focus(app, false);
}

pub(super) fn held_kinds(app: &ClipApp) -> Vec<&'static str> {
    app.held
        .iter()
        .map(|h| match &h.kind {
            HeldKind::Result { .. } => "result",
            HeldKind::Problem { .. } => "problem",
            HeldKind::Original => "original",
        })
        .collect()
}

// ---------------------------------------------------------------------
// B4 / B19 — slot labels and last_slot
// ---------------------------------------------------------------------

#[test]
fn picking_a_slot_that_shares_a_code_sends_that_slots_label() {
    let (_dir, mut app, _) = new_app();
    app.prompt_model.clipboard_text = "Hello".into();
    app.app_state = AppState::Showing;
    app.dispatch(&ctx(), 3);
    let AppState::Translating { job, .. } = &app.app_state else {
        panic!("expected Translating, got {}", app.app_state.label());
    };
    assert!(matches!(
        &job.action,
        Action::Translate { code, label: Some(label) }
            if code == "de" && label == "Deutsch (formell)"
    ));
    assert_eq!(job.action_label, "Translate to Deutsch (formell)");
}

#[test]
fn last_slot_is_recorded_only_when_a_send_is_dispatched() {
    let (_dir, mut app, _) = new_app();
    app.state.last_slot = Some(1);
    app.cfg.ui.confirm_size_threshold = 10;
    app.prompt_model.clipboard_text = "definitely longer than ten".into();
    app.app_state = AppState::Showing;

    app.dispatch(&ctx(), 2);
    assert!(matches!(app.app_state, AppState::ConfirmingSize { .. }));
    assert_eq!(app.state.last_slot, Some(1), "a pick is not a send");

    app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
    assert_eq!(
        app.state.last_slot,
        Some(1),
        "a cancelled send is not a default"
    );

    app.last_translation_at = None;
    app.app_state = AppState::Showing;
    app.dispatch(&ctx(), 2);
    app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Confirm);
    assert!(matches!(app.app_state, AppState::Translating { .. }));
    assert_eq!(app.state.last_slot, Some(2));
    assert_eq!(
        super::super::state::State::load(&app.state_path).last_slot,
        Some(2)
    );
}

#[test]
fn a_custom_send_never_becomes_the_inline_target() {
    let (_dir, mut app, desktop) = new_app();
    app.state.last_slot = Some(2);
    app.prompt_model.clipboard_text = "Hello".into();
    let custom = Action::Custom {
        instruction: "shout".into(),
    };
    let job = custom_job(&app, custom);
    app.submit_job(&ctx(), job, None, None);
    assert!(matches!(app.app_state, AppState::Translating { .. }));
    assert_eq!(app.state.last_slot, Some(2));

    // Even a hand-edited state can't point the inline hotkey at Custom.
    app.state.last_slot = Some(8);
    app.app_state = AppState::Idle;
    desktop.lock().unwrap().selection = Some("Hallo".into());
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    let AppState::TranslatingInline { job, .. } = &app.app_state else {
        panic!("inline hotkey refused: {}", app.app_state.label());
    };
    let default_slot = app.cfg.hotkey.replace.default_slot;
    let Some(super::pure::Intent::Translate {
        action_label: expected,
        ..
    }) = super::pure::decide_intent(default_slot, &app.cfg)
    else {
        panic!("default inline slot must be inlineable");
    };
    assert_eq!(job.action_label, expected);
}

// ---------------------------------------------------------------------
// B5 — focus loss never loses work
// ---------------------------------------------------------------------

#[test]
fn blur_while_translating_hides_forgets_the_app_and_keeps_the_job() {
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", false), true);
    app.previous_app_pid = Some(4242);

    blur(&mut app);

    assert!(matches!(
        app.app_state,
        AppState::Translating {
            visible: false,
            gen: GEN,
            ..
        }
    ));
    assert_eq!(app.previous_app_pid, None);
    assert!(!super::wants_window(&app.app_state));

    // The hidden job completes: clipboard untouched since capture → copy.
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(desktop.lock().unwrap().writes, vec!["Hello".to_string()]);
    assert!(app.held.is_empty());
}

#[test]
fn hidden_review_completion_is_held_not_dropped() {
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", true), false);
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(held_kinds(&app), vec!["result"]);
    assert!(desktop.lock().unwrap().writes.is_empty());
}

#[test]
fn blur_on_review_result_holds_it_as_later() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", true), true);
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));

    blur(&mut app);

    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(held_kinds(&app), vec!["result"]);
}

#[test]
fn blur_state_table() {
    let blur_action = |state: &AppState| super::held::blur_action(state, SourceKind::Clipboard);
    let custom = crate::ui::custom_prompt::CustomPromptModel::default();
    let confirm = |custom_draft| AppState::ConfirmingSize {
        job: job("x", false),
        char_count: 1,
        preview: "x".into(),
        custom_draft,
        parts: None,
        retry_of: None,
    };
    assert_eq!(blur_action(&confirm(None)), BlurAction::Dismiss);
    assert_eq!(
        blur_action(&confirm(Some(custom.clone()))),
        BlurAction::Stay
    );
    assert_eq!(
        blur_action(&AppState::ShowingHistory {
            model: Default::default()
        }),
        BlurAction::Stay
    );
    assert_eq!(
        blur_action(&AppState::EnteringCustom { model: custom }),
        BlurAction::Stay
    );
}

#[test]
fn custom_stays_on_blur_and_drops_always_on_top_until_refocused() {
    let (_dir, mut app, _) = new_app();
    app.app_state = AppState::EnteringCustom {
        model: crate::ui::custom_prompt::CustomPromptModel {
            instruction: "make it formal".into(),
            ..Default::default()
        },
    };
    blur(&mut app);
    assert!(
        matches!(&app.app_state, AppState::EnteringCustom { model } if model.instruction == "make it formal")
    );
    assert_eq!(app.last_sent_on_top, Some(false));
    focus(&mut app, true);
    assert_eq!(app.last_sent_on_top, Some(true));
}

#[test]
fn held_result_and_custom_draft_both_survive_blur_and_return() {
    let (_dir, mut app, _) = new_app();
    // Result A held via Later.
    translating(&mut app, job("A", true), true);
    finish(&mut app, Ok("result A".into()));
    app.apply_result_outcome(&ctx(), ResultOutcome::Later);
    // Custom draft for B.
    app.prompt_model.clipboard_text = "B".into();
    app.app_state = AppState::EnteringCustom {
        model: crate::ui::custom_prompt::CustomPromptModel {
            clipboard_text: "B".into(),
            instruction: "draft".into(),
            ..Default::default()
        },
    };
    blur(&mut app);
    focus(&mut app, true);
    assert!(
        matches!(&app.app_state, AppState::EnteringCustom { model } if model.instruction == "draft")
    );
    assert_eq!(held_kinds(&app), vec!["result"]);
}

#[test]
fn cancel_on_a_size_confirm_from_custom_returns_to_the_draft() {
    let (_dir, mut app, _) = new_app();
    app.cfg.ui.confirm_size_threshold = 3;
    app.prompt_model.clipboard_text = "long enough".into();
    let draft = crate::ui::custom_prompt::CustomPromptModel {
        clipboard_text: "long enough".into(),
        instruction: "be brief".into(),
        ..Default::default()
    };
    let action = Action::Custom {
        instruction: "be brief".into(),
    };
    let job = custom_job(&app, action);
    app.submit_job(&ctx(), job, Some(draft), None);
    assert!(matches!(
        app.app_state,
        AppState::ConfirmingSize {
            custom_draft: Some(_),
            ..
        }
    ));
    blur(&mut app);
    assert!(
        matches!(app.app_state, AppState::ConfirmingSize { .. }),
        "stays on blur"
    );

    app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
    assert!(
        matches!(&app.app_state, AppState::EnteringCustom { model } if model.instruction == "be brief")
    );
}

/// Round-8 finding: cancelling a large Custom send's confirmation kept
/// the draft, but the instruction field had lost focus — new keystrokes
/// went nowhere.
#[test]
fn cancelling_a_large_custom_send_returns_typing_to_the_instruction() {
    let (_dir, mut app, _) = new_app();
    app.cfg.ui.confirm_size_threshold = 3;
    app.prompt_model.clipboard_text = "long enough".into();
    app.app_state = AppState::EnteringCustom {
        model: crate::ui::custom_prompt::CustomPromptModel {
            clipboard_text: "long enough".into(),
            instruction: "be brief".into(),
            focus_textarea_next_frame: true,
            ..Default::default()
        },
    };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    frame_mods(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Enter, true, egui::Modifiers::COMMAND)],
        egui::Modifiers::COMMAND,
    );
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Enter, false, egui::Modifiers::NONE)],
    );
    assert!(
        matches!(app.app_state, AppState::ConfirmingSize { .. }),
        "large: confirm first ({})",
        app.app_state.label()
    );
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Escape, true, egui::Modifiers::NONE)],
    );
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Escape, false, egui::Modifiers::NONE)],
    );
    assert!(matches!(app.app_state, AppState::EnteringCustom { .. }));
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![egui::Event::Text("!".into())]);
    let AppState::EnteringCustom { model } = &app.app_state else {
        panic!("draft lost: {}", app.app_state.label());
    };
    assert_eq!(model.instruction, "be brief!", "typing reaches the draft");
}

/// Round-8 finding: Back from Held work put focus on the last-used slot,
/// not the one the user had moved to — Enter then sent another action.
#[test]
fn back_from_held_work_restores_the_pickers_focus() {
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("other", true), false);
    finish(&mut app, Ok("held result".into()));
    assert_eq!(app.held.len(), 1);
    desktop.lock().unwrap().text = Some("Hallo".into());
    app.state.last_slot = Some(1);
    app.on_hotkey(&ctx(), HotkeyAction::Prompt);
    assert!(matches!(app.app_state, AppState::Showing));
    let ctx = ctx();
    let first = frame_focus(&mut app, &ctx, vec![]);
    let arrow = |pressed| key_event(egui::Key::ArrowDown, pressed, egui::Modifiers::NONE);
    frame(&mut app, &ctx, vec![arrow(true)]);
    frame(&mut app, &ctx, vec![arrow(false)]);
    frame(&mut app, &ctx, vec![arrow(true)]);
    let moved = frame_focus(&mut app, &ctx, vec![arrow(false)]);
    assert_ne!(moved, first, "focus moved off the last-used slot");
    assert_eq!(app.picker_focus, Some(3));

    // Open Held work (the header control), then Esc back.
    app.open_held_list(true);
    frame(&mut app, &ctx, vec![]);
    let esc = |pressed| key_event(egui::Key::Escape, pressed, egui::Modifiers::NONE);
    frame(&mut app, &ctx, vec![esc(true)]);
    frame(&mut app, &ctx, vec![esc(false)]);
    assert!(matches!(app.app_state, AppState::Showing));
    let back = frame_focus(&mut app, &ctx, vec![]);
    assert_eq!(back, moved, "focus is where the user left it");

    // A new summon starts on the last-used slot again.
    app.dismiss_to_idle(&ctx);
    app.on_hotkey(&ctx, HotkeyAction::Prompt);
    assert_eq!(frame_focus(&mut app, &ctx, vec![]), first);
}

/// Round-8 finding: with Reduce Motion the spinner (and with it the only
/// scheduled repaint) is gone, so the elapsed time froze. Translating
/// still asks for a repaint within a second.
#[test]
fn translating_with_reduced_motion_keeps_the_elapsed_time_ticking() {
    for reduced in [true, false] {
        let (_dir, mut app, _) = new_app();
        app.reduced_motion = reduced;
        translating(&mut app, job("Hallo", false), true);
        let ctx = ctx();
        // Settle first-frame layout passes; the steady state is what counts.
        let mut delay = std::time::Duration::ZERO;
        for _ in 0..6 {
            let mut input = egui::RawInput::default();
            app.preprocess_input(&mut input);
            let mut output = ctx.run_ui(input, |ui| app.render(ui));
            output.textures_delta.clear();
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        assert!(
            delay <= std::time::Duration::from_secs(1),
            "reduced motion {reduced}: next repaint in {delay:?}"
        );
    }
}

#[test]
fn summoning_while_a_job_runs_hidden_reshows_translating() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), false);
    app.on_hotkey(&ctx(), HotkeyAction::Prompt);
    assert!(matches!(
        app.app_state,
        AppState::Translating { visible: true, .. }
    ));
}

// ---------------------------------------------------------------------
// Held work — Review result, Problems, Retry
// ---------------------------------------------------------------------

#[test]
fn review_later_holds_discard_drops_and_esc_is_later() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", true), true);
    finish(&mut app, Ok("Hello".into()));
    app.apply_result_outcome(&ctx(), ResultOutcome::Later);
    assert_eq!(held_kinds(&app), vec!["result"]);

    let id = app.held[0].id;
    app.open_held_list(true);
    app.apply_held_list_outcome(&ctx(), HeldListOutcome::Show(id));
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));
    assert!(app.held.is_empty(), "on screen, not duplicated");
    app.apply_result_outcome(&ctx(), ResultOutcome::Discard);
    assert!(app.held.is_empty());
    assert!(matches!(app.app_state, AppState::Idle));
}

#[test]
fn failed_jobs_become_problems_instead_of_being_dropped() {
    for (error, cause) in [
        (provider_error(401), ProblemCause::KeyRejected),
        (provider_error(403), ProblemCause::KeyRejected),
        (provider_error(404), ProblemCause::NotFound),
        (provider_error(429), ProblemCause::RateLimited),
        (
            provider_error(502),
            ProblemCause::ServerError { status: 502 },
        ),
        (
            TranslateError::Network("down".into()),
            ProblemCause::ConnectionFailed,
        ),
    ] {
        let (_dir, mut app, _) = new_app();
        translating(&mut app, job("Hallo", false), false);
        finish(&mut app, Err(error));
        assert!(matches!(app.app_state, AppState::Idle));
        let [item] = app.held.as_slice() else {
            panic!("expected one held problem for {cause:?}");
        };
        assert!(matches!(&item.kind, HeldKind::Problem { cause: c, .. } if *c == cause));
        assert_eq!(item.job.source_text, "Hallo", "the original source is kept");
    }

    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Err(provider_error(500)));
    assert!(matches!(app.app_state, AppState::ShowingProblem { .. }));
}

#[test]
fn retry_goes_through_size_confirm_and_cancel_keeps_the_problem() {
    let (_dir, mut app, _) = new_app();
    app.cfg.ui.confirm_size_threshold = 3;
    translating(&mut app, job("a long source", false), false);
    finish(&mut app, Err(provider_error(503)));
    let id = app.held[0].id;

    app.open_held_list(false);
    app.apply_held_list_outcome(&ctx(), HeldListOutcome::Retry(id));
    let AppState::ConfirmingSize { job, retry_of, .. } = &app.app_state else {
        panic!("large retry must confirm first: {}", app.app_state.label());
    };
    assert_eq!(job.held_id, Some(id));
    assert!(retry_of.is_some());
    assert!(app.held.is_empty());

    app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
    assert_eq!(app.held.len(), 1);
    assert_eq!(app.held[0].id, id);
}

#[test]
fn a_failing_retry_updates_the_same_problem_in_place() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), false);
    finish(&mut app, Err(provider_error(503)));
    translating(&mut app, job("other", true), false);
    finish(&mut app, Ok("other result".into()));
    let problem_id = app.held[0].id;
    assert_eq!(held_kinds(&app), vec!["problem", "result"]);

    app.show_item(app.held[0].clone(), None);
    app.held.remove(0);
    app.apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
    let AppState::Translating { job, .. } = &app.app_state else {
        panic!("retry should dispatch: {}", app.app_state.label());
    };
    assert_eq!(job.held_id, Some(problem_id));
    let job = job.clone();
    // Hidden by the time it fails again.
    if let AppState::Translating { visible, gen, .. } = &mut app.app_state {
        *visible = false;
        *gen = GEN;
    }
    app.dispatch_gen = GEN;
    app.handle_translation_done(
        TranslationOutcome {
            result: Err(provider_error(429)),
            gen: GEN,
            job,
            target: None,
        },
        &ctx(),
    );
    assert_eq!(held_kinds(&app), vec!["problem", "result"]);
    assert_eq!(app.held[0].id, problem_id);
    assert!(matches!(
        app.held[0].kind,
        HeldKind::Problem {
            cause: ProblemCause::RateLimited,
            ..
        }
    ));
}

#[test]
fn a_retry_keeps_the_original_capture_mark_and_holds_over_a_newer_copy() {
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Err(provider_error(503)));
    assert!(matches!(app.app_state, AppState::ShowingProblem { .. }));
    // The user copies something unrelated, then retries the original.
    desktop.lock().unwrap().external_copy("unrelated");
    app.apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
    let AppState::Translating { job, .. } = &app.app_state else {
        panic!("retry should dispatch: {}", app.app_state.label());
    };
    assert_eq!(
        job.clipboard_mark.revision,
        Some(1),
        "a retry keeps the original capture revision"
    );
    if let AppState::Translating { gen, .. } = &mut app.app_state {
        *gen = GEN;
    }
    app.dispatch_gen = GEN;
    finish(&mut app, Ok("Hello".into()));
    assert!(
        desktop.lock().unwrap().writes.is_empty(),
        "the newer copy must not be overwritten"
    );
    assert_eq!(desktop.lock().unwrap().text.as_deref(), Some("unrelated"));
    assert!(matches!(
        &app.app_state,
        AppState::ShowingResult { banner: Some(b), .. } if b == CLIPBOARD_CHANGED
    ));
}

/// Round-8 finding: Enter pressed while Translating was on screen, with
/// the completion drained between the raw-input hook and the UI pass:
/// the new Review treated that Enter as Copy and wrote an unseen result.
#[test]
fn an_enter_typed_in_translating_never_copies_the_review_that_replaced_it() {
    let (_dir, mut app, desktop) = new_app();
    let ctx = ctx();
    translating(&mut app, job("Hallo", true), true);
    frame(&mut app, &ctx, vec![]);
    // Raw-input hook: the Enter lands in Translating.
    let mut input = egui::RawInput {
        events: vec![enter(true)],
        ..Default::default()
    };
    app.preprocess_input(&mut input);
    // `logic` drains the completion: Review replaces Translating.
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
    frame(&mut app, &ctx, vec![enter(false)]);
    assert!(
        matches!(app.app_state, AppState::ShowingResult { .. }),
        "Review stays: {}",
        app.app_state.label()
    );
    assert!(desktop.lock().unwrap().writes.is_empty(), "nothing copied");

    // Nor does one right behind it: the user may still be typing.
    frame(&mut app, &ctx, vec![enter(true)]);
    frame(&mut app, &ctx, vec![enter(false)]);
    assert!(desktop.lock().unwrap().writes.is_empty(), "nothing copied");

    // A fresh Enter in Review copies.
    app.key_arming
        .let_pass(std::time::Duration::from_millis(500));
    frame(&mut app, &ctx, vec![enter(true)]);
    frame(&mut app, &ctx, vec![enter(false)]);
    assert_eq!(desktop.lock().unwrap().writes, ["Hello"]);
}

#[test]
fn cancelling_a_retry_puts_the_problem_back() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Err(provider_error(503)));
    app.apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
    assert!(matches!(app.app_state, AppState::Translating { .. }));
    app.cancel_translation(&ctx());
    assert_eq!(held_kinds(&app), vec!["problem"]);
}

#[test]
fn problem_view_states_the_current_destination_and_an_origin_change() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Err(provider_error(503)));
    let AppState::ShowingProblem { item, .. } = &app.app_state else {
        panic!("visible failure shows the Problem view");
    };
    let mut item = item.clone();
    let now = app.current_origin();
    assert!(app.problem_model(&item, None).origin_change.is_none());
    item.job.origin = "https://old.example.com".into();
    item.job.connection.base_url = "https://old.example.com/v1".into();
    let model = app.problem_model(&item, None);
    assert_eq!(
        model.retry_line,
        format!("Retry Translate to English — sends to {now}")
    );
    let change = model.origin_change.expect("origin changed");
    assert!(change.contains("https://old.example.com/v1"), "{change}");
    assert!(
        change.contains(&app.cfg.connection_id().base_url),
        "{change}"
    );
}

#[test]
fn a_retry_to_a_changed_origin_confirms_both_origins_first_whatever_its_size() {
    for from_held_list in [true, false] {
        let (_dir, mut app, _) = new_app();
        let mut failed = job("Hallo", false);
        failed.origin = "https://old.example.com".into();
        failed.connection.base_url = "https://old.example.com/v1".into();
        translating(&mut app, failed, !from_held_list);
        finish(&mut app, Err(provider_error(401)));
        if from_held_list {
            let id = app.held[0].id;
            app.open_held_list(false);
            app.apply_held_list_outcome(&ctx(), HeldListOutcome::Retry(id));
        } else {
            app.apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
        }
        let AppState::ConfirmingSize { job, retry_of, .. } = &app.app_state else {
            panic!(
                "a small retry to a new origin must ask first: {}",
                app.app_state.label()
            );
        };
        assert_eq!(
            super::prompt::retry_origin_change(job, retry_of.as_deref()),
            Some((
                "https://old.example.com/v1".into(),
                app.cfg.connection_id().base_url
            ))
        );
        // Cancel sends nothing and keeps the problem.
        app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
        assert_eq!(held_kinds(&app), vec!["problem"]);
    }

    // Same origin, small source: sent straight away.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Err(provider_error(503)));
    app.apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
    assert!(matches!(app.app_state, AppState::Translating { .. }));
}

/// Round-5 finding: a request that failed at gateway tenant A was resent
/// straight to tenant B on the same origin. Retry compares the whole
/// routing identity and states both endpoints first.
#[test]
fn a_retry_to_another_tenant_or_key_on_the_same_origin_confirms_both_endpoints() {
    type Change = fn(&mut crate::config::Config);
    let cases: [(Change, &str, &str); 3] = [
        (
            |cfg| cfg.provider.base_url = "https://gateway.example/tenant-b".into(),
            "https://gateway.example/tenant-a",
            "https://gateway.example/tenant-b",
        ),
        (
            |cfg| cfg.provider.api_key.account = "someone-else".into(),
            "Keychain item clipt9n/tenant-a",
            "Keychain item clipt9n/someone-else",
        ),
        (
            |cfg| cfg.provider.kind = "deepseek".into(),
            "(openai)",
            "(deepseek)",
        ),
    ];
    for (change, was, now) in cases {
        let (_dir, mut app, _) = new_app();
        app.cfg.provider.kind = "openai".into();
        app.cfg.provider.base_url = "https://gateway.example/tenant-a".into();
        app.cfg.provider.api_key.source = "keychain".into();
        app.cfg.provider.api_key.service = "clipt9n".into();
        app.cfg.provider.api_key.account = "tenant-a".into();
        let mut failed = job("Hallo", false);
        failed.origin = app.current_origin();
        failed.connection = app.cfg.connection_id();
        translating(&mut app, failed, true);
        finish(&mut app, Err(provider_error(503)));
        change(&mut app.cfg);
        assert_eq!(app.current_origin(), "https://gateway.example");
        let AppState::ShowingProblem { item, .. } = &app.app_state else {
            panic!("problem view: {}", app.app_state.label());
        };
        let banner = app.problem_model(item, None).origin_change.expect("stated");
        assert!(banner.contains(was) && banner.contains(now), "{banner}");

        app.apply_problem_outcome(&ctx(), ProblemOutcome::Retry);
        let AppState::ConfirmingSize { job, retry_of, .. } = &app.app_state else {
            panic!("must ask before resending: {}", app.app_state.label());
        };
        let (a, b) = super::prompt::retry_origin_change(job, retry_of.as_deref()).unwrap();
        assert!(a.contains(was), "{a}");
        assert!(b.contains(now), "{b}");
        app.apply_size_confirm(&ctx(), SizeConfirmOutcome::Cancel);
        assert_eq!(held_kinds(&app), vec!["problem"], "nothing sent");
    }
}

#[test]
fn a_repaired_key_problem_can_be_retried_from_the_problem_view_and_held_list() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), false);
    finish(&mut app, Err(provider_error(401)));
    let model = app.held_list_model(false);
    assert!(model.items[0].can_retry && model.items[0].can_open_settings);
    let id = app.held[0].id;
    app.open_held_list(false);
    app.apply_held_list_outcome(&ctx(), HeldListOutcome::Retry(id));
    assert!(matches!(app.app_state, AppState::Translating { .. }));
}

#[test]
fn held_list_is_newest_first_and_back_returns_to_the_picker() {
    let (_dir, mut app, _) = new_app();
    for i in 0..7 {
        translating(&mut app, job(&format!("s{i}"), true), false);
        finish(&mut app, Ok(format!("r{i}")));
    }
    let model = app.held_list_model(false);
    assert_eq!(model.items.len(), 7);
    assert_eq!(model.items[0].snippet, "r6");
    assert_eq!(app.held_button_label().as_deref(), Some("Held (7)"));

    app.prompt_model.clipboard_text = "picker source".into();
    app.open_held_list(true);
    app.apply_held_list_outcome(&ctx(), HeldListOutcome::Back);
    assert!(matches!(app.app_state, AppState::Showing));
    assert_eq!(app.prompt_model.clipboard_text, "picker source");
}

// ---------------------------------------------------------------------
// B7 — copy failures land in Review
// ---------------------------------------------------------------------

#[test]
fn auto_copy_failure_lands_in_review_with_the_banner_and_copy_retries() {
    let (_dir, mut app, desktop) = new_app();
    app.cfg.history.enabled = true;
    desktop.lock().unwrap().fail_writes = true;
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(
        &app.app_state,
        AppState::ShowingResult { banner: Some(b), .. } if b == COPY_FAILED
    ));

    // Copy again, still failing: stays, banner stays.
    app.apply_result_outcome(&ctx(), ResultOutcome::Copy);
    assert!(matches!(
        &app.app_state,
        AppState::ShowingResult { banner: Some(b), .. } if b == COPY_FAILED
    ));

    desktop.lock().unwrap().fail_writes = false;
    app.apply_result_outcome(&ctx(), ResultOutcome::Copy);
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(desktop.lock().unwrap().writes, vec!["Hello".to_string()]);
    assert!(app.held.is_empty());
}

#[test]
fn hidden_copy_failure_holds_the_result() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().fail_writes = true;
    translating(&mut app, job("Hallo", false), false);
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(held_kinds(&app), vec!["result"]);
}

// ---------------------------------------------------------------------
// Completion doesn't clobber a newer copy
// ---------------------------------------------------------------------

#[test]
fn a_newer_copy_holds_the_result_instead_of_overwriting_it() {
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", false), false);
    desktop.lock().unwrap().external_copy("something newer");
    finish(&mut app, Ok("Hello".into()));
    assert_eq!(held_kinds(&app), vec!["result"]);
    assert!(desktop.lock().unwrap().writes.is_empty());

    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", false), true);
    desktop.lock().unwrap().external_copy("something newer");
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(
        &app.app_state,
        AppState::ShowingResult { banner: Some(b), .. } if b == CLIPBOARD_CHANGED
    ));
}

#[test]
fn without_a_revision_clipboard_text_is_compared_and_unreadable_holds() {
    let (_dir, mut app, desktop) = new_app();
    {
        let mut d = desktop.lock().unwrap();
        d.revision = None;
        d.text = Some("Hallo".into());
    }
    app.prompt_model.clipboard_text = "Hallo".into();
    app.source_mark = app.capture_clipboard_mark();
    assert_eq!(
        app.source_mark.print,
        Some(ClipboardPrint::Text("Hallo".into()))
    );

    let mut same = job("Hallo", false);
    same.clipboard_mark = app.source_mark.clone();
    translating(&mut app, same.clone(), false);
    finish(&mut app, Ok("Hello".into()));
    assert!(app.held.is_empty(), "unchanged text → written");

    desktop.lock().unwrap().text = None;
    translating(&mut app, same, false);
    finish(&mut app, Ok("Hello again".into()));
    assert_eq!(held_kinds(&app), vec!["result"], "unreadable → held");
}

#[test]
fn without_a_revision_an_empty_or_picture_clipboard_still_takes_the_result() {
    for before in [ClipboardPrint::Empty, ClipboardPrint::Other(7)] {
        let (_dir, mut app, desktop) = new_app();
        {
            let mut d = desktop.lock().unwrap();
            d.revision = None;
            d.text = None;
            d.non_text = Some(before.clone());
        }
        app.source_mark = app.capture_clipboard_mark();
        let mut sent = job("Hallo", false);
        sent.clipboard_mark = app.source_mark.clone();

        translating(&mut app, sent.clone(), false);
        finish(&mut app, Ok("Hello".into()));
        assert!(app.held.is_empty(), "{before:?}: nothing changed → written");
        assert_eq!(desktop.lock().unwrap().writes, vec!["Hello"]);

        // A picture copied while the request ran is newer: keep it.
        {
            let mut d = desktop.lock().unwrap();
            d.text = None;
            d.non_text = Some(ClipboardPrint::Other(8));
        }
        translating(&mut app, sent, false);
        finish(&mut app, Ok("Hello again".into()));
        assert_eq!(held_kinds(&app), vec!["result"], "{before:?}: newer copy");
        assert_eq!(desktop.lock().unwrap().writes, vec!["Hello"]);
    }
}

// ---------------------------------------------------------------------
// B6 — 401 repair
// ---------------------------------------------------------------------

#[test]
fn a_401_settles_the_job_and_open_settings_repairs_the_current_connection() {
    let (_dir, mut app, _) = new_app();
    app.cfg.provider.api_key.source = "keychain".into();
    let mut sent = job("Hallo", false);
    sent.connection = app.cfg.connection_id();
    translating(&mut app, sent, true);
    finish(&mut app, Err(provider_error(401)));
    assert!(matches!(app.app_state, AppState::ShowingProblem { .. }));
    assert!(matches!(
        app.compute_tray_status(),
        crate::tray::TrayStatus::Warn(crate::tray::WarnReason::KeychainStaleKey)
    ));

    app.apply_problem_outcome(&ctx(), ProblemOutcome::OpenSettings);
    let AppState::Settings { model } = &app.app_state else {
        panic!(
            "Open Settings must open Settings: {}",
            app.app_state.label()
        );
    };
    assert_eq!(model.tab, crate::ui::settings::SettingsTab::Provider);
    assert!(model.repair_banner.contains("rejected the API key (401)"));
    assert!(model.focus_key_field);
    assert_eq!(model.cfg.provider.base_url, app.cfg.provider.base_url);
    assert_eq!(
        held_kinds(&app),
        vec!["problem"],
        "nothing is re-sent; it stays held"
    );
}

/// Finding: a 401 from origin A, held while the app switched to B, opened
/// Settings with A's banner and the key field focused — Save then stored
/// the "replacement" for B and the next request sent A's key to B.
#[test]
fn a_held_401_from_a_previous_origin_is_labelled_history_not_a_key_prompt() {
    let (_dir, mut app, _) = new_app();
    app.cfg.provider.api_key.source = "keychain".into();
    let mut failed = job("Hallo", false);
    failed.origin = "https://old.example.com".into();
    translating(&mut app, failed, true);
    finish(&mut app, Err(provider_error(401)));
    app.apply_problem_outcome(&ctx(), ProblemOutcome::OpenSettings);
    let AppState::Settings { model } = &app.app_state else {
        panic!("Open Settings opens Settings: {}", app.app_state.label());
    };
    let now = app.current_origin();
    assert!(
        model
            .repair_banner
            .contains("This failure was from https://old.example.com"),
        "{}",
        model.repair_banner
    );
    assert!(
        model.repair_banner.contains(&now),
        "{}",
        model.repair_banner
    );
    assert!(!model.focus_key_field, "no key is asked for on A's behalf");
    assert!(!model.offer_keychain_switch);
    assert!(!model.repair_banner.contains("rejected"));
}

#[test]
fn env_key_repair_explains_the_variable_and_offers_the_keychain() {
    let (_dir, mut app, _) = new_app();
    app.cfg.provider.api_key.source = "env".into();
    let origin = app.current_origin();
    app.open_settings_for_repair(
        &ctx(),
        &ProblemCause::KeyRejected,
        &origin,
        &app.cfg.connection_id(),
    );
    let AppState::Settings { model } = &app.app_state else {
        panic!("expected Settings");
    };
    let var = &app.cfg.provider.api_key.env_var;
    assert!(model.repair_banner.contains(&format!("${var}")));
    assert!(model.offer_keychain_switch);
    assert!(!model.focus_key_field);
}

#[test]
fn after_an_inline_401_the_next_hotkey_works() {
    let (_dir, mut app, desktop) = new_app();
    let target = crate::desktop_io::DesktopTarget::for_test(41, 7);
    app.dispatch_gen = GEN;
    app.app_state = AppState::TranslatingInline {
        gen: GEN,
        job: job("Hallo", false),
        started_at: std::time::Instant::now(),
        target: target.clone(),
        visible: false,
    };
    app.handle_translation_done(
        TranslationOutcome {
            result: Err(provider_error(401)),
            gen: GEN,
            job: job("Hallo", false),
            target: Some(target),
        },
        &ctx(),
    );
    assert!(
        matches!(app.app_state, AppState::Idle),
        "settled before notifying"
    );
    let [item] = app.held.as_slice() else {
        panic!("a repair-only problem is held");
    };
    assert!(!item.can_retry(), "inline problems are repair-only");

    desktop.lock().unwrap().selection = Some("Hallo".into());
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    assert!(matches!(app.app_state, AppState::TranslatingInline { .. }));

    app.app_state = AppState::Idle;
    app.on_hotkey(&ctx(), HotkeyAction::Prompt);
    assert!(matches!(app.app_state, AppState::Showing));
    assert_eq!(app.held_button_label().as_deref(), Some("Key rejected"));
}

#[test]
fn inline_success_writes_and_pastes() {
    let (_dir, mut app, desktop) = new_app();
    let target = crate::desktop_io::DesktopTarget::for_test(41, 7);
    app.dispatch_gen = GEN;
    app.app_state = AppState::TranslatingInline {
        gen: GEN,
        job: job("Hallo", false),
        started_at: std::time::Instant::now(),
        target: target.clone(),
        visible: false,
    };
    app.handle_translation_done(
        TranslationOutcome {
            result: Ok("Inline".into()),
            gen: GEN,
            job: job("Hallo", false),
            target: Some(target),
        },
        &ctx(),
    );
    assert!(matches!(app.app_state, AppState::Idle));
    let d = desktop.lock().unwrap();
    assert_eq!(d.writes, vec!["Inline".to_string()]);
    assert_eq!(d.pastes, 1);
}

// ---------------------------------------------------------------------
// Open work is protected
// ---------------------------------------------------------------------

fn custom_size_confirm(app: &mut ClipApp) {
    app.app_state = AppState::ConfirmingSize {
        job: job("long", false),
        char_count: 4,
        preview: "long".into(),
        custom_draft: Some(crate::ui::custom_prompt::CustomPromptModel {
            instruction: "draft".into(),
            ..Default::default()
        }),
        parts: None,
        retry_of: None,
    };
}

fn still_custom_draft(app: &ClipApp) -> bool {
    matches!(
        &app.app_state,
        AppState::ConfirmingSize { custom_draft: Some(d), .. } if d.instruction == "draft"
    )
}

#[test]
fn a_custom_draft_in_size_confirm_survives_every_replacing_entry_point() {
    type Entry = fn(&mut ClipApp, &egui::Context);
    let entries: [(&str, Entry); 7] = [
        ("settings", |a, c| a.dispatch_open_settings(c)),
        ("setup", |a, c| a.dispatch_rerun_wizard(c)),
        ("glossary", |a, c| a.dispatch_edit_glossary(c)),
        ("templates", |a, c| a.dispatch_edit_templates(c)),
        ("history", |a, c| a.summon_history(c)),
        ("hide tray", |a, c| a.dispatch_hide_tray_request(c)),
        ("quit", |a, c| a.request_quit(c)),
    ];
    for (name, entry) in entries {
        let (_dir, mut app, _) = new_app();
        custom_size_confirm(&mut app);
        entry(&mut app, &ctx());
        assert!(still_custom_draft(&app), "{name} replaced a Custom draft");
    }
}

#[test]
fn open_work_blocks_but_held_work_alone_does_not() {
    // A visible Review result blocks.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", true), true);
    finish(&mut app, Ok("Hello".into()));
    app.dispatch_edit_glossary(&ctx());
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));

    // A hidden job blocks and is re-shown.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), false);
    app.dispatch_open_settings(&ctx());
    assert!(matches!(
        app.app_state,
        AppState::Translating { visible: true, .. }
    ));

    // Held work alone never blocks tray actions.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", true), false);
    finish(&mut app, Ok("Hello".into()));
    app.dispatch_edit_glossary(&ctx());
    assert!(matches!(app.app_state, AppState::ShowingGlossary { .. }));
    assert_eq!(held_kinds(&app), vec!["result"]);

    // A visible Problem is held, not lost, when replaced.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Err(provider_error(503)));
    app.summon_history(&ctx());
    assert!(matches!(app.app_state, AppState::ShowingHistory { .. }));
    assert_eq!(held_kinds(&app), vec!["problem"]);
}

/// Finding: a second tray Quit while "Quit and discard…?" was up exited
/// without the dialog's Quit being clicked.
#[test]
fn a_repeated_tray_quit_refocuses_the_question_instead_of_answering_it() {
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", true), false);
    finish(&mut app, Ok("Hello".into()));
    app.request_quit(&ctx());
    assert!(matches!(app.app_state, AppState::ConfirmingQuit { .. }));
    app.request_quit(&ctx());
    app.request_quit(&ctx());
    assert!(!app.quitting, "only the dialog's Quit discards held work");
    assert!(matches!(app.app_state, AppState::ConfirmingQuit { .. }));
    assert_eq!(app.held.len(), 1);
}

/// Finding: native close (Alt+F4 / ⌘W) on a transient window wasn't
/// intercepted, so it exited the app with a Review result only in memory.
#[test]
fn native_close_on_transient_windows_dismisses_safely_and_never_exits() {
    fn closed(app: &mut ClipApp) -> bool {
        let ctx = ctx();
        let mut input = egui::RawInput::default();
        input.viewports.insert(
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                events: vec![egui::ViewportEvent::Close],
                ..Default::default()
            },
        );
        let mut out = ctx.run_ui(input, |ui| app.render(ui));
        out.textures_delta.clear();
        out.viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|v| v.commands.contains(&egui::ViewportCommand::CancelClose))
    }

    // Review → Later: held, not lost.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", true), true);
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));
    assert!(closed(&mut app), "the close is cancelled");
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(held_kinds(&app), vec!["result"]);

    // Problem → Later.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), true);
    finish(&mut app, Err(provider_error(503)));
    assert!(closed(&mut app));
    assert_eq!(held_kinds(&app), vec!["problem"]);

    // A visible job hides and keeps running.
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", false), true);
    assert!(closed(&mut app));
    assert!(matches!(
        app.app_state,
        AppState::Translating { visible: false, .. }
    ));

    // Custom keeps the draft.
    let (_dir, mut app, _) = new_app();
    app.app_state = AppState::EnteringCustom {
        model: crate::ui::custom_prompt::CustomPromptModel {
            instruction: "draft".into(),
            ..Default::default()
        },
    };
    assert!(closed(&mut app));
    assert!(matches!(app.app_state, AppState::EnteringCustom { .. }));

    // The picker and the quit question are dismissed (Cancel).
    let (_dir, mut app, _) = new_app();
    app.app_state = AppState::Showing;
    assert!(closed(&mut app));
    assert!(matches!(app.app_state, AppState::Idle));
    let (_dir, mut app, _) = new_app();
    translating(&mut app, job("Hallo", true), false);
    finish(&mut app, Ok("Hello".into()));
    app.request_quit(&ctx());
    assert!(closed(&mut app));
    assert!(matches!(app.app_state, AppState::Idle));
    assert!(!app.quitting);
    assert_eq!(app.held.len(), 1);
}

#[test]
fn quit_with_held_work_asks_once() {
    let (_dir, mut app, _) = new_app();
    app.request_quit(&ctx());
    assert!(
        matches!(app.app_state, AppState::Idle),
        "nothing held → quits"
    );

    translating(&mut app, job("Hallo", true), false);
    finish(&mut app, Ok("Hello".into()));
    app.request_quit(&ctx());
    assert!(matches!(app.app_state, AppState::ConfirmingQuit { .. }));
    assert_eq!(app.held.len(), 1, "asking discards nothing");
}

// ---------------------------------------------------------------------
// B21 — selection capture keeps the clipboard intact
// ---------------------------------------------------------------------

fn with_clipboard(desktop: &Arc<Mutex<FakeDesktop>>, text: &str, selection: &str) {
    let mut d = desktop.lock().unwrap();
    d.text = Some(text.into());
    d.selection = Some(selection.into());
}

#[test]
fn selection_capture_restores_the_users_plain_clipboard() {
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "mine", "Hallo");

    app.on_hotkey(&ctx(), HotkeyAction::Selection);

    assert!(matches!(app.app_state, AppState::Showing));
    assert_eq!(app.prompt_model.clipboard_text, "Hallo");
    assert_eq!(app.prompt_model.notice, None);
    let d = desktop.lock().unwrap();
    assert_eq!(d.text.as_deref(), Some("mine"));
    assert_eq!(d.restores, 1);
}

#[test]
fn a_rich_clipboard_opens_an_unarmed_picker_with_the_copy_yourself_banner() {
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().plain = Some(false);
    let revision = desktop.lock().unwrap().revision;

    app.on_hotkey(&ctx(), HotkeyAction::Selection);

    assert!(matches!(app.app_state, AppState::Showing));
    assert!(
        app.prompt_model.clipboard_text.is_empty(),
        "no send is armed against the old clipboard"
    );
    let notice = app.prompt_model.notice.clone().unwrap();
    assert!(
        notice.starts_with("To keep your clipboard intact, copy the text yourself ("),
        "{notice}"
    );
    // No shortcut registered and no menu-bar icon in the harness: the
    // banner names no control that doesn't exist.
    assert!(!notice.contains("menu bar"), "{notice}");
    assert!(!notice.contains(&app.cfg.hotkey_display()), "{notice}");
    assert!(notice.contains("Use clipboard text"), "{notice}");
    assert!(app.prompt_model.clipboard_offer);
    let d = desktop.lock().unwrap();
    assert_eq!(d.revision, revision, "nothing was copied");
    assert_eq!(d.text.as_deref(), Some("mine"));

    // A later plain summon drops the banner.
    drop(d);
    app.app_state = AppState::Idle;
    app.on_hotkey(&ctx(), HotkeyAction::Prompt);
    assert_eq!(app.prompt_model.notice, None);
}

/// Round-8 finding: with only the selection shortcut registered and the
/// menu-bar icon hidden, a rich clipboard left an empty picker whose
/// banner pointed at the hidden icon, with no way to use the clipboard.
#[test]
fn the_fallback_picker_offers_use_clipboard_text_and_names_only_real_controls() {
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().plain = Some(false);
    app.selection_hotkey_id = Some(7);
    assert!(app.tray.is_none() && app.prompt_hotkey_id.is_none());
    let selection = {
        let s = &app.startup_hotkeys.selection;
        crate::config::hotkey_combo_display(&s.modifier, s.option, s.shift, &s.key)
    };

    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    let notice = app.prompt_model.notice.clone().unwrap();
    assert!(!notice.contains("menu bar"), "{notice}");
    assert!(
        notice.contains(&format!("then press {selection} again.")),
        "{notice}"
    );
    assert!(notice.contains("Use clipboard text"), "{notice}");
    assert!(app.prompt_model.clipboard_offer);
    assert_eq!(
        app.prompt_model.empty_hint.as_deref(),
        Some(format!("Copy some text, or select text and press {selection}.").as_str())
    );

    // The action is focused on summon: Enter loads the clipboard, armed
    // against the clipboard as it is now.
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![enter(true)]);
    frame(&mut app, &ctx, vec![enter(false)]);
    assert!(matches!(app.app_state, AppState::Showing));
    assert_eq!(app.prompt_model.clipboard_text, "mine");
    assert_eq!(app.prompt_model.notice, None);
    assert!(!app.prompt_model.clipboard_offer);
    assert_eq!(
        app.prompt_model.source_kind,
        crate::ui::prompt::SourceKind::Clipboard
    );
    let revision = desktop.lock().unwrap().revision;
    assert_eq!(app.source_mark.revision, revision);
    assert_eq!(desktop.lock().unwrap().text.as_deref(), Some("mine"));
}

#[test]
fn the_fallback_picker_offers_nothing_without_clipboard_text() {
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "  ", "Hallo");
    desktop.lock().unwrap().plain = Some(false);
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(!app.prompt_model.clipboard_offer);
    let notice = app.prompt_model.notice.clone().unwrap();
    assert!(!notice.contains("Use clipboard text"), "{notice}");
}

#[test]
fn a_rich_clipboard_refuses_inline_replace() {
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().plain = Some(false);

    app.on_hotkey(&ctx(), HotkeyAction::Replace);

    assert!(matches!(app.app_state, AppState::Idle));
    let d = desktop.lock().unwrap();
    assert_eq!(d.text.as_deref(), Some("mine"));
    assert_eq!(d.pastes, 0);
}

#[test]
fn a_concurrent_write_skips_restore_and_send_for_the_picker() {
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().concurrent_write = Some(Some("theirs".into()));

    app.on_hotkey(&ctx(), HotkeyAction::Selection);

    assert!(
        matches!(app.app_state, AppState::Showing),
        "the picker opens (held work stays reachable)"
    );
    assert!(
        app.prompt_model.clipboard_text.is_empty(),
        "no picker armed against their write"
    );
    assert!(app.prompt_model.notice.is_some(), "the banner says why");
    let d = desktop.lock().unwrap();
    assert_eq!(d.text.as_deref(), Some("theirs"), "their write is kept");
    assert_eq!(d.restores, 0);
}

/// Round-7 finding: with only the selection shortcut registered and the
/// tray hidden, a capture failure (nothing selected) only posted a
/// notification — the picker, and its **Held work** control, never
/// opened. Every selection-capture failure now opens the empty, unarmed
/// picker with the explanatory banner.
#[test]
fn a_failed_selection_capture_opens_the_unarmed_picker_so_held_work_is_reachable() {
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("s", true), false);
    finish(&mut app, Ok("held result".into()));
    let held = app.held_button_label().expect("work is held");
    app.tray = None;
    app.app_state = AppState::Idle;
    // Nothing selected: the copy leaves the clipboard untouched.
    {
        let mut d = desktop.lock().unwrap();
        d.text = Some("mine".into());
        d.selection = None;
    }

    app.on_hotkey(&ctx(), HotkeyAction::Selection);

    assert!(
        matches!(app.app_state, AppState::Showing),
        "{}",
        app.app_state.label()
    );
    assert!(app.prompt_model.clipboard_text.is_empty(), "unarmed");
    let notice = app.prompt_model.notice.clone().expect("explanatory banner");
    assert!(notice.contains("selected text"), "{notice}");
    assert_eq!(app.held_button_label(), Some(held), "and reachable from it");

    // Inline replace keeps notify-only: nothing opens.
    app.app_state = AppState::Idle;
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    assert!(matches!(app.app_state, AppState::Idle));
}

#[test]
fn a_concurrent_write_skips_restore_and_send_for_inline_replace() {
    // Success path: the other app wrote text.
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().concurrent_write = Some(Some("theirs".into()));
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    assert!(matches!(app.app_state, AppState::Idle), "nothing sent");
    {
        let d = desktop.lock().unwrap();
        assert_eq!(d.text.as_deref(), Some("theirs"));
        assert_eq!(d.restores, 0);
    }

    // Error path: the other app wrote something that isn't text, so the
    // read fails too — still no restore over their write.
    let (_dir, mut app, desktop) = new_app();
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().concurrent_write = Some(None);
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    assert!(matches!(app.app_state, AppState::Idle));
    let d = desktop.lock().unwrap();
    assert_eq!(d.text, None);
    assert_eq!(d.restores, 0);
}

/// Windows-shaped capture: no write-counting revision; the copy is
/// attributed by clipboard owner instead.
fn windows_like(desktop: &Arc<Mutex<FakeDesktop>>) {
    desktop.lock().unwrap().owner_attribution = true;
}

/// A failed selection capture: inline replace stays idle (notify-only);
/// the picker opens empty and unarmed, with the explanatory banner.
fn assert_capture_failed_closed(app: &ClipApp, inline: bool) {
    if inline {
        assert!(matches!(app.app_state, AppState::Idle), "inline: idle");
    } else {
        assert!(
            matches!(app.app_state, AppState::Showing),
            "picker: {}",
            app.app_state.label()
        );
        assert!(app.prompt_model.clipboard_text.is_empty(), "unarmed");
        assert!(app.prompt_model.notice.is_some(), "banner says why");
    }
}

#[test]
fn windows_attribution_skips_restore_and_send_on_a_foreign_write() {
    for inline in [false, true] {
        let (_dir, mut app, desktop) = new_app();
        windows_like(&desktop);
        with_clipboard(&desktop, "mine", "Hallo");
        desktop.lock().unwrap().concurrent_write = Some(Some("theirs".into()));
        app.on_hotkey(
            &ctx(),
            if inline {
                HotkeyAction::Replace
            } else {
                HotkeyAction::Selection
            },
        );
        assert_capture_failed_closed(&app, inline);
        let d = desktop.lock().unwrap();
        assert_eq!(d.text.as_deref(), Some("theirs"), "their write is kept");
        assert_eq!(d.restores, 0);
        assert_eq!(d.pastes, 0);
    }
}

#[test]
fn windows_attribution_fails_closed_when_the_owner_is_unknown() {
    let (_dir, mut app, desktop) = new_app();
    windows_like(&desktop);
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().foreground_pid = None;
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(desktop.lock().unwrap().restores, 0);
}

#[test]
fn windows_attribution_accepts_a_copy_by_the_web_view_in_the_window() {
    let (_dir, mut app, desktop) = new_app();
    windows_like(&desktop);
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().web_view_pid = Some(77);
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(matches!(app.app_state, AppState::Showing));
    assert_eq!(app.prompt_model.clipboard_text, "Hallo");
    let d = desktop.lock().unwrap();
    assert_eq!(d.text.as_deref(), Some("mine"), "put back");
}

/// Finding: the text was read, *then* the owner checked. A foreign write
/// during the copy delay was read; the intended app's late copy landed
/// before the owner check, so ownership looked right and the foreign
/// text was sent (and inline-pasted).
#[test]
fn windows_attribution_ties_the_sent_text_to_its_owner_in_one_snapshot() {
    for inline in [false, true] {
        let (_dir, mut app, desktop) = new_app();
        windows_like(&desktop);
        with_clipboard(&desktop, "mine", "Hallo");
        {
            let mut d = desktop.lock().unwrap();
            d.late_selection = true;
            d.concurrent_write = Some(Some("theirs".into()));
        }
        app.on_hotkey(
            &ctx(),
            if inline {
                HotkeyAction::Replace
            } else {
                HotkeyAction::Selection
            },
        );
        assert_capture_failed_closed(&app, inline);
        assert_ne!(app.prompt_model.clipboard_text, "theirs", "never sent");
        let d = desktop.lock().unwrap();
        assert_eq!(d.restores, 0, "no restore over a write we can't attribute");
        assert_eq!(d.pastes, 0);
    }
}

#[test]
fn windows_attribution_fails_closed_on_an_inconsistent_read() {
    let (_dir, mut app, desktop) = new_app();
    windows_like(&desktop);
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().torn_read = true;
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert_capture_failed_closed(&app, false);
    assert_eq!(desktop.lock().unwrap().restores, 0);
}

/// Finding: a delayed-rendered copy advances the sequence number while it
/// is read; that was taken for a foreign write and the previous clipboard
/// was lost. The platform reports the revision after rendering (under the
/// clipboard lock, same owner), so the copied-from app's own copy is sent
/// and the user's clipboard restored.
#[test]
fn windows_attribution_accepts_a_delayed_rendered_copy_and_restores() {
    let (_dir, mut app, desktop) = new_app();
    windows_like(&desktop);
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().delayed_render = true;
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(
        matches!(app.app_state, AppState::Showing),
        "{}",
        app.app_state.label()
    );
    assert_eq!(app.prompt_model.clipboard_text, "Hallo");
    let d = desktop.lock().unwrap();
    assert_eq!(
        d.text.as_deref(),
        Some("mine"),
        "the previous clipboard is back"
    );
    assert_eq!(d.restores, 1);
}

/// Review round 6: the clipboard *before* the copy held delayed-rendered
/// text; snapshotting it rendered it and advanced the sequence number,
/// which the initial check took for a concurrent write and aborted. The
/// baseline is read as one locked snapshot with its post-render revision.
#[test]
fn windows_attribution_accepts_a_delayed_rendered_original_clipboard() {
    let (_dir, mut app, desktop) = new_app();
    windows_like(&desktop);
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().initial_delayed_render = true;
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(
        matches!(app.app_state, AppState::Showing),
        "{}",
        app.app_state.label()
    );
    assert_eq!(app.prompt_model.clipboard_text, "Hallo");
    let d = desktop.lock().unwrap();
    assert_eq!(d.text.as_deref(), Some("mine"), "the original is back");
    assert_eq!(d.restores, 1);
}

/// The baseline's format check still refuses rich clipboards.
#[test]
fn windows_attribution_refuses_a_rich_original_clipboard_from_the_baseline() {
    let (_dir, mut app, desktop) = new_app();
    windows_like(&desktop);
    with_clipboard(&desktop, "mine", "Hallo");
    desktop.lock().unwrap().plain = Some(false);
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(
        app.prompt_model.notice.is_some(),
        "the keep-clipboard notice"
    );
    assert!(
        app.prompt_model.clipboard_text.is_empty(),
        "nothing captured"
    );
    let d = desktop.lock().unwrap();
    assert_eq!(d.text.as_deref(), Some("mine"), "untouched");
    assert_eq!(d.restores, 0);
}

#[test]
fn windows_attribution_accepts_the_foreground_apps_copy() {
    let (_dir, mut app, desktop) = new_app();
    windows_like(&desktop);
    with_clipboard(&desktop, "mine", "Hallo");
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(matches!(app.app_state, AppState::Showing));
    assert_eq!(app.prompt_model.clipboard_text, "Hallo");
    let d = desktop.lock().unwrap();
    assert_eq!(d.text.as_deref(), Some("mine"));
    assert_eq!(d.restores, 1);
}

// ---------------------------------------------------------------------
// B14 — one command per key press (events go through the raw-input
// hook body, then a real UI pass)
// ---------------------------------------------------------------------

pub(super) fn key_event(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

pub(super) fn enter(pressed: bool) -> egui::Event {
    key_event(egui::Key::Enter, pressed, egui::Modifiers::NONE)
}

/// A last request that stays inside the cooldown however long the frames
/// of the test take: a time ahead of now has zero elapsed.
pub(super) fn just_now() -> std::time::Instant {
    std::time::Instant::now() + std::time::Duration::from_secs(600)
}

/// One frame: `raw_input_hook`'s body, then the UI pass.
pub(super) fn frame(app: &mut ClipApp, ctx: &egui::Context, events: Vec<egui::Event>) {
    let mut input = egui::RawInput {
        events,
        ..Default::default()
    };
    app.preprocess_input(&mut input);
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
}

/// One frame, returning the AccessKit label of the focused widget.
pub(super) fn frame_focus(
    app: &mut ClipApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
) -> Option<String> {
    ctx.enable_accesskit();
    let mut input = egui::RawInput {
        events,
        ..Default::default()
    };
    app.preprocess_input(&mut input);
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
    let update = output.platform_output.accesskit_update?;
    update
        .nodes
        .iter()
        .find(|(id, _)| *id == update.focus)
        .and_then(|(_, node)| node.label().map(str::to_owned))
}

/// Tab (one press per frame) until the control labelled `label` has focus.
pub(super) fn tab_to(app: &mut ClipApp, ctx: &egui::Context, label: &str) {
    let tab = |pressed| key_event(egui::Key::Tab, pressed, egui::Modifiers::NONE);
    for _ in 0..30 {
        if frame_focus(app, ctx, vec![tab(true), tab(false)]).as_deref() == Some(label) {
            return;
        }
    }
    panic!("never focused {label}");
}

/// A Review result on screen for `Hello` (source `Hallo`).
pub(super) fn review_app() -> (
    tempfile::TempDir,
    ClipApp,
    Arc<Mutex<FakeDesktop>>,
    egui::Context,
) {
    let (dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", true), true);
    finish(&mut app, Ok("Hello".into()));
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    (dir, app, desktop, ctx)
}

#[test]
fn enter_on_a_focused_source_disclosure_opens_it_without_copying() {
    let (_dir, mut app, desktop, ctx) = review_app();
    tab_to(&mut app, &ctx, "Source");
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(
        matches!(app.app_state, AppState::ShowingResult { .. }),
        "Review stays: {}",
        app.app_state.label()
    );
    assert!(desktop.lock().unwrap().writes.is_empty(), "nothing copied");

    // With nothing focused, Enter is still Copy.
    ctx.memory_mut(|m| m.stop_text_input());
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert_eq!(desktop.lock().unwrap().writes, ["Hello"]);
}

#[test]
fn enter_on_a_focused_cancel_in_size_confirm_cancels_instead_of_sending() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("x".repeat(app.cfg.ui.confirm_size_threshold + 10));
    let ctx = ctx();
    app.show_window(&ctx);
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(matches!(app.app_state, AppState::ConfirmingSize { .. }));
    tab_to(&mut app, &ctx, "Cancel");
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(
        !matches!(app.app_state, AppState::Translating { .. }),
        "the focused Cancel owns Enter: {}",
        app.app_state.label()
    );
}

#[test]
fn enter_on_a_focused_cancel_in_the_hide_icon_modal_cancels() {
    let (_dir, mut app, _) = new_app();
    let visible = app.state.tray.visible;
    app.app_state = AppState::ConfirmingTrayHide {
        model: crate::ui::tray_modal::TrayHideModel {
            hotkey_display: Some("⌘⇧T".into()),
        },
    };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    tab_to(&mut app, &ctx, "Cancel");
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(app.state.tray.visible, visible, "the icon wasn't hidden");
}

/// Review round 6: with no picker shortcut registered, hiding the icon
/// stranded held work and the dialog still promised the shortcut.
#[test]
fn hiding_the_icon_is_refused_without_a_registered_picker_shortcut() {
    let (_dir, mut app, _) = new_app();
    assert!(app.prompt_hotkey_id.is_none() && app.selection_hotkey_id.is_none());
    let visible = app.state.tray.visible;
    let ctx = ctx();
    app.dispatch_hide_tray_request(&ctx);
    let AppState::ConfirmingTrayHide { model } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    assert_eq!(model.hotkey_display, None, "no shortcut is promised");
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(
        matches!(app.app_state, AppState::ConfirmingTrayHide { .. }),
        "Enter cannot hide: {}",
        app.app_state.label()
    );
    assert_eq!(app.state.tray.visible, visible);
}

/// The dialog names the shortcut that registered at launch, not an edit
/// saved since (which needs a restart).
#[test]
fn the_hide_dialog_names_the_registered_shortcut() {
    let (_dir, mut app, _) = new_app();
    app.prompt_hotkey_id = Some(1);
    app.startup_hotkeys.key = "K".into();
    app.cfg.hotkey.key = "J".into();
    let ctx = ctx();
    app.dispatch_hide_tray_request(&ctx);
    let AppState::ConfirmingTrayHide { model } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    let registered = crate::config::hotkey_combo_display("cmd", true, false, "K");
    assert_eq!(model.hotkey_display, Some(registered));

    app.prompt_hotkey_id = None;
    app.selection_hotkey_id = Some(2);
    app.dispatch_hide_tray_request(&ctx);
    let AppState::ConfirmingTrayHide { model } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    let shown = model.hotkey_display.clone().unwrap();
    assert!(shown.contains("(selected text)"), "{shown}");
}

#[test]
fn holding_space_on_discard_removes_only_that_held_card() {
    let (_dir, mut app, _) = new_app();
    for i in 0..3 {
        translating(&mut app, job(&format!("s{i}"), true), false);
        finish(&mut app, Ok(format!("r{i}")));
    }
    app.open_held_list(false);
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    tab_to(&mut app, &ctx, "Discard");
    let space = |pressed| key_event(egui::Key::Space, pressed, egui::Modifiers::NONE);
    frame(&mut app, &ctx, vec![space(true)]);
    assert_eq!(app.held.len(), 2, "the focused card was discarded");
    // Native auto-repeat while Space stays down.
    for _ in 0..4 {
        frame(&mut app, &ctx, vec![space(true)]);
    }
    assert_eq!(
        app.held.len(),
        2,
        "a held Space must not reach the next card"
    );
    let left: Vec<_> = app
        .held
        .iter()
        .map(|h| match &h.kind {
            HeldKind::Result { text, .. } => text.clone(),
            HeldKind::Problem { .. } | HeldKind::Original => String::new(),
        })
        .collect();
    assert_eq!(left, ["r0", "r1"], "the newest card (shown first) went");
}

/// Finding: Space held on "Delete A" deleted A, then — the next row
/// inheriting the focused widget id — B on the first native repeat.
#[test]
fn holding_space_on_a_glossary_trash_button_deletes_only_that_row() {
    let (_dir, mut app, _) = new_app();
    let mut model = app.build_glossary_model();
    for term in ["A", "B", "C"] {
        model.entries.push(crate::glossary::GlossaryEntry {
            source: term.into(),
            target: term.to_lowercase(),
            languages: vec!["*".into()],
            note: None,
        });
    }
    app.app_state = AppState::ShowingGlossary { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    tab_to(&mut app, &ctx, "Delete A");
    let space = |pressed| key_event(egui::Key::Space, pressed, egui::Modifiers::NONE);
    frame(&mut app, &ctx, vec![space(true)]);
    // Native auto-repeat: presses without a release.
    for _ in 0..4 {
        frame(&mut app, &ctx, vec![space(true)]);
    }
    frame(&mut app, &ctx, vec![space(false)]);
    let AppState::ShowingGlossary { model } = &app.app_state else {
        panic!("glossary closed: {}", app.app_state.label());
    };
    let left: Vec<_> = model.entries.iter().map(|e| e.source.as_str()).collect();
    assert_eq!(left, ["B", "C"], "only the focused row went");
}

/// One frame in which the native close button (⌘W / title bar) is hit.
pub(super) fn native_close(app: &mut ClipApp, ctx: &egui::Context) {
    let mut input = egui::RawInput::default();
    input.viewports.insert(
        egui::ViewportId::ROOT,
        egui::ViewportInfo {
            events: vec![egui::ViewportEvent::Close],
            ..Default::default()
        },
    );
    app.preprocess_input(&mut input);
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
}

#[test]
fn a_second_native_close_never_discards_a_dirty_editor() {
    // Glossary.
    let (_dir, mut app, _) = new_app();
    let mut model = app.build_glossary_model();
    model.entries.push(crate::glossary::GlossaryEntry {
        source: "unsaved".into(),
        target: "work".into(),
        languages: vec!["*".into()],
        note: None,
    });
    app.app_state = AppState::ShowingGlossary { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    native_close(&mut app, &ctx);
    native_close(&mut app, &ctx);
    let AppState::ShowingGlossary { model } = &app.app_state else {
        panic!("glossary edits discarded: {}", app.app_state.label());
    };
    assert!(model.dirty() && model.confirm_discard, "still asking");

    // Templates.
    let (_dir, mut app, _) = new_app();
    let mut model = Box::new(app.build_templates_model());
    model.slots[0].source.push_str("\nunsaved");
    app.app_state = AppState::ShowingTemplates { model };
    let ctx = super::flow_tests::ctx();
    frame(&mut app, &ctx, vec![]);
    native_close(&mut app, &ctx);
    native_close(&mut app, &ctx);
    let AppState::ShowingTemplates { model } = &app.app_state else {
        panic!("template edits discarded: {}", app.app_state.label());
    };
    assert!(model.dirty() && model.confirm_discard, "still asking");
}

#[test]
fn a_held_enter_cannot_cascade_picker_to_size_confirm_to_review_copy() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("x".repeat(app.cfg.ui.confirm_size_threshold + 10));
    let ctx = ctx();
    app.show_window(&ctx);
    frame(&mut app, &ctx, vec![]); // initial focus lands on the slot row

    frame(&mut app, &ctx, vec![enter(true)]);
    assert!(
        matches!(app.app_state, AppState::ConfirmingSize { .. }),
        "Enter picked: {}",
        app.app_state.label()
    );

    // Native auto-repeat while the key stays down.
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![enter(true)]);
    }
    assert!(
        matches!(app.app_state, AppState::ConfirmingSize { .. }),
        "a held Enter must not confirm the size dialog: {}",
        app.app_state.label()
    );

    // Still held when a review result arrives.
    translating(&mut app, job("Hallo", true), true);
    app.handle_translation_done(
        TranslationOutcome {
            result: Ok("Hello".into()),
            gen: GEN,
            job: job("Hallo", true),
            target: None,
        },
        &ctx,
    );
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));
    frame(&mut app, &ctx, vec![enter(true)]);
    assert!(matches!(app.app_state, AppState::ShowingResult { .. }));
    assert!(
        desktop.lock().unwrap().writes.is_empty(),
        "no copy from a held key"
    );

    // A fresh press after the release acts.
    frame(&mut app, &ctx, vec![enter(false)]);
    frame(&mut app, &ctx, vec![enter(true)]);
    assert_eq!(desktop.lock().unwrap().writes, ["Hello"]);
}

fn history_app() -> (
    tempfile::TempDir,
    ClipApp,
    Arc<Mutex<FakeDesktop>>,
    egui::Context,
) {
    let (dir, mut app, desktop) = new_app();
    let entry = |id: i64| crate::history::store::HistoryEntry {
        id,
        created_at: 1_700_000_000,
        action: "translate".into(),
        source_lang: Some("de".into()),
        target_lang: Some("en".into()),
        char_count: 5,
        source: Some(zeroize::Zeroizing::new(format!("source-{id}"))),
        result: Some(zeroize::Zeroizing::new(format!("result-{id}"))),
    };
    app.app_state = AppState::ShowingHistory {
        model: crate::ui::history::HistoryModel {
            entries: vec![entry(1), entry(2)],
            ..Default::default()
        },
    };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]); // records where focus sits
    (dir, app, desktop, ctx)
}

fn history_model(app: &ClipApp) -> &crate::ui::history::HistoryModel {
    match &app.app_state {
        AppState::ShowingHistory { model } => model,
        other => panic!("history closed: {}", other.label()),
    }
}

#[test]
fn an_ime_commit_with_enter_in_one_batch_never_copies_from_history() {
    for commit_first in [true, false] {
        let (_dir, mut app, desktop, ctx) = history_app();
        let commit = egui::Event::Ime(egui::ImeEvent::Commit("日本".into()));
        let batch = if commit_first {
            vec![commit, enter(true)]
        } else {
            vec![enter(true), commit]
        };
        frame(&mut app, &ctx, batch);
        history_model(&app);
        // The candidate's Enter, repeating in the next frame, can't copy.
        frame(&mut app, &ctx, vec![enter(true)]);
        history_model(&app);
        assert!(desktop.lock().unwrap().writes.is_empty(), "{commit_first}");
    }
}

/// Finding: a composition cancelled without a commit (Windows sends
/// `Ime::Disabled`, which egui-winit drops) left the preedit latch on, so
/// Enter and arrows stayed swallowed after leaving the field — even in
/// the next picker.
#[test]
fn a_cancelled_ime_composition_releases_enter_when_focus_leaves_the_field() {
    let (_dir, mut app, _desktop, ctx) = history_app();
    if let AppState::ShowingHistory { model } = &mut app.app_state {
        model.focus_search = true;
    }
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    let preedit = egui::Event::Ime(egui::ImeEvent::Preedit {
        text: "にほ".into(),
        active_range_chars: None,
    });
    frame(&mut app, &ctx, vec![preedit.clone()]);
    assert!(
        app.key_arming.ime_preedit(),
        "composing in the search field"
    );
    // Cancelled: no commit, no empty preedit. Focus moves off the field.
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    frame(&mut app, &ctx, vec![]);
    assert!(
        !app.key_arming.ime_preedit(),
        "the latch went with the field"
    );

    // Composing, then Esc out of the field and the window (History
    // closes): nothing stays latched for the next view.
    if let AppState::ShowingHistory { model } = &mut app.app_state {
        model.focus_search = true;
    }
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![preedit]);
    assert!(app.key_arming.ime_preedit());
    for _ in 0..3 {
        frame(
            &mut app,
            &ctx,
            vec![
                key_event(egui::Key::Escape, true, egui::Modifiers::NONE),
                key_event(egui::Key::Escape, false, egui::Modifiers::NONE),
            ],
        );
    }
    assert!(!matches!(app.app_state, AppState::ShowingHistory { .. }));
    assert!(!app.key_arming.ime_preedit(), "reset with the view");
}

#[test]
fn tab_and_enter_in_one_batch_drop_the_enter() {
    let (_dir, mut app, desktop, ctx) = history_app();
    frame(
        &mut app,
        &ctx,
        vec![
            key_event(egui::Key::Tab, true, egui::Modifiers::NONE),
            enter(true),
        ],
    );
    frame(&mut app, &ctx, vec![enter(true)]); // held → repeat
    history_model(&app);
    assert!(desktop.lock().unwrap().writes.is_empty());
}

#[test]
fn history_keys_copy_by_id_and_failures_stay_open() {
    let (_dir, mut app, desktop, ctx) = history_app();
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::ArrowDown, true, egui::Modifiers::NONE)],
    );
    assert_eq!(history_model(&app).selected_id, Some(2));

    // ⇧↵ copies the source and says so; the window stays.
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Enter, true, egui::Modifiers::SHIFT)],
    );
    assert_eq!(desktop.lock().unwrap().writes, ["source-2"]);
    assert_eq!(
        history_model(&app).status,
        Some(crate::ui::history::HistoryStatus::Info(
            "Source copied".into()
        ))
    );

    // A failed result copy keeps the window and the selection.
    frame(&mut app, &ctx, vec![enter(false)]);
    desktop.lock().unwrap().fail_writes = true;
    frame(&mut app, &ctx, vec![enter(true)]);
    let model = history_model(&app);
    assert_eq!(model.selected_id, Some(2));
    assert!(matches!(
        &model.status,
        Some(crate::ui::history::HistoryStatus::Error(e)) if e.starts_with("Couldn't copy")
    ));

    // A successful result copy closes.
    frame(&mut app, &ctx, vec![enter(false)]);
    desktop.lock().unwrap().fail_writes = false;
    frame(&mut app, &ctx, vec![enter(true)]);
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(desktop.lock().unwrap().writes, ["source-2", "result-2"]);
}

#[test]
fn enter_in_the_same_batch_as_the_last_search_character_copies_the_new_match() {
    let (_dir, mut app, desktop, ctx) = history_app();
    if let AppState::ShowingHistory { model } = &mut app.app_state {
        model.focus_search = true;
    }
    frame(&mut app, &ctx, vec![]); // search gains focus
    frame(&mut app, &ctx, vec![]); // the router sees it
    assert_eq!(history_model(&app).selected_id, Some(1));
    // "2" narrows the list to entry 2; Enter arrives in the same batch.
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::Text("2".into()), enter(true), enter(false)],
    );
    assert_eq!(desktop.lock().unwrap().writes, ["result-2"]);
    assert!(matches!(app.app_state, AppState::Idle));
}

#[test]
fn queued_commands_are_dropped_when_the_view_changes() {
    let (_dir, mut app, desktop, ctx) = history_app();
    let mut input = egui::RawInput {
        events: vec![enter(true)],
        ..Default::default()
    };
    app.preprocess_input(&mut input);
    // Something else (a hotkey, the tray) replaced the view before the
    // pass ran.
    app.app_state = AppState::Idle;
    app.show_window(&ctx);
    let mut output = ctx.run_ui(input, |ui| app.render(ui));
    output.textures_delta.clear();
    assert!(desktop.lock().unwrap().writes.is_empty());
    assert!(app.pending_commands.is_empty());
}

// ---------------------------------------------------------------------
// Tray mirrors (plan §5)
// ---------------------------------------------------------------------

#[test]
fn tray_mirrors_a_running_job_with_show_and_cancel() {
    let (_dir, mut app, _) = new_app();
    assert_eq!(
        app.compute_tray_activity(),
        crate::tray::TrayActivity::default()
    );
    translating(&mut app, job("Hallo", true), false);
    assert!(app.compute_tray_activity().translating);

    app.dispatch_show_job(&ctx());
    assert!(matches!(
        app.app_state,
        AppState::Translating { visible: true, .. }
    ));

    app.dispatch_cancel_job(&ctx());
    assert!(matches!(app.app_state, AppState::Idle));
    assert!(!app.compute_tray_activity().translating);
}

#[test]
fn tray_held_work_item_opens_the_held_list() {
    let (_dir, mut app, _) = new_app();
    // Nothing held: the item is absent and the dispatch is a no-op.
    app.dispatch_open_held(&ctx());
    assert!(matches!(app.app_state, AppState::Idle));

    translating(&mut app, job("Hallo", true), false);
    finish(&mut app, Ok("Hello".into()));
    assert_eq!(app.compute_tray_activity().held, 1);

    app.dispatch_open_held(&ctx());
    assert!(matches!(
        app.app_state,
        AppState::ShowingHeld {
            from_picker: false,
            ..
        }
    ));
}

// ---------------------------------------------------------------------
// History — undoable single-entry delete (plan §4.6)
// ---------------------------------------------------------------------

/// History open over an in-memory store with entries "e1" (oldest) …
/// "e3" (newest); the store handle is returned for checks.
fn store_history_app() -> (
    tempfile::TempDir,
    ClipApp,
    Arc<crate::history::store::History>,
    egui::Context,
) {
    let (dir, mut app, _) = new_app();
    let store = Arc::new(
        crate::history::store::History::in_memory(zeroize::Zeroizing::new([7u8; 32])).unwrap(),
    );
    for i in 1..=3 {
        store
            .insert(crate::history::store::NewEntry {
                created_at: 1_700_000_000 + i,
                action: "translate".into(),
                source_lang: Some("de".into()),
                target_lang: Some("en".into()),
                char_count: 2,
                source: Some(format!("e{i}")),
                result: Some(format!("r{i}")),
            })
            .unwrap();
    }
    app.history = Some(Arc::clone(&store));
    app.cfg.history.enabled = true;
    let ctx = ctx();
    app.summon_history(&ctx);
    frame(&mut app, &ctx, vec![]);
    (dir, app, store, ctx)
}

fn stored(store: &crate::history::store::History) -> Vec<String> {
    store
        .query(&crate::history::store::QueryFilter::default(), 100)
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.source.unwrap().to_string())
        .collect()
}

fn shown(app: &ClipApp) -> Vec<String> {
    history_model(app)
        .entries
        .iter()
        .map(|e| e.source.as_ref().unwrap().to_string())
        .collect()
}

/// Delete the selected entry the way the Delete button does.
fn delete_selected(app: &mut ClipApp) {
    let AppState::ShowingHistory { mut model } =
        std::mem::replace(&mut app.app_state, AppState::Idle)
    else {
        panic!("history closed: {}", app.app_state.label());
    };
    let id = model.selected_id.expect("a selection");
    app.stage_history_delete(&mut model, id, std::time::Instant::now());
    app.app_state = AppState::ShowingHistory { model };
}

fn expire_toast(app: &mut ClipApp) {
    app.history_pending_delete.as_mut().unwrap().deadline =
        std::time::Instant::now() - std::time::Duration::from_millis(1);
}

#[test]
fn a_deleted_entry_disappears_at_once_and_undo_brings_it_back() {
    let (_dir, mut app, store, ctx) = store_history_app();
    assert_eq!(shown(&app), ["e3", "e2", "e1"]);
    delete_selected(&mut app); // e3, the first row
    frame(&mut app, &ctx, vec![]);
    assert_eq!(shown(&app), ["e2", "e1"], "gone from the list");
    assert_eq!(stored(&store).len(), 3, "not yet from the store");
    let model = history_model(&app);
    assert!(model.undo_available, "the toast offers Undo");
    let e2 = model.entries[0].id;
    assert_eq!(model.selected_id, Some(e2), "the next row is selected");

    // ⌘Z (search not focused) undoes.
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Z, true, egui::Modifiers::COMMAND)],
    );
    assert_eq!(shown(&app), ["e3", "e2", "e1"]);
    assert!(!history_model(&app).undo_available);
    assert!(app.history_pending_delete.is_none());
    assert_eq!(stored(&store).len(), 3);
}

#[test]
fn a_pending_delete_commits_when_the_toast_expires() {
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(stored(&store).len(), 3);
    expire_toast(&mut app);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(stored(&store), ["e2", "e1"]);
    assert!(!history_model(&app).undo_available, "the toast is gone");
}

/// Finding: when the store refused the delete as the toast expired, the
/// row stayed hidden for the session though it was still stored.
#[test]
fn a_failed_delete_puts_the_row_back_with_the_error() {
    // The toast expires while History is open (committed from `logic`'s
    // settle, as in production, then the viewer's pass).
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app); // e3
    frame(&mut app, &ctx, vec![]);
    store.fail_writes_for_test();
    expire_toast(&mut app);
    app.settle_history_delete(std::time::Instant::now());
    frame(&mut app, &ctx, vec![]);
    assert_eq!(stored(&store).len(), 3, "still stored");
    assert_eq!(shown(&app), ["e3", "e2", "e1"], "so it's shown again");
    let model = history_model(&app);
    assert!(
        matches!(&model.status, Some(crate::ui::history::HistoryStatus::Error(m)) if m.contains("Couldn't delete")),
        "{:?}",
        model.status
    );
    assert!(!model.undo_available);

    // A batch of two fails as one: both rows come back.
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app); // e3
    frame(&mut app, &ctx, vec![]);
    delete_selected(&mut app); // e2 joins the batch
    frame(&mut app, &ctx, vec![]);
    store.fail_writes_for_test();
    expire_toast(&mut app);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(shown(&app), ["e3", "e2", "e1"], "both back");
    assert!(!history_model(&app).undo_available);

    // History closed first: nothing lingers for the next session.
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app);
    frame(&mut app, &ctx, vec![]);
    store.fail_writes_for_test();
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Escape, true, egui::Modifiers::NONE)],
    );
    assert!(matches!(app.app_state, AppState::Idle));
    assert!(app.history_failed_delete.is_none());
    app.summon_history(&ctx);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(shown(&app), ["e3", "e2", "e1"]);
}

/// Round-5 finding: a double-click on Delete committed the first entry
/// (unrecoverably) and staged the next. Deletes while the toast is up
/// join one batch; Undo restores all of it.
#[test]
fn a_second_delete_joins_the_batch_and_undo_restores_both() {
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app); // e3
    frame(&mut app, &ctx, vec![]);
    delete_selected(&mut app); // e2
    frame(&mut app, &ctx, vec![]);
    assert_eq!(stored(&store).len(), 3, "nothing final yet");
    assert_eq!(shown(&app), ["e1"]);
    let model = history_model(&app);
    assert_eq!(model.deleted_count, 2);
    assert_eq!(
        crate::ui::history::undo_toast(model.deleted_count),
        "2 entries deleted ·"
    );
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Z, true, egui::Modifiers::COMMAND)],
    );
    assert_eq!(shown(&app), ["e3", "e2", "e1"], "both restored, in place");
    assert!(app.history_pending_delete.is_none());
    assert_eq!(
        history_model(&app).selected_id,
        Some(history_model(&app).entries[0].id),
        "the first one deleted is selected"
    );

    // The batch commits as one when its toast expires.
    delete_selected(&mut app);
    delete_selected(&mut app);
    frame(&mut app, &ctx, vec![]);
    expire_toast(&mut app);
    frame(&mut app, &ctx, vec![]);
    assert_eq!(stored(&store), ["e1"]);
    // A delete after the toast expired starts a new batch.
    delete_selected(&mut app);
    assert_eq!(history_model(&app).deleted_count, 1);
}

/// Round-8 finding: a double-click on Delete staged two rows (the second
/// click hit the row that moved under it). A second activation within the
/// double-click interval is the same gesture: exactly one row goes.
/// Two deliberate clicks further apart still delete two, both undoable.
#[test]
fn double_clicking_delete_stages_one_row_and_deliberate_clicks_stage_two() {
    let (_dir, mut app, store, ctx) = store_history_app();
    ctx.enable_accesskit();
    let frame_at = |app: &mut ClipApp, time: f64, events: Vec<egui::Event>| {
        let mut input = egui::RawInput {
            time: Some(time),
            events,
            ..Default::default()
        };
        app.preprocess_input(&mut input);
        let mut output = ctx.run_ui(input, |ui| app.render(ui));
        output.textures_delta.clear();
        output
    };
    let output = frame_at(&mut app, 10.0, vec![]);
    let update = output.platform_output.accesskit_update.unwrap();
    let (_, node) = update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Delete"))
        .expect("a Delete button");
    let b = node.bounds().unwrap();
    let ppp = ctx.pixels_per_point();
    let pos = egui::pos2(
        ((b.x0 + b.x1) / 2.0) as f32 / ppp,
        ((b.y0 + b.y1) / 2.0) as f32 / ppp,
    );
    let click = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let click_at = |app: &mut ClipApp, t: f64| {
        frame_at(app, t, vec![egui::Event::PointerMoved(pos), click(true)]);
        frame_at(app, t + 0.03, vec![click(false)]);
    };

    // A double-click: 120 ms between the clicks.
    click_at(&mut app, 11.0);
    click_at(&mut app, 11.12);
    frame_at(&mut app, 11.2, vec![]);
    assert_eq!(shown(&app), ["e2", "e1"], "a double-click deletes one row");
    assert_eq!(history_model(&app).deleted_count, 1);

    // Two deliberate clicks, well apart: the second deletes the next row.
    click_at(&mut app, 12.0);
    frame_at(&mut app, 12.1, vec![]);
    assert_eq!(shown(&app), ["e1"], "a deliberate second click deletes");
    assert_eq!(history_model(&app).deleted_count, 2);
    assert_eq!(stored(&store).len(), 3, "neither is final");
    frame_at(
        &mut app,
        12.5,
        vec![key_event(egui::Key::Z, true, egui::Modifiers::COMMAND)],
    );
    assert_eq!(shown(&app), ["e3", "e2", "e1"], "both undoable");
}

#[test]
fn closing_history_commits_the_pending_delete() {
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app);
    frame(&mut app, &ctx, vec![]);
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Escape, true, egui::Modifiers::NONE)],
    );
    assert!(matches!(app.app_state, AppState::Idle));
    assert_eq!(stored(&store), ["e2", "e1"]);
}

#[test]
fn quitting_commits_the_pending_delete_including_quit_and_discard() {
    // Plain quit.
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app);
    app.request_quit(&ctx);
    assert_eq!(stored(&store), ["e2", "e1"]);

    // With held work: "Quit and discard…?" then Quit.
    let (_dir, mut app, store, ctx) = store_history_app();
    app.held.push(super::held::HeldWork {
        id: 99,
        job: job("Hallo", true),
        kind: HeldKind::result("Hello".into(), None),
    });
    delete_selected(&mut app);
    app.request_quit(&ctx);
    assert!(matches!(app.app_state, AppState::ConfirmingQuit { .. }));
    app.quit_now(&ctx); // the confirmation's Quit button
    assert_eq!(stored(&store), ["e2", "e1"]);
}

#[test]
fn blur_during_the_toast_keeps_history_and_the_undo() {
    let (_dir, mut app, store, ctx) = store_history_app();
    delete_selected(&mut app);
    frame(&mut app, &ctx, vec![]);
    blur(&mut app);
    frame(&mut app, &ctx, vec![]);
    assert!(history_model(&app).undo_available, "toast still up");
    assert_eq!(stored(&store).len(), 3, "nothing committed by the blur");
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Z, true, egui::Modifiers::COMMAND)],
    );
    assert_eq!(
        shown(&app),
        ["e3", "e2", "e1"],
        "still undoable after the blur"
    );
}

#[test]
fn cmd_z_in_the_search_field_is_text_undo_not_entry_undo() {
    let (_dir, mut app, _store, ctx) = store_history_app();
    delete_selected(&mut app);
    if let AppState::ShowingHistory { model } = &mut app.app_state {
        model.focus_search = true;
    }
    frame(&mut app, &ctx, vec![]);
    frame(&mut app, &ctx, vec![]);
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Z, true, egui::Modifiers::COMMAND)],
    );
    assert_eq!(shown(&app), ["e2", "e1"]);
    assert!(app.history_pending_delete.is_some());
}

// ---------------------------------------------------------------------
// Round 3 — every activation goes through `execute`; modals own the
// keyboard; Shift travels with the activating event
// ---------------------------------------------------------------------

/// One frame with `modifiers` held throughout (egui's
/// `InputState::modifiers`), released in a following empty frame.
fn frame_mods(
    app: &mut ClipApp,
    ctx: &egui::Context,
    mut events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) {
    events.insert(0, egui::Event::ModifiersChanged(modifiers));
    frame(app, ctx, events);
    frame(
        app,
        ctx,
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
}

fn cmd_s() -> Vec<egui::Event> {
    vec![
        key_event(egui::Key::S, true, egui::Modifiers::COMMAND),
        key_event(egui::Key::S, false, egui::Modifiers::COMMAND),
    ]
}

fn glossary_entry(term: &str) -> crate::glossary::GlossaryEntry {
    crate::glossary::GlossaryEntry {
        source: term.into(),
        target: term.to_lowercase(),
        languages: vec!["*".into()],
        note: None,
    }
}

/// Finding: Overwrite focused for version B, version C lands, Enter is
/// held — the first press is refused against C, the repeat overwrote C.
#[test]
fn holding_enter_on_overwrite_cannot_replace_a_newer_external_edit() {
    let (dir, mut app, _) = new_app();
    let path = dir.path().join("glossary.toml");
    let mut model = app.build_glossary_model();
    model.entries.push(glossary_entry("mine"));
    app.app_state = AppState::ShowingGlossary { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    std::fs::write(&path, "# version B\n").unwrap();
    frame_mods(&mut app, &ctx, cmd_s(), egui::Modifiers::COMMAND);
    frame(&mut app, &ctx, vec![]);
    let AppState::ShowingGlossary { model } = &app.app_state else {
        panic!("closed: {}", app.app_state.label());
    };
    assert!(model.conflict.is_some(), "B is a conflict");

    tab_to(&mut app, &ctx, "Overwrite");
    std::fs::write(&path, "# version C, newer\n").unwrap();
    frame(&mut app, &ctx, vec![enter(true)]);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "# version C, newer\n",
        "Overwrite was confirmed against B, not C"
    );
    for _ in 0..4 {
        frame(&mut app, &ctx, vec![enter(true)]);
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "# version C, newer\n",
        "a held Enter must not answer the refreshed conflict"
    );
    // A fresh press is a fresh decision.
    frame(&mut app, &ctx, vec![enter(false)]);
    tab_to(&mut app, &ctx, "Overwrite");
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(std::fs::read_to_string(&path).unwrap().contains("mine"));
}

/// Finding: within the cooldown the first Enter was refused without
/// disarming; a repeat sent once the cooldown expired.
#[test]
fn a_rate_limited_pick_is_consumed_and_says_why() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("Hallo".into());
    let ctx = ctx();
    app.show_window(&ctx);
    frame(&mut app, &ctx, vec![]);
    app.last_translation_at = Some(just_now());
    frame(&mut app, &ctx, vec![enter(true)]);
    assert!(matches!(app.app_state, AppState::Showing));
    assert_eq!(
        app.prompt_model.notice.as_deref(),
        Some(super::translation::TOO_FAST)
    );
    // The cooldown passes while Enter is still held.
    app.last_translation_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(5));
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![enter(true)]);
    }
    assert!(
        matches!(app.app_state, AppState::Showing),
        "a repeat must not send: {}",
        app.app_state.label()
    );
    frame(&mut app, &ctx, vec![enter(false)]);
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(
        matches!(app.app_state, AppState::Translating { .. }),
        "a fresh press sends: {}",
        app.app_state.label()
    );
}

#[test]
fn a_rate_limited_custom_send_keeps_the_draft_and_says_why() {
    let (_dir, mut app, _) = new_app();
    app.prompt_model.clipboard_text = "Hallo".into();
    app.app_state = AppState::EnteringCustom {
        model: crate::ui::custom_prompt::CustomPromptModel {
            clipboard_text: "Hallo".into(),
            instruction: "make it formal".into(),
            ..Default::default()
        },
    };
    app.last_translation_at = Some(just_now());
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame_mods(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Enter, true, egui::Modifiers::COMMAND)],
        egui::Modifiers::COMMAND,
    );
    let AppState::EnteringCustom { model } = &app.app_state else {
        panic!("draft lost: {}", app.app_state.label());
    };
    assert_eq!(model.instruction, "make it formal");
    assert_eq!(model.notice.as_deref(), Some(super::translation::TOO_FAST));
    assert!(app.key_arming.is_disarmed(egui::Key::Enter));
}

fn entering_custom(app: &mut ClipApp) {
    app.prompt_model.clipboard_text = "Hallo".into();
    app.app_state = AppState::EnteringCustom {
        model: crate::ui::custom_prompt::CustomPromptModel {
            clipboard_text: "Hallo".into(),
            instruction: "make it formal".into(),
            ..Default::default()
        },
    };
}

/// Review round 6: a plain Enter followed by ⌘ going down in the same
/// input batch was read as ⌘↵ (end-of-batch modifiers) and sent.
#[test]
fn plain_enter_then_command_down_in_one_batch_does_not_send_custom() {
    let (_dir, mut app, _) = new_app();
    entering_custom(&mut app);
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame(
        &mut app,
        &ctx,
        vec![
            enter(true),
            egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
        ],
    );
    frame(
        &mut app,
        &ctx,
        vec![
            enter(false),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ],
    );
    assert!(
        matches!(app.app_state, AppState::EnteringCustom { .. }),
        "a plain Enter must not send: {}",
        app.app_state.label()
    );
}

/// ⌘↵ routes before the text field: it sends, and the field never turns
/// the press into a newline.
#[test]
fn command_enter_sends_custom_without_reaching_the_text_field() {
    let (_dir, mut app, _) = new_app();
    entering_custom(&mut app);
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    // Hold ⌘ only for the press itself; it is up again at batch end.
    frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
            key_event(egui::Key::Enter, true, egui::Modifiers::COMMAND),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
        ],
    );
    assert!(
        matches!(app.app_state, AppState::Translating { .. }),
        "⌘↵ sends: {}",
        app.app_state.label()
    );
}

/// Sibling: ⌘S matched on the S event's own modifiers.
#[test]
fn plain_s_then_command_down_in_one_batch_does_not_save_settings() {
    let (dir, mut app, _) = new_app();
    let mut model = Box::new(app.build_settings_model());
    model.cfg.ui.theme = if model.cfg.ui.theme == "dark" {
        "light".into()
    } else {
        "dark".into()
    };
    app.app_state = AppState::Settings { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame(
        &mut app,
        &ctx,
        vec![
            key_event(egui::Key::S, true, egui::Modifiers::NONE),
            egui::Event::ModifiersChanged(egui::Modifiers::COMMAND),
        ],
    );
    frame(
        &mut app,
        &ctx,
        vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)],
    );
    let AppState::Settings { model } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    assert!(
        model.err_msg.is_empty(),
        "Save never ran: {}",
        model.err_msg
    );
    assert!(!dir.path().join("config.toml").exists(), "nothing written");
    // Control: a real ⌘S runs Save (refused visibly by this fixture).
    frame_mods(&mut app, &ctx, cmd_s(), egui::Modifiers::COMMAND);
    let AppState::Settings { model } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    assert!(!model.err_msg.is_empty(), "⌘S ran Save");
}

/// Finding: Shift+1 with Shift released in the same batch sent in
/// auto-copy mode — the pick read the end-of-batch modifiers.
#[test]
fn shift_on_the_activating_key_forces_review_even_if_released_in_the_batch() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("Hallo".into());
    let ctx = ctx();
    app.show_window(&ctx);
    frame(&mut app, &ctx, vec![]);
    assert!(!app.prompt_model.review);
    frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            key_event(egui::Key::Num1, true, egui::Modifiers::SHIFT),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            key_event(egui::Key::Num1, false, egui::Modifiers::NONE),
        ],
    );
    let AppState::Translating { job, .. } = &app.app_state else {
        panic!("not sent: {}", app.app_state.label());
    };
    assert!(job.review, "Shift on the digit forces Review");
}

/// Round-5 finding: egui-winit reports Shift+1 on a US layout as logical
/// `!` on physical `1`; the picker ignored it.
#[test]
fn shift_1_reported_as_exclamation_mark_picks_slot_1_with_review() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("Hallo".into());
    let ctx = ctx();
    app.show_window(&ctx);
    frame(&mut app, &ctx, vec![]);
    let shifted = |pressed| egui::Event::Key {
        key: egui::Key::Exclamationmark,
        physical_key: Some(egui::Key::Num1),
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    };
    frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            shifted(true),
            egui::Event::Text("!".into()),
            shifted(false),
        ],
    );
    let AppState::Translating { job, .. } = &app.app_state else {
        panic!("not sent: {}", app.app_state.label());
    };
    assert_eq!(job.slot, 1);
    assert!(job.review, "Shift on the digit forces Review");
}

/// Round-5 finding: holding Esc on a size-confirm opened from Custom went
/// back to Custom, then the next repeat closed Custom and lost the draft.
#[test]
fn holding_esc_on_a_custom_size_confirm_returns_to_the_draft_and_stays() {
    let (_dir, mut app, _) = new_app();
    custom_size_confirm(&mut app);
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    let esc = |pressed| key_event(egui::Key::Escape, pressed, egui::Modifiers::NONE);
    frame(&mut app, &ctx, vec![esc(true)]);
    assert!(
        matches!(&app.app_state, AppState::EnteringCustom { model } if model.instruction == "draft"),
        "Esc went back: {}",
        app.app_state.label()
    );
    // Native repeats (`repeat: false` from egui-winit, and `repeat: true`).
    for i in 0..4 {
        let mut repeat = esc(true);
        if let egui::Event::Key { repeat: r, .. } = &mut repeat {
            *r = i % 2 == 1;
        }
        frame(&mut app, &ctx, vec![repeat]);
    }
    assert!(
        matches!(&app.app_state, AppState::EnteringCustom { model } if model.instruction == "draft"),
        "a held Esc must not close Custom: {}",
        app.app_state.label()
    );
    // A fresh press closes it.
    frame(&mut app, &ctx, vec![esc(false)]);
    frame(&mut app, &ctx, vec![esc(true), esc(false)]);
    assert!(matches!(app.app_state, AppState::Idle));
}

/// Sibling: Esc in History first clears the search; holding it must not
/// go on to close History.
#[test]
fn holding_esc_in_history_clears_the_search_but_does_not_close() {
    let (_dir, mut app, _store, ctx) = store_history_app();
    if let AppState::ShowingHistory { model } = &mut app.app_state {
        model.query = "e2".into();
    }
    let esc = |pressed| key_event(egui::Key::Escape, pressed, egui::Modifiers::NONE);
    frame(&mut app, &ctx, vec![esc(true)]);
    assert!(history_model(&app).query.is_empty(), "search cleared");
    for _ in 0..3 {
        frame(&mut app, &ctx, vec![esc(true)]);
    }
    assert!(matches!(app.app_state, AppState::ShowingHistory { .. }));
    frame(&mut app, &ctx, vec![esc(false)]);
    frame(&mut app, &ctx, vec![esc(true), esc(false)]);
    assert!(
        matches!(app.app_state, AppState::Idle),
        "a fresh Esc closes"
    );
}

/// Round-5 finding: copy from Review with Enter, then summon the picker
/// before releasing Enter: its native repeats (`repeat: false`) after
/// the refocus must not pick a slot.
#[test]
fn enter_held_from_review_through_a_resummon_does_not_pick() {
    let (_dir, mut app, desktop, ctx) = review_app();
    frame(&mut app, &ctx, vec![enter(true)]);
    assert_eq!(desktop.lock().unwrap().writes, ["Hello"], "copied");
    assert!(matches!(app.app_state, AppState::Idle));
    frame(&mut app, &ctx, vec![egui::Event::WindowFocused(false)]);
    desktop.lock().unwrap().text = Some("Neu".into());
    app.show_window(&ctx);
    frame(&mut app, &ctx, vec![egui::Event::WindowFocused(true)]);
    for _ in 0..4 {
        frame(&mut app, &ctx, vec![enter(true)]);
    }
    assert!(
        matches!(app.app_state, AppState::Showing),
        "a held Enter must not pick: {}",
        app.app_state.label()
    );
    frame(&mut app, &ctx, vec![enter(false)]);
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    assert!(
        !matches!(app.app_state, AppState::Showing),
        "a fresh press picks"
    );
}

#[test]
fn shift_on_the_activating_enter_forces_review() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("Hallo".into());
    let ctx = ctx();
    app.show_window(&ctx);
    frame(&mut app, &ctx, vec![]);
    frame(
        &mut app,
        &ctx,
        vec![
            egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
            key_event(egui::Key::Enter, true, egui::Modifiers::SHIFT),
            egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            key_event(egui::Key::Enter, false, egui::Modifiers::NONE),
        ],
    );
    let AppState::Translating { job, .. } = &app.app_state else {
        panic!("not sent: {}", app.app_state.label());
    };
    assert!(job.review);
}

/// Finding: Cmd+S behind the Reload confirmation saved (or replaced the
/// conflict) without answering the dialog.
#[test]
fn cmd_s_never_runs_behind_a_glossary_confirmation() {
    let (dir, mut app, _) = new_app();
    let path = dir.path().join("glossary.toml");
    let mut model = app.build_glossary_model();
    model.entries.push(glossary_entry("mine"));
    let mut conflict = crate::ui::conflict::FileConflict::new(model.baseline, "glossary.toml");
    conflict.confirm_reload = true;
    model.conflict = Some(conflict);
    app.app_state = AppState::ShowingGlossary { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame_mods(&mut app, &ctx, cmd_s(), egui::Modifiers::COMMAND);
    let AppState::ShowingGlossary { model } = &app.app_state else {
        panic!("closed behind the dialog: {}", app.app_state.label());
    };
    assert!(model.conflict.as_ref().is_some_and(|c| c.confirm_reload));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");

    // Discard confirmation too.
    if let AppState::ShowingGlossary { model } = &mut app.app_state {
        model.conflict = None;
        model.confirm_discard = true;
    }
    frame(&mut app, &ctx, vec![]);
    frame_mods(&mut app, &ctx, cmd_s(), egui::Modifiers::COMMAND);
    assert!(matches!(app.app_state, AppState::ShowingGlossary { .. }));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
}

#[test]
fn cmd_s_never_runs_behind_a_templates_confirmation() {
    let (_dir, mut app, _) = new_app();
    let mut model = Box::new(app.build_templates_model());
    model.slots[0].source.push_str("\nunsaved");
    let kind = model.slots[0].kind;
    let mut conflict = crate::ui::conflict::FileConflict::new(
        super::atomic::FileBaseline::default(),
        "translate.j2",
    );
    conflict.confirm_reload = true;
    model.conflict = Some((kind, conflict));
    app.app_state = AppState::ShowingTemplates { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame_mods(&mut app, &ctx, cmd_s(), egui::Modifiers::COMMAND);
    let AppState::ShowingTemplates { model } = &app.app_state else {
        panic!("closed behind the dialog: {}", app.app_state.label());
    };
    assert!(model
        .conflict
        .as_ref()
        .is_some_and(|(_, c)| c.confirm_reload));
    assert!(model.dirty(), "nothing saved");
}

/// Review round 6: "Copy my version" serialized the form's config, not
/// the candidate Save commits — a switch from env to keychain storage was
/// copied as `source = "env"`.
#[test]
fn copy_my_version_copies_the_candidate_save_would_commit() {
    let (_dir, mut app, desktop) = new_app();
    app.cfg.provider.api_key.source = "env".into();
    let mut model = Box::new(app.build_settings_model());
    model.key_storage = crate::ui::settings::KeyStorage::Keychain;
    model.api_key = zeroize::Zeroizing::new("sk-typed-secret".into());
    model.conflict = Some(crate::ui::conflict::FileConflict::new(
        model.baseline,
        "config.toml",
    ));
    app.app_state = AppState::Settings { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    tab_to(&mut app, &ctx, "Copy my version");
    frame(&mut app, &ctx, vec![enter(true), enter(false)]);
    let d = desktop.lock().unwrap();
    let copied = d.writes.last().expect("copied");
    let parsed: crate::config::Config = toml::from_str(copied).unwrap();
    assert_eq!(parsed.provider.api_key.source, "keychain");
    assert!(!copied.contains("sk-typed-secret"), "never the typed key");
}

#[test]
fn cmd_s_never_runs_behind_a_settings_confirmation() {
    let (dir, mut app, _) = new_app();
    let mut model = Box::new(app.build_settings_model());
    model.cfg.ui.theme = if model.cfg.ui.theme == "dark" {
        "light".into()
    } else {
        "dark".into()
    };
    let mut conflict = crate::ui::conflict::FileConflict::new(model.baseline, "config.toml");
    conflict.confirm_reload = true;
    model.conflict = Some(conflict);
    app.app_state = AppState::Settings { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    frame_mods(&mut app, &ctx, cmd_s(), egui::Modifiers::COMMAND);
    let AppState::Settings { model } = &app.app_state else {
        panic!("closed behind the dialog: {}", app.app_state.label());
    };
    assert!(model.conflict.as_ref().is_some_and(|c| c.confirm_reload));
    assert!(model.err_msg.is_empty(), "Save never ran");
    assert!(!dir.path().join("config.toml").exists(), "nothing written");

    // Control: with the dialog answered, the same shortcut runs Save
    // (which this fixture's env-var storage then refuses, visibly).
    if let AppState::Settings { model } = &mut app.app_state {
        model.conflict = None;
    }
    frame(&mut app, &ctx, vec![]);
    frame_mods(&mut app, &ctx, cmd_s(), egui::Modifiers::COMMAND);
    let AppState::Settings { model } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    assert!(!model.err_msg.is_empty(), "the shortcut is live");
}

#[test]
fn cmd_z_never_undoes_behind_the_clear_all_confirmation() {
    let (_dir, mut app, _store, ctx) = store_history_app();
    delete_selected(&mut app);
    if let AppState::ShowingHistory { model } = &mut app.app_state {
        model.confirm_clear = true;
    }
    frame(&mut app, &ctx, vec![]);
    frame_mods(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Z, true, egui::Modifiers::COMMAND)],
        egui::Modifiers::COMMAND,
    );
    assert_eq!(shown(&app), ["e2", "e1"], "no undo behind the dialog");
}

/// Finding: a 401 from `https://gateway.example/tenant-a` held while the
/// app switched to `/tenant-b` with another keychain account — the
/// origins match, so Settings asked for a replacement key in tenant B's
/// form, and Save would store A's key for B.
#[test]
fn a_held_401_from_another_tenant_on_the_same_origin_is_history_not_a_key_prompt() {
    let (_dir, mut app, _) = new_app();
    app.cfg.provider.kind = "openai".into();
    app.cfg.provider.api_key.source = "keychain".into();
    app.cfg.provider.base_url = "https://gateway.example/tenant-a".into();
    app.cfg.provider.api_key.account = "tenant-a".into();
    let mut failed = job("Hallo", false);
    failed.origin = app.current_origin();
    failed.connection = app.cfg.connection_id();
    translating(&mut app, failed, true);
    finish(&mut app, Err(provider_error(401)));

    // The running connection moves to tenant B on the same origin.
    app.cfg.provider.base_url = "https://gateway.example/tenant-b".into();
    app.cfg.provider.api_key.account = "tenant-b".into();
    assert_eq!(app.current_origin(), "https://gateway.example");
    app.apply_problem_outcome(&ctx(), ProblemOutcome::OpenSettings);
    let AppState::Settings { model } = &app.app_state else {
        panic!("Open Settings opens Settings: {}", app.app_state.label());
    };
    assert!(!model.focus_key_field, "no key is asked for on A's behalf");
    assert!(!model.offer_keychain_switch);
    assert!(
        model.repair_banner.contains("earlier connection"),
        "{}",
        model.repair_banner
    );
    assert!(!model.repair_banner.contains("rejected"));

    // Same URL, another credential account: still history.
    let (_dir, mut app, _) = new_app();
    app.cfg.provider.api_key.source = "keychain".into();
    let mut failed = job("Hallo", false);
    failed.connection = app.cfg.connection_id();
    translating(&mut app, failed, true);
    finish(&mut app, Err(provider_error(401)));
    app.cfg.provider.api_key.account = "someone-else".into();
    app.apply_problem_outcome(&ctx(), ProblemOutcome::OpenSettings);
    let AppState::Settings { model } = &app.app_state else {
        panic!("Open Settings opens Settings: {}", app.app_state.label());
    };
    assert!(!model.focus_key_field);
    assert!(
        model.repair_banner.contains("key storage"),
        "{}",
        model.repair_banner
    );
}

/// Finding: an Anthropic key typed in Settings survived a switch to
/// OpenAI (masked), so Save stored it as the OpenAI key.
#[test]
fn a_typed_key_is_cleared_when_provider_base_url_or_account_changes() {
    type Edit = fn(&mut crate::ui::settings::SettingsModel);
    let edits: [(&str, Edit); 4] = [
        ("provider", |m| m.cfg.provider.kind = "openai".into()),
        ("base URL", |m| {
            m.cfg.provider.base_url = "https://api.anthropic.com/other".into()
        }),
        ("account", |m| {
            m.cfg.provider.api_key.account = "other".into()
        }),
        ("storage", |m| {
            m.key_storage = crate::ui::settings::KeyStorage::File;
        }),
    ];
    for (what, edit) in edits {
        let (_dir, mut app, _) = new_app();
        let mut model = Box::new(app.build_settings_model());
        model.key_storage = crate::ui::settings::KeyStorage::Keychain;
        app.app_state = AppState::Settings { model };
        let ctx = ctx();
        frame(&mut app, &ctx, vec![]);
        if let AppState::Settings { model } = &mut app.app_state {
            *model.api_key = "sk-ant-typed".into();
            model.show_key = true;
        }
        frame(&mut app, &ctx, vec![]);
        if let AppState::Settings { model } = &mut app.app_state {
            assert_eq!(
                model.api_key.as_str(),
                "sk-ant-typed",
                "{what}: kept while unchanged"
            );
            edit(model);
        }
        frame(&mut app, &ctx, vec![]);
        let AppState::Settings { model } = &app.app_state else {
            panic!("{what}: {}", app.app_state.label());
        };
        assert!(
            model.api_key.is_empty(),
            "{what}: the draft key was dropped"
        );
        assert!(!model.show_key, "{what}: re-masked");
        assert!(model.key_draft_cleared, "{what}: and the form says so");
    }
}

/// Class audit (one activation per press): "Add entry" mutates the draft
/// in the view itself, without an outcome — a held Enter on it must still
/// add one row, not one per native repeat.
#[test]
fn holding_enter_on_add_entry_adds_one_row() {
    let (_dir, mut app, _) = new_app();
    let model = app.build_glossary_model();
    app.app_state = AppState::ShowingGlossary { model };
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    tab_to(&mut app, &ctx, "+ Add entry");
    frame(&mut app, &ctx, vec![enter(true)]);
    // Put focus back on the button so a repeat could reach it again.
    tab_to(&mut app, &ctx, "+ Add entry");
    for _ in 0..4 {
        frame(&mut app, &ctx, vec![enter(true)]);
    }
    let AppState::ShowingGlossary { model } = &app.app_state else {
        panic!("{}", app.app_state.label());
    };
    assert_eq!(model.entries.len(), 1, "one press, one row");
}

/// Round-4 finding: a 401 repair for tenant A, then Conflict › Reload into
/// tenant B on the same host, kept A's banner (naming A's variable) and
/// the "Use Keychain instead" action — which then edited B's credential.
#[test]
fn reloading_a_repair_form_into_another_connection_drops_the_repair() {
    let (_dir, mut app, _) = new_app();
    app.cfg.provider.kind = "openai".into();
    app.cfg.provider.api_key.source = "env".into();
    app.cfg.provider.base_url = "https://gateway.example/tenant-a".into();
    app.cfg.provider.api_key.env_var = "TENANT_A_KEY".into();
    std::fs::write(app.config_path(), toml::to_string(&app.cfg).unwrap()).unwrap();
    let origin = app.current_origin();
    let connection = app.cfg.connection_id();
    app.open_settings_for_repair(&ctx(), &ProblemCause::KeyRejected, &origin, &connection);
    let AppState::Settings { model } = &mut app.app_state else {
        panic!("expected Settings");
    };
    assert!(model.repair_banner.contains("$TENANT_A_KEY"));
    assert!(model.offer_keychain_switch);
    let mut model = std::mem::take(model);

    // config.toml now describes tenant B on the same host.
    let mut b = app.cfg.clone();
    b.provider.base_url = "https://gateway.example/tenant-b".into();
    b.provider.api_key.env_var = "TENANT_B_KEY".into();
    std::fs::write(app.config_path(), toml::to_string(&b).unwrap()).unwrap();
    let fresh = app.reloaded_settings_model(&mut model);
    assert_eq!(
        fresh.cfg.provider.base_url,
        "https://gateway.example/tenant-b"
    );
    assert!(
        fresh.repair_banner.is_empty(),
        "A's banner must not survive into B: {}",
        fresh.repair_banner
    );
    assert!(!fresh.offer_keychain_switch);
    assert!(!fresh.focus_key_field);

    // Reloading the same connection keeps the repair.
    std::fs::write(app.config_path(), toml::to_string(&app.cfg).unwrap()).unwrap();
    app.app_state = AppState::Idle;
    app.open_settings_for_repair(&ctx(), &ProblemCause::KeyRejected, &origin, &connection);
    let AppState::Settings { model } = &mut app.app_state else {
        panic!("expected Settings");
    };
    let mut model = std::mem::take(model);
    let fresh = app.reloaded_settings_model(&mut model);
    assert!(fresh.repair_banner.contains("$TENANT_A_KEY"));
    assert!(fresh.offer_keychain_switch);
}

/// The same binding holds while editing: changing the base URL in the
/// form drops the repair banner and its actions.
#[test]
fn editing_the_connection_in_a_repair_form_drops_the_repair() {
    let mut model = crate::ui::settings::SettingsModel::default();
    model.key_storage = crate::ui::settings::KeyStorage::Env;
    model.repair_banner = "x rejected the key in $A".into();
    model.offer_keychain_switch = true;
    model.repair_for = Some(model.draft_connection());
    crate::ui::settings::sync_repair(&mut model);
    assert!(model.offer_keychain_switch, "same connection: kept");
    model.cfg.provider.base_url = "https://elsewhere.example/v1".into();
    crate::ui::settings::sync_repair(&mut model);
    assert!(model.repair_banner.is_empty());
    assert!(!model.offer_keychain_switch);
}

/// Round-4 finding: picker summoned from Mail, replaced by History via its
/// hotkey, History closed — the picker's PID survived, and a later inline
/// replacement in TextEdit activated Mail before pasting.
#[test]
fn a_replaced_picker_forgets_its_app_and_inline_never_reactivates_it() {
    let (_dir, mut app, desktop) = new_app();
    app.app_state = AppState::Showing;
    app.previous_app_pid = Some(4242);
    app.on_hotkey(&ctx(), HotkeyAction::History);
    assert!(
        matches!(app.app_state, AppState::ShowingHistory { .. }),
        "{}",
        app.app_state.label()
    );
    assert_eq!(app.previous_app_pid, None, "History replaced the picker");

    // Even with a stale PID left behind, an inline job settles to Idle
    // without re-activating anything.
    app.app_state = AppState::Idle;
    desktop.lock().unwrap().selection = Some("Hallo".into());
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    let AppState::TranslatingInline { target, .. } = &app.app_state else {
        panic!("inline refused: {}", app.app_state.label());
    };
    let target = target.clone();
    app.previous_app_pid = Some(4242);
    let gen = app.dispatch_gen;
    app.handle_translation_done(
        TranslationOutcome {
            result: Ok("Hello".into()),
            gen,
            job: job("Hallo", false),
            target: Some(target),
        },
        &ctx(),
    );
    assert!(matches!(app.app_state, AppState::Idle));
    assert!(app.activated_pids.is_empty(), "{:?}", app.activated_pids);
    assert_eq!(app.previous_app_pid, None);

    // The picker itself still returns focus.
    app.app_state = AppState::Showing;
    app.previous_app_pid = Some(7);
    app.dismiss_to_idle(&ctx());
    assert_eq!(app.activated_pids, vec![7]);
}

/// Round-4 finding: Cancel only ignored the eventual outcome; a worker
/// waiting on `Retry-After` still woke and sent the source text again.
/// Cancel now aborts the worker: the second request never arrives.
#[test]
fn cancel_stops_a_job_waiting_on_retry_after() {
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    let (_dir, mut app, _) = new_app();
    let server = app.runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "1"))
            .mount(&server)
            .await;
        server
    });
    let provider = {
        let _rt = app.runtime.enter();
        crate::llm::openai::OpenAiCompatibleProvider::new(
            crate::config::ProviderEndpoint::parse(&server.uri(), true).unwrap(),
            zeroize::Zeroizing::new("sk-test".into()),
            "gpt-5",
            std::time::Duration::from_secs(10),
        )
        .unwrap()
    };
    app.provider = Some(std::sync::Arc::new(provider));
    app.start_translation(&ctx(), job("Hallo", false), None);
    let requests = |app: &ClipApp| {
        app.runtime
            .block_on(async { server.received_requests().await.unwrap().len() })
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while requests(&app) == 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "first request never sent"
        );
        app.runtime
            .block_on(async { tokio::time::sleep(std::time::Duration::from_millis(20)).await });
    }
    assert_eq!(requests(&app), 1);

    app.cancel_translation(&ctx());
    app.runtime
        .block_on(async { tokio::time::sleep(std::time::Duration::from_millis(1600)).await });
    assert_eq!(requests(&app), 1, "no request after Cancel");
}

// ---------------------------------------------------------------------
// Round 10 — inline replacement: clipboard mark, progress, Cancel
// ---------------------------------------------------------------------

/// Start an inline replacement of `selection` through the real hotkey
/// path, and wait for its worker's outcome (the job as dispatched,
/// including the clipboard mark taken after the capture restored the
/// clipboard). The outcome's result is replaced with `result`.
fn run_inline(
    app: &mut ClipApp,
    desktop: &Arc<Mutex<FakeDesktop>>,
    selection: &str,
) -> TranslationOutcome {
    desktop.lock().unwrap().selection = Some(selection.into());
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    assert!(
        matches!(app.app_state, AppState::TranslatingInline { .. }),
        "inline refused: {}",
        app.app_state.label()
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.runtime
            .block_on(async { tokio::time::sleep(std::time::Duration::from_millis(10)).await });
        if let Ok(outcome) = app.result_rx.try_recv() {
            return outcome;
        }
        assert!(std::time::Instant::now() < deadline, "no inline outcome");
    }
}

/// Round-10 P0: inline replacement never captured a clipboard mark, so a
/// copy made while the provider worked was overwritten by the result
/// (and could be pasted). The result is now held — not written, not
/// pasted — and says why when reopened.
#[test]
fn inline_result_is_held_when_the_clipboard_changed_meanwhile() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("before".into());
    let mut outcome = run_inline(&mut app, &desktop, "Hallo");
    assert_eq!(
        desktop.lock().unwrap().text.as_deref(),
        Some("before"),
        "fixture: the capture restored the clipboard"
    );
    outcome.result = Ok("Hello".into());

    // The user copies something else while the request runs.
    desktop.lock().unwrap().external_copy("newer copy");
    app.handle_translation_done(outcome, &ctx());

    assert!(matches!(app.app_state, AppState::Idle));
    {
        let d = desktop.lock().unwrap();
        assert!(d.writes.is_empty(), "nothing written: {:?}", d.writes);
        assert_eq!(d.pastes, 0, "nothing pasted");
        assert_eq!(d.text.as_deref(), Some("newer copy"));
    }
    let [item] = app.held.as_slice() else {
        panic!("the result is held: {:?}", held_kinds(&app));
    };
    let id = item.id;
    // Reopened from Held work, Review says why it wasn't copied.
    app.app_state = AppState::ShowingHeld {
        expanded: false,
        from_picker: false,
    };
    app.apply_held_list_outcome(&ctx(), HeldListOutcome::Show(id));
    match &app.app_state {
        AppState::ShowingResult {
            banner: Some(b), ..
        } if b == CLIPBOARD_CHANGED => {}
        other => panic!("expected Review with the reason: {}", other.label()),
    }
}

/// The unchanged case still writes and pastes; a failed write holds the
/// result (it was dropped before) instead of pasting stale text.
#[test]
fn inline_result_writes_when_unchanged_and_holds_on_a_failed_write() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().text = Some("before".into());
    let mut outcome = run_inline(&mut app, &desktop, "Hallo");
    outcome.result = Ok("Hello".into());
    app.handle_translation_done(outcome, &ctx());
    {
        let d = desktop.lock().unwrap();
        assert_eq!(d.writes, vec!["Hello".to_string()]);
        assert_eq!(d.pastes, 1);
    }
    assert!(app.held.is_empty());

    let (_dir, mut app, desktop) = new_app();
    app.last_translation_at = None;
    let mut outcome = run_inline(&mut app, &desktop, "Hallo");
    outcome.result = Ok("Hello".into());
    desktop.lock().unwrap().fail_writes = true;
    app.handle_translation_done(outcome, &ctx());
    assert_eq!(desktop.lock().unwrap().pastes, 0);
    let [item] = app.held.as_slice() else {
        panic!("a failed write holds the result");
    };
    assert!(matches!(
        &item.kind,
        HeldKind::Result { reason: Some(r), .. } if r == COPY_FAILED
    ));
}

/// Round-10 P2: a hidden picker job whose clipboard changed is held; the
/// reason comes back with it in Review — also after Later from Review.
#[test]
fn held_results_remember_why_they_were_not_copied() {
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", false), false);
    desktop.lock().unwrap().external_copy("newer");
    finish(&mut app, Ok("Hello".into()));
    let id = app.held[0].id;
    app.app_state = AppState::ShowingHeld {
        expanded: false,
        from_picker: false,
    };
    app.apply_held_list_outcome(&ctx(), HeldListOutcome::Show(id));
    let banner = |app: &ClipApp| match &app.app_state {
        AppState::ShowingResult { banner, .. } => banner.clone(),
        other => panic!("not Review: {}", other.label()),
    };
    assert_eq!(banner(&app).as_deref(), Some(CLIPBOARD_CHANGED));

    // Visible completion → Review with the banner → Later → reopen.
    let (_dir, mut app, desktop) = new_app();
    translating(&mut app, job("Hallo", false), true);
    desktop.lock().unwrap().fail_writes = true;
    finish(&mut app, Ok("Hello".into()));
    assert_eq!(banner(&app).as_deref(), Some(COPY_FAILED));
    app.apply_result_outcome(&ctx(), ResultOutcome::Later);
    let id = app.held[0].id;
    app.app_state = AppState::ShowingHeld {
        expanded: false,
        from_picker: false,
    };
    app.apply_held_list_outcome(&ctx(), HeldListOutcome::Show(id));
    assert_eq!(banner(&app).as_deref(), Some(COPY_FAILED));
}

/// Round-10 P1: a running inline replacement can be shown and cancelled
/// — from a summon hotkey, the tray, and the open-work guard — without
/// re-arming its paste (no previous app is recorded for it).
#[test]
fn a_running_inline_job_can_be_shown_and_cancelled() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().selection = Some("Hallo".into());
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    assert!(matches!(
        app.app_state,
        AppState::TranslatingInline { visible: false, .. }
    ));
    assert!(
        app.compute_tray_activity().translating,
        "tray offers Show / Cancel"
    );
    assert!(!super::wants_window(&app.app_state));

    // A picker hotkey shows its progress instead of focusing nothing.
    app.previous_app_pid = None;
    app.on_hotkey(&ctx(), HotkeyAction::Prompt);
    assert!(matches!(
        app.app_state,
        AppState::TranslatingInline { visible: true, .. }
    ));
    assert!(super::wants_window(&app.app_state));
    assert_eq!(app.previous_app_pid, None, "nothing re-armed");

    // Blur hides it again; the job keeps running.
    blur(&mut app);
    assert!(matches!(
        app.app_state,
        AppState::TranslatingInline { visible: false, .. }
    ));

    // The open-work guard offers the way out: the progress view.
    assert!(app.guard_open_work(&ctx(), "settings"));
    assert!(matches!(
        app.app_state,
        AppState::TranslatingInline { visible: true, .. }
    ));

    // Tray Cancel aborts it: its outcome no longer applies.
    let gen = app.dispatch_gen;
    let target = match &app.app_state {
        AppState::TranslatingInline { target, .. } => target.clone(),
        _ => unreachable!(),
    };
    app.dispatch_cancel_job(&ctx());
    assert!(matches!(app.app_state, AppState::Idle));
    assert!(app.job_abort.is_none(), "the worker was aborted");
    app.handle_translation_done(
        TranslationOutcome {
            result: Ok("Hello".into()),
            gen,
            job: job("Hallo", false),
            target: Some(target),
        },
        &ctx(),
    );
    let d = desktop.lock().unwrap();
    assert!(
        d.writes.is_empty() && d.pastes == 0,
        "a cancelled job does nothing"
    );
}

/// The summoned inline progress view is the real Translating window:
/// Esc in it cancels the inline job (and aborts its worker).
#[test]
fn esc_in_the_inline_progress_view_cancels_it() {
    let (_dir, mut app, desktop) = new_app();
    desktop.lock().unwrap().selection = Some("Hallo".into());
    app.on_hotkey(&ctx(), HotkeyAction::Replace);
    app.on_hotkey(&ctx(), HotkeyAction::Selection);
    assert!(matches!(
        app.app_state,
        AppState::TranslatingInline { visible: true, .. }
    ));
    let ctx = ctx();
    frame(&mut app, &ctx, vec![]);
    assert!(matches!(
        app.app_state,
        AppState::TranslatingInline { visible: true, .. }
    ));
    frame(
        &mut app,
        &ctx,
        vec![key_event(egui::Key::Escape, true, egui::Modifiers::NONE)],
    );
    assert!(
        matches!(app.app_state, AppState::Idle),
        "{}",
        app.app_state.label()
    );
    assert!(app.job_abort.is_none());
}
