//! UI Automation: the focused control of apps without edit controls, and
//! its selected text.
//!
//! The calls go to the other app, and COM may run foreign code while they
//! wait. So they run on a thread of their own that the app never waits for
//! longer than a deadline, and only text and numbers leave it. A thread
//! stuck in an app that doesn't answer is left behind; until it comes back,
//! there is no other.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    SAFEARRAY,
};
use windows::Win32::System::Ole::{
    SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetLBound, SafeArrayGetUBound,
    SafeArrayGetVartype,
};
use windows::Win32::System::Variant::VT_I4;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
    UIA_TextPatternId,
};

use crate::platform::selection::with_lf;
use crate::platform::{NativeSelection, SelectionRead};

/// How long the read of a selection may take. After that the copy route is
/// the better choice.
pub(super) const READ: Duration = Duration::from_millis(400);
/// The same where an answer is needed: without one nothing is replaced.
pub(super) const PATIENT: Duration = Duration::from_secs(1);
/// How long one app may keep a single call waiting.
const APP_ANSWER_MS: u32 = 300;

/// What to look at.
#[derive(Clone, Copy)]
pub(super) enum At {
    Focus,
    #[cfg(test)]
    Window(isize),
}

pub(super) fn read_selection(at: At, patience: Duration) -> SelectionRead {
    // SAFETY: `selection_of` gets a live element on the probe's thread.
    let read = probe(patience, move |uia| unsafe {
        selection_of(&element(uia, at)?)
    });
    read.unwrap_or(SelectionRead::Unavailable)
}

/// The id of the focused control. It stays the same as long as the control
/// exists.
pub(super) fn focused_element_id() -> Option<Vec<i32>> {
    // SAFETY: as above.
    probe(PATIENT, |uia| unsafe {
        runtime_id(&element(uia, At::Focus)?)
    })
}

/// Run `ask` on a thread of its own and wait for the answer, at most
/// `patience`.
fn probe<T: Send + 'static>(
    patience: Duration,
    ask: impl FnOnce(&IUIAutomation2) -> windows::core::Result<T> + Send + 'static,
) -> Option<T> {
    static RUNNING: AtomicBool = AtomicBool::new(false);

    struct Finished;
    impl Drop for Finished {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::Release);
        }
    }

    let deadline = Instant::now() + patience;
    while RUNNING.swap(true, Ordering::Acquire) {
        if Instant::now() >= deadline {
            tracing::debug!("an earlier UI Automation call is still waiting");
            return None;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let finished = Finished;
    let (answer, answered) = mpsc::channel();
    let started = std::thread::Builder::new()
        .name("ui-automation".into())
        .spawn(move || {
            let _finished = finished;
            let result = with_automation(ask);
            // Nobody may be waiting any more.
            let _ = answer.send(result);
        });
    if let Err(error) = started {
        tracing::warn!(%error, "couldn't start the UI Automation thread");
        return None;
    }
    let left = deadline.saturating_duration_since(Instant::now());
    match answered.recv_timeout(left) {
        Ok(Ok(value)) => Some(value),
        Ok(Err(error)) => {
            tracing::debug!(code = error.code().0, "UI Automation gave no answer");
            None
        }
        Err(_) => {
            tracing::debug!("UI Automation didn't answer in time");
            None
        }
    }
}

fn with_automation<T>(
    ask: impl FnOnce(&IUIAutomation2) -> windows::core::Result<T>,
) -> windows::core::Result<T> {
    struct Com;
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: balances the successful call below, on the same
            // thread, after every COM object of this thread is gone.
            unsafe { CoUninitialize() }
        }
    }

    // SAFETY: a new thread, so nothing else has chosen how it uses COM.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let _com = Com;
    // SAFETY: COM is initialized, and the class implements the interface.
    let uia: IUIAutomation2 =
        unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }?;
    // Without them the deadline of `probe` still holds.
    // SAFETY: plain settings. The last one keeps UI Automation from moving
    // the focus by itself.
    unsafe {
        let _ = uia.SetConnectionTimeout(APP_ANSWER_MS);
        let _ = uia.SetTransactionTimeout(APP_ANSWER_MS);
        let _ = uia.SetAutoSetFocus(false);
    }
    ask(&uia)
}

/// # Safety
/// `uia` belongs to this thread, where COM is initialized.
unsafe fn element(uia: &IUIAutomation2, at: At) -> windows::core::Result<IUIAutomationElement> {
    // SAFETY: calls on a live object; a stale window is an error.
    unsafe {
        match at {
            At::Focus => uia.GetFocusedElement(),
            #[cfg(test)]
            At::Window(window) => {
                uia.ElementFromHandle(windows::Win32::Foundation::HWND(window as *mut _))
            }
        }
    }
}

/// # Safety
/// `element` belongs to this thread, where COM is initialized.
unsafe fn selection_of(element: &IUIAutomationElement) -> windows::core::Result<SelectionRead> {
    // SAFETY: calls on live objects, which give new references.
    unsafe {
        if element.CurrentIsPassword()?.as_bool() {
            return Ok(SelectionRead::Protected);
        }
        let text: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId)?;
        let ranges = text.GetSelection()?;
        match ranges.Length()? {
            0 => return Ok(SelectionRead::Empty),
            1 => {}
            // Only a copy has all of them.
            _ => return Ok(SelectionRead::Unavailable),
        }
        let range = ranges.GetElement(0)?;
        // Pictures, tables, links. The text shows none of them.
        let embedded = range.GetChildren().and_then(|children| children.Length());
        const ALL: i32 = -1;
        let selected = range.GetText(ALL)?;
        let Ok(selected) = String::from_utf16(&selected) else {
            return Ok(SelectionRead::Unavailable);
        };
        if selected.is_empty() {
            return Ok(SelectionRead::Empty);
        }
        Ok(SelectionRead::Text(NativeSelection {
            text: with_lf(&selected),
            range: None,
            focused: true,
            // UI Automation can only set the whole text, which can't be
            // undone.
            writable: false,
            web: embedded.map_or(true, |count| count > 0),
            // Browser engines aren't asked.
            may_be_cut: false,
        }))
    }
}

/// # Safety
/// `element` belongs to this thread, where COM is initialized.
unsafe fn runtime_id(element: &IUIAutomationElement) -> windows::core::Result<Vec<i32>> {
    // SAFETY: a call on a live object. It hands over an array, which nobody
    // else has, or an error.
    unsafe { numbers_of(element.GetRuntimeId()?) }
}

/// Take a list of numbers out of an array and free it.
///
/// # Safety
/// `array` is null, or an array that nobody else uses.
unsafe fn numbers_of(array: *mut SAFEARRAY) -> windows::core::Result<Vec<i32>> {
    struct Array(*mut SAFEARRAY);
    impl Drop for Array {
        fn drop(&mut self) {
            // SAFETY: the array is ours, and is freed once.
            let _ = unsafe { SafeArrayDestroy(self.0) };
        }
    }
    let nothing = || windows::core::Error::from(windows::Win32::Foundation::E_UNEXPECTED);

    let array = Array(array);
    if array.0.is_null() {
        return Err(nothing());
    }
    // SAFETY: a live array. It is checked to be a list of 32-bit numbers,
    // and every index is inside it.
    let numbers = unsafe {
        if SafeArrayGetDim(array.0) != 1 || SafeArrayGetVartype(array.0)? != VT_I4 {
            return Err(nothing());
        }
        let mut numbers = Vec::new();
        for at in SafeArrayGetLBound(array.0, 1)?..=SafeArrayGetUBound(array.0, 1)? {
            let mut number = 0i32;
            SafeArrayGetElement(array.0, &at, (&raw mut number).cast())?;
            numbers.push(number);
        }
        numbers
    };
    if numbers.is_empty() {
        return Err(nothing());
    }
    Ok(numbers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
    use windows::Win32::System::Variant::{VARENUM, VT_I2};

    fn array(kind: VARENUM, start: i32, numbers: &[i32]) -> *mut SAFEARRAY {
        // SAFETY: a new array, filled inside its bounds. On little-endian
        // machines an i32 starts with the i16 of the same small number.
        unsafe {
            let array = SafeArrayCreateVector(kind, start, numbers.len() as u32);
            for (at, number) in (start..).zip(numbers) {
                SafeArrayPutElement(array, &at, (number as *const i32).cast()).unwrap();
            }
            array
        }
    }

    #[test]
    fn an_id_is_a_list_of_numbers() {
        // SAFETY: new arrays, handed over.
        unsafe {
            for start in [0, 1] {
                let read = numbers_of(array(VT_I4, start, &[42, -7, 3]));
                assert_eq!(read.unwrap(), [42, -7, 3]);
            }
            assert!(numbers_of(array(VT_I4, 0, &[])).is_err());
            assert!(numbers_of(array(VT_I2, 0, &[1, 2])).is_err());
            assert!(numbers_of(std::ptr::null_mut()).is_err());
        }
    }

    #[test]
    fn an_answer_that_takes_too_long_is_left_behind() {
        // The other tests that ask UI Automation would wait for this one.
        let _desktop = super::super::control_tests::desktop();
        let slow = |wait: u64| {
            move |_: &IUIAutomation2| {
                std::thread::sleep(Duration::from_millis(wait));
                Ok(())
            }
        };
        let started = Instant::now();
        assert_eq!(probe(Duration::from_millis(50), slow(4_000)), None);
        // There is no second one next to it.
        assert_eq!(probe(Duration::from_millis(50), slow(0)), None);
        assert!(started.elapsed() < Duration::from_millis(3_000));
        // Afterwards everything works again.
        assert_eq!(probe(Duration::from_secs(60), slow(0)), Some(()));
    }
}
