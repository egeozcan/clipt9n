//! Cuts a long text into parts that a model can answer in one piece.
//!
//! The parts and the white space between them give the text back byte for
//! byte. A cut goes to the best place near the wanted size: between
//! paragraphs, else lines, else sentences, else words.

use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::checks::is_hard_wrapped;
use crate::scan::{digit, line_end};
use crate::spans::spans;

/// Up to this weight a text goes out in one piece. With the prompt and the
/// reply it still fits Ollama's default context of 4,096 tokens.
pub const MAX_PART: usize = 5_000;
/// The weight parts are planned for.
const PLANNED: usize = 3_500;

/// One piece of a text and the white space that follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part<'a> {
    pub text: &'a str,
    pub after: &'a str,
}

/// Rough size of a text in quarter tokens: Latin letters weigh one, other
/// alphabets two, Chinese, Japanese and Korean characters four.
pub fn weight(text: &str) -> usize {
    text.chars().map(char_weight).sum()
}

fn char_weight(c: char) -> usize {
    match u32::from(c) {
        0..=0x36f => 1,
        0x370..=0x2e7f => 2,
        _ => 4,
    }
}

/// The text in order. One part, untouched, if it weighs no more than
/// [`MAX_PART`]; otherwise only a part that is one long protected span
/// weighs more. White space in front of the text doesn't count.
pub fn split(text: &str) -> Vec<Part<'_>> {
    let mut left = weight(text.trim_start());
    let mut parts = Vec::new();
    let mut start = 0;
    if left > MAX_PART {
        let places = places(text);
        let mut next = 0;
        // One cut at a time: planning all at once would push every
        // deviation into the last part.
        while left > MAX_PART {
            let target = left / left.div_ceil(PLANNED);
            let begin = places[next].weight_after;
            let Some(cut) = choose(&places[next + 1..], begin, target) else {
                break;
            };
            next += 1 + cut;
            let place = &places[next];
            parts.push(Part {
                text: &text[start..place.gap.start],
                after: &text[place.gap.clone()],
            });
            start = place.gap.end;
            left -= place.weight_after - begin;
        }
    }
    if start < text.len() || parts.is_empty() {
        parts.push(Part {
            text: &text[start..],
            after: "",
        });
    }
    parts
}

/// Where a cut is possible, best kind first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    BlankLine,
    Line,
    Sentence,
    /// The end of a line inside a sentence, in a text that was broken into
    /// short lines.
    BrokenLine,
    Space,
    Any,
}

struct Place {
    kind: Kind,
    /// The white space at the cut. Empty between two characters.
    gap: Range<usize>,
    /// Weight of the text before the gap.
    weight: usize,
    /// Weight of the text up to the end of the gap.
    weight_after: usize,
}

/// The place for the first cut after `begin`: the best kind within 0.6 and
/// 1.4 times the target, nearest to it. If a protected span covers all of
/// that, the last place before it, else the first after it.
fn choose(places: &[Place], begin: usize, target: usize) -> Option<usize> {
    let size = |place: &Place| place.weight - begin;
    let mut best: Option<(Kind, usize, usize)> = None;
    let mut before = None;
    for (i, place) in places.iter().enumerate() {
        let size = size(place);
        if 10 * size > 14 * target {
            return best.map(|(.., i)| i).or(before).or(Some(i));
        }
        if 10 * size < 6 * target {
            before = Some(i);
            continue;
        }
        let candidate = (place.kind, size.abs_diff(target), i);
        if best.is_none_or(|best| candidate < best) {
            best = Some(candidate);
        }
    }
    best.map(|(.., i)| i).or(before)
}

/// The start of the text and every place where it can be cut.
fn places(text: &str) -> Vec<Place> {
    let mut spans = spans(text).into_iter().map(|span| span.range).peekable();
    // Where one visible character ends and the next one begins.
    let characters: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
    let between = |at: usize| at == text.len() || characters.binary_search(&at).is_ok();
    let wrapped = is_hard_wrapped(text);
    let mut at = text.len() - text.trim_start().len();
    let mut sum = weight(&text[..at]);
    let mut places = vec![Place {
        kind: Kind::Any,
        gap: 0..at,
        weight: 0,
        weight_after: sum,
    }];
    while let Some(c) = text[at..].chars().next() {
        while spans.peek().is_some_and(|span| span.end <= at) {
            spans.next();
        }
        let protected = spans.peek().is_some_and(|span| span.start < at);
        let space = text[at..].len() - text[at..].trim_start().len();
        if space > 0 && !protected {
            let gap = at..at + space;
            let weight = sum;
            sum += self::weight(&text[gap.clone()]);
            if between(gap.start) && between(gap.end) {
                places.push(Place {
                    kind: kind_of_gap(text, &gap, wrapped),
                    gap,
                    weight,
                    weight_after: sum,
                });
            }
            at += space;
            continue;
        }
        let word = text[..at].chars().next_back();
        if !protected && word.is_some_and(|before| !before.is_whitespace()) && between(at) {
            // The closing mark belongs to the sentence.
            let ended = text[..at].ends_with(FULL_STOPS) && !CLOSING.contains(c);
            places.push(Place {
                kind: if ended { Kind::Sentence } else { Kind::Any },
                gap: at..at,
                weight: sum,
                weight_after: sum,
            });
        }
        sum += char_weight(c);
        at += c.len_utf8();
    }
    places
}

/// The last sentence of a text, or all of it if it is one.
pub(crate) fn last_sentence(text: &str) -> &str {
    let text = text.trim_end();
    let places = places(text);
    let mut ends = places.iter().rev();
    let start = ends.find(|place| place.kind <= Kind::Sentence);
    &text[start.map_or(0, |place| place.gap.end)..]
}

/// How many sentences a text has, wherever its lines end. Only good for
/// comparing two texts in the same language.
pub(crate) fn sentences(text: &str) -> usize {
    let place = |word: &str| word.as_ptr() as usize - text.as_ptr() as usize;
    let mut count = 0;
    let mut before = None;
    for word in text.split_whitespace() {
        let start = place(word);
        let ended = |end: &usize| ends_sentence(&text[..*end], &text[start..]);
        count += usize::from(before.as_ref().is_none_or(ended));
        let marks = word.char_indices().zip(word.chars().skip(1));
        let inside = marks.filter(|((_, a), b)| {
            FULL_STOPS.contains(a) && !FULL_STOPS.contains(b) && !CLOSING.contains(*b)
        });
        count += inside.count();
        before = Some(start + word.len());
    }
    count
}

/// Ends of a sentence that need no white space after them.
pub(crate) const FULL_STOPS: [char; 3] = ['。', '！', '？'];
/// Marks that may follow the end of a sentence.
pub(crate) const CLOSING: &str = "\"'”’“‘»«›‹)]」』》】）*_";

fn kind_of_gap(text: &str, gap: &Range<usize>, wrapped: bool) -> Kind {
    let bytes = text[gap.clone()].as_bytes();
    let (mut at, mut lines) = (0, 0);
    while at < bytes.len() {
        let end = line_end(&bytes[at..]);
        lines += usize::from(end > 0);
        at += end.max(1);
    }
    let ended = || ends_sentence(&text[..gap.start], &text[gap.end..]);
    match lines {
        0 if ended() => Kind::Sentence,
        // "10 000" with a space that keeps it together.
        0 if text[gap.clone()]
            .chars()
            .all(|c| matches!(c, '\u{a0}' | '\u{202f}')) =>
        {
            Kind::Any
        }
        0 => Kind::Space,
        1 if !wrapped || ended() => Kind::Line,
        1 => Kind::BrokenLine,
        _ => Kind::BlankLine,
    }
}

/// Whether white space between the two is the end of a sentence. Not after
/// "z. B." or "24.", and not before a lower-case word or a digit.
pub(crate) fn ends_sentence(before: &str, after: &str) -> bool {
    let sentence = before.trim_end_matches(|c| CLOSING.contains(c));
    let mut last = sentence.chars().rev();
    let ended = match last.next() {
        Some('!' | '?' | '…' | '؟' | '۔' | '।') => true,
        Some(c) if FULL_STOPS.contains(&c) => true,
        Some('.') => match last.next() {
            Some(c) if digit(c).is_some() => false,
            Some(c) if c.is_alphabetic() => last.next().is_some_and(char::is_alphanumeric),
            _ => true,
        },
        _ => false,
    };
    let next = after.chars().next();
    ended && !next.is_some_and(|c| c.is_lowercase() || digit(c).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parts that give the text back, cut only where it is allowed.
    fn checked(text: &str) -> Vec<Part<'_>> {
        let parts = split(text);
        let joined: String = parts.iter().flat_map(|p| [p.text, p.after]).collect();
        assert_eq!(joined, text);
        let spans = spans(text);
        let mut at = 0;
        for (i, part) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            assert!(part.after.chars().all(char::is_whitespace));
            assert!(!part.text.trim().is_empty() || parts.len() == 1);
            let end = at + part.text.len();
            let own = at..end;
            for cut in [end, end + part.after.len()].iter().filter(|_| !last) {
                assert!(
                    spans
                        .iter()
                        .all(|s| *cut <= s.range.start || *cut >= s.range.end),
                    "a cut at {cut} inside a span"
                );
                assert!(!(text[..*cut].ends_with('\r') && text[*cut..].starts_with('\n')));
            }
            let one_span = |s: &crate::spans::Span| {
                own.start <= s.range.start && text[own.clone()].trim() == &text[s.range.clone()]
            };
            assert!(
                weight(part.text.trim_start()) <= MAX_PART || spans.iter().any(one_span),
                "a part of {}",
                weight(part.text)
            );
            at = end + part.after.len();
        }
        parts
    }

    fn sizes(text: &str) -> Vec<usize> {
        checked(text).iter().map(|part| weight(part.text)).collect()
    }

    /// Numbers that look random and are the same on every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % sides as u64) as usize
        }
    }

    #[test]
    fn a_text_up_to_the_limit_is_one_untouched_part() {
        for text in ["", " ", "\n Hello. \r\n", &"x".repeat(MAX_PART)] {
            assert_eq!(split(text), [Part { text, after: "" }]);
        }
        assert_eq!(sizes(&"x".repeat(MAX_PART + 1)), [2_500, 2_501]);
        assert_eq!(split(&"字".repeat(MAX_PART / 4)).len(), 1);
        assert_eq!(split(&"字".repeat(MAX_PART / 4 + 1)).len(), 2);
    }

    #[test]
    fn equal_paragraphs_make_equal_parts() {
        let paragraph = "Ten chars ".repeat(310);
        let text = vec![paragraph.trim_end(); 13].join("\n\n");
        assert_eq!(sizes(&text), [3_099; 13]);
        let parts = split(&text);
        assert!(parts[..12].iter().all(|part| part.after == "\n\n"));
    }

    #[test]
    fn a_long_text_gets_parts_of_the_planned_size() {
        let text = "A sentence of thirty letters. ".repeat(1_334);
        let sizes = sizes(&text);
        assert_eq!(sizes.len(), 12);
        assert!(
            sizes.iter().all(|n| (3_000..3_700).contains(n)),
            "{sizes:?}"
        );
        let chinese = "这是一个有十二个字的句子。".repeat(231);
        let parts = checked(&chinese);
        assert_eq!(parts.len(), 4);
        assert!(parts.iter().all(|part| part.text.ends_with('。')));
    }

    /// One place of each kind, the better kind farther from the target.
    #[test]
    fn the_best_kind_of_place_wins_within_reach() {
        let filler = |n: usize| "x".repeat(n);
        for (better, after, worse) in [
            ("\n\n", "\n\n", "\n"),
            ("\r\n \r\n", "\r\n \r\n", "\r\n"),
            ("\n", "\n", ". Yes"),
            (".” Yes", " ", " "),
            ("! Yes", " ", " "),
            (" ", " ", ""),
        ] {
            let text = [&filler(1_700), better, &filler(900), worse, &filler(3_000)].concat();
            let parts = checked(&text);
            assert_eq!(parts[0].after, after, "{better:?}");
            assert!(parts[0].text.len() <= 1_705, "{better:?}");
        }
    }

    #[test]
    fn abbreviations_and_dates_do_not_end_a_sentence() {
        for (before, after) in [
            ("Tiere, z.", "B. Hunde"),
            ("Tiere, z. B.", "Hunde"),
            ("am 24.", "Dezember"),
            ("etwa bzw.", "ungefähr"),
            ("in Abs. 3.", "Satz"),
            ("mehr als 3.", "4 davon"),
            ("eins, zwei", "Drei"),
        ] {
            assert!(!ends_sentence(before, after), "{before} | {after}");
        }
        for (before, after) in [
            ("Das ist alles.", "Danke"),
            ("“Really?”", "She laughed"),
            ("Wait…", "What"),
            ("(See below.)", "Next"),
            ("以上です。", "次"),
            ("Ende.", "«Neu»"),
            ("यह अंत है।", "अगला"),
            ("هل هذا كل شيء؟", "نعم"),
        ] {
            assert!(ends_sentence(before, after), "{before} | {after}");
        }
    }

    #[test]
    fn a_protected_span_stays_in_one_part() {
        let words = "word ".repeat(400);
        let code = "let x = 1;\n\n".repeat(200);
        let fence = format!("```rust\n{code}```");
        // The block covers the whole place where the first cut would go.
        let text = format!("{words}\n{fence}\n{words}");
        let parts = checked(&text);
        assert!(parts.iter().any(|part| part.text.contains(&fence)));
        // A block too large for any part gets one of its own.
        let huge = format!("```rust\n{}```", code.repeat(3));
        let text = format!("{words}\n{huge}\n{words}");
        let parts = checked(&text);
        assert!(parts.iter().any(|part| part.text == huge));
        // Without its closing marks it is ordinary text.
        let open = format!("```rust\n{}", code.repeat(3));
        assert!(checked(&open).len() > 1);
        let url = format!("https://a.example/{}", "x".repeat(6_000));
        assert_eq!(checked(&format!("See {url} now")).len(), 3);
    }

    #[test]
    fn text_without_spaces_is_still_cut() {
        assert_eq!(sizes(&"ab".repeat(4_000)).len(), 3);
        let accents = "e\u{301}".repeat(4_000);
        for part in checked(&accents) {
            assert!(part.text.starts_with('e'));
        }
        let family = "👩\u{200d}👩\u{200d}👧".repeat(500);
        for part in checked(&family) {
            assert!(part.text.starts_with('👩') && part.text.ends_with('👧'));
        }
        // A number with a no-break space is cut only if nothing else is there.
        let text = format!("{}10\u{a0}000 {}", "x".repeat(2_490), "y".repeat(2_700));
        assert!(checked(&text)[0].text.ends_with("10\u{a0}000"));
    }

    #[test]
    fn mixed_texts_are_cut_in_order_and_without_loss() {
        let pieces = [
            "The quick brown fox jumps over the lazy dog. ",
            "Der Vertrag gilt ab dem 24. Dezember, z. B. für Kunden in Köln. ",
            "Быстрая лиса прыгает через ленивую собаку. ",
            "这是一个没有空格的句子。",
            "これは「文」です。",
            "ข้อความภาษาไทยไม่มีการเว้นวรรคระหว่างคำ",
            "| a | b |\n|---|---|\n",
            "- list item\n",
            "```\ncode {\n\n}\n```\n",
            "~~~~\n```\nnested\n```\n~~~~\n",
            "\n```rust\n",
            "`a b` https://a.example/x?y=1 {name} <b>bold</b> ",
            "\n",
            "\n\n",
            "\r\n",
            "\r\n\r\n",
            "\r",
            "   \t",
            "👩\u{200d}👧 ",
        ];
        let mut dice = Dice(0x5eed);
        let mut small = 0;
        let mut all = 0;
        for _ in 0..120 {
            let mut text = String::new();
            let wanted = 5_001 + dice.roll(30_000);
            // A few kinds of pieces per text, so that some lack every
            // better place to cut.
            let some: Vec<&str> = (0..1 + dice.roll(6))
                .map(|_| pieces[dice.roll(pieces.len())])
                .collect();
            if some.iter().all(|piece| piece.trim().is_empty()) {
                continue;
            }
            while weight(&text) < wanted {
                for _ in 0..1 + dice.roll(20) {
                    text.push_str(some[dice.roll(some.len())]);
                }
            }
            let parts = checked(&text);
            assert!(parts.len() > 1);
            all += parts.len();
            small += parts.iter().filter(|p| weight(p.text) < 1_000).count();
        }
        assert!(20 * small < all, "{small} of {all} parts are tiny");
    }

    #[test]
    fn the_last_sentence_ends_the_text() {
        for (text, last) in [
            ("One. Two is here. Three?\n", "Three?"),
            ("Only one", "Only one"),
            (
                "Wir kommen z. B. am 24. Dezember.",
                "Wir kommen z. B. am 24. Dezember.",
            ),
            ("Title\nThe rest", "The rest"),
            ("一。二。", "二。"),
            ("", ""),
        ] {
            assert_eq!(last_sentence(text), last);
        }
    }

    #[test]
    fn sentences_are_counted_wherever_the_lines_end() {
        for (text, count) in [
            ("", 0),
            ("No full stop", 1),
            ("One. Two is here.\nThree?\n", 3),
            ("“One.” “Two!” Three", 3),
            ("Wir kommen z. B. am 24. Dezember.", 1),
            ("One is broken\nin the middle. Two\nas well.", 2),
            ("一。二！？三。四。", 4),
            ("一。\n二。", 2),
            ("यह पहला है। यह दूसरा है।", 2),
        ] {
            assert_eq!(sentences(text), count, "{text}");
        }
    }

    /// `words` in lines of at most `columns` letters.
    fn wrapped(text: &str, columns: usize) -> String {
        let mut lines = vec![String::new()];
        for word in text.split(' ') {
            let line = lines.last().unwrap();
            if !line.is_empty() && line.len() + 1 + word.len() > columns {
                lines.push(String::new());
            }
            let line = lines.last_mut().unwrap();
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        lines.join("\n")
    }

    /// Sentences of many lengths, so that few end with a line.
    fn prose(length: usize) -> String {
        let words = "the two of them walked along the river and talked about the weather until \
                     it was dark and nobody was left on the road to the village";
        let words: Vec<&str> = words.split(' ').collect();
        let mut dice = Dice(7);
        let mut text = String::new();
        while text.len() < length {
            let count = 6 + dice.roll(20);
            let from = dice.roll(words.len());
            let sentence: Vec<&str> = words
                .iter()
                .cycle()
                .skip(from)
                .take(count)
                .copied()
                .collect();
            text.push_str(&format!("They said that {}. ", sentence.join(" ")));
        }
        text.trim_end().to_string()
    }

    /// Text from an email or a PDF. A line end says nothing there.
    #[test]
    fn a_text_broken_into_short_lines_is_cut_between_sentences() {
        for columns in [60, 78, 100] {
            let text = wrapped(&prose(47_000), columns);
            let parts = checked(&text);
            assert!(parts.len() > 12);
            for part in &parts {
                assert!(
                    part.text.ends_with('.'),
                    "{columns}: …{}",
                    &part.text[part.text.len() - 30..]
                );
            }
        }
        // Without sentences a line end is still better than a space.
        let list = wrapped(&"bricks and bags of cement ".repeat(400), 78);
        let parts = checked(&list);
        assert!(parts.len() > 1);
        assert!(parts[..parts.len() - 1]
            .iter()
            .all(|part| part.after == "\n"));
    }

    #[test]
    fn a_visible_character_is_never_cut() {
        for character in [
            "ก็่",  // Thai with marks
            "नि", // Devanagari with a vowel sign
            "בָּ",  // Hebrew with points
            "بَّ",  // Arabic with vowel signs
            "🇩🇪", // a flag of two letters
            "👩‍👩‍👧", // a family of three
            "e\u{301}",
        ] {
            let text = character.repeat(MAX_PART);
            let parts = checked(&text);
            assert!(parts.len() > 1);
            for part in parts {
                assert_eq!(part.text.replace(character, ""), "", "{character}");
            }
        }
    }

    #[test]
    fn white_space_in_front_of_a_text_does_not_count() {
        let blank = " ".repeat(6_000);
        let short = format!("{blank}Hello.");
        assert_eq!(
            split(&short),
            [Part {
                text: &short,
                after: ""
            }]
        );
        let sentences = "A sentence of thirty letters. ".repeat(400);
        let text = format!("{blank}{sentences}");
        let (with, without) = (checked(&text), checked(&sentences));
        assert_eq!(with.len(), without.len());
        assert_eq!(with[0].text.trim_start(), without[0].text);
        assert_eq!(with[1..], without[1..]);
    }
}
