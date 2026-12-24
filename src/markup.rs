//! What copied HTML says about a selection.

mod clean;
mod color;
mod links;
mod template;

pub use template::{parse, says_something, Template};

/// Whether replacing this selection with text would delete something that
/// isn't text: a picture, a table, a form control.
///
/// `html` is what came with the copy, if anything did. Plain text alone
/// shows only the placeholder that some apps put where an object stands.
pub fn loses_content(text: &str, html: Option<&str>) -> bool {
    let is_placeholder = |c: char| {
        matches!(
            c,
            // The end of a table cell in Word.
            '\u{7}'
            // Marks around notes; RichEdit has them around table rows.
            | '\u{fff9}'
                ..='\u{fffb}'
            // An object.
            | '\u{fffc}'
        )
    };
    text.contains(is_placeholder) || html.is_some_and(html_has_objects)
}

const OBJECTS: &[&str] = &[
    "audio", "button", "canvas", "embed", "hr", "iframe", "input", "meter", "object", "picture",
    "progress", "select", "svg", "table", "textarea", "video",
];

/// Elements that apps copy as plain text with an empty line after them.
const PARAGRAPHS: &[&str] = &["blockquote", "h1", "h2", "h3", "h4", "h5", "h6", "p"];

/// Whether an empty line at the end of the copied text may stand for the
/// space after a paragraph. In code editors and in Gmail, which have only
/// `div` and `br`, the user has selected it.
pub fn has_paragraphs(html: &str) -> bool {
    html.split('<').skip(1).any(|tag| {
        let name = tag.split(|c: char| !c.is_ascii_alphanumeric()).next();
        name.is_some_and(|name| PARAGRAPHS.iter().any(|p| p.eq_ignore_ascii_case(name)))
    })
}

/// Elements whose content is not markup.
const RAW_TEXT: &[&str] = &["script", "style", "title"];

/// Markup that breaks off may hide anything, so it counts as an object.
fn html_has_objects(html: &str) -> bool {
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            let Some((_, after)) = comment.split_once("-->") else {
                return true;
            };
            rest = after;
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            // An end tag, or a "<" in the text.
            continue;
        }
        let name_len = rest
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(rest.len());
        let name = rest[..name_len].to_ascii_lowercase();
        if OBJECTS.contains(&name.as_str()) {
            return true;
        }
        let Some((attributes, after)) = attributes(&rest[name_len..]) else {
            return true;
        };
        if name == "img" {
            let alt = attributes
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("alt"));
            if !alt.is_some_and(|(_, alt)| is_emoji(alt)) {
                return true;
            }
        }
        rest = after;
        if RAW_TEXT.contains(&name.as_str()) {
            let end = rest.match_indices("</").find(|&(at, _)| {
                rest.as_bytes()[at + 2..]
                    .get(..name.len())
                    .is_some_and(|end| end.eq_ignore_ascii_case(name.as_bytes()))
            });
            let Some((end, _)) = end else {
                return true;
            };
            rest = &rest[end..];
        }
    }
    false
}

/// The attributes of the tag whose name ends where `tag` starts, and what
/// follows the tag. `None`: it never ends.
fn attributes(tag: &str) -> Option<(Vec<(&str, &str)>, &str)> {
    let is_space = |c: char| c.is_ascii_whitespace();
    let mut attributes = Vec::new();
    let mut rest = tag;
    loop {
        rest = rest.trim_start_matches(|c| is_space(c) || c == '/');
        if let Some(after) = rest.strip_prefix('>') {
            return Some((attributes, after));
        }
        // The first character belongs to the name, whatever it is.
        let first = rest.chars().next()?.len_utf8();
        let name_len = rest[first..]
            .find(|c| is_space(c) || matches!(c, '=' | '>' | '/'))
            .map(|at| first + at)?;
        let name = &rest[..name_len];
        rest = rest[name_len..].trim_start_matches(is_space);
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start_matches(is_space);
            (value, rest) = match after.chars().next()? {
                quote @ ('"' | '\'') => after[1..].split_once(quote)?,
                _ => after.split_at(after.find(|c| is_space(c) || c == '>')?),
            };
        }
        attributes.push((name, value));
    }
}

/// Whether `text` consists of emoji only. Pages that draw emoji as
/// pictures put the character itself into `alt`.
fn is_emoji(text: &str) -> bool {
    // Parts that only modify or join the emoji next to them.
    let joins = |c| {
        matches!(
            c,
            '\u{200d}' | '\u{fe0e}' | '\u{fe0f}' | '\u{20e3}' | '\u{e0020}'..='\u{e007f}'
        )
    };
    let keycap = text.contains('\u{20e3}');
    let is_part = |c| {
        joins(c) || is_pictograph(c) || (keycap && (c.is_ascii_digit() || matches!(c, '#' | '*')))
    };
    text.chars().all(is_part) && (keycap || text.chars().any(is_pictograph))
}

/// Unicode's `Extended_Pictographic` blocks and the regional indicators.
/// The older symbols among them are listed block by block, so a few that
/// are no emoji (`☐`, `➔`) count too. They are characters all the same.
fn is_pictograph(c: char) -> bool {
    matches!(c,
        '\u{a9}' | '\u{ae}' | '\u{203c}' | '\u{2049}' | '\u{2122}' | '\u{2139}'
        | '\u{2194}'..='\u{21aa}'
        | '\u{231a}'..='\u{23ff}'
        | '\u{24c2}'
        | '\u{25aa}'..='\u{25fe}'
        | '\u{2600}'..='\u{27bf}'
        | '\u{2934}' | '\u{2935}'
        | '\u{2b05}'..='\u{2b55}'
        | '\u{3030}' | '\u{303d}' | '\u{3297}' | '\u{3299}'
        | '\u{1f000}'..='\u{1faff}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_ordinary_formatting_lose_nothing() {
        for html in [
            "",
            "Guten Morgen",
            "<meta charset='utf-8'><b>Guten</b> <a href=\"https://x.example/?a=<img>\">Tag</a>",
            "<ul><li>eins</li><li>zwei</li></ul><p>a<br>b</p>",
            "<!--StartFragment--><span style=\"color:red\">a &lt;table&gt;</span><!--EndFragment-->",
            "<!-- <table> --><i>x</i>",
            "<style>table { x: y } /* <img> */</style><b>x</b>",
            "1 < 2 <3 img, <br>",
            "<tablet>a</tablet>",
        ] {
            assert!(!loses_content("x", Some(html)), "{html}");
        }
        assert!(!loses_content("Guten Morgen", None));
    }

    #[test]
    fn every_object_counts() {
        for name in OBJECTS {
            let html = format!("<p>a <{name}> b</p>");
            assert!(loses_content("a b", Some(&html)), "{html}");
            let html = format!("a<{} class='x'/>b", name.to_uppercase());
            assert!(loses_content("a b", Some(&html)), "{html}");
        }
        for html in [
            "<img src=\"a.png\">",
            "<IMG SRC=a.png ALT=>",
            "<img alt=\"Diagram\" src='b'>",
            "1 < 2 <img src=x>",
            "x <3 y <img src=x>",
            "<style></style><img>",
            // Breaks off.
            "<b>x</b><img",
            "<!-- <img src=x>",
            "<style>a<img>",
            "<img alt=\"😀 src=x>",
            "<b title='x>y",
        ] {
            assert!(loses_content("x", Some(html)), "{html}");
        }
    }

    #[test]
    fn only_paragraphs_come_with_empty_lines_of_their_own() {
        for html in [
            "<p>a</p>",
            "<meta charset='utf-8'><P class=MsoNormal>a",
            "<p></p><p style=\"margin:0\">a</p>",
            "<h2>a</h2>",
            "<blockquote>a</blockquote>",
        ] {
            assert!(has_paragraphs(html), "{html}");
        }
        for html in [
            "",
            "<b>a</b>",
            "<pre>a\n\n</pre>",
            "<picture>",
            "a &lt;p&gt; <",
            "<header>a</header><hr>",
            // VS Code, Monaco.
            "<meta charset='utf-8'><div style=\"color: #000;white-space: pre;\"><div><span>a &lt;p&gt;</span></div><br></div>",
            // Gmail.
            "<div>a</div><div><br></div>",
        ] {
            assert!(!has_paragraphs(html), "{html}");
        }
    }

    #[test]
    fn an_object_placeholder_in_the_text_counts_without_html() {
        assert!(loses_content("a \u{fffc} b", None));
        assert!(loses_content("\u{fff9}\ra\u{7}b\u{7}\u{fffb}\r", None));
        for mark in ['\u{7}', '\u{fff9}', '\u{fffa}', '\u{fffb}'] {
            assert!(loses_content(&format!("a{mark}b"), None), "{mark:?}");
        }
        assert!(!loses_content("a\tb\u{fffd}c\u{b}d", None));
        assert!(loses_content("\u{fffc}", Some("<b>x</b>")));
    }

    #[test]
    fn a_picture_of_an_emoji_is_text() {
        for alt in ["😀", "👩‍👩‍👧", "👍🏽", "🇩🇪", "❤️", "1️⃣", "#️⃣", "🏴󠁧󠁢󠁥󠁮󠁧󠁿", "☎"]
        {
            let html = format!("<b>Hi <img src=x.png class=\"e\" alt=\"{alt}\"/></b>");
            assert!(!loses_content("Hi", Some(&html)), "{alt}");
        }
        for alt in ["", ":smile:", "😀 smile", "1", "\u{200d}", "a\u{20e3}"] {
            let html = format!("<img alt='{alt}'>");
            assert!(loses_content("Hi", Some(&html)), "{alt:?}");
        }
    }

    #[test]
    fn an_alt_inside_another_value_is_not_the_alt() {
        assert!(loses_content(
            "x",
            Some("<img title='alt=\"😀\"' src=a.png>")
        ));
        assert!(!loses_content(
            "x",
            Some("<img title='>' data-alt=\"Diagram\" alt = '😀'>")
        ));
    }
}
