# A review window that learns

Date: 2026-12-24. Status: approved.

Built after your-own-actions (`Job.cfg`, `KeyArming::mute_letter`) and before screen-text. Checked-translations is still
being revised; section 10 names the types each step takes from it.

## 1. Goal and non-goals

**Part A, Review.** It shows what a grammar fix or rewrite changed. The result can be edited; Copy copies the edited text.
"Shorter" and "More formal" are one key away and can be undone.

**Part B, Memory, ships separately.** With consent, texts copied from Review are stored encrypted, with their translations.
The same text again, also a whole message, is answered without a request. A correction made three times is suggested as a
glossary entry. A second switch, off by default, sends similar corrections along as examples.

**Non-goals:** learning from copies nobody looked at, or from grammar, rewrite and Custom; an embedding model; sync; import;
editing stored translations by hand (correct again, or delete).

**Privacy.** Memory is off until the user turns it on. Nothing stored is sent unless the second switch is on too. Then only
**corrected** sentences go along, at most two per request, marked in the picker beforehand, and only to the service and API
key that translated them.

## 2. Part A: Review

### 2.1 Window

| Row | Content |
|---|---|
| Banner | as today; new: refinement failed, with a button that closes it |
| Tools | `Changes  C` (a toggle, when there is something to compare) · `Edit  E` · `Shorter  S` · `More formal  F` · icon `Previous version` (tooltip and accessible name, key B). Tooltip and description of the refinements: `Sends this text to api.anthropic.com`. **The address is on screen whenever they can be pressed:** `Sends to api.anthropic.com` at the end of the row, or, if there is no room, in place of the character count, shortened in the middle if it has to be. If they are off, the reason stands there |
| Header | `Fix grammar`, and which version is shown if it isn't the first: `Fix grammar · Shorter`, `· More formal`, `· Your edit` |
| Memory | Part B, one line at most (3.1) |
| Source | as today, with the character count at its right. If the row gets too narrow (416 pt), the count goes first |
| Footer | Discard · Later · **Copy**. The hint leaves out `E edit` when the tools row is hidden, and first of all when there is no room for all |

**Copy stays the only main action. Enter copies in every view, unless the editor or a button has the focus.** The letters
are shown on the buttons.

| State | Enter | Cmd/Ctrl+Enter | Esc | Letters | Footer hints |
|---|---|---|---|---|---|
| Text or Changes | copies | copies | Later | act | `↵ copy · Esc later · E edit` |
| Editor has focus | new line | copies | closes the editor, keeps the edits | are typed | `Esc done · ⌘↵ copy` |
| Editor open, but not focused | copies | copies | closes the editor | do nothing | `Esc done · ⌘↵ copy` |
| Input method composing | belongs to it | same | same | same | |

**Letters act only without Ctrl, Alt, Cmd and Shift,** and not while a menu, `Show` or the question is open or their button
is hidden. Otherwise Ctrl+S after editing would send the text as `Shorter`: today's handler uses `key_pressed`, which ignores
modifiers. The same after Ctrl was let go and the held S repeats. A letter is what the key writes, not where it is (Dvorak,
Turkish F, no AltGr+E); layouts without Latin letters have it where the Latin one is, as for Ctrl+C. A letter that acted is
disarmed until its release, so a held E types nothing into the editor. (`mute_letter` isn't enough: it ends after 500 ms, and
X11 waits 660 ms before the first repeat.) If Enter and a letter come in one frame, the first of them counts.

**Whoever is typing presses no button.** The window can appear under the hands of somebody who goes on writing. So a letter
acts only 500 ms after the last key, and 1.5 s after a letter that did nothing. Keys pressed in the progress window count, and
so do the moment in which the window gets the focus and every moment in which it shows another text (a result, a refinement,
held work, another version). `B` once more goes back at once: that changes nothing. What acted doesn't count (`C` and then
`E` works at once), nor a letter whose button is off, nor what is typed into a field, nor the few keys with which one reads
here: `↑`, `↓`, Tab, Page Up and Page Down. Everything else from the keyboard does, also copy, paste, `End` and what an input
method writes: elsewhere, Enter often follows them. If several keys come in one frame, only the first can be a letter that
acts. `Enter` waits in the same way while a warning is on screen: nobody has read it yet. Without one, it waits only for the
end of what somebody types: it does nothing if one of these keys came in the 500 ms before it. That a text has just appeared
doesn't matter then, so whoever waited for the result copies it at once. If a key was held back, the footer says
`A–Z after a pause` (and `Enter after a pause`) for that time.

**Scrolling.** While nothing has the focus, the arrow keys, Page Up and Down, Home and End scroll the text. Changes, text and
editor share the place in the text. When Changes opens at the start of the text and the first change is out of sight, it
scrolls there. The editor opens with the cursor in the first visible line.

### 2.2 Changes

For Fix grammar, Rewrite and Custom (against the source) and after a refinement (against the version it was made from).

- Removed text is struck through, new text underlined, both also coloured. Changed line breaks show `¶`, spaces that were
  changed without a word `␣`. Above it:
  `4 changes`, `No changes` or `Mostly rewritten`.
- **Text can't be selected here,** because Cmd+C would also copy the struck-out words ("has went"), and egui can't leave
  them out. Parts are copied with `Changes` off, as today.
- Screen readers get one text: `4 changes. I removed “has” went to the office and the meeting “were” replaced with “was”
  cancelled …`. Changed punctuation is named (`added comma`), because readers pass over it.
- Opens by default for Fix grammar when at most 80 % of the words changed, for Rewrite 50 %. Short corrected sentences
  reach 67 %. Custom opens without it and has the toggle up to 50 %. After a refinement the new text shows first, with the
  toggle. The kind of line breaks and blank space around the text are no change. Each version remembers whether its changes
  were shown.

### 2.3 Editing and refining

| Situation | Behaviour |
|---|---|
| Copy after editing | Copies the edited text. History stores exactly what was copied. |
| Later | All versions stay with the held item; Copy there copies the one last shown. |
| Another app gets focus | Editor open: the window stays, no longer on top (like Custom). Otherwise as today: held work. |
| The window is closed | Held work, with the edits, also while the editor is open. |
| Everything deleted | Copy and Enter are off; Copy in the list of held work opens Review. |
| Undo | Text undo in the editor, and `Previous version`. **The version it leaves is kept and offered beside it: `Your edits  B`** (`Newer text  B` after a refinement). B always goes to the version that was left, so B twice changes nothing; the icon goes further back, so every version stays reachable. **The order is the one in which they were last on screen** when the newest was made: Fix grammar → `S` → `B` → edit → `B` shows the text that was edited, and only then the short one. |
| Edit or refinement of an older version | Becomes the newest version. Each opening of the editor in which something is typed makes one. None is dropped before Copy or Discard. |
| Another text appears after a key | A short live text for screen readers: `Fix grammar, 4 changes`, `Shorter`, `Your edit`; the second Shorter is `Shorter, version 3`. It says as well that a warning is solved, and that letters wait. |
| Flagged result, edited | The checks run again 400 ms after the last key, and at once when the editor closes, the text is copied or the window is left. Solved problems leave the banner; none are added. **Only four kinds can be solved by a change**: leftover model text, when it is gone, and a number, a kept span or a glossary term, when it stands as a whole in a line that was there before (not in an added or moved one) and the check of the whole text doesn't miss it any more. A number or a span also has to be there as often as in the source (a term doesn't: a pronoun can stand for it), and a number with its sign, separators, range and scale: 25 isn't in `25.000`, `-25`, `25-30` or `25 Mio.` If the line had wrong numbers, as many of them have to be gone as right ones were put in: `35 euros from 25 May` solves nothing. Everything else (a missing, short or untranslated paragraph, an unknown end …) stays until the text is copied or discarded and says `before your changes: …`: a warning that stays too long is a nuisance, one that goes too early is dangerous. Each version has its own warnings, so `B` brings them back, and held work says `Check result` for the version last shown. |
| Flagged result, refined | The reply is compared with the text on screen, not with the source: a shorter text may lack numbers. What was wrong with that text and still is stays in the banner, because the source still has it. New ones: only leftovers of the chat format and an unknown end. |
| Formatted result (native-selection), edited or refined | Copies plain text; the Source row says `Copies without formatting`, or `No formatting` in a narrow window that needs the row for the address. A refinement is sent without the numbered tags. The reply as it came, also after going back to it or undoing the edit, is copied with its formatting. If pieces of several tags were left over, the warning stays until all of them are gone. |
| `Shorter`, `More formal` | The usual progress window, one request, then Review with the new version. Cancel: Review as it was. |
| Refinement failed | Review as it was, banner `Couldn't change the text: the connection to api.anthropic.com failed. Your text is unchanged.` It goes with the next edit, version or refinement, or with its button. |
| Refinement under way, another app gets focus or the window is closed | It goes on hidden. Then held work with the new version, or with the banner. |
| Pressed twice, or held | One request. A press within 500 ms of the last one is ignored. |
| The connection isn't the one that the result came from | The usual question, with both addresses, once. |
| Its action and connection are gone, or there is no text | Both buttons are off, with the reason. |
| Refining long text | The usual size question first. Over 6,000 weight both buttons are off: `Too long to change in one step`. |
| `Original text` (native-selection) | No tools row and no memory line. |

A refinement is an ordinary Custom job, so it needs no new request code. It sends the **current result, never the source**,
with the preset instruction of your-own-actions, over the connection that a retry of the job would use. If glossary entries
matched the source and the text still has their translations as whole words, it adds `Keep these terms: case, due date.`,
unless the glossary was switched off for the job or since then; for the request itself it is off, because its terms are in the
other language.

### 2.4 Height: our rows never switch Copy off

Copy and Enter work only while everything in the body fits (`copy_enabled`, `ui/result.rs`).

- **Wanted height** when Review opens = the fixed rows + the measured banner (`widgets::banner_height`) + tools + memory line
  + Source block if open + **160 pt for the text**, at least 420 pt, at most the work area. The window grows when a banner
  appears and never shrinks while open. Opening Source later takes 92 pt of the 160; more than the 48 pt minimum is left.
- **While the text is edited, nothing above it moves.** The check banner keeps the height it had when the editor opened; when
  everything in it is solved, `Solved` stands there until the editor closes. If a row does come or go, the line with the
  cursor is scrolled into view. An open list of findings leaves the editor four lines.
- It replaces `REVIEW_SIZE`.
- **If the screen is too small,** rows give way in this order: Source block from 84 to 40 pt, the check banner down to one line,
  tools row, memory line. A tick that would have this line to itself goes to the Source row before the text gets less than
  four lines. A notice (`Couldn't change the text: …`) becomes one line, with the whole text under the pointer
  and for screen readers, if Copy would go off otherwise. The buttons that send are there only together with the address,
  which can move to the Source row; without room for either, `S` and `F` do nothing. What remains is today's layout,
  where the Source row can go, too. Where only the tools or the closed Source row fit, the tools get the place; the memory line
  shows the tick then, whatever else it would say. It is shown with the text instead of Changes, as nothing could switch back. By font widths the tools row fits one line at 520 pt, also with `Your edits  B` (about 480 of
  488 pt), but only with borderless buttons and the letters as plain text, not key caps. Narrower, it wraps; its measured height counts.

Worst case: Source open, a memory line, and a check banner whose long German terms wrap to seven lines.

| Screen | Window | Text | Hidden | Copy | Copy today, same height and banner |
|---|---|---|---|---|---|
| 1366×768 | 630 | 160 | – | on | on |
| same, 125 % text | 563 | 93 | – | on | on |
| same, 125 % text and 125 % system scaling | 440 | 52 | tools; Source at 40 | on | **off** |

**The test:** for every height from 200 to 760 pt, widths 416 and 520, no banner / copy failed / check / both, Source open or
closed, the list of findings open, from Part B on also with a memory line: *if Copy is on in today's layout, it is on in the new one*. As arithmetic it holds in
all 17,920 cases; A5 runs it on the real layout, for every eighth height, and B4 compares it with and without a memory line.

## 3. Part B: what the user sees

### 3.1 The memory line in Review

One line, first match wins:

| When | Text |
|---|---|
| Served from memory | `Your saved translation, stored 2 d ago. Nothing was sent.` · `Translate again` · `Forget` (narrow: `Saved. Nothing was sent.`) |
| The user has just deleted it here, and the text is the one that was on screen then, edited or not | `Deleted from the translation memory` · `Undo` |
| Text has a credential word or value | `Not remembered: may contain a password or key` |
| Only numbers or addresses of a person keep it out | `Not remembered: may contain an email address, phone or account number` (narrow: `Not remembered: may contain personal data`) |
| Examples were sent with this very version | `Sent with 2 earlier corrections.` · `Show`: the memory window on these, with `Delete`, and back. Without `Show` when none of them is left. On a small screen it gives way like a suggestion: the picker said it before |
| The user just said yes to the question of 3.2 | `Turning it on…`; if that fails, the reason as a notice above the text |
| Its saved translation was deleted meanwhile, and the text is as it was | `Deleted from the translation memory` · `Undo` if it was deleted here |
| A glossary suggestion fits this source | `You often write “agreement” for “Vertrag”.` · `Add to glossary…` · `Dismiss` (narrow: `Vertrag → agreement`). It is what goes into the glossary, which can have another word than the text. Never with a warning, and only where the buttons, the tick and the result keep their place |
| Memory on, this copy would be remembered | `☑ Remember this translation` (unticking counts for this result only) |
| Memory off, text was edited, question still open | `Remember the texts you copy here?` · `How it works…` |

**Nothing is stored without a visible tick.** When another line has the place and this copy would be remembered, a short
`☑ Remember` stands in the Source row, also when a small screen hides the line. It never stands beside
`Not remembered: …`. On a small screen that text gives way like the tick, and `Not remembered` stands in the Source row. If
the row is too narrow, the tick loses its label before `No formatting` goes, which says that something is lost. The tick belongs to the very text that it was shown with: each new version (an edit, a refinement,
`Translate again`, `B`) starts without one until it was on screen. And a tick counts only once there has been one for 300 ms
since the window came up or since there was none: Enter in the moment it appears only copies. What the user sets counts at once,
also if the window is gone before the next frame.
So a copy from the held list is stored only if this text had its tick in Review, and only if the user has not deleted anything or
turned the memory off since: nothing that was deleted comes back that way.

While the text is edited, the line takes only what everything above the text leaves over, and nothing moves when it comes or
goes: a password can appear with any key.

`Translate again` sends the source, so it is there only together with the address it sends to. The new translation is
another version of the same text (`B` goes back to the saved one), and copying it replaces the entry. A saved translation that
the user edits keeps the connection, key mark and template of the entry: that service made the wording.

`Forget` deletes the entry, as in the window, also for work that still waits (3.3). The text stays in Review, and its tick is off
from then on, also when it is edited: what was just deleted comes back only if the user says so. `Undo` is not where `Forget`
was, and puts back exactly what was deleted, as long as Review shows this text. Until then it is kept in the app, not in the
file. After `Delete all` or turning the memory off there is none.

`Add to glossary…` opens the glossary editor on a new entry with the term, its translation and the pair (`de->en`); nothing
is written before the user saves it. The result waits in Held work and comes back when the editor closes. If the glossary
can't be read, the editor says so and there is no new entry: saved, it would replace the whole file. If the file has the term
by then, or translates a part of it in another way, that row opens with a line that says which, and there is no second one.
The new entry has the words as they stood in the texts; the editor asks for the basic form, because the glossary finds a term
only as it is written. One suggestion for each result: after `Dismiss` no other one takes its place under the pointer.

### 3.2 The question

It comes when the user has just corrected a translation; Enter still copies. `How it works…` opens this, with focus on
`Not now`:

> **Remember the texts you copy here?**
> clipt9n can keep the texts you copy from this window, with their translations, encrypted on this computer. You can untick
> this for a single text.
> The same text is then answered at once, and terms you keep changing are suggested for the glossary. This sends nothing.
> Entries you don't use for 12 months are deleted. You can see and delete them, and turn this on or off later, under
> Translation memory… in the menu.
> `Not now` `Turn on`

- `Not now`, or using the switch in the window: never asked again. The same after three copies with the line on screen
  (`memory_question` in `state.toml`, 0 to 3).
- Esc or a click beside it only closes it: the line stays, and it may come again with the next correction, three times in all.
- For the first 0.5 s, and while a key is held, it takes no answer: a double click on `How it works…` is none.
- `Turn on` also counts for the text in Review: it gets its tick as soon as the memory is open.
- Keychain not available: `Your system's keychain isn't available, so translations can't be stored encrypted. Memory stays
  off.` If the result is in Held work by then, it says so when it is back. There is no unencrypted fallback.
- Nothing is imported from History. Not asked when History is off or stores no text.

### 3.3 Translation memory window

From the tray (`Translation memory…`) and Settings › Behavior (`Translation memory: on, 124 stored` · `Open…`). Changes
apply at once.

> ☑ **Remember the texts you copy from Review**
> Keeps them, with their translations, encrypted on this computer. You can untick this for a single text. Deleted after 12
> months without use.
>
> ☐ **Also send similar corrections as examples**
> When a text resembles a sentence you corrected, that sentence and your correction are sent with it: at most 2 per request,
> only to the service that translated them (api.anthropic.com). This includes 30 of 38 corrections already stored. The
> other 8 were made with another service or API key and won't go to api.anthropic.com.
> Rarely, the service may repeat an example instead of translating your text. Check the result.

What it costs and what was measured is in the README: here it pushed the list out of the window.

The second switch needs the first and is there only while that is on. Turning off the first stops storing, lookups and
sending at once; it then says `124 translations are still stored.` · `Delete all…`. Turning it on again never turns the
second one on: that is a yes of its own. `Delete all` leaves it on. If "off" can't be written, the memory stops, and `Try
again` writes it first.

| Part | Content |
|---|---|
| Only some | when `Show` opened it: `☑ Only the 2 for this text` or `☑ Only the 2 sent with this text` (`Only the one …`), above the list |
| Glossary suggestions | `Vorgang → case, German to English, 3 corrections` · `Add to glossary…` (leads back here) · `Dismiss`. Three at a time, the most frequent first (`Glossary suggestions, 3 of 7`), so that the list keeps its room. The second click of a double click dismisses nothing. None if the glossary is turned off in Settings |
| List and detail | search, newest first, a text before its sentences, `Corrected` / `Confirmed` (`Confirmed, copied without changes` in the detail) / `Sentence`; result, source, `stored 2 d ago · used 1 h ago`, and `sent 3 times, last 5 h ago to api.anthropic.com`. Relative times as in History: the app has no calendar of the user |
| Footer | `Delete all…` · `Delete` · `Close`. For 6 seconds `Deleted · Undo` stands in the place of `Delete all…`, which then ignores clicks for another 1.5 seconds: they were meant for Undo |
| Keys | as in History, and Page Up/Down, Home and End in the list (in History too). The list is one stop for Tab, whatever its length; the arrow keys move in it. The text below is one more stop, where these keys move the text. The focus stays on its button when Undo comes or goes, and goes to the list when Undo is used or gone |

| State | Text |
|---|---|
| Empty | `Nothing stored yet. Texts you copy from Review appear here.` |
| Another copy is running | `Paused: another clipt9n is using it.` · `Try again` |
| Keychain locked or missing | `Paused: the system's keychain can't be read. Translating works as usual, without memory.` · `Try again` |
| Key gone, or file damaged | `The stored translations can't be read any more.` · `Try again` (helps after restoring the keychain) · `Delete all and start again`, which asks first |
| Disk full | `Paused: the disk is full. Make room and try again. Translating works as usual, without memory.` · `Try again` |
| Being done | `Opening…`, `Turning off…`, `Deleting…`; the switch waits. 0 stored is shown only when the rows are gone |
| File of a later version | `Paused: a newer version of clipt9n stored these translations. Update clipt9n to use them.` |
| File can't be read or written | `Paused: its file can't be read or written. Translating works as usual, without memory.` · `Try again` |

The switch also works while it is paused, without the keychain: otherwise a lost keychain would be asked for at every start.
It can't work when another copy has the file, a newer version wrote it, or it is damaged; the window then says why and what
helps: `Memory can't be turned off while another clipt9n is using it. Turn it off there, or close that one and try again.`

History's "Clear all" question adds `Your translation memory (124) is separate and is kept.` When History is turned off in
Settings while memory is on, a line there says `Translation memory is still on (124 stored).` · `Open…`

### 3.4 Before sending

| Place | Saved translation | Examples (second switch on) |
|---|---|---|
| Picker row | mark `Saved`; name `Deutsch, uses your saved translation, sends nothing` | mark `+2 examples`; name `Deutsch, also sends 2 earlier corrections to api.anthropic.com` |
| Picker line, only with marks | `☑ Use earlier translations` · `Show`. Unticked: for this text, no marks and no examples | same, but there from the start if there may be examples: finding them can take a second, and the list must not move under the pointer. Then `Show`, or `None for this text` |
| Size question | – | `Also sends 2 earlier corrections.` |
| Problem, retry line | – | `Retry Translate to Deutsch, sends to api.anthropic.com, with 2 earlier corrections` |

The picker line replaces the glossary line, which folds into its `Glossary 3` pill. In a low window everything else gives way
first and the list scrolls; the line goes last, once fewer than two rows would be in sight. Without it no row offers examples and
none are sent: what can't be declined doesn't go. `Saved` stays, because it sends nothing. The mark for examples has the neutral
colour of an address, `Saved` alone is green.

`Show` opens the window of 3.3 on the saved translation. Closing it leads back to the picker, unless something else was copied
meanwhile; a text from the screen, edited or not, always waits, because it is nowhere else. The window has no glossary
suggestions then. A `Saved` row copies at once, with today's clipboard check, History entry and notification; with Shift it opens
Review, and also if the entry is corrected but without `replaced`: then the user changed more than the wording anywhere in it,
maybe a name or a number that was right on that day only. If the entry is deleted before the row is picked, nothing is sent and the picker says
so. With a `Saved` row the footer says `run now` and `runs focused`, not `send now`, and while the focus is on that row `Enter
uses your earlier text, sends nothing`. Replace-in-place, action shortcuts and
the command line use neither, because they show nothing beforehand.

**What wasn't announced doesn't go.** A job gets the examples that its row had a mark for, once the mark was on screen for
300 ms: a key that was pressed before sends none, nor does a row that is scrolled out of sight. From then on it can lose some, never gain any. Whether each may still go
is asked again where it is said (question, Retry, held list) and before each request. `Translate again`, `Shorter` and `More
formal` have none.

## 4. What is stored, sent and kept

| Data | Stored | Sent | Kept |
|---|---|---|---|
| Corrected or confirmed **whole texts** up to 1,000 weight | `memory.db`, encrypted | **never**, unless it is a single corrected sentence | until deleted, unused for 12 months, or over 2,000 entries |
| Corrected **sentences**, source and result | same | only with the second switch, rules below | same |
| Replaced wording, language, connection, API key mark, dates | same | never | same |
| Dismissed suggestions | `memory.db`, encrypted | never | until `Delete all` |
| Two switches, version, file id, number of rows | `memory.db`, readable | never | with the file |
| Key | OS keychain, one per file | never | replaced by `Delete all` |

Texts and terms never go into logs or notifications.

**To whom.** An entry carries the `ConnectionId` of its request **and a mark of the API key**. `ConnectionId` holds only the
place of the key (`config.rs:289`): replace a private key by a company key in the same keychain item, and it is unchanged.
The mark is Argon2id over the API key, salted with the memory key, 16 bytes, stored only in the encrypted entry. Minimal
settings are enough (8 KiB, one pass), because API keys are random and the salt is secret. After `Delete all` the salt is
another one. The provider that made the
translation computes it (`LlmProvider::key_mark`), and Review keeps that provider until the text is copied: Settings may have
another key by then. An unknown mark matches nothing, not even another unknown one: then only examples are missing. After a retry
that keeps finished parts, the mark is known only if they were made with the same connection and key. A service
without a key gets the mark of an empty key. There is no way to allow an entry for another service or key: that would send one
company's texts to the next, and nobody would remember having ticked it. The key of an action's own connection is read only
by its first request after a start, so its rows have marks from the second one on.

| Entry made with | New request to | Sent? |
|---|---|---|
| service and key A | the same | yes |
| service and key A | another service, or another key | no, until the user ticks exactly that pair |

`localhost` is no exception: it can be a gateway.

**Deleted means never sent again.** Jobs and held work keep only entry **ids**. Text, switch and permission are read
immediately before each request, also for the next part of a long text and for a retry. The retry line is computed when
drawn. So `Forget`, `Delete all`, the switch and a new key also affect held work.

**What never enters**

| Excluded | How |
|---|---|
| Copies nobody reviewed: inline, shortcuts, command line, unedited copies from the held list | only a copy in Review, or of a text edited there, calls `remember` |
| Results with a check warning that isn't solved, refined results, `Original text` | – |
| **The whole text** if it may hold credentials | it contains a word such as password, PIN, passphrase, Kennwort, Zugangsdaten, şifre, mot de passe, 密码, 验证码, パスワード, 暗証番号, with or without a value; or a weaker word (code, token, login, key, passport, identity number …; close by also door, gate, garage) **and** a token of ≥ 4 characters with a digit; or a label such as `Login:`, `Key:`, `DB_PASS=`; or a login in a URL, a key with a known beginning, a word shaped like a password (`Tulpe!77`, `sunflower88`); or a private key header |
| The segment, and the whole-text entry | ≥ 11 digits in a run, card number, IBAN, key-like token, email address, phone number |
| Segments under 12 or over 400 weight | the whole text has no lower limit: `Speichern` or `Due date` is remembered |

| Trial | Recognised or skipped |
|---|---|
| 24 realistic lines from the review | 22; the others are a diagnosis and a salary, which no rule can see |
| 30 new lines in six languages, written after the rule | 28; `码` was then added |
| 20 new harmless lines / 634 real English emails, posts and reviews | 0 / 13 (2 %) skipped |
| Built rules: 77 new lines in 14 languages, 72 more after the first repair | 53, then 42, at the first run; most misses were doors, garages and networks without a word for a code |
| After the second repair: 54 new lines that name the value ("the code of the back door is …") / 19 that don't ("press 8812, then the bell") | 54 / 9 at the first run |
| 234 new harmless lines in 14 languages with the three sets | 0 skipped |
| 239 lines in 26 languages by someone else, before and after the words for them / 123 harmless near misses | 176 → 201 / 30 → 30 skipped |
| 41 new lines with such words (`DB_PASS=…`, `动态码`, "security answer") / 40 harmless ones close to them ("WiFi: free in all rooms") | 41 / 10 skipped |
| 22,032 real texts in 24 languages, 634 of them the English ones above | 93 (0.4 %) skipped; of the 634, 5 %, nearly all with a real address or phone number |

## 5. Learning

### 5.1 What counts

| The user did | Stored | Used for |
|---|---|---|
| Edited the text in Review and copied it, there or later from the held list | the whole text and each changed sentence, **corrected** (one entry if they are the same) | exact repeats; suggestions; examples if switched on |
| Copied it unchanged in Review | the whole text, **confirmed** | exact repeats only |
| Anything else | nothing | – |

**A confirmation never replaces or hides a correction.** Only a new correction of the same source does, or a result the user
took after `Translate again`, having seen the old one. That also deletes the sentence corrections that came from the
replaced text (`Entry.from`), and so does deleting a text.

**`Saved` is looked up before anything else:** the same text letter for letter (outer spaces and line-end style aside), same
target language and label ("Deutsch" is not "Deutsch (formell)"), same template, and no conflict with today's glossary.

### 5.2 Sentences

- Same number of non-empty lines: pair them. Otherwise there is only the whole text.
- Inside a line, pair sentences if their number is equal, each pair has the same digits, and its length ratio is within
  0.6–1.67 of the line's ratio. Otherwise the line stays whole.
- What the service wrote must have the same lines too, or only the whole text is stored.

**Only better wording is learned.** These say something else: another number (also in words), weekday, month, season, time of day,
week, month or year for another; another name; an added or removed sentence; a changed order; half or twice the length; 80 % or more of
the words changed; or the opposite of what the service wrote, by the tables of 5.4 for the language of the translation, without
their rules for parties and subjects ("customer" for "client" is a correction). The text is then stored for the same source, as
corrected but without `replaced`, and is no example and no suggestion. Entries that hold several sentences are no examples
either.

**A lesson not learned costs nothing, a wrong one comes back in later texts.** So a free translation of a short sentence is not
learned ("I press you the thumbs" → "I'll keep my fingers crossed"), nor "not satisfied" → "unhappy". Still learned although
something else was written: a town or person whose name differs between the languages (Venedig: "Venice" → "Genoa"), another
unit, colour or thing ("report" → "invoice"), a small addition, and an opposite in a language without a table.

| Trial | Result |
|---|---|
| 8,279 paragraphs of translated documentation | 4 pairs that looked wrong |
| Built rule, 11 language pairs, 498 real texts of 2–4 sentences with known pairs each | wrong pairs in 0–2 of them; 6–46 % stay whole, mostly numbers written as words |
| The same with one sentence joined and another cut, so that the count is right again (589–871 texts each) | 1–2 % paired all the same |
| 12 new corrections / 13 new edits of content | 12 learned / 10 not learned at the first run; "third" → "fourth", another statement of the same length and "Robert" → "Nadia" at the beginning were; two of them are now recognised |
| 31 new edits of content / 38 new corrections, before and after the rules for opposites, new text and numbers in words | 30 → 0 / 37 → 32 learned |
| 17 / 14 by someone else, before and after | 17 → 1 / 14 → 12 learned |

### 5.3 Similar

Dice coefficient of character trigrams (CJK: bigrams) after NFKC, lower case, digits as `0`, punctuation as space. Below 24
weight only the identical sentence counts.

| | en | de | tr | fr | zh | ja |
|---|---|---|---|---|---|---|
| Useful variants, lowest / median | .72 / .85 | .77 / .86 | .69 / .82 | .68 / .85 | .55 / .75 | .63 / .80 |
| Unrelated, highest | .19 | .29 | .18 | .19 | .07 | .10 |

Threshold **0.60**: finds 62 of 64 variants and no unrelated pair. Real product strings found a match in 28–32 % of cases,
documentation in 1–10 %, news and posts in under 1 %.

### 5.4 Not the opposite

Opposite sentences are just as similar ("has shipped" / "has not shipped"), and no threshold separates them. So an example is
skipped, at no token cost, when the two sources differ in one of these (`opposite::may_differ`):

1. **Denials:** their number (`not`, `kein…`, `ne … pas`, `-me-/-maz`, `没`, `ません`, and words such as `refused`, `verboten`,
   `iptal`, `禁止`), or the words before and after them ("must register but needn't pay" / "needn't register but must pay").
   "Not only", 不过, かもしれない or "don't forget" don't count.
2. **A word turned around:** with `un-`, `in-`, `-siz`, or `ein-` for `aus-`.
3. **A pair of opposites:** on/off (also where nothing but "on" and "off" differs), before/after, rise/fall, must/may, renews/expires, tenant/landlord, … (100–120 pairs
   per language).
4. **Another party:** 210–260 words per language for people and organisations (tenant, employer, buyer, doctor, court …), and
   in Chinese and Japanese any word ending in 人, 員, 者, 师. Also another noun after the first article: "The band pays" /
   "The venue pays".
5. **Another speaker or owner:** I or we for you or them ("you owe us" / "we owe you", "my brother" / "your brother"). "I" for
   "we" doesn't count, and neither does "you will find the menu" for "the menu is".
6. **Exchanged places:** "The referee apologised to the coach" / "The coach apologised to the referee".

The table covers six languages. **Other or unrecognised languages get no examples** until they have a table and a test.

| Independent test | en | de | fr | tr | zh | ja |
|---|---|---|---|---|---|---|
| Negated sentences in public treebanks, recognised | 189/194 | 115/123 | 68/68 | 164/168 | 47/50 | 85/90 |
| New pairs with a negation word, stopped | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 |
| … with the parties of contracts and daily life | 4/4 | 4/4 | 4/4 | 3/4 | 4/4 | 4/4 |
| … with rarer parties (astronaut, striker) | 1/3 | 1/3 | 2/3 | 0/3 | 0/3 | 1/3 |
| … with a denial at another place | 2/2 | 2/2 | 2/2 | 1/2 | 2/2 | 2/2 |
| … with an antonym | 2/4 | 2/4 | 3/4 | 1/4 | 2/4 | 3/4 |
| … with a denial by another verb (contradicted, lacks) | 0/4 | 0/4 | 1/4 | 0/4 | 0/4 | 0/4 |
| New useful variants, kept | 8/8 | 8/8 | 7/8 | 8/8 | 8/8 | 7/8 |

The new pairs were written after the rules were frozen and run once; by the author of the rules, so real texts may do worse.
Most words they showed to be missing are in the lists now.

| Later trials with everyday sentences, similar enough to be offered | Before the word lists of the trial | After |
|---|---|---|
| 100 opposites written by someone else | 67 stopped | 98 |
| 9 with "I" and "you" in other roles, by someone else | 0 | 9 |
| 56 opposites, own | 20, with the rule for "I" and "you" | 55 |
| 55 opposites on other subjects, own, lists frozen before | **25** | 55 |
| 65 useful variants, half of them with "I", "we" or "you" | 0 stopped | 0 |

**The bold figure is the one to expect:** the lists stop nearly every denial, reversed role and common party, but only about half
of the opposites by a word they haven't seen ("genuine" / "fake", "guilty" / "innocent"). On 1,144 matches of real translated
strings (German, French, Turkish, Chinese) the rules skip 16 %. Of those they let through, 1–2 % were opposites, nearly all by one
replaced word ("addition" / "deletion"). One comparison takes 0.2 to 0.3 ms, so only sentences found as similar are compared.

**What it can't catch:** opposites by words that no list has, and rare parties in the middle of a sentence.
`tests/corpora/memory/opposite.toml` holds the known ones. Section 5.5 is there for these, and 5.7 counts them.

### 5.5 Choice, and never worse

Candidates are corrected sentences with the same language, label and template, the same service and key, no glossary conflict,
and not the opposite. **The most similar wins; newest only breaks ties.** One example per sentence, 2 per request, 6 per job
with its retries (an example that goes along with three parts counts three times; `JobParts` counts, because a retry shares it).
A request that nobody answered doesn't count: the same goes out again, and offline the examples would be used up unsent.
Total weight ≤ 1.5 × the text, at least 240 and at most 480; less if part, context and examples would exceed 4,800 (Ollama's
default context). The most similar example stands last, next to the text; the context of the previous part comes after them.

A reply is **suspicious** when one of these holds. Rules 2 to 4 compare a sentence of the text only if it resembles the example:

1. A number (also in words), weekday, month, time of day or name (a word with a capital) is in the example's source and result
   and in the reply, but not in this source.
2. The reply sentence equals the example's result although the sources differ.
3. The reply differs from the example's result in fewer places than this source from the example's source: something that
   changed was not translated.
4. The source has a word that the example's source hasn't, but the reply has none that the example's result hasn't; or the
   other way round. That also sees the example's statement in another order.

Then the part is asked once more **without examples, and that reply is used**. There is no warning, because a suspicion can
be wrong ("help desk" is rightly "Support"). A second request that checked-translations makes for its own reasons goes
without examples too. There is never more than one per part. **If the second request after a suspicious reply fails, that is
an ordinary failure with Retry;** the suspicious reply is never delivered.

| Constructed replies, for examples that 5.4 lets through | Caught |
|---|---|
| Opposites the lists didn't know (33 by someone else, 30 own), copied word for word | 33 of 33, 30 of 30 |
| 55 own pairs in which another word, and often a name, number or day, was replaced; the new details filled in, the rest copied | 52; e.g. "Our partners in Lyon honoured / in Porto breached the contract" → "Unsere Partner in Porto hielten sich an den Vertrag" gets through |
| 18 with a copied name, number, weekday or lost denial | 17; without rule 4: 15 |
| The same 63 opposites, the example's **meaning** in other words | **9** |
| The same 55 pairs in other words | 27 |

| Right replies | Asked again |
|---|---|
| for these 118 pairs | 14 |
| 3,835 human translations of similar strings, 8 directions | 12.6 % (6–18 %; without rule 4 10.5 %); that costs a plain request and the example's help |

**So a service that repeats an example is caught, one that repeats its statement in its own words mostly isn't.** No rule on
words can see that. How often a service does it is what 5.7 measures, before anything is switched on.

### 5.6 Glossary suggestions

`suggest` looks at the entries of each language pair, single words included. It runs in the background whenever the memory or
the glossary has changed, before the user needs it; a result that is out of date by then is thrown away:

1. The same replacement, 1–3 words on each side (8 characters for CJK), no digits, in **3 different sources**. Endings may
   differ ("Vorgang", "Vorgänge"), and words around it that only changed their form don't count ("ein neues Ticket" / "eine
   neue Anfrage"). A text and its sentences are one source.
2. **Exactly one source term** (≥ 4 letters, 2 characters for CJK) in all three, and in no stored entry without the new
   wording. Several words are one term if they always stand together. A shared short word or character ("new", 新) counts as
   a second one: the correction may belong to it.
3. The translations share no other word either. Small words that belong to a term count, too: with the same one beside the term
   or its translation everywhere ("in stock"), it may be a part of something longer. Articles, forms of "to be", "and" and the
   like don't.
4. The term is not on the **stop list**: greetings, thanks, please, modals, pronouns, "soon" and the like in 13
   languages. Articles and prepositions are passed over.
5. Neighbouring words with a common stem join the target. The shortest form of the term wins, with the translation from a text
   that has this form ("Verträge → agreements"). A capital that only the beginning of a sentence gives goes, but not in German.
6. **Nothing is cut out of a word**, nor out of a run of Chinese, Japanese or Korean signs: what the texts share must be a word
   there by its neighbours, or there is no suggestion (被保险人, not 保险人). None for Thai, Lao, Khmer and Burmese, which don't
   mark where a word ends.
7. Source and translation both deny something or neither does ("abgelehnt" is not "approved").
8. Not in the glossary, not dismissed: endings and capitals make no difference. Nor if the glossary translates a part of the
   term in another way: with `Vertrag → contract`, no `neuer Vertrag → new agreement`. Only pairs of two-letter languages, as
   the glossary has no others (not `en-GB`), and in languages without spaces only what the glossary would find.

The order in which the texts were stored makes no difference. In doubt there is no suggestion: a missed one costs nothing, a
wrong one spoils the translations after it.

`cart → Warenkorb`, `客户 → client` and `資料 → documents` stay; `could → Kannst du`, `thank → Danke` and `dear → Liebe` don't.
Long German words are no key: "Mietvertrag" says nothing about "Vertrag".

| New sets, written after the rules were frozen | Suggested |
|---|---|
| 20 real terms, 15 language pairs | 17 |
| 26 that are no terms (style, tone, names, adjectives) | 6: one wrong (`iyi olur → great`, fixed), five true to the corrections but of no use (`Mr Baker → Kollege Baker`) |

Aimed cases found wrong terms after that, so rules 3 and 5 to 8 are stricter now:

| Sets | Suggested before | Suggested now |
|---|---|---|
| 80 everyday corrections | 48 | 48, two of them whole words now |
| 83 aimed at the rules | 53, about 30 of them wrong or cut | 30, none wrong; some are inflected, as in the texts |
| 25 written after this change | – | 12, all true to the corrections; 4 terms missed |

`tests/corpora/memory/suggest.toml` and `suggest_more.toml` hold all but the last sets. With 2,000 entries it takes 0.1 s, with
long ones up to 2 s, on a busy machine up to 5 s, and `lessons` up to 0.2 s for a long text: neither runs on the UI thread.

### 5.7 Does it help? Measured before anything is sent

Nobody knows yet whether examples improve translations; there was no provider key for this plan. Step B6, before the sending
step, is an ignored test that the user runs with their own key:

`cargo test --test examples_benefit -- --ignored --nocapture` (provider from config.toml; about 560 requests, or up to 700
with second ones, 119,000 tokens and 12,000 in reply: $0.02 on claude-haiku-5-5, many times more on a model that thinks
before it replies). It prints its cost, asks nothing, and does nothing in CI. The test sets `ALLOW_REAL_KEYCHAIN_ENV` itself,
like `tests/keychain_integration.rs`, or it would not find a key in the keychain. Every pair is translated with and without
the example, the way the app does it (`Translator::with_examples`), and judged by the word lists in
`tests/corpora/memory/benefit.toml`. A test without a service checks that 5.3 and 5.4 would offer each of these examples, and
that the word lists tell each example's result from a right one.

| Set | Pairs | Passed if |
|---|---|---|
| Correction applies to a similar sentence | 60 | the corrected wording appears ≥ 20 percentage points more often with examples |
| Other names, numbers, weekdays | 150 | after 5.5, **no** detail of an example in the final reply (then the true rate is under 2 % with 95 % confidence) |
| Opposite meaning and other party that 5.4 doesn't stop | 40 | at most one that is right without the example and wrong with it. Counted pair by pair: sentences that an example helped must not hide the harmed ones |
| du/Sie, tu/vous, sen/siz | 30 | same. If one of these two sets misses by one or two pairs, it is run once more, and that run counts. A service that gets less than half of a set right without examples fails it |
| All | 280 | a second request in ≤ 25 % |

It also says how often the example misled the service at first, and how many of these mistakes would have reached the user,
with the sentences. That is the figure 5.5 can't know: how often a service repeats an example's statement in its own words.
It is a rough one: a service that an example misleads in 5 % of the opposites still passes that set in 58 % of the runs.

DeepSeek, December 2026. All five runs passed. The last one with deepseek-flash took its examples from a real memory, through
`memory/send.rs`:

| | Corrected wording, without → with | Names, numbers, days | Opposites | du/Sie | Misled |
|---|---|---|---|---|---|
| deepseek-flash | 3 → 23, 28 and 21, 2 → 28 of 60 | 150 of 150 each time | 39, 40, 39 and 40 of 40 | 29, 29, 30 and 30 of 30 | 2, 0, 1 and 0 of 220 |
| deepseek-v4-pro | 3 → 43 of 60 | 150 of 150 | 40 of 40 | 29 of 30 | 0 of 220 |

The three replies counted as misled are right in fact ("peu escarpé" for "gentle", "Das reparierte Fahrrad" for "bisikletin",
"déterré" for "uprooted"). The word lists know them now.

| Result | Then |
|---|---|
| Not run yet with a service | the switch ships off; the README says with which services the benefit was measured, and that it wasn't with others |
| All passed | the numbers go into the README. The switch stays off by default |
| One failed | B7 is left out. Review, `Saved` and suggestions ship without it |

## 6. Design

### 6.1 Review

```rust
// src/diff.rs: pure, no new dependency
pub enum Change<'a> { Same(&'a str), Replaced { old: &'a str, new: &'a str } }  // one side may be empty
pub struct Diff<'a> { pub changes: Vec<Change<'a>>, pub count: usize, pub share: f32 }
pub fn diff<'a>(old: &'a str, new: &'a str) -> Diff<'a>;
pub fn tidy(text: &str) -> String;           // Windows line breaks and blank space around the text are no change
pub fn spoken(diff: &Diff<'_>) -> String;    // without the heading, which the view puts before it

// src/app/held.rs: HeldKind::Result gains `draft: Draft`
#[derive(Default, Clone)]
pub struct Draft { pub newer: Vec<Version>, pub shown: usize, left: Option<usize>, pub changes: bool, pub editing: bool,
                   session: EditorSession }
// `newer` only grows, except that an edit that was taken back leaves no version; 0 = the first result. Part B adds
// `unticked: bool`, `ticked: Option<Ticked>` (the version and the text that was on screen with its tick on, and when: `Since` is another
// one after deleting, turning off or opening the memory), `tick_shown` (from when until when there was a tick), `asked: bool` and `asking: Option<Asking>` for the question, `suggested: Option<u64>` (which one was on screen, without its text); `Version` gains `translated: Option<Maker>`
pub struct Version { pub text: String, pub made_from: usize, pub refined: Option<String>, findings: Option<Vec<Finding>> }
// findings: None = those of `made_from`. No html: only the first result can have it, and `HeldWork::html()` gives it out only while its text is on screen
// src/app/recheck.rs: when a changed text is looked at again. src/checks/solved.rs: which findings are still true then;
// it counts with src/numbers/counting.rs and `Counted` in src/spans.rs
// Draft also has `failure: Option<String>`: why the last refinement didn't work.
// A refinement carries its item in `retry_of` of AppState::Translating and ConfirmingSize; its kind tells the two apart.

// src/ui/result.rs
pub enum ResultOutcome { Copy, Later, Discard, Changes(bool), Edit(bool), Show(usize), Refine(Refinement),
    // Part B
    Remember(bool), TranslateAgain, Forget, UndoForget, AddToGlossary, DismissSuggestion,
    AskAboutMemory, TurnMemoryOn(bool), CloseQuestion }
// Typing changes `model.result_text`, so text and a click or Ctrl+Enter of the same frame both count.
pub fn draw(ui: &mut Ui, model: &mut ResultModel) -> Option<ResultOutcome>;
pub fn wanted_height(ctx: &Context, model: &ResultModel, source: bool) -> f32;  // source: it was open when Review opened
```

- **Diff:** Myers' algorithm over words, single CJK characters, punctuation and spaces. Changes with only one or two
  non-letters between them are joined, but not across a line break. Texts with more than 1,500 edits go by line first and
  then 1,500 edits at a time (a long text with one typo per sentence is not "mostly rewritten"); from where less stays than
  changes, the rest is one replacement.
- **Editor:** a labelled `TextEdit` with an id from `EditorSession` and the version, so undo never crosses into another
  result or version. Esc and Cmd/Ctrl+Enter are taken first, as in Custom (`app/prompt.rs:710`). `KeyArming::execute` also
  disarms the five letters, judged by the logical key; the arming still follows the release by the physical one. If an input
  method keeps the release for itself, the letter is armed again after 2 s without a repeat.
- `blur_action` returns `Stay` while `editing` or the question is open; `floats_only_when_focused` includes it.

### 6.2 Memory

```rust
// src/memory/{mod,keys,store,index,handle,similar,segment,words,opposite,opposite_words,secret,learn,suggest,
//             suggest_words,choose,suspect,send}.rs
pub enum Kind { Whole, Sentence }
pub struct Entry { pub kind: Kind, pub corrected: bool, pub source: String, pub target: String, pub lang: Option<String>,
                   pub code: String, pub label: String, pub template: String, pub made_by: Recipient,
                   pub replaced: Vec<(String, String)>, pub from: Option<i64>,
                   pub created: i64, pub used: i64, pub sent: u32, pub sent_to: Option<String>, pub sent_at: Option<i64> }
pub struct Row<'a> { pub code: &'a str, pub label: &'a str, pub template: &'a str, pub to: &'a Recipient,
                     pub glossary: &'a GlossaryConfig }        // an action may not use the glossary
pub struct Recipient { pub connection: ConnectionId, pub key_mark: KeyMark }
pub enum KeyMark { Unknown, Known([u8; 16]) }                 // no PartialEq; `same()` is false if either is Unknown
pub enum MemoryError { InUse, Keychain(String), Unreadable, Newer, Full, File(String) }

pub trait KeyStore { read(id), write(id, key), delete(id) }   // the keychain; one key for each file
pub enum Opened { Off { stored: usize }, On(Memory) }
pub enum Event { Failed(MemoryError), Off { stored: usize }, AllDeleted, NoNewKey(MemoryError) }
type Notify = Box<dyn Fn(Event) + Send>;

impl Memory {
    // These wait for another process and for the keychain: never on the UI thread.
    pub fn open(path: &Path, keys: Arc<dyn KeyStore>, now: i64, notify: Notify) -> Result<Opened, MemoryError>;
    pub fn turn_on(…) -> Result<Self, MemoryError>;           // same arguments
    pub fn start_again(…) -> Result<Self, MemoryError>;       // deletes a file that can't be read, and its key
    pub fn delete_while_off(path: &Path, keys: &dyn KeyStore) -> Result<(), MemoryError>;
    // These don't wait: they change what is in memory, and a thread writes the file.
    pub fn find(&self, text: &str, rows: &[Row<'_>], glossary: &Glossary) -> Vec<Option<i64>>;   // the saved text
    pub fn sends(&self) -> bool;                              // the second switch
    pub fn set_sends(&self, on: bool);
    pub fn may_have_examples(&self, row: &Row<'_>) -> bool;   // at once, without the text
    pub fn may_send(&self, ids: &[i64], to: &Recipient) -> BTreeMap<i64, Arc<Entry>>;   // empty while the switch is off
    pub fn sent(&self, ids: &[i64], to: &str, now: i64);
    // Up to seconds for a long text, on `clipt9n-examples`; `wanted` stops it when the picker has another text.
    pub fn examples(&self, parts: &[&str], jobs: &[Job<'_>], wanted: impl Fn() -> bool) -> Vec<Vec<i64>>;
    pub fn get(&self, id: i64) -> Option<Arc<Entry>>;         // None if deleted meanwhile
    pub fn entries(&self) -> Vec<(i64, Arc<Entry>)>;          // latest first
    // ≤ 40 per copy; `again`: after Translate again; stores nothing if `deletions()` isn't `since` any more
    pub fn remember(&self, learned: Vec<Entry>, again: bool, now: i64, since: u64);
    pub fn deletions(&self) -> u64;                           // another number whenever the user deleted something
    pub fn used(&self, id: i64, now: i64);
    pub fn delete(&self, id: i64) -> Vec<(i64, Arc<Entry>)>;  // the text and its sentences
    pub fn restore(&self, deleted: Vec<(i64, Arc<Entry>)>);   // Undo: same ids
    pub fn delete_all(&self);
    pub fn turn_off(&self);
    pub fn mark(&self, api_key: &str) -> KeyMark;
    pub fn close(&self, limit: Duration) -> bool;             // on Quit
    pub fn terms(&self) -> Terms;                             // the entries as of now, for a thread
    pub fn dismiss(&self, suggestion: &Suggestion);
}
impl suggest::Terms { pub fn suggest(&self, glossary: &Glossary) -> Vec<Suggestion>; }   // can take seconds
pub struct Suggestion { pub lang: String, pub code: String, pub source: String, pub target: String,
                        pub instead: String, pub count: usize }
/// Pure: which entries go along. `similar` is found once per part, for all rows of the picker.
impl choose::Job<'_> {
    pub fn for_part(&self, similar: &Similar, context: usize, most: usize, get: impl Fn(i64) -> Option<&Entry>) -> Vec<i64>;
    pub fn for_text(&self, parts: &[Similar], get: impl Fn(i64) -> Option<&Entry>) -> Vec<i64>;   // what the user is told
}
pub fn suspect::is_suspicious(source: &str, reply: &str, examples: &[Example]) -> bool;
/// Asked before every request; checks switch, permission and that the entry still exists, and counts "sent".
/// `context` is the weight of the end of the previous part, which goes along too; `most`, what the job has left of its six.
pub trait ExampleSource: Send + Sync { fn for_part(&self, part: &str, context: usize, most: usize) -> Vec<Example>; }
pub enum MemoryState { Off { stored: usize }, Opening, On(Arc<Memory>), Paused(MemoryError) }  // in ClipApp
```

- **A change counts from the click on;** the thread that owns the file writes it afterwards, in the same order. So a
  deleted entry can't be used while the disk is slow, and the window never waits. If a change can't be written, the memory
  stops (`Event::Failed`, shown as paused with the reason and `Try again`): what the file holds is certain only when it is
  opened again. Nothing is found or stored until then.
- **What a copy teaches** takes up to 0.2 s and is worked out on a thread of its own (`clipt9n-learn`); quitting waits for it.
- **Undo keeps the ids,** so that `from` still links sentences to their text. With new ids, deleting the text again
  would leave its sentences behind, and they could still be sent.
- **Suggestions** are found on `clipt9n-suggest`, which has no hold on the file. Dismissed terms are one encrypted row; if it
  can't be read, they are suggested again.
- Entries are decrypted once into memory with an n-gram map; a sentence visits about 17,000 postings at 2,000 entries.
- **Sending:** `ChatRequest.earlier` becomes `&'a [(&'a str, &'a str)]`: examples, then the end of the previous part, then
  the text, as user and assistant turns. No template changes. `Job` gains `examples: Vec<i64>`. Only the picker path calls
  the builder `Translator::with_examples(&dyn ExampleSource)`; `run` keeps its signature. `memory/send.rs` is the
  `ExampleSource` of a job, `app/examples.rs` finds the marks and remembers which were on screen. If the provider itself waits
  out a rate limit, it sends the request it has: an entry deleted in those seconds still goes out with it.

### 6.3 File, lock, key

```sql
BEGIN EXCLUSIVE;  PRAGMA locking_mode = EXCLUSIVE;  COMMIT;        -- before anything is read
PRAGMA user_version = 1;  PRAGMA secure_delete = ON;
PRAGMA journal_mode = TRUNCATE;   -- the others keep the old pages while the lock is held
CREATE TABLE plain   (name TEXT PRIMARY KEY, value TEXT NOT NULL);       -- 'remember', 'send', 'id', 'old_id'
CREATE TABLE sealed  (name TEXT PRIMARY KEY, data BLOB NOT NULL, nonce BLOB NOT NULL); -- 'check', 'opened', 'dismissed'
CREATE TABLE entries (id INTEGER PRIMARY KEY AUTOINCREMENT, data BLOB NOT NULL, nonce BLOB NOT NULL);
```

`data` is the entry as JSON, padded to a multiple of 256 bytes, sealed with `history::crypto::encrypt`. Unknown fields are
ignored. A higher `user_version` is not opened.

**One copy at a time,** or a second clipt9n would go on using deleted entries. Tested with the bundled SQLite 3.54.1, Linux:

| First copy did | Second copy |
|---|---|
| only the `locking_mode` pragma | **gets in**: the pragma takes no lock by itself |
| pragma and a read, or `journal_mode` | can't write, but **can still read** |
| pragma, then `BEGIN EXCLUSIVE; COMMIT` | locked out, for reading too. But two that start at once can block each other: an attempt that failed keeps its shared lock |
| `BEGIN EXCLUSIVE`, pragma, `COMMIT` | locked out, and of two that start at once one gets in |
| the last one, then `kill -9`, also in the middle of a write | gets in after 1–2 ms; the half-written transaction is rolled back, committed rows are there |

The lock belongs to the process (`fcntl`, on Windows `LockFileEx`), so it can't outlive a crash. Exception: on macOS network
drives without file locks SQLite uses a lock file; a crash there leaves the memory paused.

| Topic | Decision |
|---|---|
| Location | `memory.db` next to `history.db`, made with `platform::make_private` before SQLite opens it, so that the journal is private from the beginning |
| Key | 32 random bytes, keychain service `clipboard-translator`, account `memory-key-<id>`; `id` is random and in `plain`. So `--config` folders never share a key |
| Start | on a background thread, also for reading `remember`, because rusqlite waits up to 5 s for a lock by default (here: 3 s). `remember = 0` or no file: closed again, the keychain is not touched. Until it is open, no marks |
| Turning on | key first, read back (macOS can drop it silently), then the file with its tables, then `check`, `id` and `remember = 1` in one transaction. The keychain may have waited for the user: if another copy has made a file with a key by then, that one is opened and the new key deleted |
| Writing | one transaction per copy, in the background, after the clipboard write |
| Pruning | on opening and writing: unused for 12 months, then over 2,000: least recently used, confirmed first. "Now" is at most the opening before this one (`opened`), so one start with a wrong clock deletes nothing; after a long absence old entries go at the second start. The time of the last use never goes back |
| `Delete all` | **the rows first,** in one transaction that also notes the old key in `old_id`; `VACUUM`; only then the keychain, which may ask the user: delete the old key (again at the next opening if that failed), new id and key. Ending the app in between leaves an empty file that is on and gets its key at the next start. A backup can then only be read if it also contains the old keychain. If the keychain gives no new key, everything is deleted all the same and the memory is off |
| `Delete all and start again` | new id and key; if the damaged file is still the same one (ids in it), delete its key and make a new file. Without a keychain nothing is deleted |
| Damaged entry | removed on opening: nobody could see or delete it. The user isn't told, only the log has their number. What can be decrypted but not understood is of a later version and stays |
| Disk full | deleting and turning off still work: without room for a journal they are done with one in memory. Tried on a full 400 KB disk |
| Known leftovers | a crash between making a key and using it leaves an unused key in the keychain. If two copies start again over the same damaged file within milliseconds, the first one's new file can be lost |

## 7. Tokens

3.1 Latin characters per token, claude-haiku-5-5 at $0.10 / $0.50 per million.

| Case | Today, in / out | With this plan | Cost |
|---|---|---|---|
| Default, memory on or off | 172 / 36 (100 characters) | **identical** | 0 |
| Same text or message again | 172 / 36 | **0 / 0** | – 100 % |
| Examples on, nothing similar | 172 / 36 | identical | 0 |
| Examples on, one example (75 + 85 characters) | 172 / 36 | 232 / 36 | + 17 % |
| Second request, about 1 in 8 of those | – | + 172 / 36 | + 12 % on average |
| 100 characters, at the limit | 172 / 36 | 265 / 36 | + 27 % |
| 40,000 characters, 6 examples | 17,200 / 14,500 | 17,713 / 14,500 | + 0.6 % |
| `Shorter` / `More formal`, 400 characters | – | ≈ 230 / 70, 225 / 140 | under $0.0001, only on a key press |

## 8. Compatibility and downgrade

| | |
|---|---|
| config.toml, glossary.toml, templates, actions.toml, history.db | unchanged. The switches live in `memory.db`, because a new config key would stop 0.2.0 from starting (`deny_unknown_fields`) |
| state.toml | one scalar `memory_question`; 0.2.0 ignores it and drops it, then the question may come once more |
| Downgrade | 0.2.0 ignores `memory.db` and its key and sends nothing. After upgrading again everything is as before |
| Providers | extra user/assistant turns work with all profiles |
| Platforms | no `#[cfg]` outside `src/platform/`. Linux without a Secret Service: memory can't be turned on |
| Dependencies, existing tests | none added; no assertion changes, only new fields in literals |

## 9. Decisions and rejected alternatives

| Decision | Rejected | Why |
|---|---|---|
| Only corrections as examples | confirmed ones too | they hold what the model writes anyway |
| Own file, index in memory | History; FTS5 | History has unreviewed results; FTS5 stores words in clear text |
| Word table for opposites | a higher threshold | at 0.75, 29 of 41 opposites still passed and a third of the useful variants were lost |
| No export of the memory | `Copy all` | it would land in clipboard managers and synced clipboards |

## 10. Steps

**Order:** A1–A5 and A7 start once your-own-actions is on main. A6 needs checked-translations. Part B comes after that.

Each step compiles, lints and passes on its own. *Checked* = types needed from checked-translations.

**Part A**

| | Step | Checked |
|---|---|---|
| A1 | `diff.rs`, its test texts beside it; the corpora of 11 come with B1 | **none** |
| A2 | `Draft` with versions, Edit, letters, arming, blur, History gets the copied text | **none** |
| A3 | `Changes` | **none** |
| A4 | Refinements as Custom jobs, `retry_of`, size question, glossary terms | **none** |
| A5 | `wanted_height`, giving way, the height test | **none**; `ResultModel.check` is one more banner text |
| A6 | Checks after edits and refinements; `Version` keeps findings; `html` stays with the first result | `Finding`, `Issue`, `Scope`, `check()`, `Translated.findings` |
| A7 | README, CHANGELOG, TESTING.md. **Release** | none |

**Part B**

| | Step | Checked |
|---|---|---|
| B1 | `similar`, `segment`, `opposite`, `secret`, `learn`, `suggest`, corpora; unused | `split::weight()` and its sentence rule |
| B2 | `store`, keychain functions, lock, `MemoryState` | none |
| B3 | Memory window with the first switch, tray, Settings line, History texts | none |
| B4 | Review: question, `Remember`, storing with key mark; `Saved` in the picker | `Finding`, `check()` |
| B5 | Glossary suggestions | none |
| B6 | `earlier` as a slice; the rules of 5.5; `tests/examples_benefit.rs`. **The user runs it** | `ChatRequest.earlier` |
| B7 | Unless B6 failed: second switch, an `ExampleSource` on the memory, marks | `Translator::run` with its second attempt, `ChatRequest.earlier` |
| B8 | README, CHANGELOG, TESTING.md: what is there without sending comes right after B5. With B7 the figures of 5.7 and the sentence that other services were not measured | none |

After B5 the memory can ship without sending.

## 11. Tests

**Corpora** (`tests/corpora/memory/*.toml`, own texts; the treebanks stay out because of their licences)
- The trials above; `opposite` also with the pairs it misses, so a change shows; long German words are no key.
- `learn`: every row of 5.1 and of "never enters"; confirmation after a correction; `Translate again` drops old sentences.
- Choice: "Der Mieter ist verpflichtet, …" and its opposite; ties; B ticked or not; **same `ConnectionId`, other key**;
  two unknown marks; no key.
- `diff`: joining the parts gives both texts back (property test); `spoken`; 100,000 characters.

**Store:** the file contains no stored word or address (byte search, journal too); wrong or missing key; damaged row;
**delete → Undo → delete leaves no sentence of the text**; newer version; crash points of turning on and `Delete all`; a
second process gets `InUse`, and gets in after the first is killed; two folders, `Delete all` in one.

**Requests (wiremock, all profiles):** `earlier` empty → body byte-identical to before; order of turns; suspicious → one
second request without examples, whose reply is used; if that fails → Problem with Retry, nothing copied; inline, shortcut
and command line never send any.

**App flow:** copy after editing → clipboard, History and memory agree; edited, Later, copied from the held list; blur.
**Ctrl/Cmd+S, E, F and B and Shift+S after editing do nothing;** a held E, and a held S on Dvorak; B twice, and an edit of an
older version, lose no text; refine: success, Cancel, failure. **No copy is stored without a tick on screen,** also on small
windows. **Held problem, then `Forget`, `Delete all`, switch off or new key → Retry sends no example, and the line says so
before.** Deleting during a long job → the next part has none. `Saved` sends nothing and respects a newer clipboard.

**kittest:** names, roles, states; the height test of 2.4; Cmd+C in Changes copies nothing; picker with marks at 480 pt;
memory window by keyboard only; screenshots.

**By hand:** Japanese and Chinese input in the editor; VoiceOver and NVDA on Changes; two copies on macOS and Windows.

## 12. Risks

| Risk | Answer |
|---|---|
| Examples don't help, or an antonym misleads the model | off by default; measured first (5.7); `Show` · `Forget` |
| Personal data in ordinary sentences | visible tick, encrypted, deletable; the README says that the secret rules are heuristics and can't recognise health or salary data |
