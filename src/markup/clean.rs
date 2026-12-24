//! What may be pasted: a short list of elements, attributes and styles.
//! Everything else is left out, so nothing that runs, loads something or
//! hides text gets from the copied HTML into the paste.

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
#[derive(Debug, Default, PartialEq)]
pub(super) struct Tag {
    /// The element, its attributes and `>`, or nothing if it has no effect.
    pub(super) open: String,
    pub(super) name: &'static str,
    pub(super) format: Format,
    /// Its text isn't shown.
    pub(super) hidden: bool,
}

/// The formatting that one element sets. `None`: as around it.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Format {
    pub(super) link: Option<String>,
    pub(super) bold: Option<bool>,
    pub(super) italic: Option<bool>,
    pub(super) underline: bool,
    pub(super) strike: bool,
    pub(super) code: bool,
    /// `sub` or `super`.
    pub(super) raised: Option<&'static str>,
    pub(super) small: bool,
    pub(super) color: Option<Color>,
    pub(super) background: Option<Color>,
    /// White space is kept as it is.
    pub(super) keeps_space: Option<bool>,
}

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

/// The tag of an element with [`Kind::Block`] or [`Kind::Inline`] as it may
/// be pasted. The values are decoded.
pub(super) fn tag(name: &str, attributes: &[(String, String)]) -> Tag {
    let new_name = match name {
        "address" | "article" | "aside" | "footer" | "header" | "main" | "nav" | "section" => "div",
        "abbr" | "bdi" | "big" | "data" | "font" | "label" | "time" => "span",
        "strike" => "s",
        "tt" => "code",
        other => other,
    };
    // Only names from this list get into the output.
    let Some(new_name) = NAMES.iter().copied().find(|known| *known == new_name) else {
        return Tag::default();
    };
    let mut tag = Tag {
        name: new_name,
        format: of_element(name),
        ..Tag::default()
    };
    let mut kept = String::new();
    let mut keep = |name: &str, value: &str| {
        kept.push_str(&format!(" {name}=\"{}\"", escape_attribute(value)));
    };
    let mut style = String::new();
    for (attribute, value) in attributes {
        let value = value.trim();
        match (new_name, attribute.as_str()) {
            ("a", "href") => {
                if let Some(address) = address(value) {
                    keep("href", address);
                    tag.format.link = Some(address.to_string());
                }
            }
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
    let style = clean_style(&style, &mut tag);
    if !style.is_empty() {
        kept.push_str(&format!(" style=\"{}\"", escape_attribute(&style)));
    }
    let without_effect = match new_name {
        "a" => tag.format.link.is_none(),
        "span" => kept.is_empty(),
        _ => false,
    };
    if !without_effect {
        tag.open = format!("<{new_name}{kept}>");
    }
    tag
}

fn of_element(name: &str) -> Format {
    let mut format = Format::default();
    match name {
        "b" | "strong" => format.bold = Some(true),
        "i" | "em" | "cite" | "var" => format.italic = Some(true),
        "u" | "ins" => format.underline = true,
        "s" | "strike" | "del" => format.strike = true,
        "code" | "kbd" | "samp" | "tt" => format.code = true,
        "sub" => format.raised = Some("sub"),
        "sup" => format.raised = Some("super"),
        "small" => format.small = true,
        "mark" => format.background = Some(Color::Named("mark".into())),
        "pre" => format.keeps_space = Some(true),
        _ => {}
    }
    format
}

fn is_number(value: &str) -> bool {
    (1..=4).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

/// The address of a link, if it only leads somewhere. `javascript:` and
/// `data:` do more, and what is relative to the page leads nowhere outside
/// of it.
fn address(value: &str) -> Option<&str> {
    // A browser ignores line breaks and tabs, also in "java\nscript:".
    let is_clean = !value.contains(|c: char| c.is_control() || c.is_whitespace());
    let scheme = value.split_once(':')?.0.to_ascii_lowercase();
    let known = matches!(scheme.as_str(), "http" | "https" | "mailto" | "tel");
    (is_clean && known && value.len() <= 4096).then_some(value)
}

/// The declarations that may be pasted. Whatever they mean is noted in
/// `tag`.
fn clean_style(style: &str, tag: &mut Tag) -> String {
    let mut kept: Vec<(&str, String)> = Vec::new();
    for declaration in declarations(style) {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim().to_ascii_lowercase();
        let value = value.trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim();
        let lower = value.to_ascii_lowercase();
        if hides(&property, &lower) {
            tag.hidden = true;
        }
        if let Some((property, value)) = declared(&property, value, &lower, tag) {
            // The last one counts.
            kept.retain(|(earlier, _)| *earlier != property);
            kept.push((property, value));
        }
    }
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

/// Ways to have a text on a page that nobody sees.
fn hides(property: &str, value: &str) -> bool {
    match property {
        "display" => value == "none",
        "visibility" => matches!(value, "hidden" | "collapse"),
        "opacity" => number(value)
            .is_some_and(|(opacity, unit)| opacity < if unit == "%" { 10.0 } else { 0.1 }),
        "font-size" => number(value).is_some_and(|(size, unit)| match unit {
            "%" => size < 15.0,
            "em" | "rem" => size < 0.15,
            _ => size < 2.0,
        }),
        "position" => matches!(value, "absolute" | "fixed"),
        "clip" | "clip-path" => !matches!(value, "auto" | "none"),
        "width" | "height" | "max-width" | "max-height" => {
            number(value).is_some_and(|(size, unit)| size < 2.0 && matches!(unit, "" | "px" | "pt"))
        }
        "text-indent" => number(value).is_some_and(|(indent, _)| indent.abs() > 500.0),
        "color" | "-webkit-text-fill-color" => {
            matches!(Color::read(value), Some(Color::Transparent))
        }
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

/// The declaration as it is pasted, if its property is on the list and its
/// value has the expected form. `lower` is the value in small letters.
fn declared(
    property: &str,
    value: &str,
    lower: &str,
    tag: &mut Tag,
) -> Option<(&'static str, String)> {
    let format = &mut tag.format;
    let same = || lower.to_string();
    let is_length = |value: &str, units: &[&str]| {
        let in_range = |size| (0.0..=400.0).contains(&size);
        number(value).is_some_and(|(size, unit)| in_range(size) && units.contains(&unit))
    };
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
        "color" => {
            let color = Color::read(lower).filter(|color| *color != Color::Transparent)?;
            format.color = Some(color);
            ("color", same())
        }
        "background-color" | "background" => {
            let color = Color::read(lower).filter(|color| *color != Color::Transparent)?;
            format.background = Some(color);
            ("background-color", same())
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
            let words = [
                "xx-small",
                "x-small",
                "small",
                "medium",
                "large",
                "x-large",
                "xx-large",
                "xxx-large",
                "smaller",
                "larger",
            ];
            if !words.contains(&lower) && !is_length(lower, &["px", "pt", "em", "rem", "%"]) {
                return None;
            }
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
        "line-height" if is_length(lower, &["", "px", "pt", "em", "%"]) => ("line-height", same()),
        "margin" | "margin-top" | "margin-bottom" | "margin-left" | "margin-right" => {
            let mut sizes = lower.split_whitespace();
            if lower.is_empty()
                || sizes.clone().count() > 4
                || !sizes.all(|size| is_length(size, &["", "px", "pt", "em", "rem"]))
            {
                return None;
            }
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

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Color {
    Transparent,
    Rgb([u8; 3]),
    /// Compared by name only.
    Named(String),
}

impl Color {
    /// `None`: no color, or one that follows from somewhere else.
    fn read(value: &str) -> Option<Self> {
        if let Some(hex) = value.strip_prefix('#') {
            return Self::from_hex(hex);
        }
        if let Some((function, arguments)) = value.split_once('(') {
            return Self::from_function(function, arguments.strip_suffix(')')?);
        }
        let is_name =
            (3..=20).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_lowercase());
        Some(match value {
            "transparent" => Self::Transparent,
            "black" => Self::Rgb([0; 3]),
            "white" => Self::Rgb([255; 3]),
            "gray" | "grey" => Self::Rgb([128; 3]),
            "initial" | "inherit" | "unset" | "revert" | "currentcolor" | "none" | "windowtext"
            | "window" | "canvas" | "canvastext" => return None,
            _ if is_name => Self::Named(value.to_string()),
            _ => return None,
        })
    }

    fn from_hex(hex: &str) -> Option<Self> {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let digit = |at: usize| u8::from_str_radix(&hex[at..=at], 16).ok();
        let parts: Vec<u8> = match hex.len() {
            3 | 4 => (0..hex.len()).map(|at| Some(digit(at)? * 17)).collect(),
            6 | 8 => (0..hex.len() / 2)
                .map(|at| Some(digit(2 * at)? * 16 + digit(2 * at + 1)?))
                .collect::<Option<_>>(),
            _ => None,
        }?;
        Some(match parts[..] {
            [_, _, _, alpha] if alpha < 26 => Self::Transparent,
            _ => Self::Rgb([parts[0], parts[1], parts[2]]),
        })
    }

    fn from_function(function: &str, arguments: &str) -> Option<Self> {
        let parts: Vec<(f64, &str)> = arguments
            .split(|c: char| matches!(c, ',' | '/') || c.is_ascii_whitespace())
            .filter(|part| !part.is_empty())
            .map(number)
            .collect::<Option<_>>()?;
        let is_known = |(n, unit): &(f64, &str)| n.is_finite() && matches!(*unit, "" | "%" | "deg");
        if !matches!(parts.len(), 3 | 4) || !parts.iter().all(is_known) {
            return None;
        }
        if let Some((alpha, unit)) = parts.get(3) {
            if *alpha < if *unit == "%" { 10.0 } else { 0.1 } {
                return Some(Self::Transparent);
            }
        }
        match function.trim() {
            "rgb" | "rgba" if parts[..3].iter().all(|(_, unit)| unit.is_empty()) => Some(
                Self::Rgb([parts[0].0, parts[1].0, parts[2].0].map(|n| n as u8)),
            ),
            "hsl" | "hsla" => Some(Self::Named(arguments.split_whitespace().collect())),
            _ => None,
        }
    }

    /// Black, white or gray, or so dark that a design uses it for black.
    pub(super) fn is_usual(&self) -> bool {
        let Self::Rgb(parts) = self else {
            return false;
        };
        let max = parts.iter().max().copied().unwrap_or_default();
        let min = parts.iter().min().copied().unwrap_or_default();
        max - min <= 24 || max <= 80
    }

    /// White or nearly so.
    pub(super) fn is_white(&self) -> bool {
        matches!(self, Self::Rgb(parts) if parts.iter().all(|part| *part >= 0xf8))
    }

    pub(super) fn is_dark(&self) -> bool {
        matches!(self, Self::Rgb(parts) if parts.iter().all(|part| *part < 0x80))
    }

    /// Whether text in one of the two can't be told from the other.
    pub(super) fn is_like(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Rgb(a), Self::Rgb(b)) => a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) < 12),
            _ => self == other,
        }
    }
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
