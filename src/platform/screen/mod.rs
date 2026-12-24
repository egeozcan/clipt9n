//! Taking a picture of a chosen area and asking the system's text recogniser.
//!
//! Every system has one file with the same items: `Capture` lets the user
//! choose an area and returns its picture, `TextEngine` recognises text in it.
//! What is done with the answers is decided in [`crate::screen_text`].

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as system;

#[cfg(not(target_os = "linux"))]
mod unavailable;
#[cfg(not(target_os = "linux"))]
use unavailable as system;

#[cfg(target_os = "linux")]
mod tool;
#[cfg(all(target_os = "linux", test))]
mod tool_tests;

pub use system::{
    access, open_language_settings, request_access, sweep, system_languages, Capture, TextEngine,
    SYSTEM,
};
