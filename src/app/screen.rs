//! Reading text from the screen: starting it, following it, and what happens
//! to the text while it waits in the picker.
//!
//! [`ScreenReader::read`] is called in one place, [`ClipApp::translate_from_screen`],
//! and only a command of the user leads there.
//!
//! A screen text exists nowhere else, so it stays when the user clicks into
//! another window. But in the picker a digit sends: an old text must not be in
//! the way when the user asks for a new one. As long as it hasn't been edited it
//! *rests*, and the other shortcuts pass it by.
//!
//! A reading takes its time, and the user may have gone on elsewhere when it
//! ends. Then the window opens without taking the focus, and what is still
//! typed for another app does nothing in it ([`KeyRest`]).
//!
//! [`ClipApp::translate_from_screen`]: super::ClipApp::translate_from_screen

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use super::held::{ClipboardMark, Job};
use super::keys::KeyRest;
use super::{pure, AppState};
use crate::actions::Item;
use crate::desktop_io::ClipboardPrint;
use crate::platform::screen::SYSTEM;
use crate::screen_text::{
    languages, ReadControl, ReadRequest, ScreenAccess, ScreenAction, ScreenProblem, ScreenReader,
    ScreenText, ScreenTextError, Stage, System,
};
use crate::ui::prompt::{PromptModel, SourceKind};
use crate::ui::screen_text::{draw_editor, SourceEditModel};
use crate::ui::widgets;

/// Most texts are read before this; a window that only flashes helps nobody.
pub(super) const PROGRESS_AFTER: Duration = Duration::from_millis(800);
/// Our window and the tray menu need a moment to leave the screen, or they
/// would be in the picture. Windows fades the clicked entry of a menu out.
const SETTLE: Duration = Duration::from_millis(match SYSTEM {
    System::Windows => 400,
    System::Linux | System::MacOs => 200,
});
/// Between two looks at the keys. A quick press lasts about 50 ms.
const KEYS_POLL: Duration = Duration::from_millis(20);
/// How long quitting waits for the capture tool and its temporary file.
const QUIT_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ReadPhase {
    /// The user is choosing the area.
    Selecting,
    /// The picture is taken. A copy made after `mark` is the user's and is
    /// not overwritten by the result.
    Reading { since: Instant, mark: ClipboardMark },
}

#[derive(Debug)]
pub(super) enum ReadStep {
    /// The user has chosen an area. The window in front right then.
    Captured(Option<u64>),
    /// A key went down after that. All were still up at this time.
    Typing(Instant),
    Done(Result<ScreenText, ScreenTextError>),
}

/// The running worker.
struct Worker {
    cancelled: Arc<AtomicBool>,
    /// Closed when the worker has ended.
    ended: mpsc::Receiver<()>,
}

/// Everything the app keeps for reading from the screen.
pub(super) struct ScreenState {
    pub(super) reader: Arc<dyn ScreenReader>,
    pub(super) tx: mpsc::Sender<(u64, ReadStep)>,
    rx: mpsc::Receiver<(u64, ReadStep)>,
    /// Number of the latest reading. Steps of earlier ones are dropped.
    gen: u64,
    worker: Option<Worker>,
    /// macOS was asked for access in this run. Its answer can stay "no" until
    /// the app is opened again, so from then on clipt9n just tries.
    access_asked: bool,
    /// What was in front when the reading was asked for and at the end of the
    /// drag, as far as the system tells.
    fronts: Vec<u64>,
    /// The system was told not to give our window the focus.
    without_focus: bool,
    /// When a key went down since the end of the drag, in whatever window.
    typed: Option<Instant>,
    /// When a shortcut of clipt9n was pressed or let go.
    shortcut: Option<Instant>,
}

impl ScreenState {
    pub(super) fn new(reader: Arc<dyn ScreenReader>) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            reader,
            tx,
            rx,
            gen: 0,
            worker: None,
            access_asked: false,
            fronts: Vec::new(),
            without_focus: false,
            typed: None,
            shortcut: None,
        }
    }

    /// Whoever presses a shortcut of clipt9n isn't typing for another app.
    pub(super) fn shortcut_used(&mut self, at: Instant) {
        self.shortcut = self.shortcut.max(Some(at));
    }

    /// Whether the user has typed since the end of the drag. The keys of a
    /// shortcut are seen as well, before or after the shortcut is reported.
    fn is_typing(&self) -> bool {
        self.typed > self.shortcut
    }

    /// Whether our window gets the focus when it is shown next.
    pub(super) fn wants_focus(&mut self, wants: bool) {
        if self.without_focus == wants {
            self.without_focus = !wants;
            self.reader.wants_focus(wants);
        }
    }

    /// Take back a focus that our window doesn't have. On X11 a window that
    /// was hidden can count as focused in winit, and nothing corrects that if
    /// it is shown again without the focus.
    pub(super) fn correct_focus(&mut self, input: &mut egui::RawInput) {
        if !(self.without_focus && input.focused) {
            return;
        }
        match self.reader.is_in_front() {
            Some(true) => self.wants_focus(true),
            Some(false) => input.focused = false,
            None => {}
        }
    }

    /// The worker stops at the next opportunity; what it still says is stale.
    fn cancel(&mut self) {
        if let Some(worker) = &self.worker {
            worker.cancelled.store(true, Ordering::Release);
        }
        self.gen += 1;
    }

    /// Stop and give the worker time to remove what it left on disk.
    pub(super) fn quit(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.ended.recv_timeout(QUIT_WAIT);
        }
    }
}

/// Wait until a key goes down or the reading has `ended`. Who presses one
/// while there is no window of ours is typing for another app. A key that is
/// down from the start may have ended the selection. Returns when all were
/// last up.
pub(super) fn goes_down(all_up: &mut dyn FnMut() -> bool, ended: &AtomicBool) -> Option<Instant> {
    let mut were_up = None;
    while !ended.load(Ordering::Acquire) {
        let now = Instant::now();
        if all_up() {
            were_up = Some(now);
        } else if were_up.is_some() {
            return were_up;
        }
        std::thread::sleep(KEYS_POLL);
    }
    None
}

impl PromptModel {
    /// The picker shows a text from the screen, or why there is none.
    pub(super) fn is_from_screen(&self) -> bool {
        self.source_kind == SourceKind::Screen || self.screen_problem.is_some()
    }

    /// Another source takes the place of the screen text.
    pub(super) fn forget_screen(&mut self) {
        self.screen_problem = None;
        self.source_note = None;
        self.screen_hint = false;
        self.source_edited = false;
        if self.source_kind == SourceKind::Screen {
            self.source_kind = SourceKind::default();
        }
    }

    /// The source kind for [`super::held::blur_action`]: a message about the
    /// screen stays open too, while the user follows its advice elsewhere.
    pub(super) fn blur_kind(&self) -> SourceKind {
        if self.is_from_screen() {
            SourceKind::Screen
        } else {
            self.source_kind
        }
    }
}

impl super::ClipApp {
    // ------------------------------------------------------------------
    // Reading
    // ------------------------------------------------------------------

    /// **Translate from screen…**: the user drags over an area, and its text
    /// opens in the picker.
    pub(super) fn translate_from_screen(&mut self, ctx: &egui::Context, from_shortcut: bool) {
        let from_idle = matches!(self.app_state, AppState::Idle);
        let makes_way = from_idle
            || self.screen_source_rests()
            || (matches!(self.app_state, AppState::Showing) && !self.prompt_model.source_edited);
        if matches!(self.app_state, AppState::ReadingScreen { .. }) {
            // A held shortcut repeats on X11.
            return;
        }
        if !makes_way {
            self.summon(ctx, |_| {});
            return;
        }
        // The app to go back to. With the focus in our own window it is known
        // already, and the system would answer clipt9n.
        let ours = self.window_has_focus(ctx);
        if !ours {
            self.capture_previous_app();
        }
        let reader = Arc::clone(&self.screen.reader);
        let back_to_picker = !from_idle && !self.prompt_model.clipboard_text.is_empty();
        if !self.screen.access_asked && reader.access() == ScreenAccess::Missing {
            self.set_screen_problem(&ScreenTextError::NoAccess, back_to_picker);
            self.show_window_with_current_prompt_text(ctx);
            return;
        }
        // Whatever was typed, now the user is about to drag.
        self.key_rest = None;
        self.screen.typed = None;
        self.screen.fronts.clear();
        if !ours {
            self.screen.fronts.extend(reader.front_window());
        }

        let was_visible = self.last_sent_visible == Some(true);
        let request = ReadRequest {
            preferred: self.preferred_languages(),
            scale: ctx.native_pixels_per_point().unwrap_or(1.0),
            from_shortcut,
            settle: if was_visible || !from_shortcut {
                SETTLE
            } else {
                Duration::ZERO
            },
        };
        self.screen.cancel();
        let gen = self.screen.gen;
        self.app_state = AppState::ReadingScreen {
            gen,
            phase: ReadPhase::Selecting,
            visible: false,
            back_to_picker,
            had_focus: ours,
        };
        self.set_window_visible(ctx, false);

        let cancelled = Arc::new(AtomicBool::new(false));
        let (running, ended) = mpsc::channel::<()>();
        self.screen.worker = Some(Worker {
            cancelled: Arc::clone(&cancelled),
            ended,
        });
        let send = {
            let (tx, ctx) = (self.screen.tx.clone(), self.repaint_ctx.clone());
            move |step| {
                let _ = tx.send((gen, step));
                ctx.request_repaint();
            }
        };
        let ended = Arc::new(AtomicBool::new(false));
        let control = ReadControl::new(cancelled, {
            let (send, reader, ended) = (send.clone(), Arc::clone(&reader), Arc::clone(&ended));
            move || {
                // Asked here: until the app looks, the user can have clicked
                // elsewhere.
                send(ReadStep::Captured(reader.front_window()));
                let (send, reader, ended) = (send.clone(), Arc::clone(&reader), Arc::clone(&ended));
                let watch = move || {
                    while let Some(up) = goes_down(&mut || reader.keys_released(), &ended) {
                        send(ReadStep::Typing(up));
                    }
                };
                let thread = std::thread::Builder::new().name("clipt9n-keys".into());
                if let Err(error) = thread.spawn(watch) {
                    tracing::warn!(%error, "nobody looks whether the user types");
                }
            }
        });
        // A plain thread: quitting would wait for a blocking task of the
        // runtime.
        let work = move || {
            let _running = running;
            let read = catch_unwind(AssertUnwindSafe(|| reader.read(&request, &control)));
            let result = read.unwrap_or_else(|_| {
                tracing::error!("reading from the screen panicked");
                Err(ScreenTextError::Failed(Stage::Recognise))
            });
            ended.store(true, Ordering::Release);
            // The reader may hold a file or a tool; let go before telling.
            drop(control);
            drop(reader);
            send(ReadStep::Done(result));
        };
        let thread = std::thread::Builder::new().name("clipt9n-screen".into());
        if let Err(e) = thread.spawn(work) {
            tracing::error!(error = %e, "starting the screen reader failed");
            self.screen.worker = None;
            let step = ReadStep::Done(Err(ScreenTextError::Failed(Stage::Capture)));
            let _ = self.screen.tx.send((gen, step));
        }
    }

    /// Languages to look for first: those of the actions in the picker.
    fn preferred_languages(&self) -> Vec<String> {
        let entries = self.actions.rows.iter().filter_map(Item::ok);
        let tags = entries.filter_map(|entry| entry.code(&self.cfg));
        let mut codes: Vec<String> = Vec::new();
        for code in tags.filter_map(languages::from_tag) {
            if !codes.iter().any(|c| c == code) {
                codes.push(code.to_string());
            }
        }
        codes
    }

    /// Take in what the worker says, and show the progress window when the
    /// reading takes long. Runs in every pass, with `now` as the time.
    pub(super) fn follow_screen_read(&mut self, ctx: &egui::Context, now: Instant) {
        while let Ok((gen, step)) = self.screen.rx.try_recv() {
            let AppState::ReadingScreen {
                gen: current,
                phase,
                ..
            } = &self.app_state
            else {
                continue;
            };
            if gen != *current {
                continue;
            }
            let phase = phase.clone();
            match step {
                ReadStep::Typing(up) => self.screen.typed = Some(up),
                ReadStep::Captured(front) => {
                    let mark = self.capture_clipboard_mark();
                    self.screen.fronts.extend(front);
                    if let AppState::ReadingScreen { phase, .. } = &mut self.app_state {
                        *phase = ReadPhase::Reading { since: now, mark };
                    }
                }
                ReadStep::Done(result) => self.finish_screen_read(ctx, result, phase, now),
            }
        }
        let AppState::ReadingScreen {
            phase: ReadPhase::Reading { since, .. },
            visible: false,
            ..
        } = &self.app_state
        else {
            return;
        };
        let waited = now.saturating_duration_since(*since);
        if waited < PROGRESS_AFTER {
            ctx.request_repaint_after(PROGRESS_AFTER - waited);
            return;
        }
        let moved_on = self.user_moved_on(ctx);
        if let AppState::ReadingScreen {
            visible, had_focus, ..
        } = &mut self.app_state
        {
            *visible = true;
            // Whoever cancels in the window has the focus there, so it has to
            // be given back.
            *had_focus = true;
        }
        self.appear(ctx, moved_on);
    }

    /// Whether the user has gone on elsewhere since the end of the drag: left
    /// the progress window, or another window is in front. `false` if the
    /// system doesn't tell.
    fn user_moved_on(&self, ctx: &egui::Context) -> bool {
        if matches!(
            self.app_state,
            AppState::ReadingScreen { visible: true, .. }
        ) {
            if ctx.input(|i| i.focused) {
                return false;
            }
            if self.has_been_focused {
                return true;
            }
        }
        let before = &self.screen.fronts;
        let front = self.screen.reader.front_window();
        front.is_some_and(|front| !before.is_empty() && !before.contains(&front))
    }

    /// Show the window because a reading goes on or has ended, not because
    /// the user asks for it now.
    fn appear(&mut self, ctx: &egui::Context, moved_on: bool) {
        // Also in the progress window. Asking for the focus forgets that.
        let typing = self.key_rest.as_ref().is_some_and(KeyRest::is_typing);
        if moved_on {
            // Closing it leads back to where the user is now.
            self.capture_previous_app();
            pure::reset_focus_loss_latch(&mut self.has_been_focused);
            self.screen.wants_focus(false);
            self.set_window_visible(ctx, true);
        } else {
            self.bring_to_front(ctx);
        }
        self.rest_keys(typing || self.screen.is_typing());
    }

    /// The window opens by itself: the keyboard does nothing at first.
    /// `typing`: the user is known to type for another app.
    fn rest_keys(&mut self, typing: bool) {
        self.key_rest = Some(KeyRest::new(typing));
        // The shortcut that started this was long ago.
        self.key_arming.late_focus.settled();
    }

    fn finish_screen_read(
        &mut self,
        ctx: &egui::Context,
        result: Result<ScreenText, ScreenTextError>,
        phase: ReadPhase,
        now: Instant,
    ) {
        self.screen.worker = None;
        let AppState::ReadingScreen { back_to_picker, .. } = self.app_state else {
            return;
        };
        let moved_on = self.user_moved_on(ctx);
        let (took, mark) = match phase {
            ReadPhase::Reading { since, mark } => (now.saturating_duration_since(since), mark),
            ReadPhase::Selecting => (Duration::ZERO, self.capture_clipboard_mark()),
        };
        match result {
            Ok(read) => {
                tracing::info!(
                    chars = read.text.chars().count(),
                    doubtful = read.doubtful,
                    missing = read.missing,
                    not_installed = read.not_installed.as_deref(),
                    took_ms = took.as_millis() as u64,
                    "text read from the screen"
                );
                self.prompt_model.forget_screen();
                self.prompt_model.notice = None;
                self.prompt_model.clipboard_offer = false;
                self.prompt_model.source_note = read.note(SYSTEM);
                self.prompt_model.source_kind = SourceKind::Screen;
                self.prompt_model.clipboard_text = read.text;
                self.source_mark = mark;
                self.refresh_actions();
                self.hint_at_shortcut();
                self.prepare_picker();
                self.appear(ctx, moved_on);
            }
            Err(ScreenTextError::Cancelled) => {
                tracing::info!("nothing chosen on the screen");
                self.leave_screen_read(ctx);
                if matches!(self.app_state, AppState::Showing) {
                    // The key that ended the selection can still be down.
                    self.rest_keys(false);
                }
            }
            Err(error) => {
                if error == ScreenTextError::KeyPressed {
                    self.screen.typed = Some(now);
                }
                // Without access macOS may hand out a picture of the empty
                // desktop, in which there is of course no text.
                let blind = matches!(
                    error,
                    ScreenTextError::NothingFound { .. } | ScreenTextError::Unreadable { .. }
                ) && self.screen.reader.access() == ScreenAccess::Missing;
                let error = if blind {
                    ScreenTextError::NoAccess
                } else {
                    error
                };
                tracing::info!(?error, "no text read from the screen");
                self.set_screen_problem(&error, back_to_picker);
                self.prepare_picker();
                self.appear(ctx, moved_on);
            }
        }
    }

    /// Say once that there can be a shortcut for this, if one would work
    /// and none is on.
    fn hint_at_shortcut(&mut self) {
        if self.state.screen_hint_shown
            || self.prompt_model.source_note.is_some()
            || !self.action_hotkeys.available()
            || self.actions.screen_hotkey().is_some()
        {
            return;
        }
        self.prompt_model.screen_hint = true;
        self.state.screen_hint_shown = true;
        if let Err(e) = self.state.save(&self.state_path) {
            tracing::warn!(error = %e, "state save failed");
        }
    }

    /// Nothing was read and nothing is to be said: back to the picker it was
    /// started from, or to where the user was.
    fn leave_screen_read(&mut self, ctx: &egui::Context) {
        let AppState::ReadingScreen {
            back_to_picker,
            had_focus,
            ..
        } = self.app_state
        else {
            return;
        };
        if back_to_picker {
            self.show_picker_again(ctx);
        } else if had_focus {
            self.dismiss_to_idle(ctx);
        } else {
            // The focus isn't ours to give back: the user's app kept it, or
            // the overlay has seen to it.
            self.previous_app_pid = None;
            self.app_state = AppState::Idle;
        }
    }

    /// Esc, Cancel or closing the progress window.
    pub(super) fn cancel_screen_read(&mut self, ctx: &egui::Context) {
        self.screen.cancel();
        self.leave_screen_read(ctx);
    }

    /// Another command makes a running selection stop, so the app can't be
    /// stuck in it. A screen text it was started from rests again.
    pub(super) fn stop_screen_read(&mut self) {
        let AppState::ReadingScreen { back_to_picker, .. } = self.app_state else {
            return;
        };
        self.screen.cancel();
        let text = self.prompt_model.source_kind == SourceKind::Screen;
        self.app_state = if back_to_picker && text {
            AppState::Showing
        } else {
            AppState::Idle
        };
    }

    pub(super) fn update_reading_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = &ui.ctx().clone();
        let AppState::ReadingScreen {
            phase: ReadPhase::Reading { since, .. },
            ..
        } = &self.app_state
        else {
            return;
        };
        ctx.request_repaint_after(super::prompt::translating_repaint_interval(
            self.reduced_motion,
        ));
        let cancel = crate::ui::screen_text::draw_reading(ui, since.elapsed(), self.reduced_motion);
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if (cancel || esc) && self.execute(ctx) {
            self.cancel_screen_read(ctx);
        }
    }

    // ------------------------------------------------------------------
    // The picker with a screen text or a problem
    // ------------------------------------------------------------------

    fn set_screen_problem(&mut self, error: &ScreenTextError, keep_text: bool) {
        if !keep_text {
            self.prompt_model.forget_screen();
            self.prompt_model.clipboard_text.clear();
        }
        self.prompt_model.notice = None;
        self.prompt_model.clipboard_offer = false;
        self.prompt_model.screen_problem =
            ScreenProblem::new(error, SYSTEM, self.screen.access_asked);
    }

    /// The text of `job` is the one from the screen in the picker. It exists
    /// nowhere else, so cancelling the job must not lose it.
    pub(super) fn is_screen_job(&self, job: &Job) -> bool {
        self.prompt_model.source_kind == SourceKind::Screen
            && self.prompt_model.clipboard_text == job.source_text
    }

    /// The picker as it was, with the keyboard in it.
    pub(super) fn show_picker_again(&mut self, ctx: &egui::Context) {
        self.pending_preview = false;
        self.initial_focus_pending = true;
        self.app_state = AppState::Showing;
        self.bring_to_front(ctx);
    }

    /// Esc in a message that covers an older text.
    pub(super) fn back_from_screen_problem(&mut self) -> bool {
        let model = &mut self.prompt_model;
        if model.clipboard_text.is_empty() || model.screen_problem.take().is_none() {
            return false;
        }
        model.notice = None;
        self.initial_focus_pending = true;
        true
    }

    pub(super) fn on_screen_action(&mut self, ctx: &egui::Context, action: ScreenAction) {
        // A notice moves the buttons, and the keyboard would lose its place.
        self.initial_focus_pending = true;
        match action {
            ScreenAction::Start => self.translate_from_screen(ctx, false),
            ScreenAction::AllowAccess => {
                self.screen.access_asked = true;
                self.screen.reader.request_access();
                self.prompt_model.screen_problem =
                    ScreenProblem::new(&ScreenTextError::NoAccess, SYSTEM, true);
            }
            ScreenAction::CopyCommand => {
                let problem = self.prompt_model.screen_problem.as_ref();
                let Some(command) = problem.and_then(|p| p.command.clone()) else {
                    return;
                };
                let copied = self.copy_to_clipboard(&command);
                self.prompt_model.notice = Some(match copied {
                    Ok(()) => "Command copied.".into(),
                    Err(e) => {
                        tracing::warn!(error = %e, "copying the command failed");
                        crate::ui::result::COPY_FAILED.into()
                    }
                });
            }
            ScreenAction::OpenLanguageSettings => {
                if let Err(e) = self.screen.reader.open_language_settings() {
                    tracing::warn!(error = %e, "opening the language settings failed");
                    self.prompt_model.notice =
                        Some("The language settings couldn't be opened.".into());
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Editing the text
    // ------------------------------------------------------------------

    /// **Edit text**: all of the text, to read and to correct it.
    pub(super) fn edit_screen_text(&mut self) {
        self.app_state = AppState::EditingSource {
            model: SourceEditModel {
                text: self.prompt_model.clipboard_text.clone(),
                focus: true,
                ..Default::default()
            },
        };
    }

    pub(super) fn update_editing_source(&mut self, ui: &mut egui::Ui, mut model: SourceEditModel) {
        let ctx = &ui.ctx().clone();
        // Before the field, which would make a new line of it.
        let key =
            ctx.input(|i| i.key_pressed(egui::Key::Escape)) || widgets::take_command_enter(ctx);
        // Drawn first: what was typed in the same pass belongs to the text.
        let done = draw_editor(ui, &mut model) || key;
        self.app_state = AppState::EditingSource { model };
        if done && self.execute(ctx) {
            self.keep_edited_text(ctx);
        }
    }

    /// Back to the picker. Every way out of the editor keeps what was typed.
    fn keep_edited_text(&mut self, ctx: &egui::Context) {
        let AppState::EditingSource { model } =
            std::mem::replace(&mut self.app_state, AppState::Showing)
        else {
            return;
        };
        if model.text.trim().is_empty() {
            // Nothing is left that could be sent or lost: the empty picker.
            self.prompt_model.clipboard_text.clear();
            self.prompt_model.source_note = None;
            self.prompt_model.source_edited = false;
        } else if model.text != self.prompt_model.clipboard_text {
            self.prompt_model.clipboard_text = model.text;
            self.prompt_model.source_edited = true;
            // "Check the words": the user just did.
            self.prompt_model.source_note = None;
        }
        self.show_window_with_current_prompt_text(ctx);
    }

    // ------------------------------------------------------------------
    // Other commands while a screen text is open
    // ------------------------------------------------------------------

    pub(super) fn window_has_focus(&self, ctx: &egui::Context) -> bool {
        self.last_sent_visible == Some(true) && ctx.input(|i| i.focused)
    }

    /// An unedited screen text, or a message, is open and nothing else hangs
    /// on it.
    pub(super) fn screen_source_rests(&self) -> bool {
        self.prompt_model.is_from_screen()
            && !self.prompt_model.source_edited
            && matches!(
                self.app_state,
                AppState::Showing
                    | AppState::ConfirmingSize {
                        custom_draft: None,
                        retry_of: None,
                        ..
                    }
                    | AppState::ShowingHeld {
                        from_picker: true,
                        ..
                    }
                    | AppState::ShowingMemory {
                        over_picker: true,
                        ..
                    }
            )
    }

    /// Something the user typed for a screen text is open.
    pub(super) fn screen_work_is_open(&self) -> bool {
        self.prompt_model.source_kind == SourceKind::Screen
            && match &self.app_state {
                AppState::EnteringCustom { .. }
                | AppState::EditingSource { .. }
                | AppState::ConfirmingSize {
                    custom_draft: Some(_),
                    ..
                } => true,
                AppState::Showing
                | AppState::ConfirmingSize { retry_of: None, .. }
                | AppState::ShowingHeld {
                    from_picker: true, ..
                }
                | AppState::ShowingMemory {
                    over_picker: true, ..
                } => self.prompt_model.source_edited,
                _ => false,
            }
    }

    /// Picker shortcut and tray › Translate clipboard. A resting screen text
    /// comes back, unless the user has copied something since: then that is
    /// what they want to translate.
    pub(super) fn summon_picker(&mut self, ctx: &egui::Context) {
        let ours = self.window_has_focus(ctx);
        let previous = self.previous_app_pid;
        self.stop_screen_read();
        if self.screen_source_rests() {
            let text = self.prompt_model.source_kind == SourceKind::Screen
                && !self.prompt_model.clipboard_text.is_empty();
            let mark = self.source_mark.clone();
            let changed = self.clipboard_changed(&mark);
            // Only for something to translate: a password manager empties the
            // clipboard, and a copied picture can't be sent.
            if text && (!changed || self.snapshot_clipboard().trim().is_empty()) {
                let empty = match self.desktop_io.clipboard_print() {
                    Some(ClipboardPrint::Text(text)) => text.is_empty(),
                    print => print == Some(ClipboardPrint::Empty),
                };
                if changed && empty {
                    // Nothing was copied that the result could overwrite.
                    self.source_mark = self.capture_clipboard_mark();
                }
                self.prompt_model.screen_problem = None;
                if !ours {
                    // The user may have changed to another app since.
                    self.capture_previous_app();
                }
                self.bring_to_front(ctx);
                return;
            }
            self.app_state = AppState::Idle;
        }
        let opens = matches!(self.app_state, AppState::Idle);
        self.summon(ctx, |app| app.show_window(ctx));
        if opens && ours {
            // The system may have answered clipt9n itself.
            self.previous_app_pid = previous;
        }
    }

    /// Shortcuts that take the selection of the app in front (`run`). They
    /// work as if a resting screen text weren't there. It is still there
    /// afterwards if no window comes of it. The empty picker, which says that
    /// nothing was selected, takes its place.
    pub(super) fn past_screen_text(&mut self, ctx: &egui::Context, run: impl FnOnce(&mut Self)) {
        let ours = self.window_has_focus(ctx);
        self.stop_screen_read();
        if ours {
            // No other app is in front whose selection could be read.
            run(self);
            return;
        }
        if self.screen_work_is_open() {
            self.bring_to_front(ctx);
            return;
        }
        if !self.screen_source_rests() {
            run(self);
            return;
        }
        let state = std::mem::replace(&mut self.app_state, AppState::Idle);
        let model = self.prompt_model.clone();
        let mark = self.source_mark.clone();
        let previous = self.previous_app_pid;
        let list = self.actions_stamp;
        run(self);
        if matches!(self.app_state, AppState::Idle) {
            self.app_state = state;
            self.prompt_model = model;
            if self.actions_stamp != list {
                // It was read again just now. The numbers of the rows have to
                // be those of the list.
                self.fill_picker_rows();
                self.picker_search = Default::default();
                self.picker_focus = None;
                self.initial_focus_pending = true;
            }
            self.source_mark = mark;
            self.previous_app_pid = previous;
        } else if !super::wants_window(&self.app_state) {
            self.set_window_visible(ctx, false);
        }
    }

    /// Quit and Alt+F4 don't close an edited text. It is not plain to see that
    /// it was edited, so say why nothing happens.
    pub(super) fn say_that_edits_are_open(&mut self) {
        if self.screen_work_is_open() && matches!(self.app_state, AppState::ShowingMemory { .. }) {
            // It is said beside the text.
            self.fill_picker_rows();
            self.initial_focus_pending = true;
            self.app_state = AppState::Showing;
        }
        match &mut self.app_state {
            AppState::Showing if self.prompt_model.source_edited => {
                self.prompt_model.notice =
                    Some("Your edited text is still open. Esc closes it.".into());
            }
            AppState::EditingSource { model } => {
                model.notice = Some("Your edited text is still open.");
            }
            _ => {}
        }
    }

    /// Closing the window by its close command (Alt+F4, the taskbar).
    /// `false`: not a view of this module.
    pub(super) fn close_screen_view(&mut self, ctx: &egui::Context) -> bool {
        if matches!(self.app_state, AppState::ReadingScreen { .. }) {
            self.cancel_screen_read(ctx);
        } else if matches!(self.app_state, AppState::EditingSource { .. }) {
            self.keep_edited_text(ctx);
        } else if self.screen_source_rests() {
            self.dismiss_to_idle(ctx);
        } else {
            return false;
        }
        true
    }
}
