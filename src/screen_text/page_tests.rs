//! Whole pages, read from the recorded answers of Tesseract.
//!
//! `tests/fixtures/screen/pages` holds the pages, `words` what Tesseract
//! answered to every look at their pictures, `text` what comes out. The known
//! mistakes are in the expected texts too, so that every change is seen.
//! `scripts/record-screen-fixtures.sh` makes `words` and `text` again.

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
        while self.rows.next_if_eq(&"line").is_some() {
            let mut words = Vec::new();
            while let Some(row) = self
                .rows
                .next_if(|r| r.starts_with(|c: char| "GDB".contains(c)))
            {
                words.push(word_from(row));
            }
            lines.push(OcrLine {
                words,
                whole: false,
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
            _ => Quality::Bad,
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

#[test]
fn recorded_pages_become_the_expected_texts() {
    let mut wrong = Vec::new();
    for name in names("words") {
        let words = std::fs::read_to_string(fixtures().join(format!("words/{name}.txt"))).unwrap();
        // Git may have checked the file out with Windows line ends.
        let expected = std::fs::read_to_string(fixtures().join(format!("text/{name}.txt")))
            .map(|text| text.replace("\r\n", "\n"));
        let mut eyes = Recorded {
            page: &name,
            rows: words.lines().peekable(),
        };
        let text = written(&read_with(&mut eyes));
        assert_eq!(
            eyes.rows.next(),
            None,
            "{name}: a recorded look wasn't taken"
        );
        if expected.as_deref().ok() != Some(text.as_str()) {
            wrong.push(format!("--- {name}\n{text}"));
        }
    }
    assert!(wrong.is_empty(), "other texts:\n{}", wrong.join("\n"));
}

#[test]
fn every_page_is_recorded_at_both_scales() {
    let pages = names("pages");
    assert_eq!(pages.len(), 69);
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
            self.out.push_str("line\n");
            for OcrWord {
                text,
                rect: Rect { l, t, r, b },
                quality,
            } in &line.words
            {
                let quality = match quality {
                    Quality::Good => 'G',
                    Quality::Doubtful => 'D',
                    Quality::Bad | Quality::Unknown => 'B',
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
        let text = written(&read_with(&mut recorder));
        std::fs::write(to.join(format!("words/{name}.txt")), recorder.out).unwrap();
        std::fs::write(to.join(format!("text/{name}.txt")), text).unwrap();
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
