//! Shared macOS GoldenGate 27 traffic light window controls (Close, Minimize, Zoom).
//!
//! Single source of truth for dimensions, colors, group hover behavior, and icon marks.
//! Supports both the `flyout::Ui` renderer (Settings, Widgets, Setup Wizard) and direct
//! `tiny_skia::PixmapMut` rendering (Finder, About This Mac).

use tiny_skia::{LineCap, Paint, PathBuilder, PixmapMut, Stroke, Transform};

use crate::flyout::Ui;

pub const RED: (u8, u8, u8, u8) = (0xFF, 0x5F, 0x57, 0xFF);
pub const YELLOW: (u8, u8, u8, u8) = (0xFE, 0xBC, 0x2E, 0xFF);
pub const GREEN: (u8, u8, u8, u8) = (0x28, 0xC8, 0x40, 0xFF);

pub const MARK_RED: (u8, u8, u8, u8) = (0x4D, 0x00, 0x00, 0xCC);
pub const MARK_YELLOW: (u8, u8, u8, u8) = (0x7D, 0x52, 0x00, 0xCC);
pub const MARK_GREEN: (u8, u8, u8, u8) = (0x00, 0x55, 0x00, 0xCC);

pub const INACTIVE_DARK: (u8, u8, u8, u8) = (0x4E, 0x4E, 0x56, 0xFF);
pub const INACTIVE_LIGHT: (u8, u8, u8, u8) = (0xDD, 0xDD, 0xE2, 0xFF);

/// Layout and behavior parameters for a row of 3 traffic light buttons.
#[derive(Clone, Copy)]
pub struct TrafficConfig {
    /// Center X of the first (red) circle in logical DIPs.
    pub x0: f32,
    /// Center Y of the circles in logical DIPs.
    pub cy: f32,
    /// Circle radius in logical DIPs.
    pub radius: f32,
    /// Horizontal spacing between circle centers in logical DIPs.
    pub step: f32,
    /// Hit-test IDs for `[close, minimize, zoom]`.
    pub ids: [u32; 3],
    /// Whether each button `[close, minimize, zoom]` is active (colored & interactive).
    pub active: [bool; 3],
    /// Theme polarity (used for inactive dot fill).
    pub dark: bool,
    /// Convert RGBA to BGRA when writing directly to `UpdateLayeredWindow` surfaces.
    pub bgra: bool,
}

impl TrafficConfig {
    /// Standard full-featured traffic lights for `flyout::Ui` windows (Settings, Widgets).
    pub fn ui_default(cy: f32, ids: [u32; 3], dark: bool) -> Self {
        Self {
            x0: 4.0 + 6.8,
            cy,
            radius: 6.8,
            step: 22.0,
            ids,
            active: [true, true, true],
            dark,
            bgra: false,
        }
    }

    #[inline]
    fn pack(c: (u8, u8, u8, u8), bgra: bool) -> (u8, u8, u8, u8) {
        if bgra {
            (c.2, c.1, c.0, c.3)
        } else {
            c
        }
    }

    #[inline]
    fn dot_color(&self, idx: usize) -> (u8, u8, u8, u8) {
        let rgba = if self.active[idx] {
            [RED, YELLOW, GREEN][idx]
        } else if self.dark {
            INACTIVE_DARK
        } else {
            INACTIVE_LIGHT
        };
        Self::pack(rgba, self.bgra)
    }

    #[inline]
    fn mark_color(&self, idx: usize) -> (u8, u8, u8, u8) {
        Self::pack([MARK_RED, MARK_YELLOW, MARK_GREEN][idx], self.bgra)
    }
}

/// Draw traffic lights using the shared `flyout::Ui` engine.
pub fn draw_ui(ui: &mut Ui, cfg: &TrafficConfig) {
    let r = cfg.radius;
    let mut hov = false;
    for i in 0..3 {
        if !cfg.active[i] {
            continue;
        }
        let cx = cfg.x0 + i as f32 * cfg.step;
        if ui.hit(cfg.ids[i], cx - r - 2.0, cfg.cy - r - 3.0, 2.0 * r + 4.0, 2.0 * r + 6.0) {
            hov = true;
        }
    }
    for i in 0..3 {
        let cx = cfg.x0 + i as f32 * cfg.step;
        let cy = cfg.cy;
        ui.circle(cx, cy, r, cfg.dot_color(i));
        if !hov || !cfg.active[i] {
            continue;
        }
        let mark = cfg.mark_color(i);
        let d = (r * 0.39).max(2.2);
        match i {
            0 => {
                ui.line(cx - d, cy - d, cx + d, cy + d, 1.2, mark);
                ui.line(cx - d, cy + d, cx + d, cy - d, 1.2, mark);
            }
            1 => ui.line(cx - d - 0.5, cy, cx + d + 0.5, cy, 1.2, mark),
            _ => {
                // macOS diagonal zoom/expand chevrons
                ui.line(cx - d, cy - d, cx + 0.4, cy - d, 1.2, mark);
                ui.line(cx - d, cy - d, cx - d, cy + 0.4, 1.2, mark);
                ui.line(cx + d, cy + d, cx - 0.4, cy + d, 1.2, mark);
                ui.line(cx + d, cy + d, cx + d, cy - 0.4, 1.2, mark);
            }
        }
    }
}

/// Draw traffic lights directly onto a `tiny_skia::PixmapMut` and register hit spots.
pub fn draw_pixmap(
    pm: &mut PixmapMut<'_>,
    ox: f32,
    oy: f32,
    s: f32,
    hover: Option<u32>,
    spots: &mut Vec<(u32, f32, f32, f32, f32)>,
    cfg: &TrafficConfig,
) {
    let r = cfg.radius;
    let hov = hover.is_some_and(|h| (0..3).any(|i| cfg.active[i] && cfg.ids[i] == h));

    let draw_line = |pm: &mut PixmapMut<'_>, x1: f32, y1: f32, x2: f32, y2: f32, w: f32, col: (u8, u8, u8, u8)| {
        let mut pb = PathBuilder::new();
        pb.move_to((ox + x1) * s, (oy + y1) * s);
        pb.line_to((ox + x2) * s, (oy + y2) * s);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color_rgba8(col.0, col.1, col.2, col.3);
            let stroke = Stroke {
                width: w * s,
                line_cap: LineCap::Round,
                ..Default::default()
            };
            pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    };

    for i in 0..3 {
        let cx = cfg.x0 + i as f32 * cfg.step;
        let cy = cfg.cy;
        let col = cfg.dot_color(i);
        if let Some(dot) = PathBuilder::from_circle((ox + cx) * s, (oy + cy) * s, r * s) {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color_rgba8(col.0, col.1, col.2, col.3);
            pm.fill_path(&dot, &paint, tiny_skia::FillRule::Winding, Transform::identity(), None);
        }
        if cfg.active[i] {
            if hov {
                let mark = cfg.mark_color(i);
                let d = (r * 0.42).max(2.2);
                match i {
                    0 => {
                        draw_line(pm, cx - d, cy - d, cx + d, cy + d, 1.2, mark);
                        draw_line(pm, cx - d, cy + d, cx + d, cy - d, 1.2, mark);
                    }
                    1 => draw_line(pm, cx - d - 0.4, cy, cx + d + 0.4, cy, 1.2, mark),
                    _ => {
                        draw_line(pm, cx - d, cy - d, cx + 0.4, cy - d, 1.2, mark);
                        draw_line(pm, cx - d, cy - d, cx - d, cy + 0.4, 1.2, mark);
                        draw_line(pm, cx + d, cy + d, cx - 0.4, cy + d, 1.2, mark);
                        draw_line(pm, cx + d, cy + d, cx + d, cy - 0.4, 1.2, mark);
                    }
                }
            }
            spots.push((cfg.ids[i], cx - r - 2.0, cy - r - 2.0, 2.0 * r + 4.0, 2.0 * r + 4.0));
        }
    }
}
