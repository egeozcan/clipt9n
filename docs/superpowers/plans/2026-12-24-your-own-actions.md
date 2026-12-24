# Your own actions

Date: 2026-12-24. Status: approved.

## 1. Goal

The picker's fixed eight rows become a list the user controls. An action has a name, something it does (translate, fix
grammar, rewrite, the user's own instruction), and optionally its own provider and model, an output (copy, open in
Review, replace the selection) and a global shortcut.

- After upgrading nothing looks or behaves differently, and **no file is written** until the user saves a change to the
  list.
- Hotkey, digit, done stays: same digits, same request bytes, same number of keystrokes.
- With more than nine actions, any action is a few letters and Enter away.
- 0.2.0 can use the same folder before, during and after.

**Non-goals.** Replacing from the picker. Folders, icons, chained actions, import, export. Several action connections to
one provider type. Remembering typed Custom instructions. Refining a result in Review.

This plan builds on [checked-translations](2026-12-24-checked-translations.md) and
[native-selection](2026-12-24-native-selection.md). §3.8 lists every point of contact.

## 2. What the user sees

### 2.1 The picker

| Actions | Layout | Digits | Letters |
|---|---|---|---|
| 1–9 | as today, one row per action | `1`–`9` run rows 1–9 | do nothing, as today |
| 10–12 | above the list: the field **Find an action** and one line below it | first nine rows | go to the field |
| 13 and more (tested with 40) | same height as 12 rows; the list scrolls | first nine rows | go to the field |

- **New actions are added at the end**, so adding one never changes a digit. Only moving or deleting does.
- Runs of translate and other actions have headers (`Translate to`, `Transform`), as today; an order with more than
  three runs has none.
- Focus starts on the last used action, as today, so hotkey, Enter repeats it.
- **The line below the field** has a fixed height. It says `14 actions`, or `2 matches` while searching. If the last
  used action is below row 9, the line is that action instead: a button marked `↵`, with the focus. It is repeated
  there, not moved. All rows have one height, so rows 1–9 are always at the same place for the mouse.
- The window grows with the list, up to about 740 px; on a short display the existing compression levels apply first.
  X11 names one work area for all displays together (`_NET_WORKAREA`); each display is cut to it, and counts as a whole
  if that leaves nothing or none is named. It is asked for each time the window is shown, for Settings and the other
  windows too: their Save row would otherwise be behind a panel. Because an X11 window manager places a window
  when it is shown, the window is fitted once more for two seconds after that, until the mouse is pressed in it. On
  Wayland, which says no position, only the size is fitted.
  Its size doesn't change while filtering.

**Finding an action** (more than nine only)

| State | List | Enter | Digit | Esc | Announced |
|---|---|---|---|---|---|
| Just opened | all | runs the focused row | runs that row | closes | the focused row |
| Typed `kun` | matches only, best first, renumbered from 1 | runs the first match (marked `↵`) | runs that match | clears the text; the focus returns to the row it had on opening | `2 actions. First: Kundenmail DE` |
| Nothing matches | `No action matches "xyz"` | nothing | nothing | as above | the same sentence |

Erasing the text does the same as Esc. The footer names what Enter does at the moment: `sends focused` on a row, `runs
the first` in the field.

One case needs a second Enter. The new window gets the keyboard only after it is drawn: 50 to 120 ms after the shortcut
was let go, but 170 to 280 ms at the first opening. What is typed in between is lost: of `re` the search gets `e`, and its first
match may be another action with another provider. So if the focus came more than 120 ms after the shortcut (counted
from its release if that came first; if it came after the focus, nothing is lost) and the first letter within 250 ms of
the focus, Enter only selects the first match, the footer says `selects the first`, and the next Enter runs it
(`late_focus.rs`). A slow later opening counts too: at 130 ms, `t` of `tr` was lost and the first match for `r` ran.

If every letter is lost, nothing was searched, and Enter would run the row that has the focus. So after such a late focus,
Enter or Space on a row does nothing within 250 ms of the focus. The row stays selected and the next Enter runs it. This
means that the first opening after a start may need a second Enter if the first one comes within about half a second, also
from someone who typed nothing: the window can't tell the two apart, and a wrong action may send the text to another
provider. Digits and clicks always run at once. In every other case one Enter does it, as in the table.

After an Enter that only selected a row, the footer says `Enter again to run` until the next key or click, and screen
readers announce `Press Enter again to run.`

All this is only for lists with the search field. In one of nine actions or fewer nobody types letters, and the shortcut plus
Enter is the fastest way to repeat the last action: Enter always runs the focused row at once, as before.

Nothing runs without Enter, a digit or a click, not even a single remaining match. Matching ignores case and accents and
looks at name and language code: start of name, start of a word, anywhere. `↓` moves into the list. `Cmd/Ctrl+F` focuses
the field too, for input methods that compose text. If the letter of the picker's shortcut is still held down, it
doesn't type.

On Czech, Slovak, French, Belgian and Lithuanian keyboards the digit row writes letters. So while the field has text or
the focus, what the key *writes* decides:

| Digit-row key writes | While searching | Otherwise (as today) |
|---|---|---|
| a digit, also on the keypad | runs that match | runs that row |
| a letter (`é`, `č`, `Ą`) | types | runs that row |
| another character without Shift (`-` on AZERTY) | types | runs that row |
| another character with Shift (`!` on a US keyboard) | runs that match, opens Review | runs that row, opens Review |

Shift means Review everywhere, so on these keyboards the second match is `↓` Enter, the keypad, or Shift+`2` with
Review. A search that would start with such a letter starts without its accent.

| To run | Keys after the picker hotkey |
|---|---|
| Rows 1–9 | 1 |
| Last used | 1 (Enter) |
| Any other of 40 | usually 1–3 letters + Enter |
| An action with its own shortcut | 0; the picker isn't opened |

**A row** shows digit, name, `Review` if it opens there, language code, `Last used`, and `→ api.openai.com` if it sends
somewhere else. When space is short, code, then `Review`, then `Last used` disappear, then the name is cut. The
destination never disappears; a long one is shortened in the middle, with the full address in the tooltip and the
accessible name. If any row differs, the header reads `Sends to api.anthropic.com, or where marked →`.

| Row | Accessible name (role button, digit as keyboard shortcut) |
|---|---|
| Standard, unchanged | `English`, exactly as today |
| Other destination | `Fix grammar, sends to api.openai.com` |
| Opens Review | `Bullet points, opens Review` |
| Can't run | `Kundenmail DE, not available` (disabled) |

The hint line is today's for the standard list; otherwise its numbers follow the list, with `Type to find` above nine
actions. A row that can't run keeps its place and digit; choosing it sends nothing and shows why: `Kundenmail DE can't
run: Gemini isn't set up. Open Settings, Actions.`

### 2.2 Where the result goes

| Output | Picked in the picker | Its own shortcut |
|---|---|---|
| Copy (default) | copied, window closes, as today | reads the selection, works in the background, copies, notifies |
| Open in Review | Review opens | progress window, then Review |
| Replace the selection | **copied** | replaced where native-selection's rules allow it, otherwise copied or held with its notification |

Why the picker copies: its text usually comes from the clipboard, so there is no selection to replace; and once it is
open, the focus is in clipt9n, while native-selection writes only where the focus is still in the original place. Help
text: `Replaces the selection when you use the shortcut. From the picker, the result is copied.`

**Replace the selection** can be chosen only if the action has a shortcut; otherwise it is disabled with `Needs a
shortcut`. Removing the shortcut sets the result back to Copy, announced as `Result is now Copy`. A file that says
`replace` without a usable shortcut copies.

An action that asks for its instruction (Custom… and `does = "ask"`) can't replace: its window takes the focus from
the selection. The choice is disabled with `Needs a saved instruction`. The window's title is the action's name. A file that says `replace` for one copies, and
its row says so: `Its result is copied. Only an action with a saved instruction can replace the selection.`

Shift and "Review before copying" still force Review in the picker. Results flagged by the checks go to Review or Held
work, whatever the output says.

**Own shortcut, other cases**

| Case | What happens |
|---|---|
| Nothing selected, protected field, keys still held | Notification `No selected text read` with the reason. The clipboard is never used instead. The shortcut can be tried again at once. |
| Only the last highlighted text is known (X11, native-selection §5.4) | The picker opens with that text, labelled `Last highlighted text`, and the focus on this action. Nothing is sent unseen. |
| The text may be only the line of the caret: the app says that nothing is selected, or did not announce this text (native-selection §5.4) | The same, labelled `Maybe nothing is selected`. Where nothing is known about the selection (Windows browsers and editors), the text is sent; the README says so. |
| Selection over `[ui] confirm_size_threshold` | Straight to the size question for this action, with its destination. For Replace its result line is native-selection's: `The selection stays as it is. The result is copied to your clipboard`. |
| A request is running | Its progress window is shown. Nothing new is sent. |
| Another clipt9n window is open | It comes to the front. Nothing is sent. |
| Pressed again within 500 ms of sending | Ignored |
| A shortcut on the C or V key arrives while clipt9n presses Ctrl+C or Ctrl+V itself, or up to 300 ms later | Ignored: it may be our own keystroke (native-selection §5.3, `own_keys.rs`), and would send the text to that action's provider. Any other shortcut is the user's. |
| The letter is still held, but Shift is up: the system reports the shortcut without Shift | Ignored until the letter is up (`HeldShortcut`), or for 10 s if the system never says so. The same goes for the shortcuts of config.toml. |
| Pressed while clipt9n was still reading a selection for an earlier press | Ignored: another window may be in front by now. The picker and history shortcuts, which read no window, work. |
| Action asks for an instruction | The Custom editor opens with the selection |

### 2.3 Settings › Actions (replaces the Languages page)

Intro: `The picker shows these in this order. The first nine run with one digit. Alt+↑ and Alt+↓ move an action.`

```
 1  English                 en                       >
 2  Deutsch                 de                       >
 6  Fix grammar             → api.openai.com         v
      Name        [ Fix grammar                 ]
      Send to     [ OpenAI v ]   Model [ gpt-6-luna ]
      Shortcut    [ None v ]
      Result      (•) Copy  ( ) Open in Review  ( ) Replace the selection   Needs a shortcut
      [Duplicate] [Move up] [Move down] [Delete]
 9  Kundenmail DE           de  ⌥⇧⌘K                 >
 [Add action v]  [Restore standard actions]  [Open actions.toml]
```

A row is a button with an expanded state; one is open at a time. Fields:

| Field | Shown for | Help text |
|---|---|---|
| Name | all but the five standard languages, whose label is the language | empty = the standard name, or the language of an own translation; own instructions need one |
| Language, Code | translate | `You can add a style, such as "German, informal".` / `Used for the glossary and history.` |
| Instruction | own instruction, ≤ 4,000 characters | `Adds about 24 tokens to every request.` (live; `weight()` from checked-translations ÷ 4, so Chinese and Japanese are not underestimated) |
| Use glossary terms | instruction, ask | off for new actions |
| Send to, Model | all | default `Same as Provider (api.anthropic.com)` |
| Shortcut | all | `Sends the selected text to api.openai.com right away.` |
| Result | all | §2.2. A new action is checked by running it with `Open in Review`. |

- **Add action:** `Translate to a language`, `Your own instruction`, and five filled-in instructions, each 15–21 tokens:

  | Name | Instruction |
  |---|---|
  | Shorten | `Shorten the text by about half. Keep every fact, name and number. Keep the language.` |
  | More formal | `Make the text more formal and polite. Keep its meaning, language and length.` |
  | Bullet points | `Summarize the text in at most five bullet points, in its language.` |
  | Explain simply | `Explain the text in plain words for someone new to the subject, in its language.` |
  | Reply politely | `Write a short, polite reply to this message, in its language.` |

- **Duplicate** adds the copy at the end, without the shortcut, opens it and announces `Added at position 9`.
- **Move:** the buttons, or `Alt+↑/↓` on a row. Announced: `Kundenmail DE, position 3 of 10`.
- **Delete** shows `Deleted Kundenmail DE.` with **Undo**, which takes the focus and works for every delete until the
  page is saved. The last remaining action can't be deleted.
- **Restore standard actions** adds the missing ones of the eight at the end. If Undo then brings back the same one, it
  takes the place of the restored one; if that was changed meanwhile, both stay and the undone one is a copy.

**Templates or actions?** *A template is the text around every action of a kind; an action says which language or which
instruction.* Each is editable in one place only. Each action says `Uses the "Custom" base prompt.` with the link **Edit
base prompts…**; with unsaved changes the page's usual discard question comes first.

**Sending somewhere else.** Choosing a provider without a connection opens its fields in place: address, key storage
(the main key's kind), key, model. **A connection for actions always has a key of its own** (§3.2). One already stored
for that provider is not picked up, because it may belong to a company gateway. An address that is not the provider's
own needs the existing consent checkbox. Local Ollama needs no key. The end of the page lists all connections; a saved
one is edited there (the action has a button that leads to it), with **Remove** when no action uses it. Removing one
deletes its key. An action fixed to the main provider uses the main connection; **Use another address or key** gives it
one of its own. Switching the main provider, here or in Setup, changes only the main connection. If
actions are fixed to the old one, Settings shows `2 actions are fixed to Anthropic. They can't run until it is set up on
this page.` After switching back they run over the main connection again.

**Shortcuts.** New ones start as `Cmd+Option+Shift` (`Ctrl+Alt+Shift`) plus a letter. Changes work right after Save.
Help text on Windows: `Ctrl+Alt is also AltGr, with or without Shift. On some keyboards it writes characters such as €,
Ł or Ś. Choose a letter you don't type that way.`

| State | Text at the action |
|---|---|
| Same as another shortcut | `Kundenmail DE and History both use Cmd+Option+Y` (blocks Save) |
| Given up on the Hotkeys page, but held until the restart | `Cmd+Option+Y is free after a restart. Until then this action works in the picker only.` |
| The system refused it on Save | Settings stays open on this action, focus on Shortcut: `Saved. Cmd+Option+Shift+K is used by another app. This action works in the picker only.` |
| The system refused it at the start | the same without `Saved.`, and the amber tray warning that exists for this |
| Wayland | `Shortcuts don't work in Wayland sessions. Add one in your desktop's keyboard settings instead. It uses the text you copied, not the selection. Command: clipt9n --action kundenmail-de` |

Fields and messages use the names of the keys on the system: outside macOS `Ctrl` and `Alt`, also on the Hotkeys page.
There `Ctrl` is offered once; the files keep `cmd` or `ctrl`, whichever is in them, and a new one is `cmd`. The picker's
shortcut is `Prompt window` everywhere.

### 2.4 Hotkeys page

The four existing cards keep their settings. Only the Replace card changes: `Sends the selected text to {origin} and
puts the result in its place. Runs the standard action you last used in the picker, or the one below if there is none,
always with the main provider and model. Your own actions replace with their own shortcuts.` The field `Target slot`
becomes `Otherwise run` and offers all seven standard actions; today it can't show 6 and 7.

## 3. Design

### 3.1 Where actions live

A new file `actions.toml` next to config.toml (also with `--config`).

- **config.toml gets no new key**, because 0.2.0 refuses to start on one (`deny_unknown_fields`).
- **No file = the standard list**, built in memory from config.toml. That is the whole migration.
- **The eight standard actions are references.** Ids `slot_1`…`slot_5`, `fix_grammar`, `rewrite`, `custom`. Their
  language and code stay in `[languages.slot_n]`, their only home. So 0.2.0, a hand edit and the new page always agree,
  and a downgrade converts nothing.

```rust
// src/actions.rs: no UI, no I/O except load/save
pub enum Does { Translate, FixGrammar, Rewrite, Instruction, Ask }
pub enum Output { Copy, Review, Replace }              // default Copy
pub struct Entry {                                     // one [[action]]
    pub id: String, pub name: Option<String>, pub does: Option<Does>,      // `does` only for own actions
    pub language: Option<String>, pub code: Option<String>, pub instruction: Option<String>,
    pub output: Output, pub provider: Option<String>, pub model: Option<String>,
    pub glossary: Option<bool>, pub hotkey: Option<ActionHotkey>,
    #[serde(flatten)] pub extra: toml::Table,          // keys of a later version: kept and written back
}
pub enum Item<T> { Ok(T), Broken { raw: toml::Value, why: String } }   // broken: keeps its place, written back as it was
pub struct Actions { pub rows: Vec<Item<Entry>>, pub connections: Vec<Item<ProviderConfig>>, extra: toml::Table }
pub enum Problem { Unreadable { why: String, standard: bool }, Gone, UnknownTables(Vec<String>) }   // §3.6
pub struct Loaded { pub actions: Actions, pub baseline: FileBaseline, pub problem: Option<Problem> }

impl Actions {
    pub fn standard() -> Self;
    pub fn load(dir: &Path, cfg: &Config) -> Loaded;                        // never fails
    pub fn rows_for_picker(&self, cfg: &Config) -> Vec<PickerRow>;          // same length and order as `rows`
    pub fn prepare(&self, id: &str, cfg: &Config) -> Result<Prepared, Unusable>;
}
pub struct Prepared {
    pub id: String, pub slot: u8, pub intent: Intent, pub name: Option<String>,          // the user's own name for it
    pub output: Output, pub cfg: Arc<Config>,
}
```

`Prepared.slot` is 1–8 for standard actions and **0 for own ones**, because `start_translation` records 1–7 as
`last_slot`.

`prepare` calls today's `decide_intent(slot, cfg)` for a standard id, so its action and request can't drift. (`Intent`
and `decide_intent` move here, because the command line needs them; `app/pure.rs` re-exports them.) An own action builds
the same `Action` values; `translator::Action` gets no new variant. An instruction becomes `Action::Custom`, passed as a
value and never evaluated as a template, as today. A name replaces the labels: `Kundenmail DE`, `Kundenmail DE…`. For
`slot_1`…`slot_5` a `name` in the file is not used, and the row says so.

### 3.2 Sending with another provider

`Prepared.cfg` is the **effective config**: a clone of the main one with `[provider]` replaced and `glossary.enabled`
lowered where the action says so. `build_provider`, `destination`, `connection_id` and `Translator::new` work unchanged
with it.

| Action has | Uses |
|---|---|
| neither provider nor model | the main connection |
| provider with a `[[connection]]` of that type | that entry, with the action's model |
| provider = the main type, no entry | the main connection, with the action's model |
| provider, nothing set up, or its entry is broken | can't run. Never redirected to the main connection. |
| an entry whose variable the main connection reads for another address | can't run (below) |
| model without provider | can't run (`Name the provider this model belongs to`), so that switching the main provider never sends it a foreign model name |

- `Job` gains `action_id: String`, `cfg: Arc<Config>` (which never holds a key) and `remember: bool` (§3.4). `origin`
  and `connection` come from `cfg`. Size question, Custom editor, progress window, held list, Problem view and retry
  read the job instead of `self.cfg`.
- `ClipApp.provider` stays the main one. Others come from `providers: Arc<ProviderCache>`, keyed by `(ConnectionId,
  model, timeout)`, built on first use **in the worker** (`spawn_blocking`), because reading a keychain can block or
  prompt. Nothing else reads an extra key. The cache is emptied on Save, an entry after a 401.
- **Missing key:** `ProblemCause::KeyMissing`, `No API key for api.openai.com yet` (today it reads as "rejected"). The
  text is held, also after a shortcut that replaces (nothing was sent yet; Retry then copies the result); **Open
  settings** goes to that connection's key field in Settings › Actions; Retry then works.
- **Retry** sends the text and the action as captured, over the connection the action has *now*. If the action was
  deleted, the captured connection is used only if it is still the main one or in the list, unchanged; otherwise the
  text stays held and the reason says why. The existing question "went to X; a retry sends it to Y" applies.
- **History** keeps its schema: an own instruction is stored as `custom`, a translation as `translate` with its code.

**A stored key belongs to one address.** Settings, Setup and 0.2.0 store the main key under the provider's name
(`openai`) and overwrite it when the user moves OpenAI to a company gateway. A connection for actions that shared it
would then send the gateway's key, and the text, to api.openai.com.

- Every entry has a fixed place of its own, `<type>-actions`: keychain account `openai-actions`, key file
  `api-key-openai-actions` next to actions.toml. Nothing writes there for the main connection. The file holds only
  `source` and, for `env`, `env_var`; an entry with an account, service or path is broken: `Only "source" and "env_var"
  are allowed here.`
- `SystemCredentialStore::store` takes the place as a parameter: when the keychain write fails, it falls back to a key
  file named after the provider type (config_commit.rs:286, 313), which would be the main one. That fallback also sets
  an absolute path (318–319), which is never written to actions.toml.
- Save keeps the key in a place only if the saved entry has the same address and the same storage as that type's entry
  in the file it replaces or, if the file is gone or unreadable, in the last good copy. Otherwise it deletes the key
  first, with rollback, and the page asks for a key. If two old entries of the type have different addresses, it is
  deleted. So an old key never goes to a new address. After **Overwrite** the file it replaces is the one on disk now,
  not the one Settings was opened with: another copy of the app may have saved another address and its key.
  This applies only when actions.toml is written, and an entry that Save doesn't change keeps its key, even a broken one.
  The key of a removed entry goes with it.
- Only a variable can still be shared. `prepare` and Save check it with `uses_main_key(entry: &ConnectionId, main:
  &ConnectionId) -> bool` (same variable, other base URL). If so, the action can't run: `OPENAI_API_KEY is also used for
  llm.example.com. Name another variable.`

### 3.3 Picker

- `PromptModel` gains `actions: Vec<PickerRow>`. Empty means the standard eight from the config, so existing
  constructors and tests compile unchanged. What changes while the picker is open is in `Search` (the query, the rows on
  screen, whether the field has the keyboard).
  `last_slot`, the focus target and
  `PromptOutcome::Pick(u8)` keep their types and mean the position in the list (the editor stops at 99 actions).
  `dispatch(position)` looks up the row and calls `prepare`. While filtering, the view maps a visible number back to its
  position.
- `Num9` joins `is_command_key` and the table in `handle_keys_showing` (`strip_window_shortcuts` already has it).
- Only with more than nine actions, the picker's keys go through the raw-input router of `app/keys.rs`, as History's do:

  ```rust
  pub enum PickerKey { Run { n: u8, review: bool }, RunFirst { review: bool }, IntoList }
  /// In batch order. A digit key runs or types by the text that follows it (§2.1). A run drops the rest of the batch.
  pub fn route_picker(searching: bool, field_focused: bool, events: &mut Vec<Event>) -> Option<PickerKey>;
  ```

  egui-winit puts `Event::Text` right after its key in the same batch. Text that no field owns goes to the query and
  focuses the field. The command runs **after** the field has taken the batch's text, so a last letter and Enter that
  arrive together use the updated list. Space and Enter stay with a focused row.
- `KeyArming::mute_letter(key)` is called when a shortcut opens a window, with the shortcut's letter. Presses of that
  key (logical or physical) and the text right after them are dropped until its release, or a pause longer than
  `REPEAT_GAP`. The window often can't see the release (it went to the app that had the focus, or on X11 to the
  shortcut's own grab), so `HotKeyState::Released` of that shortcut ends it as well, before the keys of the same frame
  are looked at; without it the first letter typed within half a second is lost. If repeats already came to the window,
  its own release event follows and counts instead. A system that reports no release has the pause. It never filters text today: from now on every press it drops takes its text along, so a digit held
  after it ran a row doesn't type either. This also protects the Custom editor.
- `pub fn find(rows: &[PickerRow], query: &str) -> Vec<usize>` is pure. Accents are folded with a small table for Latin
  letters plus `to_lowercase`; no dependency.
- `ui.ctx().accesskit_node_builder` sets the digit as keyboard shortcut. The match line is a `Role::Status`.

### 3.4 Last used, and the Replace shortcut

`State` gains `last_action: Option<String>`, recorded in `start_translation` like `last_slot`. It only decides the first
focus and the `Last used` mark. The standard seven also keep writing `last_slot`. As today, an action that asks is never
recorded. Jobs from an action's shortcut have `remember = false` and record neither.

The Replace shortcut keeps `pure::inline_slot` unchanged: `last_slot`, otherwise `hotkey.replace.default_slot`, over the
main connection with its model, whatever actions.toml says about that action. So giving Fix grammar another model or
provider changes neither what the shortcut does nor where it sends.

In a terminal on X11 it opens the picker instead (native-selection §5.4), on the row of that action. If the row was deleted or
sends to another provider, the picker starts on the first standard action that sends to the main provider. If there is
none, no row is selected: Enter runs nothing, `↓` selects the first row.

### 3.5 Shortcuts per action

```rust
pub trait HotkeyRegistrar { fn register(&mut self, k: HotKey) -> Result<(), String>; fn unregister(&mut self, k: HotKey); }
pub enum Refusal { UsedBy(NamedBinding), FreeAfterRestart, System }
pub struct Taken { pub live: Vec<NamedBinding>, pub saved: Vec<NamedBinding> }     // startup_hotkeys, cfg.hotkey
pub struct Wanted { pub row: usize, pub binding: NamedBinding, pub refusal: Option<Refusal> }
pub fn wanted(list: &Actions, cfg: &Config, taken: &Taken) -> Vec<Wanted>;          // also what Settings shows
pub struct Reconcile { pub drop: Vec<HotKey>, pub keep: Vec<(HotKey, String)>, pub add: Vec<(HotKey, String)> }
pub fn reconcile(live: &[(HotKey, String)], list: &Actions, cfg: &Config, taken: &Taken) -> Reconcile;
```

- `main.rs` registers the existing shortcuts first, as today, then hands the manager to the app (`attach_hotkeys(Box<dyn
  HotkeyRegistrar>)`, like `attach_tray`). Actions follow in list order, each on its own: one failure affects nothing
  else and is shown at that action. At the start they are registered in passes of the window loop, for at most 100 ms
  each: on X11 forty shortcuts took 2.1 s, and the picker's shortcut has to work meanwhile. After a save or an edit of
  the file all are registered at once.
- An action shortcut equal to an existing one is not registered, so the existing one always wins (0.2.0 may have
  assigned the same keys).
- The four existing shortcuts change only at a restart (`startup_hotkeys`). So both the live and the saved ones count as
  taken; one that is live but no longer saved gives `FreeAfterRestart`, not "used by another app".
- The refusals of the system stay with the registered shortcuts. If there are any after a save that changed the list or
  the shortcuts, Settings doesn't close: it is filled again from what was just saved and opens that action. The tray
  shows the existing `hotkey_in_use` warning (amber) until the last refusal is gone.
- On Save, removed ones are unregistered first, then new ones registered. Keys that only change their action stay
  registered, so two actions can swap.
- `HotkeyAction` gains `Action(u32)`: the id of the registered shortcut (global-hotkey derives it from the keys), never
  a position in the list. It is looked up after the reload; if that dropped the shortcut, nothing runs. `ActionHotkey {
  modifier, option, shift, key }`: letter A–Z and base modifier as today; Option or Shift is required.
- Conflicts are returned as data. Today's page finds the card by splitting text at `" and "`, which fails for action
  names.

| System | Limit |
|---|---|
| macOS | Reports a clash with an app that holds the keys exclusively. A clash with a system shortcut can go unnoticed. |
| Windows | Reports clashes with other registered shortcuts. |
| X11 | Reports clashes. The library handles one registration per 50 ms, so they are registered while the window loop runs. |
| Wayland | No shortcuts, as today, but registering can report success: the library returns `Ok` when its thread has ended, and XWayland accepts the grab. So `Platform::selection_automation()` decides; if unsupported, nothing is registered and no warning is set. |

Running one: `replace` calls native-selection's Replace capture and `start_translation_inline`; the others use the
Picker capture and `start_job` with a hidden (copy) or visible (review) `Translating` state. `send_selection` chooses,
and asks first if the text is long. All go through `summon`, which shows a running job or focuses an open window. A
press within 500 ms of the last send is ignored **before** the capture: `submit_job` would otherwise switch from Idle to
`Showing` without opening a window.

### 3.6 Loading

`load` parses the file as a TOML table, then each entry alone. It runs at start, when Settings opens, and in the Idle
branch of `summon` if the file's time or size changed (one `stat`). The picker shortcuts, action shortcuts and the
tray's **Translate** go through it, and no window is open then. A reload also runs `reconcile`. So a hand edit works
from the next picker or action shortcut on, and rows never change under an open picker, with one exception: if the
chosen action's own connection has another address or storage in the file now, nothing is sent; the picker shows the new
list and `The connection of this action was just changed. Choose again.` After every load or save without
a broken file, a copy is kept as `actions.last-good.toml`, written only when it differs (a failure is only logged).

| File | Result | Shown |
|---|---|---|
| never existed | standard list | nothing |
| gone, last good copy exists | standard list | picker header: `actions.toml is gone. Showing the standard actions.` Settings adds **Bring back the last list** and **Keep the standard actions** (saves the standard list, which ends the message) |
| not valid TOML or UTF-8, unreadable, or no action in it | the **last good list**; without one, the standard list. The file is not touched. | picker header: `actions.toml has an error. Using the last version that worked.` (without one: `Showing the standard actions.`) Settings: the existing banner for a broken file (open, reload, or replace) |
| unknown top-level name, such as `[[acton]]` | the rest works; kept and written back | picker header: `actions.toml: "acton" is unknown and was ignored.` |
| one action invalid (unknown `does`, no instruction, duplicate id) | that row is disabled **in its place**; kept and written back | reason in the picker and at the row, with **Open actions.toml** |
| one `[[connection]]` invalid, or two for one provider | actions that need it can't run (no guess between two); kept and written back | reason at those rows and in the list of connections: `OpenAI is listed twice. Keep one.` |
| unknown keys in an action | ignored, kept | at the row: `Not known to this version: colour` |
| shortcut invalid or taken | action works, shortcut off | at the action |

Without the last good copy, one typing mistake would give every digit another meaning and perhaps another destination.

### 3.7 Saving

**Each file is written only if its own part changed.** Theme, main key or Hotkeys page: config.toml only, even while
actions.toml is broken. List or connections: actions.toml only, without needing the main key; a standard language or
code is in config.toml. Only edits to the list have to settle a broken actions.toml first.

1. Compare every file to be written with its baseline, before anything is stored. If one changed on disk, the existing
   conflict banner names it and nothing has been written.
2. Validate everything, including `uses_main_key`. A connection edited on this page needs its key.
3. Delete the keys whose address or storage changes.
4. Commit actions.toml through `atomic::commit`, which checks the baseline once more.
5. Store typed keys through `SystemCredentialStore`, with its rollback. A typed key stays bound to the connection it was
   typed for (`sync_key_draft`). If the keychain didn't keep one, it is in a key file, and actions.toml is written once
   more to say so.
6. Commit config.toml.
7. If 5 or 6 fails: take back the new keys, then actions.toml, then the deleted keys, and stop at the first step that
   fails, so that a key only goes back to its own address. The form keeps the edits; for 5 it says `nothing was saved:
   storing the key for OpenAI failed (…)`.
8. Publish: list, provider cache, shortcuts.

If the app dies in between, both files are valid on their own, and an address on disk may be without its key but never
has another one's.

Everything of config.toml that can fail without writing (validation, key, provider, glossary, templates) is done in
step 2, so step 7 is rare. A new action gets its id at Save, from the name it has then; until that the form uses a
provisional one. Bringing the last list back and keeping the standard one write at once and leave the other edits alone.

**Backup before losing anything.** Serializing drops comments; Settings already does that to config.toml, without a
copy.

```rust
/// Before a rewrite that would drop comments or unparseable text: saves the exact bytes as `<file>.bak`, or `<file>.2.bak`…
/// if that name holds something else. An error stops the save.
pub fn backup_if_lossy(path: &Path, disk: &[u8]) -> std::io::Result<Option<PathBuf>>;
```

It sits in `DiskAtomicConfig` and in the actions save, after the baseline check, and uses the existing
`glossary::contains_comments`. The footer says beforehand `config.toml has comments. Saving keeps a copy as
config.toml.bak.` If `actions.toml` is a symlink, its target is written.

### 3.8 Contact with the other plans

| Point | Decision here |
|---|---|
| checked-translations | `Action` is unchanged, so its levels apply: translate / grammar / rewrite as for the standard ones; own instructions like Custom: one request, never split, markers only. With a base prompt the user has changed, nothing is split either. `glossary.enabled = false` in the effective config also switches off the glossary check. |
| Long selections | settled in native-selection §4: above `confirm_size_threshold` straight to the size question for the action asked for, on every path. Action shortcuts follow it. |
| native-selection reads and replaces | One way for all shortcuts: `capture_selection` with the purpose Action, which reads like Replace for `output = "replace"`, otherwise like Picker; then `send_selection`, which asks if the text is long and else starts the request. It waits up to 1.5 s until the keys are up, so its own Ctrl+C can't become Ctrl+Alt+Shift+C, the shortcut of another action. Checked on X11 with an action on K and another on C, each with its own provider: K held for 0.05 to 1 s runs K and never C, and a paste never runs an action on V. |
| native-selection §5.4, `last_highlighted` | text from the X11 highlight only goes to the picker, also for action shortcuts (§2.2) |
| native-selection §4: original stays reachable; Replace card | the same code (`deliver_replacement`) for actions that replace, so the same checks, notifications, held work and **Copy last replaced text**; the card's text is extended (§2.4) |
| [screen-text](2026-12-24-screen-text.md): key `E` for Edit text | works with up to nine actions; above that, letters go to the field and the button stays |
| screen-text: fifth shortcut, `HotkeyIds` | joins `taken`; whichever plan lands second adapts the list |
| [review-that-learns](2026-12-24-review-that-learns.md) | gets `action_id`, `Action` and the effective config from `Job`; reuses the preset `Shorten` |

### 3.9 Command line

Existing flags mean what they mean today: standard behaviour over the main connection, whatever actions.toml says.
Scripts don't change. One new flag in the same group:

```
clipt9n --action "Kundenmail DE"      # name or id, upper/lower case ignored
```

Like the other flags it reads and writes the clipboard, whatever the output mode. It uses the action's provider and key.
With it, a Wayland desktop's own shortcut settings can run an action. Errors, exit code 1:

- `No action "Kunden". Available: English, Deutsch, …`
- `Two actions are called "Kundenmail". Use the id: kundenmail, kundenmail-2`
- `Custom… asks for an instruction. Use --custom "…"`
- an action that can't run, with the reason Settings gives; `There is no API key for api.openai.com yet. Open Settings,
  Actions.`
- a broken file; the last good copy is not used here, and nothing is written

`Cli::action_or_none` stays as it is; `main.rs` asks a new `Cli::is_cli()`.

## 4. File format

```toml
# actions.toml: the whole list, in order. A standard action that isn't listed isn't in the picker.
[[action]]
id = "slot_2"                 # language and code are in config.toml, [languages.slot_2]

[[action]]
id = "fix_grammar"
provider = "openai"
model = "gpt-6-luna"

[[action]]
id = "kundenmail-de"
name = "Kundenmail DE"
does = "translate"            # translate | fix_grammar | rewrite | instruction | ask
language = "German, friendly, formal address"
code = "de"
output = "replace"            # copy | review | replace
hotkey = { modifier = "cmd", option = true, shift = true, key = "K" }

[[action]]
id = "bullet-points"
name = "Bullet points"
does = "instruction"
instruction = "Summarize the text in at most five bullet points, in its language."
output = "review"             # glossary = true would add matching terms

[[connection]]                # address, model and timeout as in [provider]
type = "openai"
[connection.api_key]
source = "keychain"           # keychain | file | env (with env_var); never the main connection's key
```

A `[[connection]]` is read through `Config::from_toml_str` as a `[provider]` table, so it gets the same defaults and the
same validation, including "never redirected to a host the user didn't name". Keys are never in this file. Ids come from
the name, are unique, and never change when the name does.

## 5. Migration and downgrade

| 0.2.0 setting | Where it goes | What 0.2.0 sees after a downgrade |
|---|---|---|
| `[languages.slot_1..5]` label, code | stay there, also after the three-slot `normalize`; the new page edits them there | the current labels, in slot order |
| Fix grammar, Rewrite, Custom | `fix_grammar`, `rewrite`, `custom` in the list | rows 6–8 |
| `[hotkey]` with Replace, `default_slot`, copy delays | stays; same meaning (§3.4) | unchanged |
| "Review before copying" | not a stored setting: it lasts for the session, in 0.2.0 too (`state.toml` holds only `last_slot` and `[tray]`) | – |
| `state.toml` `last_slot` | still written for the standard seven; `last_action` is added | ignores the new key and drops it on its next save. We then fall back to `last_slot`. |
| Templates, glossary, UI, history | unchanged; one template per kind, shared by all actions of the kind | unchanged |
| `[provider]`, key | unchanged; the default for every action | unchanged. Switching provider there never touches a key of an action (§3.2). |
| Comments in config.toml | file untouched unless a config setting changes; then a `.bak` first | loads as before |

**After a downgrade** own actions, their order, outputs, shortcuts and connections are not visible, but `actions.toml`
stays where it is: 0.2.0 never opens it. Upgrading once more brings everything back.

**Both versions on one folder.** If Settings is open in one while the other saves, the existing conflict banner appears.
The other copy may also have saved another address with its key while text waits here. **Retry** therefore reads a
changed file first and asks as for any new address. Whoever reads a stored key checks *after* it that the file still has
the same connection (Save writes the address before the key), and otherwise sends nothing: `OpenAI was set up differently
in the meantime, so nothing was sent`, with Retry. The same goes for an action with another model on the main
connection and config.toml.
`state.toml` is last-writer-wins as today; only the "last used" mark is at stake. A shortcut held by one version is
reported as taken in the other.

## 6. Tokens and time

| Use | Requests | Extra input tokens |
|---|---|---|
| A standard action, list unchanged or reordered | 1 | **0, byte-identical** |
| Own translate action | 1 | 0 against a language slot |
| Own instruction | 1 | the same request as typing it into Custom today: about 57 for the wrapper + 15–21 for a preset |
| Glossary with an own instruction | – | none unless switched on. Its heading says terms "MUST be translated", which only confuses "summarize". |
| Another model | 1 | 0; the setting can lower the cost of simple actions |

Search, validation and migration are local. Opening the picker costs one `stat` more, the first use of a second provider
reads one key.

## 7. Compatibility

- **Providers:** all five types and custom addresses, through the existing profiles, endpoint checks and factory. Local
  `http` only for Ollama, as today. An Ollama connection without a stored key gets the placeholder `ollama`.
- **Systems:** no new `#[cfg]` outside `src/platform/`. **Dependencies:** none. MSRV unchanged.
- **Tests that change on purpose:** in `tests/kittest_settings.rs`, `clicking_a_tab_switches_the_visible_body` and
  `undo_never_recalls_a_discarded_sessions_text` open the page `Actions` and the first row before looking for the label
  field; `the_replace_card_states_where_the_selection_goes` expects the new sentence, still with the address. They check
  the same things. Mechanical: new fields in `Job`, `Cli`, `ClipApp`, `AppState::TranslatingInline` literals, and the
  arguments of `job_for_current_source`.

## 8. Rejected alternatives

| Rejected | Why |
|---|---|
| `[[action]]` in config.toml | 0.2.0 refuses to start |
| Copying the five languages into actions.toml | two homes; an edit in 0.2.0 or by hand would be silently ignored |
| Keeping comments with `toml_edit` | comments at moved or deleted entries have no right place; a backup is simple and complete |
| Pages or tabs of nine | one more key for every action, and the user has to know the page |
| Two-digit numbers, letters as labels | `1` would have to wait for a second digit; letters must be learned |
| Running a single remaining match | sends text after a typing mistake |
| Using a key already stored for that provider | it may belong to another address; typing it once is the price |
| "Try it" with a sample text | a second way to send; `Open in Review` does it with real text |
| Falling back to the main provider when one is missing | sends text somewhere the user didn't choose |
| "Save as action" in the Custom editor | useful, but it would replace an open draft with Settings; can follow |

## 9. Tests

**Unit**

- `actions.rs`: the standard list equals today's eight. Round trip keeps unknown keys, broken rows and order. One bad
  entry of ten: nine run, positions stay. Every row of §3.6.
- `prepare`: every row of §3.2, for all five providers and custom addresses; slot 0 for own actions. `uses_main_key`:
  same variable at the same and at another address.
- `find`: ranking; `turk` finds `Türkçe`; 40 rows; an empty query keeps the order.
- `route_picker`: every row of the digit table with US, AZERTY (`é`, `-`), Czech (`č`) and Lithuanian (`Ą`) events, each
  with empty and non-empty query; `k` and `é` in one batch.
- `mute_letter`: `t` repeating after the modifiers are released, release, pause, missed release; the system's release,
  then `tr` after 0.15 s and 0.45 s and in the same frame.
- `reconcile`: swap, one failure among five, existing shortcut wins, freed key, names containing " and ".
- `backup_if_lossy`: exact bytes, second name, no comments → no file, failure stops the save.

**Golden.** System and user prompt of the eight actions, byte-equal to files recorded before step 2.

**Migration fixtures** (`tests/fixtures/0.2.0/`): default, five edited slots, three slots, comments, own templates,
`default_slot = 6`. For each: start, summon, send, quit → config, glossary and templates byte-identical, no
`actions.toml`. Save only the theme → no `actions.toml`; the same with a broken `actions.toml`, which stays
byte-identical. Save an actions-only change → config.toml byte-identical. Save a language → config.toml has only 0.2.0's
keys.

**Flow** (`flow_tests.rs`, fake desktop and providers): digits 1–9; a last letter and Enter in one batch send the new
first match; an own provider never reaches the main one's fake; missing key → held → Retry; Replace still runs Fix
grammar, over the main connection, when that action has another model; switching the main provider away and back in
Settings: the action with its own model runs again without a key question; shortcuts for all outputs and every row of
§2.2; 2,001 characters ask, 2,000 don't; a failing config.toml restores actions.toml and the key; file edited, broken,
deleted between two summons, also through the tray, but unchanged rows while the picker is open.

**Keys.** Main connection Anthropic, one action at api.openai.com. The main connection becomes OpenAI at a gateway with
a new key: in Settings, in Setup, and as 0.2.0 leaves files and keychain behind; with keychain, key file and variable;
then, with keychain and file, a second switch. The fake for api.openai.com never sees the gateway's key or a text sent
with it. A key left by a removed connection is not used. After **Bring back the last list**, and after removing one of
two equal entries, the key is still there. An entry that names an account is broken. After the key-file fallback
actions.toml contains no path.

**kittest:** 1, 8, 9, 10, 12 and 40 actions at both widths and at 480 px height; every search state; row names; the
destination at the narrowest width; rows 1–9 at the same height whatever was used last; the whole Settings page by
keyboard; Settings stays open after a refused shortcut; `Needs a shortcut`.

**Command line** (`cli_smoke.rs`): old flags with an actions.toml present; `--action` with each error.

**By hand before release** (CI can't): shortcut clashes with other apps on macOS and Windows, a second keychain entry,
VoiceOver and NVDA.

## 10. Steps

Each compiles, lints and passes on its own. This feature was built first and then merged with native-selection, which
landed before it; checked-translations adapts to it at the points of §3.8. Until that lands, the length estimate uses
its own small `weight()`.

1. Golden files and fixtures from the current code. `backup_if_lossy`, used for config.toml.
2. `actions.rs`: types, standard list, load, last good copy, save, `uses_main_key`. Not used yet.
3. `Job.action_id`, `Job.cfg`, `ProviderCache`, `KeyMissing`; all windows read the job. The list is still the standard
   one.
4. Picker from the list: positions, `Num9`, row marks, `last_action`, reload. Hand-written files now work.
5. More than nine: field, `find`, `route_picker`, `mute_letter`, sizes, announcements.
6. Settings › Actions: list, fields, add, duplicate, move, delete, undo, two-file save, Replace card.
7. Connections and their own keys on that page, links to Templates.
8. Shortcuts: registrar, `reconcile`, `HotkeyAction::Action`, outputs, refusals in Settings and tray.
9. `--action`.
10. README (actions, file, downgrade), CHANGELOG.

## 11. Risks

| Risk | Answer |
|---|---|
| Text goes to a provider the user forgot about | destination on the row, in the size question, at the shortcut; the Replace shortcut stays on the main connection |
| The window changes right after the shortcut | Known limit: what counts is the window in front when the keys come up, if that is within 500 ms. So if the user keeps the modifiers down and switches windows in that time, the new window's selection is read. The wait is meant that way (native-selection §5.3): letting go of Alt+Tab is what switches the window, and the shortcut then belongs to the new one. After 500 ms another window is not read. |
| Digits change after moving or deleting | only by the user's own action; the page numbers rows live; broken rows keep their place |
| A letter typed by habit starts a search | only with more than nine actions; Esc clears; nothing is sent |
| A variable named for an action gets another address's key later | blocked while the main connection uses it for another address; beyond that it is the user's own setting outside clipt9n |
| Two files saved together | order, restore and crash case in §3.7, each with a test |
| X11 start slows down with many shortcuts | measured: 0.5 s for ten, 2.1 s for forty; they are registered in short passes after the window loop starts |
