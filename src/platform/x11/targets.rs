//! What a clipboard owner offers, and whether it could be put back.

/// The formats on offer, by what a copy of ours would do to them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Offer {
    /// The clipboard is empty.
    Nothing,
    /// Nothing but text.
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
    "HOSTNAME",
    "HOST_NAME",
    "IP_ADDRESS",
    "OWNER_OS",
    "USER",
];

const TEXT: &[&str] = &["UTF8_STRING", "STRING", "TEXT", "COMPOUND_TEXT", "C_STRING"];

/// The formats that toolkits derive from a picture they have, in lower
/// case.
const PIXELS: &[&str] = &[
    "pixmap",
    "bitmap",
    "application/x-qt-image",
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/jfif",
    "image/bmp",
    "image/x-bmp",
    "image/x-ms-bmp",
    "image/tif",
    "image/tiff",
    "image/webp",
    "image/avif",
    "image/jxl",
    "image/ico",
    "image/icon",
    "image/x-ico",
    "image/x-icon",
    "image/x-win-bitmap",
    "image/cur",
    "image/icns",
    "image/pbm",
    "image/pgm",
    "image/ppm",
    "image/wbmp",
    "image/xbm",
    "image/xpm",
    "image/vnd.microsoft.icon",
    "application/ico",
    "text/ico",
];

/// Formats next to HTML or text that only the same app can use. GTK, Java
/// and Vim offer theirs with every copy, also of plain text.
fn expendable(target: &str) -> bool {
    target.starts_with("chromium/")
        || target.starts_with("text/_moz_html")
        || target.starts_with("JAVA_DATAFLAVOR:")
        || matches!(
            target,
            "text/x-moz-url-priv"
                | "GTK_TEXT_BUFFER_CONTENTS"
                | "application/x-gtk-text-buffer-rich-text"
                | "_VIM_TEXT"
                | "_VIMENC_TEXT"
        )
}

pub(super) fn classify<S: AsRef<str>>(targets: &[S]) -> Offer {
    let (mut text, mut html, mut png, mut pixels) = (false, false, false, false);
    let (mut markdown, mut open_document, mut own) = (false, false, false);
    for target in targets {
        let target = target.as_ref();
        if PROTOCOL.contains(&target) {
            continue;
        }
        if expendable(target) {
            own = true;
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
            "text/markdown" => markdown = true,
            "application/vnd.oasis.opendocument.text" => open_document = true,
            _ if PIXELS.contains(&kind) => {
                pixels = true;
                png |= kind == "image/png";
            }
            _ => return Offer::Other,
        }
    }
    // Qt's text fields offer both of these next to the HTML, even for plain
    // text. Elsewhere they are a document of their own.
    if (markdown || open_document) && !(markdown && text && html) {
        return Offer::Other;
    }
    match (text, html, pixels) {
        (false, false, false) if own => Offer::Other,
        (false, false, false) => Offer::Nothing,
        (true, false, false) => Offer::Text,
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
        offers(&[], Offer::Nothing);
        offers(&["TARGETS", "TIMESTAMP"], Offer::Nothing);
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
        // Swing.
        offers(
            &[
                "JAVA_DATAFLAVOR:application/x-java-jvm-local-objectref; class=java.lang.String",
                "STRING",
                "TEXT",
                "UTF8_STRING",
                "text/plain",
                "text/plain;charset=UTF-16LE",
                "text/plain;charset=unicode",
            ],
            Offer::Text,
        );
        // xterm, which doesn't list `TARGETS` itself.
        offers(
            &[
                "CLASS",
                "CLIENT_WINDOW",
                "COMPOUND_TEXT",
                "HOSTNAME",
                "IP_ADDRESS",
                "LENGTH",
                "LIST_LENGTH",
                "NAME",
                "OWNER_OS",
                "STRING",
                "TEXT",
                "TIMESTAMP",
                "USER",
                "UTF8_STRING",
            ],
            Offer::Text,
        );
        // Vim.
        offers(
            &[
                "TARGETS",
                "_VIMENC_TEXT",
                "_VIM_TEXT",
                "UTF8_STRING",
                "STRING",
            ],
            Offer::Text,
        );
    }

    #[test]
    fn qt_offers_plain_text_as_a_document_too() {
        let qt = [
            "MULTIPLE",
            "SAVE_TARGETS",
            "STRING",
            "TARGETS",
            "TEXT",
            "TIMESTAMP",
            "UTF8_STRING",
            "application/vnd.oasis.opendocument.text",
            "text/html",
            "text/markdown",
            "text/plain",
        ];
        offers(&qt, Offer::Formatted);
        offers(&["text/markdown", "text/plain"], Offer::Other);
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
        // Qt.
        offers(
            &[
                "BITMAP",
                "MULTIPLE",
                "PIXMAP",
                "SAVE_TARGETS",
                "TARGETS",
                "TIMESTAMP",
                "application/x-qt-image",
                "image/bmp",
                "image/cur",
                "image/icns",
                "image/ico",
                "image/jfif",
                "image/jpeg",
                "image/jpg",
                "image/pbm",
                "image/pgm",
                "image/png",
                "image/ppm",
                "image/tif",
                "image/tiff",
                "image/wbmp",
                "image/webp",
                "image/xbm",
                "image/xpm",
            ],
            Offer::Picture,
        );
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
        // What only its own app can use is lost without the text.
        offers(&["chromium/x-web-custom-data"], Offer::Other);
        offers(&["JAVA_DATAFLAVOR:x/y; class=Z"], Offer::Other);
        // HTML alone can't be told from text alone when it is put back.
        offers(&["text/html"], Offer::Other);
    }
}
