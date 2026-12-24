//! Text and selection of an edit control, with every line break as one
//! unit. The controls disagree on how much a line break counts.

/// How the offsets of a control count a line break. `WM_GETTEXT` gives two
/// units (CR LF) for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LineBreaks {
    /// `Edit`: like its text.
    TwoUnits,
    /// `RichEdit`
    OneUnit,
}

/// A text in UTF-16, with LF line breaks, and the selected part of it.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct EditText {
    units: Vec<u16>,
    selection: (usize, usize),
}

const CR: u16 = 0x0d;
const LF: u16 = 0x0a;

impl EditText {
    /// `text` from `WM_GETTEXT`; `selected` (start and end) and `len` (of
    /// all of the text) as the control counts them.
    ///
    /// `None` if these don't fit together. A `RichEdit` can hold things
    /// that its plain text shows with another length, or not at all. Its
    /// offsets then point somewhere else in the text, and the wrong words
    /// would be sent.
    pub(super) fn new(
        text: &[u16],
        selected: (usize, usize),
        len: usize,
        breaks: LineBreaks,
    ) -> Option<Self> {
        let mut units = Vec::with_capacity(text.len());
        // Where each unit of `text`, and its end, is in `units`.
        let mut places = Vec::with_capacity(text.len() + 1);
        for (at, unit) in text.iter().enumerate() {
            places.push(Some(units.len()));
            match *unit {
                LF if at > 0 && text[at - 1] == CR => {
                    // The CR stands for both. No offset may be in between.
                    places[at] = None;
                }
                CR => units.push(LF),
                other => units.push(other),
            }
        }
        places.push(Some(units.len()));
        let (expected_len, place): (usize, &dyn Fn(usize) -> Option<usize>) = match breaks {
            LineBreaks::TwoUnits => (text.len(), &|at| places.get(at).copied().flatten()),
            LineBreaks::OneUnit => (units.len(), &|at| (at <= units.len()).then_some(at)),
        };
        if len != expected_len {
            return None;
        }
        let end = match breaks {
            // "All" of a RichEdit includes the end of its last paragraph,
            // which isn't in the text.
            LineBreaks::OneUnit if selected.1 == len + 1 && selected.0 <= len => len,
            _ => selected.1,
        };
        let (start, end) = (place(selected.0)?, place(end)?);
        let selection = (start, end.checked_sub(start)?);
        Some(Self { units, selection })
    }

    /// (start, length)
    pub(super) fn selection(&self) -> (usize, usize) {
        self.selection
    }

    pub(super) fn len(&self) -> usize {
        self.units.len()
    }

    pub(super) fn text_in(&self, start: usize, len: usize) -> Option<String> {
        let end = start.checked_add(len)?;
        String::from_utf16(self.units.get(start..end)?).ok()
    }

    pub(super) fn selected(&self) -> Option<String> {
        self.text_in(self.selection.0, self.selection.1)
    }
}

/// Whether a `RichEdit`'s text has the address of a link in it, which the
/// control doesn't show: `HYPERLINK "https://x.example"` before its words,
/// or `HYPERLINK \l "chapter"` within the document. If the user wrote that
/// word, it only costs a copy.
pub(super) fn has_hidden_address(text: &str) -> bool {
    text.contains("HYPERLINK ")
}

/// Edit controls want CR LF, whatever a text has.
pub(super) fn with_crlf(text: &str) -> String {
    super::super::selection::with_lf(text).replace('\n', "\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// `text` with the selection between `[` and `]`, as `breaks` counts.
    fn read(marked: &str, breaks: LineBreaks) -> EditText {
        let text = units(&marked.replace(['[', ']'], ""));
        let count = |part: &str| match breaks {
            LineBreaks::TwoUnits => units(part).len(),
            LineBreaks::OneUnit => units(&part.replace("\r\n", "\r")).len(),
        };
        let before = marked.split('[').next().unwrap();
        let until = marked.split(']').next().unwrap().replace('[', "");
        let selected = (count(before), count(&until));
        let len = count(&marked.replace(['[', ']'], ""));
        EditText::new(&text, selected, len, breaks).expect("offsets that fit")
    }

    #[test]
    fn both_kinds_of_offsets_find_the_same_text() {
        for breaks in [LineBreaks::TwoUnits, LineBreaks::OneUnit] {
            for (marked, selected, range) in [
                ("[Guten Morgen]", "Guten Morgen", (0, 12)),
                ("a\r\nb\r\n[Guten Morgen]!", "Guten Morgen", (4, 12)),
                ("🌍\r\n[🌍\r\nä]\r\n", "🌍\nä", (3, 4)),
                ("a[\r\n]b", "\n", (1, 1)),
                ("a[]", "", (1, 0)),
                ("[]", "", (0, 0)),
                ("a\r\n\r\n[b\r\n\r\n]", "b\n\n", (3, 3)),
            ] {
                let read = read(marked, breaks);
                assert_eq!(read.selected().as_deref(), Some(selected), "{marked:?}");
                assert_eq!(read.selection(), range, "{marked:?} {breaks:?}");
            }
        }
    }

    #[test]
    fn single_characters_as_line_breaks_count_once() {
        for breaks in [LineBreaks::TwoUnits, LineBreaks::OneUnit] {
            for text in ["a\rbc", "a\nbc"] {
                let read = EditText::new(&units(text), (2, 4), 4, breaks).unwrap();
                assert_eq!(read.selected().as_deref(), Some("bc"));
                assert_eq!(read.text_in(0, 4).as_deref(), Some("a\nbc"));
                assert_eq!(read.len(), 4);
            }
        }
    }

    #[test]
    fn offsets_that_do_not_fit_the_text_are_no_answer() {
        use LineBreaks::{OneUnit, TwoUnits};
        let text = units("ab\r\ncd");
        assert!(EditText::new(&text, (0, 2), 6, TwoUnits).is_some());
        // An object that the plain text doesn't show.
        assert_eq!(EditText::new(&text, (0, 2), 7, TwoUnits), None);
        assert_eq!(EditText::new(&text, (0, 2), 6, OneUnit), None);
        assert!(EditText::new(&text, (0, 2), 5, OneUnit).is_some());
        assert_eq!(
            EditText::new(&text, (3, 5), 6, TwoUnits),
            None,
            "in a break"
        );
        assert_eq!(EditText::new(&text, (4, 7), 6, TwoUnits), None, "too far");
        assert_eq!(EditText::new(&text, (5, 7), 5, OneUnit), None, "too far");
        assert_eq!(EditText::new(&text, (6, 6), 5, OneUnit), None, "too far");
        assert_eq!(EditText::new(&text, (2, 1), 6, TwoUnits), None, "backwards");

        let earth = EditText::new(&units("🌍"), (0, 1), 2, TwoUnits).unwrap();
        assert_eq!(earth.selected(), None, "half a character");
        assert_eq!(earth.text_in(1, usize::MAX), None);
    }

    #[test]
    fn all_of_a_rich_edit_ends_after_its_text() {
        for (text, all) in [("ab\r\ncd", "ab\ncd"), ("ab", "ab"), ("", "")] {
            let text = units(text);
            let len = units(all).len();
            let read = EditText::new(&text, (0, len + 1), len, LineBreaks::OneUnit).unwrap();
            assert_eq!(read.selection(), (0, len));
            assert_eq!(read.selected().as_deref(), Some(all));
            // An `Edit` has nothing there.
            let past = (0, text.len() + 1);
            assert_eq!(
                EditText::new(&text, past, text.len(), LineBreaks::TwoUnits),
                None
            );
        }
    }

    #[test]
    fn every_line_break_becomes_cr_lf_once() {
        assert_eq!(with_crlf("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
        assert_eq!(with_crlf(""), "");
    }

    #[test]
    fn only_the_code_of_a_link_hides_an_address() {
        for text in [
            r#"a HYPERLINK "https://x.example"link b"#,
            r#"HYPERLINK \l "_Toc1"1. Morgen"#,
        ] {
            assert!(has_hidden_address(text), "{text}");
        }
        for text in ["", "a hyperlink", "HYPERLINK", "https://x.example"] {
            assert!(!has_hidden_address(text), "{text}");
        }
    }
}
