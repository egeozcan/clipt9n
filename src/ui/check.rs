//! The warning over a result that looks damaged: what looks wrong, one line
//! each. Three lines are shown at most, or as many as there is room for; a
//! button shows all of them, in a list that scrolls.

use egui::{pos2, vec2, Align, Context, FontId, Id, Key, Layout, Rect, Sense, UiBuilder};

use crate::checks::{Finding, Issue};
use crate::ui::theme::{self, size, space, text};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// So many findings are shown before the button is used.
const SHOWN: usize = 3;
/// So many are read out; the others are counted.
const NAMED: usize = 12;

const TITLE: &str = "Check this before you use it:";
const SOLVED: &str = "Solved";
/// Above the button in the row of the title.
const PAD_TOP: f32 = 4.0;

/// What looks damaged, the gravest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckView {
    lines: Vec<Line>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Line {
    whole: String,
    /// For a row that is too short for the whole line.
    cut: String,
}

impl CheckView {
    /// `None` without findings: nothing is said about a result that has
    /// none, because a wrong word would stand under it too. `edited`: the
    /// user has changed the text.
    pub fn new(findings: &[Finding], edited: bool) -> Option<Self> {
        let mut findings: Vec<&Finding> = findings.iter().collect();
        findings.sort_by_key(|finding| order(&finding.issue));
        let lines: Vec<Line> = findings
            .iter()
            .map(|finding| line(finding, edited))
            .collect();
        (!lines.is_empty()).then_some(Self { lines })
    }

    fn whole(&self, shown: usize) -> String {
        let lines = self.lines.iter().take(shown);
        lines
            .map(|line| line.whole.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The first `shown` lines, one row of `width` each.
    fn cut(&self, ctx: &Context, shown: usize, width: f32) -> String {
        let width = widgets::banner_text_width(width);
        let lines = self.lines.iter().take(shown);
        lines
            .map(|line| fitted(ctx, line, width))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// As much of it as fits `height`: whole lines, lines cut to the width,
    /// or fewer of them, but always one.
    fn text_for(&self, ctx: &Context, width: f32, height: f32) -> String {
        let fits = |text: &String| height_of(ctx, width, text, self.leaves_out(text)) <= height;
        let whole = self.whole(SHOWN);
        if fits(&whole) {
            return whole;
        }
        let shown = self.lines.len().min(SHOWN);
        let fewer = (2..=shown).rev().map(|shown| self.cut(ctx, shown, width));
        let mut fewer = fewer.filter(fits);
        fewer.next().unwrap_or_else(|| self.cut(ctx, 1, width))
    }

    /// All of it if the list for `item` is open, else what fits `height`.
    fn shown(&self, ctx: &Context, item: u64, width: f32, height: f32) -> String {
        if is_open(ctx, item) {
            self.whole(usize::MAX)
        } else {
            self.text_for(ctx, width, height)
        }
    }

    fn leaves_out(&self, text: &str) -> bool {
        text != self.whole(usize::MAX)
    }

    fn spoken(&self) -> String {
        let mut text = format!("{TITLE}\n{}", self.whole(NAMED));
        let others = self.lines.len().saturating_sub(NAMED);
        if others > 0 {
            text.push_str(&format!("\nand {others} more"));
        }
        text
    }

    /// What the button says if `shown` is only a part of it.
    fn open_label(&self, shown: &str) -> String {
        let all = self.lines.len();
        if shown.lines().count() < all {
            format!("Show all {all}")
        } else {
            "Show in full".into()
        }
    }
}

fn open_id(item: u64) -> Id {
    Id::unique(("clipt9n.check.open", item))
}

/// Whether all findings of the held result `item` are shown.
pub fn is_open(ctx: &Context, item: u64) -> bool {
    ctx.data(|d| d.get_temp(open_id(item))).unwrap_or(false)
}

/// The height that [`banner`] takes at least, open or not.
pub fn least_height(ctx: &Context) -> f32 {
    height_of(ctx, f32::INFINITY, "x", true)
}

/// The height below which other things give way to [`banner`]: with an open
/// list more than one row, to see that it goes on.
pub fn wanted_height(ctx: &Context, item: u64) -> f32 {
    let rows = if is_open(ctx, item) { 1.5 } else { 0.0 };
    least_height(ctx) + rows * widgets::banner_text_height(ctx, f32::INFINITY, "x")
}

/// The height with as many findings as are shown without the button.
pub fn usual_height(ctx: &Context, view: &CheckView, width: f32) -> f32 {
    let shown = view.whole(SHOWN);
    height_of(ctx, width, &shown, view.leaves_out(&shown))
}

/// The height that [`banner`] needs of at most `height`.
pub fn height(ctx: &Context, view: &CheckView, item: u64, width: f32, height: f32) -> f32 {
    let most = height.max(least_height(ctx));
    let shown = view.shown(ctx, item, width, most);
    let button = is_open(ctx, item) || view.leaves_out(&shown);
    height_of(ctx, width, &shown, button).min(most)
}

/// The height with `text` under the title.
fn height_of(ctx: &Context, width: f32, text: &str, button: bool) -> f32 {
    let text = widgets::banner_text_height(ctx, width, text);
    title_bottom(ctx, button) + text + widgets::BANNER_PAD_Y
}

/// Where the row of the title ends.
fn title_bottom(ctx: &Context, button: bool) -> f32 {
    if button {
        PAD_TOP + theme::control_height(ctx)
    } else {
        widgets::BANNER_PAD_Y + widgets::banner_text_height(ctx, f32::INFINITY, TITLE)
    }
}

/// Draw it `height` high, which is at least what [`height`] gives. What it
/// doesn't need is left empty below the lines.
pub fn banner(ui: &mut egui::Ui, view: &CheckView, item: u64, height: f32) {
    let ctx = &ui.ctx().clone();
    let width = ui.available_width();
    let open = is_open(ctx, item);
    let shown = view.shown(ctx, item, width, height);
    let button = open || view.leaves_out(&shown);
    let needed = height_of(ctx, width, &shown, button);
    let row = title_bottom(ctx, button);
    let ink = theme::palette(ui).ink;
    let layout = |ui: &egui::Ui, text: &str, width: f32| {
        let font = FontId::proportional(size::BODY);
        ui.painter().layout(text.to_owned(), font, ink, width)
    };
    let title = layout(ui, TITLE, f32::INFINITY);
    let title_y = if button {
        PAD_TOP + (theme::control_height(ctx) - title.size().y) / 2.0
    } else {
        widgets::BANNER_PAD_Y
    };
    let card = widgets::banner_card(
        ui,
        Tone::Warn,
        height,
        title_y + title.size().y / 2.0,
        &view.spoken(),
    );
    let rect = card.rect;
    let left = rect.left() + widgets::BANNER_TEXT_X;
    let right = rect.right() - space::M;
    let title_at = pos2(left, rect.top() + title_y);
    ui.painter().galley(title_at.round(), title, ink);
    let rows = Rect::from_min_max(
        pos2(left, rect.top() + row),
        pos2(right, rect.bottom() - widgets::BANNER_PAD_Y),
    );
    let toggle = button.then(|| {
        let place = Rect::from_min_max(
            pos2(left, rect.top() + PAD_TOP),
            // The text of a ghost button ends 8 pt before its edge.
            pos2(right + space::S, rect.top() + row),
        );
        toggle(ui, &view.open_label(&shown), item, place)
    });
    if open {
        list(ui, view, item, rows, &shown, needed > height + 0.5);
        // The list lies over the lower edge of the ring.
        if let Some(toggle) = toggle {
            widgets::focus_ring(ui, &toggle);
        }
    } else {
        let shown = layout(ui, &shown, widgets::banner_text_width(width));
        ui.painter().galley(rows.min.round(), shown, ink);
    }
}

/// In the place of [`banner`] once everything in it was solved, as long as
/// the text is still being edited.
pub fn solved(ui: &mut egui::Ui, height: f32) {
    let p = theme::palette(ui);
    let font = FontId::proportional(size::BODY);
    let text = ui.painter().layout_no_wrap(SOLVED.into(), font, p.ink_3);
    let (rect, place) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let at = rect.min + vec2(widgets::BANNER_TEXT_X, widgets::BANNER_PAD_Y);
    let icon = pos2(
        rect.left() + space::M + widgets::ICON_SIZE / 2.0,
        at.y + text.size().y / 2.0,
    );
    let icon = Rect::from_center_size(icon, egui::Vec2::splat(widgets::ICON_SIZE));
    widgets::paint_icon(ui.painter(), Icon::Check, icon, p.ink_3);
    ui.painter().galley(at.round(), text, p.ink_3);
    place.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, SOLVED));
    ui.ctx().accesskit_node_builder(place.id, |node| {
        node.set_live(egui::accesskit::Live::Polite)
    });
}

fn toggle(ui: &mut egui::Ui, open_label: &str, item: u64, place: Rect) -> egui::Response {
    let mut open = is_open(ui.ctx(), item);
    let (label, icon) = if open {
        ("Show less", Icon::ChevronDown)
    } else {
        (open_label, Icon::ChevronRight)
    };
    let place = UiBuilder::new()
        .id_salt("clipt9n.check.toggle")
        .max_rect(place)
        .layout(Layout::right_to_left(Align::Center));
    let button = widgets::button(&mut ui.new_child(place), Kind::Ghost, label, Some(icon));
    if button.clicked() {
        open = !open;
        ui.ctx().data_mut(|d| d.insert_temp(open_id(item), open));
    }
    widgets::mark_disclosure(ui.ctx(), button.id, open);
    button
}

/// All lines. If they don't fit `rect` (`scrolls`), they move with the
/// pointer, or with the arrow keys and their neighbours while the list has
/// the focus.
fn list(ui: &mut egui::Ui, view: &CheckView, item: u64, rect: Rect, lines: &str, scrolls: bool) {
    let p = theme::palette(ui);
    let mut delta = 0.0;
    if scrolls {
        let id = Id::unique(("clipt9n.check.list", item));
        let list = ui.interact(rect, id, Sense::focusable_noninteractive());
        let name = format!("{} possible problems", view.lines.len());
        list.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ScrollView, true, &name));
        if list.has_focus() {
            delta = scrolled_by_keys(ui.ctx(), id, rect.height());
        }
        widgets::focus_ring(ui, &list);
    }
    let place = UiBuilder::new()
        .id_salt(("clipt9n.check.lines", item))
        .max_rect(rect);
    let area = egui::ScrollArea::vertical()
        .id_salt("lines")
        // A key pressed during the movement would shorten it.
        .animated(false)
        .max_height(rect.height())
        .min_scrolled_height(rect.height())
        .auto_shrink([false, false]);
    // With the fill, the last row fades into the colour of the banner.
    let frame = egui::Frame::new().fill(widgets::banner_fill(ui, Tone::Warn));
    frame.show(&mut ui.new_child(place), |ui| {
        area.show(ui, |ui| {
            if delta != 0.0 {
                ui.scroll_with_delta(vec2(0.0, delta));
            }
            let lines = egui::Label::new(text::body(lines).color(p.ink));
            ui.add(lines.wrap().selectable(true));
        });
    });
}

/// How far the keys of this pass move the text of a list of `height`.
fn scrolled_by_keys(ctx: &Context, id: Id, height: f32) -> f32 {
    let keep_arrows = egui::EventFilter {
        vertical_arrows: true,
        ..Default::default()
    };
    ctx.memory_mut(|memory| memory.set_focus_lock_filter(id, keep_arrows));
    // A page keeps a row of the one before.
    let row = 18.0;
    let page = (height - row).max(row);
    ctx.input(|input| {
        let steps = [
            (Key::ArrowDown, -row),
            (Key::ArrowUp, row),
            (Key::PageDown, -page),
            (Key::PageUp, page),
            (Key::End, -1e6),
            (Key::Home, 1e6),
        ];
        let pressed = steps.iter().filter(|(key, _)| input.key_pressed(*key));
        pressed.map(|(_, step)| step).sum()
    })
}

fn line(finding: &Finding, edited: bool) -> Line {
    let near = finding.near.as_ref();
    let near = near.map_or(String::new(), |near| format!(", near “{near}”"));
    // The user may have solved it, and only they can know.
    let when = match edited && !finding.issue.is_seen_when_solved() {
        true => "before your changes: ",
        false => "",
    };
    // The first word stays beside the dot.
    let line = |text: String| format!("•\u{a0}{when}{text}{near}");
    Line {
        whole: line(finding.issue.line()),
        cut: line(finding.issue.cut_line()),
    }
}

/// Text that is gone or isn't a result comes before what is wrong in a text
/// that is there.
fn order(issue: &Issue) -> u8 {
    match issue {
        Issue::Refusal => 0,
        Issue::LeftInSource | Issue::Missing | Issue::NotTranslated => 1,
        Issue::Short | Issue::UnknownEnd => 2,
        Issue::Long | Issue::CodeBlock => 3,
        Issue::Number(_) | Issue::Span(_) | Issue::Marker(_) => 4,
        Issue::Term { .. } => 5,
    }
}

/// `line` in one row of `width`, ending in `…` if some of it is left out.
fn fitted(ctx: &Context, line: &Line, width: f32) -> String {
    let row = |line: &str| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            line.to_owned(),
            FontId::proportional(size::BODY),
            egui::Color32::PLACEHOLDER,
        );
        // Laid out again with `…` as a normal letter, it can get a bit wider.
        job.wrap = egui::text::TextWrapping::truncate_at_width(width - 4.0);
        let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
        match galley.rows.first() {
            Some(row) if galley.elided => Err(row.text()),
            _ => Ok(line.to_owned()),
        }
    };
    row(&line.whole)
        .or_else(|_| row(&line.cut))
        .unwrap_or_else(|cut| cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(number: &str) -> Finding {
        Finding {
            issue: Issue::Number(number.into()),
            near: Some("The laptop costs…".into()),
        }
    }

    #[test]
    fn a_result_without_findings_has_no_warning() {
        assert_eq!(CheckView::new(&[], false), None);
    }

    #[test]
    fn the_gravest_come_first_and_the_others_are_counted() {
        let missing = Finding {
            issue: Issue::Missing,
            near: None,
        };
        let findings = [number("1"), number("2"), number("3"), number("4"), missing];
        let view = CheckView::new(&findings, false).unwrap();
        assert_eq!(
            view.whole(SHOWN),
            "•\u{a0}a paragraph or line may be missing\n\
             •\u{a0}the number 1 is missing or changed, near “The laptop costs…”\n\
             •\u{a0}the number 2 is missing or changed, near “The laptop costs…”"
        );
        assert_eq!(view.open_label(&view.whole(SHOWN)), "Show all 5");
        let many = CheckView::new(&vec![number("1"); 15], false).unwrap();
        let spoken = many.spoken();
        assert!(spoken.starts_with("Check this before you use it:\n•\u{a0}the number 1 is"));
        assert!(spoken.ends_with("\nand 3 more"), "{spoken}");
    }

    /// What nobody but the user can see in an edited text is told as what it
    /// was.
    #[test]
    fn an_edited_text_has_the_warnings_from_before() {
        let missing = Finding {
            issue: Issue::Missing,
            near: None,
        };
        let view = CheckView::new(&[missing, number("1")], true).unwrap();
        assert_eq!(
            view.whole(SHOWN),
            "•\u{a0}before your changes: a paragraph or line may be missing\n\
             •\u{a0}the number 1 is missing or changed, near “The laptop costs…”"
        );
    }

    /// Less room: shorter lines, then fewer. Each says what is wrong, also
    /// about a long link.
    #[test]
    fn it_takes_the_room_there_is() {
        let near = "Before the committee meets again in the…";
        let findings = ["1", "2", "3", "4"].map(|n| Finding {
            issue: Issue::Span(format!(
                "https://example.com/reports/overview.html?page={n}"
            )),
            near: Some(near.into()),
        });
        let view = CheckView::new(&findings, false).unwrap();
        let three = CheckView::new(&findings[..3], false).unwrap();
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let ctx = ui.ctx();
            let width = 392.0;
            let text = |height: f32| view.text_for(ctx, width, height);
            let height = |text: &str| height_of(ctx, width, text, true);
            let whole = text(1_000.0);
            assert_eq!(whole, view.whole(SHOWN));
            let mut last = whole;
            for lines in [3, 2, 1] {
                let cut = text(height(&last) - 1.0);
                assert_eq!(cut.lines().count(), lines, "{cut}");
                for (line, n) in cut.lines().zip(1..) {
                    let link = "https://exampl…html?page=";
                    let line_start = format!("•\u{a0}missing or changed: {link}{n}");
                    assert!(line.starts_with(&line_start), "{line}");
                    assert!(line.ends_with('…'), "{line}");
                }
                // Every line has one row.
                let rows = vec!["x"; lines].join("\n");
                assert_eq!(height(&cut), height(&rows), "{cut}");
                last = cut;
            }
            assert_eq!(text(0.0), last);

            // The button is there as long as something is left out.
            assert!(view.leaves_out(&view.whole(SHOWN)));
            let shown = three.text_for(ctx, width, 1_000.0);
            assert!(!three.leaves_out(&shown));
            let shown = three.text_for(ctx, width, 0.0);
            assert!(three.leaves_out(&shown));
            assert_eq!(three.open_label(&shown), "Show all 3");
            let shown = three.cut(ctx, 3, width);
            assert!(three.leaves_out(&shown));
            assert_eq!(three.open_label(&shown), "Show in full");
        });
        out.textures_delta.clear();
    }

    /// As long as the usual sentence fits, it stays.
    #[test]
    fn a_line_that_fits_is_not_turned_around() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for (number, near, begins) in [
                (
                    "12",
                    "Hello",
                    "•\u{a0}the number 12 is missing or changed, near “Hello”",
                ),
                (
                    "1,234.56",
                    "Before the committee meets again in the…",
                    "•\u{a0}number missing or changed: 1,234.56, near “Bef",
                ),
            ] {
                let finding = Finding {
                    issue: Issue::Number(number.into()),
                    near: Some(near.into()),
                };
                let line = fitted(ui.ctx(), &line(&finding, false), 330.0);
                assert!(line.starts_with(begins), "{line}");
            }
        });
        out.textures_delta.clear();
    }
}
