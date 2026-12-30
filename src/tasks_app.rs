//! Golden Glass Tarefas: a native macOS GoldenGate 27-inspired Reminders/Tasks app built with Win32 + tiny-skia.
//! Persists tasks to %APPDATA%\MacDock\tasks.json.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

const DEFAULT_W: f32 = 800.0;
const DEFAULT_H: f32 = 560.0;
const SIDE_W: f32 = 240.0;
const TOP_H: f32 = 50.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Today,
    All,
    Flagged,
    Done,
}

#[derive(Clone)]
struct Task {
    id: u64,
    title: String,
    done: bool,
    flagged: bool,
    today: bool,
    created_ts: u64,
}

struct Hit {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    action: Action,
}

#[derive(Clone)]
enum Action {
    Close,
    Minimize,
    SetFilter(Filter),
    ToggleDone(u64),
    ToggleFlag(u64),
    DeleteTask(u64),
    FocusNew,
    AddTask,
}

struct App {
    hwnd: HWND,
    dpi: f32,
    dark: bool,
    w: f32,
    h: f32,
    tasks: Vec<Task>,
    filter: Filter,
    input: String,
    typing: bool,
    scroll: f32,
    hits: Vec<Hit>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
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

fn draw_text_clip(pm: &mut Pixmap, s: &str, f: Font, rgb: (u8, u8, u8), x: f32, y: f32, max_w: f32) {
    if max_w <= 6.0 || s.is_empty() {
        return;
    }
    let mut out = s.to_string();
    while !out.is_empty() {
        if let Some(t) = gfx::smooth_text_ex(&out, f, rgb) {
            if t.width() as f32 <= max_w {
                let mut mut_pm = pm.as_mut();
                gfx::blit_over(&mut mut_pm, &t, x.round() as i32, y.round() as i32);
                return;
            }
        }
        out.pop();
    }
}

fn now_ts() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn tasks_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("MacDock");
    let _ = fs::create_dir_all(&dir);
    dir.join("tasks.json")
}

fn load_tasks() -> Vec<Task> {
    if let Ok(raw) = fs::read_to_string(tasks_path()) {
        if let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&raw) {
            let mut out = Vec::new();
            for v in arr {
                out.push(Task {
                    id: v.get("id").and_then(|x| x.as_u64()).unwrap_or_else(now_ts),
                    title: v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    done: v.get("done").and_then(|x| x.as_bool()).unwrap_or(false),
                    flagged: v.get("flagged").and_then(|x| x.as_bool()).unwrap_or(false),
                    today: v.get("today").and_then(|x| x.as_bool()).unwrap_or(true),
                    created_ts: v.get("created_ts").and_then(|x| x.as_u64()).unwrap_or(0),
                });
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    vec![
        Task { id: now_ts(), title: "Organizar atalhos da Dock".into(), done: false, flagged: true, today: true, created_ts: now_ts() },
        Task { id: now_ts() + 1, title: "Testar nova captura de tela".into(), done: false, flagged: false, today: true, created_ts: now_ts() },
    ]
}

fn save_tasks(tasks: &[Task]) {
    let arr: Vec<serde_json::Value> = tasks
        .iter()
        .map(|t| {
            serde_json::json!({
                "id": t.id,
                "title": t.title,
                "done": t.done,
                "flagged": t.flagged,
                "today": t.today,
                "created_ts": t.created_ts,
            })
        })
        .collect();
    if let Ok(s) = serde_json::to_string_pretty(&arr) {
        let _ = fs::write(tasks_path(), s);
    }
}

impl App {
    fn filtered_indices(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, t)| match self.filter {
                Filter::Today => !t.done && t.today,
                Filter::All => !t.done,
                Filter::Flagged => !t.done && t.flagged,
                Filter::Done => t.done,
            })
            .map(|(i, _)| i)
            .collect();
        out.sort_by(|&a, &b| self.tasks[b].flagged.cmp(&self.tasks[a].flagged).then(self.tasks[b].created_ts.cmp(&self.tasks[a].created_ts)));
        out
    }

    fn count_for(&self, f: Filter) -> usize {
        self.tasks
            .iter()
            .filter(|t| match f {
                Filter::Today => !t.done && t.today,
                Filter::All => !t.done,
                Filter::Flagged => !t.done && t.flagged,
                Filter::Done => t.done,
            })
            .count()
    }

    fn render(&mut self) {
        let d = self.dpi;
        let pw = (self.w * d).round().max(1.0) as u32;
        let ph = (self.h * d).round().max(1.0) as u32;
        let Some(mut pm) = Pixmap::new(pw, ph) else { return };
        self.hits.clear();

        let dark = self.dark;
        let bg_main = if dark { c_rgb(0x1B, 0x1C, 0x22, 0xFF) } else { c_rgb(0xFF, 0xFF, 0xFF, 0xFF) };
        let bg_side = if dark { c_rgb(0x23, 0x24, 0x2B, 0xFF) } else { c_rgb(0xF3, 0xF4, 0xF7, 0xFF) };
        let sep = if dark { c_rgb(0xFF, 0xFF, 0xFF, 0x18) } else { c_rgb(0x00, 0x00, 0x00, 0x12) };
        let fg = if dark { (0xF5, 0xF5, 0xF7) } else { (0x1D, 0x1D, 0x1F) };
        let fg_mut = if dark { (0xA0, 0xA4, 0xB2) } else { (0x6E, 0x72, 0x7E) };
        let sw = SIDE_W * d;
        let th = TOP_H * d;

        let accent_rgb = match self.filter {
            Filter::Today => (0x0A, 0x84, 0xFF),
            Filter::All => (0x63, 0x63, 0x66),
            Filter::Flagged => (0xFF, 0x9F, 0x0A),
            Filter::Done => (0x30, 0xD1, 0x58),
        };
        let accent = c_rgb(accent_rgb.0, accent_rgb.1, accent_rgb.2, 0xFF);

        pm.fill(bg_main);
        fill_rr(&mut pm, 0.0, 0.0, sw, ph as f32, 0.0, bg_side);
        fill_rr(&mut pm, sw, 0.0, (1.0 * d).max(1.0), ph as f32, 0.0, sep);

        // Traffic lights
        let lx = 18.0 * d;
        let ly = th * 0.5;
        for (i, col) in [
            (c_rgb(0xFF, 0x5F, 0x57, 0xFF), Action::Close),
            (c_rgb(0xFE, 0xBC, 0x2E, 0xFF), Action::Minimize),
            (c_rgb(0x28, 0xC8, 0x40, 0xFF), Action::FocusNew),
        ]
        .into_iter()
        .enumerate()
        {
            let cx = lx + i as f32 * 20.0 * d;
            fill_rr(&mut pm, cx - 6.0 * d, ly - 6.0 * d, 12.0 * d, 12.0 * d, 6.0 * d, col.0);
            if i < 2 {
                self.hits.push(Hit { x: cx - 8.0 * d, y: ly - 8.0 * d, w: 16.0 * d, h: 16.0 * d, action: col.1 });
            }
        }

        let f_hdr = Font { face: gfx::ui_face(), px: (14.0 * d).round() as i32, weight: 700 };
        draw_text(&mut pm, "Tarefas", f_hdr, fg, 86.0 * d, (th - 18.0 * d) * 0.5);

        // 2x2 Smart List cards in sidebar
        let cards = [
            (Filter::Today, "Hoje", (0x0A, 0x84, 0xFF)),
            (Filter::All, "Todas", (0x63, 0x63, 0x66)),
            (Filter::Flagged, "Sinalizadas", (0xFF, 0x9F, 0x0A)),
            (Filter::Done, "Concluídas", (0x30, 0xD1, 0x58)),
        ];
        let gap = 10.0 * d;
        let cw = (sw - 28.0 * d - gap) * 0.5;
        let ch = 66.0 * d;
        let f_cnt = Font { face: gfx::ui_face(), px: (20.0 * d).round() as i32, weight: 700 };
        let f_lbl = Font { face: gfx::ui_face(), px: (11.5 * d).round() as i32, weight: 600 };

        for (i, (flt, lbl, col)) in cards.iter().enumerate() {
            let cx = 14.0 * d + (i % 2) as f32 * (cw + gap);
            let cy = th + 10.0 * d + (i / 2) as f32 * (ch + gap);
            let active = self.filter == *flt;
            let bg_c = if active {
                c_rgb(col.0, col.1, col.2, 0xFF)
            } else if dark {
                c_rgb(0x2F, 0x31, 0x39, 0xFF)
            } else {
                c_rgb(0xFF, 0xFF, 0xFF, 0xFF)
            };
            fill_rr(&mut pm, cx, cy, cw, ch, 12.0 * d, bg_c);
            let t_fg = if active { (255, 255, 255) } else { fg };
            let s_fg = if active { (240, 244, 252) } else { fg_mut };
            // Colored dot badge
            let dot_c = if active { c_rgb(0xFF, 0xFF, 0xFF, 0x3A) } else { c_rgb(col.0, col.1, col.2, 0xFF) };
            fill_rr(&mut pm, cx + 10.0 * d, cy + 10.0 * d, 22.0 * d, 22.0 * d, 11.0 * d, dot_c);
            draw_text(&mut pm, &self.count_for(*flt).to_string(), f_cnt, t_fg, cx + cw - 24.0 * d, cy + 8.0 * d);
            draw_text(&mut pm, lbl, f_lbl, s_fg, cx + 10.0 * d, cy + 40.0 * d);
            self.hits.push(Hit { x: cx, y: cy, w: cw, h: ch, action: Action::SetFilter(*flt) });
        }

        // Right header
        let title = match self.filter {
            Filter::Today => "Hoje",
            Filter::All => "Todas",
            Filter::Flagged => "Sinalizadas",
            Filter::Done => "Concluídas",
        };
        let rx = sw + 24.0 * d;
        let rw = pw as f32 - sw - 48.0 * d;
        let f_big = Font { face: gfx::ui_face(), px: (26.0 * d).round() as i32, weight: 700 };
        draw_text(&mut pm, title, f_big, accent_rgb, rx, 20.0 * d);

        // Add new task input bar
        let iy = 64.0 * d;
        let ih = 38.0 * d;
        let ibg = if dark { c_rgb(0x25, 0x27, 0x2E, 0xFF) } else { c_rgb(0xF5, 0xF6, 0xF9, 0xFF) };
        fill_rr(&mut pm, rx, iy, rw, ih, 10.0 * d, ibg);
        stroke_rr(&mut pm, rx, iy, rw, ih, 10.0 * d, if self.typing { 1.6 * d } else { 1.0 * d }, if self.typing { accent } else { sep });
        let f_in = Font { face: gfx::ui_face(), px: (13.0 * d).round() as i32, weight: 400 };
        let show_in = if self.input.is_empty() && !self.typing {
            "+ Nova tarefa… (Enter para adicionar)".to_string()
        } else if self.typing {
            format!("{}|", self.input)
        } else {
            self.input.clone()
        };
        let icol = if self.input.is_empty() && !self.typing { fg_mut } else { fg };
        draw_text_clip(&mut pm, &show_in, f_in, icol, rx + 12.0 * d, iy + 10.0 * d, rw - 92.0 * d);
        self.hits.push(Hit { x: rx, y: iy, w: rw - 76.0 * d, h: ih, action: Action::FocusNew });

        // Add button
        let abx = rx + rw - 70.0 * d;
        fill_rr(&mut pm, abx, iy + 5.0 * d, 64.0 * d, ih - 10.0 * d, 7.0 * d, accent);
        draw_text(&mut pm, "Adicionar", Font { face: gfx::ui_face(), px: (11.0 * d).round() as i32, weight: 700 }, (255, 255, 255), abx + 7.0 * d, iy + 11.0 * d);
        self.hits.push(Hit { x: abx, y: iy + 5.0 * d, w: 64.0 * d, h: ih - 10.0 * d, action: Action::AddTask });

        // Task list
        let idxs = self.filtered_indices();
        let mut ty = iy + ih + 14.0 * d - self.scroll * d;
        let row_h = 46.0 * d;
        let f_row = Font { face: gfx::ui_face(), px: (13.5 * d).round() as i32, weight: 500 };

        if idxs.is_empty() {
            draw_text(&mut pm, "Nenhuma tarefa nesta lista.", f_in, fg_mut, rx + 6.0 * d, ty + 12.0 * d);
        }

        for idx in idxs {
            let t = &self.tasks[idx];
            if ty + row_h >= iy + ih && ty <= ph as f32 {
                // Circular checkbox
                let cx = rx + 11.0 * d;
                let cy = ty + row_h * 0.5;
                if let Some(p) = PathBuilder::from_circle(cx, cy, 9.0 * d) {
                    let mut paint = Paint::default();
                    paint.anti_alias = true;
                    if t.done {
                        paint.set_color(c_rgb(0x30, 0xD1, 0x58, 0xFF));
                        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                    } else {
                        paint.set_color(accent);
                        let stroke = Stroke { width: 1.8 * d, ..Stroke::default() };
                        pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
                    }
                }
                self.hits.push(Hit { x: rx, y: ty, w: 28.0 * d, h: row_h, action: Action::ToggleDone(t.id) });

                let col_txt = if t.done { fg_mut } else { fg };
                draw_text_clip(&mut pm, &t.title, f_row, col_txt, rx + 32.0 * d, ty + 13.0 * d, rw - 96.0 * d);
                self.hits.push(Hit { x: rx + 28.0 * d, y: ty, w: rw - 88.0 * d, h: row_h, action: Action::ToggleDone(t.id) });

                // Flag toggle
                let fx = rx + rw - 54.0 * d;
                let flag_col = if t.flagged { (0xFF, 0x9F, 0x0A) } else { fg_mut };
                draw_text(&mut pm, "⚑", Font { face: gfx::ui_face(), px: (14.0 * d).round() as i32, weight: 700 }, flag_col, fx, ty + 13.0 * d);
                self.hits.push(Hit { x: fx - 6.0 * d, y: ty, w: 26.0 * d, h: row_h, action: Action::ToggleFlag(t.id) });

                // Delete button
                let dx = rx + rw - 24.0 * d;
                draw_text(&mut pm, "×", Font { face: gfx::ui_face(), px: (16.0 * d).round() as i32, weight: 600 }, (0xFF, 0x45, 0x3A), dx, ty + 12.0 * d);
                self.hits.push(Hit { x: dx - 6.0 * d, y: ty, w: 26.0 * d, h: row_h, action: Action::DeleteTask(t.id) });

                fill_rr(&mut pm, rx + 32.0 * d, ty + row_h - 1.0, rw - 32.0 * d, (1.0 * d).max(1.0), 0.0, sep);
            }
            ty += row_h;
        }

        if let Some(mut sf) = Surface::new(pw, ph) {
            sf.bytes().copy_from_slice(pm.data());
            let mut wr = windows::Win32::Foundation::RECT::default();
            unsafe {
                let _ = GetWindowRect(self.hwnd, &mut wr);
                sf.present(self.hwnd, wr.left, wr.top);
            }
        }
    }

    fn add_task(&mut self) {
        let txt = self.input.trim().to_string();
        if txt.is_empty() {
            return;
        }
        let id = now_ts().wrapping_mul(10) + (self.tasks.len() as u64);
        self.tasks.insert(
            0,
            Task {
                id,
                title: txt,
                done: false,
                flagged: self.filter == Filter::Flagged,
                today: true,
                created_ts: now_ts(),
            },
        );
        self.input.clear();
        if self.filter == Filter::Done {
            self.filter = Filter::Today;
        }
        save_tasks(&self.tasks);
    }

    fn handle_click(&mut self, x: f32, y: f32) {
        let mut matched = None;
        for h in self.hits.iter().rev() {
            if x >= h.x && x <= h.x + h.w && y >= h.y && y <= h.y + h.h {
                matched = Some(h.action.clone());
                break;
            }
        }
        let Some(act) = matched else {
            if y < TOP_H * self.dpi {
                unsafe {
                    let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                    SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
                }
            }
            return;
        };
        match act {
            Action::Close => unsafe {
                let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            },
            Action::Minimize => unsafe {
                let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
            },
            Action::SetFilter(f) => {
                self.filter = f;
                self.scroll = 0.0;
                self.render();
            }
            Action::ToggleDone(id) => {
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                    t.done = !t.done;
                    save_tasks(&self.tasks);
                    self.render();
                }
            }
            Action::ToggleFlag(id) => {
                if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
                    t.flagged = !t.flagged;
                    save_tasks(&self.tasks);
                    self.render();
                }
            }
            Action::DeleteTask(id) => {
                self.tasks.retain(|t| t.id != id);
                save_tasks(&self.tasks);
                self.render();
            }
            Action::FocusNew => {
                self.typing = true;
                self.render();
            }
            Action::AddTask => {
                self.add_task();
                self.render();
            }
        }
    }

    fn handle_char(&mut self, ch: char) {
        if ch == '\x1b' {
            if !self.input.is_empty() {
                self.input.clear();
                self.render();
            } else {
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            return;
        }
        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16) & 0x8000 != 0 };
        if ctrl {
            return;
        }
        self.typing = true;
        if ch == '\x08' {
            self.input.pop();
        } else if ch == '\r' || ch == '\n' {
            self.add_task();
        } else if !ch.is_control() {
            self.input.push(ch);
        }
        self.render();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONDOWN => {
            let x = (lp.0 as i32 & 0xFFFF) as i16 as f32;
            let y = ((lp.0 as i32 >> 16) & 0xFFFF) as i16 as f32;
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.handle_click(x, y);
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32) {
                APP.with(|cell| {
                    if let Some(app) = cell.borrow_mut().as_mut() {
                        app.handle_char(ch);
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) as i16) as f32 / 120.0;
            APP.with(|cell| {
                if let Some(app) = cell.borrow_mut().as_mut() {
                    app.scroll = (app.scroll - delta * 36.0).max(0.0);
                    app.render();
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            APP.with(|cell| {
                if let Some(app) = cell.borrow().as_ref() {
                    save_tasks(&app.tasks);
                }
                *cell.borrow_mut() = None;
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn open(_owner: HWND) {
    let existing = APP.with(|cell| cell.borrow().as_ref().map(|a| a.hwnd));
    if let Some(h) = existing {
        unsafe {
            if IsWindow(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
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
                    lpszClassName: w!("GoldenGlassTasks"),
                    hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                    ..Default::default()
                };
                RegisterClassW(&wc);
                *r.borrow_mut() = true;
            }
        });

        let (r, dpi_f64) = crate::display::cursor_work_area();
        let dpi = dpi_f64 as f32;
        let pw = (DEFAULT_W * dpi).round() as i32;
        let ph = (DEFAULT_H * dpi).round() as i32;
        let (x, y) = (r.left + (r.right - r.left - pw) / 2, r.top + (r.bottom - r.top - ph) / 2);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED,
            w!("GoldenGlassTasks"),
            w!("Tarefas — Golden Glass"),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            pw,
            ph,
            HWND::default(),
            None,
            hinst,
            None,
        ) else {
            return;
        };

        let dark = crate::config::Config::load().is_dark(crate::sysctl::dark());
        let mut app = App {
            hwnd,
            dpi,
            dark,
            w: DEFAULT_W,
            h: DEFAULT_H,
            tasks: load_tasks(),
            filter: Filter::Today,
            input: String::new(),
            typing: true,
            scroll: 0.0,
            hits: Vec::new(),
        };
        app.render();
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
    }
}
