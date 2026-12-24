//! Source lint: views must use the shared, focus-ring-painting wrappers in
//! `src/ui/widgets.rs` (`widgets::button`, `widgets::checkbox`) instead of
//! raw `ui.button(` / `ui.checkbox(`, so no control can silently skip the
//! keyboard focus ring (design plan §2.1 "Focus ≠ selection"). The same for
//! menus and combo boxes: raw ones stay open when an item is chosen by
//! keyboard.
//!
//! `#[ignore]` until the views are migrated to the new components (design
//! plan phases 4–7); the last migration commit removes the `#[ignore]`.
//! Run it manually with `cargo test --test ui_lint -- --ignored`.

use std::path::Path;

const FORBIDDEN: &[&str] = &[
    "ui.button(",
    "ui.checkbox(",
    ".selectable_label(",
    ".selectable_value(",
    ".show_ui(",
    "Popup::menu(",
];
const EXEMPT: &[&str] = &["widgets.rs", "theme.rs"];

fn offenders(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).expect("read src/ui") {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(offenders(&path));
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if path.extension().is_none_or(|e| e != "rs") || EXEMPT.contains(&name.as_str()) {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        for (i, line) in src.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for pat in FORBIDDEN {
                if code.contains(pat) {
                    out.push(format!("{}:{}: {}", path.display(), i + 1, line.trim()));
                }
            }
        }
    }
    out
}

#[test]
#[ignore = "enabled once every view uses widgets::button / widgets::checkbox"]
fn views_use_focus_ring_wrappers() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    let bad = offenders(&dir);
    assert!(
        bad.is_empty(),
        "use widgets::button / checkbox / combo_box / menu_item instead of:\n{}",
        bad.join("\n")
    );
}

/// The lint itself works (runs unignored): it flags a raw call and
/// ignores the exempt files and comments.
#[test]
fn lint_detects_raw_calls() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("view.rs"),
        "fn f(ui: &mut Ui) { ui.button(\"x\"); }\n// ui.checkbox(\n",
    )
    .unwrap();
    std::fs::write(tmp.path().join("widgets.rs"), "ui.button(\"ok\");").unwrap();
    let bad = offenders(tmp.path());
    assert_eq!(bad.len(), 1, "{bad:?}");
    assert!(bad[0].contains("view.rs:1"));
}

/// Views already migrated to the new components stay migrated (runs
/// unignored; the full-tree check above waits for the editor windows).
#[test]
fn migrated_views_use_focus_ring_wrappers() {
    const MIGRATED: &[&str] = &[
        "prompt.rs",
        "screen_text.rs",
        "custom_prompt.rs",
        "translating.rs",
        "result.rs",
        "size_confirm.rs",
        "held.rs",
        "tray_modal.rs",
        "history.rs",
        "memory.rs",
        "setup.rs",
        "settings.rs",
        "actions.rs",
        "connections.rs",
        "shortcut.rs",
        "glossary.rs",
        "templates.rs",
        "conflict.rs",
    ];
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    let bad: Vec<String> = offenders(&dir)
        .into_iter()
        .filter(|l| {
            MIGRATED
                .iter()
                .any(|f| l.contains(&format!("{}{f}:", std::path::MAIN_SEPARATOR)))
        })
        .collect();
    assert!(
        bad.is_empty(),
        "use widgets::button / checkbox / combo_box / menu_item instead of:\n{}",
        bad.join("\n")
    );
}

/// Keychain lint: every keychain access goes through `secrets::KeyEntry`,
/// whose constructor gives test binaries an in-memory keychain. A direct
/// `keyring::Entry::new` elsewhere would let a test read the user's real
/// item (and macOS prompts for the keychain password on every rebuilt
/// test binary). Only `KeyEntry::new` itself may call it.
#[test]
fn keychain_access_goes_through_the_test_safe_door() {
    fn scan(dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, out);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).unwrap();
            for (i, line) in src.lines().enumerate() {
                let code = line.split("//").next().unwrap_or("");
                if code.contains("keyring::Entry::new") {
                    out.push(format!("{}:{}", path.display(), i + 1));
                }
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut hits = Vec::new();
    scan(&root.join("src"), &mut hits);
    let door = root.join("src/secrets.rs");
    let allowed = std::fs::read_to_string(&door)
        .unwrap()
        .lines()
        .position(|l| l.contains("keyring::Entry::new(service, account).map(Self::Real)"))
        .map(|i| format!("{}:{}", door.display(), i + 1));
    hits.retain(|h| Some(h) != allowed.as_ref());
    assert!(
        hits.is_empty(),
        "use secrets::KeyEntry::new instead of keyring::Entry::new:\n{}",
        hits.join("\n")
    );
}

/// Integration-test binaries link the library without `cfg(test)`; the
/// door still recognises them and keeps them off the real keychain.
#[test]
fn integration_test_binaries_never_reach_the_real_keychain() {
    if std::env::var(clipt9n::secrets::ALLOW_REAL_KEYCHAIN_ENV).is_ok()
        || std::env::var("CLIPT9N_KEYCHAIN_INTEGRATION").is_ok()
    {
        return; // explicitly opted in
    }
    assert!(!clipt9n::secrets::real_keychain_enabled());
}
