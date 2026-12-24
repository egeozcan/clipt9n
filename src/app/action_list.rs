//! The list of actions as the app holds it: when the file is read again,
//! and what the picker is given.

use std::path::PathBuf;

use crate::actions::{self, Actions};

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
