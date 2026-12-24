//! Finds the corrections that a user keeps making and that a glossary could
//! make instead: "Vorgang" is always "case", not "process".
//!
//! Which word of the source a correction belongs to is only guessed, from
//! what several texts have in common. If they have more than one word in
//! common, or none, nothing is suggested: a wrong term in the glossary
//! would spoil every later translation.

use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::segment::{lines, sentences};
use super::suggest_words::{BREAKS, ENDS, FUNCTION, STOP};
use super::words::{each, is_block, plain, push_folded, push_words};
use super::Entry;
use crate::glossary::{is_iso2_code, pair_matches, Glossary};

/// In how many different texts the same correction makes a suggestion.
const TIMES: usize = 3;
/// How many of these texts are compared. More say the same.
const COMPARED: usize = 30;

/// What the memory has of one text. The texts given together all have the
/// same two languages.
#[derive(Clone, Copy)]
pub struct Seen<'a> {
    pub source: &'a str,
    /// The translation as the user copied it.
    pub target: &'a str,
    /// As in [`super::learn::Lesson`]. Empty for a confirmed translation.
    pub replaced: &'a [(String, String)],
}

/// A term for the glossary.
#[derive(Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Two letters each, as in the glossary's pairs.
    pub lang: String,
    pub code: String,
    pub source: String,
    pub target: String,
    /// What the service wrote.
    pub instead: String,
    /// In how many different texts.
    pub count: usize,
}

/// A term that the user doesn't want in the glossary.
#[derive(Clone, Serialize, Deserialize)]
pub struct Dismissed {
    lang: String,
    code: String,
    source: String,
    target: String,
}

impl From<&Suggestion> for Dismissed {
    fn from(one: &Suggestion) -> Self {
        Self {
            lang: one.lang.clone(),
            code: one.code.clone(),
            source: one.source.clone(),
            target: one.target.clone(),
        }
    }
}

impl Dismissed {
    /// Also for another form of the same words: more texts can bring a
    /// shorter one.
    pub fn is(&self, one: &Suggestion) -> bool {
        self.lang == one.lang
            && self.code == one.code
            && is_same_term(&self.source, &one.source)
            && is_same_term(&self.target, &one.target)
    }
}

/// Whether two terms are the same but for their endings and capitals.
pub fn is_same_term(a: &str, b: &str) -> bool {
    all_are_forms(&words(a), &words(b))
}

impl Suggestion {
    /// The pair of languages as the glossary writes it.
    pub fn pair(&self) -> String {
        format!("{}->{}", self.lang, self.code)
    }

    /// Whether `glossary` says how to translate the term, whatever it says.
    pub fn is_in(&self, glossary: &Glossary) -> bool {
        let pair = self.pair();
        let mut entries = glossary.entries().iter();
        entries.any(|entry| {
            pair_matches(&entry.languages, &pair) && is_same_term(&entry.source, &self.source)
        })
    }

    /// Whether `text`, in the language of the source, has the term.
    pub fn is_about(&self, text: &str) -> bool {
        let words = words(&self.source);
        let folded_words = words.iter().map(|word| word.folded.clone());
        let term = if words.iter().any(Word::is_sign) {
            Term::Signs(folded_words.collect())
        } else {
            Term::Words(folded_words.collect())
        };
        !words.is_empty() && term.is_in(&folded(text))
    }
}

/// The entries of the memory, to find suggestions in while it goes on
/// changing.
pub struct Terms {
    pub(super) entries: Vec<Arc<Entry>>,
    pub(super) dismissed: Vec<Dismissed>,
}

impl Terms {
    /// What `glossary` hasn't and the user didn't dismiss, the most frequent
    /// first. For how long it takes see [`suggest`].
    pub fn suggest(&self, glossary: &Glossary) -> Vec<Suggestion> {
        let mut pairs: BTreeMap<[&str; 2], Vec<Seen>> = BTreeMap::new();
        for entry in &self.entries {
            let Some(lang) = &entry.lang else {
                continue;
            };
            // The glossary has no other pairs.
            if is_iso2_code(lang) && is_iso2_code(&entry.code) {
                pairs.entry([lang, &entry.code]).or_default().push(Seen {
                    source: &entry.source,
                    target: &entry.target,
                    replaced: &entry.replaced,
                });
            }
        }
        let is_known = |one: &Suggestion| {
            self.dismissed.iter().any(|term| term.is(one)) || one.is_in(glossary)
        };
        let mut all: Vec<Suggestion> = pairs
            .into_iter()
            .flat_map(|(languages, seen)| suggest(languages, &seen, is_known))
            .collect();
        all.sort_by_key(|one| Reverse(one.count));
        all
    }
}

/// What to suggest for texts in `lang` that were translated into `code`, the
/// most frequent first. `is_known` says which ones the glossary has or the
/// user dismissed. With 2,000 long texts it can take 0.4 s: not for the
/// thread that draws the windows.
pub fn suggest(
    [lang, code]: [&str; 2],
    seen: &[Seen<'_>],
    is_known: impl Fn(&Suggestion) -> bool,
) -> Vec<Suggestion> {
    let texts = Texts {
        languages: [lang, code],
        seen,
        sources: OnceCell::new(),
    };
    let groups = groups(seen);
    let found = groups
        .iter()
        .filter_map(|group| Correction::common(group, &texts));
    let mut found: Vec<Suggestion> = found.filter(|one| !is_known(one)).collect();
    // The groups come in any order.
    let order = |one: &Suggestion| {
        let Suggestion {
            source,
            target,
            instead,
            count,
            ..
        } = one.clone();
        (Reverse(count), source, target, instead)
    };
    found.sort_by_cached_key(order);
    let mut had = HashSet::new();
    found.retain(|one| had.insert(one.source.clone()));
    found
}

/// All texts, to see whether one speaks against a suggestion.
struct Texts<'a> {
    languages: [&'a str; 2],
    seen: &'a [Seen<'a>],
    /// To read them all takes longer than the rest, and is seldom needed.
    sources: OnceCell<Vec<String>>,
}

impl Texts<'_> {
    /// Whether every translation of the term has the new wording.
    fn agree(&self, term: &Term, new: &str) -> bool {
        let sources = self.sources.get_or_init(|| {
            let sources = self.seen.iter().map(|one| folded(one.source));
            sources.collect()
        });
        let mut both = self.seen.iter().zip(sources);
        both.all(|(one, source)| !term.is_in(source) || folded(one.target).contains(new))
    }
}

/// A text in the notation of [`push_words`].
fn folded(text: &str) -> String {
    let mut words = String::from("_");
    push_words(&mut words, &plain(text));
    words
}

// ===================================================================
// Words
// ===================================================================

/// A word or a single sign.
#[derive(Clone)]
struct Word {
    folded: String,
    at: Range<usize>,
}

fn words(text: &str) -> Vec<Word> {
    let mut words: Vec<Range<usize>> = Vec::new();
    let mut last = None;
    for (at, c) in text.char_indices() {
        let end = at + c.len_utf8();
        let is_mark =
            matches!(c, '\u{300}'..='\u{36f}' | '\u{900}'..='\u{dff}' | '\u{3099}'..='\u{309a}');
        let continues = last == Some(at);
        if continues && (is_mark || c.is_alphanumeric() && !is_block(c)) {
            if let Some(word) = words.last_mut() {
                word.end = end;
            }
        } else if c.is_alphanumeric() {
            words.push(at..end);
        } else {
            continue;
        }
        // After a sign the next letter is another word.
        last = (!is_block(c)).then_some(end);
    }
    let word = |at: Range<usize>| {
        let mut folded = String::new();
        plain(&text[at.clone()])
            .chars()
            .for_each(|c| push_folded(&mut folded, c));
        Word { folded, at }
    };
    words.into_iter().map(word).collect()
}

impl Word {
    fn is_sign(&self) -> bool {
        self.folded.starts_with(is_block)
    }

    /// Whether the word is one of a list.
    fn is_in(&self, lists: &[&str]) -> bool {
        each(lists).any(|word| word == self.folded)
    }

    /// Hiragana and signs like "的" are to a text without spaces what short
    /// words are to others.
    fn is_function(&self) -> bool {
        let first = self.folded.chars().next();
        self.is_in(FUNCTION)
            || self.is_in(BREAKS)
            || first.is_none_or(|c| matches!(c, 'ぁ'..='ん') || ENDS.contains(c))
    }

    fn letters(&self) -> usize {
        self.folded.chars().count()
    }

    fn has_digit(&self) -> bool {
        self.folded.contains(|c: char| c.is_ascii_digit())
    }
}

/// Whether two words are the same but for an ending: "quote" and "quotes",
/// "Vorgang" and "Vorgänge". Never for a compound: "Vertrag" and
/// "Vertragsverlängerung".
fn are_forms(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    let rest = long.strip_prefix(short);
    rest.is_some_and(|rest| {
        rest.is_empty() || short.chars().count() >= 3 && rest.chars().count() <= 3
    })
}

/// Whether a word is `term`, which is its shortest form, with an ending.
fn is_form_of(word: &str, term: &str) -> bool {
    word.starts_with(term) && are_forms(term, word)
}

/// The same for each word, also with another end of the stem: "hesap" and
/// "hesabı".
fn all_are_forms(a: &[Word], b: &[Word]) -> bool {
    let is_same = |(a, b): (&Word, &Word)| {
        are_forms(&a.folded, &b.folded) || have_same_stem(&a.folded, &b.folded)
    };
    a.len() == b.len() && a.iter().zip(b).all(is_same)
}

// ===================================================================
// Corrections of the same kind
// ===================================================================

/// One replaced wording in one text.
struct Correction<'a> {
    seen: Seen<'a>,
    old: Vec<Word>,
    new: Vec<Word>,
    /// Both words are places in this.
    replaced: &'a (String, String),
}

/// The same replacements in at least [`TIMES`] texts.
fn groups<'a>(seen: &[Seen<'a>]) -> Vec<Vec<Correction<'a>>> {
    // By how both sides begin, then by their words.
    let mut by_beginning: HashMap<[String; 2], Vec<Correction>> = HashMap::new();
    for one in seen {
        for replaced in one.replaced {
            if let Some(correction) = Correction::of(*one, replaced) {
                let begin = |words: &[Word]| words[0].folded.chars().take(3).collect();
                let key = [begin(&correction.old), begin(&correction.new)];
                by_beginning.entry(key).or_default().push(correction);
            }
        }
    }
    let mut groups: Vec<Vec<Correction>> = Vec::new();
    for alike in by_beginning
        .into_values()
        .filter(|alike| alike.len() >= TIMES)
    {
        let first = groups.len();
        for one in alike {
            let is_same = |group: &&mut Vec<Correction>| {
                all_are_forms(&group[0].old, &one.old) && all_are_forms(&group[0].new, &one.new)
            };
            match groups[first..].iter_mut().find(is_same) {
                Some(group) => group.push(one),
                None => groups.push(vec![one]),
            }
        }
    }
    groups.retain_mut(|group| {
        if group.len() >= TIMES {
            keep_different_texts(group);
        }
        group.len() >= TIMES
    });
    groups
}

/// A text and its sentences are stored side by side. They are one
/// correction, and so are two entries with the same source.
fn keep_different_texts(group: &mut Vec<Correction>) {
    let mut parts = HashSet::new();
    for one in group.iter() {
        let sentences: Vec<&str> = lines(one.seen.source)
            .into_iter()
            .flat_map(sentences)
            .collect();
        if sentences.len() > 1 {
            parts.extend(sentences.into_iter().map(folded));
        }
    }
    let mut had = HashSet::new();
    group.retain(|one| {
        let key = folded(one.seen.source);
        !parts.contains(&key) && had.insert(key)
    });
}

impl<'a> Correction<'a> {
    /// `None` if it can't be a term: too long, a number, a word of courtesy.
    fn of(seen: Seen<'a>, replaced: &'a (String, String)) -> Option<Self> {
        // Before anything is split: a whole sentence isn't a term.
        if replaced.0.len().max(replaced.1.len()) > 200 {
            return None;
        }
        let (mut old, mut new) = (words(&replaced.0), words(&replaced.1));
        // "ein neues Ticket" and "eine neue Anfrage": only the noun is new.
        let is_same = |a: &Word, b: &Word| {
            are_forms(&a.folded, &b.folded) || a.is_function() && b.is_function()
        };
        while old
            .first()
            .zip(new.first())
            .is_some_and(|(a, b)| is_same(a, b))
        {
            old.remove(0);
            new.remove(0);
        }
        while old
            .last()
            .zip(new.last())
            .is_some_and(|(a, b)| is_same(a, b))
        {
            old.pop();
            new.pop();
        }
        let is_term = |words: &[Word]| {
            let signs = words.iter().filter(|word| word.is_sign()).count();
            let is_long_enough = signs >= 2 || words.iter().any(|word| word.letters() >= 4);
            let is_short_enough = words.len() <= if signs > 0 { 8 } else { 3 };
            let is_only_tone = words
                .iter()
                .all(|word| word.is_in(STOP) || word.is_function());
            let has_number = words.iter().any(Word::has_digit);
            is_long_enough && is_short_enough && !is_only_tone && !has_number
        };
        (is_term(&old) && is_term(&new)).then_some(Self {
            seen,
            old,
            new,
            replaced,
        })
    }

    /// The term that all of a group belong to, if there is no doubt.
    fn common(group: &[Self], texts: &Texts) -> Option<Suggestion> {
        let compared = &group[..group.len().min(COMPARED)];
        let sources: Vec<Vec<Word>> = compared.iter().map(|one| words(one.seen.source)).collect();
        let term = common_term(&sources)?;
        let shortest = compared.iter().map(|one| &one.new);
        let shortest = shortest.min_by_key(|new| new.iter().map(Word::letters).sum::<usize>())?;
        if !texts.agree(&term, &joined(shortest)) {
            return None;
        }

        let targets: Vec<Vec<Word>> = compared.iter().map(|one| words(one.seen.target)).collect();
        let places = compared.iter().zip(&targets).map(|(one, target)| {
            let is_here = |words: &[Word]| {
                words
                    .iter()
                    .map(|w| &w.folded)
                    .eq(one.new.iter().map(|w| &w.folded))
            };
            let at = target.windows(one.new.len()).position(is_here)?;
            Some(at..at + one.new.len())
        });
        let news: Vec<Range<usize>> = places.collect::<Option<_>>()?;
        let mut wider = news.clone();
        widen(compared, &targets, &mut wider);
        // Another word that all translations share belongs to a word of the
        // sources that was too short to be seen: "new ticket".
        let is_phrase = matches!(&term, Term::Words(words) if words.len() > 1);
        if shares_more(&targets, &wider, is_phrase) {
            return None;
        }

        let slice = |i: usize| {
            let at = &wider[i];
            &compared[i].seen.target[targets[i][at.start].at.start..targets[i][at.end - 1].at.end]
        };
        let (i, target) = shortest_form((0..compared.len()).map(slice))?;
        let one = &compared[i];
        // The same place with the old words.
        let at = |word: usize| targets[i][word].at.clone();
        let before = &one.seen.target[at(wider[i].start).start..at(news[i].start).start];
        let after = &one.seen.target[at(news[i].end - 1).end..at(wider[i].end - 1).end];
        let old = &one.replaced.0[one.old[0].at.start..one.old[one.old.len() - 1].at.end];
        let instead = format!("{before}{old}{after}");
        let is_small = target.starts_with(char::is_lowercase);
        let source = compared
            .iter()
            .zip(&sources)
            .map(|(one, words)| term.of(one.seen.source, words));
        let [lang, code] = texts.languages.map(str::to_string);
        Some(Suggestion {
            lang,
            code,
            source: in_one_line(&shortest_form(source.collect::<Option<Vec<_>>>()?.into_iter())?.1),
            target: in_one_line(&target),
            instead: in_one_line(&if is_small { small(&instead) } else { instead }),
            count: group.len(),
        })
    }
}

/// Between the words of a term there may be any space in a text.
fn in_one_line(term: &str) -> String {
    term.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Words as [`push_words`] writes them, without the last `_`.
fn joined(words: &[Word]) -> String {
    let mut joined = String::new();
    let mut was_sign = false;
    for word in words {
        if !(was_sign && word.is_sign()) {
            joined.push('_');
        }
        joined.push_str(&word.folded);
        was_sign = word.is_sign();
    }
    // Between other signs it may stand anywhere.
    if words.first().is_some_and(Word::is_sign) {
        joined.remove(0);
    }
    joined
}

/// The shortest of several forms and which one it is, with a small letter if
/// one of them has it: the others begin a sentence.
fn shortest_form<'a>(forms: impl Iterator<Item = &'a str> + Clone) -> Option<(usize, String)> {
    let is_small = forms
        .clone()
        .any(|form| form.starts_with(char::is_lowercase));
    let order = |form: &str| (form.chars().count(), !form.starts_with(char::is_lowercase));
    let (i, form) = forms.enumerate().min_by_key(|(_, form)| order(form))?;
    Some((
        i,
        if is_small {
            small(form)
        } else {
            form.to_string()
        },
    ))
}

/// With a small first letter.
fn small(text: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next().into_iter().flat_map(char::to_lowercase);
    // "İ" becomes "i" with another dot.
    first.filter(|c| *c != '\u{307}').chain(chars).collect()
}

// ===================================================================
// What the sources have in common
// ===================================================================

/// A term by its folded words, or by its signs.
enum Term {
    Words(Vec<String>),
    Signs(String),
}

/// The only term that all sources share.
fn common_term(sources: &[Vec<Word>]) -> Option<Term> {
    let shared = common_words(sources);
    let mut signs = common_signs(sources);
    match (shared.len(), signs.len()) {
        (0, 1) => signs.pop().map(Term::Signs),
        (1.., 0) => {
            let is_term =
                |word: &String| word.chars().count() >= 4 && each(STOP).all(|stop| stop != word);
            // Several are one term if they always stand together.
            let term = Term::Words(shared);
            let Term::Words(words) = &term else {
                return None;
            };
            let are_together = sources
                .iter()
                .all(|source| Term::place(words, source).is_some());
            (words.iter().any(is_term) && are_together).then_some(term)
        }
        _ => None,
    }
}

/// The words, in their shortest form, that all sources have. In the order of
/// the first source.
fn common_words(sources: &[Vec<Word>]) -> Vec<String> {
    let Some((first, others)) = sources.split_first() else {
        return Vec::new();
    };
    let mut shared: Vec<String> = Vec::new();
    for word in first {
        if word.is_sign() || word.is_function() || word.has_digit() {
            continue;
        }
        // The shortest form may be in another source.
        let mut short = &word.folded;
        for other in others.iter().flatten() {
            if other.folded.len() < short.len() && are_forms(&other.folded, short) {
                short = &other.folded;
            }
        }
        let has = |source: &Vec<Word>| source.iter().any(|other| is_form_of(&other.folded, short));
        if sources.iter().all(has) && !shared.contains(short) {
            shared.push(short.clone());
        }
    }
    shared
}

/// The longest rows of two to eight signs that all sources have.
fn common_signs(sources: &[Vec<Word>]) -> Vec<String> {
    let runs = |source: &Vec<Word>| -> Vec<String> {
        let mut text = String::new();
        let mut last = 0;
        for word in source {
            let is_term = word.is_sign() && !word.folded.starts_with(|c| matches!(c, 'ぁ'..='ん'));
            if last != word.at.start || !is_term {
                text.push(' ');
            }
            if is_term {
                text.push_str(&word.folded);
            }
            last = word.at.end;
        }
        let text = each(BREAKS).fold(text, |text, word| text.replace(word, " "));
        text.split(' ')
            .filter(|run| !run.is_empty())
            .map(str::to_string)
            .collect()
    };
    let runs: Vec<Vec<String>> = sources.iter().map(runs).collect();
    let Some((first, others)) = runs.split_first() else {
        return Vec::new();
    };
    let mut shared: Vec<String> = Vec::new();
    for length in (2..=8).rev() {
        for run in first {
            let signs: Vec<char> = run.chars().collect();
            for part in signs.windows(length) {
                let part: String = part.iter().collect();
                let is_everywhere = |runs: &Vec<String>| runs.iter().any(|run| run.contains(&part));
                if shared.iter().all(|longer| !longer.contains(&part))
                    && others.iter().all(is_everywhere)
                {
                    shared.push(part);
                }
            }
        }
    }
    for term in &mut shared {
        while term.chars().count() > 2 && term.starts_with(|c| ENDS.contains(c)) {
            term.remove(0);
        }
        while term.chars().count() > 2 && term.ends_with(|c| ENDS.contains(c)) {
            term.pop();
        }
    }
    // "新しい資料": what was corrected may belong to the other sign.
    let is_other = |c: &char| shared.iter().all(|term| !term.contains(*c)) && !ENDS.contains(*c);
    let is_shared = |c: char| {
        others
            .iter()
            .all(|runs| runs.iter().any(|run| run.contains(c)))
    };
    if first
        .iter()
        .flat_map(|run| run.chars())
        .filter(is_other)
        .any(is_shared)
    {
        return Vec::new();
    }
    let is_stopped = |term: &String| each(STOP).any(|stop| term == stop);
    // A polite word that all have says nothing about the correction, but may
    // be what was corrected.
    if shared.iter().any(is_stopped) {
        shared.clear();
    }
    shared
}

impl Term {
    /// Where the words stand one after the other.
    fn place(term: &[String], source: &[Word]) -> Option<Range<usize>> {
        let is_here = |words: &[Word]| {
            let mut both = words.iter().zip(term);
            both.all(|(word, term)| is_form_of(&word.folded, term))
        };
        let at = source.windows(term.len()).position(is_here)?;
        Some(at..at + term.len())
    }

    /// Whether a text has the term, in the notation of [`push_words`].
    fn is_in(&self, text: &str) -> bool {
        match self {
            Self::Signs(term) => text.contains(term.as_str()),
            Self::Words(term) => {
                let mut begins = text.match_indices(term[0].as_str());
                begins.any(|(at, _)| {
                    let mut words = text[at..].split('_');
                    let mut all = term.iter().zip(&mut words);
                    text[..at].ends_with('_') && all.all(|(term, word)| is_form_of(word, term))
                })
            }
        }
    }

    /// The term as a source writes it.
    fn of<'a>(&self, source: &'a str, words: &[Word]) -> Option<&'a str> {
        let at = match self {
            Self::Words(term) => Self::place(term, words)?,
            Self::Signs(term) => {
                let length = term.chars().count();
                let is_here = |words: &[Word]| {
                    words
                        .iter()
                        .flat_map(|word| word.folded.chars())
                        .eq(term.chars())
                };
                let at = words.windows(length).position(is_here)?;
                at..at + length
            }
        };
        Some(&source[words[at.start].at.start..words[at.end - 1].at.end])
    }
}

// ===================================================================
// What the translations have in common
// ===================================================================

/// Takes in the neighbours that are the same everywhere: of "Kontrol paneli"
/// and "Gösterge paneli" only the first word was replaced.
fn widen(group: &[Correction], targets: &[Vec<Word>], places: &mut [Range<usize>]) {
    // A sign between two words other than a hyphen parts them.
    let touch = |i: usize, left: usize| {
        let (left, right) = (&targets[i][left], &targets[i][left + 1]);
        let between = &group[i].seen.target[left.at.end..right.at.start];
        between.chars().all(|c| c.is_whitespace() || c == '-') && !between.contains('\n')
    };
    for is_right in [true, false] {
        for _ in 0..8 {
            let neighbour = |(i, at): (usize, &Range<usize>)| {
                let next = if is_right {
                    at.end
                } else {
                    at.start.checked_sub(1)?
                };
                let word = targets[i].get(next)?;
                touch(i, if is_right { next - 1 } else { next }).then_some(word)
            };
            let neighbours: Option<Vec<&Word>> = places.iter().enumerate().map(neighbour).collect();
            if !neighbours.is_some_and(|words| are_shared(&words)) {
                break;
            }
            for at in places.iter_mut() {
                if is_right {
                    at.end += 1;
                } else {
                    at.start -= 1;
                }
            }
        }
    }
}

/// Whether these words, one of each text, are one that says something.
fn are_shared(words: &[&Word]) -> bool {
    let first = words[0];
    let is_same = |word: &&Word| {
        word.folded == first.folded
            || first.letters() >= 4 && have_same_stem(&word.folded, &first.folded)
    };
    !first.is_function() && !first.is_in(STOP) && !first.has_digit() && words.iter().all(is_same)
}

/// "paneli" and "panelini".
fn have_same_stem(a: &str, b: &str) -> bool {
    let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    same >= 4 && a.chars().count().max(b.chars().count()) <= same + 4
}

/// Whether all translations have another word in common beside the places.
/// A term of several words may also have to do with a polite one: "iyi olur"
/// is "would be great".
fn shares_more(targets: &[Vec<Word>], places: &[Range<usize>], is_phrase: bool) -> bool {
    let rest = |i: usize| {
        let outside = move |(at, word)| (!places[i].contains(&at)).then_some((at, word));
        targets[i].iter().enumerate().filter_map(outside)
    };
    let is_said =
        |word: &Word| !word.is_function() && !word.has_digit() && (is_phrase || !word.is_in(STOP));
    let is_shared = |(at, word): (usize, &Word)| {
        if !is_said(word) {
            return false;
        }
        if !word.is_sign() {
            let is_same = |other: &Word| {
                other.folded == word.folded || have_same_stem(&other.folded, &word.folded)
            };
            let has = |i| rest(i).any(|(_, other)| is_same(other));
            return word.letters() >= 3 && (1..targets.len()).all(has);
        }
        // A single sign is in many words. Two are one.
        let next = |i: usize, at: usize| {
            let next = targets[i]
                .get(at + 1)
                .filter(|_| !places[i].contains(&(at + 1)));
            next.filter(|next| next.is_sign() && is_said(next))
        };
        let Some(second) = next(0, at) else {
            return false;
        };
        let has = |i| {
            rest(i).any(|(at, other)| {
                other.folded == word.folded
                    && next(i, at).is_some_and(|other| other.folded == second.folded)
            })
        };
        (1..targets.len()).all(has)
    };
    rest(0).any(is_shared)
}

impl std::fmt::Debug for Seen<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Seen").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Suggestion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Suggestion")
            .field("lang", &self.lang)
            .field("code", &self.code)
            .field("count", &self.count)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::corpus;
    use crate::memory::learn::{Copied, Lesson};

    /// What the memory has after these corrections of translations into
    /// `language`: source, offered, copied.
    fn learned(language: &str, corrections: &[[String; 3]]) -> Vec<Lesson> {
        let lessons = corrections.iter().flat_map(|[source, offered, copied]| {
            let copy = Copied {
                language,
                source,
                offered,
                copied,
                refined: false,
                warned: false,
            };
            copy.lessons()
        });
        lessons.collect()
    }

    fn seen(lessons: &[Lesson]) -> Vec<Seen<'_>> {
        fn one(lesson: &Lesson) -> Seen<'_> {
            Seen {
                source: &lesson.source,
                target: &lesson.target,
                replaced: &lesson.replaced,
            }
        }
        lessons.iter().map(one).collect()
    }

    fn suggested(lessons: &[Lesson]) -> Vec<Suggestion> {
        suggest(["de", "en"], &seen(lessons), |_| false)
    }

    /// The same for translations into English.
    fn corrections(texts: &[[&str; 3]]) -> Vec<Lesson> {
        learned(
            "en",
            &texts
                .iter()
                .map(|text| text.map(str::to_string))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn repeated_corrections_are_suggested_or_not() {
        #[derive(serde::Deserialize)]
        struct Case {
            /// It begins with the languages: "de-en".
            name: String,
            texts: Vec<[String; 3]>,
            /// Term, translation, and what it replaces.
            suggests: Option<[String; 3]>,
        }
        #[derive(serde::Deserialize)]
        struct Cases {
            case: Vec<Case>,
        }
        let file = include_str!("../../tests/corpora/memory/suggest.toml");
        for case in toml::from_str::<Cases>(file).unwrap().case {
            let language = &case.name[3..5];
            let found = suggested(&learned(language, &case.texts));
            let found: Vec<_> = found
                .into_iter()
                .map(|one| [one.source, one.target, one.instead])
                .collect();
            assert_eq!(found, Vec::from_iter(case.suggests), "{}", case.name);
        }
    }

    const LEASE: [[&str; 3]; 3] = [
        [
            "Der Mietvertrag endet im Mai.",
            "The lease ends in May.",
            "The tenancy agreement ends in May.",
        ],
        [
            "Wir schicken Ihnen den Mietvertrag.",
            "We will send you the lease.",
            "We will send you the tenancy agreement.",
        ],
        [
            "Bitte lesen Sie den Mietvertrag.",
            "Please read the lease.",
            "Please read the tenancy agreement.",
        ],
    ];

    #[test]
    fn a_correction_counts_once_for_each_text() {
        assert_eq!(suggested(&corrections(&LEASE))[0].count, 3);
        assert!(suggested(&corrections(&LEASE[..2])).is_empty());
        let twice = [LEASE[0], LEASE[1], LEASE[0]];
        assert!(suggested(&corrections(&twice)).is_empty());

        // A text and its sentences are stored, but it is one text.
        let whole = [0, 1, 2].map(|i| LEASE.map(|text| text[i]).join(" "));
        let whole = whole.each_ref().map(String::as_str);
        let lessons = corrections(&[whole]);
        assert!(lessons.len() >= 3);
        assert!(suggested(&lessons).is_empty());
        let mail = [
            "Der Mietvertrag fehlt noch.",
            "The lease is still missing.",
            "The tenancy agreement is still missing.",
        ];
        let note = [
            "Ist der Mietvertrag da?",
            "Is the lease there?",
            "Is the tenancy agreement there?",
        ];
        assert_eq!(suggested(&corrections(&[whole, mail, note]))[0].count, 3);
    }

    #[test]
    fn a_translation_that_keeps_the_old_word_speaks_against_it() {
        let mut lessons = corrections(&LEASE);
        let kept = [
            "Der alte Mietvertrag war kürzer.",
            "The old lease was shorter.",
            "The old lease was shorter.",
        ];
        lessons.extend(corrections(&[kept]));
        assert!(suggested(&lessons).is_empty());
        // As a part of a longer word it says nothing.
        let mut lessons = corrections(&LEASE);
        let other = [
            "Die Mietvertragsverlängerung fehlt.",
            "The renewal is missing.",
            "The renewal is missing.",
        ];
        lessons.extend(corrections(&[other]));
        assert_eq!(suggested(&lessons).len(), 1);
    }

    #[test]
    fn known_terms_are_not_suggested() {
        let lessons = corrections(&LEASE);
        let seen = seen(&lessons);
        assert_eq!(suggest(["de", "en"], &seen, |_| false).len(), 1);
        let known = suggest(["de", "en"], &seen, |one| {
            one.source == "Mietvertrag" && one.target == "tenancy agreement"
        });
        assert!(known.is_empty());
    }

    fn suggestion(source: &str, target: &str) -> Suggestion {
        Suggestion {
            lang: "de".into(),
            code: "en".into(),
            source: source.into(),
            target: target.into(),
            instead: "lease".into(),
            count: 3,
        }
    }

    #[test]
    fn a_dismissed_term_stays_dismissed_in_other_forms() {
        let dismissed = Dismissed::from(&suggestion("Mietverträge", "tenancy agreements"));
        assert!(dismissed.is(&suggestion("Mietvertrag", "tenancy agreement")));
        assert!(dismissed.is(&suggestion("mietverträge", "Tenancy agreements")));
        assert!(!dismissed.is(&suggestion("Mietvertrag", "rental contract")));
        assert!(!dismissed.is(&suggestion("Vertrag", "tenancy agreement")));
        let french = Suggestion {
            code: "fr".into(),
            ..suggestion("Mietverträge", "tenancy agreements")
        };
        assert!(!dismissed.is(&french));
    }

    #[test]
    fn what_the_glossary_says_is_not_suggested() {
        let one = suggestion("Mietvertrag", "tenancy agreement");
        for (source, languages, is_known) in [
            ("Mietvertrag", "de->en", true),
            ("Mietverträge", "de->en", true),
            ("mietvertrag", "*", true),
            ("Mietvertrag", "de->fr", false),
            ("Mietvertrag", "en->de", false),
            ("Vertrag", "de->en", false),
        ] {
            let entry = crate::glossary::GlossaryEntry {
                source: source.into(),
                target: "rental contract".into(),
                languages: vec![languages.into()],
                note: None,
            };
            let glossary = Glossary::from_entries(vec![entry]).unwrap();
            assert_eq!(one.is_in(&glossary), is_known, "{source}, {languages}");
        }
    }

    #[test]
    fn a_suggestion_is_one_line_with_single_spaces() {
        assert_eq!(in_one_line("offene\n  Rechnung"), "offene Rechnung");
        let wide = LEASE.map(|[source, offered, copied]| {
            [source, offered, copied].map(|text| text.replace("tenancy ", "tenancy  "))
        });
        let wide = wide.each_ref().map(|t| t.each_ref().map(String::as_str));
        let found = suggested(&corrections(&wide));
        assert_eq!(found[0].target, "tenancy agreement");
    }

    #[test]
    fn a_suggestion_knows_the_texts_it_is_about() {
        for (term, text, is_about) in [
            ("Mietvertrag", "Der MIETVERTRAG endet.", true),
            ("Mietvertrag", "Alle Mietverträge enden.", true),
            ("Mietvertrag", "Laut des Mietvertrags.", true),
            ("Mietvertrag", "Die Mietvertragsverlängerung fehlt.", false),
            ("offene Rechnung", "Ihre offenen Rechnungen", true),
            ("offene Rechnung", "Die Rechnung ist offen", false),
            ("合同", "请把合同寄给我。", true),
            ("合同", "请把文件寄给我。", false),
            ("Mietvertrag", "", false),
        ] {
            let one = suggestion(term, "tenancy agreement");
            assert_eq!(one.is_about(text), is_about, "{term}: {text}");
        }
    }

    #[test]
    fn debugging_output_has_no_text_of_the_user() {
        let lessons = corrections(&LEASE);
        let shown = format!("{:?} {:?}", seen(&lessons), suggested(&lessons)).to_lowercase();
        for word in ["mietvertrag", "tenancy", "lease"] {
            assert!(!shown.contains(word), "{word} in {shown}");
        }
    }

    #[test]
    fn word_lists_are_written_as_the_text_is_read() {
        for word in each(FUNCTION).chain(each(STOP)).chain(each(BREAKS)) {
            let mut read = String::new();
            push_words(&mut read, &plain(word));
            assert_eq!(read, format!("{word}_"));
        }
    }

    #[test]
    fn odd_texts_are_read_without_harm() {
        let texts = corpus::odd_texts();
        for three in texts.chunks_exact(3) {
            let odd = &three[0];
            let replaced = [
                (three[1].clone(), three[2].clone()),
                ("contract".into(), odd.clone()),
            ];
            // Next to a term, so that everything is compared.
            let sources: Vec<String> = (0..4)
                .map(|i| format!("{odd} Vertrag {i}{}", three[1]))
                .collect();
            let targets: Vec<String> = (0..4)
                .map(|i| format!("{} {odd} {i} {}", three[1], three[2]))
                .collect();
            let seen = sources.iter().zip(&targets);
            let seen: Vec<Seen> = seen
                .map(|(source, target)| Seen {
                    source,
                    target,
                    replaced: &replaced,
                })
                .collect();
            suggest(["de", "en"], &seen, |_| false);
        }
    }
}
