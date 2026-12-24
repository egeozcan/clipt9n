//! The row of buttons that work on the result, and the letters that press
//! them.

use egui::{
    vec2, Align, Context, Event, FontId, Id, Key, Label, Layout, Modifiers, Popup, Response, Role,
    Ui, WidgetInfo,
};

use super::{Changes, ResultOutcome};
use crate::ui::prompt::shortened_galley;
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
    /// What the text on screen is, if not the first result ("Shorter").
    pub shown: Option<String>,
    /// Its number, if an earlier version is called the same.
    pub version: Option<usize>,
    /// The version from the service that the user made it from, or itself.
    /// They share a place to scroll to: typing doesn't move the text.
    pub edited_from: usize,
    /// The version that was on screen before it.
    pub previous: Option<usize>,
    /// The one that came after it, if the user went back.
    pub next: Option<Next>,
    /// The letter for another version goes to the next one, not back.
    pub switches_to_next: bool,
    /// Letters do nothing for a moment: somebody is typing.
    pub waits: bool,
    /// Nor does Enter.
    pub enter_waits: bool,
    /// The source had formatting, and the text on screen is without it.
    pub is_plain: bool,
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

/// The version that the user went back from, by who wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    User(usize),
    Service(usize),
}

/// A letter that has a button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    Does(ResultOutcome),
    /// The button is off.
    Off,
}

const PREVIOUS: &str = "Previous version";
/// Room for a shortened [`Tools::note`].
pub(super) const LEAST_NOTE: f32 = 150.0;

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

/// Which of the buttons there is room for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Shown {
    #[default]
    None,
    /// Those that send nothing: the address has no room, and nothing is sent
    /// without the user seeing where.
    Local,
    All,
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

    fn entries(&self, shown: Shown) -> Vec<Entry> {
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
            let (label, version) = match next {
                Next::User(version) => ("Your edits", version),
                Next::Service(version) => ("Newer text", version),
            };
            out.push(Entry {
                id: button_id("next"),
                label,
                letter: self.switches_to_next.then_some('B'),
                selected: None,
                does: ResultOutcome::Show(version),
                icon: None,
                sends: false,
            });
        }
        if let Some(previous) = self.previous {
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
        out.retain(|entry| match shown {
            Shown::None => false,
            Shown::Local => !entry.sends,
            Shown::All => true,
        });
        out
    }

    /// The buttons in as many lines as `width` takes, and the room that is
    /// left behind the last one.
    fn lines(&self, ctx: &Context, width: f32, shown: Shown) -> (Vec<Vec<Entry>>, f32) {
        let mut lines: Vec<Vec<Entry>> = Vec::new();
        let mut used = f32::INFINITY;
        for entry in self.entries(shown) {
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
        (lines, width - used - GAP)
    }

    fn button(&self, entry: &Entry) -> Tool<'static> {
        Tool {
            label: entry.label,
            letter: entry.letter,
            letter_works: self.editing.is_none() && !self.is_off(entry),
            selected: entry.selected,
        }
    }

    pub(super) fn height(&self, ctx: &Context, width: f32, shown: Shown) -> f32 {
        let lines = self.lines(ctx, width, shown).0.len() as f32;
        lines * (theme::control_height(ctx) + space::XS) - space::XS
    }

    pub(super) fn draw(&self, ui: &mut Ui, shown: Shown) -> Option<ResultOutcome> {
        self.keep_focus(ui.ctx(), shown);
        let mut clicked = None;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, space::XS);
            let (lines, room) = self.lines(ui.ctx(), ui.available_width(), shown);
            for (n, line) in lines.iter().enumerate() {
                ui.horizontal(|ui| {
                    for entry in line {
                        if self.draw_entry(ui, entry).clicked() {
                            clicked = Some(entry.does);
                        }
                    }
                    let is_last = n + 1 == lines.len() && shown == Shown::All;
                    if is_last && self.note_width(ui.ctx()) <= room {
                        self.note(ui);
                    }
                });
            }
        });
        clicked
    }

    /// Where a refinement sends the text, or why there is none now: the
    /// words before an address, and the rest.
    fn note_text(&self) -> (&'static str, &str) {
        match &self.refine {
            Refine::To(origin) => ("Sends to ", origin),
            Refine::Off(why) => ("", why),
        }
    }

    /// Where requests go, if they can be made.
    pub(super) fn address(&self) -> Option<&str> {
        match &self.refine {
            Refine::To(origin) => Some(origin),
            Refine::Off(_) => None,
        }
    }

    pub(super) fn note_width(&self, ctx: &Context) -> f32 {
        let (before, rest) = self.note_text();
        let (font, color) = (FontId::proportional(size::SMALL), egui::Color32::WHITE);
        let text = ctx.fonts_mut(|f| f.layout_no_wrap(format!("{before}{rest}"), font, color));
        space::S + text.size().x
    }

    /// Whether [`Self::note`] still has to be shown in another row: the user
    /// always sees where a button would send the text.
    pub(super) fn needs_room_for_note(&self, ctx: &Context, width: f32) -> bool {
        !self.note_text().1.is_empty()
            && self.note_width(ctx) > self.lines(ctx, width, Shown::All).1
    }

    /// Show it at the end of a row, shortened in the middle if it has to be.
    pub(super) fn note(&self, ui: &mut Ui) {
        let (before, rest) = self.note_text();
        if rest.is_empty() {
            return;
        }
        let color = theme::palette(ui).ink_3;
        let room = ui.available_width() - space::S;
        let shown = shortened_galley(ui, before, rest, color, room);
        let full = format!("{before}{rest}");
        let is_shortened = shown.text() != full;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = ui.add(Label::new(shown).selectable(false));
            label.widget_info(|| WidgetInfo::labeled(Role::Label, true, &full));
            if is_shortened {
                label.on_hover_text(&full);
            }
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
    fn keep_focus(&self, ctx: &Context, shown: Shown) {
        let (next, previous) = (button_id("next"), button_id("previous"));
        let focused = ctx.memory(|m| m.focused());
        let entries = self.entries(shown);
        let shown = |id| entries.iter().any(|entry| entry.id == id);
        for (gone, other) in [(next, previous), (previous, next)] {
            if focused == Some(gone) && !shown(gone) && shown(other) {
                ctx.memory_mut(|m| m.request_focus(other));
            }
        }
    }

    /// What the letter that was just pressed does.
    pub(super) fn typed(&self, ctx: &Context, shown: Shown) -> Option<Typed> {
        if self.editing.is_some() || Popup::is_any_open(ctx) {
            return None;
        }
        let letter = ctx.input(|i| typed_letter(&i.events))?;
        let entries = self.entries(shown);
        let entry = entries.iter().find(|entry| entry.letter == Some(letter))?;
        Some(match self.is_off(entry) {
            true => Typed::Off,
            false => Typed::Does(entry.does),
        })
    }
}

/// Space between two buttons. They have no borders, so their labels are
/// further apart.
const GAP: f32 = 2.0;

/// The letter pressed first, if that was by itself: no Ctrl, Alt, Cmd or
/// Shift, and no repeat of a key held down. It is what the key wrote that
/// counts, so it is the same letter on every keyboard layout; one without
/// Latin letters has it where the Latin one is, as for Ctrl+C.
fn typed_letter(events: &[Event]) -> Option<char> {
    let first = widgets::first_written(events)?;
    let [Event::Key {
        key,
        repeat: false,
        modifiers: Modifiers::NONE,
        ..
    }, Event::Text(text)] = events.get(first..first + 2)?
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
    let latin = text.chars().eq([letter.to_ascii_lowercase()]) || text.chars().eq([letter]);
    // One key can write two of them: the one of B in Arabic.
    let other_alphabet =
        !text.is_empty() && text.chars().all(|c| c.is_alphabetic() && c >= '\u{370}');
    (latin || other_alphabet).then_some(letter)
}

#[cfg(test)]
mod tests {
    use super::super::{draw, typed, ResultModel};
    use super::*;
    use egui_kittest::kittest::{NodeT, Queryable};
    use egui_kittest::Harness;

    type View<'a> = Harness<'a, (ResultModel, Option<Typed>)>;

    fn does(outcome: ResultOutcome) -> Option<Typed> {
        Some(Typed::Does(outcome))
    }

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
                |ui, (model, outcome): &mut (ResultModel, Option<Typed>)| {
                    let clicked = draw(ui, model);
                    let typed = typed(ui.ctx(), model);
                    if let Some(new) = clicked.map(Typed::Does).or(typed) {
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
            previous: Some(0),
            next: Some(Next::User(2)),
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
        assert_eq!(view.state().1, does(ResultOutcome::Show(2)));
        view.get_by_label("Previous version").click();
        view.run();
        assert_eq!(view.state().1, does(ResultOutcome::Show(0)));
        press(&mut view, Key::B, "b");
        assert_eq!(view.state().1, does(ResultOutcome::Show(2)));
    }

    #[test]
    fn letters_are_typed_while_the_editor_is_open() {
        let mut view = view(
            Tools {
                editing: Some(Id::unique("field")),
                previous: Some(0),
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
        assert_eq!(view.state().1, does(shorter));
        press(&mut view, Key::F, "f");
        let formal = ResultOutcome::Refine(Refinement::MoreFormal);
        assert_eq!(view.state().1, does(formal));

        view.state_mut().1 = None;
        view.state_mut().0.tools = Some(Tools {
            refine: Refine::Off("Too long".into()),
            ..Default::default()
        });
        view.run();
        assert_eq!(described(&view, "Shorter"), (true, "Too long".into()));
        view.get_by_label("Shorter").click();
        assert_eq!(view.state().1, None);
        press(&mut view, Key::S, "s");
        assert_eq!(view.state().1, Some(Typed::Off));
    }

    /// Where a text goes is on screen whenever it can be sent: whatever else
    /// the rows have, in a narrow window, and with both ends left to know a
    /// long address by.
    #[test]
    fn the_address_is_shown_with_every_row_and_width() {
        const LONG: &str = "https://llm-gateway.intern.example.com:8443/a/long/way/to/v1";
        let changes = Changes {
            from: "Hallo".into(),
            mostly_from: 0.5,
            open: false,
        };
        let plain = Tools::default;
        let rows = [
            plain(),
            Tools {
                changes: Some(changes.clone()),
                ..plain()
            },
            Tools {
                changes: Some(changes.clone()),
                previous: Some(0),
                ..plain()
            },
            Tools {
                changes: Some(changes),
                previous: Some(0),
                next: Some(Next::Service(2)),
                ..plain()
            },
        ];
        for origin in ["api.anthropic.com", LONG] {
            for (width, tools) in [416.0, 464.0, 520.0]
                .into_iter()
                .flat_map(|width| rows.iter().map(move |tools| (width, tools.clone())))
            {
                let case = format!("{width}, {tools:?}, {origin}");
                let refine = Refine::To(origin.into());
                let view = view(Tools { refine, ..tools }, vec2(width, 420.0));
                view.get_by_label(&format!("Sends to {origin}"));
                let shapes = &view.output().shapes;
                let shown = shapes.iter().filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with("Sends to ") => {
                        Some((text.galley.text(), text.visual_bounding_rect()))
                    }
                    _ => None,
                });
                let shown: Vec<_> = shown.collect();
                let [(text, bounds)] = shown.as_slice() else {
                    panic!("{case}: {shown:?}");
                };
                assert!(
                    text.ends_with(&origin[origin.len() - 3..]),
                    "{case}: {text}"
                );
                assert!(
                    0.0 < bounds.left() && bounds.right() <= width - space::L,
                    "{case}: {bounds:?}"
                );
                if origin != LONG {
                    assert_eq!(*text, format!("Sends to {origin}"), "{case}");
                }
            }
        }
    }

    /// The reason why nothing can be sent is there without a mouse too.
    #[test]
    fn the_reason_why_a_button_is_off_is_in_the_row() {
        const WHY: &str = "Too long to change in one step";
        for width in [416.0, 520.0] {
            let refine = Refine::Off(WHY.into());
            let view = view(
                Tools {
                    refine,
                    ..Default::default()
                },
                vec2(width, 420.0),
            );
            view.get_by_label(WHY);
        }
    }

    /// A menu has the keys while it is open.
    #[test]
    fn a_letter_for_an_open_menu_presses_nothing() {
        let mut view = view(Tools::default(), SIZE);
        let menu = Id::unique("menu");
        Popup::open_id(&view.ctx, menu);
        assert!(Popup::is_any_open(&view.ctx));
        press(&mut view, Key::E, "e");
        assert_eq!(view.state().1, None);
        view.run();
        Popup::close_all(&view.ctx);
        view.run();
        press(&mut view, Key::E, "e");
        assert_eq!(view.state().1, does(ResultOutcome::Edit(true)));
    }

    #[test]
    fn a_letter_is_one_in_every_alphabet() {
        let press = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        for (key, text, letter) in [
            (Key::B, "b", Some('B')),
            // With Caps Lock.
            (Key::B, "B", Some('B')),
            (Key::B, "и", Some('B')),
            // One key, two letters: Arabic.
            (Key::B, "لا", Some('B')),
            (Key::B, "ö", None),
            (Key::B, "bb", None),
            (Key::B, "", None),
            (Key::B, "5", None),
            (Key::A, "a", None),
        ] {
            let typed = [press(key), Event::Text(text.into())];
            assert_eq!(typed_letter(&typed), letter, "{key:?} {text}");
            // In one batch with others: only the first is a command.
            let after = |key, text: &str| {
                let first = [press(key), Event::Text(text.into())];
                typed_letter(&[&first[..], &typed[..]].concat())
            };
            assert_eq!(after(Key::A, "a"), None);
            assert_eq!(after(Key::E, "e"), Some('E'));
            assert_eq!(after(Key::Space, " "), None);
            let moved = [&[press(Key::ArrowDown)], &typed[..]].concat();
            assert_eq!(typed_letter(&moved), letter);
        }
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
        assert_eq!(view.state().1, does(ResultOutcome::Edit(true)));
    }
}
