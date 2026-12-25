//! Glossary loading and term-matching per spec §5.4.
//!
//! The glossary is a TOML file with `[[entry]]` records, each pinning a
//! `source` term to a fixed `target` translation, optionally scoped to
//! specific language pairs (`"de->en"`) or all pairs (`"*"`).
//!
//! This module is pure — no egui, no tokio, no I/O beyond the loader.
//! The translator and the prompt window both consume `Glossary` via
//! `matching_entries(...)` (Task 4).

use std::path::Path;
use std::sync::{RwLockReadGuard, RwLockWriteGuard};

use serde::{Deserialize, Serialize};

use crate::error::TranslateError;

/// Resolve the configured glossary path beneath `config_dir`.
pub fn resolve_path(
    config_dir: &Path,
    configured_path: &str,
) -> Result<std::path::PathBuf, TranslateError> {
    crate::config::resolve_confined_path(config_dir, configured_path)
}

/// A single glossary entry per spec §5.4.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct GlossaryEntry {
    /// The term to look for in source text. Matched per the configured
    /// strategy (auto / word_boundary / substring) and case-sensitivity.
    pub source: String,
    /// The mandated translation. Injected into the system prompt verbatim.
    pub target: String,
    /// Pair-key list; `"*"` matches any pair. Format: `"<src>-><tgt>"`
    /// where each side is a 2-letter ISO 639-1 code. Empty list is
    /// treated as `["*"]` per the loader normalization.
    #[serde(default)]
    pub languages: Vec<String>,
    /// Optional free-form note shown after the target in the formatted
    /// glossary block. Spec §5.4 example: `"Always preserve as-is"`.
    ///
    /// `skip_serializing_if` keeps `to_toml` from emitting a key for a
    /// note the user never wrote — TOML has no null, so the alternative
    /// is a serializer error or a stray empty string.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Loaded glossary.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Glossary {
    #[serde(default, rename = "entry")]
    entries: Vec<GlossaryEntry>,
}

impl Glossary {
    /// An empty glossary. Used in tests, on malformed input, and when
    /// `[glossary] enabled = false`.
    pub fn empty() -> Self {
        Self { entries: vec![] }
    }

    /// Read a glossary TOML file at `path`. Missing file → empty glossary
    /// (Ok). Malformed TOML → `Err(TranslateError::Glossary(...))`. The
    /// caller is expected to log warn and substitute `Glossary::empty()`
    /// per spec §8 ("Glossary file malformed → app continues without
    /// glossary").
    pub fn load(path: &Path) -> Result<Self, TranslateError> {
        if !path.exists() {
            return Ok(Self::empty());
        }
        let contents = std::fs::read_to_string(path)
            .map_err(|e| TranslateError::Glossary(format!("reading {}: {e}", path.display())))?;
        Self::load_str(&contents).map_err(|err| match err {
            TranslateError::Glossary(msg) => match msg.strip_prefix("parsing glossary: ") {
                Some(detail) => {
                    TranslateError::Glossary(format!("parsing {}: {detail}", path.display()))
                }
                None => TranslateError::Glossary(format!("{}: {msg}", path.display())),
            },
            other => other,
        })
    }

    /// Load a glossary from TOML contents.
    ///
    /// Empty `languages` lists are normalized to `["*"]`; malformed TOML
    /// and invalid entries are returned as `TranslateError::Glossary`.
    pub fn load_str(contents: &str) -> Result<Self, TranslateError> {
        let mut g: Self = toml::from_str(contents)
            .map_err(|e| TranslateError::Glossary(format!("parsing glossary: {e}")))?;
        g.normalize_and_validate()?;
        Ok(g)
    }

    /// Build a glossary from in-memory entries, applying exactly the
    /// normalization and validation `load_str` applies. The in-app
    /// editor uses this to reject bad edits *before* anything reaches
    /// disk, so a rejected save leaves the file untouched.
    pub fn from_entries(entries: Vec<GlossaryEntry>) -> Result<Self, TranslateError> {
        let mut g = Self { entries };
        g.normalize_and_validate()?;
        Ok(g)
    }

    /// Serialize back to the `[[entry]]` TOML the loader reads.
    ///
    /// This is a structured rewrite: comments and hand formatting in an
    /// existing file are NOT preserved. The editor warns before the
    /// first such save (see `contains_comments`).
    pub fn to_toml(&self) -> Result<String, TranslateError> {
        toml::to_string_pretty(self)
            .map_err(|e| TranslateError::Glossary(format!("serializing glossary: {e}")))
    }

    /// Direct access to the loaded entries. Used in tests; production
    /// callers go through `matching_entries` (Task 4).
    pub fn entries(&self) -> &[GlossaryEntry] {
        &self.entries
    }

    /// Total number of entries — useful for the chip-strip "+N more"
    /// counter and for tests.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no entries have been loaded — used by the chip-strip
    /// preview to short-circuit and by tests.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn normalize_and_validate(&mut self) -> Result<(), TranslateError> {
        for (index, entry) in self.entries.iter_mut().enumerate() {
            if entry.source.trim().is_empty() {
                return Err(TranslateError::Glossary(format!(
                    "entry {index} source must not be empty"
                )));
            }
            if entry.target.trim().is_empty() {
                return Err(TranslateError::Glossary(format!(
                    "entry {index} target must not be empty"
                )));
            }
            if entry.languages.is_empty() {
                entry.languages.push("*".into());
            }
            if entry
                .languages
                .iter()
                .any(|language| !valid_language_scope(language))
            {
                return Err(TranslateError::Glossary(format!(
                    "entry {index} languages must contain only '*' or '<src>-><target>' ISO-639-1 pairs"
                )));
            }
        }
        Ok(())
    }
}

/// Whether `toml_src` carries `#` comments that a structured rewrite
/// (`Glossary::to_toml`) would drop. Quote-aware, so a `#` inside a
/// value — `target = "C# language"` — is not a false positive.
///
/// Deliberately biased toward false positives: quote state resets at
/// each line and `"""` / `'''` don't open a string, so a `#` inside a
/// multi-line string reports as a comment.
/// Over-warning costs the user one dismissible banner; under-warning
/// costs them their comments.
pub fn contains_comments(toml_src: &str) -> bool {
    for line in toml_src.lines() {
        let mut in_basic = false; // "…"
        let mut in_literal = false; // '…'
        let mut escaped = false;
        for ch in line.replace("\"\"\"", "").replace("'''", "").chars() {
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' if in_basic => escaped = true,
                '"' if !in_literal => in_basic = !in_basic,
                '\'' if !in_basic => in_literal = !in_literal,
                '#' if !in_basic && !in_literal => return true,
                _ => {}
            }
        }
    }
    false
}

fn valid_language_scope(language: &str) -> bool {
    if language == "*" {
        return true;
    }
    let Some((source, target)) = language.split_once("->") else {
        return false;
    };
    !target.contains("->") && is_iso2_code(source) && is_iso2_code(target)
}

pub(crate) fn is_iso2_code(code: &str) -> bool {
    code.len() == 2 && code.chars().all(|c| c.is_ascii_lowercase())
}

/// Configured matching strategy. Spec §5.4 + §6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchingStrategy {
    /// Per-translation: substring for CJK/Thai/Lao/etc., word_boundary otherwise.
    Auto,
    /// Always wrap term in `\b…\b` regex.
    WordBoundary,
    /// Plain (case-insensitive when `case_sensitive=false`) contains check.
    Substring,
}

impl MatchingStrategy {
    pub fn parse(s: &str) -> Option<Self> {
        if s.eq_ignore_ascii_case("auto") {
            Some(Self::Auto)
        } else if s.eq_ignore_ascii_case("word_boundary") {
            Some(Self::WordBoundary)
        } else if s.eq_ignore_ascii_case("substring") {
            Some(Self::Substring)
        } else {
            None
        }
    }
}

/// Whatlang confidence threshold below which detection is treated as
/// `unknown`. Conservative middle of whatlang's typical 0..1 range.
/// Spec §13 left this open; we lock it down here.
const LANG_CONFIDENCE_THRESHOLD: f64 = 0.5;

/// Detect the source language of `text`, returning a 3-letter ISO 639-3
/// code (whatlang's `Lang::code()`). Returns `None` for empty input,
/// for input below the confidence threshold, or when whatlang declines
/// to classify (very short input, mixed scripts, etc.).
pub fn detect_source_lang(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let detector = whatlang::Detector::new();
    let info = detector.detect(trimmed)?;
    if info.confidence() < LANG_CONFIDENCE_THRESHOLD {
        return None;
    }
    Some(info.lang().code().to_string())
}

/// Whether the detected language of `text` is beyond doubt. A table of single
/// words often looks like another language, but hardly ever for sure.
pub fn source_lang_is_certain(text: &str) -> bool {
    whatlang::detect(text).is_some_and(|info| info.is_reliable())
}

/// The one of `codes` (ISO 639-3) that `text` is most likely written in, and
/// how much more likely than the next one, from 0 to 1.
pub fn likeliest_source_lang(text: &str, codes: &[&str]) -> Option<(&'static str, f64)> {
    let among = codes
        .iter()
        .filter_map(|code| whatlang::Lang::from_code(*code));
    let info = whatlang::Detector::with_allowlist(among.collect()).detect(text.trim())?;
    Some((info.lang().code(), info.confidence()))
}

const SCANDINAVIAN: [(&str, whatlang::Lang); 3] = [
    ("da", whatlang::Lang::Dan),
    ("no", whatlang::Lang::Nob),
    ("sv", whatlang::Lang::Swe),
];

/// Danish, Norwegian and Swedish are so alike that a sentence or two is
/// often recognized as none of them. The codes of those it can be: the
/// ones recognized once the other two are left out. Empty if the language
/// is clear or something else.
fn possible_scandinavian(text: &str) -> Vec<&'static str> {
    let is_one = |lang| SCANDINAVIAN.iter().any(|(_, one)| *one == lang);
    let first = whatlang::detect(text);
    if !first
        .is_some_and(|info| is_one(info.lang()) && info.confidence() < LANG_CONFIDENCE_THRESHOLD)
    {
        return Vec::new();
    }
    let alone = |lang| {
        let others = SCANDINAVIAN.iter().map(|(_, other)| *other);
        let others = others.filter(|other| *other != lang).collect();
        let info = whatlang::Detector::with_denylist(others).detect(text);
        info.is_some_and(|info| {
            info.lang() == lang && info.confidence() >= LANG_CONFIDENCE_THRESHOLD
        })
    };
    let possible = SCANDINAVIAN.iter().filter(|(_, lang)| alone(*lang));
    possible.map(|(code, _)| *code).collect()
}

/// English name of a detected language ("German"), for the
/// `{{ source_language }}` template variable.
pub fn language_name(iso3: &str) -> Option<&'static str> {
    whatlang::Lang::from_code(iso3).map(|lang| lang.eng_name())
}

/// The same by its two letters, for the windows.
pub fn language_name_iso2(iso2: &str) -> Option<&'static str> {
    match iso2 {
        // Not "Mandarin" and "Bokmal", which whatlang says.
        "zh" => return Some("Chinese"),
        "no" => return Some("Norwegian"),
        _ => {}
    }
    let mut known = whatlang::Lang::all().iter();
    let lang = known.find(|lang| iso3_to_iso2(lang.code()) == Some(iso2))?;
    Some(lang.eng_name())
}

/// Map a whatlang ISO 639-3 code to ISO 639-1 (2-letter) for pair-key
/// formation. Unknown languages return `None` — callers treat that as
/// "use `*` scope only" at translation time.
pub fn iso3_to_iso2(iso3: &str) -> Option<&'static str> {
    // Covers languages whatlang detects that can plausibly appear in
    // clipboard text. Add more here on demand; an unknown code just means
    // pair-specific glossary entries don't fire (still falls back to `*`).
    match iso3 {
        "eng" => Some("en"),
        "deu" => Some("de"),
        "tur" => Some("tr"),
        "fra" => Some("fr"),
        "spa" => Some("es"),
        "ita" => Some("it"),
        "por" => Some("pt"),
        "nld" => Some("nl"),
        "rus" => Some("ru"),
        "ukr" => Some("uk"),
        "pol" => Some("pl"),
        "swe" => Some("sv"),
        "dan" => Some("da"),
        // whatlang reports Norwegian as Bokmål and Chinese as Mandarin.
        "nor" | "nob" => Some("no"),
        "fin" => Some("fi"),
        "ces" => Some("cs"),
        "ell" => Some("el"),
        "heb" => Some("he"),
        "ara" => Some("ar"),
        "hin" => Some("hi"),
        "ben" => Some("bn"),
        "jpn" => Some("ja"),
        "kor" => Some("ko"),
        "zho" | "cmn" => Some("zh"),
        "tha" => Some("th"),
        "vie" => Some("vi"),
        "ind" => Some("id"),
        _ => None,
    }
}

/// Resolve `MatchingStrategy::Auto` against the detected source language,
/// returning a concrete `WordBoundary` or `Substring`. For non-`Auto`
/// strategies, the caller short-circuits and never consults this function.
///
/// `lang_iso3` may be the literal string `"unknown"` or any unrecognized
/// 3-letter code; both fall through to `WordBoundary` (the safer choice
/// per spec §5.4).
pub fn default_strategy(lang_iso3: &str) -> MatchingStrategy {
    match lang_iso3 {
        "zho" | "cmn" | "jpn" | "tha" | "lao" | "mya" | "khm" => MatchingStrategy::Substring,
        _ => MatchingStrategy::WordBoundary,
    }
}

/// Test whether a single glossary term matches `source_text` under the
/// given strategy and case sensitivity. Word-boundary checks that the
/// surrounding characters aren't ASCII alphanumerics or `_`; this is
/// Unicode-naive but matches the spec's whitespace-language assumption.
/// `Substring` deliberately ignores boundaries, even on whitespace
/// languages — opt-in via `[glossary] matching = "substring"`.
pub fn term_matches(
    source_text: &str,
    term: &str,
    case_sensitive: bool,
    strategy: MatchingStrategy,
) -> bool {
    TermMatcher::new(source_text, case_sensitive, strategy).matches(term)
}

struct TermMatcher<'a> {
    source_text: &'a str,
    source_lower: Option<String>,
    case_sensitive: bool,
    strategy: MatchingStrategy,
    /// In text without spaces between its words, a term in Latin letters
    /// still has to be a word: "IT" isn't in "commit".
    whole_latin_words: bool,
}

impl<'a> TermMatcher<'a> {
    fn new(source_text: &'a str, case_sensitive: bool, strategy: MatchingStrategy) -> Self {
        Self {
            source_text,
            source_lower: (!case_sensitive).then(|| source_text.to_lowercase()),
            case_sensitive,
            strategy,
            whole_latin_words: false,
        }
    }

    /// The one the user configured. `auto` prefers the caller's language
    /// (already detected for the pair) and detects it only if absent.
    fn configured(
        source_text: &'a str,
        source_lang_iso2: Option<&str>,
        cfg: &crate::config::GlossaryConfig,
    ) -> Self {
        let strategy = MatchingStrategy::parse(&cfg.matching).unwrap_or(MatchingStrategy::Auto);
        let auto = strategy == MatchingStrategy::Auto;
        let resolved = if auto {
            default_strategy(&resolve_iso3(source_text, source_lang_iso2))
        } else {
            strategy
        };
        Self {
            whole_latin_words: auto,
            ..Self::new(source_text, cfg.case_sensitive, resolved)
        }
    }

    fn matches(&self, term: &str) -> bool {
        if term.is_empty() {
            return false;
        }
        if self.source_text.is_empty() {
            return false;
        }
        let resolved = match self.strategy {
            MatchingStrategy::Auto => unreachable!(
                "term_matches is called only with a resolved strategy; \
                 callers must convert Auto via default_strategy first"
            ),
            s => s,
        };
        let haystack = self.source_lower.as_deref().unwrap_or(self.source_text);
        let lower = (!self.case_sensitive).then(|| term.to_lowercase());
        let needle = lower.as_deref().unwrap_or(term);
        if self.whole_latin_words && resolved == MatchingStrategy::Substring {
            return contains_latin_word(haystack, needle);
        }
        term_matches_normalized(haystack, needle, resolved)
    }
}

fn term_matches_normalized(haystack: &str, needle: &str, resolved: MatchingStrategy) -> bool {
    match resolved {
        MatchingStrategy::WordBoundary => {
            // Plain `contains` for the substring half of the check.
            // Then verify the surrounding characters aren't ASCII letters
            // / digits / underscores. Since whatlang's word-boundary
            // languages are whitespace-separated, this naive boundary test
            // is sufficient and avoids the `regex` crate entirely.
            let mut start = 0;
            while let Some(pos) = haystack[start..].find(needle) {
                let abs = start + pos;
                let end = abs + needle.len();
                let pre = haystack[..abs].chars().last();
                let post = haystack[end..].chars().next();
                let pre_ok = pre.is_none_or(|c| !is_word_char(c));
                let post_ok = post.is_none_or(|c| !is_word_char(c));
                if pre_ok && post_ok {
                    return true;
                }
                start = abs + needle.chars().next().map_or(1, |c| c.len_utf8());
            }
            false
        }
        MatchingStrategy::Substring => haystack.contains(needle),
        MatchingStrategy::Auto => unreachable!(),
    }
}

/// Whether `needle` is in `haystack` without another Latin letter or a
/// digit before or after its own.
fn contains_latin_word(haystack: &str, needle: &str) -> bool {
    let latin = |c: char| c.is_ascii_alphanumeric();
    haystack.match_indices(needle).any(|(at, _)| {
        let (before, after) = (&haystack[..at], &haystack[at + needle.len()..]);
        !(needle.starts_with(latin) && before.ends_with(latin))
            && !(needle.ends_with(latin) && after.starts_with(latin))
    })
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Test whether an entry's `languages` list matches the current pair key
/// (e.g. `"de->en"`). `*` in the entry list matches any pair.
pub fn pair_matches(entry_pairs: &[String], current_pair: &str) -> bool {
    entry_pairs.iter().any(|p| p == "*" || p == current_pair)
}

/// Render the spec §5.4 glossary block from matched entries. Empty input
/// → empty string (no header, no trailing whitespace; matches the
/// "renders cleanly" invariant in the spec).
pub fn format_block(entries: &[&GlossaryEntry]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(entries.len() * 64);
    out.push_str("GLOSSARY — these terms MUST be translated exactly as specified:");
    for e in entries {
        out.push('\n');
        out.push_str("- \"");
        out.push_str(&e.source);
        out.push_str("\" → \"");
        out.push_str(&e.target);
        out.push('"');
        if let Some(note) = &e.note {
            if !note.is_empty() {
                out.push_str(" (");
                out.push_str(note);
                out.push(')');
            }
        }
    }
    out
}

impl Glossary {
    /// Mutable access to entries (test-only and for in-place SIGHUP swaps).
    /// Production callers should not modify entries directly — load a new
    /// `Glossary` and replace the existing one wholesale.
    #[cfg(any(test, feature = "internal-test-helpers"))]
    pub fn entries_mut(&mut self) -> &mut Vec<GlossaryEntry> {
        &mut self.entries
    }

    /// Return the entries that should inject into `{{ glossary_block }}`
    /// for a translation of `source_text` from `source_lang_iso2` to
    /// `target_lang_iso2`. Both lang codes are 2-letter ISO 639-1; pass
    /// `None` for `source_lang_iso2` when detection failed (treated as
    /// `unknown` — only `*`-scoped entries apply, and those for Danish,
    /// Norwegian and Swedish if the text is one of these).
    ///
    /// When `cfg.enabled = false`, returns empty.
    pub fn matching_entries(
        &self,
        source_text: &str,
        source_lang_iso2: Option<&str>,
        target_lang_iso2: Option<&str>,
        cfg: &crate::config::GlossaryConfig,
    ) -> Vec<&GlossaryEntry> {
        if !cfg.enabled {
            return vec![];
        }
        let target = target_lang_iso2.unwrap_or("unknown");
        let mut pair_keys = vec![format!(
            "{}->{target}",
            source_lang_iso2.unwrap_or("unknown")
        )];
        let scandinavian =
            |pair: &String| SCANDINAVIAN.iter().any(|(code, _)| pair.starts_with(code));
        if source_lang_iso2.is_none()
            && self
                .entries
                .iter()
                .any(|e| e.languages.iter().any(scandinavian))
        {
            let codes = possible_scandinavian(source_text).into_iter();
            pair_keys.extend(codes.map(|code| format!("{code}->{target}")));
        }
        let matcher = TermMatcher::configured(source_text, source_lang_iso2, cfg);
        self.entries
            .iter()
            .filter(|e| {
                pair_keys
                    .iter()
                    .any(|pair| pair_matches(&e.languages, pair))
            })
            .filter(|e| matcher.matches(&e.source))
            .collect()
    }

    /// Pair-scope-agnostic preview for the prompt window's chip strip.
    /// Surfaces every entry whose source term matches the clipboard,
    /// regardless of pair, so the user sees what *might* inject before
    /// they pick a target slot. The actual translator path applies pair
    /// scoping in `matching_entries`.
    pub fn preview_entries(
        &self,
        source_text: &str,
        source_lang_iso2: Option<&str>,
        cfg: &crate::config::GlossaryConfig,
    ) -> Vec<&GlossaryEntry> {
        if !cfg.enabled {
            return vec![];
        }
        let matcher = TermMatcher::configured(source_text, source_lang_iso2, cfg);
        self.entries
            .iter()
            .filter(|e| matcher.matches(&e.source))
            .collect()
    }

    /// Acquire a shared (read) lock on the glossary `RwLock`. If the
    /// lock is poisoned, log an error and recover via `into_inner` —
    /// the inner `Glossary` is still usable, though possibly stale.
    pub fn read_shared(inner: &std::sync::RwLock<Glossary>) -> RwLockReadGuard<'_, Glossary> {
        match inner.read() {
            Ok(guard) => guard,
            Err(poisoned) => {
                tracing::error!("glossary RwLock poisoned; recovering with possibly-stale data");
                poisoned.into_inner()
            }
        }
    }

    /// Acquire an exclusive (write) lock on the glossary `RwLock`.
    /// Poison recovery mirrors `read_shared`.
    pub fn write_shared(inner: &std::sync::RwLock<Glossary>) -> RwLockWriteGuard<'_, Glossary> {
        match inner.write() {
            Ok(guard) => guard,
            Err(poisoned) => {
                tracing::error!(
                    "glossary RwLock poisoned on write; recovering with possibly-stale data"
                );
                poisoned.into_inner()
            }
        }
    }
}

/// Resolve a 3-letter ISO 639-3 language code for the auto-strategy
/// decision. Prefers the caller-supplied iso2 (cheap reverse-map); falls
/// back to whatlang detection on text. Returns `"unknown"` when both fail
/// — `default_strategy` treats that as `WordBoundary`.
pub(crate) fn resolve_iso3(source_text: &str, source_lang_iso2: Option<&str>) -> String {
    if let Some(iso3) = source_lang_iso2.and_then(iso2_to_iso3) {
        return iso3.to_string();
    }
    detect_source_lang(source_text).unwrap_or_else(|| "unknown".to_string())
}

/// Reverse of `iso3_to_iso2` for the small set of CJK/Thai languages that
/// drive the substring auto-strategy decision. Most callers don't need a
/// full inverse — just enough to pick the right strategy.
fn iso2_to_iso3(iso2: &str) -> Option<&'static str> {
    match iso2 {
        "ja" => Some("jpn"),
        "zh" => Some("zho"),
        "th" => Some("tha"),
        "lo" => Some("lao"),
        "my" => Some("mya"),
        "km" => Some("khm"),
        // For all other pair-key languages, returning None means we'll
        // fall back to running detect_source_lang again — fine, since
        // those map to word_boundary anyway.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::NamedTempFile;

    use super::*;

    #[test]
    fn comment_detection_finds_full_line_and_trailing_comments() {
        assert!(contains_comments("# product names\n"));
        assert!(contains_comments("source = \"a\" # keep as-is\n"));
        assert!(contains_comments("  #indented\n"));
    }

    #[test]
    fn comment_detection_ignores_hashes_inside_values() {
        assert!(!contains_comments("source = \"C# language\"\n"));
        assert!(!contains_comments("target = 'issue #42'\n"));
        assert!(!contains_comments(
            "[[entry]]\nsource = \"a\"\ntarget = \"b\"\n"
        ));
        assert!(!contains_comments(""));
    }

    #[test]
    fn comment_detection_handles_escaped_quotes() {
        // The escaped quote must not be read as closing the string, or
        // the `#` after it would look like a comment.
        assert!(!contains_comments(r#"source = "say \"hi\" #1""#));
    }

    #[test]
    fn comment_detection_sees_a_comment_after_a_multi_line_string() {
        assert!(contains_comments("a = \"\"\"\none\ntwo\"\"\" # note\n"));
        assert!(contains_comments("a = '''\none\ntwo''' # note\n"));
        assert!(!contains_comments("a = \"\"\"one \"two\" three\"\"\"\n"));
    }

    #[test]
    fn empty_glossary_constructs_cleanly() {
        let g = Glossary::empty();
        assert!(g.is_empty());
        assert_eq!(g.len(), 0);
        assert_eq!(g.entries().len(), 0);
    }

    #[test]
    fn glossary_path_rejects_parent_escape() {
        let config_dir = tempfile::tempdir().unwrap();
        let err = resolve_path(config_dir.path(), "../glossary.toml").unwrap_err();
        assert!(err.to_string().contains("outside"), "error: {err}");
    }

    #[test]
    fn glossary_path_rejects_absolute_path() {
        let config_dir = tempfile::tempdir().unwrap();
        let outside = NamedTempFile::new().unwrap();
        let err = resolve_path(config_dir.path(), &outside.path().to_string_lossy()).unwrap_err();
        assert!(err.to_string().contains("relative"), "error: {err}");
    }

    #[test]
    fn glossary_path_rejects_symlink_escape() {
        let config_dir = tempfile::tempdir().unwrap();
        let outside = NamedTempFile::new().unwrap();
        crate::platform::create_file_symlink_for_test(
            outside.path(),
            &config_dir.path().join("escape.toml"),
        )
        .unwrap();

        let err = resolve_path(config_dir.path(), "escape.toml").unwrap_err();
        assert!(err.to_string().contains("outside"), "error: {err}");
    }

    #[test]
    fn glossary_path_accepts_nested_and_missing_paths() {
        let config_dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(config_dir.path().join("glossaries")).unwrap();
        let canonical_root = std::fs::canonicalize(config_dir.path()).unwrap();
        let nested = resolve_path(config_dir.path(), "glossaries/terms.toml").unwrap();
        assert_eq!(nested, canonical_root.join("glossaries/terms.toml"));

        let missing = resolve_path(config_dir.path(), "missing.toml").unwrap();
        assert_eq!(missing, canonical_root.join("missing.toml"));
    }

    #[test]
    fn missing_file_returns_empty() {
        let g = Glossary::load(Path::new("/tmp/clipt9n-nonexistent-glossary-12345.toml")).unwrap();
        assert!(g.is_empty());
    }

    #[test]
    fn loads_canonical_spec_example() {
        // Verbatim from spec §5.4.
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[[entry]]
source = "Smart Table"
target = "Smart Table"
languages = ["*"]

[[entry]]
source = "Vorgang"
target = "case"
languages = ["de->en"]

[[entry]]
source = "case"
target = "Vorgang"
languages = ["en->de"]

[[entry]]
source = "GIP"
target = "GIP"
languages = ["*"]
note = "Always preserve as-is"
"#
        )
        .unwrap();
        let g = Glossary::load(f.path()).unwrap();
        assert_eq!(g.len(), 4);
        let e0 = &g.entries()[0];
        assert_eq!(e0.source, "Smart Table");
        assert_eq!(e0.target, "Smart Table");
        assert_eq!(e0.languages, vec!["*"]);
        assert!(e0.note.is_none());

        let e3 = &g.entries()[3];
        assert_eq!(e3.source, "GIP");
        assert_eq!(e3.note.as_deref(), Some("Always preserve as-is"));
    }

    #[test]
    fn malformed_toml_returns_glossary_error() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "this is not [[[ valid").unwrap();
        let err = Glossary::load(f.path()).unwrap_err();
        match err {
            TranslateError::Glossary(msg) => assert!(msg.contains("parsing")),
            other => panic!("expected Glossary error, got {other:?}"),
        }
    }

    #[test]
    fn empty_source_is_glossary_error() {
        let err = Glossary::load_str(
            r#"
[[entry]]
source = "  "
target = "Foo"
languages = ["*"]
"#,
        )
        .unwrap_err();
        assert_glossary_error_contains(err, "source");
    }

    #[test]
    fn invalid_language_pair_is_glossary_error() {
        let err = Glossary::load_str(
            r#"
[[entry]]
source = "Foo"
target = "Bar"
languages = ["english-to-german"]
"#,
        )
        .unwrap_err();
        assert_glossary_error_contains(err, "languages");
    }

    #[test]
    fn load_str_normalizes_empty_languages_to_wildcard() {
        let g = Glossary::load_str(
            r#"
[[entry]]
source = "FooBar"
target = "FooBar"
"#,
        )
        .unwrap();
        assert_eq!(g.entries()[0].languages, vec!["*"]);
    }

    #[test]
    fn missing_required_fields_returns_error() {
        // `source` is required; `target` is required.
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[[entry]]
source = "no-target-here"
"#
        )
        .unwrap();
        let err = Glossary::load(f.path()).unwrap_err();
        assert!(matches!(err, TranslateError::Glossary(_)));
    }

    fn assert_glossary_error_contains(err: TranslateError, expected: &str) {
        match err {
            TranslateError::Glossary(msg) => assert!(
                msg.contains(expected),
                "expected glossary error to contain {expected:?}, got {msg:?}"
            ),
            other => panic!("expected Glossary error, got {other:?}"),
        }
    }

    #[test]
    fn detect_source_lang_recognizes_german() {
        // Long enough sample that whatlang's confidence exceeds 0.5.
        let g = "Das ist ein deutscher Satz mit ganz normalen deutschen Wörtern.";
        let detected = detect_source_lang(g);
        assert_eq!(detected.as_deref(), Some("deu"));
    }

    #[test]
    fn single_words_of_a_table_are_no_certain_language() {
        let table = "Feature Offline maps Traffic Storage Devices Support Price per month \
                     Basic No GB Email Plus Yes Live GB Phone email";
        assert_eq!(detect_source_lang(table).as_deref(), Some("fra"));
        assert!(!source_lang_is_certain(table));
        assert!(source_lang_is_certain(
            "Le bureau du port ouvre à sept heures, mais l'équipage arrive bien avant."
        ));
        assert!(!source_lang_is_certain(""));
    }

    #[test]
    fn detect_source_lang_recognizes_english() {
        let s = "This is a regular English sentence with some normal English words.";
        let detected = detect_source_lang(s);
        assert_eq!(detected.as_deref(), Some("eng"));
    }

    #[test]
    fn detect_source_lang_returns_none_for_too_short_input() {
        // whatlang's confidence on 1-2 chars is well below threshold.
        let detected = detect_source_lang("ok");
        assert!(detected.is_none(), "got {:?}", detected);
    }

    #[test]
    fn detect_source_lang_returns_none_for_empty() {
        assert!(detect_source_lang("").is_none());
        assert!(detect_source_lang("   \n\t  ").is_none());
    }

    #[test]
    fn iso3_to_iso2_known_languages() {
        assert_eq!(iso3_to_iso2("eng"), Some("en"));
        assert_eq!(iso3_to_iso2("deu"), Some("de"));
        assert_eq!(iso3_to_iso2("tur"), Some("tr"));
        assert_eq!(iso3_to_iso2("fra"), Some("fr"));
        assert_eq!(iso3_to_iso2("spa"), Some("es"));
        assert_eq!(iso3_to_iso2("ita"), Some("it"));
        assert_eq!(iso3_to_iso2("jpn"), Some("ja"));
        assert_eq!(iso3_to_iso2("zho"), Some("zh"));
        // Unknown is unmapped — caller treats this as `unknown` for pair-key.
        assert!(iso3_to_iso2("xxx").is_none());

        for (code, name) in [
            ("de", Some("German")),
            ("en", Some("English")),
            ("zh", Some("Chinese")),
            ("no", Some("Norwegian")),
            ("xx", None),
        ] {
            assert_eq!(language_name_iso2(code), name, "{code}");
        }
    }

    #[test]
    fn default_strategy_for_lang_uses_substring_for_no_whitespace_scripts() {
        // Spec §5.4: substring for zho/jpn/tha/lao/mya/khm.
        assert_eq!(default_strategy("zho"), MatchingStrategy::Substring);
        assert_eq!(default_strategy("jpn"), MatchingStrategy::Substring);
        assert_eq!(default_strategy("tha"), MatchingStrategy::Substring);
        assert_eq!(default_strategy("lao"), MatchingStrategy::Substring);
        assert_eq!(default_strategy("mya"), MatchingStrategy::Substring);
        assert_eq!(default_strategy("khm"), MatchingStrategy::Substring);
    }

    /// What whatlang really says about these texts, not what the codes
    /// ought to be.
    #[test]
    fn chinese_and_norwegian_text_matches_its_pair_scopes() {
        let entry = |source: &str, target: &str, pair: &str| GlossaryEntry {
            source: source.into(),
            target: target.into(),
            languages: vec![pair.into()],
            note: None,
        };
        let glossary = Glossary {
            entries: vec![
                entry("合同", "contract", "zh->en"),
                entry("avtale", "agreement", "no->en"),
            ],
        };
        for (text, code, term) in [
            ("请在星期五之前把签好的合同寄给我们。", "zh", "合同"),
            (
                "Vi har ikke mottatt en signert avtale ennå, og må vente med å sende varene.",
                "no",
                "avtale",
            ),
        ] {
            let detected = detect_source_lang(text).unwrap();
            assert_eq!(iso3_to_iso2(&detected), Some(code), "{detected}");
            for source in [Some(code), None] {
                let cfg = crate::config::GlossaryConfig::default();
                let found = glossary.matching_entries(text, source, Some("en"), &cfg);
                // Without a language only `*` entries apply.
                assert_eq!(found.len(), usize::from(source.is_some()), "{term}");
                let shown = glossary.preview_entries(text, source, &cfg);
                assert_eq!(shown.len(), 1, "{term}");
                assert_eq!(shown[0].source, term);
            }
        }
        assert_eq!(default_strategy("cmn"), MatchingStrategy::Substring);
    }

    #[test]
    fn a_text_that_is_norwegian_or_danish_matches_the_scopes_of_both() {
        for (text, expected) in [
            (
                "Vi har en avtale om dette, og jeg sender den i morgen.",
                vec!["da", "no"],
            ),
            ("Tak for i går, det var hyggeligt!", vec!["da", "no", "sv"]),
            // Clear, or something else.
            ("Tack för igår, det var trevligt!", vec![]),
            ("The agreement is ready, I'll send it tomorrow.", vec![]),
            ("Der Vertrag ist fertig, ich schicke ihn morgen.", vec![]),
            ("De overeenkomst is klaar, ik stuur hem morgen.", vec![]),
            ("API response time", vec![]),
            ("ok", vec![]),
            ("", vec![]),
        ] {
            assert_eq!(possible_scandinavian(text), expected, "{text}");
        }
        let entry = |pair: &str| GlossaryEntry {
            source: "avtale".into(),
            target: "agreement".into(),
            languages: vec![pair.into()],
            note: None,
        };
        let text = "Vi har en avtale om dette, og jeg sender den i morgen.";
        let cfg = crate::config::GlossaryConfig::default();
        for (pair, found) in [("no->en", 1), ("sv->en", 0), ("no->de", 0), ("nl->en", 0)] {
            let entries = vec![entry(pair)];
            let glossary = Glossary { entries };
            let matching = glossary.matching_entries(text, None, Some("en"), &cfg);
            assert_eq!(matching.len(), found, "{pair}");
        }
    }

    #[test]
    fn a_latin_term_in_chinese_text_is_a_whole_word() {
        let entry = GlossaryEntry {
            source: "IT".into(),
            target: "computing".into(),
            languages: vec!["*".into()],
            note: None,
        };
        let glossary = Glossary {
            entries: vec![entry],
        };
        let mut cfg = crate::config::GlossaryConfig::default();
        let found = |text: &str, cfg: &_| {
            let matching = glossary.matching_entries(text, Some("zh"), Some("en"), cfg);
            assert_eq!(matching, glossary.preview_entries(text, Some("zh"), cfg));
            matching.len()
        };
        assert_eq!(found("我们的IT部门很小。", &cfg), 1);
        assert_eq!(found("请先commit再推送。", &cfg), 0);
        // Whoever asks for parts of words gets them.
        cfg.matching = "substring".into();
        assert_eq!(found("请先commit再推送。", &cfg), 1);
    }

    #[test]
    fn default_strategy_for_lang_uses_word_boundary_otherwise() {
        // Spec §5.4: word_boundary for whitespace-using languages.
        assert_eq!(default_strategy("eng"), MatchingStrategy::WordBoundary);
        assert_eq!(default_strategy("deu"), MatchingStrategy::WordBoundary);
        assert_eq!(default_strategy("tur"), MatchingStrategy::WordBoundary);
        assert_eq!(default_strategy("fra"), MatchingStrategy::WordBoundary);
        assert_eq!(default_strategy("spa"), MatchingStrategy::WordBoundary);
        // Unknown defaults to word_boundary (the safer choice for the
        // target-language set per spec §5.4).
        assert_eq!(default_strategy("xxx"), MatchingStrategy::WordBoundary);
    }

    #[test]
    fn matching_strategy_parse_round_trips() {
        assert_eq!(
            MatchingStrategy::parse("auto"),
            Some(MatchingStrategy::Auto)
        );
        assert_eq!(
            MatchingStrategy::parse("word_boundary"),
            Some(MatchingStrategy::WordBoundary)
        );
        assert_eq!(
            MatchingStrategy::parse("substring"),
            Some(MatchingStrategy::Substring)
        );
        assert_eq!(
            MatchingStrategy::parse("AUTO"),
            Some(MatchingStrategy::Auto)
        );
        assert!(MatchingStrategy::parse("garbage").is_none());
    }

    // ---- term_matches ----

    #[test]
    fn auto_empty_source_returns_false() {
        assert!(!term_matches(
            "",
            "Smart Table",
            false,
            MatchingStrategy::Auto,
        ));
    }

    #[test]
    fn auto_empty_term_returns_false() {
        assert!(!term_matches(
            "We have a Smart Table here",
            "",
            false,
            MatchingStrategy::Auto,
        ));
    }

    #[test]
    fn word_boundary_matches_full_word() {
        assert!(term_matches(
            "We have a Smart Table here",
            "Smart Table",
            false,
            MatchingStrategy::WordBoundary,
        ));
    }

    #[test]
    fn word_boundary_does_not_match_inside_word() {
        // "case" inside "casein" — classic spec example.
        assert!(!term_matches(
            "We use casein protein",
            "case",
            false,
            MatchingStrategy::WordBoundary,
        ));
    }

    #[test]
    fn substring_matches_inside_word() {
        // CJK/Thai-style: substring would catch "case" in "casein".
        assert!(term_matches(
            "We use casein protein",
            "case",
            false,
            MatchingStrategy::Substring,
        ));
    }

    #[test]
    fn case_insensitive_match_is_default() {
        assert!(term_matches(
            "we have a SMART TABLE here",
            "Smart Table",
            false,
            MatchingStrategy::WordBoundary,
        ));
    }

    #[test]
    fn case_sensitive_match_respects_flag() {
        assert!(!term_matches(
            "we have a SMART TABLE here",
            "Smart Table",
            true,
            MatchingStrategy::WordBoundary,
        ));
        assert!(term_matches(
            "We have a Smart Table here",
            "Smart Table",
            true,
            MatchingStrategy::WordBoundary,
        ));
    }

    #[test]
    fn substring_handles_punctuation_terms() {
        // Substring pathway: "C++" should match anywhere it appears.
        assert!(term_matches(
            "I write C++ code",
            "C++",
            false,
            MatchingStrategy::Substring,
        ));
    }

    #[test]
    fn word_boundary_handles_punctuation_terms() {
        // Word-boundary's char-class check treats `+` as non-word, so
        // "C++" hits when surrounded by whitespace and misses when
        // jammed against alphanumerics — proves the boundary check
        // actually fires (the historical regex-escaping concern).
        assert!(term_matches(
            "I write C++ code",
            "C++",
            false,
            MatchingStrategy::WordBoundary,
        ));
        assert!(!term_matches(
            "I write C++code",
            "C++",
            false,
            MatchingStrategy::WordBoundary,
        ));
    }

    // ---- pair_matches ----

    #[test]
    fn wildcard_pair_matches_any_pair() {
        assert!(pair_matches(&["*".into()], "de->en"));
        assert!(pair_matches(&["*".into()], "tr->de"));
        assert!(pair_matches(&["*".into()], "unknown->en"));
    }

    #[test]
    fn specific_pair_matches_only_itself() {
        assert!(pair_matches(&["de->en".into()], "de->en"));
        assert!(!pair_matches(&["de->en".into()], "en->de"));
        assert!(!pair_matches(&["de->en".into()], "tr->en"));
    }

    #[test]
    fn multiple_pairs_match_any() {
        let pairs = vec!["de->en".into(), "en->de".into()];
        assert!(pair_matches(&pairs, "de->en"));
        assert!(pair_matches(&pairs, "en->de"));
        assert!(!pair_matches(&pairs, "fr->en"));
    }

    // ---- Glossary::matching_entries ----

    fn build_glossary() -> Glossary {
        let mut g = Glossary::empty();
        g.entries_mut().push(GlossaryEntry {
            source: "Smart Table".into(),
            target: "Smart Table".into(),
            languages: vec!["*".into()],
            note: None,
        });
        g.entries_mut().push(GlossaryEntry {
            source: "Vorgang".into(),
            target: "case".into(),
            languages: vec!["de->en".into()],
            note: None,
        });
        g.entries_mut().push(GlossaryEntry {
            source: "case".into(),
            target: "Vorgang".into(),
            languages: vec!["en->de".into()],
            note: None,
        });
        g
    }

    #[test]
    fn matching_entries_filters_by_pair_scope() {
        let g = build_glossary();
        let cfg = crate::config::GlossaryConfig::default();
        // Source is German, target English — "Vorgang" scoped to de->en applies.
        let hits = g.matching_entries(
            "Wir öffnen einen neuen Vorgang.",
            Some("de"),
            Some("en"),
            &cfg,
        );
        let sources: Vec<&str> = hits.iter().map(|e| e.source.as_str()).collect();
        assert!(sources.contains(&"Vorgang"));
        assert!(
            !sources.contains(&"case"),
            "case is en->de; should not fire on de->en source"
        );
    }

    #[test]
    fn matching_entries_includes_wildcard_scoped_in_any_pair() {
        let g = build_glossary();
        let cfg = crate::config::GlossaryConfig::default();
        let hits = g.matching_entries(
            "Buy a Smart Table for the kitchen.",
            Some("en"),
            Some("de"),
            &cfg,
        );
        let sources: Vec<&str> = hits.iter().map(|e| e.source.as_str()).collect();
        assert!(sources.contains(&"Smart Table"));
    }

    #[test]
    fn matching_entries_unknown_source_lang_falls_back_to_wildcard_only() {
        let g = build_glossary();
        let cfg = crate::config::GlossaryConfig::default();
        // Source language unknown → only `*`-scoped entries apply.
        let hits = g.matching_entries(
            "Smart Table und Vorgang", // Both terms present, but lang unknown.
            None,
            Some("en"),
            &cfg,
        );
        let sources: Vec<&str> = hits.iter().map(|e| e.source.as_str()).collect();
        assert!(sources.contains(&"Smart Table"));
        assert!(
            !sources.contains(&"Vorgang"),
            "Vorgang's scope is de->en; unknown source must not match"
        );
    }

    #[test]
    fn matching_entries_skips_non_matching_terms() {
        let g = build_glossary();
        let cfg = crate::config::GlossaryConfig::default();
        let hits = g.matching_entries(
            "This text has none of the glossary terms in it.",
            Some("en"),
            Some("de"),
            &cfg,
        );
        assert!(hits.is_empty());
    }

    #[test]
    fn matching_entries_disabled_returns_empty() {
        let g = build_glossary();
        let cfg = crate::config::GlossaryConfig {
            enabled: false,
            ..Default::default()
        };
        let hits = g.matching_entries("Smart Table", Some("en"), Some("de"), &cfg);
        assert!(hits.is_empty());
    }

    #[test]
    fn matching_entries_respects_case_sensitive_config() {
        let g = build_glossary();
        let cfg = crate::config::GlossaryConfig {
            case_sensitive: true,
            matching: "word_boundary".into(),
            ..Default::default()
        };

        let mismatched =
            g.matching_entries("we have a SMART TABLE here", Some("en"), Some("de"), &cfg);
        assert!(
            mismatched.is_empty(),
            "case-sensitive glossary matching must reject uppercase source text"
        );

        let matched =
            g.matching_entries("We have a Smart Table here", Some("en"), Some("de"), &cfg);
        let sources: Vec<&str> = matched.iter().map(|e| e.source.as_str()).collect();
        assert!(sources.contains(&"Smart Table"));
    }

    #[test]
    fn auto_uses_substring_for_japanese_iso2_without_redetecting_text() {
        let mut g = Glossary::empty();
        g.entries_mut().push(GlossaryEntry {
            source: "東京".into(),
            target: "Tokyo".into(),
            languages: vec!["*".into()],
            note: None,
        });
        let cfg = crate::config::GlossaryConfig {
            matching: "auto".into(),
            ..Default::default()
        };

        let hits = g.matching_entries("abc東京def", Some("ja"), Some("en"), &cfg);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn matching_entries_uses_substring_for_cjk_source_under_auto() {
        // Construct a Japanese-source entry with substring-style matching.
        let mut g = Glossary::empty();
        g.entries_mut().push(GlossaryEntry {
            source: "東京".into(),
            target: "Tokyo".into(),
            languages: vec!["*".into()],
            note: None,
        });
        let cfg = crate::config::GlossaryConfig {
            matching: "auto".into(),
            ..Default::default()
        };
        // No whitespace around 東京 — word_boundary would miss it.
        let hits = g.matching_entries("私は東京に住んでいます。", Some("ja"), Some("en"), &cfg);
        assert_eq!(hits.len(), 1);
    }

    // ---- preview_entries (chip strip) ----

    #[test]
    fn preview_entries_ignores_pair_scope() {
        // At preview time, target is unknown — we still want to surface
        // entries whose source term matches, regardless of pair.
        let g = build_glossary();
        let cfg = crate::config::GlossaryConfig::default();
        let hits = g.preview_entries("Buy a Smart Table for the Vorgang.", Some("de"), &cfg);
        let sources: Vec<&str> = hits.iter().map(|e| e.source.as_str()).collect();
        // Both Smart Table (* scope) and Vorgang (de->en scope) appear.
        assert!(sources.contains(&"Smart Table"));
        assert!(sources.contains(&"Vorgang"));
    }

    // ---- format_block ----

    #[test]
    fn format_block_empty_returns_empty_string() {
        let out = format_block(&[]);
        assert_eq!(out, "");
    }

    #[test]
    fn format_block_renders_canonical_spec_example() {
        let entries = [
            GlossaryEntry {
                source: "Smart Table".into(),
                target: "Smart Table".into(),
                languages: vec!["*".into()],
                note: None,
            },
            GlossaryEntry {
                source: "Vorgang".into(),
                target: "case".into(),
                languages: vec!["de->en".into()],
                note: None,
            },
            GlossaryEntry {
                source: "GIP".into(),
                target: "GIP".into(),
                languages: vec!["*".into()],
                note: Some("Always preserve as-is".into()),
            },
        ];
        let refs: Vec<&GlossaryEntry> = entries.iter().collect();
        let out = format_block(&refs);
        let expected = "GLOSSARY — these terms MUST be translated exactly as specified:\n\
- \"Smart Table\" → \"Smart Table\"\n\
- \"Vorgang\" → \"case\"\n\
- \"GIP\" → \"GIP\" (Always preserve as-is)";
        assert_eq!(out, expected);
    }

    #[test]
    fn format_block_no_trailing_whitespace() {
        let entries = [GlossaryEntry {
            source: "FOO".into(),
            target: "BAR".into(),
            languages: vec!["*".into()],
            note: None,
        }];
        let refs: Vec<&GlossaryEntry> = entries.iter().collect();
        let out = format_block(&refs);
        assert!(!out.ends_with(' '));
        assert!(!out.ends_with('\n'));
    }

    #[test]
    fn format_block_handles_quotes_in_terms() {
        // No escaping: terms are passed through verbatim. Quote characters
        // in source/target are unusual and the LLM tolerates them.
        let entries = [GlossaryEntry {
            source: "say \"hi\"".into(),
            target: "say \"hello\"".into(),
            languages: vec!["*".into()],
            note: None,
        }];
        let refs: Vec<&GlossaryEntry> = entries.iter().collect();
        let out = format_block(&refs);
        assert!(out.contains("\"say \"hi\"\" → \"say \"hello\"\""));
    }

    #[test]
    fn poison_recovery_read_shared_after_intentional_panic() {
        // Poison the RwLock, then verify read_shared recovers.
        let lock = std::sync::RwLock::new(Glossary::empty());
        // Populate with one entry.
        lock.write().unwrap().entries_mut().push(GlossaryEntry {
            source: "test".into(),
            target: "test".into(),
            languages: vec!["*".into()],
            note: None,
        });
        assert_eq!(Glossary::read_shared(&lock).len(), 1);

        // Poison by panicking while holding the write lock.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = lock.write().unwrap();
            panic!("simulated panic inside glossary write lock");
        }));
        assert!(result.is_err(), "panic should have poisoned the lock");

        // read_shared should recover and still return the entry.
        let guard = Glossary::read_shared(&lock);
        assert_eq!(guard.len(), 1);
        assert_eq!(guard.entries()[0].source, "test");
        drop(guard);

        // write_shared should also recover.
        let mut w = Glossary::write_shared(&lock);
        w.entries_mut().push(GlossaryEntry {
            source: "after-poison".into(),
            target: "after-poison".into(),
            languages: vec!["*".into()],
            note: None,
        });
        drop(w);
        assert_eq!(Glossary::read_shared(&lock).len(), 2);
    }
}
