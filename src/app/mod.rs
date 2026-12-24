//! `ClipApp` is the eframe application: it owns the tokio runtime, the
//! channels to/from the hotkey thread and the translation worker, and the
//! prompt-window state machine. All UI is paint-only (`src/ui/prompt.rs`);
//! input handling lives in the sub-modules.

mod action_hotkeys;
#[cfg(test)]
mod action_key_tests;
mod action_list;
#[cfg(test)]
mod action_settings_tests;
#[cfg(test)]
mod action_shortcut_tests;
#[cfg(test)]
mod action_tests;
pub(crate) mod atomic;
mod channels;
mod draft;
mod examples;
#[cfg(test)]
mod examples_tests;
#[cfg(test)]
mod flow_tests;
mod glossary;
#[cfg(test)]
mod golden_tests;
mod held;
mod history;
mod keys;
mod late_focus;
#[cfg(test)]
mod long_text_tests;
mod memory;
#[cfg(test)]
mod memory_tests;
mod prompt;
mod providers;
mod pure;
mod recheck;
#[cfg(test)]
mod refine_tests;
mod remember;
#[cfg(test)]
mod remember_tests;
mod replace;
mod review;
#[cfg(test)]
mod review_tests;
mod saved;
mod screen;
#[cfg(test)]
mod screen_tests;
mod settings;
mod setup;
mod suggested;
#[cfg(test)]
mod suggested_tests;
mod templates;
#[cfg(test)]
mod test_support;
mod translation;
mod tray;
mod typing;
mod window;

use std::path::PathBuf;
use std::sync::mpsc;

use crossbeam_channel::Receiver as CrossbeamReceiver;
use eframe::CreationContext;
use egui::ViewportCommand;
use tokio::runtime::Runtime;

use crate::config::Config;
use crate::desktop_io::{DesktopIo, DesktopTarget, SystemDesktopIo};
use crate::error::TranslateError;
use crate::hotkeys::HotkeyEvent;
use crate::llm::LlmProvider;
use crate::platform::Platform;
use crate::secrets::Secrets;
use crate::state::State;
use crate::ui::{custom_prompt as prompt_custom, theme};

/// Initial state override passed by `main.rs` to ClipApp at construction.
/// Used to land the app in the setup wizard on first launch instead of
/// the default Idle state.
pub enum InitialState {
    Idle,
    SetupWizard(Box<crate::ui::setup::SetupWizardModel>),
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
    /// User picked slot 8; the custom prompt window is visible. The
    /// `CustomPromptModel` carries instruction state across frames.
    EnteringCustom {
        model: prompt_custom::CustomPromptModel,
    },
    /// Pre-flight size confirmation. Confirm → `Translating` with the
    /// carried job; Cancel → back to where the send came from.
    ConfirmingSize {
        job: held::Job,
        char_count: usize,
        preview: String,
        /// Set when the send came from Custom: Cancel returns to the
        /// editor with the draft, blur doesn't dismiss, and the guard
        /// treats it as the user's open draft.
        custom_draft: Option<prompt_custom::CustomPromptModel>,
        /// How many parts will be sent, and how many the text has, if it is
        /// cut into several.
        parts: Option<(usize, usize)>,
        /// Set when the send retries a held Problem (Cancel / blur put it
        /// back into held work) or changes a result (Cancel goes back to
        /// Review, blur holds it).
        retry_of: Option<Box<held::HeldWork>>,
    },
    /// Translation in flight. `visible` is false after a blur hid the
    /// window: the job keeps running and summoning re-shows it.
    Translating {
        gen: u64,
        job: held::Job,
        started_at: std::time::Instant,
        visible: bool,
        /// The held Problem this job retries, or the result whose text it
        /// changes; restored on Cancel.
        retry_of: Option<Box<held::HeldWork>>,
    },
    /// Background translation for inline replacement. Runs hidden; a
    /// summon (either picker hotkey, tray Show, the open-work guard)
    /// shows its progress with Cancel (`visible`) — never re-arming the
    /// paste, which stays bound to `target` and its own checks.
    TranslatingInline {
        gen: u64,
        job: held::Job,
        started_at: std::time::Instant,
        target: DesktopTarget,
        visible: bool,
    },
    /// Review result: a finished result with Discard / Later / Copy. Also
    /// where every copy failure lands (`banner` = the error).
    ShowingResult {
        item: held::HeldWork,
        banner: Option<String>,
    },
    /// Problem view for one failed request.
    ShowingProblem {
        item: held::HeldWork,
        /// Feedback line (e.g. "Original text copied.").
        status: Option<String>,
    },
    /// The user drags over an area of the screen, or its text is being read
    /// (`app/screen.rs`). `visible`: the progress window, once it takes long.
    ReadingScreen {
        gen: u64,
        phase: screen::ReadPhase,
        visible: bool,
        /// The picker it was started from has a text to go back to.
        back_to_picker: bool,
        /// Our window had the focus, so it has to be given back.
        had_focus: bool,
    },
    /// The screen text in the picker is being corrected.
    EditingSource {
        model: crate::ui::screen_text::SourceEditModel,
    },
    /// Held work list. `from_picker`: Back returns to the picker session.
    ShowingHeld { expanded: bool, from_picker: bool },
    /// "Quit and discard …?" — asked once when held work or a running job
    /// would be lost.
    ConfirmingQuit {
        model: crate::ui::held::QuitModel,
        /// The state of the running job. It goes on behind the question.
        running: Option<Box<AppState>>,
    },
    /// Encrypted history viewer is open. The model holds the
    /// most-recent query results plus search/selection state.
    ShowingHistory {
        model: crate::ui::history::HistoryModel,
    },
    /// The Translation memory window is open. What it shows is the app's;
    /// the model holds the search and the selection. `over_picker`: closing
    /// it leads back to the picker and its text from the screen, which is
    /// nowhere else.
    ShowingMemory {
        model: crate::ui::memory::MemoryModel,
        over_picker: bool,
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
    /// A modal or confirmation is up in this view. It owns the keyboard:
    /// window shortcuts are stripped before any widget sees them
    /// (`ClipApp::preprocess_input`).
    fn has_modal(&self) -> bool {
        match self {
            AppState::ShowingGlossary { model } => model.has_modal(),
            AppState::ShowingTemplates { model } => model.has_modal(),
            AppState::Settings { model } => model.has_modal(),
            AppState::SetupWizard { model } => model.has_modal(),
            AppState::ShowingHistory { model } => model.has_modal(),
            AppState::ShowingMemory { model, .. } => model.has_modal(),
            AppState::ConfirmingQuit { .. } | AppState::ConfirmingTrayHide { .. } => true,
            _ => false,
        }
    }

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
            AppState::ShowingMemory { .. } => "showing_memory",
            AppState::ShowingGlossary { .. } => "showing_glossary",
            AppState::ShowingTemplates { .. } => "showing_templates",
            AppState::SetupWizard { .. } => "setup_wizard",
            AppState::Settings { .. } => "settings",
            AppState::ConfirmingTrayHide { .. } => "confirming_tray_hide",
            AppState::ShowingProblem { .. } => "showing_problem",
            AppState::ShowingHeld { .. } => "showing_held",
            AppState::ReadingScreen { .. } => "reading_screen",
            AppState::EditingSource { .. } => "editing_source",
            AppState::ConfirmingQuit { .. } => "confirming_quit",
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

    /// The picker's list and how each action runs. The Replace shortcut
    /// doesn't read it (`standard_run`).
    actions: crate::actions::Actions,
    /// The file `actions` came from, to notice a hand edit.
    actions_stamp: Option<(u64, Option<std::time::SystemTime>)>,
    /// Why `actions` isn't simply what the file says.
    actions_problem: Option<crate::actions::Problem>,
    /// Providers of actions with a connection or model of their own.
    providers: std::sync::Arc<providers::ProviderCache>,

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

    /// The running translation worker (its generation and abort handle).
    /// Cancel, Esc and Quit abort it, which drops its future at the next
    /// await: a pending Retry-After / backoff sleep never wakes to send the
    /// text again, and a request in flight is dropped (its connection
    /// closed) — though one the provider already received can't be
    /// recalled. A superseded job is aborted too.
    job_abort: Option<(u64, tokio::task::AbortHandle)>,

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

    /// Glossary entries whose warning the user has overruled, until the
    /// glossary changes. In memory only.
    quiet_terms: crate::translator::QuietTerms,

    /// Kept until the glossary changes; `held::Counted` knows the rest.
    counted: std::cell::RefCell<Vec<held::Counted>>,

    /// Set to true at startup iff `Glossary::load` returned an error
    /// (file existed but was malformed). Cleared by `reload_glossary`
    /// when a SIGHUP-triggered reload succeeds with at least one entry.
    /// Drives the tray's `Warn(GlossaryMalformed)` status pill.
    glossary_malformed: std::sync::atomic::AtomicBool,

    runtime: Runtime,
    hotkey_rx: CrossbeamReceiver<HotkeyEvent>,
    /// Taken from `hotkey_rx`, to be handled before what is still in it.
    hotkey_backlog: std::collections::VecDeque<HotkeyEvent>,
    held_shortcut: crate::hotkeys::HeldShortcut,
    /// When a shortcut last finished reading a selection.
    captured_at: Option<std::time::Instant>,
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
    /// The slot row that last held keyboard focus in this picker session
    /// — where focus returns after Held work's Back (`None` → last used).
    picker_focus: Option<u8>,
    /// In this picker session no row is selected until the user chooses one:
    /// the row it would start on sends to another provider than the shortcut
    /// that opened it.
    picker_starts_without_row: bool,
    /// The picker's search field, empty at every summon.
    picker_search: crate::ui::prompt::Search,

    /// Monotonically-increasing dispatch counter. Each translation captures
    /// this value at dispatch time; outcomes whose gen ≠ current are dropped
    /// (used for cancellation).
    dispatch_gen: u64,

    /// Timestamp of the most recent translation dispatch. Used to enforce
    /// a minimum interval between consecutive translations (rate limiting).
    last_translation_at: Option<std::time::Instant>,
    /// Bumped per size confirmation; salts its preview scroll state.
    size_confirm_seq: u64,
    /// The open Review window, for its height.
    review_window: Option<review::ReviewWindow>,
    /// Whether the text in Review can be remembered.
    judged: Option<remember::Judged>,
    /// The suggestion for the glossary that fits it.
    fits: Option<suggested::Fits>,
    /// Where the glossary editor leads when it closes.
    after_glossary: Option<suggested::After>,
    /// The held result that the memory's window leads back to.
    after_memory: Option<u64>,
    /// The thread that learns from the last copy, after those before it.
    learning: Option<std::thread::JoinHandle<()>>,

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
    /// PIDs `dismiss_to_idle` re-activated (tests observe focus returns).
    #[cfg(test)]
    activated_pids: Vec<i32>,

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

    /// Last always-on-top state sent (`ViewportCommand::WindowLevel`).
    /// The window is built always-on-top; Custom drops it while unfocused.
    last_sent_on_top: Option<bool>,

    /// Last transient window size requested (`app/window.rs`), before
    /// work-area clamping; `None` after an editor sized the window.
    last_sent_size: Option<egui::Vec2>,

    /// The displays, where the system names no work area (Linux).
    displays: Vec<crate::platform::monitors::MonitorRects>,
    /// What panels leave free of all displays together, asked for each time
    /// the window is shown ([`crate::platform::Platform::desktop_work_area`]).
    desktop_work_area: Option<[i32; 4]>,

    /// Set after the window was sized, until its place is certain.
    settling: Option<window::Settling>,

    /// Window chrome last applied (`app/window.rs`): native editor window
    /// or chromeless transient. `None` = as built in `main.rs`.
    last_chrome: Option<window::Chrome>,
    /// The native editor frame as last measured (`window::FrameInsets`).
    frame_insets: Option<window::FrameInsets>,
    /// When leaving a fullscreen editor for a transient view asked the
    /// window to exit fullscreen (`window::fullscreen_gate`): chrome and
    /// geometry wait for the native transition, bounded.
    fullscreen_exit_at: Option<std::time::Instant>,

    /// Set by `quit_now`: the next native close request exits instead of
    /// being cancelled and routed to the editor's Esc path.
    quitting: bool,
    /// A native close arrived for the open editor and waits for its update
    /// loop (`window::intercept_native_close`). Never outlives a pass.
    native_close_pending: bool,

    /// Results and failed requests waiting for the user, oldest first.
    /// In memory only; never capped, replaced or dropped implicitly (see
    /// `app/held.rs`).
    held: Vec<held::HeldWork>,
    /// Source of `HeldWork::id`s (monotonic).
    next_held_id: u64,

    /// The text before the last replacement, until the next one or quit
    /// (tray "Copy last replaced text").
    last_replaced: Option<String>,
    /// Apps (`DesktopTarget::app_key`) whose user was told that they can't
    /// confirm a paste.
    paste_hinted: std::collections::HashSet<u64>,
    /// Clipboard state when the current picker source was captured; jobs
    /// copy it so completion can tell whether the user copied something
    /// newer meanwhile.
    source_mark: held::ClipboardMark,
    /// One command per key press (`keys::KeyArming`, B14).
    key_arming: keys::KeyArming,
    /// The window opened by itself, and the user hasn't clicked or asked for
    /// it since: they may be typing for another one.
    key_rest: Option<keys::KeyRest>,
    /// Window commands routed out of the raw input, tagged with the view
    /// that accepted them.
    pending_commands: Vec<(keys::ViewId, keys::Command)>,
    /// The view the raw-input hook saw this frame's events in. A view
    /// change before the UI pass (a completion drained in `logic`) means
    /// the events were meant for the old view: the pass drops them.
    input_view: Option<keys::ViewId>,
    /// Focus at the end of the previous pass, for `keys::route_keys`.
    last_focus: keys::FocusKind,
    /// The `[ui] theme` value last installed, so a Settings save that
    /// changes it re-themes the running app.
    applied_theme: String,
    /// A History entry deleted but still undoable (plan §4.6): hidden from
    /// the viewer, committed to the store when its toast expires, another
    /// entry is deleted, History closes, or the app quits.
    history_pending_delete: Option<history::PendingDelete>,
    /// A History delete the store refused while the viewer was open, with
    /// the error: the viewer puts the row back and shows the reason.
    history_failed_delete: Option<(history::PendingDelete, String)>,
    /// The translation memory. Off, it is no more than the word "off".
    memory: memory::AppMemory,
    /// Reading text from the screen (`app/screen.rs`).
    screen: screen::ScreenState,
    /// The hotkeys registered at startup — what is live until relaunch,
    /// whatever later Settings saves put in `cfg` (restart notices).
    startup_hotkeys: crate::config::HotkeyConfig,
    /// The shortcuts of the actions. These follow the list at once.
    action_hotkeys: action_hotkeys::ActionHotkeys,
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
        hotkey_rx: CrossbeamReceiver<HotkeyEvent>,
        prompt_hotkey_id: Option<u32>,
        history_hotkey_id: Option<u32>,
        selection_hotkey_id: Option<u32>,
        replace_hotkey_id: Option<u32>,
        accessibility_revoked: bool,
        hotkey_in_use: bool,
    ) -> Self {
        theme::install_with(&cc.egui_ctx, theme::ThemePref::from_config(&cfg.ui.theme));
        let applied_theme = cfg.ui.theme.clone();
        let cfg_hotkeys = cfg.hotkey.clone();

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("clipt9n-async")
            .build()
            .expect("tokio runtime");

        let (result_tx, result_rx) = mpsc::channel();
        let (setup_check_tx, setup_check_rx) =
            std::sync::mpsc::channel::<crate::ui::setup::SetupCheckResult>();
        let state = State::load(&state_path);
        let desktop_io = Box::new(SystemDesktopIo::new(state.selection));

        // Cache the OS reduced-motion preference once at startup. Spec
        // a11y baseline accepts a one-shot read.
        let reduced_motion = crate::platform::current().reduced_motion();

        let config_dir = cfg_path.parent().map(PathBuf::from).unwrap_or_default();
        let actions_stamp = crate::actions::stamp(&config_dir);
        let loaded = crate::actions::Actions::load(&config_dir, &cfg);
        let keychain = std::sync::Arc::new(crate::memory::Keychain);
        let memory = memory::AppMemory::new(&cfg_path, keychain, &cc.egui_ctx);

        Self {
            prompt_model: crate::ui::prompt::PromptModel::default(),
            cfg,
            cfg_path,
            state_path,
            state,
            provider: Some(provider),
            actions: loaded.actions,
            actions_stamp,
            actions_problem: loaded.problem,
            providers: Default::default(),
            templates,
            job_abort: None,
            glossary,
            glossary_path,
            quiet_terms: Default::default(),
            counted: Default::default(),
            glossary_malformed: std::sync::atomic::AtomicBool::new(false),
            runtime,
            hotkey_rx,
            hotkey_backlog: Default::default(),
            held_shortcut: Default::default(),
            captured_at: None,
            result_tx,
            result_rx,
            desktop_io,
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
            picker_focus: None,
            picker_starts_without_row: false,
            picker_search: Default::default(),
            dispatch_gen: 0,
            last_translation_at: None,
            size_confirm_seq: 0,
            review_window: None,
            judged: None,
            fits: None,
            after_glossary: None,
            after_memory: None,
            learning: None,
            reduced_motion,
            pending_preview: false,
            previous_app_pid: None,
            #[cfg(test)]
            activated_pids: Vec::new(),
            repaint_ctx: cc.egui_ctx.clone(),
            last_sent_visible: None,
            last_sent_on_top: Some(true),
            last_sent_size: None,
            displays: Vec::new(),
            desktop_work_area: None,
            settling: None,
            last_chrome: None,
            frame_insets: None,
            fullscreen_exit_at: None,
            quitting: false,
            native_close_pending: false,
            held: Vec::new(),
            next_held_id: 0,
            last_replaced: None,
            paste_hinted: std::collections::HashSet::new(),
            source_mark: held::ClipboardMark::default(),
            key_arming: keys::KeyArming::default(),
            key_rest: None,
            pending_commands: Vec::new(),
            input_view: None,
            last_focus: keys::FocusKind::Other,
            applied_theme,
            history_pending_delete: None,
            history_failed_delete: None,
            memory,
            screen: screen::ScreenState::new(std::sync::Arc::new(
                crate::screen_text::SystemScreenReader::new(
                    crate::platform::front::all_keys_are_up,
                )
                .for_window(crate::platform::front::OurWindow::of(cc)),
            )),
            startup_hotkeys: cfg_hotkeys,
            action_hotkeys: Default::default(),
        }
    }

    /// The one choke point every command passes through before its side
    /// effects: disarms the commit keys that are down (so a held key
    /// can't fire again here or in the next view) and collapses
    /// same-frame duplicates — `false` means another command already ran
    /// this pass and the caller must drop this one.
    pub(crate) fn execute(&mut self, ctx: &egui::Context) -> bool {
        self.key_arming.execute(ctx.cumulative_pass_nr())
    }

    /// `raw_input_hook` body: arm/disarm, then route window commands.
    pub(crate) fn preprocess_input(&mut self, raw_input: &mut egui::RawInput) {
        self.screen.correct_focus(raw_input);
        self.input_view = Some(self.app_state.label());
        self.drain_hotkey_releases();
        let now = self.key_arming.batch_arrives();
        let picker = matches!(
            self.app_state,
            AppState::Showing | AppState::ReadingScreen { .. }
        );
        self.key_rest = self.key_rest.take().filter(|_| picker);
        if let Some(rest) = &mut self.key_rest {
            let reader = &self.screen.reader;
            rest.follow(raw_input, self.last_focus, now, &|| reader.keys_released());
        }
        // It has to see what goes up in any case.
        self.key_arming.filter_at(&mut raw_input.events, now);
        if let Some(rest) = &self.key_rest {
            raw_input.events.retain(|event| !rest.drops(event));
        }
        if raw_input.events.iter().any(keys::is_click) {
            // The user is in this window now.
            self.key_rest = None;
        }
        if self.app_state.has_modal() {
            keys::strip_window_shortcuts(&mut raw_input.events);
        }
        if matches!(self.app_state, AppState::Showing) {
            let events = &mut raw_input.events;
            let search = &mut self.picker_search;
            if self
                .key_arming
                .hold_back_blind_keys(self.last_focus, events)
            {
                search.enter_again = true;
            } else if events.iter().any(keys::is_press) {
                search.enter_again = false;
            }
        }
        let routed = keys::route_keys(
            self.app_state.label(),
            self.last_focus,
            self.key_arming.ime_preedit(),
            &mut raw_input.events,
        );
        self.pending_commands.extend(routed);
    }

    /// Commands queued for the view being rendered (`render` already
    /// dropped those accepted by another view).
    fn take_commands(&mut self) -> Vec<keys::Command> {
        std::mem::take(&mut self.pending_commands)
            .into_iter()
            .map(|(_, c)| c)
            .collect()
    }

    /// Send `ViewportCommand::Visible` only when the value actually
    /// changes. See `last_sent_visible` for why unconditional sends are a
    /// CPU trap. All show/hide paths funnel through here so the cached
    /// value stays truthful.
    pub(super) fn set_window_visible(&mut self, ctx: &egui::Context, visible: bool) {
        if self.last_sent_visible == Some(visible) {
            return;
        }
        if visible {
            self.note_panels();
            // Size first, so the window never appears at a stale size.
            self.apply_window_size(ctx);
            self.settle_again();
        } else {
            self.screen.wants_focus(true);
        }
        self.last_sent_visible = Some(visible);
        ctx.send_viewport_cmd(ViewportCommand::Visible(visible));
    }

    /// Show the window and give it the keyboard, at once: the user has asked
    /// for it. Everything that does this goes through here.
    pub(super) fn bring_to_front(&mut self, ctx: &egui::Context) {
        self.key_rest = None;
        pure::reset_focus_loss_latch(&mut self.has_been_focused);
        let was_visible = self.last_sent_visible == Some(true);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        if was_visible {
            // That does nothing if the window counts as focused by mistake,
            // see `ScreenState::correct_focus`.
            self.screen.reader.take_focus();
        }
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
    fn snapshot_clipboard(&mut self) -> String {
        self.desktop_io.read_clipboard_text().unwrap_or_default()
    }

    /// Run the action at `position` (1-based) of the list on the picker's
    /// source. The mapping lives in `actions::Actions::prepare_row`; this
    /// method handles the state-machine transition.
    fn dispatch(&mut self, ctx: &egui::Context, position: u8) {
        let run = usize::from(position)
            .checked_sub(1)
            .and_then(|row| self.actions.prepare_row(row, &self.cfg));
        let run = match run {
            Some(Ok(run)) => run,
            Some(Err(unusable)) => {
                tracing::info!(position, "the action can't run");
                self.prompt_model.notice = Some(unusable.to_string());
                return;
            }
            None => {
                tracing::info!(position, "invalid slot ignored");
                return;
            }
        };
        if self.moved_under_picker(&run) {
            return;
        }
        if run.output == crate::actions::Output::Review {
            self.pending_preview = true;
        }
        // What was used last is recorded in `start_translation`, i.e. only
        // when a send is actually dispatched (B19): a size-confirm the
        // user cancels must not become the next default.
        match run.intent.clone() {
            pure::Intent::Translate {
                action,
                action_label,
                overlay_label,
            } => {
                let request = held::Request {
                    action,
                    action_label,
                    overlay_label,
                };
                if !self.pick_saved(ctx, position, &run, &request) {
                    let examples = self.announced_examples(position);
                    self.dispatch_translate(ctx, &run, request, examples);
                }
            }
            pure::Intent::EnterCustom => {
                // Checkbox value, or on when Shift was held.
                let review = std::mem::take(&mut self.pending_preview);
                self.enter_custom(run, review);
                tracing::info!(position, "entering custom prompt mode");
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
        window::EditorKind::of(&self.app_state).map(window::EditorKind::initial_size)
    }

    /// Override the initial AppState. Used by main.rs to land in
    /// `SetupWizard` instead of `Idle` on first launch.
    pub fn with_initial_state(mut self, state_kind: InitialState) -> Self {
        match state_kind {
            InitialState::Idle => {} // already the default
            InitialState::SetupWizard(model) => {
                let mut model = *model;
                self.seed_setup_file(&mut model);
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
        // Only the picker family returns focus: an inline job (or an
        // editor) never re-activates the app a picker was summoned from.
        self.forget_previous_app_if_replaced();
        self.app_state = AppState::Idle;
        self.set_window_visible(ctx, false);
        // Restore focus to the application the user was in before
        // clipt9n summoned its window (e.g. after a translation
        // completes or the user cancels).
        if let Some(pid) = self.previous_app_pid.take() {
            #[cfg(test)]
            self.activated_pids.push(pid);
            crate::platform::current().activate_pid(pid);
        }
    }

    /// The stored previous-app PID belongs to a picker session. Once
    /// another view replaced the picker (an editor, an inline job), it is
    /// stale: activating it later would yank focus to an unrelated app
    /// (and could skip an inline paste).
    pub(super) fn forget_previous_app_if_replaced(&mut self) {
        if !owns_previous_app(&self.app_state) {
            self.previous_app_pid = None;
        }
    }

    /// Stop the running translation worker, if any (see `job_abort`).
    pub(super) fn abort_job(&mut self) {
        if let Some((gen, handle)) = self.job_abort.take() {
            handle.abort();
            tracing::info!(gen, "translation worker aborted");
        }
    }

    fn copy_to_clipboard(&mut self, text: &str) -> Result<(), TranslateError> {
        self.desktop_io.write_clipboard(text)
    }

    /// `html`: the same text with its formatting.
    fn copy_formatted(&mut self, text: &str, html: Option<&str>) -> Result<(), TranslateError> {
        match html {
            Some(html) => self.desktop_io.write_clipboard_html(text, html),
            None => self.copy_to_clipboard(text),
        }
    }
}

/// States that belong to a picker session and hand focus back to the app
/// it was summoned from when they end. `Idle` keeps whatever is stored
/// until the next summon overwrites it.
fn owns_previous_app(state: &AppState) -> bool {
    !matches!(
        state,
        AppState::TranslatingInline { .. }
            | AppState::ShowingHistory { .. }
            | AppState::ShowingMemory {
                over_picker: false,
                ..
            }
            | AppState::ShowingGlossary { .. }
            | AppState::ShowingTemplates { .. }
            | AppState::SetupWizard { .. }
            | AppState::Settings { .. }
    )
}

fn wants_window(state: &AppState) -> bool {
    !matches!(
        state,
        AppState::Idle
            | AppState::TranslatingInline { visible: false, .. }
            | AppState::Translating { visible: false, .. }
            | AppState::ReadingScreen { visible: false, .. }
    )
}

impl eframe::App for ClipApp {
    /// Runs before every `ui` pass, and on its own while the window is
    /// hidden: eframe skips the UI pass for hidden windows, so everything
    /// that must react while the app sits in the tray (hotkeys, tray menu,
    /// translation outcomes, the window-visibility switch itself) lives
    /// here rather than in `ui`.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // First: everything below may show or size the window.
        self.note_displays(frame);
        if self.cfg.ui.theme != self.applied_theme {
            theme::install_with(ctx, theme::ThemePref::from_config(&self.cfg.ui.theme));
            self.applied_theme = self.cfg.ui.theme.clone();
        }
        // No periodic repaint here on purpose: the event loop sleeps until
        // woken. Every channel drained below has a producer that calls
        // `request_repaint()` after sending (hotkeys via
        // `install_hotkey_handler`, tray menu via `tray.rs`, translation
        // outcomes via `translation.rs`, screen texts via `screen.rs`, setup
        // checks and SIGHUP reloads via `repaint_ctx`). Add a wake alongside
        // any new producer rather than reinstating a poll — see
        // `repaint_ctx`.
        self.settle_history_delete(std::time::Instant::now());
        // Every native close is decided here first — this also runs while
        // the window is hidden or occluded, when no UI pass would.
        self.native_close_pending = false;
        self.intercept_native_close(ctx);
        // Blur first: a completion drained below must already see a
        // hidden job's `previous_app_pid` cleared (plan §5).
        self.handle_focus_change(ctx);
        self.drain_memory();
        self.drain_channels(ctx);
        self.drain_tray_events(ctx);
        self.register_some_hotkeys(ctx);
        self.forget_previous_app_if_replaced();
        // Refresh even when the window remains hidden. Tray actions (notably
        // glossary reload) must update their status in this same cycle.
        self.refresh_tray_status();

        let want_visible = wants_window(&self.app_state);
        if !want_visible || !ctx.input(|i| i.focused) {
            // No focused window, no composition in it.
            self.key_arming.reset_ime();
        }
        if want_visible {
            self.apply_window_size(ctx);
        }
        self.set_window_visible(ctx, want_visible);
        if let Some(after) = self.key_rest.as_ref().and_then(keys::KeyRest::next_pass) {
            ctx.request_repaint_after(after);
        }
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.preprocess_input(raw_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
    }
}

impl ClipApp {
    /// One UI pass (eframe's `ui`, minus the frame, so tests can drive it
    /// with `Context::run_ui`).
    pub(crate) fn render(&mut self, ui: &mut egui::Ui) {
        // Native close, for passes that didn't go through `logic` (tests);
        // idempotent when `logic` already handled it.
        self.intercept_native_close(ui.ctx());
        let view_before = self.app_state.label();
        // Commands accepted by another view (it changed between the
        // raw-input hook and this pass) are dropped.
        self.pending_commands
            .retain(|(view, _)| *view == view_before);
        // The same for the pass's own key, text and activation events: a
        // view that replaced the one they were typed in (e.g. Review
        // replacing Translating) never acts on them — and their keys
        // count as spent, so a held key doesn't act on its repeats either.
        if self
            .input_view
            .take()
            .is_some_and(|view| view != view_before)
        {
            ui.ctx()
                .input_mut(|i| i.events.retain(|e| !keys::is_view_input(e)));
            let _ = self.key_arming.spend_keys(ui.ctx().cumulative_pass_nr());
        }
        self.render_state(ui);
        // History closed (or was replaced) this pass: its pending delete
        // is final now, not at the next `logic`.
        self.settle_history_delete(std::time::Instant::now());
        if self.app_state.label() != view_before {
            // A view change is an executed command: a key still held from
            // it must not act on the next view (B14).
            let _ = self.execute(ui.ctx());
            // Whoever ran an action here is in this window now.
            self.key_rest = None;
        }
        // Queued commands never outlive the pass for their view.
        self.pending_commands.clear();
        self.native_close_pending = false;
        // An IME composition belongs to the field it started in.
        let window_focused = ui.ctx().input(|i| i.focused);
        let focused = ui.ctx().memory(|m| m.focused());
        self.key_arming.sync_ime_owner(
            focused,
            window_focused,
            self.app_state.label() != view_before,
        );
        let control_focused = focused.is_some() && !ui.ctx().text_edit_focused();
        self.key_arming.set_control_focused(control_focused);
        let in_field = ui.ctx().text_edit_focused();
        self.key_arming.typing.set_in_field(in_field);
        self.last_focus = match &self.app_state {
            AppState::ShowingHistory { model } => keys::FocusKind::History(model.focus),
            AppState::ShowingMemory { model, .. } => keys::FocusKind::History(model.focus),
            AppState::Showing
                if crate::ui::prompt::searchable(&self.prompt_model)
                    && self.prompt_model.is_armed() =>
            {
                keys::FocusKind::Picker {
                    searching: self.picker_search.is_active(),
                    field_focused: self.picker_search.field_focused,
                }
            }
            _ => keys::FocusKind::Other,
        };
    }

    fn render_state(&mut self, ui: &mut egui::Ui) {
        if !wants_window(&self.app_state) {
            // Idle: paint clean chrome.
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::palette(ui).surface))
                .show(ui, |_| {});
            return;
        }

        // Focus loss is handled in `logic()` (`handle_focus_change`), per
        // the §5 state table: pickers dismiss, editors and Custom stay, a
        // running job hides and keeps going, a Review/Problem goes "Later".

        // An editor without a native title bar (Linux) gets a drag strip
        // along its top edge, so it can be moved out of the way.
        if let Some(title) =
            window::drag_strip_title(&self.app_state, window::native_editor_chrome())
        {
            let full = ui.available_rect_before_wrap();
            let split = (full.top() + crate::ui::widgets::DRAG_STRIP_HEIGHT).min(full.bottom());
            let strip = egui::Rect::from_min_max(full.min, egui::pos2(full.right(), split));
            let below = egui::Rect::from_min_max(egui::pos2(full.left(), split), full.max);
            crate::ui::widgets::drag_strip(
                &mut ui.new_child(egui::UiBuilder::new().max_rect(strip)),
                title,
            );
            let mut body = ui.new_child(egui::UiBuilder::new().max_rect(below));
            self.render_view(&mut body);
            ui.advance_cursor_after_rect(full);
        } else {
            self.render_view(ui);
        }
        // A transition this frame resizes in this frame.
        if wants_window(&self.app_state) {
            self.apply_window_size(ui.ctx());
        }
    }

    /// Render the active state and process keyboard.
    fn render_view(&mut self, ui: &mut egui::Ui) {
        match std::mem::replace(&mut self.app_state, AppState::Idle) {
            AppState::Idle => {}
            AppState::TranslatingInline {
                gen,
                job,
                started_at,
                target,
                visible,
            } => self.update_translating_inline(ui, gen, job, started_at, target, visible),
            AppState::Showing => self.update_showing(ui),
            AppState::EnteringCustom { model } => self.update_entering_custom(ui, model),
            state @ AppState::ConfirmingSize { .. } => {
                self.app_state = state;
                self.update_confirming_size(ui);
            }
            AppState::Translating {
                gen,
                job,
                started_at,
                visible,
                retry_of,
            } => {
                self.update_translating(ui, gen, job, started_at, visible, retry_of);
            }
            AppState::ShowingHistory { model } => self.update_showing_history(ui, model),
            AppState::ShowingMemory { model, over_picker } => {
                self.update_showing_memory(ui, model, over_picker)
            }
            AppState::ShowingGlossary { model } => self.update_showing_glossary(ui, model),
            AppState::ShowingTemplates { model } => self.update_showing_templates(ui, model),
            AppState::SetupWizard { model } => self.update_setup_wizard(ui, model),
            AppState::Settings { model } => self.update_settings(ui, model),
            AppState::ShowingResult { item, banner } => {
                self.update_showing_result(ui, item, banner);
            }
            AppState::ShowingProblem { item, status } => {
                self.update_showing_problem(ui, item, status);
            }
            AppState::ShowingHeld {
                expanded,
                from_picker,
            } => self.update_showing_held(ui, expanded, from_picker),
            state @ AppState::ReadingScreen { .. } => {
                self.app_state = state;
                self.update_reading_screen(ui);
            }
            AppState::EditingSource { model } => self.update_editing_source(ui, model),
            AppState::ConfirmingQuit { model, running } => {
                self.update_confirming_quit(ui, model, running);
            }
            AppState::ConfirmingTrayHide { model } => {
                self.update_confirming_tray_hide(ui, model);
            }
        }
    }
}

#[cfg(test)]
mod focus_dismiss_tests {
    use super::held::{blur_action, BlurAction};
    use super::*;
    use crate::ui::prompt::SourceKind;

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
        let templates = AppState::ShowingTemplates {
            model: Box::new(crate::ui::templates::TemplatesModel::default()),
        };
        let history = AppState::ShowingHistory {
            model: crate::ui::history::HistoryModel::default(),
        };
        let memory = AppState::ShowingMemory {
            model: crate::ui::memory::MemoryModel::default(),
            over_picker: false,
        };
        for state in [&setup, &settings, &glossary, &templates, &history, &memory] {
            let action = blur_action(state, SourceKind::Clipboard);
            assert_eq!(action, BlurAction::Stay, "{}", state.label());
        }
        assert_eq!(
            blur_action(
                &AppState::EnteringCustom {
                    model: crate::ui::custom_prompt::CustomPromptModel::default(),
                },
                SourceKind::Clipboard
            ),
            BlurAction::Stay,
            "Custom is an editor: blur must not discard the draft"
        );
        assert_eq!(
            blur_action(&AppState::Showing, SourceKind::Clipboard),
            BlurAction::Dismiss
        );
    }
}
