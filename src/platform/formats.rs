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

/// What becomes of one Windows clipboard format while a copy uses the
/// clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowsFormat {
    /// Its bytes are kept and put back.
    Keep,
    /// It describes a live object of the app that copied. The text formats
    /// next to it stand on their own, so it is dropped.
    Skip,
    /// The clipboard is left alone.
    Refuse,
}

/// Predefined formats for text, and the locale that goes with them. The
/// others hold files, pictures or handles.
pub(super) const WINDOWS_TEXT: &[u32] = &[
    1,  // CF_TEXT
    7,  // CF_OEMTEXT
    13, // CF_UNICODETEXT
    16, // CF_LOCALE
];

const WINDOWS_RICH: &[&str] = &[
    "HTML Format",
    "Rich Text Format",
    "Chromium Web Custom MIME Data Format",
    // Firefox
    "text/html",
    "text/_moz_htmlcontext",
    "text/_moz_htmlinfo",
    "text/x-moz-url-priv",
];

/// Added by OLE, which Firefox and Office copy through. Objects that
/// matter bring formats of their own, which are refused.
const WINDOWS_LIVE: &[&str] = &["DataObject", "Ole Private Data"];

/// `name` is `None` for a predefined format. Windows ignores the case of
/// registered names.
pub(super) fn windows_format(id: u32, name: Option<&str>) -> WindowsFormat {
    let Some(name) = name else {
        return if WINDOWS_TEXT.contains(&id) {
            WindowsFormat::Keep
        } else {
            WindowsFormat::Refuse
        };
    };
    let is = |known: &&str| known.eq_ignore_ascii_case(name);
    let source = "chromium internal source ";
    if WINDOWS_RICH.iter().any(is) || name.to_ascii_lowercase().starts_with(source) {
        WindowsFormat::Keep
    } else if WINDOWS_LIVE.iter().any(is) {
        WindowsFormat::Skip
    } else {
        WindowsFormat::Refuse
    }
}

/// The copied part of Windows' `HTML Format`: a header with byte offsets,
/// then a page around the part. `None` if the offsets make no sense.
pub(super) fn cf_html_fragment(data: &[u8]) -> Option<String> {
    let offset = |key: &str| -> Option<usize> {
        // The header is ASCII and ends where the page starts.
        data.split(|byte| *byte == b'\n' || *byte == b'\r')
            .take_while(|line| !line.starts_with(b"<"))
            .find_map(|line| std::str::from_utf8(line).ok()?.strip_prefix(key))?
            .trim()
            .parse()
            .ok()
    };
    let part = data.get(offset("StartFragment:")?..offset("EndFragment:")?)?;
    String::from_utf8(part.to_vec()).ok()
}

/// Whether RTF holds a picture, an embedded object or a table, or can't be
/// read. Only for copies without HTML.
pub(super) fn rtf_has_objects(data: Option<&[u8]>) -> bool {
    const OBJECTS: &[&[u8]] = &[b"\\pict", b"\\object", b"\\trowd"];
    data.is_none_or(|data| {
        OBJECTS
            .iter()
            .any(|word| data.windows(word.len()).any(|part| part == *word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtf_with_more_than_text_is_noticed() {
        let has = |rtf: &str| rtf_has_objects(Some(rtf.as_bytes()));
        assert!(!has(
            r"{\rtf1{\fonttbl{\f0 Arial;}}\b Guten\b0  Morgen\par}"
        ));
        assert!(has(r"{\rtf1 a{\pict\pngblip 00}b}"));
        assert!(has(r"{\rtf1 a{\object\objemb}b}"));
        assert!(has(r"{\rtf1 \trowd\cellx1000 a\cell\row}"));
        assert!(rtf_has_objects(None), "too much, or not readable");
    }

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

    #[test]
    fn windows_formats_of_browser_copies_are_kept_or_can_go() {
        use WindowsFormat::{Keep, Refuse, Skip};
        for id in [1, 7, 13, 16] {
            assert_eq!(windows_format(id, None), Keep, "{id}");
        }
        // CF_BITMAP, CF_METAFILEPICT, CF_DIB, CF_HDROP, CF_DIBV5, private
        for id in [2, 3, 8, 15, 17, 0x200] {
            assert_eq!(windows_format(id, None), Refuse, "{id}");
        }
        let registered = |name| windows_format(0xc0de, Some(name));
        for name in [
            "HTML Format",
            "html format",
            "Rich Text Format",
            "Chromium internal source RFH token",
            "Chromium internal source URL",
            "Chromium Web Custom MIME Data Format",
            "text/html",
            "text/_moz_htmlcontext",
            "text/_moz_htmlinfo",
            "text/x-moz-url-priv",
        ] {
            assert_eq!(registered(name), Keep, "{name}");
        }
        assert_eq!(registered("DataObject"), Skip);
        assert_eq!(registered("Ole Private Data"), Skip);
        for name in [
            "FileNameW",
            "Shell IDList Array",
            "PNG",
            "Embed Source",
            "Object Descriptor",
            "Link Source",
            "XML Spreadsheet",
            "ExcludeClipboardContentFromMonitorProcessing",
            "CanIncludeInClipboardHistory",
            "CanUploadToCloudClipboard",
            "",
        ] {
            assert_eq!(registered(name), Refuse, "{name}");
        }
    }

    #[test]
    fn the_copied_part_of_cf_html_is_found_by_its_offsets() {
        let page = |start: usize, end: usize, body: &str| {
            format!(
                "Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000999\r\n\
                 StartFragment:{start:010}\r\nEndFragment:{end:010}\r\n{body}\0"
            )
        };
        let body =
            "<html><body><!--StartFragment--><b>Grüße 🌍</b><!--EndFragment--></body></html>";
        let header = page(0, 0, "").len() - 1;
        let fragment = "<b>Grüße 🌍</b>";
        let start = header + body.find(fragment).unwrap();
        let end = start + fragment.len();
        let found = |data: String| cf_html_fragment(data.as_bytes());
        assert_eq!(found(page(start, end, body)).as_deref(), Some(fragment));

        assert_eq!(found(page(end, start, body)), None, "backwards");
        assert_eq!(found(page(start, 99_999, body)), None, "too long");
        assert_eq!(found(page(start, end - 5, body)), None, "half a character");
        assert_eq!(found(body.into()), None, "no header");
        let lie = format!("<p>StartFragment:0\nEndFragment:3\n{body}");
        assert_eq!(found(lie), None, "only the header counts");
        assert_eq!(
            found("StartFragment:-1\r\nEndFragment:-1\r\n<b>".into()),
            None
        );
        assert_eq!(cf_html_fragment(&[0xff, b'\n', 0]), None);
    }
}
