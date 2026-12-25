//! What a job has produced so far, shared by the worker and the window.

use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use crate::checks::{Finding, Issue};
use crate::memory::choose::PER_JOB;

/// Glossary entries (term, translation) whose warning the user has already
/// overruled.
pub type QuietTerms = HashSet<(String, String)>;

/// A finished text and what looks damaged in it. `Debug` shows sizes only.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Translated {
    pub text: String,
    pub findings: Vec<Finding>,
    /// The text in the formatting of the source, if there was one and the
    /// result fits it.
    pub html: Option<String>,
}

impl From<String> for Translated {
    fn from(text: String) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
}

impl From<&str> for Translated {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl fmt::Debug for Translated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Translated")
            .field("chars", &self.text.chars().count())
            .field("findings", &self.findings.len())
            .field("formatted", &self.html.is_some())
            .finish()
    }
}

/// The finished parts of a job and how far it is. Lives as long as the
/// job, in memory only: a retry sends what is missing. `Debug` shows
/// counts, never text.
#[derive(Default)]
pub struct JobParts {
    done: Mutex<Vec<DonePart>>,
    progress: Mutex<Progress>,
    /// How many examples went along with the requests that were answered,
    /// each as often as it did.
    examples: AtomicUsize,
}

/// A part and exactly what it was made from.
struct DonePart {
    system: String,
    source: String,
    result: Translated,
}

/// How much of a text would be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartCount {
    pub missing: usize,
    pub parts: usize,
    /// Where the first missing part begins, in bytes.
    pub from: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Progress {
    /// The part in work, from 1.
    pub part: usize,
    pub parts: usize,
    /// Finished parts, which a retry doesn't send again.
    pub finished: usize,
    /// 0 to 1, and never less than before within one run.
    pub fraction: f32,
    pub phase: Phase,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Working,
    /// The part is asked for a second time because its result looked
    /// damaged.
    Again,
    /// The provider asked to wait.
    Waiting { until: Instant },
}

/// The data stays valid if a thread panicked with the lock.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl JobParts {
    pub fn progress(&self) -> Progress {
        *lock(&self.progress)
    }

    /// How many examples can still go along, in this run or a retry.
    pub fn examples_left(&self) -> usize {
        PER_JOB.saturating_sub(self.examples.load(Ordering::Relaxed))
    }

    pub(crate) fn count_examples(&self, count: usize) {
        self.examples.fetch_add(count, Ordering::Relaxed);
    }

    pub(crate) fn update(&self, change: impl FnOnce(&mut Progress)) {
        change(&mut lock(&self.progress));
    }

    pub(super) fn find(&self, system: &str, source: &str) -> Option<Translated> {
        let done = lock(&self.done);
        let part = done
            .iter()
            .find(|part| part.system == system && part.source == source)?;
        Some(part.result.clone())
    }

    pub(super) fn keep(&self, system: &str, source: &str, result: Translated) {
        lock(&self.done).push(DonePart {
            system: system.to_string(),
            source: source.to_string(),
            result,
        });
    }
}

impl fmt::Debug for JobParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JobParts")
            .field("done", &lock(&self.done).len())
            .field("progress", &self.progress())
            .finish()
    }
}

/// Whether this is a warning about an entry the user has overruled.
pub(super) fn is_quiet(finding: &Finding, quiet: &QuietTerms) -> bool {
    match &finding.issue {
        Issue::Term { source, .. } => is_quiet_term(source, quiet),
        _ => false,
    }
}

/// By the term alone: another translation for it would only bring the same
/// warning again.
pub(super) fn is_quiet_term(source: &str, quiet: &QuietTerms) -> bool {
    quiet.iter().any(|(term, _)| term == source)
}
