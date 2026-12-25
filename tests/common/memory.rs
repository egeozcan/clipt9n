//! Entries for tests of the Translation memory window.
#![allow(dead_code)] // Not every test file uses all of it.

use std::sync::Arc;

use clipt9n::config::ConnectionId;
use clipt9n::memory::{Entry, KeyMark, Kind, Recipient};
use clipt9n::ui::memory::{MemoryModel, Status};

pub fn entry(kind: Kind, corrected: bool, source: &str, target: &str) -> Entry {
    Entry {
        kind,
        corrected,
        source: source.into(),
        target: target.into(),
        lang: Some("de".into()),
        code: "en".into(),
        label: "English (formal)".into(),
        template: "built-in".into(),
        made_by: Recipient {
            connection: ConnectionId::default(),
            key_mark: KeyMark::Unknown,
        },
        replaced: Vec::new(),
        from: None,
        created: 1_700_000_000,
        used: 1_700_000_000,
        sent: 0,
        sent_to: None,
        sent_at: None,
    }
}

/// A window with these texts: source, result, corrected. The latest first.
pub fn stored(texts: &[(&str, &str, bool)]) -> MemoryModel {
    let mut model = MemoryModel::default();
    model.status = Status::On {
        stored: texts.len(),
    };
    let ids = (1..=texts.len() as i64).rev();
    let entries = ids.zip(texts).map(|(id, (source, target, corrected))| {
        let entry = entry(Kind::Whole, *corrected, source, target);
        (id, Arc::new(entry))
    });
    model.set_entries(entries.collect());
    model
}
