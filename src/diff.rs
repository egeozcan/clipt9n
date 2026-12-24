//! What changed between two versions of a text, word by word.

use std::collections::HashMap;
use std::ops::Range;

/// A part of a comparison. Joined, the parts give both texts back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change<'a> {
    Same(&'a str),
    /// One side may be empty: added or removed text.
    Replaced {
        old: &'a str,
        new: &'a str,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Diff<'a> {
    pub changes: Vec<Change<'a>>,
    /// How many of them are changes.
    pub count: usize,
    /// The share of the words that changed, 0.0 to 1.0.
    pub share: f32,
}

/// How many removed and added tokens are looked at together. The time a
/// comparison takes grows with their square.
const MAX_EDITS: usize = 1_500;

/// Compare two texts by words, single Chinese, Japanese and Korean
/// characters, punctuation and spaces.
pub fn diff<'a>(old: &'a str, new: &'a str) -> Diff<'a> {
    let (a, b) = (tokens(old), tokens(new));
    let mut ids = HashMap::new();
    let mut intern = |text: &'a str, tokens: &[Range<usize>]| -> Vec<u32> {
        tokens
            .iter()
            .map(|token| {
                let next = ids.len() as u32;
                *ids.entry(&text[token.clone()]).or_insert(next)
            })
            .collect()
    };
    let (a_ids, b_ids) = (intern(old, &a), intern(new, &b));
    let runs = unchanged(&a_ids, &b_ids, ids.get("\n").copied());

    let words = |text: &str, tokens: &[Range<usize>]| {
        let tokens = tokens.iter().map(|token| &text[token.clone()]);
        tokens.filter(|token| is_a_word(token)).count()
    };
    let all: usize = words(old, &a) + words(new, &b);
    let kept: usize = runs
        .iter()
        .map(|run| words(old, &a[run.old..run.old + run.len]))
        .sum();

    let start = |tokens: &[Range<usize>], i: usize, text: &str| {
        tokens.get(i).map_or(text.len(), |token| token.start)
    };
    let mut changes = Vec::new();
    // Up to where both texts are in `changes`.
    let (mut old_at, mut new_at) = (0, 0);
    let end = Run {
        old: a.len(),
        new: b.len(),
        len: 0,
    };
    for run in runs.iter().chain([&end]) {
        let (mut old_from, mut new_from) = (start(&a, run.old, old), start(&b, run.new, new));
        let old_to = start(&a, run.old + run.len, old);
        let new_to = start(&b, run.new + run.len, new);
        let changed = old_from > old_at || new_from > new_at;
        let ends = old_to == old.len() && new_to == new.len();
        // "the cat" → "a dog" is one change, not two with a space between.
        if changed && !ends && joins_changes(&old[old_from..old_to]) {
            continue;
        }
        if changed {
            // Joined changes can end with the same space.
            let (was, is) = (&old[old_at..old_from], &new[new_at..new_from]);
            let same = was.chars().rev().zip(is.chars().rev());
            let same = same.take_while(|(x, y)| x == y && x.is_whitespace());
            let same: usize = same.map(|(space, _)| space.len_utf8()).sum();
            (old_from, new_from) = (old_from - same, new_from - same);
            changes.push(Change::Replaced {
                old: &old[old_at..old_from],
                new: &new[new_at..new_from],
            });
        }
        if old_to > old_from {
            changes.push(Change::Same(&old[old_from..old_to]));
        }
        (old_at, new_at) = (old_to, new_to);
    }

    Diff {
        count: changes
            .iter()
            .filter(|change| matches!(change, Change::Replaced { .. }))
            .count(),
        share: if all == 0 {
            0.0
        } else {
            (all - 2 * kept) as f32 / all as f32
        },
        changes,
    }
}

fn is_a_word(token: &str) -> bool {
    token.contains(char::is_alphanumeric)
}

/// The words of a text, and its single Chinese, Japanese and Korean
/// characters.
pub(crate) fn words(text: &str) -> impl Iterator<Item = &str> {
    let tokens = tokens(text).into_iter().map(|token| &text[token]);
    tokens.filter(|token| is_a_word(token))
}

/// A text without what the user can't see and a service never keeps: the
/// kind of its line breaks, and blank space around it.
pub fn tidy(text: &str) -> String {
    text.trim().replace("\r\n", "\n")
}

/// Whether unchanged text between two changes makes them one. Not a line
/// break: it would be shown as changed.
fn joins_changes(same: &str) -> bool {
    same.chars().count() <= 2 && !same.contains(|c: char| c.is_alphanumeric() || c == '\n')
}

/// The comparison in one sentence for a screen reader, which passes over
/// colours and lines through and under words.
pub fn spoken(diff: &Diff<'_>) -> String {
    let mut out = String::new();
    for change in &diff.changes {
        let part = match *change {
            Change::Same(text) => text.trim().to_string(),
            Change::Replaced { old, new: "" } => format!("removed {}", named(old)),
            Change::Replaced { old: "", new } => format!("added {}", named(new)),
            Change::Replaced { old, new } => {
                let (was, is) = (named(old), named(new));
                // "sie" and "Sie" sound the same.
                let only_case = old.to_lowercase() == new.to_lowercase();
                let how = if only_case { ", other capitals" } else { "" };
                format!("{was} replaced with {is}{how}")
            }
        };
        if part.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&part);
    }
    out
}

/// Changed words in quotes. Signs alone, which a reader would pass over, get
/// their names.
fn named(text: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            parts.push("line break".into());
        }
        if line.contains(char::is_alphanumeric) {
            parts.push(format!("“{}”", line.trim()));
            continue;
        }
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            let mut count = 1;
            if let Some(name) = name(c) {
                while chars.next_if_eq(&c).is_some() {
                    count += 1;
                }
                parts.push(match count {
                    1 => name.into(),
                    _ => format!("{name} {count} times"),
                });
                continue;
            }
            let mut others = String::from(c);
            while let Some(other) = chars.next_if(|c| name(*c).is_none()) {
                others.push(other);
            }
            parts.push(format!("“{others}”"));
        }
    }
    parts.join(" ")
}

fn name(c: char) -> Option<&'static str> {
    Some(match c {
        ',' => "comma",
        '.' => "full stop",
        ':' => "colon",
        ';' => "semicolon",
        '?' => "question mark",
        '!' => "exclamation mark",
        '-' => "hyphen",
        '–' => "dash",
        '—' => "long dash",
        '\'' => "straight apostrophe",
        '’' | '‘' => "curly apostrophe",
        '"' => "straight quotation mark",
        '“' | '”' | '„' => "curly quotation mark",
        '(' | ')' => "bracket",
        c if c.is_whitespace() => "space",
        _ => return None,
    })
}

// ===================================================================
// Tokens
// ===================================================================

/// Written without spaces between words, or, as Korean, with long groups
/// where usually only a syllable changes.
fn stands_alone(c: char) -> bool {
    matches!(
        c,
        '\u{3005}'..='\u{3007}'
            | '\u{3040}'..='\u{30ff}'
            | '\u{3400}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7af}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{3ffff}'
    )
}

/// Drawn on or together with the character before it.
fn belongs_to_previous(c: char) -> bool {
    matches!(
        c,
        '\u{300}'..='\u{36f}'
            | '\u{93c}'
            | '\u{94d}'
            | '\u{1ab0}'..='\u{1aff}'
            | '\u{1dc0}'..='\u{1dff}'
            | '\u{200c}'..='\u{200d}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{3099}'..='\u{309a}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{fe20}'..='\u{fe2f}'
            | '\u{1f3fb}'..='\u{1f3ff}'
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Word,
    Space,
    /// One character: punctuation, an ideograph, a line break.
    Single,
}

fn tokens(text: &str) -> Vec<Range<usize>> {
    let mut out: Vec<Range<usize>> = Vec::new();
    let mut last = Kind::Single;
    let mut previous = ' ';
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let end = at + c.len_utf8();
        // An emoji may be several, held together by joiners.
        let continues = belongs_to_previous(c) || previous == '\u{200d}';
        let within_word = matches!(c, '\'' | '’')
            && last == Kind::Word
            && chars.peek().is_some_and(|(_, next)| next.is_alphanumeric());
        let kind = if within_word || (c.is_alphanumeric() && !stands_alone(c)) {
            Kind::Word
        } else if c.is_whitespace() && c != '\n' {
            Kind::Space
        } else {
            Kind::Single
        };
        previous = c;
        match out.last_mut() {
            Some(token) if continues => token.end = end,
            Some(token) if kind != Kind::Single && kind == last => token.end = end,
            _ => {
                out.push(at..end);
                last = kind;
            }
        }
    }
    out
}

// ===================================================================
// Comparing
// ===================================================================

/// `len` tokens that are the same from `old` and `new` on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Run {
    old: usize,
    new: usize,
    len: usize,
}

/// What two texts have in common, in order and as few runs as possible.
fn unchanged(a: &[u32], b: &[u32], line_break: Option<u32>) -> Vec<Run> {
    let whole = shortest_edit(a, b, MAX_EDITS);
    if whole.complete {
        return whole.runs;
    }
    // Find the lines that are the same first, then compare what is between
    // them.
    let (a_lines, b_lines) = (lines(a, line_break), lines(b, line_break));
    let mut ids = HashMap::new();
    let mut intern = |tokens: &[u32], lines: &[Range<usize>]| -> Vec<u32> {
        lines
            .iter()
            .map(|line| {
                let next = ids.len() as u32;
                *ids.entry(tokens[line.clone()].to_vec()).or_insert(next)
            })
            .collect()
    };
    let mut same_lines = compare(&intern(a, &a_lines), &intern(b, &b_lines));
    same_lines.push(Run {
        old: a_lines.len(),
        new: b_lines.len(),
        len: 0,
    });

    let start = |lines: &[Range<usize>], i: usize, tokens: &[u32]| {
        lines.get(i).map_or(tokens.len(), |line| line.start)
    };
    let mut out = Vec::new();
    let (mut old_at, mut new_at) = (0, 0);
    for run in same_lines {
        let (old, new) = (start(&a_lines, run.old, a), start(&b_lines, run.new, b));
        for part in compare(&a[old_at..old], &b[new_at..new]) {
            push(&mut out, part.old + old_at, part.new + new_at, part.len);
        }
        let len = start(&a_lines, run.old + run.len, a) - old;
        push(&mut out, old, new, len);
        (old_at, new_at) = (old + len, new + len);
    }
    out
}

/// What stays in a block of any size.
fn compare(a: &[u32], b: &[u32]) -> Vec<Run> {
    let (same_start, same_end) = same_ends(a, b);
    let (a_end, b_end) = (a.len() - same_end, b.len() - same_end);
    let mut out = Vec::new();
    push(&mut out, 0, 0, same_start);
    for run in compare_step_by_step(&a[same_start..a_end], &b[same_start..b_end]) {
        push(
            &mut out,
            run.old + same_start,
            run.new + same_start,
            run.len,
        );
    }
    push(&mut out, a_end, b_end, same_end);
    out
}

/// How many tokens are the same at the start and, of the others, at the end.
fn same_ends(a: &[u32], b: &[u32]) -> (usize, usize) {
    // Of "a a" → "a a a", the last one is new.
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let rest = a[start..].iter().rev().zip(b[start..].iter().rev());
    (start, rest.take_while(|(x, y)| x == y).count())
}

/// From where two texts have less in common than what differs, the rest is
/// one replacement.
fn compare_step_by_step(a: &[u32], b: &[u32]) -> Vec<Run> {
    let mut out = Vec::new();
    let (mut old_at, mut new_at) = (0, 0);
    loop {
        let part = shortest_edit(&a[old_at..], &b[new_at..], MAX_EDITS);
        let kept: usize = part.runs.iter().map(|run| run.len).sum();
        if !part.complete && kept < MAX_EDITS {
            return out;
        }
        for run in part.runs {
            push(&mut out, run.old + old_at, run.new + new_at, run.len);
        }
        if part.complete {
            return out;
        }
        (old_at, new_at) = (old_at + part.end.0, new_at + part.end.1);
    }
}

/// The tokens of each line, with the line break at its end.
fn lines(tokens: &[u32], line_break: Option<u32>) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, token) in tokens.iter().enumerate() {
        if Some(*token) == line_break {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    if start < tokens.len() {
        out.push(start..tokens.len());
    }
    out
}

fn push(runs: &mut Vec<Run>, old: usize, new: usize, len: usize) {
    if len == 0 {
        return;
    }
    match runs.last_mut() {
        Some(last) if last.old + last.len == old && last.new + last.len == new => last.len += len,
        _ => runs.push(Run { old, new, len }),
    }
}

#[derive(Default)]
struct Edit {
    /// What stays, in order.
    runs: Vec<Run>,
    /// Whether that is all, or only what lies before `end`.
    complete: bool,
    end: (usize, usize),
}

/// Turn `a` into `b` with the fewest removed and added tokens (Myers, "An
/// O(ND) Difference Algorithm", 1986), or as far as `max_edits` get.
fn shortest_edit(a: &[u32], b: &[u32], max_edits: usize) -> Edit {
    let (_, same_end) = same_ends(a, b);
    let (a, b) = (&a[..a.len() - same_end], &b[..b.len() - same_end]);

    // reached[d][i]: how far into `a` d edits get on the diagonal
    // x - y = 2i - d.
    let mut reached: Vec<Vec<usize>> = Vec::new();
    let mut complete = None;
    'search: for d in 0..=max_edits.min(a.len() + b.len()) {
        let mut row = Vec::with_capacity(d + 1);
        for i in 0..=d {
            let mut x = reached.last().map_or(0, |last| step(last, i).0);
            let mut y = x + d - 2 * i;
            while x < a.len() && y < b.len() && a[x] == b[y] {
                (x, y) = (x + 1, y + 1);
            }
            row.push(x);
            if x >= a.len() && y >= b.len() {
                complete = Some(i);
                reached.push(row);
                break 'search;
            }
        }
        reached.push(row);
    }

    let mut d = reached.len() - 1;
    let furthest = || {
        let inside = |i: &usize| {
            let x = reached[d][*i];
            x <= a.len() && x + d - 2 * i <= b.len()
        };
        (0..=d)
            .filter(inside)
            .max_by_key(|i| 2 * reached[d][*i] + d - 2 * i)
    };
    let Some(mut i) = complete.or_else(furthest) else {
        return Edit::default();
    };
    let end = (reached[d][i], reached[d][i] + d - 2 * i);

    // Back from there, one edit at a time.
    let mut back = Vec::new();
    while d > 0 {
        let (x, previous) = step(&reached[d - 1], i);
        back.push(Run {
            old: x,
            new: x + d - 2 * i,
            len: reached[d][i] - x,
        });
        (d, i) = (d - 1, previous);
    }
    let mut runs = Vec::new();
    push(&mut runs, 0, 0, reached[0][0]);
    for run in back.into_iter().rev() {
        push(&mut runs, run.old, run.new, run.len);
    }
    if complete.is_some() {
        push(&mut runs, a.len(), b.len(), same_end);
    }
    Edit {
        runs,
        complete: complete.is_some(),
        end,
    }
}

/// One edit more than `last`, on the diagonal `i`: how far into the old text
/// it gets, and from which diagonal. An added token leaves that where it is,
/// a removed one moves it on.
fn step(last: &[usize], i: usize) -> (usize, usize) {
    if i == 0 || (i < last.len() && last[i - 1] < last[i]) {
        (last[i], i)
    } else {
        (last[i - 1] + 1, i - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `[-old-]{+new+}`, a line break as ¶.
    fn marked(diff: &Diff<'_>) -> String {
        let parts = diff.changes.iter().map(|change| match change {
            Change::Same(text) => (*text).to_string(),
            Change::Replaced { old, new } => {
                let old = (!old.is_empty()).then(|| format!("[-{old}-]"));
                let new = (!new.is_empty()).then(|| format!("{{+{new}+}}"));
                format!("{}{}", old.unwrap_or_default(), new.unwrap_or_default())
            }
        });
        parts.collect::<String>().replace('\n', "¶")
    }

    fn joined(diff: &Diff<'_>) -> (String, String) {
        let (mut a, mut b) = (String::new(), String::new());
        for change in &diff.changes {
            let (old, new) = match change {
                Change::Same(text) => (text, text),
                Change::Replaced { old, new } => (old, new),
            };
            a.push_str(old);
            b.push_str(new);
        }
        (a, b)
    }

    /// Numbers that look random and are the same in every run.
    struct Numbers(u64);

    impl Numbers {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    const PIECES: &[&str] = &[
        "the",
        "cat",
        "a",
        "İstanbul",
        "ğ",
        "don't",
        "’",
        " ",
        "  ",
        "\n",
        "\n\n",
        "\t",
        ",",
        ".",
        "“",
        "会",
        "議",
        "を",
        "。",
        "한국",
        "é",
        "e\u{301}",
        "👩\u{200d}💻",
        "👍\u{1f3fd}",
        "42",
        "3.5",
        "-",
        "\r\n",
    ];

    fn random_text(numbers: &mut Numbers, pieces: usize) -> String {
        (0..numbers.below(pieces + 1))
            .map(|_| PIECES[numbers.below(PIECES.len())])
            .collect()
    }

    #[test]
    fn the_parts_give_both_texts_back() {
        let mut numbers = Numbers(0x9e37_79b9_7f4a_7c15);
        for _ in 0..4_000 {
            let old = random_text(&mut numbers, 14);
            // Sometimes an edited copy, sometimes something else.
            let new = if numbers.below(3) == 0 {
                random_text(&mut numbers, 14)
            } else {
                let from = PIECES[numbers.below(PIECES.len())];
                let to = PIECES[numbers.below(PIECES.len())];
                old.replacen(from, to, numbers.below(3)) + &random_text(&mut numbers, 3)
            };
            let diff = diff(&old, &new);
            assert_eq!(joined(&diff), (old.clone(), new.clone()));
            assert!((0.0..=1.0).contains(&diff.share), "{old:?} {new:?}");
            assert_eq!(diff.count == 0, old == new, "{old:?} {new:?}");
            for pair in diff.changes.windows(2) {
                let same = |change: &Change<'_>| matches!(change, Change::Same(_));
                assert_ne!(same(&pair[0]), same(&pair[1]), "{old:?} {new:?}");
            }
            for change in &diff.changes {
                match change {
                    Change::Same(text) => assert!(!text.is_empty()),
                    Change::Replaced { old, new } => assert_ne!(old, new),
                }
            }
        }
    }

    /// Fewest edits, checked against the slow way to find them.
    #[test]
    fn as_much_as_possible_stays() {
        let mut numbers = Numbers(0x2545_f491_4f6c_dd1d);
        for _ in 0..3_000 {
            let text = |numbers: &mut Numbers| -> Vec<u32> {
                (0..numbers.below(12))
                    .map(|_| numbers.below(4) as u32)
                    .collect()
            };
            let (a, b) = (text(&mut numbers), text(&mut numbers));
            let mut longest = vec![vec![0; b.len() + 1]; a.len() + 1];
            for i in (0..a.len()).rev() {
                for j in (0..b.len()).rev() {
                    longest[i][j] = if a[i] == b[j] {
                        longest[i + 1][j + 1] + 1
                    } else {
                        longest[i + 1][j].max(longest[i][j + 1])
                    };
                }
            }
            let edit = shortest_edit(&a, &b, 100);
            assert!(edit.complete);
            let runs = edit.runs;
            assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), longest[0][0]);
            let (mut old_at, mut new_at) = (0, 0);
            for run in runs {
                assert!(run.old >= old_at && run.new >= new_at);
                (old_at, new_at) = (run.old + run.len, run.new + run.len);
                assert_eq!(a[run.old..old_at], b[run.new..new_at]);
            }
            let edits = a.len() + b.len() - 2 * longest[0][0];
            assert!(shortest_edit(&a, &b, edits).complete);
            assert!(edits == 0 || !shortest_edit(&a, &b, edits - 1).complete);
        }
    }

    #[test]
    fn corrections_in_several_languages() {
        for (old, new, expected) in [
            (
                "I has went to the office yesterday and the meeting were cancelled becouse nobody have came.",
                "I went to the office yesterday and the meeting was cancelled because nobody came.",
                "I [-has -]went to the office yesterday and the meeting [-were-]{+was+} cancelled \
                 [-becouse-]{+because+} nobody[- have-] came.",
            ),
            (
                "Its a pleasure to work with you're team.",
                "It's a pleasure to work with your team.",
                "[-Its-]{+It's+} a pleasure to work with [-you're-]{+your+} team.",
            ),
            (
                "Ich habe gestern mit den Kunde gesprochen und er ist einverstanden.",
                "Ich habe gestern mit dem Kunden gesprochen, und er ist einverstanden.",
                "Ich habe gestern mit [-den Kunde-]{+dem Kunden+} gesprochen{+,+} und er ist \
                 einverstanden.",
            ),
            (
                "Bitte prüfen sie die Kunden Rechnung von letzter woche.",
                "Bitte prüfen Sie die Kundenrechnung von letzter Woche.",
                "Bitte prüfen [-sie-]{+Sie+} die [-Kunden Rechnung-]{+Kundenrechnung+} von \
                 letzter [-woche-]{+Woche+}.",
            ),
            (
                "Yarın toplantıya gelemiyecem çünki arabam bozuldu.",
                "Yarın toplantıya gelemeyeceğim çünkü arabam bozuldu.",
                "Yarın toplantıya [-gelemiyecem çünki-]{+gelemeyeceğim çünkü+} arabam bozuldu.",
            ),
            (
                "Istanbul ofisi kapali.",
                "İstanbul ofisi kapalı.",
                "[-Istanbul-]{+İstanbul+} ofisi [-kapali-]{+kapalı+}.",
            ),
            (
                "Les document que vous avez envoyer.",
                "Les documents que vous avez envoyés.",
                "Les [-document-]{+documents+} que vous avez [-envoyer-]{+envoyés+}.",
            ),
            (
                "昨日は会社に行きましたが、会議をキャンセルされました。",
                "昨日は会社に行きましたが、会議はキャンセルされました。",
                "昨日は会社に行きましたが、会議[-を-]{+は+}キャンセルされました。",
            ),
            (
                "我昨天去了公司，但是会议被取消。",
                "我昨天去了公司，但是会议取消了。",
                "我昨天去了公司，但是会议[-被-]取消{+了+}。",
            ),
            (
                "저는 학교를 갑니다.",
                "저는 학교에 갑니다.",
                "저는 학교[-를-]{+에+} 갑니다.",
            ),
        ] {
            let diff = diff(old, new);
            assert_eq!(marked(&diff), expected);
            assert!(diff.share < 0.8, "{old}: {}", diff.share);
        }
    }

    #[test]
    fn a_light_correction_and_a_new_text_are_told_apart() {
        let share = |old, new| diff(old, new).share;
        let light = share(
            "I am writing to you in order to let you know that the delivery will be late by about two days.",
            "I'm writing to let you know that the delivery will be about two days late.",
        );
        assert!(light < 0.5, "{light}");
        let short = share(
            "Its a pleasure too work with you're teem.",
            "It's a pleasure to work with your team.",
        );
        assert!((0.4..0.8).contains(&short), "{short}");
        let new = share(
            "Ich wollte nur mal kurz nachfragen, ob ihr schon dazu gekommen seid, euch das Angebot anzuschauen.",
            "Konnten Sie das Angebot bereits prüfen?",
        );
        assert!(new > 0.8, "{new}");
        assert_eq!(share("one two", "three four"), 1.0);
        assert_eq!(share("one two", "one two"), 0.0);
        assert_eq!(share("", ""), 0.0);
        assert_eq!(share("", "one"), 1.0);
        assert_eq!(share("...", "!"), 0.0);
    }

    #[test]
    fn a_changed_line_break_is_a_change_of_its_own() {
        let show = |old, new| marked(&diff(old, new));
        assert_eq!(
            show("First\nSecond", "First\n\nSecond"),
            "First¶{+¶+}Second"
        );
        assert_eq!(show("one two", "one\ntwo"), "one[- -]{+¶+}two");
        // One that stays keeps the changes around it apart, a space doesn't.
        assert_eq!(
            show("one\ntwo", "eins\nzwei"),
            "[-one-]{+eins+}¶[-two-]{+zwei+}"
        );
        assert_eq!(show("one two", "eins zwei"), "[-one two-]{+eins zwei+}");
        assert_eq!(show("a, b", "c, d"), "[-a, b-]{+c, d+}");
        assert_eq!(show("a 1 b", "c 1 d"), "[-a-]{+c+} 1 [-b-]{+d+}");
    }

    #[test]
    fn line_breaks_of_windows_are_no_change() {
        let tidied = tidy("First\r\nSecond\r\n");
        assert_eq!(diff(&tidied, "First\nSecond").count, 0);
    }

    #[test]
    fn a_character_of_several_is_not_taken_apart() {
        let show = |old, new| marked(&diff(old, new));
        assert_eq!(
            show("👩\u{200d}💻 ok", "👩\u{200d}🔬 ok"),
            "[-👩\u{200d}💻-]{+👩\u{200d}🔬+} ok"
        );
        assert_eq!(show("👍", "👍\u{1f3fd}"), "[-👍-]{+👍\u{1f3fd}+}");
        assert_eq!(show("cafe", "cafe\u{301}"), "[-cafe-]{+cafe\u{301}+}");
        assert_eq!(show("か", "か\u{3099}"), "[-か-]{+か\u{3099}+}");
    }

    #[test]
    fn a_reader_hears_what_changed() {
        let say = |old, new| spoken(&diff(old, new));
        assert_eq!(
            say(
                "I has went to the office and the meeting were cancelled",
                "I went to the office and the meeting was cancelled"
            ),
            "I removed “has” went to the office and the meeting “were” replaced with “was” cancelled"
        );
        assert_eq!(say("Yes we can", "Yes, we can"), "Yes added comma we can");
        assert_eq!(
            say("Really.", "Really?"),
            "Really full stop replaced with question mark"
        );
        assert_eq!(say("a  b", "a b"), "a removed space b");
        assert_eq!(say("a b", "ab"), "“a b” replaced with “ab”");
        assert_eq!(say("one\ntwo", "one\n\ntwo"), "one added line break two");
        assert_eq!(
            say("one two", "one\nnew two"),
            "one added line break “new” two"
        );
        assert_eq!(say("same", "same"), "same");
        assert_eq!(
            say("Wie geht es ihnen", "Wie geht es Ihnen"),
            "Wie geht es “ihnen” replaced with “Ihnen”, other capitals"
        );
        assert_eq!(
            say("\"Yes\"", "“Yes”"),
            "straight quotation mark replaced with curly quotation mark Yes \
             straight quotation mark replaced with curly quotation mark"
        );
        assert_eq!(say("Really ?", "Really?"), "Really removed space ?");
        assert_eq!(
            say("Really ?", "Really!"),
            "Really space question mark replaced with exclamation mark"
        );
        assert_eq!(
            say("Wait...", "Wait…"),
            "Wait full stop 3 times replaced with “…”"
        );
    }

    /// 100,000 characters: a few changes are found, and a different text
    /// doesn't hold up the window.
    #[test]
    fn long_texts() {
        let line = |i: usize| format!("Line {i}: the quick brown fox jumps over the lazy dog.\n");
        let old: String = (0..2_000).map(line).collect();
        assert!(old.chars().count() > 100_000);
        let new = old
            .replacen("quick", "slow", 1)
            .replace("Line 1999", "Line two thousand");
        let few = diff(&old, &new);
        assert_eq!(joined(&few), (old.clone(), new.clone()));
        assert_eq!(few.count, 2);

        // More changes than are looked for at once, a few in every line.
        let new = old.replace("fox", "red fox").replace("lazy", "sleeping");
        let many = diff(&old, &new);
        assert_eq!(joined(&many), (old.clone(), new.clone()));
        assert_eq!(many.changes.len(), 2_000 * 4 + 1);

        // Nothing in common, with and without lines.
        let other: String = (0..100_000)
            .map(|i| if i % 5 == 0 { ' ' } else { 'x' })
            .collect();
        for old in [&old, &old.replace('\n', " ")] {
            let all = diff(old, &other);
            assert_eq!(joined(&all), (old.clone(), other.clone()));
            assert!(all.share > 0.9);
        }
        let shifted: String = (1..2_001).map(line).collect();
        let shifted = diff(&old, &shifted);
        assert_eq!(shifted.count, 2);

        // A few corrections in each of many paragraphs, and then a new end.
        let paragraph = "the quick brown fox jumps over the lazy dog, ".repeat(40) + "\n";
        let old = paragraph.repeat(60);
        let new = old.replace("lazy", "sleepy") + &"entirely new ".repeat(20);
        let corrected = diff(&old, &new);
        assert_eq!(joined(&corrected), (old.clone(), new.clone()));
        assert_eq!(corrected.count, 40 * 60 + 1);

        // Another start than looked for at once, and then the same.
        let old = "one two ".repeat(1_000) + &paragraph.repeat(10);
        let new = "three four ".repeat(1_000) + &paragraph.repeat(10);
        let (old, new) = (old.replace('\n', " "), new.replace('\n', " "));
        let start = diff(&old, &new);
        assert_eq!(joined(&start), (old.clone(), new.clone()));
        assert_eq!(start.count, 1);
        assert!(start.share < 0.5, "{}", start.share);
    }
}
