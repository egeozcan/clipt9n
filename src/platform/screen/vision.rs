//! What `screencapture` and Vision say, apart from asking them.

use crate::screen_text::{languages, OcrLine, OcrWord, Quality, Rect, ScreenTextError};

/// Height in pixels below which text is not looked for. Vision's own limit is
/// a share of the picture's height that would leave out normal text in a tall
/// area.
const SMALLEST_TEXT: f32 = 8.0;

/// The limit as a share of the height of the picture.
pub(super) fn smallest_text(picture_height: usize) -> f32 {
    (SMALLEST_TEXT / picture_height.max(1) as f32).min(1.0)
}

/// One line of text as Vision found it. The box is a share of the picture, its
/// origin at the bottom left.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Found {
    pub text: String,
    pub confidence: f32,
    pub left: f64,
    pub bottom: f64,
    pub width: f64,
    pub height: f64,
}

pub(super) fn line_from(found: Found, w: usize, h: usize) -> Option<OcrLine> {
    let text = found.text.trim();
    if text.is_empty() {
        return None;
    }
    let (w, h) = (w as f64, h as f64);
    let rect = Rect {
        l: (found.left * w) as f32,
        t: ((1.0 - found.bottom - found.height) * h) as f32,
        r: ((found.left + found.width) * w) as f32,
        b: ((1.0 - found.bottom) * h) as f32,
    };
    Some(OcrLine {
        words: vec![OcrWord {
            text: text.to_string(),
            rect,
            // It comes in steps of 0.3, 0.5 and 1.0, and 0.5 is usual for
            // short texts that are right.
            quality: if found.confidence < 0.5 {
                Quality::Doubtful
            } else {
                Quality::Good
            },
        }],
        whole: true,
    })
}

/// ISO 639-1 codes of tags such as `en-US` and `zh-Hans`.
pub(super) fn codes_of(tags: &[String]) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    for code in tags.iter().filter_map(|tag| languages::from_tag(tag)) {
        if !codes.iter().any(|c| c == code) {
            codes.push(code.to_string());
        }
    }
    codes
}

/// The tags for these codes, in the order of the codes. A language can have
/// several: both ways to write Chinese.
pub(super) fn tags_for(codes: &[String], supported: &[String]) -> Vec<String> {
    let mut tags = Vec::new();
    for code in codes {
        let of_code = |tag: &&String| languages::from_tag(tag) == Some(code.as_str());
        tags.extend(supported.iter().filter(of_code).cloned());
    }
    tags
}

/// `screencapture` writes a file or it doesn't. Its exit code differs between
/// versions of macOS and says nothing more.
pub(super) fn what_it_wrote(
    picture: Option<Vec<u8>>,
    stderr: &str,
) -> Result<Vec<u8>, ScreenTextError> {
    match picture {
        Some(picture) if !picture.is_empty() => Ok(picture),
        _ if stderr.contains("could not create image") => Err(ScreenTextError::NoAccess),
        _ => Err(ScreenTextError::Cancelled),
    }
}

/// Pixels per point of the display a picture was taken on: `screencapture`
/// writes 72 pixels per inch for each. That display can be another one than
/// that of our own window. `None` if the picture says something else.
pub(super) fn scale_of(png: &[u8]) -> Option<f32> {
    const SIGNATURE: usize = 8;
    const INCHES_PER_METRE: f64 = 39.370_08;
    let number = |bytes: &[u8]| Some(u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?));
    let mut rest = png.get(SIGNATURE..)?;
    loop {
        // A chunk is its length, its name, the data and a checksum.
        let end = (number(rest)? as usize).checked_add(8)?;
        let data = rest.get(8..end)?;
        match &rest[4..8] {
            b"pHYs" => {
                let scale = f64::from(number(data)?) / INCHES_PER_METRE / 72.0;
                let whole = scale.round();
                let plausible = (1.0..=4.0).contains(&whole) && (scale - whole).abs() < 0.02;
                // The last byte says that the unit is the metre.
                return (plausible && data.get(8) == Some(&1)).then_some(whole as f32);
            }
            b"IDAT" => return None,
            _ => rest = rest.get(end.checked_add(4)?..)?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(tags: &[&str]) -> Vec<String> {
        tags.iter().map(ToString::to_string).collect()
    }

    /// Of the kind that macOS lists, with one tag that nobody knows.
    const SUPPORTED: [&str; 9] = [
        "en-US", "fr-FR", "de-DE", "zh-Hans", "zh-Hant", "yue-Hans", "ja-JP", "ars-SA", "nb-NO",
    ];

    #[test]
    fn tags_become_languages_and_back() {
        let supported = strings(&SUPPORTED);
        assert_eq!(codes_of(&supported), ["en", "fr", "de", "zh", "ja", "no"]);
        assert_eq!(
            tags_for(&strings(&["de", "zh", "tr", "en"]), &supported),
            ["de-DE", "zh-Hans", "zh-Hant", "yue-Hans", "en-US"]
        );
        assert!(tags_for(&[], &supported).is_empty());

        // As the engine sorts them for a user in Hong Kong.
        let mut supported = supported;
        languages::put_users_chinese_first(&mut supported, &strings(&["en-HK", "zh-Hant-HK"]));
        assert_eq!(
            tags_for(&strings(&["zh", "de"]), &supported),
            ["zh-Hant", "zh-Hans", "yue-Hans", "de-DE"]
        );
    }

    #[test]
    fn boxes_are_turned_upside_down() {
        let found = Found {
            text: " A line of text ".into(),
            confidence: 0.5,
            left: 0.1,
            bottom: 0.7,
            width: 0.5,
            height: 0.1,
        };
        let line = line_from(found.clone(), 200, 100).unwrap();
        assert!(line.whole);
        let word = &line.words[0];
        assert_eq!(word.text, "A line of text");
        assert_eq!(word.quality, Quality::Good);
        let Rect { l, t, r, b } = word.rect;
        for (is, expected) in [(l, 20.0), (t, 20.0), (r, 120.0), (b, 30.0)] {
            assert!((is - expected).abs() < 0.01, "{:?}", word.rect);
        }

        let unsure = Found {
            confidence: 0.3,
            ..found.clone()
        };
        let unsure = line_from(unsure, 200, 100).unwrap();
        assert_eq!(unsure.words[0].quality, Quality::Doubtful);
        let blank = Found {
            text: "  ".into(),
            ..found
        };
        assert_eq!(line_from(blank, 200, 100), None);
    }

    #[test]
    fn small_text_is_looked_for_in_a_tall_area() {
        assert_eq!(smallest_text(1000), 0.008);
        assert_eq!(smallest_text(4), 1.0);
        assert_eq!(smallest_text(0), 1.0);
    }

    #[test]
    fn a_file_is_success_and_none_is_cancelled() {
        let refused = "could not create image from rect\n";
        assert_eq!(what_it_wrote(Some(vec![1]), refused), Ok(vec![1]));
        for nothing in [None, Some(Vec::new())] {
            let said = |stderr| what_it_wrote(nothing.clone(), stderr);
            assert_eq!(said(refused), Err(ScreenTextError::NoAccess));
            assert_eq!(said(""), Err(ScreenTextError::Cancelled));
        }
    }

    fn png(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        for (name, data) in chunks {
            png.extend((data.len() as u32).to_be_bytes());
            png.extend(*name);
            png.extend(*data);
            png.extend([0; 4]);
        }
        png
    }

    #[test]
    fn the_picture_knows_the_scale_of_its_display() {
        let with = |per_metre: u32, unit: u8| {
            let mut data = [per_metre.to_be_bytes(), per_metre.to_be_bytes()].concat();
            data.push(unit);
            scale_of(&png(&[(b"IHDR", &[0; 13]), (b"pHYs", &data)]))
        };
        assert_eq!(with(2835, 1), Some(1.0));
        assert_eq!(with(5669, 1), Some(2.0));
        assert_eq!(with(3780, 1), None, "96 pixels per inch are no whole scale");
        assert_eq!(with(5669, 0), None);
        assert_eq!(with(0, 1), None);

        assert_eq!(scale_of(&png(&[(b"IDAT", &[1, 2])])), None);
        assert_eq!(scale_of(&png(&[(b"pHYs", &[0])])), None);
        assert_eq!(scale_of(b""), None);
        let mut endless = png(&[]);
        endless.extend([0xff; 12]);
        assert_eq!(scale_of(&endless), None);
    }
}
