//! Validation and registration for every configurable global hotkey.
//!
//! The four of config.toml are registered once, at startup. Those of
//! actions.toml follow the file while the app runs ([`reconcile`]).

use std::fmt;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::GlobalHotKeyEvent;

use crate::actions::{ActionHotkey, Actions};
use crate::config::{Config, HotkeyConflict, Modifier, NamedBinding, NativeCombo};

/// A shortcut pressed or released, and when the system said so: the app may
/// come to it only after reading a selection.
#[derive(Debug, Clone, Copy)]
pub struct HotkeyEvent {
    pub event: GlobalHotKeyEvent,
    pub at: Instant,
}

impl HotkeyEvent {
    pub fn now(event: GlobalHotKeyEvent) -> Self {
        Self::reported(event, Duration::ZERO)
    }

    /// An event that has waited this long until somebody took it.
    pub fn reported(event: GlobalHotKeyEvent, waited: Duration) -> Self {
        let now = Instant::now();
        let at = now.checked_sub(waited).unwrap_or(now);
        Self { event, at }
    }
}

/// Keeps a held key to the shortcut that it was pressed for. The key
/// repeats, and if a modifier comes up first, the rest of the repeats are
/// another shortcut: `Ctrl+Alt+Shift+K` turns into `Ctrl+Alt+K`, maybe that
/// of an action with another provider.
#[derive(Debug, Default)]
pub struct HeldShortcut(Option<(u32, Instant)>);

/// Nobody holds a shortcut for so long. A release can get lost: a shortcut
/// that is given up while it is held never reports one.
const LOST_RELEASE: Duration = Duration::from_secs(10);

impl HeldShortcut {
    /// Whether this press is one of the user's, not the rest of a held one.
    /// A shortcut is reported only once while it is held, so the same one
    /// again is always a new press.
    pub fn is_new_press(&mut self, press: HotkeyEvent) -> bool {
        let id = press.event.id;
        let is_rest = self.0.is_some_and(|(held, since)| {
            held != id
                && key_of(held) == key_of(id)
                && press.at.saturating_duration_since(since) < LOST_RELEASE
        });
        if !is_rest {
            self.0 = Some((id, press.at));
        }
        !is_rest
    }

    /// The key of this shortcut is up, whichever shortcut on it was held.
    pub fn released(&mut self, id: u32) {
        self.0.take_if(|(held, _)| key_of(*held) == key_of(id));
    }
}

/// The part of a shortcut's id that stands for its key. The rest are the
/// modifiers.
fn key_of(id: u32) -> u32 {
    id & 0xFFFF
}

#[derive(Debug, Clone, Copy)]
pub struct HotkeyBinding<'a> {
    pub name: &'a str,
    pub modifier: &'a str,
    pub option: bool,
    pub shift: bool,
    pub key: &'a str,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HotkeyWarning {
    InvalidModifier { binding: String, modifier: String },
    InvalidKey { binding: String, key: String },
    RegistrationFailed { binding: String, reason: String },
}

impl fmt::Display for HotkeyWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidModifier { binding, modifier } => {
                write!(f, "{binding} hotkey has unknown modifier {modifier:?}")
            }
            Self::InvalidKey { binding, key } => {
                write!(f, "{binding} hotkey has unsupported key {key:?}")
            }
            Self::RegistrationFailed { binding, reason } => {
                write!(f, "{binding} hotkey registration failed: {reason}")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationOutcome {
    pub id: Option<u32>,
    pub warning: Option<HotkeyWarning>,
}

/// Validate and register one binding. Invalid or disabled bindings never call
/// `register`, so there is no implicit fallback shortcut.
pub fn register_binding<E>(
    binding: HotkeyBinding<'_>,
    register: impl FnOnce(HotKey) -> Result<(), E>,
) -> RegistrationOutcome
where
    E: fmt::Display,
{
    if !binding.enabled {
        return RegistrationOutcome {
            id: None,
            warning: None,
        };
    }

    let Some(modifier) = Modifier::parse(binding.modifier) else {
        return RegistrationOutcome {
            id: None,
            warning: Some(HotkeyWarning::InvalidModifier {
                binding: binding.name.to_owned(),
                modifier: binding.modifier.to_owned(),
            }),
        };
    };
    let Some(code) = letter_to_code(binding.key) else {
        return RegistrationOutcome {
            id: None,
            warning: Some(HotkeyWarning::InvalidKey {
                binding: binding.name.to_owned(),
                key: binding.key.to_owned(),
            }),
        };
    };

    // The same normalization conflict detection uses (`config::hotkey_conflicts`).
    let combo = crate::config::native_combo_with(
        modifier.resolve_native(),
        binding.option,
        binding.shift,
        binding.key,
    );
    let hotkey = HotKey::new(Some(native_modifiers(&combo)), code);
    let id = hotkey.id();
    match register(hotkey) {
        Ok(()) => RegistrationOutcome {
            id: Some(id),
            warning: None,
        },
        Err(error) => RegistrationOutcome {
            id: None,
            warning: Some(HotkeyWarning::RegistrationFailed {
                binding: binding.name.to_owned(),
                reason: error.to_string(),
            }),
        },
    }
}

/// The system's side of registering shortcuts.
pub trait HotkeyRegistrar {
    fn register(&mut self, hotkey: HotKey) -> Result<(), String>;
    fn unregister(&mut self, hotkey: HotKey);
}

impl HotkeyRegistrar for global_hotkey::GlobalHotKeyManager {
    fn register(&mut self, hotkey: HotKey) -> Result<(), String> {
        Self::register(self, hotkey).map_err(|e| e.to_string())
    }

    fn unregister(&mut self, hotkey: HotKey) {
        if let Err(e) = Self::unregister(self, hotkey) {
            tracing::warn!(error = %e, "unregistering a shortcut failed");
        }
    }
}

/// What a shortcut of actions.toml runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runs {
    /// Translating from the screen.
    Screen,
    /// The action with this id.
    Action(String),
}

/// Why a shortcut of actions.toml does nothing. What it runs works without
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Another shortcut of clipt9n has these keys.
    UsedBy(NamedBinding),
    /// One of config.toml had them when the app started and keeps them
    /// until it is restarted.
    FreeAfterRestart,
    /// Another app has them.
    System,
}

/// The shortcuts of config.toml. They come before those of actions.toml,
/// also where an older version assigned the same keys.
#[derive(Debug, Clone, Default)]
pub struct Taken {
    /// Registered at startup, until the app ends.
    pub live: Vec<NamedBinding>,
    /// In config.toml now.
    pub saved: Vec<NamedBinding>,
}

/// A usable shortcut of actions.toml, and why it can't be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    /// Index of the action in the list. `None` is translating from the
    /// screen.
    pub row: Option<usize>,
    pub binding: NamedBinding,
    pub refusal: Option<Refusal>,
}

impl Wanted {
    /// What is said where this shortcut is set, if `refusal` applies to it.
    pub fn message(&self, refusal: &Refusal) -> String {
        let combo = &self.binding.display;
        match (refusal, self.row) {
            (Refusal::UsedBy(other), _) => {
                let conflict = HotkeyConflict {
                    first: self.binding.clone(),
                    second: other.clone(),
                };
                format!("{conflict}.")
            }
            (Refusal::FreeAfterRestart, Some(_)) => format!(
                "{combo} is free after a restart. Until then this action works in the picker only."
            ),
            (Refusal::FreeAfterRestart, None) => {
                format!("{combo} is free after a restart. Until then use the tray menu.")
            }
            (Refusal::System, Some(_)) => {
                format!("{combo} is used by another app. This action works in the picker only.")
            }
            (Refusal::System, None) => {
                format!("{combo} is used by another app. Choose other keys, or use the tray menu.")
            }
        }
    }
}

/// The usable shortcuts of `list`, the one for the screen first. Of two with
/// the same keys, the first one has them.
pub fn wanted(list: &Actions, cfg: &Config, taken: &Taken) -> Vec<Wanted> {
    let mut all: Vec<Wanted> = Vec::new();
    let rows = list.rows.iter().enumerate();
    let actions = rows.filter_map(|(row, entry)| Some((Some(row), entry.ok()?.binding(cfg)?)));
    let screen = list.screen_binding().map(|binding| (None, binding));
    for (row, binding) in screen.into_iter().chain(actions) {
        let same = |other: &&NamedBinding| other.same_keys(&binding);
        let used_by = taken.saved.iter().find(same).or_else(|| {
            let granted = all.iter().filter(|w| w.refusal.is_none());
            granted.map(|w| &w.binding).find(same)
        });
        let refusal = match used_by {
            Some(other) => Some(Refusal::UsedBy(other.clone())),
            None if taken.live.iter().any(|b| same(&b)) => Some(Refusal::FreeAfterRestart),
            None => None,
        };
        all.push(Wanted {
            row,
            binding,
            refusal,
        });
    }
    all
}

/// What to change so that the registered shortcuts are those of a list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reconcile {
    /// Unregister these first, so that the keys can move.
    pub drop: Vec<HotKey>,
    /// Registered already, with what they run now.
    pub keep: Vec<(HotKey, Runs)>,
    pub add: Vec<(HotKey, Runs)>,
}

/// `live`: the shortcuts of actions.toml that are registered now.
pub fn reconcile(
    live: &[(HotKey, Runs)],
    list: &Actions,
    cfg: &Config,
    taken: &Taken,
) -> Reconcile {
    let mut out = Reconcile::default();
    for wanted in wanted(list, cfg, taken) {
        let shortcut = || match wanted.row {
            None => Some((list.usable_screen_hotkey()?, Runs::Screen)),
            Some(row) => {
                let entry = list.rows[row].ok()?;
                Some((entry.usable_hotkey()?, Runs::Action(entry.id.clone())))
            }
        };
        let shortcut = shortcut().and_then(|(keys, runs)| Some((action_hotkey(keys)?, runs)));
        let Some((hotkey, runs)) = shortcut.filter(|_| wanted.refusal.is_none()) else {
            continue;
        };
        let registered = live.iter().any(|(k, _)| k.id() == hotkey.id());
        let to = if registered {
            &mut out.keep
        } else {
            &mut out.add
        };
        to.push((hotkey, runs));
    }
    let kept = |hotkey: &HotKey| out.keep.iter().any(|(k, _)| k.id() == hotkey.id());
    out.drop = live
        .iter()
        .map(|(hotkey, _)| *hotkey)
        .filter(|hotkey| !kept(hotkey))
        .collect();
    out
}

/// The same normalization [`register_binding`] uses.
fn action_hotkey(shortcut: &ActionHotkey) -> Option<HotKey> {
    let code = letter_to_code(&shortcut.key)?;
    Some(HotKey::new(
        Some(native_modifiers(&shortcut.native()?)),
        code,
    ))
}

/// `global_hotkey` modifiers for a normalized combination.
pub fn native_modifiers(combo: &NativeCombo) -> Modifiers {
    let mut modifiers = Modifiers::empty();
    if combo.ctrl {
        modifiers |= Modifiers::CONTROL;
    }
    if combo.alt {
        modifiers |= Modifiers::ALT;
    }
    if combo.meta {
        modifiers |= Modifiers::META;
    }
    if combo.shift {
        modifiers |= Modifiers::SHIFT;
    }
    modifiers
}

pub fn has_registration_warnings<'a>(
    outcomes: impl IntoIterator<Item = &'a RegistrationOutcome>,
) -> bool {
    outcomes
        .into_iter()
        .any(|outcome| outcome.warning.is_some())
}

fn letter_to_code(key: &str) -> Option<Code> {
    match key.to_ascii_uppercase().as_str() {
        "A" => Some(Code::KeyA),
        "B" => Some(Code::KeyB),
        "C" => Some(Code::KeyC),
        "D" => Some(Code::KeyD),
        "E" => Some(Code::KeyE),
        "F" => Some(Code::KeyF),
        "G" => Some(Code::KeyG),
        "H" => Some(Code::KeyH),
        "I" => Some(Code::KeyI),
        "J" => Some(Code::KeyJ),
        "K" => Some(Code::KeyK),
        "L" => Some(Code::KeyL),
        "M" => Some(Code::KeyM),
        "N" => Some(Code::KeyN),
        "O" => Some(Code::KeyO),
        "P" => Some(Code::KeyP),
        "Q" => Some(Code::KeyQ),
        "R" => Some(Code::KeyR),
        "S" => Some(Code::KeyS),
        "T" => Some(Code::KeyT),
        "U" => Some(Code::KeyU),
        "V" => Some(Code::KeyV),
        "W" => Some(Code::KeyW),
        "X" => Some(Code::KeyX),
        "Y" => Some(Code::KeyY),
        "Z" => Some(Code::KeyZ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use global_hotkey::HotKeyState;
    use std::cell::Cell;

    fn binding<'a>(modifier: &'a str, key: &'a str, enabled: bool) -> HotkeyBinding<'a> {
        HotkeyBinding {
            name: "history",
            modifier,
            option: true,
            shift: true,
            key,
            enabled,
        }
    }

    /// It is not documented what the ids are made of.
    #[test]
    fn the_id_of_a_shortcut_tells_its_key() {
        let modifiers = [
            Modifiers::SHIFT,
            Modifiers::CONTROL,
            Modifiers::ALT,
            Modifiers::META,
            Modifiers::CONTROL | Modifiers::ALT,
            Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT,
        ];
        let id = |modifiers, code| HotKey::new(Some(modifiers), code).id();
        let codes = [Code::KeyA, Code::KeyK, Code::Digit1, Code::F12, Code::Space];
        for (i, a) in codes.into_iter().enumerate() {
            for (j, b) in codes.into_iter().enumerate() {
                for one in modifiers {
                    for other in modifiers {
                        let same = key_of(id(one, a)) == key_of(id(other, b));
                        assert_eq!(same, i == j, "{one:?} {a:?}, {other:?} {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_held_key_stays_with_its_shortcut() {
        let start = Instant::now();
        let id = |modifiers, code| HotKey::new(Some(modifiers), code).id();
        let long = id(
            Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT,
            Code::KeyK,
        );
        let short = id(Modifiers::CONTROL | Modifiers::ALT, Code::KeyK);
        let other = id(Modifiers::CONTROL | Modifiers::ALT, Code::KeyT);
        let mut held = HeldShortcut::default();
        let press = |held: &mut HeldShortcut, id, after| {
            let state = HotKeyState::Pressed;
            let event = GlobalHotKeyEvent { id, state };
            let at = start + Duration::from_millis(after);
            held.is_new_press(HotkeyEvent { event, at })
        };
        assert!(press(&mut held, long, 0));
        assert!(!press(&mut held, short, 1_700));
        // Another key is another shortcut.
        assert!(press(&mut held, other, 1_800));
        held.released(other);
        // Its own release, or that of the other one: both say that it is up.
        for up in [long, short] {
            assert!(press(&mut held, long, 2_000));
            assert!(!press(&mut held, short, 2_100));
            held.released(up);
            assert!(press(&mut held, short, 2_200));
            held.released(short);
        }
        // The release got lost. The same one works at once, others later.
        assert!(press(&mut held, long, 3_000));
        assert!(press(&mut held, long, 3_500));
        assert!(!press(&mut held, short, 4_000));
        assert!(press(&mut held, short, 13_500));
    }

    #[test]
    fn invalid_modifier_does_not_attempt_registration() {
        let attempts = Cell::new(0);
        let outcome = register_binding(binding("hyper", "H", true), |_| {
            attempts.set(attempts.get() + 1);
            Ok::<(), &'static str>(())
        });

        assert_eq!(attempts.get(), 0);
        assert_eq!(outcome.id, None);
        assert_eq!(
            outcome.warning,
            Some(HotkeyWarning::InvalidModifier {
                binding: "history".into(),
                modifier: "hyper".into(),
            })
        );
    }

    #[test]
    fn invalid_key_does_not_register_or_fall_back() {
        let attempts = Cell::new(0);
        let outcome = register_binding(binding("cmd", "F12", true), |_| {
            attempts.set(attempts.get() + 1);
            Ok::<(), &'static str>(())
        });

        assert_eq!(
            attempts.get(),
            0,
            "invalid input must not register a fallback"
        );
        assert_eq!(outcome.id, None);
        assert_eq!(
            outcome.warning,
            Some(HotkeyWarning::InvalidKey {
                binding: "history".into(),
                key: "F12".into(),
            })
        );
    }

    #[test]
    fn disabled_binding_is_not_validated_or_registered() {
        let attempts = Cell::new(0);
        let outcome = register_binding(binding("invalid", "invalid", false), |_| {
            attempts.set(attempts.get() + 1);
            Ok::<(), &'static str>(())
        });

        assert_eq!(attempts.get(), 0);
        assert_eq!(
            outcome,
            RegistrationOutcome {
                id: None,
                warning: None,
            }
        );
    }

    #[test]
    fn registration_conflict_is_a_warning() {
        let attempts = Cell::new(0);
        let outcome = register_binding(binding("cmd", "H", true), |_| {
            attempts.set(attempts.get() + 1);
            Err("already registered")
        });

        assert_eq!(attempts.get(), 1);
        assert_eq!(outcome.id, None);
        assert_eq!(
            outcome.warning,
            Some(HotkeyWarning::RegistrationFailed {
                binding: "history".into(),
                reason: "already registered".into(),
            })
        );
    }

    #[test]
    fn history_warning_is_included_in_aggregate() {
        let prompt = register_binding(binding("cmd", "T", true), |_| Ok::<(), &str>(()));
        let history = register_binding(binding("cmd", "H", true), |_| Err("conflict"));

        assert!(has_registration_warnings([&prompt, &history]));
    }

    fn list(shortcuts: &[(&str, &str)]) -> Actions {
        let text: String = shortcuts
            .iter()
            .map(|(id, key)| {
                format!(
                    "[[action]]\nid = \"{id}\"\nname = \"{id}\"\ndoes = \"rewrite\"\n\
                     hotkey = {{ modifier = \"cmd\", option = true, shift = true, key = \"{key}\" }}\n"
                )
            })
            .collect();
        Actions::parse(&text, std::path::Path::new("/config"), &Config::default()).unwrap()
    }

    fn keys(pairs: &[(HotKey, Runs)]) -> Vec<(&str, Code)> {
        let name = |runs| match runs {
            &Runs::Screen => "[screen]",
            Runs::Action(id) => id.as_str(),
        };
        pairs.iter().map(|(k, runs)| (name(runs), k.key)).collect()
    }

    /// Shortcuts of config.toml with these letters, on the modifiers that
    /// `list` uses.
    fn taken(live: &str, saved: &str) -> Taken {
        let bindings = |letter: &str| {
            let mut cfg = Config::default().hotkey;
            cfg.history.enabled = true;
            cfg.history.modifier = "cmd".into();
            (cfg.history.option, cfg.history.shift) = (true, true);
            cfg.history.key = letter.into();
            cfg.bindings()
        };
        Taken {
            live: bindings(live),
            saved: bindings(saved),
        }
    }

    fn refusals(list: &Actions, taken: &Taken) -> Vec<Option<String>> {
        wanted(list, &Config::default(), taken)
            .iter()
            .map(|w| w.refusal.as_ref().map(|r| w.message(r)))
            .collect()
    }

    #[test]
    fn only_what_changed_is_registered_again() {
        let cfg = Config::default();
        let free = Taken::default();
        let first = reconcile(
            &[],
            &list(&[("a", "K"), ("b", "L"), ("c", "M")]),
            &cfg,
            &free,
        );
        assert_eq!(
            keys(&first.add),
            [("a", Code::KeyK), ("b", Code::KeyL), ("c", Code::KeyM)]
        );
        assert!(first.drop.is_empty() && first.keep.is_empty());

        // a and b swap, c gets another letter, d is new.
        let changed = list(&[("a", "L"), ("b", "K"), ("c", "N"), ("d", "O")]);
        let next = reconcile(&first.add, &changed, &cfg, &free);
        assert_eq!(keys(&next.keep), [("a", Code::KeyL), ("b", Code::KeyK)]);
        assert_eq!(keys(&next.add), [("c", Code::KeyN), ("d", Code::KeyO)]);
        assert_eq!(next.drop, [first.add[2].0]);

        let none = reconcile(&first.add, &Actions::standard(), &cfg, &free);
        assert_eq!(none.drop.len(), 3);
    }

    #[test]
    fn a_shortcut_of_config_toml_comes_first() {
        let cfg = Config::default();
        let combo = |key: &str| crate::config::hotkey_combo_display("cmd", true, true, key);
        let list = list(&[("Mail and more", "Y"), ("b", "K"), ("c", "K")]);
        assert_eq!(
            refusals(&list, &taken("Y", "Y")),
            [
                Some(format!(
                    "Mail and more and History both use {}.",
                    combo("Y")
                )),
                None,
                Some(format!("c and b both use {}.", combo("K"))),
            ]
        );
        let first = reconcile(&[], &list, &cfg, &taken("Y", "Y"));
        assert_eq!(keys(&first.add), [("b", Code::KeyK)]);

        // Given up in Settings, but still registered for this run.
        assert_eq!(
            refusals(&list, &taken("Y", "Z"))[0],
            Some(format!(
                "{} is free after a restart. Until then this action works in the picker only.",
                combo("Y")
            ))
        );
        let later = reconcile(&first.add, &list, &cfg, &taken("Y", "Z"));
        assert!(later.add.is_empty() && later.drop.is_empty());
        // Newly saved there: the action loses it at once.
        let lost = reconcile(&first.add, &list, &cfg, &taken("Y", "K"));
        assert_eq!(lost.drop, [first.add[0].0]);
        assert!(lost.add.is_empty());
        // After the restart.
        let after = reconcile(&[], &list, &cfg, &taken("Z", "Z"));
        assert_eq!(after.add.len(), 2);
    }

    #[test]
    fn the_shortcut_for_the_screen_comes_before_those_of_actions() {
        let cfg = Config::default();
        let combo = |key: &str| crate::config::hotkey_combo_display("cmd", true, true, key);
        let with_screen = |key: &str, actions: &[(&str, &str)]| {
            let mut list = list(actions);
            list.set_screen_hotkey(Some(ActionHotkey {
                modifier: "cmd".into(),
                option: true,
                shift: true,
                key: key.into(),
            }));
            list
        };
        // An action can be called like the table.
        let both = with_screen("K", &[("screen", "K"), ("b", "L")]);
        assert_eq!(
            refusals(&both, &Taken::default()),
            [
                None,
                Some(format!(
                    "screen and Translate from the screen both use {}.",
                    combo("K")
                )),
                None
            ]
        );
        let first = reconcile(&[], &both, &cfg, &Taken::default());
        assert_eq!(
            keys(&first.add),
            [("[screen]", Code::KeyK), ("b", Code::KeyL)]
        );
        // The keys move without being registered again.
        let swapped = with_screen("L", &[("b", "K")]);
        let next = reconcile(&first.add, &swapped, &cfg, &Taken::default());
        assert_eq!(
            keys(&next.keep),
            [("[screen]", Code::KeyL), ("b", Code::KeyK)]
        );
        assert!(next.add.is_empty() && next.drop.is_empty());
        let off = reconcile(&first.add, &list(&[("b", "L")]), &cfg, &Taken::default());
        assert_eq!(off.drop, [first.add[0].0]);

        assert_eq!(
            refusals(&both, &taken("K", "K"))[0],
            Some(format!(
                "Translate from the screen and History both use {}.",
                combo("K")
            ))
        );
        let after_restart = format!(
            "{} is free after a restart. Until then use the tray menu.",
            combo("K")
        );
        assert_eq!(
            refusals(&both, &taken("K", "Z"))[..2],
            [
                Some(after_restart),
                Some(format!(
                    "{} is free after a restart. Until then this action works in the picker only.",
                    combo("K")
                ))
            ]
        );
    }

    /// Conflicts are found on the keys that are registered.
    #[test]
    fn an_action_registers_the_keys_that_are_compared() {
        let shortcut = |modifier: &str, option| ActionHotkey {
            modifier: modifier.into(),
            option,
            shift: true,
            key: "K".into(),
        };
        let id = |s: &ActionHotkey| action_hotkey(s).unwrap().id();
        assert_eq!(id(&shortcut("alt", true)), id(&shortcut("alt", false)));
        assert_ne!(id(&shortcut("ctrl", true)), id(&shortcut("ctrl", false)));
        let outcome = register_binding(
            HotkeyBinding {
                shift: true,
                ..binding("cmd", "K", true)
            },
            |_| Ok::<(), &str>(()),
        );
        assert_eq!(outcome.id, Some(id(&shortcut("cmd", true))));
        assert!(action_hotkey(&shortcut("hyper", true)).is_none());
    }
}
