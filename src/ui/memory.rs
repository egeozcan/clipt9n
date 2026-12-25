//! The Translation memory window: the switch, what is stored, and deleting
//! it. An editor window like History, whose rows and keys it shares.
//! Changes apply at once; `src/app/memory.rs` makes them.

use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{vec2, Align, FontSelection, Layout, Role, Sense, Stroke, WidgetInfo};

use super::history::{self, HistoryCommand, HistoryFocus, RowText, LIST_PAD, ROW_HEIGHT};
use super::result::{ADD, DISMISS};
use crate::glossary::language_name_iso2;
use crate::memory::choose::{is_example, PER_REQUEST};
use crate::memory::{Entry, Kind as EntryKind, MemoryError, Recipient, Suggestion};
use crate::ui::theme::{self, space, text, RADIUS_CARD};
use crate::ui::widgets::{self, Icon, Kind, Tone};

/// Whether the memory is on, and what is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Off {
        stored: usize,
    },
    /// The file is being opened. The keychain may ask the user first.
    Opening,
    TurningOff,
    /// Everything is being deleted, while the memory is `on` or not. The
    /// window says that nothing is stored when that is so.
    Deleting {
        on: bool,
    },
    On {
        stored: usize,
    },
    /// The user has it on, but it can't be used now.
    Paused(MemoryError),
}

impl Default for Status {
    fn default() -> Self {
        Self::Off { stored: 0 }
    }
}

impl Status {
    /// For Settings: "On, 124 stored".
    pub fn summary(&self) -> String {
        match self {
            Self::Off { stored: 0 } => "Off".into(),
            Self::Off { stored } => format!("Off, {stored} still stored"),
            Self::Opening => "On".into(),
            Self::TurningOff => "Turning off…".into(),
            Self::Deleting { .. } => "Deleting…".into(),
            Self::On { stored } => format!("On, {stored} stored"),
            Self::Paused(_) => "Paused".into(),
        }
    }

    fn is_on(&self) -> bool {
        !matches!(
            self,
            Self::Off { .. } | Self::TurningOff | Self::Deleting { on: false }
        )
    }

    /// Something is being done with the file.
    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Opening | Self::TurningOff | Self::Deleting { .. }
        )
    }

    /// How many entries are known to be stored.
    pub fn stored(&self) -> usize {
        match self {
            Self::Off { stored } | Self::On { stored } => *stored,
            _ => 0,
        }
    }
}

/// What the user wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    TurnOn,
    TurnOff,
    Delete,
}

/// What came of the last click, where the state doesn't show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// It couldn't be done, and nothing has changed.
    Refused(Attempt, MemoryError),
    Deleted,
    /// Everything is deleted, but there is no new key.
    DeletedAndOff(MemoryError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    DeleteAll,
    StartAgain,
}

#[derive(Debug, Default, Clone)]
pub struct MemoryModel {
    pub status: Status,
    pub notice: Option<Notice>,
    /// How many deleted entries Undo brings back.
    pub deleted: usize,
    /// Which entries these are, for the app to tell when there are others.
    pub seen: Option<(u64, u64)>,
    entries: Vec<(i64, Arc<Entry>)>,
    query: String,
    /// Those that the window was opened for.
    only: Option<Only>,
    /// Those of `entries` that fit `query` and `only`, by position.
    shown: Vec<usize>,
    selected: Option<i64>,
    /// Terms for the glossary, the most frequent first.
    pub suggestions: Vec<Suggestion>,
    pub examples: Examples,
    pub question: Option<Question>,
    /// Where the focus was at the end of the last pass, for
    /// [`history::route_keys`].
    pub focus: HistoryFocus,
    // For the next pass only.
    focus_search: bool,
    scroll_to_selected: bool,
    focus_selected_row: bool,
    last_delete_at: Option<f64>,
    /// The suggestion whose Dismiss had the focus, and its row.
    dismiss_has_focus: Option<(egui::Id, usize)>,
    bar: BarState,
}

/// Sending corrections along as examples.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Examples {
    pub on: bool,
    /// The service that translations are made with now.
    pub address: String,
    /// How many corrections can be examples.
    pub stored: usize,
    /// Those of them that were made with another service or API key.
    pub others: usize,
}

/// Some entries that the user wants to see.
#[derive(Debug, Clone)]
struct Only {
    ids: Vec<i64>,
    /// "for this text"
    what: &'static str,
    on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryOutcome {
    Close,
    TurnOn,
    TurnOff,
    /// Whether corrections may go along as examples.
    SendExamples(bool),
    TryAgain,
    /// Delete a file that can't be read, and begin a new one.
    StartAgain,
    DeleteAll,
    Delete(i64),
    Undo,
    /// By its place in [`MemoryModel::suggestions`].
    AddToGlossary(usize),
    Dismiss(usize),
}

impl MemoryModel {
    /// A question is open: it has all keys, and closing waits for it.
    pub fn has_modal(&self) -> bool {
        self.question.is_some()
    }

    /// `entries`: the latest first. A deleted selection moves to the entry
    /// that takes its place.
    pub fn set_entries(&mut self, mut entries: Vec<(i64, Arc<Entry>)>) {
        // A text before its sentences.
        entries.sort_by_key(|(id, entry)| (std::cmp::Reverse(entry.from.unwrap_or(*id)), *id));
        let at = self.position();
        self.entries = entries;
        self.search();
        if self.position().is_none() {
            let last = self.shown.len().checked_sub(1);
            let place = last.map(|last| self.shown[at.unwrap_or(0).min(last)]);
            self.selected = place.map(|n| self.entries[n].0);
            self.scroll_to_selected = true;
        }
    }

    /// Show only these entries, until the user takes the tick away.
    pub fn show_only(&mut self, what: &'static str, ids: &[i64]) {
        self.only = Some(Only {
            ids: ids.to_vec(),
            what,
            on: true,
        });
        self.search();
        if let Some(n) = self.shown.first() {
            self.select(self.entries[*n].0);
        }
    }

    /// How many of those the window was opened for are there.
    fn count_only(&self) -> usize {
        let is_there = |id: &&i64| self.entries.iter().any(|(there, _)| there == *id);
        let ids = self.only.iter().flat_map(|only| &only.ids);
        ids.filter(is_there).count()
    }

    /// Count the corrections that can be examples. `to`: the service that is
    /// used now.
    pub fn count_examples(&mut self, to: &Recipient) {
        let all = self.entries.iter().map(|(_, entry)| entry);
        let all: Vec<_> = all.filter(|entry| is_example(entry)).collect();
        self.examples.stored = all.len();
        let others = all.iter().filter(|entry| !entry.made_by.same(to));
        self.examples.others = others.count();
    }

    /// Go to an entry, also with the focus.
    pub fn select(&mut self, id: i64) {
        self.selected = Some(id);
        self.scroll_to_selected = true;
        self.focus_selected_row = true;
        self.keep_selection_in_view();
    }

    pub fn selected(&self) -> Option<(i64, &Arc<Entry>)> {
        let at = self.position()?;
        let (id, entry) = &self.entries[self.shown[at]];
        Some((*id, entry))
    }

    /// Of the selection, among those that are shown.
    fn position(&self) -> Option<usize> {
        let id = self.selected?;
        self.shown.iter().position(|n| self.entries[*n].0 == id)
    }

    fn search(&mut self) {
        let query = self.query.trim().to_lowercase();
        let only = self.only.as_ref().filter(|only| only.on);
        // Without any of them, there would be nothing to see.
        let only = only.filter(|_| self.count_only() > 0);
        let fits = |id: &i64, entry: &Entry| {
            let parts = [&entry.source, &entry.target, &entry.label];
            only.is_none_or(|only| only.ids.contains(id))
                && (query.is_empty() || parts.iter().any(|s| s.to_lowercase().contains(&query)))
        };
        let shown = self.entries.iter().enumerate();
        self.shown = shown
            .filter(|(_, (id, entry))| fits(id, entry))
            .map(|(n, _)| n)
            .collect();
    }

    fn keep_selection_in_view(&mut self) {
        if self.position().is_none() {
            self.selected = self.shown.first().map(|n| self.entries[*n].0);
        }
    }

    fn set_query(&mut self, query: &str) {
        query.clone_into(&mut self.query);
        self.search();
        self.keep_selection_in_view();
        self.scroll_to_selected = true;
    }
}

/// Apply a command that [`history::route_keys`] took out of the input. Enter
/// copies in History; here there is nothing to copy.
pub fn apply_command(
    ctx: &egui::Context,
    model: &mut MemoryModel,
    command: HistoryCommand,
) -> Option<MemoryOutcome> {
    match command {
        HistoryCommand::Move(by) => {
            let last = model.shown.len().checked_sub(1)?;
            let at = model.position().unwrap_or(0);
            let to = at.saturating_add_signed(by as isize).min(last);
            model.selected = Some(model.entries[model.shown[to]].0);
            model.scroll_to_selected = true;
            model.focus_selected_row = model.focus == HistoryFocus::List;
            None
        }
        HistoryCommand::CopyResult | HistoryCommand::CopySource => None,
        HistoryCommand::FocusSearch => {
            model.focus_search = true;
            None
        }
        HistoryCommand::Undo => (model.deleted > 0).then_some(MemoryOutcome::Undo),
        HistoryCommand::Delete => delete_gesture(ctx, model, false),
        HistoryCommand::Escape if model.query.is_empty() => Some(MemoryOutcome::Close),
        HistoryCommand::Escape => {
            model.set_query("");
            None
        }
    }
}

/// No question: Undo brings it back.
fn delete_gesture(
    ctx: &egui::Context,
    model: &mut MemoryModel,
    multi_click: bool,
) -> Option<MemoryOutcome> {
    let (id, _) = model.selected()?;
    if history::repeats_gesture(ctx, &mut model.last_delete_at, multi_click) {
        return None;
    }
    model.focus_selected_row = model.focus == HistoryFocus::List;
    Some(MemoryOutcome::Delete(id))
}

fn search_id() -> egui::Id {
    egui::Id::unique("clipt9n.memory.search")
}

/// "2 earlier corrections": what goes along with a text.
pub fn earlier_corrections(n: usize) -> String {
    match n {
        1 => "1 earlier correction".into(),
        n => format!("{n} earlier corrections"),
    }
}

fn translations(n: usize) -> String {
    match n {
        1 => "1 translation".into(),
        n => format!("{n} translations"),
    }
}

/// Why it is paused, for the user. The details are in the log.
pub fn paused(why: &MemoryError) -> &'static str {
    match why {
        MemoryError::InUse => "Paused: another clipt9n is using it.",
        MemoryError::Keychain(_) => {
            "Paused: the system's keychain can't be read. Translating works as usual, \
             without memory."
        }
        MemoryError::Unreadable => "The stored translations can't be read any more.",
        MemoryError::Newer => {
            "Paused: a newer version of clipt9n stored these translations. Update clipt9n \
             to use them."
        }
        MemoryError::Full => {
            "Paused: the disk is full. Make room and try again. Translating works as usual, \
             without memory."
        }
        MemoryError::File(_) => {
            "Paused: its file can't be read or written. Translating works as usual, \
             without memory."
        }
    }
}

/// What a notice says.
pub fn notice(notice: &Notice) -> (Tone, String) {
    match notice {
        Notice::Refused(Attempt::TurnOff, MemoryError::InUse) => (
            Tone::Bad,
            "Memory can't be turned off while another clipt9n is using it. Turn it off there, \
             or close that one and try again."
                .to_owned(),
        ),
        Notice::Refused(Attempt::TurnOff, MemoryError::Newer) => (
            Tone::Bad,
            "Memory can't be turned off here, because a newer version of clipt9n stored the \
             translations. Update clipt9n first."
                .to_owned(),
        ),
        Notice::Refused(Attempt::TurnOff, MemoryError::Unreadable) => (
            Tone::Bad,
            "Memory can't be turned off, because its file is damaged. Delete all and start \
             again, then turn it off."
                .to_owned(),
        ),
        Notice::Refused(attempt, why) => {
            let mut said = match why {
                MemoryError::Keychain(_) => "Your system's keychain isn't available, so \
                                             translations can't be stored encrypted."
                    .to_owned(),
                MemoryError::Full => "The disk is full.".to_owned(),
                MemoryError::File(why) => format!("The file can't be written: {why}."),
                MemoryError::InUse => "Another clipt9n is using it.".to_owned(),
                other => paused(other).to_owned(),
            };
            said.push_str(match attempt {
                Attempt::TurnOn => " Memory stays off.",
                Attempt::TurnOff => " Memory is still on.",
                Attempt::Delete => " Nothing was deleted.",
            });
            (Tone::Bad, said)
        }
        Notice::Deleted => (Tone::Good, "Everything is deleted.".to_owned()),
        Notice::DeletedAndOff(MemoryError::Keychain(_)) => (
            Tone::Warn,
            "Everything is deleted. Your system's keychain isn't available, so memory is \
             off now."
                .to_owned(),
        ),
        Notice::DeletedAndOff(_) => (
            Tone::Warn,
            "Everything is deleted. The file for new translations can't be written, so \
             memory is off now."
                .to_owned(),
        ),
    }
}

/// Where the text of the switch begins.
const SWITCH_INDENT: f32 = 24.0;
/// The least the list and the detail get. In a smaller window everything
/// scrolls.
const MIN_ENTRIES: f32 = 260.0;

/// Paint the window. Returns what a click asked for; keys come through
/// [`apply_command`]. Focus order: switch, search, list, detail, footer.
pub fn draw(ui: &mut egui::Ui, model: &mut MemoryModel) -> Option<MemoryOutcome> {
    let ctx = &ui.ctx().clone();
    let mut outcome = None;
    let mut focus = Focus::default();
    let in_list = model.focus == HistoryFocus::List && model.selected().is_some();
    let delete_hint = [("Backspace", "delete")];
    let hints: &[widgets::Hint<'_>] = if in_list { &delete_hint } else { &[] };
    let mut clicked = None;
    if model.deleted == 0 && model.bar.undo_has_focus {
        // Undo is gone, and the focus was on it.
        model.focus_selected_row = true;
    }
    let bar = Bar {
        can_delete: model.selected().is_some(),
        can_delete_all: model.status.stored() > 0,
        deleted: model.deleted,
    };
    let mut bar_state = std::mem::take(&mut model.bar);
    widgets::transient_window(ui, |ui| {
        widgets::with_footer(
            ui,
            hints,
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("clipt9n.memory.body")
                    .auto_shrink([false, false])
                    .show_viewport(ui, |ui, viewport| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: space::L as i8,
                                right: space::L as i8,
                                top: space::L as i8,
                                bottom: space::M as i8,
                            })
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing = vec2(space::S, 0.0);
                                let bottom =
                                    ui.min_rect().top() + viewport.height() - space::L - space::M;
                                body(ui, model, bottom, &mut outcome, &mut focus);
                            });
                        widgets::reveal_keyboard_focus(ui);
                    });
            },
            |ui| clicked = bar.show(ui, &mut bar_state),
        );
    });
    model.bar = bar_state;
    match clicked {
        Some(Click::Delete { multi }) => outcome = delete_gesture(ctx, model, multi).or(outcome),
        Some(Click::DeleteAll) => model.question = Some(Question::DeleteAll),
        Some(Click::Undo) => outcome = Some(MemoryOutcome::Undo),
        Some(Click::Close) => outcome = Some(MemoryOutcome::Close),
        None => {}
    }
    if let Some(question) = model.question {
        if let Some(answer) = ask(ctx, model, question) {
            model.question = None;
            outcome = answer;
        }
    }

    model.focus = if model.has_modal() {
        HistoryFocus::Modal
    } else if focus.search {
        HistoryFocus::Search
    } else if focus.list {
        HistoryFocus::List
    } else if ctx.memory(|m| m.focused().is_some()) {
        HistoryFocus::Button
    } else {
        HistoryFocus::Nothing
    };
    outcome
}

#[derive(Default)]
struct Focus {
    search: bool,
    list: bool,
}

fn body(
    ui: &mut egui::Ui,
    model: &mut MemoryModel,
    bottom: f32,
    outcome: &mut Option<MemoryOutcome>,
    focus: &mut Focus,
) {
    let p = theme::palette(ui);
    let mut on = model.status.is_on();
    // Meanwhile nobody can say what a click would do.
    let switch = ui.add_enabled_ui(!model.status.is_busy(), |ui| {
        widgets::checkbox(ui, &mut on, "Remember the texts you copy from Review")
    });
    if switch.inner.changed() {
        *outcome = Some(if on {
            MemoryOutcome::TurnOn
        } else {
            MemoryOutcome::TurnOff
        });
    }
    ui.horizontal(|ui| {
        ui.add_space(SWITCH_INDENT);
        ui.vertical(|ui| {
            ui.add(
                egui::Label::new(
                    text::small(
                        "Keeps them, with their translations, encrypted on this computer. \
                         You can untick this for a single text. Deleted after 12 months \
                         without use.",
                    )
                    .color(p.ink_3),
                )
                .wrap()
                .selectable(false),
            );
        });
    });
    ui.add_space(space::M);
    examples_switch(ui, model, outcome);

    if let Some(said) = &model.notice {
        let (tone, said) = notice(said);
        widgets::banner(ui, tone, &said);
        ui.add_space(space::M);
    }

    match &model.status {
        Status::Off { stored: 0 } => {
            if model.notice.is_none() {
                widgets::empty_state(
                    ui,
                    Icon::Book,
                    "Nothing is stored",
                    "When it is on, the same text is answered at once, and terms you keep \
                     changing are suggested for the glossary. This sends nothing.",
                );
            }
        }
        Status::Off { stored } => {
            let verb = if *stored == 1 { "is" } else { "are" };
            let said = format!("{} {verb} still stored.", translations(*stored));
            widgets::banner(ui, Tone::Neutral, &said);
        }
        Status::Opening => {
            widgets::banner(ui, Tone::Neutral, "Opening…");
        }
        Status::TurningOff => {
            widgets::banner(ui, Tone::Neutral, "Turning off…");
        }
        Status::Deleting { .. } => {
            widgets::banner(ui, Tone::Neutral, "Deleting…");
        }
        Status::Paused(why) => {
            widgets::banner(ui, Tone::Warn, paused(why));
            ui.add_space(space::M);
            match why {
                MemoryError::Unreadable => {
                    ui.horizontal_wrapped(|ui| {
                        // It helps once the user has restored the keychain.
                        if widgets::button(ui, Kind::Secondary, "Try again", None).clicked() {
                            *outcome = Some(MemoryOutcome::TryAgain);
                        }
                        let again = "Delete all and start again";
                        if widgets::button(ui, Kind::DangerGhost, again, None).clicked() {
                            model.question = Some(Question::StartAgain);
                        }
                    });
                }
                MemoryError::Newer => {}
                _ => {
                    if widgets::button(ui, Kind::Secondary, "Try again", None).clicked() {
                        *outcome = Some(MemoryOutcome::TryAgain);
                    }
                }
            }
        }
        Status::On { stored: 0 } => {
            widgets::empty_state(
                ui,
                Icon::Book,
                "Nothing stored yet",
                "Texts you copy from Review appear here.",
            );
        }
        Status::On { .. } => {
            suggestions(ui, model, outcome);
            entries(ui, model, bottom, focus);
        }
    }
}

/// What sending examples means. `address`: the service that is used now.
fn about_examples(examples: &Examples) -> String {
    let Examples {
        address,
        stored,
        others,
        ..
    } = examples;
    let mut said = format!(
        "When a text resembles a sentence you corrected, that sentence and your correction are \
         sent with it: at most {PER_REQUEST} per request, only to the service that translated \
         them ({address})."
    );
    let elsewhere = format!("made with another service or API key and won't go to {address}.");
    let of_today = stored.saturating_sub(*others);
    let applies = match (of_today, others) {
        (0, 0) => String::new(),
        (0, 1) => format!(" The correction already stored was {elsewhere}"),
        (0, n) => format!(" The {n} corrections already stored were {elsewhere}"),
        (1, 0) => " This includes 1 correction already stored.".into(),
        (n, 0) => format!(" This includes {n} corrections already stored."),
        (n, 1) => format!(
            " This includes {n} of {stored} corrections already stored. The other one was \
             {elsewhere}"
        ),
        (n, others) => format!(
            " This includes {n} of {stored} corrections already stored. The other {others} were \
             {elsewhere}"
        ),
    };
    said.push_str(&applies);
    said.push_str(
        "\nRarely, the service may repeat an example instead of translating your text. Check the \
         result.",
    );
    said
}

/// The second switch needs the first.
fn examples_switch(ui: &mut egui::Ui, model: &MemoryModel, outcome: &mut Option<MemoryOutcome>) {
    if !matches!(
        model.status,
        Status::On { .. } | Status::Deleting { on: true }
    ) {
        return;
    }
    let mut on = model.examples.on;
    let switch = ui.add_enabled_ui(!model.status.is_busy(), |ui| {
        widgets::checkbox(ui, &mut on, "Also send similar corrections as examples")
    });
    let about = about_examples(&model.examples);
    ui.ctx().accesskit_node_builder(switch.inner.id, |node| {
        node.set_description(about.as_str());
    });
    if switch.inner.changed() {
        *outcome = Some(MemoryOutcome::SendExamples(on));
    }
    ui.horizontal(|ui| {
        ui.add_space(SWITCH_INDENT);
        ui.vertical(|ui| {
            let about = text::small(about).color(theme::palette(ui).ink_3);
            ui.add(egui::Label::new(about).wrap().selectable(false));
        });
    });
    ui.add_space(space::M);
}

/// How many suggestions there are at a time. The others follow when these
/// are answered.
const SUGGESTED: usize = 3;

/// "German to English"
fn languages(one: &Suggestion) -> String {
    let name = |code: &str| match language_name_iso2(code) {
        Some(name) => name.to_owned(),
        None => code.to_uppercase(),
    };
    format!("{} to {}", name(&one.lang), name(&one.code))
}

fn suggestions(ui: &mut egui::Ui, model: &mut MemoryModel, outcome: &mut Option<MemoryOutcome>) {
    let shown = || model.suggestions.iter().take(SUGGESTED);
    let id = |one: &Suggestion| {
        let Suggestion { source, target, .. } = one;
        let languages = [&one.lang, &one.code];
        egui::Id::unique(("clipt9n.memory.suggestion", languages, source, target))
    };
    // It was dismissed: the focus goes on to the next one, and in the end to
    // what is below.
    let gone = model.dismiss_has_focus.take();
    let gone = gone.filter(|(gone, _)| shown().all(|one| id(one) != *gone));
    let mut focus = gone.map(|(_, row)| row.min(shown().count().saturating_sub(1)));
    let all = model.suggestions.len();
    if all == 0 {
        model.focus_search |= focus.is_some();
        return;
    }
    let p = theme::palette(ui);
    let title = match all {
        0..=SUGGESTED => "Glossary suggestions".to_owned(),
        _ => format!("Glossary suggestions, {SUGGESTED} of {all}"),
    };
    history::section_label(ui, &title);
    ui.add_space(space::XS);
    for (row, one) in shown().enumerate() {
        let terms = format!("{} → {}", one.source, one.target);
        let about = format!("{}, {} corrections", languages(one), one.count);
        let id = id(one);
        let size = vec2(ui.available_width(), theme::control_height(ui.ctx()));
        let place = egui::UiBuilder::new()
            .scope_id(id)
            .max_rect(egui::Rect::from_min_size(ui.cursor().min, size))
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(place, |ui| {
            widgets::text_before_buttons(ui, [ADD, DISMISS].into_iter(), |ui, _| {
                let whole = format!("{terms}, {about}");
                let mut line = LayoutJob::default();
                text::body(&terms).color(p.ink).append_to(
                    &mut line,
                    ui.style(),
                    FontSelection::Default,
                    Align::Center,
                );
                text::small(format!("  {about}")).color(p.ink_3).append_to(
                    &mut line,
                    ui.style(),
                    FontSelection::Default,
                    Align::Center,
                );
                let label = egui::Label::new(line).truncate().selectable(false);
                let label = ui.add(label);
                label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &whole));
                label.on_hover_text(&whole);
            });
            let add = widgets::button(ui, Kind::Ghost, ADD, None)
                .accessible_name(format!("{ADD} {terms}"));
            if add.clicked() {
                *outcome = Some(MemoryOutcome::AddToGlossary(row));
            }
            let dismiss = widgets::button(ui, Kind::Ghost, DISMISS, None)
                .accessible_name(format!("{DISMISS} {terms}"));
            if focus.take_if(|at| *at == row).is_some() {
                widgets::focus_and_reveal(ui, &dismiss);
            }
            if dismiss.has_focus() {
                model.dismiss_has_focus = Some((id, row));
            }
            // The second click of two was meant for the row that is gone.
            if dismiss.clicked() && !(dismiss.double_clicked() || dismiss.triple_clicked()) {
                *outcome = Some(MemoryOutcome::Dismiss(row));
            }
        });
    }
    ui.add_space(space::M);
}

/// Search, list and detail.
fn entries(ui: &mut egui::Ui, model: &mut MemoryModel, bottom: f32, focus: &mut Focus) {
    let p = theme::palette(ui);
    let height = (bottom - ui.cursor().top()).max(MIN_ENTRIES);
    let top = ui.cursor().top();

    let mut query = model.query.clone();
    let hint = "Search stored translations";
    let search = widgets::search_field_with_hint(ui, &mut query, search_id(), hint);
    search.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, hint));
    if std::mem::take(&mut model.focus_search) {
        widgets::focus_and_reveal(ui, &search);
    }
    if query != model.query {
        model.set_query(&query);
    }
    focus.search = search.has_focus();
    ui.add_space(space::M);
    let count = model.count_only();
    if let Some(only) = model.only.as_mut().filter(|_| count > 0) {
        let label = match count {
            1 => format!("Only the one {}", only.what),
            n => format!("Only the {n} {}", only.what),
        };
        if widgets::checkbox(ui, &mut only.on, &label).changed() {
            model.search();
            model.keep_selection_in_view();
            model.scroll_to_selected = true;
        }
        ui.add_space(space::M);
    }

    if model.shown.is_empty() {
        let title = format!("No matches for '{}'", model.query.trim());
        let looks_at = "Search looks at the texts, their translations and the languages.";
        widgets::empty_state(ui, Icon::Search, &title, looks_at);
        ui.vertical_centered(|ui| {
            if widgets::button(ui, Kind::Secondary, "Clear search", None).clicked() {
                model.set_query("");
                model.focus_search = true;
            }
        });
        return;
    }

    let left = top + height - ui.cursor().top();
    let rows = model.shown.len() as f32 * ROW_HEIGHT + 2.0 * LIST_PAD;
    let most = (left * history::LIST_SHARE).max(ROW_HEIGHT + 2.0 * LIST_PAD);
    let scroll_to_selected = std::mem::take(&mut model.scroll_to_selected);
    let focus_selected_row = std::mem::take(&mut model.focus_selected_row);
    let mut clicked = None;
    egui::Frame::new()
        .stroke(Stroke::new(1.0, p.border_soft))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::same(LIST_PAD as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .id_salt("clipt9n.memory.list")
                .max_height(rows.min(most) - 2.0 * LIST_PAD)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for n in &model.shown {
                        let (id, entry) = &model.entries[*n];
                        let selected = model.selected == Some(*id);
                        // One stop for Tab, whatever the number of rows; the
                        // arrow keys go on from there.
                        let sense = if selected {
                            Sense::click()
                        } else {
                            Sense::CLICK
                        };
                        let row = history::list_row(ui, selected, sense, || RowText {
                            pill: kind(entry).into(),
                            text: Some(history::one_line(&entry.source)),
                            time: history::ago_label(entry.created, None),
                        });
                        if row.clicked() {
                            clicked = Some(*id);
                        }
                        if selected && scroll_to_selected {
                            row.scroll_to_me(None);
                        }
                        if selected && focus_selected_row {
                            widgets::focus_and_reveal(ui, &row);
                        }
                        focus.list |= row.has_focus();
                    }
                    widgets::reveal_keyboard_focus(ui);
                });
        });
    if clicked.is_some() {
        model.selected = clicked;
        model.focus_selected_row = true;
        ui.ctx().request_repaint();
    }
    ui.add_space(space::M);
    let left = (top + height - ui.cursor().top()).max(72.0);
    if let Some((id, entry)) = model.selected() {
        detail(ui, id, entry, left);
    }
}

fn kind(entry: &Entry) -> &'static str {
    match (entry.kind, entry.corrected) {
        (EntryKind::Sentence, _) => "Sentence",
        (EntryKind::Whole, true) => "Corrected",
        (EntryKind::Whole, false) => "Confirmed",
    }
}

fn detail(ui: &mut egui::Ui, id: i64, entry: &Entry, height: f32) {
    let p = theme::palette(ui);
    let what = match (entry.kind, entry.corrected) {
        (EntryKind::Sentence, _) => "Corrected sentence",
        (EntryKind::Whole, true) => "Corrected",
        (EntryKind::Whole, false) => "Confirmed, copied without changes",
    };
    let into = match &entry.lang {
        Some(lang) => format!("{} → {}", lang.to_uppercase(), entry.label),
        None => entry.label.clone(),
    };
    let mut about = format!(
        "{what} · {into} · stored {}",
        history::ago_label(entry.created, None)
    );
    if entry.used > entry.created {
        about.push_str(" · used ");
        about.push_str(&history::ago_label(entry.used, None));
    }
    if let (Some(to), Some(at)) = (&entry.sent_to, entry.sent_at) {
        let times = match entry.sent {
            1 => "once".to_owned(),
            n => format!("{n} times, last"),
        };
        let ago = history::ago_label(at, None);
        about.push_str(&format!(" · sent {times} {ago} to {to}"));
    }
    let inner = height - 2.0 * space::M - 2.0;
    egui::Frame::new()
        .fill(p.surface_2)
        .stroke(Stroke::new(1.0, p.border_soft))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(space::L as i8, space::M as i8))
        .show(ui, |ui| {
            // A stop for Tab, where the arrow keys and their neighbours move
            // the text.
            let rect =
                egui::Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), inner));
            let stop = egui::Id::unique("clipt9n.memory.detail.keys");
            let keys = ui.interact(rect, stop, Sense::focusable_noninteractive());
            keys.widget_info(|| WidgetInfo::labeled(Role::ScrollView, true, "Result and source"));
            let by = if keys.has_focus() {
                widgets::scrolled_by_keys(ui.ctx(), stop, inner)
            } else {
                0.0
            };
            widgets::focus_ring(ui, &keys);
            egui::ScrollArea::vertical()
                .id_salt(("clipt9n.memory.detail", id))
                .animated(false)
                .max_height(inner)
                .min_scrolled_height(inner)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if by != 0.0 {
                        ui.scroll_with_delta(vec2(0.0, by));
                    }
                    ui.spacing_mut().item_spacing.y = space::XS;
                    ui.add(egui::Label::new(text::caption(about).color(p.ink_3)).wrap());
                    for (title, words, ink) in [
                        ("Result", &entry.target, p.ink),
                        ("Source", &entry.source, p.ink_2),
                    ] {
                        ui.add_space(space::S);
                        history::section_label(ui, title);
                        let words = text::body(words.as_str()).color(ink);
                        ui.add(egui::Label::new(words).wrap().selectable(true));
                    }
                    widgets::reveal_keyboard_focus(ui);
                });
        });
}

/// The buttons of the footer.
struct Bar {
    can_delete: bool,
    can_delete_all: bool,
    deleted: usize,
}

enum Click {
    Delete { multi: bool },
    DeleteAll,
    Undo,
    Close,
}

/// What the footer keeps from one pass to the next.
#[derive(Debug, Default, Clone)]
struct BarState {
    undo_has_focus: bool,
    delete_has_focus: bool,
    /// Undo was there in the last pass.
    had_undo: bool,
    /// Until then, "Delete all…" ignores the click that was meant for Undo.
    quiet_until: f64,
}

/// How long after Undo is gone.
const QUIET: f64 = 1.5;

/// The same control in every pass, whatever comes and goes beside it: the
/// focus stays on it.
fn fixed<R>(ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let id = egui::Id::unique(("clipt9n.memory.footer", name));
    let place = egui::UiBuilder::new().scope_id(id);
    ui.scope_builder(place, add).inner
}

impl Bar {
    fn show(&self, ui: &mut egui::Ui, state: &mut BarState) -> Option<Click> {
        let mut click = None;
        let now = ui.input(|i| i.time);
        let had_undo = std::mem::replace(&mut state.had_undo, self.deleted > 0);
        state.undo_has_focus = false;
        if self.deleted > 0 {
            let said = match self.deleted {
                1 => "Deleted ·".to_owned(),
                n => format!("{n} deleted ·"),
            };
            let p = theme::palette(ui);
            let said = egui::Label::new(text::small(said).color(p.ink_2)).selectable(false);
            let said = ui.add(said);
            ui.ctx().accesskit_node_builder(said.id, |node| {
                node.set_live(egui::accesskit::Live::Polite);
            });
            let undo = fixed(ui, "undo", |ui| {
                widgets::button(ui, Kind::Ghost, "Undo", None)
            });
            if std::mem::take(&mut state.delete_has_focus) && !self.can_delete {
                // Nothing is left for Delete.
                undo.request_focus();
            }
            state.undo_has_focus = undo.has_focus();
            if undo.clicked() {
                click = Some(Click::Undo);
            }
        } else {
            if had_undo {
                state.quiet_until = now + QUIET;
            }
            let wait = state.quiet_until - now;
            if wait > 0.0 {
                let wait = std::time::Duration::from_secs_f64(wait);
                ui.ctx().request_repaint_after(wait);
            }
            let can_delete_all = self.can_delete_all && wait <= 0.0;
            let all = fixed(ui, "delete all", |ui| {
                let button =
                    |ui: &mut egui::Ui| widgets::button(ui, Kind::DangerGhost, "Delete all…", None);
                ui.add_enabled_ui(can_delete_all, button).inner
            });
            if all.clicked() {
                click = Some(Click::DeleteAll);
            }
        }
        let delete = fixed(ui, "delete", |ui| {
            let button = |ui: &mut egui::Ui| {
                widgets::button(ui, Kind::DangerGhost, "Delete", Some(Icon::Trash))
            };
            ui.add_enabled_ui(self.can_delete, button).inner
        });
        state.delete_has_focus = delete.has_focus();
        if delete.clicked() {
            let multi = delete.double_clicked() || delete.triple_clicked();
            click = Some(Click::Delete { multi });
        }
        let close = fixed(ui, "close", |ui| {
            widgets::button(ui, Kind::Secondary, "Close", None)
        });
        if close.clicked() {
            click = Some(Click::Close);
        }
        click
    }
}

/// `None` while the question is open.
fn ask(
    ctx: &egui::Context,
    model: &MemoryModel,
    question: Question,
) -> Option<Option<MemoryOutcome>> {
    let (title, body, confirm, answer) = match question {
        Question::DeleteAll => (
            "Delete all stored translations?",
            format!(
                "{} will be deleted for good, together with the key. There is no undo.",
                translations(model.status.stored())
            ),
            "Delete all",
            MemoryOutcome::DeleteAll,
        ),
        Question::StartAgain => (
            "Delete all and start again?",
            "The stored translations will be deleted for good, together with the key. If you \
             restored this computer from a backup, restoring the keychain too may bring them \
             back."
                .to_owned(),
            "Delete all",
            MemoryOutcome::StartAgain,
        ),
    };
    match widgets::confirm_modal(
        ctx,
        egui::Id::unique("clipt9n.memory.question"),
        &widgets::Confirm {
            title,
            body: &body,
            confirm,
            cancel: "Cancel",
            danger: true,
        },
    ) {
        widgets::ConfirmOutcome::Open => None,
        widgets::ConfirmOutcome::Cancelled => Some(None),
        widgets::ConfirmOutcome::Confirmed => Some(Some(answer)),
    }
}
