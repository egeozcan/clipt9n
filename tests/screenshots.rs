//! Renders every window to PNG for visual design review.
//!
//! Ignored by default. Run with:
//!   SHOT_DIR=/some/dir cargo test --test screenshots -- --ignored --nocapture
//!
//! Each screen is drawn with the production theme at 2x pixel density so
//! reviewers see what users see. Not a regression test — no images are
//! compared; the output directory is for humans.
//!
//! The redesigned transient windows (picker, Custom, Translating, Review,
//! Size confirm, Held work, Problem, Quit, tray hide) render in dark and
//! light, each at 100% and 125% zoom (`ctx.set_zoom_factor`), at the
//! size the app asks for. The editor windows still paint with the legacy
//! dark constants and render dark only.

use std::path::PathBuf;
use std::time::Duration;

use clipt9n::checks::{Finding, Issue};
use clipt9n::config::Config;
use clipt9n::glossary::GlossaryEntry;
use clipt9n::history::store::HistoryEntry;
use clipt9n::hotkeys::Runs;
use clipt9n::ui;
use clipt9n::ui::prompt::{GlossaryHit, PromptModel, SourceKind};
use clipt9n::ui::theme::ThemePref;
use egui::Vec2;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use zeroize::Zeroizing;

#[path = "common/memory.rs"]
mod memory_entries;

fn out_dir() -> PathBuf {
    let dir = std::env::var("SHOT_DIR").unwrap_or_else(|_| "target/screenshots".into());
    let p = PathBuf::from(dir);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn prompt_model(hits: Vec<GlossaryHit>) -> PromptModel {
    PromptModel {
        clipboard_text: "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist. \
                         Danke und viele Grüße aus Berlin! Wir sehen uns am Donnerstag im Büro."
            .into(),
        detected_lang: Some("de".into()),
        last_slot: Some(1),
        glossary_hits: hits,
        ..Default::default()
    }
}

/// Run `draw` in a `Ui` covering the whole harness surface (the harness
/// otherwise wraps the closure in a margin), like the app's root `Ui`.
fn full_window(ui: &mut egui::Ui, draw: &mut impl FnMut(&mut egui::Ui)) {
    let rect = ui.ctx().content_rect();
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.set_clip_rect(rect);
    draw(&mut child);
}

/// Shoot a transient window in dark and light, at 100% and 125% zoom.
/// `size` is in egui points (what the app requests); at 125% the image
/// is correspondingly larger, as on screen.
fn shoot_themed(name: &str, size: Vec2, draw: impl FnMut(&mut egui::Ui) + Clone + 'static) {
    for (pref, theme_name) in [(ThemePref::Dark, "dark"), (ThemePref::Light, "light")] {
        for zoom in [1.0_f32, 1.25] {
            let mut draw = draw.clone();
            let suffix = if zoom == 1.0 { "" } else { "_125" };
            let mut h = Harness::builder()
                .with_size(size)
                .with_pixels_per_point(2.0)
                .wgpu()
                .with_context_setup(move |ctx| {
                    ui::theme::install_with(ctx, pref);
                    ctx.set_zoom_factor(zoom);
                })
                .build_ui(move |ui| {
                    ui::theme::install_with(ui.ctx(), pref);
                    full_window(ui, &mut draw);
                });
            h.set_size(size);
            for _ in 0..5 {
                h.run_steps(1);
            }
            let img = h.render().expect("render");
            let path = out_dir().join(format!("{name}_{theme_name}{suffix}.png"));
            img.save(&path).unwrap();
            eprintln!(
                "wrote {} ({}x{})",
                path.display(),
                img.width(),
                img.height()
            );
        }
    }
}

/// A context with the production fonts loaded, for measuring sizes.
fn measuring_ctx() -> egui::Context {
    let ctx = egui::Context::default();
    ui::theme::install(&ctx);
    ctx.run_ui(Default::default(), |_| {})
        .textures_delta
        .clear();
    ctx
}

/// Text from the screen: the picker, every message, and the wait.
fn screen_text_shots(mctx: &egui::Context) {
    use clipt9n::screen_text::{Install, ScreenProblem, ScreenTextError, Stage, System};
    let screen = |text: &str| PromptModel {
        clipboard_text: text.into(),
        detected_lang: Some("de".into()),
        source_kind: SourceKind::Screen,
        last_slot: Some(1),
        ..Default::default()
    };
    let shoot = |name: &str, model: PromptModel, height: Option<f32>| {
        let cfg = Config::default();
        let mut size = ui::prompt::picker_size(mctx, &cfg, &model);
        size.y = height.unwrap_or(size.y);
        shoot_themed(name, size, picker(cfg, model, None));
    };
    let short = "Der Aufzug ist heute außer Betrieb.\nBitte die Treppe benutzen.";
    let long: Vec<String> = (1..=9)
        .map(|n| format!("{n}. Der Aufzug ist heute außer Betrieb, bitte die Treppe benutzen."))
        .collect();
    let noted = PromptModel {
        source_note: Some("Some words were hard to read. Check them before you send.".into()),
        ..screen(&long.join("\n"))
    };
    shoot("20_screen_text", screen(short), None);
    let hinted = PromptModel {
        screen_hint: true,
        ..screen(short)
    };
    shoot("20h_screen_text_hint", hinted, None);
    shoot("20b_screen_text_note", noted.clone(), None);
    shoot("20c_screen_text_480", noted.clone(), Some(480.0));
    shoot("20d_screen_text_170", noted, Some(170.0));
    let large = PromptModel {
        glossary_hits: vec![ui::prompt::GlossaryHit {
            source: "Aufzug".into(),
            target: "lift".into(),
        }],
        ..screen(&long.join("\n").repeat(20))
    };
    shoot("20g_screen_text_large_480", large, Some(480.0));
    shoot("20e_screen_empty_picker", PromptModel::default(), None);
    shoot(
        "20f_screen_no_selection",
        PromptModel {
            notice: Some("No text selected".into()),
            clipboard_offer: true,
            ..Default::default()
        },
        None,
    );

    let maim = Install {
        what: "maim".into(),
        command: Some("sudo apt install maim".into()),
    };
    let languages = || vec!["en".to_string(), "de".to_string()];
    let problems = [
        (
            "nothing",
            ScreenTextError::NothingFound {
                looked_for: languages(),
            },
            System::Linux,
            false,
        ),
        (
            "unreadable",
            ScreenTextError::Unreadable {
                installed: languages(),
            },
            System::Windows,
            false,
        ),
        ("access", ScreenTextError::NoAccess, System::MacOs, false),
        ("access_off", ScreenTextError::NoAccess, System::MacOs, true),
        (
            "tool",
            ScreenTextError::NoCaptureTool(maim),
            System::Linux,
            false,
        ),
        (
            "languages",
            ScreenTextError::NoLanguages,
            System::Windows,
            false,
        ),
        ("timeout", ScreenTextError::TimedOut, System::Linux, false),
        (
            "failed",
            ScreenTextError::Failed(Stage::Capture),
            System::Linux,
            false,
        ),
    ];
    for (name, error, system, asked) in problems {
        let model = PromptModel {
            screen_problem: ScreenProblem::new(&error, system, asked),
            ..Default::default()
        };
        shoot(&format!("21_screen_problem_{name}"), model, None);
    }
    let edit = |text: String| ui::screen_text::SourceEditModel {
        text,
        focus: true,
        ..Default::default()
    };
    for (name, text) in [("short", short.to_string()), ("long", long.join("\n\n"))] {
        let mut model = edit(text);
        shoot_themed(
            &format!("23_screen_edit_{name}"),
            ui::custom_prompt::SIZE,
            move |ui| {
                let _ = ui::screen_text::draw_editor(ui, &mut model);
            },
        );
    }
    shoot_themed("22_screen_reading", Vec2::new(520.0, 176.0), |ui| {
        let _ = ui::screen_text::draw_reading(ui, Duration::from_millis(1400), true);
    });
}

fn hist(
    id: i64,
    ago: i64,
    action: &str,
    s: Option<&str>,
    t: Option<&str>,
    src: &str,
    res: &str,
) -> HistoryEntry {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    HistoryEntry {
        id,
        created_at: now - ago,
        action: action.into(),
        source_lang: s.map(Into::into),
        target_lang: t.map(Into::into),
        char_count: src.chars().count() as i64,
        source: Some(Zeroizing::new(src.into())),
        result: Some(Zeroizing::new(res.into())),
    }
}

fn gloss(source: &str, target: &str, langs: &[&str], note: Option<&str>) -> GlossaryEntry {
    GlossaryEntry {
        source: source.into(),
        target: target.into(),
        languages: langs.iter().map(|s| s.to_string()).collect(),
        note: note.map(Into::into),
    }
}

#[test]
#[ignore]
fn render_all_screens() {
    render_transient_windows();
    render_own_actions();
    render_history_and_setup();
    render_memory();
    render_settings_glossary_templates();
}

/// Translation memory only.
#[test]
#[ignore]
fn render_memory_window() {
    render_memory();
}

/// The picker with the user's own actions.
#[test]
#[ignore]
fn render_action_lists() {
    render_own_actions();
}

/// Settings › Actions.
#[test]
#[ignore]
fn render_settings_actions() {
    render_actions_page();
}

#[test]
#[ignore]
fn render_review_screens() {
    render_review();
}

/// History and Setup only (editor windows migrated to the palette).
#[test]
#[ignore]
fn render_history_setup_screens() {
    render_history_and_setup();
}

/// Settings, Glossary and Templates only (design plan §4.8–4.10).
#[test]
#[ignore]
fn render_editor_forms() {
    render_settings_glossary_templates();
}

fn history_entries() -> Vec<HistoryEntry> {
    vec![
        hist(
            1,
            40,
            "translate",
            Some("de"),
            Some("en"),
            "Bitte sende mir die Rechnung, sobald sie fertig ist. Danke und viele Grüße aus \
             Berlin!",
            "Please send me the invoice as soon as it is ready. Thanks and best regards from \
             Berlin!",
        ),
        hist(
            2,
            60 * 14,
            "fix_grammar",
            Some("en"),
            None,
            "This are almost ready for review.",
            "This is almost ready for review.",
        ),
        hist(
            3,
            3600 * 3,
            "rewrite",
            Some("en"),
            None,
            "Need this today pls asap thx",
            "Could you please send this today? Thank you.",
        ),
        hist(
            4,
            86400 * 2,
            "translate",
            Some("en"),
            Some("tr"),
            "See you tomorrow at the office.",
            "Yarın ofiste görüşürüz.",
        ),
        hist(
            5,
            86400 * 9,
            "custom",
            Some("en"),
            None,
            "We shipped the release.",
            "The release has been shipped successfully.",
        ),
        hist(
            6,
            86400 * 12,
            "translate",
            Some("fr"),
            Some("en"),
            "Merci pour votre retour rapide.",
            "Thank you for your quick feedback.",
        ),
    ]
}

fn history(model: ui::history::HistoryModel) -> impl FnMut(&mut egui::Ui) + Clone + 'static {
    move |ui| {
        let mut m = model.clone();
        let _ = ui::history::draw(ui, &mut m);
    }
}

fn memory(model: ui::memory::MemoryModel) -> impl FnMut(&mut egui::Ui) + Clone + 'static {
    move |ui| {
        let _ = ui::memory::draw(ui, &mut model.clone());
    }
}

/// The Translation memory window.
fn suggestion(
    source: &str,
    target: &str,
    instead: &str,
    count: usize,
) -> clipt9n::memory::Suggestion {
    clipt9n::memory::Suggestion {
        lang: "de".into(),
        code: "en".into(),
        source: source.into(),
        target: target.into(),
        instead: instead.into(),
        count,
    }
}

fn render_memory() {
    use clipt9n::memory::{Kind, MemoryError};
    use std::sync::Arc;
    use ui::memory::{Attempt, MemoryModel, Notice, Status};
    let size = Vec2::new(720.0, 640.0);
    let texts = [
        (
            "Der Mietvertrag endet am 31. März. Die Kaution wird innerhalb von sechs Wochen \
             zurückgezahlt.",
            "The tenancy agreement ends on 31 March. The deposit is paid back within six weeks.",
            true,
        ),
        (
            "Vielen Dank für Ihre Geduld.",
            "Thank you for your patience.",
            false,
        ),
        (
            "Wir melden uns, sobald die Rechnung geprüft ist.",
            "We will be in touch once the invoice has been checked.",
            true,
        ),
        (
            "Toplantı saat üçte başlıyor.",
            "The meeting starts at three.",
            false,
        ),
        ("Speichern", "Save", true),
        ("Bitte Tür schließen", "Please close the door", false),
    ];
    let mut stored = memory_entries::stored(&texts);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.unwrap().as_secs() as i64;
    let ago = [40, 60 * 14, 3600 * 3, 86_400 * 2, 86_400 * 9, 86_400 * 12];
    let entries = (1..).zip(texts.iter().zip(ago).rev());
    let entries = entries.map(|(id, ((source, target, corrected), ago))| {
        let mut entry = memory_entries::entry(Kind::Whole, *corrected, source, target);
        (entry.created, entry.used) = (now - ago, now - ago);
        (id, Arc::new(entry))
    });
    let mut entries: Vec<_> = entries.collect();
    entries.reverse();
    stored.set_entries(entries);
    // The first correction has two sentences.
    stored.examples = ui::memory::Examples {
        on: false,
        address: "api.anthropic.com".into(),
        stored: 2,
        others: 0,
    };
    shoot_themed("09_memory", size, memory(stored.clone()));
    let small = Vec2::new(480.0, 420.0);
    // Corrections may go along as examples.
    let mut sending = stored.clone();
    sending.examples = ui::memory::Examples {
        on: true,
        address: "api.deepseek.com".into(),
        stored: 3,
        others: 1,
    };
    sending.show_only("for this text", &[6, 4]);
    for (name, size) in [("", size), ("_small", small)] {
        let model = memory(sending.clone());
        shoot_themed(&format!("09_memory_examples{name}"), size, model);
    }
    let mut suggesting = stored.clone();
    suggesting.suggestions = [
        ("Vorgang", "case", 5),
        (
            "Datenschutz-Grundverordnung",
            "General Data Protection Regulation",
            4,
        ),
        ("Mietvertrag", "tenancy agreement", 3),
        ("Rechnung", "invoice", 3),
    ]
    .map(|(source, target, count)| suggestion(source, target, "process", count))
    .to_vec();
    for (name, size) in [("", size), ("_small", small)] {
        let model = memory(suggesting.clone());
        shoot_themed(&format!("09_memory_suggestions{name}"), size, model);
    }
    let mut deleted = stored;
    deleted.deleted = 2;
    shoot_themed("09_memory_small", small, memory(deleted.clone()));
    deleted.question = Some(ui::memory::Question::DeleteAll);
    shoot_themed("09_memory_question", size, memory(deleted));
    let keychain = || MemoryError::Keychain("locked".into());
    for (name, status, notice) in [
        ("off", Status::Off { stored: 0 }, None),
        ("off_stored", Status::Off { stored: 124 }, None),
        (
            "refused",
            Status::Off { stored: 0 },
            Some(Notice::Refused(Attempt::TurnOn, keychain())),
        ),
        ("empty", Status::On { stored: 0 }, None),
        ("in_use", Status::Paused(MemoryError::InUse), None),
        ("keychain", Status::Paused(keychain()), None),
        ("unreadable", Status::Paused(MemoryError::Unreadable), None),
        ("deleted", Status::On { stored: 0 }, Some(Notice::Deleted)),
    ] {
        let mut model = MemoryModel::default();
        (model.status, model.notice) = (status, notice);
        shoot_themed(&format!("09_memory_{name}"), size, memory(model));
    }
}

fn setup(model: ui::setup::SetupWizardModel) -> impl FnMut(&mut egui::Ui) + Clone + 'static {
    move |ui| {
        let mut m = model.clone();
        let _ = ui::setup::draw(ui, &mut m);
    }
}

fn render_history_and_setup() {
    let size = Vec2::new(720.0, 580.0);
    // List with a selection.
    shoot_themed(
        "07_history",
        size,
        history(ui::history::HistoryModel {
            entries: history_entries(),
            selected_id: Some(1),
            ..Default::default()
        }),
    );
    // Metadata-only rows mixed in; one selected.
    let mut entries = history_entries();
    for e in entries.iter_mut().skip(2) {
        e.source = None;
        e.result = None;
    }
    shoot_themed(
        "07b_history_metadata",
        size,
        history(ui::history::HistoryModel {
            entries,
            selected_id: Some(3),
            ..Default::default()
        }),
    );
    // After Copy source.
    shoot_themed(
        "07c_history_copied",
        size,
        history(ui::history::HistoryModel {
            entries: history_entries(),
            selected_id: Some(2),
            status: Some(ui::history::HistoryStatus::Info("Source copied".into())),
            ..Default::default()
        }),
    );
    shoot_themed(
        "08_history_empty",
        size,
        history(ui::history::HistoryModel {
            prompt_hotkey: Config::default().hotkey_display(),
            ..Default::default()
        }),
    );
    shoot_themed(
        "08b_history_no_matches",
        size,
        history(ui::history::HistoryModel {
            entries: history_entries(),
            query: "quarterly report".into(),
            ..Default::default()
        }),
    );
    shoot_themed(
        "08c_history_off",
        size,
        history(ui::history::HistoryModel {
            history_off: true,
            ..Default::default()
        }),
    );
    shoot_themed(
        "08d_history_unreadable",
        size,
        history(ui::history::HistoryModel {
            unreadable: true,
            prompt_hotkey: Config::default().hotkey_display(),
            ..Default::default()
        }),
    );
    // Narrow (min width) list.
    shoot_themed(
        "08e_history_min",
        Vec2::new(480.0, 420.0),
        history(ui::history::HistoryModel {
            entries: history_entries(),
            selected_id: Some(1),
            ..Default::default()
        }),
    );

    let size = ui::setup::SETUP_WIZARD_INNER_SIZE;
    // First run, key typed.
    let mut m = ui::setup::SetupWizardModel::new("anthropic", true, None);
    m.key = Zeroizing::new("sk-ant-api03-xxxxxxxx".into());
    shoot_themed("09_setup", size, setup(m));
    // Verifying.
    let mut m = ui::setup::SetupWizardModel::new("openai", true, None);
    m.key = Zeroizing::new("sk-xxxxxxxx".into());
    m.phase = ui::setup::WizardPhase::Verifying;
    m.check = ui::setup::CheckStatus::Running;
    m.scroll_to_status = true;
    shoot_themed("09b_setup_verifying", size, setup(m));
    // Passed.
    let mut m = ui::setup::SetupWizardModel::new("openai", true, None);
    m.key = Zeroizing::new("sk-xxxxxxxx".into());
    m.phase = ui::setup::WizardPhase::Done;
    m.check = ui::setup::CheckStatus::Ok;
    m.verification_scope = Some(ui::setup::SetupVerificationScope::capture(&m));
    m.scroll_to_status = true;
    shoot_themed("09c_setup_done", size, setup(m));
    // Error with hint, Advanced open.
    let mut m = ui::setup::SetupWizardModel::new("openai", true, None);
    m.key = Zeroizing::new("sk-xxxxxxxx".into());
    m.phase = ui::setup::WizardPhase::Error;
    m.check = ui::setup::CheckStatus::Fail;
    m.err_msg = "provider error (404): model not found".into();
    m.err_hint = Some("Check the model name and base URL.".into());
    m.advanced_open = true;
    m.scroll_to_status = true;
    shoot_themed("10_setup_error", size, setup(m));
    // Env storage, variable unset.
    std::env::remove_var("DEEPSEEK_API_KEY");
    let mut m = ui::setup::SetupWizardModel::new("deepseek", true, None);
    m.select_storage(ui::setup::Storage::Env);
    shoot_themed("10b_setup_env_unset", size, setup(m));
    // Re-run for the same provider: Keep current key, custom origin.
    let mut cfg = Config::default();
    cfg.provider.kind = "openai".into();
    cfg.provider.base_url = "https://proxy.example.com/v1".into();
    let mut m = ui::setup::SetupWizardModel::new(
        "openai",
        true,
        Some(ui::setup::CurrentConnection::from_config(&cfg)),
    );
    m.advanced_open = true;
    shoot_themed("10c_setup_rerun_keep", size, setup(m));
    // Ollama, test declined.
    let mut m = ui::setup::SetupWizardModel::new("ollama", true, None);
    m.test_translation = false;
    shoot_themed("10d_setup_ollama_untested", size, setup(m));
}

fn render_transient_windows() {
    let mctx = measuring_ctx();
    let hits = vec![
        GlossaryHit {
            source: "Rechnung".into(),
            target: "invoice".into(),
        },
        GlossaryHit {
            source: "Berlin".into(),
            target: "Berlin".into(),
        },
        GlossaryHit {
            source: "Büro".into(),
            target: "office".into(),
        },
        GlossaryHit {
            source: "Donnerstag".into(),
            target: "Thursday".into(),
        },
    ];

    // Picker — populated, glossary hits, focus on last-used slot.
    let cfg = Config::default();
    let model = prompt_model(hits.clone());
    let size = ui::prompt::picker_size(&mctx, &cfg, &model);
    shoot_themed("01_picker", size, picker(cfg, model, None));

    // Picker — selected text over the size threshold, review on, held work.
    let mut cfg = Config::default();
    cfg.ui.confirm_size_threshold = 100;
    let model = PromptModel {
        source_kind: SourceKind::Selection,
        review: true,
        last_slot: Some(6),
        ..prompt_model(vec![])
    };
    let size = ui::prompt::picker_size(&mctx, &cfg, &model);
    shoot_themed(
        "01b_picker_large_held",
        size,
        picker(cfg, model, Some("Held (2)")),
    );

    // Picker — custom origin (emphasized destination), compact density.
    let mut cfg = Config::default();
    cfg.ui.density = "compact".into();
    cfg.provider.base_url =
        "https://llm-gateway.platform.internal.example-corporation.com:8443/anthropic/v1".into();
    let model = prompt_model(hits.clone());
    let size = ui::prompt::picker_size(&mctx, &cfg, &model);
    shoot_themed("01c_picker_custom_origin", size, picker(cfg, model, None));

    screen_text_shots(&mctx);

    // Picker — squeezed to 480pt: compression keeps all eight rows.
    let cfg = Config::default();
    let model = prompt_model(hits.clone());
    shoot_themed(
        "01d_picker_480",
        Vec2::new(520.0, 480.0),
        picker(cfg, model, Some("Result ready")),
    );

    // Picker — tiny layout (a stale frame at the translating size).
    let cfg = Config::default();
    let model = prompt_model(hits);
    shoot_themed(
        "01e_picker_tiny",
        Vec2::new(520.0, 176.0),
        picker(cfg, model, Some("Held (2)")),
    );

    // Picker — empty source, held work waiting.
    let cfg = Config::default();
    let model = PromptModel::default();
    let size = ui::prompt::picker_size(&mctx, &cfg, &model);
    shoot_themed(
        "02_picker_empty",
        size,
        picker(cfg, model, Some("Result ready")),
    );

    // Custom instruction.
    let cp = ui::custom_prompt::CustomPromptModel {
        clipboard_text: "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist. \
                         Danke und viele Grüße aus Berlin!"
            .into(),
        instruction: "Make this more formal and keep it short".into(),
        focus_textarea_next_frame: true,
        review: false,
        destination: "api.anthropic.com".into(),
        notice: None,
        ..Default::default()
    };
    shoot_themed("03_custom", ui::custom_prompt::SIZE, move |ui| {
        let mut cp = cp.clone();
        let _ = ui::custom_prompt::draw(ui, &mut cp);
    });

    // Translating.
    let tm = ui::translating::TranslatingModel {
        overlay_label: "Translating to English…".into(),
        provider_model: "Anthropic · claude-sonnet-4-5".into(),
        elapsed: Duration::from_millis(1400),
        reduced_motion: false,
        progress: Default::default(),
    };
    let part = ui::translating::ProgressView {
        part: Some((3, 12)),
        fraction: Some(0.21),
        ..Default::default()
    };
    let wait = ui::translating::ProgressView {
        step: ui::translating::Step::Waiting { seconds: 18 },
        ..part.clone()
    };
    for (name, progress) in [
        ("04_translating", Default::default()),
        ("04b_translating_part", part),
        ("04c_translating_wait", wait),
    ] {
        let tm = ui::translating::TranslatingModel {
            progress,
            ..tm.clone()
        };
        shoot_themed(name, Vec2::new(520.0, 176.0), move |ui| {
            let _ = ui::translating::draw(ui, &tm);
        });
    }

    // Review result.
    let rm = ui::result::ResultModel {
        result_text: "Good morning. Please send me the invoice as soon as it is ready. \
                      Thanks and best regards from Berlin!"
            .into(),
        action_label: "Translate to English".into(),
        source_char_count: 98,
        source_text: "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist. \
                      Danke und viele Grüße aus Berlin!"
            .into(),
        banner: None,
        can_close_banner: false,
        check: None,
        item_id: 1,
        original: false,
        tools: None,
        memory: Default::default(),
    };
    shoot_themed("05_review", Vec2::new(520.0, 380.0), {
        let rm = rm.clone();
        move |ui| {
            let _ = ui::result::draw(ui, &mut rm.clone());
        }
    });
    let number = |n: &str| Finding {
        issue: Issue::Number(n.into()),
        near: Some("The laptop costs…".into()),
    };
    let missing = Finding {
        issue: Issue::Missing,
        near: None,
    };
    for (name, findings, banner) in [
        ("05c_review_check", vec![number("1,234.56")], None),
        (
            "05d_review_check_copy_failed",
            vec![number("1,234.56"), number("7"), number("8"), missing],
            Some(ui::result::COPY_FAILED.into()),
        ),
    ] {
        let rm = ui::result::ResultModel {
            check: ui::check::CheckView::new(&findings, false),
            banner,
            ..rm.clone()
        };
        shoot_themed(name, Vec2::new(520.0, 380.0), move |ui| {
            let _ = ui::result::draw(ui, &mut rm.clone());
        });
    }
    let rm = ui::result::ResultModel {
        banner: Some(ui::result::COPY_FAILED.into()),
        ..rm
    };
    shoot_themed(
        "05b_review_copy_failed",
        Vec2::new(520.0, 380.0),
        move |ui| {
            let _ = ui::result::draw(ui, &mut rm.clone());
        },
    );

    // Size confirm.
    let long = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(80);
    let sm = ui::size_confirm::SizeConfirmModel {
        char_count: long.chars().count(),
        preview: ui::size_confirm::format_preview(&long),
        action_label: "Translate to English".into(),
        destination: "api.anthropic.com".into(),
        review: false,
        source: SourceKind::Clipboard,
        replaces: false,
        refines: false,
        large: true,
        parts: None,
        origin_change: None,
        examples: 0,
        confirm_id: 0,
    };
    let parts = ui::size_confirm::SizeConfirmModel {
        parts: Some((6, 12)),
        ..sm.clone()
    };
    shoot_themed(
        "06c_size_confirm_parts",
        Vec2::new(520.0, 340.0),
        move |ui| {
            let _ = ui::size_confirm::draw(ui, &parts);
        },
    );
    let replace = ui::size_confirm::SizeConfirmModel {
        replaces: true,
        source: SourceKind::Selection,
        ..sm.clone()
    };
    shoot_themed(
        "06b_size_confirm_replace",
        Vec2::new(520.0, 340.0),
        move |ui| {
            let _ = ui::size_confirm::draw(ui, &replace);
        },
    );
    shoot_themed("06_size_confirm", Vec2::new(520.0, 340.0), move |ui| {
        let _ = ui::size_confirm::draw(ui, &sm);
    });

    // Held work list.
    let item = |id: u64, problem: bool, status: &str, action: &str, snippet: &str| {
        ui::held::HeldItemView {
            id,
            status: status.into(),
            action_label: action.into(),
            snippet: snippet.into(),
            is_problem: problem,
            check: status == "Check result",
            stopped: false,
            can_retry: problem,
            can_open_settings: problem && status == "Key rejected",
            destination: "sends to api.anthropic.com".into(),
        }
    };
    let hl = ui::held::HeldListModel {
        items: vec![
            item(
                3,
                false,
                "Result ready",
                "Translate to English",
                "Good morning. Please send me the invoice as soon as it is ready.",
            ),
            item(
                4,
                false,
                "Check result",
                "Translate to English",
                "The laptop costs 1.324,56 euros.",
            ),
            item(
                2,
                true,
                "Key rejected",
                "Fix grammar",
                "This are almost ready for review.",
            ),
            item(
                1,
                true,
                "Request failed",
                "Rewrite",
                "Need this today pls asap thx",
            ),
        ],
        expanded: false,
    };
    shoot_themed("15_held_list", Vec2::new(520.0, 460.0), move |ui| {
        let _ = ui::held::draw_list(ui, &hl);
    });

    // Problem view.
    let pm = ui::held::ProblemModel {
        action_label: "Translate to English".into(),
        snippet: "Guten Morgen. Bitte sende mir die Rechnung, sobald sie fertig ist.".into(),
        cause: "The connection to https://api.anthropic.com failed".into(),
        primary: Some(ui::held::ProblemPrimary::Retry),
        can_retry: true,
        retry_line: "Retry Translate to English — sends to api.anthropic.com".into(),
        origin_change: None,
        kept_line: None,
        stopped: false,
        status: None,
        item_id: 1,
    };
    let stopped = ui::held::ProblemModel {
        cause: "Cancelled before it was finished".into(),
        kept_line: Some("6 of 12 parts are done and kept. Retry continues from there.".into()),
        stopped: true,
        ..pm.clone()
    };
    shoot_themed("16b_stopped", Vec2::new(520.0, 380.0), move |ui| {
        let _ = ui::held::draw_problem(ui, &stopped);
    });
    shoot_themed("16_problem", Vec2::new(520.0, 380.0), move |ui| {
        let _ = ui::held::draw_problem(ui, &pm);
    });

    // Quit with held work.
    let all = "Quit, stop Translate to English and discard 2 held results or failed requests?";
    for (name, body) in [
        (
            "17_quit",
            "Quit and discard 2 held results or failed requests?",
        ),
        ("17b_quit_job", all),
    ] {
        let qm = ui::held::QuitModel { body: body.into() };
        shoot_themed(name, ui::tray_modal::TRAY_HIDE_MODAL_SIZE, move |ui| {
            let _ = ui::held::draw_quit(ui, &qm);
        });
    }

    // Tray hide.
    let tm = ui::tray_modal::TrayHideModel {
        hotkey_display: Some("Cmd+Option+T".into()),
    };
    shoot_themed(
        "14_tray_hide",
        ui::tray_modal::TRAY_HIDE_MODAL_SIZE,
        move |ui| {
            let _ = ui::tray_modal::draw(ui, &tm);
        },
    );
}

/// actions.toml with the standard eight, then own actions up to `n`.
fn actions_toml(n: usize) -> String {
    let own = [
        "name = \"Kundenmail DE\"\ndoes = \"translate\"\nlanguage = \"German, formal\"\ncode = \"de\"",
        "name = \"Bullet points\"\ndoes = \"instruction\"\ninstruction = \"x\"\noutput = \"review\"",
        "name = \"Explain simply for people who have never heard of it\"\ndoes = \"instruction\"\n\
         instruction = \"x\"\noutput = \"review\"\nprovider = \"openai\"",
        "name = \"Polski\"\ndoes = \"translate\"\nlanguage = \"Polish\"\ncode = \"pl\"\n\
         provider = \"deepseek\"",
        "name = \"Shorten\"\ndoes = \"instruction\"\ninstruction = \"x\"\nprovider = \"gemini\"",
    ];
    let mut s: String = clipt9n::actions::STANDARD_IDS
        .iter()
        .take(n)
        .map(|id| match *id {
            "fix_grammar" => {
                format!(
                    "[[action]]\nid = \"{id}\"\nprovider = \"openai\"\nmodel = \"gpt-6-luna\"\n"
                )
            }
            id => format!("[[action]]\nid = \"{id}\"\n"),
        })
        .collect();
    for i in 8..n {
        let fields = own[(i - 8) % own.len()];
        let fields = match (i - 8) / own.len() {
            0 => fields.to_owned(),
            round => fields.replacen("\"\n", &format!(" {round}\"\n"), 1),
        };
        s.push_str(&format!("[[action]]\nid = \"own-{i}\"\n{fields}\n"));
    }
    s.push_str("[[connection]]\ntype = \"openai\"\n[connection.api_key]\nsource = \"file\"\n");
    s.push_str(
        "[[connection]]\ntype = \"deepseek\"\n\
         base_url = \"https://llm-gateway.platform.internal.example-corporation.com:8443/v1\"\n\
         model = \"house/model\"\n[connection.api_key]\nsource = \"file\"\n",
    );
    s
}

fn with_actions(toml: &str, cfg: &Config, last: u8) -> PromptModel {
    let dir = std::path::Path::new("/config");
    let actions = clipt9n::actions::Actions::parse(toml, dir, cfg).unwrap();
    PromptModel {
        actions: actions.rows_for_picker(cfg),
        last_slot: Some(last),
        ..prompt_model(vec![])
    }
}

fn render_own_actions() {
    let mctx = measuring_ctx();
    for (name, n, last, compact) in [
        ("20_actions_9", 9, 6, false),
        ("20b_actions_12", 12, 1, false),
        ("20c_actions_40", 40, 3, false),
        ("20d_actions_13_compact", 13, 6, true),
        ("20e_actions_3", 3, 2, false),
    ] {
        let mut cfg = Config::default();
        if compact {
            cfg.ui.density = "compact".into();
        }
        let model = with_actions(&actions_toml(n), &cfg, last);
        let size = ui::prompt::picker_size(&mctx, &cfg, &model);
        shoot_themed(name, size, picker(cfg, model, None));
    }
    // Searching: matches, none, and an action used last that has no digit.
    for (name, n, query, last) in [
        ("22_search_matches", 40, "ku", 3),
        ("22b_search_none", 12, "xyz", 3),
        ("22c_last_used_far", 14, "", 13),
    ] {
        let cfg = Config::default();
        let model = with_actions(&actions_toml(n), &cfg, last);
        let size = ui::prompt::picker_size(&mctx, &cfg, &model);
        shoot_themed(name, size, searching_picker(cfg, model, query));
    }
    let cfg = Config::default();
    let model = with_actions(&actions_toml(40), &cfg, 13);
    shoot_themed(
        "22d_search_480",
        Vec2::new(520.0, 480.0),
        searching_picker(cfg, model, ""),
    );
    // Something in the file needs a look, and a pick that couldn't run.
    let cfg = Config::default();
    let mut model = with_actions(
        "[[action]]\nid = \"kunden\"\nname = \"Kundenmail DE\"\ndoes = \"translate\"\n\
         language = \"German\"\nprovider = \"gemini\"\n[[action]]\nid = \"slot_1\"\n\
         [[action]]\nid = \"slot_2\"\noutput = \"rewiew\"\n[[action]]\nid = \"custom\"\n",
        &cfg,
        1,
    );
    model.list_notice = Some("actions.toml: \"acton\" is unknown and was ignored.".into());
    let size = ui::prompt::picker_size(&mctx, &cfg, &model);
    shoot_themed(
        "21_actions_broken",
        size,
        picker(cfg.clone(), model.clone(), None),
    );
    // Two rows have a saved translation.
    for (name, compact) in [
        ("23_picker_saved", false),
        ("23b_picker_saved_compact", true),
    ] {
        let mut cfg = Config::default();
        if compact {
            cfg.ui.density = "compact".into();
        }
        let mut model = with_actions(&actions_toml(9), &cfg, 1);
        model.earlier = Some(true);
        for row in &mut model.actions[..2] {
            row.saved = true;
        }
        let size = ui::prompt::picker_size(&mctx, &cfg, &model);
        shoot_themed(name, size, picker(cfg.clone(), model.clone(), None));
        // Corrections go along with three others.
        model.actions[2].examples = vec![1, 2];
        model.actions[3].examples = vec![1];
        model.actions[4].examples = vec![1, 2];
        let name = name.replace("saved", "examples");
        shoot_themed(&name, size, picker(cfg.clone(), model.clone(), None));
        for (size, height) in [("small", 480.0), ("low", 300.0)] {
            let size = (format!("{name}_{size}"), Vec2::new(480.0, height));
            shoot_themed(&size.0, size.1, picker(cfg.clone(), model.clone(), None));
        }
    }
    // As many actions as this need more room than a small laptop has.
    let mut own = Config::default();
    own.provider.base_url = "http://127.0.0.1:19400".into();
    let mut many = with_actions(&actions_toml(13), &own, 2);
    many.earlier = Some(true);
    many.actions[1].examples = vec![1, 2];
    many.actions[2].examples = vec![1];
    let laptop = Vec2::new(ui::prompt::metrics::WIDTH, 748.0);
    shoot_themed("23c_picker_examples_13", laptop, picker(own, many, None));
    model.notice = model.actions[0].blocked.clone();
    shoot_themed(
        "21b_actions_why",
        size,
        picker(cfg, model, Some("Held (2)")),
    );
}

/// The picker after typing `query`.
fn searching_picker(
    cfg: Config,
    model: PromptModel,
    query: &'static str,
) -> impl FnMut(&mut egui::Ui) + Clone + 'static {
    let mut search = ui::prompt::Search::default();
    let mut frame = 0;
    move |ui| {
        let target = (frame == 0).then_some(model.last_slot.unwrap_or(1));
        if frame == 1 && !query.is_empty() {
            ui.input_mut(|i| i.events.push(egui::Event::Text(query.into())));
        }
        frame += 1;
        let _ = ui::prompt::draw_searching(ui, &cfg, &model, None, &mut search, target, &mut None);
    }
}

fn picker(
    cfg: Config,
    model: PromptModel,
    held: Option<&'static str>,
) -> impl FnMut(&mut egui::Ui) + Clone + 'static {
    let mut first = true;
    move |ui| {
        let ft = if first {
            Some(model.last_slot.unwrap_or(1))
        } else {
            None
        };
        first = false;
        let _ = ui::prompt::draw_with_held(ui, &cfg, &model, held, ft, &mut None);
    }
}

fn shoot_editor(name: &str, size: Vec2, draw: impl FnMut(&mut egui::Ui) + Clone + 'static) {
    shoot_themed(name, size, draw.clone());
    for (pref, theme_name) in [(ThemePref::Dark, "dark"), (ThemePref::Light, "light")] {
        let min = Vec2::new(480.0, 420.0);
        let mut draw = draw.clone();
        let mut h = Harness::builder()
            .with_size(min)
            .with_pixels_per_point(2.0)
            .wgpu()
            .with_context_setup(move |ctx| ui::theme::install_with(ctx, pref))
            .build_ui(move |ui| {
                ui::theme::install_with(ui.ctx(), pref);
                full_window(ui, &mut draw);
            });
        h.set_size(min);
        for _ in 0..5 {
            h.run_steps(1);
        }
        let img = h.render().expect("render");
        let path = out_dir().join(format!("{name}_{theme_name}_min.png"));
        img.save(&path).unwrap();
        eprintln!("wrote {}", path.display());
    }
}

fn settings_model(tab: ui::settings::SettingsTab) -> ui::settings::SettingsModel {
    let mut cfg = Config::default();
    cfg.provider.api_key.source = "keychain".into();
    ui::settings::SettingsModel {
        original: cfg.clone(),
        cfg,
        tab,
        key_storage: ui::settings::KeyStorage::Keychain,
        keychain_available: true,
        has_stored_key: true,
        config_path_display: "~/Library/Application Support/dev.egecan.clipt9n/config.toml".into(),
        ..Default::default()
    }
}

/// Settings at its default size after `act`, in both themes.
fn shoot_settings_after(
    name: &str,
    model: ui::settings::SettingsModel,
    act: impl Fn(&mut Harness<'_>),
) {
    for (pref, theme_name) in [(ThemePref::Dark, "dark"), (ThemePref::Light, "light")] {
        let mut model = model.clone();
        let mut h = Harness::builder()
            .with_size(ui::settings::SETTINGS_INNER_SIZE)
            .with_pixels_per_point(2.0)
            .wgpu()
            .with_context_setup(move |ctx| ui::theme::install_with(ctx, pref))
            .build_ui(move |ui| {
                ui::theme::install_with(ui.ctx(), pref);
                full_window(ui, &mut |ui: &mut egui::Ui| {
                    let _ = ui::settings::draw(ui, &mut model);
                });
            });
        h.run_steps(3);
        act(&mut h);
        h.run_steps(8);
        let path = out_dir().join(format!("{name}_{theme_name}.png"));
        h.render().expect("render").save(&path).unwrap();
        eprintln!("wrote {}", path.display());
    }
}

/// The page for a folder holding `files`.
fn actions_form(files: &[(&str, &str)], cfg: &Config) -> ui::settings::ActionsForm {
    let dir = tempfile::tempdir().unwrap();
    for (name, contents) in files {
        std::fs::write(dir.path().join(name), contents).unwrap();
    }
    ui::settings::ActionsForm::new(clipt9n::actions::Actions::load(dir.path(), cfg))
}

fn render_actions_page() {
    use ui::settings::SettingsTab;
    let shoot = |name: &str, model: ui::settings::SettingsModel| {
        let mut shown: Option<ui::settings::SettingsModel> = None;
        shoot_editor(name, ui::settings::SETTINGS_INNER_SIZE, move |ui| {
            let m = shown.get_or_insert_with(|| model.clone());
            let _ = ui::settings::draw(ui, m);
        });
    };
    let page = |toml: &str, open: Option<usize>| {
        let mut m = settings_model(SettingsTab::Actions);
        m.actions = actions_form(&[(clipt9n::actions::FILE, toml)], &m.cfg);
        if let Some(row) = open {
            m.actions.open_row(row);
        }
        m
    };
    let list = actions_toml(14).replacen(
        "id = \"own-8\"\n",
        "id = \"own-8\"\ncolour = \"red\"\nhotkey = { modifier = \"cmd\", option = true, \
         shift = true, key = \"K\" }\noutput = \"replace\"\n",
        1,
    );
    let broken = format!("{list}[[action]]\nid = \"x\"\nname = \"Typo\"\ndoes = \"transalte\"\n");
    shoot("30_actions_page", page(&broken, None));
    shoot("30b_actions_standard_open", page(&actions_toml(8), Some(0)));
    shoot("30c_actions_translate_open", page(&broken, Some(8)));
    shoot("30d_actions_instruction_open", page(&broken, Some(9)));
    shoot("30e_actions_broken_open", page(&broken, Some(14)));
    shoot_settings_after("30h_actions_add_menu", page(&actions_toml(8), None), |h| {
        h.get_by_label("Add action").click();
    });
    shoot_settings_after(
        "30i_actions_deleted",
        page(&actions_toml(8), Some(2)),
        |h| {
            h.get_by_label("Delete").click();
        },
    );
    let plain: String = clipt9n::actions::STANDARD_IDS
        .iter()
        .map(|id| format!("[[action]]\nid = \"{id}\"\n"))
        .collect();
    let choose = |h: &mut Harness<'_>, provider: &str| {
        use egui::accesskit::Role;
        h.get_by_role_and_label(Role::ComboBox, "Send to").click();
        h.run_steps(3);
        h.get_by_label(provider).click();
        h.run_steps(3);
    };
    shoot_settings_after("31_actions_new_connection", page(&plain, Some(6)), |h| {
        choose(h, "OpenAI")
    });
    let gateway = |h: &mut Harness<'_>, provider: &str| {
        use egui::accesskit::Role;
        choose(h, provider);
        h.get_by_role_and_label(Role::TextInput, "Base URL").focus();
        h.run_steps(1);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        h.run_steps(1);
        h.event(egui::Event::Text("https://llm.example.com/openai".into()));
    };
    shoot_settings_after(
        "31b_actions_connection_consent",
        page(&plain, Some(6)),
        |h| gateway(h, "OpenAI"),
    );
    shoot_settings_after("31c_actions_ollama", page(&plain, Some(6)), |h| {
        choose(h, "Ollama (local)")
    });
    shoot_settings_after("31d_actions_connection_list", page(&broken, Some(5)), |h| {
        h.get_by_label("Edit the OpenAI connection").click();
    });
    let with_keys = actions_toml(11)
        .replace(
            "language = \"German, formal\"\n",
            "language = \"German, formal\"\noutput = \"replace\"\n\
             hotkey = { modifier = \"cmd\", option = true, shift = true, key = \"K\" }\n",
        )
        .replace(
            "output = \"review\"\n",
            "output = \"review\"\n\
             hotkey = { modifier = \"cmd\", option = true, shift = true, key = \"K\" }\n",
        );
    let mut keys = page(&with_keys, Some(8));
    shoot("32_actions_shortcut", keys.clone());
    let own = keys.actions.list().entry("own-8").unwrap();
    keys.actions.refused = vec![own.usable_hotkey().unwrap().native().unwrap()];
    keys.actions.open_refused(&Runs::Action("own-8".into()));
    shoot("32b_actions_shortcut_refused", keys.clone());
    keys.actions.open_row(9);
    shoot("32c_actions_shortcut_clash", keys.clone());
    keys.actions.no_shortcuts = true;
    keys.actions.open_row(10);
    shoot("32d_actions_shortcut_wayland", keys);
    let mut repair = page(&actions_toml(8), None);
    let openai = repair.actions.list().connection("openai").unwrap();
    let failed = clipt9n::config::ConnectionId::new(openai, &openai.api_key.source);
    let banner =
        ui::settings::key_missing_banner("api.openai.com", ui::settings::KeyStorage::File, "");
    assert!(repair.actions.repair(&failed, banner, true));
    shoot("31f_actions_repair", repair);
    let mut away = page(&plain, None);
    let toml = "[[action]]\nid = \"slot_1\"\n[[action]]\nid = \"rewrite\"\nprovider = \"gemini\"\n\
                [[action]]\nid = \"fix_grammar\"\nprovider = \"gemini\"\n\
                [[action]]\nid = \"custom\"\nprovider = \"deepseek\"\n";
    away.actions = actions_form(&[(clipt9n::actions::FILE, toml)], &away.cfg);
    shoot("31e_actions_not_set_up", away);
    use clipt9n::actions::{FILE, LAST_GOOD_FILE};
    let mut gone = settings_model(SettingsTab::Actions);
    gone.actions = actions_form(&[(LAST_GOOD_FILE, &list)], &gone.cfg);
    shoot("30f_actions_gone", gone);
    let mut unreadable = settings_model(SettingsTab::Actions);
    unreadable.actions = actions_form(
        &[(LAST_GOOD_FILE, &list), (FILE, "[[action]\n")],
        &unreadable.cfg,
    );
    shoot("30g_actions_unreadable", unreadable);
}

fn glossary_entries() -> Vec<GlossaryEntry> {
    vec![
        gloss(
            "Rechnung",
            "invoice",
            &["de->en"],
            Some("Finance team preference"),
        ),
        gloss(
            "Smart Table",
            "Smart Table",
            &["*"],
            Some("Product name — never translate"),
        ),
        gloss("SLA", "SLA", &["*"], None),
        gloss("Kunde", "customer", &["de->en"], None),
        gloss("ticket", "Vorgang", &["en->de", "en->tr"], None),
        gloss(
            "Angebot",
            "quote",
            &["de->en"],
            Some("Sales documents only"),
        ),
    ]
}

fn render_settings_glossary_templates() {
    use ui::settings::SettingsTab;
    // Settings — every page.
    for (i, tab) in SettingsTab::all().into_iter().enumerate() {
        let m = settings_model(tab);
        shoot_editor(
            &format!("11_settings_{i}_{tab:?}"),
            ui::settings::SETTINGS_INNER_SIZE,
            move |ui| {
                let mut m = m.clone();
                let _ = ui::settings::draw(ui, &mut m);
            },
        );
    }
    // Settings — dirty, with a conflict, an error and a hotkey problem.
    let mut m = settings_model(SettingsTab::Hotkeys);
    m.cfg.hotkey.history.modifier = m.cfg.hotkey.modifier.clone();
    m.cfg.hotkey.history.option = m.cfg.hotkey.option;
    m.cfg.hotkey.history.shift = m.cfg.hotkey.shift;
    m.cfg.hotkey.history.key = m.cfg.hotkey.key.clone();
    m.cfg.hotkey.replace.key = "F5".into();
    shoot_editor(
        "11_settings_5_hotkey_problems",
        ui::settings::SETTINGS_INNER_SIZE,
        move |ui| {
            let mut m = m.clone();
            let _ = ui::settings::draw(ui, &mut m);
        },
    );
    // The last card of that page, with everything it can say.
    let mut m = settings_model(SettingsTab::Hotkeys);
    let mut list = clipt9n::actions::Actions::standard();
    let keys = clipt9n::actions::ActionHotkey::for_screen();
    list.set_screen_hotkey(Some(keys.clone()));
    m.actions = ui::settings::ActionsForm::new(clipt9n::actions::Loaded {
        actions: list,
        ..Default::default()
    });
    let tall = egui::vec2(ui::settings::SETTINGS_INNER_SIZE.x, 1000.0);
    let shoot_card = |name: &str, m: &ui::settings::SettingsModel| {
        let m = m.clone();
        shoot_editor(name, tall, move |ui| {
            let mut m = m.clone();
            let _ = ui::settings::draw(ui, &mut m);
        });
    };
    shoot_card("11_settings_5b_screen_on", &m);
    m.actions.refused = vec![keys.native().unwrap()];
    shoot_card("11_settings_5c_screen_refused", &m);
    let mut m = settings_model(SettingsTab::Hotkeys);
    m.actions.no_shortcuts = true;
    shoot_card("11_settings_5d_screen_wayland", &m);
    let mut m = settings_model(SettingsTab::Provider);
    m.cfg.provider.base_url = "https://proxy.example.com/v1".into();
    m.has_stored_key = false;
    m.err_msg = "provider error: the model id \"claude-x\" is not available for this key".into();
    m.conflict = Some(ui::conflict::FileConflict::new(
        Default::default(),
        "config.toml",
    ));
    shoot_editor(
        "11_settings_6_provider_conflict",
        ui::settings::SETTINGS_INNER_SIZE,
        move |ui| {
            let mut m = m.clone();
            let _ = ui::settings::draw(ui, &mut m);
        },
    );

    // Glossary — list + editor open, list only, empty, conflict.
    let entries = glossary_entries();
    let mut gm = ui::glossary::GlossaryModel {
        original: entries.clone(),
        entries,
        path_display: "~/Library/Application Support/dev.egecan.clipt9n/glossary.toml".into(),
        ..Default::default()
    };
    shoot_editor("12_glossary_list", ui::glossary::GLOSSARY_INNER_SIZE, {
        let gm = gm.clone();
        move |ui| {
            let mut gm = gm.clone();
            let _ = ui::glossary::draw(ui, &mut gm);
        }
    });
    ui::glossary::begin_editing(&mut gm, 1);
    gm.entries[1].note = Some("Product name — never translate (edited)".into());
    gm.note_buf = "Product name — never translate (edited)".into();
    shoot_editor("12b_glossary_editor", ui::glossary::GLOSSARY_INNER_SIZE, {
        let gm = gm.clone();
        move |ui| {
            let mut gm = gm.clone();
            let _ = ui::glossary::draw(ui, &mut gm);
        }
    });
    let empty = ui::glossary::GlossaryModel {
        path_display: "~/Library/Application Support/dev.egecan.clipt9n/glossary.toml".into(),
        ..Default::default()
    };
    shoot_editor(
        "12c_glossary_empty",
        ui::glossary::GLOSSARY_INNER_SIZE,
        move |ui| {
            let mut gm = empty.clone();
            let _ = ui::glossary::draw(ui, &mut gm);
        },
    );
    let mut conflict = gm.clone();
    conflict.comments_will_be_dropped = true;
    conflict.conflict = Some(ui::conflict::FileConflict::new(
        Default::default(),
        "glossary.toml",
    ));
    conflict.err_msg = "Not saved: glossary.toml changed on disk.".into();
    shoot_editor(
        "12d_glossary_conflict",
        ui::glossary::GLOSSARY_INNER_SIZE,
        move |ui| {
            let mut gm = conflict.clone();
            let _ = ui::glossary::draw(ui, &mut gm);
        },
    );

    // Templates — edit, preview, conflict + partial failure.
    let mut tpl = ui::templates::TemplatesModel {
        dir_display: "~/Library/Application Support/dev.egecan.clipt9n/templates/".into(),
        ..Default::default()
    };
    tpl.slots[1].source =
        "Fix the grammar of the text below. Keep the tone.\n\n{{ glossary_block }}".into();
    tpl.slots[1].original = tpl.slots[1].source.clone();
    tpl.slots[1].override_present = true;
    tpl.slots[0]
        .source
        .push_str("\nAlways keep product names in English.");
    tpl.slots[3].load_error = Some("reading custom.j2: permission denied".into());
    shoot_editor("13_templates_edit", ui::templates::TEMPLATES_INNER_SIZE, {
        let tpl = tpl.clone();
        move |ui| {
            let mut t = tpl.clone();
            let _ = ui::templates::draw(ui, &mut t);
        }
    });
    let mut prev = tpl.clone();
    prev.preview_open = true;
    shoot_editor(
        "13b_templates_preview",
        ui::templates::TEMPLATES_INNER_SIZE,
        move |ui| {
            let mut t = prev.clone();
            let _ = ui::templates::draw(ui, &mut t);
        },
    );
    let mut conf = tpl.clone();
    conf.conflict = Some((
        clipt9n::llm::templates::TemplateKind::Translate,
        ui::conflict::FileConflict::new(Default::default(), "translate.j2"),
    ));
    conf.err_msg =
        "Rewrite failed (permission denied). Saved: Fix grammar; not saved: Translate, Rewrite."
            .into();
    shoot_editor(
        "13c_templates_conflict",
        ui::templates::TEMPLATES_INNER_SIZE,
        move |ui| {
            let mut t = conf.clone();
            let _ = ui::templates::draw(ui, &mut t);
        },
    );
}

/// The Review window with its tools, in every state.
fn render_review() {
    use ui::result::{Changes, Next, Refine, ResultModel, Tools};
    let refine = || Refine::To("api.anthropic.com".into());
    let base = ResultModel {
        result_text: "I went to the office yesterday, and the meeting was cancelled because \
                      nobody came. Can we meet on Thursday instead?"
            .into(),
        action_label: "Fix grammar".into(),
        source_char_count: 126,
        source_text: "I has went to the office yesterday and the meeting were cancelled \
                      becouse nobody have came. Can we meet on thursday instead?"
            .into(),
        item_id: 1,
        tools: Some(Tools {
            refine: refine(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let field = egui::Id::unique("screenshot editor");
    let with = |tools: Tools| ResultModel {
        tools: Some(tools),
        ..base.clone()
    };
    let changes = |open, from: &str, to: &str| ResultModel {
        result_text: to.into(),
        source_text: from.into(),
        source_char_count: from.chars().count(),
        tools: Some(Tools {
            changes: Some(Changes {
                from: from.into(),
                mostly_from: 0.8,
                open,
            }),
            refine: refine(),
            ..Default::default()
        }),
        ..base.clone()
    };
    let (wrong, right) = (base.source_text.as_str(), base.result_text.as_str());
    for (name, model) in [
        ("30_review_tools", base.clone()),
        ("34_changes", changes(true, wrong, right)),
        ("35_changes_off", changes(false, wrong, right)),
        (
            "36_changes_de",
            changes(
                true,
                "Sehr geehrte Frau Müller,\nich habe gestern mit den Kunde gesprochen und er ist \
                 einverstanden mit das Angebot. Bitte prüfen sie die Kunden Rechnung von letzter \
                 woche.",
                "Sehr geehrte Frau Müller,\n\nich habe gestern mit dem Kunden gesprochen, und er \
                 ist mit dem Angebot einverstanden. Bitte prüfen Sie die Kundenrechnung von \
                 letzter Woche.",
            ),
        ),
        (
            "37_changes_tr",
            changes(
                true,
                "Yarın toplantıya gelemiyecem çünki arabam bozuldu, kusura bakmayın. Istanbul \
                 ofisi kapali.",
                "Yarın toplantıya gelemeyeceğim çünkü arabam bozuldu, kusura bakmayın. İstanbul \
                 ofisi kapalı.",
            ),
        ),
        ("38_changes_none", changes(true, right, right)),
        (
            "40_refined_went_back",
            ResultModel {
                tools: Some(Tools {
                    previous: Some(0),
                    next: Some(Next::Service(2)),
                    switches_to_next: true,
                    ..changes(true, wrong, right).tools.unwrap()
                }),
                ..base.clone()
            },
        ),
        (
            "41_refine_off",
            with(Tools {
                refine: Refine::Off("Too long to change in one step".into()),
                ..Default::default()
            }),
        ),
        (
            "42_refine_failed",
            ResultModel {
                banner: Some(
                    "Couldn't change the text: the connection to api.anthropic.com failed. Your text is \
                     unchanged."
                        .into(),
                ),
                can_close_banner: true,
                ..changes(true, wrong, right)
            },
        ),
        (
            "43_refine_elsewhere",
            with(Tools {
                refine: Refine::To("https://llm-gateway.intern.example.com:8443".into()),
                ..Default::default()
            }),
        ),
        (
            "39_changes_mostly",
            changes(
                true,
                "Just wanted to check whether you had a chance to look at the thing.",
                "Have you been able to review our document?",
            ),
        ),
        (
            "44_changes_spaces",
            changes(
                true,
                "Hello , how are you ? The IT Abteilung  called.",
                "Hello, how are you? The IT-Abteilung called.",
            ),
        ),
        (
            "45_changes_far_down",
            changes(
                true,
                &format!(
                    "{}Its the last one. {}",
                    "A line that is right. ".repeat(40),
                    "And on. ".repeat(20)
                ),
                &format!(
                    "{}It's the last one. {}",
                    "A line that is right. ".repeat(40),
                    "And on. ".repeat(20)
                ),
            ),
        ),
        (
            "46_letters_wait",
            with(Tools {
                shown: Some("Shorter".into()),
                previous: Some(0),
                refine: refine(),
                waits: true,
                ..Default::default()
            }),
        ),
        (
            "31_review_edited",
            with(Tools {
                shown: Some("Your edit".into()),
                previous: Some(0),
                refine: refine(),
                ..Default::default()
            }),
        ),
        (
            "32_review_went_back",
            with(Tools {
                previous: Some(0),
                next: Some(Next::User(2)),
                switches_to_next: true,
                refine: refine(),
                ..Default::default()
            }),
        ),
        (
            "52_copies_without_formatting",
            with(Tools {
                shown: Some("Your edit".into()),
                previous: Some(0),
                refine: refine(),
                is_plain: true,
                ..Default::default()
            }),
        ),
        (
            "53_copies_without_formatting_two_versions",
            with(Tools {
                shown: Some("Your edit".into()),
                previous: Some(0),
                next: Some(Next::User(2)),
                changes: Some(Changes {
                    from: "Something else".into(),
                    mostly_from: 0.5,
                    open: false,
                }),
                refine: refine(),
                is_plain: true,
                ..Default::default()
            }),
        ),
        (
            "33_review_editor",
            with(Tools {
                shown: Some("Your edit".into()),
                editing: Some(field),
                previous: Some(0),
                refine: refine(),
                ..Default::default()
            }),
        ),
    ] {
        for (narrow, width) in [("", 520.0), ("_416", 416.0)] {
            let model = model.clone();
            shoot_themed(
                &format!("{name}{narrow}"),
                Vec2::new(width, 420.0),
                move |ui| {
                    let _ = ui::result::draw(ui, &mut model.clone());
                },
            );
        }
    }

    // What the memory says.
    let remembers = |says, tick, question| ui::result::MemoryRow {
        says,
        tick,
        question,
    };
    let stored = "2 d ago".into();
    let is_on = true;
    let saved = ui::result::Says::Saved { stored, is_on };
    let often = suggestion("Rechnung", "invoice", "bill", 3);
    let often = ui::result::Says::Often(often);
    let forgotten = ui::result::Says::Forgotten { can_undo: true };
    let sent = ui::result::Says::SentWith {
        count: 2,
        can_show: true,
    };
    for (name, memory) in [
        ("51_remember", remembers(None, Some(true), false)),
        ("52_saved", remembers(Some(saved.clone()), None, false)),
        ("53_saved_edited", remembers(Some(saved), Some(true), false)),
        (
            "54_secret",
            remembers(Some(ui::result::Says::Secret), None, false),
        ),
        (
            "54b_private",
            remembers(Some(ui::result::Says::Private), None, false),
        ),
        (
            "55_asks",
            remembers(Some(ui::result::Says::Ask), None, false),
        ),
        (
            "56_question",
            remembers(Some(ui::result::Says::Ask), None, true),
        ),
        ("57_suggests", remembers(Some(often), Some(true), false)),
        ("58_forgotten", remembers(Some(forgotten), None, false)),
        ("59_sent_with", remembers(Some(sent), Some(true), false)),
    ] {
        for (narrow, size) in [
            ("", Vec2::new(520.0, 420.0)),
            ("_416", Vec2::new(416.0, 420.0)),
            ("_small", Vec2::new(480.0, 300.0)),
        ] {
            let model = ResultModel {
                action_label: "Translate to English".into(),
                memory: memory.clone(),
                ..base.clone()
            };
            shoot_themed(&format!("{name}{narrow}"), size, move |ui| {
                let _ = ui::result::draw(ui, &mut model.clone());
            });
        }
    }

    // Beside a warning, in a window that has the height it asks for, a
    // narrow one, and the smallest.
    let number = |n: &str| Finding {
        issue: Issue::Number(n.into()),
        near: Some("The laptop costs 1,234.56 euros in the…".into()),
    };
    let term = Finding {
        issue: Issue::Term {
            source: "invoice".into(),
            target: "Rechnung".into(),
        },
        near: Some("Please send the invoice to…".into()),
    };
    let translated = |findings: &[Finding], tools: Tools| ResultModel {
        result_text: "Der Laptop kostet 1.243,56 Euro in dem Laden an der Ecke. Bitte schicke \
                      die Quittung an uns."
            .into(),
        source_text: "The laptop costs 1,234.56 euros in the shop on the corner. Please send the \
                      invoice to us."
            .into(),
        source_char_count: 88,
        action_label: "Translate to Deutsch".into(),
        check: ui::check::CheckView::new(findings, false),
        ..with(tools)
    };
    let edited = Tools {
        shown: Some("Your edit".into()),
        editing: Some(field),
        previous: Some(0),
        refine: refine(),
        ..Default::default()
    };
    let refined = Tools {
        shown: Some("Shorter".into()),
        previous: Some(0),
        refine: refine(),
        ..Default::default()
    };
    let all = [number("1,234.56"), number("77"), number("88"), term.clone()];
    for (name, model) in [
        (
            "47_check",
            translated(
                &all[..1],
                Tools {
                    refine: refine(),
                    ..Default::default()
                },
            ),
        ),
        ("48_check_refined", translated(&all, refined.clone())),
        ("49_check_editor", translated(&[term], edited)),
        (
            "50_check_and_notice",
            ResultModel {
                banner: Some(ui::result::COPY_FAILED.into()),
                ..translated(&all, refined)
            },
        ),
    ] {
        for (kind, size) in [
            ("", Vec2::new(520.0, 480.0)),
            ("_416", Vec2::new(416.0, 480.0)),
            ("_small", Vec2::new(480.0, 300.0)),
        ] {
            let model = model.clone();
            shoot_themed(&format!("{name}{kind}"), size, move |ui| {
                let _ = ui::result::draw(ui, &mut model.clone());
            });
        }
    }
}
