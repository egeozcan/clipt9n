//! What the picker shows of a text that was read from the screen, the
//! message when there is none, the small window while it is being read, and
//! the editor for the text. Pure render layer: every effect is returned to
//! the app.

use std::time::Duration;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    pos2, vec2, Align, Context, FontId, Layout, Rect, Sense, TextFormat, Ui, UiBuilder, WidgetInfo,
};

use crate::screen_text::{ScreenAction, ScreenProblem};
use crate::ui::prompt::{metrics, PromptModel};
use crate::ui::theme::{self, size, space, text};
use crate::ui::translating;
use crate::ui::widgets::{self, Icon, Kind};

/// The command that starts it, as in the tray menu.
pub const START: &str = "Translate from screen…";
/// Under the text, once.
const HINT: &str = "Turn on a shortcut for this in Settings.";
/// The button in the source card, and the title of its window.
pub const EDIT: &str = "Edit text";

const MORE_LINE: f32 = 16.0;
const NOTE_LINE: f32 = 16.0;
const NOTE_GAP: f32 = 4.0;
const NOTE_INDENT: f32 = 18.0;
const NOTE_MAX_ROWS: usize = 3;

/// Lines of the source card under its first row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardRows {
    /// Lines of the text that are shown.
    pub text: usize,
    /// Lines that are not.
    pub more: usize,
    pub note: usize,
}

impl CardRows {
    /// Just the beginning of the text, for very short windows.
    pub const ONE: Self = Self {
        text: 1,
        more: 0,
        note: 0,
    };

    pub fn height(&self) -> f32 {
        let mut h = self.text as f32 * metrics::PREVIEW_LINE;
        if self.more > 0 {
            h += MORE_LINE;
        }
        if self.note > 0 {
            h += NOTE_GAP + self.note as f32 * NOTE_LINE;
        }
        h
    }
}

/// The text without its empty lines: they would take the place of words.
fn compact(text: &str) -> String {
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    lines.join("\n")
}

/// Font size and line height.
type Style = (f32, f32);
const TEXT_STYLE: Style = (size::BODY, metrics::PREVIEW_LINE);
const NOTE_STYLE: Style = (size::SMALL, NOTE_LINE);

fn wrapped(text: String, (px, line): Style, color: egui::Color32, width: f32) -> LayoutJob {
    let mut format = TextFormat::simple(FontId::proportional(px), color);
    format.line_height = Some(line);
    let mut job = LayoutJob::single_section(text, format);
    job.wrap = TextWrapping::wrap_at_width(width.max(1.0));
    job
}

fn count_rows(ctx: &Context, text: String, style: Style, width: f32) -> usize {
    let job = wrapped(text, style, egui::Color32::PLACEHOLDER, width);
    ctx.fonts_mut(|f| f.layout_job(job)).rows.len()
}

/// The note under the text and how far it is indented: for the warning sign,
/// which a hint doesn't get.
fn note_of(model: &PromptModel) -> Option<(&str, f32)> {
    let warning = model.source_note.as_deref().map(|note| (note, NOTE_INDENT));
    warning.or(model.screen_hint.then_some((HINT, 0.0)))
}

/// The lines a card of `width` shows when the text may have `max` of them.
pub fn card_rows(ctx: &Context, model: &PromptModel, width: f32, max: usize) -> CardRows {
    let all = count_rows(ctx, compact(&model.clipboard_text), TEXT_STYLE, width).max(1);
    let text = all.min(max);
    let note = note_of(model).map_or(0, |(note, indent)| {
        count_rows(ctx, note.to_string(), NOTE_STYLE, width - indent).min(NOTE_MAX_ROWS)
    });
    CardRows {
        text,
        more: all - text,
        note,
    }
}

fn more_lines(n: usize) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("+{n} more line{s}")
}

/// Paint `rows` into `area`.
pub fn draw_rows(ui: &mut Ui, area: Rect, model: &PromptModel, rows: &CardRows) {
    let p = theme::palette(ui);
    let id = ui.scope_id();
    let label = |ui: &Ui, rect: Rect, salt: &str, name: &str| {
        let resp = ui.interact(rect, id.with(salt), Sense::hover());
        resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, name));
    };
    let text = compact(&model.clipboard_text);
    let mut job = wrapped(text, TEXT_STYLE, p.ink_2, area.width());
    job.wrap.max_rows = rows.text;
    if rows.more > 0 {
        // The line below says that the text goes on.
        job.wrap.overflow_character = None;
    } else {
        job.wrap.break_anywhere = rows.text == 1;
    }
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(area.min, galley, p.ink_2);
    let text_h = rows.text as f32 * metrics::PREVIEW_LINE;
    let text_rect = Rect::from_min_size(area.min, vec2(area.width(), text_h));
    label(ui, text_rect, "preview", &model.clipboard_text);

    let mut top = text_rect.bottom();
    if rows.more > 0 {
        let line = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), MORE_LINE));
        let name = more_lines(rows.more);
        ui.painter().text(
            line.left_center(),
            egui::Align2::LEFT_CENTER,
            &name,
            FontId::proportional(size::CAPTION),
            p.ink_3,
        );
        label(ui, line, "more", &name);
        top = line.bottom();
    }
    if let (true, Some((note, indent))) = (rows.note > 0, note_of(model)) {
        let height = rows.note as f32 * NOTE_LINE;
        let line = Rect::from_min_size(
            pos2(area.left(), top + NOTE_GAP),
            vec2(area.width(), height),
        );
        let color = if indent > 0.0 { p.warn } else { p.ink_3 };
        if indent > 0.0 {
            let icon = Rect::from_center_size(
                pos2(line.left() + 6.5, line.top() + NOTE_LINE / 2.0),
                vec2(13.0, 13.0),
            );
            widgets::paint_icon(ui.painter(), Icon::Warning, icon, color);
        }
        let mut job = wrapped(note.to_string(), NOTE_STYLE, color, line.width() - indent);
        job.wrap.max_rows = rows.note;
        let galley = ui.painter().layout_job(job);
        ui.painter()
            .galley(pos2(line.left() + indent, line.top()), galley, color);
        label(ui, line, "note", note);
    }
}

// ------------------------------------------------------------------ problems

const PROBLEM_WIDTH: f32 = 380.0;
const CIRCLE: f32 = 48.0;

/// Height of [`draw_problem`] without scrolling.
pub fn problem_height(ctx: &Context, problem: &ScreenProblem) -> f32 {
    let height = |text: &str, font: FontId| {
        ctx.fonts_mut(|f| {
            f.layout(
                text.to_string(),
                font,
                egui::Color32::PLACEHOLDER,
                PROBLEM_WIDTH,
            )
        })
        .size()
        .y
    };
    space::XL
        + CIRCLE
        + space::M
        + height(problem.title, theme::strong_font(ctx, size::TITLE))
        + space::XS
        + height(&problem.body, FontId::proportional(size::BODY))
        + space::L
        + theme::control_height(ctx)
        + space::XL
}

/// Title, explanation and buttons in the middle of the empty picker. With
/// `focus` the first button gets the keyboard.
pub fn draw_problem(ui: &mut Ui, problem: &ScreenProblem, focus: bool) -> Option<ScreenAction> {
    let mut clicked = None;
    let p = theme::palette(ui);
    egui::ScrollArea::vertical()
        .id_salt("clipt9n.screen.problem")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(space::XL);
                let (circle, _) = ui.allocate_exact_size(vec2(CIRCLE, CIRCLE), Sense::hover());
                ui.painter()
                    .circle_filled(circle.center(), CIRCLE / 2.0, p.surface_3);
                let icon = Rect::from_center_size(circle.center(), vec2(22.0, 22.0));
                widgets::paint_icon(ui.painter(), Icon::Info, icon, p.ink_2);
                ui.add_space(space::M);
                ui.add(egui::Label::new(text::title(problem.title).color(p.ink)).selectable(false));
                ui.add_space(space::XS);
                let body = ui
                    .scope(|ui| {
                        ui.set_max_width(PROBLEM_WIDTH.min(ui.available_width() - 2.0 * space::L));
                        ui.add(
                            egui::Label::new(text::body(&problem.body).color(p.ink_2))
                                .wrap()
                                .selectable(false),
                        )
                    })
                    .inner;
                // The keyboard goes to the button; this is read out as well.
                ui.ctx().accesskit_node_builder(body.id, |node| {
                    node.set_live(egui::accesskit::Live::Polite);
                });
                ui.add_space(space::L);
                clicked = buttons(ui, problem, focus);
                ui.add_space(space::XL);
            });
            widgets::reveal_keyboard_focus(ui);
        });
    clicked
}

/// The buttons side by side, or below each other if the window is narrow.
fn buttons(ui: &mut Ui, problem: &ScreenProblem, focus: bool) -> Option<ScreenAction> {
    let kind = |i: usize| {
        if i == 0 {
            Kind::Primary
        } else {
            Kind::Secondary
        }
    };
    let labels = problem.actions.iter().enumerate();
    let width: f32 = labels
        .map(|(i, (_, label))| widgets::button_width(ui, kind(i), label, None))
        .sum::<f32>()
        + space::S * (problem.actions.len().saturating_sub(1)) as f32;
    let mut clicked = None;
    let mut add = |ui: &mut Ui| {
        for (i, (action, label)) in problem.actions.iter().enumerate() {
            let button = widgets::button(ui, kind(i), label, None);
            if i == 0 && focus {
                button.request_focus();
            }
            if button.clicked() {
                clicked = Some(*action);
            }
        }
    };
    if width > ui.available_width() {
        ui.spacing_mut().item_spacing.y = space::S;
        add(ui);
    } else {
        let height = theme::control_height(ui.ctx());
        let (row, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let mut ui = ui.new_child(
            UiBuilder::new()
                .max_rect(row)
                .layout(Layout::left_to_right(Align::Center)),
        );
        ui.spacing_mut().item_spacing.x = space::S;
        add(&mut ui);
    }
    clicked
}

// ------------------------------------------------------------------ progress

/// Draw the window that appears when reading takes long. Returns whether
/// Cancel was clicked; Esc is handled by the app.
pub fn draw_reading(ui: &mut Ui, elapsed: Duration, reduced_motion: bool) -> bool {
    translating::draw_progress(
        ui,
        &translating::Progress {
            title: "Reading the text…",
            status: "On this device",
            status_name: "Reading the text on this device",
            fraction: None,
            detail: &translating::format_elapsed(elapsed),
            reduced_motion,
        },
    )
}

// -------------------------------------------------------------------- editor

/// The screen text while the user corrects it.
#[derive(Debug, Clone, Default)]
pub struct SourceEditModel {
    /// Keys the field, so that Undo can't bring back an earlier text.
    pub session: widgets::EditorSession,
    pub text: String,
    /// Set on entry: the field takes the keyboard once.
    pub focus: bool,
    /// Why the app is still here, after Quit.
    pub notice: Option<&'static str>,
}

/// Draw the editor. Returns whether Done was clicked; Esc and Cmd+Enter are
/// handled by the app.
pub fn draw_editor(ui: &mut Ui, model: &mut SourceEditModel) -> bool {
    let mut done = false;
    widgets::transient_window(ui, |ui| {
        widgets::header(ui, EDIT, model.notice, |_| {});
        widgets::with_footer(
            ui,
            &[("Esc", "keep and go back")],
            |ui| {
                let area = ui.max_rect().shrink2(vec2(space::L, space::M));
                let mut ui = ui.new_child(UiBuilder::new().max_rect(area));
                editor_field(&mut ui, model);
            },
            |ui| done = widgets::button(ui, Kind::Primary, "Done", None).clicked(),
        );
    });
    done
}

fn editor_field(ui: &mut Ui, model: &mut SourceEditModel) {
    // The field is as high as its rows: enough of them to fill the window.
    let font = FontId::proportional(size::BODY);
    let row = ui.fonts_mut(|f| f.row_height(&font));
    let margin = egui::Margin::symmetric(10, 8);
    let room = ui.available_height() - margin.sum().y;
    let rows = (room / row).floor().max(1.0) as usize;
    egui::ScrollArea::vertical()
        .id_salt(model.session.field_id("scroll"))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let field = ui.add(
                egui::TextEdit::multiline(&mut model.text)
                    .id(model.session.field_id("text"))
                    .font(font)
                    .desired_rows(rows)
                    .margin(margin)
                    .desired_width(f32::INFINITY),
            );
            field.widget_info(|| {
                WidgetInfo::labeled(
                    egui::Role::MultilineTextInput,
                    true,
                    "Text read from the screen",
                )
            });
            if std::mem::take(&mut model.focus) {
                // Reading starts at the top.
                field.request_focus();
                let mut state = egui::TextEdit::load_state(ui.ctx(), field.id).unwrap_or_default();
                let start = egui::text::CCursorRange::one(egui::text::CCursor::new(0));
                state.cursor.set_char_range(Some(start));
                state.store(ui.ctx(), field.id);
            }
        });
}
