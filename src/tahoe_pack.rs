//! Bundled macOS Tahoe (26) icon pack embedded into the executable.
//! Icons are extracted once into `%APPDATA%\MacDock\tahoe-icons\` so users can
//! inspect or customize them, and matched automatically for common Windows apps
//! unless the user overrides an icon via right-click -> Change Icon….

use std::fs;
use std::path::PathBuf;

const PACK: &[(&str, &[u8])] = &[
    ("finder.png", include_bytes!("../assets/tahoe/finder.png")),
    ("apps.png", include_bytes!("../assets/tahoe/apps.png")),
    ("safari.png", include_bytes!("../assets/tahoe/safari.png")),
    ("settings.png", include_bytes!("../assets/tahoe/settings.png")),
    ("terminal.png", include_bytes!("../assets/tahoe/terminal.png")),
    ("mail.png", include_bytes!("../assets/tahoe/mail.png")),
    ("messages.png", include_bytes!("../assets/tahoe/messages.png")),
    ("photos.png", include_bytes!("../assets/tahoe/photos.png")),
    ("music.png", include_bytes!("../assets/tahoe/music.png")),
    ("calendar.png", include_bytes!("../assets/tahoe/calendar.png")),
    ("notes.png", include_bytes!("../assets/tahoe/notes.png")),
    ("textedit.png", include_bytes!("../assets/tahoe/textedit.png")),
    ("calculator.png", include_bytes!("../assets/tahoe/calculator.png")),
    ("clock.png", include_bytes!("../assets/tahoe/clock.png")),
    ("maps.png", include_bytes!("../assets/tahoe/maps.png")),
    ("app_store.png", include_bytes!("../assets/tahoe/app_store.png")),
    ("reminders.png", include_bytes!("../assets/tahoe/reminders.png")),
    ("contacts.png", include_bytes!("../assets/tahoe/contacts.png")),
    ("phone.png", include_bytes!("../assets/tahoe/phone.png")),
    ("facetime.png", include_bytes!("../assets/tahoe/facetime.png")),
    ("preview.png", include_bytes!("../assets/tahoe/preview.png")),
    ("quicktime.png", include_bytes!("../assets/tahoe/quicktime.png")),
    ("tv.png", include_bytes!("../assets/tahoe/tv.png")),
    ("weather.png", include_bytes!("../assets/tahoe/weather.png")),
    ("voice_memos.png", include_bytes!("../assets/tahoe/voice_memos.png")),
];

pub fn icons_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("MacDock").join("tahoe-icons")
}

/// 4 bundled macOS GoldenGate 27-inspired wallpapers (2 light, 2 dark).
/// Tuple: (filename, label_key, is_dark, jpeg_bytes).
pub const WALLPAPERS: &[(&str, &str, bool, &[u8])] = &[
    ("goldengate_light_day.jpg", "GoldenGate Day", false, include_bytes!("../assets/wallpapers/goldengate_light_day.jpg")),
    ("goldengate_light_pearl.jpg", "GoldenGate Pearl", false, include_bytes!("../assets/wallpapers/goldengate_light_pearl.jpg")),
    ("goldengate_dark_night.jpg", "GoldenGate Night", true, include_bytes!("../assets/wallpapers/goldengate_dark_night.jpg")),
    ("goldengate_dark_aurora.jpg", "GoldenGate Aurora", true, include_bytes!("../assets/wallpapers/goldengate_dark_aurora.jpg")),
];

pub fn wallpapers_dir() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("MacDock").join("wallpapers")
}

pub fn wallpaper_path(idx: usize) -> Option<PathBuf> {
    let (name, _, _, _) = WALLPAPERS.get(idx)?;
    Some(wallpapers_dir().join(name))
}

pub fn ensure_wallpapers() {
    let dir = wallpapers_dir();
    let _ = fs::create_dir_all(&dir);
    for (name, _, _, bytes) in WALLPAPERS {
        let p = dir.join(name);
        if !p.exists() {
            let _ = fs::write(&p, bytes);
        }
    }
}

/// Cached thumbnail pixmap for a bundled GoldenGate 27 wallpaper (shared by Settings and Setup Wizard).
pub fn wallpaper_thumb(idx: usize) -> Option<std::sync::Arc<tiny_skia::Pixmap>> {
    use std::collections::HashMap;
    use std::sync::{Arc, LazyLock, Mutex};
    static WP_THUMBS: LazyLock<Mutex<HashMap<usize, Option<Arc<tiny_skia::Pixmap>>>>> = LazyLock::new(Default::default);
    let mut cache = WP_THUMBS.lock().unwrap_or_else(|e| e.into_inner());
    if !cache.contains_key(&idx) {
        ensure_wallpapers();
        let pm = wallpaper_path(idx)
            .and_then(|p| crate::gfx::image_file(&p.to_string_lossy(), 320))
            .map(Arc::new);
        cache.insert(idx, pm);
    }
    cache.get(&idx).cloned().flatten()
}

/// Applies one of the bundled GoldenGate 27 wallpapers to the Windows desktop immediately.
pub fn apply_wallpaper(idx: usize) -> bool {
    ensure_wallpapers();
    let Some(path) = wallpaper_path(idx) else { return false };
    let mut wide: Vec<u16> = path.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER};
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_mut_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .is_ok()
    }
}

pub fn ensure_extracted() {
    let dir = icons_dir();
    let _ = fs::create_dir_all(&dir);
    for (name, bytes) in PACK {
        let p = dir.join(name);
        if !p.exists() {
            let _ = fs::write(&p, bytes);
        }
    }
    ensure_wallpapers();
}

fn pick_file(spec_low: &str, exe_low: &str) -> Option<&'static str> {
    let has = |needle: &str| spec_low.contains(needle) || exe_low.contains(needle);

    // Let the built-in 3x3 colored-squares `apps_icon()` render for APPS_ITEM (no search bar at top).
    if spec_low == crate::config::APPS_ITEM.to_lowercase() {
        return None;
    }
    if has("microsoft.windows.explorer") || exe_low.ends_with("\\explorer.exe") || spec_low == "explorer.exe" || exe_low.ends_with("\\arke.exe") || spec_low == "arke.exe" {
        return Some("finder.png");
    }
    if has("immersivecontrolpanel") || has("systemsettings") || has("control panel") || has("configurações") {
        return Some("settings.png");
    }
    if has("windowsterminal") || has("\\wt.exe") || has("powershell") || has("cmd.exe") || has("bash.exe") || has("git-bash") {
        return Some("terminal.png");
    }
    if has("msedge.exe") || has("microsoftedge") || has("safari") {
        return Some("safari.png");
    }
    if has("windowsstore") || has("winstore") {
        return Some("app_store.png");
    }
    if has("windowscommunicationsapps") || has("outlook") || has("olk.exe") || has("thunderbird") {
        return Some("mail.png");
    }
    if has("messages") {
        return Some("messages.png");
    }
    if has("windows.photos") || has("photosapp") || has("fotos") {
        return Some("photos.png");
    }
    if has("zunemusic") || has("mediaplayer") || has("music") {
        return Some("music.png");
    }
    if has("outlook") || has("calendar") || has("calendario") {
        return Some("calendar.png");
    }
    if has("zunevideo") || has("quicktime") || has("vlc.exe") || has("movies") {
        return Some("quicktime.png");
    }
    if has("windowscalculator") || has("calc.exe") || has("calculator") {
        return Some("calculator.png");
    }
    if has("windowsalarms") || has("clock") {
        return Some("clock.png");
    }
    if has("windowsmaps") || has("maps") {
        return Some("maps.png");
    }
    if has("notepad.exe") || has("windowsnotepad") || has("textedit") {
        return Some("textedit.png");
    }
    if has("stickynotes") || has("onenote") || has("notes") {
        return Some("notes.png");
    }
    if has("todos") || has("reminders") || has("tasks") {
        return Some("reminders.png");
    }
    if has("people") || has("contacts") {
        return Some("contacts.png");
    }
    if has("yourphone") || has("phoneexperiencehost") {
        return Some("phone.png");
    }
    if has("windowscamera") || has("facetime") {
        return Some("facetime.png");
    }
    if has("screensketch") || has("snippingtool") {
        return Some("preview.png");
    }
    if has("bingweather") || has("weather") {
        return Some("weather.png");
    }
    if has("soundrecorder") || has("voicememo") {
        return Some("voice_memos.png");
    }
    None
}

pub fn match_icon_path(spec: &str, exe: Option<&str>) -> Option<String> {
    let spec_low = spec.to_lowercase();
    let exe_low = exe.unwrap_or("").to_lowercase();
    let file = pick_file(&spec_low, &exe_low)?;
    let p = icons_dir().join(file);
    if !p.exists() {
        ensure_extracted();
    }
    p.exists().then(|| p.to_string_lossy().into_owned())
}
