//! Recognised words with boxes → text in reading order.
//!
//! Every distance is measured in *em*, the font size. It is estimated from a
//! word's box **and its letters**, so that "news" and "Üdy" give the same size
//! and the same baseline although their boxes differ by a factor of two.
//!
//! The page is cut recursively: at an empty strip between independent columns,
//! otherwise into rows, and a row into cells. What is left are blocks of lines,
//! whose line breaks are kept only where they mean something. A sentence broken
//! over five screen lines arrives as one sentence, a table row stays a row.

use super::{OcrLine, OcrWord, Quality, Rect};

/// An empty strip this wide separates two pieces of a line.
const GAP: f64 = 1.5;
/// Lines of one paragraph are at most this far apart, baseline to baseline.
const PITCH: f64 = 1.9;
/// The box of a whole line gives a less exact font size, so a little more counts.
const PITCH_WHOLE: f64 = 2.0;
/// The same for telling text set in columns from the rows of a table.
const TIGHT: f64 = 1.7;
const TIGHT_WHOLE: f64 = 1.6;
/// Running text beside other running text is at least this wide.
const MIN_COLUMN: f64 = 11.0;
/// Font sizes that differ by more are different text, for example a heading.
const SAME_SIZE: f64 = 1.12;
const SAME_SIZE_CJK: f64 = 1.25;
const SAME_SIZE_WHOLE: f64 = 1.2;
/// Two pixel edges closer than this count as touching.
const TOUCH: f64 = 0.04;
/// A box that holds a whole line (Vision), in em. Its height says little about
/// the font size: usually 1.2, but anything from 0.9 to 1.6 for the same font.
/// What it is too high by lies above and below alike, so its middle is where
/// one expects it: this far above the baseline.
const WHOLE_LINE_HEIGHT: f64 = 1.2;
const WHOLE_LINE_MIDDLE: f64 = 0.28;
/// It is wider than its text by this much, both sides together. That is the
/// usual case; it can be 0.4 on each side.
const WHOLE_LINE_MARGINS: f64 = 0.3;
const WHOLE_LINE_MARGIN: f64 = 0.4;
/// With this many characters the width gives the font size to about a tenth.
const WHOLE_LINE_TELLS: usize = 8;
/// A lone `|` higher than this is the side of a frame. A lower one is a
/// misread "I".
const FRAME_SIDE: f64 = 1.4;
/// An "I" if a small letter follows: capitals are 0.72 em high, a real `|`
/// 0.8 em or more.
const LETTER_I: f64 = 0.77;
/// Rows that one search for a strip looks ahead. A screen has fewer, so this
/// only keeps absurd inputs from taking quadratic time.
const MAX_STRIP_ROWS: usize = 300;
/// Nested columns a page can have.
const MAX_DEPTH: usize = 8;

/// Drop what an engine makes of icons, bullets and lines: words it doesn't
/// trust itself that contain neither a letter nor a digit, and stacks. And read
/// "Can | bring" as "Can I bring".
pub fn clean(lines: Vec<OcrLine>) -> Vec<OcrLine> {
    let em = font_size(&lines).unwrap_or(f64::INFINITY);
    lines
        .into_iter()
        .filter_map(|mut line| {
            line.words.retain(|w| {
                !w.text.is_empty()
                    && (w.quality != Quality::Bad || has_content(w))
                    && !is_stack(w, em)
            });
            for i in 1..line.words.len() {
                let goes_on = line.words[i].text.starts_with(char::is_lowercase);
                let word = &mut line.words[i - 1];
                let height = f64::from(word.rect.b - word.rect.t);
                if word.text == "|" && height < LETTER_I * em && goes_on {
                    word.text = "I".into();
                }
            }
            (!line.words.is_empty()).then_some(line)
        })
        .collect()
}

/// Icons or numbers below each other that the engine took for one word. What it
/// says is never right, and its box would join the rows it stands beside. In
/// vertical text `em` is as high as the boxes, so nothing is dropped there.
pub fn is_stack(word: &OcrWord, em: f64) -> bool {
    let width = f64::from(word.rect.r - word.rect.l);
    let height = f64::from(word.rect.b - word.rect.t);
    height > 2.0 * width.max(em) && word.text.chars().nth(1).is_some()
}

/// Japanese or Chinese from top to bottom, which the engines take for rows of
/// single characters. Most of them have a neighbour below, but none beside them.
pub fn runs_downwards(lines: &[OcrLine]) -> bool {
    let words = || lines.iter().flat_map(|l| l.words.iter());
    let Some(em) = font_size(lines) else {
        return false;
    };
    let near = 0.5 * em as f32;
    let is_single = |word: &OcrWord| {
        let mut chars = word.text.chars();
        chars.next().is_some_and(is_unspaced) && chars.next().is_none()
    };
    // Of two ranges: how much they share, and how far they are from each other.
    let shared = |a: (f32, f32), b: (f32, f32)| a.1.min(b.1) - a.0.max(b.0);
    let across = |w: &OcrWord| (w.rect.l, w.rect.r);
    let down = |w: &OcrWord| (w.rect.t, w.rect.b);
    let half = |(from, to): (f32, f32)| 0.5 * (to - from);
    let mut of_columns = 0;
    let mut others = 0;
    for word in words().filter(|w| w.text.contains(is_unspaced)) {
        let beside = words().any(|w| {
            !std::ptr::eq(w, word)
                && shared(down(w), down(word)) > half(down(word))
                && shared(across(w), across(word)) > -near
        });
        let below = || {
            words().any(|w| {
                is_single(w)
                    && w.rect.t > word.rect.t
                    && shared(across(w), across(word)) > half(across(word))
                    && shared(down(w), down(word)) > -near
            })
        };
        if is_single(word) && !beside && below() {
            of_columns += 1;
        } else {
            others += 1;
        }
    }
    of_columns >= 3 && of_columns >= others
}

/// Whether the row of `rect` has a word before it. Without one it can be the
/// icon at the start of a line.
pub fn is_cell(rect: &Rect, lines: &[OcrLine], em: f32) -> bool {
    lines.iter().flat_map(|l| &l.words).any(|word| {
        let word = &word.rect;
        let lower = (rect.b - rect.t).min(word.b - word.t);
        word.shared_height(rect) > 0.5 * lower && word.r + em < rect.l
    })
}

/// Short words in the cells of a table that the engine isn't sure of: what it
/// makes of single digits.
pub fn garbled_cells(lines: &[OcrLine], em: f32) -> Vec<Rect> {
    let words = lines.iter().flat_map(|l| &l.words);
    words
        .filter(|w| matches!(w.quality, Quality::Doubtful | Quality::Bad))
        .filter(|w| has_content(w) && w.text.chars().count() <= 3)
        .map(|w| w.rect)
        .filter(|rect| is_cell(rect, lines, em))
        .collect()
}

/// Whether two of them stand below each other.
pub fn has_garbled_column(lines: &[OcrLine]) -> bool {
    let Some(em) = font_size(lines) else {
        return false;
    };
    let cells = garbled_cells(lines, em as f32);
    let mut pairs = cells.iter().zip(1..);
    pairs.any(|(a, next)| cells[next..].iter().any(|b| a.shares_column(b)))
}

/// A word with a letter or a digit.
pub fn has_content(word: &OcrWord) -> bool {
    word.text.chars().any(char::is_alphanumeric)
}

/// The font size of the text, in pixels: the median over all words. Single
/// characters are left out if there is anything longer, because their boxes
/// say little.
pub fn font_size(lines: &[OcrLine]) -> Option<f64> {
    let sizes = |single: bool| -> Vec<f64> {
        let mut sizes = Vec::new();
        for line in lines {
            for word in &line.words {
                if !single && word.text.chars().nth(1).is_none() {
                    continue;
                }
                if line.whole {
                    sizes.extend(sizes_of_whole_line(word));
                } else {
                    sizes.push(size_and_descent(word).0);
                }
            }
        }
        sizes
    };
    median(sizes(false)).or_else(|| median(sizes(true)))
}

/// The text of all lines in reading order.
pub fn text(lines: &[OcrLine]) -> String {
    let Some(em) = font_size(lines) else {
        return String::new();
    };
    let right_to_left = reads_right_to_left(lines);
    let page = Page {
        em,
        right_to_left,
        whole: lines.iter().any(|line| line.whole),
    };
    let pieces = page.pieces(lines);
    let refs: Vec<&Piece> = pieces.iter().collect();
    let out = page.write(&page.tree(refs, 0), false);
    trim_frame_sides(out, lines, em, right_to_left)
}

/// The left and right side of a button or a field are read as `|`. Only at the
/// very start and end of the text, and only if the box is as high as a frame.
fn trim_frame_sides(mut out: String, lines: &[OcrLine], em: f64, right_to_left: bool) -> String {
    let words = || lines.iter().flat_map(|l| l.words.iter());
    let is_side = |w: &OcrWord| w.text == "|" && f64::from(w.rect.b - w.rect.t) > FRAME_SIDE * em;
    let leftmost = words().min_by(|a, b| a.rect.l.total_cmp(&b.rect.l));
    let rightmost = words().max_by(|a, b| a.rect.r.total_cmp(&b.rect.r));
    let (first, last) = if right_to_left {
        (rightmost, leftmost)
    } else {
        (leftmost, rightmost)
    };
    if out.starts_with('|') && first.is_some_and(is_side) {
        out = out[1..].trim_start().to_string();
    }
    if out.ends_with('|') && last.is_some_and(is_side) {
        out.truncate(out.trim_end_matches('|').trim_end().len());
    }
    out
}

// ---------------------------------------------------------------- letters

/// Scripts written without spaces between words, apart from CJK.
fn is_thai_like(c: char) -> bool {
    // Thai and Lao, Myanmar, Khmer.
    matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}')
}

fn is_hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11FF}' | '\u{AC00}'..='\u{D7AF}')
}

/// Chinese and Japanese characters and their punctuation.
pub(super) fn is_cjk(c: char) -> bool {
    matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FFEF}'
        | '\u{20000}'..='\u{3FFFF}')
}

/// No space belongs between two of these.
fn is_unspaced(c: char) -> bool {
    is_cjk(c) || is_thai_like(c)
}

fn is_right_to_left(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

fn reads_right_to_left(lines: &[OcrLine]) -> bool {
    let (mut letters, mut rtl) = (0usize, 0usize);
    for c in lines
        .iter()
        .flat_map(|l| l.words.iter())
        .flat_map(|w| w.text.chars())
        .filter(|c| c.is_alphabetic())
    {
        letters += 1;
        rtl += usize::from(is_right_to_left(c));
    }
    rtl * 2 > letters
}

/// Width in half-width characters.
fn columns_of(text: &str) -> usize {
    text.chars()
        .map(|c| if is_cjk(c) || is_hangul(c) { 2 } else { 1 })
        .sum()
}

fn is_ascender(c: char) -> bool {
    c.is_uppercase()
        || matches!(
            c,
            'b' | 'd' | 'f' | 'h' | 'k' | 'l' | 'i' | 'j' | 'ß' | 'ı' | '0'..='9'
        )
        || "!?&%$€£()[]|/\"'“”‘’äöüâîû".contains(c)
        || is_right_to_left(c)
}

/// Font size of a word, and how far its box reaches below the baseline (in
/// font sizes).
fn size_and_descent(word: &OcrWord) -> (f64, f64) {
    let height = f64::from(word.rect.b - word.rect.t);
    let any = |f: &dyn Fn(char) -> bool| word.text.chars().any(f);
    if any(&|c| is_cjk(c) || is_hangul(c) || is_thai_like(c)) {
        return (height / 0.92, 0.04);
    }
    let up = if any(&|c| "ÄÖÜÇĞİŞÉÀÅ".contains(c)) {
        0.92
    } else if any(&is_ascender) {
        0.72
    } else if any(&|c| c == 't') {
        0.66
    } else {
        0.53
    };
    let down = if any(&|c| "gjpqyçşğ()[]|Q".contains(c)) {
        0.21
    } else if any(&|c| c == ',' || c == ';') {
        0.13
    } else {
        0.0
    };
    (height / (up + down), down)
}

/// Where the letters of a word stand, in pixels from the top.
pub fn baseline(word: &OcrWord) -> f64 {
    let (size, descent) = size_and_descent(word);
    f64::from(word.rect.b) - size * descent
}

/// Two estimates of the font size of a box that holds a whole line: from its
/// height and from its width.
fn sizes_of_whole_line(line: &OcrWord) -> [f64; 2] {
    let Rect { l, t, r, b } = line.rect;
    let width: f64 = line.text.chars().map(usual_width).sum();
    [
        f64::from(b - t) / WHOLE_LINE_HEIGHT,
        f64::from(r - l) / (width + WHOLE_LINE_MARGINS),
    ]
}

/// Width of a character in a common sans serif, in em. A line of text in
/// another font is seldom more than a tenth wider or narrower.
fn usual_width(c: char) -> f64 {
    match c {
        _ if is_cjk(c) => 1.0,
        _ if is_hangul(c) => 0.9,
        'i' | 'l' | 'j' | 'ı' | '\'' | '|' => 0.22,
        ' ' | 'f' | 't' | 'I' | '.' | ',' | ':' | ';' | '!' | '/' | '[' | ']' | '’' | '‘' | '·'
        | '•' => 0.28,
        'r' | '(' | ')' | '-' | '"' | '“' | '”' | '*' => 0.35,
        'c' | 'k' | 's' | 'v' | 'x' | 'y' | 'z' | 'J' => 0.5,
        'm' | 'w' | 'M' | 'W' | '@' | '%' | '—' | '…' => 0.82,
        _ if c.is_uppercase() => 0.69,
        _ => 0.56,
    }
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    Some(if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    })
}

/// `•`, `-`, `1.`, `(a)` and the like at the start of a line. `・` and `«` are
/// what Tesseract makes of round bullets.
fn starts_with_list_marker(line: &str) -> bool {
    let mut chars = line.chars().peekable();
    let Some(first) = chars.next() else {
        return false;
    };
    if "•◦▪‣·・".contains(first) {
        return true;
    }
    let ends = |rest: Option<char>| rest.is_none_or(char::is_whitespace);
    if "*+»«-–—".contains(first) {
        return ends(chars.next());
    }
    let first = if first == '(' {
        chars.next()
    } else {
        Some(first)
    };
    match first {
        Some(c) if c.is_ascii_digit() => {
            let mut digits = 1;
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
                digits += 1;
            }
            digits <= 3 && matches!(chars.next(), Some('.' | ')')) && ends(chars.next())
        }
        Some(c) if c.is_ascii_alphabetic() => {
            matches!(chars.next(), Some('.' | ')')) && ends(chars.next())
        }
        _ => false,
    }
}

/// Words after which a hyphen at the end of the line belongs to the text:
/// "Vor- und Nachname".
const AFTER_KEPT_HYPHEN: [&str; 11] = [
    "und", "oder", "bzw.", "and", "or", "ve", "veya", "y", "o", "et", "ou",
];

/// Whether the hyphen between two parts of a word is one of several in it, or
/// part of an address: "mother-in-law", "example.org/part-time". No dictionary
/// is asked, so "two-minute" becomes "twominute".
fn has_own_hyphens(begun: &str, rest: &str) -> bool {
    let begun = begun.trim_end_matches(['-', '\u{2010}', '\u{00AD}']);
    let rest = rest.trim_end_matches(|c: char| !c.is_alphanumeric());
    [begun, rest].iter().any(|p| p.contains(['/', ':', '-']))
}

/// Lines that were written as lines, although they are about equally long: a
/// schedule, a log, search suggestions, a song. In a sentence that was broken
/// to fit, signs like commas come anywhere. Where nothing tells, the breaks
/// stay: one too many costs less than a schedule run together.
fn are_single_lines(lines: &[Piece]) -> bool {
    let all_start = |with: fn(char) -> bool| {
        let first = |line: &Piece| line.text.chars().next().is_some_and(with);
        lines.iter().all(first)
    };
    if all_start(|c| c.is_ascii_digit()) {
        return true;
    }
    if lines.len() < 3 {
        return false;
    }
    if all_start(|c| c.is_uppercase() || c.is_ascii_digit()) {
        return true;
    }
    let is_sign = |c: char| ".,;:!?…。、，；：！？．".contains(c);
    let has_inside = |line: &Piece| {
        let text = line.text.trim_end_matches(is_sign);
        let mut chars = text.chars().peekable();
        let mut found = false;
        while let Some(c) = chars.next() {
            // Not the point in "1.8".
            let ends = !c.is_ascii() || chars.peek().is_some_and(|c| c.is_whitespace());
            found |= is_sign(c) && ends;
        }
        found
    };
    if lines
        .iter()
        .any(|l| has_inside(l) || starts_with_list_marker(&l.text))
    {
        return false;
    }
    let ends: Vec<bool> = lines
        .iter()
        .map(|line| line.text.ends_with(is_sign))
        .collect();
    let (last, others) = (ends[ends.len() - 1], &ends[..ends.len() - 1]);
    let signs = others.iter().filter(|sign| **sign).count();
    // One sentence, or a verse with a sign after most lines.
    !last || 3 * signs >= 2 * others.len()
}

/// Continue `out` with `next`, which stood on another line.
fn glue(out: &mut String, next: &str) {
    let mut back = out.chars().rev();
    let (last, before) = (back.next(), back.next());
    let Some(first) = next.chars().next() else {
        return;
    };
    let hyphen = matches!(last, Some('-' | '\u{2010}' | '\u{00AD}'));
    if hyphen && before.is_some_and(char::is_alphabetic) {
        let word = next.split(' ').next().unwrap_or(next);
        let begun = out.rsplit([' ', '\n']).next().unwrap_or_default();
        if AFTER_KEPT_HYPHEN.contains(&word.to_lowercase().as_str()) {
            out.push(' ');
        } else if first.is_lowercase() && !has_own_hyphens(begun, word) {
            out.pop();
        }
    } else if !(last.is_some_and(is_unspaced) && is_unspaced(first)) {
        out.push(' ');
    }
    out.push_str(next);
}

// ---------------------------------------------------------------- pieces

/// One recognised word. With right-to-left text the x axis is mirrored, so
/// that everything below can speak of left and right as if it were English.
#[derive(Clone, Copy)]
struct Word<'a> {
    text: &'a str,
    /// Position in the engine's own order.
    order: usize,
    l: f64,
    r: f64,
    em: f64,
    base: f64,
    single: bool,
}

/// Words of one line without a wide gap between them.
struct Piece<'a> {
    words: Vec<Word<'a>>,
    text: String,
    columns: usize,
    l: f64,
    r: f64,
    em: f64,
    base: f64,
    top: f64,
}

struct Page {
    em: f64,
    right_to_left: bool,
    /// The boxes hold whole lines, so sizes and baselines are less certain.
    whole: bool,
}

enum Node<'p, 'a> {
    /// Lines below each other.
    Text(Vec<&'p Piece<'a>>),
    /// Cells beside each other that belong together.
    Row(Vec<Vec<Node<'p, 'a>>>),
    /// Independent columns.
    Columns(Vec<Vec<Node<'p, 'a>>>),
}

type Pieces<'p, 'a> = Vec<&'p Piece<'a>>;

fn left(pieces: &[&Piece]) -> f64 {
    pieces.iter().map(|p| p.l).fold(f64::INFINITY, f64::min)
}

fn top(pieces: &[&Piece]) -> f64 {
    pieces.iter().map(|p| p.top).fold(f64::INFINITY, f64::min)
}

fn base(pieces: &[&Piece]) -> f64 {
    pieces
        .iter()
        .map(|p| p.base)
        .fold(f64::NEG_INFINITY, f64::max)
}

/// What lies on one side of a strip in one row.
#[derive(Clone, Copy)]
struct Side {
    top: f64,
    base: f64,
    columns: usize,
}

/// Extent of a row of pieces, kept while the row grows.
struct Row<'p, 'a> {
    pieces: Pieces<'p, 'a>,
    /// Left and right end of each column, from left to right.
    columns: Vec<(f64, f64)>,
    base: f64,
}

impl Row<'_, '_> {
    fn left(&self) -> f64 {
        self.columns[0].0
    }
    fn right(&self) -> f64 {
        self.columns[self.columns.len() - 1].1
    }

    /// What lies left and right of `x`.
    fn sides(&self, x: f64) -> [Side; 2] {
        let mut sides = [Side {
            top: f64::INFINITY,
            base: f64::NEG_INFINITY,
            columns: 0,
        }; 2];
        for piece in &self.pieces {
            let side = &mut sides[usize::from((piece.l + piece.r) / 2.0 > x)];
            side.top = side.top.min(piece.top);
            side.base = side.base.max(piece.base);
            side.columns += piece.columns;
        }
        sides
    }
}

/// Add an interval to a list of intervals that are at least `gap` apart.
fn add_column(columns: &mut Vec<(f64, f64)>, l: f64, r: f64, gap: f64) {
    let from = columns.partition_point(|c| c.1 + gap <= l);
    let mut to = from;
    let (mut l, mut r) = (l, r);
    while to < columns.len() && columns[to].0 < r + gap {
        l = l.min(columns[to].0);
        r = r.max(columns[to].1);
        to += 1;
    }
    columns.splice(from..to, [(l, r)]);
}

/// The longest strip between two columns: rows `first..=last`, at `x`.
struct Strip {
    first: usize,
    last: usize,
    x: f64,
}

impl Page {
    fn pieces<'a>(&self, lines: &'a [OcrLine]) -> Vec<Piece<'a>> {
        let mut order = 0;
        let mut out = Vec::new();
        for line in lines {
            let mut words: Vec<Word> = line
                .words
                .iter()
                .map(|w| {
                    order += 1;
                    self.word(w, line.whole, order)
                })
                .collect();
            if words.is_empty() {
                continue;
            }
            words.sort_by(|a, b| a.l.total_cmp(&b.l));
            let whole = self.piece(words.clone(), None);
            let gap = GAP * self.em.max(whole.em);
            let mut current: Vec<Word> = Vec::new();
            let mut end = f64::NEG_INFINITY;
            for word in words {
                if !current.is_empty() && word.l - end > gap {
                    out.push(self.piece(std::mem::take(&mut current), Some(&whole)));
                    end = f64::NEG_INFINITY;
                }
                end = end.max(word.r);
                current.push(word);
            }
            out.push(self.piece(current, Some(&whole)));
        }
        out
    }

    fn word<'a>(&self, word: &'a OcrWord, whole_line: bool, order: usize) -> Word<'a> {
        let [mut l, t, mut r, b] =
            [word.rect.l, word.rect.t, word.rect.r, word.rect.b].map(f64::from);
        let (em, base) = if whole_line {
            let [by_height, by_width] = sizes_of_whole_line(word);
            let em = if word.text.chars().nth(WHOLE_LINE_TELLS - 1).is_some() {
                by_width
            } else {
                // The middle one of three, so that none can be far off.
                by_height
                    .min(by_width)
                    .max(by_height.max(by_width).min(self.em))
            };
            // A line ends at a gap of 1.3 em or more. With the margins gone,
            // it is wider than `GAP` again.
            let margin = (WHOLE_LINE_MARGIN * em).min(0.3 * (r - l));
            l += margin;
            r -= margin;
            (em, (t + b) / 2.0 + WHOLE_LINE_MIDDLE * em)
        } else {
            let (em, descent) = size_and_descent(word);
            (em, b - em * descent)
        };
        let (l, r) = if self.right_to_left { (-r, -l) } else { (l, r) };
        Word {
            text: &word.text,
            order,
            l,
            r,
            em,
            base,
            single: word.text.chars().nth(1).is_none(),
        }
    }

    /// `words` from left to right, not empty. `line` is the whole line they
    /// were cut from.
    fn piece<'a>(&self, mut words: Vec<Word<'a>>, line: Option<&Piece>) -> Piece<'a> {
        let l = words[0].l;
        let r = words.iter().map(|w| w.r).fold(f64::NEG_INFINITY, f64::max);
        let all_single = words.iter().all(|w| w.single);
        let telling: Vec<&Word> = words.iter().filter(|w| all_single || !w.single).collect();
        let mut em = median(telling.iter().map(|w| w.em).collect()).unwrap_or(self.em);
        let mut base = median(telling.iter().map(|w| w.base).collect()).unwrap_or(0.0);
        if let Some(line) = line {
            if telling.len() == 1 && em > 1.35 * line.em {
                // One box is wrong, not the whole line.
                em = line.em;
                base = line.base;
            }
        }
        if self.right_to_left {
            // Inside a piece the engine's order is right: it knows where a
            // number or a Latin name runs the other way.
            words.sort_by_key(|w| w.order);
        }
        let mut text = String::new();
        let mut before: Option<&Word> = None;
        for word in &words {
            if let (Some(before), Some(a), Some(b)) =
                (before, text.chars().next_back(), word.text.chars().next())
            {
                let together = (is_cjk(a) && is_cjk(b))
                    || (is_thai_like(a) && is_thai_like(b) && word.l - before.r < 0.3 * em);
                if !together {
                    text.push(' ');
                }
            }
            text.push_str(word.text);
            before = Some(word);
        }
        Piece {
            columns: columns_of(&text),
            text,
            l,
            r,
            em,
            base,
            top: base - 0.75 * em,
            words,
        }
    }

    /// Pieces that share a height.
    fn bands<'p, 'a>(&self, pieces: &[&'p Piece<'a>]) -> Vec<Pieces<'p, 'a>> {
        let mut sorted = pieces.to_vec();
        sorted.sort_by(|a, b| a.top.total_cmp(&b.top));
        let mut out: Vec<Pieces> = Vec::new();
        let mut end = 0.0f64;
        for piece in sorted {
            match out.last_mut() {
                Some(band) if piece.top < end => {
                    band.push(piece);
                    end = end.max(piece.base);
                }
                _ => {
                    out.push(vec![piece]);
                    end = piece.base;
                }
            }
        }
        out
    }

    fn columns<'p, 'a>(&self, pieces: &[&'p Piece<'a>]) -> Vec<Pieces<'p, 'a>> {
        let mut sorted = pieces.to_vec();
        sorted.sort_by(|a, b| a.l.total_cmp(&b.l));
        let mut out: Vec<Pieces> = Vec::new();
        let mut end = 0.0f64;
        for piece in sorted {
            match out.last_mut() {
                Some(column) if piece.l < end + GAP * self.em => {
                    column.push(piece);
                    end = end.max(piece.r);
                }
                _ => {
                    out.push(vec![piece]);
                    end = piece.r;
                }
            }
        }
        out
    }

    fn pitch(&self) -> f64 {
        if self.whole {
            PITCH_WHOLE
        } else {
            PITCH
        }
    }

    /// The first line of a block whose top is `top` follows a line at `base`.
    fn follows(&self, base: f64, top: f64, pitch: f64) -> bool {
        top + 0.75 * self.em - base <= pitch * self.em
    }

    /// Bands, except that one which leaves the first column empty and follows
    /// closely continues the row above: a wrapped cell.
    fn rows<'p, 'a>(&self, pieces: &[&'p Piece<'a>]) -> Vec<Row<'p, 'a>> {
        let mut out: Vec<Row> = Vec::new();
        let bands = self.bands(pieces);
        let row_step = self.row_step(&bands);
        for band in bands {
            if let Some(row) = out.last_mut() {
                let is_next_row =
                    base(&band) - row.base >= 0.8 * row_step && self.starts_cells(&band);
                if row.columns.len() > 1
                    && left(&band) >= row.columns[1].0 - self.em
                    && self.follows(row.base, top(&band), self.pitch())
                    && !is_next_row
                {
                    for piece in &band {
                        add_column(&mut row.columns, piece.l, piece.r, GAP * self.em);
                    }
                    row.base = row.base.max(base(&band));
                    row.pieces.extend(band);
                    continue;
                }
            }
            let mut columns = Vec::new();
            for piece in &band {
                add_column(&mut columns, piece.l, piece.r, GAP * self.em);
            }
            out.push(Row {
                columns,
                base: base(&band),
                pieces: band,
            });
        }
        out
    }

    /// The smallest step down to a band with something in the first column.
    /// Lines inside a cell are closer to each other than rows.
    fn row_step(&self, bands: &[Pieces]) -> f64 {
        let first = bands.iter().map(|b| left(b)).fold(f64::INFINITY, f64::min);
        bands
            .windows(2)
            .filter(|pair| left(&pair[1]) < first + self.em)
            .map(|pair| base(&pair[1]) - base(&pair[0]))
            .fold(f64::INFINITY, f64::min)
    }

    /// Several cells, and each begins like one: with a capital or a digit. Then
    /// it is a row of its own that doesn't repeat what stands in the first
    /// column.
    fn starts_cells(&self, band: &[&Piece]) -> bool {
        let begins = |piece: &&Piece| {
            let first = piece.text.chars().find(|c| c.is_alphanumeric());
            first.is_none_or(|c| c.is_uppercase() || c.is_ascii_digit())
        };
        self.columns(band).len() > 1 && band.iter().all(begins)
    }

    fn level(&self, [a, b]: [Side; 2]) -> bool {
        (a.top - b.top).abs() < 0.4 * self.em
            || (a.top + a.base - b.top - b.base).abs() < 0.8 * self.em
    }

    /// Whether the lines left and right of `x` in these rows are two columns
    /// of running text and not the cells of a table. The rhythm is the same in
    /// both, so the lines themselves must tell: they are long, most of them
    /// reach the right end, and enough start in the middle of a sentence. On
    /// one side there is nothing else, on the other the strip may be the first
    /// or last of several.
    fn is_running_text(&self, rows: &[&Row], x: f64) -> bool {
        let is_left = |&(l, r): &(f64, f64)| (l + r) / 2.0 <= x;
        let mostly = |n: usize, all: usize| 10 * n >= 6 * all;
        let is_single = |on_left: bool| {
            let single = |row: &&&Row| {
                let side = row.columns.iter().filter(|c| is_left(c) == on_left);
                side.count() == 1
            };
            mostly(rows.iter().filter(single).count(), rows.len())
        };
        let runs = |on_left: bool| {
            let mut lines: Pieces = Vec::new();
            for row in rows {
                let mut side = row.columns.iter().filter(|c| is_left(c) == on_left);
                let next_to_strip = if on_left {
                    side.next_back()
                } else {
                    side.next()
                };
                if let Some(&(l, r)) = next_to_strip {
                    lines.extend(row.pieces.iter().filter(|p| p.l >= l && p.r <= r));
                }
            }
            let l = left(&lines);
            let r = lines.iter().map(|p| p.r).fold(f64::NEG_INFINITY, f64::max);
            let long = lines.iter().filter(|p| p.r - l >= 0.8 * (r - l)).count();
            let (mut inside, mut start) = (0, 0);
            for piece in &lines {
                match piece.text.chars().find(|c| c.is_alphabetic()) {
                    Some(c) if c.is_lowercase() => inside += 1,
                    Some(c) if c.is_uppercase() => start += 1,
                    _ => {}
                }
            }
            r - l >= MIN_COLUMN * self.em && mostly(long, lines.len()) && 2 * inside >= start
        };
        (is_single(true) || is_single(false)) && runs(true) && runs(false)
    }

    /// The longest run of rows with one empty strip in common that separates
    /// independent columns. A table has such strips too, but its rows belong
    /// together.
    fn strip(&self, rows: &[Row]) -> Option<Strip> {
        let em = self.em;
        let tight = if self.whole { TIGHT_WHOLE } else { TIGHT };
        let mut best: Option<Strip> = None;
        let length = |s: &Option<Strip>| s.as_ref().map_or(0, |s| s.last - s.first);
        for first in 0..rows.len() {
            let possible = (rows.len() - first).min(MAX_STRIP_ROWS) - 1;
            if best.is_some() && possible <= length(&best) {
                break;
            }
            for pair in rows[first].columns.windows(2) {
                let (mut lo, mut hi) = (pair[0].1, pair[1].0);
                // Rows with something on both sides of the strip.
                let mut both = Vec::new();
                // Rows on one side that stand beside no row of the other.
                let mut between = 0;
                let mut alone: Option<(bool, f64)> = None;
                let mut end = first;
                while end < rows.len() && end - first < MAX_STRIP_ROWS {
                    let row = &rows[end];
                    let shared = row.columns.windows(2).find_map(|p| {
                        let (l, h) = (lo.max(p[0].1), hi.min(p[1].0));
                        (h - l >= 0.75 * GAP * em).then_some((l, h))
                    });
                    if let Some(strip) = shared {
                        (lo, hi) = strip;
                        both.push(end);
                        alone = None;
                    } else if row.right() <= (lo + TOUCH * em).max(hi - 0.75 * GAP * em) {
                        // All of it on one side. It may narrow the strip.
                        lo = lo.max(row.right().min(hi - 0.75 * GAP * em));
                    } else if row.left() >= (hi - TOUCH * em).min(lo + 0.75 * GAP * em) {
                        hi = hi.min(row.left().max(lo + 0.75 * GAP * em));
                    } else {
                        break;
                    }
                    if shared.is_none() {
                        let on_right = row.left() >= hi - TOUCH * em;
                        between += usize::from(alone.is_some_and(|(right, base)| {
                            right != on_right && row.base - base < em
                        }));
                        alone = Some((on_right, row.base));
                    }
                    end += 1;
                }
                if both.len() < 2 {
                    continue;
                }
                let x = (lo + hi) / 2.0;
                let levels = both.iter().filter(|&&k| self.level(rows[k].sides(x)));
                let levels = levels.count();
                let mut last = end - 1;
                if levels as f64 >= 0.75 * (both.len() + between) as f64 {
                    // Both sides have the same rhythm: a table, unless it is
                    // running text on both sides. A sidebar has its own rhythm.
                    let step = |k: usize| top(&rows[k + 1].pieces) + 0.75 * em - rows[k].base;
                    let usual = median((first..last).map(step).collect()).unwrap_or(0.0);
                    let sides: Vec<&Row> = both.iter().map(|&k| &rows[k]).collect();
                    let limit = if usual <= self.pitch() * em && self.is_running_text(&sides, x) {
                        (tight * em).max(1.1 * usual)
                    } else {
                        tight * em
                    };
                    last = first;
                    while last + 1 < end && step(last) <= limit {
                        last += 1;
                    }
                    both.retain(|&k| k <= last);
                    let typical = |side: usize| {
                        let widths = both.iter().map(|&k| rows[k].sides(x)[side].columns as f64);
                        median(widths.collect()).unwrap_or(0.0)
                    };
                    if both.len() < 2 || typical(0) < 20.0 || typical(1) < 20.0 {
                        continue;
                    }
                }
                if best.is_none() || last - first > length(&best) {
                    best = Some(Strip { first, last, x });
                }
            }
        }
        best
    }

    fn tree<'p, 'a>(&self, mut pieces: Pieces<'p, 'a>, depth: usize) -> Vec<Node<'p, 'a>> {
        let mut out = Vec::new();
        let rows = loop {
            let mut rows = self.rows(&pieces);
            let strip = if depth < MAX_DEPTH {
                self.strip(&rows)
            } else {
                None
            };
            let Some(Strip { first, last, x }) = strip else {
                break rows;
            };
            let all = |rows: Vec<Row<'p, 'a>>| -> Pieces<'p, 'a> {
                rows.into_iter().flat_map(|r| r.pieces).collect()
            };
            pieces = all(rows.split_off(last + 1));
            let (on_right, on_left): (Pieces, Pieces) = all(rows.split_off(first))
                .into_iter()
                .partition(|p| (p.l + p.r) / 2.0 > x);
            out.extend(self.tree(all(rows), depth + 1));
            out.push(Node::Columns(vec![
                self.tree(on_left, depth + 1),
                self.tree(on_right, depth + 1),
            ]));
        };
        for row in rows {
            // Cells get smaller with every step, so this ends by itself; the
            // limit only bounds the stack.
            if row.columns.len() > 1 && depth < 4 * MAX_DEPTH {
                let cells = self.columns(&row.pieces);
                out.push(Node::Row(
                    cells.into_iter().map(|c| self.tree(c, depth + 1)).collect(),
                ));
            } else if let Some(Node::Text(lines)) = out.last_mut() {
                lines.extend(row.pieces);
            } else {
                out.push(Node::Text(row.pieces));
            }
        }
        out
    }

    // ------------------------------------------------------------ text

    fn write(&self, nodes: &[Node], in_cell: bool) -> String {
        /// How a part was written, which decides what separates it.
        #[derive(PartialEq, Clone, Copy)]
        enum Kind {
            Text,
            Row,
            Columns,
        }
        let mut out = String::new();
        let mut before: Option<(Kind, bool)> = None;
        for node in nodes {
            let (kind, part) = match node {
                Node::Text(pieces) => (Kind::Text, self.paragraphs(pieces, in_cell)),
                Node::Row(cells) => {
                    let cells: Vec<String> = cells.iter().map(|c| self.write(c, true)).collect();
                    if cells.iter().all(|c| !c.contains('\n')) {
                        (Kind::Row, cells.join("\t"))
                    } else {
                        (Kind::Columns, flow(cells))
                    }
                }
                Node::Columns(columns) => {
                    let columns = columns.iter().map(|c| self.write(c, false)).collect();
                    (Kind::Columns, flow(columns))
                }
            };
            let one_line = !part.contains('\n');
            if let Some((kind_before, one_line_before)) = before {
                let close = match (kind_before, kind) {
                    (Kind::Row, Kind::Row) => true,
                    (Kind::Columns, _) | (_, Kind::Columns) => false,
                    _ => one_line_before && one_line,
                };
                out.push_str(if close { "\n" } else { "\n\n" });
            }
            out.push_str(&part);
            before = Some((kind, one_line));
        }
        out
    }

    /// Lines below each other → paragraphs.
    fn paragraphs(&self, pieces: &[&Piece], in_cell: bool) -> String {
        let em = self.em;
        let lines: Vec<Piece> = self
            .bands(pieces)
            .into_iter()
            .map(|band| self.join(band))
            .collect();
        let mut blocks: Vec<std::ops::Range<usize>> = Vec::new();
        for i in 0..lines.len() {
            match blocks.last_mut() {
                Some(block) if self.continues(&lines[i - 1], &lines[i]) => block.end = i + 1,
                _ => blocks.push(i..i + 1),
            }
        }
        let margins = Margins::new(&lines);
        let mut out = String::new();
        for (k, range) in blocks.iter().enumerate() {
            let block = &lines[range.clone()];
            if k > 0 {
                let above = &blocks[k - 1];
                let near = block[0].base - lines[above.end - 1].base <= self.pitch() * em;
                let single = block.len() == 1 && above.len() == 1;
                out.push_str(if near || single { "\n" } else { "\n\n" });
            }
            let start = block.iter().map(|l| l.l).fold(f64::INFINITY, f64::min);
            let end = block.iter().map(|l| l.r).fold(f64::NEG_INFINITY, f64::max);
            let end = end.max(margins.right(start - 1.2 * em, start + 1.2 * em));
            let longest = block.iter().map(|l| l.columns).max().unwrap_or(0);
            let single_lines = are_single_lines(block);
            out.push_str(&block[0].text);
            for pair in block.windows(2) {
                let keep_break = starts_with_list_marker(&pair[1].text)
                    || !in_cell
                        && (longest < 25 || single_lines || self.had_room(&pair[0], &pair[1], end));
                if keep_break {
                    out.push('\n');
                    out.push_str(&pair[1].text);
                } else {
                    glue(&mut out, &pair[1].text);
                }
            }
        }
        out
    }

    /// The pieces of one band as one line.
    fn join<'a>(&self, mut band: Pieces<'_, 'a>) -> Piece<'a> {
        band.sort_by(|a, b| a.l.total_cmp(&b.l));
        let mut words: Vec<Word> = band.iter().flat_map(|p| p.words.iter().copied()).collect();
        if self.right_to_left {
            // The pieces from right to left, and in each the engine's order.
            for (order, word) in words.iter_mut().enumerate() {
                word.order = order;
            }
        }
        words.sort_by(|a, b| a.l.total_cmp(&b.l));
        self.piece(words, None)
    }

    /// `next` is another line of the paragraph that `line` belongs to.
    fn continues(&self, line: &Piece, next: &Piece) -> bool {
        let overlap = line.r.min(next.r) - line.l.max(next.l);
        let em = line.em.max(next.em);
        let limit = if next.text.chars().next().is_some_and(is_cjk) {
            SAME_SIZE_CJK
        } else if self.whole {
            SAME_SIZE_WHOLE
        } else {
            SAME_SIZE
        };
        next.base - line.base <= self.pitch() * em
            && overlap > 0.5 * (line.r - line.l).min(next.r - next.l)
            && em / line.em.min(next.em) < limit
    }

    /// The first word of `next` would have fitted behind `line`, so the break
    /// between them was made on purpose.
    fn had_room(&self, line: &Piece, next: &Piece, right: f64) -> bool {
        let Some(first) = next.text.chars().next() else {
            return false;
        };
        let needed = if is_unspaced(first) {
            2.5 * self.em
        } else {
            let word = next.text.split(' ').next().unwrap_or_default();
            let per_column = (next.r - next.l) / next.columns.max(1) as f64;
            (columns_of(word) + 1) as f64 * per_column * 1.15 + 0.4 * self.em
        };
        right - line.r > needed
    }
}

/// Columns that follow one another. A sentence may run from one to the next.
fn flow(parts: Vec<String>) -> String {
    let mut out = String::new();
    for part in parts.into_iter().filter(|p| !p.is_empty()) {
        if out.is_empty() {
            out = part;
            continue;
        }
        let runs_on = part.chars().next().is_some_and(char::is_lowercase)
            && !out.ends_with(['.', '!', '?', ':'])
            && out
                .rsplit('\n')
                .next()
                .is_some_and(|l| l.chars().count() >= 20);
        if runs_on {
            glue(&mut out, &part);
        } else {
            out.push_str("\n\n");
            out.push_str(&part);
        }
    }
    out
}

/// Answers "how far right do the lines reach that start between a and b"
/// without going through all lines for every paragraph.
struct Margins {
    starts: Vec<f64>,
    /// `reach[k][i]` is the largest right end of the lines `i..i + 2^k`.
    reach: Vec<Vec<f64>>,
}

impl Margins {
    fn new(lines: &[Piece]) -> Self {
        let mut sorted: Vec<(f64, f64)> = lines.iter().map(|l| (l.l, l.r)).collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut reach = vec![sorted.iter().map(|l| l.1).collect::<Vec<f64>>()];
        let mut step = 1;
        while 2 * step <= sorted.len() {
            let below = &reach[reach.len() - 1];
            let level = (0..=sorted.len() - 2 * step)
                .map(|i| below[i].max(below[i + step]))
                .collect();
            reach.push(level);
            step *= 2;
        }
        Self {
            starts: sorted.into_iter().map(|l| l.0).collect(),
            reach,
        }
    }

    /// Both ends exclusive.
    fn right(&self, from: f64, to: f64) -> f64 {
        let a = self.starts.partition_point(|&l| l <= from);
        let b = self.starts.partition_point(|&l| l < to);
        if a >= b {
            return f64::NEG_INFINITY;
        }
        let k = (b - a).ilog2() as usize;
        self.reach[k][a].max(self.reach[k][b - (1 << k)])
    }
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
