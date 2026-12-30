//! Golden Glass Notas: a native macOS GoldenGate 27-inspired Notes app built with Win32 + tiny-skia.
//! Persists notes to %APPDATA%\MacDock\notes.json.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tiny_skia::{Color, FillRule, Paint, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

const DEFAULT_W: f32 = 820.0;
const DEFAULT_H: f32 = 560.0;
const SIDE_W: f32 = 240.0;
const TOP_H: f32 = 50.0;

#[derive(Clone)]
struct Note {
    id: u64,
    title: String,
    body: String,
    pinned: bool,
    on_widget: bool,
    color: String,
    updated_label: String,
    updated_ts: u64,
}

#[derive(Clone)]
pub struct WidgetNote {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub color: String,
    pub on_widget: bool,
}

const STICKY_COLORS: [&str; 5] = ["yellow", "orange", "cyan", "green", "pink"];

/// Returns `(header_rgb, body_rgb)` matching the pastel sticky-note look.
pub fn sticky_palette(color: &str) -> ((u8, u8, u8), (u8, u8, u8)) {
    match color {
        "orange" => ((0xFF, 0xB3, 0x47), (0xFF, 0xD2, 0x8F)),
        "cyan" => ((0x22, 0xE5, 0xE5), (0xA6, 0xF5, 0xF5)),
        "green" => ((0x4D, 0xF5, 0x5E), (0xB2, 0xFB, 0xB6)),
        "pink" => ((0xFF, 0x85, 0xB8), (0xFF, 0xC6, 0xDD)),
        _ => ((0xFF, 0xE6, 0x00), (0xFF, 0xF7, 0x99)),
    }
}

fn next_color(cur: &str) -> &'static str {
    let idx = STICKY_COLORS.iter().position(|&c| c == cur).unwrap_or(0);
    STICKY_COLORS[(idx + 1) % STICKY_COLORS.len()]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    None,
    Search,
    Title,
    Body,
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
    NewNote,
    DeleteNote,
    TogglePin,
    ToggleWidget,
    CycleColor,
    SelectNote(u64),
    FocusSearch,
    ClearSearch,
    FocusTitle,
    FocusBody,
}

struct App {
    hwnd: HWND,
    dpi: f32,
    dark: bool,
    w: f32,
    h: f32,
    notes: Vec<Note>,
    selected_id: Option<u64>,
    search: String,
    focus: Focus,
    scroll: f32,
    hits: Vec<Hit>,
    hover_idx: Option<usize>,
    dirty: bool,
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

fn now_label() -> String {
    let st = unsafe { GetLocalTime() };
    format!("{:02}/{:02} {:02}:{:02}", st.wDay, st.wMonth, st.wHour, st.wMinute)
}

fn notes_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("MacDock");
    let _ = fs::create_dir_all(&dir);
    dir.join("notes.json")
}

fn load_notes() -> Vec<Note> {
    let path = notes_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&raw) {
            let mut out = Vec::new();
            for v in arr {
                let id = v.get("id").and_then(|x| x.as_u64()).unwrap_or_else(now_ts);
                let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let body = v.get("body").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let pinned = v.get("pinned").and_then(|x| x.as_bool()).unwrap_or(false);
                let on_widget = v.get("on_widget").and_then(|x| x.as_bool()).unwrap_or(false);
                let color = v.get("color").and_then(|x| x.as_str()).unwrap_or("yellow").to_string();
                let updated_label = v.get("updated_label").and_then(|x| x.as_str()).unwrap_or("").to_string();
                let updated_ts = v.get("updated_ts").and_then(|x| x.as_u64()).unwrap_or(0);
                out.push(Note { id, title, body, pinned, on_widget, color, updated_label, updated_ts });
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    vec![Note {
        id: now_ts(),
        title: "Bem-vindo ao Notas".into(),
        body: "Use este app nativo do Golden Glass para anotações rápidas.\n\n• Clique em + Nova para criar uma nota\n• Ative 'Widget' no topo para fixar na área de trabalho\n• Suas notas são salvas automaticamente.".into(),
        pinned: true,
        on_widget: true,
        color: "yellow".into(),
        updated_label: now_label(),
        updated_ts: now_ts(),
    }]
}

fn save_notes(notes: &[Note]) {
    let arr: Vec<serde_json::Value> = notes
        .iter()
        .map(|n| {
            serde_json::json!({
                "id": n.id,
                "title": n.title,
                "body": n.body,
                "pinned": n.pinned,
                "on_widget": n.on_widget,
                "color": n.color,
                "updated_label": n.updated_label,
                "updated_ts": n.updated_ts,
            })
        })
        .collect();
    if let Ok(s) = serde_json::to_string_pretty(&arr) {
        let _ = fs::write(notes_path(), s);
    }
}

/// Snapshot of notes pinned to the desktop Notes widget, with a lightweight file-change stamp.
pub fn widget_notes_snapshot() -> (Vec<WidgetNote>, u64) {
    let path = notes_path();
    let stamp = fs::metadata(&path)
        .ok()
        .and_then(|m| {
            let len = m.len();
            let t = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
            Some(t ^ (len.wrapping_mul(31)))
        })
        .unwrap_or(0);
    let notes = load_notes();
    let mut marked: Vec<WidgetNote> = notes
        .iter()
        .filter(|n| n.on_widget)
        .map(|n| WidgetNote {
            id: n.id,
            title: n.title.clone(),
            body: n.body.clone(),
            color: n.color.clone(),
            on_widget: true,
        })
        .collect();
    if marked.is_empty() {
        if let Some(first) = notes.iter().find(|n| n.pinned).or_else(|| notes.first()) {
            marked.push(WidgetNote {
                id: first.id,
                title: first.title.clone(),
                body: first.body.clone(),
                color: first.color.clone(),
                on_widget: false,
            });
        }
    }
    (marked, stamp)
}

fn wrap_lines(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let max_c = max_chars.max(12);
    for para in text.split('\n') {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        for word in para.split(' ') {
            if cur.is_empty() {
                cur.push_str(word);
            } else if cur.chars().count() + 1 + word.chars().count() <= max_c {
                cur.push(' ');
                cur.push_str(word);
            } else {
                lines.push(cur);
                cur = word.to_string();
            }
        }
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

impl App {
    fn filtered_notes(&self) -> Vec<usize> {
        let q = self.search.trim().to_lowercase();
        let mut idxs: Vec<usize> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                q.is_empty()
                    || n.title.to_lowercase().contains(&q)
                    || n.body.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect();
        idxs.sort_by(|&a, &b| {
            self.notes[b]
                .pinned
                .cmp(&self.notes[a].pinned)
                .then(self.notes[b].updated_ts.cmp(&self.notes[a].updated_ts))
        });
        idxs
    }

    fn selected_idx(&self) -> Option<usize> {
        let sid = self.selected_id?;
        self.notes.iter().position(|n| n.id == sid)
    }

    fn render(&mut self) {
        let d = self.dpi;
        let pw = (self.w * d).round().max(1.0) as u32;
        let ph = (self.h * d).round().max(1.0) as u32;
        let Some(mut pm) = Pixmap::new(pw, ph) else { return };
        self.hits.clear();

        let dark = self.dark;
        let bg_main = if dark { c_rgb(0x1C, 0x1D, 0x22, 0xFF) } else { c_rgb(0xFF, 0xFD, 0xF7, 0xFF) };
        let bg_side = if dark { c_rgb(0x23, 0x24, 0x2A, 0xFF) } else { c_rgb(0xF5, 0xF2, 0xE8, 0xFF) };
        let bg_top = if dark { c_rgb(0x28, 0x29, 0x30, 0xFF) } else { c_rgb(0xFA, 0xF7, 0xEE, 0xFF) };
        let sep = if dark { c_rgb(0xFF, 0xFF, 0xFF, 0x1A) } else { c_rgb(0x00, 0x00, 0x00, 0x14) };
        let accent = c_rgb(0xF5, 0xB8, 0x00, 0xFF);
        let accent_soft = if dark { c_rgb(0xF5, 0xB8, 0x00, 0x36) } else { c_rgb(0xFF, 0xE3, 0x7A, 0x80) };
        let fg = if dark { (0xF5, 0xF5, 0xF7) } else { (0x1D, 0x1D, 0x1F) };
        let fg_mut = if dark { (0xA0, 0xA4, 0xB0) } else { (0x6E, 0x6A, 0x5E) };
        let sw = SIDE_W * d;
        let th = TOP_H * d;

        // Window background
        pm.fill(bg_main);
        fill_rr(&mut pm, 0.0, 0.0, sw, ph as f32, 0.0, bg_side);
        fill_rr(&mut pm, 0.0, 0.0, pw as f32, th, 0.0, bg_top);
        fill_rr(&mut pm, sw, 0.0, (1.0 * d).max(1.0), ph as f32, 0.0, sep);
        fill_rr(&mut pm, 0.0, th, pw as f32, (1.0 * d).max(1.0), 0.0, sep);

        // Traffic lights
        let lx = 18.0 * d;
        let ly = th * 0.5;
        for (i, col) in [
            (c_rgb(0xFF, 0x5F, 0x57, 0xFF), Action::Close),
            (c_rgb(0xFE, 0xBC, 0x2E, 0xFF), Action::Minimize),
            (c_rgb(0x28, 0xC8, 0x40, 0xFF), Action::TogglePin),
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

        // Title in sidebar top bar
        let f_hdr = Font { face: gfx::ui_face(), px: (14.0 * d).round() as i32, weight: 700 };
        draw_text(&mut pm, "Notas", f_hdr, fg, 86.0 * d, (th - 18.0 * d) * 0.5);

        // + Nova button
        let nb_w = 64.0 * d;
        let nb_h = 26.0 * d;
        let nb_x = sw - nb_w - 12.0 * d;
        let nb_y = (th - nb_h) * 0.5;
        fill_rr(&mut pm, nb_x, nb_y, nb_w, nb_h, 7.0 * d, accent);
        let f_btn = Font { face: gfx::ui_face(), px: (11.5 * d).round() as i32, weight: 700 };
        draw_text(&mut pm, "+ Nova", f_btn, (0x1D, 0x1A, 0x10), nb_x + 11.0 * d, nb_y + 5.0 * d);
        self.hits.push(Hit { x: nb_x, y: nb_y, w: nb_w, h: nb_h, action: Action::NewNote });

        // Search box in sidebar
        let sx = 12.0 * d;
        let sy = th + 10.0 * d;
        let sb_w = sw - 24.0 * d;
        let sb_h = 30.0 * d;
        let sb_bg = if dark { c_rgb(0x16, 0x17, 0x1B, 0xFF) } else { c_rgb(0xFF, 0xFF, 0xFF, 0xFF) };
        fill_rr(&mut pm, sx, sy, sb_w, sb_h, 8.0 * d, sb_bg);
        stroke_rr(
            &mut pm,
            sx,
            sy,
            sb_w,
            sb_h,
            8.0 * d,
            if self.focus == Focus::Search { 1.6 * d } else { 1.0 * d },
            if self.focus == Focus::Search { accent } else { sep },
        );
        let f_sm = Font { face: gfx::ui_face(), px: (12.0 * d).round() as i32, weight: 400 };
        let stxt = if self.search.is_empty() && self.focus != Focus::Search {
            "Buscar notas…"
        } else {
            &self.search
        };
        let scol = if self.search.is_empty() && self.focus != Focus::Search { fg_mut } else { fg };
        draw_text_clip(&mut pm, stxt, f_sm, scol, sx + 10.0 * d, sy + 7.0 * d, sb_w - 30.0 * d);
        self.hits.push(Hit { x: sx, y: sy, w: sb_w - 22.0 * d, h: sb_h, action: Action::FocusSearch });
        if !self.search.is_empty() {
            draw_text(&mut pm, "×", f_hdr, fg_mut, sx + sb_w - 18.0 * d, sy + 5.0 * d);
            self.hits.push(Hit { x: sx + sb_w - 24.0 * d, y: sy, w: 24.0 * d, h: sb_h, action: Action::ClearSearch });
        }

        // Sidebar note list
        let filtered = self.filtered_notes();
        let mut ly_item = sy + sb_h + 10.0 * d - self.scroll * d;
        let f_title = Font { face: gfx::ui_face(), px: (12.5 * d).round() as i32, weight: 600 };
        let f_sub = Font { face: gfx::ui_face(), px: (11.0 * d).round() as i32, weight: 400 };
        for idx in filtered {
            let n = &self.notes[idx];
            let ih = 58.0 * d;
            if ly_item + ih >= sy + sb_h && ly_item <= ph as f32 {
                let is_sel = self.selected_id == Some(n.id);
                if is_sel {
                    fill_rr(&mut pm, 8.0 * d, ly_item, sw - 16.0 * d, ih - 4.0 * d, 9.0 * d, accent_soft);
                }
                let ttl = if n.title.trim().is_empty() { "Nota sem título" } else { &n.title };
                let prefix = if n.pinned { "★ " } else { "" };
                draw_text_clip(&mut pm, &format!("{prefix}{ttl}"), f_title, fg, 18.0 * d, ly_item + 9.0 * d, sw - 36.0 * d);
                let first_line = n.body.lines().next().unwrap_or("");
                let sub = if first_line.is_empty() { &n.updated_label } else { first_line };
                draw_text_clip(&mut pm, sub, f_sub, fg_mut, 18.0 * d, ly_item + 30.0 * d, sw - 36.0 * d);
                self.hits.push(Hit {
                    x: 8.0 * d,
                    y: ly_item,
                    w: sw - 16.0 * d,
                    h: ih - 4.0 * d,
                    action: Action::SelectNote(n.id),
                });
            }
            ly_item += ih;
        }

        // Right toolbar actions
        if let Some(si) = self.selected_idx() {
            let pinned = self.notes[si].pinned;
            let words = self.notes[si].body.split_whitespace().count();
            let info = format!("{} · {} palavras", self.notes[si].updated_label, words);
            draw_text(&mut pm, &info, f_sub, fg_mut, sw + 20.0 * d, (th - 15.0 * d) * 0.5);

            // Color dot button (cycles sticky-note color)
            let on_widget = self.notes[si].on_widget;
            let (hdr_col, _) = sticky_palette(&self.notes[si].color);
            let py_btn = (th - 26.0 * d) * 0.5;
            let cx_col = pw as f32 - 264.0 * d;
            fill_rr(&mut pm, cx_col, py_btn, 26.0 * d, 26.0 * d, 13.0 * d, c_rgb(0, 0, 0, 0x22));
            fill_rr(&mut pm, cx_col + 3.0 * d, py_btn + 3.0 * d, 20.0 * d, 20.0 * d, 10.0 * d, c_rgb(hdr_col.0, hdr_col.1, hdr_col.2, 0xFF));
            self.hits.push(Hit { x: cx_col, y: py_btn, w: 26.0 * d, h: 26.0 * d, action: Action::CycleColor });

            // Show on desktop Widget button
            let wx_btn = pw as f32 - 230.0 * d;
            let wz_bg = if on_widget { c_rgb(hdr_col.0, hdr_col.1, hdr_col.2, 0xDD) } else { sep };
            let wz_fg = if on_widget { (20, 20, 20) } else { fg };
            fill_rr(&mut pm, wx_btn, py_btn, 72.0 * d, 26.0 * d, 7.0 * d, wz_bg);
            draw_text(&mut pm, if on_widget { "No Widget" } else { "Widget" }, f_sm, wz_fg, wx_btn + if on_widget { 8.0 * d } else { 17.0 * d }, py_btn + 5.0 * d);
            self.hits.push(Hit { x: wx_btn, y: py_btn, w: 72.0 * d, h: 26.0 * d, action: Action::ToggleWidget });

            // Pin button
            let px_btn = pw as f32 - 152.0 * d;
            fill_rr(&mut pm, px_btn, py_btn, 68.0 * d, 26.0 * d, 7.0 * d, if pinned { accent_soft } else { sep });
            draw_text(&mut pm, if pinned { "Fixada" } else { "Fixar" }, f_sm, fg, px_btn + 14.0 * d, py_btn + 5.0 * d);
            self.hits.push(Hit { x: px_btn, y: py_btn, w: 68.0 * d, h: 26.0 * d, action: Action::TogglePin });

            // Delete button
            let dx_btn = pw as f32 - 76.0 * d;
            fill_rr(&mut pm, dx_btn, py_btn, 62.0 * d, 26.0 * d, 7.0 * d, c_rgb(0xFF, 0x45, 0x3A, 0x30));
            draw_text(&mut pm, "Excluir", f_sm, (0xFF, 0x45, 0x3A), dx_btn + 11.0 * d, py_btn + 5.0 * d);
            self.hits.push(Hit { x: dx_btn, y: py_btn, w: 62.0 * d, h: 26.0 * d, action: Action::DeleteNote });

            // Editor area
            let ex = sw + 28.0 * d;
            let ew = (pw as f32 - sw - 56.0 * d).max(120.0);
            let ty = th + 20.0 * d;
            let f_ed_title = Font { face: gfx::ui_face(), px: (22.0 * d).round() as i32, weight: 700 };
            let title_show = if self.notes[si].title.is_empty() && self.focus != Focus::Title {
                "Título da nota…"
            } else if self.focus == Focus::Title {
                &self.notes[si].title
            } else {
                &self.notes[si].title
            };
            let tcol = if self.notes[si].title.is_empty() && self.focus != Focus::Title { fg_mut } else { fg };
            let t_disp = if self.focus == Focus::Title { format!("{title_show}|") } else { title_show.to_string() };
            draw_text_clip(&mut pm, &t_disp, f_ed_title, tcol, ex, ty, ew);
            self.hits.push(Hit { x: ex, y: ty - 4.0 * d, w: ew, h: 36.0 * d, action: Action::FocusTitle });

            fill_rr(&mut pm, ex, ty + 36.0 * d, ew, (1.0 * d).max(1.0), 0.0, sep);

            let by = ty + 48.0 * d;
            let bh = (ph as f32 - by - 16.0 * d).max(100.0);
            let f_body = Font { face: gfx::ui_face(), px: (14.0 * d).round() as i32, weight: 400 };
            let chars_per_line = (ew / (7.4 * d)).max(16.0) as usize;
            let raw_body = if self.focus == Focus::Body {
                format!("{}|", self.notes[si].body)
            } else if self.notes[si].body.is_empty() {
                "Clique aqui para começar a escrever…".into()
            } else {
                self.notes[si].body.clone()
            };
            let bcol = if self.notes[si].body.is_empty() && self.focus != Focus::Body { fg_mut } else { fg };
            let lines = wrap_lines(&raw_body, chars_per_line);
            let mut yy = by;
            for line in lines {
                if yy + 22.0 * d > ph as f32 - 8.0 * d {
                    break;
                }
                draw_text(&mut pm, &line, f_body, bcol, ex, yy);
                yy += 22.0 * d;
            }
            self.hits.push(Hit { x: ex, y: by, w: ew, h: bh, action: Action::FocusBody });
        } else {
            draw_text(&mut pm, "Crie uma nova nota em \"+ Nova\"", f_sm, fg_mut, sw + 32.0 * d, th + 36.0 * d);
        }

        // Present via Surface
        if let Some(mut sf) = Surface::new(pw, ph) {
            sf.bytes().copy_from_slice(pm.data());
            let mut wr = windows::Win32::Foundation::RECT::default();
            unsafe {
                let _ = GetWindowRect(self.hwnd, &mut wr);
                sf.present(self.hwnd, wr.left, wr.top);
            }
        }
        self.dirty = false;
    }

    fn save_current(&self) {
        save_notes(&self.notes);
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
            Action::NewNote => {
                let id = now_ts().wrapping_mul(10) + (self.notes.len() as u64);
                self.notes.insert(
                    0,
                    Note {
                        id,
                        title: String::new(),
                        body: String::new(),
                        pinned: false,
                        on_widget: false,
                        color: "yellow".into(),
                        updated_label: now_label(),
                        updated_ts: now_ts(),
                    },
                );
                self.selected_id = Some(id);
                self.focus = Focus::Title;
                self.save_current();
                self.render();
            }
            Action::DeleteNote => {
                if let Some(si) = self.selected_idx() {
                    self.notes.remove(si);
                    self.selected_id = self.notes.first().map(|n| n.id);
                    self.save_current();
                    self.render();
                }
            }
            Action::TogglePin => {
                if let Some(si) = self.selected_idx() {
                    self.notes[si].pinned = !self.notes[si].pinned;
                    self.save_current();
                    self.render();
                }
            }
            Action::ToggleWidget => {
                if let Some(si) = self.selected_idx() {
                    self.notes[si].on_widget = !self.notes[si].on_widget;
                    self.save_current();
                    self.render();
                }
            }
            Action::CycleColor => {
                if let Some(si) = self.selected_idx() {
                    let c = next_color(&self.notes[si].color);
                    self.notes[si].color = c.into();
                    self.save_current();
                    self.render();
                }
            }
            Action::SelectNote(id) => {
                self.selected_id = Some(id);
                self.focus = Focus::Body;
                self.render();
            }
            Action::FocusSearch => {
                self.focus = Focus::Search;
                self.render();
            }
            Action::ClearSearch => {
                self.search.clear();
                self.render();
            }
            Action::FocusTitle => {
                self.focus = Focus::Title;
                self.render();
            }
            Action::FocusBody => {
                self.focus = Focus::Body;
                self.render();
            }
        }
    }

    fn handle_char(&mut self, ch: char) {
        if ch == '\x1b' {
            if self.focus == Focus::Search && !self.search.is_empty() {
                self.search.clear();
            } else {
                unsafe {
                    let _ = PostMessageW(self.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                return;
            }
            self.render();
            return;
        }
        let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16) & 0x8000 != 0 };
        if ctrl {
            return;
        }
        match self.focus {
            Focus::Search => {
                if ch == '\x08' {
                    self.search.pop();
                } else if ch == '\r' || ch == '\n' {
                    if let Some(&idx) = self.filtered_notes().first() {
                        self.selected_id = Some(self.notes[idx].id);
                        self.focus = Focus::Body;
                    }
                } else if !ch.is_control() {
                    self.search.push(ch);
                }
            }
            Focus::Title => {
                if let Some(si) = self.selected_idx() {
                    if ch == '\x08' {
                        self.notes[si].title.pop();
                    } else if ch == '\r' || ch == '\n' {
                        self.focus = Focus::Body;
                    } else if !ch.is_control() {
                        self.notes[si].title.push(ch);
                    }
                    self.notes[si].updated_label = now_label();
                    self.notes[si].updated_ts = now_ts();
                    self.save_current();
                }
            }
            Focus::Body | Focus::None => {
                if let Some(si) = self.selected_idx() {
                    self.focus = Focus::Body;
                    if ch == '\x08' {
                        self.notes[si].body.pop();
                    } else if ch == '\r' {
                        self.notes[si].body.push('\n');
                    } else if !ch.is_control() || ch == '\n' || ch == '\t' {
                        self.notes[si].body.push(ch);
                    }
                    self.notes[si].updated_label = now_label();
                    self.notes[si].updated_ts = now_ts();
                    self.save_current();
                }
            }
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
                    app.save_current();
                }
                *cell.borrow_mut() = None;
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub fn open_note(owner: HWND, note_id: u64) {
    open(owner);
    APP.with(|cell| {
        if let Some(app) = cell.borrow_mut().as_mut() {
            if app.notes.iter().any(|n| n.id == note_id) {
                app.selected_id = Some(note_id);
                app.focus = Focus::Body;
                app.render();
            }
        }
    });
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
                    lpszClassName: w!("GoldenGlassNotes"),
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
            w!("GoldenGlassNotes"),
            w!("Notas — Golden Glass"),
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

        let notes = load_notes();
        let selected_id = notes.first().map(|n| n.id);
        let dark = crate::config::Config::load().is_dark(crate::sysctl::dark());
        let mut app = App {
            hwnd,
            dpi,
            dark,
            w: DEFAULT_W,
            h: DEFAULT_H,
            notes,
            selected_id,
            search: String::new(),
            focus: Focus::Body,
            scroll: 0.0,
            hits: Vec::new(),
            hover_idx: None,
            dirty: false,
        };
        app.render();
        APP.with(|cell| *cell.borrow_mut() = Some(app));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
    }
}
