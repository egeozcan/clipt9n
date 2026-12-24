//! How the rules read a text: without the many ways to write a letter.

use crate::actions::fold_letter;
use crate::scan::{digit, is_cjk, is_unspaced};

/// Half-width katakana from U+FF66 on, in the usual width.
const KATAKANA: &str =
    "ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン";

/// Like NFKC where it matters here: letters and digits of one width, `が`
/// in one piece, ASCII digits, one kind of apostrophe and of space, and
/// nothing invisible. Accents and capitals stay.
pub(super) fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let c = match c {
            '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' | '\u{640}' => continue,
            '\u{ff01}'..='\u{ff5e}' => ascii(u32::from(c) - 0xfee0),
            '\u{ff66}'..='\u{ff9d}' => {
                let at = u32::from(c) - 0xff66;
                KATAKANA.chars().nth(at as usize).unwrap_or(c)
            }
            // The marks that turn か into が and は into ぱ.
            '\u{3099}' | '\u{309a}' | '\u{ff9e}' | '\u{ff9f}' => {
                let by = 1 + u32::from(matches!(c, '\u{309a}' | '\u{ff9f}'));
                let last = out.pop();
                let voiced = last.and_then(|last| match last {
                    'ウ' => Some('ヴ'),
                    'か'..='と' | 'は'..='ほ' | 'カ'..='ト' | 'ハ'..='ホ' => {
                        char::from_u32(u32::from(last) + by)
                    }
                    _ => None,
                });
                out.extend(voiced.or(last));
                continue;
            }
            '’' | '‘' | 'ʼ' | '`' | '´' => '\'',
            '\n' => c,
            c if c.is_whitespace() => ' ',
            c if c.is_ascii() => c,
            c => digit(c).map_or(c, |value| ascii(u32::from('0') + value)),
        };
        out.push(c);
    }
    out
}

fn ascii(c: u32) -> char {
    char::from_u32(c).unwrap_or(' ')
}

/// A letter in lower case without its accent, appended to `out`.
pub(super) fn push_folded(out: &mut String, c: char) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    for c in c.to_lowercase() {
        match c {
            '\u{300}'..='\u{36f}' | '\u{64b}'..='\u{652}' => {}
            'ß' => out.push_str("ss"),
            'æ' => out.push_str("ae"),
            'œ' => out.push_str("oe"),
            c => out.push(match c {
                'ά' => 'α',
                'έ' => 'ε',
                'ή' => 'η',
                'ί' => 'ι',
                'ό' => 'ο',
                'ύ' => 'υ',
                'ώ' => 'ω',
                'ς' => 'σ',
                'ё' => 'е',
                'أ' | 'إ' | 'آ' => 'ا',
                c => fold_letter(c),
            }),
        }
    }
}

/// A letter of a script that puts no space between a word and a foreign
/// one: in "验证码是884213" and "비밀번호는1234입니다" the number is a word.
pub(super) fn is_block(c: char) -> bool {
    is_cjk(c) || is_unspaced(c) || matches!(c, '々' | '〆' | '〇')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folded(text: &str) -> String {
        let mut out = String::new();
        plain(text).chars().for_each(|c| push_folded(&mut out, c));
        out
    }

    #[test]
    fn one_letter_has_one_form() {
        for (text, form) in [
            ("Şifre ＡＢＣ １２３", "sifre abc 123"),
            ("ﾊﾟｽﾜｰﾄﾞ", "パスワード"),
            ("ハ\u{309a}スワート\u{3099} ウ\u{3099}", "パスワード ヴ"),
            ("Pass\u{ad}wort\u{200b}, GROẞ", "passwort, gross"),
            ("s\u{327}ifre İzin ılık", "sifre izin ilik"),
            ("l’accès", "l'acces"),
            ("κωδικός", "κωδικοσ"),
            ("كَلِمَة\u{a0}٤٢", "كلمة 42"),
            ("\u{3099}", ""),
        ] {
            assert_eq!(folded(text), form, "{text}");
        }
    }
}
