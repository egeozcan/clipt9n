use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;

use super::*;
use crate::checks::{Finding, Issue};
use crate::glossary::GlossaryEntry;
use crate::llm::templates::render;
use crate::llm::{ChatReply, ChatRequest, Learned, MaxWait, OnEvent, StreamEvent};
use crate::markup::Template;

/// What was sent.
#[derive(Debug, Clone, PartialEq)]
struct Sent {
    system: String,
    earlier: Vec<(String, String)>,
    user: String,
    max_reply_chars: usize,
    max_wait: MaxWait,
}

/// What comes back.
enum Reply {
    /// The text in another "language", with nothing missing.
    Good,
    Text(String),
    /// The text, after which nobody knows whether that is all.
    Doubtful(String),
    Fails(TranslateError),
    /// `RateLimited` after the server asked to wait this long.
    Wait(Duration),
    /// The text, after a wait the server has asked for.
    Resumes(String),
}
use Reply::{Doubtful, Fails, Good, Resumes, Text, Wait};

/// Answers from a script, and with a good reply once that is used up.
#[derive(Default)]
struct Scripted {
    replies: Mutex<VecDeque<Reply>>,
    sent: Mutex<Vec<Sent>>,
    learned: Learned,
    /// The job whose progress is recorded with every event.
    watched: Mutex<Option<Arc<JobParts>>>,
    seen: Mutex<Vec<Progress>>,
}

impl Scripted {
    fn new(replies: impl IntoIterator<Item = Reply>) -> Self {
        Self {
            replies: Mutex::new(replies.into_iter().collect()),
            ..Self::default()
        }
    }

    fn then(&self, replies: impl IntoIterator<Item = Reply>) {
        self.replies.lock().unwrap().extend(replies);
    }

    /// Everything sent since the last call.
    fn sent(&self) -> Vec<Sent> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }

    fn look(&self) {
        if let Some(parts) = &*self.watched.lock().unwrap() {
            self.seen.lock().unwrap().push(parts.progress());
        }
    }
}

#[async_trait]
impl LlmProvider for Scripted {
    async fn complete(&self, _: &str, _: &str) -> Result<String, TranslateError> {
        panic!("a job streams its replies");
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        let earlier = request.earlier.iter();
        self.sent.lock().unwrap().push(Sent {
            system: request.system.into(),
            earlier: earlier
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            user: request.user.into(),
            max_reply_chars: request.max_reply_chars,
            max_wait: request.max_wait,
        });
        self.look();
        let reply = self.replies.lock().unwrap().pop_front();
        match reply.unwrap_or(Good) {
            Good => {
                let reply = foreign(request.user);
                for part in 1..=4 {
                    on(StreamEvent::Text(reply.chars().count() * part / 4));
                    self.look();
                }
                Ok(reply.into())
            }
            Text(text) => Ok(text.into()),
            Doubtful(text) => Ok(ChatReply { text, sure: false }),
            Fails(error) => Err(error),
            Resumes(text) => {
                on(StreamEvent::Waiting {
                    until: Instant::now(),
                });
                self.look();
                on(StreamEvent::Resumed);
                self.look();
                Ok(text.into())
            }
            Wait(time) => {
                let until = Instant::now() + time;
                on(StreamEvent::Waiting { until });
                self.look();
                Err(TranslateError::RateLimited)
            }
        }
    }

    fn learned(&self) -> Option<&Learned> {
        Some(&self.learned)
    }
}

/// Another word for every word, with the same length.
fn foreign(text: &str) -> String {
    let turned = |c: char, a: u8| char::from((c as u8 - a + 13) % 26 + a);
    text.chars()
        .map(|c| match c {
            'a'..='z' => turned(c, b'a'),
            'A'..='Z' => turned(c, b'A'),
            c => c,
        })
        .collect()
}

/// About 3,000 letters each, so that every one becomes a part.
fn chapter(name: &str) -> String {
    let sentence = format!("The {name} chapter tells how the two of them walked along the river. ");
    let paragraph = sentence.repeat(6).trim_end().to_string();
    vec![paragraph; 7].join("\n")
}

fn chapters(names: &[&str]) -> String {
    let chapters: Vec<String> = names.iter().map(|name| chapter(name)).collect();
    chapters.join("\n\n")
}

const FIVE: [&str; 5] = ["first", "second", "third", "fourth", "fifth"];

fn translate() -> Action {
    Action::Translate {
        code: "de".into(),
        label: None,
    }
}

fn entry(source: &str, target: &str) -> GlossaryEntry {
    GlossaryEntry {
        source: source.into(),
        target: target.into(),
        languages: vec!["*".into()],
        note: None,
    }
}

/// Everything a run needs besides the provider.
struct Setup {
    config: Config,
    templates: Templates,
    glossary: Glossary,
    quiet: QuietTerms,
    markup: Option<Template>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            config: Config::default(),
            templates: Templates::built_in(),
            glossary: Glossary::empty(),
            quiet: QuietTerms::new(),
            markup: None,
        }
    }
}

impl Setup {
    /// `html` is the formatting of `text`.
    fn formatted(mut self, html: &str, text: &str) -> Self {
        self.markup = Some(crate::markup::parse(html, text).unwrap());
        self
    }

    fn with_terms(entries: &[(&str, &str)]) -> Self {
        let entries = entries.iter().map(|(a, b)| entry(a, b)).collect();
        Self {
            glossary: Glossary::from_entries(entries).unwrap(),
            ..Self::default()
        }
    }

    fn with_template(kind: TemplateKind, source: &str) -> Self {
        let path = std::path::Path::new("own.j2");
        let templates = Templates::built_in().with_source(kind, source, path);
        Self {
            templates: templates.unwrap(),
            ..Self::default()
        }
    }

    async fn run_with(
        &self,
        provider: &Scripted,
        action: &Action,
        text: &str,
        parts: &JobParts,
    ) -> Result<Translated, TranslateError> {
        Translator::new(&self.config, provider, &self.templates, &self.glossary)
            .with_quiet_terms(self.quiet.clone())
            .with_pauses(Duration::from_millis(1))
            .run(action, text, self.markup.as_ref(), parts)
            .await
    }

    async fn run(&self, provider: &Scripted, text: &str) -> Result<Translated, TranslateError> {
        self.run_with(provider, &translate(), text, &JobParts::default())
            .await
    }
}

fn issues(result: &Translated) -> Vec<Issue> {
    result.findings.iter().map(|f| f.issue.clone()).collect()
}

fn left(near: &str) -> Finding {
    Finding {
        issue: Issue::LeftInSource,
        near: Some(near.into()),
    }
}

// ===================================================================
// One request
// ===================================================================

#[tokio::test]
async fn a_short_text_is_one_request_with_the_plain_prompt() {
    let setup = Setup::with_terms(&[("river", "Fluss")]);
    let provider = Scripted::new([Text("Sie gingen am Fluss entlang.".into())]);
    let text = "  They walked along the river, and nobody said a word.\n";
    let result = setup.run(&provider, text).await.unwrap();
    assert_eq!(result, "Sie gingen am Fluss entlang.".into());

    let block = crate::glossary::format_block(&[&entry("river", "Fluss")]);
    let context = TemplateContext::for_translate("Deutsch", &block);
    let context = context.with_source_language(Some("English"));
    let system = render(&setup.templates, TemplateKind::Translate, &context).unwrap();
    assert_eq!(
        provider.sent(),
        [Sent {
            system,
            earlier: vec![],
            user: text.into(),
            max_reply_chars: 20_000,
            max_wait: MaxWait::Capped(Duration::from_secs(30)),
        }]
    );
}

#[tokio::test]
async fn an_empty_or_declined_reply_is_an_error() {
    let setup = Setup::default();
    for (reply, empty) in [
        (Text(" \n".into()), true),
        (Text("<think>Hm.</think>\n".into()), true),
        (Fails(TranslateError::Declined), false),
    ] {
        let provider = Scripted::new([reply]);
        let error = setup.run(&provider, "Hello there.").await.unwrap_err();
        assert_eq!(matches!(error, TranslateError::EmptyReply), empty);
        assert_eq!(matches!(error, TranslateError::Declined), !empty);
        assert_eq!(provider.sent().len(), 1);
    }
}

#[tokio::test]
async fn a_box_around_the_reply_is_removed_unless_it_may_be_wanted() {
    let setup = Setup::default();
    let boxed = "```text\nHallo zusammen.\n```";
    let custom = Action::Custom {
        instruction: "Put it into a code block".into(),
    };
    for (action, reply, expected) in [
        (translate(), boxed.to_string(), "Hallo zusammen."),
        (
            translate(),
            format!("<think>Hm.</think>\n{boxed}"),
            "Hallo zusammen.",
        ),
        (
            translate(),
            format!("Here is the translation:\n\n{boxed}"),
            "Hallo zusammen.",
        ),
        (custom, boxed.to_string(), boxed),
    ] {
        let provider = Scripted::new([Text(reply)]);
        let parts = JobParts::default();
        let result = setup.run_with(&provider, &action, "Hello everyone.", &parts);
        assert_eq!(result.await.unwrap(), expected.into());
    }
}

/// The template of some local models writes `<think>` itself.
#[tokio::test]
async fn thoughts_without_their_first_mark_are_dropped() {
    let thoughts = "The user wants German. \"Hallo\" fits.\n\nThat's it.";
    let custom = |instruction: &str| Action::Custom {
        instruction: instruction.into(),
    };
    let source = "Hello everyone, and thank you for coming.";
    let german = "Hallo zusammen, und danke, dass ihr da seid.";
    let own = Setup::with_template(TemplateKind::Translate, "Two words, please.");
    let own_think = Setup::with_template(TemplateKind::Translate, "Say <think> first.");
    let built_in = Setup::default();
    for (setup, action, answer, dropped) in [
        (&built_in, translate(), german, true),
        (&built_in, custom("Into German"), german, true),
        (&built_in, custom("In a word"), "Dank", true),
        (&own, translate(), "Hallo, danke.", true),
        (&own_think, translate(), "Hallo, danke.", false),
        (&built_in, custom("End with </think>"), german, false),
        // Too little for a translation of all of it.
        (&built_in, translate(), "Hallo.", false),
    ] {
        let reply = format!("{thoughts}\n</think>\n\n{answer}");
        let provider = Scripted::new([Text(reply.clone()), Text(reply.clone())]);
        let parts = JobParts::default();
        let result = setup.run_with(&provider, &action, source, &parts);
        let result = result.await.unwrap();
        if dropped {
            assert_eq!(result, answer.into(), "{action:?}");
            assert_eq!(provider.sent().len(), 1);
        } else {
            assert_eq!(result.text, reply, "{action:?}");
            assert_eq!(issues(&result)[0], Issue::Marker("</think>".into()));
        }
    }
}

/// With an own instruction nothing reports missing names.
#[tokio::test]
async fn names_count_where_nothing_else_reports_them() {
    let action = Action::Custom {
        instruction: "Use the informal form".into(),
    };
    let names =
        "Hello {{first_name}} {{last_name}}, the code for the door of your house is {{code}}.";
    let first = format!("{names}<|im_end|>");
    let provider = Scripted::new([
        Text(first.clone()),
        Text("Hello, the code for the door of your house is.".into()),
        Text(first.clone()),
        Text(names.into()),
    ]);
    let setup = Setup::default();
    for expected in [&first, names] {
        let parts = JobParts::default();
        let result = setup.run_with(&provider, &action, names, &parts);
        assert_eq!(result.await.unwrap().text, expected);
        assert_eq!(provider.sent().len(), 2);
    }
}

/// A changed name is asked for again and then reported, but never put back:
/// nobody can be sure that it is damage.
#[tokio::test]
async fn a_changed_placeholder_is_not_put_back() {
    let text = "Hello {{name}}, see you.";
    let changed = "Hallo {{Vorname}}, bis bald.";
    let right = "Hallo {{name}}, bis bald.";
    let provider = Scripted::new([Text(changed.into()), Text(right.into())]);
    let result = Setup::default().run(&provider, text).await.unwrap();
    assert_eq!(result, right.into());

    let provider = Scripted::new([Text(changed.into()), Text(changed.into())]);
    let result = Setup::default().run(&provider, text).await.unwrap();
    assert_eq!(result.text, changed);
    assert_eq!(result.findings[0].issue, Issue::Span("{{name}}".into()));
    assert_eq!(provider.sent().len(), 2);
}

/// An address can be an example that was rightly translated.
#[tokio::test]
async fn a_changed_address_is_asked_for_again_and_then_reported() {
    let text = "Hello, write to name@a.example.";
    let changed = "Hallo, schreib an ismi@a.example.";
    let right = "Hallo, schreib an name@a.example.";
    let provider = Scripted::new([Text(changed.into()), Text(right.into())]);
    let result = Setup::default().run(&provider, text).await.unwrap();
    assert_eq!(result, right.into());

    let provider = Scripted::new([Text(changed.into()), Text(changed.into())]);
    let result = Setup::default().run(&provider, text).await.unwrap();
    assert_eq!(result.text, changed);
    assert_eq!(
        result.findings[0].issue,
        Issue::Span("name@a.example".into())
    );
    assert_eq!(provider.sent().len(), 2);
}

const LEASE: &str = "Please send me the documents for the new apartment before the end of the week, otherwise we can't sign the contract.";

/// Whatever comes back, nothing inside it is changed. Random texts of pieces
/// that must not change, each with a reply of other pieces or of nearly the
/// same ones.
#[tokio::test]
async fn no_character_inside_a_reply_is_changed() {
    const PIECES: [&str; 40] = [
        "{{name}}",
        "{{isim}}",
        "{{ day }}",
        "{{c1::dog}}",
        "{{c1::Hund}}",
        "${x}",
        "${y}",
        "%s",
        "%1$s",
        "%2$d",
        "{name}",
        "{isim}",
        "{n, plural, one {day} other {# days}}",
        "<b>",
        "</b>",
        "<strong>",
        "</strong>",
        "<a x=1>",
        "</a>",
        "<br>",
        "<0>",
        "</0>",
        "<file>",
        "https://a.example/x",
        "HTTPS://A.example/y'e",
        "name@a.example",
        "isim@a.example",
        "`x_y`",
        "`done`",
        "\n```sh\nls -a # all\ncd x\n```\n",
        "\n```sh\nls -a # alles\ncd y\n```\n",
        "\n  ```\n  a = 1\n  b = 2\n  ```\n",
        "\n```\na = 1\nc = 2\n```\n",
        "\n````js\nx('Hi')\n````\n",
        "\n```\n",
        "\n\n",
        "  ",
        "\t\u{a0}",
        "ü日本",
        "4,500 % \"it's\"",
    ];
    let mut seed = 7_u64;
    let mut random = |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below as u64) as usize
    };
    let actions = [translate(), Action::FixGrammar, Action::Rewrite];
    let setup = Setup::default();
    let mut found = 0;
    for _ in 0..1_000 {
        let source: Vec<usize> = (0..1 + random(7)).map(|_| random(PIECES.len())).collect();
        let mut reply = source.clone();
        for _ in 0..random(3) {
            let place = random(reply.len());
            reply[place] = random(PIECES.len());
        }
        let words = |pieces: &[usize], word: &str| -> String {
            let pieces = pieces.iter().map(|i| format!("{word}{}", PIECES[*i]));
            pieces.collect::<String>() + word.trim_end()
        };
        let (source, reply) = (words(&source, "and "), words(&reply, "und "));
        let action = &actions[random(3)];
        let provider = Scripted::new([Text(reply.clone()), Text(reply.clone())]);
        let parts = JobParts::default();
        let result = setup.run_with(&provider, action, &source, &parts);
        let result = result.await.unwrap();
        found += usize::from(!result.findings.is_empty());
        assert_eq!(result.text, reply, "{action:?} {source:?}");
    }
    assert!(found > 300, "{found}");
}

/// Everything here has once been changed or got a wrong warning.
#[tokio::test]
async fn a_right_reply_comes_out_as_it_came_in() {
    let to = |code: &str| Action::Translate {
        code: code.into(),
        label: Some(code.into()),
    };
    for (action, source, reply) in [
        // Endings glued to an address, and other marks behind it.
        (
            to("en"),
            "https://example.com/panel'e girip şifrenizi değiştirin.",
            "Go to https://example.com/panel and change your password.",
        ),
        (
            to("en"),
            "Programı www.example.com'dan indirebilirsiniz.",
            "You can download the program from www.example.com.",
        ),
        (
            to("en"),
            "Programı www.example.com’dan indirebilirsiniz.",
            "You can download the program from www.example.com.",
        ),
        (
            to("de"),
            "https://example.com's homepage is down again.",
            "Die Startseite von https://example.com ist schon wieder down.",
        ),
        (
            to("en"),
            "https://example.com에서 최신 버전을 다운로드하세요.",
            "Download the latest version from https://example.com.",
        ),
        (
            to("en"),
            "자세한 내용은 [문서](https://example.com/docs)를 참고하세요.",
            "See the [documentation](https://example.com/docs) for details.",
        ),
        (
            to("en"),
            "Bitte nutze die info@example.com-Adresse.",
            "Please use the info@example.com address.",
        ),
        (
            Action::FixGrammar,
            "ask on https://example.com's forum,they are quick",
            "Ask on the https://example.com forum; they are quick.",
        ),
        (
            Action::FixGrammar,
            "Schau auf https://example.com/x–da steht alles.",
            "Schau auf https://example.com/x – da steht alles.",
        ),
        (
            to("de"),
            "|https://example.com|Homepage|",
            "|https://example.com|Startseite|",
        ),
        (
            to("de"),
            "Read the [docs](https://example.com/d)-page first.",
            "Lies zuerst die [Doku](https://example.com/d)-Seite.",
        ),
        (
            to("en"),
            "Formu www.example.com'dan indirip www.example.org'a yükleyin.",
            "Download the form from www.example.com and upload it to www.example.org.",
        ),
        // What a plural form or a choice says.
        (
            to("de"),
            "{count, plural, =1 {day} other {# days}} left",
            "Noch {count, plural, =1 {Tag} other {# Tage}}",
        ),
        (
            to("de"),
            "You have {n, plural, one {message} other {# messages}}.",
            "Du hast {n, plural, one {Nachricht} other {# Nachrichten}}.",
        ),
        (
            to("de"),
            "{gender, select, male {He} other {They}} liked it",
            "{gender, select, male {Er} other {Sie}} mochten es",
        ),
        // Words of a program, quoted.
        (
            to("de"),
            "Choose `File > Save as` in the menu.",
            "Wähle `Datei > Speichern unter` im Menü.",
        ),
        (
            to("de"),
            "The dialog says `Error: file not found`.",
            "Der Dialog sagt `Fehler: Datei nicht gefunden`.",
        ),
        (
            to("de"),
            "Open `Page 2` of the form.",
            "Öffne `Seite 2` des Formulars.",
        ),
        (
            to("de"),
            "Click `Yes/No`, then `+ Add item`, then move it to `done`.",
            "Klick auf `Ja/Nein`, dann `+ Eintrag hinzufügen`, dann schieb es nach `erledigt`.",
        ),
        // Text on a flash card.
        (
            to("en"),
            "Der {{c1::Hund}} schläft.",
            "The {{c1::dog}} is sleeping.",
        ),
        (
            to("es"),
            "{{c1::Mitochondria::organelle}} make energy.",
            "Las {{c1::mitocondrias::orgánulo}} producen energía.",
        ),
        (
            Action::FixGrammar,
            "My {{c1::huose}} is big.",
            "My {{c1::house}} is big.",
        ),
        // The same address and the same hour.
        (
            to("de"),
            "Go to HTTPS://Example.com/ at 5, 20 people will come.",
            "Geh um 17 Uhr auf https://example.com, zwanzig Leute kommen.",
        ),
        (
            to("en"),
            "Auf der [www.example.de](https://www.example.de)-Seite steht mehr.",
            "There is more on the [www.example.de](https://www.example.de) page.",
        ),
        // Text in a block.
        (
            Action::FixGrammar,
            "Please fix this:\n```html\n<p>I don't no what to do</p>\n```",
            "Please fix this:\n```html\n<p>I don't know what to do</p>\n```",
        ),
        (
            Action::FixGrammar,
            "My text:\n```latex\nIt's a pitty we can't meet, isn't it?\n```\nOk?",
            "My text:\n```latex\nIt's a pity we can't meet, isn't it?\n```\nOk?",
        ),
        (
            to("en"),
            "Ev listesi:\n```yaml\n- Ali'nin evi\n- Ayşe'nin evi\n```\nTamam mı?",
            "List of houses:\n```yaml\n- Ali's house\n- Ayşe's house\n```\nOkay?",
        ),
        (
            to("de"),
            "Our page:\n```mdx\n# Welcome to our school\n```\nOk?",
            "Unsere Seite:\n```mdx\n# Willkommen in unserer Schule\n```\nOk?",
        ),
        (
            to("de"),
            "He wrote:\n```quote\n\"I came, I saw, I won.\"\n```\nOk?",
            "Er schrieb:\n```quote\n\"Ich kam, ich sah, ich siegte.\"\n```\nOk?",
        ),
        (
            to("de"),
            "Run this:\n```bash\nrm x # delete it\necho Don't worry\n```\nOk?",
            "Starte das:\n```bash\nrm x # löschen\necho Keine Sorge\n```\nOk?",
        ),
        (
            Action::FixGrammar,
            "Heres the code:\n```python\n# Retuns the sum of to numbers\ndef add(a, b):\n    return a + b\n```",
            "Here's the code:\n```python\n# Returns the sum of two numbers\ndef add(a, b):\n    return a + b\n```",
        ),
        (
            Action::FixGrammar,
            "Corect this:\n```json\n{\"title\": \"Wellcome\", \"text\": \"Your pasword is wrong\"}\n```",
            "Correct this:\n```json\n{\"title\": \"Welcome\", \"text\": \"Your password is wrong\"}\n```",
        ),
        // Nothing but a block.
        (
            to("de"),
            "```json\n{\n  \"title\": \"Welcome\"\n}\n```",
            "```json\n{\n  \"title\": \"Willkommen\"\n}\n```",
        ),
        (
            Action::FixGrammar,
            "```python\n# Retuns the sum of to numbers\ndef add(a, b):\n    return a + b\n```",
            "```python\n# Returns the sum of two numbers\ndef add(a, b):\n    return a + b\n```",
        ),
        // Own actions without a language code or with a long one.
        (to(""), LEASE, LEASE),
        (to("en-GB"), LEASE, LEASE),
        (
            to(""),
            "Dabei kann ich dir leider nicht helfen, das musst du selbst machen.",
            "Unfortunately I can't help you with this, you have to do it yourself.",
        ),
        (
            to("en-GB"),
            "Dabei kann ich dir leider nicht helfen, das musst du selbst machen.",
            "Unfortunately I can't help you with this, you have to do it yourself.",
        ),
        // A heading "Translation" and messages about one.
        (
            Action::FixGrammar,
            "Translation: Anna Miller. Layout: Ben Smith.",
            "Translation: Anna Miller. Layout: Ben Smith.",
        ),
        (
            to("en"),
            "Übersetzung: Anna Müller, Verlag Beispiel",
            "Translation: Anna Müller, Beispiel publishing house",
        ),
        (
            to("en"),
            "Hier ist die Übersetzung: anbei als PDF.",
            "Here is the translation: attached as a PDF.",
        ),
        (
            to("en"),
            "Tercümeyi bugün yetiştiremem, yarın sabah gönderirim.",
            "I can't finish the translation today; I'll send it tomorrow morning.",
        ),
        (
            to("de"),
            "Kusura bakmayın, tercüme henüz hazır değil.",
            "Tut mir leid, die Übersetzung ist noch nicht fertig.",
        ),
        (
            to("en"),
            "Der Dolmetscher kann heute leider nicht.",
            "Sorry, the translator can't make it today.",
        ),
        (
            Action::Custom {
                instruction: "As HTML".into(),
            },
            "~~old~~ 5 €",
            "<s>old</s> 5 €",
        ),
        // A bracket and a line of a table are no reason to keep quotes, and
        // these are the text's own.
        (to("de"), "(\"Yes\")", "\"Ja\""),
        // One of two mentions is enough in a shorter text.
        (
            Action::Rewrite,
            "{name} called. {name} wants <b>two</b> <b>chairs</b>.",
            "{name} called and wants <b>two chairs</b>.",
        ),
        (
            Action::FixGrammar,
            "Rename `teh` here",
            "Rename `the` here.",
        ),
        // The table's rows of numbers are the same, its head is translated.
        (
            to("de"),
            "Sales:\n```\nMonth | Total\n01 | 100\n02 | 120\n```",
            "Umsatz:\n```\nMonat | Summe\n01 | 100\n02 | 120\n```",
        ),
        (
            to("de"),
            "Use this:\n```\nDear {name},\nyour order {id} is ready.\n```",
            "Nimm das:\n```\nHallo {name},\ndeine Bestellung {id} ist fertig.\n```",
        ),
    ] {
        let provider = Scripted::new([Text(reply.into())]);
        let result = Setup::default()
            .run_with(&provider, &action, source, &JobParts::default())
            .await
            .unwrap();
        assert_eq!(result.text, reply, "{source}");
        assert_eq!(issues(&result), [], "{source}");
        assert_eq!(provider.sent().len(), 1, "{source}");
    }
}

// ===================================================================
// A second request
// ===================================================================

const ORDER: &str = "Hello,\nwe ordered 1,254 bricks.\nBest, Anna";
const ORDER_DE: &str = "Hallo,\nwir haben 1.254 Ziegel bestellt.\nViele Grüße, Anna";
const ORDER_WRONG: &str = "Hallo,\nwir haben 1.524 Ziegel bestellt.\nViele Grüße, Anna";

#[tokio::test]
async fn a_damaged_reply_is_asked_for_again_with_what_was_wrong() {
    let provider = Scripted::new([Text(ORDER_WRONG.into()), Text(ORDER_DE.into())]);
    let result = Setup::default().run(&provider, ORDER).await.unwrap();
    assert_eq!(result, ORDER_DE.into());
    let sent = provider.sent();
    assert_eq!(sent.len(), 2);
    let correction =
        "\n\nA previous attempt had these problems. Avoid them:\n- Keep this number: 1,254";
    assert_eq!(
        sent[1].system,
        format!("{}{correction}", sent[0].system.trim_end())
    );
    assert_eq!(sent[1].user, ORDER);
}

/// After an edit in Review the same comparison runs without a job.
#[tokio::test]
async fn a_result_can_be_compared_again_later() {
    let setup = Setup::with_terms(&[("bricks", "Ziegelstein")]);
    let action = translate();
    let provider = Scripted::new([Text(ORDER_WRONG.into()), Text(ORDER_WRONG.into())]);
    let result = setup.run(&provider, ORDER).await.unwrap();
    assert_eq!(result.findings.len(), 2);

    let config = &setup.config.glossary;
    let terms = setup
        .glossary
        .matching_entries(ORDER, Some("en"), Some("de"), config);
    let scope = crate::checks::Scope::of(&action, &setup.templates, Some("en"), terms);
    let checked = crate::checks::check(ORDER, &result.text, &scope);
    assert_eq!(checked.findings, result.findings);
    let better = crate::checks::check(ORDER, ORDER_DE, &scope);
    assert_eq!(better.findings.len(), 1);
}

#[tokio::test]
async fn the_first_reply_stays_with_its_warning_if_the_second_is_no_better() {
    let number = Finding {
        issue: Issue::Number("1,254".into()),
        near: Some("we ordered 1,254 bricks.".into()),
    };
    for second in [
        Text(ORDER_WRONG.replace("Hallo", "Moin")),
        Text("Hallo, wir haben Ziegel bestellt.".into()),
        Text(String::new()),
        Fails(TranslateError::RateLimited),
        Fails(TranslateError::NoReply { seconds: 30 }),
        Fails(TranslateError::Network("closed".into())),
        Wait(Duration::from_secs(600)),
    ] {
        let provider = Scripted::new([Text(ORDER_WRONG.into()), second]);
        let result = Setup::default().run(&provider, ORDER).await.unwrap();
        assert_eq!(result.text, ORDER_WRONG);
        assert_eq!(result.findings, std::slice::from_ref(&number));
        assert_eq!(provider.sent().len(), 2);
    }
}

#[tokio::test]
async fn a_reply_that_reads_like_a_refusal_is_shown_with_its_warning() {
    let refusal = || Text("I'm sorry, but I can't assist with that.".into());
    let provider = Scripted::new([refusal(), refusal()]);
    let text = "Kill all child processes before you restart.";
    let result = Setup::default().run(&provider, text).await.unwrap();
    assert_eq!(result.text, "I'm sorry, but I can't assist with that.");
    assert_eq!(issues(&result), [Issue::Refusal]);
    assert_eq!(result.findings[0].near, None);
    assert_eq!(provider.sent().len(), 2);
}

/// A gap in the text is worse than any number of wrong details.
#[tokio::test]
async fn a_second_reply_with_less_of_the_text_is_not_taken() {
    let numbers = "We ordered 1,254 bricks and 318 bags of cement for the house by the river. \
                   The driver said that he will be here on Monday, as long as the road is open.";
    let wrong = "We have ordered 1,524 bricks and 381 bags of cement for the house by the river. \
                 The driver says he will be here on Monday, provided that the road is open.";
    let german = "Wir haben 1.524 Ziegel und 381 Säcke Zement für das Haus am Fluss bestellt. Der \
                  Fahrer sagt, dass er am Montag kommt, solange die Straße frei ist.";
    let number = |n: &str| Issue::Number(n.into());
    let terms = Setup::with_terms(&[("river", "Strom"), ("meeting", "Sitzung")]);
    let two = "They walked along the river for an hour and said nothing at all.\n\n\
               The meeting on Monday was the only thing on their minds that evening.";
    let two_de = "Sie gingen eine Stunde am Fluss entlang und sagten gar nichts.\n\n\
                  Das Treffen am Montag war das Einzige, woran sie an dem Abend dachten.";
    let term = |source: &str, target: &str| Issue::Term {
        source: source.into(),
        target: target.into(),
    };
    let plain = Setup::default();
    let rewrite = || Action::Rewrite;
    for (setup, action, source, first, second, expected) in [
        (
            &plain,
            rewrite(),
            numbers,
            wrong,
            "I'm sorry, but I can't assist with that request.",
            vec![number("1,254"), number("318")],
        ),
        (
            &plain,
            rewrite(),
            numbers,
            wrong,
            "No.",
            vec![number("1,254"), number("318")],
        ),
        (
            &plain,
            rewrite(),
            numbers,
            wrong,
            "We ordered 1,254 bricks and 318 bags.",
            vec![number("1,254"), number("318")],
        ),
        (
            &terms,
            translate(),
            two,
            two_de,
            "Sie gingen eine Stunde am Strom entlang und sagten gar nichts.",
            vec![term("river", "Strom"), term("meeting", "Sitzung")],
        ),
        (
            &plain,
            translate(),
            numbers,
            german,
            "Wir haben 1.254 Ziegel und 318 Säcke Zement für das Haus am",
            vec![number("1,254"), number("318")],
        ),
    ] {
        let provider = Scripted::new([Text(first.into()), Text(second.into())]);
        let parts = JobParts::default();
        let result = setup.run_with(&provider, &action, source, &parts).await;
        let result = result.unwrap();
        assert_eq!(provider.sent().len(), 2, "{second}");
        assert_eq!(result.text, first);
        assert_eq!(issues(&result), expected, "{second}");
    }
    // One that is all there and right is taken, also in place of a longer
    // one that went on after its end.
    let right = wrong.replace("1,524", "1,254").replace("381", "318");
    let runaway = format!("{right}<|im_end|>\n{}", "And so on. ".repeat(40));
    for first in [wrong.to_string(), runaway] {
        let provider = Scripted::new([Text(first), Text(right.clone())]);
        let parts = JobParts::default();
        let action = rewrite();
        let result = plain.run_with(&provider, &action, numbers, &parts);
        assert_eq!(result.await.unwrap(), right.clone().into());
    }
}

const TOUR: [&str; 7] = [
    "We start at the old station at nine.",
    "The first part of the way goes through the forest.",
    "After 4,752 steps we reach the lake.",
    "There we have lunch, so bring something to eat.",
    "In the afternoon we follow the river back to the town.",
    "Those who are tired can take the bus.",
    "Please tell Anna if you want to come.",
];
const TOUR_DE: [&str; 7] = [
    "Wir starten um neun am alten Bahnhof.",
    "Der erste Teil des Weges führt durch den Wald.",
    "Nach 4.752 Schritten erreichen wir den See.",
    "Dort essen wir zu Mittag, also bringt etwas zu essen mit.",
    "Am Nachmittag folgen wir dem Fluss zurück in die Stadt.",
    "Wer müde ist, kann den Bus nehmen.",
    "Bitte sagt Anna Bescheid, wenn ihr mitkommen wollt.",
];

/// With a wrong number.
fn misread(text: &str) -> String {
    text.replace("4,752", "7,452").replace("4.752", "7.452")
}

/// None of the checks sees that a sentence is gone from a paragraph.
#[tokio::test]
async fn a_second_reply_that_lacks_a_sentence_is_not_taken() {
    let setup = Setup::default();
    for (action, reply) in [
        (translate(), TOUR_DE),
        (Action::FixGrammar, TOUR),
        (Action::Rewrite, TOUR),
    ] {
        for (between, sentences) in [(" ", 6), (" ", 5), ("\n\n", 6), ("\n\n", 5)] {
            let wrong = misread(&reply.join(between));
            let provider = Scripted::new([
                Text(wrong.clone()),
                Text(reply[..sentences].join(between)),
                Text(wrong.clone()),
                Text(reply.join(between)),
            ]);
            let source = TOUR.join(between);
            let run = || async {
                let parts = JobParts::default();
                let result = setup.run_with(&provider, &action, &source, &parts);
                result.await.unwrap()
            };
            let result = run().await;
            assert_eq!(result.text, wrong, "{action:?} {between:?} {sentences}");
            assert_eq!(
                issues(&result),
                [Issue::Number("4,752".into())],
                "{action:?} {between:?} {sentences}"
            );
            // With all sentences it is.
            assert_eq!(run().await, reply.join(between).into());
        }
    }
}

/// However little of the text it is.
#[tokio::test]
async fn a_short_sentence_or_item_counts_as_well() {
    let list = "- tent\n- sleeping bag\n- warm clothes\n- something to eat\n- 4,752 coins\n- hat";
    let tour = format!("{} Thanks!", TOUR.join(" "));
    for (source, less) in [
        (tour.as_str(), tour.trim_end_matches(" Thanks!")),
        (list, &list.replace("\n- hat", "")),
    ] {
        assert!(10 * less.len() > 9 * source.len());
        let provider = Scripted::new([Text(misread(source)), Text(less.into())]);
        let parts = JobParts::default();
        let setup = Setup::default();
        let result = setup.run_with(&provider, &Action::Rewrite, source, &parts);
        assert_eq!(result.await.unwrap().text, misread(source));
        assert_eq!(provider.sent().len(), 2);
    }
}

/// Nor one that is far too short, whatever else was wrong with the first.
#[tokio::test]
async fn a_second_reply_is_compared_with_the_answer_in_the_first() {
    let setup = Setup::default();
    let source = TOUR.join(" ");
    let wrong = misread(&source);
    let number = || Issue::Number("4,752".into());
    let marker = |marker: &str| Issue::Marker(marker.into());
    for (first, sure, found) in [
        (wrong.clone(), false, vec![number(), Issue::UnknownEnd]),
        (
            format!("<|im_start|>{source}"),
            true,
            vec![marker("<|im_start|>")],
        ),
        (
            format!("<|im_start|>assistant\n{wrong}<|im_end|>"),
            true,
            vec![number(), marker("<|im_start|>"), marker("<|im_end|>")],
        ),
    ] {
        let reply = |text: String| if sure { Text(text) } else { Doubtful(text) };
        for second in [
            "No.",
            "We start at the old station at",
            &TOUR[..6].join(" "),
        ] {
            let provider = Scripted::new([reply(first.clone()), Text(second.into())]);
            let parts = JobParts::default();
            let result = setup.run_with(&provider, &Action::Rewrite, &source, &parts);
            let result = result.await.unwrap();
            assert_eq!(result.text, first, "{second}");
            assert_eq!(issues(&result), found);
        }
        let provider = Scripted::new([reply(first), Text(source.clone())]);
        let parts = JobParts::default();
        let result = setup.run_with(&provider, &Action::Rewrite, &source, &parts);
        assert_eq!(result.await.unwrap(), source.clone().into());
    }
}

/// Wherever the model has put the marks of its thoughts.
#[tokio::test]
async fn the_answer_is_found_between_thoughts() {
    let setup = Setup::default();
    let source = TOUR.join(" ");
    let answer = TOUR_DE.join(" ");
    let is_marker = |issue: &Issue| matches!(issue, Issue::Marker(_));
    let thoughts = ["They want German."; 80].join(" ");
    for first in [
        format!("{answer}\n</think>"),
        format!("{answer}\n</think>\n\nIch hoffe, das hilft."),
        format!("{answer}\n<think>\n{thoughts}"),
        format!("{thoughts}\n</think>\n{answer}\n</think>"),
        format!("{thoughts} {answer}\n</think>"),
        // Too little to be an answer.
        format!("{thoughts}\n</think>\nWir starten um neun."),
    ] {
        let second = |less: usize| Text(TOUR_DE[..7 - less].join(" "));
        for less in [1, 2] {
            let provider = Scripted::new([Text(first.clone()), second(less)]);
            let result = setup.run(&provider, &source).await.unwrap();
            assert_eq!(provider.sent().len(), 2, "{first}");
            // A reply that begins with thoughts loses those.
            assert!(first.ends_with(&result.text), "{first} | {}", result.text);
            assert!(issues(&result).iter().any(is_marker), "{first}");
        }
        let provider = Scripted::new([Text(first.clone()), second(0)]);
        let result = setup.run(&provider, &source).await.unwrap();
        assert_eq!(result, answer.clone().into(), "{first}");
    }
    let action = Action::Custom {
        instruction: "Into German".into(),
    };
    let first = format!("Okay, {answer}\n</think>");
    let provider = Scripted::new([Text(first.clone()), Text(TOUR_DE[..6].join(" "))]);
    let parts = JobParts::default();
    let result = setup.run_with(&provider, &action, &source, &parts);
    assert_eq!(result.await.unwrap().text, first);
}

/// A gap that is reported must not become one that isn't.
#[tokio::test]
async fn paragraphs_without_a_finding_are_compared() {
    let setup = Setup::default();
    let paragraphs = |tour: [&str; 7]| {
        let mut backwards = tour;
        backwards.reverse();
        [tour.join(" "), backwards.join(" "), tour[5..].join(" ")]
    };
    let (source, [a, b, c]) = (paragraphs(TOUR), paragraphs(TOUR_DE));
    let (less_of_a, less_of_c) = (TOUR_DE[..6].join(" "), TOUR_DE[5].to_string());
    let cut = TOUR_DE[6].to_string();
    let text = |parts: &[&String]| {
        let parts: Vec<&str> = parts.iter().map(|part| part.as_str()).collect();
        parts.join("\n\n")
    };
    let all = text(&[&a, &b, &c]);
    for (first, second, taken) in [
        // The one in the middle stayed as it was.
        (text(&[&a, &source[1], &c]), all.clone(), true),
        (
            text(&[&a, &source[1], &c]),
            text(&[&a, &b, &less_of_c]),
            false,
        ),
        (
            text(&[&a, &source[1], &c]),
            text(&[&less_of_a, &b, &c]),
            false,
        ),
        // Or is cut short.
        (text(&[&a, &cut, &c]), all.clone(), true),
        (text(&[&a, &cut, &c]), text(&[&less_of_a, &b, &c]), false),
        // Or the last one is gone.
        (text(&[&a, &b]), all.clone(), true),
        (
            text(&[&a, &b]),
            text(&[&TOUR_DE[..3].join(" "), &b, &c]),
            false,
        ),
        // Most of it stayed as it was.
        (
            text(&[&source[0], &source[1], &c]),
            text(&[&a, &b, &less_of_c]),
            true,
        ),
    ] {
        let provider = Scripted::new([Text(first.clone()), Text(second.clone())]);
        let result = setup.run(&provider, &source.join("\n\n")).await.unwrap();
        assert_eq!(provider.sent().len(), 2, "{first}");
        assert_eq!(result.text, if taken { &second } else { &first }.as_str());
        assert_eq!(result.findings.is_empty(), taken, "{first} | {second}");
    }
}

/// Then its length says nothing about how long a good one is.
#[tokio::test]
async fn a_first_reply_without_an_answer_gives_way_to_a_shorter_one() {
    let source = TOUR.join("\n\n");
    let most = TOUR_DE[..6].join("\n\n");
    let thoughts = "<think>They want this in German. ".repeat(20);
    for (first, second, found) in [
        // The text itself, in the original language.
        (source.clone(), most.clone(), vec![Issue::Missing]),
        (thoughts, TOUR_DE.join("\n\n"), vec![]),
        // Both have a gap, and the second one's is larger.
        (misread(&most), most.clone(), vec![Issue::Missing]),
    ] {
        let provider = Scripted::new([Text(first), Text(second.clone())]);
        let result = Setup::default().run(&provider, &source).await.unwrap();
        assert_eq!(result.text, second);
        assert_eq!(issues(&result), found);
    }
    let first = misread(&most);
    let less = Text(TOUR_DE[2..5].join("\n\n"));
    let provider = Scripted::new([Text(first.clone()), less]);
    let result = Setup::default().run(&provider, &source).await.unwrap();
    assert_eq!(result.text, first);
}

#[tokio::test]
async fn a_reply_with_an_unknown_end_is_shown_with_a_warning() {
    let custom = Action::Custom {
        instruction: "Into German".into(),
    };
    for action in [translate(), Action::Rewrite, custom] {
        let reply = if matches!(action, Action::Rewrite) {
            "Hi everyone."
        } else {
            "Hallo zusammen."
        };
        let provider = Scripted::new([Doubtful(reply.into())]);
        let parts = JobParts::default();
        let result = Setup::default();
        let result = result.run_with(&provider, &action, "Hello everyone.", &parts);
        let result = result.await.unwrap();
        assert_eq!(result.text, reply);
        assert_eq!(issues(&result), [Issue::UnknownEnd]);
        // A second request would end the same way.
        assert_eq!(provider.sent().len(), 1);
    }
    // Better a wrong number than a text that may have lost its end.
    let provider = Scripted::new([Text(ORDER_WRONG.into()), Doubtful(ORDER_DE.into())]);
    let result = Setup::default().run(&provider, ORDER).await.unwrap();
    assert_eq!(result.text, ORDER_WRONG);
    // In a long text it says where.
    let text = chapters(&FIVE[..2]);
    let provider = Scripted::new([Good, Doubtful(foreign(&chapter("second")))]);
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(issues(&result), [Issue::UnknownEnd]);
    let near = result.findings[0].near.as_deref();
    assert_eq!(near, Some("The second chapter tells how the two of…"));
}

/// A summary has no place for links, but the user learns that one is gone.
#[tokio::test]
async fn an_own_template_gets_its_warnings_without_a_second_request() {
    let own = "Into {{ target_language }}, briefly.{{ glossary_block }}";
    let setup = Setup::with_template(TemplateKind::Translate, own);
    let text = "See https://example.com/plan for the plan. Call me if something is missing.";
    let provider = Scripted::new([Text("Ein Plan, mit Bitte um Anruf.".into())]);
    let result = setup.run(&provider, text).await.unwrap();
    assert_eq!(
        issues(&result),
        [Issue::Span("https://example.com/plan".into())]
    );
    assert_eq!(provider.sent().len(), 1);
    // Leftover model text is wrong in every reply.
    let provider = Scripted::new([
        Text("Ein Plan.<|im_end|>".into()),
        Text("Ein Plan auf https://example.com/plan.".into()),
    ]);
    let result = setup.run(&provider, text).await.unwrap();
    assert_eq!(result, "Ein Plan auf https://example.com/plan.".into());
    assert!(!provider.sent()[1].system.contains("example.com"));
}

const LETTER: &str = "Hello,\n\nthe meeting is on Monday.\nPlease bring the plans.\n\nBest\nAnna";
const LETTER_DE: &str =
    "Hallo,\n\ndas Treffen ist am Montag.\nBitte bring die Pläne mit.\n\nGrüße\nAnna";

fn joined_letter() -> Reply {
    Text("Hallo,\n\ndas Treffen ist am Montag. Bitte bring die Pläne mit.\n\nGrüße\nAnna".into())
}

#[tokio::test]
async fn joined_lines_cost_a_second_request_but_no_warning() {
    let setup = Setup::default();
    let provider = Scripted::new([joined_letter(), Text(LETTER_DE.into())]);
    let result = setup.run(&provider, LETTER).await.unwrap();
    assert_eq!(result, LETTER_DE.into());
    let sent = provider.sent();
    assert!(sent[1]
        .system
        .ends_with("\n- Keep all 5 lines, one for one."));

    for second in [joined_letter(), Fails(TranslateError::RateLimited)] {
        let provider = Scripted::new([joined_letter(), second]);
        let result = setup.run(&provider, LETTER).await.unwrap();
        assert_eq!(result.findings, []);
        assert!(result.text.contains("Montag. Bitte"));
        assert_eq!(provider.sent().len(), 2);
    }
}

#[tokio::test]
async fn a_model_that_always_joins_lines_is_not_asked_any_more() {
    let setup = Setup::default();
    let provider = Scripted::default();
    let requests = |replies: Vec<Reply>| {
        provider.then(replies);
        async {
            let result = setup.run(&provider, LETTER).await.unwrap();
            assert_eq!(result.findings, []);
            provider.sent().len()
        }
    };
    let better = || Text(LETTER_DE.into());
    let fails = || Fails(TranslateError::RateLimited);
    // One that helps starts the count again, a failure doesn't count.
    assert_eq!(requests(vec![joined_letter(), joined_letter()]).await, 2);
    assert_eq!(requests(vec![joined_letter(), better()]).await, 2);
    assert_eq!(requests(vec![joined_letter(), joined_letter()]).await, 2);
    assert_eq!(requests(vec![joined_letter(), fails()]).await, 2);
    assert_eq!(requests(vec![joined_letter(), joined_letter()]).await, 2);
    assert_eq!(requests(vec![joined_letter()]).await, 1);

    // Real damage is still worth a request.
    provider.then([Text("Hallo,\n\nGrüße\nAnna".into()), better()]);
    let result = setup.run(&provider, LETTER).await.unwrap();
    assert_eq!(result, LETTER_DE.into());
    assert_eq!(provider.sent().len(), 2);
}

// ===================================================================
// Several parts
// ===================================================================

#[tokio::test]
async fn a_long_text_goes_out_in_parts_with_what_came_before() {
    let text = chapters(&FIVE);
    let provider = Scripted::default();
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(result, foreign(&text).into());
    let sent = provider.sent();
    let users: Vec<&str> = sent.iter().map(|sent| sent.user.as_str()).collect();
    let expected: Vec<String> = FIVE.iter().map(|name| chapter(name)).collect();
    assert_eq!(users, expected);
    assert_eq!(sent[0].earlier, []);
    assert_eq!(sent[0].max_wait, MaxWait::Capped(Duration::from_secs(30)));
    for (i, sent) in sent.iter().enumerate().skip(1) {
        // The last paragraph; two are too much.
        let last = expected[i - 1].lines().last().unwrap();
        assert_eq!(sent.earlier, [(last.to_string(), foreign(last))]);
        assert_eq!(sent.max_wait, MaxWait::Full(Duration::from_secs(120)));
        assert!(sent.max_reply_chars > 10_000);
    }
}

/// Some models begin with their last reply once more.
#[tokio::test]
async fn the_part_before_is_taken_out_of_a_reply() {
    let text = chapters(&FIVE[..3]);
    let last = |name| foreign(chapter(name).lines().last().unwrap());
    let repeated = |before, name| Text(format!("{}\n\n{}", last(before), foreign(&chapter(name))));
    let provider = Scripted::new([
        Good,
        repeated("first", "second"),
        repeated("second", "third"),
    ]);
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(result, foreign(&text).into());
    assert_eq!(provider.sent().len(), 3);

    // Nothing but that is no reply.
    let provider = Scripted::new([Good, Text(last("first"))]);
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(result, foreign(&text).into());
    assert_eq!(provider.sent().len(), 4);

    // It belongs there if the text itself repeats it.
    let text = format!("{}\n\n{}", chapter("first"), chapter("first"));
    let provider = Scripted::default();
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(result, foreign(&text).into());
}

#[test]
fn only_a_whole_repetition_is_taken_out() {
    let long = "Das Treffen ist am Montag um zehn Uhr im großen Saal.";
    let earlier = [("The meeting is on Monday at ten in the great hall.", long)];
    let next = "Bring the plans.";
    let cut = |reply: &str, source: &str| {
        super::run::without_earlier(reply, source, &earlier).to_string()
    };
    assert_eq!(
        cut(&format!("{long} Bring die Pläne mit."), next),
        "Bring die Pläne mit."
    );
    assert_eq!(cut(long, next), "");
    assert_eq!(cut("Bring die Pläne mit.", next), "Bring die Pläne mit.");
    let same = format!("{} {next}", earlier[0].0);
    let reply = format!("{long} Bring die Pläne mit.");
    assert_eq!(cut(&reply, &same), reply);
    // Short ones can be the same by chance, unless there is a line too many.
    for (reply, source, expected) in [
        (
            "Danke. Bis bald.",
            "Many thanks. See you.",
            "Danke. Bis bald.",
        ),
        ("Danke.\nBis bald.", "See you.", "Bis bald."),
        ("Dankeschön", "Thank you", "Dankeschön"),
    ] {
        let earlier = [(
            "Thanks.",
            if reply.contains("schön") {
                "Danke"
            } else {
                "Danke."
            },
        )];
        assert_eq!(
            super::run::without_earlier(reply, source, &earlier),
            expected
        );
    }
}

#[tokio::test]
async fn own_templates_and_instructions_get_the_text_in_one_piece() {
    let text = chapters(&FIVE);
    let own = "Into {{ target_language }}, briefly.{{ glossary_block }}";
    let setup = Setup::with_template(TemplateKind::Translate, own);
    let custom = Action::Custom {
        instruction: "Summarize in one sentence".into(),
    };
    for action in [translate(), custom] {
        let provider = Scripted::new([Text("Two people walk.".into())]);
        let parts = JobParts::default();
        let result = setup.run_with(&provider, &action, &text, &parts).await;
        assert_eq!(result.unwrap(), "Two people walk.".into());
        let sent = provider.sent();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].user, text);
        assert_eq!(sent[0].max_reply_chars, 200_000);
    }
}

#[tokio::test]
async fn only_the_damaged_part_is_asked_for_again() {
    let text = chapters(&FIVE[..3]);
    let half = |name| {
        let whole = foreign(&chapter(name));
        Text(whole.lines().take(4).collect::<Vec<_>>().join("\n"))
    };
    let provider = Scripted::new([Good, half("second"), Good, Good]);
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(result, foreign(&text).into());
    let sent = provider.sent();
    let second = chapter("second");
    let users: Vec<bool> = sent.iter().map(|sent| sent.user == second).collect();
    assert_eq!(users, [false, true, true, false]);
    let correction = "\n- Keep every paragraph and line. Leave nothing out.";
    assert!(sent[2].system.ends_with(correction));
    assert_eq!(sent[2].earlier, sent[1].earlier);

    // After two requests that brought nothing there are no more.
    let text = chapters(&FIVE[..4]);
    let halves = ["first", "first", "second", "second", "third", "fourth"].map(half);
    let provider = Scripted::new(halves);
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(provider.sent().len(), 6);
    assert_eq!(issues(&result), vec![Issue::Missing; 4]);
    // Which part it is, since the paragraph isn't known.
    let near = result.findings[2].near.as_deref();
    assert_eq!(near, Some("The third chapter tells how the two of…"));
}

#[tokio::test]
async fn glossary_entries_go_to_the_parts_that_need_them() {
    let text = chapters(&FIVE[..4]);
    let setup = Setup::with_terms(&[("second", "Zweites"), ("fourth", "Viertes")]);
    // The fake translation never uses them.
    let provider = Scripted::default();
    let result = setup.run(&provider, &text).await.unwrap();
    let term = |source: &str, target: &str| Issue::Term {
        source: source.into(),
        target: target.into(),
    };
    let expected = [term("second", "Zweites"), term("fourth", "Viertes")];
    assert_eq!(issues(&result), expected);
    let with = |sent: &[Sent], term| -> Vec<bool> {
        sent.iter().map(|sent| sent.system.contains(term)).collect()
    };
    let sent = provider.sent();
    // First, second, second again, third, fourth, fourth again.
    let zweites = [false, true, true, false, false, false];
    assert_eq!(with(&sent, "Zweites"), zweites);
    assert_eq!(
        with(&sent, "Viertes"),
        [false, false, false, false, true, true]
    );

    // Overruled by the user: no warning, but the model is still told.
    let quiet = Setup {
        quiet: [("second".into(), "Zweites".into())].into(),
        ..setup
    };
    let result = quiet.run(&provider, &text).await.unwrap();
    assert_eq!(issues(&result), [term("fourth", "Viertes")]);
    let sent = provider.sent();
    assert_eq!(with(&sent, "Zweites"), [false, true, false, false, false]);
}

#[tokio::test]
async fn a_term_is_asked_for_again_once_per_job() {
    let text = chapters(&FIVE[..3]);
    let setup = Setup::with_terms(&[("chapter", "Kapitel")]);
    let provider = Scripted::default();
    let result = setup.run(&provider, &text).await.unwrap();
    assert_eq!(provider.sent().len(), 4);
    assert_eq!(result.findings.len(), 3);
}

#[tokio::test]
async fn a_part_that_fails_stays_in_the_original_language() {
    let text = chapters(&FIVE[..3]);
    let expected = [
        foreign(&chapter("first")),
        chapter("second"),
        foreign(&chapter("third")),
    ]
    .join("\n\n");
    let refusal = || Text("I'm sorry, but I can't assist with that.".into());
    let cut = || Fails(TranslateError::IncompleteReply);
    for (replies, requests) in [
        (vec![Good, Fails(TranslateError::Declined)], 3),
        (vec![Good, refusal(), refusal()], 4),
        (vec![Good, cut(), cut()], 4),
        (vec![Good, Text(String::new()), cut()], 4),
        (vec![Good, cut(), Fails(TranslateError::Declined)], 4),
    ] {
        let provider = Scripted::new(replies);
        let result = Setup::default().run(&provider, &text).await.unwrap();
        assert_eq!(result.text, expected);
        let near = "The second chapter tells how the two of…";
        assert_eq!(result.findings, [left(near)]);
        let sent = provider.sent();
        assert_eq!(sent.len(), requests);
        // It is no example for the next one.
        assert_eq!(sent.last().unwrap().earlier, []);
    }
    // The second try can also bring it.
    for first in [cut(), Text(String::new())] {
        let provider = Scripted::new([Good, first]);
        let result = Setup::default().run(&provider, &text).await.unwrap();
        assert_eq!(result, foreign(&text).into());
        let sent = provider.sent();
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[1], sent[2]);
    }
}

#[tokio::test]
async fn a_long_reply_that_reads_like_a_refusal_is_kept() {
    let text = chapters(&FIVE[..2]);
    let reply = format!("I can't help with this. {}", foreign(&chapter("first")));
    let provider = Scripted::new([Text(reply.clone()), Text(reply.clone())]);
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert!(result.text.starts_with(&reply));
    assert_eq!(issues(&result), [Issue::Refusal]);
}

#[tokio::test]
async fn two_failed_parts_in_a_row_end_the_job() {
    let text = chapters(&FIVE);
    let declined = || Fails(TranslateError::Declined);
    let provider = Scripted::new([declined(), declined()]);
    let error = Setup::default().run(&provider, &text).await.unwrap_err();
    assert!(matches!(error, TranslateError::Declined));
    assert_eq!(provider.sent().len(), 2);

    let provider = Scripted::new([declined(), Good, declined()]);
    let result = Setup::default().run(&provider, &text).await.unwrap();
    assert_eq!(result.findings.len(), 2);
}

// ===================================================================
// Rate limits, silence, broken connections
// ===================================================================

#[tokio::test]
async fn a_rate_limit_is_waited_for_once_a_part_is_done() {
    let text = chapters(&FIVE);
    let limited = || Fails(TranslateError::RateLimited);
    let setup = Setup::default();
    // Before that it can mean that there is no credit.
    let provider = Scripted::new([limited()]);
    let error = setup.run(&provider, &text).await.unwrap_err();
    assert!(matches!(error, TranslateError::RateLimited));
    assert_eq!(provider.sent().len(), 1);

    let provider = Scripted::new([Good, Good, limited(), Good, limited()]);
    let result = setup.run(&provider, &text).await.unwrap();
    assert_eq!(result, foreign(&text).into());
    assert_eq!(provider.sent().len(), 7);

    // A connection that can't be made is tried once more.
    let timeout = || Fails(TranslateError::Timeout);
    let provider = Scripted::new([Good, timeout(), Good, timeout(), timeout()]);
    let error = setup.run(&provider, &text).await.unwrap_err();
    assert!(matches!(error, TranslateError::Timeout));
    assert_eq!(provider.sent().len(), 5);

    // Two pauses per job.
    let provider = Scripted::new([Good, limited(), limited(), Good, limited()]);
    let error = setup.run(&provider, &text).await.unwrap_err();
    assert!(matches!(error, TranslateError::RateLimited));
    assert_eq!(provider.sent().len(), 5);

    // Longer than anyone waits, or waited for in vain.
    let provider = Scripted::new([Good, Wait(Duration::from_secs(600))]);
    setup.run(&provider, &text).await.unwrap_err();
    assert_eq!(provider.sent().len(), 2);
    let provider = Scripted::new([Good, Wait(Duration::ZERO)]);
    setup.run(&provider, &text).await.unwrap();
    assert_eq!(provider.sent().len(), 6);
}

/// However many reasons there are: as many as parts, and six more.
#[tokio::test]
async fn requests_are_repeated_only_so_often() {
    let names: Vec<String> = (1..=8).map(|i| format!("chapter{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let text = chapters(&names);
    let dropped = || Fails(TranslateError::Network("closed".into()));
    let half = |name: &str| {
        let whole = foreign(&chapter(name));
        Text(whole.lines().take(4).collect::<Vec<_>>().join("\n"))
    };
    // Seven parts use up fourteen.
    let seven = || {
        let parts = names[..7].iter();
        parts.flat_map(|name| [dropped(), half(name), Good])
    };
    let setup = Setup::default();

    // A damaged reply is shown with its warning.
    let provider = Scripted::new(seven().chain([half(names[7])]));
    let result = setup.run(&provider, &text).await.unwrap();
    assert_eq!(issues(&result), [Issue::Missing]);
    assert_eq!(provider.sent().len(), 22);

    // A part without one ends the run, and only that is sent the next time.
    for error in [
        TranslateError::Network("closed".into()),
        TranslateError::IncompleteReply,
        TranslateError::EmptyReply,
        TranslateError::Declined,
    ] {
        let expected = error.to_string();
        let provider = Scripted::new(seven().chain([Fails(error)]));
        let parts = JobParts::default();
        let action = translate();
        let run = || setup.run_with(&provider, &action, &text, &parts);
        let error = run().await.unwrap_err();
        assert_eq!(error.to_string(), expected);
        assert_eq!(provider.sent().len(), 22);
        assert_eq!(parts.progress().finished, 7);

        provider.then([dropped(), half(names[7])]);
        assert_eq!(run().await.unwrap(), foreign(&text).into());
        assert_eq!(provider.sent().len(), 3);
    }

    // A server that can't be reached costs nothing.
    let timeout = || Fails(TranslateError::Timeout);
    let parts = names.iter();
    let provider = Scripted::new(parts.flat_map(|name| [timeout(), half(name), Good]));
    let result = setup.run(&provider, &text).await.unwrap();
    assert_eq!(result, foreign(&text).into());
    assert_eq!(provider.sent().len(), 24);
}

/// The damaged part is usable, so the job doesn't stop for a better one.
#[tokio::test]
async fn nothing_waits_for_a_second_request() {
    let text = chapters(&FIVE[..3]);
    let half: Vec<String> = foreign(&chapter("second"))
        .lines()
        .take(4)
        .map(String::from)
        .collect();
    for error in [
        TranslateError::RateLimited,
        TranslateError::Network("closed".into()),
    ] {
        let provider = Scripted::new([Good, Text(half.join("\n")), Fails(error)]);
        let result = Setup::default().run(&provider, &text).await.unwrap();
        assert_eq!(issues(&result), [Issue::Missing]);
        let sent = provider.sent();
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[2].max_wait, MaxWait::Capped(Duration::from_secs(30)));
        assert_eq!(sent[3].user, chapter("third"));
    }
}

#[tokio::test]
async fn a_retry_sends_only_what_is_missing() {
    let text = chapters(&FIVE);
    let setup = Setup::with_terms(&[("fourth", "Sbhegu")]);
    let dropped = || Fails(TranslateError::Network("closed".into()));
    let provider = Scripted::new([Good, Good, Good, dropped(), dropped()]);
    let parts = JobParts::default();
    let run = |setup: &Setup| {
        let (config, templates) = (setup.config.clone(), setup.templates.clone());
        let setup = Setup {
            config,
            templates,
            glossary: setup.glossary.clone(),
            quiet: QuietTerms::new(),
            markup: None,
        };
        let (provider, parts, text) = (&provider, &parts, &text);
        async move { setup.run_with(provider, &translate(), text, parts).await }
    };
    let error = run(&setup).await.unwrap_err();
    assert!(matches!(error, TranslateError::Network(_)));
    assert_eq!(provider.sent().len(), 5);
    let progress = parts.progress();
    assert_eq!(
        (progress.finished, progress.parts, progress.part),
        (3, 5, 4)
    );

    // A silent provider may have worked, and billed, all that time.
    provider.then([Fails(TranslateError::NoReply { seconds: 30 })]);
    let error = run(&setup).await.unwrap_err();
    assert!(matches!(error, TranslateError::NoReply { .. }));
    assert_eq!(provider.sent().len(), 1);

    let result = run(&setup).await.unwrap();
    assert_eq!(result, foreign(&text).into());
    let sent = provider.sent();
    let users: Vec<&str> = sent.iter().map(|sent| sent.user.as_str()).collect();
    assert_eq!(users, [chapter("fourth"), chapter("fifth")]);
    // The part before it is known from the last run.
    assert_eq!(sent[0].earlier.len(), 1);
    assert_eq!(parts.progress().finished, 5);

    // Another glossary: only the parts it changes.
    let changed = Setup::with_terms(&[("fourth", "Sbhegu"), ("second", "Frpbaq")]);
    run(&changed).await.unwrap();
    let sent = provider.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].user, chapter("second"));
}

#[tokio::test]
async fn a_part_left_as_it_was_is_tried_again() {
    let text = chapters(&FIVE[..3]);
    let provider = Scripted::new([
        Good,
        Fails(TranslateError::Declined),
        Fails(TranslateError::NoReply { seconds: 30 }),
    ]);
    let (setup, parts) = (Setup::default(), JobParts::default());
    let action = translate();
    setup
        .run_with(&provider, &action, &text, &parts)
        .await
        .unwrap_err();
    assert_eq!(parts.progress().finished, 1);
    provider.sent();
    let result = setup.run_with(&provider, &action, &text, &parts).await;
    assert_eq!(result.unwrap(), foreign(&text).into());
    assert_eq!(provider.sent().len(), 2);
}

/// A server that doesn't stream sends no text for as long as it takes.
#[tokio::test]
async fn a_wait_that_is_over_is_not_shown_any_more() {
    let text = chapters(&FIVE[..3]);
    let half: Vec<String> = foreign(&chapter("third"))
        .lines()
        .take(4)
        .map(String::from)
        .collect();
    let provider = Scripted::new([
        Good,
        Fails(TranslateError::RateLimited),
        Text(foreign(&chapter("second"))),
        Text(half.join("\n")),
        Resumes(foreign(&chapter("third"))),
    ]);
    let parts = Arc::new(JobParts::default());
    *provider.watched.lock().unwrap() = Some(parts.clone());
    let result = Setup::default();
    let action = translate();
    let result = result.run_with(&provider, &action, &text, &parts).await;
    assert_eq!(result.unwrap(), foreign(&text).into());
    let seen = provider.seen.lock().unwrap();
    // The last requests: refused, sent again, third, third again (which
    // waits and goes on).
    let phases: Vec<Phase> = seen[seen.len() - 6..].iter().map(|p| p.phase).collect();
    assert_eq!(
        phases[..4],
        [Phase::Working, Phase::Working, Phase::Working, Phase::Again]
    );
    assert!(matches!(phases[4], Phase::Waiting { .. }));
    assert_eq!(phases[5], Phase::Again);
}

#[tokio::test]
async fn the_progress_only_grows() {
    let text = chapters(&FIVE);
    let short = || Text("Kurz.".into());
    let provider = Scripted::new([
        Good,
        short(),
        Good,
        Wait(Duration::ZERO),
        Good,
        Fails(TranslateError::NoReply { seconds: 30 }),
    ]);
    let parts = Arc::new(JobParts::default());
    *provider.watched.lock().unwrap() = Some(parts.clone());
    let setup = Setup::default();
    let action = translate();
    let error = setup.run_with(&provider, &action, &text, &parts).await;
    assert!(matches!(error, Err(TranslateError::NoReply { .. })));
    let first = std::mem::take(&mut *provider.seen.lock().unwrap());
    let result = setup.run_with(&provider, &action, &text, &parts).await;
    result.unwrap();
    let second = std::mem::take(&mut *provider.seen.lock().unwrap());
    for seen in [&first, &second] {
        assert!(seen.is_sorted_by(|a, b| a.fraction <= b.fraction && a.finished <= b.finished));
        assert!(seen.iter().all(|p| p.parts == 5 && p.fraction <= 1.0));
    }
    let phases = |phase: fn(&Phase) -> bool| first.iter().filter(|p| phase(&p.phase)).count();
    assert!(phases(|phase| *phase == Phase::Again) > 0);
    assert!(phases(|phase| matches!(phase, Phase::Waiting { .. })) > 0);
    // A retry goes on where the job stopped.
    assert_eq!(second[0].part, 4);
    assert_eq!(second[0].finished, 3);
    assert!(second[0].fraction > 0.5);
    assert_eq!(parts.progress().fraction, 1.0);
}

// ===================================================================
// Joining
// ===================================================================

#[tokio::test]
async fn windows_line_ends_come_back() {
    let setup = Setup::default();
    let long = chapters(&FIVE[..3]);
    let windows = long.replace('\n', "\r\n");
    // The model answers with its own line ends.
    let replies = FIVE[..3].iter().map(|name| Text(foreign(&chapter(name))));
    let provider = Scripted::new(replies);
    let result = setup.run(&provider, &windows).await.unwrap();
    assert_eq!(result, foreign(&windows).into());

    let provider = Scripted::new([Text("Hallo\nWelt".into())]);
    let result = setup.run(&provider, "Hello\r\nworld").await.unwrap();
    assert_eq!(result.text, "Hallo\r\nWelt");
    // Mixed or none: as the model writes it.
    for source in ["Hello\r\nworld\nand all", "Hello world"] {
        let provider = Scripted::new([Text("Hallo\nWelt\nund alle".into())]);
        let result = setup.run(&provider, source).await.unwrap();
        assert_eq!(result.text, "Hallo\nWelt\nund alle");
    }
}

/// Chinese has no space between sentences, other languages need one.
#[tokio::test]
async fn sentences_are_joined_as_the_language_wants() {
    let setup = Setup::default();
    let english = "They walked along the river and talked about the weather. ".repeat(100);
    let provider = Scripted::new((0..2).map(|_| Text("他们沿着河边散步。".repeat(110))));
    let action = Action::Translate {
        code: "zh".into(),
        label: Some("中文".into()),
    };
    let parts = JobParts::default();
    let result = setup.run_with(&provider, &action, english.trim(), &parts);
    let result = result.await.unwrap();
    assert!(!result.text.contains(' '));

    let chinese = "他们沿着河边散步，谈论天气。".repeat(120);
    let reply = "They walked along the river and talked. ".repeat(60);
    let provider = Scripted::new((0..2).map(|_| Text(reply.clone())));
    let action = Action::Translate {
        code: "en".into(),
        label: None,
    };
    let parts = JobParts::default();
    let result = setup.run_with(&provider, &action, &chinese, &parts);
    let result = result.await.unwrap();
    assert_eq!(provider.sent().len(), 2);
    assert_eq!(result.text, reply.repeat(2).trim_end());
}

// ===================================================================
// Formatting
// ===================================================================

const REPORT: &str = "Please read the report by today.";
const REPORT_HTML: &str = "<p>Please read the <a href=\"https://example.com/r?key=s3cret\">report\
    </a> by <b>today</b>.</p>";
const RULE: &str = "The text contains numbered tags such as <1>word</1>. Keep each tag exactly \
    once, around the matching words. Keep one output line per input line.";

#[tokio::test]
async fn formatted_text_goes_out_with_tags_and_comes_back_formatted() {
    // One entry goes across a tag.
    let setup = Setup::with_terms(&[("read the report", "Bericht lesen")]);
    let text = "Please read the report by today.\n";
    let plain = Scripted::new([Text("Bitte bis heute den Bericht lesen.".into())]);
    setup.run(&plain, text).await.unwrap();
    let [plain] = &plain.sent()[..] else {
        panic!("one request");
    };
    assert!(plain.system.contains("Bericht lesen"));

    let setup = setup.formatted(REPORT_HTML, text);
    let reply = "Bitte bis <2>heute</2> den <1>Bericht</1> lesen.";
    let provider = Scripted::new([Text(reply.into())]);
    let result = setup.run(&provider, text).await.unwrap();
    assert_eq!(
        provider.sent(),
        [Sent {
            system: format!("{}\n\n{RULE}", plain.system.trim_end()),
            user: "Please read the <1>report</1> by <2>today</2>.\n".into(),
            ..plain.clone()
        }],
        "the address stays here"
    );
    assert_eq!(result.text, "Bitte bis heute den Bericht lesen.");
    assert_eq!(result.findings, []);
    assert_eq!(
        result.html.unwrap(),
        "Bitte bis <b>heute</b> den <a href=\"https://example.com/r?key=s3cret\">Bericht</a> \
         lesen."
    );
}

#[tokio::test]
async fn formatting_of_whole_lines_changes_nothing_in_the_request() {
    let text = "Offer\n\nThe price is $40.\nIt is final.";
    let html = "<h2>Offer</h2><ul><li>The price is $40.</li><li><b>It is final.</b></li></ul>";
    let reply = "Angebot\n\nDer Preis ist $40.\nEr ist endgültig.";
    let plain = Scripted::new([Text(reply.into())]);
    let expected = Setup::default().run(&plain, text).await.unwrap();
    let provider = Scripted::new([Text(reply.into())]);
    let setup = Setup::default().formatted(html, text);
    let result = setup.run(&provider, text).await.unwrap();
    assert_eq!(provider.sent(), plain.sent());
    assert_eq!((&result.text, &expected.html), (&expected.text, &None));
    assert_eq!(
        result.html.unwrap(),
        "<h2>Angebot</h2><ul><li>Der Preis ist $40.</li><li><b>Er ist endgültig.</b></li></ul>"
    );
}

/// It would be a second time to pay for.
#[tokio::test]
async fn lost_formatting_is_no_reason_to_ask_again() {
    let setup = Setup::default().formatted(REPORT_HTML, REPORT);
    for reply in [
        "Bitte bis heute den Bericht lesen.",
        "Bitte bis heute den <1>Bericht</1> lesen.",
        "Bitte bis <2>heute den <1>Bericht</1></2> lesen.",
        "Bitte bis <2>heute</2> den <1>Bericht</1> <1></1>lesen.",
        "Bitte bis <2>heute</2> den <1>Bericht</3> lesen.",
    ] {
        let provider = Scripted::new([Text(reply.into())]);
        let result = setup.run(&provider, REPORT).await.unwrap();
        assert_eq!(result.text, "Bitte bis heute den Bericht lesen.", "{reply}");
        assert_eq!((result.html, result.findings), (None, vec![]), "{reply}");
        assert_eq!(provider.sent().len(), 1, "{reply}");
    }
}

/// Unlike whole tags, the rest of one can't be removed.
#[tokio::test]
async fn a_piece_of_a_tag_in_the_text_is_a_leftover() {
    let setup = Setup::default().formatted(REPORT_HTML, REPORT);
    let good = "Bitte bis <2>heute</2> den <1>Bericht</1> lesen.";
    let bad = "Bitte bis <2>heute</2> den <1>Bericht</1 lesen.";
    let provider = Scripted::new([Text(bad.into()), Text(good.into())]);
    let result = setup.run(&provider, REPORT).await.unwrap();
    assert_eq!(result.text, "Bitte bis heute den Bericht lesen.");
    assert!(result.html.is_some());
    assert_eq!(result.findings, []);
    let sent = provider.sent();
    assert_eq!(sent.len(), 2);
    assert!(sent[1]
        .system
        .ends_with("\n- Write the numbered tags exactly like <1> and </1>."));

    let provider = Scripted::new([Text(bad.into()), Text(bad.into())]);
    let result = setup.run(&provider, REPORT).await.unwrap();
    assert_eq!(result.text, "Bitte bis heute den Bericht</1 lesen.");
    assert_eq!(result.html, None);
    assert_eq!(issues(&result), [Issue::Marker("</1".into())]);

    // Without tags in the request it is something else.
    let provider = Scripted::new([Text("Bitte</1 lesen.".into())]);
    let result = Setup::default().run(&provider, "Please read.").await;
    assert_eq!(result.unwrap().findings, []);
}

#[tokio::test]
async fn what_stands_around_a_reply_doesnt_cost_the_formatting() {
    let setup = Setup::default().formatted(REPORT_HTML, REPORT);
    let good = "Bitte bis <2>heute</2> den <1>Bericht</1> lesen.";
    for reply in [
        format!("<think>The user wants <1>report</1>.</think>\n{good}"),
        format!("The report.\n</think>\n\n{good}"),
        format!("Here is the translation:\n\n{good}"),
        format!("```\n{good}\n```"),
        format!("\"{good}\""),
    ] {
        let provider = Scripted::new([Text(reply.clone())]);
        let result = setup.run(&provider, REPORT).await.unwrap();
        assert_eq!(result.text, "Bitte bis heute den Bericht lesen.", "{reply}");
        assert!(result
            .html
            .is_some_and(|html| html.contains("<b>heute</b>")));
    }
}

/// The checks see the text without the numbered tags, so a real one counts.
#[tokio::test]
async fn formatted_text_is_checked_like_any_other() {
    let text = "Dear {name}, please put <br> after the 30 words.";
    let html =
        "<div>Dear {name}, please put <code>&lt;br&gt;</code> after the <i>30 words</i>.</div>";
    let setup = Setup::default().formatted(html, text);
    let sent = "Dear {name}, please put <1><br></1> after the <2>30 words</2>.";
    let good = "Hallo {name}, bitte <1><br></1> nach den <2>30 Wörtern</2> einfügen.";
    let provider = Scripted::new([Text(good.into())]);
    let expected = setup.run(&provider, text).await.unwrap();
    assert_eq!(
        expected.text,
        "Hallo {name}, bitte <br> nach den 30 Wörtern einfügen."
    );
    assert_eq!(expected.findings, []);
    let formatted = expected.html.as_deref();
    assert!(formatted.is_some_and(|html| html.contains("<code>&lt;br&gt;</code>")));
    let [first] = &provider.sent()[..] else {
        panic!("one request");
    };
    assert_eq!(first.user, sent);

    // Without the name, with another number and without the real tag.
    for (bad, issue) in [
        (good.replace(" {name}", ""), Issue::Span("{name}".into())),
        (good.replace("<br>", "br"), Issue::Span("<br>".into())),
        (good.replace("30", "40"), Issue::Number("30".into())),
    ] {
        let provider = Scripted::new([Text(bad.clone()), Text(good.into())]);
        let result = setup.run(&provider, text).await.unwrap();
        assert_eq!(result, expected, "{bad}");
        let [_, second] = &provider.sent()[..] else {
            panic!("asked again: {bad}");
        };
        assert_eq!(second.user, sent);
        let system = format!(
            "{}\n\nA previous attempt had these problems. Avoid them:\n- {}",
            first.system,
            issue.correction()
        );
        assert_eq!(second.system, system);

        // It stays with its warning, and formatted.
        let provider = Scripted::new([Text(bad.clone()), Text(bad.clone())]);
        let result = setup.run(&provider, text).await.unwrap();
        assert_eq!(issues(&result), [issue], "{bad}");
        assert!(result.html.is_some(), "{bad}");
    }
}

#[tokio::test]
async fn a_text_in_several_parts_goes_out_without_its_formatting() {
    let text = format!("{}\n\n{REPORT}", chapters(&FIVE[..2]));
    let paragraphs = text.split("\n\n").map(|p| p.replace('\n', "<br>"));
    let html: String = paragraphs.map(|p| format!("<p>{p}</p>")).collect();
    let html = html.replace("today", "<b>today</b>");
    let plain = Scripted::default();
    let expected = Setup::default().run(&plain, &text).await.unwrap();
    let plain = plain.sent();
    assert!(plain.len() > 1);
    let provider = Scripted::default();
    let setup = Setup::default().formatted(&html, &text);
    assert_eq!(setup.run(&provider, &text).await.unwrap(), expected);
    assert_eq!(provider.sent(), plain);
}

#[tokio::test]
async fn own_prompts_may_give_the_words_with_a_tag_up() {
    let own = "Into {{ target_language }}, briefly.{{ glossary_block }}";
    let custom = Action::Custom {
        instruction: "Summarize it in three words".into(),
    };
    for action in [translate(), custom] {
        let setup = Setup::with_template(TemplateKind::Translate, own);
        let setup = setup.formatted(REPORT_HTML, REPORT);
        let formatted = "Den <1>Bericht</1> bis <2>heute</2>.";
        let provider = Scripted::new([Text(formatted.into()), Text("- <1>Bericht</1>".into())]);
        let parts = JobParts::default();
        let result = setup.run_with(&provider, &action, REPORT, &parts).await;
        let result = result.unwrap();
        assert_eq!(result.text, "Den Bericht bis heute.");
        assert!(result.html.unwrap().contains(">Bericht</a>"));
        let result = setup.run_with(&provider, &action, REPORT, &parts).await;
        assert_eq!(result.unwrap(), "- Bericht".into());
        let sent = provider.sent();
        assert_eq!(sent.len(), 2);
        assert!(sent[0].system.ends_with(
            "Keep each tag exactly once, around the matching words, if the result still has them."
        ));
    }
}

// ===================================================================
// Privacy
// ===================================================================

#[tokio::test]
async fn debug_output_holds_no_text() {
    let text = chapters(&FIVE[..2]);
    let provider = Scripted::default();
    let parts = JobParts::default();
    let setup = Setup::default();
    let action = translate();
    let result = setup.run_with(&provider, &action, &text, &parts);
    let shown = format!("{:?} {parts:?}", result.await.unwrap());
    assert!(shown.contains("done: 2"), "{shown}");
    assert!(shown.len() < 300, "{shown}");
    assert!(!shown.contains("river") && !shown.contains(&foreign("river")));

    let setup = Setup::default().formatted(REPORT_HTML, REPORT);
    let reply = "Bitte bis <2>heute</2> den <1>Bericht</1> lesen.";
    let provider = Scripted::new([Text(reply.into())]);
    let result = setup.run(&provider, REPORT).await.unwrap();
    assert_eq!(
        format!("{result:?}"),
        "Translated { chars: 34, findings: 0, formatted: true }"
    );
}
