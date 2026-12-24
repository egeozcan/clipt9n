//! macOS: `screencapture` and the Vision framework.

use std::process::Command;
use std::time::{Duration, Instant};

use objc2::rc::{autoreleasepool, Retained};
use objc2::AnyThread;
use objc2_foundation::{NSArray, NSData, NSDictionary, NSError, NSLocale, NSString};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizedTextObservation, VNRequest,
    VNRequestTextRecognitionLevel,
};

use super::apart::run_apart;
use super::tool::{self, run_tool, ScratchPicture, ToolError};
use super::vision::{self, Found};
use crate::error::TranslateError;
use crate::screen_text::{
    Engine, Grey, OcrLine, ReadControl, ScreenAccess, ScreenTextError, Stage, System,
};

pub const SYSTEM: System = System::MacOs;

/// By its full path: the user's `PATH` has no say in who gets the picture.
const SCREENCAPTURE: &str = "/usr/sbin/screencapture";
const SETTINGS: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
/// How long the user may take to choose an area.
const CHOOSING: Duration = Duration::from_secs(120);

// SAFETY: declared as in CoreGraphics/CGWindow.h. Both take nothing, return a
// C `bool`, have no preconditions and exist since macOS 10.15.
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    safe fn CGPreflightScreenCaptureAccess() -> bool;
    safe fn CGRequestScreenCaptureAccess() -> bool;
}

pub fn access() -> ScreenAccess {
    if CGPreflightScreenCaptureAccess() {
        ScreenAccess::Allowed
    } else {
        ScreenAccess::Missing
    }
}

/// The dialog of the system appears only once per app; later calls do nothing
/// that can be seen. So the settings page is opened as well.
pub fn request_access() {
    // On a thread, so that the window stays usable should the system wait for
    // the answer.
    std::thread::spawn(|| {
        CGRequestScreenCaptureAccess();
        if let Err(error) = Command::new("/usr/bin/open").arg(SETTINGS).status() {
            tracing::warn!(kind = ?error.kind(), "opening the settings page failed");
        }
    });
}

pub fn open_language_settings() -> Result<(), TranslateError> {
    Err(TranslateError::Internal(
        "the languages of Vision come with macOS".into(),
    ))
}

/// The user's languages, the most wanted first.
pub fn system_languages() -> Vec<String> {
    autoreleasepool(|_| {
        let tags: Vec<String> = NSLocale::preferredLanguages()
            .iter()
            .map(|tag| tag.to_string())
            .collect();
        vision::codes_of(&tags)
    })
}

/// `$TMPDIR` is a folder of the user alone.
pub fn sweep() {
    tool::sweep(&std::env::temp_dir());
}

// ---------------------------------------------------------------- capture

pub struct Capture;

impl Capture {
    pub fn find() -> Result<Self, ScreenTextError> {
        Ok(Self)
    }

    /// The name of the tool, for the log.
    pub fn name(&self) -> &'static str {
        "screencapture"
    }

    /// Let the user drag over an area. Returns its picture and the pixels per
    /// point there, or `scale` if the picture doesn't say.
    pub fn select(
        &self,
        scale: f32,
        control: &ReadControl,
    ) -> Result<(Grey, f32), ScreenTextError> {
        const FAILED: ScreenTextError = ScreenTextError::Failed(Stage::Capture);
        let failed = |error: std::io::Error| {
            tracing::warn!(kind = ?error.kind(), "the file for the picture failed");
            FAILED
        };
        sweep();
        let scratch = ScratchPicture::new(&std::env::temp_dir()).map_err(failed)?;
        let ended = run_tool(
            Command::new(SCREENCAPTURE)
                .args(["-i", "-x", "-o", "-t", "png"])
                .arg(scratch.path()),
            None,
            control.cancel_flag(),
            Instant::now() + CHOOSING,
        )
        .map_err(|error| match error {
            // Nobody has chosen anything for two minutes.
            ToolError::Cancelled | ToolError::TimedOut => ScreenTextError::Cancelled,
            ToolError::Missing | ToolError::Failed => FAILED,
        })?;
        tracing::debug!(status = %ended.status, "screencapture ended");
        let picture = scratch.take().map_err(failed)?;
        let picture = vision::what_it_wrote(picture, &ended.stderr)?;
        let scale = vision::scale_of(&picture).unwrap_or(scale);
        let picture = tool::decode_png(&picture).ok_or(FAILED)?;
        Ok((picture, scale))
    }
}

// ---------------------------------------------------------------- Vision

pub struct TextEngine<'a> {
    /// The tags of the languages Vision reads on this Mac.
    supported: Vec<String>,
    control: &'a ReadControl,
    deadline: Instant,
}

impl<'a> TextEngine<'a> {
    pub fn find(control: &'a ReadControl) -> Result<Self, ScreenTextError> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let supported = run_apart(control.cancel_flag(), deadline, supported_languages)?;
        Ok(Self {
            supported,
            control,
            deadline,
        })
    }

    /// All calls together must end by then.
    pub fn end_by(&mut self, deadline: Instant) {
        self.deadline = deadline;
    }
}

impl Engine for TextEngine<'_> {
    /// Asked, not listed here: Turkish is missing in older versions.
    fn installed(&self) -> Result<Vec<String>, ScreenTextError> {
        Ok(vision::codes_of(&self.supported))
    }

    fn at_once(&self) -> usize {
        usize::MAX
    }

    fn recognise(
        &mut self,
        picture: &Grey,
        languages: &[String],
    ) -> Result<Vec<OcrLine>, ScreenTextError> {
        let (w, h) = (picture.w, picture.h);
        let png = tool::encode_png(picture).ok_or(ScreenTextError::Failed(Stage::Recognise))?;
        let tags = vision::tags_for(languages, &self.supported);
        let found = run_apart(self.control.cancel_flag(), self.deadline, move || {
            find_text(&png, &tags, vision::smallest_text(h))
        })?;
        Ok(found
            .into_iter()
            .filter_map(|found| vision::line_from(found, w, h))
            .collect())
    }
}

fn text_request() -> Retained<VNRecognizeTextRequest> {
    let request = VNRecognizeTextRequest::new();
    request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
    request.setUsesLanguageCorrection(true);
    request.setAutomaticallyDetectsLanguage(true);
    request
}

/// Only the code: a description could name what is in the picture.
fn log_failure(error: &NSError) {
    tracing::warn!(code = error.code(), "Vision failed");
}

fn supported_languages() -> Option<Vec<String>> {
    autoreleasepool(|_| {
        // SAFETY: has no preconditions, and an error comes back as a value.
        let tags = unsafe { text_request().supportedRecognitionLanguagesAndReturnError() };
        let tags = tags.inspect_err(|error| log_failure(error)).ok()?;
        Some(tags.iter().map(|tag| tag.to_string()).collect())
    })
}

/// Everything that Vision creates is gone when this returns.
fn find_text(png: &[u8], tags: &[String], smallest: f32) -> Option<Vec<Found>> {
    autoreleasepool(|_| {
        let request = text_request();
        let tags: Vec<_> = tags.iter().map(|tag| NSString::from_str(tag)).collect();
        request.setRecognitionLanguages(&NSArray::from_retained_slice(&tags));
        request.setMinimumTextHeight(smallest);
        let handler = VNImageRequestHandler::initWithData_options(
            VNImageRequestHandler::alloc(),
            &NSData::with_bytes(png),
            &NSDictionary::new(),
        );
        let requests: [&VNRequest; 1] = [&request];
        handler
            .performRequests_error(&NSArray::from_slice(&requests))
            .inspect_err(|error| log_failure(error))
            .ok()?;
        let lines = request.results()?;
        Some(lines.iter().filter_map(|line| found_in(&line)).collect())
    })
}

fn found_in(line: &VNRecognizedTextObservation) -> Option<Found> {
    let best = line.topCandidates(1).firstObject()?;
    // SAFETY: reads a property of an observation that Vision has finished.
    let area = unsafe { line.boundingBox() };
    #[cfg(test)]
    record(line, &best);
    Some(Found {
        text: best.string().to_string(),
        confidence: best.confidence(),
        left: area.origin.x,
        bottom: area.origin.y,
        width: area.size.width,
        height: area.size.height,
    })
}

#[cfg(test)]
fn record(line: &VNRecognizedTextObservation, best: &objc2_vision::VNRecognizedText) {
    use objc2_foundation::NSRange;
    use objc2_vision::VNRectangleObservation;
    use std::fmt::Write as _;
    let mut out = crate::screen_text::page_tests::RAW.lock().unwrap();
    let corners = unsafe {
        [
            line.topLeft(),
            line.topRight(),
            line.bottomRight(),
            line.bottomLeft(),
        ]
    };
    write!(out, "raw {}", best.confidence()).unwrap();
    for at in corners {
        write!(out, " {:.5} {:.5}", at.x, at.y).unwrap();
    }
    writeln!(out).unwrap();
    let text = best.string().to_string();
    let mut at = 0;
    for word in text.split(' ') {
        let length = word.encode_utf16().count();
        if length > 0 {
            let range = NSRange::new(at, length);
            let area: Result<Retained<VNRectangleObservation>, Retained<NSError>> =
                unsafe { objc2::msg_send![best, boundingBoxForRange: range, error: _] };
            match area {
                Ok(area) => {
                    let area = unsafe { area.boundingBox() };
                    writeln!(
                        out,
                        "word {:.5} {:.5} {:.5} {:.5} {word}",
                        area.origin.x, area.origin.y, area.size.width, area.size.height
                    )
                    .unwrap();
                }
                Err(_) => writeln!(out, "word none {word}").unwrap(),
            }
        }
        at += length + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::super::live;
    use super::*;

    #[test]
    fn asking_for_access_and_languages_does_not_crash() {
        let _ = access();
        let _ = system_languages();
    }

    /// The languages of the user don't have to include that of the picture.
    const PREFERRED: [&str; 2] = ["en", "de"];

    #[test]
    #[ignore = "asks Vision, whose languages depend on the version of macOS"]
    fn vision_reads_the_pictures() {
        let version = Command::new("/usr/bin/sw_vers")
            .arg("-productVersion")
            .output();
        let version = version.map(|it| String::from_utf8_lossy(&it.stdout).trim().to_string());
        println!("VISION: macOS {}", version.unwrap_or_default());
        let control = ReadControl::new(Default::default(), || {});
        let mut engine = TextEngine::find(&control).unwrap();
        println!("VISION: languages {}", engine.supported.join(" "));
        engine.end_by(Instant::now() + Duration::from_secs(300));

        let mut wrong = Vec::new();
        for (page, language, enough) in [
            ("paper", "en", 0.95),
            ("de", "de", 0.95),
            // A single wrong letter makes another word of it.
            ("trnews", "tr", 1.0),
            ("jnews", "ja", 0.9),
            ("chat", "en", 0.95),
        ] {
            let start = Instant::now();
            let read = live::read_picture(page, &PREFERRED, &mut engine);
            let took = start.elapsed().as_millis();
            let can_read = engine.installed().unwrap().iter().any(|c| c == language);
            let (fine, alike) = match &read {
                Ok(read) if can_read => {
                    let alike = live::alike(&live::expected(page), &read.text);
                    (alike >= enough && read.not_installed.is_none(), alike)
                }
                Ok(read) => (read.not_installed.as_deref() == Some(language), 0.0),
                Err(_) => (false, 0.0),
            };
            println!("VISION: {page}: {alike:.3} alike, {took} ms, {read:?}");
            if !fine {
                wrong.push(page);
                // The text of these pages is invented.
                let text = read.map(|read| read.text).unwrap_or_default();
                println!("VISION: {page} is wrong:\n{text}\n");
            }
        }
        for (page, font_size) in [("paper", 12.5), ("trnews", 14.0)] {
            if let Some((height, below)) = live::line_boxes(page, font_size, &mut engine) {
                println!(
                    "VISION: {page}: boxes are {height:.2} font sizes high and reach {below:.2} \
                     below the line; layout.rs has 1.2 and 0.26"
                );
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
