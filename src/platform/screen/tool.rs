//! Running the programs that take the picture and read the text, and the
//! folder for those that can only write a file.

use std::fs::{DirBuilder, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// A picture is never larger, and a program can't fill the memory.
const MOST_OUTPUT: usize = 64 * 1024 * 1024;
const MOST_MESSAGES: usize = 64 * 1024;
const POLL: Duration = Duration::from_millis(15);
/// How long to wait for (more) output after the program has ended. A helper
/// it started can hold the pipe open for minutes. Only programs that write
/// files are known to do that, and those say nothing.
const LATE_OUTPUT: Duration = Duration::from_millis(200);
const MORE_OUTPUT: Duration = Duration::from_secs(2);

pub(super) struct Output {
    pub status: ExitStatus,
    // `screencapture` can only write a file.
    #[cfg_attr(all(target_os = "macos", not(test)), expect(dead_code))]
    pub stdout: Vec<u8>,
    /// Only to be matched, never logged: it can contain paths and text.
    pub stderr: String,
    /// Whether the output came to its end.
    ended: bool,
}

impl Output {
    /// All that the program wrote, or an error if some of it may be missing.
    #[cfg_attr(all(target_os = "macos", not(test)), expect(dead_code))]
    pub fn whole(self) -> Result<Vec<u8>, ToolError> {
        if self.ended {
            return Ok(self.stdout);
        }
        tracing::warn!("the output of a screen tool didn't end with it");
        Err(ToolError::Failed)
    }
}

#[derive(Debug)]
pub(super) enum ToolError {
    /// There is no such program.
    Missing,
    Cancelled,
    TimedOut,
    Failed,
}

fn failed(error: std::io::Error) -> ToolError {
    tracing::warn!(kind = ?error.kind(), "running a screen tool failed");
    ToolError::Failed
}

/// Run `command` with `input` on its standard input until it ends, the user
/// cancels or the deadline passes.
pub(super) fn run_tool(
    command: &mut Command,
    input: Option<Vec<u8>>,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<Output, ToolError> {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    end_with_us(command);
    let child = command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ToolError::Missing,
            _ => failed(error),
        })?;
    let mut child = Running(child);
    if let (Some(input), Some(mut stdin)) = (input, child.0.stdin.take()) {
        // On a thread of its own: a program that stops reading must not keep
        // us from noticing a cancel. An error means that it has ended.
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let (done, readers) = mpsc::channel();
    let stdout = collect(child.0.stdout.take(), MOST_OUTPUT, done.clone());
    let stderr = collect(child.0.stderr.take(), MOST_MESSAGES, done);

    let status = loop {
        if let Some(status) = child.0.try_wait().map_err(failed)? {
            break status;
        }
        if cancelled.load(Ordering::Acquire) {
            return Err(ToolError::Cancelled);
        }
        if Instant::now() >= deadline {
            return Err(ToolError::TimedOut);
        }
        std::thread::sleep(POLL);
    };
    let so_far = || {
        let len = |b: &Mutex<Vec<u8>>| b.lock().unwrap_or_else(PoisonError::into_inner).len();
        len(&stdout)
    };
    let mut seen = so_far();
    let ended = loop {
        let wait = if seen == 0 { LATE_OUTPUT } else { MORE_OUTPUT };
        let wait = wait.min(deadline.saturating_duration_since(Instant::now()));
        // Nothing is ever sent: this returns when both readers have hung up.
        if readers.recv_timeout(wait) == Err(mpsc::RecvTimeoutError::Disconnected) {
            break true;
        }
        let now = so_far();
        if now == seen || cancelled.load(Ordering::Acquire) {
            break false;
        }
        seen = now;
    };
    let take = |buffer: &Mutex<Vec<u8>>| {
        std::mem::take(&mut *buffer.lock().unwrap_or_else(PoisonError::into_inner))
    };
    Ok(Output {
        status,
        stdout: take(&stdout),
        stderr: String::from_utf8_lossy(&take(&stderr)).into_owned(),
        ended,
    })
}

/// If clipt9n is killed, nobody else ends the program, and one that lets the
/// user drag keeps the pointer for itself.
#[cfg(target_os = "linux")]
pub(super) fn end_with_us(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // It is the thread that counts, not the process. This one waits for the
    // program to end.
    // SAFETY: runs in the child between fork and exec. `prctl` is a plain
    // system call that takes no memory and no lock.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn end_with_us(_: &mut Command) {}

/// Ends the program on every way out.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Read `from` on a thread. What lies beyond `most` is read and dropped, so
/// that the program doesn't wait for us forever.
fn collect(
    from: Option<impl Read + Send + 'static>,
    most: usize,
    done: mpsc::Sender<()>,
) -> Arc<Mutex<Vec<u8>>> {
    let buffer = Arc::new(Mutex::new(Vec::new()));
    let shared = buffer.clone();
    std::thread::spawn(move || {
        let _done = done;
        let Some(mut from) = from else { return };
        let mut chunk = vec![0u8; 64 * 1024];
        while let Ok(n @ 1..) = from.read(&mut chunk) {
            let mut buffer = shared.lock().unwrap_or_else(PoisonError::into_inner);
            let room = most - buffer.len();
            buffer.extend_from_slice(&chunk[..n.min(room)]);
        }
    });
    buffer
}

const PREFIX: &str = "clipt9n-screen-";

/// A private folder for one picture, for programs that can only write files.
/// Folder and file are gone before anything is done with the picture, and on
/// every other way out.
pub(super) struct ScratchPicture {
    folder: PathBuf,
}

impl ScratchPicture {
    /// `parent` must belong to the user alone: the per-user `$TMPDIR` or
    /// `$XDG_RUNTIME_DIR`, never `/tmp`.
    pub fn new(parent: &Path) -> std::io::Result<Self> {
        let folder = parent.join(format!("{PREFIX}{:016x}", rand::random::<u64>()));
        // Fails if the name exists, so nobody can have prepared it.
        DirBuilder::new().mode(0o700).create(&folder)?;
        Ok(Self { folder })
    }

    pub fn path(&self) -> PathBuf {
        self.folder.join("area.png")
    }

    /// The picture. `None` if the program wrote none.
    pub fn take(self) -> std::io::Result<Option<Vec<u8>>> {
        let opened = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.path());
        let file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        // From here on only this handle still reaches the picture.
        drop(self);
        let mut picture = Vec::new();
        file.take(MOST_OUTPUT as u64).read_to_end(&mut picture)?;
        Ok(Some(picture))
    }
}

impl Drop for ScratchPicture {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.folder) {
            tracing::warn!(kind = ?error.kind(), "could not delete the folder of a screen picture");
        }
    }
}

/// Delete what a crash left behind: folders with our prefix that belong to us.
/// Nothing else is touched, and links are not followed.
pub(super) fn sweep(parent: &Path) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(PREFIX) {
            continue;
        }
        let Ok(found) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        // SAFETY: `geteuid` has no preconditions and cannot fail.
        let own = found.uid() == unsafe { libc::geteuid() };
        if found.is_dir() && own && std::fs::remove_dir_all(entry.path()).is_ok() {
            tracing::info!("deleted a leftover folder of a screen picture");
        }
    }
}

/// PNG → grey picture. The coloured one is freed right away.
pub(super) fn decode_png(png: &[u8]) -> Option<crate::screen_text::Grey> {
    use crate::screen_text::picture::{crop, Area, Rgb};
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(1 << 30);
    reader.limits(limits);
    let rgb = reader.decode().ok()?.into_rgb8();
    let (w, h) = (rgb.width() as usize, rgb.height() as usize);
    let rgb = Rgb {
        w,
        h,
        px: rgb.into_raw(),
    };
    crop(&rgb, Area { x: 0, y: 0, w, h })
}

/// Grey picture → PNG, fast rather than small: it only goes to the text
/// recogniser of the system.
#[cfg(target_os = "macos")]
pub(super) fn encode_png(picture: &crate::screen_text::Grey) -> Option<Vec<u8>> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Up)
        .write_image(
            &picture.px,
            picture.w.try_into().ok()?,
            picture.h.try_into().ok()?,
            image::ExtendedColorType::L8,
        )
        .ok()?;
    Some(png)
}
