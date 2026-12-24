//! Settings › Actions: the connections only actions use. Each has a key of
//! its own, at a place that nothing writes for the main connection
//! (`actions::credential_place`).

use std::path::Path;

use egui::{vec2, Margin, TextEdit};
use zeroize::Zeroizing;

use super::super::{
    env_var_is_set, field_width, key_input, note, section, wrapping_checkbox, Form, KeyStorage,
    SettingsModel, SettingsOutcome, FIELD_MAX,
};
use super::{
    card, note_frame, optional_text, row_button, row_head, ActionsForm, Change, Focus, Head,
};
use crate::actions::{self, provider_name, Entry, Item};
use crate::config::{ApiKeyConfig, Config, ConnectionId, ProviderConfig, ProviderEndpoint};
use crate::llm::profiles::provider_profile;
use crate::secrets::entered_key;
use crate::ui::theme::{self, space, text};
use crate::ui::widgets::{self, Kind, Tone};

/// Typed on the page for one connection, and not part of the file.
#[derive(Debug, Clone, Default)]
pub(super) struct Draft {
    kind: String,
    key: Zeroizing<String>,
    show_key: bool,
    /// The connection `key` was typed for; another one drops it.
    key_for: Option<ConnectionId>,
    key_cleared: bool,
    /// The address the user agreed to send the key and texts to.
    confirmed: Option<String>,
}

impl Draft {
    /// The key to store, if one was typed.
    fn entered(&self) -> Option<Zeroizing<String>> {
        entered_key(&self.key)
    }
}

/// The field a problem is shown under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Address,
    Consent,
    Storage,
    Variable,
    Key,
}

fn id_of(connection: &ProviderConfig) -> ConnectionId {
    ConnectionId::new(connection, &connection.api_key.source)
}

fn endpoint(connection: &ProviderConfig) -> Result<ProviderEndpoint, String> {
    let profile = provider_profile(&connection.kind).map_err(|e| e.to_string())?;
    ProviderEndpoint::parse(&connection.base_url, profile.allow_loopback_http).map_err(|e| {
        let why = match e {
            crate::error::TranslateError::Config(why) => why,
            other => other.to_string(),
        };
        let why = why.trim_start_matches("provider.base_url ");
        format!("The address {}.", why.trim_end_matches('.'))
    })
}

/// Ollama on this computer: its API takes any key.
fn needs_no_key(connection: &ProviderConfig) -> bool {
    connection.kind == "ollama"
}

fn is_local(connection: &ProviderConfig) -> bool {
    // HTTP is accepted for this computer only.
    reqwest::Url::parse(connection.base_url.trim()).is_ok_and(|url| url.scheme() == "http")
}

fn kind_of(item: &Item<ProviderConfig>) -> Option<&str> {
    match item {
        Item::Ok(connection) => Some(&connection.kind),
        Item::Broken { raw, .. } => raw.get("type")?.as_str(),
    }
}

impl ActionsForm {
    fn connection(&self, kind: &str) -> Option<&ProviderConfig> {
        self.list.connection(kind)
    }

    fn has_connection(&self, kind: &str) -> bool {
        let mut items = self.list.connections.iter();
        items.any(|item| kind_of(item) == Some(kind))
    }

    /// Added on this page and not saved yet.
    fn is_new_connection(&self, kind: &str) -> bool {
        let mut items = self.original.connections.iter();
        !items.any(|item| kind_of(item) == Some(kind))
    }

    fn draft(&self, kind: &str) -> Option<&Draft> {
        self.drafts.iter().find(|d| d.kind == kind)
    }

    fn draft_mut(&mut self, kind: &str) -> &mut Draft {
        let at = self.drafts.iter().position(|d| d.kind == kind);
        let at = at.unwrap_or_else(|| {
            self.drafts.push(Draft {
                kind: kind.into(),
                ..Draft::default()
            });
            self.drafts.len() - 1
        });
        &mut self.drafts[at]
    }

    /// As if the user typed `key` for the connection to `kind` and agreed
    /// to its address.
    #[cfg(test)]
    pub(crate) fn type_key(&mut self, kind: &str, key: &str) {
        let address = self.connection(kind).map(|c| id_of(c).base_url);
        let draft = self.draft_mut(kind);
        draft.key = Zeroizing::new(key.into());
        draft.key_for = None;
        draft.confirmed = address;
        self.sync_key_drafts();
    }

    /// Drop a typed key the moment its connection is another one.
    pub(in crate::ui::settings) fn sync_key_drafts(&mut self) {
        for draft in &mut self.drafts {
            if draft.key.is_empty() {
                draft.key_for = None;
                continue;
            }
            let now = self.list.connection(&draft.kind).map(id_of);
            match &draft.key_for {
                None => {
                    draft.key_for = now;
                    draft.key_cleared = false;
                }
                bound if *bound != now => {
                    draft.key.clear();
                    draft.show_key = false;
                    draft.key_for = None;
                    draft.key_cleared = true;
                }
                Some(_) => {}
            }
        }
    }

    pub(super) fn has_typed_key(&self) -> bool {
        self.drafts.iter().any(|d| !d.key.is_empty())
    }

    /// The keys to store, by provider type, each typed for the connection
    /// that is in the list now.
    pub fn typed_keys(&mut self) -> Vec<(String, Zeroizing<String>)> {
        self.sync_key_drafts();
        self.drafts
            .iter()
            .filter_map(|d| Some((d.kind.clone(), d.entered()?)))
            .collect()
    }

    /// The provider types whose stored key a save deletes: it belongs to
    /// an address the type no longer has.
    pub fn stale_keys(&self) -> Vec<String> {
        actions::stale_keys(&self.keys_of, &self.list)
    }

    /// The connections this page changed, whose key therefore has to be
    /// there: with `true`, a stored one that Save keeps may be it.
    pub fn edited_connections(&self) -> Vec<(ProviderConfig, bool)> {
        let stale = self.stale_keys();
        self.list
            .connections
            .iter()
            .filter_map(Item::ok)
            .filter(|c| self.is_edited(c))
            .map(|c| {
                let typed = self.draft(&c.kind).is_some_and(|d| d.entered().is_some());
                (c.clone(), !typed && !stale.contains(&c.kind))
            })
            .collect()
    }

    fn is_edited(&self, connection: &ProviderConfig) -> bool {
        let draft = self.draft(&connection.kind);
        self.original.connection(&connection.kind) != Some(connection)
            || draft.is_some_and(|d| !d.key.is_empty())
    }

    /// Another address than the provider's own is agreed to first.
    fn needs_consent(&self, connection: &ProviderConfig) -> bool {
        let Ok(now) = endpoint(connection) else {
            return false;
        };
        let before = self
            .original
            .connection(&connection.kind)
            .and_then(|c| endpoint(c).ok());
        !now.is_provider_default(&connection.kind)
            && !before.is_some_and(|before| before.same_origin(&now))
    }

    /// Why a connection that was edited can't be saved. `cfg` is the main
    /// config as Save would write it.
    fn fault(&self, connection: &ProviderConfig, cfg: &Config) -> Option<(Field, String)> {
        if !self.is_edited(connection) {
            // Overwriting another version of the file can take its key.
            return self.missing_key(connection);
        }
        if let Err(why) = endpoint(connection) {
            return Some((Field::Address, why));
        }
        let origin = actions::origin_label(connection);
        let draft = self.draft(&connection.kind);
        let id = id_of(connection);
        let confirmed = draft.and_then(|d| d.confirmed.as_ref()) == Some(&id.base_url);
        if self.needs_consent(connection) && !confirmed {
            return Some((
                Field::Consent,
                format!("Confirm that texts and the key are sent to {origin}."),
            ));
        }
        let storage = KeyStorage::from_source(&connection.api_key.source);
        if actions::uses_main_key(&id, &cfg.connection_id()) {
            let field = match storage {
                KeyStorage::Env => Field::Variable,
                _ => Field::Storage,
            };
            let why = actions::main_key_in_use(connection, &cfg.provider);
            return Some((field, format!("{why}.")));
        }
        if storage == KeyStorage::File && !crate::platform::secure_file_storage_supported() {
            return Some((
                Field::Storage,
                "Key files aren't available on this system. Choose another store.".into(),
            ));
        }
        if storage == KeyStorage::Env && !needs_no_key(connection) {
            let var = connection.api_key.env_var.trim();
            return (!env_var_is_set(var)).then(|| {
                (
                    Field::Variable,
                    format!(
                        "${var} isn't set in clipt9n's environment. Set it where clipt9n is \
                         launched from, then relaunch clipt9n."
                    ),
                )
            });
        }
        self.missing_key(connection)
    }

    /// Save deletes the stored key this connection would need.
    fn missing_key(&self, connection: &ProviderConfig) -> Option<(Field, String)> {
        let stored = KeyStorage::from_source(&connection.api_key.source) != KeyStorage::Env;
        let draft = self.draft(&connection.kind);
        let typed = draft.is_some_and(|d| d.entered().is_some());
        let missing = stored
            && !typed
            && !needs_no_key(connection)
            && self.stale_keys().contains(&connection.kind);
        let origin = actions::origin_label(connection);
        missing.then(|| (Field::Key, format!("Enter the key for {origin}.")))
    }

    /// The first connection that can't be saved: its key as a row, and
    /// what to say.
    pub(super) fn connection_problem(&self, cfg: &Config) -> Option<(u64, String)> {
        let mut items = self.list.connections.iter().zip(&self.connection_keys);
        items.find_map(|(item, key)| {
            let connection = item.ok()?;
            let (_, why) = self.fault(connection, cfg)?;
            Some((*key, format!("{}: {why}", provider_name(&connection.kind))))
        })
    }

    /// Whether the open action shows the fields of this connection.
    pub(super) fn open_with_connection(&self, key: u64) -> bool {
        let row = self.keys.iter().position(|k| Some(*k) == self.open);
        let entry = row.and_then(|row| self.list.rows[row].ok());
        let at = self.connection_keys.iter().position(|k| *k == key);
        let kind = at.and_then(|at| kind_of(&self.list.connections[at]));
        entry.is_some_and(|e| e.provider.as_deref() == kind && self.sets_up_here(e))
    }

    /// Whether the fields of an action include those of its connection:
    /// until it was saved once.
    pub(super) fn sets_up_here(&self, entry: &Entry) -> bool {
        let kind = entry.provider.as_deref();
        kind.is_some_and(|kind| self.has_connection(kind) && self.is_new_connection(kind))
    }

    /// The actions fixed to provider type `kind`.
    fn users_of(&self, kind: &str, cfg: &Config) -> Vec<String> {
        let rows = self.list.rows.iter().filter_map(Item::ok);
        rows.filter(|e| e.provider.as_deref().map(str::trim) == Some(kind))
            .map(|e| e.display_name(cfg))
            .collect()
    }

    /// The providers that actions are fixed to and that aren't set up
    /// (any more), and what is said about each.
    pub(in crate::ui::settings) fn missing_providers(
        &self,
        cfg: &Config,
        place: &str,
    ) -> Vec<(&'static str, String)> {
        crate::llm::profiles::PROVIDER_PROFILES
            .iter()
            .map(|profile| profile.id)
            .filter(|kind| *kind != cfg.provider.kind && !self.has_connection(kind))
            .filter_map(|kind| {
                let provider = provider_name(kind);
                let message = match self.users_of(kind, cfg).as_slice() {
                    [] => return None,
                    [name] => format!(
                        "{name} is fixed to {provider}. It can't run until {provider} is set up \
                         on {place}."
                    ),
                    names => format!(
                        "{} actions are fixed to {provider}. They can't run until it is set up \
                         on {place}.",
                        names.len()
                    ),
                };
                Some((kind, message))
            })
            .collect()
    }

    /// Add a connection with the provider's own address and the kind of
    /// key storage the main one has. Returns the key of its row.
    pub(super) fn set_up(&mut self, kind: &str, dir: &Path, cfg: &Config) -> Option<u64> {
        let profile = provider_profile(kind).ok()?;
        let source = match KeyStorage::from_source(&cfg.provider.api_key.source) {
            // Without a variable, Ollama gets by without a key.
            _ if kind == "ollama" => KeyStorage::Env,
            KeyStorage::File if !crate::platform::secure_file_storage_supported() => {
                KeyStorage::Keychain
            }
            storage => storage,
        };
        let mut connection = ProviderConfig {
            kind: kind.into(),
            model: profile.default_model.into(),
            base_url: profile.default_base_url.into(),
            timeout_seconds: ProviderConfig::default().timeout_seconds,
            api_key: ApiKeyConfig {
                source: source.as_source().into(),
                env_var: profile.env_var.into(),
                ..ApiKeyConfig::default()
            },
        };
        actions::bind_credential_place(&mut connection, kind, dir, cfg);
        self.list.connections.push(Item::Ok(connection));
        let key = self.next_key;
        self.next_key += 1;
        self.connection_keys.push(key);
        Some(key)
    }

    /// Fix the action in `row` to a provider, setting it up if it isn't,
    /// or (`None`) let it follow the main connection.
    pub(super) fn send_to(&mut self, row: usize, kind: Option<&str>, dir: &Path, cfg: &Config) {
        let Some(entry) = self.list.rows[row].ok_mut() else {
            return;
        };
        let before = std::mem::replace(&mut entry.provider, kind.map(String::from));
        // The name belongs to the other provider.
        entry.model = None;
        if let Some(kind) = kind {
            if kind != cfg.provider.kind && !self.has_connection(kind) {
                self.set_up(kind, dir, cfg);
            }
        }
        // Trying out providers leaves no connections behind.
        if let Some(before) = before.filter(|b| Some(b.as_str()) != kind) {
            let deleted = self.deleted.iter().filter_map(|d| d.item.ok());
            let unused = self.users_of(&before, cfg).is_empty()
                && !deleted
                    .into_iter()
                    .any(|e| e.provider.as_deref() == Some(before.as_str()));
            let mut items = self.list.connections.iter();
            let at = items.position(|item| kind_of(item) == Some(before.as_str()));
            if let Some(at) = at.filter(|_| unused && self.is_new_connection(&before)) {
                self.remove_connection(at, dir, cfg);
            }
        }
    }

    pub(super) fn remove_connection(&mut self, at: usize, dir: &Path, cfg: &Config) {
        let kind = kind_of(&self.list.connections[at]).map(String::from);
        self.list.remove_connection(at, dir, cfg);
        let key = self.connection_keys.remove(at);
        if self.open == Some(key) {
            self.open = None;
        }
        if let Some(kind) = kind.filter(|kind| !self.has_connection(kind)) {
            self.drafts.retain(|d| d.kind != kind);
        }
    }

    /// Open the connection a request failed on, with `banner` above its
    /// fields. `false` if it isn't in the list any more.
    pub fn repair(&mut self, failed: &ConnectionId, banner: String, focus_key: bool) -> bool {
        let mut items = self.list.connections.iter().zip(&self.connection_keys);
        let found = items.find(|(item, _)| item.ok().map(id_of).as_ref() == Some(failed));
        let Some(key) = found.map(|(_, key)| *key) else {
            return false;
        };
        self.repair = Some((failed.clone(), banner));
        self.open = Some(key);
        self.focus = Some(if focus_key {
            Focus::Key(key)
        } else {
            Focus::Row(key)
        });
        // The field scrolls itself into view.
        self.reveal = !focus_key;
        true
    }

    /// Carry a repair over to a form that was loaded again.
    pub fn keep_repair(&mut self, old: &mut Self) {
        if let Some((failed, banner)) = old.repair.take() {
            self.repair(&failed, banner, false);
        }
    }
}

/// Actions whose provider isn't set up, above the list.
pub(super) fn draw_missing(
    ui: &mut egui::Ui,
    form: &ActionsForm,
    cfg: &Config,
    change: &mut Option<Change>,
) {
    for (kind, message) in form.missing_providers(cfg, "this page") {
        widgets::banner(ui, Tone::Warn, &message);
        let label = format!("Set up {}", provider_name(kind));
        if widgets::button(ui, Kind::Secondary, &label, None).clicked() {
            *change = Some(Change::SetUp(kind));
        }
        ui.add_space(space::S);
    }
}

/// `Send to` and `Model` of one action, and the fields of a connection
/// that was just added for it.
pub(super) fn draw_send_to(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    cfg: &Config,
    row: usize,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let action_key = model.actions.keys[row];
    let Some(entry) = model.actions.list.rows[row].ok() else {
        return;
    };
    let chosen = entry.provider.clone().filter(|p| !p.trim().is_empty());
    let same = format!(
        "Same as Provider ({})",
        actions::origin_label(&cfg.provider)
    );
    let shown = match &chosen {
        None => same.clone(),
        Some(kind) => provider_label(kind),
    };
    f.row_plain(ui, "Send to", None, |ui| {
        let combo = egui::ComboBox::from_id_salt(("action_provider", action_key))
            .selected_text(shown)
            .width(field_width(ui, FIELD_MAX))
            .truncate();
        widgets::combo_box(ui, combo, |ui| {
            let mut item = |ui: &mut egui::Ui, label: &str, kind: Option<&'static str>| {
                let current = chosen.as_deref() == kind;
                if widgets::menu_item(ui, current, label) && !current {
                    *change = Some(Change::SendTo { row, kind });
                }
            };
            item(ui, &same, None);
            for (id, label, _) in crate::ui::setup::providers() {
                item(ui, label, Some(id));
            }
        })
    });

    if chosen.is_some() || entry.model.is_some() {
        let own = chosen.as_deref().and_then(|k| model.actions.connection(k));
        let default = match &chosen {
            None => None,
            Some(kind) if own.is_none() && *kind != cfg.provider.kind => None,
            Some(_) => Some(own.unwrap_or(&cfg.provider).model.clone()),
        };
        let help = default.as_ref().map(|m| format!("Leave empty for {m}."));
        let id = model.session.field_id(("action", action_key, "model"));
        if let Some(entry) = model.actions.list.rows[row].ok_mut() {
            f.row(ui, "Model", help.as_deref(), |ui| {
                optional_text(
                    ui,
                    &mut entry.model,
                    id,
                    default.as_deref().unwrap_or("model id"),
                    false,
                    FIELD_MAX,
                )
            });
        }
    }

    let Some(kind) = chosen else {
        return;
    };
    let name = provider_name(&kind);
    let known = provider_profile(&kind).ok().map(|profile| profile.id);
    let index = {
        let mut items = model.actions.list.connections.iter();
        items.position(|item| kind_of(item) == Some(kind.as_str()))
    };
    let mut link = |ui: &mut egui::Ui, text: &str, label: &str, wanted: Change| {
        f.row_plain(ui, "", None, |ui| {
            note(ui, Tone::Neutral, text);
            let resp = widgets::button(ui, Kind::Secondary, label, None);
            if resp.clicked() {
                *change = Some(wanted);
            }
            resp
        });
    };
    match (index, known) {
        (Some(index), _) if model.actions.is_new_connection(&kind) => {
            f.row_plain(ui, "", None, |ui| {
                let mut set_up = format!("Set up once, for every action that uses {name}.");
                if model
                    .actions
                    .connection(&kind)
                    .is_some_and(|c| !needs_no_key(c))
                {
                    set_up.push_str(" The key of the Provider page isn't used here.");
                }
                ui.scope(|ui| note(ui, Tone::Neutral, &set_up)).response
            });
            draw_fields(ui, f, model, cfg, index, true, outcome);
        }
        (Some(index), _) => link(
            ui,
            "Uses the connection at the end of this page.",
            &format!("Edit the {name} connection"),
            Change::Open(model.actions.connection_keys[index]),
        ),
        (None, Some(id)) if kind == cfg.provider.kind => link(
            ui,
            "Uses the connection and the key of the Provider page.",
            "Use another address or key",
            Change::SetUpHere(id),
        ),
        (None, Some(id)) => link(
            ui,
            &format!("{name} isn't set up."),
            &format!("Set up {name}"),
            Change::SetUpHere(id),
        ),
        (None, None) => {}
    }
}

fn provider_label(kind: &str) -> String {
    let providers = crate::ui::setup::providers();
    let known = providers.iter().find(|(id, ..)| *id == kind);
    known.map_or_else(|| kind.to_string(), |(_, label, _)| label.to_string())
}

/// All connections of the list, at the end of the page.
pub(super) fn draw(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    cfg: &Config,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    if model.actions.list.connections.is_empty() {
        return;
    }
    section(
        ui,
        false,
        "Connections for actions",
        Some("Each has a key of its own. Actions without a provider use the Provider page."),
    );
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for index in 0..model.actions.list.connections.len() {
            let key = model.actions.connection_keys[index];
            let id = model.session.field_id(("action.ui", key));
            ui.scope_builder(egui::UiBuilder::new().scope_id(id), |ui| {
                draw_connection(ui, f, model, cfg, index, change, outcome);
            });
        }
    });
}

fn draw_connection(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    cfg: &Config,
    index: usize,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let key = model.actions.connection_keys[index];
    let open = model.actions.open == Some(key);
    let reveal = open && std::mem::take(&mut model.actions.reveal);
    card(ui, open, reveal, |ui| {
        draw_head(ui, model, cfg, index, open, change);
        let form = &model.actions;
        let item = &form.list.connections[index];
        if let Item::Broken { why, .. } = item {
            note_frame(ui, space::M, open, |ui| note(ui, Tone::Warn, why));
        }
        if !open {
            return;
        }
        egui::Frame::new()
            .inner_margin(Margin::same(space::M as i8))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(space::S, 10.0);
                draw_fields(ui, f, model, cfg, index, false, outcome);
                draw_buttons(ui, model, cfg, index, change, outcome);
            });
    });
}

fn draw_head(
    ui: &mut egui::Ui,
    model: &mut SettingsModel,
    cfg: &Config,
    index: usize,
    open: bool,
    change: &mut Option<Change>,
) {
    let form = &mut model.actions;
    let key = form.connection_keys[index];
    let item = &form.list.connections[index];
    let kind = kind_of(item).unwrap_or_default().to_string();
    let name = match kind.as_str() {
        "" => "Unnamed connection".to_string(),
        kind => provider_name(kind),
    };
    let users = form.users_of(&kind, cfg).len();
    let used = match users {
        0 => "not used".to_string(),
        1 => "1 action".to_string(),
        n => format!("{n} actions"),
    };
    let origin = item.ok().map(actions::origin_label);
    let mut spoken = format!("{name} connection");
    if item.ok().is_none() {
        spoken.push_str(", not available");
    }
    if let Some(connection) = item.ok() {
        spoken.push_str(&format!(", sends to {}", id_of(connection).base_url));
    }
    spoken.push_str(&match users {
        0 => ", not used".to_string(),
        _ => format!(", used by {used}"),
    });
    let id = model.session.field_id(("action.row", key));
    let resp = row_head(
        ui,
        id,
        open,
        &Head {
            number: None,
            name: &name,
            dim: item.ok().is_none(),
            destination: origin.as_deref(),
            marks: &[],
            text: &used,
            spoken: &spoken,
        },
    );
    if form.focus == Some(Focus::Row(key)) {
        form.focus = None;
        widgets::focus_and_reveal(ui, &resp);
    }
    if resp.clicked() {
        *change = Some(Change::Toggle(key));
    }
}

fn draw_buttons(
    ui: &mut egui::Ui,
    model: &SettingsModel,
    cfg: &Config,
    index: usize,
    change: &mut Option<Change>,
    outcome: &mut Option<SettingsOutcome>,
) {
    let form = &model.actions;
    let item = &form.list.connections[index];
    let users = kind_of(item).map_or_else(Vec::new, |kind| form.users_of(kind, cfg));
    let broken = item.ok().is_none();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(space::S, space::S);
        if broken && row_button(ui, true, Kind::Secondary, "Open actions.toml", None).clicked() {
            *outcome = Some(SettingsOutcome::OpenActionsFile);
        }
        // A broken one can't be used, so removing it takes nothing away.
        let free = broken || users.is_empty();
        if row_button(ui, free, Kind::DangerGhost, "Remove", None).clicked() {
            *change = Some(Change::RemoveConnection(index));
        }
    });
    if !broken {
        match users.as_slice() {
            [] => {}
            [name] => note(
                ui,
                Tone::Neutral,
                &format!("Used by {name}, so it can't be removed."),
            ),
            [name, rest @ ..] => note(
                ui,
                Tone::Neutral,
                &format!(
                    "Used by {name} and {} more, so it can't be removed.",
                    rest.len()
                ),
            ),
        }
    }
}

/// Address, key storage and key. In place (`for_action`) without the
/// model: the action's own field is right above.
fn draw_fields(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    cfg: &Config,
    index: usize,
    for_action: bool,
    outcome: &mut Option<SettingsOutcome>,
) {
    let session = model.session;
    let keychain_available = model.keychain_available;
    let dir = model.config_dir.clone().unwrap_or_default();
    let form = &mut model.actions;
    let row = form.connection_keys[index];
    let Some(shown) = form.list.connections[index].ok().cloned() else {
        return;
    };
    let kind = shown.kind.clone();
    let id = |field: &str| session.field_id(("connection", row, field));
    let repair = form.repair.as_ref();
    let repair = repair.filter(|(failed, _)| *failed == id_of(&shown));
    let in_repair = repair.is_some();
    if let Some((_, banner)) = repair {
        widgets::banner(ui, Tone::Bad, banner);
    }
    let fault = form.fault(&shown, cfg);
    // Returns whether there was anything to say.
    let says = |ui: &mut egui::Ui, field: Field| match &fault {
        Some((at, why)) if *at == field => {
            note(ui, Tone::Warn, why);
            true
        }
        _ => false,
    };
    let needs_consent = form.needs_consent(&shown);
    form.draft_mut(&kind);
    let ActionsForm {
        list,
        drafts,
        focus,
        ..
    } = form;
    let connection = list.connections[index].ok_mut().expect("checked above");
    let draft = drafts
        .iter_mut()
        .find(|d| d.kind == kind)
        .expect("added above");

    f.row(ui, "Base URL", None, |ui| {
        let resp = ui.add(
            TextEdit::singleline(&mut connection.base_url)
                .id(id("address"))
                .desired_width(field_width(ui, FIELD_MAX))
                .hint_text("https://…"),
        );
        if *focus == Some(Focus::Address(row)) {
            *focus = None;
            widgets::focus_and_reveal(ui, &resp);
        }
        says(ui, Field::Address);
        resp
    });
    if needs_consent {
        let address = id_of(&shown).base_url;
        let origin = actions::origin_label(&shown);
        f.row_plain(ui, "", None, |ui| {
            ui.spacing_mut().item_spacing.y = space::S;
            note(
                ui,
                Tone::Warn,
                &format!("Texts and the key will go to {origin}."),
            );
            let mut on = draft.confirmed.as_ref() == Some(&address);
            let resp = wrapping_checkbox(
                ui,
                &mut on,
                "I confirm sending API credentials and text to this new provider origin",
            );
            draft.confirmed = on.then_some(address);
            resp
        });
    }
    if !for_action {
        f.row(
            ui,
            "Model",
            Some("For actions that don't name one."),
            |ui| {
                ui.add(
                    TextEdit::singleline(&mut connection.model)
                        .id(id("model"))
                        .desired_width(field_width(ui, FIELD_MAX))
                        .hint_text("model id"),
                )
            },
        );
    }
    if needs_no_key(&shown) && is_local(&shown) {
        f.row_plain(ui, "Key", None, |ui| {
            let line = |ui: &mut egui::Ui| {
                ui.set_min_height(theme::control_height(ui.ctx()));
                ui.add(
                    egui::Label::new(text::body("Local Ollama needs no key."))
                        .wrap()
                        .selectable(false),
                )
            };
            ui.horizontal(line).inner
        });
        return;
    }

    let mut storage = KeyStorage::from_source(&connection.api_key.source);
    let before = storage;
    f.row_plain(ui, "Stored in", None, |ui| {
        let combo = egui::ComboBox::from_id_salt(("connection_storage", row))
            .selected_text(storage.label())
            .width(field_width(ui, FIELD_MAX));
        let resp = widgets::combo_box(ui, combo, |ui| {
            for (choice, enabled) in [
                (KeyStorage::Keychain, keychain_available),
                (KeyStorage::Env, true),
                (
                    KeyStorage::File,
                    crate::platform::secure_file_storage_supported(),
                ),
            ] {
                ui.add_enabled_ui(enabled, |ui| {
                    widgets::menu_value(ui, &mut storage, choice, choice.label());
                });
            }
        });
        let said = says(ui, Field::Storage);
        if !said && storage == KeyStorage::Keychain && !keychain_available {
            note(
                ui,
                Tone::Warn,
                "The keychain can't be reached on this system. Choose another store.",
            );
        }
        resp
    });
    if storage != before {
        connection.api_key.source = storage.as_source().into();
        actions::bind_credential_place(connection, &kind, &dir, cfg);
        draft.show_key = false;
    }

    if storage == KeyStorage::Env {
        let var = connection.api_key.env_var.trim().to_owned();
        f.row(ui, "Variable", None, |ui| {
            let resp = ui.add(
                TextEdit::singleline(&mut connection.api_key.env_var)
                    .id(id("variable"))
                    .font(egui::TextStyle::Monospace)
                    .desired_width(field_width(ui, FIELD_MAX)),
            );
            if !says(ui, Field::Variable) {
                if env_var_is_set(&var) {
                    note(ui, Tone::Good, &format!("${var} is set"));
                } else {
                    let hint = if needs_no_key(&shown) {
                        format!("${var} isn't set. The request is sent without a key.")
                    } else {
                        format!("${var} isn't set in clipt9n's environment.")
                    };
                    note(ui, Tone::Neutral, &hint);
                }
            }
            resp
        });
        return;
    }
    let field = session.field_id(("connection.key", row, id_of(&shown)));
    let keeps = !in_repair && !matches!(fault, Some((Field::Key, _)));
    f.row(ui, "Key", None, |ui| {
        let wants_focus = *focus == Some(Focus::Key(row));
        if wants_focus {
            *focus = None;
        }
        let resp = key_input(
            ui,
            field,
            &mut draft.key,
            &mut draft.show_key,
            wants_focus,
            if keeps {
                "leave blank to keep current key"
            } else {
                "sk-…"
            },
        );
        if draft.key_cleared && draft.key.is_empty() {
            note(
                ui,
                Tone::Warn,
                "The connection changed, so the key you typed was cleared. Enter the key for \
                 this connection.",
            );
        } else {
            says(ui, Field::Key);
        }
        resp
    });
    f.row_plain(ui, "", None, |ui| {
        let accent = theme::palette(ui).accent_text;
        let link = ui.add(egui::Link::new(
            text::small("Get your API key from the provider dashboard").color(accent),
        ));
        widgets::focus_ring(ui, &link);
        if link.clicked() {
            *outcome = Some(SettingsOutcome::OpenProviderKeyUrl(
                crate::ui::setup::provider_key_url(&kind),
            ));
        }
        link
    });
}
