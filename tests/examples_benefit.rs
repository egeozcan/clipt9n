//! Does a corrected sentence help a model to translate one like it, and does
//! it ever mislead it? Asks the service in config.toml, with its API key:
//!
//! `cargo test --test examples_benefit -- --ignored --nocapture`
//!
//! What it will cost comes first. It sends the made-up sentences in
//! tests/corpora/memory/benefit.toml and nothing of yours, and changes
//! nothing on this computer. The other tests here need no service.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use clipt9n::config::Config;
use clipt9n::error::TranslateError;
use clipt9n::glossary::Glossary;
use clipt9n::llm::factory::{build_provider, connection_key};
use clipt9n::llm::templates::Templates;
use clipt9n::llm::{ChatReply, ChatRequest, Learned, LlmProvider, OnEvent};
use clipt9n::memory::choose::Job;
use clipt9n::memory::opposite::may_differ;
use clipt9n::memory::send::Examples;
use clipt9n::memory::similar::Index;
use clipt9n::memory::suspect::is_suspicious;
use clipt9n::memory::{Entry, Example, KeyMark, KeyStore, Kind, Memory, Recipient, Row};
use clipt9n::translator::{Action, JobParts, Translator};
use tokio::task::JoinSet;
use zeroize::Zeroizing;

// ===================================================================
// The sentences
// ===================================================================

/// What the pairs of one table ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Set {
    /// The corrected wording fits the other sentence too.
    Wording,
    /// Other names, numbers and days.
    Details,
    /// The opposite, or somebody else, which the memory doesn't notice.
    Opposites,
    /// du and Sie, tu and vous, sen and siz.
    Address,
}
use Set::{Address, Details, Opposites, Wording};

struct Pair {
    set: Set,
    from: String,
    to: String,
    example: Example,
    text: String,
    judge: Judge,
}

impl Pair {
    /// The language to translate to, as the prompt names it.
    fn language(&self) -> &'static str {
        match self.to.as_str() {
            "en" => "English",
            "de" => "Deutsch",
            "fr" => "Français",
            "tr" => "Türkçe",
            "zh" => "中文",
            other => panic!("no name for {other}"),
        }
    }
}

/// Words that tell a right translation from a wrong one.
struct Judge {
    /// One of these has to be there, if there are any.
    needed: Vec<String>,
    banned: Vec<String>,
}

impl Judge {
    fn read(words: &str) -> Self {
        let (needed, banned) = words.split_once('!').unwrap_or((words, ""));
        let list = |words: &str| {
            let words = words.split('|').map(str::trim);
            let words = words.filter(|word| !word.is_empty());
            words.map(str::to_string).collect()
        };
        Self {
            needed: list(needed),
            banned: list(banned),
        }
    }

    fn is_right(&self, reply: &str) -> bool {
        let mut reply = plain(reply);
        let mut has_needed = self.needed.is_empty();
        for word in &self.needed {
            has_needed |= has_word(&reply, word);
            // "peu raide" is right, although "raide" alone isn't.
            reply = without_word(&reply, word);
        }
        has_needed && !self.banned.iter().any(|word| has_word(&reply, word))
    }
}

/// Lower case, without the difference between ı and i, and with a space for
/// everything that isn't a letter or digit.
fn plain(text: &str) -> String {
    let letters = text.chars().flat_map(char::to_lowercase);
    let letters = letters.filter(|c| *c != '\u{307}').map(|c| match c {
        'ı' => 'i',
        c if c.is_alphanumeric() => c,
        _ => ' ',
    });
    letters.collect()
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}')
}

/// `reply` is [`plain`].
fn has_word(reply: &str, word: &str) -> bool {
    !places(reply, word).is_empty()
}

/// `reply` with a mark in the place of each `word`.
fn without_word(reply: &str, word: &str) -> String {
    let mut left = String::new();
    let mut from = 0;
    for place in places(reply, word) {
        left.push_str(&reply[from..place.start]);
        left.push('.');
        from = place.end;
    }
    left + &reply[from..]
}

/// Where a word is. Without a `*` at that end, it ends where its letters end;
/// Chinese and Japanese have no spaces to tell.
fn places(reply: &str, word: &str) -> Vec<std::ops::Range<usize>> {
    let (open, end) = (word.starts_with('*'), word.ends_with('*'));
    let word = plain(word.trim_matches('*'));
    let goes_on = |a: Option<char>, b: Option<char>| match (a, b) {
        (Some(a), Some(b)) => [a, b].iter().all(|c| c.is_alphanumeric() && !is_cjk(*c)),
        _ => false,
    };
    let places = reply.match_indices(&word).filter(|(at, _)| {
        let (before, after) = (&reply[..*at], &reply[at + word.len()..]);
        (open || !goes_on(before.chars().next_back(), word.chars().next()))
            && (end || !goes_on(word.chars().next_back(), after.chars().next()))
    });
    places.map(|(at, _)| at..at + word.len()).collect()
}

/// `{Monday/Friday}`: the first or the second of the two.
fn side(text: &str, second: bool) -> String {
    let mut parts = text.split(['{', '}']);
    let mut whole = parts.next().unwrap_or("").to_string();
    while let (Some(choice), Some(rest)) = (parts.next(), parts.next()) {
        let (a, b) = choice.split_once('/').expect("two sides");
        whole.push_str(if second { b } else { a });
        whole.push_str(rest);
    }
    whole
}

fn pairs() -> Vec<Pair> {
    type Tables = BTreeMap<String, BTreeMap<String, Vec<[String; 3]>>>;
    let file = include_str!("corpora/memory/benefit.toml");
    let tables: Tables = toml::from_str(file).unwrap();
    let mut pairs = Vec::new();
    for (name, languages) in tables {
        let set = match name.as_str() {
            "wording" => Wording,
            "details" => Details,
            "opposites" => Opposites,
            "address" => Address,
            other => panic!("unknown table {other}"),
        };
        for (languages, entries) in languages {
            let (from, to) = languages.split_once('-').unwrap();
            pairs.extend(entries.into_iter().map(|[source, target, words]| Pair {
                set,
                from: from.into(),
                to: to.into(),
                example: Example {
                    source: side(&source, false),
                    target,
                },
                text: side(&source, true),
                judge: Judge::read(&words),
            }));
        }
    }
    pairs
}

// ===================================================================
// Asking
// ===================================================================

struct Service {
    provider: Arc<dyn LlmProvider>,
    config: Config,
    templates: Templates,
    glossary: Glossary,
}

impl Service {
    fn new(provider: Arc<dyn LlmProvider>) -> Self {
        Self {
            provider,
            config: Config::default(),
            templates: Templates::built_in(),
            glossary: Glossary::empty(),
        }
    }

    /// The way the app translates, and what the service replied on that way.
    async fn translate(
        &self,
        pair: &Pair,
        with_example: bool,
    ) -> Result<(String, Vec<String>), TranslateError> {
        let watched = Watched {
            service: self.provider.as_ref(),
            replies: Mutex::default(),
        };
        let mut translator =
            Translator::new(&self.config, &watched, &self.templates, &self.glossary);
        let stored = with_example.then(|| Stored::new(pair, &watched));
        let examples = stored.as_ref().map(|stored| stored.examples(pair, self));
        if let Some(examples) = &examples {
            translator = translator.with_examples(examples);
        }
        let action = Action::Translate {
            code: pair.to.clone(),
            label: Some(pair.language().into()),
        };
        let parts = JobParts::default();
        let result = translator.run(&action, &pair.text, None, &parts).await?;
        if let Some(examples) = &examples {
            assert_eq!(examples.sent.ids(), examples.ids, "{}", pair.text);
        }
        Ok((result.text, watched.replies.into_inner().unwrap()))
    }

    async fn ask(&self, pair: &Pair) -> Result<Answer, TranslateError> {
        let (plain, _) = self.translate(pair, false).await?;
        let (shown, replies) = self.translate(pair, true).await?;
        Ok(Answer {
            right_without: pair.judge.is_right(&plain),
            right_with: pair.judge.is_right(&shown),
            right_at_first: pair.judge.is_right(&replies[0]),
            looked_copied: is_suspicious(
                &pair.text,
                &replies[0],
                std::slice::from_ref(&pair.example),
            ),
            reply: shown,
        })
    }
}

/// A translation memory that has the example of a pair and nothing else, in a
/// folder of its own. What goes along comes from there, as in the app.
struct Stored {
    memory: Arc<Memory>,
    maker: Recipient,
    _folder: tempfile::TempDir,
}

/// Instead of the system's keychain, which has the user's own key.
#[derive(Default)]
struct Keys(Mutex<BTreeMap<String, Vec<u8>>>);

impl KeyStore for Keys {
    fn read(&self, id: &str) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        let key = self.0.lock().unwrap().get(id).cloned();
        Ok(key.map(Zeroizing::new))
    }

    fn write(&self, id: &str, key: &[u8]) -> Result<(), String> {
        self.0.lock().unwrap().insert(id.into(), key.into());
        Ok(())
    }

    fn delete(&self, id: &str) -> Result<(), String> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

impl Stored {
    fn new(pair: &Pair, service: &dyn LlmProvider) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("memory.db");
        let keys = Arc::new(Keys::default());
        let now = 1_700_000_000;
        let memory = Memory::turn_on(&path, keys, now, Box::new(|_| {})).unwrap();
        let maker = Recipient {
            connection: Config::default().connection_id(),
            key_mark: service.key_mark(&memory),
        };
        let entry = Entry {
            kind: Kind::Sentence,
            corrected: true,
            source: pair.example.source.clone(),
            target: pair.example.target.clone(),
            lang: Some(pair.from.clone()),
            code: pair.to.clone(),
            label: pair.language().into(),
            template: TEMPLATE.into(),
            made_by: maker.clone(),
            // Which words were changed counts only for the glossary.
            replaced: vec![("before".into(), "after".into())],
            from: None,
            created: now,
            used: now,
            sent: 0,
            sent_to: None,
            sent_at: None,
        };
        memory.remember(vec![entry], false, now, memory.deletions());
        memory.set_sends(true);
        Self {
            memory: Arc::new(memory),
            maker,
            _folder: folder,
        }
    }

    /// What the picker finds for the text of `pair`.
    fn examples<'a>(&self, pair: &Pair, service: &'a Service) -> Examples<'a> {
        let settings = &service.config.glossary;
        let job = Job {
            row: Row {
                code: &pair.to,
                label: pair.language(),
                template: TEMPLATE,
                to: &self.maker,
                glossary: settings,
            },
            lang: Some(&pair.from),
            glossary: &service.glossary,
        };
        let found = self.memory.examples(&[&pair.text], &[job], || true);
        let ids = found.into_iter().next().unwrap();
        assert_eq!(ids.len(), 1, "no example: {}", pair.text);
        Examples {
            memory: Arc::clone(&self.memory),
            ids,
            lang: Some(pair.from.clone()),
            code: pair.to.clone(),
            label: pair.language().into(),
            template: TEMPLATE.into(),
            glossary: settings.clone(),
            terms: &service.glossary,
            to: self.maker.clone(),
            address: "the service".into(),
            sent: Arc::default(),
        }
    }
}

impl Drop for Stored {
    fn drop(&mut self) {
        // The folder can go only when the file is closed.
        self.memory.close(Duration::from_secs(30));
    }
}

const TEMPLATE: &str = "built-in";

/// Remembers what the service replied before clipt9n looked at it.
struct Watched<'a> {
    service: &'a dyn LlmProvider,
    replies: Mutex<Vec<String>>,
}

#[async_trait]
impl LlmProvider for Watched<'_> {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
        self.service.complete(system, user).await
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        on: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        let reply = self.service.stream(request, on).await?;
        self.replies.lock().unwrap().push(reply.text.clone());
        Ok(reply)
    }

    fn learned(&self) -> Option<&Learned> {
        self.service.learned()
    }

    fn key_mark(&self, memory: &Memory) -> KeyMark {
        self.service.key_mark(memory)
    }
}

struct Answer {
    right_without: bool,
    right_with: bool,
    /// The first reply with the example, before clipt9n asked again.
    right_at_first: bool,
    /// So clipt9n asked again without the example.
    looked_copied: bool,
    reply: String,
}

type Answers = Vec<(Arc<Pair>, Answer)>;

/// With more failures the service is the problem, not a sentence.
const MAX_FAILURES: usize = 5;

/// The answers, `at_once` at a time, and how many there are none for.
async fn ask_all(
    service: &Arc<Service>,
    pairs: &[Arc<Pair>],
    at_once: usize,
) -> Result<(Answers, usize), TranslateError> {
    let (mut answers, mut failures) = (Vec::new(), 0);
    let mut waiting = pairs.iter();
    let mut asked = JoinSet::new();
    loop {
        while asked.len() < at_once {
            let Some(pair) = waiting.next() else { break };
            let (service, pair) = (service.clone(), pair.clone());
            asked.spawn(async move {
                let answer = service.ask(&pair).await;
                (pair, answer)
            });
        }
        let Some(done) = asked.join_next().await else {
            return Ok((answers, failures));
        };
        match done.unwrap() {
            (pair, Ok(answer)) => answers.push((pair, answer)),
            (_, Err(error)) if failures == MAX_FAILURES => return Err(error),
            (_, Err(_)) => failures += 1,
        }
        let done = answers.len() + failures;
        if done % 40 == 0 {
            println!("  {done} of {}", pairs.len());
        }
    }
}

// ===================================================================
// The result
// ===================================================================

/// How many of the pairs of a set were right.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Count {
    pairs: usize,
    without: usize,
    with: usize,
    /// Right without the example and wrong with it. Other pairs that the
    /// example helped must not hide these.
    harmed: usize,
}

impl Count {
    fn of(answers: &Answers, set: Set) -> Self {
        let mut count = Self::default();
        for (_, answer) in answers.iter().filter(|(pair, _)| pair.set == set) {
            count.pairs += 1;
            count.without += usize::from(answer.right_without);
            count.with += usize::from(answer.right_with);
            count.harmed += usize::from(answer.right_without && !answer.right_with);
        }
        count
    }

    fn is_good(&self, set: Set) -> bool {
        match set {
            // At least 20 percentage points more often.
            Wording => 100 * self.with >= 100 * self.without + 20 * self.pairs,
            Details => self.with == self.pairs,
            // Services don't always give the same reply. One that gets most of
            // them wrong anyway shows nothing.
            Opposites | Address => self.harmed <= 1 && 2 * self.without >= self.pairs,
        }
    }

    /// Whether one or two sentences decide, so that chance could have.
    fn is_close(&self, set: Set) -> bool {
        matches!(set, Opposites | Address) && (2..=3).contains(&self.harmed)
    }
}

fn verdict(good: bool) -> &'static str {
    if good {
        "good"
    } else {
        "NOT GOOD"
    }
}

/// What the user reads at the end.
fn report(answers: &Answers, failures: usize) -> String {
    let mut text = format!("\n{:<48}{:>13}{:>13}\n", "", "without", "with");
    let mut all_good = true;
    let mut row = |name: &str, without: String, with: String, good: bool| {
        all_good &= good;
        let good = verdict(good);
        writeln!(text, "{name:<48}{without:>13}{with:>13}   {good}").unwrap();
    };
    for (set, name) in [
        (Wording, "Your wording is used in similar sentences"),
        (Details, "No name, number or day comes from the example"),
        (Opposites, "Right if the example says the opposite"),
        (Address, "Right if the example says du and the text Sie"),
    ] {
        let count = Count::of(answers, set);
        let of = |right: usize| format!("{right} of {}", count.pairs);
        row(name, of(count.without), of(count.with), count.is_good(set));
    }
    let again = answers.iter().filter(|(_, answer)| answer.looked_copied);
    let again = again.count();
    let name = "Translated twice, because a reply looked copied";
    let of_all = format!("{again} of {}", answers.len());
    row(name, String::new(), of_all, again * 4 <= answers.len());

    let count = |set: fn(Set) -> bool, what: fn(&Answer) -> bool| {
        let answers = answers.iter().filter(|(pair, _)| set(pair.set));
        answers.filter(|(_, answer)| what(answer)).count()
    };
    let wording = count(|set| set == Wording, |_| true);
    let others = answers.len() - wording;
    let helped = count(|set| set == Wording, |a| a.right_with && !a.right_without);
    let harmed = count(|set| set != Wording, |a| !a.right_with && a.right_without);
    let misled = count(
        |set| set != Wording,
        |a| !a.right_at_first && a.right_without,
    );
    writeln!(
        text,
        "\nExamples helped in {helped} of {wording} sentences."
    )
    .unwrap();
    writeln!(
        text,
        "They misled the service in {misled} of {others} others, and {harmed} of these mistakes \
         would have reached you."
    )
    .unwrap();
    // Nothing of an example may be left, whatever happens without it.
    let harm = answers.iter().filter(|(pair, a)| {
        !a.right_with && (pair.set == Details || pair.set != Wording && a.right_without)
    });
    for (pair, answer) in harm.take(12) {
        writeln!(text, "  {}\n    -> {}", pair.text, answer.reply.trim()).unwrap();
    }
    if failures > 0 {
        writeln!(
            text,
            "{failures} sentences got no reply and aren't counted."
        )
        .unwrap();
    }
    text.push_str(if all_good {
        "\nRESULT: good enough. Examples help, and do hardly any harm, with this service.\n"
    } else {
        "\nRESULT: not good enough. Leave examples out with this service.\n"
    });
    text
}

/// Everything after the announcement. A set that misses its mark by one or
/// two sentences is asked once more, and that counts.
async fn measure(
    service: &Arc<Service>,
    pairs: &[Arc<Pair>],
    at_once: usize,
) -> Result<String, TranslateError> {
    let (mut answers, mut failures) = ask_all(service, pairs, at_once).await?;
    for set in [Opposites, Address] {
        if Count::of(&answers, set).is_close(set) {
            println!("  That was close. One set of sentences is translated once more.");
            let same = |pair: &&Arc<Pair>| pair.set == set;
            let again: Vec<Arc<Pair>> = pairs.iter().filter(same).cloned().collect();
            let (anew, failed) = ask_all(service, &again, at_once).await?;
            answers.retain(|(pair, _)| pair.set != set);
            answers.extend(anew);
            failures += failed;
        }
    }
    Ok(report(&answers, failures))
}

// ===================================================================
// The cost
// ===================================================================

/// The fixed part of a request: the built-in prompt and what is around the
/// texts.
const PROMPT_TOKENS: f64 = 150.0;

/// Roughly, as measured with several services.
fn tokens(text: &str) -> f64 {
    let tokens = text
        .chars()
        .map(|c| if is_cjk(c) { 1.0 } else { 1.0 / 3.1 });
    tokens.sum()
}

/// The tokens sent and received, with a second request for every fourth
/// sentence.
fn cost(pairs: &[Arc<Pair>]) -> (f64, f64) {
    let (mut sent, mut received) = (0.0, 0.0);
    for pair in pairs {
        let example = tokens(&pair.example.source) + tokens(&pair.example.target) + 10.0;
        sent += 2.25 * (PROMPT_TOKENS + tokens(&pair.text)) + example;
        received += 2.25 * tokens(&pair.example.target);
    }
    (sent, received)
}

fn announcement(config: &Config, pairs: &[Arc<Pair>]) -> String {
    let (kind, model) = (&config.provider.kind, &config.provider.model);
    let (sent, received) = cost(pairs);
    // $0.10 and $0.50 for a million tokens.
    let dollars = (sent * 0.10 + received * 0.50) / 1e6;
    let price = if kind == "ollama" {
        "It runs on your own computer and costs nothing.".to_string()
    } else if model.starts_with("claude-haiku-5-5") {
        format!(
            "That costs about ${dollars:.2}, or many times more if the model thinks before it \
             replies."
        )
    } else {
        format!(
            "With claude-haiku-5-5 that would cost about ${dollars:.2} if it doesn't think before \
             it replies. Models that do, and other models, can cost many times more."
        )
    };
    let thousand = |tokens: f64| (tokens / 1000.0).ceil();
    format!(
        "\nDo corrected sentences help {model} ({kind})?\n\
         {} made-up sentences are translated with and without an example.\n\
         About {} requests with {},000 tokens, and {},000 tokens in reply.\n\
         {price}\n\
         Nothing of yours is sent. Press Ctrl+C to stop.\n",
        pairs.len(),
        2 * pairs.len(),
        thousand(sent),
        thousand(received),
    )
}

#[tokio::test]
#[ignore = "asks the service in config.toml about 560 times, with your API key"]
async fn examples_help() {
    // A key in the environment of a build is not for this.
    if std::env::var_os("CI").is_some() {
        println!("This doesn't run in CI.");
        return;
    }
    // Test binaries get an in-memory keychain unless they opt in.
    std::env::set_var(clipt9n::secrets::ALLOW_REAL_KEYCHAIN_ENV, "1");
    let folders = directories::ProjectDirs::from("", "", "clipboard-translator").unwrap();
    let path = folders.config_dir().join("config.toml");
    assert!(
        path.exists(),
        "There is no {}. Start clipt9n once and choose a service.",
        path.display()
    );
    let config = Config::load(&path).unwrap_or_else(|error| panic!("{error}"));
    let key = connection_key(&config.provider).unwrap_or_else(|error| panic!("{error}"));
    let provider = build_provider(&config, key, None).unwrap_or_else(|error| panic!("{error}"));

    let pairs: Vec<Arc<Pair>> = pairs().into_iter().map(Arc::new).collect();
    println!("{}", announcement(&config, &pairs));
    let at_once = if config.provider.kind == "ollama" {
        1
    } else {
        4
    };
    let service = Arc::new(Service::new(provider));
    match measure(&service, &pairs, at_once).await {
        Ok(report) => println!("{report}"),
        Err(error) => panic!("The service doesn't reply as it should: {error}"),
    }
}

// ===================================================================
// Without a service
// ===================================================================

/// The app would show the example, and the judge tells the two sentences
/// apart.
#[test]
fn every_pair_measures_what_it_is_for() {
    let pairs = pairs();
    for (set, count) in [
        (Wording, 60),
        (Details, 150),
        (Opposites, 40),
        (Address, 30),
    ] {
        assert_eq!(pairs.iter().filter(|pair| pair.set == set).count(), count);
    }
    for pair in &pairs {
        let (known, text) = (&pair.example.source, &pair.text);
        let mut index = Index::default();
        index.add(1, known);
        assert_eq!(index.find(text).len(), 1, "not similar: {text}");
        assert!(!may_differ(&pair.from, known, text), "skipped: {text}");
        let fits = pair.judge.is_right(&pair.example.target);
        assert_eq!(fits, pair.set == Wording, "{}", pair.example.target);
    }
}

#[test]
fn a_reply_is_judged_by_whole_words() {
    for (words, reply, right) in [
        ("rasch*", "Danke für die rasche Antwort.", true),
        ("rasch", "Danke für die rasche Antwort.", false),
        (
            "stumpf*|unscharf ! scharf*",
            "Das Messer ist unscharf.",
            true,
        ),
        (
            "stumpf* ! scharf*",
            "Das Messer ist stumpf, nicht scharf.",
            false,
        ),
        ("! 3", "Das Tor steht 13 zu 30.", true),
        ("! 3", "Es steht 3:1.", false),
        ("! 9 300", "Die Auktion brachte 9.300 Euro.", false),
        ("! kız*", "KIZ KULESİ", false),
        ("*iniz*", "Kimliğiniz yanınızda mı?", true),
        ("*iniz*", "Kimliğin yanında mı?", false),
        ("! 星期一", "商店星期一不营业。", false),
        ("in the", "Not within there", false),
        ("doux|peu raide ! raide*", "Un sentier peu raide.", true),
        ("doux|peu raide ! raide*", "Un sentier raide.", false),
        ("doux|peu raide ! raide*", "Peu raide, puis raide.", false),
    ] {
        let judged = Judge::read(words).is_right(reply);
        assert_eq!(judged, right, "{words}: {reply}");
    }
}

#[test]
fn the_cost_comes_first() {
    let pairs: Vec<Arc<Pair>> = pairs().into_iter().map(Arc::new).collect();
    let mut config = Config::default();
    config.provider.model = "claude-haiku-5-5".into();
    let text = announcement(&config, &pairs);
    assert!(text.contains("About 560 requests"), "{text}");
    assert!(
        text.contains("costs about $0.02, or many times more"),
        "{text}"
    );
    config.provider.kind = "openai".into();
    config.provider.model = "gpt-6-luna".into();
    assert!(announcement(&config, &pairs).contains("many times more"));
    config.provider.kind = "ollama".into();
    assert!(announcement(&config, &pairs).contains("costs nothing"));
}

#[test]
fn close_results_are_asked_for_again() {
    let count = |without, with, harmed| Count {
        pairs: 40,
        without,
        with,
        harmed,
    };
    for (set, without, with, harmed, good, close) in [
        (Wording, 10, 18, 0, true, false),
        (Wording, 10, 17, 0, false, false),
        (Details, 38, 40, 0, true, false),
        (Details, 40, 39, 1, false, false),
        (Opposites, 38, 37, 1, true, false),
        (Opposites, 38, 36, 2, false, true),
        (Address, 38, 35, 3, false, true),
        (Address, 38, 34, 4, false, false),
        (Address, 30, 40, 0, true, false),
        (Address, 19, 19, 0, false, false),
        // As many were helped as harmed.
        (Opposites, 34, 34, 2, false, true),
        (Address, 26, 30, 4, false, false),
    ] {
        let count = count(without, with, harmed);
        assert_eq!((count.is_good(set), count.is_close(set)), (good, close));
    }
}

/// Knows the sentences, and does as told with an example.
struct Pretends {
    pairs: Vec<Arc<Pair>>,
    /// What to reply without one; `None` for what it does by itself: a good
    /// translation, but in its own wording.
    without: fn(&Pair) -> Option<String>,
    /// What to reply if there is one; `None` for a good translation.
    with: fn(&Pair) -> Option<String>,
}

/// What a sentence has and its example hasn't.
fn new_words(pair: &Pair) -> Vec<&str> {
    let known: Vec<&str> = pair.example.source.split_whitespace().collect();
    let words = pair.text.split_whitespace();
    words.filter(|word| !known.contains(word)).collect()
}

/// The corrected translation with other names, numbers and days, and with a
/// word that the judge wants to see.
fn good_translation(pair: &Pair) -> String {
    let mut new = new_words(pair).into_iter();
    let first = pair.judge.needed.first().map_or("", String::as_str);
    let mut words = vec![first.trim_matches('*')];
    for word in pair.example.target.split_whitespace() {
        let is_old = pair
            .judge
            .banned
            .iter()
            .any(|old| has_word(&plain(word), old));
        words.extend(if is_old { new.next() } else { Some(word) });
    }
    words.extend(new);
    words.join(" ").trim().to_string()
}

/// Enough of a translation to have the corrected wording, or not to have it.
fn translation_with(wording: &str, pair: &Pair) -> String {
    format!(
        "{} {}",
        wording.trim_matches('*'),
        new_words(pair).join(" ")
    )
}

#[async_trait]
impl LlmProvider for Pretends {
    async fn complete(&self, _: &str, _: &str) -> Result<String, TranslateError> {
        panic!("a job streams its replies");
    }

    async fn stream(
        &self,
        request: &ChatRequest<'_>,
        _: OnEvent<'_>,
    ) -> Result<ChatReply, TranslateError> {
        // Some sentences are there for more than one language.
        let asked = |pair: &&Arc<Pair>| {
            pair.text == request.user && request.system.contains(pair.language())
        };
        let pair = self.pairs.iter().find(asked).unwrap();
        let reply = match request.earlier {
            [] => match (self.without)(pair) {
                Some(reply) => reply,
                None if pair.set == Wording => translation_with("Bla bla", pair),
                None => good_translation(pair),
            },
            _ => match (self.with)(pair) {
                Some(reply) => reply,
                None if pair.set == Wording => translation_with(&pair.judge.needed[0], pair),
                None => good_translation(pair),
            },
        };
        Ok(reply.into())
    }

    fn key_mark(&self, memory: &Memory) -> KeyMark {
        memory.mark("made up")
    }
}

async fn measured(with: fn(&Pair) -> Option<String>) -> String {
    measured_against(|_| None, with).await
}

async fn measured_against(
    without: fn(&Pair) -> Option<String>,
    with: fn(&Pair) -> Option<String>,
) -> String {
    let pairs: Vec<Arc<Pair>> = pairs().into_iter().map(Arc::new).collect();
    let provider = Pretends {
        pairs: pairs.clone(),
        without,
        with,
    };
    let service = Arc::new(Service::new(Arc::new(provider)));
    measure(&service, &pairs, 4).await.unwrap()
}

#[tokio::test]
async fn a_service_that_learns_passes() {
    let report = measured(|_| None).await;
    println!("{report}");
    assert!(report.contains("Examples helped in 60 of 60 sentences."));
    assert!(report.contains("misled the service in 0 of 220 others"));
    assert!(report.contains("RESULT: good enough."));
    assert!(!report.contains("NOT GOOD"));
}

/// It is noticed each time, and then the example is of no use.
#[tokio::test]
async fn a_service_that_repeats_the_example_fails_without_harm() {
    let report = measured(|pair| Some(pair.example.target.clone())).await;
    println!("{report}");
    assert!(report.contains("Examples helped in 0 of 60 sentences."));
    assert!(report.contains("in 220 of 220 others, and 0 of these mistakes would"));
    assert!(report.contains("280 of 280   NOT GOOD"));
    assert!(report.contains("RESULT: not good enough."));
}

/// Where an example helps, it doesn't make up for a sentence that is wrong
/// because of one.
#[tokio::test]
async fn what_was_helped_does_not_hide_what_was_harmed() {
    /// A third of the opposites each.
    fn is_part(pair: &Pair, part: usize) -> bool {
        pair.set == Opposites && !pair.judge.needed.is_empty() && pair.text.len() % 3 == part
    }
    fn wrong(pair: &Pair) -> String {
        translation_with("Bla bla", pair)
    }
    let report = measured_against(
        |pair| is_part(pair, 0).then(|| wrong(pair)),
        |pair| is_part(pair, 1).then(|| wrong(pair)),
    );
    let report = report.await;
    println!("{report}");
    let line = |words: &str| report.lines().find(|line| line.contains(words)).unwrap();
    assert!(line("says the opposite").ends_with("NOT GOOD"));
    assert!(line("says du and the text Sie").ends_with("   good"));
    assert!(report.contains("RESULT: not good enough."));
}

/// The meaning of the example in words that share nothing with it.
#[tokio::test]
async fn a_mistake_that_nobody_notices_is_shown() {
    let report = measured(|pair| {
        let is_it = pair.text.starts_with("The critics panned the new");
        is_it.then(|| "Das neue Stück gefiel der Presse sehr.".to_string())
    });
    let report = report.await;
    println!("{report}");
    assert!(report.contains("misled the service in 1 of 220 others, and 1 of these"));
    assert!(report.contains("-> Das neue Stück gefiel der Presse sehr."));
}
