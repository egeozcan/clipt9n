//! Menus and combo boxes used with the keyboard alone.

use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{By, NodeT, Queryable};
use egui_kittest::Harness;

fn press(harness: &mut Harness<'static>, key: Key) {
    harness.key_press_modifiers(Modifiers::NONE, key);
    harness.run();
}

/// Label of the control with the focus.
pub fn focused(harness: &Harness<'static>) -> String {
    let mut focused = harness.query_all(By::new().predicate(|node| node.is_focused()));
    let label = focused.next().and_then(|n| {
        let node = n.accesskit_node();
        let by_label = || node.labelled_by().next().and_then(|l| l.value());
        node.label().or_else(by_label)
    });
    label.unwrap_or_default()
}

/// Open the menu of `button` and go to `item` with the arrow keys.
pub fn open_at(harness: &mut Harness<'static>, role: Role, button: &str, item: &str) {
    harness.get_by_role_and_label(role, button).focus();
    harness.run();
    press(harness, Key::Enter);
    assert!(egui::Popup::is_any_open(&harness.ctx), "{button} opens");
    let mut seen = Vec::new();
    for _ in 0..12 {
        if focused(harness) == item {
            return;
        }
        seen.push(focused(harness));
        press(harness, Key::ArrowDown);
    }
    panic!("no {item} in the menu of {button}: {seen:?}");
}

/// The same, and choose it: that closes the menu, like a click.
pub fn choose(harness: &mut Harness<'static>, role: Role, button: &str, item: &str) {
    for key in [Key::Enter, Key::Space] {
        open_at(harness, role, button, item);
        press(harness, key);
        let open = egui::Popup::is_any_open(&harness.ctx);
        assert!(!open, "{button} is still open after {key:?} on {item}");
    }
}
