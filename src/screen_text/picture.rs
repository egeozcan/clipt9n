//! What the recogniser gets to see, and what it missed.
//!
//! Pure pixel work in time linear in the picture, on every system the same.
//! *Points* are the units of the user interface: `scale` pixels each.

use super::{layout, numbers, OcrLine, OcrWord, Rect};

/// Border around the text, in pixels. Text that touches the edge isn't read.
const BORDER: usize = 12;
/// A table on a screen has fewer. This only keeps absurd pictures from taking
/// quadratic time.
const MOST_ROWS: usize = 300;
/// Below this many pixels per point the picture is doubled.
const DOUBLE_BELOW: f32 = 1.5;
/// Largest picture that doubling may produce.
const DOUBLE_UP_TO: usize = 12_000_000;
/// Steps of a [`Contrast`] per grey level. The background of a tile is a mean,
/// and at small sizes rounding it changes what the engine reads.
const STEPS: u16 = 64;
/// A pixel this far from its background belongs to a letter.
const LETTER_CONTRAST: u16 = 50 * STEPS;
/// Greys this close count as one colour.
const SAME_GREY: u8 = 6;
/// Points of the font when nothing was read that could tell the size.
const USUAL_FONT: f64 = 13.0;

/// A picture as the capture tools deliver it: three bytes per pixel.
#[derive(Clone, PartialEq, Eq)]
pub struct Rgb {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// One byte per pixel.
#[derive(Clone, PartialEq, Eq)]
pub struct Grey {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

/// Part of a picture, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl std::fmt::Debug for Rgb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rgb({}x{})", self.w, self.h)
    }
}

impl std::fmt::Debug for Grey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Grey({}x{})", self.w, self.h)
    }
}

impl Grey {
    pub fn new(w: usize, h: usize, fill: u8) -> Self {
        Self {
            w,
            h,
            px: vec![fill; w * h],
        }
    }

    pub fn area(&self) -> Area {
        Area {
            x: 0,
            y: 0,
            w: self.w,
            h: self.h,
        }
    }

    fn row(&self, y: usize) -> &[u8] {
        &self.px[y * self.w..][..self.w]
    }

    /// The most common grey along the edge of `area`: the colour of the page.
    fn edge_colour(&self, area: Area) -> u8 {
        let mut count = [0usize; 256];
        let (right, bottom) = (area.x + area.w - 1, area.y + area.h - 1);
        for y in [area.y, bottom] {
            for &v in &self.row(y)[area.x..=right] {
                count[usize::from(v)] += 1;
            }
        }
        for y in area.y..=bottom {
            for x in [area.x, right] {
                count[usize::from(self.px[y * self.w + x])] += 1;
            }
        }
        most_common(&count) as u8
    }
}

/// Index of the largest count, the first one with equal counts.
fn most_common(count: &[usize]) -> usize {
    let mut best = 0;
    for (i, &n) in count.iter().enumerate() {
        if n > count[best] {
            best = i;
        }
    }
    best
}

/// `points` in whole pixels, at least one.
fn pixels(points: f32, scale: f32) -> usize {
    (points * scale).round().max(1.0) as usize
}

/// Cut `area` out of `rgb` and drop the colours. `None` if nothing of the area
/// lies in the picture.
pub fn crop(rgb: &Rgb, area: Area) -> Option<Grey> {
    let w = area.w.min(rgb.w.checked_sub(area.x)?);
    let h = area.h.min(rgb.h.checked_sub(area.y)?);
    if w == 0 || h == 0 {
        return None;
    }
    let mut px = Vec::with_capacity(w * h);
    for y in area.y..area.y + h {
        let row = &rgb.px[(y * rgb.w + area.x) * 3..][..w * 3];
        px.extend(row.chunks_exact(3).map(|p| {
            let sum = u32::from(p[0]) * 19_595 + u32::from(p[1]) * 38_470 + u32::from(p[2]) * 7_471;
            ((sum + 0x8000) >> 16) as u8
        }));
    }
    Some(Grey { w, h, px })
}

/// A picture made for the recogniser, and the way back from its pixels to
/// those of the picture it was made from.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    pub picture: Grey,
    /// Pixels of `picture` per pixel of the original.
    factor: f32,
    x: f32,
    y: f32,
}

impl Prepared {
    fn new(mut picture: Grey, area: Area, scale: f32, max_side: usize) -> Self {
        let mut factor = 1.0;
        let longest = |g: &Grey| g.w.max(g.h);
        if scale < DOUBLE_BELOW
            && picture.px.len() * 4 < DOUBLE_UP_TO
            && longest(&picture) * 2 <= max_side
        {
            picture = doubled(&picture);
            factor = 2.0;
        }
        while longest(&picture) > max_side && longest(&picture) > 1 {
            picture = halved(&picture);
            factor /= 2.0;
        }
        Self {
            picture,
            factor,
            x: area.x as f32 - BORDER as f32,
            y: area.y as f32 - BORDER as f32,
        }
    }

    /// Move word boxes from the prepared picture into the original.
    pub fn to_original(&self, lines: Vec<OcrLine>) -> Vec<OcrLine> {
        let map = |r: Rect| Rect {
            l: r.l / self.factor + self.x,
            t: r.t / self.factor + self.y,
            r: r.r / self.factor + self.x,
            b: r.b / self.factor + self.y,
        };
        let mut lines = lines;
        for word in lines.iter_mut().flat_map(|l| l.words.iter_mut()) {
            word.rect = map(word.rect);
        }
        lines
    }
}

/// Dark text on a light page with a border, large enough for small fonts.
/// `max_side` is the engine's own limit.
pub fn prepare(grey: &Grey, area: Area, scale: f32, max_side: usize) -> Prepared {
    let edge = grey.edge_colour(area);
    let invert = edge < 128;
    let flip = |v: u8| if invert { 255 - v } else { v };
    let mut out = Grey::new(area.w + 2 * BORDER, area.h + 2 * BORDER, flip(edge));
    for y in 0..area.h {
        let from = &grey.row(area.y + y)[area.x..][..area.w];
        let to = &mut out.px[(y + BORDER) * out.w + BORDER..][..area.w];
        for (to, &from) in to.iter_mut().zip(from) {
            *to = flip(from);
        }
    }
    Prepared::new(out, area, scale, max_side)
}

/// The inside of the outermost shape: what is left of a button when its frame
/// is cut away. `None` if there is no shape or nothing would be left of it.
pub fn inside(grey: &Grey, scale: f32) -> Option<Area> {
    let edge = grey.edge_colour(grey.area());
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    for y in 0..grey.h {
        let row = grey.row(y);
        let differs = |v: &u8| v.abs_diff(edge) > 12;
        let Some(first) = row.iter().position(differs) else {
            continue;
        };
        let last = row.iter().rposition(differs).unwrap_or(first);
        x0 = x0.min(first);
        x1 = x1.max(last);
        y0 = y0.min(y);
        y1 = y;
    }
    if x0 == usize::MAX {
        return None;
    }
    let rim = pixels(3.0, scale);
    if x1 - x0 < 4 * rim || y1 - y0 < 3 * rim {
        return None;
    }
    Some(Area {
        x: x0 + rim,
        y: y0 + rim,
        w: x1 + 1 - x0 - 2 * rim,
        h: y1 + 1 - y0 - 2 * rim,
    })
}

/// Letters in the box of a whole line that its text doesn't have. Now and then
/// Vision takes two lines for one and answers with half of their text.
fn left_out(line: &OcrWord, shapes: &[Rect]) -> usize {
    // In other scripts one shape can be a whole word or a part of a character.
    if !line
        .text
        .chars()
        .all(|c| c < '\u{0530}' || !c.is_alphanumeric())
    {
        return 0;
    }
    let characters = line.text.chars().filter(|c| !c.is_whitespace()).count();
    let shapes = shapes_in(line.rect, shapes).count();
    // A letter is one shape at most: the dot of an "i" is too small to count.
    if 10 * shapes > 13 * characters + 30 {
        shapes - characters
    } else {
        0
    }
}

pub(super) fn shapes_in(area: Rect, shapes: &[Rect]) -> impl Iterator<Item = &Rect> {
    let Rect { l, t, r, b } = area;
    shapes.iter().filter(move |s| {
        let (x, y) = ((s.l + s.r) / 2.0, (s.t + s.b) / 2.0);
        l < x && x < r && t < y && y < b
    })
}

/// How far every pixel is from the background **around it**. One light/dark
/// decision for the whole picture loses white text on a coloured bubble next
/// to dark text on a white page; this finds both.
pub struct Contrast {
    /// Size of the picture with the border on each side.
    w: usize,
    h: usize,
    distance: Vec<u16>,
    /// The connected shapes that stand out from it, in pixels of the original
    /// picture.
    shapes: Vec<Rect>,
    area: Area,
    scale: f32,
}

impl Contrast {
    pub fn new(grey: &Grey, scale: f32) -> Self {
        let padded = with_border(grey);
        let tile = pixels(8.0, scale);
        let mut distance = distance_to_tiles(&padded, tile);
        solid_shapes(&padded, scale, &mut distance);
        Self {
            w: padded.w,
            h: padded.h,
            shapes: shapes(&distance, padded.w, padded.h),
            distance,
            area: grey.area(),
            scale,
        }
    }

    /// Dark text on white, whatever the background is.
    pub fn picture(&self, max_side: usize) -> Prepared {
        // The strongest letters become black; one pixel in 200 may be stronger.
        let mut count = vec![0usize; 256 * usize::from(STEPS)];
        for &v in &self.distance {
            count[usize::from(v)] += 1;
        }
        let rank = (self.distance.len() - 1) * 995 / 1000;
        let mut below = 0;
        let strongest = count.iter().position(|n| {
            below += n;
            below > rank
        });
        let strongest = (strongest.unwrap_or(0) as u32).max(60 * u32::from(STEPS));
        let dark = |v: u16| (u32::from(v) * 255).div_ceil(strongest).min(255) as u8;
        let picture = Grey {
            w: self.w,
            h: self.h,
            px: self.distance.iter().map(|&v| 255 - dark(v)).collect(),
        };
        Prepared::new(picture, self.area, self.scale, max_side)
    }

    /// Letter-sized shapes that no word covers: in rows of four or more, or as
    /// high as a digit and on the baseline of a word that was read. And those in
    /// the box of a line whose text is too short for them.
    pub fn unread(&self, lines: &[OcrLine]) -> usize {
        let em = layout::font_size(lines).unwrap_or(USUAL_FONT * f64::from(self.scale)) as f32;
        let words: Vec<Rect> = lines
            .iter()
            .flat_map(|l| l.words.iter())
            .map(|w| w.rect.grown(2.0))
            .collect();
        let (mut free, covered): (Vec<Rect>, Vec<Rect>) = self
            .shapes
            .iter()
            .copied()
            .filter(|s| {
                let (w, h) = (s.r - s.l, s.b - s.t);
                h > 0.35 * em && h < 1.3 * em && w > 0.08 * em && w < 1.6 * em
            })
            .partition(|s| !words.iter().any(|word| word.overlaps(s)));
        free.sort_by(|a, b| {
            let key = |r: &Rect| [r.l, r.t, r.r, r.b];
            key(a)
                .partial_cmp(&key(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut used = vec![false; free.len()];
        let mut letters: usize = lines
            .iter()
            .filter(|line| line.whole)
            .flat_map(|line| line.words.iter())
            .map(|line| left_out(line, &covered))
            .sum();
        // The ends of shorter rows.
        let mut short: Vec<Rect> = Vec::new();
        for start in 0..free.len() {
            if used[start] {
                continue;
            }
            used[start] = true;
            let (mut last, mut row) = (free[start], 1);
            for next in start + 1..free.len() {
                let shape = free[next];
                if shape.l - last.r >= 0.6 * em {
                    break;
                }
                let overlap = shape.shared_height(&last);
                let lower = (shape.b - shape.t).min(last.b - last.t);
                if !used[next] && overlap > 0.4 * lower {
                    used[next] = true;
                    last = shape;
                    row += 1;
                }
            }
            if row >= 4 {
                letters += row;
            } else {
                short.push(free[start]);
                short.extend((row > 1).then_some(last));
            }
        }
        letters + self.lone_digits(&short, &covered, lines, em)
    }

    /// Numbers that look different from what was read.
    pub fn misread_numbers(&self, lines: &[OcrLine]) -> usize {
        numbers::misread(lines, &self.shapes)
    }

    /// How many of `shapes` can be the single digits of a table or a short word: as
    /// high and wide as a digit, on the baseline of a word but not close behind it,
    /// where a chat has its ticks for messages that were read. Fewer than four are
    /// more often the parts of an icon, but one below or above a number is missing
    /// from its column, which is as bad as a missing word. So is one below what the
    /// engine makes of digits it can't read, or below another of them.
    fn lone_digits(&self, shapes: &[Rect], covered: &[Rect], lines: &[OcrLine], em: f32) -> usize {
        let words = || lines.iter().flat_map(|line| line.words.iter());
        let baselines: Vec<f32> = lines
            .iter()
            .flat_map(|line| line.words.iter().map(|word| (line.whole, word)))
            .filter_map(|(whole, word)| {
                if !whole {
                    return Some(layout::baseline(word) as f32);
                }
                // The box of a whole line doesn't tell, but its letters do.
                let mut ends: Vec<f32> = shapes_in(word.rect, covered).map(|s| s.b).collect();
                ends.sort_by(f32::total_cmp);
                ends.get(ends.len() / 2).copied()
            })
            .collect();
        let follows_a_word = |s: &Rect| {
            words().any(|word| {
                let word = &word.rect;
                word.shared_height(s) > 0.5 * (s.b - s.t) && word.r < s.r && s.l - word.r < 0.6 * em
            })
        };
        let can_be = |s: &&Rect| {
            let (w, h) = (s.r - s.l, s.b - s.t);
            h > 0.5 * em
                && h < 0.85 * em
                && w < 0.75 * em
                && baselines.iter().any(|base| (s.b - base).abs() < 0.12 * em)
                && !follows_a_word(s)
        };
        let shapes: Vec<Rect> = shapes.iter().filter(can_be).copied().collect();
        if shapes.len() > MOST_ROWS {
            return shapes.len();
        }
        // The icons behind the rows of a list are the same picture each time. A
        // column of digits can be too, but digits are higher than wide, and none
        // looks like an arrow.
        let is_repeated = |s: &Rect| {
            let mut others = shapes.iter().filter(|other| other.shares_column(s));
            others.next().is_some_and(|first| {
                self.look_alike(s, first) && others.all(|other| self.look_alike(s, other))
            })
        };
        let is_icon =
            |s: &Rect| (s.r - s.l > 0.9 * (s.b - s.t) || self.is_chevron(s)) && is_repeated(s);
        let digits: Vec<&Rect> = shapes.iter().filter(|s| !is_icon(s)).collect();
        if digits.len() >= 4 {
            return digits.len();
        }
        let is_number = |word: &&OcrWord| {
            word.text.contains(|c: char| c.is_ascii_digit())
                && !word.text.contains(char::is_alphabetic)
        };
        let numbers = words().filter(is_number).map(|word| word.rect);
        let missed = digits.iter().map(|s| **s);
        let missed = missed.filter(|s| layout::is_cell(s, lines, em) && !is_repeated(s));
        let column: Vec<Rect> = numbers
            .chain(layout::garbled_cells(lines, em))
            .chain(missed)
            .collect();
        let in_column = |s: &&&Rect| column.iter().any(|other| other.shares_column(s));
        4 * digits.iter().filter(in_column).count()
    }

    /// The arrow at the end of a row that opens something: its middle is on one
    /// side, both its ends are on the other.
    fn is_chevron(&self, s: &Rect) -> bool {
        let at = |v: f32| (v + BORDER as f32) as usize;
        let side = |height: f32| {
            let row = at(s.t + height * (s.b - s.t)) * self.w;
            let (mut sum, mut all) = (0.0, 0.0);
            for x in at(s.l)..at(s.r) {
                let ink = f32::from(self.distance[row + x]);
                sum += ink * (x - at(s.l)) as f32;
                all += ink;
            }
            sum / (all * (s.r - s.l)).max(1.0)
        };
        let (top, middle, bottom) = (side(0.1), side(0.5), side(0.9));
        // Both strokes are straight. A "5" has its stem where one would be.
        let straight = |end: f32, between: f32| (between - 0.5 * (end + middle)).abs() < 0.15;
        (middle - top) * (middle - bottom) > 0.15
            && straight(top, side(0.3))
            && straight(bottom, side(0.7))
    }

    /// The same picture in two places.
    fn look_alike(&self, a: &Rect, b: &Rect) -> bool {
        let at = |v: f32| (v + BORDER as f32) as usize;
        let (w, h) = (at(a.r) - at(a.l), at(a.b) - at(a.t));
        if w.abs_diff(at(b.r) - at(b.l)) > 1 || h.abs_diff(at(b.b) - at(b.t)) > 1 {
            return false;
        }
        let (mut differ, mut all) = (0u64, 1u64);
        for y in 0..h.min(at(b.b) - at(b.t)) {
            for x in 0..w.min(at(b.r) - at(b.l)) {
                let px = |r: &Rect| self.distance[(at(r.t) + y) * self.w + at(r.l) + x];
                let (one, other) = (px(a), px(b));
                differ += u64::from(one.abs_diff(other));
                all += u64::from(one.max(other));
            }
        }
        5 * differ < all
    }
}

/// Boxes of the connected shapes that stand out from their background, in
/// pixels of the picture without its border.
fn shapes(px: &[u16], w: usize, h: usize) -> Vec<Rect> {
    let mut seen = vec![false; px.len()];
    let mut stack = Vec::new();
    let mut out = Vec::new();
    for start in 0..px.len() {
        if seen[start] || px[start] <= LETTER_CONTRAST {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
        while let Some(at) = stack.pop() {
            let (x, y) = (at % w, at / w);
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let next = ny * w + nx;
                    if !seen[next] && px[next] > LETTER_CONTRAST {
                        seen[next] = true;
                        stack.push(next);
                    }
                }
            }
        }
        let at = |v: usize| v as f32 - BORDER as f32;
        out.push(Rect {
            l: at(x0),
            t: at(y0),
            r: at(x1 + 1),
            b: at(y1 + 1),
        });
    }
    out
}

/// The picture with its outermost pixels repeated around it.
fn with_border(grey: &Grey) -> Grey {
    let (w, h) = (grey.w + 2 * BORDER, grey.h + 2 * BORDER);
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let row = grey.row(y.saturating_sub(BORDER).min(grey.h - 1));
        px.extend(std::iter::repeat_n(row[0], BORDER));
        px.extend_from_slice(row);
        px.extend(std::iter::repeat_n(row[grey.w - 1], BORDER));
    }
    Grey { w, h, px }
}

/// The background of a tile is the most common grey, in 16 classes, of the
/// 3×3 tiles around it.
fn distance_to_tiles(grey: &Grey, tile: usize) -> Vec<u16> {
    const CLASSES: usize = 16;
    let (tw, th) = (grey.w.div_ceil(tile), grey.h.div_ceil(tile));
    let mut count = vec![[(0u32, 0u64); CLASSES]; tw * th];
    for y in 0..grey.h {
        let tiles = &mut count[y / tile * tw..][..tw];
        for (pixels, tile) in grey.row(y).chunks(tile).zip(tiles) {
            for &v in pixels {
                let class = &mut tile[usize::from(v >> 4)];
                class.0 += 1;
                class.1 += u64::from(v);
            }
        }
    }
    let mut background = vec![0u16; tw * th];
    for ty in 0..th {
        for tx in 0..tw {
            let mut sum = [(0u32, 0u64); CLASSES];
            for ny in ty.saturating_sub(1)..=(ty + 1).min(th - 1) {
                for nx in tx.saturating_sub(1)..=(tx + 1).min(tw - 1) {
                    for (sum, part) in sum.iter_mut().zip(&count[ny * tw + nx]) {
                        sum.0 += part.0;
                        sum.1 += part.1;
                    }
                }
            }
            let mut best = sum[0];
            for class in sum {
                if class.0 > best.0 {
                    best = class;
                }
            }
            let n = u64::from(best.0.max(1));
            background[ty * tw + tx] = ((best.1 * u64::from(STEPS) + n / 2) / n) as u16;
        }
    }
    let mut out = vec![0u16; grey.px.len()];
    for y in 0..grey.h {
        let tiles = &background[y / tile * tw..][..tw];
        let from = grey.row(y).chunks(tile);
        let to = out[y * grey.w..][..grey.w].chunks_mut(tile);
        for ((from, to), &background) in from.zip(to).zip(tiles) {
            for (from, to) in from.iter().zip(to) {
                *to = (u16::from(*from) * STEPS).abs_diff(background);
            }
        }
    }
    out
}

/// A solid shape of nearly one grey (a label, a button) is its own background.
///
/// The shape is found by its colour and never by its distance to the tiles: a
/// tile inside the label takes the label's colour, the label breaks, and
/// whether that happens depends on where the drag started.
fn solid_shapes(grey: &Grey, scale: f32, distance: &mut [u16]) {
    let Grey { w, h, ref px } = *grey;
    let mut count = [0usize; 256];
    for &v in px {
        count[usize::from(v)] += 1;
    }
    // Pixels sorted by grey, so that one search only visits its own greys. A
    // pixel then belongs to at most two areas, and the search stays linear.
    let mut start = [0usize; 257];
    for v in 0..256 {
        start[v + 1] = start[v] + count[v];
    }
    let mut next = start;
    let mut by_grey = vec![0u32; px.len()];
    for (at, &v) in px.iter().enumerate() {
        by_grey[next[usize::from(v)]] = at as u32;
        next[usize::from(v)] += 1;
    }
    // The most common grey first, with equal counts the darker one.
    let mut greys: Vec<u8> = (0..=255).collect();
    greys.sort_by_key(|&v| (std::cmp::Reverse(count[usize::from(v)]), v));

    let smallest = (60.0 * scale * scale) as usize;
    let heights = (10.0 * scale).round() as usize..=(44.0 * scale).round() as usize;
    let mut taken: Vec<u8> = Vec::new();
    // Which grey visited a pixel last; 0 is none.
    let mut visited = vec![0u8; px.len()];
    let mut stack = Vec::new();
    for colour in greys {
        if count[usize::from(colour)] < smallest.max(1) {
            break;
        }
        if taken.iter().any(|&t| t.abs_diff(colour) <= SAME_GREY) {
            continue;
        }
        taken.push(colour);
        let round = taken.len() as u8;
        let low = usize::from(colour.saturating_sub(SAME_GREY));
        let high = usize::from(colour.saturating_add(SAME_GREY));
        for &seed in &by_grey[start[low]..start[high + 1]] {
            if visited[seed as usize] == round {
                continue;
            }
            visited[seed as usize] = round;
            stack.push(seed);
            let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
            let mut size = 0usize;
            let mut members = Vec::new();
            while let Some(at) = stack.pop() {
                let i = at as usize;
                let (x, y) = (i % w, i / w);
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
                size += 1;
                // A page background is far too high; don't remember its pixels.
                if y1 - y0 < *heights.end() {
                    members.push(at);
                }
                let mut visit = |next: usize| {
                    if visited[next] != round && px[next].abs_diff(colour) <= SAME_GREY {
                        visited[next] = round;
                        stack.push(next as u32);
                    }
                };
                if x > 0 {
                    visit(i - 1);
                }
                if x + 1 < w {
                    visit(i + 1);
                }
                if y > 0 {
                    visit(i - w);
                }
                if y + 1 < h {
                    visit(i + w);
                }
            }
            let (bw, bh) = (x1 + 1 - x0, y1 + 1 - y0);
            let is_label = heights.contains(&bh) && 5 * bw >= 6 * bh && 2 * size >= bw * bh;
            if is_label {
                let bounds = Area {
                    x: x0,
                    y: y0,
                    w: bw,
                    h: bh,
                };
                Solid::new(grey, &members, bounds, scale).own_background(grey, colour, distance);
            }
        }
    }
}

/// A label with some space around it, its holes closed: the letters on it
/// belong to it.
struct Solid {
    /// Where the mask starts in the picture. It includes one pixel more on
    /// each side than the space around the label, so it can start at -1.
    x: isize,
    y: isize,
    w: usize,
    h: usize,
    outside: Vec<bool>,
    bounds: Area,
    rim: usize,
    around: usize,
}

impl Solid {
    fn new(grey: &Grey, members: &[u32], bounds: Area, scale: f32) -> Self {
        let around = pixels(2.0, scale);
        let x = bounds.x.saturating_sub(around);
        let y = bounds.y.saturating_sub(around);
        let w = (bounds.x + bounds.w + around).min(grey.w) - x + 2;
        let h = (bounds.y + bounds.h + around).min(grey.h) - y + 2;
        let mut label = vec![false; w * h];
        for &at in members {
            let at = at as usize;
            label[(at / grey.w - y + 1) * w + at % grey.w - x + 1] = true;
        }
        // Outside is what can be reached from the corner without crossing the
        // label.
        let mut outside = vec![false; w * h];
        outside[0] = true;
        let mut stack = vec![0usize];
        while let Some(at) = stack.pop() {
            neighbours(at, w, h, |next| {
                if !outside[next] && !label[next] {
                    outside[next] = true;
                    stack.push(next);
                }
            });
        }
        Self {
            x: x as isize - 1,
            y: y as isize - 1,
            w,
            h,
            outside,
            bounds,
            rim: pixels(1.0, scale),
            around,
        }
    }

    /// Measure the inside against the label's own grey, and clear the blended
    /// edge: it would stay behind as a frame, and the word wouldn't be read.
    fn own_background(&self, grey: &Grey, colour: u8, distance: &mut [u16]) {
        let filled = self.outside.iter().filter(|o| !**o).count();
        if 4 * filled < 3 * self.bounds.w * self.bounds.h {
            return;
        }
        let edge = self.within(true, self.rim);
        let near = self.within(false, self.around);
        for my in 1..self.h - 1 {
            for mx in 1..self.w - 1 {
                let at = my * self.w + mx;
                let x = (self.x + mx as isize) as usize;
                let y = (self.y + my as isize) as usize;
                let to = &mut distance[y * grey.w + x];
                if !edge[at] {
                    let d = grey.px[y * grey.w + x].abs_diff(colour);
                    *to = if d < 8 { 0 } else { u16::from(d) * STEPS };
                } else if near[at] {
                    *to = 0;
                }
            }
        }
    }

    /// Everything at most `steps` steps over the four neighbours away from the
    /// outside (`true`) or from the label (`false`).
    fn within(&self, outside: bool, steps: usize) -> Vec<bool> {
        let mut mask: Vec<bool> = self.outside.iter().map(|&o| o == outside).collect();
        let mut front: Vec<usize> = (0..mask.len()).filter(|&at| mask[at]).collect();
        for _ in 0..steps {
            let mut next_front = Vec::new();
            for at in front {
                neighbours(at, self.w, self.h, |next| {
                    if !mask[next] {
                        mask[next] = true;
                        next_front.push(next);
                    }
                });
            }
            front = next_front;
        }
        mask
    }
}

fn neighbours(at: usize, w: usize, h: usize, mut visit: impl FnMut(usize)) {
    let (x, y) = (at % w, at / w);
    if x > 0 {
        visit(at - 1);
    }
    if x + 1 < w {
        visit(at + 1);
    }
    if y > 0 {
        visit(at - w);
    }
    if y + 1 < h {
        visit(at + w);
    }
}

/// Twice the size, with Catmull-Rom interpolation.
fn doubled(grey: &Grey) -> Grey {
    let (w, h) = (grey.w, grey.h);
    let mut wide = Vec::with_capacity(2 * w * h);
    for y in 0..h {
        let row = grey.row(y);
        for x in 0..2 * w {
            wide.push(between(x, w, |i| row[i]));
        }
    }
    let mut px = Vec::with_capacity(4 * w * h);
    for y in 0..2 * h {
        for x in 0..2 * w {
            px.push(between(y, h, |i| wide[i * 2 * w + x]));
        }
    }
    Grey {
        w: 2 * w,
        h: 2 * h,
        px,
    }
}

/// Pixel `at` of a line of `len` pixels stretched to twice its length.
fn between(at: usize, len: usize, pixel: impl Fn(usize) -> u8) -> u8 {
    // The new pixel lies a quarter before or behind the centre of the old one;
    // these are the values of the kernel there, times 128.
    const WEIGHTS: [i32; 4] = [-9, 111, 29, -3];
    let centre = (at / 2) as isize;
    let behind = at % 2 == 1;
    let sum: i32 = (0..4isize)
        .zip(WEIGHTS)
        .map(|(k, weight)| {
            let i = if behind {
                centre - 1 + k
            } else {
                centre + 1 - k
            };
            let i = i.clamp(0, len as isize - 1) as usize;
            weight * i32::from(pixel(i))
        })
        .sum();
    ((sum + 64) >> 7).clamp(0, 255) as u8
}

/// Half the size, each pixel the mean of four.
fn halved(grey: &Grey) -> Grey {
    let (w, h) = (grey.w.div_ceil(2), grey.h.div_ceil(2));
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let upper = grey.row(2 * y);
        let lower = grey.row((2 * y + 1).min(grey.h - 1));
        for x in 0..w {
            let (a, b) = (2 * x, (2 * x + 1).min(grey.w - 1));
            let sum: u16 = [upper[a], upper[b], lower[a], lower[b]]
                .into_iter()
                .map(u16::from)
                .sum();
            px.push(((sum + 2) / 4) as u8);
        }
    }
    Grey { w, h, px }
}

#[cfg(test)]
#[path = "picture_tests.rs"]
mod tests;
