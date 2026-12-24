# Translate from the screen

Date: 2026-12-24. Status: approved.

## 1. Goal

Choose a tray item (or press a shortcut, if you turned one on), drag over part of the screen, and the normal picker
opens with the text from that area as the source. The text is recognised on the device. The picture never leaves the
machine and is never kept.

What ships, stated plainly:

| | Select an area | Recognise | Where the picture is |
|---|---|---|---|
| macOS 13+ | system `screencapture` | Vision (its languages come with macOS, nothing to install) | file in a private folder, for milliseconds |
| Windows 10 / 11 | own overlay | Windows OCR, for installed OCR languages | memory only |
| Linux, X11 | `maim`, else `spectacle`, `gnome-screenshot` | `tesseract`, for installed languages | pipe (`maim`), else the per-user RAM disk |
| Linux, Wayland: Sway, Hyprland and similar | `slurp` + `grim` | same | pipe |
| Linux, Wayland: KDE | `spectacle` | same | per-user RAM disk |
| Linux, Wayland: GNOME | **not supported unless you have a tray extension and `gnome-screenshot`** | same | per-user RAM disk |

Two more limits. Global shortcuts do not work on Wayland, so the tray item is the only way in there. Without a tray that
shows StatusNotifierItem icons there is none: the button in the empty picker doesn't help, because only the shortcut and the
tray open the picker. The Windows part
is untested on a real desktop until someone has run the manual script (§9.4); the release notes say so.
Japanese and Chinese from top to bottom, as in a comic, isn't read (§5.8).

**Non-goals.** Keeping or re-reading the picture; translating in place on the screen; a command-line flag;
choosing an area without a pointer; Wayland shortcuts; bundling an OCR engine or models.

**Built** in parallel with native-selection and your-own-actions, before checked-translations and review-that-learns. It uses `keys_released`,
`test-linux` and `test-windows` of native-selection, and actions.toml and the shortcut registrar of your-own-actions. Only
step 7 needs the latter. Two rows of your-own-actions §3.8 describe an older version of this plan: there is no letter key `E`
for Edit text and no fifth fixed id in `HotkeyIds` any more.

## 2. Evidence gathered for this plan

Run on Ubuntu 24.04, 4 cores, Tesseract 5.3.4 with eng, deu, tur, jpn. Pages were written as HTML, rendered by Chromium
at 1x and 2x and cropped like a drag with an 8 px margin.

### 2.1 Threads

Tesseract's OpenMP threads wait for each other in a busy loop. When other programs use the processor it stops making
progress. `OMP_THREAD_LIMIT=1` in the child's environment cures it and costs nothing on an idle computer.

| Picture | Computer | Without | With |
|---|---|---|---|
| article, 3 languages | partly busy / 4 busy cores | > 40 s / > 40 s | 0.47 s / 0.80 s |
| German mail | partly busy / 4 busy cores | 19 s / > 40 s | 0.29 s / 0.72 s |

With the limit, on a busy computer (load 24 on 4 cores): small dialog 0.3–0.6 s, article 0.4–1.2 s, a dense 3200×2000
picture with 1,300 words 5.3 s with one language and 9 s with four. So progress and Cancel are needed.

### 2.2 Whole pages

*found*: share of the page's words in the result. *order*: share in the right reading order (longest common
subsequence). Left of the arrow: one look and the first draft's layout rules. Right: §5.4 and §5.8. In %.

| Page (number of pages) | 1x found / order | 2x found / order |
|---|---|---|
| Save dialog (1) | 91 / 91 → 98 / 98 | 100 / 100 → 100 / 100 |
| Dark chat, blue bubbles (1) | 68 / 64 → 100 / 100 | 68 / 64 → 100 / 100 |
| Dark chat, muted bubbles (1) | 96 / 74 → 96 / 96 | 100 / 77 → 100 / 100 |
| Light chat (3) | 96 / 81 → 99 / 99 | 99 / 84 → 100 / 100 |
| Article in columns (2) | 100 / 100 → 100 / 100 | 100 / 87 → 100 / 100 |
| News and info cards (4) | 100 / 94 → 100 / 100 | 100 / 94 → 100 / 99 |
| Settings, light (1) | 100 / 95 → 100 / 98 | 100 / 95 → 100 / 98 |
| Settings, dark (1) | 96 / 78 → 100 / 100 | 96 / 78 → 100 / 100 |
| Tables, with and without wrapped cells (4) | 100 / 60 → 100 / 100 | 100 / 60 → 100 / 100 |
| Mail list (1) | 100 / 71 → 100 / 100 | 100 / 71 → 100 / 100 |
| German (4) | 99 / 100 → 100 / 100 | 97 / 97 → 99 / 99 |
| Turkish (2) | 86 / 86 → 100 / 100 | 95 / 95 → 100 / 100 |
| Japanese (2) | 98 / 98 → 98 / 98 | 97 / 97 → 97 / 97 |
| Form (1) | 93 / 93 → 100 / 100 | 100 / 100 → 100 / 100 |
| Menu with shortcuts (1) | 93 / 73 → 93 / 93 | 93 / 67 → 93 / 93 |
| Sidebar beside text (1) | 98 / 56 → 100 / 100 | 100 / 82 → 100 / 100 |
| Message over a colour gradient (1) | 67 / 67 → 100 / 100 | 67 / 67 → 100 / 100 |
| Code (1) | 100 / 83 → 100 / 100 | 95 / 83 → 95 / 95 |
| Subtitle over a video (1) | 87 / 87 → 87 / 87 | 93 / 93 → 93 / 93 |
| Highlighted text inside a paragraph (1) | 91 / 91 → 93 / 93 | 91 / 91 → 95 / 95 |
| **Mean of these 34 pages** | **95 / 84 → 99 / 99** | **96 / 85 → 99 / 99** |

The rules were tuned while looking at these pages, so 8 more were written and run **once** (invoice, forum, dashboard,
quoted mail, FAQ, dark mail, Turkish newsletter, Japanese news; both scales): found 97.4 → 98.4, order 88.4 → 93.8,
nothing worse than before. They showed one silent loss, faint grey text in the dark mail (74 % found, no warning). With the
contrast limit and the label rule now in §5.5 it is 100 %, and the eight pages reach 100 / 96. What is left: tiles of a
dashboard are read across, like a table.

**Harder pages by a second author** (20 kinds, first run without tuning anything): found / order 87 / 81 at 1x and 91 / 85 at
2x; with the label rule they led to, 92 / 84 and 94 / 87. Timetable, glossary table, nested columns, terminal, two chats and
four dialogs are at 100. Weak, with a note: a subtitle and a headline over a picture, a very pale form. Weak **without** a
note: highlighted words inside a paragraph, and the order wherever boxes stand side by side (code editor with a file tree,
task board, week calendar, price plans): the words are there, but read across like a table.

**White words on small coloured labels.** The board lost five of them, at 2x without a note. A first rule found the label by
its distance to the tiles of §5.5, so it depended on where the drag starts. The rule now in §5.5 goes by nearly equal grey:

| | First rule | Rule in §5.5 |
|---|---|---|
| Board, drag started 0–7 px further, 12 crops of 5 labels | 18 of 60 lost, 5 crops without a note | 0 of 60 |
| The same, all 64 starting points | 115 of 320 lost, 23 crops without a note | 0 of 320 |
| Week calendar, found at 1x and 2x | 52, 76 | 100, 100 |
| Small dialog | 80, 90 | 100, 100 |
| Board | 97, 100 | 100, 100 |

In one run over all 154 pictures (34, 8 and 21 pages, 8 of icons, charts and photos, 6 in languages that aren't installed; each
at 1x and 2x) it changed 14. No word was lost and no `Some text may be missing.` was added; 7 went, all on pages that are now
complete. The price: a stray `ı` between two buttons in two dialogs, `Don'tsave` and `Cancel!` in a third.

**Buttons** (9 single buttons, English, German, Turkish; number read exactly at 1x and 2x):

| Drag | One look | §5.4, English first | §5.4, Turkish first (a Turkish system) |
|---|---|---|---|
| 6 px outside the frame | 0, 0 | 6, 6 | 8, 8 |
| 20 px outside (word contained) | 3, 1 | 5, 6 | 8, 9 |
| inside the frame | 7, 6 | 7, 6 | 9, 9 |

### 2.3 Why each extra look exists

- **One light/dark decision for the whole picture loses text without a trace:** all own messages of a dark chat, with a
  doubtful share of 0.00. Normalising to the **local** background finds them, but alone it is worse than the normal look on
  11 of 68 pictures. So it only **adds** words that touch no word already read.
- **When is it needed?** Counting letter-sized shapes that no recognised word covers (at least 4 in a row) started it on
  14 of 68 pictures, and every one had something to find. The share of strong edges outside words (above 12 %) started it on
  9: three were complete tables, and it missed six real cases.
- **False alarms:** none on icons, charts, avatars, toolbars, a smooth photo. A map (thin labels, nothing read) and
  noise-like photos start it and may get the note `Some text may be missing.`
- **Language:** Turkish read with English first: 82–96 %, with Turkish first: 100 %. English is read equally well in any
  position. From 40 letters on the detector answered 274 of 334 samples, all correctly, even for Turkish and
  German read with **only** English. Japanese read without Japanese has 82–99 % doubtful characters.
- **A script that isn't installed:** 12 pictures in Russian, Greek, Arabic, Chinese and Korean. "At least 80 % very doubtful"
  recognised 3 of them, "fewer than half readable" 11. Nothing else in the 154 pictures fell under half, except a
  map, a noise-like photo and an unusable subtitle. Checked after the **last** look: one photo had 0 % after step 4 of §5.4 and its
  whole caption after step 5.
- **Time** on a quiet computer: 65 of 126 pictures need one look (0.5 s), the others 1.0 s on average and 1.7 s at most.

### 2.4 Kept from the first draft

- **Scaling.** Character error rate over 10–32 px text, 3 languages, 4 fonts: 1.2 % at 1x, **0.45 % at 2x**, 0.8 % at 3x.
- **Padding.** A tightly cropped "OK" reads as nothing; with a 12 px border in the background colour it reads.
- **Page mode.** `--psm 3` returns nothing on photos; modes 6 and 11 invent text there. Only 3 is used.
- **Capture tools.** `maim -s -u -f png` writes to a pipe, exit 1 on Esc. `gnome-screenshot -a -f FILE` can't use a pipe and
  exits 0 without a file on Esc. `spectacle -i -b -n -r -o FILE` also exits 0, and a helper it starts can keep a pipe open
  for minutes.
- **A click without a drag.** `maim` takes the whole window under the pointer, which is more than the user marked. With `-t 0`
  it is one pixel. `gnome-screenshot` writes no file, and `spectacle` waits for a drag or for Enter.

Not run, from documentation and field reports: everything on macOS and Windows, `slurp`/`grim`, and
`gnome-screenshot` on Wayland. §9 says how each is checked.

## 3. What the user sees

### 3.1 Normal use

1. Tray › **Translate from screen…** (below *Translate clipboard*). The empty picker ("Nothing to translate") has the
   same command as a button, so it is reachable from the keyboard. A shortcut can be turned on in Settings (§3.4).
2. The system's own area selection appears (on Windows: a dimmed screen with `Drag over the text · Esc to cancel`).
3. Drag. The picker opens. The source card says **Screen text**, the language and the length, and shows **up to six
   lines with their line breaks**, then `+14 more lines` if there are more. From here everything is as usual: digit → result
   on the clipboard.

If reading takes longer than 800 ms, the small progress window appears: `Reading the text…`, `On this device`,
**Cancel** (Esc).

After the first use from the tray, one line stands under the preview: `Turn on a shortcut for this in Settings.` Never again
after that, and never on Wayland or when a shortcut is on. If there is a note about the text, that stands there, and the line
comes the next time. (`state.toml` gets `screen_hint_shown`; 0.2.0 ignores unknown
keys there.)

Cancelling the selection is silent and leaves focus where it was. If a picker with text was open, it comes back.

**The picker opens by itself, so it must not get what the user types for another app.** This holds for the picker with the
text, for a message (§3.3) and for the progress window:

- *Whoever has gone on elsewhere keeps the focus.* If the user has left the progress window, or another window is in front than
  at the end of the drag (or at the command), the window opens without taking the focus. It is on top of the others until it
  had the focus once, and a click, the picker shortcut or the tray item lead into it.
  Every command that shows our window goes through one function, `bring_to_front`, which gives it the focus. On X11 it asks the
  window manager itself (`_NET_ACTIVE_WINDOW`) if the window is visible already: a window that was hidden can count as focused in
  winit, which then never asks. For the same reason the app asks X11 whether its window is in front as long as it was
  shown without the focus.
- *Its keyboard is dead at first.* Every key is dropped, whatever it is, held or released, and what it writes too, until none has
  arrived for 500 ms in the focused window. On X11 and Windows, which tell whether a key is down, one that is held without
  repeating extends this to 1 s; on macOS a key starts to repeat within the 500 ms, unless the user has chosen a longer delay. A key
  that goes down in the window says that it has the focus, should the news of that be missing.
- *Who is typing runs nothing.* No pause is long enough for somebody who types without looking and stops to think, and no second
  key either: "see you at 5" and Enter, a blank line, a second try. So there is one rule. Every key is
  typing, whether it writes something or not, also with Ctrl, Cmd or Alt: End and Enter make a new line elsewhere, Ctrl+S and
  Enter close a dialog. So are an input method, copying and pasting, and a key that goes down in another app or in the progress
  window between the end of the drag and the opening of the picker, unless it belongs to a shortcut of clipt9n. The exceptions are Esc, a key that only changes
  others such as Shift, `↑`, `↓` and Tab, Enter without Ctrl, Cmd or Alt while nobody has typed, and a digit as the very first key,
  once the keyboard is awake: that is what somebody presses who has waited. What the key writes counts, so Shift+2 and the `é` of a
  French keyboard are typing.
- *While somebody types, no key runs anything*, however long the pauses are and however often it comes. Only what hardly anybody
  does by chance ends it: a click, or `↑`, `↓` or Tab after 500 ms without another key. (In a terminal, Tab and Enter, or `↑` and
  Enter, follow right after typing.) That moves the selection, and then Enter runs it, until the next typing. Digits don't work
  any more in this window: only one that is the very first key does.
- *With more than nine actions the picker has a search field.* Once the keyboard is awake, it takes what is typed. The rule is the
  same: `↓` leads from the field to the first match, and then Enter runs it. The rule for a window that a shortcut opened too late
  (your-own-actions, `Enter  again to run`) isn't at work in a picker that opened by itself, and this one isn't at work after a
  shortcut: there it is about keys that got lost, here about keys that weren't meant.
- *The picker says so* in the line beside its name, where nothing has to move for it, and to screen readers: `Typing was ignored.
  Choose with ↑ ↓ or the mouse.`, or only the second sentence if the search field or another app has taken the text. The hints at
  the bottom name only keys that work. Why an action didn't run stands in that line until something is typed.
- *A click counts after 300 ms.* One that comes sooner was meant for what the window has just covered, and so is one within 300 ms
  after that, for a double-click.

Who just waits and presses a digit or Enter, or moves the selection and presses Enter, notices nothing of this. That is also its
limit: a sentence that goes on with a digit or Enter after a break, with no key before it since the drag, looks the same. A key
that goes down before the picture is taken isn't noticed either, because until then keys belong to the tool that takes it: with
`maim`, that is within 60 to 90 ms after the mouse button comes up. A
click, the picker shortcut and the tray item end all of it at once.

| System | What is in front | Opening without the focus |
|---|---|---|
| macOS | the app, not its window: a change between two windows of one app isn't seen | no activation, the window comes to the front |
| Windows | the window | shown with `SW_SHOWNA` before winit's `SW_SHOW`, which activates a window, but not one that is visible already |
| X11 | `_NET_ACTIVE_WINDOW` | `_NET_WM_USER_TIME` 0 before the window is shown; a window manager may ignore it |
| Wayland | nobody tells | the desktop alone decides. Only the dead keyboard protects |

### 3.2 Text is shown before anything is sent, and it stays

- Screen text is previewed even with `[ui] show_preview = false`. That option hides text the user already knows;
  nobody has seen this text yet. In a short window the preview shrinks to 3 lines, then 1, never to 0; the `+… more
  lines` count follows. The tiny layout gains one preview line for screen text.
- **It stays open when you click elsewhere**, for example to compare it with the original window. It then no longer floats
  above other apps. Esc closes it, edited or not, as in the Custom editor. The size question of a screen text behaves the
  same, and so does the list of held work opened from its picker.
- **Cancel or Esc in the size question and while translating lead back to the picker with the text**, edited or not. A copied
  text is still on the clipboard then; this one exists nowhere else.
- **As long as you haven't edited it, it never gets in the way of the other shortcuts.** In this picker a digit sends, so an old text must not appear where
  you expect a new one:

  | You use | Text not edited | Text edited |
  |---|---|---|
  | Picker shortcut, tray › Translate clipboard | Clipboard unchanged since the text was read (or it can't be told): the screen text comes back. Clipboard changed: the normal picker opens with the new clipboard. A clipboard without any text (a password manager has emptied it) doesn't count. | comes to the front |
  | Selection, Replace and action shortcuts | They work as if no window were open. | comes to the front, nothing is captured or sent |
  | History, Settings and other windows | They take its place, as with every picker today. | comes to the front |

  When something else takes its place, an unedited screen text **is gone**; dragging over the area again brings it back. If a
  shortcut opens nothing (Replace without a selection), the text stays where it was.
  **Nothing you typed is lost this way:** an edited text, the open text editor, and an instruction being written in Custom for a
  screen text, also while its size question is shown, always come to the front instead. Letters in the search field are a
  filter; they go when the picker goes, as today.
- **Edit text** (button in the source card, reached with Tab) opens the whole text in an editor, so all of it can be read
  and recognition mistakes can be fixed. **Done**, Esc and Cmd/Ctrl+Enter all keep the edits and return to the picker.
  Hint line: `Esc  keep and go back`. There is no letter key for it: letters start the search when there are more than nine
  actions, and a held letter would type into the text. If nothing is left of the text, the empty picker opens.
- While the text is edited, the picker doesn't show the way to held work (`Held (2)`): it doesn't lead back, and the edits
  would be gone. The next picker has it again. The warning about words that were hard to read goes with the first edit.
- Quit (tray) and Alt+F4 don't close an edited text. The window then says so: `Your edited text is still open. Esc closes it.`
- After an edit, **Translate from screen…** brings the picker to the front instead of starting a new selection. Without an
  edit the old text is replaced only when the new reading has succeeded.
- Choosing the area needs a pointer. Everything before and after it works from the keyboard, and every new button,
  note and window has a name and role for screen readers.
- Text over `[ui] confirm_size_threshold` asks first, as today: `Large screen text — 4,560 characters`.

One line in warning colour may appear under the preview:

| When | Line |
|---|---|
| Linux, Windows: the text has 40 letters or more (10 for a language of the user), its language was detected, and the list of installed languages was checked and lacks it | `German isn't installed for text recognition, so some letters may be wrong.` |
| macOS: the same, with the list Vision reports | `This macOS version can't read Turkish. Words may be wrong or missing.` Nothing is added to it. |
| else: ≥ 10 % of the characters are doubtful, or one word in eight (at least two) has a capital inside or letters of two scripts, as when an engine doesn't know the script (`macOS`, `userID` and `GmbH` don't count); two short doubtful words stand below each other in a table; a number looks different from what was read (§5.5); on Windows without Chinese also: 20 or more Japanese characters with under a fifth hiragana or katakana words, which is Korean or Chinese read as Japanese | `Some words were hard to read. Check them before you send.` |
| after all looks, letters are still uncovered | `Some text may be missing.` (alone, or after one of the lines above) |

### 3.3 When it doesn't work

All of these open the empty picker with a title, one or two sentences and buttons. The picker keeps held work
reachable, and nothing is armed. The first button has focus. **Try again** starts a new selection.

| Case | Title | Text | Buttons |
|---|---|---|---|
| Nothing found | `No text found` | `Drag closely around the words. If they are small, zoom in first.` On Linux and Windows also: `clipt9n looked for English and German.` | Try again |
| Unreadable (fewer than half of the characters readable after the last look) | `The text couldn't be read` | `It may be too small or blurred, or in a language that isn't installed for text recognition (installed: English and German).` macOS: `It may be too small or blurred, or in a language macOS can't read. Zoom in and try again.` | Try again |
| macOS, no permission | `Allow clipt9n to read the screen` | `macOS calls this Screen Recording, or Screen & System Audio Recording. clipt9n takes one picture of the area you drag over, reads the text on this Mac and deletes the picture. It is never sent or saved.` | Allow screen access… |
| macOS, still none after asking | `Screen access is still off` | `Turn on clipt9n in System Settings, Privacy & Security, Screen & System Audio Recording (on older versions Screen Recording). If it is already on, remove it with − and add it again with +. Then quit clipt9n and open it again.` | Open System Settings, Try again |
| Linux, no capture tool | `A screenshot tool is missing` | `Install maim, then try again: sudo apt install maim` (tool by session, command by distribution) | Copy command, Try again |
| Linux, no tesseract | `Text recognition is missing` | `Install Tesseract, then try again: sudo apt install tesseract-ocr` | Copy command, Try again |
| Windows, no OCR language at all | `Windows can't read text yet` | `Add a language with optical character recognition in Windows language settings, then try again.` | Open language settings, Try again |
| X11: a key other than Esc ended the selection (`maim` takes any) | `A key stopped the selection` | `Drag again.` | Try again |
| Longer than 60 s | `Reading took too long` | `Try a smaller area.` | Try again |
| Anything else | `The screen couldn't be read` | `The screenshot tool stopped unexpectedly. Try again.` (or `The text recognition stopped…`; the detail goes to the log) | Try again |

The hint about removing the entry is there because macOS ties the permission to the app's signature: after an update signed
differently the switch is on and does nothing.

Tools and languages are looked up on every attempt, so installing one needs no restart. An unknown distribution gets
`Install maim, then try again.` without a command. There are **no OS notifications**: the answer is always in the window.

### 3.4 Settings › Hotkeys

A fifth card, **Translate from the screen**, switched **off**: `Drag over an area. The text in it is read on this device,
then the picker opens. The tray menu has the same command.` It has the usual shortcut fields and starts with
Cmd+Option+Shift+T (Ctrl+Alt+Shift+T). Under them: `Works right after Save.`, because the page says that its other
shortcuts need a restart. This card is saved in actions.toml, the others in config.toml (§6). Refusals and clashes use
the texts of the action shortcuts, with the tray menu instead of the picker as the way that is left. On Wayland the card says that shortcuts aren't available there, as for the others.

**Off for everyone, new or upgrading.** A default would take a key that apps use themselves (Cmd+Option+R is *Resume
Program* in JetBrains), and macOS reports only clashes between global shortcuts, not with a key used inside an app.
So nobody would be told. The tray item is always there.

## 4. Privacy and permissions

| Promise | How it is kept |
|---|---|
| Only on a user gesture | `ScreenReader::read` is called from one place, `start_screen_read`, which only the shortcut, the tray item, the empty picker's button and **Try again** reach. No timer, no start-up check, no preview capture. |
| Only the chosen area | macOS and Linux: the tool returns only the area. Windows: the frozen screenshot stays inside the overlay call; `crop` (§5.5) is the first thing that touches it and the rest is freed before recognition. |
| Never leaves the device | No network code in `screen_text` or `platform/screen`. Vision and Windows OCR run locally, Tesseract is a local process fed through stdin. |
| Not in the clipboard | No tool is run in clipboard mode. |
| Not kept | Memory or a pipe wherever possible. Otherwise a file, read under the rules below. All looks use the picture in memory; it is dropped before the picker opens. |
| Permission asked when needed, with the reason first | macOS only: our explanation (§3.3), then the system dialog, never at launch or in setup. |
| Shown before sending | §3.2. Text that could not be read is usually announced; §12 names the cases where it isn't. |
| Not in logs | Only durations, tool name, sizes, counts, which looks ran and outcome. Tool stderr is matched, never logged, because a path or text could be in it. |
| No surprise about what is kept | README: `Drag only over what you want to read. Password dots become a few junk characters. Results you copy go to History when it is on, together with the text that was read.` |

**The temporary file** (macOS, `spectacle`, `gnome-screenshot`):

- `ScratchPicture::new()` makes a new `0700` folder `clipt9n-screen-<random>` in the per-user `$TMPDIR` on macOS and in
  `$XDG_RUNTIME_DIR` (per-user, in RAM) on Linux. Never in `/tmp`. If `$XDG_RUNTIME_DIR` is missing, file-based tools
  count as not installed.
- `take()` opens the file, **deletes file and folder**, then reads the bytes from the open handle. Recognition starts
  only after that. `Drop` removes the folder on every other path, panics included (release builds unwind).
- Crash or `kill -9`: leftovers are deleted at every launch and before every capture (`sweep()`, folders with
  our prefix, our owner, no symlinks). Killed while the user is still dragging, the orphaned tool could write one
  picture into the `0700` folder. It stays there until the next launch or reboot. This is the only gap.
- Quit cancels the read and waits up to 1 s for the clean-up.

## 5. Design

### 5.1 Modules

```text
src/screen_text/mod.rs         types, ScreenReader and Engine traits, messages (§3.3)
src/screen_text/system.rs      SystemScreenReader: one reading, from the wait before dragging to the text
src/screen_text/read.rs        which looks to take (§5.4), pure apart from the Engine it is given
src/screen_text/picture.rs     crop, border, scale, invert, inside a frame, local background, unread letters (pure)
src/screen_text/numbers.rs     numbers that look different from what was read (pure)
src/screen_text/layout.rs      words with boxes → text (pure)
src/screen_text/languages.rs   codes, names, ranking, install commands (pure)
src/platform/screen/mod.rs     the only cfg switch
src/platform/screen/tool.rs    run_tool(), ScratchPicture (Linux and macOS)
src/platform/screen/apart.rs   run_apart(): a call that can't be interrupted, on a thread that can be left behind
src/platform/screen/dragging.rs  what dragging over the overlay means, pixel formats (pure, tested on every system)
src/platform/screen/vision.rs  what screencapture and Vision answer (pure, tested on every system)
src/platform/screen/live.rs    tests only: the pictures of the pages for the recogniser of the system
src/platform/screen/{macos,windows,linux}.rs    capture and one Engine each
src/app/screen.rs              state machine glue
src/ui/screen_text.rs          progress window, text editor
```

Everything that decides what is read is in `src/screen_text`: portable, safe Rust, tested on every system. The
platform files only take a picture and ask one engine once. `Platform` does not grow.

### 5.2 Types

```rust
pub struct Grey { pub w: usize, pub h: usize, pub px: Vec<u8> }
pub enum Quality { Good, Doubtful, Bad, Unknown }      // set by each engine
pub struct OcrWord { pub text: String, pub rect: Rect /* px, origin top left */, pub quality: Quality }
pub struct OcrLine { pub words: Vec<OcrWord>, pub whole: bool } // Vision: one entry holding the whole line, `whole`

pub trait Engine {
    fn installed(&self) -> Result<Vec<String>, ScreenTextError>;      // ISO 639-1
    fn at_once(&self) -> usize;                        // languages per call: Tesseract 4, Windows 1, Vision usize::MAX
    fn max_side(&self) -> usize;                       // longest side of a picture; default: no limit
    fn tells_quality(&self) -> bool;                   // default true; Windows false (step 2 of §5.4)
    fn recognise(&mut self, picture: &Grey, languages: &[String]) -> Result<Vec<OcrLine>, ScreenTextError>;
}
pub struct ReadRequest {
    pub preferred: Vec<String>,  // system languages, then the picker's language slots
    pub scale: f32,              // pixels per point of the display
    pub from_shortcut: bool,     // wait for keys_released() first
    pub settle: Duration,        // lets our window or the tray menu disappear first
}
/// Handed to the worker. `captured()` tells the app that the selection is over.
pub struct ReadControl { cancelled: Arc<AtomicBool>, captured: Box<dyn Fn() + Send> }

pub struct ScreenText { pub text: String, pub doubtful: bool, pub missing: bool, pub not_installed: Option<String> }
pub enum ScreenTextError {
    Cancelled, NoAccess, NoCaptureTool(Install), NoTextEngine(Install), NoTextLanguage(Install), NoLanguages,
    NothingFound { looked_for: Vec<String> }, Unreadable { installed: Vec<String> }, TimedOut, ToolIsOpen, KeyPressed, Failed(Stage),
}
pub struct Install { pub what: String, pub command: Option<String> } // command for the known distributions
pub enum Stage { Capture, Recognise }
pub enum ScreenAccess { Allowed, Missing }

pub trait ScreenReader: Send + Sync {
    fn access(&self) -> ScreenAccess;       // Allowed on Windows and Linux
    fn request_access(&self);               // macOS: system dialog, then the settings page
    fn open_language_settings(&self) -> Result<(), TranslateError>;
    fn read(&self, request: &ReadRequest, control: &ReadControl) -> Result<ScreenText, ScreenTextError>;
}
```

`ClipApp` gains `screen_reader: Arc<dyn ScreenReader>`, `screen_rx`/`screen_tx`, `screen_gen: u64`, `screen_cancel:
Option<Arc<AtomicBool>>` and `screen_access_asked: bool`. System languages come from
`platform::screen::system_languages()` (`NSLocale.preferredLanguages`, `GlobalizationPreferences.Languages`, or
`LANGUAGE`/`LC_ALL`/`LANG`).

`PromptModel` gains `screen_problem: Option<ScreenProblem { title, body, command, actions }>` (drawn by `draw_empty` instead of
"Nothing to translate"), `source_note: Option<String>`, `source_hint: bool` and `source_edited: bool`. `PromptOutcome`
gains `EditSource` and `Screen(ScreenAction)` with `ScreenAction { Start, AllowAccess, CopyCommand, OpenLanguageSettings }`;
**Try again** is `Start`, **Open System Settings** is `AllowAccess` under another label. `SourceKind` gains `Screen`.
`SizeConfirmModel.selection: bool` becomes `source: SourceKind`.

### 5.3 State machine

```rust
AppState::ReadingScreen { gen: u64, phase: ReadPhase, visible: bool, back_to_picker: bool, had_focus: bool }
enum ReadPhase { Selecting, Reading { since: Instant, mark: ClipboardMark } }
AppState::EditingSource { model: SourceEditModel }     // the text, the id of its field, "focus it once"
```

| Event | From | Result |
|---|---|---|
| Shortcut, tray item or button | `Idle`, `Showing` (text not edited) | access missing and not yet asked → permission text. Else remember the previous app (not when coming from the picker), hide our window, start the worker |
| same | edited screen text, a job in flight, an editor, a result | as today: `summon` shows or focuses it |
| Same shortcut again | `ReadingScreen` | ignored (X11 key repeat) |
| Any other shortcut or tray action | `ReadingScreen` | cancel, then do it. The app can never be stuck in a capture |
| Selection finished | `Selecting` | mark the clipboard, `Reading`; after 800 ms the progress window appears |
| Text | `Reading` | fill `PromptModel`, open the picker |
| Problem | either | open the picker with `screen_problem` |
| Cancelled by the user | either | picker again if `back_to_picker`, else `Idle` **without** activating any app. Only if our own window had the focus (the button of the empty picker), the previous app gets it back |
| Esc, Cancel or window close | progress window | cancel; same as above, but the previous app gets focus back |

- **Blur.** `blur_action` returns `Stay` instead of `Dismiss` for `Showing` and `ConfirmingSize` when the source is `Screen`,
  and for `ReadingScreen` and `EditingSource`; `floats_only_when_focused` includes them all. For the other sources nothing
  changes. `blur_action` takes the source kind as a second argument for this.
- **Other shortcuts while a screen text is open** (table in §3.2). *Resting* means: `Showing`, or `ConfirmingSize` without a
  Custom draft and not a retry, with source `Screen` and `source_edited == false` (true once the text differs from what was
  read).
  - `HotkeyAction::Prompt` and the tray's Translate: if resting and `clipboard_changed(&self.source_mark)`, set `Idle` and go
    on as from `Idle`, so the app in front becomes the previous app. If our own window has the focus, `previous_app_pid` stays
    as it was: `frontmost_app_pid()` can answer clipt9n itself on macOS, and the focus would never go back to the user's
    app. If it isn't resting, or the clipboard is unchanged: focus, as `summon` does today. An emptied clipboard isn't a copy: the
    text comes back, with a new `source_mark`, so that the result can go there.
  - `Selection`, `Replace` and `Action(_)`: if resting **and our window doesn't have the focus**, set `Idle` and go on. If the
    state is still `Idle` afterwards, put back everything that belongs to the screen text: state, source text, its kind and
    `source_mark`, because an action may have replaced them before it failed. If a request has started, hide our window.
    With the focus in our own window there is no other app's selection to read, so they do what they do in a picker today.
  - `clipboard_changed(mark)` is new next to `clipboard_unchanged` (held.rs): `true` only if both revisions, or both prints,
    are known and differ. "Can't tell" is `false` in **both**: a result is then still held, never written over a copy.
  - Edited text, `EditingSource` and Custom drafts are open work in `summon` and in `guard_open_work`.
- The worker is a plain `std::thread`. A blocking task on the Tokio runtime would make quitting wait for it. Results
  carry `gen`; stale ones are dropped. Every send is followed by `request_repaint()`.
- From a shortcut the worker first polls `front::all_keys_are_up()` like native-selection (every 10 ms, at most 500 ms),
  so a held key can't disturb the capture tool. That is `Platform::keys_released()`, but on Windows it asks for every key, not only for
  the modifiers. `settle` is 200 ms (Windows 400 ms, because it fades a clicked menu entry out)
  if our window was visible or the tray menu was used.
- `SystemScreenReader` holds a `Mutex<()>` while a selection is on screen, so a cancelled tool is gone before the next one
  starts. It is not held during recognition: a stuck recogniser must not block the next attempt.
- The window in front is noted at the command, and by the worker as soon as the user has chosen: until the app takes that in, they can
  have clicked elsewhere. Both count as the place where the user was, because the drag itself can bring a window to the front.
- The worker also watches the keys until it ends. The first one that goes down after all were up says that the user types.
- The clipboard mark is taken when the selection is finished, not when the picker opens: what the user copies while the text
  is being read, which can take seconds, is as new as what they copy later, and must not be overwritten by the result.

### 5.4 Which looks are taken (`read.rs`)

A *look* is one call of the engine. Most pictures need one, none can take more than six.

1. **Normal look** with the first languages: `preferred` that are installed, then English, then the other installed ones,
   as many as `at_once` allows.
2. **Another script?** If fewer than half of the characters are readable (quality `Good` or `Unknown`, in words with a letter or
   digit) and other languages are installed, look with another group, at most twice; keep the better one (more readable
   characters). The first of these groups has one language of every script that wasn't tried yet, because a language with the
   letters of the first ones would have been half readable. Windows gives no quality, so there the best-ranked language of each installed script is tried, at most
   three, and the reading with the most letters of its own script wins (CJK counts double; the earlier one wins within 10 %).
3. **Another language?** `detect_source_lang` on the readable words. If there are at least 40 letters and the detected
   language is installed, but was not the first of this look and is not English: look again with it first, and with the
   others that use Latin letters or a script the text has words in (Tesseract takes arrows and ticks for く and を). The new
   reading is taken unless a tenth of the readable characters is gone. If the language is not installed: `not_installed`, but only
   if the detection is certain, or the text has 100 letters and some that English lacks. The single words of an English table
   looked like French. A language of the user that can't be read here (the system's languages and those of the actions) needs
   no certainty, only 10 letters: it has to win against the installed and six widespread languages, by 0.2 if the text has
   letters that English lacks, else by 0.5, and the text may have none of eight very common English words. Otherwise a short
   Turkish text on a Mac came without a note: now 14 of 20 get one. This statement is made only here, after comparing with
   `installed()`.
4. **Only a frame seen?** If still fewer than half are readable, or nothing: a normal look at the inside of the outermost
   shape (§5.5). Taken if it reads more. This is the button case.
5. **Letters left over?** If at least 4 uncovered letters stand in a row, one look with the local background. Its readable
   words are added where they touch no word already read; one that was `Bad` gives way, and the note about doubtful words
   stays. Letters still uncovered → `missing`. The same note if numbers below each other came as one word (§5.8, rule 1).
   Letters inside the box of a whole line count too, if there are 1.3 times as many (and 3 more) as its text has: Vision
   took two lines of Turkish for one and answered with half of their text. A line that was read right never had more
   shapes than characters in 1,300 lines. Only for scripts whose letters stand apart.
6. **Is it text at all?** No words → `NothingFound`. Fewer than half of the characters readable, by the measure of steps 2 and
   4 → `Unreadable`: the picker names the installed languages instead of offering junk to send. Otherwise the text is laid
   out (§5.8).

`cancelled` is checked before each look. The 60 s cover all of them together; when they are over after a look that
read something, step 6 decides, and a text is shown with `Some text may be missing.`

On macOS steps 2 and 3 only lead to the note: Vision gets every language at once.

### 5.5 Pictures (`picture.rs`)

- `crop(rgb, area) -> Grey` is the first thing that touches a picture; the coloured one is freed before recognition.
- `prepare(grey, area, scale, limit)`, **the only place that pads and scales, on all systems**: invert if the most common
  colour of the edge is dark; 12 px border in that colour; 2x (Catmull-Rom) if `scale < 1.5` and the result stays under 12
  megapixels and the engine's own limit. A picture above that limit is halved until it fits: an engine may take less than
  a large screen. The result knows the way back from its pixels to those of the area, so everything after a look counts
  in pixels of the area.
- `inside(grey) -> Option<Area>`: bounding box of everything that differs from the most common edge colour by more than 12,
  less 3 points on each side.
- `Contrast::new(grey)`, measured once per picture, with `picture()` for the local look and `unread()`: tiles of 8 points;
  the background of a tile is the most common grey (16 classes) of the 3×3 tiles around it; the result is the distance to
  it, dark on white, stretched to the 99.5th percentile.
- **A solid shape is its own background**, in both functions around this line.
  - *Find it by its colour:* a connected area (4 neighbours) in which every pixel is within 6 grey levels of one grey, 10–44
    points high, at least 1.2 times as wide as high, filling half of its box, and three quarters with its holes closed.
    Never by its distance to the tiles: a tile that lies inside the label takes the label's colour, the label breaks, and
    whether that happens depends on where the drag started.
  - *Which greys:* the most common first, with equal counts the darker one; not those within 6 levels of one already taken, nor those that cover less than 60
    square points. A pixel then belongs to at most two areas, so with the pixels sorted by grey the search stays linear.
    (The prototype labels the whole picture once per grey: 5 s in Python for 5120×2880.)
  - Points at the rim are counted in steps over the 4 neighbours. The areas are searched once per picture, for both
    functions.
  - *Inside it* (holes closed, less one point at the rim) the distance is measured to that grey; distances under 8 count as 0.
  - *The rim and 2 points around it* become 0, or the blended edge stays as a frame and the word isn't read.
  - Without this rule, white words on a small coloured label belong to the background, because the label is a minority in its
    neighbourhood: they are neither read nor missed.
- `unread(words) -> usize`: connected shapes that differ from their local background by more than 50 of 255 grey
  levels, with a height of 0.35–1.3 and a width of 0.08–1.6 of the font size (13 points if nothing was read); minus those
  that a word's box covers; counted only in rows of 4 or more (gaps under 0.6 font sizes, overlapping heights). Shorter rows
  count if there are four shapes as high as a digit on the baseline of a word, or one of them stands above or below a number:
  Tesseract and Vision leave out the single digits of a table. "A number" is also a short word the engine doesn't trust, and
  another such shape that isn't the same picture: Tesseract makes "yo" and "wo" of digits, and nothing of others. Those close
  behind a word don't count: the ticks of a chat. The same picture in every row, as wide as it is high, is an icon. Other
  icons in every row get the note for nothing, because "1" in every row of a cart looks no different from them: leaving out
  every repeated shape lost such a column without a note in 98 of 144 tables, and saved 3 notes in 84 lists.
- `misread_numbers(words) -> usize` (`numbers.rs`): Tesseract reads "6.1 g" as "6.19" and is sure of it. A wrong number that
  looks right is worse than a missing one, so the shapes in the box of a number are compared with its text. It was misread
  - if the last digit starts lower than the others and ends lower: it was a "g". Or if it reaches out on both sides: "円". Not in
    fonts whose digits hang down, which show it in the digits before the last one;
  - if more dots stand between its digits than signs in its text: "8:15" read as "815", "6,1" as "6/1".

  A shape that another word covers doesn't count, because the box of a number reaches into the character behind it ("3月"). The
  text stays as it is: it is not put right, only the note is added. In 12 tables with grams 29 of 72 numbers were wrong without
  a note, now none; prices with a comma or a point, dates and running text get no false note from this
  rule. A lone "65" in a font whose digits hang down can get one.

Each takes time linear in the pixels and no dependency. `image` 0.25 (PNG only) decodes what the macOS and Linux tools deliver and
encodes for Vision; it is already compiled in through `eframe` and `arboard` and becomes a direct dependency.

### 5.6 `run_tool` (Linux and macOS)

Starts the child with piped output, reads stdout and stderr on threads (limits: 64 MB, 64 KB), polls `try_wait` every
15 ms, and kills the child on cancel or timeout (selection 2 min, recognition what is left of the 60 s). After the child
exits it waits for the readers: 200 ms if nothing has arrived, else 2 s after the last byte. Without that limit, a helper
process holding the pipe open blocks the read (§2.4). Where stdout is the picture, the area or the text, an end that never came is
a failure, so that nothing is lost without a word. It returns exit status, stdout and stderr; `classify(tool, after, status,
output)` is a pure function with the cases of §2.4 as its tests. On Linux the child ends with the app, also if that is killed
(`PR_SET_PDEATHSIG`): `maim` keeps the pointer for itself as long as it runs.

### 5.7 The three systems

**Linux**

- Tool choice (pure: session type, desktop, what is on `PATH`): X11 → `maim`, `spectacle`, `gnome-screenshot`. Wayland →
  KDE: `spectacle`; GNOME: `gnome-screenshot`; otherwise `slurp` then `grim -g … -`. The first installed one is used; if
  none, the message names the first of its row. `spectacle` gets `-i` (a process of its own): without it, a window of it that is
  open already takes the request, and the picture never comes. An older one that doesn't know the option is started again without.
  `gnome-screenshot` has no such option; if it ends within 200 ms without a file, the message says to close the open window. With a
  window open it takes 25 ms, also on a busy computer, and the quickest Esc comes after 400 ms.
- `maim` ends at any key and says "cancelled". If a key is down then that isn't Esc, the message says what happened.
- `maim` gets `-t 0`, and a picture that is under 8 pixels both ways is a click: nothing was chosen, as after Esc.
- `tesseract stdin stdout -l <codes> --psm 3 -c tessedit_create_tsv=1` (some language folders lack the config file `tsv`),
  picture as PGM on stdin, **`OMP_THREAD_LIMIT=1`** in the child's
  environment (§2.1). Confidence < 50 → `Bad`, < 70 → `Doubtful`.
- `installed()` is `--list-langs` without `osd`, `*_vert` and `script/*`: they are not languages. It gets 4 s, because nothing is
  on the screen meanwhile. If no language is left, the message names the package of the user's language.

**macOS**

- **Select:** `/usr/sbin/screencapture -i -x -o -t png <file>`. File → success. No file and stderr contains `could not
  create image` → `NoAccess`. No file otherwise → `Cancelled`, whatever the exit code; versions differ.
- **Permission:** `CGPreflightScreenCaptureAccess()`. **Allow screen access…** calls `CGRequestScreenCaptureAccess()` and
  opens `x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture`. Both, because the
  system dialog appears only once per app and later calls do nothing visible.
- The pixels per point come from the PNG (`pHYs`: 72 pixels per inch each), because the area can be on another display than
  our window.
- The preflight answer can stay "no" in the running process after the user allowed it. So once asked in this run,
  clipt9n tries anyway. If that fails, or finds no text while preflight still says no, the second permission text is shown.
- **Recognise:** `VNRecognizeTextRequest`, accurate, language correction on, automatic language detection on.
  `installed()` is what `supportedRecognitionLanguages` returns on this Mac, never a list in our code: Turkish is missing in
  older versions. Of the two ways to write Chinese the user's comes first, as on Windows. `recognitionLanguages` = all of them in the order of §5.4 step 1: with automatic detection a language
  that nobody has set must be possible too. `minimumTextHeight` = 8 px / image height: the default
  of 1/32 would drop normal text in a tall area. Everything runs inside one autorelease pool on the worker; a stuck
  call is abandoned at the time limit, not joined.
- Confidence comes in steps (0.3, 0.5, 1.0) and 0.5 is common for correct short strings: < 0.5 → `Doubtful`, else `Good`.
- **New dependency, macOS only:** `objc2-vision` 0.3.2 without default features (69 KB of generated bindings, MIT or
  Zlib or Apache-2.0, MSRV 1.71, its `objc2` 0.6 family is already in `Cargo.lock`), plus direct entries for
  `objc2` and `objc2-foundation`. Reason: this is written without a Mac at hand. With typed bindings a wrong
  selector or argument type fails to compile; a hand-written `objc_msgSend` call would crash on the user's machine.

**Windows**

- **`unsafe` is limited to two functions,** besides single calls without pointers: `copy_screen() -> Option<Rgb>` (`BitBlt` of the virtual screen into memory) and
  `select_area(&Rgb, cancelled, deadline) -> Result<(Area, scale), _>` (the overlay with its window procedure inside; the
  scale is that of the monitor under the middle of the area). Everything after that is §5.5.
- The overlay is a topmost tool window showing the copy, dimmed, with the chosen area bright and a cross cursor. Double
  buffered; coordinates are physical pixels (winit makes the process per-monitor DPI aware). Esc or right click cancels; a
  50 ms timer also checks Esc with `GetAsyncKeyState` in case the window did not get focus, and closes it after 2 min.
  Areas under 8×8 px count as a click: the overlay stays. At the end the focus goes back to the window that had it, unless that is
  invisible, like the one behind the menu of the tray icon. All handles are owned by RAII types and gone before recognition.
- `Windows.Media.Ocr`, on a thread of `run_apart`, so that Cancel and the time limit work there too. The `windows` crate
  enters the multithreaded apartment by itself. `CoIncrementMTAUsage` keeps it, because other threads of the app come and go in it. `installed()` is
  `AvailableRecognizerLanguages`; the limit for §5.5 is `MaxImageDimension()`. Windows reports no confidence →
  `Quality::Unknown`, which counts as readable. So on Windows there is no `Some words were hard to read`, and step 6 of §5.4 can't
  recognise a script that isn't installed. The other two lines of §3.2 work there.
- **Dependency:** a direct entry for `windows` 0.62 with OCR and imaging features. The version is already in `Cargo.lock`
  through `accesskit_windows`. If another change has added the entry, only features are added.

### 5.8 Layout (`layout.rs`, shared)

A recursive cut instead of the first draft's block rules. On the same words it raised the order from 85.7 to 95.5 % and from
81.6 to 95.5 % on the two sets of pages. The smaller repair (no split at two or more wide gaps, left before right only
with vertical overlap) gave 90.0 and 81.6 %: it fixes chats, not tables with wrapped cells, lists or sidebars.

*em* is the font size. It comes from a word's box **and its letters** (`x` 0.53 em, `d` or a capital 0.72, `t` 0.66, `Ä` 0.92,
descender +0.21, comma +0.13, CJK, Hangul and Thai 0.92), so "news" and "Üdy" give the same size and baseline. The page's *em*
is the median.

**Boxes that hold a whole line** (Vision) say less. Measured on macOS 15 with all 69 pages at both scales: their height is
usually 1.2 em, but between 0.9 and 1.6 for one font (a tenth of the lines lie outside). They are too high by the same above and below, so
the baseline is 0.28 em under their middle (nine in ten within 0.13 em). Lines up to 2.0 em apart belong together there, not
1.9: that kept the paragraphs of three long articles whole and made none of 275 recorded pictures worse. The size comes from the width divided by the usual widths of
the characters, which is right to about a tenth from eight characters on; for shorter lines from the middle one of width,
height and page. A line's sides are 0.4 em further in. Two lines count as the same size up to 1.2, and columns follow within
1.6 em. Vision ends a line at every gap of 1.3 em, so nothing is lost by not knowing the words inside.

1. **Clean:** drop `Bad` words without a letter or digit. This removes icons read as symbols. At the very start and end of the text
   drop a lone `|` whose box is higher than 1.4 em: the side of a button (measured 1.5–2.5 em). A lower one stays, because
   Tesseract reads "I" as `|` ("| told you not to open that door"; 0.6–0.7 em, with a bad box up to 1.3) and the word would be
   lost. Under 0.77 em and before a small letter it becomes "I":
   capitals are 0.72 em high, and the 180 real separators and pipes of 68 pictures 0.81 em or more. Drop also a word of two or more characters that is more than twice as high as wide and as the font: icons or numbers
   below each other. What it says is never right, and its box would join all the rows beside it.
2. **Pieces and rows:** cut lines at gaps over 1.5 em. Pieces that share a height form a row. A row that leaves the first column
   empty and follows closely continues the row above (wrapped cells), unless it is (almost, boxes are uneven) as far away as the rows are from each other
   and has several cells that all start with a capital or a digit: then it is a row that doesn't repeat the first column.
3. **Columns:** find the longest run of rows with one empty strip of at least 1.1 em in common.
     Rows that lie on one side only don't end the run; they may narrow the strip.
   - Lines left and right are mostly **not level** → a sidebar: left side, then right side. A line on one side that has none
     beside it, but one on the other side less than one em away, counts as not level.
   - Level → columns only if the lines follow each other within 1.7 em and are typically 20 characters or longer on both
     sides. Otherwise it is a table, form, menu or list and stays in rows. Lines further apart, up to 1.9 em, are columns
     if both sides are running text: at least 11 em wide, six in ten lines reach four fifths of the width, and at least one
     starts with a small letter for every two that start with a capital.

   Repeat inside each side, and above and below.
4. **A row** with several pieces: cells separated by a tab, each cell joined to one line. If a cell has separate blocks (cards
   side by side), the cells follow one another as paragraphs.
5. **Paragraphs:** a line joins the one above if the baselines are ≤ 1.9 em apart, they overlap by at least half the
   narrower width, and the font sizes differ by less than 12 % (CJK 25 %). So a heading stays on its own line.
6. **Line breaks inside a paragraph** stay before a list marker (`•`, `-`, `1.`, and `・` or `«`, which is how Tesseract reads
   round bullets), if the longest line has under 25 characters, if all lines start with a digit, if three or more all start
   with a capital or a digit, and if the first word of the next line would have fitted on the line above (short line, then
   longer text: greeting, signature). They stay in three or more lines too where no sign like a comma or a point comes
   inside a line, and not just one ends the last: search suggestions, a song. Otherwise the lines are one sentence and
   are joined. In doubt they stay: one too many costs less than a schedule run together.
7. **Joining:** a space; nothing between CJK or Thai characters (Thai words in one line get a space where there is a gap); `Über-` + `setzung` → `Übersetzung`; hyphen kept
   before a capital or digit, and in a word with another hyphen, `/` or `:` (`mother-in-law`, an address); `Vor- und` keeps
   hyphen and space (und, oder, and, or, ve, veya, y, et, ou). `two-` + `minute` becomes `twominute`: only a dictionary could
   tell. A sentence that runs from one column to the next is joined too.
8. **Between paragraphs:** an empty line, or a single break if they are close or both are single lines.

If most letters are right-to-left, columns and cells go from right to left, and inside a piece the words keep the order of the
engine, which knows where a name or a number runs the other way. That, Thai and Korean were not run on real
output; they need the tests of §9.1 most.

**Japanese or Chinese from top to bottom isn't supported.** The engines read across it. Where they find rows of single
characters whose neighbours are below them, the text gets the note about words that were hard to read; often it is
`Unreadable`.

This is what makes the result good to translate: a sentence broken over five screen lines arrives as one sentence, and a
table row stays a row.

## 6. Where the shortcut is stored

**config.toml gets no new key.** 0.2.0 refuses to start on an unknown one, so a user who turned the shortcut on could not go
back. It lives in `actions.toml` (your-own-actions §3.1), which 0.2.0 never opens:

```toml
[screen]
hotkey = { modifier = "cmd", option = true, shift = true, key = "T" }     # no table = off
```

- `Actions` (`src/actions.rs`) gains `screen: Option<Item<Screen>>` with `Screen { hotkey: Option<ActionHotkey>, extra }`, taken
  out of the table in `parse` like `action` and `connection` and written by `to_toml`; a table without a shortcut or an unknown
  name isn't kept. Loading, the last good copy, conflict
  check, backup and saving are that file's. An invalid entry (`Item::Broken`, or `ActionHotkey::problem()`) switches off only this
  shortcut, is shown at its card, and is kept and written back.
- **Changing the card is an edit to actions.toml**, although it stands on the Hotkeys page: Save writes actions.toml, and
  config.toml only if another setting changed too. If actions.toml is broken, this card needs that settled first, like the
  list of actions; the rest of the page saves as before.
- Turning it on when there is no actions.toml writes the standard list with it, as every other save of that file does: eight
  references, with languages still in config.toml. So the rule "a file without any action is an error" stays as it is.
  **Restore standard actions** keeps `[screen]`.
- `reconcile` (your-own-actions §3.5) puts it before the action shortcuts. It is registered, moved and refused like them, right
  after Save, and the four existing shortcuts still win. What a shortcut runs is `Runs::Screen` or `Runs::Action(id)`, because an
  action can have the id `screen`; a press of it is `HotkeyAction::Screen`. If the system refuses it, Settings opens again on
  the Hotkeys page, with the keyboard on its letter.
- A build that has actions.toml but not this feature keeps `[screen]` in `extra` and says `actions.toml: "screen" is unknown
  and was ignored.` Nothing is lost.
- `state.toml`: `screen_hint_shown` (§3.1). `history.db`, `glossary.toml` and templates: no change. History stores the text as
  the source of the request when enabled, as for any other source, encrypted, and only for copied results.

There is no language setting, threshold, tool path or engine option: each would be a question the app answers itself.

## 7. Packaging and docs

- `package-macos.sh`: `NSScreenCaptureUsageDescription` through PlistBuddy, next to `LSUIElement`: `clipt9n reads the text
  in the area you select. The picture is read on this Mac and deleted right away.` No entitlement is needed.
- `package-linux.sh`, `LINUX-RUNTIME.txt`: `maim` (X11) or `slurp` and `grim` (Wayland), `tesseract` and its language
  packs; all optional, only for this feature.
- README: a section *Translate from the screen* (use, the sentences on privacy from §4, languages per OS, install table), the
  macOS permission next to Accessibility, `[screen]` with the other keys of actions.toml, the limits of §1, and: `It can miss
  text without saying so, for example highlighted words inside a paragraph, struck-through prices, very small speech
  bubbles and single digits in a table, above all the same digit in every row. Boxes side by side are read row by row, so select
  one of them. Compare before you send something important. On Windows it notices fewer misread words, because Windows doesn't tell
  how sure it is.` And: `Japanese
  and Chinese are only read in lines from left to right.` And, because Vision gives one box for a whole line and the number check
  of §5.5 needs one for each word: `Numbers can be misread. On Windows and Linux clipt9n compares them with the picture and
  notices many mistakes, on macOS none.`

  | | Tesseract | Language, e.g. German |
  |---|---|---|
  | Debian, Ubuntu | `tesseract-ocr` | `tesseract-ocr-deu` |
  | Fedora | `tesseract` | `tesseract-langpack-deu` |
  | Arch | `tesseract` | `tesseract-data-deu` |

- CHANGELOG *Unreleased* and the release notes: `On Windows, reading from the screen has only been tested automatically so
  far. Please report problems.` Removed after a full run of §9.4 there.

## 8. Tokens

| | Extra input | Extra output | Extra requests |
|---|---|---|---|
| Any existing use | 0 | 0 | 0 |
| Screen text | 0 beyond the text itself (all looks are local) | 0 | 0 |

- A picture sent to a vision model would cost roughly 1,000–1,600 input tokens per request, need a vision model on every
  provider, and break the privacy promise.
- No "this text comes from OCR" instruction: it would cost tokens on every request and would not work with custom templates.
- Joining broken lines (§5.8) removes a token or more per line break and dropped noise is never paid for. Showing the
  text first, with Edit and the note about missing text, avoids paying twice. The size question limits big areas.

## 9. Tests

### 9.1 Everywhere, without a desktop (`cargo test`)

- **Page fixtures** (`tests/fixtures/screen/`), all written by hand for this feature, with invented text; both authors confirm
  that nothing was copied from a source:

  | Pages | Written by | Used for |
  |---|---|---|
  | 22 of the 34 (dialog, chats, tables, menu …) | reviewer of this plan | layout, looks |
  | the other 12 of the 34, and the 8 of the single run | author of this plan | layout, looks |
  | 20 harder pages (board, timetable, calendar …) | reviewer | layout, looks |
  | 6 in Russian, Greek, Arabic, Chinese, Korean | reviewer | `Unreadable` (11 of 12 pictures; the 12th stays as a known miss) |
  | 1 in Polish (`r2/s/h/pl.html`) | reviewer | `not_installed`: detected as Polish at both scales, with a readable text |

  Change these before recording, in the copies and in the expected text:
  - `small.html`: the licence phrase in the first sentence → `This program is tested every evening on five old computers.`
  - `nav`, `table`, `table2`: `Northwind` is a known sample company → `Tarnholt`.
  - `de.html`: `030 1234567` → `030 23125 617`, from the Berlin range the Bundesnetzagentur keeps for films and books.
  - `table`, `table2`: the booking reference `NW-2212` of the same company → `TH-2212`.
  - Neutral file names: `wa`, `wadark`, `imsg`, `tgreply`, `signalde` and the author's `slack` → `chat_2` to `chat_7`; the
    second Korean page → `ko_mail`.

  25 more pages come from the review of the result, which looked for weak points: icon lists, columns with generous lines,
  tables with empty first cells or single digits, schedules, a log, hyphens in an address. Three more hold what a later review
  found: `|` as a separator and as a shell pipe, and a table with grams.

  In the repo: the HTML, Tesseract's word boxes for every look at 1x and 2x (one line per word, about 290 KB in all) and the
  expected text, checked by eye, each in one file with a heading per picture. How many letters were missed and how many
  numbers misread is recorded too, so a change to `picture.rs` or `numbers.rs` shows only after recording again. The replay fails if another look is asked for than the recorded one. Known mistakes stay
  in the expected files, so a change is seen. Whether it is one for the better stands in `scores.txt`: the share of the page's
  words (`truth.txt`) that is found, and in order. `vision`, `windows` and `windows-ja` hold the same for some pages, as macOS 15 and Windows
  Server 2025 read them. The test fails if either drops, and if under 95 % come without a note and
  the file doesn't say why. No page from the web, no picture made by others, no font file: the pages name
  free fonts (Liberation, Noto CJK, DejaVu, Inter, Carlito …) that the recording computer has. Who made what is in the README there.
  `scripts/record-screen-fixtures.sh` renders and records them again; it is a development tool, CI only uses the recorded boxes.
- `layout` in addition: German and Turkish hyphenation; Thai, Korean; Arabic columns and table; one word; no lines; 5,000 lines
  in about 100 ms (release build; the test allows a slow debug build 20 s, quadratic steps would need minutes); seeded random
  boxes never panic and never lose a word; a high `|` at both ends goes, `| told you` stays.
- `picture`: border, invert, scale and its limits; `inside` with a square, a pill, no frame, a frame at the edge;
  `local_background` and `unread` on small drawn pictures: light bubble on dark, faint grey on dark, white on a small label, a label
  that is too flat, too narrow or hollow, table lines, a gradient, noise. Five grey PNGs of the pages above (6–22 KB each: chat,
  dialog, sheet, dark mail, board; fonts Liberation Sans and Inter, both under the OFL) with expected counts 0 or ≥ 4.
- **Shifted crop:** the board PNG is 8 px larger than the crop. Cropped at all 64 starting points (0–7 px in x and y), the
  distance inside the five labels differs by at most 1 grey level (prototype 0.5; first rule 163), and nothing is left of
  their rim. In `test-linux` Tesseract reads eight of these crops, one per pixel on the diagonal, and finds `Office`,
  `Urgent`, `Text`, `Outside` and `Safety` in each.
- `read` with a scripted engine: every numbered step of §5.4 taken and not taken; never more than six looks; 39 and 40
  letters; `not_installed` only when `installed()` lacks the language; added words never overlap; cancel between looks; time
  over after the first look; 49 and 50 % readable; readable only thanks to step 5; no quality (Windows) → no claim about
  doubt; scripts English beside Japanese and Russian.
- `languages`: code tables both ways; ranking; groups; `osd`, `jpn_vert`, `script/Latin` left out; install commands per
  `os-release`; unknown ones.
- The Tesseract command has `OMP_THREAD_LIMIT=1` (checked on the built `Command`).
- actions.toml: `[screen]` round-trips; no table → off; invalid → only this shortcut off; turning it on without a file writes
  the standard list and loads without an error; Restore keeps it; config.toml stays byte-identical; a broken actions.toml blocks
  this card only; clash with each of the four and with an action.
- Flow tests with `FakeReader`: every row of §5.3 and §3.3; stale `gen`; copy during reading → result held; large text asks;
  permission text appears before any `read` call, and `read` is never called without a gesture; quit during a read cancels
  it; the log contains neither text nor path. **Typing:** 20,000 people with different habits type words, signs, digits,
  corrections, Tab and Enter once or twice, with pauses of 0.1 to 5 s, in a picker that opens at any moment, and nothing runs; a
  digit or Enter after a short look does. **Blur:** recognised text, edited text and the size question survive it, a
  clipboard picker still closes; a new selection that is cancelled or fails keeps the old text. **Progress:** nothing at
  700 ms, window at 900 ms.
- **One flow test per shortcut** (picker, tray › Translate clipboard, selection, Replace, action), each with a resting screen text
  in the background, picker and size question:
  - picker and tray: clipboard same → screen text; changed → new clipboard, and the next digit sends **that**; no revision and
    no print → screen text;
  - selection: picker with the selection; Replace: the selection is replaced; action: runs with the selection;
  - Replace without a selection, and an action that fails after it replaced the source: state, source text, kind and
    clipboard mark are the old ones; each with the focus in our window: as in a picker today;
  - picker shortcut with the focus in our window: the previous app is still the user's app, never clipt9n;
  - each with edited text, with the editor open, with a Custom draft, and with that draft in its size question: the same work
    is in front, unchanged, and nothing was captured or sent.
- kittest: labels `Screen text`, `Edit text`, `Try again`, `+14 more lines`; hint shown once; focus on the first button; note
  line has a name; preview shown with `show_preview = false`; six lines at full height and one when short; no overlap
  (existing layout lint); the progress window with reduced motion; editor keeps text on each exit.

### 9.2 Against the real thing

The tests are in the jobs that native-selection has added. On Linux they run with all the others, one after the other on the
same X server. On Windows they are a run of their own, because their overlay takes the focus from the windows of the others.

| Where | What |
|---|---|
| `test-linux` (Xvfb, `CLIPT9N_DESKTOP_TESTS=1`, `maim`, `tesseract` with eng, deu, tur, jpn; `tests/screen_text_x11.rs` draws the windows and moves the pointer through `x11rb`, a dev-dependency) | `ScratchPicture`: modes, `take`, drop on panic, sweep ignores foreign folders and symlinks. `run_tool`: cancel, timeout, pipe held open by a grandchild, output limit. End to end: window with known text → drag → expected text; Esc; no text; shortcut held for 2 s; a letter ends the selection; missing tools via an empty `PATH`. A real window under a real window manager (`openbox`): shown without the focus, the keys go on to the user's window; asked for, they arrive in ours. **Under load:** with two busy threads per core, three pictures of the fixtures are read within a generous limit (with four threads of Tesseract they don't finish in a minute). Every test says `X11: RAN` or `X11: SKIPPED`; the job fails if one was skipped or didn't run |
| `test-macos`, separate step `--ignored vision_` | prints macOS version and `supportedRecognitionLanguages`. Reads five PNG fixtures (15–25 KB each): English prose in two columns, a German letter, Turkish, Japanese, a dark chat (no page is German in two columns). Turkish: exact text if listed, else `not_installed`. Two of them at 2x as well. Prints how much of each text is right, with and without signs and line breaks, into the job summary, and fails under 95 % |
| `test-windows`, separate step `platform::screen::` | overlay opens on a real desktop, takes posted mouse messages, returns the area; a click doesn't end it; Esc, right click, cancel and the time limit do; a copy of the screen shows the area bright and the rest dimmed; no handles leak over 50 runs. A step before it tries `Add-WindowsCapability -Online -Name Language.OCR~~~en-US~0.0.1.0` (may fail). The test then reads the pictures it has a language for and prints `Windows OCR: read the fixture` or `Windows OCR: NOT RUN, no language installed` and the step writes that line into the job summary. If the language could be installed and nothing was read, the job fails. German, Turkish and Japanese were read there once (0.99, 1.00 and 0.99 of the letters right); installing one takes eleven to fifteen minutes, so CI does without |

### 9.3 Existing tests

No existing assertion changes, except that tests constructing `SizeConfirmModel { selection }` or calling `blur_action`
use the new form. `blur_action(Showing)` for a clipboard text stays `Dismiss`.

### 9.4 Manual script, about 5 minutes per OS

`TESTING.md`, *Text on the screen matrix*, has the script. These were its first rows:

| # | Do | Expect |
|---|---|---|
| 1 | Tray › Translate from screen…, drag over a paragraph of a web page | picker with the paragraph as one sentence flow, the menu is not in the picture; a line about the shortcut, only this time; digit → translation on the clipboard |
| 2 | Settings › Hotkeys, turn on the shortcut, Save, press it | works without a restart |
| 3 | Start it, Esc | nothing happens, focus stays in the app you were in |
| 4 | Drag over a photo; over an empty area | `No text found`, Try again works |
| 5 | A dark chat with your own messages; a dialog with buttons; one button with some space around it; a board with small coloured labels | everything that you see is in the text |
| 6 | Two columns; a menu; a table; a settings page with a sidebar | columns one after the other; one menu item or table row per line |
| 7 | Second monitor with another scale | the area matches what you dragged |
| 8 | Click the original window while the picker is open, press the picker shortcut; click away again, copy something, press it again | first the screen text is still there; then the picker shows what you copied |
| 9 | Edit text, change a word, Esc, digit | the changed text is translated |
| 10 | Copy something while the picker is open, then pick | your copy stays; the result is held |
| 11 | Look in the temporary folder (macOS `open $TMPDIR`, Linux `$XDG_RUNTIME_DIR`) | no `clipt9n-screen-…` folder |
| macOS | First use without permission | our text, then the system dialog; after allowing (and reopening if asked) step 1 works |
| macOS | Japanese or Chinese text; Turkish text | recognised without setting anything; Turkish may show the note |
| Windows | German text with English and German installed; French text without French; no OCR language at all | umlauts are right; a note that French isn't installed; the message, and its button opens the settings page |
| Linux | Remove `tesseract` | the message names the right package; after installing, Try again works without a restart |
| Wayland | Tray item on Sway, KDE | works, or names the missing tool |

## 10. Steps (each ends with fmt, clippy, all tests, lint and both cross checks)

1. **Pure core:** `screen_text::{picture, layout, languages, read}`, types, messages, page fixtures.

   A Python prototype produced the numbers of §2 and was the reference for everything the text above leaves open. It isn't
   part of the repository. The pages it was measured with that can be published are in `tests/fixtures/screen/pages`.
2. **App and UI with a fake reader:** states, blur, picker changes, problems, progress window, size question, flow and kittest tests.
3. **Linux:** `ScratchPicture`, `run_tool`, tools, Tesseract, tray item, end-to-end and load tests. First,
   because it can be run for real here and proves the whole path. Until steps 4 and 5 land, the other systems have a reader
   that answers `Failed`, and the branch is not merged before both are in.
4. **macOS:** permission, `screencapture`, Vision, fixtures, CI step, Info.plist.
5. **Windows:** capture, overlay, OCR, CI steps.
6. **Edit text** (§3.2). Separate commit; everything else works without it.
7. **Shortcut:** `[screen]` in actions.toml, `reconcile`, Settings card, hint line. If the picker has the search field of "Your own
   actions" by then: see §3.1.
8. **Words:** README, CHANGELOG, `TESTING.md`, `LINUX-RUNTIME.txt`.

## 11. Rejected

- **Vision model of the provider:** §8.
- **Bundled OCR (Tesseract library, `ocrs`, ONNX models):** models in the repo or a download at first use, C++ builds on
  three systems, worse results than the systems' own engines on macOS and Windows.
- **ScreenCaptureKit or an own overlay on macOS:** much unsafe code nobody here can run, for the picture that
  `screencapture` already delivers with the interface users know (Space selects a window).
- **`ms-screenclip:` on Windows:** puts the picture on the clipboard, into clipboard history and possibly into the cloud
  clipboard, and newer versions save it to disk.
- **Desktop portal on Wayland:** common implementations save a copy in the user's Pictures folder and add two clicks. It would
  break "never kept" exactly where it is needed. Reconsider if the portal gains a memory-only answer.
- **`tesseract` on all systems:** an extra install on the two systems that don't need it.
- **`scrot`:** fails while a key is held and needs a retry loop; `maim` does the same job without one.
- **Guessing better text with `--psm 11` or a third scale:** invents text on photos; doubles the time for 0.2 points.
- **The local background always, or as the only look:** §2.3. Always costs every user half a second for a gain on one
  picture in six.
- **Strong edges as the sign of missing text:** §2.3.
- **Block rules with exceptions for the layout:** §5.8.
- **A setting for the languages:** the second look with the detected language does what it was for.
- **A copy-only "grab text" action:** Edit text allows Cmd/Ctrl+A, C. A separate button can come later.

## 12. Risks

| Risk | Answer |
|---|---|
| `screencapture` or the permission behaves differently on some macOS version | outcome is decided by "is there a file", not by exit codes; every other answer ends in a text with a next step; manual script |
| macOS 15+ asks again from time to time whether clipt9n may record the screen | system behaviour; README explains it. The system dialog appears, clipt9n's text follows if refused |
| macOS: holding Control while releasing sends the picture to the clipboard | behaviour of the system tool; seen as cancelled; README note |
| The Windows overlay was never run by the author on real Windows | CI drives it with real messages; keyboard, right click and a time limit all close it; `unsafe` only in two functions; release notes say it |
| Vision and Windows boxes differ from Tesseract's, on which the layout was measured | both were recorded for all pages on GitHub's computers and the rules adapted to them (§5.8); some of these recordings are fixtures; distances are relative to the font size; breaks are kept when in doubt; text is visible and editable |
| Highlighted words inside a paragraph, struck-through prices, subtitles over video and a two-letter word on its own can be missed or garbled **without** a note | stated in README (§7); the text is shown first; for selected text there is the selection shortcut |
| Reading order in a code editor with a file tree, boxes or cards side by side or a calendar | words are there but mixed, row by row; visible in the preview; drag over one part instead |
| **Windows** reports no confidence: junk from a picture or from a script that isn't installed comes without a note there | stated in README (§7); the preview shows it before anything is sent |
| A forgotten screen text in the background appears when something else was wanted | only the picker shortcut and tray › Translate clipboard bring it back, and only while the clipboard is the same; all other shortcuts pass it by. An **edited** text does come to the front of every shortcut until it is sent or closed with Esc: that is the price for not losing what was typed |
| HDR or protected windows are pale or black in the picture | `No text found` with Try again |
| GNOME removes access for `gnome-screenshot` | `The screen couldn't be read`; X11 session or another tool; stated in README |
| your-own-actions changes its file or registrar again | only step 7 depends on it; without it the feature is complete with the tray item |
