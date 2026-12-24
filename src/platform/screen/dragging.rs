//! What dragging over our own overlay means, and the pixels it is drawn from.
//! No call into the system, so that it is tested everywhere.

use crate::screen_text::{Area, Rgb};

/// Sides shorter than this are a click, or a hand that shook.
const SMALLEST: i32 = 8;

/// The area between the point where the button went down and the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Drag {
    /// Width and height of the picture.
    size: (i32, i32),
    from: Option<(i32, i32)>,
    to: (i32, i32),
}

/// Left, top, right, bottom.
pub(super) type Edges = (i32, i32, i32, i32);

impl Drag {
    pub fn over(w: i32, h: i32) -> Self {
        Self {
            size: (w, h),
            from: None,
            to: (0, 0),
        }
    }

    pub fn is_running(&self) -> bool {
        self.from.is_some()
    }

    #[must_use]
    pub fn pressed(self, at: (i32, i32)) -> Self {
        Self {
            from: Some(self.inside(at)),
            to: self.inside(at),
            ..self
        }
    }

    /// The pointer can leave the picture while the button is down.
    #[must_use]
    pub fn moved(self, at: (i32, i32)) -> Self {
        Self {
            to: self.inside(at),
            ..self
        }
    }

    #[must_use]
    pub fn ended(self) -> Self {
        Self { from: None, ..self }
    }

    fn inside(&self, (x, y): (i32, i32)) -> (i32, i32) {
        (x.clamp(0, self.size.0), y.clamp(0, self.size.1))
    }

    /// `None` while no button is down.
    pub fn edges(&self) -> Option<Edges> {
        let ((x0, y0), (x1, y1)) = (self.from?, self.to);
        Some((x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)))
    }

    /// The area chosen if the button goes up now. `None` for a click.
    pub fn area(&self) -> Option<Area> {
        let (left, top, right, bottom) = self.edges()?;
        let (w, h) = (right - left, bottom - top);
        if w < SMALLEST || h < SMALLEST {
            return None;
        }
        let number = |n: i32| usize::try_from(n).ok();
        Some(Area {
            x: number(left)?,
            y: number(top)?,
            w: number(w)?,
            h: number(h)?,
        })
    }

    /// What has to be drawn again after a movement: both areas with a frame
    /// of this width around them.
    pub fn changed(&self, before: &Self, frame: i32) -> Option<Edges> {
        let (a, b) = match (before.edges(), self.edges()) {
            (Some(a), Some(b)) => (a, b),
            (one, other) => {
                let one = one.or(other)?;
                (one, one)
            }
        };
        Some((
            a.0.min(b.0) - frame,
            a.1.min(b.1) - frame,
            a.2.max(b.2) + frame,
            a.3.max(b.3) + frame,
        ))
    }
}

/// `0x00RRGGBB`, as the system hands out and takes pixels, → three bytes.
pub(super) fn rgb_from(px: &[u32], w: usize, h: usize) -> Option<Rgb> {
    if w.checked_mul(h)? != px.len() || px.is_empty() {
        return None;
    }
    let mut bytes = Vec::with_capacity(px.len() * 3);
    for px in px {
        let [_, r, g, b] = px.to_be_bytes();
        bytes.extend([r, g, b]);
    }
    Some(Rgb { w, h, px: bytes })
}

/// Three bytes per pixel → `0x00RRGGBB`, with `share` of 256 of the light.
pub(super) fn pixels_from(rgb: &Rgb, share: u32) -> Vec<u32> {
    let part = |value: u8| u32::from(value) * share / 256;
    rgb.px
        .chunks_exact(3)
        .map(|p| part(p[0]) << 16 | part(p[1]) << 8 | part(p[2]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_in_any_direction_gives_the_same_area() {
        let area = Area {
            x: 10,
            y: 20,
            w: 90,
            h: 30,
        };
        for (from, to) in [
            ((10, 20), (100, 50)),
            ((100, 50), (10, 20)),
            ((10, 50), (100, 20)),
        ] {
            let drag = Drag::over(200, 100).pressed(from).moved((3, 3)).moved(to);
            assert_eq!(drag.area(), Some(area));
        }
    }

    #[test]
    fn outside_the_picture_it_ends_at_the_edge() {
        let drag = Drag::over(200, 100).pressed((150, 50)).moved((-7, 4000));
        let area = Area {
            x: 0,
            y: 50,
            w: 150,
            h: 50,
        };
        assert_eq!(drag.area(), Some(area));
    }

    #[test]
    fn a_click_chooses_nothing() {
        let drag = Drag::over(200, 100);
        assert_eq!(drag.area(), None);
        assert_eq!(drag.moved((50, 50)).area(), None, "no button is down");
        let pressed = drag.pressed((50, 50));
        assert!(pressed.is_running() && !drag.is_running());
        assert_eq!(pressed.area(), None);
        assert_eq!(pressed.moved((57, 90)).area(), None);
        assert!(pressed.moved((58, 58)).area().is_some());
        assert_eq!(pressed.moved((90, 90)).ended().area(), None);
    }

    #[test]
    fn what_was_drawn_before_is_drawn_again() {
        let start = Drag::over(200, 100).pressed((50, 50));
        let (large, small) = (start.moved((90, 80)), start.moved((60, 90)));
        assert_eq!(small.changed(&large, 2), Some((48, 48, 92, 92)));
        assert_eq!(small.changed(&large.ended(), 0), Some((50, 50, 60, 90)));
        assert_eq!(start.ended().changed(&start.ended(), 2), None);
    }

    #[test]
    fn pixels_survive_the_way_there_and_back() {
        let px = [0x00_10_20_30, 0x00_FF_80_01];
        let rgb = rgb_from(&px, 2, 1).unwrap();
        assert_eq!(rgb.px, [0x10, 0x20, 0x30, 0xFF, 0x80, 0x01]);
        assert_eq!(pixels_from(&rgb, 256), px);
        assert_eq!(pixels_from(&rgb, 128), [0x00_08_10_18, 0x00_7F_40_00]);
        assert_eq!(rgb_from(&px, 3, 1), None);
        assert_eq!(rgb_from(&[], 0, 5), None);
    }
}
