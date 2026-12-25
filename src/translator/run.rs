//! Runs an action on a text of any length: cuts it, asks for each part,
//! compares the replies, and asks once more where something is damaged.
//!
//! Only what isn't part of a result is cut from the ends of a reply. Inside
//! nothing is changed, however clear a mistake looks.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::job::{is_quiet, is_quiet_term, JobParts, PartCount, Phase, Progress, Translated};
use super::{is_likelier_answer, post_process, strip_unopened_thinking, Action, Translator};
use crate::checks::{self, check, Checked, Finding, Issue, Level, Scope};
use crate::error::TranslateError;
use crate::llm::templates::{render, Templates};
use crate::llm::{ChatReply, ChatRequest, MaxWait, Repeats, StreamEvent, MAX_REPLY_CHARS};
use crate::markup::Template;
use crate::memory::suspect::is_suspicious;
use crate::memory::{Example, ExampleSource};
use crate::scan::{is_cjk, is_unspaced, shows_nothing};
use crate::spans;
use crate::split::{last_sentence, sentences, split, weight};

/// After this many second requests that brought nothing better a job
/// makes no more.
const MOST_IN_VAIN: usize = 2;
/// So many requests more than it sends parts a job may send again after
/// they were probably paid for.
const MORE_REPEATS: usize = 6;
/// Once a part is done, a job sits out a rate limit up to this long.
const LONGEST_WAIT: Duration = Duration::from_secs(120);
/// The most context sent along from the part before, on each side.
const MAX_CONTEXT: usize = 500;

/// Around the thoughts of a model.
const THOUGHTS: [&str; 2] = ["<think>", "</think>"];

/// Goes after a prompt whose text has the tags of a [`Template`].
const TAG_RULE: &str = "The text contains numbered tags such as <1>word</1>. Keep each tag \
    exactly once, around the matching words. Keep one output line per input line.";
/// The same after an own prompt, which may ask for a summary or a list.
const TAG_RULE_FOR_OWN: &str = "The text contains numbered tags such as <1>word</1>. Keep each \
    tag exactly once, around the matching words, if the result still has them.";

/// Pauses of a job with several parts.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pauses {
    /// Before a part is sent again after the connection broke.
    dropped: Duration,
    /// For a rate limit without a time to wait: each once per job.
    limited: [Duration; 2],
}

impl Default for Pauses {
    fn default() -> Self {
        Self {
            dropped: Duration::from_secs(1),
            limited: [Duration::from_secs(20), Duration::from_secs(40)],
        }
    }
}

impl Pauses {
    pub(super) fn all(pause: Duration) -> Self {
        Self {
            dropped: pause,
            limited: [pause; 2],
        }
    }
}

/// A part of the text with its own prompt.
struct Piece<'a> {
    source: &'a str,
    /// The white space up to the next one.
    after: &'a str,
    system: String,
    scope: Scope<'a>,
    /// The formatting of the source, if it can come back.
    markup: Option<&'a Template>,
}

impl<'a> Piece<'a> {
    /// The source, with tags if it is formatted.
    fn sent(&self) -> &'a str {
        self.markup.map_or(self.source, Template::tagged)
    }
}

/// A reply that can be used.
struct Attempt {
    text: String,
    html: Option<String>,
    checked: Checked,
}

/// How a part ended.
enum Outcome {
    Done(Translated),
    /// Nothing usable came back. The job goes on with the original text.
    Failed(TranslateError),
}

/// What a run remembers from part to part.
#[derive(Default)]
struct Memory {
    /// A part was finished in this run, so key, model and credit are fine.
    works: bool,
    /// Second requests that brought nothing better.
    in_vain: usize,
    /// Glossary terms already asked for again.
    asked_terms: HashSet<String>,
    /// How many of [`Pauses::limited`] are used up.
    limits: usize,
    /// Letters of the finished parts and of their results.
    lengths: (usize, usize),
}

/// The parts that `text` is sent in, each with the white space after it.
pub fn pieces_of<'t>(
    action: &Action,
    templates: &Templates,
    text: &'t str,
) -> Vec<(&'t str, &'t str)> {
    let level = Scope::of(action, templates, None, Vec::new()).level;
    if matches!(level, Level::OwnTemplate | Level::Custom) {
        return vec![(text, "")];
    }
    let parts = split(text);
    parts.iter().map(|part| (part.text, part.after)).collect()
}

impl Translator<'_> {
    /// Run `action` on `text`, which `markup` is the formatting of. Finished
    /// parts go to `parts`, and those it already holds aren't sent again.
    pub async fn run(
        &self,
        action: &Action,
        text: &str,
        markup: Option<&Template>,
        parts: &JobParts,
    ) -> Result<Translated, TranslateError> {
        let pieces = self.pieces(action, text, markup)?;
        let several = pieces.len() > 1;
        let mut results: Vec<Option<Translated>> = pieces
            .iter()
            .map(|piece| {
                let mut kept = parts.find(&piece.system, piece.source)?;
                kept.findings.retain(|f| !is_quiet(f, &self.quiet));
                Some(kept)
            })
            .collect();
        let finished = results.iter().flatten().count();
        parts.update(|progress| {
            *progress = Progress {
                part: 1,
                parts: pieces.len(),
                finished,
                ..Progress::default()
            };
        });

        let repeats = Repeats::new(pieces.len() - finished + MORE_REPEATS);
        let mut memory = Memory::default();
        let mut failed_before = false;
        for (i, piece) in pieces.iter().enumerate() {
            let chars = |pieces: &[Piece<'_>]| -> usize {
                let sources = pieces.iter().map(|piece| piece.source);
                sources.map(|source| source.chars().count()).sum()
            };
            let before = chars(&pieces[..i]) as f32;
            let all = chars(&pieces).max(1) as f32;
            if results[i].is_some() {
                failed_before = false;
                continue;
            }
            let shown = Shown {
                parts,
                start: before / all,
                share: chars(&pieces[i..=i]) as f32 / all,
                expected: chars(&pieces[i..=i]) as f32 * memory.ratio(piece),
                second: AtomicBool::new(false),
            };
            shown.begin(i + 1);
            let context = i.checked_sub(1).and_then(|last| {
                let result = results[last].as_ref()?;
                context(pieces[last].source, result)
            });
            let outcome = self
                .part(
                    piece,
                    context.as_ref(),
                    several,
                    &shown,
                    &repeats,
                    &mut memory,
                )
                .await?;
            results[i] = Some(match outcome {
                Outcome::Done(result) => {
                    failed_before = false;
                    memory.finished(piece, &result);
                    if several && !left_in_source(&result) {
                        parts.keep(&piece.system, piece.source, result.clone());
                        parts.update(|progress| progress.finished += 1);
                    }
                    result
                }
                // It isn't this part, then.
                Outcome::Failed(error) if failed_before || repeats.left() == 0 => {
                    return Err(error);
                }
                Outcome::Failed(error) => {
                    tracing::warn!(part = i + 1, error = %error.category(), "part left as it is");
                    failed_before = true;
                    in_source(piece)
                }
            });
        }
        parts.update(|progress| progress.fraction = 1.0);
        Ok(join(text, &pieces, results.into_iter().flatten().collect()))
    }

    /// What [`Self::run`] would send.
    pub fn count_parts(
        &self,
        action: &Action,
        text: &str,
        parts: &JobParts,
    ) -> Result<PartCount, TranslateError> {
        // Formatting makes no difference: what has any is in one part.
        let pieces = self.pieces(action, text, None)?;
        let is_missing = |piece: &Piece| parts.find(&piece.system, piece.source).is_none();
        let first = pieces.iter().position(is_missing).unwrap_or(0);
        let before = pieces[..first].iter();
        Ok(PartCount {
            missing: pieces.iter().filter(|piece| is_missing(piece)).count(),
            parts: pieces.len(),
            from: before
                .map(|piece| piece.source.len() + piece.after.len())
                .sum(),
        })
    }

    /// The parts of the text, each with its prompt: a mistake in a
    /// template shows before anything is sent.
    fn pieces<'p>(
        &'p self,
        action: &'p Action,
        text: &'p str,
        markup: Option<&'p Template>,
    ) -> Result<Vec<Piece<'p>>, TranslateError> {
        let inputs = self.resolve_template_inputs(action)?;
        // Once and for the whole text: short parts are guessed wrong.
        let language = crate::glossary::detect_source_lang(text);
        let from = language.as_deref().and_then(crate::glossary::iso3_to_iso2);
        let level = Scope::of(action, self.templates, from, Vec::new()).level;
        let whole = matches!(level, Level::OwnTemplate | Level::Custom);
        let cut = pieces_of(action, self.templates, text);
        // Tags and lines are only compared as a whole.
        let markup = markup.filter(|m| cut.len() == 1 && (whole || split(m.tagged()).len() == 1));
        cut.into_iter()
            .map(|(source, after)| {
                let mut terms = self.glossary.matching_entries(
                    source,
                    from,
                    inputs.target_code.as_deref(),
                    &self.config.glossary,
                );
                let glossary = crate::glossary::format_block(&terms);
                let context = inputs.context(&glossary).with_source_language(
                    language.as_deref().and_then(crate::glossary::language_name),
                );
                let mut system = render(self.templates, inputs.kind, &context)?;
                if markup.is_some_and(Template::has_tags) {
                    let rule = if whole { TAG_RULE_FOR_OWN } else { TAG_RULE };
                    system = format!("{}\n\n{rule}", system.trim_end());
                }
                terms.retain(|entry| !is_quiet_term(&entry.source, &self.quiet));
                Ok(Piece {
                    source,
                    after,
                    system,
                    scope: Scope::of(action, self.templates, from, terms),
                    markup,
                })
            })
            .collect()
    }

    /// One part, asked for a second time if that may help. An error ends
    /// the job.
    async fn part(
        &self,
        piece: &Piece<'_>,
        context: Option<&(String, String)>,
        several: bool,
        shown: &Shown<'_>,
        repeats: &Repeats,
        memory: &mut Memory,
    ) -> Result<Outcome, TranslateError> {
        let earlier: Vec<(&str, &str)> = context.iter().map(|(a, b)| (&a[..], &b[..])).collect();
        let mut asker = Asker {
            translator: self,
            piece,
            earlier: &earlier,
            examples: self.examples,
            shown_examples: Vec::new(),
            patient: several,
            shown,
            repeats,
            resent: false,
        };
        let first = asker.ask(&piece.system, memory).await;
        // Without an answer the job ends, and a retry sends the same again.
        if matches!(
            first,
            Ok(_)
                | Err(TranslateError::Declined
                    | TranslateError::EmptyReply
                    | TranslateError::IncompleteReply)
        ) {
            shown.parts.count_examples(asker.shown_examples.len());
        }
        // They can mislead, so no second request has any.
        asker.examples = None;
        if let Ok(attempt) = &first {
            if is_suspicious(piece.source, &attempt.text, &asker.shown_examples) {
                tracing::info!("the reply may be a copy of an example");
                // It is asked for even if no repeats are left: this reply is
                // never delivered, and few parts have examples.
                repeats.take();
                shown.again();
                return match asker.ask(&piece.system, memory).await {
                    Ok(second) => Ok(Outcome::Done(finish(piece, second, several))),
                    Err(
                        error @ (TranslateError::Declined
                        | TranslateError::EmptyReply
                        | TranslateError::IncompleteReply),
                    ) if several => Ok(Outcome::Failed(error)),
                    Err(error) => Err(error),
                };
            }
        }
        let mut best = match first {
            Ok(first) => first,
            Err(error @ TranslateError::Declined) if several => {
                return Ok(Outcome::Failed(error));
            }
            // It may not happen again.
            Err(error @ (TranslateError::EmptyReply | TranslateError::IncompleteReply))
                if several =>
            {
                if memory.in_vain >= MOST_IN_VAIN || !repeats.take() {
                    return Ok(Outcome::Failed(error));
                }
                shown.again();
                match asker.ask(&piece.system, memory).await {
                    Ok(second) => return Ok(Outcome::Done(finish(piece, second, several))),
                    Err(
                        error @ (TranslateError::Declined
                        | TranslateError::EmptyReply
                        | TranslateError::IncompleteReply),
                    ) => {
                        memory.in_vain += 1;
                        return Ok(Outcome::Failed(error));
                    }
                    Err(error) => return Err(error),
                }
            }
            Err(error) => return Err(error),
        };

        let learned = self.provider.learned();
        if learned.is_some_and(|learned| !learned.keeps_lines()) {
            best.checked.again = None;
        }
        let corrections = memory.corrections(&best.checked, piece.scope.level);
        if !corrections.is_empty() && repeats.take() {
            let asked_for_lines = best.checked.again.is_some();
            let system = format!(
                "{}\n\nA previous attempt had these problems. Avoid them:\n{}",
                piece.system.trim_end(),
                corrections.join("\n")
            );
            shown.again();
            asker.patient = false;
            let second = asker.ask(&system, memory).await;
            if let (Ok(second), Some(learned), true) = (&second, learned, asked_for_lines) {
                learned.note_lines(second.checked.again.is_none());
            }
            match second {
                Ok(second) if second.improves(&best, piece) => best = second,
                _ => memory.in_vain += 1,
            }
        }
        Ok(Outcome::Done(finish(piece, best, several)))
    }
}

/// Send one part, with everything that isn't about its content.
struct Asker<'a> {
    translator: &'a Translator<'a>,
    piece: &'a Piece<'a>,
    earlier: &'a [(&'a str, &'a str)],
    examples: Option<&'a dyn ExampleSource>,
    /// Those that went along with the last request.
    shown_examples: Vec<Example>,
    /// Whether to sit out a rate limit and to send again after a broken
    /// connection. Not worth it if there is a usable reply already.
    patient: bool,
    shown: &'a Shown<'a>,
    repeats: &'a Repeats,
    /// This part was already sent again because the connection broke.
    resent: bool,
}

impl Asker<'_> {
    async fn ask(&mut self, system: &str, memory: &mut Memory) -> Result<Attempt, TranslateError> {
        let pauses = self.translator.pauses;
        loop {
            let left = self.shown.parts.examples_left();
            let examples = self.examples.filter(|_| left > 0);
            self.shown_examples = examples.map_or_else(Vec::new, |examples| {
                let context = self.earlier.iter().map(|(a, b)| weight(a) + weight(b));
                examples.for_part(self.piece.source, context.sum(), left)
            });
            let waiting = Mutex::new(None);
            let reply = self.send(system, memory.works, &waiting).await;
            let waiting: Option<Instant> = waiting.into_inner().unwrap_or(None);
            let pause = match reply {
                Ok(reply) => return self.read(reply),
                // Before a part is done it can also mean that there is no
                // credit, and waiting would only hide that.
                Err(TranslateError::RateLimited)
                    if self.patient
                        && memory.works
                        && memory.limits < pauses.limited.len()
                        // The server named a time that is too far away.
                        && waiting.is_none_or(|until| until <= Instant::now()) =>
                {
                    memory.limits += 1;
                    let pause = pauses.limited[memory.limits - 1];
                    self.shown.waiting(Instant::now() + pause);
                    pause
                }
                // Either way nobody has answered, or will. After a
                // timeout the server hasn't even got the text.
                Err(error @ (TranslateError::Network(_) | TranslateError::Timeout))
                    if self.patient
                        && !self.resent
                        && (matches!(error, TranslateError::Timeout) || self.repeats.take()) =>
                {
                    self.resent = true;
                    pauses.dropped
                }
                Err(error) => return Err(error),
            };
            tokio::time::sleep(pause).await;
            self.shown.resume();
        }
    }

    async fn send(
        &self,
        system: &str,
        works: bool,
        waiting: &Mutex<Option<Instant>>,
    ) -> Result<ChatReply, TranslateError> {
        let on = |event| match event {
            StreamEvent::Text(chars) => self.shown.text(chars),
            StreamEvent::Resumed => self.shown.resume(),
            StreamEvent::Waiting { until } => {
                if let Ok(mut waiting) = waiting.lock() {
                    *waiting = Some(until);
                }
                self.shown.waiting(until);
            }
        };
        let mut request = ChatRequest::new(system, self.piece.sent());
        let examples = self.shown_examples.iter();
        let mut earlier: Vec<_> = examples.map(|e| (&e.source[..], &e.target[..])).collect();
        // Last, so that the text goes on from it.
        earlier.extend(self.earlier);
        request.earlier = &earlier;
        request.max_reply_chars = match self.piece.scope.level {
            Level::OwnTemplate | Level::Custom => MAX_REPLY_CHARS,
            // Unmarked thoughts count until their end shows what they are.
            _ => (4 * weight(self.piece.sent())).max(20_000),
        };
        request.repeats = Some(self.repeats);
        if works && self.patient {
            request.max_wait = MaxWait::Full(LONGEST_WAIT);
        }
        self.translator.provider.stream(&request, &on).await
    }

    fn read(&self, reply: ChatReply) -> Result<Attempt, TranslateError> {
        let Piece {
            source,
            scope,
            system,
            ..
        } = self.piece;
        // An own instruction may ask for a code block.
        let built_in = !matches!(scope.level, Level::OwnTemplate | Level::Custom);
        let sent = self.piece.sent();
        let reply_text = strip_unopened_thinking(reply.text.trim(), sent, system, !built_in);
        let mut text = post_process(reply_text, source);
        if built_in {
            text = spans::without_fence(&text, source).trim().to_string();
        }
        text = without_earlier(&text, source, self.earlier).to_string();
        // Before anything is compared, so that no check sees a tag.
        let mut html = None;
        let mut leftover = None;
        if let Some(markup) = self.piece.markup {
            let reply = text;
            (html, text) = match markup.merge(&reply) {
                Some((html, text)) => (Some(html), text),
                None => {
                    tracing::info!("the reply doesn't fit the formatting of the text");
                    (None, markup.plain(&reply))
                }
            };
            leftover = markup.leftover(source, &reply, &text);
        }
        // Nothing is left of `""` or a bare "Translation:" either. Delivered,
        // it would delete the text it stands for.
        if text.chars().all(shows_nothing) {
            return Err(TranslateError::EmptyReply);
        }
        let mut checked = check(source, &text, scope);
        checked.findings.extend(leftover.map(|piece| Finding {
            issue: Issue::Marker(piece),
            near: None,
        }));
        if !reply.sure {
            checked.findings.push(Finding {
                issue: Issue::UnknownEnd,
                near: None,
            });
        }
        Ok(Attempt {
            text,
            html,
            checked,
        })
    }
}

impl Attempt {
    /// Whether to take this second attempt instead of the first. In doubt
    /// the first one stays, whose damage the user is told about: nothing
    /// reports a sentence that only the second one has lost.
    fn improves(&self, first: &Self, piece: &Piece<'_>) -> bool {
        self.rank(piece) < first.rank(piece) && self.holds_as_much_as(first, piece)
    }

    /// Whether nothing of the first attempt is gone, apart from what had to
    /// change.
    fn holds_as_much_as(&self, first: &Self, piece: &Piece<'_>) -> bool {
        let findings = &first.checked.findings;
        let has = |issue: Issue| findings.iter().any(|finding| finding.issue == issue);
        let has_thoughts = THOUGHTS
            .iter()
            .any(|mark| has(Issue::Marker(mark.to_string())));
        // All of it had to.
        if has(Issue::Refusal) || has(Issue::Long) && !has_thoughts {
            return true;
        }
        let units = |text| checks::units_like(piece.source, text);
        // A wrong name can be longer than the right one, and a missing one
        // has its own finding, if any are compared.
        let size = |text: &str| match piece.scope.level {
            Level::Custom => checks::size(text),
            _ => checks::size(&spans::without_names(text)),
        };
        let as_long =
            |new: &str, old: &str| size(new) >= 0.9 * size(old) && sentences(new) >= sentences(old);
        let (source, old, new) = (units(piece.source), units(&first.text), units(&self.text));
        // The findings name paragraphs of the source, if there are as many.
        let named = if source.len() == old.len() {
            &source
        } else {
            &old
        };
        let had_to_change = |unit: &&str| {
            let name = Some(checks::first_words(unit));
            let mut findings = findings.iter();
            findings
                .any(|f| matches!(f.issue, Issue::NotTranslated | Issue::Short) && f.near == name)
        };
        let changed: Vec<bool> = named.iter().map(had_to_change).collect();
        if changed.contains(&true) {
            let sizes = |wanted: bool| -> f64 {
                let units = named.iter().zip(&changed).filter(|(_, c)| **c == wanted);
                units.map(|(unit, _)| checks::size(unit)).sum()
            };
            if sizes(true) > sizes(false) {
                return true;
            }
            if new.len() == old.len() {
                let others = |units: &[&str]| {
                    let units = units.iter().zip(&changed).filter(|(_, changed)| !**changed);
                    units.map(|(unit, _)| *unit).collect::<Vec<_>>().join("\n")
                };
                return as_long(&others(&new), &others(&old));
            }
        }
        let answer = first.without_markers(piece);
        as_long(&self.text, answer) && new.len() >= units(answer).len()
    }

    /// The answer in a text with pieces of the model's chat format: what
    /// comes after its thoughts and before its own end mark. Empty if the
    /// thoughts have no end.
    fn without_markers<'a>(&'a self, piece: &Piece<'a>) -> &'a str {
        let markers = self.checked.findings.iter().filter_map(|f| match &f.issue {
            // A piece of a numbered tag doesn't end the answer.
            Issue::Marker(marker) if checks::is_of_chat(marker) => Some(marker.as_str()),
            _ => None,
        });
        let markers: Vec<&str> = markers.collect();
        let mut rest = self.text.as_str();
        if markers.contains(&THOUGHTS[1]) {
            let any_length = matches!(piece.scope.level, Level::OwnTemplate | Level::Custom);
            let parts = rest.split(THOUGHTS[1]).map(str::trim);
            let answer = parts
                .filter(|part| !part.is_empty())
                .reduce(|before, after| {
                    if is_likelier_answer(before, after, piece.source, any_length) {
                        before
                    } else {
                        after
                    }
                });
            rest = answer.unwrap_or("");
            // There are still thoughts in it.
            if !any_length && 2.0 * checks::size(rest) > 3.0 * checks::size(piece.source) {
                return piece.source;
            }
        } else if markers.contains(&THOUGHTS[0]) {
            rest = rest.split(THOUGHTS[0]).next().unwrap_or("");
        }
        loop {
            let places = markers
                .iter()
                .filter_map(|m| Some((rest.find(m)?, m.len())));
            let Some((at, length)) = places.min() else {
                return rest.trim();
            };
            if !rest[..at].trim().is_empty() {
                return rest[..at].trim();
            }
            rest = &rest[at + length..];
            // `<|im_start|>assistant`
            for role in ["assistant", "model"] {
                rest = rest.strip_prefix(role).unwrap_or(rest);
            }
        }
    }

    fn worst(&self) -> u8 {
        let findings = self.checked.findings.iter();
        findings.map(|f| severity(&f.issue)).max().unwrap_or(0)
    }

    /// Less is better: first less grave findings, then fewer, then all
    /// lines kept, then more of the source's paragraphs.
    fn rank(&self, piece: &Piece<'_>) -> (u8, usize, bool, Reverse<usize>) {
        let units = |text| checks::units_like(piece.source, text).len();
        (
            self.worst(),
            self.checked.findings.len(),
            self.checked.again.is_some(),
            Reverse(units(&self.text).min(units(piece.source))),
        )
    }
}

/// A wrong number is in a text that is there. Of these the text is
/// missing, or isn't what was asked for.
fn severity(issue: &Issue) -> u8 {
    match issue {
        Issue::Refusal => 5,
        Issue::Missing | Issue::NotTranslated => 4,
        Issue::Short | Issue::UnknownEnd => 3,
        Issue::LeftInSource => 1,
        Issue::Long
        | Issue::Number(_)
        | Issue::Span(_)
        | Issue::CodeBlock
        | Issue::Term { .. }
        | Issue::Marker(_) => 0,
    }
}

/// Whether a second request may help. An own template can ask for a
/// summary, in which links have no place, and the model can't do anything
/// about how the provider ends its replies.
fn is_worth_asking(issue: &Issue, level: Level) -> bool {
    match issue {
        Issue::Span(_) | Issue::CodeBlock => level != Level::OwnTemplate,
        Issue::UnknownEnd => false,
        _ => true,
    }
}

impl Memory {
    /// What to tell the model in a second request; nothing if there should
    /// be none.
    fn corrections(&mut self, checked: &Checked, level: Level) -> Vec<String> {
        const MOST: usize = 5;
        if self.in_vain >= MOST_IN_VAIN {
            return Vec::new();
        }
        let mut lines: Vec<String> = Vec::new();
        lines.extend(checked.again.map(|again| again.correction()));
        let findings = checked.findings.iter();
        for finding in findings.filter(|f| is_worth_asking(&f.issue, level)) {
            let line = finding.issue.correction();
            if lines.len() == MOST || lines.contains(&line) {
                continue;
            }
            // Once per job: a term used in another sense stays so.
            if let Issue::Term { source, .. } = &finding.issue {
                if !self.asked_terms.insert(source.clone()) {
                    continue;
                }
            }
            lines.push(line);
        }
        lines.iter().map(|line| format!("- {line}")).collect()
    }

    fn finished(&mut self, piece: &Piece<'_>, result: &Translated) {
        self.works = true;
        self.lengths.0 += piece.source.chars().count();
        self.lengths.1 += result.text.chars().count();
    }

    /// How much longer than its source a result gets, for the progress.
    fn ratio(&self, piece: &Piece<'_>) -> f32 {
        if self.lengths.0 > 0 {
            return self.lengths.1 as f32 / self.lengths.0 as f32;
        }
        let dense = |code: Option<&str>| matches!(code, Some("zh" | "ja" | "ko"));
        match (dense(piece.scope.source), piece.scope.target.as_deref()) {
            (true, Some(to)) if !dense(Some(to)) => 2.5,
            (false, Some(to)) if dense(Some(to)) => 0.4,
            _ => 1.0,
        }
    }
}

/// Shows the progress of one part.
struct Shown<'a> {
    parts: &'a JobParts,
    /// The parts before it, as a share of the job.
    start: f32,
    /// This part's own share.
    share: f32,
    /// Letters its reply will have.
    expected: f32,
    /// It is asked for a second time.
    second: AtomicBool,
}

impl Shown<'_> {
    fn begin(&self, part: usize) {
        self.parts.update(|progress| {
            progress.part = part;
            progress.phase = Phase::Working;
            progress.fraction = progress.fraction.max(self.start);
        });
    }

    fn again(&self) {
        self.second.store(true, Ordering::Relaxed);
        self.resume();
    }

    /// The request goes out, or a wait is over.
    fn resume(&self) {
        let phase = if self.second.load(Ordering::Relaxed) {
            Phase::Again
        } else {
            Phase::Working
        };
        self.parts.update(|progress| progress.phase = phase);
    }

    fn waiting(&self, until: Instant) {
        let phase = Phase::Waiting { until };
        self.parts.update(|progress| progress.phase = phase);
    }

    fn text(&self, chars: usize) {
        let received = (chars as f32 / self.expected.max(1.0)).min(0.95);
        let fraction = self.start + self.share * received;
        self.parts
            .update(|progress| progress.fraction = progress.fraction.max(fraction));
    }
}

/// What the user gets for this part.
fn finish(piece: &Piece<'_>, attempt: Attempt, several: bool) -> Translated {
    let Attempt {
        text,
        html,
        checked,
    } = attempt;
    let mut findings = checked.findings;
    let refused = findings.iter().any(|f| f.issue == Issue::Refusal);
    // The words can be wrong, but so short a reply isn't this part either.
    if several && refused && 2.0 * checks::size(&text) < checks::size(piece.source) {
        return in_source(piece);
    }
    if several {
        for finding in &mut findings {
            let start = || checks::first_words(piece.source);
            finding.near.get_or_insert_with(start);
        }
    }
    Translated {
        text,
        findings,
        html,
    }
}

/// The original text in place of a result.
fn in_source(piece: &Piece<'_>) -> Translated {
    Translated {
        text: piece.source.to_string(),
        findings: vec![Finding {
            issue: Issue::LeftInSource,
            near: Some(checks::first_words(piece.source)),
        }],
        html: None,
    }
}

fn left_in_source(result: &Translated) -> bool {
    let mut issues = result.findings.iter().map(|f| &f.issue);
    issues.any(|issue| *issue == Issue::LeftInSource)
}

/// The end of the part before and of its result, so that names and tone
/// stay the same. `None` if the two can't be matched or say too much.
fn context(source: &str, result: &Translated) -> Option<(String, String)> {
    if left_in_source(result) {
        return None;
    }
    let output = result.text.as_str();
    let fits = |(a, b): &(&str, &str)| weight(a) <= MAX_CONTEXT && weight(b) <= 2 * MAX_CONTEXT;
    let (a, b) = (
        checks::units_like(source, source),
        checks::units_like(source, output),
    );
    let paragraphs = (a.len() == b.len())
        .then(|| {
            let pairs = a.iter().zip(&b).rev();
            pairs
                .map(|(a, b)| (from(source, a), from(output, b)))
                .take_while(fits)
                .last()
        })
        .flatten();
    let sentences = || Some((last_sentence(source), last_sentence(output))).filter(fits);
    let (a, b) = paragraphs.or_else(sentences)?;
    Some((a.to_string(), b.to_string()))
}

/// A reply without the end of the part before, in case the model has
/// repeated its translation of that in front.
pub(super) fn without_earlier<'t>(
    reply: &'t str,
    source: &str,
    earlier: &[(&str, &str)],
) -> &'t str {
    // Two short sentences can become the same one.
    const LONG: usize = 40;
    let Some((before, answer)) = earlier.last() else {
        return reply;
    };
    let answer = answer.trim();
    let Some(rest) = reply.strip_prefix(answer) else {
        return reply;
    };
    let units = |text| checks::units_like(source, text).len();
    let whole = answer.ends_with(|c: char| !c.is_alphanumeric())
        || !rest.starts_with(|c: char| !c.is_whitespace());
    let repeated = weight(answer) >= LONG || units(reply) > units(source);
    if whole && repeated && !source.trim_start().starts_with(before.trim()) {
        rest.trim_start()
    } else {
        reply
    }
}

/// `text` from the start of its piece `unit` on.
fn from<'t>(text: &'t str, unit: &'t str) -> &'t str {
    text[unit.as_ptr() as usize - text.as_ptr() as usize..].trim_end()
}

/// The results in one text, with the line ends of the source.
fn join(source: &str, pieces: &[Piece<'_>], results: Vec<Translated>) -> Translated {
    let mut joined = Translated::default();
    for (piece, result) in pieces.iter().zip(results) {
        // Only a text in one part has any.
        joined.html = result.html;
        joined.text.push_str(&result.text);
        joined.text.push_str(&gap(piece, &result.text));
        for finding in result.findings {
            if !joined.findings.contains(&finding) {
                joined.findings.push(finding);
            }
        }
    }
    joined.text = joined.text.trim().to_string();
    if has_only_crlf(source) {
        joined.text = joined.text.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    joined
}

/// What stands between a result and the next one.
fn gap(piece: &Piece<'_>, result: &str) -> String {
    let after = piece.after.replace("\r\n", "\n").replace('\r', "\n");
    if after.contains('\n') {
        return after;
    }
    // Chinese and Japanese have no space between two sentences.
    let dense = |c: char| {
        (is_cjk(c) && !matches!(c, '\u{ac00}'..='\u{d7af}'))
            || matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}')
    };
    match after.as_str() {
        "" if piece.source.ends_with(|c| dense(c) || is_unspaced(c))
            && !result.ends_with(|c| dense(c) || is_unspaced(c)) =>
        {
            " ".into()
        }
        " " if result.ends_with(dense) && !piece.source.ends_with(dense) => String::new(),
        _ => after,
    }
}

/// Text from Windows. Models answer with `\n`.
fn has_only_crlf(text: &str) -> bool {
    let bytes = text.as_bytes();
    let single = |(i, b): (usize, &u8)| *b == b'\n' && (i == 0 || bytes[i - 1] != b'\r');
    text.contains("\r\n") && !bytes.iter().enumerate().any(single)
}
