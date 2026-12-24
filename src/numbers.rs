//! Compares the numbers of a text with those of its translation.
//!
//! Languages write one number in many ways: 1,234.56 and 1.234,56,
//! 16 billion and 160亿, 24.12. and December 24. So every number gets all
//! the values it can mean, and it is missing only if none of them is in
//! the result.

use std::cell::LazyCell;
use std::collections::HashSet;
use std::ops::Range;

use crate::scan::digit;

/// Digits without zeros at either end, times a power of ten. Zero has no
/// digits.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Value {
    digits: String,
    exponent: i32,
}

impl Value {
    fn new(digits: &str, exponent: i32) -> Self {
        let digits = digits.trim_start_matches('0');
        let short = digits.trim_end_matches('0');
        Self {
            digits: short.to_string(),
            exponent: if short.is_empty() {
                0
            } else {
                exponent + (digits.len() - short.len()) as i32
            },
        }
    }

    fn of(number: u32) -> Self {
        Self::new(&number.to_string(), 0)
    }

    fn as_f64(&self) -> f64 {
        self.digits.parse::<f64>().unwrap_or(0.0) * 10f64.powf(f64::from(self.exponent))
    }

    /// `None` for fractions and numbers beyond any date or time.
    fn as_small(&self) -> Option<u32> {
        let zeros = usize::try_from(self.exponent).ok()?;
        if self.digits.len() + zeros > 6 {
            return None;
        }
        format!("0{}{}", self.digits, "0".repeat(zeros))
            .parse()
            .ok()
    }
}

struct Number {
    /// With ASCII digits, without a scale word.
    token: String,
    /// Where it is, with its scale word and what it is added to.
    place: Range<usize>,
    /// Everything it can mean.
    values: Vec<Value>,
    /// The same without its scale word.
    plain: Vec<Value>,
    /// The numbers it is made of: 24, 12 and 2026 in 24.12.2026.
    components: Vec<Value>,
    /// The character after it.
    next: Option<char>,
    /// Its own size, scaled only if the scale word is clear.
    size: f64,
    /// It has no scale word, or one that can mean nothing else.
    clear: bool,
}

impl Number {
    fn plain_digits(token: &str, place: Range<usize>) -> Self {
        let value = Value::new(token, 0);
        Self {
            token: token.to_string(),
            place,
            size: value.as_f64(),
            values: vec![value.clone()],
            plain: vec![value],
            components: Vec::new(),
            next: None,
            clear: true,
        }
    }

    /// Whether its parts are numbers of their own in the other text, one
    /// after the other: `3.74` for "3ドル74セント", `41.5` for "41時間半".
    /// Otherwise they say nothing: `4,750` and `4,570` only begin with the
    /// same digit.
    fn is_split(&self, other: &Alone) -> bool {
        let there = |part: &Value| other.values.contains(part);
        match self.components.as_slice() {
            [] => false,
            [whole, _] if self.has_half() => there(whole),
            // `.35`, or 35 cents
            [whole, fraction] if whole.as_small() == Some(0) => there(fraction),
            parts => {
                let mut pairs = parts.windows(2);
                pairs.all(|pair| other.pairs.contains(&[&pair[0], &pair[1]]))
                    || parts.iter().any(there) && moment_is_there(self, &other.values)
            }
        }
    }

    /// `41.5`, which can be "41 and a half".
    fn has_half(&self) -> bool {
        self.token.ends_with(".5") || self.token.ends_with(",5")
    }

    fn digits(&self) -> String {
        only_digits(&self.token)
    }

    /// Other ways to write a year: 90 for 1990, the 20th century for the
    /// 1900s, 2533 in Thailand. `1,990` is none.
    fn as_year(&self) -> Vec<Value> {
        let mut found = Vec::new();
        if !self.token.chars().all(char::is_numeric) {
            return found;
        }
        for year in self.values.iter().filter_map(Value::as_small) {
            if (1000..=2999).contains(&year) {
                found.push(Value::of(year % 100));
                found.push(Value::of(year + 543));
                if year % 10 == 0 {
                    found.push(Value::of(year / 100 + 1));
                }
            }
        }
        found
    }

    /// Day and month, or hour and minute, of `24.12.`, `14.30`, `0430`.
    fn as_moment(&self) -> Option<[u32; 2]> {
        let [a, b] = self.components.as_slice() else {
            return None;
        };
        let (a, b) = (a.as_small()?, b.as_small()?);
        let date = self.next == Some('.') && self.token.contains('.') && a <= 31 && b <= 12;
        let time = is_clock_time(&self.token) && a <= 24 && b <= 59;
        (date || time).then_some([a, b])
    }
}

/// What the numbers of a text can mean, without their parts.
struct Alone<'a> {
    values: HashSet<&'a Value>,
    /// The same for each number and the next one.
    pairs: HashSet<[&'a Value; 2]>,
}

impl<'a> Alone<'a> {
    fn new(numbers: &'a [Number]) -> Self {
        let pairs = numbers.windows(2).flat_map(|pair| {
            let [first, second] = pair else {
                return Vec::new();
            };
            let first = first.values.iter();
            first
                .flat_map(|a| second.values.iter().map(move |b| [a, b]))
                .collect()
        });
        Self {
            values: numbers.iter().flat_map(|n| &n.values).collect(),
            pairs: pairs.collect(),
        }
    }
}

/// `9.05`, `14,30` or four digits.
fn is_clock_time(token: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    match token.split_once(['.', ',']) {
        Some((hour, minute)) => {
            hour.len() <= 2 && minute.len() == 2 && digits(hour) && digits(minute)
        }
        None => token.len() == 4 && digits(token),
    }
}

fn is_recent_year(token: &str) -> bool {
    token.len() == 4
        && (token.starts_with("19") || token.starts_with("20"))
        && token.bytes().all(|b| b.is_ascii_digit())
}

fn only_digits(text: &str) -> String {
    text.chars().filter(char::is_ascii_digit).collect()
}

// ===================================================================
// Scale words
// ===================================================================

/// Words that multiply the number before them, written exactly so.
/// `false`: the word also means something else (metres, "am" in German,
/// Spanish "mil"), so the unscaled value counts too.
const WORDS: &[(i32, bool, &[&str])] = &[
    (12, true, &["trillion", "trillions", "billón"]),
    (
        9,
        true,
        &[
            "mil millones",
            "miles de millones",
            "mil milhões",
            "billion",
            "billions",
            "bn",
            "mrd",
            "mld",
            "млрд",
        ],
    ),
    (7, true, &["crore", "crores"]),
    (
        6,
        true,
        &["millón", "milhão", "milione", "milioni", "mln", "млн"],
    ),
    (6, false, &["mio", "M", "m", "mn"]),
    (5, true, &["lakh", "lakhs"]),
    (
        3,
        true,
        &[
            "thousand",
            "thousands",
            "tausend",
            "tsd",
            "milliers",
            "тыс",
            "тис",
            "tis",
        ],
    ),
    (3, false, &["k", "K", "bin", "mil", "mille", "mila"]),
];

/// Beginnings of words that are inflected: Milliarde, Milliarden,
/// miliardů.
const STEMS: &[(&str, i32)] = &[
    ("trilli", 12),
    ("trily", 12),
    ("трилл", 12),
    ("трил", 12),
    ("billionen", 12),
    ("bilion", 12),
    ("billones", 12),
    ("milliard", 9),
    ("miliard", 9),
    ("milyar", 9),
    ("миллиард", 9),
    ("мільярд", 9),
    ("million", 6),
    ("millon", 6),
    ("milion", 6),
    ("milyon", 6),
    ("milhões", 6),
    ("миллион", 6),
    ("мільйон", 6),
    ("тысяч", 3),
    ("тисяч", 3),
    ("tisíc", 3),
];

/// Chinese, Japanese and Korean, longest first.
const EAST_ASIAN: &[(&str, i32)] = &[
    ("万亿", 12),
    ("萬億", 12),
    ("兆", 12),
    ("조", 12),
    ("千亿", 11),
    ("千億", 11),
    ("천억", 11),
    ("百亿", 10),
    ("百億", 10),
    ("백억", 10),
    ("十亿", 9),
    ("十億", 9),
    ("십억", 9),
    ("亿", 8),
    ("億", 8),
    ("억", 8),
    ("千万", 7),
    ("천만", 7),
    ("百万", 6),
    ("백만", 6),
    ("十万", 5),
    ("万", 4),
    ("萬", 4),
    ("만", 4),
    ("千", 3),
    ("천", 3),
];

/// 千 and 兆 before these are parts of a unit: 千米, 兆瓦.
const UNITS_AFTER: &[(&str, &str)] = &[("千", "米克瓦卡赫伏帕焦兆"), ("兆", "瓦赫字比帕焦欧")];

const INDIC: &[(&str, i32)] = &[
    ("हज़ार", 3),
    ("हज़ार", 3),
    ("हजार", 3),
    ("হাজার", 3),
    ("लाख", 5),
    ("লাখ", 5),
    ("লক্ষ", 5),
    ("करोड़", 7),
    ("करोड़", 7),
    ("कोटी", 7),
    ("কোটি", 7),
];

/// The languages whose scale words are all in the tables.
const COVERED: [&str; 13] = [
    "en", "de", "tr", "fr", "es", "it", "pt", "cs", "ru", "uk", "zh", "ja", "ko",
];

struct Scale {
    exponent: i32,
    /// The word means nothing else.
    sure: bool,
    end: usize,
}

fn starts_with(text: &[char], at: usize, word: &str) -> Option<usize> {
    let mut end = at;
    for c in word.chars() {
        if text.get(end) != Some(&c) {
            return None;
        }
        end += 1;
    }
    Some(end)
}

/// The scale word after a number that ends at `at`.
fn scale(text: &[char], at: usize) -> Option<Scale> {
    let mut start = at + usize::from(text.get(at) == Some(&' '));
    start += usize::from(matches!(text.get(start), Some('余' | '多')));
    for (word, exponent) in EAST_ASIAN {
        if let Some(end) = starts_with(text, start, word) {
            let units = UNITS_AFTER.iter().find(|(w, _)| w == word);
            let unit = units
                .is_some_and(|(_, units)| text.get(end).is_some_and(|next| units.contains(*next)));
            if !unit {
                return Some(Scale {
                    exponent: *exponent,
                    sure: true,
                    end,
                });
            }
        }
    }
    for (word, exponent) in INDIC {
        if let Some(end) = starts_with(text, at + 1, word) {
            return Some(Scale {
                exponent: *exponent,
                sure: false,
                end,
            });
        }
    }
    let gap = matches!(text.get(at), Some(' ' | '\u{a0}' | '\u{202f}' | '-'));
    let start = at + usize::from(gap);
    let letter = |c: &&char| c.is_alphanumeric() && digit(**c).is_none();
    let end = spanish_thousand_millions(text, start).unwrap_or_else(|| {
        start
            + text[start.min(text.len())..]
                .iter()
                .take_while(letter)
                .count()
    });
    let word: String = text.get(start..end)?.iter().collect();
    let lower = word.to_lowercase();
    let find = |word: &str| {
        WORDS
            .iter()
            .find(|(.., words)| words.contains(&word))
            .map(|(exponent, sure, _)| (*exponent, *sure))
    };
    // "M" alone is a million, "m" may be a metre.
    let inflected = || {
        STEMS
            .iter()
            .find(|(stem, _)| lower.starts_with(stem))
            .map(|(_, exponent)| (*exponent, true))
    };
    let long = word.chars().nth(1).is_some();
    let (exponent, sure) = find(&word)
        .or_else(|| long.then(|| find(&lower)).flatten())
        .or_else(inflected)?;
    Some(Scale {
        exponent,
        sure,
        end,
    })
}

/// `mil millones`, `miles de millones`, `mil milhões`: the end of it.
fn spanish_thousand_millions(text: &[char], at: usize) -> Option<usize> {
    let second = starts_with(text, at, "mil ").or_else(|| starts_with(text, at, "miles de "))?;
    let stem = starts_with(text, second, "mil")?;
    let letters = text[stem..].iter();
    let ending = letters
        .take_while(|c| c.is_ascii_lowercase() || **c == 'õ')
        .count();
    (ending > 0).then_some(stem + ending)
}

// ===================================================================
// Reading numbers
// ===================================================================

/// ASCII digits for the digits of every script, one kind of separators,
/// and none of the stray spaces of `$2 ,600`.
fn normalize(text: &str) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let is_digit = |i: usize| chars.get(i).is_some_and(|c| digit(*c).is_some());
    let is_group = |i: usize| (i..i + 3).all(is_digit) && !is_digit(i + 3);
    for (i, c) in chars.iter().enumerate() {
        let after_digit = i > 0 && is_digit(i - 1);
        match c {
            '．' | '٫' => out.push('.'),
            '٬' => out.push(','),
            '，' | '،' if after_digit && is_group(i + 1) => out.push(','),
            '，' => out.extend([',', ' ']),
            '・' | '·' if after_digit && is_digit(i + 1) => out.push('.'),
            ' ' if after_digit
                && matches!(chars.get(i + 1), Some('.' | ',' | '．'))
                && is_digit(i + 2) => {}
            c => out.push(
                digit(*c)
                    .and_then(|value| char::from_digit(value, 10))
                    .unwrap_or(*c),
            ),
        }
    }
    out
}

fn digits_at(text: &[char], at: usize) -> usize {
    let rest = text.get(at..).unwrap_or_default().iter();
    rest.take_while(|c| c.is_ascii_digit()).count()
}

/// Separators of groups of three that are no point or comma.
fn is_group_space(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\'' | '’')
}

/// The end of the number that starts at `at`: `1 234 567,89`, or digits
/// with points and commas.
fn token_end(text: &[char], at: usize) -> usize {
    let is = |i: usize, test: fn(char) -> bool| text.get(i).is_some_and(|c| test(*c));
    let point = |i: usize| is(i, |c| c == '.' || c == ',') && digits_at(text, i + 1) > 0;
    let first = digits_at(text, at);
    let mut end = at + first;
    if first <= 3 {
        let mut grouped = false;
        while is(end, is_group_space) && digits_at(text, end + 1) == 3 {
            end += 4;
            grouped = true;
        }
        if grouped {
            if point(end) {
                end += 1 + digits_at(text, end + 1);
            }
            return end;
        }
    }
    while point(end) {
        end += 1 + digits_at(text, end + 1);
    }
    end
}

/// The values a written number can have as one number, and the numbers it
/// is made of: 1575 and 76 in `1,575.76`, 4 and 750 in `4,750`.
fn readings(token: &str) -> (Vec<(String, i32)>, Vec<String>) {
    let parts: Vec<&str> = token
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() == 1 {
        return (vec![(token.to_string(), 0)], Vec::new());
    }
    let all = parts.concat();
    let groups_of_digits = || parts.iter().map(ToString::to_string).collect();
    let whole_and_fraction = || {
        let (last, whole) = parts.split_last().expect("at least two parts");
        vec![whole.concat(), last.to_string()]
    };
    let marks: Vec<char> = token.chars().filter(|c| !c.is_ascii_digit()).collect();
    let last = parts[parts.len() - 1];
    let decimals = -(last.len() as i32);
    if marks.iter().any(|c| is_group_space(*c)) {
        let fraction = marks.last().is_some_and(|c| !is_group_space(*c));
        return if fraction {
            (vec![(all, decimals)], whole_and_fraction())
        } else {
            (vec![(all, 0)], groups_of_digits())
        };
    }
    let middle = &parts[1..parts.len() - 1];
    let groups = parts[0].len() <= 3 && parts[1..].iter().all(|part| part.len() == 3);
    let same = |marks: &[char]| marks.iter().all(|c| *c == marks[0]);
    if marks.len() == 1 {
        return if groups && parts[0] != "0" {
            (vec![(all.clone(), decimals), (all, 0)], groups_of_digits())
        } else {
            (vec![(all, decimals)], whole_and_fraction())
        };
    }
    if same(&marks) {
        // 12,34,567
        let indian = marks[0] == ','
            && parts[0].len() <= 2
            && last.len() == 3
            && middle.iter().all(|part| part.len() == 2);
        if groups || indian {
            return (vec![(all, 0)], groups_of_digits());
        }
    } else if same(&marks[..marks.len() - 1])
        && middle.iter().all(|part| (2..=3).contains(&part.len()))
    {
        return (vec![(all, decimals)], whole_and_fraction());
    }
    // 24.12.2026 is a list of numbers.
    (Vec::new(), groups_of_digits())
}

/// `0430`, `1830`
fn military_time(token: &str) -> Option<[Value; 2]> {
    if token.len() != 4 || !token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (hour, minute) = token.split_at(2);
    let plausible = hour != "19" && hour != "20" && hour < "24" && minute < "60";
    plausible.then(|| [Value::new(hour, 0), Value::new(minute, 0)])
}

/// How the halves of a day are written behind an hour, and before it.
const MORNING: (&str, [&str; 5]) = ("am", ["上午", "早上", "凌晨", "午前", "오전"]);
const AFTERNOON: (&str, [&str; 5]) = ("pm", ["下午", "晚上", "午后", "午後", "오후"]);

/// Whether the number is an hour with this half of the day: `5 pm`,
/// `5:30 p.m.`, `下午5点`.
fn is_hour_in(half: (&str, [&str; 5]), text: &[char], place: &Range<usize>) -> bool {
    let mut end = place.end;
    if text.get(end) == Some(&':') && digits_at(text, end + 1) == 2 {
        end += 3;
    }
    end += usize::from(matches!(text.get(end), Some(' ' | '\u{a0}' | '\u{202f}')));
    let after: String = text.iter().skip(end).take(4).collect();
    let after = after.to_lowercase();
    let start = place.start - usize::from(place.start > 0 && text[place.start - 1] == ' ');
    let is_before =
        |word: &str| start >= 2 && text[start - 2..start].iter().copied().eq(word.chars());
    let (short, words) = half;
    after
        .strip_prefix(short)
        .is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
        || after.starts_with(&format!("{}.m", &short[..1]))
        || words.into_iter().any(is_before)
}

/// The hour of `5 pm` or `5.30 pm` on a clock with 24 hours, alone and
/// with its minutes.
fn afternoon(text: &[char], place: &Range<usize>, token: &str) -> Option<[Value; 2]> {
    let (hour, minutes) = token.split_once(['.', ',']).unwrap_or((token, ""));
    let hour: u32 = hour.parse().ok()?;
    let is_one = (1..12).contains(&hour) && is_hour_in(AFTERNOON, text, place);
    is_one.then(|| {
        let with_minutes = format!("{}{minutes}", hour + 12);
        let exponent = -(minutes.len() as i32);
        [Value::of(hour + 12), Value::new(&with_minutes, exponent)]
    })
}

/// `20.30` for an `8.30` that may be in the evening, `0.30` for `12.30 am`.
fn on_24_hours(text: &[char], place: &Range<usize>, token: &str) -> Option<Value> {
    let (hour, minutes) = token.split_once(['.', ','])?;
    if !is_clock_time(token) || minutes >= "60" {
        return None;
    }
    let hour = match hour.parse().ok()? {
        hour @ 1..=11 if !is_hour_in(MORNING, text, place) => hour + 12,
        12 if is_hour_in(MORNING, text, place) => 0,
        _ => return None,
    };
    Some(Value::new(&format!("{hour}{minutes}"), -2))
}

/// `21.05.` for `21.5.`, and the other way round.
fn other_date(token: &str, next: Option<char>) -> Option<Value> {
    let (day, month) = token.split_once('.').filter(|_| next == Some('.'))?;
    let is_in = |part: &str, last: u32| part.parse().is_ok_and(|n| (1..=last).contains(&n));
    if month.len() > 2 || !is_in(day, 31) || !is_in(month, 12) {
        return None;
    }
    match month.strip_prefix('0') {
        Some(short) => Some(Value::new(&format!("{day}{short}"), -1)),
        None if month.len() == 1 => Some(Value::new(&format!("{day}0{month}"), -2)),
        None => None,
    }
}

/// `75折` and `7.5折`: 25 % off.
fn discount(next: Option<char>, value: f64) -> Option<Value> {
    let percent = if value < 10.0 { 10.0 * value } else { value };
    let is_one = next == Some('折') && (1.0..100.0).contains(&percent);
    is_one.then(|| Value::of((100.0 - percent).round() as u32))
}

/// Japanese eras: 平成30年 is 2018, and nothing in the result says 30.
const ERAS: [&str; 5] = ["平成", "昭和", "令和", "大正", "明治"];

fn follows_era(text: &[char], at: usize) -> bool {
    let before = at - usize::from(at > 0 && text[at - 1] == ' ');
    before >= 2 && {
        let word: String = text[before - 2..before].iter().collect();
        ERAS.contains(&word.as_str())
    }
}

/// Numbers that add up: `1億2000万`, `2 bin 500`.
struct Sum {
    /// Where they are in the list.
    members: Vec<usize>,
    end: usize,
    total: f64,
    /// The scale of the last one: what follows has to be smaller.
    unit: f64,
}

/// All numbers of a normalized text. `covered`: both languages are among
/// [`COVERED`].
fn numbers(text: &[char], covered: bool) -> Vec<Number> {
    let mut places = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if text[at].is_ascii_digit() {
            let end = token_end(text, at);
            places.push(at..end);
            at = end;
        } else {
            at += 1;
        }
    }
    let mut out: Vec<Number> = Vec::new();
    let mut sum: Option<Sum> = None;
    for (i, place) in places.iter().enumerate() {
        if follows_era(text, place.start) {
            continue;
        }
        let token: String = text[place.clone()].iter().collect();
        let (readings, parts) = readings(&token);
        if readings.is_empty() {
            let mut start = place.start;
            for part in parts {
                let end = start + part.len();
                out.push(Number::plain_digits(&part, start..end));
                start = end + 1;
            }
            sum = None;
            continue;
        }
        let scale = scale(text, place.end);
        let read = |exponent: i32| {
            let values = readings.iter();
            values.map(move |(digits, e)| Value::new(digits, e + exponent))
        };
        let plain: Vec<Value> = read(0).collect();
        // "in 2015 thousands came", but not 2000万.
        let clear = scale.as_ref().is_none_or(|scale| {
            covered && scale.sure && !(is_recent_year(&token) && text[scale.end - 1] < '\u{3000}')
        });
        let mut values: Vec<Value> = match &scale {
            Some(scale) => read(scale.exponent).collect(),
            None => plain.clone(),
        };
        if !clear {
            values.extend(plain.iter().cloned());
        }
        let size = if clear { &values } else { &plain };
        let size = size.iter().map(Value::as_f64).fold(0.0, f64::max);
        values.extend(afternoon(text, place, &token).into_iter().flatten());
        if scale.is_none() {
            values.extend(on_24_hours(text, place, &token));
        }
        values.extend(discount(text.get(place.end).copied(), size));
        values.extend(other_date(&token, text.get(place.end).copied()));
        let mut components = Vec::new();
        if scale.is_none() || !clear {
            components.extend(parts.iter().map(|part| Value::new(part, 0)));
            if let Some(time) = military_time(&token) {
                components = time.to_vec();
            }
            // 12 to 14 million
            if let Some(next) = places.get(i + 1) {
                let between = &text[place.end..next.start];
                let sentence_ends = between
                    .windows(2)
                    .any(|w| matches!(w[0], '.' | '!' | '?' | ';' | '\n') && w[1].is_whitespace());
                if between.len() <= 14 && !sentence_ends {
                    if let Some(shared) = self::scale(text, next.end) {
                        values.extend(read(shared.exponent));
                    }
                }
            }
        }
        let end = scale.as_ref().filter(|_| clear).map(|scale| scale.end);
        let mut number = Number {
            token,
            place: place.start..end.unwrap_or(place.end),
            values,
            plain,
            components,
            next: text.get(place.end).copied(),
            size,
            clear,
        };
        let me = out.len();
        let follows = |sum: &Sum| {
            let gap = &text[sum.end..place.start];
            (gap.is_empty() || gap == [' ']) && size < sum.unit
        };
        let sizes = number.values.iter().map(Value::as_f64);
        let (members, total) = match sum.take().filter(follows) {
            Some(mut before) => {
                // Behind "1 milyon", "250 bin" is hardly 250.
                let fitting = sizes.filter(|size| *size < before.unit);
                let total = before.total + fitting.fold(size, f64::max);
                let value = Value::new(&format!("{:.0}", total.round_ties_even()), 0);
                number.place.start = out[before.members[0]].place.start;
                for member in &before.members {
                    out[*member].values.push(value.clone());
                    out[*member].place = number.place.clone();
                }
                number.values.push(value);
                before.members.push(me);
                (before.members, total)
            }
            None => (vec![me], sizes.fold(0.0, f64::max)),
        };
        sum = scale.map(|scale| Sum {
            members,
            end: scale.end,
            total,
            unit: 10f64.powf(f64::from(scale.exponent)),
        });
        out.push(number);
    }
    out
}

/// Phone, account and card numbers: digits with up to three separators
/// between them, as one string each.
fn digit_runs(text: &[char]) -> Vec<String> {
    let mut rest: Vec<char> = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with(&['(', '0', ')']) {
            at += 3;
        } else {
            rest.push(text[at]);
            at += 1;
        }
    }
    let separator =
        |c: &&char| matches!(c, ' ' | '\u{a0}' | '(' | ')' | '.' | ',' | '/' | '–' | '-');
    let mut runs = Vec::new();
    let mut at = 0;
    while at < rest.len() {
        let mut run = String::new();
        while rest.get(at).is_some_and(char::is_ascii_digit) {
            run.push(rest[at]);
            at += 1;
            let gap = rest[at..].iter().take(3).take_while(separator).count();
            if rest.get(at + gap).is_some_and(char::is_ascii_digit) {
                at += gap;
            }
        }
        if run.len() >= 6 {
            runs.push(run);
        }
        at += 1;
    }
    runs
}

// ===================================================================
// Numbers in words
// ===================================================================

/// 13 to 19, then 20, 30 and so on up to 90. `|` separates two ways to
/// write one. Compounds contain them: "fünfundzwanzig", "veinticinco".
#[rustfmt::skip]
const SPELLED: &[(&str, &str, &str)] = &[
    ("en", "thirteen fourteen fifteen sixteen seventeen eighteen nineteen",
           "twenty thirty forty fifty sixty seventy eighty ninety"),
    ("de", "dreizehn vierzehn fünfzehn sechzehn siebzehn achtzehn neunzehn",
           "zwanzig dreißig|dreissig vierzig fünfzig sechzig siebzig achtzig neunzig"),
    ("tr", "on_üç on_dört on_beş on_altı on_yedi on_sekiz on_dokuz",
           "yirmi otuz kırk elli altmış yetmiş seksen doksan"),
    ("fr", "treize quatorze quinze seize dix-sept dix-huit dix-neuf",
           "vingt trent quarant cinquant soixant soixante-|septant quatre-vingt|huitant quatre-vingt|nonant"),
    ("es", "trece catorce quince dieciséis diecisiete dieciocho diecinueve",
           "veint treinta cuarenta cincuenta sesenta setenta ochenta noventa"),
    ("it", "tredici quattordici quindici sedici diciassette diciotto diciannove",
           "vent trent quarant cinquant sessant settant ottant novant"),
    ("pt", "treze quatorze|catorze quinze dezesseis|dezasseis dezessete|dezassete dezoito dezenove|dezanove",
           "vinte trinta quarenta cinquenta sessenta setenta oitenta noventa"),
    ("nl", "dertien veertien vijftien zestien zeventien achttien negentien",
           "twintig dertig veertig vijftig zestig zeventig tachtig negentig"),
    ("sv", "tretton fjorton femton sexton sjutton arton nitton",
           "tjugo trettio fyrtio femtio sextio sjuttio åttio nittio"),
    ("da", "tretten fjorten femten seksten sytten atten nitten",
           "tyve tredive fyrre halvtreds tres halvfjerds firs halvfems"),
    ("no", "tretten fjorten femten seksten sytten atten nitten",
           "tjue|tyve tretti|tredve førti femti seksti sytti åtti nitti"),
    ("cs", "třináct čtrnáct patnáct šestnáct sedmnáct osmnáct devatenáct",
           "dvace|dvacít třice|třicít čtyřice|čtyřicít padesát šedesát sedmdesát osmdesát devadesát"),
    ("ru", "тринадцат четырнадцат пятнадцат шестнадцат семнадцат восемнадцат девятнадцат",
           "двадцат тридцат сорок пятьдесят|пятидесят шестьдесят|шестидесят семьдесят|семидесят восемьдесят|восьмидесят девяност"),
    ("uk", "тринадцят чотирнадцят п'ятнадцят шістнадцят сімнадцят вісімнадцят дев'ятнадцят",
           "двадцят тридцят сорок п'ятдесят шістдесят сімдесят вісімдесят дев'яност"),
    ("ko", "열세|열셋|십삼 열네|열넷|십사 열다섯|십오 열여섯|십육 열일곱|십칠 열여덟|십팔 열아홉|십구",
           "스물|스무|이십 서른|삼십 마흔|사십 쉰|오십 예순|육십 일흔|칠십 여든|팔십 아흔|구십"),
];

/// The numbers from 13 to 99 that `text` has in words of that language, or
/// of any if it isn't known.
fn spelled(text: &[char], language: Option<&str>) -> HashSet<usize> {
    let text = text.iter().collect::<String>().to_lowercase();
    let all = SPELLED.iter().map(|(code, ..)| *code).chain(["zh"]);
    let languages = language.map_or_else(|| all.collect(), |code| vec![code]);
    let is_there = |number: &usize| {
        let mut languages = languages.iter();
        languages.any(|language| is_spelled(*number, &text, language))
    };
    (13..100).filter(is_there).collect()
}

/// `number`: 13 to 99. Of a compound only the tens are looked for.
fn is_spelled(number: usize, text: &str, language: &str) -> bool {
    let (tens, ones) = (number / 10, number % 10);
    if matches!(language, "zh" | "ja") {
        let digit = |n: usize| "一二三四五六七八九".chars().nth(n.wrapping_sub(1));
        let tens = digit(tens).filter(|_| tens > 1);
        let word: String = tens.into_iter().chain(['十']).chain(digit(ones)).collect();
        return text.contains(&word);
    }
    let Some((_, teens, round)) = SPELLED.iter().find(|(code, ..)| language == *code) else {
        return false;
    };
    let word = if tens == 1 {
        teens.split(' ').nth(ones - 3)
    } else {
        round.split(' ').nth(tens - 2)
    };
    word.is_some_and(|word| {
        let mut ways = word.split('|');
        ways.any(|way| text.contains(&way.replace('_', " ")))
    })
}

// ===================================================================
// Comparing
// ===================================================================

/// The numbers of `source` that are not in `output`, as written, with
/// ASCII digits.
///
/// Nothing is said about a number up to 12, which languages write as a
/// word, and about a small one that is only gone ("24 hours a day" → "rund
/// um die Uhr"). A larger one is missing if the output has a number
/// instead that nothing in the source explains, or if it has at least
/// four digits. `only_beside_new`: only the first of the two.
pub(crate) fn missing(
    source: &str,
    output: &str,
    languages: [Option<&str>; 2],
    only_beside_new: bool,
) -> Vec<String> {
    if !source.chars().any(|c| digit(c).is_some()) {
        return Vec::new();
    }
    let covered = are_covered(languages);
    let (source, output) = (normalize(source), normalize(output));
    let wanted = numbers(&source, covered);
    let got = numbers(&output, covered);

    let (wanted_alone, got_alone) = (Alone::new(&wanted), Alone::new(&got));
    let have = values_and_parts(&got, &wanted_alone);
    let explained = values_and_parts(&wanted, &got_alone);
    // A number whose scale word is unclear may stand for itself.
    let loose: HashSet<&Value> = got
        .iter()
        .filter(|n| !n.clear)
        .flat_map(|n| &n.plain)
        .collect();
    let years: Vec<Value> = wanted.iter().flat_map(Number::as_year).collect();
    let got_years: Vec<Value> = got.iter().flat_map(Number::as_year).collect();

    let (mut runs, mut output_runs) = (digit_runs(&source), digit_runs(&output));
    let is_shared = |run: &String, other: &String| {
        other.contains(run.trim_start_matches('0')) || run.contains(other.as_str())
    };
    let all_of_output = output_runs.clone();
    output_runs.retain(|other| runs.iter().any(|run| is_shared(run, other)));
    runs.retain(|run| all_of_output.iter().any(|other| is_shared(run, other)));
    let in_run = |number: &Number, runs: &[String]| {
        let digits = number.digits();
        runs.iter().any(|run| run.contains(&digits))
    };

    // Looked at only where a number seems to be missing or new.
    let source_words = LazyCell::new(|| spelled(&source, languages[0]));
    let output_words = LazyCell::new(|| spelled(&output, languages[1]));
    let is_among = |size: f64, words: &HashSet<usize>| {
        size.fract() == 0.0 && size < 100.0 && words.contains(&(size as usize))
    };

    // "at 4" → "um 16 Uhr", but not "at 4 am", and not if the 4 is there.
    let is_evening = |n: &Number| {
        (13.0..24.0).contains(&n.size) && n.size.fract() == 0.0 && {
            let hour = Value::of(n.size as u32 - 12);
            let is_it = |n: &&Number| n.values.iter().chain(&n.components).any(|v| *v == hour);
            let hours = || wanted.iter().filter(is_it);
            hours().count() > got.iter().filter(is_it).count()
                && hours().any(|n| !is_hour_in(MORNING, &source, &n.place))
        }
    };
    // Up to 12 only one with decimals counts, but not "11.7" for "11.7bn".
    let is_unscaled = |n: &Number| {
        let mut plain = wanted.iter().flat_map(|n| &n.plain);
        n.size <= 12.0 && plain.any(|v| n.plain.contains(v))
    };
    let is_found = |n: &Number| {
        n.values
            .iter()
            .any(|v| have.contains(v) || got_years.contains(v))
            || n.plain.iter().any(|v| loose.contains(v))
            || n.as_year().iter().any(|v| have.contains(v))
            || in_run(n, &runs)
            || n.is_split(&got_alone)
            || moment_is_there(n, &have)
    };
    // "two and a half" → "2.5", but not 7.5 → 2.5.
    let mut decimals = wanted.iter().filter(|n| n.size.fract() != 0.0);
    let halves_count = decimals.any(|n| !is_found(n));
    let new = got.iter().any(|n| {
        (n.size > 12.0 || n.size.fract() != 0.0 && (halves_count || !n.has_half()))
            && !n
                .values
                .iter()
                .any(|v| explained.contains(v) || years.contains(v))
            && !n.is_split(&wanted_alone)
            && !n.as_year().iter().any(|v| explained.contains(v))
            && !in_run(n, &output_runs)
            && !is_among(n.size, &source_words)
            && !is_evening(n)
            && !is_unscaled(n)
    });
    let is_missing = |n: &&Number| {
        let small = n.size <= 12.0 && n.size.fract() == 0.0;
        if small || is_found(n) {
            return false;
        }
        let long = n.digits().trim_matches('0').len() >= 4 && !is_recent_year(&n.token);
        (new || !only_beside_new && long) && !is_among(n.size, &output_words)
    };
    let mut places: Vec<_> = wanted.iter().filter(is_missing).map(|n| &n.place).collect();
    places.dedup();
    let written = |place: &Range<usize>| source[place.clone()].iter().collect();
    places.into_iter().map(written).collect()
}

fn are_covered(languages: [Option<&str>; 2]) -> bool {
    let mut languages = languages.iter().flatten();
    languages.clone().count() == 2 && languages.all(|code| COVERED.contains(code))
}

/// What the numbers of a text can mean, with the parts of those that the
/// other text has split.
fn values_and_parts<'a>(numbers: &'a [Number], other: &Alone) -> HashSet<&'a Value> {
    let split = numbers.iter().filter(|n| n.is_split(other));
    let parts = split.flat_map(|n| &n.components);
    numbers
        .iter()
        .flat_map(|n| &n.values)
        .chain(parts)
        .collect()
}

/// Months and hours up to 12 may be words, and 20.30 may be 8:30.
fn moment_is_there(number: &Number, have: &HashSet<&Value>) -> bool {
    let Some([a, b]) = number.as_moment() else {
        return false;
    };
    let there = |n: u32| have.contains(&Value::of(n));
    let twelve_hours = (12..=24).contains(&a) && there(a - 12);
    (a <= 12 || there(a) || twelve_hours) && (b <= 12 || there(b))
}

/// How often `text` has a number that [`missing`] named, on its own and in
/// digits, but maybe written in another way. The 25 in 2025 isn't one.
pub(crate) fn count(text: &str, number: &str, languages: [Option<&str>; 2]) -> usize {
    let covered = are_covered(languages);
    let (text, number) = (normalize(text), normalize(number));
    let (wanted, got) = (numbers(&number, covered), numbers(&text, covered));
    let (Some(number), alone) = (wanted.first(), Alone::new(&got)) else {
        return 0;
    };
    let is_it = |n: &&Number| n.values.iter().any(|value| number.values.contains(value));
    let count = got.iter().filter(is_it).count();
    if count > 0 {
        return count;
    }
    // "December 24" for 24.12.
    let have = got.iter().flat_map(|n| &n.values).collect();
    usize::from(number.is_split(&alone) || moment_is_there(number, &have))
}

/// Whether `text` holds a number that [`missing`] named.
pub(crate) fn mentions(text: &str, number: &str) -> bool {
    normalize(text).iter().collect::<String>().contains(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lost(from: &str, to: &str, source: &str, output: &str) -> Vec<String> {
        missing(source, output, [Some(from), Some(to)], false)
    }

    #[test]
    fn a_number_is_counted_on_its_own() {
        for (number, text, times) in [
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
            let languages = [Some("en"), Some("de")];
            assert_eq!(count(text, number, languages), times, "{number}: {text}");
        }
    }

    #[test]
    fn the_same_number_in_another_form_is_found() {
        let cases = [
            ("en", "zh", "$16 billion", "160亿美元"),
            ("en", "zh", "130,000 people", "13万人"),
            ("tr", "en", "1.200.000 kişi", "1.2 million people"),
            (
                "en",
                "de",
                "May 3, 2026 to May 5, 2026",
                "3. bis 5. Mai 2026",
            ),
            ("de", "en", "Tel. 030 / 12 34 56 78", "030 12345678"),
            ("en", "de", "3 files", "5 Dateien"),
            ("en", "zh", "2400 megawatts", "2400兆瓦"),
            ("en", "zh", "2400 km", "2400千米"),
            ("en", "de", "30 chairs", "dreißig Stühle"),
            ("en", "de", "24 hours a day", "rund um die Uhr"),
            ("en", "de", "the 1980s", "die Achtziger"),
            ("en", "de", "The 1990s", "die 90er"),
            ("fr", "de", "51,17 s", "51:17 s"),
            ("en", "ja", "$3.74", "3ドル74"),
            ("en", "de", "24.12.2026", "24. Dezember 2026"),
            ("en", "th", "in 1990", "2533"),
            ("en", "de", "the 1900s", "20. Jahrhundert"),
            ("en", "zh", "$2 ,600", "2600美元"),
            ("ja", "en", "０．５", "0.5"),
            ("hi", "en", "५० लोग", "50 people"),
            ("en", "zh", "12 to 14 million", "1200万到1400万"),
            ("ja", "en", "1億2000万円", "120 million yen"),
            ("cs", "uk", "přijedeš 21.5.", "приїдеш 21.05"),
            ("uk", "cs", "25.04.?", "25.4?"),
            ("en", "ja", "$1,575.76", "1,575ドル76セント"),
            ("ja", "zh", "41時間半", "41.5小时"),
            ("fr", "de", "1m85", "1,85m"),
            ("en", "de", "85 cents", "0,85 $"),
            ("en", "en", "a $3.6bn deal", "a deal of $3.6 bln"),
            (
                "en",
                "de",
                "20 people, two and a half hours",
                "zwei Dutzend Leute, 2,5 Stunden",
            ),
            ("en", "zh", "1,686 patients", "1，686名患者"),
            ("en", "zh", "$1,234.56", "1，234.56美元"),
            ("en", "zh", "100, 200 and 300 people", "100，200，300人"),
            ("en", "fa", "$1,575.76", "۱،۵۷۵٫۷۶ دلار"),
            ("ar", "en", "١٬٢٥٠٫٥٠ درهم", "1,250.50 dirhams"),
            ("en", "ar", "1,250.50 dirhams", "١٬٢٥٠٫٥ درهم"),
            ("en", "zh", "In 2024 there were 35.", "共35，2024年"),
            ("cs", "uk", "13 0000 korun", "13 000 крон"),
            ("tr", "en", "1 milyon 250 bin", "1,250,000"),
            ("en", "tr", "1,250,000 lira", "1 milyon 250 bin lira"),
            ("en", "tr", "4,750 bricks", "4 bin 750 tuğla"),
            ("en", "ja", "12,345 people", "1万2345人"),
            ("ja", "en", "3万649人", "30,649 people"),
            ("en", "ja", "30,649 people", "3万649人"),
            ("ja", "zh", "3万649人", "30649人"),
            ("ja", "zh", "30,649人", "3万649人"),
            ("tr", "en", "2 bin 500", "2,500"),
            ("ja", "en", "平成30年4月", "April 2018"),
            ("en", "de", "open 20.30", "8:30 pm"),
            (
                "en",
                "de",
                "at 0430 and 20 files",
                "um 4:30 Uhr und 20 Dateien",
            ),
            ("en", "de", "24.12.", "24 December"),
            (
                "de",
                "en",
                "IBAN DE89 3704 0044 0532 0130 00",
                "DE89370400440532013000",
            ),
            ("en", "de", "12,34,567", "1.234.567"),
            ("de", "en", "05.648", "05,648"),
            ("fr", "en", "512 Mio", "512 MB"),
            ("zh", "en", "2000万元", "20 million yuan"),
            ("ko", "en", "2000만 명", "20 million people"),
            (
                "en",
                "de",
                "In 2015 thousands came.",
                "2015 kamen Tausende.",
            ),
            (
                "ja",
                "en",
                "売上高は3千億円だった。",
                "Sales were 300 billion yen.",
            ),
            ("ja", "zh", "投資額は２千億円です。", "投资额为2000亿日元。"),
            (
                "zh",
                "en",
                "市值超过5百亿元。",
                "Its market value exceeds 50 billion yuan.",
            ),
            (
                "ko",
                "en",
                "매출은 3천억 원이었다.",
                "Sales were 300 billion won.",
            ),
            (
                "en",
                "ja",
                "Sales were $300 billion.",
                "売上高は3千億ドルだった。",
            ),
            (
                "en",
                "ja",
                "Sales were $30 billion.",
                "売上高は3百億ドルだった。",
            ),
            ("zh", "en", "超过3十亿人", "more than 3 billion people"),
            ("zh", "en", "约5十万人", "about 500,000 people"),
            ("zh", "en", "达到3万亿元", "reached 3 trillion yuan"),
            ("en", "fr", "1,234.56 m", "1 234,56 m"),
            ("en", "fr", "1,234.56 m", "1\u{202f}234,56 m"),
            ("en", "de", "1,234.56 m", "1'234.56 m"),
            (
                "en",
                "de",
                "1,234 or 1,234,567 files",
                "1.234 oder 1.234.567 Dateien",
            ),
            ("tr", "en", "12.07.2026", "July 12, 2026"),
            // One goes from a word to digits, another the other way.
            (
                "en",
                "de",
                "thirteen students and 25 teachers",
                "13 Schüler und fünfundzwanzig Lehrer",
            ),
            (
                "de",
                "tr",
                "achtzehn Hefte, 40 Stifte",
                "18 defter, kırk kalem",
            ),
            ("tr", "en", "on üç gün, 14 gece", "13 days, fourteen nights"),
            ("en", "zh", "twenty men, 35 women", "20个男人，三十五个女人"),
            ("ja", "en", "二十人、14個", "20 people, fourteen items"),
            ("ko", "en", "스물다섯 명, 13개", "25 people, thirteen items"),
            ("en", "de", "20 chairs by 5 pm", "zwanzig Stühle bis 17 Uhr"),
            ("en", "de", "20 chairs by 5", "ein paar Stühle bis 17 Uhr"),
            (
                "en",
                "tr",
                "at 7:30, 15 of us",
                "biz 15 kişi, saat 19.30'da",
            ),
            (
                "en",
                "de",
                "It takes 1.5 hours, let's go at 4.",
                "Es dauert anderthalb Stunden, lass uns um 16 Uhr gehen.",
            ),
            ("en", "ko", "20 chairs by 5 pm", "17시까지 의자 스무 개"),
            // Without words for the target, those of the source explain it.
            (
                "en",
                "pl",
                "thirteen students and 25 teachers",
                "13 uczniów i nauczyciele",
            ),
            ("en", "pl", "20 chairs by 5 pm", "krzesła do 17"),
            ("en", "pl", "20 chairs by 5:30 p.m.", "krzesła do 17:30"),
            ("en", "pl", "20 chairs by 5.30PM", "krzesła do 17.30"),
            ("zh", "pl", "下午5点前20把椅子", "krzesła do 17"),
            ("en", "zh", "25% off", "75折"),
            ("en", "zh", "20% off", "8折"),
            ("en", "zh", "25% off", "7.5折"),
            ("zh", "en", "全场75折", "25% off everything"),
        ];
        for (from, to, source, output) in cases {
            let lost = lost(from, to, source, output);
            assert!(lost.is_empty(), "{source} -> {output}: {lost:?}");
        }
    }

    #[test]
    fn every_number_word_belongs_to_its_number() {
        for (code, teens, tens) in SPELLED {
            assert_eq!(teens.split(' ').count(), 7, "{code}");
            assert_eq!(tens.split(' ').count(), 8, "{code}");
        }
        for (number, text, language) in [
            (13, "dreizehn", "de"),
            (19, "neunzehn", "de"),
            (20, "zwanzig", "de"),
            (99, "neunundneunzig", "de"),
            (16, "on altı", "tr"),
            (13, "十三", "zh"),
            (40, "四十", "ja"),
            (99, "九十九", "zh"),
        ] {
            let is_it = |number| is_spelled(number, text, language);
            assert!(is_it(number), "{number} {text}");
            assert!(number < 23 || !is_it(number - 10), "{number} {text}");
            assert!(!is_spelled(number, text, "pl"));
        }
        assert!(is_spelled(75, "soixante-quinze", "fr"));
        assert!(is_spelled(91, "quatre-vingt-onze", "fr"));
        let text: Vec<char> = "TWENTY men and thirteen".chars().collect();
        let mut found: Vec<usize> = spelled(&text, Some("en")).into_iter().collect();
        found.sort_unstable();
        assert_eq!(found, [13, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29]);
        // Many short texts are in no language that was recognized.
        assert!(spelled(&text, None).contains(&13));
        assert!(spelled(&text, Some("de")).is_empty());
    }

    /// Only times in the notation with a dot are seen as one number with
    /// decimals.
    #[test]
    fn a_time_with_a_dot_may_change_the_clock() {
        let same = [
            ("en", "tr", "Dinner's at 7.30.", "Akşam yemeği 19.30'da."),
            (
                "en",
                "it",
                "Shall we meet at 8.30?",
                "Ci vediamo alle 20.30?",
            ),
            (
                "en",
                "fi",
                "The bar opens at 9.15.",
                "Baari aukeaa klo 21.15.",
            ),
            ("en", "ru", "Dinner's at 7.30.", "Ужин в 19.30."),
            (
                "en",
                "hi",
                "The film starts at 7.45.",
                "फ़िल्म 19.45 बजे शुरू होगी।",
            ),
            (
                "tr",
                "de",
                "Akşam 8.30'da gelin.",
                "Kommt abends um 20.30 Uhr.",
            ),
            (
                "de",
                "en",
                "Anpfiff ist um 20.45 Uhr.",
                "Kick-off is at 8.45.",
            ),
            ("de", "en", "Es beginnt um 14.15 Uhr.", "It starts at 2:15."),
            ("da", "en", "Vi spiser kl. 18.30.", "We eat at 6.30."),
            (
                "id",
                "en",
                "Rapat dimulai pukul 13.45.",
                "The meeting is at 1.45.",
            ),
            ("it", "zh", "Ci vediamo alle 20.30.", "晚上8:30见。"),
            (
                "en",
                "de",
                "It leaves at 8.30 am.",
                "Abfahrt ist um 8.30 Uhr.",
            ),
            (
                "en",
                "de",
                "It leaves at 12.30 am.",
                "Abfahrt ist um 0.30 Uhr.",
            ),
            (
                "de",
                "en",
                "Abfahrt ist um 0.30 Uhr.",
                "It leaves at 12.30 am.",
            ),
        ];
        for (from, to, source, output) in same {
            assert_eq!(lost(from, to, source, output), [""; 0], "{source}");
        }
        let changed = [
            (
                "tr",
                "de",
                "Akşam 8.30'da gelin.",
                "Kommt um 20.45 Uhr.",
                "8.30",
            ),
            (
                "en",
                "tr",
                "Dinner's at 7.30.",
                "Akşam yemeği 20.30'da.",
                "7.30",
            ),
            (
                "da",
                "en",
                "Vi spiser kl. 18.30.",
                "We eat at 7.30.",
                "18.30",
            ),
            (
                "en",
                "de",
                "It leaves at 8.30 am.",
                "Abfahrt: 20.30 Uhr.",
                "8.30",
            ),
            (
                "en",
                "it",
                "At 8.30 a.m., please.",
                "Alle 20.30, grazie.",
                "8.30",
            ),
            (
                "en",
                "de",
                "8.75 million people",
                "20,75 Millionen",
                "8.75 million",
            ),
            ("en", "de", "8.75 m wide", "20,75 m breit", "8.75"),
        ];
        for (from, to, source, output, number) in changed {
            assert_eq!(lost(from, to, source, output), [number], "{output}");
        }
    }

    #[test]
    fn a_changed_number_is_named_as_it_is_in_the_source() {
        let cases = [
            ("en", "zh", "$16 billion", "16亿"),
            ("en", "de", "48,211 users", "48.121 Nutzer"),
            ("en", "de", "3.5 billion", "3,5 Millionen"),
            ("en", "de", "1,234.56 €", "1.243,56 €"),
            ("de", "tr", "500 €", "5.000 €"),
            ("ja", "en", "1億2000万円", "1.2 million yen"),
            ("ko", "en", "2000만 명", "2 million people"),
            (
                "ja",
                "en",
                "売上高は3千億円だった。",
                "Sales were 3 billion yen.",
            ),
            ("ja", "zh", "投資額は２千億円です。", "投资额为2万亿日元。"),
            (
                "en",
                "de",
                "thirteen students and 25 teachers",
                "13 Schüler und 52 Lehrer",
            ),
            ("en", "de", "20 chairs by 5 am", "Stühle bis 17 Uhr"),
            // The parts of one number are no numbers.
            ("en", "de", "4,750 bricks", "4.570 Ziegel"),
            ("en", "de", "1,200 bricks", "1.500 Ziegel"),
            ("en", "de", "12,345 bricks", "12.354 Ziegel"),
            ("de", "tr", "1.250.000 €", "1.520.000 €"),
            ("en", "de", "750 bricks", "4.750 Ziegel"),
            ("en", "de", "4,750 bricks", "750 Ziegel"),
            ("en", "fr", "4,750 bricks", "4 570 briques"),
            ("en", "de", "35.7 % of them", "35,9 % davon"),
            ("en", "de", "41.7 % of them", "41,5 % davon"),
            ("de", "en", "38,5 °C", "83.5 °C"),
            ("de", "en", "5,49 €", "€5.94"),
            ("en", "de", "2.35 m", "2,53 m"),
            ("en", "de", "a 7.5% rise", "ein Anstieg von 2,5 Prozent"),
            ("en", "sv", "2.5 million people", "8,5 miljoner människor"),
            ("en", "de", "4.8 of 5 stars", "4,5 von 5 Sternen"),
            ("de", "en", "108,33 €", "€180.33"),
            ("en", "de", "$1,200 for 2 months", "2.554 $ für zwei Monate"),
            (
                "en",
                "de",
                "We need 40 chairs and 5 tables.",
                "Wir brauchen 17 Stühle und 5 Tische.",
            ),
            ("en", "de", "5 of 71 failed", "5 von 17 sind ausgefallen"),
            (
                "en",
                "de",
                "750 rows of 4, 4,750 in all",
                "750 Reihen zu 4, insgesamt 4.570",
            ),
            ("en", "de", "1,250,250 bricks", "1.520.250 Ziegel"),
            // It is no year, of which 14 would be the short form.
            (
                "en",
                "de",
                "Model 14 costs $1,214.",
                "Modell 14 kostet 2.214 $.",
            ),
            ("ja", "zh", "3万649点", "36,649份"),
            ("en", "ar", "4,750 bricks", "٤٬٥٧٠ لبنة"),
            ("en", "cs", "at 400 ft", "ve výšce 1200 m"),
            ("tr", "en", "1 milyon 250 bin lira", "1,520,000 lira"),
            ("en", "hi", "12,34,567 rupees", "12,43,567 रुपये"),
            ("en", "de", "at 18.30", "um 18.45 Uhr"),
            // The other number is the same.
            (
                "de",
                "en",
                "Nr. 4711-0815 zum 31.12.2026",
                "No. 4711-0815, by December 31, 2062",
            ),
            ("en", "de", "20 chairs by 5 pm", "Stühle bis 18 Uhr"),
            ("en", "de", "20 chairs by 5", "Stühle bis 18 Uhr"),
            ("zh", "en", "上午5点有20把椅子", "chairs by 17:00"),
        ];
        for (from, to, source, output) in cases {
            let lost = lost(from, to, source, output);
            assert_eq!(lost.len(), 1, "{source} -> {output}: {lost:?}");
        }
        assert_eq!(
            lost("en", "de", "Pay 1,234.56 € now", "Zahle 1.243,56 € jetzt"),
            ["1,234.56"]
        );
        assert_eq!(
            lost("ja", "en", "約1億2000万円", "1.2 million yen"),
            ["1億2000万"]
        );
        assert_eq!(
            lost("en", "zh", "about $16 billion", "16亿"),
            ["16 billion"]
        );
        assert_eq!(lost("hi", "en", "५०० लोग", "5,000 people"), ["500"]);
        assert_eq!(lost("en", "de", "on 24.12.2026", "am 24.12.2027"), ["2026"]);
    }

    /// Each has to pass as it is, and to be found when it is ten times as
    /// much.
    #[test]
    fn scale_words_of_many_languages_multiply() {
        let cases = [
            ("en", "35 thousand"),
            ("en", "35 billion"),
            ("en", "35 bn"),
            ("en", "3.5 trillion"),
            ("de", "35 Tsd."),
            ("de", "35 Millionen"),
            ("de", "35 Milliarden"),
            ("de", "35 Mrd."),
            ("de", "3,5 Billionen"),
            ("tr", "35 milyon"),
            ("tr", "35 milyar"),
            ("tr", "3,5 trilyon"),
            ("fr", "35 millions"),
            ("fr", "35 milliards"),
            ("es", "35 millones"),
            ("es", "35 mil millones"),
            ("es", "35 miles de millones"),
            ("it", "35 milioni"),
            ("it", "35 miliardi"),
            ("pt", "35 milhões"),
            ("pt", "35 mil milhões"),
            ("cs", "35 tisíc"),
            ("cs", "35 miliardů"),
            ("ru", "35 тысяч"),
            ("ru", "35 миллионов"),
            ("ru", "35 млрд"),
            ("uk", "35 тисяч"),
            ("uk", "35 мільярдів"),
            ("zh", "35万"),
            ("zh", "35余万"),
            ("zh", "35亿"),
            ("zh", "3.5万亿"),
            ("ja", "35億"),
            ("ja", "3.5兆"),
            ("ko", "35만"),
            ("ko", "35억"),
        ];
        let values: [(&str, u64); 6] = [
            ("thousand", 35_000),
            ("wan", 350_000),
            ("million", 35_000_000),
            ("yi", 3_500_000_000),
            ("billion", 35_000_000_000),
            ("trillion", 3_500_000_000_000),
        ];
        let grouped = |value: u64| {
            let digits = value.to_string();
            let mut out = String::new();
            for (i, c) in digits.chars().enumerate() {
                if i > 0 && (digits.len() - i).is_multiple_of(3) {
                    out.push(',');
                }
                out.push(c);
            }
            out
        };
        for (from, source) in cases {
            let right = values
                .iter()
                .filter(|(_, value)| lost(from, "en", source, &grouped(*value)).is_empty());
            let right: Vec<&str> = right.map(|(name, _)| *name).collect();
            assert_eq!(right.len(), 1, "{source}: {right:?}");
            let (_, value) = values.iter().find(|(name, _)| *name == right[0]).unwrap();
            assert_eq!(
                lost(from, "en", source, &grouped(value * 10)).len(),
                1,
                "{source}"
            );
        }
        assert!(lost("en", "tr", "35 billion", "35 milyar").is_empty());
        assert!(lost("de", "en", "35 Billionen", "35 trillion").is_empty());
        assert!(lost("hi", "en", "35 लाख", "3,500,000").is_empty());
        assert!(lost("hi", "en", "35 करोड़", "350,000,000").is_empty());
    }

    #[test]
    fn a_number_that_is_only_gone_needs_four_digits() {
        assert!(lost("en", "de", "about 350 guests", "viele Gäste").is_empty());
        assert_eq!(
            lost("en", "de", "about 3,517 guests", "viele Gäste"),
            ["3,517"]
        );
        // A year may be written in words, and so may a round number.
        assert!(lost("en", "de", "in 1987", "damals").is_empty());
        assert!(lost("en", "de", "3,000 guests", "dreitausend Gäste").is_empty());
        // Text can be shortened, but not given another number.
        let rewrite = |output| missing("3,517 guests", output, [Some("en"); 2], true);
        assert!(rewrite("many guests").is_empty());
        assert_eq!(rewrite("4,571 guests"), ["3,517"]);
    }

    #[test]
    fn unknown_languages_get_the_benefit_of_the_doubt() {
        let unknown = |source, output| missing(source, output, [None, Some("de")], false);
        assert!(unknown("35 milliard", "35").is_empty());
        assert_eq!(unknown("48,211", "48.121"), ["48,211"]);
    }

    #[test]
    fn odd_input_is_read_without_a_panic() {
        for text in [
            "",
            "1",
            "1,",
            ",1.",
            "1.2.3.4,5,6",
            "0,0.0",
            "00000",
            "99999999999999999999999999999999999999999999 億",
            "1 ",
            "平成",
            "平成 1",
            "(0)(0)1",
            "٣٫٥ و ٤٬٥٠٠",
            "5 mil mil",
            "5 mil millones",
        ] {
            assert!(lost("en", "de", text, text).is_empty(), "{text}");
            lost("en", "de", text, "");
        }
        let long = "9 億".repeat(5_000);
        assert!(lost("ja", "en", &long, &long).is_empty());
    }
}
