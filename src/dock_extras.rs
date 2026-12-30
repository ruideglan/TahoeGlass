//! macOS-style folder icons, live Dock clocks (analog & digital styles), and quick-action tiles.

use tiny_skia::{
    Color, FillRule, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode, Stroke, Transform,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::gfx::{self, Font};

fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    gfx::rrect(x, y, w, h, r)
}

fn fill_rr(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
    if let Some(p) = round_rect(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(c);
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn fill_rr_grad_v(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, top: Color, bot: Color) {
    if let Some(p) = round_rect(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        if let Some(sh) = LinearGradient::new(
            Point::from_xy(0.0, y),
            Point::from_xy(0.0, y + h),
            vec![
                tiny_skia::GradientStop::new(0.0, top),
                tiny_skia::GradientStop::new(1.0, bot),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            paint.shader = sh;
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
}

fn stroke_rr(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Color) {
    if let Some(p) = round_rect(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(c);
        let stroke = Stroke { width, ..Stroke::default() };
        pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_centered_text(pm: &mut Pixmap, s: &str, f: Font, rgb: (u8, u8, u8), cx: f32, cy: f32) {
    if let Some(t) = gfx::smooth_text_ex(s, f, rgb) {
        let x = (cx - t.width() as f32 / 2.0).round() as i32;
        let y = (cy - t.height() as f32 / 2.0).round() as i32;
        let mut mut_pm = pm.as_mut();
        gfx::blit_over(&mut mut_pm, &t, x, y);
    }
}

/// Draws centered text automatically shrinking the font size if needed so it never clips beyond `max_w`.
fn draw_centered_text_fit(pm: &mut Pixmap, s: &str, f: Font, rgb: (u8, u8, u8), cx: f32, cy: f32, max_w: f32) {
    let min_px = 7;
    let mut font = f;
    let mut rendered = gfx::smooth_text_ex(s, font, rgb);
    if let Some(ref t) = rendered {
        if max_w > 4.0 && t.width() as f32 > max_w && font.px > min_px {
            let ratio = (max_w / t.width() as f32).clamp(0.35, 1.0);
            font.px = ((font.px as f32 * ratio).floor() as i32).max(min_px);
            rendered = gfx::smooth_text_ex(s, font, rgb);
            while let Some(ref rt) = rendered {
                if rt.width() as f32 <= max_w || font.px <= min_px {
                    break;
                }
                font.px -= 1;
                rendered = gfx::smooth_text_ex(s, font, rgb);
            }
        }
    }
    if let Some(t) = rendered {
        let x = (cx - t.width() as f32 / 2.0).round() as i32;
        let y = (cy - t.height() as f32 / 2.0).round() as i32;
        let mut mut_pm = pm.as_mut();
        gfx::blit_over(&mut mut_pm, &t, x, y);
    }
}

/// Note: tiny_skia writes RGBA bytes; Surface on Windows interprets them as BGRA.
/// This helper takes standard RGB + alpha and returns the swapped Color so it renders true on Windows.
fn c_rgb(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(b, g, r, a)
}

/// Draws a macOS Tahoe / Sequoia style blue folder icon.
/// When `downloads` is true, adds an embossed downward arrow glyph like macOS Downloads stack.
pub fn folder_icon(px: u32, downloads: bool) -> Option<Pixmap> {
    let sz = px.max(24);
    let mut pm = Pixmap::new(sz, sz)?;
    let s = sz as f32;

    // Soft drop shadow beneath the folder body
    fill_rr(&mut pm, s * 0.08, s * 0.27, s * 0.84, s * 0.63, s * 0.095, c_rgb(0, 0, 0, 0x38));

    // Back tab plate (darker macOS blue)
    let mut pb = PathBuilder::new();
    let x0 = s * 0.07;
    let x1 = s * 0.93;
    let tab_x = s * 0.39;
    let tab_y = s * 0.14;
    let body_top = s * 0.22;
    let y1 = s * 0.86;
    let r = s * 0.085;
    pb.move_to(x0 + r, tab_y);
    pb.line_to(tab_x - s * 0.04, tab_y);
    pb.quad_to(tab_x + s * 0.02, tab_y, tab_x + s * 0.055, body_top);
    pb.line_to(x1 - r, body_top);
    pb.quad_to(x1, body_top, x1, body_top + r);
    pb.line_to(x1, y1 - r);
    pb.quad_to(x1, y1, x1 - r, y1);
    pb.line_to(x0 + r, y1);
    pb.quad_to(x0, y1, x0, y1 - r);
    pb.line_to(x0, tab_y + r);
    pb.quad_to(x0, tab_y, x0 + r, tab_y);
    pb.close();
    if let Some(back_path) = pb.finish() {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        if let Some(sh) = LinearGradient::new(
            Point::from_xy(0.0, tab_y),
            Point::from_xy(0.0, body_top + s * 0.12),
            vec![
                tiny_skia::GradientStop::new(0.0, c_rgb(0x4D, 0xA8, 0xF2, 0xFF)),
                tiny_skia::GradientStop::new(1.0, c_rgb(0x2B, 0x82, 0xDA, 0xFF)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            paint.shader = sh;
            pm.fill_path(&back_path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    // Subtle paper sheet peeking inside the folder lip
    fill_rr(&mut pm, s * 0.13, s * 0.255, s * 0.74, s * 0.08, s * 0.03, c_rgb(0xE8, 0xF4, 0xFF, 0x90));

    // Main front flap (vibrant macOS sky-blue gradient)
    fill_rr_grad_v(
        &mut pm,
        x0,
        s * 0.28,
        x1 - x0,
        y1 - s * 0.28,
        s * 0.085,
        c_rgb(0x89, 0xD4, 0xFF, 0xFF),
        c_rgb(0x36, 0xA2, 0xF5, 0xFF),
    );

    // Subtle top specular highlight edge on front flap
    fill_rr(&mut pm, x0 + s * 0.025, s * 0.285, x1 - x0 - s * 0.05, (s * 0.018).max(1.0), s * 0.01, c_rgb(0xFF, 0xFF, 0xFF, 0x6E));

    // Thin horizontal crease near the bottom
    fill_rr(&mut pm, x0 + s * 0.015, y1 - s * 0.085, x1 - x0 - s * 0.03, (s * 0.012).max(1.0), 0.5, c_rgb(0x1B, 0x6E, 0xC2, 0x35));

    // Outer subtle rim for crispness
    stroke_rr(&mut pm, x0, s * 0.28, x1 - x0, y1 - s * 0.28, s * 0.085, (s * 0.014).max(0.8), c_rgb(0x16, 0x5D, 0xAA, 0x45));

    // Optional embossed arrow for Downloads stack
    if downloads {
        let cx = s * 0.5;
        let cy = s * 0.57;
        let mut ap = PathBuilder::new();
        let sw = s * 0.062;
        let top = cy - s * 0.14;
        let shaft_bot = cy + s * 0.01;
        let tip = cy + s * 0.145;
        let aw = s * 0.15;
        ap.move_to(cx - sw, top);
        ap.line_to(cx + sw, top);
        ap.line_to(cx + sw, shaft_bot);
        ap.line_to(cx + aw, shaft_bot);
        ap.line_to(cx, tip);
        ap.line_to(cx - aw, shaft_bot);
        ap.line_to(cx - sw, shaft_bot);
        ap.close();
        if let Some(arrow) = ap.finish() {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(c_rgb(0x18, 0x6B, 0xC4, 0x82));
            pm.fill_path(&arrow, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    Some(pm)
}

/// Returns a cache key that changes whenever the displayed clock icon must redraw.
pub fn clock_stamp(style: &str) -> (u16, u16, u16) {
    let st = unsafe { GetLocalTime() };
    if style == "analog" {
        (st.wHour, st.wMinute, st.wSecond)
    } else {
        (st.wHour, st.wMinute, 0)
    }
}

/// Renders one of the live Dock clock styles:
/// `analog`, `digital_minimal`, `digital_inline`, `digital_flip`, `digital_neon`.
pub fn clock_icon(px: u32, style: &str, dark: bool) -> Option<Pixmap> {
    clock_icon_ex(px, style, dark, true)
}

pub fn clock_icon_ex(px: u32, style: &str, dark: bool, show_text: bool) -> Option<Pixmap> {
    clock_icon_wide(px, style, dark, show_text, false)
}

/// Renders a live Dock clock tile. When `wide` is true (2 slots, horizontal Dock),
/// renders a spacious 2×1 GoldenGate 27 card so the time, weekday and date are clearly readable.
pub fn clock_icon_wide(px: u32, style: &str, dark: bool, show_text: bool, wide: bool) -> Option<Pixmap> {
    clock_icon_blocks(px, style, dark, show_text, if wide { 2 } else { 1 })
}

/// Renders a live Dock clock tile spanning `blocks` (1, 2, or 3) Dock slots.
/// Analog always remains 1×1. Text is fitted via `draw_centered_text_fit` so nothing ever clips.
pub fn clock_icon_blocks(px: u32, style: &str, dark: bool, show_text: bool, blocks: u32) -> Option<Pixmap> {
    let sz = px.max(24);
    let blk = if style == "analog" { 1 } else { blocks.clamp(1, 3) };
    if blk >= 2 {
        let mut pm = Pixmap::new(sz * blk, sz)?;
        let h = sz as f32;
        let tw = (sz * blk) as f32;
        let m = h * 0.06;
        let cw = tw - 2.0 * m;
        let ch = h - 2.0 * m;
        let r = ch * 0.24;
        let st = unsafe { GetLocalTime() };
        let dow_short = ["DOM", "SEG", "TER", "QUA", "QUI", "SEX", "SÁB"][st.wDayOfWeek as usize % 7];
        let dow_full = ["Domingo", "Segunda", "Terça", "Quarta", "Quinta", "Sexta", "Sábado"][st.wDayOfWeek as usize % 7];
        let mon = ["jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez"][(st.wMonth as usize).saturating_sub(1).min(11)];
        let time_str = format!("{:02}:{:02}", st.wHour, st.wMinute);
        let date_str = if blk >= 3 {
            format!("{}, {:02} de {}", dow_full, st.wDay, mon)
        } else {
            format!("{}, {:02} {}", dow_short, st.wDay, mon)
        };
        let pad_x = ch * 0.14;

        match style {
            "digital_inline" => {
                fill_rr_grad_v(
                    &mut pm, m, m, cw, ch, r,
                    if dark { c_rgb(0x23, 0x26, 0x30, 0xF8) } else { c_rgb(0xFF, 0xFF, 0xFF, 0xF8) },
                    if dark { c_rgb(0x14, 0x16, 0x1D, 0xFC) } else { c_rgb(0xE8, 0xED, 0xF5, 0xFC) },
                );
                // Blue left calendar pill
                let bw = if blk >= 3 { (ch * 0.86).min(cw * 0.30) } else { cw * 0.34 };
                fill_rr_grad_v(
                    &mut pm, m + ch * 0.08, m + ch * 0.08, bw, ch - ch * 0.16, r * 0.72,
                    c_rgb(0x28, 0x98, 0xFF, 0xFF),
                    c_rgb(0x0A, 0x74, 0xEE, 0xFF),
                );
                stroke_rr(&mut pm, m, m, cw, ch, r, (h * 0.016).max(0.8), if dark { c_rgb(0xFF, 0xFF, 0xFF, 0x28) } else { c_rgb(0x00, 0x00, 0x00, 0x18) });
                let f_dow = Font { face: gfx::ui_face(), px: (h * 0.16).round() as i32, weight: 700 };
                let f_day = Font { face: gfx::ui_face(), px: (h * 0.34).round() as i32, weight: 700 };
                let bx = m + ch * 0.08 + bw * 0.5;
                draw_centered_text_fit(&mut pm, dow_short, f_dow, (235, 245, 255), bx, m + ch * 0.31, bw - ch * 0.10);
                draw_centered_text_fit(&mut pm, &format!("{:02}", st.wDay), f_day, (255, 255, 255), bx, m + ch * 0.65, bw - ch * 0.10);

                let rx0 = m + ch * 0.08 + bw;
                let rw = (m + cw) - rx0 - ch * 0.10;
                let rx = rx0 + rw * 0.5;
                let f_time = Font { face: gfx::ui_face(), px: (h * if blk >= 3 { 0.40 } else { 0.35 }).round() as i32, weight: 700 };
                let f_mon = Font { face: gfx::ui_face(), px: (h * 0.175).round() as i32, weight: 500 };
                let fg = if dark { (255, 255, 255) } else { (18, 20, 26) };
                let fg_sub = if dark { (190, 200, 218) } else { (78, 86, 102) };
                if show_text {
                    draw_centered_text_fit(&mut pm, &time_str, f_time, fg, rx, m + ch * 0.38, rw);
                    let sub_lbl = if blk >= 3 {
                        format!("{}, {:02} de {}", dow_full, st.wDay, mon)
                    } else {
                        format!("{} · {}", dow_full, mon)
                    };
                    draw_centered_text_fit(&mut pm, &sub_lbl, f_mon, fg_sub, rx, m + ch * 0.72, rw);
                } else {
                    draw_centered_text_fit(&mut pm, &time_str, f_time, fg, rx, m + ch * 0.52, rw);
                }
            }
            "digital_flip" => {
                fill_rr_grad_v(&mut pm, m, m, cw, ch, r, c_rgb(0x2C, 0x2E, 0x35, 0xFC), c_rgb(0x14, 0x15, 0x19, 0xFC));
                stroke_rr(&mut pm, m, m, cw, ch, r, (h * 0.016).max(0.8), c_rgb(0xFF, 0xFF, 0xFF, 0x26));
                let card_h = if show_text { ch * 0.56 } else { ch * 0.78 };
                let cy = if show_text { m + ch * 0.09 } else { m + (ch - card_h) * 0.5 };
                let card_w = (cw * if blk >= 3 { 0.28 } else { 0.39 }).min(ch * 1.1);
                let gap_c = ch * 0.14;
                let pair_w = card_w * 2.0 + gap_c;
                let x1 = if blk >= 3 && show_text { m + ch * 0.16 } else { m + (cw - pair_w) * 0.5 };
                let x2 = x1 + card_w + gap_c;
                fill_rr(&mut pm, x1, cy, card_w, card_h, r * 0.40, c_rgb(0x0E, 0x0F, 0x12, 0xFF));
                fill_rr(&mut pm, x2, cy, card_w, card_h, r * 0.40, c_rgb(0x0E, 0x0F, 0x12, 0xFF));
                fill_rr(&mut pm, x1, cy + card_h * 0.5 - 0.5, card_w, 1.0, 0.0, c_rgb(0x00, 0x00, 0x00, 0xA0));
                fill_rr(&mut pm, x2, cy + card_h * 0.5 - 0.5, card_w, 1.0, 0.0, c_rgb(0x00, 0x00, 0x00, 0xA0));
                let f_t = Font { face: gfx::ui_face(), px: (card_h * 0.66).round() as i32, weight: 700 };
                draw_centered_text_fit(&mut pm, &format!("{:02}", st.wHour), f_t, (255, 255, 255), x1 + card_w * 0.5, cy + card_h * 0.52, card_w * 0.86);
                draw_centered_text_fit(&mut pm, &format!("{:02}", st.wMinute), f_t, (255, 255, 255), x2 + card_w * 0.5, cy + card_h * 0.52, card_w * 0.86);
                let dot_a = if st.wSecond % 2 == 0 { 0xFF } else { 0x55 };
                for dy in [0.36_f32, 0.64] {
                    if let Some(p) = PathBuilder::from_circle(x1 + card_w + gap_c * 0.5, cy + card_h * dy, (h * 0.026).max(1.2)) {
                        let mut paint = Paint::default();
                        paint.anti_alias = true;
                        paint.set_color(c_rgb(0xFF, 0x9F, 0x0A, dot_a));
                        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                    }
                }
                if show_text {
                    if blk >= 3 {
                        let rx0 = x2 + card_w + ch * 0.14;
                        let rw = (m + cw) - rx0 - ch * 0.12;
                        let f_dow = Font { face: gfx::ui_face(), px: (h * 0.21).round() as i32, weight: 700 };
                        let f_sub = Font { face: gfx::ui_face(), px: (h * 0.18).round() as i32, weight: 500 };
                        draw_centered_text_fit(&mut pm, dow_full, f_dow, (255, 255, 255), rx0 + rw * 0.5, m + ch * 0.38, rw);
                        draw_centered_text_fit(&mut pm, &format!("{:02} de {}", st.wDay, mon), f_sub, (200, 208, 222), rx0 + rw * 0.5, m + ch * 0.68, rw);
                    } else {
                        let f_sub = Font { face: gfx::ui_face(), px: (h * 0.175).round() as i32, weight: 600 };
                        draw_centered_text_fit(&mut pm, &date_str, f_sub, (212, 218, 228), m + cw * 0.5, m + ch * 0.82, cw - pad_x);
                    }
                }
            }
            "digital_neon" => {
                fill_rr_grad_v(&mut pm, m, m, cw, ch, r, c_rgb(0x0F, 0x17, 0x2A, 0xFA), c_rgb(0x09, 0x0D, 0x1A, 0xFC));
                stroke_rr(&mut pm, m, m, cw, ch, r, (h * 0.026).max(1.2), c_rgb(0x38, 0xBD, 0xF8, 0xD8));
                let f_big = Font { face: gfx::ui_face(), px: (h * if show_text { 0.40 } else { 0.48 }).round() as i32, weight: 700 };
                let f_sub = Font { face: gfx::ui_face(), px: (h * 0.185).round() as i32, weight: 600 };
                if show_text {
                    draw_centered_text_fit(&mut pm, &time_str, f_big, (0x38, 0xBD, 0xF8), m + cw * 0.5, m + ch * 0.38, cw - pad_x);
                    draw_centered_text_fit(&mut pm, &date_str.to_uppercase(), f_sub, (0xBA, 0xE6, 0xFD), m + cw * 0.5, m + ch * 0.74, cw - pad_x);
                } else {
                    draw_centered_text_fit(&mut pm, &time_str, f_big, (0x38, 0xBD, 0xF8), m + cw * 0.5, m + ch * 0.52, cw - pad_x);
                }
            }
            _ => {
                // digital_minimal wide: frosted dark glass with big HH:MM + crisp weekday/date line
                fill_rr_grad_v(
                    &mut pm, m, m, cw, ch, r,
                    if dark { c_rgb(0x1C, 0x1E, 0x24, 0xF4) } else { c_rgb(0x28, 0x2A, 0x32, 0xF0) },
                    if dark { c_rgb(0x0E, 0x10, 0x14, 0xFA) } else { c_rgb(0x16, 0x18, 0x1E, 0xF6) },
                );
                stroke_rr(&mut pm, m, m, cw, ch, r, (h * 0.014).max(0.8), c_rgb(0xFF, 0xFF, 0xFF, 0x24));
                let f_big = Font { face: gfx::ui_face(), px: (h * if show_text { 0.40 } else { 0.48 }).round() as i32, weight: 600 };
                let f_sub = Font { face: gfx::ui_face(), px: (h * 0.19).round() as i32, weight: 500 };
                if show_text {
                    draw_centered_text_fit(&mut pm, &time_str, f_big, (255, 255, 255), m + cw * 0.5, m + ch * 0.38, cw - pad_x);
                    draw_centered_text_fit(&mut pm, &date_str, f_sub, (205, 212, 224), m + cw * 0.5, m + ch * 0.74, cw - pad_x);
                } else {
                    draw_centered_text_fit(&mut pm, &time_str, f_big, (255, 255, 255), m + cw * 0.5, m + ch * 0.52, cw - pad_x);
                }
                let dot_a = if st.wSecond % 2 == 0 { 0xE8 } else { 0x45 };
                if let Some(p) = PathBuilder::from_circle(m + cw - ch * 0.18, m + ch * 0.22, (h * 0.032).max(1.2)) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(c_rgb(0xFF, 0x9F, 0x0A, dot_a));
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        return Some(pm);
    }

    let mut pm = Pixmap::new(sz, sz)?;
    let s = sz as f32;
    let m = s * 0.06;
    let w = s - 2.0 * m;
    let r = w * 0.22;
    let st = unsafe { GetLocalTime() };
    let hh = st.wHour as f32;
    let mm = st.wMinute as f32;
    let ss = st.wSecond as f32;

    match style {
        "analog" => {
            // macOS Clock squircle backing
            fill_rr_grad_v(
                &mut pm, m, m, w, w, r,
                if dark { c_rgb(0x28, 0x29, 0x30, 0xFF) } else { c_rgb(0x1D, 0x1E, 0x22, 0xFF) },
                c_rgb(0x11, 0x12, 0x16, 0xFF),
            );
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.016).max(0.8), c_rgb(0xFF, 0xFF, 0xFF, 0x28));

            let cx = s * 0.5;
            let cy = s * 0.5;
            let dial_r = w * 0.41;

            // White circular dial
            if let Some(p) = PathBuilder::from_circle(cx, cy, dial_r) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(if dark { c_rgb(0x16, 0x17, 0x1C, 0xFF) } else { c_rgb(0xFA, 0xFA, 0xFC, 0xFF) });
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }

            // 12 hour ticks
            for i in 0..12 {
                let ang = (i as f32) * std::f32::consts::PI / 6.0 - std::f32::consts::FRAC_PI_2;
                let inner = dial_r * if i % 3 == 0 { 0.72 } else { 0.80 };
                let outer = dial_r * 0.91;
                let mut pb = PathBuilder::new();
                pb.move_to(cx + ang.cos() * inner, cy + ang.sin() * inner);
                pb.line_to(cx + ang.cos() * outer, cy + ang.sin() * outer);
                if let Some(line) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(if dark { c_rgb(0xE8, 0xEA, 0xF0, 0xDD) } else { c_rgb(0x1C, 0x1C, 0x20, 0xDD) });
                    let stroke = Stroke {
                        width: (s * if i % 3 == 0 { 0.032 } else { 0.018 }).max(0.9),
                        line_cap: tiny_skia::LineCap::Round,
                        ..Stroke::default()
                    };
                    pm.stroke_path(&line, &paint, &stroke, Transform::identity(), None);
                }
            }

            // Hour hand
            let h_ang = ((hh % 12.0) + mm / 60.0) * std::f32::consts::PI / 6.0 - std::f32::consts::FRAC_PI_2;
            let m_ang = (mm + ss / 60.0) * std::f32::consts::PI / 30.0 - std::f32::consts::FRAC_PI_2;
            let s_ang = ss * std::f32::consts::PI / 30.0 - std::f32::consts::FRAC_PI_2;

            let draw_hand = |pm: &mut Pixmap, ang: f32, len: f32, width: f32, col: Color| {
                let mut pb = PathBuilder::new();
                pb.move_to(cx, cy);
                pb.line_to(cx + ang.cos() * len, cy + ang.sin() * len);
                if let Some(path) = pb.finish() {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(col);
                    let stroke = Stroke { width, line_cap: tiny_skia::LineCap::Round, ..Stroke::default() };
                    pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                }
            };
            let hand_col = if dark { c_rgb(0xFF, 0xFF, 0xFF, 0xFF) } else { c_rgb(0x14, 0x14, 0x18, 0xFF) };
            draw_hand(&mut pm, h_ang, dial_r * 0.50, (s * 0.044).max(1.6), hand_col);
            draw_hand(&mut pm, m_ang, dial_r * 0.72, (s * 0.032).max(1.2), hand_col);
            draw_hand(&mut pm, s_ang, dial_r * 0.80, (s * 0.018).max(0.8), c_rgb(0xFF, 0x95, 0x00, 0xFF));

            // Center dot
            if let Some(p) = PathBuilder::from_circle(cx, cy, (s * 0.036).max(1.4)) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(c_rgb(0xFF, 0x95, 0x00, 0xFF));
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        "digital_flip" => {
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0x2C, 0x2E, 0x35, 0xFF), c_rgb(0x14, 0x15, 0x19, 0xFF));
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.016).max(0.8), c_rgb(0xFF, 0xFF, 0xFF, 0x26));
            // Two stacked flip cards: top HH, bottom MM
            let pad = w * 0.12;
            let cw = w - 2.0 * pad;
            let ch = (w - 2.0 * pad - w * 0.06) / 2.0;
            fill_rr(&mut pm, m + pad, m + pad, cw, ch, r * 0.35, c_rgb(0x0E, 0x0F, 0x12, 0xFF));
            fill_rr(&mut pm, m + pad, m + pad + ch + w * 0.06, cw, ch, r * 0.35, c_rgb(0x0E, 0x0F, 0x12, 0xFF));
            let f = Font { face: gfx::ui_face(), px: (s * 0.30).round() as i32, weight: 700 };
            draw_centered_text(&mut pm, &format!("{:02}", st.wHour), f, (255, 255, 255), s * 0.5, m + pad + ch * 0.5);
            draw_centered_text(&mut pm, &format!("{:02}", st.wMinute), f, (255, 255, 255), s * 0.5, m + pad + ch + w * 0.06 + ch * 0.5);
            // Center split hinge line
            fill_rr(&mut pm, m + pad, m + pad + ch * 0.5 - 0.5, cw, 1.0, 0.0, c_rgb(0x00, 0x00, 0x00, 0x90));
            fill_rr(&mut pm, m + pad, m + pad + ch + w * 0.06 + ch * 0.5 - 0.5, cw, 1.0, 0.0, c_rgb(0x00, 0x00, 0x00, 0x90));
        }
        "digital_inline" => {
            // Side-by-side HH:MM with crisp calendar-style top accent band
            fill_rr_grad_v(
                &mut pm, m, m, w, w, r,
                if dark { c_rgb(0x23, 0x26, 0x30, 0xFF) } else { c_rgb(0xFF, 0xFF, 0xFF, 0xFF) },
                if dark { c_rgb(0x14, 0x16, 0x1D, 0xFF) } else { c_rgb(0xE8, 0xED, 0xF5, 0xFF) },
            );
            // Blue header strip with weekday + day
            let hdr_h = w * 0.28;
            fill_rr_grad_v(
                &mut pm, m, m, w, hdr_h, r * 0.85,
                c_rgb(0x28, 0x98, 0xFF, 0xFF),
                c_rgb(0x0A, 0x7A, 0xFF, 0xFF),
            );
            fill_rr(&mut pm, m, m + hdr_h * 0.5, w, hdr_h * 0.5, 0.0, c_rgb(0x0A, 0x7A, 0xFF, 0xFF));
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.018).max(0.8), if dark { c_rgb(0xFF, 0xFF, 0xFF, 0x2C) } else { c_rgb(0x00, 0x00, 0x00, 0x18) });
            let dow = ["DOM", "SEG", "TER", "QUA", "QUI", "SEX", "SÁB"][st.wDayOfWeek as usize % 7];
            let f_hdr = Font { face: gfx::ui_face(), px: (s * 0.145).round() as i32, weight: 700 };
            draw_centered_text_fit(&mut pm, &format!("{dow} {:02}", st.wDay), f_hdr, (255, 255, 255), s * 0.5, m + hdr_h * 0.52, w * 0.86);
            let f_big = Font { face: gfx::ui_face(), px: (s * 0.28).round() as i32, weight: 700 };
            let fg = if dark { (255, 255, 255) } else { (18, 20, 26) };
            let cy = m + hdr_h + (w - hdr_h) * 0.50;
            draw_centered_text_fit(&mut pm, &format!("{:02}:{:02}", st.wHour, st.wMinute), f_big, fg, s * 0.5, cy, w * 0.84);
        }
        "digital_neon" => {
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0x0F, 0x17, 0x2A, 0xFF), c_rgb(0x09, 0x0D, 0x1A, 0xFF));
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.028).max(1.2), c_rgb(0x38, 0xBD, 0xF8, 0xCC));
            let f_big = Font { face: gfx::ui_face(), px: (s * 0.28).round() as i32, weight: 700 };
            let f_sub = Font { face: gfx::ui_face(), px: (s * 0.14).round() as i32, weight: 600 };
            let (hy, my) = if show_text { (s * 0.34, s * 0.61) } else { (s * 0.37, s * 0.66) };
            draw_centered_text(&mut pm, &format!("{:02}", st.wHour), f_big, (0x38, 0xBD, 0xF8), s * 0.5, hy);
            draw_centered_text(&mut pm, &format!("{:02}", st.wMinute), f_big, (0xE0, 0xF2, 0xFE), s * 0.5, my);
            if show_text {
                let dow = ["DOM", "SEG", "TER", "QUA", "QUI", "SEX", "SÁB"][st.wDayOfWeek as usize % 7];
                draw_centered_text(&mut pm, dow, f_sub, (0x7D, 0xD3, 0xFC), s * 0.5, s * 0.82);
            }
        }
        _ => {
            // digital_minimal: ultra-clean dark frosted minimal tile, stacked light HH / MM, zero clutter
            fill_rr_grad_v(
                &mut pm, m, m, w, w, r,
                if dark { c_rgb(0x1C, 0x1E, 0x24, 0xF2) } else { c_rgb(0x28, 0x2A, 0x32, 0xEE) },
                if dark { c_rgb(0x0E, 0x10, 0x14, 0xF8) } else { c_rgb(0x16, 0x18, 0x1E, 0xF4) },
            );
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.014).max(0.7), c_rgb(0xFF, 0xFF, 0xFF, 0x22));
            let f_h = Font { face: gfx::ui_face(), px: (s * 0.34).round() as i32, weight: 600 };
            let f_m = Font { face: gfx::ui_face(), px: (s * 0.34).round() as i32, weight: 400 };
            draw_centered_text(&mut pm, &format!("{:02}", st.wHour), f_h, (255, 255, 255), s * 0.5, s * 0.34);
            draw_centered_text(&mut pm, &format!("{:02}", st.wMinute), f_m, (195, 200, 212), s * 0.5, s * 0.67);
            // Tiny amber pulse dot indicating live seconds
            let dot_a = if st.wSecond % 2 == 0 { 0xE8 } else { 0x45 };
            if let Some(p) = PathBuilder::from_circle(s * 0.80, s * 0.22, (s * 0.032).max(1.2)) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(c_rgb(0xFF, 0x9F, 0x0A, dot_a));
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
    }

    Some(pm)
}

/// Draws clean macOS-style quick-action Dock tiles.
pub fn quick_icon(px: u32, kind: &str) -> Option<Pixmap> {
    let sz = px.max(24);
    let mut pm = Pixmap::new(sz, sz)?;
    let s = sz as f32;
    let m = s * 0.06;
    let w = s - 2.0 * m;
    let r = w * 0.22;

    match kind {
        "finder" => {
            // macOS Finder two-tone blue/white smiling face tile
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0x47, 0xB8, 0xFF, 0xFF), c_rgb(0x13, 0x7A, 0xF0, 0xFF));
            // Right pale silver-white half
            fill_rr_grad_v(&mut pm, m + w * 0.50, m, w * 0.50, w, r, c_rgb(0xF8, 0xFA, 0xFD, 0xFF), c_rgb(0xDC, 0xE6, 0xF5, 0xFF));
            fill_rr(&mut pm, m + w * 0.50, m, w * 0.16, w, 0.0, c_rgb(0xED, 0xF3, 0xFC, 0xFF));
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.016).max(0.8), c_rgb(0x00, 0x00, 0x00, 0x20));
            // Eyes
            let eye_col = c_rgb(0x1B, 0x2B, 0x42, 0xFF);
            let eye_y = m + w * 0.34;
            let eye_w = (w * 0.075).max(2.0);
            let eye_h = (w * 0.16).max(3.5);
            fill_rr(&mut pm, m + w * 0.27, eye_y, eye_w, eye_h, eye_w * 0.5, eye_col);
            fill_rr(&mut pm, m + w * 0.66, eye_y, eye_w, eye_h, eye_w * 0.5, eye_col);
            // Smile
            let mut sp = PathBuilder::new();
            sp.move_to(m + w * 0.24, m + w * 0.64);
            sp.quad_to(m + w * 0.50, m + w * 0.84, m + w * 0.76, m + w * 0.64);
            if let Some(smile) = sp.finish() {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(eye_col);
                let stroke = Stroke { width: (w * 0.062).max(1.8), line_cap: tiny_skia::LineCap::Round, ..Stroke::default() };
                pm.stroke_path(&smile, &paint, &stroke, Transform::identity(), None);
            }
        }
        "notes" => {
            // Apple Notes style yellow header + ruled cream paper
            fill_rr(&mut pm, m, m, w, w, r, c_rgb(0xFF, 0xFD, 0xF5, 0xFF));
            fill_rr_grad_v(&mut pm, m, m, w, w * 0.30, r * 0.8, c_rgb(0xFF, 0xD6, 0x33, 0xFF), c_rgb(0xF5, 0xB8, 0x00, 0xFF));
            fill_rr(&mut pm, m, m + w * 0.18, w, w * 0.12, 0.0, c_rgb(0xF5, 0xB8, 0x00, 0xFF));
            for i in 0..3 {
                let ly = m + w * (0.46 + i as f32 * 0.16);
                fill_rr(&mut pm, m + w * 0.14, ly, w * 0.72, (s * 0.025).max(1.0), 1.0, c_rgb(0xD2, 0xCE, 0xC2, 0xFF));
            }
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.015).max(0.8), c_rgb(0x00, 0x00, 0x00, 0x1E));
        }
        "tasks" => {
            // Apple Reminders style clean white card with 3 colored bullets + lines
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0xFF, 0xFF, 0xFF, 0xFF), c_rgb(0xF2, 0xF4, 0xF8, 0xFF));
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.015).max(0.8), c_rgb(0x00, 0x00, 0x00, 0x1C));
            let cols = [c_rgb(0x0A, 0x84, 0xFF, 0xFF), c_rgb(0xFF, 0x45, 0x3A, 0xFF), c_rgb(0xFF, 0x9F, 0x0A, 0xFF)];
            for (i, c) in cols.iter().enumerate() {
                let cy = m + w * (0.28 + i as f32 * 0.22);
                if let Some(p) = PathBuilder::from_circle(m + w * 0.23, cy, w * 0.068) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    paint.set_color(*c);
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
                fill_rr(&mut pm, m + w * 0.36, cy - w * 0.025, w * 0.46, w * 0.05, w * 0.025, c_rgb(0xC7, 0xCC, 0xD6, 0xFF));
            }
        }
        "taskmgr" => {
            // macOS Activity Monitor style dark tile with green EKG pulse
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0x28, 0x2A, 0x30, 0xFF), c_rgb(0x13, 0x15, 0x19, 0xFF));
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.016).max(0.8), c_rgb(0xFF, 0xFF, 0xFF, 0x24));
            let mut pb = PathBuilder::new();
            let mid = s * 0.52;
            pb.move_to(m + w * 0.12, mid);
            pb.line_to(m + w * 0.28, mid);
            pb.line_to(m + w * 0.38, mid - w * 0.24);
            pb.line_to(m + w * 0.50, mid + w * 0.22);
            pb.line_to(m + w * 0.62, mid - w * 0.14);
            pb.line_to(m + w * 0.72, mid);
            pb.line_to(m + w * 0.88, mid);
            if let Some(path) = pb.finish() {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(c_rgb(0x30, 0xD1, 0x58, 0xFF));
                let stroke = Stroke { width: (s * 0.045).max(1.6), line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Stroke::default() };
                pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        "calc" => {
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0x2A, 0x2B, 0x30, 0xFF), c_rgb(0x18, 0x19, 0x1D, 0xFF));
            let pad = w * 0.16;
            let gap = w * 0.08;
            let bw = (w - 2.0 * pad - gap) / 2.0;
            fill_rr(&mut pm, m + pad, m + pad, bw, bw, bw * 0.28, c_rgb(0x63, 0x63, 0x66, 0xFF));
            fill_rr(&mut pm, m + pad + bw + gap, m + pad, bw, bw, bw * 0.28, c_rgb(0xFF, 0x9F, 0x0A, 0xFF));
            fill_rr(&mut pm, m + pad, m + pad + bw + gap, bw, bw, bw * 0.28, c_rgb(0x48, 0x48, 0x4A, 0xFF));
            fill_rr(&mut pm, m + pad + bw + gap, m + pad + bw + gap, bw, bw, bw * 0.28, c_rgb(0xFF, 0x9F, 0x0A, 0xFF));
        }
        "terminal" => {
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0x26, 0x28, 0x2E, 0xFF), c_rgb(0x10, 0x11, 0x14, 0xFF));
            stroke_rr(&mut pm, m, m, w, w, r, (s * 0.018).max(0.9), c_rgb(0xFF, 0xFF, 0xFF, 0x30));
            let f = Font { face: gfx::ui_face(), px: (s * 0.34).round() as i32, weight: 700 };
            draw_centered_text(&mut pm, ">_", f, (0x4A, 0xDE, 0x80), s * 0.48, s * 0.49);
        }
        _ => {
            // snip / screenshot
            fill_rr_grad_v(&mut pm, m, m, w, w, r, c_rgb(0x38, 0xBD, 0xF8, 0xFF), c_rgb(0x02, 0x84, 0xC7, 0xFF));
            let f = Font { face: gfx::ICONS, px: (s * 0.44).round() as i32, weight: 400 };
            if let Some(t) = gfx::text_ex("\u{E722}", f, (255, 255, 255)) {
                let mut mut_pm = pm.as_mut();
                gfx::blit_over(&mut mut_pm, &t, (s * 0.5 - t.width() as f32 / 2.0).round() as i32, (s * 0.5 - t.height() as f32 / 2.0).round() as i32);
            }
        }
    }

    Some(pm)
}
