//! Taking a picture of a chosen area and asking the system's text recogniser.
//!
//! Every system has one file with the same items: `Capture` lets the user
//! choose an area and returns its picture, `TextEngine` recognises text in it.
//! What is done with the answers is decided in [`crate::screen_text`].

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as system;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as system;

#[cfg(unix)]
mod tool;
#[cfg(all(unix, test))]
mod tool_tests;

// Tested on every system.
#[cfg(any(target_os = "macos", windows, test))]
mod apart;
#[cfg(any(windows, test))]
mod dragging;
#[cfg(test)]
mod live;
#[cfg(any(target_os = "macos", test))]
mod vision;

pub use system::{
    access, open_language_settings, request_access, sweep, system_languages, Capture, TextEngine,
    SYSTEM,
};
