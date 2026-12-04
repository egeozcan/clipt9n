//! Prompt-template editor — open, update loop, and the save
//! transaction. The view (`src/ui/templates.rs`) is pure; every effect
//! lands here.

use std::path::{Path, PathBuf};

use super::atomic::{self, CommitOp, FileBaseline};
use crate::error::TranslateError;
use crate::llm::templates::{TemplateKind, Templates};
use crate::platform::Platform;
use crate::ui::conflict::FileConflict;
use crate::ui::templates::{TemplateSlot, TemplatesModel, TemplatesOutcome};

fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

impl super::ClipApp {
    /// Open the template editor seeded from the files on disk.
    /// Re-entrant: if the editor is already up, this refocuses rather
    /// than discarding whatever the user has typed.
    pub(super) fn dispatch_edit_templates(&mut self, ctx: &egui::Context) {
        if matches!(self.app_state, super::AppState::ShowingTemplates { .. }) {
            super::pure::reset_focus_loss_latch(&mut self.has_been_focused);
            self.set_window_visible(ctx, true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            crate::platform::current().activate_app();
            return;
        }

        // Open work is focused instead of replaced (`guard_open_work`).
        if self.guard_open_work(ctx, "template editor") {
            return;
        }

        let model = self.build_templates_model();

        self.app_state = super::AppState::ShowingTemplates {
            model: Box::new(model),
        };
        super::pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        crate::platform::current().activate_app();
    }

    /// The directory template overrides are resolved against — the
    /// config file's own parent, not a platform default, because
    /// `--config` can point anywhere and the loader used the same rule
    /// at startup.
    pub(super) fn config_dir(&self) -> Result<PathBuf, TranslateError> {
        self.cfg_path
            .parent()
            .map(|p| p.to_path_buf())
            .ok_or_else(|| {
                TranslateError::Template(format!(
                    "config path {} has no parent directory",
                    self.cfg_path.display()
                ))
            })
    }

    /// Seed the editor from the *files*, not from the live
    /// `Arc<Templates>`.
    ///
    /// Same reasoning as `build_glossary_model`: the files are what Save
    /// overwrites, so editing a compiled-at-startup copy would silently
    /// revert anything changed in an external editor since launch. It
    /// also means an override that fails to *read* still opens here —
    /// the built-in loads into the buffer and the banner explains, so
    /// the user can rebuild the file in-app.
    ///
    /// Note the asymmetry with `Templates::load`, which is deliberate: a
    /// file that fails to *parse* is a startup abort, but here it must
    /// still open, because fixing it is the whole point of the window.
    /// Save re-validates before writing, so nothing invalid escapes.
    pub(super) fn build_templates_model(&self) -> TemplatesModel {
        let config_dir = self.config_dir();
        let dir_display = match &config_dir {
            Ok(dir) => format!("{}/templates/", dir.display()),
            Err(_) => String::new(),
        };

        let slots = TemplateKind::all()
            .into_iter()
            .map(|kind| self.load_template_slot(&config_dir, kind))
            .collect();

        TemplatesModel {
            slots,
            dir_display,
            ..Default::default()
        }
    }

    fn configured_template_path(&self, kind: TemplateKind) -> Option<&str> {
        let cfg = &self.cfg.templates;
        let raw = match kind {
            TemplateKind::Translate => cfg.translate.as_deref(),
            TemplateKind::FixGrammar => cfg.fix_grammar.as_deref(),
            TemplateKind::Rewrite => cfg.rewrite.as_deref(),
            TemplateKind::Custom => cfg.custom.as_deref(),
        };
        raw.filter(|s| !s.is_empty())
    }

    /// One kind's slot as it is on disk now: the override file when it
    /// reads, the built-in otherwise (a missing file is the normal case,
    /// not an error), plus the baseline Save will check against.
    fn load_template_slot(
        &self,
        config_dir: &Result<PathBuf, TranslateError>,
        kind: TemplateKind,
    ) -> TemplateSlot {
        let rel_path = self
            .configured_template_path(kind)
            .map(str::to_owned)
            .unwrap_or_default();
        let built_in = kind.built_in_source().to_string();
        let mut slot = TemplateSlot {
            kind,
            source: built_in.clone(),
            original: built_in,
            rel_path: rel_path.clone(),
            load_error: None,
            baseline: FileBaseline::absent(),
            override_present: false,
            remove_override: false,
            overwrite_approved: None,
        };
        if rel_path.is_empty() {
            return slot;
        }
        let abs = match config_dir
            .as_ref()
            .map_err(|e| e.to_string())
            .and_then(|dir| {
                crate::config::resolve_confined_path(dir, &rel_path).map_err(|e| e.to_string())
            }) {
            Ok(abs) => abs,
            Err(e) => {
                slot.load_error = Some(e);
                return slot;
            }
        };
        match atomic::read_with_baseline(&abs) {
            Ok((Some(bytes), baseline)) => {
                slot.baseline = baseline;
                slot.override_present = true;
                match String::from_utf8(bytes) {
                    Ok(text) => {
                        slot.source = text.clone();
                        slot.original = text;
                    }
                    Err(e) => {
                        slot.load_error = Some(format!("reading {}: {e}", abs.display()));
                    }
                }
            }
            Ok((None, _)) => {}
            Err(e) => {
                // Unknown disk state: Save conflicts until a reload.
                slot.baseline = FileBaseline::of_bytes(b"\0unreadable", None);
                slot.override_present = true;
                slot.load_error = Some(format!("reading {}: {e}", abs.display()));
            }
        }
        slot
    }

    pub(super) fn update_showing_templates(
        &mut self,
        ui: &mut egui::Ui,
        mut model: Box<TemplatesModel>,
    ) {
        let ctx = &ui.ctx().clone();
        let native_close = self.take_native_close(ctx);
        let mut outcome = crate::ui::templates::draw(ui, &mut model);
        if native_close && outcome.is_none() {
            // Same rule as Esc: a dirty form asks first. A close while the
            // question is open keeps it open — only Discard drops edits.
            if !model.dirty() {
                outcome = Some(TemplatesOutcome::Close);
            } else {
                model.confirm_discard = true;
            }
        }
        // Every activation goes through the choke point, including those
        // that keep this view (`app/glossary.rs`).
        let outcome = outcome.filter(|_| self.execute(ctx));
        match outcome {
            Some(TemplatesOutcome::Close) => {
                tracing::info!("template editor closed — no changes written");
                self.dismiss_templates_to_idle(ctx);
            }
            Some(TemplatesOutcome::Save) => self.save_templates(ctx, model, None),
            Some(TemplatesOutcome::Conflict(action)) => {
                use crate::ui::conflict::ConflictAction;
                let Some((kind, disk)) = model.conflict.as_ref().map(|(k, c)| (*k, c.disk)) else {
                    self.app_state = super::AppState::ShowingTemplates { model };
                    return;
                };
                match action {
                    ConflictAction::Reload => {
                        // Re-read just that kind; drafts in other slots stay.
                        let config_dir = self.config_dir();
                        if let Some(slot) = model.slots.iter_mut().find(|s| s.kind == kind) {
                            *slot = self.load_template_slot(&config_dir, kind);
                        }
                        model.conflict = None;
                        model.err_msg.clear();
                        self.app_state = super::AppState::ShowingTemplates { model };
                    }
                    ConflictAction::Overwrite => {
                        self.save_templates(ctx, model, Some((kind, disk)));
                    }
                    // Only offered for an unparseable config.toml.
                    ConflictAction::OpenFile => {
                        self.app_state = super::AppState::ShowingTemplates { model };
                    }
                    ConflictAction::CopyMine => {
                        let draft = model
                            .slots
                            .iter()
                            .find(|s| s.kind == kind)
                            .map(|s| s.source.clone())
                            .unwrap_or_default();
                        let note = match self.copy_to_clipboard(&draft) {
                            Ok(()) => "Your version was copied to the clipboard.".to_string(),
                            Err(e) => format!("Couldn't copy: {e}"),
                        };
                        if let Some((_, c)) = model.conflict.as_mut() {
                            c.note = Some(note);
                        }
                        self.app_state = super::AppState::ShowingTemplates { model };
                    }
                }
            }
            None => {
                self.app_state = super::AppState::ShowingTemplates { model };
            }
        }
    }

    /// Save and route the result: close when everything saved, otherwise
    /// stay with the unsaved drafts, the error line and (for an external
    /// edit) the conflict banner.
    fn save_templates(
        &mut self,
        ctx: &egui::Context,
        mut model: Box<TemplatesModel>,
        over: Option<(TemplateKind, FileBaseline)>,
    ) {
        let platform = crate::platform::current();
        match self.apply_templates_with(&mut model, over, &platform) {
            Ok(customized) => {
                tracing::info!(customized, "templates saved and activated");
                self.dismiss_templates_to_idle(ctx);
            }
            Err(e) => {
                tracing::warn!(error = %e, "template save incomplete");
                model.err_msg = e.to_string();
                self.app_state = super::AppState::ShowingTemplates { model };
            }
        }
    }

    #[cfg(test)]
    fn apply_templates(&mut self, model: &mut TemplatesModel) -> Result<usize, TranslateError> {
        self.apply_templates_with(model, None, &crate::platform::current())
    }

    /// Commit the changed working copies. Returns the number of kinds
    /// that have an override file after the save.
    ///
    /// Only slots changed in this session are touched; an untouched
    /// override is left byte-for-byte alone. Each write/remove goes
    /// through `atomic::commit` against the slot's baseline (or, for
    /// `over`, against the disk version the conflict banner showed).
    ///
    /// **Partial-failure contract** (plan §4.10): every changed file is
    /// validated and preflighted (conflict check + writable parent)
    /// before the first write, so the common failures abort with disk
    /// untouched. If a later write still fails, the kinds already saved
    /// keep their new files, get fresh baselines and are activated
    /// individually; the error names what was and wasn't saved, and the
    /// unsaved drafts stay in the editor.
    fn apply_templates_with<P: Platform + ?Sized>(
        &mut self,
        model: &mut TemplatesModel,
        over: Option<(TemplateKind, FileBaseline)>,
        platform: &P,
    ) -> Result<usize, TranslateError> {
        let config_dir = self.config_dir()?;
        // Overwrite approvals are per file and kept until that file saves
        // (or reloads): approving B must not forget A's.
        if let Some((kind, disk)) = over {
            if let Some(slot) = model.slots.iter_mut().find(|s| s.kind == kind) {
                slot.overwrite_approved = Some(disk);
            }
        }

        // Phase 1 — resolve and validate. Nothing has been written yet.
        struct Planned {
            index: usize,
            abs: PathBuf,
            baseline: FileBaseline,
            /// `None` means "remove the override".
            contents: Option<String>,
        }
        // Kinds that share one override file can't be saved: the write
        // would change every kind using it on disk while only the edited
        // kind's live prompt follows (the others change at restart).
        let resolved: Vec<Option<PathBuf>> = model
            .slots
            .iter()
            .map(|slot| {
                (!slot.rel_path.trim().is_empty())
                    .then(|| crate::config::resolve_confined_path(&config_dir, &slot.rel_path).ok())
                    .flatten()
            })
            .collect();
        for (index, slot) in model.slots.iter().enumerate() {
            if slot.read_only() || !slot.changed() {
                continue;
            }
            let Some(abs) = &resolved[index] else {
                continue;
            };
            let sharing: Vec<&str> = model
                .slots
                .iter()
                .zip(&resolved)
                .enumerate()
                .filter(|(other, (_, path))| *other != index && path.as_ref() == Some(abs))
                .map(|(_, (other, _))| other.kind.label())
                .collect();
            if !sharing.is_empty() {
                return Err(TranslateError::Template(format!(
                    "{} and {} use the same file ({}); give each kind its own file in \
                     [templates] in config.toml, then Save again. Nothing was saved.",
                    slot.kind.label(),
                    sharing.join(", "),
                    slot.rel_path
                )));
            }
        }

        let mut plan = Vec::new();
        for (index, slot) in model.slots.iter().enumerate() {
            if slot.read_only() || !slot.changed() {
                continue;
            }
            let abs = crate::config::resolve_confined_path(&config_dir, &slot.rel_path)?;
            // Re-checked against the disk in phase 2 like any baseline.
            let baseline = slot.overwrite_approved.unwrap_or(slot.baseline);
            let contents = if slot.customized() {
                crate::llm::templates::validate_template_source(&slot.source, &abs, slot.kind)?;
                Some(slot.source.clone())
            } else {
                None
            };
            plan.push(Planned {
                index,
                abs,
                baseline,
                contents,
            });
        }

        // Phase 2 — preflight every file before the first write.
        for step in &plan {
            let disk = atomic::current_baseline(&step.abs).map_err(|e| {
                TranslateError::Template(format!("reading {}: {e}", step.abs.display()))
            })?;
            if !disk.same_content(&step.baseline) {
                let kind = model.slots[step.index].kind;
                model.conflict = Some((kind, FileConflict::new(disk, file_label(&step.abs))));
                return Err(TranslateError::FileConflict(step.abs.display().to_string()));
            }
            // Writes and removes alike replace a directory entry, so both
            // need a writable parent. A remove of a file that isn't there
            // touches nothing.
            if step.contents.is_some() || disk.exists() {
                let parent = step.abs.parent().ok_or_else(|| {
                    TranslateError::Template(format!("{} has no parent", step.abs.display()))
                })?;
                if step.contents.is_some() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        TranslateError::Template(format!("creating {}: {e}", parent.display()))
                    })?;
                }
                preflight_writable_dir(parent)?;
            }
        }

        // Phase 3 — apply, activating each saved kind as it lands.
        let mut saved: Vec<TemplateKind> = Vec::new();
        let mut failure: Option<(TemplateKind, TranslateError)> = None;
        let mut live = (*self.templates).clone();
        for step in &plan {
            let kind = model.slots[step.index].kind;
            let op = match &step.contents {
                Some(contents) => CommitOp::Write(contents.as_bytes()),
                None => CommitOp::Remove,
            };
            match atomic::commit(&step.abs, &step.baseline, op, platform) {
                Ok(committed) => {
                    if let Err(e) = committed.dir_sync {
                        tracing::warn!(path = %step.abs.display(), error = %e, "directory sync after template save failed");
                    }
                    let baseline = committed.baseline;
                    let slot = &mut model.slots[step.index];
                    slot.baseline = baseline;
                    slot.original = slot.source.clone();
                    slot.override_present = baseline.exists();
                    slot.remove_override = false;
                    slot.overwrite_approved = None;
                    slot.load_error = None;
                    let active = step
                        .contents
                        .as_deref()
                        .unwrap_or_else(|| kind.built_in_source());
                    live = live.with_source(kind, active, &step.abs)?;
                    saved.push(kind);
                    tracing::info!(path = %step.abs.display(), kind = kind.name(), "template saved");
                }
                Err(e) => {
                    if let atomic::CommitError::Conflict { disk } = &e {
                        model.conflict =
                            Some((kind, FileConflict::new(*disk, file_label(&step.abs))));
                    }
                    let e = e.into_translate(&step.abs, TranslateError::Template);
                    failure = Some((kind, e));
                    break;
                }
            }
        }
        // In-flight translations keep the Arc they cloned at dispatch
        // (`start_translation`), so a request already running finishes
        // against the templates it started with.
        self.templates = std::sync::Arc::new(live);

        if let Some((failed_kind, error)) = failure {
            let unsaved: Vec<&str> = model
                .slots
                .iter()
                .filter(|s| s.changed() && !s.read_only())
                .map(|s| s.kind.label())
                .collect();
            let saved: Vec<&str> = saved.iter().map(|k| k.label()).collect();
            let saved_line = if saved.is_empty() {
                "Nothing was saved".to_string()
            } else {
                format!("Saved: {}", saved.join(", "))
            };
            return Err(TranslateError::Template(format!(
                "{} failed ({error}). {saved_line}; not saved: {}.",
                failed_kind.label(),
                unsaved.join(", ")
            )));
        }
        model.conflict = None;
        Ok(model.slots.iter().filter(|s| s.override_present).count())
    }

    /// Re-read the override files and swap the live `Templates`, for
    /// edits made outside the app.
    ///
    /// The editor's Save already does this as its last step, so this
    /// exists for the "Open config folder, edit `translate.j2` in vim"
    /// workflow — which before this had no path short of a restart,
    /// because templates are not on the SIGHUP reload that the glossary
    /// gets.
    ///
    /// Graceful where startup is strict: a file that fails to parse
    /// keeps the previous templates and logs, rather than aborting.
    /// Startup can afford to refuse because nothing is running yet; here
    /// there is a working set to fall back to, and dropping the user's
    /// session over a typo in a file they can fix would be the worse
    /// trade.
    /// The template set a config commit must publish together with the
    /// config: `None` when `[templates]` is unchanged, else the set loaded
    /// and validated from the new paths — *before* anything is written, so
    /// a path that doesn't load refuses the save instead of leaving the
    /// config pointing at files the running templates don't reflect.
    pub(super) fn templates_for_commit(
        &self,
        config_dir: &std::path::Path,
        new: &crate::config::TemplatesConfig,
    ) -> Result<Option<std::sync::Arc<Templates>>, TranslateError> {
        if toml::to_string(new).ok() == toml::to_string(&self.cfg.templates).ok() {
            return Ok(None);
        }
        Templates::load(config_dir, new)
            .map(|t| Some(std::sync::Arc::new(t)))
            .map_err(|e| {
                TranslateError::Config(format!(
                    "the prompt templates named in config.toml don't load ({e}); fix                      [templates] or the files, then Save again"
                ))
            })
    }

    pub(super) fn dispatch_reload_templates(&mut self) {
        let config_dir = match self.config_dir() {
            Ok(dir) => dir,
            Err(e) => {
                tracing::warn!(error = %e, "template reload failed; keeping previous templates");
                return;
            }
        };
        match Templates::load(&config_dir, &self.cfg.templates) {
            Ok(fresh) => {
                self.templates = std::sync::Arc::new(fresh);
                tracing::info!(dir = %config_dir.display(), "templates reloaded");
            }
            Err(e) => {
                tracing::warn!(error = %e, "template reload failed; keeping previous templates");
            }
        }
    }

    fn dismiss_templates_to_idle(&mut self, ctx: &egui::Context) {
        // No resize here: the editor keeps its (user-resized) size while
        // hidden; the next transient state sends its own size and chrome
        // (`app/window.rs`).
        self.app_state = super::AppState::Idle;
        self.set_window_visible(ctx, false);
    }
}

/// Whether entries can be created and removed in `dir`: the permission
/// bits, then a real probe file (ACLs, read-only mounts, sandboxing).
fn preflight_writable_dir(dir: &std::path::Path) -> Result<(), TranslateError> {
    let not_writable = |detail: String| {
        TranslateError::Template(format!("{} is not writable{detail}", dir.display()))
    };
    let readonly = std::fs::metadata(dir)
        .map(|m| m.permissions().readonly())
        .unwrap_or(false);
    if readonly {
        return Err(not_writable(String::new()));
    }
    let nonce: u64 = rand::random();
    let probe = dir.join(format!(
        ".clipt9n-preflight-{}-{nonce:016x}",
        std::process::id()
    ));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            std::fs::remove_file(&probe).map_err(|e| not_writable(format!(" ({e})")))
        }
        Err(e) => Err(not_writable(format!(" ({e})"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::test_app;

    /// A `ClipApp` rooted in a fresh config dir, plus that dir.
    fn app_in_dir() -> (tempfile::TempDir, crate::app::ClipApp) {
        let dir = tempfile::tempdir().unwrap();
        let app = test_app(dir.path().join("glossary.toml"));
        (dir, app)
    }

    fn write_override(dir: &tempfile::TempDir, kind: TemplateKind, body: &str) {
        let path = dir.path().join("templates");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join(format!("{}.j2", kind.name())), body).unwrap();
    }

    fn slot(model: &TemplatesModel, kind: TemplateKind) -> &TemplateSlot {
        model.slots.iter().find(|s| s.kind == kind).unwrap()
    }

    #[test]
    fn a_config_dir_without_overrides_seeds_every_slot_from_the_built_ins() {
        let (_dir, app) = app_in_dir();
        let model = app.build_templates_model();
        assert_eq!(model.slots.len(), 4);
        for s in &model.slots {
            assert_eq!(s.source, s.kind.built_in_source());
            assert!(!s.customized(), "{} should be default", s.kind.name());
            assert!(s.load_error.is_none());
            assert!(!s.read_only());
        }
        assert!(!model.dirty());
    }

    #[test]
    fn an_existing_override_seeds_that_slot_from_the_file() {
        let (dir, app) = app_in_dir();
        write_override(
            &dir,
            TemplateKind::Rewrite,
            "Rewritten {{ glossary_block }}",
        );
        let model = app.build_templates_model();
        assert_eq!(
            slot(&model, TemplateKind::Rewrite).source,
            "Rewritten {{ glossary_block }}"
        );
        assert!(slot(&model, TemplateKind::Rewrite).customized());
        // Untouched kinds still come from the binary.
        assert!(!slot(&model, TemplateKind::Custom).customized());
        assert!(!model.dirty());
    }

    /// The counterpart to `Templates::load` aborting startup: a file the
    /// loader would reject must still open here, or the editor cannot be
    /// the way out of a broken template.
    #[test]
    fn a_malformed_override_still_opens_in_the_editor() {
        let (dir, app) = app_in_dir();
        write_override(&dir, TemplateKind::Translate, "{{ unclosed ");
        let model = app.build_templates_model();
        let s = slot(&model, TemplateKind::Translate);
        assert_eq!(s.source, "{{ unclosed ");
        assert!(s.load_error.is_none(), "unreadable != unparseable");
    }

    #[test]
    fn an_empty_configured_path_makes_the_slot_read_only() {
        let (_dir, mut app) = app_in_dir();
        app.cfg.templates.translate = Some(String::new());
        let model = app.build_templates_model();
        assert!(slot(&model, TemplateKind::Translate).read_only());
        assert!(!slot(&model, TemplateKind::Rewrite).read_only());
    }

    #[test]
    fn saving_a_customized_slot_writes_the_file_and_swaps_the_live_templates() {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        let index = model
            .slots
            .iter()
            .position(|s| s.kind == TemplateKind::Custom)
            .unwrap();
        model.slots[index].source = "Do this: {{ user_instruction }}".into();

        let count = app.apply_templates(&mut model).unwrap();
        assert_eq!(count, 1, "only the custom slot should have a file");

        let written = std::fs::read_to_string(dir.path().join("templates/custom.j2")).unwrap();
        assert_eq!(written, "Do this: {{ user_instruction }}");

        // The live templates reflect the new source, not the built-in.
        let rendered = crate::llm::templates::render(
            &app.templates,
            TemplateKind::Custom,
            &crate::llm::templates::TemplateContext::for_custom("shout", ""),
        )
        .unwrap();
        assert_eq!(rendered, "Do this: shout");
    }

    #[test]
    fn an_invalid_template_is_rejected_before_anything_is_written() {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        model.slots[0].source = "Hello {{ nonexistent_variable }}".into();

        let err = app.apply_templates(&mut model).unwrap_err();
        assert!(
            matches!(err, TranslateError::Template(_)),
            "expected a template error, got {err:?}"
        );
        assert!(
            !dir.path().join("templates/translate.j2").exists(),
            "a rejected save must not write"
        );
    }

    /// The rejection must be all-or-nothing across the four kinds, not
    /// just for the offending one.
    #[test]
    fn one_invalid_template_blocks_the_other_slots_writes() {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        // A valid edit ordered before the invalid one.
        model.slots[0].source = "Translate to {{ target_language }} please".into();
        model.slots[1].source = "{% for x in %}".into();

        assert!(app.apply_templates(&mut model).is_err());
        assert!(!dir.path().join("templates/translate.j2").exists());
        assert!(!dir.path().join("templates/fix_grammar.j2").exists());
    }

    #[test]
    fn resetting_to_the_built_in_removes_the_override_file() {
        let (dir, mut app) = app_in_dir();
        write_override(&dir, TemplateKind::Rewrite, "Custom rewrite");
        let mut model = app.build_templates_model();
        let index = model
            .slots
            .iter()
            .position(|s| s.kind == TemplateKind::Rewrite)
            .unwrap();
        // What the "Reset to default" button does.
        model.slots[index].reset_to_default();

        let count = app.apply_templates(&mut model).unwrap();
        assert_eq!(count, 0);
        assert!(
            !dir.path().join("templates/rewrite.j2").exists(),
            "override should be deleted, not rewritten"
        );
        // And the live templates fall back to the built-in.
        let rendered = crate::llm::templates::render(
            &app.templates,
            TemplateKind::Rewrite,
            &crate::llm::templates::TemplateContext::for_rewrite(""),
        )
        .unwrap();
        assert!(rendered.contains("MAY restructure sentences"));
    }

    #[test]
    fn saving_an_untouched_model_is_a_no_op_that_leaves_no_files() {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        assert_eq!(app.apply_templates(&mut model).unwrap(), 0);
        assert!(!dir.path().join("templates").join("translate.j2").exists());
    }

    #[test]
    fn a_read_only_slot_is_never_written_even_when_its_buffer_differs() {
        let (dir, mut app) = app_in_dir();
        app.cfg.templates.translate = Some(String::new());
        let mut model = app.build_templates_model();
        model.slots[0].source = "should not reach disk".into();

        app.apply_templates(&mut model).unwrap();
        assert!(!dir.path().join("templates/translate.j2").exists());
    }

    #[test]
    fn a_saved_override_survives_a_reload_through_the_startup_loader() {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        model.slots[0].source = "To {{ target_language }}!".into();
        app.apply_templates(&mut model).unwrap();

        // Exactly what main.rs does at launch.
        let reloaded = Templates::load(dir.path(), &app.cfg.templates).unwrap();
        let rendered = crate::llm::templates::render(
            &reloaded,
            TemplateKind::Translate,
            &crate::llm::templates::TemplateContext::for_translate("Turkish", ""),
        )
        .unwrap();
        assert_eq!(rendered, "To Turkish!");
    }

    // ---- reload ----

    #[test]
    fn reload_picks_up_a_file_edited_outside_the_app() {
        let (dir, mut app) = app_in_dir();
        write_override(&dir, TemplateKind::Rewrite, "Externally edited");

        app.dispatch_reload_templates();

        let rendered = crate::llm::templates::render(
            &app.templates,
            TemplateKind::Rewrite,
            &crate::llm::templates::TemplateContext::for_rewrite(""),
        )
        .unwrap();
        assert_eq!(rendered, "Externally edited");
    }

    /// Startup aborts on a malformed override; a reload must not, or a
    /// typo in an external editor would take the running session with
    /// it.
    #[test]
    fn a_malformed_file_leaves_the_previous_templates_running() {
        let (dir, mut app) = app_in_dir();
        write_override(&dir, TemplateKind::Rewrite, "Good {{ glossary_block }}");
        app.dispatch_reload_templates();

        write_override(&dir, TemplateKind::Rewrite, "{{ broken ");
        app.dispatch_reload_templates();

        let rendered = crate::llm::templates::render(
            &app.templates,
            TemplateKind::Rewrite,
            &crate::llm::templates::TemplateContext::for_rewrite(""),
        )
        .unwrap();
        assert_eq!(rendered.trim(), "Good", "the good template must survive");
    }

    // ---- summon guards ----

    /// An editor session with one unsaved edit in it.
    fn app_with_open_editor() -> (tempfile::TempDir, crate::app::ClipApp) {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        model.slots[0].source.push_str("\nunsaved work");
        assert!(model.dirty());
        app.app_state = crate::app::AppState::ShowingTemplates {
            model: Box::new(model),
        };
        (dir, app)
    }

    fn still_editing(app: &crate::app::ClipApp) -> bool {
        match &app.app_state {
            crate::app::AppState::ShowingTemplates { model } => model.dirty(),
            _ => false,
        }
    }

    #[test]
    fn reopening_the_editor_keeps_the_session_it_already_has() {
        let (_dir, mut app) = app_with_open_editor();
        app.dispatch_edit_templates(&egui::Context::default());
        assert!(
            still_editing(&app),
            "a second Edit prompt templates… should refocus, not reseed from disk"
        );
    }

    #[test]
    fn opening_settings_does_not_clobber_the_open_template_editor() {
        let (_dir, mut app) = app_with_open_editor();
        app.dispatch_open_settings(&egui::Context::default());
        assert!(
            still_editing(&app),
            "the settings editor must not replace unsaved template edits"
        );
    }

    #[test]
    fn rerunning_the_wizard_does_not_clobber_the_open_template_editor() {
        let (_dir, mut app) = app_with_open_editor();
        app.dispatch_rerun_wizard(&egui::Context::default());
        assert!(
            still_editing(&app),
            "the wizard has no stake in the templates; it must not discard these edits"
        );
    }

    #[test]
    fn the_glossary_editor_does_not_clobber_the_open_template_editor() {
        let (_dir, mut app) = app_with_open_editor();
        app.dispatch_edit_glossary(&egui::Context::default());
        assert!(still_editing(&app));
    }

    /// The mirror of the above: an open glossary editor holds typed work
    /// too, so the template editor must refuse from there.
    #[test]
    fn the_template_editor_does_not_clobber_an_open_glossary_editor() {
        let (_dir, mut app) = app_in_dir();
        let mut glossary = app.build_glossary_model();
        glossary.entries.push(crate::glossary::GlossaryEntry {
            source: "unsaved".into(),
            target: "work".into(),
            languages: vec!["*".into()],
            note: None,
        });
        app.app_state = crate::app::AppState::ShowingGlossary { model: glossary };

        app.dispatch_edit_templates(&egui::Context::default());

        assert!(
            matches!(
                &app.app_state,
                crate::app::AppState::ShowingGlossary { model } if model.dirty()
            ),
            "unsaved glossary entries must survive a template-editor request"
        );
    }

    #[test]
    fn a_path_escaping_the_config_dir_is_rejected() {
        let (_dir, mut app) = app_in_dir();
        app.cfg.templates.custom = Some("../escape.j2".into());
        let mut model = app.build_templates_model();
        let index = model
            .slots
            .iter()
            .position(|s| s.kind == TemplateKind::Custom)
            .unwrap();
        model.slots[index].source = "escaped {{ user_instruction }}".into();

        let err = app.apply_templates(&mut model).unwrap_err();
        assert!(
            err.to_string().contains("outside"),
            "expected a confinement error, got {err}"
        );
    }

    // ---- B18: external edits and the partial-failure contract ----

    fn index_of(model: &TemplatesModel, kind: TemplateKind) -> usize {
        model.slots.iter().position(|s| s.kind == kind).unwrap()
    }

    #[test]
    fn an_untouched_override_is_left_byte_for_byte_alone() {
        let (dir, mut app) = app_in_dir();
        write_override(&dir, TemplateKind::Rewrite, "Mine {{ glossary_block }}");
        let mut model = app.build_templates_model();
        // External edit to the untouched kind after open — not a conflict,
        // because Save doesn't touch it.
        write_override(&dir, TemplateKind::Rewrite, "Theirs {{ glossary_block }}");
        let i = index_of(&model, TemplateKind::Custom);
        model.slots[i].source = "Do {{ user_instruction }}".into();
        app.apply_templates(&mut model).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("templates/rewrite.j2")).unwrap(),
            "Theirs {{ glossary_block }}"
        );
    }

    #[test]
    fn reset_removes_an_override_whose_bytes_equal_the_built_in() {
        let (dir, mut app) = app_in_dir();
        write_override(
            &dir,
            TemplateKind::Rewrite,
            TemplateKind::Rewrite.built_in_source(),
        );
        let mut model = app.build_templates_model();
        let i = index_of(&model, TemplateKind::Rewrite);
        assert!(model.slots[i].override_present);
        assert!(!model.dirty());
        model.slots[i].reset_to_default();
        assert!(model.dirty(), "Reset of a present override is a change");
        app.apply_templates(&mut model).unwrap();
        assert!(!dir.path().join("templates/rewrite.j2").exists());
    }

    #[test]
    fn an_external_edit_before_open_is_what_the_editor_loads() {
        let (dir, mut app) = app_in_dir();
        write_override(&dir, TemplateKind::Custom, "Before {{ user_instruction }}");
        let mut model = app.build_templates_model();
        let i = index_of(&model, TemplateKind::Custom);
        assert_eq!(model.slots[i].source, "Before {{ user_instruction }}");
        model.slots[i].source.push_str(" edited");
        app.apply_templates(&mut model).unwrap();
        assert!(
            std::fs::read_to_string(dir.path().join("templates/custom.j2"))
                .unwrap()
                .ends_with("edited")
        );
    }

    #[test]
    fn an_external_edit_after_open_blocks_every_write_and_keeps_drafts() {
        let (dir, mut app) = app_in_dir();
        write_override(&dir, TemplateKind::Custom, "Loaded {{ user_instruction }}");
        let mut model = app.build_templates_model();
        let t = index_of(&model, TemplateKind::Translate);
        model.slots[t].source = "To {{ target_language }}".into();
        let i = index_of(&model, TemplateKind::Custom);
        model.slots[i].source = "Mine {{ user_instruction }}".into();
        write_override(&dir, TemplateKind::Custom, "Theirs {{ user_instruction }}");

        let err = app.apply_templates(&mut model).unwrap_err();
        assert!(matches!(err, TranslateError::FileConflict(_)), "{err:?}");
        // Preflight: nothing at all was written.
        assert!(!dir.path().join("templates/translate.j2").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("templates/custom.j2")).unwrap(),
            "Theirs {{ user_instruction }}"
        );
        assert_eq!(model.slots[i].source, "Mine {{ user_instruction }}");
        assert_eq!(model.conflict.as_ref().unwrap().0, TemplateKind::Custom);

        // Overwrite targets exactly the disk version the banner showed.
        let seen = model.conflict.as_ref().unwrap().1.disk;
        app.apply_templates_with(
            &mut model,
            Some((TemplateKind::Custom, seen)),
            &crate::platform::current(),
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("templates/custom.j2")).unwrap(),
            "Mine {{ user_instruction }}"
        );
        assert!(model.conflict.is_none());
    }

    /// Round-5 finding: with two conflicting files, Overwrite on A found
    /// B; Overwrite on B forgot A's approval and found A again — neither
    /// could ever be saved.
    #[test]
    fn two_conflicting_templates_can_both_be_overwritten() {
        let (dir, mut app) = app_in_dir();
        write_override(
            &dir,
            TemplateKind::Translate,
            "Loaded {{ target_language }}",
        );
        write_override(&dir, TemplateKind::Custom, "Loaded {{ user_instruction }}");
        let mut model = app.build_templates_model();
        let t = index_of(&model, TemplateKind::Translate);
        let c = index_of(&model, TemplateKind::Custom);
        model.slots[t].source = "Mine {{ target_language }}".into();
        model.slots[c].source = "Mine {{ user_instruction }}".into();
        write_override(
            &dir,
            TemplateKind::Translate,
            "Theirs {{ target_language }}",
        );
        write_override(&dir, TemplateKind::Custom, "Theirs {{ user_instruction }}");
        let platform = crate::platform::current();

        let mut conflicts = Vec::new();
        let mut over = None;
        let saved = loop {
            match app.apply_templates_with(&mut model, over, &platform) {
                Ok(_) => break true,
                Err(TranslateError::FileConflict(_)) => {
                    let (kind, conflict) = model.conflict.as_ref().unwrap();
                    conflicts.push(*kind);
                    if conflicts.len() > 4 {
                        break false;
                    }
                    over = Some((*kind, conflict.disk));
                }
                Err(e) => panic!("{e}"),
            }
        };
        assert!(saved, "Overwrite bounced between files: {conflicts:?}");
        assert_eq!(conflicts.len(), 2, "each file asked once: {conflicts:?}");
        for kind in [TemplateKind::Translate, TemplateKind::Custom] {
            let text = std::fs::read_to_string(dir.path().join(kind.default_rel_path())).unwrap();
            assert!(text.starts_with("Mine"), "{kind:?}: {text}");
        }

        // An approval covers exactly the version seen: a later external
        // edit to an approved file asks again.
        model.slots[t].source = "Mine again {{ target_language }}".into();
        model.slots[c].source = "Mine again {{ user_instruction }}".into();
        write_override(
            &dir,
            TemplateKind::Translate,
            "Theirs 2 {{ target_language }}",
        );
        write_override(
            &dir,
            TemplateKind::Custom,
            "Theirs 2 {{ user_instruction }}",
        );
        let err = app.apply_templates(&mut model).unwrap_err();
        assert!(matches!(err, TranslateError::FileConflict(_)));
        let (kind, conflict) = model.conflict.clone().unwrap();
        let k = index_of(&model, kind);
        model.slots[k].overwrite_approved = Some(conflict.disk);
        write_override(
            &dir,
            kind,
            "Theirs 3 {{ target_language }}{{ user_instruction }}",
        );
        let err = app.apply_templates(&mut model).unwrap_err();
        assert!(matches!(err, TranslateError::FileConflict(_)), "re-checked");
        assert_eq!(model.conflict.as_ref().unwrap().0, kind);
    }

    #[test]
    fn an_external_edit_between_two_renames_saves_the_first_and_keeps_the_second() {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        let t = index_of(&model, TemplateKind::Translate);
        let c = index_of(&model, TemplateKind::Custom);
        model.slots[t].source = "To {{ target_language }}!".into();
        model.slots[c].source = "Mine {{ user_instruction }}".into();

        // Another program saves custom.j2 while translate.j2 is renamed.
        let custom_path = dir.path().join("templates/custom.j2");
        let platform = crate::app::atomic::tests::HookPlatform::default();
        *platform.before_replace.borrow_mut() = Some(Box::new(move |n| {
            if n == 0 {
                std::fs::write(&custom_path, "Theirs {{ user_instruction }}").unwrap();
            }
        }));

        let err = app
            .apply_templates_with(&mut model, None, &platform)
            .unwrap_err();
        let message = err.to_string();
        assert!(message.contains("Saved: Translate"), "{message}");
        assert!(message.contains("not saved: Custom"), "{message}");
        // First kind saved, baselined and activated individually.
        assert!(!model.slots[t].changed());
        let rendered = crate::llm::templates::render(
            &app.templates,
            TemplateKind::Translate,
            &crate::llm::templates::TemplateContext::for_translate("Turkish", ""),
        )
        .unwrap();
        assert_eq!(rendered, "To Turkish!");
        // Second kind: their bytes on disk, my draft in the editor.
        assert_eq!(
            std::fs::read_to_string(dir.path().join("templates/custom.j2")).unwrap(),
            "Theirs {{ user_instruction }}"
        );
        assert_eq!(model.slots[c].source, "Mine {{ user_instruction }}");
        assert!(model.slots[c].changed());
        assert_eq!(model.conflict.as_ref().unwrap().0, TemplateKind::Custom);
    }

    /// Finding: Reset (a remove) skipped the writable-parent preflight, so
    /// an earlier kind was saved and activated before the remove failed —
    /// a failure detectable before the first write.
    // A read-only directory attribute does not stop file creation on Windows.
    #[cfg_attr(not(unix), ignore = "directory permissions are Unix-only")]
    #[test]
    fn a_reset_in_a_read_only_directory_fails_before_anything_is_written() {
        let (dir, mut app) = app_in_dir();
        let locked = dir.path().join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("rewrite.j2"), "Custom rewrite").unwrap();
        app.cfg.templates.rewrite = Some("locked/rewrite.j2".into());
        let mut model = app.build_templates_model();
        let t = index_of(&model, TemplateKind::Translate);
        let r = index_of(&model, TemplateKind::Rewrite);
        assert!(t < r, "the write is planned before the reset");
        model.slots[t].source = "To {{ target_language }}!".into();
        model.slots[r].reset_to_default();
        let original = std::fs::metadata(&locked).unwrap().permissions();
        let mut read_only = original.clone();
        read_only.set_readonly(true);
        std::fs::set_permissions(&locked, read_only).unwrap();

        let err = app.apply_templates(&mut model);
        std::fs::set_permissions(&locked, original).unwrap();
        let err = err.unwrap_err().to_string();
        assert!(err.contains("not writable"), "{err}");
        assert!(
            !dir.path().join("templates/translate.j2").exists(),
            "nothing written before the failure"
        );
        assert!(model.slots[t].changed(), "the draft is kept");
        assert!(locked.join("rewrite.j2").exists());
    }

    #[test]
    fn a_second_save_in_one_session_uses_the_committed_baseline() {
        let (dir, mut app) = app_in_dir();
        let mut model = app.build_templates_model();
        let i = index_of(&model, TemplateKind::Custom);
        model.slots[i].source = "One {{ user_instruction }}".into();
        app.apply_templates(&mut model).unwrap();
        model.slots[i].source = "Two {{ user_instruction }}".into();
        app.apply_templates(&mut model).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("templates/custom.j2")).unwrap(),
            "Two {{ user_instruction }}"
        );
    }

    /// Review round 6: Fix grammar and Rewrite pointed at one file; an
    /// edit to Fix grammar replaced the shared file but updated only the
    /// live Fix grammar prompt, so Rewrite changed only after a restart.
    #[test]
    fn kinds_sharing_one_file_refuse_the_save_before_writing() {
        let (dir, mut app) = app_in_dir();
        std::fs::create_dir_all(dir.path().join("templates")).unwrap();
        std::fs::write(
            dir.path().join("templates/shared.j2"),
            "Shared {{ glossary_block }}",
        )
        .unwrap();
        app.cfg.templates.fix_grammar = Some("templates/shared.j2".into());
        app.cfg.templates.rewrite = Some("./templates/shared.j2".into());
        let mut model = app.build_templates_model();
        let f = index_of(&model, TemplateKind::FixGrammar);
        model.slots[f].source = "Fixed {{ glossary_block }}".into();

        let err = app.apply_templates(&mut model).unwrap_err().to_string();
        assert!(err.contains("same file"), "{err}");
        assert!(err.contains("Rewrite"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("templates/shared.j2")).unwrap(),
            "Shared {{ glossary_block }}",
            "nothing written"
        );
        assert!(model.slots[f].changed(), "the draft is kept");
    }
}
