//! Whole pages, read from the recorded answers of Tesseract.
//!
//! `tests/fixtures/screen/pages` holds the pages, `words` what Tesseract
//! answered to every look at their pictures, `text` what comes out. The known
//! mistakes are in the expected texts too, so that every change is seen.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::read::{decide, Abilities, Eyes, Look, Watch};
use super::{OcrLine, OcrWord, Quality, Rect, ScreenText, ScreenTextError};

/// The languages of the computer that recorded the pages.
const INSTALLED: [&str; 4] = ["en", "de", "tr", "ja"];

fn fixtures() -> PathBuf {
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
