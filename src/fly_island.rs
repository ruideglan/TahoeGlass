//! Expanded Dynamic Island popup for Golden Glass:
//! Top: Media artwork, title/artist, live animated waveform, timeline scrubber, Prev/Play-Pause/Next/Collapse.
//! Bottom: Inline app search right inside the Dynamic Island (no Spotlight popup).
//! Opens strictly on the monitor where it was clicked.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use windows::core::w;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

const MARGIN: f32 = 16.0;
const W_DIP: f32 = 420.0;
const H_BASE_DIP: f32 = 186.0;
const WM_ISLAND_DATA: u32 = WM_APP + 52;
const TIMER_ANIM: usize = 1;

const ID_PREV: u32 = 1;
const ID_PLAY: u32 = 2;
const ID_NEXT: u32 = 3;
const ID_COLLAPSE: u32 = 4;
const ID_SEARCH: u32 = 7;
const ID_RESULT: u32 = 20; // 20..24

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
    phase: f32,
}

struct State {
    hwnd: HWND,
    dpi: f64,
    x: i32,
    y: i32,
    mon_left: i32,
    mon_right: i32,
    shared: Arc<Mutex<Shared>>,
    hover: Option<u32>,
    spots: Vec<(u32, f32, f32, f32, f32)>,
    query: String,
    search_focus: bool,
    results: Vec<(String, String)>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn fmt_time(sec: f64) -> String {
    let s = sec.max(0.0).floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn decode_thumbnail(raw: &[u8]) -> Option<Pixmap> {
    gfx::image_bytes(raw, 128)
}

fn read_gsmtc(prev: Option<&MediaInfo>) -> Option<MediaInfo> {
    let mgr = Manager::RequestAsync().ok()?.get().ok()?;
    let session = mgr.GetCurrentSession().ok()?;
    let props = session.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let title = props.Title().map(|s| s.to_string_lossy()).unwrap_or_default();
    let artist = props.Artist().map(|s| s.to_string_lossy()).unwrap_or_default();
    let playing = session
        .GetPlaybackInfo()
        .ok()
        .and_then(|p| p.PlaybackStatus().ok())
        .is_some_and(|st| st == Playback::Playing);

    let (pos_sec, dur_sec) = session
        .GetTimelineProperties()
        .ok()
        .map(|tl| {
            let p = tl.Position().ok().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
            let e = tl.EndTime().ok().map(|t| t.Duration as f64 / 10_000_000.0).unwrap_or(0.0);
            (p, e)
        })
        .unwrap_or((0.0, 0.0));

    let reuse_art = prev.is_some_and(|p| p.title == title && p.artist == artist && p.art.is_some());
    let art = if reuse_art {
        prev.and_then(|p| p.art.clone())
    } else {
        props
            .Thumbnail()
            .ok()
            .and_then(|th| th.OpenReadAsync().ok()?.get().ok())
            .and_then(|stream| {
                let sz = stream.Size().ok()? as usize;
                if sz == 0 || sz > 4_000_000 {
                    return None;
                }
                let reader = DataReader::CreateDataReader(&stream).ok()?;
                let _ = reader.LoadAsync(sz as u32).ok()?.get().ok()?;
                let mut buf = vec![0u8; sz];
                let _ = reader.ReadBytes(&mut buf);
                decode_thumbnail(&buf)
            })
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
    let dpi = crate::dock::primary_screen().2;
    let s = dpi as f32;
    // Pick the exact monitor containing the clicked menu bar / island anchor
    let (mon_left, mon_right) = unsafe {
        let hm = MonitorFromPoint(POINT { x: center_x_px, y: top_px.max(0) }, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(hm, &mut mi).as_bool() {
            (mi.rcMonitor.left, mi.rcMonitor.right)
        } else {
            (0, GetSystemMetrics(SM_CXSCREEN))
        }
    };
    let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let ph = ((H_BASE_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let x = (center_x_px - pw / 2)
        .min(mon_right - pw - (6.0 * s) as i32)
        .max(mon_left + (6.0 * s) as i32);
    let y = top_px - (MARGIN * s) as i32 + (2.0 * s) as i32;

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

    // Warm app catalog for instant inline search
    crate::launchpad::refresh();

    let shared = Arc::new(Mutex::new(Shared {
        media: None,
        phase: 0.0,
    }));

    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            hwnd,
            dpi,
            x,
            y,
            mon_left,
            mon_right,
            shared: shared.clone(),
            hover: None,
            spots: Vec::new(),
            query: String::new(),
            search_focus: false,
            results: Vec::new(),
        });
    });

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

fn render() {
    STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(st) = guard.as_mut() else { return };
        let s = st.dpi as f32;
        let h_dip = H_BASE_DIP + if st.results.is_empty() { 0.0 } else { st.results.len() as f32 * 30.0 + 10.0 };
        let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as u32;
        let ph = ((h_dip + 2.0 * MARGIN) * s).ceil() as u32;
        let Some(mut sf) = Surface::new(pw, ph) else { return };
        let Some(mut pm) = Pixmap::new(pw, ph) else { return };

        let (ox, oy) = (MARGIN, MARGIN);
        let (gx, gy, gw, gh, gr) = (ox * s, oy * s, W_DIP * s, h_dip * s, 26.0 * s);

        if let Some((sh, sx, sy)) = gfx::rrect_shadow(gx, gy + 8.0 * s, gw, gh, gr, 16.0 * s, (0, 0, 0, 0xA0)) {
            gfx::blit_over(&mut pm.as_mut(), &sh, sx.round() as i32, sy.round() as i32);
        }
        if let Some(body) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut paint = Paint::default();
            paint.set_color(Color::from_rgba8(16, 16, 20, 0xF8));
            paint.anti_alias = true;
            pm.fill_path(&body, &paint, FillRule::Winding, Transform::identity(), None);
        }
        gfx::specular_rim(&mut pm.as_mut(), gx, gy, gw, gh, gr, 1.0 * s, 0x52, 0x20);

        let fill_rr = |pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, c: (u8, u8, u8, u8)| {
            if let Some(path) = gfx::rrect((ox + x) * s, (oy + y) * s, w * s, h * s, r * s) {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(c.0, c.1, c.2, c.3));
                paint.anti_alias = true;
                pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        };

        let draw_text = |pm: &mut Pixmap, txt: &str, size: f32, weight: i32, col: (u8, u8, u8), x: f32, y: f32| {
            let f = Font { face: gfx::ui_face(), px: (size * s).round() as i32, weight };
            if let Some(t) = gfx::text_ex(txt, f, col) {
                gfx::blit_over(&mut pm.as_mut(), &t, ((ox + x) * s).round() as i32, ((oy + y) * s).round() as i32);
            }
        };

        let (media, phase) = {
            let sh = st.shared.lock().unwrap();
            (sh.media.clone(), sh.phase)
        };
        let mut spots = Vec::new();

        // Full-width Media player
        let art_sz = 52.0;
        let ax = 18.0;
        let ay = 18.0;
        if let Some(ref m) = media {
            if let Some(ref art) = m.art {
                if let Some(clip) = gfx::rrect((ox + ax) * s, (oy + ay) * s, art_sz * s, art_sz * s, 12.0 * s) {
                    let mut mask = tiny_skia::Mask::new(pw, ph).unwrap();
                    mask.fill_path(&clip, FillRule::Winding, true, Transform::identity());
                    let sc = (art_sz * s / art.width() as f32).max(art_sz * s / art.height() as f32);
                    let dx = (ox + ax) * s + (art_sz * s - art.width() as f32 * sc) / 2.0;
                    let dy = (oy + ay) * s + (art_sz * s - art.height() as f32 * sc) / 2.0;
                    pm.draw_pixmap(0, 0, art.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::from_row(sc, 0.0, 0.0, sc, dx, dy), Some(&mask));
                }
            } else {
                fill_rr(&mut pm, ax, ay, art_sz, art_sz, 12.0, (0x2A, 0x2A, 0x36, 0xFF));
                let gf = Font { face: gfx::ICONS, px: (22.0 * s).round() as i32, weight: 400 };
                if let Some(t) = gfx::text_ex("\u{E8D6}", gf, (200, 200, 212)) {
                    gfx::blit_over(&mut pm.as_mut(), &t, ((ox + ax + art_sz / 2.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + ay + art_sz / 2.0) * s - t.height() as f32 / 2.0).round() as i32);
                }
            }
        } else {
            fill_rr(&mut pm, ax, ay, art_sz, art_sz, 12.0, (0x24, 0x24, 0x2E, 0xFF));
            let gf = Font { face: gfx::ICONS, px: (22.0 * s).round() as i32, weight: 400 };
            if let Some(t) = gfx::text_ex("\u{E8D6}", gf, (160, 160, 175)) {
                gfx::blit_over(&mut pm.as_mut(), &t, ((ox + ax + art_sz / 2.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + ay + art_sz / 2.0) * s - t.height() as f32 / 2.0).round() as i32);
            }
        }

        let (title, artist, playing, pos, dur) = media
            .as_ref()
            .map(|m| (m.title.as_str(), m.artist.as_str(), m.playing, m.pos_sec, m.dur_sec))
            .unwrap_or(("Sem mídia reproduzindo", "Reproduza áudio para controlar aqui", false, 0.0, 0.0));
        let title_trim: String = title.chars().take(32).collect();
        let artist_trim: String = artist.chars().take(36).collect();
        draw_text(&mut pm, &title_trim, 14.0, 700, (255, 255, 255), 82.0, 20.0);
        draw_text(&mut pm, &artist_trim, 12.0, 400, (170, 172, 182), 82.0, 40.0);

        // Live waveform on top-right
        let bar_colors = [(0x5A, 0x45, 0xFF), (0x6B, 0x4E, 0xFF), (0x85, 0x5C, 0xFF), (0xB0, 0x7A, 0xFF), (0x75, 0x52, 0xFF)];
        for (i, col) in bar_colors.iter().enumerate() {
            let amp = if playing { 0.35 + 0.65 * ((phase * 3.8 + i as f32 * 1.1).sin().abs()) } else { 0.28 };
            let bh = 4.0 + amp * 16.0;
            let bx = W_DIP - 46.0 + i as f32 * 5.0;
            let by = 34.0 - bh / 2.0;
            let mut pb = PathBuilder::new();
            pb.move_to((ox + bx) * s, (oy + by) * s);
            pb.line_to((ox + bx) * s, (oy + by + bh) * s);
            if let Some(p) = pb.finish() {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(col.2, col.1, col.0, 0xFF));
                paint.anti_alias = true;
                let stroke = Stroke { width: 2.6 * s, line_cap: LineCap::Round, ..Default::default() };
                pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }

        // Timeline scrubber spanning full width
        let tl_y = 84.0;
        let tl_x = 56.0;
        let tl_w = W_DIP - 112.0;
        draw_text(&mut pm, &fmt_time(pos), 10.5, 500, (160, 162, 174), 18.0, tl_y - 6.0);
        fill_rr(&mut pm, tl_x, tl_y, tl_w, 4.0, 2.0, (255, 255, 255, 0x26));
        let frac = if dur > 0.5 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        if frac > 0.005 {
            fill_rr(&mut pm, tl_x, tl_y, (tl_w * frac).max(4.0), 4.0, 2.0, (255, 255, 255, 0xF0));
        }
        draw_text(&mut pm, &fmt_time(dur), 10.5, 500, (160, 162, 174), W_DIP - 46.0, tl_y - 6.0);

        // Transport controls centered
        let btn_y = 100.0;
        let btns = [
            (ID_PREV, 118.0, '\u{E892}', 18.0),
            (ID_PLAY, 172.0, if playing { '\u{E769}' } else { '\u{E768}' }, 22.0),
            (ID_NEXT, 226.0, '\u{E893}', 18.0),
            (ID_COLLAPSE, 280.0, '\u{E70E}', 13.0),
        ];
        for (id, bx, glyph, gsz) in btns {
            if st.hover == Some(id) {
                fill_rr(&mut pm, bx, btn_y, 38.0, 32.0, 10.0, (255, 255, 255, 0x24));
            }
            let gf = Font { face: gfx::ICONS, px: (gsz * s).round() as i32, weight: 400 };
            if let Some(t) = gfx::text_ex(&glyph.to_string(), gf, (255, 255, 255)) {
                gfx::blit_over(&mut pm.as_mut(), &t, ((ox + bx + 19.0) * s - t.width() as f32 / 2.0).round() as i32, ((oy + btn_y + 16.0) * s - t.height() as f32 / 2.0).round() as i32);
            }
            spots.push((id, bx, btn_y, 38.0, 32.0));
        }

        // Inline app search bar inside the Dynamic Island
        let sb_x = 18.0;
        let sb_y = 142.0;
        let sb_w = W_DIP - 36.0;
        let sb_h = 32.0;
        let sh_hov = st.hover == Some(ID_SEARCH);
        fill_rr(&mut pm, sb_x, sb_y, sb_w, sb_h, 16.0, (255, 255, 255, if st.search_focus { 0x28 } else if sh_hov { 0x20 } else { 0x14 }));
        if st.search_focus {
            if let Some(p) = gfx::rrect((ox + sb_x) * s, (oy + sb_y) * s, sb_w * s, sb_h * s, 16.0 * s) {
                let mut paint = Paint::default();
                paint.set_color(Color::from_rgba8(0xFF, 0x84, 0x0A, 0xD0)); // BGRA accent blue
                paint.anti_alias = true;
                let stroke = Stroke { width: 1.2 * s, ..Default::default() };
                pm.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        let sf_icon = Font { face: gfx::ICONS, px: (12.0 * s).round() as i32, weight: 400 };
        if let Some(t) = gfx::text_ex("\u{E721}", sf_icon, (180, 184, 194)) {
            gfx::blit_over(&mut pm.as_mut(), &t, ((ox + sb_x + 12.0) * s).round() as i32, ((oy + sb_y + 10.0) * s).round() as i32);
        }
        if st.query.is_empty() && !st.search_focus {
            draw_text(&mut pm, "Pesquisar apps aqui…", 12.0, 400, (165, 169, 180), sb_x + 32.0, sb_y + 8.0);
        } else {
            let shown = if st.search_focus { format!("{}|", st.query) } else { st.query.clone() };
            draw_text(&mut pm, &shown, 12.0, 500, (245, 246, 250), sb_x + 32.0, sb_y + 8.0);
        }
        spots.push((ID_SEARCH, sb_x, sb_y, sb_w, sb_h));

        // Search results directly inside the expanded Dynamic Island
        let mut ry = sb_y + sb_h + 8.0;
        for (idx, (name, _spec)) in st.results.iter().enumerate() {
            let id = ID_RESULT + idx as u32;
            if st.hover == Some(id) {
                fill_rr(&mut pm, sb_x, ry, sb_w, 28.0, 8.0, (255, 255, 255, 0x1E));
            }
            let gf = Font { face: gfx::ICONS, px: (12.0 * s).round() as i32, weight: 400 };
            if let Some(t) = gfx::text_ex("\u{E71D}", gf, (140, 180, 255)) {
                gfx::blit_over(&mut pm.as_mut(), &t, ((ox + sb_x + 12.0) * s).round() as i32, ((oy + ry + 8.0) * s).round() as i32);
            }
            let n_trim: String = name.chars().take(44).collect();
            draw_text(&mut pm, &n_trim, 12.0, 500, (240, 242, 248), sb_x + 32.0, ry + 6.0);
            spots.push((id, sb_x, ry, sb_w, 28.0));
            ry += 30.0;
        }

        // Keep horizontally inside the owning monitor if resized
        let x = st.x.min(st.mon_right - pw as i32 - (6.0 * s) as i32).max(st.mon_left + (6.0 * s) as i32);
        st.x = x;
        st.spots = spots;
        let src = &pm.data()[..(pw * ph * 4) as usize];
        sf.bytes().copy_from_slice(src);
        sf.present(st.hwnd, st.x, st.y);
    });
}

fn update_results(st: &mut State) {
    st.results = crate::launchpad::search_apps(&st.query, 4);
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if wparam.0 == 0 {
                close_window();
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = char::from_u32(wparam.0 as u32);
            let mut launch_spec: Option<String> = None;
            let mut should_render = false;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    if let Some(c) = ch {
                        match c {
                            '\u{8}' => {
                                st.query.pop();
                                st.search_focus = true;
                                update_results(st);
                                should_render = true;
                            }
                            '\r' | '\n' => {
                                if let Some((_, spec)) = st.results.first() {
                                    launch_spec = Some(spec.clone());
                                }
                            }
                            '\u{1b}' => {
                                if !st.query.is_empty() {
                                    st.query.clear();
                                    st.results.clear();
                                    should_render = true;
                                } else {
                                    drop(s);
                                    close_window();
                                    return;
                                }
                            }
                            k if !k.is_control() && st.query.chars().count() < 40 => {
                                st.search_focus = true;
                                st.query.push(k);
                                update_results(st);
                                should_render = true;
                            }
                            _ => {}
                        }
                    }
                }
            });
            if let Some(spec) = launch_spec {
                close_window();
                crate::shell::launch(&spec);
            } else if should_render {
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
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM {
                STATE.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        if let Ok(mut sh) = st.shared.lock() {
                            sh.phase += 0.14;
                            if let Some(m) = sh.media.as_mut() {
                                if m.playing && m.dur_sec > 0.0 && m.pos_sec < m.dur_sec {
                                    m.pos_sec = (m.pos_sec + 0.1).min(m.dur_sec);
                                }
                            }
                        }
                    }
                });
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
                let dip_x = x / st.dpi as f32 - MARGIN;
                let dip_y = y / st.dpi as f32 - MARGIN;
                let hit = st
                    .spots
                    .iter()
                    .find(|&&(_, bx, by, bw, bh)| dip_x >= bx && dip_x <= bx + bw && dip_y >= by && dip_y <= by + bh)
                    .map(|&(id, ..)| id);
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
                let dip_x = x / st.dpi as f32 - MARGIN;
                let dip_y = y / st.dpi as f32 - MARGIN;
                st.spots
                    .iter()
                    .find(|&&(_, bx, by, bw, bh)| dip_x >= bx && dip_x <= bx + bw && dip_y >= by && dip_y <= by + bh)
                    .map(|&(id, ..)| id)
            });
            match hit {
                Some(ID_COLLAPSE) => close_window(),
                Some(ID_PREV | ID_PLAY | ID_NEXT) => {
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
                Some(ID_SEARCH) => {
                    STATE.with(|s| {
                        if let Some(st) = s.borrow_mut().as_mut() {
                            st.search_focus = true;
                        }
                    });
                    render();
                }
                Some(id) if (ID_RESULT..ID_RESULT + 4).contains(&id) => {
                    let spec = STATE.with(|s| {
                        let g = s.borrow();
                        let st = g.as_ref()?;
                        st.results.get((id - ID_RESULT) as usize).map(|(_, sp)| sp.clone())
                    });
                    if let Some(sp) = spec {
                        close_window();
                        crate::shell::launch(&sp);
                    }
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
