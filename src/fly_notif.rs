//! Liquid Glass Notification Center panel displaying ONLY real Windows Action Center notifications
//! read from `%LOCALAPPDATA%\Microsoft\Windows\Notifications\wpndatabase.db` (zero fake entries).

use std::cell::RefCell;

use tiny_skia::{Color, FillRule, Paint, Pixmap, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

const MARGIN: f32 = 16.0;
const W_DIP: f32 = 344.0;
const H_DIP: f32 = 420.0;

const ID_CLOSE: u32 = 1;
const ID_CLEAR: u32 = 2;

#[derive(Clone)]
struct NotifCard {
    app: String,
    title: String,
    body: String,
    time: String,
}

struct State {
    hwnd: HWND,
    dpi: f64,
    x: i32,
    y: i32,
    under: Option<Pixmap>,
    items: Vec<NotifCard>,
    hover: Option<u32>,
    spots: Vec<(u32, f32, f32, f32, f32)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn format_filetime_local(ft_100ns: i64) -> String {
    if ft_100ns <= 0 {
        return String::new();
    }
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
    use windows::Win32::System::Time::FileTimeToSystemTime;
    let ft = FILETIME {
        dwLowDateTime: (ft_100ns as u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: ((ft_100ns as u64) >> 32) as u32,
    };
    let mut st = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft, &mut st).is_ok() {
            let loc = GetLocalTime();
            let utc = GetSystemTime();
            let mut tz_off = (loc.wHour as i32 * 60 + loc.wMinute as i32) - (utc.wHour as i32 * 60 + utc.wMinute as i32);
            if tz_off < -720 { tz_off += 1440; }
            if tz_off > 840 { tz_off -= 1440; }
            let mut total_m = st.wHour as i32 * 60 + st.wMinute as i32 + tz_off;
            total_m = total_m.rem_euclid(1440);
            return format!("{:02}:{:02}", total_m / 60, total_m % 60);
        }
    }
    String::new()
}

fn notif_cleared_at() -> i64 {
    crate::config::read_disk()
        .and_then(|v| v.get("NotifClearedAt").and_then(|x| x.as_i64()))
        .unwrap_or(0)
}

fn load_real_notifications() -> Vec<NotifCard> {
    let cleared_at = notif_cleared_at();
    crate::badges::toast_details(12)
        .into_iter()
        .filter(|(_, _, _, ft)| *ft > cleared_at)
        .map(|(app, title, body, ft)| NotifCard {
            app,
            title,
            body,
            time: format_filetime_local(ft),
        })
        .collect()
}

pub fn toggle(owner: HWND, right_px: i32, top_px: i32) {
    let existing = STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if existing.is_some() {
        close_window();
        return;
    }
    open(owner, right_px, top_px);
}

fn open(owner: HWND, right_px: i32, top_px: i32) {
    let (sw, _sh, dpi) = crate::dock::primary_screen();
    let s = dpi as f32;
    let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let ph = ((H_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let x = (right_px - pw + (MARGIN * s) as i32).clamp(0, ((sw * dpi) as i32 - pw).max(0));
    let y = (top_px - (MARGIN * s) as i32 + (4.0 * s) as i32).max(0);

    let under = gfx::capture_screen(x, y, pw as u32, ph as u32).map(|mut u| {
        gfx::blur(&mut u, 22.0 * s);
        gfx::saturate(&mut u, 1.5);
        u
    });

    let hinst = unsafe { GetModuleHandleW(None).unwrap() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: w!("GoldenGlassNotif"),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("GoldenGlassNotif"),
            w!("Notificações"),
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
    let Ok(hwnd) = hwnd else { return };

    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            hwnd,
            dpi,
            x,
            y,
            under,
            items: load_real_notifications(),
            hover: None,
            spots: Vec::new(),
        });
    });

    render();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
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

fn render() {
    STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(st) = guard.as_mut() else { return };
        let s = st.dpi as f32;
        let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as u32;
        let ph = ((H_DIP + 2.0 * MARGIN) * s).ceil() as u32;
        let Some(mut sf) = Surface::new(pw, ph) else { return };
        let mut pm = sf.pixmap();
        pm.fill(Color::TRANSPARENT);

        let cfg = crate::config::Config::load();
        let dark = cfg.is_dark(crate::sysctl::dark());
        let (gx, gy, gw, gh, gr) = (MARGIN * s, MARGIN * s, W_DIP * s, H_DIP * s, 20.0 * s);

        if let Some((sh, sx, sy)) = gfx::rrect_shadow(gx, gy + 8.0 * s, gw, gh, gr, 14.0 * s, (0, 0, 0, 0x80)) {
            gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
        }
        if let Some(u) = st.under.as_ref() {
            let tint = cfg.dock_tint_rgba(dark).unwrap_or(if dark { (0x18, 0x1A, 0x22, 0xC8) } else { (0xF6, 0xF7, 0xFB, 0xDE) });
            if let Some((mut g, lx, ly)) = gfx::liquid_glass(u, gx, gy, gw, gh, gr, 14.0 * s, (0.0, 0.0), (0.0, 0.0)) {
                gfx::shade_wash(&mut g, gy - ly as f32, gh, tint, if dark { 0x1C } else { 0x42 }, if dark { 0x0A } else { 0x26 });
                gfx::blit_over(&mut pm, &g, lx, ly);
            }
        }
        if let Some(path) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(if dark { Color::from_rgba8(0x20, 0x1A, 0x18, 0xA8) } else { Color::from_rgba8(0xFA, 0xF8, 0xF6, 0xC8) });
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }

        let ox = MARGIN;
        let oy = MARGIN;
        let fg = if dark { (255u8, 255u8, 255u8) } else { (20u8, 22u8, 28u8) };
        let muted = if dark { (185u8, 190u8, 205u8) } else { (95u8, 100u8, 112u8) };
        let card_bg = if dark { (255, 255, 255, 0x16) } else { (255, 255, 255, 0xEA) };

        let draw_text = |pm: &mut tiny_skia::PixmapMut<'_>, text: &str, px: f32, weight: i32, rgb: (u8, u8, u8), x: f32, y: f32| {
            let f = Font { face: gfx::ui_face(), px: (px * s).round() as i32, weight };
            if let Some(t) = gfx::smooth_text_ex(text, f, rgb) {
                gfx::blit_over(pm, &t, ((ox + x) * s).round() as i32, ((oy + y) * s).round() as i32);
            }
        };
        let fill_rr = |pm: &mut tiny_skia::PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, rgba: (u8, u8, u8, u8)| {
            if let Some(p) = gfx::rrect((ox + x) * s, (oy + y) * s, w * s, h * s, r * s) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(Color::from_rgba8(rgba.2, rgba.1, rgba.0, rgba.3));
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        };

        let mut spots = Vec::new();
        draw_text(&mut pm, "Notificações", 16.0, 600, fg, 18.0, 16.0);
        let sub_cnt = format!("{}", st.items.len());
        if !st.items.is_empty() {
            fill_rr(&mut pm, 128.0, 18.0, 24.0, 18.0, 9.0, (0x0A, 0x84, 0xFF, 0xFF));
            draw_text(&mut pm, &sub_cnt, 10.5, 600, (255, 255, 255), 136.0, 20.0);
        }

        // Clear button
        if !st.items.is_empty() {
            let clr_hov = st.hover == Some(ID_CLEAR);
            fill_rr(
                &mut pm,
                W_DIP - 84.0,
                16.0,
                68.0,
                22.0,
                11.0,
                if clr_hov { (0x0A, 0x84, 0xFF, 0xE8) } else if dark { (255, 255, 255, 0x1E) } else { (0, 0, 0, 0x10) },
            );
            draw_text(&mut pm, "Limpar", 10.5, 500, if clr_hov { (255, 255, 255) } else { fg }, W_DIP - 67.0, 20.0);
            spots.push((ID_CLEAR, W_DIP - 84.0, 16.0, 68.0, 22.0));
        }

        if st.items.is_empty() {
            draw_text(&mut pm, "Nenhuma notificação.", 12.5, 400, muted, 102.0, 186.0);
        } else {
            let mut cy = 54.0;
            for item in &st.items {
                if cy + 68.0 > H_DIP - 14.0 {
                    break;
                }
                fill_rr(&mut pm, 14.0, cy, W_DIP - 28.0, 62.0, 12.0, card_bg);
                let app_short: String = item.app.chars().take(24).collect();
                draw_text(&mut pm, &app_short, 10.5, 600, (0x0A, 0x84, 0xFF), 26.0, cy + 8.0);
                if !item.time.is_empty() {
                    draw_text(&mut pm, &item.time, 10.0, 400, muted, W_DIP - 62.0, cy + 8.0);
                }
                let title_short: String = item.title.chars().take(42).collect();
                draw_text(&mut pm, &title_short, 12.0, 600, fg, 26.0, cy + 24.0);
                let body_short: String = item.body.chars().take(48).collect();
                draw_text(&mut pm, &body_short, 11.0, 400, muted, 26.0, cy + 41.0);
                cy += 70.0;
            }
        }

        spots.push((ID_CLOSE, 0.0, 0.0, 0.0, 0.0));
        st.spots = spots;
        sf.present(st.hwnd, st.x, st.y);
    });
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 {
                close_window();
            }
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
                let hit = st.spots.iter().find(|&&(_, sx, sy, sw, sh)| sw > 0.0 && dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh).map(|t| t.0);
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
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = STATE.with(|s| {
                let g = s.borrow();
                let st = g.as_ref()?;
                let dx = x / st.dpi as f32 - MARGIN;
                let dy = y / st.dpi as f32 - MARGIN;
                st.spots.iter().find(|&&(_, sx, sy, sw, sh)| sw > 0.0 && dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh).map(|t| t.0)
            });
            if hit == Some(ID_CLEAR) {
                crate::config::save_key("NotifClearedAt", serde_json::json!(crate::badges::now_filetime()));
                STATE.with(|s| {
                    if let Some(st) = s.borrow_mut().as_mut() {
                        st.items.clear();
                        st.hover = None;
                    }
                });
                render();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == 0x1B {
                close_window();
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
