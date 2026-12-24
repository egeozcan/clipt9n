//! Channel draining, tray event dispatch, glossary reload, and
//! tray-menu action handlers. Extracted from `app/mod.rs` Step 6a
//! of the improvement plan.

use crate::platform::Platform;

use global_hotkey::{GlobalHotKeyEvent, HotKeyState};

use super::pure;
use super::AppState;
use crate::desktop_io::SelectionSnapshot;
use crate::error::TranslateError;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HotkeyAction {
    Prompt,
    History,
    Selection,
    Replace,
    /// The shortcut of an action, by the id of the registration.
    Action(u32),
    Unknown(u32),
}

/// How long after keys the app pressed itself a shortcut counts as pressed
/// by them. X11 reports a shortcut up to 50 ms late.
const OWN_KEYS_ECHO: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
struct HotkeyIds {
    prompt: Option<u32>,
    history: Option<u32>,
    selection: Option<u32>,
    replace: Option<u32>,
    actions: Vec<u32>,
}

impl HotkeyIds {
    fn action(&self, id: u32) -> HotkeyAction {
        if self.prompt == Some(id) {
            HotkeyAction::Prompt
        } else if self.history == Some(id) {
            HotkeyAction::History
        } else if self.selection == Some(id) {
            HotkeyAction::Selection
        } else if self.replace == Some(id) {
            HotkeyAction::Replace
        } else if self.actions.contains(&id) {
            HotkeyAction::Action(id)
        } else {
            HotkeyAction::Unknown(id)
        }
    }
}

fn log_echo() {
    tracing::info!("shortcut ignored: it came with keys the app pressed itself");
}

impl super::ClipApp {
    pub(super) fn drain_channels(&mut self, ctx: &egui::Context) {
        while let Some(event) = self.next_hotkey_event() {
            self.on_hotkey_event(ctx, event);
        }
        // Translation results
        while let Ok(outcome) = self.result_rx.try_recv() {
            self.handle_translation_done(outcome, ctx);
        }
        // Glossary reload requests (SIGHUP, tray menu in M7)
        let mut reload_requested = false;
        while self.glossary_reload_rx.try_recv().is_ok() {
            reload_requested = true;
        }
        if reload_requested {
            self.reload_glossary();
        }
    }

    fn next_hotkey_event(&mut self) -> Option<GlobalHotKeyEvent> {
        let waiting = self.hotkey_backlog.pop_front();
        waiting.or_else(|| self.hotkey_rx.try_recv().ok())
    }

    /// Only a press starts something, so one physical key press runs at
    /// most one app action.
    fn on_hotkey_event(&mut self, ctx: &egui::Context, event: GlobalHotKeyEvent) {
        if event.state != HotKeyState::Pressed {
            return self.on_hotkey_released(event.id);
        }
        if self
            .own_keys_at
            .is_some_and(|at| at.elapsed() < OWN_KEYS_ECHO)
        {
            log_echo();
            return;
        }
        let action = self.hotkey_ids().action(event.id);
        self.on_hotkey(ctx, action);
    }

    /// Take note of releases before keys of the same frame are looked at:
    /// what was typed after one is meant for the window.
    pub(super) fn drain_hotkey_releases(&mut self) {
        self.hotkey_backlog.extend(self.hotkey_rx.try_iter());
        while let Some(event) = self
            .hotkey_backlog
            .pop_front_if(|event| event.state == HotKeyState::Released)
        {
            self.on_hotkey_released(event.id);
        }
    }

    fn on_hotkey_released(&mut self, id: u32) {
        if let Some(letter) = self.letter_of(self.hotkey_ids().action(id)) {
            self.key_arming.release_letter(letter);
        }
    }

    fn hotkey_ids(&self) -> HotkeyIds {
        HotkeyIds {
            prompt: self.prompt_hotkey_id,
            history: self.history_hotkey_id,
            selection: self.selection_hotkey_id,
            replace: self.replace_hotkey_id,
            actions: self.action_hotkeys.ids(),
        }
    }

    /// The app just pressed Ctrl+C or Ctrl+V itself. If the user still
    /// holds the modifiers of their shortcut, the system sees another
    /// shortcut, and the action on it would send the text to its own
    /// provider: presses since then, and for a moment from now on, are not
    /// the user's.
    pub(super) fn after_own_keys(&mut self) {
        self.own_keys_at = Some(Instant::now());
        for event in self.hotkey_rx.try_iter() {
            if event.state == HotKeyState::Released {
                self.hotkey_backlog.push_back(event);
            } else {
                log_echo();
            }
        }
    }

    /// Read the selected text by pressing Ctrl+C in the app in front.
    pub(super) fn capture_selection(
        &mut self,
        copy_delay_ms: u64,
    ) -> Result<SelectionSnapshot, TranslateError> {
        let copy_delay = Duration::from_millis(copy_delay_ms);
        let captured = self.desktop_io.capture_selection(copy_delay);
        self.after_own_keys();
        captured
    }

    /// Route one hotkey press. A hidden running job is re-shown by either
    /// summon hotkey (it is always reachable); otherwise the picker opens
    /// only from Idle and anything already open is focused.
    pub(super) fn on_hotkey(&mut self, ctx: &egui::Context, action: HotkeyAction) {
        match action {
            HotkeyAction::Prompt => self.summon(ctx, |app| app.show_window(ctx)),
            // No gate here: `summon_history` owns it, so the tray
            // menu and this path can't drift apart.
            HotkeyAction::History => self.summon_history(ctx),
            HotkeyAction::Selection => self.summon(ctx, |app| app.show_window_from_selection(ctx)),
            HotkeyAction::Replace => {
                if matches!(self.app_state, AppState::Idle) {
                    self.replace_selection_inline(ctx);
                }
            }
            HotkeyAction::Action(hotkey) => self.run_action_shortcut(ctx, hotkey),
            HotkeyAction::Unknown(event_id) => {
                tracing::debug!(event_id, "ignoring hotkey event from unregistered ID");
            }
        }
        self.mute_letter_of(action);
        self.forget_previous_app_if_replaced();
    }

    /// Whoever holds a shortcut a moment too long doesn't mean its letter
    /// for the window that just opened: it would start a search, or land in
    /// a text field.
    fn mute_letter_of(&mut self, action: HotkeyAction) {
        if !super::wants_window(&self.app_state) {
            return;
        }
        if let Some(letter) = self.letter_of(action) {
            self.key_arming.mute_letter(letter);
        }
    }

    fn letter_of(&self, action: HotkeyAction) -> Option<egui::Key> {
        let shortcuts = &self.startup_hotkeys;
        let letter = match action {
            HotkeyAction::Prompt => &shortcuts.key,
            HotkeyAction::History => &shortcuts.history.key,
            HotkeyAction::Selection => &shortcuts.selection.key,
            HotkeyAction::Action(hotkey) => {
                let entry = self.actions.entry(self.action_hotkeys.action(hotkey)?)?;
                &entry.usable_hotkey()?.key
            }
            HotkeyAction::Replace | HotkeyAction::Unknown(_) => return None,
        };
        egui::Key::from_name(&letter.to_ascii_uppercase())
    }

    /// The glossary a commit naming `file` installs: `None` when it
    /// resolves to the running file (nothing to switch), else the new
    /// path with its entries, loaded and validated **before** the commit.
    /// A switch to a file that doesn't load is refused — keeping the old
    /// entries active under the new path would inject terms the user
    /// switched away from (possibly to a new provider).
    pub(super) fn glossary_for_commit(
        &self,
        config_dir: &std::path::Path,
        file: &str,
    ) -> Result<Option<(PathBuf, crate::glossary::Glossary)>, TranslateError> {
        let path = crate::glossary::resolve_path(config_dir, file)?;
        if path == self.glossary_path {
            return Ok(None);
        }
        let glossary = crate::glossary::Glossary::load(&path).map_err(|e| {
            TranslateError::Config(format!(
                "the glossary file {} doesn't load ({e}); fix it or choose another file, then \
                 Save again",
                path.display()
            ))
        })?;
        Ok(Some((path, glossary)))
    }

    /// Publish a glossary validated by [`Self::glossary_for_commit`].
    pub(super) fn install_glossary(&mut self, path: PathBuf, glossary: crate::glossary::Glossary) {
        let entries = glossary.len();
        *crate::glossary::Glossary::write_shared(&self.glossary) = glossary;
        self.glossary_path = path;
        self.set_glossary_malformed(false);
        tracing::info!(
            path = %self.glossary_path.display(),
            entries,
            "glossary switched"
        );
    }

    pub(super) fn reload_glossary(&mut self) {
        // Sync I/O on the egui update thread is acceptable here because
        // glossary files are small (typically <10KB) and the reload is
        // user-driven (SIGHUP / future tray menu), not periodic.
        match crate::glossary::Glossary::load(&self.glossary_path) {
            Ok(g) => {
                let entry_count = g.len();
                *crate::glossary::Glossary::write_shared(&self.glossary) = g;
                tracing::info!(
                    path = %self.glossary_path.display(),
                    entries = entry_count,
                    "glossary reloaded"
                );
                // Any successfully parsed glossary is healthy, including an
                // intentionally empty file.
                self.set_glossary_malformed(false);
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    path = %self.glossary_path.display(),
                    "glossary reload failed; keeping previous entries"
                );
            }
        }
    }

    /// Drain pending tray menu events and dispatch. Called once per
    /// frame from `update()`. The static `MenuEvent` channel is drained
    /// unconditionally — events queued from a previous tray that's
    /// since been dropped would otherwise accumulate forever and fire
    /// stale on a future re-attach (Task 7's --show-tray recovery
    /// path). Dispatch is gated on `self.tray.is_some()`.
    pub(super) fn drain_tray_events(&mut self, ctx: &egui::Context) {
        // Drain the global static MenuEvent channel unconditionally —
        // events queued from a previous tray that's since been dropped
        // would otherwise accumulate forever and fire stale on a future
        // re-attach (Task 7's --show-tray recovery path).
        let Some(id) = crate::tray::TrayHandle::try_drain_menu_event() else {
            return;
        };
        if self.tray.is_none() {
            // Tray not active; silently discard.
            return;
        }
        match id.as_str() {
            // Same gate as the hotkey path (`summon`).
            crate::tray::ID_TRANSLATE => self.summon(ctx, |app| app.show_window(ctx)),
            crate::tray::ID_HISTORY => self.summon_history(ctx),
            crate::tray::ID_GLOSSARY_EDIT => self.dispatch_edit_glossary(ctx),
            crate::tray::ID_GLOSSARY_OPEN => self.dispatch_open_glossary(),
            crate::tray::ID_GLOSSARY_RELOAD => self.dispatch_reload_glossary(),
            crate::tray::ID_TEMPLATES_EDIT => self.dispatch_edit_templates(ctx),
            crate::tray::ID_TEMPLATES_RELOAD => self.dispatch_reload_templates(),
            crate::tray::ID_SETTINGS => self.dispatch_open_settings(ctx),
            crate::tray::ID_OPEN_CONFIG => self.dispatch_open_config(),
            crate::tray::ID_ACCESSIBILITY_SETTINGS => self.dispatch_open_accessibility_settings(),
            crate::tray::ID_RERUN_WIZARD => self.dispatch_rerun_wizard(ctx),
            crate::tray::ID_HIDE => self.dispatch_hide_tray_request(ctx),
            crate::tray::ID_QUIT => self.request_quit(ctx),
            crate::tray::ID_JOB_SHOW => self.dispatch_show_job(ctx),
            crate::tray::ID_JOB_CANCEL => self.dispatch_cancel_job(ctx),
            crate::tray::ID_HELD => self.dispatch_open_held(ctx),
            other => {
                tracing::debug!(id = %other, "tray menu event (handler not yet wired)");
            }
        }
    }

    fn dispatch_open_glossary(&self) {
        match crate::platform::current().open_path(&self.glossary_path) {
            Ok(()) => tracing::info!(path = %self.glossary_path.display(), "tray: opened glossary"),
            Err(e) => tracing::warn!(error = %e, "tray: open glossary failed"),
        }
    }

    fn dispatch_reload_glossary(&mut self) {
        // Tray actions already run on the update thread. Reload directly so
        // an idle app does not need a second repaint to drain its own signal.
        self.reload_glossary();
        self.refresh_tray_status();
    }

    pub(super) fn dispatch_open_config(&self) {
        let cfg_path = self.config_path().to_path_buf();
        // Create an empty config file if it doesn't exist yet, so the
        // user can edit it immediately.
        if !cfg_path.exists() {
            if let Err(e) = std::fs::write(&cfg_path, "") {
                tracing::warn!(error = %e, path = %cfg_path.display(), "tray: failed to create config file");
                return;
            }
            tracing::info!(path = %cfg_path.display(), "tray: created empty config file");
        }
        match crate::platform::current().open_path(&cfg_path) {
            Ok(()) => tracing::info!(path = %cfg_path.display(), "tray: opened config"),
            Err(e) => tracing::warn!(error = %e, "tray: open config failed"),
        }
    }

    fn dispatch_open_accessibility_settings(&self) {
        match crate::platform::current().open_accessibility_settings() {
            Ok(()) => tracing::info!("tray: opened accessibility settings"),
            Err(e) => tracing::warn!(error = %e, "tray: open accessibility settings failed"),
        }
    }

    pub(super) fn dispatch_rerun_wizard(&mut self, ctx: &egui::Context) {
        tracing::info!(
            current_state = self.app_state.label(),
            "dispatch_rerun_wizard"
        );
        // Already in the wizard? Don't reseed the model (would lose
        // the in-flight key); just bring the window back to the
        // foreground so the user can resume editing after they
        // tabbed away. With NSApplicationActivationPolicyAccessory
        // the window has no Dock icon to click, so the tray menu's
        // "Re-run setup wizard" item is the only re-focus path.
        if matches!(self.app_state, AppState::SetupWizard { .. }) {
            pure::reset_focus_loss_latch(&mut self.has_been_focused);
            self.set_window_visible(ctx, true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            crate::platform::current().activate_app();
            return;
        }
        // Open work (a dirty editor, a visible Review or Custom draft, a
        // job in flight) is focused instead. A clean settings editor gives
        // way: it edits the same provider the wizard is here to repair.
        if self.guard_open_work(ctx, "setup wizard") {
            return;
        }
        // Probe the platform directly — same reason as main.rs's
        // first-launch path: an EnvSecrets-backed `self.secrets`
        // always reports `false` regardless of whether the OS
        // keychain is actually reachable.
        let keychain_available = crate::secrets::keychain_probe(&self.cfg.provider.api_key.service);
        let mut model = self.rerun_setup_model(keychain_available);
        super::setup::seed_setup_verification(&mut self.setup_verification_gen, &mut model);
        self.app_state = AppState::SetupWizard { model };
        pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        crate::platform::current().activate_app();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use super::super::test_support::{test_app, FakeDesktop, FakeDesktopIo};

    /// An app parked mid-translation, with the on-disk glossary the
    /// wizard's keychain probe path expects to exist.
    fn app_translating(state: AppState) -> (tempfile::TempDir, super::super::ClipApp) {
        let dir = tempfile::tempdir().unwrap();
        let glossary_path = dir.path().join("glossary.toml");
        std::fs::write(&glossary_path, "").unwrap();
        let mut app = test_app(glossary_path);
        app.app_state = state;
        (dir, app)
    }

    #[test]
    fn rerunning_the_wizard_does_not_clobber_an_in_flight_translation() {
        let (_dir, mut app) = app_translating(AppState::Translating {
            gen: 7,
            job: super::super::flow_tests::job("Hello", false),
            started_at: std::time::Instant::now(),
            visible: true,
            retry_of: None,
        });

        app.dispatch_rerun_wizard(&egui::Context::default());

        match &app.app_state {
            AppState::Translating { gen, .. } => assert_eq!(
                *gen, 7,
                "the wizard must not replace the state the worker's outcome is matched against"
            ),
            other => panic!(
                "the wizard discarded a running translation: {}",
                other.label()
            ),
        }
    }

    #[test]
    fn rerunning_the_wizard_does_not_clobber_an_in_flight_inline_replacement() {
        let (_dir, mut app) = app_translating(AppState::TranslatingInline {
            gen: 3,
            action_label: "Replace".into(),
            provider_model: String::new(),
            started_at: std::time::Instant::now(),
            target: crate::desktop_io::DesktopTarget::for_test(42, 1),
            visible: false,
        });

        app.dispatch_rerun_wizard(&egui::Context::default());

        assert!(
            matches!(app.app_state, AppState::TranslatingInline { gen: 3, .. }),
            "clobbering this state means the replacement silently never pastes"
        );
    }

    #[test]
    fn a_shortcuts_id_names_what_it_does() {
        let ids = HotkeyIds {
            prompt: Some(10),
            history: Some(11),
            selection: Some(12),
            replace: Some(13),
            actions: vec![13, 14],
        };
        assert_eq!(
            [10, 11, 12, 13, 14, 15].map(|id| ids.action(id)),
            [
                HotkeyAction::Prompt,
                HotkeyAction::History,
                HotkeyAction::Selection,
                HotkeyAction::Replace,
                HotkeyAction::Action(14),
                HotkeyAction::Unknown(15),
            ]
        );
    }

    #[test]
    fn pressed_then_released_dispatches_one_action() {
        let (_dir, mut app) = app_translating(AppState::Idle);
        let (tx, rx) = crossbeam_channel::unbounded();
        app.hotkey_rx = rx;
        app.replace_hotkey_id = Some(10);
        let captures = Arc::new(std::sync::Mutex::new(FakeDesktop::default()));
        app.desktop_io = Box::new(FakeDesktopIo(Arc::clone(&captures)));
        for state in [HotKeyState::Pressed, HotKeyState::Released] {
            tx.send(GlobalHotKeyEvent { id: 10, state }).unwrap();
        }

        app.drain_channels(&egui::Context::default());

        assert_eq!(captures.lock().unwrap().captures, 1);
    }

    #[test]
    fn valid_empty_glossary_clears_a_previous_malformed_status() {
        let dir = tempfile::tempdir().unwrap();
        let glossary_path = dir.path().join("glossary.toml");
        std::fs::write(&glossary_path, "").unwrap();
        let mut app = test_app(glossary_path);
        assert!(app
            .glossary_malformed
            .load(std::sync::atomic::Ordering::Relaxed));

        app.reload_glossary();

        assert!(!app
            .glossary_malformed
            .load(std::sync::atomic::Ordering::Relaxed));
        assert!(crate::glossary::Glossary::read_shared(&app.glossary).is_empty());
    }

    #[test]
    fn tray_reload_from_idle_loads_and_refreshes_status_in_same_cycle() {
        let dir = tempfile::tempdir().unwrap();
        let glossary_path = dir.path().join("glossary.toml");
        std::fs::write(
            &glossary_path,
            "[[entry]]\nsource = \"hello\"\ntarget = \"hola\"\n",
        )
        .unwrap();
        let mut app = test_app(glossary_path);
        let observed_statuses = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed_statuses_for_sink = Arc::clone(&observed_statuses);
        app.set_tray_status_observer_for_test(move |status| {
            observed_statuses_for_sink.lock().unwrap().push(status);
        });

        app.dispatch_reload_glossary();

        assert!(matches!(app.app_state, AppState::Idle));
        assert_eq!(
            crate::glossary::Glossary::read_shared(&app.glossary).len(),
            1
        );
        assert_eq!(
            *observed_statuses.lock().unwrap(),
            vec![crate::tray::TrayStatus::Ready]
        );
    }
}
