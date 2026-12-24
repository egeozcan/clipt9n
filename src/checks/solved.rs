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

use std::cell::LazyCell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;

use super::{check, is_used, Finding, Issue, Scope};
use crate::actions::fold;
use crate::diff;
use crate::numbers::counting::{self, One};
use crate::spans::{self, Counted, Name};

/// Those of `findings`, which the text `before` has, that are still true of
/// the text `after`.
pub(crate) fn remaining(
    findings: &[Finding],
    source: &str,
    [before, after]: [&str; 2],
    scope: &Scope<'_>,
) -> Vec<Finding> {
    let now = check(source, after, scope).findings;
    let change = Change::between(before, after);
    let numbers = LazyCell::new(|| Numbers::of(source, [before, after], &change, scope));
    let names = LazyCell::new(|| Names::of(source, &change));
    let is_solved = |finding: &&Finding| {
        let same = |other: &&Finding| other.issue == finding.issue;
        let put_back = match &finding.issue {
            Issue::Marker(marker) => return !after.contains(marker),
            Issue::Number(number) => numbers.put_back(number),
            Issue::Span(name) => names.put_back(name),
            // Not as often as in the source: a pronoun can stand for it.
            Issue::Term { source, target } => {
                let [old, new] = change.touched().map(|lines| -> Vec<(usize, usize)> {
                    let has_it = |line: &&Line<'_>| has_term(line.text, [source, target], scope);
                    let lines = lines.into_iter().filter(has_it);
                    lines.map(|line| (line.at, 1)).collect()
                });
                change.gained(&old, &new)
            }
            _ => 0,
        };
        // Two paragraphs can lack the same number.
        let missing = findings.iter().filter(same).count();
        put_back >= missing && !now.iter().any(|other| same(&other))
    };
    let left = findings.iter().filter(|finding| !is_solved(finding));
    left.cloned().collect()
}

/// Whether `text` has what the glossary wants for `source`.
fn has_term(text: &str, [source, target]: [&str; 2], scope: &Scope<'_>) -> bool {
    let entries = scope.terms.iter().filter(|entry| entry.source == source);
    let mut targets = entries.map(|entry| entry.target.as_str()).chain([target]);
    let (folded, to) = (fold(text), scope.target.as_deref().unwrap_or_default());
    targets.any(|target| is_used(target, text, &folded, to))
}

// ===================================================================
// Numbers and names
// ===================================================================

/// The numbers of the source and of both versions.
struct Numbers<'a> {
    change: &'a Change<'a>,
    source: counting::Text,
    before: counting::Text,
    after: counting::Text,
    languages: [Option<&'a str>; 2],
}

/// Without those that say the same as another.
fn distinct<'a>(all: impl Iterator<Item = One<'a>>) -> Vec<One<'a>> {
    let mut distinct: Vec<One<'a>> = Vec::new();
    for one in all {
        if !distinct.iter().any(|known| known.is(one)) {
            distinct.push(one);
        }
    }
    distinct
}

impl<'a> Numbers<'a> {
    fn of(
        source: &str,
        [before, after]: [&str; 2],
        change: &'a Change<'a>,
        scope: &'a Scope<'_>,
    ) -> Self {
        let languages = [scope.source, scope.target.as_deref().or(scope.source)];
        let read = |text: &str, lines: &[Line<'_>]| {
            let masked = spans::mask(text);
            let lines = lines.iter().map(|line| &masked[line.place.clone()]);
            counting::Text::of(lines, languages)
        };
        Self {
            change,
            source: read(source, &Line::all(source)),
            before: read(before, &change.old),
            after: read(after, &change.new),
            languages,
        }
    }

    /// How often the change has put `number` back, or 0 in doubt: if the
    /// source has it more often than the lines that were there before, or
    /// if it stands beside the wrong one.
    fn put_back(&self, number: &str) -> usize {
        let alone = counting::Line::of(number, self.languages);
        let mut wanted = distinct(self.source.named(number));
        if wanted.is_empty() {
            wanted.extend(alone.all().next());
        }
        let [old, new] = [&self.before, &self.after].map(|text| text.lines_with(&wanted));
        let put_back = self.change.gained(&old, &new);
        let is_often_enough = |one: &One<'_>| {
            self.change.kept(&self.after.lines_with(&[*one])) >= self.source.times(*one)
        };
        let is_beside_the_wrong_one = |(at, times): &(usize, usize)| {
            let Origin::Changed(from) = self.change.origins[*at] else {
                return false;
            };
            let (old, new) = (self.before.line(from), self.after.line(*at));
            *times > old.times(&wanted) && !self.corrects(old, new)
        };
        let in_doubt = put_back == 0
            || !wanted.iter().all(is_often_enough)
            || new.iter().any(is_beside_the_wrong_one);
        if in_doubt {
            0
        } else {
            put_back
        }
    }

    /// Whether `new` has lost as many wrong numbers as it got right ones, or
    /// all that `old` had. "35 euros from 25 May" corrects nothing. Wrong is
    /// a number that the result has more often than the source.
    fn corrects(&self, old: &counting::Line, new: &counting::Line) -> bool {
        let is_wrong =
            |one: One<'_>, text: &counting::Text| text.times(one) > self.source.times(one);
        let (mut wrong, mut gone, mut back) = (0, 0, 0);
        for one in distinct(old.all()) {
            if is_wrong(one, &self.before) {
                let [had, has] = [old, new].map(|line| line.times(&[one]));
                wrong += had;
                if has == 0 || !is_wrong(one, &self.after) {
                    gone += had.saturating_sub(has);
                }
            }
        }
        for one in distinct(new.all()) {
            if self.source.times(one) > 0 {
                back += new.times(&[one]).saturating_sub(old.times(&[one]));
            }
        }
        gone >= wrong.min(back.max(1))
    }
}

/// Links, placeholders and all else that must come back as it is.
struct Names<'a> {
    change: &'a Change<'a>,
    source: Counted<'a>,
    before: Vec<Counted<'a>>,
    after: Vec<Counted<'a>>,
}

impl<'a> Names<'a> {
    fn of(source: &'a str, change: &'a Change<'a>) -> Self {
        let read = |lines: &[Line<'a>]| {
            let lines = lines.iter().map(|line| Counted::line(line.text));
            lines.collect()
        };
        Self {
            change,
            source: Counted::source(source),
            before: read(&change.old),
            after: read(&change.new),
        }
    }

    /// How often the change has put `name` back, or 0 if the source has it
    /// more often than the lines that were there before.
    fn put_back(&self, name: &str) -> usize {
        let Some(name) = Name::of(name) else {
            return 0;
        };
        let [old, new] = [&self.before, &self.after].map(|lines| -> Vec<(usize, usize)> {
            let lines = lines.iter().map(|line| line.times_kept(&name));
            lines.enumerate().collect()
        });
        if self.change.kept(&new) < self.source.times(&name) {
            return 0;
        }
        self.change.gained(&old, &new)
    }
}

// ===================================================================
// Two versions of a text
// ===================================================================

/// What a change did to the lines of a text.
struct Change<'a> {
    old: Vec<Line<'a>>,
    new: Vec<Line<'a>>,
    /// The old lines that the new version doesn't have.
    is_gone: Vec<bool>,
    /// Where each new line comes from.
    origins: Vec<Origin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// It was there, maybe in another place.
    Kept,
    /// It was made from this old line.
    Changed(usize),
    Added,
}

impl<'a> Change<'a> {
    fn between(before: &'a str, after: &'a str) -> Self {
        let (old, new) = (Line::all(before), Line::all(after));
        let gone = Line::missing(&old, &new);
        let fresh = Line::missing(&new, &old);
        let mut pairs = Vec::new();
        for old_line in gone.iter().map(|at| &old[*at]) {
            for new_line in fresh.iter().map(|at| &new[*at]) {
                let same_place = old.len() == new.len() && old_line.at == new_line.at;
                if let Some(shared) = old_line.became(new_line, same_place) {
                    let distance = old_line.at.abs_diff(new_line.at);
                    pairs.push((Reverse(shared), distance, old_line.at, new_line.at));
                }
            }
        }
        // The most similar ones belong together.
        pairs.sort_unstable();
        let mut is_gone = vec![false; old.len()];
        let mut origins = vec![Origin::Kept; new.len()];
        for at in gone {
            is_gone[at] = true;
        }
        for at in fresh {
            origins[at] = Origin::Added;
        }
        let mut is_taken = vec![false; old.len()];
        for (_, _, from, to) in pairs {
            if !is_taken[from] && origins[to] == Origin::Added {
                is_taken[from] = true;
                origins[to] = Origin::Changed(from);
            }
        }
        Self {
            old,
            new,
            is_gone,
            origins,
        }
    }

    /// The old lines that are gone, and what became of them.
    fn touched(&self) -> [Vec<&Line<'a>>; 2] {
        let is_changed = |line: &Line<'_>| matches!(self.origins[line.at], Origin::Changed(_));
        let old = self.old.iter().filter(|line| self.is_gone[line.at]);
        let new = self.new.iter().filter(|line| is_changed(line));
        [old.collect(), new.collect()]
    }

    /// How often something was put into lines that were there before. `old`
    /// and `new` say how often it is in which line. What a line had that is
    /// gone may only have moved.
    fn gained(&self, old: &[(usize, usize)], new: &[(usize, usize)]) -> usize {
        let is_changed = |at: usize| matches!(self.origins[at], Origin::Changed(_));
        let new = new.iter().filter(|(at, _)| is_changed(*at));
        let old = old.iter().filter(|(at, _)| self.is_gone[*at]);
        let new: usize = new.map(|(_, times)| times).sum();
        new.saturating_sub(old.map(|(_, times)| times).sum())
    }

    /// How often something is in the lines that aren't added.
    fn kept(&self, new: &[(usize, usize)]) -> usize {
        let new = new
            .iter()
            .filter(|(at, _)| self.origins[*at] != Origin::Added);
        new.map(|(_, times)| times).sum()
    }
}

struct Line<'a> {
    text: &'a str,
    at: usize,
    /// Where it is in its text.
    place: Range<usize>,
    /// Sorted, without the numbers.
    words: Vec<String>,
}

impl<'a> Line<'a> {
    fn all(text: &'a str) -> Vec<Self> {
        let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
        let line = |(at, line)| {
            let words = diff::words(line).filter(|word| !word.contains(char::is_numeric));
            let mut words: Vec<String> = words.map(str::to_lowercase).collect();
            words.sort_unstable();
            Self {
                text: line,
                at,
                place: super::place(line, text),
                words,
            }
        };
        lines.enumerate().map(line).collect()
    }

    /// Those of `lines` that `other` doesn't have, word for word.
    fn missing(lines: &[Self], other: &[Self]) -> Vec<usize> {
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
        let missing = lines.iter().filter(is_missing);
        missing.map(|line| line.at).collect()
    }

    /// How many words this line and `new` have in common, if `new` can be
    /// this line after a change: with most of its words, or one of two. A
    /// heading of one word or a number on its own has nothing else to be
    /// known by than its place.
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

#[cfg(test)]
mod tests {
    use super::super::first_words;
    use super::*;
    use crate::glossary::GlossaryEntry;
    use crate::llm::templates::Templates;
    use crate::translator::Action;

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
        let found = check(source, before, &scope).findings;
        let left = remaining(&found, source, [before, after], &scope);
        [found, left].map(|findings| findings.into_iter().map(|f| f.issue).collect())
    }

    /// Whether the warning about `issue` in `before`, which no check of the
    /// whole text finds, is still there in `after`.
    fn stays(issue: Issue, before: &str, after: &str) -> bool {
        stays_in(SOURCE, issue, before, after)
    }

    fn stays_in(source: &str, issue: Issue, before: &str, after: &str) -> bool {
        let (action, templates) = (to_german(), Templates::built_in());
        let scope = Scope::of(&action, &templates, Some("en"), Vec::new());
        let findings = [Finding { issue, near: None }];
        !remaining(&findings, source, [before, after], &scope).is_empty()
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

    /// One finding stands for all of them.
    #[test]
    fn a_number_or_a_link_has_to_be_back_as_often_as_before() {
        let source = "A seat costs 25 euros, a table also costs 25 euros.";
        let bad = "Ein Sitz kostet 35 Euro, ein Tisch kostet auch 35 Euro.";
        let lines = |text: &str| text.replace(", ", ".\n\n");
        let more = |text: &str| format!("Hallo!\n{text}");
        for (source, bad) in [
            (source.to_string(), bad.to_string()),
            (lines(source), lines(bad)),
        ] {
            for right in [
                bad.replacen("35", "25", 1),
                bad.replacen("auch 35", "auch 25", 1),
            ] {
                for after in [
                    &right,
                    &more(&right),
                    &format!("{right}\nEs sind 25 Stück."),
                ] {
                    let [found, still] = left(&source, &bad, after);
                    assert_eq!(found[0], Issue::Number("25".into()));
                    assert_eq!(still, found, "{after}");
                }
            }
            let right = bad.replace("35", "25");
            for after in [&right, &more(&right)] {
                assert_eq!(left(&source, &bad, after)[1], [], "{after}");
            }
        }

        for name in [
            "https://a.example/x",
            "`cargo.toml`",
            "anna@a.example",
            "@anna_b",
        ] {
            let source = format!("Look at {name} first, then at {name} again.");
            let bad = "Schau erst bei X nach, dann noch einmal bei X.";
            let once = bad.replacen('X', name, 1);
            let [found, still] = left(&source, bad, &once);
            assert_eq!(found, [Issue::Span(name.into())]);
            assert_eq!(still, found, "{once}");
            assert_eq!(left(&source, bad, &bad.replace('X', name))[1], []);
        }

        // A pronoun can stand for a term.
        let source = "The invoice is here. Please pay the invoice.";
        let bad = "Die Quittung ist da. Bitte bezahle sie.";
        let after = bad.replace("Quittung", "Rechnung");
        assert_eq!(left(source, bad, bad)[0].len(), 1);
        assert_eq!(left(source, bad, &after)[1], []);
    }

    #[test]
    fn a_number_beside_the_wrong_one_solves_nothing() {
        let source = "The chair costs 25 euros and is 80 cm high.\nThe table costs 35 euros.";
        for (bad, after, is_solved) in [
            // "35" is in the source, but only once.
            ("kostet 35 Euro", "kostet 35 Euro ab 25. Mai", false),
            ("kostet 45 Euro", "kostet 45 Euro ab 25. Mai", false),
            ("kostet 45 Euro", "kostet 45 (25) Euro", false),
            ("kostet 45 Euro", "kostet 25 Euro ab 25. Mai", true),
            ("kostet 45 Euro", "kostet ab 25. Mai 25 Euro", true),
            ("kostet 35 Euro", "kostet 25 Euro", true),
            ("kostet 45 Euro", "kostet 25 Euro", true),
            // It was only missing.
            ("kostet Euro", "kostet 25 Euro", true),
            ("kostet viel", "kostet ab 25. Mai viel", true),
            // Another number of the source is there more often than before.
            ("kostet 45 Euro", "kostet 25 statt 45 Euro", false),
            ("kostet 45 Euro", "kostet 25 statt 80 Euro", true),
        ] {
            let text = |price: &str| {
                format!("Der Stuhl {price} und ist 80 cm hoch.\nDer Tisch kostet 35 Euro.")
            };
            let still = stays_in(source, Issue::Number("25".into()), &text(bad), &text(after));
            assert_eq!(still, !is_solved, "{bad}: {after}");
        }
        let still = |source: &str, bad: &str, after: &str| {
            stays_in(source, Issue::Number("25".into()), bad, after)
        };
        // The model wrote the 25 that is still wrong somewhere else.
        let source = "A seat costs 25 euros, a table costs 25 euros.\nThere are many.";
        let bad = "Ein Sitz kostet 35 Euro, ein Tisch kostet 35 Euro.\nEs gibt 25.";
        assert!(still(source, bad, &bad.replacen("35", "25", 1)));
        assert!(!still(source, bad, &bad.replace("35", "25")));
        // The 35 is right where it stays.
        let source = "A seat costs 25 euros, a table costs 35 euros.";
        let bad = "Ein Sitz kostet 35 Euro, ein Tisch kostet 35 Euro.";
        assert!(!still(source, bad, &bad.replacen("35", "25", 1)));
        // In an address it is no number.
        let bad = "Ein Sitz kostet viel, ein Tisch kostet 35 Euro.";
        let after = bad.replace("viel", "viel (https://a.example/25)");
        assert!(still(source, bad, &after));

        // Two wrong ones in a line, one of them corrected, and the other
        // written beside what is still wrong.
        let source = "We need 340 screws for 18 shelves.";
        let bad = "Wir brauchen 430 Schrauben für 81 Regale.";
        for (after, expected) in [
            ("Wir brauchen 340 Schrauben für 81 Regale.", 1),
            ("Wir brauchen 340 Schrauben für 81 (18) Regale.", 2),
            ("Wir brauchen 340 Schrauben für 18 Regale.", 0),
        ] {
            let [found, still] = left(source, bad, after);
            assert_eq!((found.len(), still.len()), (2, expected), "{after}");
        }
    }

    /// The whole number, with its sign, separators, range and scale.
    #[test]
    fn a_part_of_another_number_solves_nothing() {
        let text = |number: &str| format!("Es sind {number} Euro.");
        for (right, wrong, still_wrong, also_right) in [
            ("25", "35", "25.000", "25,00"),
            ("25", "35", "-25", "25"),
            ("25", "35", "25-30", "25,0"),
            ("25", "35", "25 Mio.", "25"),
            ("25-30", "35-40", "25", "25 bis 30"),
            ("-25", "-35", "25", "−25"),
            ("25 million", "35 Mio.", "25", "25 Mio."),
            ("25,000", "35.000", "25", "25.000"),
        ] {
            let source = format!("It is {right} euros.");
            let bad = text(wrong);
            assert!(
                !left(&source, &bad, &text(still_wrong))[1].is_empty(),
                "{still_wrong}"
            );
            let [found, still] = left(&source, &bad, &text(also_right));
            assert!(!found.is_empty(), "{right}");
            assert_eq!(still, [], "{also_right}");
        }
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

    /// The same number two or three times in the source, and all of them
    /// wrong: only when every one is right does the warning go.
    #[test]
    fn every_wrong_number_has_to_be_corrected() {
        const LINES: [(&str, &str); 6] = [
            (
                "A seat costs # euros, a table also costs # euros.",
                "Ein Sitz kostet # Euro, ein Tisch kostet auch # Euro.",
            ),
            ("The lamp costs # euros.", "Die Lampe kostet # Euro."),
            (
                "It takes # days to deliver it.",
                "Die Lieferung dauert # Tage.",
            ),
            ("The table is in the shop.", "Der Tisch steht im Laden."),
            ("We need 340 screws.", "Wir brauchen 340 Schrauben."),
            ("Best, Tom", "Gruß, Tom"),
        ];
        const WRONG: [&str; 6] = ["35", "52", "255", "2,5", "340", "18"];
        let action = to_german();
        let templates = Templates::built_in();
        let scope = Scope::of(&action, &templates, Some("en"), Vec::new());
        let mut random = Random(0x2545_f491_4f6c_dd1d);
        let mut seen = [0; 6];
        let mut solved = 0;
        for round in 0..4_000 {
            let first = random.below(2);
            let mut lines = LINES[first..].to_vec();
            if first == 1 || random.below(3) > 0 {
                lines.remove(1 + random.below(2));
            }
            for i in (1..lines.len()).rev() {
                lines.swap(i, random.below(i + 1));
            }
            let end = ["\n", "\n\n"][random.below(2)];
            let source: Vec<_> = lines.iter().map(|(line, _)| *line).collect();
            let source = source.join(end).replace('#', "25");
            let slots = source.matches("25").count();
            if slots < 2 {
                continue;
            }
            // Now and then the model writes the same wrong number each time.
            let same = random.one_of(&WRONG);
            let wrong: Vec<&str> = (0..slots)
                .map(|_| {
                    if round % 2 == 0 {
                        same
                    } else {
                        random.one_of(&WRONG)
                    }
                })
                .collect();
            let corrected: Vec<bool> = (0..slots).map(|_| random.below(2) == 0).collect();
            let write = |is_right: &[bool]| {
                let mut slot = 0;
                let line = |(_, line): &(&str, &str)| {
                    let mut out = String::new();
                    for piece in line.split_inclusive('#') {
                        out.push_str(piece.trim_end_matches('#'));
                        if piece.ends_with('#') {
                            out.push_str(if is_right[slot] { "25" } else { wrong[slot] });
                            slot += 1;
                        }
                    }
                    out
                };
                lines.iter().map(line).collect::<Vec<_>>()
            };
            let before = write(&vec![false; slots]).join(end);
            let findings = [Finding {
                issue: Issue::Number("25".into()),
                near: None,
            }];
            let is_left =
                |after: &str| !remaining(&findings, &source, [&before, after], &scope).is_empty();

            let mut after = write(&corrected);
            let all = corrected.iter().all(|right| *right);
            if all {
                assert!(!is_left(&after.join(end)), "{round}: {before}");
                solved += 1;
                continue;
            }
            for _ in 0..random.below(4) {
                let at = random.below(after.len());
                let what = random.below(seen.len());
                let has_slot = wrong.iter().any(|wrong| after[at].contains(wrong));
                match what {
                    0 => after.insert(at, "Es sind 25 Stück.".into()),
                    1 => after.insert(at, "Hallo!".into()),
                    2 => {
                        let line = after.remove(at);
                        after.insert(random.below(after.len() + 1), line);
                    }
                    3 if has_slot => after[at] = after[at].replace('.', " ab 25. Mai."),
                    4 if has_slot => after[at] = after[at].replace('.', " (25.000)."),
                    5 => after[at] = after[at].replace('.', ", ja."),
                    _ => continue,
                }
                seen[what] += 1;
            }
            let after = after.join(end);
            assert!(is_left(&after), "{round}:\n{before}\n\n{after}");
        }
        assert!(solved > 300, "{solved}");
        assert!(seen.iter().all(|count| *count > 100), "{seen:?}");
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
                near: Some(first_words(LINES[at].0)),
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
}
