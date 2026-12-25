//! The entries in memory, for looking them up without the file.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use super::learn::key_of;
use super::suggest::{Dismissed, Suggestion};
use super::{Entry, Kind};

/// Without use for this long, an entry is deleted.
pub const KEPT: i64 = 365 * 24 * 60 * 60;
/// The most there are.
pub const MOST: usize = 2000;

/// What to do in the file so that it is the same again.
#[derive(Default)]
pub(super) struct Change {
    pub gone: Vec<i64>,
    pub put: Vec<(i64, Arc<Entry>)>,
}

/// What an entry answers: this text, in these words.
#[derive(Clone, Copy)]
pub(super) struct Question<'a> {
    pub kind: Kind,
    pub source: &'a str,
    pub code: &'a str,
    pub label: &'a str,
    pub template: &'a str,
}

impl<'a> Question<'a> {
    fn of(entry: &'a Entry) -> Self {
        Self {
            kind: entry.kind,
            source: &entry.source,
            code: &entry.code,
            label: &entry.label,
            template: &entry.template,
        }
    }

    fn parts(&self) -> (Kind, String, &str, &str, &str) {
        (
            self.kind,
            key_of(self.source),
            self.code,
            self.label,
            self.template,
        )
    }
}

#[derive(Default)]
pub(super) struct Index {
    entries: BTreeMap<i64, Arc<Entry>>,
    /// Ids by the hash of their question: another copy of every text would
    /// only be more to protect.
    asked: HashMap<u64, Vec<i64>>,
    hasher: RandomState,
    next_id: i64,
    closed: bool,
    revision: u64,
    /// See [`Index::deletions`].
    deletions: u64,
    /// Terms that aren't suggested any more.
    dismissed: Vec<Dismissed>,
    /// Whether corrections may go along as examples.
    sends: bool,
}

impl Index {
    pub fn new(
        entries: impl IntoIterator<Item = (i64, Entry)>,
        next_id: i64,
        dismissed: Vec<Dismissed>,
    ) -> Self {
        let mut index = Self {
            next_id,
            dismissed,
            ..Self::default()
        };
        for (id, entry) in entries {
            index.put(id, Arc::new(entry));
        }
        index
    }

    pub fn get(&self, id: i64) -> Option<&Arc<Entry>> {
        self.entries.get(&id)
    }

    /// Oldest first.
    pub fn entries(&self) -> &BTreeMap<i64, Arc<Entry>> {
        &self.entries
    }

    /// The entry that answers `question`.
    pub fn answer(&self, question: &Question<'_>) -> Option<i64> {
        let asked = question.parts();
        let ids = self.asked.get(&self.hasher.hash_one(&asked))?;
        let answers = |id: &&i64| Question::of(&self.entries[*id]).parts() == asked;
        ids.iter().rfind(answers).copied()
    }

    /// Store what one copy taught: its whole text, if that may be stored, and
    /// then the sentences.
    ///
    /// What the user only confirmed never replaces what they corrected,
    /// unless they saw the correction and asked `again`.
    pub fn remember(&mut self, learned: Vec<Entry>, again: bool) -> Change {
        let mut change = Change::default();
        let mut from = None;
        for mut entry in learned {
            if let Some(old) = self.answer(&Question::of(&entry)) {
                let known = &self.entries[&old];
                let is_same = key_of(&known.target) == key_of(&entry.target);
                let keeps = known.corrected && !entry.corrected && (is_same || !again);
                if keeps || (is_same && known.corrected == entry.corrected) {
                    let mut known = Entry::clone(known);
                    known.used = known.used.max(entry.used);
                    if entry.kind == Kind::Whole {
                        from = Some(old);
                    }
                    self.replace(old, known, &mut change);
                    continue;
                }
                match entry.kind {
                    // Its sentences came from a result that is replaced.
                    Kind::Whole => change
                        .gone
                        .extend(self.take_with_sentences(old).iter().map(|(id, _)| id)),
                    Kind::Sentence => {
                        self.take(old);
                        change.gone.push(old);
                    }
                }
            }
            let id = self.next_id;
            self.next_id += 1;
            match entry.kind {
                Kind::Whole => from = Some(id),
                Kind::Sentence => entry.from = from,
            }
            self.replace(id, entry, &mut change);
        }
        // What this copy stored and replaced again.
        change.put.retain(|(id, _)| self.entries.contains_key(id));
        change
    }

    /// The entries go along with a request to `to`.
    pub fn sent(&mut self, ids: &[i64], to: &str, now: i64) -> Change {
        let mut change = Change::default();
        for id in ids {
            let Some(entry) = self.entries.get(id) else {
                continue;
            };
            let mut entry = Entry::clone(entry);
            entry.used = entry.used.max(now);
            entry.sent = entry.sent.saturating_add(1);
            entry.sent_to = Some(to.to_owned());
            entry.sent_at = Some(now);
            self.replace(*id, entry, &mut change);
        }
        change
    }

    pub fn sends(&self) -> bool {
        self.sends
    }

    pub fn set_sends(&mut self, on: bool) {
        self.sends = on;
    }

    pub fn used(&mut self, id: i64, now: i64) -> Change {
        let mut change = Change::default();
        if let Some(entry) = self.entries.get(&id) {
            let mut entry = Entry::clone(entry);
            // The clock may have been ahead the last time, or be behind now.
            entry.used = entry.used.max(now);
            self.replace(id, entry, &mut change);
        }
        change
    }

    /// Delete an entry, and with a whole text its sentences.
    pub fn delete(&mut self, id: i64) -> Vec<(i64, Arc<Entry>)> {
        self.deletions += 1;
        self.take_with_sentences(id)
    }

    fn take_with_sentences(&mut self, id: i64) -> Vec<(i64, Arc<Entry>)> {
        let is_from = |(other, entry): (&i64, &Arc<Entry>)| {
            (*other == id || entry.from == Some(id)).then_some(*other)
        };
        let ids: Vec<_> = self.entries.iter().filter_map(is_from).collect();
        let take = |id| self.take(id).map(|entry| (id, entry));
        ids.into_iter().filter_map(take).collect()
    }

    /// Bring back what [`Self::delete`] took, under the same ids: otherwise a
    /// sentence would no longer belong to its text. What was stored again
    /// meanwhile stays, and then the sentences of the old text don't come back.
    pub fn restore(&mut self, deleted: Vec<(i64, Arc<Entry>)>) -> Change {
        let mut change = Change::default();
        let is_new = |(id, entry): &(i64, Arc<Entry>)| {
            let has_newer = self.answer(&Question::of(entry)).is_some();
            has_newer.then_some(*id)
        };
        let newer: BTreeSet<i64> = deleted.iter().filter_map(is_new).collect();
        for (id, entry) in deleted {
            let text = entry.from.unwrap_or(id);
            if !newer.contains(&id) && !newer.contains(&text) {
                self.put(id, Arc::clone(&entry));
                change.put.push((id, entry));
            }
        }
        change
    }

    /// Delete what wasn't used for a year, and what is too much: the longest
    /// unused first, and what the user only confirmed before what they
    /// corrected.
    pub fn prune(&mut self, today: i64) -> Vec<i64> {
        let since = today.saturating_sub(KEPT);
        let mut gone: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.used < since)
            .map(|(id, _)| *id)
            .collect();
        let left = self.entries.len() - gone.len();
        if left > MOST {
            let mut rest: Vec<_> = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.used >= since)
                .map(|(id, entry)| (entry.corrected, entry.used, *id))
                .collect();
            rest.sort_unstable();
            gone.extend(rest[..left - MOST].iter().map(|(.., id)| id));
        }
        for id in &gone {
            self.take(*id);
        }
        gone
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Another number whenever the user deleted something.
    pub fn deletions(&self) -> u64 {
        self.deletions
    }

    pub fn clear(&mut self) {
        self.revision += 1;
        self.deletions += 1;
        self.entries.clear();
        self.asked.clear();
        self.dismissed.clear();
    }

    pub fn dismissed(&self) -> &[Dismissed] {
        &self.dismissed
    }

    pub fn dismiss(&mut self, suggestion: &Suggestion) {
        self.revision += 1;
        self.dismissed.push(suggestion.into());
    }

    /// Forget everything and take nothing new: there is no file any more.
    pub fn close(&mut self) {
        self.clear();
        self.sends = false;
        self.closed = true;
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn replace(&mut self, id: i64, entry: Entry, change: &mut Change) {
        let entry = Arc::new(entry);
        self.take(id);
        self.put(id, Arc::clone(&entry));
        change.put.push((id, entry));
    }

    fn put(&mut self, id: i64, entry: Arc<Entry>) {
        self.revision += 1;
        let question = self.hasher.hash_one(Question::of(&entry).parts());
        self.asked.entry(question).or_default().push(id);
        self.entries.insert(id, entry);
    }

    fn take(&mut self, id: i64) -> Option<Arc<Entry>> {
        let entry = self.entries.remove(&id)?;
        self.revision += 1;
        let question = self.hasher.hash_one(Question::of(&entry).parts());
        if let Some(ids) = self.asked.get_mut(&question) {
            ids.retain(|other| *other != id);
            if ids.is_empty() {
                self.asked.remove(&question);
            }
        }
        Some(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::super::examples::{confirmed, corrected, sentence, NOW};
    use super::*;

    fn with(entries: Vec<Entry>) -> Index {
        let mut index = Index::new([], 1, Vec::new());
        index.remember(entries, false);
        index
    }

    fn sources(index: &Index) -> Vec<&str> {
        let entries = index.entries().values();
        entries.map(|entry| entry.source.as_str()).collect()
    }

    /// What a pick of `source` would be answered with.
    fn answer(index: &Index, source: &str) -> Option<String> {
        let question = corrected(source, "");
        let id = index.answer(&Question::of(&question))?;
        Some(index.get(id).unwrap().target.clone())
    }

    fn taught(source: &str, target: &str, sentences: [&str; 2]) -> Vec<Entry> {
        vec![
            corrected(source, target),
            sentence(sentences[0], sentences[1]),
        ]
    }

    #[test]
    fn only_the_very_same_text_is_answered() {
        let index = with(vec![corrected("Frist:\n30 Tage", "Notice:\n30 days")]);
        for same in [
            "Frist:\n30 Tage",
            " \nFrist:\r\n30 Tage\n",
            "Frist:\r30 Tage",
        ] {
            assert!(answer(&index, same).is_some(), "{same:?}");
        }
        for other in [
            "Frist: 30 Tage",
            "frist:\n30 Tage",
            "Frist:\n\n30 Tage",
            "Frist:\n31 Tage",
            "",
        ] {
            assert!(answer(&index, other).is_none(), "{other:?}");
        }
    }

    #[test]
    fn another_language_name_or_template_asks_for_something_else() {
        let index = with(vec![corrected("Frist", "Notice")]);
        let asked = corrected("Frist", "");
        let same = Question::of(&asked);
        assert!(index.answer(&same).is_some());
        let kind = Kind::Sentence;
        for other in [
            Question { code: "tr", ..same },
            Question {
                label: "English (formal)",
                ..same
            },
            Question {
                template: "own",
                ..same
            },
            Question { kind, ..same },
        ] {
            assert!(index.answer(&other).is_none());
        }
    }

    #[test]
    fn a_confirmation_never_replaces_a_correction() {
        let mut index = with(taught("Frist. Neu.", "Notice. New.", ["Frist.", "Notice."]));
        let mut later = confirmed("Frist. Neu.", "Deadline. New.");
        later.used = NOW + 5;
        let change = index.remember(vec![later], false);
        assert_eq!(answer(&index, "Frist. Neu.").unwrap(), "Notice. New.");
        assert_eq!(index.entries().len(), 2);
        // But it counts as a use.
        assert_eq!(index.get(1).unwrap().used, NOW + 5);
        assert_eq!((change.gone.len(), change.put.len()), (0, 1));
    }

    #[test]
    fn a_new_translation_replaces_it_if_the_user_saw_the_old_one() {
        let mut index = with(taught("Frist. Neu.", "Notice. New.", ["Frist.", "Notice."]));
        let change = index.remember(vec![confirmed("Frist. Neu.", "Deadline. New.")], true);
        assert_eq!(answer(&index, "Frist. Neu.").unwrap(), "Deadline. New.");
        // The sentence came from the text that is replaced.
        assert_eq!(sources(&index), ["Frist. Neu."]);
        assert_eq!(change.gone, [1, 2]);
        assert_eq!(change.put.len(), 1);
    }

    #[test]
    fn the_same_result_again_stays_a_correction() {
        let mut index = with(vec![corrected("Frist", "Notice")]);
        index.remember(vec![confirmed("Frist", "Notice")], true);
        assert!(index.get(1).unwrap().corrected);
        assert_eq!(index.entries().len(), 1);
    }

    #[test]
    fn a_correction_replaces_what_is_there() {
        let mut index = with(vec![confirmed("Frist", "Deadline")]);
        let change = index.remember(vec![corrected("Frist", "Notice")], false);
        assert_eq!(answer(&index, "Frist").unwrap(), "Notice");
        assert_eq!(change.gone, [1]);
        // Also if the service had found what the user writes by itself before.
        let mut index = with(vec![confirmed("Frist", "Notice")]);
        index.remember(vec![corrected("Frist", "Notice")], false);
        assert!(index.entries().values().all(|entry| entry.corrected));
        assert_eq!(index.entries().len(), 1);
    }

    #[test]
    fn a_new_correction_takes_the_old_sentences_with_it() {
        let mut index = with(taught("Frist. Neu.", "Notice. New.", ["Frist.", "Notice."]));
        index.remember(
            taught("Frist. Neu.", "Notice. Recent.", ["Neu.", "Recent."]),
            false,
        );
        assert_eq!(sources(&index), ["Frist. Neu.", "Neu."]);
    }

    #[test]
    fn a_sentence_is_stored_once() {
        let mut index = with(taught("Frist. Alt.", "Notice. Old.", ["Frist.", "Notice."]));
        index.remember(
            taught("Frist. Neu.", "Period. New.", ["Frist.", "Period."]),
            false,
        );
        assert_eq!(sources(&index), ["Frist. Alt.", "Frist. Neu.", "Frist."]);
        let last = index.entries().values().last().unwrap();
        assert_eq!((last.target.as_str(), last.from), ("Period.", Some(3)));
        // Also if one text has it twice.
        let mut twice = taught("Ja. Ja.", "Aye. Aye.", ["Ja.", "Aye."]);
        twice.push(sentence("Ja.", "Yes."));
        let change = index.remember(twice, false);
        assert_eq!(sources(&index)[3..], ["Ja. Ja.", "Ja."]);
        assert!(change.put.iter().all(|(id, _)| index.get(*id).is_some()));
    }

    #[test]
    fn a_sentence_without_its_text_belongs_to_none() {
        // The text has a phone number, so only the sentence may be stored.
        let index = with(vec![sentence("Frist.", "Notice.")]);
        assert_eq!(index.get(1).unwrap().from, None);
    }

    #[test]
    fn undo_does_not_double_what_was_stored_again() {
        let mut index = with(taught("Frist. Neu.", "Notice. New.", ["Frist.", "Notice."]));
        let deleted = index.delete(1);
        assert_eq!(deleted.len(), 2);
        assert!(answer(&index, "Frist. Neu.").is_none());
        index.remember(vec![corrected("Frist. Neu.", "Period. New.")], false);
        let change = index.restore(deleted);
        assert_eq!(answer(&index, "Frist. Neu.").unwrap(), "Period. New.");
        assert!(change.put.is_empty(), "its sentence was of the old one");
        assert_eq!(sources(&index), ["Frist. Neu."]);

        // Its sentence was stored again, with another text.
        let mut index = with(taught("Frist. Neu.", "Notice. New.", ["Frist.", "Notice."]));
        let deleted = index.delete(1);
        index.remember(
            taught("Frist. Alt.", "Period. Old.", ["Frist.", "Period."]),
            false,
        );
        let change = index.restore(deleted);
        assert_eq!(change.put.len(), 1);
        assert_eq!(sources(&index), ["Frist. Neu.", "Frist. Alt.", "Frist."]);
        let sentence = index.entries().values().last().unwrap();
        assert_eq!(sentence.target, "Period.");
    }

    #[test]
    fn what_was_not_used_for_a_year_goes() {
        let mut index = with(vec![corrected("Alt", "Old"), corrected("Neu", "New")]);
        assert!(index.prune(NOW + KEPT).is_empty());
        index.used(2, NOW + 10);
        assert_eq!(index.prune(NOW + KEPT + 1), [1]);
        assert_eq!(sources(&index), ["Neu"]);
    }

    #[test]
    fn of_too_many_the_longest_unused_go_and_corrections_last() {
        let used = |mut entry: Entry, used| {
            entry.used = used;
            entry
        };
        let mut entries = vec![
            used(corrected("Alt", "Old"), NOW - 9),
            used(confirmed("a", "a"), NOW - 5),
            used(confirmed("b", "b"), NOW - 7),
        ];
        entries.extend((0..MOST - 1).map(|n| used(corrected(&n.to_string(), "x"), NOW)));
        let mut index = with(entries);
        assert_eq!(index.entries().len(), MOST + 2);
        assert_eq!(index.prune(NOW), [3, 2]);
        assert!(answer(&index, "Alt").is_some());
        assert!(index.prune(NOW).is_empty());
    }
}
