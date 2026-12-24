//! Setup wizard — update loop, the one test request, persist-to-disk, and
//! dismissal (plan §4.7). The view is `src/ui/setup.rs`.

use crate::error::TranslateError;
use crate::platform::Platform;
use crate::ui::setup::{
    CheckStatus, SetupFailure, SetupOutcome, SetupVerificationScope, SetupWizardModel, Storage,
    VerificationId, WizardPhase,
};

impl super::ClipApp {
    pub(super) fn update_setup_wizard(&mut self, ui: &mut egui::Ui, mut model: SetupWizardModel) {
        let ctx = &ui.ctx().clone();
        // Reject edits made between frames before draining results. This
        // prevents a result for the prior immutable scope from touching the
        // newly-edited model.
        invalidate_changed_verification(&mut self.setup_verification_gen, &mut model);

        while let Ok((verification_id, result)) = self.setup_check_rx.try_recv() {
            if !apply_setup_result(&mut model, verification_id, result) {
                tracing::debug!(
                    ?verification_id,
                    "discarding stale setup verification result"
                );
            }
        }

        let native_close = self.take_native_close(ctx);
        let mut outcome = crate::ui::setup::draw(ui, &mut model);
        if native_close && outcome.is_none() {
            // Native close = Cancel (the wizard has no unsaved-file state;
            // Cancel never writes).
            outcome = Some(SetupOutcome::Cancel);
        }
        // Edits can occur inside draw, including in the same frame as a Save
        // click. Invalidate and suppress that outcome before any persistence.
        if invalidate_changed_verification(&mut self.setup_verification_gen, &mut model) {
            outcome = None;
        }
        // Every activation goes through the choke point, including those
        // that keep this view (`app/glossary.rs`).
        let outcome = outcome.filter(|_| self.execute(ctx));

        match outcome {
            Some(SetupOutcome::Cancel) => {
                tracing::warn!("setup wizard cancelled — no API key persisted");
                invalidate_setup_verification(&mut self.setup_verification_gen, &mut model);
                self.dismiss_setup_to_idle(ctx);
            }
            Some(SetupOutcome::Verify) => {
                self.start_setup_verification(&mut model);
                self.app_state = super::AppState::SetupWizard { model };
            }
            Some(SetupOutcome::SaveAndStart) => self.save_setup(ctx, model, None),
            Some(SetupOutcome::Conflict(action)) => {
                use crate::ui::conflict::ConflictAction;
                match action {
                    ConflictAction::Reload => {
                        let fresh = self.reloaded_setup_model(&model);
                        self.app_state = super::AppState::SetupWizard { model: fresh };
                    }
                    ConflictAction::Overwrite => {
                        let over = model.conflict.as_ref().map(|c| c.disk);
                        self.save_setup(ctx, model, over);
                    }
                    ConflictAction::OpenFile => {
                        self.dispatch_open_config();
                        self.app_state = super::AppState::SetupWizard { model };
                    }
                    ConflictAction::CopyMine => {
                        let base = model
                            .file_seed
                            .as_ref()
                            .map_or_else(|| self.cfg.clone(), |seed| seed.cfg.clone());
                        // The config holds no secret (the key lives in the
                        // keychain or the environment).
                        let note = match setup_completion_candidate(&base, &model).and_then(|c| {
                            toml::to_string_pretty(&c)
                                .map_err(|e| TranslateError::Config(e.to_string()))
                        }) {
                            Ok(text) => match self.copy_to_clipboard(&text) {
                                Ok(()) => "Your version was copied to the clipboard.".to_string(),
                                Err(e) => format!("Couldn't copy: {e}"),
                            },
                            Err(e) => format!("Couldn't copy: {e}"),
                        };
                        if let Some(c) = model.conflict.as_mut() {
                            c.note = Some(note);
                        }
                        self.app_state = super::AppState::SetupWizard { model };
                    }
                }
            }
            Some(SetupOutcome::OpenConfig) => {
                let plat = crate::platform::current();
                if let Err(e) = plat.open_path(self.config_path()) {
                    tracing::warn!(error = %e, "open_path failed");
                }
                self.app_state = super::AppState::SetupWizard { model };
            }
            Some(SetupOutcome::OpenProviderKeyUrl(url)) => {
                ctx.open_url(egui::OpenUrl {
                    url: url.to_string(),
                    new_tab: true,
                });
                self.app_state = super::AppState::SetupWizard { model };
            }
            None => {
                self.app_state = super::AppState::SetupWizard { model };
            }
        }
    }

    /// Save & finish (or Overwrite, with `over` = the disk version the
    /// user agreed to replace). A file changed since the wizard opened is
    /// a conflict: nothing is written and the banner offers Reload /
    /// Overwrite / Copy my version.
    pub(super) fn save_setup(
        &mut self,
        ctx: &egui::Context,
        mut model: SetupWizardModel,
        over: Option<super::atomic::FileBaseline>,
    ) {
        match self.persist_setup_completion(&model, over) {
            Ok(()) => self.dismiss_setup_to_idle(ctx),
            Err(TranslateError::FileConflict(_)) => {
                tracing::warn!("setup save refused: config.toml changed since the wizard opened");
                model.conflict = Some(Box::new(self.config_conflict_now()));
                model.scroll_to_status = true;
                self.app_state = super::AppState::SetupWizard { model };
            }
            Err(e) => {
                tracing::error!(error = %e, "setup wizard persist failed");
                model.err_msg = format!("save failed: {e}");
                model.err_hint = None;
                model.phase = WizardPhase::Error;
                model.scroll_to_status = true;
                self.app_state = super::AppState::SetupWizard { model };
            }
        }
    }

    /// Record the config the wizard opens on — the file as it is now, or
    /// the running config when there's none (or it can't be parsed) — and
    /// the identity of those bytes. Save compares against exactly this.
    ///
    /// First launch (no running connection to keep): Advanced is seeded
    /// from the parsed file too, so a custom model / base URL already in
    /// config.toml isn't replaced by the provider defaults.
    pub(super) fn seed_setup_file(&self, model: &mut SetupWizardModel) {
        let read = self.read_config_for_editor();
        if model.current.is_none() && read.broken.is_none() {
            if read.cfg.provider.kind != model.provider {
                model.select_provider(&read.cfg.provider.kind);
            }
            model.model_name = read.cfg.provider.model.clone();
            model.base_url = read.cfg.provider.base_url.clone();
            // The credential configuration is seeded too (`file_seed`,
            // `SetupWizardModel::seeded_api_key`): a variable configured
            // on purpose is where the key is expected, so Env is chosen.
            let key = &read.cfg.provider.api_key;
            let profile_var = crate::llm::profiles::provider_profile(&model.provider)
                .map(|p| p.env_var)
                .unwrap_or_default();
            if key.source == "env"
                && !key.env_var.trim().is_empty()
                && key.env_var.trim() != profile_var
            {
                model.select_storage(crate::ui::setup::Storage::Env);
            }
        }
        model.file_seed = Some(Box::new(crate::ui::setup::SetupFileSeed {
            cfg: read.cfg,
            baseline: read.baseline,
        }));
        model.conflict = read.broken.map(Box::new);
    }

    /// A re-run wizard. The form (provider, Advanced, **Keep current
    /// key**) and the conflict baseline come from *one* read of
    /// config.toml, so Save can never write stale form values over edits
    /// the baseline already accepted. When the file no longer matches the
    /// running connection the wizard says so up front; making another
    /// origin live still needs the explicit consent (`running_origin`).
    pub(super) fn rerun_setup_model(&self, keychain_available: bool) -> SetupWizardModel {
        let super::settings::EditorRead {
            cfg,
            baseline,
            broken,
            ..
        } = self.read_config_for_editor();
        let mut model = SetupWizardModel::new(
            &cfg.provider.kind,
            keychain_available,
            Some(crate::ui::setup::CurrentConnection::from_config(&cfg).probe_key()),
        );
        model.running_origin = Some(self.current_origin());
        if broken.is_none() {
            model.disk_differs = disk_differs_note(&self.cfg, &cfg, self.config_path());
        }
        model.file_seed = Some(Box::new(crate::ui::setup::SetupFileSeed { cfg, baseline }));
        // An unparseable file opens on the recovery choice; Save can't
        // replace it until "Replace with these settings" is picked.
        model.conflict = broken.map(Box::new);
        model
    }

    /// Conflict › Reload: start over from the file as it is now (the
    /// draft, including a typed key, is discarded — the user confirmed).
    pub(super) fn reloaded_setup_model(&mut self, model: &SetupWizardModel) -> SetupWizardModel {
        let mut fresh = if model.current.is_some() {
            self.rerun_setup_model(model.keychain_available)
        } else {
            let mut fresh =
                SetupWizardModel::new(&self.cfg.provider.kind, model.keychain_available, None);
            self.seed_setup_file(&mut fresh);
            fresh
        };
        seed_setup_verification(&mut self.setup_verification_gen, &mut fresh);
        fresh
    }

    /// Verify: snapshot the inputs and send the one test request.
    pub(super) fn start_setup_verification(&mut self, model: &mut SetupWizardModel) {
        let key = match verification_key(model) {
            Ok(key) => key,
            Err(e) => {
                // A kept credential that no longer resolves: say so on the
                // Keep card too, and stop offering Verify for it.
                if model.storage == Storage::Keep {
                    if let Some(cur) = model.current.as_mut() {
                        cur.key_missing = true;
                    }
                }
                model.err_msg = e.to_string();
                model.err_hint = None;
                model.phase = WizardPhase::Error;
                // Every exit path reveals its status: the error row may
                // sit below the pinned test strip.
                model.scroll_to_status = true;
                return;
            }
        };
        // Verify tests exactly what Save would install: the wizard's
        // choices over the file it was seeded from (timeout and all), not
        // over the running config.
        let check_cfg = match self.setup_candidate(model) {
            Ok((cfg, _)) => cfg,
            Err(e) => {
                model.err_msg = e.to_string();
                model.err_hint = None;
                model.phase = WizardPhase::Error;
                model.scroll_to_status = true;
                return;
            }
        };
        seed_setup_verification(&mut self.setup_verification_gen, model);
        model.verification_key = key.clone();
        model.verification_scope = Some(SetupVerificationScope::capture(model));
        model.verified_config = toml::to_string(&check_cfg).ok();
        model.phase = WizardPhase::Verifying;
        model.check = CheckStatus::Running;
        model.scroll_to_status = true;
        model.err_msg.clear();
        model.err_hint = None;
        self.spawn_verify_sample(model.verification_id, check_cfg, key);
    }

    /// One `verify_sample()` against the candidate connection: no retry,
    /// fixed prompt, production decoder (plan §4.7).
    fn spawn_verify_sample(
        &self,
        verification_id: VerificationId,
        check_cfg: crate::config::Config,
        key: zeroize::Zeroizing<String>,
    ) {
        let tx = self.setup_check_tx.clone();
        // Wake the sleeping event loop once the result lands. See
        // `ClipApp::repaint_ctx`.
        let ctx = self.repaint_ctx.clone();
        self.runtime.spawn(async move {
            let result = run_verify_sample(&check_cfg, key).await;
            let _ = tx.send((verification_id, result));
            ctx.request_repaint();
        });
    }

    fn dismiss_setup_to_idle(&mut self, ctx: &egui::Context) {
        // No resize here: the editor keeps its (user-resized) size while
        // hidden; the next transient state sends its own size and chrome
        // (`app/window.rs`).
        self.app_state = super::AppState::Idle;
        self.set_window_visible(ctx, false);
    }

    pub(super) fn persist_setup_completion(
        &mut self,
        model: &SetupWizardModel,
        over: Option<super::atomic::FileBaseline>,
    ) -> Result<(), TranslateError> {
        // Defense in depth: Save is rejected unless the current model still
        // matches the immutable scope that passed (or the test was declined).
        let key = key_for_save(model)?;

        // Overlay the wizard on the file it was seeded from — never on
        // whatever is there now, which would make an edit made while the
        // wizard was open look like the baseline and silently lose it. The
        // guarded commit refuses unless disk still matches that seed (or
        // the version an explicit Overwrite named).
        let cfg_path = self.config_path().to_path_buf();
        let (candidate, baseline) = self.setup_candidate(model)?;
        let baseline = over.unwrap_or(baseline);
        // Bound to the verified candidate: Save installs exactly the
        // configuration the test request ran against.
        if model.test_translation && model.verified_config != toml::to_string(&candidate).ok() {
            return Err(TranslateError::Config(
                "the configuration changed after verification; verify again before Save".into(),
            ));
        }
        // Same invariant as Settings, against the running connection
        // itself: a re-run Save that makes another origin live needs the
        // consent for exactly that origin.
        if model.current.is_some()
            && crate::ui::settings::provider_origins_differ(&self.cfg, &candidate)
        {
            let origin = crate::ui::prompt::destination(&candidate).origin;
            if model.origin_consent.as_deref() != Some(origin.as_str()) {
                return Err(TranslateError::Config(format!(
                    "confirm sending your API key to {origin} first"
                )));
            }
        }

        let credential = match model.storage {
            Storage::Keychain => crate::config_commit::Credential::Store(key.clone()),
            Storage::Env | Storage::Keep => crate::config_commit::Credential::Keep,
        };

        // Provider construction is the final non-I/O gate. Neither live
        // state nor config.toml has changed if it rejects the candidate.
        let new_provider = crate::llm::factory::build_provider(&candidate, key, None)?;
        let config_dir = cfg_path
            .parent()
            .ok_or_else(|| TranslateError::Config("config path has no parent".into()))?;
        // The file-seeded candidate may name other templates or another
        // glossary than the running config: validate them before the
        // commit, publish them with it (same as Settings).
        let new_templates = self.templates_for_commit(config_dir, &candidate.templates)?;
        let new_glossary = self.glossary_for_commit(config_dir, &candidate.glossary.file)?;
        let committed = crate::config_commit::ConfigCommitter::new(
            crate::config_commit::DiskAtomicConfig::guarded(&cfg_path, baseline),
            crate::config_commit::SystemCredentialStore::new(config_dir),
        )
        .commit(candidate, credential)?;

        self.cfg = committed.config;
        self.provider = Some(new_provider);
        self.connections_changed();
        if let Some(templates) = new_templates {
            self.templates = templates;
        }
        if let Some((path, glossary)) = new_glossary {
            self.install_glossary(path, glossary);
        }
        tracing::info!("setup wizard: configuration committed and provider rebuilt");
        Ok(())
    }
}

impl super::ClipApp {
    /// The one candidate Verify tests and Save installs: the wizard's
    /// choices overlaid on the file it was seeded from — never on whatever
    /// is there now (an edit made meanwhile would look like the baseline
    /// and be lost) and never on the running config (Verify would test
    /// settings, e.g. a timeout, that Save doesn't install). Plus the
    /// baseline the guarded commit checks.
    pub(super) fn setup_candidate(
        &self,
        model: &SetupWizardModel,
    ) -> Result<(crate::config::Config, super::atomic::FileBaseline), TranslateError> {
        let (base, baseline) = match &model.file_seed {
            Some(seed) => (seed.cfg.clone(), seed.baseline),
            None => {
                // Unseeded (shouldn't happen): the file as it is now.
                let read = self.read_config_for_editor();
                (read.cfg, read.baseline)
            }
        };
        Ok((setup_completion_candidate(&base, model)?, baseline))
    }
}

/// The re-run banner when config.toml's connection isn't the running one.
fn disk_differs_note(
    running: &crate::config::Config,
    disk: &crate::config::Config,
    path: &std::path::Path,
) -> Option<String> {
    let same = |c: &crate::config::Config| toml::to_string(&c.provider).ok();
    if same(running) == same(disk) {
        return None;
    }
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.toml".into());
    let describe = |c: &crate::config::Config| {
        format!(
            "{} · {} at {}",
            c.provider.kind,
            c.provider.model,
            crate::ui::prompt::destination(c).origin
        )
    };
    Some(format!(
        "{label} was changed since clipt9n loaded it: it now says {} (clipt9n runs {}). \
         This wizard starts from the file; Save makes it live.",
        describe(disk),
        describe(running)
    ))
}

// -----------------------------------------------------------------------
// Pure verification helpers
// -----------------------------------------------------------------------

/// The key the chosen storage provides right now.
fn verification_key(
    model: &SetupWizardModel,
) -> Result<zeroize::Zeroizing<String>, TranslateError> {
    match model.storage {
        Storage::Keychain => {
            if model.key.is_empty() {
                Err(TranslateError::Config(
                    "enter an API key before Verify".into(),
                ))
            } else {
                Ok(model.key.clone())
            }
        }
        Storage::Env => {
            let var = model.env_var();
            std::env::var(&var)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(zeroize::Zeroizing::new)
                .ok_or_else(|| {
                    TranslateError::Config(format!(
                        "${var} isn't set in clipt9n's environment; set it and relaunch clipt9n"
                    ))
                })
        }
        Storage::Keep => {
            let current = model.current_for(&model.provider).ok_or_else(|| {
                TranslateError::Config("there is no current key for this provider".into())
            })?;
            crate::secrets::resolve(&current.api_key).get_api_key()
        }
    }
}

pub(super) fn seed_setup_verification(generation: &mut u64, model: &mut SetupWizardModel) {
    *generation = generation.wrapping_add(1);
    model.verification_id = VerificationId(*generation);
    model.verification_scope = None;
    model.verified_config = None;
    model.verification_key.clear();
}

fn reset_setup_verification(model: &mut SetupWizardModel) {
    model.verification_scope = None;
    model.verified_config = None;
    model.verification_key.clear();
    model.phase = WizardPhase::Entry;
    model.check = CheckStatus::Idle;
    model.err_msg.clear();
    model.err_hint = None;
}

fn invalidate_setup_verification(generation: &mut u64, model: &mut SetupWizardModel) {
    seed_setup_verification(generation, model);
    reset_setup_verification(model);
}

fn invalidate_changed_verification(generation: &mut u64, model: &mut SetupWizardModel) -> bool {
    let changed = model
        .verification_scope
        .as_ref()
        .is_some_and(|scope| !scope.matches(model));
    if changed {
        invalidate_setup_verification(generation, model);
    }
    changed
}

/// The key Save stores/uses: the verified one (re-checked against the
/// current storage), or — when the test was declined — whatever the
/// storage provides now.
fn key_for_save(model: &SetupWizardModel) -> Result<zeroize::Zeroizing<String>, TranslateError> {
    if !crate::ui::setup::origin_consent_ok(model) {
        return Err(TranslateError::Config(
            "confirm sending the API key to the custom origin first".into(),
        ));
    }
    if !model.test_translation {
        if !crate::ui::setup::finish_untested_enabled(model) {
            return Err(TranslateError::Config(
                "setup is incomplete; choose a key storage first".into(),
            ));
        }
        return verification_key(model);
    }
    if !crate::ui::setup::save_enabled(model) {
        return Err(TranslateError::Config(
            "setup inputs changed after verification; verify again before Save".into(),
        ));
    }
    let current = verification_key(model)?;
    if current != model.verification_key {
        return Err(TranslateError::Config(
            "API key changed after verification; verify again before Save".into(),
        ));
    }
    Ok(current)
}

fn apply_setup_result(
    model: &mut SetupWizardModel,
    verification_id: VerificationId,
    result: Result<(), SetupFailure>,
) -> bool {
    if verification_id != model.verification_id
        || !model
            .verification_scope
            .as_ref()
            .is_some_and(|scope| scope.matches(model))
    {
        return false;
    }
    // The outcome (and any Advanced it opens) changes the layout: scroll
    // its status — or error — row into view above the pinned test strip.
    model.scroll_to_status = true;
    match result {
        Ok(()) => {
            model.check = CheckStatus::Ok;
            model.phase = WizardPhase::Done;
        }
        Err(failure) => {
            model.check = CheckStatus::Fail;
            model.err_msg = failure.message;
            model.err_hint = failure.hint;
            if failure.open_advanced {
                model.advanced_open = true;
            }
            model.phase = WizardPhase::Error;
        }
    }
    true
}

/// The config Save commits (and Verify tests): provider, model and base
/// URL from the form; key storage per the chosen card — Keep preserves
/// `[provider.api_key]` exactly.
fn setup_completion_candidate(
    cfg: &crate::config::Config,
    model: &SetupWizardModel,
) -> Result<crate::config::Config, TranslateError> {
    let profile = crate::llm::profiles::provider_profile(&model.provider)?;
    let mut candidate = cfg.clone();
    // The file's own provider keeps its credential configuration (a
    // custom variable, account, service or path); only a new provider
    // starts from the profile's defaults.
    let same_provider = cfg.provider.kind.trim() == profile.id;
    candidate.provider.kind = profile.id.to_string();
    candidate.provider.model = model.effective_model();
    candidate.provider.base_url = model.effective_base_url();
    match model.storage {
        Storage::Keep => {
            let current = model.current_for(&model.provider).ok_or_else(|| {
                TranslateError::Config("there is no current key for this provider".into())
            })?;
            candidate.provider.api_key = current.api_key.clone();
        }
        Storage::Keychain | Storage::Env => {
            candidate.provider.api_key.source = match model.storage {
                Storage::Keychain => "keychain",
                _ => "env",
            }
            .into();
            let key = &mut candidate.provider.api_key;
            if !same_provider || key.account.trim().is_empty() {
                key.account = profile.account.to_string();
            }
            if !same_provider || key.env_var.trim().is_empty() {
                key.env_var = profile.env_var.to_string();
            }
        }
    }
    candidate.validate_for_commit()?;
    Ok(candidate)
}

/// Build the candidate provider and send its one test request; failures
/// come back explained for the error box.
async fn run_verify_sample(
    check_cfg: &crate::config::Config,
    key: zeroize::Zeroizing<String>,
) -> Result<(), SetupFailure> {
    let explain = |e: TranslateError| {
        let (hint, open_advanced) = crate::ui::setup::setup_error_hint(
            &check_cfg.provider.kind,
            &check_cfg.provider.model,
            &e,
        );
        SetupFailure {
            message: e.to_string(),
            hint,
            open_advanced,
        }
    };
    let provider = crate::llm::factory::build_provider(check_cfg, key, None).map_err(explain)?;
    provider.verify_sample().await.map(|_| ()).map_err(explain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use zeroize::Zeroizing;

    fn verified_model(key: &str, phase: WizardPhase) -> SetupWizardModel {
        let mut model = SetupWizardModel::new("openai", true, None);
        model.key = Zeroizing::new(key.into());
        model.phase = phase;
        model.verification_id = VerificationId(7);
        model.verification_key = Zeroizing::new(key.into());
        model.verification_scope = Some(SetupVerificationScope::capture(&model));
        model
    }

    #[test]
    fn stale_verification_result_cannot_advance_current_wizard() {
        let mut model = verified_model("sk-current", WizardPhase::Verifying);
        model.verification_id = VerificationId(2);
        model.check = CheckStatus::Running;

        assert!(!apply_setup_result(&mut model, VerificationId(1), Ok(())));
        assert_eq!(model.phase, WizardPhase::Verifying);
        assert!(apply_setup_result(&mut model, VerificationId(2), Ok(())));
        assert_eq!(model.check, CheckStatus::Ok);
        assert_eq!(model.phase, WizardPhase::Done);
    }

    #[test]
    fn cancel_and_reopen_invalidate_prior_verification_results() {
        let mut generation = 0;
        let mut cancelled = SetupWizardModel::default();
        seed_setup_verification(&mut generation, &mut cancelled);
        let cancelled_id = cancelled.verification_id;
        invalidate_setup_verification(&mut generation, &mut cancelled);
        assert_ne!(cancelled.verification_id, cancelled_id);

        let mut reopened = verified_model("sk-reopened", WizardPhase::Verifying);
        seed_setup_verification(&mut generation, &mut reopened);
        reopened.verification_scope = Some(SetupVerificationScope::capture(&reopened));
        assert!(!apply_setup_result(&mut reopened, cancelled_id, Ok(())));
    }

    #[test]
    fn edit_during_verification_invalidates_result_before_model_mutation() {
        let mut generation = 7;
        let mut model = verified_model("sk-verified", WizardPhase::Verifying);
        let verification_id = model.verification_id;
        model.key = Zeroizing::new("sk-edited".into());

        assert!(invalidate_changed_verification(&mut generation, &mut model));
        assert_eq!(model.phase, WizardPhase::Entry);
        assert!(!apply_setup_result(&mut model, verification_id, Ok(())));
        assert!(!crate::ui::setup::save_enabled(&model));
    }

    #[test]
    fn editing_the_model_after_a_pass_cannot_save_the_untested_model() {
        let mut generation = 7;
        let mut model = verified_model("sk-verified", WizardPhase::Done);
        model.model_name = "another-model".into();
        assert!(invalidate_changed_verification(&mut generation, &mut model));
        assert!(key_for_save(&model).is_err());
    }

    #[test]
    fn a_failure_with_a_404_hint_opens_advanced() {
        let mut model = verified_model("sk", WizardPhase::Verifying);
        let id = model.verification_id;
        apply_setup_result(
            &mut model,
            id,
            Err(SetupFailure {
                message: "provider error (404)".into(),
                hint: Some("Check the model name and base URL.".into()),
                open_advanced: true,
            }),
        );
        assert_eq!(model.phase, WizardPhase::Error);
        assert!(model.advanced_open);
        assert_eq!(model.check, CheckStatus::Fail);
    }

    /// Round-8 finding: at 600×480 Verify scrolled the waiting status into
    /// view; a 404 then opened Advanced and pushed the error below the
    /// pinned test strip. The completion scrolls its own row into view.
    #[test]
    fn a_failed_verification_scrolls_its_error_above_the_test_strip() {
        use egui_kittest::kittest::Queryable;
        use std::cell::RefCell;
        use std::rc::Rc;

        let mut model = verified_model("sk", WizardPhase::Verifying);
        model.check = CheckStatus::Running;
        model.test_translation = true;
        model.scroll_to_status = true;
        let id = model.verification_id;
        let model = Rc::new(RefCell::new(model));
        let shared = Rc::clone(&model);
        let mut harness = egui_kittest::Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(600.0, 480.0))
            .build_ui(move |ui| {
                let _ = crate::ui::setup::draw(ui, &mut shared.borrow_mut());
            });
        harness.run_steps(30);
        assert!(!model.borrow().advanced_open);

        assert!(apply_setup_result(
            &mut model.borrow_mut(),
            id,
            Err(SetupFailure {
                message: "provider error (404): model not found".into(),
                hint: Some("Check the model name and base URL.".into()),
                open_advanced: true,
            }),
        ));
        harness.run_steps(30);
        assert!(model.borrow().advanced_open);
        let banner = harness.get_by_label_contains("provider error (404)").rect();
        let strip = harness.get_by_label("Send a test request").rect();
        assert!(
            banner.top() >= 0.0 && banner.bottom() <= strip.top(),
            "error at {banner:?} is not visible above the test strip at {strip:?}"
        );
    }

    #[test]
    fn environment_verification_resolves_the_profile_variable() {
        let variable = "OPENAI_API_KEY";
        let previous = std::env::var_os(variable);
        std::env::set_var(variable, "sk-from-env");
        let mut model = SetupWizardModel::new("openai", true, None);
        model.select_storage(Storage::Env);
        let key = verification_key(&model).unwrap();
        if let Some(previous) = previous {
            std::env::set_var(variable, previous);
        } else {
            std::env::remove_var(variable);
        }
        assert_eq!(&*key, "sk-from-env");
        assert!(model.key.is_empty());
    }

    #[test]
    fn same_provider_rerun_keeps_custom_model_and_base_url() {
        let mut cfg = Config::default();
        cfg.provider.kind = "openai".into();
        cfg.provider.model = "custom-model".into();
        cfg.provider.base_url = "https://proxy.example.com/v1".into();
        let current = crate::ui::setup::CurrentConnection::from_config(&cfg);
        let model = SetupWizardModel::new("openai", true, Some(current));

        let candidate = setup_completion_candidate(&cfg, &model).unwrap();
        assert_eq!(candidate.provider.model, "custom-model");
        assert_eq!(candidate.provider.base_url, "https://proxy.example.com/v1");
    }

    #[test]
    fn keep_current_key_preserves_storage_account_and_env_var_exactly() {
        let mut cfg = Config::default();
        cfg.provider.kind = "openai".into();
        cfg.provider.api_key.source = "env".into();
        cfg.provider.api_key.env_var = "MY_TEAM_OPENAI_KEY".into();
        cfg.provider.api_key.account = "team-account".into();
        let current = crate::ui::setup::CurrentConnection::from_config(&cfg);
        let model = SetupWizardModel::new("openai", true, Some(current));
        assert_eq!(model.storage, Storage::Keep);

        let candidate = setup_completion_candidate(&Config::default(), &model).unwrap();
        assert_eq!(candidate.provider.api_key, cfg.provider.api_key);
    }

    #[test]
    fn a_provider_switch_uses_that_profiles_defaults() {
        let cfg = Config::default();
        let mut model = SetupWizardModel::new("anthropic", true, None);
        model.select_provider("deepseek");
        let candidate = setup_completion_candidate(&cfg, &model).unwrap();
        let profile = crate::llm::profiles::provider_profile("deepseek").unwrap();
        assert_eq!(candidate.provider.model, profile.default_model);
        assert_eq!(candidate.provider.base_url, profile.default_base_url);
        assert_eq!(candidate.provider.api_key.account, profile.account);
        assert_eq!(candidate.provider.api_key.env_var, profile.env_var);
    }

    /// Round-9 finding: Re-run Setup after the kept credential is gone.
    /// **Keep current key** must not offer Verify or claim the key is
    /// "already stored", and a lookup that fails when Verify starts must
    /// scroll its error into view like every other exit path.
    #[test]
    fn a_kept_key_that_does_not_resolve_disables_verify_and_reveals_the_error() {
        let var = "CLIPT9N_RERUN_MISSING_KEY";
        std::env::remove_var(var);
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::test_support::test_app(dir.path().join("glossary.toml"));
        app.cfg.provider.api_key.source = "env".into();
        app.cfg.provider.api_key.env_var = var.into();
        std::fs::write(&app.cfg_path, toml::to_string_pretty(&app.cfg).unwrap()).unwrap();

        let mut model = app.rerun_setup_model(false);
        assert_eq!(model.storage, Storage::Keep);
        assert!(model.current.as_ref().unwrap().key_missing);
        assert!(!crate::ui::setup::key_ready(&model));
        assert!(!crate::ui::setup::verify_enabled(&model));

        // Resolved when the wizard opened, gone by the time Verify runs.
        model.current.as_mut().unwrap().key_missing = false;
        model.scroll_to_status = false;
        app.start_setup_verification(&mut model);
        assert_eq!(model.phase, WizardPhase::Error);
        assert!(model.scroll_to_status, "the error is scrolled into view");
        assert!(model.current.as_ref().unwrap().key_missing);
        assert!(!crate::ui::setup::verify_enabled(&model));
    }

    #[test]
    fn a_kept_key_that_resolves_keeps_verify_available() {
        let var = "CLIPT9N_RERUN_PRESENT_KEY";
        std::env::set_var(var, "sk-present");
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::test_support::test_app(dir.path().join("glossary.toml"));
        app.cfg.provider.api_key.source = "env".into();
        app.cfg.provider.api_key.env_var = var.into();
        std::fs::write(&app.cfg_path, toml::to_string_pretty(&app.cfg).unwrap()).unwrap();
        let model = app.rerun_setup_model(false);
        assert_eq!(model.storage, Storage::Keep);
        assert!(!model.current.as_ref().unwrap().key_missing);
        assert!(crate::ui::setup::key_ready(&model));
    }

    /// An app whose config.toml (env storage, variable set) is on disk,
    /// and a Keep-current-key wizard seeded from it, finishing untested.
    fn seeded_wizard(
        var: &str,
    ) -> (
        tempfile::TempDir,
        super::super::ClipApp,
        std::path::PathBuf,
        SetupWizardModel,
    ) {
        std::env::set_var(var, "sk-test-env");
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::test_support::test_app(dir.path().join("glossary.toml"));
        app.cfg.provider.api_key.source = "env".into();
        app.cfg.provider.api_key.env_var = var.into();
        let path = app.cfg_path.clone();
        std::fs::write(&path, toml::to_string_pretty(&app.cfg).unwrap()).unwrap();
        let mut model = SetupWizardModel::new(
            &app.cfg.provider.kind,
            false,
            Some(crate::ui::setup::CurrentConnection::from_config(&app.cfg)),
        );
        app.seed_setup_file(&mut model);
        model.test_translation = false;
        (dir, app, path, model)
    }

    #[test]
    fn an_edit_while_setup_is_open_is_a_conflict_not_silently_overwritten() {
        let (_dir, mut app, path, mut model) = seeded_wizard("CLIPT9N_SETUP_SEED_KEY");
        model.model_name = "wizard-model".into();
        // Saved externally while the wizard is open.
        let mut theirs = Config::load(&path).unwrap();
        theirs.provider.model = "external-model".into();
        std::fs::write(&path, toml::to_string_pretty(&theirs).unwrap()).unwrap();
        let theirs_bytes = std::fs::read(&path).unwrap();

        let ctx = egui::Context::default();
        app.save_setup(&ctx, model, None);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            theirs_bytes,
            "nothing written"
        );
        let super::super::AppState::SetupWizard { model } =
            std::mem::replace(&mut app.app_state, super::super::AppState::Idle)
        else {
            panic!("the wizard stays open on a conflict");
        };
        let disk = model.conflict.as_ref().expect("conflict banner").disk;
        assert!(disk.matches_bytes(Some(&theirs_bytes)));

        // Reload starts over from their version.
        let fresh = app.reloaded_setup_model(&model);
        assert_eq!(fresh.model_name, "external-model");
        assert!(fresh.conflict.is_none());

        // Overwrite replaces exactly the version shown.
        app.save_setup(&ctx, model, Some(disk));
        assert!(matches!(app.app_state, super::super::AppState::Idle));
        assert_eq!(Config::load(&path).unwrap().provider.model, "wizard-model");
    }

    /// Finding: the form came from the running config while the conflict
    /// baseline came from the file, so a re-run Save wrote stale form
    /// values over a disk edit the baseline had already accepted.
    #[test]
    fn a_rerun_seeds_form_and_baseline_from_one_read_and_says_the_file_differs() {
        let (_dir, mut app, path, _) = seeded_wizard("CLIPT9N_SETUP_RERUN_ONE_READ_KEY");
        // Edited in a text editor while clipt9n runs, before Re-run Setup.
        let mut theirs = Config::load(&path).unwrap();
        theirs.provider.model = "edited-on-disk".into();
        std::fs::write(&path, toml::to_string_pretty(&theirs).unwrap()).unwrap();

        let ctx = egui::Context::default();
        app.dispatch_rerun_wizard(&ctx);
        let super::super::AppState::SetupWizard { mut model } =
            std::mem::replace(&mut app.app_state, super::super::AppState::Idle)
        else {
            panic!("re-run opens the wizard");
        };
        assert_eq!(model.model_name, "edited-on-disk", "form = the file");
        let note = model.disk_differs.clone().expect("divergence is shown");
        assert!(note.contains("edited-on-disk"), "{note}");
        // Saving untouched keeps the disk edit instead of reverting it.
        model.test_translation = false;
        app.save_setup(&ctx, model, None);
        assert!(
            matches!(app.app_state, super::super::AppState::Idle),
            "{}",
            app.app_state.label()
        );
        assert_eq!(
            Config::load(&path).unwrap().provider.model,
            "edited-on-disk"
        );
        assert_eq!(app.cfg.provider.model, "edited-on-disk");
    }

    /// Finding: with a syntax error in config.toml, Re-run Setup showed the
    /// running values, accepted the broken bytes as its baseline and
    /// silently replaced the file on Finish.
    #[test]
    fn a_rerun_over_an_unparseable_config_needs_an_explicit_replace() {
        let (_dir, mut app, path, _) = seeded_wizard("CLIPT9N_SETUP_BROKEN_FILE_KEY");
        std::fs::write(&path, "[provider\nmodel = ").unwrap();
        let broken = std::fs::read(&path).unwrap();

        let ctx = egui::Context::default();
        app.dispatch_rerun_wizard(&ctx);
        let super::super::AppState::SetupWizard { mut model } =
            std::mem::replace(&mut app.app_state, super::super::AppState::Idle)
        else {
            panic!("re-run opens the wizard");
        };
        let conflict = model
            .conflict
            .clone()
            .expect("the recovery choice is shown");
        assert!(conflict.parse_error.is_some());
        assert!(
            conflict.message().contains("has an error"),
            "{}",
            conflict.message()
        );

        // Finishing without answering it writes nothing.
        model.test_translation = false;
        app.save_setup(&ctx, model, None);
        assert_eq!(std::fs::read(&path).unwrap(), broken, "nothing written");
        let super::super::AppState::SetupWizard { model } =
            std::mem::replace(&mut app.app_state, super::super::AppState::Idle)
        else {
            panic!("the wizard stays open: {}", app.app_state.label());
        };
        let conflict = model.conflict.clone().expect("still the recovery choice");
        assert!(conflict.parse_error.is_some(), "not a generic conflict");

        // "Replace with these settings" replaces exactly the broken file.
        app.save_setup(&ctx, model, Some(conflict.disk));
        assert!(
            matches!(app.app_state, super::super::AppState::Idle),
            "{}",
            app.app_state.label()
        );
        assert!(Config::load(&path).is_ok(), "replaced with a valid config");
    }

    /// Finding: first launch (no key) opened with the profile defaults
    /// even though config.toml named a custom model and base URL.
    #[test]
    fn first_launch_seeds_model_and_base_url_from_the_parsed_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::test_support::test_app(dir.path().join("glossary.toml"));
        let path = app.cfg_path.clone();
        let mut on_disk = app.cfg.clone();
        on_disk.provider.model = "my-custom-model".into();
        on_disk.provider.base_url = "https://proxy.example.com/v1".into();
        std::fs::write(&path, toml::to_string_pretty(&on_disk).unwrap()).unwrap();

        let mut model = SetupWizardModel::new(&app.cfg.provider.kind, false, None);
        app.seed_setup_file(&mut model);
        assert_eq!(model.model_name, "my-custom-model");
        assert_eq!(model.base_url, "https://proxy.example.com/v1");
        assert!(model.conflict.is_none());

        // An unparseable file seeds nothing and opens on the recovery.
        std::fs::write(&path, "not = [toml").unwrap();
        let mut model = SetupWizardModel::new(&app.cfg.provider.kind, false, None);
        app.seed_setup_file(&mut model);
        assert!(model
            .conflict
            .as_ref()
            .is_some_and(|c| c.parse_error.is_some()));
        app.app_state = super::super::AppState::Idle;
    }

    /// Round-5 finding: with `env_var = "WORK_LLM_KEY"` (unset) in
    /// config.toml, startup Setup asked for the provider's default
    /// variable, and finishing with Env wrote that default over it.
    #[test]
    fn first_launch_keeps_the_configured_credential_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = super::super::test_support::test_app(dir.path().join("glossary.toml"));
        let path = app.cfg_path.clone();
        let mut on_disk = app.cfg.clone();
        on_disk.provider.api_key.source = "env".into();
        on_disk.provider.api_key.env_var = "WORK_LLM_KEY".into();
        on_disk.provider.api_key.account = "work-account".into();
        on_disk.provider.api_key.service = "work-service".into();
        std::fs::write(&path, toml::to_string_pretty(&on_disk).unwrap()).unwrap();

        let mut model = SetupWizardModel::new(&app.cfg.provider.kind, true, None);
        app.seed_setup_file(&mut model);
        assert_eq!(model.env_var(), "WORK_LLM_KEY", "the configured variable");
        assert_eq!(model.storage, Storage::Env);
        let (candidate, _) = app.setup_candidate(&model).unwrap();
        assert_eq!(candidate.provider.api_key, on_disk.provider.api_key);

        // Keychain on the same provider keeps the configured account and
        // service too.
        model.select_storage(Storage::Keychain);
        model.key = Zeroizing::new("sk-typed".into());
        let (candidate, _) = app.setup_candidate(&model).unwrap();
        assert_eq!(candidate.provider.api_key.source, "keychain");
        assert_eq!(candidate.provider.api_key.account, "work-account");
        assert_eq!(candidate.provider.api_key.service, "work-service");
        assert_eq!(candidate.provider.api_key.env_var, "WORK_LLM_KEY");

        // Another provider starts from its profile.
        let other = if app.cfg.provider.kind == "openai" {
            "deepseek"
        } else {
            "openai"
        };
        model.select_provider(other);
        let profile = crate::llm::profiles::provider_profile(other).unwrap();
        assert_eq!(model.env_var(), profile.env_var);
        let (candidate, _) = app.setup_candidate(&model).unwrap();
        assert_eq!(candidate.provider.api_key.env_var, profile.env_var);
        assert_eq!(candidate.provider.api_key.account, profile.account);
        app.app_state = super::super::AppState::Idle;
    }

    #[test]
    fn a_rerun_cannot_make_another_origin_live_without_consent() {
        let (_dir, mut app, path, _) = seeded_wizard("CLIPT9N_SETUP_RERUN_ORIGIN_KEY");
        let running = app.cfg.provider.base_url.clone();
        let mut theirs = Config::load(&path).unwrap();
        // The provider's own default origin is no exception: the running
        // connection is a proxy, the file goes back to the default.
        app.cfg.provider.base_url = "https://proxy.example.com/v1".into();
        theirs.provider.base_url = running.clone();
        std::fs::write(&path, toml::to_string_pretty(&theirs).unwrap()).unwrap();

        let ctx = egui::Context::default();
        app.dispatch_rerun_wizard(&ctx);
        let super::super::AppState::SetupWizard { mut model } =
            std::mem::replace(&mut app.app_state, super::super::AppState::Idle)
        else {
            panic!("re-run opens the wizard");
        };
        model.test_translation = false;
        let origin = crate::ui::setup::origin_needing_consent(&model).expect("consent asked");
        assert!(!crate::ui::setup::finish_untested_enabled(&model));
        app.save_setup(&ctx, model.clone(), None);
        assert_eq!(app.cfg.provider.base_url, "https://proxy.example.com/v1");
        model.origin_consent = Some(origin);
        app.save_setup(&ctx, model, None);
        assert!(matches!(app.app_state, super::super::AppState::Idle));
        assert_eq!(app.cfg.provider.base_url, running);
    }

    #[test]
    fn an_unchanged_file_saves_over_its_seed() {
        let (_dir, mut app, path, mut model) = seeded_wizard("CLIPT9N_SETUP_SEED_SAME_KEY");
        model.model_name = "wizard-model".into();
        app.save_setup(&egui::Context::default(), model, None);
        assert!(matches!(app.app_state, super::super::AppState::Idle));
        assert_eq!(Config::load(&path).unwrap().provider.model, "wizard-model");
    }

    /// Round-10 finding: reveal a key, switch to Environment variable,
    /// back to Keychain — the first switch cleared the key but not the
    /// reveal, so the next key pasted showed in plain text.
    #[test]
    fn switching_storage_re_masks_the_key_field() {
        let mut model = verified_model("sk-typed", WizardPhase::Entry);
        model.storage = crate::ui::setup::Storage::Keychain;
        model.show_key = true;
        model.select_storage(crate::ui::setup::Storage::Env);
        assert!(model.key.is_empty());
        assert!(!model.show_key, "re-masked with the key cleared");
        model.show_key = true;
        model.select_storage(crate::ui::setup::Storage::Keychain);
        assert!(!model.show_key, "re-masked on every storage change");
        // Reselecting the same storage changes nothing.
        model.show_key = true;
        model.select_storage(crate::ui::setup::Storage::Keychain);
        assert!(model.show_key);
    }

    #[test]
    fn switching_provider_drops_the_typed_key_and_the_verification() {
        let mut model = verified_model("sk-ant-typed", WizardPhase::Done);
        model.show_key = true;
        let mut generation = 7;
        model.select_provider("openai");
        assert_eq!(&*model.key, "sk-ant-typed", "same provider keeps it");

        model.select_provider("anthropic");
        assert!(model.key.is_empty(), "the other provider's key is gone");
        assert!(!model.show_key, "re-masked");
        assert_eq!(model.phase, WizardPhase::Entry);
        assert!(!invalidate_changed_verification(
            &mut generation,
            &mut model
        ));
        assert!(!crate::ui::setup::save_enabled(&model));
        // Finish without testing has no key to store either.
        model.test_translation = false;
        assert!(key_for_save(&model).is_err());
    }

    #[test]
    fn finishing_untested_still_needs_consent_for_a_custom_origin() {
        let mut model = SetupWizardModel::new("openai", true, None);
        model.key = Zeroizing::new("sk".into());
        model.test_translation = false;
        model.base_url = "https://proxy.example.com/v1".into();
        assert!(key_for_save(&model).is_err());
        model.origin_consent = Some("https://proxy.example.com".into());
        assert_eq!(&*key_for_save(&model).unwrap(), "sk");
    }

    #[tokio::test]
    async fn verify_sample_against_an_html_endpoint_explains_the_base_url() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>hi</html>"))
            .expect(1)
            .mount(&server)
            .await;
        let mut cfg = Config::default();
        cfg.provider.kind = "ollama".into();
        cfg.provider.model = "llama3.2".into();
        cfg.provider.base_url = server.uri();
        let failure = run_verify_sample(&cfg, Zeroizing::new("ollama".into()))
            .await
            .unwrap_err();
        assert_eq!(
            failure.hint.as_deref(),
            Some("The endpoint answered, but not like Ollama (local) — check the base URL.")
        );
        assert!(failure.open_advanced);
    }

    #[tokio::test]
    async fn verify_sample_success_needs_text() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "choices": [{"message": {"content": "OK"}}]
            })))
            .expect(1)
            .mount(&server)
            .await;
        let mut cfg = Config::default();
        cfg.provider.kind = "ollama".into();
        cfg.provider.base_url = server.uri();
        run_verify_sample(&cfg, Zeroizing::new("ollama".into()))
            .await
            .unwrap();
    }

    /// Round-4 finding: Verify overlaid the wizard on the *running* config
    /// (timeout 1 s) while Save overlaid it on the file (timeout 30 s), so
    /// a slow but valid endpoint could fail the test of a config Save
    /// would never install. Both now use one file-seeded candidate, and
    /// Save is bound to the candidate that was verified.
    #[test]
    fn verify_and_save_use_the_same_file_seeded_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::app::test_support::test_app(dir.path().join("glossary.toml"));
        let mut on_disk = app.cfg.clone();
        on_disk.provider.timeout_seconds = 30;
        std::fs::write(&app.cfg_path, toml::to_string(&on_disk).unwrap()).unwrap();
        app.cfg.provider.timeout_seconds = 1;

        let mut model = app.rerun_setup_model(true);
        model.storage = Storage::Keychain;
        model.key = Zeroizing::new("sk-test".into());
        model.base_url = "https://127.0.0.1:9".into();
        let (candidate, _) = app.setup_candidate(&model).unwrap();
        assert_eq!(candidate.provider.timeout_seconds, 30);

        app.start_setup_verification(&mut model);
        let verified: Config = toml::from_str(model.verified_config.as_deref().unwrap()).unwrap();
        assert_eq!(
            verified.provider.timeout_seconds, 30,
            "Verify tests the file-seeded candidate"
        );
        assert_eq!(
            model.verified_config,
            toml::to_string(&app.setup_candidate(&model).unwrap().0).ok(),
            "…the very candidate Save installs"
        );

        // A Save whose candidate differs from the verified one is refused.
        model.phase = WizardPhase::Done;
        model.check = CheckStatus::Ok;
        model.origin_consent = Some(crate::ui::prompt::destination(&candidate).origin);
        model.verified_config = Some("stale".into());
        let err = app.persist_setup_completion(&model, None).unwrap_err();
        assert!(err.to_string().contains("verify again"), "{err}");
    }
}
