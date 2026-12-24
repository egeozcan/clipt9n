# Checked translations at any length

Date: 2026-12-24. Status: approved.

**Built after** [your-own-actions](2026-12-24-your-own-actions.md) and [native-selection](2026-12-24-native-selection.md).
Steps and names below are written against their code (`Job.cfg`, `ProviderCache`, `KeyMissing`, `deliver_replacement`,
`replace_confirm`). The struct that native-selection and review-that-learns call `Output` is named **`Translated`** here,
because `actions::Output` (Copy, Review, Replace) already exists.

## 1. Goal

- Translate, Fix grammar and Rewrite work on text of any length. Long text goes out in parts, so length alone no longer
  causes a cut-off reply or a timeout.
- Replies stream. Long jobs show how far they are. The timeout means "the provider went quiet", not "the job took too long".
- Before a result is copied, local checks compare it with the source: paragraphs, numbers, code, URLs, placeholders, tags,
  emails, @names. A part that looks damaged is asked for once more. If it still looks damaged, the result is shown with a warning
  instead of being copied.
- The checks find obvious damage, not every mistake (3.5 has the shares). So nothing in the app or its documents may say or
  suggest that a text without a warning is right.
- Short text costs the same and takes the same path as today: one request, same prompt, same keystrokes.

**Non-goals.** Splitting Custom instructions, own actions with an instruction, or a user's own template. Showing the text while it
streams. Judging quality with a model. Keeping a non-glossary term identical across distant parts. Surviving a quit.

## 2. What the user sees

### 2.1 While it runs (window stays 520×176)

| Situation | Status line | Bar |
|---|---|---|
| Under 1,000 characters, Custom, own template | `Working…` (as today) | none |
| One request, 1,000+ characters | `Working…` | yes |
| Several parts | `Part 3 of 12` | yes, whole job |
| Asking again after a check | `Asking again for part 3 of 12…` / one part: `Asking again…` | holds |
| Rate limited | `Rate limited. Trying part 4 of 12 again in 18 s` / one part: `Rate limited. Trying again in 18 s` | holds |

The bar is an `egui::ProgressBar` without animation, named "Translation progress", and never moves backwards. The status line's
accessible name stays exactly `Translation in progress` for one request (tests pin it) and becomes `Translation in progress, part 3
of 12` for several, so a screen reader hears each part, not each tick. A wait adds `, rate limited`, without the seconds. Esc /
Cancel work at every point, including during a wait.

### 2.2 Results

A result without findings is copied, notified, and the window is gone, with the same words as today: no "Checked", no tick, nothing
about the checks, because a wrong word or name would stand under it too. A result that is still damaged after the second
attempt is **never copied or pasted automatically**. Copy stays one keystroke away.

| Path | Behaviour |
|---|---|
| Window visible | The existing Review window opens with a warning banner. Enter copies, Esc keeps it for later. |
| Window hidden | Held, listed as `Check result` instead of `Result ready`. Notification `Check the result` / `Translate to Deutsch — check it in Held work before you use it`. |
| Inline replacement | Nothing written, neither to the selection nor to the clipboard. Held. Notification `Result not pasted` / `Translate to Deutsch — check it in Held work before you use it`. |
| CLI | Written as today, then one stderr line `warning: check the result before you use it (2 possible problems)`, left out if nobody reads it any more. Exit code 0. If a long text fails, one line says how many parts were done in vain: nothing is kept there. |

Why not copy or paste, then warn: people paste blind as soon as the window closes, and inline replacement overwrites the only
visible copy of the source.

Banner (`Tone::Warn`, `Role::Status`), at most three findings and a count. Neither logs nor notifications ever show these:

```
Check this before you use it:
• a paragraph or line may be missing
• the number 1,234.56 is missing or changed, near “The laptop costs…”
• {name} is missing or changed, near “Hello {name}, your…”
```

If something is left out, a button stands beside the title: `Show all 5`, or `Show in full` if only the ends of lines are missing.
It opens the list of all findings, which scrolls inside the banner, with the pointer or with the arrow keys, Page Up, Page Down,
Home and End while it has the focus. `Show less` closes it. Copy stays where it is.

`near “…”` = the first words (≤ 40 characters) of the source paragraph the finding belongs to, whenever it is known. If not (a
missing paragraph), several-part jobs name the start of the part, one-part jobs say nothing.

| Finding | Text |
|---|---|
| Fewer paragraphs or lines | `a paragraph or line may be missing` |
| Paragraph too short, or stops mid-sentence | `a paragraph may be cut short` |
| Reply far too long | `text may have been added` |
| Paragraph still in the source language | `a paragraph was not translated` |
| Reply reads like a refusal | `this may be a refusal, not a result` |
| Number | `the number 1,234.56 is missing or changed` |
| URL, email, @name, placeholder, tag, inline code | `{name} is missing or changed`; above 40 characters only the first 24 and the last 12, in one line |
| Fenced code | `a code block is missing or changed` |
| Glossary | `the glossary term “case” (for “Vorgang”) was not used` |
| Leftover model marker | `it contains leftover model text (<\|im_end\|>)` |
| Part declined, or returned empty or cut off twice | `a part could not be processed and is still the original text` |

**Room for it.** Copy is enabled only when everything fits (`result::copy_enabled`). This plan adds **no window size**: Review
gets one from review-that-learns, whose `wanted_height` measures the banner. Until that lands, 520×380 has to do. The banner takes
the first of these that leaves the result card 72 pt: whole lines; three, two or one of them cut with `…`. If a line would be cut,
it says first what is wrong: `missing or changed: https://exampl…html?page=17`, `number missing or changed: 1,234.56`, `glossary term
not used: “case” (for “Vorgang”)`. The accessible name has the first 12 findings and the number of the others. An open list takes
more, down to 48 pt for the card. The Source block takes what is left, 84 pt down to 20. In a very low window with two banners there
is no room for Source at all, so it isn't offered there; Copy would be off without a visible reason. A test holds Copy enabled at
480×300 and 416×304 with everything open.

The gravest findings come first, in the order refusal, text that is gone or untranslated, cut short, added, changed, glossary.

**Held work** marks a damaged result with a yellow `Check result` and has no Copy button there, only Show: it is copied where the
warning can be read.

**Glossary warnings do not repeat.** When the user copies a result whose only findings are glossary terms, those entries are
not checked again until the glossary changes or the app quits. The terms still go to the model.

### 2.3 A job that fails

Service failures (network, silence, 5xx, 429, 4xx) end the job in the existing Problem view. If parts are done, one line is
added above the retry line: `6 of 12 parts are done and kept. Retry continues from there.`, and in Held work `Retry sends the rest to
https://api.openai.com (6 of 12 parts are done)`. Retry goes by the prompt of each part, and so do these numbers: a part that a
changed glossary or template would now ask for differently doesn't count. If none is left, the line says `The glossary or a template
has changed, so Retry sends the whole text again.` Finished parts live in memory with the held item, exactly as long as it. An
inline job with finished parts is held the same way as `KeyMissing` is today (`repair_only: false`); its Retry copies the result and
never pastes. Its notification, like that of every hidden job, adds `6 of 12 parts are kept in Held work.`

**Cancel** with finished parts opens the same view, titled `Stopped`: the parts are paid for, and only the user knows whether
they are still wanted. Retry goes on, Esc again keeps it for later, Discard drops it. Cancelled from the tray menu while the
window is hidden, it is held with a notification instead. Without finished parts Cancel leaves nothing behind, as today. In the
picker the button reads `Translation stopped`, since `Stopped` alone could mean the app; in Held work the word isn't red. If
all parts were there already, Retry asks nothing, because it sends nothing.

**Quit** while a job runs used to show its progress and nothing else. Now it asks: `Quit and stop Translate to Deutsch? It isn't
finished yet.`, with held work `Quit, stop Translate to Deutsch and discard 2 held results or failed requests?` The job goes on
behind the question. Cancel, Esc, a click elsewhere and every other entry point lead back to it, hidden if it was hidden; an
outcome that comes meanwhile takes the place of the question.

New cause text when the provider accepted the request and then stayed silent ("Couldn't reach …" would be wrong):
`api.openai.com sent nothing for 30 s. If this model needs longer, raise Timeout in Settings.` Notification: `the provider sent
nothing for 30 s`. Held list: `No reply`.

"Couldn't reach …" is also wrong when the connection breaks off in the middle of a reply, the most likely failure of a long text, and
when the server answers with an error. So both sentences go: `The connection to https://api.openai.com failed` covers every
failed connection, `https://api.openai.com had a server error (503)` the 5xx. Notifications: `the connection to the provider failed`,
`the provider had a server error (503)`.

### 2.4 Size confirmation, Settings, Templates

- One confirmation covers the whole job, including second attempts. When there will be several parts the banner says so:
  `Large clipboard — 40,000 characters in 12 parts`; on a retry `Large clipboard — 40,000 characters, 6 of 12 parts left`, and
  the preview begins at the first of them.
  The sentence with the destination counts the requests: `Translate to Deutsch sends this text to api.openai.com in at least 12
  requests.`, on a retry `… sends the rest of this text to api.openai.com in at least 6 requests.` "At least", because of second
  attempts. When inline replacement asks, and what it says then, is native-selection's (`SizeConfirmModel.replaces`); unchanged
  here.
- No new setting. The Timeout row gets help text: `Gives up when the provider sends nothing for this long.`
- The Templates editor shows on a customized Translate, Fix grammar or Rewrite template: `With an edited template, clipt9n doesn't
  look for missing paragraphs, changed numbers or unused glossary terms, and it sends long text in one piece.` It names only what
  the action has: Translate all three, Fix grammar the first two, Rewrite `changed numbers`.

## 3. Design

`Translator::run` cuts (`split.rs`), asks (`LlmProvider::stream`, `llm/sse.rs`), compares (`checks.rs`, `spans.rs`,
`numbers.rs`) and returns `Translated`. No new dependency: `Response::chunk()`, `read_timeout` and `connect_timeout` exist in
reqwest 0.13.5 without extra features, and the scanners are written by hand, as in `glossary.rs`.

### 3.1 Provider (`llm/mod.rs`, `client.rs`, `exchange.rs`, `sse.rs`, `anthropic.rs`, `openai.rs`)

`exchange.rs` holds what both APIs have in common: send, retry, read the reply. The two providers only say what their events mean.

```rust
pub struct ChatRequest<'a> {
    pub system: &'a str,
    /// Earlier (user, assistant) turns: here at most one, the end of the previous part and its translation.
    pub earlier: &'a [(&'a str, &'a str)],
    pub user: &'a str,
    pub max_reply_chars: usize, // a looping model
    pub max_wait: MaxWait,      // longest `Retry-After` to sit out
    pub repeats: Option<&'a Repeats>, // what the job may still pay for twice (3.6)
}
/// What a provider instance found out about its server and model.
#[derive(Default)] pub struct Learned { no_stream: AtomicBool, lines_in_vain: AtomicU8 }
pub enum MaxWait { Capped(Duration), Full(Duration) }
pub enum StreamEvent { Text(usize), Waiting { until: Instant }, Resumed } // characters so far; the wait is over
pub struct ChatReply { pub text: String, pub sure: bool } // `sure`: false if nobody knows whether that is all
pub type OnEvent<'a> = &'a (dyn Fn(StreamEvent) + Send + Sync);

trait LlmProvider {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError>;
    async fn stream(&self, r: &ChatRequest<'_>, on: OnEvent<'_>) -> Result<ChatReply, TranslateError>; // default: `complete`
    fn learned(&self) -> Option<&Learned> { None } // both real providers have one
    // verify_sample: unchanged, not streamed
}
```

Both real providers send `"stream": true` from `stream`; their `complete` calls `stream` with no earlier turn,
`max_reply_chars: 200_000` and today's 30 s cap. Everything else in the request body is as today (Anthropic `max_tokens:
16_000`; no cap for OpenAI-compatible).

- **Reading the reply.** Decide by the body, not the content type: first non-blank byte `{` → today's JSON decoding, unchanged
  messages; `data:` / `event:` / `:` / `id:` / `retry:` → SSE; anything else → today's "parsing response" error. A server that
  ignores `stream` and every existing mock keep working.
- **`sse.rs`**: `SseDecoder::push(&[u8]) -> Result<Vec<String>, LineTooLong>` returns complete `data` payloads; a line over the
  limit is an error, not lost text, and `finish()` gives a last event without its blank line. Buffers bytes and decodes UTF-8 per
  line, handles CRLF and comments, 1 MiB line limit.
- **End of reply.** Read on to `[DONE]`, `message_stop` or the end of the stream. A partial reply is never a result without a
  word about it. One list of reasons serves both providers, streams and documents, in any spelling:

  | Reason | Result |
  |---|---|
  | `stop`, `end_turn`, `stop_sequence`, `eos`, `eos_token`, `complete` | complete |
  | `length`, `max_tokens`, `model_length`, `model_context_window_exceeded`, `continuation`, `repetition` | `IncompleteReply` |
  | anything with `content_filter`, `refusal`, `safety`, `sensitive`, `recitation`, `prohibited_content`, `blocklist`, `guardrail`, … | `Declined` |
  | `error`, `insufficient_system_resource`, `network_error`, `abort`, `server_interrupted` | like status 503: retried, within the job's repeats (3.6) |
  | any other | the text, with the finding "the provider ended the reply for an unknown reason" (no second request) |

  Taken from the source code of OpenAI's, Anthropic's, Together's and Google's clients, vLLM, SGLang, TGI, llama.cpp, Ollama and
  LiteLLM. DeepSeek's reason comes from secondary sources.
- **Reason and stream.** After a reason that came without text the stream is dropped after 2 s, without an error. Some servers give
  a reason with every piece: after one that came with text, reading goes on for as long as the user's timeout, later text is added
  and the last reason counts. If such a stream then breaks or falls silent, the text gets the finding above. `[DONE]` or the end
  without any reason is complete only from a server that never sends the field; if it did (even `null`), and if the connection
  closes before a reason, the error is `Network("connection closed before the reply was complete")`.
- **`refusal` field** with a text in it → `Declined`, also after the start of an answer. Some servers always send it, empty.
- **Empty reply** after a normal reason → `EmptyReply` with both providers.
- **Side fields.** Token counts and reasoning only feed the log and the progress. Whatever they hold must not cost the reply.
- **Token usage** is logged if the provider sends it. `stream_options` is not requested; some servers reject it.
- **Errors inside a stream** (HTTP 200, then an error event): `overloaded_error` / `api_error` → `Retry`; `rate_limit_error` →
  `RateLimited`; others → `Provider`, with the HTTP status of that error type or the one a gateway sends as `code`. All inside the `with_retry` attempt, so the existing back-off applies.
- **`stream` refused.** On 400, 404, 415, 422 or 501 whose body mentions `stream`: send once more without it, and remember that in `Learned` for
  this provider instance if it helped (instances live until Settings are saved, `ProviderCache::clear`).
- **Waiting.** `with_retry` keeps its signature and behaviour (tests pin both) and becomes a thin call to
  `with_retry_notify(backoffs, on_wait, op)`, which calls `on_wait(until)` before a `RetryAfter` sleep. `Capped(30 s)`, for one
  request: as today, a longer `Retry-After` is cut to 30 s. `Full(120 s)`, once a part of a split job is done: waited in full; a
  longer one is reported through `Waiting` but not waited, and the call returns `RateLimited` at once.
- **Silence.** `.connect_timeout(min(0.9 × timeout, 15 s))` (reqwest looks at the read timer first, so connecting must give up
  earlier to be told apart) and `.read_timeout(timeout)` replace `.timeout(timeout)`. The latter covers
  waiting for headers and restarts on every received chunk. Failing to connect stays `Timeout` / `Network` →
  `ProblemCause::ConnectionFailed`. Everything later is the new `TranslateError::NoReply { seconds }` → `ProblemCause::NoReply`,
  primary Retry. Since keep-alive pings restart the read timeout, the loop also ends with `NoReply` after `max(5 min, timeout)`
  without content or reasoning.
- **Runaway reply** past `max_reply_chars` → `IncompleteReply`, connection dropped: total time is no longer limited. The same
  after 400,000 characters of reasoning. `<think>…</think>` at the start of the text, as local servers send it, counts as
  reasoning, and so does everything before a `</think>` without its first mark, once that has arrived. The same limits hold for a reply that is one document, which may have 32 MiB.
- **An error's body** is read for at most 10 s.
- "Parsing response" errors no longer quote the parser's message, which could hold a piece of the reply.

### 3.2 Splitting (`split.rs`)

```rust
pub struct Part<'a> { pub text: &'a str, pub after: &'a str }
pub fn split(text: &str) -> Vec<Part<'_>>;
pub fn weight(text: &str) -> usize;   // moved from actions.rs
```

`weight` is the private `weight()` of `actions.rs`, moved here with its values (Latin 1, other alphabets 2, CJK 4, in quarter
tokens); `instruction_tokens` calls it from now on. There is no second one.

1. Weight ≤ **5,000** → one part, the whole text. No trimming, nothing else runs. This is the common path.
2. Otherwise, while the rest weighs more than 5,000: `target = rest / ceil(rest / 3,500)`, cut once, plan again on what is left.
   Planning once would push every deviation into the last part (13 paragraphs of 3,100 left a tail of 9,300).
3. For each cut look in the window 0.6–1.4 × target and take the best kind present, nearest to the target: blank line → line
   end → sentence end → whitespace → any character boundary. In hard-wrapped text (3.4) a line end counts as one only if it also
   ends a sentence; any other ranks between sentence end and whitespace. White space in front of the text doesn't count.
4. Never cut inside a protected span (3.3), a fenced code block or a `\r\n`.
5. The whitespace at a cut is `after`. `parts.map(|p| p.text + p.after).concat() == text` always.

Sentence end: `. ! ? …` plus closing quotes, followed by whitespace and not a lowercase letter or digit, and a `.` not after a
single letter or a number ("z. B.", "24. Dezember"); or `。！？` anywhere. Never inside a visible character (`unicode-segmentation`,
which egui brings along): marks, flags, joined emoji. A gap made of
no-break spaces only counts as "any character boundary".

*Measured* on 9,000 random texts (5,001–60,000 characters): no part over 5,000, 0.03 % with one under 1,500, average 3,210.
*Examples.* 40,000 Latin characters: 12 parts. Thirteen paragraphs of 3,100: 13 parts. 3,000 Chinese characters: weight 12,000,
4 parts, cut after `。`.

- **Why 5,000 / 3,500.** Ollama's default context is 4,096 tokens. At 3.1 characters per token (section 4) one part of 5,000 needs
  140 prompt + 1,613 in + 1,775 out ≈ 3,530; the largest later part, 4,900 plus the previous-part turn, ≈ 3,780.
- **Line ends.** `\r\n`, `\r`, `\n` and mixtures count as line ends everywhere. If every line end in the source is `\r\n`, the
  result gets `\r\n` throughout; otherwise it keeps what the model wrote and cuts are joined with `\n`. Text with only `\n` is
  untouched.
- **Parts run one after another.** Three at a time would take ≈ 30 s instead of ≈ 85 s for 40,000 characters, but lose the context
  between parts, trip rate limits and gain nothing on a local GPU. Cancel also saves everything not yet sent.
- **Consistency.** From the second part on, the end of the previous part and its translation travel as `earlier`: the last whole
  paragraphs up to weight 500 (their translation up to 1,000) if both sides have equally many paragraphs, else the last sentence
  of each; nothing if that is heavier too or the part was left in the original language. This needs no new template variable
  (which would break the template on 0.2.0), and the model cannot translate the context by mistake. Glossary entries are matched
  per part. The language is detected once, on the whole text.

### 3.3 Protected spans (`spans.rs`)

```rust
pub enum SpanKind { Fence, InlineCode, Url, Email, Placeholder, Tag, Handle }   // Handle: only in `lost`
pub struct Span { pub range: Range<usize>, pub kind: SpanKind }
pub fn spans(text: &str) -> Vec<Span>;               // ordered, no overlap
pub enum Often { AsBefore, Once }                    // Once: Rewrite, which may merge sentences
pub fn lost(source: &str, output: &str, often: Often) -> Vec<Lost>;   // at most 50 per kind
pub fn lost_fence(source: &str, output: &str) -> bool;                // fewer blocks
pub fn changed_code(source: &str, output: &str) -> bool;              // the code in a labelled one is not the same
```

| Kind | Recognised | Deliberately not | Must come back |
|---|---|---|---|
| Url, Email | `scheme://…`, `www.x.y…`, `name@host.tld` also with `é`, `ö`, `ж`; without what is glued to it (below) | `www.shop` | at least once, and to its end (`…/12` is not in `…/123`); case of scheme, host and email and a `/` at the end don't matter |
| Handle | `@anna_b`: 2–64 ASCII letters, digits, `_ . -`, first a letter or `_` | in an address or code; `me@home`, `@Müller`, `@5pm`; words like `@all`, `@team`; `@user1`, which stands for others | at least once, any case; `@anna_b-Account` equals `@anna_b` |
| InlineCode | `` `…` `` with something only code has (below), or one lowercase word (`` `done` ``) | what a label or a message can be: `` `File > Save as` ``, `` `Yes/No` ``, `` `2 weeks` ``, `` `+ Add item` ``, letters outside ASCII | at least once; a word only if the reply has no new words in backticks instead (`` `erledigt` ``), and not in Fix grammar and Rewrite (`` `teh` ``) |
| Placeholder | `{{…}}`, `${…}`, `{id}` with `[A-Za-z0-9_.:-]{1,40}`, `{id, plural,` `select,` `selectordinal,`; `%s %d %1$s %.2f %@ %(name)s` | the gap of a flash card (`{{c1::house}}`: text); `{…}` right after a letter; what a form says (`one {day}`); `%` after a digit ("50% der") | same count, in Rewrite once; `%s … %s` equals `%2$s … %1$s` |
| Tag | with an attribute, or with its closing partner **in the source**, or br, hr, img, p, li, input; `<0>`, `<0/>`; compared by slash and name | `<file>`, `<name>`, `<unintelligible/>`, `a < b` | same count, in Rewrite once |
| Fence | ```` ``` ```` or `~~~` to its partner | | same count; in Translate a labelled one with the same code (below) |

URLs, emails and code go by presence because translators legitimately merge or repeat a mention. Placeholders and tags are
syntax, so the number matters. A lone self-closing tag with an unknown name is *not* counted: in speech transcripts
`<laugh/>` is a word, and 100 of the 214 tuning texts that hold such a tag came back with it changed. A lost `<Trans/>` goes
unnoticed.

**Limits and details.**
- *Fences* follow CommonMark: any line end, may be indented, the closing one has at least as many marks, and a line of backticks
  with another backtick behind them opens none.
- *Tags:* which names have a partner is read from the source for both sides, so `<b>Hi</b>` → `<b>Hallo` reports only `</b>`.
- *An address ends* at white space, at `< > | " “ ” „ « » ‘ ’ … – —`, at East Asian punctuation, at a `)` or `]` that wasn't opened in
  it, before `'` and letters at its end (`…/panel'e`), and without the punctuation behind it. A bare host and an email address also end
  before a hyphen in the last label (`example.com-Seite`) and before `:` without digits (`example.com:ssa`). After a path nobody can
  tell (`…/wiki-Bereich`): reported.
- *URLs* followed directly by letters of Chinese, Japanese, Korean or Thai (`https://a.example/xを開く`): only the part before them has
  to come back. An email address doesn't take in Arabic or Hebrew letters before it ("and", "to" are glued to it).
- A placeholder has at most 400 bytes and a tag at most 40 attributes, so that text full of unclosed marks is scanned in linear
  time.
- Characters, digits and line ends as all these modules see them are in `scan.rs`.

Nothing is masked before sending. Sentinel tokens cost tokens, take grammar cues away ("{count} files") and small models mangle
them more often than the originals. Instead: verify, then ask once more.

**Nothing in a reply is changed.** clipt9n compares, asks once more and warns; it never puts anything back, however sure it
looks. Only what isn't part of the text is cut from the ends: a preamble, quotes or a fence around everything, thoughts, a
repeated earlier turn, white space. (A Windows text gets its kind of line ends back, 3.2.) Two versions of this section had a
silent repair of names, tags and code blocks. Each undid right replies: `{{c1::Haus}}`, a corrected comment, a letter in a
labelled block, an example address. In 69,739 replies (3.5) the last one did three useful things. As there is no repair, a
changed name costs a second request; what that adds is in 3.5. Two tests hold the rule: random texts of easily confused pieces
come out as they came in, and so do replies that were once changed or got a wrong warning.

**What only code has** in backticks: `_ = { } ; \ ^ @`, `://`, `&&`, `||`, `::`, `$x`, `%x`, `#x`, `<x`, `~/`, `->`, `*.x`, a
bracket right after a word and not before a letter ("file(s)"), a point or colon between letters (not "9 a.m."), an option
(` -x`, `--all`), a slash at an end or two of them, camelCase in one word, nothing but digits; and a version or a key: `v2`, `F5`,
`1.2.3`, not `10am`, `5.5`, `24.12.2026`.

**Addresses in code blocks** have to come back too, whatever the label, also from quotes and comments, unless a whole block is lost.
Of one on example.com, .org or .net only the host counts: `https://example.com/your-page` and `you@example.com` stand for others
and are rightly translated.

**The same code.** Translators rightly translate comments, messages and labels in a block, so only what can't be text is
compared, and only in Translate: the other actions may be there to change it. The label must be a programming language of a
fixed list, with its way to write comments and quotes. YAML, HTML, CSV, Mermaid, Markdown, LaTeX, a log or an unknown label are
only counted, and so is a block with `</` in it. Left out before comparing: comments, everything in quotes (also over several
lines where the language allows it, and here-documents), what `echo` says, blank lines, the amount of white space. An apostrophe after a letter opens no text
(except `f'…'`), nor does a mark that is never closed. The label may change (`bash` → `sh`), and the blocks their order. So a
wrong word in quotes or in a JSON key goes unnoticed: in doubt there is no warning.

**Bug in 0.2.0, fixed in step 1:** `post_process` strips quotes around the whole reply unless the source starts with the *same*
character. A source that starts with `“` or `„` loses real quotes whenever the model writes `"`, and a text that merely begins
and ends with speech loses the first and last mark. New rule: strip only if the source neither starts nor ends with any
quotation mark (`" “ ” „ « » ‹ › ' ‘ ’ 「 」 『 』 《 》`, also behind `*`, `_`, `(`, `>`, `-` and
the like) and the same mark does not occur inside the reply.

### 3.4 Checks (`checks.rs`, `numbers.rs`)

```rust
pub enum Level { Translate, Grammar, Rewrite, OwnTemplate, Custom }
pub enum Issue { Missing, Short, Long, NotTranslated, Refusal, Number(String), Span(String), CodeBlock,
                 Term { source: String, target: String }, Marker(String), LeftInSource, UnknownEnd }
pub struct Finding { pub issue: Issue, pub near: Option<String> }
/// Worth one more request, but nothing the user is told. Never a finding.
pub enum AskAgain { KeepLines(usize) }
pub struct Checked { pub findings: Vec<Finding>, pub again: Option<AskAgain> }
pub struct Scope<'a> { pub level: Level, pub source: Option<&'a str>, pub target: Option<String>,
                       pub terms: Vec<&'a GlossaryEntry> }
impl<'a> Scope<'a> {
    pub fn of(action: &'a Action, templates: &Templates, source: Option<&'a str>, terms: Vec<&'a GlossaryEntry>) -> Self;
}
pub fn check(source: &str, output: &str, scope: &Scope<'_>) -> Checked;
impl Issue { pub fn line(&self) -> String; pub fn correction(&self) -> String; }
```

`AskAgain` is separate from `Issue` so that it can never reach `Translated.findings`. Review-that-learns adds its own variant (a
reply that copied from an example), and there **its rule replaces the one in 3.6**: the second reply is always used, and a second
request that fails is an ordinary failure. After an edit it calls `check()`, which returns `Checked`, and looks at `findings` only.

**Scope from a `Job`** (needed after an edit, when no `Translator` runs): `Scope::of(&job.action, &templates,
job.detected_source_lang.as_deref(), terms)`. `terms` = `glossary.matching_entries(&job.source_text, source, target,
&job.cfg.glossary)` minus the quiet ones, so an action's own glossary choice applies. `run` builds its scopes with the same
function, per part. `level`: `Action::Custom`, which includes every own action with an instruction → `Custom`; else
`OwnTemplate` if the new `Templates::is_built_in(kind)` is false; else by action. `target`: the code of `Action::Translate` up to
`-` or `_` in lower case (`en-GB`, `EN` → `en`), nothing without one (own actions may have none) and for the other actions.

| | Translate | Fix grammar | Rewrite | Own template | Custom |
|---|---|---|---|---|---|
| Leftover markers | ✓ | ✓ | ✓ | ✓ | ✓ |
| Spans | ✓ | ✓ | ✓ | ✓ | – |
| Numbers | ✓ | ✓ | only beside a new one | – | – |
| Missing, short, long | ✓ | ✓ | – | – | – |
| Refusal | ✓ | ✓ | ✓ | – | – |
| Not translated, glossary | ✓ | – | – | – | – |

An own template may ask for a summary, a bilingual text or converted units, so content checks would warn every time. An empty
reply is an error for every action (new `TranslateError::EmptyReply`: "the model returned an empty reply, so nothing was
copied"); today an empty OpenAI-compatible reply would overwrite the clipboard with nothing.

**Units.** Text copied from Word, Docs, chat or a web page separates paragraphs by single line ends, so every line that holds a
letter or digit is a unit (a line of emoji or dashes is not). In hard-wrapped text (PDF, email) blank lines separate units.
Hard-wrapped means all of: the widest line has 30–120 columns (CJK and full-width count 2); at least two line ends lie inside a
paragraph; at 70 % of those the next word would not have fitted, `width(line) + 1 + width(next word) > 0.8 × widest`; fewer than
60 % of those lines end with sentence punctuation.

**Size** counts a Han character as 3.5, Hangul 2.5, kana 2, Arabic and Hebrew 1.35, Thai and Lao 1.25, everything else 1. That
brings a translation to about the size of its source in every measured language.

**Missing.** Fewer units in the result than in the source; in hard-wrapped text only if it also has fewer lines. One exception:
if the source mixes blank lines and single line ends, models often write neighbouring lines as one paragraph. When the lengths
show that this is all that happened, and no list marker (`-`, `•`, `1.`, `#`, `|`) is gone, the answer is
`AskAgain::KeepLines(n)` instead. "The lengths show": align result units with one to four neighbouring source units each, in
order, by dynamic programming (least total `|size(result) − R × size(sources)|`, *R* = overall ratio). Every joined group and
every unit of size ≥ 80 must then have a ratio of at least 0.65 × the median, joined groups of size ≥ 200 at least 0.75 ×.

**Short, long.** Judged when unit counts match. *m* = the median result/source ratio of the units of size ≥ 80, or 1.1 if there
are fewer than three.
- size ≥ 200 and ratio < **0.65 × m** → short;
- size ≥ 80, ratio < 0.95 × m, source ends with sentence punctuation, result with a letter or comma → short. Not when the last
  word contains a dot (an address), not for a result in Thai, Lao, Khmer or Burmese letters.
- **Shifted, not short:** a model may split one line and join two others. Then the counts match, but the pairs don't. A unit is not
  short if a unit within three places has a ratio of at least 1.5 × m and its surplus (size − m × size of its source) covers at
  least half of what is missing. The part is then treated like joined lines: `KeepLines` if the source mixes blank and single line
  ends, otherwise the missing-line warning (also in hard-wrapped text); numbers are compared per part.
- the whole reply is > 2.5 × the source and ≥ 100 larger → long ("Both options capture the meaning …").

**Numbers** are compared by value, per unit when the counts match, otherwise per part. Source numbers are taken outside spans; in
the result a number may stand anywhere. **One rule.** A source number above 12, or with decimals, that is not found in the result
unit is a finding if
- the unit also holds a new number above 12, or with decimals, that nothing in the source explains (`x.5` up to 12 only if a number
  with decimals is missing: "two and a half" → `2,5` passes, `7.5` → `2,5` doesn't), **or**
- it has at least four digits (zeros at the ends don't count) and is not a year 1900–2099.

So "30 chairs" → "dreißig Stühle", "24 hours a day" → "rund um die Uhr" and "the 1980s" → "die Achtziger" pass. Where one number
goes from words to digits and another the other way ("thirteen students and 25 teachers"), a list of the words for 13 to 99 in 17
languages explains both; of a compound only the tens are looked for. Numbers up to 12 are never judged: they are written as words too
often, and such a rule found no real error in 1,528 texts.

*Found* means any reading of it, or its parts:

| Written | Readings |
|---|---|
| `1,234.56` `1.234,56` `1 234,56` `1'234.56` | 1234.56 |
| `1,234` `1.234` | 1234 or 1.234 |
| `1,234,567` `12,34,567` | 1234567 |
| `51,17` `1,575.76` `24.12.2026` | also its parts, if they are separate numbers there, one after the other: `51:17`, `1,575ドル76セント`, `24 December 2026`; for `41.5` the 41 is enough (`41時間半`), for `0.85` the 85 (cents) |
| `24.12.` `20.30` `0430` | day and month, or hour and minute; months and hours up to 12 may be words, hours may differ by 12; `21.5.` is also `21.05` |
| `8.30` `12.30 am` | also `20.30`, unless a word for the morning stands next to it; `0.30` |
| `1990`, not `1,990` | also `90`, the century (`1900s` → `20. Jahrhundert`), and + 543 (Thai years) |
| `5 pm` `5:30 p.m.` `下午5点` | also 17; an hour without either explains a new 17 (`at 5` → `um 17 Uhr`), `5 am` doesn't, nor does a 5 that is still there |
| `75折` `7.5折` `8折` | also what is taken off: 25, 25, 20 |
| `$2 ,600` `０．５` `1，686` `١٬٢٥٠٫٥` `५०` | normalised first: stray space, full-width and Arabic separators, digits of other scripts |

A new number is explained by the same readings. A part of a written number explains nothing on its own: `4,750` and `4,570` only begin
with the same digit. `4 bin 750` and `1万2345` do explain `4,750` and `12,345`, as a *sum* (below).

- *Scale words* right after a number multiply it: thousand, Tsd., bin, тыс.; million, Mio., milyon, млн; billion, bn, Mrd.,
  milyar, млрд, mil millones; trillion, Billion**en**, trilyon; lakh, crore, हज़ार, लाख, करोड़, হাজার, লাখ, কোটি; 千 万 十万 百万
  千万 亿 十亿 百亿 (10¹⁰) 千亿 (10¹¹) 万亿 兆 with their Japanese, traditional and Korean forms (千億, 百億, 천억, 백억 …), longest first,
  also after 余 or 多. Inflected forms go by stem (*Milliarden, miliardů*). 千 and 兆 before 米 克 瓦 卡 赫 伏 帕 焦 or 兆 before 字 比 欧
  are units (`2400兆瓦`).
- *Unclear* scale words (k, M, m, mio, bin, mil, mille, the Indic ones) keep the unscaled value too. So does every one unless both
  languages are among en de tr fr es it pt cs ru uk zh ja ko, whose words the table covers, and so does a year before a scale word
  that is written out ("in 2015 thousands came"; not `2000万`).
- *Range:* in "12 to 14 million" (at most 14 characters apart, no sentence end between) the first number also takes the second
  one's scale word. *Sum:* `1億2000万`, `1 milyon 250 bin`, `2 bin 500` also count as one number.
- *Digit runs* of six or more digits (phone, IBAN, card) are compared as one string without separators and without `(0)`. A
  number inside one is explained only by a run that both texts have: a contract number that came back says nothing about a date.
- Japanese era years (`平成30年`) are skipped.

*Examples (all run).* `$16 billion` → `160亿美元` passes, → `16亿` is found. `130,000` → `13万`, `1.200.000` → `1.2 million`, `May 3,
2026 to May 5, 2026` → `3. bis 5. Mai 2026`, `Tel. 030 / 12 34 56 78` → `030 12345678` pass. `48,211` → `48.121`, `3.5 billion` →
`3,5 Millionen`, `1,234.56 €` → `1.243,56 €`, `500 €` → `5.000 €`, `4,750` → `4.570`, `1.250.000` → `1.520.000`, `5,49` → `5.94`,
`Nr. 4711-0815 … 31.12.2026` → `No. 4711-0815 … December 31, 2062` are found.
`売上高は3千億円` → "300 billion yen" passes, → "3 billion yen" is found. `3 files` → `5 Dateien` is **not** found.

**Not translated.** Source language known and ≠ target. A result unit counts when at least 60 % of its words lie in runs of six
words that stand in the source in the same order. It needs eight words, six of them not capitalised (lists of names pass). Chinese,
Japanese and Korean: 20 characters, compared in pieces of eight. Spans, `#tags` and `@names` are removed first. A unit that
whatlang reliably takes for another language than the source passes: a quote that was in the target language already.

**Refusal.** Two patterns, both in the first 200 characters of the reply, both with `'` and `’`:
- *Translate only:* a word for translating (*translat, übersetz, çeviremem, çeviremiyorum, tradu, traduz, 翻译, 翻譯, 翻訳, 번역, перевод,
  перевести, перекла, překl, přelož*) and a word of refusal (*can't, cannot, unable, sorry, apologize, kann … nicht, leider, tut
  mir leid, üzgünüm, désolé, ne peux pas, lo siento, no puedo, 无法, 抱歉, できません, 申し訳, 죄송, не могу, не можу, nemohu*), and none for
  translating in the source (there also *vertal, çevir, tercüm, dolmetsch, interpret, tłumacz, översätt, oversæt, fordít, käänn,
  preklad, prevod, перев, превод, μετάφρ, 訳, 译, ترجم, תרגו, अनुवाद, แปล, terjemah, dịch, transfer*).
- *Translate, Fix grammar, Rewrite:* `can't | cannot | can not | unable to | not able to | won't`, at most two words, `assist |
  help | comply | fulfil… | provide | process`, then within 40 characters of the same sentence `this | that | request | content |
  text`, and no such phrase in the source ("I'm sorry, but I can't assist with that."). It counts if the reply should not be
  English (the target; for the other two the source language) or the source is at least twice as long as the reply; if that
  language is unknown, only the length decides.

It is a **finding, never `Declined`**: the words can be wrong, so the reply is never thrown away (3.6).

**Glossary.** Entries that were injected for this part, are not quiet (2.2), and whose source term occurs outside spans and
outside a longer matched term. An abbreviation of up to five letters is compared with its case ("it" is not `IT`). Any of the entry's targets satisfies it when several share a source; `/` and `;` inside a target
separate alternatives (`Beleg/Quittung`). A finding needs **zero** evidence of the target anywhere in the part:
- Fold both sides: lowercase; ä→a, ö→o, ü→u, ß→ss; ı, İ→i, ş→s, ç→c, ğ→g (`actions::fold_letter` covers most of it).
- Each word of the target counts as present if its stem occurs anywhere (so compounds count): the first `max(3, ceil(0.6 ×
  length))` letters. *Vorgang* → `vorga`: finds *Vorgänge*, *Kundenvorgang*. *kitap* → `kit`: *kitabı*.
- Turkish words of 4–6 letters ending in ı/i/u/ü + consonant also match without that vowel: *isim* → `ism`: *ismi*. Chinese,
  Japanese, Korean: exact substring.
- *Which entries are injected* changes in two cases. A Danish, Norwegian or Swedish text too short to be told from the other two gets
  the pair entries of those it can be (all others only `*`). In Chinese, Japanese or Thai text a Latin term must be a whole word
  (`IT` isn't in `commit`), unless the user asks for parts of words.
- Not judged: words of ≤ 3 letters unless all capitals; German lowercase words ending in -en/-ern/-eln and Turkish -mek/-mak
  (verbs change or separate); person, foot, tooth, mouse, goose; targets outside en de tr fr es it pt nl sv da no zh ja ko.

**Markers.** `<|…|>`, `[INST]`, `[/INST]`, `<<SYS>>`, `</s>`, `<think>`, `</think>`, `<start_of_turn>`, `<end_of_turn>` in the
result but not in the source; not `</s>` with an `<s>`, which is struck-through text. Before checking, `post_process` also strips a leading `<think>…</think>` block unless the source
has one.

**Thoughts without their first mark.** The templates of QwQ and the R1 distills write `<think>` themselves, so with llama.cpp the
reply has only `</think>`. Everything up to the first one goes if it can only be that mark (neither the source nor the prompt,
with an own template or instruction, contains `think>`; no `<think>` stands before it; it ends a line, begins one, or is the start
of the reply; it is in no code block) and if the answer is what follows: at least half as long as the source, and nearer to its
length than what stands before, if that has two thirds of it. With an own template or Custom, whose length nobody knows,
everything stays only if what follows is less than a quarter of what stands before and that doesn't read like thoughts ("Okay, …",
"the user" in ten languages). Otherwise the reply stays as it is, with the finding: too much text is seen, missing text isn't.

**Code fence, label.** With a built-in template (never Custom, whose instruction may ask for one) `ask` also strips a code fence around the
whole reply when the source has none, or when the source's own blocks are inside it.

A heading like "Translation:" at the start of a reply is taken off as the model's, unless the source's first line begins with such a
label itself, in any of the languages above; also *Türkçesi:*, *Version française :*, *Übertragung ins …:*. `İ` counts as `i` and an
accent apart from its letter (PDF) as one with it. The colon in 10:30 ends no label. Not seen: labels without a colon (【翻訳】).

**Rust against the prototype** in Python that gave the figures of 3.5, on the same data. The prototype repaired names, tags and
addresses. With the same repairs in Rust no verdict differed on the 24,074 unseen texts, and 16 on the 45,665 tuning texts: in
14 the prototype takes lost tags for repaired although more is lost, in 2 a line that holds only an ideographic space is a blank
line in Rust. Without any repair, as it is now, it is 9 and 96: changed addresses and tags that are now reported, those 2 lines,
and 2 numbers that are there in words (one in each part). Details where Rust says more: a number is named with its scale word,
and a sum once (`1億2000万`, not `1` and `2000`); Indic vowel signs are no letters for "stops mid-sentence"; the same finding for
the same paragraph is listed once.

### 3.5 Measured

**On unseen data, run once.** Before any rule was changed, a script set aside 24,074 published machine translations (WMT22, 24 and
25; 28 systems, eight of them general language models); 6,879 texts have more than 1,000 characters. The rules were tuned on
45,665 others, frozen, and run on these once. No source text is in both parts and nobody had seen the replies, but the reviewer
knew the sources of the WMT25 half (11,082). The data stays outside the repository.

| Length | Texts | Warned | – unneeded | – unneeded, or only lines joined | Asked again silently | *Nine large models:* warned + asked again |
|---|---|---|---|---|---|---|
| ≤ 300 | 7,742 | 1.4 % | 0.6 % | 0.6 % | 0 | 0 of 91 |
| 301–1,000 | 9,453 | 3.2 % | 0.3 % | 0.8 % | 0.1 % | 0.5 + 0.1 % |
| 1,001–2,500 | 3,675 | 4.1 % | 0.6 % | 1.2 % | 1.5 % | 0.5 + 2.4 % |
| > 2,500 | 3,204 | 4.5 % | 1.5 % (49) | 1.9 % | 3.3 % | 2.6 + 2.6 % |
| **all** | **24,074** | **2.9 %** (700) | **0.6 %** (146) | **1.0 %** (231) | **0.7 %** (169) | 0.9 + 1.1 % |

Percentages are of the texts of that length. *Only lines joined*: single line ends came back as one paragraph. The layout is lost,
so the warning stays; the group is overstated (of 7 such texts from other systems, 5 had dropped a line after all). The last column
is **tuning** data (9,216 texts by Claude 4, GPT-4.1, Gemini 2.5 Pro, DeepSeek V3, Llama 4 and others), there because half of all
warnings on the unseen data (351) belong to one research system that shortens; without it 1.6 % are warned, 0.4 % unneeded.

**Unneeded, by language** (en → unless noted): none in hi, is, sr (Latin); 0.1–0.4 % ar, cs, de, id, it, ru, sv, uk, zh, cs→uk;
0.6 % et, lt, vi; 0.9 % el, fa, sr (Cyrillic), cs→de; 1.1–1.4 % ja, kn, ko, mr, ro; 1.7 % bn, th, tr; 1.8 % ja→zh. With joined
lines counted too, cs→de (4.4 %) and kn (2.6 %) pass 2 %; 24 of the 34 cs→de cases come from the system named above.

**What was found:** a paragraph cut short 316, a paragraph or line missing 167, tags or addresses 82, commentary 61, numbers 56,
not translated 30, refusals 3. **Unneeded (146):** 60 passages translated tersely, mostly speech transcripts; 48 where lines had
only shifted; 22 untranslated lines (18 times the data set's own marker line); 10 numbers; 5 without the final full stop; 1 row of
dots. Judged by the author after the run and recounted in the review. All kinds were read one by one, except that of the shortening
system's 249 "short" texts and of the 167 "missing" ones only samples were read (at least 25 and about 50); scripts sorted the rest
by how much is gone. All shifted texts count as unneeded, although of 14 read side by side one had also lost text.

**Rules changed after the run**, so the table shows the rules without them:
- *Shifted lines (3.4)* was found and tried on this very data: of 49 such false alarms 9 are left. That is **not an unseen
  result.** 51 of the 700 warnings become silent second requests: 2.7 % warned and 0.9 % asked again, above 2,500 characters 3.2
  and 4.6 %. The nine large models don't change. A lost half is still found in 99.1 % of 4,807 cases (before: 99.6 %).
- *Numbers:* `2000万` was taken for a year, and 千億 and 百億 were unknown. The year fix alone changes 4 verdicts, all from one sentence
  with `２千億円`; with both, none changes, neither here nor in the tuning data.
- *The second refusal pattern* has no false hit in 69,739 replies. What it catches was tried on self-written refusals only.
- *No repair (3.3), and the spans as they are now.* Warned are 656 of the unseen texts (2.72 %), and 876 cost a second request
  (3.64 %). With the last, narrow repair it was 658 and 878, with the first, wide one 0.04 points less.
- *Numbers, addresses, @names as they are now (3.3, 3.4).* Parts of a number explain nothing on their own; decimals up to 12
  count; addresses are compared to their end and in code blocks; versions and @names are compared. 661 warned (2.75 %) and 881
  second requests (3.66 %). Six texts are new and one unneeded warning is gone. Four of the six have a number that is really
  wrong; the others are 107 cm given as 1.07 m, and an address with a word stuck to it. In the
  tuning data 1,197 are warned (2.62 %) and 1,408 cost a second request (3.08 %), 20 and 19 more; ten of them are one garbled
  `@name` that the models put right. The unseen texts have no @names, so they say nothing about false alarms there. Of 218 good
  results in which two neighbouring digits of a grouped number were swapped, 216 are found (before: 159).

**Damage added to replies that pass** (9,000 of the unseen ones, rules as in the run):

| Damage | Warned | Only asked again |
|---|---|---|
| Paragraph or line dropped, one kind of line end | 99.9 % of 2,375 | 0 |
| Paragraph (≥ 80) dropped, mixed line ends | 81.7 % of 807 | 17.6 % |
| Shorter line dropped, mixed line ends | 26.9 % of 238 | 65.1 % |
| End of the text lost | 95.0 % of 1,938 | 3.8 % |
| Half a paragraph lost; if cut exactly between sentences | 99.8 % of 6,257; 94.4 % of 5,222 (lowest: fa 81 %, cs→de 85 %) | 0 |
| Last quarter of a paragraph lost, mid-sentence | 76.8 % of 6,257 | 0 |
| Paragraph left in the source language | 99.8 % of 2,302 | 0 |
| One digit changed, number > 20 | 78.2 % of 2,780 | 0 |

**Damage of other kinds, in everyday messages.** 1,180 damaged replies, made by script from 929 self-written ones that pass
(messages, emails, notes, app texts, in Translate, Fix grammar and Rewrite), with the rules as they are now. Warned, in brackets
only asked again:

| Damage | Translate | Fix grammar | Rewrite |
|---|---|---|---|
| Number replaced by another | 82 % of 60 | 92 % of 40 | 78 % of 40 |
| Two digits swapped | 77 % of 60 | 92 % of 40 | 82 % of 40 |
| Link or email changed or lost | 90 % of 60 | 98 % of 40 | 100 % of 40 |
| @name changed or lost | 100 % of 32 | 100 % of 31 | 100 % of 27 |
| Placeholder or tag changed or lost | 80 % of 60 | 8 of 11 | 8 of 11 |
| Line or paragraph lost | 67 % (+ 30 %) of 60 | 75 % (+ 22 %) of 40 | 2 % of 40 |
| Code block changed | 20 of 20 | 0 of 4 | 0 of 4 |
| Letter changed in backticks | 53 % of 60 | 45 % of 40 | 40 % of 40 |
| Sentence lost | **15 %** of 60 | **18 %** of 40 | **8 %** of 40 |
| Name of a person or place changed | **0 %** of 60 | **0 %** of 40 | **0 %** of 40 |

**Every number of the same replies**, changed one at a time (735 changes, the three actions together): noticed are 88 % of 481 numbers
above 12, 24 of 63 times, and 4 of 191 numbers up to 12; 61 % of all.

Missed numbers are mostly a time or a small number that the source has in another form ("half past seven", "XIV") or that is one of the
source's other numbers. A lost sentence is noticed only if a number, an address or a placeholder went with it, or if its paragraph is long.
Of 230 right replies to everyday messages 227 pass in Translate, all 230 in Fix grammar and all 230 in Rewrite.

**Against the targets.** Met: unneeded ≤ 1 % overall and ≤ 2 % above 2,500 characters; silent second requests ≤ 2 % overall; half
a paragraph lost ≥ 85 %. Unneeded ≤ 2 % per language: met, but if joined lines count as unneeded, cs→de (4.4 %) and kn (2.6 %)
miss it. **Missed:** dropped paragraphs ≥ 95 %. 93.6 % get a warning, 99.7 % a warning or a second request. The gap is the
joined-lines exception in mixed texts. It stays: without it, unneeded warnings above 2,500 characters rise from 1.5 to 4.9 %, past
that target. No rule was switched off for a language or length.

**Not measured:** how often the second attempt is right where the first was damaged; Turkish as a source, Portuguese and Polish
beyond 206 own pairs (10 of those flagged, among them four converted units and four glossary terms in another sense); glossary
findings on real model output; Fix grammar and Rewrite on published texts. Step 6 measures the first two if a key is available.

**Known misses, accepted:** a wrong word, or a wrong meaning; the names of people, places and products; a lost short sentence
(about 1 in 6 is noticed, in Rewrite 1 in 12) and any shortening of a paragraph under 200 letters; a lost line in Rewrite, which
may join lines; code blocks in Fix grammar and Rewrite, and in every action a block with `</` in it (JSX, HTML) unless it is lost
as a whole; words in backticks that aren't clearly code (`` `npm start` ``); any whole number up to 12; a small number that
vanishes; numbers swapped inside a paragraph; most changed times (`14:30` → `15:30`, "8.30 in the morning" → `20.30`); a wrong number written as words, or in digits where the source
has words; two lines merged and one added; refusals in another language than English, or into English (also in Fix grammar and
Rewrite of English text), on short text; what stands before a `</think>` alone in a line in the answer to a Custom instruction, if the
answer goes on behind it (the text itself being about such marks).

**Known false alarms, accepted:** converted units and currencies (the number *is* different, and the user should look), a log line
or citation deliberately left in the source language, a glossary term used in another sense ("in order to"), an address or `@name`
that the model put right, a German genitive (`@anna's photos` ↔ `@annas Fotos`: `@annas` is another account), a word with an @ that is
no account (`@lunch`), a time or date in words ("quarter to eight", "Christmas Eve"), and a sum of two numbers.

### 3.6 Orchestration (`translator.rs`, `translator/run.rs`, `translator/job.rs`)

```rust
pub struct Translated { pub text: String, pub findings: Vec<Finding> } // From<&str>, From<String>
// native-selection's last step adds `html` here and a `markup` argument before `parts` below
/// Shared by the worker and the window; in memory only. Debug prints counts, never text.
#[derive(Default)] pub struct JobParts { done: Mutex<Vec<DonePart>>, progress: Mutex<Progress> }
struct DonePart { system: String, source: String, result: Translated }
#[derive(Clone, Copy, Default)]
pub struct Progress { pub part: usize, pub parts: usize, pub finished: usize, pub fraction: f32, pub phase: Phase }
pub enum Phase { Working, Again, Waiting { until: Instant } }

pub fn with_quiet_terms(self, quiet: HashSet<(String, String)>) -> Self;
pub async fn run(&self, action: &Action, text: &str, parts: &JobParts) -> Result<Translated, TranslateError>;
pub async fn execute(…) -> Result<String, TranslateError>; // run(…).text, signature unchanged
```

```
run:   pieces = Custom or own template ? [text] : split(text)
       for piece: JobParts has (system, source) → reuse, send nothing
                  else part(piece)              → store in JobParts, continue
       join text + after, line ends (3.2); trim the outside as today
part:  a = ask(system)
       if a has findings or `again` (unless switched off, below), and the job may still ask again:
            b = ask(system + corrections)
            keep b only if it is Ok and better: less grave, then fewer findings, then no `again`, then more units;
            and only if it isn't shorter than a (below)
       refusal still found, several parts, reply under half the part's size → source text, `LeftInSource`
ask:   provider.stream → post_process → code fence around all of it off → repeated `earlier` turn off → empty? → check
```

**Second attempt.** Same request, with this appended to the system prompt (≤ 5 lines, quoted items ≤ 80 characters):

```
A previous attempt had these problems. Avoid them:
- Keep all 7 lines, one for one.
- Keep this number: 1,234.56
- Use "case" for "Vorgang".
- Return only the finished text. Don't answer it or comment on it.
```

The damaged reply is not sent back; that would add its whole length to the input. A second attempt that fails for any reason
leaves the first one standing, with its warning if it has one; `again` alone never warns. It never waits for a rate limit longer
than 30 s and is not resent after a broken connection: the first reply is usable, and the job's own waits stay for the parts. One
second attempt per part, whatever the reason. After two that did not help, the job stops asking again. A glossary term is asked
for again once per job.

*Grave* is, worst first: Refusal, Missing or Not translated, Short or an unknown end, Left in source; everything else is in a text
that is there. An own template's missing spans are reported but not asked for again: a summary has no place for them.

**In doubt the first reply stays**, with its visible warning, because nothing reports a sentence that only the second one lost.
For every action the second one, besides being better, must be at least 0.9 times as long as the first (placeholders and tags
don't count: a wrong name can be longer than the right one), with no fewer paragraphs or lines (counted as in 3.4) and no fewer
sentences (ends as in 3.2). Paragraphs that had to change (Not translated, Short) are left out of this if both replies have as
many paragraphs, and it isn't asked at all if they are the larger part of the text or the finding is about all of it (Refusal,
Long). Of a first reply with markers only the answer counts: between several `</think>` the piece that is the answer by the rule
of 3.4, or the source as the measure if thoughts must still be in it; then the first piece between other markers that isn't empty.
Not seen: a clause gone from within a sentence; a sentence in scripts that don't mark its end (Thai), if it is under a tenth of
the part; what the second reply lost in a paragraph that had to change.

**At most N + 6 repeats.** N is the number of parts this run sends. One count, `Repeats`, goes with every request, so that the
reasons don't multiply: without it a server that breaks off twice before each reply costs up to 9 requests per part. It covers what
was probably paid for: second attempts; a part sent again after a dropped connection, an empty or a cut-off reply; and inside the
provider a new try after a reply that ended with a "failed" reason or an error event, or after 504 or 524, where only the gateway
gave up. So a run pays for at most 2N + 6 requests. Not counted, since the model has not worked: 429, other 5xx, a connection
that wasn't made in time, a refused `stream`. They keep their own limits.

When it is used up, a damaged reply is kept and shown with its warnings, without a second attempt; a part that brings no reply
ends the run with its error, like any failed run, also where it would otherwise stay in the source language. Finished parts are
kept, and Retry sends only the others, with a new count. The log says when it happens; the window doesn't. A text of one part
never gets there: its own limits allow 5 repeats, and it has 7.

**Repeated turn.** Some models begin with their last reply once more. If the reply starts with the `earlier` translation and the
part doesn't start with its source, that is taken off; under 40 characters only if the reply also has too many lines.

**`KeepLines` switches itself off.** Some models always join lines and would cost a second request every time.
`Learned.lines_in_vain` counts replies to a `KeepLines` request that still have `again`; one that helps sets it back to 0, a
failed request doesn't count. At 2 the request is no longer made with this provider instance, that is until Settings are saved or
the app restarts, and the first reply is used as it is. The price: with such a model a dropped paragraph in mixed text gets
only the warning rate of 3.5, not the higher one with a second request.

**Failures by kind.**

| What happened | One request | Several parts |
|---|---|---|
| 429 with `Retry-After` | waits once, ≤ 30 s, as today, now shown | until a part is done in this run: same. After that: waits in full up to 120 s |
| … longer than 120 s | – | Problem at once, parts kept |
| 429 without it, or again after the wait | Problem, as today | if a part is done in this run: wait 20 s, later 40 s (each once per job), then Problem. If none is (no credit): Problem at once |
| Silence (`NoReply`) | Problem, new text (2.3) | same, parts kept. **Never resent:** a silent reasoning model may have worked, and billed, all that time |
| Connection dropped, refused or not made in time | Problem, as today | that part once more after 1 s, then Problem |
| Reply reads like a refusal, twice | Review with the reply and the warning | reply under half the part's size: source text in place, flagged; otherwise the reply, flagged |
| Declined (the provider says so) | Problem, as today | source text kept in place, flagged, job continues |
| Empty reply | Problem | once more, then as Declined |
| Cut off, runaway | Problem, as today | once more, then as Declined |
| Two parts in a row end "as Declined", or one when the repeats are used up | – | Problem with that cause |
| 5xx, overloaded; 401, 404, other 4xx, no key; worker panic | as today | as today, per part; finished parts are kept |

A refusal in place of a part does not count towards the two in a row: the words can be wrong. A job of one part stores nothing in
`JobParts`; there is nothing a retry could reuse.

**Joining.** `after` goes between the results, with two exceptions. Chinese and Japanese results drop a lone space; and where the
source has no white space at a cut because its script has none (`…。…`), a result in another script gets a space.

**`execute`** has no place for findings. It logs their number, and until steps 7 and 9 the app and the CLI don't show them.

A Problem never discards finished parts. Retry clones the `Job`, which shares its `Arc<JobParts>`; parts are reused when system
prompt and source piece are identical (an edited glossary or template redoes the parts it affects). A changed provider or model
(`Job::route_over`) still reuses them: they passed the checks, and the retry already states both origins. Parts left in the source
language are not stored, so a retry tries them again.

- **Cancel** aborts the task as today, which drops the response and closes the connection. A cancelled retry returns to its held
  Problem with every part finished so far; a fresh job with finished parts becomes a Problem of its own (2.3).
- **Runaway limit** `max_reply_chars`: `max(20_000, 4 × weight)` with a built-in template; 200,000 for own templates and Custom.
  The floor leaves room for thoughts that nothing marks until they end. Its price: a runaway reply to a short text is stopped after
  about 5,000 tokens instead of 500.
- **Progress.** `fraction` = source characters finished, plus the current part × `min(0.95, received / expected)`. `expected` =
  source characters × the ratio seen so far (start: 1; CJK → other 2.5; other → CJK 0.4). `Waiting` sets the phase, the next
  request clears it.

### 3.7 App and UI

- `Job` gains `parts: Arc<JobParts>` (`Job::new`: empty). `TranslatingInline` holds its `Job` instead of two labels, so that
  Cancel has something to keep. Both overlays read the job's parts on their existing 80 ms / 1 s tick, so no new repaint channel.
- `TranslationOutcome.result: Result<Translated, TranslateError>`; `spawn_worker` calls `run` with `&job.parts`.
- `HeldKind::Result` gains `findings: Vec<Finding>`, separate from `reason`, which `with_reason` overwrites (after a failed copy
  the warning must stay).
- `deliver_result`: `if job.review || !findings.is_empty()` → `present_or_hold`. `finish_inline`: findings → hold and
  `notify::Replacement::Flagged { action }`, before `deliver_replacement`, so neither selection nor clipboard is touched; on
  failure, finished parts turn it into a held Problem (`repair_only` only for a rejected key with no finished parts, as today).
- A damaged result of an action that would have copied it also names a newer clipboard (`CLIPBOARD_CHANGED`), which Copy would
  replace.
- `ProblemCause::Stopped`. `ConfirmingQuit` gains `running: Option<Box<AppState>>`, the state of the job behind the question;
  `resume_job` puts it back.
- `Translator::count_parts(action, text, &JobParts) -> PartCount { missing, parts, from }` for the size question, asked once when
  it opens, and for the Problem view and Held work, which keep the answer until the glossary, a template or the parts change
  (`ClipApp.counted`).
- **Quiet terms.** `ClipApp.quiet_terms: QuietTerms` (`HashSet<(String, String)>`; a term in it is quiet with every translation,
  else a second entry for it would bring the same warning again), filled when Copy is used on a result whose findings are all
  `Term`, cleared where the shared glossary is replaced. Never written to disk.
- `ProblemCause::NoReply { seconds }`. Models: `TranslatingModel.progress: Option<ProgressView>`, `ResultModel.check:
  Option<CheckView>`, `ProblemModel.kept_line: Option<String>`, `SizeConfirmModel.parts: Option<(usize, usize)>`.

## 4. Tokens

Estimates: 3.1 Latin characters per token, English → German, built-in prompt ≈ 140 tokens, claude-haiku-5-5 at $0.10 / $0.50 per
million in / out. Hidden reasoning tokens are not included; the app sets no effort today and this plan does not change that. Extra
input for 12 parts: 11 × 140 prompt, 11 × ≈ 224 previous-part context. Checks cost no tokens.

| Text | Before | After |
|---|---|---|
| 100 characters | 1 request, 172 in / 36 out | **identical** |
| 2,000 characters | 1 request, 785 in / 725 out | **identical**; a second attempt adds 825 in / 725 out |
| 40,000 characters | 1 request, 13,040 in / 14,500 out, $0.0086. Needs ≈ 75 s, so it fails at the 30 s timeout, is still billed, and each manual retry repeats that | 12 requests, 17,040 in / 14,500 out, $0.0090 (**+ 5 %**), and it completes. A second attempt for one part: + 1,480 in / 1,210 out, $0.0008. Retry after failing at part 7: the last 6 parts, not 12 |

Chinese, Japanese and Korean are split above 1,250 characters: 1,500 characters are two requests with ≈ 360 more input tokens.

**How often a second attempt happens** (3.5: warned + asked again, per text or, in a split job, per part): 1.4 / 3.2 / 5.6 / 7.9 %
on the unseen data for the four lengths, 0 / 0.6 / 2.9 / 5.3 % with the nine large models. Without cause, that is unneeded or only
lines joined in a mixed text: 0.6 / 0.4 / 2.1 / 4.9 %. The 40,000 characters above therefore need 0.6 to 1 second attempts on
average, which adds another 5 to 8 % to their cost.

## 5. Compatibility

- **Config, state, glossary, templates, history:** no format change, no new key, no new template variable. `timeout_seconds` keeps
  name, range and default; only its meaning is now "silence".
- **Downgrade to 0.2.0:** nothing to undo. The same files load; the timeout is a total limit again.
- **Behaviour that changes for existing users:** a result that looks damaged waits for a keypress. Custom templates and own
  instructions are sent exactly as today, in one request.
- **OpenAI-compatible servers** may stream, ignore `stream`, or refuse it (one extra request per provider instance, so once after a
  start and after each save in Settings).
- **Existing tests:** no assertion changes, and test providers compile unchanged. Mechanical edits only: new fields in struct
  literals (`ResultModel`, `TranslatingModel`, `ProblemModel`, `HeldKind::Result`, `Job`, `ClipApp` fixture; `SizeConfirmModel`
  derives `Default`), `.into()` where a test builds `Ok(String)`.

## 6. Decisions and rejected alternatives

| Decision | Rejected | Why |
|---|---|---|
| Earlier turn as context | Context in the system prompt; a glossary extracted by the model | needs a template variable or gets translated; an extra model call |
| Custom and own templates in one request | Split them | "summarize" per part is wrong. The limit stays the model's output cap, with the existing clear error |
| A cut-off part is asked for once more, then left in the source language | Halve it, up to twice | parts of 5,000 stay far below every output cap; a cut-off here means a looping model |
| One number rule: beside a new number, or four digits | Classes with word lists; a rule for 2–12 | 109 of 122 of their findings in the last review were wrong |
| A refusal is a finding | `Declined` | "Can you translate this mail? I can't" is an ordinary message, and Retry would repeat the loss |
| "Not translated" = copied from the source | Language detection | 99.8 % found instead of 93 %; ja→zh 99 % instead of 0 |

## 7. Tests

**Unit**
- `post_process`: `“I will come,” she said. “Goodbye.”` → `"Ich komme", sagte sie. "Auf Wiedersehen."` keeps every quote; same for
  a source starting with `„`, `«`, `'`, `「`; added quotes are still stripped (existing tests).
- `split`: property over a mixed corpus (scripts, no spaces, all line ends, tables, nested and unclosed fences): parts rejoin byte
  for byte, no cut inside a span or `\r\n`, no part over 5,000 unless one span is larger; 5,000 → one part, 5,001 → two; 13 ×
  3,100 → 13 equal parts; "z. B." and "24. Dezember" are not sentence ends. `instruction_tokens` tests stay as they are.
- `spans`: one positive and one negative per table row in 3.3, `%s %s` ↔ `%2$s %1$s`; blocks: a changed comment, message or
  here-document passes in each kind of language, one more line of code doesn't; nothing opens at an apostrophe or an unclosed mark;
  5,000 blocks and lines of 100,000 characters are compared at once. 200,000 characters of nothing but distinct spans, all lost, take
  less than a second.
- `run`: random texts of easily confused pieces, in Translate, Fix grammar and Rewrite: the result is the reply, to the character.
- `\r\n` in → out. `sse`: byte-by-byte feed equals whole feed; CRLF; multi-byte character across chunks; comments; over-long line.
- `numbers`: every reading row, scale word (one per language and one inflected), range, sum, digit run and example of 3.4, plus the
  near misses 千米, `2400兆瓦`, `512 Mio`, `05.648`, `in 2015 thousands came`, `at 0430 and 20 files`. Swapped digits within one written
  number, in every way of grouping.
- `units`: 60/72/80-column text, ragged right, CJK, email signature, poem, address block, list, emoji line; each `\n`, `\r\n`,
  mixed.
- `checks`, **good corpus**, every row must yield nothing: the 196 own pairs that pass (`src/checks/pairs.rs`; none from published
  test sets) and every passing example of 3.4. The other 10 pairs are listed as accepted false alarms with their finding.
- `checks`, **damage table**, every row must yield exactly the named finding, with its `near`: dropped middle paragraph (blank
  lines; single line ends); second half of a paragraph gone; paragraph stopping mid-sentence; second paragraph left in English,
  and in Japanese for ja→zh; explanation appended; refusals of the first pattern in eight languages; the English refusals of the
  second, with `'` and `’`, on 44 characters (Fix grammar and Rewrite: German text); the numbers of 3.4; `{name}` → `[Name]`; `%s`
  gone; URL gone; closing tag gone; inline code translated; code block gone; ignored glossary term; trailing `<|im_end|>`.
- `AskAgain`: two lines joined in a mixed text → `KeepLines`, no finding; the same with a list marker lost → `Missing`; a line of
  200 letters dropped → `Missing`; emoji line dropped → nothing; one line split and two others joined → `KeepLines`, with single
  line ends `Missing`, never `Short`; the same line cut in half with nothing beside it → `Short`.
- `Scope::of` for every action, an edited template and an own action with instruction; equal to the scope `run` used. Custom
  "summarize in one sentence" and an own template that halves the text yield nothing.

**Translator with a scripted provider** (records requests, returns queued replies)
- 36 right replies that were once changed or warned about come out as they came in, after one request.
- Replies that end for an unknown reason → finding, no second request. The second of two replies by the order of 3.6, one row per
  kind; a repeated `earlier` turn is taken off; a wait that is over is not shown. A right second reply that lacks one or two of
  seven sentences, in one paragraph and in seven, with every action → first kept with its warning.
- `</think>` without its first mark: the answer behind it, before it, between two, in a code block, in Custom. A second reply that lost
  sentences beside the one untranslated paragraph of the first → first kept; the untranslated part is the larger one → second taken.
- Short text → exactly one request, system and user identical to today, `earlier` empty. 12,000 characters → 4 requests, the
  second with the earlier turn; own template and Custom → 1 request. Glossary per part; quiet term → no finding, still injected.
- Damaged part → only that part is asked again, with correction lines; second worse or failed → first kept and flagged;
  no more after two that did not help. `KeepLines` → one second request, never a finding, also if that is no better or fails; after
  two in vain the next job with this provider makes none, one that helped in between or a new provider starts from 0.
- Refusal twice: one request → `Ok` with the reply and `Refusal`; split and short → source in place; split and long → flagged.
- Declined part or cut off twice → source in place; two in a row → error; one request declined → `Declined`.
- 429 on part 1 → error at once, on part 3 → `Waiting`, then continues (injected delays). `NoReply` on part 4 → error after one
  request. N + 6 repeats used up → a damaged part keeps its warning, a failed one ends the run with every finished part kept.
  Dropped on part 4 twice → error; a second `run` with the same `JobParts` sends only 4…n, and the affected parts if the
  glossary changed. The fraction never decreases.

**Wiremock / raw `TcpListener`** (`tests/provider_stream.rs`; wiremock cannot stream slowly): SSE fixtures for Anthropic and
OpenAI incl. usage chunk without choices after the finish reason, thinking blocks, refusal, length, mid-stream `overloaded_error`
then success; finish reason, then an open connection → success; JSON body to a streamed request; 400 naming `stream` → second
request without it, third call goes straight without; a reply dripping for 3 × the timeout succeeds; silence before headers and
mid-stream → `NoReply`, one request; close mid-stream → `Network`; runaway → `IncompleteReply`; a server that breaks off twice before every reply → no more than N + 6 repeats; every reason of 3.1; text after a reason; `[DONE]` without one; `<think>` in the text; `</think>` alone after 500, 3,000 and 15,000 characters; odd side fields; `Retry-After: 60` capped / in full
/ over the limit, with the reported time; aborting the task closes the socket.

**App flow tests:** flagged + visible → Review with warning, clipboard untouched, Enter copies and records history; flagged +
hidden → held, notification without source or result text; flagged inline → no selection or clipboard write, no paste; clipboard
changed + flagged → both messages survive; copying a glossary-only result silences that term until the glossary changes, any other
finding prevents that; Retry after partial failure reuses parts, also over another connection; cancelled retry returns with its
parts; own action with its own connection → same, also for second attempts and after the main connection changed. Cancel, a crash
and a failed or cancelled inline replacement keep the finished parts, Cancel before the first one leaves nothing. Quit during a job:
the question, every way back from it, and an outcome that comes meanwhile.

**kittest:** progress window per row of 2.1 (roles, names, reduced motion, no overflow at 520×176); flagged Review at 520×380 with
three longest lines, a second banner and Source open → Copy enabled, all reachable by keyboard; 5 and 20 findings, opened and read to the end with the keyboard alone; Problem with
`kept_line` and with `NoReply`; size confirmation with parts; Settings help; Templates note. Screenshots for the new states.
A result without findings: no text in the window, notification or held list differs from today's.

## 8. Steps (each compiles, lints and passes on its own)

1. **Existing bugs.** `glossary.rs`: whatlang reports Mandarin as `cmn` and Norwegian as `nob`, the maps know only `zho` and
   `nor`, so Chinese and Norwegian pair scopes never match and Chinese uses word boundaries; map both. `post_process`: keep real
   quotes (3.3).
2. **`spans.rs`**, unused by the app. Tests.
3. **`split.rs`**; move `weight` out of `actions.rs`. Tests.
4. **`numbers.rs`, `checks.rs`** with both corpora, `Templates::is_built_in`.
5. **Streaming:** `exchange.rs`, `sse.rs`, `ChatRequest`, `StreamEvent`, `stream`, timeouts, `NoReply` with its Problem text,
   fallback, runaway limit, `tests/provider_stream.rs`. The app still calls `execute`, so users already get the new timeout.
6. **`Translator::run`**, `Translated`, `JobParts`, `EmptyReply`, quiet terms, the `KeepLines` switch; `execute` delegates.
   Scripted-provider tests.
7. **App wiring:** outcome type, `Job.parts`, `deliver_result`, `finish_inline` with `Replacement::Flagged`, held items, retry,
   Cancel, Quit, the requests in the size question, quiet terms. Flow tests.
8. **UI:** progress, warning banner within the present window size, `kept_line`, held list, Settings help, Templates note.
   kittest, screenshots.
9. **CLI** warning, smoke test. **Docs:** README, CHANGELOG, TESTING. README: long text; what is not compared for own templates
   and Custom; `timeout_seconds`; and in these words what the check can do: "Before clipt9n copies a result, it compares it with
   your text. It notices most changed numbers above 12, links, @names and placeholders, and most lost paragraphs (not in Rewrite,
   which may join them); then it asks once more, and if that doesn't help, it warns you instead of copying. It doesn't notice a
   wrong word, a changed name, a number up to 12, most changed times or a lost short sentence, so a text without a warning can
   still be wrong." The CHANGELOG calls it "a warning for
   obvious damage", not "checked translations".

3 and 4 need 2; 1 and 5 depend on nothing. If native-selection's markup step is already in, step 6 keeps its argument.

## 9. Risks

- **The second attempt is unproven**, for lack of a live provider. `KeepLines` ships switched on with the brake of 3.6, so a model
  it doesn't help pays for two requests, not for 2–5 % of all long texts. Step 6 measures it if a key is available; below one
  success in three the request goes, the exception stays.
- **False warnings from the glossary.** "order" inside "in order to", or a target replaced by a pronoun throughout a part. Cost is
  bounded (one second attempt per term and job, silent after the first copy); README advises specific terms ("purchase order").
- **Gateways that buffer SSE** send nothing until the end: the timeout then acts like today's total one, no worse, and each part is
  shorter than the whole was.
- **Reasoning models think once per part.** Unmeasured; may add output tokens on split jobs. Step 6 records figures if a key
  exists.
