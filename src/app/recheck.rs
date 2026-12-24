//! What still looks damaged after a result was changed.
//!
//! A warning only goes where the text itself shows that it is solved: a
//! marker is gone, or a number, a link or a term is back in a line that was
//! there before. Whether a paragraph is complete or translated now, nothing
//! here can tell, so those warnings stay until the text is copied or
//! discarded. One that stays too long is a nuisance; one that goes too early
//! lets a wrong number through.
//!
//! A change never adds a problem either: the user knows what they wrote, and
//! a shorter text may lack a number because that is what they asked for.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::held::{HeldKind, HeldWork, Job};
use crate::checks::{self, Finding, Issue, Scope};
use crate::diff;
use crate::glossary::Glossary;

/// The user is typing until no key came for this long.
const PAUSE: Duration = Duration::from_millis(400);

/// Those of `findings`, which the text `before` has, that are still true of
/// the text `after`.
fn remaining(
    findings: &[Finding],
    source: &str,
    [before, after]: [&str; 2],
    scope: &Scope<'_>,
) -> Vec<Finding> {
    let now = checks::check(source, after, scope).findings;
    let lines = Lines::compare(before, after);
    let is_solved = |finding: &&Finding| {
        if let Issue::Marker(marker) = &finding.issue {
            return !after.contains(marker);
        }
        let same = |other: &&Finding| other.issue == finding.issue;
        // Two paragraphs can lack the same number.
        let missing = findings.iter().filter(same).count();
        let put_back = lines.gained(|line| finding.issue.times_put_back(line, scope));
        put_back >= missing && !now.iter().any(|other| same(&other))
    };
    let left = findings.iter().filter(|finding| !is_solved(finding));
    left.cloned().collect()
}

/// The lines that differ between two versions of a text. One that was only
/// moved isn't among them.
struct Lines<'a> {
    /// In the old version only.
    gone: Vec<&'a str>,
    /// In the new version only, and made from a line of the old one. An
    /// added line isn't among them.
    changed: Vec<&'a str>,
}

impl<'a> Lines<'a> {
    fn compare(before: &'a str, after: &'a str) -> Self {
        let (old, new) = (Line::all(before), Line::all(after));
        let gone = Line::missing(&old, &new);
        let fresh = Line::missing(&new, &old);
        let mut pairs = Vec::new();
        for (g, old_line) in gone.iter().enumerate() {
            for (f, new_line) in fresh.iter().enumerate() {
                let same_place = old.len() == new.len() && old_line.at == new_line.at;
                if let Some(shared) = old_line.became(new_line, same_place) {
                    let distance = old_line.at.abs_diff(new_line.at);
                    pairs.push((Reverse(shared), distance, g, f));
                }
            }
        }
        // The most similar ones belong together.
        pairs.sort_unstable();
        let mut taken = vec![false; gone.len()];
        let mut is_changed = vec![false; fresh.len()];
        for (_, _, g, f) in pairs {
            if !taken[g] && !is_changed[f] {
                (taken[g], is_changed[f]) = (true, true);
            }
        }
        let changed = fresh.iter().zip(is_changed).filter(|(_, changed)| *changed);
        Self {
            changed: changed.map(|(line, _)| line.text).collect(),
            gone: gone.iter().map(|line| line.text).collect(),
        }
    }

    /// How often something was put into a line that was there before.
    /// `count` is how often it is in a line. What a line had that is gone
    /// may only have moved.
    fn gained(&self, count: impl Fn(&str) -> usize) -> usize {
        let sum = |lines: &[&str]| -> usize { lines.iter().map(|line| count(line)).sum() };
        sum(&self.changed).saturating_sub(sum(&self.gone))
    }
}

struct Line<'a> {
    text: &'a str,
    at: usize,
    /// Sorted, without the numbers.
    words: Vec<String>,
}

impl<'a> Line<'a> {
    fn all(text: &'a str) -> Vec<Self> {
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        let line = |(at, text)| {
            let words = diff::words(text).filter(|word| !word.contains(char::is_numeric));
            let mut words: Vec<String> = words.map(str::to_lowercase).collect();
            words.sort_unstable();
            Self { text, at, words }
        };
        lines.enumerate().map(line).collect()
    }

    /// Those of `lines` that `other` doesn't have, word for word.
    fn missing<'b>(lines: &'b [Self], other: &[Self]) -> Vec<&'b Self> {
        let mut there: HashMap<&str, usize> = HashMap::new();
        for line in other {
            *there.entry(line.text).or_default() += 1;
        }
        let is_missing = |line: &&Self| match there.get_mut(line.text) {
            Some(count) if *count > 0 => {
                *count -= 1;
                false
            }
            _ => true,
        };
        lines.iter().filter(is_missing).collect()
    }

    /// How many words this line and `new` have in common, if `new` can be
    /// this line after a change: with most of its words, or one of two. A heading of one word or a number on its own has nothing else to
    /// be known by than its place.
    fn became(&self, new: &Self, same_place: bool) -> Option<usize> {
        let shared = shared(&self.words, &new.words);
        let most =
            |line: &Self| 2 * shared > line.words.len() || (shared, line.words.len()) == (1, 2);
        let has_number = |line: &Self| line.text.contains(char::is_numeric);
        let is_it = match shared {
            0 => {
                let words = [self.words.len(), new.words.len()];
                same_place
                    && match words {
                        [0, 0] => true,
                        [1, 1] => !has_number(self) && !has_number(new),
                        _ => false,
                    }
            }
            1 => most(self) && most(new),
            _ => most(self),
        };
        is_it.then_some(shared)
    }
}

/// How many words two sorted lists have in common.
fn shared(a: &[String], b: &[String]) -> usize {
    let (mut i, mut j, mut shared) = (0, 0, 0);
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        shared += usize::from(x == y);
        (i, j) = (i + usize::from(x <= y), j + usize::from(y <= x));
    }
    shared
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

    /// [`remaining`] of `findings` in the result of `job`; `texts`: before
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
        remaining(findings, &job.source_text, texts, &scope)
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

    /// What the check finds in `before`, and what is left of it in `after`.
    fn left(source: &str, before: &str, after: &str) -> [Vec<Issue>; 2] {
        let (action, templates, entry) = (to_german(), Templates::built_in(), entry());
        let scope = Scope::of(&action, &templates, Some("en"), vec![&entry]);
        let found = checks::check(source, before, &scope).findings;
        let left = remaining(&found, source, [before, after], &scope);
        [found, left].map(|findings| findings.into_iter().map(|f| f.issue).collect())
    }

    /// Whether the warning about `issue` in `before`, which no check of the
    /// whole text finds, is still there in `after`.
    fn stays(issue: Issue, before: &str, after: &str) -> bool {
        let (action, templates) = (to_german(), Templates::built_in());
        let scope = Scope::of(&action, &templates, Some("en"), Vec::new());
        let findings = [Finding { issue, near: None }];
        !remaining(&findings, SOURCE, [before, after], &scope).is_empty()
    }

    const GOOD: &str = "Der Laptop kostet 1.234 Euro.\n\
                        Er wurde im Laden an der Ecke verkauft.\n\
                        Die Rechnung steht unter https://example.com/offer.";

    #[test]
    fn a_solved_problem_leaves_and_the_others_stay() {
        assert_eq!(left(SOURCE, GOOD, GOOD)[0], []);
        let term = Issue::Term {
            source: "invoice".into(),
            target: "Rechnung".into(),
        };
        let link = Issue::Span("https://example.com/offer".into());
        for (right, wrong, issue) in [
            ("1.234", "1.324", Issue::Number("1,234".into())),
            ("example.com/offer", "example.com/angebot", link),
            ("Rechnung", "Quittung", term),
            ("Ecke", "Ecke</s>", Issue::Marker("</s>".into())),
        ] {
            let bad = GOOD.replace(right, wrong);
            let [found, still] = left(SOURCE, &bad, &bad);
            assert!(found.contains(&issue), "{issue:?}: {found:?}");
            assert_eq!(found, still);
            let elsewhere = bad.replace("Der Laptop", "Der neue Laptop");
            assert!(left(SOURCE, &bad, &elsewhere)[1].contains(&issue));
            for solved in [GOOD.to_string(), format!("Hallo!\n{GOOD}\nBis bald")] {
                assert_eq!(left(SOURCE, &bad, &solved)[1], [], "{issue:?}");
            }
        }
    }

    /// Whether these are solved, only a person can tell.
    #[test]
    fn other_warnings_stay_whatever_is_changed() {
        let without = GOOD.replace("\nEr wurde im Laden an der Ecke verkauft.", "");
        assert_eq!(
            left(SOURCE, &without, GOOD),
            [[Issue::Missing], [Issue::Missing]]
        );
        for issue in [
            Issue::Missing,
            Issue::Short,
            Issue::Long,
            Issue::NotTranslated,
            Issue::Refusal,
            Issue::CodeBlock,
            Issue::LeftInSource,
            Issue::UnknownEnd,
        ] {
            for after in [GOOD, "Etwas ganz anderes."] {
                assert!(stays(issue.clone(), "Kaputt.", after), "{issue:?}");
            }
        }
    }

    /// The user knows what they deleted.
    #[test]
    fn a_change_adds_no_problem() {
        let bad = GOOD.replace("1.234", "1.324");
        let [found, still] = left(SOURCE, &bad, "Der Laptop ist teuer.");
        assert_eq!(found, [Issue::Number("1,234".into())]);
        assert_eq!(still, found);
    }

    /// The number has to be there on its own, in a line that was there.
    #[test]
    fn something_like_it_or_somewhere_else_solves_nothing() {
        let source = "The chair costs 25 euros.\nThe table is still in the shop.";
        let bad = "Der Stuhl kostet 35 Euro.\nDer Tisch steht noch im Laden.";
        for after in [
            format!("Berlin, 3. Januar 2025\n{bad}"),
            format!("{bad}\nEs sind 25 Euro."),
            format!("{bad}\nTel. 0171 2512345"),
            bad.replace("35 Euro", "35 Euro (Stand 2025)"),
            bad.replace("35", "1.250"),
            bad.replace("35", "255"),
            // The two lines the other way round.
            "Der Tisch steht noch im Laden.\nDer Stuhl kostet 35 Euro.".into(),
        ] {
            let longer = format!("Hallo!\n{after}");
            for after in [after, longer] {
                let [found, still] = left(source, bad, &after);
                assert_eq!(found, [Issue::Number("25".into())]);
                assert_eq!(still, found, "{after}");
            }
        }
        for after in ["25", "25,00", "genau 25"] {
            let after = bad.replace("35", after);
            assert_eq!(left(source, bad, &after)[1], [], "{after}");
        }

        // In another line that was there: the wrong one still lacks it.
        let after = bad.replace("noch", "mit 25 Stühlen");
        assert_eq!(left(source, bad, &after)[1].len(), 1);

        let link = || Issue::Span("https://example.com/offer".into());
        let bad = "Mehr unter example.com.";
        for (after, still) in [("offers", true), ("offer", false)] {
            let after = bad.replace("example.com", &format!("https://example.com/{after}"));
            assert_eq!(stays(link(), bad, &after), still, "{after}");
        }
        let name = || Issue::Span("{name}".into());
        let bad = "Hallo {name}, {nombre} ist da.";
        assert!(stays(name(), bad, "Hallo {name}, {names} ist da."));
        assert!(!stays(name(), bad, "Hallo {name}, {name} ist da."));
    }

    /// In a long text, the check of a part finds what the check of the
    /// whole text doesn't: there the number is in another part.
    #[test]
    fn the_same_number_in_another_part_solves_nothing() {
        let number = || Issue::Number("25".into());
        let bad = "Der Stuhl kostet 35 Euro.\nDie Lampe kostet\n25 Euro.\nDer Rahmen auch.";
        for after in [
            bad.replace("kostet\n25", "kostet 25"),
            bad.replace("Der Rahmen auch", "Der Rahmen auch, ja"),
            bad.replace("\n25 Euro.\nDer Rahmen auch", "\nDer Rahmen auch 25 Euro"),
            bad.replace("\n25 Euro", " 25 Euro") + "\nEs sind 25 Stück.",
        ] {
            assert!(stays(number(), bad, &after), "{after}");
        }
        assert!(!stays(number(), bad, &bad.replace("35", "25")));
        // What looks like a changed line is an added one, or was there.
        let bad = "Der Stuhl kostet 35 Euro.\nDie Lampe kostet 25 Euro.\n\
                   Die Lampe kostet 40 Euro.\nTom";
        for after in [
            bad.replace("\nDie Lampe kostet 40 Euro.", ""),
            bad.replace("35 Euro.", "35 Euro, ja.\nDer Tisch kostet 25 Euro."),
            bad.replace("Tom", "25 Stück"),
            bad.replace("Tom", "Hallo Tom, wir feiern am 25. Januar"),
            bad.replace("40 Euro.", "40 Euro, https://example.com/25"),
        ] {
            assert!(stays(number(), bad, &after), "{after}");
        }
        assert!(stays(number(), "35\nPreis", "Preis\n25"));

        // Two paragraphs lack it: it has to be put back twice.
        let (action, templates) = (to_german(), Templates::built_in());
        let scope = Scope::of(&action, &templates, Some("en"), Vec::new());
        let bad = "Der Stuhl kostet 35 Euro.\nDie Lampe kostet 35 Euro.\nEs sind 25 Stück.";
        let findings = ["The chair", "The lamp"].map(|near| Finding {
            issue: number(),
            near: Some(near.into()),
        });
        let left = |after: &str| remaining(&findings, SOURCE, [bad, after], &scope).len();
        assert_eq!(left(&bad.replacen("35", "25", 1)), 2);
        assert_eq!(left(&bad.replace("35", "25")), 0);
    }

    /// A word or a number alone in its line can only be told by its place.
    #[test]
    fn a_heading_or_a_cell_can_be_corrected() {
        let source = "Invoice\nPrice\n1,250\n25\n{name}";
        let bad = "Quittung\nPreis\n1.520\n35\n{nombre}";
        let good = "Rechnung\nPreis\n1.250\n25\n{name}";
        let [found, still] = left(source, bad, good);
        assert_eq!((found.len(), still), (4, Vec::new()), "{found:?}");
        let added = format!("1.250\n{}", bad.replace("Preis\n", ""));
        let [found, still] = left(source, bad, &added);
        assert_eq!(still, found);
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, end: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % end as u64) as usize
        }

        fn one_of<T: Copy>(&mut self, all: &[T]) -> T {
            all[self.below(all.len())]
        }
    }

    /// Whatever happens to the other lines, the warning about a wrong number
    /// stays; put right where it stands, it goes.
    #[test]
    fn only_the_right_number_in_its_line_solves_it() {
        const LINES: [(&str, &str); 8] = [
            ("Hello Anna,", "Hallo Anna,"),
            ("the chair costs 25 euros.", "der Stuhl kostet 25 Euro."),
            ("The table is in the shop.", "Der Tisch steht im Laden."),
            (
                "We need 340 screws for 18 shelves.",
                "Wir brauchen 340 Schrauben für 18 Regale.",
            ),
            (
                "The lamp costs 25 euros, too.",
                "Die Lampe kostet auch 25 Euro.",
            ),
            (
                "The invoice of 1,250 euros is open.",
                "Die Rechnung über 1.250 Euro ist offen.",
            ),
            ("Please call me on Monday.", "Bitte ruf mich am Montag an."),
            ("Best, Tom", "Gruß, Tom"),
        ];
        // The line, what is right in it, what it has, and its name.
        const WRONG: [(usize, &str, &str, &str); 5] = [
            (1, "25", "35", "25"),
            (3, "340", "430", "340"),
            (3, "18", "81", "18"),
            (4, "25", "52", "25"),
            (5, "1.250", "1.520", "1,250"),
        ];
        const ADDED: [&str; 9] = [
            "Guten Morgen!",
            "Bis bald",
            "Berlin, 24.12.2025",
            "Tel. 0171 2518340",
            "PS: Ruf an.",
            "Es sind 25 Stück.",
            "Das Regal kostet 340 Euro.",
            "18",
            "Rechnung Nr. 1.250",
        ];
        let action = to_german();
        let templates = Templates::built_in();
        let scope = Scope::of(&action, &templates, Some("en"), Vec::new());
        let source = LINES.map(|(line, _)| line).join("\n");
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        let mut seen = [0; 6];
        for round in 0..2_000 {
            let mut lines = LINES.map(|(_, line)| line.to_string()).to_vec();
            let target = random.one_of(&WRONG);
            let (at, right, wrong, name) = target;
            lines[at] = lines[at].replace(right, wrong);
            let damaged = lines[at].clone();
            let mut others = Vec::new();
            for other in &WRONG {
                if other.0 != at && random.below(3) == 0 {
                    lines[other.0] = lines[other.0].replace(other.1, other.2);
                    others.push(*other);
                }
            }
            // The model can have joined two lines, too.
            let joined = random.below(LINES.len() - 1);
            if random.below(3) == 0 && ![at, at.wrapping_sub(1)].contains(&joined) {
                let next = lines.remove(joined + 1);
                lines[joined] = format!("{} {next}", lines[joined]);
            }
            let before = lines.join("\n");
            let finding = |(at, _, _, name): (usize, &str, &str, &str)| Finding {
                issue: Issue::Number(name.into()),
                near: Some(checks::first_words(LINES[at].0)),
            };
            let of_others = others.iter().copied().map(finding);
            let findings: Vec<_> = [finding(target)].into_iter().chain(of_others).collect();
            let is_left = |after: &str| {
                let left = remaining(&findings, &source, [&before, after], &scope);
                left.contains(&findings[0])
            };

            let place = lines.iter().position(|line| *line == damaged).unwrap();
            let mut solved = lines.clone();
            solved[place] = solved[place].replace(wrong, right);
            let again = others.iter().any(|other| other.3 == name);
            if !again {
                assert!(!is_left(&solved.join("\n")), "{round}: {before}");
                // As many lines as in the source, but others, can't be told
                // from more wrong numbers.
                if solved.len() == LINES.len() {
                    solved.insert(random.below(solved.len()), "Guten Morgen!".into());
                    assert!(!is_left(&solved.join("\n")), "{round}: {before}");
                }
            }

            for _ in 0..1 + random.below(4) {
                let at = random.below(lines.len());
                let is_damaged = lines[at] == damaged;
                let what = random.below(seen.len());
                match what {
                    0 => lines.insert(at, random.one_of(&ADDED).into()),
                    1 => {
                        let line = lines.remove(at);
                        lines.insert(random.below(lines.len() + 1), line);
                    }
                    2 if !is_damaged => drop(lines.remove(at)),
                    3 if !is_damaged => lines[at].push_str(" ok"),
                    // Not with an added one: that would be writing the
                    // number into a line that was there.
                    4 if at > 0
                        && lines[at - 1..=at].iter().all(|line| {
                            *line != damaged && !ADDED.iter().any(|added| line.contains(added))
                        }) =>
                    {
                        let line = lines.remove(at);
                        lines[at - 1] = format!("{} {line}", lines[at - 1]);
                    }
                    5 if !is_damaged => {
                        for (_, right, wrong, _) in &others {
                            lines[at] = lines[at].replace(wrong, right);
                        }
                    }
                    _ => continue,
                }
                seen[what] += 1;
            }
            let after = lines.join("\n");
            assert!(is_left(&after), "{round}: {name}\n{before}\n\n{after}");
        }
        assert!(seen.iter().all(|count| *count > 150), "{seen:?}");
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
}
