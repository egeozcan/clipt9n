//! What the words of a link show.
//!
//! A reader takes an address among them for the place where the link leads.
//! There are too many ways to write something that looks like one, so none of
//! them is looked for: a word may be new only if it has nothing but letters.

use std::ops::Range;

use crate::scan::{is_cjk, is_unspaced};

/// The words of a line that aren't only letters, without the punctuation
/// around them. Where a script has no spaces, a word ends at the next Latin
/// letter, digit or mark.
pub(super) fn odd_words(line: &str) -> Vec<Range<usize>> {
    let mut words = Vec::new();
    let mut add = |range: Range<usize>| {
        let word = line[range.clone()].trim_end_matches(is_punctuation);
        let inside = word.trim_start_matches(is_punctuation);
        if !inside.chars().all(is_of_word) {
            let end = range.start + word.len();
            words.push(end - inside.len()..end);
        }
    };
    let mut start = 0;
    let mut before = None;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let after = chars.peek().map(|(_, c)| *c);
        // `。` is also a way to write the dot of an address.
        let is_mark = is_cjk_mark(c) && [before, after].into_iter().flatten().any(is_dense);
        if c.is_whitespace() || is_mark || is_never_in_address(c) {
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

/// Between a letter of a script written without spaces, or with none around
/// foreign words, and another letter or a digit.
fn changes_script(before: char, after: char) -> bool {
    is_dense(before) != is_dense(after) && before.is_alphanumeric() && after.is_alphanumeric()
}

/// Korean has spaces, but its endings follow a foreign word or a number
/// without one.
fn is_dense(c: char) -> bool {
    (is_cjk(c) || is_unspaced(c)) && c.is_alphabetic()
}

/// What may stand in any word. Everything unknown, and above all what can't
/// be seen, may not.
fn is_of_word(c: char) -> bool {
    let is_hyphen = matches!(c, '-' | '\u{2010}' | '\u{2011}' | '\u{5be}');
    let is_apostrophe = matches!(c, '\'' | '\u{2019}' | '\u{5f3}' | '\u{5f4}');
    c.is_alphabetic() || is_hyphen || is_apostrophe || is_combining(c)
}

/// The combining marks of the larger scripts that Unicode doesn't count as
/// alphabetic.
fn is_combining(c: char) -> bool {
    matches!(c,
        // Latin, Greek and Cyrillic, without the joiner that nobody sees.
        '\u{300}'..='\u{34e}' | '\u{350}'..='\u{362}' | '\u{483}'..='\u{487}'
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

/// Chinese and Japanese punctuation, and the wide forms of ASCII's.
fn is_cjk_mark(c: char) -> bool {
    matches!(c, '\u{3001}'..='\u{303f}' | '\u{30a0}' | '\u{30fb}' | '\u{ff01}'..='\u{ff65}')
        && !c.is_alphanumeric()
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
                "my\u{ad}bank \u{202e}knab",
                &["my\u{ad}bank", "\u{202e}knab"],
            ),
            ("mybank∕login", &["mybank∕login"]),
            ("mybank／login", &["mybank／login"]),
            ("mybank/\u{301}login", &["mybank/\u{301}login"]),
            // Numbers
            ("3,5 % am 14. März", &["3,5", "%", "14"]),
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
}
