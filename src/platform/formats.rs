//! Which clipboard formats survive being read, replaced by a copy and
//! written back. Everything that isn't known to is a reason to leave the
//! clipboard alone.

/// The most that is held in memory while a copy uses the clipboard.
pub(super) const MAX_BYTES: usize = 4 * 1024 * 1024;

/// macOS types (and legacy names) that carry nothing but plain text. Rich
/// text, HTML, files, images, `org.nspasteboard.*` markers (concealed,
/// transient) and anything unknown are not on this list.
pub(super) const PASTEBOARD_TEXT: &[&str] = &[
    "public.utf8-plain-text",
    "public.utf16-plain-text",
    "public.utf16-external-plain-text",
    "public.plain-text",
    "public.text",
    "NSStringPboardType",
];

/// What browsers and text editors add to a copy of formatted text. All of
/// it is plain data: the same bytes give the same pasteboard.
const PASTEBOARD_RICH: &[&str] = &[
    "public.html",
    "public.rtf",
    "com.apple.webarchive",
    "com.apple.WebKit.custom-pasteboard-data",
    "public.url",
    "public.url-name",
];

/// Whether a pasteboard item with these types can be put back. Files,
/// pictures, the markers of password managers (`org.nspasteboard.*`) and
/// what comes from another device can't.
pub(super) fn pasteboard_can_be_put_back<S: AsRef<str>>(types: &[S]) -> bool {
    !types.is_empty()
        && types.iter().map(AsRef::as_ref).all(|name| {
            PASTEBOARD_TEXT.contains(&name)
                || PASTEBOARD_RICH.contains(&name)
                || name.starts_with("org.chromium.")
                || name.starts_with("org.mozilla.")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_and_editor_copies_can_be_put_back() {
        for types in [
            // Chrome
            &[
                "public.html",
                "public.utf8-plain-text",
                "org.chromium.internal.source-rfh-token",
                "org.chromium.source-url",
                "org.chromium.web-custom-data",
            ][..],
            // Safari
            &[
                "com.apple.webarchive",
                "public.rtf",
                "public.html",
                "public.utf8-plain-text",
                "com.apple.WebKit.custom-pasteboard-data",
            ],
            // Firefox
            &[
                "public.utf8-plain-text",
                "public.html",
                "org.mozilla.custom-clipdata",
            ],
            // TextEdit
            &["public.rtf", "public.utf8-plain-text"],
            &["public.url", "public.url-name", "public.utf8-plain-text"],
        ] {
            assert!(pasteboard_can_be_put_back(types), "{types:?}");
        }
    }

    #[test]
    fn a_pasteboard_that_would_lose_something_is_left_alone() {
        for name in [
            "public.file-url",
            "public.png",
            "public.tiff",
            "com.apple.flat-rtfd",
            "com.adobe.pdf",
            "org.nspasteboard.ConcealedType",
            "org.nspasteboard.TransientType",
            "com.apple.is-remote-clipboard",
            "com.microsoft.DataObject",
            "dyn.ah62d4rv4gu8yc6durvwwa3xmrvw1gkdusm1044pxqyuha2pxsvw0e55bsmwca7d3sbwu",
        ] {
            let types = ["public.utf8-plain-text", name];
            assert!(!pasteboard_can_be_put_back(&types), "{name}");
        }
        assert!(!pasteboard_can_be_put_back::<&str>(&[]));
    }
}
