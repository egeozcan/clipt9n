//! Settings editor — a GUI over `config.toml`. Pure view plus pure
//! helpers; every side effect (writing the key to its backend,
//! persisting the file, rebuilding the provider) lives in
//! `src/app/settings.rs`.
//!
//! The model carries a *working copy* of `Config`. Nothing the user
//! types touches the live config until they press Save, and Save runs
//! the same `Config::validate` the file loader runs — the editor must
//! never be able to write a config that the next launch refuses to
//! load.
//!
//! Not editable here on purpose: `[templates]`. Those are override
//! *paths*, not values a user tunes — the template bodies themselves get
//! their own window (`ui/templates.rs`, "Edit prompt templates…" in the
//! tray), which validates through the startup loader before it writes.
//! Editing the paths remains a config-file job; the Behavior tab points
//! at the config folder.

use egui::{
    pos2, vec2, Align, Align2, Layout, Margin, Rect, Role, Sense, Stroke, TextEdit, UiBuilder,
    Vec2, WidgetInfo,
};
use zeroize::Zeroizing;

use crate::config::{hotkey_combo_display, Config};
use crate::ui::theme::{self, space, text, Palette, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::widgets::{self, ConfirmOutcome, Icon, Kind, Tone};

/// Initial settings-window size (resizable down to 480×420; below
/// [`NARROW_WIDTH`] the page nav becomes a ComboBox).
pub const SETTINGS_INNER_SIZE: Vec2 = Vec2::new(700.0, 640.0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsTab {
    #[default]
    Provider,
    Languages,
    Hotkeys,
    Behavior,
    Appearance,
}

impl SettingsTab {
    pub fn all() -> [Self; 5] {
        [
            Self::Provider,
            Self::Languages,
            Self::Hotkeys,
            Self::Behavior,
            Self::Appearance,
        ]
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Provider => "Provider",
            Self::Languages => "Languages",
            Self::Hotkeys => "Hotkeys",
            Self::Behavior => "Behavior",
            Self::Appearance => "Appearance",
        }
    }
}

/// Where the API key lives. Mirrors the `provider.api_key.source`
/// values `secrets::resolve` actually honors. `"prompt"` is accepted by
/// the loader but resolves as env, so the editor shows it as `Env`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeyStorage {
    #[default]
    Keychain,
    Env,
    File,
}

impl KeyStorage {
    pub fn from_source(source: &str) -> Self {
        match source {
            "keychain" => Self::Keychain,
            "file" => Self::File,
            _ => Self::Env,
        }
    }

    pub fn as_source(self) -> &'static str {
        match self {
            Self::Keychain => "keychain",
            Self::Env => "env",
            Self::File => "file",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Keychain => "System keychain",
            Self::Env => "Environment variable",
            Self::File => "Key file (0600)",
        }
    }
}

/// What the settings window paints per frame.
#[derive(Debug, Clone, Default)]
pub struct SettingsModel {
    /// This opening of the form: every text field's id is keyed by it
    /// and the field (`EditorSession::field_id`), so no field shares
    /// widget state (undo history) with another field or session — a
    /// field appearing above another can't shift ids either.
    pub session: widgets::EditorSession,
    /// Working copy. Edited freely; only committed on Save.
    pub cfg: Config,
    /// The config the form opened with (the file), for the dirty check.
    pub original: Config,
    /// What the running process actually has in effect, for the
    /// "restart to apply" notice ([`restart_required`]). `None` (tests,
    /// defaults) falls back to `original`.
    pub running: Option<RunningState>,
    pub tab: SettingsTab,
    /// New API key, if the user typed one. Empty means "keep the key
    /// that's already stored".
    pub api_key: Zeroizing<String>,
    pub show_key: bool,
    pub key_storage: KeyStorage,
    /// Probed once at open. When false the Keychain option is disabled.
    pub keychain_available: bool,
    /// Whether a key currently resolves through the *live* config.
    /// Drives the "leave blank to keep the stored key" hint versus the
    /// "no key stored yet" warning.
    pub has_stored_key: bool,
    /// Explicit acknowledgement required when the provider origin changes.
    pub provider_origin_change_confirmed: bool,
    /// Populated by the App when a save fails validation, key
    /// persistence, or provider construction.
    pub err_msg: String,
    /// Path shown next to the "Open config.toml" escape hatch.
    pub config_path_display: String,
    /// Identity of the config bytes this editor was seeded from (or last
    /// committed). Save refuses to replace anything else, rather than
    /// silently reverting edits made in a text editor meanwhile
    /// (`app::atomic`).
    pub baseline: crate::app::atomic::FileBaseline,
    /// The file has comments, which Save can't keep: what is said about the
    /// copy it leaves ([`backup_note`]). `None` → nothing is lost.
    pub backup_note: Option<String>,
    /// Set when Save found config.toml changed on disk.
    pub conflict: Option<crate::ui::conflict::FileConflict>,
    /// "Discard unsaved changes?" is up (Esc / Cancel / native close on a
    /// dirty form).
    pub confirm_discard: bool,
    /// Banner at the top of the Provider tab when Settings was opened to
    /// repair a rejected key or a missing model/endpoint (B6). Empty → no
    /// banner. Its wording depends on where the key is stored.
    pub repair_banner: String,
    /// Offer "Use Keychain instead" under the repair banner (Env storage:
    /// the variable can only change outside the app, plus a relaunch).
    pub offer_keychain_switch: bool,
    /// The connection the repair banner and its actions are about. The
    /// moment the form shows another connection (Reload from disk into
    /// another tenant, an edited base URL or provider) the banner and its
    /// actions are dropped (`sync_repair`): they would name the wrong
    /// variable and act on the wrong credential.
    pub repair_for: Option<crate::config::ConnectionId>,
    /// Origin named by the repair banner (to reword it after the
    /// "Use Keychain instead" switch).
    pub repair_origin: String,
    /// Focus the new-key field on the next frame (Keychain/file repair).
    /// Cleared once focus has been requested.
    pub focus_key_field: bool,
    /// The running config (what clipt9n sends to right now). Origin
    /// changes are measured against it, not against `original` (the
    /// file): a config.toml edited to another origin, a repair, or a
    /// provider switch all need the explicit confirmation before Save
    /// can make that origin the live one. Set at open and after every
    /// save; `None` (tests, defaults) falls back to `original`.
    pub origin_anchor: Option<Config>,
    /// The connection the typed key (`api_key`) was entered for. A key is
    /// a credential for one provider, base URL and storage account: when
    /// any of those changes the draft is dropped (`sync_key_draft`).
    pub key_draft_for: Option<crate::config::ConnectionId>,
    /// A typed key was dropped because its connection changed; the New
    /// key row says so until another key is typed.
    pub key_draft_cleared: bool,
    /// Directory of config.toml: where a blank key-file path resolves
    /// (`<config dir>/api-key-<provider>`). `None` in tests that never
    /// touch file storage.
    pub config_dir: Option<std::path::PathBuf>,
    /// The connection `has_stored_key` was probed for. When the form
    /// shows another connection (provider, URL, storage, account, key
    /// file) the probe is redone (`sync_stored_key`) — "a key is already
    /// stored" must never describe a different credential.
    pub stored_key_for: Option<crate::config::ConnectionId>,
    /// The connection changed to a keychain account that was not probed
    /// (reading the keychain on every keystroke could prompt); the New
    /// key row asks for the key instead of claiming either way.
    pub stored_key_unchecked: bool,
}

impl SettingsModel {
    /// A confirmation is up; it owns the keyboard (no window shortcuts).
    pub fn has_modal(&self) -> bool {
        self.confirm_discard || self.conflict.as_ref().is_some_and(|c| c.confirm_reload)
    }

    /// The connection a key typed now would be stored for and sent to.
    pub fn draft_connection(&self) -> crate::config::ConnectionId {
        crate::config::ConnectionId::new(&self.cfg.provider, self.key_storage.as_source())
    }

    /// Whether the typed key (if any) belongs to the connection shown.
    pub fn key_draft_matches(&self) -> bool {
        self.api_key.is_empty()
            || self
                .key_draft_for
                .as_ref()
                .is_some_and(|bound| *bound == self.draft_connection())
    }
}

/// Said above the footer before a save that drops the file's comments.
pub fn backup_note(file: &str, copy: &str) -> String {
    format!("{file} has comments. Saving keeps a copy as {copy}.")
}

/// Bind a typed key to the connection it was typed for, and clear it
/// (re-masked) the moment provider, base URL or credential storage /
/// account changes — it must never be stored for, or sent to, another
/// connection.
pub fn sync_key_draft(model: &mut SettingsModel) {
    if model.api_key.is_empty() {
        model.key_draft_for = None;
        return;
    }
    let now = model.draft_connection();
    match &model.key_draft_for {
        None => {
            model.key_draft_for = Some(now);
            model.key_draft_cleared = false;
        }
        Some(bound) if *bound != now => {
            model.api_key.clear();
            model.show_key = false;
            model.key_draft_for = None;
            model.key_draft_cleared = true;
        }
        Some(_) => {}
    }
}

/// The `[provider.api_key]` a Save would read with the form as shown: the
/// chosen storage, and a blank key-file path resolved to the provider's
/// own default file (`FileSecrets::keyfile_path`).
pub fn draft_key_config(model: &SettingsModel) -> crate::config::ApiKeyConfig {
    let mut key = model.cfg.provider.api_key.clone();
    key.source = model.key_storage.as_source().into();
    if model.key_storage == KeyStorage::File && key.path.trim().is_empty() {
        if let Some(dir) = &model.config_dir {
            key.path = crate::secrets::FileSecrets::keyfile_path(dir, &model.cfg.provider.kind)
                .to_string_lossy()
                .into_owned();
        }
    }
    key
}

/// Keep "a key is already stored" bound to the connection it was probed
/// for. When the form shows another connection the answer is re-probed
/// (key file, environment variable) or marked unchecked (keychain), so
/// a provider switch never inherits the previous provider's stored key.
pub fn sync_stored_key(model: &mut SettingsModel) {
    let now = model.draft_connection();
    match &model.stored_key_for {
        None => model.stored_key_for = Some(now),
        Some(bound) if *bound != now => {
            match model.key_storage {
                KeyStorage::File | KeyStorage::Env => {
                    model.has_stored_key = crate::secrets::resolve(&draft_key_config(model))
                        .get_api_key()
                        .is_ok();
                    model.stored_key_unchecked = false;
                }
                KeyStorage::Keychain => {
                    model.has_stored_key = false;
                    model.stored_key_unchecked = true;
                }
            }
            model.stored_key_for = Some(now);
        }
        Some(_) => {}
    }
}

/// Switch the form to provider `id`. Its defaults come with it, and so
/// does a key file of its own: the file path is part of the credential's
/// identity, so the previous provider's key file is neither reused (its
/// key sent to the new provider) nor overwritten by the new provider's
/// key. Switching back to the provider the form opened with restores
/// that provider's credential configuration.
pub fn switch_provider(model: &mut SettingsModel, id: &str) {
    if model.cfg.provider.kind == id {
        return;
    }
    let Ok(profile) = crate::llm::profiles::provider_profile(id) else {
        return;
    };
    model.cfg.provider.kind = id.to_string();
    model.cfg.provider.model = profile.default_model.to_string();
    model.cfg.provider.base_url = profile.default_base_url.to_string();
    if model.original.provider.kind == id {
        model.cfg.provider.api_key.account = model.original.provider.api_key.account.clone();
        model.cfg.provider.api_key.env_var = model.original.provider.api_key.env_var.clone();
        model.cfg.provider.api_key.path = model.original.provider.api_key.path.clone();
    } else {
        model.cfg.provider.api_key.account = profile.account.to_string();
        model.cfg.provider.api_key.env_var = profile.env_var.to_string();
        // Blank resolves to `<config dir>/api-key-<provider>` (shown as
        // the field's hint, and filled in on Save).
        model.cfg.provider.api_key.path.clear();
    }
    model.provider_origin_change_confirmed = false;
}

/// Keep the repair banner bound to its connection: when the draft's
/// connection is no longer the one being repaired, the banner, the
/// keychain offer and the key-field focus go away.
pub fn sync_repair(model: &mut SettingsModel) {
    let Some(bound) = &model.repair_for else {
        return;
    };
    if *bound != model.draft_connection() {
        model.repair_banner.clear();
        model.offer_keychain_switch = false;
        model.focus_key_field = false;
        model.repair_for = None;
    }
}

/// Repair banner for a rejected key, by storage (spec §5 "401 repair").
pub fn key_rejected_banner(origin: &str, storage: KeyStorage, env_var: &str) -> String {
    match storage {
        KeyStorage::Env => format!(
            "{origin} rejected the key in ${env_var}. Update it and relaunch clipt9n, \
             or store a key in the Keychain instead."
        ),
        KeyStorage::Keychain | KeyStorage::File => format!(
            "{origin} rejected the API key (401). Enter a new key and Save; \
             your next translation confirms it."
        ),
    }
}

/// Repair banner for a connection that has no key yet, by storage.
pub fn key_missing_banner(origin: &str, storage: KeyStorage, env_var: &str) -> String {
    match storage {
        KeyStorage::Env => format!(
            "There is no API key for {origin} yet: ${env_var} isn't set. Set it and relaunch \
             clipt9n, or store a key in the Keychain instead."
        ),
        KeyStorage::Keychain | KeyStorage::File => {
            format!("There is no API key for {origin} yet. Enter one and Save, then retry.")
        }
    }
}

/// Banner when Settings is opened from a failure whose connection is no
/// longer the running one (the provider or base URL changed since): the
/// failure is history, and no key is asked for on its behalf.
pub fn historical_failure_banner(
    failed: &str,
    now: &str,
    failed_connection: &crate::config::ConnectionId,
    running: &crate::config::ConnectionId,
) -> String {
    if failed != now {
        return format!(
            "This failure was from {failed}; clipt9n now sends to {now}. A new key entered here \
             is stored for {now}."
        );
    }
    let mut changed = Vec::new();
    if failed_connection.provider != running.provider {
        changed.push("provider");
    }
    if failed_connection.base_url != running.base_url {
        changed.push("base URL");
    }
    if failed_connection.storage != running.storage
        || failed_connection.credential != running.credential
    {
        changed.push("key storage");
    }
    let what = if changed.is_empty() {
        "connection".to_string()
    } else {
        changed.join(" and ")
    };
    format!(
        "This failure was from an earlier connection to {failed} (the {what} has changed since). \
         A new key entered here is stored for the current connection, not that one."
    )
}

/// Whether the working copy differs from what the editor opened with —
/// the open-work guard only protects editors that hold typed work.
/// Esc / Cancel / native close: a clean form closes, a dirty one asks
/// "Discard unsaved changes?" first (B12).
pub fn request_close(model: &mut SettingsModel) -> Option<SettingsOutcome> {
    if settings_dirty(model) {
        model.confirm_discard = true;
        None
    } else {
        Some(SettingsOutcome::Cancel)
    }
}

pub fn settings_dirty(model: &SettingsModel) -> bool {
    !model.api_key.is_empty()
        || model.key_storage != KeyStorage::from_source(&model.original.provider.api_key.source)
        || toml::to_string(&model.cfg).ok() != toml::to_string(&model.original).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsOutcome {
    /// Save button (or Cmd/Ctrl+S) — commit the working copy.
    Save,
    /// Close without saving: Cancel/Esc on a clean form, or Discard in
    /// the unsaved-changes confirmation.
    Cancel,
    /// Escape hatch to the raw file, for the sections the GUI omits.
    OpenConfigFile,
    /// An action from the file-conflict banner.
    Conflict(crate::ui::conflict::ConflictAction),
    /// "Get your API key" link.
    OpenProviderKeyUrl(&'static str),
}

/// The parts of the running process a Save can't change in place.
#[derive(Debug, Clone, Default)]
pub struct RunningState {
    /// Hotkeys registered at startup.
    pub hotkeys: crate::config::HotkeyConfig,
    /// The history store is open (it is opened, or not, at startup).
    pub history_store_open: bool,
}

/// Changes that the running process cannot pick up in place, measured
/// against what is in effect *now* — not against the file the form was
/// seeded from, which may already differ from it. Global hotkeys are
/// registered once at startup; the history store is opened (or not) at
/// startup, so turning history on needs a relaunch when it isn't open —
/// turning it off applies at once (inserts check the setting). Everything
/// else applies the moment Save succeeds.
pub fn restart_required(model: &SettingsModel) -> Vec<&'static str> {
    let (hotkeys, store_open) = match &model.running {
        Some(running) => (&running.hotkeys, running.history_store_open),
        None => (&model.original.hotkey, model.original.history.enabled),
    };
    let mut reasons = Vec::new();
    if model.cfg.hotkey != *hotkeys {
        reasons.push("hotkey changes");
    }
    if model.cfg.history.enabled && !store_open {
        reasons.push("enabling history");
    }
    reasons
}

pub use crate::config::{hotkey_conflicts, unsupported_hotkey_keys};

/// Whether the edited provider base URL has a different origin from the
/// configuration snapshot opened by the settings window.
pub fn provider_origin_changed(model: &SettingsModel) -> bool {
    let anchor = model.origin_anchor.as_ref().unwrap_or(&model.original);
    provider_origins_differ(anchor, &model.cfg)
}

/// The origin-change note and its confirmation checkbox.
fn origin_consent(ui: &mut egui::Ui, model: &mut SettingsModel) -> egui::Response {
    ui.spacing_mut().item_spacing.y = space::S;
    let origin = crate::ui::prompt::destination(&model.cfg).origin;
    let running = model
        .origin_anchor
        .as_ref()
        .map(|c| crate::ui::prompt::destination(c).origin);
    let line = match running {
        Some(running) if running != origin => format!(
            "Requests and your API key will go to {origin} (clipt9n now sends to {running})."
        ),
        _ => format!("Requests and your API key will go to {origin}."),
    };
    note(ui, Tone::Warn, &line);
    wrapping_checkbox(
        ui,
        &mut model.provider_origin_change_confirmed,
        "I confirm sending API credentials and text to this new provider origin",
    )
}

/// Whether `candidate` sends requests (and the key) to a different
/// origin than `running`. An unparseable URL on either side compares as
/// text, so it can't slip through as "same".
pub fn provider_origins_differ(running: &Config, candidate: &Config) -> bool {
    match (running.provider_endpoint(), candidate.provider_endpoint()) {
        (Ok(running), Ok(candidate)) => !running.same_origin(&candidate),
        _ => running.provider.base_url != candidate.provider.base_url,
    }
}

fn save_enabled_with_file_storage(
    model: &SettingsModel,
    secure_file_storage_supported: bool,
) -> bool {
    hotkey_conflicts(&model.cfg).is_empty()
        && unsupported_hotkey_keys(&model.cfg).is_empty()
        && (model.key_storage != KeyStorage::File || secure_file_storage_supported)
        && (!provider_origin_changed(model) || model.provider_origin_change_confirmed)
}

/// Whether Save should be clickable. Blocked only by things the editor
/// can detect locally; provider/key errors surface after the attempt.
pub fn save_enabled(model: &SettingsModel) -> bool {
    save_enabled_with_file_storage(model, crate::platform::secure_file_storage_supported())
}

/// Below this window width the page nav collapses into a ComboBox and
/// form labels stack above their controls (plan §3).
pub const NARROW_WIDTH: f32 = 600.0;
/// Width of the page nav column.
const NAV_WIDTH: f32 = 172.0;
/// Height of one nav row.
const NAV_ROW: f32 = 32.0;

/// Paint the settings window. Returns at most one outcome per frame.
pub fn draw(ui: &mut egui::Ui, model: &mut SettingsModel) -> Option<SettingsOutcome> {
    let ctx = &ui.ctx().clone();
    // A draft key never outlives the connection it was typed for —
    // whether that changed in the form or in the model between frames.
    // Likewise a repair banner never outlives its connection.
    sync_key_draft(model);
    sync_repair(model);
    sync_stored_key(model);
    let mut outcome: Option<SettingsOutcome> = None;
    let dirty = settings_dirty(model);
    let can_save = dirty && save_enabled(model);

    // Keyboard: Esc discards, Cmd/Ctrl+S saves. Checked before paint so
    // a shortcut wins over whatever widget holds focus.
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let save_combo = widgets::command_key_pressed(ctx, egui::Key::S);
    // Precedence: an open dropdown swallows its own Esc (dismissing a
    // combo box must not close the form); an open modal owns Esc next.
    let popup_open = ctx.any_popup_open();
    let modal_open = model.has_modal();
    if esc && !popup_open && !modal_open {
        outcome = request_close(model);
    } else if save_combo && !modal_open && can_save {
        outcome = Some(SettingsOutcome::Save);
    }

    if model.confirm_discard {
        match widgets::confirm_modal(
            ctx,
            egui::Id::unique("clipt9n.settings.discard"),
            &widgets::Confirm {
                title: "Discard unsaved changes?",
                body: "Your edits in Settings haven't been saved.",
                confirm: "Discard",
                cancel: "Keep editing",
                danger: true,
            },
        ) {
            ConfirmOutcome::Open => {}
            ConfirmOutcome::Cancelled => model.confirm_discard = false,
            ConfirmOutcome::Confirmed => {
                model.confirm_discard = false;
                outcome = Some(SettingsOutcome::Cancel);
            }
        }
    }

    // The footer only records which button fired; the model is routed
    // after the body has released its borrow.
    #[derive(Clone, Copy)]
    enum FooterClick {
        OpenConfig,
        Cancel,
        Save,
    }
    let mut footer_click: Option<FooterClick> = None;
    let path = model.config_path_display.clone();
    widgets::transient_window(ui, |ui| {
        widgets::with_footer(
            ui,
            &[("Cmd+S", "save"), ("Esc", "close")],
            |ui| draw_body(ui, model, dirty, &mut outcome),
            |ui| {
                let open = widgets::button(ui, Kind::Ghost, "Open config.toml", None);
                let open = if path.is_empty() {
                    open
                } else {
                    open.on_hover_text(&path)
                };
                if open.clicked() {
                    footer_click = Some(FooterClick::OpenConfig);
                }
                if widgets::button(ui, Kind::Secondary, "Cancel", None).clicked() {
                    footer_click = Some(FooterClick::Cancel);
                }
                let save = ui
                    .add_enabled_ui(can_save, |ui| {
                        widgets::button(ui, Kind::Primary, "Save", None)
                    })
                    .inner;
                if save.clicked() {
                    footer_click = Some(FooterClick::Save);
                }
            },
        );
    });
    match footer_click {
        Some(FooterClick::OpenConfig) => outcome = Some(SettingsOutcome::OpenConfigFile),
        Some(FooterClick::Cancel) => outcome = request_close(model),
        Some(FooterClick::Save) if can_save => outcome = Some(SettingsOutcome::Save),
        _ => {}
    }
    // Edits made this pass (a provider switch, a new account) drop a key
    // typed for the previous connection before any Save acts on it.
    sync_key_draft(model);
    sync_repair(model);
    sync_stored_key(model);

    outcome
}

/// One-line description under each page title.
fn page_subtitle(tab: SettingsTab) -> &'static str {
    match tab {
        SettingsTab::Provider => "Where your text is sent, and where the API key is kept.",
        SettingsTab::Languages => "The languages offered in the picker, in order.",
        SettingsTab::Hotkeys => "Global shortcuts. Changes apply after a relaunch.",
        SettingsTab::Behavior => "Size checks, glossary matching and history.",
        SettingsTab::Appearance => "How clipt9n looks on this Mac or PC.",
    }
}

fn draw_body(
    ui: &mut egui::Ui,
    model: &mut SettingsModel,
    dirty: bool,
    outcome: &mut Option<SettingsOutcome>,
) {
    let full = ui.available_rect_before_wrap();
    let narrow = full.width() < NARROW_WIDTH;
    if narrow {
        ui.scope_builder(UiBuilder::new().max_rect(full), |ui| {
            draw_content(ui, model, dirty, true, outcome);
        });
        return;
    }
    let p = theme::palette(ui);
    let nav_rect = Rect::from_min_size(full.min, vec2(NAV_WIDTH, full.height()));
    ui.painter().rect_filled(nav_rect, 0, p.surface_2);
    ui.painter().vline(
        nav_rect.right() - 0.5,
        nav_rect.y_range(),
        Stroke::new(1.0, p.border_soft),
    );
    ui.scope_builder(
        UiBuilder::new()
            .max_rect(nav_rect.shrink2(vec2(space::S, space::M)))
            .layout(Layout::top_down(Align::Min)),
        |ui| draw_nav(ui, model),
    );
    let content_rect = Rect::from_min_max(pos2(nav_rect.right(), full.top()), full.max);
    ui.scope_builder(UiBuilder::new().max_rect(content_rect), |ui| {
        draw_content(ui, model, dirty, false, outcome);
    });
}

/// The page list: `accent_soft` fill and a 3px `accent_text` bar on the
/// selected page (plan §2.1 "Focus ≠ selection").
fn draw_nav(ui: &mut egui::Ui, model: &mut SettingsModel) {
    ui.spacing_mut().item_spacing.y = 2.0;
    for tab in SettingsTab::all() {
        let selected = model.tab == tab;
        let (rect, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), NAV_ROW), Sense::click());
        let name = tab.label();
        resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, selected, name));
        if resp.clicked() {
            model.tab = tab;
        }
        if ui.is_rect_visible(rect) {
            let p = theme::palette(ui);
            let painter = ui.painter();
            if selected {
                painter.rect_filled(
                    rect,
                    RADIUS_CONTROL,
                    Palette::over(p.accent_soft, p.surface_2),
                );
                painter.rect_filled(
                    Rect::from_min_size(
                        pos2(rect.left(), rect.top() + 7.0),
                        vec2(3.0, rect.height() - 14.0),
                    ),
                    2,
                    p.accent_text,
                );
            } else if resp.hovered() {
                painter.rect_filled(rect, RADIUS_CONTROL, p.surface_3);
            }
            let (font, color) = if selected {
                (theme::strong_font(ui.ctx(), theme::size::BODY), p.ink)
            } else {
                (egui::FontId::proportional(theme::size::BODY), p.ink_2)
            };
            painter.text(
                pos2(rect.left() + space::M + 2.0, rect.center().y),
                Align2::LEFT_CENTER,
                name,
                font,
                color,
            );
            widgets::focus_ring(ui, &resp);
        }
    }
}

fn draw_content(
    ui: &mut egui::Ui,
    model: &mut SettingsModel,
    dirty: bool,
    narrow: bool,
    outcome: &mut Option<SettingsOutcome>,
) {
    let p = theme::palette(ui);
    let mx = if narrow { space::L } else { space::XL } as i8;
    let id = egui::Id::unique("clipt9n.settings.body");
    let restart = restart_required(model);
    // Only while there is something to save.
    let backup_note = model.backup_note.clone().filter(|_| dirty);
    let has_messages = !model.err_msg.is_empty() || !restart.is_empty() || backup_note.is_some();
    let messages_margin = Margin {
        left: mx,
        right: mx,
        top: space::S as i8,
        bottom: space::M as i8,
    };
    let messages = |ui: &mut egui::Ui, err: &str| {
        ui.spacing_mut().item_spacing.y = space::S;
        if !err.is_empty() {
            widgets::banner(ui, Tone::Bad, err);
        }
        if !restart.is_empty() {
            widgets::banner(
                ui,
                Tone::Warn,
                &format!("Takes effect on next launch: {}.", restart.join(", ")),
            );
        }
        if let Some(note) = &backup_note {
            ui.add(
                egui::Label::new(text::small(note).color(p.ink_3))
                    .wrap()
                    .selectable(false),
            );
        }
    };

    if crate::ui::glossary::bands::stacked(ui, id, PAGE_MIN) {
        // Short window with banners up: header, page and messages scroll
        // together rather than squeezing the page to nothing.
        let (mut top_h, mut bottom_h) = (0.0, 0.0);
        egui::ScrollArea::vertical()
            .id_salt(("settings_stacked", model.tab))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                top_h = draw_header_band(ui, model, dirty, narrow, mx, outcome);
                draw_page(ui, model, narrow, mx, outcome);
                if has_messages {
                    let err = model.err_msg.clone();
                    bottom_h = egui::Frame::new()
                        .inner_margin(messages_margin)
                        .show(ui, |ui| messages(ui, &err))
                        .response
                        .rect
                        .height();
                }
                crate::ui::widgets::reveal_keyboard_focus(ui);
            });
        crate::ui::glossary::bands::record(ui, id, top_h, bottom_h);
        return;
    }

    let top_h = draw_header_band(ui, model, dirty, narrow, mx, outcome);
    // Errors and the restart notice sit above the footer, outside the
    // scrolling page, so they're visible whatever is scrolled into view.
    let mut bottom_h = 0.0;
    if has_messages {
        let err = model.err_msg.clone();
        bottom_h = egui::Panel::bottom("settings_messages")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.surface)
                    .inner_margin(messages_margin),
            )
            .show(ui, |ui| messages(ui, &err))
            .response
            .rect
            .height();
    }
    let avail = ui.available_height().max(0.0);
    egui::ScrollArea::vertical()
        .id_salt(("settings_page_body", model.tab))
        .max_height(avail)
        .min_scrolled_height(avail)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            draw_page(ui, model, narrow, mx, outcome);
            crate::ui::widgets::reveal_keyboard_focus(ui);
        });
    crate::ui::glossary::bands::record(ui, id, top_h, bottom_h);
}

/// Smallest page height before the whole body scrolls.
const PAGE_MIN: f32 = 120.0;

/// Page title (or the page selector when narrow), dirty pill, subtitle
/// and the conflict banner, with a hairline under it. Returns its height.
fn draw_header_band(
    ui: &mut egui::Ui,
    model: &mut SettingsModel,
    dirty: bool,
    narrow: bool,
    mx: i8,
    outcome: &mut Option<SettingsOutcome>,
) -> f32 {
    let p = theme::palette(ui);
    let rect = egui::Frame::new()
        .inner_margin(Margin {
            left: mx,
            right: mx,
            top: space::L as i8,
            bottom: space::S as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = space::XS;
            ui.horizontal(|ui| {
                ui.set_min_height(theme::control_height(ui.ctx()));
                if narrow {
                    let resp = egui::ComboBox::from_id_salt("settings_page")
                        .selected_text(text::body_strong(model.tab.label()).color(p.ink))
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for tab in SettingsTab::all() {
                                ui.selectable_value(&mut model.tab, tab, tab.label());
                            }
                        })
                        .response
                        .accessible_name("Settings page");
                    widgets::focus_ring(ui, &resp);
                } else {
                    ui.add(
                        egui::Label::new(text::title(model.tab.label()).color(p.ink))
                            .selectable(false),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if dirty {
                        widgets::pill(ui, Tone::Warn, "Unsaved changes");
                    }
                });
            });
            ui.add(
                egui::Label::new(text::small(page_subtitle(model.tab)).color(p.ink_3))
                    .wrap()
                    .selectable(false),
            );
            if let Some(conflict) = model.conflict.as_mut() {
                ui.add_space(space::S);
                if let Some(action) = crate::ui::conflict::draw(ui, conflict) {
                    *outcome = Some(SettingsOutcome::Conflict(action));
                }
            }
            // The Provider page asks under Base URL; every other page asks
            // here, so a save made from any page can't switch the live
            // origin unconfirmed (e.g. config.toml was edited to another
            // origin and only the theme was changed).
            if model.tab != SettingsTab::Provider && provider_origin_changed(model) {
                ui.add_space(space::S);
                origin_consent(ui, model);
            }
        })
        .response
        .rect;
    ui.painter().hline(
        ui.max_rect().x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    rect.height()
}

fn draw_page(
    ui: &mut egui::Ui,
    model: &mut SettingsModel,
    narrow: bool,
    mx: i8,
    outcome: &mut Option<SettingsOutcome>,
) {
    egui::Frame::new()
        .inner_margin(Margin {
            left: mx,
            right: mx,
            top: space::L as i8,
            bottom: space::XL as i8,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(space::S, 10.0);
            let f = Form { narrow };
            match model.tab {
                SettingsTab::Provider => draw_provider_tab(ui, f, model, outcome),
                SettingsTab::Languages => draw_languages_tab(ui, f, model),
                SettingsTab::Hotkeys => draw_hotkeys_tab(ui, f, model),
                SettingsTab::Behavior => draw_behavior_tab(ui, f, model),
                SettingsTab::Appearance => draw_appearance_tab(ui, f, model),
            }
        });
}

// -----------------------------------------------------------------------
// Form building blocks
// -----------------------------------------------------------------------

/// Layout mode of the form rows on the current page.
#[derive(Clone, Copy)]
struct Form {
    /// Labels stack above controls (window < [`NARROW_WIDTH`]).
    narrow: bool,
}

impl Form {
    /// A labelled row: the 132px label column and control (wide), or the
    /// label stacked above the control (narrow), with optional help under
    /// the control. The control is labelled by the visible label and gets
    /// the focus ring.
    fn row(
        self,
        ui: &mut egui::Ui,
        label: &str,
        help: Option<&str>,
        add: impl FnOnce(&mut egui::Ui) -> egui::Response,
    ) -> egui::Response {
        self.row_impl(ui, label, help, true, add)
    }

    /// A row whose control paints its own focus ring (checkbox,
    /// segmented control).
    fn row_plain(
        self,
        ui: &mut egui::Ui,
        label: &str,
        help: Option<&str>,
        add: impl FnOnce(&mut egui::Ui) -> egui::Response,
    ) -> egui::Response {
        self.row_impl(ui, label, help, false, add)
    }

    /// A checkbox in the control column; `label` may be empty for the
    /// second and later checkboxes of a group.
    fn check(
        self,
        ui: &mut egui::Ui,
        label: &str,
        value: &mut bool,
        text: &str,
        help: Option<&str>,
    ) -> egui::Response {
        let narrow = self.narrow;
        self.row_impl(ui, label, help, false, |ui| {
            if !narrow {
                // Centre the 26px checkbox on the 30px label line.
                ui.add_space(2.0);
            }
            widgets::checkbox(ui, value, text)
        })
    }

    fn row_impl(
        self,
        ui: &mut egui::Ui,
        label: &str,
        help: Option<&str>,
        ring: bool,
        add: impl FnOnce(&mut egui::Ui) -> egui::Response,
    ) -> egui::Response {
        let p = theme::palette(ui);
        let control = |ui: &mut egui::Ui, label_id: Option<egui::Id>| {
            ui.spacing_mut().item_spacing.y = space::XS;
            let mut resp = add(ui);
            if let Some(id) = label_id {
                resp = resp.labelled_by(id);
            }
            if ring {
                widgets::focus_ring(ui, &resp);
            }
            if let Some(help) = help {
                ui.add(
                    egui::Label::new(text::small(help).color(p.ink_3))
                        .wrap()
                        .selectable(false),
                );
            }
            resp
        };
        if self.narrow {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = space::XS;
                let id = (!label.is_empty()).then(|| {
                    ui.add(egui::Label::new(text::body(label).color(p.ink_2)).selectable(false))
                        .id
                });
                control(ui, id)
            })
            .inner
        } else {
            let h = theme::control_height(ui.ctx());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = space::M;
                let label_resp = ui
                    .allocate_ui_with_layout(
                        vec2(widgets::FIELD_LABEL_WIDTH, h),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.set_min_size(vec2(widgets::FIELD_LABEL_WIDTH, h));
                            (!label.is_empty()).then(|| {
                                ui.add(
                                    egui::Label::new(text::body(label).color(p.ink_2))
                                        .truncate()
                                        .selectable(false),
                                )
                            })
                        },
                    )
                    .inner;
                ui.vertical(|ui| control(ui, label_resp.map(|r| r.id)))
                    .inner
            })
            .inner
        }
    }
}

/// Width of text fields and dropdowns in the control column, so their
/// right edges line up.
const FIELD_MAX: f32 = 360.0;

/// Width for a text field: `max` points, or the space left if smaller.
fn field_width(ui: &egui::Ui, max: f32) -> f32 {
    ui.available_width().min(max)
}

/// Section title with a little air above it (the first one sits flush).
fn section(ui: &mut egui::Ui, first: bool, title: &str, help: Option<&str>) {
    if !first {
        ui.add_space(space::M);
    }
    widgets::section(ui, title, help);
}

/// A one-line status message under a control: muted for hints, toned and
/// with an icon for good / warn.
fn note(ui: &mut egui::Ui, tone: Tone, message: &str) {
    let p = theme::palette(ui);
    let (glyph, color) = match tone {
        Tone::Good => (Some(Icon::Check), p.good),
        Tone::Warn => (Some(Icon::Warning), p.warn),
        Tone::Bad => (Some(Icon::Warning), p.bad),
        Tone::Neutral | Tone::Accent => (None, p.ink_3),
    };
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if let Some(g) = glyph {
            widgets::icon(ui, g, 14.0, color);
        }
        ui.add(
            egui::Label::new(text::small(message).color(color))
                .wrap()
                .selectable(false),
        );
    });
}

/// A checkbox whose (long) text wraps. The checkbox node carries the full
/// text as its accessible name; the text is painted (no second node) and
/// clicking it toggles too.
fn wrapping_checkbox(ui: &mut egui::Ui, checked: &mut bool, label: &str) -> egui::Response {
    let p = theme::palette(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let mut resp = widgets::checkbox(ui, checked, "");
        let galley = ui.painter().layout(
            label.to_owned(),
            egui::FontId::proportional(theme::size::BODY),
            p.ink,
            ui.available_width().max(80.0),
        );
        let (rect, text_resp) = ui.allocate_exact_size(
            vec2(galley.size().x, galley.size().y.max(resp.rect.height())),
            Sense::CLICK,
        );
        let y = rect.top() + (resp.rect.height() - galley.rows[0].height()).max(0.0) / 2.0;
        ui.painter()
            .galley(pos2(rect.left(), y).round(), galley, p.ink);
        if text_resp.clicked() {
            *checked = !*checked;
            resp.mark_changed();
        }
        let (enabled, value, name) = (ui.is_enabled(), *checked, label.to_owned());
        resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, value, &name));
        resp
    })
    .inner
}

// -----------------------------------------------------------------------
// Pages
// -----------------------------------------------------------------------

fn draw_provider_tab(
    ui: &mut egui::Ui,
    f: Form,
    model: &mut SettingsModel,
    outcome: &mut Option<SettingsOutcome>,
) {
    if !model.repair_banner.is_empty() {
        widgets::banner(ui, Tone::Bad, &model.repair_banner);
        if model.offer_keychain_switch
            && model.keychain_available
            && widgets::button(
                ui,
                Kind::Secondary,
                "Use Keychain instead",
                Some(Icon::Lock),
            )
            .clicked()
        {
            model.key_storage = KeyStorage::Keychain;
            model.offer_keychain_switch = false;
            model.focus_key_field = true;
            // The repair moves with this switch: same provider and URL,
            // now a Keychain credential.
            if model.repair_for.is_some() {
                model.repair_for = Some(model.draft_connection());
                model.repair_banner =
                    key_rejected_banner(&model.repair_origin, KeyStorage::Keychain, "");
            }
        }
        ui.add_space(space::XS);
    }

    section(ui, true, "Connection", None);

    let providers = crate::ui::setup::providers();
    let current_label = providers
        .iter()
        .find(|(id, _, _)| *id == model.cfg.provider.kind)
        .map(|(_, label, _)| *label)
        .unwrap_or("(custom)");
    f.row(ui, "Provider", None, |ui| {
        egui::ComboBox::from_id_salt("provider_kind")
            .selected_text(current_label)
            .width(field_width(ui, FIELD_MAX))
            .show_ui(ui, |ui| {
                for (id, label, _env_var) in &providers {
                    let mut selected = model.cfg.provider.kind.clone();
                    if ui
                        .selectable_value(&mut selected, (*id).to_string(), *label)
                        .clicked()
                        && selected != model.cfg.provider.kind
                    {
                        // Switching provider carries its defaults with
                        // it — same courtesy the setup wizard extends,
                        // and it keeps `Config::normalize` from having
                        // to guess on the next load.
                        switch_provider(model, &selected);
                    }
                }
            })
            .response
    });

    f.row(ui, "Model", None, |ui| {
        ui.add(
            TextEdit::singleline(&mut model.cfg.provider.model)
                .id(model.session.field_id("provider.model"))
                .desired_width(field_width(ui, FIELD_MAX))
                .hint_text("model id"),
        )
    });
    f.row(ui, "Base URL", None, |ui| {
        let resp = ui.add(
            TextEdit::singleline(&mut model.cfg.provider.base_url)
                .id(model.session.field_id("provider.base_url"))
                .desired_width(field_width(ui, FIELD_MAX))
                .hint_text("https://…"),
        );
        if resp.changed() {
            model.provider_origin_change_confirmed = false;
        }
        resp
    });
    if provider_origin_changed(model) {
        f.row_plain(ui, "", None, |ui| origin_consent(ui, model));
    }
    f.row(ui, "Timeout", None, |ui| {
        ui.add(
            egui::DragValue::new(&mut model.cfg.provider.timeout_seconds)
                .range(1..=600)
                .suffix(" s"),
        )
    });

    section(
        ui,
        false,
        "API key",
        Some("Choose where the key lives first, then enter it."),
    );

    let storage_before = model.key_storage;
    f.row(ui, "Stored in", None, |ui| {
        egui::ComboBox::from_id_salt("key_storage")
            .selected_text(model.key_storage.label())
            .width(field_width(ui, FIELD_MAX))
            .show_ui(ui, |ui| {
                ui.add_enabled_ui(model.keychain_available, |ui| {
                    ui.selectable_value(
                        &mut model.key_storage,
                        KeyStorage::Keychain,
                        KeyStorage::Keychain.label(),
                    );
                });
                ui.selectable_value(
                    &mut model.key_storage,
                    KeyStorage::Env,
                    KeyStorage::Env.label(),
                );
                ui.add_enabled_ui(crate::platform::secure_file_storage_supported(), |ui| {
                    ui.selectable_value(
                        &mut model.key_storage,
                        KeyStorage::File,
                        KeyStorage::File.label(),
                    );
                });
            })
            .response
    });
    // Storage first, then key (B11): environment storage is read-only,
    // so switching to it drops a typed key instead of letting Save refuse.
    if model.key_storage != storage_before {
        // A reveal never outlives the storage it was chosen for.
        model.show_key = false;
        if model.key_storage == KeyStorage::Env {
            model.api_key.clear();
        }
    }
    let keychain_missing = !model.keychain_available && model.key_storage == KeyStorage::Keychain;
    let file_unsupported =
        !crate::platform::secure_file_storage_supported() && model.key_storage == KeyStorage::File;
    if keychain_missing || file_unsupported {
        f.row_plain(ui, "", None, |ui| {
            let r = ui.scope(|ui| {
                if keychain_missing {
                    note(
                        ui,
                        Tone::Warn,
                        "Keychain is unreachable on this system — pick another store.",
                    );
                }
                if file_unsupported {
                    note(
                        ui,
                        Tone::Warn,
                        "Key-file storage is unavailable on this platform — choose the keychain or an environment variable before saving.",
                    );
                }
            });
            r.response
        });
    }
    match model.key_storage {
        KeyStorage::Env => {
            let var = model.cfg.provider.api_key.env_var.trim().to_owned();
            f.row(ui, "Variable", None, |ui| {
                let resp = ui.add(
                    TextEdit::singleline(&mut model.cfg.provider.api_key.env_var)
                        .id(model.session.field_id("api_key.env_var"))
                        .font(egui::TextStyle::Monospace)
                        .desired_width(field_width(ui, FIELD_MAX)),
                );
                if env_var_is_set(&var) {
                    note(ui, Tone::Good, &format!("${var} is set"));
                } else {
                    note(
                        ui,
                        Tone::Warn,
                        &format!(
                            "${var} isn't set in clipt9n's environment. Set it where clipt9n is \
                             launched from, then relaunch clipt9n."
                        ),
                    );
                }
                resp
            });
        }
        KeyStorage::File => {
            f.row(
                ui,
                "Path",
                Some("Plain text at 0600. Leave blank for <config dir>/api-key-<provider>."),
                |ui| {
                    ui.add(
                        TextEdit::singleline(&mut model.cfg.provider.api_key.path)
                            .id(model.session.field_id("api_key.path"))
                            .font(egui::TextStyle::Monospace)
                            .desired_width(field_width(ui, FIELD_MAX))
                            .hint_text(format!("<config dir>/api-key-{}", model.cfg.provider.kind)),
                    )
                },
            );
        }
        KeyStorage::Keychain => {
            f.row(ui, "Account", None, |ui| {
                ui.add(
                    TextEdit::singleline(&mut model.cfg.provider.api_key.account)
                        .id(model.session.field_id("api_key.account"))
                        .desired_width(field_width(ui, FIELD_MAX)),
                )
            });
        }
    }

    if model.key_storage != KeyStorage::Env {
        draw_new_key_field(ui, f, model);
    }

    f.row_plain(
        ui,
        "",
        Some("Saving re-checks the key by rebuilding the provider — it does not call the API."),
        |ui| {
            let accent = theme::palette(ui).accent_text;
            let link = ui.add(egui::Link::new(
                text::small("Get your API key from the provider dashboard").color(accent),
            ));
            widgets::focus_ring(ui, &link);
            if link.clicked() {
                *outcome = Some(SettingsOutcome::OpenProviderKeyUrl(
                    crate::ui::setup::provider_key_url(&model.cfg.provider.kind),
                ));
            }
            link
        },
    );
}

/// The write-only "New key" row (Keychain / file storage only): we never
/// render an existing secret, only accept a replacement.
fn draw_new_key_field(ui: &mut egui::Ui, f: Form, model: &mut SettingsModel) {
    let has_stored = model.has_stored_key;
    // The widget's identity includes the credential binding: its undo
    // history (and any other per-widget state) can never carry a key
    // typed for one connection into the draft of another.
    let binding = model.draft_connection();
    let session = model.session;
    f.row(ui, "New key", None, |ui| {
        let input = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::XS;
                let h = theme::control_height(ui.ctx());
                let key_str: &mut String = &mut model.api_key;
                let input = ui.add(
                    TextEdit::singleline(key_str)
                        .id(session.field_id(("api_key.new", &binding)))
                        .password(!model.show_key)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(field_width(ui, FIELD_MAX) - h - space::XS)
                        .hint_text(if has_stored {
                            "leave blank to keep current key"
                        } else {
                            "sk-…"
                        }),
                );
                if model.focus_key_field {
                    widgets::focus_and_reveal(ui, &input);
                    model.focus_key_field = false;
                }
                let (glyph, hover) = if model.show_key {
                    (Icon::EyeOff, "Hide key (mask as password)")
                } else {
                    (Icon::Eye, "Show key (reveal as plain text)")
                };
                if widgets::icon_button(ui, glyph, hover).clicked() {
                    model.show_key = !model.show_key;
                }
                input
            })
            .inner;
        if model.key_draft_cleared && model.api_key.is_empty() {
            note(
                ui,
                Tone::Warn,
                "The connection changed, so the key you typed was cleared. Enter the key for this connection.",
            );
        } else if has_stored {
            note(
                ui,
                Tone::Neutral,
                "A key is already stored for the current settings.",
            );
        } else if model.stored_key_unchecked {
            note(
                ui,
                Tone::Warn,
                "The connection changed — enter the key for this account. Leaving it blank \
                 uses a key already in the keychain for it, if there is one.",
            );
        } else {
            note(
                ui,
                Tone::Warn,
                "No key resolves for the current settings — enter one before saving.",
            );
        }
        input
    });
}

/// Whether `var` resolves to a non-empty value in this process.
pub fn env_var_is_set(var: &str) -> bool {
    !var.is_empty() && std::env::var(var).is_ok_and(|v| !v.trim().is_empty())
}

fn draw_languages_tab(ui: &mut egui::Ui, _f: Form, model: &mut SettingsModel) {
    let p = theme::palette(ui);
    widgets::section(
        ui,
        "Language slots",
        Some("Slots 1–5 are translation targets; 6–8 are Fix grammar, Rewrite and Custom."),
    );

    let num_w = 28.0;
    let code_w = 84.0;
    let gap = space::S;
    let table_w = ui.available_width();
    let label_w = (table_w - num_w - code_w - 2.0 * gap).max(120.0);

    // Header row, then a hairline.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.set_min_height(16.0);
        for (title, w) in [("#", num_w), ("Label", label_w), ("Code", code_w)] {
            ui.allocate_ui_with_layout(vec2(w, 16.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(w);
                ui.add(
                    egui::Label::new(text::caption_strong(title).color(p.ink_3)).selectable(false),
                );
            });
        }
    });
    let line_y = ui.cursor().top() - space::XS;
    ui.painter().hline(
        ui.max_rect().left()..=ui.max_rect().left() + table_w,
        line_y,
        Stroke::new(1.0, p.border_soft),
    );

    let session = model.session;
    let slots: [&mut crate::config::LanguageSlot; 5] = [
        &mut model.cfg.languages.slot_1,
        &mut model.cfg.languages.slot_2,
        &mut model.cfg.languages.slot_3,
        &mut model.cfg.languages.slot_4,
        &mut model.cfg.languages.slot_5,
    ];
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = space::S;
        for (i, slot) in slots.into_iter().enumerate() {
            let n = i + 1;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(
                    vec2(num_w, theme::control_height(ui.ctx())),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(num_w);
                        ui.add(
                            egui::Label::new(text::mono(n.to_string()).color(p.ink_3))
                                .selectable(false),
                        );
                    },
                );
                let label = ui
                    .add(
                        TextEdit::singleline(&mut slot.label)
                            .id(session.field_id(("slot.label", n)))
                            .desired_width(label_w)
                            .hint_text("label shown in the picker"),
                    )
                    .accessible_name(format!("Slot {n} label"));
                widgets::focus_ring(ui, &label);
                let code = ui
                    .add(
                        TextEdit::singleline(&mut slot.code)
                            .id(session.field_id(("slot.code", n)))
                            .font(egui::TextStyle::Monospace)
                            .desired_width(code_w)
                            .hint_text("code"),
                    )
                    .accessible_name(format!("Slot {n} code"));
                widgets::focus_ring(ui, &code);
            });
        }
    });
    ui.add(
        egui::Label::new(
            text::small(
                "The code is the ISO language passed to the model. Two slots may share a code \
                 (e.g. a formal variant); the label is what steers the tone.",
            )
            .color(p.ink_3),
        )
        .wrap()
        .selectable(false),
    );
}

/// The four hotkey cards in display order.
const HOTKEY_NAMES: [&str; 4] = ["Prompt", "History", "Selection", "Replace"];

/// Conflict and unsupported-key messages, attributed to one card each:
/// a conflict shows on the *second* hotkey of the pair (the one that
/// collides with an earlier card), an unsupported key on its own card.
fn card_problems(cfg: &Config) -> [Vec<String>; 4] {
    let mut out: [Vec<String>; 4] = Default::default();
    let index = |name: &str| HOTKEY_NAMES.iter().position(|n| *n == name);
    for problem in unsupported_hotkey_keys(cfg) {
        if let Some(i) = problem.split(' ').next().and_then(index) {
            out[i].push(problem);
        }
    }
    for conflict in hotkey_conflicts(cfg) {
        let second = conflict
            .split(" and ")
            .nth(1)
            .and_then(|rest| rest.split(" both use").next())
            .and_then(index);
        if let Some(i) = second {
            out[i].push(format!("Conflict: {conflict}"));
        }
    }
    out
}

/// Mutable views of one hotkey's combination fields.
struct HotkeyFields<'a> {
    enabled: &'a mut bool,
    modifier: &'a mut String,
    option: &'a mut bool,
    shift: &'a mut bool,
    key: &'a mut String,
    /// Widget id of the key field (per session and hotkey).
    key_id: egui::Id,
}

fn draw_hotkeys_tab(ui: &mut egui::Ui, f: Form, model: &mut SettingsModel) {
    let problems = card_problems(&model.cfg);
    let origin = crate::ui::prompt::destination(&model.cfg).origin;
    let slot_names: Vec<String> = (1..=5).map(|i| slot_label(&model.cfg, i)).collect();
    let [p0, p1, p2, p3] = problems;
    let session = model.session;
    let h = &mut model.cfg.hotkey;

    hotkey_card(
        ui,
        "Prompt window",
        "Opens the action picker for the current clipboard.",
        HotkeyFields {
            enabled: &mut h.enabled,
            modifier: &mut h.modifier,
            option: &mut h.option,
            shift: &mut h.shift,
            key: &mut h.key,
            key_id: session.field_id(("hotkey.key", "prompt")),
        },
        &p0,
        |_| {},
    );
    let hh = &mut h.history;
    hotkey_card(
        ui,
        "History viewer",
        "Opens the encrypted translation history.",
        HotkeyFields {
            enabled: &mut hh.enabled,
            modifier: &mut hh.modifier,
            option: &mut hh.option,
            shift: &mut hh.shift,
            key: &mut hh.key,
            key_id: session.field_id(("hotkey.key", "history")),
        },
        &p1,
        |_| {},
    );
    let hs = &mut h.selection;
    hotkey_card(
        ui,
        "Translate selection",
        "Copies the current selection first, then opens the picker.",
        HotkeyFields {
            enabled: &mut hs.enabled,
            modifier: &mut hs.modifier,
            option: &mut hs.option,
            shift: &mut hs.shift,
            key: &mut hs.key,
            key_id: session.field_id(("hotkey.key", "selection")),
        },
        &p2,
        |ui| {
            f.row(ui, "Copy delay", None, |ui| {
                ui.add(
                    egui::DragValue::new(&mut hs.copy_delay_ms)
                        .range(0..=2000)
                        .suffix(" ms"),
                )
            });
        },
    );
    let hr = &mut h.replace;
    hotkey_card(
        ui,
        "Replace inline",
        &format!("Sends the selection to {origin}, then pastes the result over it."),
        HotkeyFields {
            enabled: &mut hr.enabled,
            modifier: &mut hr.modifier,
            option: &mut hr.option,
            shift: &mut hr.shift,
            key: &mut hr.key,
            key_id: session.field_id(("hotkey.key", "replace")),
        },
        &p3,
        |ui| {
            f.row(ui, "Copy delay", None, |ui| {
                ui.add(
                    egui::DragValue::new(&mut hr.copy_delay_ms)
                        .range(0..=2000)
                        .suffix(" ms"),
                )
            });
            f.row(ui, "Target slot", None, |ui| {
                let current = hr.default_slot;
                let shown = match current {
                    1..=5 => format!("{current} · {}", slot_names[current as usize - 1]),
                    other => format!("(no slot {other})"),
                };
                egui::ComboBox::from_id_salt("replace_target_slot")
                    .selected_text(shown)
                    .width(field_width(ui, 240.0))
                    .show_ui(ui, |ui| {
                        for (i, name) in slot_names.iter().enumerate() {
                            let n = i as u8 + 1;
                            ui.selectable_value(&mut hr.default_slot, n, format!("{n} · {name}"));
                        }
                    })
                    .response
            });
        },
    );

    let p = theme::palette(ui);
    ui.add(
        egui::Label::new(
            text::small(
                "The key must be a single uppercase letter, A–Z. Function and named keys are not supported.",
            )
            .color(p.ink_3),
        )
        .wrap()
        .selectable(false),
    );
}

/// One hotkey: name + current combo as key caps, a one-line description,
/// the editor row, any `extra` rows, and its problems as inline banners.
fn hotkey_card(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    hk: HotkeyFields<'_>,
    problems: &[String],
    extra: impl FnOnce(&mut egui::Ui),
) {
    let p = theme::palette(ui);
    egui::Frame::new()
        .fill(p.surface_2)
        .stroke(Stroke::new(1.0, p.border_soft))
        .corner_radius(RADIUS_CARD)
        .inner_margin(Margin {
            left: space::L as i8,
            right: space::L as i8,
            top: space::S as i8,
            bottom: space::M as i8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = space::S;
            ui.horizontal(|ui| {
                ui.set_min_height(22.0);
                ui.add(egui::Label::new(text::body_strong(title).color(p.ink)).selectable(false));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = space::XS;
                    if *hk.enabled {
                        let combo =
                            hotkey_combo_display(hk.modifier, *hk.option, *hk.shift, hk.key);
                        for token in combo.split('+').rev() {
                            widgets::kbd(ui, token);
                        }
                    } else {
                        widgets::pill(ui, Tone::Neutral, "Off");
                    }
                });
            });
            ui.add_space(-space::XS);
            ui.add(
                egui::Label::new(text::small(description).color(p.ink_3))
                    .wrap()
                    .selectable(false),
            );
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::M, space::S);
                widgets::checkbox(ui, hk.enabled, "Enabled");
                ui.add_enabled_ui(*hk.enabled, |ui| {
                    ui.spacing_mut().item_spacing.x = space::M;
                    let resp = egui::ComboBox::from_id_salt(format!("{title}_modifier"))
                        .selected_text(modifier_label(hk.modifier))
                        .width(84.0)
                        .show_ui(ui, |ui| {
                            for m in ["cmd", "ctrl", "alt", "super"] {
                                ui.selectable_value(hk.modifier, m.to_string(), modifier_label(m));
                            }
                        })
                        .response
                        .accessible_name(format!("{title} modifier key"));
                    widgets::focus_ring(ui, &resp);
                    widgets::checkbox(ui, hk.option, "Option");
                    widgets::checkbox(ui, hk.shift, "Shift");
                    let key = ui
                        .add(
                            TextEdit::singleline(hk.key)
                                .id(hk.key_id)
                                .font(egui::TextStyle::Monospace)
                                .align(egui::Align2::CENTER_CENTER)
                                .desired_width(36.0)
                                .hint_text("key"),
                        )
                        .accessible_name(format!("{title} key"));
                    widgets::focus_ring(ui, &key);
                });
            });
            extra(ui);
            for problem in problems {
                widgets::banner(ui, Tone::Warn, problem);
            }
        });
    ui.add_space(space::XS);
}

/// Display form of a `[hotkey] modifier` value.
fn modifier_label(m: &str) -> String {
    match m {
        "cmd" => "Cmd".into(),
        "ctrl" => "Ctrl".into(),
        "alt" => "Alt".into(),
        "super" => "Super".into(),
        other => other.to_owned(),
    }
}

fn draw_behavior_tab(ui: &mut egui::Ui, f: Form, model: &mut SettingsModel) {
    section(ui, true, "Prompt window", None);
    f.row(
        ui,
        "Confirm above",
        Some("Longer clipboards get a confirmation step before anything is sent to the provider."),
        |ui| {
            ui.add(
                egui::DragValue::new(&mut model.cfg.ui.confirm_size_threshold)
                    .range(0..=100_000)
                    .suffix(" chars"),
            )
        },
    );

    section(ui, false, "Glossary", None);
    f.check(
        ui,
        "",
        &mut model.cfg.glossary.enabled,
        "Apply glossary terms",
        None,
    );
    f.row(ui, "File", Some("Relative to the config folder."), |ui| {
        ui.add(
            TextEdit::singleline(&mut model.cfg.glossary.file)
                .id(model.session.field_id("glossary.file"))
                .font(egui::TextStyle::Monospace)
                .desired_width(field_width(ui, FIELD_MAX))
                .hint_text("glossary.toml"),
        )
    });
    f.row_plain(ui, "Matching", None, |ui| {
        let mut matching = match model.cfg.glossary.matching.as_str() {
            "word_boundary" | "substring" => model.cfg.glossary.matching.clone(),
            _ => "auto".to_string(),
        };
        let resp = widgets::segmented(
            ui,
            &mut matching,
            &[
                ("auto".to_string(), "Auto"),
                ("word_boundary".to_string(), "Whole words"),
                ("substring".to_string(), "Substring"),
            ],
        );
        if resp.changed() {
            model.cfg.glossary.matching = matching;
        }
        resp
    });
    f.check(
        ui,
        "",
        &mut model.cfg.glossary.case_sensitive,
        "Case-sensitive matching",
        None,
    );

    section(ui, false, "History", None);
    f.check(
        ui,
        "",
        &mut model.cfg.history.enabled,
        "Keep encrypted history",
        None,
    );
    f.row(ui, "Keep", None, |ui| {
        ui.add(
            egui::DragValue::new(&mut model.cfg.history.max_entries)
                .range(1..=10_000)
                .suffix(" entries"),
        )
    });
    f.check(
        ui,
        "",
        &mut model.cfg.history.store_text,
        "Store the source and result text",
        Some("Off keeps metadata only — timestamps, languages, and action, with no text."),
    );
    f.check(
        ui,
        "",
        &mut model.cfg.history.confirm_clear,
        "Confirm before clearing all history",
        None,
    );

    section(
        ui,
        false,
        "Prompt templates",
        Some(
            "Template overrides are files under the config folder. Edit them from the tray \
             (\"Edit prompt templates…\"), or reach the folder with \"Open config.toml\".",
        ),
    );
}

fn draw_appearance_tab(ui: &mut egui::Ui, f: Form, model: &mut SettingsModel) {
    f.row_plain(
        ui,
        "Theme",
        Some("System follows your OS light / dark setting."),
        |ui| {
            let mut pref = theme::ThemePref::from_config(&model.cfg.ui.theme);
            let resp = widgets::segmented(
                ui,
                &mut pref,
                &[
                    (theme::ThemePref::System, "System"),
                    (theme::ThemePref::Dark, "Dark"),
                    (theme::ThemePref::Light, "Light"),
                ],
            );
            if resp.changed() {
                model.cfg.ui.theme = pref.as_config_str().to_string();
            }
            resp
        },
    );
    f.row_plain(
        ui,
        "Density",
        Some("Compact tightens rows in the picker."),
        |ui| {
            let mut density = if model.cfg.ui.density == "compact" {
                "compact".to_string()
            } else {
                "normal".to_string()
            };
            let resp = widgets::segmented(
                ui,
                &mut density,
                &[
                    ("normal".to_string(), "Normal"),
                    ("compact".to_string(), "Compact"),
                ],
            );
            if resp.changed() {
                model.cfg.ui.density = density;
            }
            resp
        },
    );
    f.check(
        ui,
        "Picker",
        &mut model.cfg.ui.show_preview,
        "Show source preview",
        Some("The clipboard text above the actions."),
    );
}

/// Human-readable name of a language slot, for the replace-hotkey's
/// target-slot spinner. Out-of-range indices can't come from the
/// spinner (it clamps 1..=5) but the config file can hold anything.
fn slot_label(cfg: &Config, slot: u8) -> String {
    match slot {
        1 => cfg.languages.slot_1.label.clone(),
        2 => cfg.languages.slot_2.label.clone(),
        3 => cfg.languages.slot_3.label.clone(),
        4 => cfg.languages.slot_4.label.clone(),
        5 => cfg.languages.slot_5.label.clone(),
        other => format!("(no slot {other})"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model_with(cfg: Config) -> SettingsModel {
        SettingsModel {
            original: cfg.clone(),
            cfg,
            ..Default::default()
        }
    }

    #[test]
    fn key_storage_round_trips_through_source_strings() {
        for storage in [KeyStorage::Keychain, KeyStorage::Env, KeyStorage::File] {
            assert_eq!(KeyStorage::from_source(storage.as_source()), storage);
        }
    }

    #[test]
    fn key_storage_maps_prompt_source_to_env() {
        assert_eq!(KeyStorage::from_source("prompt"), KeyStorage::Env);
    }

    #[test]
    fn restart_required_is_empty_for_untouched_config() {
        let model = model_with(Config::default());
        assert!(restart_required(&model).is_empty());
    }

    #[test]
    fn restart_required_flags_hotkey_edits() {
        let mut model = model_with(Config::default());
        model.cfg.hotkey.key = "J".into();
        assert_eq!(restart_required(&model), vec!["hotkey changes"]);
    }

    #[test]
    fn restart_required_flags_history_toggle_but_not_its_tuning() {
        let mut model = model_with(Config::default());
        model.cfg.history.max_entries = 500;
        assert!(
            restart_required(&model).is_empty(),
            "max_entries is read per-use, so it applies live"
        );
        model.cfg.history.enabled = false;
        assert!(
            restart_required(&model).is_empty(),
            "turning history off applies at once"
        );
        model.running = Some(RunningState {
            history_store_open: false,
            ..Default::default()
        });
        model.cfg.history.enabled = true;
        assert_eq!(restart_required(&model), vec!["enabling history"]);
    }

    #[test]
    fn default_hotkeys_do_not_conflict() {
        assert!(hotkey_conflicts(&Config::default()).is_empty());
    }

    #[test]
    fn identical_enabled_hotkeys_conflict() {
        let mut cfg = Config::default();
        cfg.hotkey.history.modifier = cfg.hotkey.modifier.clone();
        cfg.hotkey.history.option = cfg.hotkey.option;
        cfg.hotkey.history.shift = cfg.hotkey.shift;
        cfg.hotkey.history.key = cfg.hotkey.key.clone();
        let conflicts = hotkey_conflicts(&cfg);
        assert_eq!(conflicts.len(), 1, "conflicts: {conflicts:?}");
        assert!(conflicts[0].contains("Prompt and History"));
    }

    /// Round-9 finding: labels that differ but register as the same native
    /// keys (Cmd ≡ Super on macOS, Cmd ≡ Ctrl elsewhere) are a conflict.
    #[test]
    fn hotkeys_that_register_as_the_same_native_keys_conflict() {
        use crate::config::{hotkey_conflicts_with, Modifier, NativeModifier};
        let mac = |m: Modifier| match m {
            Modifier::Cmd | Modifier::Super => NativeModifier::Meta,
            Modifier::Ctrl => NativeModifier::Ctrl,
            Modifier::Alt => NativeModifier::Alt,
        };
        let other = |m: Modifier| match m {
            Modifier::Cmd | Modifier::Ctrl => NativeModifier::Ctrl,
            Modifier::Super => NativeModifier::Meta,
            Modifier::Alt => NativeModifier::Alt,
        };
        let pair = |a: &str, b: &str| {
            let mut cfg = Config::default();
            cfg.hotkey.modifier = a.into();
            cfg.hotkey.option = true;
            cfg.hotkey.shift = false;
            cfg.hotkey.key = "T".into();
            cfg.hotkey.history.enabled = true;
            cfg.hotkey.history.modifier = b.into();
            cfg.hotkey.history.option = true;
            cfg.hotkey.history.shift = false;
            cfg.hotkey.history.key = "T".into();
            cfg
        };
        let cmd_super = pair("cmd", "super");
        let found = hotkey_conflicts_with(&cmd_super, mac);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].starts_with("Prompt and History both use Cmd+Option+T"));
        assert!(hotkey_conflicts_with(&cmd_super, other).is_empty());

        let cmd_ctrl = pair("cmd", "ctrl");
        assert!(hotkey_conflicts_with(&cmd_ctrl, mac).is_empty());
        assert_eq!(hotkey_conflicts_with(&cmd_ctrl, other).len(), 1);

        // Alt + Option is just Alt.
        let mut alt = pair("alt", "alt");
        alt.hotkey.history.option = false;
        assert_eq!(hotkey_conflicts_with(&alt, mac).len(), 1);

        // The host's own mapping is what commit validation and the form
        // enforce.
        let host = if cfg!(target_os = "macos") {
            cmd_super
        } else {
            cmd_ctrl
        };
        assert_eq!(hotkey_conflicts(&host).len(), 1);
        assert!(host.validate_for_commit().is_err());
    }

    #[test]
    fn disabled_hotkeys_never_conflict() {
        let mut cfg = Config::default();
        cfg.hotkey.history.modifier = cfg.hotkey.modifier.clone();
        cfg.hotkey.history.option = cfg.hotkey.option;
        cfg.hotkey.history.key = cfg.hotkey.key.clone();
        cfg.hotkey.history.enabled = false;
        assert!(hotkey_conflicts(&cfg).is_empty());
    }

    #[test]
    fn unsupported_file_storage_blocks_save_until_user_selects_a_supported_store() {
        let mut model = model_with(Config::default());
        model.key_storage = KeyStorage::File;
        assert!(!save_enabled_with_file_storage(&model, false));

        model.key_storage = KeyStorage::Env;
        assert!(save_enabled_with_file_storage(&model, false));
    }

    #[test]
    fn supported_file_storage_can_be_saved() {
        let mut model = model_with(Config::default());
        model.key_storage = KeyStorage::File;
        assert!(save_enabled_with_file_storage(&model, true));
    }

    #[test]
    fn provider_origin_change_requires_dedicated_confirmation() {
        let mut model = model_with(Config::default());
        model.cfg.provider.base_url = "https://proxy.example.com/v1".into();

        assert!(provider_origin_changed(&model));
        assert!(!save_enabled(&model));

        model.provider_origin_change_confirmed = true;
        assert!(save_enabled(&model));
    }

    #[test]
    fn provider_path_change_on_same_origin_needs_no_confirmation() {
        let mut model = model_with(Config::default());
        model.cfg.provider.base_url = "https://api.anthropic.com/alternate".into();

        assert!(!provider_origin_changed(&model));
        assert!(save_enabled(&model));
    }

    #[test]
    fn save_is_blocked_while_hotkeys_conflict() {
        let mut model = model_with(Config::default());
        assert!(save_enabled(&model));
        model.cfg.hotkey.history.modifier = model.cfg.hotkey.modifier.clone();
        model.cfg.hotkey.history.option = model.cfg.hotkey.option;
        model.cfg.hotkey.history.shift = model.cfg.hotkey.shift;
        model.cfg.hotkey.history.key = model.cfg.hotkey.key.clone();
        assert!(!save_enabled(&model));
    }

    #[test]
    fn default_hotkey_keys_are_all_registerable() {
        assert!(unsupported_hotkey_keys(&Config::default()).is_empty());
    }

    #[test]
    fn unregisterable_key_names_are_reported_and_block_save() {
        let mut model = model_with(Config::default());
        // The two names the old hint text advertised. Saving either
        // meant the next launch came up with no window and no tray.
        model.cfg.hotkey.key = "F5".into();
        model.cfg.hotkey.history.key = "Space".into();
        let problems = unsupported_hotkey_keys(&model.cfg);
        assert_eq!(problems.len(), 2, "problems: {problems:?}");
        assert!(problems[0].contains("Prompt key \"F5\""));
        assert!(problems[1].contains("History key \"Space\""));
        assert!(!save_enabled(&model));
    }

    #[test]
    fn lowercase_key_is_rejected() {
        let mut model = model_with(Config::default());
        model.cfg.hotkey.key = "t".into();
        assert!(!save_enabled(&model));
    }

    #[test]
    fn slot_label_resolves_configured_slots() {
        let cfg = Config::default();
        assert_eq!(slot_label(&cfg, 1), "English");
        assert_eq!(slot_label(&cfg, 5), "Türkçe (resmî)");
        assert_eq!(slot_label(&cfg, 9), "(no slot 9)");
    }

    #[test]
    fn tabs_cover_every_variant_once() {
        let tabs = SettingsTab::all();
        let mut labels: Vec<&str> = tabs.iter().map(|t| t.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), tabs.len());
    }
}
