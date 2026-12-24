//! Config folders left by 0.2.0 and earlier (`tests/fixtures/0.2.0/`):
//! using the app must send exactly what 0.2.0 sent from them and leave
//! every file as it was.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use async_trait::async_trait;

use super::channels::HotkeyAction;
use super::flow_tests::{frame, key_event};
use super::test_support::{test_app_with_desktop, FakeDesktop};
use super::{AppState, ClipApp};
use crate::error::TranslateError;

/// German, with a term each fixture's glossary knows.
const SOURCE: &str = "Guten Morgen, bitte senden Sie mir die Rechnung für clipt9n bis Freitag.\n\n\
                      - Danke!";
const INSTRUCTION: &str = "Turn this into a {{ polite }} haiku.";

pub(super) const CASES: [&str; 6] = [
    "default",
    "five-slots",
    "three-slots",
    "comments",
    "own-templates",
    "replace-slot-6",
];

/// A reply that nothing is wrong with, or there would be a second request.
const REPLY: &str = "Good morning, please send me the invoice for clipt9n by Friday.\n\n\
                     - Thanks!";

/// Records every request and answers with [`REPLY`].
#[derive(Default)]
pub(super) struct Recorder(pub(super) Mutex<Vec<(String, String)>>);

#[async_trait]
impl crate::llm::LlmProvider for Recorder {
    async fn complete(&self, system: &str, user: &str) -> Result<String, TranslateError> {
        self.0.lock().unwrap().push((system.into(), user.into()));
        Ok(REPLY.into())
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/0.2.0")
}

/// Every file below `dir` with its bytes, by relative path.
pub(super) fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap().to_path_buf();
                out.push((relative, std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// A copy of the fixture, and the app started on it the way `main.rs`
/// starts it.
pub(super) fn start(
    case: &str,
) -> (
    tempfile::TempDir,
    ClipApp,
    Arc<Mutex<FakeDesktop>>,
    Arc<Recorder>,
) {
    let dir = tempfile::tempdir().unwrap();
    for (relative, bytes) in files(&fixtures().join(case)) {
        let to = dir.path().join(relative);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, bytes).unwrap();
    }
    let (app, desktop, recorder) = start_in(dir.path());
    (dir, app, desktop, recorder)
}

pub(super) fn start_in(dir: &Path) -> (ClipApp, Arc<Mutex<FakeDesktop>>, Arc<Recorder>) {
    std::env::set_var("CLIPT9N_FIXTURE_KEY", "sk-fixture");
    let (mut app, desktop) = test_app_with_desktop(dir.join("glossary.toml"));
    app.cfg = crate::config::Config::load(&dir.join("config.toml")).unwrap();
    app.templates =
        Arc::new(crate::llm::templates::Templates::load(dir, &app.cfg.templates).unwrap());
    app.glossary = Arc::new(RwLock::new(
        crate::glossary::Glossary::load(&dir.join("glossary.toml")).unwrap(),
    ));
    app.state = crate::state::State::load(&app.state_path);
    app.reload_actions();
    let recorder = Arc::new(Recorder::default());
    app.provider = Some(Arc::clone(&recorder) as Arc<dyn crate::llm::LlmProvider>);
    (app, desktop, recorder)
}

/// Let the running job finish and settle it.
pub(super) fn settle(app: &mut ClipApp) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        app.runtime
            .block_on(async { tokio::time::sleep(std::time::Duration::from_millis(5)).await });
        if let Ok(outcome) = app.result_rx.try_recv() {
            app.handle_translation_done(outcome, &egui::Context::default());
            return;
        }
        assert!(std::time::Instant::now() < deadline, "no outcome");
    }
}

/// The Replace shortcut, then every digit of the picker.
fn send_everything(app: &mut ClipApp, desktop: &Arc<Mutex<FakeDesktop>>) {
    let ctx = egui::Context::default();
    desktop.lock().unwrap().selection = Some(SOURCE.into());
    app.on_hotkey(&ctx, HotkeyAction::Replace);
    settle(app);

    for digit in 1..=8u8 {
        app.last_translation_at = None;
        desktop.lock().unwrap().external_copy(SOURCE);
        app.on_hotkey(&ctx, HotkeyAction::Prompt);
        frame(app, &ctx, vec![]);
        let key = egui::Key::from_name(&digit.to_string()).unwrap();
        for pressed in [true, false] {
            frame(
                app,
                &ctx,
                vec![key_event(key, pressed, egui::Modifiers::NONE)],
            );
        }
        if let AppState::EnteringCustom { model } = &mut app.app_state {
            assert_eq!(digit, 8);
            model.instruction = INSTRUCTION.into();
            frame(app, &ctx, vec![]);
            let submit = key_event(egui::Key::Enter, true, egui::Modifiers::COMMAND);
            frame(app, &ctx, vec![submit]);
        }
        settle(app);
        assert!(matches!(app.app_state, AppState::Idle), "digit {digit}");
    }
}

/// The recorded requests as one readable text.
fn transcript(recorder: &Recorder) -> String {
    let names = ["Replace"]
        .into_iter()
        .chain(["1", "2", "3", "4", "5", "6", "7", "8"]);
    let requests = recorder.0.lock().unwrap();
    assert_eq!(requests.len(), 9, "one request per action");
    let mut out = String::new();
    for (name, (system, user)) in names.zip(requests.iter()) {
        out.push_str(&format!(
            "===== {name}: system\n{system}\n===== {name}: text\n{user}\n"
        ));
    }
    out
}

#[test]
fn requests_from_a_0_2_0_folder_are_byte_identical() {
    for case in CASES {
        let (_dir, mut app, desktop, recorder) = start(case);
        send_everything(&mut app, &desktop);
        let sent = transcript(&recorder);
        let recorded = fixtures().join("requests").join(format!("{case}.txt"));
        let expected = std::fs::read_to_string(&recorded).unwrap();
        assert_eq!(sent, expected, "{case}");
    }
}

/// Start, summon, send, quit: the settings, glossary and templates are
/// not touched, and no file is added besides `state.toml`.
#[test]
fn using_a_0_2_0_folder_leaves_its_files_alone() {
    let is_state = |f: &(PathBuf, Vec<u8>)| f.0 == Path::new("state.toml");
    for case in CASES {
        let (dir, mut app, desktop, _) = start(case);
        let mut before = files(dir.path());
        send_everything(&mut app, &desktop);
        app.quit_now(&egui::Context::default());
        let mut after = files(dir.path());
        before.retain(|f| !is_state(f));
        after.retain(|f| !is_state(f));
        assert_eq!(before, after, "{case}");
    }
}
