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
        let t = {
            use std::sync::OnceLock;
            static START: OnceLock<Instant> = OnceLock::new();
            START.get_or_init(Instant::now).elapsed().as_secs_f32()
        };
        match theme {
            "newyear" => {
                // Standing firework rockets along the Dock + bursting colorful sparks on hover / periodically!
                let (x0, x1) = p.span();
                let span = (x1 - x0).max(60.0);
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                let colors = [
                    (0x37, 0xD4, 0xFF), // gold (BGRA)
                    (0x68, 0x5E, 0xFF), // coral red
                    (0xFF, 0xC4, 0x45), // electric cyan
                    (0xFF, 0x8C, 0xE8), // magenta
                    (0x78, 0xF5, 0x8C), // lime
                ];
                let count = 5usize;
                for i in 0..count {
                    let frac = (i as f32 + 0.5) / count as f32;
                    let rx = x0 + span * frac;
                    let ry = p.edge(rx);
                    // Burst cycle: staggered per rocket (3.6s period), or burst immediately if pointer was just nearby
                    let phase = ((t * 0.65 + i as f32 * 0.73) % 2.4);
                    let near_mouse = self.last_mouse.is_some_and(|(mx, my)| (mx - rx).abs() < 34.0 && (my - ry).abs() < 48.0);
                    let bursting = near_mouse || phase > 1.35;
                    if !bursting {
                        // Standing little firework rocket waiting to be lit
                        let mut stick = PathBuilder::new();
                        stick.move_to(rx, ry + 1.0);
                        stick.line_to(rx, ry - 9.0);
                        if let Some(sp) = stick.finish() {
                            paint.set_color(Color::from_rgba8(0x78, 0x88, 0x9E, 0xE0));
                            pm.stroke_path(&sp, &paint, &Stroke { width: 1.4, ..Default::default() }, base, None);
                        }
                        if let Some(body) = crate::gfx::rrect(rx - 2.6, ry - 15.0, 5.2, 8.0, 1.5) {
                            let (b, g, r) = colors[i % colors.len()];
                            paint.set_color(Color::from_rgba8(b, g, r, 0xFF));
                            pm.fill_path(&body, &paint, FillRule::Winding, base, None);
                        }
                        let mut tip = PathBuilder::new();
                        tip.move_to(rx - 3.2, ry - 15.0);
                        tip.line_to(rx, ry - 20.5);
                        tip.line_to(rx + 3.2, ry - 15.0);
                        tip.close();
                        if let Some(tp) = tip.finish() {
                            paint.set_color(Color::from_rgba8(0xFF, 0xFF, 0xFF, 0xF5));
                            pm.fill_path(&tp, &paint, FillRule::Winding, base, None);
                        }
                        // Tiny fuse spark
                        if let Some(fk) = PathBuilder::from_circle(rx, ry + 1.2, 1.4 + (t * 14.0).sin().abs() * 1.1) {
                            paint.set_color(Color::from_rgba8(0x45, 0xD8, 0xFF, 0xFF));
                            pm.fill_path(&fk, &paint, FillRule::Winding, base, None);
                        }
                    } else {
                        // Exploding colorful firework burst!
                        let p_norm = if near_mouse { ((t * 2.2) % 1.0) } else { ((phase - 1.35) / 1.05).clamp(0.0, 1.0) };
                        let burst_y = ry - 20.0 - (1.0 - p_norm) * 14.0 + p_norm * p_norm * 10.0;
                        let rad = 6.0 + p_norm * 24.0;
                        let alpha = ((1.0 - p_norm) * 255.0).clamp(0.0, 255.0) as u8;
                        let (b, g, r) = colors[i % colors.len()];
                        let rays = 12usize;
                        for k in 0..rays {
                            let ang = k as f32 * std::f32::consts::TAU / rays as f32 + i as f32 * 0.4;
                            let ex = rx + ang.cos() * rad;
                            let ey = burst_y + ang.sin() * rad * 0.72 + p_norm * p_norm * 7.0;
                            if let Some(dot) = PathBuilder::from_circle(ex, ey, (2.3 * (1.0 - p_norm * 0.55)).max(0.8)) {
                                paint.set_color(Color::from_rgba8(b, g, r, alpha));
                                pm.fill_path(&dot, &paint, FillRule::Winding, base, None);
                            }
                            let sx = rx + ang.cos() * (rad * 0.55);
                            let sy = burst_y + ang.sin() * (rad * 0.40);
                            if let Some(spark) = PathBuilder::from_circle(sx, sy, 1.1) {
                                paint.set_color(Color::from_rgba8(0xFF, 0xFF, 0xFF, alpha / 2));
                                pm.fill_path(&spark, &paint, FillRule::Winding, base, None);
                            }
                        }
                    }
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
                // 2 cute cats walking smoothly back and forth along the top edge of the Dock!
                let (x0, x1) = p.span();
                let walk_span = (x1 - x0 - 44.0).max(20.0);
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                let cats: [(f32, f32, (u8, u8, u8)); 2] = [
                    (0.11, 0.0, (0x24, 0x24, 0x2A)),  // tuxedo dark
                    (0.085, 2.7, (0x52, 0x9C, 0xEA)), // ginger tabby (BGRA)
                ];
                for &(speed, phase, (b, g, r)) in &cats {
                    let u = (t * speed + phase).sin();
                    let dir = if (t * speed + phase).cos() >= 0.0 { 1.0f32 } else { -1.0f32 };
                    let cx = x0 + 22.0 + (u * 0.5 + 0.5) * walk_span;
                    let cy = p.edge(cx);
                    let stride = (t * 8.0 + phase).sin() * 2.5;
                    let wag = (t * 5.5 + phase).sin() * 3.5;

                    // Wagging tail
                    let mut tb = PathBuilder::new();
                    tb.move_to(cx - dir * 8.0, cy - 6.0);
                    tb.quad_to(cx - dir * 13.0, cy - 12.0 + wag * 0.5, cx - dir * 14.0, cy - 16.0 + wag);
                    if let Some(tail) = tb.finish() {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xF5));
                        pm.stroke_path(&tail, &paint, &Stroke { width: 2.2, line_cap: tiny_skia::LineCap::Round, ..Default::default() }, base, None);
                    }
                    // Stepping legs
                    for &(lx, off) in &[(-4.5f32, stride), (4.5f32, -stride)] {
                        let mut lb = PathBuilder::new();
                        lb.move_to(cx + lx, cy - 4.0);
                        lb.line_to(cx + lx + off * dir, cy + 0.5);
                        if let Some(leg) = lb.finish() {
                            paint.set_color(Color::from_rgba8(b, g, r, 0xFF));
                            pm.stroke_path(&leg, &paint, &Stroke { width: 2.2, line_cap: tiny_skia::LineCap::Round, ..Default::default() }, base, None);
                        }
                    }
                    // Cat body
                    if let Some(body) = crate::gfx::rrect(cx - 9.0, cy - 10.5, 18.0, 7.5, 3.8) {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xFF));
                        pm.fill_path(&body, &paint, FillRule::Winding, base, None);
                    }
                    // Head
                    let hx = cx + dir * 7.5;
                    let hy = cy - 12.5;
                    if let Some(head) = PathBuilder::from_circle(hx, hy, 5.2) {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xFF));
                        pm.fill_path(&head, &paint, FillRule::Winding, base, None);
                    }
                    // Ears
                    let mut eb = PathBuilder::new();
                    eb.move_to(hx - 4.5, hy - 2.0);
                    eb.line_to(hx - 5.2, hy - 8.5);
                    eb.line_to(hx - 0.8, hy - 4.5);
                    eb.close();
                    eb.move_to(hx + 4.5, hy - 2.0);
                    eb.line_to(hx + 5.2, hy - 8.5);
                    eb.line_to(hx + 0.8, hy - 4.5);
                    eb.close();
                    if let Some(ears) = eb.finish() {
                        paint.set_color(Color::from_rgba8(b, g, r, 0xFF));
                        pm.fill_path(&ears, &paint, FillRule::Winding, base, None);
                    }
                    // Cute glowing eyes
                    paint.set_color(Color::from_rgba8(0x88, 0xFF, 0xFF, 0xFF));
                    if let Some(el) = PathBuilder::from_circle(hx + dir * 1.8, hy - 0.8, 1.0) {
                        pm.fill_path(&el, &paint, FillRule::Winding, base, None);
                    }
                }
                return;
            }
            "robots" => {
                // 2 cute mini robots walking smoothly back and forth along the top edge of the Dock!
                let (x0, x1) = p.span();
                let walk_span = (x1 - x0 - 44.0).max(20.0);
                let mut paint = Paint { anti_alias: true, ..Default::default() };
                let bots: [(f32, f32, (u8, u8, u8)); 2] = [
                    (0.09, 0.5, (0xFF, 0xC4, 0x38)), // cyan visor (BGRA)
                    (0.07, 3.3, (0x45, 0xB8, 0xFF)), // amber visor
                ];
                for &(speed, phase, visor) in &bots {
                    let u = (t * speed + phase).sin();
                    let dir = if (t * speed + phase).cos() >= 0.0 { 1.0f32 } else { -1.0f32 };
                    let rx = x0 + 22.0 + (u * 0.5 + 0.5) * walk_span;
                    let ry = p.edge(rx);
                    let bob = (t * 7.0 + phase).sin().abs() * 1.2;
                    let step = (t * 7.0 + phase).sin() * 2.2;

                    // Stepping feet
                    for &(fx, off) in &[(-4.0f32, step), (4.0f32, -step)] {
                        if let Some(foot) = crate::gfx::rrect(rx + fx + off * dir - 2.2, ry - 2.5, 4.4, 3.0, 1.2) {
                            paint.set_color(Color::from_rgba8(0x70, 0x64, 0x5C, 0xFF));
                            pm.fill_path(&foot, &paint, FillRule::Winding, base, None);
                        }
                    }
                    // Torso
                    if let Some(torso) = crate::gfx::rrect(rx - 6.5, ry - 11.5 - bob, 13.0, 9.5, 2.2) {
                        paint.set_color(Color::from_rgba8(0xA8, 0x9C, 0x92, 0xFF));
                        pm.fill_path(&torso, &paint, FillRule::Winding, base, None);
                    }
                    // Chest LED
                    if let Some(led) = PathBuilder::from_circle(rx, ry - 6.8 - bob, 1.6) {
                        paint.set_color(Color::from_rgba8(visor.0, visor.1, visor.2, 0xFF));
                        pm.fill_path(&led, &paint, FillRule::Winding, base, None);
                    }
                    // Head
                    if let Some(head) = crate::gfx::rrect(rx - 7.0, ry - 20.5 - bob, 14.0, 9.0, 2.6) {
                        paint.set_color(Color::from_rgba8(0xC6, 0xBC, 0xB4, 0xFF));
                        pm.fill_path(&head, &paint, FillRule::Winding, base, None);
                    }
                    // Visor slit + eye dot
                    if let Some(slit) = crate::gfx::rrect(rx - 5.0, ry - 17.5 - bob, 10.0, 3.2, 1.2) {
                        paint.set_color(Color::from_rgba8(0x28, 0x22, 0x20, 0xFF));
                        pm.fill_path(&slit, &paint, FillRule::Winding, base, None);
                    }
                    if let Some(eye) = PathBuilder::from_circle(rx + dir * 2.2, ry - 15.9 - bob, 1.25) {
                        paint.set_color(Color::from_rgba8(visor.0, visor.1, visor.2, 0xFF));
                        pm.fill_path(&eye, &paint, FillRule::Winding, base, None);
                    }
                    // Antenna + pulsing bulb
                    let mut ab = PathBuilder::new();
                    ab.move_to(rx, ry - 20.5 - bob);
                    ab.line_to(rx, ry - 25.5 - bob);
                    if let Some(ap) = ab.finish() {
                        paint.set_color(Color::from_rgba8(0x88, 0x80, 0x7A, 0xFF));
                        pm.stroke_path(&ap, &paint, &Stroke { width: 1.2, ..Default::default() }, base, None);
                    }
                    if let Some(tip) = PathBuilder::from_circle(rx, ry - 26.0 - bob, 1.6 + (t * 8.0 + phase).sin().abs() * 0.6) {
                        paint.set_color(Color::from_rgba8(visor.0, visor.1, visor.2, 0xFF));
                        pm.fill_path(&tip, &paint, FillRule::Winding, base, None);
                    }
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
