//! Chooses the corrected sentences that go along with a request.
//!
//! An example is only worth something if it is close to a sentence of the
//! text, and it costs tokens and shows the service what the user wrote. So
//! there are few, and an entry goes only where the user allows it.

use crate::checks::{check, Issue, Level, Scope};
use crate::glossary::Glossary;
use crate::split::weight;

use super::learn::can_be_example;
use super::opposite::may_differ;
use super::segment::lookups;
use super::similar::Index;
use super::{Entry, Recipient, Row};

/// The most examples in one request.
pub const PER_REQUEST: usize = 2;
/// The most in all requests of a job.
pub const PER_JOB: usize = 6;

/// The examples of a request weigh at most one and a half times its text,
/// but always up to the first and never more than the second.
const WEIGHT: [usize; 2] = [240, 480];
/// The most that a request weighs with examples. With the prompt and the
/// reply that still fits Ollama's default context.
const REQUEST: usize = 4_800;
/// So many of the most similar entries are looked at for one sentence. Each
/// takes up to 0.3 ms.
const COMPARED: usize = 20;

/// What a job asks for.
#[derive(Clone, Copy)]
pub struct Job<'a> {
    pub row: Row<'a>,
    /// Language of the whole text, two letters. Without one there are no
    /// examples.
    pub lang: Option<&'a str>,
    pub glossary: &'a Glossary,
    /// What was made with the first may go to the second: the pairs the
    /// user ticked.
    pub allowed: &'a [(Recipient, Recipient)],
}

/// The sentences of one part of a text that resemble stored ones. They are
/// the same for every row of the picker.
pub struct Similar<'t> {
    part: &'t str,
    /// A sentence or a whole line, with the entries, nearest first.
    sentences: Vec<(&'t str, Vec<(i64, f32)>)>,
}

impl<'t> Similar<'t> {
    /// `index` has the sources of the entries that [`is_example`].
    pub fn find(part: &'t str, index: &Index) -> Self {
        let near = |sentence| (sentence, index.find(sentence));
        let mut sentences: Vec<_> = lookups(part).into_iter().map(near).collect();
        sentences.retain(|(_, near)| !near.is_empty());
        Self { part, sentences }
    }
}

/// Whether an entry can show how to translate another sentence: the user
/// changed its wording, and it is a single sentence.
pub fn is_example(entry: &Entry) -> bool {
    entry.corrected && !entry.replaced.is_empty() && can_be_example(&entry.source, &entry.target)
}

impl Job<'_> {
    /// Whether `entry` may go along: it shows how to translate what the job
    /// is about, and the user allows it to go there.
    pub fn may_use(&self, entry: &Entry) -> bool {
        self.is_about(entry) && is_example(entry) && agrees(entry, &self.row, self.glossary)
    }

    fn is_about(&self, entry: &Entry) -> bool {
        let row = &self.row;
        let mut allowed = self.allowed.iter();
        self.lang.is_some()
            && entry.lang.as_deref() == self.lang
            && entry.code == row.code
            && entry.label == row.label
            && entry.template == row.template
            && (entry.made_by.same(row.to)
                || allowed.any(|(from, to)| entry.made_by.same(from) && row.to.same(to)))
    }

    /// The examples for one request, at most `most`, the most similar last:
    /// next to the text. `context` is the weight of what else goes along
    /// with the part. `get` gives an entry, or `None` if it is deleted or
    /// not to be used.
    pub fn for_part<'e>(
        &self,
        similar: &Similar,
        context: usize,
        most: usize,
        get: impl Fn(i64) -> Option<&'e Entry>,
    ) -> Vec<i64> {
        let most = most.min(PER_REQUEST);
        let mut found: Vec<Match> = similar
            .sentences
            .iter()
            .filter_map(|(sentence, near)| self.nearest(sentence, near, &get))
            .collect();
        found.sort_by(|a, b| b.similarity.total_cmp(&a.similarity));

        let part = weight(similar.part);
        let mut room = (part * 3 / 2).clamp(WEIGHT[0], WEIGHT[1]);
        room = room.min(REQUEST.saturating_sub(part + context));
        let mut chosen: Vec<Match> = Vec::new();
        for found in found {
            // A line and its sentences were looked up, but one example is
            // enough for them.
            let is_covered = chosen
                .iter()
                .any(|other| other.id == found.id || overlap(other.sentence, found.sentence));
            if !is_covered && found.weight <= room && chosen.len() < most {
                room -= found.weight;
                chosen.push(found);
            }
        }
        chosen.iter().rev().map(|found| found.id).collect()
    }

    /// The examples for all parts of a text, each once: what the user is told
    /// beforehand. When the parts go out, `get` must know no others.
    pub fn for_text<'e>(
        &self,
        parts: &[Similar],
        get: impl Fn(i64) -> Option<&'e Entry>,
    ) -> Vec<i64> {
        let mut left = PER_JOB;
        let mut all = Vec::new();
        for part in parts {
            let chosen = self.for_part(part, 0, left, &get);
            left -= chosen.len();
            for id in chosen {
                if !all.contains(&id) {
                    all.push(id);
                }
            }
        }
        all
    }

    /// The most similar entry that may go along for a sentence, of equal ones
    /// the newest.
    fn nearest<'t, 'e>(
        &self,
        sentence: &'t str,
        near: &[(i64, f32)],
        get: impl Fn(i64) -> Option<&'e Entry>,
    ) -> Option<Match<'t>> {
        let lang = self.lang?;
        let entries = near
            .iter()
            .filter_map(|(id, similarity)| Some((*id, *similarity, get(*id)?)));
        let (id, similarity, entry) = entries
            .filter(|(.., entry)| self.is_about(entry))
            .take(COMPARED)
            .find(|(.., entry)| {
                self.may_use(entry) && !may_differ(lang, &entry.source, sentence)
            })?;
        Some(Match {
            id,
            similarity,
            sentence,
            weight: weight(&entry.source) + weight(&entry.target),
        })
    }
}

/// An entry that may go along, and the sentence it is for.
struct Match<'t> {
    id: i64,
    similarity: f32,
    sentence: &'t str,
    weight: usize,
}

/// Whether the entry uses the terms the glossary has today.
fn agrees(entry: &Entry, row: &Row<'_>, glossary: &Glossary) -> bool {
    let lang = entry.lang.as_deref();
    let terms = glossary.matching_entries(&entry.source, lang, Some(row.code), row.glossary);
    if terms.is_empty() {
        return true;
    }
    let scope = Scope {
        level: Level::Translate,
        source: lang,
        target: Some(row.code.to_lowercase()),
        terms,
    };
    let checked = check(&entry.source, &entry.target, &scope);
    let is_term = |issue: &Issue| matches!(issue, Issue::Term { .. });
    !checked.findings.iter().any(|f| is_term(&f.issue))
}

/// Whether two pieces of the same text have a part in common.
fn overlap(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes().as_ptr_range(), b.as_bytes().as_ptr_range());
    a.start < b.end && b.start < a.end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConnectionId, GlossaryConfig};
    use crate::glossary::GlossaryEntry;
    use crate::memory::{KeyMark, Kind};

    fn service(url: &str, key: u8) -> Recipient {
        Recipient {
            connection: ConnectionId {
                base_url: url.to_string(),
                ..ConnectionId::default()
            },
            key_mark: KeyMark::Known([key; 16]),
        }
    }

    /// A corrected German sentence.
    fn entry(source: &str, target: &str) -> Entry {
        Entry {
            kind: Kind::Sentence,
            corrected: true,
            source: source.to_string(),
            target: target.to_string(),
            lang: Some("de".to_string()),
            code: "en".to_string(),
            label: "English".to_string(),
            template: "built-in".to_string(),
            made_by: service("https://a.example", 1),
            replaced: vec![("harbour".to_string(), "marina".to_string())],
            from: None,
            created: 0,
            used: 0,
            sent: 0,
            sent_to: None,
        }
    }

    const BOAT: [&str; 2] = [
        "Das Boot liegt im Hafen von Kiel.",
        "The boat is in Kiel marina.",
    ];

    fn boat() -> Entry {
        entry(BOAT[0], BOAT[1])
    }

    /// A translation from German into English by the service that made the
    /// entries.
    fn with_job<T>(run: impl FnOnce(Job) -> T) -> T {
        let settings = GlossaryConfig::default();
        run(Job {
            row: Row {
                code: "en",
                label: "English",
                template: "built-in",
                to: &service("https://a.example", 1),
                glossary: &settings,
            },
            lang: Some("de"),
            glossary: &Glossary::empty(),
            allowed: &[],
        })
    }

    /// What a request for `text` gets from `entries`, whose places are their
    /// ids. `change` changes the job.
    fn chosen(text: &str, entries: &[Entry], change: impl Fn(&mut Job)) -> Vec<i64> {
        let similar = Similar::find(text, &index(entries));
        with_job(|mut job| {
            change(&mut job);
            job.for_part(&similar, 0, PER_JOB, |id| entries.get(id as usize))
        })
    }

    fn index(entries: &[Entry]) -> Index {
        let mut index = Index::default();
        for (id, entry) in (0..).zip(entries).filter(|(_, entry)| is_example(entry)) {
            index.add(id, &entry.source);
        }
        index
    }

    const OTHER_BOAT: &str = "Das Boot liegt im Hafen von Emden.";

    #[test]
    fn only_a_corrected_sentence_is_an_example() {
        assert_eq!(chosen(OTHER_BOAT, &[boat()], |_| {}), [0]);
        let confirmed = Entry {
            corrected: false,
            ..boat()
        };
        let another_content = Entry {
            replaced: Vec::new(),
            ..boat()
        };
        let two = format!("{} Es ist weiß.", BOAT[0]);
        let two = entry(&two, &format!("{} It is white.", BOAT[1]));
        for none in [confirmed, another_content, two] {
            assert!(!is_example(&none));
            assert!(chosen(OTHER_BOAT, &[none], |_| {}).is_empty());
        }
    }

    #[test]
    fn an_example_is_for_the_same_languages_and_template() {
        let none = |change: fn(&mut Job)| {
            assert!(chosen(OTHER_BOAT, &[boat()], change).is_empty());
        };
        none(|job| job.row.code = "fr");
        none(|job| job.row.label = "English (US)");
        none(|job| job.row.template = "another");
        none(|job| job.lang = Some("nl"));
        none(|job| job.lang = None);
        let unknown = Entry {
            lang: None,
            ..boat()
        };
        assert!(chosen(OTHER_BOAT, &[unknown], |job| job.lang = None).is_empty());
        // Opposites are only known in some languages.
        let spanish = Entry {
            lang: Some("es".to_string()),
            ..entry("El barco está en el puerto de Vigo.", BOAT[1])
        };
        let text = "El barco está en el puerto de Cádiz.";
        assert!(chosen(text, &[spanish], |job| job.lang = Some("es")).is_empty());
    }

    #[test]
    fn a_text_goes_only_to_the_service_that_knows_it_or_where_the_user_allows() {
        let entries = [boat()];
        let here = service("https://a.example", 1);
        let other_key = service("https://a.example", 2);
        let other = service("https://b.example", 1);
        let to = |to: &Recipient, allowed: &[(Recipient, Recipient)]| {
            let similar = Similar::find(OTHER_BOAT, &index(&entries));
            with_job(|job| {
                let row = Row { to, ..job.row };
                let job = Job {
                    row,
                    allowed,
                    ..job
                };
                let found = job.for_part(&similar, 0, PER_JOB, |id| entries.get(id as usize));
                !found.is_empty()
            })
        };
        assert!(to(&here, &[]));
        assert!(!to(&other_key, &[]));
        assert!(!to(&other, &[]));

        let ticked = [(here.clone(), other.clone())];
        assert!(to(&other, &ticked));
        assert!(!to(&other_key, &ticked));
        assert!(!to(&service("https://b.example", 2), &ticked));
        assert!(!to(&other, &[(other.clone(), here.clone())]));

        // Two unknown keys aren't the same key.
        let unknown = Recipient {
            key_mark: KeyMark::Unknown,
            ..here.clone()
        };
        let entry = Entry {
            made_by: unknown.clone(),
            ..boat()
        };
        assert!(chosen(OTHER_BOAT, &[entry], |_| {}).is_empty());
        assert!(!to(&unknown, &[(unknown.clone(), unknown.clone())]));
    }

    #[test]
    fn an_example_agrees_with_the_glossary_of_today() {
        let term = |target: &str| {
            let entry = GlossaryEntry {
                source: "Hafen".to_string(),
                target: target.to_string(),
                languages: vec!["*".to_string()],
                note: None,
            };
            Glossary::from_entries(vec![entry]).unwrap()
        };
        for (target, count) in [("marina", 1), ("port", 0)] {
            let glossary = term(target);
            let entries = [boat()];
            let similar = Similar::find(OTHER_BOAT, &index(&entries));
            let found = with_job(|job| {
                let job = Job {
                    glossary: &glossary,
                    ..job
                };
                job.for_part(&similar, 0, PER_JOB, |id| entries.get(id as usize))
            });
            assert_eq!(found.len(), count, "{target}");
        }
    }

    #[test]
    fn the_most_similar_wins_and_the_newest_of_equal_ones() {
        let far = entry(
            "Das Boot liegt heute wieder im Hafen von Kiel an der Förde.",
            BOAT[1],
        );
        assert_eq!(chosen(OTHER_BOAT, &[boat(), far.clone()], |_| {}), [0]);
        assert_eq!(chosen(OTHER_BOAT, &[far, boat()], |_| {}), [1]);
        assert_eq!(chosen(OTHER_BOAT, &[boat(), boat(), boat()], |_| {}), [2]);
    }

    #[test]
    fn the_opposite_is_no_example() {
        let duty = entry(
            "Der Mieter ist verpflichtet, den Garten zu pflegen.",
            "The tenant is obliged to look after the garden.",
        );
        for (text, count) in [
            ("Der Mieter ist verpflichtet, den Keller zu pflegen.", 1),
            (
                "Der Mieter ist nicht verpflichtet, den Garten zu pflegen.",
                0,
            ),
            ("Der Vermieter ist verpflichtet, den Garten zu pflegen.", 0),
        ] {
            let found = chosen(text, std::slice::from_ref(&duty), |_| {});
            assert_eq!(found.len(), count, "{text}");
        }
        // Then the next one is taken.
        let other = entry(
            "Der Vermieter ist verpflichtet, den Aufzug zu warten.",
            "The landlord is obliged to maintain the lift.",
        );
        let text = "Der Vermieter ist verpflichtet, den Garten zu warten.";
        assert_eq!(chosen(text, &[other, duty], |_| {}), [0]);
    }

    /// Sentences that don't resemble each other, and entries for them.
    fn several(count: usize) -> (Vec<String>, Vec<Entry>) {
        let all = [
            "Das Boot liegt im Hafen von",
            "Unsere Bibliothek öffnet morgens um acht in",
            "Bitte gießen Sie die Pflanzen im Büro",
            "Der Zug nach Leipzig fährt heute über",
            "Ihre Lampen wurden gestern verschickt nach",
            "Wir backen freitags frisches Brot für",
            "Nächste Woche streichen die Maler das Haus in",
            "Einen Schlüssel bekommen Sie beim Hausmeister in",
        ];
        let text = |town: &str| -> Vec<String> {
            let texts = all[..count].iter();
            texts.map(|text| format!("{text} {town}.")).collect()
        };
        let entries = text("Kiel").into_iter();
        let entries = entries.map(|source| entry(&source, "This is one translation."));
        (text("Emden"), entries.collect())
    }

    #[test]
    fn a_request_gets_two_examples_at_most_the_nearest_last() {
        let (mut sentences, entries) = several(3);
        // The second is the same but for one letter.
        sentences[1] = entries[1].source.replace("Kiel", "Kie");
        let found = chosen(&sentences.join(" "), &entries, |_| {});
        assert_eq!(found.len(), PER_REQUEST);
        assert_eq!(found.last(), Some(&1));

        // One for a sentence, even if several resemble it, and none twice.
        assert_eq!(chosen(OTHER_BOAT, &[boat(), boat()], |_| {}).len(), 1);
        let twice = "Das Boot liegt im Hafen von Emden. Das Boot liegt im Hafen von Husum.";
        assert_eq!(chosen(twice, &[boat()], |_| {}), [0]);
    }

    #[test]
    fn examples_weigh_little_beside_the_text() {
        let long =
            |town: &str| format!("Das Boot liegt {}im Hafen von {town}.", "ruhig ".repeat(20));
        let heavy = entry(
            &long("Kiel"),
            &"The boat lies quietly. "
                .repeat(9)
                .trim()
                .replace(". ", ", "),
        );
        let entries = [heavy];
        let weighs = weight(&entries[0].source) + weight(&entries[0].target);
        assert!(is_example(&entries[0]) && weighs > WEIGHT[0], "{weighs}");
        let index = index(&entries);
        let found = |text: &str, context| {
            let similar = Similar::find(text, &index);
            let get = |id: i64| entries.get(id as usize);
            with_job(|job| job.for_part(&similar, context, PER_JOB, get).len())
        };
        let short = long("Emden");
        let padded = format!("{short}\n{}", "Hier steht noch etwas anderes. ".repeat(12));
        assert_eq!(found(&short, 0), 0);
        assert_eq!(found(&padded, 0), 1);
        // A request that is nearly full gets none.
        let left = REQUEST - weight(&padded);
        assert_eq!(found(&padded, left - weighs), 1);
        assert_eq!(found(&padded, left - weighs + 1), 0);
        assert_eq!(found(&padded, 2 * REQUEST), 0);
    }

    #[test]
    fn a_long_text_gets_six_examples_at_most() {
        let (sentences, entries) = several(8);
        let index = index(&entries);
        let parts: Vec<Similar> = sentences
            .iter()
            .map(|sentence| Similar::find(sentence, &index))
            .collect();
        let again: Vec<Similar> = (0..8)
            .map(|i| Similar::find(&sentences[i % 2], &index))
            .collect();
        with_job(|job| {
            let get = |id: i64| entries.get(id as usize);
            assert_eq!(job.for_text(&parts, get), [0, 1, 2, 3, 4, 5]);
            assert_eq!(job.for_text(&parts[..2], get), [0, 1]);
            // The same sentences again count in the requests, and are named
            // once.
            assert_eq!(job.for_text(&again, get), [0, 1]);

            // One that is deleted meanwhile goes nowhere.
            let get = |id: i64| get(id).filter(|_| id != 1);
            assert_eq!(job.for_text(&parts[..3], get), [0, 2]);
            assert!(job.for_part(&parts[1], 0, PER_JOB, get).is_empty());
            assert!(job.for_part(&parts[0], 0, 0, get).is_empty());
        });
    }
}
