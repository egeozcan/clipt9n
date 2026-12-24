//! Settings › Actions: the list the picker shows, in its order, with the
//! fields of the one row that is open.
//!
//! The form edits a copy of the list. A new action has a provisional id,
//! which no name can produce; Save gives it one made from its name
//! ([`ActionsForm::candidate`]).

use egui::{
    pos2, vec2, Align2, FontId, Margin, Rect, Role, Sense, Stroke, TextEdit, UiBuilder, WidgetInfo,
};

use super::{field_width, note, request_leave, Form, SettingsModel, SettingsOutcome, FIELD_MAX};
use crate::actions::{
    self, ActionHotkey, Actions, Does, Entry, Item, Loaded, Output, Problem, PROVISIONAL,
};
use crate::app::atomic::FileBaseline;
use crate::config::{Config, ConnectionId, NativeCombo};
use crate::hotkeys::Taken;
use crate::llm::templates::TemplateKind;
use crate::ui::conflict::FileConflict;
use crate::ui::theme::{self, size, space, text, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::widgets::{self, Icon, Kind, Tone};

mod connections;
pub(super) mod shortcut;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    /// The row itself, of an action or a connection.
    Row(u64),
    /// The address and the key field of a connection.
    Address(u64),
    Key(u64),
    /// The shortcut of an action, and the letter in it.
    Shortcut(u64),
    Letter(u64),
    /// The card on the Hotkeys page.
    Screen,
    /// The first field to fill in the open row.
    Fields,
    Undo,
}

#[derive(Debug, Clone)]
struct Deleted {
    at: usize,
    key: u64,
    item: Item<Entry>,
    name: String,
}

/// State of the page.
#[derive(Debug, Clone)]
pub struct ActionsForm {
    list: Actions,
    /// The list the form opened with, for the dirty check.
    original: Actions,
    /// The version of actions.toml a Save may replace.
    pub baseline: FileBaseline,
    /// Save writes the list even if it wasn't edited.
    overwrite: bool,
    pub problem: Option<Problem>,
    /// actions.toml has an error, or Save found that it changed.
    pub conflict: Option<FileConflict>,
    /// The file has comments: what is said about the copy a Save leaves.
    pub backup_note: Option<String>,
    /// The list whose connections the stored keys belong to: the last good
    /// one if the file is gone.
    pub keys_of: Actions,
    /// Shortcuts the system refused: another app has them.
    pub refused: Vec<NativeCombo>,
    /// This desktop session has no shortcuts for apps.
    pub no_shortcuts: bool,
    /// The form stayed open after a Save because of a refused shortcut.
    just_saved: bool,
    /// The keys on the card of `[screen]` while it is off.
    screen_keys: ActionHotkey,
    /// Identity of each row while the form is open: focus, the open row
    /// and the undo history of its fields follow it when it moves.
    keys: Vec<u64>,
    /// The same for the rows of the connections.
    connection_keys: Vec<u64>,
    next_key: u64,
    open: Option<u64>,
    /// Newest last; Undo works through all of them.
    deleted: Vec<Deleted>,
    focus: Option<Focus>,
    /// Scroll the row that was just opened into view, fields included.
    reveal: bool,
    /// Said by screen readers when it changes.
    announcement: String,
    drafts: Vec<connections::Draft>,
    /// The connection a request failed on, and what is said about it.
    repair: Option<(ConnectionId, String)>,
}

impl Default for ActionsForm {
    fn default() -> Self {
        Self::new(Loaded {
            actions: Actions::standard(),
            ..Loaded::default()
        })
    }
}

impl ActionsForm {
    pub fn new(loaded: Loaded) -> Self {
        let rows = loaded.actions.rows.len() as u64;
        let all = rows + loaded.actions.connections.len() as u64;
        let conflict = loaded
            .problem
            .as_ref()
            .and_then(|problem| problem.file_conflict(loaded.baseline));
        let screen_keys = loaded.actions.screen_hotkey().cloned();
        Self {
            screen_keys: screen_keys.unwrap_or_else(ActionHotkey::for_screen),
            original: loaded.actions.clone(),
            keys_of: loaded.actions.clone(),
            list: loaded.actions,
            baseline: loaded.baseline,
            overwrite: false,
            problem: loaded.problem,
            conflict,
            backup_note: None,
            refused: Vec::new(),
            no_shortcuts: false,
            just_saved: false,
            keys: (0..rows).collect(),
            connection_keys: (rows..all).collect(),
            next_key: all,
            open: None,
            deleted: Vec::new(),
            focus: None,
            reveal: false,
            announcement: String::new(),
            drafts: Vec::new(),
            repair: None,
        }
    }

    /// The list as if it had been edited to `list`.
    #[cfg(test)]
    pub(crate) fn set_list(&mut self, list: Actions) {
        let fresh = Self::new(Loaded {
            actions: list,
            ..Loaded::default()
        });
        self.keys = fresh.keys;
        self.connection_keys = fresh.connection_keys;
        self.next_key = fresh.next_key;
        self.list = fresh.list;
    }

    pub fn list(&self) -> &Actions {
        &self.list
    }

    pub fn dirty(&self) -> bool {
        self.list_changed() || self.has_typed_key()
    }

    /// Whether Save writes actions.toml. A new key alone doesn't.
    pub fn list_changed(&self) -> bool {
        self.overwrite || self.list != self.original
    }

    /// The user chose to replace `disk`, whatever is in it: from now on
    /// Save writes the list over that version. The stored keys belong to
    /// `replaced`, the list in it, and no longer to the one this form was
    /// loaded with: another copy of the app may have saved both.
    pub fn confirm_overwrite(&mut self, disk: FileBaseline, replaced: Actions) {
        self.baseline = disk;
        self.keys_of = replaced;
        self.overwrite = true;
        self.problem = None;
        self.conflict = None;
    }

    /// The list Save writes: new actions get an id made from their name.
    pub fn candidate(&self, cfg: &Config) -> Actions {
        let mut list = self.list.clone();
        for i in 0..list.rows.len() {
            let Some(name) = list.rows[i]
                .ok()
                .filter(|entry| entry.id.starts_with(PROVISIONAL))
                .map(|entry| entry.display_name(cfg))
            else {
                continue;
            };
            let id = list.new_id(&name);
            if let Some(entry) = list.rows[i].ok_mut() {
                entry.id = id;
            }
        }
        list
    }

    /// The first action or connection that isn't complete, and what to
    /// say. What was broken in the file is kept as it is and doesn't
    /// count. `cfg` is the main config as Save would write it.
    pub fn first_problem(&self, cfg: &Config) -> Option<String> {
        self.problem_at(cfg).map(|(_, why)| why)
    }

    /// The same, unless the fields it is about are open on this page and
    /// say it.
    pub(super) fn problem_out_of_sight(&self, cfg: &Config) -> Option<String> {
        match self.problem_at(cfg)? {
            (None, why) => Some(format!("{why} Fix it on the Hotkeys page.")),
            (Some(key), why) => {
                let shown = self.open == Some(key) || self.open_with_connection(key);
                (!shown).then_some(why)
            }
        }
    }

    /// The same for another page, with where to go. The Hotkeys page has a
    /// card of its own for the screen, and two shortcuts with the same keys
    /// can be told apart there as well.
    pub(super) fn problem_elsewhere(&self, cfg: &Config, on_hotkeys: bool) -> Option<String> {
        let (row, why) = self.problem_at(cfg)?;
        let page = match row {
            None if on_hotkeys => return None,
            None => "Hotkeys",
            Some(_) if on_hotkeys && self.incomplete(cfg).is_none() => return Some(why),
            Some(_) => "Actions",
        };
        Some(format!("{why} Fix it on the {page} page."))
    }

    /// With the row it is about, or none for the card of `[screen]`.
    fn problem_at(&self, cfg: &Config) -> Option<(Option<u64>, String)> {
        self.incomplete(cfg)
            .map(|(key, why)| (Some(key), why))
            .or_else(|| self.invalid_screen_shortcut().map(|why| (None, why)))
            .or_else(|| self.shortcut_conflict(cfg))
    }

    /// The first field on this page that has to be filled in.
    fn incomplete(&self, cfg: &Config) -> Option<(u64, String)> {
        let mut rows = self.list.rows.iter().zip(&self.keys);
        let incomplete = rows.find_map(|(row, key)| {
            let entry = row.ok()?;
            let why = entry.problem()?;
            Some((*key, format!("{}: {why}", entry.display_name(cfg))))
        });
        incomplete
            .or_else(|| self.connection_problem(cfg))
            .or_else(|| self.invalid_shortcut(cfg))
    }

    /// Open `row` and put the keyboard on it.
    pub fn open_row(&mut self, row: usize) {
        if let Some(key) = self.keys.get(row).copied() {
            self.open_key(key);
        }
    }

    fn open_key(&mut self, key: u64) {
        self.open = Some(key);
        self.focus = Some(Focus::Row(key));
        self.reveal = true;
    }

    pub fn is_open(&self, row: usize) -> bool {
        self.open.is_some() && self.open == self.keys.get(row).copied()
    }

    fn name(&self, row: usize, cfg: &Config) -> String {
        match &self.list.rows[row] {
            Item::Ok(entry) => entry.display_name(cfg),
            Item::Broken { raw, .. } => actions::broken_name(raw, cfg),
        }
    }

    fn is_full(&self) -> bool {
        self.list.rows.len() >= actions::MAX_ACTIONS
    }

    /// Add `entry` at the end, open it and go to its first field.
    fn add(&mut self, mut entry: Entry) {
        if self.is_full() {
            return;
        }
        let key = self.next_key;
        self.next_key += 1;
        if entry.id.is_empty() {
            entry.id = format!("{PROVISIONAL}{key}");
        }
        self.list.rows.push(Item::Ok(entry));
        self.keys.push(key);
        self.open = Some(key);
        self.focus = Some(Focus::Fields);
        self.reveal = true;
        self.announcement = format!("Added at position {}", self.keys.len());
    }

    fn duplicate(&mut self, row: usize, cfg: &Config) {
        if let Some(copy) = self.list.rows[row].ok().map(|entry| entry.copy(cfg)) {
            self.add(copy);
        }
    }

    fn restore_standard(&mut self) {
        let missing = self.list.missing_standard();
        let free = actions::MAX_ACTIONS.saturating_sub(self.list.rows.len());
        let first = self.next_key;
        for id in missing.into_iter().take(free) {
            self.list.rows.push(Item::Ok(Entry::standard(id)));
            self.keys.push(self.next_key);
            self.next_key += 1;
        }
        let added = self.next_key - first;
        if added > 0 {
            self.focus = Some(Focus::Row(first));
            self.announcement = match added {
                1 => format!("Added at position {}", self.keys.len()),
                n => format!("{n} actions added at the end"),
            };
        }
    }

    fn delete(&mut self, row: usize, cfg: &Config) {
        if self.list.rows.len() <= 1 {
            return;
        }
        let name = self.name(row, cfg);
        let key = self.keys.remove(row);
        self.announcement = format!("Deleted {name}");
        self.deleted.push(Deleted {
            at: row,
            key,
            item: self.list.rows.remove(row),
            name,
        });
        if self.open == Some(key) {
            self.open = None;
        }
        self.focus = Some(Focus::Undo);
    }

    fn undo(&mut self, cfg: &Config) {
        let Some(deleted) = self.deleted.pop() else {
            return;
        };
        let mut at = deleted.at.min(self.list.rows.len());
        let mut item = deleted.item;
        // A standard action may be back already, with "Restore standard
        // actions": two with one id can't both run.
        let id = item.ok().map(|entry| entry.id.clone());
        let mut rows = self.list.rows.iter();
        let twin = id.and_then(|id| rows.position(|row| row.ok().is_some_and(|e| e.id == id)));
        if let Some(twin) = twin {
            let untouched = |entry: &Entry| *entry == Entry::standard(&entry.id);
            if self.list.rows[twin].ok().is_some_and(untouched) {
                self.list.rows.remove(twin);
                self.keys.remove(twin);
                at -= usize::from(twin < at);
            } else if let Some(entry) = item.ok_mut() {
                // It was changed since: keep both.
                *entry = entry.copy(cfg);
                entry.id = format!("{PROVISIONAL}{}", deleted.key);
            }
        }
        self.list.rows.insert(at, item);
        self.keys.insert(at, deleted.key);
        self.announcement = format!(
            "{}, position {} of {}",
            self.name(at, cfg),
            at + 1,
            self.keys.len()
        );
        self.focus = Some(if self.deleted.is_empty() {
            Focus::Row(deleted.key)
        } else {
            Focus::Undo
        });
    }

    fn shift(&mut self, row: usize, down: bool, cfg: &Config) {
        let to = if down { row + 1 } else { row.wrapping_sub(1) };
        if to >= self.keys.len() {
            return;
        }
        self.list.rows.swap(row, to);
        self.keys.swap(row, to);
        if to == 0 || to + 1 == self.keys.len() {
            // The button that was pressed is disabled now.
            self.focus = Some(Focus::Row(self.keys[to]));
        }
        self.announcement = format!(
            "{}, position {} of {}",
            self.name(to, cfg),
            to + 1,
            self.keys.len()
        );
    }
}

/// The shortcuts of the Hotkeys page, for those that come after them.
pub(super) fn taken(model: &SettingsModel) -> Taken {
    let live = match &model.running {
        Some(running) => &running.hotkeys,
        None => &model.original.hotkey,
    };
    Taken {
        live: live.bindings(),
        saved: model.cfg.hotkey.bindings(),
    }
}

/// What a click on the page changes, once its rows are drawn.
enum Change {
    Toggle(u64),
    Open(u64),
    Shift {
        row: usize,
        down: bool,
    },
    Duplicate(usize),
    Delete(usize),
    Undo,
    Add(Box<Entry>),
    RestoreStandard,
    SendTo {
        row: usize,
        kind: Option<&'static str>,
    },
    SetUp(&'static str),
    /// Set up a provider in the open action, where its fields appear.
    SetUpHere(&'static str),
    RemoveConnection(usize),
}

/// What the rows are drawn from, besides the form.
struct Page<'a> {
    /// The main config as Save would write it.
    cfg: &'a Config,
    /// Per row, why its shortcut does nothing.
    shortcuts: Vec<Option<String>>,
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    outcome: &mut Option<SettingsOutcome>,
) {
    let mut change = None;
    let cfg = &model.config_as_saved();
    let page = Page {
        cfg,
        shortcuts: model.actions.shortcut_notes(cfg, &taken(model)),
    };
    draw_problem(ui, model, outcome);
    connections::draw_missing(ui, &model.actions, cfg, &mut change);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let undo_at = model.actions.deleted.last().map(|d| d.at);
        for row in 0..model.actions.keys.len() {
            if undo_at == Some(row) {
                draw_undo(ui, &mut model.actions, &mut change);
            }
            let id = model
                .session
                .field_id(("action.ui", model.actions.keys[row]));
            // The controls of a row keep their ids, and with them the focus,
            // when it moves.
            ui.scope_builder(UiBuilder::new().scope_id(id), |ui| {
                draw_row(ui, f, model, &page, row, &mut change, outcome);
            });
        }
        if undo_at.is_some_and(|at| at >= model.actions.keys.len()) {
            draw_undo(ui, &mut model.actions, &mut change);
        }
    });
    ui.add_space(space::XS);
    draw_list_buttons(ui, model, &mut change, outcome);
    connections::draw(ui, f, model, cfg, &mut change, outcome);
    announce(ui, &model.actions.announcement);

    let dir = model.config_dir.clone().unwrap_or_default();
    let form = &mut model.actions;
    match change {
        None => {}
        Some(Change::Toggle(key)) => {
            form.open = (form.open != Some(key)).then_some(key);
            form.reveal = form.open.is_some();
        }
        Some(Change::Shift { row, down }) => form.shift(row, down, cfg),
        Some(Change::Duplicate(row)) => form.duplicate(row, cfg),
        Some(Change::Delete(row)) => form.delete(row, cfg),
        Some(Change::Undo) => form.undo(cfg),
        Some(Change::Add(entry)) => form.add(*entry),
        Some(Change::RestoreStandard) => form.restore_standard(),
        Some(Change::SendTo { row, kind }) => form.send_to(row, kind, &dir, cfg),
        Some(Change::SetUp(kind)) => {
            if let Some(key) = form.set_up(kind, &dir, cfg) {
                form.open_key(key);
            }
        }
        Some(Change::SetUpHere(kind)) => {
            form.focus = form.set_up(kind, &dir, cfg).map(Focus::Address);
        }
        Some(Change::Open(key)) => form.open_key(key),
        Some(Change::RemoveConnection(at)) => {
            form.remove_connection(at, &dir, cfg);
            let next = form.connection_keys.get(at).or(form.connection_keys.last());
            form.focus = next.or(form.keys.last()).copied().map(Focus::Row);
            form.announcement = "Removed the connection".into();
        }
    }
}

/// What is wrong with the file, above the list.
fn draw_problem(
    ui: &mut egui::Ui,
    model: &mut SettingsModel,
    outcome: &mut Option<SettingsOutcome>,
) {
    let form = &mut model.actions;
    if let Some(conflict) = form.conflict.as_mut() {
        if let Some(action) = crate::ui::conflict::draw(ui, conflict) {
            *outcome = Some(SettingsOutcome::ActionsConflict(action));
        }
        ui.add_space(space::S);
        return;
    }
    let Some(problem) = &form.problem else {
        return;
    };
    widgets::banner(ui, Tone::Warn, &problem.message());
    // With edits in the list, Save settles it.
    if *problem == Problem::Gone && !form.dirty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, space::S);
            if widgets::button(ui, Kind::Secondary, "Bring back the last list", None).clicked() {
                *outcome = Some(SettingsOutcome::BringBackActions);
            }
            if widgets::button(ui, Kind::Secondary, "Keep the standard actions", None).clicked() {
                *outcome = Some(SettingsOutcome::KeepStandardActions);
            }
        });
    }
    ui.add_space(space::S);
}

/// A row and, when it is open, its fields on a card.
fn card(ui: &mut egui::Ui, open: bool, reveal: bool, add: impl FnOnce(&mut egui::Ui)) {
    let p = theme::palette(ui);
    let frame = if open {
        egui::Frame::new()
            .fill(p.surface_2)
            .stroke(Stroke::new(1.0, p.border_soft))
            .corner_radius(RADIUS_CARD)
    } else {
        // The same outer size, so rows don't shift sideways.
        egui::Frame::new().stroke(Stroke::new(1.0, egui::Color32::TRANSPARENT))
    };
    let card = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
    // A row that follows an open one needs air, or the card looks cut.
    if open {
        if reveal {
            let card = card.response.rect.expand(widgets::FOCUS_RING_OUTSET);
            // Of a card that doesn't fit, the top.
            let align = (card.height() > ui.clip_rect().height()).then_some(egui::Align::TOP);
            ui.scroll_to_rect(card, align);
        }
        ui.add_space(space::XS);
    }
}

/// Notes under the name of a row.
fn note_frame(ui: &mut egui::Ui, left: f32, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .inner_margin(Margin {
            left: left as i8,
            right: space::S as i8,
            // Below the focus ring of the row.
            top: if open { space::S } else { space::XS } as i8,
            bottom: space::S as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            add(ui);
        });
}

/// What the button of a row shows and says.
struct Head<'a> {
    /// Its number in the list, from 1.
    number: Option<usize>,
    name: &'a str,
    /// It can't be used.
    dim: bool,
    /// Address it sends to.
    destination: Option<&'a str>,
    /// Short marks at the right, in monospace, right to left.
    marks: &'a [&'a str],
    /// Muted text at the right.
    text: &'a str,
    /// Its accessible name.
    spoken: &'a str,
}

/// The button that opens and closes the fields of a row.
fn row_head(ui: &mut egui::Ui, id: egui::Id, open: bool, head: &Head<'_>) -> egui::Response {
    let p = theme::palette(ui);
    let height = theme::control_height(ui.ctx()) + 2.0;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let resp = ui.interact(rect, id, Sense::click());
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, head.spoken));
    widgets::mark_disclosure(ui.ctx(), id, open != resp.clicked());
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    if resp.hovered() && !open {
        painter.rect_filled(rect, RADIUS_CONTROL, p.surface_3);
    }
    let y = rect.center().y;
    if let Some(number) = head.number {
        painter.text(
            pos2(rect.left() + NAME_X - space::M, y),
            Align2::RIGHT_CENTER,
            number,
            FontId::monospace(size::SMALL),
            if number <= crate::ui::prompt::metrics::DIGITS {
                p.ink_2
            } else {
                p.ink_3
            },
        );
    }
    // From the right: the chevron, where it sends, then the marks.
    let mut x = rect.right() - space::S;
    let icon = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    widgets::paint_icon(
        painter,
        icon,
        Rect::from_center_size(pos2(x - 7.0, y), vec2(14.0, 14.0)),
        p.ink_3,
    );
    x -= 14.0 + space::S;
    let name_x = head.number.map_or(space::M, |_| NAME_X);
    let left = rect.left() + name_x;
    let mut mark = |galley: std::sync::Arc<egui::Galley>, must: bool| {
        let from = x - galley.size().x;
        // The name keeps at least a third of the row.
        if !must && from < left + (rect.width() - name_x) / 3.0 {
            return;
        }
        painter.galley(
            pos2(from, y - galley.size().y / 2.0).round(),
            galley,
            p.ink_3,
        );
        x = from - space::M;
    };
    if let Some(label) = head.destination {
        let width = (rect.width() - name_x) * 0.5;
        mark(
            crate::ui::prompt::destination_galley(ui, label, p.ink_2, width),
            true,
        );
    }
    let marks = head
        .marks
        .iter()
        .map(|m| (*m, FontId::monospace(size::SMALL)));
    let text = (head.text, FontId::proportional(size::SMALL));
    for (label, font) in marks.chain([text]).filter(|(label, _)| !label.is_empty()) {
        mark(painter.layout_no_wrap(label.into(), font, p.ink_3), false);
    }
    let ink = if head.dim { p.ink_3 } else { p.ink };
    let font = FontId::proportional(size::BODY);
    let galley = crate::ui::prompt::elided(ui, head.name, font, ink, x - left, 1);
    painter.galley(pos2(left, y - galley.size().y / 2.0).round(), galley, ink);
    widgets::focus_ring(ui, &resp);
    resp
}

fn draw_undo(ui: &mut egui::Ui, form: &mut ActionsForm, change: &mut Option<Change>) {
    let Some(name) = form.deleted.last().map(|d| d.name.clone()) else {
        return;
    };
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        ui.add_space(NAME_X);
        let width = ui.available_width() - widgets::button_width(ui, Kind::Ghost, "Undo", None);
        ui.scope(|ui| {
            ui.set_max_width((width - space::S).max(40.0));
            ui.add(
                egui::Label::new(text::body(format!("Deleted {name}.")).color(p.ink_2))
                    .truncate()
                    .selectable(false),
            );
        });
        let undo = widgets::button(ui, Kind::Ghost, "Undo", None);
        if form.focus == Some(Focus::Undo) {
            form.focus = None;
            widgets::focus_and_reveal(ui, &undo);
        }
        if undo.clicked() {
            *change = Some(Change::Undo);
        }
    });
}

/// A button that may be disabled, in a wrapping row. The scope that
/// disables it hides its width from the layout, so the row is ended here.
fn row_button(
    ui: &mut egui::Ui,
    enabled: bool,
    kind: Kind,
    label: &str,
    icon: Option<Icon>,
) -> egui::Response {
    if widgets::button_width(ui, kind, label, icon) > ui.available_size_before_wrap().x {
        ui.end_row();
    }
    ui.add_enabled_ui(enabled, |ui| widgets::button(ui, kind, label, icon))
        .inner
}

fn draw_list_buttons(
    ui: &mut egui::Ui,
    model: &SettingsModel,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let form = &model.actions;
    let full = form.is_full();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(space::S, space::S);
        let add = row_button(ui, !full, Kind::Secondary, "Add action", Some(Icon::Plus));
        widgets::button_menu(ui, &add, |ui| {
            ui.set_min_width(200.0);
            let mut item = |ui: &mut egui::Ui, label: &str, entry: Entry| {
                if widgets::menu_item(ui, false, label) {
                    *change = Some(Change::Add(Box::new(entry)));
                }
            };
            item(
                ui,
                "Translate to a language",
                Entry {
                    does: Some(Does::Translate),
                    ..Entry::default()
                },
            );
            item(
                ui,
                "Your own instruction",
                Entry {
                    does: Some(Does::Instruction),
                    ..Entry::default()
                },
            );
            ui.separator();
            for (name, instruction) in actions::PRESETS {
                item(
                    ui,
                    name,
                    Entry {
                        name: Some(name.into()),
                        does: Some(Does::Instruction),
                        instruction: Some(instruction.into()),
                        ..Entry::default()
                    },
                );
            }
        });
        let missing = !form.list.missing_standard().is_empty();
        let restore = row_button(
            ui,
            missing && !full,
            Kind::Secondary,
            "Restore standard actions",
            None,
        );
        if restore
            .on_disabled_hover_text(if full {
                "The list is full."
            } else {
                "All eight are in the list."
            })
            .clicked()
        {
            *change = Some(Change::RestoreStandard);
        }
        let open = row_button(
            ui,
            form.baseline.exists(),
            Kind::Ghost,
            "Open actions.toml",
            None,
        );
        if open
            .on_disabled_hover_text("There is no file until you change the list and save.")
            .clicked()
        {
            *outcome = Some(SettingsOutcome::OpenActionsFile);
        }
    });
    if full {
        note(
            ui,
            Tone::Neutral,
            &format!("The list is full ({} actions).", actions::MAX_ACTIONS),
        );
    }
}

/// A node only assistive technology sees.
fn announce(ui: &mut egui::Ui, message: &str) {
    let (_, resp) = ui.allocate_exact_size(vec2(0.0, 0.0), Sense::hover());
    if message.is_empty() {
        return;
    }
    resp.widget_info(|| WidgetInfo::labeled(Role::Status, true, message));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_live(egui::accesskit::Live::Polite);
    });
}

/// Left edge of the names; the numbers are right-aligned before it.
const NAME_X: f32 = 36.0;
/// Space around the content of an open row.
const CARD_PAD: i8 = space::M as i8;

fn draw_row(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    page: &Page<'_>,
    row: usize,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let open = model.actions.is_open(row);
    let reveal = open && std::mem::take(&mut model.actions.reveal);
    card(ui, open, reveal, |ui| {
        draw_row_head(ui, model, page.cfg, row, open, change);
        draw_row_notes(ui, &model.actions, page, row, open);
        if open {
            egui::Frame::new()
                .inner_margin(Margin {
                    left: CARD_PAD,
                    right: CARD_PAD,
                    top: CARD_PAD,
                    bottom: CARD_PAD,
                })
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(space::S, 10.0);
                    let before = (
                        model.actions.list.rows[row].clone(),
                        model.cfg.languages.clone(),
                    );
                    draw_fields(ui, f, model, page, row, change, outcome);
                    if before.0 != model.actions.list.rows[row] || before.1 != model.cfg.languages {
                        // The head above shows it from the next pass on.
                        ui.ctx().request_repaint();
                    }
                    // Notes and fields above come and go.
                    let id = ui.scope_id().with("buttons");
                    ui.scope_builder(UiBuilder::new().scope_id(id), |ui| {
                        draw_row_buttons(ui, model, row, change, outcome);
                    });
                });
        }
    });
}

/// The row itself: a button that opens and closes its fields.
fn draw_row_head(
    ui: &mut egui::Ui,
    model: &mut SettingsModel,
    cfg: &Config,
    row: usize,
    open: bool,
    change: &mut Option<Change>,
) {
    let form = &mut model.actions;
    let key = form.keys[row];
    let name = form.name(row, cfg);
    let entry = form.list.rows[row].ok();
    let destination = entry.and_then(|e| {
        form.list
            .destination(e, cfg)
            .ok()
            .flatten()
            .map(|d| (d.label, d.address))
    });
    let code = entry
        .and_then(|e| e.code(cfg))
        .unwrap_or_default()
        .to_string();
    let hotkey = entry
        .and_then(|e| e.usable_hotkey())
        .map(|h| h.display())
        .unwrap_or_default();
    let hotkey_shown = widgets::key_text(ui, &hotkey);

    let mut spoken = name.clone();
    if entry.is_none() {
        spoken.push_str(", not available");
    }
    if let Some((_, address)) = &destination {
        spoken.push_str(&format!(", sends to {address}"));
    }
    if !hotkey.is_empty() {
        let combo = widgets::key_spoken(&hotkey, cfg!(target_os = "macos"));
        spoken.push_str(&format!(", shortcut {combo}"));
    }
    spoken.push_str(&format!(", position {} of {}", row + 1, form.keys.len()));
    let id = model.session.field_id(("action.row", key));
    let resp = row_head(
        ui,
        id,
        open,
        &Head {
            number: Some(row + 1),
            name: &name,
            dim: entry.is_none(),
            destination: destination.as_ref().map(|(label, _)| label.as_str()),
            marks: &[&hotkey_shown, &code],
            text: "",
            spoken: &spoken,
        },
    );
    if form.focus == Some(Focus::Row(key)) {
        form.focus = None;
        widgets::focus_and_reveal(ui, &resp);
    }
    if resp.clicked() {
        *change = Some(Change::Toggle(key));
    }
    if resp.has_focus() {
        for (down, arrow) in [(false, egui::Key::ArrowUp), (true, egui::Key::ArrowDown)] {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, arrow)) {
                *change = Some(Change::Shift { row, down });
                ui.ctx().request_repaint();
            }
        }
    }
}

/// Why the action can't run or be saved, and what of it has no effect.
fn draw_row_notes(ui: &mut egui::Ui, form: &ActionsForm, page: &Page<'_>, row: usize, open: bool) {
    let mut notes: Vec<(Tone, String)> = Vec::new();
    match &form.list.rows[row] {
        Item::Broken { why, .. } => notes.push((Tone::Warn, why.clone())),
        Item::Ok(entry) => {
            if let Some(why) = entry.problem() {
                // Nothing is wrong with one that was just added.
                let new = open && entry.id.starts_with(PROVISIONAL);
                notes.push((if new { Tone::Neutral } else { Tone::Warn }, why));
            } else if let Err(why) = form.list.destination(entry, page.cfg) {
                // A connection set up right here says it at its own field.
                if !(open && form.sets_up_here(entry)) {
                    notes.push((Tone::Warn, format!("{why}.")));
                }
            }
            // An open row says it at the shortcut.
            if let Some(why) = page.shortcuts[row].as_ref().filter(|_| !open) {
                notes.push((Tone::Warn, why.clone()));
            }
            notes.extend(entry.notes().into_iter().map(|n| (Tone::Neutral, n)));
        }
    }
    if notes.is_empty() {
        return;
    }
    note_frame(ui, NAME_X, open, |ui| {
        for (tone, message) in notes {
            note(ui, tone, &message);
        }
    });
}

fn draw_row_buttons(
    ui: &mut egui::Ui,
    model: &SettingsModel,
    row: usize,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let form = &model.actions;
    let rows = form.keys.len();
    let usable = form.list.rows[row].ok().is_some();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(space::S, space::S);
        let button = |ui: &mut egui::Ui, enabled: bool, kind: Kind, label: &str| {
            row_button(ui, enabled, kind, label, None)
        };
        if usable {
            if button(ui, !form.is_full(), Kind::Secondary, "Duplicate").clicked() {
                *change = Some(Change::Duplicate(row));
            }
        } else if button(ui, true, Kind::Secondary, "Open actions.toml").clicked() {
            *outcome = Some(SettingsOutcome::OpenActionsFile);
        }
        if button(ui, row > 0, Kind::Secondary, "Move up").clicked() {
            *change = Some(Change::Shift { row, down: false });
        }
        if button(ui, row + 1 < rows, Kind::Secondary, "Move down").clicked() {
            *change = Some(Change::Shift { row, down: true });
        }
        if button(ui, rows > 1, Kind::DangerGhost, "Delete").clicked() {
            *change = Some(Change::Delete(row));
        }
    });
    if rows == 1 {
        note(ui, Tone::Neutral, "The list needs at least one action.");
    }
}

/// A one-line field for text that may be left out.
fn optional_text(
    ui: &mut egui::Ui,
    value: &mut Option<String>,
    id: egui::Id,
    hint: &str,
    mono: bool,
    width: f32,
) -> egui::Response {
    let mut shown = value.clone().unwrap_or_default();
    let mut edit = TextEdit::singleline(&mut shown)
        .id(id)
        .desired_width(field_width(ui, width))
        .hint_text(hint);
    if mono {
        edit = edit.font(egui::TextStyle::Monospace);
    }
    let resp = ui.add(edit);
    if resp.changed() {
        *value = (!shown.is_empty()).then_some(shown);
    }
    resp
}

const CODE_WIDTH: f32 = 84.0;
const LANGUAGE_HELP: &str = "You can add a style, such as \"German, informal\".";
const CODE_HELP: &str = "Used for the glossary and history.";

fn draw_fields(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    page: &Page<'_>,
    row: usize,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let cfg = page.cfg;
    let session = model.session;
    let form = &mut model.actions;
    let key = form.keys[row];
    let id = |field: &str| session.field_id(("action", key, field));
    let Item::Ok(entry) = &mut form.list.rows[row] else {
        return;
    };
    // Set by the first field a new action needs filled in.
    let mut first: Option<egui::Response> = None;
    let mut focus = |resp: egui::Response| {
        first.get_or_insert(resp);
    };

    let slot = entry.slot();
    let kind = entry.kind();
    let language = match slot {
        Some(1) => Some(&mut model.cfg.languages.slot_1),
        Some(2) => Some(&mut model.cfg.languages.slot_2),
        Some(3) => Some(&mut model.cfg.languages.slot_3),
        Some(4) => Some(&mut model.cfg.languages.slot_4),
        Some(5) => Some(&mut model.cfg.languages.slot_5),
        _ => None,
    };
    if let Some(language) = language {
        focus(f.row(ui, "Language", Some(LANGUAGE_HELP), |ui| {
            ui.add(
                TextEdit::singleline(&mut language.label)
                    .id(id("language"))
                    .desired_width(field_width(ui, FIELD_MAX)),
            )
        }));
        f.row(ui, "Code", Some(CODE_HELP), |ui| {
            ui.add(
                TextEdit::singleline(&mut language.code)
                    .id(id("code"))
                    .font(egui::TextStyle::Monospace)
                    .desired_width(CODE_WIDTH),
            )
        });
    } else {
        // What it is called without a name of its own.
        let default_name = match (kind, slot) {
            (Does::Instruction, _) => None,
            (Does::Translate, _) => entry.language.clone().filter(|l| !l.trim().is_empty()),
            _ => Some(
                Entry {
                    name: None,
                    ..entry.clone()
                }
                .display_name(cfg),
            ),
        };
        let help = match (kind, &default_name) {
            (Does::Translate, _) => Some("Leave empty to use the language.".to_string()),
            (_, Some(name)) => Some(format!("Leave empty for \"{name}\".")),
            _ => None,
        };
        let name = f.row(ui, "Name", help.as_deref(), |ui| {
            optional_text(
                ui,
                &mut entry.name,
                id("name"),
                default_name.as_deref().unwrap_or_default(),
                false,
                FIELD_MAX,
            )
        });
        if kind != Does::Translate {
            focus(name);
        }
        if kind == Does::Translate {
            focus(f.row(ui, "Language", Some(LANGUAGE_HELP), |ui| {
                optional_text(
                    ui,
                    &mut entry.language,
                    id("language"),
                    "",
                    false,
                    FIELD_MAX,
                )
            }));
            f.row(ui, "Code", Some(CODE_HELP), |ui| {
                optional_text(ui, &mut entry.code, id("code"), "de", true, CODE_WIDTH)
            });
        }
    }

    if kind == Does::Instruction {
        let instruction = entry.instruction.clone().unwrap_or_default();
        let help = match instruction.chars().count() {
            0 => "Written like a request: \"Summarize the text in three sentences.\"".to_string(),
            _ => match actions::instruction_tokens(&instruction) {
                1 => "Adds about 1 token to every request.".to_string(),
                n => format!("Adds about {n} tokens to every request."),
            },
        };
        f.row(ui, "Instruction", Some(&help), |ui| {
            let mut shown = instruction;
            let resp = ui.add(
                TextEdit::multiline(&mut shown)
                    .id(id("instruction"))
                    .desired_width(field_width(ui, f32::INFINITY))
                    .desired_rows(3),
            );
            if resp.changed() {
                entry.instruction = (!shown.is_empty()).then_some(shown);
            }
            resp
        });
    }
    if form.focus == Some(Focus::Fields) {
        form.focus = None;
        if let Some(resp) = first {
            widgets::focus_and_reveal(ui, &resp);
        }
    }
    connections::draw_send_to(ui, f, model, cfg, row, change, outcome);
    let Item::Ok(entry) = &mut model.actions.list.rows[row] else {
        return;
    };
    if matches!(kind, Does::Instruction | Does::Ask) {
        let mut on = entry.uses_glossary();
        let resp = f.check(
            ui,
            "Glossary",
            &mut on,
            "Use glossary terms",
            Some("Adds matching terms to the request. The model is told to use them."),
        );
        if resp.changed() {
            entry.set_glossary(on);
        }
    }
    shortcut::draw(ui, f, model, page, row);
    let Item::Ok(entry) = &mut model.actions.list.rows[row] else {
        return;
    };
    draw_result(ui, f, entry);

    // The template is shared by every action of its kind, so it has its
    // own window.
    let template = match kind {
        Does::Translate => TemplateKind::Translate,
        Does::FixGrammar => TemplateKind::FixGrammar,
        Does::Rewrite => TemplateKind::Rewrite,
        Does::Instruction | Does::Ask => TemplateKind::Custom,
    };
    f.row_plain(ui, "", None, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            let p = theme::palette(ui);
            let uses = format!("Uses the \"{}\" base prompt.", template.label());
            ui.add(egui::Label::new(text::small(uses).color(p.ink_3)).selectable(false));
            let link = ui.add(egui::Link::new(
                text::small("Edit base prompts…").color(p.accent_text),
            ));
            widgets::focus_ring(ui, &link);
            if link.clicked() {
                if let Some(leave) = request_leave(model, SettingsOutcome::EditTemplates(template))
                {
                    *outcome = Some(leave);
                }
            }
            link
        })
        .inner
    });
}

/// Where the result goes.
fn draw_result(ui: &mut egui::Ui, f: Form, entry: &mut Entry) {
    let p = theme::palette(ui);
    let no_replace = if !entry.can_replace() {
        Some("Needs a saved instruction")
    } else if entry.usable_hotkey().is_none() {
        Some("Needs a shortcut")
    } else {
        None
    };
    let help = match entry.result() {
        Output::Copy => "Copies the result to the clipboard.",
        Output::Review => "Shows the result first. Good for checking a new action.",
        Output::Replace => {
            "Replaces the selection when you use the shortcut. From the picker, the result is copied."
        }
    };
    f.row_plain(ui, "Result", Some(help), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (output, label) in [
                (Output::Copy, "Copy"),
                (Output::Review, "Open in Review"),
                (Output::Replace, "Replace the selection"),
            ] {
                let missing = no_replace.filter(|_| output == Output::Replace);
                ui.horizontal(|ui| {
                    ui.set_min_height(theme::control_height(ui.ctx()) - 4.0);
                    let radio = egui::RadioButton::new(entry.result() == output, label);
                    let resp = ui.add_enabled(missing.is_none(), radio);
                    widgets::focus_ring(ui, &resp);
                    if resp.clicked() {
                        entry.output = output;
                    }
                    if let Some(missing) = missing {
                        ui.add(
                            egui::Label::new(text::small(missing).color(p.ink_3)).selectable(false),
                        );
                    }
                });
            }
        })
        .response
    });
}
