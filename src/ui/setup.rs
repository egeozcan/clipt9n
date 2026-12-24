//! Setup wizard view (plan §4.7). Pure view + small pure helpers; the
//! one test request, persistence and dismissal live in
//! `src/app/setup.rs`. The view emits intents (`SetupOutcome`) and the
//! App flips `check` / `phase` / `err_msg` in response to the result.
//!
//! Layout: one scrolling page — **1 · Provider**, **2 · Credentials**
//! (storage first, then key; Advanced holds Model and Base URL), **3 ·
//! Test** — with the footer pinned outside the scroll body (B2).

use egui::{vec2, Stroke, TextEdit, Vec2};
use zeroize::Zeroizing;

use crate::config::ApiKeyConfig;
use crate::ui::theme::{self, space, text, Palette, RADIUS_CARD};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// The connection the app runs with when the wizard is re-run. Offered as
/// the **Keep current key** storage for the same provider, and the source
/// of the Advanced prefill (B11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentConnection {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    /// Exactly what `[provider.api_key]` says; Keep preserves it verbatim.
    pub api_key: ApiKeyConfig,
    /// The configured credential did not resolve when the wizard opened
    /// (no Keychain item, unset env var, missing key file): Keep can't
    /// verify or finish, and the card says so instead of "already stored".
    pub key_missing: bool,
}

impl CurrentConnection {
    pub fn from_config(cfg: &crate::config::Config) -> Self {
        Self {
            provider: cfg.provider.kind.clone(),
            model: cfg.provider.model.clone(),
            base_url: cfg.provider.base_url.clone(),
            api_key: cfg.provider.api_key.clone(),
            key_missing: false,
        }
    }

    /// Resolve the configured credential through the secrets seam and
    /// record whether it is missing. (Test binaries get the in-memory
    /// keychain, never the user's real one.)
    pub fn probe_key(mut self) -> Self {
        self.key_missing = crate::secrets::resolve(&self.api_key)
            .get_api_key()
            .is_err();
        self
    }

    /// Where the current key lives, for the Keep card.
    pub fn storage_label(&self) -> String {
        match self.api_key.source.as_str() {
            "keychain" => "Keychain".into(),
            "file" => "key file".into(),
            _ => format!("${}", self.api_key.env_var),
        }
    }
}

/// What the wizard paints per frame.
#[derive(Debug, Clone, Default)]
pub struct SetupWizardModel {
    /// This opening of the wizard: text field ids are keyed by it and
    /// the field (`EditorSession::field_id`).
    pub session: widgets::EditorSession,
    /// One of "anthropic" | "openai" | "gemini" | "ollama" | "deepseek".
    pub provider: String,
    /// API key in flight (Keychain storage only). Wrapped in `Zeroizing`
    /// from the moment the user types it.
    pub key: Zeroizing<String>,
    /// Toggle between password and visible-text rendering.
    pub show_key: bool,
    /// Where the key lives. Chosen *before* the key (B11).
    pub storage: Storage,
    /// "Send a test request" (default on). Off turns the Primary into
    /// `Finish without testing`.
    pub test_translation: bool,
    /// Entry → Verifying → Done | Error → (Save) → Idle.
    pub phase: WizardPhase,
    /// Status of the one test request.
    pub check: CheckStatus,
    /// User-facing error for the error box. Empty unless `phase == Error`.
    pub err_msg: String,
    /// Plain next step for `err_msg` (`setup_error_hint`).
    pub err_hint: Option<String>,
    /// Cached at construction; the Keychain card is hidden when false.
    pub keychain_available: bool,
    /// Advanced section: Model. Empty means the provider default.
    pub model_name: String,
    /// Advanced section: Base URL. Empty means the provider default.
    pub base_url: String,
    /// Whether Advanced is expanded (a 404 opens it).
    pub advanced_open: bool,
    /// The running connection when re-running setup.
    pub current: Option<CurrentConnection>,
    /// The exact origin the user consented to send the key to. Consent is
    /// valid only while it equals the current origin.
    pub origin_consent: Option<String>,
    /// Full origin (`ProviderEndpoint::origin_full`) clipt9n sends to right
    /// now, on a re-run. A Save that would make any other origin live
    /// needs the explicit consent, even a provider's default one (the
    /// Settings invariant). `None` on first launch.
    pub running_origin: Option<String>,
    /// Set on a re-run when config.toml no longer matches the running
    /// connection: the wizard starts from the file and says so up front,
    /// since Save makes the file's connection the live one.
    pub disk_differs: Option<String>,
    /// Scroll the status row into view on the next frame (Verify).
    pub scroll_to_status: bool,
    /// Identifies the currently active verification run. Results from
    /// older runs (including a cancelled/reopened wizard) are ignored.
    pub verification_id: VerificationId,
    /// Key captured for the active verification run.
    #[doc(hidden)]
    pub verification_key: Zeroizing<String>,
    /// Immutable form inputs captured when Verify starts. A Done phase is
    /// saveable only while the current form still matches this snapshot.
    #[doc(hidden)]
    pub verification_scope: Option<SetupVerificationScope>,
    /// The candidate config (TOML) the last Verify ran against; Save
    /// installs only that exact configuration.
    #[doc(hidden)]
    pub verified_config: Option<String>,
    /// config.toml as it was when the wizard opened: Save overlays the
    /// wizard's choices on exactly this and refuses to replace anything
    /// else (`app::atomic`). `None` only for a model nobody seeded.
    pub file_seed: Option<Box<SetupFileSeed>>,
    /// Set when Save found config.toml changed since the wizard opened.
    pub conflict: Option<Box<crate::ui::conflict::FileConflict>>,
}

/// The config the wizard was seeded from, and the identity of its bytes.
#[derive(Debug, Clone)]
pub struct SetupFileSeed {
    pub cfg: crate::config::Config,
    pub baseline: crate::app::atomic::FileBaseline,
}

impl SetupWizardModel {
    /// A confirmation is up; it owns the keyboard (no window shortcuts).
    pub fn has_modal(&self) -> bool {
        self.conflict.as_ref().is_some_and(|c| c.confirm_reload)
    }

    /// A wizard for `provider`. With `current` (re-run) and the same
    /// provider, Advanced is prefilled from the running config and **Keep
    /// current key** is pre-selected.
    pub fn new(
        provider: &str,
        keychain_available: bool,
        current: Option<CurrentConnection>,
    ) -> Self {
        let mut model = Self {
            keychain_available,
            test_translation: true,
            current,
            storage: if keychain_available {
                Storage::Keychain
            } else {
                Storage::Env
            },
            ..Default::default()
        };
        model.select_provider(provider);
        model
    }

    /// Switch provider: Advanced fields follow (current config for the
    /// same provider, defaults otherwise), the Ollama placeholder key is
    /// filled or dropped, and Keep is (de)selected.
    pub fn select_provider(&mut self, provider: &str) {
        // Reselecting the selected provider changes nothing: the typed key,
        // storage and Advanced edits stay as they are.
        if self.provider == provider {
            return;
        }
        let was_ollama = self.provider == "ollama";
        if self.provider != provider {
            // A typed key belongs to the provider it was typed for: never
            // carry it (masked, unnoticed) to another provider's keychain
            // entry or test request. Verification is for the old one too.
            self.key = Zeroizing::new(String::new());
            self.show_key = false;
            self.verification_scope = None;
            self.verification_key = Zeroizing::new(String::new());
            self.origin_consent = None;
            self.check = CheckStatus::Idle;
            if matches!(self.phase, WizardPhase::Done | WizardPhase::Verifying) {
                self.phase = WizardPhase::Entry;
            }
        }
        self.provider = provider.to_string();
        match self.current_for(provider).cloned() {
            Some(cur) => {
                self.model_name = cur.model.clone();
                self.base_url = cur.base_url.clone();
                self.storage = Storage::Keep;
            }
            None => {
                self.model_name = default_model(provider).to_string();
                self.base_url = default_base_url(provider).to_string();
                if self.storage == Storage::Keep {
                    self.storage = if self.keychain_available {
                        Storage::Keychain
                    } else {
                        Storage::Env
                    };
                }
            }
        }
        if provider == "ollama" && self.key.is_empty() {
            self.key = Zeroizing::new(OLLAMA_PLACEHOLDER_KEY.into());
        } else if was_ollama && provider != "ollama" && *self.key == OLLAMA_PLACEHOLDER_KEY {
            self.clear_key();
        }
        if matches!(self.phase, WizardPhase::Error) {
            self.phase = WizardPhase::Entry;
            self.err_msg.clear();
            self.err_hint = None;
        }
    }

    /// Change storage. Env is read-only, so a typed key is dropped (B11).
    /// Any change re-masks the key field: a reveal chosen for one
    /// storage's key never carries over to the next key pasted.
    pub fn select_storage(&mut self, storage: Storage) {
        if storage != self.storage {
            self.show_key = false;
        }
        if storage == Storage::Env && self.storage != Storage::Env {
            self.clear_key();
        }
        if storage == Storage::Keychain && self.provider == "ollama" && self.key.is_empty() {
            self.key = Zeroizing::new(OLLAMA_PLACEHOLDER_KEY.into());
        }
        self.storage = storage;
    }

    /// Drop the draft key and re-mask its field (a cleared field never
    /// stays revealed for whatever is pasted next).
    pub fn clear_key(&mut self) {
        self.key.clear();
        self.show_key = false;
    }

    /// The running connection, if it is for `provider`.
    pub fn current_for(&self, provider: &str) -> Option<&CurrentConnection> {
        self.current.as_ref().filter(|c| c.provider == provider)
    }

    pub fn effective_model(&self) -> String {
        match self.model_name.trim() {
            "" => default_model(&self.provider).to_string(),
            m => m.to_string(),
        }
    }

    pub fn effective_base_url(&self) -> String {
        match self.base_url.trim() {
            "" => default_base_url(&self.provider).to_string(),
            u => u.to_string(),
        }
    }

    /// `[provider.api_key]` from the config.toml the wizard was seeded
    /// from, while the selected provider is still that file's provider —
    /// its credential configuration (variable, account, service, path) is
    /// kept; a different provider starts from the profile's defaults.
    pub fn seeded_api_key(&self) -> Option<&ApiKeyConfig> {
        self.file_seed
            .as_ref()
            .filter(|seed| seed.cfg.provider.kind.trim() == self.provider)
            .map(|seed| &seed.cfg.provider.api_key)
    }

    /// Env var the Env storage reads: the configured one for the seeded
    /// provider, else the profile's.
    pub fn env_var(&self) -> String {
        self.seeded_api_key()
            .map(|key| key.env_var.trim())
            .filter(|var| !var.is_empty())
            .unwrap_or(provider_meta(&self.provider).2)
            .to_string()
    }
}

/// Stored like any key; local Ollama ignores it. A true keyless mode
/// needs a config migration (plan §6).
pub const OLLAMA_PLACEHOLDER_KEY: &str = "ollama";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupVerificationScope {
    provider: String,
    key: Zeroizing<String>,
    storage: Storage,
    test_translation: bool,
    model: String,
    base_url: String,
}

impl SetupVerificationScope {
    pub fn capture(model: &SetupWizardModel) -> Self {
        Self {
            provider: model.provider.clone(),
            key: model.key.clone(),
            storage: model.storage,
            test_translation: model.test_translation,
            model: model.effective_model(),
            base_url: model.effective_base_url(),
        }
    }

    pub fn matches(&self, model: &SetupWizardModel) -> bool {
        self == &Self::capture(model)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Storage {
    #[default]
    Keychain,
    Env,
    /// Same-provider re-run: keep storage, account, env var (and key-file
    /// path) exactly as configured.
    Keep,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WizardPhase {
    #[default]
    Entry,
    Verifying,
    Done,
    Error,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CheckStatus {
    #[default]
    Idle,
    Running,
    Ok,
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupOutcome {
    /// Cancel — abandon the wizard.
    Cancel,
    /// Verify — send the one test request.
    Verify,
    /// Save & finish (after a passed test) or Finish without testing.
    SaveAndStart,
    /// Error-recovery "Open config" button.
    OpenConfig,
    /// "Get your API key" link — open the provider's dashboard.
    OpenProviderKeyUrl(&'static str),
    /// An action from the file-conflict banner.
    Conflict(crate::ui::conflict::ConflictAction),
}

/// A failed test request, already explained for the error box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupFailure {
    pub message: String,
    pub hint: Option<String>,
    /// Model / base URL are the likely culprit: expand Advanced.
    pub open_advanced: bool,
}

/// Result of one verification run.
pub type SetupCheckResult = (VerificationId, Result<(), SetupFailure>);

/// Monotonic identifier scoped to one setup verification run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerificationId(pub u64);

/// Plain next step for a failed test request (plan §4.7). Returns the
/// hint and whether Advanced (model / base URL) should open.
pub fn setup_error_hint(
    provider: &str,
    model: &str,
    error: &crate::error::TranslateError,
) -> (Option<String>, bool) {
    use crate::error::TranslateError as E;
    let label = provider_meta(provider).1;
    if crate::llm::is_wrong_shape(error) {
        return (
            Some(format!(
                "The endpoint answered, but not like {label} — check the base URL."
            )),
            true,
        );
    }
    match error {
        E::Network(message) if provider == "ollama" => {
            let refused = message.to_ascii_lowercase().contains("refused")
                || message.to_ascii_lowercase().contains("connect");
            (
                refused.then(|| "Is Ollama running? Start it with `ollama serve`.".to_string()),
                false,
            )
        }
        E::Provider { status: 404, .. } => {
            if provider == "ollama" {
                (
                    Some(format!("Pull the model: `ollama pull {model}`.")),
                    true,
                )
            } else {
                (Some("Check the model name and base URL.".into()), true)
            }
        }
        E::Provider { message, .. }
            if provider == "ollama" && message.to_ascii_lowercase().contains("not found") =>
        {
            (
                Some(format!("Pull the model: `ollama pull {model}`.")),
                true,
            )
        }
        E::Provider {
            status: 401 | 403, ..
        } => (
            Some(format!(
                "{label} rejected the API key. Check it and try again."
            )),
            false,
        ),
        E::Provider { status: 429, .. } | E::RateLimited => (
            Some("Rate limited or out of credits — check your plan, then try again.".into()),
            false,
        ),
        _ => (None, false),
    }
}

/// Provider-dashboard URL for the "Get your API key" link. Falls back
/// to Anthropic for unknown ids.
pub fn provider_key_url(provider_kind: &str) -> &'static str {
    match provider_kind {
        "anthropic" => "https://console.anthropic.com/settings/keys",
        "openai" => "https://platform.openai.com/api-keys",
        "gemini" => "https://aistudio.google.com/app/apikey",
        "ollama" => "https://ollama.com/download",
        "deepseek" => "https://platform.deepseek.com/api_keys",
        _ => "https://console.anthropic.com/settings/keys",
    }
}

/// Default setup-wizard viewport size (the editor's initial size; see
/// `app/window.rs`).
pub const SETUP_WIZARD_INNER_SIZE: Vec2 = Vec2::new(600.0, 680.0);

/// All five providers: `(id, label, env var)`.
pub fn providers() -> Vec<(&'static str, &'static str, &'static str)> {
    const LABELS: [&str; 5] = [
        "Anthropic (Claude)",
        "OpenAI",
        "Google Gemini",
        "Ollama (local)",
        "DeepSeek",
    ];
    crate::llm::profiles::PROVIDER_PROFILES
        .iter()
        .zip(LABELS)
        .map(|(profile, label)| (profile.id, label, profile.env_var))
        .collect()
}

/// One-line descriptor under each provider card.
pub fn provider_descriptor(id: &str) -> &'static str {
    match id {
        "anthropic" => "Recommended",
        "openai" => "GPT models",
        "gemini" => "Gemini models",
        "ollama" => "Runs locally",
        "deepseek" => "DeepSeek models",
        _ => "",
    }
}

/// Look up the provider tuple by id; Anthropic for unknown ids.
pub fn provider_meta(id: &str) -> (&'static str, &'static str, &'static str) {
    providers()
        .into_iter()
        .find(|(p, _, _)| *p == id)
        .unwrap_or(providers()[0])
}

/// Default base URL for each provider.
pub fn default_base_url(provider_kind: &str) -> &'static str {
    crate::llm::profiles::provider_profile(provider_kind)
        .or_else(|_| crate::llm::profiles::provider_profile("anthropic"))
        .expect("anthropic provider profile")
        .default_base_url
}

/// Default model for each provider.
pub fn default_model(provider_kind: &str) -> &'static str {
    crate::llm::profiles::provider_profile(provider_kind)
        .or_else(|_| crate::llm::profiles::provider_profile("anthropic"))
        .expect("anthropic provider profile")
        .default_model
}

/// The origin the key would be sent to, or `Err` for an invalid URL.
pub fn target_origin(model: &SetupWizardModel) -> Result<String, String> {
    let profile =
        crate::llm::profiles::provider_profile(&model.provider).map_err(|e| e.to_string())?;
    crate::config::ProviderEndpoint::parse(&model.effective_base_url(), profile.allow_loopback_http)
        .map(|e| e.origin_label(&model.provider))
        .map_err(|e| e.to_string())
}

/// The origin that needs explicit consent, if any: the Base URL's origin
/// differs from the provider default and isn't loopback for Ollama, or
/// (re-run) it isn't the origin clipt9n sends to right now.
pub fn origin_needing_consent(model: &SetupWizardModel) -> Option<String> {
    let profile = crate::llm::profiles::provider_profile(&model.provider).ok()?;
    let endpoint = crate::config::ProviderEndpoint::parse(
        &model.effective_base_url(),
        profile.allow_loopback_http,
    )
    .ok()?;
    let default = crate::config::ProviderEndpoint::parse(profile.default_base_url, true).ok()?;
    let trusted =
        endpoint.same_origin(&default) || (model.provider == "ollama" && endpoint.is_loopback());
    let leaves_running = model
        .running_origin
        .as_deref()
        .is_some_and(|running| running != endpoint.origin_full());
    (!trusted || leaves_running).then(|| endpoint.origin_label(&model.provider))
}

/// Whether consent is in place for the current origin (or not needed).
pub fn origin_consent_ok(model: &SetupWizardModel) -> bool {
    match origin_needing_consent(model) {
        None => true,
        Some(origin) => model.origin_consent.as_deref() == Some(origin.as_str()),
    }
}

/// Whether a key is available for the chosen storage (without I/O beyond
/// reading the process environment).
pub fn key_ready(model: &SetupWizardModel) -> bool {
    match model.storage {
        Storage::Keychain => !model.key.is_empty(),
        Storage::Env => crate::ui::settings::env_var_is_set(&model.env_var()),
        Storage::Keep => model
            .current_for(&model.provider)
            .is_some_and(|cur| !cur.key_missing),
    }
}

/// Inputs are complete enough to test or finish.
fn inputs_ready(model: &SetupWizardModel) -> bool {
    key_ready(model) && origin_consent_ok(model) && target_origin(model).is_ok()
}

/// Whether Save & finish is enabled: a passed test whose inputs still
/// match the snapshot it ran against.
pub fn save_enabled(model: &SetupWizardModel) -> bool {
    matches!(model.phase, WizardPhase::Done)
        && model
            .verification_scope
            .as_ref()
            .is_some_and(|scope| scope.matches(model))
        && origin_consent_ok(model)
}

/// Whether `Finish without testing` is enabled (test declined).
pub fn finish_untested_enabled(model: &SetupWizardModel) -> bool {
    !model.test_translation && inputs_ready(model) && !matches!(model.phase, WizardPhase::Verifying)
}

/// Whether Verify is enabled.
pub fn verify_enabled(model: &SetupWizardModel) -> bool {
    model.test_translation && inputs_ready(model) && !matches!(model.phase, WizardPhase::Verifying)
}

/// Paint the wizard. Returns at most one outcome per frame.
///
/// An editor window (native title bar on macOS/Windows): a content
/// header, one scrolling body with three numbered sections, and a pinned
/// footer with **Cancel** and one Primary (`Verify` → `Verifying…` →
/// `Save & finish`, or `Finish without testing`). Focus order: provider
/// → credentials → advanced → test → footer.
pub fn draw(ui: &mut egui::Ui, model: &mut SetupWizardModel) -> Option<SetupOutcome> {
    let mut outcome: Option<SetupOutcome> = None;
    widgets::transient_window(ui, |ui| {
        // Footer pinned outside the scroll body (B2): reserve it first,
        // paint the body above, register the footer last (Tab order).
        let full = ui.available_rect_before_wrap();
        let fh = widgets::footer_height(ui.ctx());
        let split = (full.bottom() - fh).max(full.top());
        // The test disclosure and its opt-out are pinned right above the
        // footer, next to the button that sends the request — never
        // scrolled out of sight at a short height or a large zoom. Its
        // height is measured on the previous pass (re-laid out on change).
        let test_id = ui.scope_id().with("clipt9n.setup.test_strip");
        let test_h = ui
            .data(|d| d.get_temp::<f32>(test_id))
            .unwrap_or(TEST_STRIP_GUESS)
            .min((split - full.top()).max(0.0));
        let test_top = split - test_h;
        let body_rect = egui::Rect::from_min_max(full.min, egui::pos2(full.right(), test_top));
        let test_rect = egui::Rect::from_min_max(
            egui::pos2(full.left(), test_top),
            egui::pos2(full.right(), split),
        );
        let footer_rect = egui::Rect::from_min_max(egui::pos2(full.left(), split), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(body_rect), |ui| {
            ui.shrink_clip_rect(body_rect);
            egui::ScrollArea::vertical()
                .id_salt("clipt9n.setup.body")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    egui::Frame::new()
                        .inner_margin(egui::Margin {
                            left: space::XL as i8,
                            right: space::XL as i8,
                            top: 20,
                            bottom: space::XL as i8,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                            draw_body(ui, model, &mut outcome);
                        });
                    widgets::reveal_keyboard_focus(ui);
                });
        });
        let used = draw_test_strip(ui, test_rect, model);
        if (used - test_h).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(test_id, used));
            ui.ctx().request_discard("setup test strip height changed");
        }
        widgets::footer(ui, footer_rect, &[], |ui| {
            draw_footer_actions(ui, model, &mut outcome)
        });
        ui.advance_cursor_after_rect(full);
    });
    outcome
}

/// Numbered section title: a small badge with the step number, then the
/// title (the number is decoration; the title is the name).
fn step(ui: &mut egui::Ui, n: u8, title: &str) {
    let p = theme::palette(ui);
    ui.add_space(space::M);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 10.0, p.surface_3);
        let g = ui.painter().layout_no_wrap(
            n.to_string(),
            theme::strong_font(ui.ctx(), theme::size::CAPTION),
            p.ink_2,
        );
        ui.painter()
            .galley((rect.center() - g.size() / 2.0).round(), g, p.ink_2);
        ui.add(egui::Label::new(text::title(title).color(p.ink)).selectable(false));
    });
    ui.add_space(space::XS);
}

/// A selectable radio card: radio mark, name, one-line detail, optional
/// trailing icon. One AccessKit `RadioButton` named `label` (the visible
/// texts are child labels), focus ring when focused.
fn card(
    ui: &mut egui::Ui,
    width: f32,
    active: bool,
    label: &str,
    detail: &str,
    detail_mono: bool,
    icon: Option<Icon>,
) -> egui::Response {
    const H: f32 = 56.0;
    let p = theme::palette(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(width, H), egui::Sense::click());
    let name = label.to_string();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, active, &name));
    let state = widgets::visual_state(ui, &resp);
    let hovered = matches!(
        state,
        widgets::VisualState::Hover | widgets::VisualState::Pressed
    );
    let fill = if active {
        Palette::over(p.accent_soft, p.surface)
    } else if hovered {
        p.surface_3
    } else {
        p.surface_2
    };
    let border = if active {
        Stroke::new(1.5, p.accent_text)
    } else if hovered {
        Stroke::new(1.0, p.control_border)
    } else {
        Stroke::new(1.0, p.border_soft)
    };
    ui.painter()
        .rect(rect, RADIUS_CARD, fill, border, egui::StrokeKind::Inside);
    // Radio mark.
    let c = egui::pos2(rect.left() + space::M + 8.0, rect.center().y);
    if active {
        ui.painter()
            .circle_stroke(c, 7.5, Stroke::new(1.5, p.accent_text));
        ui.painter().circle_filled(c, 4.0, p.accent_text);
    } else {
        ui.painter()
            .circle_stroke(c, 7.5, Stroke::new(1.0, p.control_border));
    }
    let icon_w = if icon.is_some() { 16.0 + space::S } else { 0.0 };
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(c.x + 8.0 + space::M, rect.top()),
        egui::pos2(rect.right() - space::M - icon_w, rect.bottom()),
    );
    if let Some(icon) = icon {
        widgets::paint_icon(
            ui.painter(),
            icon,
            egui::Rect::from_center_size(
                egui::pos2(rect.right() - space::M - 8.0, rect.center().y),
                Vec2::splat(16.0),
            ),
            p.ink_3,
        );
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(text_rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.spacing_mut().item_spacing.y = 2.0;
    child.add_space((H - 36.0) / 2.0);
    child.add(
        egui::Label::new(text::body_strong(label).color(p.ink))
            .truncate()
            .selectable(false),
    );
    let d = if detail_mono {
        text::mono(detail).color(p.ink_3)
    } else {
        text::small(detail).color(p.ink_3)
    };
    child.add(egui::Label::new(d).truncate().selectable(false));
    if resp.has_focus() {
        widgets::paint_focus_ring(ui.painter(), p, rect, RADIUS_CARD);
    }
    resp
}

/// A ghost button whose text lines up with the content edge (ghost
/// buttons carry 8px of padding).
fn ghost_flush(ui: &mut egui::Ui, label: &str, icon: Option<Icon>) -> egui::Response {
    const PAD: f32 = 8.0;
    let h = theme::control_height(ui.ctx());
    let top = ui.cursor().min;
    // A child (not a scope) so the shifted rect doesn't widen the parent.
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_size(
                egui::pos2(top.x - PAD, top.y),
                vec2(ui.available_width() + PAD, h),
            ))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let resp = widgets::button(&mut child, Kind::Ghost, label, icon);
    ui.allocate_exact_size(
        vec2((resp.rect.width() - PAD).max(1.0), h),
        egui::Sense::hover(),
    );
    resp
}

/// Lay out `n` equal-width cells per row, `gap` apart.
fn cell_width(ui: &egui::Ui, n: usize) -> f32 {
    let n = n.max(1) as f32;
    ((ui.available_width() - (n - 1.0) * space::S) / n).floor()
}

/// A text link (role `Link`, name without the decorative arrow).
fn link(ui: &mut egui::Ui, visible: &str, name: &str) -> egui::Response {
    let p = theme::palette(ui);
    let resp = ui.add(
        egui::Label::new(text::small(visible).color(p.accent_text))
            .sense(egui::Sense::click())
            .selectable(false),
    );
    let name = name.to_string();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &name));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        ui.painter().hline(
            resp.rect.x_range(),
            resp.rect.bottom() - 1.0,
            Stroke::new(1.0, p.accent_text),
        );
    }
    widgets::focus_ring(ui, &resp);
    resp
}

fn draw_body(ui: &mut egui::Ui, model: &mut SetupWizardModel, outcome: &mut Option<SetupOutcome>) {
    let p = theme::palette(ui);
    let (title, subtitle) = if model.current.is_some() {
        (
            "Connect a provider",
            "Pick a provider, choose where its key lives, and send one test request.",
        )
    } else {
        (
            "Welcome to clipt9n",
            "Pick a provider, store its key, and send one test request. You can change all \
             of this later in Settings.",
        )
    };
    ui.add(egui::Label::new(text::display(title).color(p.ink)).selectable(false));
    ui.add_space(-space::XS);
    ui.add(
        egui::Label::new(text::small(subtitle).color(p.ink_3))
            .wrap()
            .selectable(false),
    );
    if let Some(differs) = &model.disk_differs {
        widgets::banner(ui, Tone::Warn, differs);
    }

    // 1 · Provider — two equal columns.
    step(ui, 1, "Provider");
    let provs = providers();
    let mut picked = None;
    let w = cell_width(ui, 2);
    for pair in provs.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            for (id, label, _) in pair {
                let resp = card(
                    ui,
                    w,
                    model.provider == *id,
                    label,
                    provider_descriptor(id),
                    false,
                    None,
                );
                if resp.clicked() {
                    picked = Some(*id);
                }
            }
        });
    }
    if let Some(id) = picked {
        model.select_provider(id);
    }

    // 2 · Credentials — storage first, then key.
    step(ui, 2, "Credentials");
    let env_var = model.env_var();
    let keep_label = model
        .current_for(&model.provider)
        .map(CurrentConnection::storage_label);
    let mut cards: Vec<(Storage, String, String, bool, Option<Icon>)> = Vec::new();
    if let Some(where_) = keep_label {
        cards.push((
            Storage::Keep,
            "Keep current key".into(),
            format!("Stays in {where_}"),
            false,
            Some(Icon::Check),
        ));
    }
    if model.keychain_available {
        cards.push((
            Storage::Keychain,
            "Keychain".into(),
            "Saved securely for clipt9n".into(),
            false,
            Some(Icon::Lock),
        ));
    }
    cards.push((
        Storage::Env,
        "Environment variable".into(),
        format!("${env_var}"),
        true,
        None,
    ));
    let mut storage_pick = None;
    // Two cards share a row; with **Keep current key** it takes a full
    // row of its own above the other two, so no detail gets truncated.
    let rows: Vec<&[_]> = if cards.len() == 3 {
        vec![&cards[..1], &cards[1..]]
    } else {
        vec![&cards[..]]
    };
    for row in rows {
        let w = cell_width(ui, row.len());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::S;
            for (storage, label, detail, mono, icon) in row {
                if card(
                    ui,
                    w,
                    model.storage == *storage,
                    label,
                    detail,
                    *mono,
                    *icon,
                )
                .clicked()
                {
                    storage_pick = Some(*storage);
                }
            }
        });
    }
    if let Some(storage) = storage_pick {
        model.select_storage(storage);
    }
    if !model.keychain_available {
        ui.add(
            egui::Label::new(text::small("Keychain is unavailable on this system.").color(p.ink_3))
                .selectable(false),
        );
    }
    ui.add_space(space::XS);
    match model.storage {
        Storage::Keychain => draw_key_field(ui, model, outcome),
        Storage::Env => {
            if crate::ui::settings::env_var_is_set(&env_var) {
                status_line(ui, CheckStatus::Ok, &format!("${env_var} is set"));
            } else {
                widgets::banner(
                    ui,
                    Tone::Warn,
                    &format!(
                        "${env_var} isn't set in clipt9n's environment. Set it where clipt9n is \
                         launched from, then relaunch clipt9n."
                    ),
                );
            }
            key_link(ui, model, outcome);
        }
        Storage::Keep => {
            let cur = model.current_for(&model.provider);
            let where_ = cur
                .map(CurrentConnection::storage_label)
                .unwrap_or_default();
            if cur.is_some_and(|c| c.key_missing) {
                widgets::banner(
                    ui,
                    Tone::Warn,
                    &format!(
                        "No key was found in {where_}. Choose another storage above to \
                         set one."
                    ),
                );
            } else {
                ui.add(
                    egui::Label::new(
                        text::small(format!(
                            "The key already stored in {where_} is used and left where it is."
                        ))
                        .color(p.ink_2),
                    )
                    .wrap()
                    .selectable(false),
                );
            }
        }
    }

    // Advanced (collapsed): Model and Base URL.
    let toggle = ghost_flush(
        ui,
        "Advanced",
        Some(if model.advanced_open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        }),
    );
    if toggle.clicked() {
        model.advanced_open = !model.advanced_open;
    }
    widgets::mark_disclosure(ui.ctx(), toggle.id, model.advanced_open);
    if model.advanced_open {
        let default_model = default_model(&model.provider);
        let default_url = default_base_url(&model.provider);
        widgets::field_row(
            ui,
            "Model",
            Some("Empty uses the provider default."),
            |ui| {
                ui.add(
                    TextEdit::singleline(&mut model.model_name)
                        .id(model.session.field_id("model"))
                        .hint_text(default_model)
                        .desired_width(ui.available_width()),
                )
            },
        );
        let resp = widgets::field_row(ui, "Base URL", None, |ui| {
            ui.add(
                TextEdit::singleline(&mut model.base_url)
                    .id(model.session.field_id("base_url"))
                    .hint_text(default_url)
                    .desired_width(ui.available_width()),
            )
        });
        if resp.changed() {
            // Consent is for an exact origin; a new URL needs it again.
            model.origin_consent = None;
        }
    }

    if let Some(origin) = origin_needing_consent(model) {
        let mut consent = model.origin_consent.as_deref() == Some(origin.as_str());
        if widgets::checkbox(ui, &mut consent, &format!("Send my API key to {origin}")).changed() {
            model.origin_consent = consent.then_some(origin);
        }
    }
    if let Err(e) = target_origin(model) {
        status_line(ui, CheckStatus::Fail, &e);
    }

    // 3 · Test (named apart from the Verify button). Its opt-out and the
    // disclosure are pinned above the footer (`draw_test_strip`).
    step(ui, 3, "Test");
    let failed = matches!(model.phase, WizardPhase::Error) && !model.err_msg.is_empty();
    // A failure is told once, by the error banner below.
    if model.test_translation && !failed {
        let (state, label) = match model.check {
            CheckStatus::Idle => (CheckStatus::Idle, "Not tested yet"),
            CheckStatus::Running => (CheckStatus::Running, "Waiting for the test reply…"),
            CheckStatus::Ok => (CheckStatus::Ok, "Test reply received"),
            CheckStatus::Fail => (CheckStatus::Fail, "Test request failed"),
        };
        let resp = status_card(ui, state, label);
        if std::mem::take(&mut model.scroll_to_status) {
            resp.scroll_to_me(Some(egui::Align::Center));
        }
    }

    if failed {
        let message = match &model.err_hint {
            Some(hint) => format!("{hint}\n{}", model.err_msg),
            None => model.err_msg.clone(),
        };
        let resp = widgets::banner(ui, Tone::Bad, &message);
        if std::mem::take(&mut model.scroll_to_status) {
            resp.scroll_to_me(Some(egui::Align::Center));
        }
        if ghost_flush(ui, "Open config", None).clicked() {
            *outcome = Some(SetupOutcome::OpenConfig);
        }
    }

    if let Some(conflict) = model.conflict.as_mut() {
        if let Some(action) = crate::ui::conflict::draw(ui, conflict) {
            *outcome = Some(SetupOutcome::Conflict(action));
        }
    }
}

/// "Get an API key ↗" (or "Download Ollama ↗") for the selected provider.
fn key_link(ui: &mut egui::Ui, model: &SetupWizardModel, outcome: &mut Option<SetupOutcome>) {
    let (visible, name) = if model.provider == "ollama" {
        ("Download Ollama ↗", "Download Ollama")
    } else {
        ("Get an API key ↗", "Get an API key")
    };
    if link(ui, visible, name).clicked() {
        *outcome = Some(SetupOutcome::OpenProviderKeyUrl(provider_key_url(
            &model.provider,
        )));
    }
}

fn draw_key_field(
    ui: &mut egui::Ui,
    model: &mut SetupWizardModel,
    outcome: &mut Option<SetupOutcome>,
) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(text::small("API key").color(p.ink_2)).selectable(false));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            key_link(ui, model, outcome);
        });
    });
    ui.add_space(-space::XS);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let h = theme::control_height(ui.ctx());
        let (session, provider) = (model.session, model.provider.clone());
        let key_str: &mut String = &mut model.key;
        // Per-provider widget identity: undo history of a key typed
        // for one provider can't restore it into another's draft.
        let id = session.field_id(("api_key", provider.as_str()));
        let resp = widgets::secret_field(ui, id, |ui| {
            ui.add_sized(
                vec2(ui.available_width() - h - space::S, h),
                TextEdit::singleline(key_str)
                    .id(id)
                    .password(!model.show_key)
                    .hint_text("Paste your key"),
            )
        });
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::PasswordInput, true, "API key"));
        widgets::focus_ring(ui, &resp);
        if resp.changed() && matches!(model.phase, WizardPhase::Error) {
            model.phase = WizardPhase::Entry;
            model.err_msg.clear();
            model.err_hint = None;
        }
        let (icon, name) = if model.show_key {
            (Icon::EyeOff, "Hide key (mask as password)")
        } else {
            (Icon::Eye, "Show key (reveal as plain text)")
        };
        if widgets::icon_button(ui, icon, name).clicked() {
            model.show_key = !model.show_key;
        }
    });
    if model.provider == "ollama" {
        ui.add(
            egui::Label::new(
                text::small(
                    "Local Ollama ignores the key; this placeholder is stored like any key.",
                )
                .color(p.ink_3),
            )
            .wrap()
            .selectable(false),
        );
    }
}

/// Inline status: icon + text (no glyph fonts needed).
fn status_line(ui: &mut egui::Ui, status: CheckStatus, label: &str) -> egui::Response {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::S;
        let (icon, color) = status_icon(p, status);
        widgets::icon(ui, icon, 16.0, color);
        ui.add(
            egui::Label::new(text::small(label).color(p.ink_2))
                .wrap()
                .selectable(false),
        );
    })
    .response
}

fn status_icon(p: &Palette, status: CheckStatus) -> (Icon, egui::Color32) {
    match status {
        CheckStatus::Idle => (Icon::Info, p.ink_3),
        CheckStatus::Running => (Icon::Spinner, p.accent_text),
        CheckStatus::Ok => (Icon::Check, p.good),
        CheckStatus::Fail => (Icon::Warning, p.bad),
    }
}

/// The Verify status row: a card with the state icon and its text. A
/// single AccessKit `Status` node (live polite) named by the text.
fn status_card(ui: &mut egui::Ui, status: CheckStatus, label: &str) -> egui::Response {
    let p = theme::palette(ui);
    let (icon, color) = status_icon(p, status);
    let h = 40.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::hover());
    ui.painter().rect(
        rect,
        RADIUS_CARD,
        p.surface_2,
        Stroke::new(1.0, p.border_soft),
        egui::StrokeKind::Inside,
    );
    widgets::paint_icon(
        ui.painter(),
        icon,
        egui::Rect::from_center_size(
            egui::pos2(rect.left() + space::M + 8.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        color,
    );
    let ink = if status == CheckStatus::Idle {
        p.ink_3
    } else {
        p.ink
    };
    let g = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(theme::size::BODY),
        ink,
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + space::M + 16.0 + space::S,
            rect.center().y - g.size().y / 2.0,
        )
        .round(),
        g,
        ink,
    );
    let name = label.to_string();
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &name));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_live(egui::accesskit::Live::Polite);
    });
    resp
}

/// First-pass height of the pinned test strip (one checkbox row plus one
/// disclosure line and padding); measured from then on.
const TEST_STRIP_GUESS: f32 = 64.0;

/// What the test request discloses: model and destination.
pub fn test_disclosure(model: &SetupWizardModel) -> String {
    if !model.test_translation {
        return "Key and model not tested.".to_string();
    }
    let origin = target_origin(model).unwrap_or_default();
    let capped = crate::llm::profiles::provider_profile(&model.provider)
        .map(|p| p.implementation == crate::llm::profiles::ProviderImplementation::Anthropic)
        .unwrap_or(false);
    if capped {
        format!(
            "Sends one short test request to {} at {origin}.",
            model.effective_model()
        )
    } else {
        format!(
            "Sends one short test request to {} at {origin}; reply length isn't capped.",
            model.effective_model()
        )
    }
}

/// "Send a test request" and the disclosure, pinned between the body and
/// the footer. Returns the height it needs.
fn draw_test_strip(ui: &mut egui::Ui, rect: egui::Rect, model: &mut SetupWizardModel) -> f32 {
    let p = theme::palette(ui);
    ui.painter().rect_filled(rect, 0, p.surface);
    ui.painter().hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0, p.border_soft),
    );
    let inner = egui::Rect::from_min_max(
        egui::pos2(rect.left() + space::XL, rect.top() + space::S),
        egui::pos2(rect.right() - space::XL, f32::INFINITY),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing.y = 2.0;
    widgets::checkbox(
        &mut child,
        &mut model.test_translation,
        "Send a test request",
    );
    child.add(
        egui::Label::new(text::small(test_disclosure(model)).color(p.ink_3))
            .wrap()
            .selectable(false),
    );
    child.min_rect().bottom() - rect.top() + space::S
}

fn draw_footer_actions(
    ui: &mut egui::Ui,
    model: &mut SetupWizardModel,
    outcome: &mut Option<SetupOutcome>,
) {
    if widgets::button(ui, Kind::Secondary, "Cancel", None).clicked() {
        *outcome = Some(SetupOutcome::Cancel);
    }
    if !model.test_translation {
        let enabled = finish_untested_enabled(model);
        let resp = ui.add_enabled_ui(enabled, |ui| {
            widgets::button(ui, Kind::Primary, "Finish without testing", None)
        });
        if resp.inner.clicked() {
            *outcome = Some(SetupOutcome::SaveAndStart);
        }
    } else if save_enabled(model) {
        if widgets::button(ui, Kind::Primary, "Save & finish", Some(Icon::Check)).clicked() {
            *outcome = Some(SetupOutcome::SaveAndStart);
        }
    } else {
        let verifying = matches!(model.phase, WizardPhase::Verifying);
        let (label, icon) = if verifying {
            ("Verifying…", Some(Icon::Spinner))
        } else {
            ("Verify", None)
        };
        let enabled = verify_enabled(model);
        let resp = ui.add_enabled_ui(enabled, |ui| {
            widgets::button(ui, Kind::Primary, label, icon)
        });
        if resp.inner.clicked() {
            *outcome = Some(SetupOutcome::Verify);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::TranslateError;

    fn current(provider: &str, source: &str) -> CurrentConnection {
        let mut cfg = crate::config::Config::default();
        cfg.provider.kind = provider.into();
        cfg.provider.model = "my-custom-model".into();
        cfg.provider.base_url = "https://proxy.example.com/v1".into();
        cfg.provider.api_key.source = source.into();
        cfg.provider.api_key.account = "custom-account".into();
        cfg.provider.api_key.env_var = "MY_CUSTOM_VAR".into();
        CurrentConnection::from_config(&cfg)
    }

    /// Round-5 finding: clicking the already-selected provider card
    /// restored the old model / URL, switched storage back to Keep and
    /// hid the replacement key.
    #[test]
    fn reselecting_the_selected_provider_is_a_no_op() {
        let mut model = SetupWizardModel::new("openai", true, Some(current("openai", "env")));
        model.select_storage(Storage::Keychain);
        model.key = Zeroizing::new("sk-replacement".into());
        model.model_name = "edited-model".into();
        model.base_url = "https://edited.example/v1".into();
        model.select_provider("openai");
        assert_eq!(model.storage, Storage::Keychain);
        assert_eq!(&*model.key, "sk-replacement");
        assert_eq!(model.model_name, "edited-model");
        assert_eq!(model.base_url, "https://edited.example/v1");
    }

    #[test]
    fn providers_returns_five_entries_in_design_order() {
        let ids: Vec<_> = providers().into_iter().map(|p| p.0).collect();
        assert_eq!(ids, ["anthropic", "openai", "gemini", "ollama", "deepseek"]);
    }

    #[test]
    fn provider_meta_resolves_known_and_falls_back() {
        assert_eq!(provider_meta("openai").2, "OPENAI_API_KEY");
        assert_eq!(provider_meta("nonexistent").0, "anthropic");
    }

    #[test]
    fn provider_key_url_routes_to_dashboard_per_provider() {
        assert_eq!(
            provider_key_url("openai"),
            "https://platform.openai.com/api-keys"
        );
        assert_eq!(provider_key_url("ollama"), "https://ollama.com/download");
        assert_eq!(
            provider_key_url("nonexistent"),
            "https://console.anthropic.com/settings/keys"
        );
    }

    #[test]
    fn default_model_returns_provider_specific_models() {
        assert_eq!(default_model("anthropic"), "claude-haiku-5-5");
        assert_eq!(default_model("ollama"), "llama3.2");
        assert_eq!(default_model("nonexistent"), "claude-haiku-5-5");
    }

    #[test]
    fn a_fresh_wizard_prefills_defaults_and_keychain_storage() {
        let m = SetupWizardModel::new("openai", true, None);
        assert_eq!(m.model_name, "gpt-6-luna");
        assert_eq!(m.base_url, "https://api.openai.com/v1");
        assert_eq!(m.storage, Storage::Keychain);
        assert!(m.test_translation, "Send a test request defaults on");
        let env_only = SetupWizardModel::new("openai", false, None);
        assert_eq!(env_only.storage, Storage::Env);
    }

    #[test]
    fn same_provider_rerun_keeps_model_base_url_and_preselects_keep() {
        let m = SetupWizardModel::new("openai", true, Some(current("openai", "env")));
        assert_eq!(m.model_name, "my-custom-model");
        assert_eq!(m.base_url, "https://proxy.example.com/v1");
        assert_eq!(m.storage, Storage::Keep);
        assert!(key_ready(&m));
    }

    #[test]
    fn switching_to_another_provider_uses_its_defaults_and_drops_keep() {
        let mut m = SetupWizardModel::new("openai", true, Some(current("openai", "keychain")));
        m.select_provider("deepseek");
        assert_eq!(m.model_name, "deepseek-flash");
        assert_eq!(m.storage, Storage::Keychain);
        m.select_provider("openai");
        assert_eq!(m.storage, Storage::Keep, "back to the running provider");
        assert_eq!(m.model_name, "my-custom-model");
    }

    #[test]
    fn switching_to_env_clears_a_typed_key() {
        let mut m = SetupWizardModel::new("openai", true, None);
        m.key = Zeroizing::new("sk-typed".into());
        m.select_storage(Storage::Env);
        assert!(m.key.is_empty());
    }

    #[test]
    fn env_storage_cannot_verify_while_the_variable_is_unset() {
        // DeepSeek's variable is not set in the test environment.
        std::env::remove_var("DEEPSEEK_API_KEY");
        let mut m = SetupWizardModel::new("deepseek", true, None);
        m.select_storage(Storage::Env);
        assert!(!verify_enabled(&m));
    }

    #[test]
    fn ollama_prefills_its_placeholder_key_and_drops_it_on_switch() {
        let mut m = SetupWizardModel::new("ollama", true, None);
        assert_eq!(&*m.key, OLLAMA_PLACEHOLDER_KEY);
        assert!(verify_enabled(&m), "loopback needs no consent");
        m.select_provider("openai");
        assert!(m.key.is_empty());
    }

    #[test]
    fn a_custom_origin_needs_consent_for_that_exact_origin() {
        let mut m = SetupWizardModel::new("openai", true, None);
        m.key = Zeroizing::new("sk".into());
        assert!(origin_needing_consent(&m).is_none());
        m.base_url = "https://proxy.example.com/v1".into();
        assert_eq!(
            origin_needing_consent(&m).as_deref(),
            Some("https://proxy.example.com")
        );
        assert!(!verify_enabled(&m));
        m.origin_consent = Some("https://proxy.example.com".into());
        assert!(verify_enabled(&m));
        m.base_url = "https://other.example.com/v1".into();
        assert!(!verify_enabled(&m), "consent doesn't carry to a new origin");
        m.test_translation = false;
        assert!(!finish_untested_enabled(&m), "Finish needs consent too");
    }

    /// Finding: `http://localhost:11434` and `https://localhost:11434` are
    /// different origins but were both disclosed as `localhost:11434`.
    #[test]
    fn custom_origins_are_disclosed_with_their_scheme() {
        let mut m = SetupWizardModel::new("ollama", true, None);
        assert_eq!(target_origin(&m).unwrap(), "localhost:11434", "the default");
        m.base_url = "https://localhost:11434/v1".into();
        assert_eq!(target_origin(&m).unwrap(), "https://localhost:11434");
        assert!(test_disclosure(&m).contains("https://localhost:11434"));
        let mut m = SetupWizardModel::new("openai", true, None);
        m.base_url = "https://localhost:11434/v1".into();
        assert_eq!(
            origin_needing_consent(&m).as_deref(),
            Some("https://localhost:11434"),
            "the consent names the transport too"
        );
    }

    #[test]
    fn ollama_on_a_remote_host_needs_consent() {
        let mut m = SetupWizardModel::new("ollama", true, None);
        m.base_url = "https://ollama.example.com/v1".into();
        assert!(origin_needing_consent(&m).is_some());
    }

    #[test]
    fn verification_scope_covers_every_input_including_model_and_base_url() {
        let mut verified = SetupWizardModel::new("anthropic", true, None);
        verified.key = Zeroizing::new("sk-verified".into());
        verified.phase = WizardPhase::Done;
        verified.verification_scope = Some(SetupVerificationScope::capture(&verified));
        assert!(save_enabled(&verified));

        let edits: [fn(&mut SetupWizardModel); 6] = [
            |m| m.provider = "openai".into(),
            |m| m.key = Zeroizing::new("sk-edited".into()),
            |m| m.storage = Storage::Env,
            |m| m.test_translation = false,
            |m| m.model_name = "other-model".into(),
            |m| m.base_url = "https://api.anthropic.com/v2".into(),
        ];
        for edit in edits {
            let mut m = verified.clone();
            edit(&mut m);
            assert!(!save_enabled(&m));
        }
    }

    #[test]
    fn declining_the_test_offers_finish_without_testing() {
        let mut m = SetupWizardModel::new("openai", true, None);
        m.key = Zeroizing::new("sk".into());
        m.test_translation = false;
        assert!(finish_untested_enabled(&m));
        assert!(!verify_enabled(&m));
    }

    #[test]
    fn error_hints_follow_the_failure() {
        let hint = |provider: &str, e: TranslateError| setup_error_hint(provider, "llama3.2", &e);
        let (h, adv) = hint(
            "ollama",
            TranslateError::Network("Connection refused".into()),
        );
        assert!(h.unwrap().contains("ollama serve"));
        assert!(!adv);
        let not_found = || TranslateError::Provider {
            status: 404,
            message: "model not found".into(),
        };
        let (h, adv) = hint("ollama", not_found());
        assert!(h.unwrap().contains("ollama pull llama3.2"));
        assert!(adv);
        let (h, adv) = hint("openai", not_found());
        assert_eq!(h.as_deref(), Some("Check the model name and base URL."));
        assert!(adv, "Advanced opens for a 404");
        let (h, _) = hint(
            "openai",
            TranslateError::Provider {
                status: 401,
                message: String::new(),
            },
        );
        assert!(h.unwrap().contains("rejected the API key"));
        let (h, _) = hint("openai", TranslateError::RateLimited);
        assert!(h.unwrap().contains("Rate limited"));
        let (h, adv) = hint(
            "anthropic",
            TranslateError::Provider {
                status: 200,
                message: "parsing response".into(),
            },
        );
        assert_eq!(
            h.as_deref(),
            Some("The endpoint answered, but not like Anthropic (Claude) — check the base URL.")
        );
        assert!(adv);
    }
}
