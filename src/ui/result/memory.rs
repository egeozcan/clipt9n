//! What Review says about the translation memory: one line below the text,
//! or only a tick in the row of the source.
//!
//! A text is remembered only if its tick was on screen
//! ([`memory_seen`]), so where there is no room for one, nothing is stored.

use std::borrow::Cow;

use egui::{vec2, Align, Context, FontId, Id, Label, Layout, Role, Ui, UiBuilder, WidgetInfo};

use super::ResultOutcome;
use crate::memory::Suggestion;
use crate::ui::memory::earlier_corrections;
use crate::ui::theme::{self, size, space, text};
use crate::ui::widgets::{self, Answer, Confirm, Kind};

/// What there is to say. Empty for a text that has nothing to do with it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryRow {
    /// Instead of the long tick.
    pub says: Option<Says>,
    /// Whether the text will be remembered. `None`: it can't be.
    pub tick: Option<bool>,
    /// The question whether to remember texts is open.
    pub question: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Says {
    /// The text wasn't translated now. `stored`: "2 d ago".
    /// `is_on`: the memory can forget it now.
    Saved {
        stored: String,
        is_on: bool,
    },
    /// Earlier corrections went along as examples. `can_show`: some are
    /// still there.
    SentWith {
        count: usize,
        can_show: bool,
    },
    /// The user deleted the saved translation while it was open here.
    /// `can_undo`: it can be brought back.
    Forgotten {
        can_undo: bool,
    },
    /// It may hold a password or a key.
    Secret,
    /// It may hold a mail address or a number of a person.
    Private,
    /// The user often changed something in the same way, in texts like this.
    Often(Suggestion),
    /// The memory is off, and the user just corrected something.
    Ask,
    TurningOn,
}

/// What of a [`MemoryRow`] is on screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Seen {
    pub line: bool,
    /// What [`MemoryRow::says`] is, in the line.
    pub says: bool,
    pub tick: bool,
}

fn seen_id() -> Id {
    Id::unique("clipt9n.review.memory_seen")
}

/// What the last [`super::draw`] had room for.
pub fn memory_seen(ctx: &Context) -> Seen {
    ctx.data(|d| d.get_temp(seen_id())).unwrap_or_default()
}

pub(super) fn keep_seen(ctx: &Context, seen: Seen) {
    ctx.data_mut(|d| d.insert_temp(seen_id(), seen));
}

const TICK: &str = "Remember this translation";
const SHORT_TICK: &str = "Remember";
const AGAIN: &str = "Translate again";
const FORGET: &str = "Forget";
const UNDO: &str = "Undo";
/// Beside the source, instead of the whole sentence.
const NOT_REMEMBERED: &str = "Not remembered";
const SHOW: &str = "Show";
const HOW: &str = "How it works…";
pub(crate) const ADD: &str = "Add to glossary…";
pub(crate) const DISMISS: &str = "Dismiss";

fn text_width(ctx: &Context, text: &str, size: f32) -> f32 {
    let (font, color) = (FontId::proportional(size), egui::Color32::WHITE);
    ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, color))
        .size()
        .x
}

/// How much of it there is room for in the row of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Short {
    Label,
    Box,
    None,
}

/// The box, and the space around it.
const BOX: f32 = 16.0 + space::S;

impl MemoryRow {
    pub(super) fn has_line(&self) -> bool {
        self.says.is_some() || self.tick.is_some()
    }

    /// Whether the line is the tick.
    pub(super) fn has_long_tick(&self) -> bool {
        self.tick.is_some() && self.says.is_none()
    }

    /// Whether the line only takes what the buttons and the text leave: a tick
    /// or what stands for it has another place, and the others can be left out.
    pub(super) fn comes_last(&self) -> bool {
        self.has_long_tick() || self.is_kept_out() || self.can_be_left_out()
    }

    /// A suggestion can wait for the next time, and what went along with the
    /// request was announced before.
    pub(super) fn can_be_left_out(&self) -> bool {
        matches!(self.says, Some(Says::Often(_) | Says::SentWith { .. }))
    }

    fn is_kept_out(&self) -> bool {
        matches!(self.says, Some(Says::Secret | Says::Private))
    }

    /// What has to stand in the row of the source, and the room it takes: the
    /// tick, or that the text isn't remembered. `room` is what is left there:
    /// without enough of it, the tick has no label.
    pub(super) fn short(&self, ctx: &Context, line: bool, room: f32) -> Option<Short> {
        let (label, small) = if self.tick.is_some() && !(line && self.has_long_tick()) {
            (SHORT_TICK, Short::Box)
        } else if self.is_kept_out() && !line {
            (NOT_REMEMBERED, Short::None)
        } else {
            return None;
        };
        let width = match small {
            Short::Box => BOX + text_width(ctx, label, size::BODY),
            _ => space::S + text_width(ctx, label, size::SMALL),
        };
        let least = if small == Short::Box { BOX } else { width };
        match (width <= room, least <= room) {
            (true, _) => Some(Short::Label),
            (_, true) => Some(small),
            _ => None,
        }
    }

    /// What the line shows. Without the row of the source, the tick is more
    /// important than anything the line says: the user has to see it, or the
    /// text isn't remembered.
    pub(super) fn line(&self, source_row: bool) -> Cow<'_, Self> {
        if source_row || self.tick.is_none() {
            return Cow::Borrowed(self);
        }
        Cow::Owned(Self {
            says: None,
            ..self.clone()
        })
    }

    pub(super) fn height(ctx: &Context) -> f32 {
        theme::control_height(ctx)
    }

    /// The line. `address`: where a request goes is on screen, as it is
    /// wherever a button sends something.
    pub(super) fn draw(&self, ui: &mut Ui, address: Option<&str>) -> Option<ResultOutcome> {
        let mut clicked = None;
        let rect = egui::Rect::from_min_size(
            ui.cursor().min,
            vec2(ui.available_width(), Self::height(ui.ctx())),
        );
        let row = UiBuilder::new()
            .scope_id(Id::unique("clipt9n.review.memory"))
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(row, |ui| {
            ui.set_min_height(rect.height());
            ui.spacing_mut().item_spacing.x = space::S;
            let Some(says) = &self.says else {
                clicked = self.tick(ui, TICK);
                return;
            };
            if let Says::Forgotten { can_undo: true } = says {
                // Not at the end of the line, where a second click on "Forget"
                // would undo it. The ids are its own: the tick can be in the
                // row of the source, and is the first there as well.
                let undo = ui.push_id("forgotten", |ui| {
                    says.draw(ui, f32::INFINITY);
                    widgets::button(ui, Kind::Ghost, UNDO, None)
                        .on_hover_text("Puts it back into the translation memory")
                });
                clicked = undo.inner.clicked().then_some(ResultOutcome::UndoForget);
                return;
            }
            let buttons: &[(&str, ResultOutcome)] = match says {
                Says::Saved { is_on: true, .. } => &[
                    (AGAIN, ResultOutcome::TranslateAgain),
                    (FORGET, ResultOutcome::Forget),
                ],
                Says::Saved { .. } => &[(AGAIN, ResultOutcome::TranslateAgain)],
                Says::Often(_) => &[
                    (ADD, ResultOutcome::AddToGlossary),
                    (DISMISS, ResultOutcome::DismissSuggestion),
                ],
                Says::Ask => &[(HOW, ResultOutcome::AskAboutMemory)],
                Says::SentWith { can_show: true, .. } => &[(SHOW, ResultOutcome::ShowSent)],
                Says::SentWith { .. }
                | Says::Forgotten { .. }
                | Says::Secret
                | Says::Private
                | Says::TurningOn => &[],
            };
            let sends = |outcome: &ResultOutcome| *outcome == ResultOutcome::TranslateAgain;
            let buttons = buttons
                .iter()
                .filter(|(_, outcome)| address.is_some() || !sends(outcome));
            let labels = buttons.clone().map(|(label, _)| *label);
            widgets::text_before_buttons(ui, labels, |ui, width| says.draw(ui, width));
            for (label, outcome) in buttons {
                let mut button = widgets::button(ui, Kind::Ghost, label, None);
                let about = match (outcome, address) {
                    (ResultOutcome::TranslateAgain, Some(address)) => {
                        Some(format!("Sends the source to {address}"))
                    }
                    (ResultOutcome::Forget, _) => {
                        Some("Deletes it from the translation memory".to_owned())
                    }
                    (ResultOutcome::AddToGlossary, _) => says.entry(),
                    (ResultOutcome::ShowSent, _) => {
                        let what = match says {
                            Says::SentWith { count: 1, .. } => "it",
                            _ => "them",
                        };
                        Some(format!(
                            "Opens {what} in the translation memory. This text waits in Held work"
                        ))
                    }
                    _ => None,
                };
                if let Some(about) = about {
                    ui.ctx().accesskit_node_builder(button.id, |node| {
                        node.set_description(about.clone());
                    });
                    button = button.on_hover_text(about);
                }
                // It can be where another button was a moment ago.
                let is_second = button.double_clicked() || button.triple_clicked();
                if button.clicked() && !is_second {
                    clicked = Some(*outcome);
                }
            }
        });
        clicked
    }

    /// What [`Self::short`] says has room in the row of the source.
    pub(super) fn draw_short(&self, ui: &mut Ui, short: Short) -> Option<ResultOutcome> {
        if self.tick.is_none() {
            let about = self.says.as_ref()?.texts().0;
            let label = text::small(NOT_REMEMBERED).color(theme::palette(ui).ink_2);
            let label = ui.add(Label::new(label).selectable(false));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &about));
            label.on_hover_text(about);
            return None;
        }
        // The focus stays on it when it moves here.
        let row = UiBuilder::new().scope_id(Id::unique("clipt9n.review.memory"));
        let label = if short == Short::Label {
            SHORT_TICK
        } else {
            ""
        };
        ui.scope_builder(row, |ui| self.tick(ui, label)).inner
    }

    fn tick(&self, ui: &mut Ui, label: &str) -> Option<ResultOutcome> {
        let mut on = self.tick?;
        let tick = widgets::checkbox(ui, &mut on, label);
        tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, TICK));
        let changed = tick.changed();
        let about = "Kept encrypted on this computer when you copy the text";
        tick.on_hover_text(match label {
            "" => format!("{TICK}\n{about}"),
            _ => about.to_owned(),
        });
        changed.then_some(ResultOutcome::Remember(on))
    }

    /// The question, if it is open.
    pub(super) fn ask(&self, ctx: &Context) -> Option<ResultOutcome> {
        let since = Id::unique("clipt9n.review.question_since");
        if !self.question {
            ctx.data_mut(|d| d.remove::<f64>(since));
            return None;
        }
        let (now, is_held) = ctx.input(|i| {
            let keys = [egui::Key::Enter, egui::Key::Space];
            (i.time, keys.iter().any(|key| i.key_down(*key)))
        });
        // A key that is still down repeats.
        let is_unread = ctx.data_mut(|d| {
            let since: &mut f64 = d.get_temp_mut_or(since, now);
            let is_unread = now - *since < UNREAD;
            if is_unread && is_held {
                *since = now;
            }
            is_unread
        });
        let question = Confirm {
            title: "Remember the texts you copy here?",
            body: QUESTION,
            confirm: "Turn on",
            cancel: "Not now",
            danger: false,
        };
        let answer = widgets::question_modal(ctx, Id::unique("clipt9n.review.question"), &question);
        // The second half of a double click or press on what opened it is no
        // answer.
        match answer.filter(|_| !is_unread)? {
            Answer::Confirm => Some(ResultOutcome::TurnMemoryOn(true)),
            Answer::Cancel => Some(ResultOutcome::TurnMemoryOn(false)),
            Answer::Close => Some(ResultOutcome::CloseQuestion),
        }
    }
}

/// In so many seconds nobody has read the question.
const UNREAD: f64 = 0.5;

const QUESTION: &str = "clipt9n can keep the texts you copy from this window, with their \
     translations, encrypted on this computer. You can untick this for a single text.\n\n\
     The same text is then answered at once, and terms you keep changing are suggested for the \
     glossary. This sends nothing.\n\n\
     Entries you don't use for 12 months are deleted. You can see and delete them, and turn this \
     on or off later, under Translation memory… in the menu.";

impl Says {
    /// At most `width` wide. A screen reader gets all of it.
    fn draw(&self, ui: &mut Ui, width: f32) {
        let (long, short) = self.texts();
        let fits = text_width(ui.ctx(), &long, size::SMALL) <= width;
        let shown = if fits { &long } else { &short };
        let label = Label::new(text::small(shown).color(theme::palette(ui).ink_2));
        let label = ui.add(label.selectable(false).truncate());
        label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &long));
        if !fits {
            label.on_hover_text(long);
        }
    }

    /// What a suggestion puts into the glossary.
    fn entry(&self) -> Option<String> {
        let Self::Often(Suggestion { source, target, .. }) = self else {
            return None;
        };
        Some(format!("Add to glossary: {source} → {target}"))
    }

    /// In a wide line and in a narrow one.
    fn texts(&self) -> (String, String) {
        let both = |text: &str| (text.to_string(), text.to_string());
        match self {
            Self::Saved { stored, .. } => (
                format!("Your saved translation, stored {stored}. Nothing was sent."),
                "Saved. Nothing was sent.".into(),
            ),
            Self::Forgotten { .. } => both("Deleted from the translation memory"),
            Self::SentWith { count, .. } => {
                let along = earlier_corrections(*count);
                (format!("Sent with {along}."), format!("Sent with {along}"))
            }
            Self::Secret => both("Not remembered: may contain a password or key"),
            Self::Private => (
                "Not remembered: may contain an email address, phone or account number".into(),
                "Not remembered: may contain personal data".into(),
            ),
            Self::Often(one) => {
                let Suggestion { source, target, .. } = one;
                (
                    format!("You often write “{target}” for “{source}”."),
                    format!("{source} → {target}"),
                )
            }
            Self::Ask => both("Remember the texts you copy here?"),
            Self::TurningOn => both("Turning it on…"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{draw, Refine, ResultModel, Tools};
    use super::*;
    use egui::accesskit::{Role as AccessRole, Toggled};
    use egui::{Key, Vec2};
    use egui_kittest::kittest::{by, NodeT, Queryable};
    use egui_kittest::Harness;

    type View<'a> = Harness<'a, (ResultModel, Option<ResultOutcome>)>;

    fn view<'a>(memory: MemoryRow, size: Vec2) -> View<'a> {
        let model = ResultModel {
            result_text: "The contract starts in May.".into(),
            source_text: "Der Vertrag beginnt im Mai.".into(),
            action_label: "Translate to English".into(),
            item_id: 1,
            tools: Some(Tools {
                refine: Refine::To("api.anthropic.com".into()),
                ..Tools::default()
            }),
            memory,
            ..ResultModel::default()
        };
        let mut view = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            // The harness has a margin around the window.
            .with_size(size + Vec2::splat(16.0))
            .build_ui_state(
                |ui, (model, outcome): &mut (ResultModel, Option<ResultOutcome>)| {
                    *outcome = draw(ui, model).or(outcome.take());
                },
                (model, None),
            );
        view.run();
        view
    }

    fn says(says: Says, tick: Option<bool>) -> MemoryRow {
        MemoryRow {
            says: Some(says),
            tick,
            question: false,
        }
    }

    fn saved() -> Says {
        let stored = "2 d ago".into();
        let is_on = true;
        Says::Saved { stored, is_on }
    }

    const USUAL: Vec2 = vec2(520.0, 420.0);
    const SMALL: Vec2 = vec2(416.0, 420.0);

    /// Its name is the same where only "Remember" is written.
    #[test]
    fn the_tick_has_a_name_and_a_state() {
        for (memory, on) in [
            (says(saved(), Some(true)), true),
            (says(saved(), Some(false)), false),
            (
                MemoryRow {
                    tick: Some(true),
                    ..MemoryRow::default()
                },
                true,
            ),
            (
                MemoryRow {
                    tick: Some(false),
                    ..MemoryRow::default()
                },
                false,
            ),
        ] {
            for size in [USUAL, SMALL] {
                let mut view = view(memory.clone(), size);
                let tick = view.get(by().role(AccessRole::CheckBox).label(TICK));
                let state = if on { Toggled::True } else { Toggled::False };
                assert_eq!(tick.accesskit_node().toggled(), Some(state));
                tick.focus();
                view.run();
                view.key_press(Key::Space);
                view.run();
                assert_eq!(view.state().1, Some(ResultOutcome::Remember(!on)));
            }
        }
    }

    #[test]
    fn a_saved_translation_says_that_nothing_was_sent() {
        let said = "Your saved translation, stored 2 d ago. Nothing was sent.";
        for size in [USUAL, SMALL] {
            let mut view = view(says(saved(), None), size);
            view.get(by().role(AccessRole::Label).label(said));
            let again = view.get(by().role(AccessRole::Button).label(AGAIN));
            let about = again.accesskit_node().data().description();
            assert_eq!(about, Some("Sends the source to api.anthropic.com"));
            assert!(again.rect().right() <= size.x + 8.0 - space::L + 0.5);
            again.click();
            view.run();
            assert_eq!(view.state().1, Some(ResultOutcome::TranslateAgain));
            let forget = view.get(by().role(AccessRole::Button).label(FORGET));
            let about = forget.accesskit_node().data().description();
            assert_eq!(about, Some("Deletes it from the translation memory"));
            assert!(forget.rect().right() <= size.x + 8.0 - space::L + 0.5);
            forget.focus();
            view.run();
            view.key_press(Key::Space);
            view.run();
            assert_eq!(view.state().1, Some(ResultOutcome::Forget));

            // Nothing sends without saying where to.
            let off = Refine::Off("No provider is set up".into());
            view.state_mut().0.tools.as_mut().unwrap().refine = off;
            view.run();
            assert!(view.query_by_label(AGAIN).is_none());
            assert!(view.query_by_label(FORGET).is_some());
            assert!(view.query_by_label(said).is_some());

            // Turned off, the memory deletes nothing but everything.
            let stored = "2 d ago".into();
            let is_on = false;
            view.state_mut().0.memory.says = Some(Says::Saved { stored, is_on });
            view.run();
            assert!(view.query_by_label(FORGET).is_none());
            assert!(view.query_by_label(said).is_some());
        }
    }

    #[test]
    fn a_suggestion_has_two_buttons() {
        let one = |instead: &str, target: &str| Suggestion {
            lang: "de".into(),
            code: "en".into(),
            source: "Vertrag".into(),
            target: target.into(),
            instead: instead.into(),
            count: 3,
        };
        for (one, said) in [
            (
                one("contract", "agreement"),
                "You often write “agreement” for “Vertrag”.",
            ),
            (
                one(
                    "Basic Data Protection Ordinance",
                    "Data Protection Regulation",
                ),
                "You often write “Data Protection Regulation” for “Vertrag”.",
            ),
        ] {
            for size in [USUAL, SMALL] {
                let mut view = view(says(Says::Often(one.clone()), Some(true)), size);
                let right = size.x + 8.0 - space::L + 0.5;
                let label = view.get(by().role(AccessRole::Label).label(said)).rect();
                let mut left = label.right();
                for (name, outcome) in [
                    (ADD, ResultOutcome::AddToGlossary),
                    (DISMISS, ResultOutcome::DismissSuggestion),
                ] {
                    let button = view.get(by().role(AccessRole::Button).label(name));
                    assert!(button.rect().left() >= left && button.rect().right() <= right);
                    let entry = format!("Add to glossary: Vertrag → {}", one.target);
                    let about = button.accesskit_node().description();
                    assert_eq!(about, (name == ADD).then_some(entry));
                    left = button.rect().right();
                    button.focus();
                    view.run();
                    view.key_press(Key::Space);
                    view.run();
                    assert_eq!(view.state().1, Some(outcome));
                }
                assert!(memory_seen(&view.ctx).tick, "it stands beside the source");
            }
        }
    }

    #[test]
    fn what_went_along_is_said_and_can_be_seen() {
        for (count, can_show, said) in [
            (2, true, "Sent with 2 earlier corrections."),
            (1, true, "Sent with 1 earlier correction."),
            // Deleted since.
            (2, false, "Sent with 2 earlier corrections."),
        ] {
            for size in [USUAL, SMALL] {
                let sent = Says::SentWith { count, can_show };
                let mut view = view(says(sent, Some(true)), size);
                view.get(by().role(AccessRole::Label).label(said));
                assert!(memory_seen(&view.ctx).tick, "it stands beside the source");
                assert_eq!(view.query_by_label(SHOW).is_some(), can_show);
                if !can_show {
                    continue;
                }
                let show = view.get(by().role(AccessRole::Button).label(SHOW));
                let about = show.accesskit_node().description();
                let what = if count == 1 { "it" } else { "them" };
                let leads =
                    format!("Opens {what} in the translation memory. This text waits in Held work");
                assert_eq!(about.as_deref(), Some(leads.as_str()));
                show.focus();
                view.run();
                view.key_press(Key::Space);
                view.run();
                assert_eq!(view.state().1, Some(ResultOutcome::ShowSent));
            }
        }
    }

    #[test]
    fn what_is_not_remembered_is_said_without_a_tick() {
        for (why, said) in [
            (
                Says::Secret,
                "Not remembered: may contain a password or key",
            ),
            (
                Says::Private,
                "Not remembered: may contain an email address, phone or account number",
            ),
        ] {
            for size in [USUAL, SMALL] {
                let view = view(says(why.clone(), None), size);
                view.get(by().role(AccessRole::Label).label(said));
                assert!(view.query_by_label(TICK).is_none());
                assert!(!memory_seen(&view.ctx).tick);
            }
        }
    }

    #[test]
    fn the_question_is_answered_in_a_dialog() {
        let mut view = view(says(Says::Ask, None), SMALL);
        view.get_by_label(HOW).click();
        view.run();
        assert_eq!(view.state().1, Some(ResultOutcome::AskAboutMemory));
        let open = |view: &mut View<'_>| {
            view.state_mut().1 = None;
            view.state_mut().0.memory.question = false;
            view.run();
            view.state_mut().0.memory.question = true;
            // Long enough to read it.
            view.run_steps(4);
        };
        open(&mut view);
        for name in [
            "Remember the texts you copy here?",
            QUESTION,
            "Not now",
            "Turn on",
        ] {
            let mut shown = view.get_all_by_label(name).map(|node| node.rect());
            let last = shown.next_back().unwrap();
            let window = egui::Rect::from_min_size(egui::pos2(8.0, 8.0), SMALL);
            assert!(window.contains_rect(last), "{name}: {last:?}");
        }
        assert!(view.get_by_label("Not now").is_focused(), "the safe answer");
        view.key_press(Key::Escape);
        view.run();
        assert_eq!(view.state().1, Some(ResultOutcome::CloseQuestion));
        for (answer, on) in [("Not now", false), ("Turn on", true)] {
            open(&mut view);
            view.get_by_label(answer).click();
            view.run();
            assert_eq!(view.state().1, Some(ResultOutcome::TurnMemoryOn(on)));
        }
        // What is behind it does nothing.
        open(&mut view);
        view.get_by_label("Discard").click();
        view.run();
        assert_eq!(view.state().1, Some(ResultOutcome::CloseQuestion));
    }

    /// The second click of a double click, and a key that is held down.
    #[test]
    fn what_opened_the_question_does_not_answer_it() {
        let mut view = view(says(Says::Ask, None), USUAL);
        view.step();
        let how = view.get_by_label(HOW).rect().center();
        let answers = [how, egui::pos2(12.0, 12.0)];
        view.state_mut().0.memory.question = true;
        view.step();
        let not_now = view.get_by_label("Not now").rect().center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for pos in answers.into_iter().chain([not_now]) {
            view.state_mut().0.memory.question = false;
            view.step();
            view.state_mut().0.memory.question = true;
            view.step();
            view.input_mut().events.push(egui::Event::PointerMoved(pos));
            view.input_mut().events.push(button(pos, true));
            view.input_mut().events.push(button(pos, false));
            view.step();
            assert_eq!(view.state().1, None, "{pos}");
        }

        view.state_mut().0.memory.question = false;
        view.step();
        view.state_mut().0.memory.question = true;
        for _ in 0..12 {
            view.input_mut().events.push(egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            view.step();
        }
        assert_eq!(view.state().1, None, "held for three seconds");
        view.key_up(Key::Enter);
        view.run_steps(4);
        assert_eq!(view.state().1, None);
        view.key_press(Key::Enter);
        view.step();
        assert_eq!(view.state().1, Some(ResultOutcome::TurnMemoryOn(false)));
    }
}
