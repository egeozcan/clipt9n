use std::cell::Cell;
use std::collections::VecDeque;

use super::super::{Rect, Stage};
use super::*;

const ENGLISH: &str = "The transfer cannot be paused once it has started, so make sure that every \
                       user has signed out before you begin";
const GERMAN: &str = "Die Übertragung kann nicht angehalten werden, sobald sie begonnen hat, also \
                      sollten vorher alle abgemeldet sein";
const TURKISH: &str = "Aktarım başladıktan sonra durdurulamaz, bu yüzden başlamadan önce bütün \
                       kullanıcıların çıkış yaptığından emin olun";

fn codes(list: &str) -> Vec<String> {
    list.split_whitespace().map(ToString::to_string).collect()
}

/// Words on one line at height `y`.
fn words_at(y: f32, text: &str, quality: Quality) -> Vec<OcrLine> {
    let mut x = 0.0;
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        let width = 10.0 * word.chars().count() as f32;
        words.push(OcrWord {
            text: word.to_string(),
            rect: Rect {
                l: x,
                t: y,
                r: x + width,
                b: y + 14.0,
            },
            quality,
        });
        x += width + 8.0;
    }
    vec![OcrLine {
        words,
        whole: false,
    }]
}

fn good(text: &str) -> Vec<OcrLine> {
    words_at(0.0, text, Quality::Good)
}

fn bad(text: &str) -> Vec<OcrLine> {
    words_at(0.0, text, Quality::Bad)
}

type Answer = Result<Option<Vec<OcrLine>>, ScreenTextError>;

/// Answers looks and questions in a fixed order and writes down what it was
/// asked.
struct Script {
    answers: VecDeque<Answer>,
    unread: VecDeque<usize>,
    misread_numbers: usize,
    asked: Vec<String>,
}

impl Eyes for Script {
    fn look(&mut self, look: Look, languages: &[String]) -> Answer {
        self.asked.push(format!("{look:?} {}", languages.join(" ")));
        self.answers.pop_front().expect("a look too many")
    }

    fn unread(&mut self, _lines: &[OcrLine]) -> usize {
        self.unread.pop_front().unwrap_or(0)
    }

    fn misread_numbers(&mut self, _lines: &[OcrLine]) -> usize {
        self.misread_numbers
    }
}

struct Outcome {
    result: Result<ScreenText, ScreenTextError>,
    asked: Vec<String>,
}

impl Outcome {
    fn text(&self) -> &ScreenText {
        self.result.as_ref().unwrap()
    }
}

struct Case {
    installed: &'static str,
    preferred: &'static str,
    at_once: usize,
    tells_quality: bool,
    misread_numbers: usize,
    /// The time is over before the look with this number.
    time_for: usize,
}

const CASE: Case = Case {
    installed: "en de tr ja",
    preferred: "",
    at_once: 4,
    tells_quality: true,
    misread_numbers: 0,
    time_for: usize::MAX,
};

impl Case {
    fn run(&self, answers: Vec<Vec<OcrLine>>, unread: &[usize]) -> Outcome {
        self.run_answers(answers.into_iter().map(|a| Ok(Some(a))).collect(), unread)
    }

    fn run_answers(&self, answers: Vec<Answer>, unread: &[usize]) -> Outcome {
        let mut script = Script {
            answers: answers.into(),
            unread: unread.iter().copied().collect(),
            misread_numbers: self.misread_numbers,
            asked: Vec::new(),
        };
        let looks = Cell::new(0);
        let time_over = || {
            looks.set(looks.get() + 1);
            looks.get() > self.time_for
        };
        let result = decide(
            &mut script,
            &codes(self.preferred),
            &Abilities {
                installed: codes(self.installed),
                at_once: self.at_once,
                tells_quality: self.tells_quality,
            },
            &Watch {
                cancelled: &AtomicBool::new(false),
                time_over: &time_over,
            },
        );
        assert!(script.asked.len() <= 6, "{:?}", script.asked);
        assert!(
            script.answers.is_empty(),
            "looks not taken: {:?}",
            script.asked
        );
        Outcome {
            result,
            asked: script.asked,
        }
    }
}

#[test]
fn most_pictures_need_one_look() {
    let outcome = CASE.run(vec![good(ENGLISH)], &[3]);
    assert_eq!(outcome.asked, ["Normal en de tr ja"]);
    let expected = ScreenText {
        text: ENGLISH.into(),
        doubtful: false,
        missing: false,
        not_installed: None,
    };
    assert_eq!(outcome.text(), &expected);
}

/// Vision's answer to a sentence in Greek, given without any doubt.
#[test]
fn letters_of_no_language_are_doubtful() {
    let doubtful = |text| CASE.run(vec![good(text)], &[]).text().doubtful;
    assert!(doubtful("H RADOYVENÍA DAS ÉXEL. H raDÁDOOn AV SEV pTÓDEL"));
    assert!(doubtful("Av SEv btáogI eyxaiowc. H ЛOOCOON OLAQHEL TOEL"));
    assert!(!doubtful(
        "async function flushAndClose waits for JavaScript"
    ));
    assert!(!doubtful("Open the PDFs on macOS with the app you like"));
    assert!(!doubtful("Das Wort Книга heißt Buch, βιβλίο auch"));
    assert!(!doubtful("Lindenhof GmbH und Seeblick GmbH"));
    assert!(!doubtful("For macOS, iOS and tvOS, enter your userID"));
}

#[test]
fn one_number_that_looks_wrong_is_worth_a_note() {
    let doubtful = |misread_numbers| {
        let case = Case {
            misread_numbers,
            ..CASE
        };
        let outcome = case.run(vec![good(ENGLISH)], &[]);
        let ScreenText {
            doubtful, missing, ..
        } = *outcome.text();
        assert!(!missing);
        doubtful
    };
    assert!(!doubtful(0));
    assert!(doubtful(1));
}

#[test]
fn the_users_languages_are_looked_for_first() {
    let case = Case {
        preferred: "ja es",
        at_once: 2,
        ..CASE
    };
    let outcome = case.run(vec![good(ENGLISH)], &[]);
    assert_eq!(outcome.asked, ["Normal ja en"]);
}

#[test]
fn unreadable_text_is_tried_with_the_next_languages() {
    let case = Case { at_once: 2, ..CASE };
    let outcome = case.run(vec![bad("xq zzv qqk"), good("短い文章です")], &[]);
    assert_eq!(outcome.asked, ["Normal en de", "Normal ja tr"]);
    assert_eq!(outcome.text().text, "短い文章です");

    // The next ones read no better: the first reading is kept, and the inside
    // of a frame is the last idea.
    let nothing = words_at(0.0, "~ ~", Quality::Good);
    let outcome = case.run(vec![bad("abc defg"), nothing.clone(), nothing], &[]);
    assert_eq!(
        outcome.asked,
        ["Normal en de", "Normal ja tr", "Inside en de"]
    );
    assert_eq!(
        outcome.result,
        Err(ScreenTextError::Unreadable {
            installed: codes("en de tr ja")
        })
    );
}

#[test]
fn every_script_gets_a_look_before_more_languages_of_one() {
    let many = Case {
        installed: "de en es fr it ja nl ru th",
        preferred: "en de",
        at_once: 2,
        ..CASE
    };
    let nothing = || bad("abc defg");
    let outcome = many.run(vec![nothing(), nothing(), good("ภาษาไทย")], &[]);
    assert_eq!(
        outcome.asked,
        ["Normal en de", "Normal ja ru", "Normal th es"]
    );
    assert_eq!(outcome.text().text, "ภาษาไทย");
    // Two further groups are the most.
    let outcome = many.run(vec![nothing(), nothing(), nothing(), nothing()], &[]);
    assert_eq!(outcome.asked[3], "Inside en de");
}

#[test]
fn a_language_brings_only_the_scripts_that_are_there() {
    let case = Case {
        installed: "de en ja ru",
        preferred: "en ja ru de",
        ..CASE
    };
    let asked = |text: &str| {
        let outcome = case.run(vec![good(text), good(text)], &[]);
        outcome.asked[1].clone()
    };
    assert_eq!(asked(GERMAN), "Normal de en");
    assert_eq!(asked(&format!("{GERMAN} く を")), "Normal de en", "icons");
    assert_eq!(asked(&format!("{GERMAN} 東京")), "Normal de en ja");
    assert_eq!(asked(&format!("{GERMAN} Книга")), "Normal de en ru");
}

#[test]
fn a_worse_reading_in_the_detected_language_is_dropped() {
    let less = cut(GERMAN, 60);
    let outcome = CASE.run(vec![good(GERMAN), good(&less)], &[]);
    assert_eq!(outcome.asked.len(), 2);
    assert_eq!(outcome.text().text, GERMAN);
}

#[test]
fn readable_text_and_a_last_group_need_no_other_languages() {
    let case = Case { at_once: 2, ..CASE };
    // Four of eight characters are half, which is enough.
    let mut half = good("abcd");
    half.extend(words_at(30.0, "efgh", Quality::Bad));
    let outcome = case.run(vec![half], &[]);
    assert_eq!(outcome.asked, ["Normal en de"]);
    assert!(outcome.text().doubtful);
    // All languages were in the first look already.
    let outcome = CASE.run(vec![bad("abcd"), good("OK")], &[]);
    assert_eq!(outcome.asked, ["Normal en de tr ja", "Inside en de tr ja"]);
}

#[test]
fn text_in_another_language_is_read_again_with_it_first() {
    let garbled = TURKISH.replace('ğ', "g").replace('ı', "i");
    let outcome = CASE.run(vec![good(&garbled), good(TURKISH)], &[]);
    assert_eq!(outcome.asked, ["Normal en de tr ja", "Normal tr en de"]);
    assert_eq!(outcome.text().text, TURKISH);

    let first = Case {
        preferred: "tr",
        ..CASE
    };
    let outcome = first.run(vec![good(TURKISH)], &[]);
    assert_eq!(
        outcome.asked,
        ["Normal tr en de ja"],
        "it was the first already"
    );

    let one = Case { at_once: 1, ..CASE };
    let outcome = one.run(vec![good(GERMAN), good(GERMAN)], &[]);
    assert_eq!(outcome.asked, ["Normal en", "Normal de"]);

    let all = Case {
        at_once: usize::MAX,
        ..CASE
    };
    let outcome = all.run(vec![good(GERMAN)], &[]);
    assert_eq!(outcome.asked, ["Normal en de tr ja"], "finds it by itself");
}

/// `text` cut after `letters` letters.
fn cut(text: &str, letters: usize) -> String {
    let mut left = letters;
    text.chars()
        .take_while(|c| {
            let more = left > 0;
            left -= usize::from(more && c.is_alphabetic());
            more
        })
        .collect()
}

#[test]
fn a_language_is_believed_from_forty_letters_on() {
    let short = cut(GERMAN, 39);
    let language = |text| {
        let found = detect(text).unwrap();
        (found.code, found.letters, found.certain)
    };
    assert_eq!(language(&short), ("de", 39, true), "certain, but short");
    let outcome = CASE.run(vec![good(&short)], &[]);
    assert_eq!(outcome.asked.len(), 1);
    let long = cut(GERMAN, 40);
    assert_eq!(language(&long), ("de", 40, true));
    let outcome = CASE.run(vec![good(&long), good(&long)], &[]);
    assert_eq!(outcome.asked.len(), 2);
}

#[test]
fn a_language_that_is_not_installed_is_named() {
    let english = Case {
        installed: "en tr",
        ..CASE
    };
    let outcome = english.run(vec![good(GERMAN)], &[]);
    assert_eq!(outcome.text().not_installed.as_deref(), Some("de"));
    let outcome = english.run(vec![good(&cut(GERMAN, 39))], &[]);
    assert_eq!(outcome.text().not_installed, None);
    let outcome = CASE.run(vec![good(GERMAN), good(GERMAN)], &[]);
    assert_eq!(outcome.text().not_installed, None);

    // The single words of an English table only look like French.
    let table = "Feature Offline maps Traffic Storage Devices Support Price per month \
                 Basic No GB Email Plus Yes Live GB Phone email";
    assert_eq!(detect(table).unwrap().code, "fr");
    let outcome = english.run(vec![good(table)], &[]);
    assert_eq!(outcome.text().not_installed, None);
    // Vision's answer to Turkish where it can't read that.
    let garbled = "Bogazda vapur seferleri yeniden bagladi Aksam saatlerinde rüzgârn \
                   güçlenmesi bekleniyor. Bazi hatlarda gecikmeler yasanabilir.";
    let german = Case {
        installed: "en de",
        ..CASE
    };
    let outcome = german.run(vec![good(garbled)], &[]);
    assert_eq!(outcome.text().not_installed.as_deref(), Some("tr"));
}

/// Short Turkish texts as Vision reads them, without ı, ş and ğ.
const MISREAD_TURKISH: [&str; 20] = [
    "Toplanti saat kaçta bashyor?",
    "Yarin saat üçte bulusalim mi?",
    "Baglanti kurulamadi. Lütfen tekrar deneyin.",
    "Siparisiniz yola çikti.",
    "Bu islemi geri alamazsiniz.",
    "Yeni sürüm yüklenmeye hazir.",
    "Teslimat yarin saat 14'e kadar yapilacaktir.",
    "Ögrenci indirimi için kimliginizi gösterin.",
    "Hava bugün çok soguk, kar yagabilir.",
    "Ayarlar\nBildirimler\nGizlilik\nHesap",
    "Açik belgelerinizi önce kaydedin.",
    "Bilgisayar yeniden baslatilsin mi?",
    "Sorulariniz için bize ulasabilirsiniz.",
    "Lütfen kapiyi kapatin.",
    // Nothing tells these from other languages.
    "Dosyayi kaydetmek istiyor musunuz?",
    "Sifrenizi mi unuttunuz?",
    "Aksam yemegine geliyor musun?",
    "Fatura ektedir. Iyi çalismalar.",
    "Hesabiniz askiya alindi.",
    "Otobüs on dakika gecikti, beni bekleme.",
];

const SHORT_ENGLISH: [&str; 20] = [
    "What time does the meeting start?",
    "Shall we meet at three tomorrow?",
    "Could not connect. Please try again.",
    "Your order has shipped.",
    "You can't undo this.",
    "A new version is ready to install.",
    "Delivery is expected by 2 pm tomorrow.",
    "Show your ID for the student discount.",
    "It is very cold today, it may snow.",
    "Settings\nNotifications\nPrivacy\nAccount",
    "Save your open documents first.",
    "Restart the computer?",
    "Can I bring my bicycle?",
    "Do you want to save the file?\nSave\nCancel",
    "Forgot your password?",
    "Are you coming to dinner tonight?",
    "Invoice attached. Kind regards.",
    "File Edit View Window Help",
    "Sleep under open skies, ride at sunrise and learn to bake bread",
    "Check your internet connection.",
];

#[test]
fn a_language_of_the_user_needs_no_certainty() {
    // Vision's languages that share an alphabet.
    let vision = Case {
        installed: "en de fr it es pt vi",
        at_once: usize::MAX,
        ..CASE
    };
    let named = |preferred, text| {
        let case = Case {
            preferred,
            ..vision
        };
        let outcome = case.run(vec![good(text)], &[]);
        outcome.text().not_installed.clone()
    };
    for (i, text) in MISREAD_TURKISH.into_iter().enumerate() {
        let expected = (i < 14).then_some("tr");
        assert_eq!(named("tr de", text).as_deref(), expected, "{text}");
        assert_eq!(named("de", text), None, "{text}");
    }
    for own in [
        "tr",
        "da",
        "nl",
        "sv",
        "no",
        "pl",
        "tr da nl sv no pl cs hu ro",
    ] {
        for text in SHORT_ENGLISH {
            assert_eq!(named(own, text), None, "{own}: {text}");
        }
    }
    for text in [
        "Möchten Sie die Datei speichern?",
        "Votre commande a été expédiée.",
        "¿A qué hora empieza la reunión?",
        "A che ora inizia la riunione?",
        "Tamam",
    ] {
        assert_eq!(named("tr", text), None, "{text}");
    }
    let polish = "Twoje zamówienie zostalo wyslane.";
    assert_eq!(named("tr pl", polish).as_deref(), Some("pl"));

    // With English alone installed, another language isn't taken for the only
    // one of the user.
    let english = Case {
        installed: "en",
        preferred: "tr",
        ..CASE
    };
    let named = |text| {
        let outcome = english.run(vec![good(text)], &[]);
        outcome.text().not_installed.clone()
    };
    assert_eq!(named("Fenster und Türen streichen"), None);
    assert_eq!(named(MISREAD_TURKISH[0]).as_deref(), Some("tr"));
}

#[test]
fn doubtful_words_say_nothing_about_the_language() {
    let case = Case {
        installed: "en",
        ..CASE
    };
    let mut lines = good("OK");
    lines.extend(words_at(30.0, GERMAN, Quality::Doubtful));
    let outcome = case.run(vec![lines, good("OK OK")], &[]);
    // Taken from the inside of the frame, because it reads more.
    assert_eq!(outcome.text().text, "OK OK");
    assert_eq!(outcome.text().not_installed, None);
}

#[test]
fn an_empty_or_unreadable_picture_is_looked_at_inside_its_frame() {
    let outcome = CASE.run(vec![vec![], good("Weiter")], &[]);
    assert_eq!(outcome.asked, ["Normal en de tr ja", "Inside en de tr ja"]);
    assert_eq!(outcome.text().text, "Weiter");

    let outcome = CASE.run_answers(vec![Ok(Some(vec![])), Ok(None)], &[]);
    assert_eq!(
        outcome.result,
        Err(ScreenTextError::NothingFound {
            looked_for: codes("en de tr ja")
        })
    );
}

#[test]
fn letters_left_over_are_read_against_their_own_background() {
    let read = good("Did you water the plants?");
    let mut both = read.clone();
    both.extend(words_at(40.0, "Yes, this morning.", Quality::Good));
    let outcome = CASE.run(vec![read.clone(), both.clone()], &[4, 0]);
    assert_eq!(outcome.asked, ["Normal en de tr ja", "Local en de tr ja"]);
    assert_eq!(
        outcome.text().text,
        "Did you water the plants?\nYes, this morning.",
        "every word once"
    );
    assert!(!outcome.text().missing);

    let outcome = CASE.run(vec![read, both], &[9, 4]);
    assert!(outcome.text().missing);
}

#[test]
fn added_words_touch_nothing_that_was_read() {
    let mut lines = good("one two");
    let mut new = words_at(10.0, "uno due tre", Quality::Good);
    new.extend(words_at(40.0, "below", Quality::Good));
    new.extend(words_at(60.0, "guess", Quality::Doubtful));
    new.extend(words_at(80.0, "x", Quality::Good));
    new.extend(words_at(100.0, "—— ··", Quality::Good));
    add_new_words(&mut lines, new);
    let words: Vec<&str> = lines
        .iter()
        .flat_map(|l| l.words.iter())
        .map(|w| w.text.as_str())
        .collect();
    assert_eq!(words, ["one", "two", "tre", "below"]);
}

#[test]
fn words_the_engine_did_not_believe_give_way() {
    let mut lines = good("Did you water the plants?");
    lines.extend(words_at(40.0, "~Yp thj= mrn1ng", Quality::Bad));
    let mut new = words_at(40.0, "Yes, this morning.", Quality::Good);
    let outcome = CASE.run(vec![lines.clone(), new.clone()], &[4, 0]);
    assert_eq!(
        outcome.text().text,
        "Did you water the plants?\nYes, this morning."
    );
    assert!(outcome.text().doubtful, "there may be more of that kind");

    // What is no better doesn't replace them.
    for word in &mut new[0].words {
        word.quality = Quality::Doubtful;
    }
    let outcome = CASE.run(vec![lines, new], &[4, 0]);
    assert!(outcome.text().text.contains("mrn1ng"));
}

/// Tesseract took the digits of a column for one high word.
#[test]
fn numbers_read_as_one_word_are_missing() {
    let run = |stack: &str| {
        let mut lines = good("Rovers Harbour City");
        lines.extend(words_at(30.0, "Lighthouse United", Quality::Good));
        lines.extend(words_at(60.0, "Pier Athletic", Quality::Good));
        lines.push(OcrLine {
            words: vec![OcrWord {
                text: stack.into(),
                rect: Rect {
                    l: 300.0,
                    t: 0.0,
                    r: 310.0,
                    b: 74.0,
                },
                quality: Quality::Good,
            }],
            whole: false,
        });
        CASE.run(vec![lines], &[]).text().clone()
    };
    let numbers = run("2o1");
    assert!(numbers.missing);
    assert!(!numbers.text.contains("2o1"), "{}", numbers.text);
    assert!(!run("<<<").missing, "icons are no loss");
}

#[test]
fn only_the_last_look_can_make_a_text_readable() {
    let mut caption = bad("~x~ rr");
    caption.extend(words_at(40.0, "The harbour in autumn", Quality::Good));
    let outcome = CASE.run(vec![bad("~x~ rr"), vec![], caption], &[12, 0]);
    assert_eq!(
        outcome.asked,
        [
            "Normal en de tr ja",
            "Inside en de tr ja",
            "Local en de tr ja"
        ]
    );
    assert!(outcome.text().text.contains("The harbour in autumn"));
}

#[test]
fn a_tenth_of_doubtful_characters_is_worth_a_note() {
    let with = |quality, doubtful: &str| {
        let mut lines = good("abcdefghi abcdefghi");
        lines.extend(words_at(30.0, doubtful, quality));
        CASE.run(vec![lines], &[]).text().doubtful
    };
    assert!(with(Quality::Doubtful, "ab"), "2 of 20");
    assert!(with(Quality::Bad, "ab"));
    assert!(!with(Quality::Doubtful, "a"), "1 of 19");
}

#[test]
fn half_of_the_characters_must_be_readable() {
    let with = |readable: usize| {
        let mut lines = good(&"a".repeat(readable));
        lines.extend(words_at(30.0, &"b".repeat(100 - readable), Quality::Bad));
        let looks = if readable < 50 {
            vec![lines, vec![]]
        } else {
            vec![lines]
        };
        CASE.run(looks, &[]).result
    };
    assert!(matches!(with(49), Err(ScreenTextError::Unreadable { .. })));
    assert!(with(50).is_ok());
}

/// As on Windows: one language at a time, and no word about quality.
const ONE: Case = Case {
    at_once: 1,
    tells_quality: false,
    ..CASE
};

fn unknown(text: &str) -> Vec<OcrLine> {
    words_at(0.0, text, Quality::Unknown)
}

/// What Windows made of a Korean page, and of a Chinese one.
#[test]
fn what_is_hardly_japanese_is_doubtful() {
    let korean = "手品古トを吾き合日望合 LI トき 日 H 舎芒習 0i 因 召引 LI 既利畔三芍古国旦";
    let chinese = "恷的汀単已経友貨 送送需要三到五天 如果包裹没有按日寸到送";
    let japanese = "市は川の両岸を結ぶ新しい橋が来月十日に開通すると発表した";
    let doubtful = |installed, tells_quality, text| {
        let case = Case {
            installed,
            at_once: 1,
            tells_quality,
            ..CASE
        };
        case.run(vec![unknown(text)], &[]).text().doubtful
    };
    assert!(doubtful("ja", false, korean));
    assert!(doubtful("ja", false, chinese));
    assert!(!doubtful("ja", false, japanese));
    let menu = "ファイル 編集 表示 履歴 ブックマーク ツール ウィンドウ ヘルプ 設定 印刷";
    assert!(!doubtful("ja", false, menu));
    assert!(
        !doubtful("ja", false, "東京都千代田区丸の内"),
        "too short to say"
    );
    assert!(!doubtful("zh", false, chinese));
    assert!(!doubtful("ja", true, chinese), "that engine says it itself");
}

#[test]
fn without_quality_the_script_with_the_most_letters_wins() {
    let scripts = Case {
        installed: "de en ja ru uk el",
        ..ONE
    };
    let outcome = scripts.run(
        vec![
            unknown("BaIII 3aKa3"),
            unknown("二 ノ"),
            unknown("Ваш заказ отправлен"),
        ],
        &[],
    );
    assert_eq!(
        outcome.asked,
        ["Normal en", "Normal ja", "Normal ru"],
        "three at most"
    );
    assert_eq!(outcome.text().text, "Ваш заказ отправлен");
    assert!(!outcome.text().doubtful, "the engine didn't say so");

    let outcome = scripts.run(
        vec![
            unknown("Your order"),
            unknown("Your order"),
            unknown("Уоuг огdег"),
        ],
        &[],
    );
    assert_eq!(outcome.text().text, "Your order");
}

#[test]
fn within_a_tenth_the_first_script_wins() {
    let two = Case {
        installed: "en ru",
        ..ONE
    };
    let ten = || unknown("abcdefghij");
    let outcome = two.run(vec![ten(), unknown("абвгдежзикл")], &[]);
    assert_eq!(outcome.text().text, "abcdefghij", "11 to 10");
    let outcome = two.run(vec![ten(), unknown("абвгдежзиклм")], &[]);
    assert_eq!(outcome.text().text, "абвгдежзиклм", "12 to 10");
}

#[test]
fn no_picture_gets_more_than_six_looks() {
    let scripts = Case {
        installed: "en de ja ru",
        ..ONE
    };
    // More signs without a letter than text: unreadable, in any language.
    let mut poor = unknown(GERMAN);
    poor.extend(words_at(80.0, &"~~~~~ ".repeat(40), Quality::Unknown));
    let mut answers = vec![poor.clone(), unknown("二"), unknown("в")];
    answers.push(poor);
    answers.push(vec![]);
    answers.push(words_at(40.0, "Weiter", Quality::Unknown));
    let outcome = scripts.run(answers, &[7, 0]);
    assert_eq!(
        outcome.asked,
        [
            "Normal en",
            "Normal ja",
            "Normal ru",
            "Normal de",
            "Inside de",
            "Local de"
        ]
    );

    let groups = Case {
        installed: "en de es fr ru",
        preferred: "en",
        at_once: 1,
        ..CASE
    };
    let mut poor = good(GERMAN);
    poor.extend(words_at(80.0, &"x ".repeat(200), Quality::Bad));
    let mut answers = vec![bad("Dl"), bad("Dle")];
    answers.extend([poor.clone(), poor, vec![], good("Weiter")]);
    let outcome = groups.run(answers, &[7, 0]);
    assert_eq!(
        outcome.asked,
        [
            "Normal en",
            "Normal ru",
            "Normal de",
            "Normal de",
            "Inside de",
            "Local de"
        ]
    );
}

#[test]
fn when_the_time_is_over_the_text_so_far_is_shown() {
    let hurried = Case {
        time_for: 1,
        ..CASE
    };
    let outcome = hurried.run(vec![good("Hello there")], &[8]);
    assert_eq!(outcome.text().text, "Hello there");
    assert!(outcome.text().missing);

    let outcome = hurried.run(vec![vec![]], &[]);
    assert_eq!(outcome.result, Err(ScreenTextError::TimedOut));
    let outcome = hurried.run_answers(vec![Err(ScreenTextError::TimedOut)], &[]);
    assert_eq!(outcome.result, Err(ScreenTextError::TimedOut));
    // The engine itself can run out of time too.
    let answers = vec![Ok(Some(good(GERMAN))), Err(ScreenTextError::TimedOut)];
    let outcome = CASE.run_answers(answers, &[]);
    assert_eq!(outcome.text().text, GERMAN);
    assert!(outcome.text().missing);
}

#[test]
fn an_extra_look_that_breaks_down_costs_nothing() {
    let failed = || Err(ScreenTextError::Failed(Stage::Recognise));
    let outcome = CASE.run_answers(vec![Ok(Some(good(GERMAN))), failed()], &[]);
    assert_eq!(outcome.text().text, GERMAN);
    let outcome = CASE.run_answers(vec![Ok(Some(good("Hello"))), failed()], &[5, 5]);
    assert!(outcome.text().missing);
    let outcome = CASE.run_answers(vec![failed()], &[]);
    assert_eq!(
        outcome.result,
        Err(ScreenTextError::Failed(Stage::Recognise))
    );
}

/// An engine that answers in turn and notes the pictures.
struct FakeEngine<'a> {
    answers: VecDeque<Vec<OcrLine>>,
    pictures: Vec<(usize, usize)>,
    cancel: Option<&'a AtomicBool>,
}

impl Engine for FakeEngine<'_> {
    fn installed(&self) -> Result<Vec<String>, ScreenTextError> {
        Ok(codes("en"))
    }
    fn at_once(&self) -> usize {
        4
    }
    fn recognise(
        &mut self,
        picture: &Grey,
        _languages: &[String],
    ) -> Result<Vec<OcrLine>, ScreenTextError> {
        self.pictures.push((picture.w, picture.h));
        if let Some(cancel) = self.cancel {
            cancel.store(true, Ordering::Release);
        }
        Ok(self.answers.pop_front().unwrap_or_default())
    }
}

/// A button: a frame with nothing that looks like letters.
fn button() -> Grey {
    let mut grey = Grey::new(100, 60, 255);
    for y in 10..50 {
        grey.px[y * 100 + 10..][..80].fill(if y == 10 || y == 49 { 90 } else { 255 });
        grey.px[y * 100 + 10] = 90;
        grey.px[y * 100 + 89] = 90;
    }
    grey
}

#[test]
fn a_real_picture_is_prepared_for_each_look_and_boxes_come_back() {
    let mut inside = good("OK");
    inside[0].words[0].rect = Rect {
        l: 24.0,
        t: 24.0,
        r: 44.0,
        b: 40.0,
    };
    let mut engine = FakeEngine {
        answers: [vec![], inside].into(),
        pictures: Vec::new(),
        cancel: None,
    };
    let cancelled = AtomicBool::new(false);
    let watch = Watch {
        cancelled: &cancelled,
        time_over: &|| false,
    };
    let picture = button();
    let read = read(&picture, 1.0, &[], &mut engine, &watch).unwrap();
    assert_eq!(read.text, "OK");
    // 124×84 doubled; then 74×34 inside the frame.
    assert_eq!(engine.pictures, [(248, 168), (196, 116)]);
}

#[test]
fn cancelling_stops_before_the_next_look() {
    let cancelled = AtomicBool::new(false);
    let mut engine = FakeEngine {
        answers: VecDeque::new(),
        pictures: Vec::new(),
        cancel: Some(&cancelled),
    };
    let watch = Watch {
        cancelled: &cancelled,
        time_over: &|| false,
    };
    let picture = button();
    let result = read(&picture, 1.0, &[], &mut engine, &watch);
    assert_eq!(result, Err(ScreenTextError::Cancelled));
    assert_eq!(engine.pictures.len(), 1);
}

#[test]
fn no_language_at_all() {
    let case = Case {
        installed: "",
        ..CASE
    };
    let outcome = case.run(vec![], &[]);
    assert_eq!(outcome.result, Err(ScreenTextError::NoLanguages));
    assert!(outcome.asked.is_empty());
}
