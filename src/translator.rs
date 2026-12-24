//! Translator orchestration.
//!
//! Cuts a long text → renders a prompt for each part → calls the provider
//! → post-processes and checks the reply.
//!
//! M1 callers wire one of:
//!   - `Action::Translate { code: "de" }`
//!   - `Action::FixGrammar`
//!   - `Action::Rewrite`
//!   - `Action::Custom { instruction: "..." }`
//!
//! ...with a `LlmProvider` impl and a `Config`. The translator does no I/O of
//! its own — clipboard read/write is the caller's concern.

use crate::checks;
use crate::config::Config;
use crate::error::TranslateError;
use crate::glossary::Glossary;
use crate::llm::templates::{TemplateContext, TemplateKind, Templates};
use crate::llm::LlmProvider;
use crate::memory::ExampleSource;
use crate::spans;

mod job;
mod run;
#[cfg(test)]
mod run_tests;

pub use job::{JobParts, PartCount, Phase, Progress, QuietTerms, Translated};

/// What the user wants to do with their clipboard text.
#[derive(Debug, Clone)]
pub enum Action {
    /// Translate to the language identified by ISO code (must match a slot in config).
    Translate {
        code: String,
        /// Display label of the slot that was picked ("Deutsch (formell)").
        /// Several slots may share a code with different labels, and the
        /// label is what the template tells the model to produce, so the
        /// picker always passes it. `None` (CLI `--translate-to`) falls
        /// back to the first slot whose code matches.
        label: Option<String>,
    },
    FixGrammar,
    Rewrite,
    Custom {
        instruction: String,
    },
}

pub struct Translator<'a> {
    config: &'a Config,
    provider: &'a dyn LlmProvider,
    templates: &'a Templates,
    glossary: &'a Glossary,
    quiet: QuietTerms,
    examples: Option<&'a dyn ExampleSource>,
    pauses: run::Pauses,
}

/// What the template of an action is filled with.
struct TemplateInputs {
    kind: TemplateKind,
    target_label: String,
    target_code: Option<String>,
    instruction: String,
}

impl TemplateInputs {
    fn context<'a>(&'a self, glossary: &'a str) -> TemplateContext<'a> {
        match self.kind {
            TemplateKind::Translate => TemplateContext::for_translate(&self.target_label, glossary),
            TemplateKind::FixGrammar => TemplateContext::for_fix_grammar(glossary),
            TemplateKind::Rewrite => TemplateContext::for_rewrite(glossary),
            TemplateKind::Custom => TemplateContext::for_custom(&self.instruction, glossary),
        }
    }
}

impl<'a> Translator<'a> {
    pub fn new(
        config: &'a Config,
        provider: &'a dyn LlmProvider,
        templates: &'a Templates,
        glossary: &'a Glossary,
    ) -> Self {
        Self {
            config,
            provider,
            templates,
            glossary,
            quiet: QuietTerms::new(),
            examples: None,
            pauses: run::Pauses::default(),
        }
    }

    /// Don't warn about these glossary entries. The model is still told to
    /// use them.
    pub fn with_quiet_terms(mut self, quiet: QuietTerms) -> Self {
        self.quiet = quiet;
        self
    }

    /// Show the model how the user corrected similar sentences.
    pub fn with_examples(mut self, examples: &'a dyn ExampleSource) -> Self {
        self.examples = Some(examples);
        self
    }

    /// Tests don't wait for rate limits and broken connections.
    #[doc(hidden)]
    pub fn with_pauses(mut self, pause: std::time::Duration) -> Self {
        self.pauses = run::Pauses::all(pause);
        self
    }

    /// [`Self::run`] for callers that only take the text.
    pub async fn execute(
        &self,
        action: &Action,
        clipboard_text: &str,
    ) -> Result<String, TranslateError> {
        let result = self
            .run(action, clipboard_text, &JobParts::default())
            .await?;
        if !result.findings.is_empty() {
            let findings = result.findings.len();
            tracing::warn!(findings, "the result may be damaged");
        }
        Ok(result.text)
    }

    fn resolve_template_inputs(&self, action: &Action) -> Result<TemplateInputs, TranslateError> {
        let mut inputs = TemplateInputs {
            kind: TemplateKind::Translate,
            target_label: String::new(),
            target_code: None,
            instruction: String::new(),
        };
        match action {
            Action::Translate { code, label } => {
                inputs.target_label = match label {
                    Some(label) => label.clone(),
                    None => self.config.label_for_code(code)?.to_string(),
                };
                inputs.target_code = Some(code.clone());
            }
            Action::FixGrammar => inputs.kind = TemplateKind::FixGrammar,
            Action::Rewrite => inputs.kind = TemplateKind::Rewrite,
            Action::Custom { instruction } => {
                if instruction.trim().is_empty() {
                    return Err(TranslateError::InvalidClipboard(
                        "custom instruction is empty".into(),
                    ));
                }
                inputs.kind = TemplateKind::Custom;
                inputs.instruction = instruction.clone();
            }
        }
        Ok(inputs)
    }
}

/// White space, and what Unicode calls `Default_Ignorable_Code_Point`: spaces
/// without a width, joiners, marks for the direction, fillers.
fn shows_nothing(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fff8}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
        )
}

// ---------------------------------------------------------------------------
// Post-processing (spec §5.6)
// ---------------------------------------------------------------------------

pub fn post_process(model_output: &str, source_text: &str) -> String {
    let trimmed = strip_thinking(model_output.trim(), source_text);
    let dequoted = strip_wrapping_quotes_if_safe(trimmed, source_text);
    strip_preamble(&dequoted, source_text).into_owned()
}

/// Some local servers send the model's thoughts as part of the text. An
/// unclosed block stays: nothing says where the answer begins.
fn strip_thinking<'a>(text: &'a str, source: &str) -> &'a str {
    let thoughts = text.strip_prefix("<think>");
    match thoughts.and_then(|text| text.split_once("</think>")) {
        Some((_, answer)) if !source.contains("<think>") => answer.trim(),
        _ => text,
    }
}

/// The answer in a reply that has only the end of the thoughts: some models
/// get `<think>` from the server's template. Nothing is cut if the mark can
/// belong to the text, if too little would be left, or if the answer can be
/// what stands before it: too much text is seen, missing text isn't.
/// `any_length`: an own prompt can ask for a summary.
fn strip_unopened_thinking<'a>(
    text: &'a str,
    source: &str,
    prompt: &str,
    any_length: bool,
) -> &'a str {
    let Some((thoughts, answer)) = text.split_once("</think>") else {
        return text;
    };
    let blank = |c| c == ' ' || c == '\t';
    let (before, after) = (
        thoughts.trim_end_matches(blank),
        answer.trim_start_matches(blank),
    );
    let on_its_own = before.is_empty() || before.ends_with('\n') || after.starts_with(['\r', '\n']);
    let mentioned = |text: &str| text.contains("think>");
    let answer = answer.trim();
    let enough = any_length || 2.0 * checks::size(answer) >= checks::size(source);
    let is_mark = on_its_own && !mentioned(source) && !mentioned(prompt) && !mentioned(thoughts);
    if is_mark
        && enough
        && !answer.is_empty()
        && !spans::is_in_block(text, thoughts.len())
        && !is_likelier_answer(thoughts.trim(), answer, source, any_length)
    {
        answer
    } else {
        text
    }
}

/// Whether the text before `</think>` is the answer rather than the one
/// `after` it: its length is nearer to that of the source. Where any length
/// can be right, it is much longer and doesn't read like thoughts.
fn is_likelier_answer(before: &str, after: &str, source: &str, any_length: bool) -> bool {
    let size = checks::size;
    if any_length {
        return size(before) > 4.0 * size(after) && !reads_like_thoughts(before, source);
    }
    let distance = |text| (size(text) / size(source)).ln().abs();
    3.0 * size(before) >= 2.0 * size(source) && distance(before) < distance(after)
}

/// Models begin their thoughts like this, or speak of "the user" in them.
fn reads_like_thoughts(text: &str, source: &str) -> bool {
    const BEGINNINGS: [&str; 4] = ["okay", "alright", "hmm", "嗯"];
    const USER: [&str; 11] = [
        "the user",
        "der nutzer",
        "der benutzer",
        "kullanıcı",
        "l'utilisateur",
        "el usuario",
        "o usuário",
        "пользовател",
        "用户",
        "ユーザー",
        "사용자",
    ];
    let (text, source) = (text.to_lowercase(), source.to_lowercase());
    BEGINNINGS.iter().any(|word| text.starts_with(word))
        || USER
            .iter()
            .any(|word| text.contains(word) && !source.contains(word))
}

const QUOTE_PAIRS: &[(char, char)] = &[
    ('"', '"'),
    ('\u{201C}', '\u{201D}'),
    ('\u{00AB}', '\u{00BB}'),
    ('\u{201E}', '\u{201C}'),
];

/// Every mark a text can start or end with when the quotes are its own.
const QUOTE_MARKS: &str = "\"“”„«»‹›'‘’「」『』《》";

/// What can stand before or after such a mark: `**"Yes"**`, `("Yes")`.
const AROUND_QUOTES: &[char] = &['*', '_', '~', '#', '>', '-', '(', ')', '[', ']', ' '];

/// Remove quotes the model put around the whole reply. They are the
/// text's own if the source starts or ends with a quotation mark of any
/// kind (the model may write another one), or if the same mark also occurs
/// inside: a text that begins and ends with speech isn't one quotation.
fn strip_wrapping_quotes_if_safe(text: &str, source: &str) -> String {
    let source = source.trim().trim_matches(AROUND_QUOTES);
    let mut inner = text.chars();
    let (Some(first), Some(last)) = (inner.next(), inner.next_back()) else {
        return text.to_string();
    };
    let inner = inner.as_str();
    let quoted_source = source.starts_with(|c| QUOTE_MARKS.contains(c))
        || source.ends_with(|c| QUOTE_MARKS.contains(c));
    if !QUOTE_PAIRS.contains(&(first, last)) || quoted_source || inner.contains([first, last]) {
        return text.to_string();
    }
    inner.trim().to_string()
}

/// Whether the text itself begins with "Translation:" or the like, in any
/// language.
fn has_own_preamble(source: &str) -> bool {
    let line = source.trim_start().lines().next().unwrap_or_default();
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    // Not the one in 10:30.
    let mut colons = line.match_indices([':', '：']).filter(|(at, colon)| {
        let (before, after) = (&line[..*at], &line[at + colon.len()..]);
        !(digit(before.chars().next_back()) && digit(after.chars().next()))
    });
    let label = colons.next().map(|(at, _)| &line[..at]);
    label.is_some_and(checks::is_translation_label)
}

fn strip_preamble<'a>(text: &'a str, source: &str) -> std::borrow::Cow<'a, str> {
    const PREAMBLES: &[&str] = &["Here is the translation:", "Translation:", "Übersetzung:"];
    if has_own_preamble(source) {
        return std::borrow::Cow::Borrowed(text);
    }
    for p in PREAMBLES {
        // `text.get(..n)` returns `None` if `n` is not a UTF-8 char boundary,
        // unlike `&text[..n]` which would panic. This matters for source-text
        // languages whose first char is multi-byte (e.g., Turkish `ı`, Cyrillic,
        // CJK) — without `get`, byte-indexing into the prefix length panics.
        let Some(prefix) = text.get(..p.len()) else {
            continue;
        };
        if prefix.eq_ignore_ascii_case(p) {
            // Safe: we just confirmed `p.len()` is a char boundary via `get`.
            let rest = &text[p.len()..];
            return std::borrow::Cow::Owned(rest.trim_start().to_string());
        }
    }
    std::borrow::Cow::Borrowed(text)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;

    // -------- post_process tests (preserved from Task 5) ---------------------

    #[test]
    fn trims_whitespace() {
        assert_eq!(post_process("  hello  \n", "input"), "hello");
    }

    #[test]
    fn strips_wrapping_ascii_quotes_when_source_unquoted() {
        assert_eq!(post_process("\"hello\"", "input"), "hello");
    }

    #[test]
    fn preserves_quotes_when_source_was_also_quoted() {
        assert_eq!(post_process("\"hello\"", "\"input\""), "\"hello\"");
    }

    #[test]
    fn strips_curly_quotes() {
        assert_eq!(post_process("\u{201C}hello\u{201D}", "input"), "hello");
    }

    #[test]
    fn strips_german_low_9_quotes() {
        assert_eq!(post_process("\u{201E}hallo\u{201C}", "input"), "hallo");
    }

    #[test]
    fn strips_french_guillemets() {
        assert_eq!(post_process("\u{00AB}bonjour\u{00BB}", "input"), "bonjour");
    }

    #[test]
    fn strips_translation_preamble() {
        assert_eq!(post_process("Translation: Hallo", "Hello"), "Hallo");
    }

    #[test]
    fn strips_translation_preamble_after_outer_quotes_are_removed() {
        assert_eq!(post_process("\"Translation: Hallo\"", "Hello"), "Hallo");
    }

    #[test]
    fn strips_german_preamble() {
        assert_eq!(post_process("Übersetzung: Hallo", "Hello"), "Hallo");
    }

    #[test]
    fn strips_full_translation_preamble() {
        assert_eq!(
            post_process("Here is the translation: Hallo", "Hello"),
            "Hallo"
        );
    }

    #[test]
    fn strips_preamble_with_leading_newline_after_trim() {
        assert_eq!(
            post_process("\n\nHere is the translation: Hallo", "Hello"),
            "Hallo"
        );
    }

    #[test]
    fn a_preamble_of_the_text_itself_stays() {
        for (reply, source) in [
            ("Translation: 3 pages", "Übersetzung: 3 Seiten"),
            ("Übersetzung: 3 Seiten", "Translation: 3 pages"),
            ("Translation: 3 pages", "Traduction : 3 pages"),
            ("Translation: 3 pages", "翻译：3页"),
            ("Translation: 3 pages", "Tercüme: 3 sayfa"),
            ("Translation: 3 pages", "Translation: 3 page"),
            ("Translation: 3 pages", "ÇEVİRİ: 3 sayfa"),
            ("Translation: 3 pages", "ÇEVI\u{307}RI\u{307}: 3 sayfa"),
            ("Translation: 3 pages", "U\u{308}bersetzung: 3 Seiten"),
            ("Translation: 3 pages", "Türkçesi: 3 sayfa"),
            ("Übersetzung: 3 Seiten", "Version française : 3 pages"),
            ("Translation: 3 pages", "Dolmetscher, 10:30: 3 Seiten"),
            (
                "Here is the translation: 3 pages",
                "Hier ist die Übersetzung:\n3 Seiten",
            ),
        ] {
            assert_eq!(post_process(reply, source), reply);
        }
        // Another label, or the word without one, is no reason.
        for source in [
            "Hinweis: ruf an",
            "Die Übersetzung fehlt.",
            "Unser Dolmetscher kommt um 10:30 Uhr",
            "Notre interprète arrive à 10:30",
        ] {
            assert_eq!(post_process("Translation: Call me", source), "Call me");
        }
    }

    #[test]
    fn preamble_is_case_insensitive() {
        assert_eq!(post_process("translation: Hallo", "Hello"), "Hallo");
    }

    #[test]
    fn preserves_wrapping_quotes_when_source_started_with_curly_quote() {
        assert_eq!(
            post_process("\u{201C}Hallo\u{201D}", "\u{201C}Hello\u{201D}"),
            "\u{201C}Hallo\u{201D}"
        );
    }

    #[test]
    fn a_text_that_begins_and_ends_with_speech_keeps_every_quote() {
        let speech = "\"Ich komme\", sagte sie. \"Auf Wiedersehen.\"";
        for source in [
            "“I will come,” she said. “Goodbye.”",
            "„Ik kom,” zei ze. „Tot ziens.”",
            "«Je viens», dit-elle. «Au revoir.»",
            "'I will come,' she said. 'Goodbye.'",
            "「行くよ」と彼女は言った。「さようなら」",
            // The source has no mark at all: the reply's are still speech.
            "She said she would come and said goodbye.",
        ] {
            assert_eq!(post_process(speech, source), speech, "{source}");
        }
    }

    #[test]
    fn a_quoted_source_keeps_its_quotes_whatever_mark_the_model_writes() {
        for source in [
            "„Ich komme.“",
            "“Ich komme.”",
            "«Ich komme.»",
            "'Ich komme.'",
            "「行きます。」",
            // Only the end is quoted.
            "Sie sagte: „Ich komme.“",
            "**„Ich komme.“**",
            "(„Ich komme.“)",
            "> - „Ich komme“, sagte sie.",
        ] {
            assert_eq!(
                post_process("\"I will come.\"", source),
                "\"I will come.\"",
                "{source}"
            );
        }
        assert_eq!(
            post_process("\"I will come.\"", "Ich komme."),
            "I will come."
        );
    }

    #[test]
    fn thoughts_before_the_answer_are_dropped() {
        let reply = "<think>\nThey want \"Hallo\".\n</think>\n\n\"Hallo\"";
        assert_eq!(post_process(reply, "Hello"), "Hallo");
        // Not thoughts, or no end of them.
        let about = "<think>a</think> bleibt";
        assert_eq!(post_process(about, "<think>a</think> stays"), about);
        assert_eq!(post_process("<think> Hallo", "Hello"), "<think> Hallo");
    }

    #[test]
    fn thoughts_that_only_have_an_end_are_dropped() {
        let cut = |reply, source| strip_unopened_thinking(reply, source, "Translate.", false);
        for (reply, answer) in [
            ("They greet.\n</think>\n\nHallo", "Hallo"),
            ("They greet.</think>\nHallo", "Hallo"),
            ("They greet.\r\n</think> Hallo", "Hallo"),
            ("</think> Hallo", "Hallo"),
            (
                "Hm.\n</think>\nHallo\n\nNote: informal.",
                "Hallo\n\nNote: informal.",
            ),
            // Up to the first one.
            ("Hm.\n</think>\nHallo\n</think>\nHi", "Hallo\n</think>\nHi"),
        ] {
            assert_eq!(cut(reply, "Hello"), answer);
        }
        let long = "Hello, and thank you all for coming.";
        for (reply, source) in [
            ("Hallo", "Hello"),
            ("Hallo\n</think>", "Hello"),
            ("Der Tag </think> endet hier.", "This ends here."),
            ("<think>\na</think>\nHallo", "Hello"),
            ("a\n</think>\nb", "a\n</think>\nb"),
            ("a\n</think>\nb", "<think>a"),
            ("They greet.\n</think>\nHallo", long),
        ] {
            assert_eq!(cut(reply, source), reply);
        }
        // An own prompt can ask for less, and for the mark.
        let reply = "They greet.\n</think>\nHallo";
        let own = |prompt| strip_unopened_thinking(reply, long, prompt, true);
        assert_eq!(own("One word."), "Hallo");
        assert_eq!(own("Think in <think> marks."), reply);
        let empty = strip_unopened_thinking("Hm.\n</think>\n", long, "", true);
        assert_eq!(empty, "Hm.\n</think>\n");
    }

    /// Then everything stays, with a warning.
    #[test]
    fn the_answer_can_be_before_the_end_of_the_thoughts() {
        let source = "Hello, and thank you all for coming.";
        let answer = "Hallo, und danke, dass ihr alle da seid.";
        let english = "They want German. ".repeat(5);
        let more = source.repeat(3);
        let is_cut = |before: &str, after: &str, any_length: bool| {
            let reply = format!("{before}\n</think>\n\n{after}");
            let rest = strip_unopened_thinking(&reply, source, "", any_length);
            assert!(rest == reply || rest == after);
            rest == after
        };
        for (before, after, cut) in [
            (answer, "Ich hoffe, das hilft dir.", false),
            (
                answer,
                "I hope that this is what you need, my friend.",
                false,
            ),
            (answer, more.as_str(), false),
            ("They greet.", answer, true),
            ("They greet.", "Hallo und danke.", false),
            (english.trim_end(), answer, true),
            // In a block of code.
            (
                "They greet.\n```\na",
                "Hallo, und danke an euch alle.\n```",
                false,
            ),
        ] {
            assert_eq!(is_cut(before, after, false), cut, "{before} | {after}");
        }
        // An own prompt can want any length.
        for (before, after, cut) in [
            (answer, "Done.", false),
            (answer, "Hallo, danke.", true),
            ("Okay, so this is a greeting.", "Hi!", true),
            ("它是一个问候，用户想要一个德语的版本。", "Hi!", true),
            ("Hello to all of you, thank you.", "Hi!", false),
        ] {
            assert_eq!(is_cut(before, after, true), cut, "{before} | {after}");
        }
        // The text itself is about a user.
        let reply = "Der Benutzer fehlt in der Tabelle.\n</think>\n\nDone.";
        let own = |source| strip_unopened_thinking(reply, source, "", true);
        assert_eq!(own("Der Benutzer fehlt."), reply);
        assert_eq!(own("He is not there."), "Done.");
    }

    #[test]
    fn a_reply_of_quotes_only_does_not_panic() {
        assert_eq!(post_process("\"", "x"), "\"");
        assert_eq!(post_process("\"\"", "x"), "");
        assert_eq!(post_process("", "x"), "");
    }

    #[test]
    fn does_not_panic_on_utf8_first_char_shorter_than_preamble() {
        // Regression: the original byte-index slice panicked on text whose
        // first multi-byte char straddled the preamble's byte length.
        // Turkish "ı" is 2 bytes; "Bir aracıyı" has bytes that are not on
        // char boundaries at offsets 12 / 13 — exactly within the
        // "Translation:" (12) and "Übersetzung:" (13) prefix probes.
        let turkish = "Bir aracıyı M1→M2 ve M2→M3 şablonlarını takip ederek...";
        // Should not panic; preamble doesn't match, so output equals input
        // (modulo trim).
        assert_eq!(post_process(turkish, "irrelevant"), turkish);
    }

    #[test]
    fn handles_multibyte_text_with_matching_preamble() {
        // The preamble itself is ASCII; the rest can be anything.
        let model = "Translation: Hallöchen, schöne Welt 🌍";
        assert_eq!(post_process(model, "Hello"), "Hallöchen, schöne Welt 🌍");
    }

    #[test]
    fn preserves_internal_formatting() {
        let input = "Line 1\nLine 2\n\n- bullet";
        let model = "Line 1\nLine 2\n\n- bullet";
        assert_eq!(post_process(model, input), input);
    }

    #[test]
    fn preserves_internal_quotes() {
        let model = "She said \"hello\" politely";
        assert_eq!(post_process(model, "input"), "She said \"hello\" politely");
    }

    #[test]
    fn no_op_on_clean_text() {
        assert_eq!(
            post_process("Hallo, Welt.", "Hello, world."),
            "Hallo, Welt."
        );
    }

    // ----------- Translator tests (M4 signature) -----------

    use crate::glossary::{Glossary, GlossaryEntry};
    use crate::llm::templates::Templates;

    fn templates() -> Templates {
        Templates::built_in()
    }

    fn empty_glossary() -> Glossary {
        Glossary::empty()
    }

    /// Mock provider that captures the system prompt and returns a fixed reply.
    struct CapturingProvider {
        captured: Mutex<Option<(String, String)>>,
        reply: String,
    }

    impl CapturingProvider {
        fn new(reply: impl Into<String>) -> Self {
            Self {
                captured: Mutex::new(None),
                reply: reply.into(),
            }
        }
        fn captured(&self) -> (String, String) {
            self.captured
                .lock()
                .unwrap()
                .clone()
                .expect("provider was never called")
        }
    }

    #[async_trait]
    impl LlmProvider for CapturingProvider {
        async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
            *self.captured.lock().unwrap() = Some((system.to_string(), user.to_string()));
            Ok(self.reply.clone())
        }
    }

    #[tokio::test]
    async fn translate_action_passes_target_label_to_template() {
        let cfg = Config::default();
        let provider = CapturingProvider::new("Hallo, Welt.");
        let templates = templates();
        let glossary = empty_glossary();
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        let result = t
            .execute(
                &Action::Translate {
                    code: "de".into(),
                    label: None,
                },
                "Hello, world.",
            )
            .await
            .unwrap();
        assert_eq!(result, "Hallo, Welt.");
        let (system, user) = provider.captured();
        assert!(system.contains("Translate the user's text into Deutsch."));
        assert_eq!(user, "Hello, world.");
    }

    #[tokio::test]
    async fn a_reply_with_nothing_left_in_it_is_an_error() {
        let cfg = Config::default();
        let templates = templates();
        let glossary = empty_glossary();
        for (reply, empty) in [
            ("", true),
            (" \n", true),
            ("\"\"", true),
            ("\u{201C} \u{201D}", true),
            ("Translation:", true),
            ("Übersetzung: \n", true),
            ("\u{200B}", true),
            ("\u{FEFF}\u{2060}", true),
            ("\u{200E} \u{AD}\n", true),
            ("-", false),
            ("\u{200B}a", false),
            ("\u{2764}\u{FE0F}", false),
        ] {
            let provider = CapturingProvider::new(reply);
            let translator = Translator::new(&cfg, &provider, &templates, &glossary);
            let custom = Action::Custom {
                instruction: "make it formal".into(),
            };
            for action in [Action::FixGrammar, Action::Rewrite, custom] {
                let result = translator.execute(&action, "Hello").await;
                assert_eq!(
                    matches!(result, Err(TranslateError::EmptyReply)),
                    empty,
                    "{reply:?} {result:?}"
                );
            }
        }
    }

    /// B4: default slots 2 and 3 share `de`; picking slot 3 must run
    /// "Deutsch (formell)", not the first `de` slot's plain label.
    #[tokio::test]
    async fn translate_uses_the_picked_slot_label_when_slots_share_a_code() {
        let cfg = Config::default();
        assert_eq!(cfg.languages.slot_2.code, cfg.languages.slot_3.code);
        let templates = templates();
        let glossary = empty_glossary();

        let formal = CapturingProvider::new("Guten Tag.");
        Translator::new(&cfg, &formal, &templates, &glossary)
            .execute(
                &Action::Translate {
                    code: "de".into(),
                    label: Some(cfg.languages.slot_3.label.clone()),
                },
                "Hello.",
            )
            .await
            .unwrap();
        let (system, _) = formal.captured();
        assert!(
            system.contains("Translate the user's text into Deutsch (formell)."),
            "{system}"
        );

        let plain = CapturingProvider::new("Hallo.");
        Translator::new(&cfg, &plain, &templates, &glossary)
            .execute(
                &Action::Translate {
                    code: "de".into(),
                    label: Some(cfg.languages.slot_2.label.clone()),
                },
                "Hello.",
            )
            .await
            .unwrap();
        let (system, _) = plain.captured();
        assert!(system.contains("Translate the user's text into Deutsch."));
        assert!(!system.contains("formell"));
    }

    #[tokio::test]
    async fn source_language_variable_holds_the_detected_language() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("templates")).unwrap();
        std::fs::write(
            dir.path().join("templates/translate.j2"),
            "From {{ source_language }} to {{ target_language }}.{{ glossary_block }}",
        )
        .unwrap();
        let cfg = Config::default();
        let templates = Templates::load(dir.path(), &cfg.templates).unwrap();
        let glossary = empty_glossary();
        let action = Action::Translate {
            code: "en".into(),
            label: None,
        };
        for (source, expected) in [
            (
                "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist.",
                "From German to English.",
            ),
            // Nothing to detect: the variable says so instead of guessing.
            ("12345", "From unknown to English."),
        ] {
            let provider = CapturingProvider::new("ok");
            Translator::new(&cfg, &provider, &templates, &glossary)
                .execute(&action, source)
                .await
                .unwrap();
            assert_eq!(provider.captured().0, expected);
        }
    }

    #[tokio::test]
    async fn fix_grammar_action_uses_fix_grammar_template() {
        let cfg = Config::default();
        let provider = CapturingProvider::new("He doesn't know.");
        let templates = templates();
        let glossary = empty_glossary();
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        let result = t
            .execute(&Action::FixGrammar, "He dont know.")
            .await
            .unwrap();
        assert_eq!(result, "He doesn't know.");
        let (system, _) = provider.captured();
        assert!(system.contains("IN THE SAME LANGUAGE"));
        assert!(system.contains("MINIMUM changes"));
    }

    #[tokio::test]
    async fn rewrite_action_uses_rewrite_template() {
        let cfg = Config::default();
        let provider = CapturingProvider::new("Concise version.");
        let templates = templates();
        let glossary = empty_glossary();
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        let _ = t
            .execute(&Action::Rewrite, "verbose original")
            .await
            .unwrap();
        let (system, _) = provider.captured();
        assert!(system.contains("MAY restructure sentences"));
    }

    #[tokio::test]
    async fn custom_action_includes_user_instruction() {
        let cfg = Config::default();
        let provider = CapturingProvider::new("formal output");
        let templates = templates();
        let glossary = empty_glossary();
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        let _ = t
            .execute(
                &Action::Custom {
                    instruction: "make this sound diplomatic".into(),
                },
                "raw text",
            )
            .await
            .unwrap();
        let (system, _) = provider.captured();
        assert!(system.contains("make this sound diplomatic"));
    }

    #[tokio::test]
    async fn translate_action_with_unknown_code_returns_unsupported_language() {
        let cfg = Config::default();
        let provider = CapturingProvider::new("");
        let templates = templates();
        let glossary = empty_glossary();
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        let err = t
            .execute(
                &Action::Translate {
                    code: "fr".into(),
                    label: None,
                },
                "Hello",
            )
            .await
            .unwrap_err();
        assert!(matches!(err, TranslateError::UnsupportedLanguage(_)));
    }

    #[tokio::test]
    async fn custom_action_with_empty_instruction_errors() {
        let cfg = Config::default();
        let provider = CapturingProvider::new("");
        let templates = templates();
        let glossary = empty_glossary();
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        let err = t
            .execute(
                &Action::Custom {
                    instruction: "   ".into(),
                },
                "Hello",
            )
            .await
            .unwrap_err();
        assert!(matches!(err, TranslateError::InvalidClipboard(_)));
    }

    #[tokio::test]
    async fn provider_output_is_post_processed_before_returning() {
        let cfg = Config::default();
        let provider = CapturingProvider::new("\"Hallo, Welt.\"");
        let templates = templates();
        let glossary = empty_glossary();
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        let result = t
            .execute(
                &Action::Translate {
                    code: "de".into(),
                    label: None,
                },
                "Hello, world.",
            )
            .await
            .unwrap();
        assert_eq!(result, "Hallo, Welt."); // wrapping quotes stripped
    }

    #[tokio::test]
    async fn glossary_block_is_injected_when_entries_match() {
        // Spec §5.4: matching entries inject into `{{ glossary_block }}`.
        let cfg = Config::default();
        let provider = CapturingProvider::new("Hallo, Welt.");
        let templates = templates();
        let mut glossary = Glossary::empty();
        glossary.entries_mut().push(GlossaryEntry {
            source: "Smart Table".into(),
            target: "Smart Table".into(),
            languages: vec!["*".into()],
            note: None,
        });
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        // Source contains the term.
        let _ = t
            .execute(
                &Action::Translate {
                    code: "de".into(),
                    label: None,
                },
                "We sell a Smart Table for the kitchen.",
            )
            .await
            .unwrap();
        let (system, _) = provider.captured();
        assert!(
            system.contains("GLOSSARY"),
            "system prompt should contain glossary block; got: {system}"
        );
        assert!(system.contains("Smart Table"));
    }

    #[tokio::test]
    async fn glossary_block_omitted_when_no_entries_match() {
        // No matching entries → block is empty → no `GLOSSARY` header.
        let cfg = Config::default();
        let provider = CapturingProvider::new("Hallo, Welt.");
        let templates = templates();
        let mut glossary = Glossary::empty();
        glossary.entries_mut().push(GlossaryEntry {
            source: "Vorgang".into(),
            target: "case".into(),
            languages: vec!["de->en".into()],
            note: None,
        });
        let t = Translator::new(&cfg, &provider, &templates, &glossary);
        // Source has no glossary terms; pair is en->de which doesn't
        // match Vorgang's de->en scope anyway.
        let _ = t
            .execute(
                &Action::Translate {
                    code: "de".into(),
                    label: None,
                },
                "There is nothing relevant in this text.",
            )
            .await
            .unwrap();
        let (system, _) = provider.captured();
        assert!(
            !system.contains("GLOSSARY"),
            "expected no glossary block; got: {system}"
        );
    }
}
