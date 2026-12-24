//! What the words of a link show.
//!
//! A reader takes an address among them for the place where the link leads.
//! There are too many ways to write something that looks like one, so none of
//! them is looked for: a word may be new only if it has nothing but letters
//! and digits, like `21st`, or is one of the few others that can't be a part
//! of an address: `Q&A`, `U.S.`, `Name:Anna`

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use crate::scan::{is_cjk, is_unspaced, shows_nothing};

/// Words of the links of a line, each with its link. A part of a word is
/// enough: `<1>a</1>.example`.
#[derive(Debug, Default)]
pub(super) struct WordsOfLinks {
    /// Those that could be an address, or a part of one.
    odd: Vec<(Arc<str>, String)>,
    /// The numbers in the others.
    numbers: Vec<(Arc<str>, String)>,
}

impl WordsOfLinks {
    /// The places of the links are given in order.
    pub(super) fn read(line: &str, links: &[(Range<usize>, Arc<str>)]) -> Self {
        let mut found = Self::default();
        if links.is_empty() {
            return found;
        }
        let mut from = 0;
        for word in odd_words(line) {
            while links.get(from).is_some_and(|(at, _)| at.end <= word.start) {
                from += 1;
            }
            // What each link has of the word
            let mut parts: BTreeMap<&Arc<str>, String> = BTreeMap::new();
            for (at, link) in links[from..]
                .iter()
                .take_while(|(at, _)| at.start < word.end)
            {
                let part = at.start.max(word.start)..at.end.min(word.end);
                parts.entry(link).or_default().push_str(&line[part]);
            }
            let first = links[from..].first().map_or(0, |(at, _)| at.start);
            let first = first.saturating_sub(word.start).min(word.len());
            let word = &line[word];
            let is_note = is_letters_and_notes(word, first, parts.values());
            let is_harmless = is_harmless(word);
            for (link, part) in &parts {
                if is_harmless && !is_phone(link) {
                    let numbers = part.split(|c: char| !c.is_ascii_digit());
                    let numbers = numbers.filter(|number| !number.is_empty());
                    let numbers = numbers.map(|number| ((*link).clone(), number.to_string()));
                    found.numbers.extend(numbers);
                    continue;
                }
                let shown = if is_note {
                    part.trim_matches(is_bracket).to_string()
                } else {
                    number(word).unwrap_or_else(|| word.to_string())
                };
                found.odd.push(((*link).clone(), shown));
            }
        }
        found.odd.sort();
        found.odd.dedup();
        found
    }

    /// Whether a reply may have these words where the source has `others`: the
    /// same odd ones, and no number that belongs to another link. A footnote
    /// is odd or not, depending on the word that it stands at.
    pub(super) fn fit(&self, others: &Self) -> bool {
        let has_all = |a: &Self, b: &Self| {
            let mut odd = b.odd.iter();
            odd.all(|word| a.odd.contains(word) || a.numbers.contains(word))
        };
        let is_of_other = |(_, number): &(Arc<str>, String)| {
            others.numbers.iter().any(|(_, other)| other == number)
        };
        let is_exchanged = |number| !others.numbers.contains(number) && is_of_other(number);
        has_all(self, others) && has_all(others, self) && !self.numbers.iter().any(is_exchanged)
    }
}

/// Whether nobody can read an address in a word that isn't only letters.
fn is_harmless(word: &str) -> bool {
    let is_simple = |c: char| is_of_word(c) || c.is_ascii_digit();
    let is_one_letter = |part: &str| {
        part.chars().count() == 1 && part.contains(is_letter) && !part.contains(is_digraph)
    };
    // `U.S.-China`
    let is_short_form = |part: &str| {
        let letters = part.strip_suffix('.').unwrap_or(part);
        !letters.contains(is_dense) && letters.split('.').all(is_one_letter)
    };
    let is_part = |part: &str| part.chars().all(is_simple) || is_short_form(part);
    let is_joined =
        |at: usize| word[..at].ends_with(is_letter) && word[at + 1..].starts_with(is_letter);
    // `$40` and `50%`
    let word = word.trim_matches(is_unit);
    word == "&"
        || is_pair(word)
        || word.split(['&', '-']).all(is_part)
            && word.match_indices('&').all(|(at, _)| is_joined(at))
}

/// What stands in front of the colon of an address.
const SCHEMES: &[&str] = &[
    "http",
    "https",
    "ws",
    "wss",
    "ftp",
    "ftps",
    "sftp",
    "ssh",
    "file",
    "data",
    "blob",
    "javascript",
    "vbscript",
    "mailto",
    "tel",
    "callto",
    "sms",
    "skype",
    "whatsapp",
    "tg",
];

/// Two words with a colon between them, such as `Nutzer:innen`, or a heading
/// without a space after it.
fn is_pair(word: &str) -> bool {
    let Some((before, after)) = word.split_once([':', '：']) else {
        return false;
    };
    let is_plain = |part: &str| {
        part.starts_with(is_letter)
            && part.ends_with(|c| is_letter(c) || is_combining(c))
            && part.chars().all(|c| is_of_word(c) && !shows_nothing(c))
    };
    // Other alphabets have letters that look like those of a scheme, and an
    // accent is easy to miss.
    let is_latin = |c: char| matches!(c, 'A'..='\u{24f}' | '\u{1e00}'..='\u{1eff}');
    let mut letters = word.chars().filter(|c| is_foreign(*c)).map(narrow);
    let is_mixed = letters.clone().any(is_latin) && !letters.all(is_latin);
    let last = simple(before);
    let last = last.rsplit(|c| !is_foreign(c)).next().unwrap_or_default();
    let last: Vec<char> = last.chars().collect();
    let is_scheme = |known: &&str| {
        let is_like = |(a, b): (char, &char)| a == *b || !b.is_ascii() && is_latin(*b);
        known.len() == last.len() && known.chars().zip(&last).all(is_like)
    };
    is_plain(before)
        && is_plain(after)
        && !is_mixed
        && !SCHEMES.iter().any(is_scheme)
        && !ONLY_ENDINGS.contains(&simple(after).as_str())
}

/// In small letters of the usual width, without the marks above and below.
fn simple(word: &str) -> String {
    let letters = word.chars().filter(|c| !is_combining(*c));
    letters.flat_map(|c| narrow(c).to_lowercase()).collect()
}

/// Its words may be the number.
fn is_phone(link: &str) -> bool {
    let scheme = link.split(':').next();
    scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("tel"))
}

/// Whether a word has at most letters outside of its links, and only digits
/// and brackets in them, like a footnote: `word<1>[4]</1>`. If it ends with
/// one in brackets, the word before may have its punctuation: `word.[4]`.
/// The first link begins at `first`.
fn is_letters_and_notes<'a>(
    word: &str,
    first: usize,
    mut parts: impl Iterator<Item = &'a String> + Clone,
) -> bool {
    let is_note = |c: char| c.is_ascii_digit() || is_bracket(c);
    let (before, rest) = word.split_at(first);
    let in_links: usize = parts.clone().map(String::len).sum();
    let before = if in_links == rest.len() && rest.starts_with(is_bracket) {
        before.trim_end_matches(is_punctuation)
    } else {
        before
    };
    // None of the characters of a note is a letter, so these are outside.
    let letters = rest.chars().filter(|c| is_of_word(*c));
    before.chars().all(is_of_word)
        && parts.all(|part| part.chars().all(is_note))
        && in_links + letters.map(char::len_utf8).sum::<usize>() == rest.len()
}

/// A number in the way that all languages have in common: `1,234` and `1.234`
/// are the same here, `$40` and `40 $` too. More than two marks could make an
/// IP address out of a list.
fn number(word: &str) -> Option<String> {
    let number = word.trim_matches(|c| is_unit(c) || is_narrow_space(c));
    let groups = number.split(['.', ',', ':']);
    let is_number = groups.clone().count() <= 3
        && groups
            .into_iter()
            .all(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
    is_number.then(|| number.replace([',', ':'], "."))
}

/// The words of a line that aren't only letters, without the punctuation
/// around them. Where a script has no spaces, a word ends at the next Latin
/// letter, digit or mark.
fn odd_words(line: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut add = |range: Range<usize>| {
        let is_around = |c| is_punctuation(c) || is_narrow_space(c);
        let word = line[range.clone()].trim_end_matches(is_around);
        let inside = word.trim_start_matches(is_around);
        if !inside.chars().all(is_of_word) && !inside.chars().all(is_unit) {
            let end = range.start + word.len();
            words.push(end - inside.len()..end);
        }
    };
    let mut start = 0;
    let mut before = None;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let after = chars.peek().map(|(_, c)| *c);
        let is_mark = if matches!(c, '．' | '。' | '｡') {
            !is_dot(&line[start..at], &line[at + c.len_utf8()..])
        } else {
            is_cjk_mark(c) && [before, after].into_iter().flatten().any(is_dense)
        };
        if is_gap(c) || is_mark || is_never_in_address(c) {
            add(start..at);
            start = at + c.len_utf8();
        } else if before.is_some_and(|before| changes_script(before, c)) {
            add(start..at);
            start = at;
        }
        before = Some(c);
    }
    add(start..line.len());
    words
}

/// Common endings of addresses. With a capital letter other words aren't one.
const ENDINGS: &[&str] = &[
    "app", "art", "asia", "bank", "bid", "blog", "care", "cash", "chat", "click", "cloud", "club",
    "company", "credit", "dev", "digital", "email", "finance", "fun", "global", "group", "help",
    "icu", "info", "int", "life", "link", "live", "loan", "media", "mil", "mobi", "money", "name",
    "news", "online", "page", "pay", "pro", "services", "shop", "site", "space", "store",
    "support", "tech", "top", "vip", "web", "website", "wiki", "win", "work", "world", "zip",
];
/// Those that no sentence begins with.
const ONLY_ENDINGS: &[&str] = &[
    "com", "net", "org", "edu", "gov", "biz", "xyz", "cn", "jp", "kr", "tw", "hk",
];

/// Whether `。` between these can be the dot of an address, which browsers
/// take it for, and not the end of a sentence: `银行。com`, but not
/// `这里。PDF格式` and `こちら。3月`.
fn is_dot(before: &str, after: &str) -> bool {
    let is_seen = |c: &char| is_gap(*c) || !shows_nothing(*c);
    let last = before.chars().rev().find(is_seen);
    let is_after_foreign = last.is_some_and(|c| c.is_numeric() || is_foreign(c));
    let after = after.trim_start_matches(['.', '．', '。', '｡']);
    let mut after = after.chars().filter(is_seen).map(narrow).peekable();
    let Some(&next) = after.peek() else {
        return false;
    };
    if next.is_numeric() {
        return is_after_foreign;
    }
    if !is_foreign(next) {
        return !is_dense(next) && !is_gap(next) && !is_punctuation(next);
    }
    let mut word = String::new();
    while let Some(c) = after.next_if(|c| is_foreign(*c) || is_combining(*c)) {
        word.push(c);
    }
    let lower = word.to_lowercase();
    let next = after.next();
    // Letters of other alphabets look like those of `com`.
    if !word.is_ascii() || ONLY_ENDINGS.contains(&&*lower) || lower == "xn" && next == Some('-') {
        return true;
    }
    // Every two letters can be a country.
    let is_ending = word.len() == 2 && lower != "ok" || ENDINGS.contains(&&*lower);
    match next {
        Some(c) if is_dense(c) => is_ending && is_after_foreign,
        Some(c) if c.is_numeric() || is_of_word(c) => false,
        _ => is_ending || word.len() > 2 && lower == word,
    }
}

/// A letter of a script that is written with spaces.
fn is_foreign(c: char) -> bool {
    c.is_alphabetic() && !is_dense(c)
}

/// The usual form of a wide letter or digit.
fn narrow(c: char) -> char {
    let ascii = u32::from(c).wrapping_sub(0xfee0);
    let ascii = char::from_u32(ascii).filter(char::is_ascii_alphanumeric);
    ascii.unwrap_or(c)
}

/// Between a letter of a script written without spaces, or with none around
/// foreign words, and another letter or a digit.
fn changes_script(before: char, after: char) -> bool {
    is_dense(before) != is_dense(after) && before.is_alphanumeric() && after.is_alphanumeric()
}

/// White space that a reader sees as such.
fn is_gap(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{a0}' | '\u{3000}')
        || matches!(c, '\u{2000}'..='\u{2005}' | '\u{2007}')
}

/// White space as wide as a hair, or not much wider: with it, `a . b` looks
/// like `a.b`.
fn is_narrow_space(c: char) -> bool {
    matches!(
        c,
        '\u{2006}' | '\u{2008}'..='\u{200a}' | '\u{202f}' | '\u{205f}'
    )
}

/// `%` and the signs of currencies.
fn is_unit(c: char) -> bool {
    matches!(c, '%' | '$' | '¢'..='¥' | '฿' | '\u{20a0}'..='\u{20cf}' | '￠' | '￡' | '￥' | '￦')
}

fn is_bracket(c: char) -> bool {
    matches!(c, '(' | ')' | '[' | ']')
}

/// Korean has spaces, but its endings follow a foreign word or a number
/// without one.
fn is_dense(c: char) -> bool {
    (is_cjk(c) || is_unspaced(c)) && c.is_alphabetic()
}

/// What may stand in any word. Everything unknown may not. Of what can't be
/// seen, only the soft hyphen and the joiners of Persian and Indian words do.
fn is_of_word(c: char) -> bool {
    let is_hyphen = matches!(c, '-' | '\u{2010}' | '\u{2011}' | '\u{5be}');
    let is_apostrophe = matches!(
        c,
        '\'' | '\u{2019}' | '\u{2bb}' | '\u{2bc}' | '\u{5f3}' | '\u{5f4}'
    );
    let is_unseen = matches!(c, '\u{ad}' | '\u{200c}' | '\u{200d}');
    is_letter(c) || is_hyphen || is_apostrophe || is_unseen || is_combining(c)
}

/// A letter of one of the larger scripts. Some of the others have letters
/// that look exactly like a dot or a slash, such as Lisu.
fn is_letter(c: char) -> bool {
    c.is_alphabetic()
        && matches!(c,
            // Latin without the signs for clicks
            'A'..='\u{1bf}' | '\u{1c4}'..='\u{24f}' | '\u{1e00}'..='\u{1eff}'
            // Greek, Cyrillic, Armenian, Georgian
            | '\u{370}'..='\u{52f}' | '\u{1f00}'..='\u{1fff}' | '\u{531}'..='\u{588}'
            | '\u{10a0}'..='\u{10ff}' | '\u{1c90}'..='\u{1cbf}'
            // Hebrew, Arabic, India and Sri Lanka
            | '\u{5b0}'..='\u{6ff}' | '\u{750}'..='\u{77f}' | '\u{900}'..='\u{dff}'
            // Thai, Lao, Burmese, Ethiopic, Khmer, Mongolian
            | '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1200}'..='\u{137f}'
            | '\u{1780}'..='\u{17ff}' | '\u{1820}'..='\u{18aa}'
            // Chinese, Japanese, Korean, and the wide and narrow forms
            | '\u{3005}'..='\u{3007}' | '\u{3041}'..='\u{30ff}' | '\u{3105}'..='\u{312f}'
            | '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7a3}' | '\u{f900}'..='\u{faff}'
            | '\u{ff21}'..='\u{ff9f}' | '\u{20000}'..='\u{3ffff}')
}

/// One character that looks like two letters, as in `x.ǳ`.
fn is_digraph(c: char) -> bool {
    matches!(c, 'Ĳ' | 'ĳ' | 'Ǆ'..='ǌ' | 'Ǳ'..='ǳ' | 'ȸ' | 'ȹ')
}

/// The combining marks of the larger scripts that Unicode doesn't count as
/// alphabetic.
fn is_combining(c: char) -> bool {
    matches!(c,
        // Latin, Greek and Cyrillic, without the joiner that nobody sees and
        // the strokes that look like a slash.
        '\u{300}'..='\u{333}' | '\u{339}'..='\u{34e}' | '\u{350}'..='\u{362}' | '\u{483}'..='\u{487}'
        // Hebrew and Arabic
        | '\u{591}'..='\u{5af}' | '\u{658}' | '\u{6df}'..='\u{6e0}' | '\u{6ea}'..='\u{6ec}'
        // India and Sri Lanka
        | '\u{93c}' | '\u{94d}' | '\u{951}'..='\u{954}' | '\u{9bc}' | '\u{9cd}' | '\u{9fe}'
        | '\u{a3c}' | '\u{a4d}' | '\u{abc}' | '\u{acd}' | '\u{afd}'..='\u{aff}'
        | '\u{b3c}' | '\u{b4d}' | '\u{b55}' | '\u{bcd}' | '\u{c3c}' | '\u{c4d}'
        | '\u{cbc}' | '\u{ccd}' | '\u{d3b}'..='\u{d3c}' | '\u{d4d}' | '\u{dca}'
        // Thai, Lao, Burmese and Khmer
        | '\u{e47}'..='\u{e4e}' | '\u{eba}' | '\u{ec8}'..='\u{ece}'
        | '\u{1037}' | '\u{1039}'..='\u{103a}' | '\u{17c9}'..='\u{17d3}' | '\u{17dd}'
        // Japanese
        | '\u{3099}'..='\u{309a}')
}

/// Punctuation that stands before or after a word. `/`, `@` and the like
/// don't.
fn is_punctuation(c: char) -> bool {
    is_cjk_mark(c)
        || matches!(c,
            '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}'
            | '¡' | '¿' | '«' | '»' | '‹' | '›' | '·' | '…'
            // Dashes and quotation marks
            | '\u{2012}'..='\u{2015}' | '\u{2018}'..='\u{201f}'
            // Hebrew, Arabic and Indian
            | '\u{5c3}' | '\u{60c}' | '\u{61b}' | '\u{61f}' | '\u{6d4}'
            | '\u{964}' | '\u{965}')
}

/// Chinese and Japanese commas and brackets, `！`, `；` and `？`.
fn is_never_in_address(c: char) -> bool {
    matches!(c, '\u{3001}' | '\u{3008}'..='\u{3011}' | '\u{3014}'..='\u{301b}'
        | '\u{ff01}' | '\u{ff08}' | '\u{ff09}' | '\u{ff0c}' | '\u{ff1b}' | '\u{ff1f}')
}

/// Chinese and Japanese punctuation, and the wide forms of ASCII's. `／` and
/// `＠` never stand around a word, as in ASCII.
fn is_cjk_mark(c: char) -> bool {
    matches!(c, '\u{3001}'..='\u{303f}' | '\u{30a0}' | '\u{30fb}' | '\u{ff01}'..='\u{ff65}')
        && !c.is_alphanumeric()
        && !matches!(c, '／' | '＠')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn odd(line: &str) -> Vec<&str> {
        odd_words(line).into_iter().map(|at| &line[at]).collect()
    }

    #[test]
    fn a_word_of_letters_is_never_odd() {
        for line in [
            "",
            "  \t",
            "Bitte (den) »Bericht« lesen, z. B. heute!",
            "l’été d'Anna, Baden-Württemberg, e\u{301}te\u{301}",
            "«Отчёт» за год… „Ещё“ — да",
            "नमस्ते दुनिया, हिन्दी। முழு அறிக்கை",
            "اقرأ التقرير، مِن فضلك؟ קראו את הדו״ח ג׳ירפה",
            "Xem báo cáo đầy đủ",
            "请阅读《报告》，然后回复。「はい」とジョン・スミスさん！",
            "อ่านรายงานฉบับเต็ม ที่นี่",
            "보고서를 읽어 주세요.",
            "请看GitHub。然后Slack、Teams（Zoom）：谢谢",
            "Slack를 여세요",
            "Donau\u{ad}dampf\u{ad}schiff, می\u{200c}خواهم, क्\u{200d}ष",
            "«\u{202f}Lisez\u{202f}!\u{202f}»",
            "% und $ (€)",
        ] {
            assert_eq!(odd(line), [""; 0], "{line}");
        }
    }

    #[test]
    fn everything_else_is_odd_as_a_whole() {
        for (line, expected) in [
            ("Siehe mybank.com.", &["mybank.com"][..]),
            ("(https://a.example/x?y=1), b", &["https://a.example/x?y=1"]),
            ("mybank.com/", &["mybank.com/"]),
            ("mybank/login", &["mybank/login"]),
            ("@anna und anna@intranet", &["@anna", "anna@intranet"]),
            (
                "1.2.3.4:8080 [2001:db8::1]",
                &["1.2.3.4:8080", "2001:db8::1"],
            ),
            // Other dots, and what nobody sees.
            ("mybank．com mybank｡com", &["mybank．com", "mybank｡com"]),
            ("mybank。com", &["mybank。com"]),
            ("mybank․com", &["mybank․com"]),
            ("mybank·com", &["mybank·com"]),
            ("mybank\u{fe0f}.com", &["mybank\u{fe0f}.com"]),
            (
                "my\u{34f}bank my\u{200b}bank",
                &["my\u{34f}bank", "my\u{200b}bank"],
            ),
            (
                "my\u{ad}bank.com \u{202e}knab",
                &["my\u{ad}bank.com", "\u{202e}knab"],
            ),
            ("mybank\u{200d}.com", &["mybank\u{200d}.com"]),
            ("mybank.\u{200c}com", &["mybank.\u{200c}com"]),
            // Spaces that look like none
            (
                "mybank\u{200a}.\u{200a}com",
                &["mybank\u{200a}.\u{200a}com"],
            ),
            ("mybank.\u{85}com", &["mybank.\u{85}com"]),
            ("mybank.\u{b}com", &["mybank.\u{b}com"]),
            ("mybank.\u{2028}com", &["mybank.\u{2028}com"]),
            ("mybank∕login", &["mybank∕login"]),
            ("mybank／login", &["mybank／login"]),
            ("mybank/\u{301}login", &["mybank/\u{301}login"]),
            // Numbers
            ("3,5 % am 14. März", &["3,5", "14"]),
            ("٣٫٥", &["٣٫٥"]),
            // Without spaces only the foreign part counts.
            ("请访问mybank.com网站", &["mybank.com"]),
            ("查看2024年报告（第3章）", &["2024", "3"]),
            ("リリース2.4のGitHubページ", &["2.4"]),
            ("2024년 보고서", &["2024"]),
            ("ดูรายงานปี2024ที่นี่", &["2024"]),
            (
                "中国.com 中国.公司 我@公司",
                &["中国.com", "中国.公司", "我@公司"],
            ),
        ] {
            assert_eq!(odd(line), expected, "{line}");
        }
    }
    #[test]
    fn everyday_words_are_harmless() {
        for word in [
            "21st",
            "3D",
            "G20",
            "1980s",
            "COVID-19",
            "5-star",
            "50-year-old",
            "5-Sterne-Hotel",
            "A4",
            "2024",
            "Q&A",
            "R&D",
            "&",
            "$40",
            "50%",
            "U.S",
            "z.B",
            "a.m",
            "U.S.-China",
            "3-й",
            "Nutzer:innen",
            "Reservierung:Online",
            "Kolleg:innen-Treffen",
            "Время:вечер",
            "Name:田中",
            "名前:田中",
            "Zeit：Montag",
            "２０２４",
        ] {
            let is_wide = word.starts_with('２');
            assert_eq!(is_harmless(word), !is_wide, "{word}");
        }
        for word in [
            "mybank.com",
            "t.co",
            "a.b.example",
            "1.2.3.4",
            "2.4",
            "1.a",
            "a1.b",
            ".a",
            "a..b",
            "R&",
            "&D",
            "5&6",
            "a.b&c.de",
            "2023/24",
            "C#",
            "2:30",
            "@anna",
            "a_b",
            "a=b",
            "50-%.a",
            "",
            "ab.c",
            "请.问",
            // Two letters in one character
            "x.ǳ",
            "x.ĳ",
            "x.ǉ",
            // A colon that could belong to an address
            "http:mybank",
            "HTTPS:mybank",
            "Tel:Anna",
            "mailto:anna",
            "javascript:alert",
            "ｈttps:mybank",
            "x-https:mybank",
            "httрs:mybank",
            "ηttp:mybank",
            "ht\u{ad}tps:mybank",
            "ht\u{200d}tps:mybank",
            "hţtps:mybank",
            "http\u{323}s:mybank",
            "https：mybank",
            "https:银行",
            "httрs:银行",
            "mybank:com",
            "mybank:8080",
            "mybank:a/b",
            "mybank.com:a",
            "anna@mybank:a",
            "a:b:c",
            ":a",
            "a:",
        ] {
            let is_empty = word.is_empty();
            assert_eq!(is_harmless(word), is_empty, "{word}");
        }
    }

    /// Letters and marks that look like a dot, a slash or a colon.
    #[test]
    fn a_letter_that_looks_like_a_dot_is_odd() {
        for c in [
            '\u{a4f8}',
            '\u{a4fa}',
            '\u{a4fd}',
            '\u{1427}',
            '\u{a78f}',
            '\u{318d}',
            '\u{119e}',
            '\u{1c79}',
            '\u{1bc94}',
            '\u{2d0}',
            '\u{2d1}',
            '\u{1c0}',
            '\u{1c3}',
            '\u{2cc7}',
            '\u{3033}',
            '\u{3035}',
            '\u{16f92}',
            '\u{11aef}',
            '\u{1735}',
            '\u{338}',
            '\u{337}',
        ] {
            let word = format!("mybank{c}com");
            assert_eq!(odd(&format!("Siehe {word} heute")), [&word]);
            assert!(!is_harmless(&word), "{word}");
        }
    }

    #[test]
    fn a_wide_dot_ends_a_word_only_in_front_of_its_script() {
        for (line, expected) in [
            ("银行．com", &["银行．com"][..]),
            ("银行。com", &["银行。com"]),
            ("銀行｡com", &["銀行｡com"]),
            ("银行．2024", &["2024"]),
            ("见报告。这里", &[]),
            ("见GitHub。这里", &[]),
            ("请看报告。", &[]),
            ("请看报告。 Danke", &[]),
            ("请看（报告。）", &[]),
            // The end of a sentence
            ("请上传到这里。PDF格式最好", &[]),
            ("资料在这里。PDF", &[]),
            ("请看这里。Teams会议", &[]),
            ("请打开设置。Bluetooth。", &[]),
            ("下载。iPhone用户", &[]),
            ("好的。OK", &[]),
            ("请看这里。AI助手", &[]),
            ("见GitHub。Windows用户", &[]),
            ("资料在这里。A4纸", &["A4"]),
            ("資料はこちらです。3月に送ります", &["3"]),
            ("ご覧ください。24時間以内", &["24"]),
            // One with a digit or a Latin letter in front of it isn't
            ("第3。4章", &["3。4"]),
            ("mybank。24", &["mybank。24"]),
            // The dot of an address
            ("银行。com，谢谢", &["银行。com"]),
            ("（银行。com）", &["银行。com"]),
            ("银行。com的网站", &["银行。com"]),
            ("银行。com/login", &["银行。com/login"]),
            ("银行．COM/login", &["银行．COM/login"]),
            ("银行。com:8080", &["银行。com:8080"]),
            ("银行。com?a", &["银行。com?a"]),
            ("银行。com 谢谢", &["银行。com"]),
            ("银行。Shop", &["银行。Shop"]),
            ("银行。AI", &["银行。AI"]),
            ("银行。ｃｏｍ", &["银行。ｃｏｍ"]),
            ("银行。co\u{ad}m", &["银行。co\u{ad}m"]),
            ("银行。\u{200b}com", &["银行。\u{200b}com"]),
            ("银行。xn--p1ai", &["银行。xn--p1ai"]),
            ("银行。рф", &["银行。рф"]),
            ("银行。сom的", &["银行。сom"]),
            ("银行。com-login", &["银行。com-login"]),
            ("mybank。AI助手", &["mybank。AI"]),
            ("银行。com。cn", &["银行。com。cn"]),
            ("银行。．com", &["银行。．com"]),
            ("anna＠公司", &["anna＠公司"]),
            ("银行／登录", &["银行／登录"]),
            ("mybank／登录", &["mybank／登录"]),
        ] {
            assert_eq!(odd(line), expected, "{line}");
        }
    }

    #[test]
    fn a_number_is_the_same_however_it_is_written() {
        for same in [
            &["1,234", "1.234", "1:234"][..],
            &["3.5%", "3,5", "3,5\u{202f}%"],
            &["$1,234.56", "1.234,56€", "£1.234.56"],
            &["40", "$40", "40€"],
        ] {
            for word in same {
                assert_eq!(number(word), number(same[0]), "{word}");
                assert!(number(word).is_some(), "{word}");
            }
        }
        assert_ne!(number("1,234"), number("12.34"));
        assert_ne!(number("1,234"), number("1234"));
        assert_ne!(number("1,234"), number("1.23.4"));
        for word in [
            "1.2.3.4", "10,0,0,1", "1.", "1..2", "1.2.x", "1/2", "1.2.3$.4", "٣٫٥",
        ] {
            assert_eq!(number(word), None, "{word}");
        }
    }
}
