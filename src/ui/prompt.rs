//! The hotkey-summoned picker (design plan §4.1). The view is a pure
//! function of `PromptModel` + `Config`; every effect (sending, opening
//! held work, remembering the review choice) is returned as a
//! [`PromptOutcome`] for the app to apply.
//!
//! Layout, top to bottom: header (brand, `Held (N)` control) · source
//! card · glossary line · destination / review row · with more than nine
//! actions the search field and a line about it · the actions, grouped by
//! kind · footer hints. All section heights come from [`metrics`],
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

use std::borrow::Cow;
use std::ops::Range;

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    pos2, vec2, Align, Align2, Color32, FontId, Id, Layout, Rect, Response, Sense, Stroke,
    StrokeKind, TextFormat, Ui, UiBuilder, WidgetInfo,
};

use crate::actions::PickerRow;
use crate::config::Config;
use crate::screen_text::{ScreenAction, ScreenProblem};
use crate::ui::memory::earlier_corrections;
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
    /// Maybe only the line of the caret.
    MaybeUnselected,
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
            SourceKind::MaybeUnselected => "Maybe nothing is selected",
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
    /// The user's actions in their order; rows are numbered from 1.
    /// Empty stands for the eight standard ones.
    pub actions: Vec<PickerRow>,
    /// Number of the row whose action was *sent* last (`Last used`).
    pub last_slot: Option<u8>,
    /// Glossary entries whose source term occurs in the text
    /// (pair-agnostic preview; the translator applies pair scoping).
    pub glossary_hits: Vec<GlossaryHit>,
    /// Entries of the memory that the marks on the rows stand for.
    pub marked: Vec<i64>,
    /// Whether they are used for this text. `None`: there are none.
    pub earlier: Option<bool>,
    /// More of them may be found.
    pub is_looking: bool,
    /// Clipboard or selected text.
    pub source_kind: SourceKind,
    /// "Review before copying" — remembered for the session, default off.
    pub review: bool,
    /// Info banner above the picker (e.g. why selection capture was
    /// skipped). `None` on a normal summon.
    pub notice: Option<String>,
    /// What is wrong with the file of actions; shown while there is no
    /// `notice`.
    pub list_notice: Option<String>,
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
    /// Say that this command can have a shortcut. Gives way to a note.
    pub screen_hint: bool,
    /// The user has changed the screen text: from now on it is their work.
    pub source_edited: bool,
    /// The keys don't do what they always do.
    pub caution: Option<Caution>,
}

/// What the keys do in a picker that opened by itself while the user was
/// typing for another app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caution {
    /// Nothing but moving the selection, and what was typed did nothing.
    Ignored,
    /// The same, but the search field has taken what was typed, or another app.
    Choose,
    /// Enter works, the digits don't.
    OnlyEnter,
}

impl Caution {
    /// The line at the top. The hints at the bottom say the rest.
    pub fn text(self) -> Option<&'static str> {
        match self {
            Caution::Ignored => Some("Typing was ignored. Choose with ↑ ↓ or the mouse."),
            Caution::Choose => Some("Choose with ↑ ↓ or the mouse."),
            Caution::OnlyEnter => None,
        }
    }
}

impl PromptModel {
    /// There is a text to send, and it is what the picker shows.
    pub fn is_armed(&self) -> bool {
        !self.clipboard_text.is_empty() && self.screen_problem.is_none()
    }

    /// Whether corrections go along with any row.
    pub fn has_examples(&self) -> bool {
        self.actions.iter().any(|row| !row.examples.is_empty())
    }

    /// Whether a row uses something from the memory.
    fn has_marks(&self) -> bool {
        self.has_examples() || self.actions.iter().any(|row| row.saved)
    }
}

/// What the user did in the picker this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptOutcome {
    /// Row clicked / activated, by its number in the list.
    Pick(u8),
    /// Esc.
    Cancel,
    /// The `Held (N)` / "Result ready" control.
    OpenHeld,
    /// Whether to use what the memory has for this text.
    UseEarlier(bool),
    /// Show it in the memory's window.
    ShowEarlier,
    /// The "Review before copying" checkbox was toggled to this value.
    SetReview(bool),
    /// **Use clipboard text** on the empty fallback picker: load the
    /// clipboard's plain text as the source.
    UseClipboard,
    /// A button about reading text from the screen.
    Screen(ScreenAction),
    /// **Edit text** in the card of a screen text.
    EditSource,
    /// Esc with something in the search field: back to the whole list.
    ClearSearch,
}

/// The picker's search field, for lists with more actions than digits
/// ([`searchable`]). Kept by the app while the picker is open.
#[derive(Debug, Clone, Default)]
pub struct Search {
    pub query: String,
    /// The rows on screen in order, as indices into the list: the first
    /// nine have the digits. Set by every draw.
    pub shown: Vec<usize>,
    /// The rows, as such indices, that say on screen that corrections go
    /// along. None while [`PromptModel::earlier`] has no room to be declined.
    /// Set by every draw.
    pub announced: Vec<usize>,
    /// The field has the keyboard. Set by every draw.
    pub field_focused: bool,
    /// One-shot: focus the first row.
    pub into_list: bool,
    /// Enter in the field focuses the first match instead of running it.
    pub enter_selects: bool,
    /// The last Enter only selected a row. The next one runs it.
    pub enter_again: bool,
}

impl Search {
    pub fn is_active(&self) -> bool {
        !self.query.trim().is_empty()
    }
}

/// Whether the picker has the search field.
pub fn searchable(model: &PromptModel) -> bool {
    model.actions.len() > m::DIGITS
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

/// The standard actions as rows.
fn standard_rows(cfg: &Config) -> Vec<PickerRow> {
    SLOTS
        .into_iter()
        .zip(crate::actions::STANDARD_IDS)
        .map(|(slot, id)| {
            let (name, tag) = slot_strings(slot, cfg);
            PickerRow {
                id: id.to_owned(),
                name: name.to_owned(),
                tag: tag.to_owned(),
                translate: slot.kind == SlotKind::Lang,
                asks: slot.kind == SlotKind::Custom,
                ..PickerRow::default()
            }
        })
        .collect()
}

/// The rows of one frame, and how they are grouped.
struct List<'a> {
    rows: Cow<'a, [PickerRow]>,
    /// Neighbours of one kind: translations, or anything else.
    runs: Vec<(bool, Range<usize>)>,
    /// The search field and the line below it.
    searchable: bool,
    /// Where a row sends that has no destination of its own.
    origin: String,
}

impl<'a> List<'a> {
    fn new(cfg: &Config, model: &'a PromptModel) -> Self {
        let rows = if model.actions.is_empty() {
            Cow::Owned(standard_rows(cfg))
        } else {
            Cow::Borrowed(model.actions.as_slice())
        };
        let mut runs: Vec<(bool, Range<usize>)> = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            match runs.last_mut() {
                Some((translate, run)) if *translate == row.translate => run.end = i + 1,
                _ => runs.push((row.translate, i..i + 1)),
            }
        }
        Self {
            rows,
            runs,
            searchable: searchable(model),
            origin: destination(cfg).origin,
        }
    }

    /// More headers than this say nothing about the order any more.
    fn grouped(&self) -> bool {
        self.runs.len() <= 3
    }

    /// A row sends somewhere else than the destination row says.
    fn marked(&self) -> bool {
        self.rows.iter().any(|row| row.destination.is_some())
    }

    /// Height of the list; more than [`metrics::MAX_ROWS`] rows scroll.
    fn height(&self, row: f32, headers: bool) -> f32 {
        let rows = self.rows.len().min(m::MAX_ROWS);
        let runs = self.runs.iter().filter(|(_, r)| r.start < rows).count();
        rows as f32 * row
            + if headers {
                runs as f32 * m::GROUP_HEADER
            } else {
                runs.saturating_sub(1) as f32 * self.gap()
            }
    }

    /// Space between two groups without headers.
    fn gap(&self) -> f32 {
        if self.grouped() {
            m::GROUP_GAP
        } else {
            0.0
        }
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
    /// Rows that one digit runs.
    pub const DIGITS: usize = 9;
    /// Gap below the search field, and below the line under it.
    pub const FIND_GAP: f32 = 4.0;
    /// Most rows shown at once; a longer list scrolls.
    pub const MAX_ROWS: usize = 12;
    /// With fewer rows in sight, the line about the memory gives way.
    pub const LEAST_ROWS: f32 = 2.0;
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
    /// The slot list scrolls. If hardly any of it is left, the preview goes,
    /// then the line about the memory.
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
    /// Height of the line about the memory, 0 without one. It goes last:
    /// without it nobody can decline examples, and then none are offered.
    earlier: f32,
    dest: f32,
    stacked_dest: bool,
    dest_one_line: bool,
    groups: bool,
    row: f32,
    /// Search field and the line below it; 0 without them.
    find: f32,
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
            + if self.earlier > 0.0 {
                self.earlier + m::GAP
            } else {
                0.0
            }
            + self.dest
            + m::GAP
            + self.find
            + self.list
    }

    /// Make room for some rows of a list that scrolls in `avail`.
    fn keep_rows(&mut self, avail: f32) {
        let least = (m::LEAST_ROWS * self.row).min(self.list);
        let has_room = |plan: &Self| avail - (plan.content() - plan.list) >= least;
        if self.earlier == 0.0 || has_room(self) {
            return;
        }
        let preview = Self {
            preview_lines: 0,
            card: self.card - m::CARD_META_GAP - m::PREVIEW_LINE,
            ..*self
        };
        if self.preview_lines > 0 && has_room(&preview) {
            *self = preview;
        } else {
            self.earlier = 0.0;
        }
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

/// What follows the destination when rows name another one.
fn dest_suffix(marked: bool) -> &'static str {
    if marked {
        ", or where marked →"
    } else {
        ""
    }
}

/// Text lines a custom destination may take.
fn dest_rows(marked: bool, one_line: bool) -> usize {
    if one_line && !marked {
        1
    } else {
        2
    }
}

/// Height of a default destination of `rows` lines.
fn plain_dest_height(rows: usize) -> f32 {
    if rows > 1 {
        2.0 * m::DEST_LINE + 4.0
    } else {
        m::DEST_ROW
    }
}

/// Height of the destination row at `inner_w`, and whether it stacks.
fn dest_height(
    ctx: &egui::Context,
    dest: &Destination,
    marked: bool,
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
            &format!("{}{}", dest_text(dest), dest_suffix(marked)),
            FontId::proportional(size::BODY),
            text_w,
            dest_rows(marked, one_line),
        );
        (rows as f32 * m::DEST_LINE + 10.0).max(m::DEST_ROW)
    } else if marked {
        plain_dest_height(wrapped_rows(
            ctx,
            &format!("{}{}", dest_text(dest), dest_suffix(true)),
            FontId::proportional(size::SMALL),
            text_w,
            2,
        ))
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

fn plan(
    ctx: &egui::Context,
    cfg: &Config,
    model: &PromptModel,
    list: &List<'_>,
    level: Compression,
) -> Plan {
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
    let (dest, stacked_dest) = dest_height(
        ctx,
        &destination(cfg),
        list.marked(),
        inner_w,
        dest_one_line,
    );
    let flat = level >= Compression::FlatGroups;
    let groups = !flat && list.grouped();
    // Flat groups also tighten rows to the compact height.
    let row = if flat {
        m::ROW_COMPACT
    } else {
        row_height(cfg)
    };
    Plan {
        level,
        preview_lines,
        screen,
        card,
        glossary_line: level == Compression::Full
            && !model.glossary_hits.is_empty()
            && model.earlier.is_none(),
        earlier: if model.earlier.is_some() {
            theme::control_height(ctx)
        } else {
            0.0
        },
        dest,
        stacked_dest,
        dest_one_line,
        groups,
        row,
        find: if list.searchable {
            theme::control_height(ctx) + row + 2.0 * m::FIND_GAP
        } else {
            0.0
        },
        list: list.height(row, groups),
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
    let list = List::new(cfg, model);
    let body = plan(ctx, cfg, model, &list, Compression::Full).content();
    let h =
        widgets::HEADER_HEIGHT + m::PAD_TOP + body + m::PAD_BOTTOM + widgets::footer_height(ctx);
    // A list of one or two actions still gets the whole layout.
    vec2(w, h.ceil().max(m::TINY_BELOW))
}

/// Pick the least compression that fits `avail` body height.
fn choose(
    ctx: &egui::Context,
    cfg: &Config,
    model: &PromptModel,
    list: &List<'_>,
    avail: f32,
) -> Plan {
    for level in LEVELS {
        let mut p = plan(ctx, cfg, model, list, level);
        if p.content() <= avail + 0.5 {
            return p;
        }
        if level == Compression::Scroll {
            p.keep_rows(avail);
            return p;
        }
    }
    unreachable!("Scroll always fits")
}

/// Draw the picker. Returns what the user did this frame, if anything.
///
/// `focus_target` requests focus on that row this frame (the app passes
/// the last-used one on the first frame after summon). `focused_slot`
/// receives the number of the row that holds keyboard focus.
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
    draw_searching(
        ui,
        cfg,
        model,
        held_label,
        &mut Search::default(),
        focus_target,
        focused_slot,
    )
}

/// [`draw_with_held`] with the state of the search field.
pub fn draw_searching(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    held_label: Option<&str>,
    search: &mut Search,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
) -> Option<PromptOutcome> {
    let mut out = None;
    let had_focus = ui.memory(|mem| mem.has_focus(find_id()));
    widgets::transient_window(ui, |ui| {
        let full = ui.max_rect();
        search.field_focused = false;
        search.shown.clear();
        search.announced.clear();
        if !model.is_armed() {
            draw_empty(ui, cfg, model, held_label, focus_target, &mut out);
        } else if full.height() < m::TINY_BELOW {
            draw_tiny(
                ui,
                cfg,
                model,
                held_label,
                search,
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
                search,
                focus_target,
                focused_slot,
                &mut out,
            );
        }
        // Read again: a row may have taken the focus in this pass.
        search.field_focused = ui.memory(|mem| mem.has_focus(find_id()));
        if search.field_focused != had_focus {
            // The footer was laid out for the other one.
            ui.ctx().request_repaint();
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
    notice: Option<&str>,
    held_label: Option<&str>,
    out: &mut Option<PromptOutcome>,
) {
    let subtitle = notice.is_none().then_some("Choose an action");
    widgets::header(ui, "clipt9n", subtitle, |ui| {
        held_control(ui, held_label, out);
        if let Some(notice) = notice {
            header_notice(ui, notice);
        }
    });
}

/// A sentence in place of the header's subtitle, in up to two lines.
/// Screen readers announce it when it appears or changes.
fn header_notice(ui: &mut Ui, notice: &str) {
    let p = theme::palette(ui);
    let area = ui.available_rect_before_wrap();
    let galley = elided(
        ui,
        notice,
        FontId::proportional(size::SMALL),
        p.ink_2,
        area.width(),
        2,
    );
    let pos = pos2(area.left(), area.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos.round(), galley, p.ink_2);
    // Pointer presses go through to the header, which moves the window.
    let resp = ui.interact(area, ui.scope_id().with("notice"), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Status, true, notice));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_live(egui::accesskit::Live::Polite);
    });
    resp.on_hover_text(notice);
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
    header(ui, model.caution.and_then(Caution::text), held_label, out);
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

/// The row with number `n` in the list, or where the line below the search
/// field repeats it.
fn row_id(place: Place, n: u8) -> Id {
    match place {
        Place::List => Id::unique("clipt9n.picker.slot").with(n),
        Place::Repeated => Id::unique("clipt9n.picker.last_used"),
    }
}

/// Whether the focus is on a row with a saved translation.
fn is_on_saved(ui: &Ui, model: &PromptModel, list: &List<'_>) -> bool {
    let has_focus = |id| ui.memory(|mem| mem.has_focus(id));
    (1..=u8::MAX).zip(list.rows.iter()).any(|(n, row)| {
        let is_repeated = model.last_slot == Some(n);
        row.saved
            && (has_focus(row_id(Place::List, n))
                || is_repeated && has_focus(row_id(Place::Repeated, n)))
    })
}

/// The footer's hints in priority order (it drops from the end when
/// narrow): the chevron on a row that asks already says it opens an editor.
/// `on_saved`: the focus is on a row with a saved translation.
fn hints(
    cfg: &Config,
    model: &PromptModel,
    list: &List<'_>,
    search: &Search,
    in_field: bool,
    on_saved: bool,
) -> Vec<(String, &'static str)> {
    let send = if should_warn_large_paste(&model.clipboard_text, cfg) {
        "send (you'll confirm first)"
    } else {
        "send now"
    };
    let hint = |keys: &str, label: &'static str| (keys.to_owned(), label);
    let searching = list.searchable && search.is_active();
    let shown = if searching {
        crate::actions::find(&list.rows, &search.query)
    } else {
        (0..list.rows.len()).collect()
    };
    let digits = shown.len().min(m::DIGITS);
    if digits == 0 {
        return vec![hint("Esc", "clears the search")];
    }
    let esc = hint(
        "Esc",
        if searching {
            "clears the search"
        } else {
            "close"
        },
    );
    if search.enter_again {
        return vec![hint("Enter", "again to run"), esc];
    }
    if matches!(model.caution, Some(Caution::Ignored | Caution::Choose)) {
        return vec![hint("↑ ↓", "choose"), esc];
    }
    let blocked = |at: usize| list.rows[shown[at]].blocked.is_some();
    // Such a row sends nothing.
    let has_saved = shown.iter().any(|at| list.rows[*at].saved);
    let send = if digits == 1 && blocked(0) {
        "shows why not"
    } else if has_saved {
        "run now"
    } else {
        send
    };
    let asks: Vec<usize> = (1..=digits)
        .filter(|n| list.rows[shown[n - 1]].asks)
        .collect();
    let up_to = |n: usize| match n {
        1 => "1".to_owned(),
        n => format!("1–{n}"),
    };
    let opens_editor = "opens editor";
    // Digits that send come first; a mix of both kinds has no short name.
    let (first, editor) = match asks.as_slice() {
        [] => ((up_to(digits), send), None),
        [n] if *n == digits && digits > 1 => (
            (up_to(digits - 1), send),
            Some((digits.to_string(), opens_editor)),
        ),
        asks if asks.len() == digits => ((up_to(digits), opens_editor), None),
        _ => ((up_to(digits), "run now"), None),
    };
    let mut hints = vec![first];
    if list.searchable && !searching {
        hints.push(hint("Type", "to find"));
    }
    match (in_field, searching) {
        (true, true) if search.enter_selects => hints.push(hint("Enter", "selects the first")),
        (true, true) if blocked(0) => hints.push(hint("Enter", "shows why not")),
        (true, true) => hints.push(hint("Enter", "runs the first")),
        // There is nothing to run for an empty field.
        (true, false) => {}
        // It explains the mark in the row, so nothing may push it out.
        (false, _) if on_saved => {
            hints.insert(1, hint("Enter", "uses your earlier text, sends nothing"));
        }
        (false, _) if has_saved => hints.push(hint("Enter", "runs focused")),
        (false, _) => hints.push(hint("Enter", "sends focused")),
    }
    // While somebody may be typing, only Enter chooses there.
    let review = if model.source_kind == SourceKind::Screen {
        hint("Shift+Enter", "to review")
    } else {
        hint("Shift", "hold to review")
    };
    // Not all of them fit with the search field; the checkbox for a review
    // is in sight.
    hints.extend(if list.searchable {
        [esc, review]
    } else {
        [review, esc]
    });
    if model.caution == Some(Caution::OnlyEnter) {
        hints.remove(0);
    } else {
        hints.extend(editor);
    }
    hints
}

#[allow(clippy::too_many_arguments)]
fn draw_full(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    held_label: Option<&str>,
    search: &mut Search,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
    out: &mut Option<PromptOutcome>,
) {
    // A status (e.g. a rate-limited pick) replaces the subtitle; the
    // notice banner is the empty state's.
    let caution = model.caution.and_then(Caution::text);
    let notice = model.notice.as_deref().or(caution);
    let notice = notice.or(model.list_notice.as_deref());
    header(ui, notice, held_label, out);
    let list = List::new(cfg, model);
    let in_field = ui.memory(|mem| mem.has_focus(find_id()));
    let on_saved = is_on_saved(ui, model, &list);
    let hint_list = hints(cfg, model, &list, search, in_field, on_saved);
    let hint_list: Vec<widgets::Hint<'_>> = hint_list
        .iter()
        .map(|(keys, label)| (keys.as_str(), *label))
        .collect();
    widgets::with_footer_emphasized(
        ui,
        &hint_list,
        |ui| {
            let body = ui.max_rect();
            let inner = Rect::from_min_max(
                pos2(body.left() + m::PAD_X, body.top() + m::PAD_TOP),
                pos2(body.right() - m::PAD_X, body.bottom() - m::PAD_BOTTOM),
            );
            let plan = choose(ui.ctx(), cfg, model, &list, inner.height());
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
            if plan.earlier > 0.0 {
                earlier_line(&mut ui, model, plan.earlier, out);
                ui.add_space(m::GAP);
            }
            destination_row(&mut ui, cfg, model, &list, &plan, out);
            ui.add_space(m::GAP);
            let before = search.query.clone();
            if list.searchable {
                find_field(&mut ui, &list, search, focus_target);
                ui.add_space(m::FIND_GAP);
            }
            let mut rows = Shown::new(&list, search, search.query != before);
            rows.offers_examples = plan.earlier > 0.0;
            if list.searchable {
                line_below(
                    &mut ui,
                    model,
                    &list,
                    &mut rows,
                    &plan,
                    focus_target,
                    focused_slot,
                    out,
                );
                ui.add_space(m::FIND_GAP);
            }
            slot_list(
                &mut ui,
                model,
                &list,
                &mut rows,
                &plan,
                focus_target,
                focused_slot,
                out,
            );
            search.announced = rows.announced;
        },
        |_| {},
    );
    if search.enter_again {
        announce_enter_again(ui);
    }
}

/// Tell screen readers what the footer shows: Enter was heard, but did not
/// run anything.
fn announce_enter_again(ui: &mut Ui) {
    let mut footer = ui.max_rect();
    footer.min.y = footer.max.y - widgets::footer_height(ui.ctx());
    let resp = ui.interact(footer, ui.scope_id().with("enter again"), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Status, true, "Press Enter again to run."));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_live(egui::accesskit::Live::Polite);
    });
}

/// Elided single-paragraph galley.
pub(crate) fn elided(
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

/// Whether to use what the memory has for this text, and what that is.
fn earlier_line(ui: &mut Ui, model: &PromptModel, height: f32, out: &mut Option<PromptOutcome>) {
    let row = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), height));
    let builder = UiBuilder::new()
        .scope_id(Id::unique("clipt9n.picker.earlier"))
        .max_rect(row)
        .layout(Layout::left_to_right(Align::Center));
    ui.scope_builder(builder, |ui| {
        ui.set_min_height(height);
        let mut on = model.earlier == Some(true);
        let tick = widgets::checkbox(ui, &mut on, "Use earlier translations")
            .on_hover_text("For this text only");
        if tick.changed() {
            *out = Some(PromptOutcome::UseEarlier(on));
        }
        if on && !model.has_marks() {
            if !model.is_looking {
                let p = theme::palette(ui);
                let none = text::small("None for this text").color(p.ink_3);
                ui.add(egui::Label::new(none).selectable(false));
            }
        } else if on {
            let show = widgets::button(ui, Kind::Ghost, "Show", None);
            show.widget_info(|| {
                WidgetInfo::labeled(egui::Role::Button, true, "Show earlier translations")
            });
            if show.clicked() {
                *out = Some(PromptOutcome::ShowEarlier);
            }
        }
    });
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
    list: &List<'_>,
    plan: &Plan,
    out: &mut Option<PromptOutcome>,
) {
    let p = theme::palette(ui);
    let dest = destination(cfg);
    let marked = list.marked();
    let suffix = dest_suffix(marked);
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
    let full = format!("{}{suffix}", dest_text(&dest));
    if dest.custom {
        // Emphasized: warning glyph, ink text, up to two lines, then a
        // middle ellipsis; full value in tooltip, a11y name and Details.
        let one_line = plan.dest_one_line;
        let max_rows = dest_rows(marked, one_line);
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
            let origin_max = max.saturating_sub(9 + suffix.chars().count());
            shown = format!(
                "Sends to {}{suffix}",
                middle_ellipsis(&dest.origin, origin_max)
            );
            if origin_max < 12 {
                break;
            }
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
            if marked { 2 } else { 1 },
        );
        let height = plain_dest_height(galley.rows.len());
        let y = text_rect.top() + (height - galley.size().y) / 2.0;
        ui.painter()
            .galley(pos2(text_rect.left(), y), galley, p.ink_3);
        let resp = ui
            .interact(
                Rect::from_min_size(text_rect.min, vec2(text_rect.width(), height)),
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

/// The rows on screen this frame.
struct Shown {
    /// Indices into the list, in the order shown.
    rows: Vec<usize>,
    /// What was searched for, to say that nothing was found.
    query: String,
    searching: bool,
    /// The field has the keyboard, so Enter runs the first match.
    enter_runs_first: bool,
    /// The query changed: back to the top.
    to_top: bool,
    /// Focus the first row.
    into_list: bool,
    /// The user can decline examples, so the rows may offer them.
    offers_examples: bool,
    /// The rows that did where it can be read.
    announced: Vec<usize>,
}

impl Shown {
    fn new(list: &List<'_>, search: &mut Search, changed: bool) -> Self {
        let searching = list.searchable && search.is_active();
        let rows = if searching {
            crate::actions::find(&list.rows, &search.query)
        } else {
            (0..list.rows.len()).collect()
        };
        search.shown.clone_from(&rows);
        Self {
            rows,
            query: search.query.trim().to_owned(),
            searching,
            enter_runs_first: searching && search.field_focused,
            to_top: changed,
            into_list: std::mem::take(&mut search.into_list),
            offers_examples: false,
            announced: Vec::new(),
        }
    }
}

fn find_id() -> Id {
    Id::unique("clipt9n.picker.find")
}

/// The search field's label and placeholder.
pub const FIND_ACTION: &str = "Find an action";

/// The search field. Text typed while something else has the keyboard
/// belongs to it too: it takes the focus before it reads the input.
fn find_field(ui: &mut Ui, list: &List<'_>, search: &mut Search, focus_target: Option<u8>) {
    let id = find_id();
    let has_focus = ui.memory(|mem| mem.has_focus(id));
    let types = ui.input(|i| {
        i.events.iter().any(|e| match e {
            egui::Event::Text(_) => true,
            egui::Event::Key {
                key: egui::Key::Backspace,
                pressed: true,
                ..
            } => !search.query.is_empty(),
            _ => false,
        })
    });
    // Back from another window to a row the search doesn't show.
    let target_hidden = search.is_active()
        && focus_target.is_some_and(|n| {
            let shown = crate::actions::find(&list.rows, &search.query);
            !shown.contains(&(usize::from(n) - 1))
        });
    if !has_focus && (types || target_hidden) {
        ui.memory_mut(|mem| mem.request_focus(id));
        let end = egui::text::CCursor::new(search.query.chars().count());
        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ui.ctx(), id);
    }
    // A child: the clear button coming and going must not move the rows.
    let size = vec2(ui.available_width(), theme::control_height(ui.ctx()));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut ui = ui.new_child(UiBuilder::new().max_rect(rect));
    let resp = widgets::search_field_with_hint(&mut ui, &mut search.query, id, FIND_ACTION);
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::TextInput, true, FIND_ACTION));
    if resp.changed() {
        // The hints were laid out for the old query.
        ui.ctx().request_repaint();
    }
    search.field_focused = resp.has_focus();
}

/// "2 matches" as shown, and what a screen reader says to it.
fn match_line(list: &List<'_>, rows: &Shown) -> (String, String) {
    let count = |n: usize, one: &str, many: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    if !rows.searching {
        let text = count(list.rows.len(), "action", "actions");
        return (text.clone(), text);
    }
    let n = rows.rows.len();
    let spoken = match rows.rows.first().map(|i| list.rows[*i].name.as_str()) {
        None => format!("No action matches \"{}\"", rows.query),
        Some(first) if n == 1 => format!("1 action: {first}"),
        Some(first) => format!("{n} actions. First: {first}"),
    };
    (count(n, "match", "matches"), spoken)
}

/// One line of fixed height below the field: how many actions there are, or
/// match, or once more the action used last if it has no digit. The rows
/// below never move.
#[allow(clippy::too_many_arguments)]
fn line_below(
    ui: &mut Ui,
    model: &PromptModel,
    list: &List<'_>,
    rows: &mut Shown,
    plan: &Plan,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
    out: &mut Option<PromptOutcome>,
) {
    let last = far_last_used(model, list).filter(|_| !rows.searching);
    if let Some(n) = last {
        let row = SlotRow {
            n,
            place: Place::Repeated,
            cap: Cap::None,
            action: &list.rows[usize::from(n) - 1],
            offers_examples: rows.offers_examples,
            origin: &list.origin,
            is_last: true,
            height: plan.row,
        };
        let focus = focus_target == Some(n);
        if slot_row(ui, row, focus, focused_slot, &mut rows.announced) {
            *out = Some(PromptOutcome::Pick(n));
        }
        return;
    }
    let p = theme::palette(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), plan.row), Sense::hover());
    let (text, spoken) = match_line(list, rows);
    ui.painter().text(
        pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(size::SMALL),
        p.ink_3,
    );
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Status, true, &spoken));
    if rows.searching {
        ui.ctx().accesskit_node_builder(resp.id, |node| {
            node.set_live(egui::accesskit::Live::Polite);
        });
    }
}

/// The action used last, if it is a row that no digit runs.
fn far_last_used(model: &PromptModel, list: &List<'_>) -> Option<u8> {
    model
        .last_slot
        .filter(|n| (m::DIGITS + 1..=list.rows.len()).contains(&usize::from(*n)))
}

#[allow(clippy::too_many_arguments)]
fn slot_list(
    ui: &mut Ui,
    model: &PromptModel,
    list: &List<'_>,
    rows: &mut Shown,
    plan: &Plan,
    focus_target: Option<u8>,
    focused_slot: &mut Option<u8>,
    out: &mut Option<PromptOutcome>,
) {
    // The line above the list repeats this one and takes its focus.
    let repeated = far_last_used(model, list).filter(|_| list.searchable && !rows.searching);
    let focus_target = focus_target.filter(|n| Some(*n) != repeated);
    if focus_target.is_some() {
        // Fresh summon: scroll the target into view even if it's the
        // slot we last scrolled to.
        ui.ctx().data_mut(|d| d.remove::<u8>(scrolled_to_id()));
    }
    let max_h = ui.available_height().min(plan.list);
    let mut area = egui::ScrollArea::vertical()
        .id_salt("clipt9n.picker.slots")
        .max_height(max_h)
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
    if rows.to_top {
        area = area.vertical_scroll_offset(0.0);
    }
    let mut announced = std::mem::take(&mut rows.announced);
    area.show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut row = |ui: &mut Ui, at: usize, i: usize| {
            let n = i as u8 + 1;
            let row = SlotRow {
                n,
                place: Place::List,
                cap: match at {
                    0 if rows.enter_runs_first => Cap::FirstMatch,
                    at if at < m::DIGITS => Cap::Digit(at as u8 + 1),
                    _ => Cap::None,
                },
                action: &list.rows[i],
                offers_examples: rows.offers_examples,
                origin: &list.origin,
                is_last: model.last_slot == Some(n),
                height: plan.row,
            };
            let focus = focus_target == Some(n) || (at == 0 && rows.into_list);
            if slot_row(ui, row, focus, focused_slot, &mut announced) {
                *out = Some(PromptOutcome::Pick(n));
            }
        };
        if rows.searching {
            // Best match first, whatever kind it is.
            for (at, i) in rows.rows.iter().enumerate() {
                row(ui, at, *i);
            }
            if rows.rows.is_empty() {
                no_match(ui, &rows.query, plan.row);
            }
            return;
        }
        for (ri, (translate, run)) in list.runs.iter().enumerate() {
            if plan.groups {
                group_header(
                    ui,
                    if *translate {
                        "Translate to"
                    } else {
                        "Transform"
                    },
                );
            } else if ri > 0 {
                ui.add_space(list.gap());
            }
            for i in run.clone() {
                row(ui, i, i);
            }
        }
    });
    rows.announced = announced;
    if focused_slot.is_none() {
        ui.ctx().data_mut(|d| d.remove::<u8>(scrolled_to_id()));
    }
}

/// Shown only: the line below the field says it to a screen reader.
fn no_match(ui: &mut Ui, query: &str, height: f32) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let galley = elided(
        ui,
        &format!("No action matches \"{query}\""),
        FontId::proportional(size::BODY),
        p.ink_2,
        rect.width() - 16.0,
        1,
    );
    let pos = pos2(rect.left() + 8.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(pos, galley, p.ink_2);
}

/// Where a row is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    List,
    /// Once more in the line below the search field.
    Repeated,
}

/// The key that runs a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cap {
    Digit(u8),
    /// The digit 1, and Enter from the search field.
    FirstMatch,
    None,
}

struct SlotRow<'a> {
    /// Its number in the list.
    n: u8,
    place: Place,
    cap: Cap,
    action: &'a PickerRow,
    /// It may say that corrections go along.
    offers_examples: bool,
    /// Where it sends without a destination of its own.
    origin: &'a str,
    is_last: bool,
    height: f32,
}

/// What a screen reader calls a row. A standard one is just its name.
/// `origin`: where it sends without a destination of its own. `examples`: how
/// many corrections it offers to send along.
fn row_name(row: &PickerRow, origin: &str, examples: usize) -> String {
    if row.blocked.is_some() {
        return format!("{}, not available", row.name);
    }
    let mut name = row.name.clone();
    if row.saved {
        name.push_str(", uses your saved translation, sends nothing");
    } else {
        let along = earlier_corrections(examples);
        let has_examples = examples > 0;
        match &row.destination {
            Some(to) if has_examples => {
                name.push_str(&format!(", sends to {}, with {along}", to.label));
            }
            Some(to) => name.push_str(&format!(", sends to {}", to.label)),
            None if has_examples => name.push_str(&format!(", also sends {along} to {origin}")),
            None => {}
        }
    }
    if row.review {
        name.push_str(", opens Review");
    }
    name
}

/// "+2 examples"
fn examples_mark(count: usize) -> String {
    match count {
        1 => "+1 example".to_owned(),
        n => format!("+{n} examples"),
    }
}

/// Which of a row's marks fit beside its name in `avail`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Marks {
    code: bool,
    review: bool,
    last: bool,
}

/// Leave out the code, then `Review`, then `Last used`, until the marks
/// fit beside the name; after that the name is cut. Widths include the gap;
/// a mark the row doesn't have is `None`.
fn fit_marks(
    avail: f32,
    name: f32,
    code: Option<f32>,
    review: Option<f32>,
    last: Option<f32>,
) -> Marks {
    let mut marks = Marks {
        code: code.is_some(),
        review: review.is_some(),
        last: last.is_some(),
    };
    let fits = |marks: Marks| {
        let used = |shown: bool, w: Option<f32>| if shown { w.unwrap_or(0.0) } else { 0.0 };
        name + used(marks.code, code) + used(marks.review, review) + used(marks.last, last) <= avail
    };
    if !fits(marks) {
        marks.code = false;
    }
    if !fits(marks) {
        marks.review = false;
    }
    if !fits(marks) {
        marks.last = false;
    }
    marks
}

/// `→ label`, shortened in the middle until it is at most `width` wide.
pub(crate) fn destination_galley(
    ui: &Ui,
    label: &str,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    shortened_galley(ui, "→ ", label, color, width)
}

/// The same with other words `before` it, which stay.
pub(crate) fn shortened_galley(
    ui: &Ui,
    before: &str,
    label: &str,
    color: Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut max = label.chars().count();
    loop {
        let galley = ui.painter().layout_no_wrap(
            format!("{before}{}", middle_ellipsis(label, max)),
            FontId::proportional(size::SMALL),
            color,
        );
        if galley.size().x <= width || max <= 8 {
            return galley;
        }
        max -= 1;
    }
}

/// One action row: number cap, name, then the marks — `Last used`,
/// `Review`, `Saved` or where it sends if that is somewhere else, and the muted
/// language code ([`fit_marks`] says what goes when it gets narrow). The
/// row is a single focusable button. It joins `announced` if it is on screen
/// that corrections go along.
fn slot_row(
    ui: &mut Ui,
    row: SlotRow<'_>,
    should_focus: bool,
    focused_slot: &mut Option<u8>,
    announced: &mut Vec<usize>,
) -> bool {
    let p = theme::palette(ui);
    let action = row.action;
    let blocked = action.blocked.as_deref();
    // A fixed id per slot: focus survives compression changes (group
    // headers appearing or not) and scrolling.
    let (_, rect) = ui.allocate_space(vec2(ui.available_width(), row.height));
    let repeated = row.place == Place::Repeated;
    let id = row_id(row.place, row.n);
    let resp = ui.interact(rect, id, Sense::click());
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
    if focused && !repeated {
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
    let digit = match row.cap {
        Cap::Digit(digit) => Some(digit),
        Cap::FirstMatch => Some(1),
        Cap::None => None,
    };
    let key_cap = |cap: Rect, key: &str| {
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
            key,
            FontId::monospace(size::SMALL),
            p.ink_2,
        );
    };
    if let Some(digit) = digit {
        key_cap(cap, &digit.to_string());
    } else if repeated {
        key_cap(cap, "↵");
    }

    // Right side, measured before anything is placed.
    let ink = if blocked.is_some() { p.ink_3 } else { p.ink };
    let label_left = cap.right() + 10.0;
    let mut right = rect.right() - 10.0;
    let gap = space::S;
    let label_w = ui
        .painter()
        .layout_no_wrap(action.name.clone(), FontId::proportional(size::BODY), ink)
        .size()
        .x;
    if row.cap == Cap::FirstMatch {
        let r = Rect::from_center_size(pos2(right - 10.0, rect.center().y), vec2(20.0, 20.0));
        key_cap(r, "↵");
        right -= 20.0 + space::S;
    }
    if action.asks && blocked.is_none() {
        let r = Rect::from_center_size(pos2(right - 7.0, rect.center().y), vec2(14.0, 14.0));
        widgets::paint_icon(ui.painter(), Icon::ChevronRight, r, p.ink_3);
        right -= 14.0 + space::S;
    }
    // Never left out: that it sends nothing, or where it sends if that is
    // somewhere else, what goes along, and that it can't run. The name gives
    // way, down to half of the row.
    let pinned = match (blocked, &action.destination) {
        (None, _) if action.saved => Some(ui.painter().layout_no_wrap(
            "Saved".to_owned(),
            FontId::proportional(size::SMALL),
            p.accent_text,
        )),
        (Some(_), _) => Some(ui.painter().layout_no_wrap(
            "Not available".to_owned(),
            FontId::proportional(size::SMALL),
            p.ink_3,
        )),
        (None, Some(destination)) => {
            let avail = right - label_left - gap;
            let width = (avail - label_w).max(avail / 2.0);
            Some(destination_galley(ui, &destination.label, p.ink_2, width))
        }
        (None, None) => None,
    };
    let sends = blocked.is_none() && !action.saved;
    let along = if sends && row.offers_examples {
        action.examples.len()
    } else {
        0
    };
    // In the colour of an address: this sends more, and only "Saved" sends
    // nothing.
    let examples = (along > 0).then(|| {
        ui.painter().layout_no_wrap(
            examples_mark(along),
            FontId::proportional(size::SMALL),
            p.ink_2,
        )
    });
    let pinned_w: f32 = [&pinned, &examples]
        .into_iter()
        .flatten()
        .map(|g| g.size().x + gap)
        .sum();

    let pill_font = theme::strong_font(ui.ctx(), size::CAPTION);
    let pill = |shown: bool, label: &str, color: Color32| {
        shown.then(|| {
            ui.painter()
                .layout_no_wrap(label.to_owned(), pill_font.clone(), color)
        })
    };
    let last_g = pill(row.is_last, "Last used", p.accent_text);
    let review_g = pill(action.review && blocked.is_none(), "Review", p.ink_2);
    let code_g = (action.translate && !action.tag.is_empty() && blocked.is_none()).then(|| {
        ui.painter()
            .layout_no_wrap(action.tag.clone(), FontId::monospace(size::SMALL), p.ink_3)
    });
    let pill_w = |g: &std::sync::Arc<egui::Galley>| g.size().x + 2.0 * space::S;
    let marks = fit_marks(
        right - label_left - pinned_w,
        label_w,
        code_g.as_ref().map(|g| g.size().x + gap),
        review_g.as_ref().map(|g| pill_w(g) + gap),
        last_g.as_ref().map(|g| pill_w(g) + gap),
    );
    let place = |ui: &Ui, right: f32, galley: std::sync::Arc<egui::Galley>, color: Color32| {
        let pos = pos2(
            right - galley.size().x,
            rect.center().y - galley.size().y / 2.0,
        );
        let left = pos.x;
        ui.painter().galley(pos, galley, color);
        left - gap
    };
    if let Some(g) = code_g.filter(|_| marks.code) {
        right = place(ui, right, g, p.ink_3);
    }
    if let Some(g) = pinned {
        // The galley has its own color.
        right = place(ui, right, g, p.ink_2);
    }
    if let Some(g) = examples {
        let size = g.size();
        let min = pos2(right - size.x, rect.center().y - size.y / 2.0);
        if ui
            .clip_rect()
            .contains_rect(Rect::from_min_size(min, size).shrink(0.5))
        {
            announced.push(usize::from(row.n) - 1);
        }
        right = place(ui, right, g, p.ink_2);
    }
    // On the focused row (already accent_soft) the pill doubles the tint so
    // it still reads as a pill.
    let base = if focused {
        Palette::over(p.accent_soft, p.surface)
    } else {
        p.surface
    };
    let place_pill = |ui: &Ui, right: f32, galley: std::sync::Arc<egui::Galley>, bg, fg| {
        let w = pill_w(&galley);
        let pr = Rect::from_min_size(pos2(right - w, rect.center().y - 10.0), vec2(w, 20.0));
        ui.painter().rect_filled(pr, 10, bg);
        let pos = pr.center() - galley.size() / 2.0;
        ui.painter().galley(pos.round(), galley, fg);
        right - w - gap
    };
    if let Some(g) = review_g.filter(|_| marks.review) {
        right = place_pill(ui, right, g, p.surface_3, p.ink_2);
    }
    if let Some(g) = last_g.filter(|_| marks.last) {
        let bg = Palette::over(p.accent_soft, base);
        right = place_pill(ui, right, g, bg, p.accent_text);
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
        egui::Label::new(text::body(&action.name).color(ink))
            .selectable(false)
            .truncate(),
    );

    let mut name = row_name(action, row.origin, along);
    if repeated {
        name.push_str(", last used");
    }
    resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, blocked.is_none(), &name));
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        if let Some(digit) = digit {
            node.set_keyboard_shortcut(digit.to_string());
        }
        if let Some(why) = blocked {
            node.set_description(why);
        }
    });
    if hovered && blocked.is_none() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let clicked = resp.clicked();
    match (blocked, &action.destination) {
        (Some(why), _) => {
            resp.on_hover_text(why);
        }
        (None, _) if action.saved => {
            resp.on_hover_text(format!(
                "{}\nUses your saved translation, sends nothing",
                action.name
            ));
        }
        (None, destination) => {
            let mut about = Vec::new();
            if let Some(destination) = destination {
                about.push(format!("Sends to {}", destination.address));
            }
            if along > 0 {
                let to = destination.as_ref().map_or(row.origin, |to| &to.label);
                let corrections = earlier_corrections(along);
                let examples = if along == 1 { "an example" } else { "examples" };
                about.push(format!("Also sends {corrections} to {to}, as {examples}"));
            }
            if !about.is_empty() {
                resp.on_hover_text(format!("{}\n{}", action.name, about.join("\n")));
            }
        }
    }
    clicked
}

/// Layout for frames under [`metrics::TINY_BELOW`] (in practice a stale
/// frame during an async resize): one destination line with the review
/// checkbox (and a compact held control), the slot list, one hint line.
#[allow(clippy::too_many_arguments)]
fn draw_tiny(
    ui: &mut Ui,
    cfg: &Config,
    model: &PromptModel,
    held_label: Option<&str>,
    search: &mut Search,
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
    let actions = List {
        // No room for the field.
        searchable: false,
        ..List::new(cfg, model)
    };
    // Nor for the line about the memory.
    let mut rows = Shown::new(&actions, search, false);
    let full_text = format!("{}{}", dest_text(&dest), dest_suffix(actions.marked()));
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
        ..plan(ui.ctx(), cfg, model, &actions, Compression::Scroll)
    };
    let mut list_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(list)
            .layout(Layout::top_down(Align::Min)),
    );
    list_ui.shrink_clip_rect(list);
    slot_list(
        &mut list_ui,
        model,
        &actions,
        &mut rows,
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
            if let Some(caution) = model.caution.and_then(Caution::text) {
                ui.add(egui::Label::new(text::small(caution)).selectable(false));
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
    fn marks_leave_in_a_fixed_order() {
        let marks = |avail| {
            let m = fit_marks(avail, 100.0, Some(20.0), Some(50.0), Some(60.0));
            (m.code, m.review, m.last)
        };
        assert_eq!(marks(230.0), (true, true, true));
        assert_eq!(marks(229.0), (false, true, true));
        assert_eq!(marks(209.0), (false, false, true));
        assert_eq!(marks(159.0), (false, false, false));
        // Not there in the first place.
        let m = fit_marks(1000.0, 100.0, None, None, Some(60.0));
        assert_eq!((m.code, m.review, m.last), (false, false, true));
    }

    /// However narrow the row: it says that the text goes somewhere else,
    /// and both ends of the address stay readable.
    #[test]
    fn a_long_destination_is_shortened_in_the_middle() {
        let shown = std::sync::Mutex::new((String::new(), 0.0));
        egui::__run_test_ui(|ui| {
            let g = destination_galley(ui, "https://llm.corp.example:8443", Color32::WHITE, 120.0);
            *shown.lock().unwrap() = (g.text().to_owned(), g.size().x);
        });
        let (text, width) = shown.into_inner().unwrap();
        assert!(
            text.starts_with("→ https") && text.ends_with(":8443"),
            "{text}"
        );
        assert!(text.contains('…') && width <= 120.0, "{text}: {width}");
    }

    #[test]
    fn hints_follow_the_list() {
        let cfg = Config::default();
        let hints_for = |asks: &[bool]| -> Vec<(String, &'static str)> {
            let model = PromptModel {
                actions: asks
                    .iter()
                    .map(|&asks| PickerRow {
                        asks,
                        ..PickerRow::default()
                    })
                    .collect(),
                ..PromptModel::default()
            };
            hints(
                &cfg,
                &model,
                &List::new(&cfg, &model),
                &Search::default(),
                false,
                false,
            )
        };
        let short = |asks: &[bool]| {
            let hints = hints_for(asks);
            let last = hints.last().unwrap().clone();
            (hints[0].clone(), last)
        };
        let today = short(&[]);
        assert_eq!(today.0, ("1–7".into(), "send now"));
        assert_eq!(today.1, ("8".into(), "opens editor"));
        let close = ("Esc".to_owned(), "close");
        assert_eq!(
            short(&[false; 9]),
            (("1–9".into(), "send now"), close.clone())
        );
        assert_eq!(short(&[false]), (("1".into(), "send now"), close.clone()));
        assert_eq!(
            short(&[true]),
            (("1".into(), "opens editor"), close.clone())
        );
        assert_eq!(
            short(&[true, false, false]),
            (("1–3".into(), "run now"), close)
        );
    }

    #[test]
    fn hints_name_only_keys_that_work() {
        let cfg = Config::default();
        let keys_for = |source_kind, caution| -> Vec<String> {
            let model = PromptModel {
                source_kind,
                caution,
                ..PromptModel::default()
            };
            let list = List::new(&cfg, &model);
            let hints = hints(&cfg, &model, &list, &Search::default(), false, false);
            hints.into_iter().map(|(keys, _)| keys).collect()
        };
        let keys = |caution| keys_for(SourceKind::default(), caution);
        assert_eq!(keys(None), ["1–7", "Enter", "Shift", "Esc", "8"]);
        // A digit with Shift is typing there.
        let screen = keys_for(SourceKind::Screen, None);
        assert_eq!(screen, ["1–7", "Enter", "Shift+Enter", "Esc", "8"]);
        for typing in [Caution::Ignored, Caution::Choose] {
            assert_eq!(keys(Some(typing)), ["↑ ↓", "Esc"]);
        }
        assert_eq!(keys(Some(Caution::OnlyEnter)), ["Enter", "Shift", "Esc"]);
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
        let caret_line = SourceKind::MaybeUnselected.label();
        assert_eq!(caret_line, "Maybe nothing is selected");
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
