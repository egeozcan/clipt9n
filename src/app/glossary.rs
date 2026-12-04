//! Glossary editor — open, update loop, and the save transaction.
//! The view (`src/ui/glossary.rs`) is pure; every effect lands here.

use crate::error::TranslateError;
use crate::glossary::Glossary;
use crate::platform::Platform;
use crate::ui::glossary::{GlossaryModel, GlossaryOutcome};

impl super::ClipApp {
    /// Open the structured glossary editor seeded from the file on
    /// disk. Re-entrant: if the editor is already up, this refocuses
    /// rather than discarding whatever the user has typed.
    pub(super) fn dispatch_edit_glossary(&mut self, ctx: &egui::Context) {
        if matches!(self.app_state, super::AppState::ShowingGlossary { .. }) {
            super::pure::reset_focus_loss_latch(&mut self.has_been_focused);
            self.set_window_visible(ctx, true);
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            crate::platform::current().activate_app();
            return;
        }

        // Open work is focused instead of replaced (`guard_open_work`).
        if self.guard_open_work(ctx, "glossary editor") {
            return;
        }

        let model = self.build_glossary_model();

        self.app_state = super::AppState::ShowingGlossary { model };
        super::pure::reset_focus_loss_latch(&mut self.has_been_focused);
        self.set_window_visible(ctx, true);
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        crate::platform::current().activate_app();
    }

    /// Seed the editor from the *file*, not from the live in-memory
    /// `Glossary`.
    ///
    /// Two reasons. The file is the thing Save overwrites, so editing a
    /// stale in-memory copy would silently revert edits made in an
    /// external editor since startup. And reading the raw text is what
    /// lets a malformed file still open here — the user can rebuild it
    /// in-app instead of being locked out by their own typo, which is
    /// most of the value of this window given the `GlossaryMalformed`
    /// tray warning points at exactly that state.
    pub(super) fn build_glossary_model(&self) -> GlossaryModel {
        let path_display = self.glossary_path.display().to_string();
        // Bytes and baseline come from the same read, so Save refuses to
        // replace anything but exactly what this editor shows.
        let (bytes, baseline) = match super::atomic::read_with_baseline(&self.glossary_path) {
            // A missing file is the normal first-run case: the editor
            // opens empty and Save creates it.
            Ok(read) => read,
            Err(e) => {
                return GlossaryModel {
                    path_display,
                    load_error: Some(format!("reading {}: {e}", self.glossary_path.display())),
                    // Unknown disk state: any save conflicts until reload.
                    baseline: super::atomic::FileBaseline::of_bytes(b"\0unreadable", None),
                    ..Default::default()
                };
            }
        };
        // Strict, like the runtime loader: bytes that aren't UTF-8 (a
        // legacy encoding from another editor) go to the recovery banner
        // instead of being "fixed" with U+FFFD and saved back damaged.
        let raw = match String::from_utf8(bytes.unwrap_or_default()) {
            Ok(raw) => raw,
            Err(e) => {
                return GlossaryModel {
                    path_display,
                    load_error: Some(format!(
                        "{} isn't valid UTF-8 (invalid byte at offset {}); save it as UTF-8 \
                         in a text editor, or replace it with the entries below",
                        self.glossary_path.display(),
                        e.utf8_error().valid_up_to()
                    )),
                    baseline,
                    ..Default::default()
                };
            }
        };

        let comments_will_be_dropped = crate::glossary::contains_comments(&raw);
        match Glossary::load_str(&raw) {
            Ok(glossary) => {
                let entries = glossary.entries().to_vec();
                GlossaryModel {
                    original: entries.clone(),
                    entries,
                    path_display,
                    comments_will_be_dropped,
                    baseline,
                    ..Default::default()
                }
            }
            Err(e) => GlossaryModel {
                path_display,
                // Not `comments_will_be_dropped`: the file is being
                // replaced wholesale either way, and the load error
                // banner already says so. Two banners would bury it.
                load_error: Some(e.to_string()),
                baseline,
                ..Default::default()
            },
        }
    }

    pub(super) fn update_showing_glossary(&mut self, ui: &mut egui::Ui, mut model: GlossaryModel) {
        let ctx = &ui.ctx().clone();
        let native_close = self.take_native_close(ctx);
        let mut outcome = crate::ui::glossary::draw(ui, &mut model);
        if native_close && outcome.is_none() {
            // Same rule as Esc: a dirty form asks first. A close while the
            // question is open keeps it open — only Discard drops edits.
            if !model.dirty() {
                outcome = Some(GlossaryOutcome::Close);
            } else {
                model.confirm_discard = true;
            }
        }
        // Every activation goes through the choke point — including those
        // that keep this view (Overwrite, Copy my version, a failed Save):
        // the key that fired it is disarmed until released, so a repeat
        // can't answer a *refreshed* conflict it never saw.
        let outcome = outcome.filter(|_| self.execute(ctx));
        match outcome {
            Some(GlossaryOutcome::Close) => {
                tracing::info!("glossary editor closed — no changes written");
                self.dismiss_glossary_to_idle(ctx);
            }
            Some(GlossaryOutcome::Delete(index)) => {
                // Already through the choke point: the Space/Enter that
                // pressed the trash button is disarmed, so its repeats
                // can't reach the row that slides into its place.
                crate::ui::glossary::delete_entry(&mut model, index);
                self.app_state = super::AppState::ShowingGlossary { model };
            }
            Some(GlossaryOutcome::Save) => self.save_glossary(ctx, model, None),
            Some(GlossaryOutcome::Conflict(action)) => {
                use crate::ui::conflict::ConflictAction;
                match action {
                    ConflictAction::Reload => {
                        let fresh = self.build_glossary_model();
                        self.app_state = super::AppState::ShowingGlossary { model: fresh };
                    }
                    ConflictAction::Overwrite => {
                        let over = model.conflict.as_ref().map(|c| c.disk);
                        self.save_glossary(ctx, model, over);
                    }
                    // Only offered for an unparseable config.toml.
                    ConflictAction::OpenFile => {
                        self.app_state = super::AppState::ShowingGlossary { model };
                    }
                    ConflictAction::CopyMine => {
                        let draft =
                            Glossary::from_entries(model.entries.clone()).and_then(|g| g.to_toml());
                        let note = match draft {
                            Ok(text) => match self.copy_to_clipboard(&text) {
                                Ok(()) => "Your version was copied to the clipboard.".to_string(),
                                Err(e) => format!("Couldn't copy: {e}"),
                            },
                            Err(e) => format!("Couldn't copy: {e}"),
                        };
                        if let Some(c) = model.conflict.as_mut() {
                            c.note = Some(note);
                        }
                        self.app_state = super::AppState::ShowingGlossary { model };
                    }
                }
            }
            None => {
                self.app_state = super::AppState::ShowingGlossary { model };
            }
        }
    }

    /// Save and route the result: close on success, a conflict banner on
    /// an external edit, an error line otherwise. `over` is the disk
    /// version an explicit Overwrite was confirmed against.
    fn save_glossary(
        &mut self,
        ctx: &egui::Context,
        mut model: GlossaryModel,
        over: Option<super::atomic::FileBaseline>,
    ) {
        match self.apply_glossary(&mut model, over) {
            Ok(count) => {
                tracing::info!(entries = count, "glossary saved");
                self.dismiss_glossary_to_idle(ctx);
            }
            Err(TranslateError::FileConflict(_)) => {
                tracing::warn!("glossary save refused: file changed on disk");
                let disk = super::atomic::current_baseline(&self.glossary_path).unwrap_or_default();
                let label = self
                    .glossary_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "glossary.toml".into());
                model.err_msg.clear();
                model.conflict = Some(crate::ui::conflict::FileConflict::new(disk, label));
                self.app_state = super::AppState::ShowingGlossary { model };
            }
            Err(e) => {
                tracing::warn!(error = %e, "glossary save rejected");
                model.err_msg = e.to_string();
                self.app_state = super::AppState::ShowingGlossary { model };
            }
        }
    }

    /// Commit the working copy: validate, then write, then reload.
    ///
    /// Ordering matters exactly as it does in `apply_settings` —
    /// everything that can fail runs against a *candidate* glossary
    /// before a byte is written, so a rejected save leaves both the
    /// file and the running glossary untouched. The write itself only
    /// replaces the bytes the editor loaded (or, for `over`, the disk
    /// version the conflict banner showed). Returns the entry count.
    fn apply_glossary(
        &mut self,
        model: &mut GlossaryModel,
        over: Option<super::atomic::FileBaseline>,
    ) -> Result<usize, TranslateError> {
        // Validates by the same path the loader uses, so anything this
        // accepts is something `Glossary::load` will accept on the next
        // startup.
        let candidate = Glossary::from_entries(model.entries.clone())?;
        let contents = candidate.to_toml()?;

        let baseline = over.unwrap_or(model.baseline);
        model.baseline = super::atomic::commit_text(
            &self.glossary_path,
            &baseline,
            super::atomic::CommitOp::Write(contents.as_bytes()),
            TranslateError::Glossary,
        )?;
        model.conflict = None;

        // Re-read rather than installing `candidate` directly: this is
        // the one path that proves the bytes we just wrote parse back,
        // and it already clears `glossary_malformed` and logs. The tray
        // pill refreshes later in this same frame via `update()`.
        self.reload_glossary();
        Ok(candidate.len())
    }

    fn dismiss_glossary_to_idle(&mut self, ctx: &egui::Context) {
        // No resize here: the editor keeps its (user-resized) size while
        // hidden; the next transient state sends its own size and chrome
        // (`app/window.rs`).
        self.app_state = super::AppState::Idle;
        self.set_window_visible(ctx, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::test_app;
    use crate::glossary::GlossaryEntry;

    fn entry(source: &str, target: &str) -> GlossaryEntry {
        GlossaryEntry {
            source: source.into(),
            target: target.into(),
            languages: vec!["*".into()],
            note: None,
        }
    }

    /// Round-4 finding: a legacy-encoded value was decoded lossily (U+FFFD)
    /// and the next Save wrote the damage back with no recovery prompt.
    #[test]
    fn invalid_utf8_opens_on_the_recovery_banner_not_a_lossy_copy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("glossary.toml");
        // "Müller" in Latin-1.
        std::fs::write(
            &path,
            b"[[entry]]\nsource = \"M\xfcller\"\ntarget = \"Miller\"\n",
        )
        .unwrap();
        let app = test_app(path);
        let model = app.build_glossary_model();
        let err = model.load_error.as_deref().expect("recovery banner");
        assert!(err.contains("UTF-8"), "{err}");
        assert!(model.entries.is_empty(), "no lossy entries loaded");
        assert!(model.original.is_empty());
    }

    #[test]
    fn serialized_entries_load_back_identically() {
        let mut noted = entry("SLA", "SLA");
        noted.note = Some("keep the acronym".into());
        let mut scoped = entry("Vorgang", "case");
        scoped.languages = vec!["de->en".into()];
        let entries = vec![entry("Smart Table", "Smart Table"), noted, scoped];

        let toml = Glossary::from_entries(entries.clone())
            .unwrap()
            .to_toml()
            .unwrap();
        let reloaded = Glossary::load_str(&toml).unwrap();
        assert_eq!(reloaded.entries(), entries.as_slice());
    }

    #[test]
    fn an_entry_without_a_note_serializes_without_the_key() {
        let toml = Glossary::from_entries(vec![entry("a", "b")])
            .unwrap()
            .to_toml()
            .unwrap();
        assert!(!toml.contains("note"), "unexpected note key in:\n{toml}");
        assert!(
            toml.contains("[[entry]]"),
            "missing entry table in:\n{toml}"
        );
    }

    #[test]
    fn an_invalid_entry_is_rejected_before_serialization() {
        let mut bad = entry("Vorgang", "case");
        bad.languages = vec!["german->english".into()];
        let err = Glossary::from_entries(vec![bad]).unwrap_err();
        assert!(
            matches!(err, TranslateError::Glossary(_)),
            "expected a glossary error, got {err:?}"
        );
    }

    #[test]
    fn an_empty_target_is_rejected() {
        assert!(Glossary::from_entries(vec![entry("Vorgang", "  ")]).is_err());
    }

    /// A `ClipApp` whose glossary file holds `contents`, or no file at
    /// all when `contents` is `None`.
    fn app_with_glossary(
        contents: Option<&str>,
    ) -> (tempfile::TempDir, crate::app::ClipApp, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("glossary.toml");
        if let Some(text) = contents {
            std::fs::write(&path, text).unwrap();
        }
        let app = test_app(path.clone());
        (dir, app, path)
    }

    #[test]
    fn the_editor_seeds_from_the_file_on_disk() {
        let (_dir, app, _path) = app_with_glossary(Some(
            r#"
[[entry]]
source = "Vorgang"
target = "case"
languages = ["de->en"]
"#,
        ));
        let model = app.build_glossary_model();
        assert!(model.load_error.is_none());
        assert_eq!(model.entries.len(), 1);
        assert_eq!(model.entries[0].source, "Vorgang");
        assert_eq!(model.original, model.entries, "opens clean, not dirty");
        assert!(!model.comments_will_be_dropped);
    }

    #[test]
    fn a_missing_file_opens_an_empty_editor_rather_than_an_error() {
        let (_dir, app, _path) = app_with_glossary(None);
        let model = app.build_glossary_model();
        assert!(model.entries.is_empty());
        assert!(
            model.load_error.is_none(),
            "first run is not an error state"
        );
    }

    #[test]
    fn a_malformed_file_still_opens_so_it_can_be_rebuilt_in_app() {
        let (_dir, app, _path) =
            app_with_glossary(Some("[[entry]]\nsource = \"missing target\"\n"));
        let model = app.build_glossary_model();
        assert!(
            model.load_error.is_some(),
            "the parse failure must be surfaced"
        );
        assert!(model.entries.is_empty());
    }

    #[test]
    fn a_commented_file_warns_before_the_first_save() {
        let (_dir, app, _path) = app_with_glossary(Some(
            "# product names\n[[entry]]\nsource = \"a\"\ntarget = \"b\"\n",
        ));
        let model = app.build_glossary_model();
        assert!(model.comments_will_be_dropped);
    }

    #[test]
    fn saving_writes_the_file_and_swaps_the_live_glossary() {
        let (_dir, mut app, path) = app_with_glossary(Some(""));
        let mut model = crate::ui::glossary::GlossaryModel {
            entries: vec![entry("Smart Table", "Smart Table")],
            ..app.build_glossary_model()
        };

        let count = app.apply_glossary(&mut model, None).unwrap();
        assert_eq!(count, 1);

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(on_disk.contains("Smart Table"), "wrote:\n{on_disk}");

        let live = crate::glossary::Glossary::read_shared(&app.glossary);
        assert_eq!(live.len(), 1, "the running glossary picked up the save");
        assert_eq!(live.entries()[0].source, "Smart Table");
    }

    #[test]
    fn saving_a_valid_glossary_clears_the_malformed_tray_warning() {
        let (_dir, mut app, _path) = app_with_glossary(Some("this is not toml"));
        assert!(
            app.glossary_malformed
                .load(std::sync::atomic::Ordering::Relaxed),
            "fixture starts in the malformed state"
        );
        let mut model = crate::ui::glossary::GlossaryModel {
            entries: vec![entry("a", "b")],
            ..app.build_glossary_model()
        };
        app.apply_glossary(&mut model, None).unwrap();
        assert!(!app
            .glossary_malformed
            .load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn a_rejected_save_leaves_the_file_and_the_live_glossary_untouched() {
        let original = "[[entry]]\nsource = \"keep\"\ntarget = \"me\"\n";
        let (_dir, mut app, path) = app_with_glossary(Some(original));
        let mut bad = entry("Vorgang", "case");
        bad.languages = vec!["german->english".into()];
        let mut model = crate::ui::glossary::GlossaryModel {
            entries: vec![bad],
            ..app.build_glossary_model()
        };

        assert!(app.apply_glossary(&mut model, None).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            original,
            "a rejected save must not touch the file"
        );
        assert!(
            crate::glossary::Glossary::read_shared(&app.glossary).is_empty(),
            "a rejected save must not swap the running glossary"
        );
    }

    /// An editor session with one unsaved edit in it.
    fn app_with_open_editor() -> (tempfile::TempDir, crate::app::ClipApp) {
        let (dir, mut app, _path) = app_with_glossary(Some(""));
        let mut model = app.build_glossary_model();
        model.entries.push(entry("unsaved", "work"));
        assert!(model.dirty());
        app.app_state = crate::app::AppState::ShowingGlossary { model };
        (dir, app)
    }

    fn still_editing(app: &crate::app::ClipApp) -> bool {
        match &app.app_state {
            crate::app::AppState::ShowingGlossary { model } => model.dirty(),
            _ => false,
        }
    }

    #[test]
    fn opening_settings_does_not_clobber_the_open_glossary_editor() {
        let (_dir, mut app) = app_with_open_editor();
        app.dispatch_open_settings(&egui::Context::default());
        assert!(
            still_editing(&app),
            "the settings editor must not replace unsaved glossary entries"
        );
    }

    #[test]
    fn rerunning_the_wizard_does_not_clobber_the_open_glossary_editor() {
        let (_dir, mut app) = app_with_open_editor();
        app.dispatch_rerun_wizard(&egui::Context::default());
        assert!(
            still_editing(&app),
            "the wizard has no stake in the glossary; it must not discard these edits"
        );
    }

    #[test]
    fn reopening_the_editor_keeps_the_session_it_already_has() {
        let (_dir, mut app) = app_with_open_editor();
        app.dispatch_edit_glossary(&egui::Context::default());
        assert!(
            still_editing(&app),
            "a second Edit glossary… should refocus, not reseed from disk"
        );
    }

    #[test]
    fn saving_an_empty_table_writes_an_empty_glossary() {
        let (_dir, mut app, path) =
            app_with_glossary(Some("[[entry]]\nsource = \"gone\"\ntarget = \"gone\"\n"));
        let mut model = crate::ui::glossary::GlossaryModel {
            entries: Vec::new(),
            ..app.build_glossary_model()
        };

        assert_eq!(app.apply_glossary(&mut model, None).unwrap(), 0);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("gone"));
        assert!(crate::glossary::Glossary::read_shared(&app.glossary).is_empty());
    }

    // -----------------------------------------------------------------
    // B18 — external edits are never silently overwritten
    // -----------------------------------------------------------------

    fn ctx() -> egui::Context {
        egui::Context::default()
    }

    #[test]
    fn an_external_edit_before_open_is_what_the_editor_shows_and_saves_over() {
        let (_dir, mut app, path) = app_with_glossary(Some(""));
        // Edited on disk after startup but before the window opened.
        std::fs::write(&path, "[[entry]]\nsource = \"theirs\"\ntarget = \"x\"\n").unwrap();
        let mut model = app.build_glossary_model();
        assert_eq!(
            model.entries[0].source, "theirs",
            "seeded from disk at open"
        );
        model.entries.push(entry("mine", "y"));
        app.apply_glossary(&mut model, None).unwrap();
        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains("theirs") && on_disk.contains("mine"),
            "{on_disk}"
        );
    }

    #[test]
    fn an_external_edit_after_open_blocks_save_and_keeps_the_draft() {
        let (_dir, mut app, path) = app_with_glossary(Some(""));
        let mut model = app.build_glossary_model();
        model.entries.push(entry("mine", "y"));
        let theirs = "[[entry]]\nsource = \"theirs\"\ntarget = \"x\"\n";
        std::fs::write(&path, theirs).unwrap();

        app.save_glossary(&ctx(), model, None);

        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            theirs,
            "nothing written"
        );
        let crate::app::AppState::ShowingGlossary { model } = &app.app_state else {
            panic!("the editor must stay open on a conflict");
        };
        assert_eq!(model.entries.last().unwrap().source, "mine", "draft kept");
        let conflict = model.conflict.as_ref().expect("conflict banner");
        assert!(conflict.disk.matches_bytes(Some(theirs.as_bytes())));
    }

    #[test]
    fn overwrite_replaces_only_the_disk_version_the_banner_showed() {
        let (_dir, mut app, path) = app_with_glossary(Some(""));
        let mut model = app.build_glossary_model();
        model.entries.push(entry("mine", "y"));
        std::fs::write(&path, "# theirs v1\n").unwrap();
        app.save_glossary(&ctx(), model, None);
        let crate::app::AppState::ShowingGlossary { model } =
            std::mem::replace(&mut app.app_state, crate::app::AppState::Idle)
        else {
            panic!("conflict expected");
        };
        let seen = model.conflict.as_ref().unwrap().disk;

        // Edited again after the banner appeared: Overwrite must refuse.
        std::fs::write(&path, "# theirs v2\n").unwrap();
        app.save_glossary(&ctx(), model, Some(seen));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "# theirs v2\n");
        let crate::app::AppState::ShowingGlossary { model } =
            std::mem::replace(&mut app.app_state, crate::app::AppState::Idle)
        else {
            panic!("conflict expected");
        };
        let seen = model.conflict.as_ref().unwrap().disk;
        app.save_glossary(&ctx(), model, Some(seen));
        assert!(std::fs::read_to_string(&path).unwrap().contains("mine"));
        assert!(matches!(app.app_state, crate::app::AppState::Idle));
    }

    #[test]
    fn a_second_save_in_the_same_session_uses_the_committed_baseline() {
        let (_dir, mut app, path) = app_with_glossary(Some(""));
        let mut model = app.build_glossary_model();
        model.entries.push(entry("one", "1"));
        app.apply_glossary(&mut model, None).unwrap();
        model.entries.push(entry("two", "2"));
        app.apply_glossary(&mut model, None).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("two"));
    }
}
