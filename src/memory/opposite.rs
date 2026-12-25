//! Tells whether two similar sentences may say opposite things: "has
//! shipped" and "has not shipped", "the tenant" and "the landlord". They
//! are as similar as two that say the same, and a translation of one would
//! be a harmful example for the other.
//!
//! The words are known for six languages. The rules rather see a difference
//! where there is none: that costs an example, nothing else.

use std::collections::{HashMap, HashSet};

use crate::scan::is_cjk;

use super::opposite_words::{Language, Person, DE, EN, FR, JA, TR, ZH};
use super::words::{each, is_block, plain, push_words};

/// Whether two sentences in `language`, a two-letter code, may say opposite
/// things. Always for a language without a table. It takes 0.2 to 0.3 ms, so
/// ask only about sentences that are similar.
pub fn may_differ(language: &str, a: &str, b: &str) -> bool {
    let Some(table) = table(language) else {
        return true;
    };
    let (a, b) = (Words::of(a), Words::of(b));
    are_opposite(language, table, &a, &b)
        || has_other_party(table, &a, &b)
        || has_other_subject(table, &a, &b)
}

/// The same for two translations of one sentence. "The customer" for "the
/// client" is another word for the same there, and a language without a
/// table doesn't count as a difference.
pub fn contradicts(language: &str, a: &str, b: &str) -> bool {
    table(language).is_some_and(|table| are_opposite(language, table, &Words::of(a), &Words::of(b)))
}

/// How often a text denies something. `None` for a language without a table.
pub(super) fn count_denials(language: &str, text: &str) -> Option<usize> {
    table(language).map(|table| denials(language, table, &Words::of(text)).len())
}

fn table(language: &str) -> Option<&'static Language> {
    match language {
        "en" => Some(&EN),
        "de" => Some(&DE),
        "fr" => Some(&FR),
        "tr" => Some(&TR),
        "zh" => Some(&ZH),
        "ja" => Some(&JA),
        _ => None,
    }
}

fn are_opposite(language: &str, table: &Language, a: &Words, b: &Words) -> bool {
    let (in_a, in_b) = (denials(language, table, a), denials(language, table, b));
    in_a.len() != in_b.len()
        || is_moved(a, b, &in_a, &in_b)
        || has_turned_word(table, a, b)
        || has_other_side(table.pairs, a, b)
        || has_other_persons(table, a, b)
        || are_exchanged(a, b)
        || is_only_switched(a, b)
}

/// "The heating stays on during the holidays", or off. "On" mostly means
/// something else, so this counts only if nothing else is different. No other
/// language of the tables has the two words.
fn is_only_switched(a: &Words, b: &Words) -> bool {
    let on = |words: &Words| words.replace("_off_", "_on_");
    a.text != b.text && on(a) == on(b)
}

/// The words of a text as the tables have them, with a `.` as a word for
/// each mark between clauses.
struct Words {
    text: String,
    /// Which three bytes in a row the text has, as bits by [`bit`]. A table
    /// has 700 to 900 words, and these rule out most of them.
    parts: [u64; 64],
}

impl std::ops::Deref for Words {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl Words {
    fn of(text: &str) -> Self {
        let mut words = String::from("_");
        for clause in plain(text).split(is_mark) {
            let before = words.len();
            push_words(&mut words, clause);
            if words.len() > before {
                words.push_str("._");
            }
        }
        let mut parts = [0; 64];
        for part in words.as_bytes().windows(3) {
            let bit = bit(part);
            parts[bit / 64] |= 1 << (bit % 64);
        }
        Self { text: words, parts }
    }

    /// Where a word of a table is for the first time from `from` on.
    fn place(&self, word: &str, from: usize) -> Option<usize> {
        let may_be_there = word.as_bytes().get(..3).is_none_or(|part| {
            let bit = bit(part);
            self.parts[bit / 64] & (1 << (bit % 64)) != 0
        });
        let rest = if may_be_there { &self.text[from..] } else { "" };
        rest.find(word).map(|at| from + at)
    }

    /// Where the words of a list are, by the place of their first letter.
    /// Two words may share the `_` between them.
    fn places(&self, list: &[&str]) -> Vec<usize> {
        let mut places = Vec::new();
        for word in each(list) {
            let inner = word.len() - word.trim_start_matches('_').len();
            let step = word.trim_end_matches('_').len();
            let mut from = 0;
            while let Some(at) = self.place(word, from) {
                places.push(at + inner);
                from = at + step;
            }
        }
        places.sort_unstable();
        places.dedup();
        places
    }
}

/// A number below 4096 for three bytes.
fn bit(part: &[u8]) -> usize {
    let number = part
        .iter()
        .fold(0_usize, |number, byte| number * 37 + usize::from(*byte));
    number % 4096
}

fn is_mark(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ';' | ':' | '!' | '?' | '\n' | '。' | '、' | '…' | '—'
    )
}

/// Where a text denies something.
fn denials(language: &str, table: &Language, words: &Words) -> Vec<usize> {
    let mut found = words.places(table.denials);
    match language {
        "tr" => {
            let mut at = 0;
            for word in words.split('_') {
                if is_denied_in_turkish(word) {
                    found.push(at);
                }
                at += word.len() + 1;
            }
        }
        "fr" => {
            // "ne" and its other half are one, and either may be missing.
            let first = words.places(&["_ne_|_n_"]);
            let second = words.places(&["_pas_|_jamais_|_aucun|_rien_|_ni_|_point_"]);
            found.extend(if first.len() >= second.len() {
                first
            } else {
                second
            });
        }
        "ja" => {
            // "読まずに", but not "まず" and "必ず".
            let endings = words.match_indices('ず').filter(|(at, zu)| {
                let before = words[..*at].chars().next_back();
                let after = &words[at + zu.len()..];
                before.is_some_and(|c| is_cjk(c) && !"必まはい".contains(c))
                    && after.starts_with(['に', '_'])
            });
            found.extend(endings.map(|(at, _)| at));
        }
        _ => {}
    }
    let harmless = each(table.harmless).flat_map(|phrase| words.match_indices(phrase));
    let harmless: Vec<_> = harmless.map(|(at, phrase)| at..at + phrase.len()).collect();
    found.retain(|at| !harmless.iter().any(|phrase| phrase.contains(at)));
    found.sort_unstable();
    found.dedup();
    found
}

/// "onaylanmadı", "yapmayın", "paylaşamazsınız": "-ma" or "-me" and an
/// ending that seldom follows a stem which happens to end like this.
fn is_denied_in_turkish(word: &str) -> bool {
    const OTHERS: &[&str] = &[
        "tamam", "komedi", "firma", "sinema", "klima", "elma", "namaz", "zaman", "drama",
    ];
    /// What follows may be anything.
    const BEGINNINGS: &[&str] = &[
        "z", "di", "yan", "yen", "yac", "yec", "yar", "yer", "yal", "yel", "ma", "me", "mis",
        "yiz", "yayim", "yeyim",
    ];
    const ENDINGS: &[&str] = &[
        "", "dan", "den", "yin", "yiniz", "yip", "m", "sin", "sinlar", "sinler", "sa", "se", "sak",
        "sek", "sam", "sem", "san", "sen", "saniz", "seniz", "salar", "seler", "saydi", "seydi",
    ];
    if OTHERS.iter().any(|other| word.starts_with(other)) {
        return false;
    }
    let places = word.match_indices("ma").chain(word.match_indices("me"));
    let mut endings = places
        .filter(|(at, _)| *at > 0)
        .map(|(at, ma)| &word[at + ma.len()..]);
    let is_denial = |ending: &str| {
        BEGINNINGS.iter().any(|begin| ending.starts_with(begin))
            || !ending.is_empty() && ENDINGS.contains(&ending)
    };
    endings.any(is_denial) || word.contains("miyor") || word.contains("muyor")
}

/// Whether the same number of denials stands in other places: "must pay but
/// can't cancel" and "can't pay but must cancel".
fn is_moved(a: &str, b: &str, in_a: &[usize], in_b: &[usize]) -> bool {
    if in_a.is_empty() {
        return false;
    }
    // How many denials stand before each word, for each time it occurs.
    let before = |words: &str, denials: &[usize]| {
        let mut before: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, word) in tokens(words).into_iter().filter(|(_, word)| is_said(word)) {
            let count = denials.iter().filter(|denial| **denial < at).count();
            before.entry(word.to_string()).or_default().push(count);
        }
        before
    };
    let (a, b) = (before(a, in_a), before(b, in_b));
    a.iter().any(|(word, counts)| {
        let others = b.get(word).filter(|others| others.len() == counts.len());
        others.is_some_and(|others| others != counts)
    })
}

/// Words that stand anywhere in a sentence and mean the same there.
const FREE: &[&str] = &[
    "unfortunately|sorry|sadly|today|tomorrow|yesterday|currently|please|your|this|that|with|also",
    "leider|bedauerlicherweise|heute|morgen|gestern|derzeit|aktuell|bitte|auch",
    "ihre|ihren|ihrer|ihrem|diese|dieser|dieses",
    "malheureusement|aujourd|demain|hier|actuellement|votre|cette|aussi|toutefois",
    "maalesef|bugun|yarin|suanda|lutfen|sizin|icin",
    "您|你|的|我|们|們|请|請|在|是|了|今|天|本|日",
];

/// How many words of a sentence are compared by their places.
const WORDS: usize = 400;

/// The words and single signs of a sentence with their places.
fn tokens(words: &str) -> Vec<(usize, &str)> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(c) = words[at..].chars().next() {
        let rest = &words[at..];
        let end = rest.find(|c| c == '_' || is_block(c)).unwrap_or(rest.len());
        let end = if is_block(c) { c.len_utf8() } else { end };
        if end > 0 {
            tokens.push((at, &rest[..end]));
        }
        at += end.max(1);
    }
    tokens.truncate(WORDS);
    tokens
}

/// Whether a word says something wherever it stands: one of four letters or
/// more, or a sign that isn't hiragana.
fn is_said(word: &str) -> bool {
    let is_sign = |c: char| is_sign(c) || matches!(c, 'ァ'..='ヶ');
    (word.chars().count() >= 4 || word.starts_with(is_sign)) && each(FREE).all(|free| free != word)
}

/// A Chinese character, which hiragana and katakana aren't.
fn is_sign(c: char) -> bool {
    is_cjk(c) && !matches!(c, 'ぁ'..='ヿ')
}

/// Whether one has a word that the other has only turned around: "locked"
/// and "unlocked", "einschalten" and "ausschalten".
fn has_turned_word(table: &Language, a: &str, b: &str) -> bool {
    let set = |words: &str| -> HashSet<String> { words.split('_').map(str::to_string).collect() };
    let (a, b) = (set(a), set(b));
    let swap = |word: &str, from: &str, to: &str| {
        let rest = word.strip_prefix(from).filter(|rest| rest.len() >= 3);
        rest.map(|rest| format!("{to}{rest}"))
    };
    let turned = |from: &HashSet<String>, to: &HashSet<String>| {
        let only = from.difference(to).filter(|word| word.chars().count() >= 3);
        only.into_iter().any(|word| {
            let mut denied = table
                .prefixes
                .iter()
                .map(|prefix| format!("{prefix}{word}"));
            let mut without = table
                .suffixes
                .iter()
                .map(|suffix| format!("{word}{suffix}"));
            let mut swapped = table
                .turned
                .iter()
                .filter_map(|(one, other)| swap(word, one, other));
            denied.any(|word| to.contains(&word))
                || without.any(|word| to.contains(&word))
                || swapped.any(|word| to.contains(&word))
        })
    };
    turned(&a, &b) || turned(&b, &a)
}

/// Whether someone else acts, or the same ones in other roles: "the nurse
/// informs the family".
fn has_other_party(table: &Language, a: &Words, b: &Words) -> bool {
    let (a, b) = (parties(table, a), parties(table, b));
    let has_new = |from: &[&str], to: &[&str]| to.iter().any(|party| !from.contains(party));
    let (more, less) = (has_new(&a, &b), has_new(&b, &a));
    more && less || !more && !less && a != b
}

/// The people and organizations of a text, by their first places.
/// "employees" is found by "employee".
fn parties<'a>(table: &Language, words: &'a Words) -> Vec<&'a str> {
    let place = |party: &str| {
        let at = words.place(party, 0)?;
        Some((at, &words[at..at + party.len()]))
    };
    let mut found: Vec<(usize, &str)> = each(table.parties).filter_map(place).collect();
    // "店員" and "学芸員" without a list of all: the last sign and the one
    // before.
    let signs: Vec<(usize, char)> = words.char_indices().collect();
    for two in signs.windows(2) {
        let ((at, before), (last, sign)) = (two[0], two[1]);
        let word = &words[at..last + sign.len_utf8()];
        if table.person_signs.contains(sign)
            && is_sign(before)
            && words.find(word) == Some(at)
            && each(table.no_persons).all(|other| other != word)
        {
            found.push((at, word));
        }
    }
    found.sort_unstable();
    found.dedup();
    found.into_iter().map(|(_, party)| party).collect()
}

/// Whether another one acts or owns: "you owe us" and "we owe you", "my
/// brother" and "your brother".
fn has_other_persons(table: &Language, a: &Words, b: &Words) -> bool {
    struct Found {
        acts: bool,
        is_acted_on: bool,
        owns: bool,
        first: Option<usize>,
    }
    let find = |words: &Words, person: &Person| {
        let first = |list: &str| {
            let places = (!list.is_empty()).then(|| words.places(&[list]));
            places.unwrap_or_default().first().copied()
        };
        let (acts, is_acted_on) = (first(person.acts), first(person.is_acted_on));
        let owns = first(person.owns);
        Found {
            acts: acts.is_some(),
            is_acted_on: is_acted_on.is_some(),
            owns: owns.is_some(),
            first: [acts, is_acted_on, owns, first(person.any)]
                .into_iter()
                .flatten()
                .min(),
        }
    };
    let in_a = table.persons.each_ref().map(|person| find(a, person));
    let in_b = table.persons.each_ref().map(|person| find(b, person));

    let is_reversed = in_a.iter().zip(&in_b).any(|(a, b)| {
        let only_acts = |found: &Found| found.acts && !found.is_acted_on;
        let only_acted_on = |found: &Found| found.is_acted_on && !found.acts;
        only_acts(a) && only_acted_on(b) || only_acted_on(a) && only_acts(b)
    });
    let has_forms = table.persons.iter().any(|person| !person.acts.is_empty());
    let pairs = [(0, 1), (0, 2), (1, 2)];
    let is_another_owner = pairs.iter().any(|(x, y)| {
        let gives_way = |from: &[Found; 3], to: &[Found; 3], x: usize, y: usize| {
            from[x].owns && !to[x].owns && to[y].owns && !from[y].owns
        };
        gives_way(&in_a, &in_b, *x, *y) || gives_way(&in_b, &in_a, *x, *y)
    });
    let is_another = pairs.iter().any(|(x, y)| {
        match (
            in_a[*x].first,
            in_a[*y].first,
            in_b[*x].first,
            in_b[*y].first,
        ) {
            (Some(_), None, None, Some(_)) | (None, Some(_), Some(_), None) => true,
            (Some(a_x), Some(a_y), Some(b_x), Some(b_y)) => {
                !has_forms && (a_x < a_y) != (b_x < b_y)
            }
            _ => false,
        }
    });
    is_reversed || is_another_owner || is_another
}

/// Whether a clause begins with an article and another noun: "The band
/// pays", "The venue pays".
fn has_other_subject(table: &Language, a: &str, b: &str) -> bool {
    fn subjects<'a>(table: &Language, words: &'a str) -> Vec<&'a str> {
        let noun = |clause: &'a str| {
            let (article, rest) = clause.trim_start_matches('_').split_once('_')?;
            let is_article = each(table.articles).any(|word| word == article);
            is_article.then(|| rest.split('_').next()).flatten()
        };
        words.split("_.").filter_map(noun).collect()
    }
    let (a, b) = (subjects(table, a), subjects(table, b));
    let has_new = |from: &[&str], to: &[&str]| {
        let is_new = |noun: &&str| !from.iter().any(|other| are_forms(noun, other));
        to.iter().any(is_new)
    };
    has_new(&a, &b) && has_new(&b, &a)
}

/// Whether two words have the same beginning: "room" and "rooms".
fn are_forms(a: &str, b: &str) -> bool {
    a == b || a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count() >= 4
}

/// Whether two words stand in each other's place: "The referee apologised
/// to the coach" and "The coach apologised to the referee".
fn are_exchanged(a: &str, b: &str) -> bool {
    let only_words =
        |words| -> Vec<&str> { tokens(words).into_iter().map(|(_, word)| word).collect() };
    let (a, b) = (only_words(a), only_words(b));
    // Where a text has a word, if only once.
    fn place(words: &[&str], word: &str) -> Option<usize> {
        let mut places = (0..words.len()).filter(|i| are_forms(words[*i], word));
        places.next().filter(|_| places.next().is_none())
    }
    let said = a.iter().filter(|word| is_said(word));
    let both: Vec<_> = said
        .filter_map(|word| Some((place(&a, word)?, place(&b, word)?)))
        .collect();
    let is_same_place = |i: usize, k: usize| {
        let before = |words: &[&str], i: usize| i.checked_sub(1).map(|i| words[i].to_string());
        before(&a, i) == before(&b, k) || a.get(i + 1) == b.get(k + 1)
    };
    both.iter().enumerate().any(|(n, (i, k))| {
        let mut later = both[n + 1..].iter();
        // Next to each other they only change their order: "gern jederzeit".
        later.any(|(j, l)| i + 1 < *j && l < k && is_same_place(*i, *l) && is_same_place(*j, *k))
    })
}

/// Whether one side of a pair gave way to the other, or both stand in
/// another order: "the tenant pays the landlord".
fn has_other_side(pairs: &[(&str, &str)], a: &Words, b: &Words) -> bool {
    pairs.iter().any(|(one, other)| {
        let sides = |words: &Words| -> Vec<bool> {
            let one = words.places(&[one]).into_iter().map(|at| (at, false));
            let other = words.places(&[other]).into_iter().map(|at| (at, true));
            let mut sides: Vec<(usize, bool)> = one.chain(other).collect();
            sides.sort_unstable();
            sides.into_iter().map(|(_, side)| side).collect()
        };
        let (a, b) = (sides(a), sides(b));
        let count = |sides: &[bool], side: bool| sides.iter().filter(|s| **s == side).count();
        let (one_a, one_b) = (count(&a, false), count(&b, false));
        let (other_a, other_b) = (count(&a, true), count(&b, true));
        one_a > one_b && other_a < other_b
            || one_a < one_b && other_a > other_b
            || one_a == one_b && other_a == other_b && a != b
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::corpus;

    #[test]
    fn opposites_are_told_from_variants() {
        let tables = corpus::pairs(include_str!("../../tests/corpora/memory/opposite.toml"));
        for (table, differ) in [
            ("opposite", true),
            ("missed", false),
            ("same", false),
            ("skipped", true),
        ] {
            for (language, [a, b]) in &tables[table] {
                for (a, b) in [(a, b), (b, a)] {
                    let found = may_differ(language, a, b);
                    assert_eq!(found, differ, "[{table}] {language}: {a} | {b}");
                }
            }
        }
        assert!(tables["missed"].len() * 20 <= tables["opposite"].len());
        assert!(tables["skipped"].len() * 20 <= tables["same"].len());
    }

    #[test]
    fn a_language_without_a_table_gets_no_examples() {
        let text = "Tu pedido llega el viernes.";
        assert!(may_differ("es", text, text));
        assert!(may_differ("", text, text));
        assert!(may_differ("EN", text, text));
        assert!(!may_differ("en", text, text));
    }

    #[test]
    fn a_denial_is_found_however_it_is_written() {
        for (language, a, b) in [
            ("en", "It can't wait.", "It can’t wait."),
            ("en", "It cannot wait.", "IT CAN NOT WAIT"),
            ("tr", "Bu geçerli değil.", "BU GEÇERLİ DEĞİL."),
            ("fr", "Ce n'est pas prêt.", "C'est pas prêt."),
            ("ja", "まだ届いていません。", "まだ届いてない。"),
        ] {
            assert!(!may_differ(language, a, b), "{a} | {b}");
        }
    }

    #[test]
    fn turkish_words_that_only_look_denied_are_not() {
        for word in [
            "tamamdan", "firmadan", "sinemaya", "zamanda", "elmadan", "ma", "me", "",
        ] {
            assert!(!is_denied_in_turkish(word), "{word}");
        }
        for word in [
            "gelmedi",
            "yapmayin",
            "paylasamazsiniz",
            "calismiyor",
            "onaylanmamis",
        ] {
            assert!(is_denied_in_turkish(word), "{word}");
        }
    }

    #[test]
    fn word_lists_are_written_as_the_text_is_read() {
        for table in [&EN, &DE, &FR, &TR, &ZH, &JA] {
            let sides = table.pairs.iter().flat_map(|(one, other)| [*one, *other]);
            let lists = [table.denials, table.harmless, table.parties].concat();
            for word in each(&lists).chain(sides.flat_map(|side| side.split('|'))) {
                let mut read = String::from("_");
                push_words(&mut read, &plain(word).replace("_._", "_"));
                let written = format!("_{}_", word.replace("_._", "_").trim_matches('_'));
                assert_eq!(read, written, "{word:?}");
            }
        }
        for word in each(FREE) {
            let mut read = String::new();
            push_words(&mut read, &plain(word));
            assert_eq!(read, format!("{word}_"));
        }
    }

    /// A word on both sides would hide a difference.
    #[test]
    fn no_word_is_its_own_opposite() {
        for table in [&EN, &DE, &FR, &TR, &ZH, &JA] {
            for (one, other) in table.pairs {
                let both = one
                    .split('|')
                    .find(|word| other.split('|').any(|o| o == *word));
                assert_eq!(both, None);
            }
        }
    }

    #[test]
    fn odd_texts_are_read_without_harm() {
        let texts = corpus::odd_texts();
        for (a, b) in texts.iter().zip(texts.iter().skip(1)).step_by(5) {
            for language in ["en", "de", "fr", "tr", "zh", "ja"] {
                assert_eq!(may_differ(language, a, b), may_differ(language, b, a));
                assert!(!may_differ(language, a, a));
            }
        }
    }
}
