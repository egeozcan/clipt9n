//! One reading with the tools of this system, from the wait before the user
//! may drag to the text.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::read::{self, Watch};
use super::{
    Engine, ReadControl, ReadRequest, ScreenAccess, ScreenReader, ScreenText, ScreenTextError,
};
use crate::error::TranslateError;
use crate::platform::front::{self, OurWindow};
use crate::platform::screen::{self, Capture, TextEngine};

/// All looks at a picture together.
const READING: Duration = Duration::from_secs(60);
const KEYS_POLL: Duration = Duration::from_millis(10);
/// A key that is still down after this is probably stuck.
const KEYS_WAIT: Duration = Duration::from_millis(500);

/// The reader of this system.
pub struct SystemScreenReader {
    keys_released: fn() -> bool,
    window: Option<OurWindow>,
    /// Held while a selection is on the screen, so that a cancelled tool is
    /// gone before the next one starts. Not held while the text is recognised:
    /// a recogniser that hangs must not block the next attempt.
    selecting: Mutex<()>,
}

impl SystemScreenReader {
    /// `keys_released`: whether no key is down that would disturb the tool that
    /// takes the picture. Deletes what a crash may have left behind.
    pub fn new(keys_released: fn() -> bool) -> Self {
        screen::sweep();
        Self {
            keys_released,
            window: None,
            selecting: Mutex::new(()),
        }
    }

    /// With the window that shows the texts.
    pub fn for_window(self, window: OurWindow) -> Self {
        Self {
            window: Some(window),
            ..self
        }
    }
}

impl ScreenReader for SystemScreenReader {
    fn access(&self) -> ScreenAccess {
        screen::access()
    }

    fn request_access(&self) {
        screen::request_access();
    }

    fn open_language_settings(&self) -> Result<(), TranslateError> {
        screen::open_language_settings()
    }

    fn front_window(&self) -> Option<u64> {
        front::in_front()
    }

    fn wants_focus(&self, wants: bool) {
        if let Some(window) = &self.window {
            window.wants_focus(wants);
        }
    }

    fn take_focus(&self) {
        if let Some(window) = &self.window {
            window.take_focus();
        }
    }

    fn is_in_front(&self) -> Option<bool> {
        self.window.as_ref()?.is_in_front()
    }

    fn keys_released(&self) -> bool {
        (self.keys_released)()
    }

    fn read(
        &self,
        request: &ReadRequest,
        control: &ReadControl,
    ) -> Result<ScreenText, ScreenTextError> {
        let started = Instant::now();
        // What is missing is said before anybody has dragged. Looked up every
        // time, so that installing it needs no restart.
        let capture = Capture::find()?;
        let mut engine = TextEngine::find(control)?;
        if engine.installed()?.is_empty() {
            return Err(ScreenTextError::NoLanguages);
        }

        let (picture, scale) = {
            let _alone = self
                .selecting
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let keys_released = || !request.from_shortcut || (self.keys_released)();
            wait_until_quiet(keys_released, started, request.settle, control)?;
            capture.select(request.scale, control)?
        };
        control.captured();
        tracing::info!(
            tool = capture.name(),
            width = picture.w,
            height = picture.h,
            scale,
            "area of the screen chosen"
        );

        let deadline = Instant::now() + READING;
        engine.end_by(deadline);
        let mut preferred = screen::system_languages();
        for code in &request.preferred {
            if !preferred.contains(code) {
                preferred.push(code.clone());
            }
        }
        let watch = Watch {
            cancelled: control.cancel_flag(),
            time_over: &|| Instant::now() >= deadline,
        };
        read::read(&picture, scale, &preferred, &mut engine, &watch)
    }
}

/// Until the keys of the shortcut are up, and until `settle` after `started`
/// our own window and the tray menu have left the screen.
fn wait_until_quiet(
    keys_released: impl Fn() -> bool,
    started: Instant,
    settle: Duration,
    control: &ReadControl,
) -> Result<(), ScreenTextError> {
    loop {
        if control.cancel_flag().load(Ordering::Acquire) {
            return Err(ScreenTextError::Cancelled);
        }
        let waited = started.elapsed();
        if waited >= settle && (waited >= KEYS_WAIT || keys_released()) {
            return Ok(());
        }
        std::thread::sleep(KEYS_POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    fn control(cancelled: bool) -> ReadControl {
        ReadControl::new(Arc::new(AtomicBool::new(cancelled)), || {})
    }

    #[test]
    fn waits_for_the_keys_and_for_the_window() {
        let start = Instant::now();
        let polls = Cell::new(0);
        let up_after_three = || {
            polls.set(polls.get() + 1);
            polls.get() > 3
        };
        wait_until_quiet(up_after_three, start, Duration::ZERO, &control(false)).unwrap();
        assert_eq!(polls.get(), 4);

        let start = Instant::now();
        let settle = Duration::from_millis(60);
        wait_until_quiet(|| true, start, settle, &control(false)).unwrap();
        assert!(start.elapsed() >= settle);
    }

    #[test]
    fn a_stuck_key_delays_it_only() {
        let start = Instant::now();
        wait_until_quiet(|| false, start, Duration::ZERO, &control(false)).unwrap();
        assert!(start.elapsed() >= KEYS_WAIT);
    }

    #[test]
    fn cancelling_ends_the_wait() {
        let forever = Duration::from_secs(3600);
        let ended = wait_until_quiet(|| false, Instant::now(), forever, &control(true));
        assert_eq!(ended, Err(ScreenTextError::Cancelled));
    }
}
