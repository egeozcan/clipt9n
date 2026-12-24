//! The pasteboard: what is on it, and taking formatted text off it and
//! putting it back.

use std::os::raw::c_long;

use super::objc::{array, class, non_null, send, send1, send2, string, text_of, Pool};
use super::Id;
use crate::platform::formats::{pasteboard_can_be_put_back, MAX_BYTES, PASTEBOARD_TEXT};
use crate::platform::RichClipboard;

fn general_pasteboard() -> Option<Id> {
    // SAFETY: a class method that returns the shared pasteboard.
    non_null(unsafe { send(class(c"NSPasteboard")?, c"generalPasteboard") })
}

/// `[NSPasteboard generalPasteboard].changeCount`
pub(super) fn change_count() -> Option<i64> {
    let _pool = Pool::new();
    Some(change_count_of(general_pasteboard()?))
}

fn change_count_of(pasteboard: Id) -> i64 {
    // SAFETY: `pasteboard` is an NSPasteboard, here and in all of this
    // file.
    unsafe { send::<c_long>(pasteboard, c"changeCount") }
}

/// Plain means a genuinely empty pasteboard (zero items) or exactly one
/// item whose types are all plain-text representations.
pub(super) fn is_plain(items: &[Vec<String>]) -> bool {
    match items {
        [] => true,
        [types] => !types.is_empty() && types.iter().all(|t| PASTEBOARD_TEXT.contains(&t.as_str())),
        _ => false,
    }
}

/// Each item's type identifiers on the general pasteboard. `None` when
/// anything along the way is nil.
pub(super) fn types() -> Option<Vec<Vec<String>>> {
    let _pool = Pool::new();
    let items = items_of(general_pasteboard()?)?;
    items.into_iter().map(types_of).collect()
}

fn items_of(pasteboard: Id) -> Option<Vec<Id>> {
    // SAFETY: returns an NSArray of NSPasteboardItem, or nil.
    array(unsafe { send(pasteboard, c"pasteboardItems") })
}

fn types_of(item: Id) -> Option<Vec<String>> {
    // SAFETY: `item` is an NSPasteboardItem. Returns an NSArray of NSString.
    let types = array(unsafe { send(item, c"types") })?;
    types.into_iter().map(text_of).collect()
}

/// Everything on the general pasteboard, with its change count, if all of
/// it can be put back.
pub(super) fn snapshot() -> Option<(RichClipboard, i64)> {
    let _pool = Pool::new();
    snapshot_of(general_pasteboard()?)
}

fn snapshot_of(pasteboard: Id) -> Option<(RichClipboard, i64)> {
    let before = change_count_of(pasteboard);
    let items = items_of(pasteboard)?;
    let [item] = items[..] else {
        return None;
    };
    let types = types_of(item)?;
    if !pasteboard_can_be_put_back(&types) {
        return None;
    }
    let mut total = 0;
    let mut formats = Vec::with_capacity(types.len());
    for name in types {
        let bytes = data_of(item, &name, MAX_BYTES - total)?;
        total += bytes.len();
        formats.push((name, bytes));
    }
    let formats = RichClipboard(formats);
    // Find out now whether AppKit takes it all, while nothing is lost yet.
    drop(NewItem::with(&formats)?);
    (change_count_of(pasteboard) == before).then_some((formats, before))
}

/// The bytes of one type, unless there are more than `at_most`.
fn data_of(item: Id, name: &str, at_most: usize) -> Option<Vec<u8>> {
    // SAFETY: `item` is an NSPasteboardItem. Returns NSData or nil.
    let data = non_null(unsafe { send1::<Id, Id>(item, c"dataForType:", string(name)?) })?;
    // SAFETY: `data` is an NSData, which lives as long as the pool.
    unsafe {
        let len: usize = send(data, c"length");
        if len > at_most {
            return None;
        }
        let bytes: *const u8 = send(data, c"bytes");
        if len == 0 || bytes.is_null() {
            return (len == 0).then(Vec::new);
        }
        Some(std::slice::from_raw_parts(bytes, len).to_vec())
    }
}

/// Replace the general pasteboard with what [`snapshot`] took from it.
/// `false`: it didn't take it.
pub(super) fn restore(saved: &RichClipboard) -> bool {
    let _pool = Pool::new();
    general_pasteboard().is_some_and(|pasteboard| restore_to(pasteboard, saved))
}

fn restore_to(pasteboard: Id, saved: &RichClipboard) -> bool {
    let (Some(item), Some(arrays)) = (NewItem::with(saved), class(c"NSArray")) else {
        return false;
    };
    // SAFETY: an array of one NSPasteboardItem, which is what the
    // pasteboard takes. `item` lives until after the last call.
    unsafe {
        let Some(items) = non_null(send1(arrays, c"arrayWithObject:", item.0)) else {
            return false;
        };
        send::<c_long>(pasteboard, c"clearContents");
        send1::<Id, u8>(pasteboard, c"writeObjects:", items) != 0
    }
}

/// An NSPasteboardItem of our own.
struct NewItem(Id);

impl NewItem {
    /// `None` if it doesn't take one of the formats.
    fn with(formats: &RichClipboard) -> Option<Self> {
        // SAFETY: the usual way to make an object, which then is ours.
        let item = Self(non_null(unsafe {
            send(send(class(c"NSPasteboardItem")?, c"alloc"), c"init")
        })?);
        for (name, bytes) in &formats.0 {
            // SAFETY: a class method that copies the bytes.
            let data = unsafe {
                let (bytes, len) = (bytes.as_ptr(), bytes.len());
                send2::<_, _, Id>(class(c"NSData")?, c"dataWithBytes:length:", bytes, len)
            };
            let (data, name) = (non_null(data)?, string(name)?);
            // SAFETY: an NSData and an NSString, neither of them nil.
            let taken: u8 = unsafe { send2(item.0, c"setData:forType:", data, name) };
            if taken == 0 {
                return None;
            }
        }
        Some(item)
    }
}

impl Drop for NewItem {
    fn drop(&mut self) {
        // SAFETY: the reference that `with` made.
        unsafe { send(self.0, c"release") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pasteboard that no other app looks at.
    struct Private(Id);

    impl Private {
        fn new() -> Self {
            let class = class(c"NSPasteboard").expect("AppKit");
            // SAFETY: a class method that returns a new pasteboard.
            Self(non_null(unsafe { send(class, c"pasteboardWithUniqueName") }).unwrap())
        }

        fn holds(&self, formats: &[(&str, &[u8])]) {
            assert!(restore_to(self.0, &rich(formats)));
        }
    }

    impl Drop for Private {
        fn drop(&mut self) {
            // SAFETY: frees the pasteboard's contents in the server.
            unsafe { send(self.0, c"releaseGlobally") }
        }
    }

    fn rich(formats: &[(&str, &[u8])]) -> RichClipboard {
        let owned = formats
            .iter()
            .map(|(name, bytes)| (name.to_string(), bytes.to_vec()));
        RichClipboard(owned.collect())
    }

    const WEB: &[(&str, &[u8])] = &[
        (
            "public.html",
            b"<a href=\"https://x.example\">a</a> <b>b</b>",
        ),
        ("public.utf8-plain-text", "a b 🌍".as_bytes()),
        ("org.chromium.source-url", b"https://x.example"),
        ("org.chromium.web-custom-data", &[0, 1, 2, 255]),
    ];

    #[test]
    fn formatted_text_comes_back_byte_for_byte() {
        let _pool = Pool::new();
        let pasteboard = Private::new();
        pasteboard.holds(WEB);
        let (saved, count) = snapshot_of(pasteboard.0).expect("a copy from a browser");
        assert_eq!(saved, rich(WEB));
        assert_eq!(count, change_count_of(pasteboard.0));

        pasteboard.holds(&[("public.utf8-plain-text", b"something else")]);
        assert_ne!(count, change_count_of(pasteboard.0), "a write is noticed");
        assert!(restore_to(pasteboard.0, &saved));
        assert_eq!(snapshot_of(pasteboard.0).unwrap().0, rich(WEB));
    }

    #[test]
    fn what_cannot_be_put_back_is_not_taken() {
        let _pool = Pool::new();
        let pasteboard = Private::new();
        let text: (&str, &[u8]) = ("public.utf8-plain-text", b"secret");
        pasteboard.holds(&[text, ("org.nspasteboard.ConcealedType", b"")]);
        assert!(snapshot_of(pasteboard.0).is_none(), "a password");
        pasteboard.holds(&[text, ("public.png", b"png")]);
        assert!(snapshot_of(pasteboard.0).is_none(), "a picture");
        let big = vec![b'x'; MAX_BYTES];
        pasteboard.holds(&[("public.html", &big)]);
        assert!(snapshot_of(pasteboard.0).is_some());
        pasteboard.holds(&[("public.html", &big), text]);
        assert!(snapshot_of(pasteboard.0).is_none(), "too much");

        // SAFETY: `pasteboard` is an NSPasteboard.
        unsafe { send::<c_long>(pasteboard.0, c"clearContents") };
        assert!(snapshot_of(pasteboard.0).is_none(), "nothing there");
    }
}
