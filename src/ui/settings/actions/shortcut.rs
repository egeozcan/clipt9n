//! The shortcuts of actions.toml: the fields of an action's, and what is
//! said when one can't be used.

use egui::{vec2, TextEdit};

use super::{ActionsForm, Focus, Page};
use crate::actions::{ActionHotkey, Does, Entry, Output, SCREEN_NAME};
use crate::config::{Config, Modifier, NativeCombo};
use crate::hotkeys::{self, Refusal, Runs, Taken, Wanted};
use crate::ui::settings::{modifier_label, note, option_checkbox, Form, SettingsModel};
use crate::ui::theme::space;
use crate::ui::widgets::{self, Tone};

impl ActionsForm {
    /// Put the keyboard on the shortcut of `runs`: Save worked, but the
    /// system refused the keys.
    pub fn open_refused(&mut self, runs: &Runs) {
        let Runs::Action(id) = runs else {
            self.focus = Some(Focus::Screen);
            self.just_saved = true;
            return;
        };
        let Some(row) = self
            .list
            .rows
            .iter()
            .position(|row| row.ok().is_some_and(|entry| entry.id == *id))
        else {
            return;
        };
        let key = self.keys[row];
        self.open = Some(key);
        self.focus = Some(Focus::Shortcut(key));
        self.reveal = false;
        self.just_saved = true;
    }

    /// The first shortcut that has to change before Save, and its action.
    /// One that was invalid in the file already doesn't count.
    pub(super) fn invalid_shortcut(&self, cfg: &Config) -> Option<(u64, String)> {
        let mut entries = self.list.rows.iter().zip(&self.keys);
        entries.find_map(|(row, key)| {
            let entry = row.ok()?;
            let why = entry.hotkey.as_ref()?.problem()?;
            let before = self.original.entry(&entry.id);
            (before.and_then(|b| b.hotkey.as_ref()) != entry.hotkey.as_ref())
                .then(|| (*key, format!("{}: {why}", entry.display_name(cfg))))
        })
    }

    /// The same for the one on the Hotkeys page.
    pub(super) fn invalid_screen_shortcut(&self) -> Option<String> {
        let hotkey = self.list.screen_hotkey()?;
        let why = hotkey.problem()?;
        (self.original.screen_hotkey() != Some(hotkey)).then(|| format!("{SCREEN_NAME}: {why}"))
    }

    /// Two shortcuts with the same keys: what is said, and the row of the
    /// one that has to give way, if it is that of an action.
    pub(super) fn shortcut_conflict(&self, cfg: &Config) -> Option<(Option<u64>, String)> {
        let taken = Taken {
            live: Vec::new(),
            saved: cfg.hotkey.bindings(),
        };
        hotkeys::wanted(&self.list, cfg, &taken)
            .into_iter()
            .find_map(|w| {
                let why = w.message(w.refusal.as_ref()?);
                Some((w.row.map(|row| self.keys[row]), why))
            })
    }

    /// Per row, why its shortcut does nothing.
    pub(super) fn shortcut_notes(&self, cfg: &Config, taken: &Taken) -> Vec<Option<String>> {
        let mut notes: Vec<Option<String>> = self
            .list
            .rows
            .iter()
            .map(|row| row.ok()?.hotkey.as_ref()?.problem())
            .collect();
        for wanted in hotkeys::wanted(&self.list, cfg, taken) {
            if let (Some(row), Some(why)) = (wanted.row, self.why_refused(&wanted)) {
                notes[row] = Some(why);
            }
        }
        notes
    }

    /// Why the shortcut on the card of `[screen]` does nothing.
    pub(in crate::ui::settings) fn screen_note(
        &self,
        cfg: &Config,
        taken: &Taken,
    ) -> Option<String> {
        let mut wanted = hotkeys::wanted(&self.list, cfg, taken).into_iter();
        let on = wanted.find(|w| w.row.is_none());
        self.list
            .screen_problem()
            .or_else(|| self.why_refused(&on?))
    }

    fn why_refused(&self, wanted: &Wanted) -> Option<String> {
        let native = wanted.binding.native.as_ref();
        let by_system = native.is_some_and(|combo| self.refused.contains(combo));
        let refusal = match &wanted.refusal {
            None if by_system => &Refusal::System,
            Some(Refusal::FreeAfterRestart) if self.no_shortcuts => return None,
            refusal => refusal.as_ref()?,
        };
        let why = wanted.message(refusal);
        let saved = *refusal == Refusal::System && self.just_saved && !self.list_changed();
        Some(if saved { format!("Saved. {why}") } else { why })
    }

    /// The card of `[screen]`: whether it is on, and its keys.
    pub(in crate::ui::settings) fn screen_shortcut(&self) -> (bool, ActionHotkey) {
        let on = self.list.screen_hotkey();
        (on.is_some(), on.unwrap_or(&self.screen_keys).clone())
    }

    /// Take over what was changed on the card.
    pub(in crate::ui::settings) fn set_screen_shortcut(
        &mut self,
        enabled: bool,
        mut keys: ActionHotkey,
    ) {
        let (was_enabled, before) = self.screen_shortcut();
        if keys.key != before.key {
            keys.key = letter(&before.key, &keys.key);
        }
        // Otherwise one that can't be read would be gone without an edit.
        if (enabled, &keys) != (was_enabled, &before) {
            self.screen_keys = keys.clone();
            self.list.set_screen_hotkey(enabled.then_some(keys));
        }
    }

    /// Whether the keyboard goes to the card now.
    pub(in crate::ui::settings) fn take_screen_focus(&mut self) -> bool {
        self.focus.take_if(|at| *at == Focus::Screen).is_some()
    }
}

/// What the shortcut does, or what to do where there are none.
fn help(form: &ActionsForm, cfg: &Config, row: usize) -> Option<String> {
    let entry = form.list.rows[row].ok()?;
    if form.no_shortcuts {
        let list = form.candidate(cfg);
        let id = &list.rows[row].ok()?.id;
        return Some(format!(
            "Shortcuts don't work in Wayland sessions. Add one in your desktop's keyboard \
             settings instead. It uses the text you copied, not the selection. Command: \
             clipt9n --action {id}"
        ));
    }
    if entry.hotkey.is_none() {
        return Some("Runs this action on the selected text, without the picker.".into());
    }
    if entry.kind() == Does::Ask {
        return Some("Opens the instruction window with the selected text.".into());
    }
    let origin = match form.list.destination(entry, cfg).ok()? {
        Some(destination) => destination.label,
        None => crate::ui::prompt::destination(cfg).origin,
    };
    Some(format!("Sends the selected text to {origin} right away."))
}

/// AltGr is Ctrl+Alt on Windows, so such a shortcut takes characters away.
fn altgr_note(windows: bool, combo: &NativeCombo) -> Option<&'static str> {
    (windows && combo.ctrl && combo.alt).then_some(
        "Ctrl+Alt is also AltGr, with or without Shift. On some keyboards it writes characters \
         such as €, Ł or Ś. Choose a letter you don't type that way.",
    )
}

/// What the user has to know about the keys, wherever they are chosen.
pub(in crate::ui::settings) fn draw_altgr_note(ui: &mut egui::Ui, hotkey: Option<&ActionHotkey>) {
    let combo = hotkey.and_then(ActionHotkey::native);
    if let Some(why) = combo.and_then(|c| altgr_note(cfg!(target_os = "windows"), &c)) {
        note(ui, Tone::Neutral, why);
    }
}

/// The letter field after an edit: it holds one, and a new one replaces it.
fn letter(before: &str, now: &str) -> String {
    let new = now.chars().find(|c| !before.contains(*c));
    new.or(now.chars().last())
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_default()
}

fn set(entry: &mut Entry, hotkey: Option<ActionHotkey>, announcement: &mut String) {
    let removed = hotkey.is_none();
    entry.set_hotkey(hotkey);
    // Only a shortcut leaves the focus where the selection is.
    if removed && entry.output == Output::Replace {
        entry.output = Output::Copy;
        *announcement = "Result is now Copy".into();
    }
}

pub(super) fn draw(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    page: &Page<'_>,
    row: usize,
) {
    let session = model.session;
    let form = &mut model.actions;
    let help = help(form, page.cfg, row);
    let key = form.keys[row];
    let ActionsForm {
        list,
        focus,
        announcement,
        ..
    } = form;
    let Some(entry) = list.rows[row].ok_mut() else {
        return;
    };
    let mut focused = false;
    let mut take_focus = |at: Focus, resp: &egui::Response| {
        let here = *focus == Some(at);
        if here {
            *focus = None;
            resp.request_focus();
        }
        here
    };
    let mut chosen = None;
    f.row_plain(ui, "Shortcut", help.as_deref(), |ui| {
        let resp = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::M, space::S);
                let now = entry.hotkey.as_ref().map(|h| h.modifier.clone());
                let shown = now.as_deref().map_or("None", modifier_label);
                let id = session.field_id(("action", key, "shortcut"));
                let combo = egui::ComboBox::from_id_salt(id)
                    .selected_text(shown)
                    .width(84.0);
                let resp = widgets::combo_box(ui, combo, |ui| {
                    if widgets::menu_item(ui, now.is_none(), "None") {
                        chosen = Some(None);
                    }
                    for m in Modifier::choices() {
                        let selected =
                            now.as_deref().map(modifier_label) == Some(modifier_label(m));
                        if widgets::menu_item(ui, selected, modifier_label(m)) && !selected {
                            chosen = Some(Some(*m));
                        }
                    }
                });
                focused |= take_focus(Focus::Shortcut(key), &resp);
                if let Some(hotkey) = &mut entry.hotkey {
                    option_checkbox(ui, &hotkey.modifier, &mut hotkey.option);
                    widgets::checkbox(ui, &mut hotkey.shift, "Shift");
                    let mut shown = hotkey.key.clone();
                    let field = ui
                        .add(
                            TextEdit::singleline(&mut shown)
                                .id(session.field_id(("action", key, "letter")))
                                .font(egui::TextStyle::Monospace)
                                .align(egui::Align2::CENTER_CENTER)
                                .desired_width(36.0)
                                .hint_text("A–Z"),
                        )
                        .accessible_name("Shortcut letter");
                    if field.changed() {
                        hotkey.key = letter(&hotkey.key, &shown);
                    }
                    widgets::focus_ring(ui, &field);
                    focused |= take_focus(Focus::Letter(key), &field);
                }
                resp
            })
            .inner;
        if let Some(why) = &page.shortcuts[row] {
            note(ui, Tone::Warn, why);
        }
        draw_altgr_note(ui, entry.usable_hotkey());
        if focused {
            // With what is said below it.
            ui.scroll_to_rect(ui.min_rect().expand(widgets::FOCUS_RING_OUTSET), None);
        }
        resp
    });
    match chosen {
        None => {}
        Some(None) => set(entry, None, announcement),
        Some(Some(modifier)) => {
            let new = entry.hotkey.is_none();
            let hotkey = ActionHotkey {
                modifier: modifier.into(),
                ..entry.hotkey.clone().unwrap_or(ActionHotkey {
                    modifier: String::new(),
                    option: true,
                    shift: true,
                    key: String::new(),
                })
            };
            set(entry, Some(hotkey), announcement);
            if new {
                *focus = Some(Focus::Letter(key));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letter_field_holds_one_letter() {
        for (before, now, letter_now) in [
            ("", "k", "K"),
            ("K", "Kl", "L"),
            ("K", "lK", "L"),
            ("K", "KK", "K"),
            ("K", "", ""),
            ("K", "K5", "5"),
        ] {
            assert_eq!(letter(before, now), letter_now, "{before} -> {now}");
        }
    }

    #[test]
    fn the_altgr_note_is_for_windows_and_its_keys() {
        let combo = |modifier: &str, option| {
            let hotkey = ActionHotkey {
                modifier: modifier.into(),
                option,
                shift: true,
                key: "S".into(),
            };
            hotkey.native().unwrap()
        };
        assert!(altgr_note(true, &combo("ctrl", true)).is_some());
        assert!(altgr_note(true, &combo("ctrl", false)).is_none());
        assert!(altgr_note(true, &combo("alt", true)).is_none());
        assert!(altgr_note(false, &combo("ctrl", true)).is_none());
    }
}
