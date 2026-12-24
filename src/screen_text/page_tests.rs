//! Whole pages, read from the recorded answers of Tesseract.
//!
//! `tests/fixtures/screen/pages` holds the pages, `words` what Tesseract
//! answered to every look at their pictures, `text` what comes out. The known
//! mistakes are in the expected texts too, so that every change is seen.
//! Whether it is a change for the better or the worse stands in `scores.txt`:
//! how much of what is on the page (`truth.txt`) is found, and in order.
//! `scripts/record-screen-fixtures.sh` makes `words`, `text` and `scores.txt`
//! again; with `CLIPT9N_UPDATE_SCREEN_TEXTS=1` the tests write the last two.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::read::{decide, Abilities, Eyes, Look, Watch};
use super::{OcrLine, OcrWord, Quality, Rect, ScreenText, ScreenTextError};

/// The languages of the computer that recorded the pages.
const INSTALLED: [&str; 4] = ["en", "de", "tr", "ja"];

pub(crate) fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/screen")
}

fn strings(codes: &[&str]) -> Vec<String> {
    codes.iter().map(ToString::to_string).collect()
}

fn read_with(eyes: &mut dyn Eyes) -> Result<ScreenText, ScreenTextError> {
    let installed = strings(&INSTALLED);
    let abilities = Abilities {
        installed: installed.clone(),
        at_once: 4,
        tells_quality: true,
    };
    let watch = Watch {
        cancelled: &AtomicBool::new(false),
        time_over: &|| false,
    };
    decide(eyes, &installed, &abilities, &watch)
}

/// The outcome as it stands in `text`: the notes on the first line, then the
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
}

/// `G 12.5 14 60 25.5 Word`
pub(crate) fn word_from(row: &str) -> OcrWord {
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

fn names(folder: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(fixtures().join(folder))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A file of the fixtures. Git may have checked it out with Windows line ends.
fn fixture(name: &str) -> String {
    let text = std::fs::read_to_string(fixtures().join(name));
    text.unwrap_or_default().replace("\r\n", "\n")
}

/// What clipt9n makes of the recorded answers for a page.
fn text_of(name: &str) -> String {
    let words = fixture(&format!("words/{name}.txt"));
    let mut eyes = Recorded {
        page: name,
        rows: words.lines().peekable(),
    };
    let text = written(&read_with(&mut eyes));
    let next = eyes.rows.next();
    assert_eq!(next, None, "{name}: a recorded look wasn't taken");
    text
}

fn is_updating() -> bool {
    std::env::var_os("CLIPT9N_UPDATE_SCREEN_TEXTS").is_some()
}

#[test]
fn recorded_pages_become_the_expected_texts() {
    let mut wrong = Vec::new();
    for name in names("words") {
        let text = text_of(&name);
        let file = format!("text/{name}.txt");
        if is_updating() {
            std::fs::write(fixtures().join(file), text).unwrap();
        } else if fixture(&file) != text {
            wrong.push(format!("--- {name}\n{text}"));
        }
    }
    assert!(wrong.is_empty(), "other texts:\n{}", wrong.join("\n"));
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
pub(crate) fn score(truth: &str, text: &str) -> [f64; 2] {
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
pub(crate) fn truth() -> HashMap<String, String> {
    let file = fixture("truth.txt");
    file.split("=== ")
        .filter_map(|page| page.split_once('\n'))
        .map(|(name, text)| (name.to_string(), text.to_string()))
        .collect()
}

/// A page from which more than one word in twenty is missing or wrong.
const LOSS: f64 = 95.0;

/// `scores.txt` holds a line per picture: the page and its scale, how much is
/// found and how much in order, and after a `#` what is wrong without a note.
#[test]
fn no_page_gets_worse_and_no_loss_is_forgotten() {
    let truth = truth();
    let file = fixture("scores.txt");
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
    let names = names("words");
    for name in &names {
        let text = text_of(name);
        let (notes, text) = text.split_once('\n').unwrap();
        let (page, scale) = name.split_once('@').unwrap();
        let [found, order] = score(&truth[page], text);
        let sum = &mut sums[usize::from(scale == "2")];
        *sum = [sum[0] + found, sum[1] + order];
        let new = format!("{found:.1} {order:.1}");
        let (old, reason) = known.get(name.as_str()).copied().unwrap_or(("0 0", ""));
        if old != new {
            println!("{name}: {old} -> {new}");
        }
        let was: Vec<f64> = old.split(' ').map(|n| n.parse().unwrap()).collect();
        if found + 0.1 < was[0] || order + 0.1 < was[1] {
            wrong.push(format!("{name} is worse: {old} -> {new}"));
        }
        let silent = notes == "[]" && found.min(order) < LOSS;
        if silent && reason.is_empty() {
            wrong.push(format!("{name} loses text without a note: {new}"));
        }
        let reason = if silent { reason } else { "" };
        let separator = if reason.is_empty() { "" } else { " # " };
        writeln!(out, "{name} {new}{separator}{reason}").unwrap();
    }
    for (scale, [found, order]) in ["1x", "2x"].iter().zip(sums) {
        let pages = names.len() as f64 / 2.0;
        println!(
            "{scale}: {:.1} % found, {:.1} % in order",
            found / pages,
            order / pages
        );
    }
    if is_updating() {
        std::fs::write(fixtures().join("scores.txt"), out).unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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
    let pages = names("pages");
    assert_eq!(pages.len(), 94);
    let mut described: Vec<String> = truth().into_keys().collect();
    described.sort();
    assert_eq!(described, pages);
    let mut expected: Vec<String> = pages
        .iter()
        .flat_map(|page| [format!("{page}@1"), format!("{page}@2")])
        .collect();
    expected.sort();
    assert_eq!(names("words"), expected);
    assert_eq!(names("text"), expected);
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
}

/// Pages whose picture is kept too: five for `picture.rs`, and with `chat` five
/// for the text recognisers of macOS and Windows.
const PICTURES: [&str; 9] = [
    "chat", "dialog", "sheet", "darkmail", "board", "paper", "de", "trnews", "jnews",
];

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
        if scale == 1 && PICTURES.contains(&page) {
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
                .save(to.join(format!("pictures/{page}.png")))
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
        let _ = read_with(&mut recorder);
        std::fs::write(to.join(format!("words/{name}.txt")), recorder.out).unwrap();
        println!("{name}");
    }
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

// ----- temporary: what the recognisers of real computers answer -----

/// Raw answers of the engine since the last look.
pub(crate) static RAW: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let n = three
            .iter()
            .chain(&[0, 0])
            .take(3)
            .fold(0u32, |n, b| n << 8 | u32::from(*b));
        for i in 0..4 {
            out.push(if i <= three.len() {
                SIGNS[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

fn render(
    browser: &Path,
    from: &str,
    page: &str,
    scale: usize,
    folder: &Path,
) -> Option<super::Rgb> {
    let html = fixtures().join(format!("{from}/{page}.html"));
    let shot = folder.join(format!("{page}@{scale}.png"));
    let width = if page == "subs" { 820 } else { 900 };
    let url = format!("file://{}", html.display()).replace('\\', "/");
    let mut child = std::process::Command::new(browser)
        .args([
            "--headless",
            "--disable-gpu",
            "--no-sandbox",
            "--hide-scrollbars",
        ])
        .args([
            "--no-first-run",
            "--use-mock-keychain",
            "--disable-extensions",
        ])
        .args([
            "--disable-background-networking",
            "--disable-component-update",
        ])
        .arg("--default-background-color=FFFFFFFF")
        .arg(format!(
            "--user-data-dir={}",
            folder.join(format!("p-{page}{scale}")).display()
        ))
        .arg(format!("--force-device-scale-factor={scale}"))
        .arg(format!("--window-size={width},640"))
        .arg(format!("--screenshot={}", shot.display()))
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    let picture = loop {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if let Ok(picture) = image::open(&shot) {
            break Some(picture.into_rgb8());
        }
        if start.elapsed().as_secs() > 40 {
            break None;
        }
    };
    for _ in 0..20 {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    let picture = picture?;
    Some(super::Rgb {
        w: picture.width() as usize,
        h: picture.height() as usize,
        px: picture.into_raw(),
    })
}

#[test]
#[ignore = "temporary"]
fn zz_boxes() {
    boxes("pages");
}

#[test]
#[ignore = "temporary"]
fn zz_try() {
    if Path::new("/Applications").exists() {
        boxes("pages_try");
    }
}

fn boxes(from: &str) {
    use super::picture::crop;
    use crate::platform::screen::TextEngine;
    let start = std::time::Instant::now();
    let browsers = [
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        "/opt/pw-browsers/chromium",
    ];
    let browser = browsers.iter().map(Path::new).find(|b| b.exists());
    let browser = browser.expect("a browser");
    let folder = tempfile::tempdir().unwrap();
    let only = std::env::var("ZZ_ONLY").unwrap_or_default();
    let jobs: Vec<(String, usize)> = [2, 1]
        .iter()
        .flat_map(|&s| names(from).into_iter().map(move |p| (p, s)))
        .filter(|(p, _)| only.is_empty() || only.split(' ').any(|o| o == p))
        .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let shots = std::sync::Mutex::new(std::collections::BTreeMap::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some((page, scale)) = jobs.get(i) else {
                    return;
                };
                let shot = render(browser, from, page, *scale, folder.path());
                shots.lock().unwrap().insert(i, shot);
            });
        }
    });
    println!("REC # rendered after {:?}", start.elapsed());
    let mut pictures: Vec<(String, usize, super::Grey)> = Vec::new();
    for page in names("pictures").into_iter().filter(|_| from == "pages") {
        let grey = image::open(fixtures().join(format!("pictures/{page}.png")))
            .unwrap()
            .into_luma8();
        let grey = super::Grey {
            w: grey.width() as usize,
            h: grey.height() as usize,
            px: grey.into_raw(),
        };
        pictures.push((format!("fix_{page}@1"), 1, grey));
    }
    for (i, shot) in shots.into_inner().unwrap() {
        let (page, scale) = &jobs[i];
        let Some(shot) = shot else {
            println!("REC # no picture of {page}@{scale}");
            continue;
        };
        let area = dragged(page, *scale, &shot);
        pictures.push((
            format!("{page}@{scale}"),
            *scale,
            crop(&shot, area).unwrap(),
        ));
    }
    let control = super::ReadControl::new(Default::default(), || {});
    let mut engine = TextEngine::find(&control).unwrap();
    engine.end_by(std::time::Instant::now() + std::time::Duration::from_secs(1200));
    use super::Engine as _;
    let installed = engine.installed().unwrap();
    println!("REC # installed {}", installed.join(" "));
    for (name, scale, picture) in pictures {
        if start.elapsed().as_secs() > 1100 {
            println!("REC # out of time before {name}");
            break;
        }
        let abilities = Abilities {
            installed: installed.clone(),
            at_once: engine.at_once(),
            tells_quality: engine.tells_quality(),
        };
        let watch = Watch {
            cancelled: &AtomicBool::new(false),
            time_over: &|| false,
        };
        RAW.lock().unwrap().clear();
        let since = std::time::Instant::now();
        let mut recorder = Recorder {
            eyes: Box::new(super::read::PictureAndEngine::new(
                &picture,
                scale as f32,
                &mut engine,
            )),
            out: String::new(),
        };
        let read = decide(&mut recorder, &strings(&["en", "de"]), &abilities, &watch);
        println!(
            "REC > {name} {} {} {} ms",
            picture.w,
            picture.h,
            since.elapsed().as_millis()
        );
        for row in recorder.out.lines() {
            println!("REC | {row}");
        }
        for row in RAW.lock().unwrap().lines() {
            println!("REC ~ {row}");
        }
        for row in written(&read).lines() {
            println!("REC = {row}");
        }
        let mut png = std::io::Cursor::new(Vec::new());
        image::GrayImage::from_raw(picture.w as u32, picture.h as u32, picture.px.clone())
            .unwrap()
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        for part in base64(png.get_ref()).as_bytes().chunks(6000) {
            println!("REC P {}", std::str::from_utf8(part).unwrap());
        }
    }
    println!("REC # done after {:?}", start.elapsed());
}

/// Temporary: replays the recordings of a real computer.
#[test]
#[ignore = "temporary"]
fn zz_replay() {
    let folder = PathBuf::from(std::env::var_os("ZZ_FOLDER").unwrap());
    let installed = strings(
        &std::fs::read_to_string(folder.join("installed"))
            .unwrap()
            .split_whitespace()
            .collect::<Vec<_>>(),
    );
    let mac = folder.join("mac").exists();
    std::fs::create_dir_all(folder.join("new")).unwrap();
    for entry in std::fs::read_dir(folder.join("words")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let words = std::fs::read_to_string(&path).unwrap();
        let mut eyes = Recorded {
            page: &name,
            rows: words.lines().peekable(),
        };
        let abilities = Abilities {
            installed: installed.clone(),
            at_once: if mac { usize::MAX } else { 1 },
            tells_quality: mac,
        };
        let watch = Watch {
            cancelled: &AtomicBool::new(false),
            time_over: &|| false,
        };
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decide(&mut eyes, &strings(&["en", "de"]), &abilities, &watch)
        }));
        let text = read.map_or("[other looks]\n".into(), |read| written(&read));
        std::fs::write(folder.join(format!("new/{name}.txt")), text).unwrap();
    }
}

/// Temporary: what Tesseract reads in the pictures of `ZZ_FOLDER/png`.
#[test]
#[ignore = "temporary"]
fn zz_tesseract() {
    use crate::platform::screen::TextEngine;
    let folder = PathBuf::from(std::env::var_os("ZZ_FOLDER").unwrap());
    std::fs::create_dir_all(folder.join("tess")).unwrap();
    for entry in std::fs::read_dir(folder.join("png")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let scale: f32 = name.split_once('@').unwrap().1.parse().unwrap();
        let grey = image::open(&path).unwrap().into_luma8();
        let grey = super::Grey {
            w: grey.width() as usize,
            h: grey.height() as usize,
            px: grey.into_raw(),
        };
        let control = super::ReadControl::new(Default::default(), || {});
        let mut engine = TextEngine::find(&control).unwrap();
        engine.end_by(std::time::Instant::now() + std::time::Duration::from_secs(600));
        let mut recorder = Recorder {
            eyes: Box::new(super::read::PictureAndEngine::new(
                &grey,
                scale,
                &mut engine,
            )),
            out: String::new(),
        };
        let _ = read_with(&mut recorder);
        std::fs::write(folder.join(format!("tess/{name}.txt")), recorder.out).unwrap();
    }
}

#[test]
#[ignore = "temporary"]
fn zz_unread() {
    let folder = PathBuf::from(std::env::var_os("ZZ_FOLDER").unwrap());
    for entry in std::fs::read_dir(folder.join("png")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let scale: f32 = name.split_once('@').unwrap().1.parse().unwrap();
        let grey = image::open(&path).unwrap().into_luma8();
        let grey = super::Grey {
            w: grey.width() as usize,
            h: grey.height() as usize,
            px: grey.into_raw(),
        };
        let contrast = super::picture::Contrast::new(&grey, scale);
        let words = std::fs::read_to_string(folder.join(format!("words/{name}.txt"))).unwrap();
        let lines: Vec<OcrLine> = words
            .lines()
            .skip(1)
            .take_while(|r| !r.starts_with("look") && !r.starts_with("unread"))
            .filter(|r| *r != "whole" && *r != "nothing to look at")
            .map(|r| OcrLine {
                words: vec![word_from(r)],
                whole: true,
            })
            .collect();
        let was: Vec<&str> = words.lines().filter(|r| r.starts_with("unread")).collect();
        println!("X {name} {} was {was:?}", contrast.unread(&lines));
    }
}
