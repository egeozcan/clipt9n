use super::super::{page_tests, OcrWord, Quality};
use super::*;

fn drawn(w: usize, h: usize, background: u8, draw: impl FnOnce(&mut Grey)) -> Grey {
    let mut grey = Grey::new(w, h, background);
    draw(&mut grey);
    grey
}

fn fill(grey: &mut Grey, area: Area, colour: u8) {
    for y in area.y..area.y + area.h {
        grey.px[y * grey.w + area.x..][..area.w].fill(colour);
    }
}

fn area(x: usize, y: usize, w: usize, h: usize) -> Area {
    Area { x, y, w, h }
}

/// `n` shapes like an H, 6×10 pixels with 3 pixels between them.
fn letters(grey: &mut Grey, x: usize, y: usize, n: usize, colour: u8) {
    for i in 0..n {
        let x = x + 9 * i;
        fill(grey, area(x, y, 2, 10), colour);
        fill(grey, area(x + 4, y, 2, 10), colour);
        fill(grey, area(x, y + 4, 6, 2), colour);
    }
}

fn read_word(area: Area) -> OcrLine {
    OcrLine {
        words: vec![OcrWord {
            text: "HHHHHH".into(),
            rect: Rect {
                l: area.x as f32,
                t: area.y as f32,
                r: (area.x + area.w) as f32,
                b: (area.y + area.h) as f32,
            },
            quality: Quality::Good,
        }],
        whole: false,
    }
}

fn unread(grey: &Grey) -> usize {
    Contrast::new(grey, 1.0).unread(&[])
}

/// The grey of the local picture at a pixel of the original.
fn local_at(grey: &Grey, x: usize, y: usize) -> u8 {
    // Two points per pixel: not doubled, so the pixels can be compared.
    let prepared = Contrast::new(grey, 2.0).picture(usize::MAX);
    assert_eq!(prepared.factor, 1.0);
    prepared.picture.px[(y + BORDER) * prepared.picture.w + x + BORDER]
}

#[test]
fn crop_cuts_and_drops_the_colours() {
    let mut rgb = Rgb {
        w: 4,
        h: 3,
        px: vec![255; 36],
    };
    rgb.px[(4 + 2) * 3..][..3].copy_from_slice(&[255, 0, 0]);
    let grey = crop(&rgb, area(2, 1, 9, 9)).unwrap();
    assert_eq!((grey.w, grey.h), (2, 2), "cut off at the edge");
    assert_eq!(grey.px, [76, 255, 255, 255]);
    assert!(crop(&rgb, area(4, 0, 2, 2)).is_none());
    assert!(crop(&rgb, area(0, 0, 0, 2)).is_none());
}

#[test]
fn small_text_is_doubled_and_gets_a_border() {
    let grey = drawn(50, 20, 250, |g| letters(g, 10, 5, 3, 0));
    let small = prepare(&grey, grey.area(), 1.0, usize::MAX);
    assert_eq!((small.picture.w, small.picture.h), (148, 88));
    assert_eq!(small.picture.px[0], 250, "the border has the page's colour");
    let large = prepare(&grey, grey.area(), 2.0, usize::MAX);
    assert_eq!((large.picture.w, large.picture.h), (74, 44));
    assert_eq!(large.picture.px[(12 + 5) * 74 + 12 + 10], 0);
    let part = prepare(&grey, area(10, 5, 6, 10), 2.0, usize::MAX);
    assert_eq!((part.picture.w, part.picture.h), (30, 34));
}

#[test]
fn doubling_keeps_flat_areas_and_edges() {
    let grey = drawn(8, 8, 200, |g| fill(g, area(4, 0, 4, 8), 40));
    let double = doubled(&grey);
    assert_eq!((double.w, double.h), (16, 16));
    assert_eq!(double.px[0], 200);
    assert_eq!(double.px[15], 40);
    let row: Vec<u8> = double.row(7)[5..11].to_vec();
    assert_eq!(row, [204, 211, 168, 73, 29, 36], "sharper than a mean");
}

#[test]
fn a_dark_page_is_inverted() {
    let grey = drawn(40, 20, 30, |g| letters(g, 10, 5, 2, 255));
    let prepared = prepare(&grey, grey.area(), 2.0, usize::MAX);
    assert_eq!(prepared.picture.px[0], 225);
    assert_eq!(prepared.picture.px[(12 + 5) * 64 + 12 + 10], 0);
}

#[test]
fn large_pictures_are_not_doubled_and_too_large_ones_are_halved() {
    let wide = Grey::new(3000, 2000, 255);
    let kept = prepare(&wide, wide.area(), 1.0, usize::MAX);
    assert_eq!((kept.picture.w, kept.factor), (3024, 1.0), "12 megapixels");
    let small = Grey::new(300, 100, 255);
    let kept = prepare(&small, small.area(), 1.0, 600);
    assert_eq!((kept.picture.w, kept.factor), (324, 1.0), "engine's limit");
    let halved = prepare(&wide, wide.area(), 2.0, 2600);
    assert_eq!((halved.picture.w, halved.factor), (1512, 0.5));
}

#[test]
fn boxes_come_back_in_pixels_of_the_original() {
    let grey = drawn(60, 40, 255, |g| letters(g, 20, 15, 2, 0));
    for (scale, limit) in [(1.0, usize::MAX), (2.0, usize::MAX), (2.0, 60)] {
        let part = area(10, 10, 40, 20);
        let prepared = prepare(&grey, part, scale, limit);
        // The letters start 10, 5 inside the part.
        let at = |v: f32| (v + BORDER as f32) * prepared.factor;
        let mut line = read_word(area(0, 0, 0, 0));
        line.words[0].rect = Rect {
            l: at(10.0),
            t: at(5.0),
            r: at(25.0),
            b: at(15.0),
        };
        let back = prepared.to_original(vec![line]);
        let expected = Rect {
            l: 20.0,
            t: 15.0,
            r: 35.0,
            b: 25.0,
        };
        assert_eq!(back[0].words[0].rect, expected);
    }
}

#[test]
fn inside_finds_what_a_frame_surrounds() {
    let square = drawn(100, 60, 255, |g| {
        fill(g, area(10, 10, 80, 40), 120);
        fill(g, area(11, 11, 78, 38), 255);
    });
    assert_eq!(inside(&square, 1.0), Some(area(13, 13, 74, 34)));
    assert_eq!(inside(&square, 2.0), Some(area(16, 16, 68, 28)));

    let pill = drawn(100, 60, 255, |g| {
        fill(g, area(20, 10, 60, 30), 90);
        fill(g, area(10, 18, 80, 14), 90);
    });
    assert_eq!(inside(&pill, 1.0), Some(area(13, 13, 74, 24)));

    let at_the_edge = drawn(100, 60, 255, |g| fill(g, area(60, 0, 40, 30), 90));
    assert_eq!(inside(&at_the_edge, 1.0), Some(area(63, 3, 34, 24)));

    assert_eq!(inside(&Grey::new(100, 60, 255), 1.0), None, "nothing");
    let faint = drawn(100, 60, 255, |g| fill(g, area(10, 10, 80, 40), 245));
    assert_eq!(inside(&faint, 1.0), None, "no visible frame");
    let dot = drawn(100, 60, 255, |g| fill(g, area(10, 10, 9, 9), 0));
    assert_eq!(inside(&dot, 1.0), None, "nothing would be left");
}

#[test]
fn letters_in_a_row_are_missed_until_a_word_covers_them() {
    let page = drawn(200, 60, 255, |g| letters(g, 20, 20, 6, 0));
    let contrast = Contrast::new(&page, 1.0);
    assert_eq!(contrast.unread(&[]), 6);
    assert_eq!(contrast.unread(&[read_word(area(20, 20, 51, 10))]), 0);
    assert_eq!(
        unread(&drawn(200, 60, 255, |g| letters(g, 20, 20, 3, 0))),
        0
    );
}

/// Shapes as high and wide as digits, no two alike.
fn digits(grey: &mut Grey, x: usize, y: usize, which: usize) {
    fill(grey, area(x, y, 6, 2), 0);
    fill(grey, area(x + which % 3 * 2, y, 2, 10), 0);
    fill(grey, area(x, y + 3 + which % 4, 6, 2), 0);
}

/// Tesseract and Vision leave out single digits, as they stand in a table.
#[test]
fn single_digits_beside_a_word_are_missed() {
    let digits_beside = |line: fn(usize) -> OcrLine, n: usize, x: usize, below: usize| {
        let page = drawn(300, 200, 255, |g| {
            for row in 0..n {
                letters(g, 20, 20 + 30 * row, 6, 0);
                digits(g, x, 20 + 30 * row + below, row);
            }
        });
        let lines: Vec<OcrLine> = (0..n).map(line).collect();
        Contrast::new(&page, 1.0).unread(&lines)
    };
    let word = |row| read_word(area(20, 20 + 30 * row, 51, 10));
    let digits = |n, x, below| digits_beside(word, n, x, below);
    assert_eq!(digits(4, 200, 0), 4);
    assert_eq!(digits(3, 200, 0), 12, "below each other");
    assert_eq!(digits(1, 200, 0), 0, "more often part of an icon");
    assert_eq!(digits(4, 200, 8), 0, "on no baseline");
    assert_eq!(digits(4, 77, 0), 0, "a tick behind the time of a message");

    // Its box ends somewhere below the letters.
    let whole_line = |row| {
        let mut line = read_word(area(17, 16 + 30 * row, 57, 14 + 3 * (row % 2)));
        line.whole = true;
        line
    };
    assert_eq!(digits_beside(whole_line, 4, 200, 0), 4);
    assert_eq!(digits_beside(whole_line, 4, 200, 8), 0);
}

/// A list has the same icon in every row, but so has a table with one of
/// everything.
#[test]
fn the_same_shape_in_every_row_is_a_digit_unless_it_is_too_wide() {
    let missed = |rows: usize, wide: usize| {
        let page = drawn(300, 200, 255, |g| {
            for row in 0..rows {
                letters(g, 20, 20 + 30 * row, 6, 0);
                fill(g, area(200, 20 + 30 * row, wide, 2), 0);
                fill(g, area(200 + wide / 2, 20 + 30 * row, 2, 10), 0);
            }
        });
        let word = |row| read_word(area(20, 20 + 30 * row, 51, 10));
        let lines: Vec<OcrLine> = (0..rows).map(word).collect();
        Contrast::new(&page, 1.0).unread(&lines)
    };
    assert_eq!(missed(5, 6), 5);
    assert_eq!(missed(5, 10), 0);
    assert_eq!(missed(3, 6), 0, "too few to tell");
}

/// "›" is as narrow as a digit.
#[test]
fn an_arrow_at_the_end_of_each_row_is_no_digit() {
    // Where the ink begins in a line of the shape, and how wide it is.
    let missed = |ink: fn(usize) -> (usize, usize)| {
        let page = drawn(300, 200, 255, |g| {
            for row in 0..5 {
                letters(g, 20, 20 + 30 * row, 6, 0);
                for y in 0..10 {
                    let (x, w) = ink(y);
                    fill(g, area(200 + x, 20 + 30 * row + y, w, 1), 0);
                }
            }
        });
        let word = |row: usize| read_word(area(20, 20 + 30 * row, 51, 10));
        let lines: Vec<OcrLine> = (0..5).map(word).collect();
        Contrast::new(&page, 1.0).unread(&lines)
    };
    assert_eq!(missed(|y| (4 - y.abs_diff(5).min(4), 2)), 0, "›");
    assert_eq!(missed(|y| (y.abs_diff(5).min(4), 2)), 0, "‹");
    assert_eq!(missed(|_| (0, 2)), 5, "1");
    assert_eq!(missed(|y| ((9 - y) / 2, 2)), 5, "/, or the stroke of a 7");
    // Its middle is on the right, and both its ends are on the left.
    let five = |y| match y {
        0 | 1 => (0, 4),
        2 | 3 => (0, 2),
        4 => (0, 6),
        5..=7 => (4, 2),
        _ => (0, 5),
    };
    assert_eq!(missed(five), 5, "5");
}

/// Garbage in the column of a table covers some of its digits.
#[test]
fn a_digit_below_what_the_engine_did_not_believe_is_missed() {
    let missed = |quality: Quality, text: &str| {
        let page = drawn(300, 100, 255, |g| {
            letters(g, 20, 20, 6, 0);
            digits(g, 200, 20, 1);
            letters(g, 20, 50, 6, 0);
        });
        let mut scrap = read_word(area(196, 50, 14, 10));
        scrap.words[0].text = text.into();
        scrap.words[0].quality = quality;
        let words = [area(20, 20, 51, 10), area(20, 50, 51, 10)];
        let mut lines = words.map(read_word).to_vec();
        lines.push(scrap);
        Contrast::new(&page, 1.0).unread(&lines)
    };
    assert_eq!(missed(Quality::Bad, "yo"), 4);
    assert_eq!(missed(Quality::Doubtful, "yo"), 4);
    assert_eq!(missed(Quality::Good, "yo"), 0);
    assert_eq!(missed(Quality::Bad, "—"), 0, "a line is no digit");
}

#[test]
fn one_digit_missing_in_a_column_of_numbers_is_enough() {
    let missing = |text: &str, number: Area| {
        let page = drawn(300, 100, 255, |g| {
            letters(g, 20, 20, 6, 0);
            letters(g, 200, 20, 1, 0);
            letters(g, 20, 50, 6, 0);
        });
        let mut other = read_word(number);
        other.words[0].text = text.into();
        let lines = [
            read_word(area(20, 20, 51, 10)),
            read_word(area(20, 50, 51, 10)),
            other,
        ];
        Contrast::new(&page, 1.0).unread(&lines)
    };
    assert!(missing("12", area(196, 50, 14, 10)) >= 4);
    assert_eq!(missing("12", area(230, 50, 14, 10)), 0, "another column");
    assert_eq!(missing("ab", area(196, 50, 14, 10)), 0, "no number");
}

#[test]
fn two_lines_read_as_one_are_missed() {
    let page = drawn(200, 60, 255, |g| {
        letters(g, 20, 14, 15, 0);
        letters(g, 20, 30, 15, 0);
    });
    let read = |text: &str, whole| {
        let mut line = read_word(area(18, 12, 137, 30));
        line.words[0].text = text.into();
        line.whole = whole;
        Contrast::new(&page, 1.0).unread(&[line])
    };
    assert_eq!(read("HHHHHHH HHHHHHHH", true), 15, "one of two lines");
    assert_eq!(read("HHHHHHH HHHHHHHH HHHHHHH HHHHHHHH", true), 0);
    assert_eq!(
        read("HHHHHHH HHHHHHHH HHHHHHH", true),
        0,
        "a few shapes more"
    );
    assert_eq!(
        read("新しい橋が来月開通", true),
        0,
        "characters of many shapes"
    );
    assert_eq!(read("HHHHHHH HHHHHHHH", false), 0, "the box of a word");
}

#[test]
fn text_on_a_light_bubble_in_a_dark_chat_is_found() {
    let chat = drawn(300, 120, 20, |g| {
        letters(g, 20, 20, 6, 230);
        fill(g, area(100, 60, 190, 50), 210);
        letters(g, 120, 80, 8, 30);
    });
    assert_eq!(unread(&chat), 14);
    // Both become dark on white.
    assert!(local_at(&chat, 20, 20) < 60, "light letter");
    assert!(local_at(&chat, 120, 80) < 60, "dark letter");
    assert!(local_at(&chat, 60, 60) > 250 && local_at(&chat, 200, 100) > 250);
}

#[test]
fn faint_grey_on_dark_counts_as_letters() {
    let mail = |grey| drawn(200, 60, 30, |g| letters(g, 20, 20, 6, grey));
    assert_eq!(unread(&mail(95)), 6);
    assert_eq!(unread(&mail(75)), 0, "decoration");
}

/// White letters on a label of `label` on a white card, as on a task board.
fn label(label: Area) -> Grey {
    drawn(200, 80, 255, |g| {
        letters(g, 20, 14, 9, 30);
        fill(g, label, 105);
        letters(g, label.x + 8, label.y + 3, 5, 255);
    })
}

#[test]
fn white_letters_on_a_small_label_are_found() {
    let label = label(area(20, 30, 60, 16));
    assert_eq!(unread(&label), 14, "nine above it, five on it");
    let contrast = Contrast::new(&label, 1.0);
    let at = |x: usize, y: usize| contrast.distance[(y + BORDER) * contrast.w + x + BORDER];
    assert_eq!(at(28, 33), 150 * STEPS, "a letter against the label");
    assert_eq!(at(24, 40), 0, "the label itself");
    assert_eq!(at(20, 38), 0, "its rim");
    assert_eq!(at(18, 38), 0, "and the space around it");
}

#[test]
fn only_a_solid_shape_of_the_right_size_is_its_own_background() {
    // Whether the label became its own background shows in a pixel at its edge.
    let is_label = |grey: &Grey, x: usize, y: usize| {
        let contrast = Contrast::new(grey, 1.0);
        contrast.distance[(y + BORDER) * contrast.w + x + BORDER] == 0
    };
    let shape = |a: Area| drawn(200, 80, 255, |g| fill(g, a, 105));
    assert!(is_label(&shape(area(60, 30, 40, 16)), 60, 30));
    assert!(!is_label(&shape(area(60, 30, 40, 9)), 60, 30), "too flat");
    assert!(
        !is_label(&shape(area(60, 30, 16, 16)), 60, 30),
        "too narrow"
    );
    let hollow = drawn(200, 80, 255, |g| {
        fill(g, area(60, 30, 60, 30), 105);
        fill(g, area(63, 33, 57, 24), 255);
    });
    assert!(!is_label(&hollow, 60, 30), "open on one side");
}

#[test]
fn a_label_at_the_edge_of_the_picture_is_found() {
    let cut = drawn(80, 30, 255, |g| {
        fill(g, area(0, 0, 60, 16), 105);
        letters(g, 8, 3, 5, 255);
    });
    assert_eq!(unread(&cut), 5);
}

#[test]
fn lines_gradients_and_noise_are_no_letters() {
    let table = drawn(300, 120, 255, |g| {
        for y in [10, 40, 70, 100] {
            fill(g, area(10, y, 280, 1), 150);
        }
        for x in [10, 100, 200, 289] {
            fill(g, area(x, 10, 1, 91), 150);
        }
    });
    assert_eq!(unread(&table), 0);
    let gradient = drawn(300, 120, 0, |g| {
        for (i, px) in g.px.iter_mut().enumerate() {
            *px = (i % 300 * 200 / 300 + i / 300) as u8;
        }
    });
    assert_eq!(unread(&gradient), 0);
    let mut state = 7u32;
    let grain = drawn(300, 120, 0, |g| {
        for px in &mut g.px {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *px = 100 + (state >> 26) as u8;
        }
    });
    assert_eq!(unread(&grain), 0, "the grain of a photo");
}

fn fixture(name: &str) -> Grey {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/screen/pictures")
        .join(format!("{name}.png"));
    let picture = image::open(path).unwrap().into_luma8();
    Grey {
        w: picture.width() as usize,
        h: picture.height() as usize,
        px: picture.into_raw(),
    }
}

/// The words Tesseract read at the first look, from the recorded page.
fn first_look(name: &str) -> Vec<OcrLine> {
    let recorded = page_tests::section("words.txt", &format!("{name}@1"));
    let look = recorded.split("look ").nth(1).unwrap();
    let words = look.lines().filter_map(|row| {
        let fields: Vec<&str> = row.splitn(6, ' ').collect();
        let at = |i: usize| fields[i].parse::<f32>().unwrap();
        (matches!(fields[0], "G" | "D") && fields.len() == 6).then(|| OcrLine {
            words: vec![OcrWord {
                text: fields[5].into(),
                rect: Rect {
                    l: at(1),
                    t: at(2),
                    r: at(3),
                    b: at(4),
                },
                quality: Quality::Good,
            }],
            whole: false,
        })
    });
    words.collect()
}

#[test]
fn real_pages_say_how_many_letters_are_left_over() {
    for (name, any) in [
        ("chat", true),
        ("dialog", true),
        // The numbers 4, 2 and 8 of its second column.
        ("sheet", true),
        ("darkmail", true),
        ("paper", false),
        ("trnews", false),
    ] {
        let letters = Contrast::new(&fixture(name), 1.0).unread(&first_look(name));
        let expected = if any { letters >= 4 } else { letters == 0 };
        assert!(expected, "{name}: {letters}");
    }
}

/// The white letters on the coloured labels of the board, wherever the drag
/// starts.
#[test]
fn labels_do_not_depend_on_where_the_drag_starts() {
    let board = fixture("board");
    let labels = [
        area(28, 71, 48, 16),
        area(28, 135, 51, 16),
        area(262, 71, 38, 16),
        area(262, 135, 56, 16),
        area(496, 89, 49, 16),
    ];
    let cut = |x: usize, y: usize| {
        let mut grey = Grey::new(board.w - 7, board.h - 7, 0);
        for row in 0..grey.h {
            let from = &board.row(y + row)[x..][..grey.w];
            let to = row * grey.w;
            grey.px[to..to + from.len()].copy_from_slice(from);
        }
        Contrast::new(&grey, 1.0)
    };
    let distance = |c: &Contrast, x: usize, y: usize| c.distance[(y + BORDER) * c.w + x + BORDER];
    let first = cut(0, 0);
    for (dx, dy) in (0..8).flat_map(|x| (0..8).map(move |y| (x, y))) {
        let shifted = cut(dx, dy);
        for label in labels {
            // Without the round ends, where the rim runs diagonally.
            for x in label.x + 8..label.x + label.w - 8 {
                for y in label.y - 2..label.y + label.h + 2 {
                    let here = distance(&shifted, x - dx, y - dy);
                    if y > label.y && y + 1 < label.y + label.h {
                        let there = distance(&first, x, y);
                        assert!(
                            here.abs_diff(there) <= STEPS,
                            "{dx},{dy}: {x},{y} is {here}, was {there}"
                        );
                    } else {
                        assert_eq!(here, 0, "{dx},{dy}: a rim is left at {x},{y}");
                    }
                }
            }
        }
    }
}
