//! What a window hands to the clipboards of the system.

use egui_kittest::Harness;

/// What the window hands to a clipboard while all of the focused field is
/// selected, copied and cut.
pub fn handed_out(harness: &mut Harness<'static>) -> Vec<egui::OutputCommand> {
    let select_all = egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    };
    let mut handed_out = Vec::new();
    for event in [select_all, egui::Event::Copy, egui::Event::Cut] {
        harness.event(event);
        // Only the last pass can be looked at, and each event gets its own.
        for _ in 0..3 {
            harness.step();
            let output = &harness.output().platform_output;
            handed_out.extend(output.commands.iter().cloned());
        }
    }
    handed_out
}
