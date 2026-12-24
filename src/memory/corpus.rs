//! What the tests of the memory share: the files with example texts and
//! texts nobody expects.

use std::collections::BTreeMap;

/// The tables of a file whose tables hold lists of texts by language.
pub(super) fn texts(file: &str) -> BTreeMap<String, Vec<String>> {
    let tables: BTreeMap<String, BTreeMap<String, Vec<String>>> = toml::from_str(file).unwrap();
    let flat = |texts: BTreeMap<String, Vec<String>>| texts.into_values().flatten().collect();
    tables
        .into_iter()
        .map(|(name, texts)| (name, flat(texts)))
        .collect()
}

/// The same for a file with pairs of texts, with the language of each pair.
pub(super) fn pairs(file: &str) -> BTreeMap<String, Vec<(String, [String; 2])>> {
    let tables: BTreeMap<String, BTreeMap<String, Vec<[String; 2]>>> =
        toml::from_str(file).unwrap();
    let flat = |pairs: BTreeMap<String, Vec<[String; 2]>>| {
        let named = pairs.into_iter().flat_map(|(language, pairs)| {
            let named = move |pair| (language.clone(), pair);
            pairs.into_iter().map(named)
        });
        named.collect()
    };
    tables
        .into_iter()
        .map(|(name, pairs)| (name, flat(pairs)))
        .collect()
}

/// Texts that break rules which count bytes, or expect a letter.
pub(super) fn odd_texts() -> Vec<String> {
    let pieces = [
        "",
        " ",
        "\n",
        "\r\n",
        "\t",
        ".",
        "。",
        "...",
        "\u{0}",
        "\u{feff}",
        "\u{200b}",
        "\u{301}",
        "\u{3099}",
        "é",
        "e\u{301}",
        "İ",
        "ı",
        "ß",
        "Ω",
        "👩‍👩‍👧",
        "🇹🇷",
        "漢",
        "か\u{3099}",
        "ﾊﾟ",
        "한",
        "ห้",
        "ا",
        "שָׁ",
        "٤",
        "४",
        "0",
        "12",
        "4471",
        "=",
        ":",
        "：",
        "@",
        "://",
        "-",
        "_",
        "|",
        "\"",
        "'",
        "’",
        "code",
        "not",
        "değil",
        "不",
        "ない",
        "ma",
        "Dr.",
        "a",
        "A",
        "1.",
        "PIN",
        "password",
    ];
    let mut odd: Vec<String> = pieces.iter().map(|piece| piece.to_string()).collect();
    for first in pieces {
        odd.extend(pieces.iter().map(|second| format!("{first}{second}")));
        odd.push(first.repeat(70));
    }
    // A fixed row of numbers that looks random.
    let mut seed = 1_u64;
    for length in 3..400 {
        let mut text = String::new();
        for _ in 0..length % 40 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            text.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
        }
        odd.push(text);
    }
    odd
}
