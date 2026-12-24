//! Server-sent events, the format of streamed replies.

/// A single line longer than this is no reply.
const MAX_LINE: usize = 1024 * 1024;

/// Cuts a stream of bytes into events. Chunks can end anywhere, also
/// inside a character.
#[derive(Default)]
pub(super) struct SseDecoder {
    line: Vec<u8>,
    /// The `data` lines of the event so far.
    data: Option<String>,
    /// The last byte was `\r`, so a `\n` now belongs to it.
    after_return: bool,
}

/// A line passed [`MAX_LINE`].
#[derive(Debug, PartialEq, Eq)]
pub(super) struct LineTooLong;

impl SseDecoder {
    /// The `data` of every event that is complete now.
    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<Vec<String>, LineTooLong> {
        let mut events = Vec::new();
        for &byte in bytes {
            let after_return = std::mem::replace(&mut self.after_return, byte == b'\r');
            match byte {
                b'\n' if after_return => {}
                b'\n' | b'\r' => events.extend(self.end_line()),
                _ if self.line.len() == MAX_LINE => return Err(LineTooLong),
                _ => self.line.push(byte),
            }
        }
        Ok(events)
    }

    /// The last event, if the stream ended without the blank line after it.
    pub(super) fn finish(&mut self) -> Option<String> {
        self.end_line().or_else(|| self.data.take())
    }

    fn end_line(&mut self) -> Option<String> {
        if self.line.is_empty() {
            return self.data.take();
        }
        let line = std::mem::take(&mut self.line);
        let line = String::from_utf8_lossy(&line);
        // Also skips comments (":") and the fields event, id and retry.
        // Both APIs repeat the event's name in its data.
        if let Some(value) = line.strip_prefix("data") {
            if let Some(value) = value.strip_prefix(':') {
                let value = value.strip_prefix(' ').unwrap_or(value);
                let data = self.data.get_or_insert_default();
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(value);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(chunks: &[&[u8]]) -> Vec<String> {
        let mut decoder = SseDecoder::default();
        let mut events = Vec::new();
        for chunk in chunks {
            events.extend(decoder.push(chunk).unwrap());
        }
        events.extend(decoder.finish());
        events
    }

    const STREAM: &str = ": hello\n\nevent: a\nid: 7\ndata: {\"text\": \"Grüße 漢 🌍\"}\n\nretry: 5\n\ndata:one\ndata: two\n\ndata: [DONE]\n\n";

    #[test]
    fn chunks_can_end_anywhere() {
        let expected = ["{\"text\": \"Grüße 漢 🌍\"}", "one\ntwo", "[DONE]"];
        for stream in [
            STREAM.to_string(),
            STREAM.replace('\n', "\r\n"),
            STREAM.replace('\n', "\r"),
        ] {
            let bytes = stream.as_bytes();
            assert_eq!(events(&[bytes]), expected);
            let single: Vec<&[u8]> = bytes.chunks(1).collect();
            assert_eq!(events(&single), expected);
            for size in 2..9 {
                let chunks: Vec<&[u8]> = bytes.chunks(size).collect();
                assert_eq!(events(&chunks), expected, "{size}");
            }
        }
    }

    #[test]
    fn the_last_event_needs_no_blank_line() {
        assert_eq!(events(&[b"data: [DONE]"]), ["[DONE]"]);
        assert_eq!(events(&[b"data: [DONE]\n"]), ["[DONE]"]);
        assert!(events(&[b": ping\n\n", b"\n\n", b"event: ping\n\n"]).is_empty());
        assert!(events(&[b"database: x\n\ndata\n\n"]).is_empty());
    }

    #[test]
    fn an_endless_line_is_an_error() {
        let mut decoder = SseDecoder::default();
        let chunk = vec![b'x'; MAX_LINE];
        assert_eq!(decoder.push(&chunk), Ok(vec![]));
        assert_eq!(decoder.push(b"x"), Err(LineTooLong));
    }
}
