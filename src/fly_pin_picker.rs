//! Standalone GoldenGate 27 Launchpad/Apps-style modal window for choosing which installed programs
//! are pinned on the Dock, with Grid/List modes and live search.

use std::time::Instant;

use crate::config::Config;
use crate::flyout::{white, Cmd, Content, Ui, ACCENT};
use crate::fly_settings::Change;
use crate::{push, Ev};

const W: f32 = 620.0;
const H: f32 = 460.0;
const TITLE_H: f32 = 34.0;
const PAD_X: f32 = 16.0;

const ID_CLOSE: u32 = 1;
const ID_GRID: u32 = 2;
const ID_LIST: u32 = 3;
const ID_SEARCH: u32 = 4;
const ID_SEARCH_CLEAR: u32 = 5;
const ID_SCROLLBAR: u32 = 6;
const ID_APP: u32 = 100; // 100..400: up to 300 installed apps

pub struct PinPicker {
    pinned: Vec<String>,
    grid: bool,
    search: String,
    search_focus: bool,
    caret_epoch: Instant,
    scroll: f32,
    max_scroll: f32,
    sb_view_y: f32,
    sb_view_h: f32,
    sb_thumb_h: f32,
    sb_dragging: bool,
    sb_grab_offset: f32,
    dark: bool,
}

impl PinPicker {
    pub fn new(cfg: &Config) -> Self {
        crate::launchpad::refresh();
        Self {
            pinned: cfg.pinned.clone(),
            grid: true,
            search: String::new(),
            search_focus: true,
            caret_epoch: Instant::now(),
            scroll: 0.0,
            max_scroll: 0.0,
            sb_view_y: 0.0,
            sb_view_h: 0.0,
            sb_thumb_h: 24.0,
            sb_dragging: false,
            sb_grab_offset: 0.0,
            dark: cfg.is_dark(crate::sysctl::dark()),
        }
    }

    fn set_scroll_from_y(&mut self, y: f32) {
        if self.max_scroll <= 0.0 {
            return;
        }
        let travel = (self.sb_view_h - self.sb_thumb_h).max(1.0);
        let frac = ((y - self.sb_view_y - self.sb_grab_offset) / travel).clamp(0.0, 1.0);
        self.scroll = frac * self.max_scroll;
    }

    fn reset_caret(&mut self) {
        self.caret_epoch = Instant::now();
    }

    fn caret_visible(&self) -> bool {
        self.search_focus && (self.caret_epoch.elapsed().as_millis() / 530) % 2 == 0
    }

    pub fn sync_pinned(&mut self, pins: Vec<String>) {
        self.pinned = pins;
    }

    fn filtered_specs(&self) -> Vec<String> {
        let all = crate::launchpad::list_apps();
        let q = self.search.trim().to_lowercase();
        if q.is_empty() {
            all.into_iter().map(|(_, s)| s).collect()
        } else {
            all.into_iter()
                .filter(|(n, _)| n.to_lowercase().contains(&q))
                .map(|(_, s)| s)
                .collect()
        }
    }

    fn toggle_spec(&mut self, spec: &str) {
        if let Some(pos) = self.pinned.iter().position(|p| p.eq_ignore_ascii_case(spec)) {
            self.pinned.remove(pos);
        } else {
            self.pinned.push(spec.to_string());
        }
        let mut cfg = Config::load();
        cfg.pinned = self.pinned.clone();
        cfg.save();
        push(Ev::Settings(Change::SyncPinned(self.pinned.clone())));
    }
}

impl Content for PinPicker {
    fn width(&self) -> f32 {
        W
    }

    fn padding(&self) -> (f32, f32) {
        (0.0, 0.0)
    }

    fn redraw_on_move(&self) -> bool {
        false
    }

    fn drag_area(&self, _x: f32, y: f32) -> bool {
        y < TITLE_H
    }

    fn wheel(&mut self, delta: i32) {
        let step = (delta as f32 / 120.0) * 56.0;
        self.scroll = (self.scroll - step).clamp(0.0, self.max_scroll);
    }

    fn press_xy(&mut self, id: u32, _fx: f32, _x: f32, y: f32) {
        if id == ID_SCROLLBAR && self.max_scroll > 2.0 {
            self.sb_dragging = true;
            let travel = (self.sb_view_h - self.sb_thumb_h).max(0.0);
            let thumb_y = self.sb_view_y + travel * (self.scroll / self.max_scroll);
            if y >= thumb_y && y <= thumb_y + self.sb_thumb_h {
                // Grabbed the thumb itself: keep pointer offset inside the thumb so it doesn't jump.
                self.sb_grab_offset = y - thumb_y;
            } else {
                // Clicked the track: center the thumb at the cursor and jump immediately.
                self.sb_grab_offset = self.sb_thumb_h * 0.5;
                self.set_scroll_from_y(y);
            }
        }
    }

    fn drag_xy(&mut self, id: u32, _fx: f32, _x: f32, y: f32) {
        if id == ID_SCROLLBAR && self.sb_dragging {
            self.set_scroll_from_y(y);
        }
    }

    fn release(&mut self, id: u32, _fx: f32) {
        if id == ID_SCROLLBAR {
            self.sb_dragging = false;
        }
    }

    fn period_ms(&self) -> u32 {
        530
    }

    fn tick(&mut self) {}

    fn escape(&mut self) -> Cmd {
        if !self.search.is_empty() {
            self.search.clear();
            self.search_focus = true;
            self.reset_caret();
            self.scroll = 0.0;
            Cmd::None
        } else {
            Cmd::Close
        }
    }

    fn char(&mut self, c: char) -> Cmd {
        match c {
            '\u{8}' => {
                self.search.pop();
                self.search_focus = true;
                self.reset_caret();
                self.scroll = 0.0;
            }
            '\u{1b}' => return self.escape(),
            '\r' | '\n' => {
                self.search_focus = false;
            }
            ch if !ch.is_control() && self.search.chars().count() < 48 => {
                self.search_focus = true;
                self.search.push(ch);
                self.reset_caret();
                self.scroll = 0.0;
            }
            _ => {}
        }
        Cmd::None
    }

    fn key(&mut self, vk: u32) -> Cmd {
        match vk {
            0x1B => return self.escape(),
            0x08 => {
                self.search.pop();
                self.search_focus = true;
                self.reset_caret();
                self.scroll = 0.0;
            }
            0x0D => {
                self.search_focus = false;
            }
            _ => {}
        }
        Cmd::None
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_CLOSE => return Cmd::Close,
            ID_GRID => {
                self.grid = true;
                self.scroll = 0.0;
            }
            ID_LIST => {
                self.grid = false;
                self.scroll = 0.0;
            }
            ID_SEARCH => {
                self.search_focus = true;
                self.reset_caret();
            }
            ID_SEARCH_CLEAR => {
                self.search.clear();
                self.search_focus = true;
                self.reset_caret();
                self.scroll = 0.0;
            }
            id if (ID_APP..ID_APP + 300).contains(&id) => {
                let idx = (id - ID_APP) as usize;
                let specs = self.filtered_specs();
                if let Some(spec) = specs.get(idx) {
                    self.toggle_spec(spec);
                }
            }
            _ => {}
        }
        Cmd::None
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let dark = self.dark;
        let cw = ui.w;
        let pw = cw - PAD_X * 2.0;
        let fg = |a: u8| if dark { (255u8, 255u8, 255u8, a) } else { (22u8, 24u8, 30u8, a) };
        let fg_muted = |a: u8| if dark { (175u8, 180u8, 192u8, a) } else { (98u8, 102u8, 114u8, a) };
        let card_bg = if dark { (0x26, 0x27, 0x2E, 0xEE) } else { (0xF6, 0xF6, 0xF8, 0xF8) };
        let sep_col = if dark { (255, 255, 255, 0x10) } else { (0, 0, 0, 0x0A) };

        // Subtle outer hairline border
        let border = if dark { (255, 255, 255, 0x16) } else { (0, 0, 0, 0x10) };
        ui.outline(0.5, 0.5, cw - 1.0, H - 1.0, 16.0, 1.0, border);

        // Traffic light close button (top-left)
        let close_hov = ui.hit(ID_CLOSE, 12.0, 10.0, 16.0, 16.0);
        ui.circle(20.0, 18.0, 6.0, (255, 95, 86, 255));
        if close_hov {
            ui.glyph(20.0, 18.0, '\u{E711}', 7.0, (70, 10, 10, 230));
        }

        // Title centered in header
        let title = "Programas instalados · Fixar na Dock";
        let tw = ui.text_w(title, 13.0, 600);
        ui.text_mid((cw - tw) / 2.0, TITLE_H / 2.0 + 1.0, title, 13.0, 600, fg(0xFA), cw - 160.0);

        // Divider under title bar
        ui.fill(0.0, TITLE_H, cw, 1.0, 0.0, sep_col);

        // Controls row: Search bar + Segmented Grade / Lista toggle
        let cy = TITLE_H + 12.0;
        let ch = 32.0;
        let seg_w = 132.0;
        let sb_w = pw - seg_w - 10.0;

        let sb_hit_w = if self.search.is_empty() { sb_w } else { sb_w - 28.0 };
        let s_hov = ui.hit(ID_SEARCH, PAD_X, cy, sb_hit_w, ch);
        ui.fill(PAD_X, cy, sb_w, ch, 9.0, card_bg);
        if self.search_focus {
            ui.outline(PAD_X, cy, sb_w, ch, 9.0, 1.5, (ACCENT.0, ACCENT.1, ACCENT.2, 235));
        } else if s_hov {
            ui.outline(PAD_X, cy, sb_w, ch, 9.0, 1.0, if dark { white(0x28) } else { (0, 0, 0, 0x16) });
        }
        ui.glyph(PAD_X + 16.0, cy + ch / 2.0, '\u{E721}', 12.5, fg_muted(0xCC));
        let tx_start = PAD_X + 32.0;
        let max_text_w = sb_w - 64.0;
        if self.search.is_empty() {
            if self.caret_visible() {
                ui.fill(tx_start, cy + 7.5, 1.5, ch - 15.0, 0.75, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
            }
            ui.text_mid(tx_start + 3.0, cy + ch / 2.0, "Buscar programa instalado…", 12.5, 400, fg_muted(0xB0), sb_w - 45.0);
        } else {
            ui.text_mid(tx_start, cy + ch / 2.0, &self.search, 12.5, 400, fg(0xFA), max_text_w);
            if self.caret_visible() {
                let tw_s = ui.text_w(&self.search, 12.5, 400).min(max_text_w);
                ui.fill(tx_start + tw_s + 1.5, cy + 7.5, 1.5, ch - 15.0, 0.75, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
            }
            let cx_btn = PAD_X + sb_w - 27.0;
            if ui.hit(ID_SEARCH_CLEAR, cx_btn, cy, 27.0, ch) {
                ui.circle(cx_btn + 13.5, cy + ch / 2.0, 9.0, if dark { white(0x22) } else { (0, 0, 0, 0x12) });
            }
            ui.glyph(cx_btn + 13.5, cy + ch / 2.0, '\u{E711}', 9.5, fg_muted(0xE8));
        }

        // Segmented toggle: Grade / Lista
        let seg_x = PAD_X + sb_w + 10.0;
        let half = (seg_w - 4.0) / 2.0;
        ui.fill(seg_x, cy, seg_w, ch, 9.0, card_bg);
        let g_hov = ui.hit(ID_GRID, seg_x + 2.0, cy + 2.0, half, ch - 4.0);
        let l_hov = ui.hit(ID_LIST, seg_x + 2.0 + half, cy + 2.0, half, ch - 4.0);
        if self.grid {
            ui.fill(seg_x + 2.0, cy + 2.0, half, ch - 4.0, 7.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
        } else if g_hov {
            ui.fill(seg_x + 2.0, cy + 2.0, half, ch - 4.0, 7.0, if dark { white(0x16) } else { (0, 0, 0, 0x08) });
        }
        if !self.grid {
            ui.fill(seg_x + 2.0 + half, cy + 2.0, half, ch - 4.0, 7.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
        } else if l_hov {
            ui.fill(seg_x + 2.0 + half, cy + 2.0, half, ch - 4.0, 7.0, if dark { white(0x16) } else { (0, 0, 0, 0x08) });
        }
        ui.glyph(seg_x + 15.0, cy + ch / 2.0, '\u{E80A}', 11.5, if self.grid { white(0xFF) } else { fg_muted(0xDC) });
        ui.text_mid(seg_x + 27.0, cy + ch / 2.0, "Grade", 11.0, 600, if self.grid { white(0xFF) } else { fg_muted(0xDC) }, half - 26.0);
        ui.glyph(seg_x + half + 16.0, cy + ch / 2.0, '\u{E8FD}', 11.5, if !self.grid { white(0xFF) } else { fg_muted(0xDC) });
        ui.text_mid(seg_x + half + 28.0, cy + ch / 2.0, "Lista", 11.0, 600, if !self.grid { white(0xFF) } else { fg_muted(0xDC) }, half - 26.0);

        // Subtitle / live count
        let all_apps = crate::launchpad::list_apps_with_icons();
        let q_low = self.search.trim().to_lowercase();
        let apps: Vec<_> = if q_low.is_empty() {
            all_apps.iter().collect()
        } else {
            all_apps.iter().filter(|(n, _, _)| n.to_lowercase().contains(&q_low)).collect()
        };
        let total = apps.len().min(300);
        let pinned_count = all_apps
            .iter()
            .filter(|(_, spec, _)| self.pinned.iter().any(|p| p.eq_ignore_ascii_case(spec)))
            .count();

        let sub_y = cy + ch + 8.0;
        let sub = if q_low.is_empty() {
            format!("{pinned_count} de {} fixado(s) na Dock · clique para marcar ou desmarcar", all_apps.len())
        } else {
            format!("{} resultado(s) para \"{}\" · {pinned_count} fixado(s)", apps.len(), self.search.trim())
        };
        ui.text(PAD_X + 2.0, sub_y, &sub, 11.0, 400, fg_muted(0xD8), pw - 4.0);

        // Scrollable app viewport
        let view_y = sub_y + 22.0;
        let view_h = H - view_y - 14.0;
        let mut content_h = 0.0f32;
        ui.layer(PAD_X - 4.0, view_y, pw + 8.0, view_h, 1.0, 1.0, [0.0, 0.0, 0.0, 0.0], |ui| {
            let y0 = view_y - self.scroll;
            if all_apps.is_empty() {
                ui.fill(PAD_X, y0, pw, 64.0, 12.0, card_bg);
                ui.text_mid(PAD_X + 16.0, y0 + 32.0, "Carregando programas instalados…", 12.5, 400, fg_muted(0xD8), pw - 32.0);
                content_h = 64.0;
            } else if apps.is_empty() {
                ui.fill(PAD_X, y0, pw, 58.0, 12.0, card_bg);
                ui.text_mid(PAD_X + 16.0, y0 + 29.0, "Nenhum programa encontrado com esse nome.", 12.5, 400, fg_muted(0xD8), pw - 32.0);
                content_h = 58.0;
            } else if self.grid {
                // Launchpad-style 5-column grid
                let cols = 5usize;
                let gap = 9.0;
                let tile_w = (pw - gap * (cols as f32 - 1.0)) / cols as f32;
                let tile_h = 88.0;
                let rows = (total + cols - 1) / cols;
                for (i, (name, spec, icon)) in apps.iter().take(total).enumerate() {
                    let col = i % cols;
                    let row = i / cols;
                    let tx = PAD_X + col as f32 * (tile_w + gap);
                    let ty = y0 + row as f32 * (tile_h + gap);
                    if ty + tile_h < view_y - 20.0 || ty > view_y + view_h + 20.0 {
                        continue;
                    }
                    let hov = ui.hit(ID_APP + i as u32, tx, ty, tile_w, tile_h);
                    let pinned = self.pinned.iter().any(|p| p.eq_ignore_ascii_case(spec));
                    let bg = if pinned {
                        (ACCENT.0, ACCENT.1, ACCENT.2, if hov { 0x3C } else { 0x26 })
                    } else if hov {
                        if dark { white(0x18) } else { (0, 0, 0, 0x0A) }
                    } else {
                        card_bg
                    };
                    ui.fill(tx, ty, tile_w, tile_h, 12.0, bg);
                    if pinned {
                        ui.outline(tx, ty, tile_w, tile_h, 12.0, 1.5, (ACCENT.0, ACCENT.1, ACCENT.2, 0xE0));
                    }
                    let isz = 44.0;
                    let ix = tx + (tile_w - isz) / 2.0;
                    let iy = ty + 10.0;
                    if let Some(pm) = icon {
                        ui.image(pm, ix, iy, isz, isz);
                    } else {
                        ui.fill(ix, iy, isz, isz, 10.0, if dark { white(0x16) } else { (0, 0, 0, 0x0A) });
                        ui.glyph(ix + isz / 2.0, iy + isz / 2.0, '\u{E71D}', 18.0, fg_muted(0xB8));
                    }
                    if pinned {
                        let bx = tx + tile_w - 13.0;
                        let by = ty + 13.0;
                        ui.circle(bx, by, 8.5, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                        ui.glyph(bx, by, '\u{E73E}', 9.5, white(0xFF));
                    }
                    let nw = ui.text_w(name, 10.5, if pinned { 600 } else { 400 }).min(tile_w - 10.0);
                    ui.text_mid(
                        tx + (tile_w - nw) / 2.0,
                        ty + 69.0,
                        name,
                        10.5,
                        if pinned { 600 } else { 400 },
                        fg(if pinned { 0xFF } else { 0xE4 }),
                        tile_w - 10.0,
                    );
                }
                content_h = rows as f32 * (tile_h + gap);
            } else {
                // List mode
                let row_h = 38.0;
                let card_h = total as f32 * row_h;
                ui.fill(PAD_X, y0, pw, card_h, 12.0, card_bg);
                for (i, (name, spec, icon)) in apps.iter().take(total).enumerate() {
                    let ry = y0 + i as f32 * row_h;
                    if ry + row_h < view_y - 20.0 || ry > view_y + view_h + 20.0 {
                        continue;
                    }
                    let hov = ui.hit(ID_APP + i as u32, PAD_X, ry, pw, row_h);
                    if hov {
                        ui.fill(PAD_X + 4.0, ry + 2.0, pw - 8.0, row_h - 4.0, 8.0, if dark { white(0x16) } else { (0, 0, 0, 0x08) });
                    }
                    let pinned = self.pinned.iter().any(|p| p.eq_ignore_ascii_case(spec));
                    let cx = PAD_X + 18.0;
                    let cy_r = ry + row_h / 2.0;
                    if pinned {
                        ui.circle(cx, cy_r, 8.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                        ui.glyph(cx, cy_r, '\u{E73E}', 9.5, white(0xFF));
                    } else {
                        ui.outline(cx - 8.0, cy_r - 8.0, 16.0, 16.0, 8.0, 1.3, fg_muted(0x90));
                    }
                    let isz = 24.0;
                    let ix = PAD_X + 36.0;
                    if let Some(pm) = icon {
                        ui.image(pm, ix, cy_r - isz / 2.0, isz, isz);
                    } else {
                        ui.fill(ix, cy_r - isz / 2.0, isz, isz, 6.0, if dark { white(0x14) } else { (0, 0, 0, 0x08) });
                        ui.glyph(ix + isz / 2.0, cy_r, '\u{E71D}', 12.0, fg_muted(0xB8));
                    }
                    ui.text_mid(ix + isz + 10.0, cy_r, name, 12.5, if pinned { 600 } else { 400 }, fg(if pinned { 0xFA } else { 0xDC }), pw - 138.0);
                    if pinned {
                        ui.fill(PAD_X + pw - 62.0, cy_r - 9.0, 50.0, 18.0, 9.0, (ACCENT.0, ACCENT.1, ACCENT.2, 0x26));
                        ui.text_mid(PAD_X + pw - 54.0, cy_r, "Fixado", 10.0, 600, (ACCENT.0, ACCENT.1, ACCENT.2, 255), 40.0);
                    }
                    if i + 1 < total {
                        ui.fill(ix, ry + row_h - 0.5, pw - 48.0, 1.0, 0.0, sep_col);
                    }
                }
                content_h = card_h;
            }
        });

        self.max_scroll = (content_h - view_h).max(0.0);
        if self.scroll > self.max_scroll {
            self.scroll = self.max_scroll;
        }
        // Interactive scrollbar track & thumb when scrollable
        if self.max_scroll > 2.0 {
            let ratio = (view_h / content_h).clamp(0.12, 1.0);
            let thumb_h = (view_h * ratio).max(24.0);
            self.sb_view_y = view_y;
            self.sb_view_h = view_h;
            self.sb_thumb_h = thumb_h;

            let hit_w = 14.0;
            let hit_x = cw - hit_w;
            let sb_hov = ui.hit(ID_SCROLLBAR, hit_x, view_y, hit_w, view_h);
            let active = sb_hov || self.sb_dragging;
            if active {
                ui.fill(hit_x + 3.0, view_y, 8.0, view_h, 4.0, if dark { white(0x10) } else { (0, 0, 0, 0x08) });
            }
            let thumb_w = if active { 6.0 } else { 3.5 };
            let thumb_x = cw - 4.5 - thumb_w;
            let thumb_y = view_y + (view_h - thumb_h) * (self.scroll / self.max_scroll);
            let thumb_col = if self.sb_dragging {
                (ACCENT.0, ACCENT.1, ACCENT.2, 0xDC)
            } else if sb_hov {
                if dark { white(0x66) } else { (0, 0, 0, 0x48) }
            } else if dark {
                white(0x36)
            } else {
                (0, 0, 0, 0x24)
            };
            ui.fill(thumb_x, thumb_y, thumb_w, thumb_h, thumb_w / 2.0, thumb_col);
        } else {
            self.sb_view_h = 0.0;
            self.sb_dragging = false;
        }

        H
    }
}
