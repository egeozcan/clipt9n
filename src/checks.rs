//! Compares a result with its source and names what looks damaged.
//!
//! Everything here is a comparison of lengths, lines, numbers and words.
//! It can't judge a translation, and it runs without a model. The limits
//! are those that kept false alarms rare on published translations.

use std::collections::HashSet;
use std::ops::Range;

use crate::actions::fold;
use crate::glossary::{iso3_to_iso2, GlossaryEntry};
use crate::llm::templates::{TemplateKind, Templates};
use crate::numbers;
use crate::scan::{digit, is_cjk, is_word, line_ranges};
use crate::spans::{self, Often};
use crate::translator::Action;

pub(crate) mod solved;

/// How much of a result can be compared with its source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Translate,
    Grammar,
    Rewrite,
    /// The user's own template may ask for a summary or converted units.
    OwnTemplate,
    /// So may an own instruction; nothing has to survive it.
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    /// Fewer paragraphs or lines than the source.
    Missing,
    /// A paragraph is far too short, or stops in the middle of a sentence.
    Short,
    /// The whole reply is far too long.
    Long,
    NotTranslated,
    Refusal,
    /// As written in the source.
    Number(String),
    /// As written in the source: `{name}`, a link, inline code.
    Span(String),
    CodeBlock,
    Term {
        source: String,
        target: String,
    },
    /// A piece of the model's own chat format.
    Marker(String),
    /// A part that couldn't be processed is still the original text.
    LeftInSource,
    /// The provider's reason for ending the reply isn't known, so it can
    /// be incomplete.
    UnknownEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub issue: Issue,
    /// The first words of the paragraph of the source it belongs to.
    pub near: Option<String>,
}

/// Worth one more request, but nothing the user is told. Never a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskAgain {
    /// Lines were joined: how many there should be.
    KeepLines(usize),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    pub findings: Vec<Finding>,
    pub again: Option<AskAgain>,
}

/// What a result is compared for.
#[derive(Debug, Clone)]
pub struct Scope<'a> {
    pub level: Level,
    /// Two-letter code of the source's language, if it was recognized.
    pub source: Option<&'a str>,
    /// The language to translate into, in lower case; nothing for the other
    /// actions.
    pub target: Option<String>,
    /// The glossary entries the model was told to use.
    pub terms: Vec<&'a GlossaryEntry>,
}

impl<'a> Scope<'a> {
    /// `source`: two-letter code of the source's language.
    pub fn of(
        action: &'a Action,
        templates: &Templates,
        source: Option<&'a str>,
        terms: Vec<&'a GlossaryEntry>,
    ) -> Self {
        let (kind, level, target) = match action {
            Action::Translate { code, .. } => (
                TemplateKind::Translate,
                Level::Translate,
                // An own action may have none, or "en-GB".
                code.split(['-', '_']).next().filter(|c| !c.is_empty()),
            ),
            Action::FixGrammar => (TemplateKind::FixGrammar, Level::Grammar, None),
            Action::Rewrite => (TemplateKind::Rewrite, Level::Rewrite, None),
            Action::Custom { .. } => (TemplateKind::Custom, Level::Custom, None),
        };
        let own = level != Level::Custom && !templates.is_built_in(kind);
        Self {
            level: if own { Level::OwnTemplate } else { level },
            source,
            target: target.map(str::to_lowercase),
            terms,
        }
    }
}

/// Compare `output` with the `source` it was made from.
pub fn check(source: &str, output: &str, scope: &Scope<'_>) -> Checked {
    let mut checked = Checked::default();
    if scope.level == Level::Custom {
        checked.markers(source, output);
        return checked;
    }
    let units = Units::of(source, output);
    if scope.level == Level::OwnTemplate {
        checked.spans(source, output, &units, scope);
        checked.markers(source, output);
        return checked;
    }
    let translate = scope.level == Level::Translate;
    // The language the reply should have.
    let target = scope.target.as_deref();
    let language = if translate { target } else { scope.source };
    let masked = spans::mask(source);

    let mut shifted = false;
    if scope.level != Level::Rewrite {
        shifted = checked.lines(source, &units);
        if is_too_long(source, output) {
            checked.add(Issue::Long, None);
        }
    }
    if let (true, Some(from), Some(to)) = (translate, scope.source, target) {
        if from != to {
            checked.not_translated(&masked, &units, from);
        }
    }
    if is_refusal(source, output, language, translate) {
        checked.add(Issue::Refusal, None);
    }
    let pairs = !shifted && units.source.len() == units.output.len();
    let languages = [scope.source, language];
    checked.numbers(&masked, output, &units, pairs, scope.level, languages);
    checked.spans(source, output, &units, scope);
    if let (true, Some(to)) = (translate, target) {
        checked.terms(&masked, output, &units, &scope.terms, to);
    }
    checked.markers(source, output);
    checked
}

impl Checked {
    fn add(&mut self, issue: Issue, near: Option<String>) {
        let finding = Finding { issue, near };
        if !self.findings.contains(&finding) {
            self.findings.push(finding);
        }
    }

    /// Lost lines and short paragraphs. True if the lines have shifted: as
    /// many as in the source, but not the same ones.
    fn lines(&mut self, source: &str, units: &Units<'_>) -> bool {
        let (a, b) = (&units.source, &units.output);
        let keep = Some(AskAgain::KeepLines(a.len()));
        if b.len() < a.len() {
            let fewer_lines = || lines(units.output_text).len() < lines(units.source_text).len();
            if units.wrapped {
                if fewer_lines() {
                    self.add(Issue::Missing, None);
                }
            } else if mixes_line_ends(source) && only_joined(a, b) {
                self.again = keep;
            } else {
                self.add(Issue::Missing, None);
            }
        }
        if a.len() != b.len() {
            return false;
        }
        let short = short_units(a, b);
        for i in short.units {
            self.add(Issue::Short, Some(first_words(a[i])));
        }
        if short.shifted {
            if mixes_line_ends(source) && !units.wrapped {
                self.again = keep;
            } else {
                self.add(Issue::Missing, None);
            }
        }
        short.shifted
    }

    fn not_translated(&mut self, masked: &str, units: &Units<'_>, from: &str) {
        let source = CopiedWords::of(masked);
        // A line alone doesn't show that it is in a code block.
        let output = spans::mask(units.output_text);
        for (i, unit) in units.output.iter().enumerate() {
            if source.make_up(&output[place(unit, units.output_text)], from) {
                // Copied text begins like its source.
                let paragraph = if units.source.len() == units.output.len() {
                    units.source[i]
                } else {
                    unit
                };
                self.add(Issue::NotTranslated, Some(first_words(paragraph)));
            }
        }
    }

    fn numbers(
        &mut self,
        masked: &str,
        output: &str,
        units: &Units<'_>,
        pairs: bool,
        level: Level,
        languages: [Option<&str>; 2],
    ) {
        let rewrite = level == Level::Rewrite;
        // More of them tell no more.
        let missing = |a: &str, b: &str| {
            let missing = numbers::missing(a, b, languages, rewrite);
            missing.into_iter().take(50)
        };
        if pairs {
            for (i, output) in units.output.iter().enumerate() {
                for number in missing(&masked[units.range(i)], output) {
                    self.add(Issue::Number(number), Some(first_words(units.source[i])));
                }
            }
            return;
        }
        for number in missing(masked, output) {
            let paragraph = (0..units.source.len())
                .find(|i| numbers::mentions(&masked[units.range(*i)], &number));
            let near = paragraph.map(|i| first_words(units.source[i]));
            self.add(Issue::Number(number), near);
        }
    }

    fn spans(&mut self, source: &str, output: &str, units: &Units<'_>, scope: &Scope<'_>) {
        // Merged sentences need a placeholder only once.
        let often = match scope.level {
            Level::Rewrite => Often::Once,
            _ => Often::AsBefore,
        };
        for lost in spans::lost(source, output, often) {
            // `teh` was corrected.
            let corrects = matches!(scope.level, Level::Grammar | Level::Rewrite);
            if corrects && lost.is_quoted_word() {
                continue;
            }
            let near = units.at(lost.at).map(first_words);
            self.add(Issue::Span(lost.text), near);
        }
        // Only a translation has no reason to change the code.
        let changed = || scope.level == Level::Translate && spans::changed_code(source, output);
        if spans::lost_fence(source, output) || changed() {
            self.add(Issue::CodeBlock, None);
        }
    }

    fn terms(
        &mut self,
        masked: &str,
        output: &str,
        units: &Units<'_>,
        terms: &[&GlossaryEntry],
        to: &str,
    ) {
        for (source, target) in unused_terms(masked, output, terms, to) {
            let paragraph =
                (0..units.source.len()).find(|i| has_term(&masked[units.range(*i)], source));
            let near = paragraph.map(|i| first_words(units.source[i]));
            let (source, target) = (source.to_string(), target.to_string());
            self.add(Issue::Term { source, target }, near);
        }
    }

    fn markers(&mut self, source: &str, output: &str) {
        for marker in markers(output) {
            // `<s>old</s>` is struck through.
            let html = marker == "</s>" && output.contains("<s>");
            if !source.contains(marker) && !html {
                self.add(Issue::Marker(marker.to_string()), None);
            }
        }
    }
}

/// The first words of a paragraph, at most 40 characters of them.
pub(crate) fn first_words(text: &str) -> String {
    const MAX: usize = 40;
    // Every word has at least one letter and a space.
    let words = text.split_whitespace().take(MAX);
    let line = words.collect::<Vec<_>>().join(" ");
    if line.chars().count() <= MAX {
        return line;
    }
    let mut start: String = line.chars().take(MAX).collect();
    if let Some(space) = start
        .rfind(' ')
        .filter(|_| !line[start.len()..].starts_with(' '))
    {
        start.truncate(space);
    }
    // "Nr.…" looks like four dots.
    start.truncate(start.trim_end_matches(['.', '…']).len());
    start.push('…');
    start
}

// ===================================================================
// Paragraphs and lines
// ===================================================================

/// The paragraphs of a text and of its result. In text from Word, a chat
/// or a web page every line is one; in text wrapped at a fixed width a
/// blank line separates them.
struct Units<'a> {
    source_text: &'a str,
    output_text: &'a str,
    source: Vec<&'a str>,
    output: Vec<&'a str>,
    wrapped: bool,
}

impl<'a> Units<'a> {
    fn of(source: &'a str, output: &'a str) -> Self {
        let wrapped = is_hard_wrapped(source);
        let units = if wrapped { paragraphs } else { lines };
        Self {
            source_text: source,
            output_text: output,
            source: units(source),
            output: units(output),
            wrapped,
        }
    }

    /// Where the source's unit `i` is in the source.
    fn range(&self, i: usize) -> Range<usize> {
        place(self.source[i], self.source_text)
    }

    /// The source's unit around this place.
    fn at(&self, place: usize) -> Option<&'a str> {
        let i = (0..self.source.len()).find(|i| self.range(*i).contains(&place))?;
        Some(self.source[i])
    }
}

/// Where `unit`, a piece of `text`, is in it.
fn place(unit: &str, text: &str) -> Range<usize> {
    let start = unit.as_ptr() as usize - text.as_ptr() as usize;
    start..start + unit.len()
}

/// The units of `text` as the checks count them if it came from `source`.
pub(crate) fn units_like<'a>(source: &str, text: &'a str) -> Vec<&'a str> {
    if is_hard_wrapped(source) {
        paragraphs(text)
    } else {
        lines(text)
    }
}

/// A line of emoji or dashes has nothing to translate.
fn has_content(text: &str) -> bool {
    text.contains(char::is_alphanumeric)
}

fn lines(text: &str) -> Vec<&str> {
    let lines = line_ranges(text).into_iter().map(|line| text[line].trim());
    lines.filter(|line| has_content(line)).collect()
}

fn paragraphs(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut open: Option<Range<usize>> = None;
    for line in line_ranges(text) {
        if text[line.clone()].trim().is_empty() {
            found.extend(open.take());
        } else {
            let start = open.map_or(line.start, |open| open.start);
            open = Some(start..line.end);
        }
    }
    found.extend(open);
    let found = found.into_iter().map(|range| text[range].trim());
    found.filter(|text| has_content(text)).collect()
}

/// Columns of a fixed-width font.
fn width(text: &str) -> usize {
    let wide =
        |c: char| is_cjk(c) || matches!(c, '\u{3000}'..='\u{30ff}' | '\u{ff00}'..='\u{ffef}');
    text.chars().map(|c| if wide(c) { 2 } else { 1 }).sum()
}

const AFTER_SENTENCE: &str = "\"”“»«›‹'’)]」』*_";

/// The same with the low German mark and the full-width brackets.
const CLOSING: &str = "\"”“»«›‹„'’)]」』*_）】";

/// Whether the text ends with one of the marks, not counting quotes and
/// brackets behind it.
fn ends_with(text: &str, marks: &str, closing: &str) -> bool {
    let text = text.trim_end_matches(|c: char| c.is_whitespace() || closing.contains(c));
    text.ends_with(|c| marks.contains(c))
}

/// Line ends that only keep the lines short, as in email and PDF: lines of
/// similar width, broken where the next word had no room.
pub(crate) fn is_hard_wrapped(text: &str) -> bool {
    let widest = lines(text).into_iter().map(width).max().unwrap_or(0);
    if !(30..=120).contains(&widest) {
        return false;
    }
    let (mut breaks, mut full, mut sentences) = (0, 0, 0);
    for paragraph in paragraphs(text) {
        let lines = lines(paragraph);
        for pair in lines.windows(2) {
            let word = pair[1].split(' ').next().unwrap_or_default();
            // Without spaces a line can break after any character.
            let next = if word.chars().count() < 30 {
                width(word)
            } else {
                2
            };
            breaks += 1;
            full += usize::from(10 * (width(pair[0]) + 1 + next) > 8 * widest);
            let ended = ends_with(pair[0], ".!?…:;。！？：；", AFTER_SENTENCE);
            sentences += usize::from(ended);
        }
    }
    breaks >= 2 && 10 * full >= 7 * breaks && 10 * sentences < 6 * breaks
}

/// Blank lines between some lines and single line ends between others.
/// Models often write such neighbours as one paragraph.
fn mixes_line_ends(text: &str) -> bool {
    let text = text.trim();
    let blank: Vec<bool> = line_ranges(text)
        .into_iter()
        .map(|line| text[line].trim().is_empty())
        .collect();
    blank.contains(&true) && blank.windows(2).any(|pair| pair == [false, false])
}

/// `-`, `•`, `1.`, `#`, `|` at the start of a line.
fn has_list_marker(line: &str) -> bool {
    let after = |rest: &str| rest.starts_with(char::is_whitespace);
    let digits = line.trim_start_matches(char::is_numeric);
    line.starts_with('|')
        || line
            .strip_prefix(['-', '*', '+', '•', '–', '—'])
            .is_some_and(after)
        || line.starts_with('#') && after(line.trim_start_matches('#'))
        || digits.len() < line.len() && digits.strip_prefix(['.', ')']).is_some_and(after)
}

/// The length of a text in Latin letters, so that a translation has about
/// the size of its source.
pub(crate) fn size(text: &str) -> f64 {
    text.chars()
        .map(|c| match c {
            '\u{0590}'..='\u{077f}' => 1.35,
            '\u{0e00}'..='\u{0eff}' => 1.25,
            '\u{3000}'..='\u{30ff}' => 2.0,
            '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' => 3.5,
            '\u{ac00}'..='\u{d7af}' => 2.5,
            _ => 1.0,
        })
        .sum()
}

/// The usual ratio of a result to its source.
const USUAL_RATIO: f64 = 1.1;

/// The median, or the usual ratio if there are too few.
fn typical(mut ratios: Vec<f64>) -> f64 {
    if ratios.len() < 3 {
        return USUAL_RATIO;
    }
    ratios.sort_by(f64::total_cmp);
    let middle = ratios.len() / 2;
    if ratios.len() % 2 == 1 {
        ratios[middle]
    } else {
        (ratios[middle - 1] + ratios[middle]) / 2.0
    }
}

/// Whether the result's lines can be the source's, with two to four
/// neighbours written as one: no list marker is gone, and in the best
/// alignment by length every line got its share.
fn only_joined(source: &[&str], output: &[&str]) -> bool {
    const MOST: usize = 4;
    let marked = |lines: &[&str]| lines.iter().filter(|line| has_list_marker(line)).count();
    let (n, m) = (source.len(), output.len());
    if m == 0 || n > MOST * m || marked(output) < marked(source) {
        return false;
    }
    let a: Vec<f64> = source.iter().map(|line| size(line)).collect();
    let b: Vec<f64> = output.iter().map(|line| size(line)).collect();
    let overall = b.iter().sum::<f64>() / a.iter().sum::<f64>();

    // cost[i]: the first i source lines went into the output lines so far.
    let mut cost = vec![f64::INFINITY; n + 1];
    cost[0] = 0.0;
    // How many source lines the last output line took.
    let mut taken = vec![0u8; (n + 1) * m];
    for (j, line) in b.iter().enumerate() {
        let mut next = vec![f64::INFINITY; n + 1];
        for i in j + 1..=n {
            for group in 1..=MOST.min(i - j) {
                let before = cost[i - group];
                if before.is_infinite() {
                    continue;
                }
                let lines: f64 = a[i - group..i].iter().sum();
                let total = before + (line - overall * lines).abs();
                if total < next[i] {
                    next[i] = total;
                    taken[i * m + j] = group as u8;
                }
            }
        }
        cost = next;
    }
    if cost[n].is_infinite() {
        return false;
    }
    let mut groups = Vec::with_capacity(m);
    let mut i = n;
    for (j, line) in b.iter().enumerate().rev() {
        let group = usize::from(taken[i * m + j]);
        groups.push((a[i - group..i].iter().sum::<f64>(), *line, group));
        i -= group;
    }
    let long = groups.iter().filter(|(lines, ..)| *lines >= 80.0);
    let typical = typical(long.map(|(lines, line, _)| line / lines).collect());
    groups.iter().all(|(lines, line, group)| {
        let least = if *group > 1 && *lines >= 200.0 {
            0.75
        } else {
            0.65
        };
        (*group == 1 && *lines < 80.0) || line / lines >= least * typical
    })
}

struct Short {
    units: Vec<usize>,
    /// What a unit lacks stands in one next to it: a line was split and
    /// others were joined.
    shifted: bool,
}

/// Units of the source whose counterpart lost its end.
fn short_units(source: &[&str], output: &[&str]) -> Short {
    const NEAR: usize = 3;
    let a: Vec<f64> = source.iter().map(|unit| size(unit)).collect();
    let b: Vec<f64> = output.iter().map(|unit| size(unit)).collect();
    let ratio: Vec<f64> = a.iter().zip(&b).map(|(a, b)| b / a).collect();
    let long = a.iter().zip(&ratio).filter(|(size, _)| **size >= 80.0);
    let typical = typical(long.map(|(_, ratio)| *ratio).collect());
    let mut short = Short {
        units: Vec::new(),
        shifted: false,
    };
    for i in 0..a.len() {
        let half = a[i] >= 200.0 && ratio[i] < 0.65 * typical;
        let cut =
            a[i] >= 80.0 && ratio[i] < 0.95 * typical && stops_mid_sentence(source[i], output[i]);
        if !half && !cut {
            continue;
        }
        let lacks = typical * a[i] - b[i];
        let near = i.saturating_sub(NEAR)..(i + NEAR + 1).min(a.len());
        let beside = near
            .filter(|j| *j != i)
            .any(|j| ratio[j] >= 1.5 * typical && b[j] - typical * a[j] >= 0.5 * lacks);
        if beside {
            short.shifted = true;
        } else {
            short.units.push(i);
        }
    }
    short
}

/// The source ends its sentence, the result with a letter or a comma.
fn stops_mid_sentence(source: &str, output: &str) -> bool {
    // These languages end a sentence without a mark.
    let unmarked = |c: char| matches!(c, '\u{0e00}'..='\u{0eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}');
    let open = |c: char| (c.is_alphanumeric() && !is_mark(c)) || ",，、".contains(c);
    // The last word of an address.
    let dotted = output
        .split_whitespace()
        .next_back()
        .is_some_and(|word| word.contains('.'));
    ends_with(source, ".!?…。！？", CLOSING)
        && output.ends_with(open)
        && !output.contains(unmarked)
        && !dotted
}

/// Vowel signs and other marks on a letter, which `char::is_alphanumeric`
/// counts as letters. The blocks of the Indic scripts have one layout.
fn is_mark(c: char) -> bool {
    match u32::from(c) {
        0x0300..=0x036f | 0x0591..=0x05c7 | 0x064b..=0x065f | 0x0670 | 0x06d6..=0x06ed => true,
        c @ 0x0900..=0x0d7f => matches!(
            c & 0x7f,
            0..=0x03 | 0x3a..=0x3c | 0x3e..=0x4f | 0x51..=0x57 | 0x62 | 0x63
        ),
        _ => false,
    }
}

/// An explanation, or alternatives, instead of or after the text.
fn is_too_long(source: &str, output: &str) -> bool {
    let (source, output) = (size(source), size(output));
    output > 2.5 * source && output - source >= 100.0
}

// ===================================================================
// Not translated
// ===================================================================

/// The words of a source, to recognize a paragraph that is made of them.
struct CopiedWords {
    /// Every six words in a row.
    runs: HashSet<[String; RUN]>,
    /// The text without spaces, for Chinese, Japanese and Korean.
    letters: String,
}

const RUN: usize = 6;

impl CopiedWords {
    fn of(masked: &str) -> Self {
        let text = without_mentions(masked);
        let words: Vec<String> = words(&text).into_iter().map(str::to_lowercase).collect();
        Self {
            runs: words.windows(RUN).map(run).collect(),
            letters: text.split_whitespace().collect(),
        }
    }

    /// Whether most of `unit` was copied. Names and terms may stay as they
    /// are, so it takes a few words that are neither.
    fn make_up(&self, unit: &str, from: &str) -> bool {
        let text = without_mentions(unit);
        let cjk = text.chars().filter(|c| is_cjk(*c)).count();
        let letters = text.chars().filter(|c| c.is_alphabetic()).count();
        if cjk >= 20 && 2 * cjk > letters {
            let letters: Vec<char> = text.split_whitespace().flat_map(str::chars).collect();
            let pieces = letters.chunks_exact(8).map(|piece| piece.iter().collect());
            let pieces: Vec<String> = pieces.collect();
            let copied = pieces.iter().filter(|p| self.letters.contains(*p)).count();
            return 10 * copied >= 6 * pieces.len();
        }
        let words = words(&text);
        let plain = |word: &&&str| !word.starts_with(char::is_uppercase);
        if words.len() < 8 || words.iter().filter(plain).count() < 6 {
            return false;
        }
        let lower: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
        let mut copied = vec![false; lower.len()];
        for (i, words) in lower.windows(RUN).enumerate() {
            if self.runs.contains(&run(words)) {
                copied[i..i + RUN].fill(true);
            }
        }
        let copied = copied.iter().filter(|copied| **copied).count();
        10 * copied >= 6 * words.len() && !is_surely_not(&text, from)
    }
}

fn run(words: &[String]) -> [String; RUN] {
    std::array::from_fn(|i| words[i].clone())
}

/// Letters, with apostrophes inside: `l'eau`, `don’t`.
fn words(text: &str) -> Vec<&str> {
    let letters = |c: char| c.is_alphanumeric() && digit(c).is_none();
    let mut words = Vec::new();
    let mut start = None;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next_is_letter = chars.peek().is_some_and(|(_, next)| letters(*next));
        if letters(c) {
            start.get_or_insert(i);
        } else if !(matches!(c, '\'' | '’') && next_is_letter && start.is_some()) {
            words.extend(start.take().map(|start| &text[start..i]));
        }
    }
    words.extend(start.map(|start| &text[start..]));
    words
}

/// The text without `#hashtags` and `@names`.
fn without_mentions(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['#', '@']) {
        let word = rest[at + 1..]
            .find(|c| !is_word(c))
            .unwrap_or(rest.len() - at - 1);
        // A sign alone is a sign.
        let kept = if word == 0 { at + 1 } else { at };
        out.push_str(&rest[..kept]);
        rest = &rest[at + 1 + word..];
    }
    out.push_str(rest);
    out
}

/// Whether the text is recognized, with certainty, as another language
/// than `code`: a quotation in the target language was there before.
fn is_surely_not(text: &str, code: &str) -> bool {
    whatlang::detect(text).is_some_and(|info| {
        let found = info.lang().code();
        info.is_reliable() && iso3_to_iso2(found).unwrap_or(found) != code
    })
}

// ===================================================================
// Refusals
// ===================================================================

const TRANSLATING: [&str; 15] = [
    "translat",
    "übersetz",
    "çeviremem",
    "çeviremiyorum",
    "tradu",
    "traduz",
    "翻译",
    "翻譯",
    "翻訳",
    "번역",
    "перевод",
    "перевести",
    "перекла",
    "překl",
    "přelož",
];
/// Other words a text about translating can use, and one about the people
/// who do it.
const ABOUT_TRANSLATING: [&str; 30] = [
    "vertal",
    "çevir",
    "tłumacz",
    "översätt",
    "oversæt",
    "oversett",
    "перев",
    "訳",
    "译",
    "譯",
    "ترجم",
    "अनुवाद",
    "แปล",
    "transfer",
    "tercüm",
    "dolmetsch",
    "interpret",
    "intérpret",
    "interprèt",
    "fordít",
    "käänn",
    "käänt",
    "preklad",
    "prevod",
    "prijevod",
    "превод",
    "μετάφρ",
    "terjemah",
    "תרגו",
    "dịch",
];
const UNABLE: [&str; 22] = [
    "can't",
    "can’t",
    "cannot",
    "unable",
    "sorry",
    "apologise",
    "apologize",
    "leider",
    "tut mir leid",
    "üzgünüm",
    "désolé",
    "ne peux pas",
    "lo siento",
    "no puedo",
    "无法",
    "抱歉",
    "できません",
    "申し訳",
    "죄송",
    "не могу",
    "не можу",
    "nemohu",
];

fn has_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

/// Labels of a translation without such a word.
const LABELS: [&str; 3] = ["türkçesi", "version française", "übertragung ins"];

/// Accents in one piece with their letters, as in the words above. Text
/// from a PDF can have them apart, and so has a Turkish `İ` in lower case.
const ACCENTS: [(&str, &str); 12] = [
    ("i\u{307}", "i"),
    ("u\u{308}", "ü"),
    ("o\u{308}", "ö"),
    ("a\u{308}", "ä"),
    ("c\u{327}", "ç"),
    ("r\u{30c}", "ř"),
    ("z\u{30c}", "ž"),
    ("e\u{301}", "é"),
    ("e\u{300}", "è"),
    ("i\u{301}", "í"),
    ("i\u{323}", "ị"),
    ("α\u{301}", "ά"),
];

/// Whether a text is about translating, in any of many languages.
fn mentions_translating(text: &str) -> bool {
    let text = comparable(text);
    has_any(&text, &TRANSLATING) || has_any(&text, &ABOUT_TRANSLATING)
}

/// Whether "`text`:" announces a translation.
pub(crate) fn is_translation_label(text: &str) -> bool {
    mentions_translating(text) || has_any(&comparable(text), &LABELS)
}

fn comparable(text: &str) -> String {
    let mut text = text.to_lowercase();
    for (apart, whole) in ACCENTS {
        if text.contains(apart) {
            text = text.replace(apart, whole);
        }
    }
    text
}

/// Whether the reply declines instead of answering. `language`: what the
/// reply should be written in. Into English, or into an unknown language,
/// "I can't help with this request" can be the correct result, so there
/// the reply also has to be far too short.
fn is_refusal(source: &str, output: &str, language: Option<&str>, translate: bool) -> bool {
    let start: String = output.trim().chars().take(200).collect();
    let start = start.to_lowercase();
    let source_lower = source.to_lowercase();
    if translate
        && has_any(&start, &TRANSLATING)
        && (has_any(&start, &UNABLE) || cannot_in_german(&start))
        && !mentions_translating(source)
    {
        return true;
    }
    let short = || size(source) >= 2.0 * size(output.trim());
    declines_in_english(&start)
        && !declines_in_english(&source_lower)
        && (language.is_some_and(|code| code != "en") || short())
}

/// `kann … nicht` within one sentence.
fn cannot_in_german(text: &str) -> bool {
    let words = words(text);
    let place = |word: &str| word.as_ptr() as usize - text.as_ptr() as usize;
    words.iter().enumerate().any(|(i, kann)| {
        *kann == "kann"
            && words[i + 1..].iter().any(|word| {
                let between = &text[place(kann) + kann.len()..place(word)];
                *word == "nicht" && !between.contains('.') && between.chars().count() <= 60
            })
    })
}

/// "I can't help with that request." `text` is in lower case.
fn declines_in_english(text: &str) -> bool {
    const CANT: [&str; 8] = [
        "can't",
        "can’t",
        "cannot",
        "can not",
        "unable to",
        "not able to",
        "won't",
        "won’t",
    ];
    const HELP: [&str; 5] = ["assist", "help", "comply", "provide", "process"];
    const THIS: [&str; 5] = ["this", "that", "request", "content", "text"];
    let place = |word: &str| word.as_ptr() as usize - text.as_ptr() as usize;
    let declines = |at: usize| {
        // At most two words come between: "can't currently help".
        let mut words = plain_words(&text[at..]).take(3);
        let help = words.find(|word| HELP.contains(word) || word.starts_with("fulfil"));
        let Some(help) = help else {
            return false;
        };
        let end = place(help) + help.len();
        let only_words = |c: char| c.is_whitespace() || is_word(c);
        let near: String = text[end..].chars().take(50).collect();
        let near = near.split(['.', '\n']).next().unwrap_or_default();
        text[at..].starts_with(char::is_whitespace)
            && text[at..end].chars().all(only_words)
            && plain_words(near).any(|word| {
                let between = word.as_ptr() as usize - near.as_ptr() as usize;
                THIS.contains(&word) && near[..between].chars().count() <= 40
            })
    };
    CANT.iter().any(|cant| {
        let mut places = text.match_indices(cant);
        places.any(|(at, _)| declines(at + cant.len()))
    })
}

/// Runs of letters, digits and `_`.
fn plain_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c| !is_word(c)).filter(|word| !word.is_empty())
}

// ===================================================================
// Glossary
// ===================================================================

/// Languages whose inflection the stems below get along with.
const JUDGED: [&str; 14] = [
    "en", "de", "tr", "fr", "es", "it", "pt", "nl", "sv", "da", "no", "zh", "ja", "ko",
];

/// Entries whose term is in the source while nothing in the output looks
/// like any of their targets: (source, first target).
fn unused_terms<'a>(
    masked: &str,
    output: &str,
    terms: &[&'a GlossaryEntry],
    to: &str,
) -> Vec<(&'a str, &'a str)> {
    if terms.is_empty() || !JUDGED.contains(&to) {
        return Vec::new();
    }
    // Several entries can offer different targets for one term.
    let mut wanted: Vec<(&str, Vec<&str>)> = Vec::new();
    for entry in terms {
        match wanted.iter_mut().find(|(term, _)| *term == entry.source) {
            Some((_, targets)) => targets.push(&entry.target),
            None if has_term(masked, &entry.source) => {
                wanted.push((&entry.source, vec![&entry.target]));
            }
            None => {}
        }
    }
    let lower = masked.to_lowercase();
    let count = |term: &str| lower.matches(&term.to_lowercase()).count();
    // "case" isn't used on its own where only "use case" occurs.
    let inside_longer = |term: &str| {
        wanted.iter().any(|(other, _)| {
            *other != term
                && other.to_lowercase().contains(&term.to_lowercase())
                && count(term) <= count(other)
        })
    };
    let folded = fold(output);
    wanted
        .iter()
        .filter(|(term, targets)| {
            !inside_longer(term) && !targets.iter().any(|t| is_used(t, output, &folded, to))
        })
        .map(|(term, targets)| (*term, targets[0]))
        .collect()
}

fn has_term(text: &str, term: &str) -> bool {
    if term.contains(is_cjk) {
        return text.contains(term);
    }
    // "it" is not the term "IT".
    let short = term.chars().count() <= 5 && term.contains(char::is_uppercase);
    let (text, term) = if short && !term.contains(char::is_lowercase) {
        (text.to_string(), term.to_string())
    } else {
        (text.to_lowercase(), term.to_lowercase())
    };
    text.match_indices(&term).any(|(at, _)| {
        !text[..at].ends_with(is_word) && !text[at + term.len()..].starts_with(is_word)
    })
}

/// Whether the target, or something inflected from it, is in the output.
/// Also true if that can't be judged.
fn is_used(target: &str, output: &str, folded: &str, to: &str) -> bool {
    // "Beleg/Quittung": either will do.
    target
        .split(['/', ';'])
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .any(|target| {
            if target.contains(is_cjk) {
                return output.contains(target);
            }
            let mut words = target
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty());
            words.all(|word| !can_be_judged(word, to) || has_stem(word, folded, to))
        })
}

fn can_be_judged(word: &str, to: &str) -> bool {
    let capitals = word.contains(char::is_uppercase) && !word.contains(char::is_lowercase);
    if word.chars().count() <= 3 && !capitals {
        return false;
    }
    match to {
        // Verbs change or come apart.
        "de" => {
            !(word.starts_with(char::is_lowercase)
                && ["en", "ern", "eln"].iter().any(|end| word.ends_with(end)))
        }
        "tr" => !word.ends_with("mek") && !word.ends_with("mak"),
        // people, feet, teeth, mice, geese
        "en" => {
            let word = word.to_lowercase();
            !["person", "foot", "tooth", "mouse", "goose"].contains(&word.as_str())
        }
        _ => true,
    }
}

/// The first letters of the word, wherever they are: endings change, and
/// compounds count.
fn has_stem(word: &str, folded: &str, to: &str) -> bool {
    let letters: Vec<char> = fold(word).chars().collect();
    let length = (letters.len() * 6).div_ceil(10).max(3);
    let stem: String = letters.iter().take(length).collect();
    if folded.contains(&stem) {
        return true;
    }
    // Turkish drops a vowel: isim, ismi.
    let vowel = |c: char| "aeiou".contains(c);
    if let ("tr", 4..=6, [.., v, last]) = (to, letters.len(), letters.as_slice()) {
        if matches!(v, 'i' | 'u') && last.is_alphabetic() && !vowel(*last) {
            let mut short = letters.clone();
            short.remove(letters.len() - 2);
            return folded.contains(&short.into_iter().collect::<String>());
        }
    }
    false
}

// ===================================================================
// Leftovers of the model's chat format
// ===================================================================

const MARKERS: [&str; 8] = [
    "[INST]",
    "[/INST]",
    "<<SYS>>",
    "</s>",
    "<think>",
    "</think>",
    "<start_of_turn>",
    "<end_of_turn>",
];

fn markers(text: &str) -> Vec<&str> {
    let mut found: Vec<&str> = Vec::new();
    let starts = text.match_indices(['<', '[']);
    for (at, _) in starts {
        let rest = &text[at..];
        let known = MARKERS.iter().find(|marker| rest.starts_with(**marker));
        let marker = known.map(|marker| marker.len()).or_else(|| {
            // <|im_end|>
            let name = rest.strip_prefix("<|")?;
            let end = name.find(['|', '<', '>', '\n'])?;
            let named = (1..=40).contains(&name[..end].chars().count());
            (named && name[end..].starts_with("|>")).then_some(end + 4)
        });
        if let Some(length) = marker {
            if !found.contains(&&rest[..length]) {
                found.push(&rest[..length]);
            }
        }
    }
    found
}

// ===================================================================
// Words for the user and for the model
// ===================================================================

impl Issue {
    /// What the user is told.
    pub fn line(&self) -> String {
        match self {
            Self::Missing => "a paragraph or line may be missing".into(),
            Self::Short => "a paragraph may be cut short".into(),
            Self::Long => "text may have been added".into(),
            Self::NotTranslated => "a paragraph was not translated".into(),
            Self::Refusal => "this may be a refusal, not a result".into(),
            Self::Number(number) => {
                format!("the number {} is missing or changed", shortened(number, 24))
            }
            Self::Span(text) => format!("{} is missing or changed", shortened(text, 24)),
            Self::CodeBlock => "a code block is missing or changed".into(),
            Self::Term { source, target } => {
                format!("the glossary term “{target}” (for “{source}”) was not used")
            }
            Self::Marker(marker) => format!("it contains leftover model text ({marker})"),
            Self::LeftInSource => {
                "a part could not be processed and is still the original text".into()
            }
            Self::UnknownEnd => "the provider ended the reply for an unknown reason".into(),
        }
    }

    /// [`Self::line`] where its end may be cut off: what is wrong comes
    /// before the text it is about.
    pub fn cut_line(&self) -> String {
        match self {
            Self::Number(number) => format!("number missing or changed: {}", shortened(number, 14)),
            Self::Span(text) => format!("missing or changed: {}", shortened(text, 14)),
            Self::Term { source, target } => {
                format!("glossary term not used: “{target}” (for “{source}”)")
            }
            _ => self.line(),
        }
    }

    /// Whether the text itself shows that a change has solved it.
    pub(crate) fn is_seen_when_solved(&self) -> bool {
        use Issue::{Marker, Number, Span, Term};
        matches!(self, Number(_) | Span(_) | Term { .. } | Marker(_))
    }

    /// How often `text` has the number, the span or the term that a result
    /// lacks, as a whole: 25 isn't in 1.250. Zero for everything else that
    /// can be wrong with a result.
    pub(crate) fn times_put_back(&self, text: &str, scope: &Scope<'_>) -> usize {
        match self {
            Self::Number(number) => {
                let to = scope.target.as_deref().or(scope.source);
                numbers::count(&spans::mask(text), number, [scope.source, to])
            }
            Self::Span(span) => spans::count(text, span),
            Self::Term { source, target } => {
                let entries = scope.terms.iter().filter(|entry| entry.source == *source);
                let mut targets = entries
                    .map(|entry| entry.target.as_str())
                    .chain([&**target]);
                let (folded, to) = (fold(text), scope.target.as_deref().unwrap_or_default());
                usize::from(targets.any(|target| is_used(target, text, &folded, to)))
            }
            _ => 0,
        }
    }

    /// What the model is told when it is asked again.
    pub fn correction(&self) -> String {
        match self {
            Self::Missing => "Keep every paragraph and line. Leave nothing out.".into(),
            Self::Short => "Finish every paragraph. Don't shorten it.".into(),
            Self::NotTranslated => "Translate every paragraph.".into(),
            Self::Number(number) => format!("Keep this number: {}", quoted(number)),
            Self::Span(text) => format!("Keep this exactly as it is: {}", quoted(text)),
            Self::CodeBlock => {
                "Keep every code block with its marks, and don't translate the code in it.".into()
            }
            Self::Term { source, target } => {
                format!("Use \"{}\" for \"{}\".", quoted(target), quoted(source))
            }
            Self::Long
            | Self::Refusal
            | Self::Marker(_)
            | Self::LeftInSource
            | Self::UnknownEnd => {
                "Return only the finished text. Don't answer it or comment on it.".into()
            }
        }
    }
}

impl AskAgain {
    /// What the model is told when it is asked again.
    pub fn correction(&self) -> String {
        match self {
            Self::KeepLines(lines) => format!("Keep all {lines} lines, one for one."),
        }
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Short enough for a line of the warning: the first `start` characters and
/// the end, since links on one site begin alike.
fn shortened(text: &str, start: usize) -> String {
    const END: usize = 12;
    let line = one_line(text);
    let length = line.chars().count();
    if length <= start + END + 4 {
        return line;
    }
    let start: String = line.chars().take(start).collect();
    let end: String = line.chars().skip(length - END).collect();
    // "repo….html" looks like four dots.
    let (start, end) = (start.trim_end_matches('.'), end.trim_start_matches('.'));
    format!("{start}…{end}")
}

/// One line of at most 80 characters.
fn quoted(text: &str) -> String {
    const MAX: usize = 80;
    let line = one_line(text);
    if line.chars().count() <= MAX {
        return line;
    }
    let start: String = line.chars().take(MAX - 1).collect();
    format!("{start}…")
}

#[cfg(test)]
mod pairs;
#[cfg(test)]
mod tests;
