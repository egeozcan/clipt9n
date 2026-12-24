//! The hotkey-summoned picker (design plan §4.1). The view is a pure
//! function of `PromptModel` + `Config`; every effect (sending, opening
//! held work, remembering the review choice) is returned as a
//! [`PromptOutcome`] for the app to apply.
//!
//! Layout, top to bottom: header (brand, `Held (N)` control) · source
//! card · glossary line · destination / review row · the eight actions in
//! two groups · footer hints. All section heights come from [`metrics`],
//! so [`picker_size`] (the window size the app asks for) is computed
//! from the same numbers the view lays out with.
//!
//! When the window is shorter than its natural height the view
//! compresses in a fixed order ([`Compression`]): the glossary line
//! folds into a `Glossary N` pill, the preview shrinks to one line (a
//! screen text to three first), the
//! group headers become 4px gaps, and only then does the slot list
//! scroll. The destination row and the hints are never dropped. Below
//! [`metrics::TINY_BELOW`] the [tiny layout](draw_tiny) keeps just the
//! destination line, the slot list and one hint line.

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, Response, Sense, Stroke,
    StrokeKind, TextFormat, Ui, UiBuilder, WidgetInfo,
};

use crate::config::Config;
use crate::screen_text::{ScreenAction, ScreenProblem};
use crate::ui::screen_text::{self, CardRows};
use crate::ui::theme::{self, size, space, text, Palette, RADIUS_CARD, RADIUS_CONTROL};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// Where the source text came from. The selection hotkey restores the
/// previous clipboard after capturing, so calling a selection
/// "Clipboard" would be untrue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SourceKind {
    #[default]
    Clipboard,
    Selection,
    /// The last text highlighted with the mouse (X11's `PRIMARY`), which
    /// need not be selected any more.
    LastHighlighted,
    /// Read from a part of the screen. Nobody has seen this text yet, so it
    /// is always shown.
    Screen,
}

impl SourceKind {
    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Clipboard => "Clipboard",
            SourceKind::Selection => "Selected text",
            SourceKind::LastHighlighted => "Last highlighted text",
            SourceKind::Screen => "Screen text",
        }
    }
}

/// What the prompt window currently knows.
#[derive(Debug, Clone, Default)]
pub struct PromptModel {
    /// Source text (already filtered to text-only). Empty → empty state.
    pub clipboard_text: String,
    /// Auto-detected language code of the source, if confident.
    pub detected_lang: Option<String>,
    /// 1-based slot of the most recently *sent* action (`Last used`).
    pub last_slot: Option<u8>,
    /// Glossary entries whose source term occurs in the text
    /// (pair-agnostic preview; the translator applies pair scoping).
    pub glossary_hits: Vec<GlossaryHit>,
    /// Clipboard or selected text.
    pub source_kind: SourceKind,
    /// "Review before copying" — remembered for the session, default off.
    pub review: bool,
    /// Info banner above the picker (e.g. why selection capture was
    /// skipped). `None` on a normal summon.
    pub notice: Option<String>,
    /// The empty picker offers **Use clipboard text**: selection capture
    /// fell back to an empty picker while the clipboard holds plain text.
    pub clipboard_offer: bool,
    /// The empty state's how-to line, naming only controls that exist
    /// (registered shortcuts, a visible menu-bar icon). `None` → derived
    /// from the config.
    pub empty_hint: Option<String>,
    /// Why no text could be read from the screen. Shown instead of the
    /// actions, also when there is an older text to go back to.
    pub screen_problem: Option<ScreenProblem>,
    /// What to know about a screen text before sending it.
    pub source_note: Option<String>,
    /// The user has changed the screen text: from now on it is their work.
    pub source_edited: bool,
    /// The keys don't do what they always do.
    pub caution: Option<Caution>,
}

/// What the keys do in a picker that opened by itself while the user was
/// typing for another app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caution {
    /// Nothing yet.
    Ignored,
    /// The next one only chooses its action.
    Choose,
    /// One has done that. Enter doesn't work at once.
    Chosen,
    Confirm,
}

impl Caution {
    pub fn text(self) -> &'static str {
        match self {
            Caution::Ignored => "Typing is ignored for a moment.",
            Caution::Choose => "Pick an action, then press Enter.",
            Caution::Chosen => "Wait a moment, then press Enter.",
            Caution::Confirm => "Press Enter to run it.",
        }
    }
}

impl PromptModel {
    /// There is a text to send, and it is what the picker shows.
    pub fn is_armed(&self) -> bool {
        !self.clipboard_text.is_empty() && self.screen_problem.is_none()
    }
}

/// What the user did in the picker this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptOutcome {
    /// Slot row clicked / activated (1–8).
    Pick(u8),
    /// Esc.
    Cancel,
    /// The `Held (N)` / "Result ready" control.
    OpenHeld,
    /// The "Review before copying" checkbox was toggled to this value.
    SetReview(bool),
    /// **Use clipboard text** on the empty fallback picker: load the
    /// clipboard's plain text as the source.
    UseClipboard,
    /// A button about reading text from the screen.
    Screen(ScreenAction),
    /// **Edit text** in the card of a screen text.
    EditSource,
}

/// Static slot definitions.
#[derive(Debug, Clone, Copy)]
pub struct SlotDef {
    pub n: u8,
    pub kind: SlotKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    /// Slots 1–5 — label/code come from `Config::languages`.
    Lang,
    /// Slot 6.
    FixGrammar,
    /// Slot 7.
    Rewrite,
    /// Slot 8 — opens the Custom instruction editor.
    Custom,
}

/// One glossary entry that matched the source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryHit {
    pub source: String,
    pub target: String,
}

pub const SLOTS: [SlotDef; 8] = [
    SlotDef {
        n: 1,
        kind: SlotKind::Lang,
    },
    SlotDef {
        n: 2,
        kind: SlotKind::Lang,
    },
    SlotDef {
        n: 3,
        kind: SlotKind::Lang,
    },
    SlotDef {
        n: 4,
        kind: SlotKind::Lang,
    },
    SlotDef {
        n: 5,
        kind: SlotKind::Lang,
    },
    SlotDef {
        n: 6,
        kind: SlotKind::FixGrammar,
    },
    SlotDef {
        n: 7,
        kind: SlotKind::Rewrite,
    },
    SlotDef {
        n: 8,
        kind: SlotKind::Custom,
    },
];

/// A slot's display label and trailing tag (language code for slots
/// 1–5; a descriptive tag for the transforms).
pub fn slot_strings(slot: SlotDef, cfg: &Config) -> (&str, &str) {
    match (slot.n, slot.kind) {
        (1, SlotKind::Lang) => (&cfg.languages.slot_1.label, &cfg.languages.slot_1.code),
        (2, SlotKind::Lang) => (&cfg.languages.slot_2.label, &cfg.languages.slot_2.code),
        (3, SlotKind::Lang) => (&cfg.languages.slot_3.label, &cfg.languages.slot_3.code),
        (4, SlotKind::Lang) => (&cfg.languages.slot_4.label, &cfg.languages.slot_4.code),
        (5, SlotKind::Lang) => (&cfg.languages.slot_5.label, &cfg.languages.slot_5.code),
        (6, SlotKind::FixGrammar) => ("Fix grammar", "conservative"),
        (7, SlotKind::Rewrite) => ("Rewrite", "aggressive"),
        (8, SlotKind::Custom) => ("Custom…", "type instruction"),
        _ => ("(invalid slot)", ""),
    }
}

/// Where requests go, for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// Validated origin incl. a non-default port ("api.anthropic.com").
    pub origin: String,
    /// The origin differs from the provider's default (or doesn't
    /// validate): shown emphasized, never as a muted aside.
    pub custom: bool,
}

/// The provider destination of `cfg`.
pub fn destination(cfg: &Config) -> Destination {
    match cfg.provider_endpoint() {
        Ok(endpoint) => Destination {
            origin: endpoint.origin_label(&cfg.provider.kind),
            custom: !endpoint.is_provider_default(&cfg.provider.kind),
        },
        Err(_) => Destination {
            origin: cfg.provider.base_url.clone(),
            custom: true,
        },
    }
}

/// Layout constants shared by the view and [`picker_size`].
pub mod metrics {
    /// Window width at normal / compact density.
    pub const WIDTH: f32 = 520.0;
    pub const WIDTH_COMPACT: f32 = 460.0;
    /// Body padding.
    pub const PAD_X: f32 = 16.0;
    pub const PAD_TOP: f32 = 12.0;
    pub const PAD_BOTTOM: f32 = 8.0;
    /// Gap between body sections.
    pub const GAP: f32 = 8.0;
    /// Slot row height at normal / compact density.
    pub const ROW: f32 = 32.0;
    pub const ROW_COMPACT: f32 = 30.0;
    /// Inline `Details` button slot when a custom destination is one line.
    pub const DETAILS_W: f32 = 84.0;
    /// Group header ("Translate to") and its compressed replacement.
    pub const GROUP_HEADER: f32 = 24.0;
    pub const GROUP_GAP: f32 = 4.0;
    /// Source card: padding, meta row, gap, preview line.
    pub const CARD_PAD: f32 = 10.0;
    pub const CARD_META: f32 = 20.0;
    /// The same with the Edit text button in it.
    pub const CARD_META_EDIT: f32 = 24.0;
    pub const CARD_META_GAP: f32 = 4.0;
    pub const PREVIEW_LINE: f32 = 18.0;
    /// Glossary line.
    pub const GLOSSARY_LINE: f32 = 18.0;
    /// Destination / review row (one line) and its text line height.
    pub const DEST_ROW: f32 = 28.0;
    pub const DEST_LINE: f32 = 17.0;
    /// Width reserved for the review checkbox (+ ⇧ badge).
    pub const REVIEW_COLUMN: f32 = 200.0;
    /// Below this window height the tiny layout is used.
    pub const TINY_BELOW: f32 = 260.0;
    /// Height of the tiny layout's destination and hint lines.
    pub const TINY_LINE: f32 = 28.0;
    /// Height of the empty-source picker.
    pub const EMPTY_HEIGHT: f32 = 300.0;
}

use metrics as m;

/// How much the picker body is compressed to fit (applied in order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Compression {
    /// Everything at natural size.
    Full,
    /// Glossary line folded into a `Glossary N` pill in the source card.
    NoGlossaryLine,
    /// A screen text shows three lines instead of six.
    ShortPreview,
    /// Preview limited to one line.
    OnePreviewLine,
    /// Group headers replaced by a 4px gap; rows at the compact height.
    FlatGroups,
    /// A custom destination folds to one middle-ellipsized line with
    /// `Details` inline.
    OneLineDestination,
    /// The slot list scrolls.
    Scroll,
}

const LEVELS: [Compression; 7] = [
    Compression::Full,
    Compression::NoGlossaryLine,
    Compression::ShortPreview,
    Compression::OnePreviewLine,
    Compression::FlatGroups,
    Compression::OneLineDestination,
    Compression::Scroll,
];

/// Section heights for one compression level.
#[derive(Debug, Clone, Copy)]
struct Plan {
    level: Compression,
    preview_lines: usize,
    /// Lines of the source card for a screen text (then `preview_lines` is 0).
    screen: Option<CardRows>,
    card: f32,
    glossary_line: bool,
    dest: f32,
    stacked_dest: bool,
    dest_one_line: bool,
    groups: bool,
    row: f32,
    list: f32,
}

impl Plan {
    fn content(&self) -> f32 {
        self.card
            + m::GAP
            + if self.glossary_line {
                m::GLOSSARY_LINE + m::GAP
            } else {
                0.0
            }
            + self.dest
            + m::GAP
            + self.list
    }
}

fn is_compact(cfg: &Config) -> bool {
    cfg.ui.density == "compact"
}

/// Window width for the configured density.
pub fn picker_width(cfg: &Config) -> f32 {
    if is_compact(cfg) {
        m::WIDTH_COMPACT
    } else {
        m::WIDTH
    }
}

fn row_height(cfg: &Config) -> f32 {
    if is_compact(cfg) {
        m::ROW_COMPACT
    } else {
        m::ROW
    }
}

/// The slot most recently scrolled into view (ctx temp data).
fn scrolled_to_id() -> Id {
    Id::unique("clipt9n.picker.scrolled_to")
}

fn compression_id() -> Id {
    Id::unique("clipt9n.picker.compression")
}

/// The compression the picker used in its last frame (tests, debugging).
pub fn last_compression(ctx: &egui::Context) -> Option<Compression> {
    ctx.data(|d| d.get_temp::<Compression>(compression_id()))
}

fn details_id() -> Id {
    Id::unique("clipt9n.picker.destination_details")
}

fn details_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(details_id()).unwrap_or(false))
}

/// Collapse whitespace so the preview reads as running text.
fn preview_flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn wrapped_rows(ctx: &egui::Context, text: &str, font: FontId, width: f32, max: usize) -> usize {
    if text.is_empty() || max == 0 {
        return 0;
    }
    let mut job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat::simple(font, Color32::PLACEHOLDER),
    );
    job.wrap = TextWrapping {
        max_width: width.max(1.0),
        max_rows: max,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    ctx.fonts_mut(|f| f.layout_job(job))
        .rows
        .len()
        .clamp(1, max)
}

fn dest_text(dest: &Destination) -> String {
    format!("Sends to {}", dest.origin)
}

/// Height of the destination row at `inner_w`, and whether it stacks.
fn dest_height(
    ctx: &egui::Context,
    dest: &Destination,
    inner_w: f32,
    one_line: bool,
) -> (f32, bool) {
    let stacked = inner_w - m::REVIEW_COLUMN < 180.0;
    let text_w = if stacked {
        inner_w
    } else {
        inner_w - m::REVIEW_COLUMN
    } - if dest.custom { 22.0 } else { 0.0 }
        - if dest.custom && one_line {
            m::DETAILS_W
        } else {
            0.0
        };
    let mut h = if dest.custom {
        let rows = wrapped_rows(
            ctx,
            &dest_text(dest),
            FontId::proportional(size::BODY),
            text_w,
            if one_line { 1 } else { 2 },
        );
        (rows as f32 * m::DEST_LINE + 10.0).max(m::DEST_ROW)
    } else {
        m::DEST_ROW
    };
    if dest.custom {
        // Details disclosure line (inline when folded to one line).
        if !one_line {
            h += m::DEST_ROW;
        }
        if details_open(ctx) {
            let rows = wrapped_rows(ctx, &dest.origin, FontId::monospace(size::MONO), inner_w, 8);
            h += rows as f32 * m::DEST_LINE + 4.0;
        }
    }
    if stacked {
        h += m::DEST_ROW;
    }
    (h, stacked)
}

/// Height of the first row of the source card.
fn card_meta(editable: bool) -> f32 {
    if editable {
        m::CARD_META_EDIT
    } else {
        m::CARD_META
    }
}

fn plan(ctx: &egui::Context, cfg: &Config, model: &PromptModel, level: Compression) -> Plan {
    let inner_w = picker_width(cfg) - 2.0 * m::PAD_X;
    let max_preview = if level >= Compression::OnePreviewLine {
        1
    } else {
        2
    };
    let screen = (model.source_kind == SourceKind::Screen).then(|| {
        let max = match level {
            Compression::Full | Compression::NoGlossaryLine => 6,
            Compression::ShortPreview => 3,
            _ => 1,
        };
        screen_text::card_rows(ctx, model, inner_w - 2.0 * m::CARD_PAD, max)
    });
    let preview_lines = if cfg.ui.show_preview && screen.is_none() {
        wrapped_rows(
            ctx,
            &preview_flat(&model.clipboard_text),
            FontId::proportional(size::BODY),
            inner_w - 2.0 * m::CARD_PAD,
            max_preview,
        )
    } else {
        0
    };
    let card = 2.0 * m::CARD_PAD
        + card_meta(screen.is_some())
        + if let Some(rows) = &screen {
            m::CARD_META_GAP + rows.height()
        } else if preview_lines > 0 {
            m::CARD_META_GAP + preview_lines as f32 * m::PREVIEW_LINE
        } else {
            0.0
        };
    let dest_one_line = level >= Compression::OneLineDestination;
    let (dest, stacked_dest) = dest_height(ctx, &destination(cfg), inner_w, dest_one_line);
    let groups = level < Compression::FlatGroups;
    // Flat groups also tighten rows to the compact height.
    let row = if groups {
        row_height(cfg)
    } else {
        m::ROW_COMPACT
    };
    let list = 8.0 * row
        + if groups {
            2.0 * m::GROUP_HEADER
        } else {
            m::GROUP_GAP
        };
    Plan {
        level,
        preview_lines,
        screen,
        card,
        glossary_line: level == Compression::Full && !model.glossary_hits.is_empty(),
        dest,
        stacked_dest,
        dest_one_line,
        groups,
        row,
        list,
    }
}

/// The window size the picker wants: natural height of every section
/// (nothing compressed), at the density's width. The app clamps it to
/// the display's work area; anything shorter compresses.
pub fn picker_size(ctx: &egui::Context, cfg: &Config, model: &PromptModel) -> egui::Vec2 {
    let w = picker_width(cfg);
    if !model.is_armed() {
        // The fallback banner and the buttons come on top of the plain
        // empty state.
        let mut h = match &model.screen_problem {
            Some(problem) => {
                widgets::HEADER_HEIGHT
                    + screen_text::problem_height(ctx, problem)
                    + widgets::footer_height(ctx)
            }
            None => m::EMPTY_HEIGHT + theme::control_height(ctx) + space::S,
        };
        if let Some(notice) = &model.notice {
            h += widgets::banner_height(ctx, w - 2.0 * m::PAD_X, notice) + 2.0 * space::S;
        }
        if model.clipboard_offer {
            h += theme::control_height(ctx) + space::S;
        }
        return vec2(w, h.ceil());
    }
    let body = plan(ctx, cfg, model, Compression::Full).content();
    let h =
        widgets::HEADER_HEIGHT + m::PAD_TOP + body + m::PAD_BOTTOM + widgets::footer_height(ctx);
    vec2(w, h.ceil())
}

/// Pick the least compression that fits `avail` body height.
fn choose(ctx: &egui::Context, cfg: &Config, model: &PromptModel, avail: f32) -> Plan {
    for level in LEVELS {
        let p = plan(ctx, cfg, model, level);
        if level == Compression::Scroll || p.content() <= avail + 0.5 {
            return p;
        }
    }
    unreachable!("Scroll always fits")
}

/// Draw the picker. Returns what the user did this frame, if anything.
///
/// `focus_target` requests focus on that slot this frame (the app passes
/// the last-used slot on the first frame after summon). `focused_slot`
/// receives the slot row that holds keyboard focus.
pub fn draw(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
) -> Option<PromptOutcome> {
    draw_with_held(ui, cfg, model, None, focus_target, focused_slot)
}

/// [`draw`] plus the held-work control (`Some("Held (2)")` /
/// `Some("Result ready")`) in the header's right slot. It renders on the
/// empty-source picker too, and never takes focus on its own.
pub fn draw_with_held(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    held_label: Option<&str>,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
) -> Option<PromptOutcome> {
    let mut out = None;
    widgets::transient_window(ui, |ui| {
        let full = ui.max_rect();
        if !model.is_armed() {
            draw_empty(ui, cfg, model, held_label, focus_target, &mut out);
        } else if full.height() < m::TINY_BELOW {
            draw_tiny(
                ui,
                cfg,
                model,
                held_label,
                focus_target,
                focused_slot,
                &mut out,
            );
        } else {
            draw_full(
                ui,
                cfg,
                model,
                held_label,
                focus_target,
                focused_slot,
                &mut out,
            );
        }
    });
    out
}

fn held_control(ui: &mut Ui, held_label: Option<&str>, out: &mut Option<PromptOutcome>) {
    if let Some(label) = held_label {
        if widgets::pill_button(ui, Tone::Warn, label)
            .on_hover_text("Results and failed requests waiting for you")
            .clicked()
        {
            *out = Some(PromptOutcome::OpenHeld);
        }
    }
}

fn header(
    ui: &mut Ui,
    model: &PromptModel,
    subtitle: Option<&str>,
    held_label: Option<&str>,
    out: &mut Option<PromptOutcome>,
) {
    let held = |ui: &mut Ui| held_control(ui, held_label, out);
    if let Some(caution) = model.caution {
        widgets::header_with_status(ui, "clipt9n", caution.text(), held);
    } else {
        let subtitle = subtitle.unwrap_or("Choose an action");
        widgets::header(ui, "clipt9n", Some(subtitle), held);
    }
}

/// The empty fallback picker's action that loads the clipboard.
pub const USE_CLIPBOARD: &str = "Use clipboard text";

fn draw_empty(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    held_label: Option<&str>,
    focus_target: Option<u8>,
    out: &mut Option<PromptOutcome>,
) {
    header(ui, model, None, held_label, out);
    let notice = model.notice.as_deref();
    let sel = &cfg.hotkey.selection;
    let body = match &model.empty_hint {
        Some(hint) => hint.clone(),
        None if sel.enabled => format!(
            "Copy some text, or select text and press {}.",
            crate::config::hotkey_combo_display(&sel.modifier, sel.option, sel.shift, &sel.key)
        ),
        None => "Copy some text, then summon clipt9n again.".to_owned(),
    };
    // Under a problem there may be an older text, which Esc brings back.
    let esc = if model.clipboard_text.is_empty() {
        "close"
    } else {
        "back"
    };
    widgets::with_footer(
        ui,
        &[("Esc", esc)],
        |ui| {
            if let Some(notice) = notice {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(m::PAD_X as i8, space::S as i8))
                    .show(ui, |ui| widgets::banner(ui, Tone::Accent, notice));
            }
            if let Some(problem) = &model.screen_problem {
                let clicked = screen_text::draw_problem(ui, problem, focus_target.is_some());
                *out = clicked.map(PromptOutcome::Screen).or(*out);
                return;
            }
            ui.vertical_centered(|ui| {
                ui.add_space(space::S);
                widgets::empty_state(ui, Icon::Copy, "Nothing to translate", &body);
                if model.clipboard_offer {
                    let use_clipboard =
                        widgets::button(ui, Kind::Secondary, USE_CLIPBOARD, Some(Icon::Copy));
                    // The summon's first frame focuses it: Enter takes it.
                    if focus_target.is_some() {
                        use_clipboard.request_focus();
                    }
                    if use_clipboard.clicked() {
                        *out = Some(PromptOutcome::UseClipboard);
                    }
                    ui.add_space(space::S);
                }
                if widgets::button(ui, Kind::Secondary, screen_text::START, None).clicked() {
                    *out = Some(PromptOutcome::Screen(ScreenAction::Start));
                }
            });
        },
        |_| {},
    );
}

fn hints(cfg: &Config, model: &PromptModel) -> [(&'static str, &'static str); 5] {
    if !matches!(model.caution, None | Some(Caution::Ignored)) {
        return [
            ("1–8", "choose"),
            ("Enter", "runs it"),
            ("Shift", "hold to review"),
            ("Esc", "close"),
            ("8", "opens editor"),
        ];
    }
    let first = if should_warn_large_paste(&model.clipboard_text, cfg) {
        ("1–7", "send (you'll confirm first)")
    } else {
        ("1–7", "send now")
    };
    // Priority order (the footer drops from the end when narrow): the
    // chevron on row 8 already says it opens an editor.
    [
        first,
        ("Enter", "sends focused"),
        ("Shift", "hold to review"),
        ("Esc", "close"),
        ("8", "opens editor"),
    ]
}

fn draw_full(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    held_label: Option<&str>,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
    out: &mut Option<PromptOutcome>,
) {
    // A short status (e.g. a rate-limited pick) replaces the subtitle;
    // the notice banner is the empty state's.
    header(ui, model, model.notice.as_deref(), held_label, out);
    let hint_list = hints(cfg, model);
    widgets::with_footer_emphasized(
        ui,
        &hint_list,
        |ui| {
            let body = ui.max_rect();
            let inner = Rect::from_min_max(
                pos2(body.left() + m::PAD_X, body.top() + m::PAD_TOP),
                pos2(body.right() - m::PAD_X, body.bottom() - m::PAD_BOTTOM),
            );
            let plan = choose(ui.ctx(), cfg, model, inner.height());
            ui.ctx()
                .data_mut(|d| d.insert_temp(compression_id(), plan.level));
            let mut ui = ui.new_child(
                UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::top_down(Align::Min)),
            );
            ui.spacing_mut().item_spacing = vec2(space::S, 0.0);
            source_card(&mut ui, cfg, model, &plan, out);
            ui.add_space(m::GAP);
            if plan.glossary_line {
                glossary_line(&mut ui, &model.glossary_hits);
                ui.add_space(m::GAP);
            }
            destination_row(&mut ui, cfg, model, &plan, out);
            ui.add_space(m::GAP);
            slot_list(&mut ui, cfg, model, &plan, focus_target, focused_slot, out);
        },
        |_| {},
    );
}

/// Elided single-paragraph galley.
fn elided(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap = TextWrapping {
        max_width: width.max(1.0),
        max_rows: rows.max(1),
        break_anywhere: rows == 1,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

fn source_card(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    plan: &Plan,
    out: &mut Option<PromptOutcome>,
) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), plan.card), Sense::hover());
    ui.painter().rect(
        rect,
        RADIUS_CARD,
        p.surface_2,
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(m::CARD_PAD);
    let meta_size = vec2(inner.width(), card_meta(plan.screen.is_some()));
    let meta = Rect::from_min_size(inner.min, meta_size);
    // Meta row: kind · language · count … warnings.
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(meta)
            .layout(Layout::left_to_right(Align::Center)),
    );
    row.spacing_mut().item_spacing.x = space::S;
    row.add(
        egui::Label::new(text::caption_strong(model.source_kind.label()).color(p.ink_2))
            .selectable(false),
    );
    if let Some(lang) = &model.detected_lang {
        widgets::pill(&mut row, Tone::Neutral, &lang.to_uppercase());
    }
    let chars = model.clipboard_text.chars().count();
    row.add(
        egui::Label::new(text::caption(format!("{chars} chars")).color(p.ink_3)).selectable(false),
    );
    let fits = |row: &Ui, pill: &str| widgets::pill_width(row, pill) <= row.available_width();
    row.with_layout(Layout::right_to_left(Align::Center), |row| {
        if plan.screen.is_some()
            && widgets::pill_button(row, Tone::Neutral, screen_text::EDIT).clicked()
        {
            *out = Some(PromptOutcome::EditSource);
        }
        if should_warn_large_paste(&model.clipboard_text, cfg) {
            const LARGE: &str = "Large — you'll confirm first";
            if fits(row, LARGE) {
                widgets::pill(row, Tone::Warn, LARGE);
            } else {
                widgets::pill(row, Tone::Warn, "Large").on_hover_text(LARGE);
            }
        }
        if !model.glossary_hits.is_empty() && !plan.glossary_line {
            let label = format!("Glossary {}", model.glossary_hits.len());
            if fits(row, &label) {
                widgets::pill(row, Tone::Neutral, &label)
                    .on_hover_text(glossary_summary(&model.glossary_hits));
            }
        }
    });
    let top = meta.bottom() + m::CARD_META_GAP;
    let area = Rect::from_min_max(pos2(inner.left(), top), inner.max);
    if let Some(rows) = &plan.screen {
        screen_text::draw_rows(ui, area, model, rows);
    }
    if plan.preview_lines > 0 {
        let flat = preview_flat(&model.clipboard_text);
        let galley = elided(
            ui,
            &flat,
            FontId::proportional(size::BODY),
            p.ink_2,
            area.width(),
            plan.preview_lines,
        );
        // Center each row in its PREVIEW_LINE slot.
        let row_h = galley.rows.first().map_or(m::PREVIEW_LINE, |r| r.height());
        let y = top + (m::PREVIEW_LINE - row_h).max(0.0) / 2.0;
        ui.painter().galley(pos2(area.left(), y), galley, p.ink_2);
        let resp = ui.interact(area, ui.scope_id().with("preview"), Sense::hover());
        resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &flat));
    }
}

fn glossary_summary(hits: &[GlossaryHit]) -> String {
    let (shown, more) = truncate_chips(hits, MAX_CHIPS);
    let mut s = shown
        .iter()
        .map(|h| format!("{} → {}", h.source, h.target))
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        s.push_str(&format!(" +{more}"));
    }
    s
}

fn glossary_line(ui: &mut Ui, hits: &[GlossaryHit]) {
    let p = theme::palette(ui);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), m::GLOSSARY_LINE), Sense::hover());
    let icon = Rect::from_center_size(pos2(rect.left() + 7.0, rect.center().y), vec2(14.0, 14.0));
    widgets::paint_icon(ui.painter(), Icon::Book, icon, p.ink_3);
    let line = format!("Possible glossary matches: {}", glossary_summary(hits));
    let galley = elided(
        ui,
        &line,
        FontId::proportional(size::SMALL),
        p.ink_3,
        rect.width() - 22.0,
        1,
    );
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(pos2(rect.left() + 22.0, y), galley, p.ink_3);
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &line));
}

fn review_checkbox(
    ui: &mut Ui,
    model: &PromptModel,
    label: &str,
    out: &mut Option<PromptOutcome>,
) -> Response {
    // Holding Shift forces review on for this pick; it never turns it off.
    let shift = ui.input(|i| i.modifiers.shift);
    let mut shown = model.review || shift;
    if shift {
        widgets::kbd(ui, "Shift").on_hover_text("Shift is held: this pick opens Review result");
    } else {
        // The checkbox keeps its id, and with it the focus that Shift+Tab
        // gave it, when Shift is released.
        ui.skip_ahead_auto_ids(1);
    }
    let resp = widgets::checkbox(ui, &mut shown, label)
        .on_hover_text("You see the result after it's sent, before it's copied");
    if resp.clicked() {
        *out = Some(PromptOutcome::SetReview(!model.review));
    }
    resp
}

/// Middle-ellipsize `s` to at most `max_chars` characters.
fn middle_ellipsis(s: &str, max_chars: usize) -> String {
    let n = s.chars().count();
    if n <= max_chars || max_chars < 5 {
        return s.to_owned();
    }
    let keep = max_chars - 1;
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let h: String = s.chars().take(head).collect();
    let t: String = s.chars().skip(n - tail).collect();
    format!("{h}…{t}")
}

fn destination_row(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    plan: &Plan,
    out: &mut Option<PromptOutcome>,
) {
    let p = theme::palette(ui);
    let dest = destination(cfg);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), plan.dest), Sense::hover());
    let review_h = m::DEST_ROW;
    let (text_rect, review_rect) = if plan.stacked_dest {
        (
            Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - review_h)),
            Rect::from_min_max(pos2(rect.left(), rect.bottom() - review_h), rect.max),
        )
    } else {
        (
            Rect::from_min_max(
                rect.min,
                pos2(rect.right() - m::REVIEW_COLUMN, rect.bottom()),
            ),
            Rect::from_min_max(
                pos2(rect.right() - m::REVIEW_COLUMN, rect.top()),
                pos2(rect.right(), rect.top() + review_h),
            ),
        )
    };
    let full = dest_text(&dest);
    if dest.custom {
        // Emphasized: warning glyph, ink text, up to two lines, then a
        // middle ellipsis; full value in tooltip, a11y name and Details.
        let one_line = plan.dest_one_line;
        let max_rows = if one_line { 1 } else { 2 };
        let details_w = if one_line { m::DETAILS_W } else { 0.0 };
        let text_w = text_rect.width() - 22.0 - details_w;
        let mut shown = full.clone();
        let mut max = shown.chars().count();
        loop {
            let g = elided(
                ui,
                &shown,
                FontId::proportional(size::BODY),
                p.ink,
                text_w,
                3,
            );
            if g.rows.len() <= max_rows || max < 12 {
                break;
            }
            max = max * 9 / 10;
            shown = format!(
                "Sends to {}",
                middle_ellipsis(&dest.origin, max.saturating_sub(9))
            );
        }
        let galley = elided(
            ui,
            &shown,
            FontId::proportional(size::BODY),
            p.ink,
            text_w,
            max_rows,
        );
        let rows = galley.rows.len().max(1) as f32;
        let block_h = (rows * m::DEST_LINE + 10.0).max(m::DEST_ROW);
        let block =
            Rect::from_min_size(text_rect.min, vec2(text_rect.width() - details_w, block_h));
        let icon = Rect::from_center_size(
            pos2(block.left() + 8.0, block.top() + block_h / 2.0),
            vec2(15.0, 15.0),
        );
        widgets::paint_icon(ui.painter(), Icon::Warning, icon, p.warn);
        let y = block.center().y - galley.size().y / 2.0;
        ui.painter()
            .galley(pos2(block.left() + 22.0, y), galley, p.ink);
        let resp = ui
            .interact(block, ui.scope_id().with("destination"), Sense::hover())
            .on_hover_text(&full);
        resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &full));
        // Details disclosure (focusable) shows the full origin inline.
        let mut open = details_open(ui.ctx());
        let det_rect = if one_line {
            Rect::from_min_size(
                pos2(block.right(), block.top()),
                vec2(details_w, m::DEST_ROW),
            )
        } else {
            Rect::from_min_size(
                pos2(block.left() + 8.0, block.bottom()),
                vec2(text_rect.width() - 8.0, m::DEST_ROW),
            )
        };
        // Overlay children (not scopes): the row's space is already
        // allocated, and a scope would move the parent cursor back up.
        let mut det_ui = ui.new_child(
            UiBuilder::new()
                .max_rect(det_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let details = widgets::button(
            &mut det_ui,
            widgets::Kind::Ghost,
            "Details",
            Some(if open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            }),
        )
        .on_hover_text("Show the full destination origin");
        if details.clicked() {
            open = !open;
            ui.ctx().data_mut(|d| d.insert_temp(details_id(), open));
        }
        widgets::mark_disclosure(ui.ctx(), details.id, open);
        if open {
            let area = Rect::from_min_max(
                pos2(
                    text_rect.left() + 22.0,
                    det_rect.bottom().max(block.bottom()),
                ),
                pos2(rect.right(), rect.bottom()),
            );
            let g = ui.painter().layout(
                dest.origin.clone(),
                FontId::monospace(size::MONO),
                p.ink_2,
                area.width(),
            );
            ui.painter().galley(area.min, g, p.ink_2);
        }
    } else {
        let galley = elided(
            ui,
            &full,
            FontId::proportional(size::SMALL),
            p.ink_3,
            text_rect.width(),
            1,
        );
        let y = text_rect.top() + (m::DEST_ROW - galley.size().y) / 2.0;
        ui.painter()
            .galley(pos2(text_rect.left(), y), galley, p.ink_3);
        let resp = ui
            .interact(
                Rect::from_min_size(text_rect.min, vec2(text_rect.width(), m::DEST_ROW)),
                ui.scope_id().with("destination"),
                Sense::hover(),
            )
            .on_hover_text(&full);
        resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &full));
    }
    let layout = if plan.stacked_dest {
        Layout::left_to_right(Align::Center)
    } else {
        Layout::right_to_left(Align::Center)
    };
    let mut review_ui = ui.new_child(UiBuilder::new().max_rect(review_rect).layout(layout));
    review_ui.spacing_mut().item_spacing.x = space::S;
    review_checkbox(&mut review_ui, model, "Review before copying", out);
}

fn group_header(ui: &mut Ui, title: &str) {
    let p = theme::palette(ui);
    let (rect, resp) =
        ui.allocate_exact_size(vec2(ui.available_width(), m::GROUP_HEADER), Sense::hover());
    let font = theme::strong_font(ui.ctx(), size::CAPTION);
    ui.painter().text(
        pos2(rect.left() + 8.0, rect.bottom() - 5.0),
        Align2::LEFT_BOTTOM,
        title,
        font,
        p.ink_3,
    );
    let name = title.to_owned();
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &name));
}

#[allow(clippy::too_many_arguments)]
fn slot_list(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    plan: &Plan,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
    out: &mut Option<PromptOutcome>,
) {
    if focus_target.is_some() {
        // Fresh summon: scroll the target into view even if it's the
        // slot we last scrolled to.
        ui.ctx().data_mut(|d| d.remove::<u8>(scrolled_to_id()));
    }
    let max_h = ui.available_height();
    egui::ScrollArea::vertical()
        .id_salt("clipt9n.picker.slots")
        .max_height(max_h)
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (gi, (title, range)) in [("Translate to", 1u8..=5), ("Transform", 6..=8)]
                .into_iter()
                .enumerate()
            {
                if plan.groups {
                    group_header(ui, title);
                } else if gi > 0 {
                    ui.add_space(m::GROUP_GAP);
                }
                for n in range {
                    let slot = SLOTS[(n - 1) as usize];
                    let (label, trailing) = slot_strings(slot, cfg);
                    let code = (slot.kind == SlotKind::Lang).then_some(trailing);
                    if slot_row(
                        ui,
                        SlotRow {
                            n,
                            label,
                            code,
                            chevron: slot.kind == SlotKind::Custom,
                            is_last: model.last_slot == Some(n),
                            height: plan.row,
                        },
                        focus_target == Some(n),
                        focused_slot,
                    ) {
                        *out = Some(PromptOutcome::Pick(n));
                    }
                }
            }
        });
    if focused_slot.is_none() {
        ui.ctx().data_mut(|d| d.remove::<u8>(scrolled_to_id()));
    }
}

struct SlotRow<'a> {
    n: u8,
    label: &'a str,
    code: Option<&'a str>,
    chevron: bool,
    is_last: bool,
    height: f32,
}

/// One action row: number cap, label, `Last used` pill, muted language
/// code (dropped first when narrow, then the pill; the label truncates
/// last). The row is a single focusable button named by its label.
fn slot_row(
    ui: &mut Ui,
    row: SlotRow<'_>,
    should_focus: bool,
    focused_slot: &mut Option<u8>,
) -> bool {
    let p = theme::palette(ui);
    // A fixed id per slot: focus survives compression changes (group
    // headers appearing or not) and scrolling.
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row.height));
    let resp = ui.interact(
        rect,
        Id::unique("clipt9n.picker.slot").with(row.n),
        Sense::click(),
    );
    if should_focus {
        resp.request_focus();
    }
    let focused = resp.has_focus();
    if focused {
        *focused_slot = Some(row.n);
    }
    // Scroll once per focus change: re-requesting every frame never
    // settles at fractional zoom (sub-pixel deltas keep the scroll
    // animation alive). `gained_focus` misses arrow-key moves, which
    // land between frames, so the last scrolled-to slot is remembered.
    if focused {
        let key = scrolled_to_id();
        let prev = ui.ctx().data(|d| d.get_temp::<u8>(key));
        if prev != Some(row.n) {
            resp.scroll_to_me(None);
            ui.ctx().data_mut(|d| d.insert_temp(key, row.n));
        }
    }
    let hovered = resp.hovered();
    let rect = resp.rect;

    // Never gate id-allocating calls on visibility: the rows' ids come
    // from the parent's auto-id counter, and a skipped `new_child` would
    // shift them mid-scroll and drop keyboard focus.
    let fill = if focused {
        Palette::over(p.accent_soft, p.surface)
    } else if hovered {
        p.surface_3
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, RADIUS_CONTROL, fill);
    if focused {
        // The focus ring, drawn inside the row so the list's clip rect
        // can never cut it off.
        ui.painter().rect_stroke(
            rect,
            RADIUS_CONTROL,
            Stroke::new(2.0, p.accent_text),
            StrokeKind::Inside,
        );
    }

    // Number cap.
    let cap = Rect::from_center_size(
        pos2(rect.left() + 8.0 + 10.0, rect.center().y),
        vec2(20.0, 20.0),
    );
    ui.painter().rect(
        cap,
        4,
        if focused { p.surface } else { p.surface_3 },
        Stroke::new(1.0, p.border_soft),
        StrokeKind::Inside,
    );
    ui.painter().text(
        cap.center(),
        Align2::CENTER_CENTER,
        row.n.to_string(),
        FontId::monospace(size::SMALL),
        p.ink_2,
    );

    // Right side, measured so the drop order is code → pill → truncate.
    let label_left = cap.right() + 10.0;
    let mut right = rect.right() - 10.0;
    let label_w = ui
        .painter()
        .layout_no_wrap(
            row.label.to_owned(),
            FontId::proportional(size::BODY),
            p.ink,
        )
        .size()
        .x;
    let pill_font = theme::strong_font(ui.ctx(), size::CAPTION);
    let pill_g = ui
        .painter()
        .layout_no_wrap("Last used".into(), pill_font, p.accent_text);
    let pill_w = pill_g.size().x + 2.0 * space::S;
    let code_g = row.code.map(|c| {
        ui.painter()
            .layout_no_wrap(c.to_owned(), FontId::monospace(size::SMALL), p.ink_3)
    });
    let code_w = code_g.as_ref().map_or(0.0, |g| g.size().x);
    if row.chevron {
        let r = Rect::from_center_size(pos2(right - 7.0, rect.center().y), vec2(14.0, 14.0));
        widgets::paint_icon(ui.painter(), Icon::ChevronRight, r, p.ink_3);
        right -= 14.0 + space::S;
    }
    let gap = space::S;
    let avail = right - label_left;
    let need = |code: bool, pill: bool| {
        label_w + if pill { gap + pill_w } else { 0.0 } + if code { gap + code_w } else { 0.0 }
    };
    let mut show_code = code_g.is_some();
    let mut show_pill = row.is_last;
    if need(show_code, show_pill) > avail {
        show_code = false;
    }
    if need(show_code, show_pill) > avail {
        show_pill = false;
    }
    if let (true, Some(g)) = (show_code, code_g) {
        let pos = pos2(right - g.size().x, rect.center().y - g.size().y / 2.0);
        ui.painter().galley(pos, g, p.ink_3);
        right -= code_w + gap;
    }
    if show_pill {
        // On the focused row (already accent_soft) the pill doubles the
        // tint so it still reads as a pill.
        let base = if focused {
            Palette::over(p.accent_soft, p.surface)
        } else {
            p.surface
        };
        let (bg, fg) = (Palette::over(p.accent_soft, base), p.accent_text);
        let pr = Rect::from_min_size(
            pos2(right - pill_w, rect.center().y - 10.0),
            vec2(pill_w, 20.0),
        );
        ui.painter().rect_filled(pr, 10, bg);
        let pos = pr.center() - pill_g.size() / 2.0;
        ui.painter().galley(pos.round(), pill_g, fg);
        right -= pill_w + gap;
    }

    // Label as a non-selectable child Label: a selectable label's own
    // click sense would win the hit test and eat clicks on the text.
    let label_rect = Rect::from_min_max(
        pos2(label_left, rect.top()),
        pos2(right.max(label_left + 8.0), rect.bottom()),
    );
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(label_rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.add(
        egui::Label::new(text::body(row.label).color(p.ink))
            .selectable(false)
            .truncate(),
    );

    let name = row.label.to_owned();
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &name));
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// Layout for frames under [`metrics::TINY_BELOW`] (in practice a stale
/// frame during an async resize): one destination line with the review
/// checkbox (and a compact held control), the slot list, one hint line.
fn draw_tiny(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    held_label: Option<&str>,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
    out: &mut Option<PromptOutcome>,
) {
    let p = theme::palette(ui);
    let full = ui.max_rect();
    let inner = full.shrink2(vec2(space::M, space::XS));
    let top = Rect::from_min_size(inner.min, vec2(inner.width(), m::TINY_LINE));
    let hint = Rect::from_min_max(pos2(inner.left(), inner.bottom() - m::TINY_LINE), inner.max);
    let mut list_top = top.bottom();
    if model.source_kind == SourceKind::Screen {
        let area = Rect::from_min_size(
            pos2(inner.left(), list_top),
            vec2(inner.width(), m::PREVIEW_LINE),
        );
        screen_text::draw_rows(ui, area, model, &CardRows::ONE);
        list_top = area.bottom();
    }
    let list = Rect::from_min_max(
        pos2(inner.left(), list_top),
        pos2(inner.right(), hint.top()),
    );

    // Destination line: right part first (review, held), the origin gets
    // what's left.
    let right_w = ui
        .scope_builder(
            UiBuilder::new()
                .max_rect(top)
                .layout(Layout::right_to_left(Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = space::S;
                held_control(ui, held_label, out);
                review_checkbox(ui, model, "Review", out);
                ui.min_rect().width()
            },
        )
        .inner;
    let dest = destination(cfg);
    let full_text = dest_text(&dest);
    let g = elided(
        ui,
        &full_text,
        FontId::proportional(size::SMALL),
        if dest.custom { p.ink } else { p.ink_3 },
        (top.width() - right_w - space::S).max(20.0),
        1,
    );
    let y = top.center().y - g.size().y / 2.0;
    ui.painter().galley(pos2(top.left(), y), g, p.ink_3);
    ui.interact(
        top.with_max_x(top.right() - right_w),
        ui.scope_id().with("destination"),
        Sense::hover(),
    )
    .on_hover_text(&full_text)
    .widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &full_text));

    let plan = Plan {
        groups: false,
        ..plan(ui.ctx(), cfg, model, Compression::Scroll)
    };
    let mut list_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(list)
            .layout(Layout::top_down(Align::Min)),
    );
    list_ui.shrink_clip_rect(list);
    slot_list(
        &mut list_ui,
        cfg,
        model,
        &plan,
        focus_target,
        focused_slot,
        out,
    );

    ui.scope_builder(
        UiBuilder::new()
            .max_rect(hint)
            .layout(Layout::left_to_right(Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if let Some(caution) = model.caution {
                ui.add(egui::Label::new(text::small(caution.text())).selectable(false));
                return;
            }
            widgets::kbd(ui, "Up");
            widgets::kbd(ui, "Down");
            ui.add(egui::Label::new(text::small("more").color(p.ink_3)).selectable(false));
            ui.add_space(space::S);
            widgets::kbd(ui, "Esc");
            ui.add(egui::Label::new(text::small("close").color(p.ink_3)).selectable(false));
        },
    );
}

/// Truncate text to ~110 chars with an ellipsis.
pub fn preview_text(text: &str) -> String {
    if text.chars().count() <= 110 {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(110).collect();
        out.push('…');
        out
    }
}

/// True when the source exceeds the size-confirm threshold (the same
/// threshold that gates the size-confirm window).
pub fn should_warn_large_paste(text: &str, cfg: &Config) -> bool {
    text.chars().count() > cfg.ui.confirm_size_threshold
}

/// Cap the glossary list at `max` items; return the visible slice and
/// the overflow count ("+N").
pub fn truncate_chips(hits: &[GlossaryHit], max: usize) -> (&[GlossaryHit], usize) {
    if hits.len() <= max {
        (hits, 0)
    } else {
        (&hits[..max], hits.len() - max)
    }
}

/// Glossary matches named before "+N".
const MAX_CHIPS: usize = 3;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_control_renders_on_the_empty_picker_and_opens_held_work() {
        use egui_kittest::kittest::Queryable;
        let out = std::sync::Arc::new(std::sync::Mutex::new(None));
        let out2 = std::sync::Arc::clone(&out);
        let cfg = Config::default();
        let model = PromptModel::default();
        let mut harness = egui_kittest::Harness::builder()
            .allow_missing_glyphs()
            .build_ui(move |ui| {
                if let Some(o) =
                    draw_with_held(ui, &cfg, &model, Some("Result ready"), None, &mut None)
                {
                    *out2.lock().unwrap() = Some(o);
                }
            });
        harness.run();
        harness.get_by_label("Nothing to translate");
        harness.get_by_label("Result ready").click();
        harness.run();
        assert_eq!(*out.lock().unwrap(), Some(PromptOutcome::OpenHeld));
    }

    #[test]
    fn preview_under_limit_returns_unchanged() {
        let s = "hello world";
        assert_eq!(preview_text(s), s);
    }

    #[test]
    fn preview_over_limit_truncates_with_ellipsis() {
        let s = "x".repeat(200);
        let p = preview_text(&s);
        assert_eq!(p.chars().count(), 111);
        assert!(p.ends_with('…'));
    }

    #[test]
    fn slot_strings_for_slot_1_uses_config_label() {
        let cfg = Config::default();
        let (label, code) = slot_strings(SLOTS[0], &cfg);
        assert_eq!(label, "English");
        assert_eq!(code, "en");
    }

    #[test]
    fn slot_strings_for_slot_6_returns_fix_grammar_tag() {
        let cfg = Config::default();
        let (label, tag) = slot_strings(SLOTS[5], &cfg);
        assert_eq!(label, "Fix grammar");
        assert_eq!(tag, "conservative");
    }

    #[test]
    fn slot_strings_unchanged_when_show_preview_false() {
        let mut cfg = Config::default();
        cfg.ui.show_preview = false;
        let (label, code) = slot_strings(SLOTS[0], &cfg);
        assert_eq!(label, "English");
        assert_eq!(code, "en");
    }

    #[test]
    fn large_paste_threshold_uses_config_value() {
        let mut cfg = Config::default();
        cfg.ui.confirm_size_threshold = 100;
        assert!(should_warn_large_paste("x".repeat(101).as_str(), &cfg));
        assert!(!should_warn_large_paste("x".repeat(99).as_str(), &cfg));
        assert!(!should_warn_large_paste("x".repeat(100).as_str(), &cfg));
    }

    #[test]
    fn truncate_chips_returns_all_when_under_limit() {
        let hits = vec![
            GlossaryHit {
                source: "A".into(),
                target: "A".into(),
            },
            GlossaryHit {
                source: "B".into(),
                target: "B".into(),
            },
        ];
        let (visible, more) = truncate_chips(&hits, 5);
        assert_eq!(visible.len(), 2);
        assert_eq!(more, 0);
    }

    #[test]
    fn truncate_chips_caps_at_max_and_returns_overflow_count() {
        let hits: Vec<GlossaryHit> = (0..8)
            .map(|i| GlossaryHit {
                source: format!("s{i}"),
                target: format!("t{i}"),
            })
            .collect();
        let (visible, more) = truncate_chips(&hits, 5);
        assert_eq!(visible.len(), 5);
        assert_eq!(more, 3);
    }

    #[test]
    fn glossary_summary_names_three_then_counts() {
        let hits: Vec<GlossaryHit> = (0..5)
            .map(|i| GlossaryHit {
                source: format!("s{i}"),
                target: format!("t{i}"),
            })
            .collect();
        assert_eq!(glossary_summary(&hits), "s0 → t0, s1 → t1, s2 → t2 +2");
    }

    #[test]
    fn middle_ellipsis_keeps_both_ends() {
        assert_eq!(middle_ellipsis("abcdefghij", 20), "abcdefghij");
        let s = middle_ellipsis("translate.internal.example.com:8443", 15);
        assert_eq!(s.chars().count(), 15);
        assert!(s.starts_with("transla") && s.ends_with(":8443"), "{s}");
    }

    #[test]
    fn default_origin_is_not_custom_and_other_origins_are() {
        let cfg = Config::default();
        let d = destination(&cfg);
        assert_eq!(d.origin, "api.anthropic.com");
        assert!(!d.custom);
        let mut cfg = Config::default();
        cfg.provider.base_url = "https://llm.corp.example:8443/v1".into();
        let d = destination(&cfg);
        assert_eq!(d.origin, "https://llm.corp.example:8443");
        assert!(d.custom);
        // Same host and port, other scheme: told apart.
        let mut cfg = Config::default();
        cfg.provider.kind = "ollama".into();
        cfg.provider.base_url = "http://localhost:11434/v1".into();
        assert_eq!(destination(&cfg).origin, "localhost:11434");
        cfg.provider.base_url = "https://localhost:11434/v1".into();
        assert_eq!(destination(&cfg).origin, "https://localhost:11434");
    }

    #[test]
    fn source_kind_labels() {
        assert_eq!(SourceKind::Clipboard.label(), "Clipboard");
        assert_eq!(SourceKind::Selection.label(), "Selected text");
        assert_eq!(SourceKind::LastHighlighted.label(), "Last highlighted text");
        assert_eq!(SourceKind::Screen.label(), "Screen text");
    }
}

#[cfg(test)]
mod layout_tests {
    //! Geometry contract (§4.1): natural size renders uncompressed; at
    //! ≥ 480 pt every row is visible without scrolling; below that the
    //! destination/review row and hints stay put and every row is
    //! keyboard-reachable; the tiny layout at 176 pt keeps its parts.
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::kittest::{by, Queryable};
    use egui_kittest::Harness;
    use std::sync::{Arc, Mutex};

    const SOURCE: &str = "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist. \
        Danke und viele Grüße aus Berlin! Wir sehen uns am Donnerstag im Büro.";
    const CUSTOM_URL: &str =
        "https://llm-gateway.platform.internal.example-corporation.com:8443/anthropic/v1";

    #[derive(Debug, Clone, Copy)]
    struct Case {
        compact: bool,
        zoom: f32,
        glossary: bool,
        held: bool,
        custom: bool,
    }

    fn cases() -> Vec<Case> {
        let mut v = Vec::new();
        for compact in [false, true] {
            for zoom in [1.0, 1.25] {
                for glossary in [false, true] {
                    for held in [false, true] {
                        for custom in [false, true] {
                            v.push(Case {
                                compact,
                                zoom,
                                glossary,
                                held,
                                custom,
                            });
                        }
                    }
                }
            }
        }
        v
    }

    fn setup(c: Case) -> (Config, PromptModel) {
        let mut cfg = Config::default();
        if c.compact {
            cfg.ui.density = "compact".into();
        }
        if c.custom {
            cfg.provider.base_url = CUSTOM_URL.into();
        }
        let glossary_hits = if c.glossary {
            [
                ("Rechnung", "invoice"),
                ("Berlin", "Berlin"),
                ("Büro", "office"),
                ("Donnerstag", "Thursday"),
            ]
            .iter()
            .map(|(s, t)| GlossaryHit {
                source: (*s).into(),
                target: (*t).into(),
            })
            .collect()
        } else {
            vec![]
        };
        let model = PromptModel {
            clipboard_text: SOURCE.into(),
            detected_lang: Some("de".into()),
            last_slot: Some(1),
            glossary_hits,
            ..Default::default()
        };
        (cfg, model)
    }

    fn measuring_ctx() -> egui::Context {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        ctx
    }

    struct Shared {
        focused: Option<u8>,
        first: bool,
    }

    fn harness(
        c: Case,
        cfg: Config,
        model: PromptModel,
        size: egui::Vec2,
    ) -> (Harness<'static>, Arc<Mutex<Shared>>) {
        let shared = Arc::new(Mutex::new(Shared {
            focused: None,
            first: true,
        }));
        let s2 = Arc::clone(&shared);
        let held = c.held.then_some("Held (2)");
        let zoom = c.zoom;
        let mut h = Harness::builder()
            .with_size(size)
            .with_context_setup(move |ctx| {
                theme::install(ctx);
                ctx.set_zoom_factor(zoom);
            })
            .build_ui(move |ui| {
                // The whole window, as the app draws it (no harness margin).
                let rect = ui.ctx().content_rect();
                let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
                child.set_clip_rect(rect);
                let mut s = s2.lock().unwrap();
                let target = if s.first { Some(1) } else { None };
                s.first = false;
                let mut focused = None;
                let _ = draw_with_held(&mut child, &cfg, &model, held, target, &mut focused);
                s.focused = focused;
            });
        h.set_size(size);
        for _ in 0..3 {
            h.run();
        }
        (h, shared)
    }

    fn row(h: &Harness<'_>, label: &str) -> Rect {
        h.get(by().role(Role::Button).label(label)).rect()
    }

    const SLOTS: [&str; 8] = [
        "English",
        "Deutsch",
        "Deutsch (formell)",
        "Türkçe",
        "Türkçe (resmî)",
        "Fix grammar",
        "Rewrite",
        "Custom…",
    ];

    fn inside(r: Rect, top: f32, bottom: f32, what: &str, c: Case) {
        assert!(
            r.top() >= top - 0.5 && r.bottom() <= bottom + 0.5,
            "{what} {r:?} outside [{top}, {bottom}] for {c:?}"
        );
    }

    /// Fixed parts every non-tiny picker keeps visible.
    fn assert_pinned(h: &Harness<'_>, c: Case, size: egui::Vec2) {
        let footer_top = size.y - widgets::footer_height(&h.ctx);
        let review = h
            .get(by().role(Role::CheckBox).label("Review before copying"))
            .rect();
        inside(
            review,
            widgets::HEADER_HEIGHT,
            footer_top,
            "review checkbox",
            c,
        );
        assert!(review.right() <= size.x + 0.5, "review clipped {c:?}");
        if c.custom {
            inside(
                row(h, "Details"),
                widgets::HEADER_HEIGHT,
                footer_top,
                "Details",
                c,
            );
        }
        if c.held {
            inside(row(h, "Held (2)"), 0.0, widgets::HEADER_HEIGHT, "held", c);
        }
        let hint = h.get_by_label("send now").rect();
        inside(hint, footer_top, size.y, "send hint", c);
    }

    #[test]
    fn natural_size_renders_uncompressed() {
        let mctx = measuring_ctx();
        for c in cases() {
            let (cfg, model) = setup(c);
            let size = picker_size(&mctx, &cfg, &model);
            assert_eq!(size.x, if c.compact { 460.0 } else { 520.0 });
            let (h, _) = harness(c, cfg, model, size);
            assert_eq!(last_compression(&h.ctx), Some(Compression::Full), "{c:?}");
            let body_bottom = size.y - widgets::footer_height(&h.ctx) - m::PAD_BOTTOM;
            let last = row(&h, "Custom…");
            assert!(
                (last.bottom() - body_bottom).abs() <= 1.0,
                "last row ends at {} but the body at {body_bottom} for {c:?}",
                last.bottom()
            );
            for s in SLOTS {
                inside(row(&h, s), widgets::HEADER_HEIGHT, body_bottom, s, c);
            }
            assert_pinned(&h, c, size);
            if c.glossary {
                h.get_by_label(
                    "Possible glossary matches: Rechnung → invoice, Berlin → Berlin, Büro → office +1",
                );
            }
        }
    }

    #[test]
    fn at_480_all_rows_are_visible_without_scrolling() {
        for c in cases() {
            let (cfg, model) = setup(c);
            let size = vec2(picker_width(&cfg), 480.0);
            let (h, _) = harness(c, cfg, model, size);
            assert_ne!(last_compression(&h.ctx), Some(Compression::Scroll), "{c:?}");
            let footer_top = size.y - widgets::footer_height(&h.ctx);
            for s in SLOTS {
                inside(row(&h, s), widgets::HEADER_HEIGHT, footer_top, s, c);
            }
            assert_pinned(&h, c, size);
        }
    }

    #[test]
    fn short_window_scrolls_rows_into_view() {
        for c in cases() {
            let (cfg, model) = setup(c);
            let size = vec2(picker_width(&cfg), 300.0);
            let (mut h, shared) = harness(c, cfg, model, size);
            assert_eq!(last_compression(&h.ctx), Some(Compression::Scroll), "{c:?}");
            assert_pinned(&h, c, size);
            let footer_top = size.y - widgets::footer_height(&h.ctx);
            assert_eq!(shared.lock().unwrap().focused, Some(1), "{c:?}");
            for (i, s) in SLOTS.iter().enumerate().skip(1) {
                h.key_press(egui::Key::ArrowDown);
                for _ in 0..8 {
                    h.run();
                }
                assert_eq!(shared.lock().unwrap().focused, Some(i as u8 + 1), "{c:?}");
                // The focused row (and its ring) lies inside the list's
                // visible part, above the footer.
                inside(row(&h, s), widgets::HEADER_HEIGHT, footer_top, s, c);
                assert_pinned(&h, c, size);
            }
        }
    }

    #[test]
    fn tiny_layout_keeps_destination_review_focus_and_hints() {
        for c in cases() {
            let (cfg, model) = setup(c);
            let size = vec2(picker_width(&cfg), 176.0);
            let (h, shared) = harness(c, cfg, model, size);
            assert_eq!(shared.lock().unwrap().focused, Some(1), "{c:?}");
            let dest = h.get_by_label(&dest_text(&destination(&setup(c).0))).rect();
            inside(dest, 0.0, size.y, "destination", c);
            let review = h.get(by().role(Role::CheckBox).label("Review")).rect();
            inside(review, 0.0, size.y, "review", c);
            assert!(review.right() <= size.x + 0.5, "review clipped {c:?}");
            inside(
                row(&h, "English"),
                0.0,
                size.y - m::TINY_LINE,
                "focused row",
                c,
            );
            inside(h.get_by_label("more").rect(), 0.0, size.y, "hint", c);
            if c.held {
                inside(row(&h, "Held (2)"), 0.0, size.y, "held", c);
            }
        }
    }
}
