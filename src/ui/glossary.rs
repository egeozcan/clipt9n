//! Glossary editor window — a structured table over `glossary.toml`.
//!
//! Pure view plus pure helpers (filtering, language-list parsing). Every
//! effect — reading the file, validating, writing, swapping the live
//! glossary — lives in `src/app/glossary.rs`, mirroring the
//! `ui/settings.rs` ↔ `app/settings.rs` split.
//!
//! The model is a *working copy*: nothing reaches disk until Save
//! succeeds, and Cancel discards the lot. That is what lets row deletes
//! and adds skip their own confirmation modals — they are undoable
//! right up until the user commits.

use egui::{
    pos2, vec2, Align, Align2, Layout, Margin, Rect, ScrollArea, Sense, Stroke, TextEdit,
    UiBuilder, Vec2,
};

use crate::glossary::GlossaryEntry;
use crate::ui::theme::{self, space, text, Palette, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::widgets::{self, Confirm, ConfirmOutcome, Icon, Kind, Tone};

/// Initial size of the editor window (resizable down to 480×420; below
/// [`crate::ui::settings::NARROW_WIDTH`] the table drops its Note column).
pub const GLOSSARY_INNER_SIZE: Vec2 = Vec2::new(720.0, 600.0);

/// What the editor paints per frame.
#[derive(Debug, Default, Clone)]
pub struct GlossaryModel {
    /// Working copy. Edited freely; only committed on Save.
    pub entries: Vec<GlossaryEntry>,
    /// Snapshot taken when the window opened. `dirty()` diffs against
    /// it, so re-typing a value back to its original clears the flag.
    pub original: Vec<GlossaryEntry>,
    /// Live search query, filtering the table in memory.
    pub query: String,
    /// Index into `entries` (never into the filtered view) whose fields
    /// the edit panel is bound to.
    pub editing: Option<usize>,
    /// Text buffer for the edited row's `languages`, parsed back into
    /// the entry every frame. Kept separate because the entry stores a
    /// `Vec<String>` and the field is one comma-separated line.
    pub lang_buf: String,
    /// Text buffer for the edited row's `note`, for the same reason —
    /// the entry stores `Option<String>` and empty means `None`.
    pub note_buf: String,
    /// Save rejection (validation or write failure), rendered in the
    /// footer. Empty means no error.
    pub err_msg: String,
    /// Absolute path shown under the title.
    pub path_display: String,
    /// True when the file on disk has comments that Save will drop.
    /// A structured editor cannot round-trip them, so we say so up
    /// front rather than deleting them silently.
    pub comments_will_be_dropped: bool,
    /// Set when the file exists but failed to parse. The editor opens
    /// with whatever it could not read shown as a banner and an empty
    /// table — the user can rebuild the file in-app rather than being
    /// locked out by their own typo.
    pub load_error: Option<String>,
    /// Whether the unsaved-changes confirmation is up.
    pub confirm_discard: bool,
    /// Identity of the file bytes this editor loaded or last committed;
    /// Save refuses to replace anything else (`app::atomic`).
    pub baseline: crate::app::atomic::FileBaseline,
    /// Set when Save found the file changed on disk.
    pub conflict: Option<crate::ui::conflict::FileConflict>,
    /// Stable per-entry draft ids, parallel to `entries` (extended lazily
    /// by [`GlossaryModel::row_id`]). Row widgets are keyed by them, so
    /// after a delete the next row doesn't inherit the deleted row's
    /// widget ids — and with them its keyboard focus.
    pub row_ids: Vec<u64>,
    /// What to say about a row (by its id) that was opened for a suggestion
    /// of the translation memory.
    pub hint: Option<(u64, String)>,
    /// Source of `row_ids`.
    pub next_row_id: u64,
    /// This opening of the editor: field ids are keyed by it, the row id
    /// and the field name (`EditorSession::field_id`).
    pub session: widgets::EditorSession,
}

impl GlossaryModel {
    /// A confirmation is up; it owns the keyboard (no window shortcuts).
    pub fn has_modal(&self) -> bool {
        self.confirm_discard || self.conflict.as_ref().is_some_and(|c| c.confirm_reload)
    }

    /// Whether the working copy differs from what was loaded.
    pub fn dirty(&self) -> bool {
        self.entries != self.original
    }

    /// Widget id of `field` ("Source", "Target", "Scope", "Note") in the
    /// card editing `entries[index]`: per session, row and field, so two
    /// rows (or two openings) never share a field's undo history.
    pub fn field_id(&mut self, index: usize, field: &str) -> egui::Id {
        let row = self.row_id(index);
        self.session.field_id(("glossary", row, field))
    }

    /// The stable draft id of `entries[index]`.
    pub fn row_id(&mut self, index: usize) -> u64 {
        while self.row_ids.len() < self.entries.len() {
            self.next_row_id += 1;
            self.row_ids.push(self.next_row_id);
        }
        self.row_ids.truncate(self.entries.len());
        self.row_ids[index]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlossaryOutcome {
    /// Save button or Cmd/Ctrl+S — validate, write, reload.
    Save,
    /// Cancel, Esc on a clean form, or Discard in the confirmation —
    /// throw the working copy away.
    Close,
    /// An action from the file-conflict banner.
    Conflict(crate::ui::conflict::ConflictAction),
    /// A row's trash button. The App applies it ([`delete_entry`]) only
    /// after `ClipApp::execute` has disarmed the key that pressed it, so
    /// a held Space can't go on to delete the rows below.
    Delete(usize),
}

/// Split a comma-separated language-scope field into the entry's list.
/// An empty field means "all pairs", matching the loader's own
/// normalization of an omitted `languages` key.
pub fn parse_languages(input: &str) -> Vec<String> {
    let parsed: Vec<String> = input
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if parsed.is_empty() {
        vec!["*".into()]
    } else {
        parsed
    }
}

/// Render an entry's language list back into the single-line field.
pub fn format_languages(languages: &[String]) -> String {
    languages.join(", ")
}

/// Indices (into `entries`) surviving the search query. Indices rather
/// than references so the row buttons can act on the real entry even
/// while a filter is applied.
pub fn filter_indices(entries: &[GlossaryEntry], query: &str) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..entries.len()).collect();
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| entry_matches(e, &q))
        .map(|(i, _)| i)
        .collect()
}

fn entry_matches(entry: &GlossaryEntry, q_lc: &str) -> bool {
    if entry.source.to_lowercase().contains(q_lc) || entry.target.to_lowercase().contains(q_lc) {
        return true;
    }
    if entry
        .languages
        .iter()
        .any(|l| l.to_lowercase().contains(q_lc))
    {
        return true;
    }
    entry
        .note
        .as_deref()
        .is_some_and(|n| n.to_lowercase().contains(q_lc))
}

/// A blank entry for the Add button. Scoped to all pairs, which is the
/// overwhelmingly common case (product names, acronyms).
pub fn blank_entry() -> GlossaryEntry {
    GlossaryEntry {
        source: String::new(),
        target: String::new(),
        languages: vec!["*".into()],
        note: None,
    }
}

/// Add a row and open it in the edit panel. Returns the field to begin in.
pub fn add_entry(model: &mut GlossaryModel, entry: GlossaryEntry) -> egui::Id {
    // A blank row matches no non-empty query, so clear the
    // filter — otherwise Add appears to do nothing.
    model.query.clear();
    model.entries.push(entry);
    let index = model.entries.len() - 1;
    begin_editing(model, index);
    model.field_id(index, "Source")
}

/// Point the edit panel at `index`, refilling the text buffers from
/// that entry. Call this on every selection change — the buffers are
/// per-row state, and reusing a stale one would copy one row's
/// languages onto another.
pub fn begin_editing(model: &mut GlossaryModel, index: usize) {
    let Some(entry) = model.entries.get(index) else {
        return;
    };
    model.lang_buf = format_languages(&entry.languages);
    model.note_buf = entry.note.clone().unwrap_or_default();
    model.editing = Some(index);
}

/// Drop the edited row, keeping the edit panel pointed at something
/// sensible (the row that slid into its place, or nothing).
pub fn delete_entry(model: &mut GlossaryModel, index: usize) {
    if index >= model.entries.len() {
        return;
    }
    model.row_id(index);
    model.row_ids.remove(index);
    model.entries.remove(index);
    match model.editing {
        Some(editing) if editing == index => {
            if index < model.entries.len() {
                begin_editing(model, index);
            } else if model.entries.is_empty() {
                model.editing = None;
            } else {
                begin_editing(model, model.entries.len() - 1);
            }
        }
        // Rows after the removed one shifted down by one.
        Some(editing) if editing > index => model.editing = Some(editing - 1),
        _ => {}
    }
}

/// Short display form of an entry's language scope, for the scope pill:
/// `All pairs`, `DE → EN`, or `DE → EN +1` when it lists several.
pub fn scope_label(languages: &[String]) -> String {
    let scoped: Vec<&String> = languages.iter().filter(|l| l.trim() != "*").collect();
    if scoped.is_empty() || scoped.len() < languages.len() {
        return "All pairs".into();
    }
    let pair = |l: &str| match l.split_once("->") {
        Some((a, b)) => format!("{} → {}", a.trim().to_uppercase(), b.trim().to_uppercase()),
        None => l.trim().to_uppercase(),
    };
    let first = pair(scoped[0]);
    if scoped.len() > 1 {
        format!("{first} +{}", scoped.len() - 1)
    } else {
        first
    }
}

/// Height of one table row.
const ROW_H: f32 = 40.0;
/// Width of the scope column.
const SCOPE_W: f32 = 112.0;
/// Gap between table columns.
const COL_GAP: f32 = 12.0;

/// Column layout of the entry table at width `w`.
struct Columns {
    source: f32,
    target: f32,
    scope: f32,
    /// `None` below [`crate::ui::settings::NARROW_WIDTH`]: the note is
    /// shown in the editor card only.
    note: Option<f32>,
    actions: f32,
}

impl Columns {
    fn new(w: f32, narrow: bool, control_h: f32) -> Self {
        let actions = 2.0 * control_h + 2.0;
        let gaps = if narrow { 3.0 } else { 4.0 } * COL_GAP + 2.0 * space::M;
        let rest = (w - SCOPE_W - actions - gaps).max(120.0);
        if narrow {
            Self {
                source: rest * 0.5,
                target: rest * 0.5,
                scope: SCOPE_W,
                note: None,
                actions,
            }
        } else {
            Self {
                source: rest * 0.3,
                target: rest * 0.3,
                scope: SCOPE_W,
                note: Some(rest * 0.4),
                actions,
            }
        }
    }

    /// Cell rects of a row spanning `row` (left padding `space::M`).
    fn cells(&self, row: Rect) -> [Rect; 5] {
        let mut x = row.left() + space::M;
        let mut next = |w: f32| {
            let r = Rect::from_min_max(pos2(x, row.top()), pos2(x + w, row.bottom()));
            x += w + COL_GAP;
            r
        };
        let source = next(self.source);
        let target = next(self.target);
        let scope = next(self.scope);
        let note = next(self.note.unwrap_or(0.0));
        let note = if self.note.is_some() {
            note
        } else {
            Rect::NOTHING
        };
        let actions = Rect::from_min_max(
            pos2(row.right() - space::S - self.actions, row.top()),
            pos2(row.right() - space::S, row.bottom()),
        );
        [source, target, scope, note, actions]
    }
}

/// Paint the editor. Returns an outcome iff the user asked for a
/// transition this frame; the App routes it (`app/glossary.rs`).
pub fn draw(ui: &mut egui::Ui, model: &mut GlossaryModel) -> Option<GlossaryOutcome> {
    let ctx = &ui.ctx().clone();
    let mut outcome: Option<GlossaryOutcome> = None;
    let dirty = model.dirty();

    // Keyboard first, so a shortcut wins over whatever widget has
    // focus. Esc on a dirty form opens the confirmation instead of
    // discarding — this window holds typed work, like Settings.
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let save_combo = widgets::command_key_pressed(ctx, egui::Key::S);
    // An open confirmation owns the keyboard: Esc answers it (below), and
    // no window shortcut runs behind it.
    let modal = model.has_modal();
    let conflict_modal = model.conflict.as_ref().is_some_and(|c| c.confirm_reload);
    if esc && !conflict_modal && !egui::Popup::is_any_open(ctx) {
        if model.confirm_discard {
            model.confirm_discard = false;
        } else if dirty {
            model.confirm_discard = true;
        } else {
            outcome = Some(GlossaryOutcome::Close);
        }
    } else if save_combo && !esc && dirty && !modal {
        outcome = Some(GlossaryOutcome::Save);
    }

    #[derive(Clone, Copy)]
    enum FooterClick {
        Cancel,
        Save,
    }
    let mut footer_click = None;
    widgets::transient_window(ui, |ui| {
        widgets::with_footer(
            ui,
            &[("Cmd+S", "save"), ("Cmd+F", "search"), ("Esc", "close")],
            |ui| draw_body(ui, model, &mut outcome),
            |ui| {
                if widgets::button(ui, Kind::Secondary, "Cancel", None).clicked() {
                    footer_click = Some(FooterClick::Cancel);
                }
                let save = ui
                    .add_enabled_ui(dirty, |ui| widgets::button(ui, Kind::Primary, "Save", None))
                    .inner;
                if save.clicked() {
                    footer_click = Some(FooterClick::Save);
                }
            },
        );
    });
    match footer_click {
        // Route through the same dirty check as Esc so a stray click
        // cannot silently discard the working copy.
        Some(FooterClick::Cancel) if model.dirty() => model.confirm_discard = true,
        Some(FooterClick::Cancel) => outcome = Some(GlossaryOutcome::Close),
        Some(FooterClick::Save) if dirty => outcome = Some(GlossaryOutcome::Save),
        _ => {}
    }

    if model.confirm_discard {
        match widgets::confirm_modal(
            ctx,
            egui::Id::unique("clipt9n.glossary.discard"),
            &Confirm {
                title: "Discard glossary changes?",
                body: "Your edits haven't been written to glossary.toml.",
                confirm: "Discard",
                cancel: "Keep editing",
                danger: true,
            },
        ) {
            ConfirmOutcome::Open => {}
            ConfirmOutcome::Cancelled => model.confirm_discard = false,
            ConfirmOutcome::Confirmed => {
                model.confirm_discard = false;
                outcome = Some(GlossaryOutcome::Close);
            }
        }
    }

    outcome
}

/// Fixed bands (top and bottom) around an editor's flexible middle.
///
/// Their heights are remembered from the previous pass; when the middle
/// would get less than its minimum (short window, several banners and
/// the editor card up), the whole body becomes one scroll area instead,
/// so nothing overlaps or clips (plan §3: footer-first + scrollable body).
pub(crate) mod bands {
    fn key(id: egui::Id) -> egui::Id {
        id.with("clipt9n.editor_bands")
    }

    /// Whether the body should scroll as a whole this pass.
    /// Hysteresis: leaving the stacked mode needs this much extra room,
    /// so a scrollbar changing the wrap width can't flip the layout back
    /// and forth.
    const HYSTERESIS: f32 = 32.0;

    pub fn stacked(ui: &egui::Ui, id: egui::Id, middle_min: f32) -> bool {
        let (top, bottom) = ui
            .ctx()
            .data(|d| d.get_temp::<(f32, f32)>(key(id)))
            .unwrap_or((0.0, 0.0));
        let was = ui
            .ctx()
            .data(|d| d.get_temp::<bool>(key(id).with("stacked")))
            .unwrap_or(false);
        let need = middle_min + if was { HYSTERESIS } else { 0.0 };
        let stacked = ui.available_height() - top - bottom < need;
        ui.ctx()
            .data_mut(|d| d.insert_temp(key(id).with("stacked"), stacked));
        stacked
    }

    /// Store this pass's band heights; a change re-runs the pass so the
    /// layout decision never lags a frame behind.
    pub fn record(ui: &egui::Ui, id: egui::Id, top: f32, bottom: f32) {
        let prev = ui.ctx().data(|d| d.get_temp::<(f32, f32)>(key(id)));
        let changed = prev.is_none_or(|(t, b)| (t - top).abs() > 0.5 || (b - bottom).abs() > 0.5);
        if changed {
            ui.ctx().data_mut(|d| d.insert_temp(key(id), (top, bottom)));
            ui.ctx().request_discard("editor band heights changed");
        }
    }
}

/// Smallest table height (header + 1½ rows) before the body scrolls as a
/// whole.
const TABLE_MIN: f32 = 28.0 + 1.5 * ROW_H;

fn draw_body(ui: &mut egui::Ui, model: &mut GlossaryModel, outcome: &mut Option<GlossaryOutcome>) {
    let p = theme::palette(ui);
    let narrow = ui.available_width() < crate::ui::settings::NARROW_WIDTH;
    let mx = if narrow { space::L } else { space::XL } as i8;
    let id = egui::Id::unique("clipt9n.glossary.body");
    let editing = model.editing.is_some_and(|i| i < model.entries.len());
    let has_bottom = editing || !model.err_msg.is_empty();
    let bottom_margin = Margin {
        left: mx,
        right: mx,
        top: space::S as i8,
        bottom: space::M as i8,
    };
    let bottom = |ui: &mut egui::Ui, model: &mut GlossaryModel| {
        ui.spacing_mut().item_spacing.y = space::S;
        if editing {
            draw_edit_card(ui, model);
        }
        if !model.err_msg.is_empty() {
            widgets::banner(ui, Tone::Bad, &model.err_msg);
        }
    };

    if bands::stacked(ui, id, TABLE_MIN) {
        let (mut top_h, mut bottom_h) = (0.0, 0.0);
        ScrollArea::vertical()
            .id_salt("glossary_stacked")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                top_h = draw_top(ui, model, outcome, mx);
                egui::Frame::new()
                    .inner_margin(Margin::symmetric(mx, 0))
                    .show(ui, |ui| draw_table(ui, model, narrow, false, outcome));
                if has_bottom {
                    let card = egui::Frame::new()
                        .inner_margin(bottom_margin)
                        .show(ui, |ui| bottom(ui, model))
                        .response;
                    bottom_h = card.rect.height();
                    // A newly opened editor card is brought into view.
                    let key = id.with("shown_editing");
                    let shown = ui.ctx().data(|d| d.get_temp::<Option<usize>>(key));
                    if shown != Some(model.editing) {
                        ui.ctx().data_mut(|d| d.insert_temp(key, model.editing));
                        if model.editing.is_some() {
                            card.scroll_to_me(None);
                        }
                    }
                }
                crate::ui::widgets::reveal_keyboard_focus(ui);
            });
        bands::record(ui, id, top_h, bottom_h);
        return;
    }

    let top_h = draw_top(ui, model, outcome, mx);
    // The editor card (and a save error) are pinned above the footer; the
    // table claims whatever height is left and scrolls inside it.
    let mut bottom_h = 0.0;
    if has_bottom {
        bottom_h = egui::Panel::bottom("glossary_editor")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(bottom_margin),
            )
            .show(ui, |ui| bottom(ui, model))
            .response
            .rect
            .height();
    }
    egui::Frame::new()
        .inner_margin(Margin::symmetric(mx, 0))
        .show(ui, |ui| draw_table(ui, model, narrow, true, outcome));
    bands::record(ui, id, top_h, bottom_h);
}

/// Toolbar, banners and the conflict banner. Returns the band's height.
fn draw_top(
    ui: &mut egui::Ui,
    model: &mut GlossaryModel,
    outcome: &mut Option<GlossaryOutcome>,
    mx: i8,
) -> f32 {
    egui::Frame::new()
        .inner_margin(Margin {
            left: mx,
            right: mx,
            top: space::L as i8,
            bottom: space::M as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            draw_toolbar(ui, model);
            draw_banners(ui, model);
            if let Some(conflict) = model.conflict.as_mut() {
                if let Some(action) = crate::ui::conflict::draw(ui, conflict) {
                    *outcome = Some(GlossaryOutcome::Conflict(action));
                }
            }
        })
        .response
        .rect
        .height()
}

fn draw_toolbar(ui: &mut egui::Ui, model: &mut GlossaryModel) {
    let count = model.entries.len();
    let count_label = format!("{count} {}", if count == 1 { "entry" } else { "entries" });
    // Measure the right-hand controls so the search field can take the
    // rest while keeping the visual (and Tab) order search → Add → count.
    let add_text_w = ui
        .painter()
        .layout_no_wrap(
            "Add entry".into(),
            theme::strong_font(ui.ctx(), theme::size::BODY),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x;
    let add_w = 2.0 * 14.0 + 16.0 + 6.0 + add_text_w;
    let pill_w = ui
        .painter()
        .layout_no_wrap(
            count_label.clone(),
            theme::strong_font(ui.ctx(), theme::size::CAPTION),
            egui::Color32::PLACEHOLDER,
        )
        .size()
        .x
        + 2.0 * space::S
        + 2.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let search_w = (ui.available_width() - add_w - pill_w - 3.0 * space::S).max(120.0);
        ui.scope(|ui| {
            ui.set_width(search_w);
            widgets::search_field_with_hint(
                ui,
                &mut model.query,
                egui::Id::unique("glossary_search"),
                "Search entries",
            )
            .accessible_name("Search entries");
        });
        let add = widgets::button(ui, Kind::Secondary, "Add entry", Some(Icon::Plus))
            .accessible_name("+ Add entry");
        if add.clicked() {
            let source = add_entry(model, blank_entry());
            ui.memory_mut(|m| m.request_focus(source));
        }
        ui.add_space(space::XS);
        widgets::pill(ui, Tone::Neutral, &count_label);
    });
}

fn draw_banners(ui: &mut egui::Ui, model: &GlossaryModel) {
    if let Some(err) = model.load_error.as_deref() {
        widgets::banner(
            ui,
            Tone::Bad,
            &format!(
                "{err}\n\nThe file could not be parsed, so the table below starts empty. \
                 Saving replaces the file with the entries you build here."
            ),
        );
    }
    if model.comments_will_be_dropped {
        widgets::banner(
            ui,
            Tone::Warn,
            "This file has comments. Saving from this editor rewrites it from the \
             entries below, which drops them. Use \"Open glossary\" from the tray to \
             edit the file directly instead.",
        );
    }
}

fn draw_table(
    ui: &mut egui::Ui,
    model: &mut GlossaryModel,
    narrow: bool,
    scroll: bool,
    outcome: &mut Option<GlossaryOutcome>,
) {
    let p = theme::palette(ui);
    if model.entries.is_empty() {
        widgets::empty_state(
            ui,
            Icon::Book,
            "No glossary entries yet",
            "Add the terms the model must always translate the same way — product names, \
             legal terms, acronyms.",
        );
        return;
    }
    let visible = filter_indices(&model.entries, &model.query);
    if visible.is_empty() {
        widgets::empty_state(
            ui,
            Icon::Search,
            "No matches",
            &format!("No entry matches “{}”.", model.query.trim()),
        );
        return;
    }

    let h = theme::control_height(ui.ctx());
    let cols = Columns::new(ui.available_width(), narrow, h);

    // Header.
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let titles = ["Source", "Target", "Scope", "Note"];
    for (title, cell) in titles.iter().zip(cols.cells(head)) {
        if cell == Rect::NOTHING {
            continue;
        }
        ui.painter().text(
            pos2(cell.left(), cell.center().y),
            Align2::LEFT_CENTER,
            *title,
            theme::strong_font(ui.ctx(), theme::size::CAPTION),
            p.ink_3,
        );
    }
    ui.painter().hline(
        head.x_range(),
        head.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );

    // Deferred so the row loop can borrow `model.entries` immutably.
    let mut edit_request: Option<usize> = None;
    let mut delete_request: Option<usize> = None;
    let row_ids: Vec<u64> = visible.iter().map(|&i| model.row_id(i)).collect();
    let mut rows = |ui: &mut egui::Ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (&index, &row_id) in visible.iter().zip(&row_ids) {
            // Widgets keyed by the entry, not its position: deleting a row
            // must not hand its ids (and focus) to the next one.
            ui.push_id(("glossary_row", row_id), |ui| {
                let entry = &model.entries[index];
                let active = model.editing == Some(index);
                let (row, row_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::CLICK);
                if row_resp.clicked() {
                    edit_request = Some(index);
                }
                if !ui.is_rect_visible(row) {
                    return;
                }
                let painter = ui.painter();
                if active {
                    painter.rect_filled(
                        row,
                        RADIUS_CONTROL,
                        Palette::over(p.accent_soft, p.surface),
                    );
                    painter.rect_filled(
                        Rect::from_min_size(
                            pos2(row.left(), row.top() + 8.0),
                            vec2(3.0, row.height() - 16.0),
                        ),
                        2,
                        p.accent_text,
                    );
                } else {
                    if row_resp.hovered() {
                        painter.rect_filled(row, RADIUS_CONTROL, p.surface_2);
                    }
                    painter.hline(
                        row.shrink2(vec2(space::S, 0.0)).x_range(),
                        row.bottom() - 0.5,
                        Stroke::new(1.0, p.border_soft),
                    );
                }
                let [c_source, c_target, c_scope, c_note, c_actions] = cols.cells(row);
                cell_label(
                    ui,
                    c_source,
                    text::body(row_term(&entry.source)).color(p.ink),
                );
                cell_label(
                    ui,
                    c_target,
                    text::body(row_term(&entry.target)).color(p.ink_2),
                );
                let scope = scope_label(&entry.languages);
                let tone = if scope == "All pairs" {
                    Tone::Neutral
                } else {
                    Tone::Accent
                };
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(c_scope)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        widgets::pill(ui, tone, &scope);
                    },
                );
                if c_note != Rect::NOTHING {
                    if let Some(note) = entry.note.as_deref() {
                        cell_label(ui, c_note, text::small(note).color(p.ink_3));
                    }
                }
                let term = row_term(&entry.source);
                ui.scope_builder(
                    UiBuilder::new()
                        .max_rect(c_actions)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if widgets::icon_button(ui, Icon::Pencil, &format!("Edit {term}")).clicked()
                        {
                            edit_request = Some(index);
                        }
                        if widgets::icon_button(ui, Icon::Trash, &format!("Delete {term}"))
                            .clicked()
                        {
                            delete_request = Some(index);
                        }
                    },
                );
            });
        }
        ui.add_space(space::M);
    };
    if scroll {
        // Exactly the height left: a minimum here would overlap the card.
        let avail = ui.available_height().max(0.0);
        ScrollArea::vertical()
            .id_salt("glossary_rows")
            .max_height(avail)
            .min_scrolled_height(avail)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                rows(ui);
                crate::ui::widgets::reveal_keyboard_focus(ui);
            });
    } else {
        rows(ui);
    }

    // Delete first: an index captured this frame refers to the
    // pre-delete vector, so applying an edit afterwards would point at
    // the wrong row. Only one can fire per frame in practice.
    if let Some(index) = delete_request {
        // Applied by the App after `execute` (B14), not here.
        *outcome = Some(GlossaryOutcome::Delete(index));
    } else if let Some(index) = edit_request {
        if model.editing != Some(index) {
            begin_editing(model, index);
        }
    }
}

/// Below this window height the editor card drops its help paragraph.
const COMPACT_HEIGHT: f32 = 520.0;

/// "Scope: `*` applies to every language pair; `de->en` …" with the
/// syntax in monospace (Inter would ligate `->` into an arrow).
fn scope_help(ui: &egui::Ui) -> egui::text::LayoutJob {
    let p = theme::palette(ui);
    let mut job = egui::text::LayoutJob::default();
    let prose = egui::TextFormat::simple(egui::FontId::proportional(theme::size::SMALL), p.ink_3);
    let code = egui::TextFormat::simple(egui::FontId::monospace(theme::size::CAPTION), p.ink_2);
    for (s, mono) in [
        ("Scope: ", false),
        ("*", true),
        (" applies to every language pair; ", false),
        ("de->en", true),
        (
            " limits the entry to one direction. Separate several with commas.",
            false,
        ),
    ] {
        job.append(s, 0.0, if mono { code.clone() } else { prose.clone() });
    }
    job
}

/// A truncating, non-selectable label vertically centred in `rect`.
fn cell_label(ui: &mut egui::Ui, rect: Rect, rich: egui::RichText) {
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.add(egui::Label::new(rich).truncate().selectable(false));
        },
    );
}

/// Row display for a term, with a placeholder for the blank row Add
/// creates — an empty cell reads as a rendering bug.
fn row_term(term: &str) -> String {
    if term.trim().is_empty() {
        "(empty)".into()
    } else {
        term.to_owned()
    }
}

/// For a new entry with the words as they stood in the user's texts: the
/// glossary finds a term only as it is written.
pub const BASIC_FORM: &str = "Enter the basic form, for example the singular.";

/// The card for the row under edit: a 2×2 grid (Source, Target / Scope,
/// Note), the scope help, and `Close editor`.
fn draw_edit_card(ui: &mut egui::Ui, model: &mut GlossaryModel) {
    let Some(index) = model.editing else {
        return;
    };
    let p = theme::palette(ui);
    let compact = ui.ctx().content_rect().height() < COMPACT_HEIGHT;
    let mut close = false;
    let ids: Vec<(&str, egui::Id)> = ["Source", "Target", "Scope", "Note"]
        .into_iter()
        .map(|field| (field, model.field_id(index, field)))
        .collect();
    let id_of = |field: &str| {
        ids.iter()
            .find(|(f, _)| *f == field)
            .map(|(_, id)| *id)
            .expect("every card field has an id")
    };
    let row = model.row_id(index);
    // Split the buffers off `model` so the entry can be borrowed
    // mutably alongside them.
    let GlossaryModel {
        entries,
        lang_buf,
        note_buf,
        hint,
        ..
    } = model;
    let entry = &mut entries[index];
    let hint = hint.as_ref().filter(|(of, _)| *of == row);
    let hint = hint.map(|(_, hint)| hint.as_str());

    egui::Frame::new()
        .fill(p.surface_2)
        .stroke(Stroke::new(1.0, p.border_soft))
        .corner_radius(RADIUS_CARD)
        .inner_margin(Margin {
            left: space::L as i8,
            right: space::L as i8,
            top: space::M as i8,
            bottom: space::S as i8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = space::S;
            let col_w = (ui.available_width() - space::L) / 2.0;
            let pair = |ui: &mut egui::Ui,
                        a: (&str, &mut String, &str, bool),
                        b: (&str, &mut String, &str, bool)| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = space::L;
                    for (label, value, example, mono) in [a, b] {
                        ui.allocate_ui_with_layout(
                            vec2(col_w, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(col_w);
                                ui.spacing_mut().item_spacing.y = space::XS;
                                let mut l = ui.add(
                                    egui::Label::new(text::small(label).color(p.ink_2))
                                        .selectable(false),
                                );
                                if compact && mono {
                                    l = l.on_hover_text(scope_help(ui));
                                }
                                let mut edit = TextEdit::singleline(value)
                                    .id(id_of(label))
                                    .hint_text(example)
                                    .desired_width(col_w);
                                if mono {
                                    edit = edit.font(egui::TextStyle::Monospace);
                                }
                                let r = ui.add(edit).labelled_by(l.id);
                                widgets::focus_ring(ui, &r);
                                let hint = hint.filter(|_| !mono && label != "Note");
                                if let Some(hint) = hint {
                                    ui.ctx().accesskit_node_builder(r.id, |node| {
                                        node.set_description(hint);
                                    });
                                }
                            },
                        );
                    }
                });
            };
            pair(
                ui,
                (
                    "Source",
                    &mut entry.source,
                    "Term as it appears in text",
                    false,
                ),
                ("Target", &mut entry.target, "Mandated translation", false),
            );
            pair(
                ui,
                ("Scope", lang_buf, "* or de->en, comma separated", true),
                ("Note", note_buf, "Optional hint for the model", false),
            );
            // On a short window the help moves into the Scope tooltip so
            // the table keeps some rows.
            if !compact {
                ui.add(egui::Label::new(scope_help(ui)).wrap().selectable(false));
            }
            ui.horizontal(|ui| {
                let about = match hint {
                    Some(hint) => text::caption(hint).color(p.ink_2),
                    None => {
                        text::caption("Changes are written when you press Save.").color(p.ink_3)
                    }
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::button(ui, Kind::Ghost, "Close editor", None).clicked() {
                        close = true;
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(about).wrap().selectable(false));
                    });
                });
            });
        });

    // Push the buffers back into the entry every frame — the fields are
    // the source of truth while the card is open.
    entry.languages = parse_languages(lang_buf);
    entry.note = if note_buf.trim().is_empty() {
        None
    } else {
        Some(note_buf.clone())
    };
    if close {
        model.editing = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(source: &str, target: &str) -> GlossaryEntry {
        GlossaryEntry {
            source: source.into(),
            target: target.into(),
            languages: vec!["*".into()],
            note: None,
        }
    }

    #[test]
    fn empty_language_field_means_all_pairs() {
        assert_eq!(parse_languages(""), vec!["*".to_string()]);
        assert_eq!(parse_languages("  , ,"), vec!["*".to_string()]);
    }

    #[test]
    fn language_field_splits_and_trims() {
        assert_eq!(
            parse_languages(" de->en , tr->en "),
            vec!["de->en".to_string(), "tr->en".to_string()]
        );
    }

    #[test]
    fn language_field_round_trips() {
        let langs = vec!["de->en".to_string(), "*".to_string()];
        assert_eq!(parse_languages(&format_languages(&langs)), langs);
    }

    #[test]
    fn filter_matches_source_target_languages_and_note() {
        let mut noted = entry("SLA", "SLA");
        noted.note = Some("service level agreement".into());
        let mut scoped = entry("Vorgang", "case");
        scoped.languages = vec!["de->en".into()];
        let entries = vec![entry("Smart Table", "Smart Table"), noted, scoped];

        assert_eq!(filter_indices(&entries, ""), vec![0, 1, 2]);
        assert_eq!(filter_indices(&entries, "smart"), vec![0]);
        assert_eq!(filter_indices(&entries, "service"), vec![1]);
        assert_eq!(filter_indices(&entries, "de->en"), vec![2]);
        assert!(filter_indices(&entries, "nothing").is_empty());
    }

    /// Round-10 finding: the card's fields were keyed by their label only,
    /// so Undo in Beta's Target restored Alpha's edited text into Beta.
    /// Fields are keyed by session, row and field now — also across
    /// openings of the editor.
    #[test]
    fn undo_never_crosses_rows_or_sessions() {
        fn undo_in_target(harness: &mut egui_kittest::Harness<'_, GlossaryModel>, index: usize) {
            let id = harness.state_mut().field_id(index, "Target");
            harness.ctx.memory_mut(|m| m.request_focus(id));
            harness.run();
            harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            harness.run();
        }
        let model = GlossaryModel {
            entries: vec![entry("Alpha", "One"), entry("Beta", "Two")],
            original: vec![entry("Alpha", "One"), entry("Beta", "Two")],
            ..Default::default()
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(theme::install)
            .with_size(GLOSSARY_INNER_SIZE)
            .build_ui_state(
                |ui, m: &mut GlossaryModel| {
                    let _ = draw(ui, m);
                },
                model,
            );
        begin_editing(harness.state_mut(), 0);
        harness.run();
        let id = harness.state_mut().field_id(0, "Target");
        harness.ctx.memory_mut(|m| m.request_focus(id));
        harness.run();
        harness.key_press(egui::Key::End);
        for _ in 0..3 {
            harness.event(egui::Event::Text("-edited".into()));
            // Let each edit settle into its own undo point.
            harness.run_steps(12);
        }
        assert_eq!(
            harness.state().entries[0].target,
            "One-edited-edited-edited"
        );

        begin_editing(harness.state_mut(), 1);
        harness.run();
        undo_in_target(&mut harness, 1);
        assert_eq!(
            harness.state().entries[1].target,
            "Two",
            "Beta is untouched"
        );

        // A new opening of the editor, same rows: no recall either.
        let reopened = GlossaryModel {
            entries: vec![entry("Alpha", "One"), entry("Beta", "Two")],
            ..Default::default()
        };
        *harness.state_mut() = reopened;
        begin_editing(harness.state_mut(), 0);
        harness.run();
        undo_in_target(&mut harness, 0);
        assert_eq!(harness.state().entries[0].target, "One", "no recall");
    }

    #[test]
    fn dirty_tracks_the_working_copy_against_the_snapshot() {
        let entries = vec![entry("a", "b")];
        let mut model = GlossaryModel {
            entries: entries.clone(),
            original: entries,
            ..Default::default()
        };
        assert!(!model.dirty());
        model.entries[0].target = "c".into();
        assert!(model.dirty());
        model.entries[0].target = "b".into();
        assert!(!model.dirty(), "reverting an edit clears dirty");
    }

    #[test]
    fn begin_editing_refills_buffers_from_the_selected_row() {
        let mut scoped = entry("Vorgang", "case");
        scoped.languages = vec!["de->en".into()];
        scoped.note = Some("legal term".into());
        let mut model = GlossaryModel {
            entries: vec![entry("a", "b"), scoped],
            lang_buf: "stale".into(),
            note_buf: "stale".into(),
            ..Default::default()
        };
        begin_editing(&mut model, 1);
        assert_eq!(model.editing, Some(1));
        assert_eq!(model.lang_buf, "de->en");
        assert_eq!(model.note_buf, "legal term");
    }

    #[test]
    fn deleting_the_edited_row_moves_the_panel_to_the_next_row() {
        let mut model = GlossaryModel {
            entries: vec![entry("a", "a"), entry("b", "b"), entry("c", "c")],
            ..Default::default()
        };
        begin_editing(&mut model, 1);
        delete_entry(&mut model, 1);
        assert_eq!(model.entries.len(), 2);
        assert_eq!(model.editing, Some(1));
        assert_eq!(
            model.entries[1].source, "c",
            "panel follows the row that slid up"
        );
    }

    #[test]
    fn deleting_the_last_row_clears_the_edit_panel() {
        let mut model = GlossaryModel {
            entries: vec![entry("a", "a")],
            ..Default::default()
        };
        begin_editing(&mut model, 0);
        delete_entry(&mut model, 0);
        assert!(model.entries.is_empty());
        assert_eq!(model.editing, None);
    }

    #[test]
    fn deleting_a_row_above_the_edited_one_shifts_the_index() {
        let mut model = GlossaryModel {
            entries: vec![entry("a", "a"), entry("b", "b"), entry("c", "c")],
            ..Default::default()
        };
        begin_editing(&mut model, 2);
        delete_entry(&mut model, 0);
        assert_eq!(model.editing, Some(1));
        assert_eq!(model.entries[1].source, "c");
    }
}
