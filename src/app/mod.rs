//! `ClipApp` is the eframe application: it owns the tokio runtime, the
//! channels to/from the hotkey thread and the translation worker, and the
//! prompt-window state machine. All UI is paint-only (`src/ui/prompt.rs`);
//! input handling lives in the sub-modules.

mod atomic;
mod channels;
mod glossary;
mod history;
mod prompt;
mod pure;
mod settings;
mod setup;
mod templates;
#[cfg(test)]
mod test_support;
mod translation;
mod tray;

use std::path::PathBuf;
use std::sync::mpsc;

use crossbeam_channel::Receiver as CrossbeamReceiver;
use eframe::CreationContext;
use egui::ViewportCommand;
use global_hotkey::GlobalHotKeyEvent;
use tokio::runtime::Runtime;

use crate::clipboard::{ArboardClipboard, Clipboard};
use crate::config::Config;
use crate::desktop_io::{DesktopIo, DesktopTarget, SystemDesktopIo};
use crate::error::TranslateError;
use crate::llm::LlmProvider;
use crate::platform::Platform;
use crate::secrets::Secrets;
use crate::state::State;
use crate::translator::Action;
use crate::ui::{custom_prompt as prompt_custom, theme};

/// Initial state override passed by `main.rs` to ClipApp at construction.
/// Used to land the app in the setup wizard on first launch instead of
/// the default Idle state.
pub enum InitialState {
    Idle,
    SetupWizard(crate::ui::setup::SetupWizardModel),
    /// `--settings`: land in the editor instead of Idle. The model is
    /// built from the app's own config, so unlike `SetupWizard` there's
    /// nothing for the caller to seed.
    Settings,
    /// `--glossary`: land in the glossary editor. Seeded from the
    /// glossary file the same way the tray menu item seeds it.
    Glossary,
    /// `--templates`: land in the prompt-template editor. Same
    /// rationale as `Glossary`.
    Templates,
}

/// Top-level UI state machine.
#[derive(Debug, Clone)]
enum AppState {
    /// Window hidden. Hotkey will transition to `Showing`.
    Idle,
    /// Window visible; user is choosing an action.
    Showing,
    /// User picked slot 6; the custom prompt window is visible. The
    /// `CustomPromptModel` carries instruction state across frames.
    EnteringCustom {
        model: prompt_custom::CustomPromptModel,
    },
    /// Pre-flight size confirmation. Confirm → transition to `Translating`
    /// with the carried `pending_action`; Cancel → `Idle`.
    ConfirmingSize {
        pending_action: Action,
        action_label: String,
        overlay_label: String,
        char_count: usize,
        preview: String,
    },
    /// Translation in flight. The overlay window is visible.
    Translating {
        gen: u64,
        action_label: String,
        overlay_label: String,
        started_at: std::time::Instant,
        /// Whether the user held Shift when picking the slot —
        /// result will be shown in a preview window instead of
        /// written directly to the clipboard.
        preview_mode: bool,
    },
    /// Background translation for inline replacement. The window remains hidden.
    TranslatingInline {
        gen: u64,
        #[allow(dead_code)]
        action_label: String,
        #[allow(dead_code)]
        started_at: std::time::Instant,
        target: DesktopTarget,
    },
    /// Translation completed in preview mode. The result is
    /// displayed with Copy and Dismiss actions.
    ShowingResult {
        result_text: String,
        source_text: String,
        action_label: String,
        detected_source_lang: Option<String>,
        action: crate::translator::Action,
        slot: u8,
    },
    /// Encrypted history viewer is open. The model holds the
    /// most-recent query results plus search/selection state.
    ShowingHistory {
        model: crate::ui::history::HistoryModel,
    },
    /// Structured glossary editor is open. The model holds a working
    /// copy of the entries; nothing reaches `self.glossary` or disk
    /// until Save validates and writes.
    ShowingGlossary {
        model: crate::ui::glossary::GlossaryModel,
    },
    /// Prompt-template editor is open. The model holds a working copy
    /// of all four sources; nothing reaches `self.templates` or disk
    /// until Save validates and writes. Boxed because the four template
    /// bodies make it much the largest variant.
    ShowingTemplates {
        model: Box<crate::ui::templates::TemplatesModel>,
    },
    /// First-launch setup wizard is open. Persists the API key into
    /// the keychain (or env-var hint), runs connectivity + sample-
    /// translation checks, and persists the resulting config back to
    /// disk before transitioning to `Idle`.
    SetupWizard {
        model: crate::ui::setup::SetupWizardModel,
    },
    /// Settings editor is open. The model holds a working copy of the
    /// config; nothing reaches `self.cfg` or disk until Save succeeds.
    /// Boxed because it carries two whole `Config`s — inline it would
    /// make every `AppState` move ~15× more expensive, and `update()`
    /// moves the state twice per frame.
    Settings {
        model: Box<crate::ui::settings::SettingsModel>,
    },
    /// Hide-icon confirmation modal is open. The model carries the
    /// active hotkey display so the modal can show users their actual
    /// keyboard shortcut, not a hardcoded one.
    ConfirmingTrayHide {
        model: crate::ui::tray_modal::TrayHideModel,
    },
}

impl AppState {
    /// Stable snake_case name for logs. Kept next to the variants so a
    /// new state can't silently log as something else.
    fn label(&self) -> &'static str {
        match self {
            AppState::Idle => "idle",
            AppState::Showing => "showing",
            AppState::EnteringCustom { .. } => "entering_custom",
            AppState::ConfirmingSize { .. } => "confirming_size",
            AppState::Translating { .. } => "translating",
            AppState::TranslatingInline { .. } => "translating_inline",
            AppState::ShowingResult { .. } => "showing_result",
            AppState::ShowingHistory { .. } => "showing_history",
            AppState::ShowingGlossary { .. } => "showing_glossary",
            AppState::ShowingTemplates { .. } => "showing_templates",
            AppState::SetupWizard { .. } => "setup_wizard",
            AppState::Settings { .. } => "settings",
            AppState::ConfirmingTrayHide { .. } => "confirming_tray_hide",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CustomKey {
    Submit,
    Cancel,
}

pub struct ClipApp {
    cfg: Config,
    /// The config file this instance was loaded from. Carried rather
    /// than re-derived: `--config` can name any filename, so
    /// `state_path.parent()/config.toml` is wrong the moment the user
    /// passes `--config …/profile-a.toml` — and it is wrong for a
    /// *write*, which silently drops their changes into a file the app
    /// will never read.
    cfg_path: PathBuf,
    state_path: PathBuf,
    state: State,

    /// Live LLM provider, swappable so the wizard's Save-and-start can
    /// replace it without a restart (M7 Task 10 — Q6 brainstorming).
    ///
    /// `None` only if `build_provider` failed after a Save-and-start
    /// (near-impossible: the wizard's Verify gate already proved the
    /// key works at the network level, so only a config-shape error
    /// can cause this). When None, the wizard stays in
    /// `WizardPhase::Error` and translation dispatch is unreachable
    /// via normal UI flow — both the hotkey path and the tray
    /// `ID_TRANSLATE` path gate on `AppState::Idle`. Translation
    /// dispatch sites `.as_ref().expect(...)` rely on this invariant.
    provider: Option<std::sync::Arc<dyn LlmProvider>>,

    /// Compiled templates (built-in + user overrides). Swappable, so the
    /// template editor's Save and the tray's "Reload prompt templates"
    /// can install a new set without a restart (`app/templates.rs`).
    ///
    /// Every swap goes through `Templates::load`, the same call
    /// main.rs makes at startup — so what runs after a swap is exactly
    /// what the next launch would load. Translation workers clone this
    /// Arc at dispatch, so a request already in flight finishes against
    /// the templates it started with.
    templates: std::sync::Arc<crate::llm::templates::Templates>,

    /// Glossary loaded from `<config_dir>/<cfg.glossary.file>`. Wrapped
    /// in `Arc<RwLock<_>>` so a SIGHUP handler (Task 10) can swap it
    /// atomically without touching anything else. Read access in
    /// `start_translation` is uncontended (no concurrent writes during
    /// rendering since the render path takes a read lock and the SIGHUP
    /// handler takes a write lock).
    glossary: std::sync::Arc<std::sync::RwLock<crate::glossary::Glossary>>,

    /// Path to the glossary file on disk. The SIGHUP handler reuses
    /// this for re-reads.
    glossary_path: PathBuf,

    /// Set to true at startup iff `Glossary::load` returned an error
    /// (file existed but was malformed). Cleared by `reload_glossary`
    /// when a SIGHUP-triggered reload succeeds with at least one entry.
    /// Drives the tray's `Warn(GlossaryMalformed)` status pill.
    glossary_malformed: std::sync::atomic::AtomicBool,

    runtime: Runtime,
    hotkey_rx: CrossbeamReceiver<GlobalHotKeyEvent>,
    result_tx: mpsc::Sender<translation::TranslationOutcome>,
    result_rx: mpsc::Receiver<translation::TranslationOutcome>,

    /// Boundary for selection capture, clipboard writes, and guarded paste.
    /// Kept behind a trait so tests never emit real desktop events.
    desktop_io: Box<dyn DesktopIo>,

    /// SIGHUP / glossary-reload signal receiver. A unit value is sent
    /// each time a reload is requested (Task 10 wires the sender).
    glossary_reload_rx: CrossbeamReceiver<()>,

    /// Encrypted history store. `None` means history was disabled at
    /// config time (`[history] enabled = false`) OR open failed at
    /// startup. The `Arc<History>` lets worker tasks clone the handle
    /// cheaply; `Option` is the "no store" shortcut.
    history: Option<std::sync::Arc<crate::history::store::History>>,

    /// Set to true if history-side errors should short-circuit. Read
    /// by the insert path (atomic check, no lock) and the viewer path
    /// (which surfaces the corruption toast). The flag persists for
    /// the life of the app — the user must restart after fixing the DB
    /// to re-enable history.
    history_disabled: std::sync::Arc<std::sync::atomic::AtomicBool>,

    /// Set to true the first time the corruption toast has been shown
    /// to the user. Mirrors M4's "warned once per session" pattern.
    history_warned: std::sync::atomic::AtomicBool,

    /// API-key resolver. `KeychainSecrets` (preferred) or
    /// `EnvSecrets` (fallback). Read by:
    ///   - `dispatch_rerun_wizard` (tray menu's "Re-run setup wizard"
    ///     item) to seed the wizard model's storage radio default.
    ///   - The 401 toast handler (auto-rerun on stale key).
    ///
    /// Persistence in `persist_setup_completion` goes through a
    /// freshly-constructed `KeychainSecrets` (the M6 stale-account
    /// fix), not through this field — don't regress that.
    /// Currently unread (M8: `keychain_probe` replaced the only
    /// consumer) but kept so future flows can resolve secrets
    /// through the configured backend without re-plumbing the
    /// constructor.
    #[allow(dead_code)]
    secrets: Box<dyn Secrets>,

    /// Tray icon handle. `None` means the tray was disabled by
    /// `state.tray.visible == false` (without `--show-tray`) OR
    /// construction failed at startup. Tray-failure is non-fatal — the
    /// hotkey path still works. Set via `attach_tray` after `new()`.
    tray: Option<crate::tray::TrayHandle>,

    /// Test-only status sink that makes tray refresh calls observable without
    /// constructing an OS tray icon in a headless unit test.
    #[cfg(test)]
    tray_status_observer: Option<Box<dyn FnMut(crate::tray::TrayStatus)>>,

    /// Setup-wizard check results channel. The connectivity + sample-
    /// translation tasks send `(VerificationId, SetupCheck, Result)` here;
    /// `update_setup_wizard` drains it on every frame.
    setup_check_tx: std::sync::mpsc::Sender<crate::ui::setup::SetupCheckResult>,
    setup_check_rx: std::sync::mpsc::Receiver<crate::ui::setup::SetupCheckResult>,
    /// Monotonic source for setup verification IDs. Bumped for every
    /// seeded wizard, Verify click, and Cancel.
    setup_verification_gen: u64,

    /// Captured at startup. The runtime tray-status computation
    /// preserves these warning surfaces unless they're superseded by
    /// higher-priority states (NoApiKey, KeychainStaleKey).
    accessibility_revoked: bool,
    hotkey_in_use: bool,

    /// `global-hotkey` ID for the prompt hotkey. `None` when disabled,
    /// invalid, or unavailable because another app owns the shortcut.
    prompt_hotkey_id: Option<u32>,
    /// `global-hotkey` ID for the history hotkey. `None` if the user
    /// disabled it via `[hotkey.history] enabled = false`.
    history_hotkey_id: Option<u32>,
    /// `global-hotkey` ID for the selected-text hotkey. `None` if the user
    /// disabled it via `[hotkey.selection] enabled = false` or registration
    /// failed.
    selection_hotkey_id: Option<u32>,
    /// `global-hotkey` ID for the inline replace hotkey. `None` if the user
    /// disabled it via `[hotkey.replace] enabled = false` or registration
    /// failed.
    replace_hotkey_id: Option<u32>,

    app_state: AppState,
    prompt_model: crate::ui::prompt::PromptModel,

    /// Set to true once the viewport has gained focus after a `show_window`.
    has_been_focused: bool,

    /// Set to true by `show_window`; the next `update_showing` frame
    /// consumes it to call `request_focus` on the last-selected slot row
    /// (or slot 1 if no last slot). After consume, egui's normal Tab
    /// navigation takes over.
    initial_focus_pending: bool,

    /// Monotonically-increasing dispatch counter. Each translation captures
    /// this value at dispatch time; outcomes whose gen ≠ current are dropped
    /// (used for cancellation).
    dispatch_gen: u64,

    /// Timestamp of the most recent translation dispatch. Used to enforce
    /// a minimum interval between consecutive translations (rate limiting).
    last_translation_at: Option<std::time::Instant>,

    /// Whether the user has reduced motion enabled at OS level. Queried
    /// once at construction; the translating overlay reads this to decide
    /// between animated and static rendering.
    reduced_motion: bool,

    /// Set to `true` when the user picks a slot while holding Shift in
    /// the prompt window. Consumed by `start_translation` and carried
    /// through to `AppState::Translating.preview_mode`. Cleared by
    /// `std::mem::take` at consumption.
    pending_preview: bool,

    /// PID of the application that was frontmost before clipt9n showed its
    /// window. Captured in `show_window` / `show_window_from_selection`;
    /// restored in `dismiss_to_idle` so the user lands back in their
    /// previous app after the translation completes or is cancelled.
    previous_app_pid: Option<i32>,

    /// Context clone used to wake the event loop from background threads.
    ///
    /// The loop sleeps until something asks for a repaint, so every
    /// producer feeding a channel that `update()` drains must call
    /// `request_repaint()` after sending, or its message sits unseen until
    /// an unrelated frame happens to run.
    repaint_ctx: egui::Context,

    /// Last `ViewportCommand::Visible` value handed to eframe, or `None`
    /// before the first send. Every visibility change goes through
    /// `set_window_visible`, which drops no-op sends.
    ///
    /// **Why this must never become an unconditional per-frame send:**
    /// `Context::send_viewport_cmd` calls `request_repaint` internally, so
    /// a `Visible` command issued on every pass schedules the next pass
    /// immediately — a self-perpetuating full-rate render loop that never
    /// lets the event loop sleep. On macOS each send also reaches
    /// `-[NSWindow orderOut:]`, which is expensive even when the window is
    /// already hidden; profiling an idle build showed ~57% of on-CPU time
    /// inside `orderOut:` alone, for ~28% total CPU while doing nothing.
    last_sent_visible: Option<bool>,
}

impl ClipApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cc: &CreationContext<'_>,
        cfg: Config,
        provider: std::sync::Arc<dyn LlmProvider>,
        templates: std::sync::Arc<crate::llm::templates::Templates>,
        glossary: std::sync::Arc<std::sync::RwLock<crate::glossary::Glossary>>,
        glossary_path: PathBuf,
        glossary_reload_rx: CrossbeamReceiver<()>,
        history: Option<std::sync::Arc<crate::history::store::History>>,
        history_disabled_initial: bool,
        secrets: Box<dyn Secrets>,
        cfg_path: PathBuf,
        state_path: PathBuf,
        hotkey_rx: CrossbeamReceiver<GlobalHotKeyEvent>,
        prompt_hotkey_id: Option<u32>,
        history_hotkey_id: Option<u32>,
        selection_hotkey_id: Option<u32>,
        replace_hotkey_id: Option<u32>,
        accessibility_revoked: bool,
        hotkey_in_use: bool,
    ) -> Self {
        theme::install(&cc.egui_ctx);

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("clipt9n-async")
            .build()
            .expect("tokio runtime");

        let (result_tx, result_rx) = mpsc::channel();
        let (setup_check_tx, setup_check_rx) =
            std::sync::mpsc::channel::<crate::ui::setup::SetupCheckResult>();
        let state = State::load(&state_path);

        // Cache the OS reduced-motion preference once at startup. Spec
        // a11y baseline accepts a one-shot read.
        let reduced_motion = crate::platform::current().reduced_motion();

        Self {
            prompt_model: crate::ui::prompt::PromptModel {
                clipboard_text: String::new(),
                detected_lang: None,
                last_slot: state.last_slot,
                glossary_hits: vec![],
            },
            cfg,
            cfg_path,
            state_path,
            state,
            provider: Some(provider),
            templates,
            glossary,
            glossary_path,
            glossary_malformed: std::sync::atomic::AtomicBool::new(false),
            runtime,
            hotkey_rx,
            result_tx,
            result_rx,
            desktop_io: Box::new(SystemDesktopIo),
            glossary_reload_rx,
            history,
            history_disabled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                history_disabled_initial,
            )),
            history_warned: std::sync::atomic::AtomicBool::new(false),
            secrets,
            tray: None,
            #[cfg(test)]
            tray_status_observer: None,
            setup_check_tx,
            setup_check_rx,
            setup_verification_gen: 0,
            accessibility_revoked,
            hotkey_in_use,
            prompt_hotkey_id,
            history_hotkey_id,
            selection_hotkey_id,
            replace_hotkey_id,
            app_state: AppState::Idle,
            has_been_focused: false,
            initial_focus_pending: false,
            dispatch_gen: 0,
            last_translation_at: None,
            reduced_motion,
            pending_preview: false,
            previous_app_pid: None,
            repaint_ctx: cc.egui_ctx.clone(),
            last_sent_visible: None,
        }
    }

    /// Send `ViewportCommand::Visible` only when the value actually
    /// changes. See `last_sent_visible` for why unconditional sends are a
    /// CPU trap. All show/hide paths funnel through here so the cached
    /// value stays truthful.
    pub(super) fn set_window_visible(&mut self, ctx: &egui::Context, visible: bool) {
        if self.last_sent_visible == Some(visible) {
            return;
        }
        self.last_sent_visible = Some(visible);
        ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
    }

    /// Capture the PID of the currently frontmost application. Called
    /// before showing the prompt window so `dismiss_to_idle` can
    /// restore focus to the user's previous app.
    fn capture_previous_app(&mut self) {
        self.previous_app_pid = crate::platform::current().frontmost_app_pid();
    }

    /// The config file to read from and write back to.
    fn config_path(&self) -> &std::path::Path {
        &self.cfg_path
    }

    /// Read the system clipboard (text only). Returns the text or empty
    /// string if non-text/unreadable. Errors are swallowed so the prompt
    /// window can still show its empty state.
    fn snapshot_clipboard(&self) -> String {
        let mut cb = match ArboardClipboard::new() {
            Ok(c) => c,
            Err(_) => return String::new(),
        };
        cb.read_text().unwrap_or_default()
    }

    /// Route a slot-pick to the correct intent. Pure logic (slot→action
    /// mapping) lives in `pure::decide_intent`; this method handles the
    /// state-machine transition and persistence side-effects.
    fn dispatch(&mut self, ctx: &egui::Context, slot: u8) {
        let Some(intent) = pure::decide_intent(slot, &self.cfg) else {
            tracing::info!(slot, "invalid slot ignored");
            return;
        };
        // Record the slot press immediately. Single source of truth for
        // last-action persistence; downstream functions never re-record.
        // Matches M2 semantic: "press = recorded, even if cancelled later."
        self.state.record_slot(slot);
        if let Err(e) = self.state.save(&self.state_path) {
            tracing::warn!(error = %e, "state.toml save failed");
        }
        match intent {
            pure::Intent::Translate {
                action,
                action_label,
                overlay_label,
            } => {
                self.dispatch_translate(ctx, slot, action, action_label, overlay_label);
            }
            pure::Intent::EnterCustom => {
                self.app_state = AppState::EnteringCustom {
                    model: prompt_custom::CustomPromptModel {
                        clipboard_text: self.prompt_model.clipboard_text.clone(),
                        instruction: String::new(),
                        focus_textarea_next_frame: true,
                    },
                };
                tracing::info!(slot, "entering custom prompt mode");
            }
        }
    }

    /// Install the SIGHUP-driven glossary-reload listener against the
    /// app's tokio runtime. Tray-menu reloads execute directly on the update
    /// thread; this channel is reserved for the asynchronous signal path.
    pub fn install_glossary_reload(&mut self, tx: crossbeam_channel::Sender<()>) {
        // Wake the event loop on SIGHUP; without this the reload sits in
        // the channel until an unrelated frame runs. See `repaint_ctx`.
        let ctx = self.repaint_ctx.clone();
        crate::platform::install_sighup_reload(&self.runtime, tx, move || ctx.request_repaint());
    }

    /// Attach a TrayHandle constructed by main.rs. Called once after
    /// `new()` from inside the eframe creator closure (the only place
    /// where TrayIcon construction is allowed on macOS).
    pub fn attach_tray(&mut self, tray: crate::tray::TrayHandle) {
        self.tray = Some(tray);
    }

    /// Set the malformed flag. Called once at startup from main.rs if
    /// `Glossary::load` returned `Err` (and main.rs fell back to empty).
    pub fn set_glossary_malformed(&self, malformed: bool) {
        self.glossary_malformed
            .store(malformed, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether the app is currently displaying the setup wizard.
    /// Used by main.rs to decide whether to show the viewport at startup.
    pub fn is_setup_wizard(&self) -> bool {
        matches!(self.app_state, AppState::SetupWizard { .. })
    }

    /// Viewport size the app wants at startup, or `None` to stay hidden.
    /// Normal launches are hidden — only a hotkey summons the prompt —
    /// but the wizard and `--settings` both open a window immediately.
    pub fn startup_window_size(&self) -> Option<egui::Vec2> {
        match self.app_state {
            AppState::SetupWizard { .. } => Some(crate::ui::setup::SETUP_WIZARD_INNER_SIZE),
            AppState::Settings { .. } => Some(crate::ui::settings::SETTINGS_INNER_SIZE),
            AppState::ShowingGlossary { .. } => Some(crate::ui::glossary::GLOSSARY_INNER_SIZE),
            AppState::ShowingTemplates { .. } => Some(crate::ui::templates::TEMPLATES_INNER_SIZE),
            _ => None,
        }
    }

    /// Override the initial AppState. Used by main.rs to land in
    /// `SetupWizard` instead of `Idle` on first launch.
    pub fn with_initial_state(mut self, state_kind: InitialState) -> Self {
        match state_kind {
            InitialState::Idle => {} // already the default
            InitialState::SetupWizard(mut model) => {
                setup::seed_setup_verification(&mut self.setup_verification_gen, &mut model);
                self.app_state = AppState::SetupWizard { model };
            }
            InitialState::Settings => {
                self.app_state = AppState::Settings {
                    model: Box::new(self.build_settings_model()),
                };
            }
            InitialState::Glossary => {
                self.app_state = AppState::ShowingGlossary {
                    model: self.build_glossary_model(),
                };
            }
            InitialState::Templates => {
                self.app_state = AppState::ShowingTemplates {
                    model: Box::new(self.build_templates_model()),
                };
            }
        }
        self
    }

    /// Dismiss the current overlay and return to `Idle` (window hidden).
    /// Restores focus to the user's previous application.
    fn dismiss_to_idle(&mut self, ctx: &egui::Context) {
        self.app_state = AppState::Idle;
        self.set_window_visible(ctx, false);
        // Restore focus to the application the user was in before
        // clipt9n summoned its window (e.g. after a translation
        // completes or the user cancels).
        if let Some(pid) = self.previous_app_pid.take() {
            crate::platform::current().activate_pid(pid);
        }
    }

    fn copy_to_clipboard(&self, text: &str) -> Result<(), TranslateError> {
        let mut cb = ArboardClipboard::new()?;
        cb.write_text(text)
    }
}

fn dismiss_on_blur(state: &AppState) -> bool {
    !matches!(
        state,
        AppState::Settings { .. }
            | AppState::SetupWizard { .. }
            | AppState::ShowingGlossary { .. }
            | AppState::ShowingTemplates { .. }
    )
}

fn wants_window(state: &AppState) -> bool {
    !matches!(state, AppState::Idle | AppState::TranslatingInline { .. })
}

impl eframe::App for ClipApp {
    /// Runs before every `ui` pass, and on its own while the window is
    /// hidden: eframe skips the UI pass for hidden windows, so everything
    /// that must react while the app sits in the tray (hotkeys, tray menu,
    /// translation outcomes, the window-visibility switch itself) lives
    /// here rather than in `ui`.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // No periodic repaint here on purpose: the event loop sleeps until
        // woken. Every channel drained below has a producer that calls
        // `request_repaint()` after sending (hotkeys via
        // `install_hotkey_handler`, tray menu via `tray.rs`, translation
        // outcomes via `translation.rs`, setup checks and SIGHUP reloads
        // via `repaint_ctx`). Add a wake alongside any new producer rather
        // than reinstating a poll — see `repaint_ctx`.
        self.drain_channels(ctx);
        self.drain_tray_events(ctx);
        // Refresh even when the window remains hidden. Tray actions (notably
        // glossary reload) must update their status in this same cycle.
        self.refresh_tray_status();

        let want_visible = wants_window(&self.app_state);
        self.set_window_visible(ctx, want_visible);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &ui.ctx().clone();
        if !wants_window(&self.app_state) {
            // Idle: paint clean chrome.
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::PANEL))
                .show(ui, |_| {});
            return;
        }

        // Auto-dismiss on focus loss (Spotlight-style).
        // No `dispatch_gen` bump needed here: if we were translating, the
        // transition to Idle leaves `current_gen = None` in
        // `handle_translation_done`, so any in-flight outcome is detected
        // as stale (`Some(outcome.gen) != None`) and dropped silently.
        //
        // Clear `previous_app_pid` before dismissing — the user deliberately
        // clicked away to another app, so we must not yank them back.
        //
        // Settings and SetupWizard opt out: they are forms, not Spotlight
        // overlays. Users routinely tab away mid-edit (to a password
        // manager for an API key, or to check a model id), and dismissing
        // would throw away everything they typed. They close explicitly.
        let focused = ctx.input(|i| i.focused);
        let dismiss_on_blur = dismiss_on_blur(&self.app_state);
        if dismiss_on_blur && pure::update_focus_loss_latch(focused, &mut self.has_been_focused) {
            self.previous_app_pid = None;
            self.dismiss_to_idle(ctx);
            return;
        }

        // Render the active state and process keyboard.
        match std::mem::replace(&mut self.app_state, AppState::Idle) {
            AppState::Idle => unreachable!("handled above"),
            AppState::TranslatingInline { .. } => unreachable!("handled above"),
            AppState::Showing => self.update_showing(ui),
            AppState::EnteringCustom { model } => self.update_entering_custom(ui, model),
            AppState::ConfirmingSize {
                pending_action,
                action_label,
                overlay_label,
                char_count,
                preview,
            } => {
                self.update_confirming_size(
                    ui,
                    pending_action,
                    action_label,
                    overlay_label,
                    char_count,
                    preview,
                );
            }
            AppState::Translating {
                gen,
                action_label,
                overlay_label,
                started_at,
                preview_mode,
            } => {
                self.update_translating(
                    ui,
                    gen,
                    action_label,
                    overlay_label,
                    started_at,
                    preview_mode,
                );
            }
            AppState::ShowingHistory { model } => self.update_showing_history(ui, model),
            AppState::ShowingGlossary { model } => self.update_showing_glossary(ui, model),
            AppState::ShowingTemplates { model } => self.update_showing_templates(ui, model),
            AppState::SetupWizard { model } => self.update_setup_wizard(ui, model),
            AppState::Settings { model } => self.update_settings(ui, model),
            AppState::ShowingResult {
                result_text,
                source_text,
                action_label,
                detected_source_lang,
                action,
                slot,
            } => {
                self.update_showing_result(
                    ui,
                    result_text,
                    source_text,
                    action_label,
                    detected_source_lang,
                    action,
                    slot,
                );
            }
            AppState::ConfirmingTrayHide { model } => {
                self.update_confirming_tray_hide(ui, model);
            }
        }
    }
}

#[cfg(test)]
mod focus_dismiss_tests {
    use super::*;

    #[test]
    fn forms_survive_focus_changes_but_transient_prompts_dismiss() {
        let setup = AppState::SetupWizard {
            model: crate::ui::setup::SetupWizardModel::default(),
        };
        let settings = AppState::Settings {
            model: Box::new(crate::ui::settings::SettingsModel::default()),
        };
        let glossary = AppState::ShowingGlossary {
            model: crate::ui::glossary::GlossaryModel::default(),
        };
        assert!(!dismiss_on_blur(&setup));
        assert!(!dismiss_on_blur(&settings));
        let templates = AppState::ShowingTemplates {
            model: Box::new(crate::ui::templates::TemplatesModel::default()),
        };
        assert!(
            !dismiss_on_blur(&glossary),
            "the glossary editor holds typed work; blur must not discard it"
        );
        assert!(
            !dismiss_on_blur(&templates),
            "the template editor holds typed work; blur must not discard it"
        );
        assert!(dismiss_on_blur(&AppState::Showing));
        assert!(dismiss_on_blur(&AppState::EnteringCustom {
            model: crate::ui::custom_prompt::CustomPromptModel::default(),
        }));
    }
}
