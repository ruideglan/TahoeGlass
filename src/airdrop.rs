//! Golden Glass AirDrop: automatic LAN discovery (UDP beacon) + direct Wi-Fi file transfer
//! (no browser required with the Golden Glass AirDrop Android APK, plus QR fallback for any device).
//! Starts an HTTP transfer server (TCP 45123) and UDP auto-discovery beacon (UDP 45124).

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const HTTP_PORT: u16 = 45123;
pub const DISCOVERY_PORT: u16 = 45124;
const PROTO: &str = "goldenglass-airdrop-v1";
const PEER_TTL: Duration = Duration::from_secs(12);

#[derive(Clone, Debug)]
pub struct Peer {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub ip: String,
    pub port: u16,
    pub last_seen: Instant,
}

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub file_name: String,
    pub peer_name: String,
    pub sending: bool,
    pub done: u64,
    pub total: u64,
    pub pct: u8,
    pub finished: bool,
    pub ok: bool,
    pub error: Option<String>,
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static URL: LazyLock<Mutex<Option<String>>> = LazyLock::new(Default::default);
static RECEIVED: LazyLock<Mutex<Vec<String>>> = LazyLock::new(Default::default);
static SHARED: LazyLock<Mutex<Vec<String>>> = LazyLock::new(Default::default);
static PEERS: LazyLock<Mutex<Vec<Peer>>> = LazyLock::new(Default::default);
static STATUS_MSG: LazyLock<Mutex<Option<String>>> = LazyLock::new(Default::default);
static TRANSFER: LazyLock<Mutex<Option<TransferProgress>>> = LazyLock::new(Default::default);
static DEVICE_ID: LazyLock<String> = LazyLock::new(|| {
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let pid = std::process::id();
    format!("pc-{pid}-{ts:x}")
});

pub fn device_name() -> String {
    let custom = crate::config::Config::load().airdrop_name;
    let trimmed = custom.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    std::env::var("COMPUTERNAME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Golden Glass PC".to_string())
}

pub fn set_device_name(name: String) {
    let clean: String = name.trim().chars().take(40).collect();
    let mut cfg = crate::config::Config::load();
    cfg.airdrop_name = clean;
    cfg.save();
    let shown = device_name();
    set_status(Some(format!("Nome no AirDrop: {shown}")));
}

pub fn prompt_rename() {
    let current = device_name();
    let _ = std::thread::Builder::new().name("airdrop-rename".into()).spawn(move || {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::Graphics::Gdi::{CreateFontW, GetStockObject, DEFAULT_GUI_FONT};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics,
            GetWindowLongPtrW, GetWindowTextW, PostQuitMessage, RegisterClassW, SendMessageW,
            SetWindowLongPtrW, ShowWindow, TranslateMessage, CW_USEDEFAULT, ES_AUTOHSCROLL, GWLP_USERDATA,
            MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WM_COMMAND, WM_CREATE, WM_DESTROY, WM_SETFONT,
            WNDCLASSW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
        };

        struct State {
            edit: HWND,
        }
        const ID_EDIT: isize = 101;
        const ID_SAVE: isize = 1;
        const ID_RESET: isize = 4;
        const ID_CANCEL: isize = 2;

        unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            match msg {
                WM_CREATE => {
                    let cs = lp.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
                    if !cs.is_null() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                    }
                    LRESULT(0)
                }
                WM_COMMAND => {
                    let id = (wp.0 & 0xFFFF) as isize;
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
                    match id {
                        ID_SAVE => {
                            if !ptr.is_null() && !(*ptr).edit.is_invalid() {
                                let mut buf = [0u16; 128];
                                let n = GetWindowTextW((*ptr).edit, &mut buf);
                                let name = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
                                set_device_name(name);
                            }
                            let _ = DestroyWindow(hwnd);
                            LRESULT(0)
                        }
                        ID_RESET => {
                            set_device_name(String::new());
                            let _ = DestroyWindow(hwnd);
                            LRESULT(0)
                        }
                        ID_CANCEL => {
                            let _ = DestroyWindow(hwnd);
                            LRESULT(0)
                        }
                        _ => DefWindowProcW(hwnd, msg, wp, lp),
                    }
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }

        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let cls: Vec<u16> = "GoldenGlassAirDropRename\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(cls.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let w = 360i32;
            let h = 160i32;
            let x = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2).max(CW_USEDEFAULT);
            let y = ((GetSystemMetrics(SM_CYSCREEN) - h) / 2).max(CW_USEDEFAULT);
            let title: Vec<u16> = "Renomear no AirDrop\0".encode_utf16().collect();
            let st_ptr = Box::into_raw(Box::new(State { edit: HWND::default() }));

            if let Ok(hwnd) = CreateWindowExW(
                windows::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST,
                PCWSTR(cls.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
                x, y, w, h,
                None, None, hinst, Some(st_ptr as *const _),
            ) {
                let static_cls: Vec<u16> = "STATIC\0".encode_utf16().collect();
                let edit_cls: Vec<u16> = "EDIT\0".encode_utf16().collect();
                let btn_cls: Vec<u16> = "BUTTON\0".encode_utf16().collect();
                let lbl: Vec<u16> = "Nome exibido no app e outros dispositivos:\0".encode_utf16().collect();
                let init: Vec<u16> = format!("{current}\0").encode_utf16().collect();
                let save_txt: Vec<u16> = "Salvar\0".encode_utf16().collect();
                let reset_txt: Vec<u16> = "Padrão\0".encode_utf16().collect();
                let cancel_txt: Vec<u16> = "Cancelar\0".encode_utf16().collect();

                let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
                let font = CreateFontW(-13, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 0, 0, PCWSTR(face.as_ptr()));
                let use_font = if !font.is_invalid() { font.0 as isize } else { GetStockObject(DEFAULT_GUI_FONT).0 as isize };

                let h_lbl = CreateWindowExW(Default::default(), PCWSTR(static_cls.as_ptr()), PCWSTR(lbl.as_ptr()), WS_CHILD | WS_VISIBLE, 16, 14, 316, 20, hwnd, None, hinst, None).unwrap_or_default();
                let h_edit = CreateWindowExW(Default::default(), PCWSTR(edit_cls.as_ptr()), PCWSTR(init.as_ptr()), WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL as u32), 16, 40, 312, 26, hwnd, windows::Win32::UI::WindowsAndMessaging::HMENU(ID_EDIT as *mut _), hinst, None).unwrap_or_default();
                let h_save = CreateWindowExW(Default::default(), PCWSTR(btn_cls.as_ptr()), PCWSTR(save_txt.as_ptr()), WS_CHILD | WS_VISIBLE | WS_TABSTOP | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(1), 16, 80, 96, 28, hwnd, windows::Win32::UI::WindowsAndMessaging::HMENU(ID_SAVE as *mut _), hinst, None).unwrap_or_default();
                let h_reset = CreateWindowExW(Default::default(), PCWSTR(btn_cls.as_ptr()), PCWSTR(reset_txt.as_ptr()), WS_CHILD | WS_VISIBLE | WS_TABSTOP, 122, 80, 96, 28, hwnd, windows::Win32::UI::WindowsAndMessaging::HMENU(ID_RESET as *mut _), hinst, None).unwrap_or_default();
                let h_cancel = CreateWindowExW(Default::default(), PCWSTR(btn_cls.as_ptr()), PCWSTR(cancel_txt.as_ptr()), WS_CHILD | WS_VISIBLE | WS_TABSTOP, 228, 80, 100, 28, hwnd, windows::Win32::UI::WindowsAndMessaging::HMENU(ID_CANCEL as *mut _), hinst, None).unwrap_or_default();

                for hc in [h_lbl, h_edit, h_save, h_reset, h_cancel] {
                    let _ = SendMessageW(hc, WM_SETFONT, WPARAM(use_font as usize), LPARAM(1));
                }
                (*st_ptr).edit = h_edit;
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetFocus(h_edit);

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if !font.is_invalid() {
                    let _ = windows::Win32::Graphics::Gdi::DeleteObject(font);
                }
            }
            drop(Box::from_raw(st_ptr));
        }
    });
}

pub fn peers() -> Vec<Peer> {
    let now = Instant::now();
    let mut g = PEERS.lock().unwrap_or_else(|e| e.into_inner());
    g.retain(|p| now.duration_since(p.last_seen) <= PEER_TTL);
    let mut out = g.clone();
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

pub fn status_msg() -> Option<String> {
    STATUS_MSG.lock().ok()?.clone()
}

fn set_status(msg: Option<String>) {
    *STATUS_MSG.lock().unwrap_or_else(|e| e.into_inner()) = msg;
}

static BATCH_INFO: Mutex<Option<(usize, usize)>> = Mutex::new(None);
static PROGRESS_OPEN: AtomicBool = AtomicBool::new(false);
static PROGRESS_SUMMARY: Mutex<Option<(String, String, bool, bool)>> = Mutex::new(None);

pub fn transfer() -> Option<TransferProgress> {
    TRANSFER.lock().ok()?.clone()
}

fn set_batch(info: Option<(usize, usize)>) {
    *BATCH_INFO.lock().unwrap_or_else(|e| e.into_inner()) = info;
}

fn set_transfer(t: Option<TransferProgress>) {
    let show = t.is_some();
    *TRANSFER.lock().unwrap_or_else(|e| e.into_inner()) = t;
    if show {
        *PROGRESS_SUMMARY.lock().unwrap_or_else(|e| e.into_inner()) = None;
        ensure_progress_window();
    }
}

fn finish_progress_summary(title: &str, body: &str, ok: bool, open_folder_on_click: bool) {
    *PROGRESS_SUMMARY.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((title.to_string(), body.to_string(), ok, open_folder_on_click));
    ensure_progress_window();
}

/// Ensures the floating macOS GoldenGate 27 AirDrop progress window is open in the top-right corner.
/// Repaints every 80ms while transferring and stays visible for 5s when finished.
fn ensure_progress_window() {
    if PROGRESS_OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("airdrop-prog".into()).spawn(|| {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
        use windows::Win32::Graphics::Gdi::{
            BeginPaint, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
            FillRect, InvalidateRect, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, DT_END_ELLIPSIS,
            DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL, PAINTSTRUCT,
            TRANSPARENT,
        };
        use windows::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics,
            KillTimer, PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes, SetTimer, ShowWindow,
            TranslateMessage, LWA_ALPHA, MB_ICONASTERISK, MB_ICONHAND, MSG, SM_CXSCREEN, SW_SHOWNOACTIVATE,
            WM_CREATE, WM_DESTROY, WM_LBUTTONUP, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
        };

        const WIN_W: i32 = 368;
        const WIN_H: i32 = 98;
        const TIMER_ID: usize = 7;

        static FINISH_AT: Mutex<Option<Instant>> = Mutex::new(None);
        static BEEPED: AtomicBool = AtomicBool::new(false);
        static CLICK_FOLDER: AtomicBool = AtomicBool::new(false);

        *FINISH_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
        BEEPED.store(false, Ordering::SeqCst);
        CLICK_FOLDER.store(false, Ordering::SeqCst);

        unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, _wp: WPARAM, _lp: LPARAM) -> LRESULT {
            match msg {
                WM_CREATE => {
                    let _ = SetTimer(hwnd, TIMER_ID, 80, None);
                    LRESULT(0)
                }
                WM_TIMER => {
                    let sum = PROGRESS_SUMMARY.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let tr = transfer();
                    let batch_active = BATCH_INFO.lock().unwrap_or_else(|e| e.into_inner()).is_some();
                    let is_done = sum.is_some() || (!batch_active && tr.as_ref().is_some_and(|t| t.finished));
                    if is_done {
                        let mut fg = FINISH_AT.lock().unwrap_or_else(|e| e.into_inner());
                        if fg.is_none() {
                            *fg = Some(Instant::now());
                            let ok = sum.as_ref().map(|s| s.2).unwrap_or_else(|| tr.as_ref().map(|t| t.ok).unwrap_or(true));
                            let open_f = sum.as_ref().map(|s| s.3).unwrap_or_else(|| tr.as_ref().map(|t| !t.sending && t.ok).unwrap_or(false));
                            CLICK_FOLDER.store(open_f, Ordering::SeqCst);
                            if !BEEPED.swap(true, Ordering::SeqCst) {
                                let _ = MessageBeep(if ok { MB_ICONASTERISK } else { MB_ICONHAND });
                            }
                        } else if fg.unwrap().elapsed().as_millis() >= 5000 {
                            let _ = KillTimer(hwnd, TIMER_ID);
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                    } else {
                        *FINISH_AT.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        BEEPED.store(false, Ordering::SeqCst);
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                    LRESULT(0)
                }
                WM_LBUTTONUP => {
                    if CLICK_FOLDER.load(Ordering::SeqCst) {
                        open_folder();
                    }
                    let _ = KillTimer(hwnd, TIMER_ID);
                    let _ = DestroyWindow(hwnd);
                    LRESULT(0)
                }
                WM_PAINT => {
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    if !hdc.is_invalid() {
                        let bg = CreateSolidBrush(COLORREF(0x00241D18)); // dark slate glass
                        let rc = RECT { left: 0, top: 0, right: WIN_W, bottom: WIN_H };
                        let _ = FillRect(hdc, &rc, bg);
                        let _ = DeleteObject(bg);

                        let sum = PROGRESS_SUMMARY.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        let tr = transfer();
                        let batch = *BATCH_INFO.lock().unwrap_or_else(|e| e.into_inner());

                        let (title, sub, pct, accent): (String, String, u8, u32) = if let Some((t, b, ok, _)) = sum {
                            (t, b, if ok { 100 } else { 0 }, if ok { 0x0059C734 } else { 0x003A45FF })
                        } else if let Some(t) = tr {
                            let prefix = match batch {
                                Some((i, n)) if n > 1 => format!(" ({i}/{n})"),
                                _ => String::new(),
                            };
                            let verb = if t.finished && batch.is_none() {
                                if t.ok { "Concluído ✓" } else { "Falha" }
                            } else if t.sending {
                                "Enviando"
                            } else {
                                "Recebendo"
                            };
                            let arrow = if t.sending { "→" } else { "←" };
                            let hd = format!("{verb}{prefix} {arrow} {}", t.peer_name);
                            let sb = if let Some(err) = t.error {
                                err
                            } else {
                                format!("{} · {} / {}", t.file_name, format_bytes(t.done), format_bytes(t.total))
                            };
                            let col = if t.finished && !t.ok {
                                0x003A45FF // red BGR
                            } else if t.finished && t.ok && batch.is_none() {
                                0x0059C734 // green BGR
                            } else {
                                0x00FF840A // accent blue BGR (#0A84FF)
                            };
                            (hd, sb, t.pct, col)
                        } else {
                            ("AirDrop".into(), "Aguardando…".into(), 0, 0x00FF840A)
                        };

                        // Left accent stripe
                        let sb_brush = CreateSolidBrush(COLORREF(accent));
                        let sb_rc = RECT { left: 0, top: 0, right: 5, bottom: WIN_H };
                        let _ = FillRect(hdc, &sb_rc, sb_brush);
                        let _ = DeleteObject(sb_brush);

                        let _ = SetBkMode(hdc, TRANSPARENT);
                        let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
                        let f_title = CreateFontW(-14, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, 1, 0, 0, 0, 0, PCWSTR(face.as_ptr()));
                        let f_body = CreateFontW(-12, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, 1, 0, 0, 0, 0, PCWSTR(face.as_ptr()));

                        let old = SelectObject(hdc, f_title);
                        let _ = SetTextColor(hdc, COLORREF(0x00FFFFFF));
                        let mut r1 = RECT { left: 16, top: 14, right: WIN_W - 68, bottom: 38 };
                        let mut t_buf: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
                        let _ = DrawTextW(hdc, &mut t_buf, &mut r1, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);

                        // Percentage right-aligned
                        let _ = SetTextColor(hdc, COLORREF(accent));
                        let mut rp = RECT { left: WIN_W - 66, top: 14, right: WIN_W - 16, bottom: 38 };
                        let mut p_buf: Vec<u16> = format!("{pct}%").encode_utf16().chain(std::iter::once(0)).collect();
                        let _ = DrawTextW(hdc, &mut p_buf, &mut rp, DT_RIGHT | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);

                        // Subtitle
                        SelectObject(hdc, f_body);
                        let _ = SetTextColor(hdc, COLORREF(0x00D8C8BC));
                        let mut r2 = RECT { left: 16, top: 40, right: WIN_W - 16, bottom: 62 };
                        let mut b_buf: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
                        let _ = DrawTextW(hdc, &mut b_buf, &mut r2, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);

                        // Progress bar track
                        let track_brush = CreateSolidBrush(COLORREF(0x0040362F));
                        let track_l = 16;
                        let track_r = WIN_W - 16;
                        let track_t = 70;
                        let track_b = 78;
                        let tr_rc = RECT { left: track_l, top: track_t, right: track_r, bottom: track_b };
                        let _ = FillRect(hdc, &tr_rc, track_brush);
                        let _ = DeleteObject(track_brush);

                        // Progress bar fill
                        let tw = track_r - track_l;
                        let fw = ((tw as f32) * (pct as f32 / 100.0)).round() as i32;
                        if fw > 0 {
                            let fill_brush = CreateSolidBrush(COLORREF(accent));
                            let fl_rc = RECT { left: track_l, top: track_t, right: (track_l + fw).min(track_r), bottom: track_b };
                            let _ = FillRect(hdc, &fl_rc, fill_brush);
                            let _ = DeleteObject(fill_brush);
                        }

                        SelectObject(hdc, old);
                        let _ = DeleteObject(f_title);
                        let _ = DeleteObject(f_body);
                    }
                    let _ = EndPaint(hwnd, &ps);
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, _wp, _lp),
            }
        }

        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name: Vec<u16> = "GoldenGlassAirDropProgress\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let sw = GetSystemMetrics(SM_CXSCREEN);
            let x = (sw - WIN_W - 20).max(16);
            let y = 44;

            if let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                x,
                y,
                WIN_W,
                WIN_H,
                None,
                None,
                hinst,
                None,
            ) {
                let rgn = CreateRoundRectRgn(0, 0, WIN_W + 1, WIN_H + 1, 20, 20);
                let _ = SetWindowRgn(hwnd, rgn, true);
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 244, LWA_ALPHA);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        PROGRESS_OPEN.store(false, Ordering::SeqCst);
    });
    if spawned.is_err() {
        PROGRESS_OPEN.store(false, Ordering::SeqCst);
    }
}

fn update_transfer_progress(done: u64, total: u64) {
    let mut g = TRANSFER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = g.as_mut() {
        t.done = done;
        t.total = total;
        t.pct = if total > 0 {
            ((done.saturating_mul(100)) / total).min(100) as u8
        } else {
            0
        };
    }
}

fn finish_transfer(done: u64, total: u64, ok: bool, error: Option<String>) {
    let mut g = TRANSFER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(t) = g.as_mut() {
        t.done = done;
        t.total = total.max(done);
        t.pct = if ok { 100 } else if total > 0 { ((done.saturating_mul(100)) / total).min(100) as u8 } else { 0 };
        t.finished = true;
        t.ok = ok;
        t.error = error;
    }
}

pub fn format_bytes(b: u64) -> String {
    if b >= 1_073_741_824 {
        format!("{:.2} GB", b as f64 / 1_073_741_824.0).replace('.', ",")
    } else if b >= 1_048_576 {
        format!("{:.1} MB", b as f64 / 1_048_576.0).replace('.', ",")
    } else if b >= 1024 {
        format!("{} KB", (b + 512) / 1024)
    } else {
        format!("{b} B")
    }
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

pub fn url() -> Option<String> {
    URL.lock().ok()?.clone()
}

pub fn received() -> Vec<String> {
    RECEIVED.lock().map(|v| v.clone()).unwrap_or_default()
}

pub fn shared_count() -> usize {
    SHARED.lock().map(|v| v.len()).unwrap_or(0)
}

pub fn add_shared_file(path: String) {
    if Path::new(&path).is_file() {
        let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        if !s.contains(&path) {
            s.push(path);
        }
    }
}

pub fn clear_shared() {
    SHARED.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn downloads_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let dir = home.join("Downloads").join("GoldenGlass AirDrop");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn open_folder() {
    crate::shell::launch(&downloads_dir().to_string_lossy());
}

pub fn open_nearby_settings() {
    crate::shell::launch("ms-settings:crossdevice");
}

pub fn open_bluetooth_transfer() {
    crate::shell::launch("fsquirt.exe");
}

pub fn stop() {
    RUNNING.store(false, Ordering::Release);
    *URL.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

pub fn toggle() -> bool {
    if is_running() {
        stop();
        false
    } else {
        start()
    }
}

/// Detect the local LAN IPv4 address without sending any network packets.
fn local_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                if let std::net::IpAddr::V4(v4) = addr.ip() {
                    if !v4.is_loopback() {
                        return v4.to_string();
                    }
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

pub fn start() -> bool {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return true;
    }
    let listener = match TcpListener::bind(("0.0.0.0", HTTP_PORT)).or_else(|_| TcpListener::bind("0.0.0.0:0")) {
        Ok(l) => l,
        Err(_) => {
            RUNNING.store(false, Ordering::Release);
            return false;
        }
    };
    let port = match listener.local_addr() {
        Ok(a) => a.port(),
        Err(_) => {
            RUNNING.store(false, Ordering::Release);
            return false;
        }
    };
    let _ = listener.set_nonblocking(true);
    let ip = local_ip();
    let link = format!("http://{ip}:{port}/");
    *URL.lock().unwrap_or_else(|e| e.into_inner()) = Some(link);
    set_status(None);

    let ok = std::thread::Builder::new().name("airdrop".into()).spawn(move || {
        while RUNNING.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let _ = std::thread::Builder::new().name("airdrop-req".into()).spawn(move || {
                        handle_client(stream);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(80));
                }
                Err(_) => break,
            }
        }
        RUNNING.store(false, Ordering::Release);
        *URL.lock().unwrap_or_else(|e| e.into_inner()) = None;
        PEERS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    });
    if ok.is_err() {
        RUNNING.store(false, Ordering::Release);
        *URL.lock().unwrap_or_else(|e| e.into_inner()) = None;
        return false;
    }

    // Automatic LAN UDP beacon broadcaster & listener (UDP 45124)
    spawn_discovery(port);
    true
}

fn spawn_discovery(http_port: u16) {
    let my_id = DEVICE_ID.clone();
    let my_name = device_name();

    // Listener thread
    let my_id_rx = my_id.clone();
    let _ = std::thread::Builder::new().name("airdrop-rx".into()).spawn(move || {
        let Ok(sock) = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT)) else { return };
        let _ = sock.set_broadcast(true);
        let _ = sock.set_read_timeout(Some(Duration::from_millis(600)));
        let mut buf = [0u8; 2048];
        while RUNNING.load(Ordering::Acquire) {
            if let Ok((n, src)) = sock.recv_from(&mut buf) {
                let text = String::from_utf8_lossy(&buf[..n]);
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
                if v.get("proto").and_then(|x| x.as_str()) != Some(PROTO) {
                    continue;
                }
                let Some(id) = v.get("id").and_then(|x| x.as_str()) else { continue };
                if id == my_id_rx {
                    continue;
                }
                let name = v.get("name").and_then(|x| x.as_str()).unwrap_or("Dispositivo").to_string();
                let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("android").to_string();
                let port = v.get("port").and_then(|x| x.as_u64()).unwrap_or(HTTP_PORT as u64) as u16;
                let ip = src.ip().to_string();
                let now = Instant::now();
                let mut g = PEERS.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(p) = g.iter_mut().find(|p| p.id == id) {
                    p.name = name;
                    p.kind = kind;
                    p.ip = ip;
                    p.port = port;
                    p.last_seen = now;
                } else if g.len() < 16 {
                    g.push(Peer { id: id.to_string(), name, kind, ip, port, last_seen: now });
                }
            }
        }
    });

    // Broadcaster thread (rebuilds JSON each tick so renames apply immediately)
    let _ = std::thread::Builder::new().name("airdrop-tx".into()).spawn(move || {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else { return };
        let _ = sock.set_broadcast(true);
        let _ = my_name;
        while RUNNING.load(Ordering::Acquire) {
            let current_name = device_name();
            let payload = serde_json::json!({
                "proto": PROTO,
                "id": my_id,
                "name": current_name,
                "kind": "pc",
                "port": http_port,
            })
            .to_string();
            let _ = sock.send_to(payload.as_bytes(), ("255.255.255.255", DISCOVERY_PORT));
            for _ in 0..20 {
                if !RUNNING.load(Ordering::Acquire) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    });
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn send_file_to_peer(ip: &str, port: u16, file_path: &Path, peer_name: &str) -> Result<(), String> {
    let mut file = fs::File::open(file_path).map_err(|e| format!("Erro ao abrir arquivo: {e}"))?;
    let meta = file.metadata().map_err(|e| format!("Erro ao ler tamanho: {e}"))?;
    let size = meta.len();
    let name = file_path.file_name().and_then(|n| n.to_str()).unwrap_or("arquivo").to_string();
    let from = device_name();

    set_transfer(Some(TransferProgress {
        file_name: name.clone(),
        peer_name: peer_name.to_string(),
        sending: true,
        done: 0,
        total: size,
        pct: 0,
        finished: false,
        ok: false,
        error: None,
    }));

    let mut stream = match TcpStream::connect((ip, port)) {
        Ok(s) => s,
        Err(e) => {
            let msg = format!("Sem conexão com {ip}:{port} ({e})");
            finish_transfer(0, size, false, Some(msg.clone()));
            return Err(msg);
        }
    };
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));

    let head = format!(
        "POST /upload?name={}&from={} HTTP/1.1\r\nHost: {ip}:{port}\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n",
        url_encode(&name),
        url_encode(&from),
    );
    if let Err(e) = stream.write_all(head.as_bytes()) {
        let msg = format!("Falha ao enviar cabeçalho: {e}");
        finish_transfer(0, size, false, Some(msg.clone()));
        return Err(msg);
    }

    let mut buf = [0u8; 16 * 1024];
    let mut sent: u64 = 0;
    let mut last_pct: u8 = 0;
    loop {
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                let msg = format!("Falha ao ler arquivo: {e}");
                finish_transfer(sent, size, false, Some(msg.clone()));
                return Err(msg);
            }
        };
        if n == 0 {
            break;
        }
        if let Err(e) = stream.write_all(&buf[..n]) {
            let msg = format!("Falha ao enviar dados: {e}");
            finish_transfer(sent, size, false, Some(msg.clone()));
            return Err(msg);
        }
        sent += n as u64;
        let pct = if size > 0 { ((sent.saturating_mul(100)) / size).min(100) as u8 } else { 100 };
        if pct != last_pct || sent == size {
            last_pct = pct;
            update_transfer_progress(sent, size);
        }
    }
    let mut resp = [0u8; 512];
    let n = stream.read(&mut resp).unwrap_or(0);
    let rtext = String::from_utf8_lossy(&resp[..n]);
    if rtext.contains("200 OK") {
        finish_transfer(size, size, true, None);
        Ok(())
    } else {
        let msg = "Dispositivo recusou ou falhou ao receber.".to_string();
        finish_transfer(sent, size, false, Some(msg.clone()));
        Err(msg)
    }
}

fn open_files_dialog() -> Vec<PathBuf> {
    use windows::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let mut file = vec![0u16; 32 * 1024];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return Vec::new();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < file.len() {
        if file[i] == 0 {
            break;
        }
        let start = i;
        while i < file.len() && file[i] != 0 {
            i += 1;
        }
        parts.push(String::from_utf16_lossy(&file[start..i]));
        i += 1; // skip single NUL separator
    }
    if parts.is_empty() {
        Vec::new()
    } else if parts.len() == 1 {
        vec![PathBuf::from(&parts[0])]
    } else {
        let dir = Path::new(&parts[0]);
        parts[1..].iter().map(|name| dir.join(name)).collect()
    }
}

pub fn send_files_to_peer(peer_id: String, paths: Vec<PathBuf>) {
    let files: Vec<PathBuf> = paths.into_iter().filter(|p| p.is_file()).collect();
    if files.is_empty() {
        set_status(Some("Nenhum arquivo selecionado para envio.".into()));
        show_completion_toast("AirDrop", "Selecione ao menos um arquivo (pastas não são enviadas).", false, false);
        return;
    }
    let Some(peer) = peers().into_iter().find(|p| p.id == peer_id) else {
        set_status(Some("Dispositivo não está mais na rede.".into()));
        show_completion_toast("AirDrop", "Dispositivo não está mais na rede.", false, false);
        return;
    };
    let _ = std::thread::Builder::new().name("airdrop-send".into()).spawn(move || {
        let total = files.len();
        let mut ok_count = 0usize;
        let mut last_err = String::new();
        for (idx, path) in files.iter().enumerate() {
            set_batch(if total > 1 { Some((idx + 1, total)) } else { None });
            let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("arquivo").to_string();
            let prefix = if total > 1 { format!("({}/{total}) ", idx + 1) } else { String::new() };
            set_status(Some(format!("Enviando {prefix}{fname} para {}…", peer.name)));
            match send_file_to_peer(&peer.ip, peer.port, path, &peer.name) {
                Ok(()) => ok_count += 1,
                Err(e) => last_err = e,
            }
        }
        set_batch(None);
        if total == 1 {
            let fname = files[0].file_name().and_then(|n| n.to_str()).unwrap_or("arquivo");
            if ok_count == 1 {
                let msg = format!("{fname} → {}", peer.name);
                set_status(Some(format!("Enviado (100%): {msg} ✓")));
                finish_progress_summary("AirDrop · Enviado (100%) ✓", &msg, true, false);
            } else {
                set_status(Some(last_err.clone()));
                finish_progress_summary("AirDrop · Falha no envio", &last_err, false, false);
            }
        } else if ok_count == total {
            let msg = format!("{ok_count}/{total} arquivos enviados → {} ✓", peer.name);
            set_status(Some(msg.clone()));
            finish_progress_summary("AirDrop · Envio concluído ✓", &msg, true, false);
        } else {
            let fail = total - ok_count;
            let msg = format!("{ok_count}/{total} enviados ({fail} falha(s)) · {last_err}");
            set_status(Some(msg.clone()));
            finish_progress_summary("AirDrop · Envio parcial", &msg, false, false);
        }
    });
}

pub fn pick_and_send_to_peer(peer_id: String) {
    let _ = std::thread::Builder::new().name("airdrop-pick".into()).spawn(move || {
        let paths = open_files_dialog();
        if !paths.is_empty() {
            send_files_to_peer(peer_id, paths);
        }
    });
}

/// Shows a sleek GoldenGate-style floating completion banner in the top-right corner
/// without stealing focus from the active app. Clicking a received toast opens the folder.
fn show_completion_toast(title: &str, body: &str, ok: bool, open_folder_on_click: bool) {
    let title = title.to_string();
    let body = body.to_string();
    let _ = std::thread::Builder::new().name("airdrop-toast".into()).spawn(move || {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
        use windows::Win32::Graphics::Gdi::{
            BeginPaint, CreateFontW, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
            FillRect, SelectObject, SetBkMode, SetTextColor, SetWindowRgn, DT_END_ELLIPSIS, DT_LEFT,
            DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, FW_BOLD, FW_NORMAL, PAINTSTRUCT, TRANSPARENT,
        };
        use windows::Win32::System::Diagnostics::Debug::MessageBeep;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics,
            GetWindowLongPtrW, KillTimer, PostQuitMessage, RegisterClassW, SetLayeredWindowAttributes,
            SetTimer, SetWindowLongPtrW, ShowWindow, TranslateMessage, GWLP_USERDATA, LWA_ALPHA,
            MB_ICONASTERISK, MB_ICONHAND, MSG, SM_CXSCREEN, SW_SHOWNOACTIVATE, WM_CREATE, WM_DESTROY,
            WM_LBUTTONUP, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_POPUP,
        };

        struct ToastData {
            title: Vec<u16>,
            body: Vec<u16>,
            ok: bool,
            open_folder: bool,
        }

        unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            match msg {
                WM_CREATE => {
                    let cs = lp.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
                    if !cs.is_null() {
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                    }
                    let _ = SetTimer(hwnd, 1, 4500, None);
                    LRESULT(0)
                }
                WM_TIMER => {
                    let _ = KillTimer(hwnd, 1);
                    let _ = DestroyWindow(hwnd);
                    LRESULT(0)
                }
                WM_LBUTTONUP => {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ToastData;
                    if !ptr.is_null() && (*ptr).open_folder {
                        open_folder();
                    }
                    let _ = KillTimer(hwnd, 1);
                    let _ = DestroyWindow(hwnd);
                    LRESULT(0)
                }
                WM_PAINT => {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ToastData;
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    if !hdc.is_invalid() {
                        let bg = CreateSolidBrush(COLORREF(0x00261D17)); // dark slate glass
                        let rc = RECT { left: 0, top: 0, right: 340, bottom: 72 };
                        let _ = FillRect(hdc, &rc, bg);
                        let _ = DeleteObject(bg);

                        let ok = ptr.is_null() || (*ptr).ok;
                        let accent = if ok { 0x0059C734 } else { 0x003A45FF }; // BGR: green / red
                        let bar_brush = CreateSolidBrush(COLORREF(accent));
                        let bar_rc = RECT { left: 0, top: 0, right: 5, bottom: 72 };
                        let _ = FillRect(hdc, &bar_rc, bar_brush);
                        let _ = DeleteObject(bar_brush);

                        if !ptr.is_null() {
                            let data = &*ptr;
                            let _ = SetBkMode(hdc, TRANSPARENT);
                            let face: Vec<u16> = "Segoe UI\0".encode_utf16().collect();
                            let f_title = CreateFontW(
                                -14, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, 1, 0, 0, 0, 0, PCWSTR(face.as_ptr()),
                            );
                            let f_body = CreateFontW(
                                -12, 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, 1, 0, 0, 0, 0, PCWSTR(face.as_ptr()),
                            );
                            let old = SelectObject(hdc, f_title);
                            let _ = SetTextColor(hdc, COLORREF(0x00FFFFFF));
                            let mut r1 = RECT { left: 16, top: 12, right: 326, bottom: 36 };
                            let mut t_buf = data.title.clone();
                            let _ = DrawTextW(
                                hdc,
                                &mut t_buf,
                                &mut r1,
                                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );

                            SelectObject(hdc, f_body);
                            let _ = SetTextColor(hdc, COLORREF(0x00D8C8BC));
                            let mut r2 = RECT { left: 16, top: 36, right: 326, bottom: 60 };
                            let mut b_buf = data.body.clone();
                            let _ = DrawTextW(
                                hdc,
                                &mut b_buf,
                                &mut r2,
                                DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                            );

                            SelectObject(hdc, old);
                            let _ = DeleteObject(f_title);
                            let _ = DeleteObject(f_body);
                        }
                    }
                    let _ = EndPaint(hwnd, &ps);
                    LRESULT(0)
                }
                WM_DESTROY => {
                    PostQuitMessage(0);
                    LRESULT(0)
                }
                _ => DefWindowProcW(hwnd, msg, wp, lp),
            }
        }

        unsafe {
            let _ = MessageBeep(if ok { MB_ICONASTERISK } else { MB_ICONHAND });
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let class_name: Vec<u16> = "GoldenGlassAirDropToast\0".encode_utf16().collect();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let w = 340i32;
            let h = 72i32;
            let sw = GetSystemMetrics(SM_CXSCREEN);
            let x = (sw - w - 20).max(16);
            let y = 44;

            let data = Box::new(ToastData {
                title: title.encode_utf16().collect(),
                body: body.encode_utf16().collect(),
                ok,
                open_folder: open_folder_on_click,
            });
            let data_ptr = Box::into_raw(data);

            if let Ok(hwnd) = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                hinst,
                Some(data_ptr as *const _),
            ) {
                let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, 18, 18);
                let _ = SetWindowRgn(hwnd, rgn, true);
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 242, LWA_ALPHA);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            drop(Box::from_raw(data_ptr));
        }
    });
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i + 1..i + 3]) {
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                    continue;
                }
            }
        } else if b[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn safe_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("arquivo");
    let clean: String = base
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    let trimmed = clean.trim().trim_matches('.');
    if trimmed.is_empty() { "arquivo".to_string() } else { trimmed.to_string() }
}

fn unique_dest(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) => (s, format!(".{e}")),
        None => (name, String::new()),
    };
    for n in 1..1000 {
        let cand = dir.join(format!("{stem} ({n}){ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{stem}_new{ext}"))
}

fn handle_client(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));

    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                if buf.len() > 64 * 1024 {
                    return;
                }
            }
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let mut content_len: usize = 0;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }

    match (method, path) {
        ("GET", "/ping") => {
            let json = serde_json::json!({
                "ok": true,
                "proto": PROTO,
                "id": *DEVICE_ID,
                "name": device_name(),
                "kind": "pc",
                "port": HTTP_PORT,
            })
            .to_string();
            send_response(&mut stream, "200 OK", "application/json; charset=utf-8", json.as_bytes());
        }
        ("GET", "/") => {
            send_response(&mut stream, "200 OK", "text/html; charset=utf-8", PAGE_HTML.as_bytes());
        }
        ("GET", "/files") => {
            let items: Vec<String> = SHARED
                .lock()
                .map(|v| {
                    v.iter()
                        .enumerate()
                        .map(|(i, p)| {
                            let name = Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or("arquivo");
                            let esc = name.replace('\\', "\\\\").replace('"', "\\\"");
                            format!(r#"{{"id":{i},"name":"{esc}"}}"#)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let json = format!("[{}]", items.join(","));
            send_response(&mut stream, "200 OK", "application/json; charset=utf-8", json.as_bytes());
        }
        ("GET", p) if p.starts_with("/dl/") => {
            let idx: usize = p[4..].parse().unwrap_or(usize::MAX);
            let file_path = SHARED.lock().ok().and_then(|v| v.get(idx).cloned());
            if let Some(fp) = file_path {
                if let Ok(data) = fs::read(&fp) {
                    let name = Path::new(&fp).file_name().and_then(|n| n.to_str()).unwrap_or("arquivo");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=\"{}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        name.replace('"', ""),
                        data.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&data);
                    return;
                }
            }
            send_response(&mut stream, "404 Not Found", "text/plain", b"Not found");
        }
        ("POST", "/upload") => {
            let raw_name = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("name="))
                .map(url_decode)
                .unwrap_or_else(|| "arquivo".to_string());
            let from_name = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("from="))
                .map(url_decode)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "Dispositivo".to_string());
            let name = safe_filename(&raw_name);
            let dest = unique_dest(&downloads_dir(), &name);
            if content_len > 500 * 1024 * 1024 {
                send_response(&mut stream, "413 Payload Too Large", "text/plain", b"Max 500 MB");
                return;
            }
            let total = content_len as u64;
            set_transfer(Some(TransferProgress {
                file_name: name.clone(),
                peer_name: from_name.clone(),
                sending: false,
                done: 0,
                total,
                pct: 0,
                finished: false,
                ok: false,
                error: None,
            }));
            set_status(Some(format!("Recebendo {name} de {from_name} (0%)…")));
            let Ok(mut f) = fs::File::create(&dest) else {
                finish_transfer(0, total, false, Some("Erro ao criar arquivo.".into()));
                set_status(Some(format!("Erro ao salvar {name}.")));
                send_response(&mut stream, "500 Internal Server Error", "text/plain", b"Write error");
                return;
            };
            let initial = &buf[header_end..];
            let mut written = initial.len().min(content_len);
            if f.write_all(&initial[..written]).is_err() {
                finish_transfer(0, total, false, Some("Erro ao gravar arquivo.".into()));
                set_status(Some(format!("Erro ao salvar {name}.")));
                send_response(&mut stream, "500 Internal Server Error", "text/plain", b"Write error");
                return;
            }
            let mut last_pct: u8 = if total > 0 { ((written as u64).saturating_mul(100) / total).min(100) as u8 } else { 0 };
            update_transfer_progress(written as u64, total);
            let mut write_ok = true;
            while written < content_len {
                let want = (content_len - written).min(chunk.len());
                match stream.read(&mut chunk[..want]) {
                    Ok(0) | Err(_) => {
                        write_ok = false;
                        break;
                    }
                    Ok(n) => {
                        if f.write_all(&chunk[..n]).is_err() {
                            write_ok = false;
                            break;
                        }
                        written += n;
                        let pct = if total > 0 { ((written as u64).saturating_mul(100) / total).min(100) as u8 } else { 100 };
                        if pct != last_pct || written == content_len {
                            last_pct = pct;
                            update_transfer_progress(written as u64, total);
                        }
                    }
                }
            }
            let saved_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or(&name).to_string();
            if write_ok {
                finish_transfer(written as u64, total, true, None);
                set_status(Some(format!("Recebido (100%): {saved_name} ✓")));
                show_completion_toast(
                    "AirDrop · Recebido (100%) ✓",
                    &format!("{saved_name} (de {from_name}) · clique p/ abrir"),
                    true,
                    true,
                );
                let mut rec = RECEIVED.lock().unwrap_or_else(|e| e.into_inner());
                rec.insert(0, saved_name);
                rec.truncate(20);
                send_response(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#);
            } else {
                finish_transfer(written as u64, total, false, Some("Transferência interrompida.".into()));
                set_status(Some(format!("Transferência interrompida: {saved_name}")));
                show_completion_toast(
                    "AirDrop · Transferência interrompida",
                    &saved_name,
                    false,
                    false,
                );
                send_response(&mut stream, "500 Internal Server Error", "text/plain", b"Incomplete upload");
            }
        }
        _ => send_response(&mut stream, "404 Not Found", "text/plain", b"Not found"),
    }
}

fn send_response(stream: &mut TcpStream, status: &str, ct: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

const PAGE_HTML: &str = r#"<!doctype html>
<html lang="pt-BR"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Golden Glass AirDrop</title>
<style>
*{box-sizing:border-box;font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text",Segoe UI,sans-serif}
body{margin:0;min-height:100vh;background:linear-gradient(160deg,#0f172a,#1e293b);color:#f8fafc;display:flex;align-items:center;justify-content:center;padding:20px}
.card{width:100%;max-width:420px;background:rgba(255,255,255,.08);backdrop-filter:blur(24px);border:1px solid rgba(255,255,255,.16);border-radius:26px;padding:26px;box-shadow:0 24px 60px rgba(0,0,0,.4)}
h1{margin:0 0 6px;font-size:22px;font-weight:700;display:flex;align-items:center;gap:10px}
p{margin:0 0 20px;color:#cbd5e1;font-size:14px}
.btn{display:block;width:100%;padding:16px;border-radius:16px;border:none;background:#0a84ff;color:#fff;font-size:16px;font-weight:600;text-align:center;cursor:pointer}
.btn:active{transform:scale(.98);opacity:.9}
.status{margin-top:14px;font-size:13px;color:#93c5fd;min-height:18px;text-align:center}
.prog{margin-top:10px;background:rgba(255,255,255,.12);border-radius:999px;height:8px;overflow:hidden}
.prog-bar{height:100%;width:0%;background:#0a84ff;border-radius:999px;transition:width .12s linear}
.prog-bar.ok{background:#34c759}
.prog-bar.err{background:#ff453a}
.list{margin-top:22px;border-top:1px solid rgba(255,255,255,.12);padding-top:14px}
.list h2{margin:0 0 10px;font-size:13px;color:#94a3b8;text-transform:uppercase;letter-spacing:.04em}
.item{display:flex;justify-content:space-between;align-items:center;padding:10px 12px;border-radius:12px;background:rgba(255,255,255,.06);margin-bottom:8px;color:#f8fafc;text-decoration:none;font-size:14px}
</style></head><body><div class="card">
<h1>AirDrop</h1><p>Envie fotos, vídeos ou arquivos direto para o seu PC sem instalar nada.</p>
<input id="f" type="file" multiple hidden>
<button class="btn" onclick="document.getElementById('f').click()">Selecionar e Enviar</button>
<div class="status" id="st"></div>
<div class="prog" id="pw" hidden><div class="prog-bar" id="pb"></div></div>
<div class="list" id="dlwrap" hidden><h2>Disponível no PC</h2><div id="dl"></div></div>
</div><script>
const f=document.getElementById('f'),st=document.getElementById('st'),pw=document.getElementById('pw'),pb=document.getElementById('pb');
function fmtBytes(b){if(b>=1048576)return (b/1048576).toFixed(1).replace('.',',')+' MB';if(b>=1024)return Math.round(b/1024)+' KB';return b+' B';}
function uploadOne(file,idx,total){
  return new Promise((resolve,reject)=>{
    const xhr=new XMLHttpRequest();
    xhr.open('POST','/upload?name='+encodeURIComponent(file.name),true);
    xhr.upload.onprogress=(e)=>{
      if(!e.lengthComputable)return;
      const pct=Math.min(100,Math.round((e.loaded*100)/e.total));
      pw.hidden=false; pb.className='prog-bar'; pb.style.width=pct+'%';
      st.textContent=`Enviando (${idx}/${total}): ${file.name} · ${pct}% (${fmtBytes(e.loaded)} / ${fmtBytes(e.total)})`;
    };
    xhr.onload=()=>{if(xhr.status>=200&&xhr.status<300)resolve();else reject(new Error('HTTP '+xhr.status));};
    xhr.onerror=()=>reject(new Error('rede'));
    xhr.send(file);
  });
}
f.onchange=async()=>{
  const files=[...f.files]; if(!files.length)return;
  for(let i=0;i<files.length;i++){
    const file=files[i];
    pw.hidden=false; pb.className='prog-bar'; pb.style.width='0%';
    st.textContent=`Enviando (${i+1}/${files.length}): ${file.name} · 0%`;
    try{await uploadOne(file,i+1,files.length);}
    catch(e){pb.className='prog-bar err';st.textContent='Erro ao enviar '+file.name;return;}
  }
  pb.className='prog-bar ok'; pb.style.width='100%';
  st.textContent=`Concluído (100%) — ${files.length} arquivo(s) em Downloads\\GoldenGlass AirDrop ✓`;
  f.value='';
};
fetch('/files').then(r=>r.json()).then(list=>{
  if(!list.length)return;
  document.getElementById('dlwrap').hidden=false;
  const dl=document.getElementById('dl');
  list.forEach(it=>{
    const a=document.createElement('a');
    a.className='item'; a.href='/dl/'+it.id; a.textContent=it.name;
    dl.appendChild(a);
  });
}).catch(()=>{});
</script></body></html>"#;

// ------------------------------------------------------------------ pure-Rust QR Code (Version 2/3, ECC L, Byte mode)

/// Encodes a short ASCII/UTF-8 URL (up to 53 bytes) into a scannable QR matrix (`true` = dark module).
pub fn qr_matrix(text: &str) -> Option<Vec<Vec<bool>>> {
    let data = text.as_bytes();
    // (version, size, total_data_cw, ec_cw)
    let (ver, size, data_cw, ec_cw) = if data.len() <= 32 {
        (2usize, 25usize, 34usize, 10usize)
    } else if data.len() <= 53 {
        (3usize, 29usize, 55usize, 15usize)
    } else {
        return None;
    };

    // Bit stream: mode 0100 (byte), 8-bit length, payload, terminator, pad bytes
    let mut bits = Vec::new();
    let push_bits = |b: &mut Vec<bool>, val: u32, len: usize| {
        for i in (0..len).rev() {
            b.push(((val >> i) & 1) == 1);
        }
    };
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, data.len() as u32, 8);
    for &byte in data {
        push_bits(&mut bits, byte as u32, 8);
    }
    let max_bits = data_cw * 8;
    let term = (max_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut cw: Vec<u8> = bits
        .chunks(8)
        .map(|c| c.iter().fold(0u8, |acc, &bit| (acc << 1) | u8::from(bit)))
        .collect();
    let pads = [0xECu8, 0x11u8];
    let mut pi = 0;
    while cw.len() < data_cw {
        cw.push(pads[pi % 2]);
        pi += 1;
    }

    let ec = rs_encode(&cw, ec_cw);
    let mut all_cw = cw;
    all_cw.extend_from_slice(&ec);

    let mut m = vec![vec![false; size]; size];
    let mut func = vec![vec![false; size]; size];

    let set_mod = |m: &mut [Vec<bool>], func: &mut [Vec<bool>], r: isize, c: isize, v: bool| {
        if r >= 0 && c >= 0 && (r as usize) < size && (c as usize) < size {
            m[r as usize][c as usize] = v;
            func[r as usize][c as usize] = true;
        }
    };

    // Finder patterns + separators
    for &(fr, fc) in &[(0isize, 0isize), (0, size as isize - 7), (size as isize - 7, 0)] {
        for dr in -1..=7 {
            for dc in -1..=7 {
                let dark = if (0..=6).contains(&dr) && (0..=6).contains(&dc) {
                    dr == 0 || dr == 6 || dc == 0 || dc == 6 || ((2..=4).contains(&dr) && (2..=4).contains(&dc))
                } else {
                    false
                };
                set_mod(&mut m, &mut func, fr + dr, fc + dc, dark);
            }
        }
    }

    // Alignment pattern (ver 2: 18, ver 3: 22)
    let ac = if ver == 2 { 18isize } else { 22isize };
    for dr in -2isize..=2 {
        for dc in -2isize..=2 {
            let dark = dr.abs().max(dc.abs()) != 1;
            set_mod(&mut m, &mut func, ac + dr, ac + dc, dark);
        }
    }

    // Timing patterns
    for i in 8..size - 8 {
        let dark = i % 2 == 0;
        set_mod(&mut m, &mut func, 6, i as isize, dark);
        set_mod(&mut m, &mut func, i as isize, 6, dark);
    }

    // Dark module
    set_mod(&mut m, &mut func, (4 * ver + 9) as isize, 8, true);

    // Reserve format info cells
    for i in 0..9 {
        if i != 6 {
            func[8][i] = true;
            func[i][8] = true;
        }
    }
    for i in 0..8 {
        func[8][size - 1 - i] = true;
        func[size - 1 - i][8] = true;
    }

    // Place data bits in zig-zag columns with mask 0: (r + c) % 2 == 0
    let mut bit_idx = 0usize;
    let total_bits = all_cw.len() * 8;
    let mut col = size as isize - 1;
    let mut upward = true;
    while col > 0 {
        if col == 6 {
            col -= 1;
        }
        for step in 0..size {
            let r = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (col - dx) as usize;
                if !func[r][c] {
                    let raw = if bit_idx < total_bits {
                        ((all_cw[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) == 1
                    } else {
                        false
                    };
                    bit_idx += 1;
                    let masked = raw ^ ((r + c) % 2 == 0);
                    m[r][c] = masked;
                }
            }
        }
        upward = !upward;
        col -= 2;
    }

    // Format info for ECC L (01) + Mask 0 (000): 0x77C4 (15 bits, MSB first)
    const FMT_L_MASK0: u16 = 0x77C4;
    let fbit = |i: usize| ((FMT_L_MASK0 >> (14 - i)) & 1) == 1;
    let pos_a = [(8, 0), (8, 1), (8, 2), (8, 3), (8, 4), (8, 5), (8, 7), (8, 8), (7, 8), (5, 8), (4, 8), (3, 8), (2, 8), (1, 8), (0, 8)];
    for (i, &(r, c)) in pos_a.iter().enumerate() {
        m[r][c] = fbit(i);
    }
    for i in 0..7 {
        m[size - 1 - i][8] = fbit(i);
    }
    for i in 7..15 {
        m[8][size - 15 + i] = fbit(i);
    }
    Some(m)
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    res
}

fn rs_encode(data: &[u8], ec_len: usize) -> Vec<u8> {
    let mut gen = vec![1u8];
    let mut alpha = 1u8;
    for _ in 0..ec_len {
        let mut next = vec![0u8; gen.len() + 1];
        for (i, &g) in gen.iter().enumerate() {
            next[i] ^= g;
            next[i + 1] ^= gf_mul(g, alpha);
        }
        gen = next;
        alpha = gf_mul(alpha, 2);
    }
    let mut rem = vec![0u8; ec_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for i in 0..ec_len {
            rem[i] ^= gf_mul(gen[i + 1], factor);
        }
    }
    rem
}
