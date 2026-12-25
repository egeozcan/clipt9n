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

use super::opposite::count_denials;
use super::segment::{lines, sentences};
use super::suggest_words::{
    AFTER_JAPANESE, BEFORE_JAPANESE, BREAKS, CHINESE_ENDS, CHINESE_WORDS, ENDS, FUNCTION,
    IRREGULAR, OUTSIDE, STOP,
};
use super::words::{each, is_block, plain, push_folded, push_words};
use super::Entry;
use crate::config::GlossaryConfig;
use crate::glossary::{is_iso2_code, pair_matches, Glossary, GlossaryEntry};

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

    pub fn is_in(&self, glossary: &Glossary) -> bool {
        glossary
            .entries()
            .iter()
            .any(|entry| self.is_known_to(entry))
    }

    /// Whether `entry` says how to translate the term, whatever it says, or
    /// translates a part of it in another way.
    pub fn is_known_to(&self, entry: &GlossaryEntry) -> bool {
        let has_part =
            || has_words(&self.source, &entry.source) && !has_words(&self.target, &entry.target);
        pair_matches(&entry.languages, &self.pair())
            && (is_same_term(&entry.source, &self.source) || has_part())
    }

    /// Whether the glossary would find the term in at least half of `texts`.
    /// It finds a Korean word only without a particle.
    fn is_found_in(&self, texts: &[&str]) -> bool {
        let entry = GlossaryEntry {
            source: self.source.clone(),
            target: self.target.clone(),
            languages: vec![self.pair()],
            note: None,
        };
        let Ok(glossary) = Glossary::from_entries(vec![entry]) else {
            return false;
        };
        let config = GlossaryConfig::default();
        let (lang, code) = (Some(self.lang.as_str()), Some(self.code.as_str()));
        let has = |text: &&&str| {
            let entries = glossary.matching_entries(text, lang, code, &config);
            !entries.is_empty()
        };
        texts.iter().filter(has).count() * 2 >= texts.len()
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

/// Languages that put no spaces between their words, and of which no list
/// here tells the small ones.
const WITHOUT_WORDS: &[&str] = &["th", "lo", "km", "my"];

/// What to suggest for texts in `lang` that were translated into `code`, the
/// most frequent first. The order of the texts makes no difference. `is_known` says which ones the glossary has or the
/// user dismissed. With 2,000 long texts it can take 0.4 s: not for the
/// thread that draws the windows.
pub fn suggest(
    [lang, code]: [&str; 2],
    seen: &[Seen<'_>],
    is_known: impl Fn(&Suggestion) -> bool,
) -> Vec<Suggestion> {
    if [lang, code].iter().any(|lang| WITHOUT_WORDS.contains(lang)) {
        return Vec::new();
    }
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

/// The same with another end of the stem: "hesap" and "hesabı".
fn are_alike(a: &str, b: &str) -> bool {
    are_forms(a, b) || have_same_stem(a, b)
}

/// The same for each word.
fn all_are_forms(a: &[Word], b: &[Word]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| are_alike(&a.folded, &b.folded))
}

/// Whether the words of `part` stand in `text` one after the other.
fn has_words(text: &str, part: &str) -> bool {
    let (text, part) = (words(text), words(part));
    let mut places = text.windows(part.len().max(1));
    !part.is_empty() && places.any(|some| all_are_forms(some, &part))
}

/// Whether the space between two words, or its absence, joins them.
fn touch(text: &str, left: &Word, right: &Word) -> bool {
    let between = &text[left.at.end..right.at.start];
    between.chars().all(|c| c.is_whitespace() || c == '-') && !between.contains('\n')
}

// ===================================================================
// Corrections of the same kind
// ===================================================================

/// One replaced wording in one text.
#[derive(Clone)]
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
    for mut alike in by_beginning
        .into_values()
        .filter(|alike| alike.len() >= TIMES)
    {
        // Whichever is the first of a group decides who belongs to it.
        alike.sort_by_cached_key(|one| {
            let Seen { source, target, .. } = one.seen;
            (joined(&one.new), joined(&one.old), source, target)
        });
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
        // A sign can be a part of the word: "不达标" for "没合格".
        let is_small = |word: &Word| word.is_function() && !word.is_sign();
        let is_same =
            |a: &Word, b: &Word| are_forms(&a.folded, &b.folded) || is_small(a) && is_small(b);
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
        let [lang, code] = texts.languages;
        let sources: Vec<&str> = compared.iter().map(|one| one.seen.source).collect();
        let sources = Side::of(lang, sources);
        let term = common_term(&sources)?;
        let news = compared.iter().map(|one| joined(&one.new));
        let shortest = news.min_by_key(|new| (new.chars().count(), new.clone()))?;
        if !texts.agree(&term, &shortest) {
            return None;
        }

        let targets: Vec<&str> = compared.iter().map(|one| one.seen.target).collect();
        let targets = Side::of(code, targets);
        let places = compared.iter().zip(&targets.words).map(|(one, target)| {
            let is_here = |words: &[Word]| {
                let folded = words.iter().map(|word| &word.folded);
                folded.eq(one.new.iter().map(|word| &word.folded))
            };
            let at = target.windows(one.new.len()).position(is_here)?;
            Some(at..at + one.new.len())
        });
        let news: Vec<Range<usize>> = places.collect::<Option<_>>()?;
        let mut wider = news.clone();
        widen(&targets, &mut wider);
        // Another word that all translations share belongs to a word of the
        // sources that was too short to be seen: "new ticket".
        let is_phrase = matches!(&term, Term::Words(words) if words.len() > 1);
        if shares_more(&targets.words, &wider, is_phrase) {
            return None;
        }
        let at: Vec<Vec<Range<usize>>> = wider.iter().map(|at| vec![at.clone()]).collect();
        let is_joined = targets.is_joined(&at)?;
        for at in wider.iter_mut().filter(|_| is_joined) {
            at.start -= 1;
        }
        let of = |words: &[Word]| term.place(words);
        let in_sources: Vec<Range<usize>> =
            sources.words.iter().map(|w| of(w)).collect::<Option<_>>()?;
        if one_side_denies(&sources, &in_sources, &targets, &wider) {
            return None;
        }

        let forms: Vec<&str> = (0..compared.len())
            .map(|i| sources.slice(i, &in_sources[i]))
            .collect();
        let source = shortest_form(forms.iter().copied(), lang)?;
        // Of the texts with this form: "Verträge" are "agreements".
        let same = (0..compared.len()).filter(|i| folded(forms[*i]) == folded(&source));
        let forms = same.map(|i| {
            // The same place with the old words.
            let (one, word) = (&compared[i], |word: usize| &targets.words[i][word].at);
            let before = &one.seen.target[word(wider[i].start).start..word(news[i].start).start];
            let after = &one.seen.target[word(news[i].end - 1).end..word(wider[i].end - 1).end];
            let old = &one.replaced.0[one.old[0].at.start..one.old[one.old.len() - 1].at.end];
            let instead = format!("{before}{old}{after}");
            (targets.slice(i, &wider[i]), instead)
        });
        let forms: Vec<(&str, String)> = forms.collect();
        let mut target = shortest_form(forms.iter().map(|(target, _)| *target), code)?;
        // A capital that only the beginning of a sentence gave it.
        let mut texts_with_places = targets.texts.iter().zip(&targets.words).zip(&wider);
        let only_begins = texts_with_places.all(|((text, words), at)| {
            let before = text[..words[at.start].at.start].trim_end();
            before.is_empty() || before.ends_with(['.', '!', '?', ':'])
        });
        let is_name = target.chars().skip(1).any(char::is_uppercase) || code == "de";
        if only_begins && !is_name && source.starts_with(char::is_lowercase) {
            target = small(&target, code);
        }
        let instead = forms
            .iter()
            .filter(|(form, _)| folded(form) == folded(&target))
            .map(|(_, instead)| instead.as_str());
        let instead = shortest_form(instead, code)?;
        let is_small = target.starts_with(char::is_lowercase);
        if target.contains(is_bracket) {
            return None;
        }
        let one = Suggestion {
            lang: lang.to_string(),
            code: code.to_string(),
            source: in_one_line(&source),
            target: in_one_line(&target),
            instead: in_one_line(&if is_small {
                small(&instead, code)
            } else {
                instead
            }),
            count: group.len(),
        };
        let is_of_use = !matches!(term, Term::Signs(_)) || one.is_found_in(&sources.texts);
        is_of_use.then_some(one)
    }
}

/// A bracket or a quotation mark, which may be one of two.
fn is_bracket(c: char) -> bool {
    matches!(
        c,
        '(' | ')' | '[' | ']' | '{' | '}' | '"' | '“' | '”' | '„' | '«' | '»' | '（' | '）' | '「'
            ..='】' | '《' | '》'
    )
}

/// The sources that are compared, or their translations.
struct Side<'a> {
    language: &'a str,
    texts: Vec<&'a str>,
    words: Vec<Vec<Word>>,
}

impl<'a> Side<'a> {
    fn of(language: &'a str, texts: Vec<&'a str>) -> Self {
        let words = texts.iter().map(|text| words(text)).collect();
        Self {
            language,
            texts,
            words,
        }
    }

    /// What text `i` has at these words.
    fn slice(&self, i: usize, at: &Range<usize>) -> &'a str {
        let words = &self.words[i];
        &self.texts[i][words[at.start].at.start..words[at.end - 1].at.end]
    }

    /// Text `i` without these words.
    fn without(&self, i: usize, at: &Range<usize>) -> String {
        let words = &self.words[i];
        let (before, after) = (words[at.start].at.start, words[at.end - 1].at.end);
        format!("{} {}", &self.texts[i][..before], &self.texts[i][after..])
    }

    /// The words that stand beside a term in every text. `places`: where each
    /// text has it.
    fn beside(&self, places: &[Vec<Range<usize>>], is_left: bool) -> Vec<&Word> {
        let neighbours = |i: usize| -> Vec<&Word> {
            let words = &self.words[i];
            let next = |at: &Range<usize>| {
                let (at, next) = if is_left {
                    (at.start, at.start.checked_sub(1)?)
                } else {
                    (at.end - 1, at.end)
                };
                let (word, next) = (&words[at], words.get(next)?);
                let gap = if is_left {
                    word.at.start - next.at.end
                } else {
                    next.at.start - word.at.end
                };
                // Signs that belong together have nothing between them.
                (gap == 0 || !word.is_sign() && !next.is_sign()).then_some(next)
            };
            places[i].iter().filter_map(next).collect()
        };
        let all: Vec<Vec<&Word>> = (0..self.words.len()).map(neighbours).collect();
        let Some((first, others)) = all.split_first() else {
            return Vec::new();
        };
        let has = |some: &Vec<&Word>, word: &Word| some.iter().any(|w| w.folded == word.folded);
        let mut shared = first.clone();
        shared.retain(|word| others.iter().all(|some| has(some, word)));
        shared
    }

    /// Whether the term is more than what was found at `places`, or less.
    /// `None` if that is in doubt: a small word beside it in every text can
    /// belong to it, as in "in stock". `Some(true)` if the sign before it
    /// does: "お" in "お客様".
    fn is_joined(&self, places: &[Vec<Range<usize>>]) -> Option<bool> {
        let mut is_joined = false;
        // "E-Auto", "S-Bahn"
        let has_hyphen = |(i, places): (usize, &Vec<Range<usize>>)| {
            let (text, words) = (self.texts[i], &self.words[i]);
            places.iter().any(|at| {
                text[..words[at.start].at.start].ends_with('-')
                    || text[words[at.end - 1].at.end..].starts_with('-')
            })
        };
        if places.iter().enumerate().all(has_hyphen) {
            return None;
        }
        for is_left in [true, false] {
            for word in self.beside(places, is_left) {
                let c = word.folded.chars().next()?;
                if !word.is_sign() {
                    if word.is_function() && !word.is_in(OUTSIDE) {
                        return None;
                    }
                } else if is_left && matches!(c, 'お' | 'ご') {
                    is_joined = true;
                } else if matches!(c, 'ぁ'..='ん') {
                    let goes = if is_left {
                        BEFORE_JAPANESE
                    } else {
                        AFTER_JAPANESE
                    };
                    if !goes.contains(c) {
                        return None;
                    }
                } else if ENDS.contains(c) || CHINESE_ENDS.contains(c) && self.language == "zh" {
                    return None;
                }
            }
        }
        Some(is_joined)
    }
}

/// Whether in every text only one side denies something, apart from the term:
/// "abgelehnt" is "not approved", so it isn't "approved".
fn one_side_denies(
    sources: &Side,
    in_sources: &[Range<usize>],
    targets: &Side,
    in_targets: &[Range<usize>],
) -> bool {
    (0..in_sources.len()).all(|i| {
        let count = |side: &Side, at| count_denials(side.language, &side.without(i, at));
        let both = count(sources, &in_sources[i]).zip(count(targets, &in_targets[i]));
        both.is_some_and(|(source, target)| source != target)
    })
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

/// The shortest of several forms, with a small letter if one of them has it:
/// the others begin a sentence.
fn shortest_form<'a>(
    forms: impl Iterator<Item = &'a str> + Clone,
    language: &str,
) -> Option<String> {
    let is_small = |form: &str| form.starts_with(char::is_lowercase);
    let any_is_small = forms.clone().any(is_small);
    let form = forms.min_by_key(|form| (form.chars().count(), !is_small(form), *form))?;
    Some(if any_is_small {
        small(form, language)
    } else {
        form.to_string()
    })
}

/// With a small first letter.
fn small(text: &str, language: &str) -> String {
    let mut chars = text.chars();
    let first = chars.next();
    if language == "tr" && first == Some('I') {
        return "ı".chars().chain(chars).collect();
    }
    let first = first.into_iter().flat_map(char::to_lowercase);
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
fn common_term(sources: &Side) -> Option<Term> {
    let shared = common_words(&sources.words);
    let mut signs = common_signs(sources);
    let term = match (shared.len(), signs.len()) {
        (0, 1) => Term::Signs(signs.pop()?),
        (1.., 0) => {
            let is_term =
                |word: &String| word.chars().count() >= 4 && each(STOP).all(|stop| stop != word);
            // "Die Miete zahlt der Mieter": which of them is it?
            let has_two_forms = |source: &Vec<Word>| {
                shared.iter().any(|term| {
                    let forms = source.iter().map(|word| word.folded.as_str());
                    let forms: HashSet<&str> =
                        forms.filter(|word| is_form_of(word, term)).collect();
                    forms.len() > 1
                })
            };
            if !shared.iter().any(is_term) || sources.words.iter().any(has_two_forms) {
                return None;
            }
            Term::Words(in_order(shared, &sources.words)?)
        }
        _ => return None,
    };
    let places: Vec<_> = sources
        .words
        .iter()
        .map(|words| term.places(words))
        .collect();
    let is_joined = sources.is_joined(&places)?;
    match term {
        Term::Signs(signs) if is_joined => {
            let place = &places[0][0];
            let first = &sources.words[0][place.start.checked_sub(1)?];
            Some(Term::Signs(format!("{}{signs}", first.folded)))
        }
        term => Some(term),
    }
}

/// Several words are one term if they always stand together.
fn in_order(terms: Vec<String>, sources: &[Vec<Word>]) -> Option<Vec<String>> {
    let is_everywhere = |term: &Vec<String>| {
        let mut sources = sources.iter();
        sources.all(|source| !places_of(term, source).is_empty())
    };
    let orders = sources[0].windows(terms.len()).filter_map(|words| {
        let term = |word: &Word| {
            let mut terms = terms.iter();
            terms.find(|term| is_form_of(&word.folded, term)).cloned()
        };
        let order: Vec<String> = words.iter().map(term).collect::<Option<_>>()?;
        terms
            .iter()
            .all(|term| order.contains(term))
            .then_some(order)
    });
    orders.filter(is_everywhere).min()
}

/// The words, in their shortest form, that all sources have.
fn common_words(sources: &[Vec<Word>]) -> Vec<String> {
    let is_said = |word: &&Word| !word.is_sign() && !word.is_function() && !word.has_digit();
    let all = sources.iter().flatten().filter(is_said);
    let all: HashSet<&str> = all.map(|word| word.folded.as_str()).collect();
    let is_everywhere = |term: &str| {
        let mut sources = sources.iter();
        sources.all(|source| source.iter().any(|word| is_form_of(&word.folded, term)))
    };
    // Each source has a form of it, so the first one has.
    let mut shared: Vec<&str> = Vec::new();
    for word in sources.iter().take(1).flatten().filter(is_said) {
        let ends = word.folded.char_indices().rev().map(|(at, _)| at).take(3);
        for end in std::iter::once(word.folded.len()).chain(ends) {
            let term = &word.folded[..end];
            if all.contains(term) && !shared.contains(&term) && is_everywhere(term) {
                shared.push(term);
            }
        }
    }
    let is_shortest = |term: &&str| {
        let mut others = shared.iter();
        !others.any(|other| other.len() < term.len() && is_form_of(term, other))
    };
    let shortest = shared.iter().copied().filter(is_shortest);
    shortest.map(str::to_string).collect()
}

/// The longest rows of two to eight signs that all sources have, if they can
/// be words.
fn common_signs(sources: &Side) -> Vec<String> {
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
    let runs: Vec<Vec<String>> = sources.words.iter().map(runs).collect();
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
    let is_in_doubt = |term: &String| match sources.language {
        "zh" => has_chinese_end(term),
        // A particle or the end of the word: "전문가".
        "ko" => term.chars().count() > 2 && term.ends_with(|c| ENDS.contains(c)),
        _ => false,
    };
    // A polite word that all have says nothing about the correction, but may
    // be what was corrected.
    if shared
        .iter()
        .any(|term| is_stopped(term) || is_in_doubt(term))
    {
        shared.clear();
    }
    shared
}

/// Whether a sign at an end may be a word of its own: "请客户" is no term,
/// "被保险人" is one.
fn has_chinese_end(term: &str) -> bool {
    let is_end = |c: &char| ENDS.contains(*c) || CHINESE_ENDS.contains(*c);
    let first = term.chars().next().filter(is_end);
    let last = term.chars().next_back().filter(is_end);
    let begins = first.is_some_and(|c| !"不会會".contains(c))
        && !each(CHINESE_WORDS).any(|word| term.starts_with(word));
    // "董事会"
    let ends = last.is_some_and(|c| !"会會".contains(c));
    term.chars().count() > 2 && (begins || ends)
}

/// Where the words of a term stand one after the other.
fn places_of(term: &[String], source: &[Word]) -> Vec<Range<usize>> {
    let is_here = |words: &[Word]| {
        let mut both = words.iter().zip(term);
        both.all(|(word, term)| is_form_of(&word.folded, term))
    };
    let places = source.windows(term.len()).enumerate();
    let places = places.filter(|(_, words)| is_here(words));
    places.map(|(at, _)| at..at + term.len()).collect()
}

impl Term {
    /// Where a source has the term.
    fn places(&self, source: &[Word]) -> Vec<Range<usize>> {
        match self {
            Self::Words(term) => places_of(term, source),
            Self::Signs(term) => {
                let length = term.chars().count();
                let is_here = |words: &[Word]| {
                    let signs = words.iter().flat_map(|word| word.folded.chars());
                    signs.eq(term.chars())
                };
                let places = source.windows(length).enumerate();
                let places = places.filter(|(_, words)| is_here(words));
                places.map(|(at, _)| at..at + length).collect()
            }
        }
    }

    fn place(&self, source: &[Word]) -> Option<Range<usize>> {
        self.places(source).into_iter().next()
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
}

// ===================================================================
// What the translations have in common
// ===================================================================

/// Takes in the neighbours that are the same everywhere: of "Kontrol paneli"
/// and "Gösterge paneli" only the first word was replaced.
fn widen(targets: &Side, places: &mut [Range<usize>]) {
    for is_right in [true, false] {
        for _ in 0..8 {
            let neighbour = |(i, at): (usize, &Range<usize>)| {
                let words = &targets.words[i];
                let left = if is_right {
                    at.end - 1
                } else {
                    at.start.checked_sub(1)?
                };
                let (left, right) = (&words[left], words.get(left + 1)?);
                let word = if is_right { right } else { left };
                touch(targets.texts[i], left, right).then_some(word)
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
    let is_said = |word: &&Word| !word.is_function() && !word.is_in(STOP) && !word.has_digit();
    let is_same = |a: &Word, b: &Word| a.folded == b.folded || have_same_stem(&a.folded, &b.folded);
    let mut pairs = words.iter().zip(words.iter().skip(1));
    words.iter().all(is_said) && pairs.all(|(a, b)| is_same(a, b))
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
    let is_shared = |i: usize, (at, word): (usize, &Word)| {
        if !is_said(word) {
            return false;
        }
        if !word.is_sign() {
            if word.letters() < 3 {
                return false;
            }
            // "car" and "cars", "woman" and "women"
            let is_irregular = |other: &Word| {
                IRREGULAR.iter().any(|forms| {
                    let is_form = |word: &Word| forms.split('|').any(|form| form == word.folded);
                    is_form(word) && is_form(other)
                })
            };
            let is_same = |other: &Word| {
                are_alike(&other.folded, &word.folded)
                    || is_irregular(other)
                    || is_near(&other.folded, &word.folded)
            };
            return (0..targets.len()).all(|i| rest(i).any(|(_, other)| is_same(other)));
        }
        // A single sign is in many words. Two are one.
        let next = |i: usize, at: usize| {
            let next = targets[i]
                .get(at + 1)
                .filter(|_| !places[i].contains(&(at + 1)));
            next.filter(|next| next.is_sign() && is_said(next))
        };
        if (0..targets.len()).all(|i| rest(i).any(|(_, other)| other.folded == word.folded)) {
            return true;
        }
        let Some(second) = next(i, at) else {
            return false;
        };
        let has = |i| {
            rest(i).any(|(at, other)| {
                other.folded == word.folded
                    && next(i, at).is_some_and(|other| other.folded == second.folded)
            })
        };
        (0..targets.len()).all(has)
    };
    (0..targets.len()).any(|i| rest(i).any(|word| is_shared(i, word)))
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

/// "city" and "cities", "cena" and "cenę".
fn is_near(a: &str, b: &str) -> bool {
    let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    same >= 3 && a.chars().count().max(b.chars().count()) <= same + 3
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

    #[derive(serde::Deserialize)]
    struct Case {
        /// It begins with the languages: "de-en".
        name: String,
        texts: Vec<[String; 3]>,
        /// Term, translation, and what it replaces.
        suggests: Option<[String; 3]>,
    }

    impl Case {
        fn languages(&self) -> [&str; 2] {
            [&self.name[..2], &self.name[3..5]]
        }

        fn lessons(&self) -> Vec<Lesson> {
            learned(self.languages()[1], &self.texts)
        }
    }

    fn cases() -> Vec<Case> {
        #[derive(serde::Deserialize)]
        struct Cases {
            case: Vec<Case>,
        }
        let files = [
            include_str!("../../tests/corpora/memory/suggest.toml"),
            include_str!("../../tests/corpora/memory/suggest_more.toml"),
        ];
        let files = files.map(|file| toml::from_str::<Cases>(file).unwrap().case);
        files.into_iter().flatten().collect()
    }

    #[test]
    fn repeated_corrections_are_suggested_or_not() {
        let mut wrong = Vec::new();
        for case in cases() {
            let found = suggest(case.languages(), &seen(&case.lessons()), |_| false);
            let found: Vec<_> = found
                .into_iter()
                .map(|one| [one.source, one.target, one.instead])
                .collect();
            if found != Vec::from_iter(case.suggests) {
                wrong.push(format!("{}: {found:?}", case.name));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Every order of up to three, and some of more.
    fn orders<T: Clone>(some: &[T]) -> Vec<Vec<T>> {
        if some.len() > 3 {
            let mut orders: Vec<Vec<T>> = (0..some.len())
                .map(|by| [&some[by..], &some[..by]].concat())
                .collect();
            orders.extend(orders.clone().into_iter().map(|mut order| {
                order.reverse();
                order
            }));
            return orders;
        }
        if some.is_empty() {
            return vec![Vec::new()];
        }
        let each_first = (0..some.len()).flat_map(|at| {
            let rest = [&some[..at], &some[at + 1..]].concat();
            let first = &some[at];
            let orders = orders(&rest).into_iter();
            orders.map(move |rest| [std::slice::from_ref(first), &rest].concat())
        });
        each_first.collect()
    }

    #[test]
    fn the_order_of_the_texts_makes_no_difference() {
        assert_eq!(orders(&[1, 2, 3]).len(), 6);
        for case in cases() {
            let languages = case.languages();
            let lessons = case.lessons();
            let first = suggest(languages, &seen(&lessons), |_| false);
            for texts in orders(&case.texts) {
                let lessons = learned(languages[1], &texts);
                let found = suggest(languages, &seen(&lessons), |_| false);
                assert!(found == first, "{}", case.name);
            }
            // Nor does it inside, where the texts of a group are compared.
            let all = seen(&lessons);
            let texts = Texts {
                languages,
                seen: &all,
                sources: OnceCell::new(),
            };
            for group in groups(&all) {
                let first = Correction::common(&group, &texts);
                for group in orders(&group) {
                    let found = Correction::common(&group, &texts);
                    assert!(found == first, "{}", case.name);
                }
            }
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
