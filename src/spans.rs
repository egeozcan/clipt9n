//! Parts of a text that must come back as they are: code, addresses,
//! placeholders and tags.
//!
//! Nothing is masked before a request, and nothing in a reply is changed.
//! The reply is compared with the source, and [`crate::checks`] reports what
//! is missing.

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
    /// `@anna_b`. Only [`lost`] looks for them.
    Handle,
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

/// The text without its placeholders and tags.
pub(crate) fn without_names(text: &str) -> String {
    let is_name = |span: &Span| matches!(span.kind, SpanKind::Placeholder | SpanKind::Tag);
    let mut out = String::new();
    let mut from = 0;
    for span in spans(text).into_iter().filter(is_name) {
        out.push_str(&text[from..span.range.start]);
        from = span.range.end;
    }
    out + &text[from..]
}

fn blank(text: &mut String, range: Range<usize>) {
    let spaces = " ".repeat(range.len());
    text.replace_range(range, &spaces);
}

/// Whether there is nothing but code blocks.
fn is_only_blocks(text: &str) -> bool {
    let fences = fences(text);
    let mut around = text.to_string();
    for fence in &fences {
        blank(&mut around, fence.range.clone());
    }
    !fences.is_empty() && !around.contains(char::is_alphanumeric)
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

/// How a programming language writes what may be translated in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Writing {
    /// Begins a comment.
    comment: &'static str,
    /// Stand around a text.
    quotes: &'static str,
}

const fn writing(comment: &'static str, quotes: &'static str) -> Writing {
    Writing { comment, quotes }
}

/// The programming languages in which a changed word is damage.
///
/// Others are compared by nothing but the number of their blocks. In YAML,
/// HTML, a table, a diagram, a log or whatever else a label names, words can
/// be text that nothing marks.
const LANGUAGES: [(Writing, &str); 8] = [
    (
        writing("//", "\"'"),
        "c h cpp c++ cc hpp cs csharp c# css scss less dart go golang gradle groovy java \
         javascript js json json5 jsonc kotlin kt objc objective-c php proto protobuf solidity \
         swift ts typescript zig",
    ),
    (writing("//", "\""), "rs rust scala"),
    (
        writing("#", "\"'"),
        "awk bash cmake docker dockerfile elixir ex fish gdscript graphql hcl jl julia make \
         makefile nginx nix perl pl po powershell ps1 py python python3 r rb ruby sh shell \
         terraform tf zsh",
    ),
    (
        writing("--", "\"'"),
        "ada elm haskell hs lua mysql pgsql plsql postgresql sql sqlite vhdl",
    ),
    (writing("%", "\"'"), "erl erlang matlab octave prolog"),
    (writing(";", "\"'"), "asm nasm"),
    (writing(";", "\""), "clj clojure elisp lisp scheme"),
    (writing("'", "\""), "vb vba vbnet vbs"),
];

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

/// Whether the place is in a fenced block.
pub(crate) fn is_in_block(text: &str, at: usize) -> bool {
    fences(text).iter().any(|block| block.range.contains(&at))
}

/// Info strings of fences that hold prose.
const PROSE: [&str; 4] = ["markdown", "md", "email", "mail"];

/// Info strings that say nothing: often the output of a program, which is
/// rightly left as it is.
const ANYTHING: [&str; 4] = ["text", "txt", "plain", "plaintext"];

/// How programs begin a message. People begin theirs with a capital.
const REPORTS: [&str; 6] = ["error:", "warning:", "fatal:", "hint:", "note:", "usage:"];

impl Fence<'_> {
    /// `rust` in `rust,ignore`
    fn label(&self) -> String {
        let end = |c: char| c.is_whitespace() || ",:{".contains(c);
        let label = self.info.split(end).next().unwrap_or_default();
        label.to_lowercase()
    }

    /// `None` if it isn't known to be a programming language, or if tags are
    /// mixed in, which can have text between them.
    fn writing(&self) -> Option<Writing> {
        let label = self.label();
        let known = |names: &str| names.split(' ').any(|name| name == label);
        let mut languages = LANGUAGES.iter().filter(|(_, names)| known(names));
        let (writing, _) = languages.next().filter(|_| !self.body.contains("</"))?;
        Some(*writing)
    }

    /// Whether it is left out where words and numbers are compared. Any
    /// other fence is prose in a box, which is checked like ordinary text.
    fn holds_code(&self) -> bool {
        let label = self.label();
        if !self.info.is_empty() && !ANYTHING.contains(&label.as_str()) {
            return !PROSE.contains(&label.as_str());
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
        || REPORTS.iter().any(|word| trimmed.starts_with(word))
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
    const STOPS: &str = "<>|`\"“”„«»‘’…–—";
    const AFTER: &[char] = &['.', ',', ';', ':', '!', '?', '\'', '*', '_'];
    let stop = |c: char| {
        c.is_whitespace()
            || STOPS.contains(c)
            || matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}')
    };
    let end = text.find(stop).unwrap_or(text.len());
    // A bracket that wasn't opened in the address is not part of it.
    let (mut round, mut square) = (0, 0);
    let closed = text[..end].bytes().position(|b| {
        round += i32::from(b == b'(') - i32::from(b == b')');
        square += i32::from(b == b'[') - i32::from(b == b']');
        round < 0 || square < 0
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

/// Handles that are ordinary words, or stand for others.
const NO_NAMES: [&str; 14] = [
    "all",
    "alle",
    "channel",
    "everybody",
    "everyone",
    "here",
    "herkes",
    "home",
    "team",
    "todos",
    "tous",
    "user",
    "username",
    "work",
];

/// `@anna_b`, but not `me@home`, `@Müller` or `@5pm`.
fn handles(text: &str, found: &mut Found) {
    for (at, _) in text.match_indices('@') {
        let mut before = text[..at].chars().rev();
        let is_inside = |c: char| is_email_letter(c) || c == '/' || c == '@';
        let rest = &text[at + 1..];
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || "_.-".contains(c)));
        let (name, after) = rest.split_at(end.unwrap_or(rest.len()));
        let name = name.trim_end_matches(['.', '-']);
        let word = name.trim_end_matches(|c: char| c.is_ascii_digit());
        let goes_on = after.starts_with(is_email_letter);
        if (2..=64).contains(&name.len())
            && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && !before.next().is_some_and(is_inside)
            && !goes_on
            && !NO_NAMES.contains(&word.to_ascii_lowercase().as_str())
        {
            found.add(at..at + 1 + name.len(), SpanKind::Handle);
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
        if let Some(length) = gap(rest) {
            at = sign + length;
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

/// `{{c1::house}}` on a flash card: a gap, and the text that is in it.
fn gap(rest: &str) -> Option<usize> {
    let inner = rest.strip_prefix("{{")?;
    let end = on_this_line(inner, "}}")?;
    inner[..end].contains("::").then_some(2 + end + 2)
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
    if let Some(double) = rest.strip_prefix("{{") {
        if let Some(end) = on_this_line(double, "}}") {
            return Some(2 + end + 2);
        }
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
const SINGLE: [SpanKind; 6] = [
    SpanKind::InlineCode,
    SpanKind::Url,
    SpanKind::Email,
    SpanKind::Placeholder,
    SpanKind::Tag,
    SpanKind::Handle,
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

/// [`spans`], and every `@name`.
fn with_handles(text: &str) -> Vec<Span> {
    let mut found = Found {
        spans: spans(text),
        fresh: Vec::new(),
    };
    handles(text, &mut found);
    found.settle();
    found.spans
}

/// What `output` lacks of `source`. Addresses and code have to be there at
/// least once, because a translator may merge or repeat a mention.
pub fn lost(source: &str, output: &str, often: Often) -> Vec<Lost> {
    let source = unboxed(source);
    let mut wanted = with_handles(&source);
    let mut lost = Vec::new();
    if wanted.is_empty() {
        return lost;
    }
    let output = unboxed(output);
    let mut got = with_handles(&output);
    let blocks = |spans: &[Span]| spans.iter().filter(|s| s.kind == SpanKind::Fence).count();
    // A lost block is reported as such.
    if blocks(&wanted) <= blocks(&got) {
        wanted.extend(addresses_in_code(&source));
        got.extend(addresses_in_code(&output));
    }
    for kind in SINGLE {
        let (source, output) = ((&*source, &*wanted), (&*output, &*got));
        let missing = match kind {
            SpanKind::Placeholder | SpanKind::Tag => missing_syntax(kind, source, output, often),
            SpanKind::Handle => missing_handles(source, output),
            _ => missing_mentions(kind, source, output),
        };
        lost.extend(missing.into_iter().take(MAX_LOST).map(|span| Lost {
            kind,
            text: source.0[span.range.clone()].to_string(),
            at: span.range.start,
        }));
    }
    lost
}

/// What [`lost`] named, to be counted.
pub(crate) struct Name<'a> {
    kind: SpanKind,
    text: &'a str,
    key: String,
}

impl<'a> Name<'a> {
    pub(crate) fn of(name: &'a str) -> Option<Self> {
        let [span]: [Span; 1] = with_handles(name).try_into().ok()?;
        let text = &name[span.range.clone()];
        let key = counted_as((&span, text));
        let kind = span.kind;
        Some(Self { kind, text, key })
    }
}

/// Equal for two that count as the same.
fn counted_as((span, text): (&Span, &str)) -> String {
    match span.kind {
        SpanKind::Placeholder | SpanKind::Tag => Syntax::of((span, text)).key(),
        SpanKind::Handle => text.to_lowercase(),
        kind => key(kind, text),
    }
}

/// A text in which names are counted.
pub(crate) struct Counted<'a> {
    text: std::borrow::Cow<'a, str>,
    spans: Vec<Span>,
}

impl<'a> Counted<'a> {
    pub(crate) fn source(text: &'a str) -> Self {
        let mut counted = Self::line(text);
        let in_code = addresses_in_code(&counted.text);
        counted.spans.extend(in_code);
        counted
    }

    /// A line of the result.
    pub(crate) fn line(text: &'a str) -> Self {
        let text = unboxed(text);
        let spans = with_handles(&text);
        Self { text, spans }
    }

    fn all(&self, kind: SpanKind) -> impl Iterator<Item = String> + '_ {
        of_kind(kind, (&self.text, &self.spans)).map(counted_as)
    }

    /// How often it has exactly this.
    pub(crate) fn times(&self, name: &Name<'_>) -> usize {
        self.all(name.kind).filter(|key| *key == name.key).count()
    }

    /// How often it has this as a whole, maybe without the marks for code
    /// or with what German glues to a handle.
    pub(crate) fn times_kept(&self, name: &Name<'_>) -> usize {
        match name.kind {
            SpanKind::Fence => 0,
            SpanKind::Placeholder | SpanKind::Tag => self.times(name),
            SpanKind::Handle => {
                let is_it = |key: &String| {
                    let rest = key.strip_prefix(&name.key);
                    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
                };
                self.all(name.kind).filter(is_it).count()
            }
            SpanKind::InlineCode | SpanKind::Url | SpanKind::Email => {
                let core = core(name.kind, name.text);
                let places = self.text.match_indices(core);
                let places = places.filter(|(at, _)| is_whole(&self.text, *at..at + core.len()));
                self.times(name).max(places.count())
            }
        }
    }
}

/// The addresses in code blocks, also those in a comment or in quotes. Of
/// `https://example.com/your-page`, which only stands for another one, the
/// path may be translated.
fn addresses_in_code(text: &str) -> Vec<Span> {
    let mut all = Vec::new();
    for block in fences(text) {
        let mut found = Found::default();
        urls(block.body, &mut found);
        found.settle();
        emails(block.body, &mut found);
        found.settle();
        let start = block.body.as_ptr() as usize - text.as_ptr() as usize;
        for Span { mut range, kind } in found.spans {
            let address = &block.body[range.clone()];
            let host = &address[..host_end(address)];
            let mut examples = ["example.com", "example.org", "example.net"].iter();
            let stands_for_another = examples.any(|example| {
                let before = host.strip_suffix(example);
                before.is_some_and(|before| before.ends_with(['.', '/', '@']))
            });
            if stands_for_another {
                if kind == SpanKind::Email {
                    continue;
                }
                range.end = range.start + host.len();
            }
            all.push(Span {
                range: range.start + start..range.end + start,
                kind,
            });
        }
    }
    all
}

type Side<'a> = (&'a str, &'a [Span]);

fn of_kind<'a>(kind: SpanKind, side: Side<'a>) -> impl Iterator<Item = (&'a Span, &'a str)> {
    let spans = side.1.iter().filter(move |span| span.kind == kind);
    spans.map(move |span| (span, &side.0[span.range.clone()]))
}

/// One span for each address or piece of code that isn't in the output.
fn missing_mentions<'a>(kind: SpanKind, source: Side<'a>, output: Side<'_>) -> Vec<&'a Span> {
    let keys = |side| -> HashSet<String> {
        let texts = of_kind(kind, side).map(|(_, text)| key(kind, text));
        texts.collect()
    };
    let (wanted, there) = (keys(source), keys(output));
    // Words in marks for code that can be translations of some.
    let mut new = there.difference(&wanted).count();
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    // Most often they come in the same order.
    let mut last = 0;
    for (span, text) in of_kind(kind, source) {
        let key = key(kind, text);
        if missing.len() == MAX_LOST || there.contains(&key) || !seen.insert(key) {
            continue;
        }
        let core = core(kind, text);
        let is_code = is_surely_code(core) || is_version_or_key(core);
        let is_word = kind == SpanKind::InlineCode && !is_code;
        if is_word && !is_lowercase_word(core) {
            continue;
        }
        let find = |from: usize| {
            let places = output.0[from..].match_indices(core);
            let mut places = places.map(|(at, _)| from + at);
            let anywhere = kind == SpanKind::InlineCode;
            places.find(|at| anywhere || is_whole(output.0, *at..at + core.len()))
        };
        match find(last).or_else(|| find(0)) {
            Some(at) => last = at,
            None if is_word && new > 0 => new -= 1,
            None => missing.push(span),
        }
    }
    missing
}

/// The handles that aren't in the output. A hyphen can belong to one, or to
/// what German glues to it: `@anna_b-Account`.
fn missing_handles<'a>(source: Side<'a>, output: Side<'_>) -> Vec<&'a Span> {
    let there = of_kind(SpanKind::Handle, output).map(|(_, text)| text.to_lowercase());
    let there: HashSet<String> = there.collect();
    let hyphens = |text: &str| -> Vec<usize> { text.match_indices('-').map(|(i, _)| i).collect() };
    let mut starts: HashSet<&str> = there.iter().map(String::as_str).collect();
    for text in &there {
        starts.extend(hyphens(text).into_iter().map(|at| &text[..at]));
    }
    let mut seen = HashSet::new();
    let wanted = of_kind(SpanKind::Handle, source).filter(|(_, text)| {
        let text = text.to_lowercase();
        let is_there = starts.contains(text.as_str())
            || hyphens(&text)
                .into_iter()
                .any(|at| there.contains(&text[..at]));
        !is_there && seen.insert(text)
    });
    wanted.map(|(span, _)| span).collect()
}

/// Whether the address found here is not a part of another one:
/// `https://a.example/1` is no address in `https://a.example/12`.
fn is_whole(text: &str, range: Range<usize>) -> bool {
    let mut after = text[range.end..].chars();
    let next = match after.next() {
        Some('.' | '/') => after.next(),
        next => next,
    };
    let before = text[..range.start].chars().next_back();
    let goes_on = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    !goes_on(next) && !goes_on(before)
}

/// Equal for two that mean the same: `HTTPS://A.example/` and
/// `https://a.example`.
fn key(kind: SpanKind, text: &str) -> String {
    let core = core(kind, text);
    match kind {
        SpanKind::Url => {
            let (host, path) = core.split_at(host_end(core));
            host.to_lowercase() + path.strip_suffix('/').unwrap_or(path)
        }
        SpanKind::Email => core.to_lowercase(),
        _ => core.to_string(),
    }
}

/// Where the path of an address begins.
fn host_end(address: &str) -> usize {
    let host = address.find("://").map_or(0, |at| at + 3);
    let path = address[host..].find(['/', '?', '#']);
    path.map_or(address.len(), |at| host + at)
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

/// Whether it has a character that only code has: `a.b`, `x_y`, `--all`,
/// `getName`, `f()`. Everything else can be a label or a message that is
/// rightly translated: `` `File > Save as` ``, `` `Yes/No` ``, `` `2 weeks` ``.
fn is_surely_code(code: &str) -> bool {
    if code.contains("://") {
        return true;
    }
    if code.chars().any(|c| !c.is_ascii() && c.is_alphabetic()) {
        return false;
    }
    let one_word = !code.contains(char::is_whitespace);
    let sign = |before: char, c: char, after: char| {
        let number = |c: char| digit(c).is_some();
        let inside = is_word(before) && is_word(after) && !(number(before) && number(after));
        match c {
            '_' | '=' | '{' | '}' | ';' | '\\' | '^' | '@' | '`' => true,
            '&' | '|' => after == c,
            '<' => after.is_alphabetic() || after == '/',
            '>' => before == '-',
            '*' => after == '.' || after == '/',
            // Not "file(s)".
            '(' | '[' => is_word(before) && !after.is_alphabetic(),
            // "#3", "~5 min", "-5 °C", "$5"
            '#' | '$' | '%' => after.is_alphabetic(),
            '~' => after == '/',
            '.' => inside || before == ' ' && after.is_alphabetic(),
            ':' => inside || after == ':',
            '-' => before == ' ' && after != ' ' && !number(after),
            '/' => (before == ' ') != (after == ' '),
            _ => one_word && before.is_ascii_lowercase() && c.is_ascii_uppercase(),
        }
    };
    // "9 a.m."
    let is_short = |word: &&str| word.ends_with('.') && word.split('.').all(|part| part.len() < 2);
    let words = code.split_whitespace().filter(|word| !is_short(word));
    let around = [vec![""], words.collect(), vec![""]].concat().join(" ");
    let around: Vec<char> = around.chars().collect();
    around.windows(3).any(|w| sign(w[0], w[1], w[2]))
        // `src/app/main`, but not `Yes/No/Maybe`
        || one_word && code.matches('/').count() > 1 && !code.starts_with(char::is_uppercase)
        || !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit())
}

/// `v2`, `F5`, `utf-8`, `1.2.3`, but not `10am`, `5.5`, `24.12.2026`.
fn is_version_or_key(code: &str) -> bool {
    let mut parts = code.split('.');
    let numbers = parts.clone().count() > 2
        && parts.all(|part| part.len() < 4 && part.starts_with(|c: char| c.is_ascii_digit()));
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    code.chars().all(allowed)
        && (numbers
            || code.starts_with(|c: char| c.is_ascii_alphabetic())
                && code.contains(|c: char| c.is_ascii_digit()))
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

impl<'a> Syntax<'a> {
    fn of((span, text): (&'a Span, &'a str)) -> Self {
        let name = if span.kind == SpanKind::Tag {
            let start = 1 + usize::from(text.starts_with("</"));
            start..start + name_length(&text[start..])
        } else {
            0..text.len()
        };
        Self { span, text, name }
    }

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
    let all = of_kind(kind, side).map(Syntax::of);
    if kind == SpanKind::Placeholder {
        return all.collect();
    }
    let closed = |side: Side<'_>| {
        let tags = of_kind(kind, side).filter_map(|(_, text)| text.strip_prefix("</"));
        let names = tags.map(|tag| tag[..name_length(tag)].to_lowercase());
        names.collect::<HashSet<String>>()
    };
    let mut names = closed(side);
    names.extend(other.map(closed).unwrap_or_default());
    all.filter(|tag| {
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

/// Whether the source has more fenced blocks than the output.
pub fn lost_fence(source: &str, output: &str) -> bool {
    fences(source).len() > fences(output).len()
}

/// Whether the code in a labelled block is gone or changed. Comments and
/// what is in quotes may be translated.
pub fn changed_code(source: &str, output: &str) -> bool {
    let got = fences(output);
    // Its blocks, read like the source's: the label can have changed.
    let mut there: HashMap<Writing, HashSet<String>> = HashMap::new();
    fences(source).iter().any(|block| {
        let Some(writing) = block.writing() else {
            return false;
        };
        let code = code_of(block.body, writing);
        let read = || got.iter().map(|block| code_of(block.body, writing));
        let there = there.entry(writing).or_insert_with(|| read().collect());
        !there.contains(&code)
    })
}

/// Comments and texts that go over several lines.
const OVER_LINES: [(&str, &str); 7] = [
    ("/*", "*/"),
    ("\"\"\"", "\"\"\""),
    ("'''", "'''"),
    ("--[[", "]]"),
    ("{-", "-}"),
    ("<#", "#>"),
    ("`", "`"),
];

/// The words of the code in a block, line by line, without comments and
/// without what is in quotes.
fn code_of(block: &str, writing: Writing) -> String {
    let Writing { comment, quotes } = writing;
    // Elsewhere `<<` moves bits.
    let document = if comment == "//" { "<<<" } else { "<<" };
    // Quotes in a shell and in SQL.
    let goes_over_lines = matches!(comment, "#" | "--");
    let mut code = String::new();
    // A mark without its partner in the rest has none further on.
    let mut open = OVER_LINES.to_vec();
    let mut line_end = None;
    let mut at = 0;
    while let Some(c) = block[at..].chars().next() {
        let rest = &block[at..];
        if line_end.is_none_or(|end| end < at) {
            line_end = Some(at + rest.find(['\r', '\n']).unwrap_or(rest.len()));
        }
        let line = &rest[..line_end.map_or(0, |end| end - at)];
        let mut long = None;
        if let Some(i) = open.iter().position(|(mark, _)| rest.starts_with(mark)) {
            let (mark, close) = open[i];
            long = rest[mark.len()..].find(close);
            long = long.map(|end| mark.len() + end + close.len());
            if long.is_none() {
                open.swap_remove(i);
            }
        }
        let skipped = long
            .or_else(|| rest.starts_with(comment).then_some(line.len()))
            .or_else(|| quoted(line, quotes, &code))
            .or_else(|| quoted(if goes_over_lines { rest } else { "" }, quotes, &code))
            .or_else(|| here_document(rest, document))
            .or_else(|| echoed(line, &code));
        if skipped.is_none() {
            code.push(c);
        }
        at += skipped.unwrap_or(c.len_utf8());
    }
    let lines = code.split(['\r', '\n']);
    let lines = lines.map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "));
    let lines: Vec<String> = lines.filter(|line| !line.is_empty()).collect();
    lines.join("\n")
}

/// The length of the text in quotes at the start of `line`. `before`: the
/// code in front of it. The mark in "don't" is an apostrophe, but the one in
/// `f'{name}'` isn't.
fn quoted(line: &str, quotes: &str, before: &str) -> Option<usize> {
    let mark = line.chars().next().filter(|c| quotes.contains(*c))?;
    let mut word = before.chars().rev().take_while(|c| is_word(*c));
    let is_prefix = word.by_ref().take(2).all(|c| "rbfuRBFU".contains(c));
    if mark == '\'' && !(is_prefix && word.next().is_none()) {
        return None;
    }
    let mut escaped = false;
    let inside = line[1..].find(|c| {
        let ends = c == mark && !escaped;
        escaped = c == '\\' && !escaped;
        ends
    });
    // A path can end with a backslash.
    let end = inside.or_else(|| line[1..].find(mark))?;
    Some(1 + end + 1)
}

/// `echo` and the text after it that needs no quotes in a shell.
fn echoed(line: &str, before: &str) -> Option<usize> {
    let text = line.strip_prefix("echo ")?;
    if before.ends_with(is_word) {
        return None;
    }
    let mut last = ' ';
    let end = text.find(|c| {
        let ends = "\";|>&".contains(c) || c == '\'' && !is_word(last);
        last = c;
        ends
    });
    Some(line.len() - text.len() + end.unwrap_or(text.len()))
}

/// `<<EOF` and everything up to the line `EOF`.
fn here_document(rest: &str, mark: &str) -> Option<usize> {
    let word = rest.strip_prefix(mark)?;
    let word = word.trim_start_matches(['<', '-', '~', ' ', '"', '\'']);
    let word = &word[..word.find(|c| !is_word(c)).unwrap_or(word.len())];
    if !word.starts_with(char::is_alphabetic) {
        return None;
    }
    let ends_line = |text: &str| text.is_empty() || text.starts_with(['\r', '\n', ';']);
    let mut places = rest.match_indices(word);
    let (end, _) = places.find(|(at, _)| {
        let before = rest[..*at].trim_end_matches([' ', '\t']);
        before.ends_with(['\r', '\n']) && ends_line(&rest[at + word.len()..])
    })?;
    Some(end + word.len())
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
        let lost = lost(source, output, Often::AsBefore);
        lost.into_iter().map(|l| l.text).collect()
    }

    #[test]
    fn a_span_is_counted_as_a_whole() {
        for (span, text, times) in [
            ("https://a.example/1", "Siehe https://a.example/1.", 1),
            ("https://a.example/1", "Siehe HTTPS://A.example/1/", 1),
            ("https://a.example/1", "Siehe https://a.example/12", 0),
            ("anna@a.example", "An hanna@a.example", 0),
            ("anna@a.example", "An Anna@a.example", 1),
            ("`npm test`", "mit npm test", 1),
            ("`test`", "mit `tests`", 0),
            ("{name}", "{name} und {names}, {name}", 2),
            ("%1$s", "%s und %d", 1),
            ("<b>", "<b>fett</b>", 1),
            ("</b>", "<b>fett", 0),
            ("@anna_b", "@Anna_B-Konto, @anna_bc", 1),
            ("@anna_b", "@anna_bc", 0),
            (
                "https://a.example/1",
                "https://a.example/1 (https://a.example/1)",
                2,
            ),
            ("`npm test`", "`npm test` und npm test", 2),
            ("@anna_b", "@anna_b und @anna_b-Konto", 2),
        ] {
            let name = Name::of(span).unwrap();
            let count = Counted::line(text).times_kept(&name);
            assert_eq!(count, times, "{span}: {text}");
        }
        for (span, text, times) in [
            (
                "https://a.example/1",
                "https://a.example/1, HTTPS://A.example/1",
                2,
            ),
            (
                "https://a.example/1",
                "https://a.example/1\n```\nhttps://a.example/1\n```",
                2,
            ),
            ("`cancel`", "`cancel` und cancel", 1),
            ("@anna_b", "@anna_b, @Anna_B", 2),
            ("{name}", "{name} und {name}", 2),
        ] {
            let name = Name::of(span).unwrap();
            let count = Counted::source(text).times(&name);
            assert_eq!(count, times, "{span}: {text}");
        }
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
            (true, "user_name"),
            (true, "--dry-run"),
            (true, "ls -la"),
            (true, "a.b"),
            (true, ".env"),
            (true, "parseInt"),
            (true, "x = 1"),
            (true, "https://a.example"),
            (true, "Error_1 x"),
            (true, "Get()"),
            (true, "a[0]"),
            (true, "$HOME"),
            (true, "#include"),
            (true, "std::fs"),
            (true, "key:value"),
            (true, "/etc"),
            (true, "~/x"),
            (true, "src/app/main"),
            (true, "*.txt"),
            (true, "a && b"),
            (true, "<div>"),
            (true, "f(1)"),
            (true, "x->y"),
            (true, "404"),
            (false, "v2"),
            (false, "cancel"),
            (false, "File > Save as"),
            (false, "Error: file not found"),
            (false, "error 404: not found"),
            (false, "Page 2"),
            (false, "Settings…"),
            (false, "Sign in (free)"),
            (false, "Save as"),
            (false, "save as"),
            (false, "Yes/No/Maybe"),
            (false, "Yes | No"),
            (false, "file(s) selected"),
            (false, "9 a.m."),
            (false, ">> Next"),
            (false, "*required"),
            (false, "Save & close"),
            (false, "+ Add item"),
            (false, "- Remove"),
            (false, "* required"),
            (false, "Name *"),
            (false, "# Title"),
            (false, "12:30"),
            (false, "$5/month"),
            (false, "-5 °C"),
            (false, "größe_x"),
        ] {
            assert_eq!(is_surely_code(text), code, "{text}");
        }
    }

    /// `` `done` `` can be a state that people read or a value.
    #[test]
    fn words_in_marks_for_code_may_be_translated() {
        for (source, output, expected) in [
            ("Move it to `done`", "Schieb es nach `erledigt`", vec![]),
            ("Move it to `done`", "Schieb es ans Ende", vec!["`done`"]),
            (
                "Write `yes` or `no`",
                "Schreib `ja` oder nein",
                vec!["`no`"],
            ),
            // The new one is what became of the other.
            ("Set `x_y` to `done`", "Setz `x_y` auf `fertig`", vec![]),
            ("Set `x_y`", "Setz `x_z`", vec!["`x_y`"]),
            ("Click `Yes/No`", "Klick auf `Ja/Nein`", vec![]),
            ("Click `Save as`", "Klick auf den Knopf", vec![]),
        ] {
            assert_eq!(lost_texts(source, output), expected, "{source} | {output}");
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
            // Text on a flash card.
            "The {{c1::dog}} sleeps",
            "{{c1::dog::animal}} and {{c2::cat}}",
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
                "text",
                "Note: the office is closed.\nSee you on Monday.",
            ),
            (true, "text", "error: the plugin isn't installed"),
            (
                true,
                "Text",
                "error: x@2.1.0 is not installed\nhint: run \"weave enable x --version 2.1.0\"",
            ),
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
            // The same address, written in another way.
            (
                "HTTPS://A.example/ and Anna@A.example",
                "https://a.example und anna@a.example",
                vec![],
            ),
            ("See http://a.example.", "Siehe http://a.example/", vec![]),
            (
                "See http://a.example/X",
                "Siehe http://a.example/x",
                vec!["http://a.example/X"],
            ),
            (
                "Die [www.a.example](https://www.a.example)-Seite",
                "The [www.a.example](https://www.a.example) page",
                vec![],
            ),
            // It goes on, so it is another one.
            (
                "Mail bob@a.example",
                "An jbob@a.example",
                vec!["bob@a.example"],
            ),
            ("Mail bob@a.co", "An bob@a.com", vec!["bob@a.co"]),
            (
                "https://a.example/item/12 and https://b.example",
                "https://a.example/item/123 und https://b.example.com",
                vec!["https://a.example/item/12", "https://b.example"],
            ),
            (
                "https://a.example/x and www.b.example",
                "https://a.example/x/y und www.b.example/.",
                vec!["https://a.example/x"],
            ),
            // Versions and keys, but no times and amounts.
            (
                "`v2` `F5` `utf-8` `1.2.3` `mp3`",
                "`v3` `F6` `utf-9` `1.2.4` `mp3`",
                vec!["`v2`", "`F5`", "`utf-8`", "`1.2.3`"],
            ),
            (
                "`10am` `5.5` `24.12.2026` `2nd` `2-3`",
                "`10 Uhr` `5,5` `December 24` `2.` `2–3`",
                vec![],
            ),
            // Handles.
            ("Ask @anna_b.", "Frag @anna_b, bitte", vec![]),
            ("Ask @anna_b.", "Frag @anna_c.", vec!["@anna_b"]),
            ("Ask @anna_b.", "Frag anna_b.", vec!["@anna_b"]),
            (
                "RT @the.real.max: Hi",
                "RT @the.real.maxi: Hi",
                vec!["@the.real.max"],
            ),
            ("@Anna and @anna", "@Hanna und @hanna", vec!["@Anna"]),
            ("请问@anna_b在吗", "Is @anna_b there?", vec![]),
            ("Der @anna_b-Account", "The @Anna_B account", vec![]),
            ("The @anna_b account", "Der @anna_b-Account", vec![]),
            ("Ask @anna-b", "Frag @anna-c", vec!["@anna-b"]),
            ("Ask @anna-b", "Frag @anna", vec![]),
            (
                "@Müller me@home @5pm @x a/@bc `@media` @all @user12 @team",
                "",
                vec!["`@media`"],
            ),
            (
                "https://a.example/@anna @anna@a.example",
                "",
                vec!["https://a.example/@anna", "anna@a.example"],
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
    fn addresses_in_code_blocks_are_compared() {
        for (label, source, output, expected) in [
            (
                "js",
                "fetch(\"https://a.example/x\")",
                "fetch(\"https://a.example/y\")",
                vec!["https://a.example/x"],
            ),
            (
                "",
                "curl https://a.example/x # get it",
                "curl https://a.example/x # hol es",
                vec![],
            ),
            (
                "js",
                "f(`https://a.example/${id}`, `${id}`)",
                "f(`https://b.example/${id}`, `${id}`)",
                vec!["https://a.example/${id}"],
            ),
            (
                "yaml",
                "to: a@b.example",
                "to: c@b.example",
                vec!["a@b.example"],
            ),
            // They stand for others.
            (
                "sh",
                "curl https://api.example.com/your-page -u you@example.com",
                "curl https://api.example.com/deine-seite -u du@example.com",
                vec![],
            ),
            (
                "sh",
                "curl https://api.example.com/your-page https://myexample.com/x",
                "curl https://api.example.org/deine-seite https://myexample.com/y",
                vec!["https://api.example.com", "https://myexample.com/x"],
            ),
        ] {
            let block = |code: &str| format!("Try:\n```{label}\n{code}\n```\n");
            let (source, output) = (block(source), block(output));
            assert_eq!(lost_texts(&source, &output), expected, "{output}");
        }
        // Without its block it isn't named as well.
        let source = "```sh\ncurl https://a.example\n```";
        assert!(lost_fence(source, "") && lost_texts(source, "").is_empty());
    }

    #[test]
    fn a_changed_name_is_missed() {
        for (source, output, expected) in [
            ("Hello {{name}}", "Hallo {{isim}}", vec!["{{name}}"]),
            ("Hello {{name}}", "Hallo {{ Name }}", vec!["{{name}}"]),
            (
                "${user}, ${day}: ${user}",
                "${Benutzer}, ${day}: ${Benutzer}",
                vec!["${user}"],
            ),
            ("%1$s of %2$s", "%1$s von %2$d", vec!["%1$s"]),
            ("%(day)s: %s", "%(Tag)s: %s", vec!["%(day)s"]),
            (
                "<b class=\"x\">Hi</b> <i>you</i>",
                "<strong class=\"y\">Hallo</strong> <i>du</i>",
                vec!["<b class=\"x\">", "</b>"],
            ),
            (
                "Read <0>this</0>.",
                "Lies <link>das</link>.",
                vec!["<0>", "</0>"],
            ),
            ("Set `user_name`.", "Setze `x_name`.", vec!["`user_name`"]),
        ] {
            assert_eq!(lost_texts(source, output), expected, "{output}");
        }
    }

    #[test]
    fn a_changed_code_block_is_found() {
        let block = |label: &str, body: &str| format!("Hi\n```{label}\n{body}\n```\n");
        let (one, two) = (block("sh", "ls -la\ncd x"), block("js", "x()"));
        for (changed, output) in [
            (false, format!("{one}{two}")),
            (false, format!("{two}{one}")),
            (true, format!("{one}{}", block("js", "y()"))),
            (true, format!("{one}{}", block("js", "x()\ny()"))),
            // The label can be written in many ways.
            (false, format!("{one}{}", block("javascript", "x()"))),
            (false, format!("{}{two}", block("bash", "ls -la\n\n  cd x"))),
        ] {
            let source = format!("{one}{two}");
            assert_eq!(changed_code(&source, &output), changed, "{output}");
        }
        // No here-document.
        let shift = |call: &str| block("cpp", &format!("x = a << B;\n{call}\nB;"));
        assert!(changed_code(&shift("y()"), &shift("z()")));
        // Not known to be code, or text between tags.
        for label in ["", "text", "Markdown", "email", "yaml", "mermaid", "csv"] {
            let (one, other) = (block(label, "a = 1"), block(label, "b = 2"));
            assert!(!changed_code(&one, &other), "{label}");
        }
        let markup = |text: &str| block("jsx", &format!("<p>{text}</p>"));
        assert!(!changed_code(&markup("Hi"), &markup("Hallo")));
        let markup = |text: &str| block("js", &format!("return <p>{text}</p>"));
        assert!(!changed_code(&markup("Hi"), &markup("Hallo")));
    }

    #[test]
    fn comments_and_texts_in_code_may_be_translated() {
        for (label, source, output) in [
            ("py", "x = 1 # so", "x = 1 # also"),
            (
                "python",
                "def f():\n    \"\"\"Add\n    two\"\"\"\n    say(f'Don\\'t {x}')",
                "def f():\n    \"\"\"Zwei\n    addieren\"\"\"\n    say(f'Nicht {x}')",
            ),
            (
                "ts",
                "/* Say\n * hi */\nsay(`Hi\n${name}`) // don't",
                "/* Grüß\n * mal */\nsay(`Hallo\n${name}`) // nicht",
            ),
            (
                "rust",
                "fn f<'a>(x: &'a str) {} // don't do this",
                "fn f<'a>(x: &'a str) {} // tu das nicht",
            ),
            (
                "json",
                "{\"title\": \"Say \\\"hi\\\"\"}",
                "{\"title\": \"Sag \\\"hallo\\\"\"}",
            ),
            (
                "sql",
                "SELECT 'It''s' AS a -- it's so",
                "SELECT 'Es ist' AS a -- so ist es",
            ),
            (
                "lua",
                "--[[ two\nlines ]]\nx()",
                "--[[ zwei\nZeilen ]]\nx()",
            ),
            ("lisp", "'(a b) ; it's so", "'(a b) ; so ist es"),
            ("vb", "x = \"Hi\" ' it's so", "x = \"Hallo\" ' so ist es"),
            ("erlang", "f() -> 1. % it's so", "f() -> 1. % so ist es"),
            (
                "sh",
                "echo Hi, don't stop; cat <<EOF\nIt's \"me\nEOF\ncd \"C:\\x\\\" # so",
                "echo Hallo, weiter; cat <<EOF\nIch \"bin's\nEOF\ncd \"D:\\x\\\" # also",
            ),
            (
                "bash",
                "git commit -m \"Title\n\nSay \\\"hi\\\"\" && cd x",
                "git commit -m \"Titel\n\nSag \\\"hallo\\\"\" && cd x",
            ),
            (
                "sql",
                "INSERT INTO a VALUES ('two\nlines')",
                "INSERT INTO a VALUES ('zwei\nZeilen')",
            ),
            (
                "php",
                "$x = <<<'eot'\n  It's\n  eot;\ny($x)",
                "$x = <<<'eot'\n  Es ist\n  eot;\ny($x)",
            ),
        ] {
            let block = |code: &str| format!("```{label}\n{code}\n```");
            let changed = changed_code(&block(source), &block(output));
            assert!(!changed, "{source}");
            // Nothing else may change.
            let more = format!("{output}\nx.y(2)");
            assert!(changed_code(&block(source), &block(&more)), "{source}");
        }
        // A mark that is never closed opens nothing.
        for (source, output) in [
            ("f(x) /* so\ny()", "f(x) /* so\nz()"),
            ("say(\"hi)\ny()", "say(\"hi)\nz()"),
            ("a <<EOF\ny()", "a <<EOF\nz()"),
            ("don't()", "don't2()"),
            ("a's c b's", "a's d b's"),
        ] {
            let block = |code: &str| format!("```sh\n{code}\n```");
            assert!(changed_code(&block(source), &block(output)), "{source}");
        }
    }

    /// Comparing each block with every other one, or searching for the end
    /// of every mark, would take minutes here.
    #[test]
    fn many_blocks_and_long_lines_are_compared_at_once() {
        let blocks = |word: &str| -> String {
            let blocks = (0..5_000).map(|i| format!("```sh\n{word}_{i}\n```\n"));
            blocks.collect()
        };
        assert!(changed_code(&blocks("a"), &blocks("b")));
        assert!(!changed_code(&blocks("a"), &blocks("a")));
        for piece in ["a(b); ", "' ", "\" x", "/* ", "` ", "<<EOF ", "echo x;"] {
            let block = format!("```js\n{}\n```", piece.repeat(20_000));
            assert!(!changed_code(&block, &block), "{piece}");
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

    /// Text from a web page has no-break or ideographic spaces there.
    #[test]
    fn any_white_space_may_stand_before_a_fence() {
        let code = "```sh\ncargo run --release\n```";
        for space in ["", "  ", "\t", "\u{a0}", "\u{3000}", "\u{2003}\u{202f}"] {
            let source = format!("{space}{code}\n\nRun this first.\n\n{code}");
            assert_eq!(fences(&source).len(), 2, "{space:?}");
        }
    }
}
