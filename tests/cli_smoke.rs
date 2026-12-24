//! End-to-end CLI smoke test.
//!
//! Spawns `clipt9n` as a subprocess against a wiremock-backed local-provider
//! endpoint, asserting that the binary exits 0 on a successful translation.
//! This is M1's exit criterion 1 verified in CI.
//!
//! NOTE: this test does NOT exercise the real system clipboard. M1 ships with
//! `arboard`-based clipboard reads/writes which require a desktop session;
//! exercising those is a manual macOS test (documented at the bottom of the M1
//! plan). This integration test exists to verify the wiring above the
//! clipboard layer and the actual binary entry point.
//!
//! To make the binary clipboard-free for this test, we rely on a test-only
//! environment variable `CLIPT9N_TEST_INPUT` that, when set, bypasses arboard
//! and uses the variable's contents as the source text. Result is written to
//! the env var `CLIPT9N_TEST_OUTPUT` (read after subprocess exit via the
//! parent's `--print-result` CLI flag).
//!
//! This test-only path is activated at runtime: when `CLIPT9N_TEST_INPUT` is
//! set, lib.rs skips arboard and uses the env var value instead; if the env var
//! is absent, the production clipboard path runs.

use std::io::Write;
use std::process::Stdio;

use tempfile::NamedTempFile;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn show_tray_flag_parses() {
    use clap::Parser;
    let cli = clipt9n::Cli::try_parse_from(["clipt9n", "--show-tray"]).unwrap();
    assert!(cli.show_tray, "--show-tray should set the show_tray field");
}

const SUCCESS_BODY: &str = r#"{
    "choices": [{"message": {"content": "Hallo, Welt."}}]
}"#;

#[tokio::test]
async fn cli_translate_succeeds_end_to_end() {
    // 1. Start a mock loopback server using the local-provider profile.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(SUCCESS_BODY))
        .mount(&server)
        .await;

    // 2. Write a temp config pointing at the mock server
    let mut cfg_file = NamedTempFile::new().unwrap();
    writeln!(
        cfg_file,
        r#"
[provider]
type = "ollama"
model = "llama3.2"
base_url = "{}"
timeout_seconds = 5

[provider.api_key]
source = "env"
env_var = "CLIPT9N_E2E_KEY"
service = "clipt9n-test-isolated"

# Never touch the user's real keychain from a test: history off, and a
# service name no real install uses.
[history]
enabled = false
"#,
        server.uri()
    )
    .unwrap();
    cfg_file.flush().unwrap();

    // 3. Run the binary as a subprocess
    let bin = env!("CARGO_BIN_EXE_clipt9n");
    let output = tokio::process::Command::new(bin)
        .arg("--translate-to=de")
        .arg("--config")
        .arg(cfg_file.path())
        .env("CLIPT9N_E2E_KEY", "local-test-key")
        .env("CLIPT9N_TEST_INPUT", "Hello, world.")
        .env("CLIPT9N_TEST_PRINT_RESULT", "1")
        .output()
        .await
        .expect("failed to run clipt9n");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "clipt9n failed: stdout={stdout:?} stderr={stderr:?}"
    );
    assert!(
        stdout.contains("Hallo, Welt."),
        "expected translation in stdout, got {stdout:?}"
    );
}

#[tokio::test]
async fn cli_exits_with_error_on_missing_api_key() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_string(SUCCESS_BODY))
        .mount(&server)
        .await;

    let mut cfg_file = NamedTempFile::new().unwrap();
    writeln!(
        cfg_file,
        r#"
[provider]
type = "ollama"
base_url = "{}"

[provider.api_key]
source = "env"
env_var = "CLIPT9N_E2E_MISSING_KEY"
service = "clipt9n-test-isolated"

# Never touch the user's real keychain from a test: history off, and a
# service name no real install uses.
[history]
enabled = false
"#,
        server.uri()
    )
    .unwrap();
    cfg_file.flush().unwrap();

    let bin = env!("CARGO_BIN_EXE_clipt9n");
    let output = tokio::process::Command::new(bin)
        .arg("--translate-to=de")
        .arg("--config")
        .arg(cfg_file.path())
        .env_remove("CLIPT9N_E2E_MISSING_KEY")
        .env("CLIPT9N_TEST_INPUT", "Hello.")
        .env("CLIPT9N_TEST_PRINT_RESULT", "1")
        .output()
        .await
        .expect("failed to run clipt9n");

    assert!(
        !output.status.success(),
        "clipt9n should fail without an API key"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("API key not found"),
        "expected MissingApiKey error, got {stderr:?}"
    );
}

// --- an actions.toml next to the config ---

const MAIN_KEY: &str = "main-key";
const OWN_KEY: &str = "own-key";

/// A folder with a config for the main server and this actions.toml.
fn folder(main: &str, actions: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let config = format!(
        "[provider]\ntype = \"ollama\"\nmodel = \"main-model\"\nbase_url = \"{main}\"\n\
         timeout_seconds = 5\n[provider.api_key]\nsource = \"env\"\n\
         env_var = \"CLIPT9N_E2E_KEY\"\nservice = \"clipt9n-test-isolated\"\n\
         [history]\nenabled = false\n"
    );
    std::fs::write(dir.path().join("config.toml"), config).unwrap();
    std::fs::write(dir.path().join("actions.toml"), actions).unwrap();
    dir
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

async fn run(dir: &tempfile::TempDir, args: &[&str]) -> Run {
    run_on("Hello, world.", dir, args).await
}

fn command(text: &str, dir: &tempfile::TempDir, args: &[&str]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_clipt9n"));
    command
        .args(args)
        .arg("--config")
        .arg(dir.path().join("config.toml"))
        .env("CLIPT9N_E2E_KEY", MAIN_KEY)
        .env("CLIPT9N_E2E_OWN_KEY", OWN_KEY)
        .env_remove("CLIPT9N_E2E_MISSING_KEY")
        .env("CLIPT9N_TEST_INPUT", text)
        .env("CLIPT9N_TEST_PRINT_RESULT", "1");
    command
}

async fn run_on(text: &str, dir: &tempfile::TempDir, args: &[&str]) -> Run {
    let output = command(text, dir, args)
        .output()
        .await
        .expect("failed to run clipt9n");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Run {
        code: output.status.code(),
        stdout: text(&output.stdout),
        stderr: text(&output.stderr),
    }
}

/// A server that answers `answer` to requests with this key only.
async fn server(key: &str, answer: &str) -> MockServer {
    let server = MockServer::start().await;
    let body = format!(r#"{{"choices": [{{"message": {{"content": "{answer}"}}}}]}}"#);
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .and(header("authorization", format!("Bearer {key}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    server
}

/// The body of the only request `server` got.
async fn only_request(server: &MockServer) -> serde_json::Value {
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    serde_json::from_slice(&requests[0].body).unwrap()
}

/// Three actions; the first and Fix grammar have a server of their own.
fn own_actions(own: &str) -> String {
    format!(
        "[[action]]\nid = \"kundenmail-de\"\nname = \"Kundenmail DE\"\ndoes = \"translate\"\n\
         language = \"German, formal\"\ncode = \"de\"\noutput = \"review\"\nprovider = \"ollama\"\n\
         model = \"own-model\"\n[[action]]\nid = \"fix_grammar\"\nprovider = \"ollama\"\n\
         [[action]]\nid = \"short\"\nname = \"Shorten\"\ndoes = \"instruction\"\n\
         instruction = \"Halve it.\"\n[[connection]]\ntype = \"ollama\"\nbase_url = \"{own}\"\n\
         model = \"other-model\"\n[connection.api_key]\nsource = \"env\"\n\
         env_var = \"CLIPT9N_E2E_OWN_KEY\"\n"
    )
}

#[tokio::test]
async fn an_action_runs_by_name_or_id_over_its_own_connection() {
    for name in ["kundenmail de", "KUNDENMAIL-DE"] {
        let main = server(MAIN_KEY, "from main").await;
        let own = server(OWN_KEY, "from own").await;
        let dir = folder(&main.uri(), &own_actions(&own.uri()));
        let got = run(&dir, &["--action", name]).await;
        assert_eq!(got.code, Some(0), "{}", got.stderr);
        assert!(got.stdout.contains("from own"), "{}", got.stdout);
        let body = only_request(&own).await;
        assert_eq!(body["model"], "own-model");
        assert!(body.to_string().contains("German, formal"));
        assert!(main.received_requests().await.unwrap().is_empty());
        let mut files: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort_unstable();
        assert_eq!(files, ["actions.toml", "config.toml"], "nothing is written");
    }
}

#[tokio::test]
async fn an_action_without_a_connection_uses_the_main_one() {
    let main = server(MAIN_KEY, "from main").await;
    let own = server(OWN_KEY, "from own").await;
    let dir = folder(&main.uri(), &own_actions(&own.uri()));
    let got = run(&dir, &["--action=Shorten"]).await;
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    let body = only_request(&main).await;
    assert_eq!(body["model"], "main-model");
    assert!(body.to_string().contains("Halve it."));
    assert!(own.received_requests().await.unwrap().is_empty());
}

/// Scripts keep doing what they did before there was a list.
#[tokio::test]
async fn the_old_flags_do_not_look_at_the_list() {
    let broken = "[[action]\n".to_string();
    for actions in [None, Some(broken)] {
        let main = server(MAIN_KEY, "from main").await;
        let own = server(OWN_KEY, "from own").await;
        let dir = folder(&main.uri(), &actions.unwrap_or(own_actions(&own.uri())));
        for flag in [
            "--fix-grammar",
            "--rewrite",
            "--translate-to=de",
            "--custom=x",
        ] {
            let got = run(&dir, &[flag]).await;
            assert_eq!(got.code, Some(0), "{flag}: {}", got.stderr);
            assert!(got.stdout.contains("from main"), "{flag}: {}", got.stdout);
        }
        assert_eq!(main.received_requests().await.unwrap().len(), 4);
        assert!(own.received_requests().await.unwrap().is_empty());
    }
}

#[tokio::test]
async fn an_action_that_cannot_run_says_why_and_sends_nothing() {
    let main = server(MAIN_KEY, "from main").await;
    let list = "[[action]]\nid = \"slot_1\"\n[[action]]\nid = \"custom\"\n\
                [[action]]\nid = \"kundenmail\"\nname = \"Kundenmail\"\ndoes = \"translate\"\n\
                language = \"German\"\n\
                [[action]]\nid = \"kundenmail-2\"\nname = \"Kundenmail\"\ndoes = \"translate\"\n\
                language = \"Dutch\"\n\
                [[action]]\nid = \"away\"\nname = \"Away\"\ndoes = \"rewrite\"\nprovider = \"gemini\"\n\
                [[action]]\nid = \"locked\"\nname = \"Locked\"\ndoes = \"rewrite\"\n\
                provider = \"deepseek\"\n\
                [[connection]]\ntype = \"deepseek\"\n[connection.api_key]\nsource = \"env\"\n\
                env_var = \"CLIPT9N_E2E_MISSING_KEY\"\n";
    let dir = folder(&main.uri(), list);
    for (name, why) in [
        (
            "Kunden",
            "No action \"Kunden\". Available: English, Custom…, Kundenmail, Kundenmail, Away, Locked",
        ),
        (
            "kundenMail",
            "Two actions are called \"kundenMail\". Use the id: kundenmail, kundenmail-2",
        ),
        (
            "Custom…",
            "Custom… asks for an instruction. Use --custom \"…\"",
        ),
        ("Away", "Away can't run: "),
        (
            "Locked",
            "There is no API key for api.deepseek.com yet. Open Settings, Actions.",
        ),
    ] {
        let got = run(&dir, &["--action", name]).await;
        assert_eq!(got.code, Some(1), "{name}: {}", got.stdout);
        assert!(got.stderr.contains(why), "{name}: {}", got.stderr);
    }
    // What the error says to type works.
    let got = run(&dir, &["--action", "kundenmail"]).await;
    assert_eq!(got.code, Some(0), "{}", got.stderr);
    assert_eq!(main.received_requests().await.unwrap().len(), 1);
}

/// The window can say that it shows an older list; a script can't.
#[tokio::test]
async fn a_broken_list_is_an_error_even_with_a_copy_that_worked() {
    let main = server(MAIN_KEY, "from main").await;
    let dir = folder(&main.uri(), "[[action]\nid = \"slot_1\"\n");
    let good = "[[action]]\nid = \"slot_1\"\n";
    std::fs::write(dir.path().join(clipt9n::actions::LAST_GOOD_FILE), good).unwrap();
    let got = run(&dir, &["--action", "English"]).await;
    assert_eq!(got.code, Some(1), "{}", got.stdout);
    let why = "actions.toml has an error: line 1, column ";
    assert!(got.stderr.contains(why), "{}", got.stderr);
    assert!(main.received_requests().await.unwrap().is_empty());
}

// --- results that look damaged, and long texts ---

#[tokio::test]
async fn a_damaged_result_is_written_with_a_warning_that_does_not_quote_it() {
    let text = "The laptop costs 1,234 euros in the shop on the corner.";
    for (answer, warned) in [
        (
            "Der Laptop kostet 1,324 Euro in dem Laden an der Ecke.",
            true,
        ),
        (
            "Der Laptop kostet 1.234 Euro in dem Laden an der Ecke.",
            false,
        ),
    ] {
        let main = server(MAIN_KEY, answer).await;
        let dir = folder(&main.uri(), "");
        let got = run_on(text, &dir, &["--translate-to=de"]).await;
        assert_eq!(got.code, Some(0), "{}", got.stderr);
        assert!(got.stdout.contains(answer), "{}", got.stdout);
        let warning = "warning: check the result before you use it (1 possible problem)";
        assert_eq!(got.stderr.contains(warning), warned, "{}", got.stderr);
        assert!(!got.stderr.contains("234"), "{}", got.stderr);
        // Asked once more before it warns.
        let requests = main.received_requests().await.unwrap();
        assert_eq!(requests.len(), if warned { 2 } else { 1 });
    }
}

/// As in `clipt9n --translate-to=de 2>&1 | head -1`.
#[tokio::test]
async fn a_warning_that_nobody_reads_costs_no_result() {
    let text = "The laptop costs 1,234 euros in the shop on the corner.";
    let answer = "Der Laptop kostet 1,324 Euro in dem Laden an der Ecke.";
    let main = server(MAIN_KEY, answer).await;
    let dir = folder(&main.uri(), "");
    let args = ["--translate-to=de"];

    let mut child = command(text, &dir, &args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    let output = child.wait_with_output().await.unwrap();
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(answer), "{stdout}");

    // The log goes to stdout. Neither its lines nor the warning end the
    // program before the result is there.
    let mut child = command(text, &dir, &args)
        .env_remove("CLIPT9N_TEST_PRINT_RESULT")
        .env("RUST_LOG", "debug")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop((child.stdout.take(), child.stderr.take()));
    assert_eq!(child.wait().await.unwrap().code(), Some(0));

    // The result is delivered first.
    let both = NamedTempFile::new().unwrap();
    let end_of_both = || both.as_file().try_clone().unwrap();
    let status = command(text, &dir, &args)
        .stdout(end_of_both())
        .stderr(end_of_both())
        .status();
    assert_eq!(status.await.unwrap().code(), Some(0));
    let both = std::fs::read_to_string(both.path()).unwrap();
    let (before, _) = both.split_once("warning: check the result").unwrap();
    assert!(before.contains(answer), "{both}");
}

#[tokio::test]
async fn a_long_text_that_fails_says_that_nothing_is_kept() {
    let server = MockServer::start().await;
    // The first part is already in the language that is asked for.
    let line = "Die beiden gingen am Abend noch lange an dem Fluss entlang. ".repeat(5);
    let paragraph = [line.trim_end(); 10].join("\n");
    let body = serde_json::json!({ "choices": [{ "message": { "content": paragraph } }] });
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(400))
        .mount(&server)
        .await;
    let dir = folder(&server.uri(), "");
    let text = [paragraph.as_str(); 3].join("\n\n");
    let got = run_on(&text, &dir, &["--translate-to=de"]).await;
    assert_eq!(got.code, Some(1), "{}", got.stderr);
    assert!(
        got.stderr
            .contains("1 of 3 parts were done. They are not kept, and the clipboard is unchanged."),
        "{}",
        got.stderr
    );
    assert!(got.stdout.trim().is_empty(), "{}", got.stdout);
}
