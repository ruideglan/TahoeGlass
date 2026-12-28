//! Expanded Dynamic Island popup for Golden Glass:
//! Left side: Media artwork, title/artist, live animated waveform, timeline scrubber, Prev/Play-Pause/Next/Collapse.
//! Right side: "Água" hydration tracker (8 cups/day, persisted in %LOCALAPPDATA%\MacDock\water.json) + "Bebi" button.
//! Bottom: Clickable Spotlight search pill.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

const MARGIN: f32 = 16.0;
const W_DIP: f32 = 468.0;
const H_DIP: f32 = 196.0;
const WM_ISLAND_DATA: u32 = WM_APP + 52;
const TIMER_ANIM: usize = 1;

const ID_PREV: u32 = 1;
const ID_PLAY: u32 = 2;
const ID_NEXT: u32 = 3;
const ID_COLLAPSE: u32 = 4;
const ID_DRINK: u32 = 5;
const ID_WATER_RESET: u32 = 6;
const ID_SEARCH: u32 = 7;

#[derive(Default, Clone)]
struct MediaInfo {
    title: String,
    artist: String,
    playing: bool,
    pos_sec: f64,
    dur_sec: f64,
    art: Option<Pixmap>,
}

struct Shared {
    media: Option<MediaInfo>,
    cups: u8,
    phase: f32,
}

struct State {
    hwnd: HWND,
    dpi: f64,
    x: i32,
    y: i32,
    shared: Arc<Mutex<Shared>>,
    hover: Option<u32>,
    spots: Vec<(u32, f32, f32, f32, f32)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn water_path() -> String {
    format!("{}\\MacDock\\water.json", std::env::var("LOCALAPPDATA").unwrap_or_default())
}

fn today_key() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
}

pub fn load_water_cups() -> u8 {
    let Ok(raw) = std::fs::read_to_string(water_path()) else { return 0 };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return 0 };
    if v["date"].as_str() == Some(&today_key()) {
        v["cups"].as_u64().unwrap_or(0).min(8) as u8
    } else {
        0
    }
}

fn save_water_cups(cups: u8) {
    let path = water_path();
    if let Some(p) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let val = serde_json::json!({ "date": today_key(), "cups": cups.min(8) });
    let _ = std::fs::write(path, val.to_string());
}

fn read_gsmtc(prev: Option<&MediaInfo>) -> Option<MediaInfo> {
    let mgr = Manager::RequestAsync().and_then(|o| o.get()).ok()?;
    let s = mgr.GetCurrentSession().ok()?;
    let p = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let title = p.Title().ok()?.to_string();
    if title.trim().is_empty() {
        return None;
    }
    let mut artist = p.Artist().map(|a| a.to_string()).unwrap_or_default();
    if artist.is_empty() {
        let id = s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default();
        artist = crate::shell::friendly_name(None, Some(&id), &id);
    }
    let playing = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|x| x == Playback::Playing);
    let (pos_sec, dur_sec) = s
        .GetTimelineProperties()
        .ok()
        .map(|tl| {
            let pos = tl.Position().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0).max(0.0);
            let end = tl.EndTime().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0).max(0.0);
            (pos, end)
        })
        .unwrap_or((0.0, 0.0));
    let same = prev.is_some_and(|m| m.title == title);
    let art = if same {
        prev.and_then(|m| m.art.clone())
    } else {
        (|| -> Option<Pixmap> {
            let stream = p.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
            let size = stream.Size().ok()? as u32;
            if size == 0 || size > 8 << 20 {
                return None;
            }
            let r = DataReader::CreateDataReader(&stream).ok()?;
            r.LoadAsync(size).ok()?.get().ok()?;
            let mut buf = vec![0u8; size as usize];
            r.ReadBytes(&mut buf).ok()?;
            gfx::image_bytes(&buf, 128)
        })()
    };
    Some(MediaInfo { title, artist, playing, pos_sec, dur_sec, art })
}

fn send_media_cmd(cmd: u32) {
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        if let Ok(mgr) = Manager::RequestAsync().and_then(|o| o.get()) {
            if let Ok(s) = mgr.GetCurrentSession() {
                let _ = match cmd {
                    ID_PREV => s.TrySkipPreviousAsync(),
                    ID_NEXT => s.TrySkipNextAsync(),
                    _ => s.TryTogglePlayPauseAsync(),
                }
                .and_then(|o| o.get());
            }
        }
    });
}

pub fn toggle(owner: HWND, center_x_px: i32, top_px: i32) {
    let existing = STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if existing.is_some() {
        close_window();
        return;
    }
    open(owner, center_x_px, top_px);
}

fn open(owner: HWND, center_x_px: i32, top_px: i32) {
    let (sw, _sh, dpi) = crate::dock::primary_screen();
    let s = dpi as f32;
    let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let ph = ((H_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let max_x = ((sw * dpi) as i32 - pw - (4.0 * s) as i32).max(0);
    let x = (center_x_px - pw / 2).clamp(0, max_x);
    let y = (top_px - (MARGIN * s) as i32 + (2.0 * s) as i32).max(0);

    let hinst = unsafe { GetModuleHandleW(None).unwrap() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: w!("GoldenGlassIsland"),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("GoldenGlassIsland"),
            w!("Dynamic Island"),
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
        media: None,
        cups: load_water_cups(),
        phase: 0.0,
    }));

    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            hwnd,
            dpi,
            x,
            y,
            shared: shared.clone(),
            hover: None,
            spots: Vec::new(),
        });
    });

    // Fetch media immediately on background thread
    let h_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let m = read_gsmtc(None);
        if let Ok(mut g) = shared.lock() {
            g.media = m;
        }
        unsafe {
            let _ = PostMessageW(HWND(h_raw as *mut _), WM_ISLAND_DATA, WPARAM(0), LPARAM(0));
        }
    });

    render();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetTimer(hwnd, TIMER_ANIM, 100, None);
    }
}

fn close_window() {
    let h = STATE.with(|s| s.borrow_mut().take().map(|st| st.hwnd));
    if let Some(hwnd) = h {
        unsafe {
            let _ = KillTimer(hwnd, TIMER_ANIM);
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn fmt_time(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m}:{s:02}")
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

        let (gx, gy, gw, gh, gr) = (MARGIN * s, MARGIN * s, W_DIP * s, H_DIP * s, 26.0 * s);
        if let Some((sh, sx, sy)) = gfx::rrect_shadow(gx, gy + 8.0 * s, gw, gh, gr, 14.0 * s, (0, 0, 0, 0x92)) {
            gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
        }

        // Sleek obsidian Dynamic Island body
        if let Some(path) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color_rgba8(18, 16, 15, 0xF5); // BGRA deep obsidian
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }
        gfx::specular_rim(&mut pm, gx, gy, gw, gh, gr, 1.15 * s, 0x58, 0x26);

        let (media, cups, phase) = {
            let g = st.shared.lock().unwrap();
            (g.media.clone(), g.cups, g.phase)
        };

        let ox = MARGIN;
        let oy = MARGIN;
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

        // Vertical divider between Media (left) and Água (right)
        let div_x = 308.0;
        fill_rr(&mut pm, div_x, 20.0, 1.0, 118.0, 0.5, (255, 255, 255, 0x1E));

        // ---- Left: Media artwork + metadata + waveform
        let (ax, ay, art_sz) = (20.0, 18.0, 56.0);
        fill_rr(&mut pm, ax, ay, art_sz, art_sz, 13.0, (0x52, 0x42, 0x36, 0xFF));
        if let Some(m) = &media {
            if let Some(art) = &m.art {
                let scale_x = art_sz * s / art.width() as f32;
                let scale_y = art_sz * s / art.height() as f32;
                let paint = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
                let tf = Transform::from_scale(scale_x, scale_y).post_translate((ox + ax) * s, (oy + ay) * s);
                pm.draw_pixmap(0, 0, art.as_ref(), &paint, tf, None);
            } else {
                let gf = Font { face: gfx::ICONS, px: (24.0 * s).round() as i32, weight: 400 };
                if let Some(t) = gfx::text_ex("\u{E8D6}", gf, (240, 240, 245)) {
                    gfx::blit_over(&mut pm, &t, ((ox + ax + art_sz / 2.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + ay + art_sz / 2.0) * s - t.height() as f32 / 2.0).round() as i32);
                }
            }
            let title_cut = if m.title.chars().count() > 22 { format!("{}…", m.title.chars().take(21).collect::<String>()) } else { m.title.clone() };
            let artist_cut = if m.artist.chars().count() > 24 { format!("{}…", m.artist.chars().take(23).collect::<String>()) } else { m.artist.clone() };
            draw_text(&mut pm, &title_cut, 14.0, 700, (255, 255, 255), 88.0, 27.0);
            draw_text(&mut pm, &artist_cut, 12.0, 400, (175, 178, 188), 88.0, 48.0);
        } else {
            let gf = Font { face: gfx::ICONS, px: (24.0 * s).round() as i32, weight: 400 };
            if let Some(t) = gfx::text_ex("\u{E8D6}", gf, (180, 182, 190)) {
                gfx::blit_over(&mut pm, &t, ((ox + ax + art_sz / 2.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + ay + art_sz / 2.0) * s - t.height() as f32 / 2.0).round() as i32);
            }
            draw_text(&mut pm, "Nada reproduzindo", 14.0, 600, (240, 240, 246), 88.0, 30.0);
            draw_text(&mut pm, "Abra um player de áudio", 11.5, 400, (150, 154, 166), 88.0, 50.0);
        }

        // Smooth waveform (right of track title)
        let playing = media.as_ref().is_some_and(|m| m.playing);
        let mut wave = PathBuilder::new();
        let (wx, wy, ww) = (242.0, 46.0, 48.0);
        for i in 0..=24 {
            let t = i as f32 / 24.0;
            let amp = if playing { 3.5 * (t * std::f32::consts::PI).sin() } else { 0.4 };
            let px = (ox + wx + t * ww) * s;
            let py = (oy + wy + amp * (t * 10.0 + phase).sin()) * s;
            if i == 0 { wave.move_to(px, py); } else { wave.line_to(px, py); }
        }
        if let Some(p) = wave.finish() {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color_rgba8(255, 255, 255, if playing { 0xE8 } else { 0x60 });
            let stroke = Stroke { width: 1.8 * s, line_cap: LineCap::Round, ..Default::default() };
            pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
        }

        // Timeline scrubber bar
        let (pos, dur) = media.as_ref().map(|m| (m.pos_sec, m.dur_sec)).unwrap_or((0.0, 0.0));
        let frac = if dur > 0.5 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        draw_text(&mut pm, &fmt_time(pos), 10.5, 400, (170, 174, 184), 20.0, 86.0);
        let rem = if dur > pos { format!("-{}", fmt_time(dur - pos)) } else { "-0:00".into() };
        draw_text(&mut pm, &rem, 10.5, 400, (170, 174, 184), 260.0, 86.0);

        let (sx, sy, sw) = (56.0, 91.0, 196.0);
        fill_rr(&mut pm, sx, sy, sw, 4.0, 2.0, (255, 255, 255, 0x38));
        fill_rr(&mut pm, sx, sy, (sw * frac).max(4.0), 4.0, 2.0, (255, 255, 255, 0xF0));
        let kx = sx + sw * frac;
        fill_rr(&mut pm, kx - 5.0, sy - 3.0, 10.0, 10.0, 5.0, (255, 255, 255, 0xFF));

        // Large transport buttons: Prev, Play/Pause, Next, Collapse (^)
        let btn_y = 108.0;
        let btns = [
            (ID_PREV, 86.0, '\u{E892}', 18.0),
            (ID_PLAY, 140.0, if playing { '\u{E769}' } else { '\u{E768}' }, 22.0),
            (ID_NEXT, 194.0, '\u{E893}', 18.0),
            (ID_COLLAPSE, 248.0, '\u{E70E}', 13.0),
        ];
        for (id, bx, glyph, gsz) in btns {
            let hov = st.hover == Some(id);
            if hov {
                fill_rr(&mut pm, bx, btn_y, 38.0, 32.0, 10.0, (255, 255, 255, 0x24));
            }
            let gf = Font { face: gfx::ICONS, px: (gsz * s).round() as i32, weight: 400 };
            if let Some(t) = gfx::text_ex(&glyph.to_string(), gf, (255, 255, 255)) {
                gfx::blit_over(&mut pm, &t, ((ox + bx + 19.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + btn_y + 16.0) * s - t.height() as f32 / 2.0).round() as i32);
            }
            spots.push((id, bx, btn_y, 38.0, 32.0));
        }

        // ---- Right: "Água" hydration tracker (8 cups/day)
        let rx = 324.0;
        let drop_f = Font { face: gfx::ICONS, px: (13.0 * s).round() as i32, weight: 400 };
        if let Some(t) = gfx::text_ex("\u{EB42}", drop_f, (48, 176, 255)) {
            gfx::blit_over(&mut pm, &t, ((ox + rx) * s).round() as i32, ((oy + 19.0) * s).round() as i32);
        }
        draw_text(&mut pm, "Água", 13.0, 600, (255, 255, 255), rx + 18.0, 18.0);

        let cups_lbl = format!("{cups} de 8 copos");
        draw_text(&mut pm, &cups_lbl, 13.5, 700, (255, 255, 255), rx, 56.0);

        // 8 square water cup blocks
        for i in 0..8u8 {
            let filled = i < cups;
            let bx = rx + i as f32 * 16.0;
            fill_rr(
                &mut pm,
                bx,
                78.0,
                12.5,
                12.5,
                3.5,
                if filled { (0xFF, 0xB8, 0x32, 0xFF) } else { (255, 255, 255, 0x24) }, // BGRA bright sky blue
            );
        }

        // White rounded "Bebi" button (or "Zerar" when at 8/8)
        let btn_lbl = if cups >= 8 { "Zerar" } else { "Bebi" };
        let btn_id = if cups >= 8 { ID_WATER_RESET } else { ID_DRINK };
        let drink_hov = st.hover == Some(btn_id);
        fill_rr(&mut pm, rx, 108.0, 126.0, 30.0, 15.0, if drink_hov { (235, 238, 245, 0xFF) } else { (255, 255, 255, 0xFF) });
        let tw = gfx::smooth_text_width(btn_lbl, Font { face: gfx::ui_face(), px: (12.5 * s).round() as i32, weight: 700 }) / s as f64;
        draw_text(&mut pm, btn_lbl, 12.5, 700, (18, 18, 24), rx + (126.0 - tw as f32) / 2.0, 115.0);
        spots.push((btn_id, rx, 108.0, 126.0, 30.0));

        // ---- Bottom Spotlight Search Bar pill
        let sb_x = 18.0;
        let sb_y = H_DIP - 42.0;
        let sb_w = W_DIP - 36.0;
        let sb_h = 30.0;
        let sh_hov = st.hover == Some(ID_SEARCH);
        fill_rr(&mut pm, sb_x, sb_y, sb_w, sb_h, 15.0, (255, 255, 255, if sh_hov { 0x24 } else { 0x14 }));
        let sf_icon = Font { face: gfx::ICONS, px: (12.0 * s).round() as i32, weight: 400 };
        if let Some(t) = gfx::text_ex("\u{E721}", sf_icon, (170, 174, 184)) {
            gfx::blit_over(&mut pm, &t, ((ox + sb_x + 12.0) * s).round() as i32, ((oy + sb_y + 9.0) * s).round() as i32);
        }
        draw_text(&mut pm, "Pesquisar apps, arquivos ou comandos…", 12.0, 400, (165, 169, 180), sb_x + 32.0, sb_y + 7.0);
        spots.push((ID_SEARCH, sb_x, sb_y, sb_w, sb_h));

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
        WM_TIMER if wparam.0 == TIMER_ANIM => {
            let needs_redraw = STATE.with(|s| {
                let g = s.borrow();
                let Some(st) = g.as_ref() else { return false };
                let mut sh = st.shared.lock().unwrap();
                if sh.media.as_ref().is_some_and(|m| m.playing) {
                    sh.phase += 0.35;
                    if let Some(m) = sh.media.as_mut() {
                        m.pos_sec += 0.1;
                    }
                    true
                } else {
                    false
                }
            });
            if needs_redraw {
                render();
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
                Some(ID_COLLAPSE) => close_window(),
                Some(ID_PREV) | Some(ID_PLAY) | Some(ID_NEXT) => {
                    let cmd = hit.unwrap();
                    send_media_cmd(cmd);
                    if cmd == ID_PLAY {
                        STATE.with(|s| {
                            if let Some(st) = s.borrow().as_ref() {
                                if let Some(m) = st.shared.lock().unwrap().media.as_mut() {
                                    m.playing = !m.playing;
                                }
                            }
                        });
                        render();
                    }
                    let shared = STATE.with(|s| s.borrow().as_ref().map(|st| st.shared.clone()));
                    let h_raw = hwnd.0 as isize;
                    if let Some(sh) = shared {
                        std::thread::spawn(move || {
                            std::thread::sleep(std::time::Duration::from_millis(320));
                            unsafe {
                                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                            }
                            let prev = sh.lock().unwrap().media.clone();
                            let next = read_gsmtc(prev.as_ref());
                            sh.lock().unwrap().media = next;
                            unsafe {
                                let _ = PostMessageW(HWND(h_raw as *mut _), WM_ISLAND_DATA, WPARAM(0), LPARAM(0));
                            }
                        });
                    }
                }
                Some(ID_DRINK) => {
                    STATE.with(|s| {
                        if let Some(st) = s.borrow().as_ref() {
                            let mut sh = st.shared.lock().unwrap();
                            sh.cups = (sh.cups + 1).min(8);
                            save_water_cups(sh.cups);
                        }
                    });
                    render();
                }
                Some(ID_WATER_RESET) => {
                    STATE.with(|s| {
                        if let Some(st) = s.borrow().as_ref() {
                            let mut sh = st.shared.lock().unwrap();
                            sh.cups = 0;
                            save_water_cups(0);
                        }
                    });
                    render();
                }
                Some(ID_SEARCH) => {
                    close_window();
                    crate::push(crate::Ev::Bar(HWND::default(), crate::menubar::BarEv::SpotlightShortcut));
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_ISLAND_DATA => {
            render();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
