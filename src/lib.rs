//! Public library surface.

pub mod actions;
pub mod app;
pub mod checks;
pub mod clipboard;
pub mod config;
pub mod config_commit;
pub mod desktop_io;
pub mod diff;
pub mod error;
pub mod glossary;
pub mod history;
pub mod hotkeys;
pub mod llm;
pub mod markup;
pub mod memory;
pub mod notify;
mod numbers;
pub mod platform;
mod scan;
pub mod screen_text;
pub mod secrets;
pub mod spans;
pub mod split;
pub mod state;
pub mod translator;
pub mod tray;
pub mod ui;

use clap::{ArgGroup, Parser};
use directories::ProjectDirs;

use crate::actions::{Actions, Intent};
use crate::clipboard::{ArboardClipboard, Clipboard};
use crate::config::Config;
use crate::error::TranslateError;
use crate::secrets::Secrets;
use crate::translator::{Action, JobParts, Translated, Translator};

/// CLI arguments. At most one of `--translate-to`, `--fix-grammar`,
/// `--rewrite`, `--custom` and `--action`; without one the GUI starts.
#[derive(Parser, Debug)]
#[command(
    name = "clipt9n",
    version,
    about = "Clipboard translator (M1: CLI walking skeleton)"
)]
#[command(group(ArgGroup::new("action").required(false).args(["translate_to", "fix_grammar", "rewrite", "custom", "action_name"])))]
pub struct Cli {
    /// Translate to the given ISO language code (must match a slot in config).
    #[arg(long = "translate-to", value_name = "CODE")]
    pub translate_to: Option<String>,

    /// Fix grammar/spelling errors in the source language.
    #[arg(long = "fix-grammar")]
    pub fix_grammar: bool,

    /// Rewrite for clarity in the source language.
    #[arg(long = "rewrite")]
    pub rewrite: bool,

    /// Apply a custom instruction.
    #[arg(long = "custom", value_name = "INSTRUCTION")]
    pub custom: Option<String>,

    /// Run one of your actions, by name or id (see Settings, Actions). It
    /// uses the action's provider and key; the result is always copied.
    #[arg(long = "action", value_name = "NAME")]
    pub action_name: Option<String>,

    /// Force the tray icon to appear even if `state.toml` has
    /// `[tray] visible = false`. Side effect: also flips the persisted
    /// state back to `visible = true` so subsequent launches without
    /// the flag continue showing the tray. Recovery path documented in
    /// the hide-icon confirm modal.
    #[arg(long = "show-tray")]
    pub show_tray: bool,

    /// How to read and replace selected text in other apps, now and at
    /// later starts. `copy` always copies and pastes; use it if an app
    /// misbehaves with `auto`, which asks the system first.
    #[arg(long = "selection", value_name = "MODE")]
    pub selection: Option<crate::state::SelectionMode>,

    /// Optional path to config.toml. Defaults to platform config dir.
    #[arg(long = "config", value_name = "PATH")]
    pub config_path: Option<std::path::PathBuf>,

    /// Launch straight into the settings editor. Normally reached from
    /// the tray menu; this flag is the way back in when the tray icon
    /// has been hidden.
    #[arg(long = "settings")]
    pub settings: bool,

    /// Launch straight into the glossary editor. Same rationale as
    /// `--settings`: the tray menu is the normal way in, and this is
    /// the way back when the icon is hidden.
    #[arg(long = "glossary")]
    pub glossary: bool,

    /// Launch straight into the prompt-template editor. Same rationale
    /// as `--settings` and `--glossary`.
    #[arg(long = "templates")]
    pub templates: bool,
}

impl Cli {
    /// Run once over the clipboard and exit, instead of starting the GUI.
    pub fn is_cli(&self) -> bool {
        self.action_name.is_some() || self.action_or_none().is_some()
    }

    /// The action of one of the flags for a standard action. They do what
    /// they say over the main connection, whatever actions.toml holds.
    pub fn action_or_none(&self) -> Option<Action> {
        if let Some(code) = &self.translate_to {
            Some(Action::Translate {
                code: code.clone(),
                label: None,
            })
        } else if self.fix_grammar {
            Some(Action::FixGrammar)
        } else if self.rewrite {
            Some(Action::Rewrite)
        } else {
            self.custom.as_ref().map(|instruction| Action::Custom {
                instruction: instruction.clone(),
            })
        }
    }
}

/// Default config path: `<config_dir>/clipboard-translator/config.toml`.
fn default_config_path() -> Option<std::path::PathBuf> {
    ProjectDirs::from("", "", "clipboard-translator").map(|d| d.config_dir().join("config.toml"))
}

/// End-to-end run: parse args → load config → resolve secrets → read clipboard
/// → call translator → write clipboard. Public for the cli_smoke integration
/// test.
pub async fn run() -> anyhow::Result<()> {
    init_tracing();

    let cli = Cli::parse();
    let cfg_path = cli
        .config_path
        .clone()
        .or_else(default_config_path)
        .ok_or_else(|| TranslateError::Config("could not determine config directory".into()))?;
    let cfg = Config::load(&cfg_path)?;
    let config_dir = cfg_path
        .parent()
        .map(|p| p.to_path_buf())
        .ok_or_else(|| TranslateError::Config("config path has no parent dir".into()))?;

    // `run_cfg` differs from `cfg` for an action with a connection of its
    // own. Everything but the request belongs to `cfg`.
    let (action, run_cfg, key) = match &cli.action_name {
        Some(name) => {
            let run = Actions::read(&config_dir, &cfg)
                .and_then(|list| list.prepare_called(name, &cfg))
                .map_err(anyhow::Error::msg)?;
            let action = match run.intent {
                Intent::Translate { action, .. } => action,
                Intent::EnterCustom => {
                    let name = run.name.as_deref().unwrap_or("Custom…");
                    anyhow::bail!("{name} asks for an instruction. Use --custom \"…\"");
                }
            };
            let connection = &run.cfg.provider;
            let key = match crate::llm::factory::connection_key(connection) {
                Err(TranslateError::MissingApiKey { .. }) if *connection != cfg.provider => {
                    anyhow::bail!(
                        "There is no API key for {} yet. Open Settings, Actions.",
                        crate::actions::origin_label(connection)
                    )
                }
                key => key?,
            };
            (action, run.cfg, key)
        }
        None => {
            let secrets: Box<dyn Secrets> = crate::secrets::resolve(&cfg.provider.api_key);
            let key = secrets.get_api_key()?;
            let action = cli.action_or_none().ok_or_else(|| {
                TranslateError::Config("no CLI action; GUI mode is not yet wired in run()".into())
            })?;
            (action, std::sync::Arc::new(cfg.clone()), key)
        }
    };
    let provider = crate::llm::factory::build_provider(&run_cfg, key, None)?;

    // Build templates (strict — abort on malformed override) and glossary
    // (graceful — log warn + fall back to empty on malformed).
    let templates = std::sync::Arc::new(crate::llm::templates::Templates::load(
        &config_dir,
        &cfg.templates,
    )?);
    let glossary_path = crate::glossary::resolve_path(&config_dir, &cfg.glossary.file)?;
    let glossary = match crate::glossary::Glossary::load(&glossary_path) {
        Ok(g) => g,
        Err(e) => {
            tracing::warn!(error = %e, "glossary load failed; continuing without glossary");
            crate::glossary::Glossary::empty()
        }
    };

    // History (M5): open if enabled. CLI mode never inserts; we open so
    // a corrupt DB is surfaced at first user contact rather than
    // silently failing on the first GUI translation.
    if cfg.history.enabled {
        let history_path = config_dir.join("history.db");
        let keyfile_path = crate::history::crypto::default_keyfile_path(&config_dir);
        if let Err(e) = crate::history::crypto::load_and_derive_with_keychain_fallback(
            &keyfile_path,
            &cfg.provider.api_key.service,
            "history-key",
        )
        .and_then(|key| crate::history::store::History::open(&history_path, key))
        .map(|_| ())
        {
            tracing::warn!(error = %e, "CLI history open failed (non-fatal)");
        }
    }

    // Test-only path: when CLIPT9N_TEST_INPUT is set, skip the real clipboard
    // and use it as source text. When CLIPT9N_TEST_PRINT_RESULT is set, print
    // the translated result to stdout instead of writing to the clipboard.
    // This makes `tests/cli_smoke.rs` runnable in CI without a desktop session.

    if let Ok(input) = std::env::var("CLIPT9N_TEST_INPUT") {
        let print_result = std::env::var("CLIPT9N_TEST_PRINT_RESULT").is_ok();
        let translator = Translator::new(&run_cfg, provider.as_ref(), &templates, &glossary);
        let result = cli_result(&translator, &action, &input).await?;
        if print_result {
            println!("{}", result.text);
        }
        warn_if_damaged(&result);
        return Ok(());
    }

    let mut clipboard: Box<dyn Clipboard> = Box::new(ArboardClipboard::new()?);
    let source_text = clipboard.read_text()?;
    if source_text.is_empty() {
        return Err(TranslateError::EmptyOrNonTextClipboard.into());
    }

    let translator = Translator::new(&run_cfg, provider.as_ref(), &templates, &glossary);
    let result = cli_result(&translator, &action, &source_text).await?;

    clipboard.write_text(&result.text)?;
    warn_if_damaged(&result);

    tracing::info!(
        action = ?action_kind(&action),
        chars_in = source_text.chars().count(),
        chars_out = result.text.chars().count(),
        "translation complete"
    );
    Ok(())
}

/// The result, or a word on stderr if parts of a long text were done in
/// vain.
async fn cli_result(
    translator: &Translator<'_>,
    action: &Action,
    text: &str,
) -> Result<Translated, TranslateError> {
    let parts = JobParts::default();
    let result = translator.run(action, text, None, &parts).await;
    let progress = parts.progress();
    if result.is_err() && progress.finished > 0 {
        tell(&format!(
            "{} of {} parts were done. They are not kept, and the clipboard is unchanged.",
            progress.finished, progress.parts
        ));
    }
    result
}

/// Not what is damaged: that quotes the text. Called when the result is
/// where it belongs, whatever becomes of the warning.
fn warn_if_damaged(result: &Translated) {
    let problems = match result.findings.len() {
        0 => return,
        1 => "1 possible problem".to_string(),
        n => format!("{n} possible problems"),
    };
    tell(&format!(
        "warning: check the result before you use it ({problems})"
    ));
}

/// One line on stderr. `eprintln!` would panic if nobody reads it any more.
fn tell(line: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{line}");
}

fn action_kind(a: &Action) -> &'static str {
    match a {
        Action::Translate { .. } => "translate",
        Action::FixGrammar => "fix_grammar",
        Action::Rewrite => "rewrite",
        Action::Custom { .. } => "custom",
    }
}

/// The log goes to stdout. If nobody reads that any more, because a pipe or
/// the terminal was closed, lines are dropped. tracing would report each one
/// with `eprintln!`, which panics if stderr is gone as well.
pub fn init_tracing() {
    use tracing_subscriber::{fmt, EnvFilter};
    let _ = fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .log_internal_errors(false)
        .try_init();
}

#[cfg(test)]
mod cli_tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn translate_to_parses() {
        let cli = Cli::try_parse_from(["clipt9n", "--translate-to=de"]).unwrap();
        assert_eq!(cli.translate_to.as_deref(), Some("de"));
        assert!(
            matches!(cli.action_or_none(), Some(Action::Translate { code, .. }) if code == "de")
        );
    }

    #[test]
    fn fix_grammar_parses() {
        let cli = Cli::try_parse_from(["clipt9n", "--fix-grammar"]).unwrap();
        assert!(cli.fix_grammar);
        assert!(matches!(cli.action_or_none(), Some(Action::FixGrammar)));
    }

    #[test]
    fn rewrite_parses() {
        let cli = Cli::try_parse_from(["clipt9n", "--rewrite"]).unwrap();
        assert!(matches!(cli.action_or_none(), Some(Action::Rewrite)));
    }

    #[test]
    fn custom_parses() {
        let cli = Cli::try_parse_from(["clipt9n", "--custom=translate to formal Spanish"]).unwrap();
        assert!(matches!(
            cli.action_or_none(),
            Some(Action::Custom { instruction }) if instruction == "translate to formal Spanish"
        ));
    }

    #[test]
    fn multiple_actions_are_rejected() {
        let res = Cli::try_parse_from(["clipt9n", "--fix-grammar", "--rewrite"]);
        assert!(res.is_err(), "clap should reject multiple actions");
        let res = Cli::try_parse_from(["clipt9n", "--fix-grammar", "--action=Mail"]);
        assert!(res.is_err(), "also with an action of the user's own");
    }

    #[test]
    fn an_action_by_name_is_cli_mode() {
        let cli = Cli::try_parse_from(["clipt9n", "--action", "Kundenmail DE"]).unwrap();
        assert!(cli.is_cli());
        assert!(cli.action_or_none().is_none(), "not one of the old flags");
        assert!(Cli::try_parse_from(["clipt9n", "--rewrite"])
            .unwrap()
            .is_cli());
        assert!(!Cli::try_parse_from(["clipt9n", "--settings"])
            .unwrap()
            .is_cli());
    }

    #[test]
    fn no_action_is_now_accepted_for_gui_mode() {
        let cli = Cli::try_parse_from(["clipt9n"]).unwrap();
        assert!(cli.translate_to.is_none());
        assert!(!cli.fix_grammar);
        assert!(!cli.rewrite);
        assert!(cli.custom.is_none());
        assert!(cli.action_or_none().is_none());
    }

    #[test]
    fn translate_to_still_resolves_action() {
        let cli = Cli::try_parse_from(["clipt9n", "--translate-to=de"]).unwrap();
        assert!(
            matches!(cli.action_or_none(), Some(Action::Translate { code, .. }) if code == "de")
        );
    }

    #[test]
    fn cli_command_renders() {
        // Smoke test that clap's metadata is well-formed.
        Cli::command().debug_assert();
    }
}
