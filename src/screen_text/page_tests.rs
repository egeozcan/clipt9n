//! Whole pages, read from the recorded answers of the engines.
//!
//! `tests/fixtures/screen/pages` holds the pages, `words.txt` what Tesseract
//! answered to every look at their pictures, `text.txt` what comes out.
//! `vision`, `windows` and `windows-ja` hold the same for some pages, from
//! GitHub's computers. The known mistakes are in the expected texts too, so that every
//! change is seen. Whether it is one for the better or the worse stands in
//! `scores.txt`: how much of what is on the page (`truth.txt`) is found, and in
//! order.
//! `scripts/record-screen-fixtures.sh` makes all three again; with `CLIPT9N_UPDATE_SCREEN_TEXTS=1` the tests write the last two.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::read::{decide, Abilities, Eyes, Look, Watch};
use super::{OcrLine, OcrWord, Quality, Rect, ScreenText, ScreenTextError};

/// A computer whose answers are recorded.
struct Computer {
    /// Where, in the fixtures.
    folder: &'static str,
    installed: &'static str,
    at_once: usize,
    tells_quality: bool,
}

const TESSERACT: Computer = Computer {
    folder: "",
    installed: "en de tr ja",
    at_once: 4,
    tells_quality: true,
};
const VISION: Computer = Computer {
    folder: "vision/",
    installed: "en fr it de es pt zh ko ja ru uk th vi ar",
    at_once: usize::MAX,
    tells_quality: true,
};
const WINDOWS: Computer = Computer {
    folder: "windows/",
    installed: "de en tr",
    at_once: 1,
    tells_quality: false,
};

const WINDOWS_JAPANESE: Computer = Computer {
    folder: "windows-ja/",
    installed: "en ja",
    ..WINDOWS
};
const COMPUTERS: [Computer; 4] = [TESSERACT, VISION, WINDOWS, WINDOWS_JAPANESE];

pub(crate) fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screen")
}

impl Computer {
    /// What clipt9n makes of the answers, for a user of English and German.
    fn read(&self, eyes: &mut dyn Eyes) -> Result<ScreenText, ScreenTextError> {
        let codes = |list: &str| -> Vec<String> { list.split(' ').map(String::from).collect() };
        let abilities = Abilities {
            installed: codes(self.installed),
            at_once: self.at_once,
            tells_quality: self.tells_quality,
        };
        let watch = Watch {
            cancelled: &AtomicBool::new(false),
            time_over: &|| false,
        };
        decide(eyes, &codes("en de"), &abilities, &watch)
    }

    /// The recorded pictures, like `chat@2`, and what clipt9n makes of what was
    /// recorded for each.
    fn texts(&self) -> Vec<(String, String)> {
        let recorded = sections(&fixture(&format!("{}words.txt", self.folder)));
        let text_of = |(name, words): (String, String)| {
            let mut eyes = Recorded {
                page: &name,
                rows: words.lines().peekable(),
            };
            let text = written(&self.read(&mut eyes));
            let next = eyes.rows.next();
            assert_eq!(next, None, "{name}: a recorded look wasn't taken");
            (name, text)
        };
        recorded.into_iter().map(text_of).collect()
    }
}

/// The outcome as it stands in `text.txt`: the notes on the first line, then the
/// text.
fn written(outcome: &Result<ScreenText, ScreenTextError>) -> String {
    match outcome {
        Ok(read) => {
            let mut notes = Vec::new();
            if let Some(code) = &read.not_installed {
                notes.push(format!("{code} is not installed"));
            }
            if read.doubtful {
                notes.push("doubtful".into());
            }
            if read.missing {
                notes.push("missing".into());
            }
            format!("[{}]\n{}\n", notes.join(", "), read.text)
        }
        Err(ScreenTextError::Unreadable { .. }) => "[unreadable]\n".into(),
        Err(ScreenTextError::NothingFound { .. }) => "[nothing found]\n".into(),
        Err(other) => panic!("{other:?}"),
    }
}

/// Answers every look with what was recorded for it.
struct Recorded<'a> {
    page: &'a str,
    rows: std::iter::Peekable<std::str::Lines<'a>>,
}

impl Eyes for Recorded<'_> {
    fn look(
        &mut self,
        look: Look,
        languages: &[String],
    ) -> Result<Option<Vec<OcrLine>>, ScreenTextError> {
        let asked = format!("look {look:?} {}", languages.join(" "));
        let recorded = self.rows.next();
        assert_eq!(recorded, Some(asked.as_str()), "{}", self.page);
        if self.rows.next_if_eq(&"nothing to look at").is_some() {
            return Ok(None);
        }
        let mut lines = Vec::new();
        while let Some(kind) = self.rows.next_if(|r| ["line", "whole"].contains(r)) {
            let mut words = Vec::new();
            while let Some(row) = self
                .rows
                .next_if(|r| r.starts_with(|c: char| "GDBU".contains(c)))
            {
                words.push(word_from(row));
            }
            lines.push(OcrLine {
                words,
                whole: kind == "whole",
            });
        }
        Ok(Some(lines))
    }

    fn unread(&mut self, _lines: &[OcrLine]) -> usize {
        let row = self.rows.next().and_then(|r| r.strip_prefix("unread "));
        row.expect(self.page).parse().unwrap()
    }

    fn misread_numbers(&mut self, _lines: &[OcrLine]) -> usize {
        let row = self.rows.next_if(|r| r.starts_with("misread numbers "));
        row.map_or(0, |r| r[16..].parse().unwrap())
    }
}

/// `G 12.5 14 60 25.5 Word`
fn word_from(row: &str) -> OcrWord {
    let fields: Vec<&str> = row.splitn(6, ' ').collect();
    let at = |i: usize| fields[i].parse::<f32>().unwrap();
    OcrWord {
        text: fields[5].to_string(),
        rect: Rect {
            l: at(1),
            t: at(2),
            r: at(3),
            b: at(4),
        },
        quality: match fields[0] {
            "G" => Quality::Good,
            "D" => Quality::Doubtful,
            "B" => Quality::Bad,
            _ => Quality::Unknown,
        },
    }
}

/// A file of the fixtures. Git may have checked it out with Windows line ends.
fn fixture(name: &str) -> String {
    let text = std::fs::read_to_string(fixtures().join(name));
    text.unwrap_or_default().replace("\r\n", "\n")
}

/// A file with many texts: `=== name` and then the text, again and again.
fn sections(file: &str) -> Vec<(String, String)> {
    let parts = file.strip_prefix("=== ").into_iter();
    let parts = parts.flat_map(|rest| rest.split("\n=== "));
    let section = |part: &str| {
        let (name, text) = part.split_once('\n').unwrap_or((part, ""));
        // The split took the end of the last line, but not from the last text.
        (
            name.to_string(),
            format!("{}\n", text.trim_end_matches('\n')),
        )
    };
    parts.map(section).collect()
}

/// The text of one picture in such a file.
pub(crate) fn section(file: &str, picture: &str) -> String {
    let mut sections = sections(&fixture(file)).into_iter();
    let found = sections.find(|(name, _)| name == picture);
    found.expect(picture).1
}

fn is_updating() -> bool {
    std::env::var_os("CLIPT9N_UPDATE_SCREEN_TEXTS").is_some()
}

#[test]
fn recorded_pages_become_the_expected_texts() {
    let mut other = Vec::new();
    for computer in COMPUTERS {
        let file = format!("{}text.txt", computer.folder);
        let texts = computer.texts();
        if is_updating() {
            let all = texts
                .iter()
                .map(|(name, text)| format!("=== {name}\n{text}"));
            std::fs::write(fixtures().join(file), all.collect::<String>()).unwrap();
            continue;
        }
        let expected: HashMap<String, String> = sections(&fixture(&file)).into_iter().collect();
        for (name, text) in &texts {
            if expected.get(name) != Some(text) {
                other.push(format!("=== {name} in {file}\n{text}"));
            }
        }
        assert_eq!(texts.len(), expected.len(), "pictures in {file}");
    }
    assert!(
        other.is_empty(),
        "{} texts differ from the recorded ones, for the better or the worse. If you meant to \
         change how text is read, run this test with CLIPT9N_UPDATE_SCREEN_TEXTS=1, look at the \
         difference in Git and commit it. Now they are:\n{}",
        other.len(),
        other.join("\n")
    );
}

/// The words and numbers of a text as they are compared: without signs and
/// spaces between them, which the expected texts show, and Chinese and Japanese
/// by character.
fn words_of(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut before = None;
    for c in text
        .chars()
        .filter(|c| !"\u{AD}\u{200E}\u{200F}".contains(*c))
    {
        let kind = match c {
            '\u{0E00}'..='\u{0E7F}' | '\u{2E80}'..='\u{9FFF}' => 'c',
            _ if c.is_ascii_digit() => '1',
            _ if c.is_alphanumeric() => 'a',
            _ => ' ',
        };
        match words.last_mut() {
            _ if kind == ' ' => {}
            Some(word) if before == Some(kind) && kind != 'c' => word.push(c),
            _ => words.push(c.into()),
        }
        before = Some(kind);
    }
    words
}

/// How much of `truth` is in `text`, and how much of it in the right order, in
/// percent.
fn score(truth: &str, text: &str) -> [f64; 2] {
    let (truth, text) = (words_of(truth), words_of(text));
    let mut there: HashMap<&str, usize> = HashMap::new();
    for word in &text {
        *there.entry(word).or_default() += 1;
    }
    let mut found = 0;
    for word in &truth {
        if let Some(left) = there.get_mut(word.as_str()).filter(|n| **n > 0) {
            *left -= 1;
            found += 1;
        }
    }
    // The longest sequence of words that both have.
    let mut row = vec![0; text.len() + 1];
    for word in &truth {
        let mut before = 0;
        for (i, other) in text.iter().enumerate() {
            let above = row[i + 1];
            row[i + 1] = if word == other {
                before + 1
            } else {
                above.max(row[i])
            };
            before = above;
        }
    }
    [found, row[text.len()]].map(|n| 100.0 * n as f64 / truth.len().max(1) as f64)
}

/// What stands on every page, in the order in which it is read.
fn truth() -> HashMap<String, String> {
    sections(&fixture("truth.txt")).into_iter().collect()
}

/// A page from which more than one word in twenty is missing or wrong.
const LOSS: f64 = 95.0;

#[test]
fn no_page_gets_worse_and_no_loss_is_forgotten() {
    let wrong: Vec<String> = COMPUTERS.iter().flat_map(compare_scores).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `scores.txt` holds a line per picture: the page and its scale, how much is
/// found and how much in order, and after a `#` what is wrong without a note.
fn compare_scores(computer: &Computer) -> Vec<String> {
    let truth = truth();
    let scores = format!("{}scores.txt", computer.folder);
    let file = fixture(&scores);
    let known: HashMap<&str, (&str, &str)> = file
        .lines()
        .map(|line| {
            let (scores, reason) = line.split_once(" # ").unwrap_or((line, ""));
            let (name, scores) = scores.split_once(' ').unwrap();
            (name, (scores.trim(), reason))
        })
        .collect();
    let mut wrong = Vec::new();
    let mut out = String::new();
    let mut sums = [[0.0; 2]; 2];
    let texts = computer.texts();
    for (name, text) in &texts {
        let (notes, text) = text.split_once('\n').unwrap();
        let (page, scale) = name.split_once('@').unwrap();
        let [found, order] = score(&truth[page], text);
        let sum = &mut sums[usize::from(scale == "2")];
        *sum = [sum[0] + found, sum[1] + order];
        let new = format!("{found:.1} {order:.1}");
        let (old, reason) = known.get(name.as_str()).copied().unwrap_or(("0 0", ""));
        if old != new {
            println!("{}{name}: {old} -> {new}", computer.folder);
        }
        let was: Vec<f64> = old.split(' ').map(|n| n.parse().unwrap()).collect();
        if found + 0.1 < was[0] || order + 0.1 < was[1] {
            wrong.push(format!("{scores}: {name} is worse: {old} -> {new}"));
        }
        let silent = notes == "[]" && found.min(order) < LOSS;
        if silent && reason.is_empty() {
            wrong.push(format!("{scores}: {name} loses text without a note: {new}"));
        }
        let reason = if silent { reason } else { "" };
        let separator = if reason.is_empty() { "" } else { " # " };
        writeln!(out, "{name} {new}{separator}{reason}").unwrap();
    }
    for (scale, [found, order]) in ["1", "2"].iter().zip(sums) {
        let pages = texts.iter().filter(|(name, _)| name.ends_with(scale));
        let pages = pages.count() as f64;
        println!(
            "{scores}, {scale}x: {:.1} % found, {:.1} % in order",
            found / pages,
            order / pages
        );
    }
    if is_updating() {
        std::fs::write(fixtures().join(scores), out).unwrap();
    }
    wrong
}

#[test]
fn scores_count_words_and_their_order() {
    assert_eq!(
        score("one two three four", "one two three four"),
        [100.0; 2]
    );
    assert_eq!(score("one two three four", "three four one"), [75.0, 50.0]);
    assert_eq!(score("a a b", "a b b"), [200.0 / 3.0; 2]);
    assert_eq!(score("“4.31 m” – ’tis", "\"4.31m\" - 'tis ▾"), [100.0; 2]);
    assert_eq!(score("1.440,00 a b", "144000 ab"), [0.0; 2]);
    assert_eq!(score("新しい 橋", "新しい橋"), [100.0; 2]);
    assert_eq!(score("one", ""), [0.0; 2]);
}

#[test]
fn every_page_is_recorded_at_both_scales() {
    let mut pages: Vec<String> = std::fs::read_dir(fixtures().join("pages"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    pages.sort();
    assert_eq!(pages.len(), 97);
    let mut described: Vec<String> = truth().into_keys().collect();
    described.sort();
    assert_eq!(described, pages);
    let mut expected: Vec<String> = pages
        .iter()
        .flat_map(|page| [format!("{page}@1"), format!("{page}@2")])
        .collect();
    expected.sort();
    // Another test may be writing the texts right now.
    let files = ["words.txt", "text.txt"];
    for file in &files[..files.len() - usize::from(is_updating())] {
        let recorded: Vec<String> = sections(&fixture(file))
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(recorded, expected, "{file}");
    }
}

/// Passes looks on to the real engine and writes the answers down.
struct Recorder<'a> {
    eyes: Box<dyn Eyes + 'a>,
    out: String,
}

impl Eyes for Recorder<'_> {
    fn look(
        &mut self,
        look: Look,
        languages: &[String],
    ) -> Result<Option<Vec<OcrLine>>, ScreenTextError> {
        writeln!(self.out, "look {look:?} {}", languages.join(" ")).unwrap();
        let lines = self.eyes.look(look, languages)?;
        let Some(lines) = lines else {
            self.out.push_str("nothing to look at\n");
            return Ok(None);
        };
        for line in &lines {
            self.out
                .push_str(if line.whole { "whole\n" } else { "line\n" });
            for OcrWord {
                text,
                rect: Rect { l, t, r, b },
                quality,
            } in &line.words
            {
                let quality = match quality {
                    Quality::Good => 'G',
                    Quality::Doubtful => 'D',
                    Quality::Bad => 'B',
                    Quality::Unknown => 'U',
                };
                writeln!(self.out, "{quality} {l} {t} {r} {b} {text}").unwrap();
            }
        }
        Ok(Some(lines))
    }

    fn unread(&mut self, lines: &[OcrLine]) -> usize {
        let letters = self.eyes.unread(lines);
        writeln!(self.out, "unread {letters}").unwrap();
        letters
    }

    fn misread_numbers(&mut self, lines: &[OcrLine]) -> usize {
        let numbers = self.eyes.misread_numbers(lines);
        if numbers > 0 {
            writeln!(self.out, "misread numbers {numbers}").unwrap();
        }
        numbers
    }
}

/// Pages whose picture is kept too: five for `picture.rs`, and with `chat` five
/// for the text recognisers of macOS and Windows.
const PICTURES: [&str; 9] = [
    "chat", "dialog", "sheet", "darkmail", "board", "paper", "de", "trnews", "jnews",
];
/// Those of them that are kept at 2x too, as most Macs show them.
const LARGE_PICTURES: [&str; 2] = ["paper", "chat"];

/// Not a test: records the pages anew. Called by the script with the folder of
/// the screenshots.
#[test]
#[ignore = "development tool, needs screenshots of the pages and Tesseract"]
fn record_pages() {
    use super::picture::{crop, Rgb};
    use crate::platform::screen::TextEngine;

    let shots = PathBuf::from(std::env::var_os("CLIPT9N_SCREEN_SHOTS").expect("folder"));
    let to = std::env::var_os("CLIPT9N_SCREEN_RECORDS").map_or_else(fixtures, PathBuf::from);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&shots)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let mut words = String::new();
    for file in files {
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let (page, scale) = name.split_once('@').unwrap();
        let scale: usize = scale.parse().unwrap();
        let shot = image::open(&file).unwrap().into_rgb8();
        let rgb = Rgb {
            w: shot.width() as usize,
            h: shot.height() as usize,
            px: shot.into_raw(),
        };
        let area = dragged(page, scale, &rgb);
        let picture = crop(&rgb, area).unwrap();
        let kept = match scale {
            1 => PICTURES.contains(&page).then(|| page.to_string()),
            _ => LARGE_PICTURES.contains(&page).then(|| name.clone()),
        };
        if let Some(file) = kept {
            // The board is larger, so that a test can start the drag elsewhere.
            let more = if page == "board" { 8 } else { 0 };
            let area = super::Area {
                w: area.w + more,
                h: area.h + more,
                ..area
            };
            let super::Grey { w, h, px } = crop(&rgb, area).unwrap();
            image::GrayImage::from_raw(w as u32, h as u32, px)
                .unwrap()
                .save(to.join(format!("pictures/{file}.png")))
                .unwrap();
        }
        let control = super::ReadControl::new(Default::default(), || {});
        let mut engine = TextEngine::find(&control).unwrap();
        engine.end_by(std::time::Instant::now() + std::time::Duration::from_secs(600));
        let mut recorder = Recorder {
            eyes: Box::new(super::read::PictureAndEngine::new(
                &picture,
                scale as f32,
                &mut engine,
            )),
            out: String::new(),
        };
        let _ = TESSERACT.read(&mut recorder);
        write!(words, "=== {name}\n{}", recorder.out).unwrap();
        println!("{name}");
    }
    std::fs::write(to.join("words.txt"), words).unwrap();
}

/// What a user would drag over: everything that differs from the colour of the
/// page, with 8 points around it; a part of the pages that are one picture.
fn dragged(page: &str, scale: usize, rgb: &super::Rgb) -> super::Area {
    let whole = |x0: usize, y0: usize, x1: usize, y1: usize| super::Area {
        x: x0 * scale,
        y: y0 * scale,
        w: (x1 - x0) * scale,
        h: (y1 - y0) * scale,
    };
    match page {
        "subs" => return whole(150, 110, 620, 190),
        "film" => return whole(60, 80, 700, 195),
        "hero" => return whole(0, 10, 640, 215),
        "game" => return whole(16, 14, 612, 190),
        _ => {}
    }
    let last = &rgb.px[rgb.px.len() - 3..];
    let (mut x0, mut x1, mut y0, mut y1) = (rgb.w, 0, rgb.h, 0);
    for (i, px) in rgb.px.chunks_exact(3).enumerate() {
        let d = |c: usize| u32::from(px[c].abs_diff(last[c]));
        if d(0) * 299 + d(1) * 587 + d(2) * 114 > 12_500 {
            x0 = x0.min(i % rgb.w);
            x1 = x1.max(i % rgb.w + 1);
            y0 = y0.min(i / rgb.w);
            y1 = y1.max(i / rgb.w + 1);
        }
    }
    let margin = 8 * scale;
    let (x, y) = (x0.saturating_sub(margin), y0.saturating_sub(margin));
    super::Area {
        x,
        y,
        w: (x1 + margin).min(rgb.w) - x,
        h: (y1 + margin).min(rgb.h) - y,
    }
}
