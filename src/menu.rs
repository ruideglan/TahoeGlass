//! macOS-style popup menu (port of MenuStyle.xaml): dark rounded panel, blue highlight, check marks and
//! shortcut hints. `popup` is modal like TrackPopupMenu: it runs its own message loop and returns the
//! chosen entry. The window holds the mouse capture, so a click anywhere else closes it.

use std::cell::RefCell;

use tiny_skia::{Color, FillRule, Paint, Pixmap, PixmapPaint, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

pub enum Entry {
    Item { text: String, gesture: String, enabled: bool, checked: bool, icon: Option<char>, preview: Option<Pixmap> },
    Sep,
}

impl Entry {
    pub fn item(text: impl Into<String>) -> Entry {
        // every menu shows in the interface language; strings without a translation stay English
        let text: String = text.into();
        Self::named(crate::i18n::t(&text))
    }
    /// A filename or window title supplied by the user or another application.
    pub fn named(text: impl Into<String>) -> Entry {
        let text = text.into();
        Entry::Item { text, gesture: String::new(), enabled: true, checked: false, icon: None, preview: None }
    }
    pub fn preview(mut self, pm: Option<Pixmap>) -> Entry {
        if let Entry::Item { preview, .. } = &mut self {
            *preview = pm;
        }
        self
    }
    pub fn gesture(mut self, g: &str) -> Entry {
        if let Entry::Item { gesture, .. } = &mut self {
            *gesture = g.into();
        }
        self
    }
    pub fn icon(mut self, g: char) -> Entry {
        if let Entry::Item { icon, .. } = &mut self {
            *icon = Some(g);
        }
        self
    }
    pub fn checked(mut self, on: bool) -> Entry {
        if let Entry::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }
    pub fn enabled(mut self, on: bool) -> Entry {
        if let Entry::Item { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
}

/// Where the menu goes, in screen pixels.
#[derive(Clone, Copy)]
pub enum Anchor {
    /// top-left at the point (the pointer)
    Point(i32, i32),
    /// centred on x, its bottom edge at y (above a dock icon)
    Above(i32, i32),
    /// left edge at x, top at y (under a menu bar item)
    Below(i32, i32),
    /// beside a side-dock icon: the near edge at x, vertically centred on y.
    /// `rightward` opens to the right (a left dock); otherwise to the left.
    Beside { x: i32, y: i32, rightward: bool },
}

const MARGIN: f64 = 14.0; // room for the shadow around the panel
const PAD: f64 = 7.0;
const ITEM_H: f64 = 30.0;
const SEP_H: f64 = 12.0;
const MIN_W: f64 = 228.0;

struct State {
    hover: Option<usize>,
    result: Option<Option<usize>>, // Some(_) once the menu is done
    rows: Vec<(f64, f64, bool)>,    // (top, height, selectable) per entry, DIPs inside the panel's content
    dpi: f64,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn row_at(st: &State, x: i32, y: i32, w: f64) -> Option<usize> {
    let (x, y) = (x as f64 / st.dpi - MARGIN - PAD, y as f64 / st.dpi - MARGIN - PAD);
    if x < 0.0 || x > w {
        return None;
    }
    st.rows.iter().position(|&(t, h, sel)| sel && y >= t && y < t + h)
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
    let mut rc = windows::Win32::Foundation::RECT::default();
    let _ = GetClientRect(h, &mut rc);
    let inside = x >= 0 && y >= 0 && x < rc.right && y < rc.bottom;
    let content_w = |st: &State| rc.right as f64 / st.dpi - 2.0 * (MARGIN + PAD);
    match msg {
        WM_MOUSEMOVE => {
            with(|st| st.hover = row_at(st, x, y, content_w(st)));
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN if !inside => {
            with(|st| st.result = Some(None));
        }
        WM_LBUTTONUP | WM_RBUTTONUP if inside => {
            with(|st| {
                if let Some(i) = row_at(st, x, y, content_w(st)) {
                    st.result = Some(Some(i));
                }
            });
        }
        WM_KEYDOWN => {
            let k = wp.0 as u16;
            with(|st| {
                let sel: Vec<usize> = st.rows.iter().enumerate().filter(|r| r.1 .2).map(|r| r.0).collect();
                if sel.is_empty() {
                    if k == VK_ESCAPE.0 {
                        st.result = Some(None);
                    }
                    return;
                }
                let cur = st.hover.and_then(|h| sel.iter().position(|&i| i == h));
                if k == VK_DOWN.0 {
                    st.hover = Some(sel[cur.map(|c| (c + 1) % sel.len()).unwrap_or(0)]);
                } else if k == VK_UP.0 {
                    st.hover = Some(sel[cur.map(|c| (c + sel.len() - 1) % sel.len()).unwrap_or(sel.len() - 1)]);
                } else if k == VK_RETURN.0 {
                    if let Some(h) = st.hover {
                        st.result = Some(Some(h));
                    }
                } else if k == VK_ESCAPE.0 {
                    st.result = Some(None);
                }
            });
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            with(|st| {
                if st.result.is_none() {
                    st.result = Some(None);
                }
            });
        }
        WM_ACTIVATE if (wp.0 & 0xFFFF) == 0 => {
            with(|st| {
                if st.result.is_none() {
                    st.result = Some(None);
                }
            });
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => {}
    }
    DefWindowProcW(h, msg, wp, lp)
}

fn register() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: GetModuleHandleW(None).unwrap().into(),
            lpszClassName: w!("MacDockMenu"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    });
}

pub enum MenuResult {
    Chosen(usize),
    BarClick(i32),
    Dismissed,
}

pub fn popup(owner: HWND, entries: &[Entry], at: Anchor, dpi: f64) -> Option<usize> {
    match track(owner, entries, at, dpi, false) {
        MenuResult::Chosen(i) => Some(i),
        _ => None,
    }
}

pub fn bar_popup(owner: HWND, entries: &[Entry], left: i32, top: i32, dpi: f64) -> MenuResult {
    track(owner, entries, Anchor::Below(left, top), dpi, true)
}

fn track(owner: HWND, entries: &[Entry], at: Anchor, dpi: f64, from_bar: bool) -> MenuResult {
    if entries.is_empty() {
        return MenuResult::Dismissed;
    }
    register();
    let font = Font { face: gfx::ui_face(), px: (14.0 * dpi).round() as i32, weight: 400 };
    // texts first: their widths size the panel
    let mut texts: Vec<Option<(Pixmap, Option<Pixmap>)>> = Vec::new();
    let mut rows = Vec::new();
    let (mut y, mut text_w, mut gest_w, mut has_preview) = (0.0, 0.0f64, 0.0f64, false);
    for e in entries {
        match e {
            Entry::Item { text, gesture, enabled, preview, .. } => {
                let rh = if preview.is_some() {
                    has_preview = true;
                    40.0
                } else {
                    ITEM_H
                };
                let t = gfx::smooth_text(text, font);
                let g = if gesture.is_empty() { None } else { gfx::smooth_text(gesture, font) };
                text_w = text_w.max(t.as_ref().map(|p| p.width() as f64 / dpi).unwrap_or(0.0));
                gest_w = gest_w.max(g.as_ref().map(|p| p.width() as f64 / dpi + 28.0).unwrap_or(0.0));
                texts.push(t.map(|t| (t, g)));
                rows.push((y, rh, *enabled));
                y += rh;
            }
            Entry::Sep => {
                texts.push(None);
                rows.push((y, SEP_H, false));
                y += SEP_H;
            }
        }
    }
    let extra_left = if has_preview { 24.0 } else { 0.0 };
    let content_w = (8.0 + 26.0 + extra_left + text_w + gest_w + 14.0).max(MIN_W).ceil();
    let (pw, ph) = (content_w + 2.0 * (PAD + MARGIN), y + 2.0 * (PAD + MARGIN));
    let (wpx, hpx) = ((pw * dpi).ceil() as i32, (ph * dpi).ceil() as i32);

    // place it, kept on the monitor's work area
    let m = (MARGIN * dpi).round() as i32;
    let (mut x, mut yy) = match at {
        Anchor::Point(x, y) => (x - m, y - m),
        Anchor::Above(cx, bottom) => (cx - wpx / 2, bottom - hpx + m),
        Anchor::Below(left, top) => (left - m, top - m),
        Anchor::Beside { x: edge, y, rightward } => {
            let left = if rightward { edge - m } else { edge - wpx + m };
            (left, y - hpx / 2)
        }
    };
    unsafe {
        let mon = MonitorFromPoint(POINT { x: x + m, y: yy + m }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            let r = mi.rcMonitor;
            x = x.clamp(r.left - m, (r.right - wpx + m).max(r.left - m));
            if let Anchor::Point(..) = at {
                if yy + hpx - m > r.bottom {
                    yy -= hpx - 2 * m; // open upwards from the pointer
                }
            }
            yy = yy.clamp(r.top - m, (r.bottom - hpx + m).max(r.top - m));
        }
    }

    STATE.with(|s| *s.borrow_mut() = Some(State { hover: None, result: None, rows, dpi }));
    let mut surface = Surface::new(wpx as u32, hpx as u32);
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("MacDockMenu"), w!("MacDock Menu"), WS_POPUP,
            x, yy, wpx, hpx, HWND::default(), HMENU::default(), GetModuleHandleW(None).unwrap(), None,
        )
    };
    let Ok(hwnd) = hwnd else {
        STATE.with(|s| *s.borrow_mut() = None);
        return MenuResult::Dismissed;
    };
    let mut drawn_hover = None;
    let mut result = MenuResult::Dismissed;
    // Capture, blur, and saturate (vibrancy) the desktop behind the menu before showing it
    let under = gfx::capture_screen(x, yy, wpx as u32, hpx as u32).map(|mut u| {
        gfx::blur(&mut u, 20.0 * dpi as f32);
        gfx::saturate(&mut u, 1.6);
        u
    });
    let cfg = crate::config::Config::load();
    let dark = cfg.is_dark(crate::sysctl::dark());
    unsafe {
        let draw = |surface: &mut Option<Surface>, hover: Option<usize>| {
            if let Some(sf) = surface.as_mut() {
                paint(sf, entries, &texts, hover, content_w, dpi, under.as_ref(), dark, cfg.dock_tint_rgba(dark));
                sf.present(hwnd, x, yy);
            }
        };
        draw(&mut surface, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let previous = GetForegroundWindow();
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        SetCapture(hwnd);
        let mut pressed_bar = false;
        let mut msg = MSG::default();
        loop {
            if let Some(r) = with(|st| st.result).flatten() {
                if let Some(i) = r { result = MenuResult::Chosen(i); }
                break;
            }
            if GetCapture() != hwnd {
                // something took the capture without telling us (a shell popup): treat as dismiss
                break;
            }
            if !GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
            // The popup owns capture, including over its shadow and neighbouring bar titles.
            if from_bar && msg.hwnd == hwnd && matches!(msg.message, WM_LBUTTONDOWN | WM_LBUTTONUP) {
                let mut bar = windows::Win32::Foundation::RECT::default();
                let over_bar = GetWindowRect(owner, &mut bar).is_ok()
                    && msg.pt.x >= bar.left && msg.pt.x < bar.right && msg.pt.y >= bar.top && msg.pt.y < bar.bottom;
                if msg.message == WM_LBUTTONDOWN && over_bar {
                    pressed_bar = true;
                    continue;
                }
                if msg.message == WM_LBUTTONUP && pressed_bar {
                    if over_bar { result = MenuResult::BarClick(msg.pt.x - bar.left); }
                    break;
                }
            }
            // keys go to the menu even if the owner still has focus
            if msg.message == WM_KEYDOWN {
                msg.hwnd = hwnd;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            let hover = with(|st| st.hover).flatten();
            if hover != drawn_hover {
                drawn_hover = hover;
                draw(&mut surface, hover);
            }
        }
        STATE.with(|s| *s.borrow_mut() = None);
        let _ = ReleaseCapture();
        // Destroying an active unowned popup lets Windows select an unrelated app.
        if from_bar && GetForegroundWindow() == hwnd && IsWindow(previous).as_bool() {
            let _ = SetForegroundWindow(previous);
        }
        let _ = DestroyWindow(hwnd);
        if !owner.0.is_null() {
            crate::ensure_no_activate(owner);
        }
    }
    result
}

fn paint(
    sf: &mut Surface,
    entries: &[Entry],
    texts: &[Option<(Pixmap, Option<Pixmap>)>],
    hover: Option<usize>,
    cw: f64,
    dpi: f64,
    under: Option<&Pixmap>,
    dark: bool,
    user_tint: Option<(u8, u8, u8, u8)>,
) {
    let s = dpi as f32;
    let (pw, ph) = (sf.w as f64 / dpi - 2.0 * MARGIN, sf.h as f64 / dpi - 2.0 * MARGIN);
    let mut pm = sf.pixmap();
    pm.fill(Color::TRANSPARENT);
    let base = Transform::from_scale(s, s);
    let r = 16.0f32;
    let (gx, gy, gw, gh) = (MARGIN as f32 * s, MARGIN as f32 * s, pw as f32 * s, ph as f32 * s);
    let Some(panel) = gfx::rrect(MARGIN as f32, MARGIN as f32, pw as f32, ph as f32, r) else { return };

    // Soft Tahoe drop shadow
    if let Some((sh, sx, sy)) = gfx::rrect_shadow(gx, gy + 5.0 * s, gw, gh, r * s, 12.0 * s, (0, 0, 0, 0x62)) {
        gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
    }

    let mut paint = Paint::default();
    paint.anti_alias = true;
    // Frosted Liquid Glass body with vibrancy and the user's configured DockTint ("Tom do vidro")
    let (tint, a0, a1, fallback) = if let Some(t) = user_tint {
        let fb = Color::from_rgba8(t.0, t.1, t.2, t.3.max(0xC8));
        (t, if dark { 0x10u8 } else { 0x2Eu8 }, if dark { 0x06u8 } else { 0x1Au8 }, fb)
    } else if dark {
        ((0x18, 0x1E, 0x2A, 0x70), 0x26u8, 0x16u8, Color::from_rgba8(0x22, 0x26, 0x32, 0xEC))
    } else {
        ((0xF4, 0xF7, 0xFC, 0xA8), 0x6Eu8, 0x4Cu8, Color::from_rgba8(0xF6, 0xF8, 0xFC, 0xEE))
    };
    if let Some(u) = under {
        let band = (14.0 * s).min(gh * 0.4).min(gw * 0.4);
        if let Some((mut g, lx, ly)) = gfx::liquid_glass(u, gx, gy, gw, gh, r * s, band, (0.0, 0.0), (0.0, 0.0)) {
            gfx::shade_wash(&mut g, gy - ly as f32, gh, tint, a0, a1);
            gfx::blit_over(&mut pm, &g, lx, ly);
        }
    } else {
        paint.set_color(fallback);
        pm.fill_path(&panel, &paint, FillRule::Winding, base, None);
    }
    // Ultra-subtle specular hairline (no harsh border around menus)
    gfx::specular_rim(&mut pm, gx, gy, gw, gh, r * s, 0.55 * s, if dark { 0x28 } else { 0x12 }, if dark { 0x0E } else { 0x06 });

    let (left, top) = (MARGIN + PAD, MARGIN + PAD);
    let mut y = top;
    let check = gfx::smooth_text("✓", Font { face: gfx::ui_face(), px: (12.0 * dpi).round() as i32, weight: 600 });
    let icon_font = Font { face: gfx::ICONS, px: (13.5 * dpi).round() as i32, weight: 400 };
    let fg_rgb = if dark { (255u8, 255u8, 255u8) } else { (20u8, 20u8, 24u8) };
    let sep_color = if dark { Color::from_rgba8(255, 255, 255, 0x26) } else { Color::from_rgba8(0, 0, 0, 0x18) };
    let hover_color = if dark { Color::from_rgba8(255, 255, 255, 0x28) } else { Color::from_rgba8(0, 0, 0, 0x12) };
    let icon_tint = |src: &Pixmap, rgb: (u8, u8, u8)| -> Pixmap {
        let mut out = src.clone();
        for px in out.data_mut().chunks_exact_mut(4) {
            let a = px[3] as u32;
            px[0] = (rgb.2 as u32 * a / 255) as u8;
            px[1] = (rgb.1 as u32 * a / 255) as u8;
            px[2] = (rgb.0 as u32 * a / 255) as u8;
        }
        out
    };
    for (i, e) in entries.iter().enumerate() {
        match e {
            Entry::Sep => {
                if let Some(rect) = tiny_skia::Rect::from_xywh((left + 12.0) as f32, (y + SEP_H / 2.0) as f32, (cw - 24.0) as f32, 0.9) {
                    paint.set_color(sep_color);
                    pm.fill_rect(rect, &paint, base, None);
                }
                y += SEP_H;
            }
            Entry::Item { enabled, checked, icon, preview, .. } => {
                let rh = if preview.is_some() { 40.0 } else { ITEM_H };
                let op = if *enabled { 1.0 } else { 0.40 };
                if hover == Some(i) && *enabled {
                    if let Some(hl) = gfx::rrect(left as f32, y as f32, cw as f32, rh as f32, 9.0) {
                        paint.set_color(hover_color);
                        pm.fill_path(&hl, &paint, FillRule::Winding, base, None);
                    }
                }
                if let Some((t, g)) = &texts[i] {
                    let ty = ((y + (rh - t.height() as f64 / dpi) / 2.0) * dpi).round() as f32;
                    let pp = PixmapPaint { opacity: op, ..Default::default() };
                    let text_off = if preview.is_some() { 58.0 } else { 32.0 };
                    let text_x = ((left + text_off) * dpi).round() as f32;
                    let t_img = if dark { t.clone() } else { icon_tint(t, fg_rgb) };
                    pm.draw_pixmap(0, 0, t_img.as_ref(), &pp, Transform::from_translate(text_x, ty), None);
                    if let Some(g) = g {
                        let gx = ((left + cw - 12.0) * dpi).round() as f32 - g.width() as f32;
                        let gp = PixmapPaint { opacity: op * if dark { 0.68 } else { 0.55 }, ..Default::default() };
                        let g_img = if dark { g.clone() } else { icon_tint(g, fg_rgb) };
                        pm.draw_pixmap(0, 0, g_img.as_ref(), &gp, Transform::from_translate(gx, ty), None);
                    }
                    let icon_cx = ((left + 14.0) * dpi).round() as f32;
                    let icon_cy = ((y + rh / 2.0) * dpi).round() as f32;
                    if *checked {
                        if let Some(c) = &check {
                            let c_img = if dark { c.clone() } else { icon_tint(c, fg_rgb) };
                            pm.draw_pixmap(0, 0, c_img.as_ref(), &pp, Transform::from_translate(icon_cx - c.width() as f32 / 2.0, icon_cy - c.height() as f32 / 2.0), None);
                        }
                    } else if let Some(ch) = icon {
                        if preview.is_none() {
                            if let Some(ic) = gfx::text_ex(&ch.to_string(), icon_font, fg_rgb) {
                                let ip = PixmapPaint { opacity: op * 0.92, ..Default::default() };
                                pm.draw_pixmap(0, 0, ic.as_ref(), &ip, Transform::from_translate(icon_cx - ic.width() as f32 / 2.0, icon_cy - ic.height() as f32 / 2.0), None);
                            }
                        }
                    }
                    if let Some(pv) = preview {
                        let target_px = (30.0 * dpi) as f32;
                        let sc = target_px / pv.width().max(1) as f32;
                        let px = ((left + 23.0) * dpi).round() as f32;
                        let py = ((y + (rh - 30.0) / 2.0) * dpi).round() as f32;
                        let tf = Transform::from_scale(sc, sc).post_translate(px, py);
                        pm.draw_pixmap(0, 0, pv.as_ref(), &PixmapPaint { opacity: op, quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() }, tf, None);
                    }
                }
                y += rh;
            }
        }
    }
}
