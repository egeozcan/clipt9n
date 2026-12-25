//! The sentences of a text, and which sentence of a result belongs to which
//! of its source.

use std::ops::RangeInclusive;

use crate::checks::size;
use crate::scan::{digit, is_cjk, line_ranges};
use crate::split::{ends_sentence, weight, CLOSING, FULL_STOPS};

/// The weight of a sentence that is kept on its own, and looked for. A
/// shorter one says too little, a longer one costs too much as an example.
pub const SENTENCE: RangeInclusive<usize> = 12..=400;

/// What to look for in the memory: the lines of a text and the sentences in
/// them, each once.
pub fn lookups(text: &str) -> Vec<&str> {
    let mut seen = std::collections::HashSet::new();
    let mut found = parts(text);
    found.retain(|part| SENTENCE.contains(&weight(part)) && seen.insert(*part));
    found
}

/// The lines of a text, each followed by its sentences if there are several.
pub(super) fn parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    for line in lines(text) {
        parts.push(line);
        let sentences = sentences(line);
        if sentences.len() > 1 {
            parts.extend(sentences);
        }
    }
    parts
}

/// The parts of a source with their translations: sentences where they can
/// be told apart, else lines, else the whole text. Of any length.
pub fn pairs<'a>(source: &'a str, target: &'a str) -> Vec<(&'a str, &'a str)> {
    let (from, to) = (lines(source), lines(target));
    if from.len() != to.len() {
        return vec![(source.trim(), target.trim())];
    }
    let lines = from.into_iter().zip(to);
    lines.flat_map(|(a, b)| sentence_pairs(a, b)).collect()
}

/// The same for one line. It stays whole if a translator joined, parted or
/// moved sentences.
pub(super) fn sentence_pairs<'a>(source: &'a str, target: &'a str) -> Vec<(&'a str, &'a str)> {
    let (from, to) = (sentences(source), sentences(target));
    let of_line = size(target) / size(source);
    let belong = |(a, b): (&&str, &&str)| {
        let ratio = size(b) / size(a) / of_line;
        (0.6..=1.67).contains(&ratio) && digits(a) == digits(b)
    };
    if from.len() == to.len() && from.iter().zip(&to).all(belong) {
        from.into_iter().zip(to).collect()
    } else {
        vec![(source, target)]
    }
}

/// The lines that are not blank, without space around them.
pub(super) fn lines(text: &str) -> Vec<&str> {
    let lines = line_ranges(text).into_iter().map(|line| text[line].trim());
    lines.filter(|line| !line.is_empty()).collect()
}

/// The sentences of a line that isn't blank.
pub(super) fn sentences(line: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0;
    let mut chars = line.char_indices().peekable();
    // Where the last word began.
    let mut word = 0;
    while let Some((at, c)) = chars.next() {
        let next = chars.peek().copied();
        let end = at + c.len_utf8();
        let cut = if c.is_whitespace() {
            let begins = next.is_some_and(|(_, next)| !next.is_whitespace());
            let last = line[word..at].trim_end();
            if begins {
                word = end;
            }
            begins && !is_short_form(last) && ends(line[..at].trim_end(), last, &line[end..])
        } else {
            let goes_on = |c| FULL_STOPS.contains(&c) || CLOSING.contains(c) || c.is_whitespace();
            FULL_STOPS.contains(&c) && next.is_some_and(|(_, next)| !goes_on(next))
        };
        if cut {
            sentences.push(line[start..end].trim());
            start = end;
        }
    }
    sentences.push(line[start..].trim());
    sentences
}

/// Whether a sentence ends between two words. The parts of a long text must
/// not begin with the "5" of "max. 5", nor end with the "24." of a date.
/// Here a wrong cut does no harm, because both languages must have it.
fn ends(before: &str, last: &str, after: &str) -> bool {
    let count = |is: fn(char) -> bool| last.chars().filter(|c| is(*c)).count();
    let is_word = count(|c| c.is_alphabetic() || is_cjk(c)) >= 5 || !last.ends_with('.');
    let after = after.trim_start_matches(|c| is_word && digit(c).is_some());
    let is_time_or_year = last.contains(':') || count(|c| digit(c).is_some()) >= 3;
    // French puts a space before its closing quotes.
    if after
        .strip_prefix('»')
        .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
    {
        return false;
    }
    let before = before.trim_end_matches(|c: char| CLOSING.contains(c) || c.is_whitespace());
    let is_number =
        before.ends_with('.') && before[..before.len() - 1].ends_with(|c| digit(c).is_some());
    if is_number && is_time_or_year {
        ends_sentence("ok.", after)
    } else {
        ends_sentence(before, after)
    }
}

/// A word with a dot that is followed by a name or a noun.
fn is_short_form(word: &str) -> bool {
    const SHORT: &[&str] = &[
        "dr", "mr", "mrs", "ms", "prof", "st", "sr", "sra", "srta", "dott", "sig", "mme", "mlle",
        "dipl", "ing", "hr", "hrn", "fr", "frl", "sn", "doç", "av", "op", "bzw", "vgl", "inkl",
        "zzgl", "ca", "evtl", "nr", "no", "vs", "approx", "fig", "abb", "tel", "ул", "им", "пр",
    ];
    let word = word.trim_start_matches(|c: char| !c.is_alphanumeric());
    let word = word.strip_suffix('.').unwrap_or_default();
    // "M.Sc." and "Prof.Dr.", but not "Is it there?No."
    let last = word.rsplit('.').next().unwrap_or_default();
    !last.is_empty() && SHORT.contains(&last.to_lowercase().as_str())
}

/// The numbers of a text in any script and order, without leading zeros.
/// "1,250" and "1.250" are the same.
pub(super) fn digits(text: &str) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    // What stands since the last run: only one mark may be inside a number.
    let mut between = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let Some(value) = digit(c) else {
            between.push(c);
            continue;
        };
        let mut run = String::from(char::from_digit(value, 10).unwrap_or('0'));
        while let Some(value) = chars.peek().copied().and_then(digit) {
            run.push(char::from_digit(value, 10).unwrap_or('0'));
            chars.next();
        }
        let is_group = run.len() == 3
            && matches!(
                between.as_str(),
                "," | "." | "'" | "’" | " " | "\u{a0}" | "\u{202f}"
            );
        match runs.last_mut() {
            Some(last) if is_group && last.len() <= 9 => last.push_str(&run),
            _ => runs.push(run),
        }
        between.clear();
    }
    for run in &mut runs {
        let zeros = run.len() - run.trim_start_matches('0').len();
        run.drain(..zeros.min(run.len() - 1));
    }
    runs.sort_unstable();
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::corpus;

    #[test]
    fn a_line_is_cut_after_its_sentences() {
        for (line, expected) in [
            (
                "One. Two! Three? Four",
                &["One.", "Two!", "Three?", "Four"][..],
            ),
            (
                "Hallo Dr. Alt, das kommt z. B. am 24. Dezember. Danke!",
                &["Hallo Dr. Alt, das kommt z. B. am 24. Dezember.", "Danke!"],
            ),
            ("“Really?” She laughed.", &["“Really?”", "She laughed."]),
            (
                "ご確認ください。ありがとうございます！「はい。」と答えた。",
                &[
                    "ご確認ください。",
                    "ありがとうございます！",
                    "「はい。」と答えた。",
                ],
            ),
            ("您好！  您的订单已发货。", &["您好！", "您的订单已发货。"]),
            (
                "Version 2.4 is out.  See example.com. Bye",
                &["Version 2.4 is out.", "See example.com.", "Bye"],
            ),
            (
                "Talebiniz iletildi. 2 gün sürer. Azami 3 kişi, vgl. S. 5 und max. 12 Tage.",
                &[
                    "Talebiniz iletildi.",
                    "2 gün sürer.",
                    "Azami 3 kişi, vgl. S. 5 und max. 12 Tage.",
                ],
            ),
            (
                "Um 14:00. Bitte am 24. Mai 2027. Danke",
                &["Um 14:00.", "Bitte am 24. Mai 2027.", "Danke"],
            ),
            (
                "Il dit : « Oui. » Elle rit. »So?« Ja.",
                &["Il dit : « Oui. »", "Elle rit.", "»So?«", "Ja."],
            ),
            ("no end", &["no end"]),
        ] {
            assert_eq!(sentences(line), expected);
        }
    }

    #[test]
    fn sentences_belong_together_only_if_nothing_was_moved() {
        let source = "Hallo Tom,\n\nIhre Bestellung 48213 kommt am 14. März. Bitte prüfen Sie den Inhalt sofort.\n";
        let target =
            "Hi Tom,\nYour order 48213 arrives on 14 March. Please check the contents at once.";
        let expected = [
            ("Hallo Tom,", "Hi Tom,"),
            (
                "Ihre Bestellung 48213 kommt am 14. März.",
                "Your order 48213 arrives on 14 March.",
            ),
            (
                "Bitte prüfen Sie den Inhalt sofort.",
                "Please check the contents at once.",
            ),
        ];
        assert_eq!(pairs(source, target), expected);

        // The same number of sentences, but parted in another place: the
        // number is in another one.
        let source = "We checked the file. It is broken, so please send version 7 again.";
        let target = "Wir haben die Datei geprüft, sie ist defekt. Senden Sie Version 7. Danke";
        assert_eq!(pairs(source, target), [(source, target)]);
        let source = "It was late. We went home because the shop had already closed for the day.";
        let target = "Es war spät und das Geschäft hatte schon geschlossen. Wir gingen heim.";
        assert_eq!(pairs(source, target), [(source, target)]);
        // Another number of lines.
        assert_eq!(
            pairs("One.\nTwo.", "Eins. Zwei."),
            [("One.\nTwo.", "Eins. Zwei.")]
        );
    }

    #[test]
    fn lines_and_their_sentences_are_looked_up_once() {
        let text = "Hi!\nPlease send the file. We need it today.\nPlease send the file.\n";
        assert_eq!(
            lookups(text),
            [
                "Please send the file. We need it today.",
                "Please send the file.",
                "We need it today."
            ]
        );
        // Too long as a line, but not its sentences.
        let long = "This sentence says the same again and again. ".repeat(20);
        assert_eq!(
            lookups(&long),
            ["This sentence says the same again and again."]
        );
    }

    #[test]
    fn numbers_are_compared_by_value() {
        assert_eq!(digits("1,250 on 03.04.2026"), digits("2026-4-3: 1.250"));
        assert_eq!(digits("٤٢ und ００7"), digits("7, 42"));
        assert_eq!(digits("10 000"), digits("10,000"));
        assert_ne!(digits("Version 1.2"), digits("Version 12"));
        assert_ne!(digits("14:00"), digits("15:00"));
        assert_eq!(digits("0"), ["0"]);
    }

    #[test]
    fn odd_texts_keep_every_letter() {
        let letters =
            |text: &str| -> String { text.chars().filter(|c| !c.is_whitespace()).collect() };
        for text in corpus::odd_texts() {
            for line in lines(&text) {
                assert_eq!(
                    letters(&sentences(line).concat()),
                    letters(line),
                    "{line:?}"
                );
            }
            lookups(&text);
            pairs(&text, "Eins. Zwei.\nDrei");
            digits(&text);
        }
    }
}
