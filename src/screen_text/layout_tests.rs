use super::*;
use std::collections::HashMap;

const EM: f32 = 20.0;
/// Width of a character. Wide ones take two.
const CHAR: f32 = 10.0;

/// A word as its letters stand on the baseline.
fn word(text: &str, x: f32, baseline: f32) -> OcrWord {
    let probe = |b: f32| OcrWord {
        text: text.into(),
        rect: Rect {
            l: 0.0,
            t: 0.0,
            r: 1.0,
            b,
        },
        quality: Quality::Good,
    };
    // Turn the measure around: a box of height 1 tells the factor.
    let (size, descent) = size_and_descent(&probe(1.0));
    let (height, descent) = (EM / size as f32, EM * descent as f32);
    OcrWord {
        rect: Rect {
            l: x,
            t: baseline + descent - height,
            r: x + columns_of(text) as f32 * CHAR,
            b: baseline + descent,
        },
        ..probe(1.0)
    }
}

fn line(text: &str, x: f32, baseline: f32) -> OcrLine {
    let mut words = Vec::new();
    let mut column = 0;
    for part in text.split(' ') {
        if !part.is_empty() {
            words.push(word(part, x + column as f32 * CHAR, baseline));
        }
        column += columns_of(part) + 1;
    }
    OcrLine {
        words,
        whole: false,
    }
}

/// A box around a whole line, as from Vision: a little wider than its letters
/// and `height` em high.
fn whole(text: &str, x: f32, baseline: f32, height: f32) -> OcrLine {
    let width: f64 = text.chars().map(usual_width).sum();
    let middle = baseline - WHOLE_LINE_MIDDLE as f32 * EM;
    OcrLine {
        words: vec![OcrWord {
            text: text.into(),
            rect: Rect {
                l: x,
                t: middle - height / 2.0 * EM,
                r: x + (width + WHOLE_LINE_MARGINS) as f32 * EM,
                b: middle + height / 2.0 * EM,
            },
            quality: Quality::Good,
        }],
        whole: true,
    }
}

/// A page as it is drawn here: 1.4 em from one line to the next, half an em
/// per character. Tesseract reads across the gaps, so a row is one line.
fn page(drawing: &str) -> Vec<OcrLine> {
    spaced(drawing, 1.4)
}

/// The same with `pitch` em from one line to the next.
fn spaced(drawing: &str, pitch: f32) -> Vec<OcrLine> {
    drawing
        .trim_matches('\n')
        .lines()
        .enumerate()
        .filter(|(_, row)| !row.trim().is_empty())
        .map(|(i, row)| line(row, 0.0, pitch * EM * (i + 1) as f32))
        .collect()
}

/// The same as Vision sees it: a box around every piece.
fn boxed(drawing: &str, pitch: f32) -> Vec<OcrLine> {
    let mut out = Vec::new();
    for (i, row) in drawing.trim_matches('\n').lines().enumerate() {
        for part in row
            .split("  ")
            .map(str::trim)
            .filter(|part| !part.is_empty())
        {
            let at = part.as_ptr() as usize - row.as_ptr() as usize;
            let x = columns_of(&row[..at]) as f32 * CHAR;
            // Its characters are half an em wide, as everywhere here.
            let mut one = whole(part, x, pitch * EM * (i + 1) as f32, 1.2);
            one.words[0].rect.r = x + columns_of(part) as f32 * CHAR;
            out.push(one);
        }
    }
    out
}

fn read(drawing: &str) -> String {
    text(&page(drawing))
}

#[test]
fn nothing_and_one_word() {
    assert_eq!(text(&[]), "");
    assert_eq!(read("OK"), "OK");
    assert_eq!(read("Weiter"), "Weiter");
    assert!(font_size(&[]).is_none());
}

#[test]
fn the_font_size_does_not_depend_on_the_letters() {
    for sample in [
        "news",
        "Über",
        "Straße,",
        "gap",
        "to",
        "(12)",
        "日本",
        "한국어",
    ] {
        let size = font_size(&[line(sample, 0.0, 50.0)]).unwrap();
        assert!((size - f64::from(EM)).abs() < 0.01, "{sample}: {size}");
    }
    let size = font_size(&[whole("a whole line", 0.0, 50.0, 1.2)]).unwrap();
    assert!((size - f64::from(EM)).abs() < 0.01, "whole line: {size}");
}

#[test]
fn a_sentence_over_several_lines_becomes_one() {
    let text = read(
        "
The transfer cannot be paused once it
has started, so make sure that nobody
is working on the old server.
",
    );
    assert_eq!(
        text,
        "The transfer cannot be paused once it has started, so make sure that nobody is \
         working on the old server."
    );
}

#[test]
fn hyphens_at_the_end_of_a_line() {
    let german = read(
        "
Wir suchen jemanden, der eine Über-
setzung der Anleitung für das Info-
Blatt schreibt und dabei die Vor-
und Nachteile beider Geräte nennt.
",
    );
    assert_eq!(
        german,
        "Wir suchen jemanden, der eine Übersetzung der Anleitung für das Info-Blatt \
         schreibt und dabei die Vor- und Nachteile beider Geräte nennt."
    );
    let turkish = read(
        "
Kütüphanemizin yenilenmesi nedeniy-
le kitapların süresi kendiliğinden
uzatılacak, okuyucular beklemeyecek.
",
    );
    assert!(turkish.contains("nedeniyle kitapların"), "{turkish}");
    let mut number = "seit 2019-".to_string();
    glue(&mut number, "2021");
    assert_eq!(
        number, "seit 2019- 2021",
        "a dash after a digit is no hyphen"
    );
}

#[test]
fn scripts_without_spaces_are_joined_without_one() {
    assert_eq!(
        read(
            "
工事は予定より三週間早く終わった。開通後
は、駅から病院までの所要時間が半分になる
見込みだ。
"
        ),
        "工事は予定より三週間早く終わった。開通後は、駅から病院までの所要時間が半分になる見込みだ。"
    );
    assert_eq!(
        read(
            "
ห้องสมุดจะปิดปรับปรุงตลอดเดือนนี้และ
จะเปิดให้บริการอีกครั้งในเดือนหน้า
"
        ),
        "ห้องสมุดจะปิดปรับปรุงตลอดเดือนนี้และจะเปิดให้บริการอีกครั้งในเดือนหน้า"
    );
    assert_eq!(
        read(
            "
주문하신 상품이 발송되었습니다. 배송에는
삼일에서 오일이 걸립니다.
"
        ),
        "주문하신 상품이 발송되었습니다. 배송에는 삼일에서 오일이 걸립니다."
    );
}

#[test]
fn thai_words_of_one_phrase_stay_together_and_phrases_apart() {
    let phrase = |x: f32| [word("ห้อง", x, 50.0), word("สมุด", x + 41.0, 50.0)];
    let words = phrase(0.0).into_iter().chain(phrase(95.0)).collect();
    let lines = [OcrLine {
        words,
        whole: false,
    }];
    assert_eq!(text(&lines), "ห้องสมุด ห้องสมุด");
}

#[test]
fn columns_are_read_one_after_the_other() {
    let text = read(
        "
The river had been rising since         In the evening the sky finally
the early hours, and by noon the        cleared. Engineers inspected
lower meadow was under water and        the dam and found no damage at
nobody could reach the barn.            all on either side of it.
",
    );
    assert_eq!(
        text,
        "The river had been rising since the early hours, and by noon the lower meadow was \
         under water and nobody could reach the barn.\n\nIn the evening the sky finally \
         cleared. Engineers inspected the dam and found no damage at all on either side of it."
    );
}

/// Far apart, lines look like the rows of a table. Text tells itself: it goes
/// on in the next line.
#[test]
fn columns_with_generous_lines_are_columns() {
    let columns = "
The harbour office opens at seven,      Tourists think it is a local
but the ferry crew is there much        recipe. In fact it came with a
earlier to take the first cars on       cook from the capital, who had
board before the fog comes in.          only lost his way in the storm.
";
    let rows = "
Ferry to the northern islands           Every day except on Sundays
Night bus to the central station        Friday and Saturday after one
Guided walk around the old walls        From May until late September
Market on the square by the river       Wednesdays in the morning only
";
    for pitch in [1.4, 1.6, 1.75, 1.85] {
        for lines in [spaced(columns, pitch), boxed(columns, pitch)] {
            let text = text(&lines);
            assert!(text.starts_with("The harbour office opens at seven, but the"));
            assert!(text.contains("fog comes in.\n\nTourists think"), "{text}");
        }
    }
    for pitch in [1.75, 1.85, 2.2] {
        for lines in [spaced(rows, pitch), boxed(rows, pitch)] {
            let text = text(&lines);
            assert_eq!(text.matches('\t').count(), 4, "{pitch}: {text}");
            assert!(text.contains("central station\tFriday"), "{text}");
        }
    }
}

#[test]
fn a_sentence_runs_on_into_the_next_column() {
    let text = read(
        "
The mayor asked everybody to            is known, and the buses follow
stay away from the valley road          the normal timetable again on
until the state of the bridge           Monday, but the ferry does not.
",
    );
    assert!(text.contains("state of the bridge is known, and"), "{text}");
}

#[test]
fn a_table_stays_in_rows() {
    let text = read(
        "
Product          Units       Price
Desk lamp        12          24.50
Office chair     4           189.00
",
    );
    assert_eq!(
        text,
        "Product\tUnits\tPrice\nDesk lamp\t12\t24.50\nOffice chair\t4\t189.00"
    );
}

#[test]
fn a_wrapped_cell_belongs_to_its_row() {
    let text = read(
        "
Storage       Five gigabytes for each        One terabyte for each
              user, shared with mail         user, with old versions

Support       Answers from other users       A person who answers
              within a few days              within one working day
",
    );
    assert_eq!(
        text,
        "Storage\tFive gigabytes for each user, shared with mail\tOne terabyte for each user, \
         with old versions\nSupport\tAnswers from other users within a few days\tA person who \
         answers within one working day"
    );
}

/// A row that doesn't repeat what stands in its first column.
#[test]
fn a_row_with_an_empty_first_cell_is_a_row() {
    let agenda = "
9 March       Board meeting at the harbour       Tove
              Visit from the insurance           Marit
10 March      Inspection of the pier             Ivar
              Lunch with the new captain         Tove
";
    let expected = "9 March\tBoard meeting at the harbour\tTove\nVisit from the insurance\tMarit\n\
                    10 March\tInspection of the pier\tIvar\nLunch with the new captain\tTove";
    for pitch in [1.4, 1.7] {
        assert_eq!(text(&spaced(agenda, pitch)), expected);
        assert_eq!(text(&boxed(agenda, pitch)), expected);
    }
}

/// Boxes of Vision. The rows are 22 pixels apart, but by these boxes some are
/// only 20.
#[test]
fn uneven_boxes_make_the_same_rows() {
    let lines = [
        ("Engine", [6.0, 7.0, 55.0, 24.0]),
        ("Body", [6.0, 71.0, 44.0, 92.0]),
        ("Power", [78.0, 6.0, 125.0, 23.0]),
        ("Torque", [78.0, 27.0, 128.0, 46.0]),
        ("Fuel", [79.0, 51.0, 112.0, 67.0]),
        ("Length", [79.0, 73.0, 127.0, 92.0]),
        ("Width", [78.0, 93.0, 121.0, 112.0]),
        ("81 kW", [150.0, 6.0, 195.0, 22.0]),
        ("240 Nm", [151.0, 29.0, 205.0, 43.0]),
        ("Diesel", [151.0, 51.0, 197.0, 68.0]),
        ("4.31 m", [149.0, 73.0, 198.0, 93.0]),
        ("1.80 m", [149.0, 93.0, 198.0, 114.0]),
    ];
    let lines = lines.map(|(text, [l, t, r, b])| OcrLine {
        words: vec![OcrWord {
            text: text.into(),
            rect: Rect { l, t, r, b },
            quality: Quality::Good,
        }],
        whole: true,
    });
    assert_eq!(
        text(&lines),
        "Engine\tPower\t81 kW\nTorque\t240 Nm\nFuel\tDiesel\n\
         Body\tLength\t4.31 m\nWidth\t1.80 m"
    );
}

/// German nouns begin with a capital, so that alone makes no row. The lines of
/// a cell are closer to each other than the rows.
#[test]
fn a_wrapped_cell_can_go_on_with_a_capital() {
    let cells = "
Speicher      Fünf Gigabyte für jeden         Ein Terabyte für jede
              Nutzer samt Postfach            Nutzerin und alle Dateien

Hilfe         Antworten der anderen           Ein Mensch antwortet am
              Nutzer nach ein paar Tagen      Tag danach
";
    let expected = "Speicher\tFünf Gigabyte für jeden Nutzer samt Postfach\tEin Terabyte für \
                    jede Nutzerin und alle Dateien\nHilfe\tAntworten der anderen Nutzer nach \
                    ein paar Tagen\tEin Mensch antwortet am Tag danach";
    assert_eq!(read(cells), expected);
    assert_eq!(text(&boxed(cells, 1.4)), expected);
}

#[test]
fn text_from_top_to_bottom_is_noticed() {
    // Two columns, as in the balloons of a comic.
    let mut lines = Vec::new();
    for (i, pair) in ["まも", "だう", "早帰", "いる", "よの"].iter().enumerate() {
        let y = 1.3 * EM * (i + 1) as f32;
        let mut row = Vec::new();
        for (k, c) in pair.chars().enumerate() {
            row.extend(line(&c.to_string(), 2.0 * EM * k as f32, y).words);
        }
        lines.push(OcrLine {
            words: row,
            whole: false,
        });
    }
    assert!(runs_downwards(&lines));
    // Tesseract often takes the characters of a usual line one by one too.
    let across: Vec<OcrLine> = (1..5)
        .map(|i| {
            let mut words = Vec::new();
            for (k, c) in "新しい橋が開通".chars().enumerate() {
                words.extend(line(&c.to_string(), EM * k as f32, 1.6 * EM * i as f32).words);
            }
            OcrLine {
                words,
                whole: false,
            }
        })
        .collect();
    assert!(!runs_downwards(&across));
    assert!(!runs_downwards(&page(
        "日   月   火   水\n\n1    2    3    4"
    )));
    assert!(!runs_downwards(&[]));
}

#[test]
fn single_lines_of_equal_length_stay_lines() {
    let kept = |drawing: &str| {
        let lines: Vec<&str> = drawing.trim_matches('\n').lines().collect();
        assert_eq!(read(drawing), lines.join("\n"));
    };
    kept(
        "
08:30 - 09:15 Doors open and coffee
09:15 - 10:00 How ropes are made
",
    );
    kept(
        "
06:12:09 INFO ferry[214]: pump 2 started
06:12:11 WARN ferry[214]: pressure 1.8 bar
06:12:40 INFO ferry[214]: pump 2 stopped
",
    );
    kept(
        "
lighthouse keeper jobs near me
lighthouse for sale by owner
lighthouse hotel with sauna
",
    );
    kept(
        "
the tide went out and took the key,
the door was left for you and me,
we knocked and nobody was home.
",
    );
}

#[test]
fn a_sentence_without_a_comma_is_one_line() {
    let one = |drawing: &str| {
        let words: Vec<&str> = drawing.split_whitespace().collect();
        assert_eq!(read(drawing), words.join(" "));
    };
    one("
the report says that the harbour office
opens again on Monday and that no boat
has to leave before the end of the year.
");
    // A comma inside a line, but no end: the area was cut off here.
    one("
the report says that the harbour office
opens again on Monday, so no boat has to
leave before the end of the year and the
");
    // The end of a paragraph, and two sentences that happen to end a line.
    one("
before the first of March in the office.
The market is closed on Wednesday since
the trees around it have to be cut down.
Please leave your wishes in the wooden
box beside the entrance of the building.
");
    // A heading of two lines.
    one("
A longer day for the visitors of the
Harbour Museum begins this summer
");
}

#[test]
fn hyphens_of_a_word_or_an_address_stay() {
    let joined = |drawing: &str| read(&drawing.replace('|', "\n"));
    assert_eq!(
        joined("The form is at example.org/part-|time/re-entry for all who need it."),
        "The form is at example.org/part-time/re-entry for all who need it."
    );
    assert_eq!(
        joined("The house of her brother-in-|law stands beside the harbour."),
        "The house of her brother-in-law stands beside the harbour."
    );
    assert_eq!(
        joined("He asked the captain for one exam-|ple: the bridge that was closed."),
        "He asked the captain for one example: the bridge that was closed."
    );
}

#[test]
fn a_menu_keeps_one_item_per_line() {
    assert_eq!(
        read(
            "
New window          Ctrl+N
Open file…          Ctrl+O
Close
"
        ),
        "New window\tCtrl+N\nOpen file…\tCtrl+O\nClose"
    );
}

#[test]
fn a_sidebar_with_its_own_rhythm_is_read_first() {
    let mut lines = Vec::new();
    for (i, item) in ["Account", "Appearance", "Shortcuts", "Downloads"]
        .iter()
        .enumerate()
    {
        lines.push(line(item, 0.0, 40.0 + 45.0 * i as f32));
    }
    for (i, row) in [
        "Choose how the window looks when you",
        "open it for the first time in the",
        "morning and what happens at night.",
        "The change is applied immediately",
        "and kept on all of your devices.",
    ]
    .iter()
    .enumerate()
    {
        lines.push(line(row, 220.0, 52.0 + 28.0 * i as f32));
    }
    assert_eq!(
        text(&lines),
        "Account\nAppearance\nShortcuts\nDownloads\n\nChoose how the window looks when you \
         open it for the first time in the morning and what happens at night. The change is \
         applied immediately and kept on all of your devices."
    );
}

#[test]
fn line_breaks_that_mean_something_stay() {
    let letter = read(
        "
Hi Lena,
the second draft reads much better than the first one
does. I would only shorten the introduction.
Best wishes
Oskar
",
    );
    assert_eq!(
        letter,
        "Hi Lena,\nthe second draft reads much better than the first one does. I would only \
         shorten the introduction.\nBest wishes\nOskar"
    );
    let list = read(
        "
• Take a photo of the damage on the parcel.
• Send it to us within fourteen days and add
the number that is printed on your receipt.
",
    );
    assert_eq!(
        list,
        "• Take a photo of the damage on the parcel.\n• Send it to us within fourteen days and \
         add the number that is printed on your receipt."
    );
}

#[test]
fn list_markers() {
    for marker in [
        "• a", "- a", "– a", "1. a", "(12) a", "a) b", "« a", "・a", "3.",
    ] {
        assert!(starts_with_list_marker(marker), "{marker}");
    }
    for text in [
        "-5 degrees",
        "1.5 litres",
        "1234. a",
        "and so on",
        "(see",
        "",
        "e.g. this",
    ] {
        assert!(!starts_with_list_marker(text), "{text}");
    }
}

#[test]
fn a_heading_stays_on_its_own_line() {
    let mut lines = vec![line("Your booking is confirmed", 0.0, 40.0)];
    for w in &mut lines[0].words {
        // Half as large again.
        w.rect.t -= 0.5 * (w.rect.b - w.rect.t);
    }
    lines.push(line(
        "The train leaves at nine from platform four and",
        0.0,
        72.0,
    ));
    lines.push(line(
        "arrives in the evening at the central station.",
        0.0,
        100.0,
    ));
    assert_eq!(
        text(&lines),
        "Your booking is confirmed\nThe train leaves at nine from platform four and arrives in \
         the evening at the central station."
    );
}

/// Mirror a page and let the engine deliver words from right to left.
fn mirrored(mut lines: Vec<OcrLine>) -> Vec<OcrLine> {
    for line in &mut lines {
        for w in &mut line.words {
            (w.rect.l, w.rect.r) = (2000.0 - w.rect.r, 2000.0 - w.rect.l);
        }
    }
    lines
}

#[test]
fn arabic_columns_and_tables_go_from_right_to_left() {
    let columns = mirrored(page(
        "
كان النهر يرتفع منذ ساعات الصباح الأولى        وفي المساء صفت السماء أخيرا بعد أسبوع
وفي الظهر غمرت المياه المرج السفلي كله         وفحص المهندسون السد ولم يجدوا أي ضرر
",
    ));
    assert_eq!(
        text(&columns),
        "كان النهر يرتفع منذ ساعات الصباح الأولى وفي الظهر غمرت المياه المرج السفلي كله\n\n\
         وفي المساء صفت السماء أخيرا بعد أسبوع وفحص المهندسون السد ولم يجدوا أي ضرر"
    );
    let table = mirrored(page(
        "
المنتج          السعر
مصباح           24
كرسي            189
",
    ));
    assert_eq!(text(&table), "المنتج\tالسعر\nمصباح\t24\nكرسي\t189");
}

#[test]
fn a_latin_name_inside_arabic_keeps_its_order() {
    // On the screen the name runs from left to right inside the line, and the
    // engine delivers the words in reading order.
    let mut words = Vec::new();
    for (text, x) in [
        ("زر", 300.0),
        ("Mill", 200.0),
        ("Lane", 250.0),
        ("غدا", 150.0),
    ] {
        words.push(word(text, x, 50.0));
    }
    words.push(word("صباحا", 90.0, 50.0));
    let lines = [OcrLine {
        words,
        whole: false,
    }];
    assert_eq!(text(&lines), "زر Mill Lane غدا صباحا");
}

fn with_height(mut line: OcrLine, em: f32) -> OcrLine {
    for w in &mut line.words {
        w.rect.t = w.rect.b - em * EM;
    }
    line
}

#[test]
fn the_sides_of_a_frame_go_and_a_misread_letter_stays() {
    let mut button = vec![with_height(line("|", 0.0, 50.0), 2.0)];
    button[0]
        .words
        .extend(line("Save changes", 40.0, 46.0).words);
    button[0]
        .words
        .extend(with_height(line("|", 200.0, 50.0), 2.0).words);
    assert_eq!(text(&button), "Save changes");

    let mut sentence = with_height(line("|", 0.0, 50.0), 0.7);
    sentence
        .words
        .extend(line("told you not to open that door", 20.0, 50.0).words);
    assert_eq!(text(&[sentence]), "| told you not to open that door");
}

#[test]
fn clean_drops_only_what_the_engine_took_for_a_symbol() {
    let mut line = line("© Settings a", 0.0, 50.0);
    line.words[0].quality = Quality::Bad;
    line.words[2].quality = Quality::Bad;
    let cleaned = clean(vec![line]);
    let words: Vec<&str> = cleaned[0].words.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(words, ["Settings", "a"]);
}

/// A column of arrows or hearts comes as one "word" that is several rows high,
/// and would make one line of all these rows.
#[test]
fn an_i_that_was_read_as_a_line_is_an_i() {
    let read = |drawing: &str, height: f32| {
        let mut lines = page(drawing);
        let bars = lines.iter_mut().flat_map(|l| l.words.iter_mut());
        for bar in bars.filter(|w| w.text == "|") {
            bar.rect.t = bar.rect.b - height * EM;
        }
        text(&clean(lines))
    };
    let question = "Can | bring my bicycle?";
    assert_eq!(read(question, 0.72), "Can I bring my bicycle?");
    assert_eq!(read(question, 1.2), question);
    let menu = "Terms | Privacy | Contact";
    assert_eq!(read(menu, 0.72), menu);
    // The box of a real one can be hardly higher than a capital.
    let command = "cat access.log | grep error | sort";
    assert_eq!(read(command, 0.81), command);
}

/// The single digits of a table, as Tesseract reads them.
#[test]
fn doubtful_scraps_below_each_other_are_a_garbled_column() {
    let garbled = |rows: [(&str, &str, f32); 3], quality| {
        let mut lines = Vec::new();
        for (y, (name, cell, x)) in rows.iter().enumerate() {
            let mut row = line(name, 0.0, 30.0 * y as f32);
            let mut cell = line(cell, *x, 30.0 * y as f32);
            cell.words[0].quality = quality;
            row.words.extend(cell.words);
            lines.push(row);
        }
        has_garbled_column(&lines)
    };
    let track = [
        ("Oldport", "yo", 300.0),
        ("Lakeview", "wo", 302.0),
        ("Airport", "a", 304.0),
    ];
    assert!(garbled(track, Quality::Bad));
    assert!(garbled(track, Quality::Doubtful));
    assert!(!garbled(track, Quality::Good));
    let elsewhere = [track[0], ("Lakeview", "wo", 400.0), ("Airport", "a", 500.0)];
    assert!(!garbled(elsewhere, Quality::Bad), "no column");
    let words = track.map(|(name, _, x)| (name, "platform", x));
    assert!(
        !garbled(words, Quality::Bad),
        "whole words have their own note"
    );

    let mut icons = page("a Oldport\nwo Lakeview\na Airport");
    for row in &mut icons {
        row.words[0].quality = Quality::Bad;
    }
    assert!(!has_garbled_column(&icons), "icons before the rows");
}

#[test]
fn icons_below_each_other_dont_join_the_rows() {
    let rows = "
     What does a season ticket cost?
     Where can I leave my bicycle?
     How do I cancel?
";
    let mut lines = spaced(rows, 2.0);
    let icons = OcrWord {
        text: "くくく".into(),
        rect: Rect {
            l: 0.0,
            t: 24.0,
            r: 14.0,
            b: 122.0,
        },
        quality: Quality::Good,
    };
    lines[1].words.insert(0, icons.clone());
    assert_eq!(
        text(&clean(lines)),
        "What does a season ticket cost?\nWhere can I leave my bicycle?\nHow do I cancel?"
    );
    // The side of a frame is one sign, and in vertical text all boxes are high.
    let kept = |words: Vec<OcrWord>| {
        let lines = clean(vec![OcrLine {
            words,
            whole: false,
        }]);
        lines.iter().map(|l| l.words.len()).sum::<usize>()
    };
    let side = OcrWord {
        text: "|".into(),
        ..icons.clone()
    };
    assert_eq!(kept(vec![side, word("Save", 30.0, 60.0)]), 2);
    let column = |l: f32| OcrWord {
        rect: Rect {
            l,
            r: l + 20.0,
            ..icons.rect
        },
        ..icons.clone()
    };
    assert_eq!(kept(vec![column(0.0), column(40.0), column(80.0)]), 3);
}

/// The boxes of Vision reach into each other, and for the same font one is
/// half as high again as the next.
#[test]
fn boxes_around_whole_lines_of_any_height_are_read_alike() {
    let left = [
        "The transfer cannot be paused once it",
        "has started, so make sure that nobody",
        "is working on the old server.",
    ];
    let right = [
        "Which plan fits best depends on how",
        "many people need to sign in at the",
        "same time on an ordinary day.",
    ];
    let both = format!("{}\n\n{}", left.join(" "), right.join(" "));
    let heights = [1.0, 1.6, 1.2, 1.5, 0.9, 1.4];
    for turn in 0..heights.len() {
        let mut lines = Vec::new();
        for (i, (l, r)) in left.iter().zip(right).enumerate() {
            let height = |k: usize| heights[(turn + 2 * i + k) % heights.len()];
            let baseline = 50.0 + 27.0 * i as f32;
            lines.push(whole(l, 0.0, baseline, height(0)));
            // The gap is 1.6 em wide, the one between the boxes 1.3 em.
            lines.push(whole(r, 375.0, baseline + 9.0, height(1)));
        }
        let gap = lines[1].words[0].rect.l - lines[2].words[0].rect.r;
        assert!(gap < GAP as f32 * EM, "{gap}");
        assert_eq!(text(&lines), both, "turn {turn}");
    }
}

#[test]
fn a_heading_over_a_whole_line_stays_alone() {
    let mut heading = whole("Trains back on schedule", 0.0, 50.0, 1.0);
    heading.words[0].rect.r *= 1.3;
    let lines = [
        heading,
        whole("After two days of delays, all services", 0.0, 80.0, 1.6),
        whole("are running normally again.", 0.0, 107.0, 1.1),
    ];
    assert_eq!(
        text(&lines),
        "Trains back on schedule\nAfter two days of delays, all services are running normally \
         again."
    );
}

#[test]
fn margins_find_the_longest_line_of_a_range() {
    let page = Page {
        em: 20.0,
        right_to_left: false,
        whole: false,
    };
    let lines: Vec<Piece> = [("abc", 0.0), ("a long line", 5.0), ("ab", 40.0)]
        .into_iter()
        .map(|(text, x)| {
            let line = OcrLine {
                words: vec![word(text, x, 50.0)],
                whole: false,
            };
            // The words borrow the line; only the numbers are needed.
            let w = page.word(Box::leak(Box::new(line.words[0].clone())), false, 0);
            page.piece(vec![w], None)
        })
        .collect();
    let margins = Margins::new(&lines);
    assert_eq!(margins.right(-1.0, 10.0), 115.0);
    assert_eq!(margins.right(6.0, 50.0), 60.0);
    assert_eq!(margins.right(50.0, 60.0), f64::NEG_INFINITY);
}

/// A few steps of a fixed random sequence.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % sides
    }
}

#[test]
fn random_boxes_never_panic_and_never_lose_a_word() {
    for seed in 1..=300 {
        let mut dice = Dice((seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let words = 1 + dice.roll(60);
        let mut lines: Vec<OcrLine> = Vec::new();
        for i in 0..words {
            let (l, t) = (dice.roll(900) as f32, dice.roll(700) as f32);
            let word = OcrWord {
                text: format!("w{i}"),
                rect: Rect {
                    l,
                    t,
                    r: l + dice.roll(200) as f32,
                    b: t + dice.roll(60) as f32,
                },
                quality: Quality::Good,
            };
            match lines.last_mut() {
                Some(line) if dice.roll(3) > 0 => line.words.push(word),
                _ => lines.push(OcrLine {
                    words: vec![word],
                    whole: false,
                }),
            }
        }
        let text = text(&lines);
        let mut found: HashMap<&str, usize> = HashMap::new();
        for word in text.split_whitespace() {
            *found.entry(word).or_default() += 1;
        }
        for i in 0..words {
            let word = format!("w{i}");
            assert_eq!(found.get(word.as_str()), Some(&1), "seed {seed}, {word}");
        }
    }
}

/// Rows and columns, cells that are empty or run over several lines, at all
/// distances: what boxes thrown anywhere never become.
#[test]
fn random_tables_and_columns_never_panic_and_never_lose_a_word() {
    for seed in 1..=600 {
        let mut dice = Dice((seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let boxes = dice.roll(2) == 0;
        let (columns, rows) = (1 + dice.roll(4), 1 + dice.roll(14));
        let pitch = 1.0 + dice.roll(15) as f32 / 10.0;
        let wide = 5 + dice.roll(30);
        let mut count = 0;
        let mut lines: Vec<OcrLine> = Vec::new();
        for row in 0..rows {
            for column in 0..columns {
                if dice.roll(4) == 0 {
                    continue;
                }
                let mut cell = String::new();
                while (cell.len() as u64) < wide && (cell.is_empty() || dice.roll(8) > 0) {
                    let start = if dice.roll(3) == 0 { "W" } else { "w" };
                    cell.push_str(&format!("{start}{count} "));
                    count += 1;
                }
                let x = (column * (wide + 4)) as f32 * CHAR + dice.roll(20) as f32;
                let y = (row + 2) as f32 * pitch * EM + dice.roll(6) as f32;
                lines.push(if boxes {
                    whole(cell.trim(), x, y, 0.9 + dice.roll(8) as f32 / 10.0)
                } else {
                    line(cell.trim(), x, y)
                });
            }
        }
        let text = text(&lines).to_lowercase();
        let mut found: Vec<&str> = text.split_whitespace().collect();
        found.sort_unstable();
        let mut all: Vec<String> = (0..count).map(|i| format!("w{i}")).collect();
        all.sort_unstable();
        assert_eq!(found, all, "seed {seed}");
    }
}

/// Quadratic steps would need minutes for these pages.
#[test]
fn five_thousand_lines_take_no_time() {
    let row = |text: &str, i: usize| line(text, 0.0, 28.0 * (i + 1) as f32);
    let prose = "The river had been rising since the early hours of that day";
    let table = "Desk lamp            12            24.50";
    let columns = "The river had been rising since         In the evening the sky finally";
    for sample in [prose, table, columns] {
        let lines: Vec<OcrLine> = (0..5000).map(|i| row(sample, i)).collect();
        let start = std::time::Instant::now();
        let text = text(&lines);
        let took = start.elapsed();
        println!("{} characters in {took:?}", text.len());
        assert!(took.as_secs() < 20, "{took:?} for {sample}");
    }
}
