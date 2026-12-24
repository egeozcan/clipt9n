//! File-conflict banner shared by the editors that write files (Settings,
//! Glossary, Templates). Shown when a save found the file changed on disk
//! since it was loaded (`app::atomic`): nothing was written, the draft is
//! kept, and the user picks one of three explicit ways out.

use crate::app::atomic::FileBaseline;
use crate::ui::widgets::{self, Confirm, ConfirmOutcome, Kind, Tone};

/// State of an open conflict banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileConflict {
    /// What is on disk now — the only version `Overwrite` may replace
    /// (the commit re-checks it).
    pub disk: FileBaseline,
    /// Display name of the file ("config.toml", "translate.j2").
    pub file_label: String,
    /// "Reload from disk" asked for confirmation (it discards the draft).
    pub confirm_reload: bool,
    /// Feedback line, e.g. "Your version was copied to the clipboard."
    pub note: Option<String>,
    /// Replaces the standard message (e.g. Settings opened for a repair
    /// while the file no longer matches the running connection).
    pub detail: Option<String>,
    /// The file on disk doesn't parse (the error). The form shows the
    /// running settings instead, and the banner is a recovery choice:
    /// open the file to fix it, or explicitly replace it.
    pub parse_error: Option<String>,
    /// What the window shows instead of a file that doesn't parse.
    pub showing: &'static str,
}

impl FileConflict {
    pub fn new(disk: FileBaseline, file_label: impl Into<String>) -> Self {
        Self {
            disk,
            file_label: file_label.into(),
            confirm_reload: false,
            note: None,
            detail: None,
            parse_error: None,
            showing: "the running settings",
        }
    }

    /// `disk` holds a file that doesn't parse: nothing is replaced until
    /// the user explicitly picks "Replace with these settings".
    pub fn unparseable(
        disk: FileBaseline,
        file_label: impl Into<String>,
        error: impl Into<String>,
    ) -> Self {
        Self {
            parse_error: Some(error.into()),
            ..Self::new(disk, file_label)
        }
    }

    pub fn message(&self) -> String {
        if let Some(error) = &self.parse_error {
            return format!(
                "{} has an error: {error}. This window shows {}. Open the file to fix it (then \
                 Reload), or replace it with these settings (a copy of it is kept).",
                self.file_label, self.showing
            );
        }
        if let Some(detail) = &self.detail {
            return detail.clone();
        }
        format!(
            "{} was changed by another program since this window loaded it. Nothing was saved; your edits are still here.",
            self.file_label
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictAction {
    /// Discard the draft and re-read the file (already confirmed).
    Reload,
    /// Write the draft over the disk version shown in the banner.
    Overwrite,
    /// Put the draft on the clipboard so it can be merged by hand.
    CopyMine,
    /// Open the file in the system editor (unparseable file recovery).
    OpenFile,
}

/// Paint the banner and its actions; returns at most one action.
pub fn draw(ui: &mut egui::Ui, conflict: &mut FileConflict) -> Option<ConflictAction> {
    let mut action = None;
    widgets::banner(ui, Tone::Warn, &conflict.message());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing =
            egui::vec2(crate::ui::theme::space::S, crate::ui::theme::space::S);
        let broken = conflict.parse_error.is_some();
        if broken
            && widgets::button(
                ui,
                Kind::Secondary,
                &format!("Open {}", conflict.file_label),
                None,
            )
            .clicked()
        {
            action = Some(ConflictAction::OpenFile);
        }
        if widgets::button(ui, Kind::Secondary, "Reload from disk", None).clicked() {
            conflict.confirm_reload = true;
        }
        let overwrite = if broken {
            "Replace with these settings"
        } else {
            "Overwrite"
        };
        if widgets::button(ui, Kind::Danger, overwrite, None)
            .on_hover_text("Replace the version on disk with yours")
            .clicked()
        {
            action = Some(ConflictAction::Overwrite);
        }
        if widgets::button(ui, Kind::Ghost, "Copy my version", None).clicked() {
            action = Some(ConflictAction::CopyMine);
        }
    });
    if let Some(note) = conflict.note.as_deref() {
        let p = crate::ui::theme::palette(ui);
        ui.add(
            egui::Label::new(crate::ui::theme::text::small(note).color(p.ink_2))
                .wrap()
                .selectable(false),
        );
    }
    if conflict.confirm_reload {
        let outcome = widgets::confirm_modal(
            ui.ctx(),
            egui::Id::unique("clipt9n.file_conflict_reload"),
            &Confirm {
                title: "Reload from disk?",
                body: "Your unsaved changes in this window will be discarded.",
                confirm: "Reload",
                cancel: "Keep editing",
                danger: true,
            },
        );
        match outcome {
            ConfirmOutcome::Open => {}
            ConfirmOutcome::Cancelled => conflict.confirm_reload = false,
            ConfirmOutcome::Confirmed => {
                conflict.confirm_reload = false;
                action = Some(ConflictAction::Reload);
            }
        }
    }
    action
}
