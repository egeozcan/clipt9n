//! Display geometry for work-area fitting, kept pure and cross-platform
//! so the mixed-DPI math is tested on every host (the Windows backend
//! only enumerates the monitors; on Linux `app::window` gets them from the
//! window).

/// One display: monitor and work rectangles in **physical** pixels
/// (virtual-screen coordinates, `[left, top, right, bottom]`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct MonitorRects {
    pub(crate) monitor: [i32; 4],
    pub(crate) work: [i32; 4],
}

impl MonitorRects {
    /// A display whose panels nobody names: all of it counts as usable.
    pub(crate) fn whole(position: (i32, i32), size: (u32, u32)) -> Self {
        let end = |start: i32, length: u32| start.saturating_add_unsigned(length);
        let monitor = [
            position.0,
            position.1,
            end(position.0, size.0),
            end(position.1, size.1),
        ];
        Self {
            monitor,
            work: monitor,
        }
    }

    /// Only the part inside `usable`, where the system names one area for
    /// all displays together. If that leaves nothing, all of it counts.
    pub(crate) fn cut_to(self, usable: Option<[i32; 4]>) -> Self {
        let [left, top, right, bottom] = self.monitor;
        let work = usable
            .map(|u| {
                [
                    left.max(u[0]),
                    top.max(u[1]),
                    right.min(u[2]),
                    bottom.min(u[3]),
                ]
            })
            .filter(|w| w[0] < w[2] && w[1] < w[3])
            .unwrap_or(self.monitor);
        Self { work, ..self }
    }
}

/// The work area of the monitor under `point`, in the **window's**
/// logical points — the space the window's own outer rect is reported in
/// and the one egui-winit converts outgoing position / size commands
/// from (both at the window's current scale).
///
/// `point` is in the window's logical points (physical / `window_scale`).
/// Everything is decided in physical pixels: the monitor is found there
/// (scaled monitor rectangles overlap at mixed DPI, physical ones don't),
/// and its physical `rcWork` is brought into the window's points with
/// the **window's** scale, not the monitor's — a window still at 100%
/// whose centre already lies on a 150% display is fitted against that
/// display's physical work area, and the position egui-winit applies at
/// 100% lands inside it. A window that was left mostly outside belongs to
/// the nearest monitor.
pub(crate) fn work_area_containing(
    monitors: &[MonitorRects],
    point: egui::Pos2,
    window_scale: f32,
) -> Option<egui::Rect> {
    let scale = if window_scale > 0.0 {
        window_scale
    } else {
        1.0
    };
    let physical = point * scale;
    let rect = |r: [i32; 4]| {
        egui::Rect::from_min_max(
            egui::pos2(r[0] as f32, r[1] as f32),
            egui::pos2(r[2] as f32, r[3] as f32),
        )
    };
    let m = monitors
        .iter()
        .find(|m| {
            let r = rect(m.monitor);
            // Half-open, so a point on a shared edge has one owner.
            physical.x >= r.min.x
                && physical.x < r.max.x
                && physical.y >= r.min.y
                && physical.y < r.max.y
        })
        .or_else(|| {
            let distance = |m: &MonitorRects| rect(m.monitor).distance_sq_to_pos(physical);
            let nearest =
                |a: &&MonitorRects, b: &&MonitorRects| distance(a).total_cmp(&distance(b));
            monitors.iter().min_by(nearest)
        })?;
    let work = rect(m.work);
    Some(egui::Rect::from_min_max(work.min / scale, work.max / scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_area_is_found_per_monitor_in_the_windows_points() {
        // Primary 2560×1440 @150% with a 72px taskbar; a 100% monitor to
        // its right (physical x 2560..).
        let monitors = [
            MonitorRects {
                monitor: [0, 0, 2560, 1440],
                work: [0, 0, 2560, 1368],
            },
            MonitorRects {
                monitor: [2560, 0, 4480, 1080],
                work: [2560, 0, 4480, 1040],
            },
        ];
        let primary = work_area_containing(&monitors, egui::pos2(800.0, 400.0), 1.5).unwrap();
        assert_eq!(primary.max, egui::pos2(2560.0 / 1.5, 1368.0 / 1.5));
        let second = work_area_containing(&monitors, egui::pos2(3000.0, 500.0), 1.0).unwrap();
        assert_eq!(second.max.y, 1040.0);
        // Nowhere → the nearest monitor.
        let fallback = work_area_containing(&monitors, egui::pos2(-50.0, -50.0), 1.5).unwrap();
        assert_eq!(fallback, primary);
        let below = work_area_containing(&monitors, egui::pos2(3000.0, 1200.0), 1.0).unwrap();
        assert_eq!(below, second);
        assert!(work_area_containing(&[], egui::pos2(0.0, 0.0), 1.0).is_none());
    }

    #[test]
    fn a_display_without_a_named_work_area_counts_as_a_whole() {
        let monitors = [
            MonitorRects::whole((0, 0), (1366, 768)),
            MonitorRects::whole((1366, -200), (1920, 1080)),
        ];
        let second = work_area_containing(&monitors, egui::pos2(2000.0, 0.0), 1.0).unwrap();
        assert_eq!(second.min, egui::pos2(1366.0, -200.0));
        assert_eq!(second.max, egui::pos2(3286.0, 880.0));
    }

    /// One area for the whole desktop, with a panel of 40 px at the bottom.
    #[test]
    fn a_panel_is_cut_off_every_display_it_can_be_on() {
        let small = MonitorRects::whole((0, 0), (1366, 768));
        let panel = Some([0, 0, 1366, 728]);
        assert_eq!(small.cut_to(panel).work, [0, 0, 1366, 728]);
        assert_eq!(small.cut_to(panel).monitor, small.monitor);
        assert_eq!(small.cut_to(None), small);
        // Of a larger desktop: only what is on this display.
        let second = MonitorRects::whole((1366, 0), (1920, 1080));
        let desktop = Some([0, 30, 3286, 1040]);
        assert_eq!(small.cut_to(desktop).work, [0, 30, 1366, 768]);
        assert_eq!(second.cut_to(desktop).work, [1366, 30, 3286, 1040]);
        // Nothing left: some name the area of the first display only.
        assert_eq!(second.cut_to(panel), second);
    }

    /// 1920px 100% primary, 150% display from physical x=1920. A window
    /// centred at physical x=2400 (on the 150% display) is at logical
    /// x=1600 at 150% — inside *both* scaled rectangles.
    #[test]
    fn mixed_dpi_picks_the_monitor_in_physical_pixels() {
        let monitors = staggered();
        let center = egui::pos2(2400.0 / 1.5, 300.0);
        let wa = work_area_containing(&monitors, center, 1.5).unwrap();
        assert_eq!(wa.min.x, 1920.0 / 1.5, "the 150% display, not the primary");
        assert_eq!(wa.max.y, (300.0 + 1560.0) / 1.5);
        let wa = work_area_containing(&monitors, egui::pos2(1600.0, 300.0), 1.0).unwrap();
        assert_eq!(wa.max, egui::pos2(1920.0, 1040.0));
    }

    /// Staggered 100% / 150% displays: the 150% one starts at physical
    /// x=1920 and sits 300px lower.
    pub(crate) fn staggered() -> [MonitorRects; 2] {
        [
            MonitorRects {
                monitor: [0, 0, 1920, 1080],
                work: [0, 0, 1920, 1040],
            },
            MonitorRects {
                monitor: [1920, 300, 1920 + 2880, 300 + 1620],
                work: [1920, 300, 1920 + 2880, 300 + 1560],
            },
        ]
    }

    /// Fit `outer` (window points) the way `app::window::fit_to_work_area`
    /// does (clamp the size, then move inside an 8pt margin) and return
    /// the physical rect egui-winit makes of the commands at `scale`.
    fn fit_physical(monitors: &[MonitorRects], outer: egui::Rect, scale: f32) -> egui::Rect {
        let wa = work_area_containing(monitors, outer.center(), scale).unwrap();
        let usable = wa.shrink(8.0);
        let size = outer.size().min(usable.size());
        let mut pos = outer.min;
        pos.x = pos.x.min(usable.right() - size.x).max(usable.left());
        pos.y = pos.y.min(usable.bottom() - size.y).max(usable.top());
        egui::Rect::from_min_size(pos * scale, size * scale)
    }

    /// Round-5 finding: a window still at 100% whose centre lies on the
    /// 150% display got that display's work area divided by 1.5 while its
    /// own rect was at 1.0 — the fitted editor stayed partly outside
    /// (here: across the left edge, on the primary).
    #[test]
    fn a_window_at_100_percent_on_the_150_percent_display_lands_inside_it() {
        let monitors = staggered();
        let work = egui::Rect::from_min_max(egui::pos2(1920.0, 300.0), egui::pos2(4800.0, 1860.0));
        let size = egui::vec2(800.0, 600.0);
        // At 100% (window points = physical): straddling the left edge,
        // and hanging off the bottom.
        for min in [egui::pos2(1800.0, 400.0), egui::pos2(2200.0, 1500.0)] {
            let physical = fit_physical(&monitors, egui::Rect::from_min_size(min, size), 1.0);
            assert!(
                work.contains_rect(physical),
                "{physical:?} outside {work:?}"
            );
        }
        // At 150% (after Windows rescaled it).
        for min in [egui::pos2(1800.0, 400.0), egui::pos2(2200.0, 1400.0)] {
            let outer = egui::Rect::from_min_size(min / 1.5, size);
            let physical = fit_physical(&monitors, outer, 1.5);
            assert!(
                work.contains_rect(physical),
                "{physical:?} outside {work:?}"
            );
        }
    }
}
