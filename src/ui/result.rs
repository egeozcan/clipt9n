//! Review result window (design plan §4.4). Shown when review was on
//! (checkbox or Shift), and wherever a clipboard write failed.
//!
//! Header "Review result · <action>", a warning if the result looks
//! damaged ([`check`]), an optional banner (copy failure,
//! "you copied something else meanwhile"), the buttons that work on the
//! result ([`Tools`]), a scrollable result card in a reading style, a
//! collapsible **Source** (collapsed by default, remembered for the
//! session), and a footer with **Discard** (danger ghost), **Later**
//! (secondary) and **Copy** (primary). Enter = Copy, Esc = Later — Esc is
//! never destructive; only Discard drops a result.

mod changes;
mod height;
mod memory;
mod place;
mod tools;

use egui::text::CCursor;
use egui::text_selection::CCursorRange;
use egui::widgets::text_edit::TextEditState;
use egui::{Context, Id, Stroke};

pub use changes::Changes;
pub use height::{source_open, wanted_height, WIDTH};
pub use memory::{memory_seen, MemoryRow, Says, Seen};
pub(super) use memory::{ADD, DISMISS};
pub use tools::{Next, Refine, Refinement, Tools, Typed};

use height::{divide, keep_height, source_open_id, Rows, CARD_FRAME};
use place::{reading_job, Scroll, View};
use tools::Shown;

use crate::ui::check::{self, CheckView};
use crate::ui::theme::{self, size, space, text, RADIUS_CARD};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// View model for the Review result window.
#[derive(Debug, Clone, Default)]
pub struct ResultModel {
    /// `result_text` is the text from before a replacement, not a result:
    /// it has no source of its own to show.
    pub original: bool,
    /// The result text. Typing into the open editor changes it.
    pub result_text: String,
    /// The action that produced it ("Translate to Deutsch").
    pub action_label: String,
    /// Character count of the source text.
    pub source_char_count: usize,
    /// The source text (shown under the collapsible Source).
    pub source_text: String,
    /// Error / notice above the result. `None` → no banner.
    pub banner: Option<String>,
    /// The banner has a button that closes it.
    pub can_close_banner: bool,
    /// What looks damaged in the result. `None` → nothing is said.
    pub check: Option<CheckView>,
    /// The held result shown: scroll state is keyed by it, so a new
    /// result opens at the top and reopening this one keeps its place.
    pub item_id: u64,
    /// The buttons that work on the result. An original has none.
    pub tools: Option<Tools>,
    /// What the translation memory does with the text.
    pub memory: MemoryRow,
}

/// Banner text for a failed clipboard write (spec §4.4, B7).
pub const COPY_FAILED: &str =
    "Couldn't write to the clipboard. Try again, or select the text and copy it manually.";

/// Banner text when an automatic copy was skipped because the clipboard
/// changed after the source was captured (spec §5).
pub const CLIPBOARD_CHANGED: &str = "You copied something else meanwhile — result held";

/// Under a text whose source had formatting that Copy doesn't bring back: the
/// first of these that fits.
const COPIES_PLAIN: [&str; 2] = ["Copies without formatting", "No formatting"];

/// Banner over the text that an unconfirmed replacement was made from.
pub const BEFORE_REPLACEMENT: &str = "This is the text before the last replacement.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultOutcome {
    /// Copy the result to the clipboard and dismiss.
    Copy,
    /// Hide without losing anything: the result goes to Held work.
    Later,
    /// Explicitly drop the result.
    Discard,
    /// Show what was changed, or only the text.
    Changes(bool),
    /// Open or close the editor.
    Edit(bool),
    /// Show another version of the text, counted from 0.
    Show(usize),
    /// Let the service change the text.
    Refine(Refinement),
    /// Close the banner.
    CloseNotice,
    /// Whether to remember the text when it is copied.
    Remember(bool),
    /// Send the source of a saved translation after all.
    TranslateAgain,
    /// Show the corrections that were sent with this text.
    ShowSent,
    /// Put the suggested term into the glossary.
    AddToGlossary,
    /// Don't suggest it any more.
    DismissSuggestion,
    /// Open the question whether to remember texts.
    AskAboutMemory,
    /// The answer to it.
    TurnMemoryOn(bool),
    /// Close it without an answer.
    CloseQuestion,
    /// Delete the saved translation from the memory.
    Forget,
    /// Put it back.
    UndoForget,
}

fn copy_enabled_id() -> Id {
    Id::unique("clipt9n.review.copy_enabled")
}

/// Whether the last [`draw`] showed the whole Review content — banner,
/// result card and Source row — inside the window. Until it does (the
/// first frame can still have the previous view's smaller size), Copy and
/// Enter→Copy stay off: the user must see what they are about to copy.
pub fn copy_enabled(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(copy_enabled_id()))
        .unwrap_or(false)
}

/// Whether the last [`draw`] had room for the [`Tools`].
fn tools_shown_id() -> Id {
    Id::unique("clipt9n.review.tools_shown")
}

/// Typing changes `model.result_text`; the caller compares.
pub fn draw(ui: &mut egui::Ui, model: &mut ResultModel) -> Option<ResultOutcome> {
    let mut clicked = None;
    widgets::transient_window(ui, |ui| {
        let title = if model.original {
            "Original text"
        } else {
            "Review result"
        };
        let shown = model.tools.as_ref().and_then(|tools| tools.shown.as_ref());
        let subtitle = match shown {
            Some(shown) => format!("{} · {shown}", model.action_label),
            None => model.action_label.clone(),
        };
        widgets::header(ui, title, Some(&subtitle), |_| {});
        let body_size = ui.available_size() - egui::vec2(0.0, widgets::footer_height(ui.ctx()));
        let rows = divide(ui.ctx(), model, body_size.x, body_size.y);
        keep_height(ui.ctx(), model, rows);
        ui.ctx()
            .data_mut(|d| d.insert_temp(tools_shown_id(), rows.tools));
        let editing = model.tools.as_ref().is_some_and(|t| t.editing.is_some());
        let waits = model.tools.as_ref().is_some_and(|t| t.waits);
        let enter_waits = model.tools.as_ref().is_some_and(|t| t.enter_waits);
        let has_tools = rows.tools != Shown::None;
        // The last ones go when there is no room.
        let hints: &[widgets::Hint<'_>] = if editing {
            &[("Esc", "done"), ("Cmd+Enter", "copy")]
        } else if enter_waits && !has_tools {
            &[("Enter", "after a pause"), ("Esc", "later")]
        } else if enter_waits {
            &[
                ("Enter", "after a pause"),
                ("A–Z", "after a pause"),
                ("Esc", "later"),
            ]
        } else if has_tools && waits {
            &[
                ("A–Z", "after a pause"),
                ("Enter", "copy"),
                ("Esc", "later"),
            ]
        } else if has_tools {
            &[("Enter", "copy"), ("Esc", "later"), ("E", "edit")]
        } else {
            &[("Enter", "copy"), ("Esc", "later")]
        };
        let mut tool = None;
        widgets::with_footer(
            ui,
            hints,
            |ui| tool = body(ui, model, rows),
            |ui| {
                if widgets::button(ui, Kind::DangerGhost, "Discard", None).clicked() {
                    clicked = Some(ResultOutcome::Discard);
                }
                if widgets::button(ui, Kind::Secondary, "Later", None).clicked() {
                    clicked = Some(ResultOutcome::Later);
                }
                // The body is laid out first: this pass's fit is in place.
                let copy = ui.add_enabled_ui(copy_enabled(ui.ctx()), |ui| {
                    widgets::button(ui, Kind::Primary, "Copy", Some(Icon::Copy))
                });
                if copy.inner.clicked() {
                    clicked = Some(ResultOutcome::Copy);
                }
            },
        );
        clicked = clicked.or(tool);
    });
    // What is behind the question does nothing.
    let answer = model.memory.ask(ui.ctx());
    if model.memory.question {
        answer
    } else {
        clicked
    }
}

impl ResultModel {
    fn is_plain(&self) -> bool {
        self.tools.as_ref().is_some_and(|tools| tools.is_plain)
    }
}

/// What a letter typed in this pass does: it presses its button, if that is
/// on screen. Call after [`draw`].
pub fn typed(ctx: &Context, model: &ResultModel) -> Option<Typed> {
    let shown = ctx.data(|d| d.get_temp(tools_shown_id()));
    model.tools.as_ref()?.typed(ctx, shown.unwrap_or_default())
}

/// Lays out the body and records whether all of it fits inside the body
/// rect (above the pinned footer) for [`copy_enabled`].
fn body(ui: &mut egui::Ui, model: &mut ResultModel, rows: Rows) -> Option<ResultOutcome> {
    let p = theme::palette(ui);
    let limit = ui.max_rect();
    let mut clicked = None;
    let frame = egui::Frame::new()
        .inner_margin(egui::Margin {
            left: space::L as i8,
            right: space::L as i8,
            top: space::M as i8,
            bottom: space::S as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            match &model.check {
                Some(view) => check::banner(ui, view, model.item_id, rows.check),
                None if rows.check > 0.0 => check::solved(ui, rows.check),
                None => {}
            }
            if let Some(banner) = &model.banner {
                if notice(ui, banner, model.can_close_banner, rows.short_notice) {
                    clicked = Some(ResultOutcome::CloseNotice);
                }
            }
            if let Some(tools) = model.tools.as_ref().filter(|_| rows.tools != Shown::None) {
                clicked = clicked.or(tools.draw(ui, rows.tools));
            }
            announce(ui, model, rows);
            card(ui, model, rows);
            let memory = &model.memory.line(rows.source_row);
            let mut seen = Seen {
                line: rows.memory,
                says: rows.memory && memory.says.is_some(),
                tick: rows.memory && memory.has_long_tick(),
            };
            if rows.memory {
                let address = model.tools.as_ref().filter(|_| rows.tools == Shown::All);
                let address = address.and_then(Tools::address);
                clicked = clicked.or(memory.draw(ui, address));
            }
            if !rows.source_row {
                memory::keep_seen(ui.ctx(), seen);
                return;
            }
            let mut open = source_open(ui.ctx());
            let full_width = ui.available_width();
            // An id of its own: rows that come and go above it would change
            // it, and take the focus from the button.
            let row = egui::UiBuilder::new()
                .scope_id(Id::unique(("clipt9n.review.source_row", model.item_id)))
                .layout(egui::Layout::left_to_right(egui::Align::Center))
                .max_rect(egui::Rect::from_min_size(
                    ui.cursor().min,
                    egui::vec2(ui.available_width(), theme::control_height(ui.ctx())),
                ));
            let toggle = ui.scope_builder(row, |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                let toggle = widgets::button(
                    ui,
                    Kind::Ghost,
                    "Source",
                    Some(if open {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    }),
                );
                if toggle.clicked() {
                    open = !open;
                    ui.ctx().data_mut(|d| d.insert_temp(source_open_id(), open));
                }
                let note = model.tools.as_ref().filter(|tools| {
                    rows.tools == Shown::All && tools.needs_room_for_note(ui.ctx(), full_width)
                });
                let caption = |text: &str| {
                    let font = egui::FontId::proportional(size::CAPTION);
                    ui.painter().layout_no_wrap(text.to_owned(), font, p.ink_3)
                };
                let whole_note = |tools: &Tools| space::M + tools.note_width(ui.ctx());
                let whole_note = note.map_or(0.0, whole_note);
                // The address of a request can be shortened, but not left out.
                let least_note = note.map_or(0.0, |_| space::M + tools::LEAST_NOTE);
                let least_note = least_note.min(whole_note);
                // Each with the room for the note beside it.
                let abouts: Vec<_> = if model.is_plain() {
                    let [long, short] = COPIES_PLAIN.map(caption);
                    vec![(long, whole_note), (short, least_note)]
                } else if note.is_none() {
                    let now = model.result_text.chars().count();
                    let count = format!("{} → {now} chars", model.source_char_count);
                    vec![(caption(&count), 0.0)]
                } else {
                    Vec::new()
                };
                // That something is lost is more important than what the tick
                // is called.
                let others = match abouts.last() {
                    Some((plain, note)) if model.is_plain() => plain.size().x + note,
                    _ => least_note,
                };
                let room = ui.available_width() - others;
                let short = memory.short(ui.ctx(), rows.memory, room);
                if let Some(short) = short {
                    clicked = clicked.or(memory.draw_short(ui, short));
                    seen.tick |= memory.tick.is_some();
                }
                // In a narrow window it goes: overflowing, it would switch
                // Copy off.
                let room = ui.available_width();
                let mut about = abouts.into_iter();
                let about = about.find(|(about, note)| about.size().x + note <= room);
                let about = about.map(|(about, _)| about);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(about) = about {
                        ui.add(egui::Label::new(about).selectable(false));
                    }
                    if let Some(tools) = note {
                        ui.add_space(space::M - space::S);
                        tools.note(ui);
                    }
                });
                toggle.id
            });
            memory::keep_seen(ui.ctx(), seen);
            let toggle = toggle.inner;
            // Opened just now, it gets its room in the next pass.
            let source = (open && rows.source > 0.0).then(|| {
                egui::ScrollArea::vertical()
                    .id_salt(("clipt9n.review.source", model.item_id))
                    .max_height(rows.source)
                    .min_scrolled_height(rows.source)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(text::body(&model.source_text).color(p.ink_2))
                                .wrap()
                                .selectable(true),
                        )
                        .id
                    })
                    .inner
            });
            // A disclosure: expose its state, and the text it reveals.
            widgets::mark_disclosure(ui.ctx(), toggle, open);
            if let Some(source) = source {
                ui.ctx().accesskit_node_builder(toggle, |node| {
                    node.push_controlled(source.accesskit_id());
                });
            }
        });
    let content = frame.response.rect;
    let fits = content.top() >= limit.top() - 0.5 && content.bottom() <= limit.bottom() + 0.5;
    let fits = fits && content.right() <= limit.right() + 0.5;
    // Everything was deleted: nothing to copy.
    let copy = fits && !model.result_text.trim().is_empty();
    ui.ctx()
        .data_mut(|d| d.insert_temp(copy_enabled_id(), copy));
    clicked
}

/// The banner, in one line if it is `short`. Returns whether the user closed
/// it.
fn notice(ui: &mut egui::Ui, text: &str, can_close: bool, short: bool) -> bool {
    let banner = match short {
        true => widgets::banner_line,
        false => widgets::banner,
    };
    if !can_close {
        banner(ui, Tone::Bad, text);
        return false;
    }
    let width = ui.available_width() - close_width(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::XS;
        ui.scope(|ui| {
            ui.set_max_width(width);
            banner(ui, Tone::Bad, text);
        });
        widgets::icon_button(ui, Icon::X, "Close message").clicked()
    })
    .inner
}

/// Room for the button that closes the banner.
fn close_width(ctx: &Context) -> f32 {
    theme::control_height(ctx) + space::XS
}

/// Tell a screen reader what is on screen now, whenever that changes: a
/// key can show another text, and none of the controls says so.
fn announce(ui: &mut egui::Ui, model: &ResultModel, rows: Rows) {
    let Some(tools) = &model.tools else {
        return;
    };
    let shown = tools.shown.as_ref();
    let mut status = shown.unwrap_or(&model.action_label).clone();
    if let Some(number) = tools.version {
        status.push_str(&format!(", version {number}"));
    }
    if let Some(changes) = tools.open_changes().filter(|_| rows.tools != Shown::None) {
        let shown = changes.shown(ui.ctx(), &model.result_text);
        status.push_str(&format!(", {}", shown.heading));
    }
    if tools.is_plain {
        status.push_str(", copies without formatting");
    }
    say(ui, "status", &status);
    if tools.waits {
        let waits = if tools.enter_waits {
            "Enter and letters work after a pause"
        } else {
            "Letters work after a pause"
        };
        say(ui, "waits", waits);
    }
}

/// Text that only a screen reader has, and reads when it changes.
fn say(ui: &mut egui::Ui, name: &str, text: &str) {
    let id = Id::unique(("clipt9n.review", name));
    let at = egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::ZERO);
    ui.interact(at, id, egui::Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, text));
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_live(egui::accesskit::Live::Polite);
    });
}

/// The result, to read or to edit.
fn card(ui: &mut egui::Ui, model: &mut ResultModel, rows: Rows) {
    let p = theme::palette(ui);
    let width = ui.available_width();
    let editor = model.tools.as_ref().and_then(|tools| tools.editing);
    // Without the button that switches back, only the text is shown: it is
    // what Copy copies.
    let changes = model.tools.as_ref().filter(|_| rows.tools != Shown::None);
    let changes = changes.and_then(Tools::open_changes).cloned();
    // Typing makes a version, but doesn't move the text.
    let version = model.tools.as_ref().map_or(0, |tools| tools.edited_from);
    let (fill, border) = match editor {
        Some(_) => (p.input_fill(), p.control_border),
        None => (p.surface_2, p.border_soft),
    };
    let shown = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(space::M as i8, 10))
        .show(ui, |ui| {
            // Inner size = outer − margins − the 1 px stroke each side.
            ui.set_width(width - 2.0 * space::M - 2.0);
            let height = rows.card - CARD_FRAME;
            let place = Id::unique(("clipt9n.review.place", model.item_id, version));
            let mut scroll = Scroll::new(ui.ctx(), place, changes.is_some(), height);
            let view = |ui: &egui::Ui, text: &str, width| match &changes {
                Some(changes) => View::changes(ui, changes, text, width),
                None => View::text(ui, text, width),
            };
            let last_width = scroll.width().unwrap_or(ui.available_width());
            let last = view(ui, &model.result_text, last_width);
            let target = scroll.target(ui.ctx(), &last, last_width, editor.is_none());
            let mut area = egui::ScrollArea::vertical()
                .id_salt((
                    "clipt9n.review.result",
                    model.item_id,
                    version,
                    changes.is_some(),
                ))
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false]);
            let first_visible = last.first_visible(target.unwrap_or(scroll.last_offset()));
            if let Some(offset) = target {
                area = area.vertical_scroll_offset(offset);
            }
            let drawn = area.show(ui, |ui| {
                let width = ui.available_width();
                if let Some(id) = editor {
                    edit(ui, &mut model.result_text, id, height, first_visible);
                }
                // Laid out already, unless a scroll bar came or went, or
                // the user typed.
                let now = match width == last_width && editor.is_none() {
                    true => last,
                    false => view(ui, &model.result_text, width),
                };
                if editor.is_none() {
                    now.draw(ui);
                }
                (now, width)
            });
            let (now, width) = drawn.inner;
            scroll.done(ui.ctx(), &now, width, drawn.state.clamped_offset().y);
        });
    if editor.is_some_and(|id| ui.memory(|m| m.has_focus(id))) {
        ui.painter().rect_stroke(
            shown.response.rect,
            RADIUS_CARD,
            Stroke::new(2.0, p.accent_text),
            egui::StrokeKind::Inside,
        );
    }
}

/// The text field, which gets the focus when it opens. The user starts to
/// write at `start`.
fn edit(ui: &mut egui::Ui, text: &mut String, id: Id, height: f32, start: CCursor) {
    let p = theme::palette(ui);
    let last_id = Id::unique("clipt9n.review.last_editor");
    let pass = ui.ctx().cumulative_pass_nr();
    let last: Option<(Id, u64, f32)> = ui.data(|d| d.get_temp(last_id));
    let last = last.filter(|(last, at, _)| *last == id && at + 1 >= pass);
    let was_open = last.is_some();
    ui.data_mut(|d| d.insert_temp(last_id, (id, pass, height)));
    if !was_open {
        let mut state = TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(CCursorRange::one(start)));
        state.store(ui.ctx(), id);
    }
    let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, width: f32| {
        ui.fonts_mut(|f| f.layout_job(reading_job(text.as_str(), p, width)))
    };
    let output = egui::TextEdit::multiline(text)
        .id(id)
        .layouter(&mut layouter)
        .frame(egui::Frame::NONE)
        // The whole card takes a click.
        .min_size(egui::vec2(0.0, height))
        .desired_width(f32::INFINITY)
        .desired_rows(1)
        // Esc closes the editor, which is not the field's business.
        .event_filter(egui::EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
            tab: false,
        })
        .show(ui);
    ui.ctx()
        .accesskit_node_builder(id, |node| node.set_label("Result"));

    if !was_open {
        widgets::focus_and_reveal(ui, &output.response.response);
    }
    // A row above that comes or goes must not hide where the user writes.
    if let (Some((.., before)), Some(cursor)) = (last, output.cursor_range) {
        if (before - height).abs() > 0.5 {
            let row = output.galley.pos_from_cursor(cursor.primary);
            let row = row.translate(output.galley_pos.to_vec2());
            ui.scroll_to_rect(row.expand(space::XS), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::{NodeT, Queryable};
    use egui_kittest::Harness;
    use std::sync::{Arc, Mutex};

    fn run(model: ResultModel, button: &str) -> Option<ResultOutcome> {
        let out = Arc::new(Mutex::new(None));
        let out2 = Arc::clone(&out);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                if let Some(o) = draw(ui, &mut model.clone()) {
                    *out2.lock().unwrap() = Some(o);
                }
            });
        harness.run();
        harness.get_by_label(button).click();
        harness.run();
        let o = *out.lock().unwrap();
        o
    }

    /// Round-9 finding: the first Review frame can still have Translating's
    /// 520×176 size, where the clipboard-changed banner pushes the result
    /// into the footer clip. Copy (and Enter→Copy) stay off until the
    /// whole content fits; at the Review size they're on.
    #[test]
    fn copy_waits_until_the_review_content_fits_the_window() {
        let model = ResultModel {
            result_text: "Good morning. Please send me the invoice.".into(),
            action_label: "Translate to English".into(),
            source_char_count: 40,
            source_text: "Guten Morgen.".into(),
            banner: Some(CLIPBOARD_CHANGED.into()),
            can_close_banner: false,
            item_id: 1,
            original: false,
            tools: None,
            check: None,
            memory: Default::default(),
        };
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 176.0))
            .build_ui_state(
                |ui, m: &mut ResultModel| {
                    let _ = draw(ui, m);
                },
                model,
            );
        harness.run_steps(1);
        let enabled =
            |h: &Harness<'_, ResultModel>| !h.get_by_label("Copy").accesskit_node().is_disabled();
        assert!(
            !enabled(&harness),
            "Copy is off while the result is clipped"
        );
        assert!(!copy_enabled(&harness.ctx));
        harness.set_size(egui::vec2(520.0, 380.0));
        harness.run_steps(2);
        assert!(enabled(&harness), "Copy is on at the Review size");
        assert!(copy_enabled(&harness.ctx));
        harness.get_by_label("Source").click();
        harness.run_steps(2);
        assert!(enabled(&harness), "an expanded Source still fits");
    }

    /// Round-8 finding: one scroll id served every result, so a new long
    /// result opened deep in the previous one's offset. Keyed by the held
    /// id: a new result starts at the top, the same one keeps its place.
    #[test]
    fn scroll_state_is_per_result() {
        let long = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(120);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui_state(
                |ui, m: &mut ResultModel| {
                    let _ = draw(ui, m);
                },
                ResultModel {
                    result_text: long,
                    action_label: "Translate to English".into(),
                    item_id: 1,
                    ..Default::default()
                },
            );
        harness.run();
        let text = |h: &Harness<'_, ResultModel>| h.get_by_label_contains("Lorem ipsum").rect();
        let top0 = text(&harness);
        harness.hover_at(top0.left_top() + egui::vec2(20.0, 20.0));
        for _ in 0..10 {
            harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -200.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            });
            harness.run();
        }
        let scrolled = text(&harness);
        assert!(scrolled.top() < top0.top() - 100.0, "the result scrolled");

        harness.state_mut().item_id = 2;
        harness.run();
        assert_eq!(
            text(&harness).top(),
            top0.top(),
            "a new result opens at the top"
        );

        harness.state_mut().item_id = 1;
        harness.run();
        assert_eq!(
            text(&harness).top(),
            scrolled.top(),
            "reopening keeps its place"
        );
    }

    fn model(banner: Option<&str>) -> ResultModel {
        ResultModel {
            result_text: "Hallo".into(),
            action_label: "Translate to Deutsch".into(),
            source_char_count: 5,
            source_text: "Hello".into(),
            banner: banner.map(String::from),
            can_close_banner: false,
            item_id: 1,
            original: false,
            tools: None,
            check: None,
            memory: Default::default(),
        }
    }

    #[test]
    fn review_offers_discard_later_and_copy() {
        assert_eq!(run(model(None), "Copy"), Some(ResultOutcome::Copy));
        assert_eq!(run(model(None), "Later"), Some(ResultOutcome::Later));
        assert_eq!(run(model(None), "Discard"), Some(ResultOutcome::Discard));
    }

    #[test]
    fn copy_failure_banner_keeps_copy_enabled() {
        let out = Arc::new(Mutex::new(None));
        let out2 = Arc::clone(&out);
        let m = model(Some(COPY_FAILED));
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                if let Some(o) = draw(ui, &mut m.clone()) {
                    *out2.lock().unwrap() = Some(o);
                }
            });
        harness.run();
        harness.get_by_label(COPY_FAILED);
        harness.get_by_label("5 → 5 chars");
        harness.get_by_label("Copy").click();
        harness.run();
        assert_eq!(*out.lock().unwrap(), Some(ResultOutcome::Copy));
    }

    /// In the smallest window the notice takes the place of the buttons. It
    /// can be closed, and they are back.
    #[test]
    fn a_notice_can_be_closed_in_the_smallest_window() {
        let notice =
            "Couldn't change the text: the connection to api.anthropic.com failed. Your text is \
                      unchanged.";
        for width in [416.0, 480.0, 520.0] {
            let mut harness = Harness::builder()
                .with_context_setup(crate::ui::theme::install)
                .with_size(egui::vec2(width, 300.0))
                .build_ui_state(
                    |ui, m: &mut ResultModel| {
                        if draw(ui, m) == Some(ResultOutcome::CloseNotice) {
                            (m.banner, m.can_close_banner) = (None, false);
                        }
                    },
                    ResultModel {
                        can_close_banner: true,
                        tools: Some(Tools::default()),
                        ..model(Some(notice))
                    },
                );
            harness.run();
            let banner = harness.get_by_label(notice).rect();
            let close = harness.get_by_label("Close message");
            assert!(close.rect().left() >= banner.right(), "{width}");
            assert!(close.rect().right() <= width - space::L + 0.5, "{width}");
            assert!(copy_enabled(&harness.ctx), "{width}");
            close.click();
            harness.run();
            assert!(harness.query_by_label(notice).is_none());
            harness.get_by_label("Shorter");
        }
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(|ui| {
                draw(ui, &mut model(Some(COPY_FAILED)));
            });
        harness.run();
        assert!(harness.query_by_label("Close message").is_none());
    }

    /// Esc is the hint that stays when there is no room for all.
    #[test]
    fn the_footer_says_how_to_leave() {
        let field = Some(Id::unique("field"));
        // At 416 pt there was never room for more than one beside the
        // buttons.
        for (editing, widths) in [(None, &[464.0, 520.0][..]), (field, &[416.0, 464.0, 520.0])] {
            for &width in widths {
                let mut harness = Harness::builder()
                    .with_context_setup(crate::ui::theme::install)
                    .with_size(egui::vec2(width, 420.0))
                    .build_ui(|ui| {
                        let tools = Some(Tools {
                            editing,
                            ..Default::default()
                        });
                        draw(
                            ui,
                            &mut ResultModel {
                                tools,
                                ..model(None)
                            },
                        );
                    });
                harness.run();
                let leave = if editing.is_some() { "done" } else { "later" };
                assert!(harness.query_by_label(leave).is_some(), "{width}: {leave}");
            }
        }
    }

    #[test]
    fn source_is_collapsed_by_default_and_expands() {
        let m = model(None);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.clone());
            });
        harness.run();
        assert!(harness.query_by_label("Hello").is_none());
        harness.get_by_label("Source").click();
        harness.run();
        harness.get_by_label("Hello");
    }

    /// Round-4 finding: with Discard focused the footer still said
    /// "↵ copy", but Enter discards. The hint follows the focused control.
    #[test]
    fn the_enter_hint_follows_the_focused_button() {
        let m = model(None);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.clone());
            });
        harness.run();
        assert!(harness.query_by_label("copy").is_some(), "default: ↵ copy");
        harness.get_by_label("Discard").focus();
        harness.run();
        harness.run();
        assert!(harness.query_by_label("copy").is_none(), "no longer ↵ copy");
        assert!(harness.query_by_label("discard").is_some(), "↵ discard");
        harness.get_by_label("Later").focus();
        harness.run();
        harness.run();
        assert_eq!(
            harness.query_all_by_label("later").count(),
            2,
            "↵ later next to Esc later"
        );
    }

    /// Review round 6: the Source disclosure changed its chevron but
    /// exposed no expanded/collapsed state to assistive tech.
    #[test]
    fn the_source_disclosure_exposes_its_expanded_state_and_region() {
        use egui_kittest::kittest::NodeT;
        let m = model(None);
        let mut harness = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(egui::vec2(520.0, 380.0))
            .build_ui(move |ui| {
                let _ = draw(ui, &mut m.clone());
            });
        harness.run();
        let node = harness.get_by_label("Source");
        assert_eq!(node.accesskit_node().data().is_expanded(), Some(false));
        node.click();
        harness.run();
        let node = harness.get_by_label("Source");
        assert_eq!(node.accesskit_node().data().is_expanded(), Some(true));
        let controlled = node.accesskit_node().data().controls().to_vec();
        let region = harness.get_by_label("Hello");
        assert_eq!(controlled, vec![region.accesskit_node().locate().0]);
    }
}
