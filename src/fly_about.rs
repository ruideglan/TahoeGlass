//! Modern macOS (Ventura / Tahoe / Golden Gate 27.0) "Sobre este PC" vertical card
//! displaying real Windows hardware & OS information.

use std::cell::RefCell;

use tiny_skia::{
    Color, FillRule, FilterQuality, GradientStop, LinearGradient, Mask, Paint, PathBuilder,
    Pixmap, PixmapPaint, Point, SpreadMode, Stroke, Transform,
};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};
use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};

const MARGIN: f32 = 18.0;
const W_DIP: f32 = 376.0;
const H_DIP: f32 = 488.0;

const ID_CLOSE: u32 = 1;
const ID_MORE_INFO: u32 = 2;
const ID_SYS_REPORT: u32 = 3;

#[derive(Clone)]
struct SysInfo {
    pc_model: String,
    subtitle: String,
    cpu: String,
    ram_gb: f64,
    boot_disk: String,
    serial: String,
    os_line: String,
}

struct State {
    hwnd: HWND,
    dpi: f64,
    x: i32,
    y: i32,
    hover: Option<u32>,
    spots: Vec<(u32, f32, f32, f32, f32)>,
    info: SysInfo,
    screen_wp: Option<Pixmap>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Convert RGB+A to the BGRA byte order used by Win32 `Surface` / `tiny_skia`.
#[inline]
fn col(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color::from_rgba8(b, g, r, a)
}

fn reg_str(subkey: PCWSTR, value: PCWSTR) -> Option<String> {
    unsafe {
        let mut buf = [0u16; 512];
        let mut len = (buf.len() * 2) as u32;
        if RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
        .is_ok()
        {
            let n = (len as usize / 2).saturating_sub(1).min(buf.len());
            let s = String::from_utf16_lossy(&buf[..n]).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

fn read_sys_info() -> SysInfo {
    let cv = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let raw_prod = reg_str(cv, w!("ProductName")).unwrap_or_else(|| "Windows 11".into());
    let build_str = reg_str(cv, w!("CurrentBuild"))
        .or_else(|| reg_str(cv, w!("CurrentBuildNumber")))
        .unwrap_or_else(|| "22631".into());
    let build_num: u32 = build_str.parse().unwrap_or(0);
    let os_name = if build_num >= 22000 && raw_prod.contains("Windows 10") {
        raw_prod.replace("Windows 10", "Windows 11")
    } else {
        raw_prod
    };
    let os_ver = reg_str(cv, w!("DisplayVersion")).unwrap_or_else(|| "".into());

    let cpu = reg_str(
        w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
        w!("ProcessorNameString"),
    )
    .unwrap_or_else(|| "Processador x64".into())
    .split_whitespace()
    .collect::<Vec<_>>()
    .join(" ");

    let mfr = reg_str(w!("HARDWARE\\DESCRIPTION\\System\\BIOS"), w!("SystemManufacturer"))
        .unwrap_or_default();
    let prod = reg_str(w!("HARDWARE\\DESCRIPTION\\System\\BIOS"), w!("SystemProductName"))
        .unwrap_or_default();
    let pc_model = match (mfr.is_empty(), prod.is_empty()) {
        (false, false) if !prod.to_lowercase().contains(&mfr.to_lowercase()) => format!("{mfr} {prod}"),
        (_, false) => prod,
        (false, true) => mfr,
        _ => std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC Windows".into()),
    };

    let mut gpu = String::new();
    unsafe {
        let mut dd = DISPLAY_DEVICEW {
            cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        if EnumDisplayDevicesW(None, 0, &mut dd, 0).as_bool() {
            let n = dd.DeviceString.iter().position(|&c| c == 0).unwrap_or(dd.DeviceString.len());
            gpu = String::from_utf16_lossy(&dd.DeviceString[..n]).trim().to_string();
        }
    }

    let mut ms = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let ram_gb = unsafe {
        if GlobalMemoryStatusEx(&mut ms).is_ok() {
            ms.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0)
        } else {
            0.0
        }
    };

    let serial = reg_str(w!("SOFTWARE\\Microsoft\\Cryptography"), w!("MachineGuid"))
        .map(|g| g.chars().take(12).collect::<String>().to_uppercase())
        .unwrap_or_else(|| "—".into());

    let mut vol_name = [0u16; 128];
    let root: Vec<u16> = "C:\\".encode_utf16().chain(std::iter::once(0)).collect();
    let boot_disk = unsafe {
        if GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            Some(&mut vol_name),
            None,
            None,
            None,
            None,
        )
        .is_ok()
        {
            let n = vol_name.iter().position(|&c| c == 0).unwrap_or(0);
            let s = String::from_utf16_lossy(&vol_name[..n]).trim().to_string();
            if s.is_empty() { "Disco Local (C:)".into() } else { s }
        } else {
            "Disco Local (C:)".into()
        }
    };

    let subtitle = if !gpu.is_empty() {
        gpu.chars().take(34).collect()
    } else if !os_ver.is_empty() {
        format!("{os_name} · {os_ver}")
    } else {
        os_name.clone()
    };

    let os_line = format!("Golden Glass {}", crate::update::CURRENT);

    SysInfo {
        pc_model,
        subtitle,
        cpu,
        ram_gb,
        boot_disk,
        serial,
        os_line,
    }
}

pub fn open(owner: HWND) {
    let existing = STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if let Some(h) = existing {
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = SetForegroundWindow(h);
        }
        return;
    }

    let (sw, sh, dpi) = crate::dock::primary_screen();
    let s = dpi as f32;
    let pw = ((W_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let ph = ((H_DIP + 2.0 * MARGIN) * s).ceil() as i32;
    let x = ((sw * dpi) as i32 - pw) / 2;
    let y = ((sh * dpi) as i32 - ph) / 2 - (20.0 * s) as i32;

    let hinst = unsafe { GetModuleHandleW(None).unwrap() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: w!("GoldenGlassAbout"),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            w!("GoldenGlassAbout"),
            w!("Sobre este PC"),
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

    let screen_wp = gfx::wallpaper((116.0 * s).round() as u32, (74.0 * s).round() as u32);

    STATE.with(|cell| {
        *cell.borrow_mut() = Some(State {
            hwnd,
            dpi,
            x,
            y,
            hover: None,
            spots: Vec::new(),
            info: read_sys_info(),
            screen_wp,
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

fn draw_laptop(
    pm: &mut tiny_skia::PixmapMut<'_>,
    ox: f32,
    oy: f32,
    s: f32,
    wp: Option<&Pixmap>,
) {
    let lid_w = 122.0 * s;
    let lid_h = 82.0 * s;
    let lid_x = (ox + (W_DIP - 122.0) / 2.0) * s;
    let lid_y = (oy + 76.0) * s;

    // Subtle soft shadow under base
    if let Some(sh) = gfx::rrect(lid_x - 16.0 * s, lid_y + lid_h + 1.0 * s, lid_w + 32.0 * s, 9.0 * s, 4.5 * s) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(col(0, 0, 0, 0x22));
        pm.fill_path(&sh, &p, FillRule::Winding, Transform::identity(), None);
    }

    // Screen outer black bezel
    if let Some(bezel) = gfx::rrect(lid_x, lid_y, lid_w, lid_h, 6.0 * s) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(col(0x14, 0x14, 0x18, 0xFF));
        pm.fill_path(&bezel, &p, FillRule::Winding, Transform::identity(), None);
    }

    // Inner blue display (or real wallpaper clipped neatly)
    let sx = lid_x + 3.5 * s;
    let sy = lid_y + 3.5 * s;
    let sw = lid_w - 7.0 * s;
    let sh = lid_h - 8.5 * s;
    if let Some(screen) = gfx::rrect(sx, sy, sw, sh, 3.0 * s) {
        if let Some(wp_pm) = wp {
            if let Some(mut mask) = Mask::new(pm.width(), pm.height()) {
                mask.fill_path(&screen, FillRule::Winding, true, Transform::identity());
                let paint = PixmapPaint {
                    quality: FilterQuality::Bilinear,
                    ..Default::default()
                };
                pm.draw_pixmap(sx.round() as i32, sy.round() as i32, wp_pm.as_ref(), &paint, Transform::identity(), Some(&mask));
            }
        } else if let Some(grad) = LinearGradient::new(
            Point::from_xy(sx, sy),
            Point::from_xy(sx, sy + sh),
            vec![
                GradientStop::new(0.0, col(0x6B, 0xA9, 0xE5, 0xFF)),
                GradientStop::new(1.0, col(0x4D, 0x8F, 0xD6, 0xFF)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut p = Paint::default();
            p.shader = grad;
            p.anti_alias = true;
            pm.fill_path(&screen, &p, FillRule::Winding, Transform::identity(), None);
        }
    }

    // Camera notch at top center of screen
    let nw = 20.0 * s;
    let nh = 4.2 * s;
    if let Some(notch) = gfx::rrect(lid_x + (lid_w - nw) / 2.0, sy - 0.5 * s, nw, nh, 1.5 * s) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(col(0x14, 0x14, 0x18, 0xFF));
        pm.fill_path(&notch, &p, FillRule::Winding, Transform::identity(), None);
    }

    // Silver aluminum base deck
    let base_w = 148.0 * s;
    let base_h = 6.5 * s;
    let base_x = (ox + (W_DIP - 148.0) / 2.0) * s;
    let base_y = lid_y + lid_h - 1.5 * s;
    if let Some(base) = gfx::rrect(base_x, base_y, base_w, base_h, 2.5 * s) {
        if let Some(grad) = LinearGradient::new(
            Point::from_xy(base_x, base_y),
            Point::from_xy(base_x, base_y + base_h),
            vec![
                GradientStop::new(0.0, col(0xF0, 0xF0, 0xF4, 0xFF)),
                GradientStop::new(0.55, col(0xD2, 0xD4, 0xDC, 0xFF)),
                GradientStop::new(1.0, col(0x9E, 0xA2, 0xAC, 0xFF)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let mut p = Paint::default();
            p.shader = grad;
            p.anti_alias = true;
            pm.fill_path(&base, &p, FillRule::Winding, Transform::identity(), None);
        }
    }

    // Front thumb notch indent
    let ind_w = 24.0 * s;
    if let Some(ind) = gfx::rrect(base_x + (base_w - ind_w) / 2.0, base_y, ind_w, 2.2 * s, 1.0 * s) {
        let mut p = Paint::default();
        p.anti_alias = true;
        p.set_color(col(0xA4, 0xA8, 0xB2, 0xFF));
        pm.fill_path(&ind, &p, FillRule::Winding, Transform::identity(), None);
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

        let dark = crate::config::Config::load().is_dark(crate::sysctl::dark());
        let (gx, gy, gw, gh, gr) = (MARGIN * s, MARGIN * s, W_DIP * s, H_DIP * s, 18.0 * s);

        // Soft floating shadow
        if let Some((sh, sx, sy)) = gfx::rrect_shadow(gx, gy + 10.0 * s, gw, gh, gr, 16.0 * s, (0, 0, 0, if dark { 0xA8 } else { 0x3E })) {
            gfx::blit_over(&mut pm, &sh, sx.round() as i32, sy.round() as i32);
        }

        // Clean frosted card body
        let body_col = if dark { col(0x26, 0x26, 0x2C, 0xFC) } else { col(0xFC, 0xFC, 0xFD, 0xFC) };
        if let Some(p) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(body_col);
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }

        // Thin outer border + GoldenGate 27 diagonal specular rim
        if let Some(p) = gfx::rrect(gx + 0.5, gy + 0.5, gw - 1.0, gh - 1.0, gr) {
            let mut paint = Paint::default();
            paint.anti_alias = true;
            paint.set_color(if dark { col(255, 255, 255, 0x1E) } else { col(0, 0, 0, 0x16) });
            pm.stroke_path(&p, &paint, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
        }
        gfx::specular_rim(&mut pm, gx, gy, gw, gh, gr, 1.15 * s, if dark { 0x82 } else { 0xCC }, if dark { 0x38 } else { 0x6C });

        let ox = MARGIN;
        let oy = MARGIN;
        let fg = if dark { (245u8, 245u8, 248u8) } else { (34u8, 34u8, 38u8) };
        let muted = if dark { (165u8, 168u8, 178u8) } else { (128u8, 130u8, 138u8) };

        let draw_text = |pm: &mut tiny_skia::PixmapMut<'_>, text: &str, px: f32, weight: i32, rgb: (u8, u8, u8), x: f32, y: f32| {
            let f = Font { face: gfx::ui_face(), px: (px * s).round() as i32, weight };
            if let Some(t) = gfx::smooth_text_ex(text, f, rgb) {
                gfx::blit_over(pm, &t, ((ox + x) * s).round() as i32, ((oy + y) * s).round() as i32);
            }
        };
        let text_w = |text: &str, px: f32, weight: i32| -> f32 {
            let f = Font { face: gfx::ui_face(), px: (px * s).round() as i32, weight };
            gfx::smooth_text_width(text, f) as f32 / s
        };
        let fill_rr = |pm: &mut tiny_skia::PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, c: Color| {
            if let Some(p) = gfx::rrect((ox + x) * s, (oy + y) * s, w * s, h * s, r * s) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color(c);
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        };

        let mut spots = Vec::new();

        // Traffic lights (shared macOS GoldenGate 27 component; only close red is active)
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

        // Centered modern MacBook illustration
        draw_laptop(&mut pm, ox, oy, s, st.screen_wp.as_ref());

        let fit_text = |text: &str, px: f32, weight: i32, max_w: f32| -> String {
            if text_w(text, px, weight) <= max_w {
                return text.to_string();
            }
            let mut out = text.to_string();
            while !out.is_empty() {
                out.pop();
                let cand = format!("{}…", out.trim_end());
                if text_w(&cand, px, weight) <= max_w {
                    return cand;
                }
            }
            String::new()
        };

        // Centered PC name & subtitle
        let model_short = fit_text(&st.info.pc_model, 21.0, 700, W_DIP - 44.0);
        let mw = text_w(&model_short, 21.0, 700);
        draw_text(&mut pm, &model_short, 21.0, 700, fg, (W_DIP - mw) / 2.0, 198.0);

        let sub_short = fit_text(&st.info.subtitle, 11.5, 400, W_DIP - 44.0);
        let sub_w = text_w(&sub_short, 11.5, 400);
        draw_text(&mut pm, &sub_short, 11.5, 400, muted, (W_DIP - sub_w) / 2.0, 226.0);

        // Two-column specs table (right-aligned label, left-aligned value)
        let label_r = 160.0;
        let val_x = 172.0;
        let val_max_w = W_DIP - val_x - 22.0;
        let rows: [(&str, String); 5] = [
            ("Chip", fit_text(&st.info.cpu, 11.5, 400, val_max_w)),
            ("Memória", format!("{:.0} GB", st.info.ram_gb.round())),
            ("Disco de inicialização", fit_text(&st.info.boot_disk, 11.5, 400, val_max_w)),
            ("Número de série", fit_text(&st.info.serial, 11.5, 400, val_max_w)),
            ("Sistema", fit_text(&st.info.os_line, 11.5, 400, val_max_w)),
        ];
        let mut ry = 264.0;
        for (k, v) in rows {
            let kw = text_w(k, 11.5, 600);
            draw_text(&mut pm, k, 11.5, 600, fg, label_r - kw, ry);
            draw_text(&mut pm, &v, 11.5, 400, muted, val_x, ry);
            ry += 22.0;
        }

        // Rounded pill button "Mais Informações…"
        let bw = 136.0;
        let bh = 26.0;
        let bx = (W_DIP - bw) / 2.0;
        let by = 392.0;
        let btn_hov = st.hover == Some(ID_MORE_INFO);
        let btn_bg = if btn_hov {
            if dark { col(0x46, 0x46, 0x52, 0xFF) } else { col(0xE0, 0xE0, 0xE6, 0xFF) }
        } else if dark {
            col(0x38, 0x38, 0x42, 0xFF)
        } else {
            col(0xEC, 0xEC, 0xF0, 0xFF)
        };
        fill_rr(&mut pm, bx, by, bw, bh, 7.0, btn_bg);
        let bl = "Mais Informações…";
        let blw = text_w(bl, 12.0, 500);
        draw_text(&mut pm, bl, 12.0, 500, fg, bx + (bw - blw) / 2.0, by + 5.0);
        spots.push((ID_MORE_INFO, bx, by, bw, bh));

        // Footer link & caption
        let rep = "Relatório do Sistema";
        let rw = text_w(rep, 10.5, 400);
        let rx = (W_DIP - rw) / 2.0;
        let rep_rgb = if st.hover == Some(ID_SYS_REPORT) { fg } else { muted };
        draw_text(&mut pm, rep, 10.5, 400, rep_rgb, rx, 434.0);
        if let Some(ul) = tiny_skia::Rect::from_xywh((ox + rx) * s, (oy + 448.0) * s, rw * s, (1.0 * s).max(1.0)) {
            let mut p = Paint::default();
            p.set_color(col(rep_rgb.0, rep_rgb.1, rep_rgb.2, 0xAA));
            pm.fill_rect(ul, &p, Transform::identity(), None);
        }
        spots.push((ID_SYS_REPORT, rx - 4.0, 432.0, rw + 8.0, 20.0));

        let f1 = "Golden Glass · Informações do Sistema";
        let f1w = text_w(f1, 10.0, 400);
        draw_text(&mut pm, f1, 10.0, 400, muted, (W_DIP - f1w) / 2.0, 456.0);

        st.spots = spots;
        sf.present(st.hwnd, st.x, st.y);
    });
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOVE => {
            let nx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ny = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            STATE.with(|s| {
                if let Some(st) = s.borrow_mut().as_mut() {
                    st.x = nx;
                    st.y = ny;
                }
            });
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
                let hit = st
                    .spots
                    .iter()
                    .find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh)
                    .map(|t| t.0);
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
                st.spots
                    .iter()
                    .find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh)
                    .map(|t| t.0)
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
                st.spots
                    .iter()
                    .find(|&&(_, sx, sy, sw, sh)| dx >= sx && dx <= sx + sw && dy >= sy && dy <= sy + sh)
                    .map(|t| t.0)
            });
            match hit {
                Some(ID_CLOSE) => close_window(),
                Some(ID_MORE_INFO) => crate::shell::launch("ms-settings:about"),
                Some(ID_SYS_REPORT) => crate::shell::launch("msinfo32.exe"),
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
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
