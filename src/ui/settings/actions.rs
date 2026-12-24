//! Settings › Actions: the list the picker shows, in its order, with the
//! fields of the one row that is open.
//!
//! The form edits a copy of the list. A new action has a provisional id,
//! which no name can produce; Save gives it one made from its name
//! ([`ActionsForm::candidate`]).

use egui::{
    pos2, vec2, Align2, FontId, Margin, Rect, Role, Sense, Stroke, TextEdit, UiBuilder, WidgetInfo,
};

use super::{field_width, note, Form, SettingsModel, SettingsOutcome, FIELD_MAX};
use crate::actions::{self, Actions, Does, Entry, Item, Loaded, Output, Problem};
use crate::app::atomic::FileBaseline;
use crate::config::Config;
use crate::ui::conflict::FileConflict;
use crate::ui::theme::{self, size, space, text, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// First character of a provisional id.
const PROVISIONAL: char = '+';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Focus {
    Row(u64),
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
    /// Identity of each row while the form is open: focus, the open row
    /// and the undo history of its fields follow it when it moves.
    keys: Vec<u64>,
    next_key: u64,
    open: Option<u64>,
    /// Newest last; Undo works through all of them.
    deleted: Vec<Deleted>,
    focus: Option<Focus>,
    /// Scroll the row that was just opened into view, fields included.
    reveal: bool,
    /// Said by screen readers when it changes.
    announcement: String,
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
        let conflict = loaded
            .problem
            .as_ref()
            .and_then(|problem| problem.file_conflict(loaded.baseline));
        Self {
            original: loaded.actions.clone(),
            list: loaded.actions,
            baseline: loaded.baseline,
            overwrite: false,
            problem: loaded.problem,
            conflict,
            backup_note: None,
            keys: (0..rows).collect(),
            next_key: rows,
            open: None,
            deleted: Vec::new(),
            focus: None,
            reveal: false,
            announcement: String::new(),
        }
    }

    /// The list as if it had been edited to `list`.
    #[cfg(test)]
    pub(crate) fn set_list(&mut self, list: Actions) {
        self.keys = (0..list.rows.len() as u64).collect();
        self.next_key = self.keys.len() as u64;
        self.list = list;
    }

    pub fn list(&self) -> &Actions {
        &self.list
    }

    pub fn dirty(&self) -> bool {
        self.overwrite || self.list != self.original
    }

    /// The user chose to replace `disk`, whatever is in it: from now on
    /// Save writes the list over that version.
    pub fn confirm_overwrite(&mut self, disk: FileBaseline) {
        self.baseline = disk;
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

    /// The first action that isn't complete: its row, and what to say.
    /// Rows that were broken in the file are kept as they are and don't
    /// count.
    pub fn first_problem(&self, cfg: &Config) -> Option<(usize, String)> {
        self.list.rows.iter().enumerate().find_map(|(i, row)| {
            let entry = row.ok()?;
            let why = entry.problem()?;
            Some((i, format!("{}: {why}", entry.display_name(cfg))))
        })
    }

    /// Open `row` and put the keyboard on it.
    pub fn open_row(&mut self, row: usize) {
        self.open = self.keys.get(row).copied();
        self.focus = self.open.map(Focus::Row);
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

    fn undo(&mut self) {
        let Some(deleted) = self.deleted.pop() else {
            return;
        };
        let at = deleted.at.min(self.list.rows.len());
        self.list.rows.insert(at, deleted.item);
        self.keys.insert(at, deleted.key);
        self.announcement = format!(
            "{}, position {} of {}",
            deleted.name,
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

/// What a click on the page changes, once its rows are drawn.
enum Change {
    Toggle(u64),
    Shift { row: usize, down: bool },
    Duplicate(usize),
    Delete(usize),
    Undo,
    Add(Box<Entry>),
    RestoreStandard,
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    outcome: &mut Option<SettingsOutcome>,
) {
    let mut change = None;
    let cfg = &model.config_as_saved();
    draw_problem(ui, model, outcome);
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
                draw_row(ui, f, model, cfg, row, &mut change, outcome);
            });
        }
        if undo_at.is_some_and(|at| at >= model.actions.keys.len()) {
            draw_undo(ui, &mut model.actions, &mut change);
        }
    });
    ui.add_space(space::XS);
    draw_list_buttons(ui, model, &mut change, outcome);
    announce(ui, &model.actions.announcement);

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
        Some(Change::Undo) => form.undo(),
        Some(Change::Add(entry)) => form.add(*entry),
        Some(Change::RestoreStandard) => form.restore_standard(),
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
        egui::Popup::menu(&add).show(|ui| {
            ui.set_min_width(200.0);
            let mut item = |ui: &mut egui::Ui, label: &str, entry: Entry| {
                let resp = ui.selectable_label(false, label);
                widgets::focus_ring(ui, &resp);
                if resp.clicked() {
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
    cfg: &Config,
    row: usize,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let p = theme::palette(ui);
    let open = model.actions.is_open(row);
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
        draw_row_head(ui, model, cfg, row, open, change);
        draw_row_notes(ui, &model.actions.list, cfg, row, open);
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
                    draw_fields(ui, f, model, cfg, row);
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
    // A row that follows an open one needs air, or the card looks cut.
    if open {
        if std::mem::take(&mut model.actions.reveal) {
            let card = card.response.rect.expand(widgets::FOCUS_RING_OUTSET);
            // Of a card that doesn't fit, the top.
            let align = (card.height() > ui.clip_rect().height()).then_some(egui::Align::TOP);
            ui.scroll_to_rect(card, align);
        }
        ui.add_space(space::XS);
    }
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
    let p = theme::palette(ui);
    let form = &mut model.actions;
    let key = form.keys[row];
    let height = theme::control_height(ui.ctx()) + 2.0;
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
    let id = model.session.field_id(("action.row", key));
    let resp = ui.interact(rect, id, Sense::click());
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
        .and_then(|e| e.hotkey.as_ref())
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
    let enabled = ui.is_enabled();
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &spoken));
    widgets::mark_disclosure(ui.ctx(), id, open != resp.clicked());

    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    if resp.hovered() && !open {
        painter.rect_filled(rect, RADIUS_CONTROL, p.surface_3);
    }
    let y = rect.center().y;
    painter.text(
        pos2(rect.left() + NAME_X - space::M, y),
        Align2::RIGHT_CENTER,
        row + 1,
        FontId::monospace(size::SMALL),
        if row < crate::ui::prompt::metrics::DIGITS {
            p.ink_2
        } else {
            p.ink_3
        },
    );
    // From the right: the chevron, the shortcut, where it sends, the code.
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
    let left = rect.left() + NAME_X;
    let mut mark = |galley: std::sync::Arc<egui::Galley>, must: bool| {
        let from = x - galley.size().x;
        // The name keeps at least a third of the row.
        if !must && from < left + (rect.width() - NAME_X) / 3.0 {
            return;
        }
        painter.galley(
            pos2(from, y - galley.size().y / 2.0).round(),
            galley,
            p.ink_3,
        );
        x = from - space::M;
    };
    if let Some((label, _)) = &destination {
        let width = (rect.width() - NAME_X) * 0.5;
        mark(
            crate::ui::prompt::destination_galley(ui, label, p.ink_2, width),
            true,
        );
    }
    for label in [&hotkey_shown, &code] {
        if !label.is_empty() {
            mark(
                painter.layout_no_wrap(label.clone(), FontId::monospace(size::SMALL), p.ink_3),
                false,
            );
        }
    }
    let ink = if entry.is_some() { p.ink } else { p.ink_3 };
    let galley = crate::ui::prompt::elided(
        ui,
        &name,
        FontId::proportional(size::BODY),
        ink,
        x - left,
        1,
    );
    painter.galley(pos2(left, y - galley.size().y / 2.0).round(), galley, ink);
    widgets::focus_ring(ui, &resp);
}

/// Why the action can't run or be saved, and what of it has no effect.
fn draw_row_notes(ui: &mut egui::Ui, list: &Actions, cfg: &Config, row: usize, open: bool) {
    let mut notes: Vec<(Tone, String)> = Vec::new();
    match &list.rows[row] {
        Item::Broken { why, .. } => notes.push((Tone::Warn, why.clone())),
        Item::Ok(entry) => {
            if let Some(why) = entry.problem() {
                notes.push((Tone::Warn, why));
            } else if let Err(why) = list.destination(entry, cfg) {
                notes.push((Tone::Warn, format!("{why}.")));
            }
            notes.extend(entry.notes().into_iter().map(|n| (Tone::Neutral, n)));
        }
    }
    if notes.is_empty() {
        return;
    }
    egui::Frame::new()
        .inner_margin(Margin {
            left: NAME_X as i8,
            right: space::S as i8,
            // Below the focus ring of the row.
            top: if open { space::S } else { space::XS } as i8,
            bottom: space::S as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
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

fn draw_fields(ui: &mut egui::Ui, f: Form, model: &mut SettingsModel, cfg: &Config, row: usize) {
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
    draw_result(ui, f, entry);

    if form.focus == Some(Focus::Fields) {
        form.focus = None;
        if let Some(resp) = first {
            widgets::focus_and_reveal(ui, &resp);
        }
    }
}

/// Where the result goes.
fn draw_result(ui: &mut egui::Ui, f: Form, entry: &mut Entry) {
    let p = theme::palette(ui);
    let has_shortcut = entry.usable_hotkey().is_some();
    let help = match entry.output {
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
                let enabled = output != Output::Replace || has_shortcut;
                ui.horizontal(|ui| {
                    ui.set_min_height(theme::control_height(ui.ctx()) - 4.0);
                    let radio = egui::RadioButton::new(entry.output == output, label);
                    let resp = ui.add_enabled(enabled, radio);
                    widgets::focus_ring(ui, &resp);
                    if resp.clicked() {
                        entry.output = output;
                    }
                    if !enabled {
                        ui.add(
                            egui::Label::new(text::small("Needs a shortcut").color(p.ink_3))
                                .selectable(false),
                        );
                    }
                });
            }
        })
        .response
    });
}
