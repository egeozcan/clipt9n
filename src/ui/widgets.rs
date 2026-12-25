//! Shared, themed building blocks for every clipt9n window.
//!
//! Stock egui widgets (TextEdit, ComboBox, RadioButton, ScrollArea…) are
//! styled through [`super::theme::style`]. The components here are the
//! ones stock egui can't express; each one
//!
//! * reads colours from [`theme::palette`] so it follows dark/light,
//! * declares role + name + state through `Response::widget_info`, and
//! * paints the 2px focus ring ([`focus_ring`]) when it has keyboard focus.
//!
//! Views must use [`button`] / [`checkbox`] instead of raw `ui.button(` /
//! `ui.checkbox(` (enforced by `tests/ui_lint.rs` once views migrate).

use std::sync::Arc;

use egui::{
    pos2, vec2, Align, Color32, Context, CornerRadius, FontId, Galley, Id, Key, Layout, Modifiers,
    Painter, Pos2, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder,
    Vec2, ViewportCommand, WidgetInfo,
};

use super::theme::{self, size, space, text, Palette, RADIUS_CARD, RADIUS_CONTROL};

// ===================================================================
// Visual state
// ===================================================================

/// The visual state a custom widget paints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualState {
    Rest,
    Hover,
    Pressed,
    /// Keyboard focus (rest colours + focus ring).
    Focus,
    Disabled,
}

fn forced_id() -> Id {
    Id::unique("clipt9n.widgets.forced_state")
}

/// Enter pressed with no focused widget to own it: the window's default
/// action (Review's Copy, size-confirm's Send, …). A focused control — a
/// button, the Source disclosure, a checkbox — owns Enter (egui already
/// activates it), so the default never fires on top of it. Call after
/// drawing, so focus reflects this pass.
pub fn unowned_enter(ctx: &Context) -> bool {
    ctx.input(|i| i.key_pressed(egui::Key::Enter)) && ctx.memory(|m| m.focused().is_none())
}

/// A key that moves the selection.
pub(crate) fn moves(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    use egui::Key;
    match key {
        Key::ArrowUp | Key::ArrowDown => !modifiers.any(),
        Key::Tab => !modifiers.any() || modifiers.shift_only(),
        _ => false,
    }
}

/// A key that goes down, unless it only changes what others do.
pub(crate) fn is_key_press(event: &egui::Event) -> bool {
    use egui::Key;
    let egui::Event::Key {
        key, pressed: true, ..
    } = event
    else {
        return false;
    };
    !matches!(
        key,
        Key::ShiftLeft
            | Key::ShiftRight
            | Key::ControlLeft
            | Key::ControlRight
            | Key::AltLeft
            | Key::AltRight
            | Key::SuperLeft
            | Key::SuperRight
            | Key::CapsLock
            | Key::NumLock
            | Key::ScrollLock
            | Key::Fn
    )
}

/// Whether somebody who writes a text for another app can have done this:
/// everything that comes from the keyboard, except the few keys with which
/// one reads in this window. What a key writes comes behind it, as text.
pub(crate) fn is_writing(event: &egui::Event) -> bool {
    use egui::{Event, ImeEvent, Key};
    match event {
        Event::Key { key, modifiers, .. } if is_key_press(event) => {
            let turns_page = matches!(key, Key::PageUp | Key::PageDown) && !modifiers.any();
            !turns_page && !moves(*key, *modifiers)
        }
        Event::Copy | Event::Cut | Event::Paste(_) | Event::PasteImage(_) => true,
        Event::Ime(ImeEvent::Commit(text) | ImeEvent::Preedit { text, .. }) => !text.is_empty(),
        _ => false,
    }
}

/// Where the first of these is in a batch. If the app was busy, a word can
/// come in one: what follows its first letter is no command.
pub(crate) fn first_written(events: &[egui::Event]) -> Option<usize> {
    events.iter().position(is_writing)
}

fn focused_control_id() -> Id {
    Id::unique("clipt9n.widgets.focused_control")
}

/// Remember what Enter does on `resp` while it holds keyboard focus (the
/// shared controls call this), for focus-following footer hints.
fn note_focus(ui: &Ui, resp: &Response, action: &str) {
    if resp.has_focus() {
        let pass = ui.ctx().cumulative_pass_nr();
        let entry = (pass, resp.id, action.to_lowercase());
        ui.ctx()
            .data_mut(|d| d.insert_temp(focused_control_id(), entry));
    }
}

/// What a plain Enter does right now, for footer hints: `None` when no
/// widget holds focus (the window's default action runs — the hint as
/// written is right); `Some(Some(action))` when a shared control (button,
/// checkbox, …) holds focus and Enter activates it; `Some(None)` when
/// another widget (a text field, a list row) holds focus. Call after the
/// focusable widgets of this pass are drawn.
pub fn enter_target(ctx: &Context) -> Option<Option<String>> {
    let focused = ctx.memory(|m| m.focused())?;
    let pass = ctx.cumulative_pass_nr();
    let noted: Option<(u64, Id, String)> = ctx.data(|d| d.get_temp(focused_control_id()));
    Some(
        noted
            .filter(|(p, id, _)| *p == pass && *id == focused)
            .map(|(_, _, action)| action),
    )
}

/// Footer hints with plain-Enter hints following focus: while a control
/// other than the window's default holds focus, Enter activates *it*, so
/// the hint names that control ("↵ discard") instead of the default
/// action; any other focused widget hides the Enter hint.
fn hints_following_focus(ctx: &Context, hints: &[Hint<'_>]) -> Vec<(String, String)> {
    let target = enter_target(ctx);
    hints
        .iter()
        .filter_map(|&(keys, label)| {
            if keys != "Enter" {
                return Some((keys.to_owned(), label.to_owned()));
            }
            match &target {
                None => Some((keys.to_owned(), label.to_owned())),
                Some(Some(action)) => Some((keys.to_owned(), action.clone())),
                Some(None) => None,
            }
        })
        .collect()
}

/// Modifiers carried by the input event that activated a control this
/// pass: the Enter/Space press (keyboard) or the primary-button release
/// (pointer). Not the end-of-pass modifier state — a Shift released later
/// in the same input batch still counts for the activation it was held for.
pub fn activation_modifiers(ctx: &Context) -> egui::Modifiers {
    ctx.input(|i| {
        i.events
            .iter()
            .rev()
            .find_map(|e| match e {
                egui::Event::Key {
                    key: egui::Key::Enter | egui::Key::Space,
                    pressed: true,
                    modifiers,
                    ..
                }
                | egui::Event::PointerButton {
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                    ..
                } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or(i.modifiers)
    })
}

/// Whether this pass has a press of `key` whose **own** event carried
/// ⌘ or Ctrl. The end-of-batch modifier state is not used: a plain press
/// followed by ⌘ going down in the same input batch is a plain press.
pub fn command_key_pressed(ctx: &Context, key: egui::Key) -> bool {
    ctx.input(|i| i.events.iter().any(|e| is_command_press(e, key)))
}

fn is_command_press(event: &egui::Event, key: egui::Key) -> bool {
    matches!(
        event,
        egui::Event::Key {
            key: k,
            pressed: true,
            modifiers,
            ..
        } if *k == key && (modifiers.command || modifiers.ctrl || modifiers.mac_cmd)
    )
}

/// ⌘/Ctrl+Enter as an editor's submit shortcut: it works from the text
/// field (or with nothing focused) but a focused control owns it, as
/// with [`unowned_enter`]. Call **before** drawing the editor: the press
/// is matched on its own event's modifiers and removed from the input,
/// so the text widget never sees it (and never turns it into a newline).
pub fn take_command_enter(ctx: &Context) -> bool {
    let unowned = ctx.memory(|m| m.focused().is_none()) || ctx.text_edit_focused();
    unowned
        && ctx.input_mut(|i| {
            let hit = i
                .events
                .iter()
                .position(|e| is_command_press(e, egui::Key::Enter));
            hit.map(|idx| i.events.remove(idx)).is_some()
        })
}

/// Expose a disclosure button's expanded/collapsed state to assistive
/// tech (the chevron alone only shows it visually). Call after any click
/// on it was handled, with the resulting state.
pub fn mark_disclosure(ctx: &Context, id: Id, expanded: bool) {
    ctx.accesskit_node_builder(id, |node| node.set_expanded(expanded));
}

/// Render every custom widget in `state` regardless of pointer/focus.
/// For the control-gallery screenshot test only; `None` restores normal
/// behaviour.
#[doc(hidden)]
pub fn force_visual_state(ctx: &Context, state: Option<VisualState>) {
    ctx.data_mut(|d| match state {
        Some(s) => {
            d.insert_temp(forced_id(), s);
        }
        None => {
            d.remove::<VisualState>(forced_id());
        }
    });
}

fn forced(ui: &Ui) -> Option<VisualState> {
    ui.ctx().data(|d| d.get_temp::<VisualState>(forced_id()))
}

/// The state to paint for `resp`.
pub fn visual_state(ui: &Ui, resp: &Response) -> VisualState {
    if let Some(s) = forced(ui) {
        return s;
    }
    if !ui.is_enabled() || !resp.enabled() {
        VisualState::Disabled
    } else if resp.is_pointer_button_down_on() {
        VisualState::Pressed
    } else if resp.hovered() {
        VisualState::Hover
    } else if resp.has_focus() {
        VisualState::Focus
    } else {
        VisualState::Rest
    }
}

fn is_focused(ui: &Ui, resp: &Response) -> bool {
    match forced(ui) {
        Some(s) => s == VisualState::Focus,
        None => resp.has_focus(),
    }
}

/// A painter that paints disabled widgets at full opacity: our disabled
/// colours are already the contrast-checked `ink_3` / `surface_2`, so
/// egui's extra `disabled_alpha` fade would push them below 4.5:1.
fn painter_for(ui: &Ui, state: VisualState) -> Painter {
    let mut p = ui.painter().clone();
    if !ui.is_enabled() && state == VisualState::Disabled {
        let a = ui.visuals().disabled_alpha();
        if a > 0.0 {
            // `multiply_opacity` clamps its factor to ≤ 1, so undo the
            // fade by setting the opacity directly.
            let o = (p.opacity() / a).min(1.0);
            p.set_opacity(o);
        }
    }
    p
}

// ===================================================================
// Focus ring
// ===================================================================

/// Paint the 2px `accent_text` focus ring (with a 2px surface-coloured
/// gap) around `rect`, whose corners have radius `radius`.
pub fn paint_focus_ring(painter: &Painter, p: &Palette, rect: Rect, radius: u8) {
    let painter = painter.with_clip_rect(painter.clip_rect().expand(5.0));
    let r = radius as f32;
    painter.rect_stroke(
        rect.expand(1.0),
        CornerRadius::same((r + 1.0) as u8),
        Stroke::new(2.0, p.surface),
        StrokeKind::Middle,
    );
    painter.rect_stroke(
        rect.expand(FOCUS_RING_OUTSET - 1.0),
        CornerRadius::same((r + 3.0) as u8),
        Stroke::new(2.0, p.accent_text),
        StrokeKind::Middle,
    );
}

/// Paint the focus ring around `resp` when (and only when) it has
/// keyboard focus.
/// How far [`paint_focus_ring`] reaches outside the focused rect.
pub const FOCUS_RING_OUTSET: f32 = 4.0;

/// Programmatic focus: take keyboard focus *and* scroll the widget, focus
/// ring included, into the visible part of every enclosing scroll area —
/// a field that receives typing must never sit below a pinned footer or
/// outside the clip rect.
pub fn focus_and_reveal(ui: &Ui, resp: &Response) {
    resp.request_focus();
    ui.scroll_to_rect(resp.rect.expand(FOCUS_RING_OUTSET), None);
}

/// How far the keys of this pass move a text of `height` that has the focus as
/// `id`. It keeps the arrow keys, which would move the focus otherwise.
pub fn scrolled_by_keys(ctx: &Context, id: Id, height: f32) -> f32 {
    let keep_arrows = egui::EventFilter {
        vertical_arrows: true,
        ..Default::default()
    };
    ctx.memory_mut(|memory| memory.set_focus_lock_filter(id, keep_arrows));
    // A page keeps a row of the one before.
    let row = 18.0;
    let page = (height - row).max(row);
    ctx.input(|input| {
        let steps = [
            (egui::Key::ArrowDown, -row),
            (egui::Key::ArrowUp, row),
            (egui::Key::PageDown, -page),
            (egui::Key::PageUp, page),
            (egui::Key::End, -1e6),
            (egui::Key::Home, 1e6),
        ];
        let pressed = steps.iter().filter(|(key, _)| input.key_pressed(*key));
        pressed.map(|(_, step)| step).sum()
    })
}

/// Keyboard focus (Tab, Shift+Tab, arrows, assistive tech) that lands on a
/// widget inside this scroll area's content scrolls it — focus ring
/// included — into the area's visible viewport. Call it last inside every
/// `ScrollArea::show` content closure of a body that sits above a pinned
/// strip or footer: the viewport already ends at the pinned part, so a
/// field that receives typing is never hidden behind it. Pointer focus is
/// left alone (a clicked widget is visible already).
pub fn reveal_keyboard_focus(ui: &Ui) {
    let ctx = ui.ctx();
    let Some(id) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let Some(resp) = ctx.read_response(id) else {
        return;
    };
    if !resp.gained_focus()
        || resp.layer_id != ui.layer_id()
        || matches!(resp.focused_via(), None | Some(egui::FocusDirection::None))
            && !ctx.input(|i| i.events.iter().any(is_accesskit_focus))
    {
        return;
    }
    // Only widgets laid out in this scroll area's content. What stands below
    // the area, over a part of the content that is scrolled out of view, can
    // be seen outside of it.
    let seen = resp.interact_rect;
    let is_elsewhere = seen.is_positive() && !ui.clip_rect().expand(1.0).contains_rect(seen);
    if is_elsewhere || !ui.min_rect().contains_rect(resp.rect) {
        return;
    }
    // Immediate: typing must not land in a field that is still sliding in.
    ui.scroll_to_rect_animation(
        resp.rect.expand(FOCUS_RING_OUTSET),
        None,
        egui::style::ScrollAnimation::none(),
    );
}

fn is_accesskit_focus(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::AccessKitActionRequest(r) if r.action == egui::accesskit::Action::Focus
    )
}

/// Shows the text field `id` for a secret. What is in it never reaches a
/// clipboard, also not while it is shown as plain text: Copy and Cut do
/// nothing, and selecting it doesn't offer it to other apps, as X11 and
/// Wayland do with selected text.
pub fn secret_field<R>(ui: &mut Ui, id: Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    if ui.memory(|m| m.has_focus(id)) {
        ui.input_mut(|i| {
            i.events
                .retain(|event| !matches!(event, egui::Event::Copy | egui::Event::Cut));
        });
    }
    let commands = ui.output(|o| o.commands.len());
    let shown = add(ui);
    ui.output_mut(|o| o.commands.truncate(commands));
    shown
}

pub fn focus_ring(ui: &Ui, resp: &Response) {
    focus_ring_radius(ui, resp, RADIUS_CONTROL);
}

fn focus_ring_radius(ui: &Ui, resp: &Response, radius: u8) {
    if is_focused(ui, resp) {
        paint_focus_ring(ui.painter(), theme::palette(ui), resp.rect, radius);
    }
}

// ===================================================================
// Icons
// ===================================================================

/// Minimal painted icon set. Vector shapes, never font glyphs, so they
/// can't render as tofu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Check,
    X,
    ChevronRight,
    ChevronDown,
    Search,
    Copy,
    Trash,
    Pencil,
    Plus,
    Warning,
    Info,
    Spinner,
    Lock,
    Eye,
    EyeOff,
    Book,
    Undo,
}

impl Icon {
    pub const ALL: [Icon; 17] = [
        Icon::Check,
        Icon::X,
        Icon::ChevronRight,
        Icon::ChevronDown,
        Icon::Search,
        Icon::Copy,
        Icon::Trash,
        Icon::Pencil,
        Icon::Plus,
        Icon::Warning,
        Icon::Info,
        Icon::Spinner,
        Icon::Lock,
        Icon::Eye,
        Icon::EyeOff,
        Icon::Book,
        Icon::Undo,
    ];
}

/// Paint `icon` into `rect` (designed on a 16×16 grid) in `color`.
pub fn paint_icon(painter: &Painter, icon: Icon, rect: Rect, color: Color32) {
    let s = rect.width().min(rect.height());
    let rect = Rect::from_center_size(rect.center(), Vec2::splat(s));
    let w = (s / 16.0 * 1.6).max(1.0);
    let stroke = Stroke::new(w, color);
    let pt = |x: f32, y: f32| pos2(rect.left() + x * s, rect.top() + y * s);
    let line = |pts: &[(f32, f32)]| {
        let pts: Vec<Pos2> = pts.iter().map(|&(x, y)| pt(x, y)).collect();
        painter.add(Shape::line(pts, stroke));
    };
    let closed = |pts: Vec<Pos2>| {
        painter.add(Shape::closed_line(pts, stroke));
    };
    // Points on an arc around (cx, cy), angles in turns (0 = 3 o'clock,
    // clockwise because y grows downwards).
    let arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| -> Vec<Pos2> {
        let n = 24;
        (0..=n)
            .map(|i| {
                let t = from + (to - from) * i as f32 / n as f32;
                let a = t * std::f32::consts::TAU;
                pt(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect()
    };
    let quad = |p0: (f32, f32), c: (f32, f32), p1: (f32, f32)| -> Vec<Pos2> {
        let n = 16;
        (0..=n)
            .map(|i| {
                let t = i as f32 / n as f32;
                let u = 1.0 - t;
                let x = u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0;
                let y = u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1;
                pt(x, y)
            })
            .collect()
    };
    let dot = |x: f32, y: f32| painter.circle_filled(pt(x, y), w * 0.75, color);

    match icon {
        Icon::Check => line(&[(0.20, 0.53), (0.41, 0.73), (0.80, 0.29)]),
        Icon::X => {
            line(&[(0.27, 0.27), (0.73, 0.73)]);
            line(&[(0.73, 0.27), (0.27, 0.73)]);
        }
        Icon::ChevronRight => line(&[(0.40, 0.24), (0.66, 0.50), (0.40, 0.76)]),
        Icon::ChevronDown => line(&[(0.24, 0.40), (0.50, 0.66), (0.76, 0.40)]),
        Icon::Search => {
            closed(arc(0.44, 0.44, 0.25, 0.0, 1.0));
            line(&[(0.63, 0.63), (0.83, 0.83)]);
        }
        Icon::Copy => {
            painter.rect_stroke(
                Rect::from_min_max(pt(0.17, 0.33), pt(0.63, 0.83)),
                CornerRadius::same((s * 0.1) as u8),
                stroke,
                StrokeKind::Middle,
            );
            line(&[(0.37, 0.33), (0.37, 0.25), (0.40, 0.17), (0.75, 0.17)]);
            line(&[
                (0.75, 0.17),
                (0.83, 0.25),
                (0.83, 0.60),
                (0.80, 0.66),
                (0.63, 0.66),
            ]);
        }
        Icon::Trash => {
            line(&[(0.18, 0.27), (0.82, 0.27)]);
            line(&[(0.39, 0.27), (0.39, 0.17), (0.61, 0.17), (0.61, 0.27)]);
            line(&[(0.27, 0.27), (0.31, 0.83), (0.69, 0.83), (0.73, 0.27)]);
            line(&[(0.44, 0.42), (0.44, 0.68)]);
            line(&[(0.56, 0.42), (0.56, 0.68)]);
        }
        Icon::Pencil => {
            closed(vec![
                pt(0.18, 0.82),
                pt(0.22, 0.64),
                pt(0.64, 0.22),
                pt(0.78, 0.36),
                pt(0.36, 0.78),
            ]);
            line(&[(0.55, 0.31), (0.69, 0.45)]);
        }
        Icon::Plus => {
            line(&[(0.50, 0.22), (0.50, 0.78)]);
            line(&[(0.22, 0.50), (0.78, 0.50)]);
        }
        Icon::Warning => {
            closed(vec![pt(0.50, 0.15), pt(0.88, 0.82), pt(0.12, 0.82)]);
            line(&[(0.50, 0.40), (0.50, 0.59)]);
            dot(0.50, 0.70);
        }
        Icon::Info => {
            closed(arc(0.50, 0.50, 0.36, 0.0, 1.0));
            line(&[(0.50, 0.46), (0.50, 0.69)]);
            dot(0.50, 0.33);
        }
        Icon::Spinner => {
            let t = painter.ctx().input(|i| i.time) as f32;
            let start = (t * 1.2).fract();
            painter.add(Shape::line(
                arc(0.50, 0.50, 0.33, start, start + 0.72),
                stroke,
            ));
            painter.ctx().request_repaint();
        }
        Icon::Lock => {
            painter.rect_stroke(
                Rect::from_min_max(pt(0.22, 0.45), pt(0.78, 0.84)),
                CornerRadius::same((s * 0.1) as u8),
                stroke,
                StrokeKind::Middle,
            );
            let mut shackle = vec![pt(0.34, 0.45)];
            shackle.extend(arc(0.50, 0.33, 0.16, 0.5, 1.0));
            shackle.push(pt(0.66, 0.45));
            painter.add(Shape::line(shackle, stroke));
            dot(0.50, 0.64);
        }
        Icon::Eye | Icon::EyeOff => {
            let mut almond = quad((0.10, 0.50), (0.50, 0.12), (0.90, 0.50));
            almond.extend(
                quad((0.90, 0.50), (0.50, 0.88), (0.10, 0.50))
                    .into_iter()
                    .skip(1),
            );
            closed(almond);
            closed(arc(0.50, 0.50, 0.12, 0.0, 1.0));
            if icon == Icon::EyeOff {
                line(&[(0.18, 0.18), (0.82, 0.82)]);
            }
        }
        Icon::Book => {
            // Open book: two pages meeting at the spine.
            let left = vec![
                pt(0.50, 0.30),
                pt(0.40, 0.24),
                pt(0.12, 0.22),
                pt(0.12, 0.76),
                pt(0.40, 0.78),
                pt(0.50, 0.84),
            ];
            let right = vec![
                pt(0.50, 0.30),
                pt(0.60, 0.24),
                pt(0.88, 0.22),
                pt(0.88, 0.76),
                pt(0.60, 0.78),
                pt(0.50, 0.84),
            ];
            painter.add(Shape::line(left, stroke));
            painter.add(Shape::line(right, stroke));
            line(&[(0.50, 0.30), (0.50, 0.84)]);
        }
        Icon::Undo => {
            line(&[(0.36, 0.20), (0.16, 0.38), (0.36, 0.56)]);
            let mut back = vec![pt(0.16, 0.38), pt(0.60, 0.38)];
            back.extend(arc(0.60, 0.60, 0.22, -0.25, 0.25));
            back.push(pt(0.40, 0.82));
            painter.add(Shape::line(back, stroke));
        }
    }
}

/// Allocate a `size`-point square and paint `icon` in it. Decorative: no
/// AccessKit node (pair it with visible text or use [`icon_button`]).
pub fn icon(ui: &mut Ui, icon: Icon, size: f32, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_icon(ui.painter(), icon, rect, color);
    }
    resp
}

// ===================================================================
// Buttons
// ===================================================================

/// Button emphasis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The one loud action of a window (lime in dark, olive in light).
    Primary,
    /// Bordered neutral action.
    Secondary,
    /// Borderless, for toolbars and low-emphasis actions.
    Ghost,
    /// Destructive action.
    Danger,
    /// Low-emphasis destructive action (borderless, red text) — e.g.
    /// Discard next to a Primary Copy.
    DangerGhost,
}

struct ButtonColors {
    fill: Color32,
    border: Option<Color32>,
    ink: Color32,
}

fn button_colors(p: &Palette, kind: Kind, state: VisualState) -> ButtonColors {
    use VisualState::*;
    if state == Disabled {
        let ghost = matches!(kind, Kind::Ghost | Kind::DangerGhost);
        return ButtonColors {
            fill: if ghost {
                Color32::TRANSPARENT
            } else {
                p.surface_2
            },
            border: (!ghost).then_some(p.border_soft),
            ink: p.ink_3,
        };
    }
    match kind {
        Kind::Primary => ButtonColors {
            fill: match state {
                Hover => p.primary_hover(),
                Pressed => p.primary_pressed(),
                _ => p.primary,
            },
            border: None,
            ink: p.primary_ink,
        },
        Kind::Secondary => ButtonColors {
            fill: match state {
                Hover | Pressed => p.surface_3,
                _ => p.surface_2,
            },
            border: Some(match state {
                Hover | Pressed => p.ink_3,
                _ => p.control_border,
            }),
            ink: p.ink,
        },
        Kind::Ghost => ButtonColors {
            fill: match state {
                Hover | Pressed => p.surface_3,
                _ => Color32::TRANSPARENT,
            },
            border: None,
            ink: match state {
                Hover | Pressed => p.ink,
                _ => p.ink_2,
            },
        },
        Kind::Danger => ButtonColors {
            fill: match state {
                Hover | Pressed => Palette::over(p.bad_soft, p.surface),
                _ => p.surface_2,
            },
            border: Some(p.bad),
            ink: p.bad,
        },
        Kind::DangerGhost => ButtonColors {
            fill: match state {
                Hover | Pressed => Palette::over(p.bad_soft, p.surface),
                _ => Color32::TRANSPARENT,
            },
            border: None,
            ink: p.bad,
        },
    }
}

pub const ICON_SIZE: f32 = 16.0;
const ICON_GAP: f32 = 6.0;

fn layout(ui: &Ui, s: &str, font: FontId, color: Color32) -> Arc<Galley> {
    ui.painter().layout_no_wrap(s.to_owned(), font, color)
}

/// Width [`button`] allocates for `label` — for callers that must decide
/// whether a row of buttons fits before drawing it.
pub fn button_width(ui: &Ui, kind: Kind, label: &str, icon: Option<Icon>) -> f32 {
    let h = theme::control_height(ui.ctx());
    let font = theme::strong_font(ui.ctx(), size::BODY);
    let text_w = layout(ui, label, font, Color32::PLACEHOLDER).size().x;
    let icon_w = icon.map_or(0.0, |_| ICON_SIZE + ICON_GAP);
    button_width_for(kind, label, text_w, icon_w, h)
}

fn button_width_for(kind: Kind, label: &str, text_w: f32, icon_w: f32, h: f32) -> f32 {
    // Ghost buttons read as links: tight padding, no minimum width, so
    // their text sits close to the content edge.
    let ghost = matches!(kind, Kind::Ghost | Kind::DangerGhost);
    let pad = if ghost { 8.0 } else { 14.0 };
    (pad * 2.0 + icon_w + text_w)
        .max(h)
        .max(if label.is_empty() || ghost { 0.0 } else { 64.0 })
}

/// A themed button. The accessible name is the visible `label`.
pub fn button(ui: &mut Ui, kind: Kind, label: &str, icon: Option<Icon>) -> Response {
    let h = theme::control_height(ui.ctx());
    let font = theme::strong_font(ui.ctx(), size::BODY);
    let galley = layout(ui, label, font, Color32::PLACEHOLDER);
    let icon_w = icon.map_or(0.0, |_| ICON_SIZE + ICON_GAP);
    let w = button_width_for(kind, label, galley.size().x, icon_w, h);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let enabled = ui.is_enabled();
    let name = label.to_owned();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
    note_focus(ui, &resp, label);

    if ui.is_rect_visible(rect) {
        let state = visual_state(ui, &resp);
        let p = theme::palette(ui);
        let c = button_colors(p, kind, state);
        let painter = painter_for(ui, state);
        painter.rect(
            rect,
            RADIUS_CONTROL,
            c.fill,
            c.border.map_or(Stroke::NONE, |b| Stroke::new(1.0, b)),
            StrokeKind::Inside,
        );
        let content_w = icon_w + galley.size().x;
        let mut x = rect.center().x - content_w / 2.0;
        if let Some(i) = icon {
            let r = Rect::from_center_size(
                pos2(x + ICON_SIZE / 2.0, rect.center().y),
                Vec2::splat(ICON_SIZE),
            );
            paint_icon(&painter, i, r, c.ink);
            x += icon_w;
        }
        let y = rect.center().y - galley.size().y / 2.0;
        painter.galley(pos2(x, y).round(), galley, c.ink);
        focus_ring(ui, &resp);
    }
    resp
}

/// Square icon-only ghost button with an accessible name and tooltip.
pub fn icon_button(ui: &mut Ui, icon: Icon, a11y_label: &str) -> Response {
    let h = theme::control_height(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(h), Sense::click());
    show_icon_button(ui, rect, &resp, icon, a11y_label);
    resp.on_hover_text(a11y_label)
}

/// [`icon_button`] as the widget `id`, with a tooltip that says more.
pub fn icon_tool_button(ui: &mut Ui, id: Id, icon: Icon, a11y_label: &str, tip: &str) -> Response {
    let (_, rect) = ui.allocate_space(Vec2::splat(theme::control_height(ui.ctx())));
    let resp = ui.interact(rect, id, Sense::click());
    show_icon_button(ui, rect, &resp, icon, a11y_label);
    resp.on_hover_text(tip)
}

fn show_icon_button(ui: &Ui, rect: Rect, resp: &Response, icon: Icon, a11y_label: &str) {
    let enabled = ui.is_enabled();
    let name = a11y_label.to_owned();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
    note_focus(ui, resp, a11y_label);
    if ui.is_rect_visible(rect) {
        let state = visual_state(ui, resp);
        let p = theme::palette(ui);
        let c = button_colors(p, Kind::Ghost, state);
        let painter = painter_for(ui, state);
        painter.rect_filled(rect, RADIUS_CONTROL, c.fill);
        paint_icon(
            &painter,
            icon,
            Rect::from_center_size(rect.center(), Vec2::splat(ICON_SIZE)),
            c.ink,
        );
        focus_ring(ui, resp);
    }
}

/// A borderless toolbar button that a letter presses as well.
#[derive(Clone, Copy, Debug)]
pub struct Tool<'a> {
    pub label: &'a str,
    /// Shown behind the label, as plain text.
    pub letter: Option<char>,
    /// Whether the letter works now. While it types into a field instead,
    /// it isn't shown; the button stays as wide as it is.
    pub letter_works: bool,
    /// For a toggle: whether it is on.
    pub selected: Option<bool>,
}

const TOOL_PAD: f32 = 8.0;

fn letter_width(ctx: &Context, letter: Option<char>) -> f32 {
    letter.map_or(0.0, |letter| {
        6.0 + ctx.fonts_mut(|f| f.glyph_width(&FontId::proportional(size::BODY), letter))
    })
}

/// Width [`tool_button`] allocates.
pub fn tool_button_width(ctx: &Context, tool: &Tool<'_>) -> f32 {
    let font = theme::strong_font(ctx, size::BODY);
    let text = ctx.fonts_mut(|f| {
        f.layout_no_wrap(tool.label.to_owned(), font, Color32::PLACEHOLDER)
            .size()
            .x
    });
    (2.0 * TOOL_PAD + text + letter_width(ctx, tool.letter)).ceil()
}

/// Draw `tool` as the widget `id`. The accessible name is the label.
pub fn tool_button(ui: &mut Ui, id: Id, tool: &Tool<'_>) -> Response {
    let width = tool_button_width(ui.ctx(), tool);
    let (_, rect) = ui.allocate_space(vec2(width, theme::control_height(ui.ctx())));
    let resp = ui.interact(rect, id, Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| match tool.selected {
        Some(on) => WidgetInfo::selected(Role::Button, enabled, on, tool.label),
        None => WidgetInfo::labeled(Role::Button, enabled, tool.label),
    });
    let letter = tool.letter.filter(|_| tool.letter_works);
    if let Some(letter) = letter.filter(|_| enabled) {
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_keyboard_shortcut(letter.to_string());
        });
    }
    note_focus(ui, &resp, tool.label);

    if ui.is_rect_visible(rect) {
        let state = visual_state(ui, &resp);
        let p = theme::palette(ui);
        let mut c = button_colors(p, Kind::Ghost, state);
        if tool.selected == Some(true) && state != VisualState::Disabled {
            c.fill = Palette::over(p.accent_soft, p.surface);
            c.ink = p.ink;
        }
        let painter = painter_for(ui, state);
        painter.rect_filled(rect, RADIUS_CONTROL, c.fill);
        let font = theme::strong_font(ui.ctx(), size::BODY);
        let label = layout(ui, tool.label, font, Color32::PLACEHOLDER);
        // It doesn't move when the letter stops working.
        let x = if tool.letter.is_some() {
            rect.left() + TOOL_PAD
        } else {
            rect.center().x - label.size().x / 2.0
        };
        let y = rect.center().y - label.size().y / 2.0;
        painter.galley(pos2(x, y).round(), label, c.ink);
        if let Some(letter) = letter {
            painter.text(
                pos2(rect.right() - TOOL_PAD, rect.center().y).round(),
                egui::Align2::RIGHT_CENTER,
                letter,
                FontId::proportional(size::BODY),
                p.ink_3,
            );
        }
        focus_ring(ui, &resp);
    }
    resp
}

// ===================================================================
// Menus and combo boxes
// ===================================================================

/// An item of an open menu or combo box: `true` when it is chosen, which
/// closes the menu. egui closes one only for a click of the pointer, not
/// for Enter, Space or a screen reader.
pub fn menu_item(ui: &mut Ui, selected: bool, label: impl Into<egui::WidgetText>) -> bool {
    let label: egui::WidgetText = label.into();
    let resp = ui.selectable_label(selected, label);
    focus_ring(ui, &resp);
    let chosen = resp.clicked();
    if chosen {
        ui.close();
    }
    chosen
}

/// [`menu_item`] for one of the values `current` can have.
pub fn menu_value<T: PartialEq>(
    ui: &mut Ui,
    current: &mut T,
    value: T,
    label: impl Into<egui::WidgetText>,
) {
    if menu_item(ui, *current == value, label) {
        *current = value;
    }
}

/// Show a combo box with [`menu_item`]s, and its focus ring.
pub fn combo_box(ui: &mut Ui, combo: egui::ComboBox, items: impl FnOnce(&mut Ui)) -> Response {
    let shown = combo.show_ui(ui, items);
    let button = shown.response;
    if shown.inner.is_some() {
        let open = egui::ComboBox::is_open(ui.ctx(), button.id);
        menu_shown(ui, &button, open);
    }
    focus_ring(ui, &button);
    button
}

/// The menu of `button`: opens with it, and has [`menu_item`]s.
pub fn button_menu(ui: &mut Ui, button: &Response, items: impl FnOnce(&mut Ui)) {
    if egui::Popup::menu(button).show(items).is_some() {
        let popup = egui::Popup::default_response_id(button);
        let open = egui::Popup::is_id_open(ui.ctx(), popup);
        menu_shown(ui, button, open);
    }
}

/// A menu closed by keyboard gives the focus back to its button; it would
/// otherwise be nowhere, and Tab start from the top of the window.
fn menu_shown(ui: &Ui, button: &Response, still_open: bool) {
    if !still_open && !ui.input(|i| i.pointer.any_click()) {
        button.request_focus();
    }
}

// ===================================================================
// Checkbox
// ===================================================================

/// Themed checkbox: `control_border` box, `accent_text` tick, focus ring.
/// Role `CheckBox`, name = `label`, state = `*checked`.
pub fn checkbox(ui: &mut Ui, checked: &mut bool, label: &str) -> Response {
    let box_size = 16.0;
    let gap = space::S;
    let galley = layout(
        ui,
        label,
        FontId::proportional(size::BODY),
        Color32::PLACEHOLDER,
    );
    let h = galley.size().y.max(theme::control_height(ui.ctx()) - 4.0);
    let w = box_size
        + if label.is_empty() {
            0.0
        } else {
            gap + galley.size().x
        };
    let (rect, mut resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let enabled = ui.is_enabled();
    let (value, name) = (*checked, label.to_owned());
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, value, &name));
    note_focus(ui, &resp, "toggle");

    if ui.is_rect_visible(rect) {
        let state = visual_state(ui, &resp);
        let p = theme::palette(ui);
        let painter = painter_for(ui, state);
        let b = Rect::from_min_size(
            pos2(rect.left(), rect.center().y - box_size / 2.0),
            Vec2::splat(box_size),
        );
        let (fill, border, tick, ink) = match state {
            VisualState::Disabled => (p.surface_2, p.border_soft, p.ink_3, p.ink_3),
            VisualState::Hover | VisualState::Pressed => (
                p.surface_3,
                if value { p.accent_text } else { p.ink_3 },
                p.accent_text,
                p.ink,
            ),
            _ => (
                p.surface_2,
                if value {
                    p.accent_text
                } else {
                    p.control_border
                },
                p.accent_text,
                p.ink,
            ),
        };
        let fill = if value && state != VisualState::Disabled {
            Palette::over(p.accent_soft, fill)
        } else {
            fill
        };
        painter.rect(b, 4, fill, Stroke::new(1.0, border), StrokeKind::Inside);
        if value {
            paint_icon(&painter, Icon::Check, b.shrink(1.0), tick);
        }
        if !label.is_empty() {
            let pos = pos2(b.right() + gap, rect.center().y - galley.size().y / 2.0);
            painter.galley(pos.round(), galley, ink);
        }
        if is_focused(ui, &resp) {
            paint_focus_ring(ui.painter(), p, b, 4);
        }
    }
    resp
}

// ===================================================================
// Segmented control
// ===================================================================

const SEGMENTED_INSET: f32 = 2.0;

/// Width [`segmented`] allocates for these labels — so a neighbour can
/// size itself to leave room instead of overlapping it.
pub fn segmented_width(ui: &Ui, labels: &[&str]) -> f32 {
    let font = FontId::proportional(size::BODY);
    let seg_w = labels
        .iter()
        .map(|l| layout(ui, l, font.clone(), Color32::PLACEHOLDER).size().x)
        .fold(0.0_f32, f32::max)
        + 2.0 * space::M
        + 4.0;
    seg_w * labels.len() as f32 + 2.0 * SEGMENTED_INSET
}

/// ≤3-option enum picker: equal-width segments on a recessed track, the
/// selected one raised. Each segment is a focusable button announced
/// with its selected state (like stock `selectable_value`). Returns the
/// union response; `changed()` is set when the value changed.
pub fn segmented<T: PartialEq + Clone>(
    ui: &mut Ui,
    current: &mut T,
    options: &[(T, &str)],
) -> Response {
    let p = theme::palette(ui);
    let h = theme::control_height(ui.ctx());
    let font = FontId::proportional(size::BODY);
    let galleys: Vec<Arc<Galley>> = options
        .iter()
        .map(|(_, l)| layout(ui, l, font.clone(), Color32::PLACEHOLDER))
        .collect();
    let seg_w = galleys.iter().map(|g| g.size().x).fold(0.0_f32, f32::max) + 2.0 * space::M + 4.0;
    let inset = SEGMENTED_INSET;
    let total = vec2(seg_w * options.len() as f32 + 2.0 * inset, h);
    let (track, mut resp) = ui.allocate_exact_size(total, Sense::hover());
    let track_id = resp.id;
    let enabled = ui.is_enabled();
    let forced_state = forced(ui);
    let disabled = !enabled || forced_state == Some(VisualState::Disabled);
    let state_for_painter = if disabled {
        VisualState::Disabled
    } else {
        VisualState::Rest
    };
    let painter = painter_for(ui, state_for_painter);
    painter.rect_filled(track, RADIUS_CONTROL, p.segmented_track());
    let first_unselected = options.iter().position(|(v, _)| *v != *current);
    let mut changed = false;
    for (i, ((value, label), galley)) in options.iter().zip(galleys).enumerate() {
        let selected = *current == *value;
        let rect = Rect::from_min_size(
            pos2(track.left() + inset + seg_w * i as f32, track.top() + inset),
            vec2(seg_w, h - 2.0 * inset),
        );
        let r = ui.interact(rect, track_id.with(("segment", i)), Sense::click());
        let name = (*label).to_owned();
        r.widget_info(|| WidgetInfo::selected(Role::Button, enabled, selected, &name));
        if r.clicked() && !selected {
            *current = value.clone();
            changed = true;
        }
        // Forced states (gallery) apply to one representative segment.
        let state = match forced_state {
            Some(VisualState::Hover | VisualState::Pressed) if Some(i) != first_unselected => {
                VisualState::Rest
            }
            Some(VisualState::Focus) if !selected => VisualState::Rest,
            Some(s) => s,
            None => visual_state(ui, &r),
        };
        let (fill, ink) = match (selected, state) {
            (_, VisualState::Disabled) => (
                if selected {
                    p.surface_2
                } else {
                    Color32::TRANSPARENT
                },
                p.ink_3,
            ),
            (true, _) => (p.segmented_thumb(), p.ink),
            (false, VisualState::Hover | VisualState::Pressed) => (p.surface_2, p.ink),
            (false, _) => (Color32::TRANSPARENT, p.ink_2),
        };
        if fill != Color32::TRANSPARENT {
            painter.rect(
                rect,
                RADIUS_CONTROL - 1,
                fill,
                if selected && !p.dark {
                    Stroke::new(1.0, p.border_soft)
                } else {
                    Stroke::NONE
                },
                StrokeKind::Inside,
            );
        }
        let pos = rect.center() - galley.size() / 2.0;
        painter.galley(pos.round(), galley, ink);
        let focused = match forced_state {
            Some(s) => s == VisualState::Focus && selected,
            None => r.has_focus(),
        };
        if focused {
            paint_focus_ring(ui.painter(), p, rect, RADIUS_CONTROL - 1);
        }
        resp |= r;
    }
    if changed {
        resp.mark_changed();
    }
    resp
}

// ===================================================================
// Key caps
// ===================================================================

/// One key of a shortcut: macOS symbol, spoken/plain fallback, and the
/// non-mac text form.
fn key_forms(token: &str) -> (Option<char>, &str, String) {
    // (mac symbol, mac text fallback, other-platform text)
    match token.to_ascii_lowercase().as_str() {
        "cmd" | "command" | "mod" => (Some('⌘'), "Cmd", "Ctrl".into()),
        "ctrl" | "control" => (Some('⌃'), "Ctrl", "Ctrl".into()),
        "alt" | "opt" | "option" => (Some('⌥'), "Opt", "Alt".into()),
        "shift" => (Some('⇧'), "Shift", "Shift".into()),
        "enter" | "return" => (Some('↵'), "Enter", "Enter".into()),
        "backspace" => (Some('⌫'), "Backspace", "Backspace".into()),
        "up" => (Some('↑'), "Up", "Up".into()),
        "down" => (Some('↓'), "Down", "Down".into()),
        "left" => (Some('←'), "Left", "Left".into()),
        "right" => (Some('→'), "Right", "Right".into()),
        "esc" | "escape" => (None, "Esc", "Esc".into()),
        _ => (None, "", token.to_owned()),
    }
}

/// Display text of a shortcut spec such as `"Cmd+Enter"`, `"Esc"` or
/// `"Shift+Up"`.
///
/// On macOS modifiers become `⌘ ⌥ ⇧ ⌃ ↵` (joined without separators,
/// like the menu bar) — but any symbol the loaded fonts lack
/// (`has_glyph`) falls back to its text form, and then the whole spec is
/// joined with `+`. Elsewhere it is `Ctrl+Alt+Shift+Enter` style.
pub fn key_label(spec: &str, mac: bool, mut has_glyph: impl FnMut(char) -> bool) -> String {
    let tokens: Vec<&str> = spec
        .split('+')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    if !mac {
        return tokens
            .iter()
            .map(|t| key_forms(t).2)
            .collect::<Vec<_>>()
            .join("+");
    }
    let mut all_symbols = true;
    let parts: Vec<String> = tokens
        .iter()
        .map(|t| {
            let (sym, fallback, other) = key_forms(t);
            match sym {
                Some(c) if has_glyph(c) => c.to_string(),
                Some(_) => {
                    all_symbols = false;
                    fallback.to_owned()
                }
                None if fallback.is_empty() => other,
                None => {
                    all_symbols = false;
                    fallback.to_owned()
                }
            }
        })
        .collect();
    // Symbols read as one chord ("⌘↵", "⌘F"); a multi-letter word in the
    // chord ("Esc", or a font fallback like "Cmd") needs separators.
    let words = parts.iter().filter(|p| p.chars().count() > 1).count();
    if all_symbols || words == 0 || (tokens.len() == 1) {
        parts.concat()
    } else {
        parts.join("+")
    }
}

/// Spoken form of a shortcut spec for screen readers.
pub fn key_spoken(spec: &str, mac: bool) -> String {
    spec.split('+')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| match t.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "mod" if mac => "Command".to_owned(),
            "cmd" | "command" | "mod" => "Control".to_owned(),
            "ctrl" | "control" => "Control".to_owned(),
            "alt" | "opt" | "option" if mac => "Option".to_owned(),
            "alt" | "opt" | "option" => "Alt".to_owned(),
            "esc" | "escape" => "Escape".to_owned(),
            _ => key_forms(t).2,
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn kbd_font() -> FontId {
    FontId::monospace(size::CAPTION)
}

/// Text of a shortcut spec as [`kbd`] shows it, without the cap.
pub fn key_text(ui: &Ui, spec: &str) -> String {
    let font = kbd_font();
    ui.ctx()
        .fonts_mut(|f| key_label(spec, cfg!(target_os = "macos"), |c| f.has_glyph(&font, c)))
}

/// Platform-aware key cap (`⌘↵` on macOS, `Ctrl+Enter` elsewhere).
/// Non-focusable; exposes the spoken form as its accessible name.
pub fn kbd(ui: &mut Ui, spec: &str) -> Response {
    kbd_for(ui, spec, cfg!(target_os = "macos"))
}

/// [`kbd`] with an explicit platform (tests and the gallery render both).
pub fn kbd_for(ui: &mut Ui, spec: &str, mac: bool) -> Response {
    let font = kbd_font();
    let shown = ui
        .ctx()
        .fonts_mut(|f| key_label(spec, mac, |c| f.has_glyph(&font, c)));
    let p = theme::palette(ui);
    let galley = layout(ui, &shown, font, p.ink_2);
    let size = vec2((galley.size().x + 10.0).max(20.0), 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let spoken = key_spoken(spec, mac);
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &spoken));
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect(
            rect,
            4,
            p.surface_3,
            Stroke::new(
                1.0,
                if p.dark {
                    p.border_soft
                } else {
                    p.control_border.gamma_multiply(0.35)
                },
            ),
            StrokeKind::Inside,
        );
        let pos = rect.center() - galley.size() / 2.0;
        painter.galley(pos.round(), galley, p.ink_2);
    }
    resp
}

// ===================================================================
// Pills, banners, empty states
// ===================================================================

/// Semantic tone of pills and banners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    Accent,
    Warn,
    Bad,
    Good,
}

fn tone_colors(p: &Palette, tone: Tone) -> (Color32, Color32) {
    // (fill composited over surface, foreground)
    match tone {
        Tone::Neutral => (p.surface_3, p.ink_2),
        Tone::Accent => (Palette::over(p.accent_soft, p.surface), p.accent_text),
        Tone::Warn => (Palette::over(p.warn_soft, p.surface), p.warn),
        Tone::Bad => (Palette::over(p.bad_soft, p.surface), p.bad),
        Tone::Good => (Palette::over(p.good_soft, p.surface), p.good),
    }
}

/// Width of a [`pill`].
pub fn pill_width(ui: &Ui, label: &str) -> f32 {
    let font = theme::strong_font(ui.ctx(), size::CAPTION);
    layout(ui, label, font, Color32::PLACEHOLDER).size().x + 2.0 * space::S + 2.0
}

/// What a [`banner`] is painted on.
pub fn banner_fill(ui: &Ui, tone: Tone) -> Color32 {
    tone_colors(theme::palette(ui), tone).0
}

/// Small rounded status label.
pub fn pill(ui: &mut Ui, tone: Tone, label: &str) -> Response {
    let p = theme::palette(ui);
    let (fill, fg) = tone_colors(p, tone);
    let font = theme::strong_font(ui.ctx(), size::CAPTION);
    let galley = layout(ui, label, font, fg);
    let size = vec2(galley.size().x + 2.0 * space::S + 2.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let name = label.to_owned();
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, &name));
    if ui.is_rect_visible(rect) {
        ui.painter().rect_filled(rect, 10, fill);
        let pos = rect.center() - galley.size() / 2.0;
        ui.painter().galley(pos.round(), galley, fg);
    }
    resp
}

/// Clickable pill (presets, the picker's `Held (N)` control). Role
/// `Button`, name = `label`; paints the focus ring when focused.
pub fn pill_button(ui: &mut Ui, tone: Tone, label: &str) -> Response {
    let p = theme::palette(ui);
    let font = theme::strong_font(ui.ctx(), size::SMALL);
    let galley = layout(ui, label, font, Color32::PLACEHOLDER);
    let h = 24.0;
    let size = vec2(galley.size().x + 2.0 * space::M, h);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let name = label.to_owned();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
    if ui.is_rect_visible(rect) {
        let state = visual_state(ui, &resp);
        let (fill, fg) = tone_colors(p, tone);
        let fill = match state {
            VisualState::Hover | VisualState::Pressed => {
                if tone == Tone::Neutral {
                    Palette::over(p.accent_soft, p.surface_3)
                } else {
                    Palette::over(
                        match tone {
                            Tone::Warn => p.warn_soft,
                            Tone::Bad => p.bad_soft,
                            Tone::Good => p.good_soft,
                            _ => p.accent_soft,
                        },
                        fill,
                    )
                }
            }
            _ => fill,
        };
        let fg = if tone == Tone::Neutral { p.ink } else { fg };
        let painter = painter_for(ui, state);
        painter.rect(
            rect,
            (h / 2.0) as u8,
            fill,
            if tone == Tone::Neutral {
                Stroke::new(1.0, p.border_soft)
            } else {
                Stroke::NONE
            },
            StrokeKind::Inside,
        );
        let pos = rect.center() - galley.size() / 2.0;
        painter.galley(pos.round(), galley, fg);
        if is_focused(ui, &resp) {
            paint_focus_ring(ui.painter(), p, rect, (h / 2.0) as u8);
        }
    }
    resp
}

/// The height [`banner`] takes for `message` at `width` — for windows that
/// size themselves to their content.
pub fn banner_height(ctx: &Context, width: f32, message: &str) -> f32 {
    let text = banner_text_height(ctx, width, message);
    text.max(ICON_SIZE) + 2.0 * BANNER_PAD_Y
}

/// The height of `text` in a [`banner`] of `width`.
pub fn banner_text_height(ctx: &Context, width: f32, text: &str) -> f32 {
    let font = FontId::proportional(size::BODY);
    let width = banner_text_width(width);
    let galley = ctx.fonts_mut(|f| f.layout(text.to_owned(), font, Color32::PLACEHOLDER, width));
    galley.size().y
}

/// Where the text of a [`banner`] begins.
pub const BANNER_TEXT_X: f32 = space::M + ICON_SIZE + space::S;
pub const BANNER_PAD_Y: f32 = 10.0;

/// How much of the `width` of a [`banner`] its text has.
pub fn banner_text_width(width: f32) -> f32 {
    (width - BANNER_TEXT_X - space::M).max(40.0)
}

/// Full-width status/error message. AccessKit role `Status` (or `Alert`
/// for [`Tone::Bad`]) with `live = polite`, so screen readers announce
/// it when it appears or changes.
pub fn banner(ui: &mut Ui, tone: Tone, message: &str) -> Response {
    // Painted (not a child Label) so the banner is a single AccessKit
    // node whose name is the message.
    let ink = theme::palette(ui).ink;
    let galley = ui.painter().layout(
        message.to_owned(),
        FontId::proportional(size::BODY),
        ink,
        banner_text_width(ui.available_width()),
    );
    let first_row_h = galley.rows.first().map_or(ICON_SIZE, |r| r.height());
    let height = galley.size().y.max(ICON_SIZE) + 2.0 * BANNER_PAD_Y;
    let resp = banner_card(ui, tone, height, BANNER_PAD_Y + first_row_h / 2.0, message);
    let text = resp.rect.min + vec2(BANNER_TEXT_X, BANNER_PAD_Y);
    ui.painter().galley(text.round(), galley, ink);
    resp
}

/// A [`banner`] that is one line high, for a window without room for all of
/// it. The whole message is read out, and shown under the pointer.
pub fn banner_line(ui: &mut Ui, tone: Tone, message: &str) -> Response {
    let ink = theme::palette(ui).ink;
    let font = FontId::proportional(size::BODY);
    let mut job = egui::text::LayoutJob::simple_singleline(message.to_owned(), font, ink);
    let width = banner_text_width(ui.available_width());
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = ui.painter().layout_job(job);
    let height = banner_height(ui.ctx(), f32::INFINITY, "x");
    let resp = banner_card(ui, tone, height, height / 2.0, message);
    let text = resp.rect.min + vec2(BANNER_TEXT_X, (height - galley.size().y) / 2.0);
    let is_cut = galley.elided;
    ui.painter().galley(text.round(), galley, ink);
    match is_cut {
        true => resp.on_hover_text(message),
        false => resp,
    }
}

/// A [`banner`] without its text, for one that holds more than that.
/// `icon_y` is the middle of the icon; `name` is read out.
pub fn banner_card(ui: &mut Ui, tone: Tone, height: f32, icon_y: f32, name: &str) -> Response {
    let p = theme::palette(ui);
    let (fill, fg) = tone_colors(p, tone);
    let glyph = match tone {
        Tone::Neutral | Tone::Accent => Icon::Info,
        Tone::Warn | Tone::Bad => Icon::Warning,
        Tone::Good => Icon::Check,
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, RADIUS_CARD, fill);
        let icon = rect.min + vec2(space::M + ICON_SIZE / 2.0, icon_y);
        let icon = Rect::from_center_size(icon, Vec2::splat(ICON_SIZE));
        paint_icon(painter, glyph, icon, fg);
    }
    let name = name.to_owned();
    let role = if tone == Tone::Bad {
        Role::Alert
    } else {
        Role::Status
    };
    resp.widget_info(|| WidgetInfo::labeled(role, true, &name));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_live(egui::accesskit::Live::Polite);
    });
    resp
}

/// Centered placeholder for empty lists ("No history yet").
pub fn empty_state(ui: &mut Ui, glyph: Icon, title: &str, body: &str) -> Response {
    let p = theme::palette(ui);
    ui.vertical_centered(|ui| {
        ui.add_space(space::XL);
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 24.0, p.surface_3);
        paint_icon(
            ui.painter(),
            glyph,
            Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
            p.ink_2,
        );
        ui.add_space(space::M);
        ui.add(egui::Label::new(text::title(title).color(p.ink)).selectable(false));
        ui.add_space(space::XS);
        ui.scope(|ui| {
            ui.set_max_width(320.0_f32.min(ui.available_width()));
            ui.add(
                egui::Label::new(text::small(body).color(p.ink_3))
                    .wrap()
                    .selectable(false),
            );
        });
        ui.add_space(space::XL);
    })
    .response
}

// ===================================================================
// Inputs
// ===================================================================

/// Search box: magnifier + borderless TextEdit + clear button inside one
/// control frame. Cmd/Ctrl+F focuses it. Returns the TextEdit response
/// (`changed()` also when cleared via the button).
pub fn search_field(ui: &mut Ui, query: &mut String, id: Id) -> Response {
    search_field_with_hint(ui, query, id, "Search")
}

/// [`search_field`] with custom placeholder text (also the a11y hint).
pub fn search_field_with_hint(ui: &mut Ui, query: &mut String, id: Id, hint: &str) -> Response {
    let shortcut = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F));
    if shortcut {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let p = theme::palette(ui);
    let h = theme::control_height(ui.ctx());
    let (rect, frame_resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    if shortcut {
        // Focus by shortcut also brings the field into view.
        ui.scroll_to_rect(rect.expand(FOCUS_RING_OUTSET), None);
    }
    let focused = ui.memory(|m| m.has_focus(id)) || forced(ui) == Some(VisualState::Focus);
    let disabled = !ui.is_enabled() || forced(ui) == Some(VisualState::Disabled);
    let hovered = frame_resp.hovered() || forced(ui) == Some(VisualState::Hover);
    let state = if disabled {
        VisualState::Disabled
    } else {
        VisualState::Rest
    };
    let painter = painter_for(ui, state);
    let border = if disabled {
        p.border_soft
    } else if focused {
        p.accent_text
    } else if hovered {
        p.ink_3
    } else {
        p.control_border
    };
    painter.rect(
        rect,
        RADIUS_CONTROL,
        if disabled {
            p.surface_2
        } else {
            p.input_fill()
        },
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    paint_icon(
        &painter,
        Icon::Search,
        Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), Vec2::splat(15.0)),
        p.ink_3,
    );
    let clear_w = if query.is_empty() { 0.0 } else { h - 4.0 };
    let text_rect = Rect::from_min_max(
        pos2(rect.left() + 30.0, rect.top()),
        pos2(rect.right() - 6.0 - clear_w, rect.bottom()),
    );
    let mut resp = ui
        .scope_builder(
            UiBuilder::new()
                .max_rect(text_rect)
                .layout(Layout::left_to_right(Align::Center)),
            |ui| {
                ui.spacing_mut().interact_size.y = 0.0;
                ui.add(
                    egui::TextEdit::singleline(query)
                        .id(id)
                        .frame(egui::Frame::NONE)
                        .hint_text(RichText::new(hint).color(p.ink_3))
                        .desired_width(text_rect.width())
                        .text_color(if disabled { p.ink_3 } else { p.ink }),
                )
            },
        )
        .inner;
    if !query.is_empty() {
        let btn_rect = Rect::from_center_size(
            pos2(rect.right() - 2.0 - clear_w / 2.0, rect.center().y),
            Vec2::splat(clear_w),
        );
        let clear = ui
            .scope_builder(UiBuilder::new().max_rect(btn_rect), |ui| {
                ui.spacing_mut().interact_size.y = clear_w;
                small_icon_button(ui, Icon::X, "Clear search", clear_w)
            })
            .inner;
        if clear.clicked() {
            query.clear();
            resp.mark_changed();
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    if focused {
        paint_focus_ring(ui.painter(), p, rect, RADIUS_CONTROL);
    }
    resp
}

fn small_icon_button(ui: &mut Ui, glyph: Icon, a11y_label: &str, side: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    let enabled = ui.is_enabled();
    let name = a11y_label.to_owned();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
    let p = theme::palette(ui);
    let state = if forced(ui).is_some() {
        VisualState::Rest
    } else {
        visual_state(ui, &resp)
    };
    let c = button_colors(p, Kind::Ghost, state);
    ui.painter().rect_filled(rect, 4, c.fill);
    paint_icon(
        ui.painter(),
        glyph,
        Rect::from_center_size(rect.center(), Vec2::splat(12.0)),
        c.ink,
    );
    if forced(ui).is_none() && resp.has_focus() {
        paint_focus_ring(ui.painter(), p, rect, 4);
    }
    resp.on_hover_text(a11y_label)
}

// ===================================================================
// Layout: sections, field rows, header, footer
// ===================================================================

/// Sentence-case section title with optional help line below.
pub fn section(ui: &mut Ui, title: &str, help: Option<&str>) -> Response {
    let p = theme::palette(ui);
    let resp = ui.add(egui::Label::new(text::body_strong(title).color(p.ink)).selectable(false));
    if let Some(help) = help {
        ui.add_space(-space::XS);
        ui.add(
            egui::Label::new(text::small(help).color(p.ink_3))
                .wrap()
                .selectable(false),
        );
    }
    ui.add_space(space::XS);
    resp
}

/// Width of the left-aligned label column in [`field_row`].
pub const FIELD_LABEL_WIDTH: f32 = 132.0;

/// One settings row: 132px left-aligned label, the control, and optional
/// help text *under the control*. The control is labelled by the label
/// for AccessKit, and gets the focus ring.
pub fn field_row(
    ui: &mut Ui,
    label: &str,
    help: Option<&str>,
    add_contents: impl FnOnce(&mut Ui) -> Response,
) -> Response {
    let p = theme::palette(ui);
    let h = theme::control_height(ui.ctx());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        let label_resp = ui
            .allocate_ui_with_layout(
                vec2(FIELD_LABEL_WIDTH, h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_size(vec2(FIELD_LABEL_WIDTH, h));
                    ui.add(
                        egui::Label::new(text::body(label).color(p.ink_2))
                            .truncate()
                            .selectable(false),
                    )
                },
            )
            .inner;
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            let resp = add_contents(ui).labelled_by(label_resp.id);
            focus_ring(ui, &resp);
            if let Some(help) = help {
                ui.add(
                    egui::Label::new(text::small(help).color(p.ink_3))
                        .wrap()
                        .selectable(false),
                );
            }
            resp
        })
        .inner
    })
    .inner
}

/// The user started to move the window.
#[derive(Debug, Clone, Copy)]
struct Moving {
    /// On egui's clock.
    since: f64,
    /// The window manager took the keyboard for it.
    took_keyboard: bool,
}

fn moving_id() -> Id {
    Id::unique("clipt9n.moving")
}

fn start_moving(ctx: &egui::Context) {
    let moving = Moving {
        since: ctx.input(|i| i.time),
        took_keyboard: false,
    };
    ctx.data_mut(|d| d.insert_temp(moving_id(), moving));
    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
}

/// Whether the window is without the focus only because it is being moved.
/// Some window managers take the keyboard as soon as the header is pressed,
/// and give it back afterwards. Has to see every change of the focus.
pub fn moving_took_focus(ctx: &egui::Context) -> bool {
    let Some(moving) = ctx.data(|d| d.get_temp::<Moving>(moving_id())) else {
        return false;
    };
    let (focused, now) = ctx.input(|i| (i.focused, i.time));
    let is_over = match moving.took_keyboard {
        true => focused,
        // Later, the user went to another window.
        false => now - moving.since > 1.0,
    };
    if is_over {
        ctx.data_mut(|d| d.remove::<Moving>(moving_id()));
        return false;
    }
    if !focused {
        let took_keyboard = true;
        let moving = Moving {
            took_keyboard,
            ..moving
        };
        ctx.data_mut(|d| d.insert_temp(moving_id(), moving));
    }
    !focused
}

/// Height of [`header`].
pub const HEADER_HEIGHT: f32 = 44.0;

/// Full-width 44px header for transient (chromeless) windows: brand dot,
/// title, muted subtitle, and a right-aligned slot (e.g. a [`pill`]).
/// Dragging its empty area moves the window (`ViewportCommand::StartDrag`).
pub fn header(
    ui: &mut Ui,
    title: &str,
    subtitle: Option<&str>,
    right: impl FnOnce(&mut Ui),
) -> Response {
    let p = theme::palette(ui);
    let (rect, drag) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEADER_HEIGHT), Sense::DRAG);
    if drag.drag_started() {
        start_moving(ui.ctx());
    }
    ui.painter().rect_filled(rect, 0, p.surface);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let inner = rect.shrink2(vec2(space::L, 0.0));
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = space::S;
    let (dot, _) = child.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    child
        .painter()
        .circle_filled(dot.center(), 4.0, theme::BRAND_LIME);
    if !p.dark {
        // Lime on paper is decorative only; a hairline keeps its edge.
        child.painter().circle_stroke(
            dot.center(),
            4.0,
            Stroke::new(1.0, p.accent_text.gamma_multiply(0.5)),
        );
    }
    // A name the user gave leaves room for a subtitle.
    let width = child.available_width() * if subtitle.is_some() { 0.5 } else { 1.0 };
    child.scope(|ui| {
        ui.set_max_width(width);
        ui.add(
            egui::Label::new(text::body_strong(title).color(p.ink))
                .truncate()
                .selectable(false),
        );
    });
    if let Some(sub) = subtitle {
        child.add(
            egui::Label::new(text::small(sub).color(p.ink_3))
                .truncate()
                .selectable(false),
        );
    }
    child.with_layout(Layout::right_to_left(Align::Center), right);
    drag
}

/// One opening of an editor window (a fresh model). Text fields are keyed
/// by it plus a stable item key and the field name ([`Self::field_id`]),
/// so per-field state — above all the undo history egui keeps per widget
/// id — never crosses from one row, slot or session into another: Undo in
/// one glossary row can't restore another row's text, and a reopened
/// editor can't recall what a discarded session typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EditorSession(u64);

impl Default for EditorSession {
    /// A new session, distinct from every earlier one in this process.
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl EditorSession {
    /// Widget id of the text field `key` (item + field name) in this
    /// session.
    pub fn field_id(self, key: impl std::hash::Hash + std::fmt::Debug) -> Id {
        Id::unique(("clipt9n.field", self.0, key))
    }
}

/// Height of [`drag_strip`].
pub const DRAG_STRIP_HEIGHT: f32 = 28.0;

/// Title strip for an editor window that has no native title bar (Linux):
/// the window's title, centred, over a full-width drag region — dragging
/// it moves the window (`ViewportCommand::StartDrag`).
pub fn drag_strip(ui: &mut Ui, title: &str) -> Response {
    let p = theme::palette(ui);
    let (rect, drag) =
        ui.allocate_exact_size(vec2(ui.available_width(), DRAG_STRIP_HEIGHT), Sense::DRAG);
    if drag.drag_started() {
        start_moving(ui.ctx());
    }
    ui.painter().rect_filled(rect, 0, p.surface_2);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        title,
        FontId::proportional(size::SMALL),
        p.ink_2,
    );
    drag.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TitleBar, true, title));
    drag
}

/// Height reserved by [`footer`]: a control plus 11px padding and a
/// hairline.
pub fn footer_height(ctx: &Context) -> f32 {
    theme::control_height(ctx) + 2.0 * 11.0 + 1.0
}

/// Key hint shown in a footer: `(shortcut spec, description)`, e.g.
/// `("Cmd+Enter", "Run")`. Pass them in priority order — the lowest
/// priority ones are dropped first when the footer is narrow.
pub type Hint<'a> = (&'a str, &'a str);

fn hint_width(ui: &Ui, (keys, label): Hint<'_>, mac: bool) -> f32 {
    let font = kbd_font();
    let shown = ui
        .ctx()
        .fonts_mut(|f| key_label(keys, mac, |c| f.has_glyph(&font, c)));
    let cap = (layout(ui, &shown, font, Color32::PLACEHOLDER).size().x + 10.0).max(20.0);
    let text = layout(
        ui,
        label,
        FontId::proportional(size::SMALL),
        Color32::PLACEHOLDER,
    )
    .size()
    .x;
    cap + 6.0 + text
}

/// In a horizontal layout, the room that is left for a text when ghost buttons
/// with `labels` stand behind it, at the right edge. `add` gets its width.
pub fn text_before_buttons<'a>(
    ui: &mut Ui,
    labels: impl Iterator<Item = &'a str>,
    add: impl FnOnce(&mut Ui, f32),
) {
    let gap = ui.spacing().item_spacing.x;
    let buttons: f32 = labels
        .map(|label| gap + button_width(ui, Kind::Ghost, label, None))
        .sum();
    let width = (ui.available_width() - buttons).floor().max(0.0);
    let size = vec2(width, theme::control_height(ui.ctx()));
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(width);
        add(ui, width);
    });
}

/// Lay out a row of `add` aligned to the right edge of `rect`, keeping
/// left-to-right registration order (so Tab order = visual order). Width
/// is remembered from the previous pass; the first pass is an invisible
/// sizing pass followed by a discard.
fn right_aligned_row(ui: &mut Ui, id: Id, rect: Rect, add: impl FnOnce(&mut Ui)) -> f32 {
    let prev: Option<f32> = ui.data(|d| d.get_temp(id));
    let w = prev.unwrap_or(rect.width());
    let row_rect = Rect::from_min_max(pos2(rect.right() - w, rect.top()), rect.max);
    let mut builder = UiBuilder::new()
        .max_rect(row_rect)
        .layout(Layout::left_to_right(Align::Center));
    if prev.is_none() {
        builder = builder.sizing_pass().invisible();
    }
    let mut child = ui.new_child(builder);
    child.spacing_mut().item_spacing.x = space::S;
    add(&mut child);
    let used = child.min_rect().width();
    if prev.is_none_or(|p| (p - used).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, used));
        ui.ctx().request_discard("right-aligned row width changed");
    }
    used
}

/// Paint the footer into `rect` (reserved earlier with
/// [`footer_height`]): key hints on the left, `actions` right-aligned and
/// never wrapping. Call it *after* drawing the body so Tab and
/// screen-reader order is body → footer. See [`with_footer`].
pub fn footer(ui: &mut Ui, rect: Rect, hints: &[Hint<'_>], actions: impl FnOnce(&mut Ui)) {
    footer_for(ui, rect, hints, cfg!(target_os = "macos"), actions);
}

/// [`footer`] with an explicit key-cap platform.
pub fn footer_for(
    ui: &mut Ui,
    rect: Rect,
    hints: &[Hint<'_>],
    mac: bool,
    actions: impl FnOnce(&mut Ui),
) {
    footer_impl(ui, rect, hints, mac, false, actions);
}

/// [`footer`] whose first hint is emphasized (body-strong, `ink`): the
/// window's main shortcut, e.g. the picker's "1–7 send now".
pub fn footer_emphasized(
    ui: &mut Ui,
    rect: Rect,
    hints: &[Hint<'_>],
    actions: impl FnOnce(&mut Ui),
) {
    footer_impl(ui, rect, hints, cfg!(target_os = "macos"), true, actions);
}

fn footer_impl(
    ui: &mut Ui,
    rect: Rect,
    hints: &[Hint<'_>],
    mac: bool,
    emphasize_first: bool,
    actions: impl FnOnce(&mut Ui),
) {
    let p = theme::palette(ui);
    ui.painter().rect_filled(rect, 0, p.surface);
    ui.painter().hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let inner = rect.shrink2(vec2(space::L, 0.0));
    let actions_w = right_aligned_row(
        ui,
        ui.scope_id().with("clipt9n.footer.actions"),
        inner,
        actions,
    );

    // Drawn after the body and the actions, so focus is this pass's.
    // The emphasized (picker) footer's Enter hint is already about the
    // focused row.
    let owned: Vec<(String, String)> = if emphasize_first {
        hints
            .iter()
            .map(|&(k, l)| (k.to_owned(), l.to_owned()))
            .collect()
    } else {
        hints_following_focus(ui.ctx(), hints)
    };
    let hints: Vec<Hint<'_>> = owned
        .iter()
        .map(|(k, l)| (k.as_str(), l.as_str()))
        .collect();
    let hints = hints.as_slice();
    let budget = inner.width() - actions_w - space::L;
    let gap = 14.0;
    let mut used = 0.0;
    let mut shown = Vec::new();
    for (i, &h) in hints.iter().enumerate() {
        let w = hint_width(ui, h, mac) + if i == 0 && emphasize_first { 8.0 } else { 0.0 };
        let extra = if shown.is_empty() { w } else { gap + w };
        if used + extra > budget {
            break;
        }
        used += extra;
        shown.push(h);
    }
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                inner.min,
                pos2(inner.left() + budget.max(0.0), inner.bottom()),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    for (i, (keys, label)) in shown.into_iter().enumerate() {
        if i > 0 {
            child.add_space(gap - child.spacing().item_spacing.x);
        }
        child.spacing_mut().item_spacing.x = 6.0;
        kbd_for(&mut child, keys, mac);
        let rich = if i == 0 && emphasize_first {
            text::body_strong(label).color(p.ink)
        } else {
            text::small(label).color(p.ink_3)
        };
        child.add(egui::Label::new(rich).selectable(false));
    }
}

/// [`with_footer`] with the first hint emphasized ([`footer_emphasized`]).
pub fn with_footer_emphasized<R>(
    ui: &mut Ui,
    hints: &[Hint<'_>],
    body: impl FnOnce(&mut Ui) -> R,
    actions: impl FnOnce(&mut Ui),
) -> R {
    with_footer_impl(ui, hints, true, body, actions)
}

/// Fill the whole window with `surface` and run `add` in a margin-less,
/// top-down `Ui` covering it — the root of every transient window.
pub fn transient_window<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = theme::palette(ui);
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(p.surface))
        .show(ui, |ui| {
            // No vertical spacing at this level: header, body and footer
            // abut exactly (sizes are computed from their heights).
            ui.spacing_mut().item_spacing = vec2(space::S, 0.0);
            add(ui)
        })
        .inner
}

/// Reserve the footer first, draw `body` in the remaining height, then
/// register the footer (body → footer focus order).
pub fn with_footer<R>(
    ui: &mut Ui,
    hints: &[Hint<'_>],
    body: impl FnOnce(&mut Ui) -> R,
    actions: impl FnOnce(&mut Ui),
) -> R {
    with_footer_impl(ui, hints, false, body, actions)
}

fn with_footer_impl<R>(
    ui: &mut Ui,
    hints: &[Hint<'_>],
    emphasize_first: bool,
    body: impl FnOnce(&mut Ui) -> R,
    actions: impl FnOnce(&mut Ui),
) -> R {
    let full = ui.available_rect_before_wrap();
    let fh = footer_height(ui.ctx());
    let split = (full.bottom() - fh).max(full.top());
    let body_rect = Rect::from_min_max(full.min, pos2(full.right(), split));
    let footer_rect = Rect::from_min_max(pos2(full.left(), split), full.max);
    let r = ui
        .scope_builder(UiBuilder::new().max_rect(body_rect), |ui| {
            ui.shrink_clip_rect(body_rect);
            body(ui)
        })
        .inner;
    footer_impl(
        ui,
        footer_rect,
        hints,
        cfg!(target_os = "macos"),
        emphasize_first,
        actions,
    );
    ui.advance_cursor_after_rect(full);
    r
}

// ===================================================================
// Confirm modal
// ===================================================================

/// Text of a [`confirm_modal`].
#[derive(Clone, Copy, Debug)]
pub struct Confirm<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub confirm: &'a str,
    pub cancel: &'a str,
    /// Paint the confirm action as [`Kind::Danger`] instead of Primary.
    pub danger: bool,
}

/// What the user did with a [`confirm_modal`] this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmOutcome {
    Open,
    Confirmed,
    Cancelled,
}

/// Modal confirmation dialog. Keyboard focus starts on the *safe* action
/// (cancel); Esc or a backdrop click cancels. While it is open the
/// app-level key handler should return early.
pub fn confirm_modal(ctx: &Context, id: Id, c: &Confirm<'_>) -> ConfirmOutcome {
    match question_modal(ctx, id, c) {
        None => ConfirmOutcome::Open,
        Some(Answer::Confirm) => ConfirmOutcome::Confirmed,
        Some(Answer::Cancel | Answer::Close) => ConfirmOutcome::Cancelled,
    }
}

/// How a [`question_modal`] was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Confirm,
    Cancel,
    /// Esc, or a click beside it: no answer.
    Close,
}

/// [`confirm_modal`] where closing it isn't the same as its cancel button.
pub fn question_modal(ctx: &Context, id: Id, c: &Confirm<'_>) -> Option<Answer> {
    let p = theme::palette_of(ctx);
    let mut answer = None;
    let modal = egui::Modal::new(id)
        .backdrop_color(Color32::from_black_alpha(if p.dark { 140 } else { 70 }))
        .frame(
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.border_soft))
                .corner_radius(RADIUS_CARD + 2)
                .inner_margin(egui::Margin::same(20))
                .shadow(ctx.global_style().visuals.window_shadow),
        )
        .show(ctx, |ui| {
            ui.set_width(360.0);
            ui.spacing_mut().item_spacing.y = space::S;
            ui.add(egui::Label::new(text::title(c.title).color(p.ink)).selectable(false));
            ui.add(
                egui::Label::new(text::body(c.body).color(p.ink_2))
                    .wrap()
                    .selectable(false),
            );
            ui.add_space(space::M);
            let row = ui
                .allocate_exact_size(
                    vec2(ui.available_width(), theme::control_height(ui.ctx())),
                    Sense::hover(),
                )
                .0;
            let mut cancel_id = None;
            let mut confirm_id = None;
            right_aligned_row(ui, id.with("buttons"), row, |ui| {
                let cancel = button(ui, Kind::Secondary, c.cancel, None);
                let confirm = button(
                    ui,
                    if c.danger {
                        Kind::Danger
                    } else {
                        Kind::Primary
                    },
                    c.confirm,
                    None,
                );
                if cancel.clicked() {
                    answer = Some(Answer::Cancel);
                }
                if confirm.clicked() {
                    answer = Some(Answer::Confirm);
                }
                cancel_id = Some(cancel.id);
                confirm_id = Some(confirm.id);
            });
            if let (Some(a), Some(b)) = (cancel_id, confirm_id) {
                let any = ui.memory(|m| m.has_focus(a) || m.has_focus(b));
                if !any {
                    ui.memory_mut(|m| m.request_focus(a));
                }
            }
        });
    if answer.is_none() && modal.should_close() {
        answer = Some(Answer::Close);
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shift released in the same batch as the click still counts for it.
    #[test]
    fn activation_modifiers_come_from_the_activating_event() {
        let ctx = Context::default();
        let click = |pressed| egui::Event::PointerButton {
            pos: egui::pos2(10.0, 10.0),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::SHIFT,
        };
        let input = egui::RawInput {
            events: vec![
                egui::Event::ModifiersChanged(egui::Modifiers::SHIFT),
                click(true),
                click(false),
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ],
            ..Default::default()
        };
        let mut seen = None;
        let mut output = ctx.run_ui(input, |ui| {
            assert!(!ui.input(|i| i.modifiers.shift), "end-of-batch state");
            seen = Some(activation_modifiers(ui.ctx()));
        });
        output.textures_delta.clear();
        assert!(seen.unwrap().shift);
    }

    #[test]
    fn key_label_mac_symbols() {
        let all = |_c: char| true;
        assert_eq!(key_label("Cmd+Enter", true, all), "⌘↵");
        assert_eq!(key_label("Shift+Opt+F", true, all), "⇧⌥F");
        assert_eq!(key_label("Esc", true, all), "Esc");
        assert_eq!(key_label("Cmd+Esc", true, all), "⌘+Esc");
    }

    #[test]
    fn key_label_falls_back_to_text_without_glyph() {
        let no_return = |c: char| c != '↵';
        assert_eq!(key_label("Cmd+Enter", true, no_return), "⌘+Enter");
        assert_eq!(key_label("Enter", true, |_| false), "Enter");
    }

    #[test]
    fn key_label_other_platforms() {
        let all = |_c: char| true;
        assert_eq!(key_label("Cmd+Enter", false, all), "Ctrl+Enter");
        assert_eq!(key_label("Opt+Shift+K", false, all), "Alt+Shift+K");
        assert_eq!(key_label("Esc", false, all), "Esc");
    }

    #[test]
    fn key_spoken_forms() {
        assert_eq!(key_spoken("Cmd+Enter", true), "Command+Enter");
        assert_eq!(key_spoken("Cmd+Enter", false), "Control+Enter");
        assert_eq!(key_spoken("Esc", true), "Escape");
    }

    #[test]
    fn button_colors_disabled_use_checked_tokens() {
        for p in [&theme::DARK, &theme::LIGHT] {
            for kind in [Kind::Primary, Kind::Secondary, Kind::Danger] {
                let c = button_colors(p, kind, VisualState::Disabled);
                assert_eq!((c.fill, c.ink), (p.surface_2, p.ink_3));
            }
        }
    }
}
