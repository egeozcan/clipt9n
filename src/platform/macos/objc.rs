//! Sending Objective-C messages.
//!
//! The objects that come back belong to the [`Pool`] around the call,
//! unless the caller made them.

use std::ffi::{c_void, CStr, CString};
use std::os::raw::c_char;

use super::{
    objc_autoreleasePoolPop, objc_autoreleasePoolPush, objc_getClass, objc_msgSend,
    sel_registerName, Class, Id, Sel,
};

/// Frees, when dropped, what the calls below returned.
pub(super) struct Pool(*mut c_void);

impl Pool {
    pub(super) fn new() -> Self {
        // SAFETY: popped again in `drop`, in reverse order.
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // SAFETY: the pool that `new` pushed on this thread.
        unsafe { objc_autoreleasePoolPop(self.0) }
    }
}

/// Send a message without arguments.
///
/// # Safety
/// `to` responds to `message`, which takes nothing and returns an `R`.
pub(super) unsafe fn send<R>(to: Id, message: &CStr) -> R {
    let send: extern "C" fn(Id, Sel) -> R = std::mem::transmute(objc_msgSend as *const ());
    send(to, sel_registerName(message.as_ptr()))
}

/// Send a message with one argument.
///
/// # Safety
/// `to` responds to `message`, which takes an `A` and returns an `R`.
pub(super) unsafe fn send1<A, R>(to: Id, message: &CStr, argument: A) -> R {
    let send: extern "C" fn(Id, Sel, A) -> R = std::mem::transmute(objc_msgSend as *const ());
    send(to, sel_registerName(message.as_ptr()), argument)
}

/// Send a message with two arguments.
///
/// # Safety
/// `to` responds to `message`, which takes an `A` and a `B` and returns an
/// `R`.
pub(super) unsafe fn send2<A, B, R>(to: Id, message: &CStr, first: A, second: B) -> R {
    let send: extern "C" fn(Id, Sel, A, B) -> R = std::mem::transmute(objc_msgSend as *const ());
    send(to, sel_registerName(message.as_ptr()), first, second)
}

pub(super) fn non_null(object: Id) -> Option<Id> {
    (!object.is_null()).then_some(object)
}

pub(super) fn class(name: &CStr) -> Option<Class> {
    // SAFETY: looks a name up; the string ends with a zero.
    non_null(unsafe { objc_getClass(name.as_ptr()) })
}

/// The objects of an NSArray. They live as long as the pool.
pub(super) fn array(array: Id) -> Option<Vec<Id>> {
    let array = non_null(array)?;
    // SAFETY: the callers pass an NSArray, and every index is inside it.
    unsafe {
        let count: usize = send(array, c"count");
        (0..count)
            .map(|at| non_null(send1(array, c"objectAtIndex:", at)))
            .collect()
    }
}

/// The text of an NSString.
pub(super) fn text_of(string: Id) -> Option<String> {
    let string = non_null(string)?;
    // SAFETY: the callers pass an NSString. The bytes end with a zero and
    // are copied right away.
    unsafe {
        let utf8: *const c_char = send(string, c"UTF8String");
        (!utf8.is_null()).then(|| CStr::from_ptr(utf8).to_string_lossy().into_owned())
    }
}

pub(super) fn string(text: &str) -> Option<Id> {
    let text = CString::new(text).ok()?;
    // SAFETY: a class method that copies a string that ends with a zero.
    non_null(unsafe { send1(class(c"NSString")?, c"stringWithUTF8String:", text.as_ptr()) })
}
