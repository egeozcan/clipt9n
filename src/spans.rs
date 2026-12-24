//! Parts of a text that must come back as they are: code, addresses,
//! placeholders and tags.
//!
//! Nothing is masked before a request. The reply is compared with the
//! source, and [`crate::checks`] reports what is missing. [`repair`] puts
//! back only what can't be a translation.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::scan::{digit, is_cjk, is_unspaced, is_word, line_end, line_ranges};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpanKind {
    Fence,
    InlineCode,
    Url,
    Email,
    Placeholder,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub kind: SpanKind,
}

/// All spans in the order of the text. They don't overlap: an address
/// inside a tag or inside code belongs to whichever kind comes first in
/// [`SpanKind`].
pub fn spans(text: &str) -> Vec<Span> {
    let fences = fences(text);
    scan(text, fences.into_iter().map(|fence| fence.range))
}

/// The text with spaces instead of every span. Every byte keeps its place.
pub fn mask(text: &str) -> String {
    let mut out = unboxed(text).into_owned();
    for span in spans(&out) {
        blank(&mut out, span.range);
    }
    out
}

fn blank(text: &mut String, range: Range<usize>) {
    let spaces = " ".repeat(range.len());
    text.replace_range(range, &spaces);
}

/// A reply without the fence around all of it, if the source has none.
pub(crate) fn without_fence<'a>(reply: &'a str, source: &str) -> &'a str {
    let whole = reply.trim();
    let of_source = fences(source);
    match fences(whole).as_slice() {
        // The source's own blocks may be inside: ```` around ```.
        [fence]
            if fence.range == (0..whole.len())
                && !is_only_blocks(source)
                && fences(fence.body).len() == of_source.len() =>
        {
            fence.body
        }
        _ => reply,
    }
}

// ===================================================================
// Finding them
// ===================================================================

/// Found spans, sorted and without overlap.
#[derive(Default)]
struct Found {
    spans: Vec<Span>,
    /// Those of the kind being looked for, in the order of the text.
    fresh: Vec<Span>,
}

impl Found {
    /// Take the range unless an earlier kind has a part of it.
    fn add(&mut self, range: Range<usize>, kind: SpanKind) {
        let at = self.spans.partition_point(|s| s.range.end <= range.start);
        if self
            .spans
            .get(at)
            .is_none_or(|s| s.range.start >= range.end)
        {
            self.fresh.push(Span { range, kind });
        }
    }

    /// The next kind begins.
    fn settle(&mut self) {
        if !self.fresh.is_empty() {
            self.spans.append(&mut self.fresh);
            self.spans.sort_by_key(|span| span.range.start);
        }
    }
}

fn scan(text: &str, fences: impl Iterator<Item = Range<usize>>) -> Vec<Span> {
    let mut found = Found::default();
    for range in fences {
        found.add(range, SpanKind::Fence);
    }
    found.settle();
    if text.contains('`') {
        let mut from = 0;
        let mut gaps = Vec::new();
        for fence in &found.spans {
            gaps.push(from..fence.range.start);
            from = fence.range.end;
        }
        gaps.push(from..text.len());
        for gap in gaps {
            inline_code(text, gap, &mut found);
        }
        found.settle();
    }
    for find in [urls, emails, placeholders, tags] {
        find(text, &mut found);
        found.settle();
    }
    found.spans
}

/// A fenced code block.
struct Fence<'a> {
    range: Range<usize>,
    /// What follows the opening marks: `rust`, usually nothing.
    info: &'a str,
    /// The lines between the two marks.
    body: &'a str,
    /// The opening line and the closing marks.
    marks: [Range<usize>; 2],
}

/// The opening or closing marks of a fence and what follows them.
fn fence_marks(line: &str) -> Option<(u8, usize, &str)> {
    let mark = *line.as_bytes().first()?;
    if mark != b'`' && mark != b'~' {
        return None;
    }
    let count = line.bytes().take_while(|b| *b == mark).count();
    let rest = &line[count..];
    // "```code```" on one line is inline code.
    (count >= 3 && !(mark == b'`' && rest.contains('`'))).then_some((mark, count, rest))
}

fn fences(text: &str) -> Vec<Fence<'_>> {
    if !text.contains("```") && !text.contains("~~~") {
        return Vec::new();
    }
    let lines = line_ranges(text);
    // A fence in a list is indented, and in text from a web page with
    // spaces of any kind.
    let marks: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| {
            let whole = &text[line.clone()];
            let trimmed = whole.trim_start();
            let start = line.end - trimmed.len();
            fence_marks(trimmed).map(|(mark, count, rest)| (i, start, mark, count, rest))
        })
        .collect();
    let mut fences = Vec::new();
    // From this many marks on, no closing line is left.
    let mut unclosed = [usize::MAX; 2];
    let mut at = 0;
    while at < marks.len() {
        let (line, start, mark, count, info) = marks[at];
        let unclosed = &mut unclosed[usize::from(mark == b'~')];
        let mut rest = marks[at + 1..].iter();
        let closing = if count < *unclosed {
            rest.position(|(.., m, n, rest)| *m == mark && *n >= count && rest.trim().is_empty())
        } else {
            None
        };
        let Some(closing) = closing.map(|i| at + 1 + i) else {
            *unclosed = count.min(*unclosed);
            at += 1;
            continue;
        };
        let (last, close, _, closing_count, _) = marks[closing];
        let end = close + closing_count;
        fences.push(Fence {
            range: start..end,
            info: info.trim(),
            body: if last > line + 1 {
                &text[lines[line + 1].start..lines[last - 1].end]
            } else {
                ""
            },
            marks: [start..lines[line].end, close..end],
        });
        at = closing + 1;
    }
    fences
}

/// Info strings of fences that hold prose.
const PROSE: [&str; 8] = [
    "text",
    "txt",
    "plain",
    "plaintext",
    "markdown",
    "md",
    "email",
    "mail",
];

impl Fence<'_> {
    /// The white space before it.
    fn indent<'a>(&self, text: &'a str) -> &'a str {
        let line = text[..self.range.start].rfind(['\r', '\n']);
        &text[line.map_or(0, |at| at + 1)..self.range.start]
    }

    /// `rust`, `sh`
    fn is_labelled_code(&self) -> bool {
        let label = self.info.split_whitespace().next();
        label.is_some_and(|word| !PROSE.contains(&word.to_lowercase().as_str()))
    }

    /// Whether the content has to come back unchanged. Any other fence is
    /// prose in a box, which is translated and checked like ordinary text.
    fn holds_code(&self) -> bool {
        if self.is_labelled_code() {
            return true;
        }
        let lines = line_ranges(self.body);
        let lines = lines
            .into_iter()
            .map(|line| &self.body[line])
            .filter(|line| !line.trim().is_empty());
        let (mut all, mut code) = (0, 0);
        for line in lines {
            all += 1;
            code += usize::from(looks_like_a_code_line(line));
        }
        2 * code >= all
    }
}

fn looks_like_a_code_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let indent = line[..line.len() - trimmed.len()].chars().count();
    if indent >= 2
        || trimmed.starts_with(['#', '$'])
        || trimmed.starts_with("//")
        || line.contains(['{', '}', '<', '>', '=', ';', '$', '\\', '|', '`'])
        || ["()", "::", "--"].iter().any(|sign| line.contains(sign))
    {
        return true;
    }
    // a/b, a_b, a.b(
    let chars: Vec<char> = line.chars().collect();
    chars.windows(3).enumerate().any(|(i, w)| {
        is_word(w[0])
            && is_word(w[2])
            && match w[1] {
                '/' | '_' => true,
                '.' => chars[i + 2..].iter().find(|c| !is_word(**c)) == Some(&'('),
                _ => false,
            }
    })
}

/// The text without the marks of fences that hold prose, so that their
/// content is looked at like any other. Every byte keeps its place.
fn unboxed(text: &str) -> std::borrow::Cow<'_, str> {
    let mut out = None;
    for fence in fences(text).iter().filter(|fence| !fence.holds_code()) {
        let out = out.get_or_insert_with(|| text.to_string());
        for mark in &fence.marks {
            blank(out, mark.clone());
        }
    }
    out.map_or(text.into(), Into::into)
}

/// `` `…` `` with any number of marks, in one paragraph.
fn inline_code(text: &str, within: Range<usize>, found: &mut Found) {
    let bytes = &text.as_bytes()[..within.end];
    let run = |at: usize| bytes[at..].iter().take_while(|b| **b == b'`').count();
    let mut at = within.start;
    while let Some(offset) = bytes[at..].iter().position(|b| *b == b'`') {
        let start = at + offset;
        let marks = run(start);
        at = start + marks;
        let mut i = at;
        while i < bytes.len() {
            if bytes[i] == b'`' {
                let n = run(i);
                i += n;
                if n == marks {
                    found.add(start..i, SpanKind::InlineCode);
                    at = i;
                    break;
                }
            } else if starts_blank_line(&bytes[i..]) {
                break;
            } else {
                i += 1;
            }
        }
    }
}

/// A line end that is followed by an empty line.
fn starts_blank_line(bytes: &[u8]) -> bool {
    let first = line_end(bytes);
    let rest = &bytes[first..];
    let blanks = rest
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    first > 0 && line_end(&rest[blanks..]) > 0
}

/// `scheme://…` and `www.name.tld…`.
fn urls(text: &str, found: &mut Found) {
    let bytes = text.as_bytes();
    let mut from = 0;
    let mut at = 0;
    while at < bytes.len() {
        let (start, body) = if bytes[at..].starts_with(b"://") {
            match scheme_start(bytes, from, at) {
                Some(start) => (start, at + 3),
                None => {
                    at += 3;
                    continue;
                }
            }
        } else if bytes[at..].starts_with(b"www.") && has_two_labels(&text[at + 4..]) {
            (at, at + 4)
        } else {
            at += 1;
            continue;
        };
        let end = body + url_length(&text[body..]);
        if end > body {
            found.add(start..end, SpanKind::Url);
        }
        from = end;
        at = end.max(at + 1);
    }
}

fn scheme_start(bytes: &[u8], from: usize, colon: usize) -> Option<usize> {
    let scheme = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-');
    let length = bytes[from..colon].iter().rev().take_while(|b| scheme(b));
    let start = colon - length.count();
    let letter = bytes[start..colon].iter().position(u8::is_ascii_alphabetic);
    letter.map(|offset| start + offset)
}

/// `example.com`, not `shop`.
fn has_two_labels(text: &str) -> bool {
    let label = text
        .find(|c: char| c.is_whitespace() || c == '.')
        .unwrap_or(text.len());
    let mut rest = text[label..].bytes();
    label > 0 && rest.next() == Some(b'.') && rest.next().is_some_and(|b| b.is_ascii_lowercase())
}

/// How far an address goes: not over white space, quotes or East Asian
/// punctuation, and without the punctuation and the endings of the
/// sentence around it.
fn url_length(text: &str) -> usize {
    const STOPS: &str = "<>|\"“”„«»‘’…–—";
    const AFTER: &[char] = &['.', ',', ';', ':', '!', '?', '\'', '*', '_'];
    let stop = |c: char| {
        c.is_whitespace()
            || STOPS.contains(c)
            || matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}')
    };
    let end = text.find(stop).unwrap_or(text.len());
    // A bracket that wasn't opened in the address is not part of it.
    let mut open = 0;
    let closed = text[..end].bytes().position(|b| {
        open += i32::from(b == b'(') - i32::from(b == b')');
        open < 0
    });
    let mut url = text[..closed.unwrap_or(end)].trim_end_matches(AFTER);
    // "https://a.example/x'e", "https://a.example's"
    if let Some((before, ending)) = url.rsplit_once('\'') {
        if ending.chars().all(char::is_alphabetic) {
            url = before;
        }
    }
    url[..without_ending(url)].trim_end_matches(AFTER).len()
}

/// Where a bare host ends if words are glued to it: `www.a.example-Seite`,
/// `www.a.example:ssa`. After a path nobody can tell.
fn without_ending(url: &str) -> usize {
    // "[::1]" has colons of its own.
    if url.contains(['/', '?', '#', '@', '[']) {
        return url.len();
    }
    let (host, port) = url.split_once(':').unwrap_or((url, ""));
    let end = domain_length(host);
    let has_port = !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit());
    if has_port && end == host.len() {
        url.len()
    } else {
        end
    }
}

/// `a.example` in `a.example-Seite`: only a top-level domain in its ASCII
/// form has a hyphen.
fn domain_length(host: &str) -> usize {
    let last = host.rfind('.').map_or(host.len(), |dot| dot + 1);
    let hyphen = host[last..].find('-').map(|at| last + at);
    match hyphen {
        Some(end) if !host[last..].starts_with("xn--") => end,
        _ => host.len(),
    }
}

/// Letters an email address can have. Arabic and Hebrew put "and" and "to"
/// directly before one, and Chinese and its neighbours any word.
fn is_email_letter(c: char) -> bool {
    c.is_alphanumeric() && matches!(c, '\0'..='\u{58f}' | '\u{1e00}'..='\u{1fff}')
        || digit(c).is_some()
}

fn emails(text: &str, found: &mut Found) {
    let bytes = text.as_bytes();
    let label = |at: usize| {
        let rest = &text[at..];
        rest.find(|c| !is_email_letter(c) && c != '-')
            .unwrap_or(rest.len())
    };
    let mut from = 0;
    while let Some(offset) = text[from..].find('@') {
        let sign = from + offset;
        let name = text[from..sign].chars().rev();
        let name = name.take_while(|c| is_email_letter(*c) || "._%+-".contains(*c));
        let start = sign - name.map(char::len_utf8).sum::<usize>();
        let first = label(sign + 1);
        let mut end = sign + 1 + first;
        let mut dots = 0;
        while bytes.get(end) == Some(&b'.') && label(end + 1) > 0 {
            end += 1 + label(end + 1);
            dots += 1;
        }
        end = sign + 1 + domain_length(&text[sign + 1..end]);
        if start < sign && first > 0 && dots > 0 {
            found.add(start..end, SpanKind::Email);
            from = end;
        } else {
            // In "@anna@host.example" the name comes after this sign.
            from = sign + 1;
        }
    }
}

/// `{{…}}`, `${…}`, `{name}`, `{count, plural,` and printf conversions.
fn placeholders(text: &str, found: &mut Found) {
    let branches = branches(text);
    let mut at = 0;
    while let Some(offset) = text[at..].find(['{', '%']) {
        let sign = at + offset;
        let before = text[..sign].chars().next_back();
        let rest = &text[sign..];
        if branches.binary_search(&sign).is_ok() {
            at = sign + 1;
            continue;
        }
        let length = if rest.starts_with('%') {
            if before.is_some_and(|c| digit(c).is_some()) {
                None
            } else {
                conversion(rest)
            }
        } else {
            braces(rest, before)
        };
        match length {
            Some(length) => {
                let start =
                    if before == Some('$') && rest.starts_with('{') && !rest.starts_with("{{") {
                        sign - 1
                    } else {
                        sign
                    };
                found.add(start..sign + length, SpanKind::Placeholder);
                at = sign + length;
            }
            None => at = sign + 1,
        }
    }
}

/// The opening braces of what a plural form or a choice says: in
/// `{n, plural, one {day} other {# days}}` those before "day" and "# days".
fn branches(text: &str) -> Vec<usize> {
    /// What an open brace belongs to.
    enum Open {
        /// A form; its next key begins here.
        Form(usize),
        Other,
    }
    let mut found = Vec::new();
    if !CHOICES.iter().any(|choice| text.contains(choice)) {
        return found;
    }
    let mut open: Vec<Open> = Vec::new();
    for (at, brace) in text.match_indices(['{', '}']) {
        if brace == "}" {
            open.pop();
            if let Some(Open::Form(key)) = open.last_mut() {
                *key = at + 1;
            }
            continue;
        }
        if let Some(Open::Form(key)) = open.last() {
            let mut words = text[*key..at].split_whitespace();
            let offset = |word: &&str| !word.starts_with("offset:");
            if words.by_ref().find(offset).is_some() && words.next().is_none() {
                found.push(at);
            }
        }
        open.push(match form(&text[at..]) {
            Some(length) => Open::Form(at + length),
            None => Open::Other,
        });
    }
    found
}

const CHOICES: [&str; 3] = ["plural,", "select,", "selectordinal,"];

/// `{count, plural,`
fn form(rest: &str) -> Option<usize> {
    let name = |b: &&u8| b.is_ascii_alphanumeric() || **b == b'_';
    let end = 1 + rest.as_bytes()[1..]
        .iter()
        .take(41)
        .take_while(name)
        .count();
    let after = rest[end..].strip_prefix(',').filter(|_| end > 1)?;
    let after = after.strip_prefix(' ').unwrap_or(after);
    let choice = CHOICES.iter().find(|choice| after.starts_with(**choice))?;
    Some(rest.len() - after.len() + choice.len())
}

fn braces(rest: &str, before: Option<char>) -> Option<usize> {
    let double = rest.strip_prefix("{{");
    if let Some(end) = double.and_then(|rest| on_this_line(rest, "}}")) {
        return Some(2 + end + 2);
    }
    if before == Some('$') {
        return on_this_line(rest, "}").map(|end| end + 1);
    }
    if before.is_some_and(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let name = |b: &&u8| b.is_ascii_alphanumeric() || b"_.:-".contains(b);
    let end = 1 + rest.as_bytes()[1..]
        .iter()
        .take(41)
        .take_while(name)
        .count();
    if (2..=41).contains(&end) && rest[end..].starts_with('}') {
        return Some(end + 1);
    }
    form(rest)
}

/// Where `end` begins. A placeholder is short and in one line.
fn on_this_line(text: &str, end: &str) -> Option<usize> {
    let line = text.bytes().take(MAX_PLACEHOLDER);
    let line = line.take_while(|b| !matches!(b, b'\r' | b'\n')).count();
    let bytes = &text.as_bytes()[..line];
    bytes.windows(end.len()).position(|w| w == end.as_bytes())
}

/// In bytes. Without a limit, every open brace of a long line without
/// closing ones would be followed to its end.
const MAX_PLACEHOLDER: usize = 400;

/// `%s %d %@ %1$s %.2f %(name)s`
fn conversion(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let digits = |at: usize| {
        bytes[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    match bytes.get(1)? {
        b's' | b'd' | b'@' => {
            let word = bytes.get(2).is_some_and(u8::is_ascii_alphabetic);
            (!word).then_some(2)
        }
        b'(' => {
            let end = on_this_line(rest, ")")?;
            let name = &rest[2..end];
            let named = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(is_word);
            (named && bytes.get(end + 1) == Some(&b's')).then_some(end + 2)
        }
        b'.' => {
            let end = 2 + digits(2);
            (end > 2 && bytes.get(end) == Some(&b'f')).then_some(end + 1)
        }
        _ => {
            let end = 1 + digits(1);
            let typed = matches!(bytes.get(end + 1), Some(b's' | b'd' | b'@'));
            (end > 1 && bytes.get(end) == Some(&b'$') && typed).then_some(end + 2)
        }
    }
}

fn tags(text: &str, found: &mut Found) {
    let mut at = 0;
    while let Some(offset) = text[at..].find('<') {
        let start = at + offset;
        match tag_length(&text[start..]) {
            Some(length) => {
                found.add(start..start + length, SpanKind::Tag);
                at = start + length;
            }
            None => at = start + 1,
        }
    }
}

/// `<name attribute="value"/>`, and `<0>` as some interface texts have it.
/// Every attribute needs a value, so that `<your name here>` isn't one.
fn tag_length(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let blanks = |at: usize| {
        let rest = &text[at..];
        rest.len() - rest.trim_start().len()
    };
    let mut at = 1 + usize::from(bytes.get(1) == Some(&b'/'));
    if bytes.get(at)?.is_ascii_digit() {
        at += bytes[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        at += usize::from(bytes.get(1) != Some(&b'/') && bytes.get(at) == Some(&b'/'));
        return (bytes.get(at) == Some(&b'>')).then_some(at + 1);
    }
    if !bytes[at].is_ascii_alphabetic() {
        return None;
    }
    let letters = bytes[at..].iter();
    at += letters
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
        .count();
    for _ in 0..=MAX_ATTRIBUTES {
        let blank = blanks(at);
        let next = at + blank;
        match bytes.get(next)? {
            b'>' => return Some(next + 1),
            b'/' if bytes.get(next + 1) == Some(&b'>') => return Some(next + 2),
            _ if blank == 0 => return None,
            _ => {}
        }
        let name = bytes[next..].iter();
        let name = name
            .take_while(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b':' | b'-'))
            .count();
        at = next + name;
        at += blanks(at);
        if name == 0 || bytes.get(at) != Some(&b'=') {
            return None;
        }
        at += 1;
        at += blanks(at);
        at += attribute_value(&text[at..])?;
    }
    None
}

/// Without a limit, every `<` of a text with unbalanced quotes could be
/// followed to its end.
const MAX_ATTRIBUTES: usize = 40;

fn attribute_value(text: &str) -> Option<usize> {
    let quote = text.chars().next()?;
    if quote == '"' || quote == '\'' {
        if let Some(end) = text[1..].find(quote).map(|end| end + 2) {
            let after = text[end..].chars().next();
            if after.is_some_and(|c| c.is_whitespace() || c == '/' || c == '>') {
                return Some(end);
            }
        }
    }
    let end = text.find(|c: char| c.is_whitespace() || c == '>')?;
    // The slash of `<br class=x/>` belongs to the tag.
    let slash = text[end..].starts_with('>') && text[..end].ends_with('/');
    let end = end - usize::from(slash);
    (end > 0).then_some(end)
}

// ===================================================================
// Comparing
// ===================================================================

/// Everything but code blocks, which are compared as a whole.
const SINGLE: [SpanKind; 5] = [
    SpanKind::InlineCode,
    SpanKind::Url,
    SpanKind::Email,
    SpanKind::Placeholder,
    SpanKind::Tag,
];

/// A span of the source that didn't come back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    pub kind: SpanKind,
    /// As it is written in the source.
    pub text: String,
    /// Where it is in the source.
    pub at: usize,
}

impl Lost {
    /// Whether it is a word in marks for code, which may be an ordinary one.
    pub fn is_quoted_word(&self) -> bool {
        let word = core(self.kind, &self.text);
        self.kind == SpanKind::InlineCode && word.chars().all(char::is_lowercase)
    }
}

/// So many of a kind are named. Each is searched for in the whole output,
/// which takes half a minute where thousands are missing.
const MAX_LOST: usize = 50;

/// How often a placeholder or a tag has to come back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Often {
    /// As often as it is in the source: it is syntax.
    AsBefore,
    /// Once, where sentences may be merged.
    Once,
}

/// What `output` lacks of `source`. Addresses and code have to be there at
/// least once, because a translator may merge or repeat a mention.
pub fn lost(source: &str, output: &str, often: Often) -> Vec<Lost> {
    let source = unboxed(source);
    let wanted = spans(&source);
    let mut lost = Vec::new();
    if wanted.is_empty() {
        return lost;
    }
    let output = unboxed(output);
    let got = spans(&output);
    for kind in SINGLE {
        let (source, output) = ((&*source, &*wanted), (&*output, &*got));
        let missing = if matches!(kind, SpanKind::Placeholder | SpanKind::Tag) {
            missing_syntax(kind, source, output, often)
        } else {
            missing_mentions(kind, source, output)
        };
        lost.extend(missing.into_iter().take(MAX_LOST).map(|span| Lost {
            kind,
            text: source.0[span.range.clone()].to_string(),
            at: span.range.start,
        }));
    }
    lost
}

type Side<'a> = (&'a str, &'a [Span]);

fn of_kind<'a>(kind: SpanKind, side: Side<'a>) -> impl Iterator<Item = (&'a Span, &'a str)> {
    let spans = side.1.iter().filter(move |span| span.kind == kind);
    spans.map(move |span| (span, &side.0[span.range.clone()]))
}

/// One span for each address or piece of code that isn't in the output.
fn missing_mentions<'a>(kind: SpanKind, source: Side<'a>, output: Side<'_>) -> Vec<&'a Span> {
    let there: HashSet<&str> = of_kind(kind, output)
        .map(|(_, text)| core(kind, text))
        .collect();
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    // Most often they come in the same order.
    let mut last = 0;
    for (span, text) in of_kind(kind, source) {
        let core = core(kind, text);
        if missing.len() == MAX_LOST
            || !seen.insert(core)
            || there.contains(core)
            || (kind == SpanKind::InlineCode && !looks_like_code(text))
        {
            continue;
        }
        let after = output.0[last..].find(core).map(|at| last + at);
        match after.or_else(|| output.0.find(core)) {
            Some(at) => last = at,
            None => missing.push(span),
        }
    }
    missing
}

/// One span for each placeholder or tag that the output has less often.
fn missing_syntax<'a>(
    kind: SpanKind,
    source: Side<'a>,
    output: Side<'_>,
    often: Often,
) -> Vec<&'a Span> {
    let count = |syntax: &[Syntax<'_>]| {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for syntax in syntax {
            *counts.entry(syntax.key()).or_default() += 1;
        }
        counts
    };
    let wanted = syntax(kind, source, None);
    let got = count(&syntax(kind, output, Some(source)));
    let mut counts = count(&wanted);
    let mut missing = Vec::new();
    for syntax in &wanted {
        let key = syntax.key();
        // Only the first of each: the entry is taken out.
        let Some(number) = counts.remove(&key) else {
            continue;
        };
        let needed = if often == Often::Once { 1 } else { number };
        if got.get(&key).copied().unwrap_or(0) < needed {
            missing.push(syntax.span);
        }
    }
    missing
}

/// What has to be found in the result: code without its marks, and an
/// address without the words that follow it unspaced
/// (`请访问https://example.com了解`).
fn core(kind: SpanKind, text: &str) -> &str {
    match kind {
        SpanKind::InlineCode => text.trim_matches('`').trim(),
        SpanKind::Url => {
            let end = text.find(|c| is_unspaced(c) || is_cjk(c));
            &text[..end.unwrap_or(text.len())]
        }
        _ => text,
    }
}

/// Quoted prose may be translated: `` `Save as` ``. Code has a symbol, a
/// digit, camelCase or is a single lowercase word.
fn looks_like_code(text: &str) -> bool {
    let code = core(SpanKind::InlineCode, text);
    if code.contains("://") {
        return true;
    }
    if code.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {
        return false;
    }
    let chars: Vec<char> = code.chars().collect();
    // `File > Save as`, `Page 2`, `Error: file not found`, `Settings…`
    let phrase =
        code.starts_with(char::is_uppercase) && (code.contains(' ') || code.ends_with('…'));
    let in_prose = |c: char| {
        is_word(c) && c != '_' && (phrase || digit(c).is_none())
            || c.is_whitespace()
            || "-,.!?'’&".contains(c)
            || phrase && ">:()/…→%\"“”„+".contains(c)
    };
    chars.iter().any(|c| !in_prose(*c))
        || code.starts_with(['.', '-'])
        || chars
            .windows(2)
            .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
        || chars
            .windows(3)
            .any(|w| is_word(w[0]) && w[1] == '.' && is_word(w[2]))
        || is_lowercase_word(code)
}

/// `cancel`, `npm-test`
fn is_lowercase_word(code: &str) -> bool {
    !code.contains(' ') && code.contains(char::is_lowercase) && !code.contains(char::is_uppercase)
}

/// A placeholder or a tag with its name.
struct Syntax<'a> {
    span: &'a Span,
    text: &'a str,
    /// Where the name is in `text`; all of it for placeholders.
    name: Range<usize>,
}

impl Syntax<'_> {
    fn name(&self) -> &str {
        &self.text[self.name.clone()]
    }

    /// Equal for all that count as the same.
    fn key(&self) -> String {
        if self.span.kind == SpanKind::Tag {
            let slash = if self.closes() { "/" } else { "" };
            return format!("{slash}{}", self.name().to_lowercase());
        }
        // `%2$s … %1$s` equals `%s … %s`: a translation may change the
        // order.
        match conversion_type(self.text) {
            Some(kind) => format!("%{kind}"),
            None => self.text.to_string(),
        }
    }

    /// `</name>`
    fn closes(&self) -> bool {
        self.text.starts_with("</")
    }

    /// `<0>`
    fn has_number(&self) -> bool {
        self.name().starts_with(|c: char| c.is_ascii_digit())
    }
}

/// Tags that stand alone.
const LONE_TAGS: [&str; 6] = ["br", "hr", "img", "p", "li", "input"];

/// The placeholders or tags of a text. A bare `<word>` is a tag only with
/// its closing partner in this text or in the `other`.
fn syntax<'a>(kind: SpanKind, side: Side<'a>, other: Option<Side<'_>>) -> Vec<Syntax<'a>> {
    if kind == SpanKind::Placeholder {
        let all = of_kind(kind, side).map(|(span, text)| Syntax {
            span,
            text,
            name: 0..text.len(),
        });
        return all.collect();
    }
    let closed = |side: Side<'_>| {
        let tags = of_kind(kind, side).filter_map(|(_, text)| text.strip_prefix("</"));
        let names = tags.map(|tag| tag[..name_length(tag)].to_lowercase());
        names.collect::<HashSet<String>>()
    };
    let mut names = closed(side);
    names.extend(other.map(closed).unwrap_or_default());
    let tags = of_kind(kind, side).map(|(span, text)| {
        let start = 1 + usize::from(text.starts_with("</"));
        let name = start..start + name_length(&text[start..]);
        Syntax { span, text, name }
    });
    tags.filter(|tag| {
        // `<laugh/>` can be a word, `<0/>` can't.
        let name = tag.name().to_lowercase();
        tag.text.contains('=')
            || LONE_TAGS.contains(&name.as_str())
            || names.contains(&name)
            || tag.has_number() && tag.text.ends_with("/>")
    })
    .collect()
}

fn name_length(tag: &str) -> usize {
    let name = tag.bytes();
    name.take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count()
}

/// `s` for `%s` and `%1$s`.
fn conversion_type(text: &str) -> Option<char> {
    let kind = text.chars().next_back()?;
    let position = text.strip_prefix('%')?.strip_suffix(kind)?;
    let plain = position.is_empty()
        || position
            .strip_suffix('$')
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
    (plain && matches!(kind, 's' | 'd' | '@')).then_some(kind)
}

// ===================================================================
// Code blocks
// ===================================================================

/// Whether there is nothing but code blocks. Then what is in them is to be
/// worked on.
pub fn is_only_blocks(text: &str) -> bool {
    let fences = fences(text);
    let mut around = text.to_string();
    for fence in &fences {
        blank(&mut around, fence.range.clone());
    }
    !fences.is_empty() && !around.contains(char::is_alphanumeric)
}

/// Whether the source has more fenced blocks than the output.
pub fn lost_fence(source: &str, output: &str) -> bool {
    fences(source).len() > fences(output).len()
}

/// Whether a labelled block of code is gone or no longer the same. What is
/// in a block without a label can be a table or a letter.
pub fn lost_code(source: &str, output: &str) -> bool {
    let got = fences(output);
    let wanted = fences(source);
    // Most often they come in the same order.
    let mut next = 0;
    wanted.iter().any(|block| {
        let mut places = (next..got.len()).chain(0..next);
        let place = places.find(|i| same_block(block, &got[*i]));
        next = place.map_or(next, |i| i + 1);
        place.is_none() && block.is_labelled_code()
    })
}

/// Whether the reply's block is the source's: the same label, as many
/// lines, and all of them equal but for comments and what is in quotes. In
/// a changed line the words may be there to be read, as in a diagram.
fn same_block(from: &Fence<'_>, to: &Fence<'_>) -> bool {
    let lines = |body: &str| -> Vec<String> {
        let lines = line_ranges(body).into_iter().map(|line| &body[line]);
        let lines = lines.filter(|line| !line.trim().is_empty());
        lines.map(code_of).collect()
    };
    from.info == to.info && lines(from.body) == lines(to.body)
}

/// A line without its comment and without what is in quotes.
fn code_of(line: &str) -> String {
    const COMMENTS: [&str; 5] = ["#", "//", "/*", "<!--", "-- "];
    let mut out = String::new();
    let mut quote = None;
    for (at, c) in line.char_indices() {
        match quote {
            Some(mark) if c == mark => quote = None,
            Some(_) => {}
            None if COMMENTS.iter().any(|sign| line[at..].starts_with(sign)) => break,
            None if c == '"' || c == '\'' => quote = Some(c),
            None => out.push(c),
        }
    }
    out.trim().to_string()
}

// ===================================================================
// Putting back
// ===================================================================

/// Put back what can't have been translated and where the right place is
/// certain: the content of labelled code blocks, and the one name that
/// changed among the placeholders or the tags. `keep_blocks`: false if the
/// text is nothing but blocks ([`is_only_blocks`]).
///
/// Addresses and inline code are never touched. A model translates example
/// addresses and quoted words, and may be right; [`lost`] names them.
pub fn repair(source: &str, output: &str, keep_blocks: bool) -> String {
    let mut output = if keep_blocks {
        restore_code_blocks(source, output)
    } else {
        output.to_string()
    };
    for kind in [SpanKind::Placeholder, SpanKind::Tag] {
        if let Some(repaired) = rename(kind, source, &output) {
            output = repaired;
        }
    }
    output
}

fn restore_code_blocks(source: &str, output: &str) -> String {
    let (wanted, got) = (fences(source), fences(output));
    let mut out = output.to_string();
    if wanted.len() == got.len() {
        for (from, to) in wanted.iter().zip(&got).rev() {
            let block = &source[from.range.clone()];
            // The white space before the first one can be gone, and then the
            // indentation says nothing.
            let changed = block != &output[to.range.clone()];
            if changed && from.is_labelled_code() && same_block(from, to) {
                let block = reindent(block, from.indent(source), to.indent(output));
                out.replace_range(to.range.clone(), &block);
            }
        }
    }
    out
}

/// A block of a list as it is there, further in or out.
fn reindent(block: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(block.len());
    let mut end = 0;
    for (i, range) in line_ranges(block).into_iter().enumerate() {
        out.push_str(&block[end..range.start]);
        end = range.end;
        let line = &block[range];
        match line.strip_prefix(from) {
            Some(rest) if i > 0 && !line.trim().is_empty() => {
                out.push_str(to);
                out.push_str(rest);
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// `output` with its one changed name replaced by the source's, or `None`
/// if there is none. Everything else must be the same and in the same
/// order.
fn rename(kind: SpanKind, source: &str, output: &str) -> Option<String> {
    let (source, visible) = (unboxed(source), unboxed(output));
    let (wanted, got) = (spans(&source), spans(&visible));
    let source = (&*source, &*wanted);
    let wanted = syntax(kind, source, None);
    let got = syntax(kind, (&visible, &got), Some(source));
    if wanted.len() != got.len() {
        return None;
    }
    // Which is changed, and what every one of them must become.
    let mut change: Option<(&Syntax<'_>, &Syntax<'_>)> = None;
    let same = |a: &Syntax<'_>, b: &Syntax<'_>| match kind {
        SpanKind::Tag => a.name().eq_ignore_ascii_case(b.name()),
        _ => a.text == b.text,
    };
    for (from, to) in wanted.iter().zip(&got) {
        if from.closes() != to.closes() {
            return None;
        }
        if from.key() == to.key() {
            continue;
        }
        match change {
            Some((a, b)) if same(a, from) && same(b, to) => {}
            Some(_) => return None,
            None => change = Some((from, to)),
        }
    }
    let (from, to) = change?;
    let clear = if kind == SpanKind::Tag {
        // `<0>` has no attributes.
        !(from.has_number()
            && got
                .iter()
                .any(|tag| same(tag, to) && tag.text.contains('=')))
    } else {
        syntax_of(from.text).is_some_and(|syntax| to.text.starts_with(syntax))
    };
    // Where one of the two is also in its right place, nobody can say what
    // the others were.
    if !clear || wanted.iter().any(|s| same(s, to)) || got.iter().any(|s| same(s, from)) {
        return None;
    }
    let mut out = output.to_string();
    for place in got.iter().rev().filter(|place| same(place, to)) {
        let start = place.span.range.start;
        out.replace_range(
            start + place.name.start..start + place.name.end,
            from.name(),
        );
    }
    Some(out)
}

/// How a placeholder begins that no one takes for words of the text:
/// `{{name}}`, `${name}`, `%s`. In `{name}` the reader may have to fill in
/// a name.
fn syntax_of(placeholder: &str) -> Option<&'static str> {
    let inner = match placeholder {
        text if text.starts_with('%') => return Some("%"),
        text if text.starts_with("{{") => text.strip_prefix("{{")?.strip_suffix("}}")?.trim(),
        text => text.strip_prefix("${")?.strip_suffix('}')?.trim(),
    };
    let is_name = !inner.is_empty()
        && inner
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"{}|".contains(&b));
    is_name.then_some(if placeholder.starts_with('$') {
        "${"
    } else {
        "{{"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spans of `text`, as written.
    fn found(text: &str) -> Vec<(SpanKind, &str)> {
        let spans = spans(text);
        assert!(spans.windows(2).all(|w| w[0].range.end <= w[1].range.start));
        spans
            .into_iter()
            .map(|span| (span.kind, &text[span.range]))
            .collect()
    }

    fn lost_texts(source: &str, output: &str) -> Vec<String> {
        let output = repair(source, output, true);
        let lost = lost(source, &output, Often::AsBefore);
        lost.into_iter().map(|l| l.text).collect()
    }

    #[test]
    fn addresses_end_where_the_sentence_goes_on() {
        use SpanKind::{Email, Url};
        for (text, expected) in [
            (
                "Siehe https://a.example/x?y=1&z=(2).",
                vec![(Url, "https://a.example/x?y=1&z=(2)")],
            ),
            (
                "(see http://a.example/x)",
                vec![(Url, "http://a.example/x")],
            ),
            (
                "[docs](https://a.example/d), ok",
                vec![(Url, "https://a.example/d")],
            ),
            (
                "„git+ssh://git@a.example/r.git“",
                vec![(Url, "git+ssh://git@a.example/r.git")],
            ),
            (
                "请打开https://a.example/x。谢谢",
                vec![(Url, "https://a.example/x")],
            ),
            ("www.example.com/a!", vec![(Url, "www.example.com/a")]),
            ("Besuche www.shop heute", vec![]),
            ("a:// and ://b", vec![]),
            (
                "Mail anna.b+x@mail.example.org.",
                vec![(Email, "anna.b+x@mail.example.org")],
            ),
            ("@anna, me@home", vec![]),
            ("a@.b, @b.example", vec![]),
            (
                "@anna@host.example wrote",
                vec![(Email, "anna@host.example")],
            ),
            (
                "müller@büro.example, имя@сайт.example",
                vec![(Email, "müller@büro.example"), (Email, "имя@сайт.example")],
            ),
            // "And" and a number stand directly before it.
            ("وinfo@a.example", vec![(Email, "info@a.example")]),
            ("５info@a.example", vec![(Email, "５info@a.example")]),
        ] {
            assert_eq!(found(text), expected, "{text}");
        }
    }

    /// Languages glue endings to an address, and tables and links their
    /// marks.
    #[test]
    fn an_address_ends_before_what_is_glued_to_it() {
        for (address, after) in [
            ("https://a.example/panel", "'e gir"),
            ("https://a.example/panel", "’e gir"),
            ("https://a.example", "'s homepage"),
            ("https://a.example", "-Seite"),
            ("https://a.example:8080", " ist"),
            ("https://a.example", ":ssa on"),
            ("https://a.example/x", "|Startseite|"),
            ("https://a.example/x", "–da steht"),
            ("https://a.example/x", "—da steht"),
            ("https://a.example/x", "…"),
            ("https://a.example/x", ")-page"),
            ("https://a.example/x", ")를 참고"),
            ("https://a.example/x_(y)", ")."),
            ("https://xn--a.xn--p1ai", " x"),
            ("http://[::1]:8080", " x"),
            ("www.a.example", "'dan"),
            ("www.a.example", "-ról"),
            ("info@a.example", "-Adresse"),
            ("info@a.example", "'a yaz"),
            ("info@my-host.example", ":lle"),
        ] {
            let text = format!("Siehe {address}{after}");
            let spans = found(&text);
            assert_eq!(spans.len(), 1, "{text}");
            assert_eq!(spans[0].1, address, "{text}");
        }
        // Korean has no space there either.
        let source = "https://a.example에서 받으세요.";
        assert!(lost_texts(source, "Get it from https://a.example.").is_empty());
    }

    #[test]
    fn inline_code_ends_at_the_paragraph() {
        use SpanKind::InlineCode;
        assert_eq!(
            found("Use `npm i` or ``a`b``."),
            [(InlineCode, "`npm i`"), (InlineCode, "``a`b``")]
        );
        for text in [
            "a ` b",
            "one `two\n\nthree` four",
            "one `two\r\n \r\nthree` four",
        ] {
            assert_eq!(found(text), [], "{text:?}");
        }
        for (code, text) in [
            (true, "`user_name`"),
            (true, "`--dry-run`"),
            (true, "`a.b`"),
            (true, "`parseInt`"),
            (true, "`v2`"),
            (true, "`cancel`"),
            (true, "`x = 1`"),
            (true, "`https://a.example`"),
            (true, "`Error_1 x`"),
            (true, "`Get()`"),
            (false, "`File > Save as`"),
            (false, "`Error: file not found`"),
            (false, "`Page 2`"),
            (false, "`Settings…`"),
            (false, "`Sign in (free)`"),
            (false, "`Save as`"),
            (false, "`save as`"),
            (false, "`Cancel`"),
            (false, "`größe`"),
        ] {
            assert_eq!(looks_like_code(text), code, "{text}");
        }
    }

    #[test]
    fn placeholders_are_names_not_words_in_braces() {
        use SpanKind::Placeholder;
        for text in [
            "{{ user.name }}",
            "${HOME}",
            "{id}",
            "{0}",
            "{a.b:c-d}",
            "%s",
            "%d",
            "%@",
            "%1$s",
            "%.2f",
            "%(name)s",
        ] {
            let sentence = format!("Hi {text}, hi");
            assert_eq!(found(&sentence), [(Placeholder, text)]);
        }
        // What a plural form or a choice says is text.
        for (text, expected) in [
            (
                "{count, plural, one {# file} other {# files}}",
                vec!["{count, plural,"],
            ),
            (
                "{count, plural, offset:1 =1 {day} other {{name} and # days}} {left}",
                vec!["{count, plural,", "{name}", "{left}"],
            ),
            (
                "{n,plural,\n  one {day}\n  other {days}\n}",
                vec!["{n,plural,"],
            ),
            (
                "{who, select, male {He} female {She} other {They}} and {she}",
                vec!["{who, select,", "{she}"],
            ),
            (
                "{n, selectordinal, one {{who, select, a {x} b {y}}} other {z}}",
                vec!["{n, selectordinal,", "{who, select,"],
            ),
            // No keys, no form.
            ("select, {a} and {b}", vec!["{a}", "{b}"]),
            (
                "{n, plural, one two {a} {b}",
                vec!["{n, plural,", "{a}", "{b}"],
            ),
        ] {
            let found: Vec<&str> = found(text).into_iter().map(|(_, text)| text).collect();
            assert_eq!(found, expected, "{text}");
        }
        for text in [
            "f{x}",
            "{two words}",
            "{}",
            "{größe}",
            "50% der Nutzer",
            "50%d",
            "%sample",
            "{{ open",
            "100 % sure",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
    }

    #[test]
    fn tags_need_a_value_for_every_attribute() {
        use SpanKind::Tag;
        for text in [
            "<b>",
            "</b>",
            "<br/>",
            "<br />",
            "<my-tag>",
            "<a class=\"x y\" id='z'>",
            "<a class=x/>",
            "<p\nclass = \"x\">",
            "<0>",
            "</12>",
            "<1/>",
        ] {
            assert_eq!(found(&format!("a {text} b")), [(Tag, text)]);
        }
        for text in [
            "a < b > c",
            "<3",
            "<your name here>",
            "<größe>",
            "<a b",
            "<3 x>",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
        // The address in a tag is what has to come back.
        assert_eq!(
            found("<a href=\"https://a.example/x\">Hi</a>"),
            [(SpanKind::Url, "https://a.example/x"), (Tag, "</a>")]
        );
    }

    #[test]
    fn a_fence_goes_to_its_partner() {
        use SpanKind::{Fence, InlineCode, Url};
        for end in ["\n", "\r\n", "\r"] {
            let block = "```rust\nlet a = `b`;\n\nhttps://a.example\n```".replace('\n', end);
            let text = format!("Run `x_y`:{end}{block}{end}See https://b.example");
            assert_eq!(
                found(&text),
                [
                    (InlineCode, "`x_y`"),
                    (Fence, block.as_str()),
                    (Url, "https://b.example")
                ]
            );
        }
        let nested = "~~~~\n~~~\ninner\n~~~\n~~~~";
        assert_eq!(found(nested), [(Fence, nested)]);
        let indented = "- list\n  ```\n  x\n\n  y\n  ```";
        assert_eq!(found(indented)[0].0, Fence);
        // Without a partner it protects nothing.
        assert_eq!(found("```\nx\n\ny"), []);
        // One line is inline code, not the start of a block.
        assert_eq!(found("```x_y``` is\n\n```\nz\n```").len(), 2);
    }

    #[test]
    fn a_block_holds_code_or_prose() {
        for (code, info, body) in [
            (true, "bash", "npm install"),
            (true, "", "npm install --save x\ncd app/src"),
            (true, "", "SELECT * FROM users;\nWHERE id = 4;"),
            (true, "", "$ cargo build\n$ cargo test"),
            (true, "", "a.b(1)"),
            (true, "", ""),
            (
                false,
                "",
                "Dear customer,\nyour order has shipped.\nKind regards",
            ),
            (false, "text", "Please water the plants on Monday."),
            (
                false,
                "markdown",
                "## Hello\nThis is a note for the team.\nIt has three lines.",
            ),
        ] {
            let text = format!("```{info}\n{body}\n```");
            let fences = fences(&text);
            assert_eq!(fences[0].body, body);
            assert_eq!(fences[0].holds_code(), code, "{text}");
        }
    }

    #[test]
    fn masking_keeps_every_byte_in_its_place() {
        let text = "Grüße 5 {name} `größe_1` 7 – https://a.example/9 11";
        let masked = mask(text);
        assert_eq!(masked.len(), text.len());
        assert_eq!(masked.find('–'), text.find('–'));
        assert_eq!(
            masked.split_whitespace().collect::<Vec<_>>(),
            ["Grüße", "5", "7", "–", "11"]
        );
        // Prose in a box is ordinary text.
        let boxed = mask("```\nPay 50 now\n```\n```sh\nexit 7\n```");
        assert_eq!(boxed.trim(), "Pay 50 now");
    }

    #[test]
    fn everything_that_must_come_back_is_missed() {
        for (source, output, expected) in [
            // At least once: a mention may be merged or repeated.
            (
                "https://a.example and https://a.example",
                "nur https://a.example",
                vec![],
            ),
            ("Use `x_y`, then `x_y`.", "Nimm x_y.", vec![]),
            ("Mail a@b.example", "Schreib uns", vec!["a@b.example"]),
            (
                "See https://a.example/x?y=1 now",
                "Siehe dort",
                vec!["https://a.example/x?y=1"],
            ),
            ("Press `Save as`.", "Drücke „Speichern unter“.", vec![]),
            ("Run `cargo_x`.", "Starte es.", vec!["`cargo_x`"]),
            // The same number: they are syntax.
            ("%s of %s", "%2$s … %1$s", vec![]),
            ("%s of %s", "%s", vec!["%s"]),
            ("{a} and {a}", "{a}", vec!["{a}"]),
            ("{a}", "{a} {a}", vec![]),
            ("<b>Hi</b> there", "<b>Hallo", vec!["</b>"]),
            ("<b>Hi</b> there", "Hallo", vec!["<b>", "</b>"]),
            ("One<br>two", "Eins zwei", vec!["<br>"]),
            ("Read <0>this</0>", "Lies <0>das", vec!["</0>"]),
            ("Now<0/>!", "Jetzt!", vec!["<0/>"]),
            ("I <3 you, <3> times", "Ich liebe dich", vec![]),
            (
                "Hello {name} and {day}",
                "Hallo [Name] und {day}",
                vec!["{name}"],
            ),
            (
                "Open `https://a.example`.",
                "Öffne es.",
                vec!["`https://a.example`"],
            ),
            // Words in angle brackets.
            ("Open <file> in <path>.", "<Datei> öffnen", vec![]),
            ("So <laugh/> I left", "Also <Lachen/> ging ich", vec![]),
            // The words after an address may stand next to it.
            (
                "请访问https://a.example/x了解更多",
                "Visit https://a.example/x to learn more",
                vec![],
            ),
            (
                "See https://a.example/x now",
                "参见https://a.example/x了解更多",
                vec![],
            ),
        ] {
            assert_eq!(lost_texts(source, output), expected, "{source} | {output}");
        }
        assert!(lost_fence("```\nx();\n```", "x();"));
        assert!(!lost_fence("```\nx();\n```", "```\ny();\n```"));
        // One of a thing is enough where sentences may be merged.
        let once = |source, output| lost(source, output, Often::Once).len();
        assert_eq!(once("{a} and <b>x</b> {a} <b>y</b>", "{a}: <b>x y</b>"), 0);
        assert_eq!(once("{a} and {a}", "a"), 1);
    }

    #[test]
    fn a_name_that_is_no_word_of_the_text_is_put_back() {
        for (source, output, expected) in [
            ("Hello {{name}}", "Hallo {{isim}}", "Hallo {{name}}"),
            ("Hello {{name}}", "Hallo {{ Name }}", "Hallo {{name}}"),
            (
                "${user}, ${day}: ${user}",
                "${Benutzer}, ${day}: ${Benutzer}",
                "${user}, ${day}: ${user}",
            ),
            ("%1$s of %2$s", "%1$s von %2$d", "%1$s von %2$s"),
            ("%(day)s: %s", "%(Tag)s: %s", "%(day)s: %s"),
            (
                "<b class=\"x\">Hi</b> <i>you</i>",
                "<strong class=\"y\">Hallo</strong> <i>du</i>",
                "<b class=\"y\">Hallo</b> <i>du</i>",
            ),
            (
                "Read <0>this</0>.",
                "Lies <link>das</link>.",
                "Lies <0>das</0>.",
            ),
            (
                "Run:\n```bash\nrm x # delete\n```\nDone.",
                "Starte:\n```bash\nrm x # löschen\n```\nFertig.",
                "Starte:\n```bash\nrm x # delete\n```\nFertig.",
            ),
            (
                "1. Run\n   ```py\n   if x: # so\n\n     y()\n   ```",
                "1. Lauf\n ```py\n if x: # also\n\n y()\n ```",
                "1. Lauf\n ```py\n if x: # so\n\n   y()\n ```",
            ),
            (
                "Run\r\n```py\r\nx # so\r\n```",
                "Lauf\r\n\t```py\r\n\tx # also\r\n\t```",
                "Lauf\r\n\t```py\r\n\tx # so\r\n\t```",
            ),
        ] {
            assert_eq!(repair(source, output, true), expected);
            assert_eq!(repair(source, expected, true), expected);
        }
    }

    #[test]
    fn what_can_be_a_translation_is_left_alone() {
        for (source, output) in [
            // A form to fill in.
            ("Dear {name}", "Hallo {Name}"),
            ("Dear {{first name}}", "Hallo {{Vorname}}"),
            // Example addresses, and words in quotation marks for code.
            ("Mail name@a.example", "Mail an ismi@a.example"),
            ("See https://a.example/en", "Siehe https://a.example/de"),
            ("Set `user_name`.", "Setze `benutzer_name`."),
            ("Fix `teh` word", "Fix `the` word"),
            // Two are missing.
            ("Hello {{name}}, {{day}}", "Hallo {{isim}}, {{gün}}"),
            ("Hello {{name}}, {{day}}", "Hallo {{isim}}"),
            ("%1$s, %2$s", "%2$d, %1$d"),
            // One is missing and two are new.
            ("Hello {{name}}", "Hallo {{isim}} {{ad}}"),
            // The order has changed as well.
            ("{{day}}: {{name}}", "{{isim}}: {{day}}"),
            // Another way to write it.
            ("Hello {{name}}", "Hallo {isim}"),
            ("Hello %s", "Hallo ${s}"),
            // One of two mentions is right.
            ("{{a}} {{a}}", "{{a}} {{b}}"),
            ("{{a}} {{b}}", "{{b}} {{b}}"),
            // A letter in a box, and a table.
            (
                "```\nDear customer,\nyour order has shipped.\n```",
                "```\nSehr geehrter Kunde,\nIhre Bestellung ist unterwegs.\n```",
            ),
            (
                "Prices:\n```\nItem | 2024 | 2025\n1 | 2 | 3\n4 | 5 | 6\n```",
                "Preise:\n```\nPosten | 2024 | 2025\n1 | 2 | 3\n4 | 5 | 6\n```",
            ),
            // A label for people, and words in a diagram.
            (
                "See:\n```email\nDear Mr Miller,\nI has a letter.\n```",
                "See:\n```email\nDear Mr Miller,\nI have a letter.\n```",
            ),
            (
                "See:\n```mermaid\ngraph TD\nA[Order]\n```",
                "Siehe:\n```mermaid\ngraph TD\nA[Bestellung]\n```",
            ),
            // Blocks can't be told apart when one is gone.
            ("a\n```sh\na\n```\n```sh\nb\n```", "a\n```sh\nc\n```"),
            // They changed places.
            (
                "a\n```sh\nls\n```\n```js\nx()\n```",
                "a\n```js\nx()\n```\n```sh\nls\n```",
            ),
            // The box is around everything.
            (
                "Run:\n```sh\nls\n```",
                "````\nStarte:\n```sh\nls\n```\n````",
            ),
            // Renaming the new tag would not bring the closing one back.
            ("<b>Hi</b>", "<b>Hallo<strong x=1>"),
            ("<a x=1>Hi</a>", "<i x=1>Hallo<i x=1>"),
            // An unchanged block, only without what was before it.
            (
                "  ```sh\n  ls\n  ```\nRun it.",
                "```sh\n  ls\n  ```\nStarte es.",
            ),
            // Two paragraphs are no line break.
            ("One<br>two", "<p>Eins</p><p>zwei</p>"),
            // The author's mistake is corrected.
            ("<b>x</i>", "<b>x</b>"),
        ] {
            assert_eq!(repair(source, output, true), output, "{source}");
        }
        // There is nothing but the block, so it is what has to be changed.
        let source = "```json\n{\"title\": \"Welcome\"}\n```";
        let output = "```json\n{\"title\": \"Willkommen\"}\n```";
        assert!(is_only_blocks(source) && !is_only_blocks("a\n```\nb\n```"));
        assert_eq!(repair(source, output, false), output);
    }

    #[test]
    fn a_changed_code_block_is_found() {
        let block = |label: &str, body: &str| format!("Hi\n```{label}\n{body}\n```\n");
        let (one, two) = (block("sh", "ls -la\ncd x"), block("js", "x()"));
        for (found, output) in [
            (false, format!("{one}{two}")),
            (false, format!("{two}{one}")),
            (true, format!("{one}{}", block("js", "y()"))),
            (true, format!("{one}{}", block("", "x()"))),
            (true, format!("{one}{}", block("js", "x()\ny()"))),
        ] {
            assert_eq!(
                lost_code(&format!("{one}{two}"), &output),
                found,
                "{output}"
            );
        }
        for label in ["", "text", "Markdown", "email"] {
            assert!(!lost_code(&block(label, "a = 1"), &block(label, "b = 2")));
        }
    }

    /// A repair must not reach further than the span it is for. Random
    /// texts of pieces that are easily confused, each against one made of
    /// other pieces or of nearly the same ones.
    #[test]
    fn a_repair_changes_nothing_around_it() {
        const PIECES: [&str; 40] = [
            "{{name}}",
            "{{isim}}",
            "{{ day }}",
            "${x}",
            "${y}",
            "%s",
            "%d",
            "%1$s",
            "%2$d",
            "{name}",
            "{isim}",
            "{n, plural, one {day} other {# days}}",
            "<b>",
            "</b>",
            "<i>",
            "</i>",
            "<a x=1>",
            "</a>",
            "<br>",
            "<p>",
            "<0>",
            "</0>",
            "<1/>",
            "<file>",
            "https://a.example/x",
            "https://a.example/y'e",
            "name@a.example",
            "isim@a.example",
            "`x_y`",
            "`x_z`",
            "\n```sh\nls -a # all\ncd x\n```\n",
            "\n```sh\nls -a # alles\ncd y\n```\n",
            "\n```\na = 1\nb = 2\n```\n",
            "\n```\na = 1\nc = 2\n```\n",
            "\n````js\nx()\n````\n",
            "\n```\n",
            "ü",
            "日本",
            "\r\n",
            "%",
        ];
        let mut seed = 7_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let mut repaired = 0;
        for _ in 0..20_000 {
            let source: Vec<usize> = (0..1 + random(7)).map(|_| random(PIECES.len())).collect();
            let mut output = source.clone();
            for _ in 0..random(3) {
                let place = random(output.len());
                output[place] = random(PIECES.len());
            }
            let words = |pieces: &[usize], word: &str| -> String {
                let pieces = pieces.iter().map(|i| format!("{word}{}", PIECES[*i]));
                pieces.collect()
            };
            let (source, output) = (words(&source, " a "), words(&output, " b "));
            assert_eq!(repair(&source, &source, true), source);
            let result = repair(&source, &output, true);
            repaired += usize::from(result != output);
            assert_eq!(repair(&source, &result, true), result, "{source}\n{output}");
            // The spans that may change, and the text around them.
            let split = |text: &str| -> (Vec<String>, Vec<String>) {
                let (mut around, mut inside, mut from) = (String::new(), Vec::new(), 0);
                let mut parts = Vec::new();
                for span in spans(text) {
                    let written = &text[span.range.clone()];
                    let may_change = match span.kind {
                        SpanKind::Fence => written.starts_with("```sh"),
                        SpanKind::Placeholder => syntax_of(written).is_some(),
                        SpanKind::Tag => true,
                        _ => false,
                    };
                    if may_change {
                        around.push_str(&text[from..span.range.start]);
                        parts.push(std::mem::take(&mut around));
                        inside.push(written.to_string());
                        from = span.range.end;
                    }
                }
                parts.push(text[from..].to_string());
                (parts, inside)
            };
            let ((before, was), (after, is)) = (split(&output), split(&result));
            assert_eq!(before, after, "{source}\n{output}");
            for (was, is) in was.iter().zip(&is).filter(|(was, is)| was != is) {
                let name = |tag: &str| tag.trim_start_matches(['<', '/']).to_string();
                let tag = is.starts_with('<') && was.starts_with('<');
                assert!(source.contains(is.as_str()) || tag, "{source}\n{was} {is}");
                assert!(!tag || name(was) != name(is), "{was} {is}");
            }
        }
        assert!(repaired > 200, "{repaired}");
    }

    /// Following every unclosed mark to the end of the text would take
    /// minutes here.
    #[test]
    fn a_long_text_full_of_unclosed_marks_is_scanned_at_once() {
        for piece in [
            "{{aaa",
            "%(aaaa ",
            "<a b=\"x",
            "```a\nb\n",
            "~~~a\n",
            "a ` ``",
            "a@b",
            "ab://",
        ] {
            spans(&piece.repeat(20_000));
        }
        spans(&format!("http://a.example/{}", ")".repeat(100_000)));
    }

    /// Searching for each of them in all of the output would take long.
    #[test]
    fn many_lost_spans_are_not_all_searched_for() {
        let codes = |word: &str| -> String {
            let codes = (0..30_000).map(|i| format!("`{word}_{i}` "));
            codes.collect()
        };
        let (source, other) = (codes("a"), codes("b"));
        assert_eq!(lost(&source, &other, Often::AsBefore).len(), MAX_LOST);
        assert!(lost(&source, &source, Often::AsBefore).is_empty());
        let names = source
            .replace('`', "%")
            .replace("%a_", "{a")
            .replace('%', "}");
        assert_eq!(lost(&names, &other, Often::AsBefore).len(), MAX_LOST);
        assert_eq!(repair(&names, &other, true), other);
    }

    #[test]
    fn only_a_box_around_everything_is_taken_off() {
        let boxed = "```text\nHallo\nWelt\n```";
        assert_eq!(without_fence(boxed, "Hello\nworld"), "Hallo\nWelt");
        assert_eq!(
            without_fence(&format!("\n{boxed}\n"), "Hello"),
            "Hallo\nWelt"
        );
        for reply in [
            "Hallo",
            "```\na\n```\nHallo",
            "```\na\n```\n```\nb\n```",
            "```\nHallo",
        ] {
            assert_eq!(without_fence(reply, "Hello"), reply);
        }
        // The source has one itself.
        assert_eq!(without_fence(boxed, "~~~\nHello\n~~~"), boxed);
        let inside = "Starte:\n```sh\nls\n```";
        let reply = format!("````markdown\n{inside}\n````");
        assert_eq!(without_fence(&reply, "Run:\n```sh\nls\n```"), inside);
        // The words around the block are missing, not the box.
        let block = "```sh\nls\n```";
        assert_eq!(without_fence(block, "Run:\n```sh\nls\n```"), block);
    }

    /// Text from a web page has no-break or ideographic spaces there. The
    /// blocks must pair up the same way in both texts.
    #[test]
    fn any_white_space_may_stand_before_a_fence() {
        let code = "```sh\ncargo run --release\n```";
        for space in ["", "  ", "\t", "\u{a0}", "\u{3000}", "\u{2003}\u{202f}"] {
            let source = format!("{space}{code}\n\nRun this first.\n\n{code}");
            assert_eq!(fences(&source).len(), 2, "{space:?}");
            let output = format!("{code}\n\nFühre das zuerst aus.\n\n{code}");
            assert_eq!(repair(&source, &output, true), output, "{space:?}");
        }
    }
}
