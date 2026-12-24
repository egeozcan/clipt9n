//! The user's list of actions: what the picker shows, in order, and how
//! each action runs. No UI; the only I/O is loading and saving the file.
//!
//! The list lives in `actions.toml` next to config.toml. Without that file
//! the eight standard actions apply, built from config.toml. A standard
//! action in the file is a reference: its language and code stay in
//! `[languages.slot_n]`.
//!
//! Nothing a person wrote is dropped: an entry this version can't use
//! keeps its place as [`Item::Broken`] and is written back as it was, and
//! so are unknown keys.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::app::atomic::{self, CommitOp, FileBaseline};
use crate::config::{Config, ConnectionId, LanguageSlot, ProviderConfig};
use crate::error::TranslateError;
use crate::translator::Action;

pub const FILE: &str = "actions.toml";
/// Copy of the last version of [`FILE`] that could be read.
pub const LAST_GOOD_FILE: &str = "actions.last-good.toml";
/// Longest list the editor builds and the picker shows.
pub const MAX_ACTIONS: usize = 99;
pub const MAX_INSTRUCTION_CHARS: usize = 4_000;

/// Ids of the eight standard actions, in their standard order: the
/// position plus one is the slot config.toml and state.toml know them by.
pub const STANDARD_IDS: [&str; 8] = [
    "slot_1",
    "slot_2",
    "slot_3",
    "slot_4",
    "slot_5",
    "fix_grammar",
    "rewrite",
    "custom",
];

/// The slot (1–8) of a standard action, `None` for the user's own.
pub fn standard_slot(id: &str) -> Option<u8> {
    STANDARD_IDS
        .iter()
        .position(|s| *s == id)
        .map(|i| i as u8 + 1)
}

/// The language a standard translate action is set to.
pub fn language_slot(slot: u8, cfg: &Config) -> Option<&LanguageSlot> {
    match slot {
        1 => Some(&cfg.languages.slot_1),
        2 => Some(&cfg.languages.slot_2),
        3 => Some(&cfg.languages.slot_3),
        4 => Some(&cfg.languages.slot_4),
        5 => Some(&cfg.languages.slot_5),
        _ => None,
    }
}

// ===================================================================
// What a picked action does
// ===================================================================

/// What the user implicitly asked for by picking an action: run it, or
/// ask for an instruction first.
#[derive(Debug, Clone)]
pub enum Intent {
    /// Run the action against the current source text.
    Translate {
        action: Action,
        action_label: String,
        overlay_label: String,
    },
    /// Open the Custom instruction editor first; the action is built from
    /// what the user types.
    EnterCustom,
}

pub fn decide_intent(slot: u8, cfg: &Config) -> Option<Intent> {
    if let Some(language) = language_slot(slot, cfg) {
        return Some(translate_intent(language));
    }
    match slot {
        6 => Some(Intent::Translate {
            action: Action::FixGrammar,
            action_label: "Fix grammar".into(),
            overlay_label: "Fixing grammar…".into(),
        }),
        7 => Some(Intent::Translate {
            action: Action::Rewrite,
            action_label: "Rewrite for clarity".into(),
            overlay_label: "Rewriting for clarity…".into(),
        }),
        8 => Some(Intent::EnterCustom),
        _ => None,
    }
}

/// The slot's own label travels with the action (B4): slots may share a
/// code ("Deutsch" / "Deutsch (formell)"), so the code alone can't say
/// which one the user picked.
fn translate_intent(slot: &LanguageSlot) -> Intent {
    let lang_label = &slot.label;
    Intent::Translate {
        action: Action::Translate {
            code: slot.code.clone(),
            label: Some(slot.label.clone()),
        },
        action_label: format!("Translate to {lang_label}"),
        overlay_label: format!("Translating to {lang_label}…"),
    }
}

// ===================================================================
// The list
// ===================================================================

/// What an own action does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Does {
    Translate,
    FixGrammar,
    Rewrite,
    Instruction,
    /// Ask for the instruction every time, like Custom.
    Ask,
}

/// First character of the id of a new action until it is saved: such an id
/// is never shown.
pub const PROVISIONAL: char = '+';

/// Where the result goes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    #[default]
    Copy,
    Review,
    /// Replace the selection, when run by the action's own shortcut.
    Replace,
}

impl Output {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The shortcut of one action, or of `[screen]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionHotkey {
    pub modifier: String,
    #[serde(default)]
    pub option: bool,
    #[serde(default)]
    pub shift: bool,
    pub key: String,
}

impl ActionHotkey {
    /// What the card of `[screen]` starts with.
    pub fn for_screen() -> Self {
        Self {
            modifier: "cmd".into(),
            option: true,
            shift: true,
            key: "T".into(),
        }
    }

    pub fn display(&self) -> String {
        crate::config::hotkey_combo_display(&self.modifier, self.option, self.shift, &self.key)
    }

    /// Why this combination can't be used as an action's shortcut.
    pub fn problem(&self) -> Option<String> {
        if self.key.is_empty() {
            return Some("The shortcut needs a letter, A–Z.".into());
        }
        if !crate::config::hotkey_key_is_supported(&self.key) {
            return Some(format!(
                "The shortcut key \"{}\" is not a single letter A–Z.",
                self.key
            ));
        }
        // One modifier and a letter belong to the app that has the focus.
        match crate::config::Modifier::parse(&self.modifier) {
            None => Some(format!(
                "The shortcut modifier \"{}\" is not one of cmd, ctrl, alt or super.",
                self.modifier
            )),
            Some(crate::config::Modifier::Alt) if !self.shift => {
                Some("The shortcut needs Shift as well.".into())
            }
            Some(_) if !self.option && !self.shift => {
                let option = crate::config::option_key_name();
                Some(format!("The shortcut needs {option} or Shift as well."))
            }
            Some(_) => None,
        }
    }

    /// The keys this registers as on this system.
    pub fn native(&self) -> Option<crate::config::NativeCombo> {
        let modifier = crate::config::Modifier::parse(&self.modifier)?;
        Some(crate::config::native_combo_with(
            modifier.resolve_native(),
            self.option,
            self.shift,
            &self.key,
        ))
    }
}

/// One `[[action]]`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Only for the user's own actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub does: Option<Does>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
    #[serde(default, skip_serializing_if = "Output::is_default")]
    pub output: Output,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glossary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<ActionHotkey>,
    /// Keys of a later version: kept and written back. Also holds a
    /// `hotkey` that can't be read.
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// An own text that counts as given: trimmed, not empty.
fn given(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

impl Entry {
    pub fn standard(id: &str) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    pub fn slot(&self) -> Option<u8> {
        standard_slot(&self.id)
    }

    /// What it does, for standard and own actions alike.
    pub fn kind(&self) -> Does {
        match self.slot() {
            Some(1..=5) => Does::Translate,
            Some(6) => Does::FixGrammar,
            Some(7) => Does::Rewrite,
            Some(_) => Does::Ask,
            None => self.does.unwrap_or(Does::Instruction),
        }
    }

    /// Whether the name comes from config.toml's language instead.
    pub fn is_language_slot(&self) -> bool {
        matches!(self.slot(), Some(1..=5))
    }

    /// The name shown in the picker and in Settings.
    pub fn display_name(&self, cfg: &Config) -> String {
        if let Some(language) = self.slot().and_then(|n| language_slot(n, cfg)) {
            return language.label.clone();
        }
        if let Some(name) = given(&self.name) {
            return name.to_string();
        }
        match self.kind() {
            Does::Translate => given(&self.language).unwrap_or("Translate").to_string(),
            Does::FixGrammar => "Fix grammar".into(),
            Does::Rewrite => "Rewrite".into(),
            Does::Ask => "Custom…".into(),
            Does::Instruction if self.id.starts_with(PROVISIONAL) => "New action".into(),
            Does::Instruction => self.id.clone(),
        }
    }

    /// The language code shown on the row, for translations that have one.
    pub fn code<'a>(&'a self, cfg: &'a Config) -> Option<&'a str> {
        match self.slot().and_then(|n| language_slot(n, cfg)) {
            Some(language) => Some(language.code.as_str()),
            None if self.kind() == Does::Translate => given(&self.code),
            None => None,
        }
    }

    /// Whether glossary terms are added, as far as the action decides it.
    /// An own instruction gets none unless it asks for them: the heading
    /// says they MUST be translated, which confuses "summarize".
    pub fn uses_glossary(&self) -> bool {
        self.glossary.unwrap_or(
            self.slot().is_some() || !matches!(self.kind(), Does::Instruction | Does::Ask),
        )
    }

    /// Set whether glossary terms are added. Written only where it isn't
    /// what the action does anyway.
    pub fn set_glossary(&mut self, on: bool) {
        self.glossary = None;
        if self.uses_glossary() != on {
            self.glossary = Some(on);
        }
    }

    /// The shortcut, if it is one that can be registered.
    pub fn usable_hotkey(&self) -> Option<&ActionHotkey> {
        self.hotkey.as_ref().filter(|h| h.problem().is_none())
    }

    /// The usable shortcut, for comparing it with others.
    pub fn binding(&self, cfg: &Config) -> Option<crate::config::NamedBinding> {
        let hotkey = self.usable_hotkey()?;
        Some(crate::config::NamedBinding {
            name: self.display_name(cfg),
            display: hotkey.display(),
            native: hotkey.native(),
        })
    }

    /// Set or remove the shortcut, also one in the file that can't be read.
    pub fn set_hotkey(&mut self, hotkey: Option<ActionHotkey>) {
        self.extra.remove("hotkey");
        self.hotkey = hotkey;
    }

    /// The same action as one of the user's own, without an id and without
    /// the shortcut, which can run only one action.
    pub fn copy(&self, cfg: &Config) -> Self {
        let kind = self.kind();
        let mut copy = Self {
            id: String::new(),
            name: Some(format!(
                "{} copy",
                self.display_name(cfg).trim_end_matches('…')
            )),
            does: Some(kind),
            hotkey: None,
            glossary: None,
            output: match self.output {
                Output::Replace => Output::Copy,
                output => output,
            },
            ..self.clone()
        };
        copy.extra.remove("hotkey");
        if let Some(language) = self.slot().and_then(|n| language_slot(n, cfg)) {
            copy.language = Some(language.label.clone());
            copy.code = Some(language.code.clone());
        }
        copy.set_glossary(self.uses_glossary());
        copy
    }

    /// Why the entry itself can't run, whatever the connections are.
    pub fn problem(&self) -> Option<String> {
        if self.id.trim().is_empty() {
            return Some("It has no id.".into());
        }
        if self.slot().is_some() {
            return self.does.is_some().then(|| {
                format!(
                    "\"{}\" is a standard action. Remove \"does\" or use another id.",
                    self.id
                )
            });
        }
        match self.does {
            None => Some("\"does\" is missing.".into()),
            Some(Does::Translate) if given(&self.language).is_none() => {
                Some("It has no language.".into())
            }
            Some(Does::Instruction) => {
                let Some(instruction) = given(&self.instruction) else {
                    return Some("It has no instruction.".into());
                };
                if instruction.chars().count() > MAX_INSTRUCTION_CHARS {
                    return Some(format!(
                        "The instruction is longer than {} characters.",
                        group_digits(MAX_INSTRUCTION_CHARS)
                    ));
                }
                given(&self.name)
                    .is_none()
                    .then(|| "It needs a name.".into())
            }
            Some(_) => None,
        }
    }

    /// Whether its result can replace the selection. The window that asks
    /// for an instruction takes the focus from it.
    pub fn can_replace(&self) -> bool {
        self.kind() != Does::Ask
    }

    /// Where the result goes, whatever the file says.
    pub fn result(&self) -> Output {
        match self.output {
            Output::Replace if !self.can_replace() => Output::Copy,
            output => output,
        }
    }

    /// What the file says that has no effect on this action.
    pub fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if self.result() != self.output {
            notes.push(
                "Its result is copied. Only an action with a saved instruction can replace the \
                 selection."
                    .into(),
            );
        }
        let unread_hotkey = self.extra.contains_key("hotkey");
        let unknown: Vec<&str> = self
            .extra
            .keys()
            .map(String::as_str)
            .filter(|k| *k != "hotkey")
            .collect();
        if !unknown.is_empty() {
            notes.push(format!(
                "Not known to this version: {}.",
                unknown.join(", ")
            ));
        }
        if unread_hotkey {
            notes.push("The shortcut in actions.toml can't be read, so it is off.".into());
        }
        if self.is_language_slot() {
            let unused: Vec<&str> = [
                ("name", self.name.is_some()),
                ("language", self.language.is_some()),
                ("code", self.code.is_some()),
            ]
            .into_iter()
            .filter_map(|(key, set)| set.then_some(key))
            .collect();
            if !unused.is_empty() {
                notes.push(format!(
                    "Not used here: {}. The language in config.toml counts.",
                    unused.join(", ")
                ));
            }
        }
        notes
    }
}

fn group_digits(n: usize) -> String {
    if n >= 1_000 {
        format!("{},{:03}", n / 1_000, n % 1_000)
    } else {
        n.to_string()
    }
}

/// One entry of the file: usable, or kept as it was.
#[derive(Debug, Clone, PartialEq)]
pub enum Item<T> {
    Ok(T),
    Broken { raw: toml::Value, why: String },
}

impl<T> Item<T> {
    pub fn ok(&self) -> Option<&T> {
        match self {
            Self::Ok(value) => Some(value),
            Self::Broken { .. } => None,
        }
    }

    pub fn ok_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Ok(value) => Some(value),
            Self::Broken { .. } => None,
        }
    }
}

/// `[screen]`: translating from the screen. It is in this file because an
/// older version refuses to start with a name it doesn't know in config.toml.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Screen {
    /// `None` is off, as without the table.
    hotkey: Option<ActionHotkey>,
    /// Names this version doesn't know: kept and written back.
    extra: toml::Table,
}

/// What `[screen]` is called where shortcuts are compared, and on its card.
pub const SCREEN_NAME: &str = "Translate from the screen";

/// The whole list, and the extra connections its actions use.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Actions {
    pub rows: Vec<Item<Entry>>,
    pub connections: Vec<Item<ProviderConfig>>,
    /// Only if there is something in it.
    screen: Option<Item<Screen>>,
    /// Top-level names this version doesn't know: kept and written back.
    extra: toml::Table,
}

/// A row as the picker shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickerRow {
    pub id: String,
    pub name: String,
    /// Shown at the right: the language code, or a word on a transform.
    pub tag: String,
    /// Listed under "Translate to".
    pub translate: bool,
    /// Asks for an instruction first.
    pub asks: bool,
    /// Opens Review.
    pub review: bool,
    /// Where it sends, when that isn't the main destination.
    pub destination: Option<RowDestination>,
    /// It can't run; the sentence that says why.
    pub blocked: Option<String>,
    /// The memory has a translation of the text: nothing is sent.
    pub saved: bool,
    /// Corrections in the memory that go along with the text.
    pub examples: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowDestination {
    /// As shown everywhere a destination is named ("api.openai.com").
    pub label: String,
    /// The whole address.
    pub address: String,
}

/// An action ready to run.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub id: String,
    /// 1–8 for a standard action, 0 for the user's own: `state.toml`
    /// records only standard ones as `last_slot`.
    pub slot: u8,
    pub intent: Intent,
    /// The name the user gave it, for an action that asks.
    pub name: Option<String>,
    pub output: Output,
    /// The main config with this action's connection and glossary choice.
    /// Never holds a key.
    pub cfg: Arc<Config>,
}

/// Why an action can't run now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unusable {
    pub name: String,
    /// One or two short sentences.
    pub why: String,
}

impl Unusable {
    fn broken(raw: &toml::Value, why: &str, cfg: &Config) -> Self {
        Self {
            name: broken_name(raw, cfg),
            why: lowercase_first(why),
        }
    }
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} can't run: {}. Open Settings, Actions.",
            self.name,
            self.why.trim_end_matches('.')
        )
    }
}

/// "OpenAI" for `openai`.
pub fn provider_name(kind: &str) -> String {
    crate::ui::translating::provider_display(kind)
}

/// Where a connection's own key is kept: `<type>-actions`. The main
/// connection's key lives under the provider's name and moves with its
/// address, so sharing it could send one address's key to another.
pub fn credential_place(kind: &str) -> String {
    format!("{kind}-actions")
}

/// The address shown and compared for a connection.
fn address(provider: &ProviderConfig) -> String {
    ConnectionId::new(provider, &provider.api_key.source).base_url
}

/// Whether an action's connection reads the key the main connection uses
/// for another address: that key must not go to a second host. Only a
/// variable can be shared, unless the main account or key file was given
/// the name of an action's ([`credential_place`]).
pub fn uses_main_key(entry: &ConnectionId, main: &ConnectionId) -> bool {
    uses_main_key_on(entry, main, cfg!(target_os = "windows"))
}

/// Windows doesn't tell `Openai_Key` from `OPENAI_KEY`.
fn uses_main_key_on(entry: &ConnectionId, main: &ConnectionId, windows: bool) -> bool {
    // "prompt" is read from the variable too.
    let place = |c: &ConnectionId| match c.storage.as_str() {
        "prompt" => "env".to_string(),
        storage => storage.to_string(),
    };
    let same_credential = entry.credential == main.credential
        || (windows
            && place(entry) == "env"
            && entry.credential.eq_ignore_ascii_case(&main.credential));
    place(entry) == place(main) && same_credential && entry.base_url != main.base_url
}

/// What to do about [`uses_main_key`].
pub fn main_key_in_use(entry: &ProviderConfig, main: &ProviderConfig) -> String {
    let origin = origin_label(main);
    if entry.api_key.source == "env" {
        format!(
            "{} is also used for {origin}. Name another variable",
            entry.api_key.env_var
        )
    } else {
        format!(
            "Its key is also used for {origin}. Give the connection on the Provider page \
             another place for its key"
        )
    }
}

impl Actions {
    /// The eight actions clipt9n comes with.
    pub fn standard() -> Self {
        Self {
            rows: STANDARD_IDS
                .iter()
                .map(|id| Item::Ok(Entry::standard(id)))
                .collect(),
            ..Self::default()
        }
    }

    /// Whether the picker looks as it does without a file.
    pub fn is_standard_order(&self) -> bool {
        self.rows.len() == STANDARD_IDS.len()
            && self
                .rows
                .iter()
                .zip(STANDARD_IDS)
                .all(|(row, id)| row.ok().is_some_and(|e| e.id == id))
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.rows
            .iter()
            .filter_map(Item::ok)
            .find(|entry| entry.id == id)
    }

    /// The shortcut of `[screen]`, also one that can't be used.
    pub fn screen_hotkey(&self) -> Option<&ActionHotkey> {
        self.screen.as_ref()?.ok()?.hotkey.as_ref()
    }

    pub fn usable_screen_hotkey(&self) -> Option<&ActionHotkey> {
        self.screen_hotkey().filter(|h| h.problem().is_none())
    }

    /// The usable one, for comparing it with others.
    pub fn screen_binding(&self) -> Option<crate::config::NamedBinding> {
        let hotkey = self.usable_screen_hotkey()?;
        Some(crate::config::NamedBinding {
            name: SCREEN_NAME.into(),
            display: hotkey.display(),
            native: hotkey.native(),
        })
    }

    /// Why the shortcut of `[screen]` is off although something is there.
    pub fn screen_problem(&self) -> Option<String> {
        match self.screen.as_ref()? {
            Item::Ok(screen) => screen.hotkey.as_ref()?.problem(),
            Item::Broken { why, .. } => Some(why.clone()),
        }
    }

    /// Turn the shortcut of `[screen]` on or off, also one in the file that
    /// can't be read.
    pub fn set_screen_hotkey(&mut self, hotkey: Option<ActionHotkey>) {
        let mut extra = match self.screen.take() {
            Some(Item::Ok(screen)) => screen.extra,
            Some(Item::Broken {
                raw: toml::Value::Table(table),
                ..
            }) => table,
            _ => toml::Table::new(),
        };
        extra.remove("hotkey");
        self.screen = Screen { hotkey, extra }.if_any().map(Item::Ok);
    }

    /// The usable connection of this provider type.
    pub fn connection(&self, kind: &str) -> Option<&ProviderConfig> {
        self.connections
            .iter()
            .filter_map(Item::ok)
            .find(|c| c.kind == kind)
    }

    /// The standard actions that aren't in the list, in standard order.
    pub fn missing_standard(&self) -> Vec<&'static str> {
        STANDARD_IDS
            .into_iter()
            .filter(|id| !self.rows.iter().any(|row| item_id(row) == Some(*id)))
            .collect()
    }

    /// An id for a new action called `name`: unique, and never one of the
    /// standard ids. It doesn't change when the name does.
    pub fn new_id(&self, name: &str) -> String {
        let mut slug = String::new();
        for c in fold(name).chars() {
            if c.is_ascii_alphanumeric() {
                slug.push(c);
            } else if !slug.is_empty() && !slug.ends_with('-') {
                slug.push('-');
            }
        }
        let slug = match slug.trim_end_matches('-') {
            "" => "action",
            slug => slug,
        };
        let taken = |id: &str| {
            standard_slot(id).is_some() || self.rows.iter().any(|row| item_id(row) == Some(id))
        };
        std::iter::once(slug.to_string())
            .chain((2..).map(|n| format!("{slug}-{n}")))
            .find(|id| !taken(id))
            .expect("some number is free")
    }

    /// The connection an action uses, without checking the entry itself.
    fn effective_provider(&self, entry: &Entry, cfg: &Config) -> Result<ProviderConfig, String> {
        let model = given(&entry.model);
        let Some(kind) = given(&entry.provider) else {
            // Switching the main provider must never send it a model name
            // that belongs to another one.
            return match model {
                None => Ok(cfg.provider.clone()),
                Some(_) => Err("Name the provider this model belongs to".into()),
            };
        };
        if crate::llm::profiles::provider_profile(kind).is_err() {
            return Err(format!("\"{kind}\" isn't a provider clipt9n knows"));
        }
        let name = provider_name(kind);
        let mut provider = if let Some(connection) = self.connection(kind) {
            let id = ConnectionId::new(connection, &connection.api_key.source);
            if uses_main_key(&id, &cfg.connection_id()) {
                return Err(main_key_in_use(connection, &cfg.provider));
            }
            connection.clone()
        } else if let Some(why) = self.broken_connection(kind) {
            return Err(if why.starts_with(&name) {
                why.to_string()
            } else {
                format!("{name} isn't set up right: {}", lowercase_first(why))
            });
        } else if cfg.provider.kind == kind {
            cfg.provider.clone()
        } else {
            return Err(format!("{name} isn't set up"));
        };
        if let Some(model) = model {
            provider.model = model.to_string();
        }
        Ok(provider)
    }

    /// Where an action sends, when that isn't the main destination, or why
    /// it can't send at all.
    pub fn destination(
        &self,
        entry: &Entry,
        cfg: &Config,
    ) -> Result<Option<RowDestination>, String> {
        self.effective_provider(entry, cfg)
            .map(|provider| row_destination(&provider, &cfg.provider))
    }

    fn broken_connection(&self, kind: &str) -> Option<&str> {
        self.connections.iter().find_map(|item| match item {
            Item::Broken { raw, why } if raw_kind(raw) == Some(kind) => Some(why.as_str()),
            _ => None,
        })
    }

    /// The action at `row` (0-based), ready to run; `None` past the end.
    pub fn prepare_row(&self, row: usize, cfg: &Config) -> Option<Result<Prepared, Unusable>> {
        Some(match self.rows.get(row)? {
            Item::Ok(entry) => self.prepare_entry(entry, cfg),
            Item::Broken { raw, why } => Err(Unusable::broken(raw, why, cfg)),
        })
    }

    /// Everything needed to run action `id` over `cfg`. An action that
    /// can't run is never redirected to the main connection.
    pub fn prepare(&self, id: &str, cfg: &Config) -> Result<Prepared, Unusable> {
        if let Some(entry) = self.entry(id) {
            return self.prepare_entry(entry, cfg);
        }
        let broken = self.rows.iter().find_map(|row| match row {
            Item::Broken { raw, why } if raw_text(raw, "id") == Some(id) => {
                Some(Unusable::broken(raw, why, cfg))
            }
            _ => None,
        });
        Err(broken.unwrap_or_else(|| Unusable {
            name: id.to_string(),
            why: "it isn't in the list any more".into(),
        }))
    }

    /// The action a user calls `called`, by name or id, as the command line
    /// runs it. The error says what to type instead.
    pub fn prepare_called(&self, called: &str, cfg: &Config) -> Result<Prepared, String> {
        let found = self.rows_called(called, cfg);
        let name = |row: usize| self.name_of(row, cfg);
        let row = match found.as_slice() {
            [row] => *row,
            [] => {
                let names: Vec<_> = (0..self.rows.len()).map(name).collect();
                return Err(format!(
                    "No action \"{called}\". Available: {}",
                    names.join(", ")
                ));
            }
            _ => {
                let count = match found.len() {
                    2 => "Two".to_string(),
                    n => n.to_string(),
                };
                // An id that is another action's name leads to that one.
                let mut only_ids = true;
                let spelled = found.iter().map(|row| match item_id(&self.rows[*row]) {
                    Some(id) if self.rows_called(id, cfg) == [*row] => id.to_string(),
                    _ => {
                        only_ids = false;
                        name(*row)
                    }
                });
                let spelled = spelled.collect::<Vec<_>>().join(", ");
                let what = if only_ids { "Use the id" } else { "Use one of" };
                return Err(format!(
                    "{count} actions are called \"{called}\". {what}: {spelled}"
                ));
            }
        };
        let run = self.prepare_row(row, cfg).expect("a row of this list");
        run.map_err(|unusable| unusable.to_string())
    }

    fn name_of(&self, row: usize, cfg: &Config) -> String {
        match &self.rows[row] {
            Item::Ok(entry) => entry.display_name(cfg),
            Item::Broken { raw, .. } => broken_name(raw, cfg),
        }
    }

    /// The rows a user may mean by `called`. Exactly as written, one name
    /// settles it: an id nobody sees may be an earlier name of another
    /// action. Then an id does, and only then the spelling doesn't matter.
    fn rows_called(&self, called: &str, cfg: &Config) -> Vec<usize> {
        let called = called.trim();
        let all = || 0..self.rows.len();
        let id = |row: &usize| item_id(&self.rows[*row]);
        let named: Vec<_> = all()
            .filter(|row| self.name_of(*row, cfg) == called)
            .collect();
        if named.len() == 1 {
            return named;
        }
        if let Some(row) = all().find(|row| id(row) == Some(called)) {
            return vec![row];
        }
        let folded = called.to_lowercase();
        let is_called = |text: &str| text.to_lowercase() == folded;
        all()
            .filter(|row| is_called(&self.name_of(*row, cfg)) || id(row).is_some_and(is_called))
            .collect()
    }

    /// The config a request made for action `id` over `captured` is sent
    /// with when it is tried again: the action's connection now. If the
    /// action was deleted, the captured connection, as long as it is still
    /// the main one or in the list.
    pub fn config_for_retry(
        &self,
        id: &str,
        label: &str,
        captured: &Config,
        cfg: &Config,
    ) -> Result<Arc<Config>, String> {
        if self.rows.iter().any(|row| item_id(row) == Some(id)) {
            return self
                .prepare(id, cfg)
                .map(|run| run.cfg)
                .map_err(|e| e.to_string());
        }
        let (was, main) = (captured.connection_id(), cfg.connection_id());
        let still_there = was == main
            || (!uses_main_key(&was, &main)
                && self
                    .connections
                    .iter()
                    .filter_map(Item::ok)
                    .any(|c| ConnectionId::new(c, &c.api_key.source) == was));
        if !still_there {
            return Err(format!(
                "{label} was deleted, and its connection to {} isn't set up any more. You can \
                 still copy the original text.",
                origin_label(&captured.provider)
            ));
        }
        let mut effective = cfg.clone();
        effective.provider = captured.provider.clone();
        effective.glossary.enabled &= captured.glossary.enabled;
        Ok(Arc::new(effective))
    }

    fn prepare_entry(&self, entry: &Entry, cfg: &Config) -> Result<Prepared, Unusable> {
        let unusable = |why: String| Unusable {
            name: entry.display_name(cfg),
            why,
        };
        let provider = self.effective_provider(entry, cfg).map_err(unusable)?;
        let intent = intent(entry, cfg)
            .ok_or_else(|| unusable("this version doesn't know what it does".into()))?;
        let mut effective = cfg.clone();
        effective.provider = provider;
        effective.glossary.enabled &= entry.uses_glossary();
        Ok(Prepared {
            id: entry.id.clone(),
            slot: entry.slot().unwrap_or(0),
            intent,
            name: if entry.is_language_slot() {
                None
            } else {
                given(&entry.name).map(String::from)
            },
            output: entry.result(),
            cfg: Arc::new(effective),
        })
    }

    /// The rows the picker shows: same order as `rows`, one for each (up
    /// to [`MAX_ACTIONS`]).
    pub fn rows_for_picker(&self, cfg: &Config) -> Vec<PickerRow> {
        self.rows
            .iter()
            .take(MAX_ACTIONS)
            .map(|item| self.picker_row(item, cfg))
            .collect()
    }

    fn picker_row(&self, item: &Item<Entry>, cfg: &Config) -> PickerRow {
        let entry = match item {
            Item::Ok(entry) => entry,
            Item::Broken { raw, why } => {
                let name = broken_name(raw, cfg);
                return PickerRow {
                    id: raw_text(raw, "id").unwrap_or_default().to_string(),
                    translate: is_translate(raw),
                    blocked: Some(Unusable::broken(raw, why, cfg).to_string()),
                    name,
                    ..PickerRow::default()
                };
            }
        };
        let kind = entry.kind();
        let tag = match (kind, entry.slot(), given(&entry.name)) {
            (Does::Translate, ..) => entry.code(cfg).unwrap_or_default(),
            (Does::FixGrammar, Some(_), None) => "conservative",
            (Does::Rewrite, Some(_), None) => "aggressive",
            (Does::Ask, ..) => "type instruction",
            _ => "",
        };
        let prepared = self.prepare_entry(entry, cfg);
        PickerRow {
            id: entry.id.clone(),
            name: entry.display_name(cfg),
            tag: tag.to_string(),
            translate: kind == Does::Translate,
            asks: kind == Does::Ask,
            review: entry.result() == Output::Review,
            destination: prepared
                .as_ref()
                .ok()
                .and_then(|p| row_destination(&p.cfg.provider, &cfg.provider)),
            blocked: prepared.err().map(|e| e.to_string()),
            saved: false,
            examples: Vec::new(),
        }
    }
}

/// The intent of an entry: today's for a standard action, the same kinds
/// of request for an own one. A name replaces the labels.
fn intent(entry: &Entry, cfg: &Config) -> Option<Intent> {
    let intent = match entry.slot() {
        Some(slot) => decide_intent(slot, cfg)?,
        None => match entry.does? {
            Does::Translate => translate_intent(&LanguageSlot {
                label: given(&entry.language)?.to_string(),
                code: given(&entry.code).unwrap_or_default().to_string(),
            }),
            Does::FixGrammar => decide_intent(6, cfg)?,
            Does::Rewrite => decide_intent(7, cfg)?,
            Does::Ask => Intent::EnterCustom,
            Does::Instruction => Intent::Translate {
                action: Action::Custom {
                    instruction: given(&entry.instruction)?.to_string(),
                },
                action_label: entry.display_name(cfg),
                overlay_label: format!("{}…", entry.display_name(cfg)),
            },
        },
    };
    let name = given(&entry.name).filter(|_| !entry.is_language_slot());
    Some(match (intent, name) {
        (Intent::Translate { action, .. }, Some(name)) => Intent::Translate {
            action,
            action_label: name.to_string(),
            overlay_label: overlay_label(name),
        },
        (intent, _) => intent,
    })
}

/// "Kundenmail DE…", what the progress window says for a named action.
pub fn overlay_label(name: &str) -> String {
    format!("{}…", name.trim_end_matches('…'))
}

fn lowercase_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// "api.openai.com", as shown wherever a destination is named.
pub fn origin_label(provider: &ProviderConfig) -> String {
    endpoint(provider).map_or_else(
        || provider.base_url.clone(),
        |e| e.origin_label(&provider.kind),
    )
}

fn endpoint(provider: &ProviderConfig) -> Option<crate::config::ProviderEndpoint> {
    let profile = crate::llm::profiles::provider_profile(&provider.kind).ok()?;
    crate::config::ProviderEndpoint::parse(&provider.base_url, profile.allow_loopback_http).ok()
}

fn row_destination(own: &ProviderConfig, main: &ProviderConfig) -> Option<RowDestination> {
    let (own_address, main_address) = (address(own), address(main));
    if own_address == main_address {
        return None;
    }
    let label = origin_label(own);
    Some(RowDestination {
        // Two addresses on one host: only the path tells them apart.
        label: if label == origin_label(main) {
            own_address.clone()
        } else {
            label
        },
        address: own_address,
    })
}

// ===================================================================
// Reading and writing the file
// ===================================================================

/// Why the list on screen isn't simply the file's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// The file can't be used. The last version that worked applies, or
    /// (`standard`) the standard list where there is none.
    Unreadable { why: String, standard: bool },
    /// The file is gone although there was one: the standard list applies.
    Gone,
    /// Top-level names this version doesn't know; the rest works.
    UnknownTables(Vec<String>),
}

impl Problem {
    /// The banner about a file that can't be used, for an editor that shows
    /// another list instead. `disk` is the version it was judged by.
    pub fn file_conflict(&self, disk: FileBaseline) -> Option<crate::ui::conflict::FileConflict> {
        let Self::Unreadable { why, standard } = self else {
            return None;
        };
        let mut conflict = crate::ui::conflict::FileConflict::unparseable(disk, FILE, why);
        conflict.showing = if *standard {
            "the standard actions"
        } else {
            "the last version that worked"
        };
        Some(conflict)
    }

    /// One line for the picker and Settings.
    pub fn message(&self) -> String {
        match self {
            Self::Unreadable {
                standard: false, ..
            } => "actions.toml has an error. Using the last version that worked.".into(),
            Self::Unreadable { standard: true, .. } => {
                "actions.toml has an error. Showing the standard actions.".into()
            }
            Self::Gone => "actions.toml is gone. Showing the standard actions.".into(),
            Self::UnknownTables(names) => match names.as_slice() {
                [name] => format!("actions.toml: \"{name}\" is unknown and was ignored."),
                names => format!(
                    "actions.toml: \"{}\" are unknown and were ignored.",
                    names.join("\", \"")
                ),
            },
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub actions: Actions,
    /// The bytes `actions` came from, or that a save has to replace.
    pub baseline: FileBaseline,
    pub problem: Option<Problem>,
}

/// The file to read and write: the target of a symlinked actions.toml, so
/// saving keeps the link.
pub fn file_path(dir: &Path) -> PathBuf {
    let path = dir.join(FILE);
    match std::fs::symlink_metadata(&path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            std::fs::canonicalize(&path).unwrap_or_else(|_| link_target(path))
        }
        _ => path,
    }
}

/// Where a link leads whose file isn't there (yet).
fn link_target(mut path: PathBuf) -> PathBuf {
    // As many as Linux follows; a circle ends there too.
    for _ in 0..40 {
        let Ok(target) = std::fs::read_link(&path) else {
            break;
        };
        // An absolute target replaces the folder.
        path = path.parent().unwrap_or(Path::new("")).join(target);
    }
    path
}

/// Cheap identity of the file on disk (size and time), to notice a hand
/// edit before the picker opens.
pub fn stamp(dir: &Path) -> Option<(u64, Option<std::time::SystemTime>)> {
    let meta = std::fs::metadata(dir.join(FILE)).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

impl Actions {
    /// Read the list for `cfg`. Never fails: see [`Problem`] for what is
    /// used instead of a file that can't be read. Keeps a copy of a file
    /// that could.
    pub fn load(dir: &Path, cfg: &Config) -> Loaded {
        let path = file_path(dir);
        let (bytes, baseline) = match atomic::read_with_baseline(&path) {
            Ok((Some(bytes), baseline)) => (bytes, baseline),
            Ok((None, baseline)) => {
                return Loaded {
                    actions: Self::standard(),
                    baseline,
                    problem: dir.join(LAST_GOOD_FILE).exists().then_some(Problem::Gone),
                };
            }
            Err(e) => {
                // Unknown content: no save may replace it by accident.
                let baseline = FileBaseline::of_bytes(b"\0unreadable", None);
                return Self::fallback(dir, cfg, baseline, e.to_string());
            }
        };
        match Self::parse_bytes(&bytes, dir, cfg) {
            Ok(actions) => {
                keep_last_good(dir, &bytes);
                let unknown: Vec<String> = actions.extra.keys().cloned().collect();
                Loaded {
                    actions,
                    baseline,
                    problem: (!unknown.is_empty()).then_some(Problem::UnknownTables(unknown)),
                }
            }
            Err(why) => Self::fallback(dir, cfg, baseline, why),
        }
    }

    /// Read the list as the file has it now, and write nothing. No file is
    /// the standard list; one that can't be used is an error.
    pub fn read(dir: &Path, cfg: &Config) -> Result<Self, String> {
        let parsed = match std::fs::read(file_path(dir)) {
            Ok(bytes) => Self::parse_bytes(&bytes, dir, cfg),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::standard()),
            Err(e) => Err(e.to_string()),
        };
        parsed.map_err(|why| format!("{FILE} has an error: {why}"))
    }

    fn fallback(dir: &Path, cfg: &Config, baseline: FileBaseline, why: String) -> Loaded {
        tracing::warn!(error = %why, "actions.toml can't be used");
        let last_good = Self::last_good(dir, cfg);
        let standard = last_good.is_none();
        Loaded {
            actions: last_good.unwrap_or_else(Self::standard),
            baseline,
            problem: Some(Problem::Unreadable { why, standard }),
        }
    }

    /// The last version of the file that could be read.
    pub fn last_good(dir: &Path, cfg: &Config) -> Option<Self> {
        let bytes = std::fs::read(dir.join(LAST_GOOD_FILE)).ok()?;
        Self::parse_bytes(&bytes, dir, cfg).ok()
    }

    pub fn parse_bytes(bytes: &[u8], dir: &Path, cfg: &Config) -> Result<Self, String> {
        let text = std::str::from_utf8(bytes)
            .map_err(|e| format!("not valid UTF-8 (at byte {})", e.valid_up_to()))?;
        Self::parse(text, dir, cfg)
    }

    /// Parse the file: each entry on its own, so one mistake costs one
    /// action. An error means nothing in it can be used.
    pub fn parse(text: &str, dir: &Path, cfg: &Config) -> Result<Self, String> {
        let mut table = text
            .parse::<toml::Table>()
            .map_err(|e| syntax_error(text, &e))?;
        let mut list = |key: &str| match table.remove(key) {
            None => Ok(Vec::new()),
            Some(toml::Value::Array(values)) => Ok(values),
            Some(_) => Err(format!("\"{key}\" must be written as [[{key}]]")),
        };
        let raw_rows = list("action")?;
        let raw_connections = list("connection")?;
        if raw_rows.is_empty() {
            return Err("there is no [[action]] in it".into());
        }
        let raw_screen = table.remove("screen");
        let mut rows: Vec<Item<Entry>> = Vec::new();
        for raw in raw_rows {
            let item = match parse_entry(&raw) {
                Err(why) => Item::Broken { raw, why },
                Ok(_) if rows.len() >= MAX_ACTIONS => Item::Broken {
                    raw,
                    why: format!("The list ends after {MAX_ACTIONS} actions."),
                },
                Ok(entry) if rows.iter().any(|r| item_id(r) == Some(&entry.id)) => Item::Broken {
                    why: format!("The id \"{}\" is used twice.", entry.id),
                    raw,
                },
                Ok(entry) => Item::Ok(entry),
            };
            rows.push(item);
        }
        Ok(Self {
            rows,
            connections: parse_connections(raw_connections, dir, cfg),
            screen: raw_screen.and_then(parse_screen),
            extra: table,
        })
    }

    /// Judge the connections again after one was added, removed or edited:
    /// of two for one provider neither is used, until one is gone.
    pub fn recheck_connections(&mut self, dir: &Path, cfg: &Config) {
        let raw = std::mem::take(&mut self.connections)
            .into_iter()
            .map(|item| match item {
                Item::Ok(connection) => connection_value(&connection),
                Item::Broken { raw, .. } => raw,
            })
            .collect();
        self.connections = parse_connections(raw, dir, cfg);
    }

    /// Take a connection out. One that was refused only because of it can
    /// be used again.
    pub fn remove_connection(&mut self, index: usize, dir: &Path, cfg: &Config) {
        let removed = self.connections.remove(index);
        let Some((kind, _)) = key_home(&removed) else {
            return;
        };
        let raw: Vec<toml::Value> = self
            .connections
            .iter()
            .filter_map(|item| match item {
                Item::Broken { raw, .. } if raw_kind(raw) == Some(&kind) => Some(raw.clone()),
                _ => None,
            })
            .collect();
        let mut judged = parse_connections(raw, dir, cfg).into_iter();
        for item in &mut self.connections {
            if matches!(item, Item::Broken { raw, .. } if raw_kind(raw) == Some(&kind)) {
                *item = judged.next().expect("one for each");
            }
        }
    }

    pub fn to_toml(&self) -> Result<String, TranslateError> {
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Row<'a> {
            Entry(&'a Entry),
            Raw(&'a toml::Value),
        }
        #[derive(Serialize)]
        struct File<'a> {
            action: Vec<Row<'a>>,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            connection: Vec<toml::Value>,
            #[serde(skip_serializing_if = "Option::is_none")]
            screen: Option<toml::Value>,
            #[serde(flatten)]
            extra: &'a toml::Table,
        }
        let failed =
            |e: toml::ser::Error| TranslateError::Config(format!("writing actions.toml: {e}"));
        let screen = match &self.screen {
            Some(Item::Ok(screen)) => Some(screen.to_value().map_err(failed)?),
            Some(Item::Broken { raw, .. }) => Some(raw.clone()),
            None => None,
        };
        let file = File {
            action: self
                .rows
                .iter()
                .map(|row| match row {
                    Item::Ok(entry) => Row::Entry(entry),
                    Item::Broken { raw, .. } => Row::Raw(raw),
                })
                .collect(),
            connection: self
                .connections
                .iter()
                .map(|item| match item {
                    Item::Ok(connection) => connection_value(connection),
                    Item::Broken { raw, .. } => raw.clone(),
                })
                .collect(),
            screen,
            extra: &self.extra,
        };
        toml::to_string_pretty(&file).map_err(failed)
    }

    /// Write the list, but only over the version `baseline` describes.
    /// What a rewrite would drop from that version is kept in a backup
    /// first. Returns what is on disk now, and how to undo it.
    pub fn save(
        &self,
        dir: &Path,
        baseline: &FileBaseline,
    ) -> Result<(FileBaseline, SavedOver), TranslateError> {
        let text = self.to_toml()?;
        let path = file_path(dir);
        let (previous, disk) = atomic::read_with_baseline(&path)
            .map_err(|e| TranslateError::Config(format!("reading {}: {e}", path.display())))?;
        if !baseline.same_content(&disk) {
            return Err(TranslateError::FileConflict(path.display().to_string()));
        }
        if let Some(bytes) = previous.as_deref() {
            let usable = Self::parse_bytes(bytes, dir, &Config::default()).is_ok();
            let kept = if usable {
                atomic::backup_if_lossy(&path, bytes)
            } else {
                atomic::backup(&path, bytes).map(Some)
            };
            kept.map_err(|e| {
                TranslateError::Config(format!(
                    "nothing was saved: keeping a copy of {} failed ({e})",
                    path.display()
                ))
            })?;
        }
        let committed = atomic::commit_text(
            &path,
            baseline,
            CommitOp::Write(text.as_bytes()),
            TranslateError::Config,
        )?;
        let last_good = std::fs::read(dir.join(LAST_GOOD_FILE)).ok();
        keep_last_good(dir, text.as_bytes());
        Ok((
            committed,
            SavedOver {
                dir: dir.to_path_buf(),
                path,
                committed,
                previous,
                last_good,
            },
        ))
    }
}

/// What [`Actions::save`] replaced, for putting it back when the rest of
/// the same Settings save fails.
#[derive(Debug)]
pub struct SavedOver {
    dir: PathBuf,
    path: PathBuf,
    committed: FileBaseline,
    previous: Option<Vec<u8>>,
    last_good: Option<Vec<u8>>,
}

impl SavedOver {
    /// Put the old list back. Refused, like any save, when another
    /// program changed the file meanwhile.
    pub fn undo(self) -> Result<(), TranslateError> {
        let op = match self.previous.as_deref() {
            Some(bytes) => CommitOp::Write(bytes),
            None => CommitOp::Remove,
        };
        atomic::commit_text(&self.path, &self.committed, op, TranslateError::Config)?;
        let copy = self.dir.join(LAST_GOOD_FILE);
        match self.last_good {
            Some(bytes) => keep_last_good(&self.dir, &bytes),
            // Without it, the missing file would look deleted by hand.
            None => {
                if let Err(e) = std::fs::remove_file(&copy) {
                    tracing::warn!(error = %e, "removing the copy of actions.toml failed");
                }
            }
        }
        Ok(())
    }
}

/// Keep `bytes` as the last version that worked. Best effort: it only
/// matters when the file breaks later.
fn keep_last_good(dir: &Path, bytes: &[u8]) {
    let path = dir.join(LAST_GOOD_FILE);
    let written = atomic::current_baseline(&path)
        .map_err(|e| TranslateError::Config(e.to_string()))
        .and_then(|disk| {
            if disk.matches_bytes(Some(bytes)) {
                return Ok(());
            }
            atomic::commit_text(&path, &disk, CommitOp::Write(bytes), TranslateError::Config)
                .map(|_| ())
        });
    if let Err(e) = written {
        tracing::warn!(error = %e, "keeping a copy of actions.toml failed");
    }
}

fn raw_text<'a>(raw: &'a toml::Value, key: &str) -> Option<&'a str> {
    raw.get(key)?.as_str()
}

/// Whether a row that can't be used was meant to be a translation.
fn is_translate(raw: &toml::Value) -> bool {
    raw_text(raw, "does") == Some("translate")
        || raw_text(raw, "id")
            .and_then(standard_slot)
            .is_some_and(|slot| slot <= 5)
}

fn raw_kind(raw: &toml::Value) -> Option<&str> {
    raw_text(raw, "type")
}

/// The id of a row, broken or not.
fn item_id(item: &Item<Entry>) -> Option<&str> {
    match item {
        Item::Ok(entry) => Some(&entry.id),
        Item::Broken { raw, .. } => raw_text(raw, "id"),
    }
}

/// The best name for a row that can't be used.
pub fn broken_name(raw: &toml::Value, cfg: &Config) -> String {
    let id = raw_text(raw, "id").unwrap_or_default();
    if standard_slot(id).is_some() {
        let mut entry = Entry::standard(id);
        entry.name = raw_text(raw, "name").map(String::from);
        return entry.display_name(cfg);
    }
    ["name", "language", "id"]
        .into_iter()
        .find_map(|key| raw_text(raw, key).map(str::trim).filter(|t| !t.is_empty()))
        .unwrap_or("Unnamed action")
        .to_string()
}

const KNOWN_VALUES: [(&str, &[&str]); 2] = [
    (
        "does",
        &["translate", "fix_grammar", "rewrite", "instruction", "ask"],
    ),
    ("output", &["copy", "review", "replace"]),
];

fn parse_entry(raw: &toml::Value) -> Result<Entry, String> {
    let Some(table) = raw.as_table() else {
        return Err("It isn't written as [[action]].".into());
    };
    for (key, known) in KNOWN_VALUES {
        if let Some(value) = raw_text(raw, key).filter(|v| !known.contains(v)) {
            return Err(format!("\"{key}\" can't be \"{value}\" in this version."));
        }
    }
    let mut table = table.clone();
    // A shortcut that can't be read switches only itself off.
    let hotkey = table.remove("hotkey");
    let readable = hotkey
        .clone()
        .and_then(|value| value.try_into::<ActionHotkey>().ok());
    let mut entry: Entry = table
        .try_into()
        .map_err(|e: toml::de::Error| sentence(e.message()))?;
    // Reading them into an entry turns dates into text.
    for (key, value) in &mut entry.extra {
        if let Some(raw) = raw.get(key) {
            *value = raw.clone();
        }
    }
    if readable.is_none() {
        if let Some(value) = hotkey {
            entry.extra.insert("hotkey".into(), value);
        }
    }
    entry.hotkey = readable;
    match entry.problem() {
        Some(why) => Err(why),
        None => Ok(entry),
    }
}

impl Screen {
    fn if_any(self) -> Option<Self> {
        (self.hotkey.is_some() || !self.extra.is_empty()).then_some(self)
    }

    fn to_value(&self) -> Result<toml::Value, toml::ser::Error> {
        let mut table = self.extra.clone();
        if let Some(hotkey) = &self.hotkey {
            table.insert("hotkey".into(), toml::Value::try_from(hotkey)?);
        }
        Ok(toml::Value::Table(table))
    }
}

/// `[screen]`. A mistake in it switches off only its shortcut.
fn parse_screen(raw: toml::Value) -> Option<Item<Screen>> {
    let Some(table) = raw.as_table() else {
        let why = "\"screen\" must be written as [screen].".into();
        return Some(Item::Broken { raw, why });
    };
    let mut extra = table.clone();
    match extra.remove("hotkey").map(ActionHotkey::deserialize) {
        Some(Err(e)) => {
            let why = format!(
                "The shortcut in actions.toml can't be read: {}.",
                e.message().trim().trim_end_matches('.')
            );
            Some(Item::Broken { raw, why })
        }
        read => {
            let hotkey = read.and_then(Result::ok);
            Screen { hotkey, extra }.if_any().map(Item::Ok)
        }
    }
}

/// "line 3, column 8: expected `]`", without the excerpt the parser draws.
fn syntax_error(text: &str, error: &toml::de::Error) -> String {
    let before = error
        .span()
        .and_then(|span| text.get(..span.start))
        .unwrap_or_default();
    let line = before.matches('\n').count() + 1;
    let column = before.chars().rev().take_while(|c| *c != '\n').count() + 1;
    let message = error
        .message()
        .trim()
        .trim_end_matches('.')
        .replace('\n', ", ");
    format!("line {line}, column {column}: {message}")
}

/// A parser message as a sentence.
fn sentence(message: &str) -> String {
    let message = message.trim().trim_end_matches('.');
    let mut chars = message.chars();
    match chars.next() {
        Some(c) => format!("{}{}.", c.to_uppercase(), chars.as_str()),
        None => "It can't be read.".into(),
    }
}

fn parse_connections(raw: Vec<toml::Value>, dir: &Path, cfg: &Config) -> Vec<Item<ProviderConfig>> {
    let twice = |kind: Option<&str>| {
        kind.is_some_and(|kind| raw.iter().filter(|r| raw_kind(r) == Some(kind)).count() > 1)
    };
    let mut items = Vec::with_capacity(raw.len());
    for value in &raw {
        items.push(match raw_kind(value).filter(|kind| twice(Some(kind))) {
            Some(kind) => Item::Broken {
                raw: value.clone(),
                why: format!("{} is listed twice. Keep one.", provider_name(kind)),
            },
            None => match parse_connection(value, dir, cfg) {
                Ok(connection) => Item::Ok(connection),
                Err(why) => Item::Broken {
                    raw: value.clone(),
                    why,
                },
            },
        });
    }
    items
}

/// Read a `[[connection]]` as a `[provider]` table, so it gets the same
/// defaults and checks, with a key place of its own.
fn parse_connection(raw: &toml::Value, dir: &Path, cfg: &Config) -> Result<ProviderConfig, String> {
    let table = raw
        .as_table()
        .ok_or("It isn't written as [[connection]].")?;
    let kind = raw_kind(raw).ok_or("\"type\" is missing.")?;
    if let Some(key) = table.get("api_key") {
        let only_known = key
            .as_table()
            .is_some_and(|t| t.keys().all(|k| k == "source" || k == "env_var"));
        if !only_known {
            return Err("Only \"source\" and \"env_var\" are allowed here.".into());
        }
    }
    let text = toml::to_string(&toml::Table::from_iter([(
        "provider".to_string(),
        raw.clone(),
    )]))
    .map_err(|e| e.to_string())?;
    let mut provider = Config::from_toml_str(&text, Path::new(FILE))
        .map_err(|e| sentence(&plain_error(&e)))?
        .provider;
    if !matches!(
        provider.api_key.source.as_str(),
        "keychain" | "file" | "env"
    ) {
        return Err("\"source\" must be keychain, file or env.".into());
    }
    bind_credential_place(&mut provider, kind, dir, cfg);
    Ok(provider)
}

/// The message of a config error, without the location in a file the user
/// doesn't have.
fn plain_error(error: &TranslateError) -> String {
    let text = match error {
        TranslateError::Config(message) => message.clone(),
        other => other.to_string(),
    };
    text.trim_start_matches(&format!("parsing {FILE}: "))
        .to_string()
}

/// Point a connection at the one place its key may live. The keychain
/// service is the main one's, so config folders that keep their keys
/// apart keep these apart too.
pub fn bind_credential_place(provider: &mut ProviderConfig, kind: &str, dir: &Path, cfg: &Config) {
    let place = credential_place(kind);
    let key = &mut provider.api_key;
    key.service = cfg.provider.api_key.service.clone();
    key.path = if key.source == "file" {
        crate::secrets::FileSecrets::keyfile_path(dir, &place)
            .to_string_lossy()
            .into_owned()
    } else {
        String::new()
    };
    key.account = place;
}

/// A connection as it is written: never an account, a service or a path.
fn connection_value(connection: &ProviderConfig) -> toml::Value {
    let mut key = toml::Table::new();
    key.insert("source".into(), connection.api_key.source.clone().into());
    if connection.api_key.source == "env" {
        key.insert("env_var".into(), connection.api_key.env_var.clone().into());
    }
    let mut table = toml::Table::new();
    table.insert("type".into(), connection.kind.clone().into());
    table.insert("model".into(), connection.model.clone().into());
    table.insert("base_url".into(), connection.base_url.clone().into());
    table.insert(
        "timeout_seconds".into(),
        i64::try_from(connection.timeout_seconds)
            .unwrap_or(i64::MAX)
            .into(),
    );
    table.insert("api_key".into(), key.into());
    table.into()
}

/// The provider types whose stored key must be deleted before `new` is
/// saved over `old`. A key belongs to one address: it stays when the
/// entries of that type don't change, or when all of them, old and new,
/// have the same address and the same storage. While the storage is
/// another one, nobody keeps track of the address a stored key is for. It
/// goes with the last entry of its type.
pub fn stale_keys(old: &Actions, new: &Actions) -> Vec<String> {
    fn of_kind<'a>(
        actions: &'a Actions,
        kind: &'a str,
    ) -> impl Iterator<Item = (&'a Item<ProviderConfig>, KeyHome)> {
        actions.connections.iter().filter_map(move |item| {
            let (own, home) = key_home(item)?;
            (own == kind).then_some((item, home))
        })
    }
    let mut kinds: Vec<String> = Vec::new();
    let gone = |kind: &str| of_kind(new, kind).next().is_none();
    let left = old
        .connections
        .iter()
        .filter_map(key_home)
        .filter(|(kind, _)| gone(kind));
    for (kind, home) in new.connections.iter().filter_map(key_home).chain(left) {
        if crate::llm::profiles::provider_profile(&kind).is_err() {
            continue;
        }
        let unchanged = of_kind(old, &kind)
            .map(|(item, _)| item)
            .eq(of_kind(new, &kind).map(|(item, _)| item));
        let same_home = !gone(&kind)
            && of_kind(old, &kind).next().is_some()
            && of_kind(old, &kind)
                .chain(of_kind(new, &kind))
                .all(|(_, other)| other == home);
        if !unchanged && !same_home && !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    kinds
}

/// What a stored key was saved for: an address and a storage.
type KeyHome = (String, String);

/// Provider type of a connection, also of a broken one, and what its key
/// is for.
fn key_home(item: &Item<ProviderConfig>) -> Option<(String, KeyHome)> {
    let provider = match item {
        Item::Ok(connection) => connection.clone(),
        Item::Broken { raw, .. } => {
            let kind = raw_kind(raw)?.trim().to_string();
            let default = crate::llm::profiles::provider_profile(&kind)
                .map(|p| p.default_base_url)
                .unwrap_or_default();
            let mut provider = ProviderConfig {
                base_url: raw_text(raw, "base_url").unwrap_or(default).to_string(),
                kind,
                ..ProviderConfig::default()
            };
            if let Some(source) = raw.get("api_key").and_then(|key| raw_text(key, "source")) {
                provider.api_key.source = source.to_string();
            }
            provider
        }
    };
    let home = (address(&provider), provider.api_key.source.clone());
    Some((provider.kind, home))
}

// ===================================================================
// Finding an action by typing
// ===================================================================

/// Lower case without accents: "Türkçe" and "turkce" compare equal.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            // Combining marks ("e" + U+0301).
            '\u{300}'..='\u{36f}' => {}
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            'þ' => out.push_str("th"),
            c => out.push(fold_letter(c)),
        }
    }
    out
}

/// A Latin letter without its accent; anything else as it is.
pub fn fold_letter(c: char) -> char {
    match c {
        'à'..='å'
        | 'ā'
        | 'ă'
        | 'ą'
        | 'ǎ'
        | 'ạ'
        | 'ả'
        | 'ấ'
        | 'ầ'
        | 'ẩ'
        | 'ẫ'
        | 'ậ'
        | 'ắ'
        | 'ằ'
        | 'ẳ'
        | 'ẵ'
        | 'ặ' => 'a',
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => 'c',
        'ď' | 'đ' | 'ð' => 'd',
        'è'..='ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ' => {
            'e'
        }
        'ĝ' | 'ğ' | 'ġ' | 'ģ' => 'g',
        'ĥ' | 'ħ' => 'h',
        'ì'..='ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' | 'ỉ' | 'ị' => 'i',
        'ĵ' => 'j',
        'ķ' => 'k',
        'ĺ' | 'ļ' | 'ľ' | 'ŀ' | 'ł' => 'l',
        'ñ' | 'ń' | 'ņ' | 'ň' => 'n',
        'ò'..='ö'
        | 'ø'
        | 'ō'
        | 'ŏ'
        | 'ő'
        | 'ơ'
        | 'ọ'
        | 'ỏ'
        | 'ố'
        | 'ồ'
        | 'ổ'
        | 'ỗ'
        | 'ộ'
        | 'ớ'
        | 'ờ'
        | 'ở'
        | 'ỡ'
        | 'ợ' => 'o',
        'ŕ' | 'ŗ' | 'ř' => 'r',
        'ś' | 'ŝ' | 'ş' | 'š' | 'ș' => 's',
        'ţ' | 'ť' | 'ŧ' | 'ț' => 't',
        'ù'..='ü'
        | 'ũ'
        | 'ū'
        | 'ŭ'
        | 'ů'
        | 'ű'
        | 'ų'
        | 'ư'
        | 'ụ'
        | 'ủ'
        | 'ứ'
        | 'ừ'
        | 'ử'
        | 'ữ'
        | 'ự' => 'u',
        'ŵ' => 'w',
        'ý' | 'ÿ' | 'ŷ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
        'ź' | 'ż' | 'ž' => 'z',
        c => c,
    }
}

/// The rows that match `query`, best first: start of the name, start of a
/// word or of the language code, anywhere. Ignores case and accents. An
/// empty query keeps the whole list in its order.
pub fn find(rows: &[PickerRow], query: &str) -> Vec<usize> {
    let query = fold(query.trim());
    if query.is_empty() {
        return (0..rows.len()).collect();
    }
    let mut hits: Vec<(u8, usize)> = rows
        .iter()
        .enumerate()
        .filter_map(|(i, row)| rank(row, &query).map(|rank| (rank, i)))
        .collect();
    hits.sort_unstable();
    hits.into_iter().map(|(_, i)| i).collect()
}

fn rank(row: &PickerRow, query: &str) -> Option<u8> {
    let name = fold(&row.name);
    if name.starts_with(query) {
        return Some(0);
    }
    let code = row.translate && fold(&row.tag).starts_with(query);
    let mut in_name = name.match_indices(query).map(|(at, _)| at).peekable();
    let anywhere = in_name.peek().is_some();
    let word = in_name.any(|at| {
        name[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_alphanumeric())
    });
    if word || code {
        Some(1)
    } else if anywhere {
        Some(2)
    } else {
        None
    }
}

// ===================================================================
// The instruction's cost
// ===================================================================

/// About how many tokens an instruction adds to every request.
pub fn instruction_tokens(instruction: &str) -> usize {
    crate::split::weight(instruction.trim()).div_ceil(4)
}

/// Also what `Shorter` does to a result.
pub const SHORTEN: (&str, &str) = (
    "Shorten",
    "Shorten the text by about half. Keep every fact, name and number. Keep the language.",
);
/// Also what `More formal` does to a result.
pub const MORE_FORMAL: (&str, &str) = (
    "More formal",
    "Make the text more formal and polite. Keep its meaning, language and length.",
);

/// Instructions offered under **Add action**.
pub const PRESETS: [(&str, &str); 5] = [
    SHORTEN,
    MORE_FORMAL,
    (
        "Bullet points",
        "Summarize the text in at most five bullet points, in its language.",
    ),
    (
        "Explain simply",
        "Explain the text in plain words for someone new to the subject, in its language.",
    ),
    (
        "Reply politely",
        "Write a short, polite reply to this message, in its language.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> &'static Path {
        Path::new("/config")
    }

    fn parse(text: &str) -> Actions {
        Actions::parse(text, dir(), &Config::default()).unwrap()
    }

    fn names(actions: &Actions, cfg: &Config) -> Vec<String> {
        actions
            .rows_for_picker(cfg)
            .into_iter()
            .map(|r| r.name)
            .collect()
    }

    fn why(actions: &Actions, position: usize) -> &str {
        match &actions.rows[position] {
            Item::Broken { why, .. } => why,
            Item::Ok(entry) => panic!("{} is usable", entry.id),
        }
    }

    /// An action called `x` with these lines, and these connections.
    fn one(lines: &str, rest: &str) -> Actions {
        parse(&format!(
            "[[action]]\nid = \"x\"\nname = \"X\"\ndoes = \"rewrite\"\n{lines}\n{rest}"
        ))
    }

    fn refusal(actions: &Actions, cfg: &Config) -> String {
        actions.prepare("x", cfg).unwrap_err().to_string()
    }

    // --- the standard list ---

    #[test]
    fn the_standard_list_is_the_eight_slots() {
        let mut cfg = Config::default();
        cfg.languages.slot_2.label = "Svenska".into();
        cfg.languages.slot_2.code = "sv".into();
        let actions = Actions::standard();
        assert!(actions.is_standard_order());
        for (i, id) in STANDARD_IDS.iter().enumerate() {
            let slot = i as u8 + 1;
            let prepared = actions.prepare(id, &cfg).unwrap();
            assert_eq!(prepared.slot, slot);
            assert_eq!(prepared.output, Output::Copy);
            assert_eq!(
                format!("{:?}", prepared.intent),
                format!("{:?}", decide_intent(slot, &cfg).unwrap())
            );
            assert_eq!(
                toml::to_string(&*prepared.cfg).unwrap(),
                toml::to_string(&cfg).unwrap(),
                "nothing about the request differs"
            );
        }
        let rows = actions.rows_for_picker(&cfg);
        let shown: Vec<(&str, &str)> = rows
            .iter()
            .map(|r| (r.name.as_str(), r.tag.as_str()))
            .collect();
        let today: Vec<(&str, &str)> = crate::ui::prompt::SLOTS
            .into_iter()
            .map(|s| crate::ui::prompt::slot_strings(s, &cfg))
            .collect();
        assert_eq!(shown, today);
        assert!(rows
            .iter()
            .all(|r| r.blocked.is_none() && r.destination.is_none() && !r.review));
    }

    // --- the file ---

    const WIDE: &str = r#"
colours = ["red"]

[[action]]
id = "rewrite"

[[action]]
id = "slot_2"
name = "not used"
priority = 3

[[action]]
id = "broken"
does = "summarize"
whatever = { deep = [1, 2] }

[[action]]
id = "kundenmail-de"
name = "Kundenmail DE"
does = "translate"
language = "German, friendly, formal address"
code = "de"
output = "replace"
hotkey = { modifier = "cmd", option = true, shift = true, key = "K" }

[[action]]
id = "bullets"
name = "Bullet points"
does = "instruction"
instruction = """
Summarize the text.
Use bullets."""
output = "review"
glossary = true

[[connection]]
type = "openai"
[connection.api_key]
source = "file"

[[connection]]
type = "gemini"
base_url = "http://nowhere.example.com"

[acton]
id = "x"
"#;

    #[test]
    fn a_round_trip_keeps_order_unknown_keys_and_broken_rows() {
        let first = parse(WIDE);
        let again = parse(&first.to_toml().unwrap());
        assert_eq!(first, again);
        let cfg = Config::default();
        assert_eq!(
            names(&first, &cfg),
            [
                "Rewrite",
                "Deutsch",
                "broken",
                "Kundenmail DE",
                "Bullet points"
            ]
        );
        let text = first.to_toml().unwrap();
        for kept in [
            "priority = 3",
            "whatever",
            "colours",
            "[acton]",
            "nowhere.example.com",
        ] {
            assert!(text.contains(kept), "{kept} is missing from\n{text}");
        }
        assert!(!text.contains("/config"), "no path is written:\n{text}");
        assert!(!text.contains("openai-actions"), "no account:\n{text}");
        assert_eq!(
            why(&first, 2),
            "\"does\" can't be \"summarize\" in this version."
        );
        assert!(matches!(
            &first.connections[1],
            Item::Broken { why, .. } if why.contains("HTTPS")
        ));
        let slot_2 = first.rows[1].ok().unwrap();
        assert_eq!(
            slot_2.notes(),
            [
                "Not known to this version: priority.",
                "Not used here: name. The language in config.toml counts."
            ]
        );
    }

    #[test]
    fn values_of_a_later_version_are_written_back_as_they_were() {
        let text = "[[action]]\nid = \"slot_1\"\nsince = 2026-01-01\n\
                    at = [07:32:00, {on = 1979-05-27T07:32:00Z}]\nweight = 2.5\n";
        let written = parse(text).to_toml().unwrap();
        let raw = |text: &str| text.parse::<toml::Table>().unwrap();
        assert_eq!(raw(&written), raw(text), "{written}");
    }

    /// `mail` was renamed, and its first name given to another action.
    #[test]
    fn a_name_as_it_is_written_wins_over_an_old_id() {
        let own = |id: &str, name: &str| {
            format!(
                "[[action]]\nid = \"{id}\"\nname = \"{name}\"\ndoes = \"instruction\"\n\
                 instruction = \"x\"\n"
            )
        };
        let cfg = Config::default();
        let list = parse(&(own("mail", "Old") + &own("mail-2", "mail")));
        let id = |called: &str| list.prepare_called(called, &cfg).map(|run| run.id);
        assert_eq!(id("mail").unwrap(), "mail-2");
        assert_eq!(id("old").unwrap(), "mail");
        assert_eq!(id("mail-2").unwrap(), "mail-2");
        assert_eq!(
            id("MAIL").unwrap_err(),
            "Two actions are called \"MAIL\". Use one of: Old, mail-2"
        );
        // Equal names: each has its id.
        let list = parse(&(own("mail", "Mail") + &own("mail-2", "Mail")));
        let id = |called: &str| list.prepare_called(called, &cfg).map(|run| run.id);
        assert!(id("Mail").is_err());
        assert_eq!(id("mail").unwrap(), "mail");
        assert_eq!(id("mail-2").unwrap(), "mail-2");
    }

    #[test]
    fn one_bad_entry_of_ten_keeps_its_place_and_the_others_run() {
        let mut text = String::new();
        for i in 1..=10 {
            let does = if i == 4 { "fly" } else { "fix_grammar" };
            text += &format!("[[action]]\nid = \"a{i}\"\nname = \"A{i}\"\ndoes = \"{does}\"\n");
        }
        let actions = parse(&text);
        let cfg = Config::default();
        let rows = actions.rows_for_picker(&cfg);
        assert_eq!(rows.len(), 10);
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.name, format!("A{}", i + 1));
            assert_eq!(row.blocked.is_some(), i == 3);
            assert_eq!(actions.prepare(&row.id, &cfg).is_ok(), i != 3);
        }
        assert_eq!(
            rows[3].blocked.as_deref(),
            Some(
                "A4 can't run: \"does\" can't be \"fly\" in this version. Open Settings, Actions."
            )
        );
    }

    #[test]
    fn invalid_entries_say_what_is_wrong() {
        let long = "x".repeat(MAX_INSTRUCTION_CHARS + 1);
        for (entry, reason) in [
            ("name = \"x\"".to_string(), "Missing field `id`."),
            ("id = \"a\"".into(), "\"does\" is missing."),
            (
                "id = \"slot_1\"\ndoes = \"ask\"".into(),
                "\"slot_1\" is a standard action. Remove \"does\" or use another id.",
            ),
            (
                "id = \"a\"\ndoes = \"translate\"".into(),
                "It has no language.",
            ),
            (
                "id = \"a\"\ndoes = \"instruction\"\nname = \"A\"\ninstruction = \"  \"".into(),
                "It has no instruction.",
            ),
            (
                "id = \"a\"\ndoes = \"instruction\"\ninstruction = \"Do it.\"".into(),
                "It needs a name.",
            ),
            (
                format!(
                    "id = \"a\"\nname = \"A\"\ndoes = \"instruction\"\ninstruction = \"{long}\""
                ),
                "The instruction is longer than 4,000 characters.",
            ),
            (
                "id = \"a\"\ndoes = \"ask\"\noutput = \"append\"".into(),
                "\"output\" can't be \"append\" in this version.",
            ),
        ] {
            assert_eq!(why(&parse(&format!("[[action]]\n{entry}")), 0), reason);
        }
        let twice = parse("[[action]]\nid = \"rewrite\"\n[[action]]\nid = \"rewrite\"\n");
        assert!(twice.rows[0].ok().is_some(), "the first one works");
        assert_eq!(why(&twice, 1), "The id \"rewrite\" is used twice.");
    }

    #[test]
    fn an_action_that_asks_copies_instead_of_replacing() {
        let cfg = Config::default();
        for toml in [
            "[[action]]\nid = \"custom\"\noutput = \"replace\"\n",
            "[[action]]\nid = \"mine\"\nname = \"Mine\"\ndoes = \"ask\"\noutput = \"replace\"\n",
        ] {
            let actions = parse(toml);
            let entry = actions.rows[0].ok().unwrap();
            assert_eq!(
                entry.notes(),
                [
                    "Its result is copied. Only an action with a saved instruction can replace \
                      the selection."
                ]
            );
            let prepared = actions.prepare(&entry.id, &cfg).unwrap();
            assert_eq!(prepared.output, Output::Copy);
            assert!(actions.to_toml().unwrap().contains("\"replace\""), "kept");
        }
        let actions = parse("[[action]]\nid = \"rewrite\"\noutput = \"replace\"\n");
        assert_eq!(actions.rows[0].ok().unwrap().result(), Output::Replace);
    }

    #[test]
    fn a_shortcut_that_cannot_be_used_never_disables_its_action() {
        let actions = one("hotkey = \"cmd+k\"", "");
        let entry = actions.rows[0].ok().unwrap();
        assert_eq!(entry.hotkey, None);
        assert_eq!(
            entry.notes(),
            ["The shortcut in actions.toml can't be read, so it is off."]
        );
        assert!(actions.to_toml().unwrap().contains("cmd+k"), "kept");

        let mut entry = entry.clone();
        entry.set_hotkey(None);
        assert!(entry.extra.is_empty(), "nothing is left of it");

        let key = |modifier: &str, option, shift, key: &str| ActionHotkey {
            modifier: modifier.into(),
            option,
            shift,
            key: key.into(),
        };
        assert_eq!(key("cmd", true, true, "K").problem(), None);
        assert_eq!(key("ctrl", false, true, "K").problem(), None);
        for bad in [
            key("cmd", false, false, "K"),
            key("cmd", true, true, "F5"),
            key("hyper", true, true, "K"),
            // Option is Alt, so this is one modifier.
            key("alt", true, false, "K"),
            key("cmd", true, true, ""),
        ] {
            assert!(bad.problem().is_some(), "{bad:?}");
        }
    }

    #[test]
    fn a_list_longer_than_the_picker_shows_is_kept() {
        let text: String = (0..101)
            .map(|i| format!("[[action]]\nid = \"a{i}\"\ndoes = \"ask\"\n"))
            .collect();
        let actions = parse(&text);
        assert_eq!(actions.rows.len(), 101);
        assert_eq!(why(&actions, 99), "The list ends after 99 actions.");
        assert_eq!(actions.rows_for_picker(&Config::default()).len(), 99);
        assert_eq!(parse(&actions.to_toml().unwrap()), actions);
    }

    #[test]
    fn new_ids_are_readable_unique_and_never_standard() {
        let actions = parse("[[action]]\nid = \"turkce\"\ndoes = \"ask\"\n");
        assert_eq!(actions.new_id("Kundenmail DE!"), "kundenmail-de");
        assert_eq!(actions.new_id("Türkçe"), "turkce-2");
        assert_eq!(actions.new_id("Rewrite"), "rewrite-2");
        assert_eq!(actions.new_id("日本語"), "action");
    }

    #[test]
    fn missing_standard_actions_are_found_by_id_even_when_broken() {
        let actions =
            parse("[[action]]\nid = \"custom\"\n[[action]]\nid = \"slot_1\"\noutput = \"fax\"\n");
        assert_eq!(
            actions.missing_standard(),
            [
                "slot_2",
                "slot_3",
                "slot_4",
                "slot_5",
                "fix_grammar",
                "rewrite"
            ]
        );
    }

    // --- running an action ---

    #[test]
    fn an_own_action_sends_what_its_standard_counterpart_would() {
        let cfg = Config::default();
        let actions = parse(
            r#"
[[action]]
id = "de"
does = "translate"
language = "German, informal"
code = "de"

[[action]]
id = "mail"
name = "Kundenmail DE"
does = "translate"
language = "German, formal"

[[action]]
id = "bullets"
name = "Bullet points"
does = "instruction"
instruction = "  Use {{ bullets }}. "

[[action]]
id = "ask"
name = "Ask me"
does = "ask"

[[action]]
id = "fix_grammar"
name = "Tidy up"
"#,
        );
        let run = |id: &str| {
            let prepared = actions.prepare(id, &cfg).unwrap();
            assert_eq!(prepared.slot, if id == "fix_grammar" { 6 } else { 0 });
            match prepared.intent {
                Intent::Translate {
                    action,
                    action_label,
                    overlay_label,
                } => (action, action_label, overlay_label),
                Intent::EnterCustom => panic!("{id} asks"),
            }
        };
        let (action, label, overlay) = run("de");
        assert!(matches!(
            action,
            Action::Translate { code, label: Some(l) } if code == "de" && l == "German, informal"
        ));
        assert_eq!(label, "Translate to German, informal");
        assert_eq!(overlay, "Translating to German, informal…");
        let (action, label, overlay) = run("mail");
        assert!(matches!(action, Action::Translate { code, .. } if code.is_empty()));
        assert_eq!(label, "Kundenmail DE");
        assert_eq!(overlay, "Kundenmail DE…");
        let (action, label, _) = run("bullets");
        assert!(matches!(
            action,
            Action::Custom { instruction } if instruction == "Use {{ bullets }}."
        ));
        assert_eq!(label, "Bullet points");
        let (action, label, _) = run("fix_grammar");
        assert!(matches!(action, Action::FixGrammar));
        assert_eq!(label, "Tidy up");
        let ask = actions.prepare("ask", &cfg).unwrap();
        assert!(matches!(ask.intent, Intent::EnterCustom));
        assert_eq!(ask.name.as_deref(), Some("Ask me"));
    }

    #[test]
    fn the_glossary_is_only_ever_lowered() {
        let actions = parse(
            r#"
[[action]]
id = "plain"
name = "P"
does = "instruction"
instruction = "Do."
[[action]]
id = "terms"
name = "T"
does = "instruction"
instruction = "Do."
glossary = true
[[action]]
id = "custom"
[[action]]
id = "slot_1"
glossary = false
"#,
        );
        let mut cfg = Config::default();
        let on = |id: &str, cfg: &Config| actions.prepare(id, cfg).unwrap().cfg.glossary.enabled;
        assert!(!on("plain", &cfg), "off unless switched on");
        assert!(on("terms", &cfg));
        assert!(on("custom", &cfg), "as today");
        assert!(!on("slot_1", &cfg));
        cfg.glossary.enabled = false;
        assert!(!on("terms", &cfg), "the main switch wins");
    }

    const KINDS: [&str; 5] = ["anthropic", "openai", "gemini", "ollama", "deepseek"];

    fn main_on(kind: &str) -> Config {
        Config::from_toml_str(
            &format!("[provider]\ntype = \"{kind}\"\nmodel = \"main-model\""),
            Path::new("config.toml"),
        )
        .unwrap()
    }

    #[test]
    fn every_provider_can_serve_an_action_over_its_own_connection() {
        for main in KINDS {
            let cfg = main_on(main);
            for kind in KINDS {
                let default = crate::llm::profiles::provider_profile(kind)
                    .unwrap()
                    .default_base_url;
                for base in [default, "https://llm.example.com/v1"] {
                    let actions = one(
                        &format!("provider = \"{kind}\"\nmodel = \"own-model\""),
                        &format!(
                            "[[connection]]\ntype = \"{kind}\"\nbase_url = \"{base}\"\n\
                             timeout_seconds = 7\n[connection.api_key]\nsource = \"keychain\"\n"
                        ),
                    );
                    let prepared = actions.prepare("x", &cfg).unwrap();
                    let own = &prepared.cfg.provider;
                    assert_eq!(own.kind, kind);
                    assert_eq!(own.model, "own-model");
                    assert_eq!(own.base_url, base);
                    assert_eq!(own.timeout_seconds, 7);
                    assert_eq!(own.api_key.account, format!("{kind}-actions"));
                    assert_ne!(prepared.cfg.connection_id(), cfg.connection_id());
                    let row = &actions.rows_for_picker(&cfg)[0];
                    assert_eq!(row.destination.is_none(), base == cfg.provider.base_url);
                }
            }
        }
    }

    #[test]
    fn without_a_provider_the_main_connection_is_used() {
        let cfg = main_on("openai");
        let main = one("", "").prepare("x", &cfg).unwrap();
        assert_eq!(main.cfg.provider, cfg.provider);
        // The main type by name: the main connection with the own model.
        let same = one("provider = \"openai\"\nmodel = \"small\"", "");
        let prepared = same.prepare("x", &cfg).unwrap();
        assert_eq!(prepared.cfg.connection_id(), cfg.connection_id());
        assert_eq!(prepared.cfg.provider.model, "small");
        assert_eq!(same.rows_for_picker(&cfg)[0].destination, None);
        // Without a model of its own: the connection's.
        let entry = one(
            "provider = \"gemini\"",
            "[[connection]]\ntype = \"gemini\"\nmodel = \"theirs\"\n",
        );
        let prepared = entry.prepare("x", &cfg).unwrap();
        assert_eq!(prepared.cfg.provider.model, "theirs");
    }

    #[test]
    fn an_action_without_a_usable_connection_is_never_redirected() {
        let cfg = main_on("anthropic");
        assert_eq!(
            refusal(&one("provider = \"gemini\"", ""), &cfg),
            "X can't run: Gemini isn't set up. Open Settings, Actions."
        );
        assert_eq!(
            refusal(&one("model = \"gpt-6-luna\"", ""), &cfg),
            "X can't run: Name the provider this model belongs to. Open Settings, Actions."
        );
        assert_eq!(
            refusal(&one("provider = \"acme\"", ""), &cfg),
            "X can't run: \"acme\" isn't a provider clipt9n knows. Open Settings, Actions."
        );
        let two = "[[connection]]\ntype = \"openai\"\n[[connection]]\ntype = \"openai\"\n";
        assert_eq!(
            refusal(&one("provider = \"openai\"", two), &cfg),
            "X can't run: OpenAI is listed twice. Keep one. Open Settings, Actions."
        );
        let broken = "[[connection]]\ntype = \"openai\"\nbase_url = \"ftp://x\"\n";
        let text = refusal(&one("provider = \"openai\"", broken), &cfg);
        assert!(
            text.starts_with("X can't run: OpenAI isn't set up right"),
            "{text}"
        );
        // Also when the broken entry is of the main type.
        assert!(one("provider = \"openai\"", broken)
            .prepare("x", &main_on("openai"))
            .is_err());
    }

    #[test]
    fn a_retry_goes_where_the_action_goes_now() {
        let connection = |base: &str| {
            format!("[[connection]]\ntype = \"openai\"\nbase_url = \"{base}\"\nmodel = \"m\"\n")
        };
        const A: &str = "https://a.example.com/v1";
        const B: &str = "https://b.example.com/v1";
        let cfg = main_on("anthropic");
        let captured = one("provider = \"openai\"", &connection(A))
            .prepare("x", &cfg)
            .unwrap()
            .cfg;
        let retry = |now: &Actions, cfg: &Config| {
            now.config_for_retry("x", "X", &captured, cfg)
                .map(|cfg| cfg.provider.base_url.clone())
        };
        let moved = one("provider = \"openai\"", &connection(B));
        assert_eq!(retry(&moved, &cfg).unwrap(), B);
        assert_eq!(
            retry(&one("provider = \"openai\"", ""), &cfg).unwrap_err(),
            "X can't run: OpenAI isn't set up. Open Settings, Actions."
        );
        // Deleted, with its connection still in the list, then without.
        let mut deleted = one("provider = \"openai\"", &connection(A));
        deleted.rows = Actions::standard().rows;
        assert_eq!(retry(&deleted, &cfg).unwrap(), A);
        let mut elsewhere = moved.clone();
        elsewhere.rows = Actions::standard().rows;
        for gone in [&elsewhere, &Actions::standard()] {
            assert_eq!(
                retry(gone, &cfg).unwrap_err(),
                "X was deleted, and its connection to https://a.example.com isn't set up any \
                 more. You can still copy the original text."
            );
        }
        // Deleted, and it used the main connection.
        let over_main = one("", "").prepare("x", &cfg).unwrap().cfg;
        let standard = Actions::standard();
        assert!(standard
            .config_for_retry("x", "X", &over_main, &cfg)
            .is_ok());
        assert!(standard
            .config_for_retry("x", "X", &over_main, &main_on("openai"))
            .is_err());
    }

    #[test]
    fn a_repeated_id_never_runs_the_first_one_in_its_place() {
        let actions =
            parse("[[action]]\nid = \"rewrite\"\n[[action]]\nid = \"rewrite\"\nname = \"Again\"\n");
        let cfg = Config::default();
        assert!(actions.prepare_row(0, &cfg).unwrap().is_ok());
        assert!(actions.prepare_row(1, &cfg).unwrap().is_err());
        assert!(actions.prepare_row(2, &cfg).is_none());
    }

    #[test]
    fn a_connection_never_names_a_key_place() {
        for extra in ["account = \"openai\"", "service = \"s\"", "path = \"/k\""] {
            let actions = one(
                "provider = \"openai\"",
                &format!(
                    "[[connection]]\ntype = \"openai\"\n[connection.api_key]\n\
                     source = \"keychain\"\n{extra}\n"
                ),
            );
            let Item::Broken { why, .. } = &actions.connections[0] else {
                panic!("{extra} was accepted");
            };
            assert_eq!(why, "Only \"source\" and \"env_var\" are allowed here.");
        }
        let mut cfg = Config::default();
        cfg.provider.api_key.service = "work".into();
        let file = "[[action]]\nid = \"custom\"\n[[connection]]\ntype = \"openai\"\n\
                    [connection.api_key]\nsource = \"file\"\n";
        let actions = Actions::parse(file, dir(), &cfg).unwrap();
        let key = &actions.connection("openai").unwrap().api_key;
        assert_eq!(key.service, "work");
        assert_eq!(
            Path::new(&key.path),
            dir().join("api-key-openai-actions").as_path()
        );
    }

    #[test]
    fn a_variable_the_main_connection_reads_for_another_address_is_refused() {
        let gateway = |source: &str| {
            let mut cfg = main_on("openai");
            cfg.provider.base_url = "https://llm.example.com/v1".into();
            cfg.provider.api_key.source = source.into();
            cfg
        };
        let own = |lines: &str| {
            one(
                "provider = \"openai\"",
                &format!(
                    "[[connection]]\ntype = \"openai\"\n{lines}\n\
                     [connection.api_key]\nsource = \"env\"\n"
                ),
            )
        };
        for source in ["env", "prompt"] {
            assert_eq!(
                refusal(&own(""), &gateway(source)),
                "X can't run: OPENAI_API_KEY is also used for https://llm.example.com. \
                 Name another variable. Open Settings, Actions."
            );
        }
        // The same variable for the same address is one key for one place.
        assert!(own("base_url = \"https://llm.example.com/v1/\"")
            .prepare("x", &gateway("env"))
            .is_ok());
        // The main key is in the keychain: the variable is the action's.
        assert!(own("").prepare("x", &gateway("keychain")).is_ok());

        let id = |storage: &str, credential: &str, base: &str| ConnectionId {
            provider: "openai".into(),
            base_url: base.into(),
            storage: storage.into(),
            credential: credential.into(),
        };
        let main = id("env", "KEY", "https://a.example.com");
        assert!(uses_main_key(
            &id("env", "KEY", "https://b.example.com"),
            &main
        ));
        assert!(!uses_main_key(
            &id("env", "KEY", "https://a.example.com"),
            &main
        ));
        assert!(!uses_main_key(
            &id("env", "OTHER", "https://b.example.com"),
            &main
        ));
        let small = id("env", "key", "https://b.example.com");
        assert!(uses_main_key_on(&small, &main, true), "one variable there");
        assert!(!uses_main_key_on(&small, &main, false));
        let account = |name: &str, at: &str| id("keychain", name, at);
        let (a, b) = (account("s/A", "https://a.x"), account("s/a", "https://b.x"));
        assert!(!uses_main_key_on(&a, &b, true));
    }

    // --- which keys a save deletes ---

    fn openai_at(bases: &[&str]) -> Actions {
        let mut text = String::from("[[action]]\nid = \"custom\"\n");
        for base in bases {
            text += &format!(
                "[[connection]]\ntype = \"openai\"\nbase_url = \"{base}\"\n\
                 [connection.api_key]\nsource = \"keychain\"\n"
            );
        }
        parse(&text)
    }

    #[test]
    fn a_stored_key_stays_only_with_its_address() {
        const A: &str = "https://api.openai.com/v1";
        const B: &str = "https://llm.example.com/v1";
        let deleted =
            |old: &[&str], new: &[&str]| !stale_keys(&openai_at(old), &openai_at(new)).is_empty();
        assert!(!deleted(&[A], &[A]), "unchanged");
        assert!(deleted(&[A], &[B]), "moved");
        assert!(deleted(&[], &[A]), "left over from a removed connection");
        assert!(deleted(&[A], &[]), "removed with its connection");
        assert!(!deleted(&[A, A], &[A]), "one of two equal ones removed");
        assert!(deleted(&[A, B], &[A]), "it may belong to either");
        assert!(!deleted(&[A, B], &[A, B]), "nothing changed here");

        // Another storage and back: it may be of an earlier address.
        let mut variable = openai_at(&[A]);
        variable.connections[0].ok_mut().unwrap().api_key.source = "env".into();
        assert_eq!(stale_keys(&openai_at(&[A]), &variable), ["openai"]);
        assert_eq!(stale_keys(&variable, &openai_at(&[A])), ["openai"]);

        // Another model keeps the key; so does a broken entry left alone.
        let mut other_model = openai_at(&[A]);
        other_model.connections[0].ok_mut().unwrap().model = "small".into();
        assert!(stale_keys(&openai_at(&[A]), &other_model).is_empty());
        let broken = openai_at(&["ftp://x"]);
        assert!(matches!(broken.connections[0], Item::Broken { .. }));
        assert!(stale_keys(&broken, &broken.clone()).is_empty());
    }

    #[test]
    fn removing_one_of_two_entries_makes_the_other_usable() {
        const A: &str = "https://api.openai.com/v1";
        let mut actions = openai_at(&[A, A]);
        assert!(actions.connection("openai").is_none());
        actions.connections.remove(0);
        actions.recheck_connections(dir(), &Config::default());
        assert_eq!(actions.connection("openai").unwrap().base_url, A);
    }

    // --- loading and saving ---

    const ONE: &str = "[[action]]\nid = \"rewrite\"\n";

    fn ids(actions: &Actions) -> Vec<&str> {
        actions.rows.iter().filter_map(item_id).collect()
    }

    fn write(dir: &tempfile::TempDir, text: impl AsRef<[u8]>) {
        std::fs::write(dir.path().join(FILE), text).unwrap();
    }

    #[test]
    fn without_a_file_the_standard_list_applies_and_nothing_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = Actions::load(dir.path(), &Config::default());
        assert_eq!(loaded.actions, Actions::standard());
        assert_eq!(loaded.problem, None);
        assert!(!loaded.baseline.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_broken_file_falls_back_to_the_last_version_that_worked() {
        let cfg = Config::default();
        let dir = tempfile::tempdir().unwrap();
        for broken in [
            &b"[[action]\nid = "[..],
            b"id = \"caf\xe9\"",
            b"",
            b"action = 3",
            b"[[acton]]\nid = \"rewrite\"",
        ] {
            // No last version yet: the standard list.
            let _ = std::fs::remove_file(dir.path().join(LAST_GOOD_FILE));
            write(&dir, broken);
            let loaded = Actions::load(dir.path(), &cfg);
            assert_eq!(loaded.actions, Actions::standard());
            let problem = loaded.problem.unwrap();
            assert!(matches!(
                problem,
                Problem::Unreadable { standard: true, .. }
            ));
            assert_eq!(
                problem.message(),
                "actions.toml has an error. Showing the standard actions."
            );

            write(&dir, ONE);
            assert_eq!(ids(&Actions::load(dir.path(), &cfg).actions), ["rewrite"]);
            write(&dir, broken);
            let loaded = Actions::load(dir.path(), &cfg);
            assert_eq!(ids(&loaded.actions), ["rewrite"]);
            assert_eq!(
                loaded.problem.unwrap().message(),
                "actions.toml has an error. Using the last version that worked."
            );
            // Not touched, and the good copy isn't replaced by it.
            assert_eq!(std::fs::read(dir.path().join(FILE)).unwrap(), broken);
            assert_eq!(
                ids(&Actions::last_good(dir.path(), &cfg).unwrap()),
                ["rewrite"]
            );
        }
    }

    #[test]
    fn a_deleted_file_shows_the_standard_list_and_says_so() {
        let cfg = Config::default();
        let dir = tempfile::tempdir().unwrap();
        write(&dir, ONE);
        assert_eq!(Actions::load(dir.path(), &cfg).problem, None);
        std::fs::remove_file(dir.path().join(FILE)).unwrap();
        let loaded = Actions::load(dir.path(), &cfg);
        assert_eq!(loaded.actions, Actions::standard());
        assert_eq!(loaded.problem, Some(Problem::Gone));
        assert_eq!(
            ids(&Actions::last_good(dir.path(), &cfg).unwrap()),
            ["rewrite"]
        );
        // Keeping the standard list ends the message.
        loaded.actions.save(dir.path(), &loaded.baseline).unwrap();
        assert_eq!(Actions::load(dir.path(), &cfg).problem, None);
    }

    #[test]
    fn an_unknown_table_is_named_and_the_rest_works() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir, format!("{ONE}[[acton]]\nid = \"x\"\n"));
        let loaded = Actions::load(dir.path(), &Config::default());
        assert_eq!(ids(&loaded.actions), ["rewrite"]);
        assert_eq!(
            loaded.problem.unwrap().message(),
            "actions.toml: \"acton\" is unknown and was ignored."
        );
    }

    #[test]
    fn the_shortcut_for_the_screen_is_off_without_a_table_and_goes_round() {
        let keys = |list: &Actions| list.usable_screen_hotkey().map(ActionHotkey::display);
        assert_eq!(keys(&parse(ONE)), None);
        assert_eq!(parse(&format!("{ONE}[screen]\n")), parse(ONE));

        let text = "[screen]\nsince = 2026-01-01\n\
                    hotkey = { modifier = \"cmd\", option = true, shift = true, key = \"T\" }\n";
        let mut list = parse(&format!("{ONE}{text}"));
        let on = ActionHotkey::for_screen();
        assert_eq!(keys(&list), Some(on.display()));
        assert_eq!(list.screen_problem(), None);
        assert_eq!(parse(&list.to_toml().unwrap()), list);

        // Off: what this version doesn't know stays.
        list.set_screen_hotkey(None);
        let off = list.to_toml().unwrap();
        assert!(!off.contains("hotkey"), "{off}");
        assert!(off.contains("since = 2026-01-01"), "{off}");
        list.set_screen_hotkey(Some(on.clone()));
        assert_eq!(list, parse(&format!("{ONE}{text}")));

        let mut plain = parse(ONE);
        plain.set_screen_hotkey(Some(on));
        assert_eq!(parse(&plain.to_toml().unwrap()), plain);
        plain.set_screen_hotkey(None);
        assert_eq!(plain, parse(ONE), "no table is left");
    }

    #[test]
    fn a_mistake_in_the_table_for_the_screen_switches_off_only_its_shortcut() {
        let hotkey = |keys: &str| format!("{ONE}[screen]\nhotkey = {keys}\n");
        for (text, why) in [
            (
                format!("screen = 5\n{ONE}"),
                "\"screen\" must be written as [screen].",
            ),
            (
                format!("{ONE}[[screen]]\n"),
                "\"screen\" must be written as [screen].",
            ),
            (
                hotkey("\"cmd+t\""),
                "The shortcut in actions.toml can't be read: invalid type: string \"cmd+t\", \
                 expected struct ActionHotkey.",
            ),
            (
                hotkey("{ modifier = \"cmd\" }"),
                "The shortcut in actions.toml can't be read: missing field `key`.",
            ),
            (
                hotkey("{ modifier = \"cmd\", option = true, key = \"F5\" }"),
                "The shortcut key \"F5\" is not a single letter A–Z.",
            ),
        ] {
            let mut list = parse(&text);
            assert_eq!(ids(&list), ["rewrite"], "{text}");
            assert_eq!(list.screen_problem().as_deref(), Some(why), "{text}");
            assert_eq!(list.usable_screen_hotkey(), None);
            // Kept as it is until it is set again.
            assert_eq!(parse(&list.to_toml().unwrap()), list, "{text}");
            list.set_screen_hotkey(Some(ActionHotkey::for_screen()));
            assert_eq!(list.screen_problem(), None);
            assert!(parse(&list.to_toml().unwrap()).screen_binding().is_some());
        }
    }

    #[test]
    fn a_save_keeps_comments_in_a_backup_and_can_be_undone() {
        let cfg = Config::default();
        let dir = tempfile::tempdir().unwrap();
        let text = format!("# mine\n{ONE}");
        write(&dir, &text);
        let loaded = Actions::load(dir.path(), &cfg);
        let (baseline, undo) = Actions::standard()
            .save(dir.path(), &loaded.baseline)
            .unwrap();
        let saved = std::fs::read(dir.path().join(FILE)).unwrap();
        assert!(baseline.matches_bytes(Some(&saved)));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("actions.toml.bak")).unwrap(),
            text
        );
        assert_eq!(
            std::fs::read(dir.path().join(LAST_GOOD_FILE)).unwrap(),
            saved
        );
        undo.undo().unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE)).unwrap(),
            text
        );
        assert_eq!(
            ids(&Actions::last_good(dir.path(), &cfg).unwrap()),
            ["rewrite"]
        );

        // Undoing the first save ever leaves nothing behind.
        let dir = tempfile::tempdir().unwrap();
        let (_, undo) = Actions::standard()
            .save(dir.path(), &FileBaseline::absent())
            .unwrap();
        undo.undo().unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// The link is there before its file, for example in a new checkout of
    /// someone's settings.
    #[test]
    fn a_save_through_a_link_keeps_the_link() {
        use crate::platform::create_file_symlink_for_test as link;
        for exists in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let away = tempfile::tempdir().unwrap();
            let real = away.path().join("mine.toml");
            link(Path::new("second.toml"), &dir.path().join(FILE)).unwrap();
            link(&real, &dir.path().join("second.toml")).unwrap();
            if exists {
                std::fs::write(&real, ONE).unwrap();
            }
            let loaded = Actions::load(dir.path(), &Config::default());
            let list = Actions::standard();
            list.save(dir.path(), &loaded.baseline).unwrap();
            let meta = std::fs::symlink_metadata(dir.path().join(FILE)).unwrap();
            assert!(meta.file_type().is_symlink(), "exists: {exists}");
            assert_eq!(
                std::fs::read_to_string(&real).unwrap(),
                list.to_toml().unwrap()
            );
        }
        // A circle ends, and is refused.
        let dir = tempfile::tempdir().unwrap();
        link(Path::new(FILE), &dir.path().join(FILE)).unwrap();
        let loaded = Actions::load(dir.path(), &Config::default());
        assert!(matches!(loaded.problem, Some(Problem::Unreadable { .. })));
    }

    #[test]
    fn a_save_refuses_a_file_changed_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir, ONE);
        let loaded = Actions::load(dir.path(), &Config::default());
        let theirs = "[[action]]\nid = \"custom\"\n";
        write(&dir, theirs);
        let error = Actions::standard()
            .save(dir.path(), &loaded.baseline)
            .unwrap_err();
        assert!(matches!(error, TranslateError::FileConflict(_)), "{error}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(FILE)).unwrap(),
            theirs
        );
    }

    // --- finding ---

    fn row(name: &str, code: &str) -> PickerRow {
        PickerRow {
            id: name.into(),
            name: name.into(),
            tag: code.into(),
            translate: !code.is_empty(),
            ..PickerRow::default()
        }
    }

    fn found(rows: &[PickerRow], query: &str) -> Vec<String> {
        find(rows, query)
            .into_iter()
            .map(|i| rows[i].name.clone())
            .collect()
    }

    #[test]
    fn matches_are_ranked_by_where_they_start() {
        let rows = [
            row("Wunderbar", ""),
            row("Mail an Kunden", "de"),
            row("Kundenmail DE", "de"),
            row("Türkçe", "tr"),
            row("Zurückkunft", ""),
            row("Deutsch", "de"),
        ];
        assert_eq!(
            found(&rows, "KUN"),
            ["Kundenmail DE", "Mail an Kunden", "Zurückkunft"]
        );
        assert_eq!(found(&rows, "turk"), ["Türkçe"]);
        assert_eq!(found(&rows, "türk"), ["Türkçe"]);
        assert_eq!(found(&rows, "tr"), ["Türkçe"], "by language code");
        assert_eq!(
            found(&rows, "de"),
            ["Deutsch", "Mail an Kunden", "Kundenmail DE", "Wunderbar"]
        );
        assert_eq!(found(&rows, "mail an"), ["Mail an Kunden"]);
        assert!(found(&rows, "xyz").is_empty());
        assert_eq!(find(&rows, "  "), [0, 1, 2, 3, 4, 5], "order kept");
    }

    #[test]
    fn a_long_list_is_searched_whole() {
        let rows: Vec<PickerRow> = (0..40)
            .map(|i| row(&format!("Action {i:02}"), ""))
            .collect();
        assert_eq!(find(&rows, "39"), [39]);
        assert_eq!(find(&rows, "action").len(), 40);
    }

    #[test]
    fn folding_covers_the_languages_with_accents() {
        assert_eq!(fold("Příliš žluťoučký KŮŇ"), "prilis zlutoucky kun");
        assert_eq!(fold("İstanbul ışık"), "istanbul isik");
        assert_eq!(fold("Straße, Łódź, Ærø"), "strasse, lodz, aero");
        assert_eq!(fold("e\u{301}te\u{301}"), "ete");
        assert_eq!(fold("日本語"), "日本語");
    }

    #[test]
    fn the_length_of_an_instruction_is_not_underestimated() {
        for (name, instruction) in PRESETS {
            let tokens = instruction_tokens(instruction);
            assert!((15..=21).contains(&tokens), "{name}: {tokens}");
        }
        assert_eq!(instruction_tokens(""), 0);
        assert_eq!(instruction_tokens("要約してください"), 8);
        assert!(instruction_tokens("Сократи текст") > instruction_tokens("Shorten text"));
    }

    /// The example in the README is what people start from.
    #[test]
    fn the_example_in_the_readme_works() {
        // A checkout on Windows has CRLF.
        let readme = include_str!("../README.md").replace("\r\n", "\n");
        let section = readme.split("## Your Own Actions").nth(1).unwrap();
        let example = section.split("```toml\n").nth(1).unwrap();
        let example = example.split("```").next().unwrap();
        let cfg = Config::default();
        let list = Actions::parse(example, Path::new("/x"), &cfg).unwrap();
        assert!(list.extra.is_empty());
        assert_eq!(list.rows.len(), 4);
        for (row, item) in list.rows.iter().enumerate() {
            let entry = item.ok().expect("a valid entry");
            assert!(entry.extra.is_empty(), "{}", entry.id);
            assert!(entry.notes().is_empty(), "{:?}", entry.notes());
            list.prepare_row(row, &cfg).unwrap().unwrap();
        }
        let mail = list.entry("kundenmail-de").unwrap();
        assert_eq!(mail.output, Output::Replace);
        assert!(mail.usable_hotkey().is_some());
    }
}
