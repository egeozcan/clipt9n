//! Design tokens, fonts, type scale and egui `Style` for clipt9n.
//!
//! "Quiet utility, one loud action": graphite (dark) or paper (light)
//! surfaces with real elevation steps, one type family (Inter, with
//! JetBrains Mono for code, paths, key caps and language codes), and the
//! brand lime reserved for the single primary action and keyboard focus
//! (dark mode only; light mode uses a deep olive for the same roles).
//!
//! Views read colours through [`palette`] so they follow the active theme.
//! The shared, custom-painted components live in [`super::widgets`].
//!
//! Contrast: every (foreground, fill) pair the UI uses is listed in
//! [`ALLOWED_COMBINATIONS`] and checked by the unit tests below against
//! WCAG 2.x (text ≥ 4.5:1, non-text UI ≥ 3:1). A pair that is not in the
//! table must not be used.

use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin,
    RichText, Shadow, Stroke, Style, TextStyle, Theme, ThemePreference, Visuals,
};

// ===================================================================
// Palette
// ===================================================================

/// One complete colour scheme. Fields map 1:1 to the token table in
/// `docs/superpowers/plans/2026-12-04-design-ux-modernization.md` §2.1.
///
/// The `*_soft` fills are translucent (premultiplied) so they composite
/// over whatever surface they sit on; the contrast tests composite them
/// over `surface` and `surface_3` explicitly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// Window background (behind panels).
    pub bg: Color32,
    /// Panels, transient window body.
    pub surface: Color32,
    /// Cards, inputs at rest, secondary buttons.
    pub surface_2: Color32,
    /// Hover fill, segmented thumb (dark), pressed rows.
    pub surface_3: Color32,
    /// Decorative card edges and separators (not a WCAG 1.4.11 boundary).
    pub border_soft: Color32,
    /// Boundaries of inputs, checkboxes, radios, secondary buttons (≥ 3:1).
    pub control_border: Color32,
    pub ink: Color32,
    pub ink_2: Color32,
    pub ink_3: Color32,
    /// Primary button fill — the one loud action.
    pub primary: Color32,
    /// Text/icon colour on `primary`.
    pub primary_ink: Color32,
    /// Focus ring, selection bar, links, progress.
    pub accent_text: Color32,
    /// Selected-row fill (translucent).
    pub accent_soft: Color32,
    pub warn: Color32,
    pub warn_soft: Color32,
    pub bad: Color32,
    pub bad_soft: Color32,
    pub good: Color32,
    pub good_soft: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

/// `hex` at `alpha` (0–255), unmultiplied input.
const fn rgba(hex: u32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const((hex >> 16) as u8, (hex >> 8) as u8, hex as u8, alpha)
}

/// Brand lime. Used as text/ring/fill only in dark mode; in light mode it
/// survives only as the decorative brand mark (header dot, tray icon).
pub const BRAND_LIME: Color32 = rgb(0xc8ff5e);

pub const DARK: Palette = Palette {
    dark: true,
    bg: rgb(0x0f1115),
    surface: rgb(0x16181d),
    surface_2: rgb(0x1d2026),
    surface_3: rgb(0x262a31),
    border_soft: rgb(0x23272e),
    control_border: rgb(0x8b92a0),
    ink: rgb(0xeceef2),
    ink_2: rgb(0xc6cbd4),
    ink_3: rgb(0xadb3bf),
    primary: rgb(0xc8ff5e),
    primary_ink: rgb(0x0f1115),
    accent_text: rgb(0xc8ff5e),
    // 12% lime.
    accent_soft: rgba(0xc8ff5e, 31),
    warn: rgb(0xffb84d),
    warn_soft: rgba(0xffb84d, 36),
    bad: rgb(0xff7b7b),
    bad_soft: rgba(0xff7b7b, 36),
    good: rgb(0x8fe3a7),
    good_soft: rgba(0x8fe3a7, 36),
};

pub const LIGHT: Palette = Palette {
    dark: false,
    bg: rgb(0xf4f5f7),
    surface: rgb(0xffffff),
    surface_2: rgb(0xf6f7f9),
    surface_3: rgb(0xeceef2),
    border_soft: rgb(0xe3e5e9),
    control_border: rgb(0x737a85),
    ink: rgb(0x16181d),
    ink_2: rgb(0x434955),
    ink_3: rgb(0x565d69),
    primary: rgb(0x3f6212),
    primary_ink: rgb(0xffffff),
    accent_text: rgb(0x3f6212),
    // 10% #3f6212.
    accent_soft: rgba(0x3f6212, 26),
    warn: rgb(0x8a5300),
    warn_soft: rgba(0xd98c1a, 36),
    bad: rgb(0xb42318),
    bad_soft: rgba(0xd92d20, 26),
    good: rgb(0x1a6e33),
    good_soft: rgba(0x2e9e4f, 28),
};

impl Palette {
    /// `fg` composited over `bg` (both may be translucent; result opaque
    /// when `bg` is). Blending happens in gamma (sRGB) space, like egui.
    pub fn over(fg: Color32, bg: Color32) -> Color32 {
        let a = fg.a() as f32 / 255.0;
        let ch = |f: u8, b: u8| (f as f32 + b as f32 * (1.0 - a)).round().clamp(0.0, 255.0) as u8;
        let alpha = (fg.a() as f32 + bg.a() as f32 * (1.0 - a)).round() as u8;
        Color32::from_rgba_premultiplied(
            ch(fg.r(), bg.r()),
            ch(fg.g(), bg.g()),
            ch(fg.b(), bg.b()),
            alpha,
        )
    }

    /// Hover fill of the primary button: 12% of `ink` mixed in (lighter
    /// lime in dark mode, deeper olive in light mode).
    pub fn primary_hover(&self) -> Color32 {
        lerp(self.primary, self.ink, 0.12)
    }

    /// Pressed fill of the primary button.
    pub fn primary_pressed(&self) -> Color32 {
        lerp(self.primary, self.ink, 0.22)
    }

    /// Track / thumb fills of a segmented control.
    pub fn segmented_track(&self) -> Color32 {
        if self.dark {
            self.bg
        } else {
            self.surface_3
        }
    }

    pub fn segmented_thumb(&self) -> Color32 {
        if self.dark {
            self.surface_3
        } else {
            self.surface
        }
    }

    /// Background of text inputs (inset look in dark mode).
    pub fn input_fill(&self) -> Color32 {
        if self.dark {
            self.bg
        } else {
            self.surface
        }
    }
}

fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

/// The palette matching the context's active visuals.
pub fn palette_of(ctx: &Context) -> &'static Palette {
    if ctx.global_style().visuals.dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

/// The palette matching this `Ui`'s visuals.
pub fn palette(ui: &egui::Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

// ===================================================================
// Contrast table
// ===================================================================

/// A token reference used by [`ALLOWED_COMBINATIONS`]. `Over(a, b)` is
/// token `a` composited over token `b` (for translucent fills), `Hover`
/// / `Pressed` the derived primary fills.
#[derive(Clone, Copy, Debug)]
pub enum Tok {
    Bg,
    Surface,
    Surface2,
    Surface3,
    BorderSoft,
    ControlBorder,
    Ink,
    Ink2,
    Ink3,
    Primary,
    PrimaryHover,
    PrimaryPressed,
    PrimaryInk,
    AccentText,
    AccentSoft,
    Warn,
    WarnSoft,
    Bad,
    BadSoft,
    Good,
    GoodSoft,
    InputFill,
    SegTrack,
    SegThumb,
    Over(&'static Tok, &'static Tok),
}

impl Tok {
    pub fn resolve(self, p: &Palette) -> Color32 {
        match self {
            Tok::Bg => p.bg,
            Tok::Surface => p.surface,
            Tok::Surface2 => p.surface_2,
            Tok::Surface3 => p.surface_3,
            Tok::BorderSoft => p.border_soft,
            Tok::ControlBorder => p.control_border,
            Tok::Ink => p.ink,
            Tok::Ink2 => p.ink_2,
            Tok::Ink3 => p.ink_3,
            Tok::Primary => p.primary,
            Tok::PrimaryHover => p.primary_hover(),
            Tok::PrimaryPressed => p.primary_pressed(),
            Tok::PrimaryInk => p.primary_ink,
            Tok::AccentText => p.accent_text,
            Tok::AccentSoft => p.accent_soft,
            Tok::Warn => p.warn,
            Tok::WarnSoft => p.warn_soft,
            Tok::Bad => p.bad,
            Tok::BadSoft => p.bad_soft,
            Tok::Good => p.good,
            Tok::GoodSoft => p.good_soft,
            Tok::InputFill => p.input_fill(),
            Tok::SegTrack => p.segmented_track(),
            Tok::SegThumb => p.segmented_thumb(),
            Tok::Over(a, b) => Palette::over(a.resolve(p), b.resolve(p)),
        }
    }
}

/// Kind of contrast requirement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Body text (WCAG 1.4.3): ≥ 4.5:1.
    Text,
    /// Non-text UI boundary / indicator (WCAG 1.4.11): ≥ 3:1.
    Ui,
}

impl Need {
    pub fn min_ratio(self) -> f32 {
        match self {
            Need::Text => 4.5,
            Need::Ui => 3.0,
        }
    }
}

const ACCENT_ON_SURFACE: Tok = Tok::Over(&Tok::AccentSoft, &Tok::Surface);
const ACCENT_ON_S3: Tok = Tok::Over(&Tok::AccentSoft, &Tok::Surface3);
const WARN_ON_SURFACE: Tok = Tok::Over(&Tok::WarnSoft, &Tok::Surface);
const BAD_ON_SURFACE: Tok = Tok::Over(&Tok::BadSoft, &Tok::Surface);
const GOOD_ON_SURFACE: Tok = Tok::Over(&Tok::GoodSoft, &Tok::Surface);
/// Accent pill on an accent_soft row (picker `Last used` on the focused row).
const ACCENT_TWICE: Tok = Tok::Over(&Tok::AccentSoft, &ACCENT_ON_SURFACE);
/// Hovered warn pill button (picker `Held (N)`).
const WARN_TWICE: Tok = Tok::Over(&Tok::WarnSoft, &WARN_ON_SURFACE);

/// Every (foreground, fill, requirement) the UI is allowed to use, for
/// both palettes. Disabled controls paint `ink_3` on `surface_2`.
pub const ALLOWED_COMBINATIONS: &[(Tok, Tok, Need)] = &[
    // Body text on every surface step, including the selected-row fill.
    (Tok::Ink, Tok::Bg, Need::Text),
    (Tok::Ink, Tok::Surface, Need::Text),
    (Tok::Ink, Tok::Surface2, Need::Text),
    (Tok::Ink, Tok::Surface3, Need::Text),
    (Tok::Ink, ACCENT_ON_SURFACE, Need::Text),
    (Tok::Ink, ACCENT_ON_S3, Need::Text),
    (Tok::Ink2, Tok::Bg, Need::Text),
    (Tok::Ink2, Tok::Surface, Need::Text),
    (Tok::Ink2, Tok::Surface2, Need::Text),
    (Tok::Ink2, Tok::Surface3, Need::Text),
    (Tok::Ink2, ACCENT_ON_SURFACE, Need::Text),
    (Tok::Ink2, ACCENT_ON_S3, Need::Text),
    (Tok::Ink3, Tok::Bg, Need::Text),
    (Tok::Ink3, Tok::Surface, Need::Text),
    (Tok::Ink3, Tok::Surface2, Need::Text), // also: disabled control text
    (Tok::Ink3, Tok::Surface3, Need::Text),
    (Tok::Ink3, ACCENT_ON_SURFACE, Need::Text),
    (Tok::Ink3, ACCENT_ON_S3, Need::Text),
    // Inputs and segmented control.
    (Tok::Ink, Tok::InputFill, Need::Text),
    (Tok::Ink3, Tok::InputFill, Need::Text), // placeholder text
    (Tok::Ink2, Tok::SegTrack, Need::Text),
    (Tok::Ink, Tok::SegThumb, Need::Text),
    // Primary button at rest / hover / pressed.
    (Tok::PrimaryInk, Tok::Primary, Need::Text),
    (Tok::PrimaryInk, Tok::PrimaryHover, Need::Text),
    (Tok::PrimaryInk, Tok::PrimaryPressed, Need::Text),
    // Links / accent text.
    (Tok::AccentText, Tok::Surface, Need::Text),
    (Tok::AccentText, Tok::Surface2, Need::Text),
    (Tok::AccentText, Tok::Bg, Need::Text),
    (Tok::AccentText, ACCENT_ON_SURFACE, Need::Text),
    (Tok::AccentText, ACCENT_TWICE, Need::Text),
    // Tones: danger button text, pill text, banner icon/text.
    (Tok::Bad, Tok::Surface, Need::Text),
    (Tok::Bad, Tok::Surface2, Need::Text),
    (Tok::Bad, Tok::Surface3, Need::Text),
    (Tok::Bad, BAD_ON_SURFACE, Need::Text),
    (Tok::Warn, Tok::Surface, Need::Text),
    (Tok::Warn, Tok::Surface2, Need::Text),
    (Tok::Warn, WARN_ON_SURFACE, Need::Text),
    (Tok::Warn, WARN_TWICE, Need::Text),
    (Tok::Good, Tok::Surface, Need::Text),
    (Tok::Good, Tok::Surface2, Need::Text),
    (Tok::Good, GOOD_ON_SURFACE, Need::Text),
    (Tok::Ink, WARN_ON_SURFACE, Need::Text),
    (Tok::Ink2, WARN_ON_SURFACE, Need::Text), // ghost button in a banner
    (Tok::Ink, BAD_ON_SURFACE, Need::Text),
    (Tok::Ink, GOOD_ON_SURFACE, Need::Text),
    // Control boundaries (WCAG 1.4.11).
    (Tok::ControlBorder, Tok::Surface, Need::Ui),
    (Tok::ControlBorder, Tok::Surface2, Need::Ui),
    (Tok::ControlBorder, Tok::Surface3, Need::Ui),
    (Tok::ControlBorder, Tok::Bg, Need::Ui),
    (Tok::ControlBorder, ACCENT_ON_S3, Need::Ui),
    // Focus ring (drawn with a surface-coloured gap, so it sits on the
    // surrounding panel), selection bar, checkbox tick.
    (Tok::AccentText, Tok::Surface2, Need::Ui),
    (Tok::AccentText, Tok::Surface3, Need::Ui),
    (Tok::AccentText, ACCENT_ON_S3, Need::Ui),
    // Picker row focus ring, drawn inside the accent_soft row fill.
    (Tok::AccentText, ACCENT_ON_SURFACE, Need::Ui),
    (Tok::AccentText, WARN_ON_SURFACE, Need::Ui),
];

/// WCAG 2.x relative luminance of an opaque sRGB colour.
pub fn relative_luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio between two opaque colours (≥ 1.0).
pub fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

// ===================================================================
// Spacing, radii, sizes
// ===================================================================

pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

/// Corner radius of controls (buttons, inputs, pills' minimum).
pub const RADIUS_CONTROL: u8 = 6;
/// Corner radius of cards, banners, modals.
pub const RADIUS_CARD: u8 = 8;
/// Height of buttons / inputs at normal density.
pub const CONTROL_HEIGHT: f32 = 30.0;
/// Height of buttons / inputs at compact density.
pub const CONTROL_HEIGHT_COMPACT: f32 = 28.0;

fn compact_id() -> egui::Id {
    egui::Id::unique("clipt9n.theme.compact")
}

/// Switch control height between normal (30) and compact (28).
pub fn set_compact(ctx: &Context, compact: bool) {
    ctx.data_mut(|d| d.insert_temp(compact_id(), compact));
    let h = if compact {
        CONTROL_HEIGHT_COMPACT
    } else {
        CONTROL_HEIGHT
    };
    ctx.all_styles_mut(|s| s.spacing.interact_size.y = h);
}

/// Control height for the active density.
pub fn control_height(ctx: &Context) -> f32 {
    if ctx.data(|d| d.get_temp::<bool>(compact_id()).unwrap_or(false)) {
        CONTROL_HEIGHT_COMPACT
    } else {
        CONTROL_HEIGHT
    }
}

// ===================================================================
// Fonts and type scale
// ===================================================================

pub const FONT_INTER: &str = "Inter-Regular";
pub const FONT_INTER_SEMIBOLD: &str = "Inter-SemiBold";
pub const FONT_MONO: &str = "JetBrainsMono-Regular";
/// Name of the semibold proportional family (`FontFamily::Name`).
pub const SEMIBOLD: &str = "semibold";

static INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
static INTER_SEMIBOLD: &[u8] = include_bytes!("../../assets/fonts/Inter-SemiBold.ttf");
static JBM_REGULAR: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf");

/// The semibold family.
pub fn semibold() -> FontFamily {
    FontFamily::Name(SEMIBOLD.into())
}

/// egui's default fonts with Inter prepended to Proportional, JetBrains
/// Mono prepended to Monospace, and a `semibold` family (Inter SemiBold
/// then the Proportional chain). egui's own fonts stay as fallbacks, and
/// eframe's system-font provider (CJK, Arabic, emoji…) sits behind every
/// family as before.
pub fn font_definitions() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    for (name, bytes) in [
        (FONT_INTER, INTER_REGULAR),
        (FONT_INTER_SEMIBOLD, INTER_SEMIBOLD),
        (FONT_MONO, JBM_REGULAR),
    ] {
        defs.font_data.insert(
            name.to_owned(),
            std::sync::Arc::new(FontData::from_static(bytes)),
        );
    }
    let prop = defs.families.entry(FontFamily::Proportional).or_default();
    prop.insert(0, FONT_INTER.to_owned());
    let mut semi = prop.clone();
    semi.retain(|n| n != FONT_INTER);
    semi.insert(0, FONT_INTER_SEMIBOLD.to_owned());
    defs.families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, FONT_MONO.to_owned());
    defs.families.insert(semibold(), semi);
    defs
}

/// Install the bundled fonts on `ctx`.
pub fn install_fonts(ctx: &Context) {
    ctx.set_fonts(font_definitions());
}

/// Has [`install_fonts`] run on this context (is `semibold` defined)?
pub fn has_semibold(ctx: &Context) -> bool {
    ctx.fonts(|f| f.definitions().families.contains_key(&semibold()))
}

/// Font sizes of the type scale (points).
pub mod size {
    pub const CAPTION: f32 = 11.0;
    pub const SMALL: f32 = 12.0;
    pub const BODY: f32 = 13.0;
    pub const TITLE: f32 = 15.0;
    pub const DISPLAY: f32 = 18.0;
    pub const MONO: f32 = 12.0;
    /// Reading style for results (Review result card).
    pub const READING: f32 = 14.0;
    /// Line height of the reading style (≈ 1.45 × 14).
    pub const READING_LINE: f32 = 20.0;
}

/// Type-scale helpers. The only place raw `.size()` is allowed.
pub mod text {
    use super::{semibold, size};
    use egui::{FontFamily, RichText};

    fn prop(s: impl Into<String>, px: f32) -> RichText {
        RichText::new(s).size(px).family(FontFamily::Proportional)
    }

    fn semi(s: impl Into<String>, px: f32) -> RichText {
        RichText::new(s).size(px).family(semibold())
    }

    /// 11 pt — timestamps, counters, pill text.
    pub fn caption(s: impl Into<String>) -> RichText {
        prop(s, size::CAPTION)
    }
    /// 11 pt semibold — pill text, overline labels.
    pub fn caption_strong(s: impl Into<String>) -> RichText {
        semi(s, size::CAPTION)
    }
    /// 12 pt — help text, footer hints, subtitles.
    pub fn small(s: impl Into<String>) -> RichText {
        prop(s, size::SMALL)
    }
    /// 13 pt — default UI text.
    pub fn body(s: impl Into<String>) -> RichText {
        prop(s, size::BODY)
    }
    /// 13 pt semibold — button labels, row titles, section titles.
    pub fn body_strong(s: impl Into<String>) -> RichText {
        semi(s, size::BODY)
    }
    /// 15 pt semibold — window / dialog titles.
    pub fn title(s: impl Into<String>) -> RichText {
        semi(s, size::TITLE)
    }
    /// 18 pt semibold — empty-state headlines, wizard steps.
    pub fn display(s: impl Into<String>) -> RichText {
        semi(s, size::DISPLAY)
    }
    /// 14 pt with a 1.45 line height — long-form result text.
    pub fn reading(s: impl Into<String>) -> RichText {
        prop(s, size::READING).line_height(Some(size::READING_LINE))
    }
    /// 12 pt JetBrains Mono — code, paths, key caps, language codes.
    pub fn mono(s: impl Into<String>) -> RichText {
        RichText::new(s)
            .size(size::MONO)
            .family(FontFamily::Monospace)
    }
}

/// `FontId` of the semibold family at `size`, falling back to the
/// proportional family when fonts were not installed (e.g. a bare test
/// harness), so a missing `install` can never panic the layout.
pub fn strong_font(ctx: &Context, size: f32) -> FontId {
    if has_semibold(ctx) {
        FontId::new(size, semibold())
    } else {
        FontId::proportional(size)
    }
}

// ===================================================================
// Style
// ===================================================================

/// egui `Visuals` for stock widgets (TextEdit, ComboBox, Checkbox,
/// RadioButton, Button, ScrollArea, selectable labels) under `p`.
///
/// Focus rings for clipt9n's own widgets are painted by
/// [`super::widgets::focus_ring`], not by `widgets.active` (which egui
/// shares with *pressed*). Stock `TextEdit` outlines its focused frame
/// with `selection.stroke`, which is therefore the 2px accent ring.
pub fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let r = CornerRadius::same(RADIUS_CONTROL);

    v.dark_mode = p.dark;
    v.override_text_color = None;
    v.weak_text_color = Some(p.ink_3);
    v.panel_fill = p.surface;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.border_soft);
    v.window_corner_radius = CornerRadius::same(RADIUS_CARD);
    v.menu_corner_radius = CornerRadius::same(RADIUS_CARD);
    v.faint_bg_color = p.surface_2;
    v.extreme_bg_color = p.bg;
    v.text_edit_bg_color = Some(p.input_fill());
    v.hyperlink_color = p.accent_text;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.bad;
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }),
    };
    v.button_frame = true;
    v.collapsing_header_frame = false;
    v.indent_has_left_vline = false;
    v.handle_shape = egui::style::HandleShape::Circle;
    v.text_cursor.stroke = Stroke::new(2.0, p.accent_text);

    // Text selection and "selected" stock widgets.
    v.selection.bg_fill = if p.dark {
        rgba(0xc8ff5e, 64)
    } else {
        rgba(0x3f6212, 48)
    };
    v.selection.stroke = Stroke::new(1.0, p.accent_text);

    let w = &mut v.widgets;
    // Labels, separators, frames.
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border_soft);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.ink);
    w.noninteractive.corner_radius = r;
    w.noninteractive.expansion = 0.0;
    // Controls at rest.
    w.inactive.bg_fill = p.surface_2;
    w.inactive.weak_bg_fill = p.surface_2;
    w.inactive.bg_stroke = Stroke::new(1.0, p.control_border);
    w.inactive.fg_stroke = Stroke::new(1.5, p.ink);
    w.inactive.corner_radius = r;
    w.inactive.expansion = 0.0;
    // Hover.
    w.hovered.bg_fill = p.surface_3;
    w.hovered.weak_bg_fill = p.surface_3;
    w.hovered.bg_stroke = Stroke::new(1.0, p.ink_3);
    w.hovered.fg_stroke = Stroke::new(1.5, p.ink);
    w.hovered.corner_radius = r;
    w.hovered.expansion = 0.0;
    // Pressed (and egui's notion of "active").
    w.active.bg_fill = p.surface_3;
    w.active.weak_bg_fill = p.surface_3;
    w.active.bg_stroke = Stroke::new(1.0, p.ink_2);
    w.active.fg_stroke = Stroke::new(1.5, p.ink);
    w.active.corner_radius = r;
    w.active.expansion = 0.0;
    // Open combo box.
    w.open.bg_fill = p.surface_3;
    w.open.weak_bg_fill = p.surface_3;
    w.open.bg_stroke = Stroke::new(1.0, p.ink_3);
    w.open.fg_stroke = Stroke::new(1.5, p.ink);
    w.open.corner_radius = r;
    w.open.expansion = 0.0;

    v
}

/// Full egui `Style` for `p`: visuals, type scale, spacing, solid
/// scrollbars (always visible when content overflows).
pub fn style(p: &Palette) -> Style {
    let mut s = Style {
        visuals: visuals(p),
        ..Style::default()
    };
    s.text_styles = [
        (TextStyle::Small, FontId::proportional(size::CAPTION)),
        (TextStyle::Body, FontId::proportional(size::BODY)),
        (TextStyle::Button, FontId::proportional(size::BODY)),
        (TextStyle::Monospace, FontId::monospace(size::MONO)),
        (TextStyle::Heading, FontId::proportional(size::DISPLAY)),
    ]
    .into();
    let sp = &mut s.spacing;
    sp.item_spacing = egui::vec2(space::S, space::S);
    sp.button_padding = egui::vec2(space::M, 7.0);
    sp.interact_size = egui::vec2(40.0, CONTROL_HEIGHT);
    sp.window_margin = Margin::same(space::L as i8);
    sp.menu_margin = Margin::same(space::XS as i8);
    sp.icon_width = 16.0;
    sp.icon_width_inner = 10.0;
    sp.icon_spacing = space::S;
    sp.combo_height = 240.0;
    sp.scroll = egui::style::ScrollStyle {
        bar_width: 8.0,
        handle_min_length: 24.0,
        bar_inner_margin: 2.0,
        bar_outer_margin: 2.0,
        ..egui::style::ScrollStyle::solid()
    };
    s
}

/// Which theme the app should follow (`[ui] theme`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemePref {
    /// Follow the OS appearance.
    #[default]
    System,
    Dark,
    Light,
}

impl ThemePref {
    /// Parse the `[ui] theme` config value; unknown values follow the OS.
    pub fn from_config(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" => Self::Dark,
            "light" => Self::Light,
            _ => Self::System,
        }
    }

    pub fn as_config_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    pub fn preference(self) -> ThemePreference {
        match self {
            Self::System => ThemePreference::System,
            Self::Dark => ThemePreference::Dark,
            Self::Light => ThemePreference::Light,
        }
    }
}

/// Install fonts and both themed styles, then set the preference.
///
/// Both egui theme slots are always filled (dark slot ← [`DARK`], light
/// slot ← [`LIGHT`]): writing only the active slot leaves the other on
/// egui's stock palette, and an OS appearance change would then swap in
/// white `TextEdit`s and pale-blue selection.
pub fn install_with(ctx: &Context, pref: ThemePref) {
    install_fonts(ctx);
    ctx.set_style_of(Theme::Dark, style(&DARK));
    ctx.set_style_of(Theme::Light, style(&LIGHT));
    ctx.set_theme(pref.preference());
}

/// Compatibility entry point used by the app and screenshot harness until
/// every view reads [`palette`]: the not-yet-migrated views paint with the
/// dark-only constants below, so the preference is pinned to dark.
pub fn install(ctx: &Context) {
    install_with(ctx, ThemePref::Dark);
}

// ===================================================================
// Legacy constants (dark palette aliases) — removed by the view sweep.
// ===================================================================

pub const BG: Color32 = DARK.bg;
pub const PANEL: Color32 = DARK.surface;
pub const PANEL_2: Color32 = DARK.surface_2;
pub const PANEL_3: Color32 = DARK.surface_3;
pub const LINE: Color32 = DARK.surface_3;
pub const LINE_SOFT: Color32 = DARK.border_soft;
pub const INK: Color32 = DARK.ink;
pub const INK_2: Color32 = DARK.ink_2;
pub const INK_3: Color32 = DARK.ink_3;
/// Decorative gutter only (glossary line numbers); 3.6:1 is acceptable
/// for non-text chrome.
pub const MUTED: Color32 = rgb(0x6c727d);
pub const DISABLED_FG: Color32 = rgb(0x7a818d);
pub const ACCENT: Color32 = DARK.accent_text;
pub const ACCENT_INK: Color32 = DARK.primary_ink;
pub const WARN: Color32 = DARK.warn;
pub const BAD: Color32 = DARK.bad;
pub const GOOD: Color32 = DARK.good;

/// Legacy key cap used by the not-yet-migrated views; new code uses
/// [`super::widgets::kbd`].
pub fn kbd(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let frame = egui::Frame::new()
        .fill(PANEL_3)
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(3)
        .inner_margin(Margin::symmetric(5, 1));
    frame
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(text).monospace().size(10.5).color(INK_2))
                    .selectable(false),
            );
        })
        .response
}

/// Legacy title bar + body used by the not-yet-migrated views; new code
/// uses [`super::widgets::header`].
pub fn window_frame<R>(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: Option<&str>,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(PANEL))
        .show(ui, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(0x14, 0x16, 0x1c, 0x99))
                .inner_margin(Margin::symmetric(12, 9))
                .stroke(Stroke::new(1.0_f32, LINE_SOFT))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(2.0);
                        let (rect, _) =
                            ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                        ui.painter().circle_filled(rect.center(), 3.0, ACCENT);
                        ui.add_space(8.0);
                        ui.label(RichText::new(title).color(INK).size(13.0).strong());
                        if let Some(sub) = subtitle {
                            ui.add_space(8.0);
                            ui.label(RichText::new(sub).color(INK_3).monospace().size(11.0));
                        }
                    });
                });
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.style_mut().spacing.item_spacing = egui::vec2(0.0, 6.0);
                body(ui)
            })
            .inner
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(c: Color32) -> String {
        format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
    }

    #[test]
    fn wcag_luminance_reference_values() {
        assert!((relative_luminance(Color32::WHITE) - 1.0).abs() < 1e-4);
        assert!(relative_luminance(Color32::BLACK).abs() < 1e-6);
        let r = contrast_ratio(Color32::WHITE, Color32::BLACK);
        assert!((r - 21.0).abs() < 0.01, "{r}");
        // #767676 on white is the canonical 4.54:1 grey.
        let r = contrast_ratio(rgb(0x767676), Color32::WHITE);
        assert!((r - 4.54).abs() < 0.01, "{r}");
    }

    #[test]
    fn allowed_combinations_meet_wcag_in_both_palettes() {
        let mut failures = Vec::new();
        for (name, p) in [("dark", &DARK), ("light", &LIGHT)] {
            for &(fg, bg, need) in ALLOWED_COMBINATIONS {
                let (f, b) = (fg.resolve(p), bg.resolve(p));
                assert_eq!(b.a(), 255, "{name}: fill {bg:?} must resolve opaque");
                let ratio = contrast_ratio(f, b);
                if ratio < need.min_ratio() {
                    failures.push(format!(
                        "{name}: {fg:?} {} on {bg:?} {} = {ratio:.2}:1 < {}",
                        hex(f),
                        hex(b),
                        need.min_ratio()
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn plan_tokens_are_exact() {
        assert_eq!(hex(DARK.bg), "#0f1115");
        assert_eq!(hex(DARK.surface_3), "#262a31");
        assert_eq!(hex(DARK.control_border), "#8b92a0");
        assert_eq!(hex(DARK.ink_3), "#adb3bf");
        assert_eq!(hex(LIGHT.primary), "#3f6212");
        assert_eq!(hex(LIGHT.primary_ink), "#ffffff");
        assert_eq!(hex(LIGHT.ink_3), "#565d69");
        assert_eq!(hex(LIGHT.control_border), "#737a85");
        // Lime is never text, ring or fill in light mode.
        for c in [LIGHT.primary, LIGHT.accent_text, LIGHT.ink, LIGHT.ink_2] {
            assert_ne!(c, BRAND_LIME);
        }
    }

    #[test]
    fn accent_soft_is_twelve_and_ten_percent() {
        assert_eq!(DARK.accent_soft.a(), 31); // 12%
        assert_eq!(LIGHT.accent_soft.a(), 26); // 10%
        let over = Palette::over(LIGHT.accent_soft, LIGHT.surface);
        assert_eq!(over.a(), 255);
    }

    #[test]
    fn visuals_follow_palette() {
        for p in [&DARK, &LIGHT] {
            let v = visuals(p);
            assert_eq!(v.dark_mode, p.dark);
            assert_eq!(v.panel_fill, p.surface);
            assert_eq!(v.widgets.inactive.bg_stroke.color, p.control_border);
            assert_eq!(v.selection.stroke, Stroke::new(1.0, p.accent_text));
            assert_eq!(v.widgets.noninteractive.fg_stroke.color, p.ink);
            assert_eq!(v.text_edit_bg_color, Some(p.input_fill()));
        }
    }

    #[test]
    fn style_uses_solid_scrollbars_and_control_height() {
        let s = style(&DARK);
        assert!(!s.spacing.scroll.floating);
        assert_eq!(s.spacing.interact_size.y, CONTROL_HEIGHT);
        assert_eq!(s.text_styles[&TextStyle::Body].size, size::BODY);
    }

    /// The regression this guards: with only the active slot filled, a
    /// light-mode desktop rendered every widget with egui's stock light
    /// palette — white `TextEdit` backgrounds, pale-blue selection —
    /// while our explicitly-filled panels stayed dark.
    #[test]
    fn install_fills_both_theme_slots() {
        for pref in [ThemePref::System, ThemePref::Dark, ThemePref::Light] {
            let ctx = Context::default();
            install_with(&ctx, pref);
            for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
                let style = ctx.style_of(theme);
                assert_eq!(style.visuals.extreme_bg_color, p.bg, "{pref:?}/{theme:?}");
                assert_eq!(style.visuals.panel_fill, p.surface, "{pref:?}/{theme:?}");
                assert_eq!(
                    style.visuals.selection.stroke.color, p.accent_text,
                    "{pref:?}/{theme:?}"
                );
            }
            assert_eq!(ctx.options(|o| o.theme_preference), pref.preference());
        }
    }

    #[test]
    fn legacy_install_pins_dark() {
        let ctx = Context::default();
        install(&ctx);
        assert_eq!(ctx.theme(), Theme::Dark);
        assert_eq!(ctx.style_of(Theme::Light).visuals.panel_fill, LIGHT.surface);
    }

    #[test]
    fn palette_follows_dark_mode() {
        let ctx = Context::default();
        install_with(&ctx, ThemePref::Light);
        assert_eq!(palette_of(&ctx), &LIGHT);
        install_with(&ctx, ThemePref::Dark);
        assert_eq!(palette_of(&ctx), &DARK);
    }

    #[test]
    fn theme_pref_parses_config() {
        assert_eq!(ThemePref::from_config("dark"), ThemePref::Dark);
        assert_eq!(ThemePref::from_config(" Light "), ThemePref::Light);
        assert_eq!(ThemePref::from_config("system"), ThemePref::System);
        assert_eq!(ThemePref::from_config("sepia"), ThemePref::System);
        for p in [ThemePref::System, ThemePref::Dark, ThemePref::Light] {
            assert_eq!(ThemePref::from_config(p.as_config_str()), p);
        }
    }

    #[test]
    fn fonts_prepend_bundled_faces_and_keep_fallbacks() {
        let defs = font_definitions();
        let stock = FontDefinitions::default();
        let prop = &defs.families[&FontFamily::Proportional];
        assert_eq!(prop[0], FONT_INTER);
        assert_eq!(&prop[1..], &stock.families[&FontFamily::Proportional][..]);
        let mono = &defs.families[&FontFamily::Monospace];
        assert_eq!(mono[0], FONT_MONO);
        assert_eq!(&mono[1..], &stock.families[&FontFamily::Monospace][..]);
        let semi = &defs.families[&semibold()];
        assert_eq!(semi[0], FONT_INTER_SEMIBOLD);
        assert!(!semi.contains(&FONT_INTER.to_owned()));
        let total: usize = [INTER_REGULAR, INTER_SEMIBOLD, JBM_REGULAR]
            .iter()
            .map(|b| b.len())
            .sum();
        assert!(total <= 1_200_000, "bundled fonts are {total} bytes");
    }

    #[test]
    fn strong_font_falls_back_without_install() {
        let ctx = Context::default();
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        assert_eq!(strong_font(&ctx, 13.0).family, FontFamily::Proportional);
        install_fonts(&ctx);
        ctx.run_ui(Default::default(), |_| {})
            .textures_delta
            .clear();
        assert_eq!(strong_font(&ctx, 13.0).family, semibold());
    }
}
