//! Control gallery: every shared component (`src/ui/widgets.rs`) and the
//! restyled stock widgets at rest / hover / pressed / focus / disabled,
//! in dark and light, rendered to PNG for design review.
//!
//! Ignored by default (needs a GPU adapter). Run with:
//!   SHOT_DIR=/some/dir cargo test --test kittest_gallery -- --ignored --nocapture
//!
//! Unlike the window screenshots this harness does NOT allow missing
//! glyphs: any tofu in UI chrome fails the test (design plan §8).
//!
//! A non-ignored smoke test also drives the widgets through the
//! AccessKit tree (roles, names, states, focus order) without a GPU.

use std::path::PathBuf;

use clipt9n::ui::theme::{self, text, ThemePref};
use clipt9n::ui::widgets::{self, Icon, Kind, Tone, VisualState};
use egui::{Id, Vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::Harness;

fn out_dir() -> PathBuf {
    let dir = std::env::var("SHOT_DIR").unwrap_or_else(|_| "target/screenshots/gallery".into());
    let p = PathBuf::from(dir);
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Dark,
    Light,
}

impl Mode {
    fn pref(self) -> ThemePref {
        match self {
            Mode::Dark => ThemePref::Dark,
            Mode::Light => ThemePref::Light,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Mode::Dark => "dark",
            Mode::Light => "light",
        }
    }
}

const STATES: [(VisualState, &str); 5] = [
    (VisualState::Rest, "Rest"),
    (VisualState::Hover, "Hover"),
    (VisualState::Pressed, "Pressed"),
    (VisualState::Focus, "Focus"),
    (VisualState::Disabled, "Disabled"),
];

/// Draw `f` once per state column, forcing that visual state.
fn state_row(ui: &mut egui::Ui, label: &str, mut f: impl FnMut(&mut egui::Ui, usize)) {
    let p = theme::palette(ui);
    ui.label(text::small(label).color(p.ink_3));
    for (i, (state, _)) in STATES.iter().enumerate() {
        widgets::force_visual_state(ui.ctx(), Some(*state));
        ui.add_enabled_ui(*state != VisualState::Disabled, |ui| {
            ui.horizontal(|ui| f(ui, i));
        });
        widgets::force_visual_state(ui.ctx(), None);
    }
    ui.end_row();
}

fn harness<'a>(mode: Mode, size: Vec2, mut draw: impl FnMut(&mut egui::Ui) + 'a) -> Harness<'a> {
    Harness::builder()
        .with_size(size)
        .with_pixels_per_point(2.0)
        .wgpu()
        .build_ui(move |ui| {
            theme::install_with(ui.ctx(), mode.pref());
            let p = theme::palette(ui);
            let full = ui.ctx().content_rect();
            ui.ctx()
                .layer_painter(egui::LayerId::background())
                .rect_filled(full, 0.0, p.surface);
            draw(ui);
        })
}

fn save(h: &mut Harness<'_>, name: &str) {
    let img = h.render().expect("render");
    let path = out_dir().join(format!("{name}.png"));
    img.save(&path).unwrap();
    eprintln!("wrote {}", path.display());
}

fn gallery(ui: &mut egui::Ui) {
    let p = theme::palette(ui);
    ui.add_space(4.0);
    ui.label(text::display("Control gallery").color(p.ink));
    ui.label(text::small("Every shared component in each visual state.").color(p.ink_3));
    ui.add_space(8.0);

    egui::Grid::new("states")
        .num_columns(STATES.len() + 1)
        .spacing([16.0, 14.0])
        .min_col_width(150.0)
        .show(ui, |ui| {
            ui.label("");
            for (_, name) in STATES {
                ui.label(text::caption_strong(name).color(p.ink_3));
            }
            ui.end_row();

            state_row(ui, "Primary", |ui, _| {
                widgets::button(ui, Kind::Primary, "Translate", None);
            });
            state_row(ui, "Primary + icon", |ui, _| {
                widgets::button(ui, Kind::Primary, "Copy", Some(Icon::Copy));
            });
            state_row(ui, "Secondary", |ui, _| {
                widgets::button(ui, Kind::Secondary, "Cancel", None);
            });
            state_row(ui, "Ghost + icon", |ui, _| {
                widgets::button(ui, Kind::Ghost, "Edit", Some(Icon::Pencil));
            });
            state_row(ui, "Danger", |ui, _| {
                widgets::button(ui, Kind::Danger, "Delete", Some(Icon::Trash));
            });
            state_row(ui, "Icon button", |ui, _| {
                widgets::icon_button(ui, Icon::Plus, "Add entry");
                widgets::icon_button(ui, Icon::Trash, "Delete entry");
            });
            state_row(ui, "Checkbox", |ui, _| {
                let mut a = false;
                widgets::checkbox(ui, &mut a, "Off");
            });
            state_row(ui, "Checkbox on", |ui, _| {
                let mut a = true;
                widgets::checkbox(ui, &mut a, "On");
            });
            state_row(ui, "Segmented", |ui, i| {
                let mut v = 1u8;
                ui.push_id(i, |ui| {
                    widgets::segmented(ui, &mut v, &[(0, "System"), (1, "Dark"), (2, "Light")]);
                });
            });
            state_row(ui, "Search", |ui, i| {
                ui.set_width(150.0);
                let mut q = if i % 2 == 0 {
                    String::new()
                } else {
                    "rechnung".into()
                };
                widgets::search_field(ui, &mut q, Id::unique(("gallery-search", i)));
            });
        });

    ui.add_space(12.0);
    ui.separator();
    ui.add_space(4.0);

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::section(ui, "Key caps", Some("macOS symbols, text forms elsewhere."));
        ui.horizontal(|ui| {
            for k in [
                "Cmd+Enter",
                "Shift+Enter",
                "Opt+Up",
                "Esc",
                "Cmd+F",
                "Backspace",
            ] {
                widgets::kbd_for(ui, k, true);
            }
        });
        ui.horizontal(|ui| {
            for k in ["Cmd+Enter", "Shift+Enter", "Alt+Up", "Esc"] {
                widgets::kbd_for(ui, k, false);
            }
        });
        ui.add_space(8.0);
        widgets::section(ui, "Pills", None);
        ui.horizontal(|ui| {
            widgets::pill(ui, Tone::Neutral, "DE → EN");
            widgets::pill(ui, Tone::Accent, "Default");
            widgets::pill(ui, Tone::Good, "Verified");
            widgets::pill(ui, Tone::Warn, "Unsaved");
            widgets::pill(ui, Tone::Bad, "Failed");
        });
        ui.add_space(8.0);
        widgets::section(ui, "Icons", Some("Painted vectors at 16 and 24 pt."));
        for size in [16.0, 24.0] {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for i in Icon::ALL {
                    widgets::icon(ui, i, size, p.ink_2);
                }
            });
        }
        ui.horizontal(|ui| {
            widgets::icon(ui, Icon::Check, 16.0, p.good);
            widgets::icon(ui, Icon::Warning, 16.0, p.warn);
            widgets::icon(ui, Icon::X, 16.0, p.bad);
            widgets::icon(ui, Icon::Lock, 16.0, p.accent_text);
        });

        let ui = &mut cols[1];
        widgets::section(ui, "Banners", None);
        widgets::banner(
            ui,
            Tone::Neutral,
            "History is stored encrypted on this Mac.",
        );
        widgets::banner(ui, Tone::Good, "Key verified. You're ready to translate.");
        widgets::banner(
            ui,
            Tone::Warn,
            "The glossary changed on disk since you opened it.",
        );
        widgets::banner(
            ui,
            Tone::Bad,
            "The provider rejected the API key (401). Re-enter it in Setup.",
        );
        widgets::banner(
            ui,
            Tone::Accent,
            "Shift+Enter opens a preview before copying.",
        );
    });

    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);

    ui.columns(2, |cols| {
        let ui = &mut cols[0];
        widgets::section(
            ui,
            "Field rows",
            Some("132 pt label column; help under the control."),
        );
        let mut model = String::from("claude-sonnet-4-5");
        widgets::field_row(
            ui,
            "Model",
            Some("Any model id your provider accepts."),
            |ui| ui.add(egui::TextEdit::singleline(&mut model).desired_width(220.0)),
        );
        let mut base = String::new();
        widgets::field_row(ui, "Base URL", None, |ui| {
            ui.add(
                egui::TextEdit::singleline(&mut base)
                    .hint_text("https://api.anthropic.com")
                    .desired_width(220.0),
            )
        });
        let mut sel = "Anthropic";
        widgets::field_row(ui, "Provider", None, |ui| {
            egui::ComboBox::from_id_salt("prov")
                .selected_text(sel)
                .width(220.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut sel, "Anthropic", "Anthropic");
                    ui.selectable_value(&mut sel, "OpenAI", "OpenAI");
                })
                .response
        });
        let mut theme_v = 0u8;
        widgets::field_row(
            ui,
            "Appearance",
            Some("Follows the system by default."),
            |ui| {
                widgets::segmented(
                    ui,
                    &mut theme_v,
                    &[(0, "System"), (1, "Dark"), (2, "Light")],
                )
            },
        );
        let mut on = true;
        widgets::field_row(ui, "Behavior", None, |ui| {
            widgets::checkbox(ui, &mut on, "Show preview before copying")
        });

        let ui = &mut cols[1];
        widgets::section(ui, "Empty state", None);
        egui::Frame::new()
            .fill(p.surface_2)
            .stroke(egui::Stroke::new(1.0, p.border_soft))
            .corner_radius(theme::RADIUS_CARD)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                widgets::empty_state(
                    ui,
                    Icon::Book,
                    "No glossary entries yet",
                    "Add a term and its translation; matches are injected into every prompt.",
                );
            });
        ui.add_space(8.0);
        widgets::section(
            ui,
            "Scroll area",
            Some("Solid scrollbar, visible when content overflows."),
        );
        egui::Frame::new()
            .stroke(egui::Stroke::new(1.0, p.border_soft))
            .corner_radius(theme::RADIUS_CARD)
            .inner_margin(8)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(70.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for i in 1..=8 {
                            ui.label(text::body(format!("History row {i}")).color(p.ink_2));
                        }
                    });
            });
    });
}

/// A transient-window mock: header + body + footer.
fn window_mock(ui: &mut egui::Ui) {
    let p = theme::palette(ui);
    widgets::header(ui, "Translate", Some("German detected · 98 chars"), |ui| {
        widgets::pill(ui, Tone::Neutral, "DE → EN");
    });
    widgets::with_footer(
        ui,
        &[
            ("Enter", "Run slot"),
            ("Shift+Enter", "Preview"),
            ("Esc", "Close"),
        ],
        |ui| {
            egui::Frame::new().inner_margin(16).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(text::title("Slots").color(p.ink));
                ui.label(
                    text::body("Body content is laid out in the height left above the footer.")
                        .color(p.ink_2),
                );
                ui.add_space(8.0);
                let mut q = String::new();
                widgets::search_field(ui, &mut q, Id::unique("mock-search"));
            });
        },
        |ui| {
            widgets::button(ui, Kind::Secondary, "Cancel", None);
            widgets::button(ui, Kind::Primary, "Run", None);
        },
    );
}

#[test]
#[ignore = "renders PNGs for design review; needs a GPU adapter"]
fn render_control_gallery() {
    for mode in [Mode::Dark, Mode::Light] {
        let mut h = harness(mode, Vec2::new(1480.0, 1400.0), |ui| {
            egui::Frame::new().inner_margin(16).show(ui, gallery);
        });
        h.run_steps(4);
        save(&mut h, &format!("gallery_{}", mode.name()));

        // Real (not forced) interaction paths: keyboard focus via Tab and
        // pointer hover, in a transient-window mock.
        let mut h = harness(mode, Vec2::new(520.0, 260.0), window_mock);
        h.run_steps(3);
        save(&mut h, &format!("window_{}_rest", mode.name()));
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        h.get_by_label("Run").hover();
        h.run_steps(2);
        save(&mut h, &format!("window_{}_focus_hover", mode.name()));

        // Confirm modal: focus lands on the safe action.
        let mut h = harness(mode, Vec2::new(520.0, 300.0), |ui| {
            window_mock(ui);
            widgets::confirm_modal(
                ui.ctx(),
                Id::unique("gallery-confirm"),
                &widgets::Confirm {
                    title: "Discard changes?",
                    body: "Your edits to the glossary haven't been saved.",
                    confirm: "Discard",
                    cancel: "Keep editing",
                    danger: true,
                },
            );
        });
        h.run_steps(4);
        save(&mut h, &format!("modal_{}", mode.name()));
    }
}

/// GPU-free: the components expose role, name and state to AccessKit, the
/// footer registers after the body, and the modal focuses the safe action.
#[test]
fn widgets_expose_accessibility_and_focus_order() {
    let mut checked = false;
    let mut seg = 0u8;
    let mut h = Harness::builder()
        .with_size(Vec2::new(520.0, 400.0))
        .build_ui(move |ui| {
            theme::install_with(ui.ctx(), ThemePref::Light);
            widgets::with_footer(
                ui,
                &[("Esc", "Close")],
                |ui| {
                    widgets::checkbox(ui, &mut checked, "Show preview");
                    widgets::segmented(ui, &mut seg, &[(0, "System"), (1, "Dark")]);
                    widgets::banner(ui, Tone::Bad, "Key rejected");
                },
                |ui| {
                    widgets::button(ui, Kind::Secondary, "Cancel", None);
                    widgets::button(ui, Kind::Primary, "Save", Some(Icon::Check));
                },
            );
        });
    h.run_steps(3);

    let cb = h.get_by_label("Show preview");
    assert_eq!(cb.accesskit_node().role(), egui::accesskit::Role::CheckBox);
    cb.click();
    h.run_steps(2);
    assert_eq!(
        h.get_by_label("Show preview").accesskit_node().toggled(),
        Some(egui::accesskit::Toggled::True)
    );
    assert_eq!(
        h.get_by_label("Save").accesskit_node().role(),
        egui::accesskit::Role::Button
    );
    let banner = h.get_by_label("Key rejected");
    assert_eq!(banner.accesskit_node().role(), egui::accesskit::Role::Alert);
    assert_eq!(
        banner.accesskit_node().live(),
        egui::accesskit::Live::Polite
    );

    // Tab order: body (checkbox, segments) → footer (Cancel, Save).
    let mut order = Vec::new();
    for _ in 0..5 {
        h.key_press(egui::Key::Tab);
        h.run_steps(1);
        if let Some(n) = h.query_by(|n| n.is_focused()) {
            order.push(n.accesskit_node().label().unwrap_or_default());
        }
    }
    assert_eq!(order, ["Show preview", "System", "Dark", "Cancel", "Save"]);
}

#[test]
fn confirm_modal_defaults_focus_to_safe_action() {
    let mut h = Harness::builder()
        .with_size(Vec2::new(520.0, 300.0))
        .build_ui(|ui| {
            theme::install_with(ui.ctx(), ThemePref::Dark);
            widgets::confirm_modal(
                ui.ctx(),
                Id::unique("confirm"),
                &widgets::Confirm {
                    title: "Discard changes?",
                    body: "Unsaved edits will be lost.",
                    confirm: "Discard",
                    cancel: "Keep editing",
                    danger: true,
                },
            );
        });
    h.run_steps(3);
    assert!(h.get_by_label("Keep editing").is_focused());
}
