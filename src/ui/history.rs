//! History viewer (design plan §4.6) — an editor window: native title
//! bar on macOS/Windows, so no custom header. Pure view + small pure
//! helpers for ago-formatting, action pills and the storage pill.
//! Keyboard routing (`route_keys` / `apply_command`) runs before the
//! widgets; store queries live in `src/app/history.rs`.

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    pos2, vec2, Align, Event, FontId, Key, Layout, Rect, Response, Role, Sense, Stroke, UiBuilder,
    WidgetInfo,
};

use crate::history::store::HistoryEntry;
use crate::ui::theme::{self, size, space, text, Palette, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// What the viewer paints per frame.
#[derive(Debug, Default, Clone)]
pub struct HistoryModel {
    /// All entries returned by the most recent `History::query` call.
    /// The viewer applies the search filter on top of this in-memory
    /// (cheap; we have ≤max_entries items, default 100).
    pub entries: Vec<HistoryEntry>,
    /// Live search query. Refreshed every frame from the text edit.
    pub query: String,
    /// The selected entry, by id. Filtering that hides it moves the
    /// selection to the first visible match ([`ensure_visible_selection`]).
    pub selected_id: Option<i64>,
    /// Whether the Clear-all confirmation modal is visible.
    pub confirm_clear: bool,
    /// A deleted entry can still be restored: the footer shows
    /// "Entry deleted · Undo" (and ⌘Z outside the search field undoes).
    /// Set by the app, which owns the staged delete.
    pub undo_available: bool,
    /// How many entries the pending batch holds ("2 entries deleted").
    /// 0 with `undo_available` reads as one.
    pub deleted_count: usize,
    /// `[history] confirm_clear`: ask before Clear all.
    pub ask_before_clear: bool,
    /// How many translations the memory has: Clear all doesn't touch them.
    pub in_memory: usize,
    /// Set true once on first paint after a corruption-state open;
    /// the viewer renders a one-shot warning banner and the App
    /// flips it false on the next frame so the toast doesn't loop.
    pub show_corruption_banner: bool,
    /// Inline status under the detail ("Source copied", copy errors).
    pub status: Option<HistoryStatus>,
    /// Where keyboard focus sat at the end of the last pass — the key
    /// router decides with it before the next pass's widgets run.
    pub focus: HistoryFocus,
    /// One-shot: focus the search field on the next pass (⌘F).
    pub focus_search: bool,
    /// One-shot: scroll the selected row into view on the next pass.
    pub scroll_to_selected: bool,
    /// One-shot: move keyboard (and AccessKit) focus to the selected row
    /// on the next pass — arrows pressed *in the list* move focus with the
    /// selection, so Enter and screen readers act on the row shown.
    /// Arrows from search keep focus in the text field.
    pub focus_selected_row: bool,
    /// `[history] enabled = false`: the "History is off" state.
    pub history_off: bool,
    /// The store couldn't be read (persistent error banner).
    pub unreadable: bool,
    /// Display form of the prompt hotkey, for the "No history yet" state.
    pub prompt_hotkey: String,
    /// When (egui input time) Delete last activated, by pointer or key: a
    /// second activation within [`DELETE_GESTURE_WINDOW`] is the same
    /// gesture (a double-click) and is ignored, so it can't take the next
    /// row too.
    pub last_delete_at: Option<f64>,
}

/// Activations of Delete closer together than this (or egui's double-click
/// delay, if longer) are one gesture. Covers the default platform
/// double-click interval.
pub const DELETE_GESTURE_WINDOW: f64 = 0.4;

impl HistoryModel {
    /// A confirmation modal is open (it owns every key, and native close
    /// waits for it).
    pub fn has_modal(&self) -> bool {
        self.confirm_clear
    }
}

/// Inline status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryStatus {
    Info(String),
    Error(String),
}

/// Focus at the end of a pass, for [`route_keys`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFocus {
    #[default]
    Nothing,
    Search,
    List,
    /// A button (or any other non-text widget) — it owns Enter/Space.
    Button,
    /// A confirmation modal is open — it owns every key.
    Modal,
}

/// A keyboard command the router took out of the input before widgets
/// ran (plan §4.6 / keyboard precedence).
/// Rows that Page Up and Page Down move: about what is in view.
const PAGE: i32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryCommand {
    /// ↑ (−1) / ↓ (+1), [`PAGE`] rows, or all the way.
    Move(i32),
    /// ↵
    CopyResult,
    /// ⇧↵
    CopySource,
    /// ⌘F
    FocusSearch,
    /// Esc: clear the search, then close.
    Escape,
    /// ⌘Z outside the search field (there it's text undo): restore the
    /// entry deleted last, while its toast is up.
    Undo,
    /// Delete / Backspace while a list row has focus: the same undoable
    /// delete as the Delete button (never from search, where they edit).
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryOutcome {
    /// Esc on an empty search, or the Close button.
    Close,
    /// ↵ / Copy result / double-click → copy the result.
    CopyResult(i64),
    /// ⇧↵ / Copy source → copy the original source.
    CopySource(i64),
    /// Delete button → hide that entry now; the store delete is committed
    /// once the Undo toast is gone (`app/history.rs`).
    Delete(i64),
    /// Undo on the "Entry deleted" toast, or ⌘Z.
    Undo,
    /// Clear all…, confirmed (or unconfirmed with `confirm_clear` off).
    ClearAll,
    /// "History is off" → Open Settings.
    OpenSettings,
}

/// Take History's keyboard commands out of `events`, given where focus
/// was at the end of the last pass. Removed events never reach widgets,
/// so the search field doesn't move its cursor on ↑/↓ and a focused row
/// doesn't synthesize a click from Enter/Space.
///
/// - A modal owns everything; IME preedit owns everything.
/// - ↑/↓ (no Shift — Shift+arrows select text) select, from search, the
///   list or nothing.
/// - Page Up/Down, Home and End do the same from the list or nothing; in
///   search they belong to the text.
/// - ↵ / ⇧↵ copy from search, the list or nothing; a focused button keeps
///   Enter/Space for itself.
/// - Space on a focused row is swallowed (the row is already selected).
/// - ⌘F focuses search; Esc clears search, then closes.
/// - ⌘Z undoes the last delete unless search has focus (text undo there).
/// - Delete/Backspace (no modifiers) delete the selected entry only while
///   a list row has focus — the undoable Delete-button flow; in search
///   they edit text and elsewhere they're left alone.
pub fn route_keys(
    focus: HistoryFocus,
    ime_preedit: bool,
    events: &mut Vec<Event>,
) -> Vec<HistoryCommand> {
    let mut commands = Vec::new();
    if focus == HistoryFocus::Modal || ime_preedit {
        return commands;
    }
    let free = matches!(
        focus,
        HistoryFocus::Nothing | HistoryFocus::Search | HistoryFocus::List
    );
    events.retain(|event| {
        let Event::Key {
            key,
            pressed,
            modifiers,
            ..
        } = event
        else {
            return true;
        };
        let command = match key {
            Key::ArrowUp | Key::ArrowDown if free && !modifiers.shift && !modifiers.command => {
                Some(if *key == Key::ArrowUp {
                    HistoryCommand::Move(-1)
                } else {
                    HistoryCommand::Move(1)
                })
            }
            Key::PageUp | Key::PageDown | Key::Home | Key::End
                if free && focus != HistoryFocus::Search && !modifiers.any() =>
            {
                Some(HistoryCommand::Move(match key {
                    Key::PageUp => -PAGE,
                    Key::PageDown => PAGE,
                    Key::Home => i32::MIN,
                    _ => i32::MAX,
                }))
            }
            Key::Enter if free && !modifiers.command && !modifiers.alt => {
                Some(if modifiers.shift {
                    HistoryCommand::CopySource
                } else {
                    HistoryCommand::CopyResult
                })
            }
            Key::Space if focus == HistoryFocus::List => None,
            Key::F if modifiers.command => Some(HistoryCommand::FocusSearch),
            Key::Z if modifiers.command && !modifiers.shift && focus != HistoryFocus::Search => {
                Some(HistoryCommand::Undo)
            }
            Key::Escape => Some(HistoryCommand::Escape),
            Key::Delete | Key::Backspace if focus == HistoryFocus::List && !modifiers.any() => {
                Some(HistoryCommand::Delete)
            }
            _ => return true,
        };
        if *pressed {
            commands.extend(command);
        }
        false
    });
    commands
}

/// Apply a routed command. Returns the outcome it triggers, if any.
pub fn apply_command(
    ctx: &egui::Context,
    model: &mut HistoryModel,
    command: HistoryCommand,
) -> Option<HistoryOutcome> {
    ensure_visible_selection(model);
    match command {
        HistoryCommand::Move(delta) => {
            let ids: Vec<i64> = filter_entries(&model.entries, &model.query)
                .iter()
                .map(|e| e.id)
                .collect();
            let last = ids.len().checked_sub(1)?;
            let at = model
                .selected_id
                .and_then(|id| ids.iter().position(|&i| i == id))
                .unwrap_or(0);
            let next = if delta < 0 {
                at.saturating_sub(delta.unsigned_abs() as usize)
            } else {
                (at + delta as usize).min(last)
            };
            model.selected_id = Some(ids[next]);
            model.scroll_to_selected = true;
            model.focus_selected_row = model.focus == HistoryFocus::List;
            None
        }
        HistoryCommand::CopyResult => model.selected_id.map(HistoryOutcome::CopyResult),
        HistoryCommand::CopySource => model.selected_id.map(HistoryOutcome::CopySource),
        HistoryCommand::FocusSearch => {
            model.focus_search = true;
            None
        }
        HistoryCommand::Undo => model.undo_available.then_some(HistoryOutcome::Undo),
        HistoryCommand::Delete => delete_gesture(ctx, model, false),
        HistoryCommand::Escape => {
            if model.query.is_empty() {
                Some(HistoryOutcome::Close)
            } else {
                model.query.clear();
                ensure_visible_selection(model);
                model.scroll_to_selected = true;
                None
            }
        }
    }
}

/// One delete activation — Delete button or ⌫/Delete on a list row. No
/// confirmation: the row goes at once and the toast offers Undo. A second
/// activation within [`DELETE_GESTURE_WINDOW`] (or the OS double-click
/// delay, if longer) is the same gesture — it must not delete the row
/// that moved under it.
fn delete_gesture(
    ctx: &egui::Context,
    model: &mut HistoryModel,
    multi_click: bool,
) -> Option<HistoryOutcome> {
    if repeats_gesture(ctx, &mut model.last_delete_at, multi_click) {
        return None;
    }
    selected_entry(model).map(|e| HistoryOutcome::Delete(e.id))
}

/// Whether an activation of Delete belongs to the one at `last`.
pub(super) fn repeats_gesture(
    ctx: &egui::Context,
    last: &mut Option<f64>,
    multi_click: bool,
) -> bool {
    let now = ctx.input(|i| i.time);
    let window = DELETE_GESTURE_WINDOW.max(ctx.options(|o| o.input_options.max_double_click_delay));
    let repeat = multi_click || last.is_some_and(|t| now - t < window);
    *last = Some(now);
    repeat
}

/// Keep the selection on a visible row: if filtering hid it (or nothing
/// is selected), the first visible match becomes selected; no matches →
/// no selection (actions disabled).
pub fn ensure_visible_selection(model: &mut HistoryModel) {
    let filtered = filter_entries(&model.entries, &model.query);
    let visible = model
        .selected_id
        .is_some_and(|id| filtered.iter().any(|e| e.id == id));
    if !visible {
        model.selected_id = filtered.first().map(|e| e.id);
    }
}

/// The selected entry, if it's visible.
pub fn selected_entry(model: &HistoryModel) -> Option<&HistoryEntry> {
    let id = model.selected_id?;
    filter_entries(&model.entries, &model.query)
        .into_iter()
        .find(|e| e.id == id)
}

/// Id of the search field (⌘F focus target).
pub fn search_id() -> egui::Id {
    egui::Id::unique("clipt9n.history.search")
}

/// Format `created_at` (unix epoch seconds) as a relative-time label
/// like "2 min ago", "1 h ago", "yesterday", or an ISO-ish "MMM DD"
/// for older entries. Uses `std::time::SystemTime::now()` so it's
/// pure-relative; in tests pass `Some(now)` to make it deterministic.
pub fn ago_label(created_at: i64, now_override: Option<i64>) -> String {
    let now = now_override.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    });
    let delta = now.saturating_sub(created_at);
    if delta < 60 {
        "just now".into()
    } else if delta < 60 * 60 {
        format!("{} min ago", delta / 60)
    } else if delta < 60 * 60 * 24 {
        format!("{} h ago", delta / 3600)
    } else if delta < 60 * 60 * 48 {
        "yesterday".into()
    } else {
        format!("{} d ago", delta / (60 * 60 * 24))
    }
}

/// The action pill of a row: "DE → EN" for translate, otherwise the
/// action in sentence case ("Grammar", "Rewrite", "Custom").
pub fn pair_label(entry: &HistoryEntry) -> String {
    match entry.action.as_str() {
        "translate" => {
            let code = |c: Option<&str>| c.map(str::to_uppercase).unwrap_or_else(|| "??".into());
            format!(
                "{} → {}",
                code(entry.source_lang.as_deref()),
                code(entry.target_lang.as_deref())
            )
        }
        "fix_grammar" | "grammar" => "Grammar".into(),
        "rewrite" => "Rewrite".into(),
        "custom" => "Custom".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    }
}

/// Header pill derived from what the stored rows actually hold:
/// `5 entries · text encrypted`, `… · metadata only`, or `… · text
/// encrypted where stored` when some rows are metadata-only.
pub fn storage_pill(entries: &[HistoryEntry]) -> Option<String> {
    if entries.is_empty() {
        return None;
    }
    let n = entries.len();
    let count = if n == 1 {
        "1 entry".to_string()
    } else {
        format!("{n} entries")
    };
    let with_text = entries.iter().filter(|e| has_text(e)).count();
    let kind = if with_text == n {
        "text encrypted"
    } else if with_text == 0 {
        "metadata only"
    } else {
        "text encrypted where stored"
    };
    Some(format!("{count} · {kind}"))
}

/// Whether the row stored its text (metadata-only rows have neither).
fn has_text(entry: &HistoryEntry) -> bool {
    entry.source.is_some() || entry.result.is_some()
}

/// Filter entries against the current `query`. Mirrors the SQL-side
/// `filter_matches` but operates on already-decrypted entries (cheap
/// at viewer scale).
pub fn filter_entries<'a>(entries: &'a [HistoryEntry], query: &str) -> Vec<&'a HistoryEntry> {
    let q = query.trim();
    if q.is_empty() {
        return entries.iter().collect();
    }
    let q_lc = q.to_lowercase();
    entries.iter().filter(|e| matches_lc(e, &q_lc)).collect()
}

fn matches_lc(entry: &HistoryEntry, q_lc: &str) -> bool {
    if entry.action.to_lowercase().contains(q_lc) {
        return true;
    }
    if let Some(s) = entry.source_lang.as_deref() {
        if s.to_lowercase().contains(q_lc) {
            return true;
        }
    }
    if let Some(t) = entry.target_lang.as_deref() {
        if t.to_lowercase().contains(q_lc) {
            return true;
        }
    }
    if let Some(s) = entry.source.as_ref() {
        if s.to_lowercase().contains(q_lc) {
            return true;
        }
    }
    if let Some(r) = entry.result.as_ref() {
        if r.to_lowercase().contains(q_lc) {
            return true;
        }
    }
    false
}

/// Height of one list row.
pub const ROW_HEIGHT: f32 = 40.0;
/// The list never takes more than this share of the body height.
pub(super) const LIST_SHARE: f32 = 0.55;
/// Width of the action-pill column, so sources line up.
const PILL_COLUMN: f32 = 84.0;

/// Paint the history viewer. Returns an outcome iff the user
/// triggered a transition this frame by pointer or a focused button
/// (keyboard commands arrive through [`route_keys`] + [`apply_command`]).
/// The caller (App) routes the outcome and re-queries the store after
/// any deletion / clear.
///
/// Layout (plan §4.6): header row (search + storage pill), a bounded
/// master/detail body (list ≤ 55% of the height with its own scroll,
/// detail card with the rest), and a pinned footer — `Delete` /
/// `Clear all…` on the left, `Close` / **`Copy result`** on the right.
/// Focus order: search → list → detail → footer.
pub fn draw(ui: &mut egui::Ui, model: &mut HistoryModel) -> Option<HistoryOutcome> {
    let ctx = &ui.ctx().clone();
    let mut outcome: Option<HistoryOutcome> = None;
    ensure_visible_selection(model);
    let mut focus = FocusSeen::default();

    widgets::transient_window(ui, |ui| {
        let full = ui.available_rect_before_wrap();
        let fh = widgets::footer_height(ui.ctx());
        let split = (full.bottom() - fh).max(full.top());
        // Where the Undo toast can't fit between the footer's groups
        // (narrow windows), it gets a reserved row of its own above the
        // footer instead of overlapping Close / Copy result.
        let toast_row =
            model.undo_available && !toast_fits_in_footer(ui, full.width(), model.deleted_count);
        let row_h = if toast_row {
            theme::control_height(ui.ctx()) + 2.0 * space::S
        } else {
            0.0
        };
        let row_top = (split - row_h).max(full.top());
        let body_rect = Rect::from_min_max(full.min, pos2(full.right(), row_top));
        let footer_rect = Rect::from_min_max(pos2(full.left(), split), full.max);
        let inner = Rect::from_min_max(
            pos2(body_rect.left() + space::L, body_rect.top() + space::L),
            pos2(body_rect.right() - space::L, body_rect.bottom() - space::M),
        );
        ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
            ui.shrink_clip_rect(body_rect);
            ui.spacing_mut().item_spacing = vec2(space::S, 0.0);
            body(ui, model, &mut outcome, &mut focus);
        });
        if toast_row {
            let row = Rect::from_min_max(pos2(full.left(), row_top), pos2(full.right(), split));
            undo_toast_row(ui, row, model.deleted_count, &mut outcome);
        }
        footer(ui, footer_rect, model, !toast_row, &mut outcome);
        ui.advance_cursor_after_rect(full);
    });

    draw_modals(ctx, model, &mut outcome);

    model.focus = if model.has_modal() {
        HistoryFocus::Modal
    } else if focus.search {
        HistoryFocus::Search
    } else if focus.list {
        HistoryFocus::List
    } else if ctx.memory(|m| m.focused().is_some()) {
        HistoryFocus::Button
    } else {
        HistoryFocus::Nothing
    };
    outcome
}

#[derive(Default)]
struct FocusSeen {
    search: bool,
    list: bool,
}

fn body(
    ui: &mut egui::Ui,
    model: &mut HistoryModel,
    outcome: &mut Option<HistoryOutcome>,
    focus: &mut FocusSeen,
) {
    let p = theme::palette(ui);
    let h = theme::control_height(ui.ctx());

    // Header row: search (fills) + storage pill.
    let pill = storage_pill(&model.entries);
    let pill_w = pill.as_deref().map_or(0.0, |t| {
        let font = theme::strong_font(ui.ctx(), size::CAPTION);
        ui.painter()
            .layout_no_wrap(t.to_owned(), font, p.ink)
            .size()
            .x
            + 2.0 * space::S
            + 2.0
            + space::M
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::M;
        let search_w = (ui.available_width() - pill_w).max(120.0);
        let resp = ui
            .allocate_ui_with_layout(
                vec2(search_w, h),
                Layout::left_to_right(Align::Center),
                |ui| {
                    widgets::search_field_with_hint(
                        ui,
                        &mut model.query,
                        search_id(),
                        "Search history",
                    )
                },
            )
            .inner;
        resp.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search history"));
        if std::mem::take(&mut model.focus_search) {
            crate::ui::widgets::focus_and_reveal(ui, &resp);
        }
        if resp.changed() {
            model.status = None;
            ensure_visible_selection(model);
            model.scroll_to_selected = true;
        }
        focus.search = resp.has_focus();
        if let Some(pill) = &pill {
            widgets::pill(ui, Tone::Neutral, pill);
        }
    });
    ui.add_space(space::M);

    if model.unreadable || model.show_corruption_banner {
        widgets::banner(
            ui,
            Tone::Bad,
            "History couldn't be read. New results won't be saved until clipt9n restarts.",
        );
        ui.add_space(space::M);
    }

    let filtered = filter_entries(&model.entries, &model.query);
    if filtered.is_empty() {
        empty(ui, model, outcome);
        return;
    }

    // Reserve the status banner (copy feedback) at the bottom.
    let status_h = if model.status.is_some() {
        38.0 + space::S
    } else {
        0.0
    };
    let avail = ui.available_height() - status_h;
    let list_h = (filtered.len() as f32 * ROW_HEIGHT + 2.0 * LIST_PAD)
        .min((avail * LIST_SHARE).max(ROW_HEIGHT + 2.0 * LIST_PAD));
    let scroll_to_selected = std::mem::take(&mut model.scroll_to_selected);
    let focus_selected_row = std::mem::take(&mut model.focus_selected_row);
    let mut clicked: Option<i64> = None;
    let mut copy: Option<i64> = None;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border_soft))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::same(LIST_PAD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("clipt9n.history.list")
                .max_height(list_h - 2.0 * LIST_PAD)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for e in &filtered {
                        let selected = model.selected_id == Some(e.id);
                        let resp = row(ui, e, selected);
                        if resp.clicked() || resp.gained_focus() {
                            clicked = Some(e.id);
                        }
                        if resp.double_clicked() {
                            copy = Some(e.id);
                        }
                        if selected && scroll_to_selected {
                            resp.scroll_to_me(None);
                        }
                        if selected && focus_selected_row {
                            crate::ui::widgets::focus_and_reveal(ui, &resp);
                        }
                        focus.list |= resp.has_focus();
                    }
                    crate::ui::widgets::reveal_keyboard_focus(ui);
                });
        });
    if let Some(id) = clicked {
        if model.selected_id != Some(id) {
            model.status = None;
        }
        model.selected_id = Some(id);
    }
    if let Some(id) = copy {
        *outcome = Some(HistoryOutcome::CopyResult(id));
    }

    ui.add_space(space::M);
    let selected = model
        .selected_id
        .and_then(|id| filtered.iter().find(|e| e.id == id).copied());
    let detail_h = (ui.available_height() - status_h).max(72.0);
    if let Some(sel) = selected {
        detail(ui, sel, detail_h, outcome);
    }
    if let Some(status) = &model.status {
        ui.add_space(space::S);
        match status {
            HistoryStatus::Info(text) => widgets::banner(ui, Tone::Good, text),
            HistoryStatus::Error(text) => widgets::banner(ui, Tone::Bad, text),
        };
    }
}

/// Padding inside the list card (selection fills sit inside it).
pub(super) const LIST_PAD: f32 = 4.0;

fn row(ui: &mut egui::Ui, e: &HistoryEntry, selected: bool) -> Response {
    list_row(ui, selected, Sense::click(), || RowText {
        pill: pair_label(e),
        text: e.source.as_ref().map(|s| one_line(s.as_str())),
        time: ago_label(e.created_at, None),
    })
}

/// What a row of the list says.
pub(super) struct RowText {
    pub pill: String,
    /// `None`: it wasn't stored.
    pub text: Option<String>,
    pub time: String,
}

/// One full-width 40px row: pill, one line of text, relative time.
/// Selection = `accent_soft` fill + 3px `accent_text` left bar; focus =
/// the shared ring. `say` is asked only for a row that is in view or read
/// out: the list can have thousands.
pub(super) fn list_row(
    ui: &mut egui::Ui,
    selected: bool,
    sense: Sense,
    say: impl Fn() -> RowText,
) -> Response {
    let p = theme::palette(ui);
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, ROW_HEIGHT), sense);
    resp.widget_info(|| {
        let RowText { pill, text, time } = say();
        let text = text.as_deref().unwrap_or("text not stored");
        let name = format!("{pill}, {text}, {time}");
        WidgetInfo::selected(Role::ListBoxOption, true, selected, name)
    });
    // egui maps `selected` to "toggled"; list options announce selection.
    ui.ctx()
        .accesskit_node_builder(resp.id, |node| node.set_selected(selected));
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let RowText { pill, text, time } = say();
    let painter = ui.painter();
    let base = p.surface;
    let fill = if selected {
        Palette::over(p.accent_soft, base)
    } else if resp.hovered() {
        p.surface_2
    } else {
        base
    };
    painter.rect_filled(rect, RADIUS_CONTROL, fill);
    if selected {
        let bar = Rect::from_min_size(
            pos2(rect.left(), rect.top() + 8.0),
            vec2(3.0, rect.height() - 16.0),
        );
        painter.rect_filled(bar, 2, p.accent_text);
    }

    // Pill.
    let pill_font = theme::strong_font(ui.ctx(), size::CAPTION);
    let pill_galley = painter.layout_no_wrap(pill, pill_font, p.ink_2);
    let pill_rect = Rect::from_min_size(
        pos2(rect.left() + space::M, rect.center().y - 10.0),
        vec2(pill_galley.size().x + 2.0 * space::S, 20.0),
    );
    painter.rect_filled(pill_rect, 10, p.surface_3);
    painter.galley(
        (pill_rect.center() - pill_galley.size() / 2.0).round(),
        pill_galley,
        p.ink_2,
    );

    // Relative time, right-aligned.
    let time_galley = painter.layout_no_wrap(time, FontId::proportional(size::CAPTION), p.ink_3);
    let time_pos = pos2(
        rect.right() - space::M - time_galley.size().x,
        rect.center().y - time_galley.size().y / 2.0,
    );
    let time_left = time_pos.x;
    painter.galley(time_pos.round(), time_galley, p.ink_3);

    // One line of text, truncated with an ellipsis.
    let x = (rect.left() + space::M + PILL_COLUMN).max(pill_rect.right() + space::M);
    let max_w = (time_left - space::L - x).max(10.0);
    let (text, color) = match text {
        Some(s) => (s, if selected { p.ink } else { p.ink_2 }),
        None => ("Text not stored".to_string(), p.ink_3),
    };
    let mut job = LayoutJob::single_section(
        text,
        TextFormat::simple(FontId::proportional(size::BODY), color),
    );
    job.wrap = TextWrapping::truncate_at_width(max_w);
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    painter.galley(
        pos2(x, rect.center().y - galley.size().y / 2.0).round(),
        galley,
        color,
    );

    if resp.has_focus() {
        widgets::paint_focus_ring(ui.painter(), p, rect.shrink(2.0), RADIUS_CONTROL);
    }
    resp
}

/// First line of `s`, whitespace-collapsed, capped for layout. Reads no more
/// than that: with a screen reader every row is asked for in every pass.
pub(super) fn one_line(s: &str) -> String {
    const MOST: usize = 200;
    let words = s.split_whitespace();
    let line = words.flat_map(|word| std::iter::once(' ').chain(word.chars()));
    truncate_for_row(&line.skip(1).take(MOST + 1).collect::<String>(), MOST)
}

/// Detail card: metadata line, **Result** first, then **Source** with a
/// `Copy source` ghost button; each its own selectable body text.
fn detail(ui: &mut egui::Ui, e: &HistoryEntry, height: f32, outcome: &mut Option<HistoryOutcome>) {
    let p = theme::palette(ui);
    let w = ui.available_width();
    egui::Frame::new()
        .fill(p.surface_2)
        .stroke(Stroke::new(1.0, p.border_soft))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(space::L as i8, space::M as i8))
        .show(ui, |ui| {
            ui.set_width(w - 2.0 * space::L - 2.0);
            egui::ScrollArea::vertical()
                .id_salt(("clipt9n.history.detail", e.id))
                .max_height(height - 2.0 * space::M - 2.0)
                .min_scrolled_height(height - 2.0 * space::M - 2.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = space::XS;
                    let meta = format!(
                        "{} · {} · {} chars",
                        pair_label(e),
                        ago_label(e.created_at, None),
                        e.char_count
                    );
                    ui.add(egui::Label::new(text::caption(meta).color(p.ink_3)).selectable(false));
                    ui.add_space(space::S);
                    if !has_text(e) {
                        ui.add(
                            egui::Label::new(text::body_strong("Text not stored").color(p.ink))
                                .selectable(false),
                        );
                        ui.add(
                            egui::Label::new(
                                text::small(
                                    "History kept only the action and time for this entry \
                                     (text storage was off).",
                                )
                                .color(p.ink_3),
                            )
                            .wrap()
                            .selectable(false),
                        );
                        return;
                    }
                    section_label(ui, "Result");
                    match &e.result {
                        Some(r) => {
                            ui.add(
                                egui::Label::new(text::body(r.as_str()).color(p.ink))
                                    .wrap()
                                    .selectable(true),
                            );
                        }
                        None => not_stored(ui),
                    }
                    ui.add_space(space::M);
                    ui.horizontal(|ui| {
                        section_label(ui, "Source");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let copy = ui.add_enabled_ui(e.source.is_some(), |ui| {
                                widgets::button(ui, Kind::Ghost, "Copy source", Some(Icon::Copy))
                            });
                            if copy.inner.clicked() {
                                *outcome = Some(HistoryOutcome::CopySource(e.id));
                            }
                        });
                    });
                    match &e.source {
                        Some(s) => {
                            ui.add(
                                egui::Label::new(text::body(s.as_str()).color(p.ink_2))
                                    .wrap()
                                    .selectable(true),
                            );
                        }
                        None => not_stored(ui),
                    }
                    crate::ui::widgets::reveal_keyboard_focus(ui);
                });
        });
}

pub(super) fn section_label(ui: &mut egui::Ui, title: &str) {
    let p = theme::palette(ui);
    ui.add(egui::Label::new(text::caption_strong(title).color(p.ink_3)).selectable(false));
}

fn not_stored(ui: &mut egui::Ui) {
    let p = theme::palette(ui);
    ui.add(egui::Label::new(text::body("Text not stored").color(p.ink_3)).selectable(false));
}

/// The distinct empty states (plan §4.6).
fn empty(ui: &mut egui::Ui, model: &mut HistoryModel, outcome: &mut Option<HistoryOutcome>) {
    let query = model.query.trim().to_string();
    if !model.entries.is_empty() && !query.is_empty() {
        widgets::empty_state(
            ui,
            Icon::Search,
            &format!("No matches for '{query}'"),
            "Search looks at the text, language codes and action of every entry.",
        );
        ui.vertical_centered(|ui| {
            if widgets::button(ui, Kind::Secondary, "Clear search", None).clicked() {
                model.query.clear();
                model.focus_search = true;
                ensure_visible_selection(model);
            }
        });
    } else if model.history_off {
        widgets::empty_state(
            ui,
            Icon::Info,
            "History is off",
            "Turn it on in Settings › Behavior to keep the results you copy, encrypted, \
             on this computer.",
        );
        ui.vertical_centered(|ui| {
            if widgets::button(ui, Kind::Secondary, "Open Settings", None).clicked() {
                *outcome = Some(HistoryOutcome::OpenSettings);
            }
        });
    } else {
        let body = if model.prompt_hotkey.is_empty() {
            "Results you copy from clipt9n appear here, newest first.".to_string()
        } else {
            format!(
                "Results you copy appear here, newest first. Press {} to translate the \
                 clipboard.",
                model.prompt_hotkey
            )
        };
        widgets::empty_state(ui, Icon::Book, "No history yet", &body);
    }
}

/// Footer: `Delete` and `Clear all…` (danger ghost) on the left, key
/// hints in the middle when there is room, `Close` and **`Copy result`**
/// on the right. Registered after the body (Tab order body → footer),
/// left to right.
fn footer(
    ui: &mut egui::Ui,
    rect: Rect,
    model: &mut HistoryModel,
    toast_inline: bool,
    outcome: &mut Option<HistoryOutcome>,
) {
    let p = theme::palette(ui);
    ui.painter().rect_filled(rect, 0, p.surface);
    ui.painter().hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let inner = rect.shrink2(vec2(space::L, 0.0));
    let selected = selected_entry(model);
    let selected_id = selected.map(|e| e.id);
    let can_copy_result = selected.is_some_and(|e| e.result.is_some());

    let mut left = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::left_to_right(Align::Center)),
    );
    left.spacing_mut().item_spacing.x = space::XS;
    // Narrow windows (the minimum size at 125% zoom): Delete collapses to
    // its icon so the two groups never run into each other.
    let full_w = widgets::button_width(ui, Kind::DangerGhost, "Delete", Some(Icon::Trash))
        + space::XS
        + widgets::button_width(ui, Kind::DangerGhost, "Clear all…", None)
        + space::XL
        + widgets::button_width(ui, Kind::Secondary, "Close", None)
        + space::S
        + widgets::button_width(ui, Kind::Primary, "Copy result", Some(Icon::Copy));
    let compact = full_w > inner.width();
    let delete = left.add_enabled_ui(selected_id.is_some(), |ui| {
        if compact {
            widgets::icon_button(ui, Icon::Trash, "Delete")
        } else {
            widgets::button(ui, Kind::DangerGhost, "Delete", Some(Icon::Trash))
        }
    });
    if delete.inner.clicked() {
        let multi = delete.inner.double_clicked() || delete.inner.triple_clicked();
        if let Some(o) = delete_gesture(ui.ctx(), model, multi) {
            *outcome = Some(o);
        }
    }
    let clear = left.add_enabled_ui(!model.entries.is_empty(), |ui| {
        widgets::button(ui, Kind::DangerGhost, "Clear all…", None)
    });
    if clear.inner.clicked() {
        if model.ask_before_clear {
            model.confirm_clear = true;
        } else {
            *outcome = Some(HistoryOutcome::ClearAll);
        }
    }
    let left_end = left.min_rect().right();

    let right_w = right_aligned(ui, inner, |ui| {
        if widgets::button(ui, Kind::Secondary, "Close", None).clicked() {
            *outcome = Some(HistoryOutcome::Close);
        }
        let copy = ui.add_enabled_ui(can_copy_result, |ui| {
            widgets::button(ui, Kind::Primary, "Copy result", Some(Icon::Copy))
        });
        if copy.inner.clicked() {
            *outcome = selected_id.map(HistoryOutcome::CopyResult);
        }
    });

    // Between the two groups: the Undo toast while a delete is pending,
    // otherwise the key hints when they fit.
    let free = Rect::from_min_max(
        pos2(left_end + space::XL, inner.top()),
        pos2(inner.right() - right_w - space::XL, inner.bottom()),
    );
    // Remember the gap for the next layout decision (`toast_fits_in_footer`);
    // if the toast was placed here but doesn't fit, lay out again now.
    let key = footer_gap_key(ui);
    let known = ui.data(|d| d.get_temp::<f32>(key));
    if known.is_none_or(|k| (k - free.width()).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(key, free.width()));
        if model.undo_available
            && toast_inline
            && free.width() < undo_toast_width(ui, model.deleted_count)
        {
            ui.ctx()
                .request_discard("history undo toast moved to its own row");
        }
    }
    if model.undo_available && toast_inline {
        let mut mid = ui.new_child(
            UiBuilder::new()
                .max_rect(free)
                .layout(Layout::left_to_right(Align::Center)),
        );
        mid.spacing_mut().item_spacing.x = space::S;
        mid.add(
            egui::Label::new(text::small(undo_toast(model.deleted_count)).color(p.ink_2))
                .selectable(false),
        );
        if widgets::button(&mut mid, Kind::Ghost, "Undo", None).clicked() {
            *outcome = Some(HistoryOutcome::Undo);
        }
    } else if free.width() >= HINTS_WIDTH {
        let mut mid = ui.new_child(
            UiBuilder::new()
                .max_rect(free)
                .layout(Layout::left_to_right(Align::Center)),
        );
        mid.spacing_mut().item_spacing.x = 6.0;
        // Hints follow focus: on a footer button (Delete, Close, …) Enter
        // activates that button, not Copy result.
        // On a focused row ⌫ deletes, so say so (in place of ⇧↵, which
        // still works) — and only there: in search ⌫ edits the query.
        let hints: Vec<(&str, String)> = match widgets::enter_target(ui.ctx()) {
            Some(Some(action)) => vec![("Enter", action)],
            _ if model.focus == HistoryFocus::List && selected_id.is_some() => vec![
                ("Enter", "copy result".to_owned()),
                ("Backspace", "delete".to_owned()),
            ],
            _ => vec![
                ("Enter", "copy result".to_owned()),
                ("Shift+Enter", "copy source".to_owned()),
            ],
        };
        for (i, (keys, label)) in hints.iter().map(|(k, l)| (*k, l.as_str())).enumerate() {
            if i > 0 {
                mid.add_space(8.0);
            }
            widgets::kbd(&mut mid, keys);
            mid.add(egui::Label::new(text::small(label).color(p.ink_3)).selectable(false));
        }
    }
}

/// The toast after a single-entry delete (its Undo button follows).
pub const UNDO_TOAST: &str = "Entry deleted ·";

/// The toast for a batch of `count` deletes (its Undo button follows).
pub fn undo_toast(count: usize) -> String {
    if count <= 1 {
        UNDO_TOAST.to_owned()
    } else {
        format!("{count} entries deleted ·")
    }
}

/// Window width below which, before the footer has been measured, the
/// toast is assumed not to fit between the footer groups.
const TOAST_INLINE_MIN_WIDTH: f32 = 680.0;

fn footer_gap_key(ui: &egui::Ui) -> egui::Id {
    ui.scope_id().with("clipt9n.history.footer.gap")
}

/// Width of "Entry deleted · [Undo]".
fn undo_toast_width(ui: &egui::Ui, count: usize) -> f32 {
    let p = theme::palette(ui);
    let label = ui
        .painter()
        .layout_no_wrap(
            undo_toast(count),
            egui::FontId::proportional(size::SMALL),
            p.ink_2,
        )
        .size()
        .x;
    let undo = ui
        .painter()
        .layout_no_wrap(
            "Undo".into(),
            theme::strong_font(ui.ctx(), size::BODY),
            p.ink,
        )
        .size()
        .x;
    // Ghost button: 8px padding a side, at least a control-height square.
    label + space::S + (undo + 16.0).max(theme::control_height(ui.ctx()))
}

/// Whether the toast fits in the gap between the footer's groups, as the
/// footer measured it last pass (a width guess before the first).
fn toast_fits_in_footer(ui: &egui::Ui, window_width: f32, count: usize) -> bool {
    match ui.data(|d| d.get_temp::<f32>(footer_gap_key(ui))) {
        Some(gap) => gap >= undo_toast_width(ui, count),
        None => window_width >= TOAST_INLINE_MIN_WIDTH,
    }
}

/// The toast in its own row above the footer (narrow windows).
fn undo_toast_row(
    ui: &mut egui::Ui,
    row: Rect,
    count: usize,
    outcome: &mut Option<HistoryOutcome>,
) {
    let p = theme::palette(ui);
    ui.painter().rect_filled(row, 0, p.surface);
    ui.painter().hline(
        row.x_range(),
        row.top() + 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(row.shrink2(vec2(space::L, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.spacing_mut().item_spacing.x = space::S;
    child.add(egui::Label::new(text::small(undo_toast(count)).color(p.ink_2)).selectable(false));
    if widgets::button(&mut child, Kind::Ghost, "Undo", None).clicked() {
        *outcome = Some(HistoryOutcome::Undo);
    }
}

/// Room the footer hints need (two key caps + labels).
const HINTS_WIDTH: f32 = 230.0;

/// Lay out `add` left-to-right, right-aligned in `rect` (so Tab order is
/// visual order). Width comes from the previous pass; the first pass is
/// an invisible sizing pass followed by a discard.
fn right_aligned(ui: &mut egui::Ui, rect: Rect, add: impl FnOnce(&mut egui::Ui)) -> f32 {
    let id = ui.scope_id().with("clipt9n.history.footer.right");
    let prev: Option<f32> = ui.data(|d| d.get_temp(id));
    let w = prev.unwrap_or(rect.width());
    let mut builder = UiBuilder::new()
        .max_rect(Rect::from_min_max(
            pos2(rect.right() - w, rect.top()),
            rect.max,
        ))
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
        ui.ctx().request_discard("history footer width changed");
    }
    used
}

fn draw_modals(
    ctx: &egui::Context,
    model: &mut HistoryModel,
    outcome: &mut Option<HistoryOutcome>,
) {
    if model.confirm_clear {
        let n = model.entries.len();
        let mut body = if n == 1 {
            "1 entry will be permanently removed. The encryption key stays in place.".to_string()
        } else {
            format!("{n} entries will be permanently removed. The encryption key stays in place.")
        };
        if model.in_memory > 0 {
            let kept = model.in_memory;
            body.push_str(&format!(
                " Your translation memory ({kept}) is separate and is kept."
            ));
        }
        match widgets::confirm_modal(
            ctx,
            egui::Id::unique("clipt9n.history.clear_all"),
            &widgets::Confirm {
                title: "Clear all history?",
                body: &body,
                confirm: "Clear all",
                cancel: "Cancel",
                danger: true,
            },
        ) {
            widgets::ConfirmOutcome::Open => {}
            widgets::ConfirmOutcome::Cancelled => model.confirm_clear = false,
            widgets::ConfirmOutcome::Confirmed => {
                model.confirm_clear = false;
                *outcome = Some(HistoryOutcome::ClearAll);
            }
        }
    }
}

fn truncate_for_row(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(max_chars + 1);
    for (count, ch) in s.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            return out;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_the_beginning_of_the_text() {
        assert_eq!(one_line("  One\n\ttwo \r\n three  "), "One two three");
        assert_eq!(one_line(" \n "), "");
        assert_eq!(one_line(&"é".repeat(200)), "é".repeat(200));
        assert_eq!(one_line(&"é".repeat(201)), "é".repeat(200) + "…");
        let line = one_line(&"ab ".repeat(1000));
        assert_eq!(line, "ab ".repeat(66) + "ab…");
    }
    use zeroize::Zeroizing;

    fn entry(
        action: &str,
        source: &str,
        result: &str,
        src_lang: Option<&str>,
        tgt_lang: Option<&str>,
    ) -> HistoryEntry {
        HistoryEntry {
            id: 1,
            created_at: 1_700_000_000,
            action: action.into(),
            source_lang: src_lang.map(String::from),
            target_lang: tgt_lang.map(String::from),
            char_count: source.chars().count() as i64,
            source: Some(Zeroizing::new(source.into())),
            result: Some(Zeroizing::new(result.into())),
        }
    }

    #[test]
    fn ago_label_under_60s_is_just_now() {
        assert_eq!(ago_label(1000, Some(1059)), "just now");
    }

    #[test]
    fn ago_label_minutes() {
        assert_eq!(ago_label(1000, Some(1000 + 5 * 60)), "5 min ago");
    }

    #[test]
    fn ago_label_hours() {
        assert_eq!(ago_label(1000, Some(1000 + 3 * 3600)), "3 h ago");
    }

    #[test]
    fn ago_label_yesterday() {
        let yesterday = 1000 + 30 * 3600;
        assert_eq!(ago_label(1000, Some(yesterday)), "yesterday");
    }

    #[test]
    fn ago_label_days() {
        let three_days = 1000 + 3 * 24 * 3600;
        assert_eq!(ago_label(1000, Some(three_days)), "3 d ago");
    }

    #[test]
    fn pair_label_translate_uses_uppercase_codes() {
        let e = entry("translate", "x", "y", Some("de"), Some("en"));
        assert_eq!(pair_label(&e), "DE → EN");
    }

    #[test]
    fn pair_label_fix_grammar_renders_as_grammar() {
        let e = entry("fix_grammar", "x", "y", Some("de"), None);
        assert_eq!(pair_label(&e), "Grammar");
    }

    #[test]
    fn pair_label_rewrite_and_custom_are_sentence_case() {
        let r = entry("rewrite", "x", "y", Some("en"), None);
        assert_eq!(pair_label(&r), "Rewrite");
        let c = entry("custom", "x", "y", Some("en"), None);
        assert_eq!(pair_label(&c), "Custom");
    }

    #[test]
    fn storage_pill_describes_what_rows_hold() {
        let full = entry("rewrite", "x", "y", Some("en"), None);
        let mut meta = full.clone();
        meta.source = None;
        meta.result = None;
        assert_eq!(storage_pill(&[]), None);
        assert_eq!(
            storage_pill(std::slice::from_ref(&full)).as_deref(),
            Some("1 entry · text encrypted")
        );
        assert_eq!(
            storage_pill(&[meta.clone(), meta.clone()]).as_deref(),
            Some("2 entries · metadata only")
        );
        assert_eq!(
            storage_pill(&[full, meta]).as_deref(),
            Some("2 entries · text encrypted where stored")
        );
    }

    #[test]
    fn filter_returns_all_when_query_empty() {
        let entries = vec![
            entry("translate", "Hello", "Hallo", Some("en"), Some("de")),
            entry("rewrite", "x", "y", Some("en"), None),
        ];
        assert_eq!(filter_entries(&entries, "").len(), 2);
        assert_eq!(filter_entries(&entries, "   ").len(), 2);
    }

    #[test]
    fn filter_matches_decrypted_text_case_insensitive() {
        let entries = vec![
            entry(
                "translate",
                "Smart Table demo",
                "Smart Table Demo",
                Some("en"),
                Some("de"),
            ),
            entry("rewrite", "noise", "more noise", Some("en"), None),
        ];
        let hits = filter_entries(&entries, "smart");
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn filter_matches_action() {
        let entries = vec![
            entry("translate", "x", "y", Some("en"), Some("de")),
            entry("rewrite", "z", "w", Some("en"), None),
        ];
        let hits = filter_entries(&entries, "rewr");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].action, "rewrite");
    }
}
