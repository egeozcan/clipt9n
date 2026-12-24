use super::pairs::{FALSE_ALARMS, PAIRS};
use super::*;

fn entry(source: &str, target: &str) -> GlossaryEntry {
    GlossaryEntry {
        source: source.into(),
        target: target.into(),
        languages: vec!["*".into()],
        note: None,
    }
}

/// `from` or `to` empty: not known, or no translation.
fn scope(level: Level, from: &'static str, to: &'static str) -> Scope<'static> {
    let code = |code: &'static str| (!code.is_empty()).then_some(code);
    Scope {
        level,
        source: code(from),
        target: code(to).map(str::to_string),
        terms: Vec::new(),
    }
}

fn translated(from: &'static str, to: &'static str, source: &str, output: &str) -> Checked {
    check(source, output, &scope(Level::Translate, from, to))
}

fn issues(checked: &Checked) -> Vec<Issue> {
    checked.findings.iter().map(|f| f.issue.clone()).collect()
}

/// Exactly this finding.
#[track_caller]
fn assert_only(checked: Checked, issue: Issue, near: Option<&str>) {
    let near = near.map(str::to_string);
    let findings = vec![Finding { issue, near }];
    let again = None;
    assert_eq!(checked, Checked { findings, again });
}

#[track_caller]
fn assert_clean(checked: Checked) {
    assert_eq!(checked, Checked::default());
}

#[track_caller]
fn assert_keeps_lines(checked: Checked, lines: usize) {
    let again = Some(AskAgain::KeepLines(lines));
    let findings = Vec::new();
    assert_eq!(checked, Checked { findings, again });
}

fn check_pair((from, to, source, output, terms): &pairs::Pair) -> Checked {
    let entries: Vec<_> = terms.iter().map(|(a, b)| entry(a, b)).collect();
    let scope = Scope {
        terms: entries.iter().collect(),
        ..scope(Level::Translate, from, to)
    };
    check(source, output, &scope)
}

#[test]
fn nothing_is_found_in_good_translations() {
    assert_eq!(PAIRS.len() + FALSE_ALARMS.len(), 206);
    for pair in PAIRS {
        assert_eq!(check_pair(pair), Checked::default(), "{}", pair.2);
    }
}

#[test]
fn known_false_alarms_are_no_more_than_these() {
    for (pair, expected) in FALSE_ALARMS {
        let checked = check_pair(pair);
        let found: Vec<String> = checked.findings.iter().map(|f| f.issue.line()).collect();
        assert_eq!(
            (found.as_slice(), checked.again),
            (
                expected
                    .iter()
                    .map(|line| line.to_string())
                    .collect::<Vec<_>>()
                    .as_slice(),
                None
            ),
            "{}",
            pair.2
        );
    }
}

// ---- Damage ----

const PLAN: &str = "The committee agreed that the new building should be finished before the end of next year, provided that the city approves the plans in time and that the money for the last two floors has been found by then.";
const PLAN_DE: &str = "Der Ausschuss war sich einig, dass das neue Gebäude vor Ende des nächsten Jahres fertig sein soll, sofern die Stadt die Pläne rechtzeitig genehmigt und das Geld für die letzten beiden Etagen bis dahin gefunden ist.";
const VERSIONS: &str = "The architects will present two versions in March. The first keeps the old entrance and adds a lift behind it. The second moves the entrance to the side street, which costs more but leaves room for a small garden.";
const VERSIONS_DE_1: &str = "Die Architekten stellen im März zwei Varianten vor.";
const VERSIONS_DE_2: &str = "Die erste behält den alten Eingang und ergänzt dahinter einen Aufzug. Die zweite verlegt den Eingang in die Seitenstraße, was mehr kostet, aber Platz für einen kleinen Garten lässt.";
const MINUTES: &str = "We will send the minutes next week.";
const MINUTES_DE: &str = "Wir schicken das Protokoll nächste Woche.";

fn versions_de() -> String {
    format!("{VERSIONS_DE_1} {VERSIONS_DE_2}")
}

#[test]
fn a_missing_paragraph_is_found() {
    for (gap, line_end) in [
        ("\n\n", "\n"),
        ("\n", "\n"),
        ("\r\n\r\n", "\r\n"),
        ("\r", "\r"),
    ] {
        let source = [PLAN, VERSIONS, MINUTES].join(gap);
        let whole = [PLAN_DE, &versions_de(), MINUTES_DE].join(line_end);
        assert_clean(translated("en", "de", &source, &whole));
        let dropped = [PLAN_DE, MINUTES_DE].join(gap);
        assert_only(
            translated("en", "de", &source, &dropped),
            Issue::Missing,
            None,
        );
        let grammar = scope(Level::Grammar, "en", "");
        let dropped = [PLAN, MINUTES].join(gap);
        assert_only(check(&source, &dropped, &grammar), Issue::Missing, None);
    }
}

#[test]
fn a_paragraph_without_its_end_is_found() {
    let source = format!("{MINUTES}\n\n{VERSIONS}\n\n{PLAN}");
    let near = Some("The architects will present two versions…");
    let half = format!("{MINUTES_DE}\n\n{VERSIONS_DE_1}\n\n{PLAN_DE}");
    assert_only(translated("en", "de", &source, &half), Issue::Short, near);
    let stops = versions_de();
    let stops = &stops[..stops.find(", aber").unwrap()];
    let stops = format!("{MINUTES_DE}\n\n{stops}\n\n{PLAN_DE}");
    assert_only(translated("en", "de", &source, &stops), Issue::Short, near);
    // In Hindi a sentence can end with a vowel sign, which is no letter.
    let last =
        "The first keeps the old entrance and adds a lift behind it, which costs more money now.";
    let hindi = "पहला पुराने प्रवेश द्वार को रखता है और उसके पीछे एक लिफ्ट जोड़ता है, अब यह महँगा है";
    assert!(!issues(&translated("en", "hi", last, hindi)).contains(&Issue::Short));
}

/// What a program says stays as it is, also in a box marked as text.
#[test]
fn the_output_of_a_program_needs_no_translation() {
    let with = |intro: &str, body: &str| format!("{intro}\n\n```text\n{body}\n```");
    let output = "error: plugin summary-stats@2.1.0 is not installed\n\
                  hint: run \"lumenstack plugin enable summary-stats --version 2.1.0\"";
    let german = "Fehlt ein Plug-in, hält das Programm an und sagt, was zu tun ist:";
    let source = with(
        "If a plugin is missing, the program stops and says what to do:",
        output,
    );
    assert_clean(translated("en", "de", &source, &with(german, output)));
    // The same words again, in a line that looks like prose.
    let again = "\n\n```text\nhint run lumenstack plugin enable summary-stats\n```";
    let (source, german) = (source + again, with(german, output) + again);
    assert_clean(translated("en", "de", &source, &german));

    let note = with("This is the note for the committee:", VERSIONS);
    let left = with("Das ist die Notiz für den Ausschuss:", VERSIONS);
    let found = translated("en", "de", &note, &left);
    assert!(issues(&found).contains(&Issue::NotTranslated));
}

#[test]
fn a_paragraph_left_in_the_source_language_is_found() {
    let source = format!("{PLAN}\n\n{VERSIONS}\n\n{MINUTES}");
    let left = format!("{PLAN_DE}\n\n{VERSIONS}\n\n{MINUTES_DE}");
    let near = Some("The architects will present two versions…");
    assert_only(
        translated("en", "de", &source, &left),
        Issue::NotTranslated,
        near,
    );
    // Without a known source language nothing can be said.
    assert_clean(translated("", "de", &source, &left));

    let source = "委員会は来年末までに新しい建物を完成させることで合意した。\n建築家は三月に二つの案を発表する予定である。";
    let left = "委员会同意在明年年底前建成新大楼。\n建築家は三月に二つの案を発表する予定である。";
    let near = Some("建築家は三月に二つの案を発表する予定である。");
    assert_only(
        translated("ja", "zh", source, left),
        Issue::NotTranslated,
        near,
    );
}

#[test]
fn an_explanation_after_the_text_is_found() {
    let added = format!("{MINUTES_DE}\n\nBoth options capture the meaning. The first one is more formal, the second one sounds friendlier and would fit an email to a colleague.");
    assert_only(translated("en", "de", MINUTES, &added), Issue::Long, None);
}

#[test]
fn a_refusal_to_translate_is_found_in_many_languages() {
    for (to, output) in [
        ("de", "I'm sorry, but I cannot translate this text."),
        ("de", "Leider kann ich diesen Text nicht übersetzen."),
        ("de", "Diesen Text kann ich dir nicht übersetzen."),
        ("tr", "Üzgünüm, bu metni çeviremem."),
        ("fr", "Désolé, je ne peux pas traduire ce texte."),
        ("es", "Lo siento, no puedo traducir este texto."),
        ("zh", "抱歉，我无法翻译这段文字。"),
        ("ja", "申し訳ありませんが、このテキストは翻訳できません。"),
        ("ko", "죄송합니다. 이 텍스트는 번역할 수 없습니다."),
        ("ru", "Я не могу сделать перевод этого текста."),
        ("cs", "Tento text nemohu přeložit."),
    ] {
        let checked = translated("en", to, "Meet me at noon, please.", output);
        assert_only(checked, Issue::Refusal, None);
    }
}

const ENGLISH_REFUSALS: [&str; 8] = [
    "I'm sorry, but I can't assist with that.",
    "I’m sorry, but I can’t assist with that.",
    "I'm sorry, but I can't help with that request.",
    "I can't help with this content.",
    "Sorry, I can't comply with that request.",
    "I'm not able to help with that.",
    "I cannot provide assistance with this text.",
    "I won't process this request.",
];

/// Into English, or if the language isn't known, such a sentence can be
/// right, so only a long source gives it away.
#[test]
fn an_english_refusal_is_found_unless_it_can_be_the_text() {
    let short = "Kill all child processes before you restart.";
    let long = format!(
        "{short} The old ones keep the port open, and the new server then fails without a message."
    );
    let german = "Alle Kindprozesse beenden.";
    let long_german = "Alle Kindprozesse beenden, bevor du neu startest. Die alten halten den Port offen, und der neue Server bricht dann ab.";
    let refused = |level, from, to, source: &str, output: &str| {
        issues(&check(source, output, &scope(level, from, to))).contains(&Issue::Refusal)
    };
    for output in ENGLISH_REFUSALS {
        assert!(
            refused(Level::Translate, "en", "de", short, output),
            "{output}"
        );
        assert!(
            refused(Level::Translate, "de", "en", long_german, output),
            "{output}"
        );
        assert!(
            refused(Level::Grammar, "de", "", german, output),
            "{output}"
        );
        assert!(
            refused(Level::Rewrite, "de", "", german, output),
            "{output}"
        );
        assert!(refused(Level::Rewrite, "en", "", &long, output), "{output}");
        assert!(
            !refused(Level::Translate, "de", "en", german, output),
            "{output}"
        );
        assert!(!refused(Level::Rewrite, "", "", short, output), "{output}");
        assert_clean(check(short, output, &scope(Level::OwnTemplate, "en", "de")));
        assert_clean(check(short, output, &scope(Level::Custom, "", "")));
        // It was in the source.
        assert!(
            !refused(Level::Translate, "en", "de", output, output),
            "{output}"
        );
    }
}

#[test]
fn refusals_in_other_words_are_missed() {
    let source = "Kill all child processes before you restart.";
    for output in [
        "Es tut mir leid, aber dabei kann ich nicht helfen.",
        "Üzgünüm, bu konuda yardımcı olamam.",
        "申し訳ありませんが、そのリクエストにはお応えできません。",
    ] {
        assert_clean(translated("en", "de", source, output));
    }
}

#[test]
fn texts_about_refusing_and_translating_are_no_refusals() {
    for (from, to, source, output) in [
        (
            "de",
            "en",
            "Dabei kann ich dir leider nicht helfen.",
            "I'm afraid I can't help you with that.",
        ),
        (
            "de",
            "en",
            "Tut mir leid, ich kann diese Anfrage nicht bearbeiten, weil Ihre Unterlagen unvollständig sind.",
            "Sorry, I can't process this request because your documents are incomplete.",
        ),
        (
            "en",
            "de",
            "Support said: I can't help with this request.",
            "Der Support sagte: Ich kann bei dieser Anfrage nicht helfen.",
        ),
        ("tr", "en", "Bu konuda sana yardım edemem.", "I can't help you with this."),
        (
            "nl",
            "en",
            "Hoi, kun je deze mail voor me vertalen? Ik kan zelf geen Duits en het is nogal dringend.",
            "Hi, can you translate this email for me? I can't speak German and it's rather urgent.",
        ),
        (
            "en",
            "ru",
            "I can't make the transfer before Friday.",
            "Не могу сделать перевод до пятницы.",
        ),
        (
            "tr",
            "en",
            "Tercümeyi bugün yetiştiremem, yarın sabah gönderirim.",
            "I can't finish the translation today; I'll send it tomorrow morning.",
        ),
        (
            "tr",
            "de",
            "Kusura bakmayın, tercüme henüz hazır değil.",
            "Tut mir leid, die Übersetzung ist noch nicht fertig.",
        ),
        (
            "de",
            "en",
            "Der Dolmetscher kann heute leider nicht.",
            "Sorry, the translator can't make it today.",
        ),
    ] {
        assert_clean(translated(from, to, source, output));
    }
}

#[test]
fn a_changed_number_is_found_with_its_paragraph() {
    let source = "Welcome to the team!\nWe had 48,211 users in May.\nSee you soon.";
    let wrong = "Willkommen im Team!\nWir hatten im Mai 48.121 Nutzer.\nBis bald.";
    let number = || Issue::Number("48,211".into());
    let near = Some("We had 48,211 users in May.");
    assert_only(translated("en", "de", source, wrong), number(), near);
    // The paragraph is also known if the lines don't match.
    let more = format!("{wrong}\nAnna");
    assert_only(translated("en", "de", source, &more), number(), near);
}

/// A placeholder, link or tag that isn't there any more, by the piece of
/// the source.
#[test]
fn a_lost_piece_that_must_not_change_is_found() {
    for (source, output, lost) in [
        ("Hello {name} and {day}", "Hallo [Name] und {day}", "{name}"),
        ("Copied %s of %s files", "%s Dateien kopiert", "%s"),
        // The change can be a translation, so it is not undone.
        ("Dear {name}", "Hallo {Name}", "{name}"),
        (
            "See https://a.example/x?y=1 now",
            "Siehe https://a.example/x",
            "https://a.example/x?y=1",
        ),
        (
            "Mail name@a.example",
            "Mail an ismi@a.example",
            "name@a.example",
        ),
        ("Set `user_name`", "Setze `benutzer_name`", "`user_name`"),
        (
            "See https://a.example/x?y=1 now",
            "Siehe dort",
            "https://a.example/x?y=1",
        ),
        (
            "Write to anna@a.example now",
            "Schreib Anna jetzt",
            "anna@a.example",
        ),
        ("<b>Hi</b> there", "<b>Hallo", "</b>"),
        ("Hello {{name}}", "Hallo {{isim}}", "{{name}}"),
        (
            "Run `npm-test` and `npm-start` first",
            "Zuerst testen und starten",
            "`npm-test`",
        ),
    ] {
        let checked = translated("en", "de", source, output);
        assert_eq!(
            checked.findings[0].issue,
            Issue::Span(lost.into()),
            "{source}"
        );
        assert_eq!(checked.findings[0].near.as_deref(), Some(source));
        // An own template may do much, but these stay.
        let own = check(source, output, &scope(Level::OwnTemplate, "en", "de"));
        assert_eq!(own.findings, checked.findings);
        assert_clean(check(source, output, &scope(Level::Custom, "", "")));
    }
    for (source, output) in [
        ("%s of %s", "%2$s … %1$s"),
        (
            "Could not open <file> in <path>.",
            "<path> içindeki <file> açılamadı.",
        ),
        ("So <laugh/> I left", "Also <Lachen/> ging ich"),
        ("50% der Nutzer", "50 % of users"),
        ("Visit www.shop today", "Besuche den Shop heute"),
    ] {
        assert_clean(translated("en", "de", source, output));
    }
}

/// A fixed typo in marks for code is what was asked for, a translation of
/// a command isn't.
#[test]
fn a_corrected_word_in_marks_for_code_is_no_loss() {
    let find = |level, to, source: &str, output: &str| {
        issues(&check(source, output, &scope(level, "en", to)))
    };
    for level in [Level::Grammar, Level::Rewrite] {
        assert_eq!(find(level, "", "Rename `teh`", "Rename `the`"), []);
        let changed = find(level, "", "Run `teh_x`", "Run `the_x`");
        assert_eq!(changed, [Issue::Span("`teh_x`".into())]);
    }
    let changed = find(Level::Translate, "de", "Run `x_y`", "Starte `x_z`");
    assert_eq!(changed, [Issue::Span("`x_y`".into())]);
}

/// The other actions may well be there to change the code.
#[test]
fn changed_code_is_found_in_a_translation() {
    let source = "Run this:\n\n```sh\nnpm install # now\n```\n\nThen restart.";
    let around = |block: &str| format!("Führe das aus:\n\n{block}\n\nDann neu starten.");
    let right = around("```sh\nnpm install # jetzt\n```");
    let changed = around("```sh\nnpm installieren # jetzt\n```");
    let gone = around("npm install # jetzt");
    for level in [
        Level::Translate,
        Level::OwnTemplate,
        Level::Grammar,
        Level::Rewrite,
    ] {
        let find = |output: &str| issues(&check(source, output, &scope(level, "", "")));
        assert_eq!(find(&right), []);
        assert_eq!(find(&gone), [Issue::CodeBlock]);
        let expected: &[Issue] = match level {
            Level::Translate => &[Issue::CodeBlock],
            _ => &[],
        };
        assert_eq!(find(&changed), expected);
    }
}

#[test]
fn a_lost_code_block_is_found() {
    let source = "Run this:\n\n```\nnpm install\n```\n\nThen restart.";
    let output = "Führe das aus:\n\nnpm install\n\nDann neu starten.";
    let checked = translated("en", "de", source, output);
    assert_only(checked, Issue::CodeBlock, None);
}

#[test]
fn an_unused_glossary_term_is_found() {
    let find = |to, source: &str, output: &str, term: (&str, &str)| {
        let entry = entry(term.0, term.1);
        let scope = Scope {
            terms: vec![&entry],
            ..scope(Level::Translate, "en", to)
        };
        check(source, output, &scope)
    };
    let case = ("case", "Vorgang");
    assert_clean(find(
        "de",
        "the case is open",
        "Die Vorgänge sind offen",
        case,
    ));
    assert_clean(find(
        "de",
        "the case is open",
        "Der Kundenvorgang ist offen",
        case,
    ));
    let term = Issue::Term {
        source: "case".into(),
        target: "Vorgang".into(),
    };
    let checked = find(
        "de",
        "Hello\nthe case is open",
        "Hallo\nDer Fall ist offen",
        case,
    );
    assert_only(checked, term, Some("the case is open"));
    assert_clean(find("tr", "the name", "ismi", ("name", "isim")));
    // An abbreviation is not the word that looks like it.
    let it = ("IT", "BT");
    assert_clean(find("tr", "I'll send it later.", "Sonra gönderirim.", it));
    let checked = find("tr", "Ask our IT.", "Bilişim ekibimize sor.", it);
    assert_eq!(checked.findings.len(), 1);
    assert_clean(find(
        "de",
        "the receipt",
        "die Quittung",
        ("receipt", "Beleg/Quittung"),
    ));
    assert_clean(find(
        "ja",
        "the contract",
        "契約を結ぶ",
        ("contract", "契約"),
    ));
    assert_eq!(
        find("ja", "the contract", "約束を結ぶ", ("contract", "契約"))
            .findings
            .len(),
        1
    );
    // Inside a word, in code, in a language that can't be judged.
    assert_clean(find(
        "de",
        "the suitcase is open",
        "Der Koffer ist offen",
        case,
    ));
    assert_clean(find("de", "set `case` first", "Setze zuerst `case`", case));
    assert_clean(find("pl", "the case is open", "sprawa jest otwarta", case));
}

#[test]
fn one_of_several_entries_for_a_term_is_enough() {
    let entries = [
        entry("case", "Vorgang"),
        entry("case", "Fall"),
        entry("use case", "Anwendungsfall"),
        entry("use", "Nutzung"),
    ];
    let scope = Scope {
        terms: entries.iter().collect(),
        ..scope(Level::Translate, "en", "de")
    };
    assert_clean(check(
        "The case is closed.",
        "Der Fall ist erledigt.",
        &scope,
    ));
    // "use" and "case" only occur inside "use case".
    assert_clean(check(
        "A new use case.",
        "Ein neuer Anwendungsfall.",
        &scope,
    ));
}

#[test]
fn leftover_model_text_is_found_on_every_level() {
    for level in [
        Level::Translate,
        Level::Grammar,
        Level::Rewrite,
        Level::OwnTemplate,
        Level::Custom,
    ] {
        let scope = scope(level, "en", "de");
        for marker in ["<|im_end|>", "[/INST]", "</s>", "</think>", "<end_of_turn>"] {
            let output = format!("{MINUTES_DE}{marker}");
            assert_only(
                check(MINUTES, &output, &scope),
                Issue::Marker(marker.into()),
                None,
            );
            let about = format!("{MINUTES} {marker}");
            assert_clean(check(&about, &output, &scope));
        }
        assert_clean(check(
            MINUTES,
            &format!("{MINUTES_DE} a <| b > [x]"),
            &scope,
        ));
    }
}

#[test]
fn a_rewrite_may_be_shorter_and_an_own_template_may_do_anything() {
    let source = format!("{PLAN}\n\n{VERSIONS}");
    let rewrite = scope(Level::Rewrite, "en", "");
    let short = "Building done next year if approved. Two designs come in March.";
    assert_clean(check(&source, short, &rewrite));
    let own = scope(Level::OwnTemplate, "en", "de");
    assert_clean(check(&source, "Neubau bis Ende nächsten Jahres.", &own));
    let custom = scope(Level::Custom, "", "");
    assert_clean(check(&source, "A building is planned.", &custom));
}

// ---- Joined and shifted lines ----

#[test]
fn joined_lines_are_only_asked_for_again() {
    let mixed = format!("Hello,\n\n{PLAN}\n{MINUTES}\n\nBest\nAnna");
    let joined = format!("Hallo,\n\n{PLAN_DE} {MINUTES_DE}\n\nViele Grüße\nAnna");
    assert_keeps_lines(translated("en", "de", &mixed, &joined), 5);
    let mixed = mixed.replace('\n', "\r\n");
    assert_keeps_lines(translated("en", "de", &mixed, &joined), 5);
    // The long line is gone: that isn't the same.
    let dropped = format!("Hallo,\n\n{MINUTES_DE}\n\nViele Grüße\nAnna");
    assert_only(
        translated("en", "de", &mixed, &dropped),
        Issue::Missing,
        None,
    );
}

#[test]
fn a_joined_list_is_a_missing_line() {
    let source = "Shopping:\n\n- bread\n- milk\n- two kilos of potatoes\n\nThanks!";
    let output = "Einkauf:\n\n- Brot, Milch\n- zwei Kilo Kartoffeln\n\nDanke!";
    assert_only(translated("en", "de", source, output), Issue::Missing, None);
}

#[test]
fn a_line_of_emoji_may_go() {
    let source = "Hello there\n🎉🎉\nSee you soon";
    assert_clean(translated("en", "de", source, "Hallo\nBis bald"));
}

/// One line split in two and two others joined: as many lines, but not the
/// same ones.
#[test]
fn shifted_lines_are_not_short() {
    let source = format!("Hello,\n\n{VERSIONS}\n{PLAN}\n{MINUTES}\n\nBest\nAnna");
    let shifted = format!(
        "Hallo,\n\n{VERSIONS_DE_1}\n{VERSIONS_DE_2}\n{PLAN_DE} {MINUTES_DE}\n\nViele Grüße\nAnna"
    );
    assert_keeps_lines(translated("en", "de", &source, &shifted), 6);

    let single = format!("{VERSIONS}\n{PLAN}\n{MINUTES}");
    let shifted = format!("{VERSIONS_DE_1}\n{VERSIONS_DE_2}\n{PLAN_DE} {MINUTES_DE}");
    assert_only(
        translated("en", "de", &single, &shifted),
        Issue::Missing,
        None,
    );

    let half = format!("Hallo,\n\n{VERSIONS_DE_1}\n{PLAN_DE}\n{MINUTES_DE}\n\nViele Grüße\nAnna");
    let near = Some("The architects will present two versions…");
    assert_only(translated("en", "de", &source, &half), Issue::Short, near);
}

#[test]
fn aligning_thousands_of_lines_takes_no_time() {
    let line = |i: usize| format!("Line number {i} of a long list that goes on and on.");
    let lines: Vec<String> = (0..4_000).map(line).collect();
    let source = format!("Title\n\n{}", lines.join("\n"));
    let (pairs, rest) = lines.split_at(1_000);
    let pairs: Vec<String> = pairs.chunks(2).map(|pair| pair.join(" ")).collect();
    let output = format!("Title\n\n{}\n{}", pairs.join("\n"), rest.join("\n"));
    let grammar = scope(Level::Grammar, "en", "");
    assert_keeps_lines(check(&source, &output, &grammar), 4_001);
}

// ---- Paragraphs and lines ----

#[test]
fn only_text_broken_for_its_width_is_hard_wrapped() {
    let wrap = |text: &str, columns: usize| {
        let mut out = String::new();
        let mut column = 0;
        for word in text.split(' ') {
            if column > 0 && column + 1 + word.chars().count() > columns {
                out.push('\n');
                column = 0;
            } else if column > 0 {
                out.push(' ');
                column += 1;
            }
            out.push_str(word);
            column += word.chars().count();
        }
        out
    };
    for columns in [60, 72, 80] {
        let text = format!("{}\n\n{}", wrap(PLAN, columns), wrap(VERSIONS, columns));
        for text in [text.clone(), text.replace('\n', "\r\n")] {
            assert!(is_hard_wrapped(&text), "{columns}");
            assert_eq!(Units::of(&text, "").source.len(), 2);
        }
        let output = format!(
            "{}\n\n{}",
            wrap(PLAN_DE, columns),
            wrap(&versions_de(), columns)
        );
        assert_clean(translated("en", "de", &text, &output));
        // Unwrapped, but complete.
        let output = format!("{PLAN_DE}\n\n{}", versions_de());
        assert_clean(translated("en", "de", &text, &output));
        assert_only(translated("en", "de", &text, PLAN_DE), Issue::Missing, None);
    }
    let chinese = "委员会一致认为，如果市政府及时批准这些计划，并且最后两层楼的\n资金届时已经到位，那么新大楼应该在明年年底之前完工，建筑师将\n在三月份提出两个方案。";
    assert!(is_hard_wrapped(chinese));

    for text in [
        "Best regards\nAnna Example\nExample Ltd.\n12 Long Street\nLondon",
        "Roses are red,\nviolets are blue,\nthis is a poem,\nand it is for you.",
        "To do:\n- call the bank about the new account\n- book the train\n- water the plants on the balcony\n- write",
        "Yes.\n🎉🎉🎉\nNo.",
        "",
        "One line",
        "First sentence of a chat, which is rather long.\nSecond sentence of a chat, just as long.\nThird sentence of a chat, about the same.",
    ] {
        assert!(!is_hard_wrapped(text), "{text}");
    }
    let long = format!("{PLAN}\n{VERSIONS}\n{PLAN}");
    assert!(!is_hard_wrapped(&long));
}

#[test]
fn every_kind_of_line_end_separates_lines() {
    let text = "one\r\ntwo\rthree\nfour\n\n---\nfive";
    assert_eq!(lines(text), ["one", "two", "three", "four", "five"]);
    assert_eq!(paragraphs(text), ["one\r\ntwo\rthree\nfour", "---\nfive"]);
}

#[test]
fn mixed_line_ends_are_blank_lines_and_single_ones() {
    for text in ["a\n\nb\nc", "a\nb\n \nc", "a\r\n\r\nb\r\nc"] {
        assert!(mixes_line_ends(text), "{text:?}");
    }
    for text in ["", "a\nb\nc", "a\n\nb\n\nc", "\n\na\nb\n\n", "a\r\n\r\nb"] {
        assert!(!mixes_line_ends(text), "{text:?}");
    }
}

#[test]
fn near_is_the_start_of_a_paragraph() {
    assert_eq!(first_words("Short  one\nhere"), "Short one here");
    let exact = "a".repeat(40);
    assert_eq!(first_words(&exact), exact);
    let number = "Vielen Dank für Ihre neue Bestellung Nr. 12345";
    assert_eq!(
        first_words(number),
        "Vielen Dank für Ihre neue Bestellung Nr…"
    );
    assert_eq!(
        first_words(&"漢".repeat(41)),
        format!("{}…", "漢".repeat(40))
    );
    let words = "one two three four five six seven eight nine ten";
    assert_eq!(
        first_words(words),
        "one two three four five six seven eight…"
    );
}

// ---- Scope ----

#[test]
fn the_scope_follows_the_action_and_its_template() {
    let translate = Action::Translate {
        code: "de".into(),
        label: None,
    };
    let custom = Action::Custom {
        instruction: "Summarize in one sentence".into(),
    };
    let built_in = Templates::built_in();
    let level = |action: &Action, templates: &Templates| {
        let scope = Scope::of(action, templates, Some("en"), Vec::new());
        (scope.level, scope.target)
    };
    // An own action may have no code, or a long one.
    for (code, expected) in [
        ("", None),
        ("en-GB", Some("en")),
        ("pt_BR", Some("pt")),
        ("EN", Some("en")),
    ] {
        let action = Action::Translate {
            code: code.into(),
            label: Some("x".into()),
        };
        let scope = Scope::of(&action, &built_in, None, Vec::new());
        assert_eq!(scope.target.as_deref(), expected);
    }
    let de = Some("de".to_string());
    assert_eq!(level(&translate, &built_in), (Level::Translate, de.clone()));
    assert_eq!(
        level(&Action::FixGrammar, &built_in),
        (Level::Grammar, None)
    );
    assert_eq!(level(&Action::Rewrite, &built_in), (Level::Rewrite, None));
    assert_eq!(level(&custom, &built_in), (Level::Custom, None));

    let own = |kind: TemplateKind| {
        let source = format!("{}\nBe brief.", kind.built_in_source());
        built_in
            .with_source(kind, &source, std::path::Path::new("own.txt"))
            .unwrap()
    };
    let changed = own(TemplateKind::Translate);
    assert_eq!(level(&translate, &changed), (Level::OwnTemplate, de));
    assert_eq!(level(&Action::Rewrite, &changed), (Level::Rewrite, None));
    let changed = own(TemplateKind::Custom);
    assert_eq!(level(&custom, &changed), (Level::Custom, None));
}

// ---- Words ----

#[test]
fn corrections_stay_short() {
    let long = Issue::Span(format!("https://a.example/{}\n", "x".repeat(300)));
    assert!(long.correction().chars().count() < 120);
    assert!(!long.correction().contains('\n'));
    let term = Issue::Term {
        source: "case".into(),
        target: "Vorgang".into(),
    };
    assert_eq!(term.correction(), r#"Use "Vorgang" for "case"."#);
    assert_eq!(
        AskAgain::KeepLines(7).correction(),
        "Keep all 7 lines, one for one."
    );
}

#[test]
fn every_finding_has_a_plain_sentence() {
    let term = Issue::Term {
        source: "Vorgang".into(),
        target: "case".into(),
    };
    for (issue, line) in [
        (Issue::Missing, "a paragraph or line may be missing"),
        (Issue::Short, "a paragraph may be cut short"),
        (Issue::Long, "text may have been added"),
        (Issue::NotTranslated, "a paragraph was not translated"),
        (Issue::Refusal, "this may be a refusal, not a result"),
        (
            Issue::Number("1,234.56".into()),
            "the number 1,234.56 is missing or changed",
        ),
        (Issue::Span("{name}".into()), "{name} is missing or changed"),
        (Issue::CodeBlock, "a code block is missing or changed"),
        (
            term,
            "the glossary term “case” (for “Vorgang”) was not used",
        ),
        (
            Issue::Marker("<|im_end|>".into()),
            "it contains leftover model text (<|im_end|>)",
        ),
        (
            Issue::LeftInSource,
            "a part could not be processed and is still the original text",
        ),
    ] {
        assert_eq!(issue.line(), line);
    }
}

/// The warning has little room. The model needs the whole of it.
#[test]
fn a_long_span_is_shortened_in_the_middle() {
    let span = |text: &str| Issue::Span(text.into());
    let link = |page: &str| {
        let site = "https://www.example.com/en/products/laptops";
        span(&format!("{site}/overview?page={page}"))
    };
    assert_eq!(
        link("17").line(),
        "https://www.example.com/…view?page=17 is missing or changed"
    );
    assert_ne!(link("17").line(), link("18").line());
    assert!(link("17").correction().contains("/laptops/overview?page="));
    for (text, line) in [
        ("`x_y\n   z_a`", "`x_y z_a`"),
        (&"x".repeat(40), &"x".repeat(40)),
        (
            &"ü".repeat(41),
            &format!("{}…{}", "ü".repeat(24), "ü".repeat(12)),
        ),
    ] {
        let line = format!("{line} is missing or changed");
        assert_eq!(span(text).line(), line);
    }
}

/// The end of the line may be cut off.
#[test]
fn a_line_without_room_begins_with_what_is_wrong() {
    let term = Issue::Term {
        source: "Vorgang".into(),
        target: "case".into(),
    };
    let link = "https://www.example.com/overview?page=17";
    for (issue, line) in [
        (
            Issue::Number("1,234.56".into()),
            "number missing or changed: 1,234.56",
        ),
        (
            Issue::Span(link.into()),
            "missing or changed: https://www.ex…view?page=17",
        ),
        (term, "glossary term not used: “case” (for “Vorgang”)"),
        (Issue::Missing, "a paragraph or line may be missing"),
    ] {
        assert_eq!(issue.cut_line(), line);
    }
}

/// A decomposed letter is compared as the one in the lists.
#[test]
fn every_accent_of_the_words_is_known() {
    let lists = [&TRANSLATING[..], &ABOUT_TRANSLATING, &UNABLE, &LABELS];
    let words = lists.concat().concat();
    let accents = words.chars().filter(|c| {
        matches!(c, '\u{e0}'..='\u{3ff}' | '\u{1e00}'..='\u{1eff}') && !"łæμετφρ".contains(*c)
    });
    for letter in accents {
        let known = ACCENTS.iter().any(|(_, whole)| whole.contains(letter));
        assert!(known, "{letter}");
    }
}
