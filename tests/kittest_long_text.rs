//! What the windows show about long texts and about results that look
//! damaged: every text is there, fits its window, and is within reach of
//! the keyboard and of screen readers.

use std::time::Duration;

use clipt9n::checks::{Finding, Issue};
use clipt9n::ui;
use clipt9n::ui::check::CheckView;
use clipt9n::ui::held::{HeldItemView, HeldListModel, ProblemModel, ProblemPrimary};
use clipt9n::ui::result::{ResultModel, COPY_FAILED};
use clipt9n::ui::size_confirm::SizeConfirmModel;
use clipt9n::ui::translating::{ProgressView, Step, TranslatingModel};
use clipt9n::ui::widgets;
use egui::accesskit::{Live, Role};
use egui::{vec2, Rect, Vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;

/// The usual width, and that of a small screen at 125 %.
const WIDTHS: [f32; 2] = [520.0, 416.0];

fn window<'a>(size: Vec2, mut draw: impl FnMut(&mut egui::Ui) + 'a) -> Harness<'a> {
    let mut harness = Harness::builder()
        .with_context_setup(ui::theme::install)
        .with_size(size)
        .build_ui(move |ui| {
            let rect = ui.ctx().content_rect();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.set_clip_rect(rect);
            draw(&mut child);
        });
    harness.run_steps(4);
    harness
}

/// Between the header and the footer.
fn body(harness: &Harness<'_>, size: Vec2) -> Rect {
    let footer = widgets::footer_height(&harness.ctx);
    Rect::from_min_max(
        egui::pos2(0.0, widgets::HEADER_HEIGHT),
        egui::pos2(size.x, size.y - footer),
    )
}

/// Press Tab until everything that can have the focus had it.
fn focusable(harness: &mut Harness<'_>) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for _ in 0..12 {
        harness.key_press(egui::Key::Tab);
        harness.run_steps(2);
        let focused = harness.query_all_by(|node| node.is_focused()).next();
        let label = focused.and_then(|node| node.accesskit_node().label());
        labels.extend(label);
    }
    labels
}

// ---------------------------------------------------------------------
// Progress
// ---------------------------------------------------------------------

#[test]
fn the_progress_window_says_what_happens_now() {
    let wait = Step::Waiting { seconds: 18 };
    let part = Some((3, 12));
    for (step, part, shown, spoken) in [
        (Step::Working, None, "Working…", "Translation in progress"),
        (
            Step::Working,
            part,
            "Part 3 of 12",
            "Translation in progress, part 3 of 12",
        ),
        (
            Step::Again,
            None,
            "Asking again…",
            "Translation in progress",
        ),
        (
            Step::Again,
            part,
            "Asking again for part 3 of 12…",
            "Translation in progress, part 3 of 12",
        ),
        (
            wait,
            None,
            "Rate limited. Trying again in 18 s",
            "Translation in progress, rate limited",
        ),
        (
            wait,
            part,
            "Rate limited. Trying part 3 of 12 again in 18 s",
            "Translation in progress, part 3 of 12, rate limited",
        ),
    ] {
        let progress = ProgressView {
            step,
            part,
            fraction: Some(0.25),
        };
        assert_eq!(progress.status(), shown);
        for (width, reduced_motion) in [(520.0, false), (520.0, true), (416.0, false)] {
            let model = TranslatingModel {
                overlay_label: "Translating to Deutsch…".into(),
                provider_model: "Anthropic · claude-sonnet-4-5".into(),
                elapsed: Duration::from_millis(1400),
                reduced_motion,
                progress: progress.clone(),
            };
            let size = vec2(width, 176.0);
            let harness = window(size, move |ui| {
                let _ = ui::translating::draw(ui, &model);
            });
            let status = harness.get_by_label(spoken);
            assert_eq!(status.accesskit_node().live(), Live::Polite);
            let bar = harness.get_by_label("Translation progress");
            let bar_node = bar.accesskit_node();
            assert_eq!(bar_node.role(), Role::ProgressIndicator);
            assert_eq!(bar_node.numeric_value(), Some(25.0));
            let line = harness.get_by_label_contains("claude-sonnet-4-5");
            // With the margins of the body, or it would scroll.
            let room = body(&harness, size).shrink2(vec2(0.0, 12.0)).expand(0.5);
            for rect in [status.rect(), bar.rect(), line.rect()] {
                assert!(
                    room.contains_rect(rect),
                    "{shown}: {rect:?} not in {room:?}"
                );
            }
            harness.get_by_label("Cancel");
        }
    }
}

#[test]
fn a_short_text_has_no_bar() {
    let model = TranslatingModel {
        overlay_label: "Fixing grammar…".into(),
        provider_model: "OpenAI · small".into(),
        elapsed: Duration::ZERO,
        reduced_motion: true,
        progress: ProgressView::default(),
    };
    let harness = window(vec2(520.0, 176.0), move |ui| {
        let _ = ui::translating::draw(ui, &model);
    });
    assert!(harness.query_by_role(Role::ProgressIndicator).is_none());
    harness.get_by_label("Translation in progress");
}

// ---------------------------------------------------------------------
// A result that looks damaged
// ---------------------------------------------------------------------

/// Five findings, the first three with the longest lines there are.
fn findings() -> Vec<Finding> {
    let near = "Before the committee meets again in the…";
    let long = "https://example.com/reports/2026/quarterly/overview.html?section=finance&lang=en";
    let term = |n: usize| Issue::Term {
        source: format!("Vorgangsbearbeitungssystem {n}"),
        target: format!("case management system {n}"),
    };
    [
        term(1),
        Issue::Span(long.into()),
        Issue::NotTranslated,
        Issue::LeftInSource,
        term(2),
    ]
    .map(|issue| Finding {
        issue,
        near: Some(near.into()),
    })
    .to_vec()
}

fn review(findings: &[Finding], banner: Option<&str>) -> ResultModel {
    ResultModel {
        result_text: "Good morning. Please send me the invoice. ".repeat(60),
        action_label: "Translate to English".into(),
        source_char_count: 2_600,
        source_text: "Guten Morgen. Bitte sende mir die Rechnung. ".repeat(60),
        banner: banner.map(String::from),
        can_close_banner: false,
        check: CheckView::new(findings, false),
        item_id: 1,
        original: false,
        tools: None,
        memory: Default::default(),
    }
}

/// The same with the buttons that work on the result.
fn review_with_tools(findings: &[Finding], banner: Option<&str>) -> ResultModel {
    ResultModel {
        tools: Some(ui::result::Tools {
            refine: ui::result::Refine::To("api.anthropic.com".into()),
            ..Default::default()
        }),
        ..review(findings, banner)
    }
}

#[test]
fn copy_stays_within_reach_under_the_longest_warning() {
    for width in WIDTHS {
        for banner in [None, Some(COPY_FAILED)] {
            for open in [false, true] {
                for review in [review, review_with_tools] {
                    let size = vec2(width, 380.0);
                    let model = review(&findings(), banner);
                    let tools = model.tools.is_some();
                    let mut harness = window(size, move |ui| {
                        let _ = ui::result::draw(ui, &mut model.clone());
                    });
                    if open {
                        harness.get_by_label("Source").click();
                        harness.run_steps(3);
                    }
                    let what = format!(
                        "{width} pt, banner {}, open {open}, tools {tools}",
                        banner.is_some()
                    );
                    let warning = harness.get_by_label_contains("Check this before you use it:");
                    let node = warning.accesskit_node();
                    assert_eq!((node.role(), node.live()), (Role::Status, Live::Polite));
                    let heard = node.label().unwrap();
                    for issue in findings().iter().map(|finding| finding.issue.line()) {
                        assert!(heard.contains(&issue), "{what}: {issue} isn't read out");
                    }
                    assert!(
                        body(&harness, size).contains_rect(warning.rect()),
                        "{what}: {:?}",
                        warning.rect()
                    );
                    assert!(ui::result::copy_enabled(&harness.ctx), "{what}");
                    let reached = focusable(&mut harness);
                    for label in ["Source", "Discard", "Later", "Copy"] {
                        assert!(reached.iter().any(|l| l == label), "{what}: {reached:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_result_without_findings_is_shown_as_ever() {
    let mut plain = review(&[], None);
    plain.result_text = "Good morning.".into();
    assert_eq!(plain.check, None);
    let harness = window(vec2(520.0, 380.0), move |ui| {
        let _ = ui::result::draw(ui, &mut plain.clone());
    });
    assert!(harness.query_by_role(Role::Status).is_none());
    for word in ["Check", "check"] {
        assert!(harness.query_by_label_contains(word).is_none());
    }
}

/// It is copied where the warning can be read.
#[test]
fn the_held_list_shows_a_damaged_result_instead_of_copying_it() {
    let item = |id, status: &str, check| HeldItemView {
        id,
        status: status.into(),
        action_label: "Translate to English".into(),
        snippet: "Good morning.".into(),
        is_problem: false,
        check,
        stopped: false,
        can_retry: false,
        can_open_settings: false,
        destination: String::new(),
    };
    for (status, check, copies) in [("Check result", true, 0), ("Result ready", false, 1)] {
        let model = HeldListModel {
            items: vec![item(1, status, check)],
            expanded: false,
        };
        let harness = window(vec2(520.0, 460.0), move |ui| {
            let _ = ui::held::draw_list(ui, &model);
        });
        harness.get_by_label("Show");
        harness.get_by_label(status);
        assert_eq!(harness.query_all_by_label("Copy").count(), copies);
    }
}

fn numbers(count: usize) -> Vec<Finding> {
    let finding = |n| Finding {
        issue: Issue::Number(format!("{}", 1_000 + n)),
        near: Some("The laptop costs 1,234.56 dollars and…".into()),
    };
    (1..=count).map(finding).collect()
}

/// Down to the window of a very small screen, whatever is shown. A button
/// that is off would have no visible reason.
#[test]
fn copy_is_within_reach_in_a_small_window() {
    for size in [vec2(416.0, 304.0), vec2(480.0, 300.0)] {
        for (found, banner) in [
            (findings(), None),
            (numbers(1), None),
            (numbers(20), None),
            (findings(), Some(COPY_FAILED)),
            (numbers(20), Some(COPY_FAILED)),
            (Vec::new(), Some(COPY_FAILED)),
        ] {
            for review in [review, review_with_tools] {
                let model = review(&found, banner);
                let has_tools = model.tools.is_some();
                let what = format!(
                    "{size}, {} findings, {banner:?}, tools {has_tools}",
                    found.len(),
                );
                let mut harness = window(size, move |ui| {
                    let _ = ui::result::draw(ui, &mut model.clone());
                });
                let copy = |harness: &Harness<'_>, state: &str| {
                    assert!(ui::result::copy_enabled(&harness.ctx), "{what}, {state}");
                    let warning = harness.query_by_label_contains("Check this before you use it:");
                    if let Some(warning) = warning {
                        let inside = body(harness, size).contains_rect(warning.rect());
                        assert!(inside, "{what}, {state}: {:?}", warning.rect());
                    }
                };
                copy(&harness, "as opened");
                // Under both banners there is no room for Source. Under one,
                // the buttons that work on the result get it if there are any.
                let source = harness.query_by_label("Source").is_some();
                let edit = harness.query_by_label("Edit").is_some();
                assert_eq!(
                    source || edit,
                    banner.is_none() || found.is_empty(),
                    "{what}"
                );
                assert_eq!(edit, has_tools && (source || edit), "{what}");
                if source {
                    harness.get_by_label("Source").click();
                    harness.run_steps(3);
                    copy(&harness, "Source open");
                }
                if found.len() > 1 {
                    harness.get_by_label_contains("Show all").click();
                    harness.run_steps(3);
                    copy(&harness, "all shown");
                    harness.get_by_label("Show less");
                }
            }
        }
    }
}

/// With the keyboard alone: the button says how many there are and whether
/// they are shown, and the list scrolls to the last one.
#[test]
fn every_finding_can_be_read() {
    for width in WIDTHS {
        for count in [5, 20] {
            let size = vec2(width, 380.0);
            let model = review(&numbers(count), None);
            let mut harness = window(size, move |ui| {
                let _ = ui::result::draw(ui, &mut model.clone());
            });
            let all = format!("Show all {count}");
            let button = harness.get_by_label(&all);
            assert_eq!(button.accesskit_node().data().is_expanded(), Some(false));
            let list = format!("{count} possible problems");
            assert!(harness.query_by_label(&list).is_none());

            let focus = |harness: &mut Harness<'_>, label: &str| {
                for _ in 0..12 {
                    harness.key_press(egui::Key::Tab);
                    harness.run_steps(2);
                    let node = harness.query_all_by_label(label).next();
                    if node.is_some_and(|node| node.is_focused()) {
                        return;
                    }
                }
                panic!("{label} can't have the focus");
            };
            focus(&mut harness, &all);
            harness.key_press(egui::Key::Enter);
            harness.run_steps(3);
            let button = harness.get_by_label("Show less");
            assert_eq!(button.accesskit_node().data().is_expanded(), Some(true));
            assert!(ui::result::copy_enabled(&harness.ctx));
            let warning = harness.get_by_label_contains("Check this before you use it:");
            let warning = warning.rect();
            assert!(body(&harness, size).contains_rect(warning));

            let last = format!("the number {} is missing or changed", 1_000 + count);
            let text = |harness: &Harness<'_>| {
                let all = harness.get_all_by_label_contains(&last);
                let texts = all.map(|node| node.rect());
                texts
                    .max_by(|a, b| a.height().total_cmp(&b.height()))
                    .unwrap()
            };
            if count > 5 {
                assert!(text(&harness).bottom() > warning.bottom());
                focus(&mut harness, &list);
                let first = text(&harness).top();
                let press = |harness: &mut Harness<'_>, key| {
                    harness.key_press(key);
                    harness.run_steps(2);
                    text(harness)
                };
                let page = first - press(&mut harness, egui::Key::PageDown).top();
                assert!(page > 18.0 && page < warning.height(), "{page}");
                let end = press(&mut harness, egui::Key::End);
                assert!(end.bottom() <= warning.bottom());
                assert_eq!(press(&mut harness, egui::Key::Home).top(), first);
                // One right after the other.
                let twice = press(&mut harness, egui::Key::PageDown).top();
                assert_eq!(first - twice, page);
                let row = twice - press(&mut harness, egui::Key::ArrowDown).top();
                assert!(row > 0.0 && row < page, "{row}");
                assert_eq!(press(&mut harness, egui::Key::ArrowUp).top(), twice);
                assert_eq!(press(&mut harness, egui::Key::PageUp).top(), first);
            }

            harness.get_by_label("Show less").click();
            harness.run_steps(3);
            harness.get_by_label(&all);
        }
    }
}

/// Whenever the list scrolls it can have the focus, also if only its last
/// row is out of sight.
#[test]
fn a_list_that_scrolls_can_have_the_focus() {
    let mut seen = [0; 2];
    // One of these lines is always about to need another row.
    let findings: Vec<Finding> = (0..5)
        .map(|n| Finding {
            issue: Issue::Number(format!("{}", 1_000 + n)),
            near: Some("n".repeat(8 + 2 * n)),
        })
        .collect();
    for width in (400..=440).step_by(5) {
        for height in [380, 400, 440] {
            let model = review(&findings, None);
            let mut harness = window(vec2(width as f32, height as f32), move |ui| {
                let _ = ui::result::draw(ui, &mut model.clone());
            });
            harness.get_by_label("Show all 5").click();
            harness.run_steps(3);
            let warning = harness.get_by_label_contains("Check this before you use it:");
            let end = warning.rect().bottom() - widgets::BANNER_PAD_Y;
            let mut texts = harness.get_all_by_label_contains("the number 1004 is missing");
            let text = texts.find(|node| node.accesskit_node().role() != Role::Status);
            let scrolls = text.unwrap().rect().bottom() > end + 0.5;
            let list = harness.query_by_label("5 possible problems").is_some();
            assert_eq!(list, scrolls, "{width} x {height}");
            seen[usize::from(scrolls)] += 1;
        }
    }
    assert!(seen.iter().all(|count| *count > 0), "{seen:?}");
}

// ---------------------------------------------------------------------
// Problem, size question, Settings, Templates
// ---------------------------------------------------------------------

#[test]
fn a_problem_tells_what_is_kept_next_to_retry() {
    let kept = "6 of 12 parts are done and kept. Retry continues from there.";
    let changed = "The glossary or a template has changed, so Retry sends the whole text again \
                   and copies the result.";
    for width in WIDTHS {
        for (stopped, title, kept) in [
            (false, "Request failed", kept),
            (true, "Stopped", kept),
            (false, "Request failed", changed),
        ] {
            let model = ProblemModel {
                action_label: "Translate to English".into(),
                snippet: "Guten Morgen. ".repeat(8),
                cause: "api.openai.com sent nothing for 30 s. If this model needs longer, raise \
                        Timeout in Settings."
                    .into(),
                primary: Some(ProblemPrimary::Retry),
                can_retry: true,
                retry_line: "Retry Translate to English — sends to https://api.openai.com".into(),
                origin_change: None,
                kept_line: Some(kept.into()),
                stopped,
                status: None,
                item_id: 1,
            };
            let size = vec2(width, 380.0);
            let harness = window(size, move |ui| {
                let _ = ui::held::draw_problem(ui, &model);
            });
            harness.get_by_label(title);
            let line = harness.get_by_label(kept).rect();
            assert!(body(&harness, size).contains_rect(line), "{line:?}");
            assert!(!harness.get_by_label("Retry").accesskit_node().is_disabled());
        }
    }
}

#[test]
fn the_size_question_says_how_many_requests_go_where() {
    let origin = "https://api.openai.com";
    for (parts, sentence) in [
        (
            None,
            format!("Translate to English sends this text to {origin}."),
        ),
        (
            Some((12, 12)),
            format!("Translate to English sends this text to {origin} in at least 12 requests."),
        ),
        (
            Some((6, 12)),
            format!(
                "Translate to English sends the rest of this text to {origin} in at least 6 \
                 requests."
            ),
        ),
        (
            Some((1, 12)),
            format!(
                "Translate to English sends the rest of this text to {origin} in at least 1 \
                 request."
            ),
        ),
    ] {
        for width in WIDTHS {
            let model = SizeConfirmModel {
                char_count: 40_000,
                preview: "Guten Morgen. ".repeat(20),
                action_label: "Translate to English".into(),
                destination: origin.into(),
                large: true,
                parts,
                examples: 0,
                confirm_id: 1,
                ..Default::default()
            };
            let harness = window(vec2(width, 340.0), move |ui| {
                let _ = ui::size_confirm::draw(ui, &model);
            });
            harness.get_by_label(&sentence);
            assert!(!harness.get_by_label("Send").accesskit_node().is_disabled());
        }
    }
}

/// What goes along is said in the same sentence as where to.
#[test]
fn the_size_question_says_that_corrections_go_along() {
    for (examples, says) in [
        (0, ""),
        (1, " Also sends 1 earlier correction."),
        (2, " Also sends 2 earlier corrections."),
    ] {
        for parts in [None, Some((12, 12))] {
            let requests = parts.map_or("", |_| " in at least 12 requests");
            let sentence = format!(
                "Translate to English sends this text to https://api.anthropic.com{requests}.{says}"
            );
            for width in WIDTHS {
                let model = SizeConfirmModel {
                    char_count: 40_000,
                    preview: "Guten Morgen. ".repeat(20),
                    action_label: "Translate to English".into(),
                    destination: "https://api.anthropic.com".into(),
                    large: true,
                    parts,
                    examples,
                    confirm_id: 1,
                    ..Default::default()
                };
                let harness = window(vec2(width, 340.0), move |ui| {
                    let _ = ui::size_confirm::draw(ui, &model);
                });
                harness.get_by_label(&sentence);
                harness.get_by_label("Send");
            }
        }
    }
}

/// The action can have a long name of its own.
#[test]
fn the_question_whether_to_quit_fits_its_window() {
    let body = "Quit, stop Translate into plain English for the newsletter of the association \
                and discard 12 held results or failed requests?";
    for zoom in [1.0, 1.25] {
        let size = ui::tray_modal::TRAY_HIDE_MODAL_SIZE / zoom;
        let model = ui::held::QuitModel { body: body.into() };
        let harness = window(size, move |ui| {
            let _ = ui::held::draw_quit(ui, &model);
        });
        let text = harness.get_by_label(body).rect();
        assert!(self::body(&harness, size).contains_rect(text), "{text:?}");
    }
}

#[test]
fn settings_say_what_the_timeout_means() {
    let mut model = ui::settings::SettingsModel {
        tab: ui::settings::SettingsTab::Provider,
        ..Default::default()
    };
    let harness = window(ui::settings::SETTINGS_INNER_SIZE, move |ui| {
        let _ = ui::settings::draw(ui, &mut model);
    });
    harness.get_by_label("Gives up when the provider sends nothing for this long.");
}

/// Only for an edited template, and only what the action would have.
#[test]
fn an_edited_template_says_what_is_no_longer_looked_for() {
    let note = |what: &str| {
        format!(
            "With an edited template, clipt9n doesn't look for {what}, and it sends long text in \
             one piece."
        )
    };
    let missing = "missing paragraphs, changed numbers or unused glossary terms";
    for (index, what) in [
        (0, Some(missing)),
        (1, Some("missing paragraphs or changed numbers")),
        (2, Some("changed numbers")),
        (3, None),
    ] {
        for edited in [false, true] {
            let mut model = ui::templates::TemplatesModel {
                selected: index,
                ..Default::default()
            };
            if edited {
                model.slots[index].source.push_str("\nBe brief.");
            }
            for size in [ui::templates::TEMPLATES_INNER_SIZE, vec2(480.0, 420.0)] {
                let mut model = model.clone();
                let harness = window(size, move |ui| {
                    let _ = ui::templates::draw(ui, &mut model);
                });
                match what.filter(|_| edited) {
                    Some(what) => {
                        harness.get_by_label(&note(what));
                    }
                    None => assert!(harness
                        .query_by_label_contains("With an edited template")
                        .is_none()),
                }
            }
        }
    }
}
