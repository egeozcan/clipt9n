//! Finds stored sentences that resemble one, by the short pieces that both
//! have in common.

use std::collections::HashMap;

use crate::scan::is_cjk;
use crate::split::weight;

use super::words::plain;

/// Below it two sentences have nothing to do with each other, as far as
/// tried: variants of a sentence have 0.55 to 0.95, unrelated ones up to
/// 0.29.
const THRESHOLD: f32 = 0.60;

/// Below this weight a few letters make a different sentence: "Save it",
/// "Save as". Only the same one counts.
const SHORT: usize = 24;

/// The stored sentences by their pieces.
#[derive(Default)]
pub struct Index {
    /// Unused places have no id.
    slots: Vec<Slot>,
    free: Vec<usize>,
    places: HashMap<i64, usize>,
    /// For each piece, who has it and how often.
    pieces: HashMap<u64, Vec<(u32, u32)>>,
    /// Short sentences, word for word.
    short: HashMap<String, Vec<i64>>,
}

#[derive(Default)]
struct Slot {
    id: Option<i64>,
    text: Text,
}

/// A sentence as it is compared.
#[derive(Default)]
struct Text {
    /// Set if the sentence is short. Then it has no pieces.
    short: Option<String>,
    /// Each piece once, with how often it occurs.
    pieces: Vec<(u64, u32)>,
    count: u32,
}

impl Index {
    /// Adds a sentence, in place of the one with the same id.
    pub fn add(&mut self, id: i64, text: &str) {
        self.remove(id);
        let text = Text::read(text);
        if let Some(short) = &text.short {
            self.short.entry(short.clone()).or_default().push(id);
        }
        let place = self.free.pop().unwrap_or(self.slots.len());
        for (piece, count) in &text.pieces {
            self.pieces
                .entry(*piece)
                .or_default()
                .push((place as u32, *count));
        }
        let slot = Slot { id: Some(id), text };
        if place == self.slots.len() {
            self.slots.push(slot);
        } else {
            self.slots[place] = slot;
        }
        self.places.insert(id, place);
    }

    /// Nothing happens if there is no such id.
    pub fn remove(&mut self, id: i64) {
        let Some(place) = self.places.remove(&id) else {
            return;
        };
        let text = std::mem::take(&mut self.slots[place]).text;
        self.free.push(place);
        for (piece, _) in &text.pieces {
            if let Some(having) = self.pieces.get_mut(piece) {
                having.retain(|(other, _)| *other as usize != place);
                if having.is_empty() {
                    self.pieces.remove(piece);
                }
            }
        }
        if let Some(short) = &text.short {
            if let Some(ids) = self.short.get_mut(short) {
                ids.retain(|other| *other != id);
                if ids.is_empty() {
                    self.short.remove(short);
                }
            }
        }
    }

    /// The sentences that resemble `text`, the most similar first, then the
    /// newest, with their similarity up to 1.0. Whether they say the
    /// opposite is not looked at.
    pub fn find(&self, text: &str) -> Vec<(i64, f32)> {
        let text = Text::read(text);
        let mut found: Vec<(i64, f32)> = match &text.short {
            Some(short) => {
                let ids = self.short.get(short).into_iter().flatten();
                ids.map(|id| (*id, 1.0)).collect()
            }
            None => self.resembling(&text),
        };
        found.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then(b.0.cmp(&a.0)));
        found
    }

    fn resembling(&self, text: &Text) -> Vec<(i64, f32)> {
        let mut shared = vec![0_u32; self.slots.len()];
        for (piece, count) in &text.pieces {
            for (place, other) in self.pieces.get(piece).into_iter().flatten() {
                shared[*place as usize] += count.min(other);
            }
        }
        let slots = self.slots.iter().zip(shared);
        let similar = slots.filter_map(|(slot, shared)| {
            let similarity = 2.0 * shared as f32 / (text.count + slot.text.count).max(1) as f32;
            Some((slot.id?, similarity)).filter(|(_, similarity)| *similarity >= THRESHOLD)
        });
        similar.collect()
    }
}

impl Text {
    fn read(text: &str) -> Self {
        // Without signs, and one space between two words. Digits are all
        // the same: other orders have other numbers.
        let is_short = weight(text) < SHORT;
        let mut letters = vec![' '];
        for c in plain(text).chars().flat_map(char::to_lowercase) {
            if c.is_ascii_digit() && !is_short {
                letters.push('0');
            } else if c.is_alphanumeric() || is_mark(c) {
                letters.push(c);
            } else if letters.last() != Some(&' ') {
                letters.push(' ');
            }
        }
        if letters.last() != Some(&' ') {
            letters.push(' ');
        }
        // Signs resemble nothing, nor does one letter.
        if letters.iter().filter(|c| c.is_alphanumeric()).count() < 2 {
            return Self::default();
        }
        if is_short {
            return Self {
                short: Some(letters.into_iter().collect()),
                ..Self::default()
            };
        }

        let blocks = letters.iter().filter(|c| is_cjk(**c)).count();
        let others = letters.iter().filter(|c| **c != ' ').count() - blocks;
        let length = if blocks > others {
            letters.retain(|c| *c != ' ');
            2
        } else {
            3
        };
        let piece = |chars: &[char]| chars.iter().fold(0, |piece, c| piece << 21 | u64::from(*c));
        let mut all: Vec<u64> = letters.windows(length).map(piece).collect();
        all.sort_unstable();
        let mut pieces: Vec<(u64, u32)> = Vec::new();
        for piece in &all {
            match pieces.last_mut() {
                Some((last, count)) if last == piece => *count += 1,
                _ => pieces.push((*piece, 1)),
            }
        }
        Self {
            short: None,
            pieces,
            count: all.len() as u32,
        }
    }
}

/// A vowel sign or an accent, which belongs to the letter before it.
fn is_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{591}'..='\u{5c7}' | '\u{64b}'..='\u{65f}' | '\u{900}'..='\u{dff}' | '\u{e31}'..='\u{e4e}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::corpus;

    fn similarity(a: &str, b: &str) -> Option<f32> {
        let mut index = Index::default();
        index.add(7, a);
        let found = index.find(b);
        found.first().map(|(id, similarity)| {
            assert_eq!(*id, 7);
            *similarity
        })
    }

    #[test]
    fn variants_are_found_and_other_sentences_not() {
        let tables = corpus::pairs(include_str!("../../tests/corpora/memory/similar.toml"));
        for (table, found) in [
            ("resembling", true),
            ("missed", false),
            ("different", false),
            ("frames", true),
        ] {
            for (language, [a, b]) in &tables[table] {
                let similarity = similarity(a, b);
                assert_eq!(
                    similarity.is_some(),
                    found,
                    "[{table}] {language}: {a} | {b} {similarity:?}"
                );
                assert_eq!(super::tests::similarity(b, a), similarity);
            }
        }
        assert!(tables["missed"].len() * 5 <= tables["resembling"].len());
    }

    #[test]
    fn numbers_capitals_and_signs_make_no_difference() {
        let (a, b) = (
            "Your order 48213 has shipped.",
            "your ORDER 51990 has shipped!",
        );
        assert_eq!(similarity(a, b), Some(1.0));
        assert_eq!(
            similarity(
                "ご注文48213は発送済みです。",
                "ご注文５１９９０は 発送済みです"
            ),
            Some(1.0)
        );
    }

    #[test]
    fn a_short_sentence_is_found_only_by_the_same_words() {
        assert_eq!(similarity("Save the file", "save the file."), Some(1.0));
        assert_eq!(similarity("Save the file", "Save the files"), None);
        assert_eq!(similarity("Room 12 is free", "Room 14 is free"), None);
        assert_eq!(similarity("保存文件", "保存文档"), None);
        // A short and a long one with the same beginning.
        assert_eq!(similarity("Save the file", "Save the file as a copy"), None);
    }

    #[test]
    fn the_most_similar_comes_first_then_the_newest() {
        let mut index = Index::default();
        index.add(1, "The meeting has been moved to Thursday at 14:00.");
        index.add(2, "The call has been moved to Thursday at 14:00.");
        index.add(3, "The meeting has been moved to Thursday at 9:30.");
        index.add(4, "The printer is on the second floor of the building.");
        let found = index.find("The meeting has been moved to Thursday at 14:00.");
        let ids: Vec<i64> = found.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [1, 3, 2]);
        index.add(5, "The meeting has been moved to Thursday at 14:00.");
        assert_eq!(
            index.find("The meeting has been moved to Thursday at 14:00.")[0].0,
            5
        );
    }

    #[test]
    fn an_id_has_one_sentence_and_a_removed_one_none() {
        let long = "Please send the signed contract by Friday.";
        let mut index = Index::default();
        for text in [long, "Save it"] {
            index.remove(1);
            assert!(index.find(text).is_empty());
            index.add(1, text);
            index.add(2, text);
            assert_eq!(index.find(text).len(), 2);
            index.add(1, "Something quite different is written here now.");
            assert_eq!(index.find(text), [(2, 1.0)]);
            index.remove(1);
            index.remove(2);
            assert!(index.find(text).is_empty());
        }
        assert!(index.pieces.is_empty() && index.short.is_empty() && index.places.is_empty());
        // Their places are used again.
        assert_eq!(index.slots.len(), 2);
    }

    #[test]
    fn odd_texts_are_added_found_and_removed() {
        let mut index = Index::default();
        for (id, text) in (0_i64..).zip(corpus::odd_texts()) {
            index.add(id, &text);
            let is_found = index.find(&text).iter().any(|(found, _)| *found == id);
            let letters = plain(&text).chars().filter(|c| c.is_alphanumeric()).count();
            assert_eq!(is_found, letters > 1, "{text:?}");
            index.remove(id);
        }
        assert!(index.pieces.is_empty() && index.short.is_empty());
    }
}
