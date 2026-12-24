//! Entries for tests.

use super::{Entry, KeyMark, Kind, Recipient};
use crate::config::ConnectionId;

pub const NOW: i64 = 1_765_500_000;

pub fn entry(kind: Kind, corrected: bool, source: &str, target: &str) -> Entry {
    Entry {
        kind,
        corrected,
        source: source.into(),
        target: target.into(),
        lang: Some("de".into()),
        code: "en".into(),
        label: "English".into(),
        template: "built-in".into(),
        made_by: Recipient {
            connection: ConnectionId {
                base_url: "https://api.example.com".into(),
                ..ConnectionId::default()
            },
            key_mark: KeyMark::Known([7; 16]),
        },
        replaced: Vec::new(),
        from: None,
        created: NOW,
        used: NOW,
        sent: 0,
        sent_to: None,
    }
}

pub fn corrected(source: &str, target: &str) -> Entry {
    entry(Kind::Whole, true, source, target)
}

pub fn sentence(source: &str, target: &str) -> Entry {
    entry(Kind::Sentence, true, source, target)
}

pub fn confirmed(source: &str, target: &str) -> Entry {
    entry(Kind::Whole, false, source, target)
}
