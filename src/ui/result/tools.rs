//! The row of buttons that work on the result, and the letters that press
//! them.

use egui::{
    vec2, Align, Context, Event, FontId, Id, Key, Label, Layout, Modifiers, Popup, Response, Role,
    Ui, WidgetInfo,
};

use super::{Changes, ResultOutcome};
use crate::ui::prompt::destination_galley;
use crate::ui::theme::{self, size, space};
use crate::ui::widgets::{self, Icon, Tool};

/// What can be done with the result besides copying it.
#[derive(Debug, Clone, Default)]
pub struct Tools {
    /// What the text can be compared with.
    pub changes: Option<Changes>,
    /// Where a refinement sends the text.
    pub refine: Refine,
    /// The text is open in the field with this id.
    pub editing: Option<Id>,
    /// The version of the text on screen, counted from 0.
    pub version: usize,
    /// The one from the service that the user made it from, or itself. They
    /// share a place to scroll to: typing doesn't move the text.
    pub edited_from: usize,
    /// The version after it, if there is one.
    pub next: Option<Next>,
    /// The letter for another version goes to the next one, not back.
    pub switches_to_next: bool,
}

/// A change that the service makes to the text on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refinement {
    Shorter,
    MoreFormal,
}

impl Refinement {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shorter => "Shorter",
            Self::MoreFormal => "More formal",
        }
    }
}

/// Whether the service can change the text.
#[derive(Debug, Clone)]
pub enum Refine {
    /// It is sent there ("api.anthropic.com").
    To(String),
    /// Not now, and why.
    Off(String),
}

impl Default for Refine {
    fn default() -> Self {
        Self::Off(String::new())
    }
}

/// Who wrote the version that the user went back from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    User,
    Service,
}

const PREVIOUS: &str = "Previous version";

struct Entry {
    id: Id,
    label: &'static str,
    letter: Option<char>,
    selected: Option<bool>,
    does: ResultOutcome,
    /// Painted instead of the label, which is its accessible name.
    icon: Option<Icon>,
    /// Sends the text, or can't now: see [`Tools::refine`].
    sends: bool,
}

fn button_id(name: &str) -> Id {
    Id::unique(("clipt9n.review.tool", name))
}

impl Tools {
    /// The comparison, if it is on screen. The editor hides it.
    pub(super) fn open_changes(&self) -> Option<&Changes> {
        self.changes
            .as_ref()
            .filter(|changes| changes.open && self.editing.is_none())
    }

    fn entries(&self) -> Vec<Entry> {
        let editing = self.editing.is_some();
        let mut out = Vec::new();
        if self.changes.is_some() {
            let open = self.open_changes().is_some();
            out.push(Entry {
                id: button_id("changes"),
                label: "Changes",
                letter: Some('C'),
                selected: Some(open),
                does: ResultOutcome::Changes(!open),
                icon: None,
                sends: false,
            });
        }
        out.push(Entry {
            id: button_id("edit"),
            label: "Edit",
            letter: Some('E'),
            selected: Some(editing),
            does: ResultOutcome::Edit(!editing),
            icon: None,
            sends: false,
        });
        for (refinement, letter) in [(Refinement::Shorter, 'S'), (Refinement::MoreFormal, 'F')] {
            out.push(Entry {
                id: button_id(refinement.label()),
                label: refinement.label(),
                letter: Some(letter),
                selected: None,
                does: ResultOutcome::Refine(refinement),
                icon: None,
                sends: true,
            });
        }
        if let Some(next) = self.next {
            out.push(Entry {
                id: button_id("next"),
                label: match next {
                    Next::User => "Your edits",
                    Next::Service => "Newer text",
                },
                letter: self.switches_to_next.then_some('B'),
                selected: None,
                does: ResultOutcome::Show(self.version + 1),
                icon: None,
                sends: false,
            });
        }
        if let Some(previous) = self.version.checked_sub(1) {
            out.push(Entry {
                id: button_id("previous"),
                label: PREVIOUS,
                letter: (!self.switches_to_next).then_some('B'),
                selected: None,
                does: ResultOutcome::Show(previous),
                icon: Some(Icon::Undo),
                sends: false,
            });
        }
        out
    }

    /// The buttons in as many lines as `width` takes.
    fn lines(&self, ctx: &Context, width: f32) -> Vec<Vec<Entry>> {
        let mut lines: Vec<Vec<Entry>> = Vec::new();
        let mut used = f32::INFINITY;
        for entry in self.entries() {
            let w = match entry.icon {
                Some(_) => theme::control_height(ctx),
                None => widgets::tool_button_width(ctx, &self.button(&entry)),
            };
            if used + GAP + w > width {
                lines.push(Vec::new());
                used = -GAP;
            }
            used += GAP + w;
            if let Some(line) = lines.last_mut() {
                line.push(entry);
            }
        }
        lines
    }

    fn button(&self, entry: &Entry) -> Tool<'static> {
        Tool {
            label: entry.label,
            letter: entry.letter,
            letter_works: self.editing.is_none() && !self.is_off(entry),
            selected: entry.selected,
        }
    }

    pub(super) fn height(&self, ctx: &Context, width: f32) -> f32 {
        let lines = self.lines(ctx, width).len() as f32;
        lines * (theme::control_height(ctx) + space::XS) - space::XS
    }

    pub(super) fn draw(&self, ui: &mut Ui) -> Option<ResultOutcome> {
        self.keep_focus(ui.ctx());
        let mut clicked = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, space::XS);
            let lines = self.lines(ui.ctx(), ui.available_width());
            for (n, line) in lines.iter().enumerate() {
                ui.horizontal(|ui| {
                    for entry in line {
                        if self.draw_entry(ui, entry).clicked() {
                            clicked = Some(entry.does);
                        }
                    }
                    if n + 1 == lines.len() {
                        self.destination(ui);
                    }
                });
            }
        });
        clicked
    }

    /// Where a refinement sends the text, if there is room behind the
    /// buttons. Their tooltips and descriptions always say it.
    fn destination(&self, ui: &mut Ui) {
        let Refine::To(origin) = &self.refine else {
            return;
        };
        let color = theme::palette(ui).ink_3;
        let full = format!("Sends to {origin}");
        let font = FontId::proportional(size::SMALL);
        let room = ui.available_width() - space::S;
        let mut shown = ui.painter().layout_no_wrap(full.clone(), font, color);
        if shown.size().x > room {
            if room < DESTINATION_MIN {
                return;
            }
            // As in the picker's rows.
            shown = destination_galley(ui, origin, color, room);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = ui.add(Label::new(shown).selectable(false));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &full));
            label.on_hover_text(&full);
        });
    }

    fn is_off(&self, entry: &Entry) -> bool {
        entry.sends && matches!(self.refine, Refine::Off(_))
    }

    fn draw_entry(&self, ui: &mut Ui, entry: &Entry) -> Response {
        if entry.sends {
            let (on, about) = match &self.refine {
                Refine::To(origin) => (true, format!("Sends this text to {origin}")),
                Refine::Off(why) => (false, why.clone()),
            };
            let draw = |ui: &mut Ui| widgets::tool_button(ui, entry.id, &self.button(entry));
            let button = ui.add_enabled_ui(on, draw).inner;
            ui.ctx()
                .accesskit_node_builder(entry.id, |node| node.set_description(about.clone()));
            return button.on_hover_text(&about).on_disabled_hover_text(about);
        }
        let Some(icon) = entry.icon else {
            return widgets::tool_button(ui, entry.id, &self.button(entry));
        };
        let tip = match entry.letter {
            Some(letter) if self.editing.is_none() => format!("{} ({letter})", entry.label),
            _ => entry.label.into(),
        };
        widgets::icon_tool_button(ui, entry.id, icon, entry.label, &tip)
    }

    /// Going to another version can take the button with the focus away. The
    /// one that leads back gets it: with the focus nowhere, the next Enter
    /// would copy.
    fn keep_focus(&self, ctx: &Context) {
        let (next, previous) = (button_id("next"), button_id("previous"));
        let focused = ctx.memory(|m| m.focused());
        let entries = self.entries();
        let shown = |id| entries.iter().any(|entry| entry.id == id);
        for (gone, other) in [(next, previous), (previous, next)] {
            if focused == Some(gone) && !shown(gone) && shown(other) {
                ctx.memory_mut(|m| m.request_focus(other));
            }
        }
    }

    /// The button whose letter was just pressed.
    pub(super) fn typed(&self, ctx: &Context) -> Option<ResultOutcome> {
        if self.editing.is_some() || Popup::is_any_open(ctx) {
            return None;
        }
        let letter = ctx.input(|i| typed_letter(&i.events))?;
        let entries = self.entries();
        let entry = entries.iter().find(|entry| entry.letter == Some(letter))?;
        (!self.is_off(entry)).then_some(entry.does)
    }
}

/// Less room than this leaves too little of an address to know it by.
const DESTINATION_MIN: f32 = 96.0;

/// Space between two buttons. They have no borders, so their labels are
/// further apart.
const GAP: f32 = 2.0;

/// The first letter pressed by itself: no Ctrl, Alt, Cmd or Shift, and no
/// repeat of a key held down. It is what the key wrote that counts, so it
/// is the same letter on every keyboard layout; one without Latin letters
/// has it where the Latin one is, as for Ctrl+C.
fn typed_letter(events: &[Event]) -> Option<char> {
    events.windows(2).find_map(|pair| {
        let [Event::Key {
            key,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
            ..
        }, Event::Text(text)] = pair
        else {
            return None;
        };
        let letter = match key {
            Key::B => 'B',
            Key::C => 'C',
            Key::E => 'E',
            Key::F => 'F',
            Key::S => 'S',
            _ => return None,
        };
        let mut written = text.chars();
        let (Some(c), None) = (written.next(), written.next()) else {
            return None;
        };
        let other_alphabet = c.is_alphabetic() && c >= '\u{370}';
        (c.eq_ignore_ascii_case(&letter) || other_alphabet).then_some(letter)
    })
}

#[cfg(test)]
mod tests {
    use super::super::{draw, typed, ResultModel};
    use super::*;
    use egui_kittest::kittest::{NodeT, Queryable};
    use egui_kittest::Harness;

    type View<'a> = Harness<'a, (ResultModel, Option<ResultOutcome>)>;

    fn view<'a>(tools: Tools, size: egui::Vec2) -> View<'a> {
        let model = ResultModel {
            result_text: "Hello".into(),
            action_label: "Fix grammar".into(),
            source_text: "Hallo".into(),
            source_char_count: 5,
            item_id: 1,
            tools: Some(tools),
            ..Default::default()
        };
        let mut view = Harness::builder()
            .with_context_setup(crate::ui::theme::install)
            .with_size(size)
            .build_ui_state(
                |ui, (model, outcome): &mut (ResultModel, Option<ResultOutcome>)| {
                    let clicked = draw(ui, model);
                    if let Some(new) = clicked.or_else(|| typed(ui.ctx(), model)) {
                        *outcome = Some(new);
                    }
                },
                (model, None),
            );
        view.run();
        view
    }

    /// A press and the text it writes come in one frame.
    fn press(view: &mut View<'_>, key: Key, text: &str) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        let events = [event(true), Event::Text(text.into()), event(false)];
        view.input_mut().events.extend(events);
        view.run();
    }

    const SIZE: egui::Vec2 = vec2(520.0, 420.0);

    #[test]
    fn the_buttons_have_names_states_and_letters() {
        let mut view = view(Tools::default(), SIZE);
        let edit = view.get_by_label("Edit");
        let node = edit.accesskit_node();
        assert_eq!(node.role(), egui::accesskit::Role::Button);
        assert_eq!(node.toggled(), Some(egui::accesskit::Toggled::False));
        assert_eq!(node.data().keyboard_shortcut(), Some("E"));
        assert!(view.query_by_label("Previous version").is_none());

        view.state_mut().0.tools = Some(Tools {
            version: 1,
            next: Some(Next::User),
            switches_to_next: true,
            ..Default::default()
        });
        view.run();
        let shortcut = |view: &View<'_>, label: &str| {
            let node = view.get_by_label(label);
            node.accesskit_node()
                .data()
                .keyboard_shortcut()
                .map(String::from)
        };
        assert_eq!(shortcut(&view, "Your edits").as_deref(), Some("B"));
        view.get_by_label("Your edits").click();
        view.run();
        assert_eq!(view.state().1, Some(ResultOutcome::Show(2)));
        view.get_by_label("Previous version").click();
        view.run();
        assert_eq!(view.state().1, Some(ResultOutcome::Show(0)));
        press(&mut view, Key::B, "b");
        assert_eq!(view.state().1, Some(ResultOutcome::Show(2)));
    }

    #[test]
    fn letters_are_typed_while_the_editor_is_open() {
        let mut view = view(
            Tools {
                editing: Some(Id::unique("field")),
                version: 1,
                ..Default::default()
            },
            SIZE,
        );
        let node = view.get_by_label("Edit");
        let node = node.accesskit_node();
        assert_eq!(node.toggled(), Some(egui::accesskit::Toggled::True));
        assert_eq!(node.data().keyboard_shortcut(), None);
        let field = view.get_by_label("Result");
        assert!(field.is_focused(), "ready to type");
        assert_eq!(
            field.accesskit_node().role(),
            egui::accesskit::Role::MultilineTextInput
        );
        press(&mut view, Key::B, "b");
        assert_eq!(view.state().1, None);
        assert_eq!(view.state().0.result_text, "bHello");
    }

    /// Why a refinement can't be had is said, and its letter does nothing.
    #[test]
    fn a_refinement_says_where_it_sends_or_why_not() {
        let refine = Refine::To("api.anthropic.com".into());
        let mut view = view(
            Tools {
                refine,
                ..Default::default()
            },
            SIZE,
        );
        let described = |view: &View<'_>, label: &str| {
            let node = view.get_by_label(label);
            let node = node.accesskit_node();
            (
                node.is_disabled(),
                node.data().description().unwrap().to_string(),
            )
        };
        let to = "Sends this text to api.anthropic.com".to_string();
        assert_eq!(described(&view, "Shorter"), (false, to.clone()));
        assert_eq!(described(&view, "More formal"), (false, to));
        view.get_by_label("Sends to api.anthropic.com");
        press(&mut view, Key::S, "s");
        let shorter = ResultOutcome::Refine(Refinement::Shorter);
        assert_eq!(view.state().1, Some(shorter));
        press(&mut view, Key::F, "f");
        let formal = ResultOutcome::Refine(Refinement::MoreFormal);
        assert_eq!(view.state().1, Some(formal));

        view.state_mut().1 = None;
        view.state_mut().0.tools = Some(Tools {
            refine: Refine::Off("Too long".into()),
            ..Default::default()
        });
        view.run();
        assert_eq!(described(&view, "Shorter"), (true, "Too long".into()));
        view.get_by_label("Shorter").click();
        press(&mut view, Key::S, "s");
        press(&mut view, Key::F, "f");
        assert_eq!(view.state().1, None);
    }

    /// Where a text goes is on screen also when the row has a way back; it
    /// is shortened there, with both ends left to know it by.
    #[test]
    fn the_address_is_shown_beside_the_way_back() {
        let changes = Changes {
            from: "Hallo".into(),
            mostly_from: 0.5,
            open: false,
        };
        let view = view(
            Tools {
                changes: Some(changes),
                refine: Refine::To("api.anthropic.com".into()),
                version: 1,
                ..Default::default()
            },
            SIZE,
        );
        view.get_by_label("Sends to api.anthropic.com");
        let shown = view.output().shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text().starts_with("→ api.") && text.galley.text().ends_with(".com"))
        });
        assert!(shown);
    }

    /// Without room for the row, a letter doesn't press what isn't there,
    /// and the footer doesn't promise it.
    #[test]
    fn a_hidden_button_has_no_letter() {
        let mut view = view(Tools::default(), vec2(520.0, 200.0));
        assert!(view.query_by_label("Edit").is_none());
        assert!(view.query_by_label("edit").is_none());
        press(&mut view, Key::E, "e");
        assert_eq!(view.state().1, None);

        // Nor are the changes shown, which only it could switch off: Copy
        // copies the text.
        let changes = Changes {
            from: "Hallo".into(),
            mostly_from: 0.5,
            open: true,
        };
        view.state_mut().0.tools.as_mut().unwrap().changes = Some(changes);
        view.run();
        assert!(view.query_by_label("Hello").is_some());

        view.set_size(SIZE);
        view.run();
        assert!(view.query_by_label("Hello").is_none());
        assert!(view.query_by_label("edit").is_some());
        press(&mut view, Key::E, "e");
        assert_eq!(view.state().1, Some(ResultOutcome::Edit(true)));
    }
}
