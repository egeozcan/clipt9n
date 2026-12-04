# clipt9n design & UX modernization plan

Date: 2026-12-04. Scope: every egui window in `src/ui/*`, the window /
state glue in `src/app/*` that decides what the user sees, and the
handful of behaviour bugs that make the UI say something untrue. No
change to translation prompts, history crypto, secrets storage or config
file format (one additive `[ui] theme` key).

**Platform scope.** Visual/layout changes and app-state logic (held
work, key arming, file-conflict checks, copy recovery) apply
everywhere. New *platform mechanics* — native editor decorations,
window level, work-area placement, clipboard format inspection —
target macOS (primary) and Windows where the same APIs exist. On Linux
those mechanics stay exactly as today (editors stay chromeless with an
explicit Close button) (Wayland
compositors ignore programmatic show/focus/position; X11 behaves like
today) — no new promises are made there, and the README says so. No
Linux behaviour regresses.

Evidence: renders from `tests/screenshots.rs` (`SHOT_DIR=… cargo test
--test screenshots -- --ignored`, 2x, production theme, every window)
plus a code read of `src/app/*`.

## 1. Problems (ranked)

| # | Sev | Where | Problem |
|---|-----|-------|---------|
| B1 | P0 | Picker | 8 actions, 4 visible: Grammar / Rewrite / Custom sit below a ScrollArea with a hidden scrollbar. |
| B2 | P0 | Setup | Footer (Cancel / Verify) sits inside the scroll body, so on first run the primary action is below the fold and looks clipped. |
| B3 | P0 | Setup, Custom, History | Tofu boxes: provider radio glyphs, `Verify ⏎`, `Run ⏎`, search icon. |
| B4 | P0 | Picker → translator | Slots sharing a code lose their label (`decide_intent` passes only `code`; `label_for_code` takes the first match): default slot 3 "Deutsch (formell)" runs plain "Deutsch". |
| B5 | P0 | Focus loss | `dismiss_on_blur` covers `Translating` and `ShowingResult`: switching apps while waiting or reviewing silently drops the job/result. |
| B6 | P0 | 401 | A 401 arrives while state is still `Translating`; `dispatch_rerun_wizard` sees "busy" and refuses — key repair never opens. |
| B7 | P0 | Copy | Auto-copy path: clipboard open/write failure is logged and the result dropped. Review path: same, then dismisses. |
| B8 | P1 | Settings › Behavior | Body already scrolls (`Panel::bottom` + `ScrollArea` in `ui/settings.rs`) but the scrollbar is hidden until hover, so the last section looks cut off: no scroll affordance. |
| B9 | P1 | Transient windows | Half-width title "bar"; Translating/Result/Custom keep the 520×470 picker size (50–60% dead space). |
| B10 | P1 | Copy text | "Slot 6 is always the custom instruction" (it's 8); Custom subtitle "slot 6"; nothing tells users Shift opens a preview; glossary chips say "will inject" though they're pre-pair-scoping matches. |
| B11 | P1 | Setup / Settings | Env storage + typed key: Verify passes, Save refuses (`verified_key_for_save`). Settings shows the same useless key field under Env. Re-running setup silently resets a custom model/base URL to defaults. |
| B12 | P1 | Settings | Esc discards edits silently (Glossary/Templates confirm). Tray Hide/Quit replace or exit over unsaved editors. |
| B13 | P1 | History | Text-width selection highlight, mono side-by-side detail, key-only actions, clipped "Esc" hint, failed copies close or are ignored, selection index jumps when filtering. |
| B14 | P1 | Keyboard | Auto-repeat: a held Enter can cascade picker → size-confirm → result copy. |
| B15 | P2 | Settings / Glossary | Ragged right-aligned labels, random control widths, `edit`/`delete` text buttons on every row, no column headers. |
| B16 | P2 | Type & colour | Ubuntu-Light + Hack mixed arbitrarily, ~10 ad-hoc sizes; lime used for links, labels, chips, selection, focus and buttons at once; dark-only even on light desktops. |
| B17 | P2 | Windows | Undecorated windows can't be moved, resized or closed natively. |
| B18 | P0 | Glossary / Templates | Save overwrites the file even if it was edited externally since the window opened (Settings already guards this with an mtime check); Templates rewrites or removes untouched overrides. README explicitly supports external editing. |
| B19 | P2 | Picker | `last_slot` is recorded before size-confirm, so a cancelled send becomes the next default. |
| B20 | P0 | Setup / Settings | Setup commits the whole config with no conflict check; Settings snapshots mtime when the editor opens but seeds from the config loaded earlier, so edits made on disk before opening can be lost. |
| B21 | P0 | Selection hotkey | `desktop_io` snapshot/restore round-trips only text, image or empty; rich text, file lists and multi-format clipboards are degraded by the capture. |

## 2. Design direction

"Quiet utility, one loud action." Graphite (or paper) surfaces with
real elevation steps, one type family, consistent spacing, and the brand
lime reserved for **the single primary action and keyboard focus**.

### 2.1 Tokens (`src/ui/theme.rs`, rewritten)

- `Palette` struct with `DARK` and `LIGHT`; views read
  `theme::palette(ui)`. The `theme::INK`-style constants go away
  (mechanical sweep).

  | token | dark | light | use |
  |---|---|---|---|
  | bg / surface / surface_2 / surface_3 | `#0f1115` `#16181d` `#1d2026` `#262a31` | `#f4f5f7` `#ffffff` `#f6f7f9` `#eceef2` | window, panels, cards, hover |
  | border_soft | `#23272e` | `#e3e5e9` | decorative card edges |
  | control_border | `#8b92a0` (5.7 / 5.2 / 4.6:1 on surface / s2 / s3; 3.3:1 on accent_soft-over-s3) | `#737a85` (4.3 / 4.0 / 3.7:1; 3.7:1 on accent_soft) | inputs, checkboxes, radios, secondary buttons — WCAG 1.4.11 |
  | ink / ink_2 / ink_3 | `#eceef2` `#c6cbd4` `#adb3bf` (ink_3 ≥4.9:1 on every fill incl. accent_soft-over-s3) | `#16181d` `#434955` `#565d69` (ink_3 ≥5.0:1 incl. accent_soft over surface_3) | text |
  | primary fill + ink | `#c8ff5e` + `#0f1115` (16:1) | **`#3f6212` + `#ffffff` (7.1:1)** — lime is dark-mode only | Primary button only |
  | accent_text | `#c8ff5e` | `#3f6212` (≥6:1) | focus ring, selection bar, links, progress |
  | accent_soft | 12% lime over surface | 10% `#3f6212` over surface | selected-row fill |
  | warn / bad / good (+ `_soft` fills) | amber / red / green tuned ≥4.5:1 on surface | darker variants ≥4.5:1 | banners, pills |

- Theme setting `[ui] theme = "system" | "dark" | "light"` (default
  system; `ThemePreference` follows the OS). Both egui theme slots are
  always filled, keeping the existing regression test's guarantee.
- **Type**: Inter for UI, JetBrains Mono only for code, paths, key caps
  and language codes. Scale: caption 11 · small 12 · body 13 · body
  semibold 13 · title 15 semibold · display 18 semibold, via
  `theme::text::*` helpers; no raw `.size()` outside `theme.rs`.
- **Fonts**: 3 bundled files (Inter Regular, Inter SemiBold, JetBrains
  Mono Regular, OFL, `include_bytes!`, ≤1.2 MB). Inter is *prepended* to
  the proportional family and JBM to monospace; egui's fonts and
  eframe's system-font fallbacks stay behind them, so CJK / Arabic /
  emoji keep rendering as today.
- **Spacing** 4/8/12/16/24 · **radii** 6 controls / 8 cards · control
  height 30 (28 compact).
- **Focus ≠ selection.** Focus: a 2px `accent_text` ring with a 2px
  surface-coloured gap, painted by `theme::focus_ring(ui, &resp)`
  (egui's `widgets.active` is shared with *pressed*, so it isn't used
  for focus). The ring is painted **inside the shared wrappers**
  (`button`, `field_row`, slot rows, list rows, checkbox/segmented
  helpers), and a source-lint test fails on raw `ui.button(` /
  `ui.checkbox(` calls in `src/ui` outside `widgets.rs`, so new widgets
  can't silently skip it; the gallery additionally asserts a visible ring
  for every interactive role (button, checkbox, radio, ComboBox,
  TextEdit, list row) including at scroll edges and compact density. Selection (history list, templates list,
  settings nav): `accent_soft` fill + 3px `accent_text` left bar. In
  light mode lime is never text, ring, bar or button fill; it survives
  as the brand mark (header dot, tray icon) so both themes read as one
  product.
- Contrast unit tests over both palettes iterate an explicit **allowed
  combinations** table (text token × fill, including `accent_soft`
  composited over surface and surface_3, hover and disabled fills):
  text ≥4.5:1; control borders, focus ring and selection bar ≥3:1. A
  combination not in the table is not used in the UI.

### 2.2 Components (`src/ui/theme.rs` + new `src/ui/widgets.rs`)

Prefer stock egui widgets restyled via `Visuals` (TextEdit, ComboBox,
Checkbox, RadioButton, Button, ScrollArea with an always-visible
scrollbar when content overflows). Custom-painted only where
stock can't express the design, each declaring role + name + state:

| Component | Notes |
|---|---|
| `header(ui, title, subtitle, right)` | Transient windows only (picker, custom, translating, review, size-confirm, tray modal): full-width 44px header, title, muted subtitle, right slot for a pill. Drag handle via `ViewportCommand::StartDrag` on its empty area. |
| `footer(ui, hints, actions)` | Space is **reserved** first (the body is laid out in `available_height − footer_height`), but footer widgets are **registered after the body**, so Tab and screen-reader order is body → footer. Order asserted in tests (History: search → list → detail → footer; Setup: provider → … → Cancel/Verify). Key hints left (drop lowest-priority hints when narrow), buttons right (never wrap). |
| `button(kind, label, icon)` | Primary / Secondary / Ghost / Danger; a11y name = visible text. |
| `icon(ui, Icon, …)` | Minimal painted set: check, x, chevron, search, copy, trash, pencil, plus, warning, info, spinner, lock, eye/eye-off, book. Replaces every glyph that rendered as tofu. |
| `kbd`, `pill(tone)`, `banner(tone)`, `empty_state`, `search_field` | Shared building blocks. `kbd` is platform-aware (`⌘ ⌥ ⇧ ↵` on macOS, `Ctrl Alt Shift Enter` elsewhere) and falls back to the text form whenever the loaded fonts lack a glyph (`fonts.has_glyph`). `search_field` = icon + TextEdit + clear button; Cmd/Ctrl+F focuses. |
| `section`, `field_row` | Sentence-case section titles with optional help; 132px left-aligned label column; help text under the control. |
| booleans | Stock `Checkbox` styled through egui 0.38's `CheckboxStyle` (separate frame stroke `control_border` and check stroke `accent_text`). Gallery tests selected + hovered + focused together, and at a scroll edge. |
| `segmented` | ≤3-option enums (theme, density) built from stock `selectable_value` (announced with selected state). |
| `confirm_modal` | `egui::Modal` with default focus on the safe action; while any modal is open the app-level key handler returns early. |

## 3. Window architecture

- **Editors become real windows.** Settings, History, Glossary,
  Templates and Setup switch the viewport to native decorations,
  resizable and **normal window level** (`Decorations(true)`,
  `Resizable(true)`, `WindowLevel(Normal)`, min sizes) on open and back
  to chromeless + always-on-top for transient states. Users get native move / resize /
  close, the system title bar shows the window name, and no custom drag
  code is needed there. Native close (`close_requested`) is intercepted
  with `CancelClose` and routed through the same dirty-dismissal rule as
  Esc — closing never exits the app. *Fallback*, if runtime decoration
  toggling misbehaves in the native check: keep chromeless and use the
  `header` drag handle everywhere.
- **Transient windows stay chromeless**, sized per state (no dead
  space): picker = `picker_size(cfg, model)` computed from the same
  layout constants the view uses (unit-tested against the kittest
  `min_rect` so they can't drift); custom 520×400; translating 520×176;
  review 520×380; size-confirm 520×340; tray modal unchanged. Editors:
  history 720×580, settings 700×640, glossary 720×600, templates
  780×640, setup 600×680 (initial sizes; resizable).
- **Editor geometry fits the work area too**: initial size and min size
  are clamped to the work area of the display the window opens on, in
  OS points *after* zoom (e.g. Setup at 125% needs 850 pt; on a 768-pt
  work area it opens at the work-area height and its body scrolls).
  Min sizes are small enough (480×420) to fit any supported display;
  at < 600 pt wide Settings' sidebar becomes a ComboBox page selector and
  field labels stack above controls, and Glossary's table drops the Note
  column (shown in the editor card).
  Tested in the harness at 125% zoom with a 768-pt simulated work area:
  footer buttons and focus rings inside the clip rect.
- **One sizing path**, `apply_window_size`, sends `InnerSize` only on
  change and before `Visible(true)` on summons. Because macOS applies it
  asynchronously, the real guarantee is layout: footer-first + scrollable
  body, so a frame drawn at the *old* size is roomier or scrolls, never
  clips an action.
- **On-screen guarantee via the platform work area**: new
  `Platform::work_area_at(point) -> Option<Rect>` — macOS
  `NSScreen.visibleFrame` of the screen containing the window, Windows
  `MonitorFromPoint` + `GetMonitorInfo.rcWork` (both via the FFI already
  in `src/platform/*`), `None` on Linux. Every transient resize clamps
  height to that work area and, if the window would extend past it,
  moves it inside (8px margin). With `None` (Linux) placement is
  unchanged from today (platform scope). Verified in the native
  spike on a secondary display (macOS).

## 4. Window-by-window UX

### 4.1 Picker (the 95% path)
- **All 8 actions visible** (B1) in two labelled groups, `Translate to`
  (1–5) and `Transform` (6 Fix grammar, 7 Rewrite, 8 Custom…), rows 32px
  (30 compact). Row: number cap, label, `Last used` pill, muted language
  code. When space is short, the code drops first, then the pill; the
  label truncates last. Slot 8 has a chevron (it opens an editor rather
  than sending).
- **Rows deliver what they name** (B4): `Action::Translate` gains
  `label: Option<String>`; picker passes the slot label; translator falls
  back to `label_for_code` only for `None` (CLI). Tested with two `de`
  slots.
- Source card: `Clipboard` or `Selected text` (new `SourceKind` on
  `PromptModel` — the selection hotkey restores the old clipboard, so
  "clipboard" would be untrue) · language pill · char count; 2-line
  preview in body font; large-paste warning as a warn pill in the card
  header: `Large — you'll confirm first`.
- Glossary: one muted line with a book icon, `Possible glossary matches:
  Rechnung → invoice, Berlin → Berlin +2` (B10).
- **Send and delivery in words, before the actions**: a row between the
  source card and the slot list (outside the scroll area, so always
  visible; first in reading and focus order after the source). For the
  provider's **default origin** the destination is a muted inline label;
  a **custom origin** gets the emphasized treatment below. Left:
  `Sends to api.anthropic.com`
  (validated origin incl. non-default port; for a non-default origin the
  full origin is shown — wrapping to at most two lines, then
  middle-ellipsized with the full value in tooltip and a11y name, plus a
  focusable `Details` disclosure that shows the full origin inline for
  keyboard users);
  right a checkbox **Review before copying** (remembered for the
  session, default off; tooltip: "You see the result after it's sent,
  before it's copied"). Holding Shift forces review on for that
  pick — the box shows checked with a `⇧` badge while Shift is held;
  Shift never turns review off. At compact width the two stack.
- **Compression order** when height is short (small display, 125%
  zoom, long glossary line): 1) the glossary line is hidden (its count
  moves into the source card header as `Glossary 3`) and held work moves
  into the window header's right slot; 2) preview shrinks to 1 line; 3) group headers
  become 4px gaps; 4) only then does the slot list scroll (visible
  scrollbar; focused row always scrolled into view). The destination /
  review row and hints are never dropped vertically. Horizontally,
  hints drop lowest-priority items first; buttons never wrap and each
  window has a min width that fits them. Tested by rendering at 125%
  and asserting every row's and button's rect lies inside the window's
  **clip rect** at its own size (≥ 480 pt). Frames drawn at a smaller,
  stale size are covered by the fallback contract below, not by this
  assertion.
- **Minimum geometry contract** (tested envelope: widths 460/520,
  zoom 1.0/1.25 via `ctx.set_zoom_factor`, glossary on/off, held-work
  control on/off, a long two-line custom origin, longest default labels
  — all combined): when ≥ 480 egui points of height are available, all eight rows must be visible without scrolling (asserted
  in tests at normal + compact density and 125% zoom with glossary
  hits); below that, the pinned destination/review row and hints stay
  visible and every row is keyboard-reachable with scroll-into-view
  (asserted).
- **No stale frames**: while visible and transitioning to a larger
  state, the app keeps drawing the *previous* state's content until
  `viewport().inner_rect` reports the target size (bounded at 150 ms,
  after which it draws the new state with the compression rules); the
  retained frame is non-interactive. Size is judged from the content
  rect egui actually lays out in (not `inner_rect`, which egui-winit
  derives from window position — unavailable on Wayland). Tests assert
  painted focus rings and clickable footers inside the clip rect.
- **Tiny layout** for any frame under 260 pt tall (in practice only a
  stale frame during an async resize, e.g. at the 176-pt translating
  size): no header, no source card, no banner (held work collapses to a
  a compact `Held (2)` pill on the destination line, still a button),
  a single 28-pt line `Sends to <origin,
  ellipsized> · ☐ Review`, the focused row, and `↑↓ more · Esc`. Tested
  at exactly 176 pt: destination, review checkbox, the focused row with
  its focus ring, and the hint line all lie inside the clip rect. Scrollbars
  use egui's **solid**, `VisibleWhenNeeded` style
  (not the floating style, which fades at rest).
- Hints: **`1–7 send now`** (body-strong, ink) `· ↵ sends focused · 8
  opens editor · hold ⇧ to review · Esc close` (ink_3). `Last used` is
  recorded only when a send is actually dispatched (after size-confirm),
  not on pick (B19); when the source is over the size
  threshold the first hint reads **`1–7 send (you'll confirm first)`**. The send hint and destination outrank
  glossary matches and char counts visually.
- Inline replace uses the last *inlineable* action (tracked separately
  from `last_slot`), so a Custom send never breaks the inline hotkey.
- Vocabulary everywhere: **Send** (commit), **Review before copying**
  (checkbox), **Review result** (window).
- Empty source: empty state "Nothing to translate" / "Copy some text, or
  select text and press <selection hotkey>." (hotkey from config; clause
  omitted if disabled).

### 4.2 Custom instruction
- Subtitle "Custom instruction" (B10). Multiline field ("Describe what
  to do with the text…"), presets as pills (click fills the field, focus
  stays), 2-line "Applies to" preview. It receives a plain boolean for
  review (checkbox value, or on if Shift was held on 8) and shows the same
  checkbox (editable until Send). Footer: `Sends to …`, a Secondary
  `Close` button and the Primary `Send`; hints `⌘↵ send · Esc close`.
- Custom is an editor, not a disposable picker: like the editor windows
  it **doesn't dismiss on blur** (it drops always-on-top while
  unfocused so it doesn't float over other apps); the draft is only
  discarded by Close/Esc. Cancel on a size-confirm opened from Custom
  returns to Custom with the draft (`ConfirmingSize` carries
  `custom_draft`), and that size-confirm also stays on blur. Tested:
  held result A + Custom draft for B + blur + return → both intact; 401 →
  Settings → Retry with the original source.

### 4.3 Translating
- 520×176. Header "Translating to English". Stock egui `Spinner` in
  `accent_text` next to "Working…"; reduced motion → no spinner, static
  label. Muted `provider · model · 1.4s`. Footer `Esc cancel`
  + Secondary Cancel. A11y "Translation in progress" kept.

### 4.4 Review result
- Header "Review result · Translate to English". Scrollable result card
  in a reading style (14px, 1.45 line height, selectable), `98 → 101 chars`, collapsible **Source**
  (collapsed by default, remembered for the session). Footer hints `↵ copy
  · Esc later`; buttons **Discard** (Danger ghost), **Later**
  (Secondary), **Copy** (Primary). Esc = Later — non-destructive, the
  result goes to Held work; only the Discard button discards.
- **Every copy failure lands here** (B7): auto-copy or review path, the
  app shows this window with an error banner "Couldn't write to the
  clipboard. Try again, or select the text and copy it manually." Copy
  stays enabled. History insert only after a successful copy (unchanged).

### 4.5 Size confirm
- Warning banner `Large clipboard — 4,560 characters` (or `Large
  selection`). Body: "**Translate to English** sends this text to
  **api.anthropic.com**." (`SizeConfirmModel.destination`). 3-line
  preview. Under the Primary `Send`: "Result is copied to your
  clipboard" or "You'll review the result before it's copied" (locked
  value, not editable here). Hints `↵ send · Esc cancel`.

### 4.6 History (editor window)
- Header row: search field (icon, clear, ⌘F) + pill derived from stored
  rows: `5 entries · text encrypted` / `metadata only` / `text encrypted
  where stored`.
- Bounded master/detail: list ≤55% of height with its own scroll; detail
  card gets the rest with its own scroll.
- Rows (full width, 40px): action pill (`DE → EN`, `Grammar`, `Rewrite`,
  `Custom`), one-line source, right-aligned relative time. Selection =
  `accent_soft` + left bar.
- Detail: **Result** first, then **Source** (body font, selectable;
  `Copy source` ghost link). Metadata-only rows: "Text not stored" and
  copy actions disabled.
- Footer: left `Delete` and `Clear all…` (Danger ghost); right `Close`,
  **`Copy result`** (Primary). Hints `↵ copy result · ⇧↵ copy source`,
  plus `⌫ delete` only while the list has focus (the Delete button is
  the always-visible route).
- **Shortcuts never collide with text editing.** Non-destructive
  commands use keys a single-line search field doesn't need: ↵ copy
  result, ⇧↵ copy source, ↑/↓ select, ⌘F search, Esc clear-search-then-
  close — they work from search or list. Search uses
  `TextEdit::return_key(None)` so Enter is routed to the command and
  focus stays. **↑/↓ have one owner**: while History is open they're
  removed from the raw input in `raw_input_hook` (before egui computes
  spatial focus direction at pass start) and delivered as History
  selection commands — the launcher convention; Tab / Shift+Tab move
  focus. Enter/Space still activate whichever button actually has
  focus. **Destructive commands never fire while any text field
  has focus**: Delete/Backspace deletes the selected entry only when the
  list (or nothing) has focus; in search they edit text. Bare `S`/`D`
  are retired. Clear all is button-only (+ `confirm_clear`).
- **R1: deleting an entry is button-only** (Delete button + confirm);
  the ⌫ shortcut ships in R2 only with confirmed list focus.
- **Single-entry delete is undoable** (R2): the row disappears at once and a
  toast "Entry deleted · Undo" (6s; ⌘Z only when the search field isn't
  focused — there ⌘Z is text undo) appears; the store delete
  is committed when the toast expires, another entry is deleted, the
  window closes, or the app quits (including the "Quit and discard…?"
  path) — tested, plus blur during the toast (History no longer
  dismisses on blur, so the toast stays). Selection moves to the next row. Tested with a focused,
  non-empty query (Backspace edits the query; no entry deleted), and
  with Enter in the **same event batch** as an IME Commit in both orders
  (accepting a candidate never copies a result).
- Selection is by entry **id**: if filtering hides it, the first visible
  match becomes selected (highlighted, detail updates, scrolled into
  view); no matches → actions disabled. After Delete, the next row is
  selected.
- Copy failures keep the window + selection with an inline error banner
  (B13); a successful source copy shows "Source copied".
- Clear all honours `confirm_clear` via `confirm_modal`.
- Distinct states: "No history yet" (prompt hotkey), "No matches for
  'xyz'" (Clear search), "History is off" (Open Settings), "History
  couldn't be read" (persistent error banner).

### 4.7 Setup wizard (editor window)
- One scrolling page, footer pinned (B2): Cancel + one Primary that
  reads `Verify` → `Verifying…` (spinner, disabled) → `Save & finish`.
- **1 · Provider**: 2-column equal-width radio cards (name + descriptor:
  Recommended / GPT models / Gemini models / Runs locally / DeepSeek
  models).
- **2 · Credentials — storage first, then key** (B11): Keychain card
  (lock, "Saved securely for clipt9n") / Environment variable card
  (`$ANTHROPIC_API_KEY`).
  - Keychain → masked key field, eye toggle, "Get an API key ↗".
  - Env → no key field; a status row: "`$VAR` is set" (check) or
    "`$VAR` isn't set in clipt9n's environment. Set it where clipt9n is
    launched from, then relaunch clipt9n." Verify disabled while unset.
    Switching to Env clears a typed key.
  - Ollama: the key field stays but is **pre-filled** with `ollama` and
    explained ("Local Ollama ignores the key; this placeholder is stored
    like any key"). A true keyless mode needs a config/CLI migration and
    is deferred (§6).
  - **Advanced** (collapsed): Model and Base URL, prefilled from the
    current config when re-running for the same provider, else provider
    defaults — re-running no longer silently resets them (B11).
  - Same-provider re-run: a third storage card **Keep current key**
    (pre-selected, naming the current storage — Keychain / env var /
    file) preserves storage, account and env-var name exactly; Keychain
    is offered only when available.
  - **Origin consent before Verify**: if Base URL's origin differs from
    the provider default (and isn't loopback for Ollama), a required
    checkbox "Send my API key to <origin>" appears above Verify, mirroring
    Settings' `provider_origin_change_confirmed`. The consent stores the
    exact origin it was given for and is cleared when the origin changes.
  - `SetupVerificationScope` grows `model` and `base_url`, so Verify and
    Save use the same snapshot and any edit invalidates a pass (existing
    mechanism, extended).
- **3 · Verify** — one check, the one that matters: a single sample
  translation through a new one-shot `LlmProvider::verify_sample()`
  (no retry policy; fixed built-in prompt "Reply with: OK"; no user
  templates or glossary). Token caps are adapter-specific: Anthropic
  sends `max_tokens: 16` (required by its API); the OpenAI-compatible
  adapter sends **no** cap (o-series models reject `max_tokens` and count
  reasoning tokens in the replacement) and relies on the tiny prompt.
  Disclosed before Verify: "Sends one short test request to <model> at
  <origin>." Status row: idle / spinner / "Test reply received" (check) /
  error. The reply is decoded with the **production decoder** and
  success requires non-empty text; the status reads "Test reply
  received" (not "works"). Output isn't capped on OpenAI-compatible
  endpoints and the disclosure says so ("a short test request; reply
  length isn't capped"). A `200` with HTML or another
  shape fails with "The endpoint answered, but not like <provider> —
  check the base URL."
- `/models` is removed from onboarding entirely (no diagnose link in this
  release).
- Declining the test (checkbox "Send a test request", default on) turns
  the Primary into `Finish without testing` with "Key and model not
  tested" beside it. Custom-origin consent is required for Finish too,
  tested or not.
- Failure hints (`setup_error_hint`, from the sample's error):
  connection refused + Ollama → "Is Ollama running? `ollama serve`";
  404 / model not found → Ollama: "Pull the model: `ollama pull
  <model>`", others: "Check the model name and base URL" with Advanced
  opened; 401/403 → key rejected; 429 → rate limited / out of credits.
  Starting Verify scrolls the status row into view.

### 4.8 Settings (editor window)
- Left nav (Provider, Languages, Hotkeys, Behavior, Appearance), content
  scrolls, footer pinned (B8): `Open config.toml` (Ghost), Cancel, Save
  (Primary; disabled until dirty and valid); `Unsaved changes` pill in
  the content header when dirty.
- Forms use `field_row`; booleans are checkboxes; ≤3-option enums are
  segmented. The content scrollbar is always visible when the page
  overflows (B8).
- Provider: same storage-first rule as the wizard (B11).
- Languages: table `#`, Label, Code with headers; help fixed ("Slots
  1–5 are translation targets; 6–8 are Fix grammar, Rewrite and
  Custom.").
- Hotkeys: one card per hotkey — name, one-line description, combo as
  key caps, editor row; conflicts/unsupported keys as an inline banner on
  that card. The inline-replace card states its contract: "Sends the
  selection to <origin>, then pastes the result over it."
- Appearance: Theme (System/Dark/Light), Density, Show source preview.
- Errors as a banner above the footer.
- **Dirty dismissal** (B12): Esc / Cancel / native close with unsaved
  changes → `confirm_modal` "Discard unsaved changes?" (Keep editing —
  default / Discard). Clean → closes.

### 4.9 Glossary (editor window)
- Header: search + `Add entry` (**Secondary**, plus icon; a11y name "+
  Add entry" kept) + `N entries` pill. Save is the window's only Primary.
- Table with headers Source · Target · Scope · Note; scope pill (`All
  pairs`, `DE → EN`); always-visible muted icon buttons (pencil, trash)
  with tooltips; a11y "Edit <term>" / "Delete <term>" kept.
- Editor card below: 2×2 grid (Source, Target / Scope, Note), scope
  help, `Close editor` ghost button, footnote "Changes are written when
  you press Save." Footer Save Primary, disabled when clean; same dirty
  rule as Settings.
- Banners: load error, "comments will be dropped".
- External-edit conflicts: see §5 (`FileBaseline`).

### 4.10 Templates (editor window)
- Left list keeps short visible status labels ("default", "custom",
  "unsaved", "override off", "error") with a colour dot only as
  reinforcement; existing a11y labels; mono editor; variables as static code pills with tooltip
  explanations; `Edit | Preview` segmented; footer `Reset to default`
  (Ghost), Cancel, Save; same dirty rule. Save writes **only templates
  whose text changed** in this session (untouched overrides are left
  byte-for-byte alone), each with the §5 conflict check. **Partial-failure
  contract**: every changed file is preflighted (conflict check +
  writable parent) before the first write; if a later write still fails,
  the banner lists which templates were saved and which weren't, saved
  ones get fresh baselines and are **activated individually** (validated
  committed source installed per kind — `Templates::load` stops being
  all-or-nothing), and unsaved drafts stay in the editor. Override
  presence is tracked separately from content, so Reset removes an
  override even when it matches the built-in bytes.

### 4.11 Tray-hide modal
- Icon, title, body with the recovery command in a code pill, Cancel /
  Hide icon (Primary).

## 5. Behaviour fixes that the UI depends on

- **Focus loss never loses work** (B5): `dismiss_on_blur` no longer
  covers `Translating` or `ShowingResult`. On blur during Translating the
  window hides and `previous_app_pid` is cleared *before* results are
  drained (so completion never re-activates an app the user left); the
  job continues and the tray icon shows a busy status.
- **Completion doesn't clobber a newer copy** (best-effort, stated as
  such in code and README): `Platform::clipboard_revision()` returns
  macOS `NSPasteboard.changeCount` (Windows
  `GetClipboardSequenceNumber`; `None` elsewhere). The revision is
  captured **when the source is captured** (for selected text: after the
  previous clipboard is restored), so a copy made while drafting Custom
  counts. Before an automatic write it's re-read: same → write +
  notification; different → hold for review with "You copied something
  else meanwhile — result held". Where the revision is `None` the app
  compares clipboard text instead and, if unreadable, holds. Check and
  write aren't atomic across processes; the window is milliseconds.
- **Held work.** One in-memory list, `held: Vec<HeldWork>` — never
  persisted (consistent with "History stores only copied results"),
  uncapped, nothing is ever replaced or dropped implicitly. Two kinds:
  - `Result`: text + action + source (review-mode completions after
    blur, clipboard-changed completions, copy failures, Later/Esc in
    Review).
  - `Problem`: any failed job (401/403, 404, 429, network/timeout/5xx)
    with its original source, action and Custom instruction. Today
    non-401 failures only notify and dismiss; they now become Problems.
- **Two verbs everywhere: Later and Discard.** *Later* hides without
  losing anything (picker banner, Review result, Problem view, Esc in
  any of them). *Discard* is the only removal, always an explicit
  button. Copy removes a Result after a successful copy; a Retry that
  succeeds turns the Problem into a Result (held or copied per the
  normal rules); a Retry that fails updates the same Problem in place.
- **Getting back to it**: held work never steals focus and never blocks
  new work. Summoning (either hotkey) opens the picker for the *new*
  source with a single control in the header's right slot, **`Held (2)`**
  (for one item it names it: "Result ready" / "Key rejected"). It opens
  the **Held work** view: newest 5 with "+N older" (expandable), one
  explanatory line ("Results and failed requests wait here until you
  copy, retry or discard them"), and per item: Show (→ Review result /
  Problem view), Copy, Retry, Open Settings, Discard. **Back / Esc**
  returns to the picker session it came from (same source, focus and
  review choice). The control is shown on the empty-source picker too, so
  it's reachable with an empty clipboard and the tray hidden. The tray
  (when visible) mirrors it as a status + "Held work…" item. One
  notification per hidden completion that needs action.
- **Problem view** — original action + source snippet, a plain cause
  and one Primary action: 401/403 "<origin> rejected the API key" → Open
  Settings; 404 "Model or endpoint not found" → Open Settings; 429 "Rate
  limited or out of credits" → Retry; network/timeout/5xx "Couldn't
  reach <origin>" → Retry. Secondary: Later, Discard (danger ghost),
  `Copy original text`. Retry always states the *current* destination
  first ("Retry Translate to English — sends to api.openai.com") and
  never runs automatically. Retry goes through the same destination and
  size rules as a fresh send; if the origin changed since the failed
  attempt, both are shown. Sources live in memory until quit; the
  Problem view says so (it matters for the Env path that needs a
  relaunch).
- **Inline-replace failures** settle the job to Idle *before* notifying
  (today a 401 there leaves the app stuck in `TranslatingInline` because
  the wizard refuses busy states). A 401 adds a repair-only Problem (no
  Retry — it would need the old paste target) and notifies "API key
  rejected — open Settings"; other inline failures notify as today.
  Inline never re-pastes. Tested: after an inline 401 the next hotkey
  works.
- **A hidden running job is always reachable**: summoning while a job
  runs re-shows the Translating window (progress, elapsed, Cancel); the
  tray shows "Translating… — Show / Cancel".

  | State | Blur | Completion | Failure (incl. 401) | Copy fails |
  |---|---|---|---|---|
  | Picker | dismiss | – | – | – |
  | Custom | stays (editor-like; drops always-on-top) | – | – | – |
  | Size-confirm (from picker) | dismiss | – | – | – |
  | Size-confirm (from Custom) | stays | – | – | – |
  | Translating, visible | hide, clear `previous_app_pid`, keep job | auto-copy (revision check) or show Review | show Problem view | show Review + error |
  | Translating, hidden | – | auto-copy (revision check) + notify, or hold Result + notify | hold Problem + notify | hold Result + notify |
  | Review result / Problem view | hide → Later | – | – | Review stays, error banner |
  | Settings, Setup, Glossary, Templates | stay (unchanged) | – | – | – |
  | History | **stay** (added to the `dismiss_on_blur` exceptions; today it vanishes on blur) | – | – | – |

- Tray/menu actions (Settings, Glossary, …) are **not** blocked by held
  work (it lives independently of the window); only by a dirty editor,
  a visible Review/Custom, or a job in flight (§ Open work).

- **401 repair against the current connection** (B6): settle the job,
  show the Problem view (or hold it), and on **Open Settings** open
  Settings › Provider with the *current* provider,
  endpoint, model and storage (not the wizard, which starts from
  defaults). Banner + focus by storage: Keychain/file → "<origin>
  rejected the API key (401). Enter a new key and Save; your next
  translation confirms it." with the key field focused; Env → "<origin>
  rejected the key in `$VAR`. Update it and relaunch clipt9n, or store a
  key in the Keychain instead." with a `Use Keychain instead` button. The
  text is not re-sent automatically. If an editor with unsaved work is
  open, the Problem is held and the editor keeps focus.
- **No silent overwrite of external edits** (B18, B20): one
  `FileBaseline { bytes_hash, mtime }` captured from the bytes the app
  actually **loaded or last committed** (not at window open). All app
  writes *and deletes* (Settings, Setup, Glossary, Templates incl.
  template Reset's `remove_file`) go through one serialized
  `atomic::commit(path, baseline, Write(bytes) | Remove)` that re-checks
  the baseline immediately before each rename/remove. `ConfigCommitter`'s
  credential rollback is kept, but its file rollback after a
  directory-sync failure now restores **only if disk still matches the
  bytes just written**; otherwise it leaves disk alone and reports the
  recovery state. `Overwrite` writes only over the disk version the user
  saw in the conflict banner (re-checked). Tests include an external save
  between write and rollback. On mismatch nothing is written, the
  draft is kept, and a conflict banner offers `Reload from disk`
  (confirm discard), `Overwrite` (explicit) or `Copy my version`. Tests:
  external edit before open, after open, and between two renames of a
  multi-template save. Residual risk, stated in code: an external write
  in the instant between check and rename — the same window every text
  editor has (backlog §9).
- **Selection capture avoids degrading the clipboard** (B21, best-effort): before the
  synthetic copy, `Platform::clipboard_is_plain(&self) -> Option<bool>`
  inspects the pasteboard types (macOS `NSPasteboard.types`, Windows
  `EnumClipboardFormats`). It **fails closed**: unless the clipboard holds
  exactly **one item** (macOS `pasteboardItems.count == 1`) whose types
  are all plain-text representations, or is genuinely empty (zero
  items), both callers of the shared capture path
  (selection → picker and inline replace) refuse to capture; no send is
  armed against the old clipboard. The picker opens with an info banner "To keep your clipboard intact, copy the text yourself
  (⌘C), then press <prompt hotkey>." The format inspection and the snapshot must belong to the same
  `clipboard_change_count`; after the copy delay, if the count moved by
  more than the synthetic copy (another app wrote meanwhile), the app
  **skips both the restore and the send** (success and error paths) and
  says so — best-effort, tested with a concurrent write on both paths. Revision
  counters can't prove *who* wrote (a no-op copy plus one unrelated
  write looks identical), so no attribution claim is made; the
  attribution race during the copy delay is pre-existing and stays in
  the backlog (§9) for clipboard-free capture. Linux keeps today's capture behaviour (platform scope).
- **Open work is protected** (B12): every entry point that replaces the
  window — tray Hide icon, Settings, Setup, Glossary, Templates, History,
  Quit — goes through one `guard_open_work()`, keyed on **work ownership,
  not window name**: a dirty editor, a Review result, a Custom draft
  (including one parked in a Custom-origin size-confirm), or a job in flight → focus that window
  instead. Held (hidden) work survives window changes, so it doesn't
  block. Quit with any unsaved or held work asks once ("Quit and discard
  …?"). Tested per entry point.
- **Keyboard precedence** (one winner, decided before widgets run):
  0. An open popup (ComboBox list, tooltip menu) owns Esc/arrows/Enter
     (preserving today's "dropdown swallows Esc" rule in Settings).
  1. Open modal — its focused button owns Enter/Space; Tab/Shift+Tab
     cycle within it; Esc = safe action; everything else ignored.
  2. IME preedit non-empty — all keys go to the IME.
  3. A focused **button** (incl. destructive ones) owns Enter/Space; the
     window's Enter command doesn't run. Hints change with focus
     (e.g. "↵ Delete" while Delete is focused).
  4. A focused multi-line field owns Enter (Custom: ⌘↵ sends).
  5. Window commands (picker 1–8/Enter on focused row, History ↵ ⇧↵ ↑↓
     ⌫, Esc). History rows are clickable responses, so list focus is its
     own case: Enter copies the selected result, Space selects; egui's
     synthesized click on a focused row is consumed by the router.
     History's arrow ownership applies only when focus is on the search
     field, the list or nothing, and yields for Shift+arrows (text
     selection) and during IME preedit.
  This is one `route_keys(focus_kind, events) -> (Command, kept_events)`
  function called **from `raw_input_hook`**, using the focus kind
  recorded at the end of the previous pass: events it assigns to a
  window command or to the IME are removed from the raw input, so stock
  widgets never synthesize a click from them. Ambiguous batches — a
  focus change (Tab, pointer press) and Enter/Space in the same batch —
  drop the Enter/Space **and disarm it through release**, so holding it
  can't activate the newly focused control on repeat. Every intentionally
  suppressed activation key is disarmed the same way. Queued commands
  carry the view id that accepted them and are dropped if the view has
  changed. Tests: a table test, plus
  kittest tests that pass events through the hook function before
  `harness.run()` with real focused buttons — IME commit + Enter,
  repeats, and Tab+Enter in one batch.
- **One command per key press** (B14). `KeyArming` sits in
  `raw_input_hook` and is driven by a single owner: `ClipApp::execute`,
  the one function every command (pick, send, copy, delete, discard,
  close, confirm) passes through before its side effects, whatever
  triggered it — key, pointer, button or AccessKit. When a command
  executes, every commit key (Enter, Space, digits 1–8, Delete,
  Backspace) that is physically down — per `KeyArming`'s **own** down
  set, maintained from the raw events *before* any filtering (egui's
  `keys_down` only sees surviving events) — is **disarmed**; press
  events for a disarmed key are dropped until its release is observed.
  No need to know which input fired the command (egui's `clicked()`
  can't tell), and a held key can't fire a second command in the same
  state (History delete) or the next one (picker → confirm → review).
  Same-frame duplicates collapse (first command wins; `execute` ignores
  further commands in that frame). Text input is untouched
  (`Event::Text`), and while IME preedit is non-empty (tracked from
  `Ime::Preedit`/`Ime::Commit`, since native forwarding doesn't send
  Enabled/Disabled) nothing is executed by Enter and arrow/Enter keys go
  to the IME. An Enter that **commits** a candidate is treated like an
  executed command for arming: it's disarmed through its release, so a
  repeat in the following frame can't copy from History. Tests:
  unit tests with native-shaped repeats; app tests feeding events
  through `KeyArming::filter` (egui_kittest skips `raw_input_hook`) for
  same-state delete, modal opening, focus change, IME commit with Enter
  in the same batch (both orders) and a repeat in the next frame. Known
  limitation: a key held through blur and refocus looks new to winit.

## 6. Non-goals (explicit)

- Keyless Ollama (`api_key.source = "none"`): needs a config migration
  and a shared GUI/CLI resolver; deferred.
- Inline-replace safety model (`desktop_io` selection revalidation,
  opt-in default, size guard on that path) — separate work; only its
  Settings card copy changes.
- A "Test connection" button in Settings (a `/models` probe would
  over-promise; the next translation is the honest test).
- Template line numbers, insert-variable-at-cursor, custom-instruction
  history, hover-only actions.
- RTL bidi shaping (egui 0.38 limitation; README states it).

## 7. Phases (each ends with fmt, clippy -D warnings, all tests green and a screenshot pass)

Two releases: **R1 = phases 1–2** (safety and behaviour — hold / reopen
/ copy / retry, file conflicts, key arming, 401 — shippable on the
current visuals; History's undoable delete and the tray mirrors land in
R2), **R2 = phases 3–8** (visual and layout). Native
chrome (phase-1 spike → phase 5) is separable and never blocks R1.

1. **Native spike** (before any repainting): runtime decoration toggle
   plus `ViewportCommand::WindowLevel(Normal)` for editors (the viewport
   is built `always_on_top` in `src/main.rs`; editors must not float
   over other apps) and `AlwaysOnTop` again for transient states;
   native-close interception vs tray Quit; minimize **disabled** for
   editors — applied *after* `Decorations(true)`, since winit restores
   the minimize style bit when decorations are enabled; tested across
   repeated transitions (`EnabledButtons` without minimize — the app has no Dock
   presence to restore from); frame-inset-aware clamping (outer size =
   inner + insets) and resetting editor min-size on return to transient
   states; mixed-scale displays; focus restoration to the previous app; bringing a guarded window forward; AccessKit `live` on
   a banner. macOS is the gate; Linux and Windows are compile-checked in
   CI; Linux window/clipboard behaviour is out of scope (unchanged). Fallback if decorations misbehave:
   chromeless editors with the drag header and an explicit Close button
   (no custom resize chrome).
2. **Behaviour fixes** (§5, B4, B7, B11 logic) with tests.
3. **Foundations**: fonts, palettes + contrast tests, `Visuals` for stock
   widgets, focus ring, components; a control-gallery render (rest /
   hover / focus / disabled × dark / light) reviewed before moving on.
4. **Picker, Setup, Review** in both themes at 100% and 125% zoom; then
   Custom, Translating, Size-confirm; transient sizing + header drag.
5. **Editor windows** per the spike; History.
6. **Settings** (incl. `ui.theme`).
7. **Glossary, Templates, tray modal**.
8. **Docs**: screenshots, README (hints, RTL note), CHANGELOG.

## 8. Accessibility & verification

- Every control keeps role + name + state; existing kittest label
  queries are preserved or updated in the same commit to equally
  specific names. Keyboard paths unchanged apart from the documented
  history focus contract.
- Status/error banners and verification rows set AccessKit
  `live = polite` (prototype first in phase 2; if VoiceOver doesn't
  announce it, move focus to the error banner instead).
- The control-gallery and window screenshot tests run **without**
  `allow_missing_glyphs`, so any tofu in UI chrome fails the test.
- Screenshot harness: every window × dark/light, control gallery,
  125% zoom variants via `ctx.set_zoom_factor` (real zoom, not just pixel
  density), CJK / Arabic / emoji fixtures (harness lacks system
  fonts, so the native check is the real multilingual gate).
- **Native macOS pass** (release build): both hotkeys at normal and
  compact density on a ≤800px-tall display; no clipped footer mid-resize;
  editors move/resize/close natively and close respects dirty state;
  theme follows System; VoiceOver reads slot rows, checkboxes, history rows
  and setup errors; reduced motion; CJK/Arabic/emoji render; switching
  apps mid-translation still delivers (auto-copy) or offers the result
  (review); IME composition in search and custom fields.
- Done = **B1–B21** resolved (B18–B21 safety checks are mandatory),
  all checks green, independent review reports no P0/P1. Secondary
  polish may be deferred; safety may not.
- Glyph policy: UI-chrome tests are strict (no missing glyphs);
  multilingual fixtures are separate and allowed to miss glyphs in the
  harness (no system fonts) — the native pass gates them.

## 9. Pre-existing platform risks (backlog, not regressed by this plan)

Found during plan review; they predate this work, aren't made worse by
it, and need platform engineering rather than UI work. Each gets its own
issue:

- Synthetic-copy capture can't attribute the copied text to the
  selection if something else writes during the copy delay, and briefly
  owns the clipboard; clipboard-free capture (macOS `AXSelectedText`,
  Windows UI Automation) would remove both.
- Check-then-rename file writes have an instant-wide race with external
  editors (shared by every text editor).
- Linux clipboard ownership (arboard handle lifetime) and Wayland
  show/focus/position limits.
