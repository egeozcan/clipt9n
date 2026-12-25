# clipt9n manual testing

## Release target

M8 release readiness requires:
- macOS Day-1 pass complete.
- VoiceOver pass complete for prompt, history, setup wizard, and tray-confirm modal.
- Latency benchmark recorded in `docs/benchmarks/<date>.md`.
- Linux and Windows smoke rows attempted or explicitly marked blocked with environment details.

## Automated evidence (2026-08-08)

The commands below were most recently run in the `fix/final-wave` worktree on Apple Silicon macOS. Results are updated only from command output; environment-bound checks remain blocked below.

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | **PASSED** |
| `cargo clippy --all-targets --all-features -- -D warnings` | **PASSED** |
| `cargo test --all-features` | **PASSED**; 454 passed, 1 intentionally ignored keychain integration test |
| `scripts/lint-platform-discipline.sh` | **PASSED** |
| `cargo package --allow-dirty --list` | **PASSED**; 107 entries, no prohibited secret/local paths |
| `cargo build --release` | **PASSED** |
| `cargo +1.96.0 check --locked` | MSRV gate (CI) |
| `cargo +nightly fuzz run history_decrypt_fuzz -- -runs=100` | **PASSED**; 100 runs completed without a failing input |
| `scripts/package-macos.sh` plus `lipo -info` | **PASSED**; bundle version 0.0.1, x86_64 + arm64; Developer ID signed (hardened runtime, timestamped) |

The locked dependency graph requires Rust 1.96 (`parlance 0.1`, via egui 0.38); CI installs exactly Rust 1.96.0 and runs `cargo check --locked` as the MSRV gate.

The eframe/egui 0.38 upgrade removed `block 0.1.6` (previously pulled in through `eframe 0.31.1` → `wgpu 24` → `metal 0.31`), so the locked graph currently has no future-incompatibility warnings. CI still runs `cargo check --locked --future-incompat-report` and prints `cargo report future-incompatibilities` whenever a dependency reports one, so new warnings stay visible rather than suppressed.

## Environment-bound release evidence

| Requirement | Result | Exact environment needed to unblock |
|---|---|---|
| VoiceOver prompt/history/setup/tray checks | **BLOCKED** | A macOS 13+ interactive desktop with VoiceOver enabled and a human operator able to verify announcements and focus order. |
| Intel Mac runtime of universal app | **BLOCKED** | Physical x86_64 Intel Mac running macOS 13+; build, launch, and exercise the packaged `.app`. |
| Linux runtime smoke | **BLOCKED** | Interactive x86_64 Linux desktop with a StatusNotifierItem-capable GNOME/KDE session, system keyring, clipboard, and global-hotkey access. |
| Windows runtime smoke | **BLOCKED** | Interactive x86_64 Windows desktop with Explorer shell tray, clipboard, notification, and global-hotkey access. |
| Real-provider latency report | **BLOCKED** | Approved provider credentials, permission to incur API charges, network access, and a representative machine/network with conditions recorded. |
| Developer ID signing | **CONFIGURED** | `scripts/package-macos.sh` signs with the keychain's Developer ID Application identity. The release workflow imports it from the `MACOS_CERTIFICATE_P12_BASE64` / `MACOS_CERTIFICATE_PASSWORD` secrets into a temporary keychain and fails unless the app is Developer ID signed. |
| Apple notarization and stapling | **CONFIGURED** | The release workflow submits the signed app with `notarytool` (`APPLE_ID` / `APPLE_APP_SPECIFIC_PASSWORD` / `MACOS_TEAM_ID` secrets), fails unless the verdict is `Accepted`, then staples the ticket and checks `stapler validate` and `spctl --assess`. |

## Translation matrix

| Source | Action | Target/instruction | Expected | Result |
|---|---|---|---|---|
| EN | Translate | EN | unchanged | [ ] |
| EN | Translate | DE | German output | [ ] |
| EN | Translate | TR | Turkish output | [ ] |
| DE | Translate | EN | English output | [ ] |
| DE | Translate | DE | unchanged | [ ] |
| DE | Translate | TR | Turkish output | [ ] |
| TR | Translate | EN | English output | [ ] |
| TR | Translate | DE | German output | [ ] |
| TR | Translate | TR | unchanged | [ ] |
| EN | Fix grammar | - | minimal edits, stays English | [ ] |
| DE | Fix grammar | - | minimal edits, stays German | [ ] |
| TR | Fix grammar | - | minimal edits, stays Turkish | [ ] |
| EN | Rewrite | - | clearer, stays English | [ ] |
| DE | Rewrite | - | clearer, stays German | [ ] |
| TR | Rewrite | - | clearer, stays Turkish | [ ] |
| EN | Custom | make formal | follows instruction | [ ] |
| DE | Custom | summarize | follows instruction | [ ] |
| TR | Custom | bullet list | follows instruction | [ ] |

## Setup wizard matrix

| Scenario | Expected | Result |
|---|---|---|
| No key, keychain available | wizard opens | [ ] |
| Invalid key | 401 shown, key retained | [ ] |
| Network down | network error shown, key retained | [ ] |
| Sample translation unchecked | save allowed after connectivity warning | [ ] |
| Provider switch mid-wizard | rows reset, key retained | [ ] |
| Keychain unavailable | env-only mode | [ ] |
| Stale key during translation | wizard auto-opens | [ ] |

## Tray and history matrix

Mark each row with `OS / date / result`. Rows mirror the M7 README smoke matrix.

| OS | Surface | Expected | Result |
|----|---------|----------|--------|
| macOS | Tray icon appears in menu bar at startup | Visible | [ ] |
| macOS | Click tray → menu drops down | Menu visible | [ ] |
| macOS | Translate clipboard menu item | Prompt window appears | [ ] |
| macOS | Open history menu item | History window appears | [ ] |
| macOS | Open glossary menu item | Default editor opens glossary.toml | [ ] |
| macOS | Reload glossary menu item | Glossary re-reads without restart | [ ] |
| macOS | Edit prompt templates menu item | Template editor opens with all four actions | [ ] |
| macOS | Template edit → Save | Next translation uses the new prompt with no restart | [ ] |
| macOS | Template Reset to default → Save | Override file deleted; built-in prompt runs again | [ ] |
| macOS | Reload prompt templates menu item | Externally edited .j2 takes effect without restart | [ ] |
| macOS | Re-run setup wizard menu item | Wizard window appears | [ ] |
| macOS | Hide icon → confirm | Tray disappears; relaunch w/o flag still hidden | [ ] |
| macOS | Hide icon → cancel | Tray remains; no state.toml change | [ ] |
| macOS | Relaunch with --show-tray | Tray reappears; subsequent launches show it | [ ] |
| macOS | Stale API key 401 | Wizard auto-opens; tray pill flips amber → red | [ ] |
| macOS | Accessibility permission revoked | Tray pill amber; tooltip says "permission needed" | [ ] |
| macOS | Glossary malformed | Tray pill amber; app still translates | [ ] |
| macOS | Hotkey already in use | Tray pill amber; tray menu remains the entry point | [ ] |
| macOS | Wizard Save-and-start | Next translation uses new key with no restart | [ ] |
| macOS | History encryption round-trip | Insert → Cmd+Option+H → row decrypts | [ ] |
| macOS | History viewer search | Search field filters rows after decrypt | [ ] |
| macOS | History corruption recovery | Random bytes in history.db → app starts with history disabled | [ ] |
| Linux | Tray icon in supported DE (GNOME/KDE) | Visible via StatusNotifierItem | **BLOCKED** — requires interactive x86_64 Linux GNOME/KDE with StatusNotifierItem, clipboard, and hotkey access |
| Linux | Tray icon in headless DE (no SNI) | Logs warn; hotkey still works | **BLOCKED** — requires interactive x86_64 Linux session without an SNI host but with clipboard and hotkey access |
| Linux | Open glossary launches via xdg-open | Default editor opens | **BLOCKED** — requires interactive x86_64 Linux desktop with xdg-open and a configured editor |
| Windows | Tray icon in shell tray | Visible | **BLOCKED** — requires interactive x86_64 Windows desktop with Explorer shell |
| Windows | Right-click tray → menu | All 7 items present | **BLOCKED** — requires interactive x86_64 Windows desktop with Explorer shell |
| Windows | Open glossary via native `ShellExecuteW` | Default editor opens without a command shell | **BLOCKED** — requires interactive x86_64 Windows desktop with a configured editor |

## Your own actions matrix

What the automated tests can't cover: real shortcuts, real keychains and screen readers.

| OS | Check | Expected | Result |
|----|-------|----------|--------|
| macOS, Windows, X11 | Give an action a shortcut and press it with text selected in a browser, an editor and a terminal | Copy, Review and Replace each do what the action says; nothing is sent without a selection | [ ] |
| macOS, Windows, X11 | Give one action the letter K and another, with another provider, the letter C; hold K's shortcut for 0.1 s and for 1 s | K's action runs, C's never | [ ] |
| macOS, Windows, X11 | With more than nine actions, start the app, press the picker's shortcut and quickly type two letters and Enter; repeat with the window already used once | It never runs an action you didn't mean: it runs the one you typed, or Enter only selects a row, the footer says `Enter again to run`, a screen reader says so too, and the next Enter runs it | [ ] |
| macOS, Windows, X11 | The same list: start the app, press the picker's shortcut and then only Enter, after about half a second and after a second; repeat with the window already used once | At the first opening a fast Enter may only select the row, the footer says `Enter again to run`, and the next one runs it. After a second, and at later openings, one Enter is enough | [ ] |
| macOS, Windows, X11 | With nine actions or fewer, start the app, press the picker's shortcut and Enter as fast as you can | One Enter runs the selected row, at the first opening too | [ ] |
| macOS, Windows, X11 | Give one action `Ctrl+Alt+Shift+K` and another `Ctrl+Alt+K`; hold the first for 2 s, let go of Shift, then of the rest | The second action never runs | [ ] |
| macOS, X11 | Put the cursor in a line in Obsidian or overleaf.com, select nothing, press an action's shortcut | The picker opens with the line, `Maybe nothing is selected`; nothing is sent before Enter | [ ] |
| Windows | The same | Known limit: the line is sent | [ ] |
| macOS, Windows, X11 | Choose a shortcut another app has, then Save | Settings stays open on it, "Saved. … is used by another app."; tray amber until it is changed | [ ] |
| macOS | Choose a shortcut macOS itself uses | Note what happens: macOS may not report it | [ ] |
| Windows | Choose `Ctrl+Alt+S` with a Polish keyboard layout | The AltGr note is shown | [ ] |
| macOS, Windows | Add an action with a second provider and its own key | A second keychain entry (`<type>-actions`); the main key is unchanged | [ ] |
| macOS, Windows | Remove that connection and save | Only the second entry is gone | [ ] |
| Linux (Wayland) | Run `clipt9n --action <name>` from a shortcut of the desktop | The clipboard is replaced | [ ] |
| Any | Use a 0.2.0 folder, change the list, start 0.2.0 again, then this version | 0.2.0 shows its eight actions; the list is back afterwards | [ ] |

## Review matrix

What the automated tests can't cover: input methods, screen readers and real keyboards.

| OS | Check | Expected | Result |
|----|-------|----------|--------|
| macOS, Windows, Linux | Fix grammar with Review, press `E` and write a sentence with a Japanese or Chinese input method; accept one suggestion with Enter and cancel one with Esc | Both keys belong to the input method: nothing is copied and the editor stays open. With it closed, `Esc` closes the editor | [ ] |
| macOS, Windows, Linux | With that input method still on, close the editor and press `C`, `S` and `B` | Each presses its button once, or does nothing if the input method takes the letter; never two requests | [ ] |
| macOS (VoiceOver), Windows (NVDA) | Open a corrected text and read the marked changes | One text: the number of changes, then the sentence with "removed …" and "… replaced with …" | [ ] |
| macOS (VoiceOver), Windows (NVDA) | Move to Shorter and More formal, also with a text that is too long | The address is read out, or why the button is off | [ ] |
| macOS (VoiceOver), Windows (NVDA) | Press `C`, `S`, and `B` twice | Each time one short text says what is shown now: "Fix grammar, 4 changes", "Shorter" | [ ] |
| macOS, Windows, Linux | Hold `Shift` while you pick Fix grammar, and go on typing a sentence until the result is there and longer, at your usual speed | Nothing is sent, the editor stays closed; the window says that letters work after a pause | [ ] |
| macOS, Windows, Linux | Set the slowest key repeat of the system, hold `E` for three seconds, then hold `S` | The held `E` adds no letters to the text; the held `S` sends one request | [ ] |
| macOS, Windows, Linux | Use a Dvorak or Turkish F layout, then a Russian or Greek one | The letters on the buttons work: by what the key writes, or where the Latin letter is | [ ] |
| macOS, Windows, Linux | Open Review, disconnect the network and press `S` | The window grows for the notice, stays on the screen and doesn't jump; the text is unchanged | [ ] |
| macOS | Edit a result, then press `Cmd+S`, `Cmd+E` and `Cmd+F` with the editor closed | Nothing happens | [ ] |
| macOS (VoiceOver), Windows (NVDA) | Open a result with two warnings and solve one of them in the editor | After a pause the other one is read out; the cursor stays where it was | [ ] |

## Translation memory matrix

What the automated tests can't cover: the real keychain of each system, two running copies with a real desktop, and screen readers. The tests use a stand-in for the keychain.

Start each system with an empty config folder (`clipt9n --config <new folder>/config.toml`). The key is the keychain entry `clipboard-translator` with an account that begins with `memory-key-`:

| System | Where to see and change it |
|---|---|
| macOS | Keychain Access, "login" keychain. Lock and unlock it there |
| Windows | Credential Manager, "Windows Credentials", "Generic Credentials". It can't be locked |
| Linux | Seahorse ("Passwords and Keys") for GNOME Keyring, KWalletManager for KWallet. Lock and unlock it there |

To store something, translate a short text with Review, change one word and copy it.

| OS | Check | Expected | Result |
|----|-------|----------|--------|
| macOS, Windows, Linux | Correct a translation, press **How it works…**, then **Turn on** | At most one question from the system; the window says `Turning it on…` until it is answered. Then the tick is there, and the keychain has one new entry | [ ] |
| macOS, Windows, Linux | Copy the corrected text, copy the source again and open the picker | The action is marked `Saved`; it copies your version without a request, also with the network off | [ ] |
| macOS, Windows, Linux | Quit and start again, then open **Translation memory…** | The entry is there. No question from the system, except on Linux while the keyring is locked | [ ] |
| macOS | Turn the memory on, replace the app with one that is signed differently and start it. Press **Deny** when macOS asks for the key | `Paused: the system's keychain can't be read.` Translating works, nothing is marked `Saved`, and the tray stays usable while the question is open | [ ] |
| macOS | Press **Try again** and allow it | The entries are there again | [ ] |
| macOS, Linux | Lock the keychain, start clipt9n and cancel the system's question | Paused as above. After unlocking it, **Try again** brings the entries back | [ ] |
| macOS, Linux | Lock the keychain while clipt9n runs, then copy another corrected text | It is stored as before, because the key is needed only when the memory is opened | [ ] |
| Linux | Turn it on without a Secret Service (stop GNOME Keyring or KWallet first) | The keychain isn't available, and the memory stays off. The text you are reviewing is still there and can be copied | [ ] |
| macOS, Windows, Linux | Choose **Delete all…** and confirm | The list is empty at once. The old key is gone from the keychain and a new one is there | [ ] |
| macOS, Linux | Lock the keychain, then choose **Delete all…**, confirm and cancel the system's question | The entries are deleted all the same, and the window says that the memory is off because there is no new key. They are not back after a restart | [ ] |
| macOS, Windows, Linux | Quit, delete the key in the keychain and start again | `The stored translations can't be read any more.` **Delete all and start again** asks first and then works | [ ] |
| macOS, Windows, Linux | Turn the memory off and restart | No question from the system. The window says how many entries are still stored | [ ] |
| macOS, Windows, Linux | Start a second clipt9n with the same config folder | One of the two says `Paused: another clipt9n is using it.` After the other one has quit, **Try again** works | [ ] |
| macOS, Windows, Linux | Correct a text with a password or a phone number in it | There is no tick, and the window says why. Nothing new is in the list | [ ] |
| macOS, Windows, Linux | Open a `Saved` row with Shift, press **Forget**, then **Undo** | The line says that the translation was deleted, and `Undo` is not where `Forget` was. After `Undo` the entry is in the window again as it was. If you leave the text first, it stays deleted | [ ] |
| macOS, Windows, Linux | Change the same word in the same way in three different texts | It is suggested in Review with the next such text and in the window. **Add to glossary…** opens the editor on it, which asks for the basic form; Cancel leads back and leaves the glossary as it was | [ ] |
| macOS (VoiceOver), Windows (NVDA), Linux (Orca) | Go through the review window, the question and **Translation memory…** with Tab and the arrow keys | The tick has its state, `Forget` and `Translate again` say what they do, the question reads its text, and each entry is read with its kind and age | [ ] |
| Any | Turn on **Also send similar corrections as examples**, correct a single sentence, copy it, then copy the same sentence with another day or name and open the picker | The action is marked `+1 example` within a moment, and nothing on screen moves when the mark comes. Pick it with Shift: the translation has the other day or name, and Review says `Sent with 1 earlier correction` | [ ] |
| Any | The same with more than 12 actions in the list, on a small screen or with a large display scale | The list scrolls and **Use earlier translations** stays. If the screen is too low even for that, no action is marked `+1 example`, and Review says nothing about any | [ ] |
| Any | The same with a text of about 40,000 characters that ends with such a sentence | The picker can be used at once. If you pick the action before the mark is there, no example goes along, and Review says nothing about any | [ ] |
| Any | Switch the network off, pick a row with `+1 example`, delete the entry in **Translation memory…**, switch the network on and press Retry | The line at Retry names 1 earlier correction before the entry is deleted and none after it | [ ] |
| Any | Change the API key in Settings, then open the picker on the same sentence | No mark. **Translation memory…** says that the correction was made with another service or API key | [ ] |
| macOS (VoiceOver), Windows (NVDA), Linux (Orca) | Go to the second switch and to a row with `+1 example` | The switch reads what is sent, to whom and the risk; the row says how many corrections it sends and where to | [ ] |
| Any | Start with a log as under [Selected text](#selected-text-matrix), do all of the above and search the log for your texts | None of them is in it | [ ] |

## Long text and warnings matrix

What the automated tests can't cover: real models and screen readers. Use a text of about 40,000 characters with numbers, links and several paragraphs, for example a long article.

The warning never means that the rest is right: a wrong word, a changed name, a number up to 12, most changed times and a lost short sentence aren't noticed.

| OS | Check | Expected | Result |
|----|-------|----------|--------|
| Any | Translate it with each provider you have a key for | Parts are counted up, the bar never goes back, all paragraphs are there and the wording is consistent across parts. Note false warnings | [ ] |
| Any | The same with Ollama and a small model | As above; it can take minutes without "sent nothing for 30 s" | [ ] |
| Any | Press Esc after a few parts, then Retry | Title `Stopped`; the result is complete, and the provider's usage page shows no part twice | [ ] |
| Any | Switch the network off after a few parts, on again, then Retry | The failed request says how many parts are kept; Retry sends the rest | [ ] |
| Any | Switch to another app while it runs, then quit from the tray menu | Quit asks; Cancel lets it run on, hidden | [ ] |
| Any | Put a glossary term into the text that the model won't use, and translate | A warning names the term; after Copy, the same text is copied without one | [ ] |
| macOS | VoiceOver during a long text, a wait for the rate limit and a warning | Each part is announced once; the warning is read with its first 12 lines; Tab reaches Show all, the open list, Source, Discard, Later and Copy, and the arrow keys scroll the list | [ ] |
| Windows | The same with Narrator | As above | [ ] |

## Selected text matrix

"Replace" is `Cmd+Option+U` (`Super+Alt+U` on Windows and Linux), "Translate" is `Cmd+Option+Y` (`Ctrl+Alt+Y`).

Before each row, put `Guten Morgen` into the app and copy something formatted from a web page. Mark each row with `OS / date / result`.

If a row fails, quit clipt9n and repeat the row with a log, once as below and once with `--selection=copy` (on macOS `--args --selection=copy`). Each try writes a line that names the route and the outcome, never the text. `--selection=auto` brings the normal behavior back.

```text
macOS    open -a clipt9n --stdout ~/clipt9n.log --stderr ~/clipt9n.log
Windows  cmd /c "clipt9n.exe > %USERPROFILE%\clipt9n.log 2>&1"
Linux    clipt9n > ~/clipt9n.log 2>&1
```

On macOS, use `open`: started from Terminal directly, clipt9n would need Terminal's Accessibility permission.

### Every system

About 5 minutes. Select the text and press Replace.

| # | Where | Expect | Result |
|---|---|---|---|
| 1 | macOS TextEdit and Notes / Windows Notepad / Linux gedit | Replaced; undo restores it. macOS and Windows: the clipboard still holds the web content | [ ] |
| 2 | Chrome text box; Slack or Gmail with bold words, a list and a link | Replaced; bold words, list and link are kept and the link opens the same page; one undo restores it | [ ] |
| 3 | Same as 2, click another field while the request runs | Nothing replaced, `Result copied` | [ ] |
| 4 | Same as 2, hold Alt (Mac: Cmd) and press Tab as the result arrives | Nothing lands in the other app | [ ] |
| 5 | Same as 2, copy something else while the request runs | `Result held`; the clipboard holds your copy | [ ] |
| 6 | Password field | `No selected text read`, nothing is sent | [ ] |
| 7 | Terminal with `sleep 60` running and some text selected | `sleep` keeps running, `Result copied`. Linux: the picker opens with `Last highlighted text` | [ ] |
| 8 | Word | Replaced; undo restores it | [ ] |
| 9 | VS Code | macOS: replaced, and with nothing selected nothing is inserted. Windows, Linux: `Result copied` | [ ] |
| 10 | Notes or Gmail, text with a picture | The picture is still there, `Result copied` | [ ] |
| 11 | Text on a web page that can't be edited | `Check the replaced text`: the app can't confirm a paste; the clipboard holds the result | [ ] |

### macOS

| # | Do | Expect | Result |
|---|---|---|---|
| 1 | Read the log of the CI job `test (macOS)`, step "select and replace in TextEdit" | `TEXTEDIT: RAN…`, and what it says about `Cmd+Z`; the job fails if it was skipped | [ ] |
| 2 | Copy a file in Finder. In a Gmail draft in Safari, select text with an inline picture, Replace | The picture stays, `Result copied` | [ ] |
| 3 | Start Chrome fresh, Replace in a text box, twice | Replaced both times, also the first time | [ ] |
| 4 | Word, Pages and a heavy page in Safari: Replace five times each | Never a wrong `The window or the selection changed`, `Check the replaced text`, or text inserted twice | [ ] |
| 5 | Notes, and an RTF document in TextEdit: select text with a picture, Replace | The picture stays, `Result copied` | [ ] |
| 6 | Turn the Accessibility permission off while clipt9n runs, press both shortcuts | The message names the permission | [ ] |
| 7 | Password fields in System Settings, Safari and Chrome, both shortcuts | Nothing is read or sent | [ ] |
| 8 | Replace in TextEdit; run `kill -STOP <pid of TextEdit>` while the request runs, later `kill -CONT <pid>` | Note how long clipt9n freezes (at most a few seconds). The text appears at most once | [ ] |
| 9 | Copy formatted text in Safari, Chrome and Firefox in turn; each time Translate a selection in Slack or VS Code, then paste into Pages | The formatting is unchanged | [ ] |
| 10 | Terminal and iTerm2: select text, Replace | `Result copied`, nothing is typed | [ ] |
| 11 | Obsidian or overleaf.com: put the caret in a line, select nothing, Replace | `No selected text read`, the line stays as it is | [ ] |
| 12 | Windows App (Remote Desktop) or a virtual machine: select text inside, Replace | `Result copied`, nothing is typed | [ ] |
| 13 | The demo of the Ace editor (ace.c9.io) in Chrome and Safari: select 10 lines, Translate, twice. The Monaco playground in Safari: the same with more than 1000 characters | The picker shows the whole selection | [ ] |
| 14 | The Monaco playground in Chrome, language "plain text": select one word, Replace | Replaced | [ ] |
| 15 | Copy a picture, then Replace a selection of 10 lines in the Ace demo | `the clipboard holds content that clipt9n can't put back…`; nothing is sent | [ ] |

### Windows

| # | Do | Expect | Result |
|---|---|---|---|
| 1 | Run `conhost.exe cmd`, in it `ping -t localhost`, mark nothing, press both shortcuts. Again in Windows Terminal, and with `vim` in WSL | The ping goes on, `vim` gets no key | [ ] |
| 2 | Copy formatted text in Chrome. In new Outlook, new Teams and WhatsApp: Translate, then Replace a selection. Paste into Word | Translated and replaced; the formatted text is still on the clipboard after Translate | [ ] |
| 3 | Notepad: select one of several lines with Shift+Down, Replace. Then `Ctrl+Z`. Again with `Ctrl+A` | The next line stays a line of its own; undo restores the text | [ ] |
| 4 | A RichEdit app (WordPad up to Windows 11 23H2, else Jarte), Replace: `Ctrl+A`; a selection with a picture; one with a table; one with a link | Replaced; `Result copied` for the picture and the table; the link's address isn't inserted as text | [ ] |
| 5 | Word, a WPF app and a Windows 11 app: Replace five times each | Never a wrong `The window or the selection changed` | [ ] |
| 6 | Copy formatted text in Firefox, Translate a selection elsewhere, paste into Word | The formatting is there, also on the first try | [ ] |
| 7 | Remote Desktop: Replace a selection in remote Word, and click into a remote terminal with a running command while waiting | The command goes on, `Result copied` | [ ] |
| 8 | MobaXterm: press both shortcuts while a command runs | The command goes on | [ ] |
| 9 | An app run as administrator: both shortcuts | The message says that the app runs as administrator | [ ] |
| 10 | Password fields in the sign-in page of a browser and in a classic dialog | Nothing is read or sent | [ ] |
| 11 | Read the log of the CI job `test (Windows)` | `WINDOWS: RAN` for `the keystrokes`, `the console`, `the control's id` and `UI Automation`; the job fails if one was skipped | [ ] |
| 12 | Obsidian or overleaf.com in Chrome: put the caret in a line, select nothing, Replace | Known limit: the translated line is inserted at the caret. One `Ctrl+Z` removes it | [ ] |
| 13 | A dialog with a one-line field (Save as): select the name, Replace with an action that answers in several lines | `The result has several lines, but this field takes only one.` The name stays | [ ] |
| 14 | Office with a Loop component: copy formatted text, Translate a selection inside the component, paste into Word | Translated; the formatted text is still on the clipboard | [ ] |
| 15 | Triple-click a paragraph in a web editor and in Word, Replace | Replaced, no empty line is added after it | [ ] |

### Linux

| # | Do | Expect | Result |
|---|---|---|---|
| 1 | A Wayland session: copy a file in the file manager, press both shortcuts, paste the file | The message asks for an X11 session, and the file is pasted | [ ] |
| 2 | Remmina or a virtual machine: select text inside, Replace | `Result copied`, nothing is typed | [ ] |
| 3 | A Qt app (qBittorrent, KeePassXC): select part of a one-line field, Replace | Replaced | [ ] |

## Text on the screen matrix

About 5 minutes on each system. "Start it" is **Translate from screen…** in the tray menu. No row should send anything before you choose an action.

| # | OS | Do | Expected | Result |
|---|----|----|----------|--------|
| 1 | Any | Start it, drag over a paragraph of a web page, press a digit | The picker shows the paragraph without its line breaks, the menu isn't in the picture, and a line about the shortcut is there only this time; the translation is copied | [ ] |
| 2 | macOS, Windows, X11 | Settings › Hotkeys, turn on the shortcut, Save, press it. Again with a shortcut that another app has | Works without a restart. The second time Settings stays open on the card and says so | [ ] |
| 3 | Any | Start it, press Esc. Again with the shortcut, from an app in which Esc does something, such as a dialog; let go of the keys before Esc | The selection ends and nothing else happens: the dialog stays open and has the focus. Windows: if it closes, the overlay didn't get the focus from the shortcut | [ ] |
| 4 | Any | Drag over a photo; over an empty area | `No text found`, and Try again works | [ ] |
| 5 | Any | A dark chat with your own messages; a dialog with buttons; one button with some space around it; a board with small coloured labels | Everything you see is in the text | [ ] |
| 6 | Any | Two columns; a menu; a table; a settings page with a sidebar | One column after the other; one menu item or table row per line | [ ] |
| 7 | Any | A price list with numbers such as `2.5 %`, `6.1 g` and `1,299.00`, small and large | The numbers are right. Windows, Linux: if one is wrong, there is a note; write down those without. macOS: known limit, there is no note about a wrong number, because Vision reports only whole lines. Write down how often it happens | [ ] |
| 8 | Any | A second monitor with another scale | The area is the one you dragged over | [ ] |
| 9 | Any | Click the original window while the picker is open and press the picker's shortcut; click away again, copy something, press it again | First the screen text is still there; then the picker shows what you copied | [ ] |
| 10 | Any | Edit text, change a word, Esc, digit | The changed text is translated | [ ] |
| 11 | Any | Copy something while the picker is open, then choose an action | Your copy stays; the result is held | [ ] |
| 12 | Any | Drag, go straight on typing sentences with numbers and Enter in another app, and in the picker once it has the focus. Also End and Enter, and Ctrl+S and Enter (Mac: Cmd). Again with more than nine actions | Nothing is sent. The picker says `Typing was ignored. Choose with ↑ ↓ or the mouse.`, or takes what you type as a search; `↓` and Enter run the action | [ ] |
| 13 | macOS, Linux | After a few tries look in the temporary folder (`open $TMPDIR`, `$XDG_RUNTIME_DIR`) | No folder `clipt9n-screen-…` | [ ] |
| 14 | macOS | The first use without the permission | clipt9n's text, then the dialog of macOS; after allowing it, and reopening the app if asked, row 1 works | [ ] |
| 15 | macOS | Japanese or Chinese text; Turkish text | Read without setting anything; for Turkish there may be a note | [ ] |
| 16 | macOS | Row 12 without the Accessibility permission; and start it from an app in full screen | Nothing is sent; the picker opens above the app, in the same space | [ ] |
| 17 | Windows | German text with English and German installed; French text without French; no language with character recognition at all | Umlauts are right; a note that French isn't installed; the message, and its button opens the settings page | [ ] |
| 18 | Windows | Start it, drag, and go on in another window at once | The picker opens above it without taking the focus | [ ] |
| 19 | Linux | Remove `tesseract`; start it; install it | The message names the right package; Try again works without a restart | [ ] |
| 20 | Linux | Row 18 in GNOME, KDE Plasma and Xfce | The same. Some window managers may give the picker the focus; row 12 must hold there too | [ ] |
| 21 | Wayland | Start it in Sway and in KDE Plasma; open Settings › Hotkeys | Works, or names the missing tool; the card says that shortcuts don't work | [ ] |
| 22 | macOS, Windows | Rows 1, 4 and 12 with VoiceOver and Narrator | The text, the notes and why nothing was sent are read out | [ ] |

After a full run on Windows, remove `On Windows, reading from the screen has only been tested automatically so far.` from the README and the changelog.

## Accessibility matrix

| Surface | Check | Result |
|---|---|---|
| Prompt, more than nine actions | VoiceOver and NVDA announce the number of matches and the first one while typing | [ ] |
| Settings, Actions | VoiceOver and NVDA announce name, state and new position when an action is moved, deleted or restored | [ ] |
| Prompt | VoiceOver announces slots and focus order | **BLOCKED** — requires macOS 13+ interactive desktop, VoiceOver, and human verification |
| History | VoiceOver announces search/list/detail/buttons | **BLOCKED** — requires macOS 13+ interactive desktop, VoiceOver, and human verification |
| Setup wizard | VoiceOver announces provider cards as buttons | **BLOCKED** — requires macOS 13+ interactive desktop, VoiceOver, and human verification |
| Tray hide confirm | VoiceOver announces confirm/cancel and hotkey | **BLOCKED** — requires macOS 13+ interactive desktop, VoiceOver, and human verification |
| macOS Display Accommodations | contrast remains readable | **BLOCKED** — requires macOS 13+ interactive desktop, Display Accommodations, and human visual verification |
