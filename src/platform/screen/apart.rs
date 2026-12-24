//! Calls into the system that nothing can interrupt.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::screen_text::{ScreenTextError, Stage};

const POLL: Duration = Duration::from_millis(15);
const FAILED: ScreenTextError = ScreenTextError::Failed(Stage::Recognise);

/// Run `work` on a thread of its own until it ends, the user cancels or the
/// deadline passes. A call that is stuck stays behind on its thread: waiting
/// for it would block the next attempt. `None` from `work` is a failure it has
/// logged itself.
pub(super) fn run_apart<T: Send + 'static>(
    cancelled: &AtomicBool,
    deadline: Instant,
    work: impl FnOnce() -> Option<T> + Send + 'static,
) -> Result<T, ScreenTextError> {
    let (done, answer) = channel();
    let thread = std::thread::Builder::new().name("clipt9n-recognise".into());
    thread
        .spawn(move || {
            let _ = done.send(work());
        })
        .map_err(|error| {
            tracing::warn!(kind = ?error.kind(), "starting the text recogniser failed");
            FAILED
        })?;
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(ScreenTextError::Cancelled);
        }
        match answer.recv_timeout(POLL) {
            Ok(answer) => return answer.ok_or(FAILED),
            // It panicked.
            Err(RecvTimeoutError::Disconnected) => return Err(FAILED),
            Err(RecvTimeoutError::Timeout) if Instant::now() >= deadline => {
                return Err(ScreenTextError::TimedOut)
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_an_hour() -> Instant {
        Instant::now() + Duration::from_secs(3600)
    }

    #[test]
    fn hands_over_the_answer_or_the_failure() {
        let going = AtomicBool::new(false);
        assert_eq!(run_apart(&going, in_an_hour(), || Some(7)), Ok(7));
        let nothing = run_apart(&going, in_an_hour(), || None::<u8>);
        assert_eq!(nothing, Err(FAILED));
        let panicked = run_apart(&going, in_an_hour(), || -> Option<u8> {
            panic!("on purpose")
        });
        assert_eq!(panicked, Err(FAILED));
    }

    /// The work here ends only when the test is over and drops `stop`.
    #[test]
    fn a_stuck_call_is_left_behind() {
        let (stop, stuck) = channel::<()>();
        let over = run_apart(&AtomicBool::new(false), Instant::now(), move || {
            stuck.recv().ok()
        });
        assert_eq!(over, Err(ScreenTextError::TimedOut));
        drop(stop);

        let (stop, stuck) = channel::<()>();
        let ended = run_apart(&AtomicBool::new(true), in_an_hour(), move || {
            stuck.recv().ok()
        });
        assert_eq!(ended, Err(ScreenTextError::Cancelled));
        drop(stop);
    }
}
