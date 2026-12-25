//! A job with corrected sentences to show the model, and one without.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use clipt9n::config::{Config, ProviderEndpoint};
use clipt9n::error::TranslateError;
use clipt9n::glossary::Glossary;
use clipt9n::llm::anthropic::AnthropicProvider;
use clipt9n::llm::openai::OpenAiCompatibleProvider;
use clipt9n::llm::profiles::{ProviderImplementation, PROVIDER_PROFILES};
use clipt9n::llm::templates::{render, TemplateContext, TemplateKind, Templates};
use clipt9n::llm::{ChatReply, ChatRequest, LlmProvider, OnEvent};
use clipt9n::markup::{self, Template};
use clipt9n::memory::{Example, ExampleSource};
use clipt9n::translator::{Action, JobParts, Translated, Translator};
use wiremock::{Mock, MockServer, ResponseTemplate};
use zeroize::Zeroizing;

fn translate() -> Action {
    Action::Translate {
        code: "de".into(),
        label: None,
    }
}

/// The same examples for every part, and what it was asked.
#[derive(Default)]
struct Given {
    examples: Vec<Example>,
    /// The parts, with the weight of what goes along with them.
    asked: Mutex<Vec<(String, usize)>>,
    /// How many it may give each time.
    most: Mutex<Vec<usize>>,
}

impl Given {
    fn new(examples: &[(&str, &str)]) -> Self {
        let example = |(source, target): &(&str, &str)| Example {
            source: source.to_string(),
            target: target.to_string(),
        };
        Self {
            examples: examples.iter().map(example).collect(),
            ..Self::default()
        }
    }
}

impl ExampleSource for Given {
    fn for_part(&self, part: &str, context: usize, most: usize) -> Vec<Example> {
        self.asked.lock().unwrap().push((part.into(), context));
        self.most.lock().unwrap().push(most);
        self.examples.iter().take(most).cloned().collect()
    }
}

// ===================================================================
// Without examples
// ===================================================================

const TEXT: &str = "  \"Good morning\", she wrote.\nThe boat\tis here – at 9:30. 你好 😀\n";

/// The body of the only request.
async fn body(implementation: ProviderImplementation, examples: Option<&Given>) -> String {
    let server = MockServer::start().await;
    let text = "\"Guten Morgen\", schrieb sie.\nDas Boot ist da – um 9:30. 你好 😀";
    let reply = serde_json::json!({
        "content": [{"type": "text", "text": text}],
        "stop_reason": "end_turn",
        "choices": [{"message": {"content": text}, "finish_reason": "stop"}],
    });
    let reply = ResponseTemplate::new(200).set_body_json(reply);
    let any = Mock::given(wiremock::matchers::any());
    any.respond_with(reply).mount(&server).await;

    let endpoint = ProviderEndpoint::parse(&server.uri(), true).unwrap();
    let key = Zeroizing::new("a key".to_string());
    let timeout = Duration::from_secs(20);
    let provider: Box<dyn LlmProvider> = match implementation {
        ProviderImplementation::Anthropic => {
            Box::new(AnthropicProvider::new(endpoint, key, "a-model", timeout).unwrap())
        }
        ProviderImplementation::OpenAiCompatible => {
            Box::new(OpenAiCompatibleProvider::new(endpoint, key, "a-model", timeout).unwrap())
        }
    };
    let (config, templates, glossary) =
        (Config::default(), Templates::built_in(), Glossary::empty());
    let mut translator = Translator::new(&config, provider.as_ref(), &templates, &glossary);
    if let Some(examples) = examples {
        translator = translator.with_examples(examples);
    }
    let (action, parts) = (translate(), JobParts::default());
    translator.run(&action, TEXT, None, &parts).await.unwrap();
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    String::from_utf8(requests[0].body.clone()).unwrap()
}

/// Byte for byte, whether nobody looks for examples or there are none.
#[tokio::test]
async fn a_request_without_examples_is_the_same_as_ever() {
    let context = TemplateContext::for_translate("Deutsch", "");
    let context = context.with_source_language(Some("English"));
    let system = render(&Templates::built_in(), TemplateKind::Translate, &context).unwrap();
    let quoted = |text: &str| serde_json::to_string(text).unwrap();
    let (system, user) = (quoted(&system), quoted(TEXT));
    assert_eq!(PROVIDER_PROFILES.len(), 5);
    for profile in PROVIDER_PROFILES {
        let expected = match profile.implementation {
            ProviderImplementation::Anthropic => format!(
                r#"{{"model":"a-model","max_tokens":16000,"system":{system},"messages":[{{"role":"user","content":{user}}}],"stream":true}}"#
            ),
            ProviderImplementation::OpenAiCompatible => format!(
                r#"{{"model":"a-model","messages":[{{"role":"system","content":{system}}},{{"role":"user","content":{user}}}],"stream":true}}"#
            ),
        };
        let none = Given::default();
        for examples in [None, Some(&none)] {
            let sent = body(profile.implementation, examples).await;
            assert_eq!(sent, expected, "{}", profile.id);
        }
        // With one there are two more messages, and nothing else changes.
        let one = Given::new(&[("The boat is late.", "Das Boot hat Verspätung.")]);
        let turns = r#"{"role":"user","content":"The boat is late."},{"role":"assistant","content":"Das Boot hat Verspätung."},"#;
        let at = expected.rfind(r#"{"role":"user""#).unwrap();
        let expected = format!("{}{turns}{}", &expected[..at], &expected[at..]);
        assert_eq!(body(profile.implementation, Some(&one)).await, expected);
    }
}

// ===================================================================
// With examples
// ===================================================================

type Turns = Vec<(String, String)>;

/// Answers from a script, and says what it was sent.
struct Scripted {
    replies: Mutex<VecDeque<Result<String, TranslateError>>>,
    /// The system prompt, the turns before the text, and the text.
    sent: Mutex<Vec<(String, Turns, String)>>,
}

impl Scripted {
    fn new<const N: usize>(replies: [Result<&str, TranslateError>; N]) -> Self {
        let replies = replies.map(|reply| reply.map(str::to_string));
        Self {
            replies: Mutex::new(replies.into()),
            sent: Mutex::default(),
        }
    }

    fn turns(&self) -> Vec<Turns> {
        let sent = self.sent.lock().unwrap();
        sent.iter().map(|(_, turns, _)| turns.clone()).collect()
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
        _: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        let turns = request.earlier.iter();
        let turns = turns.map(|(a, b)| (a.to_string(), b.to_string())).collect();
        let sent = (request.system.into(), turns, request.user.into());
        self.sent.lock().unwrap().push(sent);
        let reply = self.replies.lock().unwrap().pop_front();
        reply
            .expect("one request more than expected")
            .map(ChatReply::from)
    }
}

async fn run(
    provider: &Scripted,
    examples: &Given,
    text: &str,
) -> Result<Translated, TranslateError> {
    run_formatted(provider, examples, text, None, &JobParts::default()).await
}

async fn run_formatted(
    provider: &Scripted,
    examples: &Given,
    text: &str,
    markup: Option<&Template>,
    parts: &JobParts,
) -> Result<Translated, TranslateError> {
    let (config, templates, glossary) =
        (Config::default(), Templates::built_in(), Glossary::empty());
    Translator::new(&config, provider, &templates, &glossary)
        .with_examples(examples)
        .with_pauses(Duration::from_millis(1))
        .run(&translate(), text, markup, parts)
        .await
}

const HARBOUR: (&str, &str) = (
    "The boat leaves the harbour on Monday.",
    "Das Boot verlässt den Hafen am Montag.",
);
const ON_FRIDAY: &str = "The boat leaves the harbour on Friday.";
const RIGHT: &str = "Das Boot verlässt den Hafen am Freitag.";
const COPIED: &str = HARBOUR.1;

fn turn((source, target): (&str, &str)) -> (String, String) {
    (source.into(), target.into())
}

#[tokio::test]
async fn an_example_goes_along_and_a_good_reply_is_taken() {
    let given = Given::new(&[HARBOUR]);
    let provider = Scripted::new([Ok(RIGHT)]);
    let result = run(&provider, &given, ON_FRIDAY).await.unwrap();
    assert_eq!((result.text.as_str(), result.findings.len()), (RIGHT, 0));
    assert_eq!(provider.turns(), [vec![turn(HARBOUR)]]);
    assert_eq!(*given.asked.lock().unwrap(), [(ON_FRIDAY.to_string(), 0)]);
}

/// The same text once more is no copy.
#[tokio::test]
async fn the_translation_of_the_very_same_sentence_is_taken() {
    let given = Given::new(&[HARBOUR]);
    let provider = Scripted::new([Ok(HARBOUR.1)]);
    let result = run(&provider, &given, HARBOUR.0).await.unwrap();
    assert_eq!(result.text, HARBOUR.1);
}

#[tokio::test]
async fn a_copied_reply_is_asked_for_again_without_examples() {
    let given = Given::new(&[HARBOUR]);
    let provider = Scripted::new([Ok(COPIED), Ok(RIGHT)]);
    let result = run(&provider, &given, ON_FRIDAY).await.unwrap();
    // Without a warning: the suspicion can be wrong.
    assert_eq!((result.text.as_str(), result.findings.len()), (RIGHT, 0));
    let sent = provider.sent.lock().unwrap();
    let [(first, _, text), (second, turns, again)] = &sent[..] else {
        panic!("{} requests", sent.len());
    };
    assert_eq!((first, text), (second, again));
    assert!(turns.is_empty());
    assert_eq!(given.asked.lock().unwrap().len(), 1);
}

/// Examples are chosen and compared by the words, never by the tags, and the
/// formatting comes back also from the second request.
#[tokio::test]
async fn a_formatted_text_gets_examples_and_keeps_its_formatting() {
    let given = Given::new(&[HARBOUR]);
    let html = "<p>The boat leaves the harbour on <b>Friday</b>.</p>";
    let formatting = markup::parse(html, ON_FRIDAY).unwrap();
    let reply = "Das Boot verlässt den Hafen am <1>Freitag</1>.";
    let copied = "Das Boot verlässt den Hafen am <1>Montag</1>.";
    for replies in [vec![reply], vec![copied, reply]] {
        let provider = Scripted::new([]);
        let script = replies.iter().map(|reply| Ok(reply.to_string()));
        *provider.replies.lock().unwrap() = script.collect();
        let parts = JobParts::default();
        let result = run_formatted(&provider, &given, ON_FRIDAY, Some(&formatting), &parts);
        let result = result.await.unwrap();
        assert_eq!((result.text.as_str(), result.findings.len()), (RIGHT, 0));
        let html = result.html.expect("the formatting");
        assert!(html.contains("<b>Freitag</b>"), "{html}");
        assert_eq!(provider.turns()[0], [turn(HARBOUR)]);
        assert_eq!(provider.turns().len(), replies.len());
        assert_eq!(given.asked.lock().unwrap().pop().unwrap().0, ON_FRIDAY);
    }
}

/// The second reply is what the user gets, even if it is the same.
#[tokio::test]
async fn there_is_one_second_request_and_no_third() {
    let given = Given::new(&[HARBOUR]);
    let provider = Scripted::new([Ok(COPIED), Ok(COPIED)]);
    let result = run(&provider, &given, ON_FRIDAY).await.unwrap();
    assert_eq!(result.text, COPIED);

    // Nor one for a damaged second reply: that has its warning.
    let source = "The boat leaves the harbour on Friday with 48213 lamps.";
    let provider = Scripted::new([Ok(COPIED), Ok(RIGHT)]);
    let result = run(&provider, &given, source).await.unwrap();
    assert_eq!((result.text.as_str(), result.findings.len()), (RIGHT, 1));
}

#[tokio::test]
async fn if_the_second_request_fails_the_copy_is_not_delivered() {
    let given = Given::new(&[HARBOUR]);
    for error in [
        TranslateError::EmptyReply,
        TranslateError::Declined,
        TranslateError::IncompleteReply,
        TranslateError::Timeout,
    ] {
        let expected = error.category();
        let provider = Scripted::new([Ok(COPIED), Err(error)]);
        let error = run(&provider, &given, ON_FRIDAY).await.unwrap_err();
        assert_eq!(error.category(), expected);
    }
}

/// The request for a damaged reply has other reasons, and no examples
/// either.
#[tokio::test]
async fn a_correction_is_asked_for_without_examples() {
    let given = Given::new(&[HARBOUR]);
    let source = "The boat leaves the harbour on Friday with 48213 lamps.";
    let good = "Das Boot verlässt den Hafen am Freitag mit 48213 Lampen.";
    let provider = Scripted::new([
        Ok("Das Boot verlässt den Hafen am Freitag mit vielen Lampen."),
        Ok(good),
    ]);
    let result = run(&provider, &given, source).await.unwrap();
    assert_eq!((result.text.as_str(), result.findings.len()), (good, 0));
    assert_eq!(provider.turns(), [vec![turn(HARBOUR)], vec![]]);
}

/// A part of a long text, with a sentence like the example at its end.
fn part(name: &str) -> String {
    let sentence = format!("The {name} chapter tells how the two of them walked along the river. ");
    let paragraph = sentence.repeat(6).trim_end().to_string();
    format!("{}\n{ON_FRIDAY}", vec![paragraph; 7].join("\n"))
}

/// Its translation, with `last` for the last sentence.
fn translated(name: &str, last: &str) -> String {
    let sentence = format!("Das Kapitel {name} erzählt, wie die beiden am Fluss entlanggingen. ");
    let paragraph = sentence.repeat(6).trim_end().to_string();
    format!("{}\n{last}", vec![paragraph; 7].join("\n"))
}

#[tokio::test]
async fn in_a_long_text_the_end_of_the_part_before_comes_last() {
    let text = [part("first"), part("second")].join("\n\n");
    let given = Given::new(&[("The lamp is new.", "Die Lampe ist neu."), HARBOUR]);
    let (one, two) = (translated("eins", RIGHT), translated("zwei", RIGHT));
    let provider = Scripted::new([Ok(&one), Ok(&two)]);
    let result = run(&provider, &given, &text).await.unwrap();
    assert_eq!(result.text, format!("{one}\n\n{two}"));
    let turns = provider.turns();
    assert_eq!(turns[0].len(), 2);
    assert_eq!(turns[1][..2], turns[0][..]);
    assert_eq!(turns[1].len(), 3);
    assert!(turns[1][2].0.ends_with(ON_FRIDAY) && turns[1][2].1.ends_with(RIGHT));
    // It is asked anew for each part, and told what else goes along.
    let asked = given.asked.lock().unwrap();
    assert_eq!((asked.len(), asked[0].1), (2, 0));
    assert!(asked[1].1 > 0);
}

/// Six in all, however many parts there are.
#[tokio::test]
async fn a_long_text_does_not_get_more_and_more() {
    let names = ["first", "second", "third", "fourth", "fifth"];
    let text = names.map(part).join("\n\n");
    let given = Given::new(&[("The lamp is new.", "Die Lampe ist neu."), HARBOUR]);
    let replies = ["eins", "zwei", "drei", "vier", "fünf"].map(|n| translated(n, RIGHT));
    let provider = Scripted::new(replies.each_ref().map(|reply| Ok(reply.as_str())));
    run(&provider, &given, &text).await.unwrap();
    let examples = |turns: &Turns| turns.iter().filter(|t| **t == turn(HARBOUR)).count() * 2;
    let sent: Vec<usize> = provider.turns().iter().map(examples).collect();
    assert_eq!(sent, [2, 2, 2, 0, 0]);
    assert_eq!(*given.most.lock().unwrap(), [6, 4, 2]);
}

/// A retry goes on counting. Only what nobody answered goes along again.
#[tokio::test]
async fn a_retry_does_not_start_with_six_new_ones() {
    let names = ["first", "second", "third", "fourth", "fifth"];
    let text = names.map(part).join("\n\n");
    let given = Given::new(&[("The lamp is new.", "Die Lampe ist neu."), HARBOUR]);
    let replies = ["eins", "zwei", "drei", "vier", "fünf"].map(|n| translated(n, RIGHT));
    let [one, two, three, four, five] = replies.each_ref().map(|reply| Ok(reply.as_str()));
    let refused = || {
        Err(TranslateError::Provider {
            status: 500,
            message: String::new(),
        })
    };
    let provider = Scripted::new([one, two, refused(), refused(), three, four, five]);
    let parts = JobParts::default();
    for left in [2, 2, 0] {
        let result = run_formatted(&provider, &given, &text, None, &parts).await;
        assert_eq!(result.is_ok(), left == 0);
        assert_eq!(parts.examples_left(), left);
    }
    let examples = |turns: &Turns| turns.iter().filter(|t| **t == turn(HARBOUR)).count() * 2;
    let sent: Vec<usize> = provider.turns().iter().map(examples).collect();
    assert_eq!(sent, [2, 2, 2, 2, 2, 0, 0]);
}

#[tokio::test]
async fn a_copied_part_that_fails_again_stays_in_the_original_language() {
    let text = [part("first"), part("second")].join("\n\n");
    let given = Given::new(&[HARBOUR]);
    let (one, two) = (translated("eins", RIGHT), translated("zwei", COPIED));
    let provider = Scripted::new([Ok(&one), Ok(&two), Err(TranslateError::EmptyReply)]);
    let result = run(&provider, &given, &text).await.unwrap();
    assert_eq!(result.text, format!("{one}\n\n{}", part("second")));
    assert_eq!(result.findings.len(), 1);
    // The end of the first part still goes along.
    let turns = provider.turns();
    assert_eq!((turns[1].len(), turns[2].len()), (2, 1));
    assert_eq!(turns[1][1], turns[2][0]);
}

/// Each attempt asks for the examples: one may be deleted meanwhile.
#[tokio::test]
async fn a_request_sent_again_gets_the_examples_of_that_moment() {
    struct Deleted(Mutex<Vec<Example>>);
    impl ExampleSource for Deleted {
        fn for_part(&self, _: &str, _: usize, _: usize) -> Vec<Example> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }
    let text = [part("first"), part("second")].join("\n\n");
    let given = Deleted(Mutex::new(Given::new(&[HARBOUR]).examples));
    let (one, two) = (translated("eins", RIGHT), translated("zwei", RIGHT));
    let provider = Scripted::new([Err(TranslateError::Timeout), Ok(&one), Ok(&two)]);
    let (config, templates, glossary) =
        (Config::default(), Templates::built_in(), Glossary::empty());
    let translator = Translator::new(&config, &provider, &templates, &glossary)
        .with_examples(&given)
        .with_pauses(Duration::from_millis(1));
    let (action, parts) = (translate(), JobParts::default());
    translator.run(&action, &text, None, &parts).await.unwrap();
    let turns = provider.turns();
    assert_eq!((turns[0].len(), turns[1].len()), (1, 0));
}

#[test]
fn debugging_output_has_no_text() {
    let given = Given::new(&[HARBOUR]);
    let shown = format!("{:?}", given.examples);
    assert!(
        !shown.contains("boat") && !shown.contains("Boot"),
        "{shown}"
    );
}
