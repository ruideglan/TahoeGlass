//! Golden Glass Screenshot (Captura de Tela): macOS GoldenGate 27-inspired floating capture bar
//! (⌘+Shift+5 style) with Full Screen, Selected Area (rubber-band drag with live W×H readout),
//! Save PNG to Pictures\GoldenGlass, and Copy to Clipboard (CF_DIB).

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use tiny_skia::{Color, FillRule, Paint, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Area,
    Full,
    Active,
}

#[derive(Clone)]
struct Hit {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    action: Action,
}

#[derive(Clone, Copy)]
enum Action {
    Close,
    SetMode(Mode),
    ToggleCopy,
    Capture,
}

struct State {
    hwnd: HWND,
    dpi: f32,
    sx: i32,
    sy: i32,
    sw: u32,
    sh: u32,
    work: (i32, i32, u32, u32),
    mode: Mode,
    copy_clip: bool,
    dragging: bool,
    start: (f32, f32),
    cur: (f32, f32),
    sel: Option<(f32, f32, f32, f32)>,
    hits: Vec<Hit>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    static REGISTERED: RefCell<bool> = const { RefCell::new(false) };
}

fn c_rgb(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(b, g, r, a)
}

fn fill_rr(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color) {
    if let Some(p) = gfx::rrect(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(c);
        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_rr(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, width: f32, c: Color) {
    if let Some(p) = gfx::rrect(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        paint.set_color(c);
        let stroke = Stroke { width, ..Stroke::default() };
        pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_text(pm: &mut Pixmap, s: &str, f: Font, rgb: (u8, u8, u8), x: f32, y: f32) {
    if let Some(t) = gfx::smooth_text_ex(s, f, rgb) {
        let mut mut_pm = pm.as_mut();
        gfx::blit_over(&mut mut_pm, &t, x.round() as i32, y.round() as i32);
    }
}

fn shot_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let pic = home.join("Pictures").join("GoldenGlass");
    if fs::create_dir_all(&pic).is_ok() {
        return pic;
    }
    let dl = home.join("Downloads");
    let _ = fs::create_dir_all(&dl);
    dl
}

fn copy_pixmap_to_clipboard(pm: &Pixmap) -> bool {
    let w = pm.width() as i32;
    let h = pm.height() as i32;
    let header_sz = 40usize;
    let row_bytes = (w as usize) * 4;
    let img_sz = row_bytes * (h as usize);
    let total_sz = header_sz + img_sz;

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total_sz) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        let dst = std::slice::from_raw_parts_mut(ptr, total_sz);
        dst[..header_sz].fill(0);
        // BITMAPINFOHEADER
        dst[0..4].copy_from_slice(&(40u32).to_le_bytes());
        dst[4..8].copy_from_slice(&w.to_le_bytes());
        dst[8..12].copy_from_slice(&(-h).to_le_bytes()); // top-down DIB
        dst[12..14].copy_from_slice(&(1u16).to_le_bytes());
        dst[14..16].copy_from_slice(&(32u16).to_le_bytes());
        dst[header_sz..total_sz].copy_from_slice(pm.data());
        let _ = GlobalUnlock(hmem);
        const CF_DIB: u32 = 8;
        let ok = SetClipboardData(CF_DIB, windows::Win32::Foundation::HANDLE(hmem.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

fn norm_rect(a: (f32, f32), b: (f32, f32)) -> (f32, f32, f32, f32) {
    let x = a.0.min(b.0);
    let y = a.1.min(b.1);
    let w = (a.0 - b.0).abs();
    let h = (a.1 - b.1).abs();
    (x, y, w, h)
}

impl State {
    fn bar_rect(&self) -> (f32, f32, f32, f32) {
        let d = self.dpi;
        let bw = (588.0 * d).min(self.sw as f32 - 32.0 * d);
        let bh = 58.0 * d;
        let bx = (self.sw as f32 - bw) * 0.5;
        let by = self.sh as f32 - bh - 68.0 * d;
        (bx, by, bw, bh)
    }

    fn render(&mut self) {
        let pw = self.sw;
        let ph = self.sh;
        let d = self.dpi;
        let Some(mut pm) = Pixmap::new(pw, ph) else { return };
        self.hits.clear();

        // Dim overlay in Area mode so the user sees what is selected
        if self.mode == Mode::Area {
            pm.fill(c_rgb(0, 0, 0, 0x5A));
            if let Some((rx, ry, rw, rh)) = self.sel {
                if rw >= 2.0 && rh >= 2.0 {
                    // Punch out selected area using Source blend with transparent color
                    if let Some(p) = gfx::rrect(rx, ry, rw, rh, 2.0) {
                        let mut paint = Paint::default();
                        paint.set_color(Color::from_rgba8(0, 0, 0, 0));
                        paint.blend_mode = tiny_skia::BlendMode::Source;
                        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                    }
                    stroke_rr(&mut pm, rx, ry, rw, rh, 2.0, (2.0 * d).max(1.5), c_rgb(0x0A, 0x84, 0xFF, 0xFF));
                    let dim = format!("{} × {}", rw.round() as u32, rh.round() as u32);
                    let f_dim = Font { face: gfx::ui_face(), px: (12.0 * d).round() as i32, weight: 700 };
                    let bw = 78.0 * d;
                    let bh = 24.0 * d;
                    let lx = (rx + rw - bw).max(8.0);
                    let ly = if ry > bh + 10.0 { ry - bh - 6.0 } else { ry + 6.0 };
                    fill_rr(&mut pm, lx, ly, bw, bh, 6.0 * d, c_rgb(0x16, 0x18, 0x1E, 0xE6));
                    draw_text(&mut pm, &dim, f_dim, (255, 255, 255), lx + 10.0 * d, ly + 4.0 * d);
                }
            } else {
                let f_hint = Font { face: gfx::ui_face(), px: (14.0 * d).round() as i32, weight: 600 };
                let hw = 310.0 * d;
                let hh = 34.0 * d;
                let hx = (pw as f32 - hw) * 0.5;
                let hy = 34.0 * d;
                fill_rr(&mut pm, hx, hy, hw, hh, 17.0 * d, c_rgb(0x16, 0x18, 0x1E, 0xDE));
                draw_text(&mut pm, "Arraste para selecionar · Esc cancela", f_hint, (255, 255, 255), hx + 20.0 * d, hy + 8.0 * d);
            }
        } else if self.mode == Mode::Active {
            // Dim menu bar and Dock areas outside the active work area
            pm.fill(c_rgb(0, 0, 0, 0x52));
            let wx = (self.work.0 - self.sx) as f32;
            let wy = (self.work.1 - self.sy) as f32;
            let ww = self.work.2 as f32;
            let wh = self.work.3 as f32;
            if let Some(p) = gfx::rrect(wx, wy, ww, wh, 2.0) {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(0, 0, 0, 0));
                paint.blend_mode = tiny_skia::BlendMode::Source;
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
            stroke_rr(&mut pm, wx + 1.0, wy + 1.0, (ww - 2.0).max(1.0), (wh - 2.0).max(1.0), 4.0, (3.0 * d).max(2.0), c_rgb(0x0A, 0x84, 0xFF, 0xDD));
        } else {
            // Subtle border indicating full screen (including menu bar and Dock)
            pm.fill(c_rgb(0, 0, 0, 0x20));
            stroke_rr(&mut pm, 4.0, 4.0, pw as f32 - 8.0, ph as f32 - 8.0, 8.0, (4.0 * d).max(2.0), c_rgb(0x0A, 0x84, 0xFF, 0xCC));
        }

        // Floating macOS GoldenGate 27 bottom pill bar
        let (bx, by, bw, bh) = self.bar_rect();
        fill_rr(&mut pm, bx, by, bw, bh, 18.0 * d, c_rgb(0x1C, 0x1E, 0x24, 0xEE));
        stroke_rr(&mut pm, bx, by, bw, bh, 18.0 * d, (1.2 * d).max(1.0), c_rgb(0xFF, 0xFF, 0xFF, 0x2E));

        let f_btn = Font { face: gfx::ui_face(), px: (12.0 * d).round() as i32, weight: 600 };
        let f_big = Font { face: gfx::ui_face(), px: (13.0 * d).round() as i32, weight: 700 };

        // Close button (×)
        let cx = bx + 12.0 * d;
        let cy = by + 13.0 * d;
        let cw = 32.0 * d;
        let ch = 32.0 * d;
        fill_rr(&mut pm, cx, cy, cw, ch, 16.0 * d, c_rgb(0xFF, 0xFF, 0xFF, 0x18));
        draw_text(&mut pm, "×", Font { face: gfx::ui_face(), px: (18.0 * d).round() as i32, weight: 600 }, (235, 238, 245), cx + 10.0 * d, cy + 3.0 * d);
        self.hits.push(Hit { x: cx, y: cy, w: cw, h: ch, action: Action::Close });

        // Mode: Tela inteira (tudo, incluindo menu e dock)
        let mut ox = cx + cw + 10.0 * d;
        let mw1 = 96.0 * d;
        let active_bg = c_rgb(0x0A, 0x84, 0xFF, 0xFF);
        let idle_bg = c_rgb(0xFF, 0xFF, 0xFF, 0x12);
        fill_rr(&mut pm, ox, by + 11.0 * d, mw1, 36.0 * d, 10.0 * d, if self.mode == Mode::Full { active_bg } else { idle_bg });
        draw_text(&mut pm, "Tela Inteira", f_btn, (255, 255, 255), ox + 14.0 * d, by + 21.0 * d);
        self.hits.push(Hit { x: ox, y: by + 11.0 * d, w: mw1, h: 36.0 * d, action: Action::SetMode(Mode::Full) });

        // Mode: Tela ativa (sem menu e dock)
        ox += mw1 + 6.0 * d;
        let mw_act = 88.0 * d;
        fill_rr(&mut pm, ox, by + 11.0 * d, mw_act, 36.0 * d, 10.0 * d, if self.mode == Mode::Active { active_bg } else { idle_bg });
        draw_text(&mut pm, "Tela Ativa", f_btn, (255, 255, 255), ox + 14.0 * d, by + 21.0 * d);
        self.hits.push(Hit { x: ox, y: by + 11.0 * d, w: mw_act, h: 36.0 * d, action: Action::SetMode(Mode::Active) });

        // Mode: Área
        ox += mw_act + 6.0 * d;
        let mw2 = 104.0 * d;
        fill_rr(&mut pm, ox, by + 11.0 * d, mw2, 36.0 * d, 10.0 * d, if self.mode == Mode::Area { active_bg } else { idle_bg });
        draw_text(&mut pm, "Área Selecion.", f_btn, (255, 255, 255), ox + 9.0 * d, by + 21.0 * d);
        self.hits.push(Hit { x: ox, y: by + 11.0 * d, w: mw2, h: 36.0 * d, action: Action::SetMode(Mode::Area) });

        // Toggle: Copiar
        ox += mw2 + 8.0 * d;
        let mw3 = 96.0 * d;
        let cp_bg = if self.copy_clip { c_rgb(0x30, 0xD1, 0x58, 0x45) } else { idle_bg };
        fill_rr(&mut pm, ox, by + 11.0 * d, mw3, 36.0 * d, 10.0 * d, cp_bg);
        draw_text(
            &mut pm,
            if self.copy_clip { "✓ Copiar" } else { "Só Salvar" },
            f_btn,
            if self.copy_clip { (0x72, 0xF5, 0x93) } else { (220, 224, 232) },
            ox + 16.0 * d,
            by + 21.0 * d,
        );
        self.hits.push(Hit { x: ox, y: by + 11.0 * d, w: mw3, h: 36.0 * d, action: Action::ToggleCopy });

        // Capture button
        let cap_w = (bx + bw - 12.0 * d) - (ox + mw3 + 12.0 * d);
        let cap_x = ox + mw3 + 12.0 * d;
        fill_rr(&mut pm, cap_x, by + 10.0 * d, cap_w.max(78.0 * d), 38.0 * d, 11.0 * d, c_rgb(0x0A, 0x84, 0xFF, 0xFF));
        draw_text(&mut pm, "Capturar", f_big, (255, 255, 255), cap_x + (cap_w.max(78.0 * d) - 56.0 * d) * 0.5, by + 20.0 * d);
        self.hits.push(Hit { x: cap_x, y: by + 10.0 * d, w: cap_w.max(78.0 * d), h: 38.0 * d, action: Action::Capture });

        if let Some(mut sf) = Surface::new(pw, ph) {
            sf.bytes().copy_from_slice(pm.data());
            sf.present(self.hwnd, self.sx, self.sy);
        }
    }

    fn execute_capture(&self) {
        let (rx, ry, rw, rh) = match self.mode {
            Mode::Full => (self.sx, self.sy, self.sw, self.sh),
            Mode::Active => self.work,
            Mode::Area => match self.sel {
                Some((x, y, w, h)) if w >= 4.0 && h >= 4.0 => {
                    (self.sx + x.round() as i32, self.sy + y.round() as i32, w.round() as u32, h.round() as u32)
                }
                _ => (self.sx, self.sy, self.sw, self.sh),
            },
        };
        let copy = self.copy_clip;
        let hwnd = self.hwnd;

        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
            let _ = DestroyWindow(hwnd);
        }

        // Brief pause so the overlay disappears cleanly before BitBlt
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(120));
            if let Some(pm) = gfx::capture_screen(rx, ry, rw, rh) {
                let st = unsafe { GetLocalTime() };
                let name = format!(
                    "GoldenGlass_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}.png",
                    st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
                );
                let path = shot_dir().join(&name);
                let path_s = path.to_string_lossy().to_string();
                let _ = gfx::save_png(&path_s, pm.width(), pm.height(), pm.data());
                if copy {
                    let _ = copy_pixmap_to_clipboard(&pm);
                }
                unsafe {
                    let _ = MessageBeep(MB_OK);
                }
                crate::shell::launch(&shot_dir().to_string_lossy());
            }
        });
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let x = (lp.0 as i32 & 0xFFFF) as i16 as f32;
            let y = ((lp.0 as i32 >> 16) & 0xFFFF) as i16 as f32;
            let mut do_capture = false;
            let mut do_close = false;
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    for h in st.hits.iter().rev() {
                        if x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h {
                            match h.action {
                                Action::Close => do_close = true,
                                Action::SetMode(m) => {
                                    st.mode = m;
                                    if m != Mode::Area {
                                        st.sel = None;
                                    }
                                    st.render();
                                }
                                Action::ToggleCopy => {
                                    st.copy_clip = !st.copy_clip;
                                    st.render();
                                }
                                Action::Capture => do_capture = true,
                            }
                            return;
                        }
                    }
                    if st.mode == Mode::Area {
                        st.dragging = true;
                        st.start = (x, y);
                        st.cur = (x, y);
                        st.sel = Some((x, y, 0.0, 0.0));
                        let _ = SetCapture(hwnd);
                        st.render();
                    }
                }
            });
            if do_close {
                let _ = DestroyWindow(hwnd);
            } else if do_capture {
                if let Some(st) = STATE.with(|cell| cell.borrow_mut().take()) {
                    st.execute_capture();
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lp.0 as i32 & 0xFFFF) as i16 as f32;
            let y = ((lp.0 as i32 >> 16) & 0xFFFF) as i16 as f32;
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.dragging {
                        st.cur = (x, y);
                        st.sel = Some(norm_rect(st.start, st.cur));
                        st.render();
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut auto_cap = false;
            STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if st.dragging {
                        st.dragging = false;
                        let _ = ReleaseCapture();
                        if let Some((_, _, w, h)) = st.sel {
                            if w >= 12.0 && h >= 12.0 {
                                auto_cap = true;
                            }
                        }
                        st.render();
                    }
                }
            });
            if auto_cap {
                if let Some(st) = STATE.with(|cell| cell.borrow_mut().take()) {
                    st.execute_capture();
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u32;
            if vk == 0x1B {
                // Esc
                let _ = DestroyWindow(hwnd);
            } else if vk == 0x0D || vk == 0x20 {
                // Enter or Space
                if let Some(st) = STATE.with(|cell| cell.borrow_mut().take()) {
                    st.execute_capture();
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            STATE.with(|cell| *cell.borrow_mut() = None);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn open() {
    let existing = STATE.with(|cell| cell.borrow().as_ref().map(|s| s.hwnd));
    if let Some(h) = existing {
        unsafe {
            if IsWindow(h).as_bool() {
                let _ = SetForegroundWindow(h);
                let _ = SetFocus(h);
                return;
            }
        }
    }

    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        REGISTERED.with(|r| {
            if !*r.borrow() {
                let wc = WNDCLASSW {
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(wndproc),
                    hInstance: hinst.into(),
                    lpszClassName: w!("GoldenGlassScreenshot"),
                    hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
                    ..Default::default()
                };
                RegisterClassW(&wc);
                *r.borrow_mut() = true;
            }
        });

        let (r, dpi_f64) = crate::display::cursor_monitor_rect();
        let (wr, _) = crate::display::cursor_work_area();
        let dpi = dpi_f64 as f32;
        let (sx, sy, sw, sh) = (r.left, r.top, (r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32);
        let work = (wr.left, wr.top, (wr.right - wr.left).max(1) as u32, (wr.bottom - wr.top).max(1) as u32);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("GoldenGlassScreenshot"),
            w!("Captura de Tela — Golden Glass"),
            WS_POPUP | WS_VISIBLE,
            sx,
            sy,
            sw as i32,
            sh as i32,
            HWND::default(),
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let mut st = State {
            hwnd,
            dpi,
            sx,
            sy,
            sw,
            sh,
            work,
            mode: Mode::Area,
            copy_clip: true,
            dragging: false,
            start: (0.0, 0.0),
            cur: (0.0, 0.0),
            sel: None,
            hits: Vec::new(),
        };
        st.render();
        STATE.with(|cell| *cell.borrow_mut() = Some(st));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
    }
}
