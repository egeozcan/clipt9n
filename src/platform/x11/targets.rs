//! What a clipboard owner offers, and whether it could be put back.

/// The formats on offer, by what a copy of ours would do to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Offer {
    /// Nothing but text, or nothing at all.
    Text,
    /// Text and its HTML; anything else can go.
    Formatted,
    /// A picture without text.
    Picture,
    /// Something that would be lost.
    Other,
}

/// Questions about the owner or the transfer, not contents (ICCCM and Xmu).
const PROTOCOL: &[&str] = &[
    "TARGETS",
    "MULTIPLE",
    "TIMESTAMP",
    "SAVE_TARGETS",
    "DELETE",
    "LENGTH",
    "LIST_LENGTH",
    "NAME",
    "CLASS",
    "CLIENT_WINDOW",
    "HOST_NAME",
    "OWNER_OS",
    "USER",
];

const TEXT: &[&str] = &["UTF8_STRING", "STRING", "TEXT", "COMPOUND_TEXT", "C_STRING"];

/// The formats that toolkits derive from a picture they have.
const PIXELS: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/bmp",
    "image/x-bmp",
    "image/x-ms-bmp",
    "image/tiff",
    "image/webp",
    "image/avif",
    "image/jxl",
    "image/ico",
    "image/icon",
    "image/x-ico",
    "image/x-icon",
    "image/x-win-bitmap",
    "image/vnd.microsoft.icon",
    "application/ico",
    "text/ico",
];

/// Formats next to HTML or text that only the same app can use. GTK offers
/// both of its own with every copy from a text view, also of plain text.
fn expendable(target: &str) -> bool {
    target.starts_with("chromium/")
        || target.starts_with("text/_moz_html")
        || matches!(
            target,
            "text/x-moz-url-priv"
                | "GTK_TEXT_BUFFER_CONTENTS"
                | "application/x-gtk-text-buffer-rich-text"
        )
}

pub(super) fn classify<S: AsRef<str>>(targets: &[S]) -> Offer {
    let (mut text, mut html, mut png, mut pixels) = (false, false, false, false);
    for target in targets {
        let target = target.as_ref();
        if PROTOCOL.contains(&target) || expendable(target) {
            continue;
        }
        if TEXT.contains(&target) {
            text = true;
            continue;
        }
        let lower = target.to_ascii_lowercase();
        // Without parameters such as ";charset=utf-8".
        let kind = lower.split(';').next().unwrap_or_default().trim();
        match kind {
            "text/plain" | "text/unicode" => text = true,
            "text/html" => html = true,
            _ if PIXELS.contains(&kind) => {
                pixels = true;
                png |= kind == "image/png";
            }
            _ => return Offer::Other,
        }
    }
    match (text, html, pixels) {
        (_, false, false) => Offer::Text,
        (true, true, false) => Offer::Formatted,
        // The HTML of a copied picture only names it.
        (false, _, true) if png => Offer::Picture,
        _ => Offer::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn offers(targets: &[&str], expected: Offer) {
        assert_eq!(classify(targets), expected, "{targets:?}");
    }

    #[test]
    fn text_in_its_many_names_is_text() {
        offers(&[], Offer::Text);
        offers(&["TARGETS", "TIMESTAMP"], Offer::Text);
        offers(
            &[
                "TIMESTAMP",
                "TARGETS",
                "MULTIPLE",
                "SAVE_TARGETS",
                "UTF8_STRING",
                "COMPOUND_TEXT",
                "TEXT",
                "STRING",
                "text/plain;charset=utf-8",
                "text/plain;charset=ANSI_X3.4-1968",
                "text/plain",
                "GTK_TEXT_BUFFER_CONTENTS",
                "application/x-gtk-text-buffer-rich-text",
            ],
            Offer::Text,
        );
        offers(&["text/plain;charset=UTF-8", "chromium/x"], Offer::Text);
    }

    #[test]
    fn browser_copies_are_text_with_html() {
        // Chromium, then Firefox.
        offers(
            &[
                "TIMESTAMP",
                "TARGETS",
                "SAVE_TARGETS",
                "MULTIPLE",
                "chromium/x-internal-source-rfh-token",
                "chromium/x-source-url",
                "chromium/x-web-custom-data",
                "STRING",
                "UTF8_STRING",
                "TEXT",
                "text/plain;charset=utf-8",
                "text/plain",
                "text/html",
            ],
            Offer::Formatted,
        );
        offers(
            &[
                "TARGETS",
                "text/html",
                "text/_moz_htmlcontext",
                "text/_moz_htmlinfo",
                "UTF8_STRING",
                "STRING",
                "text/x-moz-url-priv",
            ],
            Offer::Formatted,
        );
        offers(&["text/html;charset=utf-8", "text/plain"], Offer::Formatted);
    }

    #[test]
    fn a_picture_is_one_only_without_text() {
        offers(&["TARGETS", "image/png"], Offer::Picture);
        offers(&["image/png", "image/bmp", "image/jpeg"], Offer::Picture);
        offers(&["image/png", "text/html"], Offer::Picture);
        offers(&["image/png", "UTF8_STRING"], Offer::Other);
        offers(&["image/png", "UTF8_STRING", "text/html"], Offer::Other);
        // Only PNG can be read and put back.
        offers(&["image/jpeg"], Offer::Other);
        // A drawing is more than its pixels.
        offers(&["image/png", "image/svg+xml"], Offer::Other);
    }

    #[test]
    fn anything_else_would_be_lost() {
        for target in [
            "text/uri-list",
            "x-special/gnome-copied-files",
            "text/x-moz-url",
            "text/rtf",
            "application/x-openoffice-embed-source-xml;windows_formatname=\"Star Embed Source (XML)\"",
            "application/vnd.oasis.opendocument.text",
            "x-kde-passwordManagerHint",
            "_SOMETHING_NEW",
        ] {
            offers(&[target], Offer::Other);
            offers(&["TARGETS", "UTF8_STRING", target], Offer::Other);
            offers(&["UTF8_STRING", "text/html", target], Offer::Other);
        }
        // HTML alone can't be told from text alone when it is put back.
        offers(&["text/html"], Offer::Other);
    }
}
