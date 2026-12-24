//! A formatted text whose words can be exchanged.
//!
//! The model gets the plain text. Only where a part of a line is formatted
//! differently from the rest, numbered tags stand around it: `Bitte <1>heute</1>
//! antworten.` What they mean stays here, and so do lists, paragraphs and
//! the formatting of whole lines. If the reply doesn't fit, the formatting is
//! given up, never the words.

use std::fmt;
use std::ops::Range;

use super::clean::{self, escape, Format, Kind};
use super::{attributes, is_emoji};
use crate::scan::is_unspaced;
use crate::split::weight;

/// Above that a copy isn't looked at.
const MAX_HTML: usize = 256 * 1024;
/// More tags than that ask too much of a model.
const MAX_TAGS: usize = 24;
/// Above so many tags every one must have [`WORDS_PER_TAG`]: a text in which
/// every other word has a format is code in colors.
const FEW_TAGS: usize = 4;
const WORDS_PER_TAG: usize = 5;
/// Elements inside each other.
const MAX_DEPTH: usize = 60;
/// Parts of one line, and attributes of one element. No editor comes near.
const MAX_PARTS: usize = 200;

/// `Debug` shows counts, never text.
pub struct Template {
    elements: Vec<Element>,
    items: Vec<Item>,
    /// What stood between the lines of the plain text.
    separators: Vec<String>,
    tagged: String,
    tags: usize,
}

/// An element as it is pasted.
struct Element {
    open: String,
    name: &'static str,
    format: Format,
    parent: Place,
}

/// The innermost element around something.
type Place = Option<usize>;

enum Item {
    Line(Line),
    /// A line break, an empty paragraph, white space that shows.
    Fixed(Place, String),
}

struct Line {
    /// The sign in front of a list item, where the plain text has one. The
    /// HTML doesn't: it is part of the list.
    marker: String,
    /// White space at the ends that shows.
    ends: (String, String),
    keeps_space: bool,
    /// Where what has no tag belongs.
    base: Place,
    /// An address that is a link as a whole line.
    address: Option<String>,
    tags: Vec<Tagged>,
    /// How many letters have no tag.
    untagged: usize,
}

/// Words with a tag around them.
struct Tagged {
    number: usize,
    place: Place,
    is_link: bool,
    words: String,
}

impl fmt::Debug for Template {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Template")
            .field("items", &self.items.len())
            .field("tags", &self.tags)
            .finish()
    }
}

/// The formatting of a selection that was copied as `html` and as `plain`.
/// `None`: it has none, or it can't be kept safely. Then the plain text is
/// all there is.
pub fn parse(html: &str, plain: &str) -> Option<Template> {
    if html.len() > MAX_HTML || !numbered_tags(plain).is_empty() {
        return None;
    }
    let mut reader = Reader::default();
    reader.read(html)?;
    reader.finish(plain)
}

struct NumberedTag {
    range: Range<usize>,
    number: usize,
    is_end: bool,
}

/// Every `<1>` and `</1>`, also with spaces in it.
fn numbered_tags(text: &str) -> Vec<NumberedTag> {
    let tag = |at: usize| {
        let inside = &text[at + 1..];
        // Room for "/", three digits and a few spaces.
        let end = inside.bytes().take(9).position(|b| b == b'>')?;
        let inside = &inside[..end];
        let name = inside.trim();
        let digits = name.strip_prefix('/').map(str::trim_start);
        let number = digits.unwrap_or(name);
        let is_number = (1..=3).contains(&number.len());
        (is_number && number.bytes().all(|b| b.is_ascii_digit())).then(|| NumberedTag {
            range: at..at + inside.len() + 2,
            number: number.parse().unwrap_or_default(),
            is_end: digits.is_some(),
        })
    };
    text.match_indices('<')
        .filter_map(|(at, _)| tag(at))
        .collect()
}

// ===================================================================
// Reading the HTML
// ===================================================================

#[derive(Default)]
struct Reader {
    elements: Vec<Element>,
    items: Vec<Raw>,
    open: Vec<Open>,
    place: Place,
    /// The text since the last line break, by its place.
    line: Vec<(Place, String)>,
    /// Open elements whose text isn't shown.
    hidden: usize,
}

enum Raw {
    Line(Vec<(Place, String)>),
    Fixed(Place, String),
}

struct Open {
    name: String,
    /// What to go back to.
    place: Place,
    is_block: bool,
    is_hidden: bool,
    /// How many items there were before it.
    items: usize,
}

impl Reader {
    fn read(&mut self, html: &str) -> Option<()> {
        let mut rest = html;
        while !rest.is_empty() {
            let text_len = rest.find('<').unwrap_or(rest.len());
            let (text, markup) = rest.split_at(text_len);
            if !text.is_empty() {
                self.text(&decode(text)?)?;
            }
            let Some(markup) = markup.strip_prefix('<') else {
                break;
            };
            rest = if let Some(comment) = markup.strip_prefix("!--") {
                comment.split_once("-->")?.1
            } else if let Some(end) = markup.strip_prefix('/') {
                let (name, after) = end.split_once('>')?;
                self.end(&name.trim().to_ascii_lowercase())?;
                after
            } else if markup
                .get(..8)
                .is_some_and(|start| start.eq_ignore_ascii_case("!doctype"))
            {
                markup.split_once('>')?.1
            } else {
                self.start(markup)?
            };
        }
        self.end_line();
        self.open.is_empty().then_some(())
    }

    fn start<'a>(&mut self, markup: &'a str) -> Option<&'a str> {
        // Also ends at the ":" of Word's own elements.
        let name_len = markup
            .find(|c: char| c.is_whitespace() || matches!(c, '>' | '/'))
            .unwrap_or(markup.len());
        let name = markup[..name_len].to_ascii_lowercase();
        let kind = clean::kind(&name)?;
        let (attributes, after) = attributes(&markup[name_len..])?;
        if attributes.len() > MAX_PARTS {
            return None;
        }
        let mut decoded: Vec<(String, String)> = Vec::new();
        for (name, value) in attributes {
            let name = name.to_ascii_lowercase();
            // As in a browser, the first one counts.
            if !decoded.iter().any(|(earlier, _)| *earlier == name) {
                // Only what would be used has to be understood.
                decoded.push((name, decode(value).unwrap_or_default()));
            }
        }
        match kind {
            Kind::Break => {
                self.end_line();
                let is_last = decoded
                    .iter()
                    .any(|(name, value)| name == "class" && value == "Apple-interchange-newline");
                // Chrome and Safari add it to a selection that goes on into the
                // next paragraph, and know it by its name.
                let line_break = if is_last {
                    "<br class=\"Apple-interchange-newline\">"
                } else {
                    "<br>"
                };
                self.items.push(Raw::Fixed(self.place, line_break.into()));
            }
            Kind::Picture => {
                let alt = decoded.iter().find(|(name, _)| name == "alt");
                let (_, alt) = alt.filter(|(_, alt)| is_emoji(alt))?;
                self.text(alt)?;
            }
            Kind::Ignored if clean::is_void(&name) => {}
            Kind::Ignored | Kind::Inline | Kind::Block => {
                let is_block = kind == Kind::Block;
                if is_block {
                    self.end_line();
                }
                if self.open.len() >= MAX_DEPTH {
                    return None;
                }
                let tag = if kind == Kind::Ignored {
                    clean::Tag {
                        hidden: clean::tag("span", &decoded).hidden,
                        ..clean::Tag::default()
                    }
                } else {
                    clean::tag(&name, &decoded)
                };
                self.open.push(Open {
                    name,
                    place: self.place,
                    is_block,
                    is_hidden: tag.hidden,
                    items: self.items.len(),
                });
                self.hidden += usize::from(tag.hidden);
                if !tag.open.is_empty() {
                    self.elements.push(Element {
                        open: tag.open,
                        name: tag.name,
                        format: tag.format,
                        parent: self.place,
                    });
                    self.place = Some(self.elements.len() - 1);
                }
            }
        }
        Some(after)
    }

    fn end(&mut self, name: &str) -> Option<()> {
        let open = self.open.pop().filter(|open| open.name == name)?;
        if open.is_block {
            self.end_line();
            if self.items.len() == open.items {
                self.items.push(Raw::Fixed(self.place, String::new()));
            }
        }
        self.hidden -= usize::from(open.is_hidden);
        self.place = open.place;
        Some(())
    }

    fn text(&mut self, text: &str) -> Option<()> {
        if self.hidden > 0 {
            // It would be sent, or pasted, without being seen.
            return text.trim().is_empty().then_some(());
        }
        if !keeps_space(&self.elements, self.place) {
            self.line.push((self.place, text.into()));
            return Some(());
        }
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.end_line();
                self.items.push(Raw::Fixed(self.place, "\n".into()));
            }
            if !line.is_empty() {
                self.line
                    .push((self.place, line.trim_end_matches('\r').into()));
            }
        }
        Some(())
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        if line.iter().any(|(_, text)| has_words(text)) {
            self.items.push(Raw::Line(line));
            return;
        }
        // Between elements it is only there for whoever reads the HTML.
        for (place, text) in line {
            if text.contains('\u{a0}') || keeps_space(&self.elements, place) && !text.is_empty() {
                self.items.push(Raw::Fixed(place, escape(&text)));
            }
        }
    }
}

/// The places around one, from the inside to the outside, with itself.
fn places(elements: &[Element], place: Place) -> impl Iterator<Item = usize> + Clone + '_ {
    std::iter::successors(place, |at| elements[*at].parent)
}

fn around(elements: &[Element], place: Place) -> impl Iterator<Item = &Element> + Clone {
    places(elements, place).map(|at| &elements[at])
}

fn keeps_space(elements: &[Element], place: Place) -> bool {
    around(elements, place).find_map(|element| element.format.keeps_space) == Some(true)
}

/// Text without its entities. `None`: one is unknown.
fn decode(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let name_len = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
            .unwrap_or(rest.len());
        let (name, after) = rest.split_at(name_len);
        let Some(after) = after.strip_prefix(';') else {
            // "R&D"
            out.push('&');
            continue;
        };
        out.push(match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            "nbsp" => '\u{a0}',
            _ => {
                let number = name.strip_prefix('#')?;
                let number = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                char::from_u32(number).filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))?
            }
        });
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

fn has_words(text: &str) -> bool {
    text.contains(|c: char| !c.is_whitespace())
}

// ===================================================================
// Finding the lines in the plain text
// ===================================================================

/// What a part of a line looks like. Fonts and sizes are left out: with one
/// more tag for every change of them nobody would be helped.
#[derive(PartialEq, Clone, Default)]
struct Look {
    link: Option<String>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    raised: Option<&'static str>,
    small: bool,
    color: Option<clean::Color>,
    background: Option<clean::Color>,
}

/// Words of a line with the same look.
struct Run {
    range: Range<usize>,
    place: Place,
    /// How much of it came from that place.
    letters: usize,
    /// Not only a comma or a bullet.
    has_letters: bool,
    look: Look,
}

impl Reader {
    fn finish(self, plain: &str) -> Option<Template> {
        let mut template = Template {
            elements: self.elements,
            items: Vec::new(),
            separators: Vec::new(),
            tagged: String::new(),
            tags: 0,
        };
        let is_line = |item: &Raw| matches!(item, Raw::Line(_));
        let last = self.items.iter().rposition(is_line)?;
        let mut is_formatted = false;
        let (mut has_white, mut has_black) = (false, false);
        let mut at = 0;
        for (i, item) in self.items.into_iter().enumerate() {
            let pieces = match item {
                Raw::Fixed(place, html) => {
                    template.items.push(Item::Fixed(place, html));
                    continue;
                }
                Raw::Line(pieces) => pieces,
            };
            for (place, _) in pieces.iter().filter(|(_, text)| has_words(text)) {
                let color = template.color_on_unknown(*place);
                has_white |= color.is_some_and(clean::Color::is_white);
                has_black |= color.is_some_and(clean::Color::is_dark);
            }
            is_formatted |= template.add_line(&pieces, plain, &mut at, i == last)?;
        }
        let rest = &plain[at..];
        // In a dark window all of the text is white. White next to black is
        // there to be overlooked.
        if has_words(rest) || !is_formatted || (has_white && has_black) {
            return None;
        }
        template.separators.push(rest.to_string());
        template.tagged.push_str(rest);
        let words = plain.split_whitespace().count()
            + plain.chars().filter(|c| is_unspaced(*c)).count() / 2;
        let tags = template.tags;
        (tags <= MAX_TAGS && (tags <= FEW_TAGS || words >= tags * WORDS_PER_TAG))
            .then_some(template)
    }
}

struct Found {
    /// With the sign of a list item.
    start: usize,
    /// Where the words of each piece are, if it has any.
    pieces: Vec<Option<Range<usize>>>,
}

/// Find the words of a line in the plain text after `at`. Only the white
/// space may differ.
fn find(pieces: &[(Place, String)], plain: &str, at: usize) -> Option<Found> {
    let start = plain.len() - plain[at..].trim_start().len();
    let match_from = |mut at: usize| {
        let mut found = Vec::new();
        for (_, text) in pieces {
            let mut range: Option<Range<usize>> = None;
            for c in text.chars().filter(|c| !c.is_whitespace()) {
                let rest = plain[at..].trim_start();
                let here = plain.len() - rest.len();
                if !rest.starts_with(c) {
                    return None;
                }
                at = here + c.len_utf8();
                range = Some(range.map_or(here, |range| range.start)..at);
            }
            found.push(range);
        }
        Some(found)
    };
    let pieces = match_from(start).or_else(|| match_from(start + marker_len(&plain[start..])?))?;
    Some(Found { start, pieces })
}

/// The length of a bullet or a number in front of a list item, with the
/// space after it.
fn marker_len(line: &str) -> Option<usize> {
    let sign_len = line.find(char::is_whitespace)?;
    let sign = &line[..sign_len];
    let is_bullet = matches!(
        sign,
        "•" | "◦" | "▪" | "■" | "‣" | "·" | "*" | "-" | "–" | "o"
    );
    let is_number = sign
        .strip_suffix(['.', ')'])
        .is_some_and(|number| number.len() <= 3 && number.bytes().all(|b| b.is_ascii_digit()));
    if !is_bullet && !is_number {
        return None;
    }
    let after = &line[sign_len..];
    let space = after.len() - after.trim_start_matches([' ', '\t', '\u{a0}']).len();
    Some(sign_len + space)
}

impl Template {
    /// Take over the line that stands in the plain text after `at`, and
    /// whether it has a format that is worth keeping.
    fn add_line(
        &mut self,
        pieces: &[(Place, String)],
        plain: &str,
        at: &mut usize,
        is_last: bool,
    ) -> Option<bool> {
        let is_first = self.separators.is_empty();
        let found = find(pieces, plain, *at)?;
        let separator = &plain[*at..found.start];
        let mut runs = self.runs(pieces, &found.pieces, plain)?;
        let (start, end) = (runs.first()?.range.start, runs.last()?.range.end);
        let has_line_end = |text: &str| text.contains(['\n', '\r']);
        if has_line_end(&plain[found.start..end]) || !(is_first || has_line_end(separator)) {
            return None;
        }

        let (base, look) = self.base(&runs);
        runs.retain(|run| run.look != look && (run.look.link.is_some() || run.has_letters));
        let is_formatted = !runs.is_empty() || self.is_formatted(base, &look);
        let text = &plain[start..end];
        let keeps_space = keeps_space(&self.elements, base);
        let mut line = Line {
            marker: plain[found.start..start].to_string(),
            ends: ends(pieces, is_first, is_last, keeps_space),
            keeps_space,
            base,
            address: (look.link.is_some() && is_address(text)).then(|| text.to_string()),
            tags: Vec::new(),
            untagged: letters(text),
        };
        self.separators.push(separator.to_string());
        for run in runs {
            self.tags += 1;
            let number = self.tags;
            let words = &plain[run.range.clone()];
            self.tagged.push_str(&plain[*at..run.range.start]);
            self.tagged
                .push_str(&format!("<{number}>{words}</{number}>"));
            *at = run.range.end;
            line.untagged -= letters(words);
            line.tags.push(Tagged {
                number,
                place: run.place,
                is_link: run.look.link.is_some(),
                words: words.to_string(),
            });
        }
        self.tagged.push_str(&plain[*at..end]);
        *at = end;
        self.items.push(Item::Line(line));
        Some(is_formatted)
    }

    /// The line in parts of the same look.
    fn runs(
        &self,
        pieces: &[(Place, String)],
        found: &[Option<Range<usize>>],
        plain: &str,
    ) -> Option<Vec<Run>> {
        let mut runs: Vec<Run> = Vec::new();
        for ((place, _), range) in pieces.iter().zip(found) {
            let Some(range) = range.clone() else {
                continue;
            };
            let look = self.look(*place)?;
            let letters = range.len();
            let has_letters = plain[range.clone()].contains(char::is_alphanumeric);
            match runs.last_mut().filter(|last| last.look == look) {
                Some(last) => {
                    last.range.end = range.end;
                    last.has_letters |= has_letters;
                    if letters > last.letters {
                        (last.place, last.letters) = (*place, letters);
                    }
                }
                None => runs.push(Run {
                    range,
                    place: *place,
                    letters,
                    has_letters,
                    look,
                }),
            }
        }
        (runs.len() <= MAX_PARTS).then_some(runs)
    }

    /// `None`: the text can't be read on its background.
    fn look(&self, place: Place) -> Option<Look> {
        let mut look = Look::default();
        let (mut bold, mut italic) = (None, None);
        let (mut color, mut background) = (None, None);
        for element in around(&self.elements, place) {
            let format = &element.format;
            bold = bold.or(format.bold);
            italic = italic.or(format.italic);
            look.link = look.link.or_else(|| format.link.clone());
            look.raised = look.raised.or(format.raised);
            look.underline |= format.underline;
            look.strike |= format.strike;
            look.code |= format.code;
            look.small |= format.small;
            color = color.or(format.color.as_ref());
            if background.is_none() && clean::kind(element.name) != Some(Kind::Block) {
                look.background = format.background.clone();
            }
            background = background.or(format.background.as_ref());
        }
        if color.zip(background).is_some_and(|(a, b)| a.is_like(b)) {
            return None;
        }
        (look.bold, look.italic) = (bold == Some(true), italic == Some(true));
        look.background = look.background.filter(|color| !color.is_white());
        if look.link.is_some() {
            // Part of being a link.
            look.underline = false;
        } else {
            look.color = color.filter(|color| !color.is_usual()).cloned();
        }
        Some(look)
    }

    /// The color of a text whose background isn't known.
    fn color_on_unknown(&self, place: Place) -> Option<&clean::Color> {
        let mut formats = around(&self.elements, place).map(|element| &element.format);
        if formats.clone().any(|format| format.background.is_some()) {
            return None;
        }
        formats.find_map(|format| format.color.as_ref())
    }

    /// What gets no tag: the words without any format. If all of the line
    /// has one, it is the most common one, but a link always gets a tag
    /// unless it is the whole line.
    fn base(&self, runs: &[Run]) -> (Place, Look) {
        let of = |run: &Run| (run.place, run.look.clone());
        let plain = Look::default();
        let words = || runs.iter().filter(|run| run.has_letters);
        let longest = |look: &Look| {
            let same = runs.iter().filter(|run| run.look == *look);
            same.max_by_key(|run| (run.has_letters, run.letters))
        };
        if words().any(|run| run.look == plain) {
            return longest(&plain).map_or((None, plain), of);
        }
        let share = |look: &Look| -> usize {
            let same = words().filter(|run| run.look == *look);
            same.map(|run| run.range.len()).sum()
        };
        let formatted = words().filter(|run| run.look.link.is_none());
        if let Some(most) = formatted.max_by_key(|run| share(&run.look)) {
            return longest(&most.look).map_or((None, plain), of);
        }
        if let [whole] = runs {
            return of(whole);
        }
        // Links and what is between them.
        if let Some(between) = runs.iter().find(|run| run.look.link.is_none()) {
            return of(between);
        }
        let links = places(&self.elements, runs[0].place)
            .filter(|at| self.elements[*at].format.link.is_some());
        let place = links.last().and_then(|at| self.elements[at].parent);
        (place, plain)
    }

    /// Whether a line without any tag has a format that is worth keeping.
    fn is_formatted(&self, place: Place, look: &Look) -> bool {
        *look != Look::default()
            || around(&self.elements, place).any(|element| {
                matches!(
                    element.name,
                    "h1" | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                        | "li"
                        | "blockquote"
                        | "pre"
                        | "dt"
                        | "dd"
                )
            })
    }
}

/// The white space at both ends of a line that shows.
fn ends(
    pieces: &[(Place, String)],
    is_first: bool,
    is_last: bool,
    keeps_space: bool,
) -> (String, String) {
    let text: String = pieces.iter().map(|(_, text)| text.as_str()).collect();
    // A selection may begin or end between two words.
    let end = |space: &str, is_outermost: bool| {
        if keeps_space || space.contains('\u{a0}') {
            escape(space)
        } else if is_outermost && !space.is_empty() {
            " ".to_string()
        } else {
            String::new()
        }
    };
    let start_len = text.len() - text.trim_start().len();
    let end_at = text.trim_end().len();
    (
        end(&text[..start_len], is_first),
        end(&text[end_at..], is_last),
    )
}

// ===================================================================
// Putting the reply in
// ===================================================================

impl Template {
    /// What is sent: the plain text, with tags if [`Self::has_tags`].
    pub fn tagged(&self) -> &str {
        &self.tagged
    }

    pub fn has_tags(&self) -> bool {
        self.tags > 0
    }

    /// The reply in the formatting of the source, as HTML and as plain text.
    /// `None` unless every line and every tag is where it belongs.
    pub fn merge(&self, reply: &str) -> Option<(String, String)> {
        let mut replies = lines_with_words(reply);
        let mut writer = Writer {
            template: self,
            html: String::new(),
            open: Vec::new(),
        };
        let mut plain = String::new();
        let mut separators = self.separators.iter();
        for item in &self.items {
            let line = match item {
                Item::Line(line) => line,
                Item::Fixed(place, html) => {
                    writer.go_to(*place);
                    writer.html.push_str(html);
                    continue;
                }
            };
            let segments = line.fill(replies.next()?)?;
            // What is around the text isn't part of the result.
            let separator = separators.next().filter(|_| !plain.is_empty());
            plain.push_str(separator.map_or("", String::as_str));
            plain.push_str(&line.marker);
            writer.write(line.base, &line.ends.0);
            for (i, (place, text)) in segments.iter().enumerate() {
                plain.push_str(text);
                let next = segments.get(i + 1);
                let last = i.checked_sub(1).and_then(|last| segments.get(last));
                let around = last.zip(next).filter(|_| !has_words(text));
                let inner = around.and_then(|(last, next)| self.shared(last.0, next.0));
                writer.write(inner.or(*place), &shown(text, line.keeps_space));
            }
            writer.write(line.base, &line.ends.1);
        }
        writer.go_to(None);
        replies.next().is_none().then_some((writer.html, plain))
    }

    /// Where the space between two places belongs if one format goes across
    /// it, as in a link with one bold word.
    fn shared(&self, a: Place, b: Place) -> Place {
        let inside: Vec<usize> = places(&self.elements, a).collect();
        let place = places(&self.elements, b).find(|at| inside.contains(at));
        place.filter(|_| self.look(place).is_some_and(|look| look != Look::default()))
    }

    /// The reply without the tags, for when [`Self::merge`] refuses it. With
    /// as many lines as the source it also gets back what was between them.
    pub fn plain(&self, reply: &str) -> String {
        if !self.has_tags() {
            return reply.to_string();
        }
        let reply = without_tags(reply);
        let lines: Vec<&str> = lines_with_words(&reply).collect();
        // One in front of each line, and one after the last.
        if lines.len() + 1 != self.separators.len() {
            return reply;
        }
        let mut plain = String::new();
        for (i, line) in lines.into_iter().enumerate() {
            if i > 0 {
                plain.push_str(&self.separators[i]);
            }
            plain.push_str(line);
        }
        plain
    }
}

fn lines_with_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

fn without_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for tag in numbered_tags(text) {
        out.push_str(&text[at..tag.range.start]);
        at = tag.range.end;
    }
    out.push_str(&text[at..]);
    out
}

/// A web or e-mail address and nothing else.
fn is_address(text: &str) -> bool {
    let is_start = text.contains("://") || text.starts_with("www.") || text.contains('@');
    is_start && !text.contains(char::is_whitespace)
}

/// Text as HTML that shows all of its spaces.
fn shown(text: &str, keeps_space: bool) -> String {
    let html = escape(text);
    if keeps_space {
        return html;
    }
    let mut out = String::with_capacity(html.len());
    let mut after_space = false;
    for c in html.chars() {
        if c == ' ' && after_space {
            out.push_str("&nbsp;");
        } else {
            out.push(c);
        }
        after_space = c == ' ';
    }
    out
}

/// Writes text at its place, with the tags in between.
struct Writer<'a> {
    template: &'a Template,
    html: String,
    open: Vec<usize>,
}

impl Writer<'_> {
    fn write(&mut self, place: Place, html: &str) {
        if !html.is_empty() {
            self.go_to(place);
            self.html.push_str(html);
        }
    }

    fn go_to(&mut self, place: Place) {
        let elements = &self.template.elements;
        let mut path: Vec<usize> = places(elements, place).collect();
        path.reverse();
        let shared = self.open.iter().zip(&path).take_while(|(a, b)| a == b);
        let shared = shared.count();
        for closed in self.open.drain(shared..).rev() {
            self.html.push_str(&format!("</{}>", elements[closed].name));
        }
        for opened in &path[shared..] {
            self.html.push_str(&elements[*opened].open);
        }
        self.open = path;
    }
}

impl Line {
    /// The words of a line of the reply with their places.
    fn fill(&self, reply: &str) -> Option<Vec<(Place, String)>> {
        let sign = self.marker.trim_end();
        let mut text = reply.strip_prefix(sign)?;
        if !sign.is_empty() {
            text = text.strip_prefix(char::is_whitespace)?.trim_start();
        }
        if self.address.as_ref().is_some_and(|address| address != text) {
            return None;
        }
        let found = numbered_tags(text);
        if found.len() != 2 * self.tags.len() {
            return None;
        }
        let mut left: Vec<&Tagged> = self.tags.iter().collect();
        let mut words = Words::default();
        let mut at = 0;
        for pair in found.chunks_exact(2) {
            let (open, close) = (&pair[0], &pair[1]);
            if open.is_end || !close.is_end || open.number != close.number {
                return None;
            }
            let tag = left.iter().position(|tag| tag.number == open.number)?;
            let tag = left.swap_remove(tag);
            let inside = &text[open.range.end..close.range.start];
            if !tag.fits(inside.trim()) {
                return None;
            }
            words.push(self.base, &text[at..open.range.start]);
            // A space that got into the tag belongs in front of it or after it.
            if inside.starts_with(char::is_whitespace) {
                words.space(self.base);
            }
            words.push(tag.place, inside.trim());
            at = close.range.end;
            if inside.ends_with(char::is_whitespace)
                && !text[at..].starts_with(char::is_whitespace)
                && at < text.len()
            {
                words.space(self.base);
            }
        }
        words.push(self.base, &text[at..]);
        let is_moved = self.untagged >= MANY_LETTERS && words.letters(self.base) == 0;
        (!words.0.is_empty() && !is_moved).then_some(words.0)
    }
}

/// So many letters don't disappear in a translation. If none is left outside
/// of the tags, they are inside.
const MANY_LETTERS: usize = 10;

impl Tagged {
    /// Whether these can be the words for this tag.
    fn fits(&self, words: &str) -> bool {
        if self.is_link && is_address(&self.words) {
            return words == self.words;
        }
        let (before, after) = (weight(&self.words), weight(words));
        has_words(words) && after <= 4 * before + 20 && before <= 6 * after + 20
    }
}

/// Parts of a line and where they belong.
#[derive(Default)]
struct Words(Vec<(Place, String)>);

impl Words {
    fn push(&mut self, place: Place, text: &str) {
        if !text.is_empty() {
            self.0.push((place, text.to_string()));
        }
    }

    /// A space, unless there is one or the line only begins.
    fn space(&mut self, place: Place) {
        let last = self.0.last();
        if last.is_some_and(|(_, text)| !text.ends_with(char::is_whitespace)) {
            self.push(place, " ");
        }
    }

    fn letters(&self, place: Place) -> usize {
        let there = self.0.iter().filter(|(at, _)| *at == place);
        there.map(|(_, text)| letters(text)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Copied in Chrome from editable pages with the markup of the usual
    /// editors, with the plain text that came with it.
    macro_rules! copies {
        ($($name:literal => $tagged:literal,)*) => {
            [$((
                $name,
                include_str!(concat!("../../tests/fixtures/markup/", $name, ".html")),
                include_str!(concat!("../../tests/fixtures/markup/", $name, ".txt")),
                $tagged,
            )),*]
        };
    }

    const COPIES: [(&str, &str, &str, &str); 15] = copies! {
        "simple" => "First <1>paragraph</1> here.\n\nItem one\nItem <2>two</2>\nEnd.",
        "gmail" => "Hallo Anna,\n\nvielen Dank für <1>deine schnelle Antwort</1>. Das \
            <2>Dokument</2> habe ich angesehen, und es gibt nur zwei Punkte:\nDer Termin am \
            <3>14. März</3> passt mir leider nicht.\nDie Zahlen auf Seite 3 sind noch von \
            <4>letztem</4> Jahr.\nKannst du mir bis <5>Freitag, 12 Uhr</5> Bescheid geben?\n\n\
            Viele Grüße\nBen",
        "colors" => "Bitte beachten: <1>Das Büro ist am Montag geschlossen.</1> \
            <2>Rückfragen</2> an mich.",
        "outlook" => "Sehr geehrte Frau Weber,\n\ndie Rechnung <1>Nr. 2024-118</1> ist seit \
            dem 3. Mai offen. Bitte überweisen Sie den Betrag von <2>1.250,00 €</2> auf \
            <3>unser Konto</3>.",
        "slack" => "Kurzes Update zum <1>Release 2.4</1>:\n\nMigration testen\n\
            <2>deploy.sh</2> anpassen\nFragen gern <3>hier</3> im Thread.",
        "prosemirror" => "Ziele für das Quartal\nWir wollen die <1>Ladezeit halbieren</1> und \
            den <2>Plan</2> einhalten.\n\nMessen\n\nOptimieren\n\nBilder \
            <3>verkleinern</3>\n\nErst messen, dann optimieren.",
        "docs_line" => "Bitte <1>heute</1> antworten.",
        "nested" => "Siehe <1>Kapitel</1> <2>3</2>, <3>sehr</3> <4>wichtig</4>.",
        "part" => "<1>ute</1> den <2>Beri</2>",
        "spaces" => "Preis:   <1>10 €</1> <2>netto</2> , zahlbar.",
        "ends_with_space" => "Guten <1>Morgen</1> <2>liebe</2> ",
        "emoji" => "Danke <1>sehr 😀</1> bis morgen",
        "code" => "Beispiel:\n\nlet a = 1;\n  let b = 2;\n\nfertig",
        "lines" => "Erste Zeile\nZweite <1>Zeile</1> hier\n\nLetzte Zeile",
        "article" => "Titel der Seite\nEin <1>kurzer</1> Absatz<2>1</2> mit H<3>2</3>O.",
    };

    /// The words of an HTML text line by line, each part with the blocks
    /// around it and its look.
    fn shape(html: &str) -> Vec<Vec<(String, Vec<&'static str>, String)>> {
        let mut reader = Reader::default();
        reader.read(html).expect("readable HTML");
        let template = Template {
            elements: reader.elements,
            items: Vec::new(),
            separators: Vec::new(),
            tagged: String::new(),
            tags: 0,
        };
        let shape_of = |pieces: Vec<(Place, String)>| {
            let mut parts: Vec<(String, Vec<&'static str>, String)> = Vec::new();
            for (place, text) in pieces {
                let look = template.look(place).expect("readable colors");
                let look = format!(
                    "{:?} {} {} {} {} {} {:?} {} {:?} {:?}",
                    look.link,
                    look.bold,
                    look.italic,
                    look.underline,
                    look.strike,
                    look.code,
                    look.raised,
                    look.small,
                    look.color,
                    look.background,
                );
                let names = around(&template.elements, place).map(|element| element.name);
                let blocks = names.filter(|name| clean::kind(name) == Some(Kind::Block));
                let blocks: Vec<_> = blocks.collect();
                match parts.last_mut() {
                    Some(last) if last.2 == look || !has_words(&text) => last.0.push_str(&text),
                    _ => parts.push((text, blocks, look)),
                }
            }
            for part in &mut parts {
                part.0 = part.0.split_whitespace().collect::<Vec<_>>().join(" ");
            }
            parts
        };
        let lines = reader.items.into_iter().filter_map(|item| match item {
            Raw::Line(pieces) => Some(shape_of(pieces)),
            Raw::Fixed(..) => None,
        });
        lines.collect()
    }

    fn squeezed(text: &str) -> String {
        text.split_whitespace().collect()
    }

    fn text_of(html: &str) -> String {
        let parts = shape(html).into_iter().flatten();
        squeezed(&parts.map(|(text, ..)| text).collect::<String>())
    }

    /// Only what is on the short list, whatever was copied.
    fn assert_clean(html: &str) {
        const ATTRIBUTES: &[&str] = &[
            "class",
            "data-list",
            "dir",
            "href",
            "start",
            "style",
            "type",
            "value",
        ];
        const PROPERTIES: &[&str] = &[
            "background-color",
            "color",
            "font-family",
            "font-size",
            "font-style",
            "font-weight",
            "line-height",
            "list-style-type",
            "margin",
            "margin-bottom",
            "margin-left",
            "margin-right",
            "margin-top",
            "text-align",
            "text-decoration",
            "vertical-align",
            "white-space",
        ];
        let mut open = Vec::new();
        for part in html.split('<').skip(1) {
            if let Some(end) = part.strip_prefix('/') {
                let name = end.split_once('>').map(|(name, _)| name);
                assert_eq!(open.pop(), name, "{html}");
                continue;
            }
            let name_len = part.find([' ', '>']).expect("a tag that ends");
            let (name, rest) = part.split_at(name_len);
            assert!(name == "br" || clean::is_known(name), "{name} in {html}");
            if name != "br" {
                open.push(name);
            }
            let (attributes, _) = attributes(rest).expect("a tag that ends");
            for (attribute, value) in attributes {
                assert!(ATTRIBUTES.contains(&attribute), "{attribute} in {html}");
                let value = decode(value).expect("known entities");
                match attribute {
                    "href" => {
                        let known = ["http:", "https:", "mailto:", "tel:"];
                        let lower = value.to_ascii_lowercase();
                        assert!(
                            known.iter().any(|start| lower.starts_with(start)),
                            "{value}"
                        );
                    }
                    "style" => {
                        for declaration in value.split_terminator(';') {
                            let (property, value) = declaration.split_once(':').unwrap();
                            assert!(PROPERTIES.contains(&property.trim()), "{property}");
                            assert!(!value.contains(['\\', '@', '/', '{']), "{value}");
                            let function = value.split_once('(').map(|(name, _)| name.trim());
                            let colors = ["rgb", "rgba", "hsl", "hsla"];
                            assert!(
                                function.is_none_or(|name| colors.contains(&name)),
                                "{value}"
                            );
                        }
                    }
                    "class" => assert!(
                        value.starts_with("ql-indent-") || value == "Apple-interchange-newline"
                    ),
                    _ => {}
                }
            }
        }
        assert!(open.is_empty(), "{html}");
    }

    /// The template of a text that has formatting.
    fn template(html: &str, plain: &str) -> Template {
        parse(html, plain).expect("a template")
    }

    /// The HTML for a reply, which must fit.
    fn merged(html: &str, plain: &str, reply: &str) -> String {
        let (html, text) = template(html, plain)
            .merge(reply)
            .expect("a reply that fits");
        assert_clean(&html);
        assert_eq!(text_of(&html), squeezed(&text));
        html
    }

    #[test]
    fn real_copies_get_tags_only_where_a_part_of_a_line_differs() {
        for (name, html, plain, tagged) in COPIES {
            assert_eq!(template(html, plain).tagged(), tagged, "{name}");
        }
    }

    #[test]
    fn a_copy_keeps_its_blocks_links_and_looks() {
        for (name, html, plain, tagged) in COPIES {
            let (merged, text) = template(html, plain).merge(tagged).expect(name);
            assert_eq!(shape(&merged), shape(html), "{name}");
            assert_eq!(text.trim(), plain.trim(), "{name}");
            assert_eq!(text_of(&merged), squeezed(plain), "{name}");
            assert_clean(&merged);
        }
    }

    #[test]
    fn a_translation_gets_the_formatting_of_its_source() {
        let (_, html, plain, _) = COPIES[0];
        let reply = "Hier ist der erste <1>Absatz</1>.\nPunkt eins\nPunkt <2>zwei</2>\nEnde.";
        let (html, text) = template(html, plain).merge(reply).unwrap();
        assert_eq!(
            text,
            "Hier ist der erste Absatz.\n\nPunkt eins\nPunkt zwei\nEnde."
        );
        let without_styles: String = html
            .split(" style=\"")
            .enumerate()
            .map(|(i, part)| match i {
                0 => part,
                _ => part.split_once('"').unwrap().1,
            })
            .collect();
        assert_eq!(
            without_styles,
            "<p>Hier ist der erste <i>Absatz</i>.</p><ul><li>Punkt eins</li>\
             <li>Punkt <b>zwei</b></li></ul><p>Ende.</p>"
        );
    }

    #[test]
    fn text_without_formatting_has_no_template() {
        for (html, plain) in [
            ("", ""),
            ("Hallo", "Hallo"),
            (
                "<div>Hallo</div><div><br></div><div>Ben</div>",
                "Hallo\n\nBen",
            ),
            ("<p>eins</p><p>zwei</p>", "eins\n\nzwei"),
            // Fonts, sizes and the usual colors aren't worth a tag.
            (
                "<p style='color:#222;font-family:Arial'>Der <span style='font-size:15px;\
                 color:rgb(0,0,0);background:white;font-family:Calibri'>Preis</span> gilt</p>",
                "Der Preis gilt",
            ),
            // Google Docs puts everything into a <b> that isn't bold.
            (
                "<b style='font-weight:normal' id='docs-internal-guid-1'><p>eins</p></b>",
                "eins",
            ),
            // Only punctuation is bold.
            ("<p>eins<b>,</b> zwei</p>", "eins, zwei"),
        ] {
            assert!(parse(html, plain).is_none(), "{html}");
        }
    }

    #[test]
    fn what_applies_to_whole_lines_needs_no_tag() {
        for (html, plain) in [
            ("<b>Alles fett</b>", "Alles fett"),
            ("<h1>Titel</h1><p>Text</p>", "Titel\n\nText"),
            ("<ul><li>eins</li><li>zwei</li></ul>", "eins\nzwei"),
            (
                "<p><a href='https://a.example/'>Mehr dazu</a></p>",
                "Mehr dazu",
            ),
            ("<div><b>Wichtig</b></div><div>Mehr</div>", "Wichtig\nMehr"),
            ("<blockquote>Zitat</blockquote>", "Zitat"),
            ("<b>eins</b> <strong>zwei</strong>", "eins zwei"),
        ] {
            let template = template(html, plain);
            assert_eq!(template.tagged(), plain);
            assert!(!template.has_tags());
            let (merged, text) = template.merge(plain).unwrap();
            assert_eq!(shape(&merged), shape(html));
            assert_eq!(text, plain);
        }
    }

    #[test]
    fn the_most_common_format_of_a_line_has_no_tag() {
        let line = |html, plain| template(html, plain).tagged().to_string();
        assert_eq!(
            line(
                "<b>Das ist wichtig</b> <i>heute</i>",
                "Das ist wichtig heute"
            ),
            "Das ist wichtig <1>heute</1>"
        );
        // A link always has one.
        assert_eq!(
            line(
                "<a href='https://a.example/'>Eine lange Seite</a>, <b>neu</b>",
                "Eine lange Seite, neu"
            ),
            "<1>Eine lange Seite</1>, neu"
        );
        assert_eq!(
            line(
                "<a href='https://a.example/'>Eins</a> <a href='https://b.example/'>Zwei</a>",
                "Eins Zwei"
            ),
            "<1>Eins</1> <2>Zwei</2>"
        );
    }

    #[test]
    fn tags_may_change_places_within_their_line() {
        assert_eq!(
            merged(
                "<p>I <b>really</b> like <a href='https://a.example/?a=1&amp;b'>it</a>.</p>",
                "I really like it.",
                "<2>Es</2> gefällt mir <1>wirklich</1>."
            ),
            "<p><a href=\"https://a.example/?a=1&amp;b\">Es</a> gefällt mir <b>wirklich</b>.</p>"
        );
    }

    const TWO_LINES: (&str, &str) = (
        "<div>Bitte antworte mir <b>heute</b> und <i>schnell</i>.</div><div><br></div>\
         <div>Die <u>Zahlen</u> fehlen.</div>",
        "Bitte antworte mir heute und schnell.\n\nDie Zahlen fehlen.",
    );

    #[test]
    fn a_reply_with_other_tags_is_plain_text() {
        let template = template(TWO_LINES.0, TWO_LINES.1);
        let fitting =
            "Please answer <1>today</1> and <2>quickly</2>.\nThe <3>numbers</3> are missing.";
        assert!(template.merge(fitting).is_some());
        for (case, reply) in [
            ("lost", "Please answer today and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("all lost", "Please answer today and quickly.\nThe numbers are missing."),
            ("doubled", "Please <1>answer</1> <1>today</1> and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("nested", "Please answer <1>today and <2>quickly</2></1>.\nThe <3>numbers</3> are missing."),
            ("crossed", "Please answer <1>today and <2>quick</1>ly</2>.\nThe <3>numbers</3> are missing."),
            ("in another line", "Please answer <1>today</1> and quickly.\nThe <3>numbers</3> are <2>missing</2>."),
            ("exchanged between lines", "Please answer <1>today</1> and <3>quickly</3>.\nThe <2>numbers</2> are missing."),
            ("not closed", "Please answer <1>today and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("not opened", "Please answer today</1> and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("closed first", "Please answer </1>today<1> and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("empty", "Please answer today<1></1> and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("only a space", "Please answer today<1> </1>and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("one too many", "Please <4>answer</4> <1>today</1> and <2>quickly</2>.\nThe <3>numbers</3> are missing."),
            ("around a whole line", "<1>Please answer today and</1> <2>quickly</2>.\nThe <3>numbers</3> are missing."),
        ] {
            assert!(template.merge(reply).is_none(), "{case}");
            assert_eq!(
                template.plain(reply),
                "Please answer today and quickly.\n\nThe numbers are missing.",
                "{case}"
            );
        }
    }

    #[test]
    fn a_reply_with_other_lines_is_plain_text() {
        let template = template(TWO_LINES.0, TWO_LINES.1);
        for (reply, plain) in [
            (
                "Answer <1>today</1> and <2>quickly</2>. The <3>numbers</3> are missing.",
                "Answer today and quickly. The numbers are missing.",
            ),
            (
                "Answer\n<1>today</1> and\n\n<2>quickly</2>.\nThe <3>numbers</3> are missing.",
                "Answer\ntoday and\n\nquickly.\nThe numbers are missing.",
            ),
            ("", ""),
        ] {
            assert!(template.merge(reply).is_none());
            assert_eq!(template.plain(reply), plain);
        }
    }

    #[test]
    fn a_reply_to_text_without_tags_stays_as_it_is() {
        let template = template("<ul><li>eins</li><li>zwei</li></ul>", "eins\nzwei");
        assert!(template.merge("one, two").is_none());
        assert_eq!(template.plain("Use <1>\n\nx"), "Use <1>\n\nx");
    }

    #[test]
    fn lines_get_back_what_stood_between_them() {
        let template = template(
            "<p>Eins <b>fett</b></p><ul><li>zwei</li></ul><p>drei</p>",
            "  Eins fett\r\n\r\n\tzwei\r\ndrei\r\n",
        );
        let reply = "One <1>bold</1>\n\n\n\ntwo\n\nthree";
        assert_eq!(
            template.merge(reply).unwrap().1,
            "One bold\r\n\r\n\ttwo\r\nthree"
        );
        assert_eq!(
            template.plain(&reply.replace("</1>", "")),
            "One bold\r\n\r\n\ttwo\r\nthree"
        );
    }

    #[test]
    fn a_space_inside_of_a_tag_goes_outside() {
        let html = "<p>Bitte <b>heute</b> antworten</p>";
        for reply in [
            "Please answer <1>today</1> or not",
            "Please answer<1> today </1>or not",
            "Please answer <1> today </1> or not",
            "Please answer < 1 >today< / 1 > or not",
        ] {
            assert_eq!(
                merged(html, "Bitte heute antworten", reply).replace("&nbsp;", ""),
                "<p>Please answer <b>today</b> or not</p>"
            );
        }
        assert_eq!(
            merged(html, "Bitte heute antworten", "<1> Today </1>please"),
            "<p><b>Today</b> please</p>"
        );
        assert_eq!(
            merged(html, "Bitte heute antworten", "Please answer <1>today </1>"),
            "<p>Please answer <b>today</b></p>"
        );
    }

    #[test]
    fn a_space_within_one_link_stays_in_it() {
        let (_, html, plain, _) = COPIES[7];
        let reply = "See <1>chapter</1> <2>3</2>, <3>very</3> <4>important</4>.";
        let html = merged(html, plain, reply);
        assert!(html.contains("<b>chapter</b> 3</a>"), "{html}");
        assert!(html.contains("<i>very</i> important</b>"), "{html}");
    }

    #[test]
    fn text_of_the_reply_is_never_markup() {
        assert_eq!(
            merged(
                "<p>Bitte <b>heute</b> &lt;b&gt;</p>",
                "Bitte heute <b>",
                "A & B <script>x</script> <1>\"now\" <i></1>  &amp;"
            ),
            "<p>A &amp; B &lt;script&gt;x&lt;/script&gt; <b>\"now\" &lt;i&gt;</b> &nbsp;&amp;amp;</p>"
        );
    }

    #[test]
    fn a_visible_address_stays_what_its_link_says() {
        let html = "<p>Siehe <a href='https://a.example/'>https://a.example</a> dazu</p>";
        let whole = "<p><a href='mailto:a@b.example'>a@b.example</a></p>";
        let plain = "Siehe https://a.example dazu";
        assert!(template(html, plain)
            .merge("See <1>https://a.example</1>")
            .is_some());
        for reply in ["See <1>https://b.example</1>", "See <1>the page</1>"] {
            assert!(template(html, plain).merge(reply).is_none());
        }
        assert!(template(whole, "a@b.example")
            .merge("a@b.example")
            .is_some());
        assert!(template(whole, "a@b.example")
            .merge("c@d.example")
            .is_none());
    }

    #[test]
    fn a_tag_does_not_grow_over_its_neighbors() {
        let html = "<p>Bitte sag mir bis <b>zwölf</b> Uhr, ob du morgen kommen kannst.</p>";
        let template = template(
            html,
            "Bitte sag mir bis zwölf Uhr, ob du morgen kommen kannst.",
        );
        for reply in [
            "<1>Please tell me by twelve o'clock whether you can come tomorrow.</1>",
            "Please <1>tell me by twelve o'clock whether you can come</1> tomorrow.",
        ] {
            assert!(template.merge(reply).is_none());
        }
        // One Chinese character says as much as a few letters.
        assert!(template
            .merge("请在<1>十二</1>点前告诉我你明天能不能来。")
            .is_some());
    }

    #[test]
    fn a_bullet_in_the_plain_text_is_not_doubled() {
        // As Notion and Word do it.
        let html = "<ul><li>Bitte <b>heute</b></li></ul><ol><li>eins</li></ol>";
        let template = template(html, "- Bitte heute\n1. eins");
        assert_eq!(template.tagged(), "- Bitte <1>heute</1>\n1. eins");
        let (merged, text) = template.merge("- Please <1>today</1>\n1. one").unwrap();
        assert_eq!(
            merged,
            "<ul><li>Please <b>today</b></li></ul><ol><li>one</li></ol>"
        );
        assert_eq!(text, "- Please today\n1. one");
        // Without its bullet the line isn't what was sent.
        assert!(template.merge("Please <1>today</1>\n1. one").is_none());
        assert_eq!(
            template.plain("* Please <1>today</1>\n1. one"),
            "* Please today\n1. one"
        );
    }

    #[test]
    fn white_space_that_shows_is_kept() {
        assert_eq!(
            merged(
                "<pre>fn a() {\n    let <b>b</b>();\n\n}</pre>",
                "fn a() {\n    let b();\n\n}",
                "fn a() {\nlet <1>b</1>();\n}"
            ),
            "<pre>fn a() {\n    let <b>b</b>();\n\n}</pre>"
        );
        assert_eq!(
            merged(
                "<p>\u{a0}\u{a0}Zwei <b>Wörter</b></p><p>&nbsp;</p><p> und </p>",
                "\u{a0}\u{a0}Zwei Wörter\n\n\u{a0}\n\nund",
                "Two <1>words</1>\nand"
            ),
            "<p>&nbsp;&nbsp;Two <b>words</b></p><p>&nbsp;</p><p>and </p>"
        );
    }

    #[test]
    fn copies_of_other_programs_are_understood() {
        // Written after the markup these programs are known for.
        let windows = "<html>\r\n<body>\r\n<!--StartFragment--><p>Bitte <b>heute</b></p>\
                       <!--EndFragment-->\r\n</body>\r\n</html>";
        assert_eq!(
            merged(windows, "Bitte heute", "Please <1>today</1>"),
            "<p>Please <b>today</b></p>"
        );
        let docs = "<meta charset='utf-8'><b style=\"font-weight:normal;\" \
                    id=\"docs-internal-guid-1\"><p dir=\"ltr\" style=\"line-height:1.38;\
                    margin-top:0pt;\"><span style=\"font-size:11pt;font-weight:400;\">Bitte \
                    </span><span style=\"font-size:11pt;font-weight:700;\">heute</span></p>\
                    <br /></b>";
        assert_eq!(
            merged(docs, "Bitte heute\n", "Please <1>today</1>"),
            "<b style=\"font-weight: normal;\"><p dir=\"auto\" style=\"line-height: 1.38; \
             margin-top: 0pt;\"><span style=\"font-size: 11pt; font-weight: 400;\">Please </span>\
             <span style=\"font-size: 11pt; font-weight: 700;\">today</span></p><br></b>"
        );
        let notion = "<meta charset='utf-8'><p>Bitte <strong>heute</strong></p>\n<!-- notionvc: \
                      1-2 -->";
        assert_eq!(
            merged(notion, "Bitte heute", "Please <1>today</1>"),
            "<p>Please <strong>today</strong></p>"
        );
        let safari = "<span style=\"-webkit-text-size-adjust: auto;\">Bitte<span \
                      class=\"Apple-converted-space\">&nbsp;</span></span><b>heute</b><br \
                      class=\"Apple-interchange-newline\">";
        assert_eq!(
            merged(safari, "Bitte heute", "Please <1>today</1>"),
            "Please <b>today</b><br class=\"Apple-interchange-newline\">"
        );
        let firefox = "<p>Bitte\n  <b>heute</b> noch</p>\n\n<ul>\n  <li>eins</li>\n</ul>";
        assert_eq!(
            merged(
                firefox,
                "Bitte heute noch\n\n    eins",
                "Please <1>today</1>\none"
            ),
            "<p>Please <b>today</b></p><ul><li>one</li></ul>"
        );
        let quill = "<ol><li data-list=\"bullet\" class=\"ql-indent-1 x\">Bitte \
                     <strong>heute</strong></li></ol>";
        assert_eq!(
            merged(quill, "Bitte heute", "Please <1>today</1>"),
            "<ol><li data-list=\"bullet\" class=\"ql-indent-1\">Please <strong>today</strong>\
             </li></ol>"
        );
    }

    #[test]
    fn what_is_not_understood_is_plain_text() {
        for (case, html, plain) in [
            ("unknown element", "<b>a</b> <x-y>b</x-y>", "a b"),
            ("Word", "<p><b>a</b><o:p></o:p></p>", "a"),
            (
                "Word's conditions",
                "<p><![if !a]><b>a</b><![endif]></p>",
                "a",
            ),
            ("table", "<table><tr><td><b>a</b></td></tr></table>", "a"),
            ("rule", "<b>a</b><hr>", "a"),
            ("unknown entity", "<b>a</b> &frac12;", "a ½"),
            ("not closed", "<p><b>a</p>", "a"),
            ("never closed", "<b>a", "a"),
            ("not opened", "a</b>", "a"),
            ("broken off", "<b>a</b><i", "a"),
            ("broken off comment", "<b>a</b><!-- a", "a"),
            ("tag in the text", "<b>a</b> &lt;1&gt;", "a <1>"),
            ("other words", "<b>a</b> b", "a c"),
            ("missing words", "<b>a</b>", "a b"),
            ("more words", "<b>a</b> b", "a"),
            ("other lines", "<p><b>a</b></p><p>b</p>", "a b"),
            ("more lines", "<p><b>a</b> b</p>", "a\nb"),
            ("no words", "<b> </b><br>", " \n"),
        ] {
            assert!(parse(html, plain).is_none(), "{case}");
        }
        let deep = format!("{}<b>a</b>{}", "<div>".repeat(99), "</div>".repeat(99));
        assert!(parse(&deep, "a").is_none());
        let long = "a".repeat(MAX_HTML);
        assert!(parse(&format!("<b>{long}</b>"), &long).is_none());
    }

    #[test]
    fn a_heart_is_no_tag() {
        let template = template("<p>I <b>really</b> &lt;3 you</p>", "I really <3 you");
        assert_eq!(template.tagged(), "I <1>really</1> <3 you");
        assert!(template.merge("Ich <3 dich <1>sehr</1>").is_some());
    }

    #[test]
    fn colored_code_is_plain_text() {
        let of = |words: usize, between: &str| {
            let html = format!("<b>x</b> {between} ").repeat(words);
            let plain = format!("x {between} ").repeat(words);
            parse(&html, &plain).is_some()
        };
        assert!(of(4, "a"));
        assert!(!of(5, "a"));
        assert!(of(5, "a b c d"));
        assert!(of(24, "a b c d"));
        assert!(!of(25, "a b c d"));
        // Without spaces between the words two characters count as one.
        assert!(of(5, "一二三四五六七八"));
    }

    #[test]
    fn nothing_active_is_pasted() {
        for html in [
            "<b>a</b><script>alert(1)</script>",
            "<b>a</b><style>b{color:red}</style>",
            "<b>a</b><img src='https://t.example/p.gif' width=1 height=1>",
            "<b>a</b><img src='https://t.example/p.gif' alt=''>",
            "<b>a</b><img src='https://t.example/p.gif' alt='a'>",
            "<b>a</b><iframe src='https://t.example'></iframe>",
            "<b>a</b><svg onload=alert(1)></svg>",
            "<b>a</b><link rel=stylesheet href='https://t.example'>",
            "<b>a</b><base href='https://t.example'>",
            "<b>a</b><object data=x></object>",
            "<b>a</b><input value=x>",
            "<b>a</b><button>a</button>",
            "<b>a</b><noscript>a</noscript>",
            "<b>a</b><template>a</template>",
            "<b>a</b><math></math>",
        ] {
            assert!(parse(html, "a").is_none(), "{html}");
        }
        for (html, expected) in [
            (
                "<b onclick='alert(1)' id=x title=y class=z>a</b>",
                "<b>a</b>",
            ),
            (
                "<b ONCLICK=alert(1) style='x:expression(alert(1))'>a</b>",
                "<b>a</b>",
            ),
            (
                "<b style='background:url(https://t.example/p.gif)'>a</b>",
                "<b>a</b>",
            ),
            (
                "<b style='background-image:url(//t.example)'>a</b>",
                "<b>a</b>",
            ),
            (
                "<b style='font-family:&quot;a;b&quot;;color:red'>a</b>",
                "<b style=\"color: red;\">a</b>",
            ),
            ("<b style='color:r\\65 d;behavior:url(x)'>a</b>", "<b>a</b>"),
            ("<b style='color:rgb(1,2,3,url(x))'>a</b>", "<b>a</b>"),
            (
                "<b style='font-size:99999px;margin:-900px'>a</b>",
                "<b>a</b>",
            ),
            (
                "<b style='position:sticky;top:0;z-index:9'>a</b>",
                "<b>a</b>",
            ),
            ("<b><!-- secret -->a</b>", "<b>a</b>"),
            (
                "<meta http-equiv=refresh content='0;https://t.example'><b>a</b>",
                "<b>a</b>",
            ),
            (
                "<b><img src='https://t.example/p.png' alt='😀'>a</b>",
                "<b>😀a</b>",
            ),
            (
                "<ol start='1 onclick=x'><li>a</li></ol>",
                "<ol><li>a</li></ol>",
            ),
        ] {
            let plain = if html.contains("img") { "😀a" } else { "a" };
            assert_eq!(merged(html, plain, plain), expected);
        }
    }

    #[test]
    fn only_links_that_lead_somewhere_are_kept() {
        let link = |href: &str| merged(&format!("<b>a <a href=\"{href}\">b</a></b>"), "a b", "a b");
        for href in [
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            " javascript:alert(1)",
            "java\nscript:alert(1)",
            "java&#10;script:alert(1)",
            "java&#x09;script:alert(1)",
            "&#106;avascript:alert(1)",
            "&#1;javascript:alert(1)",
            "vbscript:x",
            "data:text/html,x",
            "file:///etc/passwd",
            "blob:https://a.example/1",
            "/relative",
            "//a.example",
            "#part",
            "",
            "https://a.example/ x",
        ] {
            assert_eq!(link(href), "<b>a b</b>", "{href}");
        }
        let kept = |href: &str| {
            let html = format!("<b>a <a href=\"{href}\">b</a></b>");
            merged(&html, "a b", "a <1>b</1>")
        };
        for href in [
            "https://a.example/?a=1&amp;b=%20",
            "HTTP://a.example",
            "mailto:a@b.example?subject=x",
            "tel:+491234",
        ] {
            assert_eq!(kept(href), format!("<b>a <a href=\"{href}\">b</a></b>"));
        }
        assert_eq!(
            merged(
                "<b>a <a href='https://a.example/\"onclick=x'>b</a></b>",
                "a b",
                "a <1>b</1>"
            ),
            "<b>a <a href=\"https://a.example/&quot;onclick=x\">b</a></b>"
        );
    }

    #[test]
    fn hidden_text_ends_the_formatting() {
        for style in [
            "display:none",
            "DISPLAY : none !important",
            "visibility:hidden",
            "opacity:0",
            "opacity:0.01",
            "font-size:0",
            "font-size:1px",
            "position:absolute;left:-9999px",
            "position:fixed",
            "clip:rect(0 0 0 0)",
            "clip-path:inset(50%)",
            "width:1px;overflow:hidden",
            "max-height:0",
            "text-indent:-9999px",
            "color:transparent",
            "color:rgba(0,0,0,0)",
            "color:#0000",
            "color:#fff;background:#ffffff",
            "color:rgb(250 250 250);background-color:white",
            "color:red;background:red",
        ] {
            for html in [
                format!("<b>a</b> <span style='{style}'>b</span>"),
                format!("<b>a</b> <abbr style='{style}'><i>b</i></abbr>"),
                format!("<div style='{style}'><b>a</b> b</div>"),
            ] {
                assert!(parse(&html, "a b").is_none(), "{html}");
            }
        }
        assert!(parse("<b>a</b> <i hidden>b</i>", "a b").is_none());
        assert!(parse("<body style='display:none'><b>a</b> b</body>", "a b").is_none());
        // White next to black, on a page whose color isn't known.
        let mixed = |color| {
            let html = format!(
                "<p style='color:#111'>a <b>c</b> <span style='color:{color}'>b</span></p>"
            );
            parse(&html, "a c b").is_some()
        };
        assert!(!mixed("#fff"));
        assert!(mixed("#fff;background:#00f"));
        assert!(mixed("#888"));
        // In a dark window.
        assert!(parse("<p style='color:#fff'>a <b>b</b></p>", "a b").is_some());
        // Nothing in it that could be missed.
        assert_eq!(
            merged("<b>a</b><i style='display:none'> </i>", "a", "a"),
            "<b>a</b>"
        );
        assert!(parse(COPIES_HIDDEN.0, COPIES_HIDDEN.1).is_none());
    }

    const COPIES_HIDDEN: (&str, &str) = (
        include_str!("../../tests/fixtures/markup/hidden.html"),
        include_str!("../../tests/fixtures/markup/hidden.txt"),
    );

    #[test]
    fn debug_output_has_no_text() {
        let template = template(TWO_LINES.0, TWO_LINES.1);
        assert_eq!(format!("{template:?}"), "Template { items: 3, tags: 3 }");
    }

    /// A small generator with a fixed start, so that a failure comes back.
    struct Random(u64);

    impl Random {
        fn below(&mut self, end: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as usize % end
        }

        fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.below(from.len())]
        }
    }

    #[test]
    fn no_input_breaks_it() {
        const PIECES: &[&str] = &[
            "<",
            ">",
            "</",
            "/>",
            "=",
            "\"",
            "'",
            "&",
            ";",
            "&amp;",
            "&#",
            "&#x41;",
            "&#55296;",
            "&#99999999999;",
            "<b>",
            "</b>",
            "<p>",
            "</p>",
            "<li>",
            "</li>",
            "<br>",
            "<!--",
            "-->",
            "<a href=\"https://a.example\">",
            "</a>",
            "<pre>",
            "</pre>",
            "<span style=\"color:",
            "font-size:",
            "9e9px",
            "-1px",
            "#ff",
            "rgb(",
            ")",
            "\">",
            "</span>",
            "<1>",
            "eins <b>zwei</b>",
            "<p>eins <i>a &lt; b</i></p>",
            "<li><a href=\"https://a.example\">zwei</a></li>",
            "<pre>eins\n  <b>zwei</b> drei</pre>",
            "<div>• <u style=\"color:#f00;font-size:9px\">ß</u> 日本</div>",
            " drei <span style=\"font-weight:700\">\u{a0}vier </span><br>",
            "</1>",
            "<2>",
            "</2>",
            "< 1",
            "\n",
            "\r\n",
            "\u{a0}",
            " ",
            "a",
            "ß",
            "日本",
            "😀",
            "\u{202e}",
            "<img alt=😀>",
            "• ",
            "1. ",
            "\u{301}",
            "<!doctype html>",
            "<ü>",
            "<b",
        ];
        let mut random = Random(0x5eed);
        let mut found = 0;
        for _ in 0..10_000 {
            let mut text = |len| {
                let len = random.below(len);
                (0..len).map(|_| random.pick(PIECES)).collect::<String>()
            };
            let (html, plain, reply) = (text(8), text(8), text(12));
            let shown = html
                .split('<')
                .map(|part| part.split_once('>').map_or(part, |p| p.1));
            let shown = shown.collect::<Vec<_>>().join(["", "\n"][random.below(2)]);
            let shown = decode(&shown).unwrap_or(shown);
            for plain in [plain, shown] {
                let Some(template) = parse(&html, &plain) else {
                    continue;
                };
                found += 1;
                for reply in [&reply, template.tagged()] {
                    let kept = template.plain(reply);
                    assert_eq!(
                        squeezed(&without_tags(&kept)),
                        squeezed(&without_tags(reply)),
                    );
                    if let Some((html, text)) = template.merge(reply) {
                        assert_clean(&html);
                        assert_eq!(text_of(&html), squeezed(&text));
                        assert_eq!(squeezed(&text), squeezed(&without_tags(reply)));
                    }
                }
            }
        }
        assert!(found > 100, "{found} templates");
    }

    /// Texts as editors make them, and replies with every kind of mistake.
    #[test]
    fn a_reply_loses_formatting_but_never_words() {
        const BLOCKS: &[(&str, &str)] = &[
            ("<p>", "</p>"),
            ("<div>", "</div>"),
            ("<h2>", "</h2>"),
            ("<ul><li>", "</li></ul>"),
            ("<blockquote><p>", "</p></blockquote>"),
        ];
        const INLINE: &[(&str, &str)] = &[
            ("", ""),
            ("", ""),
            ("<b>", "</b>"),
            ("<i style=\"color: rgb(200, 0, 0);\">", "</i>"),
            ("<a href=\"https://a.example/?x=1&amp;y=2\">", "</a>"),
            ("<span style=\"font-weight: 700;\"><u>", "</u></span>"),
        ];
        const WORDS: &[&str] = &["eins", "zwei", "Grüße", "R&D", "a < b", "日本語", "3,50 €"];
        let mut random = Random(0xbead);
        let (mut templates, mut kept, mut refused) = (0, 0, 0);
        for _ in 0..3_000 {
            let (mut html, mut plain) = (String::new(), String::new());
            for line in 0..=random.below(4) {
                let block = BLOCKS[random.below(BLOCKS.len())];
                html.push_str(block.0);
                plain.push_str(["", "\n", "\n\n"][if line == 0 { 0 } else { 1 + random.below(2) }]);
                for part in 0..=random.below(4) {
                    let inline = INLINE[random.below(INLINE.len())];
                    let word = random.pick(WORDS);
                    let space = if part > 0 { " " } else { "" };
                    html.push_str(&format!("{space}{}{}{}", inline.0, escape(word), inline.1));
                    plain.push_str(&format!("{space}{word}"));
                }
                html.push_str(block.1);
            }
            let Some(template) = parse(&html, &plain) else {
                continue;
            };
            templates += 1;
            let tagged = template.tagged().to_string();
            assert_eq!(without_tags(&tagged), plain);
            let (same, text) = template.merge(&tagged).expect("its own text");
            assert_eq!(shape(&same), shape(&html));
            assert_eq!(text, plain);

            let mut reply = tagged;
            for _ in 0..=random.below(3) {
                let tags = numbered_tags(&reply);
                let Some(tag) = tags.get(random.below(tags.len().max(1))) else {
                    break;
                };
                let tag = tag.range.clone();
                let text = reply[tag.clone()].to_string();
                let ends = reply.char_indices().map(|(at, _)| at);
                let ends: Vec<usize> = ends
                    .filter(|at| {
                        tags.iter()
                            .all(|t| *at <= t.range.start || *at >= t.range.end)
                    })
                    .collect();
                let place = ends[random.below(ends.len())];
                match random.below(4) {
                    0 => reply.replace_range(tag, ""),
                    1 => reply.insert_str(place, &text),
                    2 => reply.insert_str(place, " neu "),
                    _ => {
                        reply.insert_str(place, &text);
                        let shift = if place <= tag.start { text.len() } else { 0 };
                        reply.replace_range(tag.start + shift..tag.end + shift, "");
                    }
                }
            }
            let words = squeezed(&without_tags(&reply));
            assert_eq!(squeezed(&template.plain(&reply)), words);
            match template.merge(&reply) {
                None => refused += 1,
                Some((html, text)) => {
                    kept += 1;
                    assert_clean(&html);
                    assert_eq!(squeezed(&text), words);
                    assert_eq!(text_of(&html), words);
                }
            }
        }
        assert!(
            templates > 2_000 && kept > 500 && refused > 500,
            "{templates} {kept} {refused}"
        );
    }
}
