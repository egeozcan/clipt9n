//! Settings editor — open, update loop, and the save transaction.
//! The view (`src/ui/settings.rs`) is pure; every effect lands here.

use super::action_list::with_undo;
use super::atomic::FileBaseline;
use crate::error::TranslateError;
use crate::platform::Platform;
use crate::ui::settings::{KeyStorage, SettingsModel, SettingsOutcome};

/// One read of config.toml for an editor (`read_config_for_editor`).
pub(super) struct EditorRead {
    pub(super) cfg: crate::config::Config,
    pub(super) baseline: FileBaseline,
    pub(super) err_msg: String,
    /// config.toml doesn't parse: the recovery banner to open with.
    pub(super) broken: Option<crate::ui::conflict::FileConflict>,
    /// Saving drops comments from this file; its copy will have this name.
    pub(super) backup: Option<String>,
}

impl super::ClipApp {
    /// Open the settings window seeded from the live config. Re-entrant:
    /// if the editor is already up, this just refocuses instead of
    /// discarding whatever the user has typed.
    pub(super) fn dispatch_open_settings(&mut self, ctx: &egui::Context) {
        if matches!(self.app_state, super::AppState::Settings { .. }) {
            super::pure::reset_focus_loss_latch(&mut self.has_been_focused);
            self.set_window_visible(ctx, true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            crate::platform::current().activate_app();
            return;
        }

        // Open work (a dirty editor, the wizard, a visible Review or
        // Custom draft, a job in flight) is focused instead of replaced.
        if self.guard_open_work(ctx, "settings") {
            return;
        }

        let model = Box::new(self.build_settings_model());
        self.show_settings_model(ctx, model);
    }

    /// Bring up the settings window with `model`. Callers have already
    /// passed the open-work guard.
    pub(super) fn show_settings_model(&mut self, ctx: &egui::Context, model: Box<SettingsModel>) {
        self.app_state = super::AppState::Settings { model };
        super::pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        crate::platform::current().activate_app();
    }

    /// Seed a settings model from the live config. Shared by the tray
    /// menu and the `--settings` launch flag.
    pub(super) fn build_settings_model(&self) -> SettingsModel {
        // Probe the platform rather than asking `self.secrets`: an
        // EnvSecrets-backed resolver always answers `false` for
        // `keychain_available` regardless of the OS's actual state
        // (same reasoning as `dispatch_rerun_wizard`).
        // Seed from the file as it is *now* (B20), not from the config
        // loaded at startup: edits made on disk before opening must be
        // what this window shows and saves over. Bytes and baseline come
        // from the same read.
        let EditorRead {
            cfg,
            baseline,
            err_msg,
            broken,
            backup,
        } = self.read_config_for_editor();
        let keychain_available = crate::secrets::keychain_probe(&cfg.provider.api_key.service);
        let has_stored_key = crate::secrets::resolve(&cfg.provider.api_key)
            .get_api_key()
            .is_ok();
        let key_storage = KeyStorage::from_source(&cfg.provider.api_key.source);
        let stored_key_for = Some(crate::config::ConnectionId::new(
            &cfg.provider,
            key_storage.as_source(),
        ));
        SettingsModel {
            actions: self.actions_form(&cfg),
            key_storage,
            stored_key_for,
            config_dir: self.config_path().parent().map(|p| p.to_path_buf()),
            original: cfg.clone(),
            cfg,
            keychain_available,
            has_stored_key,
            config_path_display: self.config_path().display().to_string(),
            baseline,
            err_msg,
            // Origin consent is measured against what runs, whatever the
            // file says (it may already point elsewhere).
            origin_anchor: Some(self.cfg.clone()),
            running: Some(self.running_state()),
            conflict: broken,
            backup_note: backup
                .map(|copy| crate::ui::settings::backup_note(&self.config_label(), &copy)),
            ..Default::default()
        }
    }

    /// What is in effect in this process now (restart notices).
    pub(super) fn running_state(&self) -> crate::ui::settings::RunningState {
        crate::ui::settings::RunningState {
            hotkeys: self.startup_hotkeys.clone(),
            history_store_open: self.history.is_some()
                && !self
                    .history_disabled
                    .load(std::sync::atomic::Ordering::Relaxed),
        }
    }

    /// Conflict › Reload: a fresh model from the file, on the same tab. A
    /// repair stays bound to the connection it is repairing — the file's
    /// origin, if different, still needs the explicit confirmation.
    pub(super) fn reloaded_settings_model(&self, model: &mut SettingsModel) -> Box<SettingsModel> {
        let mut fresh = Box::new(self.build_settings_model());
        fresh.tab = model.tab;
        fresh.origin_anchor = model.origin_anchor.take();
        fresh.repair_banner = std::mem::take(&mut model.repair_banner);
        fresh.offer_keychain_switch = model.offer_keychain_switch;
        fresh.repair_for = model.repair_for.take();
        fresh.repair_origin = std::mem::take(&mut model.repair_origin);
        // The file may describe another connection (another tenant on the
        // same host): the banner and its actions don't carry over to it.
        crate::ui::settings::sync_repair(&mut fresh);
        fresh.actions.keep_repair(&mut model.actions);
        fresh
    }

    /// The config on disk plus its baseline, from *one* read. A form is
    /// seeded and baselined only from a file that parsed: a missing file
    /// is the live config with an absent baseline; an unparseable one
    /// shows the live config with a baseline nothing on disk matches, plus
    /// the recovery banner (`broken`) — the file is replaced only through
    /// its explicit "Replace with these settings".
    pub(super) fn read_config_for_editor(&self) -> EditorRead {
        let path = self.config_path();
        let ok = |cfg, baseline, backup| EditorRead {
            cfg,
            baseline,
            err_msg: String::new(),
            broken: None,
            backup,
        };
        match super::atomic::read_with_baseline(path) {
            Ok((None, baseline)) => ok(self.cfg.clone(), baseline, None),
            Ok((Some(bytes), baseline)) => {
                let backup = super::atomic::planned_backup(path, &bytes)
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
                // Strict, like `Config::load`: invalid UTF-8 is a broken
                // file (recovery banner), never silently replaced by U+FFFD
                // and written back damaged by the next Save.
                let parsed = String::from_utf8(bytes)
                    .map_err(|e| {
                        format!(
                            "{} isn't valid UTF-8 (invalid byte at offset {})",
                            path.display(),
                            e.utf8_error().valid_up_to()
                        )
                    })
                    .and_then(|text| {
                        crate::config::Config::from_toml_str(&text, path).map_err(|e| e.to_string())
                    });
                match parsed {
                    Ok(cfg) => ok(cfg, baseline, backup),
                    Err(e) => EditorRead {
                        cfg: self.cfg.clone(),
                        baseline: FileBaseline::of_bytes(b"\0unparsed", None),
                        err_msg: String::new(),
                        broken: Some(crate::ui::conflict::FileConflict::unparseable(
                            baseline,
                            self.config_label(),
                            e,
                        )),
                        backup: None,
                    },
                }
            }
            Err(e) => EditorRead {
                cfg: self.cfg.clone(),
                // Unknown disk state: any Save conflicts until a reload.
                baseline: FileBaseline::of_bytes(b"\0unreadable", None),
                err_msg: format!("reading {}: {e}", path.display()),
                broken: None,
                backup: None,
            },
        }
    }

    /// The banner for a Save refused because config.toml changed: the
    /// recovery choice when the file no longer parses, the ordinary
    /// conflict otherwise.
    pub(super) fn config_conflict_now(&self) -> crate::ui::conflict::FileConflict {
        let read = self.read_config_for_editor();
        read.broken.unwrap_or_else(|| {
            let disk = super::atomic::current_baseline(self.config_path()).unwrap_or_default();
            crate::ui::conflict::FileConflict::new(disk, self.config_label())
        })
    }

    pub(super) fn config_label(&self) -> String {
        self.config_path()
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config.toml".into())
    }

    pub(super) fn update_settings(&mut self, ui: &mut egui::Ui, mut model: Box<SettingsModel>) {
        let ctx = &ui.ctx().clone();
        // Native close (window chrome) hides the editor rather than
        // quitting the app, and on a dirty form asks first (B12).
        let close_requested = self.take_native_close(ctx);
        let mut outcome = crate::ui::settings::draw(ui, &mut model);
        if close_requested && outcome.is_none() && !model.confirm_discard {
            outcome = crate::ui::settings::request_close(&mut model);
        }
        // Every activation goes through the choke point, including those
        // that keep this view (`app/glossary.rs`).
        let outcome = outcome.filter(|_| self.execute(ctx));
        match outcome {
            Some(SettingsOutcome::Cancel) => {
                tracing::info!("settings cancelled — no changes written");
                self.dismiss_settings_to_idle(ctx);
            }
            Some(SettingsOutcome::Save) => self.save_settings(ctx, model, None),
            Some(SettingsOutcome::Conflict(action)) => {
                use crate::ui::conflict::ConflictAction;
                match action {
                    ConflictAction::Reload => {
                        let fresh = self.reloaded_settings_model(&mut model);
                        self.app_state = super::AppState::Settings { model: fresh };
                    }
                    ConflictAction::Overwrite => {
                        let over = model.conflict.as_ref().map(|c| c.disk);
                        self.save_settings(ctx, model, over);
                    }
                    ConflictAction::OpenFile => {
                        self.dispatch_open_config();
                        self.app_state = super::AppState::Settings { model };
                    }
                    ConflictAction::CopyMine => {
                        // Exactly the non-secret config Save would commit
                        // (the storage choice included), never a typed key.
                        let candidate = self
                            .config_dir()
                            .map(|dir| settings_candidate(&model.cfg, model.key_storage, &dir));
                        let note = match candidate.and_then(|c| {
                            toml::to_string_pretty(&c)
                                .map_err(|e| TranslateError::Config(e.to_string()))
                        }) {
                            Ok(text) => match self.copy_to_clipboard(&text) {
                                Ok(()) => "Your version was copied to the clipboard \
                                           (without any typed key)."
                                    .to_string(),
                                Err(e) => format!("Couldn't copy: {e}"),
                            },
                            Err(e) => format!("Couldn't copy: {e}"),
                        };
                        if let Some(c) = model.conflict.as_mut() {
                            c.note = Some(note);
                        }
                        self.app_state = super::AppState::Settings { model };
                    }
                }
            }
            Some(SettingsOutcome::ActionsConflict(action)) => {
                self.settle_actions_conflict(ctx, model, action);
            }
            Some(SettingsOutcome::BringBackActions) => {
                self.bring_back_actions(&mut model);
                self.app_state = super::AppState::Settings { model };
            }
            Some(SettingsOutcome::KeepStandardActions) => {
                self.write_actions_at_once(&mut model, crate::actions::Actions::standard());
                self.app_state = super::AppState::Settings { model };
            }
            Some(SettingsOutcome::OpenActionsFile) => {
                self.open_actions_file();
                self.app_state = super::AppState::Settings { model };
            }
            // Unsaved changes were asked about; the form is given up here.
            Some(SettingsOutcome::EditTemplates(kind)) => {
                drop(model);
                self.dispatch_edit_templates(ctx);
                if let super::AppState::ShowingTemplates { model } = &mut self.app_state {
                    if let Some(at) = model.slots.iter().position(|s| s.kind == kind) {
                        model.selected = at;
                    }
                }
            }
            Some(SettingsOutcome::OpenConfigFile) => {
                self.dispatch_open_config();
                self.app_state = super::AppState::Settings { model };
            }
            Some(SettingsOutcome::OpenProviderKeyUrl(url)) => {
                ctx.open_url(egui::OpenUrl {
                    url: url.to_string(),
                    new_tab: true,
                });
                self.app_state = super::AppState::Settings { model };
            }
            None => {
                self.app_state = super::AppState::Settings { model };
            }
        }
    }

    /// Save and route the result: close on success, the conflict banner
    /// of the file that changed on disk, the error line otherwise. `over`
    /// is the config.toml an explicit Overwrite was confirmed against.
    pub(super) fn save_settings(
        &mut self,
        ctx: &egui::Context,
        mut model: Box<SettingsModel>,
        over: Option<FileBaseline>,
    ) {
        if let Some(disk) = over {
            model.baseline = disk;
            model.overwrite_config = true;
        }
        let shortcuts = model.actions.list_changed() || model.cfg.hotkey != model.original.hotkey;
        match self.apply_settings(&mut model) {
            Ok(()) => {
                let refused = self.action_hotkeys.refused().first();
                match refused.filter(|_| shortcuts).map(|(id, _)| id.clone()) {
                    None => self.dismiss_settings_to_idle(ctx),
                    // Everything is saved, but the shortcut that was just
                    // chosen doesn't work: said while it can be changed.
                    Some(id) => {
                        let mut model = Box::new(self.build_settings_model());
                        model.tab = crate::ui::settings::SettingsTab::Actions;
                        model.actions.open_refused(&id);
                        self.app_state = super::AppState::Settings { model };
                    }
                }
            }
            Err(TranslateError::FileConflict(path))
                if path == self.actions_path().display().to_string() =>
            {
                tracing::warn!("settings save refused: actions.toml changed on disk");
                model.err_msg.clear();
                model.actions.conflict = Some(self.actions_conflict_now());
                model.tab = crate::ui::settings::SettingsTab::Actions;
                self.app_state = super::AppState::Settings { model };
            }
            Err(TranslateError::FileConflict(_)) => {
                tracing::warn!("settings save refused: config.toml changed on disk");
                model.err_msg.clear();
                model.conflict = Some(self.config_conflict_now());
                self.app_state = super::AppState::Settings { model };
            }
            Err(e) => {
                tracing::warn!(error = %e, "settings save rejected");
                model.err_msg = e.to_string();
                self.app_state = super::AppState::Settings { model };
            }
        }
    }

    /// Write what changed, each part to its own place: the list to
    /// actions.toml and the keys of its connections to theirs, everything
    /// else (the languages of the standard actions included) to
    /// config.toml. Every file to be written is compared with the version
    /// the form was loaded from before anything is stored; if a later step
    /// fails, the earlier ones are taken back.
    fn apply_settings(&mut self, model: &mut SettingsModel) -> Result<(), TranslateError> {
        if !model.actions.dirty() {
            let prepared = self.prepare_config(model)?;
            let hotkeys = self.cfg.hotkey.clone();
            self.commit_config(model, prepared)?;
            if self.cfg.hotkey != hotkeys {
                self.sync_action_hotkeys();
            }
            return Ok(());
        }
        let mut list = self.checked_actions(model)?;
        let mut config = None;
        if crate::ui::settings::config_dirty(model) {
            let disk = super::atomic::current_baseline(self.config_path()).map_err(|e| {
                TranslateError::Config(format!("reading {}: {e}", self.config_path().display()))
            })?;
            if !disk.same_content(&model.baseline) {
                return Err(TranslateError::FileConflict(
                    self.config_path().display().to_string(),
                ));
            }
            config = Some(self.prepare_config(model)?);
        }
        let keys = self.store_action_keys(model, &mut list)?;
        // Storing a key can change where it is kept.
        let changed = model.actions.list_changed() || list != *model.actions.list();
        let written = (|| {
            let saved_over = if changed {
                Some(list.save(&self.config_dir()?, &model.actions.baseline)?.1)
            } else {
                None
            };
            let Some(prepared) = config else {
                return Ok(());
            };
            self.commit_config(model, prepared)
                .map_err(|e| match saved_over {
                    Some(saved_over) => with_undo(e, saved_over.undo()),
                    None => e,
                })
        })();
        if let Err(e) = written {
            return Err(match e {
                // Named by its path: `save_settings` shows the banner.
                TranslateError::FileConflict(path) => match keys.undo() {
                    Ok(()) => TranslateError::FileConflict(path),
                    undone => with_undo(TranslateError::FileConflict(path), undone),
                },
                e => with_undo(e, keys.undo()),
            });
        }
        self.publish_actions(model);
        Ok(())
    }

    /// Everything of the part in config.toml that can fail before a write.
    ///
    /// Ordering matters: validation, key resolution and provider
    /// construction run against a *candidate* config before a single byte
    /// is written or a single field of `self` is touched. A rejected save
    /// therefore leaves the running app exactly as it was, with the user's
    /// edits still on screen. The setup wizard follows the same
    /// candidate/commit/publish ordering.
    fn prepare_config(&self, model: &mut SettingsModel) -> Result<PreparedConfig, TranslateError> {
        let config_dir = self.config_dir()?;

        if model.key_storage == KeyStorage::File
            && !crate::platform::secure_file_storage_supported()
        {
            return Err(TranslateError::Config(
                "secure file-backed secret storage is unavailable on this platform; choose the OS keychain or an environment variable".into(),
            ));
        }

        // A typed key is a credential for exactly the connection it was
        // entered for (`ui::settings::sync_key_draft`); never store it for,
        // or send it to, another one.
        if !model.key_draft_matches() {
            model.api_key.clear();
            model.show_key = false;
            model.key_draft_for = None;
            model.key_draft_cleared = true;
            return Err(TranslateError::Config(
                "the connection changed after the key was typed; enter the key for this \
                 connection"
                    .into(),
            ));
        }

        let new_cfg = settings_candidate(&model.cfg, model.key_storage, &config_dir);
        // The invariant, checked against the *running* connection rather
        // than anything the model was seeded with: a save that makes
        // another origin live needs the explicit confirmation, whichever
        // page is open and wherever the change came from (the form, a
        // repair, or config.toml edited on disk).
        if crate::ui::settings::provider_origins_differ(&self.cfg, &new_cfg)
            && !model.provider_origin_change_confirmed
        {
            return Err(TranslateError::Config(format!(
                "this save switches requests and your API key from {} to {}; confirm the \
                 new provider origin first",
                crate::ui::prompt::destination(&self.cfg).origin,
                crate::ui::prompt::destination(&new_cfg).origin,
            )));
        }

        new_cfg.validate_for_commit()?;
        // A new glossary file is loaded and validated now, published with
        // the config below; one that doesn't load refuses the save.
        let new_glossary = self.glossary_for_commit(&config_dir, &new_cfg.glossary.file)?;

        // Resolve the key and credential write plan before constructing
        // the provider. Environment storage is read-only: a typed key is
        // rejected and the named variable must already resolve.
        let typed_key = (!model.api_key.is_empty()).then(|| model.api_key.clone());
        let (key, credential) = credential_plan(&new_cfg, typed_key)?;

        // Construct before committing. This is local work (URL parsing,
        // header assembly) — no network call, so it is cheap and safe to
        // use as a gate.
        let new_provider = crate::llm::factory::build_provider(&new_cfg, key, None)?;
        // `[templates]` changed on disk (the form doesn't show it): load
        // and validate the new set now, publish it with the config below.
        let new_templates = self.templates_for_commit(&config_dir, &new_cfg.templates)?;
        Ok(PreparedConfig {
            cfg: new_cfg,
            credential,
            provider: new_provider,
            glossary: new_glossary,
            templates: new_templates,
        })
    }

    /// Write config.toml and the main key, then use them.
    fn commit_config(
        &mut self,
        model: &mut SettingsModel,
        prepared: PreparedConfig,
    ) -> Result<(), TranslateError> {
        let cfg_path = self.config_path().to_path_buf();
        // Refuse to overwrite a file that changed underneath us. The
        // window offers an "Open config.toml" button, so editing the
        // file while this is open is an invited workflow — and this
        // model holds what it was seeded with, which would silently
        // revert those edits (including `[templates]`, which the GUI
        // doesn't show at all). The guarded store re-checks immediately
        // before the rename.
        let committer = crate::config_commit::ConfigCommitter::new(
            crate::config_commit::DiskAtomicConfig::guarded(&cfg_path, model.baseline),
            crate::config_commit::SystemCredentialStore::new(self.config_dir()?),
        );
        let committed = committer.commit(prepared.cfg, prepared.credential)?;
        if let Some(baseline) = committer.store().committed_baseline() {
            model.baseline = baseline;
        }
        model.overwrite_config = false;
        // What was just written has nothing a rewrite could drop.
        model.backup_note = None;
        let new_cfg = committed.config;

        if let Some((path, glossary)) = prepared.glossary {
            self.install_glossary(path, glossary);
        }

        self.cfg = new_cfg;
        self.provider = Some(prepared.provider);
        self.connections_changed();
        if let Some(templates) = prepared.templates {
            self.templates = templates;
        }
        model.api_key.clear();
        model.show_key = false;
        model.key_draft_for = None;
        model.original = self.cfg.clone();
        model.provider_origin_change_confirmed = false;
        model.origin_anchor = Some(self.cfg.clone());
        model.conflict = None;
        // Re-probe rather than assuming: with env storage the typed key
        // was never written anywhere, so "a key is stored" may still be
        // false even though the save succeeded.
        model.has_stored_key = crate::secrets::resolve(&self.cfg.provider.api_key)
            .get_api_key()
            .is_ok();
        model.stored_key_unchecked = false;
        model.stored_key_for = Some(self.cfg.connection_id());
        model.err_msg.clear();
        tracing::info!(
            provider = %self.cfg.provider.kind,
            model = %self.cfg.provider.model,
            path = %cfg_path.display(),
            "settings saved; provider rebuilt"
        );
        Ok(())
    }

    fn dismiss_settings_to_idle(&mut self, ctx: &egui::Context) {
        // No resize here: the editor keeps its (user-resized) size while
        // hidden; the next transient state sends its own size and chrome
        // (`app/window.rs`).
        self.app_state = super::AppState::Idle;
        self.set_window_visible(ctx, false);
    }
}

/// The part of a save that lives in config.toml, checked and ready.
struct PreparedConfig {
    cfg: crate::config::Config,
    credential: crate::config_commit::Credential,
    provider: std::sync::Arc<dyn crate::llm::LlmProvider>,
    /// Only what `[glossary]` and `[templates]` changed on disk.
    glossary: Option<(std::path::PathBuf, crate::glossary::Glossary)>,
    templates: Option<std::sync::Arc<crate::llm::templates::Templates>>,
}

/// The config Settings' Save commits for the form's `cfg`: the chosen key
/// storage applied to `[provider.api_key]` (with the keyfile path for
/// file storage). "Copy my version" serializes this same candidate.
fn settings_candidate(
    cfg: &crate::config::Config,
    storage: KeyStorage,
    config_dir: &std::path::Path,
) -> crate::config::Config {
    let mut candidate = cfg.clone();
    candidate.provider.api_key.source = storage.as_source().into();
    if storage == KeyStorage::File && candidate.provider.api_key.path.trim().is_empty() {
        candidate.provider.api_key.path =
            crate::secrets::FileSecrets::keyfile_path(config_dir, &candidate.provider.kind)
                .to_string_lossy()
                .into_owned();
    }
    candidate
}

fn credential_plan(
    cfg: &crate::config::Config,
    typed_key: Option<zeroize::Zeroizing<String>>,
) -> Result<(zeroize::Zeroizing<String>, crate::config_commit::Credential), TranslateError> {
    if cfg.provider.api_key.source == "env" || cfg.provider.api_key.source == "prompt" {
        if typed_key.is_some() {
            return Err(TranslateError::Config(format!(
                "cannot save a typed API key to environment storage; set {} and clear the key field",
                cfg.provider.api_key.env_var
            )));
        }
        let key = crate::secrets::resolve(&cfg.provider.api_key)
            .get_api_key()
            .map_err(|_| {
                TranslateError::Config(format!(
                    "environment storage requires {}; export it before Save",
                    cfg.provider.api_key.env_var
                ))
            })?;
        return Ok((key, crate::config_commit::Credential::Keep));
    }

    match typed_key {
        Some(key) => Ok((key.clone(), crate::config_commit::Credential::Store(key))),
        None => {
            let key = crate::secrets::resolve(&cfg.provider.api_key)
                .get_api_key()
                .map_err(|e| {
                    TranslateError::Config(format!(
                        "no API key available for the selected storage ({e}) — enter one above"
                    ))
                })?;
            Ok((key, crate::config_commit::Credential::Keep))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_storage_rejects_typed_key_and_names_variable() {
        let mut cfg = crate::config::Config::default();
        cfg.provider.api_key.source = "env".into();
        cfg.provider.api_key.env_var = "CLIPT9N_TYPED_ENV_REJECTED".into();
        let err =
            credential_plan(&cfg, Some(zeroize::Zeroizing::new("sk-typed".into()))).unwrap_err();
        let message = err.to_string();
        assert!(message.contains("CLIPT9N_TYPED_ENV_REJECTED"), "{message}");
    }

    #[test]
    fn environment_storage_requires_resolved_variable() {
        let mut cfg = crate::config::Config::default();
        cfg.provider.api_key.source = "env".into();
        cfg.provider.api_key.env_var = "CLIPT9N_REQUIRED_ENV_MISSING".into();
        std::env::remove_var(&cfg.provider.api_key.env_var);
        let err = credential_plan(&cfg, None).unwrap_err();
        assert!(
            err.to_string().contains("CLIPT9N_REQUIRED_ENV_MISSING"),
            "{err}"
        );
    }
}

#[cfg(test)]
mod baseline_tests {
    use crate::app::test_support::test_app;
    use crate::app::{AppState, ClipApp};
    use crate::ui::settings::SettingsOutcome;

    /// A config dir whose config.toml uses env storage (no keychain in
    /// tests) with the variable set, written to disk.
    fn app_with_config(var: &str) -> (tempfile::TempDir, ClipApp, std::path::PathBuf) {
        std::env::set_var(var, "sk-test-env");
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().join("glossary.toml"));
        app.cfg.provider.api_key.source = "env".into();
        app.cfg.provider.api_key.env_var = var.into();
        let path = app.cfg_path.clone();
        std::fs::write(&path, toml::to_string_pretty(&app.cfg).unwrap()).unwrap();
        (dir, app, path)
    }

    fn edit_on_disk(path: &std::path::Path, edit: impl FnOnce(&mut crate::config::Config)) {
        let mut cfg = crate::config::Config::load(path).unwrap();
        edit(&mut cfg);
        std::fs::write(path, toml::to_string_pretty(&cfg).unwrap()).unwrap();
    }

    fn ctx() -> egui::Context {
        egui::Context::default()
    }

    /// Finding: `[history] enabled = false` written on disk, then an
    /// Appearance-only save adopted it — no notice, and the open store
    /// kept recording because inserts never checked the setting.
    #[test]
    fn a_history_opt_out_adopted_from_disk_stops_recording_at_once() {
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_HISTORY_OFF_KEY");
        let store = std::sync::Arc::new(
            crate::history::store::History::in_memory(zeroize::Zeroizing::new([3u8; 32])).unwrap(),
        );
        app.history = Some(std::sync::Arc::clone(&store));
        app.cfg.history.enabled = true;
        edit_on_disk(&path, |c| c.history.enabled = false);
        let mut model = Box::new(app.build_settings_model());
        model.cfg.ui.show_preview = !model.cfg.ui.show_preview;
        assert!(
            crate::ui::settings::restart_required(&model).is_empty(),
            "turning history off needs no relaunch: it applies at once"
        );
        app.save_settings(&ctx(), model, None);
        assert!(
            matches!(app.app_state, AppState::Idle),
            "{}",
            app.app_state.label()
        );
        assert!(!app.cfg.history.enabled);

        let entry = || crate::history::store::NewEntry {
            created_at: 1_700_000_000,
            action: "translate".into(),
            source_lang: None,
            target_lang: None,
            char_count: 5,
            source: Some("Hallo".into()),
            result: Some("Hello".into()),
        };
        // The store is healthy; only the setting says no.
        app.history_disabled
            .store(false, std::sync::atomic::Ordering::Relaxed);
        // The test runtime is current-thread: drive it so spawned inserts run.
        let settle = |app: &crate::app::ClipApp| {
            app.runtime.block_on(async {
                for _ in 0..20 {
                    tokio::task::yield_now().await;
                }
            });
        };
        app.schedule_history_insert_from_entry(entry());
        settle(&app);
        assert_eq!(
            store.count().unwrap(),
            0,
            "nothing recorded after the opt-out"
        );

        // Control: with history on, the same insert lands.
        app.cfg.history.enabled = true;
        app.schedule_history_insert_from_entry(entry());
        settle(&app);
        assert_eq!(store.count().unwrap(), 1);
    }

    /// Restart notices compare the draft with what is *running*, not with
    /// the file the form was seeded from.
    #[test]
    fn restart_notices_compare_the_draft_with_the_running_state() {
        let (_dir, app, path) = app_with_config("CLIPT9N_SETTINGS_RUNNING_HOTKEY_KEY");
        // A hotkey edited on disk only: the running registration is the
        // startup one, so saving this file still needs a relaunch.
        edit_on_disk(&path, |c| c.hotkey.key = "J".into());
        let model = app.build_settings_model();
        assert!(
            crate::ui::settings::restart_required(&model).contains(&"hotkey changes"),
            "{:?}",
            crate::ui::settings::restart_required(&model)
        );

        // History on in the file, but no store open in this process.
        let (_dir, app, path) = app_with_config("CLIPT9N_SETTINGS_RUNNING_HISTORY_KEY");
        edit_on_disk(&path, |c| c.history.enabled = true);
        let mut app = app;
        app.history = None;
        let model = app.build_settings_model();
        assert_eq!(
            crate::ui::settings::restart_required(&model),
            vec!["enabling history"]
        );
    }

    /// An unparseable config.toml is never adopted as Settings' baseline:
    /// Save can't replace it until the explicit "Replace with these
    /// settings".
    #[test]
    fn settings_over_an_unparseable_config_need_an_explicit_replace() {
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_BROKEN_FILE_KEY");
        std::fs::write(&path, "[ui\ntheme = ").unwrap();
        let broken = std::fs::read(&path).unwrap();
        let mut model = Box::new(app.build_settings_model());
        let conflict = model.conflict.clone().expect("recovery choice");
        assert!(conflict.parse_error.is_some());
        model.cfg.ui.show_preview = !model.cfg.ui.show_preview;
        app.save_settings(&ctx(), model, None);
        assert_eq!(std::fs::read(&path).unwrap(), broken, "nothing written");
        let AppState::Settings { model } = std::mem::replace(&mut app.app_state, AppState::Idle)
        else {
            panic!("Settings stays open");
        };
        assert!(model
            .conflict
            .as_ref()
            .is_some_and(|c| c.parse_error.is_some()));
        app.save_settings(&ctx(), model, Some(conflict.disk));
        assert!(
            matches!(app.app_state, AppState::Idle),
            "{}",
            app.app_state.label()
        );
        assert!(crate::config::Config::load(&path).is_ok());
    }

    #[test]
    fn settings_seed_from_disk_at_open_so_earlier_external_edits_survive() {
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_SEED_KEY");
        // Edited on disk after startup, before Settings opened.
        edit_on_disk(&path, |c| c.ui.confirm_size_threshold = 4321);
        let mut model = Box::new(app.build_settings_model());
        assert_eq!(model.cfg.ui.confirm_size_threshold, 4321);
        model.cfg.ui.show_preview = !model.cfg.ui.show_preview;
        app.save_settings(&ctx(), model, None);
        assert!(
            matches!(app.app_state, AppState::Idle),
            "{}",
            app.app_state.label()
        );
        let saved = crate::config::Config::load(&path).unwrap();
        assert_eq!(saved.ui.confirm_size_threshold, 4321, "external edit kept");
    }

    #[test]
    fn an_external_edit_after_open_blocks_save_and_offers_overwrite() {
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_CONFLICT_KEY");
        let mut model = Box::new(app.build_settings_model());
        model.cfg.ui.confirm_size_threshold = 111;
        edit_on_disk(&path, |c| c.ui.confirm_size_threshold = 999);
        let theirs = std::fs::read(&path).unwrap();

        app.save_settings(&ctx(), model, None);

        assert_eq!(std::fs::read(&path).unwrap(), theirs, "nothing written");
        let AppState::Settings { model } = std::mem::replace(&mut app.app_state, AppState::Idle)
        else {
            panic!("Settings must stay open on a conflict");
        };
        assert_eq!(model.cfg.ui.confirm_size_threshold, 111, "draft kept");
        let seen = model.conflict.as_ref().expect("conflict banner").disk;
        assert!(seen.matches_bytes(Some(&theirs)));

        // Overwrite writes over exactly that version.
        app.save_settings(&ctx(), model, Some(seen));
        assert!(matches!(app.app_state, AppState::Idle));
        let saved = crate::config::Config::load(&path).unwrap();
        assert_eq!(saved.ui.confirm_size_threshold, 111);
    }

    #[test]
    fn a_second_save_in_one_session_is_not_a_conflict_with_itself() {
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_TWICE_KEY");
        let mut model = app.build_settings_model();
        model.cfg.ui.confirm_size_threshold = 10;
        app.apply_settings(&mut model).unwrap();
        model.cfg.ui.confirm_size_threshold = 20;
        app.apply_settings(&mut model).unwrap();
        assert_eq!(
            crate::config::Config::load(&path)
                .unwrap()
                .ui
                .confirm_size_threshold,
            20
        );
    }

    #[test]
    fn saving_over_comments_says_so_and_keeps_a_copy() {
        let (dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_COMMENTS_KEY");
        let text = std::fs::read_to_string(&path).unwrap() + "# keep me\n";
        std::fs::write(&path, &text).unwrap();
        let mut model = app.build_settings_model();
        assert_eq!(
            model.backup_note.as_deref(),
            Some("config.toml has comments. Saving keeps a copy as config.toml.bak.")
        );
        model.cfg.ui.confirm_size_threshold = 10;
        app.apply_settings(&mut model).unwrap();
        let copy = dir.path().join("config.toml.bak");
        assert_eq!(std::fs::read_to_string(copy).unwrap(), text);
        assert_eq!(app.build_settings_model().backup_note, None);
    }

    #[test]
    fn dirty_dismissal_asks_and_clean_closes() {
        let (_dir, app, _path) = app_with_config("CLIPT9N_SETTINGS_DIRTY_KEY");
        let mut clean = app.build_settings_model();
        assert_eq!(
            crate::ui::settings::request_close(&mut clean),
            Some(SettingsOutcome::Cancel)
        );
        let mut dirty = app.build_settings_model();
        dirty.cfg.ui.show_preview = !dirty.cfg.ui.show_preview;
        assert_eq!(crate::ui::settings::request_close(&mut dirty), None);
        assert!(dirty.confirm_discard, "Discard unsaved changes? is shown");
    }

    #[test]
    fn a_repair_is_bound_to_the_running_connection_when_the_file_diverged() {
        use crate::app::held::ProblemCause;
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_REPAIR_KEY");
        let running = app.cfg.provider.base_url.clone();
        // config.toml now points somewhere else; the app still runs A.
        edit_on_disk(&path, |c| {
            c.provider.base_url = "https://proxy.example.com/v1".into()
        });
        let theirs = std::fs::read(&path).unwrap();

        let origin = app.current_origin();
        let connection = app.cfg.connection_id();
        app.open_settings_for_repair(&ctx(), &ProblemCause::KeyRejected, &origin, &connection);
        let AppState::Settings { model } = std::mem::replace(&mut app.app_state, AppState::Idle)
        else {
            panic!("repair opens Settings");
        };
        assert_eq!(
            model.cfg.provider.base_url, running,
            "bound to the running one"
        );
        assert!(model.conflict.is_some(), "the divergence is a conflict");
        assert!(!crate::ui::settings::provider_origin_changed(&model));

        // Save without resolving: nothing is written.
        app.save_settings(&ctx(), model, None);
        assert_eq!(std::fs::read(&path).unwrap(), theirs);
        let AppState::Settings { mut model } =
            std::mem::replace(&mut app.app_state, AppState::Idle)
        else {
            panic!("Settings stays open on the conflict");
        };

        // Reload edits the file's version — whose origin isn't the one
        // being repaired, so it needs the explicit confirmation.
        let mut fresh = app.reloaded_settings_model(&mut model);
        assert_eq!(fresh.cfg.provider.base_url, "https://proxy.example.com/v1");
        assert!(crate::ui::settings::provider_origin_changed(&fresh));
        assert!(app.apply_settings(&mut fresh).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), theirs);

        // Overwrite saves the running connection over the file.
        let disk = model.conflict.as_ref().unwrap().disk;
        app.save_settings(&ctx(), model, Some(disk));
        assert!(
            matches!(app.app_state, AppState::Idle),
            "{}",
            app.app_state.label()
        );
        assert_eq!(
            crate::config::Config::load(&path)
                .unwrap()
                .provider
                .base_url,
            running
        );
    }

    /// Finding: config.toml edited to origin B while A runs; a theme-only
    /// save from Appearance silently made B live (draft and consent
    /// baseline both said B).
    #[test]
    fn a_save_from_any_page_cannot_make_a_disk_origin_live_unconfirmed() {
        use crate::ui::settings::{provider_origin_changed, save_enabled, SettingsTab};
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_DISK_ORIGIN_KEY");
        let running = app.cfg.provider.base_url.clone();
        edit_on_disk(&path, |c| {
            c.provider.base_url = "https://proxy.example.com/v1".into()
        });
        let mut model = Box::new(app.build_settings_model());
        model.tab = SettingsTab::Appearance;
        model.cfg.ui.theme = crate::ui::theme::ThemePref::Light.as_config_str().into();
        assert!(
            provider_origin_changed(&model),
            "measured against the running one"
        );
        assert!(!save_enabled(&model));

        app.save_settings(&ctx(), model, None);
        assert_eq!(app.cfg.provider.base_url, running, "nothing switched");
        let AppState::Settings { mut model } =
            std::mem::replace(&mut app.app_state, AppState::Idle)
        else {
            panic!("Settings stays open");
        };
        assert!(model.err_msg.contains("confirm"), "{}", model.err_msg);
        assert_ne!(
            crate::config::Config::load(&path).unwrap().ui.theme,
            "light"
        );

        model.provider_origin_change_confirmed = true;
        app.save_settings(&ctx(), model, None);
        assert!(matches!(app.app_state, AppState::Idle));
        assert_eq!(app.cfg.provider.base_url, "https://proxy.example.com/v1");
    }

    #[test]
    fn a_repair_with_an_unchanged_file_opens_without_a_conflict() {
        use crate::app::held::ProblemCause;
        let (_dir, mut app, _path) = app_with_config("CLIPT9N_SETTINGS_REPAIR_SAME_KEY");
        let connection = app.cfg.connection_id();
        app.open_settings_for_repair(&ctx(), &ProblemCause::KeyRejected, "x", &connection);
        let AppState::Settings { model } = &app.app_state else {
            panic!("repair opens Settings");
        };
        assert!(model.conflict.is_none());
        assert!(model.origin_anchor.is_some());
    }

    #[test]
    fn theme_choice_is_saved_to_the_ui_section() {
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_THEME_KEY");
        let mut model = app.build_settings_model();
        model.cfg.ui.theme = crate::ui::theme::ThemePref::Light.as_config_str().into();
        app.apply_settings(&mut model).unwrap();
        assert_eq!(
            crate::config::Config::load(&path).unwrap().ui.theme,
            "light"
        );
    }

    fn rendered_translate(app: &ClipApp) -> String {
        crate::llm::templates::render(
            &app.templates,
            crate::llm::templates::TemplateKind::Translate,
            &crate::llm::templates::TemplateContext::for_translate("German", ""),
        )
        .unwrap()
    }

    /// Round-4 finding: `[templates].translate` changed on disk, then an
    /// Appearance-only save committed the new path while translations kept
    /// the old prompt.
    #[test]
    fn a_save_adopting_new_template_paths_publishes_the_matching_templates() {
        let (dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_TEMPLATE_PATH_KEY");
        std::fs::create_dir_all(dir.path().join("templates")).unwrap();
        std::fs::write(
            dir.path().join("templates/alt.j2"),
            "ALT PROMPT into {{ target_language }}",
        )
        .unwrap();
        edit_on_disk(&path, |c| {
            c.templates.translate = Some("templates/alt.j2".into())
        });
        assert!(!rendered_translate(&app).contains("ALT PROMPT"));

        let mut model = Box::new(app.build_settings_model());
        model.cfg.ui.theme = "light".into();
        app.save_settings(&ctx(), model, None);
        assert!(matches!(app.app_state, AppState::Idle), "saved");
        assert_eq!(
            app.cfg.templates.translate.as_deref(),
            Some("templates/alt.j2")
        );
        assert!(
            rendered_translate(&app).contains("ALT PROMPT into German"),
            "the live templates follow the committed paths"
        );
    }

    #[test]
    fn a_save_adopting_a_broken_template_path_is_refused_before_writing() {
        let (dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_TEMPLATE_BROKEN_KEY");
        std::fs::create_dir_all(dir.path().join("templates")).unwrap();
        std::fs::write(dir.path().join("templates/bad.j2"), "{{ nope_unknown }}").unwrap();
        edit_on_disk(&path, |c| {
            c.templates.translate = Some("templates/bad.j2".into())
        });
        let before = std::fs::read(&path).unwrap();

        let mut model = Box::new(app.build_settings_model());
        model.cfg.ui.theme = "light".into();
        app.save_settings(&ctx(), model, None);
        let AppState::Settings { model } = &app.app_state else {
            panic!("refused saves keep the form: {}", app.app_state.label());
        };
        assert!(model.err_msg.contains("templates"), "{}", model.err_msg);
        assert_eq!(std::fs::read(&path).unwrap(), before, "nothing written");
        assert_ne!(app.cfg.ui.theme, "light", "nothing published");
    }

    /// Review round 6: on the recovery banner, "Replace with these
    /// settings" (Overwrite) persisted a Prompt key the form rejects.
    #[test]
    fn overwrite_refuses_a_hotkey_the_form_rejects() {
        let (_dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_OVERWRITE_HOTKEY_KEY");
        std::fs::write(&path, "this is [not toml").unwrap();
        let before = std::fs::read(&path).unwrap();
        let mut model = Box::new(app.build_settings_model());
        assert!(model.conflict.is_some(), "opens on the recovery banner");
        model.cfg.hotkey.key = "F2".into();
        let over = model.conflict.as_ref().map(|c| c.disk);
        app.save_settings(&ctx(), model, over);
        let AppState::Settings { model } = &app.app_state else {
            panic!("refused saves keep the form: {}", app.app_state.label());
        };
        assert!(model.err_msg.contains("F2"), "{}", model.err_msg);
        assert_eq!(std::fs::read(&path).unwrap(), before, "nothing written");
    }

    fn glossary_sources(app: &ClipApp) -> Vec<String> {
        crate::glossary::Glossary::read_shared(&app.glossary)
            .entries()
            .iter()
            .map(|e| e.source.clone())
            .collect()
    }

    /// Review round 6: switching the glossary to a malformed file closed
    /// Settings with the new path committed while the old file's terms
    /// stayed active (and could go to a newly selected provider).
    #[test]
    fn a_save_switching_to_a_broken_glossary_is_refused_before_writing() {
        let (dir, mut app, path) = app_with_config("CLIPT9N_SETTINGS_GLOSSARY_BROKEN_KEY");
        std::fs::write(
            dir.path().join("glossary.toml"),
            "[[entry]]\nsource = \"OldTerm\"\ntarget = \"old\"\n",
        )
        .unwrap();
        app.reload_glossary();
        assert_eq!(glossary_sources(&app), ["OldTerm"]);
        std::fs::write(dir.path().join("broken.toml"), "[[entry]\nsource = ").unwrap();
        let before = std::fs::read(&path).unwrap();
        let running = app.glossary_path.clone();

        let mut model = Box::new(app.build_settings_model());
        model.cfg.glossary.file = "broken.toml".into();
        app.save_settings(&ctx(), model, None);
        let AppState::Settings { model } = &app.app_state else {
            panic!("refused saves keep the form: {}", app.app_state.label());
        };
        assert!(model.err_msg.contains("glossary"), "{}", model.err_msg);
        assert_eq!(std::fs::read(&path).unwrap(), before, "nothing written");
        assert_eq!(app.glossary_path, running, "nothing switched");
        assert_ne!(app.cfg.glossary.file, "broken.toml");
    }

    #[test]
    fn a_save_switching_glossaries_publishes_the_new_entries_with_the_config() {
        let (dir, mut app, _path) = app_with_config("CLIPT9N_SETTINGS_GLOSSARY_SWITCH_KEY");
        std::fs::write(
            dir.path().join("glossary.toml"),
            "[[entry]]\nsource = \"OldTerm\"\ntarget = \"old\"\n",
        )
        .unwrap();
        app.reload_glossary();
        std::fs::write(
            dir.path().join("project.toml"),
            "[[entry]]\nsource = \"NewTerm\"\ntarget = \"new\"\n",
        )
        .unwrap();
        let mut model = Box::new(app.build_settings_model());
        model.cfg.glossary.file = "project.toml".into();
        app.save_settings(&ctx(), model, None);
        assert!(matches!(app.app_state, AppState::Idle), "saved");
        assert_eq!(
            app.glossary_path,
            dir.path().join("project.toml").canonicalize().unwrap()
        );
        assert_eq!(glossary_sources(&app), ["NewTerm"]);
    }

    /// Round-4 finding: invalid UTF-8 in config.toml was decoded lossily and
    /// accepted as the loaded version; it now opens on the recovery choice.
    #[test]
    fn invalid_utf8_in_config_opens_on_the_recovery_banner() {
        let (_dir, app, path) = app_with_config("CLIPT9N_SETTINGS_BAD_UTF8_KEY");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(b"\n# caf\xe9\n");
        std::fs::write(&path, &bytes).unwrap();
        let model = app.build_settings_model();
        let conflict = model.conflict.as_ref().expect("recovery banner");
        let shown = format!("{conflict:?}");
        assert!(shown.contains("UTF-8"), "{shown}");
        // The setup wizard reads through the same door.
        assert!(app.read_config_for_editor().broken.is_some());
    }

    /// Round-7 finding: switching Anthropic → OpenAI with Key-file storage
    /// kept the Anthropic key file. A blank Save then sent the Anthropic key
    /// to OpenAI; a typed OpenAI key overwrote the Anthropic one.
    #[test]
    fn switching_provider_with_file_storage_never_reuses_or_overwrites_the_old_key_file() {
        if !crate::platform::secure_file_storage_supported() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut app = test_app(dir.path().join("glossary.toml"));
        let old_file = dir.path().join("api-key");
        use crate::secrets::Secrets as _;
        crate::secrets::FileSecrets::new(old_file.clone())
            .set_api_key(zeroize::Zeroizing::new("sk-ant-old".into()))
            .unwrap();
        app.cfg.provider.api_key.source = "file".into();
        app.cfg.provider.api_key.path = old_file.to_string_lossy().into_owned();
        let path = app.cfg_path.clone();
        std::fs::write(&path, toml::to_string_pretty(&app.cfg).unwrap()).unwrap();

        let mut model = Box::new(app.build_settings_model());
        assert!(model.has_stored_key, "the Anthropic file resolves");
        crate::ui::settings::switch_provider(&mut model, "openai");
        crate::ui::settings::sync_stored_key(&mut model);
        assert!(
            !model.has_stored_key,
            "no key is stored for OpenAI: the form must not say otherwise"
        );
        model.provider_origin_change_confirmed = true;

        // Blank key: refused, never the Anthropic key.
        let err = app.apply_settings(&mut model).unwrap_err();
        assert!(err.to_string().contains("no API key"), "{err}");
        assert_eq!(app.cfg.provider.kind, "anthropic", "nothing committed");

        // A typed key lands in OpenAI's own file.
        model.api_key = zeroize::Zeroizing::new("sk-openai-new".into());
        crate::ui::settings::sync_key_draft(&mut model);
        app.apply_settings(&mut model).unwrap();
        assert_eq!(std::fs::read_to_string(&old_file).unwrap(), "sk-ant-old");
        let new_file = dir.path().join("api-key-openai");
        assert_eq!(app.cfg.provider.api_key.path, new_file.to_string_lossy());
        assert_eq!(std::fs::read_to_string(&new_file).unwrap(), "sk-openai-new");

        // Switching back restores the Anthropic file binding, which resolves.
        let mut model = Box::new(app.build_settings_model());
        crate::ui::settings::switch_provider(&mut model, "anthropic");
        crate::ui::settings::sync_stored_key(&mut model);
        assert!(!model.has_stored_key, "api-key-anthropic does not exist");
        assert_eq!(model.cfg.provider.api_key.path, "");
    }
}
