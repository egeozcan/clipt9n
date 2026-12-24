//! Linux: the desktop's own screenshot tools and Tesseract.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use super::tool::{self, run_tool, Output, ScratchPicture, ToolError};
use crate::error::TranslateError;
use crate::screen_text::{
    languages, Engine, Grey, OcrLine, OcrWord, Quality, ReadControl, Rect, ScreenAccess,
    ScreenTextError, Stage, System,
};

pub const SYSTEM: System = System::Linux;

/// How long the user may take to choose an area.
const CHOOSING: Duration = Duration::from_secs(120);
/// GNOME Screenshot hands the request over to a window of its own that is open
/// already, and ends at once, in 25 ms on a busy computer. Before anybody can
/// cancel, it takes at least 400 ms.
const NOBODY_CHOSE: Duration = Duration::from_millis(200);
/// Nothing is on the screen while Tesseract says which languages it has.
const LISTING: Duration = Duration::from_secs(4);

pub fn access() -> ScreenAccess {
    ScreenAccess::Allowed
}

pub fn request_access() {}

pub fn open_language_settings() -> Result<(), TranslateError> {
    Err(TranslateError::Internal(
        "there is no language settings page on this platform".into(),
    ))
}

/// The user's languages as the desktop sets them, the most wanted first.
pub fn system_languages() -> Vec<String> {
    languages_from(|name| std::env::var(name).ok())
}

fn languages_from(variable: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
        for tag in variable(name).unwrap_or_default().split(':') {
            if let Some(code) = languages::from_tag(tag) {
                if !out.iter().any(|c| c == code) {
                    out.push(code.to_string());
                }
            }
        }
    }
    out
}

fn os_release() -> String {
    std::fs::read_to_string("/etc/os-release").unwrap_or_default()
}

/// Per user and in memory. Without it, tools that need a file aren't used.
fn runtime_folder() -> Option<PathBuf> {
    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?);
    folder.is_dir().then_some(folder)
}

pub fn sweep() {
    if let Some(folder) = runtime_folder() {
        tool::sweep(&folder);
    }
}

// ---------------------------------------------------------------- capture

/// A picture that is smaller both ways is a click, or a hand that shook.
const SMALLEST: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tool {
    Maim,
    Spectacle,
    GnomeScreenshot,
    SlurpAndGrim,
}

impl Tool {
    fn programs(self) -> &'static [&'static str] {
        match self {
            Tool::Maim => &["maim"],
            Tool::Spectacle => &["spectacle"],
            Tool::GnomeScreenshot => &["gnome-screenshot"],
            Tool::SlurpAndGrim => &["slurp", "grim"],
        }
    }

    fn needs_file(self) -> bool {
        matches!(self, Tool::Spectacle | Tool::GnomeScreenshot)
    }

    /// Those that make it write an area the user chooses into the file named
    /// next.
    fn options(self) -> &'static [&'static str] {
        match self {
            // The first one: a process of its own. Otherwise a window that is
            // open already gets the request, and the picture never comes.
            Tool::Spectacle => &["-i", "-b", "-n", "-r", "-o"],
            Tool::GnomeScreenshot => &["-a", "-f"],
            Tool::Maim | Tool::SlurpAndGrim => &[],
        }
    }
}

/// The tools that work in this session, the best one first.
fn tools_for(session: Option<&str>, wayland: bool, desktop: &str) -> &'static [Tool] {
    let is = |name: &str| session.is_some_and(|s| s.eq_ignore_ascii_case(name));
    // A compositor started from a text console leaves the type at "tty".
    if !is("wayland") && (is("x11") || !wayland) {
        return &[Tool::Maim, Tool::Spectacle, Tool::GnomeScreenshot];
    }
    let runs = |name: &str| desktop.split(':').any(|d| d.eq_ignore_ascii_case(name));
    if runs("KDE") {
        &[Tool::Spectacle]
    } else if runs("GNOME") {
        &[Tool::GnomeScreenshot]
    } else {
        &[Tool::SlurpAndGrim]
    }
}

fn choose(
    tools: &[Tool],
    installed: impl Fn(&str) -> bool,
    has_runtime_folder: bool,
) -> Option<Tool> {
    tools.iter().copied().find(|tool| {
        (has_runtime_folder || !tool.needs_file())
            && tool.programs().iter().all(|program| installed(program))
    })
}

fn is_on_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|folder| {
        std::fs::metadata(folder.join(program))
            .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
    })
}

fn find_tool() -> Result<Tool, ScreenTextError> {
    let variable = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let tools = tools_for(
        variable("XDG_SESSION_TYPE").as_deref(),
        variable("WAYLAND_DISPLAY").is_some(),
        &variable("XDG_CURRENT_DESKTOP").unwrap_or_default(),
    );
    choose(tools, is_on_path, runtime_folder().is_some()).ok_or_else(|| {
        ScreenTextError::NoCaptureTool(languages::install_capture_tool(
            tools[0].programs(),
            &os_release(),
        ))
    })
}

/// What a tool means that finished `after` it was started. `picture` is what
/// it delivered.
fn classify(
    tool: Tool,
    after: Duration,
    success: bool,
    picture: &[u8],
    stderr: &str,
) -> Result<(), ScreenTextError> {
    let cancelled = match tool {
        // Exits with 1 for everything; its message tells the cases apart.
        Tool::Maim | Tool::SlurpAndGrim => !success && stderr.contains("cancelled"),
        // Exit with 0 and write no file.
        Tool::Spectacle | Tool::GnomeScreenshot => success && picture.is_empty(),
    };
    if cancelled && tool == Tool::GnomeScreenshot && after < NOBODY_CHOSE {
        Err(ScreenTextError::ToolIsOpen)
    } else if cancelled {
        Err(ScreenTextError::Cancelled)
    } else if !success || picture.is_empty() {
        Err(ScreenTextError::Failed(Stage::Capture))
    } else {
        Ok(())
    }
}

/// Ready to let the user choose. Made first, so that a missing tool is reported
/// before anybody has dragged.
pub struct Capture(Tool);

impl Capture {
    pub fn find() -> Result<Self, ScreenTextError> {
        find_tool().map(Self)
    }

    /// The name of the tool, for the log.
    pub fn name(&self) -> &'static str {
        self.0.programs()[0]
    }

    /// Let the user drag over an area. Returns its picture and the pixels per
    /// point there, `scale` being those of our own window.
    pub fn select(
        &self,
        scale: f32,
        control: &ReadControl,
    ) -> Result<(Grey, f32), ScreenTextError> {
        sweep();
        let started = Instant::now();
        let deadline = started + CHOOSING;
        let run = |command: &mut Command| {
            run_tool(command, None, control.cancel_flag(), deadline).map_err(|error| match error {
                // Nobody has chosen anything for two minutes.
                ToolError::Cancelled | ToolError::TimedOut => ScreenTextError::Cancelled,
                ToolError::Missing | ToolError::Failed => ScreenTextError::Failed(Stage::Capture),
            })
        };
        let judge = |ended: &Output, picture: &[u8]| {
            let success = ended.status.success();
            classify(self.0, started.elapsed(), success, picture, &ended.stderr)
        };
        let whole = |ended: Output| {
            ended
                .whole()
                .map_err(|_| ScreenTextError::Failed(Stage::Capture))
        };
        let picture = match self.0 {
            Tool::Maim => {
                // `-t 0`: otherwise a click takes the whole window under it.
                let options = ["-s", "-u", "-t", "0", "-f", "png"];
                let taken = run(Command::new("maim").args(options))?;
                judge(&taken, &taken.stdout).map_err(|error| match error {
                    // It says so for any key.
                    ScreenTextError::Cancelled if crate::platform::x11::is_typing() => {
                        ScreenTextError::KeyPressed
                    }
                    error => error,
                })?;
                whole(taken)?
            }
            Tool::SlurpAndGrim => {
                let chosen = run(&mut Command::new("slurp"))?;
                judge(&chosen, &chosen.stdout)?;
                let chosen = whole(chosen)?;
                let area = String::from_utf8_lossy(&chosen);
                let taken = run(Command::new("grim").args(["-g", area.trim(), "-"]))?;
                judge(&taken, &taken.stdout)?;
                whole(taken)?
            }
            Tool::Spectacle | Tool::GnomeScreenshot => {
                let failed = |_| ScreenTextError::Failed(Stage::Capture);
                let folder = runtime_folder().ok_or(ScreenTextError::Failed(Stage::Capture))?;
                let into_file = |options: &[&str]| {
                    let scratch = ScratchPicture::new(&folder).map_err(failed)?;
                    let mut command = Command::new(self.0.programs()[0]);
                    let ended = run(command.args(options).arg(scratch.path()))?;
                    let picture = scratch.take().map_err(failed)?.unwrap_or_default();
                    Ok::<_, ScreenTextError>((ended, picture))
                };
                let (mut ended, mut picture) = into_file(self.0.options())?;
                if self.0 == Tool::Spectacle && !ended.status.success() && picture.is_empty() {
                    // An older one, which doesn't know the first option.
                    (ended, picture) = into_file(&self.0.options()[1..])?;
                }
                judge(&ended, &picture)?;
                picture
            }
        };
        let picture = tool::decode_png(&picture).ok_or(ScreenTextError::Failed(Stage::Capture))?;
        if picture.w < SMALLEST && picture.h < SMALLEST {
            return Err(ScreenTextError::Cancelled);
        }
        Ok((picture, scale))
    }
}

// ---------------------------------------------------------------- Tesseract

pub struct TextEngine<'a> {
    /// The answer of `--list-langs`.
    listed: String,
    control: &'a ReadControl,
    deadline: Instant,
}

/// A second thread of Tesseract waits for the first in a busy loop. As soon as
/// other programs use the processor, both stop making progress for minutes.
fn tesseract() -> Command {
    let mut command = Command::new("tesseract");
    command.env("OMP_THREAD_LIMIT", "1");
    command
}

fn recognise_command(languages: &str) -> Command {
    let mut command = tesseract();
    // Page mode 3 is the only one that doesn't invent text on photos.
    command.args(["stdin", "stdout", "-l", languages, "--psm", "3"]);
    // Rather than the config file `tsv`, which some language folders lack.
    command.args(["-c", "tessedit_create_tsv=1"]);
    command
}

impl<'a> TextEngine<'a> {
    pub fn find(control: &'a ReadControl) -> Result<Self, ScreenTextError> {
        let missing = || ScreenTextError::NoTextEngine(languages::install_tesseract(&os_release()));
        let deadline = Instant::now() + LISTING;
        let mut command = tesseract();
        let listed = run_tool(
            command.arg("--list-langs"),
            None,
            control.cancel_flag(),
            deadline,
        );
        let listed = match listed {
            // Old versions write the list to the other stream.
            Ok(output) => {
                let messages = output.stderr.clone();
                let list = output.whole();
                let list = list.map_err(|_| ScreenTextError::Failed(Stage::Recognise))?;
                String::from_utf8_lossy(&list).into_owned() + &messages
            }
            Err(ToolError::Missing) => return Err(missing()),
            Err(ToolError::Cancelled) => return Err(ScreenTextError::Cancelled),
            Err(ToolError::TimedOut | ToolError::Failed) => {
                return Err(ScreenTextError::Failed(Stage::Recognise))
            }
        };
        if languages::from_tesseract(&listed).is_empty() {
            let install = languages::install_language(&system_languages(), &os_release());
            return Err(ScreenTextError::NoTextLanguage(install));
        }
        Ok(Self {
            listed,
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
    fn installed(&self) -> Result<Vec<String>, ScreenTextError> {
        Ok(languages::from_tesseract(&self.listed))
    }

    /// Reading with more languages takes longer and gets worse.
    fn at_once(&self) -> usize {
        4
    }

    fn recognise(
        &mut self,
        picture: &Grey,
        languages: &[String],
    ) -> Result<Vec<OcrLine>, ScreenTextError> {
        let mut pgm = format!("P5 {} {} 255\n", picture.w, picture.h).into_bytes();
        pgm.extend_from_slice(&picture.px);
        let output = run_tool(
            &mut recognise_command(&languages::to_tesseract(languages, &self.listed)),
            Some(pgm),
            self.control.cancel_flag(),
            self.deadline,
        )
        .map_err(|error| match error {
            ToolError::Cancelled => ScreenTextError::Cancelled,
            ToolError::TimedOut => ScreenTextError::TimedOut,
            ToolError::Missing | ToolError::Failed => ScreenTextError::Failed(Stage::Recognise),
        })?;
        if !output.status.success() {
            tracing::warn!(status = %output.status, "tesseract failed");
            return Err(ScreenTextError::Failed(Stage::Recognise));
        }
        let table = output.whole();
        let table = table.map_err(|_| ScreenTextError::Failed(Stage::Recognise))?;
        Ok(parse_tsv(&String::from_utf8_lossy(&table)))
    }
}

/// Tesseract's table → lines of words. Words are the rows of level 5; page,
/// block, paragraph and line number say which line they belong to.
fn parse_tsv(table: &str) -> Vec<OcrLine> {
    let mut lines: Vec<OcrLine> = Vec::new();
    let mut current: Option<[&str; 4]> = None;
    for row in table.lines() {
        let fields: Vec<&str> = row.splitn(12, '\t').collect();
        let &["5", page, block, paragraph, line, _, l, t, w, h, confidence, text] =
            fields.as_slice()
        else {
            continue;
        };
        let text = text.trim();
        // A comma, if the language of the system writes numbers with one.
        let number = |field: &str| field.replace(',', ".").parse::<f32>().ok();
        let (Some(l), Some(t), Some(w), Some(h), Some(confidence)) = (
            number(l),
            number(t),
            number(w),
            number(h),
            number(confidence),
        ) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let word = OcrWord {
            text: text.to_string(),
            rect: Rect {
                l,
                t,
                r: l + w,
                b: t + h,
            },
            quality: match confidence {
                c if c < 50.0 => Quality::Bad,
                c if c < 70.0 => Quality::Doubtful,
                _ => Quality::Good,
            },
        };
        let key = [page, block, paragraph, line];
        match lines.last_mut() {
            Some(line) if current == Some(key) => line.words.push(word),
            _ => lines.push(OcrLine {
                words: vec![word],
                whole: false,
            }),
        }
        current = Some(key);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_and_the_desktop_decide_which_tools_work() {
        let x11 = [Tool::Maim, Tool::Spectacle, Tool::GnomeScreenshot];
        for (session, wayland, desktop, expected) in [
            (Some("x11"), false, "XFCE", x11.as_slice()),
            (Some("x11"), false, "KDE", &x11),
            // A variable left over from another session.
            (Some("x11"), true, "", &x11),
            (None, false, "", &x11),
            (Some("tty"), false, "", &x11),
            (Some("tty"), true, "sway", &[Tool::SlurpAndGrim]),
            (Some("wayland"), true, "sway", &[Tool::SlurpAndGrim]),
            (Some("wayland"), true, "Hyprland", &[Tool::SlurpAndGrim]),
            (Some("wayland"), true, "KDE", &[Tool::Spectacle]),
            (Some("wayland"), true, "GNOME", &[Tool::GnomeScreenshot]),
            (
                Some("wayland"),
                true,
                "ubuntu:GNOME",
                &[Tool::GnomeScreenshot],
            ),
            (None, true, "sway", &[Tool::SlurpAndGrim]),
        ] {
            assert_eq!(
                tools_for(session, wayland, desktop),
                expected,
                "{session:?} {wayland} {desktop}"
            );
        }
    }

    #[test]
    fn the_first_installed_tool_is_used() {
        let x11 = tools_for(Some("x11"), false, "");
        let has = |names: &'static [&'static str]| move |name: &str| names.contains(&name);
        let all = ["gnome-screenshot", "spectacle", "maim"];
        assert_eq!(choose(x11, |n| all.contains(&n), true), Some(Tool::Maim));
        let two = has(&["gnome-screenshot", "spectacle"]);
        assert_eq!(choose(x11, two, true), Some(Tool::Spectacle));
        assert_eq!(choose(x11, two, false), None, "nowhere to put the file");
        assert_eq!(choose(x11, has(&["slurp", "grim"]), true), None);
        let sway = tools_for(Some("wayland"), true, "sway");
        assert_eq!(choose(sway, has(&["slurp"]), true), None, "needs both");
        assert_eq!(
            choose(sway, has(&["slurp", "grim"]), false),
            Some(Tool::SlurpAndGrim)
        );
    }

    #[test]
    fn cancelling_is_told_apart_from_failing() {
        let picture = b"a picture".as_slice();
        let failed = Err(ScreenTextError::Failed(Stage::Capture));
        let cancelled = Err(ScreenTextError::Cancelled);
        for (tool, success, picture, stderr, expected) in [
            (Tool::Maim, true, picture, "", Ok(())),
            (
                Tool::Maim,
                false,
                b"".as_slice(),
                "Maim encountered an error:\nSelection was cancelled by keystroke or right-click.\n",
                cancelled.clone(),
            ),
            (
                Tool::Maim,
                false,
                b"",
                "Maim encountered an error:\nFailed to grab keyboard.\n",
                failed.clone(),
            ),
            (Tool::Maim, true, b"", "", failed.clone()),
            (Tool::SlurpAndGrim, true, b"10,20 30x40", "", Ok(())),
            (
                Tool::SlurpAndGrim,
                false,
                b"",
                "selection cancelled\n",
                cancelled.clone(),
            ),
            (
                Tool::SlurpAndGrim,
                false,
                b"",
                "compositor doesn't support wlr-screencopy-unstable-v1\n",
                failed.clone(),
            ),
            (Tool::Spectacle, true, picture, "", Ok(())),
            (Tool::Spectacle, true, b"", "", cancelled.clone()),
            (Tool::Spectacle, false, b"", "", failed.clone()),
            (Tool::GnomeScreenshot, true, picture, "a warning", Ok(())),
            (Tool::GnomeScreenshot, true, b"", "", cancelled),
            (Tool::GnomeScreenshot, false, b"", "", failed),
        ] {
            let after = Duration::from_secs(2);
            assert_eq!(
                classify(tool, after, success, picture, stderr),
                expected,
                "{tool:?} {success} {stderr}"
            );
        }
        // Nobody has seen the selection yet, let alone cancelled it.
        let at_once = Duration::from_millis(100);
        let ended = |tool, picture| classify(tool, at_once, true, picture, "");
        assert_eq!(
            ended(Tool::GnomeScreenshot, b""),
            Err(ScreenTextError::ToolIsOpen)
        );
        assert_eq!(ended(Tool::GnomeScreenshot, picture), Ok(()));
        // Never handed over: it runs as a process of its own.
        assert_eq!(ended(Tool::Spectacle, b""), Err(ScreenTextError::Cancelled));
        assert_eq!(Tool::Spectacle.options()[0], "-i");
    }

    #[test]
    fn languages_of_the_desktop() {
        let from = |set: &'static [(&str, &str)]| {
            languages_from(|name| {
                set.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, value)| value.to_string())
            })
        };
        assert_eq!(from(&[("LANG", "de_DE.UTF-8")]), ["de"]);
        assert_eq!(
            from(&[("LANGUAGE", "tr:en_GB:en"), ("LANG", "de_AT.UTF-8")]),
            ["tr", "en", "de"]
        );
        assert!(from(&[("LANG", "C.UTF-8"), ("LC_ALL", "POSIX")]).is_empty());
        assert!(from(&[]).is_empty());
    }

    #[test]
    fn tesseract_never_gets_a_second_thread() {
        for command in [tesseract(), recognise_command("eng+deu")] {
            let limit = command
                .get_envs()
                .find(|(name, _)| *name == "OMP_THREAD_LIMIT");
            assert_eq!(limit.unwrap().1.unwrap(), "1");
        }
        let args: Vec<String> = recognise_command("eng+deu")
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args.join(" "),
            "stdin stdout -l eng+deu --psm 3 -c tessedit_create_tsv=1"
        );
    }

    #[test]
    fn the_table_becomes_lines_of_words() {
        let table = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
             1\t1\t0\t0\t0\t0\t0\t0\t200\t100\t-1\t\n\
             4\t1\t1\t1\t1\t0\t10\t10\t90\t12\t-1\t\n\
             5\t1\t1\t1\t1\t1\t10\t10\t40\t12\t96.5\tDer\n\
             5\t1\t1\t1\t1\t2\t55\t10\t45\t12\t69,9\tAufzug\n\
             5\t1\t1\t1\t2\t1\t10\t30\t40\t12\t49.9\tist\n\
             5\t1\t1\t2\t1\t1\t10\t50\t40\t12\t70\t \n\
             5\t1\t2\t1\t1\t1\t10\t70\t40\t12\t70\ta\tb\n\
             5\t1\t2\t1\t1\n\
             5\t1\t2\t1\t1\t2\tx\t70\t40\t12\t70\tc\n";
        let lines = parse_tsv(table);
        let words = |line: &OcrLine| -> Vec<(String, Quality)> {
            let words = line.words.iter();
            words.map(|w| (w.text.clone(), w.quality)).collect()
        };
        assert_eq!(lines.len(), 3);
        assert_eq!(
            words(&lines[0]),
            [
                ("Der".into(), Quality::Good),
                ("Aufzug".into(), Quality::Doubtful)
            ]
        );
        assert_eq!(words(&lines[1]), [("ist".into(), Quality::Bad)]);
        assert_eq!(words(&lines[2]), [("a\tb".into(), Quality::Good)]);
        let Rect { l, t, r, b } = lines[0].words[1].rect;
        assert_eq!((l, t, r, b), (55.0, 10.0, 100.0, 22.0));
        assert!(!lines[0].whole);
    }
}
