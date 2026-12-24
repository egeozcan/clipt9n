//! The list of actions as the app holds it: when the file is read again,
//! and what the picker is given.

use std::path::PathBuf;

use super::atomic;
use crate::actions::{self, Actions, Problem};
use crate::error::TranslateError;
use crate::platform::Platform;
use crate::ui::conflict::{ConflictAction, FileConflict};
use crate::ui::settings::{ActionsForm, SettingsModel};

impl super::ClipApp {
    /// Where actions.toml is: next to config.toml.
    fn actions_dir(&self) -> PathBuf {
        self.cfg_path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_default()
    }

    /// Notice a hand edit. Called while no window is open, so rows never
    /// change under an open picker.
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
        let mut form = ActionsForm::new(Actions::load(&self.actions_dir(), cfg));
        form.backup_note = std::fs::read(self.actions_path())
            .ok()
            .and_then(|bytes| atomic::planned_backup(&self.actions_path(), &bytes))
            .and_then(|copy| copy.file_name().map(|n| n.to_string_lossy().into_owned()))
            .map(|copy| crate::ui::settings::backup_note(actions::FILE, &copy));
        form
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
        if let Some((_, why)) = model.actions.first_problem(&model.cfg) {
            return Err(TranslateError::Config(why));
        }
        Ok(model.actions.candidate(&model.cfg))
    }

    /// The saved list is the one in use from now on.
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
                    model.actions.confirm_overwrite(disk);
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
        match list.save(&self.actions_dir(), &model.actions.baseline) {
            Ok(_) => {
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
    }

    /// Number of the row that was used last. `last_action` is missing after
    /// an older version ran, and may name an action that was deleted.
    fn last_row(&self) -> Option<u8> {
        let row_of = |id: &str| {
            self.prompt_model
                .actions
                .iter()
                .position(|row| row.id == id)
                .and_then(|i| u8::try_from(i + 1).ok())
        };
        let last_slot = || {
            let i = usize::from(self.state.last_slot?).checked_sub(1)?;
            row_of(actions::STANDARD_IDS.get(i)?)
        };
        self.state
            .last_action
            .as_deref()
            .and_then(row_of)
            .or_else(last_slot)
    }
}
