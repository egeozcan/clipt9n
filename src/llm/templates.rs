//! Render prompt templates. Built-in defaults from `prompts.rs`; user
//! overrides loaded from `<config_dir>/templates/<action>.j2` per spec §5.3.
//!
//! `Templates::load(...)` runs at startup and validates each override:
//!   - Parse error → `TranslateError::Template("<file> line <N>: parse error: <detail>")`
//!   - Renders with all known variables stubbed to verify no undeclared
//!     references → unknown var → `TranslateError::Template("<file> line <N>: undefined variable or render error: <detail>")`
//!
//! Validation runs on every load, and `Templates` is swappable at
//! runtime: the template editor's Save and the tray's "Reload prompt
//! templates" both call `load` again and install the result
//! (`app/templates.rs`). SIGHUP still reloads only the glossary, per
//! spec §5.4 — templates have their own menu item instead.

use std::path::Path;

use minijinja::{context, Environment, UndefinedBehavior};

use super::prompts;
use crate::config::TemplatesConfig;
use crate::error::TranslateError;

/// Inputs available to template rendering.
///
/// All fields are passed to every template. Variables a template doesn't
/// reference are simply ignored by minijinja (no error).
pub struct TemplateContext<'a> {
    pub source_language: &'a str,
    pub target_language: &'a str,
    pub user_instruction: &'a str,
    pub glossary_block: &'a str,
}

impl<'a> TemplateContext<'a> {
    pub fn for_translate(target_language: &'a str, glossary_block: &'a str) -> Self {
        Self {
            source_language: "unknown",
            target_language,
            user_instruction: "",
            glossary_block,
        }
    }

    pub fn for_fix_grammar(glossary_block: &'a str) -> Self {
        Self {
            source_language: "unknown",
            target_language: "",
            user_instruction: "",
            glossary_block,
        }
    }

    pub fn for_rewrite(glossary_block: &'a str) -> Self {
        Self {
            source_language: "unknown",
            target_language: "",
            user_instruction: "",
            glossary_block,
        }
    }

    pub fn for_custom(user_instruction: &'a str, glossary_block: &'a str) -> Self {
        Self {
            source_language: "unknown",
            target_language: "",
            user_instruction,
            glossary_block,
        }
    }

    /// Set `{{ source_language }}` to the detected language's English name.
    /// `None` (short, mixed or ambiguous text) keeps "unknown".
    pub fn with_source_language(mut self, detected: Option<&'a str>) -> Self {
        if let Some(name) = detected {
            self.source_language = name;
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateKind {
    Translate,
    FixGrammar,
    Rewrite,
    Custom,
}

impl TemplateKind {
    /// Every kind, in the order the editor lists them and `Templates`
    /// stores them.
    pub fn all() -> [Self; 4] {
        [
            Self::Translate,
            Self::FixGrammar,
            Self::Rewrite,
            Self::Custom,
        ]
    }

    /// Config key and override file stem (`fix_grammar` → `fix_grammar.j2`).
    pub fn name(self) -> &'static str {
        match self {
            TemplateKind::Translate => "translate",
            TemplateKind::FixGrammar => "fix_grammar",
            TemplateKind::Rewrite => "rewrite",
            TemplateKind::Custom => "custom",
        }
    }

    /// Human-readable name for the editor's kind list.
    pub fn label(self) -> &'static str {
        match self {
            TemplateKind::Translate => "Translate",
            TemplateKind::FixGrammar => "Fix grammar",
            TemplateKind::Rewrite => "Rewrite",
            TemplateKind::Custom => "Custom",
        }
    }

    pub fn built_in_source(self) -> &'static str {
        match self {
            TemplateKind::Translate => prompts::TRANSLATE,
            TemplateKind::FixGrammar => prompts::FIX_GRAMMAR,
            TemplateKind::Rewrite => prompts::REWRITE,
            TemplateKind::Custom => prompts::CUSTOM,
        }
    }

    /// The override path this kind gets when config leaves it unset.
    /// Matches `TemplatesConfig::default()`.
    pub fn default_rel_path(self) -> String {
        format!("templates/{}.j2", self.name())
    }

    /// Variables that carry a value for this kind. Every template is
    /// rendered with all four names bound, so referencing one outside
    /// this list is *accepted* but always renders empty — which is why
    /// the editor shows the meaningful subset rather than the whole set.
    pub fn variables(self) -> &'static [&'static str] {
        match self {
            TemplateKind::Translate => &["target_language", "source_language", "glossary_block"],
            TemplateKind::FixGrammar | TemplateKind::Rewrite => {
                &["source_language", "glossary_block"]
            }
            TemplateKind::Custom => &["user_instruction", "source_language", "glossary_block"],
        }
    }

    /// Stub values used to validate and to render the editor preview.
    /// The two must agree: a preview the user can see is only honest if
    /// it goes through the same substitution Save checks against.
    fn stub_context(self) -> (&'static str, &'static str) {
        match self {
            TemplateKind::Translate => ("Stub", ""),
            TemplateKind::FixGrammar | TemplateKind::Rewrite => ("", ""),
            TemplateKind::Custom => ("", "stub"),
        }
    }
}

/// Loaded template set. Holds the four template strings (built-in or
/// user-override) so `render` is a pure substitution.
#[derive(Debug, Clone)]
pub struct Templates {
    translate: String,
    fix_grammar: String,
    rewrite: String,
    custom: String,
}

impl Templates {
    /// Construct a `Templates` with the four built-in defaults from
    /// `prompts.rs`. Useful in tests and as a fallback when override
    /// loading is bypassed.
    pub fn built_in() -> Self {
        Self {
            translate: prompts::TRANSLATE.to_string(),
            fix_grammar: prompts::FIX_GRAMMAR.to_string(),
            rewrite: prompts::REWRITE.to_string(),
            custom: prompts::CUSTOM.to_string(),
        }
    }

    /// Load templates with overrides from disk. For each of the four
    /// kinds: if the configured path resolves to an existing file, parse
    /// and validate it and use it as the source; otherwise use the built-in.
    /// Empty / `None` paths in `cfg` mean "use built-in" for that kind.
    ///
    /// Validation errors abort startup (`Err`); missing files do not
    /// (the path is just treated as "no override configured").
    pub fn load(config_dir: &Path, cfg: &TemplatesConfig) -> Result<Self, TranslateError> {
        let translate = load_one(
            config_dir,
            cfg.translate.as_deref(),
            TemplateKind::Translate,
        )?;
        let fix_grammar = load_one(
            config_dir,
            cfg.fix_grammar.as_deref(),
            TemplateKind::FixGrammar,
        )?;
        let rewrite = load_one(config_dir, cfg.rewrite.as_deref(), TemplateKind::Rewrite)?;
        let custom = load_one(config_dir, cfg.custom.as_deref(), TemplateKind::Custom)?;
        Ok(Self {
            translate,
            fix_grammar,
            rewrite,
            custom,
        })
    }

    #[cfg(any(test, feature = "internal-test-helpers"))]
    pub fn from_sources_for_test(
        translate: &str,
        fix_grammar: &str,
        rewrite: &str,
        custom: &str,
    ) -> Result<Self, TranslateError> {
        validate_template_source(
            translate,
            Path::new("translate.j2"),
            TemplateKind::Translate,
        )?;
        validate_template_source(
            fix_grammar,
            Path::new("fix_grammar.j2"),
            TemplateKind::FixGrammar,
        )?;
        validate_template_source(rewrite, Path::new("rewrite.j2"), TemplateKind::Rewrite)?;
        validate_template_source(custom, Path::new("custom.j2"), TemplateKind::Custom)?;

        Ok(Self {
            translate: translate.to_string(),
            fix_grammar: fix_grammar.to_string(),
            rewrite: rewrite.to_string(),
            custom: custom.to_string(),
        })
    }

    /// Install one kind's source after validating it — how the template
    /// editor activates each saved file individually, so one broken,
    /// untouched override elsewhere can't block the kinds that saved.
    pub fn with_source(
        &self,
        kind: TemplateKind,
        source: &str,
        path: &Path,
    ) -> Result<Self, TranslateError> {
        validate_template_source(source, path, kind)?;
        let mut next = self.clone();
        let slot = match kind {
            TemplateKind::Translate => &mut next.translate,
            TemplateKind::FixGrammar => &mut next.fix_grammar,
            TemplateKind::Rewrite => &mut next.rewrite,
            TemplateKind::Custom => &mut next.custom,
        };
        *slot = source.to_string();
        Ok(next)
    }

    /// False once the user has changed this template.
    pub fn is_built_in(&self, kind: TemplateKind) -> bool {
        self.source(kind) == kind.built_in_source()
    }

    pub(crate) fn source(&self, kind: TemplateKind) -> &str {
        match kind {
            TemplateKind::Translate => &self.translate,
            TemplateKind::FixGrammar => &self.fix_grammar,
            TemplateKind::Rewrite => &self.rewrite,
            TemplateKind::Custom => &self.custom,
        }
    }
}

fn load_one(
    config_dir: &Path,
    rel_path: Option<&str>,
    kind: TemplateKind,
) -> Result<String, TranslateError> {
    let Some(rel) = rel_path.filter(|s| !s.is_empty()) else {
        return Ok(kind.built_in_source().to_string());
    };
    let abs = crate::config::resolve_confined_path(config_dir, rel)?;
    if !abs.exists() {
        return Ok(kind.built_in_source().to_string());
    }
    let source = std::fs::read_to_string(&abs)
        .map_err(|e| TranslateError::Template(format!("reading {}: {e}", abs.display())))?;
    validate_template_source(&source, &abs, kind)?;
    Ok(source)
}

/// Validate a template by parsing it (catches syntax errors) and
/// rendering it with every known variable stubbed (catches references to
/// undeclared variables). Errors include `<file> line <N>` context.
pub fn validate_template_source(
    source: &str,
    path: &Path,
    kind: TemplateKind,
) -> Result<(), TranslateError> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.add_template(kind.name(), source).map_err(|e| {
        TranslateError::Template(format!(
            "{} line {}: parse error: {e}",
            path.display(),
            err_line(&e),
        ))
    })?;
    let tmpl = env
        .get_template(kind.name())
        .map_err(|e| TranslateError::Template(format!("{}: load error: {e}", path.display())))?;
    let undeclared_note = undeclared_note(&tmpl);
    let (target_language, user_instruction) = kind.stub_context();
    let contexts = [
        context! {
            source_language => "stub",
            target_language => target_language,
            user_instruction => user_instruction,
            glossary_block => "",
        },
        context! {
            source_language => "stub",
            target_language => target_language,
            user_instruction => user_instruction,
            glossary_block => "GLOSSARY",
        },
    ];
    for ctx in contexts {
        if let Err(e) = tmpl.render(ctx) {
            return Err(TranslateError::Template(format!(
                "{} line {}: undefined variable or render error: {e}{undeclared_note}",
                path.display(),
                err_line(&e),
            )));
        }
    }
    Ok(())
}

fn err_line(e: &minijinja::Error) -> String {
    e.line()
        .map(|n| n.to_string())
        .unwrap_or_else(|| "?".to_string())
}

/// Render a loose template source against sample values, for the
/// editor's preview pane. Not a substitute for
/// `validate_template_source`: this renders one context with realistic
/// values, where validation renders the empty- and non-empty-glossary
/// cases with stubs. Save still goes through validation.
pub fn render_preview(source: &str, kind: TemplateKind) -> Result<String, TranslateError> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.add_template(kind.name(), source).map_err(|e| {
        TranslateError::Template(format!("line {}: parse error: {e}", err_line(&e)))
    })?;
    let tmpl = env
        .get_template(kind.name())
        .map_err(|e| TranslateError::Template(format!("load error: {e}")))?;
    let (target_language, user_instruction) = match kind {
        TemplateKind::Translate => ("German", ""),
        TemplateKind::FixGrammar | TemplateKind::Rewrite => ("", ""),
        TemplateKind::Custom => ("", "make this more formal"),
    };
    tmpl.render(context! {
        source_language => "English",
        target_language => target_language,
        user_instruction => user_instruction,
        glossary_block => "\nGLOSSARY — these terms MUST be translated exactly as specified:\n- \"Smart Table\" → \"Smart Table\"",
    })
    .map_err(|e| {
        TranslateError::Template(format!(
            "line {}: undefined variable or render error: {e}{}",
            err_line(&e),
            undeclared_note(&tmpl),
        ))
    })
}

/// Names a template references beyond the four the renderer binds.
/// Strict undefined behavior turns each of those into a render failure,
/// and minijinja's own message does not say which name was missing — so
/// both the validator and the preview append this list. Empty when the
/// template only uses known variables (the failure was something else).
fn undeclared_note(tmpl: &minijinja::Template<'_, '_>) -> String {
    let mut undeclared: Vec<_> = tmpl
        .undeclared_variables(false)
        .into_iter()
        .filter(|name| {
            !matches!(
                name.as_str(),
                "source_language" | "target_language" | "user_instruction" | "glossary_block"
            )
        })
        .collect();
    undeclared.sort();
    if undeclared.is_empty() {
        String::new()
    } else {
        format!("; undeclared variables: {}", undeclared.join(", "))
    }
}

/// Render a template (built-in or override) with the given context.
/// Returns the rendered system prompt that gets sent to the LLM.
pub fn render(
    templates: &Templates,
    kind: TemplateKind,
    ctx: &TemplateContext<'_>,
) -> Result<String, TranslateError> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.add_template(kind.name(), templates.source(kind))
        .map_err(|e| {
            TranslateError::Template(format!("rendering '{}' failed at parse: {e}", kind.name()))
        })?;
    let tmpl = env
        .get_template(kind.name())
        .map_err(|e| TranslateError::Template(format!("'{}' not found: {e}", kind.name())))?;
    tmpl.render(context! {
        source_language => ctx.source_language,
        target_language => ctx.target_language,
        user_instruction => ctx.user_instruction,
        glossary_block => ctx.glossary_block,
    })
    .map_err(|e| TranslateError::Template(format!("rendering '{}' failed: {e}", kind.name())))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use tempfile::tempdir;

    use super::*;
    use crate::config::TemplatesConfig;

    fn templates() -> Templates {
        Templates::built_in()
    }

    // ---- existing built-in coverage (preserved from M1) ----

    #[test]
    fn translate_renders_with_target_language_and_empty_glossary() {
        let t = templates();
        let ctx = TemplateContext::for_translate("German", "");
        let out = render(&t, TemplateKind::Translate, &ctx).unwrap();
        assert!(out.contains("Translate the user's text into German."));
        assert!(out.contains("If the text is already in German, return it unchanged."));
        assert!(!out.contains("GLOSSARY"));
    }

    #[test]
    fn translate_renders_glossary_block_when_provided() {
        let t = templates();
        let glossary = "GLOSSARY — these terms MUST be translated exactly as specified:\n- \"Smart Table\" → \"Smart Table\"";
        let ctx = TemplateContext::for_translate("German", glossary);
        let out = render(&t, TemplateKind::Translate, &ctx).unwrap();
        assert!(out.contains("Smart Table"));
    }

    #[test]
    fn fix_grammar_does_not_mention_target_language() {
        let t = templates();
        let ctx = TemplateContext::for_fix_grammar("");
        let out = render(&t, TemplateKind::FixGrammar, &ctx).unwrap();
        assert!(out.contains("IN THE SAME LANGUAGE"));
        assert!(!out.contains("Translate the user's text"));
    }

    #[test]
    fn rewrite_does_not_translate() {
        let t = templates();
        let ctx = TemplateContext::for_rewrite("");
        let out = render(&t, TemplateKind::Rewrite, &ctx).unwrap();
        assert!(out.contains("IN THE SAME LANGUAGE"));
        assert!(out.contains("MAY restructure sentences"));
    }

    #[test]
    fn custom_substitutes_user_instruction() {
        let t = templates();
        let ctx = TemplateContext::for_custom("translate to formal Spanish", "");
        let out = render(&t, TemplateKind::Custom, &ctx).unwrap();
        assert!(out.contains("translate to formal Spanish"));
    }

    #[test]
    fn empty_glossary_block_does_not_leave_trailing_whitespace() {
        let t = templates();
        let ctx = TemplateContext::for_fix_grammar("");
        let out = render(&t, TemplateKind::FixGrammar, &ctx).unwrap();
        let trailing = &out[out.len().saturating_sub(20)..];
        assert!(
            !trailing.contains("  "),
            "trailing whitespace found: {trailing:?}"
        );
    }

    // ---- override loader ----

    #[test]
    fn template_override_rejects_parent_escape() {
        let config_dir = tempdir().unwrap();
        let outside_name = format!(
            "{}-outside-template.j2",
            config_dir.path().file_name().unwrap().to_string_lossy()
        );
        let outside = config_dir.path().parent().unwrap().join(&outside_name);
        std::fs::write(&outside, "OUTSIDE {{ target_language }}").unwrap();
        let cfg = TemplatesConfig {
            translate: Some(format!("../{outside_name}")),
            ..TemplatesConfig::default()
        };

        let err = Templates::load(config_dir.path(), &cfg).unwrap_err();
        assert!(err.to_string().contains("outside"), "error: {err}");
        std::fs::remove_file(outside).unwrap();
    }

    #[test]
    fn template_override_rejects_absolute_path() {
        let config_dir = tempdir().unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), "OUTSIDE {{ target_language }}").unwrap();
        let cfg = TemplatesConfig {
            translate: Some(outside.path().to_string_lossy().into_owned()),
            ..TemplatesConfig::default()
        };

        let err = Templates::load(config_dir.path(), &cfg).unwrap_err();
        assert!(err.to_string().contains("relative"), "error: {err}");
    }

    #[test]
    fn template_override_rejects_symlink_escape() {
        let config_dir = tempdir().unwrap();
        let templates_dir = config_dir.path().join("templates");
        std::fs::create_dir(&templates_dir).unwrap();
        let outside = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(outside.path(), "OUTSIDE {{ target_language }}").unwrap();
        crate::platform::create_file_symlink_for_test(
            outside.path(),
            &templates_dir.join("escape.j2"),
        )
        .unwrap();
        let cfg = TemplatesConfig {
            translate: Some("templates/escape.j2".into()),
            ..TemplatesConfig::default()
        };

        let err = Templates::load(config_dir.path(), &cfg).unwrap_err();
        assert!(err.to_string().contains("outside"), "error: {err}");
    }

    #[test]
    fn template_override_accepts_valid_nested_file() {
        let config_dir = tempdir().unwrap();
        let nested = config_dir.path().join("templates/nested");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("translate.j2"), "NESTED {{ target_language }}").unwrap();
        let cfg = TemplatesConfig {
            translate: Some("templates/nested/translate.j2".into()),
            ..TemplatesConfig::default()
        };

        let templates = Templates::load(config_dir.path(), &cfg).unwrap();
        let rendered = render(
            &templates,
            TemplateKind::Translate,
            &TemplateContext::for_translate("German", ""),
        )
        .unwrap();
        assert_eq!(rendered, "NESTED German");
    }

    #[test]
    fn missing_configuration_directory_preserves_built_in_fallback() {
        let parent = tempdir().unwrap();
        let missing_config_dir = parent.path().join("not-created-yet");

        let templates = Templates::load(&missing_config_dir, &TemplatesConfig::default()).unwrap();
        let rendered = render(
            &templates,
            TemplateKind::Translate,
            &TemplateContext::for_translate("German", ""),
        )
        .unwrap();
        assert!(rendered.contains("Translate the user's text into German."));
    }

    #[test]
    fn missing_template_files_fall_back_to_built_ins() {
        let dir = tempdir().unwrap();
        // No files in dir; default config points at templates/<name>.j2.
        let cfg = TemplatesConfig::default();
        let t = Templates::load(dir.path(), &cfg).unwrap();
        // Should behave identically to built-in.
        let ctx = TemplateContext::for_translate("German", "");
        let out = render(&t, TemplateKind::Translate, &ctx).unwrap();
        assert!(out.contains("Translate the user's text into German."));
    }

    #[test]
    fn override_replaces_builtin_for_specified_action() {
        let dir = tempdir().unwrap();
        let templates_dir = dir.path().join("templates");
        std::fs::create_dir(&templates_dir).unwrap();
        let mut f = std::fs::File::create(templates_dir.join("translate.j2")).unwrap();
        // Custom template with a unique marker string.
        writeln!(
            f,
            "CUSTOM-OVERRIDE: translate to {{{{ target_language }}}}.\n{{{{ glossary_block }}}}"
        )
        .unwrap();
        let cfg = TemplatesConfig::default();
        let t = Templates::load(dir.path(), &cfg).unwrap();
        let ctx = TemplateContext::for_translate("German", "");
        let out = render(&t, TemplateKind::Translate, &ctx).unwrap();
        assert!(out.contains("CUSTOM-OVERRIDE"));
        assert!(out.contains("translate to German."));
        // Other kinds remain built-ins.
        let ctx2 = TemplateContext::for_fix_grammar("");
        let out2 = render(&t, TemplateKind::FixGrammar, &ctx2).unwrap();
        assert!(out2.contains("IN THE SAME LANGUAGE"));
    }

    #[test]
    fn override_validation_checks_truthy_and_falsey_conditional_branches() {
        let dir = tempdir().unwrap();
        let templates_dir = dir.path().join("templates");
        std::fs::create_dir(&templates_dir).unwrap();
        std::fs::write(
            templates_dir.join("translate.j2"),
            "{% if glossary_block %}{{ glossary_block }} {{ missing_in_truthy }}{% else %}Translate to {{ target_language }}{% endif %}",
        )
        .unwrap();

        let err = Templates::load(dir.path(), &TemplatesConfig::default()).unwrap_err();
        match err {
            TranslateError::Template(msg) => {
                assert!(msg.contains("missing_in_truthy"), "msg: {msg}")
            }
            other => panic!("expected Template error, got {other:?}"),
        }
    }

    #[test]
    fn override_validation_checks_runtime_empty_target_language_branch() {
        let dir = tempdir().unwrap();
        let templates_dir = dir.path().join("templates");
        std::fs::create_dir(&templates_dir).unwrap();
        std::fs::write(
            templates_dir.join("fix_grammar.j2"),
            "{% if not target_language %}{{ missing_when_no_target }}{% endif %}",
        )
        .unwrap();

        let err = Templates::load(dir.path(), &TemplatesConfig::default()).unwrap_err();
        match err {
            TranslateError::Template(msg) => {
                assert!(msg.contains("missing_when_no_target"), "msg: {msg}")
            }
            other => panic!("expected Template error, got {other:?}"),
        }
    }

    #[test]
    fn override_conditional_template_renders_both_paths_when_valid() {
        let dir = tempdir().unwrap();
        let templates_dir = dir.path().join("templates");
        std::fs::create_dir(&templates_dir).unwrap();
        std::fs::write(
            templates_dir.join("translate.j2"),
            "{% if glossary_block %}WITH {{ glossary_block }}{% else %}WITHOUT {{ target_language }}{% endif %}",
        )
        .unwrap();

        let t = Templates::load(dir.path(), &TemplatesConfig::default()).unwrap();
        let without = render(
            &t,
            TemplateKind::Translate,
            &TemplateContext::for_translate("German", ""),
        )
        .unwrap();
        let with = render(
            &t,
            TemplateKind::Translate,
            &TemplateContext::for_translate("German", "GLOSSARY"),
        )
        .unwrap();
        assert_eq!(without, "WITHOUT German");
        assert_eq!(with, "WITH GLOSSARY");
    }

    #[test]
    fn from_sources_for_test_validates_and_uses_inline_sources() {
        let t = Templates::from_sources_for_test(
            "Inline {{ target_language }} {{ glossary_block }}",
            "",
            "",
            "",
        )
        .unwrap();

        let out = render(
            &t,
            TemplateKind::Translate,
            &TemplateContext::for_translate("German", "GLOSSARY"),
        )
        .unwrap();
        assert_eq!(out, "Inline German GLOSSARY");
    }

    #[test]
    fn empty_path_string_means_use_builtin() {
        let dir = tempdir().unwrap();
        let cfg = TemplatesConfig {
            translate: Some(String::new()),
            ..TemplatesConfig::default()
        };
        let t = Templates::load(dir.path(), &cfg).unwrap();
        let ctx = TemplateContext::for_translate("German", "");
        let out = render(&t, TemplateKind::Translate, &ctx).unwrap();
        assert!(out.contains("Translate the user's text into German."));
    }

    #[test]
    fn malformed_template_returns_error_with_file_and_line() {
        let dir = tempdir().unwrap();
        let templates_dir = dir.path().join("templates");
        std::fs::create_dir(&templates_dir).unwrap();
        let mut f = std::fs::File::create(templates_dir.join("translate.j2")).unwrap();
        // Unclosed `{%` — minijinja reports a parse error with line info.
        writeln!(f, "Hello {{% if foo and").unwrap();
        let cfg = TemplatesConfig::default();
        let err = Templates::load(dir.path(), &cfg).unwrap_err();
        match err {
            TranslateError::Template(msg) => {
                assert!(msg.contains("translate.j2"), "msg: {msg}");
                assert!(msg.contains("line"), "msg: {msg}");
            }
            other => panic!("expected Template error, got {other:?}"),
        }
    }

    #[test]
    fn template_referencing_unknown_variable_returns_error() {
        let dir = tempdir().unwrap();
        let templates_dir = dir.path().join("templates");
        std::fs::create_dir(&templates_dir).unwrap();
        let mut f = std::fs::File::create(templates_dir.join("translate.j2")).unwrap();
        // `nonsense_var` is not in TemplateContext.
        writeln!(
            f,
            "Translate to {{{{ target_language }}}}. Use {{{{ nonsense_var }}}} setting."
        )
        .unwrap();
        let cfg = TemplatesConfig::default();
        let err = Templates::load(dir.path(), &cfg).unwrap_err();
        match err {
            TranslateError::Template(msg) => {
                assert!(msg.contains("translate.j2"), "msg: {msg}");
                assert!(
                    msg.contains("nonsense_var") || msg.contains("undefined"),
                    "msg: {msg}"
                );
            }
            other => panic!("expected Template error, got {other:?}"),
        }
    }
}
