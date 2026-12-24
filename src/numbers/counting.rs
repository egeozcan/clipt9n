//! Counts a number that a result lacked, after the result was changed.
//!
//! [`super::missing`] gives a number the benefit of the doubt: it is there
//! if any of the values it can have is. Here the doubt goes the other way,
//! because a number that is counted by mistake takes a warning away. It has
//! to be there as a whole: 25 isn't in 25.000, -25, 25-30 or `25 Mio.`

use std::collections::HashMap;
use std::ops::Range;

use super::{
    are_covered, is_recent_year, normalize, numbers, readings, scale, Number, Scale, Value,
};

/// The numbers of a text, line by line.
pub(crate) struct Text {
    lines: Vec<Line>,
    /// The lines that have a number with this value, in their order.
    places: HashMap<Value, Vec<usize>>,
}

/// The numbers of one line.
pub(crate) struct Line {
    numbers: Vec<Whole>,
}

struct Whole {
    /// As [`super::missing`] names it.
    written: String,
    /// Everything it can mean.
    values: Vec<Value>,
    /// The same without what it hardly means: 25 for 25.000 or `25 Mio.`
    likely: Vec<Value>,
    sign: Option<char>,
    /// `25-30`: a dash joins it to the next one.
    is_joined: bool,
    /// Hour and minute of 14.30, which can be a time.
    time: Option<[Value; 2]>,
}

impl Whole {
    /// `parts`: the numbers that add up to it, as in `2 bin 500`.
    fn of(parts: &[Number], text: &[char]) -> Self {
        let number = &parts[0];
        let place = number.place.clone();
        // The sum comes last.
        let sum = number.values.last().filter(|_| parts.len() > 1);
        let sum = sum.map(|sum| vec![sum.clone()]);
        let mut values = sum.clone().unwrap_or_else(|| number.values.clone());
        let mut likely = sum.unwrap_or_else(|| likely(number, text));
        let mut time = None;
        if let Some([first, second]) = number.as_moment() {
            if number.next == Some('.') && number.token.contains('.') && second <= 12 {
                // The month of 24.12. can be a word: "December 24".
                values.push(Value::of(first));
                likely.push(Value::of(first));
            } else {
                time = Some([first, second].map(Value::of));
            }
        }
        Self {
            written: text[place.clone()].iter().collect(),
            values,
            likely,
            sign: sign(text, place.start),
            is_joined: false,
            time,
        }
    }

    fn means(&self, other: &Self) -> bool {
        let can_be = |a: &Self, b: &Self| a.likely.iter().any(|value| b.values.contains(value));
        can_be(self, other) && can_be(other, self)
    }
}

fn scale_of(number: &Number, text: &[char]) -> Option<Scale> {
    scale(text, number.place.start + number.token.chars().count())
}

fn likely(number: &Number, text: &[char]) -> Vec<Value> {
    let scaled = scale_of(number, text).map(|scale| scale.exponent);
    let (readings, _) = readings(&number.token);
    let is_unlikely = |value: &&Value| {
        readings.iter().enumerate().any(|(i, (digits, exponent))| {
            let is = |scale: i32| **value == Value::new(digits, exponent + scale);
            // The first of two takes the groups of 25.000 for decimals.
            let is_first = i + 1 < readings.len();
            // "in 2015 thousands came"
            let is_unscaled = scaled.is_some() && !is_recent_year(&number.token) && is(0);
            is_unscaled || is_first && (is(0) || scaled.is_some_and(is))
        })
    };
    let values = number.values.iter();
    values
        .filter(|value| !is_unlikely(value))
        .cloned()
        .collect()
}

fn is_dash(c: char) -> bool {
    matches!(c, '-' | '−' | '–' | '‐' | '‑' | '－')
}

fn is_currency(c: char) -> bool {
    matches!(c, '$' | '€' | '£' | '¥' | '₺')
}

/// The sign of the number that starts at `at`, but not the hyphen of `B-25`.
fn sign(text: &[char], at: usize) -> Option<char> {
    // -$25
    let at = at - usize::from(at > 0 && is_currency(text[at - 1]));
    let mut before = text[..at].iter().rev().copied();
    let sign = before.next().filter(|c| is_dash(*c) || *c == '±')?;
    let is_hyphen = before.next().is_some_and(char::is_alphanumeric);
    (!is_hyphen).then_some(if sign == '±' { sign } else { '-' })
}

/// Whether what is between two numbers makes them a range: `25 € – 30 €`.
fn is_range(between: &[char]) -> bool {
    let is_unit = |c: char| c.is_whitespace() || is_currency(c) || matches!(c, '%' | '‰' | '°');
    let mut signs = between.iter().filter(|c| !is_unit(**c));
    let is_one = |c: &char| is_dash(*c) || matches!(c, '~' | '〜' | '～');
    signs.next().is_some_and(is_one) && signs.next().is_none()
}

/// One of the numbers of a line.
#[derive(Clone, Copy)]
pub(crate) struct One<'a> {
    line: &'a Line,
    at: usize,
}

impl<'a> One<'a> {
    fn whole(self) -> &'a Whole {
        &self.line.numbers[self.at]
    }

    /// The numbers before and after it, and whether they make a range.
    fn neighbours(self) -> [(Option<&'a Whole>, bool); 2] {
        let before = self.at.checked_sub(1).map(|at| &self.line.numbers[at]);
        let after = self.line.numbers.get(self.at + 1);
        [
            (before, before.is_some_and(|whole| whole.is_joined)),
            (after, self.whole().is_joined),
        ]
    }

    /// Whether both say the same, each in its own way.
    pub(crate) fn is(self, other: One<'_>) -> bool {
        let (a, b) = (self.whole(), other.whole());
        let mut sides = self.neighbours().into_iter().zip(other.neighbours());
        a.sign == b.sign
            && a.means(b)
            && sides.all(|((a, a_joined), (b, b_joined))| {
                // "25 bis 30" for 25-30
                let is_same = || a.zip(b).is_some_and(|(a, b)| a.means(b));
                !a_joined && !b_joined || is_same()
            })
    }
}

impl Text {
    /// `lines`: without the spans that must come back as they are.
    pub(crate) fn of<'a>(
        lines: impl Iterator<Item = &'a str>,
        languages: [Option<&str>; 2],
    ) -> Self {
        let lines: Vec<Line> = lines.map(|line| Line::of(line, languages)).collect();
        let mut places: HashMap<Value, Vec<usize>> = HashMap::new();
        for (at, line) in lines.iter().enumerate() {
            for value in line.numbers.iter().flat_map(|number| &number.values) {
                places.entry(value.clone()).or_default().push(at);
            }
        }
        Self { lines, places }
    }

    pub(crate) fn line(&self, at: usize) -> &Line {
        &self.lines[at]
    }

    /// Those that [`super::missing`] calls `name`.
    pub(crate) fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = One<'a>> {
        let all = self.lines.iter().flat_map(Line::all);
        all.filter(move |one| one.whole().written == name)
    }

    /// The lines that have one of `wanted`, and how often.
    pub(crate) fn lines_with(&self, wanted: &[One<'_>]) -> Vec<(usize, usize)> {
        let numbers = wanted.iter().map(|one| one.whole());
        let values =
            numbers.flat_map(|number| number.values.iter().chain(number.time.iter().flatten()));
        let mut lines: Vec<usize> = values
            .filter_map(|value| self.places.get(value))
            .flatten()
            .copied()
            .collect();
        lines.sort_unstable();
        lines.dedup();
        let lines = lines
            .into_iter()
            .map(|at| (at, self.lines[at].times(wanted)));
        lines.filter(|(_, times)| *times > 0).collect()
    }

    pub(crate) fn times(&self, one: One<'_>) -> usize {
        self.lines_with(&[one]).iter().map(|(_, times)| times).sum()
    }
}

impl Line {
    /// `text`: without the spans that must come back as they are.
    pub(crate) fn of(text: &str, languages: [Option<&str>; 2]) -> Self {
        let text = normalize(text);
        let all = numbers(&text, are_covered(languages));
        // Those that add up have the same place.
        let sums: Vec<&[Number]> = all.chunk_by(|a, b| a.place == b.place).collect();
        let end = |parts: &[Number]| {
            let scale = scale_of(&parts[0], &text).map(|scale| scale.end);
            scale.unwrap_or(0).max(parts[0].place.end)
        };
        let mut joined: Vec<bool> = sums
            .windows(2)
            .map(|pair| text.get(end(pair[0])..pair[1][0].place.start))
            .map(|between| between.is_some_and(is_range))
            .collect();
        joined.push(false);
        let is_joined = |i: usize| joined.get(i) == Some(&true);
        let mut whole: Vec<Whole> = sums.iter().map(|parts| Whole::of(parts, &text)).collect();
        for (i, number) in whole.iter_mut().enumerate() {
            let after_dash = i > 0 && is_joined(i - 1);
            // Not 2026-12-24
            number.is_joined = is_joined(i) && !after_dash && !is_joined(i + 1);
            if after_dash {
                number.sign = None;
            }
        }
        Self { numbers: whole }
    }

    pub(crate) fn all(&self) -> impl Iterator<Item = One<'_>> {
        let places: Range<usize> = 0..self.numbers.len();
        places.map(|at| One { line: self, at })
    }

    /// How many numbers of this line are one of `wanted`.
    pub(crate) fn times(&self, wanted: &[One<'_>]) -> usize {
        let is_it = |one: &One<'_>| wanted.iter().any(|wanted| one.is(*wanted));
        match self.all().filter(is_it).count() {
            0 => usize::from(wanted.iter().any(|one| self.has_time(one.whole()))),
            count => count,
        }
    }

    /// "2:30 pm" for 14.30
    fn has_time(&self, wanted: &Whole) -> bool {
        let is_there = |part: &Value| {
            let mut all = self.numbers.iter();
            all.any(|number| number.sign.is_none() && number.likely.contains(part))
        };
        let time = wanted.time.as_ref();
        time.is_some_and(|time| time.iter().all(is_there))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(number: &str, text: &str) -> usize {
        let line = |text| Line::of(text, [Some("en"), Some("de")]);
        let (wanted, line) = (line(number), line(text));
        let wanted: Vec<_> = wanted.all().take(1).collect();
        line.times(&wanted)
    }

    #[test]
    fn a_number_is_counted_on_its_own() {
        for (number, text, expected) in [
            ("25", "Es kostet 25 Euro.", 1),
            ("25", "25 Stühle zu 25,00 Euro", 2),
            ("25", "3. Januar 2025, 1.250 Euro, 0171 2512345", 0),
            ("1,234", "1.234 Euro, 1234 Stück", 2),
            ("16 billion", "160亿", 1),
            ("16 billion", "16 Millionen", 0),
            ("24.12.", "24. Dezember", 1),
            ("24.12.", "23. Dezember", 0),
            ("24", "24.12.2026", 1),
            ("25", "fünfundzwanzig", 0),
            ("25", "", 0),
        ] {
            assert_eq!(times(number, text), expected, "{number}: {text}");
        }
    }

    /// The first number of both texts, each as a whole, and whether they
    /// are the same.
    #[test]
    fn a_number_is_counted_with_all_that_belongs_to_it() {
        for (is_same, wanted, text) in [
            // Separators
            (false, "25", "25.000 Euro"),
            (false, "25", "25,000 Euro"),
            (true, "25", "25,0 Euro"),
            (true, "25,000", "25.000 Euro"),
            (true, "25,000", "25 000 Euro"),
            (true, "25,000", "25000 Euro"),
            (true, "25000", "25.000 Euro"),
            (false, "25,000", "25 Euro"),
            (true, "2.5", "2,5 kg"),
            (false, "2.5", "2 kg"),
            (false, "2.5", "25 kg"),
            // Signs
            (false, "25", "-25 °C"),
            (false, "25", "bei −25 °C"),
            (false, "25", "–25 °C"),
            (false, "25", "-$25"),
            (false, "25", "(-25)"),
            (false, "25", "±25"),
            (false, "-25", "25 °C"),
            (true, "-25", "−25 °C"),
            (true, "-$25", "-25 $"),
            (true, "25", "- 25 Stühle"),
            (true, "25", "A-25"),
            (true, "25", "Preis – 25 Euro"),
            // Ranges
            (false, "25", "25-30 Euro"),
            (false, "25", "25 – 30 Euro"),
            (false, "25", "25 €–30 €"),
            (false, "25", "25~30"),
            (false, "25-30", "25 Euro"),
            (false, "25-30", "25-40 Euro"),
            (true, "25-30", "25 – 30 Euro"),
            (true, "25-30", "25 bis 30 Euro"),
            (true, "25 to 30", "25–30 Euro"),
            (true, "25%-30%", "25-30 %"),
            // Scales
            (false, "25", "25 Mio. Euro"),
            (false, "25", "25 Millionen Euro"),
            (false, "25", "25 Tsd. Euro"),
            (false, "25", "25k"),
            (false, "25", "25万"),
            (false, "25 million", "25 Euro"),
            (false, "25 Mio.", "25 Euro"),
            (false, "25 million", "25 Mrd. Euro"),
            (true, "25 million", "25 Mio. Euro"),
            (true, "25 million", "25.000.000 Euro"),
            (true, "25k", "25.000 Euro"),
            (true, "120 million", "1億2000万"),
            (false, "100 million", "1億2000万"),
            // Dates and times
            (true, "24-12-2026", "24.12.2026"),
            (true, "2026-12-24", "24.12.2026"),
            (true, "2015 thousands came", "2015 kamen Tausende"),
            (true, "24", "am 24.12. um 15 Uhr"),
            (false, "24", "24.12 Euro"),
            (true, "17 Uhr", "5 pm"),
            (true, "14.30", "2:30 pm"),
            (false, "14.30", "2 pm"),
            (false, "14.30", "-14 °C, 30 Grad"),
            (false, "16.05", "4 Euro"),
        ] {
            let count = times(wanted, text);
            assert_eq!(count, usize::from(is_same), "{wanted}: {text}");
        }
        // The end of a range has no sign, and a sum counts once.
        let line = |text| Line::of(text, [Some("en"), Some("de")]);
        let (wanted, range) = (line("25 to 30"), line("25 -30"));
        let end: Vec<_> = wanted.all().skip(1).collect();
        assert_eq!(range.times(&end), 1);
        assert_eq!(times("120 million", "1億2000万, 1億2000万"), 2);
    }
}
