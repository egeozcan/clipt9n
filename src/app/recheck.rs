//! What still looks damaged after a result was changed.
//!
//! A change solves problems or leaves them, but it never adds one: the user
//! knows what they wrote, and a shorter text may lack a number because that
//! is what they asked for. In doubt a warning stays.

use std::time::{Duration, Instant};

use super::draft::Draft;
use super::held::{HeldKind, HeldWork, Job};
use crate::checks::{self, Finding, Issue, Scope};
use crate::glossary::Glossary;

/// The user is typing until no key came for this long.
const PAUSE: Duration = Duration::from_millis(400);

/// A result before and after a change.
struct Change<'a> {
    source: &'a str,
    before: &'a str,
    after: &'a str,
    /// The user changed it, not the service.
    by_user: bool,
}

/// Those of `findings`, which were true before the change, that still are.
fn remaining(findings: &[Finding], change: &Change<'_>, scope: &Scope<'_>) -> Vec<Finding> {
    let find = |text| checks::check(change.source, text, scope).findings;
    let (was, now) = (find(change.before), find(change.after));
    let left = findings.iter().filter(|f| holds(f, change, &was, &now));
    left.cloned().collect()
}

/// `was` and `now` are what the check finds before and after the change.
fn holds(finding: &Finding, change: &Change<'_>, was: &[Finding], now: &[Finding]) -> bool {
    let Change {
        source,
        before,
        after,
        by_user,
    } = *change;
    match &finding.issue {
        // Nothing in the text can tell.
        Issue::UnknownEnd => return true,
        Issue::LeftInSource => {
            let start = finding.near.as_deref().unwrap_or_default();
            let copied = |f: &Finding| f.issue == Issue::NotTranslated;
            return !by_user
                || squeezed(after).contains(start.trim_end_matches('…'))
                || now.iter().any(copied);
        }
        _ => {}
    }
    // These are found by comparing paragraph with paragraph, as long as
    // there are as many as in the source.
    let units = |text| checks::units_like(source, text).len();
    let paired = |text| units(text) == units(source);
    let by_paragraph = matches!(finding.issue, Issue::Short | Issue::Number(_));
    let lost_pairs = by_paragraph && paired(before) && !paired(after);
    if !lost_pairs {
        // Only the paragraph tells two of these apart.
        let one_of_many = matches!(finding.issue, Issue::Short | Issue::NotTranslated);
        let same = |f: &Finding| f.issue == finding.issue && !one_of_many;
        if was.contains(finding) {
            // The same number can be near another paragraph now.
            return now.contains(finding) || now.iter().any(|f| same(f) && !was.contains(f));
        }
        if was.iter().any(same) {
            return now.iter().any(same);
        }
    }
    // Only the check of a part of a long text finds it: solved if what was
    // missing is there now.
    let more = |text: &str| after.matches(text).count() > before.matches(text).count();
    match &finding.issue {
        Issue::Number(missing) | Issue::Span(missing) => !more(missing),
        Issue::Term { target, .. } => !more(target),
        Issue::Marker(marker) => after.contains(marker),
        _ => true,
    }
}

/// With one space between words, as [`checks::first_words`] has them.
fn squeezed(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl HeldWork {
    /// What looks damaged in the text on screen.
    pub(super) fn findings(&self) -> &[Finding] {
        match &self.kind {
            HeldKind::Result {
                findings, draft, ..
            } => draft.findings(findings),
            HeldKind::Original | HeldKind::Problem { .. } => &[],
        }
    }

    /// The user changed the text on screen to `now`.
    pub(super) fn edit(&mut self, now: &str, at: Instant) {
        let HeldKind::Result {
            text,
            findings,
            draft,
            ..
        } = &mut self.kind
        else {
            return;
        };
        if !draft.edit(text, now) {
            return;
        }
        // Without a warning there is nothing to solve. Taking a solution
        // back brings the warning back.
        let from = draft.last_edit().map_or(0, |(from, _)| from);
        if !draft.findings_of(from, findings).is_empty() {
            draft.check_at = Some(at + PAUSE);
        }
    }

    /// How long the user may still be typing, if they have changed the text
    /// and it is to be checked again then.
    pub(super) fn check_due(&self, now: Instant) -> Option<Duration> {
        let HeldKind::Result { draft, .. } = &self.kind else {
            return None;
        };
        Some(draft.check_at?.saturating_duration_since(now))
    }
}

impl super::ClipApp {
    /// Check the edited text of `item` now if it hasn't been since the last
    /// key: it is about to be used, or another version shown.
    pub(super) fn finish_check(&self, item: &mut HeldWork) {
        let HeldWork { job, kind, .. } = item;
        let HeldKind::Result {
            text,
            findings,
            draft,
            ..
        } = kind
        else {
            return;
        };
        if draft.check_at.take().is_none() {
            return;
        }
        let Some((from, edit)) = draft.last_edit() else {
            return;
        };
        let change = Change {
            source: &job.source_text,
            before: draft.version(from, text),
            after: draft.version(edit, text),
            by_user: true,
        };
        let left = self.remaining(job, draft.findings_of(from, findings), &change);
        draft.set_findings(edit, left);
    }

    /// What looks damaged in `new`, which the service made from the text on
    /// screen of `item` and in which it found `own`.
    pub(super) fn findings_after_refining(
        &self,
        item: &HeldWork,
        new: &str,
        own: Vec<Finding>,
    ) -> Vec<Finding> {
        let change = Change {
            source: &item.job.source_text,
            before: item.text().unwrap_or_default(),
            after: new,
            by_user: false,
        };
        let mut left = self.remaining(&item.job, item.findings(), &change);
        for finding in own {
            if !left.iter().any(|known| known.issue == finding.issue) {
                left.push(finding);
            }
        }
        left
    }

    fn remaining(&self, job: &Job, findings: &[Finding], change: &Change<'_>) -> Vec<Finding> {
        if findings.is_empty() {
            return Vec::new();
        }
        let from = job.detected_source_lang.as_deref();
        let to = super::pure::target_lang_for(&job.action);
        let glossary = Glossary::read_shared(&self.glossary);
        let terms =
            glossary.matching_entries(change.source, from, to.as_deref(), &job.cfg.glossary);
        let scope = Scope::of(&job.action, &self.templates, from, terms);
        remaining(findings, change, &scope)
    }
}

impl Draft {
    /// The edit that the editor made, or was closed on, and the version it
    /// was made from.
    fn last_edit(&self) -> Option<(usize, usize)> {
        let edit = self.newer.last().filter(|last| last.refined.is_none())?;
        Some((edit.made_from, self.newer.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::flow_tests::{job, native_close};
    use super::super::review_tests::Review;
    use super::super::translation::TranslationOutcome;
    use super::super::AppState;
    use super::*;
    use crate::glossary::GlossaryEntry;
    use crate::llm::templates::Templates;
    use crate::translator::{Action, Translated};
    use crate::ui::held::HeldListOutcome;
    use egui::{Key, Modifiers};

    const WARNING: &str = "Check this before you use it:";
    const SOURCE: &str = "The laptop costs 1,234 euros.\nIt was sold in the shop on the corner.\n\
                          See https://example.com/offer for the invoice.";

    fn to_german() -> Action {
        Action::Translate {
            code: "de".into(),
            label: None,
        }
    }

    fn entry() -> GlossaryEntry {
        GlossaryEntry {
            source: "invoice".into(),
            target: "Rechnung".into(),
            languages: vec!["*".into()],
            note: None,
        }
    }

    /// What is left of what the check finds in `before`.
    fn left(source: &str, before: &str, after: &str, by_user: bool) -> (Vec<Issue>, Vec<Issue>) {
        let (action, templates, entry) = (to_german(), Templates::built_in(), entry());
        let scope = Scope::of(&action, &templates, Some("en"), vec![&entry]);
        let found = checks::check(source, before, &scope).findings;
        let change = Change {
            source,
            before,
            after,
            by_user,
        };
        let left = remaining(&found, &change, &scope);
        let issues = |findings: Vec<Finding>| findings.into_iter().map(|f| f.issue).collect();
        (issues(found), issues(left))
    }

    #[test]
    fn a_solved_problem_leaves_and_the_others_stay() {
        let good = "Der Laptop kostet 1.234 Euro.\nEr wurde im Laden an der Ecke verkauft.\n\
                    Die Rechnung steht unter https://example.com/offer.";
        assert_eq!(left(SOURCE, good, good, true).0, []);
        for (right, wrong, issue) in [
            ("1.234", "1.324", Issue::Number("1,234".into())),
            (
                "example.com/offer",
                "example.com/angebot",
                Issue::Span("https://example.com/offer".into()),
            ),
            (
                "Rechnung",
                "Quittung",
                Issue::Term {
                    source: "invoice".into(),
                    target: "Rechnung".into(),
                },
            ),
            (
                "\nEr wurde im Laden an der Ecke verkauft.",
                "",
                Issue::Missing,
            ),
            (
                "an der Ecke verkauft.",
                "</s>",
                Issue::Marker("</s>".into()),
            ),
        ] {
            let bad = good.replace(right, wrong);
            let (found, still) = left(SOURCE, &bad, &bad, true);
            assert!(found.contains(&issue), "{issue:?}: {found:?}");
            assert_eq!(found, still);
            let elsewhere = bad.replace("Der Laptop", "Der neue Laptop");
            assert!(left(SOURCE, &bad, &elsewhere, true).1.contains(&issue));
            assert!(
                !left(SOURCE, &bad, good, true).1.contains(&issue),
                "{issue:?}"
            );
        }
    }

    /// The user knows what they deleted.
    #[test]
    fn a_change_adds_no_problem() {
        let bad = "Der Laptop kostet 1.324 Euro.\nEr wurde im Laden an der Ecke verkauft.\n\
                   Die Rechnung steht unter https://example.com/offer.";
        for by_user in [true, false] {
            let (found, still) = left(SOURCE, bad, "Der Laptop ist teuer.", by_user);
            assert_eq!(found, [Issue::Number("1,234".into())]);
            assert_eq!(still, found);
        }
    }

    /// Without its counterpart a paragraph can't be judged, and the number
    /// stands in another one.
    #[test]
    fn another_line_solves_nothing() {
        let source = "It costs 1,234 euros.\nThe other one costs 1,234 euros, too.";
        let bad = "Es kostet 1.324 Euro.\nDas andere kostet auch 1.234 Euro.";
        let longer = format!("Hallo!\n{bad}");
        let (found, still) = left(source, bad, &longer, true);
        assert_eq!(found, [Issue::Number("1,234".into())]);
        assert_eq!(still, found);
        // Told once more, it is there.
        let (_, still) = left(source, bad, &format!("Es sind 1,234!\n{bad}"), true);
        assert_eq!(still, []);
    }

    /// Findings that only the check of a part of a long text makes, or that
    /// no check of the text does.
    #[test]
    fn what_cannot_be_found_again_stays_until_it_is_there() {
        let (action, templates) = (to_german(), Templates::built_in());
        let scope = Scope::of(&action, &templates, Some("en"), Vec::new());
        let finding = |issue, near: Option<&str>| Finding {
            issue,
            near: near.map(String::from),
        };
        let left = |finding: &Finding, before: &str, after: &str, by_user| {
            let change = Change {
                source: SOURCE,
                before,
                after,
                by_user,
            };
            !remaining(std::slice::from_ref(finding), &change, &scope).is_empty()
        };
        let good = "Der Laptop kostet 1.234 Euro.\nEr wurde im Laden an der Ecke verkauft.\n\
                    Mehr unter https://example.com/offer zur Rechnung.";

        let number = finding(Issue::Number("99".into()), None);
        assert!(left(&number, good, &format!("{good} 98"), true));
        assert!(!left(&number, good, &format!("{good} 99"), true));
        // In a part it is named with the part's first words.
        let missing = finding(Issue::Missing, Some("Something else"));
        let short = good.replace("Er wurde im Laden an der Ecke verkauft.\n", "");
        assert!(left(
            &missing,
            &short,
            &short.replace("Mehr", "Alles"),
            true
        ));
        assert!(!left(&missing, &short, good, true));
        let end = finding(Issue::UnknownEnd, None);
        assert!(left(&end, good, "Etwas anderes.", true));

        let paragraph = "It was sold in the shop on the corner.";
        let part = finding(Issue::LeftInSource, Some("It was sold in the shop on the…"));
        let before = good.replace("Er wurde im Laden an der Ecke verkauft.", paragraph);
        assert!(left(
            &part,
            &before,
            &before.replace("1.234", "1.235"),
            true
        ));
        // Its start was changed, but not the rest.
        let begun = before.replace("It was sold", "It was sold yesterday");
        assert!(left(&part, &before, &begun, true));
        assert!(!left(&part, &before, good, true));
        assert!(left(&part, &before, good, false), "nobody has looked at it");
    }

    // -----------------------------------------------------------------
    // In the window
    // -----------------------------------------------------------------

    const PRICE: &str = "The laptop costs 1,234 euros in the shop on the corner.";
    const WRONG: &str = "Der Laptop kostet Euro in dem Laden an der Ecke.";

    /// Review of a translation without the price, whose cursor is before
    /// "Euro" once the editor is open.
    fn flagged() -> Review {
        let mut job = job(PRICE, true);
        job.action = to_german();
        job.detected_source_lang = Some("en".into());
        let mut review = Review::of_job(job, WRONG);
        flag(&mut review, Issue::Number("1,234".into()));
        review.frame(vec![]);
        review
    }

    fn flag(review: &mut Review, issue: Issue) {
        let AppState::ShowingResult { item, .. } = &mut review.app.app_state else {
            panic!("{}", review.app.app_state.label());
        };
        if let HeldKind::Result { findings, .. } = &mut item.kind {
            let near = Some(checks::first_words(PRICE));
            findings.push(Finding { issue, near });
        }
    }

    fn edit_price(review: &mut Review) {
        review.letter('e');
        for _ in "Der Laptop kostet ".chars() {
            review.press(Key::ArrowRight, "");
        }
    }

    fn write_price(review: &mut Review) {
        for (key, digit) in [
            (Key::Num1, "1"),
            (Key::Num2, "2"),
            (Key::Num3, "3"),
            (Key::Num4, "4"),
            (Key::Space, " "),
        ] {
            review.press(key, digit);
        }
    }

    fn warns(review: &mut Review) -> bool {
        review
            .labels()
            .iter()
            .any(|label| label.starts_with(WARNING))
    }

    #[test]
    fn the_warning_goes_when_the_user_has_solved_it() {
        let mut review = flagged();
        assert!(warns(&mut review));
        edit_price(&mut review);
        write_price(&mut review);
        assert!(review.text().contains("1234 Euro"), "{}", review.text());
        review.pause(100);
        assert!(warns(&mut review), "still typing");
        review.pause(400);
        assert!(!warns(&mut review));

        // Taken back in the same editor: it is there again.
        for _ in "1234 ".chars() {
            review.press(Key::Backspace, "");
        }
        review.pause(500);
        review.press(Key::X, "x");
        review.pause(500);
        assert!(warns(&mut review));
        review.press(Key::Backspace, "");
        write_price(&mut review);
        review.escape();
        assert!(!warns(&mut review), "at once, when the editor is closed");

        // Each version has its own.
        review.pause(2_000);
        review.letter('b');
        assert_eq!(review.text(), WRONG);
        assert!(warns(&mut review));
        review.letter('b');
        assert!(!warns(&mut review));
    }

    /// In held work, Copy copies what is right and shows what isn't.
    #[test]
    fn an_edited_result_waits_with_the_warning_it_still_has() {
        for solved in [true, false] {
            let mut review = flagged();
            edit_price(&mut review);
            if solved {
                write_price(&mut review);
            } else {
                review.write("x");
            }
            let ctx = review.ctx.clone();
            native_close(&mut review.app, &ctx);
            let status = if solved {
                "Result ready"
            } else {
                "Check result"
            };
            assert_eq!(review.app.held[0].status(), status);
            let id = review.app.held[0].id;
            review.app.open_held_list(false);
            review
                .app
                .apply_held_list_outcome(&ctx, HeldListOutcome::Copy(id));
            assert_eq!(review.copied().len(), usize::from(solved));
            if !solved {
                assert!(warns(&mut review));
            }
        }
    }

    /// Who writes the term instead of accepting that it is missing still
    /// wants to know.
    #[test]
    fn a_term_that_was_put_in_is_warned_about_again() {
        for solved in [true, false] {
            let mut review = flagged();
            let term = GlossaryEntry {
                source: "laptop".into(),
                target: "Klapprechner".into(),
                ..entry()
            };
            let glossary = Glossary::from_entries(vec![term]).unwrap();
            let path = review.app.glossary_path.clone();
            review.app.install_glossary(path, glossary);
            if let AppState::ShowingResult { item, .. } = &mut review.app.app_state {
                if let HeldKind::Result { findings, .. } = &mut item.kind {
                    findings.clear();
                }
            }
            let (source, target) = ("laptop".into(), "Klapprechner".into());
            flag(&mut review, Issue::Term { source, target });
            review.letter('e');
            review.write(if solved { "klapprechner" } else { "x" });
            // Right after the last key.
            review.command_enter();
            assert_eq!(review.copied().len(), 1);
            assert_eq!(review.app.quiet_terms.is_empty(), solved);
        }
    }

    fn answer(review: &mut Review, text: &str, own: Vec<Finding>) {
        let AppState::Translating { job, .. } = &review.app.app_state else {
            panic!("{}", review.app.app_state.label());
        };
        let outcome = TranslationOutcome {
            result: Ok(Translated {
                text: text.into(),
                findings: own,
            }),
            gen: review.app.dispatch_gen,
            job: job.clone(),
            target: None,
        };
        let ctx = review.ctx.clone();
        review.app.handle_translation_done(outcome, &ctx);
        review.frame(vec![]);
    }

    /// A shorter text may lack what the longer one had. What that one
    /// lacked already, it still lacks.
    #[test]
    fn a_refined_result_keeps_the_warning_and_gets_none_for_being_short() {
        let mut review = flagged();
        review.letter('s');
        answer(&mut review, "Laptop im Laden.", Vec::new());
        assert_eq!(review.text(), "Laptop im Laden.");
        assert_eq!(review.item().findings().len(), 1);
        assert!(warns(&mut review));

        // The price is back, whoever wrote it.
        review.app.last_translation_at = None;
        review.letter('f');
        answer(&mut review, "Der Laptop kostet 1.234 Euro.", Vec::new());
        assert_eq!(review.item().findings(), []);
        assert!(!warns(&mut review));

        // Without a warning there never is one, but for a broken reply.
        let mut review = Review::of("One 12,345 and https://example.com");
        review.letter('s');
        answer(&mut review, "Short.", Vec::new());
        assert!(!warns(&mut review));
        review.app.last_translation_at = None;
        review.letter('f');
        let marker = Finding {
            issue: Issue::Marker("</s>".into()),
            near: None,
        };
        answer(&mut review, "Formal.</s>", vec![marker]);
        assert!(warns(&mut review));
        // Which the user can solve as well.
        review.letter('e');
        review.frame(super::super::review_tests::down(
            Key::End,
            None,
            Modifiers::COMMAND,
            "",
        ));
        for _ in "</s>".chars() {
            review.press(Key::Backspace, "");
        }
        review.escape();
        assert_eq!(review.text(), "Formal.");
        assert!(!warns(&mut review));
    }
}
