//! Tells whether a reply took something from an example that the text
//! doesn't say: another customer's name, last month's date, "confirmed" for
//! "contradicted".
//!
//! No rule knows whether a translation is right. These look for what is left
//! of the example, so they hold back some good replies too. That costs a
//! second request without examples, nothing else.

use crate::diff::{diff, Change};

use super::learn::{days, names, numbers, spring_months};
use super::segment::{pairs, parts};
use super::similar::Index;
use super::suggest_words::{BREAKS, ENDS, FUNCTION, STOP};
use super::words::{each, is_block, plain, push_words};
use super::Example;

/// Whether `reply`, the translation of `source`, may owe something to one of
/// the `examples` that went along. Both texts may be long.
pub fn is_suspicious(source: &str, reply: &str, examples: &[Example]) -> bool {
    if examples.is_empty() {
        return false;
    }
    let pairs = pairs(source, reply);
    examples.iter().any(|example| {
        let mut index = Index::default();
        index.add(0, &example.source);
        has_brought_a_detail(example, source, reply)
            || pairs.iter().any(|(source, reply)| {
                // Several, if the sentences of a line can't be told apart.
                let mut sources = parts(source);
                sources.retain(|part| !index.find(part).is_empty());
                !sources.is_empty()
                    && (has_brought_a_detail(example, source, reply)
                        || is_closer(example, &sources, &parts(reply))
                        || has_kept_the_words(example, &sources, &parts(reply)))
            })
    })
}

// ===================================================================
// Names, numbers, days
// ===================================================================

/// Whether the reply has a name, number, weekday or month that both sides
/// of the example have, and the source doesn't.
fn has_brought_a_detail(example: &Example, source: &str, reply: &str) -> bool {
    let brings = |read: fn(&str) -> Vec<String>| {
        let given = read(&example.source);
        let mut shared = read(&example.target);
        shared.retain(|detail| given.contains(detail));
        !shared.is_empty() && {
            let (there, here) = (read(reply), read(source));
            shared
                .iter()
                .any(|detail| there.contains(detail) && !here.contains(detail))
        }
    };
    brings(numbers)
        || brings(days)
        || brings(spring_months)
        || has_brought_a_name(example, source, reply)
}

/// A word with a capital that is the same in both languages is a name, even
/// if some are none: "Information". In the text it counts in any case.
fn has_brought_a_name(example: &Example, source: &str, reply: &str) -> bool {
    let names = |text: &str| -> Vec<String> {
        let names = names(text).into_iter().map(|name| words(name).concat());
        names.filter(|name| name.chars().count() >= 3).collect()
    };
    let given = names(&example.source);
    let mut shared = names(&example.target);
    shared.retain(|name| given.iter().any(|other| is_same_name(name, other)));
    let has = |words: &[String], name: &str| words.iter().any(|word| is_same_name(word, name));
    !shared.is_empty() && {
        let (there, here) = (words(reply), words(source));
        shared
            .iter()
            .any(|name| has(&there, name) && !has(&here, name))
    }
}

/// "Keller" and "Kellers" are.
fn is_same_name(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    long.strip_prefix(short).is_some_and(|rest| {
        rest.is_empty() || short.chars().count() >= 4 && rest.chars().count() <= 2
    })
}

// ===================================================================
// The wording
// ===================================================================

/// Whether the reply is closer to the example's result than the source is to
/// the example's source, so that something else in the source is not in the
/// reply. If the reply is the same as the example's result, it is.
fn is_closer(example: &Example, sources: &[&str], replies: &[&str]) -> bool {
    let nearest = |example: &str, texts: &[&str]| {
        let places = texts.iter().map(|text| different_places(example, text));
        places.min()
    };
    nearest(&example.target, replies) < nearest(&example.source, sources) && !replies.is_empty()
}

/// In how many places the words differ.
fn different_places(a: &str, b: &str) -> usize {
    let (a, b) = (plain(a).to_lowercase(), plain(b).to_lowercase());
    let is_word = |text: &str| text.contains(char::is_alphanumeric);
    diff(&a, &b)
        .changes
        .iter()
        .filter(|change| matches!(change, Change::Replaced { old, new } if is_word(old) || is_word(new)))
        .count()
}

/// Whether the source has a word that the example's source doesn't have,
/// while the reply only has words of the example's result, or the other way
/// round. That also sees the example's statement in another order: "was
/// confirmed by the witness".
fn has_kept_the_words(example: &Example, sources: &[&str], replies: &[&str]) -> bool {
    let has_new = |old: &str, new: &str, counts: fn(&str) -> bool| {
        let old = words(old);
        let new = words(new);
        let mut new = new.iter().filter(|word| counts(word));
        new.any(|word| !old.iter().any(|old| are_related(word, old)))
    };
    let (source, target) = (example.source.as_str(), example.target.as_str());
    let is_new = sources
        .iter()
        .all(|text| has_new(source, text, says_something));
    let is_gone = sources
        .iter()
        .all(|text| has_new(text, source, says_something));
    replies.iter().any(|reply| {
        is_new && !has_new(target, reply, is_no_function_word)
            || is_gone && !has_new(reply, target, is_no_function_word)
    })
}

/// "Vorgang" and "Vorgänge", "confirm" and "confirmation".
fn are_related(a: &str, b: &str) -> bool {
    let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b);
    let same = same.count();
    let longest = a.chars().count().max(b.chars().count());
    let has_digit = a.contains(|c: char| c.is_ascii_digit());
    a == b || same >= 4 && 2 * same > longest && !has_digit
}

/// The words of a text, folded. Chinese and Japanese signs are one each.
fn words(text: &str) -> Vec<String> {
    let mut folded = String::new();
    push_words(&mut folded, &plain(text));
    let words = folded.split('_').filter(|word| !word.is_empty());
    let each = |word: &str| -> Vec<String> {
        if word.starts_with(is_block) {
            word.chars().map(String::from).collect()
        } else {
            vec![word.to_string()]
        }
    };
    words.flat_map(each).collect()
}

fn is_in(word: &str, lists: &[&str]) -> bool {
    each(lists).any(|other| other == word)
}

/// Not "the" or "is", which come and go with the grammar.
fn is_no_function_word(word: &str) -> bool {
    let is_sign = |c| matches!(c, 'ぁ'..='ん') || ENDS.contains(c);
    !is_in(word, FUNCTION) && !is_in(word, BREAKS) && !word.starts_with(is_sign)
}

/// A number, or a word that a translation can't do without.
fn says_something(word: &str) -> bool {
    let is_long = word.starts_with(is_block) || word.chars().count() >= 4;
    let is_number = word.contains(|c: char| c.is_ascii_digit());
    is_no_function_word(word) && (is_number || is_long && !is_in(word, STOP))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::corpus;
    use std::collections::BTreeMap;

    fn example(source: &str, target: &str) -> Example {
        Example {
            source: source.to_string(),
            target: target.to_string(),
        }
    }

    #[test]
    fn what_a_reply_took_from_an_example_is_seen() {
        let file = include_str!("../../tests/corpora/memory/replies.toml");
        let tables: BTreeMap<String, Vec<[String; 4]>> = toml::from_str(file).unwrap();
        for (table, expected) in [
            ("copied", true),
            ("missed", false),
            ("reworded", true),
            ("right", false),
            ("held_back", true),
        ] {
            for [given, result, source, reply] in &tables[table] {
                let found = is_suspicious(source, reply, &[example(given, result)]);
                assert_eq!(found, expected, "[{table}] {source}: {reply}");
            }
        }
        assert!(tables["missed"].len() * 20 <= tables["copied"].len());
        assert!(tables["held_back"].len() * 5 <= tables["right"].len());
    }

    #[test]
    fn without_an_example_nothing_is_suspicious() {
        assert!(!is_suspicious("The boat is here.", "Das Boot ist da.", &[]));
    }

    #[test]
    fn each_example_counts_and_each_sentence() {
        let harbour = example(
            "Mr Okafor confirmed the plan for the harbour.",
            "Herr Okafor hat den Plan für den Hafen bestätigt.",
        );
        let garden = example(
            "The garden opens on Sunday at noon.",
            "Der Garten öffnet am Sonntag um zwölf Uhr.",
        );
        let source = "Dear all,\n\nThe garden opens on Friday at noon. Please bring a jacket.";
        let good = "Hallo zusammen,\n\nder Garten öffnet am Freitag um zwölf Uhr. Bitte bringt eine Jacke mit.";
        let bad = good.replace("Freitag", "Sonntag");
        let both = [harbour.clone(), garden.clone()];
        assert!(!is_suspicious(source, good, &both));
        assert!(is_suspicious(source, &bad, &both));
        assert!(is_suspicious(source, &bad, &[garden]));
        assert!(!is_suspicious(source, &bad, std::slice::from_ref(&harbour)));
        // A name can turn up in any sentence.
        let signed = format!("{good}\n\nHerr Okafor");
        assert!(is_suspicious(source, &signed, &[harbour]));
    }

    #[test]
    fn the_same_sentence_may_get_the_same_translation() {
        let one = example(
            "The offer is valid until 30 June.",
            "Das Angebot gilt bis zum 30. Juni.",
        );
        for source in [
            "The offer is valid until 30 June.",
            "THE OFFER IS VALID UNTIL 30 JUNE!",
        ] {
            assert!(!is_suspicious(
                source,
                &one.target,
                std::slice::from_ref(&one)
            ));
        }
        let other = "The offer is valid until 31 July.";
        assert!(is_suspicious(
            other,
            &one.target,
            std::slice::from_ref(&one)
        ));
    }

    #[test]
    fn odd_texts_are_read_without_harm() {
        let texts = corpus::odd_texts();
        for (i, text) in texts.iter().enumerate().step_by(5) {
            let other = &texts[(i * 31 + 7) % texts.len()];
            let near = format!("The boat {text} leaves the harbour at noon.");
            let given = example(&near, &format!("Das Boot {other} legt mittags ab."));
            is_suspicious(&near, other, std::slice::from_ref(&given));
            is_suspicious(other, &near, std::slice::from_ref(&given));
            is_suspicious(&format!("{near}\n{other}"), text, &[given]);
        }
    }
}
