//! Parts of a text that must come back as they are: code, addresses,
//! placeholders and tags.
//!
//! Nothing is masked before a request. The reply is compared with the
//! source, and what a model damaged in a recognizable way is put back from
//! the source ([`repair`]). [`crate::checks`] reports the rest.

use std::ops::Range;

use crate::scan::{digit, is_unspaced, is_word, line_end, line_ranges};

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
    match fences(whole).as_slice() {
        [fence] if fence.range == (0..whole.len()) && fences(source).is_empty() => fence.body,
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
const PROSE: [&str; 6] = ["text", "txt", "plain", "plaintext", "markdown", "md"];

impl Fence<'_> {
    /// Whether the content has to come back unchanged. Any other fence is
    /// prose in a box, which is translated and checked like ordinary text.
    fn holds_code(&self) -> bool {
        if let Some(word) = self.info.split_whitespace().next() {
            if !PROSE.contains(&word.to_lowercase().as_str()) {
                return true;
            }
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
/// punctuation, and without the punctuation of the sentence around it.
fn url_length(text: &str) -> usize {
    let end = text
        .find(|c: char| {
            c.is_whitespace()
                || matches!(c, '<' | '>' | '"' | '“' | '”' | '»' | '«')
                || matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}')
        })
        .unwrap_or(text.len());
    let mut url = &text[..end];
    let count = |mark: char| url.matches(mark).count();
    let mut unbalanced = count(')').saturating_sub(count('('));
    while let Some(last) = url.chars().next_back() {
        if last == ')' && unbalanced > 0 {
            unbalanced -= 1;
        } else if !".,;:!?'\"*_".contains(last) {
            break;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
    url.len()
}

fn emails(text: &str, found: &mut Found) {
    let bytes = text.as_bytes();
    let name = |b: &u8| b.is_ascii_alphanumeric() || b"._%+-".contains(b);
    let label = |at: usize| {
        let letters = bytes[at..].iter();
        letters
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
            .count()
    };
    let mut from = 0;
    while let Some(offset) = text[from..].find('@') {
        let sign = from + offset;
        let start = sign
            - bytes[from..sign]
                .iter()
                .rev()
                .take_while(|b| name(b))
                .count();
        let first = label(sign + 1);
        let mut end = sign + 1 + first;
        let mut dots = 0;
        while bytes.get(end) == Some(&b'.') && label(end + 1) > 0 {
            end += 1 + label(end + 1);
            dots += 1;
        }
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
    let mut at = 0;
    while let Some(offset) = text[at..].find(['{', '%']) {
        let sign = at + offset;
        let before = text[..sign].chars().next_back();
        let rest = &text[sign..];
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
    let name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let length = |allowed: &dyn Fn(&u8) -> bool| {
        let letters = rest.as_bytes()[1..].iter().take(41);
        letters.take_while(|b| allowed(b)).count()
    };
    let end = 1 + length(&|b| name(b) || b".:-".contains(b));
    if (2..=41).contains(&end) && rest[end..].starts_with('}') {
        return Some(end + 1);
    }
    let end = 1 + length(&name);
    [",plural,", ", plural,"]
        .iter()
        .find(|rule| end > 1 && rest[end..].starts_with(**rule))
        .map(|rule| end + rule.len())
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

/// `<name attribute="value"/>`. Every attribute needs a value, so that
/// `<your name here>` isn't one.
fn tag_length(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let blanks = |at: usize| {
        let rest = &text[at..];
        rest.len() - rest.trim_start().len()
    };
    let mut at = 1 + usize::from(bytes.get(1) == Some(&b'/'));
    if !bytes.get(at)?.is_ascii_alphabetic() {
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
// Comparing and putting back
// ===================================================================

/// Everything but code blocks, which are compared by their number.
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

/// Everything of `source` that `output` lacks.
pub fn lost(source: &str, output: &str) -> Vec<Lost> {
    let source = unboxed(source);
    let wanted = spans(&source);
    let mut lost = Vec::new();
    if wanted.is_empty() {
        return lost;
    }
    let output = unboxed(output);
    let got = spans(&output);
    for kind in SINGLE {
        let compared = compare(kind, (&source, &wanted), (&output, &got));
        lost.extend(compared.missing.into_iter().map(|span| Lost {
            kind,
            text: source[span.range.clone()].to_string(),
            at: span.range.start,
        }));
    }
    lost
}

/// Whether the source has more fenced blocks than the output.
pub fn lost_fence(source: &str, output: &str) -> bool {
    fences(source).len() > fences(output).len()
}

struct Compared<'a> {
    /// One span for each distinct thing.
    missing: Vec<&'a Span>,
    new: Vec<&'a Span>,
}

type Side<'a> = (&'a str, &'a [Span]);

/// Addresses and code have to be there at least once, because a translator
/// may merge or repeat a mention. Placeholders and tags are syntax, so
/// their number counts.
fn compare<'a>(kind: SpanKind, source: Side<'a>, output: Side<'a>) -> Compared<'a> {
    let of_kind = |side: Side<'a>| side.1.iter().filter(move |span| span.kind == kind);
    if matches!(kind, SpanKind::Placeholder | SpanKind::Tag) {
        let closed = closed_tags(source);
        let mut closed_anywhere = closed_tags(output);
        closed_anywhere.extend(closed.iter().cloned());
        let wanted = count(source, of_kind(source), &closed);
        let got = count(output, of_kind(output), &closed_anywhere);
        let number = |counts: &[(String, usize, &Span)], key: &str| {
            let found = counts.iter().find(|(k, ..)| k == key);
            found.map_or(0, |(_, n, _)| *n)
        };
        let more = |a: &[(String, usize, &'a Span)], b: &[(String, usize, &'a Span)]| {
            let more = a.iter().filter(|(key, n, _)| *n > number(b, key));
            more.map(|(.., span)| *span).collect()
        };
        return Compared {
            missing: more(&wanted, &got),
            new: more(&got, &wanted),
        };
    }
    let text = |side: Side<'a>, span: &Span| &side.0[span.range.clone()];
    let mut missing: Vec<&Span> = Vec::new();
    for span in of_kind(source) {
        let wanted = text(source, span);
        let there = output.0.contains(core(kind, wanted))
            || (kind == SpanKind::InlineCode && !looks_like_code(wanted));
        if !there && missing.iter().all(|m| text(source, m) != wanted) {
            missing.push(span);
        }
    }
    let mut new: Vec<&Span> = Vec::new();
    for span in of_kind(output) {
        let got = text(output, span);
        let known = of_kind(source).any(|s| got.contains(core(kind, text(source, s))));
        if !known && new.iter().all(|n| text(output, n) != got) {
            new.push(span);
        }
    }
    Compared { missing, new }
}

/// What has to be found in the result: code without its marks, and an
/// address without the words that follow it unspaced
/// (`请访问https://example.com了解`).
fn core(kind: SpanKind, text: &str) -> &str {
    match kind {
        SpanKind::InlineCode => text.trim_matches('`').trim(),
        SpanKind::Url => &text[..text.find(is_unspaced).unwrap_or(text.len())],
        _ => text,
    }
}

/// Quoted prose may be translated: `` `Save as` ``. Code has a symbol, a
/// digit, camelCase or is a single lowercase word.
fn looks_like_code(text: &str) -> bool {
    let code = core(SpanKind::InlineCode, text);
    if code.contains("://") || code.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {
        return false;
    }
    let chars: Vec<char> = code.chars().collect();
    let symbol = |c: &char| {
        *c == '_'
            || digit(*c).is_some()
            || !(is_word(*c) || c.is_whitespace() || "-,.!?'’&".contains(*c))
    };
    chars.iter().any(symbol)
        || code.starts_with(['.', '-'])
        || chars
            .windows(2)
            .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase())
        || chars
            .windows(3)
            .any(|w| is_word(w[0]) && w[1] == '.' && is_word(w[2]))
        || (!code.contains(' ')
            && code.chars().any(char::is_lowercase)
            && !code.chars().any(char::is_uppercase))
}

/// `b` and `/b`, in lower case.
fn tag_key(tag: &str) -> &str {
    let name = tag.trim_start_matches('<');
    let end = name
        .bytes()
        .skip(1)
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    &name[..=end]
}

fn closed_tags((text, spans): Side<'_>) -> Vec<String> {
    let tags = spans.iter().filter(|span| span.kind == SpanKind::Tag);
    tags.filter_map(|span| tag_key(&text[span.range.clone()]).strip_prefix('/'))
        .map(str::to_lowercase)
        .collect()
}

/// Tags that stand alone.
const LONE_TAGS: [&str; 6] = ["br", "hr", "img", "p", "li", "input"];

/// How often each placeholder and tag occurs, with its first span. A bare
/// `<word>` is a tag only with its closing partner.
fn count<'a>(
    side: Side<'a>,
    spans: impl Iterator<Item = &'a Span>,
    closed: &[String],
) -> Vec<(String, usize, &'a Span)> {
    let mut counts: Vec<(String, usize, &Span)> = Vec::new();
    for span in spans {
        let text = &side.0[span.range.clone()];
        let key = if span.kind == SpanKind::Tag {
            let key = tag_key(text).to_lowercase();
            let name = key.trim_start_matches('/');
            if !text.contains('=')
                && !LONE_TAGS.contains(&name)
                && !closed.iter().any(|c| c == name)
            {
                continue;
            }
            key
        } else {
            placeholder_key(text)
        };
        match counts.iter_mut().find(|(k, ..)| *k == key) {
            Some((_, n, _)) => *n += 1,
            None => counts.push((key, 1, span)),
        }
    }
    counts
}

/// `%2$s … %1$s` equals `%s … %s`: a translation may change the order.
fn placeholder_key(text: &str) -> String {
    match conversion_type(text) {
        Some(kind) => format!("%{kind}"),
        None => text.to_string(),
    }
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

/// Put back what the model changed in a way that leaves no doubt what it
/// was: the content of code blocks, and the one thing of a kind that is
/// missing where exactly one new thing of that kind stands. Everything
/// else stays as it is; no repair guesses a position.
pub fn repair(source: &str, output: &str) -> String {
    let mut output = restore_code_blocks(source, output);
    let source = unboxed(source);
    let wanted = spans(&source);
    for kind in SINGLE {
        if wanted.iter().any(|span| span.kind == kind) {
            if let Some(repaired) = put_back(kind, (&source, &wanted), &output) {
                output = repaired;
            }
        }
    }
    output
}

fn restore_code_blocks(source: &str, output: &str) -> String {
    let (wanted, got) = (fences(source), fences(output));
    let mut out = output.to_string();
    if wanted.len() == got.len() {
        for (from, to) in wanted.iter().zip(&got).rev() {
            if from.holds_code() {
                out.replace_range(to.range.clone(), &source[from.range.clone()]);
            }
        }
    }
    out
}

/// `output` with the one new thing replaced by the missing one, or `None`.
fn put_back(kind: SpanKind, source: Side<'_>, output: &str) -> Option<String> {
    let visible = unboxed(output);
    let got = spans(&visible);
    let compared = compare(kind, source, (&visible, &got));
    // The opening and the closing tag of one name are one thing.
    let id = |side: Side<'_>, span: &Span| {
        let text = &side.0[span.range.clone()];
        match kind {
            SpanKind::Tag => tag_key(text).trim_start_matches('/').to_lowercase(),
            SpanKind::Placeholder => placeholder_key(text),
            _ => text.to_string(),
        }
    };
    let missing = only(compared.missing.iter().map(|span| id(source, span)))?;
    let new = only(compared.new.iter().map(|span| id((&visible, &got), span)))?;
    let originals = source
        .1
        .iter()
        .filter(|span| span.kind == kind && id(source, span) == missing)
        .map(|span| &source.0[span.range.clone()]);
    let mut originals: Vec<&str> = originals.collect();
    originals.sort_unstable();
    originals.dedup();

    let mut out = output.to_string();
    for span in got.iter().rev() {
        if span.kind == kind && id((&visible, &got), span) == new {
            let was = &visible[span.range.clone()];
            out.replace_range(span.range.clone(), &replacement(kind, &originals, was)?);
        }
    }
    let visible = unboxed(&out);
    let got = spans(&visible);
    let repaired = compare(kind, source, (&visible, &got)).missing.is_empty();
    repaired.then_some(out)
}

/// The one distinct value, or `None` if there are none or several.
fn only(mut values: impl Iterator<Item = String>) -> Option<String> {
    let first = values.next()?;
    values.all(|value| value == first).then_some(first)
}

fn replacement(kind: SpanKind, originals: &[&str], was: &str) -> Option<String> {
    let original = *originals.first()?;
    match kind {
        SpanKind::Placeholder => match (conversion_type(original), conversion_type(was)) {
            // Keep the position: `%2$d` → `%2$s`.
            (Some(kind), Some(_)) => Some(format!("{}{kind}", &was[..was.len() - 1])),
            _ => (originals.len() == 1).then(|| original.to_string()),
        },
        SpanKind::Tag => {
            let name = |tag| tag_key(tag).trim_start_matches('/').len();
            let from = tag_key(original).trim_start_matches('/');
            let start = was.len() - was.trim_start_matches(['<', '/']).len();
            Some(format!(
                "{}{from}{}",
                &was[..start],
                &was[start + name(was)..]
            ))
        }
        SpanKind::InlineCode => {
            // A quoted sentence is no damaged identifier.
            let words = |text: &str| text.split_whitespace().count();
            let alike = !was.contains(['\r', '\n']) && words(was) <= words(original) + 2;
            alike.then(|| original.to_string())
        }
        // Where does the address end, and where do the words begin?
        SpanKind::Url if original.contains(is_unspaced) => None,
        _ => Some(original.to_string()),
    }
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
        let output = repair(source, output);
        lost(source, &output).into_iter().map(|l| l.text).collect()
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
        ] {
            assert_eq!(found(text), expected, "{text}");
        }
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
        assert_eq!(
            found("{count, plural, one {# file} other {# files}}"),
            [(Placeholder, "{count, plural,")]
        );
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
        ] {
            assert_eq!(found(&format!("a {text} b")), [(Tag, text)]);
        }
        for text in ["a < b > c", "<3", "<your name here>", "<größe>", "<a b"] {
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
            (
                "Hello {name} and {day}",
                "Hallo [Name] und {day}",
                vec!["{name}"],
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
    }

    #[test]
    fn what_a_model_changed_recognizably_is_put_back() {
        for (source, output, expected) in [
            ("Hello {name}", "Hallo {isim}", "Hallo {name}"),
            (
                "Hello {name}, {name}!",
                "Hallo {isim}, {isim}!",
                "Hallo {name}, {name}!",
            ),
            ("Hello %1$s, %2$s", "Hallo %2$d, %1$d", "Hallo %2$s, %1$s"),
            (
                "<b class=\"x\">Hi</b> <i>you</i>",
                "<strong class=\"x\">Hallo</strong> <i>du</i>",
                "<b class=\"x\">Hallo</b> <i>du</i>",
            ),
            (
                "See https://a.example/x_y?z=1.",
                "Siehe https://a.example/x\\_y?z=1.",
                "Siehe https://a.example/x_y?z=1.",
            ),
            (
                "See https://a.example/x?y=1 now",
                "Siehe https://a.example/x",
                "Siehe https://a.example/x?y=1",
            ),
            (
                "Mail a@b.example",
                "Mail an a@b.beispiel",
                "Mail an a@b.example",
            ),
            (
                "Set `user_name`.",
                "Setze `benutzer_name`.",
                "Setze `user_name`.",
            ),
            (
                "Set `user_name`.",
                "`kullanıcı adı` yaz.",
                "`user_name` yaz.",
            ),
            (
                "Run:\n```bash\nrm x # delete\n```\nDone.",
                "Starte:\n```bash\nrm x # löschen\n```\nFertig.",
                "Starte:\n```bash\nrm x # delete\n```\nFertig.",
            ),
        ] {
            assert_eq!(repair(source, output), expected);
        }
    }

    #[test]
    fn a_doubtful_change_is_left_alone() {
        for (source, output) in [
            // Two are missing.
            ("Hello {name}, {day}", "Hallo {isim}, {gün_x}"),
            ("Hello {name}, {day}", "Hallo {isim}"),
            // One is missing and two are new.
            ("Hello {name}", "Hallo {isim} {ad}"),
            // A letter in a box is a translation.
            (
                "```\nDear customer,\nyour order has shipped.\n```",
                "```\nSehr geehrter Kunde,\nIhre Bestellung ist unterwegs.\n```",
            ),
            // Blocks can't be told apart when one is gone.
            ("```sh\na\n```\n```sh\nb\n```", "```sh\nc\n```"),
            // Renaming the new tag would not bring the closing one back.
            ("<b>Hi</b>", "<b>Hallo<strong x=1>"),
            // A quoted sentence is not the identifier.
            (
                "Set `user_name` now.",
                "Setze es `und zwar so bald wie möglich`.",
            ),
            // Where the address ends is unclear.
            (
                "请访问https://a.example/x了解",
                "Visit https://a.example/y to learn",
            ),
            // Another mention with words next to it is not the lost one.
            (
                "https://a.example/x https://b.example/y",
                "参见https://a.example/x了解更多",
            ),
        ] {
            assert_eq!(repair(source, output), output, "{source}");
        }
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
            assert_eq!(repair(&source, &output), output, "{space:?}");
        }
    }
}
