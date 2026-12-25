//! A result on its way to the clipboard: the versions it went through.
//!
//! Invariant: no version is dropped before the result is copied or
//! discarded. Editing or replacing one makes a new version; all others stay
//! reachable, in the order in which they were last on screen: one step back
//! is what the user saw before.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use super::atomic::fnv1a;
use super::memory::Since;
use super::remember::{Asking, Maker};
use crate::checks::Finding;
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
    /// The versions in the order in which they were last on screen when the
    /// newest was made. Going back and forth doesn't change it. Empty as
    /// long as there is only the first result.
    order: Vec<usize>,
    /// The same as of now.
    visits: Vec<usize>,
    /// The version that was on screen before the user chose the shown one.
    left: Option<usize>,
    /// What was changed is marked in the first result.
    marks: bool,
    /// The first result can be compared with its source, and is rather a new
    /// text if more than this share of the words changed.
    source_limit: Option<f32>,
    /// The text is open for editing.
    pub(super) editing: bool,
    /// The user changed it since then: the shown version is this edit.
    typed: bool,
    /// When the newest version, which the user has changed, is to be
    /// compared with its source again.
    pub(super) check_at: Option<Instant>,
    /// Why the service couldn't change the text, until the user goes on.
    pub(super) failure: Option<String>,
    /// The user doesn't want this text to be remembered.
    pub(super) unticked: bool,
    /// The last text that was on screen with its tick on.
    ticked: Option<Ticked>,
    /// From when until when there was a tick, on or off, as far as known.
    tick_shown: Option<(Instant, Instant)>,
    /// The question whether to remember texts was on screen, unanswered.
    pub(super) asked: bool,
    pub(super) asking: Option<Asking>,
    /// The suggestion for the glossary that was on screen with the text, see
    /// [`super::suggested`].
    pub(super) suggested: Option<u64>,
    session: EditorSession,
}

/// A text that the user saw with its tick on. The tick counts for no other
/// version, whatever makes one, for no other text, and only until something
/// is deleted from the memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Ticked {
    version: usize,
    text: u64,
    since: Since,
}

/// How long a tick has to be there before it counts. Enter in the moment it
/// appears was pressed without having seen it.
pub(super) const TICK_SEEN: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
pub(super) struct Version {
    pub(super) text: String,
    /// The version it was made from, numbered like [`Draft::shown`].
    pub(super) made_from: usize,
    /// What the service was asked for ("Shorter"). `None`: the user wrote it.
    pub(super) refined: Option<String>,
    /// Who translated the source again, if it is that.
    translated: Option<Maker>,
    /// What was changed is marked while it is on screen.
    marks: bool,
    /// What looks damaged in it. `None`: the same as in the version it was
    /// made from.
    findings: Option<Vec<Finding>>,
    /// [`Draft::order`] before it was made.
    order_before: Vec<usize>,
}

/// A text as the editor has it: there a line ends with one character, or
/// deleting it would leave the other.
pub(super) fn editable(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        text.replace("\r\n", "\n").into()
    } else {
        text.into()
    }
}

/// What [`Draft::translated`] is called.
const NEW_TRANSLATION: &str = "New translation";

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
            marks: opens && within,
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

    pub(super) fn version<'a>(&'a self, version: usize, first: &'a str) -> &'a str {
        version
            .checked_sub(1)
            .and_then(|at| self.newer.get(at))
            .map_or(first, |version| &version.text)
    }

    /// The shown text; `first` is the first result.
    pub(super) fn text<'a>(&'a self, first: &'a str) -> &'a str {
        self.version(self.shown, first)
    }

    /// The shown text with its tick on, seen at `since`.
    pub(super) fn tick(&self, first: &str, since: Since) -> Ticked {
        Ticked {
            version: self.shown,
            text: fnv1a(self.text(first).as_bytes()),
            since,
        }
    }

    /// What was drawn at `now`: whether there is a tick, and for what it was
    /// on. Drawn without its mark, it says nothing against
    /// [`Self::set_tick`], which can come from the same frame.
    pub(super) fn saw_tick(&mut self, is_there: bool, ticked: Option<Ticked>, now: Instant) {
        if ticked.is_some() || !is_there {
            self.ticked = ticked;
        }
        let from = self.tick_shown.map_or(now, |(from, _)| from);
        self.tick_shown = is_there.then_some((from, now));
    }

    /// What was drawn last was there until `now`.
    pub(super) fn tick_stayed(&mut self, now: Instant) {
        if let Some((_, until)) = &mut self.tick_shown {
            *until = now;
        }
    }

    /// The window comes back, or has another text.
    pub(super) fn tick_comes_back(&mut self) {
        self.tick_shown = None;
    }

    /// How long the tick still has to be there before it counts.
    pub(super) fn tick_waits(&self) -> Option<Duration> {
        let (from, until) = self.tick_shown?;
        let left = TICK_SEEN.saturating_sub(until - from);
        (!left.is_zero()).then_some(left)
    }

    /// The user set the tick, or took it away.
    pub(super) fn set_tick(&mut self, first: &str, since: Option<Since>, on: bool) {
        self.unticked = !on;
        self.ticked = since.filter(|_| on).map(|since| self.tick(first, since));
    }

    /// Whether the user saw the tick for the shown text, left it on, and
    /// still has everything that the memory had then.
    pub(super) fn is_ticked(&self, first: &str, since: Since) -> bool {
        !self.unticked
            && self.ticked == Some(self.tick(first, since))
            && self.tick_shown.is_some()
            && self.tick_waits().is_none()
    }

    /// Whether the shown text is the first result, unchanged or changed back.
    pub(super) fn is_as_it_came(&self, first: &str) -> bool {
        let shown = self.text(first);
        shown == first || shown == editable(first)
    }

    /// What looks damaged in the shown text; `first` is what does in the
    /// first result.
    pub(super) fn findings<'a>(&'a self, first: &'a [Finding]) -> &'a [Finding] {
        self.findings_of(self.shown, first)
    }

    pub(super) fn findings_of<'a>(
        &'a self,
        mut version: usize,
        first: &'a [Finding],
    ) -> &'a [Finding] {
        while let Some(newer) = version.checked_sub(1).and_then(|at| self.newer.get(at)) {
            if let Some(findings) = &newer.findings {
                return findings;
            }
            version = newer.made_from;
        }
        first
    }

    pub(super) fn set_findings(&mut self, version: usize, findings: Vec<Finding>) {
        if let Some(newer) = version.checked_sub(1).and_then(|at| self.newer.get_mut(at)) {
            newer.findings = Some(findings);
        }
    }

    /// The user changed the shown text to `text`. Returns whether they did.
    pub(super) fn edit(&mut self, first: &str, text: &str) -> bool {
        let now = self.text(first);
        if now == text || editable(now) == text {
            return false;
        }
        if self.typed {
            self.newer[self.shown - 1].text = text.into();
        } else {
            self.push(text.into(), None, self.changes(), None);
            self.typed = true;
        }
        true
    }

    fn push(
        &mut self,
        text: String,
        refined: Option<String>,
        marks: bool,
        findings: Option<Vec<Finding>>,
    ) {
        let made_from = self.shown;
        self.visit(made_from);
        self.shown = self.newer.len() + 1;
        self.visit(self.shown);
        self.newer.push(Version {
            text,
            made_from,
            refined,
            translated: None,
            marks,
            findings,
            order_before: std::mem::replace(&mut self.order, self.visits.clone()),
        });
        self.left = None;
    }

    fn visit(&mut self, version: usize) {
        self.visits.retain(|visited| *visited != version);
        self.visits.push(version);
    }

    /// The service changed the shown text to `text`, asked for `refinement`.
    /// The text is new to the user: it is there to be read, without marks.
    /// `findings` is what looks damaged in it.
    pub(super) fn refined(&mut self, text: String, refinement: &str, findings: Vec<Finding>) {
        self.push(text, Some(refinement.into()), false, Some(findings));
        self.typed = false;
    }

    /// `maker` translated the source again.
    pub(super) fn translated(&mut self, text: String, maker: Maker, findings: Vec<Finding>) {
        self.refined(text, NEW_TRANSLATION, findings);
        if let Some(newest) = self.newer.last_mut() {
            newest.translated = Some(maker);
        }
    }

    /// The translation that the shown version is or was edited from, and who
    /// made it, if that wasn't the first result. `None` if the service
    /// changed the text on the way.
    pub(super) fn translation(&self) -> Option<(usize, Option<&Maker>)> {
        let from = self.edited_from();
        let Some(at) = from.checked_sub(1) else {
            return Some((0, None));
        };
        let maker = self.newer[at].translated.as_ref()?;
        Some((from, Some(maker)))
    }

    /// Close the editor. An edit that was taken back leaves no version.
    pub(super) fn close_editor(&mut self, first: &str) {
        self.editing = false;
        if !std::mem::take(&mut self.typed) {
            return;
        }
        let edit = &self.newer[self.shown - 1];
        if editable(self.version(edit.made_from, first)) == edit.text {
            self.visits.retain(|version| *version != self.shown);
            self.shown = edit.made_from;
            self.check_at = None;
            if let Some(edit) = self.newer.pop() {
                self.order = edit.order_before;
            }
        }
    }

    /// Whether the view that shows what was changed is on. Each version
    /// remembers it.
    pub(super) fn changes(&self) -> bool {
        match self.shown.checked_sub(1) {
            Some(at) => self.newer[at].marks,
            None => self.marks,
        }
    }

    pub(super) fn show_changes(&mut self, on: bool) {
        match self.shown.checked_sub(1) {
            Some(at) => self.newer[at].marks = on,
            None => self.marks = on,
        }
    }

    /// What the shown version is, unless it is the first result.
    pub(super) fn label(&self) -> Option<&str> {
        let version = self.newer.get(self.shown.checked_sub(1)?)?;
        Some(version.refined.as_deref().unwrap_or("Your edit"))
    }

    /// The number of the shown version, counted from 1, if an earlier one has
    /// the same [`Self::label`].
    pub(super) fn number(&self) -> Option<usize> {
        let label = |version: &Version| version.refined.clone();
        let shown = self.shown.checked_sub(1)?;
        let is_same = |version| label(version) == label(&self.newer[shown]);
        let repeats = self.newer[..shown].iter().any(is_same);
        repeats.then_some(self.shown + 1)
    }

    /// The text field for the shown version. It is another one for each
    /// version that is written, so Undo never brings back the text of
    /// another version or result; the first key, which makes the version,
    /// doesn't change it.
    pub(super) fn field_id(&self) -> egui::Id {
        let (version, made_from) = if self.typed {
            (self.shown, self.newer[self.shown - 1].made_from)
        } else {
            (self.newer.len() + 1, self.shown)
        };
        self.session.field_id(("result", version, made_from))
    }

    /// The version from the service that the shown one was edited from, or
    /// the shown one itself.
    pub(super) fn edited_from(&self) -> usize {
        self.service_version(self.shown)
    }

    /// The version from the service that `version` was edited from, or
    /// `version` itself.
    fn service_version(&self, mut version: usize) -> usize {
        while let Some(edit) = version.checked_sub(1).and_then(|at| self.newer.get(at)) {
            if edit.refined.is_some() {
                break;
            }
            version = edit.made_from;
        }
        version
    }

    /// What the editor made, or was closed on, if that is the newest version,
    /// and the version from the service that it was made from.
    pub(super) fn last_edit(&self) -> Option<(usize, usize)> {
        let edit = self.newer.len();
        self.is_edit(edit)
            .then(|| (self.service_version(edit), edit))
    }

    /// The place of `version` in [`Self::order`].
    fn place(&self, version: usize) -> usize {
        let place = self.order.iter().position(|other| *other == version);
        place.unwrap_or_default()
    }

    /// The version that was on screen before the shown one.
    pub(super) fn previous(&self) -> Option<usize> {
        let before = self.place(self.shown).checked_sub(1)?;
        self.order.get(before).copied()
    }

    /// The version that was on screen after the shown one, if the user went
    /// back.
    pub(super) fn next(&self) -> Option<usize> {
        self.order.get(self.place(self.shown) + 1).copied()
    }

    /// Whether the user wrote `version`.
    pub(super) fn is_edit(&self, version: usize) -> bool {
        let newer = version.checked_sub(1).and_then(|at| self.newer.get(at));
        newer.is_some_and(|version| version.refined.is_none())
    }

    pub(super) fn show(&mut self, version: usize) {
        self.typed = false;
        self.left = Some(self.shown);
        self.shown = version.min(self.newer.len());
        self.visit(self.shown);
    }

    /// Whether the letter that switches between two versions goes on to the
    /// next one, not back to the previous: always to the one that was left,
    /// so pressing it twice changes nothing.
    pub(super) fn switches_to_next(&self) -> bool {
        let came_from_before = self
            .left
            .is_some_and(|left| self.place(left) < self.place(self.shown));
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

    /// Whatever makes another text of it, the user hasn't seen that one with
    /// a tick.
    #[test]
    fn a_tick_belongs_to_the_text_it_was_shown_with() {
        type Step = fn(&mut Draft);
        fn maker() -> Maker {
            Maker {
                connection: crate::config::Config::default().connection_id(),
                template: "built-in".into(),
                provider: None,
                before: None,
            }
        }
        let steps: [(&str, Step); 9] = [
            ("first key of an edit", |draft| {
                draft.edit(FIRST, "firstly");
            }),
            ("another key", |draft| {
                draft.edit(FIRST, "first of all");
            }),
            ("refined", |draft| {
                draft.refined("shorter".into(), "Shorter", Vec::new());
            }),
            ("refined, with the same text", |draft| {
                let same = draft.text(FIRST).to_string();
                draft.refined(same, "Shorter", Vec::new());
            }),
            ("refined and edited", |draft| {
                draft.refined("shorter".into(), "Shorter", Vec::new());
                draft.edit(FIRST, "shorter still");
            }),
            ("translated again", |draft| {
                draft.translated("new".into(), maker(), Vec::new());
            }),
            ("another version", |draft| {
                draft.show(usize::from(draft.shown == 0));
            }),
            ("an edit taken back", |draft| {
                draft.edit(FIRST, "gone");
                let before = draft.version(draft.newer[draft.shown - 1].made_from, FIRST);
                let before = before.to_string();
                draft.edit(FIRST, &before);
                draft.close_editor(FIRST);
            }),
            ("an edit after one that was taken back", |draft| {
                draft.edit(FIRST, FIRST);
                draft.close_editor(FIRST);
                draft.edit(FIRST, "third");
            }),
        ];
        let (now, at) = (Since::for_test(1), Instant::now());
        // The first result, an edit of it that is still open, and one of a
        // new translation.
        let mut translated = edited(&["second"]);
        translated.translated("new".into(), maker(), Vec::new());
        translated.edit(FIRST, "new and edited");
        for start in [edited(&[]), edited(&["second"]), translated] {
            for (case, step) in &steps {
                let mut draft = start.clone();
                draft.saw_tick(true, Some(draft.tick(FIRST, now)), at);
                assert!(!draft.is_ticked(FIRST, now), "{case}, too early");
                draft.tick_stayed(at + TICK_SEEN);
                assert!(draft.is_ticked(FIRST, now), "{case}");
                assert!(!draft.is_ticked(FIRST, Since::for_test(2)), "{case}");
                let text = (draft.shown, draft.text(FIRST).to_string());
                step(&mut draft);
                let is_same = text == (draft.shown, draft.text(FIRST).to_string());
                assert_eq!(draft.is_ticked(FIRST, now), is_same, "{case}");
                draft.saw_tick(true, Some(draft.tick(FIRST, now)), at + TICK_SEEN);
                assert!(draft.is_ticked(FIRST, now), "{case}, seen again");
                draft.unticked = true;
                assert!(!draft.is_ticked(FIRST, now), "{case}");
            }
        }
    }

    #[test]
    fn a_tick_counts_once_it_was_there_for_a_moment() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let now = Since::for_test(1);
        let mut draft = edited(&["second"]);
        let on = Some(draft.tick(FIRST, now));
        assert_eq!(draft.tick_waits(), None, "there is none");
        draft.saw_tick(true, on, at(0));
        assert_eq!(draft.tick_waits(), Some(TICK_SEEN));
        draft.tick_stayed(at(200));
        draft.saw_tick(true, on, at(200));
        assert_eq!(draft.tick_waits(), Some(Duration::from_millis(100)));
        assert!(!draft.is_ticked(FIRST, now));
        draft.saw_tick(true, on, at(300));
        assert_eq!(draft.tick_waits(), None);
        assert!(draft.is_ticked(FIRST, now));

        draft.saw_tick(false, None, at(400));
        assert!(!draft.is_ticked(FIRST, now), "it went away");
        draft.saw_tick(true, on, at(500));
        draft.tick_stayed(at(799));
        assert!(!draft.is_ticked(FIRST, now), "and came back");
        draft.tick_stayed(at(800));
        assert!(draft.is_ticked(FIRST, now));
        draft.tick_comes_back();
        assert!(!draft.is_ticked(FIRST, now));
    }

    /// The window can be gone before it is drawn again.
    #[test]
    fn a_tick_counts_as_soon_as_the_user_sets_it() {
        let start = Instant::now();
        let now = Since::for_test(1);
        let mut draft = edited(&["second"]);
        draft.unticked = true;
        draft.saw_tick(true, None, start);
        draft.tick_stayed(start + TICK_SEEN);
        assert!(!draft.is_ticked(FIRST, now));
        draft.set_tick(FIRST, Some(now), true);
        assert!(draft.is_ticked(FIRST, now));
        draft.saw_tick(true, None, start + TICK_SEEN);
        assert!(draft.is_ticked(FIRST, now), "it was drawn before the click");
        draft.set_tick(FIRST, Some(now), false);
        assert!(!draft.is_ticked(FIRST, now));
        draft.set_tick(FIRST, None, true);
        assert!(!draft.is_ticked(FIRST, now), "the memory is off");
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
            assert_eq!(draft.changes(), opens, "{case}");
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
        draft.refined("shorter".into(), "Shorter", Vec::new());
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
        draft.refined("third, refined".into(), "Shorter", Vec::new());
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
        draft.refined("shorter".into(), "Shorter", Vec::new());
        draft.edit(FIRST, "shorter still");
        assert_eq!(texts(&draft), ["shorter", "shorter still"]);
        assert_eq!(draft.newer[1].made_from, 1);
    }

    /// Press the letter that switches between two versions.
    fn switch(draft: &mut Draft) {
        let to = match draft.switches_to_next() {
            true => draft.next(),
            false => draft.previous(),
        };
        if let Some(to) = to {
            draft.show(to);
        }
    }

    #[test]
    fn the_letter_always_returns() {
        let mut draft = Draft::default();
        switch(&mut draft);
        assert_eq!(draft.shown, 0, "there is only one");
        for text in ["a", "b", "c"] {
            draft.refined(text.into(), "Shorter", Vec::new());
        }
        for start in (0..=3).rev() {
            // By the buttons, one at a time.
            while draft.shown != start {
                draft.show(draft.previous().unwrap());
            }
            switch(&mut draft);
            assert_ne!(draft.shown, start);
            switch(&mut draft);
            assert_eq!(draft.shown, start);
        }
        // Something new is the newest: back from it.
        draft.show(1);
        draft.edit(FIRST, "a, edited");
        assert!(!draft.switches_to_next());
        switch(&mut draft);
        assert_eq!(draft.text(FIRST), "a");
    }

    /// All versions from the shown one back.
    fn back(draft: &Draft) -> Vec<&str> {
        let mut at = draft.clone();
        let mut out = vec![draft.shown];
        while let Some(previous) = at.previous() {
            at.show(previous);
            out.push(previous);
        }
        out.iter().map(|v| draft.version(*v, FIRST)).collect()
    }

    /// A text that the user turned down is not what comes before an edit of
    /// the other one.
    #[test]
    fn versions_are_in_the_order_the_user_saw_them() {
        let mut draft = Draft::default();
        draft.refined("short".into(), "Shorter", Vec::new());
        assert_eq!(back(&draft), ["short", FIRST]);
        switch(&mut draft);
        assert_eq!(draft.text(FIRST), FIRST);
        draft.edit(FIRST, "edited");
        draft.close_editor(FIRST);
        assert_eq!(back(&draft), ["edited", FIRST, "short"]);
        // Looking around changes nothing.
        for _ in 0..3 {
            switch(&mut draft);
        }
        draft.show(1);
        draft.show(2);
        assert_eq!(back(&draft), ["edited", FIRST, "short"]);
        // `short` was on screen last, and `FIRST` before `edited` was.
        draft.show(0);
        draft.show(2);
        draft.show(1);
        draft.refined("formal".into(), "More formal", Vec::new());
        assert_eq!(back(&draft), ["formal", "short", "edited", FIRST]);
    }

    /// Whatever the user does: no version gets lost, and the buttons lead to
    /// every one of them.
    #[test]
    fn every_version_stays_reachable() {
        let mut random = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = move |n: u64| {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            random % n
        };
        for _ in 0..500 {
            let mut draft = Draft::default();
            let mut finished: Vec<String> = Vec::new();
            for step in 0..30 {
                match below(6) {
                    0 => draft.refined(format!("refined {step}"), "Shorter", Vec::new()),
                    // Typed and, sometimes, taken back.
                    1 | 2 => {
                        let before = draft.text(FIRST).to_string();
                        draft.edit(FIRST, &format!("edited {step}"));
                        if below(3) == 0 {
                            draft.edit(FIRST, &before);
                        }
                        draft.close_editor(FIRST);
                    }
                    3 => switch(&mut draft),
                    4 => draft.show(draft.previous().unwrap_or(draft.shown)),
                    _ => draft.show(draft.next().unwrap_or(draft.shown)),
                }
                for text in &finished {
                    assert!(texts(&draft).contains(&text.as_str()), "{text}");
                }
                finished = texts(&draft).into_iter().map(String::from).collect();

                let mut from_the_end = draft.clone();
                while let Some(next) = from_the_end.next() {
                    from_the_end.show(next);
                }
                let mut reached = back(&from_the_end);
                reached.sort_unstable();
                let mut all = texts(&draft);
                all.push(FIRST);
                all.sort_unstable();
                assert_eq!(reached, all);
            }
        }
    }

    #[test]
    fn each_opening_of_the_editor_makes_a_version() {
        let mut draft = edited(&["one"]);
        draft.close_editor(FIRST);
        draft.edit(FIRST, "one two");
        draft.close_editor(FIRST);
        assert_eq!(texts(&draft), ["one", "one two"]);
        // Only looked at.
        draft.close_editor(FIRST);
        assert_eq!(back(&draft), ["one two", "one", FIRST]);
        // Taken back.
        draft.edit(FIRST, "x");
        draft.edit(FIRST, "one two");
        draft.close_editor(FIRST);
        assert_eq!(back(&draft), ["one two", "one", FIRST]);
    }

    /// As if it had never been made: the way on is still there.
    #[test]
    fn an_edit_that_was_taken_back_leaves_the_order() {
        let mut draft = Draft::default();
        draft.refined("short".into(), "Shorter", Vec::new());
        draft.show(0);
        draft.edit(FIRST, "x");
        draft.edit(FIRST, FIRST);
        draft.close_editor(FIRST);
        assert_eq!(
            (draft.shown, draft.next(), draft.previous()),
            (0, Some(1), None)
        );
        assert!(draft.switches_to_next());
    }

    #[test]
    fn each_version_remembers_its_marks_and_has_a_name() {
        let mut draft = Draft::new(&Action::FixGrammar, "I has it", "I have it");
        assert!(draft.changes() && draft.label().is_none());
        draft.refined("Have it".into(), "Shorter", Vec::new());
        assert!(!draft.changes(), "it is there to be read");
        assert_eq!(draft.label(), Some("Shorter"));
        draft.show(0);
        assert!(draft.changes(), "as it was left");
        draft.edit(FIRST, "I had it");
        assert!(draft.changes(), "as in what it was made from");
        assert_eq!(draft.label(), Some("Your edit"));
        draft.show_changes(false);
        draft.show(0);
        assert!(draft.changes());
    }

    /// The editor has other line ends. That alone is no edit.
    #[test]
    fn windows_line_ends_are_kept_until_the_text_is_edited() {
        const WINDOWS: &str = "one\r\ntwo";
        let mut draft = Draft::default();
        draft.edit(WINDOWS, &editable(WINDOWS));
        assert!(draft.newer.is_empty());
        draft.edit(WINDOWS, "one!\ntwo");
        draft.edit(WINDOWS, "one\ntwo");
        draft.close_editor(WINDOWS);
        assert!(draft.newer.is_empty(), "taken back");
        assert_eq!(draft.text(WINDOWS), WINDOWS);
    }

    #[test]
    fn each_version_has_a_field_of_its_own() {
        let mut draft = edited(&["a"]);
        draft.refined("b".into(), "Shorter", Vec::new());
        draft.refined("c".into(), "Shorter", Vec::new());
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
