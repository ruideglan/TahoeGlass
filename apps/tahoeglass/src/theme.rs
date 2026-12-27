use tahoeglass_config::ThemeMode;

#[derive(Clone, Copy)]
pub struct Palette {
    pub glass_bg: u32,      // COLORREF 0x00BBGGRR
    pub glass_card: u32,
    pub pill_bg: u32,
    pub pill_active: u32,
    pub border: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub accent: u32,
}

pub fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

pub fn parse_hex(hex: &str, fallback: u32) -> u32 {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return fallback;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok();
    let g = u8::from_str_radix(&s[2..4], 16).ok();
    let b = u8::from_str_radix(&s[4..6], 16).ok();
    match (r, g, b) {
        (Some(r), Some(g), Some(b)) => rgb(r, g, b),
        _ => fallback,
    }
}

pub fn palette_for(theme: &ThemeMode, accent_hex: &str) -> Palette {
    let accent = parse_hex(accent_hex, rgb(10, 132, 255));
    match theme {
        ThemeMode::Light => Palette {
            glass_bg: rgb(242, 239, 236),
            glass_card: rgb(250, 248, 245),
            pill_bg: rgb(228, 224, 219),
            pill_active: rgb(255, 255, 255),
            border: rgb(208, 204, 198),
            text_primary: rgb(28, 28, 30),
            text_secondary: rgb(99, 99, 102),
            accent,
        },
        ThemeMode::Dark => Palette {
            glass_bg: rgb(28, 29, 34),
            glass_card: rgb(36, 38, 44),
            pill_bg: rgb(52, 55, 64),
            pill_active: rgb(74, 78, 90),
            border: rgb(78, 82, 94),
            text_primary: rgb(245, 246, 250),
            text_secondary: rgb(168, 174, 186),
            accent,
        },
    }
}

#[cfg(windows)]
pub fn apply_glass_window(hwnd: windows::Win32::Foundation::HWND, dark: bool, round: bool, opacity: f32) {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SetLayeredWindowAttributes, LWA_ALPHA,
    };

    unsafe {
        let dark_val: i32 = if dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as _,
            std::mem::size_of::<i32>() as u32,
        );

        let corner_val: i32 = if round { 2 } else { 1 }; // DWMWCP_ROUND = 2, DWMWCP_DONOTROUND = 1
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_val as *const _ as _,
            std::mem::size_of::<i32>() as u32,
        );

        // Acrylic transitório no Windows 11 (DWMSBT_TRANSIENTWINDOW = 3)
        let backdrop_val: i32 = 3;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_val as *const _ as _,
            std::mem::size_of::<i32>() as u32,
        );

        let alpha = (opacity.clamp(0.25, 0.98) * 255.0) as u8;
        let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), alpha, LWA_ALPHA);
    }
}

#[cfg(windows)]
pub unsafe fn fill_round_rect(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    r: i32,
    fill_color: u32,
    border_color: Option<u32>,
) {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{
        CreatePen, CreateSolidBrush, DeleteObject, GetStockObject, RoundRect, SelectObject,
        NULL_PEN, PS_SOLID,
    };

    let brush = CreateSolidBrush(COLORREF(fill_color));
    let old_brush = SelectObject(hdc, brush);
    let (pen, old_pen) = match border_color {
        Some(bc) => {
            let p = CreatePen(PS_SOLID, 1, COLORREF(bc));
            (Some(p), SelectObject(hdc, p))
        }
        None => (None, SelectObject(hdc, GetStockObject(NULL_PEN))),
    };
    let _ = RoundRect(hdc, x, y, x + w, y + h, r * 2, r * 2);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    let _ = DeleteObject(brush);
    if let Some(p) = pen {
        let _ = DeleteObject(p);
    }
}

#[cfg(windows)]
pub unsafe fn draw_text_line(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    text: &str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: u32,
    center: bool,
) {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Gdi::{
        DrawTextW, SetBkMode, SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE,
        DT_VCENTER, TRANSPARENT,
    };

    let _ = SetBkMode(hdc, TRANSPARENT);
    let _ = SetTextColor(hdc, COLORREF(color));
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    let align = if center { DT_CENTER } else { DT_LEFT };
    let _ = DrawTextW(
        hdc,
        &mut wide,
        &mut rc,
        align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
}

#[cfg(windows)]
pub unsafe fn make_font(height: i32, bold: bool) -> windows::Win32::Graphics::Gdi::HFONT {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        CreateFontW, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, FF_SWISS, FW_NORMAL,
        FW_SEMIBOLD, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
    };
    let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
    let weight = if bold { FW_SEMIBOLD.0 as i32 } else { FW_NORMAL.0 as i32 };
    CreateFontW(
        -height,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.0 as u32,
        OUT_DEFAULT_PRECIS.0 as u32,
        CLIP_DEFAULT_PRECIS.0 as u32,
        CLEARTYPE_QUALITY.0 as u32,
        (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
        PCWSTR(face.as_ptr()),
    )
}
