//! A formatted text whose words can be exchanged.
//!
//! The model gets the plain text. Only where a part of a line is formatted
//! differently from the rest, numbered tags stand around it: `Bitte <1>heute</1>
//! antworten.` What they mean stays here, and so do lists, paragraphs and
//! the formatting of whole lines. If the reply doesn't fit, the formatting is
//! given up, never the words.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use super::clean::{self, escape, Around, Format, Kind};
use super::color::Pasted;
use super::links::WordsOfLinks;
use super::{attributes, is_emoji};
use crate::scan::is_unspaced;
use crate::split::weight;

/// Above that a copy isn't looked at.
const MAX_HTML: usize = 256 * 1024;
/// More tags than that ask too much of a model.
const MAX_TAGS: usize = 24;
/// Above so many tags in lines with several of them every one must have
/// [`WORDS_PER_TAG`]: a text in which every other word has a format is code.
const FEW_TAGS: usize = 4;
const WORDS_PER_TAG: usize = 2;
/// Elements inside each other.
const MAX_DEPTH: usize = 60;
/// Parts of one line, and attributes of one element. No editor comes near.
const MAX_PARTS: usize = 200;

const HEADINGS: &[&str] = &["h1", "h2", "h3", "h4", "h5", "h6"];
/// Goes around the words of a single line from a heading. Without it Chrome
/// gives them the usual size at the start and at the end of a heading.
const LIKE_HEADING: &str = "<span style=\"font-size: inherit; font-weight: inherit;\">";

/// `Debug` shows counts, never text.
#[derive(Default)]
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
    colors: Pasted,
    /// The size of the text in pixels.
    size: f64,
    /// Which tag it is: how much follows it in the HTML.
    at: usize,
    /// It is there already where the result goes: see
    /// [`Reader::read_selection`].
    is_around: bool,
}

/// The innermost element around something.
type Place = Option<usize>;

/// Pieces of a line and where they belong.
type Parts = Vec<(Place, String)>;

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
    ends: (Parts, Parts),
    /// Where what has no tag belongs.
    base: Place,
    /// What a reader could take for an address or a number.
    words_of_links: WordsOfLinks,
    tags: Vec<Tagged>,
    /// How many letters have no tag.
    untagged: usize,
}

/// Words with a tag around them.
struct Tagged {
    number: usize,
    place: Place,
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
    let (reader, is_one_line) = Reader::read_selection(html)?;
    reader.finish(plain, is_one_line)
}

/// Whether HTML that `parse` gives up on has formatting that the user will
/// miss: a link, a list, or that only some of the words are a heading or
/// emphasized. What all of them have, the new ones usually get too, and an
/// editor emphasizes words of code. What follows an unknown element isn't
/// looked at.
pub fn says_something(html: &str) -> bool {
    // Word and the apps of macOS put their styles in front of the text.
    let html = html.find("<body").map_or(html, |at| &html[at..]);
    let (reader, is_one_line) = Reader::read_selection(html).unwrap_or_else(|| {
        let mut reader = Reader::default();
        let _ = reader.read(html);
        reader.end_line();
        (reader, false)
    });
    // Editors take it away with its text. In a plain field of a browser, whose
    // copies have all the styles, the new text goes into it.
    if reader.is_a_link() && !html.contains("-webkit-text-stroke-width") {
        return true;
    }
    let template = Template {
        elements: reader.elements,
        ..Template::default()
    };
    let (mut some, mut all) = (false, true);
    for (place, text) in reader.items.iter().flat_map(Raw::pieces) {
        if letters(text) == 0 {
            continue;
        }
        let look = template.look(*place);
        let parts = around(&template.elements, *place);
        let is_one_of = |names: &[&str]| parts.clone().any(|part| names.contains(&part.name));
        if look.link.is_some() || !is_one_line && is_one_of(&["li", "dt", "dd"]) {
            return true;
        }
        let is_emphasized = look.bold || look.italic || look.underline || look.strike;
        let is_code = look.code || is_one_of(&["pre"]);
        let says = is_one_of(HEADINGS) || is_emphasized && !is_code;
        (some, all) = (some || says, all && says);
    }
    some && !all
}

struct NumberedTag {
    range: Range<usize>,
    number: usize,
    is_end: bool,
}

/// Room for `&lt;\/123&gt;` and a few spaces.
const LONGEST_TAG: usize = 24;

/// The brackets and the slash of a tag, and what models make of them.
const OPENING: &[&str] = &["<", "＜", "&lt;"];
const CLOSING: &[&str] = &[">", "＞", "&gt;"];
const SLASHES: &[&str] = &["/", "\\/", "／"];

/// Every `<1>` and `</1>`, also with spaces in it.
fn numbered_tags(text: &str) -> Vec<NumberedTag> {
    text.match_indices(['<', '＜', '&'])
        .filter_map(|(at, _)| numbered_tag(text, at))
        .collect()
}

/// The tag that begins at `at`.
fn numbered_tag(text: &str, at: usize) -> Option<NumberedTag> {
    let name = after_any(&text[at..], OPENING)?.trim_start();
    let after_slash = after_any(name, SLASHES);
    let (number, rest) = leading_number(after_slash.unwrap_or(name).trim_start())?;
    let rest = after_any(rest.trim_start(), CLOSING)?;
    let range = at..text.len() - rest.len();
    (range.len() <= LONGEST_TAG).then_some(NumberedTag {
        range,
        number,
        is_end: after_slash.is_some(),
    })
}

/// What follows the one of `starts` that `text` begins with.
fn after_any<'a>(text: &'a str, starts: &[&str]) -> Option<&'a str> {
    starts.iter().find_map(|start| text.strip_prefix(start))
}

/// A number with at most three digits, and what follows it.
fn leading_number(text: &str) -> Option<(usize, &str)> {
    let wide = |c: char| ('０'..='９').contains(&c).then(|| u32::from(c) - 0xff10);
    let digits = text
        .chars()
        .map_while(|c| Some((c.to_digit(10).or(wide(c))?, c)));
    let digits: Vec<(u32, char)> = digits.take(4).collect();
    let number = digits
        .iter()
        .fold(0, |number, (d, _)| 10 * number + *d as usize);
    let length = digits.iter().map(|(_, c)| c.len_utf8()).sum::<usize>();
    (1..=3)
        .contains(&digits.len())
        .then(|| (number, &text[length..]))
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
    around: Around,
    /// The text since the last line break, by its place.
    line: Vec<(Place, String)>,
    /// Open elements whose text isn't shown.
    hidden: usize,
    /// The elements that are left out, by their [`Element::at`], if there is
    /// a single line.
    surroundings: Option<Vec<usize>>,
}

enum Raw {
    Line(Vec<(Place, String)>),
    Fixed(Place, String),
}

impl Raw {
    /// The words of a line.
    fn pieces(&self) -> &[(Place, String)] {
        match self {
            Self::Line(pieces) => pieces,
            Self::Fixed(..) => &[],
        }
    }
}

struct Open {
    name: String,
    /// What to go back to.
    place: Place,
    around: Around,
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
                self.text(&decode(text)?);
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
        let is_pre = name == "pre";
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
                self.text(alt);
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
                let surroundings = self.surroundings.as_ref();
                let is_around = surroundings.is_some_and(|all| all.contains(&markup.len()));
                let tag = clean::tag(&name, &decoded, self.around, is_around);
                self.open.push(Open {
                    name,
                    place: self.place,
                    around: self.around,
                    is_block,
                    is_hidden: tag.hidden,
                    items: self.items.len(),
                });
                self.around = tag.inside;
                self.hidden += usize::from(tag.hidden);
                if !tag.open.is_empty() {
                    let names = around(&self.elements, self.place).map(|element| element.name);
                    if clean::is_moved(tag.name, &names.collect::<Vec<_>>()) {
                        return None;
                    }
                    self.elements.push(Element {
                        open: tag.open,
                        name: tag.name,
                        format: tag.format,
                        parent: self.place,
                        colors: tag.inside.colors.pasted,
                        size: tag.inside.size,
                        at: markup.len(),
                        is_around,
                    });
                    self.place = Some(self.elements.len() - 1);
                    if self.surroundings.is_some() && HEADINGS.contains(&tag.name) {
                        self.elements.push(Element {
                            open: LIKE_HEADING.into(),
                            name: "span",
                            format: Format::default(),
                            parent: self.place,
                            colors: tag.inside.colors.pasted,
                            size: tag.inside.size,
                            at: markup.len(),
                            is_around: false,
                        });
                        self.place = Some(self.elements.len() - 1);
                    }
                }
            }
        }
        // The first line break in it is only there for whoever reads the HTML.
        let first = ["\r\n", "\n"].into_iter().filter(|_| is_pre);
        let after = first
            .filter_map(|line_end| after.strip_prefix(line_end))
            .next()
            .unwrap_or(after);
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
        self.around = open.around;
        Some(())
    }

    fn text(&mut self, text: &str) {
        if self.hidden > 0 {
            // If the plain text has it all the same, nothing fits any more.
            return;
        }
        if !keeps_space(&self.elements, self.place) {
            self.line.push((self.place, text.into()));
            return;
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
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        if line.iter().any(|(_, text)| has_words(text)) {
            self.items.push(Raw::Line(line));
            return;
        }
        // Between elements it is only there for whoever reads the HTML.
        for (place, text) in line {
            if has_wide_space(&text) || keeps_space(&self.elements, place) && !text.is_empty() {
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

/// The innermost place that is around two.
fn common(elements: &[Element], a: Place, b: Place) -> Place {
    let inside: Vec<usize> = places(elements, a).collect();
    places(elements, b).find(|at| inside.contains(at))
}

fn keeps_space(elements: &[Element], place: Place) -> bool {
    around(elements, place).find_map(|element| element.format.keeps_space) == Some(true)
}

/// The names of characters that editors write, TinyMCE for every umlaut: the
/// first character, and the names of those that follow it.
const NAMED: &[(u32, &str)] = &[
    (
        0xa0,
        "nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy \
         reg macr deg plusmn sup2 sup3 acute micro para middot cedil sup1 ordm \
         raquo frac14 frac12 frac34 iquest Agrave Aacute Acirc Atilde Auml Aring \
         AElig Ccedil Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH \
         Ntilde Ograve Oacute Ocirc Otilde Ouml times Oslash Ugrave Uacute Ucirc \
         Uuml Yacute THORN szlig agrave aacute acirc atilde auml aring aelig \
         ccedil egrave eacute ecirc euml igrave iacute icirc iuml eth ntilde \
         ograve oacute ocirc otilde ouml divide oslash ugrave uacute ucirc uuml \
         yacute thorn yuml",
    ),
    (0x152, "OElig oelig"),
    (0x160, "Scaron scaron"),
    (
        0x391,
        "Alpha Beta Gamma Delta Epsilon Zeta Eta Theta Iota Kappa Lambda Mu Nu Xi \
         Omicron Pi Rho _ Sigma Tau Upsilon Phi Chi Psi Omega",
    ),
    (
        0x3b1,
        "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi \
         omicron pi rho sigmaf sigma tau upsilon phi chi psi omega",
    ),
    (0x2002, "ensp emsp"),
    (0x2009, "thinsp"),
    (0x200c, "zwnj zwj lrm rlm"),
    (0x2013, "ndash mdash"),
    (0x2018, "lsquo rsquo sbquo"),
    (0x201c, "ldquo rdquo bdquo"),
    (0x2020, "dagger Dagger bull"),
    (0x2026, "hellip"),
    (0x2030, "permil"),
    (0x2032, "prime Prime"),
    (0x2039, "lsaquo rsaquo"),
    (0x20ac, "euro"),
    (0x2122, "trade"),
    (0x2190, "larr uarr rarr darr harr"),
    (0x2212, "minus"),
    (0x221e, "infin"),
    (0x2248, "asymp"),
    (0x2260, "ne"),
    (0x2264, "le ge"),
];

fn named(name: &str) -> Option<char> {
    NAMED.iter().find_map(|(first, names)| {
        let at = names.split(' ').position(|other| other == name)?;
        char::from_u32(first + at as u32)
    })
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
            _ if !name.starts_with('#') => named(name)?,
            _ => {
                let number = &name[1..];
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

/// A white space that shows wherever it stands: a no-break space, or the
/// one that begins a Chinese paragraph.
fn has_wide_space(text: &str) -> bool {
    text.contains(|c: char| c.is_whitespace() && !c.is_ascii())
}

fn has_words(text: &str) -> bool {
    text.contains(|c: char| !c.is_whitespace())
}

// ===================================================================
// Finding the lines in the plain text
// ===================================================================

/// What a part of a line looks like once it is pasted. Fonts and small
/// differences in size are left out: with one more tag for every change of
/// them nobody would be helped.
#[derive(PartialEq, Clone, Default)]
struct Look {
    link: Option<Arc<str>>,
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    raised: Option<&'static str>,
    small: bool,
    colors: Pasted,
    /// In pixels, if it is clearly not the size of the line.
    size: Option<u8>,
}

impl Look {
    fn is_plain(&self) -> bool {
        self.colors.is_neutral()
            && Self {
                colors: Pasted::default(),
                ..self.clone()
            } == Self::default()
    }

    /// Whether two parts belong to the same code, which an editor has
    /// colored.
    fn is_same_code(&self, other: &Self) -> bool {
        self.code
            && *self
                == Self {
                    colors: self.colors,
                    ..other.clone()
                }
    }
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
    /// Read the HTML of a selection, and whether it is a single line. That may
    /// be a part of its heading or list item, which is still there where the
    /// result goes. Once more inside of itself it would change the rest of it,
    /// so it is left out.
    fn read_selection(html: &str) -> Option<(Self, bool)> {
        let mut reader = Self::default();
        reader.read(html)?;
        let lines = reader.items.iter().map(Raw::pieces);
        let mut lines = lines.filter(|pieces| !pieces.is_empty());
        let (Some(line), None) = (lines.next(), lines.next()) else {
            return Some((reader, false));
        };
        // Again, since the colors inside no longer have those around them.
        let mut again = Self {
            surroundings: Some(reader.surroundings(line)),
            ..Self::default()
        };
        again.read(html)?;
        again.keep_weight();
        Some((again, true))
    }

    /// In a list item Chrome puts the words into the bold ones around them,
    /// and `b` alone would make them bolder still. A heading needs it alone.
    fn keep_weight(&mut self) {
        const BOLD: &str = " style=\"font-weight: bold;";
        let words = self.items.iter().flat_map(Raw::pieces);
        let words = words.filter(|(_, text)| has_words(text));
        let words = words.map(|(place, _)| *place);
        let shared = words.reduce(|a, b| common(&self.elements, a, b)).flatten();
        let shared = around(&self.elements, shared);
        if shared.clone().any(|e| HEADINGS.contains(&e.name)) {
            return;
        }
        let shared: Vec<_> = shared.map(|element| element.at).collect();
        for element in &mut self.elements {
            let is_bold = matches!(element.name, "b" | "strong") && shared.contains(&element.at);
            if is_bold && !element.open.contains("font-weight") {
                let open = element.open.trim_end_matches('>');
                element.open = match open.split_once(" style=\"") {
                    Some((name, style)) => format!("{name}{BOLD} {style}>"),
                    None => format!("{open}{BOLD}\">"),
                };
            }
        }
    }

    /// Whether the only line is a link as a whole.
    fn is_a_link(&self) -> bool {
        let mut elements = self.elements.iter();
        elements.any(|element| element.is_around && element.name == "a")
    }

    /// The blocks around the only line with what is around them, and the link
    /// if all words have the same one.
    fn surroundings(&self, line: &[(Place, String)]) -> Vec<usize> {
        let elements = &self.elements;
        let words = line.iter().filter(|(_, text)| has_words(text));
        let words = words.map(|(place, _)| *place);
        // Some editors write a link anew for each bold word in it.
        let link_at = |place| around(elements, place).find_map(|e| e.format.link.as_ref());
        let link = words.clone().next().and_then(link_at);
        let link = link.filter(|link| words.clone().all(|place| link_at(place) == Some(link)));
        let links = elements.iter();
        let links = links.filter(|e| link.is_some() && e.format.link.as_ref() == link);
        // With a line break the selection goes on into the next line, and a
        // browser would tear the two apart if this one had no block.
        let is_inside = self.items.len() == 1;
        let shared = words.reduce(|a, b| common(elements, a, b)).flatten();
        let outer = around(elements, shared)
            .skip_while(|element| clean::kind(element.name) != Some(Kind::Block))
            .filter(|_| is_inside);
        links.chain(outer).map(|element| element.at).collect()
    }

    fn finish(self, plain: &str, is_one_line: bool) -> Option<Template> {
        // Nobody can tell whether it is a part of the link. As text it stays in
        // it, while many editors take a link away with formatted words.
        if self.is_a_link() {
            return None;
        }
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
        let mut at = 0;
        for (i, item) in self.items.into_iter().enumerate() {
            let pieces = match item {
                Raw::Fixed(place, html) => {
                    template.items.push(Item::Fixed(place, html));
                    continue;
                }
                Raw::Line(pieces) => pieces,
            };
            is_formatted |= template.add_line(&pieces, plain, &mut at, i == last)?;
        }
        let rest = &plain[at..];
        is_formatted &= !is_one_line || template.has_tags();
        if has_words(rest) || !is_formatted || template.tags > MAX_TAGS {
            return None;
        }
        template.separators.push(rest.to_string());
        template.tagged.push_str(rest);
        (!is_crowded(&template.tagged)).then_some(template)
    }
}

/// Whether the tags stand so close that they can't be anybody's emphasis. In
/// a list every item may begin with one.
fn is_crowded(tagged: &str) -> bool {
    let (mut tags, mut words) = (0, 0);
    for line in lines_with_words(tagged) {
        let here = numbered_tags(line).len() / 2;
        if here > 1 {
            tags += here;
            words += line.split_whitespace().count()
                + line.chars().filter(|c| is_unspaced(*c)).count() / 2;
        }
    }
    tags > FEW_TAGS && words < tags * WORDS_PER_TAG
}

/// The size of a part if anybody sees that it isn't the size of the line.
fn other_size(size: f64, usual: f64) -> Option<u8> {
    let is_clear = size >= 1.25 * usual || size <= 0.8 * usual;
    is_clear.then(|| size.round() as u8)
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
        let mut line = Line {
            marker: plain[found.start..start].to_string(),
            ends: self.ends(pieces, is_first, is_last),
            base,
            words_of_links: self.words_of_links(pieces),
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
        let found = || {
            let pieces = pieces.iter().zip(found);
            pieces.filter_map(|((place, _), range)| Some((*place, range.clone()?)))
        };
        let size = self.usual_size(found())?;
        let mut runs: Vec<Run> = Vec::new();
        for (place, range) in found() {
            let look = Look {
                size: other_size(self.size(place), size),
                ..self.look(place)
            };
            let letters = range.len();
            let has_letters = plain[range.clone()].contains(char::is_alphanumeric);
            match runs.last_mut().filter(|last| last.look == look) {
                Some(last) => {
                    last.range.end = range.end;
                    last.has_letters |= has_letters;
                    if self.stands_for((place, letters), (last.place, last.letters)) {
                        (last.place, last.letters) = (place, letters);
                    }
                }
                None => runs.push(Run {
                    range,
                    place,
                    letters,
                    has_letters,
                    look,
                }),
            }
            if runs.len() > MAX_PARTS {
                return None;
            }
        }
        Some(
            self.without_code_colors(&runs)
                .map_or(runs, |run| vec![run]),
        )
    }

    /// Whether the first of two parts with the same look is the one whose
    /// place they both get. It is the longer one, but not if it only has an
    /// element more that says nothing there, like a `b` in a heading.
    fn stands_for(&self, a: (Place, usize), b: (Place, usize)) -> bool {
        let is_only_more = |inside: Place, outside: Place| {
            let mut inner = places(&self.elements, inside).take_while(|at| Some(*at) != outside);
            inside != outside
                && common(&self.elements, inside, outside) == outside
                && inner.all(|at| !self.elements[at].open.contains(' '))
        };
        is_only_more(b.0, a.0) || a.1 > b.1 && !is_only_more(a.0, b.0)
    }

    /// Code in an editor's colors gets the color of the code around it. If
    /// that isn't there, as in one line of it, gray or white will do.
    fn without_code_colors(&self, runs: &[Run]) -> Option<Run> {
        let (first, others) = runs.split_first()?;
        if others.is_empty() || !runs.iter().all(|run| run.look.is_same_code(&first.look)) {
            return None;
        }
        let around = others.iter().fold(first.place, |place, run| {
            common(&self.elements, place, run.place)
        });
        let most = runs
            .iter()
            .max_by_key(|run| (run.look.colors.is_neutral(), run.letters))?;
        let is_code = self.look(around).is_same_code(&first.look);
        let (place, look) = if is_code {
            (around, self.look(around))
        } else {
            (most.place, most.look.clone())
        };
        Some(Run {
            range: first.range.start..runs[runs.len() - 1].range.end,
            place,
            letters: runs.iter().map(|run| run.letters).sum(),
            has_letters: true,
            look,
        })
    }

    /// The size of most of the text in a line.
    fn usual_size(&self, found: impl Iterator<Item = (Place, Range<usize>)>) -> Option<f64> {
        let mut sizes: Vec<(f64, usize)> = Vec::new();
        for (place, range) in found {
            let size = self.size(place);
            match sizes.iter().position(|(known, _)| *known == size) {
                Some(at) => sizes[at].1 += range.len(),
                None if sizes.len() == MAX_PARTS => return None,
                None => sizes.push((size, range.len())),
            }
        }
        let most = sizes.iter().max_by_key(|(_, letters)| *letters);
        most.map(|(size, _)| *size)
    }

    fn size(&self, place: Place) -> f64 {
        place.map_or(Around::default().size, |at| self.elements[at].size)
    }

    fn look(&self, place: Place) -> Look {
        let mut look = Look {
            colors: place.map_or(Pasted::default(), |at| self.elements[at].colors),
            ..Look::default()
        };
        let (mut bold, mut italic) = (None, None);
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
        }
        (look.bold, look.italic) = (bold == Some(true), italic == Some(true));
        // Part of being a link.
        look.underline &= look.link.is_none();
        look
    }

    fn words_of_links(&self, parts: &[(Place, String)]) -> WordsOfLinks {
        let mut line = String::new();
        let mut links: Vec<(Range<usize>, Arc<str>)> = Vec::new();
        for (place, text) in parts {
            let start = line.len();
            line.push_str(text);
            let link = around(&self.elements, *place).find_map(|e| e.format.link.clone());
            links.extend(link.map(|link| (start..line.len(), link)));
        }
        WordsOfLinks::read(&line, &links)
    }

    /// The white space at both ends of a line that shows. A selection may also
    /// begin or end between two words.
    fn ends(&self, pieces: &[(Place, String)], is_first: bool, is_last: bool) -> (Parts, Parts) {
        let first = pieces.iter().position(|(_, text)| has_words(text));
        let last = pieces.iter().rposition(|(_, text)| has_words(text));
        let (Some(first), Some(last)) = (first, last) else {
            return Default::default();
        };
        let before = |(place, text): &(Place, String)| {
            let len = text.len() - text.trim_start().len();
            (*place, text[..len].to_string())
        };
        let after =
            |(place, text): &(Place, String)| (*place, text[text.trim_end().len()..].to_string());
        let start: Parts = pieces[..=first].iter().map(before).collect();
        let end: Parts = pieces[last..].iter().map(after).collect();
        let or_one = |shown: Parts, spaces: &Parts, is_outermost| {
            let one = spaces.iter().find(|(_, space)| !space.is_empty());
            match one.filter(|_| is_outermost && shown.is_empty()) {
                Some((place, _)) => vec![(*place, " ".to_string())],
                None => shown,
            }
        };
        (
            or_one(self.shown_spaces(&start, true), &start, is_first),
            or_one(self.shown_spaces(&end, false), &end, is_last),
        )
    }

    /// What a browser shows of the white space at one end of a line.
    fn shown_spaces(&self, spaces: &[(Place, String)], is_start: bool) -> Parts {
        let mut shown = Parts::new();
        // Whether the last one takes in those that follow, as the start of
        // the line does.
        let mut is_ordinary = is_start;
        for (place, space) in spaces {
            let keeps_space = keeps_space(&self.elements, *place);
            for c in space.chars() {
                // Wide spaces show wherever they stand.
                let is_kept = keeps_space || !c.is_ascii();
                if is_kept || !is_ordinary {
                    let c = if is_kept { c } else { ' ' };
                    match shown.last_mut().filter(|(at, _)| at == place) {
                        Some((_, text)) => text.push(c),
                        None => shown.push((*place, c.to_string())),
                    }
                }
                is_ordinary = !is_kept;
            }
        }
        // So does the end of the line.
        if !is_start && is_ordinary {
            if let Some((_, text)) = shown.last_mut() {
                text.pop();
            }
        }
        shown.retain(|(_, text)| !text.is_empty());
        for (_, text) in &mut shown {
            *text = escape(text);
        }
        shown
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
            same.reduce(|a, b| {
                let is_better = match (a.has_letters, b.has_letters) {
                    (true, true) => self.stands_for((b.place, b.letters), (a.place, a.letters)),
                    (is_a, is_b) => is_b && !is_a,
                };
                if is_better {
                    b
                } else {
                    a
                }
            })
        };
        let share = |look: &Look| -> usize {
            let same = words().filter(|run| run.look == *look);
            same.map(|run| run.range.len()).sum()
        };
        let unformatted = words().filter(|run| run.look.is_plain());
        if let Some(most) = unformatted.max_by_key(|run| share(&run.look)) {
            return longest(&most.look).map_or((None, plain), of);
        }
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
        !look.is_plain()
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
        // HTML can't hold it.
        let reply = reply.replace('\0', "");
        let mut replies = lines_with_words(&reply);
        let mut writer = Writer {
            template: self,
            html: String::new(),
            open: Vec::new(),
            begins_pre: false,
        };
        let mut lines = Vec::new();
        for item in &self.items {
            let line = match item {
                Item::Line(line) => line,
                Item::Fixed(place, html) => {
                    writer.go_to(*place);
                    writer.push(html);
                    continue;
                }
            };
            let mut parts = line.fill(replies.next()?)?;
            self.place_spaces(&mut parts);
            if !self.words_of_links(&parts).fit(&line.words_of_links) {
                return None;
            }
            let mut plain = line.marker.clone();
            for (place, space) in &line.ends.0 {
                writer.write(*place, space);
            }
            for (place, text) in &parts {
                plain.push_str(text);
                writer.write(*place, &shown(text, keeps_space(&self.elements, *place)));
            }
            for (place, space) in &line.ends.1 {
                writer.write(*place, space);
            }
            lines.push(plain);
        }
        writer.go_to(None);
        let is_all = replies.next().is_none();
        is_all.then(|| (writer.html, self.joined(&lines)))
    }

    /// Put the space between two parts into the format that goes across it,
    /// as in a link with one bold word.
    fn place_spaces(&self, parts: &mut [(Place, String)]) {
        for i in 1..parts.len().saturating_sub(1) {
            if has_words(&parts[i].1) {
                continue;
            }
            let shared = common(&self.elements, parts[i - 1].0, parts[i + 1].0);
            if self.look(shared) != Look::default() {
                parts[i].0 = shared;
            }
        }
    }

    /// Lines with what stood between them. Around them only the white space
    /// is kept that is part of the text.
    fn joined(&self, lines: &[impl AsRef<str>]) -> String {
        let mut plain = String::new();
        for (i, separator) in self.separators.iter().enumerate() {
            let is_between = i > 0 && i < lines.len();
            plain.push_str(if is_between {
                separator
            } else {
                separator.trim_matches(|c: char| c.is_ascii_whitespace())
            });
            plain.push_str(lines.get(i).map_or("", AsRef::as_ref));
        }
        plain
    }

    /// A piece of a tag that is still in the finished `text` of a reply, such
    /// as `</1`, and not in the source.
    pub fn leftover(&self, source: &str, reply: &str, text: &str) -> Option<String> {
        let read = numbered_tags(reply);
        let count = |number, is_end| {
            let same = |tag: &&NumberedTag| tag.number == number && tag.is_end == is_end;
            read.iter().filter(same).count()
        };
        let is_in_text = |piece: &str| {
            let is_digit = |c: char| c.is_ascii_digit();
            text.match_indices(piece).any(|(at, _)| {
                let after = &text[at + piece.len()..];
                !text[..at].ends_with(is_digit) && !after.starts_with(is_digit)
            })
        };
        (1..=self.tags).find_map(|number| {
            let mut pieces = Vec::new();
            for slash in SLASHES {
                pieces.extend(OPENING.iter().map(|o| format!("{o}{slash}{number}")));
                // Without a slash it may be a footnote.
                pieces.extend(["[", "{", "〈"].map(|o| format!("{o}{slash}{number}")));
                pieces.extend(CLOSING.iter().map(|c| format!("{slash}{number}{c}")));
                pieces.extend(CLOSING.iter().map(|c| format!("{number}{slash}{c}")));
            }
            // Without a slash it may be a comparison.
            if (count(number, false), count(number, true)) != (1, 1) {
                pieces.extend(OPENING.iter().map(|o| format!("{o}{number}")));
                pieces.extend(CLOSING.iter().map(|c| format!("{number}{c}")));
            }
            let mut pieces = pieces.into_iter();
            pieces.find(|piece| !source.contains(piece) && is_in_text(piece))
        })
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
        self.joined(&lines)
    }
}

fn lines_with_words(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

fn without_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        out.push(c);
        if !matches!(c, '>' | '＞' | ';') {
            continue;
        }
        // Looking back also finds a tag that only the removal of another
        // one has closed.
        let last = out.char_indices().rev().take(LONGEST_TAG);
        let mut starts = last.filter(|(_, c)| matches!(c, '<' | '＜' | '&'));
        let is_tag = |at| numbered_tag(&out, at).is_some_and(|tag| tag.range.end == out.len());
        if let Some((start, _)) = starts.find(|(at, _)| is_tag(*at)) {
            out.truncate(start);
        }
    }
    out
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
    /// Nothing is in the innermost `pre` yet.
    begins_pre: bool,
}

impl Writer<'_> {
    fn write(&mut self, place: Place, html: &str) {
        if !html.is_empty() {
            self.go_to(place);
            self.push(html);
        }
    }

    fn push(&mut self, html: &str) {
        // A browser leaves out the first line break in it.
        if self.begins_pre && html.starts_with('\n') {
            self.html.push('\n');
        }
        self.begins_pre &= html.is_empty();
        self.html.push_str(html);
    }

    fn go_to(&mut self, place: Place) {
        let elements = &self.template.elements;
        let mut path: Vec<usize> = places(elements, place)
            .filter(|at| !elements[*at].is_around)
            .collect();
        path.reverse();
        let shared = self.open.iter().zip(&path).take_while(|(a, b)| a == b);
        let shared = shared.count();
        for closed in self.open.drain(shared..).rev() {
            self.begins_pre = false;
            self.html.push_str(&format!("</{}>", elements[closed].name));
        }
        for opened in &path[shared..] {
            self.html.push_str(&elements[*opened].open);
            self.begins_pre = elements[*opened].name == "pre";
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
            let is_of_other =
                |other: &Tagged| other.words == inside.trim() && other.words != tag.words;
            if !tag.fits(inside.trim()) || self.tags.iter().any(is_of_other) {
                return None;
            }
            words.push(self.base, &text[at..open.range.start]);
            // A space that got into the tag belongs in front of it or after it.
            let start = inside.len() - inside.trim_start().len();
            words.space(self.base, &inside[..start]);
            words.push(tag.place, inside.trim());
            at = close.range.end;
            let after = &text[at..];
            if !after.is_empty() && !after.starts_with(char::is_whitespace) {
                words.space(self.base, &inside[inside.trim_end().len()..]);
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

    /// White space, unless there is some or the line only begins.
    fn space(&mut self, place: Place, space: &str) {
        let last = self.0.last();
        if last.is_some_and(|(_, text)| !text.ends_with(char::is_whitespace)) {
            self.push(place, space);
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
    use crate::markup::color::contrast;

    /// Every one of these is given up.
    #[test]
    fn what_says_something_is_missed() {
        for html in [
            "<p>Siehe <a href=\"https://x.example/\">hier</a></p><q>x</q>",
            "<p>Siehe <a href=\"https://x.example/\"><code>hier</code></a></p><q>x</q>",
            "<ul><li>Eins</li></ul><q>x</q>",
            "<ul><li>Eins</li><li>Zwei</li></ul><q>x</q>",
            "<h2>Titel</h2><p>Text</p><q>x</q>",
            "<h2 style=\"font-weight:400\">Titel</h2><p>Text</p><q>x</q>",
            "<p>Text</p><h2><b>Ti</b>tel</h2><q>x</q>",
            "Bitte <b>heute</b> <q>x</q>",
            "Bitte <span style=\"font-weight:700\">heute</span> <q>x</q>",
            "Bitte <i>heute</i> <q>x</q>",
            "Bitte <u>heute</u> <q>x</q>",
            "Bitte <s>heute</s> <q>x</q>",
            // Nothing after the last word
            "Bitte <b>heute<q>",
            // Word on Windows and on macOS, other apps there
            "<p class=MsoNormal>Bitte <b>heute</b><o:p></o:p></p>",
            "<html xmlns:o=\"urn:x\"><head><link rel=File-List href=\"x\"><style><!-- p {} --></style>\
             </head><body lang=DE><!--StartFragment--><p class=MsoNormal>Bitte <b>heute</b><o:p>\
             </o:p></p><!--EndFragment--></body></html>",
            "<html><head><title></title><style>p.p1 {margin: 0px}</style></head><body>\
             <p class=\"p1\">Bitte <b>heute</b></p></body></html>",
        ] {
            assert!(says_something(html), "{html}");
        }
        for html in [
            "",
            "Bitte heute <q>x</q>",
            "<p style=\"color:red;font-family:Arial;font-size:30px\">Bitte</p><q>x</q>",
            "<a name=\"x\">Bitte</a> <a href=\"javascript:x()\">heute</a> <q>x</q>",
            // Google Docs, and others that take it back
            "<b style=\"font-weight:normal\">Bitte</b><q>x</q>",
            "<b>, </b>Bitte <i> </i>heute <q>x</q>",
            // All words are the same, so the new ones get it where they go.
            "<h2>Ein <b>Titel</b></h2><q>x</q>",
            "<h2>Titel</h2>\n<h3>Titel</h3><q>x</q>",
            "<p><b>Bitte</b>, <i>heute</i></p><q>x</q>",
            // Colored code
            "<pre><span style=\"color:#00f\"><b>fn</b></span> <i>x</i></pre><q>x</q>",
            "<div style=\"font-family:Consolas,monospace;white-space:pre\">\
             <span style=\"color:#00f;font-weight:bold\">fn</span> <u>x</u></div><q>x</q>",
            "Der Befehl <code><b>ls</b></code> <q>x</q>",
        ] {
            assert!(!says_something(html), "{html}");
        }
    }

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
                let look = template.look(place);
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
                    look.colors,
                    template.size(place).round(),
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
        let mut open: Vec<(&str, [Option<String>; 2])> = Vec::new();
        for part in html.split('<').skip(1) {
            let (_, text) = part.split_once('>').expect("a tag that ends");
            if let Some(end) = part.strip_prefix('/') {
                let name = end.split_once('>').map(|(name, _)| name);
                assert_eq!(open.pop().map(|(name, _)| name), name, "{html}");
                assert_readable(&open, text, html);
                continue;
            }
            let name_len = part.find([' ', '>']).expect("a tag that ends");
            let (name, rest) = part.split_at(name_len);
            assert!(name == "br" || clean::is_known(name), "{name} in {html}");
            let around: Vec<&str> = open.iter().rev().map(|(name, _)| *name).collect();
            assert!(!clean::is_moved(name, &around), "{name} in {html}");
            let mut colors = [None, None];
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
                            match property.trim() {
                                "color" => colors[0] = Some(value.trim().to_string()),
                                "background-color" => colors[1] = Some(value.trim().to_string()),
                                _ => {}
                            }
                            assert!(!value.contains(['\\', '@', '/', '{']), "{value}");
                            let function = value.split_once('(').map(|(name, _)| name.trim());
                            assert!(function.is_none_or(|name| name == "rgb"), "{value}");
                        }
                    }
                    "class" => assert!(
                        value.starts_with("ql-indent-") || value == "Apple-interchange-newline"
                    ),
                    _ => {}
                }
            }
            if name != "br" {
                open.push((name, colors));
            }
            assert_readable(&open, text, html);
        }
        assert!(open.is_empty(), "{html}");
    }

    /// Black on white where nothing else is set, as the page may be.
    fn assert_readable(open: &[(&str, [Option<String>; 2])], text: &str, html: &str) {
        if !has_words(&decode(text).expect("known entities")) {
            return;
        }
        let mut color = None;
        for (name, colors) in open.iter().rev() {
            color = color.or(colors[0].as_deref());
            if *name == "a" {
                color = color.or(Some("rgb(0, 0, 238)"));
            }
        }
        let on = open
            .iter()
            .rev()
            .find_map(|(_, colors)| colors[1].as_deref());
        let contrast = contrast(color.unwrap_or("black"), on.unwrap_or("white"));
        assert!(contrast >= 2.0, "{contrast} for {text} in {html}");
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

    /// The same with one more line in the text, which isn't returned: a single
    /// line is without what is around it.
    fn merged_in_text(html: &str, plain: &str, reply: &str) -> String {
        let [plain, reply] = [plain, reply].map(|text| format!("{text}\nEnde"));
        let html = merged(&format!("{html}<p>Ende</p>"), &plain, &reply);
        html.strip_suffix("<p>Ende</p>").unwrap().to_string()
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
            let html = &format!("{html}<p>Ende</p>");
            let plain = &format!("{plain}\nEnde");
            let template = template(html, plain);
            assert_eq!(template.tagged(), plain);
            assert!(!template.has_tags());
            let (merged, text) = template.merge(plain).unwrap();
            assert_eq!(shape(&merged), shape(html));
            assert_eq!(&text, plain);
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
            merged_in_text(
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
            ("closed by another", "Please answer <1>today</2> and <2>quickly</1>.\nThe <3>numbers</3> are missing."),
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
                merged_in_text(html, "Bitte heute antworten", reply).replace("&nbsp;", ""),
                "<p>Please answer <b>today</b> or not</p>"
            );
        }
        assert_eq!(
            merged_in_text(html, "Bitte heute antworten", "<1> Today </1>please"),
            "<p><b>Today</b> please</p>"
        );
        assert_eq!(
            merged_in_text(html, "Bitte heute antworten", "Please answer <1>today </1>"),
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
            merged_in_text(
                "<p>Bitte <b>heute</b> &lt;b&gt;</p>",
                "Bitte heute <b>",
                "A & B <script>x</script> <1>\"now\" <i></1>  &amp;"
            ),
            "<p>A &amp; B &lt;script&gt;x&lt;/script&gt; <b>\"now\" &lt;i&gt;</b> &nbsp;&amp;amp;</p>"
        );
    }

    #[test]
    fn a_link_never_shows_another_address() {
        const EVIL: &str = "href='https://evil.example/'";
        for (words, fitting, others) in [
            (
                "unsere Seite",
                &["our page", "(our) \"page\", z. B. today"][..],
                &[
                    "our page 3.5",
                    "https://mybank.example",
                    "mybank.example",
                    "Login:mybank.example/login",
                    "our page (www.mybank.example)",
                    "me@mybank.example",
                    "mybank\u{200b}.example",
                    "mybank\u{200d}.example",
                    "my\u{ad}bank.example",
                    "mybank\u{200a}.\u{200a}example",
                    "mybank.\u{85}example",
                    "mybank.example\u{2013}login",
                    "mybank\u{ff0e}example",
                    "192.168.0.1",
                    "192.168.0.1:8080/login",
                    "[2001:db8::1]",
                    "@mybank",
                ][..],
            ),
            (
                "Besuche https://a.example jetzt",
                &[
                    "Visit https://a.example now",
                    "Now visit https://a.example!",
                ],
                &[
                    "Visit https://b.example now",
                    "Visit us now",
                    "Visit https://a.example/x now",
                    "Visit https://a.example or b.example",
                ],
            ),
            (
                "a.example/path",
                &["a.example/path"],
                &["b.example/path", "a.example/other", "a page"],
            ),
            (
                "a@b.example",
                &["a@b.example"],
                &["c@b.example", "a@d.example", "Mail"],
            ),
            ("Bericht.pdf", &["Bericht.pdf"], &["Report.pdf"]),
        ] {
            for (before, after) in [("", ""), ("Siehe ", " dazu")] {
                let html = format!("<p>{before}<a {EVIL}>{words}</a>{after}</p><p>x</p>");
                let template = template(&html, &format!("{before}{words}{after}\nx"));
                let reply = |words: &str| {
                    if before.is_empty() {
                        format!("{words}\nx")
                    } else {
                        format!("See <1>{words}</1>\nx")
                    }
                };
                for words in fitting {
                    assert!(template.merge(&reply(words)).is_some(), "{words}");
                }
                for words in others {
                    assert!(template.merge(&reply(words)).is_none(), "{words}");
                }
            }
        }
        // Also if only the parts of the link make up the address.
        let html = "<p>Zu <a href='https://a.example/'>a.example/<b>eins</b></a></p>";
        let page = template(html, "Zu a.example/eins");
        assert!(page.merge("To <1>a.example/</1><2>eins</2>").is_some());
        assert!(page.merge("To <1>a.example/</1><2>two</2>").is_none());
    }

    #[test]
    fn a_word_at_the_edge_of_a_link_belongs_to_it() {
        let html = "<p>Lies <a href='https://evil.example/'>unsere</a> <b>Seite</b> dazu</p>";
        let template = template(html, "Lies unsere Seite dazu");
        for reply in [
            "Read (<1>our</1>, <2>page</2>) here",
            "Read <1>our</1><2>page</2> here",
            // Not at the link
            "Read <1>our</1> <2>page</2> on mybank.example",
        ] {
            assert!(template.merge(reply).is_some(), "{reply}");
        }
        for reply in [
            "Read <1>mybank</1>.example <2>page</2>",
            "Read <1>mybank</1><2>.example</2>",
            "Read <2>mybank</2><1>.example</1>",
            "Read <2>the</2> mybank.example<1>/login</1>",
            "Read <2>the</2> https:<1>//mybank</1>",
            "Read <1>mybank</1>\u{3002}example <2>page</2>",
        ] {
            assert!(template.merge(reply).is_none(), "{reply}");
        }
    }

    #[test]
    fn a_footnote_stands_at_any_word() {
        const TO: &str = "<a href='https://a.example/'>";
        let html = format!("<p>Ein Satz<sup>{TO}<span>[</span>4<span>]</span></a></sup> hier</p>");
        let one = template(&html, "Ein Satz[4] hier");
        for reply in [
            "A phrase<1>[4]</1> here",
            "A phrase <1>[4]</1> here",
            "<1>4</1>ème",
            "A phrase.<1>[4]</1> Here",
            "A (“phrase”).<1>[4]</1> Here",
            "一句话。<1>[4]</1>这里",
            "A phrase2<1>4</1> here",
            "A phrase<1>a4</1> here",
        ] {
            assert!(one.merge(reply).is_some(), "{reply}");
        }
        for reply in [
            "A phrase<1>[5]</1> here",
            "A phrase<1>[4].</1>example here",
            "A phrase<1>[4]</1>.example here",
            "A phrase<1>.4</1> here",
            "A phrase<1>/4</1> here",
            "A mybank.example<1>[4]</1> here",
            "A 10.0.0.<1>4</1> here",
            "A phrase<1></1>[4] here",
            // An address, or something close to one
            "A mybank.<1>[com]</1> here",
            "A mybank.<1>[4]</1>/login here",
            "A mybank.<1>[4]</1>com here",
            "A mybank<1>.[4]</1> here",
            "A mybank.<1>4</1> here",
            "A mybank/<1>[4]</1> here",
            "A mybank.example.<1>[4]</1> here",
            "A 10.0.0.<1>[4]</1> here",
            "A mybank.<1>［4］</1> here",
            "A mybank．<1>［com］</1> here",
            "A mybank.<1>[5]</1> here",
        ] {
            assert!(one.merge(reply).is_none(), "{reply}");
        }
        let html = format!("<p>Der Bericht{TO}/2024</a> hier</p>");
        let path = template(&html, "Der Bericht/2024 hier");
        assert!(path.merge("The mybank<1>/2024</1> here").is_none());
        // From after a mark to another one, or to none
        let html = format!("<p>„Ein Satz“,{TO}[4]</a> hier</p>");
        let mark = template(&html, "„Ein Satz“,[4] hier");
        assert!(mark.merge("“A phrase”,<1>[4]</1> here").is_some());
        assert!(mark.merge("A phrase<1>[4]</1> here").is_some());
        assert!(mark.merge("A mybank.example,<1>[4]</1> here").is_none());
        // Each keeps its own.
        let html = format!("<p>Wort{TO}[4]</a><a href='https://b.example/'>[5]</a> hier</p>");
        let two = template(&html, "Wort[4][5] hier");
        assert!(two.merge("Word<1>[4]</1><2>[5]</2> here").is_some());
        assert!(two.merge("Word <1>[4]</1><2>[5]</2> here").is_some());
        assert!(two.merge("Word.<1>[4]</1><2>[5]</2> Here").is_some());
        assert!(two.merge("Word<1>[5]</1><2>[4]</2> here").is_none());
    }

    #[test]
    fn an_unchanged_number_or_name_stays_in_its_link() {
        const TO: &str = "<a href='https://a.example/'>";
        for (words, fitting, others) in [
            (
                "Bericht 2024 (Q3)",
                &[
                    "report 2024 (Q3)",
                    "Q3 report, 2024",
                    "查看2024年Q3报告",
                    "report",
                ][..],
                &["report 20.24 (Q3)", "report 2024/Q3"][..],
            ),
            (
                "查看2024年报告",
                &["2024 report", "2024年のレポート", "2024년 보고서"],
                &["2024.5 report"],
            ),
            ("@anna", &["@anna"], &["@bernd", "anna"]),
            ("+49 30 1234", &["+49 30 1234"], &["0049 30 1234"]),
            (
                "5-Sterne-Hotel in den USA",
                &["5-star hotel in the U.S.", "3 days, Q&A at the 21st"],
                &["5.star hotel", "U.S.example hotel", "5-star hotel/login"],
            ),
            // Languages write numbers in different ways.
            (
                "1,234 for $40 at 13:24",
                &["1.234 für 40 $ um 13.24", "1,234 for $40 at 13:24"],
                &[
                    "1.2.3.4 für 40 $ um 13.24",
                    "12.34 für 40 $ um 13.24",
                    "1234 für 40 $ um 13.24",
                    "1.234.40 um 13.24",
                ],
            ),
            (
                "save 50%",
                &["spare 50 %", "spar 50%", "%"],
                &["spare 50/%", "50%.example"],
            ),
            ("1,2,3,4", &["1,2,3,4"], &["1.2.3.4", "1,2,3.4"]),
            ("10,0,0,1", &["10,0,0,1"], &["10.0.0.1"]),
            // What stands unseen between two letters
            (
                "Donau\u{ad}dampfer",
                &["Danube steamer", "bateau\u{ad}mouche", "می\u{200c}خواهم"],
                &["Danube\u{ad}.steamer"],
            ),
        ] {
            let template = template(
                &format!("<p>Hier: {TO}{words}</a></p>"),
                &format!("Hier: {words}"),
            );
            for words in fitting {
                assert!(
                    template.merge(&format!("Here: <1>{words}</1>")).is_some(),
                    "{words}"
                );
            }
            for words in others {
                assert!(
                    template.merge(&format!("Here: <1>{words}</1>")).is_none(),
                    "{words}"
                );
            }
        }
        // It stays in its own.
        let html = format!("<p>{TO}Teil 1</a> und <a href='https://b.example/'>Teil 2</a></p>");
        let template = template(&html, "Teil 1 und Teil 2");
        assert!(template.merge("<2>Part 2</2> and <1>part 1</1>").is_some());
        assert!(template.merge("<1>Part 2</1> and <2>part 1</2>").is_none());
    }

    /// Whoever reads the number may dial it by hand.
    #[test]
    fn a_phone_number_stays_as_it_is() {
        let html = "<p>Ruf <a href='TEL:+49301234'>030 1234</a> an</p>";
        let template = template(html, "Ruf 030 1234 an");
        assert!(template.merge("Call <1>030 1234</1> now").is_some());
        for number in ["030 1243", "030-1234", "1234", "us"] {
            let reply = format!("Call <1>{number}</1> now");
            assert!(template.merge(&reply).is_none(), "{number}");
        }
    }

    #[test]
    fn exchanged_words_are_noticed() {
        let html = "<p>Sende an <a href='mailto:anna@a.example'>Anna</a> oder \
                    <a href='mailto:bernd@a.example'>Bernd</a></p>";
        let template = template(html, "Sende an Anna oder Bernd");
        assert!(template
            .merge("Send to <2>Bernd</2> or <1>Anna</1>")
            .is_some());
        assert!(template
            .merge("Send to <2>Anna</2> or <1>Bernd</1>")
            .is_none());
        assert!(template
            .merge("Send to <1>Bernd</1> or <2>him</2>")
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
    fn the_space_that_begins_a_paragraph_is_kept() {
        for space in ["\u{3000}\u{3000}", "\u{2003}", "\u{a0}\u{a0} "] {
            let html = format!("<p>{space}明天<i>下雨</i></p><p>{space}结束</p>");
            let plain = format!("{space}明天下雨\n\n{space}结束\n");
            let (merged, text) = template(&html, &plain)
                .merge("Morgen <1>regnet</1> es\nEnde")
                .unwrap();
            let shown = escape(space);
            assert_eq!(
                merged,
                format!("<p>{shown}Morgen <i>regnet</i> es</p><p>{shown}Ende</p>")
            );
            let start = space.trim_end_matches(' ');
            assert_eq!(text, format!("{start}Morgen regnet es\n\n{space}Ende"));
        }
    }

    #[test]
    fn white_space_at_the_ends_shows_where_it_stands() {
        const PRE: &str = "<span style=\"white-space: pre-wrap;\">";
        for (html, plain, expected) in [
            // The indentation of the source
            (
                format!("<ul><li>\n    {PRE}<b>a</b> b</span>\n  </li></ul>"),
                "a b",
                format!(" {PRE}<b>a</b> b</span> "),
            ),
            (
                format!("<p>\n  {PRE}  <b>a</b></span> b {PRE}  </span>\n</p>"),
                "  a b   ",
                format!("{PRE}  <b>a</b></span> b {PRE}  </span>"),
            ),
            (
                "<div> &nbsp; <b>a</b> b &nbsp; </div>".into(),
                "\u{a0} a b \u{a0}",
                "&nbsp; <b>a</b> b &nbsp;".into(),
            ),
            // The selection ends between two words.
            (" \n<b>a</b> b\n ".into(), " a b ", " <b>a</b> b ".into()),
        ] {
            let tagged = template(&html, plain).tagged().to_string();
            assert_eq!(merged(&html, plain, &tagged), expected, "{html}");
        }
    }

    #[test]
    fn spaces_in_a_tag_show_as_its_place_shows_them() {
        assert_eq!(
            merged_in_text(
                "<p><span style='white-space:pre-wrap'>Bitte sofort </span><b>a</b></p>",
                "Bitte sofort a",
                "Bitte  sofort <1>a  b</1>"
            ),
            "<p><span style=\"white-space: pre-wrap;\">Bitte  sofort </span><b>a &nbsp;b</b></p>"
        );
    }

    #[test]
    fn a_line_break_at_the_start_of_code_is_kept() {
        assert_eq!(
            merged_in_text(
                "<pre>\n\neins <b>zwei</b></pre>",
                "\neins zwei",
                "one <1>two</1>"
            ),
            "<pre>\n\none <b>two</b></pre>"
        );
        assert_eq!(
            merged_in_text(
                "<pre>\neins <b>zwei</b></pre>",
                "eins zwei",
                "one <1>two</1>"
            ),
            "<pre>one <b>two</b></pre>"
        );
    }

    #[test]
    fn a_broken_reply_leaves_nothing_behind() {
        let template = template(TWO_LINES.0, TWO_LINES.1);
        assert_eq!(template.plain("a </<1>2>b <<3>1>c"), "a b c");
        let (html, text) = template
            .merge("Pl\0ease <1>to\0day</1>, <2>quickly</2>\n<3>Num\0bers</3>")
            .unwrap();
        assert_eq!(text, "Please today, quickly\n\nNumbers");
        assert_eq!(text_of(&html), squeezed(&text));
    }

    #[test]
    fn a_single_line_is_without_what_is_around_it() {
        const A: &str = "<a href=\"https://a.example/\">";
        let heading = |line: &str| format!("{LIKE_HEADING}{line}</span>");
        let words_of = |html: &str| -> String {
            let parts = html.split('<');
            parts
                .map(|part| part.split_once('>').map_or(part, |(_, text)| text))
                .collect()
        };
        for (html, expected) in [
            (
                "<p>Ein <b>Wort</b> hier</p>".into(),
                "Ein <b>Wort</b> hier".into(),
            ),
            (
                "<ul><li>Ein <b>Wort</b></li></ul>".into(),
                "Ein <b>Wort</b>".into(),
            ),
            (
                "<ol><li><p>Ein <b>Wort</b></p></li></ol>".into(),
                "Ein <b>Wort</b>".into(),
            ),
            (
                "<blockquote style=\"color:#666\"><p>Ein <b>Wort</b></p></blockquote>".into(),
                "Ein <b>Wort</b>".into(),
            ),
            (
                "<pre>Ein <b>Wort</b></pre>".into(),
                "Ein <b>Wort</b>".into(),
            ),
            // Bold is nothing new in a heading.
            (
                "<h2>Ein <i>Wort</i> <b>hier</b></h2>".into(),
                heading("Ein <i>Wort</i> hier"),
            ),
            (
                "<h2 style=\"font-weight:400\">Ein <b>Wort</b></h2>".into(),
                heading("Ein <b>Wort</b>"),
            ),
            (
                "<h2><b>Unser</b> Ein <i>Wort</i></h2>".into(),
                heading("Unser Ein <i>Wort</i>"),
            ),
            // A font does say something.
            (
                "<p>Ein <span style=\"font-family: Arial;\">Wort</span> <b>hier</b></p>".into(),
                "<span style=\"font-family: Arial;\">Ein Wort </span><b>hier</b>".into(),
            ),
            // All of it is bold, but doesn't get bolder in bold words.
            (
                "<p><b>Unser <i>Wort</i></b></p>".into(),
                "<b style=\"font-weight: bold;\">Unser <i>Wort</i></b>".into(),
            ),
            (
                "<strong style=\"color: #000; font-size: 16px\"><i>Unser <u>Wort</u></i></strong>".into(),
                "<strong style=\"font-weight: bold; font-size: 16px;\"><i>Unser <u>Wort</u></i></strong>".into(),
            ),
            (
                "<h2><b>Unser <i>Wort</i></b></h2>".into(),
                heading("<b>Unser <i>Wort</i></b>"),
            ),
            (
                "<b style=\"font-weight:normal\"><p><span style=\"font-size:11pt\">Ein </span>\
                 <span style=\"font-size:11pt;font-weight:700\">Wort</span></p></b>"
                    .into(),
                "<span style=\"font-size: 11pt;\">Ein </span>\
                 <span style=\"font-size: 11pt; font-weight: 700;\">Wort</span>"
                    .into(),
            ),
            // A link that isn't around everything
            (
                format!("<p>{A}Ein Wort</a> hier</p>"),
                format!("{A}Ein Wort</a> hier"),
            ),
            (
                format!("<p>{A}Ein</a> <a href=\"https://b.example/\">Wort</a></p>"),
                format!("{A}Ein</a> <a href=\"https://b.example/\">Wort</a>"),
            ),
            // The selection goes on into the next line.
            (
                "<ul><li>Ein <b>Wort</b></li></ul><br class=\"Apple-interchange-newline\">".into(),
                "<ul><li>Ein <b>Wort</b></li></ul><br class=\"Apple-interchange-newline\">".into(),
            ),
        ] {
            let plain = words_of(&html);
            let template = template(&html, &plain);
            assert!(template.has_tags(), "{html}");
            let (merged, text) = template.merge(template.tagged()).unwrap();
            assert_eq!((merged, text), (expected, plain), "{html}");
        }
        for html in [
            String::from("<h2>Titel</h2>"),
            "<ul><li>Titel</li></ul>".into(),
            "<blockquote>Titel</blockquote>".into(),
            "<pre>Titel  hier</pre>".into(),
            "<p><b>Titel</b></p>".into(),
            "<h2><b>Titel</b> hier</h2>".into(),
            "<p style=\"color:red\">Titel</p>".into(),
            "<h2>Titel</h2><br class=\"Apple-interchange-newline\">".into(),
            // Copied from a plain field in Chrome, where the link stays
            "<a href=\"https://a.example/\" style=\"font-size: 16px; \
             -webkit-text-stroke-width: 0px; white-space: normal;\">Titel</a>"
                .into(),
        ] {
            assert!(parse(&html, &words_of(&html)).is_none(), "{html}");
            assert!(!says_something(&html), "{html}");
        }
        // Many editors take the link away with formatted words, some also with
        // text.
        for html in [
            format!("<p>{A}Titel</a></p>"),
            format!("<p>{A}<b>Titel</b></a><b>{A} hier</a></b></p>"),
            format!("<!-- x-tinymce/html -->{A}Titel</a>"),
            format!("<p data-pm-slice=\"1 1 []\">{A}Titel</a></p>"),
            format!("{A}<span style=\"white-space: pre-wrap;\">Titel</span></a>"),
            format!("<p>{A}Ein <b>Wort</b> hier</a></p>"),
            format!("<p>{A}Ein </a><b>{A}Wort</a></b></p>"),
        ] {
            assert!(parse(&html, &words_of(&html)).is_none(), "{html}");
            assert!(says_something(&html), "{html}");
        }
    }

    /// The colors of a block that isn't pasted don't come with it.
    #[test]
    fn a_single_line_can_be_read_without_its_background() {
        for (html, expected) in [
            (
                "<p style='color:#fff;background:#111'>Bitte <b>heute</b></p>",
                "Bitte <b>heute</b>",
            ),
            (
                "<p style='color:#fff;background:#111'><span style='color:#fff'>Bitte </span>\
                 <b style='color:#fff'>heute</b></p>",
                "Bitte <b>heute</b>",
            ),
            (
                "<p style='color:#fff;background:#111'>Bitte <span style='color:#ff0'>heute</span></p>",
                "Bitte <span style=\"color: rgb(255, 255, 0); background-color: rgb(17, 17, 17);\">\
                 heute</span>",
            ),
            (
                "<p>Bitte <span style='color:#c00'>heute</span></p>",
                "Bitte <span style=\"color: rgb(204, 0, 0);\">heute</span>",
            ),
        ] {
            let tagged = template(html, "Bitte heute").tagged().to_string();
            assert_eq!(tagged, "Bitte <1>heute</1>");
            assert_eq!(merged(html, "Bitte heute", &tagged), expected);
        }
    }

    /// Of the tags as models write them.
    #[test]
    fn other_ways_to_write_a_tag_are_understood() {
        let template = template("<p>Bitte <b>heute</b> noch</p>", "Bitte heute noch");
        for (start, end) in [
            ("<1>", "</1>"),
            ("< 1 >", "</ 1>"),
            ("＜1＞", "＜/1＞"),
            ("＜１＞", "＜／１＞"),
            ("&lt;1&gt;", "&lt;/1&gt;"),
            ("<1>", "<\\/1>"),
            ("&lt;1>", "</1&gt;"),
        ] {
            let reply = format!("Please {start}today{end} still");
            let (html, text) = template.merge(&reply).unwrap();
            assert_eq!(html, "Please <b>today</b> still", "{reply}");
            assert_eq!(text, "Please today still", "{reply}");
            assert_eq!(template.leftover("Bitte heute noch", &reply, &text), None);
            assert_eq!(template.plain(&format!("{reply}{start}")), text);
        }
        // Then the text can't be told from the tags.
        for tag in ["<1>", "&lt;1&gt;", "＜1＞", "<\\/1>"] {
            let plain = format!("Bitte {tag} heute");
            assert!(parse(&format!("<b>Bitte</b> {} heute", escape(tag)), &plain).is_none());
        }
    }

    #[test]
    fn a_piece_of_a_tag_is_left_over() {
        const SOURCE: &str = "Bitte a<2 heute und a/2 noch";
        let html = "<p>Bitte a&lt;2 <b>heute</b> und a/2 <i>noch</i></p>";
        let template = template(html, SOURCE);
        let found = |reply: &str| {
            let (_, text) = template
                .merge(reply)
                .unwrap_or_else(|| (String::new(), template.plain(reply)));
            template.leftover(SOURCE, reply, &text)
        };
        for (reply, piece) in [
            ("<1>today</1 and <2>still</2>", "</1"),
            ("<1>today</1 class=\"x\"> and <2>still</2>", "</1"),
            ("[1]today[/1] and <2>still</2>", "[/1"),
            ("{1}today{/1} and <2>still</2>", "{/1"),
            ("〈1〉today〈/1〉 and <2>still</2>", "〈/1"),
            ("<1>today/1> and <2>still</2>", "/1>"),
            ("<1/>today and <2>still</2>", "1/>"),
            ("<1 today</1> and <2>still</2>", "<1"),
            ("1>today</1> and <2>still</2>", "1>"),
            ("&lt;1 today</1> and <2>still</2>", "&lt;1"),
        ] {
            assert_eq!(found(reply).as_deref(), Some(piece), "{reply}");
        }
        for reply in [
            "<1>today</1> and <2>still</2>",
            "a<2 <1>today</1> and a/2 <2>still</2>",
            "a<2 <1>today</1> and a/2 still",
            // Comparisons and other numbers
            "<1>today</1> 1>0 and <2>still</2> x<1",
            "today and <2>still</2> </12",
            "today and <2>still</2> 21>3",
            // A footnote
            "today [1] and <2>still</2>",
            "today and still",
        ] {
            assert_eq!(found(reply), None, "{reply}");
        }
    }

    #[test]
    fn copies_of_other_programs_are_understood() {
        // Written after the markup these programs are known for.
        let windows = "<html>\r\n<body>\r\n<!--StartFragment--><p>Bitte <b>heute</b></p>\
                       <!--EndFragment-->\r\n</body>\r\n</html>";
        assert_eq!(
            merged_in_text(windows, "Bitte heute", "Please <1>today</1>"),
            "<p>Please <b>today</b></p>"
        );
        let docs = "<meta charset='utf-8'><b style=\"font-weight:normal;\" \
                    id=\"docs-internal-guid-1\"><p dir=\"ltr\" style=\"line-height:1.38;\
                    margin-top:0pt;\"><span style=\"font-size:11pt;font-weight:400;\">Bitte \
                    </span><span style=\"font-size:11pt;font-weight:700;\">heute</span></p>\
                    <br /></b>";
        assert_eq!(
            merged_in_text(docs, "Bitte heute\n", "Please <1>today</1>"),
            "<b style=\"font-weight: normal;\"><p dir=\"auto\" style=\"line-height: 1.38; \
             margin-top: 0pt;\"><span style=\"font-size: 11pt; font-weight: 400;\">Please </span>\
             <span style=\"font-size: 11pt; font-weight: 700;\">today</span></p><br></b>"
        );
        let notion = "<meta charset='utf-8'><p>Bitte <strong>heute</strong></p>\n<!-- notionvc: \
                      1-2 -->";
        assert_eq!(
            merged_in_text(notion, "Bitte heute", "Please <1>today</1>"),
            "<p>Please <strong>today</strong></p>"
        );
        let safari = "<span style=\"-webkit-text-size-adjust: auto;\">Bitte<span \
                      class=\"Apple-converted-space\">&nbsp;</span></span><b>heute</b><br \
                      class=\"Apple-interchange-newline\">";
        assert_eq!(
            merged_in_text(safari, "Bitte heute", "Please <1>today</1>"),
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
            merged_in_text(quill, "Bitte heute", "Please <1>today</1>"),
            "<ol><li data-list=\"bullet\" class=\"ql-indent-1\">Please <strong>today</strong>\
             </li></ol>"
        );
    }

    #[test]
    fn named_characters_are_understood() {
        assert_eq!(
            merged(
                "sch&ouml;ne&nbsp;<b>Gr&uuml;&szlig;e</b> &ndash; &frac12;&thinsp;&euro; f&uuml;r \
                 &bdquo;&Omega;&omega;&ldquo;&hellip;",
                "schöne\u{a0}Grüße – ½\u{2009}€ für „Ωω“…",
                "kind <1>regards</1>",
            ),
            "kind <b>regards</b>"
        );
        assert_eq!(
            decode("&yuml;&Yacute;&rarr;&rsaquo;&zwj;").unwrap(),
            "ÿÝ→›\u{200d}"
        );
        for unknown in ["&ouml1;", "&;", "&OUML;", "&Tab;", "&colon;"] {
            assert_eq!(decode(unknown), None, "{unknown}");
        }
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
            ("unknown entity", "<b>a</b> &notin;", "a ∉"),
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
            let html = format!("<b>x</b>{between} ").repeat(words);
            let plain = format!("x{between} ").repeat(words);
            parse(&html, &plain).is_some()
        };
        assert!(of(4, "=a;"));
        assert!(!of(5, "=a;"));
        assert!(of(5, " a"));
        assert!(of(24, " a"));
        assert!(!of(25, " a"));
        // A list in which every item begins with one.
        let items = "<li><b>Ort</b>: Berlin</li>".repeat(6);
        assert!(parse(&items, "Ort: Berlin\n".repeat(6).trim()).is_some());
        // Without spaces between the words two characters count as one.
        assert!(!of(5, "一"));
        assert!(of(5, "一二"));
    }

    #[test]
    fn nothing_active_is_pasted() {
        // With all of their text, so that nothing but the element counts.
        for html in [
            "<b>a</b><script>x</script>",
            "<b>a</b><style>x</style>",
            "<b>a</b><noscript>x</noscript>",
            "<b>a</b><template>x</template>",
            "<b>a</b><button>x</button>",
            "<b>a</b><iframe src='https://t.example'>x</iframe>",
            "<b>a</b><object data=x>x</object>",
            "<b>a</b><svg onload=alert(1)>x</svg>",
            "<b>a</b><math>x</math>",
            "<b>a</b><textarea>x</textarea>",
            "<b>a</b><title>x</title>",
            "<b>ax</b><img src='https://t.example/p.gif' width=1 height=1>",
            "<b>ax</b><img src='https://t.example/p.gif' alt=''>",
            "<b>a</b><img src='https://t.example/p.gif' alt='x'>",
            "<b>ax</b><link rel=stylesheet href='https://t.example'>",
            "<b>ax</b><base href='https://t.example'>",
            "<b>ax</b><input value=x>",
            "<b>ax</b><embed src=x>",
        ] {
            assert!(parse(html, "ax").is_none(), "{html}");
        }
        assert!(parse("<b>a</b><span>x</span>", "ax").is_some());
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
                "<b style=\"color: rgb(255, 0, 0);\">a</b>",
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
            assert_eq!(merged_in_text(html, plain, plain), expected);
        }
    }

    #[test]
    fn only_links_that_lead_somewhere_are_kept() {
        let link = |href: &str| {
            merged_in_text(&format!("<b>a <a href=\"{href}\">b</a></b>"), "a b", "a b")
        };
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
            merged_in_text(&html, "a b", "a <1>b</1>")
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
            merged_in_text(
                "<b>a <a href='https://a.example/\"onclick=x'>b</a></b>",
                "a b",
                "a <1>b</1>"
            ),
            "<b>a <a href=\"https://a.example/&quot;onclick=x\">b</a></b>"
        );
    }

    #[test]
    fn hidden_text_never_gets_into_the_paste() {
        for hidden in [
            "style='display:none'",
            "style='DISPLAY : none !important'",
            "style='visibility:hidden'",
            "style='opacity:0'",
            "style='opacity:0.01'",
            "style='position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0,0,0,0)'",
            "style='clip-path:inset(50%)'",
            "hidden",
        ] {
            for html in [
                format!("<b>a</b> <span {hidden}>b</span>"),
                format!("<b>a</b> <abbr {hidden}><i>b</i></abbr>"),
                format!("<b>a</b><div {hidden}><p>b</p></div>"),
                format!("<body><b>a</b><font {hidden}>b</font></body>"),
            ] {
                assert!(parse(&html, "a b").is_none() && parse(&html, "a\nb").is_none());
                // The words of a page for screen readers only, where the
                // copy as plain text doesn't have them.
                assert_eq!(text_of(&merged_in_text(&html, "a", "a")), "a", "{html}");
            }
            let html = format!("<body {hidden}><b>a</b> b</body>");
            assert!(parse(&html, "a b").is_none());
        }
        assert!(parse(COPIES_HIDDEN.0, COPIES_HIDDEN.1).is_none());
    }

    #[test]
    fn what_a_style_hides_shows_without_it() {
        for style in [
            "color:transparent",
            "color:rgba(0,0,0,0)",
            "color:#0000",
            "color:#fff",
            "color:#f5f5f5",
            "color:snow",
            "color:hsl(0,0%,100%)",
            "color:#fff;background:#ffffff",
            "color:#fff;background:rgba(0,0,0,.1)",
            "color:#fff;background:bogus",
            "color:#fff;background:field",
            "color:#fff;background:oklch(0.5 0.2 260)",
            "color:#fff;background-color:#000;background-image:linear-gradient(#fff,#fff)",
            "color:#fff;-webkit-text-fill-color:red",
            "color:rgb(250 250 250);background-color:white",
            "color:red;background:red",
            "color:blue;background:#0000ff",
            "background:#111",
            "background:rgba(255,0,0,.05)",
            "font-size:0",
            "font-size:2px",
            "font-size:9999px",
            "font-size:.1em",
            "position:absolute;left:-9999px",
            "text-indent:-9999px",
            "margin-left:400em",
            "margin:0 0 0 -900px",
            "margin-top:3000px",
            "line-height:0",
            "width:0;height:0;overflow:hidden",
        ] {
            for (html, expected) in [
                (
                    format!("<b>a</b> <span style='{style}'>b</span>"),
                    "<b>a</b> b",
                ),
                (
                    format!("<div style='{style}'><b>a</b> b</div>"),
                    "<div><b>a</b> b</div>",
                ),
                (
                    format!("<b>a</b> <font style='{style}'><font style='{style}'>b</font></font>"),
                    "<b>a</b> b",
                ),
            ] {
                assert_eq!(merged_in_text(&html, "a b", "<1>a</1> b"), expected);
            }
        }
        // Each of these is small enough by itself.
        let nested = |open: &str, close: &str| {
            let html = format!(
                "<b>a</b><div>{}b{}</div>",
                open.repeat(30),
                close.repeat(30)
            );
            let html = merged(&html, "a\nb", "a\nb");
            html.matches(open.split('>').next().unwrap()).count()
        };
        assert_eq!(nested("<sup>", "</sup>"), 5);
        assert_eq!(nested("<small>", "</small>"), 5);
        assert_eq!(nested("<span style=\"font-size: 0.5em;\">", "</span>"), 1);
        assert_eq!(nested("<div style=\"margin-left: 40px;\">", "</div>"), 6);
    }

    #[test]
    fn only_colors_that_can_be_read_are_pasted() {
        let paste = |html: &str, plain: &str| {
            let (in_text, plain) = (format!("{html}<p>Ende</p>"), format!("{plain}\nEnde"));
            let html = merged(&in_text, &plain, template(&in_text, &plain).tagged());
            html.strip_suffix("<p>Ende</p>").unwrap().to_string()
        };
        let link = "href=\"https://a.example/\"";
        for (html, plain, expected) in [
            // A button of a page whose colors aren't understood.
            (
                format!("<p>Jetzt <a {link} style='background-color:oklch(.5 .2 262);color:#fff'>testen</a></p>"),
                "Jetzt testen",
                format!("<p>Jetzt <a {link}>testen</a></p>"),
            ),
            (
                format!("<p>Jetzt <a {link} style='background-color:#06c;color:#fff'>testen</a></p>"),
                "Jetzt testen",
                format!("<p>Jetzt <a {link} style=\"color: rgb(255, 255, 255); background-color: \
                         rgb(0, 102, 204);\">testen</a></p>"),
            ),
            // A link has its own color, also in a text that has another one.
            (
                format!("<p style='color:red'>Jetzt <a {link} style='color:var(--x)'>testen</a></p>"),
                "Jetzt testen",
                format!("<p style=\"color: rgb(255, 0, 0);\">Jetzt <a {link}>testen</a></p>"),
            ),
            // A background never comes alone: the text may be white there.
            (
                "<p>Bitte <span style='background:#ff0'>heute</span></p>".into(),
                "Bitte heute",
                "<p>Bitte <span style=\"color: rgb(0, 0, 0); background-color: rgb(255, 255, 0);\">\
                 heute</span></p>".into(),
            ),
            (
                "<p>Bitte <mark>heute</mark></p>".into(),
                "Bitte heute",
                "<p>Bitte <mark style=\"color: rgb(0, 0, 0); background-color: rgb(255, 255, 0);\">\
                 heute</mark></p>".into(),
            ),
            (
                "<p>Bitte <mark style='color:#ff0'>heute</mark></p>".into(),
                "Bitte heute",
                "<p>Bitte <mark style=\"color: rgb(0, 0, 0); background-color: rgb(255, 255, 0);\">\
                 heute</mark></p>".into(),
            ),
            // The color of the page is left to the place where it is pasted.
            (
                "<p style='color:#222;background:#fff'>Bitte <b style='color:rgba(0,0,0,.87)'>\
                 heute</b></p>".into(),
                "Bitte heute",
                "<p>Bitte <b>heute</b></p>".into(),
            ),
            // A dark page.
            (
                format!("<p style='color:#eee;background:#111'>Bitte <b>heute</b> <a {link}>hier</a></p>"),
                "Bitte heute hier",
                format!("<p style=\"color: rgb(238, 238, 238); background-color: rgb(17, 17, 17);\">\
                         Bitte <b>heute</b> <a {link} style=\"color: rgb(0, 0, 238); background-color: \
                         rgb(17, 17, 17);\">hier</a></p>"),
            ),
            // The same without its background: nobody knows that it is dark.
            (
                "<p style='color:#eee'>Bitte <b>heute</b></p>".into(),
                "Bitte heute",
                "<p>Bitte <b>heute</b></p>".into(),
            ),
            // Code on a shade of the page.
            (
                "<p style='color:#fff;background:#111'>Mit <code style='background:rgba(255,255,255,.12)'>\
                 npm</code></p>".into(),
                "Mit npm",
                "<p style=\"color: rgb(255, 255, 255); background-color: rgb(17, 17, 17);\">Mit \
                 <code style=\"background-color: rgb(46, 46, 46);\">npm</code></p>".into(),
            ),
            (
                "<p>Mit <code style='color:#fff;background:rgba(255,255,255,.12)'>npm</code></p>".into(),
                "Mit npm",
                "<p>Mit <code>npm</code></p>".into(),
            ),
            // Dark text in a white box on a dark page.
            (
                "<div style='color:#fff;background:#000'><p>a <b>b</b></p><p style='color:#000;\
                 background:#fff'>c</p></div>".into(),
                "a b\nc",
                "<div style=\"color: rgb(255, 255, 255); background-color: rgb(0, 0, 0);\"><p>a \
                 <b>b</b></p><p style=\"color: rgb(0, 0, 0); background-color: rgb(255, 255, 255);\">\
                 c</p></div>".into(),
            ),
        ] {
            assert_eq!(paste(&html, plain), expected);
        }
    }

    #[test]
    fn a_color_on_a_page_makes_no_format_of_a_whole_text() {
        for style in [
            "color:#888",
            "color:#fff;background:#0d1117",
            "color:#000;background:#eee",
            "color:#fff",
            "color:hsl(0,50%,50%)",
        ] {
            let html = format!("<p style='{style}'>eins zwei</p><p>drei</p>");
            assert!(parse(&html, "eins zwei\ndrei").is_none());
        }
        let html = "<p style='color:red'>eins zwei</p><p>drei</p>";
        assert!(parse(html, "eins zwei\ndrei").is_some());
    }

    #[test]
    fn a_clearly_different_part_keeps_its_size_and_gray() {
        for (html, plain, tagged) in [
            (
                "<p>Wichtig: <span style='font-size:9px;color:#888'>gilt nur für Neukunden</span></p>",
                "Wichtig: gilt nur für Neukunden",
                "<1>Wichtig:</1> gilt nur für Neukunden",
            ),
            (
                "<p>Anna Weber <span style='color:#777'>vor 3 Stunden</span></p>",
                "Anna Weber vor 3 Stunden",
                "<1>Anna Weber</1> vor 3 Stunden",
            ),
            (
                "<p style='font-size:14px'>Nur noch <span style='font-size:200%'>heute</span> da</p>",
                "Nur noch heute da",
                "Nur noch <1>heute</1> da",
            ),
            (
                "<p style='font-size:14px'>Nur noch <b><span style='font-size:15px'>heute</span></b></p>",
                "Nur noch heute",
                "Nur noch <1>heute</1>",
            ),
        ] {
            let html = &format!("{html}<p>Ende</p>");
            let tagged = &format!("{tagged}\nEnde");
            let template = template(html, &format!("{plain}\nEnde"));
            assert_eq!(template.tagged(), tagged);
            assert_eq!(shape(&template.merge(tagged).unwrap().0), shape(html));
        }
    }

    #[test]
    fn a_margin_is_kept_in_every_unit() {
        let paragraph = |style: &str| format!("<p{style}>Ein <b>Wort</b></p>");
        let paste = |margin: &str| {
            let html = paragraph(&format!(" style=\"margin: {margin};\""));
            merged_in_text(&html, "Ein Wort", "One <1>word</1>").replace("One", "Ein")
        };
        // Word and Outlook
        for margin in [
            "0cm",
            "0in",
            "0cm 0cm 8pt",
            "0in 0in 0.0001pt",
            "0 0 0 1.27cm",
            "5mm 0",
            "1pc 0",
        ] {
            let expected = paragraph(&format!(" style=\"margin: {margin};\""));
            assert_eq!(paste(margin).replace("word", "Wort"), expected);
        }
        for margin in ["99in", "0 0 0 -3cm", "0 0 0 900mm", "1ch"] {
            assert_eq!(
                paste(margin).replace("word", "Wort"),
                paragraph(""),
                "{margin}"
            );
        }
    }

    /// Browsers make it larger than what is around it.
    #[test]
    fn a_heading_in_large_text_does_not_grow_further() {
        for (size, name, is_kept) in [
            (30, "h1", true),
            (90, "h1", false),
            (90, "h2", false),
            (90, "h4", true),
        ] {
            let item = format!("<ul><li style=\"font-size: {size}px;\">");
            let html = format!("{item}<{name}>Unser <i>Wort</i></{name}></li></ul>");
            let expected = if is_kept {
                html.clone()
            } else {
                format!("{item}<div>Unser <i>Wort</i></div></li></ul>")
            };
            assert_eq!(
                merged_in_text(&html, "Unser Wort", "Unser <1>Wort</1>"),
                expected
            );
        }
    }

    #[test]
    fn line_heights_go_by_the_size_of_the_text_inside() {
        for (height, shown) in [("1.38", "1.38"), ("1.2em", "1.2"), ("107%", "1.07")] {
            assert_eq!(
                merged_in_text(
                    &format!("<p style='line-height:{height}'><b>a</b> b</p>"),
                    "a b",
                    "<1>a</1> b"
                ),
                format!("<p style=\"line-height: {shown};\"><b>a</b> b</p>")
            );
        }
        for height in ["20px", "normal", "0.8", "4", "300pt"] {
            let html = format!("<p style='line-height:{height}'><b>a</b> b</p>");
            assert_eq!(
                merged_in_text(&html, "a b", "<1>a</1> b"),
                "<p><b>a</b> b</p>"
            );
        }
    }

    #[test]
    fn headings_are_bold() {
        let html = "<h2>Preise <span style='font-weight:400'>für Schulen und Vereine</span></h2>\
                    <p>Ende</p>";
        let template = template(html, "Preise für Schulen und Vereine\nEnde");
        assert_eq!(
            template.tagged(),
            "<1>Preise</1> für Schulen und Vereine\nEnde"
        );
        let (merged, _) = template.merge(template.tagged()).unwrap();
        assert_eq!(shape(&merged), shape(html));
        // Bold in it isn't different.
        let html = "<h2>Ein <strong>Wort</strong></h2><p>Ende</p>";
        assert!(!parse(html, "Ein Wort\nEnde").unwrap().has_tags());
    }

    #[test]
    fn colored_code_has_no_tags() {
        let line = "<div style='font-family:Consolas,monospace;color:#d4d4d4;background:#1e1e1e'>\
                    <span style='color:#569cd6'>const</span> total = \
                    <span style='color:#b5cea8'>5</span>;</div>";
        let in_text = format!("{line}<p>Ende</p>");
        assert!(!template(&in_text, "const total = 5;\nEnde").has_tags());
        assert_eq!(
            merged_in_text(line, "const total = 5;", "const summe = 5;"),
            "<div style=\"font-family: Consolas,monospace; color: rgb(212, 212, 212); \
             background-color: rgb(30, 30, 30);\">const summe = 5;</div>"
        );
        // One line is copied without anything around it.
        let part = |color: &str, text: &str| {
            format!(
                "<span style='font-family:Consolas;color:{color};background:#1e1e1e'>{text}</span>"
            )
        };
        let parts = [
            part("#569cd6", "const"),
            part("#d4d4d4", " "),
            part("#4fc1ff", "total"),
            part("#d4d4d4", " = "),
            part("#b5cea8", "5"),
        ];
        assert_eq!(
            merged_in_text(&parts.concat(), "const total = 5", "const summe = 5"),
            "<span style=\"font-family: Consolas; color: rgb(212, 212, 212); background-color: \
             rgb(30, 30, 30);\">const summe = 5</span>"
        );
        // Bold isn't only a color.
        let html = "<pre><code>eins <b>zwei</b></code></pre>";
        assert!(template(html, "eins zwei").has_tags());
    }

    #[test]
    fn what_a_browser_would_rearrange_is_plain_text() {
        for html in [
            "<p>a<p>b</p></p>",
            "<p>a<b><div>b</div></b></p>",
            "<p>a<ul><li>b</li></ul></p>",
            "<div><p>a<h2>b</h2></p></div>",
            "<h1>a<h2>b</h2></h1>",
            "<h1>a<span><h2>b</h2></span></h1>",
            "<ul><li>a<li>b</li></li></ul>",
            "<ul><li>a<div><b><li>b</li></b></div></li></ul>",
            "<ul><li>a<section><li>b</li></section></li></ul>",
            "<dl><dt>a<dd>b</dd></dt></dl>",
            "<a href='https://a.example/'>a<br><a href='https://b.example/'>b</a></a>",
            "<a href='https://a.example/'>a<div><a href='https://b.example/'>b</a></div></a>",
        ] {
            assert!(
                parse(&format!("<b>x</b><br>{html}"), "x\na\nb").is_none(),
                "{html}"
            );
        }
        for html in [
            "<ul><li>a<ul><li>b</li></ul></li></ul>",
            "<ol><li><p>a</p><blockquote><ul><li>b</li></ul></blockquote></li></ol>",
            "<dl><dt>a</dt><dd>b</dd></dl>",
            "<b><div>a</div></b><div>b</div>",
            "<h1>a<div><h2>b</h2></div></h1>",
        ] {
            assert_eq!(text_of(&merged(html, "a\nb", "a\nb")), "ab");
        }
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
            "<p style=\"background:#000\">",
            "<h2>",
            "</h2>",
            "<span style=\"color:#fff\">",
            "<a href=\"https://b.example\" style=\"background:rgba(0,0,0,.4)\">",
            "<mark>eins</mark>",
            "<b style=\"color:#fff;background:#00c\">b.example</b>",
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
            says_something(&html);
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
            ("<div style=\"color:#eee;background:#111\">", "</div>"),
            ("<pre>\n", "</pre>"),
        ];
        const INLINE: &[(&str, &str)] = &[
            ("", ""),
            ("", ""),
            ("<b>", "</b>"),
            ("<i style=\"color: rgb(200, 0, 0);\">", "</i>"),
            ("<a href=\"https://a.example/?x=1&amp;y=2\">", "</a>"),
            ("<span style=\"font-weight: 700;\"><u>", "</u></span>"),
            ("<span style=\"color:#fff\">", "</span>"),
            ("<b style=\"color:#fff;background:#06c\">", "</b>"),
            ("<span style=\"font-size:9px;color:#888\">", "</span>"),
            (
                "<span style=\"font-weight:400;background:rgba(9,9,9,.2)\">",
                "</span>",
            ),
        ];
        const WORDS: &[&str] = &[
            "eins",
            "zwei",
            "Grüße",
            "R&D",
            "a.example",
            "a < b",
            "日本語",
            "3,50 €",
        ];
        let mut random = Random(0xbead);
        let (mut templates, mut kept, mut refused) = (0, 0, 0);
        for _ in 0..4_000 {
            let (mut html, mut plain) = (String::new(), String::new());
            let lines = random.below(4);
            // What a single line leaves out
            let mut around = ("", "");
            for line in 0..=lines {
                let block = BLOCKS[random.below(BLOCKS.len())];
                around = if lines == 0 { block } else { around };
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
            let same = format!("{}{same}{}", around.0, around.1);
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
