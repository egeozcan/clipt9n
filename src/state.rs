//! Cross-restart state. Persists the last repeatable slot index (1–7), so
//! Enter on the prompt window can repeat it. Custom prompts are never
//! persisted (spec privacy rule).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::TranslateError;

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct State {
    pub last_slot: Option<u8>,
    /// Id of the action used last, the user's own included. Only decides
    /// where the picker starts; `last_slot` stays what the Replace shortcut
    /// and older versions go by.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_action: Option<String>,
    #[serde(
        deserialize_with = "selection_mode",
        skip_serializing_if = "SelectionMode::is_auto"
    )]
    pub selection: SelectionMode,
    /// The picker has said once that translating from the screen can have a
    /// shortcut.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub screen_hint_shown: bool,
    /// In how many copies the question whether to remember texts stood
    /// unanswered. It isn't asked any more from the third one on, or after an
    /// answer.
    #[serde(deserialize_with = "count", skip_serializing_if = "is_zero")]
    pub memory_question: u8,
    // A table: scalars have to come before it.
    pub tray: TrayState,
}

/// How the selected text of other apps is read (`--selection`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum SelectionMode {
    /// Through the OS where the app allows it, otherwise by copying.
    #[default]
    Auto,
    /// Always by copying, for an app that misbehaves otherwise.
    Copy,
}

impl SelectionMode {
    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

/// Anything but a known value is `Auto`: failing here would make
/// [`State::load`] drop the rest of the file as well.
fn selection_mode<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<SelectionMode, D::Error> {
    Ok(match toml::Value::deserialize(deserializer)?.as_str() {
        Some("copy") => SelectionMode::Copy,
        Some("auto") => SelectionMode::Auto,
        _ => {
            tracing::warn!("state.toml: unknown `selection`, using \"auto\"");
            SelectionMode::Auto
        }
    })
}

/// Anything but a small number is 0, for the same reason.
fn count<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    let count = toml::Value::deserialize(deserializer)?.as_integer();
    Ok(count.and_then(|n| u8::try_from(n).ok()).unwrap_or_default())
}

fn is_zero(count: &u8) -> bool {
    *count == 0
}

/// Per-app tray state. Currently a single boolean; spec §6 schema is
/// additive so future additions (e.g., `last_position`) live here.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct TrayState {
    /// Whether the tray icon should be created at startup. Set to false
    /// by the hide-icon confirm modal; restored to true by `--show-tray`
    /// CLI flag. Default true.
    pub visible: bool,
}

impl Default for TrayState {
    fn default() -> Self {
        Self { visible: true }
    }
}

impl State {
    /// Read state from `path`. Missing file or malformed TOML returns
    /// `State::default()` — last-action recall is best-effort, never blocks.
    pub fn load(path: &Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        toml::from_str(&contents).unwrap_or_default()
    }

    /// Write state to `path`, creating parent dirs as needed. Returns an
    /// error on failure but the caller is expected to log and continue.
    pub fn save(&self, path: &Path) -> Result<(), TranslateError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| TranslateError::Config(format!("creating state dir: {e}")))?;
        }
        let toml_str = toml::to_string(self)
            .map_err(|e| TranslateError::Config(format!("encoding state: {e}")))?;
        std::fs::write(path, toml_str)
            .map_err(|e| TranslateError::Config(format!("writing state: {e}")))
    }

    pub fn record_slot(&mut self, slot: u8) {
        if (1..=7).contains(&slot) {
            self.last_slot = Some(slot);
        }
    }

    /// Record that an action was sent: by its id, and by its slot if it is
    /// one of the repeatable standard ones.
    pub fn record_action(&mut self, id: &str, slot: u8) {
        self.last_action = Some(id.to_owned());
        self.record_slot(slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn missing_file_returns_default() {
        let s = State::load(Path::new("/tmp/clipt9n-nonexistent-state-12345.toml"));
        assert_eq!(s, State::default());
        assert!(s.last_slot.is_none());
    }

    #[test]
    fn round_trip_persists_slot() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut s = State::default();
        s.record_slot(2);
        s.save(&path).unwrap();
        let loaded = State::load(&path);
        assert_eq!(loaded.last_slot, Some(2));
    }

    #[test]
    fn record_slot_persists_rewrite_but_not_custom() {
        let mut s = State::default();
        s.record_slot(0);
        assert!(s.last_slot.is_none());
        s.record_slot(7);
        assert_eq!(s.last_slot, Some(7));
        s.record_slot(8);
        assert_eq!(s.last_slot, Some(7));
    }

    /// The newest key comes and goes with the version; `last_slot` and the
    /// tray state survive both ways.
    #[test]
    fn last_action_is_optional_in_both_directions() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut s = State::default();
        s.record_action("fix_grammar", 6);
        s.record_action("kundenmail-de", 0);
        s.tray.visible = false;
        s.save(&path).unwrap();
        let loaded = State::load(&path);
        assert_eq!(loaded, s);
        assert_eq!(loaded.last_slot, Some(6), "an own action has no slot");
        assert_eq!(loaded.last_action.as_deref(), Some("kundenmail-de"));

        // As an older version writes it back.
        std::fs::write(&path, "last_slot = 6\n\n[tray]\nvisible = false\n").unwrap();
        let loaded = State::load(&path);
        assert_eq!((loaded.last_slot, loaded.last_action), (Some(6), None));
        assert!(!loaded.tray.visible);
    }

    /// A question that the user answered isn't asked again, and a value that
    /// makes no sense costs nothing but that.
    #[test]
    fn the_question_about_the_memory_is_counted() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut state = State {
            last_slot: Some(2),
            ..State::default()
        };
        state.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("memory_question"), "{text}");
        state.memory_question = 3;
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);

        for value in ["-1", "300", "\"yes\"", "true", "[1]"] {
            let text = format!("last_slot = 2\nmemory_question = {value}\n");
            std::fs::write(&path, text).unwrap();
            let loaded = State::load(&path);
            assert_eq!((loaded.last_slot, loaded.memory_question), (Some(2), 0));
        }
    }

    #[test]
    fn malformed_toml_returns_default() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        std::fs::write(&path, "this is not :::: valid toml").unwrap();
        let s = State::load(&path);
        assert_eq!(s, State::default());
    }

    #[test]
    fn tray_visible_defaults_to_true() {
        let s = State::default();
        assert!(s.tray.visible, "tray.visible default should be true");
    }

    #[test]
    fn tray_visible_round_trips_through_load() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut s = State::default();
        s.tray.visible = false;
        s.save(&path).unwrap();
        let loaded = State::load(&path);
        assert!(!loaded.tray.visible);
    }

    #[test]
    fn pre_m7_state_toml_loads_with_default_tray() {
        // Older state.toml files have no [tray] block. The serde(default)
        // attr on State must fill it with TrayState::default() (visible=true).
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        std::fs::write(&path, "last_slot = 3\n").unwrap();
        let s = State::load(&path);
        assert_eq!(s.last_slot, Some(3));
        assert!(
            s.tray.visible,
            "missing [tray] block should default to visible=true"
        );
    }

    #[test]
    fn the_selection_mode_never_costs_the_rest_of_the_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        for (line, expected) in [
            ("", SelectionMode::Auto),
            ("selection = \"copy\"\n", SelectionMode::Copy),
            ("selection = \"auto\"\n", SelectionMode::Auto),
            ("selection = \"native\"\n", SelectionMode::Auto),
            ("selection = 3\n", SelectionMode::Auto),
            ("selection = [\"copy\"]\n", SelectionMode::Auto),
        ] {
            let contents = format!("last_slot = 3\n{line}\n[tray]\nvisible = false\n");
            std::fs::write(&path, contents).unwrap();
            let loaded = State::load(&path);
            assert_eq!(loaded.selection, expected, "{line}");
            assert_eq!(loaded.last_slot, Some(3), "{line}");
            assert!(!loaded.tray.visible, "{line}");
        }
    }

    #[test]
    fn the_selection_mode_round_trips_and_is_written_only_when_set() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("state.toml");
        let mut state = State {
            selection: SelectionMode::Copy,
            ..State::default()
        };
        state.tray.visible = false;
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);

        state.selection = SelectionMode::Auto;
        state.save(&path).unwrap();
        assert_eq!(State::load(&path), state);
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(!written.contains("selection"), "{written}");
    }
}
