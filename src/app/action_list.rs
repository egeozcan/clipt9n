//! The list of actions as the app holds it: when the file is read again,
//! and what the picker is given.

use std::path::PathBuf;

use super::atomic;
use crate::actions::{self, Actions, Item, Problem};
use crate::config_commit::ActionKeys;
use crate::error::TranslateError;
use crate::platform::Platform;
use crate::ui::conflict::{ConflictAction, FileConflict};
use crate::ui::settings::{ActionsForm, SettingsModel};

/// `error`, and what went wrong when taking back what was already done.
pub(super) fn with_undo(
    error: TranslateError,
    undone: Result<(), TranslateError>,
) -> TranslateError {
    match undone {
        Ok(()) => error,
        Err(undo) => {
            // "nothing was saved: …" isn't true any more.
            let error = error
                .to_string()
                .replace("nothing was saved", "saving failed");
            TranslateError::Config(format!(
                "{error}; putting back what was already saved failed too ({undo})"
            ))
        }
    }
}

/// What the part of a save that is about actions changed.
pub(super) struct SavedActions {
    deleted: ActionKeys,
    files: Vec<actions::SavedOver>,
    stored: ActionKeys,
}

impl SavedActions {
    /// Take everything back, the last change first. It stops at the first
    /// step that fails: a key only goes back to the address it was for.
    pub(super) fn undo(self) -> Result<(), TranslateError> {
        self.stored.undo()?;
        for file in self.files.into_iter().rev() {
            file.undo()?;
        }
        self.deleted.undo()
    }
}

impl super::ClipApp {
    /// Where actions.toml is: next to config.toml.
    fn actions_dir(&self) -> PathBuf {
        self.cfg_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_default()
    }

    /// Another program gave the connection of `run` another address while
    /// the picker was open, and maybe another key. Shows the list as it is
    /// now and says so. Any other edit waits for the next picker: digits
    /// keep their meaning while one is open.
    pub(super) fn moved_under_picker(&mut self, run: &actions::Prepared) -> bool {
        if actions::stamp(&self.actions_dir()) == self.actions_stamp
            || super::providers::still_set_up(&run.cfg, &self.cfg_path).is_ok()
        {
            return false;
        }
        tracing::info!("a connection was changed while the picker was open");
        self.reload_actions();
        self.pending_preview = false;
        self.picker_search = Default::default();
        self.picker_focus = None;
        self.initial_focus_pending = true;
        self.fill_picker_rows();
        self.prompt_model.notice =
            Some("The connection of this action was just changed. Choose again.".into());
        true
    }

    /// Notice a hand edit. Not called while the picker is open, so its rows
    /// don't change.
    pub(super) fn refresh_actions(&mut self) {
        if actions::stamp(&self.actions_dir()) != self.actions_stamp {
            self.reload_actions();
        }
    }

    pub(super) fn reload_actions(&mut self) {
        let dir = self.actions_dir();
        // Stamp first: an edit in between only means one more reload.
        self.actions_stamp = actions::stamp(&dir);
        let loaded = Actions::load(&dir, &self.cfg);
        tracing::info!(rows = loaded.actions.rows.len(), "actions loaded");
        self.actions = loaded.actions;
        self.actions_problem = loaded.problem;
        self.sync_action_hotkeys();
    }

    /// The main connection changed: which keys an action may use depends
    /// on it, and providers were built for the old one.
    pub(super) fn connections_changed(&mut self) {
        self.providers.clear();
        let dir = self.actions_dir();
        self.actions.recheck_connections(&dir, &self.cfg);
    }

    /// The file itself, behind a symlink if there is one.
    pub(super) fn actions_path(&self) -> PathBuf {
        actions::file_path(&self.actions_dir())
    }

    /// The Actions page of Settings, from the file as it is now. `cfg` is
    /// the config the same form shows.
    pub(super) fn actions_form(&self, cfg: &crate::config::Config) -> ActionsForm {
        let dir = self.actions_dir();
        let loaded = Actions::load(&dir, cfg);
        let keys_of = self.list_with_keys(&loaded, cfg);
        let mut form = ActionsForm::new(loaded);
        form.keys_of = keys_of;
        form.refused = self.action_hotkeys.refused_combos();
        form.no_shortcuts = self.action_hotkeys.unsupported();
        form.backup_note = std::fs::read(self.actions_path())
            .ok()
            .and_then(|bytes| atomic::planned_backup(&self.actions_path(), &bytes))
            .and_then(|copy| copy.file_name().map(|n| n.to_string_lossy().into_owned()))
            .map(|copy| crate::ui::settings::backup_note(actions::FILE, &copy));
        form
    }

    /// The list the stored keys were saved with: a file that is gone or
    /// can't be read doesn't say it any more.
    fn list_with_keys(&self, loaded: &actions::Loaded, cfg: &crate::config::Config) -> Actions {
        let gone = loaded.problem == Some(Problem::Gone);
        let last_good = gone.then(|| Actions::last_good(&self.actions_dir(), cfg));
        last_good
            .flatten()
            .unwrap_or_else(|| loaded.actions.clone())
    }

    /// The list as Settings would write it, if nothing speaks against it.
    pub(super) fn checked_actions(&self, model: &SettingsModel) -> Result<Actions, TranslateError> {
        let conflict = || TranslateError::FileConflict(self.actions_path().display().to_string());
        let broken = matches!(model.actions.problem, Some(Problem::Unreadable { .. }));
        if broken {
            // The list on screen isn't what is in the file.
            return Err(conflict());
        }
        let disk = atomic::current_baseline(&self.actions_path()).map_err(|e| {
            TranslateError::Config(format!("reading {}: {e}", self.actions_path().display()))
        })?;
        if !disk.same_content(&model.actions.baseline) {
            return Err(conflict());
        }
        if let Some(why) = model.actions.first_problem(&model.config_as_saved()) {
            return Err(TranslateError::Config(why));
        }
        for (connection, stored) in model.actions.edited_connections() {
            if !stored {
                continue;
            }
            crate::llm::factory::connection_key(&connection).map_err(|e| match e {
                TranslateError::MissingApiKey { .. } => TranslateError::Config(format!(
                    "{}: there is no key for {} yet. Enter one.",
                    actions::provider_name(&connection.kind),
                    actions::origin_label(&connection)
                )),
                e => e,
            })?;
        }
        Ok(model.actions.candidate(&model.cfg))
    }

    /// Delete the stored keys whose address is no longer in `list`, write
    /// the file, then store the typed keys. All or nothing; the caller
    /// takes it back if config.toml can't be written.
    ///
    /// In this order, whenever the app is killed: an address on disk may
    /// be without its key, but never has the key of another one.
    pub(super) fn save_actions(
        &self,
        model: &mut SettingsModel,
        list: &mut Actions,
    ) -> Result<SavedActions, TranslateError> {
        let dir = self.config_dir()?;
        let service = model.cfg.provider.api_key.service.clone();
        let mut saved = SavedActions {
            deleted: ActionKeys::new(dir.clone()),
            files: Vec::new(),
            stored: ActionKeys::new(dir.clone()),
        };
        let done = (|| {
            for kind in model.actions.stale_keys() {
                saved.deleted.forget(&service, &kind)?;
            }
            let mut baseline = model.actions.baseline;
            let mut write = |list: &Actions| {
                let (now, over) = list.save(&dir, &baseline)?;
                baseline = now;
                saved.files.push(over);
                Ok::<_, TranslateError>(())
            };
            if model.actions.list_changed() {
                write(list)?;
            }
            let written = list.clone();
            for (kind, key) in model.actions.typed_keys() {
                let mut connections = list.connections.iter_mut().filter_map(Item::ok_mut);
                if let Some(connection) = connections.find(|c| c.kind == kind) {
                    saved.stored.store(connection, key).map_err(|e| {
                        TranslateError::Config(format!(
                            "nothing was saved: storing the key for {} failed ({e})",
                            actions::provider_name(&kind)
                        ))
                    })?;
                }
            }
            // The keychain didn't keep the key, so it is in a file.
            if *list != written {
                write(list)?;
            }
            Ok(())
        })();
        match done {
            Ok(()) => Ok(saved),
            Err(e) => Err(with_undo(e, saved.undo())),
        }
    }

    /// The saved list and its keys are in use from now on.
    pub(super) fn publish_actions(&mut self, model: &mut SettingsModel) {
        self.providers.clear();
        self.reload_actions();
        model.actions = self.actions_form(&self.cfg);
    }

    /// The banner for a Save refused because of actions.toml.
    pub(super) fn actions_conflict_now(&self) -> FileConflict {
        let loaded = Actions::load(&self.actions_dir(), &self.cfg);
        loaded
            .problem
            .and_then(|problem| problem.file_conflict(loaded.baseline))
            .unwrap_or_else(|| FileConflict::new(loaded.baseline, actions::FILE))
    }

    pub(super) fn settle_actions_conflict(
        &mut self,
        ctx: &egui::Context,
        mut model: Box<SettingsModel>,
        action: ConflictAction,
    ) {
        match action {
            ConflictAction::Reload => model = self.reloaded_settings_model(&mut model),
            ConflictAction::Overwrite => {
                if let Some(disk) = model.actions.conflict.as_ref().map(|c| c.disk) {
                    let now = Actions::load(&self.actions_dir(), &self.cfg);
                    let replaced = self.list_with_keys(&now, &self.cfg);
                    model.actions.confirm_overwrite(disk, replaced);
                }
                return self.save_settings(ctx, model, None);
            }
            ConflictAction::OpenFile => self.open_actions_file(),
            ConflictAction::CopyMine => {
                let text = model.actions.candidate(&model.cfg).to_toml();
                let note = match text.and_then(|text| self.copy_to_clipboard(&text)) {
                    Ok(()) => "Your version was copied to the clipboard.".to_string(),
                    Err(e) => format!("Couldn't copy: {e}"),
                };
                if let Some(conflict) = model.actions.conflict.as_mut() {
                    conflict.note = Some(note);
                }
            }
        }
        self.app_state = super::AppState::Settings { model };
    }

    /// actions.toml was deleted: write the last version that worked again.
    pub(super) fn bring_back_actions(&mut self, model: &mut SettingsModel) {
        match Actions::last_good(&self.actions_dir(), &self.cfg) {
            Some(list) => self.write_actions_at_once(model, list),
            None => {
                model.err_msg = format!("{} can't be read any more.", actions::LAST_GOOD_FILE);
            }
        }
    }

    /// Write `list` over the version the form was loaded from, without
    /// saving anything else that was edited in the form.
    pub(super) fn write_actions_at_once(&mut self, model: &mut SettingsModel, list: Actions) {
        let written = (|| {
            let mut keys = ActionKeys::new(self.config_dir()?);
            let service = &model.cfg.provider.api_key.service;
            for kind in actions::stale_keys(&model.actions.keys_of, &list) {
                if let Err(e) = keys.forget(service, &kind) {
                    return Err(with_undo(e, keys.undo()));
                }
            }
            match list.save(&self.actions_dir(), &model.actions.baseline) {
                Ok(_) => Ok(()),
                Err(e) => Err(with_undo(e, keys.undo())),
            }
        })();
        match written {
            Ok(()) => {
                model.err_msg.clear();
                self.publish_actions(model);
            }
            Err(TranslateError::FileConflict(_)) => {
                model.actions.conflict = Some(self.actions_conflict_now());
            }
            Err(e) => model.err_msg = e.to_string(),
        }
    }

    pub(super) fn open_actions_file(&self) {
        if let Err(e) = crate::platform::current().open_path(&self.actions_path()) {
            tracing::warn!(error = %e, "opening actions.toml failed");
        }
    }

    /// Give the picker the list as it is now.
    pub(super) fn fill_picker_rows(&mut self) {
        self.prompt_model.actions = self.actions.rows_for_picker(&self.cfg);
        self.prompt_model.list_notice = self.actions_problem.as_ref().map(|p| p.message());
        self.prompt_model.last_slot = self.last_row();
        self.prompt_model.screen_hint &= self.actions.screen_hotkey().is_none();
        self.mark_saved_rows();
    }

    /// Number of the picker's row for action `id`.
    pub(super) fn row_of(&self, id: &str) -> Option<u8> {
        let mut rows = self.prompt_model.actions.iter();
        let at = rows.position(|row| row.id == id)?;
        u8::try_from(at + 1).ok()
    }

    /// Number of the row for what the Replace shortcut runs: the standard
    /// action `slot`, else the first standard one that is left. The shortcut
    /// always sends to the main provider, so a row that doesn't is none.
    pub(super) fn row_for_replace(&self, slot: u8) -> Option<u8> {
        let rows = &self.prompt_model.actions;
        let fits = |id: &str| {
            let row = self.row_of(id)?;
            let sends_elsewhere = rows[usize::from(row) - 1].destination.is_some();
            (!sends_elsewhere).then_some(row)
        };
        let same = usize::from(slot).checked_sub(1);
        let same = same.and_then(|i| actions::STANDARD_IDS.get(i));
        same.and_then(|id| fits(id)).or_else(|| {
            let ids = rows.iter().map(|row| row.id.as_str());
            ids.filter(|id| actions::STANDARD_IDS.contains(id))
                .find_map(fits)
        })
    }

    /// Number of the row that was used last. `last_action` is missing after
    /// an older version ran, and may name an action that was deleted.
    fn last_row(&self) -> Option<u8> {
        let last_slot = || {
            let i = usize::from(self.state.last_slot?).checked_sub(1)?;
            self.row_of(actions::STANDARD_IDS.get(i)?)
        };
        self.state
            .last_action
            .as_deref()
            .and_then(|id| self.row_of(id))
            .or_else(last_slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_taken_back_only_in_part_does_not_say_that_nothing_was_saved() {
        let error = || TranslateError::Config("nothing was saved: the key (locked)".into());
        let undo = || Err(TranslateError::Config("read-only".into()));
        assert!(with_undo(error(), Ok(()))
            .to_string()
            .contains("nothing was saved: the key (locked)"));
        for error in [error(), TranslateError::FileConflict("actions.toml".into())] {
            let both = with_undo(error, undo()).to_string();
            assert!(!both.contains("nothing was saved"), "{both}");
            assert!(both.contains("saving failed"), "{both}");
            assert!(both.contains("read-only"), "{both}");
        }
    }
}
