//! Accessibility: which control has the focus, what is selected in it, and
//! replacing that.
//!
//! An app answers these calls on its own main thread. A busy app would
//! keep ours waiting for six seconds per call, so every call belongs to a
//! [`Session`] with a deadline.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::null;
use std::time::{Duration, Instant};

use crate::platform::focused::{read_focused, FocusedControl, SELECTED_TEXT};
use crate::platform::selection::{replace_verified, Allowance, TextControl, WriteCall};
use crate::platform::{NativeWrite, SelectionRead};

type CFTypeRef = *const c_void;

/// Offsets in UTF-16 units.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CFRange {
    location: isize,
    length: isize,
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementGetPid(element: CFTypeRef, pid: *mut i32) -> i32;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeNames(element: CFTypeRef, names: *mut CFTypeRef) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        attribute: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyParameterizedAttributeValue(
        element: CFTypeRef,
        attribute: CFTypeRef,
        parameter: CFTypeRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementIsAttributeSettable(
        element: CFTypeRef,
        attribute: CFTypeRef,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementSetAttributeValue(
        element: CFTypeRef,
        attribute: CFTypeRef,
        value: CFTypeRef,
    ) -> i32;
    fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: CFTypeRef) -> isize;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: isize) -> CFTypeRef;
    fn CFEqual(first: CFTypeRef, second: CFTypeRef) -> u8;
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: CFTypeRef, kind: isize, out: *mut c_void) -> u8;
    fn CFRelease(cf: CFTypeRef);
    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFStringCreateWithBytes(
        allocator: CFTypeRef,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        is_external: u8,
    ) -> CFTypeRef;
    fn CFStringGetCharacters(string: CFTypeRef, range: CFRange, buffer: *mut u16);
    fn CFStringGetLength(string: CFTypeRef) -> isize;
    fn CFStringGetTypeID() -> usize;
}

/// `kCFStringEncodingUTF8`
const UTF8: u32 = 0x0800_0100;
/// `kCFNumberCFIndexType`
const CF_INDEX: isize = 14;
/// `kAXValueTypeCFRange`
const AX_CF_RANGE: u32 = 4;
/// `kAXErrorCannotComplete`: no answer within the timeout, or no app.
const CANNOT_COMPLETE: i32 = -25204;

/// How long the whole read of a selection may take. After that the copy
/// route is the better choice.
pub(super) const READ_BUDGET: Duration = Duration::from_millis(300);
/// The same where an answer is needed: without one nothing is replaced.
pub(super) const PATIENT_BUDGET: Duration = Duration::from_secs(1);
/// How long a write may take, with everything that is read before it.
const WRITE_BUDGET: Duration = Duration::from_secs(2);

/// An owned Core Foundation object.
struct Cf(CFTypeRef);

impl Cf {
    /// # Safety
    /// `object` is null, or a reference that the caller hands over.
    unsafe fn owned(object: CFTypeRef) -> Option<Self> {
        // Lazily: a `Cf` made for nothing would release nothing, which ends
        // the program.
        (!object.is_null()).then(|| Self(object))
    }

    fn is(&self, type_id: usize) -> bool {
        // SAFETY: `self.0` is a live object.
        unsafe { CFGetTypeID(self.0) == type_id }
    }

    fn string(text: &str) -> Option<Self> {
        let len = isize::try_from(text.len()).ok()?;
        // SAFETY: the bytes are valid UTF-8, `len` of them, and copied. The
        // new string belongs to the caller.
        unsafe { Self::owned(CFStringCreateWithBytes(null(), text.as_ptr(), len, UTF8, 0)) }
    }

    fn to_text(&self) -> Option<String> {
        // SAFETY: a plain getter.
        if !self.is(unsafe { CFStringGetTypeID() }) {
            return None;
        }
        // SAFETY: `self.0` is a string.
        let length = unsafe { CFStringGetLength(self.0) };
        let mut units = vec![0u16; usize::try_from(length).ok()?];
        let all = CFRange {
            location: 0,
            length,
        };
        // SAFETY: `self.0` is a string, and `units` has room for all of it.
        unsafe { CFStringGetCharacters(self.0, all, units.as_mut_ptr()) };
        String::from_utf16(&units).ok()
    }

    fn range(start: usize, len: usize) -> Option<Self> {
        let range = CFRange {
            location: start.try_into().ok()?,
            length: len.try_into().ok()?,
        };
        // SAFETY: the kind matches the type of what is pointed to, which is
        // copied. The new value belongs to the caller.
        unsafe { Self::owned(AXValueCreate(AX_CF_RANGE, (&raw const range).cast())) }
    }

    /// (start, length)
    fn to_range(&self) -> Option<(usize, usize)> {
        // SAFETY: a plain getter.
        if !self.is(unsafe { AXValueGetTypeID() }) {
            return None;
        }
        let mut range = CFRange::default();
        // SAFETY: `self.0` is an AXValue. The call fails if it holds
        // anything but a range.
        let ok = unsafe { AXValueGetValue(self.0, AX_CF_RANGE, (&raw mut range).cast()) };
        if ok == 0 {
            return None;
        }
        Some((
            range.location.try_into().ok()?,
            range.length.try_into().ok()?,
        ))
    }

    fn to_count(&self) -> Option<usize> {
        // SAFETY: a plain getter.
        if !self.is(unsafe { CFNumberGetTypeID() }) {
            return None;
        }
        let mut count = 0isize;
        // SAFETY: `self.0` is a number, and the kind matches `count`.
        let ok = unsafe { CFNumberGetValue(self.0, CF_INDEX, (&raw mut count).cast()) };
        (ok != 0).then_some(count)?.try_into().ok()
    }

    fn to_items(&self) -> Option<Vec<Cf>> {
        // SAFETY: a plain getter.
        if !self.is(unsafe { CFArrayGetTypeID() }) {
            return None;
        }
        // SAFETY: `self.0` is an array.
        let count = unsafe { CFArrayGetCount(self.0) };
        (0..count)
            .map(|at| {
                // SAFETY: the index is inside the array.
                let item = unsafe { CFArrayGetValueAtIndex(self.0, at) };
                // SAFETY: the array holds objects (accessibility has no
                // other arrays). It keeps its own reference, so `Cf` needs
                // another one.
                (!item.is_null()).then(|| Cf(unsafe { CFRetain(item) }))
            })
            .collect()
    }
}

impl Clone for Cf {
    fn clone(&self) -> Self {
        // SAFETY: `self.0` is a live object.
        Self(unsafe { CFRetain(self.0) })
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: this reference is ours to give up.
        unsafe { CFRelease(self.0) }
    }
}

/// A control, window or app. Two of them are equal if they name the same
/// one, which is decided here, without asking the app.
#[derive(Clone)]
struct Element(Cf);

impl Element {
    fn from_cf(object: Cf) -> Option<Self> {
        // SAFETY: a plain getter.
        object
            .is(unsafe { AXUIElementGetTypeID() })
            .then_some(Self(object))
    }

    fn process_id(&self) -> Option<i32> {
        let mut pid = 0;
        // SAFETY: `self` is an accessibility element.
        let failed = unsafe { AXUIElementGetPid(self.0 .0, &mut pid) };
        (failed == 0 && pid > 0).then_some(pid)
    }
}

impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        // SAFETY: both are live objects.
        unsafe { CFEqual(self.0 .0, other.0 .0) != 0 }
    }
}

impl Eq for Element {}

// SAFETY: AXUIElement is an immutable CFType reference. Accessibility
// queries may run from any thread, and Core Foundation retain/release is
// thread-safe. The identity is carried through the Send translation outcome
// but only used by the main-thread desktop adapter.
unsafe impl Send for Element {}
// SAFETY: as above.
unsafe impl Sync for Element {}

/// Why a call gave nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoReply {
    /// The app said no.
    Refused,
    /// It was sent, but no answer came in time.
    TimedOut,
    /// The time was over before it was sent.
    NotSent,
}

/// Calls that share one deadline. The first one without an answer ends it.
struct Session {
    deadline: Instant,
    over: Cell<bool>,
}

impl Session {
    fn within(budget: Duration) -> Self {
        Self {
            deadline: Instant::now() + budget,
            over: Cell::new(false),
        }
    }

    /// Make one call to the app that `element` belongs to.
    fn call(&self, element: &Element, call: impl FnOnce(CFTypeRef) -> i32) -> Result<(), NoReply> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        // Zero would mean the default of six seconds.
        if self.over.get() || left < Duration::from_millis(1) {
            self.over.set(true);
            return Err(NoReply::NotSent);
        }
        let element = element.0 .0;
        // SAFETY: `element` is a live accessibility element. For the
        // system-wide one this sets the default of the whole process,
        // where nobody else makes such calls.
        unsafe { AXUIElementSetMessagingTimeout(element, left.as_secs_f32()) };
        match call(element) {
            0 => Ok(()),
            CANNOT_COMPLETE => {
                self.over.set(true);
                Err(NoReply::TimedOut)
            }
            _ => Err(NoReply::Refused),
        }
    }

    fn attribute(&self, element: &Element, name: &str) -> Option<Cf> {
        let name = Cf::string(name)?;
        let mut value = null();
        // SAFETY: a live element and string, and a place for the result.
        self.call(element, |element| unsafe {
            AXUIElementCopyAttributeValue(element, name.0, &mut value)
        })
        .ok()?;
        // SAFETY: "Copy" hands the result over.
        unsafe { Cf::owned(value) }
    }

    fn element(&self, of: &Element, name: &str) -> Option<Element> {
        self.attribute(of, name).and_then(Element::from_cf)
    }

    fn text(&self, element: &Element, name: &str) -> Option<String> {
        self.attribute(element, name)?.to_text()
    }

    fn attribute_names(&self, element: &Element) -> Option<Vec<String>> {
        let mut names = null();
        // SAFETY: a live element, and a place for the result.
        self.call(element, |element| unsafe {
            AXUIElementCopyAttributeNames(element, &mut names)
        })
        .ok()?;
        // SAFETY: "Copy" hands the result over.
        let names = unsafe { Cf::owned(names) }?;
        names.to_items()?.iter().map(Cf::to_text).collect()
    }

    fn can_set(&self, element: &Element, name: &str) -> bool {
        let Some(name) = Cf::string(name) else {
            return false;
        };
        let mut settable = 0;
        // SAFETY: a live element and string, and a place for the result.
        let answer = self.call(element, |element| unsafe {
            AXUIElementIsAttributeSettable(element, name.0, &mut settable)
        });
        answer.is_ok() && settable != 0
    }

    fn set(&self, element: &Element, name: &str, value: &Cf) -> Result<(), NoReply> {
        let name = Cf::string(name).ok_or(NoReply::NotSent)?;
        // SAFETY: live objects, which the call only reads.
        self.call(element, |element| unsafe {
            AXUIElementSetAttributeValue(element, name.0, value.0)
        })
    }

    fn focused_application(&self) -> Option<Element> {
        // SAFETY: the new element belongs to the caller.
        let everything = unsafe { Cf::owned(AXUIElementCreateSystemWide()) };
        let everything = everything.and_then(Element::from_cf)?;
        self.element(&everything, "AXFocusedApplication")
    }
}

/// Exact macOS paste destination. Accessibility elements are retained rather
/// than reduced to hashes or labels: the same focused window and focused UI
/// element can therefore be recognised without collision-prone tokens.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::platform) struct MacOsDestinationIdentity {
    process_id: i32,
    focused_window: Element,
    focused_ui_element: Element,
}

impl MacOsDestinationIdentity {
    pub(in crate::platform) fn app_key(&self) -> u64 {
        self.process_id as u64
    }
}

impl std::fmt::Debug for MacOsDestinationIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MacOsDestinationIdentity")
            .field("process_id", &self.process_id)
            .finish_non_exhaustive()
    }
}

/// Capture both the focused window and the focused UI element. If either is
/// unavailable (including missing Accessibility permission), refuse to create
/// an identity so inline replacement degrades to clipboard-only.
pub(super) fn focused_destination() -> Option<MacOsDestinationIdentity> {
    let session = Session::within(PATIENT_BUDGET);
    let application = session.focused_application()?;
    Some(MacOsDestinationIdentity {
        process_id: application.process_id()?,
        focused_window: session.element(&application, "AXFocusedWindow")?,
        focused_ui_element: session.element(&application, "AXFocusedUIElement")?,
    })
}

/// The process whose app has the keyboard focus.
pub(super) fn focused_process() -> Option<i32> {
    let session = Session::within(READ_BUDGET);
    session.focused_application()?.process_id()
}

const SELECTED_RANGE: &str = "AXSelectedTextRange";

/// Read the selected text of the focused control. `is_terminal` knows
/// about a process.
pub(super) fn read_selection(budget: Duration, is_terminal: fn(i32) -> bool) -> SelectionRead {
    let session = Session::within(budget);
    let focused = session.focused_application().and_then(|application| {
        Some(Focused {
            element: session.element(&application, "AXFocusedUIElement")?,
            application,
            session: &session,
            is_terminal,
        })
    });
    focused.map_or(SelectionRead::Unavailable, |focused| read_focused(&focused))
}

struct Focused<'a> {
    session: &'a Session,
    application: Element,
    element: Element,
    is_terminal: fn(i32) -> bool,
}

impl FocusedControl for Focused<'_> {
    fn text(&self, attribute: &str) -> Option<String> {
        self.session.text(&self.element, attribute)
    }

    fn selected_pieces(&self) -> Option<usize> {
        let pieces = self
            .session
            .attribute(&self.element, "AXSelectedTextRanges")?;
        pieces.to_items().map(|pieces| pieces.len())
    }

    fn selected_range(&self) -> Option<(usize, usize)> {
        self.session
            .attribute(&self.element, SELECTED_RANGE)?
            .to_range()
    }

    fn attribute_names(&self) -> Option<Vec<String>> {
        self.session.attribute_names(&self.element)
    }

    fn can_set_selected_text(&self) -> bool {
        self.session.can_set(&self.element, SELECTED_TEXT)
    }

    fn is_in_terminal(&self) -> Option<bool> {
        self.application.process_id().map(self.is_terminal)
    }

    fn is_time_over(&self) -> bool {
        self.session.over.get()
    }
}

/// Replace the selected text of the control that `at` names, whatever has
/// the focus by now.
pub(super) fn write_selection(
    at: &MacOsDestinationIdentity,
    expected: &str,
    replacement: &str,
) -> NativeWrite {
    let control = AxControl {
        element: &at.focused_ui_element,
        allowance: Allowance::new(Instant::now(), WRITE_BUDGET),
    };
    replace_verified(&control, expected, replacement, &mut std::thread::sleep)
}

struct AxControl<'a> {
    element: &'a Element,
    allowance: Allowance,
}

impl AxControl<'_> {
    /// Each call has its own chance: one that times out while the app
    /// works on the text must not end the search for the result.
    fn session(&self) -> Session {
        Session::within(self.allowance.to_read(Instant::now(), READ_BUDGET))
    }

    fn attribute(&self, name: &str) -> Option<Cf> {
        self.session().attribute(self.element, name)
    }
}

impl TextControl for AxControl<'_> {
    fn selection(&self) -> Option<(usize, usize)> {
        self.attribute(SELECTED_RANGE)?.to_range()
    }

    fn len(&self) -> Option<usize> {
        self.attribute("AXNumberOfCharacters")?.to_count()
    }

    fn text_in(&self, start: usize, len: usize) -> Option<String> {
        let name = Cf::string("AXStringForRange")?;
        let range = Cf::range(start, len)?;
        let mut value = null();
        self.session()
            // SAFETY: live objects, and a place for the result.
            .call(self.element, |element| unsafe {
                AXUIElementCopyParameterizedAttributeValue(element, name.0, range.0, &mut value)
            })
            .ok()?;
        // SAFETY: "Copy" hands the result over.
        unsafe { Cf::owned(value) }?.to_text()
    }

    fn set_selected_text(&self, text: &str) -> WriteCall {
        let Some(text) = Cf::string(text) else {
            return WriteCall::Refused;
        };
        let time = self.allowance.to_write(Instant::now(), WRITE_BUDGET);
        match Session::within(time).set(self.element, SELECTED_TEXT, &text) {
            Ok(()) => WriteCall::Done,
            Err(NoReply::Refused | NoReply::NotSent) => WriteCall::Refused,
            Err(NoReply::TimedOut) => WriteCall::MayStillArrive,
        }
    }
}

#[cfg(test)]
pub(super) mod test_support {
    use super::*;

    /// Select a range in the focused control, as the mouse would.
    pub(in crate::platform::macos) fn select(start: usize, len: usize) -> bool {
        let session = Session::within(PATIENT_BUDGET);
        let element = session
            .focused_application()
            .and_then(|application| session.element(&application, "AXFocusedUIElement"));
        let (Some(element), Some(range)) = (element, Cf::range(start, len)) else {
            return false;
        };
        session.set(&element, SELECTED_RANGE, &range).is_ok()
    }

    /// All of the text in the focused control.
    pub(in crate::platform::macos) fn whole_text() -> Option<String> {
        let session = Session::within(PATIENT_BUDGET);
        let application = session.focused_application()?;
        let element = session.element(&application, "AXFocusedUIElement")?;
        session.text(&element, "AXValue")
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    }

    /// An attribute, or what macOS says instead.
    fn ask(element: &Element, name: &str) -> Result<Cf, String> {
        let attribute = Cf::string(name).unwrap();
        let mut value = null();
        // SAFETY: a live element and string, and a place for the result,
        // which "Copy" hands over.
        let (error, value) = unsafe {
            AXUIElementSetMessagingTimeout(element.0 .0, 5.0);
            let error = AXUIElementCopyAttributeValue(element.0 .0, attribute.0, &mut value);
            (error, Cf::owned(value))
        };
        value.ok_or_else(|| format!("{name}: error {error}"))
    }

    /// What there is to see of the focus, for the message of a test that
    /// waits for it: that of the whole system and that of `apps`.
    pub(in crate::platform::macos) fn describe_focus(apps: &[i32]) -> String {
        let element = |found: Result<Cf, String>| {
            found.and_then(|found| Element::from_cf(found).ok_or_else(|| "no element".into()))
        };
        let short = |element: &Element, name: &str| {
            let text = ask(element, name).map(|value| value.to_text());
            text.map_or_else(|error| error, |text| format!("{text:?}"))
        };
        let focus_in = |application: &Element| {
            let windows = ask(application, "AXWindows").map(|windows| {
                let windows = windows.to_items().unwrap_or_default();
                let windows = windows.into_iter().filter_map(Element::from_cf);
                let kinds = windows.map(|window| short(&window, "AXSubrole"));
                kinds.collect::<Vec<_>>().join(", ")
            });
            let focused = element(ask(application, "AXFocusedUIElement"))
                .map(|focused| short(&focused, "AXRole"));
            format!("focused {focused:?}, windows {windows:?}")
        };
        // SAFETY: the new element belongs to the caller.
        let everything = unsafe { Cf::owned(AXUIElementCreateSystemWide()) };
        let everything = everything.and_then(Element::from_cf).unwrap();
        let mut seen = match element(ask(&everything, "AXFocusedApplication")) {
            Err(error) => format!("system: {error}"),
            Ok(application) => format!(
                "system: process {:?}, {}",
                application.process_id(),
                focus_in(&application)
            ),
        };
        for pid in apps {
            // SAFETY: as above.
            let application = unsafe { Cf::owned(AXUIElementCreateApplication(*pid)) };
            let application = application.and_then(Element::from_cf).unwrap();
            seen += &format!("\nprocess {pid}: {}", focus_in(&application));
        }
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_survive_the_round_trip() {
        let long = "ä🌍\n".repeat(10_000);
        for text in ["", "Guten Morgen", "a\0b", "👩‍👩‍👧 ﷽ é\r\n", &long] {
            assert_eq!(Cf::string(text).unwrap().to_text().as_deref(), Some(text));
        }
    }

    #[test]
    fn ranges_survive_the_round_trip() {
        for (start, len) in [(0, 0), (7, 5), (1 << 40, 1)] {
            assert_eq!(
                Cf::range(start, len).unwrap().to_range(),
                Some((start, len))
            );
        }
        assert!(Cf::range(usize::MAX, 1).is_none());
    }

    #[test]
    fn an_answer_without_a_value_is_no_object() {
        // SAFETY: null is allowed.
        assert!(unsafe { Cf::owned(null()) }.is_none());
    }

    #[test]
    fn a_value_of_another_kind_is_no_answer() {
        let text = Cf::string("12").unwrap();
        assert_eq!(text.to_range(), None);
        assert_eq!(text.to_count(), None);
        assert!(text.to_items().is_none());
        assert!(Element::from_cf(text).is_none());
        assert_eq!(Cf::range(1, 2).unwrap().to_text(), None);
    }

    #[test]
    fn no_call_is_made_once_the_time_is_over() {
        // SAFETY: the new element belongs to the caller.
        let element = unsafe { Cf::owned(AXUIElementCreateSystemWide()) };
        let element = element.and_then(Element::from_cf).unwrap();
        let late = Session::within(Duration::ZERO);
        let answer = late.call(&element, |_| panic!("the time was over"));
        assert_eq!(answer, Err(NoReply::NotSent));

        // One call without an answer ends the session.
        let session = Session::within(Duration::from_secs(60));
        assert_eq!(session.call(&element, |_| 0), Ok(()));
        assert_eq!(session.call(&element, |_| -25205), Err(NoReply::Refused));
        let answer = session.call(&element, |_| CANNOT_COMPLETE);
        assert_eq!(answer, Err(NoReply::TimedOut));
        let answer = session.call(&element, |_| panic!("the session was over"));
        assert_eq!(answer, Err(NoReply::NotSent));
    }
}
