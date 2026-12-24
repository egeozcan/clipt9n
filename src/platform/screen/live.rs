//! For the tests that ask the text recogniser of the system: the pictures of
//! the test pages and how close the answer comes to their text.

use crate::screen_text::page_tests::fixtures;

/// How much two texts have in common, from 0 to 1. Only letters and digits
/// count, and their order does: two columns read across are not alike.
pub(super) fn alike(one: &str, other: &str) -> f32 {
    let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).collect();
    in_common(letters(one), letters(other))
}

/// The same with every space, line break and sign.
pub(super) fn alike_to_the_sign(one: &str, other: &str) -> f32 {
    in_common(one.trim().chars().collect(), other.trim().chars().collect())
}

fn in_common(one: Vec<char>, other: Vec<char>) -> f32 {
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

/// The expected text of a page, without the line of notes. `name` may end in
/// `@2`.
pub(super) fn expected(name: &str) -> String {
    let page = name.split('@').next().unwrap_or_default();
    let file = fixtures().join(format!("text/{page}@1.txt"));
    let text = std::fs::read_to_string(file).unwrap();
    text.split_once('\n').unwrap().1.to_string()
}

#[cfg(any(target_os = "macos", windows))]
mod asking {
    use super::fixtures;
    use crate::screen_text::read::{read, Watch};
    use crate::screen_text::{Engine, Grey, ScreenText, ScreenTextError};

    /// `name` is a page, followed by `@2` for its picture at 2x.
    fn picture(name: &str) -> Grey {
        let file = fixtures().join(format!("pictures/{name}.png"));
        let picture = image::open(file).unwrap().into_luma8();
        Grey {
            w: picture.width() as usize,
            h: picture.height() as usize,
            px: picture.into_raw(),
        }
    }

    /// Everything that happens after the user has dragged.
    pub fn read_picture(
        name: &str,
        preferred: &[&str],
        engine: &mut dyn Engine,
    ) -> Result<ScreenText, ScreenTextError> {
        let preferred: Vec<String> = preferred.iter().map(ToString::to_string).collect();
        let watch = Watch {
            cancelled: &Default::default(),
            time_over: &|| false,
        };
        let scale = if name.ends_with("@2") { 2.0 } else { 1.0 };
        read(&picture(name), scale, &preferred, engine, &watch)
    }
}
#[cfg(any(target_os = "macos", windows))]
pub(super) use asking::*;

#[test]
fn texts_are_alike_when_the_letters_come_in_the_same_order() {
    assert_eq!(alike("One, two!", "One\ntwo"), 1.0);
    assert_eq!(alike("", "words"), 0.0);
    assert!((alike("abcdefghij", "abcdefghix") - 0.9).abs() < 0.001);
    assert_eq!(alike_to_the_sign("one two", "one two\n"), 1.0);
    assert!((alike_to_the_sign("a b c d ef", "a\nb c d ef") - 0.9).abs() < 0.001);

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
