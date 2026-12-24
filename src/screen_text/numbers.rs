//! Numbers that look different from what the engine read, such as "6.1 g" read as
//! "6.19". A wrong number that looks right is worse than a missing one.

use super::{picture::shapes_in, OcrLine, Rect};

/// What stands in the picture where a number was read.
struct Number<'a> {
    /// Digits and signs, and maybe a unit right behind them: "6.1g".
    text: &'a str,
    /// The height of its highest shape. The others are measured against it.
    high: f32,
    /// From left to right. Two that touch each other are one shape.
    digits: Vec<&'a Rect>,
    small: Vec<&'a Rect>,
}

/// How many numbers have shapes that don't fit their text.
pub fn misread(lines: &[OcrLine], shapes: &[Rect]) -> usize {
    // The box of a whole line doesn't tell where its numbers are.
    let numbers: Vec<Number> = lines
        .iter()
        .filter(|line| !line.whole)
        .flat_map(|line| (0..line.words.len()).filter_map(|at| Number::of(line, at, shapes)))
        .collect();
    // In some fonts 3, 4, 5, 7 and 9 reach below the line. A number that ends
    // with 9 tells nothing by itself, because that is what a "g" is taken for.
    let old_style = numbers.iter().any(Number::is_uneven);
    let is_misread = |n: &&Number| n.has_more_signs() || !old_style && n.ends_lower();
    numbers.iter().filter(is_misread).count()
}

impl<'a> Number<'a> {
    fn of(line: &'a OcrLine, at: usize, shapes: &'a [Rect]) -> Option<Self> {
        let word = &line.words[at];
        let text = word.text.as_str();
        let unit = text.trim_start_matches(|c: char| !c.is_alphabetic());
        // The dot of an "i" would count as a sign.
        let is_unit = |c: char| c.is_ascii_alphabetic() && !"ij".contains(c);
        let number = &text[..text.len() - unit.len()];
        if !number.contains(|c: char| c.is_ascii_digit()) || !unit.chars().all(is_unit) {
            return None;
        }
        let height = |s: &Rect| s.b - s.t;
        // The box can reach into the next word if there is no space between them,
        // as in "3月".
        let is_of_another = |s: &&Rect| {
            let mut others = line.words.iter().enumerate();
            others.any(|(i, other)| i != at && other.rect.overlaps(s))
        };
        let shapes = shapes_in(word.rect, shapes).filter(|s| !is_of_another(s));
        let shapes: Vec<&Rect> = shapes.collect();
        let high = shapes.iter().map(|s| height(s)).fold(0.0, f32::max);
        let (mut digits, mut small) = (Vec::new(), Vec::new());
        for shape in shapes {
            if height(shape) > 0.6 * high {
                digits.push(shape);
            } else if height(shape).max(shape.r - shape.l) <= 0.5 * high {
                small.push(shape);
            }
        }
        digits.sort_by(|a, b| a.r.total_cmp(&b.r));
        Some(Self {
            text,
            high,
            digits,
            small,
        })
    }

    /// Nothing but digits, and the signs that are lower than they are.
    fn is_plain(&self) -> bool {
        let ends = |c: char| c.is_ascii_digit();
        self.text.starts_with(ends)
            && self.text.ends_with(ends)
            && self.text.chars().all(|c| ends(c) || ".,:".contains(c))
    }

    /// Digits before the last one aren't on the same line as the first, or aren't
    /// as high.
    fn is_uneven(&self) -> bool {
        let [first, between @ .., _] = &self.digits[..] else {
            return false;
        };
        let far = |a: f32, b: f32| (a - b).abs() > 0.15 * self.high;
        let mut between = between.iter();
        self.is_plain() && between.any(|s| far(s.b, first.b) || far(s.t, first.t))
    }

    /// "6.1 g" read as "6.19", or "200円" as "2009".
    fn ends_lower(&self) -> bool {
        let [first, .., last] = &self.digits[..] else {
            return false;
        };
        let lower = (last.b - first.b) / self.high;
        let higher = (first.t - last.t) / self.high;
        let can_hang = self.text.ends_with(['3', '4', '5', '7']);
        self.is_plain()
            && !can_hang
            && (lower > 0.15 && higher < -0.1 || lower > 0.1 && higher > 0.05)
    }

    /// "8:15" read as "815", "6,1" as "6/1".
    fn has_more_signs(&self) -> bool {
        let Some(first) = self.digits.first() else {
            return false;
        };
        // Not the dot in a zero.
        let is_between = |s: &&&Rect| {
            let middle = 0.5 * (s.l + s.r);
            first.r < middle && !self.digits.iter().any(|d| d.l < middle && middle < d.r)
        };
        // The rings of a "%" can count as small, but no sign is as high.
        let percent = self.text.contains('%');
        let is_sign = |s: &&&Rect| !percent || s.b - s.t < 0.38 * self.high;
        // What stands before the first digit isn't between two of them.
        let text = self.text.trim_start_matches(|c: char| !c.is_ascii_digit());
        let signs = text.chars().map(|c| match c {
            '/' | '(' | ')' | '$' | '€' | '£' | '%' => 0,
            ':' | '=' | '"' => 2,
            c => usize::from(!c.is_ascii_alphanumeric()),
        });
        let between = self.small.iter().filter(is_between).filter(is_sign);
        between.count() > signs.sum()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{OcrWord, Quality};
    use super::*;

    /// Shapes as they stand in a font of 20 pixels, baseline at 100.
    fn drawn(text: &str) -> Vec<Rect> {
        let mut shapes = Vec::new();
        let mut l = 50.0;
        for c in text.chars() {
            let parts: &[(f32, f32)] = match c {
                ' ' => &[],
                '.' => &[(97.0, 100.0)],
                ',' => &[(97.0, 103.0)],
                ':' => &[(89.0, 92.0), (97.0, 100.0)],
                'g' => &[(89.0, 105.0)],
                '円' => &[(84.0, 102.0)],
                // Two rings, and the stroke between them.
                '%' => &[(85.0, 92.5), (85.0, 100.0), (92.5, 100.0)],
                '+' => &[(88.0, 97.0)],
                '−' => &[(92.0, 94.0)],
                // Digits as high as small letters, some of them hanging down.
                '٠' => &[(89.0, 100.0)],
                '٥' => &[(89.0, 105.0)],
                _ => &[(85.0, 100.0)],
            };
            let wide = match c {
                '.' | ',' | ':' => 3.0,
                '%' => 7.0,
                _ => 10.0,
            };
            shapes.extend(parts.iter().map(|&(t, b)| Rect {
                l,
                t,
                r: l + wide,
                b,
            }));
            l += wide + 2.0;
        }
        shapes
    }

    fn word(text: &str, l: f32, r: f32) -> OcrWord {
        OcrWord {
            text: text.into(),
            rect: Rect {
                l,
                t: 84.0,
                r,
                b: 105.0,
            },
            quality: Quality::Good,
        }
    }

    /// Whether what is `drawn` was misread if the engine takes it for `read`.
    fn is_misread(on_screen: &str, read: &str) -> bool {
        let lines = [OcrLine {
            words: vec![word(read, 49.0, 300.0)],
            whole: false,
        }];
        misread(&lines, &drawn(on_screen)) > 0
    }

    #[test]
    fn a_unit_is_no_digit() {
        assert!(is_misread("6.1 g", "6.19"));
        assert!(is_misread("12,200円", "12,2009"));
        assert!(!is_misread("6.19", "6.19"));
        assert!(!is_misread("12,99", "12,99"));
        assert!(!is_misread("6.1 g", "6.1g"), "it was read");
        assert!(!is_misread("6.1 g", "6.1)"), "a bracket hangs down as well");
    }

    #[test]
    fn every_sign_between_digits_counts() {
        assert!(is_misread("8:15", "815"));
        assert!(is_misread("12,99", "1299"));
        assert!(is_misread("6,1", "6/1"));
        assert!(is_misread("2.4 g", "249g"));
        assert!(!is_misread("2.4 g", "2.4g"));
        assert!(!is_misread("8:15", "8:15"));
        assert!(!is_misread("1.234,50", "1.234,50"));
        // Those of other signs don't hide it.
        assert!(is_misread("2.5 %", "25%"));
        assert!(is_misread("+2.5", "+25"));
        assert!(is_misread("−2.5%", "−25%"));
        for right in ["25%", "2.5%", "2.5 %", "+2.5", "−2.5%"] {
            assert!(!is_misread(right, right), "{right}");
        }
        // JetBrains Mono has a dot in its zero.
        let mut zero = drawn("105");
        zero.push(Rect {
            l: 65.0,
            t: 91.0,
            r: 69.0,
            b: 94.0,
        });
        let lines = [OcrLine {
            words: vec![word("105", 49.0, 90.0)],
            whole: false,
        }];
        assert_eq!(misread(&lines, &zero), 0);
    }

    #[test]
    fn digits_that_hang_down_are_told_from_a_unit() {
        assert!(!is_misread("٠٥", "15"));
        // Such a font is known by the digits before the last one.
        assert!(!is_misread("8٥8g", "8589"));
        // Nothing else is needed for one that can hang down itself.
        for hangs in ["63", "64", "65", "67"] {
            assert!(!is_misread("6g", hangs));
        }
        assert!(is_misread("6g", "69"));
    }

    #[test]
    fn a_letter_right_behind_belongs_to_the_next_word() {
        let shapes = drawn("12円");
        let read = |words| {
            [OcrLine {
                words,
                whole: false,
            }]
        };
        // The box of the number reaches into it.
        let alone = read(vec![word("12", 49.0, 82.0)]);
        assert_eq!(misread(&alone, &shapes), 1);
        let both = read(vec![word("12", 49.0, 82.0), word("円", 73.0, 85.0)]);
        assert_eq!(misread(&both, &shapes), 0);
    }

    #[test]
    fn the_box_of_a_whole_line_says_nothing() {
        let line = OcrLine {
            words: vec![word("6.19", 49.0, 300.0)],
            whole: true,
        };
        assert_eq!(misread(&[line], &drawn("6.1 g")), 0);
    }
}
