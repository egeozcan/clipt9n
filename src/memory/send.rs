//! Sends corrected sentences along with a request, as examples.
//!
//! - Only while the user has that turned on, and only to the service and
//!   with the key that made the entry: it has seen both sentences, or could
//!   have.
//! - A job gets the ids of the entries the user was told about before. It
//!   can send fewer, but no others.
//! - Both are looked at before each request. What is deleted or turned off
//!   while a job runs or waits doesn't go along any more.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use crate::config::GlossaryConfig;
use crate::glossary::Glossary;

use super::choose::{is_example, Job, Similar};
use super::similar::Index;
use super::{now, Entry, Example, ExampleSource, Memory, Recipient, Row};

/// The entries that went along with the requests of a job.
#[derive(Debug, Default)]
pub struct Sent(Mutex<BTreeSet<i64>>);

impl Sent {
    pub fn ids(&self) -> Vec<i64> {
        let ids = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        ids.iter().copied().collect()
    }

    fn add(&self, ids: &[i64]) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.extend(ids);
    }
}

/// The examples of one job.
pub struct Examples<'a> {
    pub memory: Arc<Memory>,
    /// What the user was told about.
    pub ids: Vec<i64>,
    /// Of the source, two letters.
    pub lang: Option<String>,
    /// As in a [`Row`].
    pub code: String,
    pub label: String,
    pub template: String,
    pub glossary: GlossaryConfig,
    pub terms: &'a Glossary,
    /// The service with the key that is used now.
    pub to: Recipient,
    /// Its address, for the user.
    pub address: String,
    pub sent: Arc<Sent>,
}

impl ExampleSource for Examples<'_> {
    fn for_part(&self, part: &str, context: usize, most: usize) -> Vec<Example> {
        let entries = self.memory.may_send(&self.ids, &self.to);
        if entries.is_empty() {
            return Vec::new();
        }
        let mut index = Index::default();
        for (id, entry) in &entries {
            index.add(*id, &entry.source);
        }
        let job = Job {
            row: Row {
                code: &self.code,
                label: &self.label,
                template: &self.template,
                to: &self.to,
                glossary: &self.glossary,
            },
            lang: self.lang.as_deref(),
            glossary: self.terms,
        };
        let get = |id: i64| entries.get(&id).map(|entry| &**entry);
        let chosen = job.for_part(&Similar::find(part, &index), context, most, get);
        self.memory.sent(&chosen, &self.address, now());
        self.sent.add(&chosen);
        let example = |entry: &Entry| Example {
            source: entry.source.clone(),
            target: entry.target.clone(),
        };
        chosen.into_iter().filter_map(get).map(example).collect()
    }
}

/// The sources of the entries that can be examples, ready to be searched.
#[derive(Default)]
pub(super) struct Sources {
    index: Index,
    /// All entries that were looked at. The texts of an id never change.
    seen: BTreeSet<i64>,
}

impl Sources {
    pub(super) fn index(&self) -> &Index {
        &self.index
    }

    pub(super) fn follow(&mut self, entries: &BTreeMap<i64, Arc<Entry>>) {
        let is_gone = |id: &i64| !entries.contains_key(id);
        let gone: Vec<i64> = self.seen.iter().copied().filter(is_gone).collect();
        for id in gone {
            self.seen.remove(&id);
            self.index.remove(id);
        }
        for (id, entry) in entries {
            if self.seen.insert(*id) && is_example(entry) {
                self.index.add(*id, &entry.source);
            }
        }
    }
}
