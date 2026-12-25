//! Layout regression: no two interactive controls in a transient window
//! overlap, at every supported width (460 / 480 / 520 pt) and at 100% and
//! 125% zoom. Overlapping hit areas mean a pointer click on one control
//! can fire its neighbour (round-4 P0: clicking Retry on a held card
//! fired Discard and dropped the request).
//!
//! 125% zoom is modelled as the same window in 1.25x fewer points — the
//! layout egui computes for a zoomed window.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use clipt9n::config::Config;
use clipt9n::ui;
use clipt9n::ui::held::{
    HeldItemView, HeldListModel, HeldListOutcome, ProblemModel, ProblemOutcome, ProblemPrimary,
};
use egui::accesskit::Role;
use egui::{Rect, Vec2};
use egui_kittest::kittest::{by, NodeT, Queryable};
use egui_kittest::Harness;

#[path = "common/memory.rs"]
mod memory;

const WIDTHS: [f32; 3] = [460.0, 480.0, 520.0];
const ZOOMS: [f32; 2] = [1.0, 1.25];

fn is_interactive(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::DefaultButton
            | Role::CheckBox
            | Role::Switch
            | Role::RadioButton
            | Role::TextInput
            | Role::MultilineTextInput
            | Role::SearchInput
            | Role::ComboBox
            | Role::Link
            | Role::Slider
            | Role::SpinButton
            | Role::Tab
            | Role::ListBoxOption
            | Role::MenuItem
    )
}

/// Every interactive node's visible rect (clipped to the window) with
/// its role and label, skipping nodes scrolled fully out of view.
type Hit = (String, String, Rect, Vec<String>);

/// Every interactive AccessKit node with the hit area egui actually uses
/// for it: AccessKit bounds are unclipped, so each node is paired with
/// the largest of egui's interact rects (already clipped to scroll
/// viewports, disabled widgets excluded) that lies inside its bounds.
/// Nodes with no hit area (scrolled out, disabled) are skipped.
fn interactive_rects(harness: &Harness<'_>, window: Rect) -> Vec<Hit> {
    let nodes: Vec<_> = harness
        .root()
        .children_recursive()
        .filter(|n| {
            let ak = n.accesskit_node();
            is_interactive(ak.role()) && !ak.is_hidden()
        })
        .collect();
    // Each egui hit rect belongs to the smallest interactive node whose
    // (unclipped) bounds contain it.
    let mut owned: Vec<Vec<Rect>> = vec![Vec::new(); nodes.len()];
    for h in harness.ctx.interactive_rects_last_pass() {
        let owner = nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.rect().expand(0.5).contains_rect(h))
            .min_by(|(_, a), (_, b)| a.rect().area().total_cmp(&b.rect().area()));
        if let Some((i, _)) = owner {
            owned[i].push(h);
        }
    }
    let mut out = Vec::new();
    for (node, hits) in nodes.iter().zip(owned) {
        let ak = node.accesskit_node();
        let full = node.rect();
        let Some(r) = hits
            .iter()
            .map(|h| h.intersect(window))
            .filter(|h| h.width() > 0.5 && h.height() > 0.5)
            .max_by(|a, b| a.area().total_cmp(&b.area()))
        else {
            continue;
        };
        // Scrolled vertically out of view is fine; pushed off the side of
        // the window is not (the control can't be clicked at all).
        assert!(
            full.left() >= window.left() - 0.5 && full.right() <= window.right() + 0.5,
            "{:?} {:?} at {full:?} runs off the {window:?} window",
            ak.role(),
            ak.label()
        );
        let mut ancestors = Vec::new();
        let mut p = node.parent();
        while let Some(n) = p {
            ancestors.push(format!("{:?}", n.accesskit_node().id()));
            p = n.parent();
        }
        let label = ak.label().unwrap_or_default();
        out.push((
            format!("{:?}", ak.id()),
            format!("{:?} {:?}", ak.role(), label),
            r,
            ancestors,
        ));
    }
    out
}

/// Panic naming the first pair of interactive controls whose hit areas
/// overlap (a 0.5pt tolerance for shared hairline edges).
fn assert_no_overlap(harness: &Harness<'_>, window: Rect, ctx: &str) {
    let nodes = interactive_rects(harness, window);
    assert!(!nodes.is_empty(), "{ctx}: no interactive nodes found");
    for (i, (id_a, a, ra, _)) in nodes.iter().enumerate() {
        for (_, b, rb, anc_b) in &nodes[i + 1..] {
            if anc_b.contains(id_a) {
                continue; // nested (e.g. a row containing its own button)
            }
            let ov = ra.intersect(*rb);
            assert!(
                ov.width() <= 0.5 || ov.height() <= 0.5,
                "{ctx}: {a} at {ra:?} overlaps {b} at {rb:?}"
            );
        }
    }
}

fn harness_at<'a>(size: Vec2, mut draw: impl FnMut(&mut egui::Ui) + 'a) -> Harness<'a> {
    let mut h = Harness::builder()
        .with_context_setup(ui::theme::install)
        .with_size(size)
        .build_ui(move |ui| {
            let rect = ui.ctx().content_rect();
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.set_clip_rect(rect);
            draw(&mut child);
        });
    for _ in 0..4 {
        h.run_steps(1);
    }
    h
}

/// Run `draw` at every width × zoom and assert no overlap.
fn check_view(name: &str, height: f32, draw: impl FnMut(&mut egui::Ui) + Clone) {
    for w in WIDTHS {
        for zoom in ZOOMS {
            let size = Vec2::new(w, height) / zoom;
            let h = harness_at(size, draw.clone());
            let window = Rect::from_min_size(egui::Pos2::ZERO, size);
            assert_no_overlap(&h, window, &format!("{name} @ {w}pt x{zoom}"));
        }
    }
}

fn held_items() -> Vec<HeldItemView> {
    let item = |id: u64, problem: bool, settings: bool, status: &str, action: &str| HeldItemView {
        id,
        status: status.into(),
        action_label: action.into(),
        snippet: "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist.".into(),
        is_problem: problem,
        check: status == "Check result",
        stopped: false,
        can_retry: problem,
        can_open_settings: settings,
        destination: "sends to https://llm-gateway.platform.internal.example.com:8443".into(),
    };
    vec![
        item(5, true, true, "Key rejected", "Translate to English"),
        item(4, false, false, "Result ready", "Fix grammar"),
        item(3, true, false, "Request failed", "Rewrite"),
        item(2, true, true, "Endpoint not found", "Summarize in German"),
    ]
}

fn problem(primary: ProblemPrimary, origin_change: bool) -> ProblemModel {
    ProblemModel {
        action_label: "Translate to English".into(),
        snippet: "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist.".into(),
        cause: "api.anthropic.com rejected the API key".into(),
        primary: Some(primary),
        can_retry: true,
        retry_line: "Retry Translate to English — sends to api.anthropic.com".into(),
        origin_change: origin_change
            .then(|| "The provider changed from a.example.com to b.example.com".into()),
        kept_line: None,
        stopped: false,
        status: Some("Copied the original text".into()),
        item_id: 1,
    }
}

#[test]
fn held_list_controls_never_overlap() {
    let model = HeldListModel {
        items: held_items(),
        expanded: false,
    };
    check_view("held list", 560.0, move |ui| {
        let _ = ui::held::draw_list(ui, &model);
    });
}

#[test]
fn problem_view_controls_never_overlap() {
    for primary in [ProblemPrimary::OpenSettings, ProblemPrimary::Retry] {
        for origin in [false, true] {
            let model = problem(primary, origin);
            check_view(&format!("problem {primary:?}"), 380.0, move |ui| {
                let _ = ui::held::draw_problem(ui, &model);
            });
        }
    }
}

#[test]
fn other_transient_views_never_overlap() {
    let qm = ui::held::QuitModel {
        body: "Quit and discard 2 held results or failed requests?".into(),
    };
    check_view("quit", 200.0, move |ui| {
        let _ = ui::held::draw_quit(ui, &qm);
    });

    let tm = ui::tray_modal::TrayHideModel {
        hotkey_display: Some("Cmd+Option+T".into()),
    };
    check_view("tray hide", 220.0, move |ui| {
        let _ = ui::tray_modal::draw(ui, &tm);
    });

    let rm = ui::result::ResultModel {
        result_text: "Good morning. Please send me the invoice as soon as it is ready.".into(),
        action_label: "Translate to English".into(),
        source_char_count: 98,
        source_text: "Guten Morgen. Bitte sende mir die Rechnung.".into(),
        banner: Some(ui::result::COPY_FAILED.into()),
        can_close_banner: false,
        check: None,
        item_id: 1,
        original: false,
        tools: None,
        memory: Default::default(),
    };
    check_view("review", 380.0, move |ui| {
        let _ = ui::result::draw(ui, &mut rm.clone());
    });

    let tr = ui::translating::TranslatingModel {
        overlay_label: "Translating to English…".into(),
        provider_model: "Anthropic · claude-sonnet-4-5".into(),
        elapsed: Duration::from_millis(1400),
        reduced_motion: true,
        progress: Default::default(),
    };
    check_view("translating", 176.0, move |ui| {
        let _ = ui::translating::draw(ui, &tr);
    });

    let long = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(80);
    for (origin_change, replace) in [
        (None, false),
        (None, true),
        (
            Some(("a.example.com".into(), "b.example.com".into())),
            false,
        ),
    ] {
        let sm = ui::size_confirm::SizeConfirmModel {
            char_count: long.chars().count(),
            preview: ui::size_confirm::format_preview(&long),
            action_label: "Translate to English".into(),
            destination: "api.anthropic.com".into(),
            review: true,
            source: ui::prompt::SourceKind::Selection,
            replaces: replace,
            refines: false,
            large: true,
            parts: None,
            origin_change,
            examples: 0,
            confirm_id: 0,
        };
        check_view("size confirm", 340.0, move |ui| {
            let _ = ui::size_confirm::draw(ui, &sm);
        });
    }

    let cp = ui::custom_prompt::CustomPromptModel {
        clipboard_text: "Guten Morgen. Bitte sende mir die Rechnung.".into(),
        instruction: "Make this more formal".into(),
        focus_textarea_next_frame: false,
        review: true,
        destination: "api.anthropic.com".into(),
        notice: Some("Your instruction was kept".into()),
        ..Default::default()
    };
    check_view("custom", ui::custom_prompt::SIZE.y, move |ui| {
        let mut cp = cp.clone();
        let _ = ui::custom_prompt::draw(ui, &mut cp);
    });

    let cfg = Config::default();
    let model = ui::prompt::PromptModel {
        clipboard_text: "Guten Morgen. Bitte sende mir die Rechnung.".into(),
        detected_lang: Some("de".into()),
        last_slot: Some(1),
        ..Default::default()
    };
    check_view("picker", 480.0, move |ui| {
        let _ = ui::prompt::draw_with_held(ui, &cfg, &model, Some("Held (2)"), None, &mut None);
    });
}

#[test]
fn screen_text_views_never_overlap() {
    use clipt9n::screen_text::{Install, ScreenProblem, ScreenTextError, System};
    let cfg = Config::default();
    let text = "Der Aufzug ist heute außer Betrieb. Bitte die Treppe benutzen.\n".repeat(12);
    let picker = ui::prompt::PromptModel {
        clipboard_text: text,
        source_kind: ui::prompt::SourceKind::Screen,
        source_note: Some("Some words were hard to read. Check them before you send.".into()),
        ..Default::default()
    };
    let empty = ui::prompt::PromptModel {
        clipboard_offer: true,
        notice: Some("No text selected".into()),
        ..Default::default()
    };
    // The longest message, and the one with the most buttons.
    let problems = [
        (
            ScreenTextError::NoCaptureTool(Install {
                what: "grim and slurp".into(),
                command: Some("sudo apt install grim slurp".into()),
            }),
            System::Linux,
        ),
        (ScreenTextError::NoAccess, System::MacOs),
        (ScreenTextError::NoLanguages, System::Windows),
    ];
    let problems = problems.map(|(error, system)| ui::prompt::PromptModel {
        screen_problem: ScreenProblem::new(&error, system, true),
        notice: Some("Command copied.".into()),
        ..Default::default()
    });
    for model in [picker, empty].into_iter().chain(problems) {
        // Down to the smallest window the picker lays out.
        for height in [560.0, 480.0, 300.0, 170.0] {
            let (cfg, model) = (cfg.clone(), model.clone());
            check_view("screen text", height, move |ui| {
                let held = Some("Held (2)");
                let _ = ui::prompt::draw_with_held(ui, &cfg, &model, held, None, &mut None);
            });
        }
    }
    let mut model = ui::screen_text::SourceEditModel {
        text: "Der Aufzug ist heute außer Betrieb.\n".repeat(40),
        focus: true,
        ..Default::default()
    };
    check_view("edit text", ui::custom_prompt::SIZE.y, move |ui| {
        let _ = ui::screen_text::draw_editor(ui, &mut model);
    });
    check_view("reading", 176.0, move |ui| {
        let _ = ui::screen_text::draw_reading(ui, Duration::from_secs(3), true);
    });
}

/// The reported P0, end to end: a pointer click at the centre of each
/// held-card button fires that button — never its neighbour.
#[test]
fn pointer_clicks_on_held_card_buttons_hit_the_button_under_the_pointer() {
    for w in WIDTHS {
        for zoom in ZOOMS {
            let size = Vec2::new(w, 420.0) / zoom;
            for (label, want) in [
                ("Retry", HeldListOutcome::Retry(5)),
                ("Open Settings", HeldListOutcome::OpenSettings(5)),
                ("Discard", HeldListOutcome::Discard(5)),
                ("Show", HeldListOutcome::Show(5)),
            ] {
                let model = HeldListModel {
                    items: held_items()[..1].to_vec(),
                    expanded: false,
                };
                let out = Arc::new(Mutex::new(None));
                let o = Arc::clone(&out);
                let mut h = harness_at(size, move |ui| {
                    if let Some(x) = ui::held::draw_list(ui, &model) {
                        *o.lock().unwrap() = Some(x);
                    }
                });
                h.get(by().role(Role::Button).label(label)).click();
                h.run();
                assert_eq!(
                    *out.lock().unwrap(),
                    Some(want),
                    "{label} @ {w}pt x{zoom}: pointer click fired the wrong action"
                );
            }
        }
    }
}

#[test]
fn pointer_click_on_problem_retry_fires_retry() {
    for w in WIDTHS {
        for zoom in ZOOMS {
            let size = Vec2::new(w, 380.0) / zoom;
            let model = problem(ProblemPrimary::OpenSettings, true);
            let out = Arc::new(Mutex::new(None));
            let o = Arc::clone(&out);
            let mut h = harness_at(size, move |ui| {
                if let Some(x) = ui::held::draw_problem(ui, &model) {
                    *o.lock().unwrap() = Some(x);
                }
            });
            h.get(by().role(Role::Button).label("Retry")).click();
            h.run();
            assert_eq!(
                *out.lock().unwrap(),
                Some(ProblemOutcome::Retry),
                "@ {w}pt x{zoom}"
            );
        }
    }
}

/// Sibling audit: the editor windows at their 480×420 minimum (and 125%
/// zoom of it) and at their default size.
#[test]
fn editor_windows_controls_never_overlap() {
    use ui::settings::SettingsTab;
    let check_editor = |name: &str, default: Vec2, draw: &dyn Fn(&mut egui::Ui)| {
        for (size, zoom) in [
            (Vec2::new(480.0, 420.0), 1.0),
            (Vec2::new(480.0, 420.0), 1.25),
            (default, 1.0),
            (default, 1.25),
        ] {
            let size = size / zoom;
            let h = harness_at(size, draw);
            let window = Rect::from_min_size(egui::Pos2::ZERO, size);
            assert_no_overlap(&h, window, &format!("{name} @ {size:?} x{zoom}"));
        }
    };
    for tab in SettingsTab::all() {
        let mut cfg = Config::default();
        cfg.provider.api_key.source = "keychain".into();
        let m = ui::settings::SettingsModel {
            original: cfg.clone(),
            cfg,
            tab,
            key_storage: ui::settings::KeyStorage::Keychain,
            keychain_available: true,
            has_stored_key: true,
            config_path_display: "~/Library/Application Support/x/config.toml".into(),
            ..Default::default()
        };
        check_editor(
            &format!("settings {tab:?}"),
            ui::settings::SETTINGS_INNER_SIZE,
            &move |ui| {
                let mut m = m.clone();
                let _ = ui::settings::draw(ui, &mut m);
            },
        );
    }
    // The Actions page with each kind of row open.
    let toml = "[[action]]\nid = \"slot_3\"\n\
                [[action]]\nid = \"custom\"\n\
                [[action]]\nid = \"a\"\nname = \"Kundenmail\"\ndoes = \"translate\"\n\
                language = \"German\"\nprovider = \"openai\"\n\
                hotkey = { modifier = \"cmd\", option = true, shift = true, key = \"K\" }\n\
                [[action]]\nid = \"b\"\nname = \"Bullet points\"\ndoes = \"instruction\"\n\
                instruction = \"Summarize the text.\"\noutput = \"review\"\n\
                [[action]]\nid = \"c\"\ndoes = \"sing\"\n\
                [[connection]]\ntype = \"openai\"\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(clipt9n::actions::FILE), toml).unwrap();
    let main = ui::settings::SettingsModel::default().cfg;
    let list = clipt9n::actions::Actions::load(dir.path(), &main).actions;
    let openai = list.connection("openai").unwrap();
    let failed = clipt9n::config::ConnectionId::new(openai, &openai.api_key.source);
    // The last round is the connection, with what is said about its key.
    for row in 0..6 {
        let mut m = ui::settings::SettingsModel {
            tab: SettingsTab::Actions,
            ..Default::default()
        };
        let loaded = clipt9n::actions::Actions::load(dir.path(), &m.cfg);
        m.actions = ui::settings::ActionsForm::new(loaded);
        m.actions.open_row(row);
        let mail = m.actions.list().entry("a").unwrap().usable_hotkey();
        m.actions.refused = vec![mail.unwrap().native().unwrap()];
        if row == 5 {
            let banner = "There is no API key for api.openai.com yet.".to_string();
            assert!(m.actions.repair(&failed, banner, true));
        }
        check_editor(
            &format!("settings Actions, row {row}"),
            ui::settings::SETTINGS_INNER_SIZE,
            &move |ui| {
                let mut m = m.clone();
                let _ = ui::settings::draw(ui, &mut m);
            },
        );
    }
    let entries = vec![clipt9n::glossary::GlossaryEntry {
        source: "Rechnung".into(),
        target: "invoice".into(),
        languages: vec!["de->en".into()],
        note: Some("Finance team preference".into()),
    }];
    let mut gm = ui::glossary::GlossaryModel {
        original: entries.clone(),
        entries,
        path_display: "~/glossary.toml".into(),
        ..Default::default()
    };
    for editing in [false, true] {
        if editing {
            ui::glossary::begin_editing(&mut gm, 0);
        }
        let gm = gm.clone();
        check_editor("glossary", ui::glossary::GLOSSARY_INNER_SIZE, &move |ui| {
            let mut gm = gm.clone();
            let _ = ui::glossary::draw(ui, &mut gm);
        });
    }
    let mut tpl = ui::templates::TemplatesModel {
        dir_display: "~/templates/".into(),
        ..Default::default()
    };
    tpl.slots[1].override_present = true;
    tpl.slots[3].load_error = Some("reading custom.j2: permission denied".into());
    check_editor(
        "templates",
        ui::templates::TEMPLATES_INNER_SIZE,
        &move |ui| {
            let mut t = tpl.clone();
            let _ = ui::templates::draw(ui, &mut t);
        },
    );
    let now = 1_700_000_000;
    let entries: Vec<_> = (1..=4)
        .map(|id| clipt9n::history::store::HistoryEntry {
            id,
            created_at: now - id * 600,
            action: "translate".into(),
            source_lang: Some("de".into()),
            target_lang: Some("en".into()),
            char_count: 20,
            source: Some(zeroize::Zeroizing::new(
                "Bitte sende mir die Rechnung.".into(),
            )),
            result: Some(zeroize::Zeroizing::new(
                "Please send me the invoice.".into(),
            )),
        })
        .collect();
    let hm = ui::history::HistoryModel {
        entries,
        selected_id: Some(1),
        ..Default::default()
    };
    check_editor("history", Vec2::new(720.0, 580.0), &move |ui| {
        let mut m = hm.clone();
        let _ = ui::history::draw(ui, &mut m);
    });
    let texts = [("Frist", "Notice", true), ("Kaution", "Deposit", false)];
    let mut memory = memory::stored(&texts);
    for deleted in [0, 3] {
        memory.deleted = deleted;
        let memory = memory.clone();
        check_editor("memory", Vec2::new(720.0, 640.0), &move |ui| {
            let _ = ui::memory::draw(ui, &mut memory.clone());
        });
    }
    let setup = ui::setup::SetupWizardModel {
        keychain_available: true,
        ..Default::default()
    };
    check_editor("setup", Vec2::new(560.0, 600.0), &move |ui| {
        let mut m = setup.clone();
        let _ = ui::setup::draw(ui, &mut m);
    });
}

/// Which of several actions asks is said in the title, whatever its length
/// and next to a notice.
#[test]
fn the_window_that_asks_has_the_name_of_its_action() {
    let long = "Reply to the customer in a friendly tone and say when the order will arrive";
    for name in ["Ask me", long] {
        let toml = format!("[[action]]\nid = \"mine\"\nname = \"{name}\"\ndoes = \"ask\"\n");
        let cfg = Config::default();
        let list = clipt9n::actions::Actions::parse(&toml, std::path::Path::new("/c"), &cfg);
        let run = list.unwrap().prepare("mine", &cfg).unwrap();
        let cp = ui::custom_prompt::CustomPromptModel {
            clipboard_text: "Guten Morgen.".into(),
            destination: "api.anthropic.com".into(),
            notice: Some("Your instruction was kept".into()),
            run: Some(Box::new(run)),
            ..Default::default()
        };
        check_view("custom of an action", ui::custom_prompt::SIZE.y, {
            let cp = cp.clone();
            move |ui| {
                let _ = ui::custom_prompt::draw(ui, &mut cp.clone());
            }
        });
        let mut harness = Harness::builder()
            .with_context_setup(ui::theme::install)
            .with_size(ui::custom_prompt::SIZE)
            .allow_missing_glyphs()
            .build_ui(move |ui| {
                let _ = ui::custom_prompt::draw(ui, &mut cp.clone());
            });
        harness.run_steps(3);
        let title = harness.get_by_label(name).rect();
        let notice = harness.get_by_label("Your instruction was kept").rect();
        assert!(title.right() <= notice.left(), "{title:?} {notice:?}");
        assert!(notice.width() > 100.0, "{notice:?}");
    }
}

/// Round-9 finding: after a preset pill click, typing goes straight into
/// the instruction field, appended at the end of the preset's text.
#[test]
fn a_preset_click_returns_focus_to_the_instruction_with_the_caret_at_the_end() {
    let model = Arc::new(Mutex::new(ui::custom_prompt::CustomPromptModel {
        clipboard_text: "Guten Morgen.".into(),
        focus_textarea_next_frame: true,
        destination: "api.anthropic.com".into(),
        ..Default::default()
    }));
    let m = Arc::clone(&model);
    let mut harness = Harness::builder()
        .with_context_setup(ui::theme::install)
        .with_size(ui::custom_prompt::SIZE)
        .allow_missing_glyphs()
        .build_ui(move |ui| {
            let mut m = m.lock().unwrap();
            if let Some(ui::custom_prompt::CustomPromptOutcome::PresetPicked(i)) =
                ui::custom_prompt::draw(ui, &mut m)
            {
                m.apply_preset(i);
            }
        });
    harness.run_steps(3);
    let preset = ui::custom_prompt::PRESETS[3];
    harness.get_by_label(preset).click();
    harness.run_steps(3);
    harness.event(egui::Event::Text(" for a child".into()));
    harness.run_steps(3);
    assert_eq!(
        model.lock().unwrap().instruction,
        format!("{preset} for a child")
    );
}
