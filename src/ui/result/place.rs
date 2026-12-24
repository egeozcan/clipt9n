//! Where the reader is in the text: the card shows it as text, with its
//! changes marked, or in the editor, and going from one to another keeps
//! the place.

use std::sync::Arc;

use egui::text::{CCursor, LayoutJob};
use egui::{vec2, Context, Event, Galley, Id, Key, Label, Modifiers, Popup, Ui};

use super::changes::{Changes, Part, Shown, BREAK, SPACE};
use crate::ui::theme::{self, size, space, Palette};

/// The text as it is read and edited.
pub(super) fn reading_job(text: &str, p: &Palette, width: f32) -> LayoutJob {
    let font = egui::FontId::proportional(size::READING);
    let mut job = LayoutJob::simple(text.to_owned(), font, p.ink, width);
    job.keep_trailing_whitespace = true;
    for section in &mut job.sections {
        section.format.line_height = Some(size::READING_LINE);
    }
    job
}

/// What the card shows, laid out.
pub(super) struct View {
    galley: Arc<Galley>,
    /// The comparison, and the height of its heading.
    changes: Option<(Arc<Shown>, f32)>,
}

impl View {
    pub(super) fn text(ui: &Ui, text: &str, width: f32) -> Self {
        let job = reading_job(text, theme::palette(ui), width);
        Self {
            galley: ui.painter().layout_job(job),
            changes: None,
        }
    }

    pub(super) fn changes(ui: &Ui, changes: &Changes, now: &str, width: f32) -> Self {
        let shown = changes.shown(ui.ctx(), now);
        let job = shown.layout(theme::palette(ui), width);
        let heading = shown.heading_galley(ui).size().y.ceil() + space::S + space::XS;
        Self {
            galley: ui.painter().layout_job(job),
            changes: Some((shown, heading)),
        }
    }

    /// Text can be selected. Changes can't: a copy would contain the
    /// struck-out words as well.
    pub(super) fn draw(&self, ui: &mut Ui) {
        let mut label = Label::new(Arc::clone(&self.galley)).selectable(true);
        if let Some((shown, heading)) = &self.changes {
            ui.spacing_mut().item_spacing.y = 0.0;
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), *heading));
            shown.draw_heading(ui, rect.min);
            label = label.selectable(false);
        }
        let label = ui.add(label);
        if let Some((shown, _)) = &self.changes {
            shown.describe(&label);
        }
    }

    fn above(&self) -> f32 {
        self.changes.as_ref().map_or(0.0, |(_, heading)| *heading)
    }

    fn height(&self) -> f32 {
        self.above() + self.galley.size().y
    }

    /// The characters of the galley, and whether each one is a letter or
    /// sign of the text. Not what was removed, nor spaces and line ends:
    /// without them the same place has the same number in every view.
    fn letters(&self) -> impl Iterator<Item = bool> + '_ {
        let parts = self.changes.iter().flat_map(|(shown, _)| &shown.parts);
        let marked = parts.flat_map(|(part, text)| {
            text.chars().map(|c| {
                let sign = *part == Part::Added && matches!(c, BREAK | SPACE);
                *part != Part::Removed && !sign && !c.is_whitespace()
            })
        });
        let plain = self.changes.is_none().then(|| self.galley.text().chars());
        marked.chain(plain.into_iter().flatten().map(|c| !c.is_whitespace()))
    }

    /// The first letter of the row that starts nearest to `y`, counted from
    /// 0.
    fn letter_at(&self, y: f32) -> usize {
        let at = self.start_of_row(y + size::READING_LINE / 2.0).index.0;
        self.letters().take(at).filter(|own| *own).count()
    }

    /// The start of the row at `y`.
    fn start_of_row(&self, y: f32) -> CCursor {
        let y = (y - self.above()).max(0.0);
        self.galley.cursor_from_pos(vec2(0.0, y))
    }

    /// The start of the first row that is wholly visible with the view
    /// scrolled by `offset`.
    pub(super) fn first_visible(&self, offset: f32) -> CCursor {
        self.start_of_row(offset + size::READING_LINE - 1.0)
    }

    /// The top of the row with that letter.
    fn top_of(&self, letter: usize) -> f32 {
        let mut letters = self.letters().enumerate().filter(|(_, own)| *own);
        let at = letters.nth(letter).map_or(0, |(at, _)| at);
        self.row_of(at).0
    }

    /// Top and bottom of the row that shows the character `at`.
    fn row_of(&self, at: usize) -> (f32, f32) {
        let cursor = CCursor {
            index: at.into(),
            // Between two rows it is in both.
            prefer_next_row: true,
        };
        let row = self.galley.pos_from_cursor(cursor);
        (self.above() + row.top(), self.above() + row.bottom())
    }

    /// Top and bottom of the first change.
    fn first_change(&self) -> Option<(f32, f32)> {
        let (shown, _) = self.changes.as_ref()?;
        let change = shown.parts.iter().position(|(p, _)| *p != Part::Same)?;
        let before = shown.parts[..change].iter();
        let at: usize = before.map(|(_, text)| text.chars().count()).sum();
        Some(self.row_of(at))
    }
}

/// The place in one text, kept while Review is open and as long as the
/// result is held.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// In the view with the changes.
    changes: bool,
    offset: f32,
    /// The letter at the top.
    letter: usize,
    /// Width of the text: less when there is a scroll bar.
    width: f32,
    /// Why the view starts there, until the user scrolls.
    opened: Option<Opened>,
}

/// The view was opened at this letter in a card of this size. Its first
/// frames can still have another one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Opened {
    letter: usize,
    width: f32,
    height: f32,
}

pub(super) struct Scroll {
    id: Id,
    last: Option<Place>,
    changes: bool,
    height: f32,
    opened: Option<Opened>,
}

impl Scroll {
    /// `id` stands for the text, `changes` for the view and `height` for
    /// that of the card.
    pub(super) fn new(ctx: &Context, id: Id, changes: bool, height: f32) -> Self {
        Self {
            id,
            last: ctx.data(|d| d.get_temp(id)),
            changes,
            height,
            opened: None,
        }
    }

    pub(super) fn last_offset(&self) -> f32 {
        self.last.map_or(0.0, |last| last.offset)
    }

    /// The width that the text had last.
    pub(super) fn width(&self) -> Option<f32> {
        self.last.map(|last| last.width)
    }

    /// Where the view has to be scrolled to, if it doesn't stay where it is:
    /// it was just opened, or the user pressed a key (`keys`).
    pub(super) fn target(
        &mut self,
        ctx: &Context,
        view: &View,
        width: f32,
        keys: bool,
    ) -> Option<f32> {
        let here = self.last.filter(|last| last.changes == self.changes);
        let to = keys.then(|| scroll_keys(ctx, self.height)).flatten();
        let end = (view.height() - self.height).max(0.0);
        if let (Some(here), Some(to)) = (here, to) {
            return Some((here.offset + to).clamp(0.0, end));
        }
        let letter = match here {
            Some(here) => here.opened?.letter,
            None => self.last.map_or(0, |last| last.letter),
        };
        let opened = Opened {
            letter,
            width,
            height: self.height,
        };
        self.opened = Some(opened);
        if here.is_some_and(|here| here.opened == self.opened) {
            return None;
        }
        let top = match view.first_change() {
            // From the start, to the first change if it is out of sight.
            Some((top, bottom)) if letter == 0 && bottom > self.height => top - self.height / 3.0,
            _ if letter == 0 => 0.0,
            _ => view.top_of(letter),
        };
        Some(top.clamp(0.0, end))
    }

    /// The view was drawn, `width` wide and scrolled by `offset`.
    pub(super) fn done(self, ctx: &Context, view: &View, width: f32, offset: f32) {
        let here = self.last.filter(|last| last.changes == self.changes);
        let letter = match here {
            Some(here) if here.offset == offset && here.width == width => here.letter,
            _ => view.letter_at(offset),
        };
        let scrolled = self.opened.is_none()
            || here.is_some_and(|h| h.opened == self.opened && (h.offset - offset).abs() > 0.5);
        let opened = self.opened.filter(|_| !scrolled);
        if opened.is_some_and(|opened| opened.width != width) {
            ctx.request_repaint();
        }
        let place = Place {
            changes: self.changes,
            offset,
            letter,
            width,
            opened,
        };
        ctx.data_mut(|d| d.insert_temp(self.id, place));
    }
}

/// How far the keys of this pass scroll, while no control has them.
fn scroll_keys(ctx: &Context, height: f32) -> Option<f32> {
    if ctx.memory(|m| m.focused().is_some()) || Popup::is_any_open(ctx) {
        return None;
    }
    let line = size::READING_LINE;
    let page = (height - line).max(line);
    ctx.input(|i| {
        let mut by = None;
        for event in &i.events {
            let Event::Key {
                key,
                pressed: true,
                modifiers: Modifiers::NONE,
                ..
            } = event
            else {
                continue;
            };
            let step = match key {
                Key::ArrowUp => -line,
                Key::ArrowDown => line,
                Key::PageUp => -page,
                Key::PageDown => page,
                Key::Home => f32::NEG_INFINITY,
                Key::End => f32::INFINITY,
                _ => continue,
            };
            by = Some(match by {
                // Home and End go there, wherever it was.
                Some(before) if step.is_finite() => before + step,
                _ => step,
            });
        }
        by
    })
}

#[cfg(test)]
mod tests {
    use super::super::{draw, ResultModel, Tools};
    use super::*;
    use egui::epaint::ClippedShape;
    use egui::{Rect, Shape, Vec2};
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;

    type View<'a> = Harness<'a, ResultModel>;

    /// 40 lines of which some are too long for one row. `marks` replaces
    /// words of the text before.
    fn view<'a>(marks: &[(&str, &str)], open: bool) -> View<'a> {
        let line = |i| match i % 3 {
            0 => format!("Line {i}. And it goes on for a while, so that it takes two rows here.\n"),
            _ => format!("Line {i}.\n"),
        };
        let now: String = (0..40).map(line).collect();
        let mut from = now.clone();
        for (old, new) in marks {
            assert!(from.contains(new));
            from = from.replacen(new, old, 1);
        }
        let changes = Changes {
            from,
            mostly_from: 0.9,
            open,
        };
        let model = ResultModel {
            result_text: now.trim_end().into(),
            action_label: "Fix grammar".into(),
            source_text: "Source".into(),
            item_id: 1,
            tools: Some(Tools {
                changes: Some(changes),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut view = Harness::builder()
            .with_context_setup(theme::install)
            .with_size(Vec2::new(460.0, 460.0))
            .build_ui_state(
                |ui, model: &mut ResultModel| {
                    let _ = draw(ui, model);
                },
                model,
            );
        view.run();
        view
    }

    /// The part of the window with the text, and where `text` is.
    fn find(view: &View<'_>, text: &str) -> (Rect, Rect) {
        let found = view.output().shapes.iter().find_map(|shape| {
            let ClippedShape {
                clip_rect, shape, ..
            } = shape;
            let Shape::Text(shown) = shape else {
                return None;
            };
            let at = shown.galley.text().find(text)?;
            let at = shown.galley.text()[..at].chars().count();
            let row = shown.galley.pos_from_cursor(CCursor {
                index: at.into(),
                prefer_next_row: true,
            });
            Some((*clip_rect, row.translate(shown.pos.to_vec2())))
        });
        found.unwrap_or_else(|| panic!("no {text}"))
    }

    fn top(view: &View<'_>, text: &str) -> f32 {
        let (card, row) = find(view, text);
        row.top() - card.top()
    }

    fn is_visible(view: &View<'_>, text: &str) -> bool {
        let (card, row) = find(view, text);
        card.y_range().expand(0.5).contains(row.top())
            && card.y_range().expand(0.5).contains(row.bottom())
    }

    fn press(view: &mut View<'_>, key: Key) {
        view.key_press(key);
        view.run();
    }

    fn switch(view: &mut View<'_>, open: bool) {
        let tools = view.state_mut().tools.as_mut().unwrap();
        tools.changes.as_mut().unwrap().open = open;
        view.run();
    }

    #[test]
    fn the_first_change_is_visible_when_the_changes_open() {
        let mut far = view(&[("Lime", "Line 30"), ("Lane", "Line 35")], true);
        assert!(is_visible(&far, "Line 30"));
        assert!(is_visible(&far, "Lime"));
        assert!(!is_visible(&far, "Line 1."));
        // It stays where the user goes from there.
        press(&mut far, Key::Home);
        for _ in 0..5 {
            far.step();
        }
        assert!(is_visible(&far, "Line 1.") && !is_visible(&far, "Line 30"));

        let near = view(&[("Lime", "Line 1."), ("Lane", "Line 35")], true);
        assert!(is_visible(&near, "Line 0."), "no reason to scroll");
        let end = view(&[("Lime", "Line 39")], true);
        assert!(is_visible(&end, "Line 39"));
        let none = view(&[], true);
        assert!(is_visible(&none, "Line 0."));
        let closed = view(&[("Lime", "Line 30")], false);
        assert!(is_visible(&closed, "Line 0."));
    }

    #[test]
    fn keys_scroll_the_text() {
        for open in [false, true] {
            let mut view = view(&[("Lime", "Line 0.")], open);
            let start = top(&view, "Line 0.");
            press(&mut view, Key::ArrowDown);
            assert_eq!(top(&view, "Line 0."), start - size::READING_LINE);
            press(&mut view, Key::ArrowUp);
            assert_eq!(top(&view, "Line 0."), start);
            press(&mut view, Key::ArrowUp);
            assert_eq!(top(&view, "Line 0."), start, "that was the top");

            // One row stays, to go on reading from.
            let (card, _) = find(&view, "Line 0.");
            press(&mut view, Key::PageDown);
            let page = card.height() - size::READING_LINE;
            assert!((start - top(&view, "Line 0.") - page).abs() < 1.0);
            press(&mut view, Key::End);
            assert!(is_visible(&view, "Line 39"));
            press(&mut view, Key::PageUp);
            assert!(!is_visible(&view, "Line 39"));
            press(&mut view, Key::Home);
            assert_eq!(top(&view, "Line 0."), start);
        }
    }

    /// A button has the arrow keys, and so has the editor.
    #[test]
    fn the_focus_has_the_keys() {
        let mut view = view(&[], false);
        let start = top(&view, "Line 0.");
        view.get_by_label("Edit").focus();
        view.run();
        for key in [Key::ArrowDown, Key::PageDown, Key::End] {
            press(&mut view, key);
            view.get_by_label("Edit").focus();
            view.run();
            assert_eq!(top(&view, "Line 0."), start, "{key:?}");
        }
        view.key_press_modifiers(Modifiers::SHIFT, Key::ArrowDown);
        view.run();
        assert_eq!(top(&view, "Line 0."), start);
    }

    /// Nobody has to look for the cursor, and the text doesn't jump away.
    #[test]
    fn the_editor_opens_where_the_text_was_read() {
        for pages in [0, 2, 9] {
            let mut view = view(&[], false);
            for _ in 0..pages {
                press(&mut view, Key::PageDown);
            }
            press(&mut view, Key::ArrowDown);
            press(&mut view, Key::ArrowUp);
            let seen: Vec<_> = (0..40)
                .map(|i| format!("Line {i}."))
                .filter(|line| is_visible(&view, line))
                .collect();
            let line = &seen[1];
            let before = top(&view, line);
            let tools = view.state_mut().tools.as_mut().unwrap();
            tools.editing = Some(Id::unique("field"));
            view.run();
            view.event(Event::Text("New".into()));
            view.run();
            assert!((top(&view, line) - before).abs() <= 1.0, "{pages}: {line}");
            assert!(is_visible(&view, "New"), "{pages}");
        }
    }

    #[test]
    fn switching_the_changes_keeps_the_place() {
        // What is removed makes the text with its changes longer.
        let long = "all of this was removed, and it is quite a lot of text ".repeat(6);
        let marks = [(long.as_str(), "Line 4.")];
        for pages in 0..5 {
            let mut view = view(&marks, false);
            for _ in 0..pages {
                press(&mut view, Key::PageDown);
            }
            let first_row = |view: &View<'_>| {
                (0..40)
                    .map(|i| format!("Line {i}."))
                    .find(|line| top(view, line) > -0.5)
                    .unwrap()
            };
            let before = first_row(&view);
            let place = top(&view, &before);
            switch(&mut view, true);
            // The start of the text stays in sight together with its heading.
            if pages > 0 {
                let there = top(&view, &before);
                assert!(
                    (there - place).abs() <= size::READING_LINE / 2.0 + 1.0,
                    "{pages}: {before} was at {place}, is at {there}"
                );
            }
            // And back, however often.
            for _ in 0..3 {
                switch(&mut view, false);
                switch(&mut view, true);
            }
            switch(&mut view, false);
            assert!(
                (top(&view, &before) - place).abs() <= size::READING_LINE / 2.0 + 1.0,
                "{pages}"
            );
        }
    }
}
