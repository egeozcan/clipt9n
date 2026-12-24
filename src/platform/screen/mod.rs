//! What reading text from the screen needs from the system.

use crate::screen_text::System;

#[cfg(target_os = "macos")]
pub const SYSTEM: System = System::MacOs;
#[cfg(windows)]
pub const SYSTEM: System = System::Windows;
#[cfg(target_os = "linux")]
pub const SYSTEM: System = System::Linux;
