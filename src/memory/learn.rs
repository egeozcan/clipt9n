//! What a copy teaches: the text as it is now, and the sentences in which
//! the user corrected the wording.
//!
//! A wrong lesson does more harm than a missing one. Whoever writes another
//! name, number or sentence into a translation corrects nothing, and such a
//! change must not be suggested for other texts.

use std::collections::HashSet;

use crate::checks::size;
use crate::diff::{diff, Change};
use crate::numbers;
use crate::split::weight;

use super::segment::{digits, lines, pairs, sentence_pairs, sentences, SENTENCE};
use super::similar::Index;
use super::words::{is_block, plain, push_folded};
use super::{opposite, secret, Kind};

/// The weight of a source that is kept as a whole.
const WHOLE: usize = 1_000;
/// Its translation may be longer, but not endless.
const WHOLE_TARGET: usize = 2_500;
/// The share of changed words from which a sentence is another one. A few
/// free translations are among them.
const NEW_TEXT: f32 = 0.8;
/// The entries of one copy.
const LESSONS: usize = 40;

/// A copy from Review.
#[derive(Clone, Copy)]
pub struct Copied<'a> {
    /// The language of the translation, two letters: "de".
    pub language: &'a str,
    pub source: &'a str,
    /// What the service wrote.
    pub offered: &'a str,
    /// What the user copied.
    pub copied: &'a str,
    /// The user asked the service to change it: then not all of the result
    /// is a translation, nor every change a correction.
    pub refined: bool,
    /// The checks found something wrong with it.
    pub warned: bool,
}

/// Whether a copy is worth keeping, and if not, whether the user should be
/// told why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// There is at least one lesson.
    Remember,
    /// Something in it may be a password or a code: nothing is kept.
    Credential,
    /// Only numbers, addresses or keys of a person keep it out.
    Private,
    /// There is nothing to keep.
    No,
}

/// One entry of the memory.
#[derive(Clone, PartialEq, Eq)]
pub struct Lesson {
    pub kind: Kind,
    /// The user changed it. A confirmed one says only that it was right.
    pub corrected: bool,
    pub source: String,
    pub target: String,
    /// Which wording the user replaced by which. Empty in a corrected entry
    /// if the user changed more than the wording anywhere in it, maybe a
    /// name: then it is right for this very text, and an example for no
    /// other.
    pub replaced: Vec<(String, String)>,
}

/// A part of the three texts.
#[derive(Clone, Copy)]
struct Unit<'a> {
    source: &'a str,
    offered: &'a str,
    copied: &'a str,
}

impl<'a> Copied<'a> {
    /// Fast enough to be asked after each edit.
    pub fn verdict(&self) -> Verdict {
        if self.refined || self.warned || !self.is_translation() {
            return Verdict::No;
        }
        let whole = self.is_short_enough();
        let units = Units::of(self);
        let corrected = units.corrected().filter(|unit| self.is_sentence(unit));
        let mut sentences = corrected.peekable();
        if !whole && sentences.peek().is_none() {
            return Verdict::No;
        }
        let all = self.unit();
        if all.any(secret::has_credential) {
            Verdict::Credential
        } else if whole && !all.any(secret::has_private_data)
            || sentences.any(|unit| !unit.any(secret::has_private_data))
        {
            Verdict::Remember
        } else {
            Verdict::Private
        }
    }

    /// What to keep: the whole text, then its corrected sentences. Empty
    /// unless the verdict is [`Verdict::Remember`]. A long text with many
    /// changes takes 0.2 s: not for the thread that draws the windows.
    pub fn lessons(&self) -> Vec<Lesson> {
        if self.verdict() != Verdict::Remember {
            return Vec::new();
        }
        let units = Units::of(self);
        let corrected: Vec<Unit> = units.corrected().collect();
        let is_only_wording = corrected.len() == units.changed().count();
        let replaced = corrected.iter().filter(|_| is_only_wording);
        let replaced = replaced.flat_map(Unit::replaced).collect();
        let mut lessons = Vec::new();
        let all = self.unit();
        if self.is_short_enough() && !all.any(secret::has_private_data) {
            lessons.push(Lesson {
                kind: Kind::Whole,
                corrected: !looks_same(self.offered, self.copied),
                source: self.source.to_string(),
                target: self.copied.to_string(),
                replaced,
            });
        }
        let mut seen = HashSet::new();
        let sentences = corrected.iter().filter(|unit| {
            self.is_sentence(unit)
                && !unit.any(secret::has_private_data)
                && seen.insert(unit.source)
        });
        lessons.extend(sentences.map(|unit| Lesson {
            kind: Kind::Sentence,
            corrected: true,
            source: unit.source.to_string(),
            target: unit.copied.to_string(),
            replaced: unit.replaced(),
        }));
        lessons.truncate(LESSONS);
        lessons
    }

    fn unit(&self) -> Unit<'a> {
        Unit {
            source: self.source,
            offered: self.offered,
            copied: self.copied,
        }
    }

    fn is_translation(&self) -> bool {
        let has_words = |text: &str| text.contains(char::is_alphabetic);
        has_words(self.source) && has_words(self.copied) && !looks_same(self.source, self.copied)
    }

    fn is_short_enough(&self) -> bool {
        weight(self.source) <= WHOLE && weight(self.copied) <= WHOLE_TARGET
    }

    /// Whether a corrected part becomes an entry of its own.
    fn is_sentence(&self, unit: &Unit) -> bool {
        can_be_example(unit.source, unit.copied) && !same_text(unit.source, self.source)
    }
}

/// The sentences of the three texts, or their lines.
struct Units<'a> {
    language: &'a str,
    units: Vec<Unit<'a>>,
    /// What the service wrote, to find sentences the user moved.
    offered: Index,
}

impl<'a> Units<'a> {
    fn of(texts: &Copied<'a>) -> Self {
        let mut units = Self {
            language: texts.language,
            units: Vec::new(),
            offered: Index::default(),
        };
        if looks_same(texts.offered, texts.copied) {
            return units;
        }
        let source = lines(texts.source);
        let (offered, copied) = (lines(texts.offered), lines(texts.copied));
        if source.len() == copied.len() && offered.len() == copied.len() {
            let lines = source.into_iter().zip(offered).zip(copied);
            let lines = lines.map(|((source, offered), copied)| Unit {
                source,
                offered,
                copied,
            });
            units.units = lines.flat_map(Unit::sentences).collect();
        } else {
            units.units.push(texts.unit());
        }
        for (id, unit) in (0_i64..).zip(&units.units) {
            units.offered.add(id, unit.offered);
        }
        units
    }

    /// Those in which the user changed anything.
    fn changed(&self) -> impl Iterator<Item = &Unit<'a>> + '_ {
        let units = self.units.iter();
        units.filter(|unit| !looks_same(unit.offered, unit.copied))
    }

    /// Those in which the user corrected the wording.
    fn corrected(&self) -> impl Iterator<Item = Unit<'a>> + '_ {
        let units = (0_i64..).zip(&self.units);
        let corrected =
            units.filter(|(id, unit)| unit.is_better_wording(self.language) && !self.is_moved(*id));
        corrected.map(|(_, unit)| *unit)
    }

    /// Whether a copied sentence is rather another one of the service. Then
    /// it stands beside the wrong source.
    fn is_moved(&self, id: i64) -> bool {
        let found = self.offered.find(self.units[id as usize].copied);
        let own = found.iter().find(|(other, _)| *other == id);
        let own = own.map_or(0.0, |(_, similarity)| *similarity);
        found.first().is_some_and(|(_, best)| *best > own)
    }
}

impl<'a> Unit<'a> {
    fn any(&self, is: impl Fn(&str) -> bool) -> bool {
        is(self.source) || is(self.copied) || is(self.offered)
    }

    /// The sentences of a line, or the line if they can't be told apart.
    fn sentences(self) -> Vec<Self> {
        let pairs = sentence_pairs(self.source, self.copied);
        let offered = sentences(self.offered);
        if pairs.len() != offered.len() {
            return vec![self];
        }
        let units = pairs.into_iter().zip(offered);
        let units = units.map(|((source, copied), offered)| Unit {
            source,
            offered,
            copied,
        });
        units.collect()
    }

    /// Whether the user said the same in other words, and not something
    /// else.
    fn is_better_wording(&self, language: &str) -> bool {
        let Unit {
            source,
            offered,
            copied,
        } = *self;
        // Longer ones are never kept, and take long to compare.
        let is_short = weight(source) <= WHOLE && weight(copied) <= WHOLE_TARGET;
        if !is_short || looks_same(offered, copied) || looks_same(source, copied) {
            return false;
        }
        // An added or removed sentence.
        let count = |text| {
            lines(text)
                .into_iter()
                .map(|line| sentences(line).len())
                .sum::<usize>()
        };
        let (before, after) = (size(offered), size(copied));
        let has_same_length =
            (0.5..=2.0).contains(&(after / before)) || (after - before).abs() < 12.0;
        // Another number or day, unless it is the one in the source.
        let keeps = |of: fn(&str) -> Vec<String>| {
            let copied = of(copied);
            copied == of(offered) || copied == of(source)
        };
        has_same_length
            && count(offered) == count(copied)
            && keeps(numbers)
            && keeps(days)
            && !self.has_another_name()
            && diff(offered, copied).share < NEW_TEXT
            && !opposite::contradicts(language, offered, copied)
    }

    /// Whether a name gave way to another one: "Dear Tom", "Lieber Tom",
    /// "Liebe Maria". A word with a capital that is the same in both
    /// languages is a name, even if some are none: "Information".
    fn has_another_name(&self) -> bool {
        let of_offered = names(self.offered);
        let mut kept = names(self.source)
            .into_iter()
            .filter(|name| of_offered.contains(name));
        let is_new = |name: &&str| !self.offered.contains(name) && !self.source.contains(name);
        kept.any(|name| !self.copied.contains(name)) && names(self.copied).iter().any(is_new)
    }

    fn replaced(&self) -> Vec<(String, String)> {
        let changes = diff(self.offered, self.copied).changes;
        let replaced = changes.into_iter().filter_map(|change| match change {
            Change::Replaced { old, new } => Some((old.trim().to_string(), new.trim().to_string())),
            Change::Same(_) => None,
        });
        replaced.filter(|(old, new)| old != new).collect()
    }
}

/// Words with a capital.
pub(super) fn names(text: &str) -> Vec<&str> {
    let words = text.split(|c: char| !c.is_alphanumeric() || is_block(c));
    let names =
        words.filter(|word| word.starts_with(char::is_uppercase) && word.chars().count() > 1);
    names.collect()
}

/// Days of the week, months, times of the day, spans of time and seasons,
/// each with its names in several languages. Some are left out because they
/// are also other words: the French "hier" and "été", the German "Tag", the
/// American "fall", and [`SPRING_MONTHS`]. "Spring" stands with the space
/// after it, because the German "springt" is no season.
const DAYS: [&str; 31] = [
    "monday|montag|lundi|lunes|lunedi|pazartesi|maandag|星期一|周一|週一|月曜",
    "tuesday|dienstag|mardi|martes|martedi|sali|dinsdag|星期二|周二|週二|火曜",
    "wednesday|mittwoch|mercredi|miercoles|mercoledi|carsamba|woensdag|星期三|周三|週三|水曜",
    "thursday|donnerstag|jeudi|jueves|giovedi|persembe|donderdag|星期四|周四|週四|木曜",
    "friday|freitag|vendredi|viernes|venerdi|cuma|vrijdag|星期五|周五|週五|金曜",
    "saturday|samstag|sonnabend|samedi|sabado|sabato|cumartesi|zaterdag|星期六|周六|週六|土曜",
    "sunday|sonntag|dimanche|domingo|domenica|pazar|zondag|星期日|星期天|周日|週日|日曜",
    "january|januar|janvier|enero|gennaio|janeiro|ocak|januari",
    "february|februar|fevrier|febrero|febbraio|fevereiro|subat|februari",
    "april|avril|abril|aprile|nisan",
    "june|juni|juin|junio|giugno|junho|haziran",
    "july|juli|juillet|julio|luglio|julho|temmuz",
    "august|aout|agosto|agustos|augustus",
    "september|septembre|septiembre|settembre|setembro|eylul",
    "october|oktober|octobre|octubre|ottobre|outubro|ekim",
    "november|novembre|noviembre|novembro|kasim",
    "december|dezember|decembre|diciembre|dicembre|dezembro|aralik",
    "today|heute|aujourd|bugun|hoy|oggi|hoje|vandaag|今天|今日|本日",
    "tomorrow|morgen|demain|yarin|manana|domani|amanha|明天|明日",
    "yesterday|gestern|dun|ayer|ieri|ontem|gisteren|昨天|昨日",
    "morning|mornings|vormittag|matin|matinee|sabah|sabahi|ochtend|上午|早上|午前",
    "afternoon|nachmittag|midi|ogleden|middag|下午|午後",
    "evening|evenings|abend|abends|soir|soiree|aksam|aksami|avond|晚上|夕方",
    "days|tage|tagen|jours|dias|giorni|dagen|几天|幾天|两天|三天|天内|天後|天后|日間",
    "week|weeks|weekly|woche|wochen|wochentlich|semaine|semaines|hafta|haftada|haftalik|semana|semanas|settimana|settimane|weken|周末|週末|每周|每週|毎週|一周|两周|兩週|三周|週間|上周|上週|先週|下周|下週|来週",
    "month|months|monthly|monat|monate|monats|monaten|monatlich|mois|ay|ayda|aylik|meses|mese|mesi|maand|个月|個月|か月|ヶ月|カ月|每月|毎月|先月|来月|月底|月末",
    "year|years|yearly|jahr|jahre|jahres|jahren|jahrlich|annee|annees|ans|yil|yilda|yillik|anos|anni|jaar|年",
    "spring |fruhling|fruhjahr|printemps|primavera|ilkbahar|voorjaar|春天|春季",
    "summer|sommer|verano|verao|zomer|夏天|夏季",
    "autumn|herbst|automne|otono|autunno|outono|sonbahar|herfst|najaar|秋天|秋季",
    "winter|hiver|invierno|inverno|kisin|冬天|冬季",
];

const SPRING_MONTHS: [&str; 2] = [
    "march|marz|mars|marzo|marco|mart|maart",
    "may|mai|mayo|maggio|maio|mayis|mei",
];

/// Numbers in words and the digits for them. "One" is left out: it is also
/// the article.
const NUMBERS: [(&str, &str); 11] = [
    (
        "2",
        "two|twice|zwei|zweimal|zweite|deux|deuxieme|dos|dois|duas|iki|ikinci|twee|tweede|两|兩|二",
    ),
    (
        "3",
        "three|third|drei|dreimal|dritte|trois|troisieme|tres|uc|ucuncu|drie|三",
    ),
    (
        "4",
        "four|fourth|vier|viermal|vierte|quatre|quatrieme|cuatro|quattro|quatro|四",
    ),
    (
        "5",
        "five|fifth|funf|funfte|cinq|cinquieme|cinco|cinque|bes|besinci|vijf|五",
    ),
    (
        "6",
        "six|sixth|sechs|sechste|sixieme|seis|alti|altinci|zes|六",
    ),
    (
        "7",
        "seven|seventh|sieben|siebte|sept|septieme|siete|sette|sete|yedi|yedinci|zeven|七",
    ),
    (
        "8",
        "eight|eighth|acht|achte|huit|huitieme|ocho|oito|sekiz|sekizinci|八",
    ),
    (
        "9",
        "nine|ninth|neun|neunte|neuf|neuvieme|nueve|nove|dokuz|dokuzuncu|negen|九",
    ),
    (
        "10",
        "ten|tenth|zehn|zehnte|dix|dixieme|diez|dieci|dez|tien|十",
    ),
    ("11", "eleven|elf|onze|undici"),
    ("12", "twelve|zwolf|douze|doce|dodici|doze|twaalf"),
];

/// The days and spans of time in a text, the same in every language.
pub(super) fn days(text: &str) -> Vec<String> {
    let days = named(text, &DAYS).into_iter().map(|day| day.to_string());
    days.collect()
}

/// March and May, and words that look the same. Of use only for two texts
/// that say the same: a month is one in both.
pub(super) fn spring_months(text: &str) -> Vec<String> {
    let months = named(text, &SPRING_MONTHS).into_iter();
    months.map(|month| month.to_string()).collect()
}

/// The numbers of a text, in digits or in words.
pub(super) fn numbers(text: &str) -> Vec<String> {
    let words = NUMBERS.map(|(_, words)| words);
    let mut numbers = digits(text);
    numbers.extend(
        named(text, &words)
            .into_iter()
            .map(|at| NUMBERS[at].0.to_string()),
    );
    numbers.sort_unstable();
    numbers
}

/// Which of the lists a text has words of, once for each word.
fn named(text: &str, lists: &[&str]) -> Vec<usize> {
    let mut words = String::from(" ");
    for c in plain(text).chars() {
        if c.is_alphabetic() {
            push_folded(&mut words, c);
        } else {
            words.push(' ');
        }
    }
    words.push(' ');
    let mut found = Vec::new();
    for (at_list, names) in lists.iter().enumerate() {
        for name in names.split('|') {
            let places = words.match_indices(name).filter(|(at, _)| {
                let begins = words[..*at].ends_with(' ');
                let ends = words[at + name.len()..].starts_with(' ');
                // Chinese and Japanese have no spaces around them. "montags"
                // and "perşembeye", but "pazartesi" isn't "pazar".
                !name.is_ascii() || begins && (ends || name.len() >= 6)
            });
            found.extend(places.map(|_| at_list));
        }
    }
    found.sort_unstable();
    found
}

/// Whether a corrected translation can show the service how to translate a
/// similar sentence: it is one sentence, or one line, of a useful length,
/// and both sides have the same numbers.
pub fn can_be_example(source: &str, target: &str) -> bool {
    let is_one =
        || lines(source).len() == 1 && lines(target).len() == 1 && pairs(source, target).len() == 1;
    let has_all = |a, b| numbers::missing(a, b, [None, None], false).is_empty();
    SENTENCE.contains(&weight(source.trim()))
        && (0.4..=2.5).contains(&(size(target.trim()) / size(source.trim())))
        && is_one()
        && has_all(source, target)
        && has_all(target, source)
}

/// Whether two texts are the same letter for letter. Space around them and
/// the kind of their line ends don't count: nobody sees them.
pub fn same_text(a: &str, b: &str) -> bool {
    key_of(a) == key_of(b)
}

/// The same for all texts that [`same_text`] says are the same, and for no
/// others.
pub fn key_of(text: &str) -> String {
    text.trim().replace("\r\n", "\n").replace('\r', "\n")
}

/// Whether two texts differ only in their white space.
fn looks_same(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

impl std::fmt::Debug for Copied<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Copied")
            .field("refined", &self.refined)
            .field("warned", &self.warned)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Lesson {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lesson")
            .field("kind", &self.kind)
            .field("corrected", &self.corrected)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::corpus;
    use std::collections::BTreeMap;

    #[derive(serde::Deserialize)]
    struct Case {
        #[serde(default)]
        why: String,
        language: String,
        source: String,
        offered: String,
        copied: String,
        #[serde(default)]
        learned: Vec<String>,
    }

    impl Case {
        fn copied(&self) -> Copied<'_> {
            Copied {
                language: &self.language,
                source: &self.source,
                offered: &self.offered,
                copied: &self.copied,
                refined: false,
                warned: false,
            }
        }
    }

    fn cases() -> BTreeMap<String, Vec<Case>> {
        toml::from_str(include_str!("../../tests/corpora/memory/learn.toml")).unwrap()
    }

    fn copied<'a>(source: &'a str, offered: &'a str, copied: &'a str) -> Copied<'a> {
        Copied {
            language: "de",
            source,
            offered,
            copied,
            refined: false,
            warned: false,
        }
    }

    /// Whether an example for other texts comes of it.
    fn teaches(lesson: &Lesson) -> bool {
        lesson.corrected
            && !lesson.replaced.is_empty()
            && can_be_example(&lesson.source, &lesson.target)
    }

    #[test]
    fn a_corrected_sentence_is_learned_with_its_source() {
        for case in &cases()["corrected"] {
            let lessons = case.copied().lessons();
            let Case { source, copied, .. } = case;
            assert_eq!(lessons[0].kind, Kind::Whole, "{copied}");
            assert_eq!((&lessons[0].source, &lessons[0].target), (source, copied));
            assert!(
                lessons[0].corrected && !lessons[0].replaced.is_empty(),
                "{copied}"
            );
            let learned: Vec<&String> = lessons[1..].iter().map(|lesson| &lesson.target).collect();
            assert_eq!(learned, case.learned.iter().collect::<Vec<_>>());
            assert!(lessons[1..].iter().all(teaches), "{copied}");
            assert!(!case.learned.is_empty() || teaches(&lessons[0]), "{copied}");
        }
    }

    #[test]
    fn another_content_is_kept_only_for_the_same_text() {
        for case in &cases()["content"] {
            let lessons = case.copied().lessons();
            assert_eq!(lessons.len(), 1, "{}: {}", case.why, case.copied);
            assert!(
                lessons[0].corrected && !teaches(&lessons[0]),
                "{}: {}",
                case.why,
                case.copied
            );
        }
    }

    #[test]
    fn what_the_rules_cannot_tell_is_known() {
        let cases = cases();
        for case in &cases["unseen"] {
            assert!(case.copied().lessons().iter().any(teaches), "{}", case.why);
        }
        for case in &cases["lost"] {
            assert!(!case.copied().lessons().iter().any(teaches), "{}", case.why);
        }
    }

    #[test]
    fn an_unchanged_copy_confirms_the_whole_text() {
        let source = "The meeting is on Monday. Please bring the plans.";
        let offered = "Die Besprechung ist am Montag. Bitte bringen Sie die Pläne mit.";
        let spaced = format!("{}\r\n", offered.replace(". ", ".  "));
        for text in [offered, &spaced] {
            let lessons = copied(source, offered, text).lessons();
            assert_eq!(lessons.len(), 1);
            assert_eq!(
                (lessons[0].kind, lessons[0].corrected),
                (Kind::Whole, false)
            );
            assert_eq!(lessons[0].target, text);
            assert!(lessons[0].replaced.is_empty());
        }
        // However short it is.
        assert_eq!(
            copied("Save", "Speichern", "Speichern").verdict(),
            Verdict::Remember
        );
        assert_eq!(copied("Save", "Sparen", "Speichern").lessons().len(), 1);
    }

    #[test]
    fn a_refined_or_doubtful_result_and_no_translation_teach_nothing() {
        let good = copied(
            "The contract is signed.",
            "Der Kontrakt ist signiert.",
            "Der Vertrag ist unterschrieben.",
        );
        assert_eq!(good.verdict(), Verdict::Remember);
        for none in [
            Copied {
                refined: true,
                ..good
            },
            Copied {
                warned: true,
                ..good
            },
            Copied { copied: "", ..good },
            Copied {
                copied: " \n",
                ..good
            },
            Copied {
                copied: "–",
                ..good
            },
            Copied { source: "", ..good },
            Copied {
                copied: good.source,
                ..good
            },
        ] {
            assert_eq!(none.verdict(), Verdict::No);
            assert!(none.lessons().is_empty());
        }
    }

    #[test]
    fn a_password_in_any_of_the_three_texts_keeps_all_out() {
        let good = copied(
            "Hello,\nthe contract is signed by both sides.",
            "Hallo,\nder Kontrakt ist von beiden Seiten signiert.",
            "Hallo,\nder Vertrag ist von beiden Seiten unterschrieben.",
        );
        assert_eq!(good.lessons().len(), 2);
        let secret = |text: &str| format!("{text}\nKennwort: Tulpe-77");
        let (source, offered, target) = (
            secret(good.source),
            secret(good.offered),
            secret(good.copied),
        );
        for bad in [
            Copied {
                source: &source,
                ..good
            },
            Copied {
                offered: &offered,
                ..good
            },
            Copied {
                copied: &target,
                ..good
            },
        ] {
            assert_eq!(bad.verdict(), Verdict::Credential);
            assert!(bad.lessons().is_empty());
        }
    }

    #[test]
    fn private_data_keeps_its_sentence_and_the_whole_text_out() {
        let source = "The contract is signed by both sides.\nCall me on +49 30 1234567 today.";
        let offered = "Der Kontrakt ist von beiden Seiten signiert.\nRufen Sie mich heute unter +49 30 1234567 an.";
        assert_eq!(copied(source, offered, offered).verdict(), Verdict::Private);
        assert!(copied(source, offered, offered).lessons().is_empty());

        let target = "Der Vertrag ist von beiden Seiten unterschrieben.\nRuf mich heute unter +49 30 1234567 an.";
        let lessons = copied(source, offered, target).lessons();
        assert_eq!(lessons.len(), 1);
        assert_eq!(lessons[0].kind, Kind::Sentence);
        assert_eq!(
            lessons[0].target,
            "Der Vertrag ist von beiden Seiten unterschrieben."
        );

        let target = offered.replace("Rufen Sie mich", "Ruf mich");
        assert_eq!(copied(source, offered, &target).verdict(), Verdict::Private);
    }

    #[test]
    fn a_long_text_is_kept_by_its_corrected_sentences_only() {
        let source =
            "The parcel is on its way to you now.\n".repeat(40) + "The contract is signed.";
        let offered =
            "Das Paket ist jetzt auf dem Weg zu Ihnen.\n".repeat(40) + "Der Kontrakt ist signiert.";
        let target = offered.replace("Kontrakt", "Vertrag");
        assert_eq!(copied(&source, &offered, &offered).verdict(), Verdict::No);
        let lessons = copied(&source, &offered, &target).lessons();
        assert_eq!(lessons.len(), 1);
        assert_eq!(lessons[0].source, "The contract is signed.");
        assert_eq!(
            lessons[0].replaced,
            [("Kontrakt".to_string(), "Vertrag".to_string())]
        );

        // Not the same sentence twice, and not endlessly many.
        let target = offered.replace("Paket", "Päckchen");
        assert_eq!(copied(&source, &offered, &target).lessons().len(), 1);
        let numbered = |text: &str| {
            (0..60)
                .map(|i| format!("{text} {i}.\n"))
                .collect::<String>()
        };
        let (source, offered) = (
            numbered("The parcel is in room"),
            numbered("Das Paket ist in Raum"),
        );
        let target = offered.replace("Raum", "Zimmer");
        assert_eq!(copied(&source, &offered, &target).lessons().len(), LESSONS);
    }

    #[test]
    fn an_example_is_one_sentence_with_the_same_numbers() {
        for (source, target, can) in [
            (
                "The contract is signed.",
                "Der Vertrag ist unterschrieben.",
                true,
            ),
            (
                "The contract is signed",
                "Der Vertrag ist unterschrieben",
                true,
            ),
            (
                "It takes 3 days at most.",
                "Es dauert höchstens drei Tage.",
                true,
            ),
            ("Save as", "Speichern unter", false),
            (
                "The contract is signed.\nThank you.",
                "Der Vertrag ist unterschrieben.\nDanke.",
                false,
            ),
            (
                "The contract is signed. We thank you.",
                "Der Vertrag ist da. Wir danken Ihnen.",
                false,
            ),
            (
                "Your order 48213 is ready.",
                "Ihre Bestellung 51990 ist fertig.",
                false,
            ),
            ("The contract is signed.", "Ja", false),
        ] {
            assert_eq!(can_be_example(source, target), can, "{source} | {target}");
        }
        let long = "very ".repeat(100);
        assert!(!can_be_example(
            &format!("This is {long}long."),
            &format!("Das ist {long}lang.")
        ));
    }

    #[test]
    fn a_text_is_the_same_whatever_its_line_ends() {
        assert!(same_text("a\r\nb\n", "\na\nb"));
        assert!(same_text("a\rb", "a\nb"));
        assert!(!same_text("a b", "a  b"));
        assert!(!same_text("a", "A"));
        assert!(!same_text("a\n\nb", "a\nb"));
    }

    #[test]
    fn days_are_the_same_in_every_language() {
        for texts in [
            [
                "on Monday",
                "montags",
                "lundi",
                "pazartesiye",
                "星期一开会",
                "月曜日に",
            ],
            [
                "Tuesday and Friday",
                "Freitag, Dienstag",
                "mardi, vendredi",
                "salı ve cuma",
                "周二和周五",
                "火曜と金曜",
            ],
            [
                "in October",
                "im Oktober",
                "en octobre",
                "ekim",
                "October",
                "OCTOBER",
            ],
        ] {
            assert!(!days(texts[0]).is_empty());
            for text in &texts[1..] {
                assert_eq!(days(text), days(texts[0]), "{text}");
            }
        }
        for (a, b) in [
            ("in a week", "in einer Woche"),
            ("next month", "gelecek ay"),
            ("this year", "cette année"),
            ("three days", "三天"),
            ("see you tomorrow", "à demain"),
            ("in the afternoon", "am Nachmittag"),
        ] {
            assert!(!days(a).is_empty(), "{a}");
            assert_eq!(days(a), days(b), "{a} | {b}");
        }
        for text in ["pazarlama ekibi", "You may march on.", "Mai", "money", ""] {
            assert!(days(text).is_empty(), "{text}");
        }
    }

    #[test]
    fn a_number_is_the_same_in_digits_and_in_words() {
        for (a, b) in [
            ("2 rooms on floor 3", "two rooms on the third floor"),
            ("12 Stühle", "zwölf Stühle"),
            ("vers sept heures", "yedi"),
            ("三个人", "3 people"),
            ("one room", "a room"),
        ] {
            assert_eq!(numbers(a), numbers(b), "{a} | {b}");
        }
        for (a, b) in [("two rooms", "three rooms"), ("二人", "五人")] {
            assert_ne!(numbers(a), numbers(b), "{a} | {b}");
        }
        assert!(numbers("The invoice is due, often on a weekend.").is_empty());
    }

    #[test]
    fn debugging_output_has_no_text_of_the_user() {
        let copied = copied(
            "The contract is signed.",
            "Der Kontrakt ist signiert.",
            "Der Vertrag ist da.",
        );
        let shown = format!("{copied:?} {:?}", copied.lessons());
        for word in ["contract", "Kontrakt", "Vertrag"] {
            assert!(!shown.contains(word), "{shown}");
        }
    }

    #[test]
    fn odd_texts_teach_without_harm() {
        let texts = corpus::odd_texts();
        for (i, source) in texts.iter().enumerate().step_by(7) {
            let (offered, target) = (
                &texts[(i * 31 + 5) % texts.len()],
                &texts[(i * 17 + 3) % texts.len()],
            );
            for text in [target, source, offered] {
                let copied = copied(source, offered, text);
                let has_lessons = !copied.lessons().is_empty();
                assert_eq!(has_lessons, copied.verdict() == Verdict::Remember);
            }
        }
    }
}
