//! What may be pasted: a short list of elements, attributes and styles.
//! Everything else is left out, so nothing that runs, loads something or
//! hides text gets from the copied HTML into the paste.

use std::sync::Arc;

use super::color::{Colors, Paint, Role};

/// How an element takes part in the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// Stands on lines of its own.
    Block,
    /// Formats a part of a line.
    Inline,
    /// Not repeated, but its text is.
    Ignored,
    /// A line break.
    Break,
    /// A picture, which is only taken for an emoji.
    Picture,
}

/// `None`: unknown, or something that must not be taken over.
pub(super) fn kind(name: &str) -> Option<Kind> {
    Some(match name {
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li"
        | "blockquote" | "pre" | "dl" | "dt" | "dd" | "address" | "article" | "aside"
        | "footer" | "header" | "main" | "nav" | "section" => Kind::Block,
        "a" | "abbr" | "b" | "bdi" | "big" | "cite" | "code" | "data" | "del" | "em" | "font"
        | "i" | "ins" | "kbd" | "label" | "mark" | "s" | "samp" | "small" | "span" | "strike"
        | "strong" | "sub" | "sup" | "time" | "tt" | "u" | "var" => Kind::Inline,
        "html" | "head" | "body" | "meta" | "wbr" => Kind::Ignored,
        "br" => Kind::Break,
        "img" => Kind::Picture,
        _ => return None,
    })
}

/// Elements without content and without an end tag.
pub(super) fn is_void(name: &str) -> bool {
    matches!(name, "br" | "img" | "meta" | "wbr")
}

/// What a tag becomes.
#[derive(Debug, Default)]
pub(super) struct Tag {
    /// The element, its attributes and `>`, or nothing if it has no effect.
    pub(super) open: String,
    pub(super) name: &'static str,
    pub(super) format: Format,
    /// Its text isn't shown.
    pub(super) hidden: bool,
    pub(super) inside: Around,
}

/// What holds at a place because of all the elements around it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Around {
    pub(super) colors: Colors,
    /// The size of the text in pixels.
    pub(super) size: f64,
    /// How far blocks are moved in from the sides, in pixels.
    indent: f64,
}

impl Default for Around {
    fn default() -> Self {
        Self {
            colors: Colors::default(),
            size: 16.0,
            indent: 0.0,
        }
    }
}

/// The formatting that one element sets. `None`: as around it.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Format {
    pub(super) link: Option<Arc<str>>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) underline: bool,
    pub(super) strike: bool,
    pub(super) code: bool,
    /// `sub` or `super`.
    pub(super) raised: Option<&'static str>,
    pub(super) small: bool,
    /// White space is kept as it is.
    pub(super) keeps_space: Option<bool>,
}

/// Text outside of this range, in pixels, can hardly be read.
const SIZES: std::ops::RangeInclusive<f64> = 6.0..=100.0;
/// The factor between two sizes of text.
const SMALLER: f64 = 1.2;
/// The most space around one block, and from the sides altogether.
const MAX_MARGIN: f64 = 100.0;
const MAX_INDENT: f64 = 240.0;

const NAMES: &[&str] = &[
    "a",
    "b",
    "blockquote",
    "cite",
    "code",
    "dd",
    "del",
    "div",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "i",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "s",
    "samp",
    "small",
    "span",
    "strong",
    "sub",
    "sup",
    "u",
    "ul",
    "var",
];

#[cfg(test)]
pub(super) fn is_known(name: &str) -> bool {
    NAMES.contains(&name)
}

/// The tag of an element as it may be pasted at a place. The values are
/// decoded. `is_left_out`: it is only looked at.
pub(super) fn tag(
    name: &str,
    attributes: &[(String, String)],
    around: Around,
    is_left_out: bool,
) -> Tag {
    let address = attributes.iter().find(|(name, _)| name == "href");
    let address = address.and_then(|(_, value)| address_of(value.trim()));
    let new_name = match name {
        "address" | "article" | "aside" | "footer" | "header" | "main" | "nav" | "section" => "div",
        "abbr" | "bdi" | "big" | "data" | "font" | "label" | "time" => "span",
        "strike" => "s",
        "tt" => "code",
        // Its words are kept, but don't look like a link any more.
        "a" if address.is_none() => "",
        "small" | "sub" | "sup" if around.size / SMALLER < *SIZES.start() => "",
        // Browsers make them so much larger than what is around them.
        "h1" if around.size * 2.0 > *SIZES.end() => "div",
        "h2" | "h3" if around.size * 1.5 > *SIZES.end() => "div",
        other => other,
    };
    // Only names from this list get into the output.
    let new_name = NAMES.iter().copied().find(|known| *known == new_name);
    let mut tag = Tag {
        name: new_name.unwrap_or_default(),
        format: new_name.map(of_element).unwrap_or_default(),
        inside: around,
        ..Tag::default()
    };
    let mut kept = String::new();
    let mut keep = |name: &str, value: &str| {
        kept.push_str(&format!(" {name}=\"{}\"", escape_attribute(value)));
    };
    let mut style = String::new();
    for (attribute, value) in attributes {
        let value = value.trim();
        match (tag.name, attribute.as_str()) {
            ("ol", "start") | ("li", "value") if is_number(value) => keep(attribute, value),
            ("ol", "type") if matches!(value, "1" | "a" | "A" | "i" | "I") => keep("type", value),
            // Quill, and with it Slack: every list is an `ol` there.
            ("li", "data-list")
                if matches!(value, "bullet" | "ordered" | "checked" | "unchecked") =>
            {
                keep("data-list", value);
            }
            (_, "class") => {
                let known = value.split_whitespace().find(|class| {
                    let indent = class.strip_prefix("ql-indent-");
                    indent.is_some_and(|depth| depth.len() == 1 && is_number(depth))
                });
                if let Some(class) = known {
                    keep("class", class);
                }
            }
            // The result may be in a language that runs the other way.
            (_, "dir") => keep("dir", "auto"),
            (_, "hidden") => tag.hidden = true,
            (_, "color") if name == "font" => style.push_str(&format!(";color:{value}")),
            (_, "face") if name == "font" => style.push_str(&format!(";font-family:{value}")),
            (_, "style") => style.push_str(&format!(";{value}")),
            _ => {}
        }
    }
    if let Some(address) = address.filter(|_| tag.name == "a") {
        keep("href", address);
        tag.format.link = (!is_left_out).then(|| address.into());
    }
    let style = clean_style(&style, &mut tag, is_left_out);
    if !style.is_empty() {
        kept.push_str(&format!(" style=\"{}\"", escape_attribute(&style)));
    }
    if tag.name.is_empty() || tag.name == "span" && kept.is_empty() {
        tag.format = Format::default();
        tag.inside = Around {
            colors: tag.inside.colors,
            ..around
        };
    } else {
        tag.open = format!("<{}{kept}>", tag.name);
    }
    tag
}

fn of_element(name: &str) -> Format {
    let mut format = Format::default();
    match name {
        "b" | "strong" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => format.bold = Some(true),
        "i" | "em" | "cite" | "var" => format.italic = Some(true),
        "u" | "ins" => format.underline = true,
        "s" | "del" => format.strike = true,
        "code" | "kbd" | "samp" => format.code = true,
        "sub" => format.raised = Some("sub"),
        "sup" => format.raised = Some("super"),
        "small" => format.small = true,
        "pre" => format.keeps_space = Some(true),
        _ => {}
    }
    format
}

/// Whether a browser reads an element at another place than inside of
/// `ancestors`, the innermost first. It ends a `p` in front of every block,
/// for example.
pub(super) fn is_moved(name: &str, ancestors: &[&str]) -> bool {
    let is_block = |name: &str| kind(name) == Some(Kind::Block);
    if !is_block(name) {
        return name == "a" && ancestors.contains(&"a");
    }
    let is_heading = |name: &str| matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6");
    let ends_heading = is_heading(name) && ancestors.first().is_some_and(|name| is_heading(name));
    let items: &[&str] = match name {
        "li" => &["li"],
        "dt" | "dd" => &["dt", "dd"],
        _ => &[],
    };
    // A list or a quote between the two keeps them apart.
    let ends_item = ancestors
        .iter()
        .take_while(|name| items.contains(name) || !is_block(name) || matches!(**name, "div" | "p"))
        .any(|name| items.contains(name));
    ancestors.contains(&"p") || ends_heading || ends_item
}

fn is_number(value: &str) -> bool {
    (1..=4).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

/// The address of a link, if it only leads somewhere. `javascript:` and
/// `data:` do more, and what is relative to the page leads nowhere outside
/// of it.
fn address_of(value: &str) -> Option<&str> {
    // A browser ignores line breaks and tabs, also in "java\nscript:".
    let is_clean = !value.contains(|c: char| c.is_control() || c.is_whitespace());
    let scheme = value.split_once(':')?.0.to_ascii_lowercase();
    let known = matches!(scheme.as_str(), "http" | "https" | "mailto" | "tel");
    (is_clean && known && value.len() <= 4096).then_some(value)
}

/// The declarations that may be pasted. Whatever they mean is noted in
/// `tag`.
fn clean_style(style: &str, tag: &mut Tag, is_left_out: bool) -> String {
    let mut kept: Vec<(&str, String)> = Vec::new();
    let mut text = None;
    let (mut background, mut picture) = (Paint::Same, Paint::Same);
    let around = tag.inside;
    if matches!(tag.name, "small" | "sub" | "sup") {
        tag.inside.size /= SMALLER;
    }
    for declaration in declarations(style) {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim().to_ascii_lowercase();
        let value = value.trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim();
        let lower = value.to_ascii_lowercase();
        tag.hidden |= hides(&property, &lower);
        match property.as_str() {
            "color" => text = Some(Paint::read(&lower)),
            "background-color" => background = Paint::read_background(&lower),
            "background" => {
                background = Paint::read_background(&lower);
                picture = Paint::Same;
            }
            "background-image" if matches!(lower.as_str(), "none" | "initial") => {
                picture = Paint::Same;
            }
            "background-image" => picture = Paint::Unknown,
            _ => {
                if let Some((property, value)) = declared(&property, value, &lower, tag, around) {
                    // The last one counts.
                    kept.retain(|(earlier, _)| *earlier != property);
                    kept.push((property, value));
                }
            }
        }
    }
    if picture == Paint::Unknown {
        background = Paint::Unknown;
    }
    let role = match tag.name {
        _ if is_left_out => Role::LeftOut,
        "" => Role::LeftOut,
        "a" => Role::Link,
        "mark" => Role::Mark,
        _ => Role::Usual,
    };
    let (inside, colors) = around.colors.inside(role, text, background);
    tag.inside.colors = inside;
    kept.extend(colors);
    let kept = kept.iter().map(|(name, value)| format!("{name}: {value};"));
    kept.collect::<Vec<_>>().join(" ")
}

/// Split at the semicolons that aren't in quotes.
fn declarations(style: &str) -> impl Iterator<Item = &str> {
    let mut quote = None;
    style.split(move |c| match (quote, c) {
        (None, '"' | '\'') => {
            quote = Some(c);
            false
        }
        (Some(open), _) if open == c => {
            quote = None;
            false
        }
        (None, ';') => true,
        _ => false,
    })
}

/// Ways to have a text on a page that nobody sees, whatever else is left
/// out. Colors, sizes and places aren't among them: those that hide a text
/// aren't pasted.
fn hides(property: &str, value: &str) -> bool {
    match property {
        "display" => value == "none",
        "visibility" => matches!(value, "hidden" | "collapse"),
        "opacity" => number(value)
            .is_some_and(|(opacity, unit)| opacity < if unit == "%" { 10.0 } else { 0.1 }),
        "clip" | "clip-path" => !matches!(value, "auto" | "none"),
        _ => false,
    }
}

/// A number and its unit.
fn number(value: &str) -> Option<(f64, &str)> {
    let end = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(end);
    Some((number.parse().ok()?, unit))
}

/// A length in pixels.
fn pixels(value: &str, font_size: f64) -> Option<f64> {
    let (number, unit) = number(value)?;
    let factor = match unit {
        "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "pc" => 16.0,
        "em" => font_size,
        "rem" => Around::default().size,
        "" if number == 0.0 => 1.0,
        _ => return None,
    };
    Some(number * factor)
}

fn font_size(value: &str, around: f64) -> Option<f64> {
    Some(match value {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "smaller" => around / SMALLER,
        "larger" => around * SMALLER,
        _ => match number(value)? {
            (percent, "%") => around * percent / 100.0,
            _ => pixels(value, around)?,
        },
    })
}

/// The declaration as it is pasted, if its property is on the list and its
/// value has the expected form. `lower` is the value in small letters.
fn declared(
    property: &str,
    value: &str,
    lower: &str,
    tag: &mut Tag,
    around: Around,
) -> Option<(&'static str, String)> {
    let format = &mut tag.format;
    let same = || lower.to_string();
    Some(match property {
        "font-weight" => {
            format.bold = Some(match lower {
                "bold" | "bolder" => true,
                "normal" | "lighter" => false,
                _ if is_number(lower) => lower.parse::<u16>().ok()? >= 600,
                _ => return None,
            });
            ("font-weight", same())
        }
        "font-style" => {
            format.italic = Some(match lower {
                "italic" | "oblique" => true,
                "normal" => false,
                _ => return None,
            });
            ("font-style", same())
        }
        "text-decoration" | "text-decoration-line" => {
            let has = |line: &str| lower.split_whitespace().any(|word| word == line);
            let lines = ["none", "underline", "line-through"];
            let lines: Vec<&str> = lines.into_iter().filter(|line| has(line)).collect();
            if lines.is_empty() {
                return None;
            }
            format.underline = has("underline");
            format.strike = has("line-through");
            ("text-decoration", lines.join(" "))
        }
        "vertical-align" => {
            format.raised = match lower {
                "sub" => Some("sub"),
                "super" => Some("super"),
                _ => return None,
            };
            ("vertical-align", same())
        }
        "font-family" => {
            let is_name = |c: char| c.is_alphanumeric() || " ,-_'\"".contains(c);
            let quotes = |quote| value.matches(quote).count() % 2 == 0;
            if value.is_empty()
                || value.len() > 400
                || !value.chars().all(is_name)
                || !quotes('"')
                || !quotes('\'')
            {
                return None;
            }
            let fixed = ["mono", "courier", "consolas", "menlo"];
            format.code = fixed.iter().any(|name| lower.contains(name));
            ("font-family", value.to_string())
        }
        "font-size" => {
            let size = font_size(lower, around.size).filter(|size| SIZES.contains(size))?;
            tag.inside.size = size;
            ("font-size", same())
        }
        "white-space" => {
            format.keeps_space = Some(match lower {
                "pre" | "pre-wrap" | "break-spaces" => true,
                "normal" | "nowrap" => false,
                _ => return None,
            });
            let value = lower.replace("nowrap", "normal");
            ("white-space", value)
        }
        // Left and right depend on the language.
        "text-align" if matches!(lower, "center" | "justify") => ("text-align", same()),
        "list-style-type" => {
            let styles = [
                "none",
                "disc",
                "circle",
                "square",
                "decimal",
                "lower-alpha",
                "upper-alpha",
                "lower-latin",
                "upper-latin",
                "lower-roman",
                "upper-roman",
            ];
            if !styles.contains(&lower) {
                return None;
            }
            ("list-style-type", same())
        }
        "line-height" => {
            let factor = match number(lower)? {
                (factor, "" | "em") => factor,
                (percent, "%") => percent / 100.0,
                _ => return None,
            };
            if !(0.9..=3.0).contains(&factor) {
                return None;
            }
            // With a unit it is a length for all that is inside.
            ("line-height", factor.to_string())
        }
        "margin" | "margin-top" | "margin-bottom" | "margin-left" | "margin-right"
            if kind(tag.name) == Some(Kind::Block) =>
        {
            let size = |value| pixels(value, around.size);
            let sizes = lower.split_whitespace().map(size);
            let sizes = sizes.collect::<Option<Vec<f64>>>()?;
            let sideways = match (property, &sizes[..]) {
                ("margin-top" | "margin-bottom", [_]) => 0.0,
                ("margin-left" | "margin-right", [side]) => *side,
                ("margin", [all]) => 2.0 * all,
                ("margin", [_, side] | [_, side, _]) => 2.0 * side,
                ("margin", [_, right, _, left]) => right + left,
                _ => return None,
            };
            let is_small = |size: &f64| (0.0..=MAX_MARGIN).contains(size);
            if !sizes.iter().all(is_small) || tag.inside.indent + sideways > MAX_INDENT {
                return None;
            }
            tag.inside.indent += sideways;
            let names = [
                "margin",
                "margin-top",
                "margin-bottom",
                "margin-left",
                "margin-right",
            ];
            (names.into_iter().find(|name| *name == property)?, same())
        }
        _ => return None,
    })
}

pub(super) fn escape_attribute(value: &str) -> String {
    escape(value).replace('"', "&quot;")
}

pub(super) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\u{a0}', "&nbsp;")
}
