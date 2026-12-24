# Changelog

## Unreleased

- **Translate from the screen.** Choose **Translate from screen…** in the menu
  bar and drag over text that can't be selected, for example in a picture, a
  video or a dialog. The text is read on your device and opens in the picker,
  where you can check and edit it before anything is sent. The picture never
  leaves your device and isn't kept. macOS asks for a permission; Linux needs
  Tesseract and a screenshot tool. A shortcut for it can be turned on in
  Settings › Hotkeys.
- It can miss text or misread a number without saying so, so compare before you
  send something important.
- On Windows, reading from the screen has only been tested automatically so
  far. Please report problems.
- **Long texts and a warning for obvious damage.** Texts of more than about
  5,000 characters are sent in parts. The progress window shows how far it is,
  and the question before a large text how many requests it takes. If a part
  fails or you cancel, the finished parts are kept and Retry sends only the
  rest.
- Before a result is copied, clipt9n compares it with your text. If a number
  above 12, a link, an @name, a placeholder or a paragraph seems to be missing
  or changed, it asks the model once more. If that doesn't help, the result
  opens in Review with a warning, or waits as held work, and never replaces a
  selection. A wrong word, a changed name, a number up to 12 and most changed
  times aren't noticed.
- `clipt9n` on the command line writes such a result and prints a warning to
  stderr.
- With an edited prompt template and for your own instructions, texts are sent
  in one piece as before and hardly compared.
- The timeout now counts the time without any answer from the provider, so a
  long answer that keeps coming is no longer cut off.
- Quit asks while a translation runs.
- **Your own actions.** Settings › Actions replaces the five language slots
  with a list you can add to, reorder and shorten: more languages and styles,
  and instructions you use often. The first nine run with one digit; with more
  than nine the picker gets a search field. An action can open its result in
  Review or replace the selection, can have its own shortcut for the selected
  text, and can use another model or another provider with its own key. The
  picker marks every action that sends somewhere else.
- Until you change something, all eight actions work and send exactly what
  they did before. The list is in the new file `actions.toml`; 0.2.0 ignores
  that file, so going back to it is safe.
- New: `clipt9n --action <name>` runs one of your actions from the command
  line.
- **More in Review.** The review window marks what Fix grammar and Rewrite
  changed (`C`), lets you edit the result before you copy it (`E`), and can
  make it shorter (`S`) or more formal (`F`). `B` switches between the last two
  versions; the arrow button goes back to all others, until you copy or discard
  the result. Shorter and More formal are requests of their own: they send the
  text on screen, and the window shows where as long as you can press them.
- **Translation memory.** clipt9n can remember the translations you copy from
  the review window. The same text is then answered at once, as you corrected
  it, and the picker marks it with `Saved`. A word that you change in the same
  way in three texts is suggested for the glossary. This is off until you turn
  it on, and nothing is sent for it.
- **Corrections as examples.** A second switch in **Translation memory…**, off
  at first, sends sentences you corrected along with similar texts, so that the
  service uses your wording again: at most 2 per request, and only to the
  service that translated them, with the same API key. The picker says so first
  (`+2 examples`). Rarely, the service may repeat an example instead of
  translating your text, so check the result. The README has what was measured,
  with DeepSeek only.
- Each text has its own tick, **Remember this translation**, before you copy it.
  Texts that seem to hold a password, a key or personal numbers are left out,
  but not all of them are recognized. **Translation memory…** in the menu bar
  lists everything and deletes one entry or all.
- The texts are encrypted, and the key is only in your system's keychain.
  Without a keychain the memory can't be turned on. The keychain part has only
  been tested automatically so far, with a stand-in for the real one. Please
  report problems.
- A warning about a missing number, link or glossary term leaves the review
  window when you have put it back into its line. Warnings that clipt9n can't
  check again stay until you copy or discard the result.
- The text in the review window can be scrolled with the arrow keys, `Page Up`,
  `Page Down`, `Home` and `End`.
- The review window is as high as its content needs, so a notice no longer
  takes its room from the result.
- Settings now keeps your `config.toml` as `config.toml.bak` before a save
  that would drop comments. Until now they were lost without a copy.
- **Replace a selection on Windows and Linux.** The result now takes the place
  of the selected text there as well; until now it was only copied. On Linux
  this needs an X11 session, and `xdotool` is no longer needed.
- **Select and replace without the clipboard.** In macOS text fields that allow
  it, and in Notepad and similar Windows fields, clipt9n now reads and replaces
  the selected text directly. This is new: if an app misbehaves, start once
  with `clipt9n --selection=copy` to always copy and paste instead.
- **Safer replacing.** A selection is replaced only if the same text is still
  selected in the same window. Until now, only the text field was checked.
  In terminals, remote desktops and virtual machines, and if the selection
  contains pictures or tables, the result is copied instead; on Windows and
  Linux also in editors with a built-in terminal. A notification says why.
  In terminals on Linux, the picker opens instead.
- Selected text can be read while the clipboard holds formatted text or web
  content, which is then put back, on Linux also a picture. Password fields are
  not read.
- The tray menu has **Copy last replaced text**. If an app doesn't confirm a
  change, the old text is kept as held work.
- Replacing a long selection (`[ui] confirm_size_threshold`, 2,000 characters)
  asks before anything is sent. Its result is copied.
- White space around the selected text is kept when it is replaced.
- **Formatting is kept.** In web pages and in apps built like them, a replaced
  text keeps bold and italic words, links, lists and headings. If the
  formatting is too complex or the model loses it, the result is pasted as
  plain text as before, and a notification says so. The address behind a link
  is not sent. Tested with common web editors, but not yet with Gmail, Slack or
  Google Docs themselves. Please report problems.
- Fixed: copy, cut and paste in clipt9n's own text fields didn't reach the
  system clipboard, so an API key, an instruction or a template couldn't be
  pasted, and no part of a result copied. An API key can be pasted but not
  copied or cut, also while it is shown.
- Fixed (Linux): on some Wayland desktops, such as Sway, the picker found
  nothing to translate, although text had been copied.
- Fixed (Windows, Linux): in terminals, the selection shortcuts pressed `Ctrl+C`,
  which could stop the running command. On Linux, the picker now shows the text
  highlighted last there.
- Fixed (Windows): the selection shortcuts failed with "another app changed the
  clipboard" as long as nothing had been copied since you signed in.
- Fixed (Linux): the selection shortcuts worked only if you let go of the keys
  almost at once.
- Fixed: a reply cut off at the model's output limit was treated as complete,
  so a partial translation could be copied, or pasted over a selection, with
  no warning. Cut-off and declined replies are now kept as a failed request
  you can retry. The limit for Anthropic models is also higher (16,000 tokens
  instead of 4,096, which includes the model's thinking).
- Fixed: Setup's test request could fail on Claude models that think before
  they answer, because its limit left no room for the reply.
- Fixed (macOS, Linux): if clipt9n was started from a terminal and that was
  closed, writing the log could end a translation, and its result was lost. The
  same happened on the command line with output cut off by a pipe.
- Fixed: `{{ source_language }}` in prompt templates was always `unknown`. It
  now holds the detected language, for example `German`.
- Fixed (Linux): with an empty clipboard, or a picture or files on it, every
  result from a selection was held with "the clipboard changed", although
  nothing had been copied.
- Fixed (Linux): the tray icon never appeared. It now does on every desktop
  that shows StatusNotifierItem icons, such as KDE Plasma, Xfce and Cinnamon;
  GNOME needs the AppIndicator extension. The app no longer needs GTK.
- Windows and Linux: shortcuts are written with Ctrl and Alt everywhere, no
  longer with the names of the Mac keys. Config files stay as they are.
- Fixed (Linux): on a small screen the picker and the other windows could be
  partly outside it.
- Fixed (Linux): with some window managers, such as Openbox, a window
  disappeared when you wanted to move it by its header.
- Fixed: a menu in Settings stayed open when an item was chosen with the
  keyboard, and Esc in an open menu closed the whole window.
- Fixed (Linux, Windows): the "T" of the tray icon was black and disappeared
  on a dark taskbar.
- Fixed (macOS, Linux): other users of the same computer could read when, with
  which action and in which languages you translated, from the history
  database. Only you can read the file now. The texts were always encrypted.
- Fixed: when History was full, entries made within the same second could be
  removed newest first.

## 0.2.0 - 2026-12-04

- **Redesigned UI.** A new visual system (Inter / JetBrains Mono, light and
  dark themes that follow the system, consistent components and focus rings)
  across every window. The picker shows all eight actions at once, says where
  the text will be sent, and offers **Review before copying** (or hold Shift).
  Settings, History, Glossary, Templates and Setup are normal resizable
  windows with native title bars on macOS and Windows.
- **Nothing is lost silently.** Switching apps no longer drops a running job
  or a result under review; results that can't be copied (clipboard changed,
  write failed) and failed requests are kept as *held work* you can copy,
  retry or discard. A rejected API key opens Settings for the connection that
  failed instead of a busy wizard.
- **Safer edits.** Settings, Setup, Glossary and Templates refuse to overwrite
  a file that changed on disk since it was loaded and offer reload / overwrite
  / copy-my-version; unsaved changes ask before closing. Saving that would send
  your key or text to a different provider address asks for confirmation.
- **Keyboard.** A held key can no longer trigger a chain of actions across
  windows; History gets search-first navigation and undoable delete; slot
  labels are honoured when two slots share a language code.
- **Setup** asks where the key is stored before the key, keeps your model and
  base URL on re-run, and verifies with one short test request.
- Selected-text capture refuses to run when the clipboard holds rich content
  it could not restore, and never restores over a copy made meanwhile.
- **Inline replacement** follows the same rule: if you copy something else
  while it runs, the result is held (not copied, not pasted) with a
  notification. A running inline job shows its progress with **Cancel** when
  you press a picker shortcut or choose **Show** in the tray menu, and the
  tray's **Cancel translation** stops it.
- On Linux, editor windows no longer stay on top of other apps, and a title
  strip along their top edge moves them.
- **Migration:** `[provider]` values written explicitly in config.toml
  are no longer rewritten on load. Previously a `base_url`, `model` or
  `api_key.account` equal to *another* provider's default was silently
  replaced with this provider's default — which also redirected a
  deliberate choice (the OpenAI-compatible adapter pointed at
  DeepSeek's endpoint came back as api.openai.com, with the DeepSeek
  key). Provider defaults now fill in only fields the file leaves out.
  If you changed `type` by hand and left the old provider's values in
  place, update them (a mismatched local URL now fails to load with a
  clear error instead of switching hosts).
- **Migration:** an explicit `model` is also kept when it is a default
  an earlier release shipped (for example `gpt-4o-mini` or
  `claude-haiku-4-5-20251001`). Earlier builds silently replaced such a
  model with the provider's current default on every load, so a model
  you had verified in Setup could come back as a different one after a
  restart. If you were relying on that upgrade, pick the new default in
  **Settings → Model**.
- Fixed: a language slot 3 set to `Türkçe` / `tr` no longer changes to
  `Deutsch (formell)` / `de` after a restart. The one-time migration of
  the original three-slot defaults now runs only when the whole
  `[languages]` table is exactly those old defaults (English, Deutsch,
  Türkçe with no `slot_4`/`slot_5`); a slot you chose is never rewritten.
- Key-file storage is per provider: a blank key-file path now resolves to
  `<config dir>/api-key-<provider>` (also used by the Keychain write
  fallback), and switching provider in Settings never reuses or
  overwrites the previous provider's key file. Existing configs keep
  the path they name.

## 0.1.1 - 2026-12-04

- macOS release builds are notarized by Apple and stapled, so the
  downloaded app opens without a Gatekeeper prompt.

## 0.1.0 - 2026-12-04

- macOS builds are Developer ID signed (hardened runtime, secure
  timestamp) both locally, when a Developer ID Application identity is
  in the keychain, and in tagged GitHub releases. A stable signature
  keeps the Accessibility grant across rebuilds. Builds are not yet
  notarized.
- Dependencies upgraded, including eframe/egui 0.38, reqwest 0.13,
  rusqlite 0.43, keyring 4, global-hotkey 0.11, and tray-icon 0.28.
- Prompt-template editor: **Edit prompt templates…** in the menu bar
  opens the four action templates for editing, with a per-action
  variable list and a preview rendered from sample values. Save
  validates every template through the same loader startup uses, writes
  atomically, and swaps the live templates in place — no restart.
  **Reset to default** restores the built-in text, and saving then
  removes the override file rather than writing a copy of it. Templates
  are no longer fixed for the lifetime of the process; **Reload prompt
  templates** picks up edits made outside the app, keeping the previous
  templates if the new ones fail to parse. Also reachable with
  `--templates`.
- Glossary editor: **Edit glossary…** in the menu bar opens a table of
  glossary entries with add, edit, delete, and search. Save validates
  before writing, writes atomically, and reloads the live glossary. A
  malformed `glossary.toml` still opens so it can be repaired in-app.
  The editor rewrites the file from its entries, so it warns up front
  when the existing file has comments it cannot preserve; the previous
  menu item is now **Open glossary file** for editing the TOML directly.
  Also reachable with `--glossary`, for when the menu bar icon is hidden.
- Settings window: edit provider, API key, languages, hotkeys, and behavior
  from the GUI. Reachable from the menu bar or with `--settings`. Saving
  validates, persists, and rebuilds the provider in place.
- Fix: `--config <path>` with a filename other than `config.toml` is now
  honored on write. The setup wizard and "Open config" previously derived
  `config.toml` from the state-file directory, so saves went to a file the
  app never reads back.
- Fix: an unregisterable prompt-hotkey key (anything but `A`–`Z`) now warns
  and disables the hotkey instead of aborting startup, which left no window
  and no tray icon to correct it from.

## 0.0.1 - 2026-04-29

- M1: CLI walking skeleton and provider abstraction.
- M2: prompt window, global hotkey, state file.
- M3: all actions, custom prompt, translating overlay, size confirm.
- M4: glossary, template overrides, SIGHUP reload.
- M5: encrypted history and viewer.
- M6: setup wizard, keychain, kittest infrastructure.
- M7: tray icon, glossary launch, live provider rebuild, accessibility polish.
- M8: comprehensive tests, fuzz/bench harnesses, packaging, CI release workflow, manual QA docs.
