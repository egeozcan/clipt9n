//! Shared test fixtures for the `app` sub-modules. A `ClipApp` has ~40
//! fields, most of them irrelevant to any single test; constructing one
//! per test module meant maintaining the same 60-line literal in
//! several places.

use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};

use super::AppState;
use crate::desktop_io::SelectionCheck;
use crate::hotkeys::HotkeyEvent;
use crate::platform::{Gestures, NativeWrite, SelectionRead};
use crate::screen_text::{ReadControl, ReadRequest, ScreenAccess, ScreenReader, ScreenText};

struct NoopProvider;

#[async_trait]
impl crate::llm::LlmProvider for NoopProvider {
    async fn complete(
        &self,
        _system: &str,
        _user: &str,
    ) -> Result<String, crate::error::TranslateError> {
        Ok(String::new())
    }
}

/// In-memory desktop: clipboard text + revision, scripted failures, and
/// a record of writes and pastes. Shared with the test through `Arc`.
#[derive(Debug)]
pub(super) struct FakeDesktop {
    /// `None` → reading fails (non-text / unreadable).
    pub(super) text: Option<String>,
    /// The same text as HTML.
    pub(super) html: Option<String>,
    /// What a clipboard without text is known to hold (`None` → it
    /// couldn't be read).
    pub(super) non_text: Option<crate::desktop_io::ClipboardPrint>,
    /// `None` → platform without a revision (contents comparison instead).
    pub(super) revision: Option<i64>,
    pub(super) fail_writes: bool,
    pub(super) writes: Vec<String>,
    pub(super) pastes: usize,
    pub(super) disposition: crate::desktop_io::PasteDisposition,
    /// What the synthetic copy of a selection puts on the clipboard
    /// (`None` → the copy does nothing, so capture fails).
    pub(super) selection: Option<String>,
    /// The HTML that comes with it
    pub(super) selection_html: Option<String>,
    /// What format inspection reports (`Platform::clipboard_is_plain`).
    pub(super) plain: Option<bool>,
    /// Another app's write landing during the copy delay
    /// (`Some(None)` → a non-text write).
    pub(super) concurrent_write: Option<Option<String>>,
    /// Clipboard restores done by selection capture.
    pub(super) restores: usize,
    /// Windows-shaped platform: the revision doesn't count writes, and
    /// capture attributes the copy by clipboard owner instead.
    pub(super) owner_attribution: bool,
    /// Process owning the foreground window (the copy target).
    pub(super) foreground_pid: Option<u32>,
    /// The focused control is another process'.
    pub(super) web_view_pid: Option<u32>,
    /// Process owning the clipboard.
    pub(super) owner_pid: Option<u32>,
    /// The copied-from app's copy lands late: only after the first
    /// clipboard read following the synthetic copy (so a concurrent
    /// foreign write is what that read sees).
    pub(super) late_selection: bool,
    /// The late copy, waiting for that first read.
    pub(super) pending_selection: Option<String>,
    /// Text/owner/revision can't be read as one snapshot (e.g. the
    /// sequence number moved during the read).
    pub(super) torn_read: bool,
    /// The copied-from app renders its text lazily: reading it (Windows
    /// `GetClipboardData` → `WM_RENDERFORMAT`) advances the revision, and
    /// the platform reports the revision *after* that render.
    pub(super) delayed_render: bool,
    /// The clipboard *before* the copy holds delayed-rendered text: the
    /// first read of it renders it and advances the revision once.
    pub(super) initial_delayed_render: bool,
    /// How often the app pressed the copy keys.
    pub(super) captures: usize,
    /// What the last selection was read for.
    pub(super) purpose: Option<crate::desktop_io::CapturePurpose>,
    /// The shortcut the system sees when the app next presses its copy or
    /// paste keys, while the user still holds modifiers.
    pub(super) fires: Option<(crossbeam_channel::Sender<HotkeyEvent>, u32)>,
    /// What the OS says is selected.
    pub(super) native: SelectionRead,
    pub(super) gestures: Gestures,
    /// What replacing in place, and the check before a paste, answer.
    pub(super) native_write: NativeWrite,
    /// The text that was to be put in place.
    pub(super) offered_in_place: Option<String>,
    pub(super) check: SelectionCheck,
    /// The check copies the selection and puts the clipboard back.
    pub(super) check_copies: bool,
    /// Another app's copy that lands during the check.
    pub(super) copy_during_check: Option<String>,
    /// Calls that touch the selection, in order.
    pub(super) calls: Vec<&'static str>,
}

impl Default for FakeDesktop {
    fn default() -> Self {
        Self {
            text: Some(String::new()),
            html: None,
            non_text: None,
            revision: Some(1),
            fail_writes: false,
            writes: Vec::new(),
            pastes: 0,
            disposition: crate::desktop_io::PasteDisposition::Sent,
            selection: None,
            selection_html: None,
            plain: Some(true),
            concurrent_write: None,
            restores: 0,
            owner_attribution: false,
            foreground_pid: Some(41),
            web_view_pid: None,
            owner_pid: None,
            late_selection: false,
            pending_selection: None,
            torn_read: false,
            delayed_render: false,
            initial_delayed_render: false,
            captures: 0,
            fires: None,
            native: SelectionRead::Unavailable,
            gestures: Gestures::CopyAndPaste,
            native_write: NativeWrite::NotWritten,
            offered_in_place: None,
            check: SelectionCheck::Same,
            check_copies: false,
            copy_during_check: None,
            purpose: None,
            calls: Vec::new(),
        }
    }
}

impl FakeDesktop {
    /// Another app copied something: new text, revision bumped.
    pub(super) fn external_copy(&mut self, text: &str) {
        self.text = Some(text.to_string());
        self.html = None;
        self.revision = self.revision.map(|r| r + 1);
    }

    /// The app pressed keys itself. What that sets off is reported to the
    /// handler in `main.rs`, which passes on only what the user pressed.
    fn own_keys(&mut self) {
        if let Some((system, id)) = self.fires.take() {
            if crate::desktop_io::may_be_own_keystroke(id) {
                return;
            }
            // X11 is only asked every 50 ms, so it can come after the end
            // of the capture.
            let at = Instant::now() + Duration::from_millis(50);
            for state in [HotKeyState::Pressed, HotKeyState::Released] {
                let event = GlobalHotKeyEvent { id, state };
                system.send(HotkeyEvent { event, at }).unwrap();
            }
        }
    }

    /// A late copy by the copied-from app lands now.
    fn land_late_selection(&mut self) {
        if let Some(selection) = self.pending_selection.take() {
            self.external_copy(&selection);
            self.html = self.selection_html.clone();
            self.owner_pid = self.web_view_pid.or(self.foreground_pid);
        }
    }
}

pub(super) struct FakeDesktopIo(pub(super) Arc<Mutex<FakeDesktop>>);

/// Clipboard + platform view of a [`FakeDesktop`] for
/// `desktop_io::capture_with`.
struct FakeCapture(Arc<Mutex<FakeDesktop>>);

impl FakeDesktop {
    /// Reading the pre-copy text renders it once if it was delayed.
    fn materialize_initial(&mut self) {
        if std::mem::take(&mut self.initial_delayed_render) {
            self.revision = self.revision.map(|r| r + 1);
        }
    }
}

impl crate::desktop_io::DesktopClipboard for FakeCapture {
    fn snapshot(
        &mut self,
    ) -> Result<crate::desktop_io::ClipboardContents, crate::error::TranslateError> {
        let mut d = self.0.lock().unwrap();
        d.materialize_initial();
        Ok(match d.text.clone() {
            Some(text) => crate::desktop_io::ClipboardContents::Text(text),
            None => crate::desktop_io::ClipboardContents::Empty,
        })
    }

    fn read_copied_text(&mut self) -> Result<String, crate::error::TranslateError> {
        let mut d = self.0.lock().unwrap();
        let read = d
            .text
            .clone()
            .ok_or(crate::error::TranslateError::EmptyOrNonTextClipboard);
        d.land_late_selection();
        read
    }

    fn read_copied_html(&mut self) -> crate::platform::CopiedHtml {
        match self.0.lock().unwrap().html.clone() {
            Some(html) => crate::platform::CopiedHtml::Html(html),
            None => crate::platform::CopiedHtml::None,
        }
    }

    fn restore(
        &mut self,
        contents: crate::desktop_io::ClipboardContents,
    ) -> Result<(), crate::error::TranslateError> {
        let mut d = self.0.lock().unwrap();
        d.restores += 1;
        let text = match contents {
            crate::desktop_io::ClipboardContents::Text(text) => Some(text),
            _ => None,
        };
        d.text = text;
        d.html = None;
        d.revision = d.revision.map(|r| r + 1);
        Ok(())
    }

    fn write_text(&mut self, text: &str) -> Result<(), crate::error::TranslateError> {
        self.0.lock().unwrap().external_copy(text);
        Ok(())
    }
}

impl crate::platform::Platform for FakeCapture {
    fn read_selection(&self) -> SelectionRead {
        self.0.lock().unwrap().native.clone()
    }

    fn gestures(&self) -> Gestures {
        self.0.lock().unwrap().gestures
    }

    fn copy_selection_to_clipboard(&self) -> Result<(), crate::error::TranslateError> {
        let mut d = self.0.lock().unwrap();
        d.captures += 1;
        d.own_keys();
        if d.late_selection {
            d.pending_selection = d.selection.clone();
        } else if let Some(selection) = d.selection.clone() {
            d.external_copy(&selection);
            d.html = d.selection_html.clone();
            d.owner_pid = d.web_view_pid.or(d.foreground_pid);
        }
        if let Some(write) = d.concurrent_write.clone() {
            d.owner_pid = Some(999);
            match write {
                Some(text) => d.external_copy(&text),
                None => {
                    d.text = None;
                    d.html = None;
                    d.revision = d.revision.map(|r| r + 1);
                }
            }
        }
        Ok(())
    }

    fn paste_from_clipboard(&self) -> Result<(), crate::error::TranslateError> {
        let mut d = self.0.lock().unwrap();
        d.pastes += 1;
        d.own_keys();
        Ok(())
    }

    fn clipboard_revision(&self) -> Option<i64> {
        self.0.lock().unwrap().revision
    }

    fn clipboard_is_plain(&self) -> Option<bool> {
        self.0.lock().unwrap().plain
    }

    fn clipboard_revision_counts_writes(&self) -> bool {
        !self.0.lock().unwrap().owner_attribution
    }

    fn clipboard_owner_attribution(&self) -> bool {
        self.0.lock().unwrap().owner_attribution
    }

    fn copy_target_processes(&self) -> Vec<u32> {
        let d = self.0.lock().unwrap();
        d.foreground_pid.into_iter().chain(d.web_view_pid).collect()
    }

    fn clipboard_owner_process(&self) -> Option<u32> {
        self.0.lock().unwrap().owner_pid
    }

    fn read_attributed_clipboard_text(
        &self,
        _with_html: bool,
    ) -> Option<crate::platform::AttributedClipboardText> {
        let mut d = self.0.lock().unwrap();
        if d.delayed_render {
            d.revision = d.revision.map(|r| r + 1);
        }
        let snapshot = (!d.torn_read).then(|| crate::platform::AttributedClipboardText {
            text: d.text.clone(),
            html: match d.html.clone() {
                Some(html) => crate::platform::CopiedHtml::Html(html),
                None => crate::platform::CopiedHtml::None,
            },
            owner: d.owner_pid,
            revision: d.revision.unwrap_or_default(),
        });
        d.land_late_selection();
        snapshot
    }

    fn read_clipboard_baseline(&self) -> Option<crate::platform::ClipboardBaseline> {
        let mut d = self.0.lock().unwrap();
        // One locked snapshot: the revision is the one after rendering.
        d.materialize_initial();
        (!d.torn_read).then(|| crate::platform::ClipboardBaseline {
            plain: d.plain != Some(false),
            text: d.text.clone(),
            owner: d.owner_pid,
            revision: d.revision.unwrap_or_default(),
        })
    }

    fn active_destination_identity(&self) -> Option<crate::platform::DestinationIdentity> {
        Some(crate::platform::DestinationIdentity::for_test(41, 7))
    }
}

impl crate::desktop_io::DesktopIo for FakeDesktopIo {
    fn capture_selection(
        &mut self,
        purpose: crate::desktop_io::CapturePurpose,
        copy_delay: Duration,
    ) -> Result<crate::desktop_io::SelectionSnapshot, crate::error::TranslateError> {
        self.0.lock().unwrap().purpose = Some(purpose);
        // The production capture logic, over the in-memory clipboard.
        crate::desktop_io::capture_with(
            || Ok(FakeCapture(Arc::clone(&self.0))),
            &FakeCapture(Arc::clone(&self.0)),
            purpose,
            crate::state::SelectionMode::Auto,
            copy_delay,
        )
    }

    fn write_selection(
        &mut self,
        _target: &crate::desktop_io::DesktopTarget,
        _source: &str,
        result: &str,
    ) -> NativeWrite {
        let mut d = self.0.lock().unwrap();
        d.calls.push("write");
        d.offered_in_place = Some(result.to_string());
        d.native_write
    }

    fn check_selection(
        &mut self,
        _target: &crate::desktop_io::DesktopTarget,
        _source: &str,
        _copy_delay: Duration,
    ) -> crate::desktop_io::Checked {
        let mut d = self.0.lock().unwrap();
        d.calls.push("check");
        let put_back_at = d.check_copies.then(|| {
            // Its copy, then what was there before.
            d.revision = d.revision.map(|revision| revision + 2);
            d.revision
        });
        if let Some(text) = d.copy_during_check.take() {
            d.external_copy(&text);
        }
        crate::desktop_io::Checked {
            selection: d.check,
            put_back_at: put_back_at.flatten(),
        }
    }

    fn write_clipboard(&mut self, text: &str) -> Result<(), crate::error::TranslateError> {
        let mut d = self.0.lock().unwrap();
        if d.fail_writes {
            return Err(crate::error::TranslateError::InvalidClipboard(
                "writing text to clipboard: denied".into(),
            ));
        }
        d.writes.push(text.to_string());
        d.external_copy(text);
        Ok(())
    }

    fn write_clipboard_html(
        &mut self,
        text: &str,
        html: &str,
    ) -> Result<(), crate::error::TranslateError> {
        self.write_clipboard(text)?;
        self.0.lock().unwrap().html = Some(html.to_string());
        Ok(())
    }

    fn read_clipboard_text(&mut self) -> Result<String, crate::error::TranslateError> {
        self.0
            .lock()
            .unwrap()
            .text
            .clone()
            .ok_or(crate::error::TranslateError::EmptyOrNonTextClipboard)
    }

    fn clipboard_revision(&self) -> Option<i64> {
        self.0.lock().unwrap().revision
    }

    fn clipboard_print(&mut self) -> Option<crate::desktop_io::ClipboardPrint> {
        let d = self.0.lock().unwrap();
        match &d.text {
            Some(text) => Some(crate::desktop_io::ClipboardPrint::Text(text.clone())),
            None => d.non_text.clone(),
        }
    }

    fn paste_if_target_current(
        &mut self,
        _target: &crate::desktop_io::DesktopTarget,
        _source: &str,
        written: Option<i64>,
    ) -> Result<crate::desktop_io::PasteDisposition, crate::error::TranslateError> {
        use crate::desktop_io::PasteDisposition::{Confirmed, NotAccepted, Sent};
        let mut d = self.0.lock().unwrap();
        d.calls.push("paste");
        assert_eq!(written, d.revision, "the one after the result was written");
        let disposition = d.disposition;
        drop(d);
        if matches!(disposition, Sent | Confirmed | NotAccepted) {
            // Sent as in production.
            let platform = FakeCapture(Arc::clone(&self.0));
            let here = crate::desktop_io::DesktopTarget::for_test(41, 7);
            crate::desktop_io::paste_if_target_current_with(&platform, &here, written)?;
        }
        Ok(disposition)
    }
}

/// What a [`FakeReader`] answers, and what it was asked.
#[derive(Default)]
pub(super) struct FakeScreen {
    /// macOS without the permission.
    pub(super) no_access: bool,
    /// Outcomes of the next readings. Without one, the user is still choosing
    /// the area until the reading is cancelled.
    pub(super) results:
        std::collections::VecDeque<Result<ScreenText, crate::screen_text::ScreenTextError>>,
    pub(super) requests: Vec<ReadRequest>,
    /// Readings that were cancelled while the user was choosing.
    pub(super) stopped: usize,
    pub(super) asked_for_access: usize,
    pub(super) opened_languages: usize,
    /// The window in front, if the system tells.
    pub(super) front: Option<u64>,
    /// Keys are down that our window doesn't know of.
    pub(super) keys_down: bool,
    /// What was last asked for our window; at first it gets the focus.
    pub(super) shown_without_focus: bool,
    /// How often our visible window was given the focus.
    pub(super) took_focus: usize,
    /// Whether our window is in front, whatever the frames say.
    pub(super) in_front: Option<bool>,
}

#[derive(Clone, Default)]
pub(super) struct FakeReader(pub(super) Arc<Mutex<FakeScreen>>);

impl ScreenReader for FakeReader {
    fn access(&self) -> ScreenAccess {
        if self.0.lock().unwrap().no_access {
            ScreenAccess::Missing
        } else {
            ScreenAccess::Allowed
        }
    }

    fn request_access(&self) {
        self.0.lock().unwrap().asked_for_access += 1;
    }

    fn open_language_settings(&self) -> Result<(), crate::error::TranslateError> {
        self.0.lock().unwrap().opened_languages += 1;
        Ok(())
    }

    fn front_window(&self) -> Option<u64> {
        self.0.lock().unwrap().front
    }

    fn wants_focus(&self, wants: bool) {
        self.0.lock().unwrap().shown_without_focus = !wants;
    }

    fn take_focus(&self) {
        self.0.lock().unwrap().took_focus += 1;
    }

    fn is_in_front(&self) -> Option<bool> {
        self.0.lock().unwrap().in_front
    }

    fn keys_released(&self) -> bool {
        !self.0.lock().unwrap().keys_down
    }

    fn read(
        &self,
        request: &ReadRequest,
        control: &ReadControl,
    ) -> Result<ScreenText, crate::screen_text::ScreenTextError> {
        let next = {
            let mut fake = self.0.lock().unwrap();
            fake.requests.push(request.clone());
            fake.results.pop_front()
        };
        if let Some(result) = next {
            if result != Err(crate::screen_text::ScreenTextError::Cancelled) {
                control.captured();
            }
            return result;
        }
        while !control.is_cancelled() {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.0.lock().unwrap().stopped += 1;
        Err(crate::screen_text::ScreenTextError::Cancelled)
    }
}

/// `test_app` with a [`FakeDesktop`] installed; returns the shared handle.
pub(super) fn test_app_with_desktop(
    glossary_path: PathBuf,
) -> (super::ClipApp, Arc<Mutex<FakeDesktop>>) {
    let desktop = Arc::new(Mutex::new(FakeDesktop::default()));
    let mut app = test_app(glossary_path);
    app.desktop_io = Box::new(FakeDesktopIo(Arc::clone(&desktop)));
    (app, desktop)
}

/// A `ClipApp` wired to inert doubles, with its glossary rooted at
/// `glossary_path`. Sibling paths (config.toml, state.toml) are derived
/// from it, so a single `tempdir` gives a test a complete config dir.
pub(super) fn test_app(glossary_path: PathBuf) -> super::ClipApp {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (_hotkey_tx, hotkey_rx) = crossbeam_channel::unbounded();
    let (result_tx, result_rx) = mpsc::channel();
    let (_reload_tx, glossary_reload_rx) = crossbeam_channel::unbounded();
    let (setup_check_tx, setup_check_rx) = mpsc::channel();
    let state_path = glossary_path.with_file_name("state.toml");
    let memory = super::memory::AppMemory::new(
        &glossary_path,
        Arc::new(crate::memory::Keychain),
        &egui::Context::default(),
    );

    super::ClipApp {
        cfg: crate::config::Config::default(),
        cfg_path: glossary_path.with_file_name("config.toml"),
        state_path,
        state: crate::state::State::default(),
        provider: Some(Arc::new(NoopProvider)),
        actions: crate::actions::Actions::standard(),
        actions_stamp: None,
        actions_problem: None,
        providers: Default::default(),
        templates: Arc::new(crate::llm::templates::Templates::built_in()),
        job_abort: None,
        glossary: Arc::new(RwLock::new(crate::glossary::Glossary::empty())),
        glossary_path,
        quiet_terms: Default::default(),
        counted: Default::default(),
        glossary_malformed: std::sync::atomic::AtomicBool::new(true),
        runtime,
        hotkey_rx,
        hotkey_backlog: Default::default(),
        held_shortcut: Default::default(),
        captured_at: None,
        result_tx,
        result_rx,
        // Never the real clipboard in tests.
        desktop_io: Box::new(FakeDesktopIo(Arc::new(Mutex::new(FakeDesktop::default())))),
        glossary_reload_rx,
        history: None,
        history_disabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        startup_hotkeys: crate::config::HotkeyConfig::default(),
        // Never the real screen in tests.
        screen: super::screen::ScreenState::new(Arc::new(FakeReader::default())),
        action_hotkeys: Default::default(),
        history_warned: std::sync::atomic::AtomicBool::new(false),
        secrets: Box::new(crate::secrets::EnvSecrets::new("CLIPT9N_TEST_KEY")),
        tray: None,
        tray_status_observer: None,
        setup_check_tx,
        setup_check_rx,
        setup_verification_gen: 0,
        accessibility_revoked: false,
        hotkey_in_use: false,
        prompt_hotkey_id: None,
        history_hotkey_id: None,
        selection_hotkey_id: None,
        replace_hotkey_id: None,
        app_state: AppState::Idle,
        prompt_model: crate::ui::prompt::PromptModel::default(),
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
        reduced_motion: false,
        pending_preview: false,
        previous_app_pid: None,
        activated_pids: Vec::new(),
        repaint_ctx: egui::Context::default(),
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
        source_mark: super::held::ClipboardMark::default(),
        key_arming: super::keys::KeyArming::default(),
        key_rest: None,
        pending_commands: Vec::new(),
        input_view: None,
        last_focus: super::keys::FocusKind::Other,
        applied_theme: "system".into(),
        history_pending_delete: None,
        history_failed_delete: None,
        memory,
    }
}
