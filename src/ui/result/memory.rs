//! What Review says about the translation memory: one line below the text,
//! or only a tick in the row of the source.
//!
//! A text is remembered only if its tick was on screen
//! ([`memory_seen`]), so where there is no room for one, nothing is stored.

use egui::{vec2, Align, Context, FontId, Id, Label, Layout, Role, Ui, UiBuilder, WidgetInfo};

use super::ResultOutcome;
use crate::memory::Suggestion;
use crate::ui::theme::{self, size, space, text};
use crate::ui::widgets::{self, Confirm, ConfirmOutcome, Kind};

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
    Saved {
        stored: String,
    },
    /// It may hold a password or a key.
    Secret,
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
const HOW: &str = "How it works…";
pub(crate) const ADD: &str = "Add to glossary…";
pub(crate) const DISMISS: &str = "Dismiss";

fn text_width(ctx: &Context, text: &str, size: f32) -> f32 {
    let (font, color) = (FontId::proportional(size), egui::Color32::WHITE);
    ctx.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), font, color))
        .size()
        .x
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

    /// Whether the tick has to stand in the row of the source.
    pub(super) fn needs_short_tick(&self, line: bool) -> bool {
        self.tick.is_some() && !(line && self.has_long_tick())
    }

    pub(super) fn short_tick_width(ctx: &Context) -> f32 {
        BOX + text_width(ctx, SHORT_TICK, size::BODY)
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
            let buttons: &[(&str, ResultOutcome)] = match says {
                Says::Saved { .. } if address.is_some() => {
                    &[(AGAIN, ResultOutcome::TranslateAgain)]
                }
                Says::Often(_) => &[
                    (ADD, ResultOutcome::AddToGlossary),
                    (DISMISS, ResultOutcome::DismissSuggestion),
                ],
                Says::Ask => &[(HOW, ResultOutcome::AskAboutMemory)],
                Says::Saved { .. } | Says::Secret | Says::TurningOn => &[],
            };
            let labels = buttons.iter().map(|(label, _)| *label);
            let (long, short) = says.texts();
            widgets::text_before_buttons(ui, labels, |ui, width| {
                let fits = text_width(ui.ctx(), &long, size::SMALL) <= width;
                let shown = if fits { &long } else { &short };
                let ink = theme::palette(ui).ink_2;
                let label = Label::new(text::small(shown).color(ink))
                    .selectable(false)
                    .truncate();
                let label = ui.add(label);
                label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &long));
                if !fits {
                    label.on_hover_text(&long);
                }
            });
            for (label, outcome) in buttons {
                let mut button = widgets::button(ui, Kind::Ghost, label, None);
                if let (Says::Saved { .. }, Some(address)) = (says, address) {
                    let about = format!("Sends the source to {address}");
                    ui.ctx().accesskit_node_builder(button.id, |node| {
                        node.set_description(about.clone());
                    });
                    button = button.on_hover_text(about);
                }
                if button.clicked() {
                    clicked = Some(*outcome);
                }
            }
        });
        clicked
    }

    /// The tick in the row of the source.
    pub(super) fn draw_short_tick(&self, ui: &mut Ui) -> Option<ResultOutcome> {
        // The focus stays on it when it moves here.
        let row = UiBuilder::new().scope_id(Id::unique("clipt9n.review.memory"));
        ui.scope_builder(row, |ui| self.tick(ui, SHORT_TICK)).inner
    }

    fn tick(&self, ui: &mut Ui, label: &str) -> Option<ResultOutcome> {
        let mut on = self.tick?;
        let tick = widgets::checkbox(ui, &mut on, label);
        tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, TICK));
        let changed = tick.changed();
        tick.on_hover_text("Kept encrypted on this computer when you copy the text");
        changed.then_some(ResultOutcome::Remember(on))
    }

    /// The question, if it is open.
    pub(super) fn ask(&self, ctx: &Context) -> Option<ResultOutcome> {
        if !self.question {
            return None;
        }
        let question = Confirm {
            title: "Remember the texts you copy here?",
            body: QUESTION,
            confirm: "Turn on",
            cancel: "Not now",
            danger: false,
        };
        match widgets::confirm_modal(ctx, Id::unique("clipt9n.review.question"), &question) {
            ConfirmOutcome::Open => None,
            ConfirmOutcome::Confirmed => Some(ResultOutcome::TurnMemoryOn(true)),
            ConfirmOutcome::Cancelled => Some(ResultOutcome::TurnMemoryOn(false)),
        }
    }
}

const QUESTION: &str = "clipt9n can keep the texts you copy from this window, with their \
     translations, encrypted on this computer. You can untick this for a single text.\n\n\
     The same text is then answered at once, and terms you keep changing are suggested for the \
     glossary. This sends nothing.\n\n\
     Entries you don't use for 12 months are deleted. You can see and delete them, or turn this \
     off, under Translation memory… in the menu.";

impl Says {
    /// In a wide line and in a narrow one.
    fn texts(&self) -> (String, String) {
        let both = |text: &str| (text.to_string(), text.to_string());
        match self {
            Self::Saved { stored } => (
                format!("Your saved translation, stored {stored}. Nothing was sent."),
                "Saved translation. Nothing was sent.".into(),
            ),
            Self::Secret => both("Not remembered: may contain a password or key"),
            Self::Often(one) => {
                let Suggestion {
                    instead, target, ..
                } = one;
                (
                    format!("You often change “{instead}” to “{target}”."),
                    format!("“{instead}” → “{target}”"),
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
        Says::Saved { stored }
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

            // Nothing sends without saying where to.
            let off = Refine::Off("No provider is set up".into());
            view.state_mut().0.tools.as_mut().unwrap().refine = off;
            view.run();
            assert!(view.query_by_label(AGAIN).is_none());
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
                "You often change “contract” to “agreement”.",
            ),
            (
                one(
                    "Basic Data Protection Ordinance",
                    "Data Protection Regulation",
                ),
                "You often change “Basic Data Protection Ordinance” to “Data Protection \
                 Regulation”.",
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
    fn what_is_not_remembered_is_said_without_a_tick() {
        let view = view(says(Says::Secret, None), USUAL);
        let said = "Not remembered: may contain a password or key";
        view.get(by().role(AccessRole::Label).label(said));
        assert!(view.query_by_label(TICK).is_none());
        assert!(!memory_seen(&view.ctx).tick);
    }

    #[test]
    fn the_question_is_answered_in_a_dialog() {
        let mut view = view(says(Says::Ask, None), SMALL);
        view.get_by_label(HOW).click();
        view.run();
        assert_eq!(view.state().1, Some(ResultOutcome::AskAboutMemory));
        let open = |view: &mut View<'_>| {
            view.state_mut().1 = None;
            view.state_mut().0.memory.question = true;
            view.run();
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
        assert_eq!(view.state().1, Some(ResultOutcome::TurnMemoryOn(false)));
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
        assert_ne!(view.state().1, Some(ResultOutcome::Discard));
    }
}
