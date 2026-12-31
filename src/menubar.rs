//! macOS-style menu bar (port of MenuBarWindow.cs): Windows logo menu, the active app's name, generic app
//! menus that send real shortcuts to it, then status items (tray chevron, battery, network, search, Control
//! Center) and the clock. One layered window across the top of the primary screen with an acrylic accent
//! behind it, reserved as an AppBar so maximized windows stop under it. Drawn only when something changes.

use std::collections::HashMap;
use std::time::Duration;

use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{GetSystemPowerStatus, SetSuspendState, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, ReleaseCapture, SetCapture, TrackMouseEvent, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};
use crate::menu::{self, Entry};
use crate::shell::{self, Shell};
use crate::{push, Ev};

const H: f64 = 30.0;
const FONT_PX: f64 = 14.0;
const GLYPH_PX: f64 = 15.0;
const PAD_X: f64 = 9.0; // inside each button
const GAP: f64 = 1.0; // between buttons
const SIDE: f64 = 10.0; // from the screen edges
const CB_APPBAR: u32 = WM_APP + 21;
/// an update worker finished (update::take_install has its result)
pub(crate) const WM_UPDATE_DONE: u32 = WM_APP + 22;
const TIMER_TICK: usize = 1;
const TIMER_DISPLAY: usize = 2;
/// a new wallpaper has faded in: read the desktop again
const TIMER_WALLPAPER: usize = 3;
/// the solid-menu-bar crossfade (about 150 ms of 16 ms steps)
const TIMER_SOLID: usize = 4;
const SOLID_STEP: f32 = 16.0 / 150.0;
const WM_MOUSELEAVE: u32 = 0x02A3;

const VK_CONTROL: u8 = 0x11;
const VK_SHIFT: u8 = 0x10;
const VK_LWIN: u8 = 0x5B;
const VK_F11: u8 = 0x7A;

pub enum BarEv {
    UpdateDone,
    Down(i32),
    Move(i32),
    Leave,
    Up(i32),
    RightUp(i32),
    Timer(usize),
    AppBar(usize, isize),
    Display,
    Wallpaper,
    SpotlightShortcut,
}

/// What the bar asks the app to do.
pub enum BarAct {
    Quit,
    /// an update was put in place: start it and quit
    Restart,
    ToggleAutoHide,
    Fullscreen,
    /// a menu bar setting was switched; the app saves it to config.json
    Option(BarOpt, bool),
    /// open (or close, if it is the open one) a menu bar extra under the item spanning these screen px
    Flyout(Extra, i32, i32),
    OpenSettings,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BarOpt {
    BatteryPercent,
    AiUsage,
    TrayIcons,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Extra {
    Tray,
    Ai,
    Battery,
    Wifi,
    Bluetooth,
    ControlCenter,
    Calendar,
    Settings,
    Launchpad,
    Spotlight,
}

impl Extra {
    /// A panel of its own in the middle of the screen, not a drop-down under its menu bar item.
    pub fn centred(self) -> bool {
        matches!(self, Extra::Settings | Extra::Launchpad | Extra::Spotlight)
    }

    /// A window of its own (traffic lights, stays open, can be dragged), not a drop-down.
    pub fn is_window(self) -> bool {
        self == Extra::Settings
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Logo,
    App,
    Menu(&'static str),
    TaskMgr,
    Chevron,
    Ai,
    Battery,
    Net,
    Apps,
    Search,
    Cc,
    Update,
    Clock,
    Notif,
    Bluetooth,
    Island,
}

fn status_key(it: Item) -> Option<&'static str> {
    match it {
        Item::Chevron => Some("chevron"),
        Item::Ai => Some("ai"),
        Item::Battery => Some("battery"),
        Item::Net => Some("net"),
        Item::Bluetooth => Some("bt"),
        Item::Apps => Some("apps"),
        Item::Search => Some("search"),
        Item::Cc => Some("cc"),
        Item::Update => Some("update"),
        Item::Clock => Some("clock"),
        Item::Notif => Some("notif"),
        _ => None,
    }
}

fn status_item(key: &str) -> Option<Item> {
    match key {
        "chevron" => Some(Item::Chevron),
        "ai" => Some(Item::Ai),
        "battery" => Some(Item::Battery),
        "net" => Some(Item::Net),
        "bt" => Some(Item::Bluetooth),
        "apps" => Some(Item::Apps),
        "search" => Some(Item::Search),
        "cc" => Some(Item::Cc),
        "update" => Some(Item::Update),
        "clock" => Some(Item::Clock),
        "notif" => Some(Item::Notif),
        _ => None,
    }
}

#[derive(Clone, PartialEq)]
struct IslandMedia {
    title: String,
    playing: bool,
}

static ISLAND_MEDIA: std::sync::Mutex<Option<IslandMedia>> = std::sync::Mutex::new(None);

fn island_now() -> Option<IslandMedia> {
    ISLAND_MEDIA.lock().ok()?.clone()
}

fn watch_island() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| {
            use windows::Media::Control::{
                GlobalSystemMediaTransportControlsSessionManager as Manager,
                GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
            };
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let mut mgr = None;
            loop {
                if mgr.is_none() {
                    mgr = Manager::RequestAsync().and_then(|o| o.get()).ok();
                }
                let next = mgr.as_ref().and_then(|m| m.GetCurrentSession().ok()).and_then(|s| {
                    let info = s.GetPlaybackInfo().ok()?;
                    let status = info.PlaybackStatus().ok()?;
                    if status != Playback::Playing && status != Playback::Paused {
                        return None;
                    }
                    let props = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
                    let title = props.Title().ok()?.to_string();
                    if title.trim().is_empty() {
                        return None;
                    }
                    Some(IslandMedia {
                        title,
                        playing: status == Playback::Playing,
                    })
                });
                if let Ok(mut g) = ISLAND_MEDIA.lock() {
                    *g = next;
                }
                std::thread::sleep(Duration::from_millis(1500));
            }
        });
    });
}

fn island_toggle_play() {
    std::thread::spawn(|| {
        use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        if let Some(m) = Manager::RequestAsync().and_then(|o| o.get()).ok() {
            if let Ok(s) = m.GetCurrentSession() {
                let _ = s.TryTogglePlayPauseAsync().and_then(|o| o.get());
            }
        }
    });
}

struct Slot {
    item: Item,
    x: f64, // DIPs, button left
    w: f64, // button width (with padding)
}

// ------------------------------------------------------------------ status sources

fn power() -> Option<(u8, bool, bool)> {
    let mut ps = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut ps).ok()? };
    if ps.BatteryFlag == 128 || ps.BatteryLifePercent > 100 {
        return None; // no battery
    }
    let on_ac = ps.ACLineStatus == 1;
    Some((ps.BatteryLifePercent, on_ac, on_ac && ps.BatteryFlag & 8 != 0))
}

/// What the network icon shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Net {
    Wifi(u8), // bars 0-3
    Wired,
    /// connected, but no internet (local network only, or a captive portal not signed in yet)
    WifiLimited,
    WiredLimited,
    /// nothing connected
    Off,
}

pub mod net {
    use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};

    /// Connected SSID and its signal bars (0-3). Cheap: no scan.
    pub fn current() -> Option<(String, u8)> {
        let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
        if !p.IsWlanConnectionProfile().ok()? {
            return None;
        }
        let ssid = p.WlanConnectionProfileDetails().ok()?.GetConnectedSsid().ok()?.to_string();
        let bars = p.GetSignalBars().ok().and_then(|r| r.Value().ok()).map(bars).unwrap_or(3);
        (!ssid.is_empty()).then_some((ssid, bars))
    }

    /// The connected network wants a web sign-in before it passes traffic (hotel or campus Wi-Fi): Windows reports
    /// ConstrainedInternetAccess for it. Cheap, but the flyout calls it on its worker thread like the other reads.
    pub fn captive() -> bool {
        NetworkInformation::GetInternetConnectionProfile()
            .and_then(|p| p.GetNetworkConnectivityLevel())
            .is_ok_and(|l| l == NetworkConnectivityLevel::ConstrainedInternetAccess)
    }

    pub fn bars(signal: u8) -> u8 {
        match signal {
            4.. => 3,
            2 | 3 => 2,
            1 => 1,
            _ => 0,
        }
    }

    /// The best connected network right now as (is Wi-Fi, reaches the internet); None when nothing is connected.
    pub fn link() -> Option<(bool, bool)> {
        use windows::Networking::Connectivity::ConnectionProfile;
        let rate = |p: &ConnectionProfile| -> Option<(bool, bool, i32)> {
            let l = p.GetNetworkConnectivityLevel().ok()?;
            (l != NetworkConnectivityLevel::None).then(|| (p.IsWlanConnectionProfile().unwrap_or(false), l == NetworkConnectivityLevel::InternetAccess, l.0))
        };
        if let Some((w, i, _)) = NetworkInformation::GetInternetConnectionProfile().ok().and_then(|p| rate(&p)) {
            return Some((w, i));
        }
        // no internet profile: is anything connected at all (a LAN without internet, a Wi-Fi behind a portal)?
        let all = NetworkInformation::GetConnectionProfiles().ok()?;
        (0..all.Size().unwrap_or(0)).filter_map(|i| all.GetAt(i).ok()).filter_map(|p| rate(&p)).max_by_key(|r| (r.2, r.0)).map(|(w, i, _)| (w, i))
    }

    /// On a wired (or other non-Wi-Fi) connection.
    pub fn wired() -> bool {
        let Ok(p) = NetworkInformation::GetInternetConnectionProfile() else { return false };
        !p.IsWlanConnectionProfile().unwrap_or(true)
            && !p.IsWwanConnectionProfile().unwrap_or(true)
            && p.GetNetworkConnectivityLevel().map(|l| l != NetworkConnectivityLevel::None).unwrap_or(false)
    }
}

fn read_net() -> Net {
    match net::link() {
        None => Net::Off,
        Some((true, true)) => Net::Wifi(net::current().map_or(3, |c| c.1)),
        Some((false, true)) => Net::Wired,
        Some((true, false)) => Net::WifiLimited,
        Some((false, false)) => Net::WiredLimited,
    }
}

/// The network icon's state, read every 5 s on a thread of its own. The WinRT calls take ~7 ms on the UI
/// thread (measured 27 Nov 2026), which held up a dock frame every 5 s; here they hold up nothing.
static NET: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(u8::MAX);

fn watch_net() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("net-watch".into()).spawn(|| {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            loop {
                let c = match read_net() {
                    Net::Wifi(b) => b.min(3),
                    Net::Wired => 4,
                    Net::Off => 5,
                    Net::WifiLimited => 6,
                    Net::WiredLimited => 7,
                };
                NET.store(c, std::sync::atomic::Ordering::Relaxed);
                std::thread::sleep(Duration::from_secs(5));
            }
        });
    });
}

/// The last state the watcher read, or None before its first read.
fn net_now() -> Option<Net> {
    match NET.load(std::sync::atomic::Ordering::Relaxed) {
        b @ 0..=3 => Some(Net::Wifi(b)),
        4 => Some(Net::Wired),
        5 => Some(Net::Off),
        6 => Some(Net::WifiLimited),
        7 => Some(Net::WiredLimited),
        _ => None,
    }
}

fn clock_text_fmt(fmt: &str) -> String {
    const DAYS_EN: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    const DAYS_PT: [&str; 7] = ["Dom", "Seg", "Ter", "Qua", "Qui", "Sex", "Sáb"];
    const MONTHS_PT: [&str; 12] = ["Jan", "Fev", "Mar", "Abr", "Mai", "Jun", "Jul", "Ago", "Set", "Out", "Nov", "Dez"];
    let t = unsafe { GetLocalTime() };
    let hm = crate::i18n::hm(t.wHour, t.wMinute);
    let hms = format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond);
    let dow_pt = DAYS_PT[t.wDayOfWeek as usize % 7];
    let mon_pt = MONTHS_PT[(t.wMonth as usize + 11) % 12];
    let dow_en = DAYS_EN[t.wDayOfWeek as usize % 7];
    let mon_en = MONTHS_EN[(t.wMonth as usize + 11) % 12];
    let is_pt = crate::i18n::lang() == crate::i18n::Lang::PtBr;
    let is_zh = crate::i18n::lang() == crate::i18n::Lang::ZhCn;
    match fmt {
        "time_only" => hm,
        "time_seconds" => hms,
        "weekday_time" => {
            if is_zh {
                let day = ["日", "一", "二", "三", "四", "五", "六"][t.wDayOfWeek as usize % 7];
                format!("周{day}  {hm}")
            } else if is_pt {
                format!("{dow_pt}  {hm}")
            } else {
                format!("{dow_en}  {hm}")
            }
        }
        "date_time" => {
            if is_zh {
                format!("{}月{}日  {hm}", t.wMonth, t.wDay)
            } else if is_pt {
                format!("{} {mon_pt}  {hm}", t.wDay)
            } else {
                format!("{} {mon_en}  {hm}", t.wDay)
            }
        }
        "full_seconds" => {
            if is_zh {
                let day = ["日", "一", "二", "三", "四", "五", "六"][t.wDayOfWeek as usize % 7];
                format!("{}月{}日 周{day}   {hms}", t.wMonth, t.wDay)
            } else if is_pt {
                format!("{dow_pt} {} {mon_pt}   {hms}", t.wDay)
            } else {
                format!("{dow_en} {} {mon_en}   {hms}", t.wDay)
            }
        }
        _ => {
            if is_zh {
                let day = ["日", "一", "二", "三", "四", "五", "六"][t.wDayOfWeek as usize % 7];
                format!("{}月{}日 周{day}   {hm}", t.wMonth, t.wDay)
            } else if is_pt {
                format!("{dow_pt} {} {mon_pt}   {hm}", t.wDay)
            } else {
                format!("{dow_en} {} {mon_en}   {hm}", t.wDay)
            }
        }
    }
}

fn clock_text() -> String {
    let cfg = crate::config::Config::load();
    clock_text_fmt(&cfg.menu_clock_format)
}

// ------------------------------------------------------------------ input and system helpers

/// Press the keys in order, release them in reverse.
pub fn key(vks: &[u8]) {
    unsafe {
        for &vk in vks {
            keybd_event(vk, 0, KEYBD_EVENT_FLAGS(0), 0);
        }
        for &vk in vks.iter().rev() {
            keybd_event(vk, 0, KEYEVENTF_KEYUP, 0);
        }
    }
}

fn confirm(owner: HWND, q: &str) -> bool {
    let t = shell::wide(q);
    unsafe {
        MessageBoxW(owner, windows::core::PCWSTR(t.as_ptr()), w!("Golden Glass"), MB_OKCANCEL | MB_ICONQUESTION | MB_TOPMOST) == IDOK
    }
}

fn inform(owner: HWND, msg: &str) {
    let t = shell::wide(msg);
    unsafe {
        MessageBoxW(owner, windows::core::PCWSTR(t.as_ptr()), w!("Golden Glass"), MB_OK | MB_ICONINFORMATION | MB_TOPMOST);
    }
}

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

/// Where Task Manager's Startup apps page (and Settings > Apps > Startup) records an entry it turned off.
const STARTUP_APPROVED: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");

/// The command line in the Run key, if there is one.
fn run_value() -> Option<String> {
    unsafe {
        let mut buf = [0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, w!("MacDock"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).ok().ok()?;
        let n = (len as usize / 2).saturating_sub(1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

/// Turned off in Task Manager's Startup apps: the Run value is still there, but Windows skips it (#25: the menu
/// said "Open MacDock at Login" was on while nothing started). The first byte is odd when it is off.
fn startup_disabled() -> bool {
    unsafe {
        let mut buf = [0u8; 16];
        let mut len = buf.len() as u32;
        RegGetValueW(HKEY_CURRENT_USER, STARTUP_APPROVED, w!("MacDock"), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len)).is_ok()
            && len > 0
            && buf[0] & 1 == 1
    }
}

fn at_login() -> bool {
    run_value().is_some() && !startup_disabled()
}

fn set_run_value(k: HKEY) {
    if let Ok(exe) = std::env::current_exe() {
        let v = shell::wide(&format!("\"{}\"", exe.display()));
        unsafe {
            let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
            let _ = RegSetValueExW(k, w!("MacDock"), 0, REG_SZ, Some(bytes));
        }
    }
}

/// Clear Task Manager's "off" mark, so the Run value counts again.
fn clear_startup_disabled() {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, STARTUP_APPROVED, 0, KEY_SET_VALUE, &mut k).is_ok() {
            let _ = RegDeleteValueW(k, w!("MacDock"));
            let _ = RegCloseKey(k);
        }
    }
}

fn toggle_login() {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE | KEY_QUERY_VALUE, &mut k).is_err() {
            return;
        }
        if at_login() {
            let _ = RegDeleteValueW(k, w!("MacDock"));
        } else {
            set_run_value(k);
            clear_startup_disabled();
        }
        let _ = RegCloseKey(k);
    }
}

/// At start: when "Open MacDock at Login" is on but its Run value points at an exe that is no longer there
/// (macdock.exe moved, or unzipped again somewhere else), point it at this one, so the next login starts it (#25).
pub fn heal_login() {
    let Some(cmd) = run_value() else { return };
    let path = cmd.trim().trim_matches('"');
    if path.is_empty() || std::path::Path::new(path).is_file() {
        return;
    }
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE, &mut k).is_ok() {
            set_run_value(k);
            let _ = RegCloseKey(k);
        }
    }
}

// ------------------------------------------------------------------ window

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let x = (l.0 & 0xFFFF) as i16 as i32;
    match msg {
        WM_LBUTTONDOWN => push(Ev::Bar(h, BarEv::Down(x))),
        WM_MOUSEMOVE => push(Ev::Bar(h, BarEv::Move(x))),
        WM_MOUSELEAVE => push(Ev::Bar(h, BarEv::Leave)),
        WM_LBUTTONUP => push(Ev::Bar(h, BarEv::Up(x))),
        WM_RBUTTONUP => push(Ev::Bar(h, BarEv::RightUp(x))),
        WM_TIMER => push(Ev::Bar(h, BarEv::Timer(w.0))),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_DISPLAYCHANGE => push(Ev::Bar(h, BarEv::Display)),
        WM_SETTINGCHANGE if w.0 == SPI_SETDESKWALLPAPER.0 as usize => push(Ev::Bar(h, BarEv::Wallpaper)),
        WM_DPICHANGED => {
            push(Ev::Bar(h, BarEv::Display));
            return LRESULT(0); // we place ourselves
        }
        CB_APPBAR => push(Ev::Bar(h, BarEv::AppBar(w.0, l.0))),
        WM_UPDATE_DONE => push(Ev::Bar(h, BarEv::UpdateDone)),
        _ => {}
    }
    DefWindowProcW(h, msg, w, l)
}

pub fn create_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("MacDockMenuBar"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            w!("MacDockMenuBar"), w!("MacDock Menu Bar"), WS_POPUP, 0, 0, 1, 1, HWND::default(), HMENU::default(), hinst, None,
        )
        .unwrap()
    }
}

// ------------------------------------------------------------------ the bar

pub struct MenuBar {
    pub hwnd: HWND,
    pub display: crate::display::Display,
    shell: Shell,
    dpi: f64,
    screen_w: f64,
    screen_h: f64,
    appbar: bool,
    hidden: bool,
    /// up over a full-screen app: drawn on a dark strip of its own (see set_over_app)
    over_app: bool,
    tray: bool,
    ai: bool,
    battery_pct: bool,
    ai_gen: u64,
    ai_label: String,
    ai_pct: Option<f64>,
    ai_available: bool,
    ai_active: bool,
    surface: Option<Surface>,
    dark_text: bool, // the wallpaper behind the bar is bright, so the content is drawn black
    slots: Vec<Slot>,
    hover: Option<usize>,
    open: Option<usize>,  // its menu or flyout is up
    target: HWND,         // the last foreground window that isn't ours
    app_name: String,
    names: HashMap<u32, String>,
    clock: String,
    update: bool, // a newer release is out: dot on the logo, item in its menu
    battery: Option<(u8, bool, bool)>,
    net: Net,
    island: Option<IslandMedia>,
    edit_mode: bool,
    drag_item: Option<Item>,
    drag_start_x: i32,
    drag_moved: bool,
    cfg: crate::config::Config,
    tracking: bool,
    dirty: bool,
    pub auto_hide_dock: bool,
    solid_opt: bool,      // Settings: go solid while a maximized window is under the bar
    covered: bool,        // such a window is under the bar now
    solid_mix: f32,       // 0 = the usual bar, 1 = solid; crossfades to `covered`
    solid_dark: bool,     // the colour the solid bar takes: dark in Windows dark mode
    reduce_motion: bool,  // snap instead of crossfading
}

impl MenuBar {
    pub fn new(hwnd: HWND, tray: bool, ai: bool, battery_pct: bool) -> MenuBar {
        Self::new_on(hwnd, crate::display::Display::primary(), tray, ai, battery_pct)
    }

    pub fn new_on(hwnd: HWND, display: crate::display::Display, tray: bool, ai: bool, battery_pct: bool) -> MenuBar {
        let (sw, sh, dpi) = display.dimensions();
        let b = power();
        let n = read_net();
        watch_net();
        watch_island();
        MenuBar {
            hwnd, display, shell: Shell::default(), dpi, screen_w: sw, screen_h: sh, appbar: false, hidden: false, over_app: false, tray, battery_pct,
            ai, ai_gen: u64::MAX, ai_label: String::new(), ai_pct: None, ai_available: false, ai_active: false,
            surface: None, dark_text: false, slots: Vec::new(), hover: None, open: None, target: HWND::default(),
            app_name: "File Explorer".into(), names: HashMap::new(), clock: clock_text(), update: false, battery: b, net: n,
            island: island_now(),
            edit_mode: false,
            drag_item: None,
            drag_start_x: 0,
            drag_moved: false,
            cfg: crate::config::Config::load(),
            tracking: false, dirty: true, auto_hide_dock: false,
            solid_opt: false, covered: false, solid_mix: 0.0, solid_dark: false, reduce_motion: false,
        }
    }

    pub fn start(&mut self) {
        self.load_frost();
        unsafe {
            SetTimer(self.hwnd, TIMER_TICK, 1000, None);
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.place();
        self.on_foreground(unsafe { GetForegroundWindow() });
    }

    pub fn sync_cfg(&mut self, cfg: &crate::config::Config) {
        self.cfg = cfg.clone();
        self.dirty = true;
        self.render();
    }

    pub fn shutdown(&mut self) {
        self.unreserve();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn px(&self, v: f64) -> i32 {
        (v * self.dpi).round() as i32
    }

    /// Stretch across this monitor and reserve the top strip.
    fn place(&mut self) {
        if self.display.primary {
            self.display = crate::display::Display::primary();
        }
        let (sw, sh, dpi) = self.display.dimensions();
        (self.screen_w, self.screen_h, self.dpi) = (sw, sh, dpi);
        let r = self.display.rect;
        unsafe {
            let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, r.left, r.top, self.px(sw), self.px(H), SWP_NOACTIVATE);
        }
        self.surface = None;
        self.dirty = true;
        if !self.hidden {
            self.reserve();
        }
    }

    fn appbar_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: CB_APPBAR,
            uEdge: ABE_TOP,
            ..Default::default()
        }
    }

    fn reserve(&mut self) {
        let mut d = self.appbar_data();
        unsafe {
            if !self.appbar {
                if crate::taskbar::appbar_message(ABM_NEW, &mut d) == 0 {
                    return; // refused (e.g. we run at low integrity); maximized windows will slide under us
                }
                self.appbar = true;
            }
            d.rc = RECT {
                left: self.display.rect.left,
                top: self.display.rect.top,
                right: self.display.rect.left + self.px(self.screen_w),
                bottom: self.display.rect.top + self.px(H),
            };
            crate::taskbar::appbar_message(ABM_QUERYPOS, &mut d);
            d.rc.bottom = d.rc.top + self.px(H);
            crate::taskbar::appbar_message(ABM_SETPOS, &mut d);
        }
    }

    /// Explorer owns AppBar registrations; a new shell starts with an empty list.
    pub fn shell_restarted(&mut self) {
        self.appbar = false;
        self.reserve();
    }

    pub fn ensure_reservation(&mut self) {
        if !self.appbar {
            self.reserve();
        }
    }

    fn unreserve(&mut self) {
        if self.appbar {
            let mut d = self.appbar_data();
            unsafe {
                crate::taskbar::appbar_message(ABM_REMOVE, &mut d);
            }
            self.appbar = false;
        }
    }

    /// The bar is up over a full-screen app (MenuBarFullscreen) instead of over the wallpaper. Its content normally
    /// sits straight on the wallpaper, black or white to suit it; over an app that would be black text on a dark
    /// video one moment and white on a bright page the next. So there it gets a dark strip of its own and white
    /// content, like the macOS menu bar over a full-screen app.
    pub fn set_over_app(&mut self, on: bool) {
        if on != self.over_app {
            self.over_app = on;
            self.dirty = true;
            self.render();
        }
    }

    /// Out of the way while a fullscreen app (a game, a video) is in front.
    pub fn set_hidden(&mut self, on: bool) {
        if on == self.hidden {
            return;
        }
        self.hidden = on;
        unsafe {
            if on {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                let _ = KillTimer(self.hwnd, TIMER_TICK);
            } else {
                SetTimer(self.hwnd, TIMER_TICK, 1000, None);
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.tick();
                self.dirty = true;
                self.render();
            }
        }
    }

    pub fn on_foreground(&mut self, h: HWND) {
        if h.0.is_null() {
            return;
        }
        // Finder Beta lives inside our own process, so detect it before skipping self-PID windows.
        if crate::finder::is_window(h) {
            self.target = h;
            if self.app_name != "Finder" {
                self.app_name = "Finder".to_string();
                self.dirty = true;
                self.render();
            }
            return;
        }
        let pid = shell::window_pid(h);
        if pid == std::process::id() {
            return;
        }
        self.target = h;
        let name = match self.names.get(&pid) {
            Some(n) => n.clone(),
            None => {
                let (exe, aumid) = self.shell.process_info(pid);
                let aumid = shell::window_aumid(h).or(aumid);
                let is = |suffix: &str| exe.as_deref().is_some_and(|e| e.to_lowercase().ends_with(suffix));
                let name = if is("\\explorer.exe") {
                    "Finder".to_string()
                } else {
                    shell::friendly_name(exe.as_deref(), aumid.as_deref(), "Finder")
                };
                // a bare exe name ("notepad") reads better capitalized, like a real app name
                let mut c = name.chars();
                let name = match c.next() {
                    Some(f) if f.is_lowercase() => f.to_uppercase().chain(c).collect(),
                    _ => name,
                };
                // ApplicationFrameHost hosts many UWP apps under one pid: don't cache those
                if !is("applicationframehost.exe") {
                    self.names.insert(pid, name.clone());
                }
                name
            }
        };
        if name != self.app_name {
            self.app_name = name;
            self.dirty = true;
            self.render();
        }
    }

    /// Clock every second; battery too; the network every 5 s.
    fn tick(&mut self) {
        let c = clock_text_fmt(&self.cfg.menu_clock_format);
        if c != self.clock {
            self.clock = c;
            self.dirty = true;
        }
        let u = crate::update::available().is_some();
        if u != self.update {
            self.update = u;
            self.dirty = true;
        }
        let b = power();
        if b != self.battery {
            self.battery = b;
            self.dirty = true;
        }
        if self.ai {
            self.read_ai();
        }
        if let Some(n) = net_now().filter(|n| *n != self.net) {
            self.net = n;
            self.dirty = true;
        }
        let isl = island_now();
        if isl != self.island {
            self.island = isl;
            self.dirty = true;
        }
    }

    /// Pick up a new AI usage summary: ring = the limit closest to running out, text = burn rate while busy.
    fn read_ai(&mut self) {
        let g = crate::ai_usage::generation();
        if g == self.ai_gen {
            return;
        }
        self.ai_gen = g;
        let Some(s) = crate::ai_usage::summary() else { return };
        let rate = s.active_rate();
        let pct = s.worst_pct();
        let label = if let Some(r) = rate {
            crate::i18n::fmt!("{}/s", "{}/秒", crate::ai_usage::compact(r))
        } else {
            pct.map(|p| format!("{p:.0}%")).unwrap_or_default()
        };
        let available = s.providers().next().is_some();
        if label != self.ai_label || pct != self.ai_pct || available != self.ai_available || rate.is_some() != self.ai_active {
            self.ai_label = label;
            self.ai_pct = pct;
            self.ai_available = available;
            self.ai_active = rate.is_some();
            self.dirty = true;
        }
    }

    pub fn handle(&mut self, e: BarEv) -> Option<BarAct> {
        match e {
            BarEv::Down(x) => {
                if self.edit_mode {
                    if let Some(i) = self.slot_at(x) {
                        self.drag_item = Some(self.slots[i].item);
                        self.drag_start_x = x;
                        self.drag_moved = false;
                        unsafe {
                            let _ = SetCapture(self.hwnd);
                        }
                        self.dirty = true;
                        self.render();
                    }
                }
            }
            BarEv::Move(x) => {
                if !self.tracking {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                    self.tracking = true;
                }
                if self.edit_mode {
                    if let Some(it) = self.drag_item {
                        if self.drag_moved || (x - self.drag_start_x).abs() >= 6 {
                            self.drag_moved = true;
                            if self.apply_drag_reorder(it, x) {
                                self.render();
                            }
                        }
                        return None;
                    }
                }
                let h = self.slot_at(x);
                if h != self.hover {
                    self.hover = h;
                    self.dirty = true;
                }
            }
            BarEv::Leave => {
                self.tracking = false;
                if self.hover.is_some() {
                    self.hover = None;
                    self.dirty = true;
                }
            }
            BarEv::Up(x) => {
                if self.edit_mode {
                    if let Some(it) = self.drag_item.take() {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        let moved = self.drag_moved;
                        self.drag_moved = false;
                        if !moved && (x - self.drag_start_x).abs() < 12 {
                            // Short click exits Edit Mode immediately so menus never feel stuck/frozen
                            self.edit_mode = false;
                            self.dirty = true;
                            self.render();
                            return None;
                        }
                        self.apply_drag_reorder(it, x);
                        self.cfg.save();
                        self.dirty = true;
                        self.render();
                        return None;
                    }
                    // Clicking outside items exits edit mode
                    self.edit_mode = false;
                    self.drag_moved = false;
                    self.dirty = true;
                    self.render();
                    return None;
                }
                let i = self.slot_at(x)?;
                return self.click(i, x);
            }
            BarEv::RightUp(x) => {
                use crate::menu::{popup, Anchor, Entry};
                let mut entries: Vec<Entry> = Vec::new();
                let mut actions: Vec<u8> = Vec::new();
                let clicked = self.slot_at(x).map(|i| self.slots[i].item);
                match clicked {
                    Some(Item::Battery) => { entries.push(Entry::item("Economia de Energia…")); actions.push(1); }
                    Some(Item::Net) => { entries.push(Entry::item("Configurações de Wi-Fi / Rede…")); actions.push(2); }
                    Some(Item::Bluetooth) => { entries.push(Entry::item("Configurações de Bluetooth…")); actions.push(3); }
                    Some(Item::Clock) => { entries.push(Entry::item("Data e Hora do Windows…")); actions.push(4); }
                    Some(Item::Search) => { entries.push(Entry::item("Abrir Spotlight (Alt+Espaço)")); actions.push(5); }
                    Some(Item::Apps) => { entries.push(Entry::item("Abrir Launchpad")); actions.push(6); }
                    _ => {}
                }
                if !entries.is_empty() {
                    entries.push(Entry::Sep);
                    actions.push(0);
                }
                entries.push(Entry::item("Abrir Finder (Beta)"));
                actions.push(12);
                entries.push(Entry::item(if self.edit_mode { "Concluir reordenação" } else { "Reordenar ícones da barra" }));
                actions.push(10);
                entries.push(Entry::item("Configurações do Golden Glass…"));
                actions.push(11);
                let ax = self.display.rect.left + x;
                let ay = self.display.rect.top + self.px(H);
                if let Some(idx) = popup(self.hwnd, &entries, Anchor::Point(ax, ay), self.dpi) {
                    match actions.get(idx).copied().unwrap_or(0) {
                        1 => shell::launch("ms-settings:batterysaver"),
                        2 => shell::launch("ms-settings:network-wifi"),
                        3 => shell::launch("ms-settings:bluetooth"),
                        4 => shell::launch("ms-settings:dateandtime"),
                        5 => return Some(BarAct::Flyout(Extra::Spotlight, ax, ax)),
                        6 => return Some(BarAct::Flyout(Extra::Launchpad, ax, ax)),
                        10 => {
                            self.edit_mode = !self.edit_mode;
                            self.drag_item = None;
                            self.drag_moved = false;
                            self.dirty = true;
                            self.render();
                        }
                        11 => return Some(BarAct::OpenSettings),
                        12 => crate::finder::open(self.hwnd, None),
                        _ => {}
                    }
                }
                return None;
            }
            BarEv::SpotlightShortcut => {
                return Some(BarAct::Flyout(Extra::Spotlight, self.display.rect.left + self.px(self.screen_w / 2.0), self.display.rect.left + self.px(self.screen_w / 2.0)));
            }
            BarEv::Timer(TIMER_TICK) => self.tick(),
            BarEv::Timer(TIMER_DISPLAY) => {
                unsafe {
                    let _ = KillTimer(self.hwnd, TIMER_DISPLAY);
                }
                self.place();
            }
            BarEv::Timer(TIMER_WALLPAPER) => {
                unsafe { let _ = KillTimer(self.hwnd, TIMER_WALLPAPER); }
                crate::gfx::forget_desktop();
                crate::flyout::forget_backdrop();
                self.load_frost();
            }
            BarEv::Timer(TIMER_SOLID) => self.step_solid(),
            BarEv::Timer(_) => {}
            BarEv::Display => unsafe {
                // let Windows settle (several messages arrive per change), then refit once
                SetTimer(self.hwnd, TIMER_DISPLAY, 400, None);
            },
            BarEv::AppBar(1 /* ABN_POSCHANGED */, _) => {
                if !self.hidden {
                    self.reserve();
                }
            }
            BarEv::AppBar(2 /* ABN_FULLSCREENAPP */, _) => return Some(BarAct::Fullscreen),
            BarEv::AppBar(..) => {}
            BarEv::UpdateDone => return self.update_done(),
            BarEv::Wallpaper => {
                crate::gfx::forget_desktop();
                crate::flyout::forget_backdrop();
                self.load_frost();
                unsafe { SetTimer(self.hwnd, TIMER_WALLPAPER, 3500, None) };
                self.render();
            }
        }
        self.render();
        None
    }

    /// Settings: the solid mode is on or off. Off, a bar that is solid right now goes back to the usual look.
    pub fn set_solid_option(&mut self, on: bool) {
        self.solid_opt = on;
        if !on {
            self.set_covered(false);
            self.render();
        }
    }

    /// Settings: Reduce motion snaps the solid bar instead of crossfading it.
    pub fn set_reduce_motion(&mut self, on: bool) {
        self.reduce_motion = on;
    }

    /// Once per refresh (main.rs, next to the fullscreen check): is a maximized window under the bar? Asks Windows
    /// only while the option is on (a walk over the top-level windows); no hooks, no timer of its own.
    pub fn poll_covered(&mut self) {
        if !self.solid_opt || self.hidden {
            return;
        }
        // a full-screen window covers the bar too, but there the bar has its dark strip instead (set_over_app)
        let covered = !self.over_app && unsafe { covers_bar(self.px(H)) };
        self.set_covered(covered);
        self.render();
    }

    fn set_covered(&mut self, on: bool) {
        if on == self.covered {
            return;
        }
        self.covered = on;
        if on {
            self.solid_dark = crate::sysctl::system_dark();
        }
        if self.reduce_motion {
            self.solid_mix = if on { 1.0 } else { 0.0 };
            self.dirty = true;
        } else {
            unsafe { SetTimer(self.hwnd, TIMER_SOLID, 16, None) };
        }
    }

    /// One frame of the crossfade; the timer stops once the bar has reached its state.
    fn step_solid(&mut self) {
        let target = if self.covered { 1.0 } else { 0.0 };
        self.solid_mix = if self.solid_mix < target { (self.solid_mix + SOLID_STEP).min(target) } else { (self.solid_mix - SOLID_STEP).max(target) };
        self.dirty = true;
        if self.solid_mix == target {
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_SOLID);
            }
        }
    }

    /// Draw again from scratch (the interface language changed).
    pub fn redraw(&mut self) {
        self.dirty = true;
        self.render();
    }

    /// Update the bar's live configuration copy (e.g. status icon order) and re-layout immediately.
    pub fn set_config(&mut self, cfg: &crate::config::Config) {
        self.cfg = cfg.clone();
        self.dirty = true;
        self.render();
    }

    /// A menu bar option changed in the Settings panel.
    pub fn set_option(&mut self, o: BarOpt, on: bool) {
        let f = match o {
            BarOpt::BatteryPercent => &mut self.battery_pct,
            BarOpt::AiUsage => &mut self.ai,
            BarOpt::TrayIcons => &mut self.tray,
        };
        if *f == on {
            return;
        }
        *f = on;
        if o == BarOpt::AiUsage && on {
            self.ai_gen = u64::MAX;
        }
        self.dirty = true;
        self.render();
    }

    /// The extra under this item has closed (or opened): keep its button lit while it is up.
    pub fn set_open_extra(&mut self, e: Option<Extra>) {
        let want = e.and_then(|e| {
            self.slots.iter().position(|s| {
                matches!((s.item, e), (Item::Chevron, Extra::Tray) | (Item::Ai, Extra::Ai) | (Item::Battery, Extra::Battery) | (Item::Net, Extra::Wifi) | (Item::Bluetooth, Extra::Bluetooth) | (Item::Cc, Extra::ControlCenter) | (Item::Clock, Extra::Calendar) | (Item::Apps, Extra::Launchpad) | (Item::Search, Extra::Spotlight))
            })
        });
        if want != self.open {
            self.open = want;
            self.dirty = true;
            self.render();
        }
    }

    /// Screen px span of an extra's button, for placing its flyout.
    pub fn extra_span(&self, e: Extra) -> Option<(i32, i32)> {
        let item = match e {
            Extra::Tray => Item::Chevron,
            Extra::Ai => Item::Ai,
            Extra::Battery => Item::Battery,
            Extra::Wifi => Item::Net,
            Extra::Bluetooth => Item::Bluetooth,
            Extra::ControlCenter => Item::Cc,
            Extra::Calendar => Item::Clock,
            Extra::Settings => Item::Logo,
            Extra::Launchpad => Item::Apps,
            Extra::Spotlight => Item::Search,
        };
        self.slots.iter().find(|s| s.item == item).map(|s| (self.display.rect.left + self.px(s.x), self.display.rect.left + self.px(s.x + s.w)))
    }

    pub fn refresh(&mut self) {
        self.dirty = true;
        self.render();
    }

    pub fn dpi(&self) -> f64 {
        self.dpi
    }

    pub fn bottom_px(&self) -> i32 {
        self.display.rect.top + self.px(H)
    }

    fn apply_drag_reorder(&mut self, it: Item, x: i32) -> bool {
        let xd = x as f64 / self.dpi;
        let old_order = self.cfg.menu_status_order.clone();
        let old_logo = self.cfg.menu_pos_logo.clone();
        let old_app = self.cfg.menu_pos_app.clone();
        let old_menus = self.cfg.menu_pos_menus.clone();
        let old_island = self.cfg.menu_pos_island.clone();
        let old_clock = self.cfg.menu_pos_clock.clone();
        let old_status = self.cfg.menu_pos_status.clone();

        if let Some(src_key) = status_key(it) {
            let src_x = self.slots.iter().find(|s| s.item == it).map(|s| s.x + s.w / 2.0);
            // Find the nearest status/clock slot to reorder relative to it
            let target = self
                .slots
                .iter()
                .filter(|s| status_key(s.item).is_some() && s.item != it)
                .min_by(|a, b| {
                    let da = ((a.x + a.w / 2.0) - xd).abs();
                    let db = ((b.x + b.w / 2.0) - xd).abs();
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                });
            if let Some(t) = target {
                if let Some(dst_key) = status_key(t.item) {
                    let target_zone = match t.item {
                        Item::Clock | Item::Notif => self.cfg.menu_pos_clock.clone(),
                        _ => self.cfg.menu_pos_status.clone(),
                    };
                    let frac = xd / self.screen_w.max(1.0);
                    let drop_zone = if frac < 0.33 { "left" } else if frac > 0.66 { "right" } else { "center" };
                    if drop_zone == target_zone || (t.x - 24.0..=t.x + t.w + 24.0).contains(&xd) {
                        let dst_mid = t.x + t.w / 2.0;
                        // Avoid ping-ponging when widths differ: require crossing the target slot's midpoint
                        // in the direction of the move before swapping.
                        let cross_ok = match src_x {
                            Some(sx) if dst_mid > sx => xd >= dst_mid,
                            Some(sx) if dst_mid < sx => xd <= dst_mid,
                            _ => true,
                        };
                        if cross_ok {
                            let mut order = self.cfg.menu_status_order.clone();
                            for &def in &crate::config::DEFAULT_STATUS_ORDER {
                                if !order.iter().any(|k| k == def) {
                                    order.push(def.to_string());
                                }
                            }
                            order.retain(|k| k != src_key);
                            if let Some(pos) = order.iter().position(|k| k == dst_key) {
                                let after = xd > dst_mid;
                                let idx = if after { pos + 1 } else { pos };
                                order.insert(idx, src_key.to_string());
                            } else {
                                order.push(src_key.to_string());
                            }
                            self.cfg.menu_status_order = order;
                            match it {
                                Item::Clock | Item::Notif => self.cfg.menu_pos_clock = target_zone,
                                _ => self.cfg.menu_pos_status = target_zone,
                            }
                        }
                        let changed = self.cfg.menu_status_order != old_order
                            || self.cfg.menu_pos_clock != old_clock
                            || self.cfg.menu_pos_status != old_status;
                        if changed {
                            self.dirty = true;
                        }
                        return changed;
                    }
                }
            }
        }
        let frac = xd / self.screen_w.max(1.0);
        let zone = if frac < 0.33 { "left" } else if frac > 0.66 { "right" } else { "center" };
        match it {
            Item::Logo => self.cfg.menu_pos_logo = zone.into(),
            Item::App => self.cfg.menu_pos_app = zone.into(),
            Item::Menu(_) | Item::TaskMgr => self.cfg.menu_pos_menus = zone.into(),
            Item::Island => self.cfg.menu_pos_island = zone.into(),
            Item::Clock | Item::Notif => self.cfg.menu_pos_clock = zone.into(),
            _ => self.cfg.menu_pos_status = zone.into(),
        }
        let changed = self.cfg.menu_status_order != old_order
            || self.cfg.menu_pos_logo != old_logo
            || self.cfg.menu_pos_app != old_app
            || self.cfg.menu_pos_menus != old_menus
            || self.cfg.menu_pos_island != old_island
            || self.cfg.menu_pos_clock != old_clock
            || self.cfg.menu_pos_status != old_status;
        if changed {
            self.dirty = true;
        }
        changed
    }

    fn slot_at(&self, x_px: i32) -> Option<usize> {
        let x = x_px as f64 / self.dpi;
        self.slots.iter().position(|s| x >= s.x - GAP && x < s.x + s.w + GAP)
    }

    fn click(&mut self, i: usize, x_px: i32) -> Option<BarAct> {
        let s = &self.slots[i];
        let (l, r) = (self.display.rect.left + self.px(s.x), self.display.rect.left + self.px(s.x + s.w));
        match s.item {
            Item::Logo | Item::App | Item::Menu(_) => return self.show_menu(i),
            Item::TaskMgr => {
                crate::shell::launch("taskmgr.exe");
                return None;
            }
            Item::Chevron => return Some(BarAct::Flyout(Extra::Tray, l, r)),
            Item::Ai => return Some(BarAct::Flyout(Extra::Ai, l, r)),
            Item::Battery => return Some(BarAct::Flyout(Extra::Battery, l, r)),
            Item::Net => return Some(BarAct::Flyout(Extra::Wifi, l, r)),
            Item::Bluetooth => return Some(BarAct::Flyout(Extra::Bluetooth, l, r)),
            Item::Cc => return Some(BarAct::Flyout(Extra::ControlCenter, l, r)),
            Item::Island => {
                let rel = x_px as f64 / self.dpi - s.x;
                if rel >= s.w - 28.0 {
                    island_toggle_play();
                    if let Some(m) = self.island.as_mut() {
                        m.playing = !m.playing;
                        self.dirty = true;
                        self.render();
                    }
                    return None;
                }
                let cx = self.display.rect.left + self.px(s.x + s.w / 2.0);
                crate::fly_island::toggle(self.hwnd, cx, self.display.rect.top + self.px(H));
                return None;
            }
            Item::Notif => {
                crate::fly_notif::toggle(self.hwnd, r, self.display.rect.top + self.px(H));
                return None;
            }
            Item::Update => {
                if let Some((v, url)) = crate::update::available() {
                    return self.offer_update(&v, &url);
                }
                return None;
            }
            Item::Search => return Some(BarAct::Flyout(Extra::Spotlight, l, r)),
            Item::Apps => return Some(BarAct::Flyout(Extra::Launchpad, l, r)),
            Item::Clock => return Some(BarAct::Flyout(Extra::Calendar, l, r)),
        }
    }

    // -------------------------------------------------------------- menus

    fn show_menu(&mut self, mut i: usize) -> Option<BarAct> {
        loop {
            let (entries, acts) = self.menu_entries(self.slots[i].item);
            self.open = Some(i);
            self.dirty = true;
            self.render();
            let left = self.display.rect.left + self.px(self.slots[i].x);
            let top = self.display.rect.top + self.px(H) + 1;
            let result = menu::bar_popup(self.hwnd, &entries, left, top, self.dpi);
            self.open = None;
            self.hover = None;
            self.dirty = true;
            if let menu::MenuResult::BarClick(x) = result {
                if let Some(next) = self.slot_at(x).filter(|&next| next != i) {
                    if matches!(self.slots[next].item, Item::Logo | Item::App | Item::Menu(_)) {
                        i = next;
                        continue;
                    }
                    self.render();
                    return self.click(next, x);
                }
            }
            self.render();
            return match result {
                menu::MenuResult::Chosen(row) => {
                    let act = acts.into_iter().nth(row)?;
                    if matches!(act, Do::GoldenGlassMenu) {
                        let (gg_entries, gg_acts) = self.golden_glass_menu();
                        let gg_res = menu::bar_popup(self.hwnd, &gg_entries, left, top, self.dpi);
                        return match gg_res {
                            menu::MenuResult::Chosen(r) => self.run(gg_acts.into_iter().nth(r)?),
                            _ => None,
                        };
                    }
                    self.run(act)
                }
                _ => None,
            };
        }
    }

    fn menu_entries(&self, item: Item) -> (Vec<Entry>, Vec<Do>) {
        let app = self.display_app_name().to_string();
        match item {
            Item::Logo => self.system_menu(),
            Item::App => {
                let mut rows = vec![
                    (Entry::item(crate::i18n::fill("Hide {}", &app)).icon('\u{E70A}'), Do::HideApp),
                    (Entry::item("Hide Others").icon('\u{E70B}'), Do::HideOthers),
                ];
                let app_low = app.to_lowercase();
                let is_shell_app = ["finder", "explorer", "explorador", "área de trabalho", "desktop", "program manager"]
                    .iter()
                    .any(|n| app_low.contains(n));
                if is_shell_app && self.cfg.menu_task_mgr {
                    rows.push((Entry::Sep, Do::None));
                    rows.push((Entry::item("Gerenciador de Tarefas").icon('\u{E9D9}').gesture("Ctrl+Shift+Esc"), Do::Launch("taskmgr.exe")));
                }
                rows.push((Entry::Sep, Do::None));
                rows.push((Entry::item(crate::i18n::fill("Quit {}", &app)).icon('\u{E8BB}'), Do::QuitApp));
                split(rows)
            }
            Item::Menu("File") => split(vec![
                (Entry::item("New Window").icon('\u{E8A7}').gesture("Ctrl+N"), Do::Keys(&[VK_CONTROL, b'N'])),
                (Entry::item("New Tab").icon('\u{E710}').gesture("Ctrl+T"), Do::Keys(&[VK_CONTROL, b'T'])),
                (Entry::item("Open…").icon('\u{E8E5}').gesture("Ctrl+O"), Do::Keys(&[VK_CONTROL, b'O'])),
                (Entry::Sep, Do::None),
                (Entry::item("Save").icon('\u{E74E}').gesture("Ctrl+S"), Do::Keys(&[VK_CONTROL, b'S'])),
                (Entry::item("Save As…").icon('\u{E792}').gesture("Ctrl+Shift+S"), Do::Keys(&[VK_CONTROL, VK_SHIFT, b'S'])),
                (Entry::item("Print…").icon('\u{E749}').gesture("Ctrl+P"), Do::Keys(&[VK_CONTROL, b'P'])),
                (Entry::Sep, Do::None),
                (Entry::item("Close Window").icon('\u{E8BB}').gesture("Alt+F4"), Do::CloseWindow),
            ]),
            Item::Menu("Edit") => split(vec![
                (Entry::item("Undo").icon('\u{E7A7}').gesture("Ctrl+Z"), Do::Keys(&[VK_CONTROL, b'Z'])),
                (Entry::item("Redo").icon('\u{E7A6}').gesture("Ctrl+Y"), Do::Keys(&[VK_CONTROL, b'Y'])),
                (Entry::Sep, Do::None),
                (Entry::item("Cut").icon('\u{E8C6}').gesture("Ctrl+X"), Do::Keys(&[VK_CONTROL, b'X'])),
                (Entry::item("Copy").icon('\u{E8C8}').gesture("Ctrl+C"), Do::Keys(&[VK_CONTROL, b'C'])),
                (Entry::item("Paste").icon('\u{E77F}').gesture("Ctrl+V"), Do::Keys(&[VK_CONTROL, b'V'])),
                (Entry::item("Select All").icon('\u{E8B3}').gesture("Ctrl+A"), Do::Keys(&[VK_CONTROL, b'A'])),
                (Entry::Sep, Do::None),
                (Entry::item("Find…").icon('\u{E721}').gesture("Ctrl+F"), Do::Keys(&[VK_CONTROL, b'F'])),
                (Entry::Sep, Do::None),
                (Entry::item("Emoji & Symbols").icon('\u{E76E}').gesture("Win+."), Do::Keys(&[VK_LWIN, 0xBE])),
            ]),
            Item::Menu("View") => split(vec![
                (Entry::item("Enter Full Screen").icon('\u{E740}').gesture("F11"), Do::Keys(&[VK_F11])),
                (Entry::Sep, Do::None),
                (Entry::item("Zoom In").icon('\u{E8A3}').gesture("Ctrl+="), Do::Keys(&[VK_CONTROL, 0xBB])),
                (Entry::item("Zoom Out").icon('\u{E71F}').gesture("Ctrl+-"), Do::Keys(&[VK_CONTROL, 0xBD])),
                (Entry::item("Actual Size").icon('\u{E7E7}').gesture("Ctrl+0"), Do::Keys(&[VK_CONTROL, b'0'])),
            ]),
            Item::Menu("Window") => {
                let mut rows = vec![
                    (Entry::item("Minimize").icon('\u{E921}').gesture("Win+↓"), Do::Minimize),
                    (Entry::item("Zoom").icon('\u{E922}'), Do::Zoom),
                    (Entry::Sep, Do::None),
                    (Entry::item("Move to Left Half").icon('\u{E76B}').gesture("Win+←"), Do::Keys(&[VK_LWIN, 0x25])),
                    (Entry::item("Move to Right Half").icon('\u{E76C}').gesture("Win+→"), Do::Keys(&[VK_LWIN, 0x27])),
                ];
                if crate::finder::is_window(self.target) {
                    rows.push((Entry::item("Centralizar na Tela").icon('\u{E753}'), Do::CenterFinder));
                }
                rows.push((Entry::Sep, Do::None));
                rows.push((Entry::item("Mission Control").icon('\u{E7F4}').gesture("Win+Tab"), Do::KeysNow(&[VK_LWIN, 0x09])));
                split(rows)
            }
            Item::Menu(_) => split(vec![
                (Entry::item(crate::i18n::fill("{} Help", &app)).icon('\u{E897}').gesture("F1"), Do::Keys(&[0x70])),
                (Entry::item("Windows Tips").icon('\u{E82F}'), Do::Launch("ms-get-started:")),
            ]),
            _ => unreachable!("only menu titles have entries"),
        }
    }

    fn system_menu(&self) -> (Vec<Entry>, Vec<Do>) {
        split(vec![
            (Entry::item("About This PC").icon('\u{E946}'), Do::AboutPc),
            (Entry::item("Golden Glass ▸").icon('\u{E713}'), Do::GoldenGlassMenu),
            (Entry::Sep, Do::None),
            (Entry::item("System Settings…").icon('\u{E713}'), Do::Launch("ms-settings:")),
            (Entry::item("Microsoft Store…").icon('\u{E719}'), Do::Launch("ms-windows-store:")),
            (Entry::Sep, Do::None),
            (Entry::item("Force Quit…").icon('\u{E9D9}').gesture("Ctrl+Shift+Esc"), Do::Launch("taskmgr.exe")),
            (Entry::Sep, Do::None),
            (Entry::item("Sleep").icon('\u{E708}'), Do::Sleep),
            (Entry::item("Restart…").icon('\u{E777}'), Do::Restart),
            (Entry::item("Shut Down…").icon('\u{E7E8}'), Do::ShutDown),
            (Entry::Sep, Do::None),
            (Entry::item("Lock Screen").icon('\u{E72E}').gesture("Win+L"), Do::Lock),
            (Entry::Sep, Do::None),
            (Entry::item("Sair do Golden Glass").icon('\u{E8BB}'), Do::Quit),
        ])
    }

    fn golden_glass_menu(&self) -> (Vec<Entry>, Vec<Do>) {
        split(vec![
            match crate::update::available() {
                Some((v, _)) => (Entry::item(crate::i18n::fill("Atualização Disponível: Golden Glass {}…", &v.to_string())).icon('\u{E895}'), Do::OpenUpdate),
                None => (Entry::item("Verificar Atualizações…").icon('\u{E895}'), Do::CheckUpdate),
            },
            (Entry::Sep, Do::None),
            (Entry::item("Show Battery Percentage").icon('\u{E83F}').checked(self.battery_pct), Do::Opt(BarOpt::BatteryPercent)),
            (Entry::item("Show AI Usage").icon('\u{E99A}').checked(self.ai), Do::Opt(BarOpt::AiUsage)),
            (Entry::item("Show Tray Icons").icon('\u{E74C}').checked(self.tray), Do::Opt(BarOpt::TrayIcons)),
            (Entry::Sep, Do::None),
            (Entry::item("Automatically Hide Dock").icon('\u{E741}').checked(self.auto_hide_dock), Do::AutoHide),
            (Entry::item("Abrir Golden Glass ao Iniciar").icon('\u{E7B5}').checked(at_login()), Do::Login),
            (Entry::item("Organizar Barra Superior").icon('\u{E70F}').checked(self.edit_mode), Do::ToggleEditBar),
            (Entry::Sep, Do::None),
            (Entry::item("Configurações do Golden Glass…").icon('\u{E713}'), Do::Settings),
            (Entry::item("Reiniciar Golden Glass").icon('\u{E72C}'), Do::RestartApp),
        ])
    }

    fn target_ok(&self) -> bool {
        !self.target.0.is_null() && unsafe { IsWindow(self.target) }.as_bool()
    }

    fn run(&mut self, d: Do) -> Option<BarAct> {
        match d {
            Do::None => {}
            Do::Keys(k) => {
                // Native Finder runs inside our own process and ignores synthetic Win+Arrows / generic menu shortcuts.
                if crate::finder::is_window(self.target) {
                    match k {
                        &[VK_LWIN, 0x25] => {
                            crate::finder::snap_half(true);
                            return None;
                        }
                        &[VK_LWIN, 0x27] => {
                            crate::finder::snap_half(false);
                            return None;
                        }
                        &[VK_CONTROL, b'N'] => {
                            crate::finder::open(self.hwnd, None);
                            return None;
                        }
                        _ => {}
                    }
                }
                // hand focus back to the app the user was in, then send it the shortcut
                if self.target_ok() {
                    shell::activate(self.target);
                    std::thread::sleep(Duration::from_millis(90));
                    key(k);
                }
            }
            Do::KeysNow(k) => key(k),
            Do::Launch(t) => shell::launch(t),
            Do::CenterFinder => crate::finder::center_in_view(),
            Do::HideApp | Do::QuitApp | Do::HideOthers => {
                if crate::finder::is_window(self.target) {
                    match d {
                        Do::HideApp => crate::finder::minimize_window(),
                        Do::QuitApp => crate::finder::close_window(),
                        Do::HideOthers => {
                            let me = std::process::id();
                            for w in self.shell.app_windows() {
                                if w.pid != me {
                                    shell::minimize(w.hwnd);
                                }
                            }
                        }
                        _ => {}
                    }
                } else if self.target_ok() {
                    let pid = shell::window_pid(self.target);
                    for w in self.shell.app_windows() {
                        match d {
                            Do::HideApp if w.pid == pid => shell::minimize(w.hwnd),
                            Do::HideOthers if w.pid != pid => shell::minimize(w.hwnd),
                            Do::QuitApp if w.pid == pid => shell::close(w.hwnd),
                            _ => {}
                        }
                    }
                }
            }
            Do::CloseWindow => {
                if crate::finder::is_window(self.target) {
                    crate::finder::close_window();
                } else if self.target_ok() {
                    shell::close(self.target);
                }
            }
            Do::Minimize => {
                if crate::finder::is_window(self.target) {
                    crate::finder::minimize_window();
                } else if self.target_ok() {
                    shell::minimize(self.target);
                }
            }
            Do::Zoom => {
                if crate::finder::is_window(self.target) {
                    crate::finder::toggle_zoom();
                } else if self.target_ok() {
                    let cmd = if unsafe { IsZoomed(self.target) }.as_bool() { SC_RESTORE } else { SC_MAXIMIZE };
                    unsafe {
                        let _ = PostMessageW(self.target, WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
                    }
                }
            }
            Do::Sleep => unsafe {
                let _ = SetSuspendState(false, false, false);
            },
            Do::Restart => {
                if confirm(self.hwnd, crate::i18n::t("Restart now?")) {
                    shell::run_hidden("shutdown.exe", "/r /t 0");
                }
            }
            Do::RestartApp => return Some(BarAct::Restart),
            Do::ShutDown => {
                if confirm(self.hwnd, crate::i18n::t("Shut down now?")) {
                    shell::run_hidden("shutdown.exe", "/s /t 0");
                }
            }
            Do::Lock => unsafe {
                let _ = LockWorkStation();
            },
            Do::AutoHide => return Some(BarAct::ToggleAutoHide),
            Do::Opt(o) => {
                let f = match o {
                    BarOpt::BatteryPercent => &mut self.battery_pct,
                    BarOpt::AiUsage => &mut self.ai,
                    BarOpt::TrayIcons => &mut self.tray,
                };
                *f = !*f;
                let on = *f;
                if o == BarOpt::AiUsage && on {
                    self.ai_gen = u64::MAX; // read the summary again on the next tick
                }
                self.dirty = true;
                self.render();
                return Some(BarAct::Option(o, on));
            }
            Do::Login => toggle_login(),
            Do::ToggleEditBar => {
                self.edit_mode = !self.edit_mode;
                self.drag_item = None;
                self.drag_moved = false;
                self.dirty = true;
                self.render();
            }
            Do::GoldenGlassMenu => {}
            Do::AboutPc => crate::fly_about::open(self.hwnd),
            Do::Settings => return Some(BarAct::OpenSettings),
            Do::OpenUpdate => {
                if let Some((v, url)) = crate::update::available() {
                    return self.offer_update(&v, &url);
                }
            }
            Do::CheckUpdate => {
                let cur = crate::update::CURRENT;
                match crate::update::check() {
                    Ok(Some((v, url))) => {
                        self.update = true;
                        return self.offer_update(&v, &url);
                    }
                    Ok(None) => {
                        crate::fly_update::open_up_to_date(self.hwnd, cur.to_string());
                    }
                    Err(e) => {
                        let msg = if crate::i18n::lang() == crate::i18n::Lang::PtBr {
                            format!("Não foi possível verificar atualizações: {e}.")
                        } else {
                            crate::i18n::fmt!("Could not check for updates: {e}.", "检查更新失败：{e}。")
                        };
                        inform(self.hwnd, &msg);
                    }
                }
                self.update = crate::update::available().is_some();
                self.dirty = true;
                self.render();
            }
            Do::Quit => return Some(BarAct::Quit),
        }
        None
    }

    /// Open the custom Liquid Glass Update Dialog with live download progress bar and percentage.
    fn offer_update(&mut self, v: &str, url: &str) -> Option<BarAct> {
        crate::fly_update::open(self.hwnd, v.to_string(), url.to_string());
        None
    }

    fn update_done(&mut self) -> Option<BarAct> {
        match crate::update::take_install() {
            Some(Ok(_)) | None => Some(BarAct::Restart),
            Some(Err((v, url, e))) => {
                let msg = if crate::i18n::lang() == crate::i18n::Lang::PtBr {
                    format!("Não foi possível instalar o Golden Glass {v}: {e}.\n\nAbrir a página da release para atualizar manualmente?")
                } else {
                    crate::i18n::fmt!("Could not install Golden Glass {v}: {e}.

Open the release page to update by hand?", "安装 Golden Glass {v} 失败：{e}。

是否打开发布页面手动更新？")
                };
                if confirm(self.hwnd, &msg) {
                    shell::launch(&url);
                }
                None
            }
        }
    }

    // -------------------------------------------------------------- layout and drawing

    fn display_app_name(&self) -> &str {
        if self.app_name == "File Explorer" { crate::i18n::t("File Explorer") } else { &self.app_name }
    }

    fn font(&self, weight: i32) -> Font {
        Font { face: gfx::ui_face(), px: (FONT_PX * self.dpi).round() as i32, weight }
    }

    fn glyph_font(&self, px: f64) -> Font {
        Font { face: gfx::ICONS, px: (px * self.dpi).round() as i32, weight: 400 }
    }

    fn text_w(&self, s: &str, f: Font) -> f64 {
        gfx::smooth_text_width(s, f) / self.dpi
    }

    fn battery_text(&self) -> String {
        // Percentage is rendered cleanly inside the battery capsule icon.
        String::new()
    }

    fn island_display_title(&self) -> String {
        let Some(m) = &self.island else {
            return if crate::i18n::lang() == crate::i18n::Lang::PtBr {
                "Sem mídia".into()
            } else {
                "No Media".into()
            };
        };
        let t = m.title.trim();
        let max_chars = 24;
        if t.chars().count() > max_chars {
            let cut: String = t.chars().take(max_chars - 1).collect();
            format!("{cut}…")
        } else {
            t.to_string()
        }
    }

    /// Content width (DIPs) of each item.
    fn content_w(&self, it: Item) -> f64 {
        match it {
            Item::Logo => 13.0,
            Item::App => self.text_w(self.display_app_name(), self.font(600)),
            Item::Menu(m) => self.text_w(crate::i18n::t(m), self.font(400)),
            Item::TaskMgr => self.text_w("Ger. de tarefas", self.font(400)),
            Item::Chevron => self.text_w("\u{E70E}", self.glyph_font(11.0)),
            Item::Ai => 14.0 + if self.ai_label.is_empty() { 0.0 } else { 5.0 + self.text_w(&self.ai_label, self.font(400)) },
            Item::Battery => 30.0,
            Item::Net => if matches!(self.net, Net::WifiLimited | Net::WiredLimited) { 17.0 + NET_BANG } else { 17.0 },
            Item::Bluetooth => self.text_w("\u{E702}", self.glyph_font(GLYPH_PX)),
            Item::Search => self.text_w("\u{E721}", self.glyph_font(GLYPH_PX)),
            Item::Apps => self.text_w("\u{F0E2}", self.glyph_font(GLYPH_PX)),
            Item::Cc => 17.0,
            Item::Island => {
                let title = self.island_display_title();
                let tw = self.text_w(&title, self.font(500)).min(170.0);
                // bars (18) + gap (6) + text + gap (8) + play/pause button (18)
                (18.0 + 6.0 + tw + 8.0 + 18.0).clamp(110.0, 224.0)
            }
            Item::Update => {
                let lbl = if crate::i18n::lang() == crate::i18n::Lang::PtBr { "↓ Atualizar" } else { "↓ Update" };
                self.text_w(lbl, self.font(600)) + 10.0
            }
            Item::Clock => self.text_w(&self.clock, self.font(400)),
            Item::Notif => self.text_w("\u{EA8F}", self.glyph_font(GLYPH_PX)),
        }
    }

    fn layout(&mut self) {
        let cfg = &self.cfg;
        let mut left_items = Vec::new();
        let mut center_items = Vec::new();
        let mut right_items = Vec::new();
        let mut push_zone = |zone: &str, items: &[Item]| match zone {
            "center" => center_items.extend_from_slice(items),
            "right" => right_items.extend_from_slice(items),
            _ => left_items.extend_from_slice(items),
        };

        push_zone(&cfg.menu_pos_logo, &[Item::Logo]);
        push_zone(&cfg.menu_pos_app, &[Item::App]);
        push_zone(&cfg.menu_pos_menus, &[Item::Menu("File"), Item::Menu("Edit"), Item::Menu("View"), Item::Menu("Window"), Item::Menu("Help")]);
        if cfg.menu_task_mgr && self.app_name == "Finder" {
            push_zone(&cfg.menu_pos_menus, &[Item::TaskMgr]);
        }

        let show_island = match cfg.dynamic_island_mode.as_str() {
            "always" => true,
            "never" => false,
            _ => self.island.is_some(),
        };
        if show_island {
            push_zone(&cfg.menu_pos_island, &[Item::Island]);
        }

        let mut order: Vec<String> = cfg.menu_status_order.clone();
        for &def in &crate::config::DEFAULT_STATUS_ORDER {
            if !order.iter().any(|k| k == def) {
                order.push(def.to_string());
            }
        }
        for key in order {
            let Some(it) = status_item(&key) else { continue };
            let visible = match it {
                Item::Chevron => self.tray,
                Item::Ai => self.ai && self.ai_available,
                Item::Battery => self.battery.is_some(),
                Item::Update => self.update,
                _ => true,
            };
            if !visible {
                continue;
            }
            let zone = match it {
                Item::Clock | Item::Notif => &cfg.menu_pos_clock,
                _ => &cfg.menu_pos_status,
            };
            push_zone(zone, &[it]);
        }

        let mut slots = Vec::new();

        // Left zone
        let mut lx = SIDE;
        for it in left_items {
            let w = self.content_w(it) + PAD_X * 2.0;
            slots.push(Slot { item: it, x: lx + GAP, w });
            lx += w + GAP * 2.0;
        }

        // Right zone
        let mut rx = self.screen_w - SIDE;
        for it in right_items.into_iter().rev() {
            let w = self.content_w(it) + PAD_X * 2.0;
            rx -= w + GAP;
            slots.push(Slot { item: it, x: rx, w });
            rx -= GAP;
        }

        // Center zone (clamped between left and right zones to prevent overlap)
        if !center_items.is_empty() {
            let widths: Vec<f64> = center_items.iter().map(|&it| self.content_w(it) + PAD_X * 2.0).collect();
            let total_w: f64 = widths.iter().sum::<f64>() + (center_items.len().saturating_sub(1) as f64) * (GAP * 2.0);
            let min_x = lx + 6.0;
            let max_x = (rx - total_w - 6.0).max(min_x);
            let mut cx = ((self.screen_w - total_w) / 2.0).clamp(min_x, max_x);
            for (it, w) in center_items.into_iter().zip(widths) {
                slots.push(Slot { item: it, x: cx, w });
                cx += w + GAP * 2.0;
            }
        }

        self.slots = slots;
    }

    pub fn render(&mut self) {
        if !self.dirty || self.hidden {
            return;
        }
        self.dirty = false;
        self.layout();
        let (w, h) = (self.px(self.screen_w).max(1) as u32, self.px(H).max(1) as u32);
        if self.surface.as_ref().is_none_or(|s| s.w != w || s.h != h) {
            self.surface = Surface::new(w, h);
        }
        let dpi = self.dpi as f32;
        // the content colour: white over the wallpaper, or the opposite of the solid colour once it is mostly solid;
        // always white on the dark strip over a full-screen app
        // Menu bar text stays white over dark wallpaper (auto-contrast with solid/bright backgrounds)
        let text_dark = !self.over_app && if self.solid_mix >= 0.5 { !self.solid_dark } else { self.dark_text };
        let mut pm = Pixmap::new(w, h).unwrap();
        // macOS 26: no bar at all, the content sits on the wallpaper. The bar's own pixels stay at alpha 1 so
        // the whole strip still takes clicks; hover / open highlights go on that layer, under the content.
        if self.over_app {
            // over a full-screen app: a dark strip of its own, so the content reads whatever the app shows under it
            // (it takes the place of the solid bar: poll_covered leaves that off there)
            pm.fill(Color::from_rgba8(0x1E, 0x1C, 0x1C, 0xEB));
        } else {
            pm.fill(Color::from_rgba8(0, 0, 0, 1));
            if self.solid_mix > 0.0 {
                // a maximized window under the bar: a solid bar fades in over it, dark or light by the system theme
                let v = if self.solid_dark { 30 } else { 246 };
                pm.fill(Color::from_rgba8(v, v, v, (self.solid_mix * 255.0).round().max(1.0) as u8));
                // crisp macOS 27 hairline separator along the bottom edge
                let sep_a = (self.solid_mix * if self.solid_dark { 36.0 } else { 28.0 }).round() as u8;
                let mut sp = Paint::default();
                sp.set_color_rgba8(if self.solid_dark { 255 } else { 0 }, if self.solid_dark { 255 } else { 0 }, if self.solid_dark { 255 } else { 0 }, sep_a);
                if let Some(sr) = tiny_skia::Rect::from_xywh(0.0, h as f32 - dpi.max(1.0), w as f32, dpi.max(1.0)) {
                    pm.fill_rect(sr, &sp, Transform::identity(), None);
                }
            }
        }
        let mut content = Pixmap::new(w, h).unwrap();
        for (i, s) in self.slots.iter().enumerate() {
            if self.edit_mode {
                if let Some(p) = gfx::rrect(s.x as f32 * dpi, 2.5 * dpi, s.w as f32 * dpi, (H as f32 - 5.0) * dpi, 6.0 * dpi) {
                    let mut fill_p = Paint::default();
                    fill_p.anti_alias = true;
                    fill_p.set_color_rgba8(0xFF, 0x84, 0x0A, if self.drag_item == Some(s.item) { 0x60 } else { 0x26 });
                    pm.fill_path(&p, &fill_p, FillRule::Winding, Transform::identity(), None);
                    let mut rim_p = Paint::default();
                    rim_p.anti_alias = true;
                    rim_p.set_color_rgba8(0xFF, 0xA8, 0x40, 0xD0);
                    pm.stroke_path(&p, &rim_p, &Stroke { width: 1.0 * dpi, ..Default::default() }, Transform::identity(), None);
                }
            }
            let lit = if self.open == Some(i) { 0x40 } else if self.hover == Some(i) { 0x30 } else { 0 };
            if lit > 0 {
                let ph = (H as f32 - 6.0) * dpi;
                if let Some(p) = gfx::rrect(s.x as f32 * dpi, 3.0 * dpi, s.w as f32 * dpi, ph, ph / 2.0) {
                    let mut paint = Paint::default();
                    if text_dark {
                        paint.set_color_rgba8(0, 0, 0, lit / 2);
                    } else {
                        paint.set_color_rgba8(255, 255, 255, lit);
                    }
                    paint.anti_alias = true;
                    pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                    if self.open == Some(i) {
                        let mut rim = Paint::default();
                        rim.anti_alias = true;
                        rim.set_color_rgba8(255, 255, 255, if text_dark { 0x55 } else { 0x44 });
                        pm.stroke_path(&p, &rim, &Stroke { width: 0.9 * dpi, ..Default::default() }, Transform::identity(), None);
                    }
                }
            }
            let cx = (s.x + PAD_X) as f32 * dpi; // content left
            let mid = H as f32 / 2.0 * dpi;
            match s.item {
                Item::Logo => {
                    draw_logo(&mut content, cx, mid, dpi);
                    if self.update {
                        // update available: a small blue dot on the logo's top-right corner, like a badge
                        if let Some(p) = tiny_skia::PathBuilder::from_circle(cx + 13.0 * dpi, mid - 6.5 * dpi, 3.2 * dpi) {
                            let mut paint = Paint::default();
                            paint.set_color_rgba8(0xFF, 0x84, 0x0A, 0xFF); // BGRA: #0A84FF
                            paint.anti_alias = true;
                            content.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                        }
                    }
                }
                Item::App => self.draw_text(&mut content, self.display_app_name(), self.font(600), cx, mid),
                Item::Menu(m) => self.draw_text(&mut content, crate::i18n::t(m), self.font(400), cx, mid),
                Item::TaskMgr => self.draw_text(&mut content, "Ger. de tarefas", self.font(400), cx, mid),
                Item::Chevron => self.draw_text(&mut content, "\u{E70E}", self.glyph_font(11.0), cx, mid),
                Item::Ai => {
                    draw_ai_ring(&mut content, cx + 7.0 * dpi, mid, 6.0 * dpi, dpi, self.ai_pct, self.ai_active);
                    if !self.ai_label.is_empty() {
                        self.draw_text(&mut content, &self.ai_label, self.font(400), cx + 19.0 * dpi, mid);
                    }
                }
                Item::Battery => {
                    if let Some((pct, ac, charging)) = self.battery {
                        draw_battery(&mut content, cx, mid - 6.75 * dpi, 30.0 * dpi, 13.5 * dpi, pct, ac, charging);
                    }
                }
                Item::Island => {
                    let is_playing = self.island.as_ref().is_some_and(|m| m.playing);
                    let pw = (s.w as f32) * dpi;
                    let ph = 20.0 * dpi;
                    let px = (s.x as f32) * dpi;
                    let py = mid - ph / 2.0;
                    if let Some(p) = gfx::rrect(px, py, pw, ph, ph / 2.0) {
                        let mut bg = Paint::default();
                        bg.set_color_rgba8(14, 14, 18, 0xEC); // BGRA dark capsule
                        bg.anti_alias = true;
                        pm.fill_path(&p, &bg, FillRule::Winding, Transform::identity(), None);
                        let mut rim = Paint::default();
                        rim.set_color_rgba8(255, 255, 255, 0x3A);
                        rim.anti_alias = true;
                        pm.stroke_path(&p, &rim, &Stroke { width: 1.0 * dpi, ..Default::default() }, Transform::identity(), None);
                    }
                    // Equalizer bars on the left
                    let bar_color = if is_playing { (0x59, 0xC7, 0x34, 0xFF) } else { (0xAA, 0xAA, 0xAA, 0xB8) }; // BGRA: green / gray
                    for (bi, bh_f) in [0.45f32, 0.85, 0.60].iter().enumerate() {
                        let bh = 10.0 * bh_f * dpi;
                        let bx = px + (10.0 + bi as f32 * 4.0) * dpi;
                        let by = mid - bh / 2.0;
                        if let Some(bp) = gfx::rrect(bx, by, 2.2 * dpi, bh, 1.1 * dpi) {
                            let mut paint = Paint::default();
                            paint.set_color_rgba8(bar_color.0, bar_color.1, bar_color.2, bar_color.3);
                            paint.anti_alias = true;
                            content.fill_path(&bp, &paint, FillRule::Winding, Transform::identity(), None);
                        }
                    }
                    // Track title (or idle label when always-on with no media)
                    let title = self.island_display_title();
                    self.draw_text(&mut content, &title, self.font(500), px + 26.0 * dpi, mid);
                    // Play/Pause button on the right
                    let glyph = if is_playing { "\u{E769}" } else { "\u{E768}" };
                    self.draw_text(&mut content, glyph, self.glyph_font(9.5), px + pw - 20.0 * dpi, mid);
                }
                Item::Net => match self.net {
                    Net::Wired => self.draw_text(&mut content, "\u{E839}", self.glyph_font(GLYPH_PX), cx, mid),
                    Net::Wifi(b) => draw_wifi(&mut content, cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi, b, false),
                    Net::WifiLimited => {
                        draw_wifi(&mut content, cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi, 0, true);
                        draw_bang(&mut content, cx + (17.0 + NET_BANG as f32 * 0.55) * dpi, mid - 6.25 * dpi, 12.5 * dpi);
                    }
                    Net::WiredLimited => {
                        self.draw_text(&mut content, "\u{E839}", self.glyph_font(GLYPH_PX), cx, mid);
                        draw_bang(&mut content, cx + (17.0 + NET_BANG as f32 * 0.55) * dpi, mid - 6.25 * dpi, 12.5 * dpi);
                    }
                    Net::Off => draw_wifi_slashed(&mut content, cx, mid - 6.25 * dpi, 17.0 * dpi, 12.5 * dpi),
                },
                Item::Search => self.draw_text(&mut content, "\u{E721}", self.glyph_font(GLYPH_PX), cx, mid),
                Item::Bluetooth => self.draw_text(&mut content, "\u{E702}", self.glyph_font(GLYPH_PX), cx, mid),
                Item::Apps => self.draw_text(&mut content, "\u{F0E2}", self.glyph_font(GLYPH_PX), cx, mid),
                Item::Cc => draw_cc(&mut content, cx, mid, dpi),
                Item::Update => {
                    let lbl = if crate::i18n::lang() == crate::i18n::Lang::PtBr { "↓ Atualizar" } else { "↓ Update" };
                    let pw = (s.w as f32) * dpi;
                    let ph = 18.0 * dpi;
                    if let Some(p) = gfx::rrect((s.x as f32) * dpi, mid - ph / 2.0, pw, ph, ph / 2.0) {
                        let mut paint = Paint::default();
                        paint.set_color_rgba8(0xFF, 0x84, 0x0A, 0xEE); // BGRA: #0A84FF
                        paint.anti_alias = true;
                        pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                    }
                    self.draw_text(&mut content, lbl, self.font(600), cx + 2.0 * dpi, mid);
                }
                Item::Clock => self.draw_text(&mut content, &self.clock, self.font(400), cx, mid),
                Item::Notif => self.draw_text(&mut content, "\u{EA8F}", self.glyph_font(GLYPH_PX), cx, mid),
            }
        }
        if text_dark {
            // bright wallpaper: the white glyphs turn black (coloured ones, like a charging battery, stay)
            for px in content.pixels_mut() {
                let (r, g, b) = (px.red(), px.green(), px.blue());
                if r.max(g).max(b) - r.min(g).min(b) < 24 {
                    *px = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, px.alpha()).unwrap();
                }
            }
        } else {
            // dark wallpaper: white content with a soft shadow, like macOS
            let mut shadow = content.clone();
            for px in shadow.pixels_mut() {
                *px = tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 0, (px.alpha() as u16 * 110 / 255) as u8).unwrap();
            }
            gfx::blur(&mut shadow, 2.0 * dpi);
            pm.draw_pixmap(0, (0.5 * dpi).round() as i32, shadow.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        pm.draw_pixmap(0, 0, content.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        if let Some(sf) = self.surface.as_mut() {
            // replace, not blend: the surface still holds the last frame
            let copy = PixmapPaint { blend_mode: tiny_skia::BlendMode::Source, ..Default::default() };
            sf.pixmap().draw_pixmap(0, 0, pm.as_ref(), &copy, Transform::identity(), None);
            sf.present(self.hwnd, self.display.rect.left, self.display.rect.top);
        }
    }

    /// Look at the wallpaper's top strip: bright means black content, as macOS does.
    fn load_frost(&mut self) {
        let fw = 128u32;
        let fh = (fw as f64 * self.screen_h / self.screen_w).round().max(1.0) as u32;
        if let Some(fr) = gfx::wallpaper(fw, fh) {
            let rows = ((fh as f64 * H / self.screen_h).ceil() as u32 + 1).min(fh);
            let d = fr.data();
            let n = (rows * fw) as usize;
            let sum: f64 = (0..n).map(|p| p * 4).map(|i| 0.0722 * d[i] as f64 + 0.7152 * d[i + 1] as f64 + 0.2126 * d[i + 2] as f64).sum();
            self.dark_text = n > 0 && sum / n as f64 / 255.0 > 0.62;
        }
        self.dirty = true;
    }

    fn draw_text(&self, pm: &mut Pixmap, s: &str, f: Font, x: f32, mid: f32) {
        if let Some(t) = gfx::smooth_text(s, f) {
            let y = (mid - t.height() as f32 / 2.0).round() as i32;
            pm.draw_pixmap(x.round() as i32, y, t.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
}

enum Do {
    None,
    Keys(&'static [u8]),
    KeysNow(&'static [u8]),
    Launch(&'static str),
    HideApp,
    HideOthers,
    QuitApp,
    CloseWindow,
    Minimize,
    Zoom,
    CenterFinder,
    Sleep,
    Restart,
    RestartApp,
    ShutDown,
    Lock,
    AutoHide,
    Opt(BarOpt),
    Login,
    ToggleEditBar,
    GoldenGlassMenu,
    AboutPc,
    Settings,
    OpenUpdate,
    CheckUpdate,
    Quit,
}

fn split(v: Vec<(Entry, Do)>) -> (Vec<Entry>, Vec<Do>) {
    v.into_iter().unzip()
}

// ------------------------------------------------------------------ glyphs (pixels)

fn white(a: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(255, 255, 255, a);
    p.anti_alias = true;
    p
}

/// A maximized window is under the bar: an app window on the primary monitor, of its width, reaching the bar's
/// bottom edge (Windows keeps a maximized window under the AppBar space). Any such window, not only the one in
/// front: a small dialog, a floating window or the Start menu over a maximized app leaves the bar over that app,
/// and asking only about the foreground window turned the bar clear for as long as one was open (#37).
unsafe fn covers_bar(bar_px: i32) -> bool {
    // the bar lives on the primary monitor only
    let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(primary, &mut mi).as_bool() {
        return false;
    }
    let mut st = (mi.rcMonitor, bar_px, primary, std::process::id(), false);
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> windows::Win32::Foundation::BOOL {
        let st = &mut *(l.0 as *mut (RECT, i32, windows::Win32::Graphics::Gdi::HMONITOR, u32, bool));
        if covers(h, st.0, st.1, st.2, st.3) {
            st.4 = true;
            return false.into(); // found one: stop
        }
        true.into()
    }
    let _ = EnumWindows(Some(each), LPARAM(&mut st as *mut _ as isize));
    st.4
}

/// This window is an app's maximized window on the bar's monitor. GetWindowRect includes the invisible resize
/// border, hence the slack.
unsafe fn covers(h: HWND, m: RECT, bar_px: i32, primary: windows::Win32::Graphics::Gdi::HMONITOR, me: u32) -> bool {
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || shell::window_pid(h) == me {
        return false;
    }
    // tool windows, and click-through overlays the size of the screen (a GPU vendor's overlay) are no app
    let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
    if ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) as isize != 0 {
        return false;
    }
    let mut r = RECT::default();
    if GetWindowRect(h, &mut r).is_err() {
        return false;
    }
    const SLACK: i32 = 16; // the invisible border of a maximized window
    if !(r.left <= m.left + SLACK && r.right >= m.right - SLACK && r.top <= m.top + bar_px + 2 && r.bottom > m.top + bar_px) {
        return false;
    }
    if MonitorFromWindow(h, MONITOR_DEFAULTTONULL) != primary {
        return false;
    }
    let mut cls = [0u16; 64];
    let n = GetClassNameW(h, &mut cls) as usize;
    let cls = String::from_utf16_lossy(&cls[..n]);
    if ["Progman", "WorkerW", "Shell_TrayWnd", "Windows.UI.Core.CoreWindow"].contains(&cls.as_str()) {
        return false;
    }
    // on another virtual desktop, or a suspended store app: there but not shown
    let mut cloaked = 0u32;
    let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, 4);
    cloaked == 0
}

/// Crisp macOS Apple silhouette drawn as vector paths in the top-left corner.
fn draw_logo(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let s = 14.0 * dpi;
    let ox = x - 0.5 * dpi;
    let oy = mid - s / 2.0 - 0.4 * dpi;
    let pt = |u: f32, v: f32| (ox + u * s, oy + v * s);

    // Leaf
    let mut leaf = PathBuilder::new();
    let (x0, y0) = pt(0.51, 0.24);
    leaf.move_to(x0, y0);
    let (c1x, c1y) = pt(0.50, 0.11);
    let (c2x, c2y) = pt(0.59, 0.02);
    let (x1, y1) = pt(0.71, 0.01);
    leaf.cubic_to(c1x, c1y, c2x, c2y, x1, y1);
    let (c3x, c3y) = pt(0.72, 0.14);
    let (c4x, c4y) = pt(0.63, 0.23);
    let (x2, y2) = pt(0.51, 0.24);
    leaf.cubic_to(c3x, c3y, c4x, c4y, x2, y2);
    leaf.close();
    if let Some(p) = leaf.finish() {
        pm.fill_path(&p, &white(255), FillRule::Winding, Transform::identity(), None);
    }

    // Body with right-side bite
    let mut body = PathBuilder::new();
    let (bx, by) = pt(0.51, 0.30);
    body.move_to(bx, by);
    let (c1x, c1y) = pt(0.41, 0.26);
    let (c2x, c2y) = pt(0.24, 0.27);
    let (x1, y1) = pt(0.16, 0.41);
    body.cubic_to(c1x, c1y, c2x, c2y, x1, y1);
    let (c3x, c3y) = pt(0.08, 0.56);
    let (c4x, c4y) = pt(0.14, 0.80);
    let (x2, y2) = pt(0.27, 0.94);
    body.cubic_to(c3x, c3y, c4x, c4y, x2, y2);
    let (c5x, c5y) = pt(0.33, 1.00);
    let (c6x, c6y) = pt(0.40, 0.99);
    let (x3, y3) = pt(0.47, 0.96);
    body.cubic_to(c5x, c5y, c6x, c6y, x3, y3);
    let (c7x, c7y) = pt(0.50, 0.94);
    let (c8x, c8y) = pt(0.54, 0.94);
    let (x4, y4) = pt(0.57, 0.96);
    body.cubic_to(c7x, c7y, c8x, c8y, x4, y4);
    let (c9x, c9y) = pt(0.64, 0.99);
    let (c10x, c10y) = pt(0.71, 1.00);
    let (x5, y5) = pt(0.77, 0.94);
    body.cubic_to(c9x, c9y, c10x, c10y, x5, y5);
    let (c11x, c11y) = pt(0.84, 0.87);
    let (c12x, c12y) = pt(0.89, 0.77);
    let (x6, y6) = pt(0.91, 0.67);
    body.cubic_to(c11x, c11y, c12x, c12y, x6, y6);
    // Bite cutout
    let (c13x, c13y) = pt(0.75, 0.61);
    let (c14x, c14y) = pt(0.75, 0.43);
    let (x7, y7) = pt(0.89, 0.37);
    body.cubic_to(c13x, c13y, c14x, c14y, x7, y7);
    let (c15x, c15y) = pt(0.83, 0.28);
    let (c16x, c16y) = pt(0.73, 0.25);
    let (x8, y8) = pt(0.62, 0.27);
    body.cubic_to(c15x, c15y, c16x, c16y, x8, y8);
    let (c17x, c17y) = pt(0.58, 0.28);
    let (c18x, c18y) = pt(0.54, 0.30);
    let (x9, y9) = pt(0.51, 0.30);
    body.cubic_to(c17x, c17y, c18x, c18y, x9, y9);
    body.close();
    if let Some(p) = body.finish() {
        pm.fill_path(&p, &white(255), FillRule::Winding, Transform::identity(), None);
    }
}

/// Two switch pills, knob left in the top one and right in the bottom one.
fn draw_cc(pm: &mut Pixmap, x: f32, mid: f32, dpi: f32) {
    let (w, h, gap) = (17.0 * dpi, 7.0 * dpi, 2.0 * dpi);
    let top = mid - (h * 2.0 + gap) / 2.0;
    let stroke = Stroke { width: 1.3 * dpi, ..Default::default() };
    for i in 0..2 {
        let y = top + i as f32 * (h + gap);
        let sw = stroke.width / 2.0;
        if let Some(p) = gfx::rrect(x + sw, y + sw, w - stroke.width, h - stroke.width, h / 2.0 - sw) {
            pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
        }
        let r = 1.8 * dpi;
        let cx = if i == 0 { x + 1.2 * dpi + stroke.width + r } else { x + w - 1.2 * dpi - stroke.width - r };
        if let Some(c) = PathBuilder::from_circle(cx, y + h / 2.0, r) {
            pm.fill_path(&c, &white(255), FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// Wi-Fi as a dot and two arcs (macOS style); missing bars dimmed.
pub fn draw_wifi(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, bars: u8, off: bool) {
    let (cx, cy) = (x + w / 2.0, y + h * 0.95);
    let width = (h * 0.14).max(1.2);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let s45 = std::f32::consts::FRAC_1_SQRT_2;
    for i in 1..=2u8 {
        let r = h * (0.08 + 0.40 * i as f32);
        // a quarter circle from -45° to +45° around straight up, as one cubic
        let (x0, y0, x1) = (cx - r * s45, cy - r * s45, cx + r * s45);
        let k = 0.5523 * r;
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.cubic_to(x0 + k * s45, y0 - k * s45, x1 - k * s45, y0 - k * s45, x1, y0);
        let lit = !off && bars > i;
        if let Some(p) = pb.finish() {
            pm.stroke_path(&p, &white(if lit { 255 } else { 0x4D }), &stroke, Transform::identity(), None);
        }
    }
    let dot = (h * 0.12).max(1.2);
    if let Some(c) = PathBuilder::from_circle(cx, cy - dot, dot) {
        pm.fill_path(&c, &white(if !off && bars >= 1 { 255 } else { 0x4D }), FillRule::Winding, Transform::identity(), None);
    }
}

/// Room (DIPs) for the "!" after a network icon that has no internet.
const NET_BANG: f64 = 5.0;

/// A small "!" centred on x, top at y, h tall: connected, but no internet.
pub fn draw_bang(pm: &mut Pixmap, x: f32, y: f32, h: f32) {
    let width = (h * 0.16).max(1.4);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + h * 0.12);
    pb.line_to(x, y + h * 0.58);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
    if let Some(c) = PathBuilder::from_circle(x, y + h * 0.86, width * 0.62) {
        pm.fill_path(&c, &white(255), FillRule::Winding, Transform::identity(), None);
    }
}

/// Wi-Fi with nothing connected: the dimmed fan crossed out.
pub fn draw_wifi_slashed(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32) {
    draw_wifi(pm, x, y, w, h, 0, true);
    let width = (h * 0.14).max(1.2);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Default::default() };
    let (cx, s) = (x + w / 2.0, h * 0.5);
    let mut pb = PathBuilder::new();
    pb.move_to(cx - s, y + h * 0.02);
    pb.line_to(cx + s, y + h * 1.0);
    if let Some(p) = pb.finish() {
        pm.stroke_path(&p, &white(255), &stroke, Transform::identity(), None);
    }
}

/// AI usage: a ring filled to the worst limit's percentage (colour by level), a dot in the middle while tokens burn.
fn draw_ai_ring(pm: &mut Pixmap, cx: f32, cy: f32, r: f32, dpi: f32, pct: Option<f64>, live: bool) {
    let sw = 1.9 * dpi;
    let ring = |pm: &mut Pixmap, from: f32, to: f32, paint: &Paint| {
        let mut pb = PathBuilder::new();
        let n = ((to - from) / 0.12).ceil().max(2.0) as usize;
        for i in 0..=n {
            let t = from + (to - from) * i as f32 / n as f32;
            let (x, y) = (cx + r * t.sin(), cy - r * t.cos());
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if let Some(p) = pb.finish() {
            let st = Stroke { width: sw, line_cap: tiny_skia::LineCap::Round, ..Default::default() };
            pm.stroke_path(&p, paint, &st, Transform::identity(), None);
        }
    };
    let tau = std::f32::consts::TAU;
    ring(pm, 0.0, tau, &white(0x55));
    if let Some(p) = pct.filter(|p| *p > 0.0) {
        let (r_, g, b) = crate::fly_ai::level(p);
        let mut paint = Paint::default();
        paint.set_color_rgba8(b, g, r_, 255); // surfaces are BGRA
        paint.anti_alias = true;
        ring(pm, 0.0, tau * (p.min(100.0) / 100.0) as f32, &paint);
    }
    if live {
        if let Some(c) = PathBuilder::from_circle(cx, cy, 2.2 * dpi) {
            pm.fill_path(&c, &white(0xF0), FillRule::Winding, Transform::identity(), None);
        }
    }
}

/// macOS battery: outline, fill by charge, terminal nub, bolt while plugged in.
pub fn draw_battery(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, pct: u8, plugged: bool, charging: bool) {
    let nub_w = (w * 0.07).max(1.5);
    let body_w = w - nub_w - w * 0.03;
    let stroke = (h * 0.085).max(1.0);
    let r = h * 0.3;
    if let Some(p) = gfx::rrect(x + stroke / 2.0, y + stroke / 2.0, body_w - stroke, h - stroke, r) {
        pm.stroke_path(&p, &white(0x8C), &Stroke { width: stroke, ..Default::default() }, Transform::identity(), None);
    }
    let nub_h = h * 0.36;
    if let Some(p) = gfx::rrect(x + w - nub_w, y + (h - nub_h) / 2.0, nub_w, nub_h, nub_w / 2.0) {
        pm.fill_path(&p, &white(0x8C), FillRule::Winding, Transform::identity(), None);
    }
    let inset = stroke + (h * 0.09).max(1.0);
    let (iw, ih) = (body_w - 2.0 * inset, h - 2.0 * inset);
    let fill_w = (iw * pct as f32 / 100.0).max(if pct > 0 { ih * 0.5 } else { 0.0 });
    let (cr, cg, cb) = if charging {
        (0x34, 0xC7, 0x59)
    } else if pct <= 10 && !plugged {
        (0xFF, 0x45, 0x3A)
    } else if pct <= 20 && !plugged {
        (0xFF, 0x9F, 0x0A)
    } else {
        (255, 255, 255)
    };
    let ir = (r - inset + stroke / 2.0).max(0.5);
    if fill_w > 0.0 {
        if let Some(p) = gfx::rrect(x + inset, y + inset, fill_w, ih, ir) {
            let mut paint = Paint::default();
            paint.set_color_rgba8(cb, cg, cr, 255);
            paint.anti_alias = true;
            pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
    if body_w >= 18.0 {
        // Golden Glass / macOS Tahoe-style battery percentage drawn right inside the battery capsule (even on AC)
        let label = format!("{pct}");
        let px = ((h * 0.68).round() as i32).max(8);
        let font = Font { face: gfx::ui_face(), px, weight: 700 };
        let rgb = if charging {
            (255, 255, 255)
        } else if pct >= 50 {
            (18, 18, 22)
        } else {
            (255, 255, 255)
        };
        if let Some(t) = gfx::text_ex(&label, font, rgb) {
            let tx = (x + (body_w - t.width() as f32) / 2.0).round();
            let ty = (y + (h - t.height() as f32) / 2.0).round();
            pm.draw_pixmap(tx as i32, ty as i32, t.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
}

#[cfg(test)]
mod net_icon_tests {
    use super::*;

    /// The network icon states side by side on a dark strip, to target/net_icons.png
    /// (cargo test net_icons_snapshot -- --ignored).
    #[test]
    #[ignore]
    fn net_icons_snapshot() {
        let s = 4.0f32; // big, to judge the shapes
        let (w, h) = ((5.0 * 30.0 * s) as u32, (24.0 * s) as u32);
        let mut pm = Pixmap::new(w, h).unwrap();
        pm.fill(Color::from_rgba8(40, 44, 52, 255));
        let (y, ih) = (6.0 * s, 12.5 * s);
        draw_wifi(&mut pm, 6.0 * s, y, 17.0 * s, ih, 3, false);
        draw_wifi(&mut pm, 36.0 * s, y, 17.0 * s, ih, 0, true);
        draw_bang(&mut pm, (36.0 + 17.0 + NET_BANG as f32 * 0.55) * s, y, ih);
        draw_wifi_slashed(&mut pm, 66.0 * s, y, 17.0 * s, ih);
        draw_wifi(&mut pm, 96.0 * s, y, 17.0 * s, ih, 1, false);
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let path = format!(r"{}/target/net_icons.png", env!("CARGO_MANIFEST_DIR"));
        assert!(crate::gfx::save_png(&path, w, h, pm.data()));
    }
}
