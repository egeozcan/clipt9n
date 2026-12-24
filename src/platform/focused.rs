//! What the answers of a focused macOS control mean for its selection.
//!
//! The questions go to the OS in `macos/ax.rs`. What follows from the
//! answers is decided here, and tested on every OS.

use super::{NativeSelection, SelectionRead};

pub(super) const SELECTED_TEXT: &str = "AXSelectedText";

/// Roles whose text can be replaced here. The others (web pages, tables,
/// lists) may take the call and do something else.
const TEXT_ROLES: &[&str] = &["AXTextField", "AXTextArea", "AXComboBox"];

/// What only elements of a web page have, in WebKit and in Chromium.
const WEB_ATTRIBUTES: &[&str] = &["AXDOMIdentifier", "AXDOMClassList"];

/// The control that has the focus. Each question is a call to its app, so
/// they are asked one by one, and only while they matter. `None`: it
/// doesn't say.
pub(super) trait FocusedControl {
    fn text(&self, attribute: &str) -> Option<String>;
    /// How many separate pieces are selected.
    fn selected_pieces(&self) -> Option<usize>;
    /// (start, length)
    fn selected_range(&self) -> Option<(usize, usize)>;
    fn attribute_names(&self) -> Option<Vec<String>>;
    fn can_set_selected_text(&self) -> bool;
    fn is_in_terminal(&self) -> Option<bool>;
    /// The app was too slow, and further questions aren't even sent.
    fn is_time_over(&self) -> bool;
}

pub(super) fn read_focused(control: &dyn FocusedControl) -> SelectionRead {
    let read = read(control);
    // Whatever was missing for lack of time may have mattered.
    match read {
        Some(read) if !control.is_time_over() => read,
        _ => SelectionRead::Unavailable,
    }
}

fn read(control: &dyn FocusedControl) -> Option<SelectionRead> {
    // First, so that no password is ever read.
    if control.text("AXSubrole").as_deref() == Some("AXSecureTextField") {
        return Some(SelectionRead::Protected);
    }
    let text = control.text(SELECTED_TEXT)?;
    if text.is_empty() {
        return match control.selected_range() {
            // Something is selected, it just doesn't say what.
            Some((_, len)) if len > 0 => None,
            _ => Some(SelectionRead::Empty),
        };
    }
    if control.selected_pieces() > Some(1) {
        // Only a copy has all of them.
        return None;
    }
    let range = control.selected_range();
    let role = control.text("AXRole")?;
    let page = role == "AXWebArea";
    let web = page
        || control
            .attribute_names()?
            .iter()
            .any(|name| WEB_ATTRIBUTES.contains(&name.as_str()));
    let writable = !web
        && range.is_some()
        && TEXT_ROLES.contains(&role.as_str())
        && !control.is_in_terminal()?
        && control.can_set_selected_text();
    Some(SelectionRead::Text(NativeSelection {
        text,
        range,
        focused: true,
        writable,
        web,
        // The page itself knows all of its selected text.
        may_be_cut: web && !page,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Clone)]
    struct Fake {
        subrole: Option<&'static str>,
        role: Option<&'static str>,
        selected: Option<&'static str>,
        pieces: Option<usize>,
        range: Option<(usize, usize)>,
        names: Option<Vec<&'static str>>,
        can_set: bool,
        terminal: Option<bool>,
        /// The time is over after this many questions.
        answers: usize,
        asked: RefCell<Vec<String>>,
    }

    /// A text field with "Morgen" selected.
    fn field() -> Fake {
        Fake {
            subrole: None,
            role: Some("AXTextField"),
            selected: Some("Morgen"),
            pieces: Some(1),
            range: Some((6, 6)),
            names: Some(vec!["AXRole", "AXSelectedText"]),
            can_set: true,
            terminal: Some(false),
            answers: usize::MAX,
            asked: RefCell::default(),
        }
    }

    impl Fake {
        fn answer<T>(&self, question: &str, answer: Option<T>) -> Option<T> {
            self.asked.borrow_mut().push(question.into());
            answer.filter(|_| !self.is_time_over())
        }

        fn read(&self) -> SelectionRead {
            self.asked.borrow_mut().clear();
            read_focused(self)
        }
    }

    impl FocusedControl for Fake {
        fn text(&self, attribute: &str) -> Option<String> {
            let text = match attribute {
                "AXSubrole" => self.subrole,
                "AXRole" => self.role,
                "AXSelectedText" => self.selected,
                other => panic!("{other}"),
            };
            self.answer(attribute, text.map(String::from))
        }
        fn selected_pieces(&self) -> Option<usize> {
            self.answer("pieces", self.pieces)
        }
        fn selected_range(&self) -> Option<(usize, usize)> {
            self.answer("range", self.range)
        }
        fn attribute_names(&self) -> Option<Vec<String>> {
            let names = self.names.clone();
            self.answer(
                "names",
                names.map(|names| names.into_iter().map(String::from).collect()),
            )
        }
        fn can_set_selected_text(&self) -> bool {
            self.answer("can set", Some(self.can_set)).unwrap_or(false)
        }
        fn is_in_terminal(&self) -> Option<bool> {
            // Known without asking the app.
            self.terminal
        }
        fn is_time_over(&self) -> bool {
            self.asked.borrow().len() > self.answers
        }
    }

    fn selection(writable: bool, web: bool) -> SelectionRead {
        SelectionRead::Text(NativeSelection {
            text: "Morgen".into(),
            range: Some((6, 6)),
            focused: true,
            writable,
            web,
            may_be_cut: web,
        })
    }

    #[test]
    fn a_password_is_never_asked_for() {
        let password = Fake {
            subrole: Some("AXSecureTextField"),
            ..field()
        };
        assert_eq!(password.read(), SelectionRead::Protected);
        assert_eq!(*password.asked.borrow(), ["AXSubrole"]);
    }

    #[test]
    fn only_ordinary_text_controls_are_written_to() {
        assert_eq!(field().read(), selection(true, false));
        let search = Fake {
            subrole: Some("AXSearchField"),
            ..field()
        };
        assert_eq!(search.read(), selection(true, false));
        for (role, writable) in [
            ("AXTextArea", true),
            ("AXComboBox", true),
            ("AXStaticText", false),
            ("AXTable", false),
            ("AXGroup", false),
        ] {
            let control = Fake {
                role: Some(role),
                ..field()
            };
            assert_eq!(control.read(), selection(writable, false), "{role}");
        }
        let fixed = Fake {
            can_set: false,
            ..field()
        };
        assert_eq!(fixed.read(), selection(false, false));
        let terminal = Fake {
            terminal: Some(true),
            ..field()
        };
        assert_eq!(terminal.read(), selection(false, false));
        // Without a range the result couldn't be found again.
        let no_range = Fake {
            range: None,
            ..field()
        };
        let SelectionRead::Text(read) = no_range.read() else {
            panic!("the text is known");
        };
        assert_eq!((read.range, read.writable), (None, false));
    }

    #[test]
    fn web_content_is_known_and_never_written_to() {
        for names in [vec!["AXDOMIdentifier"], vec!["AXRole", "AXDOMClassList"]] {
            let control = Fake {
                names: Some(names),
                ..field()
            };
            assert_eq!(control.read(), selection(false, true));
        }
        let page = Fake {
            role: Some("AXWebArea"),
            ..field()
        };
        let SelectionRead::Text(read) = page.read() else {
            panic!("the text is known");
        };
        assert_eq!((read.writable, read.web), (false, true));
        assert!(!read.may_be_cut, "a page knows all of its selection");
    }

    #[test]
    fn nothing_selected_is_only_believed_without_a_contradiction() {
        for (range, expected) in [
            (Some((6, 0)), SelectionRead::Empty),
            (None, SelectionRead::Empty),
            (Some((6, 6)), SelectionRead::Unavailable),
        ] {
            let control = Fake {
                selected: Some(""),
                range,
                ..field()
            };
            assert_eq!(control.read(), expected, "{range:?}");
        }
    }

    #[test]
    fn what_may_be_incomplete_is_no_answer() {
        let rows = [
            Fake {
                selected: None,
                ..field()
            },
            Fake {
                pieces: Some(2),
                ..field()
            },
            Fake {
                role: None,
                ..field()
            },
            // It may be a web page.
            Fake {
                names: None,
                ..field()
            },
            Fake {
                terminal: None,
                ..field()
            },
        ];
        for (at, control) in rows.iter().enumerate() {
            assert_eq!(control.read(), SelectionRead::Unavailable, "{at}");
        }
        // Many controls don't know about several pieces.
        let control = Fake {
            pieces: None,
            ..field()
        };
        assert_eq!(control.read(), selection(true, false));
    }

    #[test]
    fn an_app_that_gets_slow_has_said_nothing() {
        for control in [
            field(),
            Fake {
                subrole: Some("AXSecureTextField"),
                ..field()
            },
            Fake {
                selected: Some(""),
                ..field()
            },
        ] {
            let complete = control.read();
            let questions = control.asked.borrow().len();
            for answers in 0..questions {
                let slow = Fake {
                    answers,
                    ..control.clone()
                };
                assert_eq!(
                    slow.read(),
                    SelectionRead::Unavailable,
                    "{answers} of {questions} answered"
                );
            }
            let just_in_time = Fake {
                answers: questions,
                ..control.clone()
            };
            assert_eq!(just_in_time.read(), complete);
        }
    }
}
