//! Colors of a pasted text. A color never decides whether formatting is kept:
//! it is only pasted if the text can certainly be read in it. Otherwise the
//! words get the color that is usual where they are pasted.

use std::fmt;

/// The least contrast between a text and its background, from 1 (none) to
/// 21 (black on white). Orange on white has 2.
const LEAST_CONTRAST: f64 = 2.0;
/// Below that a background is as good as none.
const LEAST_OPACITY: f64 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rgb([u8; 3]);

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [red, green, blue] = self.0;
        write!(f, "rgb({red}, {green}, {blue})")
    }
}

impl Rgb {
    const BLACK: Self = Self([0; 3]);
    const WHITE: Self = Self([255; 3]);
    const YELLOW: Self = Self([255, 255, 0]);
    /// The color of links that don't set one.
    const LINK: Self = Self([0, 0, 238]);

    fn over(self, under: Self, opacity: f64) -> Self {
        let mut mixed = self.0;
        for (part, below) in mixed.iter_mut().zip(under.0) {
            *part = (f64::from(*part) * opacity + f64::from(below) * (1.0 - opacity)).round() as u8;
        }
        Self(mixed)
    }

    /// As the accessibility guidelines (WCAG) define it.
    fn contrast(self, other: Self) -> f64 {
        let luminance = |color: Self| {
            let [red, green, blue] = color.0.map(|part| {
                let part = f64::from(part) / 255.0;
                if part <= 0.04045 {
                    part / 12.92
                } else {
                    ((part + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * red + 0.7152 * green + 0.0722 * blue + 0.05
        };
        let (a, b) = (luminance(self), luminance(other));
        a.max(b) / a.min(b)
    }

    /// So dark that a design uses it for black.
    fn is_dark(self) -> bool {
        self.0.iter().all(|part| *part <= 80)
    }

    /// White or nearly so.
    fn is_white(self) -> bool {
        self.0.iter().all(|part| *part >= 0xf8)
    }

    /// Black, white or gray.
    fn is_neutral(self) -> bool {
        let [a, b, c] = self.0;
        self.is_dark() || a.max(b).max(c) - a.min(b).min(c) <= 24
    }
}

/// What a style says about a color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Paint {
    /// The color with its opacity.
    Known(Rgb, f64),
    /// None of its own.
    Same,
    /// Something that isn't understood here, such as a gradient.
    Unknown,
}

impl Paint {
    /// Read a value in small letters.
    pub(super) fn read(value: &str) -> Self {
        let color = if let Some(hex) = value.strip_prefix('#') {
            from_hex(hex)
        } else if let Some((function, arguments)) = value.split_once('(') {
            arguments
                .strip_suffix(')')
                .filter(|_| matches!(function, "rgb" | "rgba"))
                .and_then(from_numbers)
        } else {
            match value {
                "transparent" => Some((Rgb::BLACK, 0.0)),
                "inherit" | "currentcolor" | "unset" | "revert" => return Self::Same,
                _ => from_name(value).map(|color| (color, 1.0)),
            }
        };
        color.map_or(Self::Unknown, |(color, opacity)| {
            Self::Known(color, opacity)
        })
    }

    /// The same for `background`, which can say more.
    pub(super) fn read_background(value: &str) -> Self {
        let is_said_anyway = |word: &&str| {
            matches!(
                *word,
                "none" | "initial" | "repeat" | "scroll" | "0%" | "0px" | "0" | "auto" | "/"
            )
        };
        match Self::read(value) {
            Self::Unknown => {
                let words = value.split_whitespace();
                let left: Vec<&str> = words.filter(|word| !is_said_anyway(word)).collect();
                if left.is_empty() {
                    Self::Same
                } else {
                    Self::read(&left.join(" "))
                }
            }
            known => known,
        }
    }
}

fn from_hex(hex: &str) -> Option<(Rgb, f64)> {
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|digit| digit as u8))
        .collect::<Option<_>>()?;
    let parts: Vec<u8> = match digits.len() {
        3 | 4 => digits.iter().map(|digit| digit * 17).collect(),
        6 | 8 => digits.chunks(2).map(|two| two[0] * 16 + two[1]).collect(),
        _ => return None,
    };
    let opacity = parts.get(3).map_or(1.0, |part| f64::from(*part) / 255.0);
    Some((Rgb([parts[0], parts[1], parts[2]]), opacity))
}

/// `1, 2, 3`, `1 2 3 / 40%`
fn from_numbers(arguments: &str) -> Option<(Rgb, f64)> {
    let mut parts = arguments
        .split(|c: char| matches!(c, ',' | '/') || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty());
    let mut color = [0; 3];
    for part in &mut color {
        *part = parts.next()?.parse::<f64>().ok()? as u8;
    }
    let opacity = match parts.next() {
        None => 1.0,
        Some(part) => match part.strip_suffix('%') {
            Some(percent) => percent.parse::<f64>().ok()? / 100.0,
            None => part.parse().ok()?,
        },
    };
    let is_whole = parts.next().is_none() && opacity.is_finite();
    is_whole.then_some((Rgb(color), opacity.clamp(0.0, 1.0)))
}

/// The names that people write into a page.
fn from_name(name: &str) -> Option<Rgb> {
    Some(Rgb(match name {
        "black" => [0, 0, 0],
        "blue" => [0, 0, 255],
        "brown" => [165, 42, 42],
        "crimson" => [220, 20, 60],
        "darkblue" => [0, 0, 139],
        "darkgray" | "darkgrey" => [169, 169, 169],
        "darkgreen" => [0, 100, 0],
        "darkorange" => [255, 140, 0],
        "darkred" => [139, 0, 0],
        "dimgray" | "dimgrey" => [105, 105, 105],
        "fuchsia" | "magenta" => [255, 0, 255],
        "gold" => [255, 215, 0],
        "gray" | "grey" => [128, 128, 128],
        "green" => [0, 128, 0],
        "aqua" | "cyan" => [0, 255, 255],
        "lightblue" => [173, 216, 230],
        "lightgray" | "lightgrey" => [211, 211, 211],
        "lightgreen" => [144, 238, 144],
        "lightyellow" => [255, 255, 224],
        "lime" => [0, 255, 0],
        "maroon" => [128, 0, 0],
        "navy" => [0, 0, 128],
        "olive" => [128, 128, 0],
        "orange" => [255, 165, 0],
        "pink" => [255, 192, 203],
        "purple" => [128, 0, 128],
        "red" => [255, 0, 0],
        "silver" => [192, 192, 192],
        "teal" => [0, 128, 128],
        "tomato" => [255, 99, 71],
        "white" => [255, 255, 255],
        "yellow" => [255, 255, 0],
        _ => return None,
    }))
}

/// The colors that are pasted with a text. `None`: whatever is usual there.
/// A background never comes without the color of its text.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct Pasted {
    text: Option<Rgb>,
    background: Option<Rgb>,
}

impl Pasted {
    /// Black, white and gray are the colors of a page, not a format.
    pub(super) fn is_neutral(self) -> bool {
        let is_neutral = |color: Option<Rgb>| color.is_none_or(Rgb::is_neutral);
        is_neutral(self.text) && is_neutral(self.background)
    }
}

/// The colors at a place in the copied HTML.
#[derive(Debug, Clone, Copy)]
pub(super) struct Colors {
    /// As they were copied. `None`: unknown.
    text: Option<Rgb>,
    background: Option<Rgb>,
    pub(super) pasted: Pasted,
}

impl Default for Colors {
    /// What a page has that says nothing, or a target that isn't known.
    fn default() -> Self {
        Self {
            text: Some(Rgb::BLACK),
            background: Some(Rgb::WHITE),
            pasted: Pasted::default(),
        }
    }
}

/// How an element treats colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Usual,
    /// Has a color of its own, here and where it is pasted.
    Link,
    /// Is black on yellow, here and where it is pasted.
    Mark,
    /// Isn't pasted. What is in it is.
    LeftOut,
}

impl Colors {
    /// The colors inside an element, and the declarations it needs.
    pub(super) fn inside(
        self,
        role: Role,
        text: Option<Paint>,
        background: Paint,
    ) -> (Self, Vec<(&'static str, String)>) {
        let is_link = role == Role::Link;
        let (text, background) = match (role, background) {
            (Role::Mark, Paint::Same) => (
                text.or(Some(Paint::Known(Rgb::BLACK, 1.0))),
                Paint::Known(Rgb::YELLOW, 1.0),
            ),
            _ => (text, background),
        };
        let has_own_text = text.is_some();
        let has_background = background != Paint::Same;

        let under = self.background;
        let background = match background {
            Paint::Same => under,
            Paint::Unknown => None,
            Paint::Known(_, opacity) if opacity < LEAST_OPACITY => under,
            Paint::Known(color, 1.0) => Some(color),
            Paint::Known(color, opacity) => under.map(|under| color.over(under, opacity)),
        };
        let text = match text {
            None if is_link => Some(Rgb::LINK),
            None | Some(Paint::Same) => self.text,
            Some(Paint::Unknown) => None,
            Some(Paint::Known(color, 1.0)) => Some(color),
            Some(Paint::Known(color, opacity)) => background.map(|on| color.over(on, opacity)),
        };

        // Many copies repeat the colors around a text at every word.
        let is_repeated = role == Role::Usual && (text, background) == (self.text, self.background);
        let has_own = (has_own_text || has_background) && !is_repeated;

        let around = self.pasted;
        let is_readable = |(text, on): &(Rgb, Rgb)| text.contrast(*on) >= LEAST_CONTRAST;
        let own = text.zip(background).filter(is_readable);
        let pasted = match (role, own.filter(|_| has_own), around.background) {
            (Role::LeftOut, ..) => around,
            (Role::Mark, own, _) => {
                let (text, background) = own.unwrap_or((Rgb::BLACK, Rgb::YELLOW));
                Pasted {
                    text: Some(text),
                    background: Some(background),
                }
            }
            (_, Some((text, background)), None) if background.is_white() => {
                let is_usual = if is_link {
                    !has_own_text
                } else {
                    text.is_dark() && around.text.is_none()
                };
                Pasted {
                    text: (!is_usual).then_some(text),
                    background: None,
                }
            }
            (_, Some((text, background)), _) => Pasted {
                text: Some(text),
                background: Some(background),
            },
            // A link doesn't take the color from around it by itself.
            (Role::Link, None, None) => Pasted::default(),
            (Role::Link, None, Some(on)) => Pasted {
                text: Some(Rgb::LINK)
                    .filter(|link| is_readable(&(*link, on)))
                    .or(around.text),
                background: Some(on),
            },
            (Role::Usual, None, _) => around,
        };

        let mut declarations = Vec::new();
        let mut declare = |property, color: Option<Rgb>, around: Option<Rgb>| {
            // A link and a mark have colors of their own to replace.
            let is_new = color != around || role != Role::Usual;
            if let Some(color) = color.filter(|_| is_new && role != Role::LeftOut) {
                declarations.push((property, color.to_string()));
            }
        };
        declare("color", pasted.text, around.text);
        declare("background-color", pasted.background, around.background);
        let colors = Self {
            text,
            background,
            pasted,
        };
        (colors, declarations)
    }
}

/// The contrast between two values as they stand in a style.
#[cfg(test)]
pub(super) fn contrast(text: &str, on: &str) -> f64 {
    match (Paint::read(text), Paint::read(on)) {
        (Paint::Known(text, 1.0), Paint::Known(on, 1.0)) => text.contrast(on),
        other => panic!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_read_as_browsers_write_them() {
        let known = |red, green, blue, opacity| Paint::Known(Rgb([red, green, blue]), opacity);
        for (value, expected) in [
            ("#f00", known(255, 0, 0, 1.0)),
            ("#ff8000", known(255, 128, 0, 1.0)),
            ("#f000", known(255, 0, 0, 0.0)),
            ("#ff000033", known(255, 0, 0, 0.2)),
            ("rgb(1, 2, 3)", known(1, 2, 3, 1.0)),
            ("rgba(1,2,3,.5)", known(1, 2, 3, 0.5)),
            ("rgb(1 2 3 / 50%)", known(1, 2, 3, 0.5)),
            ("rgb(300, -5, 2.6)", known(255, 0, 2, 1.0)),
            ("orange", known(255, 165, 0, 1.0)),
            ("transparent", known(0, 0, 0, 0.0)),
            ("inherit", Paint::Same),
            ("currentcolor", Paint::Same),
        ] {
            assert_eq!(Paint::read(value), expected, "{value}");
        }
        for value in [
            "",
            "#",
            "#ff",
            "#ggg",
            "#ß1",
            "bogus",
            "canvas",
            "initial",
            "rgb(1,2)",
            "rgb(1,2,3",
            "rgb(1,2,3,4,5)",
            "rgb(1,2,3,url(x))",
            "rgb(a,b,c)",
            "rgb(1%,2%,3%)",
            "rgb(1,2,3,nan)",
            "hsl(0,0%,100%)",
            "oklch(0.5 0.2 260)",
            "var(--x)",
            "color-mix(in srgb,red,blue)",
        ] {
            assert_eq!(Paint::read(value), Paint::Unknown, "{value}");
        }
    }

    #[test]
    fn a_background_says_more_than_a_color() {
        for (value, expected) in [
            ("none", Paint::Same),
            ("none repeat scroll 0% 0%", Paint::Same),
            ("rgb(1, 2, 3)", Paint::Known(Rgb([1, 2, 3]), 1.0)),
            ("rgb(0 0 0)", Paint::Known(Rgb::BLACK, 1.0)),
            (
                "yellow none repeat scroll 0% 0%",
                Paint::Known(Rgb::YELLOW, 1.0),
            ),
            ("0% 0% / auto #fff", Paint::Known(Rgb::WHITE, 1.0)),
            ("url(x) #fff", Paint::Unknown),
            ("linear-gradient(red, blue)", Paint::Unknown),
            ("bogus", Paint::Unknown),
        ] {
            assert_eq!(Paint::read_background(value), expected, "{value}");
        }
    }

    #[test]
    fn contrast_is_measured_as_everywhere() {
        for (text, on, expected) in [
            ("#000", "#fff", 21.0),
            ("#fff", "#fff", 1.0),
            ("#767676", "#fff", 4.54),
            ("#f90", "#fff", 2.14),
            ("#ff0", "#fff", 1.07),
        ] {
            assert!(
                (contrast(text, on) - expected).abs() < 0.01,
                "{text} on {on}"
            );
            assert_eq!(contrast(text, on), contrast(on, text));
        }
    }
}
