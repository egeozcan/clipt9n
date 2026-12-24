//! The warning over a result that looks damaged.

use egui::{Context, FontId};

use crate::checks::{Finding, Issue};
use crate::ui::theme::size;
use crate::ui::widgets::{self, Tone};

/// So many findings are shown; the others are counted.
const SHOWN: usize = 3;
/// So many are read out, or shown where the pointer rests.
const NAMED: usize = 12;

const TITLE: &str = "Check this before you use it:";

/// What looks damaged, one line each, the gravest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckView {
    lines: Vec<String>,
}

impl CheckView {
    /// `None` without findings: nothing is said about a result that has
    /// none, because a wrong word would stand under it too.
    pub fn new(findings: &[Finding]) -> Option<Self> {
        let mut findings: Vec<&Finding> = findings.iter().collect();
        findings.sort_by_key(|finding| order(&finding.issue));
        let lines: Vec<String> = findings.iter().map(|finding| line(finding)).collect();
        (!lines.is_empty()).then_some(Self { lines })
    }

    /// The first `shown` findings and the number of the others. With
    /// `width`, every line is cut to it.
    fn text(&self, shown: usize, cut: Option<(&Context, f32)>) -> String {
        let mut text = String::from(TITLE);
        for line in self.lines.iter().take(shown) {
            let line = format!("• {line}");
            text.push('\n');
            text.push_str(&match cut {
                Some((ctx, width)) => fitted(ctx, &line, width),
                None => line,
            });
        }
        let others = self.lines.len().saturating_sub(shown);
        if others > 0 {
            text.push_str(&format!("\nand {others} more"));
        }
        text
    }

    /// As much of it as fits `height`: whole lines, lines cut to the width,
    /// or at least the number of findings and the first one.
    fn text_for(&self, ctx: &Context, width: f32, height: f32) -> String {
        let cut = Some((ctx, widgets::banner_text_width(width)));
        let fits = |text: &String| widgets::banner_height(ctx, width, text) <= height;
        [(SHOWN, None), (SHOWN, cut), (1, cut)]
            .into_iter()
            .map(|(shown, cut)| self.text(shown, cut))
            .find(fits)
            .unwrap_or_else(|| {
                let first = self.text(1, cut);
                let first = first.lines().nth(1).unwrap_or_default();
                match self.lines.len() {
                    1 => format!("{TITLE}\n{first}"),
                    n => format!("Check before you use it ({n} possible problems):\n{first}"),
                }
            })
    }
}

/// Draw it in at most `height`, or in two rows if that is less.
pub fn banner(ui: &mut egui::Ui, view: &CheckView, height: f32) {
    let shown = view.text_for(ui.ctx(), ui.available_width(), height);
    let banner = widgets::banner(ui, Tone::Warn, &shown);
    let whole = view.text(NAMED, None);
    if whole != shown {
        // Heard in full, and shown in full where the pointer rests.
        banner.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &whole));
        banner.on_hover_text(whole);
    }
}

fn line(finding: &Finding) -> String {
    let issue = finding.issue.line();
    match &finding.near {
        Some(near) => format!("{issue}, near “{near}”"),
        None => issue,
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
fn fitted(ctx: &Context, line: &str, width: f32) -> String {
    let mut job = egui::text::LayoutJob::simple_singleline(
        line.to_owned(),
        FontId::proportional(size::BODY),
        egui::Color32::PLACEHOLDER,
    );
    // Laid out again with `…` as a normal letter, it can get a bit wider.
    job.wrap = egui::text::TextWrapping::truncate_at_width(width - 4.0);
    let galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
    match galley.rows.first() {
        Some(row) if galley.elided => row.text(),
        _ => line.to_owned(),
    }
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
        assert_eq!(CheckView::new(&[]), None);
    }

    #[test]
    fn the_gravest_come_first_and_the_others_are_counted() {
        let missing = Finding {
            issue: Issue::Missing,
            near: None,
        };
        let findings = [number("1"), number("2"), number("3"), number("4"), missing];
        let view = CheckView::new(&findings).unwrap();
        assert_eq!(
            view.text(SHOWN, None),
            "Check this before you use it:\n\
             • a paragraph or line may be missing\n\
             • the number 1 is missing or changed, near “The laptop costs…”\n\
             • the number 2 is missing or changed, near “The laptop costs…”\n\
             and 2 more"
        );
    }

    /// Less room: shorter lines, then fewer, and always the number. What is
    /// wrong with a long link, and its end, stay visible.
    #[test]
    fn it_takes_the_room_there_is() {
        let near = "Before the committee meets again in the…";
        let findings = ["1", "2", "3", "4"].map(|n| Finding {
            issue: Issue::Span(format!(
                "https://example.com/reports/overview.html?page={n}"
            )),
            near: Some(near.into()),
        });
        let view = CheckView::new(&findings).unwrap();
        let one = CheckView::new(&findings[..1]).unwrap();
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let ctx = ui.ctx();
            let width = 392.0;
            let text = |height: f32| view.text_for(ctx, width, height);
            let height = |text: &str| widgets::banner_height(ctx, width, text);
            let whole = text(1_000.0);
            assert_eq!(whole, view.text(SHOWN, None));
            let cut = text(height(&whole) - 1.0);
            assert_eq!(cut.lines().count(), 5);
            assert!(cut.lines().skip(1).take(3).all(|line| line.ends_with('…')));
            assert!(cut.contains("html?page=3 is miss"), "{cut}");
            // In a window 520 pt wide.
            let wide = view.text(SHOWN, Some((ctx, widgets::banner_text_width(488.0))));
            assert!(wide.contains("page=3 is missing or changed"), "{wide}");
            let first = text(height(&cut) - 1.0);
            assert_eq!(first.lines().count(), 3);
            assert!(first.ends_with("\nand 3 more"));
            let least = text(0.0);
            assert!(least.starts_with("Check before you use it (4 possible problems):\n• https"));
            // Every line has one row.
            for text in [&cut, &first, &least] {
                let rows = vec!["x"; text.lines().count()].join("\n");
                assert_eq!(height(text), height(&rows), "{text}");
            }
            assert!(one.text_for(ctx, width, 0.0).starts_with(TITLE));
        });
        out.textures_delta.clear();
    }
}
