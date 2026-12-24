//! For the tests that ask the text recogniser of the system: the pictures of
//! the test pages and how close the answer comes to their text.

use crate::screen_text::page_tests::fixtures;

/// How much two texts have in common, from 0 to 1. Only letters and digits
/// count, and their order does: two columns read across are not alike.
pub(super) fn alike(one: &str, other: &str) -> f32 {
    let letters =
        |text: &str| -> Vec<char> { text.chars().filter(|c| c.is_alphanumeric()).collect() };
    let (one, other) = (letters(one), letters(other));
    // Length of the longest common subsequence, row by row.
    let mut row = vec![0usize; other.len() + 1];
    for a in &one {
        let mut diagonal = 0;
        for (i, b) in other.iter().enumerate() {
            let above = row[i + 1];
            row[i + 1] = if a == b {
                diagonal + 1
            } else {
                above.max(row[i])
            };
            diagonal = above;
        }
    }
    let both = (one.len() + other.len()).max(1);
    2.0 * row[other.len()] as f32 / both as f32
}

/// The expected text of a page, without the line of notes.
pub(super) fn expected(page: &str) -> String {
    let file = fixtures().join(format!("text/{page}@1.txt"));
    let text = std::fs::read_to_string(file).unwrap();
    text.split_once('\n').unwrap().1.to_string()
}

#[cfg(any(target_os = "macos", windows))]
mod asking {
    use super::fixtures;
    use crate::screen_text::read::{read, Watch};
    use crate::screen_text::{Engine, Grey, ScreenText, ScreenTextError};

    fn picture(page: &str) -> Grey {
        let file = fixtures().join(format!("pictures/{page}.png"));
        let picture = image::open(file).unwrap().into_luma8();
        Grey {
            w: picture.width() as usize,
            h: picture.height() as usize,
            px: picture.into_raw(),
        }
    }

    /// Everything that happens after the user has dragged.
    pub fn read_picture(
        page: &str,
        preferred: &[&str],
        engine: &mut dyn Engine,
    ) -> Result<ScreenText, ScreenTextError> {
        let preferred: Vec<String> = preferred.iter().map(ToString::to_string).collect();
        let watch = Watch {
            cancelled: &Default::default(),
            time_over: &|| false,
        };
        read(&picture(page), 1.0, &preferred, engine, &watch)
    }

    /// How boxes around whole lines relate to the size of the font: their
    /// height, and how far they reach below the line the letters stand on.
    /// The middle values of the page, for the constants in `layout.rs`.
    #[cfg(target_os = "macos")]
    pub fn line_boxes(page: &str, font_size: f32, engine: &mut dyn Engine) -> Option<(f32, f32)> {
        use crate::screen_text::page_tests::word_from;
        let record = fixtures().join(format!("words/{page}@1.txt"));
        let record = std::fs::read_to_string(record).unwrap();
        let words: Vec<crate::screen_text::OcrWord> = record
            .lines()
            .filter(|row| row.starts_with(['G', 'D', 'B']))
            .map(word_from)
            // Those without letters or signs that reach below the line.
            .filter(|word| {
                word.text
                    .chars()
                    .all(|c| "abcdehiklmnorstuvwxz".contains(c))
            })
            .collect();
        let languages = engine.installed().ok()?;
        let lines = engine.recognise(&picture(page), &languages).ok()?;
        let (mut heights, mut below) = (Vec::new(), Vec::new());
        for line in lines.iter().filter_map(|line| line.words.first()) {
            let (area, middle) = (line.rect, |a: f32, b: f32| (a + b) / 2.0);
            heights.push((area.b - area.t) / font_size);
            below.extend(words.iter().filter_map(|word| {
                let (x, y) = (
                    middle(word.rect.l, word.rect.r),
                    middle(word.rect.t, word.rect.b),
                );
                let inside = (area.l..area.r).contains(&x) && (area.t..area.b).contains(&y);
                inside.then_some((area.b - word.rect.b) / font_size)
            }));
        }
        let median = |mut values: Vec<f32>| {
            values.sort_by(f32::total_cmp);
            values.get(values.len() / 2).copied()
        };
        Some((median(heights)?, median(below)?))
    }
}
#[cfg(any(target_os = "macos", windows))]
pub(super) use asking::*;

#[test]
fn texts_are_alike_when_the_letters_come_in_the_same_order() {
    assert_eq!(alike("One, two!", "One\ntwo"), 1.0);
    assert_eq!(alike("", "words"), 0.0);
    assert!((alike("abcdefghij", "abcdefghix") - 0.9).abs() < 0.001);

    let text = expected("paper");
    assert_eq!(alike(&text, &text), 1.0);
    // The columns read across: every word is there.
    let words: Vec<&str> = text.split_whitespace().collect();
    let (left, right) = words.split_at(words.len() / 2);
    let across: Vec<String> = left
        .chunks(6)
        .zip(right.chunks(6))
        .map(|(l, r)| format!("{} {}", l.join(" "), r.join(" ")))
        .collect();
    assert!(alike(&text, &across.join("\n")) < 0.8);
}
