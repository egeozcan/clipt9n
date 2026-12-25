//! Suggestions for the glossary: terms that the user keeps changing in the
//! same way. They are found in the background, stand in Review and in the
//! window of the memory, and open in the glossary editor as a new entry.

use super::atomic::fnv1a;
use super::held::{with_reason, HeldKind};
use super::remember::Translation;
use super::AppState;
use crate::glossary::{Glossary, GlossaryEntry};
use crate::memory::suggest::is_same_term;
use crate::memory::Suggestion;
use crate::platform::Platform;
use crate::ui::glossary;

/// Where the glossary editor leads when it closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum After {
    /// To this held result.
    Result(u64),
    Memory,
}

/// What suggestions were made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Made {
    /// Of the memory.
    revision: u64,
    /// Another number whenever the glossary changed.
    glossary: u64,
}

#[derive(Default)]
pub(super) struct Suggested {
    /// The most frequent first.
    list: Vec<Suggestion>,
    /// Another number for each list.
    version: u64,
    glossary: u64,
    /// What the last search was started with.
    made: Option<Made>,
    /// It isn't done yet.
    is_looking: bool,
}

impl Suggested {
    pub(super) fn list(&self) -> &[Suggestion] {
        &self.list
    }

    #[cfg(test)]
    pub(super) fn is_looking(&self) -> bool {
        self.is_looking
    }

    fn set(&mut self, list: Vec<Suggestion>) {
        if self.list != list {
            self.list = list;
            self.version += 1;
        }
    }

    pub(super) fn clear(&mut self) {
        self.set(Vec::new());
        self.made = None;
        self.is_looking = false;
    }

    pub(super) fn retain(&mut self, keep: impl FnMut(&Suggestion) -> bool) {
        let mut list = self.list.clone();
        list.retain(keep);
        self.set(list);
    }

    /// The glossary is another one now.
    fn glossary_changed(&mut self, glossary: &Glossary) {
        self.glossary += 1;
        self.retain(|one| !one.is_in(glossary));
    }

    /// What to look for them in, if it isn't what they were made of. One
    /// search at a time.
    pub(super) fn wanted(&mut self, revision: u64) -> Option<Made> {
        let glossary = self.glossary;
        let now = Made { revision, glossary };
        if self.is_looking || self.made == Some(now) {
            return None;
        }
        self.made = Some(now);
        self.is_looking = true;
        self.made
    }

    /// The search couldn't begin. The next one can when something changes.
    pub(super) fn failed(&mut self) {
        self.set(Vec::new());
        self.is_looking = false;
    }

    /// The end of a search. What the user dismissed or deleted meanwhile
    /// must not come back, so a list that is out of date is of no use.
    pub(super) fn found(&mut self, made: Made, revision: u64, list: Vec<Suggestion>) {
        if self.made != Some(made) {
            return;
        }
        self.is_looking = false;
        let glossary = self.glossary;
        if made == (Made { revision, glossary }) {
            self.set(list);
        }
    }
}

/// Tells one suggestion from the others. A result keeps only this: the user
/// can delete everything while it waits.
fn name(one: &Suggestion) -> u64 {
    fnv1a(
        [&one.lang, &one.code, &one.source, &one.target]
            .map(String::as_str)
            .join("\0")
            .as_bytes(),
    )
}

/// The suggestion that fits the text of a result.
pub(super) struct Fits {
    item: u64,
    version: u64,
    name: Option<u64>,
}

impl super::ClipApp {
    pub(super) fn glossary_changed(&mut self) {
        let glossary = Glossary::read_shared(&self.glossary);
        self.memory.suggested.glossary_changed(&glossary);
    }

    /// What Review suggests with `translation`, the result `item`: always the
    /// same as long as there is `shown`, or another one would take its place
    /// under a second click.
    pub(super) fn suggestion_for(
        &mut self,
        item: u64,
        translation: &Translation<'_>,
        shown: Option<u64>,
    ) -> Option<Suggestion> {
        let (list, version) = (&self.memory.suggested.list, self.memory.suggested.version);
        let fits = self.fits.as_ref();
        let known = fits.filter(|fits| fits.item == item && fits.version == version);
        let wanted = match (shown, known) {
            _ if list.is_empty() => return None,
            (Some(name), _) => Some(name),
            (None, Some(fits)) => fits.name,
            (None, None) => {
                let name = list.iter().find(|one| translation.has(one)).map(name);
                self.fits = Some(Fits {
                    item,
                    version,
                    name,
                });
                name
            }
        };
        list.iter().find(|one| Some(name(one)) == wanted).cloned()
    }

    /// The suggestion in the open Review window.
    fn suggestion_in_review(&self) -> Option<Suggestion> {
        let AppState::ShowingResult { item, .. } = &self.app_state else {
            return None;
        };
        let HeldKind::Result { draft, .. } = &item.kind else {
            return None;
        };
        let shown = draft.suggested?;
        let mut list = self.memory.suggested.list().iter();
        list.find(|one| name(one) == shown).cloned()
    }

    pub(super) fn dismiss_in_review(&mut self) {
        if let Some(one) = self.suggestion_in_review() {
            self.memory.dismiss(&one);
        }
    }

    /// The result waits in Held work and comes back when the editor closes.
    pub(super) fn add_from_review(&mut self, ctx: &egui::Context) {
        let Some(one) = self.suggestion_in_review() else {
            return;
        };
        if let AppState::ShowingResult { item, banner } =
            std::mem::replace(&mut self.app_state, AppState::Idle)
        {
            let id = item.id;
            self.hold(with_reason(item, banner));
            self.add_to_glossary(ctx, &one, After::Result(id));
        }
    }

    /// Open the glossary editor on a new entry for `one`, or on the one that
    /// the file has by now: two could contradict each other. Nothing is
    /// written before the user saves it.
    pub(super) fn add_to_glossary(&mut self, ctx: &egui::Context, one: &Suggestion, after: After) {
        let mut model = self.build_glossary_model();
        // Otherwise the editor says why the file can't be read, and the entry
        // would replace all that is in it.
        if model.load_error.is_none() {
            let entry = GlossaryEntry {
                source: one.source.clone(),
                target: one.target.clone(),
                languages: vec![one.pair()],
                note: None,
            };
            let Suggestion { source, target, .. } = one;
            let is_part = |entry: &GlossaryEntry| !is_same_term(&entry.source, source);
            let known = model.entries.iter().enumerate();
            let known = known.filter(|(_, entry)| one.is_known_to(entry));
            // The term itself rather than a part of it.
            let known = known.min_by_key(|(_, entry)| is_part(entry));
            let (row, hint) = match known.map(|(index, _)| index) {
                Some(index) => {
                    glossary::begin_editing(&mut model, index);
                    let known = match &model.entries[index] {
                        part if is_part(part) => format!("“{}”", part.source.trim()),
                        _ => "this term".to_owned(),
                    };
                    let often = format!("You often write “{target}” for “{source}”.");
                    (index, format!("Your glossary already has {known}. {often}"))
                }
                None => {
                    glossary::add_entry(&mut model, entry);
                    (model.entries.len() - 1, glossary::BASIC_FORM.to_string())
                }
            };
            model.hint = Some((model.row_id(row), hint));
            let field = model.field_id(row, "Source");
            ctx.memory_mut(|m| m.request_focus(field));
        }
        self.after_glossary = Some(after);
        self.app_state = AppState::ShowingGlossary { model };
        self.bring_to_front(ctx);
        crate::platform::current().activate_app();
    }

    /// The glossary editor has closed. Whether something else is open now.
    pub(super) fn go_on_after_glossary(&mut self, ctx: &egui::Context) -> bool {
        match self.after_glossary.take() {
            Some(After::Result(id)) => {
                let Some(item) = self.take_held(id) else {
                    return false;
                };
                self.show_item(item, None);
                self.bring_to_front(ctx);
                true
            }
            Some(After::Memory) => {
                self.summon_memory(ctx);
                true
            }
            None => false,
        }
    }
}

impl super::draft::Draft {
    /// The user saw `one` with this result.
    pub(super) fn saw_suggestion(&mut self, one: &Suggestion) {
        self.suggested = Some(name(one));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(sources: &[&str]) -> Vec<Suggestion> {
        let one = |source: &&str| Suggestion {
            lang: "de".into(),
            code: "en".into(),
            source: (*source).into(),
            target: "agreement".into(),
            instead: "contract".into(),
            count: 3,
        };
        sources.iter().map(one).collect()
    }

    #[test]
    fn a_search_that_is_out_of_date_counts_for_nothing() {
        let mut suggested = Suggested::default();
        let first = suggested.wanted(1).expect("the first search");
        assert_eq!(suggested.wanted(1), None);
        assert_eq!(suggested.wanted(2), None, "one at a time");
        suggested.found(first, 2, list(&["Vertrag"]));
        assert!(
            suggested.list().is_empty(),
            "something was deleted meanwhile"
        );
        let second = suggested.wanted(2).expect("another search");
        suggested.found(second, 2, list(&["Vertrag", "Vorgang"]));
        assert_eq!(suggested.list().len(), 2);
        assert_eq!(suggested.wanted(2), None, "nothing has changed");

        let entry = GlossaryEntry {
            source: "Vertrag".into(),
            target: "deed".into(),
            languages: vec!["*".into()],
            note: None,
        };
        let glossary = Glossary::from_entries(vec![entry]).unwrap();
        let third = suggested.wanted(3).unwrap();
        suggested.glossary_changed(&glossary);
        assert_eq!(suggested.list(), list(&["Vorgang"]), "at once");
        suggested.found(third, 3, list(&["Vertrag", "Vorgang"]));
        assert_eq!(suggested.list(), list(&["Vorgang"]));

        suggested.wanted(4).unwrap();
        suggested.failed();
        assert!(suggested.list().is_empty(), "they may be out of date");
        assert_eq!(suggested.wanted(4), None, "not with every frame");
        let fifth = suggested.wanted(5).expect("another try");
        suggested.found(fifth, 5, list(&["Vorgang"]));
        assert_eq!(suggested.list().len(), 1);

        suggested.glossary_changed(&glossary);
        let fourth = suggested.wanted(3).unwrap();
        suggested.clear();
        suggested.found(fourth, 3, list(&["Vorgang"]));
        assert!(suggested.list().is_empty(), "the memory was turned off");
    }

    /// Lists are told apart by their number, also after they were empty.
    #[test]
    fn another_list_has_another_number() {
        let mut suggested = Suggested::default();
        let mut had = std::collections::HashSet::from([suggested.version]);
        for sources in [&["Vertrag"][..], &["Vorgang"], &[], &["Vertrag"]] {
            suggested.set(list(sources));
            assert!(had.insert(suggested.version), "{sources:?}");
        }
        suggested.set(list(&["Vertrag"]));
        assert!(!had.insert(suggested.version), "the same list");
    }
}
