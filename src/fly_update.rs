//! Custom Liquid Glass Update Dialog for Golden Glass with real-time download progress bar & percentage.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use tiny_skia::{Color, FillRule, Paint, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};
use crate::shell;

const MARGIN: f32 = 16.0;
const W_DIP: f32 = 400.0;
const H_DIP: f32 = 240.0;
const WM_UPD_PROGRESS: u32 = WM_APP + 42;
const WM_UPD_DONE: u32 = WM_APP + 43;

#[derive(Clone, PartialEq)]
enum Phase {
    Prompt,
    UpToDate,
    Downloading { done: usize, total: usize, stage: &'static str },
    Error(String),
}

struct Shared {
    phase: Phase,
    version: String,
    url: String,
    owner: isize,
}

struct State {
    hwnd: HWND,
    dpi: f64,
    x: i32,
    y: i32,
    under: Option<Pixmap>,
    shared: Arc<Mutex<Shared>>,
    hover: Option<u32>,
    spots: Vec<(u32, f32, f32, f32, f32)>,
}

const ID_CLOSE: u32 = 1;
const ID_LATER: u32 = 2;
const ID_RELEASE: u32 = 3;
const ID_INSTALL: u32 = 4;

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn open(owner: HWND, version: String, url: String) {
    open_phase(owner, version, url, Phase::Prompt);
}

pub fn open_up_to_date(owner: HWND, current: String) {
    open_phase(owner, current, String::new(), Phase::UpToDate);
}

fn open_phase(owner: HWND, version: String, url: String, initial_phase: Phase) {
    let existing = STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if let Some(h) = existing {
        unsafe {
            let _ = SetForegroundWindow(h);
        }
        return;
    }

    let (sw, sh, dpi) = crate::dock::primary_screen();
    let s = dpi as f32;
    let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let ph = ((H_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let x = ((sw * dpi) as i32 - pw) / 2;
    let y = ((sh * dpi) as i32 - ph) / 2;

    let under = gfx::capture_screen(x, y, pw as u32, ph as u32).map(|mut u| {
        gfx::blur(&mut u, 22.0 * s);
        gfx::saturate(&mut u, 1.5);
        u
    });

    let hinst = unsafe { GetModuleHandleW(None).unwrap() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: w!("GoldenGlassUpdate"),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("GoldenGlassUpdate"),
            w!("Atualização — Golden Glass"),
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

    let shared = Arc::new(Mutex::new(Shared {
        phase: initial_phase,
        version,
        url,
        owner: owner.0 as isize,
    }));

    STATE.with(|st| {
        *st.borrow_mut() = Some(State {
            hwnd,
            dpi,
            x,
            y,
            under,
            shared,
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

fn start_download() {
    let Some((hwnd, shared)) = STATE.with(|s| s.borrow().as_ref().map(|st| (st.hwnd, st.shared.clone()))) else { return };
    if !crate::update::begin_install() {
        return;
    }
    let (version, url, owner) = {
        let mut g = shared.lock().unwrap();
        g.phase = Phase::Downloading { done: 0, total: 0, stage: "download" };
        (g.version.clone(), g.url.clone(), g.owner)
    };
    render();

    let h_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let mut last_pct = 101u32;
        let res = crate::update::install_progress(&version, |done, total, stage| {
            let pct = if total > 0 { ((done as f64 / total as f64) * 100.0).round() as u32 } else { 0 };
            let should_send = stage != "download" || pct != last_pct;
            if should_send {
                last_pct = pct;
                if let Ok(mut g) = shared.lock() {
                    g.phase = Phase::Downloading { done, total, stage };
                }
                unsafe {
                    let _ = PostMessageW(HWND(h_raw as *mut _), WM_UPD_PROGRESS, WPARAM(0), LPARAM(0));
                }
            }
        });
        crate::update::finish_install(res.clone().map(|()| version.clone()).map_err(|e| (version, url, e)));
        unsafe {
            let _ = PostMessageW(HWND(h_raw as *mut _), WM_UPD_DONE, WPARAM(0), LPARAM(0));
            if res.is_ok() {
                let _ = PostMessageW(HWND(owner as *mut _), crate::menubar::WM_UPDATE_DONE, WPARAM(0), LPARAM(0));
            }
        }
    });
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
        let (gx, gy, gw, gh, gr) = (MARGIN * s, MARGIN * s, W_DIP * s, H_DIP * s, 22.0 * s);

        if let Some((sh, sx, sy)) = gfx::rrect_shadow(gx, gy + 8.0 * s, gw, gh, gr, 14.0 * s, (0, 0, 0, 0x88)) {
            gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
        }

        if let Some(u) = st.under.as_ref() {
            let tint = cfg.dock_tint_rgba(dark).unwrap_or(if dark { (0x18, 0x1A, 0x22, 0xD8) } else { (0xF4, 0xF6, 0xFA, 0xE6) });
            if let Some((mut g, lx, ly)) = gfx::liquid_glass(u, gx, gy, gw, gh, gr, 16.0 * s, (0.0, 0.0), (0.0, 0.0)) {
                gfx::shade_wash(&mut g, gy - ly as f32, gh, tint, if dark { 0x18 } else { 0x40 }, if dark { 0x0A } else { 0x24 });
                gfx::blit_over(&mut pm, &g, lx, ly);
            }
        } else if let Some(path) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(if dark { Color::from_rgba8(0x22, 0x1A, 0x18, 0xF0) } else { Color::from_rgba8(0xFA, 0xF6, 0xF4, 0xF4) });
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }

        // Solid frosted backing veil so underlying text stays cleanly diffused
        if let Some(path) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color(if dark { Color::from_rgba8(0x20, 0x18, 0x16, 0xB8) } else { Color::from_rgba8(0xFA, 0xF7, 0xF5, 0xBE) });
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }

        gfx::specular_rim(&mut pm, gx, gy, gw, gh, gr, 1.2 * s, if dark { 0x9E } else { 0xE0 }, if dark { 0x46 } else { 0x80 });

        // Subtle outer hairline border matching macOS GoldenGate 27 dialogs
        if let Some(p) = gfx::rrect(gx + 0.5, gy + 0.5, gw - 1.0, gh - 1.0, gr) {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(if dark { Color::from_rgba8(255, 255, 255, 0x20) } else { Color::from_rgba8(0, 0, 0, 0x16) });
            pm.stroke_path(&p, &paint, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
        }

        let (phase, version) = {
            let g = st.shared.lock().unwrap();
            (g.phase.clone(), g.version.clone())
        };

        let mut spots = Vec::new();
        let ox = MARGIN;
        let oy = MARGIN;
        let fg = if dark { (255u8, 255u8, 255u8) } else { (20u8, 20u8, 26u8) };
        let muted = if dark { (185u8, 190u8, 205u8) } else { (85u8, 90u8, 102u8) };

        let draw_text = |pm: &mut tiny_skia::PixmapMut<'_>, text: &str, px: f32, weight: i32, rgb: (u8, u8, u8), x: f32, y: f32| {
            let f = Font { face: gfx::ui_face(), px: (px * s).round() as i32, weight };
            if let Some(t) = gfx::smooth_text_ex(text, f, rgb) {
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

        // Unified macOS GoldenGate 27 traffic lights (only close red is active)
        let tl_cfg = crate::traffic_lights::TrafficConfig {
            x0: 18.0,
            cy: 18.0,
            radius: 5.8,
            step: 20.0,
            ids: [ID_CLOSE, 0, 0],
            active: [true, false, false],
            dark,
            bgra: true,
        };
        crate::traffic_lights::draw_pixmap(&mut pm, ox, oy, s, st.hover, &mut spots, &tl_cfg);

        // App icon badge (Green check when up to date, Blue download when update available)
        let is_ok = phase == Phase::UpToDate;
        fill_rr(
            &mut pm, 24.0, 38.0, 48.0, 48.0, 13.0,
            if is_ok { (0x58, 0xD1, 0x30, 0xFF) } else { (0xFF, 0x84, 0x0A, 0xFF) },
        );
        let glyph_font = Font { face: gfx::ICONS, px: (22.0 * s).round() as i32, weight: 400 };
        if let Some(t) = gfx::text_ex(if is_ok { "\u{E73E}" } else { "\u{E896}" }, glyph_font, (255, 255, 255)) {
            gfx::blit_over(&mut pm, &t, ((ox + 48.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + 62.0) * s - t.height() as f32 / 2.0).round() as i32);
        }

        // Title & Subtitle
        if is_ok {
            draw_text(&mut pm, "Você está atualizado!", 17.5, 600, fg, 86.0, 40.0);
            let sub = format!("Golden Glass {version} é a versão mais recente");
            draw_text(&mut pm, &sub, 12.5, 400, muted, 86.0, 66.0);
        } else {
            draw_text(&mut pm, "Atualização do Golden Glass", 17.5, 600, fg, 86.0, 40.0);
            let sub = format!("Versão {version} disponível  ·  atual: {}", crate::update::CURRENT);
            draw_text(&mut pm, &sub, 12.5, 400, muted, 86.0, 66.0);
        }

        match phase {
            Phase::UpToDate => {
                draw_text(&mut pm, "Não há novas atualizações disponíveis no momento.", 13.0, 400, fg, 24.0, 108.0);
                draw_text(&mut pm, "Você será avisado automaticamente quando sair uma nova versão.", 12.0, 400, muted, 24.0, 130.0);
                let by = H_DIP - 54.0;
                let bh = 32.0;
                let bw = 120.0;
                let bx = W_DIP - 24.0 - bw;
                let hover = st.hover == Some(ID_CLOSE);
                fill_rr(&mut pm, bx, by, bw, bh, 10.0, if hover { (0xFF, 0x98, 0x30, 0xFF) } else { (0xFF, 0x84, 0x0A, 0xFF) });
                let f = Font { face: gfx::ui_face(), px: (12.5 * s).round() as i32, weight: 600 };
                let tw = gfx::smooth_text_width("OK", f) / s as f64;
                draw_text(&mut pm, "OK", 12.5, 600, (255, 255, 255), bx + (bw - tw as f32) / 2.0, by + 8.0);
                spots.push((ID_CLOSE, bx, by, bw, bh));
            }
            Phase::Prompt => {
                draw_text(&mut pm, "O aplicativo vai baixar a nova versão, validar a", 13.0, 400, fg, 24.0, 104.0);
                draw_text(&mut pm, "integridade SHA-256 e reiniciar automaticamente.", 13.0, 400, fg, 24.0, 124.0);

                let by = H_DIP - 54.0;
                let bh = 32.0;
                let draw_btn = |pm: &mut tiny_skia::PixmapMut<'_>, spots: &mut Vec<(u32, f32, f32, f32, f32)>, id: u32, x: f32, w: f32, label: &str, primary: bool, hover: bool| {
                    let bg = if primary {
                        if hover { (0xFF, 0x98, 0x30, 0xFF) } else { (0xFF, 0x84, 0x0A, 0xFF) }
                    } else if dark {
                        if hover { (255, 255, 255, 0x2E) } else { (255, 255, 255, 0x18) }
                    } else if hover {
                        (0, 0, 0, 0x1E)
                    } else {
                        (0, 0, 0, 0x0E)
                    };
                    fill_rr(pm, x, by, w, bh, 10.0, bg);
                    let f = Font { face: gfx::ui_face(), px: (12.5 * s).round() as i32, weight: 500 };
                    let tw = gfx::smooth_text_width(label, f) / s as f64;
                    let tx = x + (w - tw as f32) / 2.0;
                    draw_text(pm, label, 12.5, 500, if primary { (255, 255, 255) } else { fg }, tx, by + 8.0);
                    spots.push((id, x, by, w, bh));
                };

                draw_btn(&mut pm, &mut spots, ID_LATER, 24.0, 82.0, "Depois", false, st.hover == Some(ID_LATER));
                draw_btn(&mut pm, &mut spots, ID_RELEASE, 114.0, 104.0, "Ver release", false, st.hover == Some(ID_RELEASE));
                draw_btn(&mut pm, &mut spots, ID_INSTALL, 226.0, 150.0, "Atualizar agora", true, st.hover == Some(ID_INSTALL));
            }
            Phase::Downloading { done, total, stage } => {
                let (pct, status_text) = match stage {
                    "verify" => (100u32, "Validando integridade SHA-256…".to_string()),
                    "install" => (100u32, "Instalando atualização…".to_string()),
                    "done" => (100u32, "Concluído! Reiniciando…".to_string()),
                    _ => {
                        let p = if total > 0 { ((done as f64 / total as f64) * 100.0).clamp(0.0, 100.0).round() as u32 } else { 0 };
                        let mb_done = done as f64 / (1024.0 * 1024.0);
                        let mb_total = total as f64 / (1024.0 * 1024.0);
                        let txt = if total > 0 {
                            format!("Baixando atualização… ({mb_done:.1} MB / {mb_total:.1} MB)")
                        } else {
                            format!("Baixando atualização… ({mb_done:.1} MB)")
                        };
                        (p, txt)
                    }
                };

                // Big percentage readout
                let pct_str = format!("{pct}%");
                draw_text(&mut pm, &pct_str, 26.0, 700, fg, 24.0, 108.0);
                draw_text(&mut pm, &status_text, 12.5, 400, muted, 24.0, 180.0);

                // Sleek rounded progress bar track
                let bar_x = 24.0;
                let bar_y = 152.0;
                let bar_w = W_DIP - 48.0;
                let bar_h = 12.0;
                fill_rr(&mut pm, bar_x, bar_y, bar_w, bar_h, bar_h / 2.0, if dark { (255, 255, 255, 0x26) } else { (0, 0, 0, 0x16) });

                let fw = (bar_w * (pct as f32 / 100.0)).max(if pct > 0 { bar_h } else { 18.0 });
                fill_rr(&mut pm, bar_x, bar_y, fw.min(bar_w), bar_h, bar_h / 2.0, (0xFF, 0x84, 0x0A, 0xFF));
            }
            Phase::Error(ref err) => {
                draw_text(&mut pm, "Não foi possível concluir a atualização:", 13.0, 600, (0xFF, 0x6B, 0x6B), 24.0, 106.0);
                let short = if err.chars().count() > 62 { format!("{}…", err.chars().take(61).collect::<String>()) } else { err.clone() };
                draw_text(&mut pm, &short, 12.0, 400, muted, 24.0, 130.0);

                let by = H_DIP - 54.0;
                let bh = 32.0;
                fill_rr(&mut pm, 24.0, by, 92.0, bh, 10.0, if dark { (255, 255, 255, 0x1E) } else { (0, 0, 0, 0x10) });
                draw_text(&mut pm, "Fechar", 12.5, 600, fg, 48.0, by + 8.0);
                spots.push((ID_LATER, 24.0, by, 92.0, bh));

                fill_rr(&mut pm, W_DIP - 186.0, by, 162.0, bh, 10.0, (0xFF, 0x84, 0x0A, 0xFF));
                draw_text(&mut pm, "Abrir página da release", 12.0, 600, (255, 255, 255), W_DIP - 170.0, by + 8.0);
                spots.push((ID_RELEASE, W_DIP - 186.0, by, 162.0, bh));
            }
        }

        st.spots = spots;
        sf.present(st.hwnd, st.x, st.y);
    });
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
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
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = STATE.with(|s| {
                let g = s.borrow();
                let st = g.as_ref()?;
                let dx = x / st.dpi as f32 - MARGIN;
                let dy = y / st.dpi as f32 - MARGIN;
                st.spots.iter().find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh).map(|t| t.0)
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
                st.spots.iter().find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh).map(|t| t.0)
            });
            match hit {
                Some(ID_CLOSE) | Some(ID_LATER) => close_window(),
                Some(ID_RELEASE) => {
                    let url = STATE.with(|s| s.borrow().as_ref().map(|st| st.shared.lock().unwrap().url.clone()));
                    if let Some(u) = url {
                        shell::launch(&u);
                    }
                    close_window();
                }
                Some(ID_INSTALL) => start_download(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 == 0x1B {
                close_window();
            }
            LRESULT(0)
        }
        WM_UPD_PROGRESS => {
            render();
            LRESULT(0)
        }
        WM_UPD_DONE => {
            if let Some(res) = crate::update::take_install() {
                match res {
                    Ok(_) => close_window(),
                    Err((_, _, e)) => {
                        STATE.with(|s| {
                            if let Some(st) = s.borrow().as_ref() {
                                st.shared.lock().unwrap().phase = Phase::Error(e);
                            }
                        });
                        render();
                    }
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
