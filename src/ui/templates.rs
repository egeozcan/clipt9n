//! Prompt-template editor — a text editor over the four `.j2` override
//! files in `<config_dir>/templates/`.
//!
//! Pure view plus pure helpers. Every effect — reading the files,
//! validating, writing, deleting, swapping the live `Templates` — lives
//! in `src/app/templates.rs`, mirroring the `ui/glossary.rs` ↔
//! `app/glossary.rs` split.
//!
//! Like the glossary editor, the model is a *working copy*: nothing
//! reaches disk until Save validates all four sources, and Cancel
//! discards the lot. That is what lets "Reset to default" skip its own
//! confirmation — it only rewrites a buffer, and the user can still
//! back out with Cancel.
//!
//! The one structural difference from the glossary: there is no add or
//! delete. The four kinds are fixed, and "customized" is not a stored
//! flag but a comparison — a source that equals its built-in *is* the
//! built-in, and Save removes the override file rather than writing a
//! copy of what the binary already ships.

use egui::{
    pos2, vec2, Align, Align2, Layout, Margin, Rect, ScrollArea, Sense, Stroke, TextEdit,
    UiBuilder, Vec2,
};

use crate::llm::templates::TemplateKind;
use crate::ui::theme::{self, space, text, Palette, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::widgets::{self, Confirm, ConfirmOutcome, Kind, Tone};

/// Inner size of the editor window. Wider and taller than the glossary
/// (680×580) because the payload is prose: a template runs 10-15 lines
/// and reads badly in a narrow column.
pub const TEMPLATES_INNER_SIZE: Vec2 = Vec2::new(780.0, 640.0);

/// One kind's editing state.
#[derive(Debug, Clone)]
pub struct TemplateSlot {
    pub kind: TemplateKind,
    /// Working copy of the template source. Edited freely; only
    /// committed on Save.
    pub source: String,
    /// Snapshot taken when the window opened. `dirty()` diffs against
    /// it, so typing a change back out again clears the flag.
    pub original: String,
    /// Override path from `[templates]`, relative to the config dir.
    /// Empty means config explicitly disabled the override for this
    /// kind, which makes it read-only here — see `read_only`.
    pub rel_path: String,
    /// Set when the override file exists but could not be read. The
    /// buffer falls back to the built-in and the banner says why.
    pub load_error: Option<String>,
    /// Identity of the override file as loaded or last committed; Save
    /// replaces or removes only exactly that (`app::atomic`).
    pub baseline: crate::app::atomic::FileBaseline,
    /// Whether an override file exists on disk — tracked apart from the
    /// content, so Reset removes an override even when its bytes equal
    /// the built-in.
    pub override_present: bool,
    /// "Reset to default" was pressed: Save removes the override file.
    pub remove_override: bool,
    /// Overwrite was chosen on this file's conflict: the exact disk
    /// version the banner showed, which Save may replace instead of
    /// `baseline`. Kept across conflicts on *other* files (Overwrite on
    /// one file must not forget the approval given for another); a
    /// further external edit no longer matches it and asks again.
    pub overwrite_approved: Option<crate::app::atomic::FileBaseline>,
}

impl TemplateSlot {
    /// Whether Save has anything to do for this slot. Untouched slots —
    /// including untouched overrides — are left byte-for-byte alone.
    pub fn changed(&self) -> bool {
        self.source != self.original || (self.remove_override && self.override_present)
    }

    /// "Reset to default": built-in buffer, and the override (if any)
    /// removed on Save.
    pub fn reset_to_default(&mut self) {
        self.source = self.kind.built_in_source().to_string();
        self.remove_override = true;
    }

    /// Whether this buffer differs from the built-in the binary ships.
    /// Drives the "customized" marker *and* the Save decision: a slot
    /// that is not customized has its override file removed.
    pub fn customized(&self) -> bool {
        self.source != self.kind.built_in_source()
    }

    /// A kind whose config path is empty cannot be edited here: writing
    /// `templates/translate.j2` while config says the override is off
    /// would produce a file the loader never reads, which is a worse
    /// outcome than refusing.
    ///
    /// Only reachable by hand-editing config.toml to `translate = ""`;
    /// an absent key falls back to `TemplatesConfig::default()`, which
    /// fills all four in.
    pub fn read_only(&self) -> bool {
        self.rel_path.is_empty()
    }
}

/// What the editor paints per frame.
#[derive(Debug, Clone)]
pub struct TemplatesModel {
    /// One slot per kind, in `TemplateKind::all()` order.
    pub slots: Vec<TemplateSlot>,
    /// Index into `slots` of the kind currently in the text area.
    pub selected: usize,
    /// Save rejection (validation or write failure), rendered in the
    /// footer. Empty means no error.
    pub err_msg: String,
    /// `<config_dir>/templates/`, shown under the title.
    pub dir_display: String,
    /// Whether the preview pane is showing.
    pub preview_open: bool,
    /// Whether the unsaved-changes confirmation is up.
    pub confirm_discard: bool,
    /// Set when Save found an override file changed on disk; the kind it
    /// is about rides along.
    pub conflict: Option<(TemplateKind, crate::ui::conflict::FileConflict)>,
    /// This opening of the editor: each kind's source field is keyed by
    /// it and the kind (`EditorSession::field_id`).
    pub session: widgets::EditorSession,
}

impl Default for TemplatesModel {
    fn default() -> Self {
        Self {
            slots: TemplateKind::all()
                .into_iter()
                .map(|kind| TemplateSlot {
                    kind,
                    source: kind.built_in_source().to_string(),
                    original: kind.built_in_source().to_string(),
                    rel_path: kind.default_rel_path(),
                    load_error: None,
                    baseline: Default::default(),
                    override_present: false,
                    remove_override: false,
                    overwrite_approved: None,
                })
                .collect(),
            selected: 0,
            err_msg: String::new(),
            dir_display: String::new(),
            preview_open: false,
            confirm_discard: false,
            conflict: None,
            session: Default::default(),
        }
    }
}

impl TemplatesModel {
    /// A confirmation is up; it owns the keyboard (no window shortcuts).
    pub fn has_modal(&self) -> bool {
        self.confirm_discard
            || self
                .conflict
                .as_ref()
                .is_some_and(|(_, c)| c.confirm_reload)
    }

    /// Whether any working copy differs from what was loaded.
    pub fn dirty(&self) -> bool {
        self.slots.iter().any(TemplateSlot::changed)
    }

    pub fn selected_slot(&self) -> &TemplateSlot {
        &self.slots[self.selected]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplatesOutcome {
    /// Save button or Cmd/Ctrl+S — validate all four, write, reload.
    Save,
    /// Cancel, Esc on a clean form, or Discard in the confirmation —
    /// throw the working copies away.
    Close,
    /// An action from the file-conflict banner.
    Conflict(crate::ui::conflict::ConflictAction),
}

/// Summary line for the kind list: what this slot will do on Save.
pub fn slot_status(slot: &TemplateSlot) -> &'static str {
    if slot.read_only() {
        "off"
    } else if slot.customized() {
        "custom"
    } else {
        "default"
    }
}

/// Visible status of a slot in the kind list — a short label plus the
/// tone of its colour dot. Unlike [`slot_status`] (what Save will do,
/// used in the accessible name) this also reports this session's edits
/// and load errors.
pub fn slot_badge(slot: &TemplateSlot) -> (&'static str, Tone) {
    if slot.load_error.is_some() {
        ("error", Tone::Bad)
    } else if slot.read_only() {
        ("override off", Tone::Neutral)
    } else if slot.changed() {
        ("unsaved", Tone::Warn)
    } else if slot.customized() {
        ("custom", Tone::Accent)
    } else {
        ("default", Tone::Neutral)
    }
}

/// What a template variable holds, for the variable pills' tooltips.
fn variable_help(name: &str) -> &'static str {
    match name {
        "target_language" => "The language picked in the picker, e.g. “Deutsch”.",
        "source_language" => "The detected language of the text, e.g. “German”, or “unknown”.",
        "glossary_block" => {
            "Glossary terms found in the text, as a ready-made instruction block. \
             Empty when none match."
        }
        "user_instruction" => "What you typed in the Custom instruction window.",
        _ => "Template variable.",
    }
}

/// Width of the kind list.
const LIST_WIDTH: f32 = 196.0;
/// Height of one kind-list row (title + status line).
const LIST_ROW: f32 = 50.0;

/// Paint the editor. Returns an outcome iff the user asked for a
/// transition this frame; the App routes it (`app/templates.rs`).
pub fn draw(ui: &mut egui::Ui, model: &mut TemplatesModel) -> Option<TemplatesOutcome> {
    let ctx = &ui.ctx().clone();
    let mut outcome: Option<TemplatesOutcome> = None;
    let dirty = model.dirty();

    // Keyboard first, so a shortcut wins over whatever widget has
    // focus. Esc on a dirty form opens the confirmation instead of
    // discarding — this window holds typed work, like Settings.
    //
    // Cmd+S only: the text area swallows plain typing, and a template
    // legitimately contains any character, so there is nothing else
    // safe to bind.
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let save_combo = widgets::command_key_pressed(ctx, egui::Key::S);
    // An open confirmation owns the keyboard: Esc answers it (below), and
    // no window shortcut runs behind it.
    let modal = model.has_modal();
    let conflict_modal = model
        .conflict
        .as_ref()
        .is_some_and(|(_, c)| c.confirm_reload);
    if esc && !conflict_modal && !egui::Popup::is_any_open(ctx) {
        if model.confirm_discard {
            model.confirm_discard = false;
        } else if dirty {
            model.confirm_discard = true;
        } else {
            outcome = Some(TemplatesOutcome::Close);
        }
    } else if save_combo && !esc && dirty && !modal {
        outcome = Some(TemplatesOutcome::Save);
    }

    #[derive(Clone, Copy)]
    enum FooterClick {
        Reset,
        Cancel,
        Save,
    }
    let mut footer_click = None;
    let slot = model.selected_slot();
    // No confirmation: this only rewrites a buffer, and Cancel still
    // backs the whole session out.
    let resettable = (slot.customized() || (slot.override_present && !slot.remove_override))
        && !slot.read_only();
    widgets::transient_window(ui, |ui| {
        widgets::with_footer(
            ui,
            &[("Cmd+S", "save"), ("Esc", "close")],
            |ui| draw_body(ui, model, &mut outcome),
            |ui| {
                let reset = ui
                    .add_enabled_ui(resettable, |ui| {
                        widgets::button(ui, Kind::Ghost, "Reset to default", None)
                    })
                    .inner
                    .on_hover_text("Use the built-in template; Save removes the override file");
                if reset.clicked() {
                    footer_click = Some(FooterClick::Reset);
                }
                if widgets::button(ui, Kind::Secondary, "Cancel", None).clicked() {
                    footer_click = Some(FooterClick::Cancel);
                }
                let save = ui
                    .add_enabled_ui(dirty, |ui| widgets::button(ui, Kind::Primary, "Save", None))
                    .inner;
                if save.clicked() {
                    footer_click = Some(FooterClick::Save);
                }
            },
        );
    });
    match footer_click {
        Some(FooterClick::Reset) if resettable => {
            let selected = model.selected;
            model.slots[selected].reset_to_default();
        }
        // Route through the same dirty check as Esc so a stray click
        // cannot silently discard the working copies.
        Some(FooterClick::Cancel) if model.dirty() => model.confirm_discard = true,
        Some(FooterClick::Cancel) => outcome = Some(TemplatesOutcome::Close),
        Some(FooterClick::Save) if dirty => outcome = Some(TemplatesOutcome::Save),
        _ => {}
    }

    if model.confirm_discard {
        match widgets::confirm_modal(
            ctx,
            egui::Id::unique("clipt9n.templates.discard"),
            &Confirm {
                title: "Discard template changes?",
                body: "Your edits haven't been written to the templates folder.",
                confirm: "Discard",
                cancel: "Keep editing",
                danger: true,
            },
        ) {
            ConfirmOutcome::Open => {}
            ConfirmOutcome::Cancelled => model.confirm_discard = false,
            ConfirmOutcome::Confirmed => {
                model.confirm_discard = false;
                outcome = Some(TemplatesOutcome::Close);
            }
        }
    }

    outcome
}

fn draw_body(
    ui: &mut egui::Ui,
    model: &mut TemplatesModel,
    outcome: &mut Option<TemplatesOutcome>,
) {
    let full = ui.available_rect_before_wrap();
    let narrow = full.width() < crate::ui::settings::NARROW_WIDTH;
    if narrow {
        ui.scope_builder(UiBuilder::new().max_rect(full), |ui| {
            draw_content(ui, model, true, outcome);
        });
        return;
    }
    let p = theme::palette(ui);
    let list_rect = Rect::from_min_size(full.min, vec2(LIST_WIDTH, full.height()));
    ui.painter().rect_filled(list_rect, 0, p.surface_2);
    ui.painter().vline(
        list_rect.right() - 0.5,
        list_rect.y_range(),
        Stroke::new(1.0, p.border_soft),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(list_rect.shrink2(vec2(space::S, space::M)))
            .layout(Layout::top_down(Align::Min)),
        |ui| draw_kind_list(ui, model),
    );
    let content = Rect::from_min_max(pos2(list_rect.right(), full.top()), full.max);
    ui.scope_builder(UiBuilder::new().max_rect(content), |ui| {
        draw_content(ui, model, false, outcome);
    });
}

fn draw_kind_list(ui: &mut egui::Ui, model: &mut TemplatesModel) {
    let p = theme::palette(ui);
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.add_space(space::XS);
    ui.horizontal(|ui| {
        ui.add_space(space::M);
        ui.add(
            egui::Label::new(text::caption_strong("TEMPLATES").color(p.ink_3)).selectable(false),
        );
    });
    ui.add_space(space::XS);
    for index in 0..model.slots.len() {
        if draw_kind_row(ui, &model.slots[index], model.selected == index) {
            model.selected = index;
        }
    }
}

/// One row of the kind list: name, and a status line (colour dot + short
/// label). Selection is the shared `accent_soft` fill + 3px bar. Returns
/// true when clicked.
fn draw_kind_row(ui: &mut egui::Ui, slot: &TemplateSlot, active: bool) -> bool {
    let label = slot.kind.label();
    let (badge, tone) = slot_badge(slot);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW), Sense::click());
    let name = format!("{label} template ({})", slot_status(slot));
    resp.widget_info(move || egui::WidgetInfo::selected(egui::Role::Button, true, active, &name));

    if ui.is_rect_visible(rect) {
        let p = theme::palette(ui);
        let painter = ui.painter();
        if active {
            painter.rect_filled(
                rect,
                RADIUS_CONTROL,
                Palette::over(p.accent_soft, p.surface_2),
            );
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(rect.left(), rect.top() + 9.0),
                    vec2(3.0, rect.height() - 18.0),
                ),
                2,
                p.accent_text,
            );
        } else if resp.hovered() {
            painter.rect_filled(rect, RADIUS_CONTROL, p.surface_3);
        }
        let x = rect.left() + space::M + 2.0;
        let font = if active {
            theme::strong_font(ui.ctx(), theme::size::BODY)
        } else {
            egui::FontId::proportional(theme::size::BODY)
        };
        painter.text(
            pos2(x, rect.top() + 17.0),
            Align2::LEFT_CENTER,
            label,
            font,
            if active { p.ink } else { p.ink_2 },
        );
        let color = match tone {
            Tone::Bad => p.bad,
            Tone::Warn => p.warn,
            Tone::Accent => p.accent_text,
            Tone::Good => p.good,
            Tone::Neutral => p.ink_3,
        };
        let y = rect.top() + 35.0;
        painter.circle_filled(pos2(x + 3.0, y), 3.0, color);
        painter.text(
            pos2(x + 12.0, y),
            Align2::LEFT_CENTER,
            badge,
            egui::FontId::proportional(theme::size::CAPTION),
            color,
        );
        widgets::focus_ring(ui, &resp);
    }
    resp.clicked()
}

fn draw_content(
    ui: &mut egui::Ui,
    model: &mut TemplatesModel,
    narrow: bool,
    outcome: &mut Option<TemplatesOutcome>,
) {
    let p = theme::palette(ui);
    let mx = if narrow { space::L } else { space::XL } as i8;
    let id = egui::Id::unique("clipt9n.templates.body");
    let bottom_margin = Margin {
        left: mx,
        right: mx,
        top: space::S as i8,
        bottom: space::M as i8,
    };
    let bottom = |ui: &mut egui::Ui, model: &TemplatesModel| {
        ui.spacing_mut().item_spacing.y = space::S;
        draw_variables(ui, model);
        if !model.err_msg.is_empty() {
            widgets::banner(ui, Tone::Bad, &model.err_msg);
        }
    };
    let middle = |ui: &mut egui::Ui, model: &mut TemplatesModel| {
        egui::Frame::new()
            .inner_margin(Margin::symmetric(mx, 0))
            .show(ui, |ui| {
                if model.preview_open {
                    draw_preview(ui, model);
                } else {
                    draw_source_editor(ui, model);
                }
            });
    };

    if crate::ui::glossary::bands::stacked(ui, id, EDITOR_MIN) {
        // Short window with banners up: everything scrolls together and
        // the editor keeps a usable fixed height.
        let (mut top_h, mut bottom_h) = (0.0, 0.0);
        ScrollArea::vertical()
            .id_salt("templates_stacked")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                top_h = draw_header_band(ui, model, narrow, mx, outcome);
                let w = ui.available_width();
                ui.allocate_ui_with_layout(
                    vec2(w, STACKED_EDITOR),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_height(STACKED_EDITOR);
                        middle(ui, model);
                    },
                );
                bottom_h = egui::Frame::new()
                    .inner_margin(bottom_margin)
                    .show(ui, |ui| bottom(ui, model))
                    .response
                    .rect
                    .height();
                crate::ui::widgets::reveal_keyboard_focus(ui);
            });
        crate::ui::glossary::bands::record(ui, id, top_h, bottom_h);
        return;
    }

    let top_h = draw_header_band(ui, model, narrow, mx, outcome);
    // Variables and a save error stay pinned above the footer; the editor
    // (or preview) claims the height in between.
    let bottom_h = egui::Panel::bottom("templates_variables")
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(p.surface)
                .inner_margin(bottom_margin),
        )
        .show(ui, |ui| bottom(ui, model))
        .response
        .rect
        .height();
    middle(ui, model);
    crate::ui::glossary::bands::record(ui, id, top_h, bottom_h);
}

/// Smallest editor height before the body scrolls as a whole.
const EDITOR_MIN: f32 = 120.0;
/// Editor height while the body scrolls as a whole.
const STACKED_EDITOR: f32 = 220.0;

/// Title (or the kind selector when narrow), Edit | Preview, the file
/// path, banners and the conflict banner. Returns the band's height.
fn draw_header_band(
    ui: &mut egui::Ui,
    model: &mut TemplatesModel,
    narrow: bool,
    mx: i8,
    outcome: &mut Option<TemplatesOutcome>,
) -> f32 {
    let p = theme::palette(ui);
    egui::Frame::new()
        .inner_margin(Margin {
            left: mx,
            right: mx,
            top: space::L as i8,
            bottom: space::M as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            ui.horizontal(|ui| {
                ui.set_min_height(theme::control_height(ui.ctx()));
                if narrow {
                    let shown = {
                        let s = model.selected_slot();
                        format!("{} · {}", s.kind.label(), slot_badge(s).0)
                    };
                    // Leave room for Edit | Preview: at 125% zoom of the
                    // minimum window a fixed 200pt selector ran under it.
                    let seg = widgets::segmented_width(ui, &["Edit", "Preview"]);
                    let width = (ui.available_width() - seg - 2.0 * ui.spacing().item_spacing.x)
                        .clamp(80.0, 200.0);
                    let combo = egui::ComboBox::from_id_salt("templates_kind")
                        .selected_text(text::body_strong(shown).color(p.ink))
                        .width(width);
                    widgets::combo_box(ui, combo, |ui| {
                        for i in 0..model.slots.len() {
                            let s = &model.slots[i];
                            let item = format!("{} · {}", s.kind.label(), slot_badge(s).0);
                            widgets::menu_value(ui, &mut model.selected, i, item);
                        }
                    })
                    .accessible_name("Template");
                } else {
                    ui.add(
                        egui::Label::new(
                            text::title(model.selected_slot().kind.label()).color(p.ink),
                        )
                        .selectable(false),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    widgets::segmented(
                        ui,
                        &mut model.preview_open,
                        &[(false, "Edit"), (true, "Preview")],
                    );
                });
            });
            let slot = model.selected_slot();
            let path = if slot.read_only() {
                format!("{} — override disabled in config.toml", model.dir_display)
            } else {
                format!("{}{}", model.dir_display, file_name(&slot.rel_path))
            };
            ui.add(
                egui::Label::new(text::mono(path).color(p.ink_3))
                    .truncate()
                    .selectable(false),
            );
            let slot = model.selected_slot();
            if let Some(what) = unchecked(slot.kind).filter(|_| slot.customized()) {
                let note = format!("With an edited template, clipt9n doesn't look for {what}, and it sends long text in one piece.");
                ui.add(
                    egui::Label::new(text::small(note).color(p.ink_3))
                        .wrap()
                        .selectable(false),
                );
            }
            draw_banners(ui, model);
            if let Some((_, conflict)) = model.conflict.as_mut() {
                ui.add_space(space::XS);
                if let Some(action) = crate::ui::conflict::draw(ui, conflict) {
                    *outcome = Some(TemplatesOutcome::Conflict(action));
                }
            }
        })
        .response
        .rect
        .height()
}

/// What isn't looked for in results of an edited template: it can ask for
/// something else. The words name only what the action has.
fn unchecked(kind: TemplateKind) -> Option<&'static str> {
    match kind {
        TemplateKind::Translate => {
            Some("missing paragraphs, changed numbers or unused glossary terms")
        }
        TemplateKind::FixGrammar => Some("missing paragraphs or changed numbers"),
        TemplateKind::Rewrite => Some("changed numbers"),
        TemplateKind::Custom => None,
    }
}

/// The file name portion of a configured override path, for display
/// next to the directory. Paths are relative and confined, so this is
/// presentation only.
fn file_name(rel_path: &str) -> String {
    std::path::Path::new(rel_path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| rel_path.to_owned())
}

fn draw_banners(ui: &mut egui::Ui, model: &TemplatesModel) {
    let slot = model.selected_slot();
    if let Some(err) = slot.load_error.as_deref() {
        ui.add_space(space::XS);
        widgets::banner(
            ui,
            Tone::Bad,
            &format!(
                "{err}. The editor loaded the built-in default instead; saving replaces the \
                 file with what you see below."
            ),
        );
    }
    if slot.read_only() {
        ui.add_space(space::XS);
        widgets::banner(
            ui,
            Tone::Warn,
            "config.toml sets this template's override path to an empty string, so the \
             built-in below is what runs and this editor has nowhere to write. Set \
             [templates] to a path under the config folder to edit it here.",
        );
    }
}

fn draw_source_editor(ui: &mut egui::Ui, model: &mut TemplatesModel) {
    // Exactly the height left (however small at the minimum window size
    // with banners up): a minimum here would overlap the variables strip.
    let height = ui.available_height().max(0.0);
    // `TextEdit` sizes itself in rows, so an explicit count is the only
    // way to make it fill the pane; without it a short template leaves
    // a band of empty pane below the box.
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace);
    let rows = (((height - 2.0 * space::S) / row_height).floor() as usize).max(1);
    let read_only = model.selected_slot().read_only();
    let label = format!("{} template source", model.selected_slot().kind.label());
    let session = model.session;
    let slot = &mut model.slots[model.selected];

    ScrollArea::vertical()
        .id_salt(("templates_source", slot.kind.name()))
        .max_height(height)
        .min_scrolled_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let edit = TextEdit::multiline(&mut slot.source)
                .id(session.field_id(("template", slot.kind.name())))
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY)
                .desired_rows(rows)
                .margin(Margin::symmetric(space::M as i8, space::S as i8))
                .interactive(!read_only)
                .hint_text("Template source (minijinja)");
            let resp = ui.add(edit);
            resp.widget_info(move || {
                egui::WidgetInfo::labeled(egui::Role::TextInput, !read_only, &label)
            });
        });
}

/// The variables this kind accepts, as static code pills whose tooltip
/// says what each holds.
fn draw_variables(ui: &mut egui::Ui, model: &TemplatesModel) {
    let p = theme::palette(ui);
    let slot = model.selected_slot();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.add(
            egui::Label::new(text::caption_strong("VARIABLES").color(p.ink_3)).selectable(false),
        );
        ui.add_space(2.0);
        for name in slot.kind.variables() {
            code_pill(ui, &format!("{{{{ {name} }}}}"), variable_help(name));
        }
        ui.add_space(2.0);
        ui.add(
            egui::Label::new(text::small("Others are rejected on Save.").color(p.ink_3))
                .selectable(false),
        );
    });
}

/// A non-interactive monospace pill (`{{ name }}`) with a tooltip.
fn code_pill(ui: &mut egui::Ui, code: &str, help: &str) {
    let p = theme::palette(ui);
    let galley = ui.painter().layout_no_wrap(
        code.to_owned(),
        egui::FontId::monospace(theme::size::CAPTION),
        p.ink_2,
    );
    let size = vec2(galley.size().x + 2.0 * 6.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let name = code.to_owned();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
    if ui.is_rect_visible(rect) {
        ui.painter().rect(
            rect,
            4,
            p.surface_3,
            Stroke::new(1.0, p.border_soft),
            egui::StrokeKind::Inside,
        );
        ui.painter().galley(
            (rect.center() - galley.size() / 2.0).round(),
            galley,
            p.ink_2,
        );
    }
    resp.on_hover_text(help);
}

fn draw_preview(ui: &mut egui::Ui, model: &TemplatesModel) {
    let p = theme::palette(ui);
    let slot = model.selected_slot();
    ui.add(
        egui::Label::new(text::small("Preview — rendered with sample values").color(p.ink_3))
            .selectable(false),
    );
    ui.add_space(space::XS);
    match crate::llm::templates::render_preview(&slot.source, slot.kind) {
        Ok(rendered) => {
            let h = ui.available_height().max(2.0 * space::S + 2.0);
            egui::Frame::new()
                .fill(p.surface_2)
                .stroke(Stroke::new(1.0, p.border_soft))
                .corner_radius(RADIUS_CARD)
                .inner_margin(Margin::symmetric(space::M as i8, space::S as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ScrollArea::vertical()
                        .id_salt("templates_preview_body")
                        .max_height(h - 2.0 * space::S - 2.0)
                        .min_scrolled_height(h - 2.0 * space::S - 2.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(text::mono(rendered).color(p.ink))
                                    .wrap()
                                    .selectable(true),
                            );
                        });
                });
        }
        Err(e) => {
            widgets::banner(ui, Tone::Bad, &e.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> TemplatesModel {
        TemplatesModel {
            dir_display: "/cfg/templates/".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_fresh_model_is_clean_and_uncustomized() {
        let m = model();
        assert!(!m.dirty());
        assert_eq!(m.slots.len(), 4);
        assert!(m.slots.iter().all(|s| !s.customized()));
        assert!(m.slots.iter().all(|s| slot_status(s) == "default"));
    }

    #[test]
    fn editing_a_slot_marks_the_model_dirty_and_customized() {
        let mut m = model();
        m.slots[0].source.push_str("\nextra");
        assert!(m.dirty());
        assert!(m.slots[0].customized());
        assert_eq!(slot_status(&m.slots[0]), "custom");
        // Other slots are unaffected.
        assert!(!m.slots[1].customized());
    }

    #[test]
    fn typing_a_change_back_out_clears_dirty() {
        let mut m = model();
        let before = m.slots[2].source.clone();
        m.slots[2].source.push('x');
        assert!(m.dirty());
        m.slots[2].source = before;
        assert!(!m.dirty());
    }

    /// A slot loaded from a customized file is dirty-free but still
    /// reports "custom" — the two flags answer different questions.
    #[test]
    fn a_loaded_override_is_customized_but_not_dirty() {
        let mut m = model();
        m.slots[1].source = "Custom text {{ glossary_block }}".into();
        m.slots[1].original = m.slots[1].source.clone();
        assert!(!m.dirty());
        assert!(m.slots[1].customized());
    }

    #[test]
    fn an_empty_configured_path_is_read_only() {
        let mut m = model();
        m.slots[0].rel_path = String::new();
        assert!(m.slots[0].read_only());
        assert_eq!(slot_status(&m.slots[0]), "off");
        assert!(!m.slots[1].read_only());
    }

    #[test]
    fn read_only_wins_over_customized_in_the_status_line() {
        let mut m = model();
        m.slots[0].rel_path = String::new();
        m.slots[0].source = "edited".into();
        assert_eq!(slot_status(&m.slots[0]), "off");
    }

    #[test]
    fn file_name_shows_the_leaf_of_a_nested_override_path() {
        assert_eq!(file_name("templates/translate.j2"), "translate.j2");
        assert_eq!(file_name("translate.j2"), "translate.j2");
    }

    #[test]
    fn every_kind_lists_its_own_variables() {
        let m = model();
        let translate = m.slots[0].kind.variables();
        assert!(translate.contains(&"target_language"));
        let custom = m.slots[3].kind.variables();
        assert!(custom.contains(&"user_instruction"));
        assert!(!custom.contains(&"target_language"));
        // glossary_block is available everywhere.
        assert!(m
            .slots
            .iter()
            .all(|s| s.kind.variables().contains(&"glossary_block")));
    }
}
