//! The shortcuts of the user's own actions: registering them as the list
//! changes, and running one on the selected text.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::HotKey;

use super::held::{Job, Request};
use super::pure::{self, Intent};
use super::AppState;
use crate::actions::{Output, Prepared};
use crate::config::NativeCombo;
use crate::desktop_io::{CapturePurpose, DesktopTarget};
use crate::hotkeys::{self, HotkeyRegistrar, Taken};
use crate::platform::{Platform, SelectionAutomation};
use crate::ui::custom_prompt::CustomPromptModel;
use crate::ui::prompt::SourceKind;

/// How long one pass of the window loop registers shortcuts. X11 takes 50 ms
/// for each, and the app has to answer while a long list is registered.
const SLICE: Duration = Duration::from_millis(100);

/// Shortcuts of actions as the system has them.
#[derive(Default)]
pub(super) struct ActionHotkeys {
    registrar: Option<Box<dyn HotkeyRegistrar>>,
    /// This desktop session has no global shortcuts for apps. Registering
    /// one can still report success there.
    unsupported: bool,
    /// Registered now, with the id of the action each one runs.
    live: Vec<(HotKey, String)>,
    /// Still to be registered.
    waiting: VecDeque<(HotKey, String)>,
    /// Refused because another app has them, with the id of the action.
    refused: Vec<(String, NativeCombo)>,
}

impl ActionHotkeys {
    /// The action the registered shortcut `id` runs.
    pub(super) fn action(&self, id: u32) -> Option<&str> {
        let mut live = self.live.iter();
        live.find(|(hotkey, _)| hotkey.id() == id)
            .map(|(_, action)| action.as_str())
    }

    pub(super) fn ids(&self) -> Vec<u32> {
        self.live.iter().map(|(hotkey, _)| hotkey.id()).collect()
    }

    pub(super) fn unsupported(&self) -> bool {
        self.unsupported
    }

    pub(super) fn refused(&self) -> &[(String, NativeCombo)] {
        &self.refused
    }

    pub(super) fn refused_combos(&self) -> Vec<NativeCombo> {
        self.refused
            .iter()
            .map(|(_, combo)| combo.clone())
            .collect()
    }
}

impl super::ClipApp {
    /// Take over the registrar after the shortcuts of config.toml. Those of
    /// the actions follow once the window loop runs. The registrar has to
    /// live as long as the app: it unregisters everything when it is
    /// dropped.
    pub fn attach_hotkeys(&mut self, registrar: Box<dyn HotkeyRegistrar>) {
        let session = crate::platform::current().selection_automation();
        self.attach_hotkeys_in(registrar, session);
    }

    pub(super) fn attach_hotkeys_in(
        &mut self,
        registrar: Box<dyn HotkeyRegistrar>,
        session: SelectionAutomation,
    ) {
        self.action_hotkeys = ActionHotkeys {
            registrar: Some(registrar),
            unsupported: matches!(session, SelectionAutomation::Unsupported(_)),
            ..Default::default()
        };
        self.plan_action_hotkeys();
    }

    /// Register the shortcuts the list has now. One that fails affects no
    /// other; it is shown at its action and by the tray icon.
    pub(super) fn sync_action_hotkeys(&mut self) {
        self.plan_action_hotkeys();
        self.register_waiting(None);
    }

    /// One pass of the window loop: some of the shortcuts still waiting.
    pub(super) fn register_some_hotkeys(&mut self, ctx: &egui::Context) {
        if self.action_hotkeys.waiting.is_empty() {
            return;
        }
        if !self.register_waiting(Some(SLICE)) {
            ctx.request_repaint();
        }
        // Settings can be open already.
        if let AppState::Settings { model } = &mut self.app_state {
            model.actions.refused = self.action_hotkeys.refused_combos();
        }
    }

    fn plan_action_hotkeys(&mut self) {
        let hotkeys = &mut self.action_hotkeys;
        let Some(registrar) = hotkeys.registrar.as_mut().filter(|_| !hotkeys.unsupported) else {
            return;
        };
        let taken = Taken {
            live: self.startup_hotkeys.bindings(),
            saved: self.cfg.hotkey.bindings(),
        };
        let change = hotkeys::reconcile(&hotkeys.live, &self.actions, &self.cfg, &taken);
        for hotkey in change.drop {
            registrar.unregister(hotkey);
        }
        hotkeys.live = change.keep;
        hotkeys.refused.clear();
        hotkeys.waiting = change.add.into();
    }

    /// Register waiting shortcuts, for no longer than `limit`: whether all
    /// are done.
    pub(super) fn register_waiting(&mut self, limit: Option<Duration>) -> bool {
        let hotkeys = &mut self.action_hotkeys;
        let Some(registrar) = &mut hotkeys.registrar else {
            return true;
        };
        let start = Instant::now();
        while let Some((hotkey, id)) = hotkeys.waiting.pop_front() {
            match registrar.register(hotkey) {
                Ok(()) => hotkeys.live.push((hotkey, id)),
                Err(e) => {
                    // Not the action's id: it is made from its name.
                    tracing::warn!(error = %e, shortcut = %hotkey, "shortcut unavailable");
                    let entry = self.actions.entry(&id);
                    if let Some(combo) = entry.and_then(|e| e.usable_hotkey()?.native()) {
                        hotkeys.refused.push((id, combo));
                    }
                }
            }
            if limit.is_some_and(|limit| start.elapsed() >= limit) {
                break;
            }
        }
        hotkeys.waiting.is_empty()
    }

    /// The registered shortcut `hotkey` was pressed.
    pub(super) fn run_action_shortcut(&mut self, ctx: &egui::Context, hotkey: u32) {
        // Before the selection is read: a second press would otherwise
        // copy it again, or show the request the first one started.
        if self.sent_just_now() {
            tracing::info!("shortcut of an action ignored: pressed again too soon");
            return;
        }
        self.summon(ctx, |app| {
            // The list may have been read again just now, without it.
            let Some(id) = app.action_hotkeys.action(hotkey).map(String::from) else {
                tracing::info!("shortcut of an action that is gone");
                return;
            };
            app.run_on_selection(ctx, &id);
        });
    }

    /// Run action `id` on the selected text, never on the clipboard's.
    fn run_on_selection(&mut self, ctx: &egui::Context, id: &str) {
        let run = match self.actions.prepare(id, &self.cfg) {
            Ok(run) => run,
            Err(unusable) => {
                tracing::info!("the action can't run");
                notified(crate::notify::action_not_run(&unusable.to_string()));
                return;
            }
        };
        let hotkey = &self.cfg.hotkey;
        let (purpose, copy_delay) = match run.output {
            Output::Replace => (CapturePurpose::Replace, hotkey.replace.copy_delay_ms),
            Output::Copy | Output::Review => {
                (CapturePurpose::Picker, hotkey.selection.copy_delay_ms)
            }
        };
        let copy_delay = Duration::from_millis(copy_delay);
        let snapshot = match self.desktop_io.capture_selection(purpose, copy_delay) {
            // Not known to be selected now: the user sees it first, and
            // Enter runs this action on it.
            Ok(snapshot) if snapshot.last_highlighted => {
                self.open_picker_with(ctx, snapshot);
                self.picker_focus = self.row_of(id);
                return;
            }
            Ok(snapshot) => snapshot,
            Err(e) => {
                tracing::warn!(error = %e, "selected text capture for an action failed");
                notified(crate::notify::selection_capture_failed(&e));
                return;
            }
        };
        // The capture restored the previous clipboard: mark *that*, so a
        // copy made while the request runs is never overwritten.
        let mark = self.capture_clipboard_mark();
        let request = match run.intent.clone() {
            Intent::Translate {
                action,
                action_label,
                overlay_label,
            } => Request {
                action,
                action_label,
                overlay_label,
            },
            Intent::EnterCustom => {
                self.source_mark = mark;
                self.prompt_model.clipboard_text = snapshot.selected_text;
                self.prompt_model.source_kind = SourceKind::Selection;
                self.capture_previous_app();
                let review = run.output == Output::Review;
                self.enter_custom(run, review);
                self.raise_window(ctx);
                return;
            }
        };
        let job = Job {
            review: run.output == Output::Review,
            // The picker keeps starting on the action last used there.
            remember: false,
            replaces: run.output == Output::Replace,
            ..Job::new(&run, request, snapshot.selected_text, mark)
        };
        self.last_translation_at = Some(std::time::Instant::now());
        self.send_selection(ctx, job, snapshot.target);
    }

    /// Send a selection that a shortcut has read from `target`: at once, or
    /// after the question if it is long. That takes the focus away from the
    /// selection, so the result can only be copied: from there on it is an
    /// ordinary picker job.
    pub(super) fn send_selection(&mut self, ctx: &egui::Context, job: Job, target: DesktopTarget) {
        if pure::requires_size_confirm(&job.source_text, &self.cfg) {
            self.prompt_model.source_kind = SourceKind::Selection;
            self.capture_previous_app();
            self.confirm_size(job, None, None);
            self.raise_window(ctx);
        } else if job.replaces {
            self.start_translation_inline(ctx, job, target);
        } else if job.review {
            self.capture_previous_app();
            self.start_job(ctx, job, None, true);
            self.raise_window(ctx);
        } else {
            self.start_job(ctx, job, None, false);
        }
    }

    /// Open the instruction window for `run` on the picker's source.
    pub(super) fn enter_custom(&mut self, run: Prepared, review: bool) {
        self.app_state = AppState::EnteringCustom {
            model: CustomPromptModel {
                clipboard_text: self.prompt_model.clipboard_text.clone(),
                instruction: String::new(),
                focus_textarea_next_frame: true,
                review,
                destination: super::held::origin_of(&run.cfg),
                notice: None,
                // A new entry: nothing from an earlier one is recalled,
                // not even through Undo.
                session: Default::default(),
                run: Some(Box::new(run)),
            },
        };
    }

    /// Show the window for the state that was just set.
    fn raise_window(&mut self, ctx: &egui::Context) {
        pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }
}

fn notified(result: Result<(), crate::error::TranslateError>) {
    if let Err(e) = result {
        tracing::warn!(error = %e, "notification failed");
    }
}
