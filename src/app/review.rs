//! The Review window: what its keys and buttons do to the result.

use egui::{Event, Key};

use super::held::{HeldKind, HeldWork};
use super::AppState;
use crate::ui::result::{self, Changes, Next, ResultModel, ResultOutcome, Tools};
use crate::ui::widgets;

fn result_model(item: &HeldWork, banner: Option<String>) -> Option<ResultModel> {
    let tools = match &item.kind {
        HeldKind::Result { text, draft, .. } => Some(Tools {
            changes: draft
                .compared_with(&item.job.source_text, text)
                .map(|(from, limit)| Changes {
                    from: from.to_string(),
                    mostly_from: limit,
                    open: draft.changes,
                }),
            editing: draft.editing.then(|| draft.field_id()),
            version: draft.shown,
            edited_from: draft.edited_from(),
            next: draft.next().map(|version| match version.refined {
                true => Next::Service,
                false => Next::User,
            }),
            switches_to_next: draft.switches_to_next(),
        }),
        HeldKind::Original => None,
        HeldKind::Problem { .. } => return None,
    };
    Some(ResultModel {
        original: tools.is_none(),
        result_text: item.text()?.to_string(),
        action_label: item.job.action_label.clone(),
        source_char_count: item.job.source_text.chars().count(),
        source_text: item.job.source_text.clone(),
        banner,
        item_id: item.id,
        tools,
    })
}

/// Esc and Cmd/Ctrl+Enter, before the editor sees them. Not while an input
/// method writes: they accept or cancel its text.
fn early_key(ctx: &egui::Context, editing: bool) -> Option<ResultOutcome> {
    if ctx.input(|i| i.events.iter().any(|e| matches!(e, Event::Ime(_)))) {
        return None;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        // Esc is never destructive: it closes the editor, or the result
        // goes to Held work.
        return Some(if editing {
            ResultOutcome::Edit(false)
        } else {
            ResultOutcome::Later
        });
    }
    (editing && widgets::take_command_enter(ctx)).then_some(ResultOutcome::Copy)
}

impl super::ClipApp {
    pub(super) fn update_showing_result(
        &mut self,
        ui: &mut egui::Ui,
        mut item: HeldWork,
        banner: Option<String>,
    ) {
        let ctx = &ui.ctx().clone();
        let Some(mut model) = result_model(&item, banner.clone()) else {
            self.show_item(item, banner);
            return;
        };
        let editing = item.is_edited_now();
        let early = early_key(ctx, editing);
        let click = result::draw(ui, &mut model);
        // Before the outcome: what was typed in the same pass belongs to it.
        item.edit(&model.result_text);

        // Copy only once the result is actually visible. Enter copies only
        // when nothing with the focus owns it: a button, or the editor.
        let copies = result::copy_enabled(ctx);
        let key = match early {
            Some(ResultOutcome::Copy) => copies.then_some(ResultOutcome::Copy),
            None if copies && widgets::unowned_enter(ctx) => Some(ResultOutcome::Copy),
            early => early,
        };
        self.app_state = AppState::ShowingResult { item, banner };
        // `execute` even when the view stays (a failed Copy, the editor
        // that opens): the key is disarmed, so holding it doesn't do more.
        if let Some(outcome) = click
            .or(key)
            .or_else(|| result::typed(ctx, &model))
            .filter(|_| self.execute(ctx))
        {
            self.apply_result_outcome(ctx, outcome);
        }
    }

    /// Effects of the Review result window, separated from drawing.
    pub(super) fn apply_result_outcome(&mut self, ctx: &egui::Context, outcome: ResultOutcome) {
        match outcome {
            ResultOutcome::Later => self.later(ctx),
            ResultOutcome::Discard => {
                tracing::info!("result discarded");
                self.dismiss_to_idle(ctx);
            }
            ResultOutcome::Copy => {
                if let AppState::ShowingResult { item, .. } =
                    std::mem::replace(&mut self.app_state, AppState::Idle)
                {
                    self.copy_result(ctx, item);
                }
            }
            ResultOutcome::Changes(open) => self.change_draft(ctx, |draft, first| {
                draft.close_editor(first);
                draft.changes = open;
            }),
            ResultOutcome::Edit(open) => self.change_draft(ctx, |draft, first| {
                if open {
                    draft.editing = true;
                } else {
                    draft.close_editor(first);
                }
            }),
            ResultOutcome::Show(version) => self.change_draft(ctx, |draft, first| {
                draft.close_editor(first);
                draft.show(version);
            }),
        }
    }

    /// Change the versions of the result on screen; `change` also gets the
    /// first one.
    fn change_draft(
        &mut self,
        ctx: &egui::Context,
        change: impl FnOnce(&mut super::draft::Draft, &str),
    ) {
        if let AppState::ShowingResult { item, .. } = &mut self.app_state {
            if let HeldKind::Result { text, draft, .. } = &mut item.kind {
                change(draft, text);
            }
        }
        ctx.request_repaint();
    }
}
