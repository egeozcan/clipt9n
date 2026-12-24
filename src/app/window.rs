//! Transient-window sizing (design plan §3): one path,
//! [`ClipApp::apply_window_size`], that asks for each state's size only
//! when it changes, clamps it to the work area of the display the window
//! is on and moves the window inside it.
//!
//! macOS applies `InnerSize` asynchronously, so a frame can still be
//! drawn at the previous size. The views don't rely on the resize having
//! landed: every transient layout reserves its footer first and scrolls
//! its body, so a stale (smaller) frame scrolls instead of clipping an
//! action, and the picker has a tiny layout for very short frames.
//!
//! Editors (Settings, History, Glossary, Templates, Setup) are real
//! windows on macOS / Windows (plan §3): native title bar, resizable,
//! normal window level, minimize disabled (the app has no Dock presence
//! to restore from). [`chrome_commands`] is the one pure place that
//! decides which viewport commands a transition between window kinds
//! sends; native close is intercepted by [`ClipApp::take_native_close`]
//! and routed through each editor's Esc path. Linux keeps today's
//! chromeless, always-on-top editors (platform scope).

use egui::{Pos2, Rect, Vec2, ViewportCommand, WindowLevel};

use super::AppState;
use crate::platform::monitors::{work_area_containing, MonitorRects};
use crate::platform::Platform;

/// Custom instruction editor.
pub(super) const CUSTOM_SIZE: Vec2 = crate::ui::custom_prompt::SIZE;
/// Translating progress.
pub(super) const TRANSLATING_SIZE: Vec2 = Vec2::new(520.0, 176.0);
/// Size confirm.
pub(super) const SIZE_CONFIRM_SIZE: Vec2 = Vec2::new(520.0, 340.0);
/// Size confirm for a retry whose connection changed: the pinned
/// connection warning sits above the preview, so the window grows to
/// keep the preview card in view.
pub(super) const SIZE_CONFIRM_RETRY_SIZE: Vec2 = Vec2::new(520.0, 400.0);
/// Problem view.
pub(super) const PROBLEM_SIZE: Vec2 = Vec2::new(520.0, 380.0);
/// Held work list.
pub(super) const HELD_SIZE: Vec2 = Vec2::new(520.0, 460.0);
/// Distance kept from the work-area edges.
pub(super) const SCREEN_MARGIN: f32 = 8.0;

/// Minimum inner size of every editor window (clamped to the work area).
pub(super) const EDITOR_MIN_SIZE: Vec2 = Vec2::new(480.0, 420.0);
/// Height kept free for the native title bar when an editor is fitted to
/// the work area (the work area bounds the *outer* frame) and the native
/// frame hasn't been measured yet.
pub(super) const TITLE_BAR_ALLOWANCE: f32 = 32.0;

/// The native frame around an editor's inner rect (egui points): title
/// bar on top, borders on the sides. Measured from egui's `ViewportInfo`
/// (`outer_rect` − `inner_rect`) while an editor is decorated; until then
/// [`FrameInsets::GUESS`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FrameInsets {
    pub(super) left: f32,
    pub(super) top: f32,
    pub(super) right: f32,
    pub(super) bottom: f32,
}

impl FrameInsets {
    pub(super) const GUESS: Self = Self {
        left: 0.0,
        top: TITLE_BAR_ALLOWANCE,
        right: 0.0,
        bottom: 0.0,
    };

    /// The insets of a decorated window, if `outer`/`inner` describe one
    /// (a chromeless window has none to measure).
    pub(super) fn measure(outer: Option<Rect>, inner: Option<Rect>) -> Option<Self> {
        let (outer, inner) = (outer?, inner?);
        let insets = Self {
            left: inner.left() - outer.left(),
            top: inner.top() - outer.top(),
            right: outer.right() - inner.right(),
            bottom: outer.bottom() - inner.bottom(),
        };
        let sane = [insets.left, insets.top, insets.right, insets.bottom]
            .iter()
            .all(|v| (0.0..=200.0).contains(v));
        (sane && insets.top > 0.5).then_some(insets)
    }
}

/// The editor windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditorKind {
    History,
    Memory,
    Settings,
    Glossary,
    Templates,
    Setup,
}

impl EditorKind {
    /// Initial inner size (resizable afterwards).
    pub(super) fn initial_size(self) -> Vec2 {
        match self {
            EditorKind::History => Vec2::new(720.0, 580.0),
            EditorKind::Memory => Vec2::new(720.0, 640.0),
            EditorKind::Settings => Vec2::new(700.0, 640.0),
            EditorKind::Glossary => Vec2::new(720.0, 600.0),
            EditorKind::Templates => Vec2::new(780.0, 640.0),
            EditorKind::Setup => Vec2::new(600.0, 680.0),
        }
    }

    /// Native window title.
    pub(super) fn title(self) -> &'static str {
        match self {
            EditorKind::History => "clipt9n History",
            EditorKind::Memory => "clipt9n Translation Memory",
            EditorKind::Settings => "clipt9n Settings",
            EditorKind::Glossary => "clipt9n Glossary",
            EditorKind::Templates => "clipt9n Prompt Templates",
            EditorKind::Setup => "clipt9n Setup",
        }
    }

    pub(super) fn of(state: &AppState) -> Option<Self> {
        match state {
            AppState::ShowingHistory { .. } => Some(EditorKind::History),
            AppState::ShowingMemory { .. } => Some(EditorKind::Memory),
            AppState::Settings { .. } => Some(EditorKind::Settings),
            AppState::ShowingGlossary { .. } => Some(EditorKind::Glossary),
            AppState::ShowingTemplates { .. } => Some(EditorKind::Templates),
            AppState::SetupWizard { .. } => Some(EditorKind::Setup),
            _ => None,
        }
    }
}

/// Window chrome of a visible state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Chrome {
    /// Chromeless, always-on-top, fixed-size (sized by [`Want`]).
    Transient,
    Editor(EditorKind),
}

/// Title of the chromeless window (never shown, but kept truthful for
/// window switchers / accessibility).
pub(super) const APP_TITLE: &str = "clipt9n";

/// Whether editors get native chrome on this platform (macOS, Windows).
pub(super) const fn native_editor_chrome() -> bool {
    !cfg!(target_os = "linux")
}

/// Title for the drag strip of an editor drawn without native chrome
/// (`native` = [`native_editor_chrome`]); `None` when the window has a
/// real title bar or isn't an editor.
pub(super) fn drag_strip_title(state: &AppState, native: bool) -> Option<&'static str> {
    if native {
        return None;
    }
    EditorKind::of(state).map(EditorKind::title)
}

/// The viewport commands for a transition from `from` (`None`: the window
/// as built in `main.rs` — chromeless, always-on-top) to `to`.
///
/// * Same chrome → nothing (callers may invoke this every frame).
/// * → Editor (native): `Decorations(true)`, `Resizable(true)`,
///   `EnableButtons` without minimize — *after* `Decorations(true)`, since
///   winit restores the minimize style bit when decorations come back —
///   `WindowLevel(Normal)`, the title, then min and initial size clamped
///   to `work_area` (egui points; `None` → unclamped), and a position
///   that keeps it inside the work area.
/// * → Editor (Linux): `WindowLevel(Normal)`, title and initial size —
///   chromeless (a drag strip moves it) but never floating over other
///   apps. Back to a transient restores `AlwaysOnTop`.
/// * → Transient (native, from an editor): back to chromeless, not
///   resizable, `AlwaysOnTop`, min size reset (`Vec2::ZERO` = none). The
///   transient size itself is sent by `apply_window_size`.
pub(super) fn chrome_commands(
    from: Option<Chrome>,
    to: Chrome,
    outer: Option<Rect>,
    work_area: Option<Rect>,
    insets: FrameInsets,
    native: bool,
) -> Vec<ViewportCommand> {
    if from == Some(to) {
        return Vec::new();
    }
    match to {
        Chrome::Editor(kind) => {
            let title = ViewportCommand::Title(kind.title().to_owned());
            if !native {
                // Chromeless, but still a normal window: it stays open on
                // blur, so it must not float over the app the user went
                // to. It is moved by its drag strip (`ui::widgets::
                // drag_strip`).
                let (size, pos) = fit_to_work_area(kind.initial_size(), outer, work_area);
                let mut cmds = vec![
                    ViewportCommand::WindowLevel(WindowLevel::Normal),
                    title,
                    ViewportCommand::InnerSize(size),
                ];
                cmds.extend(pos.map(ViewportCommand::OuterPosition));
                return cmds;
            }
            // The work area bounds the complete outer frame (the
            // decorations measured, else the guess): fit that, then derive
            // the inner size and the outer position from it.
            let (min, _) = fit_outer_frame(EDITOR_MIN_SIZE, None, work_area, insets);
            let (size, pos) = fit_outer_frame(kind.initial_size(), outer, work_area, insets);
            let mut cmds = vec![
                ViewportCommand::Decorations(true),
                ViewportCommand::Resizable(true),
                ViewportCommand::EnableButtons {
                    close: true,
                    minimized: false,
                    maximize: true,
                },
                ViewportCommand::WindowLevel(WindowLevel::Normal),
                title,
                ViewportCommand::MinInnerSize(min),
                ViewportCommand::InnerSize(size),
            ];
            if let Some(pos) = pos {
                cmds.push(ViewportCommand::OuterPosition(pos));
            }
            cmds
        }
        Chrome::Transient => match from {
            // Built chromeless; nothing to undo.
            None | Some(Chrome::Transient) => Vec::new(),
            Some(Chrome::Editor(_)) if !native => vec![
                ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop),
                ViewportCommand::Title(APP_TITLE.to_owned()),
            ],
            Some(Chrome::Editor(_)) => vec![
                ViewportCommand::MinInnerSize(Vec2::ZERO),
                ViewportCommand::Decorations(false),
                ViewportCommand::Resizable(false),
                ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop),
                ViewportCommand::Title(APP_TITLE.to_owned()),
            ],
        },
    }
}

/// The size-confirm window: its base size, grown to the height its
/// content measured (long tenant URLs in the connection warning) so the
/// destination is in view without scrolling. `apply_window_size` clamps
/// the result to the work area; what still doesn't fit scrolls, and Send
/// waits until the destination is visible.
pub(super) fn size_confirm_size(base: Vec2, needed_height: f32) -> Vec2 {
    Vec2::new(base.x, base.y.max(needed_height))
}

/// How long a transient view waits for a fullscreen editor's window to
/// leave fullscreen before applying its chrome and geometry anyway.
pub(super) const FULLSCREEN_EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// What leaving a window kind must do about native fullscreen first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FullscreenGate {
    /// Apply chrome and geometry now.
    Proceed,
    /// Send `Fullscreen(false)` and hold chrome / geometry back.
    ExitFirst,
    /// Exit requested; still fullscreen — keep holding back.
    Wait,
}

/// The one shared native window is reused for every view. An editor the
/// user put in native fullscreen (macOS green button) must leave it before
/// the picker's chromeless, fixed-size, always-on-top geometry is applied:
/// winit defers decoration and resizability changes until fullscreen ends,
/// so sending them earlier leaves the next picker fullscreen. Exit first,
/// then wait for the platform to report windowed — at most
/// [`FULLSCREEN_EXIT_WAIT`].
pub(super) fn fullscreen_gate(
    from: Option<Chrome>,
    to: Chrome,
    fullscreen: Option<bool>,
    exit_requested_at: Option<std::time::Instant>,
    now: std::time::Instant,
) -> FullscreenGate {
    let leaving_editor = matches!(from, Some(Chrome::Editor(_))) && to == Chrome::Transient;
    if !leaving_editor || fullscreen != Some(true) {
        return FullscreenGate::Proceed;
    }
    match exit_requested_at {
        None => FullscreenGate::ExitFirst,
        Some(at) if now.saturating_duration_since(at) < FULLSCREEN_EXIT_WAIT => {
            FullscreenGate::Wait
        }
        Some(_) => FullscreenGate::Proceed,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Want {
    /// A chromeless transient window of this size (egui points).
    Transient(Vec2),
    /// An editor sizes itself; forget what we sent so returning to a
    /// transient state re-sends its size.
    Editor,
    /// Hidden / unchanged.
    NoOpinion,
}

/// Clamp `size` (egui points) to `work_area` (egui points) and, when the
/// window at `outer` would extend past it, return a position that moves
/// it inside with [`SCREEN_MARGIN`]. Without a work area the size and
/// placement are left alone.
pub(super) fn fit_to_work_area(
    size: Vec2,
    outer: Option<Rect>,
    work_area: Option<Rect>,
) -> (Vec2, Option<Pos2>) {
    let Some(wa) = work_area else {
        return (size, None);
    };
    let usable = wa.shrink(SCREEN_MARGIN);
    let fitted = Vec2::new(
        size.x.min(usable.width()).max(1.0),
        size.y.min(usable.height()).max(1.0),
    );
    let Some(outer) = outer else {
        return (fitted, None);
    };
    let mut pos = outer.min;
    if pos.x + fitted.x > usable.right() {
        pos.x = usable.right() - fitted.x;
    }
    if pos.y + fitted.y > usable.bottom() {
        pos.y = usable.bottom() - fitted.y;
    }
    pos.x = pos.x.max(usable.left());
    pos.y = pos.y.max(usable.top());
    (fitted, (pos != outer.min).then_some(pos))
}

/// Fit a decorated window whose *inner* size is `inner` into
/// `work_area`: the outer frame (inner + `insets`) is what must fit, at
/// the window's current outer origin (`outer`). Returns the inner size
/// to request and, when it had to move, the new *outer* top-left.
pub(super) fn fit_outer_frame(
    inner: Vec2,
    outer: Option<Rect>,
    work_area: Option<Rect>,
    insets: FrameInsets,
) -> (Vec2, Option<Pos2>) {
    let frame = Vec2::new(insets.left + insets.right, insets.top + insets.bottom);
    let (fitted, pos) = fit_to_work_area(inner + frame, outer, work_area);
    let inner = if work_area.is_some() {
        (fitted - frame).max(Vec2::splat(1.0))
    } else {
        inner
    };
    (inner, pos)
}

/// For how long after it was shown or resized a window is fitted again when
/// the window manager puts it somewhere else.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(2);

/// A window whose place isn't certain yet: an X11 window manager places a
/// window when it is shown, whatever position was asked for before.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Settling {
    /// Size before it was fitted.
    wanted: Vec2,
    /// Size asked for last.
    sent: Vec2,
    /// Where the window was when it was fitted last.
    at: Option<Rect>,
    until: std::time::Instant,
}

impl Settling {
    fn new(wanted: Vec2, sent: Vec2, at: Option<Rect>, now: std::time::Instant) -> Self {
        Self {
            wanted,
            sent,
            at,
            until: now + SETTLE,
        }
    }

    /// Fit again if the window is somewhere else than last time.
    fn refit(
        &mut self,
        outer: Option<Rect>,
        work_area: Option<Rect>,
        now: std::time::Instant,
    ) -> Vec<ViewportCommand> {
        if outer.is_none() || outer == self.at || now > self.until {
            return Vec::new();
        }
        self.at = outer;
        let (size, pos) = fit_to_work_area(self.wanted, outer, work_area);
        let mut cmds = Vec::new();
        if (size - self.sent).length() >= 0.5 {
            self.sent = size;
            cmds.push(ViewportCommand::InnerSize(size));
        }
        cmds.extend(pos.map(ViewportCommand::OuterPosition));
        cmds
    }
}

impl super::ClipApp {
    /// Linux names no work area for a display: take the displays from the
    /// window, and what panels leave free from the window manager. On
    /// Wayland, which tells no window where it is, only their size is used.
    pub(super) fn note_displays(&mut self, frame: &eframe::Frame) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let Some(window) = frame.winit_window() else {
            return;
        };
        self.displays = window
            .available_monitors()
            .map(|m| (m.position(), m.size()))
            .map(|(at, size)| MonitorRects::whole((at.x, at.y), (size.width, size.height)))
            .map(|display| display.cut_to(self.desktop_work_area))
            .collect();
    }

    /// Before the window is shown: panels come and go.
    pub(super) fn note_panels(&mut self) {
        self.desktop_work_area = crate::platform::current().desktop_work_area();
        for display in &mut self.displays {
            *display = display.cut_to(self.desktop_work_area);
        }
    }

    /// The window is about to be shown: its place may change once more.
    pub(super) fn settle_again(&mut self) {
        if let Some(settling) = &mut self.settling {
            settling.at = None;
            settling.until = std::time::Instant::now() + SETTLE;
        }
    }

    /// Bring a window back inside that the window manager put half off the
    /// display ([`Settling`]).
    fn settle(&mut self, ctx: &egui::Context) {
        if self.displays.is_empty() || self.settling.is_none() {
            return;
        }
        if ctx.input(|i| i.pointer.any_down()) {
            // From here on it is where the user wants it.
            self.settling = None;
            return;
        }
        let outer = ctx.input(|i| i.viewport().outer_rect);
        let work_area = self.current_work_area(ctx, outer);
        let now = std::time::Instant::now();
        if let Some(settling) = &mut self.settling {
            for cmd in settling.refit(outer, work_area, now) {
                ctx.send_viewport_cmd(cmd);
            }
        }
    }

    fn wanted_size(&self, ctx: &egui::Context) -> Want {
        match &self.app_state {
            AppState::Idle
            | AppState::TranslatingInline { visible: false, .. }
            | AppState::Translating { visible: false, .. }
            | AppState::ReadingScreen { visible: false, .. } => Want::NoOpinion,
            AppState::Showing => Want::Transient(crate::ui::prompt::picker_size(
                ctx,
                &self.cfg,
                &self.prompt_model,
            )),
            AppState::EnteringCustom { .. } | AppState::EditingSource { .. } => {
                Want::Transient(CUSTOM_SIZE)
            }
            AppState::ConfirmingSize { job, retry_of, .. } => {
                let base = if super::prompt::retry_origin_change(job, retry_of.as_deref()).is_some()
                {
                    SIZE_CONFIRM_RETRY_SIZE
                } else {
                    SIZE_CONFIRM_SIZE
                };
                Want::Transient(size_confirm_size(
                    base,
                    crate::ui::size_confirm::needed_height(ctx, self.size_confirm_seq),
                ))
            }
            AppState::Translating { visible: true, .. }
            | AppState::TranslatingInline { visible: true, .. }
            | AppState::ReadingScreen { visible: true, .. } => Want::Transient(TRANSLATING_SIZE),
            AppState::ShowingResult { .. } => {
                let height = self.review_window.map_or(0.0, |review| review.height);
                Want::Transient(Vec2::new(crate::ui::result::WIDTH, height))
            }
            AppState::ShowingProblem { .. } => Want::Transient(PROBLEM_SIZE),
            AppState::ShowingHeld { .. } => Want::Transient(HELD_SIZE),
            AppState::ConfirmingQuit { .. } | AppState::ConfirmingTrayHide { .. } => {
                Want::Transient(crate::ui::tray_modal::TRAY_HIDE_MODAL_SIZE)
            }
            AppState::ShowingHistory { .. }
            | AppState::ShowingMemory { .. }
            | AppState::ShowingGlossary { .. }
            | AppState::ShowingTemplates { .. }
            | AppState::SetupWizard { .. }
            | AppState::Settings { .. } => Want::Editor,
        }
    }

    /// The work area (egui points) of the display under the window.
    fn current_work_area(&self, ctx: &egui::Context, outer: Option<Rect>) -> Option<Rect> {
        let zoom = ctx.zoom_factor();
        // The window's own scale lets the platform fit in physical pixels
        // (mixed-DPI setups); the work area comes back in the window's
        // logical points — the space of `outer` and of the commands we
        // send — and egui points are those / zoom.
        let window_scale = ctx
            .input(|i| i.viewport().native_pixels_per_point)
            .unwrap_or(1.0);
        let Some(outer) = outer else {
            // Only the size can be fitted.
            let size = ctx.input(|i| i.viewport().monitor_size);
            return size
                .filter(|_| !self.displays.is_empty())
                .map(|size| Rect::from_min_size(Pos2::ZERO, size));
        };
        let point = outer.center() * zoom;
        crate::platform::current()
            .work_area_at(point, window_scale)
            .or_else(|| work_area_containing(&self.displays, point, window_scale))
            .map(|wa| Rect::from_min_max(wa.min / zoom, wa.max / zoom))
    }

    /// Remember the native frame while a decorated editor is up, so the
    /// next editor is fitted with real insets rather than a guess.
    fn measure_frame_insets(&mut self, ctx: &egui::Context) {
        if !matches!(self.last_chrome, Some(Chrome::Editor(_))) || !native_editor_chrome() {
            return;
        }
        let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
        if let Some(insets) = FrameInsets::measure(outer, inner) {
            self.frame_insets = Some(insets);
        }
    }

    /// Switch native chrome when the window kind changes (see
    /// [`chrome_commands`]). Sends only on change. Returns `false` while a
    /// transient view waits for a fullscreen editor's window to leave
    /// fullscreen ([`fullscreen_gate`]): no geometry may be sent yet.
    fn apply_window_chrome(&mut self, ctx: &egui::Context) -> bool {
        let to = match EditorKind::of(&self.app_state) {
            Some(kind) => Chrome::Editor(kind),
            None => Chrome::Transient,
        };
        self.measure_frame_insets(ctx);
        if self.last_chrome == Some(to) {
            self.fullscreen_exit_at = None;
            return true;
        }
        let now = std::time::Instant::now();
        let fullscreen = ctx.input(|i| i.viewport().fullscreen);
        match fullscreen_gate(
            self.last_chrome,
            to,
            fullscreen,
            self.fullscreen_exit_at,
            now,
        ) {
            FullscreenGate::ExitFirst => {
                tracing::info!("leaving a fullscreen editor: exiting fullscreen first");
                ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                self.fullscreen_exit_at = Some(now);
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return false;
            }
            FullscreenGate::Wait => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                return false;
            }
            FullscreenGate::Proceed => self.fullscreen_exit_at = None,
        }
        let outer = ctx.input(|i| i.viewport().outer_rect);
        let work_area = self.current_work_area(ctx, outer);
        let native = native_editor_chrome();
        let insets = self.frame_insets.unwrap_or(FrameInsets::GUESS);
        for cmd in chrome_commands(self.last_chrome, to, outer, work_area, insets, native) {
            if let (Chrome::Editor(kind), ViewportCommand::InnerSize(sent)) = (to, &cmd) {
                let now = std::time::Instant::now();
                self.settling = Some(Settling::new(kind.initial_size(), *sent, outer, now));
            }
            ctx.send_viewport_cmd(cmd);
        }
        // `chrome_commands` set the level (on every platform); keep
        // `sync_window_level`'s cache truthful so it doesn't re-send (or
        // fight) it.
        match to {
            Chrome::Editor(_) => self.last_sent_on_top = Some(false),
            Chrome::Transient if self.last_chrome.is_some() => {
                self.last_sent_on_top = Some(true);
            }
            Chrome::Transient => {}
        }
        self.last_chrome = Some(to);
        true
    }

    /// The one place a native close (title-bar button, ⌘W, Alt+F4, the
    /// taskbar) is decided, for every state. Called from `logic` (which
    /// also runs while the window is hidden or occluded) and again at the
    /// start of each UI pass; idempotent within a pass.
    ///
    /// Closing a window never exits the app: the close is cancelled and
    /// routed through the state's safe dismissal — an editor's Esc path
    /// (a dirty form asks first; see [`Self::take_native_close`]), Review
    /// / Problem → Later (held), a picker or modal → dismissed, a running
    /// job → hidden, Custom → kept, the editor of a screen text → its
    /// picker. Only a close sent by a confirmed Quit (`quit_now`) passes
    /// through.
    pub(super) fn intercept_native_close(&mut self, ctx: &egui::Context) {
        if self.quitting || !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        if !super::wants_window(&self.app_state) {
            self.native_close_pending = false;
            return;
        }
        if EditorKind::of(&self.app_state).is_some() {
            // The editor's update loop consumes it (`take_native_close`).
            self.native_close_pending = true;
            return;
        }
        if self.close_screen_view(ctx) {
            return;
        }
        use super::held::{blur_action, BlurAction};
        match self.app_state {
            AppState::ConfirmingQuit { .. } | AppState::ConfirmingTrayHide { .. } => {
                self.cancel_modal(ctx);
            }
            // The edits are kept with the result.
            AppState::ShowingResult { .. } => {
                self.previous_app_pid = None;
                self.later(ctx);
            }
            _ => match blur_action(&self.app_state, self.prompt_model.blur_kind()) {
                // Custom (and its size-confirm) keep the draft on screen.
                BlurAction::Stay => self.say_that_edits_are_open(),
                BlurAction::Dismiss => {
                    self.previous_app_pid = None;
                    self.dismiss_to_idle(ctx);
                }
                BlurAction::HideJob => self.hide_job(ctx),
                BlurAction::Later => {
                    self.previous_app_pid = None;
                    self.later(ctx);
                }
            },
        }
    }

    /// For an editor's update loop: whether a native close arrived for it
    /// this pass ([`Self::intercept_native_close`] already cancelled it).
    /// Consumed, so the editor runs its Esc path once.
    pub(super) fn take_native_close(&mut self, _ctx: &egui::Context) -> bool {
        // Not re-intercepted here: the update loop has moved the state
        // out of `app_state` (it reads as Idle) by now.
        std::mem::take(&mut self.native_close_pending)
    }

    /// Exit the app (tray Quit, confirmed). The flag lets the close
    /// through [`Self::take_native_close`].
    pub(super) fn quit_now(&mut self, ctx: &egui::Context) {
        // Quitting (also "Quit and discard…") makes a pending History
        // delete final — it must not come back on the next launch.
        self.commit_history_delete();
        // A job still retrying must not send anything after Quit.
        self.abort_job();
        self.screen.quit();
        self.finish_learning();
        self.memory.close();
        self.quitting = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Send the current state's window chrome and size if they changed
    /// since the last send. Called before every `Visible(true)` and once
    /// per frame, so state transitions while visible resize in the same
    /// frame.
    pub(super) fn apply_window_size(&mut self, ctx: &egui::Context) {
        self.measure_review(ctx);
        if !super::wants_window(&self.app_state) {
            return;
        }
        if !self.apply_window_chrome(ctx) {
            return;
        }
        match self.wanted_size(ctx) {
            Want::NoOpinion => {}
            Want::Editor => {
                self.last_sent_size = None;
                self.settle(ctx);
            }
            Want::Transient(size) => {
                if self
                    .last_sent_size
                    .is_some_and(|last| (last - size).length() < 0.5)
                {
                    self.settle(ctx);
                    return;
                }
                self.last_sent_size = Some(size);
                let outer = ctx.input(|i| i.viewport().outer_rect);
                let work_area = self.current_work_area(ctx, outer);
                let (fitted, pos) = fit_to_work_area(size, outer, work_area);
                let now = std::time::Instant::now();
                self.settling = Some(Settling::new(size, fitted, outer, now));
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(fitted));
                if let Some(pos) = pos {
                    ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    const ALL_EDITORS: [EditorKind; 5] = [
        EditorKind::History,
        EditorKind::Settings,
        EditorKind::Glossary,
        EditorKind::Templates,
        EditorKind::Setup,
    ];

    fn outer() -> Option<Rect> {
        Some(Rect::from_min_size(pos2(400.0, 200.0), vec2(520.0, 380.0)))
    }

    fn position_of<F: Fn(&ViewportCommand) -> bool>(cmds: &[ViewportCommand], f: F) -> usize {
        cmds.iter().position(f).expect("command present")
    }

    #[test]
    fn entering_an_editor_makes_a_native_normal_level_window() {
        for kind in ALL_EDITORS {
            let cmds = chrome_commands(
                Some(Chrome::Transient),
                Chrome::Editor(kind),
                outer(),
                wa(),
                FrameInsets::GUESS,
                true,
            );
            assert!(cmds.contains(&ViewportCommand::Decorations(true)));
            assert!(cmds.contains(&ViewportCommand::Resizable(true)));
            assert!(cmds.contains(&ViewportCommand::WindowLevel(WindowLevel::Normal)));
            assert!(cmds.contains(&ViewportCommand::Title(kind.title().into())));
            assert!(cmds.contains(&ViewportCommand::MinInnerSize(EDITOR_MIN_SIZE)));
            assert!(cmds.contains(&ViewportCommand::InnerSize(kind.initial_size())));
            // Minimize off, and only after decorations come back (winit
            // restores the minimize style bit with them).
            let deco = position_of(&cmds, |c| *c == ViewportCommand::Decorations(true));
            let buttons = position_of(&cmds, |c| {
                *c == ViewportCommand::EnableButtons {
                    close: true,
                    minimized: false,
                    maximize: true,
                }
            });
            assert!(deco < buttons);
        }
    }

    #[test]
    fn a_fullscreen_editor_exits_fullscreen_before_the_picker_geometry() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let editor = Some(Chrome::Editor(EditorKind::History));
        let gate = |fs, at, now| fullscreen_gate(editor, Chrome::Transient, fs, at, now);
        // Fullscreen: exit first, then hold chrome and geometry back...
        assert_eq!(gate(Some(true), None, t0), FullscreenGate::ExitFirst);
        assert_eq!(
            gate(Some(true), Some(t0), t0 + Duration::from_millis(300)),
            FullscreenGate::Wait
        );
        // ...until the platform reports windowed,
        assert_eq!(
            gate(Some(false), Some(t0), t0 + Duration::from_millis(400)),
            FullscreenGate::Proceed
        );
        // or the bounded wait runs out.
        assert_eq!(
            gate(Some(true), Some(t0), t0 + FULLSCREEN_EXIT_WAIT),
            FullscreenGate::Proceed
        );
        // Windowed editors, unknown state, editor→editor and transient
        // transitions proceed at once.
        assert_eq!(gate(Some(false), None, t0), FullscreenGate::Proceed);
        assert_eq!(gate(None, None, t0), FullscreenGate::Proceed);
        assert_eq!(
            fullscreen_gate(
                editor,
                Chrome::Editor(EditorKind::Settings),
                Some(true),
                None,
                t0
            ),
            FullscreenGate::Proceed
        );
        assert_eq!(
            fullscreen_gate(
                Some(Chrome::Transient),
                Chrome::Transient,
                Some(true),
                None,
                t0
            ),
            FullscreenGate::Proceed
        );
    }

    #[test]
    fn size_confirm_grows_to_its_measured_content_height() {
        assert_eq!(
            size_confirm_size(SIZE_CONFIRM_RETRY_SIZE, 0.0),
            SIZE_CONFIRM_RETRY_SIZE,
            "before the first frame: the base size"
        );
        assert_eq!(
            size_confirm_size(SIZE_CONFIRM_RETRY_SIZE, 300.0),
            SIZE_CONFIRM_RETRY_SIZE,
            "never shrinks below the base"
        );
        assert_eq!(
            size_confirm_size(SIZE_CONFIRM_RETRY_SIZE, 612.0),
            vec2(520.0, 612.0)
        );
    }

    #[test]
    fn editor_sizes_follow_the_plan() {
        assert_eq!(EditorKind::History.initial_size(), vec2(720.0, 580.0));
        assert_eq!(EditorKind::Settings.initial_size(), vec2(700.0, 640.0));
        assert_eq!(EditorKind::Glossary.initial_size(), vec2(720.0, 600.0));
        assert_eq!(EditorKind::Templates.initial_size(), vec2(780.0, 640.0));
        assert_eq!(EditorKind::Setup.initial_size(), vec2(600.0, 680.0));
    }

    #[test]
    fn editor_geometry_is_clamped_to_a_short_work_area() {
        // 1024×600 work area: Setup's 680pt height doesn't fit.
        let short = Some(Rect::from_min_size(pos2(0.0, 25.0), vec2(1024.0, 600.0)));
        let cmds = chrome_commands(
            Some(Chrome::Transient),
            Chrome::Editor(EditorKind::Setup),
            outer(),
            short,
            FrameInsets::GUESS,
            true,
        );
        let max_h = 600.0 - TITLE_BAR_ALLOWANCE - 2.0 * SCREEN_MARGIN;
        assert!(cmds.contains(&ViewportCommand::InnerSize(vec2(600.0, max_h))));
        // A tiny work area clamps the minimum size too.
        let tiny = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(460.0, 400.0)));
        let cmds = chrome_commands(
            None,
            Chrome::Editor(EditorKind::History),
            None,
            tiny,
            FrameInsets::GUESS,
            true,
        );
        let min = cmds
            .iter()
            .find_map(|c| match c {
                ViewportCommand::MinInnerSize(s) => Some(*s),
                _ => None,
            })
            .unwrap();
        assert!(min.x <= 460.0 - 2.0 * SCREEN_MARGIN);
        assert!(min.y <= 400.0 - TITLE_BAR_ALLOWANCE - 2.0 * SCREEN_MARGIN);
    }

    /// Finding: editors were fitted with a guessed title-bar height; the
    /// measured native frame (outer − inner) is used once known.
    #[test]
    fn measured_frame_insets_replace_the_title_bar_guess() {
        let outer_r = Rect::from_min_max(pos2(100.0, 100.0), pos2(708.0, 788.0));
        let inner_r = Rect::from_min_max(pos2(104.0, 144.0), pos2(704.0, 784.0));
        let insets = FrameInsets::measure(Some(outer_r), Some(inner_r)).unwrap();
        assert_eq!(
            insets,
            FrameInsets {
                left: 4.0,
                top: 44.0,
                right: 4.0,
                bottom: 4.0
            }
        );
        // A chromeless window has nothing to measure.
        assert!(FrameInsets::measure(Some(inner_r), Some(inner_r)).is_none());

        let short = Some(Rect::from_min_size(pos2(0.0, 25.0), vec2(1024.0, 600.0)));
        let cmds = chrome_commands(
            Some(Chrome::Transient),
            Chrome::Editor(EditorKind::Setup),
            Some(Rect::from_min_size(pos2(900.0, 300.0), vec2(520.0, 380.0))),
            short,
            insets,
            true,
        );
        let max_h = 600.0 - 44.0 - 4.0 - 2.0 * SCREEN_MARGIN;
        assert!(
            cmds.contains(&ViewportCommand::InnerSize(vec2(600.0, max_h))),
            "{cmds:?}"
        );
        // The outer position leaves the measured frame inside the work area.
        let pos = cmds
            .iter()
            .find_map(|c| match c {
                ViewportCommand::OuterPosition(p) => Some(*p),
                _ => None,
            })
            .expect("moved inside");
        assert_eq!(pos.x + 4.0 + 600.0 + 4.0, 1024.0 - SCREEN_MARGIN);
        assert_eq!(pos.y, 25.0 + SCREEN_MARGIN);
    }

    /// Finding: a 768-pt work area, Setup (680 inner) at outer y=70 with a
    /// 32-pt title bar was judged to fit — the check started at the outer
    /// origin but added only the inner height. Its bottom was y=782.
    #[test]
    fn the_complete_outer_frame_is_fitted_not_just_the_inner_height() {
        let work_area = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1366.0, 768.0)));
        let insets = FrameInsets {
            left: 0.0,
            top: 32.0,
            right: 0.0,
            bottom: 0.0,
        };
        let at = Some(Rect::from_min_size(pos2(400.0, 70.0), vec2(520.0, 380.0)));
        let cmds = chrome_commands(
            Some(Chrome::Transient),
            Chrome::Editor(EditorKind::Setup),
            at,
            work_area,
            insets,
            true,
        );
        let inner = cmds
            .iter()
            .find_map(|c| match c {
                ViewportCommand::InnerSize(s) => Some(*s),
                _ => None,
            })
            .unwrap();
        let pos = cmds
            .iter()
            .find_map(|c| match c {
                ViewportCommand::OuterPosition(p) => Some(*p),
                _ => None,
            })
            .expect("moved up so the footer stays on screen");
        assert_eq!(inner, vec2(600.0, 680.0), "it fits once moved");
        let bottom = pos.y + insets.top + inner.y + insets.bottom;
        assert!(bottom <= 768.0 - SCREEN_MARGIN, "outer bottom {bottom}");
        assert_eq!(pos.y, 768.0 - SCREEN_MARGIN - 712.0);
        assert_eq!(pos.x, 400.0, "x already fit");

        // Taller than the work area: the outer frame is the work area
        // (minus margins); the inner size is what is left inside it.
        let (size, pos) = fit_outer_frame(vec2(600.0, 900.0), at, work_area, insets);
        assert_eq!(size.y, 768.0 - 2.0 * SCREEN_MARGIN - 32.0);
        assert_eq!(pos.unwrap().y, SCREEN_MARGIN);
    }

    #[test]
    fn returning_to_a_transient_state_restores_chromeless_and_resets_min_size() {
        let cmds = chrome_commands(
            Some(Chrome::Editor(EditorKind::History)),
            Chrome::Transient,
            outer(),
            wa(),
            FrameInsets::GUESS,
            true,
        );
        assert!(cmds.contains(&ViewportCommand::MinInnerSize(Vec2::ZERO)));
        assert!(cmds.contains(&ViewportCommand::Decorations(false)));
        assert!(cmds.contains(&ViewportCommand::Resizable(false)));
        assert!(cmds.contains(&ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop)));
        // The min size is reset before anything can shrink the window.
        assert_eq!(cmds[0], ViewportCommand::MinInnerSize(Vec2::ZERO));
    }

    #[test]
    fn repeated_transitions_are_idempotent() {
        let to_editor = |from| {
            chrome_commands(
                from,
                Chrome::Editor(EditorKind::Settings),
                outer(),
                wa(),
                FrameInsets::GUESS,
                true,
            )
        };
        let to_transient = |from| {
            chrome_commands(
                from,
                Chrome::Transient,
                outer(),
                wa(),
                FrameInsets::GUESS,
                true,
            )
        };
        let first_in = to_editor(Some(Chrome::Transient));
        let first_out = to_transient(Some(Chrome::Editor(EditorKind::Settings)));
        for _ in 0..3 {
            assert_eq!(to_editor(Some(Chrome::Transient)), first_in);
            assert_eq!(
                to_transient(Some(Chrome::Editor(EditorKind::Settings))),
                first_out
            );
        }
        // Staying put sends nothing, so calling it every frame is free.
        assert!(to_editor(Some(Chrome::Editor(EditorKind::Settings))).is_empty());
        assert!(to_transient(Some(Chrome::Transient)).is_empty());
        // The window is built chromeless: the first transient state has
        // nothing to undo.
        assert!(to_transient(None).is_empty());
        // Editor → editor re-titles and re-sizes.
        let switch = chrome_commands(
            Some(Chrome::Editor(EditorKind::Settings)),
            Chrome::Editor(EditorKind::Setup),
            outer(),
            wa(),
            FrameInsets::GUESS,
            true,
        );
        assert!(switch.contains(&ViewportCommand::Title("clipt9n Setup".into())));
        assert!(switch.contains(&ViewportCommand::InnerSize(
            EditorKind::Setup.initial_size()
        )));
    }

    #[test]
    fn linux_editors_stay_chromeless() {
        let cmds = chrome_commands(
            Some(Chrome::Transient),
            Chrome::Editor(EditorKind::History),
            outer(),
            None,
            FrameInsets::GUESS,
            false,
        );
        assert!(!cmds
            .iter()
            .any(|c| matches!(c, ViewportCommand::Decorations(_))));
        // Round-10 finding: a Linux editor stayed always-on-top while the
        // user worked in another app (it stays open on blur). The level
        // is independent of native decorations.
        assert!(
            cmds.contains(&ViewportCommand::WindowLevel(WindowLevel::Normal)),
            "{cmds:?}"
        );
        assert!(cmds.contains(&ViewportCommand::InnerSize(
            EditorKind::History.initial_size()
        )));
        let back = chrome_commands(
            Some(Chrome::Editor(EditorKind::History)),
            Chrome::Transient,
            outer(),
            None,
            FrameInsets::GUESS,
            false,
        );
        assert!(!back.iter().any(|c| matches!(
            c,
            ViewportCommand::Decorations(_) | ViewportCommand::MinInnerSize(_)
        )));
        assert!(
            back.contains(&ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop)),
            "{back:?}"
        );
    }

    /// Round-10 finding: a Linux editor had neither a title bar nor a
    /// way to move it. Chromeless editors get a drag strip (StartDrag);
    /// native ones and transient windows don't.
    #[test]
    fn chromeless_editors_get_a_drag_strip() {
        let settings = AppState::ShowingHistory {
            model: Default::default(),
        };
        assert_eq!(
            drag_strip_title(&settings, false),
            Some(EditorKind::History.title())
        );
        assert_eq!(drag_strip_title(&settings, true), None);
        assert_eq!(drag_strip_title(&AppState::Showing, false), None);

        // Dragging the strip starts a native window drag.
        let ctx = egui::Context::default();
        let mut started = false;
        let events = [
            vec![egui::Event::PointerMoved(egui::pos2(100.0, 10.0))],
            vec![egui::Event::PointerButton {
                pos: egui::pos2(100.0, 10.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }],
            vec![egui::Event::PointerMoved(egui::pos2(140.0, 30.0))],
            vec![egui::Event::PointerMoved(egui::pos2(180.0, 40.0))],
        ];
        for events in events {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                crate::ui::widgets::drag_strip(ui, "clipt9n History");
            });
            out.textures_delta.clear();
            started |= out
                .viewport_output
                .values()
                .any(|v| v.commands.contains(&ViewportCommand::StartDrag));
        }
        assert!(started, "dragging the strip moves the window");
    }

    // -----------------------------------------------------------------
    // Native close
    // -----------------------------------------------------------------

    use super::super::test_support::test_app;
    use super::super::ClipApp;

    fn app_in(state: AppState) -> (tempfile::TempDir, ClipApp) {
        let dir = tempfile::tempdir().unwrap();
        let glossary_path = dir.path().join("glossary.toml");
        std::fs::write(&glossary_path, "").unwrap();
        let mut app = test_app(glossary_path);
        app.app_state = state;
        (dir, app)
    }

    /// One UI pass with a native close request; returns the root
    /// viewport's commands.
    fn close_pass(app: &mut ClipApp) -> Vec<ViewportCommand> {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        let mut out = ctx.run_ui(input, |ui| app.render(ui));
        out.textures_delta.clear();
        out.viewport_output
            .remove(&egui::ViewportId::ROOT)
            .map(|v| v.commands)
            .unwrap_or_default()
    }

    /// One UI pass with the window reporting `fullscreen`; returns the
    /// root viewport's commands.
    fn pass_with_fullscreen(app: &mut ClipApp, fullscreen: bool) -> Vec<ViewportCommand> {
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .fullscreen = Some(fullscreen);
        let mut out = ctx.run_ui(input, |ui| app.render(ui));
        out.textures_delta.clear();
        out.viewport_output
            .remove(&egui::ViewportId::ROOT)
            .map(|v| v.commands)
            .unwrap_or_default()
    }

    /// Round-7 finding: History put in native fullscreen, closed from its
    /// footer, then the picker summoned — the reused window stayed
    /// fullscreen (winit defers decoration / resizability changes until
    /// fullscreen ends). The picker now exits fullscreen first and sends
    /// its chrome and geometry once the window is windowed.
    #[test]
    fn the_picker_after_a_fullscreen_editor_exits_fullscreen_first() {
        let (_dir, mut app) = app_in(AppState::Showing);
        app.last_chrome = Some(Chrome::Editor(EditorKind::History));
        let is_geometry = |c: &ViewportCommand| {
            matches!(
                c,
                ViewportCommand::Decorations(_)
                    | ViewportCommand::Resizable(_)
                    | ViewportCommand::InnerSize(_)
                    | ViewportCommand::WindowLevel(_)
            )
        };

        let first = pass_with_fullscreen(&mut app, true);
        assert!(
            first.contains(&ViewportCommand::Fullscreen(false)),
            "{first:?}"
        );
        assert!(!first.iter().any(is_geometry), "{first:?}");

        let waiting = pass_with_fullscreen(&mut app, true);
        assert!(!waiting.iter().any(is_geometry), "{waiting:?}");
        assert!(
            !waiting.contains(&ViewportCommand::Fullscreen(false)),
            "asked once"
        );

        let windowed = pass_with_fullscreen(&mut app, false);
        if native_editor_chrome() {
            assert!(
                windowed.contains(&ViewportCommand::Decorations(false)),
                "{windowed:?}"
            );
        }
        assert!(
            windowed
                .iter()
                .any(|c| matches!(c, ViewportCommand::InnerSize(_))),
            "{windowed:?}"
        );
    }

    #[test]
    fn native_close_hides_a_clean_editor_without_quitting() {
        let (_dir, mut app) = app_in(AppState::ShowingHistory {
            model: crate::ui::history::HistoryModel::default(),
        });
        let cmds = close_pass(&mut app);
        assert!(cmds.contains(&ViewportCommand::CancelClose));
        assert!(matches!(app.app_state, AppState::Idle));
    }

    #[test]
    fn native_close_on_a_dirty_glossary_asks_first() {
        let (_dir, mut app) = app_in(AppState::Idle);
        let mut model = app.build_glossary_model();
        model.entries.push(crate::glossary::GlossaryEntry {
            source: "unsaved".into(),
            target: "work".into(),
            languages: vec!["*".into()],
            note: None,
        });
        app.app_state = AppState::ShowingGlossary { model };
        let cmds = close_pass(&mut app);
        assert!(cmds.contains(&ViewportCommand::CancelClose));
        match &app.app_state {
            AppState::ShowingGlossary { model } => assert!(model.confirm_discard),
            other => panic!("closed a dirty editor: {}", other.label()),
        }
    }

    #[test]
    fn tray_quit_is_not_cancelled_by_an_open_editor() {
        let (_dir, mut app) = app_in(AppState::ShowingHistory {
            model: crate::ui::history::HistoryModel::default(),
        });
        app.request_quit(&egui::Context::default());
        assert!(app.quitting, "clean editor + nothing held quits");
        let cmds = close_pass(&mut app);
        assert!(!cmds.contains(&ViewportCommand::CancelClose));
    }

    fn wa() -> Option<Rect> {
        Some(Rect::from_min_size(pos2(0.0, 25.0), vec2(1440.0, 768.0)))
    }

    /// One pass of the picker with the window at `outer`, on Linux with one
    /// display of `size`; the size and position it asks for.
    fn placed(
        app: &mut ClipApp,
        size: (u32, u32),
        outer: Option<Rect>,
    ) -> (Option<Vec2>, Option<Pos2>) {
        app.displays = vec![MonitorRects::whole((0, 0), size).cut_to(app.desktop_work_area)];
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        let info = input.viewports.entry(egui::ViewportId::ROOT).or_default();
        info.outer_rect = outer;
        info.monitor_size = Some(vec2(size.0 as f32, size.1 as f32));
        let mut out = ctx.run_ui(input, |ui| app.apply_window_size(ui.ctx()));
        out.textures_delta.clear();
        let root = out.viewport_output.remove(&egui::ViewportId::ROOT);
        let (mut size, mut pos) = (None, None);
        for cmd in root.map(|v| v.commands).unwrap_or_default() {
            match cmd {
                ViewportCommand::InnerSize(s) => size = Some(s),
                ViewportCommand::OuterPosition(p) => pos = Some(p),
                _ => {}
            }
        }
        (size, pos)
    }

    /// An app that shows the picker with 40 actions.
    fn long_picker() -> (tempfile::TempDir, ClipApp) {
        let (dir, mut app) = app_in(AppState::Showing);
        let entries: String = (0..40)
            .map(|i| format!("[[action]]\nid = \"a{i}\"\nname = \"A{i}\"\ndoes = \"rewrite\"\n"))
            .collect();
        let list = crate::actions::Actions::parse(&entries, dir.path(), &app.cfg).unwrap();
        app.prompt_model.actions = list.rows_for_picker(&app.cfg);
        app.prompt_model.clipboard_text = "Hallo Welt".into();
        (dir, app)
    }

    /// Finding: the picker with many actions on a 1366×768 screen had its
    /// last rows and the footer below the edge.
    #[test]
    fn a_long_picker_stays_on_a_small_linux_display() {
        if cfg!(target_os = "macos") || cfg!(target_os = "windows") {
            return; // these name their real work area
        }
        let (_dir, mut app) = long_picker();
        let at = |x, y, size| Some(Rect::from_min_size(pos2(x, y), size));
        let hidden = at(423.0, 194.0, vec2(520.0, 380.0));
        let (size, pos) = placed(&mut app, (1366, 768), hidden);
        let (size, pos) = (size.unwrap(), pos.unwrap());
        assert!(size.y > 600.0, "{size}");
        assert_eq!(pos.x, 423.0, "only as far as needed");
        assert!((pos.y + size.y - 760.0).abs() < 0.01, "{pos}");
        // The window manager puts it somewhere else when it is shown.
        app.settle_again();
        assert_eq!(
            placed(&mut app, (1366, 768), at(423.0, 149.0, size)),
            (None, Some(pos)),
            "back, at the same size"
        );
        assert_eq!(
            placed(&mut app, (1366, 768), at(pos.x, pos.y, size)),
            (None, None)
        );

        // A panel at the bottom: above it.
        let (_dir, mut app) = long_picker();
        app.desktop_work_area = Some([0, 0, 1366, 728]);
        let (size, pos) = placed(&mut app, (1366, 768), hidden);
        let (size, pos) = (size.unwrap(), pos.unwrap());
        assert!(size.y > 600.0, "{size}");
        assert!((pos.y + size.y - 720.0).abs() < 0.01, "{pos}");

        // Lower than the picker: it gets less height.
        let (_dir, mut app) = long_picker();
        let (size, pos) = placed(&mut app, (1024, 600), hidden);
        assert_eq!(size.unwrap().y, 600.0 - 2.0 * SCREEN_MARGIN);
        assert_eq!(pos.unwrap().y, SCREEN_MARGIN);
        // Wayland says no position, so only the size is fitted.
        let (_dir, mut app) = long_picker();
        let (size, pos) = placed(&mut app, (1024, 600), None);
        assert_eq!(size.unwrap().y, 600.0 - 2.0 * SCREEN_MARGIN);
        assert_eq!(pos, None);
    }

    #[test]
    fn a_window_is_fitted_again_only_where_it_was_just_placed() {
        let now = std::time::Instant::now();
        let at = |y| Some(Rect::from_min_size(pos2(100.0, y), vec2(520.0, 700.0)));
        let size = vec2(520.0, 700.0);
        let mut settling = Settling::new(size, size, at(300.0), now);
        assert!(settling.refit(at(300.0), wa(), now).is_empty(), "as asked");
        assert!(settling.refit(None, wa(), now).is_empty());
        let moved = settling.refit(at(400.0), wa(), now);
        assert!(
            matches!(moved[..], [ViewportCommand::OuterPosition(_)]),
            "{moved:?}"
        );
        assert!(
            settling.refit(at(400.0), wa(), now).is_empty(),
            "asked once: a tiling window manager refuses"
        );
        // Later it was the user.
        let later = now + SETTLE + std::time::Duration::from_millis(1);
        assert!(settling.refit(at(500.0), wa(), later).is_empty());
        // On a smaller display than the one it was sized for.
        let small = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0)));
        let moved = settling.refit(at(450.0), small, now);
        assert_eq!(moved[0], ViewportCommand::InnerSize(vec2(520.0, 584.0)));
        assert_eq!(moved.len(), 2);
    }

    #[test]
    fn a_chromeless_editor_moves_inside_too() {
        let at = Some(Rect::from_min_size(pos2(423.0, 149.0), vec2(520.0, 380.0)));
        let small = Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1366.0, 768.0)));
        let kind = Chrome::Editor(EditorKind::Settings);
        let cmds = chrome_commands(None, kind, at, small, FrameInsets::GUESS, false);
        let height = EditorKind::Settings.initial_size().y;
        assert!(
            cmds.contains(&ViewportCommand::OuterPosition(pos2(423.0, 760.0 - height))),
            "{cmds:?}"
        );
    }

    #[test]
    fn no_work_area_leaves_size_and_placement_alone() {
        let (s, p) = fit_to_work_area(vec2(520.0, 2000.0), None, None);
        assert_eq!(s, vec2(520.0, 2000.0));
        assert!(p.is_none());
    }

    #[test]
    fn tall_sizes_clamp_to_the_work_area_minus_margins() {
        let (s, _) = fit_to_work_area(vec2(520.0, 900.0), None, wa());
        assert_eq!(s, vec2(520.0, 768.0 - 2.0 * SCREEN_MARGIN));
    }

    #[test]
    fn a_window_hanging_off_the_bottom_moves_inside() {
        let outer = Rect::from_min_size(pos2(100.0, 500.0), vec2(520.0, 176.0));
        let (s, p) = fit_to_work_area(vec2(520.0, 600.0), Some(outer), wa());
        assert_eq!(s.y, 600.0);
        let p = p.expect("moved");
        assert_eq!(p.x, 100.0);
        assert_eq!(p.y + 600.0, 25.0 + 768.0 - SCREEN_MARGIN);
    }

    #[test]
    fn a_window_that_fits_does_not_move() {
        let outer = Rect::from_min_size(pos2(100.0, 100.0), vec2(520.0, 470.0));
        let (_, p) = fit_to_work_area(vec2(520.0, 520.0), Some(outer), wa());
        assert!(p.is_none());
    }

    #[test]
    fn a_window_above_the_top_edge_moves_down() {
        let outer = Rect::from_min_size(pos2(100.0, 0.0), vec2(520.0, 470.0));
        let (_, p) = fit_to_work_area(vec2(520.0, 470.0), Some(outer), wa());
        assert_eq!(p, Some(pos2(100.0, 25.0 + SCREEN_MARGIN)));
    }
}
