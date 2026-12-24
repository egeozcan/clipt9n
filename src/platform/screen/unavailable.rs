//! Systems whose screen clipt9n can't read yet: every attempt says so.

use crate::error::TranslateError;
use crate::screen_text::{
    Engine, Grey, OcrLine, ReadControl, ScreenAccess, ScreenTextError, Stage, System,
};

pub const SYSTEM: System = if cfg!(windows) {
    System::Windows
} else {
    System::MacOs
};

pub fn access() -> ScreenAccess {
    ScreenAccess::Allowed
}

pub fn request_access() {}

pub fn open_language_settings() -> Result<(), TranslateError> {
    Ok(())
}

pub fn system_languages() -> Vec<String> {
    Vec::new()
}

pub fn sweep() {}

pub struct Capture;

impl Capture {
    pub fn find() -> Result<Self, ScreenTextError> {
        Err(ScreenTextError::Failed(Stage::Capture))
    }

    pub fn name(&self) -> &'static str {
        "none"
    }

    pub fn select(&self, _: f32, _: &ReadControl) -> Result<(Grey, f32), ScreenTextError> {
        Err(ScreenTextError::Failed(Stage::Capture))
    }
}

pub struct TextEngine;

impl TextEngine {
    pub fn find(_: &ReadControl) -> Result<Self, ScreenTextError> {
        Err(ScreenTextError::Failed(Stage::Recognise))
    }

    pub fn end_by(&mut self, _: std::time::Instant) {}
}

impl Engine for TextEngine {
    fn installed(&self) -> Result<Vec<String>, ScreenTextError> {
        Ok(Vec::new())
    }

    fn at_once(&self) -> usize {
        1
    }

    fn recognise(&mut self, _: &Grey, _: &[String]) -> Result<Vec<OcrLine>, ScreenTextError> {
        Err(ScreenTextError::Failed(Stage::Recognise))
    }
}
