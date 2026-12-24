//! Translations the user looked at and copied, kept encrypted on this
//! computer.
//!
//! - Off until the user turns it on. While it is off there is no file, the
//!   keychain isn't touched, and requests are the same as without it.
//! - Only a copy the user saw in Review is stored, and nothing that looks
//!   like a credential.
//! - Source, result and terms go into the encrypted part of the file and
//!   nowhere else: not into logs, notifications or error messages. That is
//!   why [`Entry`] and [`Suggestion`] leave theirs out when they are
//!   formatted for debugging.

pub mod choose;
#[cfg(test)]
mod corpus;
#[cfg(test)]
pub(crate) mod examples;
mod handle;
mod index;
mod keys;
pub mod learn;
pub mod opposite;
mod opposite_words;
pub mod secret;
pub mod segment;
pub mod similar;
mod store;
#[cfg(test)]
pub(crate) mod store_tests;
pub mod suggest;
mod suggest_words;
pub mod suspect;
mod words;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

use crate::config::{ConnectionId, GlossaryConfig};

pub use handle::{Event, Memory, Notify, Opened};
pub use keys::{KeyStore, Keychain};

/// What an entry holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    /// Everything that was copied. Answers the same text again.
    Whole,
    /// One sentence the user corrected.
    Sentence,
}

/// One stored text with its translation. It is stored as JSON: a field added
/// later needs a default, and an unknown one is ignored.
#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub kind: Kind,
    /// The user changed the result. Otherwise they copied it as it was.
    pub corrected: bool,
    pub source: String,
    pub target: String,
    /// Language of the source, two letters as in the glossary's pairs. `None`
    /// if it wasn't recognized.
    pub lang: Option<String>,
    /// Language of the result, as in config.toml.
    pub code: String,
    /// Its name there: "Deutsch" isn't "Deutsch (formell)".
    pub label: String,
    /// Which template made it, see [`Row::template`].
    pub template: String,
    /// The service that translated it, and the key it was used with.
    pub made_by: Recipient,
    /// What the user replaced in the result, and by what.
    pub replaced: Vec<(String, String)>,
    /// The entry of the whole text this sentence was copied with. The store
    /// sets it.
    pub from: Option<i64>,
    /// Unix time in seconds.
    pub created: i64,
    pub used: i64,
    /// How often it went along with a request, and where to the last time.
    pub sent: u32,
    pub sent_to: Option<String>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.source.zeroize();
        self.target.zeroize();
        for (old, new) in &mut self.replaced {
            old.zeroize();
            new.zeroize();
        }
    }
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Entry")
            .field("kind", &self.kind)
            .field("corrected", &self.corrected)
            .field("lang", &self.lang)
            .field("code", &self.code)
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

/// A service together with the key it is used with.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipient {
    pub connection: ConnectionId,
    pub key_mark: KeyMark,
}

impl Recipient {
    /// Whether both are the same service with the same key.
    pub fn same(&self, other: &Self) -> bool {
        self.connection == other.connection && self.key_mark.same(&other.key_mark)
    }
}

/// Tells one API key from another. [`ConnectionId`] can't: it only knows
/// where the key is kept. There is no `==`, because two unknown keys aren't
/// the same key.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub enum KeyMark {
    #[default]
    Unknown,
    Known([u8; 16]),
}

impl KeyMark {
    pub fn same(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Known(a), Self::Known(b)) if a == b)
    }
}

/// What a row of the picker would ask for.
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    pub code: &'a str,
    pub label: &'a str,
    /// Tells the template from others: another one makes other translations.
    pub template: &'a str,
    pub to: &'a Recipient,
    /// The action's glossary settings. A saved translation that goes against
    /// a term isn't offered.
    pub glossary: &'a GlossaryConfig,
}

/// What the memory has for a row. Only ids: an entry that is deleted
/// meanwhile must not be used from a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// This very text. Nothing needs to be sent.
    Saved(i64),
    /// Corrected sentences that resemble some in the text.
    Examples(Vec<i64>),
}

/// A correction the user keeps making.
#[derive(Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The term in the source, for the glossary.
    pub term: String,
    /// What the user writes for it.
    pub target: String,
    /// What the service wrote.
    pub instead_of: String,
    /// Two letters, as in the glossary's pairs.
    pub lang: String,
    pub code: String,
    /// In how many different texts.
    pub corrections: usize,
}

impl std::fmt::Debug for Suggestion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Suggestion")
            .field("lang", &self.lang)
            .field("code", &self.code)
            .field("corrections", &self.corrections)
            .finish_non_exhaustive()
    }
}

/// A corrected sentence as it goes along with a request.
#[derive(Clone, PartialEq, Eq)]
pub struct Example {
    pub source: String,
    pub target: String,
}

impl std::fmt::Debug for Example {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Example").finish_non_exhaustive()
    }
}

/// Where a job gets its examples. It is asked before each request, because
/// the user can delete one or take back a permission meanwhile.
pub trait ExampleSource: Send + Sync {
    /// The examples for a part of a text, the most similar last. `context`
    /// is the weight of what else goes along with it.
    fn for_part(&self, part: &str, context: usize) -> Vec<Example>;
}

/// Why the memory can't be used. The details say what the system said, never
/// what is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryError {
    /// Another clipt9n has the file.
    InUse,
    /// The system's keychain is locked or missing.
    Keychain(String),
    /// The key is gone, or the file is damaged.
    Unreadable,
    /// A later version wrote the file.
    Newer,
    /// There is no room on the disk for what is new. Deleting still works.
    Full,
    /// The file can't be read or written now.
    File(String),
}

impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InUse => f.write_str("another clipt9n is using it"),
            Self::Keychain(why) => write!(f, "the system's keychain can't be used: {why}"),
            Self::Unreadable => f.write_str("it can't be read any more"),
            Self::Newer => f.write_str("a later version of clipt9n wrote it"),
            Self::Full => f.write_str("the disk is full"),
            Self::File(why) => write!(f, "its file can't be used: {why}"),
        }
    }
}

impl std::error::Error for MemoryError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(source: &str, target: &str) -> Entry {
        let mut entry = examples::corrected(source, target);
        entry.replaced = vec![("lease".into(), "tenancy".into())];
        entry
    }

    #[test]
    fn an_unknown_key_is_never_the_same_key() {
        let a = KeyMark::Known([1; 16]);
        assert!(a.same(&KeyMark::Known([1; 16])));
        assert!(!a.same(&KeyMark::Known([2; 16])));
        assert!(!a.same(&KeyMark::Unknown));
        assert!(!KeyMark::Unknown.same(&a));
        assert!(!KeyMark::Unknown.same(&KeyMark::Unknown));
    }

    #[test]
    fn debugging_output_has_no_text_of_the_user() {
        let one = entry("Mietvertrag", "Tenancy agreement");
        let suggestion = Suggestion {
            term: "Mietvertrag".into(),
            target: "tenancy agreement".into(),
            instead_of: "lease".into(),
            lang: "de".into(),
            code: "en".into(),
            corrections: 3,
        };
        let shown = format!("{one:?} {suggestion:?}").to_lowercase();
        for word in ["mietvertrag", "tenancy", "lease"] {
            assert!(!shown.contains(word), "{word} in {shown}");
        }
    }

    #[test]
    fn an_entry_with_fields_of_a_later_version_can_be_read() {
        let stored = serde_json::to_string(&entry("Mietvertrag", "Tenancy")).unwrap();
        let later = stored.replacen('{', r#"{"mood":["new"],"#, 1);
        let read: Entry = serde_json::from_str(&later).unwrap();
        assert_eq!(read.source, "Mietvertrag");
        assert_eq!(read.replaced, entry("", "").replaced);
        assert!(read.made_by.same(&entry("", "").made_by));
        assert_eq!((read.created, read.used), (examples::NOW, examples::NOW));
    }
}
