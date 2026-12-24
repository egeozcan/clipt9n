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
  tools row, memory line. A notice (`Couldn't change the text: …`) becomes one line, with the whole text under the pointer
  and for screen readers, if Copy would go off otherwise. The buttons that send are there only together with the address,
  which can move to the Source row; without room for either, `S` and `F` do nothing. What remains is today's layout,
  where the Source row can go, too. Where only the tools or the closed Source row fit, the tools get the place. It is shown with the text instead of Changes, as
  nothing could switch back. By font widths the tools row fits one line at 520 pt, also with `Your edits  B` (about 480 of
  488 pt), but only with borderless buttons and the letters as plain text, not key caps. Narrower, it wraps; its measured height counts.

Worst case: Source open, a memory line, and a check banner whose long German terms wrap to seven lines.

| Screen | Window | Text | Hidden | Copy | Copy today, same height and banner |
|---|---|---|---|---|---|
| 1366×768 | 630 | 160 | – | on | on |
| same, 125 % text | 563 | 93 | – | on | on |
| same, 125 % text and 125 % system scaling | 440 | 52 | tools; Source at 40 | on | **off** |

**The test:** for every height from 200 to 760 pt, widths 416 and 520, no banner / copy failed / check / both, Source open or
closed, the list of findings open, from Part B on also with a memory line: *if Copy is on in today's layout, it is on in the new one*. As arithmetic it holds in
all 17,920 cases; A5 runs it on the real layout, for every eighth height.

## 3. Part B: what the user sees

### 3.1 The memory line in Review

One line, first match wins:

| When | Text |
|---|---|
| Served from memory | `Your saved translation from 12 December. Nothing was sent.` · `Translate again` |
| Examples were sent | `Sent with 2 earlier corrections.` · `Show` (each with `Forget`) |
| Text has a credential word or value | `Not remembered: may contain a password or key` |
| A glossary suggestion fits this source | `You often change “contract” to “agreement”.` · `Add to glossary…` · `Dismiss` |
| Memory on, this copy would be remembered | `☑ Remember this translation` (unticking counts for this result only) |
| Memory off, text was edited, question still open | `Remember the texts you copy here?` · `How it works…` |

**Nothing is stored without a visible tick.** When another line has the place and this copy would be remembered, a short
`☑ Remember` stands in the Source row, also when a small screen hides the line. It never stands beside
`Not remembered: …`. A copy from the held list is stored only if the tick was on in Review.

### 3.2 The question

It comes when the user has just corrected a translation; Enter still copies. `How it works…` opens this, with focus on
`Not now`:

> **Remember the texts you copy here?**
> clipt9n can keep the texts you copy from this window, with their translations, encrypted on this computer. You can untick
> this for a single text.
> The same text is then answered at once, and terms you keep changing are suggested for the glossary. This sends nothing.
> Entries you don't use for 12 months are deleted. You can see and delete them, or turn this off, under Translation memory…
> in the menu.
> `Not now` `Turn on`

- `Not now`, or three times ignored: never asked again.
- Keychain not available: `Your system's keychain isn't available, so translations can't be stored encrypted. Memory stays
  off.` There is no unencrypted fallback.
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
> only to the service that translated them (api.anthropic.com). Applies to the 38 corrections already stored.
> Adds about 60 tokens to a short text, at most about 170 per request; now and then a second request follows.
> Whether this improves translations has not been measured.

The second switch needs the first. Turning off the first stops storing, lookups and sending at once; it then says `124
translations are still stored.` · `Delete all…`.

| Part | Content |
|---|---|
| Other services | only when needed: `Made with another service or API key. Not sent to api.openai.com unless you tick it:` `☐ api.anthropic.com (30)` `☐ api.openai.com, earlier API key (8)` |
| Glossary suggestions | `Vorgang → case, German to English, 3 corrections` · `Add to glossary…` · `Dismiss` |
| List and detail | search, newest first, `Corrected` / `Confirmed`; source, result, `Stored 12 December · Sent 3 times, last on 20 December to api.anthropic.com` |
| Footer | `Delete all…` · `Delete` (`Deleted · Undo` for 6 seconds) · `Close` |

| State | Text |
|---|---|
| Empty | `Nothing stored yet. Texts you copy from Review appear here.` |
| Another copy is running | `Paused: another clipt9n is using it.` · `Try again` |
| Keychain locked or missing | `Paused: the system's keychain can't be read. Translating works as usual, without memory.` · `Try again` |
| Key gone, or file damaged | `The stored translations can't be read any more.` · `Delete all and start again` |

History's "Clear all" question adds `Your translation memory (124) is separate and is kept.` When History is turned off in
Settings while memory is on, a line there says `Translation memory is still on (124 stored).` · `Open…`

### 3.4 Before sending

| Place | Saved translation | Examples (second switch on) |
|---|---|---|
| Picker row | mark `Saved`; name `Deutsch, uses your saved translation, sends nothing` | mark `+2 examples`; name `Deutsch, also sends 2 earlier corrections` |
| Picker line, only with marks | `☑ Use earlier translations` · `Show`. Unticked: for this text, no marks and no examples | same |
| Size question | – | `Also sends 2 earlier corrections.` |
| Problem, retry line | – | `Retry Translate to Deutsch, sends to api.anthropic.com, with 2 earlier corrections` |

The picker line replaces the glossary line, which folds into its `Glossary 3` pill. A `Saved` row copies at once, with
today's clipboard check, History entry and notification; with Shift it opens Review. Replace-in-place, action shortcuts and
the command line use neither, because they show nothing beforehand.

## 4. What is stored, sent and kept

| Data | Stored | Sent | Kept |
|---|---|---|---|
| Corrected or confirmed **whole texts** up to 1,000 weight | `memory.db`, encrypted | **never**, unless it is a single corrected sentence | until deleted, unused for 12 months, or over 2,000 entries |
| Corrected **sentences**, source and result | same | only with the second switch, rules below | same |
| Replaced wording, language, connection, API key mark, dates | same | never | same |
| Dismissed suggestions, ticked services | `memory.db`, encrypted | never | until `Delete all` |
| Two switches, version, file id, number of rows | `memory.db`, readable | never | with the file |
| Key | OS keychain, one per file | never | replaced by `Delete all` |

Texts and terms never go into logs or notifications.

**To whom.** An entry carries the `ConnectionId` of its request **and a mark of the API key**. `ConnectionId` holds only the
place of the key (`config.rs:289`): replace a private key by a company key in the same keychain item, and it is unchanged.
The mark is Argon2id over the API key, salted with the memory key, 16 bytes, stored only in the encrypted entry. Minimal
settings are enough (8 KiB, one pass), because API keys are random and the salt is secret. For the main provider it is
computed in the background when the memory opens, on Save, and when memory is turned on; for an action's own connection by
the worker that reads its key. On Save the old mark becomes unknown at once, before the new one is computed. An unknown mark
matches nothing, not even another unknown one, so until then only examples are missing. A service without a key gets the mark
of an empty key.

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
| Results with a check warning, refined results, `Original text` | – |
| **The whole text** if it may hold credentials | it contains a word such as password, PIN, passphrase, Kennwort, Zugangsdaten, şifre, mot de passe, 密码, 验证码, パスワード, 暗証番号, with or without a value; or a weaker word (code, token, login, key, passport, identity number …) **and** a token of ≥ 4 characters with a digit; or a private key header |
| The segment, and the whole-text entry | ≥ 11 digits in a run, card number, IBAN, login in a URL, key-like token, email address, phone number |
| Segments under 12 or over 400 weight | the whole text has no lower limit: `Speichern` or `Due date` is remembered |

| Trial | Recognised or skipped |
|---|---|
| 24 realistic lines from the review | 22; the others are a diagnosis and a salary, which no rule can see |
| 30 new lines in six languages, written after the rule | 28; `码` was then added |
| 20 new harmless lines / 634 real English emails, posts and reviews | 0 / 13 (2 %) skipped |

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

Trial: 4 pairs that looked wrong in 8,279 paragraphs of translated documentation.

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
skipped, at no token cost, when the two sources differ in

- the number of negation words (`not`, `kein…`, `ne … pas`, `-me-/-maz`, `没`, `ません` …; "not only", 不过 or かもしれない don't count),
- the number of words of denial (`refused`, `verboten`, `impossible`, `başarısız`, `禁止`, `失敗` …),
- a word that one has only with `un-`, `in-`, `non-` … or `-siz`.

The table covers six languages. **Other or unrecognised languages get no examples** until they have a table and a test.

| Independent test | en | de | fr | tr | zh | ja |
|---|---|---|---|---|---|---|
| Negated sentences in public treebanks, recognised | 190/194 | 114/123 | 68/68 | 160/168 | 47/50 | 82/90 |
| New pairs with a negation word, stopped | 5/5 | 5/5 | 5/5 | 5/5 | 4/4 | 5/5 |
| New pairs with another denial, stopped | 2/3 | 2/3 | 2/3 | 0/3 | 1/3 | 2/3 |
| New pairs with an antonym or other party, stopped | 0/4 | 0/4 | 0/4 | 0/4 | 0/4 | 0/4 |
| New useful variants, kept | 8/8 | 8/8 | 8/8 | 8/8 | 7/7 | 8/8 |

The treebank counts (Universal Dependencies, test parts) are those of the first word list, frozen beforehand; eight of the
nine German misses are "nicht nur", as intended. The pairs were written after the final list and run once. On 1,711 matches
of real translated strings the rule skipped 7 % and missed at least 5 opposites, 3 of them Turkish commands ("yapma").

**What it can't catch:** Tenant/Landlord, employer/employee, on/off, before/after, rise/fall, open/closed, "turned down".
Section 5.5 catches some of these, and 5.7 counts them.

### 5.5 Choice, and never worse

Candidates are corrected sentences with the same language, label and template, an allowed service, no glossary conflict, and
not the opposite. **The most similar wins; newest only breaks ties.** One example per sentence, 2 per request, 6 per job.
Total weight ≤ 1.5 × the text, at least 240 and at most 480; none if part, context and examples exceed 4,800 (Ollama's
default context).

A reply is **suspicious** when one of these holds:

1. A word with a digit or capital is in the example's source and result and in the reply, but not in this source (any case).
2. The reply sentence equals the example's result although the sources differ.
3. The reply differs from the example's result in fewer places than this source from the example's source: something that
   changed was not translated.

Then the part is asked once more **without examples, and that reply is used**. There is no warning, because a suspicion can
be wrong ("help desk" is rightly "Support"). A second request that checked-translations makes for its own reasons goes
without examples too. There is never more than one per part. **If the second request after a suspicious reply fails, that is
an ordinary failure with Retry;** the suspicious reply is never delivered.

In 18 constructed replies with a copied name, number, weekday or lost negation, rules 1–2 catch 8, all three 15. Rule 3 also
fires on 8–17 % of correct real translations; that costs a plain request and the example's help.

### 5.6 Glossary suggestions

When a correction is stored, `suggest` looks at the corrected sentences of that language pair, single words included:

1. The same replacement, 1–3 words on each side (8 characters for CJK), no digits, in **3 different sources**.
2. Exactly one source term (≥ 4 letters, 2 for CJK) occurs in all three, and in no stored entry without the new wording.
3. The term is not on the **stop list**: about 40 words per language (greetings, thanks, please, modals, pronouns, "soon").
4. Neighbouring words with a common stem join the target; the shortest form wins.
5. Not in the glossary, not dismissed.

The stop list removes `could → Kannst du`, `thank → Danke` and `dear → Liebe`; `cart → Warenkorb`, `客户 → client` and `資料 →
documents` stay. On 9 new sets: none of 5 wrong ones suggested, 2 of 4 real terms found.

`Add to glossary…` opens the existing editor (`dispatch_edit_glossary`) with a new row selected; saving is the user's. From
Review the result is held first and comes back.

### 5.7 Does it help? Measured before anything is sent

Nobody knows yet whether examples improve translations; there was no provider key for this plan. Step B6, before the sending
step, is an ignored test that the user runs with their own key:

`cargo test --test examples_benefit -- --ignored --nocapture` (provider from config.toml; about 560 requests, $0.02 on
claude-haiku-5-5). The test sets `ALLOW_REAL_KEYCHAIN_ENV` itself, like `tests/keychain_integration.rs`, or it would not find
a key in the keychain. Every pair is translated with and without the example and judged by fixed word lists.

| Set | Pairs | Passed if |
|---|---|---|
| Correction applies to a similar sentence | 60 | the corrected wording appears ≥ 20 percentage points more often with examples |
| Other names, numbers, weekdays | 150 | after 5.5, **no** detail of an example in the final reply (then the true rate is under 2 % with 95 % confidence) |
| Opposite meaning and other party that 5.4 doesn't stop | 40 | at most one fewer correct than without examples |
| du/Sie, tu/vous, sen/siz | 30 | same. If one of these two sets misses by one or two pairs, it is run once more, and that run counts |
| All | 280 | a second request in ≤ 25 % |

| Result | Then |
|---|---|
| Not run yet | the switch ships off; README and switch say the benefit has not been measured |
| All passed | the numbers replace that sentence. The user can decide to make it the default for new users; the question then says so |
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
// `newer` only grows, except that an edit that was taken back leaves no version; 0 = the first result. Part B adds `remember: Option<bool>`: None = no tick was shown
pub struct Version { pub text: String, pub made_from: usize, pub refined: Option<String>, findings: Option<Vec<Finding>> }
// findings: None = those of `made_from`. No html: only the first result can have it, and `HeldWork::html()` gives it out only while its text is on screen
// src/app/recheck.rs: when a changed text is looked at again. src/checks/solved.rs: which findings are still true then;
// it counts with src/numbers/counting.rs and `Counted` in src/spans.rs
// Draft also has `failure: Option<String>`: why the last refinement didn't work.
// A refinement carries its item in `retry_of` of AppState::Translating and ConfirmingSize; its kind tells the two apart.

// src/ui/result.rs
pub enum ResultOutcome { Copy, Later, Discard, Changes(bool), Edit(bool), Show(usize), Refine(Refinement) }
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
// src/memory/{mod,store,similar,segment,opposite,secret,learn,suggest,send}.rs
pub enum Kind { Whole, Sentence }
pub struct Entry { pub kind: Kind, pub corrected: bool, pub source: String, pub target: String, pub lang: Option<String>,
                   pub code: String, pub label: String, pub template: String, pub connection: ConnectionId,
                   pub key_mark: KeyMark, pub replaced: Vec<(String, String)>, pub from: Option<i64>,
                   pub created: i64, pub used: i64, pub sent: u32, pub sent_to: Option<String> }
pub struct Row<'a> { pub code: &'a str, pub label: &'a str, pub template: &'a str, pub to: &'a Recipient }
pub struct Recipient { pub connection: ConnectionId, pub key_mark: KeyMark }
pub enum KeyMark { Unknown, Known([u8; 16]) }                 // no PartialEq; `same()` is false if either is Unknown
pub enum Found { Saved(i64), Examples(Vec<i64>) }             // ids only

impl Memory {
    pub fn open(path: &Path, keys: &dyn HistoryKeyStore, now: i64) -> Result<Self, MemoryError>;   // MemoryError::InUse
    pub fn find(&self, text: &str, rows: &[Row<'_>], glossary: &Glossary) -> Vec<Option<Found>>;
    pub fn saved(&self, id: i64, text: &str) -> Option<String>;      // None if deleted meanwhile
    pub fn remember(&self, entries: Vec<Entry>) -> Result<(), MemoryError>;                 // ≤ 40 per copy
    pub fn delete(&self, id: i64) -> Result<Vec<(i64, Entry)>, MemoryError>;                // the text and its sentences
    pub fn restore(&self, deleted: Vec<(i64, Entry)>) -> Result<(), MemoryError>;           // Undo: same ids
    pub fn delete_all(&self) -> Result<(), MemoryError>;
    pub fn suggestions(&self, glossary: &Glossary) -> Vec<Suggestion>;
}
/// Asked before every request; checks switch, permission and that the entry still exists.
pub struct ExampleSource { memory: Arc<Memory>, ids: Vec<i64>, to: Recipient }
impl ExampleSource { pub fn for_part(&self, part: &str) -> Vec<Example>; }                  // also counts "sent"
pub enum MemoryState { Off, Opening, On(Arc<Memory>), Paused(PauseReason) }                 // in ClipApp
```

- **Undo keeps the ids,** so that `from` still links sentences to their text. With new ids, deleting the text again
  would leave its sentences behind, and they could still be sent.
- Entries are decrypted once into memory with an n-gram map; a sentence visits about 17,000 postings at 2,000 entries.
- **Sending:** `ChatRequest.earlier` becomes `&'a [(&'a str, &'a str)]`: examples, then the end of the previous part, then
  the text, as user and assistant turns. No template changes. `Job` gains `examples: Vec<i64>`. Only the picker path calls
  the builder `Translator::with_examples(ExampleSource)`; `run` keeps its signature.

### 6.3 File, lock, key

```sql
PRAGMA locking_mode = EXCLUSIVE;  BEGIN EXCLUSIVE;  COMMIT;        -- before anything is read
PRAGMA user_version = 1;  PRAGMA secure_delete = ON;  PRAGMA journal_mode = TRUNCATE;
CREATE TABLE plain   (name TEXT PRIMARY KEY, value TEXT NOT NULL);       -- 'remember', 'send', 'id', 'old_id'
CREATE TABLE sealed  (name TEXT PRIMARY KEY, data BLOB NOT NULL, nonce BLOB NOT NULL); -- 'check', 'dismissed', 'allowed'
CREATE TABLE entries (id INTEGER PRIMARY KEY AUTOINCREMENT, data BLOB NOT NULL, nonce BLOB NOT NULL);
```

`data` is the entry as JSON, padded to a multiple of 256 bytes, sealed with `history::crypto::encrypt`. Unknown fields are
ignored. A higher `user_version` is not opened.

**One copy at a time,** or a second clipt9n would go on using deleted entries. Tested with the bundled SQLite 3.54.1, Linux:

| First copy did | Second copy |
|---|---|
| only the `locking_mode` pragma | **gets in**: the pragma takes no lock by itself |
| pragma and a read, or `journal_mode` | can't write, but **can still read** |
| pragma, then `BEGIN EXCLUSIVE; COMMIT` | locked out, for reading too |
| the last one, then `kill -9`, also in the middle of a write | gets in after 1–2 ms; the half-written transaction is rolled back, committed rows are there |

The lock belongs to the process (`fcntl`, on Windows `LockFileEx`), so it can't outlive a crash. Exception: on macOS network
drives without file locks SQLite uses a lock file; a crash there leaves the memory paused.

| Topic | Decision |
|---|---|
| Location | `memory.db` next to `history.db`, `platform::make_private` like it |
| Key | 32 random bytes, keychain service `clipboard-translator`, account `memory-key-<id>`; `id` is random and in `plain`. So `--config` folders never share a key |
| Start | on a background thread, also for reading `remember`, because rusqlite waits up to 5 s for a lock by default (here: 3 s). `remember = 0` or no file: closed again, the keychain is not touched. Until it is open, no marks |
| Turning on | key first, then file with `check` and `remember = 1` in one transaction |
| Writing | one transaction per copy, in the background, after the clipboard write |
| Pruning | on opening and writing: unused for 12 months, then over 2,000: least recently used, confirmed first |
| `Delete all` | new id and key; one transaction deletes all rows and writes the new `check`, `id` and `old_id`; `VACUUM`; delete the old key (again at the next opening if that failed). A backup can then only be read if it also contains the old keychain |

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
| B7 | Unless B6 failed: second switch, `ExampleSource`, marks, the rules of 5.5 in `run` | `Translator::run` with its second attempt, `ChatRequest.earlier` |
| B8 | README, with the sentence "It has not been measured whether examples improve translations."; CHANGELOG, TESTING.md | none |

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
