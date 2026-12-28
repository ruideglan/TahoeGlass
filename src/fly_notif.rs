//! Liquid Glass Notification Center panel (slide-in from right edge below menu bar).
//! Shows smart system & Golden Glass notifications (Update available, Água hydration, Battery, Wi-Fi)
//! plus a clean "Limpar" control and adaptive light/dark polarity.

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
    icon: char,
    color: (u8, u8, u8),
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

fn build_cards() -> Vec<NotifCard> {
    let mut cards = Vec::new();
    let now = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let hhmm = format!("{:02}:{:02}", now.wHour, now.wMinute);

    if let Some((ver, _)) = crate::update::available() {
        cards.push(NotifCard {
            icon: '\u{E896}',
            color: (0x0A, 0x84, 0xFF),
            title: format!("Golden Glass {ver} disponível"),
            body: "Clique no ícone Apple para atualizar com barra de progresso.".into(),
            time: "Agora".into(),
        });
    }

    let cups = crate::fly_island::load_water_cups();
    cards.push(NotifCard {
        icon: '\u{EB42}',
        color: (0x32, 0xB8, 0xFF),
        title: "Lembrete de Água".into(),
        body: if cups >= 8 {
            "Meta diária concluída: 8 de 8 copos!".into()
        } else {
            format!("Você bebeu {cups} de 8 copos hoje. Abra a Ilha Dinâmica para registrar.")
        },
        time: hhmm.clone(),
    });

    if let Some((ssid, _)) = crate::menubar::net::current() {
        cards.push(NotifCard {
            icon: '\u{E701}',
            color: (0x34, 0xC7, 0x59),
            title: "Rede Conectada".into(),
            body: format!("Conectado a {ssid}."),
            time: hhmm.clone(),
        });
    }

    cards.push(NotifCard {
        icon: '\u{E946}',
        color: (0xBF, 0x5A, 0xF2),
        title: format!("Golden Glass v{}", crate::update::CURRENT),
        body: "Central de Notificações ativa. Use o Modo Edição para arrastar a barra superior.".into(),
        time: hhmm,
    });

    cards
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
            items: build_cards(),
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

        if let Some((sh, sx, sy)) = gfx::rrect_shadow(gx, gy + 6.0 * s, gw, gh, gr, 14.0 * s, (0, 0, 0, 0x80)) {
            gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
        }
        if let Some(u) = st.under.as_ref() {
            let tint = cfg.dock_tint_rgba(dark).unwrap_or(if dark { (0x18, 0x1A, 0x22, 0xC8) } else { (0xF4, 0xF6, 0xFA, 0xD8) });
            if let Some((mut g, lx, ly)) = gfx::liquid_glass(u, gx, gy, gw, gh, gr, 16.0 * s, (0.0, 0.0), (0.0, 0.0)) {
                gfx::shade_wash(&mut g, gy - ly as f32, gh, tint, if dark { 0x16 } else { 0x36 }, if dark { 0x08 } else { 0x20 });
                gfx::blit_over(&mut pm, &g, lx, ly);
            }
        }
        if let Some(path) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(if dark { Color::from_rgba8(0x20, 0x18, 0x16, 0xC4) } else { Color::from_rgba8(0xFA, 0xF6, 0xF4, 0xD0) });
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }
        gfx::specular_rim(&mut pm, gx, gy, gw, gh, gr, 1.2 * s, if dark { 0x92 } else { 0xE0 }, if dark { 0x42 } else { 0x80 });

        let ox = MARGIN;
        let oy = MARGIN;
        let fg = if dark { (255u8, 255u8, 255u8) } else { (20u8, 22u8, 28u8) };
        let muted = if dark { (185u8, 190u8, 205u8) } else { (80u8, 86u8, 98u8) };
        let mut spots = Vec::new();

        let draw_text = |pm: &mut tiny_skia::PixmapMut<'_>, text: &str, px: f32, weight: i32, rgb: (u8, u8, u8), x: f32, y: f32| {
            let f = Font { face: gfx::ui_face(), px: (px * s).round() as i32, weight };
            if let Some(t) = gfx::text_ex(text, f, rgb) {
                gfx::blit_over(pm, &t, ((ox + x) * s).round() as i32, ((oy + y) * s).round() as i32);
            }
        };
        let fill_rr = |pm: &mut tiny_skia::PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, bgra: (u8, u8, u8, u8)| {
            if let Some(p) = gfx::rrect((ox + x) * s, (oy + y) * s, w * s, h * s, r * s) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color_rgba8(bgra.0, bgra.1, bgra.2, bgra.3);
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        };

        // Header
        draw_text(&mut pm, "Notificações", 18.0, 700, fg, 18.0, 16.0);
        if !st.items.is_empty() {
            let chov = st.hover == Some(ID_CLEAR);
            fill_rr(&mut pm, W_DIP - 102.0, 15.0, 58.0, 24.0, 12.0, if dark { (255, 255, 255, if chov { 0x30 } else { 0x1A }) } else { (0, 0, 0, if chov { 0x1E } else { 0x10 }) });
            draw_text(&mut pm, "Limpar", 11.5, 600, fg, W_DIP - 92.0, 20.0);
            spots.push((ID_CLEAR, W_DIP - 102.0, 15.0, 58.0, 24.0));
        }
        let xhov = st.hover == Some(ID_CLOSE);
        if xhov {
            fill_rr(&mut pm, W_DIP - 36.0, 15.0, 24.0, 24.0, 12.0, if dark { (255, 255, 255, 0x26) } else { (0, 0, 0, 0x14) });
        }
        draw_text(&mut pm, "×", 15.0, 500, muted, W_DIP - 28.5, 16.5);
        spots.push((ID_CLOSE, W_DIP - 36.0, 15.0, 24.0, 24.0));

        // Cards
        let mut cy = 54.0;
        if st.items.is_empty() {
            draw_text(&mut pm, "Nenhuma notificação nova", 13.0, 500, muted, 92.0, 190.0);
        } else {
            for card in &st.items {
                let ch = 78.0;
                fill_rr(&mut pm, 14.0, cy, W_DIP - 28.0, ch, 14.0, if dark { (255, 255, 255, 0x12) } else { (0, 0, 0, 0x0A) });
                // Icon badge
                fill_rr(&mut pm, 26.0, cy + 16.0, 32.0, 32.0, 9.0, (card.color.2, card.color.1, card.color.0, 0xFF));
                let gf = Font { face: gfx::ICONS, px: (15.0 * s).round() as i32, weight: 400 };
                if let Some(t) = gfx::text_ex(&card.icon.to_string(), gf, (255, 255, 255)) {
                    gfx::blit_over(&mut pm, &t, ((ox + 42.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + cy + 32.0) * s - t.height() as f32 / 2.0).round() as i32);
                }
                draw_text(&mut pm, &card.title, 12.5, 700, fg, 68.0, cy + 13.0);
                draw_text(&mut pm, &card.time, 10.5, 400, muted, W_DIP - 58.0, cy + 14.0);
                // Simple 2-line wrap for body
                let body = &card.body;
                if body.chars().count() > 38 {
                    let split = body.chars().take(38).collect::<String>();
                    let idx = split.rfind(' ').unwrap_or(split.len());
                    let l1: String = body.chars().take(idx).collect();
                    let l2: String = body.chars().skip(idx).collect::<String>().trim().chars().take(40).collect();
                    draw_text(&mut pm, &l1, 11.5, 400, muted, 68.0, cy + 34.0);
                    draw_text(&mut pm, &l2, 11.5, 400, muted, 68.0, cy + 50.0);
                } else {
                    draw_text(&mut pm, body, 11.5, 400, muted, 68.0, cy + 36.0);
                }
                cy += ch + 10.0;
            }
        }

        st.spots = spots;
        sf.present(st.hwnd, st.x, st.y);
    });
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if wparam.0 == 0 {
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
                let hit = st.spots.iter().find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh).map(|t| t.0);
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
                st.spots.iter().find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh).map(|t| t.0)
            });
            match hit {
                Some(ID_CLOSE) => close_window(),
                Some(ID_CLEAR) => {
                    STATE.with(|s| {
                        if let Some(st) = s.borrow_mut().as_mut() {
                            st.items.clear();
                        }
                    });
                    render();
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}


