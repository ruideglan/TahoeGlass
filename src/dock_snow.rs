//! Christmas snow lying on the dock: a drift along the plate's top edge that the pointer ploughs like a
//! snowplough on a road, pushing it into a bank ahead until it falls off the dock's ends. The ploughed road
//! slowly snows over again, so there is always snow to play with.
//!
//! Light on purpose: the drift is part of the dock's cached icon layer and only changes when it is wiped, while
//! flakes fall (a second or so, while the pointer is on the dock and it is drawing anyway) and in steps of
//! GROW_S while it grows back (a timer wakes the dock for those, so it sleeps in between).

use std::time::{Duration, Instant};

use tiny_skia::{Color, FillRule, Paint, Path, PathBuilder, PixmapMut, Stroke, Transform};

/// across the plate, whatever its width (the drift stretches with magnification)
const COLS: usize = 240;
/// a step of growing back, and how much of a full drift each step adds
pub const GROW_MS: u32 = 700;
const GROW: f32 = 0.12;
const MAX_FLAKES: usize = 220;
/// DIPs per second squared: snow is light, it drifts down rather than drops
const GRAVITY: f32 = 240.0;
/// the brush: how near the pointer has to be to the drift (DIPs)
const REACH_X: f32 = 9.0;
const REACH_Y: (f32, f32) = (14.0, 9.0);
/// the brush's soft edge (DIPs)
const SOFT: f32 = 6.0;
/// how high a ploughed bank can heap up, in full drifts
const BANK: f32 = 4.0;
/// fresh snow packs down to this much as it is pushed, so a long stroke's bank stays a bank
const PACK: f32 = 0.4;

struct Flake {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    r: f32,
}

pub struct Pile {
    /// how full each column is, 0..=1 of its resting depth
    fill: Vec<f32>,
    /// columns holding ploughed (already packed) snow, which moves whole when pushed again
    banked: Vec<bool>,
    flakes: Vec<Flake>,
    /// bumped whenever what is drawn changes, for the dock's frame key
    pub gen: u64,
    last_mouse: Option<(f32, f32)>,
    last_grow: Instant,
    rng: u64,
    /// the dock's regrow timer is set
    pub timer: bool,
}

/// The plate as the drift sees it (DIPs, window space).
#[derive(Clone, Copy)]
pub struct Plate {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub radius: f32,
}

impl Plate {
    fn span(&self) -> (f32, f32) {
        (self.left + self.radius * 0.22, self.left + self.width - self.radius * 0.22)
    }

    /// the plate's top edge at x, following its rounded corners
    fn edge(&self, x: f32) -> f32 {
        let r = self.radius;
        let dx = (x - self.left).min(self.left + self.width - x);
        if dx >= r {
            self.top
        } else {
            let k = r - dx;
            self.top + r - (r * r - k * k).max(0.0).sqrt()
        }
    }

    fn taper(&self, x: f32) -> f32 {
        let (x0, x1) = self.span();
        let d = ((x - x0).min(x1 - x) / (self.radius * 1.5)).clamp(0.0, 1.0);
        d.sqrt() * (2.0 - d).min(1.0)
    }

    /// a full drift's depth at x: soft mounds that stay put as the dock grows (slow waves in plate-local x)
    fn depth(&self, x: f32) -> f32 {
        let u = x - self.left;
        (4.4 + 1.5 * (u * 0.043 + 1.3).sin() + 0.8 * (u * 0.11 + 0.4).sin() + 0.25 * (u * 0.31 + 2.1).sin()).max(2.2) * self.taper(x)
    }

    fn col_x(&self, i: usize) -> f32 {
        let (x0, x1) = self.span();
        x0 + (x1 - x0) * i as f32 / (COLS - 1) as f32
    }
}

impl Default for Pile {
    fn default() -> Self {
        Self::new()
    }
}

impl Pile {
    pub fn new() -> Pile {
        Pile { fill: vec![1.0; COLS], banked: vec![false; COLS], flakes: Vec::new(), gen: 0, last_mouse: None, last_grow: Instant::now(), rng: 0x9E37_79B9_7F4A_7C15, timer: false }
    }

    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Flakes still falling: the dock has to keep drawing.
    pub fn falling(&self) -> bool {
        !self.flakes.is_empty()
    }

    /// Some of the drift is missing: grow it back on the timer.
    pub fn growing(&self) -> bool {
        self.fill.iter().any(|&f| f < 1.0)
    }

    /// Plough the snow the pointer passes over (pointer in window DIPs), like a snowplough on a road: the
    /// pointer clears the drift under it and pushes it ahead into a bank, and what is pushed past either end
    /// of the plate tumbles off there. A straight-down poke pushes to both sides.
    pub fn brush(&mut self, mx: f32, my: f32, p: Plate) {
        let prev = self.last_mouse.replace((mx, my));
        let Some((px, py)) = prev else { return };
        if (mx - px).abs() + (my - py).abs() < 0.3 {
            return; // a resting pointer doesn't plough
        }
        let near = |x: f32, y: f32| y >= p.top - REACH_Y.0 && y <= p.top + REACH_Y.1 && x >= p.left - REACH_X && x <= p.left + p.width + REACH_X;
        if !near(mx, my) && !near(px, py) {
            return;
        }
        let dx = mx - px;
        let dir = if dx > 0.4 { 1.0 } else if dx < -0.4 { -1.0 } else { 0.0 };
        // everything between the last and this position, so a quick swipe doesn't skip columns; the blade's
        // front edge is hard, its back edge a soft slope
        let (lo, hi) = (px.min(mx), px.max(mx));
        let (a, b) = (lo - REACH_X - if dir > 0.0 { SOFT } else { 0.0 }, hi + REACH_X + if dir < 0.0 { SOFT } else { 0.0 });
        let mut load = 0.0f32;
        for i in 0..COLS {
            let x = p.col_x(i);
            if x < a || x > b || self.fill[i] <= 0.02 {
                continue;
            }
            // only where the pointer is level with the drift along the way
            let t = if dx.abs() > 0.01 { ((x - px) / dx).clamp(0.0, 1.0) } else { 1.0 };
            if !near(x, py + (my - py) * t) {
                continue;
            }
            let behind = if dir > 0.0 { lo - x } else if dir < 0.0 { x - hi } else { 0.0 };
            let keep = ((behind - (REACH_X - 2.0)) / (SOFT + 2.0)).clamp(0.0, 1.0);
            if self.fill[i] > keep {
                // fresh snow packs down as it is pushed (so a long stroke's bank stays a bank); the bank itself
                // is already packed and moves whole
                let take = self.fill[i] - keep;
                load += if self.banked[i] { take } else { take * PACK };
                self.fill[i] = keep;
                self.banked[i] = false;
            }
        }
        if load <= 0.0 {
            return;
        }
        // push the load into a bank just ahead of the blade
        let (x0, x1) = p.span();
        let col = |x: f32| ((x - x0) / (x1 - x0) * (COLS - 1) as f32).round() as i32;
        if dir == 0.0 {
            self.bank(col(mx - REACH_X - 1.0), -1, load * 0.5, p);
            self.bank(col(mx + REACH_X + 1.0), 1, load * 0.5, p);
        } else {
            self.bank(col(mx + dir * (REACH_X + 1.0)), dir as i32, load, p);
        }
        self.gen += 1;
        self.last_grow = Instant::now(); // the ploughed road stays clear a moment before it snows again
    }

    /// Heap `load` (in columns of full drift) from column `from` onwards in direction `dir`, up to a bank's
    /// height per column; whatever runs past the plate's end falls off it.
    fn bank(&mut self, from: i32, dir: i32, mut load: f32, p: Plate) {
        let mut i = from;
        while load > 0.001 {
            if i < 0 || i >= COLS as i32 {
                self.spill(if i < 0 { 0 } else { COLS - 1 }, dir as f32, load, p);
                break;
            }
            let c = i as usize;
            // the bank's profile: rises off the blade, peaks, then trails away ahead of it
            let k = (i - from).unsigned_abs() as f32;
            let cap = (1.0 + (BANK - 1.0) * ((k + 1.0) / 5.0).min(1.0) * (-(k - 5.0).max(0.0) / 22.0).exp()).max(1.2);
            let room = (cap - self.fill[c]).max(0.0);
            let put = room.min(load);
            self.fill[c] += put;
            load -= put;
            i += dir;
        }
        // round the heap off (it keeps its snow: a [1 2 1] pass moves it between neighbours)
        // only at the blade's face: the profile is smooth already, and smoothing the whole bank every frame
        // of a stroke would flatten it
        let (s, e) = ((from - 2 * dir).min(from + 3 * dir).max(1), (from - 2 * dir).max(from + 3 * dir).min(COLS as i32 - 2));
        let (s, e) = (s as usize, e.max(s - 1) as usize);
        for _ in 0..1 {
            let f = self.fill.clone();
            for c in s..=e {
                self.fill[c] = (f[c - 1] + 2.0 * f[c] + f[c + 1]) / 4.0;
            }
        }
        let lo = from.min(i).min(from - 3 * dir.abs()).clamp(0, COLS as i32) as usize;
        let hi = (from.max(i) + 3).clamp(0, COLS as i32) as usize;
        for c in lo..hi {
            self.banked[c] |= self.fill[c] > 0.02;
        }
    }

    /// Snow pushed off the end of the plate at column `c`: it tumbles off the edge and falls.
    fn spill(&mut self, c: usize, dir: f32, load: f32, p: Plate) {
        let x = p.col_x(c);
        let top = p.edge(x) - p.depth(x).max(3.0) * 1.2;
        let n = (load * 3.0).ceil().min(14.0) as usize;
        for _ in 0..n {
            if self.flakes.len() >= MAX_FLAKES {
                break;
            }
            let (j1, j2, j3) = (self.rand(), self.rand(), self.rand());
            self.flakes.push(Flake {
                x: x + dir * 2.0 * j1,
                y: top + 4.0 * j2,
                vx: dir * (25.0 + 70.0 * j1),
                vy: -15.0 - 35.0 * j3,
                r: 0.8 + 1.1 * j3,
            });
        }
    }

    /// Move the falling flakes and grow the drift back. Returns whether anything drawn changed.
    pub fn step(&mut self, dt: f32, bottom: f32, now: Instant) -> bool {
        let mut changed = false;
        if !self.flakes.is_empty() {
            for f in &mut self.flakes {
                f.vy += GRAVITY * dt;
                f.vx *= (1.0 - 2.2 * dt).max(0.0);
                f.x += f.vx * dt;
                f.y += f.vy * dt;
            }
            self.flakes.retain(|f| f.y - f.r < bottom);
            changed = true;
        }
        if self.growing() && now.duration_since(self.last_grow) >= Duration::from_millis(GROW_MS as u64) {
            self.last_grow = now;
            for i in 0..COLS {
                if self.fill[i] < 1.0 {
                    let j = self.rand();
                    let v = self.fill[i] + GROW * (0.6 + 0.8 * j);
                    // snap the last sliver so regrowth always ends and the timer stops
                    self.fill[i] = if v > 0.97 { 1.0 } else { v };
                }
            }
            // soften the steps between columns so the drift fills in as a slope, not stripes
            let f = self.fill.clone();
            for i in 1..COLS - 1 {
                if f[i] < 1.0 {
                    self.fill[i] = (f[i - 1] + 2.0 * f[i] + f[i + 1]) / 4.0;
                }
            }
            changed = true;
        }
        if changed {
            self.gen += 1;
        }
        changed
    }

    /// Forget the pointer (it left the dock), so coming back doesn't wipe a line from where it was.
    pub fn pointer_left(&mut self) {
        self.last_mouse = None;
    }

    /// The drift as it is now, and the icicles under its full parts.
    pub fn paths(&self, p: Plate) -> Option<(Path, Option<Path>)> {
        if p.width < 4.0 * p.radius {
            return None;
        }
        let lip = |x: f32, fill: f32| p.edge(x) + 2.2 * p.taper(x) * fill.min(1.0).sqrt();
        // one closed shape per run of lying snow, so a wiped gap leaves no line behind
        let mut pb = PathBuilder::new();
        let mut i = 0;
        while i < COLS {
            if self.fill[i] <= 0.03 {
                i += 1;
                continue;
            }
            let s = i.saturating_sub(1);
            while i < COLS && self.fill[i] > 0.03 {
                i += 1;
            }
            let e = i.min(COLS - 1);
            for k in s..=e {
                let x = p.col_x(k);
                let y = p.edge(x) - p.depth(x) * self.fill[k] + 0.4;
                if k == s { pb.move_to(x, y) } else { pb.line_to(x, y) }
            }
            for k in (s..=e).rev() {
                let x = p.col_x(k);
                pb.line_to(x, lip(x, self.fill[k]));
            }
            pb.close();
        }
        let cap = pb.finish()?;
        // short icicles off the lip where the drift is whole, unevenly spaced and sized
        let mut db = PathBuilder::new();
        let (x0, x1) = p.span();
        let mut x = x0 + p.radius * 1.8;
        let mut n = 0u32;
        while x < x1 - p.radius * 1.8 {
            let i = (((x - x0) / (x1 - x0)) * (COLS - 1) as f32).round() as usize;
            let full = self.fill[i.min(COLS - 1)].min(1.0);
            if full > 0.6 {
                let f = (n as f32 * 1.7 + 0.3).sin() * 0.5 + 0.5;
                let (w, len) = (1.3 + 0.9 * f, (2.4 + 3.2 * ((n as f32 * 2.9).sin() * 0.5 + 0.5)) * (full - 0.6) / 0.4);
                let y = lip(x, full) - 0.6;
                db.move_to(x - w, y);
                db.line_to(x + w, y);
                db.quad_to(x + w * 0.5, y + len * 0.6, x, y + len);
                db.quad_to(x - w * 0.5, y + len * 0.6, x - w, y);
                db.close();
            }
            x += 26.0 + 30.0 * ((n as f32 * 2.3 + 0.7).sin() * 0.5 + 0.5);
            n += 1;
        }
        Some((cap, db.finish()))
    }

    /// Draw the seasonal top-edge decoration (light: pale glass behind). Colours are BGRA.
    pub fn draw(&self, pm: &mut PixmapMut, base: Transform, p: Plate, light: bool) {
        self.draw_themed(pm, base, p, light, "christmas");
    }

    pub fn draw_themed(&self, pm: &mut PixmapMut, base: Transform, p: Plate, light: bool, theme: &str) {
        match theme {
            "newyear" => {
                // Festive golden champagne garland lights + confetti strip
                let (x0, x1) = p.span();
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                // Subtle golden wire along the top edge
                let mut wire = PathBuilder::new();
                let mut x = x0 + 8.0;
                wire.move_to(x, p.edge(x) - 1.5);
                let step = 28.0;
                while x + step <= x1 - 8.0 {
                    let mid = x + step * 0.5;
                    let nx = x + step;
                    wire.quad_to(mid, p.edge(mid) + 5.0, nx, p.edge(nx) - 1.5);
                    x = nx;
                }
                if let Some(wp) = wire.finish() {
                    paint.set_color(Color::from_rgba8(0x38, 0xA8, 0xE8, 0xC0));
                    pm.stroke_path(&wp, &paint, &Stroke { width: 1.0, ..Default::default() }, base, None);
                }
                let palette = [
                    (0x37, 0xD4, 0xFF), // gold (BGRA)
                    (0x9E, 0xE6, 0xFF), // champagne
                    (0xFF, 0xFF, 0xFF), // white sparkle
                    (0x52, 0x9C, 0xFF), // amber
                ];
                let mut bx = x0 + 18.0;
                let mut idx = 0usize;
                while bx < x1 - 16.0 {
                    let by = p.edge(bx) + 1.5 + ((idx as f32 * 1.4).sin() * 1.5);
                    let (b, g, r) = palette[idx % palette.len()];
                    if let Some(glow) = PathBuilder::from_circle(bx, by, 5.2) {
                        paint.set_color(Color::from_rgba8(b, g, r, 0x45));
                        pm.fill_path(&glow, &paint, FillRule::Winding, base, None);
                    }
                    if let Some(bulb) = PathBuilder::from_circle(bx, by, 2.5) {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xFF));
                        pm.fill_path(&bulb, &paint, FillRule::Winding, base, None);
                    }
                    bx += 28.0;
                    idx += 1;
                }
                return;
            }
            "easter" => {
                // Soft green grass ribbon + pastel painted Easter eggs peeking over the edge
                let (x0, x1) = p.span();
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                // Grass tufts
                let mut gb = PathBuilder::new();
                let mut gx = x0 + 10.0;
                while gx < x1 - 10.0 {
                    let gy = p.edge(gx) + 1.0;
                    gb.move_to(gx, gy);
                    gb.line_to(gx + 3.0, gy - 5.5);
                    gb.line_to(gx + 6.0, gy);
                    gx += 9.0;
                }
                if let Some(grass) = gb.finish() {
                    paint.set_color(Color::from_rgba8(0x5A, 0xC8, 0x5E, 0xEE));
                    pm.fill_path(&grass, &paint, FillRule::Winding, base, None);
                }
                let eggs = [
                    (0xB8, 0xA8, 0xFF), // pastel pink (BGRA)
                    (0xFF, 0xD8, 0x8A), // baby blue
                    (0x8E, 0xE8, 0xFF), // butter yellow
                    (0xFF, 0xB8, 0xD8), // lavender
                    (0xB0, 0xF0, 0xA8), // mint
                ];
                let mut ex = x0 + 28.0;
                let mut i = 0usize;
                while ex < x1 - 24.0 {
                    let ey = p.edge(ex) - 2.0;
                    let (b, g, r) = eggs[i % eggs.len()];
                    if let Some(c) = PathBuilder::from_circle(ex, ey, 4.6) {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xFF));
                        pm.fill_path(&c, &paint, FillRule::Winding, base, None);
                        // tiny white stripe on egg
                        let mut sb = PathBuilder::new();
                        sb.move_to(ex - 4.0, ey);
                        sb.line_to(ex + 4.0, ey);
                        if let Some(stripe) = sb.finish() {
                            paint.set_color(Color::from_rgba8(0xFF, 0xFF, 0xFF, 0xCC));
                            pm.stroke_path(&stripe, &paint, &Stroke { width: 1.4, ..Default::default() }, base, None);
                        }
                    }
                    ex += 54.0;
                    i += 1;
                }
                return;
            }
            "cats" => {
                // Cute little cat silhouettes & paw prints peeking over the Dock's top edge
                let (x0, x1) = p.span();
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                let fur_cols = [
                    (0x28, 0x28, 0x2E), // tuxedo dark
                    (0x52, 0x9C, 0xE8), // ginger tabby (BGRA)
                    (0x98, 0x98, 0xA4), // grey British
                ];
                let mut cx = x0 + 36.0;
                let mut idx = 0usize;
                while cx < x1 - 32.0 {
                    let cy = p.edge(cx) + 1.0;
                    let (b, g, r) = fur_cols[idx % fur_cols.len()];
                    // Head dome
                    if let Some(head) = PathBuilder::from_circle(cx, cy - 1.5, 6.2) {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xF5));
                        pm.fill_path(&head, &paint, FillRule::Winding, base, None);
                    }
                    // Left & right ears
                    let mut eb = PathBuilder::new();
                    eb.move_to(cx - 6.0, cy - 3.5);
                    eb.line_to(cx - 7.5, cy - 11.5);
                    eb.line_to(cx - 1.2, cy - 6.2);
                    eb.close();
                    eb.move_to(cx + 6.0, cy - 3.5);
                    eb.line_to(cx + 7.5, cy - 11.5);
                    eb.line_to(cx + 1.2, cy - 6.2);
                    eb.close();
                    if let Some(ears) = eb.finish() {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xF5));
                        pm.fill_path(&ears, &paint, FillRule::Winding, base, None);
                    }
                    // Little glowing eyes
                    paint.set_color(Color::from_rgba8(0x66, 0xEE, 0xFF, 0xFF));
                    if let Some(el) = PathBuilder::from_circle(cx - 2.3, cy - 2.8, 1.1) {
                        pm.fill_path(&el, &paint, FillRule::Winding, base, None);
                    }
                    if let Some(er) = PathBuilder::from_circle(cx + 2.3, cy - 2.8, 1.1) {
                        pm.fill_path(&er, &paint, FillRule::Winding, base, None);
                    }
                    // Little paw print beside the cat
                    if cx + 38.0 < x1 - 24.0 {
                        let px = cx + 38.0;
                        let py = p.edge(px) + 0.5;
                        paint.set_color(Color::from_rgba8(0xC0, 0xA8, 0xFF, 0xB8));
                        if let Some(pad) = PathBuilder::from_circle(px, py, 2.0) {
                            pm.fill_path(&pad, &paint, FillRule::Winding, base, None);
                        }
                        for &(dx, dy) in &[(-2.2, -2.5), (0.0, -3.2), (2.2, -2.5)] {
                            if let Some(toe) = PathBuilder::from_circle(px + dx, py + dy, 0.9) {
                                pm.fill_path(&toe, &paint, FillRule::Winding, base, None);
                            }
                        }
                    }
                    cx += 82.0;
                    idx += 1;
                }
                return;
            }
            "robots" => {
                // Sleek neon-cyan circuit track & mini robot heads peeking over the top edge
                let (x0, x1) = p.span();
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                // Circuit track line
                let mut track = PathBuilder::new();
                track.move_to(x0 + 8.0, p.edge(x0 + 8.0));
                track.line_to(x1 - 8.0, p.edge(x1 - 8.0));
                if let Some(tp) = track.finish() {
                    paint.set_color(Color::from_rgba8(0xF8, 0xBD, 0x38, 0xB0));
                    pm.stroke_path(&tp, &paint, &Stroke { width: 1.5, ..Default::default() }, base, None);
                }
                let mut rx = x0 + 34.0;
                let mut idx = 0usize;
                while rx < x1 - 30.0 {
                    let ry = p.edge(rx) - 1.0;
                    // Antenna
                    let mut ab = PathBuilder::new();
                    ab.move_to(rx, ry - 9.0);
                    ab.line_to(rx, ry - 14.0);
                    if let Some(ap) = ab.finish() {
                        paint.set_color(Color::from_rgba8(0xD0, 0xD4, 0xDC, 0xEE));
                        pm.stroke_path(&ap, &paint, &Stroke { width: 1.1, ..Default::default() }, base, None);
                    }
                    let tip_col = if idx % 2 == 0 { (0xFF, 0xC4, 0x38) } else { (0x3A, 0x9E, 0xFF) };
                    if let Some(tip) = PathBuilder::from_circle(rx, ry - 14.5, 1.7) {
                        paint.set_color(Color::from_rgba8(tip_col.0, tip_col.1, tip_col.2, 0xFF));
                        pm.fill_path(&tip, &paint, FillRule::Winding, base, None);
                    }
                    // Rounded metallic robot head
                    if let Some(head) = crate::gfx::rrect(rx - 7.5, ry - 9.5, 15.0, 10.5, 3.0) {
                        paint.set_color(Color::from_rgba8(0x52, 0x48, 0x42, 0xF5));
                        pm.fill_path(&head, &paint, FillRule::Winding, base, None);
                    }
                    // Visor eyes
                    paint.set_color(Color::from_rgba8(tip_col.0, tip_col.1, tip_col.2, 0xFF));
                    if let Some(el) = PathBuilder::from_circle(rx - 3.0, ry - 4.5, 1.5) {
                        pm.fill_path(&el, &paint, FillRule::Winding, base, None);
                    }
                    if let Some(er) = PathBuilder::from_circle(rx + 3.0, ry - 4.5, 1.5) {
                        pm.fill_path(&er, &paint, FillRule::Winding, base, None);
                    }
                    // Circuit LED dots between robots
                    if rx + 36.0 < x1 - 24.0 {
                        paint.set_color(Color::from_rgba8(0xF8, 0xBD, 0x38, 0xD8));
                        if let Some(d1) = PathBuilder::from_circle(rx + 28.0, ry + 1.0, 1.6) {
                            pm.fill_path(&d1, &paint, FillRule::Winding, base, None);
                        }
                        if let Some(d2) = PathBuilder::from_circle(rx + 42.0, ry + 1.0, 1.6) {
                            pm.fill_path(&d2, &paint, FillRule::Winding, base, None);
                        }
                    }
                    rx += 78.0;
                    idx += 1;
                }
                return;
            }
            _ => {}
        }
        let Some((cap, icicles)) = self.paths(p) else { return };
        let mut paint = Paint { anti_alias: true, ..Default::default() };
        // a soft shadow under it
        paint.set_color(Color::from_rgba8(0x30, 0x18, 0x08, if light { 0x58 } else { 0x34 }));
        pm.fill_path(&cap, &paint, FillRule::Winding, base.pre_translate(0.0, 0.9), None);
        let low = if light { (0xE2, 0xCC, 0xB8) } else { (0xF6, 0xEA, 0xE2) }; // cool blue-grey underside
        if let Some(g) = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(0.0, p.top - 6.0), tiny_skia::Point::from_xy(0.0, p.top + 2.5),
            vec![
                tiny_skia::GradientStop::new(0.0, Color::from_rgba8(0xFF, 0xFF, 0xFF, 0xFC)),
                tiny_skia::GradientStop::new(1.0, Color::from_rgba8(low.0, low.1, low.2, 0xF6)),
            ],
            tiny_skia::SpreadMode::Pad, Transform::identity(),
        ) {
            paint.shader = g;
        }
        pm.fill_path(&cap, &paint, FillRule::Winding, base, None);
        if let Some(ic) = &icicles {
            pm.fill_path(ic, &paint, FillRule::Winding, base, None);
        }
        // an outline so white snow still reads on a white wallpaper
        let mut line = Paint { anti_alias: true, ..Default::default() };
        line.set_color(Color::from_rgba8(0x50, 0x3C, 0x30, if light { 0x5C } else { 0x22 }));
        let st = Stroke { width: if light { 0.8 } else { 0.6 }, ..Default::default() };
        pm.stroke_path(&cap, &line, &st, base, None);
        if let Some(ic) = &icicles {
            pm.stroke_path(ic, &line, &st, base, None);
        }
    }

    /// The falling flakes, fading out as they near the bottom.
    pub fn draw_flakes(&self, pm: &mut PixmapMut, base: Transform, bottom: f32, light: bool) {
        let mut paint = Paint { anti_alias: true, ..Default::default() };
        for f in &self.flakes {
            let a = ((bottom - f.y) / 18.0).clamp(0.0, 1.0);
            if a < 0.02 {
                continue;
            }
            if let Some(c) = PathBuilder::from_circle(f.x, f.y, f.r + if light { 0.55 } else { 0.4 }) {
                paint.set_color(Color::from_rgba8(0x50, 0x3C, 0x30, ((if light { 0x58 } else { 0x30 }) as f32 * a) as u8));
                pm.fill_path(&c, &paint, FillRule::Winding, base, None);
            }
            if let Some(c) = PathBuilder::from_circle(f.x, f.y, f.r) {
                paint.set_color(Color::from_rgba8(0xFF, 0xFF, 0xFF, (0xF4 as f32 * a) as u8));
                pm.fill_path(&c, &paint, FillRule::Winding, base, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: Plate = Plate { left: 20.0, top: 40.0, width: 460.0, radius: 18.0 };

    #[test]
    fn ploughing_banks_spills_off_the_end_and_grows_back() {
        let mut s = Pile::new();
        s.brush(100.0, 38.0, P);
        assert!(!s.growing(), "the first position only arms the plough");
        for x in (110..=160).step_by(10) {
            s.brush(x as f32, 38.0, P);
        }
        assert!(s.growing() && !s.falling(), "mid-dock the snow is pushed, not dropped");
        let wiped = s.fill.iter().filter(|&&f| f == 0.0).count();
        assert!(wiped > 20 && wiped < 60, "{wiped} columns wiped");
        let total: f32 = s.fill.iter().sum();
        assert!(total > COLS as f32 * 0.75, "the snow is moved, not lost ({total})");
        assert!(s.fill.iter().any(|&f| f > 1.5), "a bank heaps up ahead of the pointer");
        // a long stroke in small steps (as the dock sees a real swipe) keeps its bank instead of wearing it away
        let mut l = Pile::new();
        for k in 0..=34 {
            l.brush(60.0 + k as f32 * 8.0, 39.0, P);
        }
        let peak = l.fill.iter().cloned().fold(0.0, f32::max);
        let total: f32 = l.fill.iter().sum();
        assert!(peak > 2.5 && total > COLS as f32 * 0.6, "bank peak {peak}, total {total}");
        // on to the right end: the bank tumbles off it
        for x in (170..=500).step_by(10) {
            s.brush(x as f32, 38.0, P);
        }
        assert!(s.falling());
        assert!(s.fill.iter().all(|&f| f <= BANK + 0.01));
        // far above the dock: nothing
        let mut t = Pile::new();
        t.brush(100.0, 0.0, P);
        t.brush(200.0, 0.0, P);
        assert!(!t.growing());
        // the flakes land and are gone; the drift is whole again after enough steps
        let mut now = Instant::now();
        for _ in 0..400 {
            now += Duration::from_millis(16);
            s.step(0.016, 104.0, now);
        }
        assert!(!s.falling());
        for _ in 0..40 {
            now += Duration::from_millis(GROW_MS as u64);
            s.step(0.016, 104.0, now);
        }
        assert!(!s.growing());
    }

    /// A brushed drift with flakes in the air, over a dark and a white plate (target/dock_snow.png).
    #[test]
    #[ignore]
    fn dock_snow_snapshot() {
        use tiny_skia::Pixmap;
        let sc = 3.0;
        let mut out = Pixmap::new(1500, 640).unwrap();
        for (half, (bg, plate, light)) in [((0x60, 0x40, 0x30), (0x50, 0x50, 0x50), false), ((0xF4, 0xF4, 0xF4), (0xE8, 0xE8, 0xEA), true)].into_iter().enumerate() {
            let mut pm = Pixmap::new(1500, 320).unwrap();
            pm.fill(Color::from_rgba8(bg.0, bg.1, bg.2, 255));
            let base = Transform::from_scale(sc, sc);
            let mut p = Paint { anti_alias: true, ..Default::default() };
            p.set_color(Color::from_rgba8(plate.0, plate.1, plate.2, 0xE0));
            pm.fill_path(&crate::gfx::rrect(P.left, P.top, P.width, 58.0, P.radius).unwrap(), &p, FillRule::Winding, base, None);
            let mut s = Pile::new();
            // a stroke pushed off the left end, and one stopped mid-dock with its bank
            for x in (0..=14).rev() {
                s.brush(30.0 + x as f32 * 10.0, 38.0, P);
            }
            s.pointer_left();
            for x in 0..=20 {
                s.brush(210.0 + x as f32 * 6.0, 39.0, P);
            }
            let mut now = Instant::now();
            for _ in 0..12 {
                now += Duration::from_millis(16);
                s.step(0.016, 104.0, now);
            }
            s.draw(&mut pm.as_mut(), base, P, light);
            s.draw_flakes(&mut pm.as_mut(), base, 104.0, light);
            out.draw_pixmap(0, half as i32 * 320, pm.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
        }
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        assert!(crate::gfx::save_png("target/dock_snow.png", out.width(), out.height(), out.data()));
    }
}
