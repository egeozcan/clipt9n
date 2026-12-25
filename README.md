# clipt9n

clipt9n is a small clipboard translation app for people who translate and rewrite text throughout the day.

Copy some text, press `Cmd+Option+T`, choose what you want, and clipt9n replaces your clipboard with the translated or rewritten result. It lives in the menu bar, keeps a local history, supports glossaries, and works with several AI providers.

You can also work from a selection in another app:

- `Cmd+Option+Y` (`Ctrl+Alt+Y` on Windows and Linux) opens the picker with the selected text as the source. The result goes to your clipboard; pasting it is up to you.
- `Cmd+Option+U` (`Super+Alt+U` on Windows and Linux) sends the selection straight to the standard action you last used in the picker and replaces it in place. Where clipt9n can't replace it safely, it copies the result and a notification says why. See [Selected Text](#selected-text).

For text that can't be selected, choose **Translate from screen…** in the menu bar and drag over it. See [Text on the Screen](#text-on-the-screen).

<p>
  <img src="docs/images/prompt.png" width="520" alt="clipt9n picker, dark theme">
  <img src="docs/images/prompt-light.png" width="520" alt="clipt9n picker, light theme">
</p>

## What You Can Do With It

- Translate whatever is on your clipboard into your favorite languages.
- Translate text in a picture, a video or a dialog by dragging over it.
- Fix grammar without changing the meaning.
- Rewrite text for clarity.
- Run a custom instruction, such as "make this more formal" or "summarize in one sentence".
- Add your own actions: another language or style, or an instruction you use often, each with its own shortcut and provider if you like.
- Keep terminology consistent with a local glossary.
- Reopen previous results from encrypted local history.
- Let it remember your corrections, encrypted on your computer, so that the same text comes back as you corrected it.
- Use the menu bar when you do not want to use the keyboard shortcut.

## How It Works

1. Copy text from any app.
2. Press `Cmd+Option+T` (`Ctrl+Alt+T` on Windows and Linux).
3. Pick one of the numbered actions: press its number, or move with the arrow keys and press Enter.
4. The result is copied back to your clipboard.
5. Paste it wherever you need it.

clipt9n comes with eight actions, and you can [change the list](#your-own-actions). By default, `1`–`5` translate (English, Deutsch, Deutsch formal, Türkçe, Türkçe formal), `6` fixes grammar, `7` rewrites for clarity, and `8` opens an editor for a custom instruction. The picker also shows where your text will be sent (for example `Sends to api.anthropic.com`) before you choose.

Tick **Review before copying**, or hold `Shift` while you pick, to see the result before it reaches your clipboard. The review window offers **Copy**, **Later** and **Discard**.

![clipt9n review window with marked corrections](docs/images/review.png)

In the review window you can also:

- See what was changed (`C`): after **Fix grammar** and **Rewrite**, removed words are struck through and new ones underlined. After **Shorter** and **More formal** you see what they changed in the text before. A custom result can be compared too if at least half of its words stayed. Copy always takes the result without the marks.
- Edit the result (`E`). `Esc` closes the editor and keeps your edits, `Cmd+Enter` (`Ctrl+Enter` on Windows and Linux) copies from it. History stores the text you copied.
- Make it **Shorter** (`S`) or **More formal** (`F`). This is another request: it sends the text you see, never the source, to the address after `Sends to` in the window. Long texts ask first. Texts over about 6,000 characters can't be changed this way; the limit is 3,000 in Cyrillic, Greek, Arabic and similar alphabets, and 1,500 in Chinese, Japanese and Korean.
- Go back (`B`) to the text you saw before; `B` again returns to the one you left. The arrow button goes back further. Every version stays until you copy or discard the result.

clipt9n can remember the translations you copy here. This is off until you turn it on, see [Translation Memory](#translation-memory).

`Enter` copies unless you are in the editor or on another button. The arrow keys, `Page Up` and `Page Down` scroll the text. If you are still typing when the window or another text in it appears, the letters press nothing until you pause. `Enter` copies nothing right behind a key that you typed, nor a text with a warning until you pause.

Nothing you asked for is lost silently. If you switch apps while a translation runs, it keeps going in the background. If you copy something else in the meantime, if writing to the clipboard fails, or if a request fails (for example, a rejected API key or a network error), the result or the failed request is kept as **held work**. The picker then shows a `Held` button that lets you copy, retry, open Settings or discard each item. Held work lives in memory only and is gone when you quit; clipt9n asks before quitting while anything is held or a translation runs.

While clipt9n is working, it shows an in-progress view with a cancel button. Cancelling stops the request, including any pending retries. What is finished of a [long text](#long-texts-and-the-check) is kept.

<img src="docs/images/translating.png" width="520" alt="clipt9n translating view">

When the request finishes, clipt9n shows a metadata-only completion notification and copies the result to your clipboard.

## Your Own Actions

**Settings › Actions** holds the list the picker shows, in its order. The first nine actions run with one digit.

- **Add action** makes a translation into any language ("German, informal" works too), an instruction of your own, or one of five ready-made ones such as **Shorten** or **Reply politely**.
- Move an action with its buttons or `Alt+↑/↓`, duplicate it or delete it. **Undo** brings deleted ones back until you save, and **Restore standard actions** adds the missing ones of the eight.
- With more than nine actions the picker gets a search field: type a few letters and press Enter. A digit runs the match with that number. If you type before the window is ready, letters can get lost; Enter then only selects a row, the footer says **Enter again to run**, and the next Enter runs it.

**Result.** Each action copies its result, opens it in Review, or replaces the selection. Replacing needs a shortcut, because only then is the selection still where it was; from the picker such an action copies.

**Shortcut.** An action's own shortcut runs it on the selected text without the picker, right after you save. If the text is long, clipt9n asks first. If nothing is selected, nothing is sent: the clipboard is not used instead. Some editors copy the line of the cursor in that case. If a text may be such a line, the picker opens with it, labeled **Maybe nothing is selected**, and you decide; clipt9n [can't always tell](#selected-text), above all on Windows and with `--selection=copy`. Selections are read and replaced as described under [Selected Text](#selected-text). If another app already has the keys, Settings says so and the action still works in the picker.

**Another provider or model.** An action can use another model, or another provider with a connection and a key of its own. The picker marks such actions with the address they send to. An action that can't reach its provider never falls back to your main one: it says what is missing. The `Cmd+Option+U` shortcut always uses your main provider and model.

### The file

Your list is in `actions.toml`, next to `config.toml`. clipt9n creates it when you change the list for the first time. You can also edit it by hand; it is read again the next time you open the picker or use a shortcut.

```toml
# The whole list, in order. A standard action that isn't here isn't in the picker.
[[action]]
id = "slot_2"             # language and code are in config.toml, [languages.slot_2]

[[action]]
id = "fix_grammar"        # also: rewrite, custom
provider = "openai"
model = "gpt-6-luna"

[[action]]
id = "kundenmail-de"
name = "Kundenmail DE"
does = "translate"        # translate, fix_grammar, rewrite, instruction or ask
language = "German, friendly, formal address"
code = "de"               # for the glossary and history
output = "replace"        # copy, review or replace (not with ask)
hotkey = { modifier = "cmd", option = true, shift = true, key = "K" }

[[action]]
id = "bullet-points"
name = "Bullet points"
does = "instruction"
instruction = "Summarize the text in at most five bullet points, in its language."
glossary = true           # add matching glossary terms

[[connection]]            # for actions with provider = "openai"
type = "openai"
[connection.api_key]
source = "keychain"       # keychain, file, or env with env_var

[screen]                  # the shortcut for "Translate from screen…"; without it there is none
hotkey = { modifier = "cmd", option = true, shift = true, key = "T" }
```

Keys are never in this file. An action with a mistake is switched off and keeps its place, so the digits of the others stay the same. If the whole file can't be read, clipt9n uses the last version that worked and says so in the picker.

Saving in Settings rewrites the file. If that would drop comments, the old one is kept as `actions.toml.bak`; the same goes for `config.toml`.

**Going back to 0.2.0** is safe: it ignores `actions.toml` and shows its eight actions with the languages in `config.toml`. Your list is there again after the next update.

## Long Texts and the Check

**Long texts**, from about 5,000 characters on (1,250 in Chinese, Japanese and Korean), go to the provider in parts, one after another. The progress window says which part is being worked on, and if clipt9n asks before it sends a large text, it says how many requests that takes. If a part fails or you cancel, the finished parts are kept as held work: **Retry** sends only the rest.

**The check.** Before clipt9n copies a result, it compares it with your text. It notices most changed numbers above 12, links, @names and placeholders, and most lost paragraphs (not in Rewrite, which may join them); then it asks once more, and if that doesn't help, it warns you instead of copying. It doesn't notice a wrong word, a changed name, a number up to 12, most changed times or a lost short sentence, so a text without a warning can still be wrong.

With a warning, the review window opens and lists what to look at. If you had switched to another app, the result waits as held work, and a notification tells you. Such a result never replaces a selection. You can put it right in that window: press `E`. When you put a missing number, link or term back into its line, or delete leftover model text, that warning goes. If your text has the number or the link several times, it has to be back each time. Others, such as a missing paragraph, stay until you copy or discard the result, because clipt9n can't tell whether you solved them. A text you make shorter or more formal there keeps the warnings that still apply, and gets none for what it leaves out. If the only warning is about a glossary term and you copy the result anyway, clipt9n doesn't warn about that term again until the glossary changes or you quit.

Two kinds of requests are sent in one piece and hardly compared, because the result may look very different on purpose:

- **Custom…** and your own instructions: clipt9n only notices leftovers of the model's own format.
- An edited [prompt template](#prompt-templates): it also notices lost links, @names and placeholders, but not changed numbers, lost paragraphs or unused glossary terms.

## Selected Text

The two selection shortcuts and those of your own actions work on macOS, on Windows, and on Linux in an X11 session.

Where an app makes its text available, for example TextEdit or Notepad, clipt9n reads and replaces the selection without touching your clipboard. In browsers, Slack and most other apps, and in every app on Linux, it copies the selection and puts your clipboard back, including formatted text and web content. To replace the selection there it pastes the result, which then stays on your clipboard.

Text is replaced only if the same text is still selected in the same window when the result arrives; clipt9n looks again right before it writes. Otherwise it copies the result. If you copied something else in the meantime, your copy stays and the result becomes held work.

Undo in the app normally brings the old text back. **Copy last replaced text** in the menu bar has it too, until the next replacement or until you quit. If an app doesn't confirm a change, the old text is kept as held work.

The most common cases in which clipt9n copies the result instead of replacing the selection:

- in terminals (on Linux the picker opens instead, see [Install On Linux](#install-on-linux)), remote desktops and virtual machines
- on Windows and Linux, in editors with a built-in terminal, such as VS Code and the JetBrains editors
- if the selection contains pictures or tables
- if the selection is longer than 2,000 characters (`[ui] confirm_size_threshold`). clipt9n then asks before it sends anything.

Good to know:

- In web pages and in apps built like them, a replaced text keeps bold and italic words, links, lists and headings. This has been tested with common web editors (TinyMCE, CKEditor, Quill, Tiptap, Lexical), but not yet with Gmail, Slack or Google Docs themselves. The text is sent with small numbered marks around such words, and never with the address behind a link.
- If you select one line or a part of it, only what differs within the selection is written. A part of a heading stays in its heading and a part of a link in its link, but if you select all the words of a link, the link is gone afterwards.
- If the formatting is too complex, the result is pasted as plain text. A notification says so if links or lists are lost with it, or if only some of the words were emphasized or in a heading, but not for colors, fonts and code. The same happens, always with a notification, if the model loses the marks or puts another address into the words of a link. Undo brings the old text back with its formatting.
- If pieces of the marks are left in the result, it isn't pasted. The review window or held work has it, with a warning.
- A result in the review window or in held work is copied with its formatting as long as you don't change it. After an edit, **Shorter** or **More formal** it is copied as plain text, and the window says `Copies without formatting`. Going back to the first text brings the formatting back.
- In Word, Pages, Notes, TextEdit and similar apps, mixed formatting is usually lost: the whole result looks like the start of the selection.
- Password fields are not read.
- If the clipboard holds something clipt9n can't put back, such as files or an entry from a password manager, clipt9n leaves it alone and tells you. In apps where the selection has to be copied, copy the text yourself then and press `Cmd+Option+T`.
- Some editors (Obsidian, Overleaf, VS Code) copy the whole line when nothing is selected. On Windows, with `--selection=copy`, and in macOS apps that don't say what is selected, clipt9n can't tell, so the shortcut sends that line. In web editors a replacement is then inserted at the caret; one undo removes it. On Linux, `Super+Alt+U` sends such a line too, but only copies the result.
- On Windows, apps that run as administrator can't be read.
- clipt9n doesn't recognize a terminal inside a web page, a remote desktop or a virtual machine. A copy there can interrupt the running command, so don't use the selection shortcuts in one, and don't switch to one while a replacement is running.

## Text on the Screen

Some text can't be selected: in pictures, videos, dialogs and remote desktops, for example. Choose **Translate from screen…** in the menu bar and drag over it. The text in that area is read on your device and the picker opens with it. Nothing is sent before you choose an action.

- **Check the text first.** The picker shows what was read, and says so if words were hard to read or some text may be missing. **Edit text** opens all of it, so you can correct it. If you click elsewhere to compare, the picker stays open; Esc closes it.
- **Shortcut.** Turn one on in **Settings › Hotkeys**. It is off at first and works right after you save.
- **If you were typing.** The picker opens by itself, maybe while you type somewhere else. What you type then runs nothing: choose with `↑`/`↓` and Enter, or with the mouse. A digit works if it is the first key you press. `Shift+Enter` shows the result before it is copied.

**What happens to the picture.** It never leaves your device, isn't put on the clipboard and isn't kept. Where a system tool has to write it to a file, the file is in a folder only you can read and is deleted before the text is recognized. Drag only over what you want to read: password dots become a few junk characters. Results you copy go to History when it is on, together with the text that was read.

**What it can't do**

- It can miss text without saying so, for example highlighted words inside a paragraph, struck-through prices, very small speech bubbles and single digits in a table, above all the same digit in every row.
- Boxes side by side are read row by row, so select one of them.
- Numbers can be misread. On Windows and Linux clipt9n compares them with the picture and notices many mistakes, on macOS none.
- On Windows it notices fewer misread words, because Windows doesn't tell how sure it is.
- Japanese and Chinese are only read in lines from left to right.

Compare before you send something important.

**What you need**

| System | For the area | For the text |
|---|---|---|
| macOS | nothing, but macOS asks for a [permission](#macos-permissions) | nothing. Which languages it can read depends on the macOS version |
| Windows | nothing | a language with optical character recognition, in the Windows language settings. The one you use Windows in normally has it |
| Linux | see [Install On Linux](#install-on-linux) | Tesseract with your languages |

On Windows, reading from the screen has only been tested automatically so far. Please report problems.

## First Launch

On first launch, clipt9n opens a setup wizard. Choose a provider, choose where the key should be stored (Keychain or an environment variable), paste your API key, and optionally send one short test request to confirm the provider answers. Model and base URL live under **Advanced**; sending your key to a non-default address asks for explicit confirmation.

<img src="docs/images/setup-wizard.png" width="600" alt="clipt9n setup wizard">

Supported providers:

- Anthropic Claude
- OpenAI
- Google Gemini
- Ollama for local models

On macOS, clipt9n can store API keys in Keychain. If Keychain is not available, it can use an environment variable or the local fallback described in the app.

## Menu Bar

clipt9n runs quietly in the menu bar. From the menu, you can:

- Translate the clipboard.
- Translate text from a part of the screen.
- Copy the text that was last replaced in another app.
- Open history.
- See what the [translation memory](#translation-memory) holds, and turn it on or off.
- Edit the glossary in a built-in editor.
- Open the glossary file in your own editor.
- Reload the glossary after editing the file outside clipt9n.
- Edit the prompt templates in a built-in editor.
- Reload the prompt templates after editing the files outside clipt9n.
- Open settings.
- Re-run the setup wizard.
- Hide the menu bar icon.
- Quit the app.

If you hide the icon and later want it back, launch clipt9n with:

```bash
clipt9n --show-tray
```

Without the icon there is no **Copy last replaced text**. The old text of a replacement is then only in the app's own undo and, if it is on, in History.

## History

clipt9n keeps a local history so you can reopen, search, copy, delete, or clear past results.

Keyboard: type to search, `↑`/`↓` to move, `Enter` copies the result, `Shift+Enter` copies the source, `Cmd+F` jumps to search and `Esc` clears the search, then closes. Deleting an entry (the **Delete** button, or `Delete` while a row has focus) can be undone for a few seconds from the toast that appears.

<img src="docs/images/history.png" width="720" alt="clipt9n history window">

History is designed to stay private:

- Source text and result text are encrypted locally.
- Action type, languages, length and time are stored in plain text, in a file only you can read. The provider is not stored.
- The history database stays on your machine.
- If text storage is disabled, clipt9n stores metadata only.

## Translation Memory

clipt9n can remember the translations you copy from the review window. This is off at first. Turn it on in **Translation memory…** in the menu bar (also under **Settings › Behavior**), or when the review window asks after your first correction.

- **The same text again** is answered at once, the way you copied it. The picker marks the action with `Saved`. If you had changed more than the wording, for example a name or a number, the review window opens first. In that window you can also **Translate again** or let clipt9n **Forget** the text. To have a new text translated without the memory, untick **Use earlier translations** in the picker.
- **Terms for your glossary.** If you change a word in the same way in three different texts, clipt9n suggests it for the [glossary](#glossary), in the review window and in **Translation memory…**. Nothing gets into the glossary before you save it.

**Nothing is sent for this.** Remembering, finding and suggesting happen on your computer. Only **Translate again** sends the text, like any translation, and shows the address first. Your corrections are sent only if you turn on [examples](#corrections-as-examples), which are off at first.

<img src="docs/images/memory.png" width="720" alt="clipt9n translation memory window">

**What is remembered**

- Only translations that you copy from the review window while **Remember this translation** is ticked. Untick it for a single text.
- The whole text, up to about 1,000 characters (500 in Cyrillic, Greek, Arabic and similar alphabets, 250 in Chinese, Japanese and Korean), and single sentences in which you corrected the wording, also from longer texts.
- A saved text is used only if everything is the same: the text letter for letter, the language and the prompt template. It isn't used if it goes against a term in your glossary.

**What is not**

- Results you haven't seen in the review window: those copied straight from the picker, by a shortcut or on the command line.
- Results with a warning that you haven't solved, and texts you made **Shorter** or **More formal**.
- Texts that seem to hold a password, a key, an email address or a phone, card or account number. The window says so. This goes by simple rules, so it misses some, and it can't recognize things like a diagnosis or a salary. Untick such a text yourself.
- The formatting of a text.

**Where it is.** In the file `memory.db`, next to `config.toml`. The texts, languages, dates and providers in it are encrypted. Without the key, only the number and the rough size of the entries can be seen, and whether the memory is on. The key is in your system's keychain: Keychain on macOS, Credential Manager on Windows, and a Secret Service such as GNOME Keyring or KWallet on Linux. Without a keychain the memory can't be turned on, and there is no unencrypted version of it. If the keychain is locked later, the memory pauses and everything else works as usual.

**See, delete, turn off.** **Translation memory…** lists everything that is stored, with a search. **Delete** removes one entry and can be undone for a few seconds. **Delete all…** removes all of them and the key, so older copies of the file can't be read any more unless you also have a copy of the keychain. Entries you don't use for 12 months are deleted, and so are the ones used least recently when there are more than 2,000. Turning the memory off stops storing and using at once; what is stored stays until you delete it. History is separate: clearing one doesn't clear the other.

### Corrections as examples

The second switch in **Translation memory…**, **Also send similar corrections as examples**, is off at first. When it is on and a text resembles a sentence you corrected, that sentence and your correction go along with the text, so that the service can use your wording again.

- **You see it before anything is sent.** The picker marks the action with `+1 example` or `+2 examples`, and **Show** opens them. If you don't want them for a text, untick **Use earlier translations**. On a screen too low for that line, or while the marked action is scrolled out of sight, none are sent. The question before a long text and the **Retry** of a failed request say it too, and the review window then says `Sent with 2 earlier corrections`.
- **They go only to the service that translated them,** and only with the same API key. After you change one of the two, your earlier corrections stay on your computer.
- **At most 2 go with one request** and 6 with one text, retries included. Only a request that failed takes its own along again. They make the request longer, by up to about 170 tokens.
- **Only from the picker.** Replacing a selection, the shortcuts of your actions, the changes in the review window and the command line send none, because they couldn't tell you first.
- **Only in English, German, French, Turkish, Chinese and Japanese,** the language of the text. In these, clipt9n leaves out corrections that say the opposite or are about somebody else, as far as it recognizes that.

Rarely, the service may repeat an example instead of translating your text. If clipt9n notices, it asks once more without examples, which is a second request. It doesn't notice every time, so check the result.

Measured with DeepSeek V4.1 Flash in December 2026, with made-up sentences in four runs: the corrected wording came back in 21 to 28 of 60 similar sentences, without examples in 2 or 3. In 150 sentences with other names, numbers or days, nothing from an example was left in the translation. In 220 sentences of all kinds, an example made at most 2 worse. Other services weren't measured.

If you turn the memory off, this is off too, and stays off until you turn it on again.

## Glossary

Use the glossary when certain terms must always be translated the same way. This is useful for product names, domain-specific vocabulary, acronyms, customer names, or words that should stay unchanged.

### Editing in the app

Choose **Edit glossary…** from the menu bar, or launch `clipt9n --glossary`. You get a table of your entries with fields for the term, its mandated translation, the language pairs it applies to, and an optional note. Add and delete rows freely — nothing is written until you press Save, and Cancel throws the whole session away.

Save checks your entries first. If something is wrong — an empty term, a language scope like `german->english` instead of `de->en` — the editor tells you and leaves the file alone. Once the file is written, clipt9n reloads it immediately; there is no need to reload by hand.

This editor rewrites `glossary.toml` from the entries in the table, which means **comments in the file are lost when you save**. If your file has comments, the editor says so when it opens, and you can use **Open glossary file** instead to edit the TOML directly.

If the file is currently unparseable, the editor still opens: it shows the parse error and starts with an empty table so you can rebuild the file without leaving the app.

### Editing the file directly

Create or edit `glossary.toml` in the clipt9n config folder:

```toml
[[entry]]
source = "Smart Table"
target = "Smart Table"
languages = ["*"]

[[entry]]
source = "Vorgang"
target = "case"
languages = ["de->en"]

[[entry]]
source = "GIP"
target = "GIP"
languages = ["*"]
note = "Always preserve as-is"
```

The app notices matching glossary terms before sending a request and includes them in the instruction to the provider. Use **Reload glossary** from the menu bar after editing the file outside clipt9n.

## Prompt Templates

Every action sends the provider a system prompt built from a template.
The four that ship with clipt9n — translate, fix grammar, rewrite, and
custom — are good defaults, but you can replace any of them if you want
different rules, a different tone, or extra instructions for your own
work.

A template is the text around every action of its kind; an
[action](#your-own-actions) says which language or which instruction. Your
own instructions use the custom template.

### Editing in the app

Choose **Edit prompt templates…** from the menu bar, or launch
`clipt9n --templates`. Pick an action from the list on the left and edit
its text. Each action shows the variables it can use; **Preview** renders
the template with sample values so you can see what the provider will
actually receive.

Nothing is written until you press Save, and Cancel throws the whole
session away. Save checks all four templates first: an unclosed tag or a
variable that does not exist is reported with its line number, and no
file is touched. Once the templates are written, clipt9n loads them
immediately — no restart.

**Reset to default** puts the built-in text back. Saving after that
deletes your override file, so the action goes back to the template the
app ships with.

### Editing the files directly

Overrides live in a `templates` folder next to `config.toml`, one file
per action:

```text
templates/translate.j2
templates/fix_grammar.j2
templates/rewrite.j2
templates/custom.j2
```

They use [minijinja](https://docs.rs/minijinja) syntax. Available
variables:

| Variable | Available in | Meaning |
| --- | --- | --- |
| `{{ glossary_block }}` | all | Matching glossary terms, or empty |
| `{{ source_language }}` | all | Detected source language in English (`German`), or `unknown` for short or mixed text |
| `{{ target_language }}` | translate | The language you picked |
| `{{ user_instruction }}` | custom | What you typed after choosing **Custom…**, or the instruction of your own action |

A file that is missing means "use the built-in", so you only need the
templates you actually changed. With a changed one, clipt9n sends long
texts in one piece and [compares less](#long-texts-and-the-check).

Use **Reload prompt templates** from the menu bar after editing these
files outside clipt9n. A template that fails to parse on reload is
reported in the log and the previous templates keep running — but note
that the same broken file stops the app from starting next time, so fix
it before you quit.

## macOS Permissions

The global keyboard shortcuts need Accessibility permission on macOS, and so does reading and replacing selected text in other apps.

If `Cmd+Option+T` does not open clipt9n:

1. Open System Settings.
2. Go to Privacy & Security.
3. Open Accessibility.
4. Enable clipt9n.
5. Relaunch the app.

The menu bar actions still work even if the keyboard shortcut is not available.

**Translate from screen…** needs another permission. macOS calls it Screen & System Audio Recording, or Screen Recording on older versions. clipt9n explains it and asks when you use the command for the first time. If the switch is on and it still doesn't work, remove clipt9n from that list with −, add it again with +, then quit clipt9n and open it again. macOS 15 and later ask again from time to time.

## Install On macOS

Build the app from source:

```bash
git clone https://github.com/egeozcan/clipt9n.git
cd clipt9n
scripts/package-macos.sh
```

Then copy the built app into Applications:

```bash
cp -R target/release/bundle/osx/clipt9n.app /Applications/
```

The packaging script builds and verifies a universal app containing both Apple Silicon and Intel binaries. When a `Developer ID Application` identity is in your keychain, the script signs the app with it (hardened runtime, secure timestamp); set `CODESIGN_IDENTITY` to pick a specific identity, or `CODESIGN_IDENTITY=-` to force an ad-hoc signature. Without an identity the app is ad-hoc signed. Local builds are not notarized, so macOS may ask you to confirm their first launch: right-click the app, choose **Open**, and confirm.

Tagged GitHub releases are Developer ID signed, notarized by Apple, and stapled, so they open without a Gatekeeper prompt. The release workflow reads the signing identity from the `MACOS_CERTIFICATE_P12_BASE64` and `MACOS_CERTIFICATE_PASSWORD` repository secrets, and the notarization credentials from `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, and `MACOS_TEAM_ID`.

## Install On Linux

The Linux package requires `xdg-open` for opening files. Install it with your
distribution package manager before packaging:

```bash
scripts/package-linux.sh
```

The tray icon appears on desktops that show StatusNotifierItem icons, such as
KDE Plasma, Xfce and Cinnamon. GNOME needs the
[AppIndicator extension](https://extensions.gnome.org/extension/615/appindicator-support/).
Without a tray icon, `clipt9n --settings` opens Settings, and History has its
own shortcut (`Ctrl+Alt+H`).

Reading and replacing selected text needs an X11 session. On Wayland, the
selection shortcuts tell you so and leave your clipboard alone; translating the
clipboard still works.

In terminals clipt9n never presses `Ctrl+C`. There the selection shortcuts, those
of your own actions too, open the picker with the text you highlighted last,
labeled **Last highlighted text**, and nothing is sent before you pick an action.
`Ctrl+Alt+Y` does the same in other apps while the clipboard holds something
clipt9n can't put back, such as files or LibreOffice content.

A picture on the clipboard is put back as a picture. Of a copy from Chrome or
Firefox, the text and its HTML are put back, but not the extra data the browser
adds; a list item or table cell copied in Firefox can lose its list or table.

If your keyboard layouts are set only in `xorg.conf.d`, run `setxkbmap` with the
same layouts at login. Otherwise reading or replacing a selection can switch you
back to the first one.

**Translate from screen…** needs a tool that takes the picture and Tesseract,
which reads it. Both are optional; if one is missing, clipt9n says what to
install, and no restart is needed afterwards.

| Session | For the area |
|---|---|
| X11 | `maim`, or `spectacle` or `gnome-screenshot` |
| Wayland: Sway, Hyprland and similar | `slurp` and `grim` |
| Wayland: KDE Plasma | `spectacle` (`kde-spectacle` on Debian and Ubuntu) |
| Wayland: GNOME | `gnome-screenshot`; newer versions of GNOME may refuse it |

| | Tesseract | Language, for example German |
|---|---|---|
| Debian, Ubuntu | `tesseract-ocr` | `tesseract-ocr-deu` |
| Fedora | `tesseract` | `tesseract-langpack-deu` |
| Arch | `tesseract` | `tesseract-data-deu` |

On Wayland it has no shortcut. Start it from the tray icon, or with the button
in the picker when the clipboard is empty.

On Wayland the shortcuts of your own actions don't work either. Add one in your
desktop's keyboard settings that runs `clipt9n --action <name>`; it works on the
clipboard.

## Command Line Use

clipt9n can also run without the menu bar UI. It reads your clipboard, performs the requested action, and writes the result back to your clipboard.

```bash
clipt9n --translate-to=de
clipt9n --fix-grammar
clipt9n --rewrite
clipt9n --custom "make this more diplomatic"
clipt9n --action "Kundenmail DE"
```

`--action` runs one of [your actions](#your-own-actions) by name or id, with its own provider and key. The result is always copied; if it [looks damaged](#long-texts-and-the-check), a warning on stderr says so. The other options always use your main provider, whatever is in your list.

## Configuration

Pick **Settings…** from the menu bar to edit the configuration in a window:
provider and model, the API key and where it is stored, your actions and
their languages, all hotkeys, and the prompt/glossary/history behavior.

Saving applies immediately — the provider is rebuilt in place, so a new
key or model takes effect on the next translation. Two changes need a
relaunch and say so in the window: edits on the Hotkeys page (registered
once at startup) and turning history on. Shortcuts of actions and the one for
**Translate from the screen** work at once. Turning history off stops recording at once.

**Appearance.** clipt9n follows your system's light or dark appearance by
default; choose **Settings › Appearance › Theme** (`[ui] theme = "system" |
"dark" | "light"`) to pin one.

Settings, History, Glossary, Templates and the setup wizard open as normal
windows you can move, resize and close (macOS and Windows; on Linux they keep
the borderless style with a Close button). Closing a window with unsaved
changes asks first.

If `config.toml`, `actions.toml`, the glossary or a template file is changed on disk while
its editor is open, clipt9n will not overwrite it silently: it shows the
conflict and lets you reload, overwrite or copy your version.

Right-to-left scripts (Arabic, Hebrew) display, but the UI toolkit does not
apply full bidirectional layout, so mixed-direction lines may read out of
order.

If the menu bar icon is hidden, reach the settings, glossary, and
template windows with:

```bash
clipt9n --settings
clipt9n --glossary
clipt9n --templates
```

Everything the window covers, plus the prompt-template override paths,
also lives in the config file. On macOS, the default path is:

```text
~/Library/Application Support/clipboard-translator/config.toml
```

Example:

```toml
[provider]
type = "anthropic"
model = "claude-haiku-5-5"
base_url = "https://api.anthropic.com/v1"
timeout_seconds = 30

[provider.api_key]
source = "keychain"

[languages.slot_1]
label = "English"
code = "en"

[languages.slot_2]
label = "Deutsch"
code = "de"

[languages.slot_3]
label = "Turkish"
code = "tr"

[hotkey]
modifier = "cmd"
option = true
shift = false
key = "T"
enabled = true

[hotkey.selection]
modifier = "cmd"
option = true
shift = false
key = "Y"
enabled = true
copy_delay_ms = 80

[hotkey.history]
modifier = "cmd"
option = true
shift = false
key = "H"
enabled = true

[history]
enabled = true
store_text = true
```

`timeout_seconds` is how long the provider may send nothing before clipt9n
gives up. A long answer that keeps coming is not cut off.

## Troubleshooting

**The shortcut does not open the window**

Check macOS Accessibility permission. If clipt9n is already enabled, relaunch the app. You can still use the menu bar while checking permissions.

**The setup wizard keeps appearing**

The app could not find a usable API key. Open **Re-run setup wizard** from the menu bar and verify the provider settings.

**Notifications do not appear**

Open System Settings, go to Notifications, choose clipt9n, and make sure notifications are allowed.

**Translations are not using my glossary**

Open **Edit glossary…** from the menu bar. It shows a parse error if the file is malformed, and lets you check that each entry's language pairs match the translation you are running. Saving from there reloads the glossary for you; if you edited the file outside clipt9n, choose **Reload glossary** instead.

**The translation memory is paused**

**Translation memory…** says why. If the keychain can't be read, unlock it and press **Try again**. If another clipt9n is using the memory, close that one. If the stored translations can't be read any more, the key is gone, for example after the keychain was reset: restore the keychain, or delete them and start again. Translating works as usual meanwhile.

**Reading or replacing selected text goes wrong in an app**

Quit clipt9n and start it once with:

```bash
clipt9n --selection=copy
```

It then always copies and pastes, now and at later starts. `clipt9n --selection=auto` brings the normal behavior back.

**The menu bar icon is hidden**

Run:

```bash
clipt9n --show-tray
```

## Uninstall

Quit clipt9n, then remove the app:

```bash
rm -rf /Applications/clipt9n.app
```

If you used the [translation memory](#translation-memory), turn it off and then choose **Delete all…** in its window first. Otherwise its key stays in your keychain, in the entry `clipboard-translator` with the account `memory-key-…`.

To remove local data as well, delete the config folder:

```bash
rm -rf "$HOME/Library/Application Support/clipboard-translator"
```

This removes settings, your actions, glossary files, history, the translation memory, and locally stored keys.
