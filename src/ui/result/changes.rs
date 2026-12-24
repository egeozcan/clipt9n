//! What an action or a refinement changed: removed text struck through, new
//! text underlined.

use std::sync::Arc;

use egui::cache::{ComputerMut, FrameCache};
use egui::text::{LayoutJob, TextFormat};
use egui::{FontId, Label, Role, Stroke, Ui, WidgetInfo};

use crate::diff::{self, Change};
use crate::ui::theme::{self, size, space, Palette};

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
enum Part {
    Same,
    Removed,
    Added,
}

struct Shown {
    heading: String,
    parts: Vec<(Part, String)>,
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
                parts.push((Part::Removed, removed(old)));
                // A changed line break can be seen, and still breaks.
                parts.push((Part::Added, new.replace('\n', "¶\n")));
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

/// Removed line breaks only show their sign, except between removed lines.
fn removed(old: &str) -> String {
    let text = old.trim_end_matches('\n');
    text.replace('\n', "¶\n") + &"¶".repeat(old.len() - text.len())
}

fn layout(shown: &Shown, p: &Palette, width: f32) -> LayoutJob {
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
    for (part, text) in &shown.parts {
        let format = match part {
            Part::Same => format(p.ink, Stroke::NONE, Stroke::NONE),
            Part::Removed => format(p.bad, Stroke::NONE, Stroke::new(1.0, p.bad)),
            Part::Added => format(p.good, Stroke::new(1.0, p.good), Stroke::NONE),
        };
        // "were" and "was" would read "werewas".
        let gap = if last == Part::Removed && *part == Part::Added {
            3.0
        } else {
            0.0
        };
        job.append(text, gap, format);
        last = *part;
    }
    job
}

impl Changes {
    /// The comparison with `now`. It can't be selected: a copy would contain
    /// the struck-out words as well.
    pub(super) fn draw(&self, ui: &mut Ui, now: &str) {
        let key = (self.from.as_str(), now, self.mostly_from.to_bits());
        let shown = ui.memory_mut(|m| {
            let cache = m.caches.cache::<FrameCache<Arc<Shown>, Compare>>();
            Arc::clone(cache.get(key))
        });
        let p = theme::palette(ui);
        // Painted, not a label: the text below says it to screen readers.
        let heading = ui.painter().layout_no_wrap(
            shown.heading.clone(),
            theme::strong_font(ui.ctx(), size::CAPTION),
            p.ink_3,
        );
        let (_, rect) = ui.allocate_space(heading.size());
        ui.painter().galley(rect.min.round(), heading, p.ink_3);
        ui.add_space(space::XS);

        let job = layout(&shown, p, ui.available_width());
        let label = ui.add(Label::new(job).wrap().selectable(false));
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &shown.spoken));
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

    /// Neither colour nor line alone tells what happened to a word.
    #[test]
    fn a_change_shows_by_more_than_its_colour() {
        for p in [&theme::DARK, &theme::LIGHT] {
            let job = layout(&shown("I were here", "I was here", 0.5), p, 300.0);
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
        }
    }
}
