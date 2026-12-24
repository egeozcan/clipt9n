use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::tool::{run_tool, sweep, Output, ScratchPicture, ToolError};

/// Longer than any test may take, shorter than the programs it ends.
const LONG: Duration = Duration::from_secs(60);

fn sh(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script]);
    command
}

fn run(script: &str, input: Option<Vec<u8>>) -> Result<Output, ToolError> {
    run_tool(
        &mut sh(script),
        input,
        &AtomicBool::new(false),
        Instant::now() + LONG,
    )
}

#[test]
fn both_outputs_and_the_status_come_back() {
    let output = run("cat; echo told >&2; exit 3", Some(b"given".to_vec())).unwrap();
    assert_eq!(output.stdout, b"given");
    assert_eq!(output.stderr, "told\n");
    assert_eq!(output.status.code(), Some(3));
}

#[test]
fn a_program_that_reads_nothing_is_no_problem() {
    let output = run("exit 0", Some(vec![0; 5 * 1024 * 1024])).unwrap();
    assert!(output.status.success());
}

#[test]
fn a_missing_program_is_told_apart() {
    let ended = run_tool(
        &mut Command::new("clipt9n-no-such-program"),
        None,
        &AtomicBool::new(false),
        Instant::now() + LONG,
    );
    assert!(matches!(ended, Err(ToolError::Missing)));
}

/// `exec`, so that the process itself waits and not a child of the shell.
fn writes_its_id_and_waits(file: &Path) -> Command {
    sh(&format!("echo $$ > '{}'; exec sleep 600", file.display()))
}

fn is_running(id_file: &Path) -> bool {
    let id = std::fs::read_to_string(id_file).unwrap();
    let asked = Command::new("kill").args(["-0", id.trim()]).output();
    asked.unwrap().status.success()
}

#[test]
fn a_running_program_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let id = dir.path().join("id");
    std::fs::write(&id, std::process::id().to_string()).unwrap();
    assert!(is_running(&id));
}

#[test]
fn cancelling_ends_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let id = dir.path().join("id");
    let cancelled = Arc::new(AtomicBool::new(false));
    let (flag, file) = (cancelled.clone(), id.clone());
    let user = std::thread::spawn(move || {
        // Until the program has said who it is.
        while std::fs::read_to_string(&file).map_or(true, |id| !id.ends_with('\n')) {
            std::thread::sleep(Duration::from_millis(5));
        }
        flag.store(true, Ordering::Release);
    });
    let ended = run_tool(
        &mut writes_its_id_and_waits(&id),
        None,
        &cancelled,
        Instant::now() + LONG,
    );
    user.join().unwrap();
    assert!(matches!(ended, Err(ToolError::Cancelled)));
    assert!(!is_running(&id));
}

#[test]
fn a_program_that_takes_too_long_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let id = dir.path().join("id");
    let start = Instant::now();
    let ended = run_tool(
        &mut writes_its_id_and_waits(&id),
        None,
        &AtomicBool::new(false),
        start + Duration::from_secs(2),
    );
    assert!(matches!(ended, Err(ToolError::TimedOut)));
    assert!(start.elapsed() < LONG);
    assert!(!is_running(&id));
}

#[test]
fn a_helper_that_keeps_the_pipe_open_is_not_waited_for() {
    let start = Instant::now();
    let output = run("echo picture; sleep 30 &", None).unwrap();
    assert_eq!(output.stdout, b"picture\n");
    assert!(start.elapsed() < Duration::from_secs(25));
    // There may have been more to come.
    assert!(matches!(output.whole(), Err(ToolError::Failed)));
}

#[test]
fn output_that_comes_late_is_all_there() {
    // The program has ended, and half of its words are still on their way.
    let script = "echo one; (for i in 1 2 3 4 5 6; do sleep 0.3; echo $i; done) & exit 0";
    let output = run(script, None).unwrap();
    assert_eq!(output.whole().unwrap(), b"one\n1\n2\n3\n4\n5\n6\n");
}

/// Not only when `run_tool` is left: a killed app can't clean up.
#[cfg(target_os = "linux")]
#[test]
fn a_program_ends_with_the_one_who_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let id = dir.path().join("id");
    let mut command = writes_its_id_and_waits(&id);
    let waits = std::thread::spawn(move || {
        super::tool::end_with_us(&mut command);
        let mut child = command.spawn().unwrap();
        while std::fs::read_to_string(&id).map_or(true, |id| !id.ends_with('\n')) {
            std::thread::sleep(Duration::from_millis(5));
        }
        // The thread ends without a word to the program.
        (id, child.try_wait().unwrap().is_none(), child)
    });
    let (_, was_running, mut child) = waits.join().unwrap();
    assert!(was_running);
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < LONG, "it still runs");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn endless_output_is_cut_off() {
    let output = run("head -c 70000000 /dev/zero", None).unwrap();
    assert!(output.status.success(), "it could write all of it");
    assert_eq!(output.stdout.len(), 64 * 1024 * 1024);
    let output = run("head -c 200000 /dev/zero >&2", None).unwrap();
    assert_eq!(output.stderr.len(), 64 * 1024);
}

fn is_empty(folder: &Path) -> bool {
    std::fs::read_dir(folder).unwrap().next().is_none()
}

#[test]
fn a_picture_is_only_for_the_user_and_gone_once_it_is_read() {
    let parent = tempfile::tempdir().unwrap();
    let scratch = ScratchPicture::new(parent.path()).unwrap();
    let folder = scratch.path().parent().unwrap().to_path_buf();
    let mode = std::fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    std::fs::write(scratch.path(), b"picture").unwrap();
    assert_eq!(scratch.take().unwrap().unwrap(), b"picture");
    assert!(is_empty(parent.path()));
}

#[test]
fn no_picture_leaves_nothing_behind_either() {
    let parent = tempfile::tempdir().unwrap();
    let scratch = ScratchPicture::new(parent.path()).unwrap();
    assert_eq!(scratch.take().unwrap(), None);
    assert!(is_empty(parent.path()));
}

#[test]
fn a_panic_deletes_the_picture() {
    let parent = tempfile::tempdir().unwrap();
    let path = parent.path().to_path_buf();
    let panicked = std::thread::spawn(move || {
        let scratch = ScratchPicture::new(&path).unwrap();
        std::fs::write(scratch.path(), b"picture").unwrap();
        panic!("expected in this test");
    });
    assert!(panicked.join().is_err());
    assert!(is_empty(parent.path()));
}

#[test]
fn a_link_in_place_of_the_picture_is_not_followed() {
    let parent = tempfile::tempdir().unwrap();
    let secret = parent.path().join("secret");
    std::fs::write(&secret, b"secret").unwrap();
    let scratch = ScratchPicture::new(parent.path()).unwrap();
    symlink(&secret, scratch.path()).unwrap();
    assert!(scratch.take().is_err());
    assert_eq!(std::fs::read(&secret).unwrap(), b"secret");
}

#[test]
fn sweeping_deletes_leftovers_and_nothing_else() {
    let parent = tempfile::tempdir().unwrap();
    let at = |name: &str| parent.path().join(name);
    std::fs::create_dir(at("clipt9n-screen-0123456789abcdef")).unwrap();
    std::fs::write(at("clipt9n-screen-0123456789abcdef/area.png"), b"old").unwrap();
    std::fs::create_dir(at("someone-else")).unwrap();
    std::fs::write(at("someone-else/file"), b"kept").unwrap();
    std::fs::write(at("clipt9n-screen-file"), b"not a folder").unwrap();
    symlink(at("someone-else"), at("clipt9n-screen-link")).unwrap();

    sweep(parent.path());

    let mut left: Vec<String> = std::fs::read_dir(parent.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(
        left,
        ["clipt9n-screen-file", "clipt9n-screen-link", "someone-else"]
    );
    assert_eq!(std::fs::read(at("someone-else/file")).unwrap(), b"kept");
    sweep(&at("no-such-folder"));
}
