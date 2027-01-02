//! macOS GoldenGate 27 modal alert/confirmation dialog drawn with Liquid Glass.
//! Replaces native Win32 MessageBoxW dialogs (Restart, Shut Down, Close All, Force Quit, info).

use std::cell::RefCell;

use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Stroke, Transform,
};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetActiveWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, GlassRole, Surface};

const MARGIN: f32 = 22.0;
const W_DIP: f32 = 296.0;
const BTN_H: f32 = 30.0;
const BTN_GAP: f32 = 10.0;
const PAD_X: f32 = 22.0;

const ID_OK: u32 = 1;
const ID_CANCEL: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DialogKind {
    Question,
    Info,
    Warning,
    Power,
    Restart,
}

struct State {
    hwnd: HWND,
    dpi: f64,
    x: i32,
    y: i32,
    h_dip: f32,
    kind: DialogKind,
    title: String,
    lines: Vec<String>,
    ok_label: String,
    cancel_label: Option<String>,
    default_cancel: bool,
    danger: bool,
    hover: Option<u32>,
    spots: Vec<(u32, f32, f32, f32, f32)>,
    result: Option<bool>,
    bg_snap: Option<tiny_skia::Pixmap>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

#[inline]
fn col(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(b, g, r, a)
}

fn wrap_text(text: &str, font: Font, max_w_px: i32) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let p = para.trim();
        if p.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for word in p.split_whitespace() {
            let cand = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if !cur.is_empty() && gfx::smooth_text_width(&cand, font) > max_w_px {
                out.push(cur);
                cur = word.to_string();
            } else {
                cur = cand;
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub fn confirm(owner: HWND, message: &str) -> bool {
    let kind = infer_kind(message);
    let pt = crate::i18n::lang() == crate::i18n::Lang::PtBr;
    let ok = match kind {
        DialogKind::Restart => if pt { "Reiniciar" } else { "Restart" },
        DialogKind::Power => if pt { "Desligar" } else { "Shut Down" },
        _ => "OK",
    };
    let cancel = if pt { "Cancelar" } else { "Cancel" };
    show_modal(owner, kind, "Golden Glass", message, ok, Some(cancel), false, false)
}

pub fn confirm_warning(owner: HWND, message: &str) -> bool {
    let pt = crate::i18n::lang() == crate::i18n::Lang::PtBr;
    let cancel = if pt { "Cancelar" } else { "Cancel" };
    show_modal(owner, DialogKind::Warning, "Golden Glass", message, "OK", Some(cancel), true, true)
}

pub fn inform(owner: HWND, message: &str) {
    let _ = show_modal(owner, DialogKind::Info, "Golden Glass", message, "OK", None, false, false);
}

fn infer_kind(msg: &str) -> DialogKind {
    let low = msg.to_lowercase();
    if low.contains("desligar") || low.contains("shut down") {
        DialogKind::Power
    } else if low.contains("reiniciar") || low.contains("restart") {
        DialogKind::Restart
    } else if low.contains("forçar") || low.contains("force quit") {
        DialogKind::Warning
    } else {
        DialogKind::Question
    }
}

#[allow(clippy::too_many_arguments)]
fn show_modal(
    owner: HWND,
    kind: DialogKind,
    title: &str,
    message: &str,
    ok_label: &str,
    cancel_label: Option<&str>,
    default_cancel: bool,
    danger: bool,
) -> bool {
    // Avoid re-entrant nested dialogs
    if STATE.with(|s| s.borrow().is_some()) {
        return false;
    }

    let (sw, sh, dpi) = crate::dock::primary_screen();
    let s = dpi as f32;
    let body_font = Font { face: gfx::ui_face(), px: (12.5 * s).round() as i32, weight: 400 };
    let max_text_px = ((W_DIP - PAD_X * 2.0) * s).round() as i32;
    let lines = wrap_text(message, body_font, max_text_px);
    let line_h = 17.0f32;
    let text_h = (lines.len().max(1) as f32) * line_h;
    let h_dip = 114.0 + text_h + 18.0 + BTN_H + 20.0;

    let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let ph = ((h_dip + 2.0 * MARGIN) * s).ceil() as i32;
    let x = ((sw * dpi) as i32 - pw) / 2;
    let y = ((sh * dpi) as i32 - ph) / 2 - (24.0 * s) as i32;

    let hinst = unsafe { GetModuleHandleW(None).unwrap() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: w!("GoldenGlassDialog"),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let mut bg_snap = gfx::capture_screen(x, y, pw as u32, ph as u32);
    if let Some(bg) = bg_snap.as_mut() {
        gfx::blur(bg, 22.0 * s);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("GoldenGlassDialog"),
            w!("Golden Glass"),
            WS_POPUP,
            x,
            y,
            pw,
            ph,
            owner,
            HMENU::default(),
            hinst,
            None,
        )
    };
    let Ok(hwnd) = hwnd else { return false };

    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            hwnd,
            dpi,
            x,
            y,
            h_dip,
            kind,
            title: title.to_string(),
            lines,
            ok_label: ok_label.to_string(),
            cancel_label: cancel_label.map(String::from),
            default_cancel,
            danger,
            hover: None,
            spots: Vec::new(),
            result: None,
            bg_snap,
        });
    });

    render();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(hwnd);
    }

    let mut msg = MSG::default();
    loop {
        let done = STATE.with(|s| s.borrow().as_ref().and_then(|st| st.result));
        if let Some(res) = done {
            close_window();
            return res;
        }
        let r = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if r.0 <= 0 {
            if r.0 == 0 {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
            }
            close_window();
            return false;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn close_window() {
    let h = STATE.with(|s| s.borrow_mut().take().map(|st| st.hwnd));
    if let Some(hwnd) = h {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn draw_badge_icon(
    pm: &mut tiny_skia::PixmapMut<'_>,
    cx: f32,
    cy: f32,
    s: f32,
    kind: DialogKind,
    dark: bool,
) {
    let r = 22.0 * s;
    let (bg, fg) = match kind {
        DialogKind::Power => (col(0xFF, 0x45, 0x3A, if dark { 0x38 } else { 0x22 }), col(0xFF, 0x45, 0x3A, 0xFF)),
        DialogKind::Restart => (col(0x0A, 0x84, 0xFF, if dark { 0x38 } else { 0x20 }), col(0x0A, 0x84, 0xFF, 0xFF)),
        DialogKind::Warning => (col(0xFF, 0x9F, 0x0A, if dark { 0x38 } else { 0x24 }), col(0xFF, 0x9F, 0x0A, 0xFF)),
        DialogKind::Question | DialogKind::Info => (col(0x0A, 0x84, 0xFF, if dark { 0x38 } else { 0x20 }), col(0x0A, 0x84, 0xFF, 0xFF)),
    };

    if let Some(circle) = gfx::rrect(cx - r, cy - r, r * 2.0, r * 2.0, r) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(bg);
        pm.fill_path(&circle, &p, FillRule::Winding, Transform::identity(), None);
        p.set_color(Color::from_rgba8(
            (fg.red() * 255.0) as u8,
            (fg.green() * 255.0) as u8,
            (fg.blue() * 255.0) as u8,
            0x44,
        ));
        pm.stroke_path(
            &circle,
            &p,
            &Stroke { width: 1.1 * s, ..Default::default() },
            Transform::identity(),
            None,
        );
    }

    let stroke = Stroke {
        width: 2.3 * s,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Default::default()
    };
    let mut p = Paint::default();
    p.anti_alias = true;
    p.set_color(fg);

    match kind {
        DialogKind::Power => {
            // Power arc (open at top) + vertical stem
            let ar = 8.5 * s;
            let mut pb = PathBuilder::new();
            let steps = 28;
            let a0 = -std::f32::consts::FRAC_PI_2 + 0.58;
            let a1 = std::f32::consts::FRAC_PI_2 * 3.0 - 0.58;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = a0 + (a1 - a0) * t;
                let px = cx + a.cos() * ar;
                let py = cy + a.sin() * ar + 0.6 * s;
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &p, &stroke, Transform::identity(), None);
            }
            let mut stem = PathBuilder::new();
            stem.move_to(cx, cy - 9.8 * s);
            stem.line_to(cx, cy - 1.2 * s);
            if let Some(path) = stem.finish() {
                pm.stroke_path(&path, &p, &stroke, Transform::identity(), None);
            }
        }
        DialogKind::Restart => {
            let ar = 8.5 * s;
            let mut pb = PathBuilder::new();
            let steps = 28;
            let a0 = -std::f32::consts::FRAC_PI_2 + 0.52;
            let a1 = std::f32::consts::FRAC_PI_2 * 3.0 - 0.12;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = a0 + (a1 - a0) * t;
                let px = cx + a.cos() * ar;
                let py = cy + a.sin() * ar;
                if i == 0 {
                    pb.move_to(px, py);
                } else {
                    pb.line_to(px, py);
                }
            }
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &p, &stroke, Transform::identity(), None);
            }
            // Arrow head near top
            let mut ah = PathBuilder::new();
            ah.move_to(cx - 4.2 * s, cy - 10.6 * s);
            ah.line_to(cx - 0.4 * s, cy - 8.2 * s);
            ah.line_to(cx - 3.8 * s, cy - 5.2 * s);
            if let Some(path) = ah.finish() {
                pm.stroke_path(&path, &p, &stroke, Transform::identity(), None);
            }
        }
        DialogKind::Warning => {
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - 9.0 * s);
            pb.line_to(cx + 9.5 * s, cy + 7.5 * s);
            pb.line_to(cx - 9.5 * s, cy + 7.5 * s);
            pb.close();
            if let Some(path) = pb.finish() {
                pm.stroke_path(&path, &p, &stroke, Transform::identity(), None);
            }
            let mut ex = PathBuilder::new();
            ex.move_to(cx, cy - 2.5 * s);
            ex.line_to(cx, cy + 2.2 * s);
            if let Some(path) = ex.finish() {
                pm.stroke_path(&path, &p, &stroke, Transform::identity(), None);
            }
            if let Some(dot) = gfx::rrect(cx - 1.3 * s, cy + 4.3 * s, 2.6 * s, 2.6 * s, 1.3 * s) {
                pm.fill_path(&dot, &p, FillRule::Winding, Transform::identity(), None);
            }
        }
        DialogKind::Question | DialogKind::Info => {
            let glyph = if kind == DialogKind::Info { "i" } else { "?" };
            let f = Font { face: gfx::ui_face(), px: (22.0 * s).round() as i32, weight: 700 };
            let rgb = (0x0Au8, 0x84u8, 0xFFu8);
            if let Some(t) = gfx::smooth_text_ex(glyph, f, rgb) {
                gfx::blit_over(
                    pm,
                    &t,
                    (cx - t.width() as f32 / 2.0).round() as i32,
                    (cy - t.height() as f32 / 2.0).round() as i32,
                );
            }
        }
    }
}

fn render() {
    STATE.with(|cell| {
        let mut g = cell.borrow_mut();
        let Some(st) = g.as_mut() else { return };
        let s = st.dpi as f32;
        let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as u32;
        let ph = ((st.h_dip + 2.0 * MARGIN) * s).ceil() as u32;
        let Some(mut sf) = Surface::new(pw, ph) else { return };
        let mut pm = sf.pixmap();
        pm.fill(Color::TRANSPARENT);

        let cfg = crate::config::Config::load();
        let raw_dark = cfg.is_dark(crate::sysctl::dark());
        let recipe = gfx::glass_recipe(&cfg, raw_dark, GlassRole::Window);
        let dark = recipe.effective_dark;
        let (gx, gy, gw, gh, gr) = (MARGIN * s, MARGIN * s, W_DIP * s, st.h_dip * s, 20.0 * s);

        // Soft floating shadow
        if let Some((sh, sx, sy)) = gfx::rrect_shadow(
            gx,
            gy + 10.0 * s,
            gw,
            gh,
            gr,
            18.0 * s,
            (0, 0, 0, if dark { 0xB4 } else { 0x46 }),
        ) {
            gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
        }

        // Liquid Glass body (unified glass_recipe)
        let mut drew_glass = false;
        if cfg.live_glass {
            if let Some(bg) = st.bg_snap.as_ref() {
                if let Some((mut g, lx, ly)) = gfx::liquid_glass(
                    bg,
                    gx,
                    gy,
                    gw,
                    gh,
                    gr,
                    recipe.band * s,
                    (0.0, 0.0),
                    (0.0, 0.0),
                ) {
                    gfx::shade_wash(&mut g, gy - ly as f32, gh, recipe.tint, recipe.a0, recipe.a1);
                    gfx::blit_over(&mut pm, &g, lx, ly);
                    drew_glass = true;
                }
            }
        }
        if !drew_glass {
            let body_col = col(recipe.tint.0, recipe.tint.1, recipe.tint.2, 0xFA);
            if let Some(p) = gfx::rrect(gx, gy, gw, gh, gr) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(body_col);
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }

        // Crisp outer border + specular rim
        if let Some(p) = gfx::rrect(gx + 0.5, gy + 0.5, gw - 1.0, gh - 1.0, gr) {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(if dark { col(255, 255, 255, 0x24) } else { col(0, 0, 0, 0x18) });
            pm.stroke_path(
                &p,
                &paint,
                &Stroke { width: 1.0 * s, ..Default::default() },
                Transform::identity(),
                None,
            );
        }
        gfx::specular_rim(&mut pm, gx, gy, gw, gh, gr, 1.15 * s, recipe.rim_strong, recipe.rim_soft);

        let ox = MARGIN;
        let oy = MARGIN;
        let fg = if dark { (245u8, 245u8, 248u8) } else { (28u8, 28u8, 32u8) };
        let muted = if dark { (192u8, 196u8, 206u8) } else { (96u8, 100u8, 110u8) };

        let draw_centered = |pm: &mut tiny_skia::PixmapMut<'_>, text: &str, px: f32, weight: i32, rgb: (u8, u8, u8), y_dip: f32| {
            let f = Font { face: gfx::ui_face(), px: (px * s).round() as i32, weight };
            let tw = gfx::smooth_text_width(text, f) as f32 / s;
            if let Some(t) = gfx::smooth_text_ex(text, f, rgb) {
                gfx::blit_over(pm, &t, ((ox + (W_DIP - tw) / 2.0) * s).round() as i32, ((oy + y_dip) * s).round() as i32);
            }
        };

        // Top icon badge
        draw_badge_icon(&mut pm, (ox + W_DIP / 2.0) * s, (oy + 42.0) * s, s, st.kind, dark);

        // Title
        draw_centered(&mut pm, &st.title, 14.0, 700, fg, 76.0);

        // Wrapped message lines
        let mut ly = 102.0;
        for line in &st.lines {
            if !line.is_empty() {
                draw_centered(&mut pm, line, 12.5, 400, muted, ly);
            }
            ly += 17.0;
        }

        // Buttons
        let mut spots = Vec::new();
        let by = st.h_dip - 20.0 - BTN_H;
        let draw_btn = |pm: &mut tiny_skia::PixmapMut<'_>,
                        spots: &mut Vec<(u32, f32, f32, f32, f32)>,
                        id: u32,
                        label: &str,
                        x: f32,
                        w: f32,
                        primary: bool,
                        danger: bool| {
            let hov = st.hover == Some(id);
            let bg = if primary {
                if danger {
                    if hov { col(0xFF, 0x5E, 0x54, 0xFF) } else { col(0xFF, 0x45, 0x3A, 0xFF) }
                } else {
                    if hov { col(0x28, 0x94, 0xFF, 0xFF) } else { col(0x0A, 0x84, 0xFF, 0xFF) }
                }
            } else if dark {
                if hov { col(255, 255, 255, 0x2C) } else { col(255, 255, 255, 0x1A) }
            } else if hov {
                col(0, 0, 0, 0x16)
            } else {
                col(0, 0, 0, 0x0C)
            };

            if let Some(p) = gfx::rrect((ox + x) * s, (oy + by) * s, w * s, BTN_H * s, 8.5 * s) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(bg);
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                if !primary {
                    paint.set_color(if dark { col(255, 255, 255, 0x1E) } else { col(0, 0, 0, 0x12) });
                    pm.stroke_path(
                        &p,
                        &paint,
                        &Stroke { width: 0.9 * s, ..Default::default() },
                        Transform::identity(),
                        None,
                    );
                }
            }
            let f = Font { face: gfx::ui_face(), px: (12.5 * s).round() as i32, weight: if primary { 600 } else { 500 } };
            let txt_rgb = if primary { (255u8, 255u8, 255u8) } else { fg };
            let tw = gfx::smooth_text_width(label, f) as f32 / s;
            if let Some(t) = gfx::smooth_text_ex(label, f, txt_rgb) {
                let ty = by + (BTN_H - t.height() as f32 / s) / 2.0 - 0.5;
                gfx::blit_over(pm, &t, ((ox + x + (w - tw) / 2.0) * s).round() as i32, ((oy + ty) * s).round() as i32);
            }
            spots.push((id, x, by, w, BTN_H));
        };

        if let Some(cancel) = st.cancel_label.clone() {
            let bw = (W_DIP - PAD_X * 2.0 - BTN_GAP) / 2.0;
            draw_btn(&mut pm, &mut spots, ID_CANCEL, &cancel, PAD_X, bw, false, false);
            draw_btn(&mut pm, &mut spots, ID_OK, &st.ok_label, PAD_X + bw + BTN_GAP, bw, true, st.danger);
        } else {
            let bw = (W_DIP - PAD_X * 2.0).min(140.0);
            let bx = (W_DIP - bw) / 2.0;
            draw_btn(&mut pm, &mut spots, ID_OK, &st.ok_label, bx, bw, true, false);
        }

        st.spots = spots;
        sf.present(st.hwnd, st.x, st.y);
    });
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOVE => {
            let nx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ny = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.x = nx;
                    st.y = ny;
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let changed = STATE.with(|s| {
                let mut g = s.borrow_mut();
                let Some(st) = g.as_mut() else { return false };
                let dx = x / st.dpi as f32 - MARGIN;
                let dy = y / st.dpi as f32 - MARGIN;
                let hit = st
                    .spots
                    .iter()
                    .find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh)
                    .map(|t| t.0);
                if hit != st.hover {
                    st.hover = hit;
                    true
                } else {
                    false
                }
            });
            if changed {
                render();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = STATE.with(|s| {
                let g = s.borrow();
                let st = g.as_ref()?;
                let dx = x / st.dpi as f32 - MARGIN;
                let dy = y / st.dpi as f32 - MARGIN;
                st.spots
                    .iter()
                    .find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh)
                    .map(|t| t.0)
            });
            if hit.is_none() {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = STATE.with(|s| {
                let g = s.borrow();
                let st = g.as_ref()?;
                let dx = x / st.dpi as f32 - MARGIN;
                let dy = y / st.dpi as f32 - MARGIN;
                st.spots
                    .iter()
                    .find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh)
                    .map(|t| t.0)
            });
            if let Some(id) = hit {
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.result = Some(id == ID_OK);
                    }
                });
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if vk == 0x1B {
                        // Escape
                        st.result = Some(false);
                    } else if vk == 0x0D {
                        // Enter
                        st.result = Some(!st.default_cancel);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.result = Some(false);
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
