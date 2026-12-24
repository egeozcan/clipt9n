# Select and replace without the clipboard

Built together with two siblings. This one lands before `2026-12-24-your-own-actions.md`, whose copy, review and replace
shortcuts all use the capture and replace paths of this plan (`send_selection`). Highlighted text (`PRIMARY`) from such a
shortcut opens the picker on that action and sends nothing. Step 5 needs `Translator::run` and `Output` of `2026-12-24-checked-translations.md`; steps 1 to 4 don't.

## 1. Goal

1. **Read** the selected text through the OS where it reports the live selection (macOS Accessibility, Windows UI
   Automation and edit messages), otherwise by a synthetic copy that puts the clipboard back, rich content included.
2. **Replace** it in place: through the OS where the control has a safe way to do that, otherwise by paste,
   and on Windows and X11 too, where nothing is replaced today.
3. **Keep bold text, links and lists** where the app allows it.

What ships, stated plainly:

| | Read | Replace | Formatting |
|---|---|---|---|
| Native text fields, macOS | no clipboard | no clipboard | takes the format at the start of the selection |
| `Edit` / `RichEdit` fields, Windows (Notepad, dialogs) | no clipboard | no clipboard | same |
| Other native apps, macOS and Windows (Word, Pages, WPF…) | no clipboard if the app exposes its text | paste | plain text |
| Browsers, Electron apps (Gmail, Slack, Notion…), all native apps on X11 | copy, clipboard put back | paste | **kept**, if the HTML is simple (§6) |
| Editors with a built-in terminal (VS Code, JetBrains…) | copy, clipboard put back | macOS: paste. Windows, X11: the result is copied | plain text |
| Terminals | no clipboard (macOS: may copy) | never; the result is copied | – |
| Any selection with pictures or tables | as above | never; the result is copied | – |

**X11 `PRIMARY` is weaker than the promise suggested.** It holds the *last highlighted* text, not the current
selection (§2). It is used only where a copy is impossible (terminals, a clipboard that can't be put back), and
only in the picker, where the user sees the text, labelled `Last highlighted text`, before anything is sent.

What "clipboard put back" covers:

| | Put back | Lost | Still refused, clipboard untouched |
|---|---|---|---|
| macOS, Windows | formatted text and web content from Chrome, Safari, Firefox: the same bytes. Plain text and pictures as today | nothing | files; Office, LibreOffice, Pages; password managers; several items; over 4 MB; any other app's own format |
| X11 | text with HTML. Plain text and pictures as today | Chrome's and Firefox's extra data. A list item or table cell copied in Firefox can lose its list or table when pasted into Firefox | files, LibreOffice, any other format |

A paste leaves the result on the clipboard, as today. That is the safety net, not an accident.

**Non-goals.** Wayland (stays unsupported). Turning on accessibility in other apps (§8). Mixed formatting in Word, Pages,
Notes or TextEdit (§6). Replacing from the picker (`Cmd+Option+Y` still copies the result). New config keys.

## 2. Evidence gathered for this plan

Run in Xvfb + openbox with Chrome 159, GTK 3, `xdotool` and small X11 programs:

- **`PRIMARY` goes stale in ordinary use.** After clicking into an empty field, after the page itself selects text, and in
  another tab, it still returned the old text. It also outlives focus.
- **Focus can change while waiting for keys.** With Alt+Tab held, the old window still had focus at the check and the other
  one once the keys were up. The same order is in today's Windows code: `paste_if_target_current_with` compares, then
  `send_keyboard_inputs_with` waits up to 500 ms.
- **A second `Ctrl+C` can land in a terminal pane** of the same window: X11 focus was unchanged, and the pane got it.
- **On X11 the check and the paste can be one step.** Focus was flipped between two windows every 0.3 to 3 ms. With a server
  grab around "read focus, keys and layout, send keys" (XTEST), 500 of 500 pastes reached the window that had been read. The
  grab lasted 0.1 to 0.2 ms on average, 5.5 ms at most. Without the grab, 2 to 16 of 500 missed. `xdotool`, 33 ms per
  check and key, missed 47 of 100.
- **XTEST sends a key, not a letter, so the keymap decides what arrives.** Pressing the first key that has `c` in *any*
  layout turned a copy into a paste over the selection (us + Turkish F), a page reload (German + Neo) and `Ctrl+I` (us +
  Dvorak). Looking in the active layout first fixes these, but not Russian active next to Dvorak or Neo: nothing was
  copied, or the page was gone.
- **XTEST is a keyboard of its own, with its own keymap.** The server switches to it at the first XTEST event. A keymap
  read before that describes the physical keyboard. With a layout set only there, as `xorg.conf.d` does, `ctrl:swapcaps`
  replaced the selection with "C", Turkish F pasted over it and Neo reloaded the page.
- The rule in §5.8 passed copy and paste in Chrome with 27 combinations of layouts and active layout, and with 12 device
  setups, among them `ctrl:swapcaps` everywhere and all three cases above; Caps Lock and Num Lock don't disturb it. In
  GTK 3 it passed 18 of 19; the exception is Russian as the only layout. `xdotool` works there, but fails in Chrome with
  only Russian or only Greek.
- While a grabbed hotkey is held, a synthetic `Ctrl+C` never reaches the app. **Today's Linux capture therefore fails
  unless the user lets go within milliseconds.** Fixed here.
- `owner(PRIMARY) & !resource_id_mask == focus_window & !resource_id_mask` identifies "same app" for Chrome and GTK.
- After `Ctrl+C`, Chrome keeps the selection, so a second copy just before the paste is a valid check.
- `xclip -t image/png` lists only `TARGETS, image/png`, yet answers a text request with the PNG bytes.
- Copied HTML with only its text nodes changed and pasted back into a `contenteditable` gave the same DOM
  (`<b>`, `<a href>`, `<ul><li>`, no added styles), and one `Ctrl+Z` restored the original.

From the code: inline replacement has no size check, macOS pastes after comparing window and element but not the selection,
`arboard`'s `set_html` on Linux offers only text and HTML, and logs go to stdout.

From documentation only, not from a run: all macOS and Windows behaviour below, and Firefox's format names.

## 3. The safety rule

> clipt9n writes only if (a) the window, and the element where the OS names it, still has focus, (b) no shortcut key is
> held (Windows, X11; §5.1), and (c) the text selected there **was read again and equals the captured source**. If any of these is unknown, the
> result goes to the clipboard and the user is told. It never guesses.

This replaces "same window and element" as the condition for a paste, so it is stricter on macOS as well. All waiting for keys
happens **before** the check. Between the last look at focus and the keystroke there is no wait (§5.1).

## 4. What the user sees

**Picker from selection.** Unchanged, except that it also works when the clipboard holds formatted text or web content.
On X11 the source label is `Last highlighted text` instead of `Selected text` when the text comes from `PRIMARY`.

**Replace in place.** Success that the app confirmed is silent, as today. Otherwise one notification. None contains source
or result text.

| Outcome | Title | Body |
|---|---|---|
| Written in place, not confirmed | `Check the replaced text` | `The app did not confirm the change. The result is on your clipboard, the original text is in Held work.` |
| Same, but the user copied something newer | `Check the replaced text` | `The app did not confirm the change. The result and the original text are in Held work.` |
| Window or selection changed, or a key is held | `Result copied` | `The window or the selection changed, so nothing was replaced. Paste the result where you need it.` |
| Selection with pictures or tables | `Result copied` | `The selection contains pictures or tables that replacing would delete. Paste the result where you need it.` |
| Editor with a built-in terminal (Windows, X11) | `Result copied` | `This app has a built-in terminal, so clipt9n doesn't paste here. Paste the result where you need it.` |
| The app was asked twice what is selected and didn't answer | `Result copied` | `The app didn't answer, so nothing was replaced. Paste the result where you need it.` |
| Terminal, or no check possible | `Result copied` | `clipt9n can't safely replace text here. Paste the result where you need it.` |
| Maybe only the caret's line (X11) | `Result copied` | `clipt9n can't tell whether this text is selected. Select the text again with the mouse or keyboard and repeat, or paste the result yourself.` |
| Pasted, but the old text is still selected 0.3 s later (the app ignored it, or is slow) | `Check the replaced text` | `The app may not have accepted the paste. If the old text is still there, paste the result yourself.` |
| Paste sent, app can't confirm (browsers, X11). **Once per app and session** | `Check the replaced text` | `This app can't confirm a paste. If the text did not change, paste it yourself. The result is on your clipboard.` |
| Pasted, but without the formatting of the selection (§6) | `Replaced without formatting` | `The formatting or links of the text could not be kept. Undo brings the original back.` |
| Another program had the clipboard open for 0.2 s (Windows) | `Result copied` | `Another program was using the clipboard, so nothing was replaced. Paste the result where you need it.` |
| Result equals the source | `Nothing to change` | `<action>: the text stays as it is.` |
| Flagged by the checks | `Result not pasted` | as in checked translations; nothing is written |
| Clipboard changed / write failed | `Result held` | unchanged |

**Capture errors.** The title `No selected text copied` becomes `No selected text read`, and the picker banner says `was read`
instead of `was copied`. Reasons:

- `ProtectedField`: `this field is protected, so its text was not read` (the picker shows only this sentence, without
  "select the text and try again")
- `NoSelectedText`: `no text is selected`
- `AppReportsNoSelection`: `the app says that nothing is selected; if that is wrong, copy the text yourself`
- `KeysHeld`: `a key is still pressed; release all keys and try again`
- `AccessibilityPermissionDenied` (macOS, asked before anything else): the notification says `Accessibility permission is not granted`,
  the picker also where to turn it on. Without the permission every question to the OS stays unanswered, which would read as
  "no text is selected"
- `ClipboardNotPlain`, reworded: `the clipboard holds content that clipt9n can't put back, so it was left untouched`

**Long selections, one rule for both plans:** above `[ui] confirm_size_threshold`, Replace asks first, however many
parts there are. It opens the ordinary size confirmation for the action that was asked for: Enter sends, Esc doesn't. Its
result line reads `The selection stays as it is. The result is copied to your clipboard`, because the target lost
focus. From there it is a normal picker job: progress, parts, Review, retry. At or below the threshold nothing asks. This
supersedes "over the threshold **and** more than one part" in checked translations §2.5; its flow test becomes 2,001 asks,
2,000 does not. `SizeConfirmModel.parts` works as designed there.

**The original.** A paste and the Windows edit message are ordinary undoable edits. macOS documents no undo guarantee for
accessibility writes. So the original is kept in memory:

- after a replacement: tray menu item `Copy last replaced text`, until the next replacement or quit;
- after an **unconfirmed** write: in Held work, like any held item, with the status `Original text` and Show, Copy and Discard.
  Its banner in Review: `This is the text before the last replacement.`

*With a hidden tray icon* there is no menu item, so a confirmed replacement leaves the app's own undo, and History if it is on.
If the app has no undo and History is off, the original is gone. The README says so where it explains hiding the icon.

**Settings › Hotkeys**

- Translate selection: `Reads the selected text, then opens the picker. The result goes to your clipboard.`
- Replace inline: `Sends the selected text to {origin} and puts the result in its place.`
- Copy delay (both), new help text: `Used only in apps where the selection has to be copied.`

**README, new paragraph under "Replace":**

> Where an app makes its text available, clipt9n reads and replaces the selection without touching your clipboard. In
> browsers, Slack and most other apps it copies the selection and then puts your clipboard back, including formatted text and
> web content. If the clipboard holds files, Office or LibreOffice content, something from a password manager or another
> app's own format, clipt9n leaves it alone and asks you to copy the text yourself. On Linux, text, pictures and HTML are put
> back, but not the extra data Chrome and Firefox add; a list item or table cell copied in Firefox can lose its list or table.
> clipt9n never replaces text in terminals, in selections with pictures or tables, or, on Windows and Linux, in editors with a
> built-in terminal. There it copies the result.

## 5. Design

### 5.1 New platform seam (`src/platform/selection.rs`, re-exported from `platform`)

```rust
pub struct NativeSelection {
    pub text: String,
    /// UTF-16 (start, length) in the control, where the OS reports it.
    pub range: Option<(usize, usize)>,
    /// The OS says the text is selected in the focused control now. False for PRIMARY.
    pub focused: bool,
    /// `write_selection` may be tried here.
    pub writable: bool,
    /// Web content, or text with something embedded in it: only a copy shows what else is selected.
    pub web: bool,
    /// `text` may be a part of the selection (editors in web pages): only a copy has all of it.
    pub may_be_cut: bool,
}
pub enum SelectionRead { Text(NativeSelection), Protected, Empty, Unavailable } // Empty: the control answers "nothing selected"
/// Keystrokes that are harmless in the focused app.
pub enum Gestures {
    CopyAndPaste,
    CopyOnly(NoWrite), // copy once, never again and never paste: macOS terminals (Unsafe); editors with a terminal
    Neither,           // terminals on Windows and X11: Ctrl+C is an interrupt
}
/// Why nothing may be written; picks the notification.
pub enum NoWrite { Unsafe, BuiltInTerminal, Objects, NoAnswer, NotAnnounced, OneLine }
pub enum NativeWrite {
    Replaced,     // read back and found
    NotWritten,   // provably unchanged; a paste may follow
    Refused(NoWrite), // provably unchanged; a paste would do harm
    Unconfirmed,  // sent, outcome unknown; nothing more may be written
}
pub enum Chord { Copy, Paste }
pub enum ChordResult { Sent, KeysHeld, FocusChanged }
/// (format name, bytes) of a clipboard that can be put back.
pub struct RichClipboard(pub Vec<(String, Vec<u8>)>);

// Platform trait, all with safe defaults:
fn read_selection(&self) -> SelectionRead;                                          // Unavailable
fn read_selection_patiently(&self) -> SelectionRead;                                // the same, with a longer wait
fn gestures(&self) -> Gestures;                                                     // CopyAndPaste
fn write_selection(&self, at: &DestinationIdentity, expected: &str, replacement: &str) -> NativeWrite; // NotWritten
fn snapshot_rich_clipboard(&self) -> Option<(RichClipboard, Option<i64>)>;          // None; with its revision
fn restore_rich_clipboard(&self, saved: &RichClipboard) -> Result<(), TranslateError>;
fn keys_released(&self) -> bool;                                                    // true
fn note_stuck_keys(&self);                                                          // nothing; X11, once at start (§5.8)
fn note_released_keys(&self);                                                       // nothing; X11: a key that is up isn't stuck (§5.8)
fn send_chord(&self, chord: Chord, expected: Option<&DestinationIdentity>) -> Result<ChordResult, TranslateError>;
```

**Waiting and sending are separate.** `copy_selection_to_clipboard` and `paste_from_clipboard` no longer wait. `desktop_io`
polls `keys_released()` every 10 ms **before** it looks at anything: at most 1.5 s to read the selection, at most 500 ms
to check it again. `send_chord` never waits. It checks
identity, then keys, then sends, and gives up with `FocusChanged` or `KeysHeld` (`expected: None`, only possible at the first
copy, checks the keys alone):

| | Last check → keystroke |
|---|---|
| trait default, fakes | `active_destination_identity() == expected`, `keys_released()`, then copy or paste |
| macOS | the default. `keys_released` stays `true`: the events carry their own flags, and the app switcher changes focus only when `Cmd` goes up |
| Windows | full identity (UIA may take a while), then modifiers, then foreground and focus handle **once more**, then `SendInput` |
| X11 | under `GrabServer`: focus window, `QueryKeymap`, neutral XTEST release, keymap and layout, XTEST keys, ungrab (§5.8). No other program can move focus in between |

After the capture, `KeysHeld` counts as "changed" (`Different`, `TargetChanged`): with Alt down, a window switch is under way.

`DestinationIdentityInner` gains
`Windows { foreground: isize, focus: isize, process: u32, element: Option<Vec<i32>> }` and `X11 { window, client }`. `element` is
the UIA runtime id. It is `None` for browser engines and for `Edit`/`RichEdit`, where the window handle already names
the field. X11 focus `None` or `PointerRoot` gives no identity. `fn app_key(&self) -> u64` (process; on X11 the client's
resource base) serves the once-per-app hint. The trait doc changes from "exact element" to "as exact as the OS can tell;
replacing also needs the selection check".

`AttributedClipboardText` gains `html: CopiedHtml`, read inside the same locked session (Windows).
`enum CopiedHtml { None, Html(String), Unreadable }`: HTML that is there but can't be read may hold a picture, so it means
`Never(Unsafe)`, not "plain text". Asked for a format that it hasn't offered, Qt says yes and gives nothing. So an unexpected
answer on a clipboard that offers plain text only (`clipboard_is_plain`) is `None`.

### 5.2 Verified write (same file, pure, tested on every OS)

```rust
pub(crate) enum WriteCall { Done, Refused, MayStillArrive } // timed out: the app may still act on it
pub(crate) trait TextControl {
    fn selection(&self) -> Option<(usize, usize)>;
    fn len(&self) -> Option<usize>;
    fn text_in(&self, start: usize, len: usize) -> Option<String>;
    fn set_selected_text(&self, text: &str) -> WriteCall;
}
pub(crate) fn replace_verified(
    control: &dyn TextControl, expected: &str, replacement: &str, sleep: &mut dyn FnMut(Duration),
) -> NativeWrite
```

1. Read selection, length and the text in that range. Anything missing, or text ≠ `expected`, or a range that isn't as long as
   `expected` in UTF-16 units → `NotWritten`.
   This also proves that offsets mean what we think **before** anything is written.
2. Write once.
3. Poll for up to 250 ms. New length and new text at the old start → `Replaced`.
4. Length, text and selection all as before, and the call was not `MayStillArrive` → `NotWritten`. This is the "reports
   success, does nothing" app.
5. Anything else → `Unconfirmed`. There is no second write and no paste, so text is never inserted twice.

`Allowance` is the time for all of this: the write ends after 2 s, and what it did may be looked at for 0.5 s more. Without that
rest, a write that timed out could never be confirmed.

### 5.3 `desktop_io.rs`

```rust
pub enum CapturePurpose { Picker, Replace, Action { replaces: bool } } // Action: the shortcut of the user's own action
pub struct SelectionSnapshot {
    pub selected_text: String, pub html: Option<String>, pub target: DesktopTarget,
    pub last_highlighted: bool, // from PRIMARY: only the picker may use it
    pub maybe_unselected: bool, // maybe the caret's line: an action shows it in the picker first
}
pub struct DesktopTarget { identity: Option<DestinationIdentity>, recheck: Recheck }
enum Recheck {
    Native { range: Option<(usize, usize)> }, // read again through the OS; text and range must match
    Copy,                                     // copy again; text must match
    Never(NoWrite),
}
pub enum SelectionCheck { Same, Different, No(NoWrite), ClipboardChanged } // unknown = No(Unsafe)
pub struct Checked { pub selection: SelectionCheck, pub put_back_at: Option<i64> } // revision after the check's own copy
pub enum PasteDisposition { Confirmed, Sent, NotAccepted, ClipboardInUse, ClipboardChanged, TargetChanged, Unsupported }

trait DesktopIo {
    fn capture_selection(&mut self, purpose: CapturePurpose, copy_delay: Duration) -> Result<SelectionSnapshot, TranslateError>;
    fn write_selection(&mut self, target: &DesktopTarget, source: &str, result: &str) -> NativeWrite;
    fn check_selection(&mut self, target: &DesktopTarget, source: &str, copy_delay: Duration) -> Checked;
    fn write_clipboard_html(&mut self, text: &str, html: &str) -> Result<(), TranslateError>; // with §6
    fn paste_if_target_current(&mut self, target: &DesktopTarget, source: &str, written: Option<i64>) -> Result<PasteDisposition, TranslateError>; // written: revision of the result
    // write_clipboard, read_clipboard_text, clipboard_revision, clipboard_print unchanged
}
```

- `copy_selection(clipboard, platform, delay, request)` is **the copy route**, with every B21 guard (`capture_selection_with`
  stays as its test entry). New: the keystroke is `send_chord(Copy, identity)`. And
  `clipboard_is_plain() == Some(false)` now tries `snapshot_rich_clipboard()`; `None`, or a revision that moved, refuses
  exactly as today. A rich clipboard is restored through the platform. The request says whether HTML is wanted (Replace),
  and which destination has to have the focus (the check).
- **A slow copy is waited for.** The copy delay is the shortest wait. If nothing has arrived by then (the clipboard's revision,
  on X11 its owner), the copy route looks every 10 ms, up to 500 ms after the keystroke, and gives a late copy 50 ms to finish. A copy that
  arrived after the clipboard was put back would take its place for good. If nothing was copied, the clipboard isn't
  written at all (macOS, Windows; on X11 the probe has to go).
- **No keystroke of ours sets off a shortcut.** Before `Ctrl+C` and `Ctrl+V` all keys must be up on X11, the shortcut's own letter
  too. On Windows only `Ctrl`, `Alt`, `Shift` and the Windows keys: it compares the exact modifiers, and a letter that is still down
  changes nothing. On macOS nothing is waited for, because a keystroke brings its own modifiers. After 1.5 s (500 ms before a check) nothing is sent. Otherwise `Ctrl+Alt+Shift+C`, a shortcut of another action, would run it and send the text to its provider.
  For a shortcut on the bare keys, or a modifier pressed in the last moment (Windows), `own_keys.rs` marks the time from the
  keystroke to 300 ms after it, and to 300 ms after the end of the capture, check or paste that sent it: on Windows and macOS the
  shortcuts are reported on the main thread, which is busy until then. The hotkey handler in `main.rs` drops what is reported then
  for a shortcut on the C or V key. Any other one is the user's. A paste that isn't sent after all doesn't end the time of the
  copy before it. (With two Latin layouts that have C in different places, such as US
  and Dvorak on X11, a shortcut on the other key isn't recognised as ours.)
- `capture_with(open_clipboard, platform, purpose, mode, delay)` is the tree in §5.4. It waits for the keys, then takes the
  identity, and only then asks what the app is and what is selected. The keystroke goes to that identity or to nobody, so an app that gets the
  focus during the wait is never sent a `Ctrl+C` that was meant for another one. If the wait took more than 500 ms, the
  identity must also be the one from before it, otherwise nothing is read (`NoSelectedText`): whoever holds the shortcut that
  long means the window it was pressed in, and may have gone to another one since. Without a focused window (X11, Windows)
  `gestures()` is `Neither`. The clipboard is opened lazily, so a native read never touches it. `mode` is `--selection` (§5.9).
- `check_selection` waits for the keys first, then compares the identity: no keystroke goes to an app the user moved to.
  `Recheck::Copy` runs the copy route again, so it inherits its restore and foreign-write rules. No second
  clipboard state machine exists. A clipboard that can't be put back now, but could at capture, counts as `ClipboardChanged`;
  A control that doesn't answer the native read is asked once more with 1 s instead of 0.3 to 0.4 s; after that it is
  `No(NoAnswer)`, because silence says nothing about the selection.
- **A newer copy always wins.** The check says at which revision it left the clipboard, and only that change is let through. A
  revision that moves while the keys are waited for is a copy of the user: no keystroke, `ClipboardChanged`. Where there
  are no revisions (X11), contents are compared, and they are the same again after the check.
- `check_selection` also asks `gestures()` again: at capture the focus may still have been on its way to a terminal.
- `paste_if_target_current` is `send_chord(Paste, identity)`. It doesn't wait for keys, so no 500 ms can pass between the
  selection check and the paste. It only waits for the clipboard, see the next point.
- **On Windows a paste gets lost if anybody else has the clipboard open** when the app reads it: `OpenClipboard` fails, and
  `EDIT` and `RICHEDIT50W` then do nothing, without a word. So the clipboard has to come free first, within 0.2 s, and still
  hold the result: otherwise nothing is sent (`ClipboardInUse`, `ClipboardChanged` → hold). And Windows' own
  clipboard history service (`cbdhsvc`) opens it for about 0.5 ms, 200 to 220 ms after a change (measured on the CI
  machine, where the history isn't turned on). Written and pasted at once, the result is read long before that; the check's own copy is out of the
  way with the default copy delay of 80 ms. One of 150 to 280 ms, which would put the paste there, counts as 280 ms in the check
  (before that, 4 of 1486 pastes were lost with 190 to 212 ms).
- `same_text(a, b)`: equal after CRLF/CR → LF and dropping one trailing line break. Native writes compare exactly.
- After a paste with `Recheck::Native`, the OS is polled for 300 ms: source no longer selected or
  `Empty` → `Confirmed`, still selected → `NotAccepted`, no answer → `Sent`. No new look starts after 0.5 s, and
  one that has begun can take 1 s more. With `Recheck::Copy` the answer is `Sent`: another copy could
  overtake a slow paste, so none is sent.

### 5.4 Capture decision tree

```text
ensure_selection_access()                               no permission (macOS), Wayland, no X server, no XTEST: an error that says so,
                                                        before the clipboard is touched
wait for the keys → identity                            keys still held: a native read goes on, the copy route is KeysHeld
read_selection()                                        bounded: AX 300 ms in total, UIA 400 ms
├─ Protected                                → error ProtectedField, no copy, no paste
├─ Empty                                    → like Unavailable: some apps say so wrongly, a copy settles it.
│                                             Replace: a copy that may be the caret's line → AppReportsNoSelection,
│                                             Action: → maybe_unselected
├─ Text, focused                              the live selection
│  ├─ may_be_cut, and Picker or
│  │  gestures ≠ CopyAndPaste               → copy route; without a copy: its error
│  ├─ Picker                                → use it; clipboard untouched
│  ├─ writable                              → use it, Recheck::Native; clipboard untouched
│  ├─ gestures ≠ CopyAndPaste               → use it, Never (CopyOnly's reason, else Unsafe)
│  ├─ not web                               → use it, Recheck::Native, no formatting
│  └─ web                                   → copy route for the HTML; without a copy: use Text, plain, Never(Unsafe),
│                                             because the text doesn't show a picture in it. may_be_cut: the copy's error
├─ gestures = Neither                       → PRIMARY text, last_highlighted | none: NoSelectedText. No Ctrl+C
└─ copy route
   ├─ copied                                → use it, with HTML for Replace. Recheck:
   │                                          CopyOnly(why) → Never(why); whole-line copy → Never(Unsafe);
   │                                          HTML that can't be read → Never(Unsafe)
   │                                          a focused read has the same text → Native, else Copy
   ├─ ClipboardNotPlain, Picker, PRIMARY    → use PRIMARY, last_highlighted
   └─ otherwise                             → error; PRIMARY is not used
Replace, whatever the route: loses_content(text, html) → Never(Objects), unless it is Never already
Action: like Replace if it replaces, otherwise like Picker
```

- **`last_highlighted` never goes out unseen.** Replace in an X11 terminal opens the picker with the text instead of sending
  it; nothing could be replaced there anyway.
- *Whole-line copy.* JetBrains, Sublime and VS Code copy the caret's line when nothing is selected; pasting would then insert,
  not replace. A copied text that is one line plus one trailing line break, and that no native read or `PRIMARY` confirms,
  gets `Never(Unsafe)`. A real triple-click selection there costs one manual paste.
- *Caret line without a break.* CodeMirror 6 (Obsidian, Overleaf) copies that line without its line break and as plain text,
  like a selected part of a line in any text box. What the system says about the selection decides:
  - X11: apps announce what the user selects as `PRIMARY`. One line without HTML that it doesn't confirm → `Never(NotAnnounced)`.
    Text that a page selects by script isn't announced, so it is only copied, and the message says to select it again.
  - The system says that nothing is selected (macOS, UIA): one line without HTML, or a whole line, → `AppReportsNoSelection` for Replace.
    Other copies are used as before, because some apps say so wrongly.
  - Windows browsers are not asked (§5.7), so there the result is inserted at the caret. One undo removes it. The README says so.
  - An action's shortcut sends the text at once, whatever becomes of the result. So wherever the system's answer raises this doubt,
    it opens the picker with the text instead (`maybe_unselected`). If the system says nothing at all, there is no doubt to raise.
- *`loses_content(text, html)`* (in `markup.rs`, pure): the text contains U+FFFC, U+FFF9 to U+FFFB (RichEdit's table rows) or U+0007
  (Word's table cells), or the HTML contains `img`, `picture`,
  `svg`, `canvas`, `video`, `audio`, `iframe`, `object`, `embed`, `table`, `hr` or a form control. An `img` whose `alt` is
  only an emoji (Gmail, X) counts as text.

*Remote desktops and virtual machines* get `CopyOnly(Unsafe)` on all systems: what has the focus in there can't be told, and a
second `Ctrl+C` may stop a command. Known by name, so an unknown one is treated like any app.

*Editors with a built-in terminal* get `CopyOnly(BuiltInTerminal)` on Windows and X11. The OS names only their window, so
clipt9n can't see that the user has clicked from the editor into the terminal pane, where the second `Ctrl+C` would stop a
running command. The list is matched by exe name or `WM_CLASS`, ignoring case: Code, Code - Insiders, VSCodium, Cursor, Windsurf, Positron,
Trae, Zed, `jetbrains-*` and the JetBrains exes (idea64, pycharm64, webstorm64, phpstorm64, rubymine64, clion64, goland64,
rider64, rustrover64, datagrip64, studio64, fleet, jetbrains_client64), devenv, eclipse, pulsar, kate, kdevelop, dolphin,
geany, gnome-builder, emacs, gvim, Kiro, Antigravity, Neovide. macOS needs no such list: `Cmd+C` is not an interrupt.

### 5.5 Replace decision tree (`replace_selection_inline`, `finish_inline`)

```text
after capture:  last_highlighted            → picker, on the standard action that Replace would run (your-own-actions §3.4)
                over confirm_size_threshold → size confirmation, then an ordinary picker job
result has findings              → hold, `Result not pasted` (checked translations); nothing written, not even checked
result == source (same_text)     → "Nothing to change"; history as usual
write_selection                    only for Recheck::Native, and focus, range and text all match again
├─ Replaced                       → history, remember original; silent; clipboard untouched even if newer
├─ Unconfirmed                    → hold the original; copy the result if the clipboard is unchanged, else hold it too; notify
└─ NotWritten ↓
clipboard changed since capture    → hold (existing rule)
check_selection
├─ ClipboardChanged               → hold
├─ any other                      → write result (HTML + text if §6 produced it), history. The clipboard mark moves only to
│                                    `put_back_at`, the revision the check itself left; any other change is a newer copy
│    write failed / mark changed  → hold
├─ Same                           → paste → Confirmed / Sent / NotAccepted / ClipboardInUse / TargetChanged; remember original if the
│                                    keystroke was sent (NotAccepted too: the paste may still arrive)
├─ Different                      → "The window or the selection changed…"
└─ No(why)                        → "…pictures or tables…" / "…built-in terminal…" / "clipt9n can't safely replace…"
```

- **An empty result is a failed request**, for every action (`EmptyReply`, as in checked translations). `""` or a bare
  `Translation:` leaves nothing after the clean-up (nor does a reply of characters that show nothing, such as U+200B), and written in place it would delete the selection.
- **White space around the selection stays.** The provider's reply is trimmed, so in place of a whole line it would be joined with
  the next one. What is written in place or pasted gets the source's leading and trailing white space, and CRLF line breaks if the
  source has any. If the copy's HTML has paragraphs (`p`, headings, `blockquote`; `has_paragraphs`), at most one line break stays at
  the end: apps write an empty line after a paragraph, which would come back as an empty paragraph. Without
  them (VS Code, Monaco, Gmail) the user has selected the empty line, and it stays. At the start nothing is changed: from the end
  of one paragraph to the end of the next, Chromium copies one line break and pastes it as an extra empty paragraph, but without it
  the two would be joined. History, Review, held work
  and a result that is only copied stay trimmed. After a paste the clipboard keeps the text as it was pasted, because the app may
  still be about to read it; if nothing was pasted after all, it gets the trimmed one.
- Of web content, the captured text is what the system says is selected, not the copy: a browser may add a line break to it.
- `ClipApp` gains `last_replaced: Option<String>` (the tray item) and `paste_hinted: HashSet<u64>` (by `app_key`).
  `HeldKind::Original` holds the source of an unconfirmed write; Copy on it adds nothing to History, Quit treats it like any
  other held item.
- `TrayActivity` gains `replaced: bool` and the item id `clipt9n.replaced.copy`.
- History insertion moves out of `write_result_if_unchanged`'s success path to its callers (`schedule_history_insert`),
  once per delivery.
- A keystroke that fails with an error is told like `No(Unsafe)`; today it is only logged.
- The confirmed long selection is an ordinary picker job from then on, so cancel, retry and Review behave as for the
  picker (`send_selection`, for all shortcuts; `Job.replaces` picks the result line). A clipboard mark is taken before the
  window opens. If the text is one part, its formatting reaches the clipboard too (§6).
- `prompt::SourceKind` gains `LastHighlighted`.

### 5.6 macOS

- **One deadline per read**, 300 ms for all accessibility calls together. `AxSession` sets each element's messaging timeout to
  the time that is left, and the first timeout ends the read as `Unavailable`.
- **The identity query has its own budget, 1 s**, each time it is asked. An app too slow for the read then still gets the copy
  route and the paste, as in 0.2.0. Only an app that doesn't answer for a full second loses the paste; today it can hold the
  main thread for 6 s per call.
- `read_selection`: focused element → subrole `AXSecureTextField` → `Protected`; non-empty `AXSelectedText` →
  `Text`, `focused: true`, range from `AXSelectedTextRange`. An empty string is `Empty`: at capture the copy settles it. If the
  range isn't empty at the same time, the answer contradicts itself and counts as `Unavailable`.
  `ax.rs` only asks; what follows from the answers is decided in `platform/focused.rs`, which is tested on every OS.
  Several selected pieces (`AXSelectedTextRanges`) are `Unavailable`, because only a copy has all of them.
- `web`: role `AXWebArea`, or the element lists `AXDOMIdentifier`/`AXDOMClassList` (WebKit and Chromium do).
- `may_be_cut`: `web`, but not the `AXWebArea` itself. Ace, Monaco and old CodeMirror keep the focus in a hidden field that holds
  the caret's line and a neighbour, or the start and the end of a long selection. `AXSelectedText` then reports that part.
- `writable`: not web, not a terminal, role `AXTextField`/`AXTextArea`/`AXComboBox`, range known, and
  `AXUIElementIsAttributeSettable(AXSelectedText)`.
- `write_selection` works on the `AXUIElement` retained in the identity, not on "whatever has focus now", so a
  late focus change can't redirect it. The write has 2 s, with the read-back 2.5 s (§5.2). `AxControl` implements `TextControl` with `AXNumberOfCharacters`,
  `AXStringForRange` and `AXSelectedText`; `kAXErrorCannotComplete` on the write is `MayStillArrive`.
- Terminals by bundle id (Terminal, iTerm2, Alacritty, kitty, WezTerm, Ghostty, Warp, Hyper, Tabby, Termius, SecureCRT, Prompt) →
  `CopyOnly(Unsafe)`. Today a replacement there types the result into the shell. An app without a bundle id is judged by
  its name, like on X11.
- Rich clipboard: exactly one pasteboard item, at most 4 MB, and every type on an allowlist: the plain types,
  `public.html`, `public.rtf`, `com.apple.webarchive`, `com.apple.WebKit.custom-pasteboard-data`, `public.url`,
  `public.url-name`, `org.chromium.*`, `org.mozilla.*`. Files, `org.nspasteboard.*` (passwords), remote-clipboard and
  unknown types refuse as today. A trial `NSPasteboardItem` is filled **before** the copy; a rejected type
  refuses there, while the clipboard is still intact.

### 5.7 Windows (`windows.rs`, new `windows/{focus,edit,edit_text,uia,clipboard}.rs`)

- Focus: `GetForegroundWindow` + `GetGUIThreadInfo().hwndFocus`.
- **What kind of app it is** comes from several facts, because no single one is enough: the classes of the root window and of
  the focused window, and the exe names of their processes, which differ if a control belongs to another program.
  Windows Terminal, for example, has `CASCADIA_HOSTING_WINDOW_CLASS`
  only at the root, and Hyper and Tabby look like any Electron app except for the exe.
  `fn app_kind(classes: [&str; 2], exes: [Option<&str>; 2]) -> Gestures` is pure, and the strictest answer wins. Any match makes a terminal
  (`Neither`):
  - classes `CASCADIA_HOSTING_WINDOW_CLASS`, `ConsoleWindowClass`, `mintty`, `PuTTY`, `KiTTY`, `VirtualConsoleClass`,
    `Alacritty`, `org.wezfurlong.wezterm`;
  - exes `WindowsTerminal`, `OpenConsole`, `conhost`, `mintty`, `putty`, `kitty`, `alacritty`, `wezterm-gui`, `ConEmu`,
    `ConEmu64`, `Hyper`, `Tabby`, `Termius`, `Warp`, `Wave`, `Rio`, `electerm`, `FluentTerminal.App`, `MobaXterm`, `SecureCRT`,
    `Xshell`.
  Editors by exe (§5.4) → `CopyOnly(BuiltInTerminal)`. Remote desktops (§5.4) and an exe that can't be read → `CopyOnly(Unsafe)`.
- **An app that runs as administrator** can't be read, and keystrokes for it vanish without an error (UIPI). Its exe name can be read
  all the same. A registered message, posted to its window, fails with `ERROR_ACCESS_DENIED`; `ensure_selection_access` then
  says why, instead of "no text is selected".
- **Whose copy it is.** The clipboard must be written by the process of the focused control or by the one of the window around it.
  In apps built on WebView2 (new Outlook, Teams) the browser's process copies, not the one of the window. Where the app draws the
  view itself (WinUI), that process has no focused window at all: `msedgewebview2`, started by one of the two, counts as well.
- **`Edit` and `RichEdit*` never go through UIA.** `EditControl` reads them with `EM_GETSEL` and `WM_GETTEXT` through
  `SendMessageTimeoutW(SMTO_ABORTIFHUNG, 300 ms)`, 2 s for all messages of one read or write, 1 s for the write itself. So a
  slow first UIA start can't delay Notepad. The classes of Windows Forms (`WindowsForms10.EDIT.app…`) count as well.
  `ES_PASSWORD` or an `EM_GETPASSWORDCHAR` → `Protected`.
- **The offsets are proven, not assumed.** `Edit` counts a line break as two units, `RichEdit` as one, while `WM_GETTEXT` returns
  CR LF from both. Where the last line starts plus its length (`EM_GETLINECOUNT`, `EM_LINEINDEX`, `EM_LINELENGTH`) must equal the
  length of the text counted that way. "All" of a `RichEdit` ends one unit later. If they differ, the read is `Unavailable`
  and the copy route takes over.
- **Browser engines are never asked through UIA** (focus class `Chrome_*` or `MozillaWindowClass`). A UIA client
  can switch them into accessibility mode; VS Code then changes its editor to screen-reader mode. They take the
  copy route, with a window-level identity plus the selection check.
- UIA otherwise: a short-lived worker thread, `CoInitializeEx(COINIT_MULTITHREADED)`, `CUIAutomation8` with
  connection/transaction timeouts of 300 ms, result over a channel, `recv_timeout` of 400 ms for a read and 1 s for the
  identity, without which nothing can be replaced. winit has made the
  main thread an STA, and UIA calls from a UI thread can deadlock. Only strings and the runtime id leave the
  thread, never COM pointers. One probe at a time (`AtomicBool`): a hung app costs one parked thread.
- UIA read: `GetFocusedElement` → `CurrentIsPassword` → `Protected`; `TextPattern.GetSelection` with exactly one
  range → `Text`, CR/CRLF normalised to LF. An empty selection is `Empty`, as on macOS. No runtime id, or a
  focus that moved while it was asked for → an identity from the window handles alone (`is_exact()` is false). A copy goes there only
  as long as these have the focus, so a switch to another app is noticed, and nothing is ever written there.
- **Pictures in Windows apps.** A UIA range with embedded objects (`GetChildren`, or no answer to it) and a `RichEdit` selection
  with one (`EM_SELECTIONTYPE`) count as `web`: the copy has to tell, and without it nothing is replaced. A copy with RTF but
  without HTML is `Unreadable` if the RTF has `\pict`, `\object` or `\trowd`.
- **Tables and links in a `RichEdit`.** `RichEdit20W` (Windows Forms) shows a table as text with tabs. So a selection with a tab
  counts as `web` too, unless the control holds plain text only (`EM_GETTEXTMODE`). `RICHEDIT50W` has a link's hidden address in its
  text (`HYPERLINK "…"` before the words); such a selection is read by copying. Other hidden text isn't recognised (§11).
- Class names with `richedit` anywhere (Delphi's `TRichEdit`) and `RichTextWndclass` (Visual Basic 6) count as `RichEdit`. UIA
  reports neither pictures nor tables for these.
- **UIA has no "replace the selection" call.** `ValuePattern.SetValue` replaces the whole field and drops undo, so it is not
  used. `EditControl` implements `TextControl` with `EM_REPLACESEL` (undo flag set); not for `ES_READONLY`, nor for texts
  over 1 M characters. A result with several lines for a control that takes one → `NativeWrite::Refused(OneLine)`: a paste would
  drop all but the first, so it is only copied. Because of the paste, `takes_one_line` is asked also if the selection was read by
  copying. `SendMessageTimeoutW` failing with `ERROR_TIMEOUT`
  (or without an error code) is `MayStillArrive`, any other error `Refused`.
  Offsets are converted to LF units; a mismatch ends as `NotWritten` in §5.2 step 1.
- Rich clipboard: allowlist of the text formats, `HTML Format`, `Rich Text Format`, `Chromium internal source *`,
  `Chromium Web Custom MIME Data Format`, `text/html`, `text/_moz_htmlcontext`, `text/_moz_htmlinfo`, `text/x-moz-url-priv`;
  at most 4 MB; formats, bytes and revision from one locked read. Firefox copies through OLE, which adds `DataObject` and `Ole
  Private Data`. They describe the live object of the copying program, so they are skipped and not put back. Real embedded
  objects bring formats that are not on the list and refuse, as do files, bitmaps next to text, and history-exclusion markers.

### 5.8 Linux X11 (`linux.rs`, new `x11.rs`)

- **`xdotool` is replaced by XTEST through `x11rb`**, because a separate process can't check focus and send keys in one step
  (§2). One package less to install; the Wayland message loses its `xdotool`.
- **Which key is `c` or `v`.** Keymap and active layout are read inside the server grab, and they must be those of the
  XTEST keyboard. So the order is fixed:
  1. focus window and `QueryKeymap` (is a key held?);
  2. one XTEST **release** of the lowest keycode that is not down. No app sees it, but the server now uses the XTEST
     keymap;
  3. XKB `GetState` and `GetMap`, which now describe what will be sent. Only a key's unshifted symbol counts;
  4. the key with the letter in the **active** layout. Otherwise the first other layout that has it: switch to that
     layout for the keystroke. Without the switch, the app reads the key in the active layout and may run another
     shortcut (§2). If no layout has it (only Russian, only Greek), the letter's usual position (54, 55), as with the
     user's own `Ctrl+C`. Chrome accepts that; GTK 3 ignores both, and the capture then says that no text is selected.
     If that key types another Latin letter (Indic IPA: `m`, `n`), nothing is sent and the call fails;
  5. `Ctrl` is the key with `Control_L`, or else `Control_R`, in the same keymap and layout (a key with fewer layouts than the active one
    counts with its own), never a fixed 37. Without one, nothing is sent
     and the call fails;
  6. the chord, then back to the **locked** layout from `GetState` (not the effective one, which also counts a layout
     key held down), ungrab.
- *Several layouts set only on the physical keyboard:* after the keystroke the user is back on the first one, because
  the server drops the active layout when it switches keymaps. `xdotool` does the same today. The README's Linux section
  gets:
  `If your keyboard layouts are set only in xorg.conf.d, run setxkbmap with the same layouts at login. Otherwise reading
  or replacing a selection can switch you back to the first one.`
- **The grab can't outlive the keystroke.** Each keystroke opens its own X connection. A guard value restores the
  layout, ungrabs and flushes in `Drop`, so every early return and panic releases it, and the server releases it too
  when the connection closes. Inside the grab only this connection is used: a request on any other one would wait for
  the grab.
- `keys_released`: `QueryKeymap` shows no key down, because the grab of a hotkey ends only when its own key goes up. A key that
  was already reported down when the app started (a stuck key) is ignored until it comes up once. The same goes for
  a key that was down at the end of one wait and through all of the next one (`held_keys_are_stuck`): the first try says that a key
  is pressed, the second one works. Between the waits, `note_released_keys` looks at the keys after each capture and when the
  shortcut's release is reported. Otherwise a letter that is held too long twice would count as stuck. Modifiers never count as
  stuck: clipt9n may have been started by a shortcut.
- `Shift`, `Ctrl`, `Alt` or `Super` latched or locked by sticky keys would change the shortcut as if they were held, so
  they count as held (`KeysHeld`). `Caps Lock` and `Num Lock` don't.
- Identity: the focused X window. Fields inside it look the same to X11, so the copy check (§3 c) is what tells
  them apart, and `Recheck::Copy` is always used.
- `PRIMARY`: only for the two cases in §5.4, only if its owner belongs to the focused window's client, read with `arboard`,
  never `focused`. Text made only of `●`, `•` or `*` is ignored. Its owner is asked for `TARGETS` first, with 1 s to answer:
  reading waits 4 s for each of six text formats, so an app that hangs would block the window for 24 s.
- `clipboard_is_plain` asks for `TARGETS` and never requests anything that is not listed. Only text → plain. `image/png`,
  no plain text → picture, as today, also with HTML beside it (browsers add the address of a copied picture that way).
  Text with HTML → rich. Files and anything unknown → `Some(false)` and no snapshot, so
  refused. An owner that refuses the question → `None`, today's path.
- **An owner that doesn't answer within 1 s has something**: `Some(false)`, refused. Taking it for an empty clipboard would clear it at
  the end. The same if its text or picture doesn't come out after all (`clipboard_is_empty() == Some(false)`).
- **A copy by another app during the check.** There is no revision, but the clipboard's owner has a client id. If it isn't
  that of the target, and the text isn't the expected one (the source; at capture the text in `PRIMARY`), it is a newer
  copy: it stays, and the result is held. With the expected text it is a clipboard manager that has taken over the copy.
  Without `PRIMARY` (Wine, whose clipboard belongs to a process of its own) the capture accepts the copy as today.
- **A readable picture is a snapshot, whatever a text request says.** `ArboardDesktopClipboard::snapshot()` asks for text
  first and turns `xclip`'s wrong-type answer into an error, so a `maim | xclip` screenshot blocks capture today. It now goes
  on to the picture after *any* text error and fails only if that fails too, the order `clipboard_print()` already uses.
- `snapshot_rich_clipboard`: text + `text/html`, restored with `arboard`'s `set_html`. `chromium/*`, `text/_moz_html*` and
  `text/x-moz-url-priv` may be present and are dropped (§1), and so are GTK's own two text formats
  (`GTK_TEXT_BUFFER_CONTENTS`, `application/x-gtk-text-buffer-rich-text`): every copy from a GTK text view offers them, also
  of plain text, and refusing them would make clipt9n useless after each. For the same reason Java's `JAVA_DATAFLAVOR:…`, Vim's
  `_VIM_TEXT` and `_VIMENC_TEXT`, and next to text **and** HTML Qt's `text/markdown` with its OpenDocument text. Qt's list of picture
  formats counts as pixels. Lists taken from Qt 6.12, Java 21 and xterm; Vim's from memory. Today the HTML is lost as well. Copied files are now refused
  instead of silently turned into text.
- **clipt9n keeps one clipboard handle open.** On X11 a copied text lives in the program that copied it. Without a clipboard
  manager a result, or a clipboard that was put back, would be gone as soon as the last handle is dropped.
- Terminals by `WM_CLASS` (about 25 names, incl. xterm, gnome-terminal-server, konsole, kitty, alacritty, foot, hyper, tabby;
  and any name that contains `terminal` or ends in `term`) →
  `Neither`; editors with a terminal → `CopyOnly(BuiltInTerminal)`; a missing `WM_CLASS` → `CopyOnly(Unsafe)`.

### 5.9 Escape hatch and logs

With `clipt9n --selection=copy` the capture never asks the OS for the selection, so nothing is checked or written that way
either, now and at later starts; `--selection=auto` undoes it. If one app misbehaves in the field, the user is back on copy and paste, with the
stricter check, without an update. It is stored in `state.toml` like `--show-tray` (`selection = "copy"`, a scalar, so
declared before `[tray]`). `config.toml` would be the wrong place: `deny_unknown_fields` would make 0.2.0 refuse the
file. 0.2.0 ignores the state key and drops it at its next save. An unknown value counts as `auto` with a log line (its own
`deserialize_with`). Otherwise the whole file would fail to parse, and `State::load` would reset `last_slot` and `tray.visible` too.

One info log line per capture and per replacement names the route and outcome, never the text. They go to stdout, which a
Finder start throws away. `TESTING.md` gets the exact commands (quit clipt9n first):

```text
macOS    open -a clipt9n --stdout ~/clipt9n.log --stderr ~/clipt9n.log
Windows  cmd /c "clipt9n.exe > %USERPROFILE%\clipt9n.log 2>&1"
Linux    clipt9n > ~/clipt9n.log 2>&1
```

Add `--args --selection=copy` on macOS, `--selection=copy` elsewhere. `open` matters: started directly from Terminal, macOS
checks Terminal's Accessibility permission, not clipt9n's.

## 6. Formatting (`src/markup.rs`)

**Decision: treat the copied HTML as a template and change only its text.** The app gets back its own blocks, lists, links,
fonts and colors, so nothing is re-invented. The HTML is not repeated as it was copied, though: it is **written anew from a short
list** of elements, attributes and styles, and everything else is left out. That way nothing that runs, loads something or
hides text can get from a web page into the paste, whatever a parser might have missed.

```rust
pub struct Template { /* elements, lines, the plain text's line separators */ }
/// None → plain text is used. Never an error for the user.
pub fn parse(html: &str, plain: &str) -> Option<Template>;
impl Template {
    pub fn tagged(&self) -> &str;                              // what is sent
    pub fn has_tags(&self) -> bool;                            // else `tagged` is the plain text, byte for byte
    pub fn merge(&self, reply: &str) -> Option<(String, String)>; // html, plain
    pub fn plain(&self, reply: &str) -> String;                // tags removed
    pub fn leftover(&self, source: &str, reply: &str, text: &str) -> Option<String>; // a piece of a tag, such as `</1`
}
pub fn says_something(html: &str) -> bool;                     // `parse` gave up: will the user miss anything?
pub fn loses_content(text: &str, html: Option<&str>) -> bool;  // §5.4
```

`src/markup/template.rs` has the template, `src/markup/clean.rs` the list, `src/markup/color.rs` the colors.

- What is sent is the plain text itself, blank lines included, with numbered tags put in. Every block or `<br>`-separated
  piece is one line. A part of a line gets a tag only if it **looks** different from the rest once it is pasted: link, bold, italic,
  underlined, struck out, code, raised, small, other colors, or a size at least a quarter larger or a fifth smaller than most of the line. Another font
  makes none. Headings are bold. A line of code that differs only in colors gets one of them and no tag. The words without any
  format have no tag; if all of a line has one, its most common format has none, but a link always does:
  `Bitte <1>heute</1> den <2>Bericht</2> lesen.` Link addresses, styles and attributes are **not sent**.
- Lists, headings, quotes and whole lines in bold need no tag. Then the text sent is the plain text and no rule is added,
  and the formatting comes back by counting lines.
- **A selection of one line is written without its block:** the heading, list item, quote or paragraph with its colors is still there where the
  result goes. Written once more inside of itself, a heading broke the rest of the line in Chrome. If nothing inside the line differs, it is
  pasted as plain text. Two exceptions: if the copy ends with a line break, the selection goes on into the next line, and Chrome tears the two
  apart unless the block is there; and in a heading a `span` with `font-size: inherit; font-weight: inherit` stands around the words, or Chrome
  gives them the usual size at the start and the end of the heading. If all the words are bold and only some are italic as well, the `b` stays,
  with `font-weight: bold`, because in a list item Chrome puts it into the bold words around it, where `b` alone means 900. Known gap: TinyMCE
  takes the weight off again, as it does with its own copies, so with a font that has 900 the words get a bit bolder there.
- **A selection of one line that is all one link is pasted as plain text,** also with a bold word in it. In plain text a part of a link stays in the link, but
  Quill, Tiptap and Lexical take the link away from formatted words, and Chrome writes a link into the link, so that the words that weren't
  selected lose it later. Nobody can tell a part from the whole here, because the copy looks the same, so these editors, CKEditor and TinyMCE
  lose a link that is selected as a whole, as they do without formatting. The notification says so. In a plain field of a browser the link stays, so there it
  only speaks of a lost bold word; such a copy is known by the styles that the browser adds (`-webkit-text-stroke-width`). Known gap: an editor that
  leaves copying to the browser and still takes the link away.
- Both checked in Chrome with 436 selections (start, middle, end and all of headings, list items, quotes, paragraphs, bold words, code and links): in none of
  them more changes than with the plain text. TinyMCE splits a heading or a list item where several lines are pasted, as with its own copies.
- `parse` gives up on: unknown elements (scripts, tables, `o:p`), pictures, unknown entities (the common names are known, TinyMCE writes `&ouml;`), unbalanced tags, text that
  already contains `<digit>`, HTML text that differs from the plain flavour (ignoring white space, and a bullet that only the plain
  text has), more than 256 KB, more than 24 tags, or more than 4 tags in lines with several of them and fewer than 2 words per tag there (a list in which every item
  begins with a bold word is fine; syntax colors rarely get that far, see above). It also gives up if there is no formatting at all; black, white
  and gray are the colors of a page, not a format. And it gives up on elements that a browser would move when it reads the paste: a link in a link, a block in
  a `p`, a heading directly in a heading, an `li` in an `li` without a list between them.
- **Hidden text** (`display: none`, `visibility`, `opacity` under 0.1, `clip`, `hidden`) is left out. If the plain flavour has it, the two no longer
  match and all of it is plain text; words for screen readers only, which the plain flavour doesn't have either, cost nothing.
- **A style never decides whether formatting is kept.** Whatever could make text hard to see is simply not pasted, and the words show in the usual way,
  like in the plain flavour:
  - *Colors* of a text and its background are pasted together and only if both are known (`#…`, `rgb()`, common names; half-transparent ones are
    mixed with what is under them) and their contrast is at least 2 (WCAG's formula; orange on white has 2.1). With no background known, it is white.
    Otherwise (`oklch()`, `var()`, gradients, white on nothing) both are left out. Dark text on white is left to the target.
  - *Sizes* only from 6 to 100 px, also for `sub`, `sup` and `small` inside each other and for a heading in large text (then it becomes a `div`); *margins* only on
    blocks, in any fixed unit (Word and Outlook write `0cm` and `0in`), up to 100 px, and up to 240 px from the sides altogether; *line heights* from 0.9 to 3, as a plain number. Positions, indents and widths never.
- **Kept attributes:** `href` with `http`, `https`, `mailto` or `tel` (read after decoding; other links become plain words), `start`, `type` and `value` of
  lists, Quill's `data-list` and indent class, `dir` as `auto`, and `style` with 17 properties whose values have a known form. No `url()`, no
  negative numbers. A line break at the start of a `pre` is doubled, since browsers drop the first. Comments, ids, classes, titles and event handlers are left out.
- An emoji image (§5.4) doesn't make it give up. The image is read as the character in its `alt`, which is also what Chrome puts
  into the plain text. It is sent and pasted back as that character; the formatting around it stays.
- `merge` needs the same number of non-empty lines and each tag exactly once, on its own line, not nested, not
  empty. Tags may change order within a line. Refused are a tag that swallowed its neighbours (by its length) and a tag with exactly the words of another one.
  Text is escaped. The plain flavour is derived from the same segments and
  the original separators, so both flavours always say the same thing. White space at the ends of a line stays where a browser shows it: wide spaces
  (Chinese and Japanese indents, no-break spaces), and all of it in a part with `white-space: pre-wrap` or the like.
- **A link never shows another address than its own** (`src/markup/links.rs`). What looks like an address can't be listed, so it is an allow list. A word at a link,
  joined across the edges of tags and without the punctuation around it, may be new only if it has nothing but letters of the larger scripts, digits, combining
  marks, hyphens and apostrophes (`5-star`, `21st`), or is one of `Q&A`, `U.S.`, `$40`, `50%` and `Nutzer:innen` (words around a colon, if the first isn't a
  scheme such as `https`, also with look-alike letters or accents, and the second isn't `com` or the like). Any other word (with a dot, `/`, `@`, an unknown or an invisible
  character, or a letter that looks like a dot, as in Lisu) must stand at the same link before and after, character for
  character; otherwise the text is pasted plain. At a `tel:` link that also goes for digits, and no link may get the number of another one. Three things may
  change: the marks of a number (`1,234` and `1.234`; the same digits, at most two marks, `%` and signs of
  currencies ignored), the word before a footnote (`word[4]` or `word.[4]`, if only `[4]` is the link and the word has only letters), and soft hyphens and joiners between letters.
  Spaces as thin as a hair don't end a word, because `a . b` looks like `a.b` with them. Nor do `＠` and `／`. `．` and `。` end a
  sentence (`这里。PDF格式`, `こちら。3月`) unless they can be the dot of an address, for which browsers take them: in front of a digit if a digit or a
  letter of another script stands before them, and in front of a word that is or could be a top-level domain (`银行。com`, `银行。AI`, `银行。xn--p1ai`, letters like those of `com`),
  while two letters or `Shop` with Chinese right after them begin a sentence, except after a Latin word. In Chinese, Japanese, Thai and Korean a word also ends where Latin letters or digits begin, so `2024` in
  `查看2024年报告` counts by itself. Known gap: `mybank。中国`, a wide dot in front of a Chinese ending; both rules that were tried against it
  refused normal sentences (`关于我们。公司。`). Of 364 real selections with links, 20 lose their formatting with only the words exchanged.
- If `merge` refuses, `plain` is used: tags removed, and with an unchanged number of non-empty lines the **original separators**
  (blank lines, CRLF) are put back between them; otherwise the reply's own.

**Fit with checked translations.** `Translator::run` gets one more argument, and `Translated` one more field:

```rust
pub async fn run(&self, action: &Action, text: &str, markup: Option<&Template>, parts: &JobParts) -> Result<Translated, TranslateError>;
pub struct Translated { pub text: String, pub findings: Vec<Finding>, pub html: Option<String> }
```

- *Splitting:* `markup` is used only if `split(template.tagged())` gives one part. Longer text goes out plain, in parts, exactly
  as designed there. Own prompt templates and instructions are never split, so there it is always used.
- *Prompt:* one rule is appended after rendering, so custom templates work unchanged; a second attempt's correction lines
  follow it. `The text contains numbered tags such as <1>word</1>. Keep each tag exactly once, around the matching words. Keep one
  output line per input line.` Glossary and language detection use `text`. After an own prompt template or instruction the rule is softer, because a
  summary or a list can't keep every tag: `Keep each tag exactly once, around the matching words, if the result still has them.`
- *Checks:* in `ask`, `merge` (or `plain`) runs right after the reply is cleaned (`post_process`, a fence, a repeated earlier part), **before** the test for an
  empty reply and `check`. That compares `text` with untagged output and never sees a numbered tag, so `spans.rs` needs no exception, and a `<br>` the user
  really wrote is still protected. Nothing changes a reply after the check, so text and HTML always match.
- *No second request for formatting.* A lost tag is not an `Issue`; it costs the formatting, not tokens. A second attempt
  happens only for the reasons in checked translations, with the tagged text again.
- *What is left of a tag* does count: `＜1＞`, `&lt;1&gt;`, `<\/1>` and spaces in a tag are understood, but a piece such as `</1` can't be told from the text and
  removed. If tags were sent and the source has no such piece, it is an `Issue::Marker`: asked again once, then held.
  So is `[/1`, `{/1` or `〈/1`; without the slash it may be a footnote.
- `Job` gains `markup: Option<Arc<Template>>` and `misses_formatting: bool`, set by Replace and by actions with `output = "replace"`. `source_text`, History and what Review shows stay plain.
  `HeldKind::Result` gains `html`; Copy in Review and in held work puts both flavours on the clipboard, unless the text was changed there, as does a result that couldn't be pasted.
  **Copy last replaced text** copies text only. The picker and its Custom… send and copy plain text.
- *Lost formatting is told* if `markup` was there and the result has no HTML: `Replaced without formatting` in place of silence, one more sentence
  (`Its formatting could not be kept.`) after a copy, and `… — formatting not kept` when a held or a long result is copied. The same
  is said of a selection that `parse` gives up on from the start, but only if `says_something(html)`: it has a link or a list, or only some of its
  words are a heading or bold, italic, underlined or struck, outside of code. If all of them are, the new words get it from where they go. Colors, fonts, sizes
  and the look of code are dropped without a word. Known gap: what
  follows an unknown element isn't looked at, so formatting that begins only there is lost silently (2 of about 2,200 real selections).

**Not promised:** mixed bold or links in native apps on macOS and Windows. They hand over RTF or attributed text,
accessibility writes accept only plain strings, and pasting invented HTML into Word or TextEdit changes the font. That would be
worse than plain text and can't be checked here. The README says so. If a native selection is uniform (a bold heading),
its format is kept because the control applies the format at the start of the selection.

## 7. Compatibility and tokens

- **Config, history, templates, glossary:** no change in either direction. `copy_delay_ms` keeps its meaning
  and also times the second copy. `state.toml` gains one optional key (§5.9). Downgrading to 0.2.0 needs nothing.
- **Dependencies:** direct entries for crates that are already in `Cargo.lock` at these versions: `windows` 0.62
  (via `accesskit_windows`, which already enables the needed UIA, COM and OLE features) and `x11rb` 0.13 (via
  `arboard`, `winit`; with its features `xkb`, which `winit` already enables, and `xtest`; no new package). `windows-sys` gains the feature
  `Win32_System_Threading`. All MIT/Apache-2.0. `Cargo.lock` gains two lines and no package. `xdotool` is no longer needed.
- **Tokens:**

| Request | Extra input | Extra output | Extra requests |
|---|---|---|---|
| Picker, CLI, plain selection | 0 | 0 | 0 |
| Formatted, but only lists, headings and whole lines | 0 | 0 | 0 |
| Formatted selection, *n* tagged spans | about 34 + 6*n* | about 6*n* | 0, also on failure |

  Counted with OpenAI's `o200k_base` for a translation into German: a mail of 31 words with one bold part 127 + 39 tokens in and
  36 + 5 out; an update of 75 words with a list and six parts 183 + 64 in and 92 + 30 out; a newsletter of 100 words with ten parts
  205 + 92 in and 114 + 58 out. The copied HTML itself would have been 860 to 1,270 tokens each way.
  The tag limits in §6 bound the worst case. Link addresses, often 50 tokens each way, are never
  sent. The size confirmation stops accidental large sends. No provider-specific code is involved.
- **Time:** native read and write take a few milliseconds plus the read-back. The paste route adds one copy (about
  100 ms) after the reply.

## 8. Alternatives rejected

- *Set `AXManualAccessibility` / `AXEnhancedUserInterface`:* changes the other app until it quits; VS Code switches
  to screen-reader mode. Preserving rich clipboards solves the same problem without side effects.
- *Paste when only the window matches (Windows, X11):* pastes into the wrong field (§2).
- *`PRIMARY` as the normal X11 source:* sends text the user did not select (§2).
- *Keep `xdotool`:* leaves 33 ms between check and key.
- *A second place for a confirmed original when the tray icon is hidden:* a held item after every replacement, with its own
  notification and quit rule, for the rare case of no icon, no undo and no History.
- *An own X11 clipboard owner that serves every format:* restores Firefox's extra data too, but needs its own thread and
  transfer protocol for one paste-back case.
- *Restore the user's clipboard after the paste:* the app reads the clipboard at an unknown later time, so a slow app
  would paste the old content over the selection.
- *`ValuePattern.SetValue`, AT-SPI on Linux:* no undo; and a large dependency for apps that mostly have it switched off.
- *Hand-written COM tables:* more unsafe code than the `windows` crate that is already compiled in.
- *Markdown as the exchange format:* ambiguous with literal `*` and `[`, loses fonts and attributes.
- *A second request when tags are lost:* costs a full request to save formatting only.
- *Teach the span check about numbered tags:* two meanings of "tag" in one scanner; merging first needs none.

## 9. Tests

**Every OS, no desktop (`cargo test`)**

- `platform::selection`: well-behaved, lying, late (100 ms), refusing, truncating and auto-correcting control; a call that times
  out and lands late, never, or in between (`Unconfirmed` unless the new text is found, never a paste); offsets
  that don't match; astral characters and line breaks. Asserts at most one write in every case.
- `desktop_io` order: a fake platform records each call and **changes focus while the keys are awaited** → `TargetChanged`, no
  key sent, for paste and for the copy in `check_selection`; key pressed again after the wait → `TargetChanged`; keys held for
  the whole wait → `KeysHeld` at capture; held for more than 500 ms and another window has the focus → nothing is read, no key
  sent, also to a terminal; between the selection check's answer and the paste only the clipboard is waited for.
- `desktop_io` capture: one test per branch of §5.4. Among them: a native read opens no clipboard (the opener panics);
  a protected field sends no key; a terminal sends no `Ctrl+C`; a rich clipboard is saved and restored; an
  unrestorable one refuses; a revision change during the rich snapshot refuses; `PRIMARY` is used only for its two cases and
  never by Replace; `CopyOnly` never copies a second time; whole-line copy.
- `desktop_io` check and paste: focus changed (no key sent), text changed, same text at another range, foreign write
  during the check, `Confirmed` / `NotAccepted` / `Sent`; no keystroke while the clipboard is in use or holds something newer.
- `flow_tests`: each row of §4; in-place success with a newer clipboard leaves it alone; `Unconfirmed` never pastes and
  holds the original, and Quit then asks; a confirmed one only sets the tray item; paste hint once per app; the
  notification for an editor with a terminal; 2,001 characters open the size confirmation for the slot's action, Enter
  sends once and copies, Esc sends nothing; `last_highlighted` opens the picker and sends nothing; a flagged result
  touches neither clipboard nor selection; one history row per delivery.
- `markup`: the exact HTML recorded in §2 and 15 more copies made in Chrome from pages with the markup of Gmail, Outlook, Slack,
  Google Docs and ProseMirror; everything that must not be pasted (§6); reordered tags; lost, doubled, nested and moved tags; separators put back
  when tags are lost; entities; each refusal; each `loses_content` element, U+FFFC; bold text with an emoji `img` keeps
  the bold and the emoji; 10,000 seeded random inputs without a panic; `text(html) == plain`, and whatever is pasted has only listed elements in places where a
  browser leaves them, and a contrast of at least 2 between each word and its background. By hand: random pages copied in Chrome, the merged HTML
  compared with the original in words, looks and the tree that Chrome reads.
- `translator` (scripted provider): the tagged request sends no URL, uses plain text for the glossary, appends the rule once; a
  real `<br>` and a `{name}` inside a formatted selection pass the checks, and a missing `{name}` still causes a second attempt, as does a piece of a
  tag; a lost numbered tag causes none; 6,001 weight goes out plain in parts; plain requests are byte-identical to before.
- `state.toml`: `selection` missing, `copy`, and an unknown value, each with `last_slot` and `tray.visible` intact.
- Key choice as a pure function over a keymap table: the cases of the X11 layout table below, a keymap whose left `Ctrl` key is
  something else (the right one is used), one without any (nothing sent), and one whose usual key types another Latin letter
  (nothing sent). Shifted and third levels are never read from the server, so there is nothing to choose there.
- Tables: `app_kind` with one row per root class, per focus class and per exe, incl. Windows Terminal (root only), Hyper and Tabby
  (exe only), Slack and Chrome (not terminals), unreadable exe; `WM_CLASS`; bundle ids; format allowlists incl. Firefox's OLE
  entries; `CF_HTML` offsets; LF offset conversion; notification texts.

**Real OS calls in CI**

| Job | What it runs for real |
|---|---|
| `test-macos` (exists) | CFString/CFRange round trips; rich snapshot and restore on a private `pasteboardWithUniqueName`. **New step: TextEdit** (below) |
| `test-linux` (new, `xvfb-run`, `CLIPT9N_DESKTOP_TESTS=1`) | whole suite plus `tests/x11_selection.rs`: a small X client with two windows and two text fields that owns `PRIMARY` and `CLIPBOARD` and answers `Ctrl+C`/`Ctrl+V`. Capture, replace, HTML, stale `PRIMARY`, field change, held hotkey, files on the clipboard; **Alt held: focus moves to the other window while the wait runs, neither window gets a key**; 200 pastes while focus flips, all reach the checked window; a picture whose owner answers text requests with PNG bytes is captured over and comes back pixel for pixel |
| `test-windows` (new, `--lib -- platform:: desktop_io:: markup::`) | `EditControl` and UIA read against an `EDIT` and a `RichEdit` **in another process**; rich clipboard round trip |

- **X11 layouts** (`tests/x11_selection.rs`). For each row, copy, then paste. The client resolves each key with the
  layout in the event, as an app does, and must see `Ctrl+c` / `Ctrl+v`. Afterwards the active layout must be the one
  from before, and the server must be free: a second connection gets an answer. The same after an injected error inside
  the grab (a unit test in `x11.rs`, which has the guard).

  | Layouts | Active | Key found |
  |---|---|---|
  | us + Turkish F | us / Turkish F | active / active |
  | German + Neo | German / Neo | active / active |
  | us + Dvorak | us / Dvorak | active / active |
  | us + Russian | us / Russian | active / other, with switch |
  | Dvorak + Russian | Dvorak / Russian | active / other, with switch |
  | Russian alone | Russian | usual position, `Ctrl` + key 54 / 55 |
  | us with `ctrl:swapcaps`, all devices | us | active, `Ctrl` is key 66 |
  | Turkish F, physical device only | Turkish F | active in the XTEST keymap: 54 / 55, not 55 / 54 |
  | us with `ctrl:swapcaps`, physical device only | us | active, `Ctrl` is key 37, not 66 |

  Layouts are set with `setxkbmap` (comes with `xvfb`; `-device` for the last two rows), the active one through XKB. Two
  ways a row can silently test `us`: Xvfb forgets the layout when its last client leaves, so it runs with `-noreset`;
  and a layout on the physical device counts only after a key from that device, so these rows send one first (XTEST
  `FakeInput` with the device's id). Each row therefore starts by checking that the server's current keymap is the one
  it wants to test. The client re-reads the keymap when the server announces a change.
- **TextEdit** (`platform::macos`, only with `CLIPT9N_DESKTOP_TESTS=1`, so a developer's `cargo test` opens nothing): open a
  temporary `.txt`, select two words through `AXSelectedTextRange`, `read_selection`, `write_selection`, read back, `Cmd+Z`, read back
  (noted in the output, not required: macOS doesn't promise it); then capture and paste through the copy route. GitHub's image script grants `/bin/bash` Accessibility in both permission
  databases and event posting in the user's, but whether a test started by `cargo` counts as covered can only be seen there.
  So the test asks `AXIsProcessTrusted()` and prints `TEXTEDIT: RAN` or `TEXTEDIT: SKIPPED, no Accessibility permission` as a
  workflow notice. It never changes the permission database. On `macos-15` it runs, and `Cmd+Z` undoes a write in place, so the
  step fails if it was skipped. The test loads AppKit first: without it, the system doesn't say which app has the focus
  (clipt9n always has it). The document needs `com.apple.TextEncoding`: without it TextEdit guesses, and shows an emoji as
  other characters.
- **Windows child process** (new `src/platform/windows/control_tests.rs`, because
  `windows_desktop_io_has_no_process_launch_path` rightly allows no process start in `windows.rs`): the test starts its
  own binary again (`current_exe()`, `--ignored --exact platform::windows::control_tests::control_host`). The child
  creates the controls, prints their handles, runs a message loop and ends when its stdin closes. The messages carry
  pointers, and Windows has to translate them between processes; inside one process the test would prove nothing. Cases:
  read, replace, read-only, password, undo (`EM_UNDO`), astral characters, CRLF, 100 k characters, a child that stops
  answering (nothing read or written; `Unconfirmed` if it stops just before the write). Reading by handle needs no focus. The full
  path with focus and `Ctrl+V` runs if the child can get the foreground, and prints `WINDOWS: RAN the keystrokes` or
  `WINDOWS: SKIPPED the keystrokes, …`; the console, the control's id and UI Automation have lines of their own. On the runner all
  of them run, so there a skipped one fails the job. The
  tests run under Wine 9 as well, all but the two UIA ones: Wine has no UIA client yet.

Without the variable, the desktop tests print why they did nothing, so plain `cargo test` still needs no display. The
Windows job is limited to these modules because the full suite has never run there.

**Before merge, in the Linux container:** the built app against Chrome and a GTK entry in Xvfb with a local mock
provider: textarea, formatted `contenteditable`, focus change during the request, `Ctrl+Z`, an `xclip` screenshot on the clipboard.

**Existing tests changed on purpose:** `notify::inline_manual_paste_copy_is_neutral_about_why_verification_failed`
becomes a table test of the new texts. The three Windows modifier-wait tests move to `desktop_io` with the wait, same cases. The
size-confirmation flow test of checked translations uses 2,000/2,001 (§4). `the_replace_card_states_where_the_selection_goes`
expects the new description in Settings (§4). Test doubles gain the new methods
(`check_selection` answers `Same` by default); no other assertion changes.

**Manual script for the user (goes into `TESTING.md`), about 5 minutes per OS.** Put `Guten Morgen` in each app, first copy
something formatted from a page in Firefox or Chrome, select, press Replace.

| # | Where | Expect |
|---|---|---|
| 1 | macOS TextEdit and Notes / Windows Notepad / Linux gedit | replaced; undo restores it; macOS and Windows: the clipboard still holds the web content |
| 2 | Chrome text box; Slack or Gmail with bold and a link | replaced; bold and link kept; one undo |
| 3 | Same as 2, click another field while it runs | nothing replaced; `Result copied` |
| 4 | Same as 2, hold Alt (Mac: Cmd) and press Tab as the result arrives | nothing lands in the other app |
| 5 | Same as 2, copy something else while it runs | `Result held`; clipboard is yours |
| 6 | Password field | `No selected text read`; nothing sent |
| 7 | Terminal, with `sleep 60` running, some text selected | `sleep` keeps running; `Result copied`. Linux: the picker opens, `Last highlighted text` |
| 8 | Word | replaced; undo restores it |
| 9 | VS Code | macOS: replaced, and with nothing selected nothing is inserted. Windows, Linux: `Result copied` |
| 10 | Notes or Gmail, text with a picture | picture still there; `Result copied` |
| 11 | Text on a web page that can't be edited | `Check the replaced text`: the app can't confirm a paste; clipboard has the result |

If a row fails: repeat it with `--selection=copy` and send the two log lines (§5.9).

## 10. Steps (each ends with fmt, clippy, all tests, lint, both cross checks)

1. **Logic.** Also the shortcuts of user-defined actions, with a flow test: only `PRIMARY` text → picker opens, nothing is
   sent. `platform/selection.rs`, trait defaults, wait and `send_chord`, `desktop_io` trees, `finish_inline`, notification
   texts, new errors, size rule, tray item, `HeldKind::Original`, `--selection` with its tolerant state key, fakes and flow
   tests. With the defaults, every OS uses the copy route. The Windows wait order is fixed here.
2. **Linux X11.** `x11.rs`: XTEST with key choice and grab guard, identity, `PRIMARY`, targets, pictures, terminals; `tests/x11_selection.rs`; `test-linux` job.
   First, because it runs for real here and proves the trees.
3. **macOS.** Reads, `AxControl`, terminals, deadline, rich clipboard; TextEdit step, and its log read.
4. **Windows.** `app_kind`, `EditControl`, UIA worker, rich clipboard; `test-windows` job.
5. **Formatting.** `Template`, `run`'s argument, HTML in the copy route and on paste; the Chrome run from §9. Separable:
   without it everything else ships as designed, with plain text (`loses_content` belongs to step 1).
6. **Words.** For steps 1 to 4, together with them: the two descriptions in Settings › Hotkeys, README (§4, hidden tray icon,
   Linux section without `xdotool` and with the `setxkbmap` line, formatting is lost), `scripts/package-linux.sh`, CHANGELOG,
   `TESTING.md` with the script of §9. With step 5: README, CHANGELOG and row 2 of the script say what keeps its formatting.
   The help text of the copy delay (§4) is added then, too.

## 11. Risks

| Risk | Answer |
|---|---|
| macOS and Windows calls were never run by the author | Read-back before and after each write, paste fallback, CI on TextEdit and on controls in another process, `--selection=copy`, manual script |
| A macOS app confirms a write but has no undo | `Copy last replaced text`; Held work if unconfirmed; History. With a hidden tray icon only History (§4) |
| Focus changes between the last check and the keystroke | X11: impossible, both happen under one server grab. macOS, Windows: nothing waits in between, so about a millisecond (§2: 2 to 16 of 500 under constant flipping); it can't be closed from outside the app |
| Windows: another program opens the clipboard in the few milliseconds between the keystroke and the app's own reading of it | Some apps try again, others drop the paste. It can't be seen from outside. With `Recheck::Native` it shows as `NotAccepted`; otherwise only the first hint per app covers it. The result stays on the clipboard and in History |
| The user clicks into another field of the same window (browser, X11) between the second copy and the paste, about 150 ms | Accepted: the result is inserted there; one undo. The original: §4, with a hidden tray icon only History |
| Same text selected in a second field of the same window | Accepted: identical selected text is replaced, one undo |
| `Ctrl+C` in a terminal inside another app | Known editors are never copied from twice (§5.4). Remainder: a web terminal in a browser tab, a terminal pane in an app that isn't on the list. There, moving into the terminal while a replacement runs can interrupt a command. README note |
| A native app shows no sign of a picture or table in its text (TextEdit tables; on Windows, apps that don't report embedded objects) | Undo works in both. The original text: §4, with a hidden tray icon only History |
| Hidden text in a `RichEdit` (`\v` in RTF), other than a link's address: `WM_GETTEXT` returns it like the rest, so it is sent and replaced with the selection | Accepted: rare, and undo restores it. The way out would be to always copy from a `RichEdit` with formatted text, which costs its clipboard-free reading |
| An X11 server grab that hangs would freeze the desktop | Held 5.5 ms at most in the test; guard, own connection, nothing else called inside it (§5.8) |
| The layout switch for one keystroke makes a layout indicator flicker | Only if the active layout has no `c`/`v`; restored in the same grab |
| Layouts set only on the physical keyboard: the user is back on the first one after a keystroke | As with `xdotool` today; `setxkbmap` at login avoids it, README line |
| Emoji that are pictures without an emoji `alt` (Slack) | Counted as pictures: result copied instead of replaced, with the reason |
| An allowlisted clipboard format is misspelled or missing | It refuses, as today |
| Clipboard managers record the temporary copies | As today; fewer copies than before |
| The model moves or drops a tag | Plain text; the log says so, so the rate can be seen |
| First Windows CI run finds a wrong assumption | The job covers only these modules; behaviour still degrades to paste |
