//! `config.toml` loader. Reads the spec §6 schema. M1–M3 only consumed
//! `[provider]`, `[provider.api_key]`, `[languages]`, `[hotkey]`, `[ui]`.
//! M4 added `[glossary]` and `[templates]`. M5 adds `[history]` and the
//! nested `[hotkey.history]` sub-table. Defaults apply when fields are
//! absent; unknown user-authored fields are rejected so typos fail closed.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TranslateError;

/// Resolve a user-authored path beneath the configuration directory.
///
/// Absolute paths and parent traversal are rejected lexically. Existing
/// targets (or the nearest existing ancestor of a missing target) are then
/// canonicalized so symlinks cannot escape the configuration directory.
pub fn resolve_confined_path(
    config_dir: &Path,
    configured_path: &str,
) -> Result<PathBuf, TranslateError> {
    let authored = Path::new(configured_path);
    if authored.is_absolute() {
        return Err(TranslateError::Config(format!(
            "configured path must be relative to the configuration directory: {configured_path}"
        )));
    }

    let mut relative = PathBuf::new();
    for component in authored.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(TranslateError::Config(format!(
                    "configured path resolves outside the configuration directory: {configured_path}"
                )));
            }
        }
    }

    let root = match std::fs::symlink_metadata(config_dir) {
        Ok(_) => std::fs::canonicalize(config_dir).map_err(|e| {
            TranslateError::Config(format!(
                "resolving configuration directory {}: {e}",
                config_dir.display()
            ))
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if config_dir
                .components()
                .any(|component| component == Component::ParentDir)
            {
                return Err(TranslateError::Config(format!(
                    "missing configuration directory must not contain parent traversal: {}",
                    config_dir.display()
                )));
            }
            let absolute = if config_dir.is_absolute() {
                config_dir.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|e| {
                        TranslateError::Config(format!("resolving current directory: {e}"))
                    })?
                    .join(config_dir)
            };
            let mut existing = absolute.as_path();
            let mut missing_components = Vec::new();
            loop {
                match std::fs::symlink_metadata(existing) {
                    Ok(_) => break,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        let component = existing.file_name().ok_or_else(|| {
                            TranslateError::Config(format!(
                                "could not resolve missing configuration directory {}",
                                config_dir.display()
                            ))
                        })?;
                        missing_components.push(component.to_os_string());
                        existing = existing.parent().ok_or_else(|| {
                            TranslateError::Config(format!(
                                "could not resolve missing configuration directory {}",
                                config_dir.display()
                            ))
                        })?;
                    }
                    Err(e) => {
                        return Err(TranslateError::Config(format!(
                            "checking configuration directory {}: {e}",
                            config_dir.display()
                        )));
                    }
                }
            }
            let mut missing_root = std::fs::canonicalize(existing).map_err(|e| {
                TranslateError::Config(format!(
                    "resolving configuration directory ancestor {}: {e}",
                    existing.display()
                ))
            })?;
            for component in missing_components.into_iter().rev() {
                missing_root.push(component);
            }
            return Ok(missing_root.join(relative));
        }
        Err(e) => {
            return Err(TranslateError::Config(format!(
                "checking configuration directory {}: {e}",
                config_dir.display()
            )));
        }
    };
    let candidate = root.join(relative);

    let mut existing = candidate.as_path();
    loop {
        match std::fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                existing = existing.parent().ok_or_else(|| {
                    TranslateError::Config(format!(
                        "configured path resolves outside the configuration directory: {configured_path}"
                    ))
                })?;
            }
            Err(e) => {
                return Err(TranslateError::Config(format!(
                    "checking configured path {}: {e}",
                    candidate.display()
                )));
            }
        }
    }

    let target_exists = existing == candidate;
    let unresolved_suffix = candidate
        .strip_prefix(existing)
        .expect("existing path is an ancestor of the configured candidate")
        .to_path_buf();
    let resolved_existing = std::fs::canonicalize(existing).map_err(|e| {
        TranslateError::Config(format!(
            "resolving configured path {}: {e}",
            existing.display()
        ))
    })?;
    if !resolved_existing.starts_with(&root) {
        return Err(TranslateError::Config(format!(
            "configured path resolves outside the configuration directory: {configured_path}"
        )));
    }

    if target_exists {
        Ok(resolved_existing)
    } else {
        Ok(resolved_existing.join(unresolved_suffix))
    }
}

/// Parsed and validated provider base URL.
#[derive(Debug, Clone)]
pub struct ProviderEndpoint {
    url: reqwest::Url,
}

impl ProviderEndpoint {
    /// Parse a provider endpoint. HTTPS is always required for remote hosts;
    /// HTTP is accepted only for loopback hosts when the provider profile
    /// explicitly opts into local HTTP.
    pub fn parse(value: &str, allow_loopback_http: bool) -> Result<Self, TranslateError> {
        let mut url = reqwest::Url::parse(value).map_err(|e| {
            TranslateError::Config(format!("provider.base_url is not a valid URL: {e}"))
        })?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err(TranslateError::Config(
                "provider.base_url must not contain embedded credentials".into(),
            ));
        }
        let host = url.host_str().ok_or_else(|| {
            TranslateError::Config("provider.base_url must include a host".into())
        })?;
        let host_without_brackets = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(host);
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host_without_brackets
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        match url.scheme() {
            "https" => {}
            "http" if allow_loopback_http && loopback => {}
            "http" if loopback => {
                return Err(TranslateError::Config(
                    "provider.base_url permits loopback HTTP only for local provider profiles"
                        .into(),
                ));
            }
            "http" => {
                return Err(TranslateError::Config(
                    "provider.base_url must use HTTPS for remote hosts".into(),
                ));
            }
            scheme => {
                return Err(TranslateError::Config(format!(
                    "provider.base_url must use HTTP or HTTPS; got {scheme}"
                )));
            }
        }

        if !url.path().ends_with('/') {
            let path = format!("{}/", url.path());
            url.set_path(&path);
        }
        Ok(Self { url })
    }

    pub fn request_url(&self, relative_path: &str) -> reqwest::Url {
        self.url
            .join(relative_path.trim_start_matches('/'))
            .expect("provider request paths are valid URL path segments")
    }

    /// The full origin — scheme, host and non-default port
    /// ("https://api.anthropic.com", "http://localhost:11434"). Held work
    /// records it, so a retry can state an origin change exactly.
    pub fn origin_full(&self) -> String {
        self.url.origin().ascii_serialization()
    }

    /// Origin for display: the host, plus the port when it isn't the
    /// scheme's default ("api.anthropic.com", "localhost:11434").
    pub fn origin_display(&self) -> String {
        let host = self.url.host_str().unwrap_or_default();
        match self.url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }
    }

    /// Whether this is `provider_kind`'s default origin.
    pub fn is_provider_default(&self, provider_kind: &str) -> bool {
        crate::llm::profiles::provider_profile(provider_kind)
            .ok()
            .and_then(|p| Self::parse(p.default_base_url, p.allow_loopback_http).ok())
            .is_some_and(|default| default.same_origin(self))
    }

    /// The origin as shown wherever a destination is disclosed: host-only
    /// for the provider's own default origin ("api.anthropic.com"), the
    /// canonical full origin with scheme for anything else
    /// ("http://localhost:11434" vs "https://localhost:11434" — different
    /// transports for the user's text and key).
    pub fn origin_label(&self, provider_kind: &str) -> String {
        if self.is_provider_default(provider_kind) {
            self.origin_display()
        } else {
            self.origin_full()
        }
    }

    /// Whether the host is `localhost` or a loopback IP.
    pub fn is_loopback(&self) -> bool {
        let host = self.url.host_str().unwrap_or_default();
        let bare = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        host.eq_ignore_ascii_case("localhost")
            || bare
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    }

    pub fn same_origin(&self, other: &Self) -> bool {
        self.url.scheme() == other.url.scheme()
            && self.url.host_str().map(str::to_ascii_lowercase)
                == other.url.host_str().map(str::to_ascii_lowercase)
            && self.url.port_or_known_default() == other.url.port_or_known_default()
    }
}

/// Which connection a credential belongs to: provider kind, normalized
/// base URL (not just its origin — two tenants on one gateway differ by
/// path), and where the key is read from (storage + account / variable /
/// file). A typed key, or a 401 repair, is valid only for the connection
/// it was entered for or failed on; any mismatch means it is not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct ConnectionId {
    pub provider: String,
    pub base_url: String,
    pub storage: String,
    pub credential: String,
}

impl ConnectionId {
    /// `storage` is passed separately so an editor can bind a draft to the
    /// storage it shows before that is written into the config.
    pub fn new(provider: &ProviderConfig, storage: &str) -> Self {
        let raw = provider.base_url.trim();
        let base_url = reqwest::Url::parse(raw)
            .map(|url| url.as_str().trim_end_matches('/').to_string())
            .unwrap_or_else(|_| raw.trim_end_matches('/').to_string());
        let key = &provider.api_key;
        let credential = match storage {
            "keychain" => format!("{}/{}", key.service.trim(), key.account.trim()),
            "file" => key.path.trim().to_string(),
            _ => key.env_var.trim().to_string(),
        };
        Self {
            provider: provider.kind.trim().to_string(),
            base_url,
            storage: storage.to_string(),
            credential,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub provider: ProviderConfig,
    pub languages: LanguagesConfig,
    pub hotkey: HotkeyConfig,
    pub ui: UiConfig,
    pub glossary: GlossaryConfig,
    pub templates: TemplatesConfig,
    pub history: HistoryConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    /// One of: "anthropic", "openai", "gemini", "ollama", "deepseek".
    /// gemini, ollama, and deepseek route through the OpenAI-compatible provider.
    #[serde(rename = "type")]
    pub kind: String,
    pub model: String,
    pub base_url: String,
    pub timeout_seconds: u64,
    pub api_key: ApiKeyConfig,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        let profile = crate::llm::profiles::provider_profile("anthropic")
            .expect("anthropic provider profile");
        Self {
            kind: profile.id.into(),
            model: profile.default_model.into(),
            base_url: profile.default_base_url.into(),
            timeout_seconds: 30,
            api_key: ApiKeyConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiKeyConfig {
    /// "keychain" | "env" | "file" | "prompt". M1 only honored "env"; M6
    /// added "keychain"; M8 added "file" as the macOS dev fallback when
    /// the OS keychain silently fails to persist writes.
    pub source: String,
    pub service: String,
    pub account: String,
    pub env_var: String,
    /// Path to the keyfile when `source = "file"`. Empty by default;
    /// the setup wizard fills this in with `<config_dir>/api-key-<provider>` when
    /// the keychain readback fails and the file fallback engages.
    #[serde(default)]
    pub path: String,
}

impl Default for ApiKeyConfig {
    fn default() -> Self {
        let profile = crate::llm::profiles::provider_profile("anthropic")
            .expect("anthropic provider profile");
        Self {
            source: "env".into(),
            service: "clipboard-translator".into(),
            account: profile.account.into(),
            env_var: profile.env_var.into(),
            path: String::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct LanguagesConfig {
    pub slot_1: LanguageSlot,
    pub slot_2: LanguageSlot,
    pub slot_3: LanguageSlot,
    pub slot_4: LanguageSlot,
    pub slot_5: LanguageSlot,
}

impl Default for LanguagesConfig {
    fn default() -> Self {
        Self {
            slot_1: LanguageSlot {
                label: "English".into(),
                code: "en".into(),
            },
            slot_2: LanguageSlot {
                label: "Deutsch".into(),
                code: "de".into(),
            },
            slot_3: LanguageSlot {
                label: "Deutsch (formell)".into(),
                code: "de".into(),
            },
            slot_4: LanguageSlot {
                label: "Türkçe".into(),
                code: "tr".into(),
            },
            slot_5: LanguageSlot {
                label: "Türkçe (resmî)".into(),
                code: "tr".into(),
            },
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct LanguageSlot {
    pub label: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HotkeyConfig {
    /// "cmd" → Cmd on macOS, Ctrl on Linux/Windows. "ctrl" → Ctrl on every OS.
    /// "alt" / "super" allowed but unmapped (passthrough).
    pub modifier: String,
    /// Adds Option/Alt to the configured base modifier.
    pub option: bool,
    pub shift: bool,
    /// Key name accepted by `global-hotkey::hotkey::Code`. Single uppercase letter
    /// like "T" maps to `Code::KeyT`.
    pub key: String,
    pub enabled: bool,
    /// Second hotkey for the history viewer (M5). Independent of the
    /// prompt hotkey above. Set `enabled = false` to skip registration.
    pub history: HistoryHotkeyConfig,
    /// Dedicated hotkey for translating the current selected text. Unlike
    /// the prompt hotkey, this copies the selection first and does not fall
    /// back to existing clipboard contents.
    pub selection: SelectionHotkeyConfig,
    /// Dedicated hotkey for translating the current selected text and replacing it inline.
    pub replace: ReplaceHotkeyConfig,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            modifier: "cmd".into(),
            option: true,
            shift: false,
            key: "T".into(),
            enabled: true,
            history: HistoryHotkeyConfig::default(),
            selection: SelectionHotkeyConfig::default(),
            replace: ReplaceHotkeyConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryHotkeyConfig {
    pub modifier: String,
    pub option: bool,
    pub shift: bool,
    pub key: String,
    pub enabled: bool,
}

impl Default for HistoryHotkeyConfig {
    fn default() -> Self {
        Self {
            modifier: "cmd".into(),
            option: true,
            shift: false,
            key: "H".into(),
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SelectionHotkeyConfig {
    pub modifier: String,
    pub option: bool,
    pub shift: bool,
    pub key: String,
    pub enabled: bool,
    pub copy_delay_ms: u64,
}

impl Default for SelectionHotkeyConfig {
    fn default() -> Self {
        Self {
            modifier: "cmd".into(),
            option: true,
            shift: false,
            key: "Y".into(),
            enabled: true,
            copy_delay_ms: 80,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReplaceHotkeyConfig {
    pub modifier: String,
    pub option: bool,
    pub shift: bool,
    pub key: String,
    pub enabled: bool,
    pub copy_delay_ms: u64,
    pub default_slot: u8,
}

impl Default for ReplaceHotkeyConfig {
    fn default() -> Self {
        Self {
            modifier: "super".into(),
            option: true,
            shift: false,
            key: "U".into(),
            enabled: true,
            copy_delay_ms: 80,
            default_slot: 1,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiConfig {
    /// "normal" or "compact". Drives prompt window width (520 vs 460).
    pub density: String,
    pub show_preview: bool,
    /// Above this character count, dispatch shows a confirm modal before
    /// sending the clipboard to the API. Spec §6 default is 2000.
    pub confirm_size_threshold: usize,
    /// "system" (follow the OS appearance), "dark" or "light". Unknown
    /// values follow the OS (see `ui::theme::ThemePref::from_config`).
    pub theme: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            density: "normal".into(),
            show_preview: true,
            confirm_size_threshold: 2000,
            theme: "system".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct GlossaryConfig {
    /// When false, the glossary loader is bypassed entirely and
    /// `{{ glossary_block }}` always renders empty.
    pub enabled: bool,
    /// Path to the glossary TOML file, relative to the config dir.
    pub file: String,
    /// Whether term matching against source text is case-sensitive.
    /// Default false (case-insensitive); spec §6 default.
    pub case_sensitive: bool,
    /// One of "auto", "word_boundary", "substring". Spec §5.4. The
    /// glossary parser validates this value at load; arbitrary strings
    /// fall back to "auto" with a warn log.
    pub matching: String,
}

impl Default for GlossaryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            file: "glossary.toml".into(),
            case_sensitive: false,
            matching: "auto".into(),
        }
    }
}

/// Path (relative to config dir) for an override file. `None` or
/// `Some("")` means "use built-in for this action". Default values
/// point at the conventional `templates/<action>.j2` paths; the
/// override loader treats those as opt-in (file must exist).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TemplatesConfig {
    pub translate: Option<String>,
    pub fix_grammar: Option<String>,
    pub rewrite: Option<String>,
    pub custom: Option<String>,
}

impl Default for TemplatesConfig {
    fn default() -> Self {
        Self {
            translate: Some("templates/translate.j2".into()),
            fix_grammar: Some("templates/fix_grammar.j2".into()),
            rewrite: Some("templates/rewrite.j2".into()),
            custom: Some("templates/custom.j2".into()),
        }
    }
}

/// `[history]` block per spec §6 + §7. M5 wires this into the
/// `History` opener and the per-translation insert path.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryConfig {
    /// When false, history is fully disabled — the SQLite file is
    /// neither opened at startup nor written to. The viewer hotkey
    /// still registers but the viewer shows an empty list.
    pub enabled: bool,
    /// Maximum entries retained. Older rows are pruned at insert time.
    pub max_entries: usize,
    /// When false, source/result columns are NULL (metadata-only row).
    /// Useful for high-sensitivity environments per spec §9.
    pub store_text: bool,
    /// Whether the "Clear all" action requires a confirmation modal.
    /// Default true; setting false makes Shift+Del immediately destructive.
    pub confirm_clear: bool,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_entries: 100,
            store_text: true,
            confirm_clear: true,
        }
    }
}

impl Config {
    /// Load config from `path`. If `path` doesn't exist, return defaults.
    /// Returns an error only on read errors or malformed TOML.
    pub fn load(path: &Path) -> Result<Self, TranslateError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let contents = std::fs::read_to_string(path)
            .map_err(|e| TranslateError::Config(format!("reading {}: {e}", path.display())))?;
        Self::from_toml_str(&contents, path)
    }

    /// Parse, normalize and validate config text exactly as [`Self::load`]
    /// does; `path` only labels errors. Used by editors that read the
    /// bytes themselves so the baseline matches what they parsed.
    pub fn from_toml_str(contents: &str, path: &Path) -> Result<Self, TranslateError> {
        let mut cfg: Self = toml::from_str(contents)
            .map_err(|e| TranslateError::Config(format!("parsing {}: {e}", path.display())))?;
        let present = ProviderFieldsPresent::scan(contents);
        cfg.normalize(&present);
        cfg.validate()?;
        Ok(cfg)
    }

    /// Reject configs the rest of the app can't honor. Called by `load`
    /// after parsing, and by the settings editor before it commits an
    /// edited config to disk — the GUI must fail the same way the file
    /// loader would, or a save could produce a config that won't load.
    pub fn validate(&self) -> Result<(), TranslateError> {
        self.provider_endpoint()?;

        match self.provider.api_key.source.as_str() {
            "keychain" | "env" | "prompt" | "file" => {}
            other => {
                return Err(TranslateError::Config(format!(
                    "provider.api_key.source must be keychain, env, file, or prompt; got {other}"
                )));
            }
        }

        match self.glossary.matching.as_str() {
            "auto" | "word_boundary" | "substring" => {}
            other => {
                return Err(TranslateError::Config(format!(
                    "glossary.matching must be auto, word_boundary, or substring; got {other}"
                )));
            }
        }

        if self.history.max_entries == 0 {
            return Err(TranslateError::Config(
                "history.max_entries must be greater than zero".into(),
            ));
        }

        Ok(())
    }

    /// The one gate every commit of an edited config passes — Settings'
    /// Save, Overwrite and "Replace with these settings", and the setup
    /// wizard (all through `ConfigCommitter::commit`): everything
    /// [`Self::validate`] checks, plus the Settings form's hotkey rules,
    /// so no path can write a binding the next launch can't register.
    ///
    /// Loading stays lenient about hotkeys (a hand-edited bad binding is
    /// disabled with a warning at launch rather than refusing to start).
    pub fn validate_for_commit(&self) -> Result<(), TranslateError> {
        self.validate()?;
        let problems: Vec<String> = hotkey_conflicts(self)
            .into_iter()
            .chain(unsupported_hotkey_keys(self))
            .collect();
        if !problems.is_empty() {
            return Err(TranslateError::Config(format!(
                "shortcuts can't be saved: {}",
                problems.join("; ")
            )));
        }
        Ok(())
    }

    pub fn provider_endpoint(&self) -> Result<ProviderEndpoint, TranslateError> {
        let profile = crate::llm::profiles::provider_profile(&self.provider.kind)?;
        ProviderEndpoint::parse(&self.provider.base_url, profile.allow_loopback_http)
    }

    /// The connection a credential belongs to (see [`ConnectionId`]).
    pub fn connection_id(&self) -> ConnectionId {
        ConnectionId::new(&self.provider, &self.provider.api_key.source)
    }

    /// Fill provider fields the file leaves out with the defaults of the
    /// file's own provider `type`.
    ///
    /// Values the file states explicitly are never replaced — including a
    /// `model` that was once a shipped default: Setup may have verified
    /// exactly that model against a gateway, so swapping in a newer
    /// default on load could break the next request. Migration
    /// note: before 0.2 a `base_url`, `model` or `api_key.account` that
    /// equalled *another* provider's default was silently rewritten to
    /// this provider's default. That also rewrote deliberate choices
    /// (the OpenAI-compatible adapter pointed at DeepSeek's endpoint
    /// came back as api.openai.com and sent the DeepSeek key there), so
    /// explicit values are now kept; a stale endpoint left behind by a
    /// hand-edited `type` either fails validation or must be fixed by
    /// the user — never redirected to a host they did not name.
    fn normalize(&mut self, present: &ProviderFieldsPresent) {
        let kind = self.provider.kind.as_str();
        let Ok(profile) = crate::llm::profiles::provider_profile(kind) else {
            return;
        };
        if !present.model {
            self.provider.model = profile.default_model.to_string();
        }
        if !present.base_url {
            self.provider.base_url = profile.default_base_url.to_string();
        }
        if !present.account {
            self.provider.api_key.account = profile.account.to_string();
        }
        if !present.env_var {
            self.provider.api_key.env_var = profile.env_var.to_string();
        }

        if present.legacy_language_defaults {
            self.migrate_legacy_languages();
        }
    }

    /// One-time migration of the pre-3c08cfb three-slot defaults
    /// (English/en, Deutsch/de, Türkçe/tr — and no `slot_4`/`slot_5`,
    /// which is what marks the file as written by that version): slot 3
    /// becomes the current default; Türkçe moves to the new slot 4 default.
    ///
    /// It runs only when the file's whole `[languages]` table is exactly
    /// that legacy set (`ProviderFieldsPresent::scan`). Any file written
    /// since carries all five slots, so a slot the user set to
    /// Türkçe/tr is never rewritten on a later load.
    fn migrate_legacy_languages(&mut self) {
        self.languages.slot_3 = LanguagesConfig::default().slot_3;
    }

    /// Look up a target-language label by ISO code from configured slots.
    /// Returns `UnsupportedLanguage(code)` if no slot matches.
    pub fn label_for_code(&self, code: &str) -> Result<&str, TranslateError> {
        for slot in [
            &self.languages.slot_1,
            &self.languages.slot_2,
            &self.languages.slot_3,
            &self.languages.slot_4,
            &self.languages.slot_5,
        ] {
            if slot.code == code {
                return Ok(&slot.label);
            }
        }
        Err(TranslateError::UnsupportedLanguage(code.to_string()))
    }

    /// Persist the `[provider]` and `[provider.api_key]` sections
    /// back to disk. Used by the setup wizard's Save-and-start path.
    /// Conservatively rewrites the entire file — the existing toml
    /// crate doesn't support in-place section replacement, and
    /// config.toml is small. Other sections are preserved (we
    /// re-serialize the full Config).
    pub fn persist(&self, path: &Path) -> Result<(), TranslateError> {
        use crate::config_commit::AtomicConfigStore;
        crate::config_commit::DiskAtomicConfig::new(path).replace(self)
    }
}

/// Which provider fields a config file states explicitly. Absent fields
/// take the defaults of the file's own provider `type`; present ones are
/// the user's choice and are kept verbatim.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ProviderFieldsPresent {
    model: bool,
    base_url: bool,
    account: bool,
    env_var: bool,
    /// `[languages]` is exactly the pre-3c08cfb default table (three
    /// slots: English/en, Deutsch/de, Türkçe/tr).
    legacy_language_defaults: bool,
}

impl ProviderFieldsPresent {
    /// Only called after `contents` deserialized successfully.
    fn scan(contents: &str) -> Self {
        let Ok(table) = contents.parse::<toml::Table>() else {
            return Self::default();
        };
        let provider = table.get("provider").and_then(|v| v.as_table());
        let api_key = provider
            .and_then(|p| p.get("api_key"))
            .and_then(|v| v.as_table());
        let has = |t: Option<&toml::Table>, k: &str| t.is_some_and(|t| t.contains_key(k));
        Self {
            model: has(provider, "model"),
            base_url: has(provider, "base_url"),
            account: has(api_key, "account"),
            env_var: has(api_key, "env_var"),
            legacy_language_defaults: table
                .get("languages")
                .and_then(|v| v.as_table())
                .is_some_and(is_legacy_language_table),
        }
    }
}

/// The exact `[languages]` table the pre-3c08cfb app wrote by default.
fn is_legacy_language_table(languages: &toml::Table) -> bool {
    const LEGACY: [(&str, &str, &str); 3] = [
        ("slot_1", "English", "en"),
        ("slot_2", "Deutsch", "de"),
        ("slot_3", "Türkçe", "tr"),
    ];
    languages.len() == LEGACY.len()
        && LEGACY.iter().all(|(slot, label, code)| {
            languages
                .get(*slot)
                .and_then(|v| v.as_table())
                .is_some_and(|t| {
                    t.len() == 2
                        && t.get("label").and_then(|v| v.as_str()) == Some(*label)
                        && t.get("code").and_then(|v| v.as_str()) == Some(*code)
                })
        })
}

/// Logical hotkey modifier as authored by the user. Mapped to the
/// OS-appropriate physical modifier via `resolve_native()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    /// "cmd" → Meta on macOS, Ctrl on Linux/Windows.
    Cmd,
    /// "ctrl" → Ctrl on every OS.
    Ctrl,
    /// "alt" → Alt on every OS.
    Alt,
    /// "super" → Meta on every OS.
    Super,
}

/// Native modifier flag returned by `resolve_native()`. Mirrors
/// `global_hotkey::hotkey::Modifiers` shape so the main-loop conversion
/// is a one-liner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeModifier {
    Ctrl,
    Alt,
    Meta,
}

impl Modifier {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "cmd" => Some(Self::Cmd),
            "ctrl" | "control" => Some(Self::Ctrl),
            "alt" | "option" => Some(Self::Alt),
            "super" | "meta" | "win" => Some(Self::Super),
            _ => None,
        }
    }

    pub fn resolve_native(self) -> NativeModifier {
        match self {
            Self::Cmd => crate::platform::cmd_modifier(),
            Self::Ctrl => NativeModifier::Ctrl,
            Self::Alt => NativeModifier::Alt,
            Self::Super => NativeModifier::Meta,
        }
    }

    /// What the key is called in the UI. Outside macOS `cmd` is the Ctrl
    /// key, and is called that.
    pub fn display(self) -> &'static str {
        self.display_on(cfg!(target_os = "macos"))
    }

    fn display_on(self, mac: bool) -> &'static str {
        match self {
            Self::Cmd if mac => "Cmd",
            Self::Cmd | Self::Ctrl => "Ctrl",
            Self::Alt => "Alt",
            Self::Super => "Super",
        }
    }

    /// The values a shortcut's `modifier` can have, one for each key.
    pub fn choices() -> &'static [&'static str] {
        if cfg!(target_os = "macos") {
            &["cmd", "ctrl", "alt", "super"]
        } else {
            &["cmd", "alt", "super"]
        }
    }
}

/// What the key of a shortcut's `option` is called in the UI.
pub fn option_key_name() -> &'static str {
    option_key_name_on(cfg!(target_os = "macos"))
}

fn option_key_name_on(mac: bool) -> &'static str {
    if mac {
        "Option"
    } else {
        "Alt"
    }
}

/// Whether `key` names a hotkey the app can actually register.
///
/// `main.rs::letter_to_code` is the registration-side table and accepts
/// exactly `A`–`Z`. Keep the two in sync: the settings editor refuses to
/// save anything this rejects, so widening one without the other either
/// blocks a key that would work or — worse — lets a key through that
/// fails to bind at launch.
pub fn hotkey_key_is_supported(key: &str) -> bool {
    key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase()
}

/// Render a modifier/option/shift/key combination for UI display, with the
/// names the keys have on this system: "Cmd+Option+T" on macOS,
/// "Ctrl+Alt+T" elsewhere. An unparseable modifier renders as "?" so a
/// typo is visible rather than silently normalized.
pub fn hotkey_combo_display(modifier: &str, option: bool, shift: bool, key: &str) -> String {
    hotkey_combo_on(cfg!(target_os = "macos"), modifier, option, shift, key)
}

fn hotkey_combo_on(mac: bool, modifier: &str, option: bool, shift: bool, key: &str) -> String {
    let modifier = Modifier::parse(modifier).map_or("?", |m| m.display_on(mac));
    let mut parts = vec![modifier];
    let option_key = option_key_name_on(mac);
    if option && option_key != modifier {
        parts.push(option_key);
    }
    if shift {
        parts.push("Shift");
    }
    parts.push(key);
    parts.join("+")
}

/// The native key combination a binding registers as: the modifier
/// resolved for this OS (`Cmd` ≡ `Super` on macOS, `Cmd` ≡ `Ctrl`
/// elsewhere), Option/Shift folded in (`Alt` + Option is just Alt), and
/// the key upper-cased. Registration (`hotkeys::register_binding`) and
/// conflict detection both use it, so two labels that register as the
/// same keys are always caught as a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NativeCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub meta: bool,
    pub shift: bool,
    pub key: String,
}

pub fn native_combo_with(
    native: NativeModifier,
    option: bool,
    shift: bool,
    key: &str,
) -> NativeCombo {
    NativeCombo {
        ctrl: native == NativeModifier::Ctrl,
        alt: native == NativeModifier::Alt || option,
        meta: native == NativeModifier::Meta,
        shift,
        key: key.trim().to_ascii_uppercase(),
    }
}

/// An enabled shortcut and what it is called, for telling which ones use
/// the same keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedBinding {
    pub name: String,
    /// The combination, as [`hotkey_combo_display`] writes it.
    pub display: String,
    /// `None`: the modifier is unknown, so nothing is registered.
    pub native: Option<NativeCombo>,
}

impl NamedBinding {
    pub fn same_keys(&self, other: &Self) -> bool {
        match (&self.native, &other.native) {
            (Some(a), Some(b)) => a == b,
            _ => self.display.eq_ignore_ascii_case(&other.display),
        }
    }
}

/// Two shortcuts that resolve to the same keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyConflict {
    pub first: NamedBinding,
    pub second: NamedBinding,
}

impl std::fmt::Display for HotkeyConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { first, second } = self;
        write!(
            f,
            "{} and {} both use {}",
            first.name, second.name, first.display
        )?;
        if !first.display.eq_ignore_ascii_case(&second.display) {
            write!(f, " ({} is the same keys on this system)", second.display)?;
        }
        Ok(())
    }
}

/// Names of the shortcuts in `[hotkey]`, in the order of the Hotkeys page.
pub const HOTKEY_NAMES: [&str; 4] = ["Prompt window", "History", "Selection", "Replace"];

impl HotkeyConfig {
    /// The enabled shortcuts.
    pub fn bindings(&self) -> Vec<NamedBinding> {
        self.bindings_with(Modifier::resolve_native)
    }

    fn bindings_with(&self, resolve: impl Fn(Modifier) -> NativeModifier) -> Vec<NamedBinding> {
        let (h, s, r) = (&self.history, &self.selection, &self.replace);
        let all = [
            (
                self.enabled,
                &self.modifier,
                self.option,
                self.shift,
                &self.key,
            ),
            (h.enabled, &h.modifier, h.option, h.shift, &h.key),
            (s.enabled, &s.modifier, s.option, s.shift, &s.key),
            (r.enabled, &r.modifier, r.option, r.shift, &r.key),
        ];
        HOTKEY_NAMES
            .iter()
            .zip(all)
            .filter(|(_, (enabled, ..))| *enabled)
            .map(|(name, (_, modifier, option, shift, key))| NamedBinding {
                name: (*name).into(),
                display: hotkey_combo_display(modifier, option, shift, key),
                native: Modifier::parse(modifier)
                    .map(|m| native_combo_with(resolve(m), option, shift, key)),
            })
            .collect()
    }
}

/// Enabled hotkeys that resolve to the same physical combination.
/// Returned as human-readable pairs ("Prompt window and History both use
/// Cmd+Option+T"); the OS would otherwise silently refuse the second
/// registration at next launch.
pub fn hotkey_conflicts(cfg: &Config) -> Vec<String> {
    hotkey_conflicts_with(cfg, Modifier::resolve_native)
}

/// [`hotkey_conflicts`] with an explicit modifier resolution, so tests can
/// check every OS's mapping from one host.
pub fn hotkey_conflicts_with(
    cfg: &Config,
    resolve: impl Fn(Modifier) -> NativeModifier,
) -> Vec<String> {
    conflicting_pairs(&cfg.hotkey.bindings_with(resolve))
        .iter()
        .map(HotkeyConflict::to_string)
        .collect()
}

/// Every pair of `bindings` that uses the same keys.
pub fn conflicting_pairs(bindings: &[NamedBinding]) -> Vec<HotkeyConflict> {
    let mut pairs = Vec::new();
    for (i, first) in bindings.iter().enumerate() {
        for second in bindings[i + 1..].iter().filter(|b| b.same_keys(first)) {
            pairs.push(HotkeyConflict {
                first: first.clone(),
                second: second.clone(),
            });
        }
    }
    pairs
}

/// Hotkeys whose key name the app cannot register.
///
/// This is a hard Save blocker, not a warning: an unregisterable *prompt*
/// key aborts the next launch outright (`main.rs` treats it as fatal
/// before it even checks `enabled`), which would leave the user with no
/// window and no tray icon to fix it from.
pub fn unsupported_hotkey_keys(cfg: &Config) -> Vec<String> {
    let h = &cfg.hotkey;
    let keys = [&h.key, &h.history.key, &h.selection.key, &h.replace.key];
    let modifiers = [
        &h.modifier,
        &h.history.modifier,
        &h.selection.modifier,
        &h.replace.modifier,
    ];
    let named = |values| HOTKEY_NAMES.into_iter().zip::<[&String; 4]>(values);
    named(keys)
        .filter(|(_, key)| !hotkey_key_is_supported(key))
        .map(|(name, key)| format!("{name} key \"{key}\" is not a single letter A–Z"))
        .chain(
            named(modifiers)
                .filter(|(_, m)| Modifier::parse(m).is_none())
                .map(|(name, m)| {
                    format!("{name} modifier \"{m}\" is not one of cmd, ctrl, alt or super")
                }),
        )
        .collect()
}

impl Config {
    /// Render the configured hotkey for UI display ([`hotkey_combo_display`]).
    /// Returns "(disabled)" if `[hotkey].enabled = false`.
    pub fn hotkey_display(&self) -> String {
        if !self.hotkey.enabled {
            return "(disabled)".to_string();
        }
        hotkey_combo_display(
            &self.hotkey.modifier,
            self.hotkey.option,
            self.hotkey.shift,
            &self.hotkey.key,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use tempfile::NamedTempFile;

    use super::*;

    #[test]
    fn missing_file_returns_defaults() {
        let path = std::path::PathBuf::from("/tmp/clipt9n-nonexistent-config-12345.toml");
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.provider.kind, "anthropic");
        assert_eq!(cfg.provider.model, "claude-haiku-5-5");
        assert_eq!(cfg.languages.slot_1.code, "en");
        assert_eq!(cfg.languages.slot_2.label, "Deutsch");
    }

    #[test]
    fn loads_full_config() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[provider]
type = "openai"
model = "gpt-5"
base_url = "https://api.openai.com/v1"
timeout_seconds = 45

[provider.api_key]
source = "env"
env_var = "OPENAI_API_KEY"

[languages.slot_1]
label = "Français"
code = "fr"
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.provider.kind, "openai");
        assert_eq!(cfg.provider.model, "gpt-5");
        assert_eq!(cfg.provider.timeout_seconds, 45);
        assert_eq!(cfg.provider.api_key.env_var, "OPENAI_API_KEY");
        assert_eq!(cfg.languages.slot_1.label, "Français");
        // Other slots default
        assert_eq!(cfg.languages.slot_2.code, "de");
    }

    #[test]
    fn malformed_toml_returns_config_error() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "this is not valid TOML [[[").unwrap();
        let err = Config::load(f.path()).unwrap_err();
        match err {
            TranslateError::Config(msg) => assert!(msg.contains("parsing")),
            other => panic!("expected Config error, got {other:?}"),
        }
    }

    #[test]
    fn label_for_code_resolves_default_slots() {
        let cfg = Config::default();
        assert_eq!(cfg.label_for_code("en").unwrap(), "English");
        assert_eq!(cfg.label_for_code("de").unwrap(), "Deutsch");
        assert_eq!(cfg.label_for_code("tr").unwrap(), "Türkçe");
    }

    #[test]
    fn default_hotkey_is_cmd_option_t() {
        let cfg = Config::default();
        assert_eq!(cfg.hotkey.modifier, "cmd");
        assert!(!cfg.hotkey.shift);
        assert!(cfg.hotkey.option);
        assert_eq!(cfg.hotkey.key, "T");
        assert!(cfg.hotkey.enabled);
    }

    #[test]
    fn default_ui_density_is_normal() {
        let cfg = Config::default();
        assert_eq!(cfg.ui.density, "normal");
        assert!(cfg.ui.show_preview);
    }

    #[test]
    fn default_confirm_size_threshold_is_2000() {
        let cfg = Config::default();
        assert_eq!(cfg.ui.confirm_size_threshold, 2000);
    }

    #[test]
    fn loads_confirm_size_threshold_override() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[ui]
confirm_size_threshold = 5000
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.ui.confirm_size_threshold, 5000);
        assert_eq!(
            cfg.ui.theme, "system",
            "absent theme key defaults to system"
        );
    }

    #[test]
    fn loads_hotkey_override() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[hotkey]
modifier = "ctrl"
shift = false
key = "Y"
enabled = true
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.hotkey.modifier, "ctrl");
        assert!(!cfg.hotkey.shift);
        assert_eq!(cfg.hotkey.key, "Y");
    }

    #[test]
    fn supported_hotkey_keys_are_single_uppercase_letters() {
        assert!(hotkey_key_is_supported("T"));
        assert!(hotkey_key_is_supported("Z"));
        // Everything `letter_to_code` has no arm for. "F5" and "Space"
        // are the tempting ones — a config carrying either aborts the
        // launch, so the editor must never write them.
        for bad in ["", "t", "F5", "Space", "TT", "1", "Ü"] {
            assert!(!hotkey_key_is_supported(bad), "should reject {bad:?}");
        }
    }

    #[test]
    fn a_shortcut_is_shown_with_the_names_of_the_keys_on_this_system() {
        let own = |mac, option| if mac { "Cmd+Option+T" } else { option };
        let default = Config::default().hotkey_display();
        assert_eq!(default, own(cfg!(target_os = "macos"), "Ctrl+Alt+T"));

        let on = |mac, modifier, option| hotkey_combo_on(mac, modifier, option, true, "K");
        assert_eq!(on(true, "cmd", true), "Cmd+Option+Shift+K");
        assert_eq!(on(true, "ctrl", true), "Ctrl+Option+Shift+K");
        assert_eq!(on(false, "cmd", true), "Ctrl+Alt+Shift+K");
        assert_eq!(on(false, "ctrl", true), "Ctrl+Alt+Shift+K");
        assert_eq!(on(false, "alt", true), "Alt+Shift+K", "one key, named once");
        assert_eq!(on(false, "super", false), "Super+Shift+K");
        assert_eq!(on(false, "hyper", true), "?+Alt+Shift+K");
    }

    /// Each key can be chosen once, and has a name of its own.
    #[test]
    fn no_modifier_is_offered_under_two_names() {
        let names: Vec<_> = Modifier::choices()
            .iter()
            .map(|m| Modifier::parse(m).unwrap().display())
            .collect();
        let mut once = names.clone();
        once.dedup();
        assert_eq!(names, once);
        for m in [
            Modifier::Cmd,
            Modifier::Ctrl,
            Modifier::Alt,
            Modifier::Super,
        ] {
            assert!(names.contains(&m.display()), "{m:?}");
        }
    }

    #[test]
    fn hotkey_display_no_shift() {
        let mut cfg = Config::default();
        cfg.hotkey.shift = false;
        cfg.hotkey.option = false;
        cfg.hotkey.modifier = "ctrl".into();
        cfg.hotkey.key = "Y".into();
        assert_eq!(cfg.hotkey_display(), "Ctrl+Y");
    }

    #[test]
    fn resolve_modifier_returns_native_for_cmd() {
        use crate::config::Modifier;
        let resolved = Modifier::Cmd.resolve_native();
        assert_eq!(resolved, crate::platform::cmd_modifier());
    }

    #[test]
    fn label_for_unknown_code_returns_unsupported_error() {
        let cfg = Config::default();
        let err = cfg.label_for_code("fr").unwrap_err();
        match err {
            TranslateError::UnsupportedLanguage(code) => assert_eq!(code, "fr"),
            other => panic!("expected UnsupportedLanguage, got {other:?}"),
        }
    }

    #[test]
    fn default_glossary_is_enabled_with_default_path() {
        let cfg = Config::default();
        assert!(cfg.glossary.enabled);
        assert_eq!(cfg.glossary.file, "glossary.toml");
        assert!(!cfg.glossary.case_sensitive);
        assert_eq!(cfg.glossary.matching, "auto");
    }

    #[test]
    fn loads_glossary_overrides() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[glossary]
enabled = false
file = "my-glossary.toml"
case_sensitive = true
matching = "word_boundary"
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert!(!cfg.glossary.enabled);
        assert_eq!(cfg.glossary.file, "my-glossary.toml");
        assert!(cfg.glossary.case_sensitive);
        assert_eq!(cfg.glossary.matching, "word_boundary");
    }

    #[test]
    fn default_template_paths_point_at_templates_dir() {
        let cfg = Config::default();
        assert_eq!(
            cfg.templates.translate.as_deref(),
            Some("templates/translate.j2")
        );
        assert_eq!(
            cfg.templates.fix_grammar.as_deref(),
            Some("templates/fix_grammar.j2")
        );
        assert_eq!(
            cfg.templates.rewrite.as_deref(),
            Some("templates/rewrite.j2")
        );
        assert_eq!(cfg.templates.custom.as_deref(), Some("templates/custom.j2"));
    }

    #[test]
    fn loads_template_overrides() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[templates]
translate = "alt/translate.j2"
custom = ""
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.templates.translate.as_deref(), Some("alt/translate.j2"));
        // Empty string is preserved as Some("") — Task 6 treats it as "use built-in".
        assert_eq!(cfg.templates.custom.as_deref(), Some(""));
        // Other templates default to their conventional paths.
        assert_eq!(
            cfg.templates.fix_grammar.as_deref(),
            Some("templates/fix_grammar.j2")
        );
    }

    #[test]
    fn default_history_section() {
        let cfg = Config::default();
        assert!(cfg.history.enabled);
        assert_eq!(cfg.history.max_entries, 100);
        assert!(cfg.history.store_text);
        assert!(cfg.history.confirm_clear);
    }

    #[test]
    fn loads_history_overrides() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[history]
enabled = false
max_entries = 25
store_text = false
confirm_clear = false
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert!(!cfg.history.enabled);
        assert_eq!(cfg.history.max_entries, 25);
        assert!(!cfg.history.store_text);
        assert!(!cfg.history.confirm_clear);
    }

    #[test]
    fn default_history_hotkey_is_cmd_option_h() {
        let cfg = Config::default();
        assert_eq!(cfg.hotkey.history.modifier, "cmd");
        assert!(!cfg.hotkey.history.shift);
        assert!(cfg.hotkey.history.option);
        assert_eq!(cfg.hotkey.history.key, "H");
        assert!(cfg.hotkey.history.enabled);
    }

    #[test]
    fn loads_history_hotkey_disabled() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[hotkey.history]
enabled = false
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert!(!cfg.hotkey.history.enabled);
        // Defaults preserved for the rest:
        assert_eq!(cfg.hotkey.history.key, "H");
    }

    #[test]
    fn loads_history_hotkey_custom_key() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[hotkey.history]
modifier = "ctrl"
shift = false
key = "L"
enabled = true
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.hotkey.history.modifier, "ctrl");
        assert!(!cfg.hotkey.history.shift);
        assert_eq!(cfg.hotkey.history.key, "L");
        assert!(cfg.hotkey.history.enabled);
    }

    #[test]
    fn default_selection_hotkey_is_cmd_option_y() {
        let cfg = Config::default();
        assert_eq!(cfg.hotkey.selection.modifier, "cmd");
        assert!(!cfg.hotkey.selection.shift);
        assert!(cfg.hotkey.selection.option);
        assert_eq!(cfg.hotkey.selection.key, "Y");
        assert!(cfg.hotkey.selection.enabled);
        assert_eq!(cfg.hotkey.selection.copy_delay_ms, 80);
    }

    #[test]
    fn loads_selection_hotkey_override() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[hotkey.selection]
modifier = "ctrl"
shift = false
key = "K"
enabled = false
copy_delay_ms = 150
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.hotkey.selection.modifier, "ctrl");
        assert!(!cfg.hotkey.selection.shift);
        assert_eq!(cfg.hotkey.selection.key, "K");
        assert!(!cfg.hotkey.selection.enabled);
        assert_eq!(cfg.hotkey.selection.copy_delay_ms, 150);
    }

    #[test]
    fn default_replace_hotkey_is_super_option_u() {
        let cfg = Config::default();
        assert_eq!(cfg.hotkey.replace.modifier, "super");
        assert!(!cfg.hotkey.replace.shift);
        assert!(cfg.hotkey.replace.option);
        assert_eq!(cfg.hotkey.replace.key, "U");
        assert!(cfg.hotkey.replace.enabled);
        assert_eq!(cfg.hotkey.replace.copy_delay_ms, 80);
        assert_eq!(cfg.hotkey.replace.default_slot, 1);
    }

    #[test]
    fn loads_replace_hotkey_override() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            r#"
[hotkey.replace]
modifier = "ctrl"
shift = true
key = "N"
enabled = false
copy_delay_ms = 120
default_slot = 3
"#
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.hotkey.replace.modifier, "ctrl");
        assert!(cfg.hotkey.replace.shift);
        assert_eq!(cfg.hotkey.replace.key, "N");
        assert!(!cfg.hotkey.replace.enabled);
        assert_eq!(cfg.hotkey.replace.copy_delay_ms, 120);
        assert_eq!(cfg.hotkey.replace.default_slot, 3);
    }

    #[test]
    fn invalid_glossary_matching_is_config_error() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "[glossary]\nmatching = \"regex\"\n").unwrap();
        let err = Config::load(f.path()).unwrap_err();
        match err {
            TranslateError::Config(msg) => {
                assert!(msg.contains("glossary.matching"), "msg: {msg}");
            }
            other => panic!("expected Config error, got {other:?}"),
        }
    }

    #[test]
    fn invalid_api_key_source_is_config_error() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "[provider.api_key]\nsource = \"plaintext\"\n").unwrap();
        let err = Config::load(f.path()).unwrap_err();
        match err {
            TranslateError::Config(msg) => {
                assert!(msg.contains("provider.api_key.source"), "msg: {msg}");
            }
            other => panic!("expected Config error, got {other:?}"),
        }
    }

    #[test]
    fn file_api_key_source_is_accepted() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(
            f,
            "[provider.api_key]\nsource = \"file\"\npath = \"/tmp/x\"\n"
        )
        .unwrap();
        let cfg = Config::load(f.path()).unwrap();
        assert_eq!(cfg.provider.api_key.source, "file");
        assert_eq!(cfg.provider.api_key.path, "/tmp/x");
    }

    #[test]
    fn zero_history_max_entries_is_config_error() {
        let mut f = NamedTempFile::new().unwrap();
        writeln!(f, "[history]\nmax_entries = 0\n").unwrap();
        let err = Config::load(f.path()).unwrap_err();
        match err {
            TranslateError::Config(msg) => {
                assert!(msg.contains("history.max_entries"), "msg: {msg}");
            }
            other => panic!("expected Config error, got {other:?}"),
        }
    }

    #[test]
    fn full_config_round_trips_every_section() {
        let mut cfg = Config::default();
        cfg.provider.kind = "gemini".into();
        cfg.provider.api_key.source = "keychain".into();
        cfg.hotkey.history.enabled = false;
        cfg.hotkey.selection.key = "K".into();
        cfg.glossary.matching = "substring".into();
        cfg.history.store_text = false;
        // Windows doesn't replace a file that is held open.
        let path = NamedTempFile::new().unwrap().into_temp_path();
        cfg.persist(&path).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.provider.kind, "gemini");
        assert_eq!(loaded.provider.api_key.source, "keychain");
        assert!(!loaded.hotkey.history.enabled);
        assert_eq!(loaded.hotkey.selection.key, "K");
        assert_eq!(loaded.glossary.matching, "substring");
        assert!(!loaded.history.store_text);
    }

    #[test]
    fn load_keeps_explicit_loopback_url_instead_of_redirecting_to_openai() {
        // A hand-edited `type` that leaves Ollama's URL behind used to be
        // rewritten to api.openai.com. Explicit endpoints are now kept, so
        // this fails validation loudly instead of silently changing host.
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            r#"
[provider]
type = "openai"
model = "llama3.2"
base_url = "http://localhost:11434/v1"

[provider.api_key]
account = "ollama"
"#
        )
        .unwrap();

        let err = Config::load(file.path()).unwrap_err();
        assert!(
            err.to_string().contains("local provider profiles"),
            "error: {err}"
        );
    }

    /// Review round 6: config validation accepted (and round-tripped) a
    /// Prompt key `F2` that the Settings form rejects, so the conflict
    /// banner's Replace persisted it. Commit validation now applies the
    /// form's rules; loading stays lenient.
    #[test]
    fn commit_validation_rejects_bindings_the_form_rejects() {
        let mut cfg = Config::default();
        cfg.hotkey.key = "F2".into();
        cfg.validate().expect("loading stays lenient");
        let err = cfg.validate_for_commit().unwrap_err().to_string();
        assert!(err.contains("Prompt window key \"F2\""), "{err}");

        let mut cfg = Config::default();
        cfg.hotkey.history.key = cfg.hotkey.key.clone();
        cfg.hotkey.history.modifier = cfg.hotkey.modifier.clone();
        cfg.hotkey.history.option = cfg.hotkey.option;
        cfg.hotkey.history.shift = cfg.hotkey.shift;
        cfg.hotkey.history.enabled = true;
        let err = cfg.validate_for_commit().unwrap_err().to_string();
        assert!(err.contains("Prompt window and History both use"), "{err}");

        let mut cfg = Config::default();
        cfg.hotkey.replace.modifier = "hyper".into();
        let err = cfg.validate_for_commit().unwrap_err().to_string();
        assert!(err.contains("Replace modifier"), "{err}");

        Config::default().validate_for_commit().unwrap();
    }

    #[test]
    fn explicit_provider_endpoint_survives_round_trip() {
        // Review round 6: the OpenAI-compatible adapter pointed at
        // DeepSeek's exact default URL came back as api.openai.com after
        // a save/load round-trip, sending the DeepSeek key there.
        let mut cfg = Config::default();
        cfg.provider.kind = "openai".into();
        cfg.provider.base_url = "https://api.deepseek.com/v1".into();
        cfg.provider.model = "deepseek-flash".into();
        cfg.provider.api_key.account = "deepseek".into();
        cfg.provider.api_key.env_var = "DEEPSEEK_API_KEY".into();
        let text = toml::to_string(&cfg).unwrap();
        let loaded = Config::from_toml_str(&text, Path::new("config.toml")).unwrap();
        assert_eq!(loaded.provider.kind, "openai");
        assert_eq!(loaded.provider.base_url, "https://api.deepseek.com/v1");
        assert_eq!(loaded.provider.model, "deepseek-flash");
        assert_eq!(loaded.provider.api_key.account, "deepseek");
        assert_eq!(loaded.provider.api_key.env_var, "DEEPSEEK_API_KEY");
    }

    #[test]
    fn absent_provider_fields_take_the_files_own_provider_defaults() {
        let toml = r#"
[provider]
type = "deepseek"
"#;
        let cfg = Config::from_toml_str(toml, Path::new("config.toml")).unwrap();
        assert_eq!(cfg.provider.kind, "deepseek");
        assert_eq!(cfg.provider.model, "deepseek-flash");
        assert_eq!(cfg.provider.base_url, "https://api.deepseek.com/v1");
        assert_eq!(cfg.provider.api_key.account, "deepseek");
        assert_eq!(cfg.provider.api_key.env_var, "DEEPSEEK_API_KEY");
    }

    #[test]
    fn load_rejects_custom_loopback_http_for_openai() {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            r#"
[provider]
type = "openai"
base_url = "http://localhost:9999/custom"
"#
        )
        .unwrap();

        let err = Config::load(file.path()).unwrap_err();
        assert!(
            err.to_string().contains("local provider profiles"),
            "error: {err}"
        );
    }

    #[test]
    fn normalize_keeps_explicit_values_of_another_provider() {
        // Explicit values are the user's choice even when they equal
        // another provider's defaults; only absent fields are filled.
        let toml = r#"
[provider]
type = "deepseek"
model = "claude-haiku-5-5"
base_url = "https://api.anthropic.com/v1"
timeout_seconds = 30

[provider.api_key]
source = "file"
account = "anthropic"
"#;
        let mut cfg: Config = toml::from_str(toml).unwrap();
        cfg.normalize(&ProviderFieldsPresent::scan(toml));
        assert_eq!(cfg.provider.kind, "deepseek");
        assert_eq!(cfg.provider.model, "claude-haiku-5-5");
        assert_eq!(cfg.provider.base_url, "https://api.anthropic.com/v1");
        assert_eq!(cfg.provider.api_key.account, "anthropic");
        assert_eq!(cfg.provider.api_key.env_var, "DEEPSEEK_API_KEY");
    }

    #[test]
    fn explicit_model_survives_load_even_if_it_was_a_former_default() {
        // Setup verified `gpt-4o-mini` against a gateway and saved it; the
        // reloaded config must ask for the same model, not a newer default
        // the gateway may reject.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for (kind, model) in [
            ("anthropic", "claude-haiku-4-5-20251001"),
            ("openai", "gpt-4o-mini"),
            ("gemini", "gemini-2.0-flash"),
            ("deepseek", "deepseek-v4-flash"),
        ] {
            let profile = crate::llm::profiles::provider_profile(kind).unwrap();
            let mut cfg = Config::default();
            cfg.provider.kind = kind.into();
            cfg.provider.model = model.into();
            cfg.provider.base_url = profile.default_base_url.into();
            cfg.provider.api_key.account = profile.account.into();
            cfg.provider.api_key.env_var = profile.env_var.into();
            cfg.persist(&path).unwrap();
            let loaded = Config::load(&path).unwrap();
            assert_eq!(loaded.provider.model, model, "{kind}");
        }
    }

    #[test]
    fn normalize_preserves_custom_model() {
        // User set a custom model — should never be overwritten.
        let toml = r#"
[provider]
type = "deepseek"
model = "deepseek-v4-pro"
base_url = "https://api.deepseek.com/v1"
timeout_seconds = 30

[provider.api_key]
source = "file"
account = "deepseek"
"#;
        let mut cfg: Config = toml::from_str(toml).unwrap();
        cfg.normalize(&ProviderFieldsPresent::scan(toml));
        assert_eq!(cfg.provider.model, "deepseek-v4-pro");
        assert_eq!(cfg.provider.base_url, "https://api.deepseek.com/v1");
        assert_eq!(cfg.provider.api_key.account, "deepseek");
    }

    #[test]
    fn normalize_noop_when_already_correct() {
        let toml = r#"
[provider]
type = "anthropic"
model = "claude-haiku-5-5"
base_url = "https://api.anthropic.com/v1"
timeout_seconds = 30

[provider.api_key]
source = "file"
account = "anthropic"
"#;
        let mut cfg: Config = toml::from_str(toml).unwrap();
        cfg.normalize(&ProviderFieldsPresent::scan(toml));
        assert_eq!(cfg.provider.model, "claude-haiku-5-5");
        assert_eq!(cfg.provider.base_url, "https://api.anthropic.com/v1");
        assert_eq!(cfg.provider.api_key.account, "anthropic");
    }

    #[test]
    fn normalize_resets_stale_slot_3_to_deutsch_formell() {
        // Pre-expansion configs had slot_3 = Türkçe/tr; new default is
        // Deutsch (formell)/de.
        let toml = r#"
[provider]
type = "anthropic"

[provider.api_key]
source = "file"
account = "anthropic"

[languages.slot_1]
label = "English"
code = "en"

[languages.slot_2]
label = "Deutsch"
code = "de"

[languages.slot_3]
label = "Türkçe"
code = "tr"
"#;
        let mut cfg: Config = toml::from_str(toml).unwrap();
        cfg.normalize(&ProviderFieldsPresent::scan(toml));
        assert_eq!(cfg.languages.slot_3.label, "Deutsch (formell)");
        assert_eq!(cfg.languages.slot_3.code, "de");
        // Slots 4 and 5 fall back to defaults (Türkçe / Türkçe (resmî)).
        assert_eq!(cfg.languages.slot_4.label, "Türkçe");
        assert_eq!(cfg.languages.slot_5.label, "Türkçe (resmî)");
    }

    /// Round-9 finding: a user's explicit Türkçe/tr in slot 3, saved by
    /// this version (all five slots written), must round-trip unchanged.
    #[test]
    fn an_explicit_turkish_slot_3_round_trips_through_save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut cfg = Config::default();
        cfg.languages.slot_3 = LanguageSlot {
            label: "Türkçe".into(),
            code: "tr".into(),
        };
        std::fs::write(&path, toml::to_string_pretty(&cfg).unwrap()).unwrap();
        let loaded = Config::load(&path).unwrap();
        assert_eq!(loaded.languages.slot_3.label, "Türkçe");
        assert_eq!(loaded.languages.slot_3.code, "tr");

        // Even a three-slot table is only migrated when it is exactly the
        // legacy defaults: a changed slot 1 keeps the user's slot 3.
        let toml = r#"
[languages.slot_1]
label = "Français"
code = "fr"

[languages.slot_2]
label = "Deutsch"
code = "de"

[languages.slot_3]
label = "Türkçe"
code = "tr"
"#;
        let mut cfg: Config = toml::from_str(toml).unwrap();
        cfg.normalize(&ProviderFieldsPresent::scan(toml));
        assert_eq!(cfg.languages.slot_3.code, "tr");
    }

    #[test]
    fn normalize_preserves_customized_slot_3() {
        let toml = r#"
[provider]
type = "anthropic"

[provider.api_key]
source = "file"
account = "anthropic"

[languages.slot_3]
label = "Français"
code = "fr"
"#;
        let mut cfg: Config = toml::from_str(toml).unwrap();
        cfg.normalize(&ProviderFieldsPresent::scan(toml));
        assert_eq!(cfg.languages.slot_3.label, "Français");
        assert_eq!(cfg.languages.slot_3.code, "fr");
    }

    #[test]
    fn rejects_unknown_fields_in_user_authored_config_sections() {
        for contents in [
            "[history]\nstore_txt = false\n",
            "[provider]\nmodle = \"typo\"\n",
            "[hotkey.history]\nshfit = true\n",
            "[templates]\ntransalte = \"templates/translate.j2\"\n",
            "[glossary]\nmatcing = \"auto\"\n",
        ] {
            let mut file = NamedTempFile::new().unwrap();
            write!(file, "{contents}").unwrap();

            let err = Config::load(file.path()).unwrap_err();
            assert!(err.to_string().contains("unknown field"), "error: {err}");
        }
    }

    #[test]
    fn provider_endpoint_accepts_https_and_loopback_http_when_allowed() {
        assert!(ProviderEndpoint::parse("https://api.openai.com/v1", false).is_ok());
        for endpoint in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:11434/v1",
            "http://[::1]:11434/v1",
        ] {
            assert!(
                ProviderEndpoint::parse(endpoint, true).is_ok(),
                "endpoint: {endpoint}"
            );
        }
    }

    #[test]
    fn provider_endpoint_rejects_unsafe_or_invalid_urls() {
        for (endpoint, allow_loopback) in [
            ("http://example.com/v1", false),
            ("http://example.com/v1", true),
            ("http://127.0.0.1:11434/v1", false),
            ("https://user@example.com/v1", false),
            ("https://user:password@example.com/v1", false),
            ("not a url", false),
            ("file:///tmp/socket", false),
        ] {
            assert!(
                ProviderEndpoint::parse(endpoint, allow_loopback).is_err(),
                "endpoint should be rejected: {endpoint}"
            );
        }
    }

    #[test]
    fn origin_display_shows_host_and_only_non_default_ports() {
        let remote = ProviderEndpoint::parse("https://api.example.com/v1", false).unwrap();
        assert_eq!(remote.origin_display(), "api.example.com");
        let local = ProviderEndpoint::parse("http://localhost:11434/v1", true).unwrap();
        assert_eq!(local.origin_display(), "localhost:11434");
        assert_eq!(remote.origin_full(), "https://api.example.com");
        assert_eq!(local.origin_full(), "http://localhost:11434");
    }

    #[test]
    fn provider_endpoint_builds_request_urls_and_compares_origins() {
        let endpoint = ProviderEndpoint::parse("https://api.example.com/v1", false).unwrap();
        assert_eq!(
            endpoint.request_url("chat/completions").as_str(),
            "https://api.example.com/v1/chat/completions"
        );
        let same = ProviderEndpoint::parse("https://api.example.com/other", false).unwrap();
        let changed = ProviderEndpoint::parse("https://other.example.com/v1", false).unwrap();
        assert!(endpoint.same_origin(&same));
        assert!(!endpoint.same_origin(&changed));
    }

    #[test]
    fn config_allows_loopback_http_only_for_local_provider_profile() {
        let mut cfg = Config::default();
        cfg.provider.base_url = "http://127.0.0.1:11434/v1".into();
        assert!(cfg.validate().is_err());

        cfg.provider.kind = "ollama".into();
        assert!(cfg.validate().is_ok());

        cfg.provider.base_url = "http://example.com/v1".into();
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn persist_round_trips_through_load() {
        let mut cfg = Config::default();
        cfg.provider.kind = "openai".into();
        cfg.provider.api_key.source = "keychain".into();
        cfg.provider.api_key.account = "openai".into();
        // Windows doesn't replace a file that is held open.
        let path = NamedTempFile::new().unwrap().into_temp_path();
        cfg.persist(&path).unwrap();
        let reloaded = Config::load(&path).unwrap();
        assert_eq!(reloaded.provider.kind, "openai");
        assert_eq!(reloaded.provider.api_key.source, "keychain");
        assert_eq!(reloaded.provider.api_key.account, "openai");
    }
}
