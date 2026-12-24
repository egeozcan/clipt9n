//! When a changed result is looked at again, and what is left of its
//! warnings then. The rule is in [`solved`].

use std::time::{Duration, Instant};

use super::held::{HeldKind, HeldWork, Job};
use crate::checks::{is_of_chat, solved, Finding, Issue, Scope};
use crate::glossary::Glossary;

/// The user is typing until no key came for this long.
const PAUSE: Duration = Duration::from_millis(400);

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
        // back brings the warning back, also in another edit.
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

/// Left over from the formatting, not from a model's chat format.
fn is_piece_of_tag(finding: &Finding) -> bool {
    matches!(&finding.issue, Issue::Marker(marker) if !is_of_chat(marker))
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
        let texts = [from, edit].map(|version| draft.version(version, text));
        let left = self.remaining(job, draft.findings_of(from, findings), texts);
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
        let texts = [item.text().unwrap_or_default(), new];
        let mut left = self.remaining(&item.job, item.findings(), texts);
        for finding in own {
            if !left.iter().any(|known| known.issue == finding.issue) {
                left.push(finding);
            }
        }
        left
    }

    /// [`solved::remaining`] of `findings` in the result of `job`; `texts`: before
    /// and after the change.
    fn remaining(&self, job: &Job, findings: &[Finding], texts: [&str; 2]) -> Vec<Finding> {
        if findings.is_empty() {
            return Vec::new();
        }
        let from = job.detected_source_lang.as_deref();
        let to = super::pure::target_lang_for(&job.action);
        let glossary = Glossary::read_shared(&self.glossary);
        let terms =
            glossary.matching_entries(&job.source_text, from, to.as_deref(), &job.cfg.glossary);
        let scope = Scope::of(&job.action, &self.templates, from, terms);
        let mut left = solved::remaining(findings, &job.source_text, texts, &scope);
        // Only the first piece of a numbered tag was named.
        if findings.iter().any(is_piece_of_tag) && !left.iter().any(is_piece_of_tag) {
            let markup = job.markup.as_deref();
            let other = markup.and_then(|m| m.leftover(&job.source_text, "", texts[1]));
            left.extend(other.map(|piece| Finding {
                issue: Issue::Marker(piece),
                near: None,
            }));
        }
        left
    }
}

#[cfg(test)]
mod tests {
    use super::super::flow_tests::{job, native_close};
    use super::super::review_tests::Review;
    use super::super::translation::TranslationOutcome;
    use super::super::AppState;
    use super::*;
    use crate::checks::first_words;
    use crate::glossary::GlossaryEntry;
    use crate::translator::{Action, Translated};
    use crate::ui::held::HeldListOutcome;
    use egui::{Key, Modifiers};

    const WARNING: &str = "Check this before you use it:";
    const PRICE: &str = "The laptop costs 1,234 euros in the shop on the corner.";
    const WRONG: &str = "Der Laptop kostet Euro in dem Laden an der Ecke.";

    /// Review of a translation without the price, whose cursor is before
    /// "Euro" once the editor is open.
    fn flagged() -> Review {
        let mut job = job(PRICE, true);
        job.action = Action::Translate {
            code: "de".into(),
            label: None,
        };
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
            let near = Some(first_words(PRICE));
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

    /// Added first and written into afterwards, a line is still not one of
    /// the result's.
    #[test]
    fn two_edits_count_like_one() {
        let mut review = flagged();
        review.letter('e');
        review.write("Preis\n");
        review.escape();
        assert!(warns(&mut review));
        review.pause(2_000);
        review.letter('e');
        write_price(&mut review);
        review.escape();
        assert!(
            review.text().starts_with("1234 Preis\n"),
            "{}",
            review.text()
        );
        assert!(warns(&mut review));
    }

    #[test]
    fn what_only_the_user_can_solve_is_told_as_what_it_was() {
        let mut review = flagged();
        flag(&mut review, Issue::NotTranslated);
        let before = |review: &mut Review| {
            let labels = review.labels();
            labels
                .iter()
                .any(|label| label.contains("before your changes: a paragraph"))
        };
        assert!(!before(&mut review));
        edit_price(&mut review);
        write_price(&mut review);
        review.escape();
        assert_eq!(review.item().findings().len(), 1);
        assert!(before(&mut review));
        review.pause(2_000);
        review.letter('b');
        assert!(!before(&mut review));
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
                languages: vec!["*".into()],
                note: None,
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

    /// Not while somebody is typing on, and not before the user can have seen
    /// the warning.
    #[test]
    fn enter_copies_a_warned_result_after_a_pause_only() {
        let hint = |review: &mut Review| {
            let labels = review.labels();
            labels.iter().any(|label| label.contains("after a pause"))
        };
        for (warned, wait, copied) in [(true, 400, 0), (true, 500, 1), (false, 0, 1)] {
            let mut review = Review::of("Hello");
            let item = review.item().clone();
            if warned {
                flag(&mut review, Issue::Missing);
            }
            // The same result once more: it appears now.
            let shown = review.item().clone();
            review.app.app_state = AppState::Idle;
            review.frame(vec![]);
            review.pause(5_000);
            review.app.show_item(shown, None);
            review.frame(vec![]);
            assert_eq!(review.text(), item.text().unwrap());
            review.pause(wait);
            review.press(Key::Enter, "");
            assert_eq!(review.copied().len(), copied, "{warned}, {wait}");
            if copied == 0 {
                assert!(hint(&mut review));
                review.pause(500);
                assert!(!hint(&mut review));
                review.press(Key::Enter, "");
                assert_eq!(review.copied().len(), 1);
            }
        }

        // The end of a word that is being typed, or came in one batch.
        let mut review = flagged();
        review.pause(5_000);
        review.write("two");
        review.press(Key::Enter, "");
        assert_eq!(review.copied().len(), 0);
        review.pause(5_000);
        let mut word = super::super::review_tests::down(Key::A, None, Modifiers::NONE, "a");
        word.extend(super::super::review_tests::down(
            Key::Enter,
            None,
            Modifiers::NONE,
            "",
        ));
        review.frame(word);
        assert_eq!(review.copied().len(), 0);
        assert!(hint(&mut review));
    }

    /// What the user solves in the editor is said there, and the text stays
    /// where it is.
    #[test]
    fn the_window_says_that_a_warning_is_solved() {
        let mut review = flagged();
        let solved = |review: &mut Review| review.labels().iter().any(|l| l == "Solved");
        edit_price(&mut review);
        assert!(!solved(&mut review));
        write_price(&mut review);
        review.pause(500);
        assert!(!warns(&mut review) && solved(&mut review));
        review.escape();
        assert!(!warns(&mut review) && !solved(&mut review));
    }

    fn answer(review: &mut Review, text: &str, own: Vec<Finding>) {
        let AppState::Translating { job, .. } = &review.app.app_state else {
            panic!("{}", review.app.app_state.label());
        };
        let outcome = TranslationOutcome {
            result: Ok(Translated {
                text: text.into(),
                findings: own,
                html: None,
            }),
            gen: review.app.dispatch_gen,
            job: job.clone(),
            target: None,
        };
        let ctx = review.ctx.clone();
        review.app.handle_translation_done(outcome, &ctx);
        review.frame(vec![]);
        review.pause(500);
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

        // The price is back in the line, whoever wrote it.
        review.app.last_translation_at = None;
        review.letter('f');
        answer(&mut review, "Laptop im Laden: 1.234 Euro.", Vec::new());
        assert_eq!(review.item().findings(), []);
        assert!(!warns(&mut review));

        // The same is said only once.
        let end = Finding {
            issue: Issue::UnknownEnd,
            near: None,
        };
        for _ in 0..2 {
            review.app.last_translation_at = None;
            review.letter('s');
            answer(&mut review, "Laptop im Laden.", vec![end.clone()]);
            assert_eq!(review.item().findings(), std::slice::from_ref(&end));
        }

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

    /// The reply has pieces of two numbered tags, and the warning names one.
    #[test]
    fn every_piece_of_a_tag_has_to_go() {
        const SOURCE: &str = "Guten Tag und auf Wiedersehen.";
        let html = "<p><b>Guten</b> Tag und <i>auf</i> Wiedersehen.</p>";
        let mut job = job(SOURCE, true);
        job.markup = crate::markup::parse(html, SOURCE).map(std::sync::Arc::new);
        let markup = job.markup.clone().unwrap();
        let reply = "Good</1 day and good</2 bye, </1 again.";
        let review = Review::of("Hello");
        for (fixed, left) in [
            ("Good day and good</2 bye, </1 again.", Some("</1")),
            ("Good day and good</2 bye, again.", Some("</2")),
            ("Good</1 day and good bye, again.", Some("</1")),
            ("Good day and good bye, again.", None),
            ("Bye.", None),
        ] {
            let found = Finding {
                issue: Issue::Marker(markup.leftover(SOURCE, reply, reply).unwrap()),
                near: None,
            };
            let now = review.app.remaining(&job, &[found], [reply, fixed]);
            let left = left.map(|piece| Issue::Marker(piece.into()));
            assert!(
                now.iter().map(|finding| &finding.issue).eq(&left),
                "{now:?}"
            );
        }
        // A marker of a chat format has nothing to do with it.
        let chat = Finding {
            issue: Issue::Marker("</s>".into()),
            near: None,
        };
        let texts = ["Bye</s> </1", "Bye </1"];
        assert_eq!(review.app.remaining(&job, &[chat], texts), []);
    }
}
