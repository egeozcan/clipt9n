//! Edit controls (`Edit`, `RichEdit`), read and changed with the window
//! messages they have always had. Windows carries the strings and numbers
//! of these messages into the other process and back.

use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    GetLastError, SetLastError, ERROR_TIMEOUT, HWND, LPARAM, WPARAM,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, SendMessageTimeoutW, ES_MULTILINE, ES_PASSWORD, ES_READONLY, GWL_STYLE,
    SMTO_ABORTIFHUNG, WM_GETTEXT, WM_GETTEXTLENGTH, WM_USER,
};

use super::edit_text::{has_hidden_address, with_crlf, EditText, LineBreaks};
use super::wide_null_terminated;
use crate::platform::selection::{replace_verified, with_lf, Allowance, TextControl, WriteCall};
use crate::platform::{NativeSelection, NativeWrite, NoWrite, SelectionRead};

const EM_GETSEL: u32 = 0x00b0;
const EM_GETLINECOUNT: u32 = 0x00ba;
const EM_LINEINDEX: u32 = 0x00bb;
const EM_LINELENGTH: u32 = 0x00c1;
const EM_REPLACESEL: u32 = 0x00c2;
const EM_GETPASSWORDCHAR: u32 = 0x00d2;
/// Only `RichEdit` knows it.
pub(super) const EM_SELECTIONTYPE: u32 = WM_USER + 66;
pub(super) const SEL_OBJECT: usize = 2;
const SEL_MULTIOBJECT: usize = 8;
/// Only `RichEdit` knows it.
const EM_GETTEXTMODE: u32 = WM_USER + 90;
const TM_PLAINTEXT: usize = 1;

/// How long the control may take to answer one message.
const ANSWER: Duration = Duration::from_millis(300);
/// How long a write may take. The app may have to lay out its text again.
const WRITE: Duration = Duration::from_secs(1);
/// How long reading may take altogether, and replacing up to the end of the
/// write.
const BUDGET: Duration = Duration::from_secs(2);

/// Longer texts are left to the clipboard: each look at the control copies
/// all of it.
const MAX_UNITS: usize = 1_000_000;

pub(super) struct EditControl {
    window: isize,
    breaks: LineBreaks,
    allowance: Allowance,
}

impl EditControl {
    pub(super) fn new(window: isize, breaks: LineBreaks) -> Self {
        Self {
            window,
            breaks,
            allowance: Allowance::new(Instant::now(), BUDGET),
        }
    }

    /// Send a message and wait for the answer, but no longer than
    /// `patience`. The error is Windows'.
    ///
    /// # Safety
    /// `wparam` and `lparam` are what `message` takes. Pointers in them
    /// are valid until this returns.
    unsafe fn send(
        &self,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        patience: Duration,
    ) -> Result<usize, u32> {
        let patience = patience.as_millis() as u32;
        if patience == 0 {
            return Err(NOT_SENT);
        }
        let mut answer = 0;
        // SAFETY: the arguments are the caller's responsibility, `answer`
        // is writable, and a stale window makes the call fail.
        unsafe {
            SetLastError(0);
            let window = self.window as HWND;
            let sent = SendMessageTimeoutW(
                window,
                message,
                wparam,
                lparam,
                SMTO_ABORTIFHUNG,
                patience,
                &mut answer,
            );
            if sent == 0 {
                Err(GetLastError())
            } else {
                Ok(answer)
            }
        }
    }

    fn to_read(&self) -> Duration {
        self.allowance.to_read(Instant::now(), ANSWER)
    }

    /// Send a message that takes and returns plain numbers.
    fn ask(&self, message: u32, number: usize) -> Option<usize> {
        // SAFETY: only used for messages without pointers.
        let answer = unsafe { self.send(message, number, 0, self.to_read()) }.ok()?;
        // Offsets are 32 bits wide; -1 means that there is none.
        Some(answer as u32 as usize).filter(|answer| *answer != u32::MAX as usize)
    }

    fn style(&self) -> i32 {
        // SAFETY: reads a number; a stale window gives 0.
        unsafe { GetWindowLongW(self.window as HWND, GWL_STYLE) }
    }

    fn has_style(&self, style: i32) -> bool {
        self.style() & style != 0
    }

    fn selected(&self) -> Option<(usize, usize)> {
        let (mut start, mut end) = (0u32, 0u32);
        let (wparam, lparam) = (&raw mut start as WPARAM, &raw mut end as LPARAM);
        // SAFETY: the message takes two places for 32-bit numbers.
        unsafe { self.send(EM_GETSEL, wparam, lparam, self.to_read()) }.ok()?;
        Some((start as usize, end as usize))
    }

    /// The text's length, as the control's offsets count it: where the
    /// last line starts, plus its length.
    fn reported_len(&self) -> Option<usize> {
        let last_line = self.ask(EM_GETLINECOUNT, 0)?.checked_sub(1)?;
        let start = self.ask(EM_LINEINDEX, last_line)?;
        start.checked_add(self.ask(EM_LINELENGTH, start)?)
    }

    fn read_text(&self) -> Option<Vec<u16>> {
        let expected = self.ask(WM_GETTEXTLENGTH, 0)?;
        if expected > MAX_UNITS {
            return None;
        }
        // With room for the zero at the end, and for noticing that the
        // text has become longer.
        let mut units = vec![0u16; expected + 2];
        let (size, buffer) = (units.len(), units.as_mut_ptr() as LPARAM);
        // SAFETY: the message takes a buffer and its size.
        let len = unsafe { self.send(WM_GETTEXT, size, buffer, self.to_read()) }.ok()?;
        // The length asked for first may be more than there is.
        if len > expected {
            return None;
        }
        units.truncate(len);
        Some(units)
    }

    /// Whether a picture or another object is selected. The text has at
    /// most a space in its place.
    pub(super) fn has_objects_selected(&self) -> bool {
        self.breaks == LineBreaks::OneUnit
            && self
                .ask(EM_SELECTIONTYPE, 0)
                .is_none_or(|kinds| kinds & (SEL_OBJECT | SEL_MULTIOBJECT) != 0)
    }

    /// Older `RichEdit`s show a table as text with tabs, and have no message
    /// that tells the two apart.
    fn may_be_a_table(&self, selected: &str) -> bool {
        self.breaks == LineBreaks::OneUnit
            && selected.contains('\t')
            && self
                .ask(EM_GETTEXTMODE, 0)
                .is_none_or(|mode| mode & TM_PLAINTEXT == 0)
    }

    fn text(&self) -> Option<EditText> {
        let selected = self.selected()?;
        let text = self.read_text()?;
        let len = self.reported_len()?;
        // Someone may have typed meanwhile.
        if self.selected()? != selected {
            return None;
        }
        EditText::new(&text, selected, len, self.breaks)
    }

    pub(super) fn read(&self) -> SelectionRead {
        // The character that hides what is typed. No answer, no text.
        match self.ask(EM_GETPASSWORDCHAR, 0) {
            _ if self.has_style(ES_PASSWORD) => return SelectionRead::Protected,
            None => return SelectionRead::Unavailable,
            Some(0) => {}
            Some(_) => return SelectionRead::Protected,
        }
        let Some(text) = self.text() else {
            return SelectionRead::Unavailable;
        };
        match text.selected() {
            None => SelectionRead::Unavailable,
            Some(selected) if selected.is_empty() => SelectionRead::Empty,
            // A copy is what the user sees.
            Some(selected)
                if self.breaks == LineBreaks::OneUnit && has_hidden_address(&selected) =>
            {
                SelectionRead::Unavailable
            }
            Some(selected) => {
                let embedded = self.has_objects_selected() || self.may_be_a_table(&selected);
                SelectionRead::Text(NativeSelection {
                    text: selected,
                    range: Some(text.selection()),
                    focused: true,
                    writable: !self.has_style(ES_READONLY) && !embedded,
                    web: embedded,
                    may_be_cut: false,
                })
            }
        }
    }

    /// Anything after the first line break is dropped, without a word.
    pub(super) fn takes_one_line(&self) -> bool {
        !self.has_style(ES_MULTILINE)
    }

    pub(super) fn replace(&self, expected: &str, replacement: &str) -> NativeWrite {
        let replacement = with_lf(replacement);
        if replacement.contains('\n') && self.takes_one_line() {
            return NativeWrite::Refused(NoWrite::OneLine);
        }
        replace_verified(self, expected, &replacement, &mut std::thread::sleep)
    }
}

/// `send`'s own error: the time was over.
const NOT_SENT: u32 = u32::MAX;

impl TextControl for EditControl {
    fn selection(&self) -> Option<(usize, usize)> {
        Some(self.text()?.selection())
    }

    fn len(&self) -> Option<usize> {
        Some(self.text()?.len())
    }

    fn text_in(&self, start: usize, len: usize) -> Option<String> {
        self.text()?.text_in(start, len)
    }

    fn set_selected_text(&self, text: &str) -> WriteCall {
        // The message would also change a read-only control, and stop at a
        // zero.
        if self.has_style(ES_READONLY) || text.contains('\0') {
            return WriteCall::Refused;
        }
        const CAN_BE_UNDONE: usize = 1;
        let text = wide_null_terminated(&with_crlf(text));
        // SAFETY: the message takes a string that ends with a zero.
        let sent = unsafe {
            let text = text.as_ptr() as LPARAM;
            let patience = self.allowance.to_write(Instant::now(), WRITE);
            self.send(EM_REPLACESEL, CAN_BE_UNDONE, text, patience)
        };
        match sent {
            Ok(_) => WriteCall::Done,
            // Older systems don't set an error for a timeout.
            Err(0 | ERROR_TIMEOUT) => WriteCall::MayStillArrive,
            Err(_) => WriteCall::Refused,
        }
    }
}
