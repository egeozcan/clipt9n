//! What an action or a refinement changed: removed text struck through, new
//! text underlined.

use std::borrow::Cow;
use std::sync::Arc;

use egui::cache::{ComputerMut, FrameCache};
use egui::text::{LayoutJob, TextFormat};
use egui::{Context, FontId, Galley, Pos2, Response, Role, Stroke, Ui, WidgetInfo};

use crate::diff::{self, Change};
use crate::ui::theme::{self, size, Palette};

/// The text that the result is compared with.
#[derive(Debug, Clone, Default)]
pub struct Changes {
    pub from: String,
    /// Above this share of changed words, a list of changes says little.
    pub mostly_from: f32,
    /// The comparison is on screen instead of the text.
    pub open: bool,
}

/// How a part is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Part {
    Same,
    Removed,
    Added,
}

pub(super) struct Shown {
    pub(super) heading: String,
    pub(super) parts: Vec<(Part, String)>,
    /// All of it for a screen reader, in one text.
    spoken: String,
}

#[derive(Default)]
struct Compare;

impl ComputerMut<(&str, &str, u32), Arc<Shown>> for Compare {
    fn compute(&mut self, (from, to, mostly_from): (&str, &str, u32)) -> Arc<Shown> {
        Arc::new(shown(from, to, f32::from_bits(mostly_from)))
    }
}

fn shown(from: &str, to: &str, mostly_from: f32) -> Shown {
    let (from, to) = (diff::tidy(from), diff::tidy(to));
    let diff = diff::diff(&from, &to);
    let heading = match diff.count {
        0 => "No changes".to_string(),
        _ if diff.share > mostly_from => "Mostly rewritten".into(),
        1 => "1 change".into(),
        n => format!("{n} changes"),
    };
    let mut parts = Vec::new();
    for change in &diff.changes {
        match *change {
            Change::Same(text) => parts.push((Part::Same, text.to_string())),
            Change::Replaced { old, new } => {
                parts.push((Part::Removed, removed(&spaces(old))));
                // A changed line break can be seen, and still breaks.
                parts.push((Part::Added, spaces(new).replace('\n', "¶\n")));
            }
        }
    }
    parts.retain(|(_, text)| !text.is_empty());
    let spoken = format!("{heading}. {}", diff::spoken(&diff));
    Shown {
        heading,
        parts,
        spoken,
    }
}

/// Stands for a changed line break.
pub(super) const BREAK: char = '¶';
/// Stands for a changed space.
pub(super) const SPACE: char = '␣';

/// Changed text in which the spaces are what changed: without a sign, one
/// that is struck through looks like a hyphen. Between words they are as
/// they are.
fn spaces(text: &str) -> Cow<'_, str> {
    if text.contains(char::is_alphanumeric) {
        return text.into();
    }
    let sign = |c: char| match c.is_whitespace() && c != '\n' {
        true => SPACE,
        false => c,
    };
    text.chars().map(sign).collect::<String>().into()
}

/// Removed line breaks only show their sign, except between removed lines.
fn removed(old: &str) -> String {
    let text = old.trim_end_matches('\n');
    text.replace('\n', "¶\n") + &"¶".repeat(old.len() - text.len())
}

impl Shown {
    pub(super) fn layout(&self, p: &Palette, width: f32) -> LayoutJob {
        let format = |color, underline, strikethrough| TextFormat {
            font_id: FontId::proportional(size::READING),
            line_height: Some(size::READING_LINE),
            color,
            underline,
            strikethrough,
            ..Default::default()
        };
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        let mut last = Part::Same;
        for (part, text) in &self.parts {
            let plain = format(p.ink, Stroke::NONE, Stroke::NONE);
            let format = match part {
                Part::Same => plain.clone(),
                Part::Removed => format(p.bad, Stroke::NONE, Stroke::new(1.0, p.bad)),
                Part::Added => format(p.good, Stroke::new(1.0, p.good), Stroke::NONE),
            };
            // "were" and "was" would read "werewas".
            let gap = if last == Part::Removed && *part == Part::Added {
                3.0
            } else {
                0.0
            };
            // The line through "has " would read as a hyphen after it.
            let (before, rest) = text.split_at(text.len() - text.trim_start().len());
            let (words, after) = rest.split_at(rest.trim_end().len());
            for (text, gap, format) in [
                (before, 0.0, &plain),
                (words, gap, &format),
                (after, 0.0, &plain),
            ] {
                if !text.is_empty() {
                    job.append(text, gap, format.clone());
                }
            }
            last = *part;
        }
        job
    }

    pub(super) fn heading_galley(&self, ui: &Ui) -> Arc<Galley> {
        let font = theme::strong_font(ui.ctx(), size::CAPTION);
        let color = theme::palette(ui).ink_3;
        ui.painter()
            .layout_no_wrap(self.heading.clone(), font, color)
    }

    /// Painted, not a label: [`Self::describe`] says it to screen readers.
    pub(super) fn draw_heading(&self, ui: &Ui, at: Pos2) {
        let color = theme::palette(ui).ink_3;
        ui.painter()
            .galley(at.round(), self.heading_galley(ui), color);
    }

    pub(super) fn describe(&self, text: &Response) {
        text.widget_info(|| WidgetInfo::labeled(Role::Label, true, &self.spoken));
    }
}

impl Changes {
    /// The comparison with `now`.
    pub(super) fn shown(&self, ctx: &Context, now: &str) -> Arc<Shown> {
        let key = (self.from.as_str(), now, self.mostly_from.to_bits());
        ctx.memory_mut(|m| {
            let cache = m.caches.cache::<FrameCache<Arc<Shown>, Compare>>();
            Arc::clone(cache.get(key))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(from: &str, to: &str) -> Vec<(Part, String)> {
        shown(from, to, 0.5).parts
    }

    #[test]
    fn the_heading_counts() {
        let heading = |from, to| shown(from, to, 0.5).heading;
        assert_eq!(heading("a b c d", "a b c d"), "No changes");
        assert_eq!(heading("a b c d\r\n", " a b c d"), "No changes");
        assert_eq!(heading("a b c d", "a x c d"), "1 change");
        assert_eq!(heading("a b c d e", "a x c y e"), "2 changes");
        assert_eq!(heading("a b c", "x y z"), "Mostly rewritten");
    }

    #[test]
    fn a_changed_line_break_shows_its_sign() {
        use Part::{Added, Removed, Same};
        let part = |part, text: &str| (part, text.to_string());
        assert_eq!(
            parts("one\ntwo", "one\n\ntwo"),
            [part(Same, "one\n"), part(Added, "¶\n"), part(Same, "two")]
        );
        // One that is gone doesn't break the line that is left.
        assert_eq!(
            parts("one\n\ntwo", "one\ntwo"),
            [part(Same, "one\n"), part(Removed, "¶"), part(Same, "two")]
        );
        // Removed lines stay lines.
        assert_eq!(
            parts("one\ntwo\nthree", "three"),
            [part(Removed, "one¶\ntwo¶"), part(Same, "three")]
        );
    }

    #[test]
    fn a_changed_space_shows_its_sign() {
        use Part::{Added, Removed, Same};
        let part = |part, text: &str| (part, text.to_string());
        assert_eq!(
            parts("How are you ?", "How are you?"),
            [
                part(Same, "How are you"),
                part(Removed, "␣"),
                part(Same, "?")
            ]
        );
        assert_eq!(
            parts("die IT Abteilung", "die IT-Abteilung"),
            [
                part(Same, "die IT"),
                part(Removed, "␣"),
                part(Added, "-"),
                part(Same, "Abteilung")
            ]
        );
        // With a word, it is the word that counts.
        assert_eq!(
            parts("a very old man", "a man"),
            [
                part(Same, "a "),
                part(Removed, "very old "),
                part(Same, "man")
            ]
        );
    }

    /// Neither colour nor line alone tells what happened to a word.
    #[test]
    fn a_change_shows_by_more_than_its_colour() {
        for p in [&theme::DARK, &theme::LIGHT] {
            let job = shown("I were here", "I was here", 0.5).layout(p, 300.0);
            assert_eq!(job.text, "I werewas here");
            let formats: Vec<_> = job.sections.iter().map(|s| &s.format).collect();
            let [same, removed, added, _] = formats.as_slice() else {
                panic!("{formats:?}");
            };
            assert_ne!(removed.strikethrough, Stroke::NONE);
            assert_eq!(removed.underline, Stroke::NONE);
            assert_ne!(added.underline, Stroke::NONE);
            assert_eq!(added.strikethrough, Stroke::NONE);
            assert!(same.color != removed.color && removed.color != added.color);
            assert!(job.sections[2].leading_space > 0.0, "were was");

            // The space of a removed word has no line, or it would look like
            // a hyphen.
            let job = shown("I has went", "I went", 0.5).layout(p, 300.0);
            let lines: Vec<_> = job
                .sections
                .iter()
                .filter(|s| s.format.strikethrough != Stroke::NONE)
                .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
                .collect();
            assert_eq!(lines, ["has"]);
        }
    }
}
