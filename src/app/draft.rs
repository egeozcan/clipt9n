//! A result on its way to the clipboard: the versions it went through.
//!
//! Invariant: no version is dropped before the result is copied or
//! discarded. Editing or replacing an older one makes a new version at the
//! end; the ones between stay reachable.

use crate::diff;
use crate::translator::Action;
use crate::ui::widgets::EditorSession;

#[derive(Debug, Clone, Default)]
pub(super) struct Draft {
    /// What came after the first result, oldest first.
    pub(super) newer: Vec<Version>,
    /// The version on screen, the one that Copy copies: 0 is the first
    /// result, 1 is `newer[0]`.
    pub(super) shown: usize,
    /// The version that was on screen before the user chose the shown one.
    left: Option<usize>,
    /// The view that shows what was changed is on.
    pub(super) changes: bool,
    /// The first result can be compared with its source, and is rather a new
    /// text if more than this share of the words changed.
    source_limit: Option<f32>,
    /// The text is open for editing.
    pub(super) editing: bool,
    /// Why the service couldn't change the text, until the user goes on.
    pub(super) failure: Option<String>,
    session: EditorSession,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Version {
    pub(super) text: String,
    /// The version it was made from, numbered like [`Draft::shown`].
    pub(super) made_from: usize,
    /// Written by the service, not by the user.
    pub(super) refined: bool,
}

/// If more than this share of the words changed, it is rather a new text.
const NEW_TEXT: f32 = 0.5;
/// The same for corrected grammar: in a short sentence with a few mistakes,
/// two words of three change.
const NEW_TEXT_GRAMMAR: f32 = 0.8;

impl Draft {
    /// The draft of a new result `first` of `action`. What was changed shows
    /// at once where that is what the user wants to know.
    pub(super) fn new(action: &Action, source: &str, first: &str) -> Self {
        let (limit, opens) = match action {
            Action::Translate { .. } => return Self::default(),
            Action::FixGrammar => (NEW_TEXT_GRAMMAR, true),
            Action::Rewrite => (NEW_TEXT, true),
            // It may answer a question: then there is nothing to compare.
            Action::Custom { .. } => (NEW_TEXT, false),
        };
        let share = diff::diff(&diff::tidy(source), &diff::tidy(first)).share;
        let within = share <= limit;
        Self {
            changes: opens && within,
            source_limit: (opens || within).then_some(limit),
            ..Self::default()
        }
    }

    /// What the shown text is compared with: a refined one with the version
    /// it was made from, others with the source, if there is a point to it.
    /// With it, the share of changed words that makes it rather a new text.
    pub(super) fn compared_with<'a>(
        &'a self,
        source: &'a str,
        first: &'a str,
    ) -> Option<(&'a str, f32)> {
        let written = self.edited_from().checked_sub(1);
        match written.and_then(|at| self.newer.get(at)) {
            Some(refined) => Some((self.version(refined.made_from, first), NEW_TEXT)),
            None => self.source_limit.map(|limit| (source, limit)),
        }
    }

    fn version<'a>(&'a self, version: usize, first: &'a str) -> &'a str {
        version
            .checked_sub(1)
            .and_then(|at| self.newer.get(at))
            .map_or(first, |version| &version.text)
    }

    /// The shown text; `first` is the first result.
    pub(super) fn text<'a>(&'a self, first: &'a str) -> &'a str {
        self.version(self.shown, first)
    }

    /// Whether typing changes the shown version itself: it is the newest,
    /// and the user's own.
    fn edits_in_place(&self) -> bool {
        self.shown > 0 && self.shown == self.newer.len() && !self.newer[self.shown - 1].refined
    }

    /// The user changed the shown text to `text`.
    pub(super) fn edit(&mut self, first: &str, text: &str) {
        if self.text(first) == text {
            return;
        }
        if self.edits_in_place() {
            self.newer[self.shown - 1].text = text.into();
        } else {
            self.push(text.into(), false);
        }
    }

    fn push(&mut self, text: String, refined: bool) {
        self.newer.push(Version {
            text,
            made_from: self.shown,
            refined,
        });
        self.shown = self.newer.len();
        self.left = None;
    }

    /// The service changed the shown text to `text`.
    pub(super) fn refined(&mut self, text: String) {
        self.push(text, true);
        // The text is new to the user: it is there to be read.
        self.changes = false;
    }

    /// Close the editor. An edit that was taken back leaves no version.
    pub(super) fn close_editor(&mut self, first: &str) {
        self.editing = false;
        if !self.edits_in_place() {
            return;
        }
        let edited = self.shown;
        self.shown = self.newer[edited - 1].made_from;
        if self.text(first) == self.newer[edited - 1].text {
            self.newer.pop();
        } else {
            self.shown = edited;
        }
    }

    /// The text field for the shown version. It is another one for each
    /// version that is written, so Undo never brings back the text of
    /// another version or result; the first key, which makes the version,
    /// doesn't change it.
    pub(super) fn field_id(&self) -> egui::Id {
        let (version, made_from) = if self.edits_in_place() {
            (self.shown, self.newer[self.shown - 1].made_from)
        } else {
            (self.newer.len() + 1, self.shown)
        };
        self.session.field_id(("result", version, made_from))
    }

    /// The version from the service that the shown one was edited from, or
    /// the shown one itself.
    pub(super) fn edited_from(&self) -> usize {
        let mut version = self.shown;
        while let Some(edit) = version.checked_sub(1).and_then(|at| self.newer.get(at)) {
            if edit.refined {
                break;
            }
            version = edit.made_from;
        }
        version
    }

    /// The version after the shown one, if the user went back.
    pub(super) fn next(&self) -> Option<&Version> {
        self.newer.get(self.shown)
    }

    pub(super) fn show(&mut self, version: usize) {
        self.left = Some(self.shown);
        self.shown = version.min(self.newer.len());
    }

    /// Whether the letter that switches between two versions goes on to the
    /// next one, not back to the previous: always to the one that was left,
    /// so pressing it twice changes nothing.
    pub(super) fn switches_to_next(&self) -> bool {
        let came_from_before = self.left.is_some_and(|left| left < self.shown);
        self.next().is_some() && !came_from_before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "first";

    fn edited(texts: &[&str]) -> Draft {
        let mut draft = Draft::default();
        for text in texts {
            draft.edit(FIRST, text);
        }
        draft
    }

    fn texts(draft: &Draft) -> Vec<&str> {
        draft.newer.iter().map(|v| v.text.as_str()).collect()
    }

    #[test]
    fn what_was_changed_shows_at_once_where_it_is_the_question() {
        let custom = Action::Custom {
            instruction: "…".into(),
        };
        let translate = Action::Translate {
            code: "en".into(),
            label: None,
        };
        let light = ("I has went to the office.", "I went to the office.");
        let short = ("Its you're turn know.", "It's your turn now.");
        let new = ("What is the capital of France?", "Paris.");
        for (action, (source, first), opens, offered) in [
            (&Action::FixGrammar, light, true, true),
            (&Action::FixGrammar, short, true, true),
            (&Action::FixGrammar, new, false, true),
            (&Action::Rewrite, light, true, true),
            (&Action::Rewrite, short, false, true),
            (&custom, light, false, true),
            (&custom, new, false, false),
            (&translate, light, false, false),
        ] {
            let draft = Draft::new(action, source, first);
            let case = format!("{action:?} {source}");
            assert_eq!(draft.changes, opens, "{case}");
            let compared = draft.compared_with(source, first);
            assert_eq!(compared.is_some(), offered, "{case}");
            assert!(compared.is_none_or(|(with, _)| with == source));
        }
    }

    /// A refined text and its edits against the text it was made from.
    #[test]
    fn a_refined_text_is_compared_with_the_one_before() {
        let mut draft = Draft::new(&Action::FixGrammar, "a source", FIRST);
        let with = |draft: &Draft| {
            let compared = draft.compared_with("a source", FIRST);
            compared.map(|(with, _)| with.to_string()).unwrap()
        };
        draft.edit(FIRST, "edited");
        assert_eq!(with(&draft), "a source");
        draft.push("shorter".into(), true);
        assert_eq!(with(&draft), "edited");
        draft.edit(FIRST, "shorter, edited");
        assert_eq!(with(&draft), "edited");
        draft.show(0);
        assert_eq!(with(&draft), "a source");
    }

    #[test]
    fn typing_makes_one_version() {
        let mut draft = Draft::default();
        assert_eq!(draft.text(FIRST), FIRST);
        draft.edit(FIRST, FIRST);
        assert!(draft.newer.is_empty(), "nothing was changed");

        let field = draft.field_id();
        for text in ["firs", "fir", "fir!"] {
            draft.edit(FIRST, text);
            assert_eq!(draft.field_id(), field, "one field, one undo history");
        }
        assert_eq!(texts(&draft), ["fir!"]);
        assert_eq!(draft.text(FIRST), "fir!");
    }

    #[test]
    fn an_edit_that_was_taken_back_leaves_no_version() {
        let mut draft = edited(&["firs", FIRST]);
        draft.editing = true;
        draft.close_editor(FIRST);
        assert!(draft.newer.is_empty() && !draft.editing);
        assert_eq!(draft.text(FIRST), FIRST);

        let mut draft = edited(&["firs"]);
        draft.close_editor(FIRST);
        assert_eq!((texts(&draft), draft.shown), (vec!["firs"], 1));
    }

    #[test]
    fn editing_an_older_version_loses_none() {
        let mut draft = edited(&["second"]);
        draft.push("third, refined".into(), true);
        let field = draft.field_id();
        draft.show(1);
        assert_ne!(draft.field_id(), field);
        draft.edit(FIRST, "second, better");
        assert_eq!(
            texts(&draft),
            ["second", "third, refined", "second, better"]
        );
        assert_eq!((draft.shown, draft.newer[2].made_from), (3, 1));
        assert_eq!(draft.edited_from(), 0, "an edit of an edit of the first");
        draft.show(2);
        assert_eq!(draft.edited_from(), 2);

        // The first result again, and an edit that is taken back.
        draft.show(0);
        draft.edit(FIRST, "x");
        draft.edit(FIRST, FIRST);
        draft.close_editor(FIRST);
        assert_eq!((draft.newer.len(), draft.shown), (3, 0));
    }

    #[test]
    fn a_refined_text_is_not_overwritten_by_an_edit() {
        let mut draft = Draft::default();
        draft.push("shorter".into(), true);
        draft.edit(FIRST, "shorter still");
        assert_eq!(texts(&draft), ["shorter", "shorter still"]);
        assert_eq!(draft.newer[1].made_from, 1);
    }

    #[test]
    fn the_letter_always_returns() {
        let press = |draft: &mut Draft| {
            let to = match draft.switches_to_next() {
                true => Some(draft.shown + 1),
                false => draft.shown.checked_sub(1),
            };
            if let Some(to) = to {
                draft.show(to);
            }
        };
        let mut draft = Draft::default();
        press(&mut draft);
        assert_eq!(draft.shown, 0, "there is only one");
        for text in ["a", "b", "c"] {
            draft.push(text.into(), true);
        }
        for start in (0..=3).rev() {
            // By the buttons, one at a time.
            while draft.shown != start {
                draft.show(draft.shown - 1);
            }
            press(&mut draft);
            assert_ne!(draft.shown, start);
            press(&mut draft);
            assert_eq!(draft.shown, start);
        }
        // Something new is the newest: back from it.
        draft.show(1);
        draft.edit(FIRST, "a, edited");
        assert!(!draft.switches_to_next());
    }

    #[test]
    fn each_version_has_a_field_of_its_own() {
        let mut draft = edited(&["a"]);
        draft.push("b".into(), true);
        draft.push("c".into(), true);
        let ids: std::collections::HashSet<_> = (0..=3)
            .map(|version| {
                draft.show(version);
                draft.field_id()
            })
            .collect();
        assert_eq!(ids.len(), 4);
        // Going back and forth takes the same field again.
        draft.show(3);
        assert!(ids.contains(&draft.field_id()));
        // Another result, another session.
        assert_ne!(Draft::default().field_id(), Draft::default().field_id());
    }
}
