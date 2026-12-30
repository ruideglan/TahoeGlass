//! Golden Glass Finder (Beta): a native macOS Tahoe 26-inspired file manager built from scratch
//! with Win32 + tiny-skia. Runs natively alongside Windows Explorer.
//!
//! Features:
//! - Left sidebar: Recents, Shared, Favorites (Applications, Desktop, Documents, Downloads),
//!   Locations (OneDrive/iCloud, AirDrop, Drives, Trash), Tags (Red, Orange, Yellow, Green, Blue)
//! - Unified toolbar: Back/Forward history, folder title, 4 view modes (Icons, List, Columns, Gallery),
//!   Sort menu, Share (AirDrop), Tag cycle, More actions (...), and live inline Search
//! - Real file operations: open, new folder, rename, duplicate, move to Recycle Bin, copy path,
//!   open in Terminal/Explorer, persistent color tags (%APPDATA%\MacDock\finder_tags.json)
//! - Quick Look preview overlay (Spacebar) for images, text files, and metadata

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use tiny_skia::{Color, FillRule, FilterQuality, Paint, Pixmap, PixmapPaint, Stroke, Transform};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::{self, Font, Surface};
use crate::menu::{popup, Anchor, Entry};

const MARGIN: f32 = 16.0;
const SIDE_W: f32 = 200.0;
const TOP_H: f32 = 54.0;
const FOOT_H: f32 = 28.0;
const DEFAULT_W: f32 = 980.0;
const DEFAULT_H: f32 = 620.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Icons,
    List,
    Columns,
    Gallery,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Date,
    Size,
    Kind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TagColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
}

impl TagColor {
    const ALL: [TagColor; 5] = [TagColor::Red, TagColor::Orange, TagColor::Yellow, TagColor::Green, TagColor::Blue];

    fn key(self) -> &'static str {
        match self {
            TagColor::Red => "red",
            TagColor::Orange => "orange",
            TagColor::Yellow => "yellow",
            TagColor::Green => "green",
            TagColor::Blue => "blue",
        }
    }

    fn label(self) -> &'static str {
        match self {
            TagColor::Red => "Red",
            TagColor::Orange => "Orange",
            TagColor::Yellow => "Yellow",
            TagColor::Green => "Green",
            TagColor::Blue => "Blue",
        }
    }

    fn label_pt(self) -> &'static str {
        match self {
            TagColor::Red => "Vermelho",
            TagColor::Orange => "Laranja",
            TagColor::Yellow => "Amarelo",
            TagColor::Green => "Verde",
            TagColor::Blue => "Azul",
        }
    }

    fn bgra(self) -> (u8, u8, u8, u8) {
        match self {
            TagColor::Red => (0x3A, 0x45, 0xFF, 0xFF),    // #FF453A
            TagColor::Orange => (0x0A, 0x9F, 0xFF, 0xFF), // #FF9F0A
            TagColor::Yellow => (0x0A, 0xD6, 0xFF, 0xFF), // #FFD60A
            TagColor::Green => (0x58, 0xD1, 0x30, 0xFF),  // #30D158
            TagColor::Blue => (0xFF, 0x84, 0x0A, 0xFF),   // #0A84FF
        }
    }

    fn from_key(k: &str) -> Option<TagColor> {
        TagColor::ALL.iter().copied().find(|t| t.key() == k)
    }
}

#[derive(Clone)]
struct Item {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
    modified: u64,
    kind: String,
    ext: String,
    /// When inside Location::Trash: the $I metadata file and original restore path.
    trash_meta: Option<PathBuf>,
    trash_orig: Option<PathBuf>,
}

#[derive(Clone, PartialEq, Eq)]
enum Location {
    Recents,
    Shared,
    Apps,
    Desktop,
    Trash,
    Path(PathBuf),
    Tag(TagColor),
}

static FINDER_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Returns true when `hwnd` is the active Finder Beta window (used by the Menu Bar).
pub fn is_window(hwnd: HWND) -> bool {
    let h = FINDER_HWND.load(std::sync::atomic::Ordering::Relaxed);
    h != 0 && hwnd.0 as isize == h
}

// Persistent tag store (%APPDATA%\MacDock\finder_tags.json)
static TAGS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(|| Mutex::new(load_tags()));
// Small in-memory thumbnail cache for images/icons
static THUMBS: LazyLock<Mutex<HashMap<String, Option<Pixmap>>>> = LazyLock::new(Default::default);

fn tags_file() -> PathBuf {
    PathBuf::from(crate::config::dir()).join("finder_tags.json")
}

fn load_tags() -> HashMap<String, String> {
    fs::read_to_string(tags_file())
        .ok()
        .and_then(|s| serde_json::from_str::<HashMap<String, String>>(&s).ok())
        .unwrap_or_default()
}

fn save_tags(map: &HashMap<String, String>) {
    let _ = fs::create_dir_all(crate::config::dir());
    if let Ok(json) = serde_json::to_string_pretty(map) {
        let _ = fs::write(tags_file(), json);
    }
}

fn get_tag(path: &Path) -> Option<TagColor> {
    let key = path.to_string_lossy().to_lowercase();
    TAGS.lock().ok()?.get(&key).and_then(|v| TagColor::from_key(v))
}

fn set_tag(path: &Path, tag: Option<TagColor>) {
    let key = path.to_string_lossy().to_lowercase();
    let mut map = TAGS.lock().unwrap_or_else(|e| e.into_inner());
    match tag {
        Some(t) => {
            map.insert(key, t.key().to_string());
        }
        None => {
            map.remove(&key);
        }
    }
    save_tags(&map);
}

fn user_dir(sub: &str) -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    if sub.is_empty() { home } else { home.join(sub) }
}

/// Real Windows Desktop folder (handles OneDrive redirection and localized names, like `shell:desktop`).
fn desktop_dir() -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Desktop, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None) {
            let mut len = 0usize;
            while *p.0.add(len) != 0 {
                len += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p.0, len));
            CoTaskMemFree(Some(p.0 as *const _));
            let pb = PathBuf::from(s);
            if pb.is_dir() {
                return pb;
            }
        }
    }
    user_dir("Desktop")
}

/// Public Desktop folder (shared icons shown on the Windows desktop alongside the user's Desktop).
fn public_desktop_dir() -> Option<PathBuf> {
    let pb = std::env::var_os("PUBLIC").map(|p| PathBuf::from(p).join("Desktop"))?;
    pb.is_dir().then_some(pb)
}

fn onedrive_dir() -> Option<PathBuf> {
    for k in ["OneDriveConsumer", "OneDrive"] {
        if let Some(p) = std::env::var_os(k).map(PathBuf::from) {
            if p.is_dir() {
                return Some(p);
            }
        }
    }
    let fallback = user_dir("OneDrive");
    fallback.is_dir().then_some(fallback)
}

fn drives() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for c in b'A'..=b'Z' {
        let p = PathBuf::from(format!("{}:\\", c as char));
        if p.exists() {
            out.push(p);
        }
    }
    out
}

fn is_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "bmp" | "webp" | "gif" | "ico")
}

fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt" | "md" | "rs" | "js" | "ts" | "tsx" | "jsx" | "json" | "toml" | "yaml" | "yml" | "css" | "html" | "xml" | "csv" | "log" | "py" | "sh" | "bat" | "ps1" | "ini" | "cfg"
    )
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn format_date(secs: u64) -> String {
    if secs == 0 {
        return "--".to_string();
    }
    // Simple UTC date approximation without pulling chrono
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    // Civil from days algorithm (Howard Hinnant)
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{d:02}/{m:02}/{y} {hh:02}:{mm:02}")
}

fn item_from_path(p: PathBuf) -> Option<Item> {
    let meta = fs::metadata(&p).ok()?;
    let is_dir = meta.is_dir();
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| p.to_string_lossy().to_string());
    let ext = if is_dir {
        String::new()
    } else {
        p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase()
    };
    let kind = if is_dir {
        "Pasta".to_string()
    } else if ext.is_empty() {
        "Arquivo".to_string()
    } else {
        format!("Arquivo {}", ext.to_uppercase())
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(Item { name, path: p, is_dir, size: if is_dir { 0 } else { meta.len() }, modified, kind, ext, trash_meta: None, trash_orig: None })
}

/// Reads a single Windows Recycle Bin `$I*` metadata file (version 1 or 2).
fn parse_recycle_meta(data: &[u8]) -> Option<(u64, u64, PathBuf)> {
    if data.len() < 28 {
        return None;
    }
    let ver = u64::from_le_bytes(data[0..8].try_into().ok()?);
    let size = u64::from_le_bytes(data[8..16].try_into().ok()?);
    let ft = u64::from_le_bytes(data[16..24].try_into().ok()?);
    let unix_secs = (ft / 10_000_000).saturating_sub(11_644_473_600);
    let utf16_bytes = if ver == 2 {
        let chars = u32::from_le_bytes(data[24..28].try_into().ok()?) as usize;
        let end = (28 + chars.saturating_mul(2)).min(data.len());
        &data[28..end]
    } else if ver == 1 {
        let end = (24 + 520).min(data.len());
        &data[24..end]
    } else {
        return None;
    };
    let units: Vec<u16> = utf16_bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    if units.is_empty() {
        return None;
    }
    Some((size, unix_secs, PathBuf::from(String::from_utf16_lossy(&units))))
}

/// Loads all Recycle Bin items directly from every drive's `$Recycle.Bin` folder.
fn read_trash() -> Vec<Item> {
    let mut out = Vec::new();
    for drv in drives() {
        let bin = drv.join("$Recycle.Bin");
        let Ok(sids) = fs::read_dir(&bin) else { continue };
        for sid_entry in sids.flatten() {
            let sid_dir = sid_entry.path();
            if !sid_dir.is_dir() {
                continue;
            }
            let Ok(entries) = fs::read_dir(&sid_dir) else { continue };
            for e in entries.flatten() {
                let meta_path = e.path();
                let Some(fname) = meta_path.file_name().and_then(|n| n.to_str()) else { continue };
                if !fname.starts_with("$I") || fname.len() < 3 {
                    continue;
                }
                let Ok(bytes) = fs::read(&meta_path) else { continue };
                let Some((size, deleted_secs, orig)) = parse_recycle_meta(&bytes) else { continue };
                let r_name = format!("$R{}", &fname[2..]);
                let data_path = sid_dir.join(r_name);
                if !data_path.exists() {
                    continue;
                }
                let is_dir = data_path.is_dir();
                let name = orig
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| orig.to_string_lossy().to_string());
                let ext = if is_dir {
                    String::new()
                } else {
                    orig.extension().and_then(|x| x.to_str()).unwrap_or("").to_lowercase()
                };
                let kind = if is_dir {
                    "Pasta".to_string()
                } else if ext.is_empty() {
                    "Arquivo".to_string()
                } else {
                    format!("Arquivo {}", ext.to_uppercase())
                };
                out.push(Item {
                    name,
                    path: data_path,
                    is_dir,
                    size,
                    modified: deleted_secs,
                    kind,
                    ext,
                    trash_meta: Some(meta_path),
                    trash_orig: Some(orig),
                });
            }
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

fn empty_recycle_bin(hwnd: HWND) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{SHEmptyRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND};
    unsafe {
        let _ = SHEmptyRecycleBinW(
            hwnd,
            PCWSTR::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        );
    }
}

fn restore_trash_item(it: &Item) -> bool {
    let Some(orig) = it.trash_orig.as_ref() else { return false };
    if let Some(parent) = orig.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut dest = orig.clone();
    if dest.exists() {
        let parent = orig.parent().unwrap_or_else(|| Path::new("."));
        let stem = orig.file_stem().and_then(|s| s.to_str()).unwrap_or("item");
        let ext = orig.extension().and_then(|e| e.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
        for n in 2..100 {
            let cand = parent.join(format!("{stem} (restaurado {n}){ext}"));
            if !cand.exists() {
                dest = cand;
                break;
            }
        }
    }
    if fs::rename(&it.path, &dest).is_ok() {
        if let Some(meta) = it.trash_meta.as_ref() {
            let _ = fs::remove_file(meta);
        }
        true
    } else {
        false
    }
}

fn delete_trash_item_permanently(it: &Item) {
    if it.is_dir {
        let _ = fs::remove_dir_all(&it.path);
    } else {
        let _ = fs::remove_file(&it.path);
    }
    if let Some(meta) = it.trash_meta.as_ref() {
        let _ = fs::remove_file(meta);
    }
}

fn read_location(loc: &Location, show_hidden: bool) -> Vec<Item> {
    let mut out = Vec::new();
    match loc {
        Location::Recents => {
            let dir = std::env::var_os("APPDATA")
                .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Recent"));
            if let Some(d) = dir {
                if let Ok(rd) = fs::read_dir(d) {
                    let mut links: Vec<(SystemTime, PathBuf)> = rd
                        .flatten()
                        .filter_map(|e| {
                            let p = e.path();
                            if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                                return None;
                            }
                            let mt = e.metadata().ok()?.modified().ok()?;
                            Some((mt, p))
                        })
                        .collect();
                    links.sort_by(|a, b| b.0.cmp(&a.0));
                    for (_, lnk) in links.into_iter().take(60) {
                        if let Some(target) = crate::shell::link_target(&lnk.to_string_lossy()) {
                            let tp = PathBuf::from(target);
                            if tp.exists() {
                                if let Some(it) = item_from_path(tp) {
                                    out.push(it);
                                }
                            }
                        }
                    }
                }
            }
        }
        Location::Shared => {
            let dir = crate::airdrop::downloads_dir();
            if let Ok(rd) = fs::read_dir(dir) {
                for e in rd.flatten() {
                    if let Some(it) = item_from_path(e.path()) {
                        out.push(it);
                    }
                }
            }
        }
        Location::Apps => {
            let pf = PathBuf::from(r"C:\Program Files");
            if let Ok(rd) = fs::read_dir(pf) {
                for e in rd.flatten() {
                    let p = e.path();
                    if let Some(it) = item_from_path(p) {
                        if show_hidden || !it.name.starts_with('.') {
                            out.push(it);
                        }
                    }
                }
            }
        }
        Location::Desktop => {
            let mut seen = std::collections::HashSet::new();
            let mut dirs = vec![desktop_dir()];
            if let Some(pub_d) = public_desktop_dir() {
                dirs.push(pub_d);
            }
            for dir in dirs {
                if let Ok(rd) = fs::read_dir(&dir) {
                    for e in rd.flatten() {
                        let p = e.path();
                        if let Some(it) = item_from_path(p) {
                            let low = it.name.to_lowercase();
                            if !show_hidden && (low == "desktop.ini" || it.name.starts_with('.')) {
                                continue;
                            }
                            if seen.insert(low) {
                                out.push(it);
                            }
                        }
                    }
                }
            }
        }
        Location::Trash => {
            out = read_trash();
        }
        Location::Path(dir) => {
            if let Ok(rd) = fs::read_dir(dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if let Some(it) = item_from_path(p) {
                        if show_hidden || !it.name.starts_with('.') {
                            out.push(it);
                        }
                    }
                }
            }
        }
        Location::Tag(tag) => {
            let wanted = tag.key();
            let paths: Vec<PathBuf> = TAGS
                .lock()
                .map(|m| {
                    m.iter()
                        .filter(|(_, v)| v.as_str() == wanted)
                        .map(|(k, _)| PathBuf::from(k))
                        .collect()
                })
                .unwrap_or_default();
            for p in paths {
                if p.exists() {
                    if let Some(it) = item_from_path(p) {
                        out.push(it);
                    }
                }
            }
        }
    }
    out
}

fn location_title(loc: &Location) -> String {
    match loc {
        Location::Recents => "Recentes".to_string(),
        Location::Shared => "Compartilhados".to_string(),
        Location::Apps => "Aplicativos".to_string(),
        Location::Desktop => "Área de Trabalho".to_string(),
        Location::Trash => "Lixeira".to_string(),
        Location::Tag(t) => format!("Etiqueta — {}", t.label_pt()),
        Location::Path(p) => {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| p.to_string_lossy().to_string());
            format!("{name} — Local")
        }
    }
}

fn get_thumb(item: &Item, px: u32) -> Option<Pixmap> {
    let key = format!("{}@{px}", item.path.to_string_lossy().to_lowercase());
    if let Ok(c) = THUMBS.lock() {
        if let Some(v) = c.get(&key) {
            return v.clone();
        }
    }
    let pm = if item.is_dir {
        let low = item.name.to_lowercase();
        crate::dock_extras::folder_icon(px, low == "downloads")
    } else if is_image_ext(&item.ext) {
        gfx::image_file(&item.path.to_string_lossy(), px)
    } else {
        crate::shell::icon(&item.path.to_string_lossy(), px)
    };
    if let Ok(mut c) = THUMBS.lock() {
        if c.len() > 300 {
            c.clear();
        }
        c.insert(key, pm.clone());
    }
    pm
}

// ------------------------------------------------------------------ Window IDs

const ID_CLOSE: u32 = 1;
const ID_MIN: u32 = 2;
const ID_MAX: u32 = 3;
const ID_BACK: u32 = 4;
const ID_FWD: u32 = 5;
const ID_VIEW_ICONS: u32 = 10;
const ID_VIEW_LIST: u32 = 11;
const ID_VIEW_COLS: u32 = 12;
const ID_VIEW_GAL: u32 = 13;
const ID_SORT: u32 = 14;
const ID_SHARE: u32 = 15;
const ID_TAG_BTN: u32 = 16;
const ID_MORE: u32 = 17;
const ID_SEARCH_BTN: u32 = 18;
const ID_DRAG_BAR: u32 = 19;
const ID_COL_SORT_NAME: u32 = 20;
const ID_COL_SORT_DATE: u32 = 21;
const ID_COL_SORT_SIZE: u32 = 22;
const ID_COL_SORT_KIND: u32 = 23;
const ID_QL_CLOSE: u32 = 24;
const ID_SIDE: u32 = 100;
const ID_ITEM: u32 = 1000;
const ID_COL_PARENT: u32 = 5000;

struct SideEntry {
    label: String,
    glyph: char,
    loc: Option<Location>,
    tag_dot: Option<TagColor>,
    section: Option<&'static str>,
    is_airdrop: bool,
    is_trash: bool,
}

struct State {
    hwnd: HWND,
    dpi: f64,
    x: i32,
    y: i32,
    w: f32,
    h: f32,
    maximized: bool,
    saved_rect: (i32, i32, f32, f32),
    dark: bool,
    surface: Option<Surface>,
    shadow: Option<(u32, u32, Pixmap, i32, i32)>,
    loc: Location,
    history: Vec<Location>,
    hist_pos: usize,
    items: Vec<Item>,
    shown: Vec<usize>,
    sel: Option<usize>,
    sel_set: std::collections::HashSet<usize>,
    last_click: Option<(usize, Instant)>,
    view: ViewMode,
    sort: SortBy,
    sort_asc: bool,
    show_hidden: bool,
    scroll: f32,
    search_open: bool,
    query: String,
    renaming: Option<(usize, String)>,
    quick_look: Option<usize>,
    hover: Option<u32>,
    spots: Vec<(u32, f32, f32, f32, f32)>,
    side: Vec<SideEntry>,
    dragging: Option<(i32, i32, i32, i32)>,
    marquee: Option<((f32, f32), (f32, f32))>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn build_sidebar() -> Vec<SideEntry> {
    let mut s = vec![
        SideEntry { label: "Recentes".into(), glyph: '\u{E823}', loc: Some(Location::Recents), tag_dot: None, section: None, is_airdrop: false, is_trash: false },
        SideEntry { label: "Compartilhados".into(), glyph: '\u{E716}', loc: Some(Location::Shared), tag_dot: None, section: None, is_airdrop: false, is_trash: false },
        SideEntry { label: "Aplicativos".into(), glyph: '\u{E71D}', loc: Some(Location::Apps), tag_dot: None, section: Some("Favoritos"), is_airdrop: false, is_trash: false },
        SideEntry { label: "Área de Trabalho".into(), glyph: '\u{E7F4}', loc: Some(Location::Desktop), tag_dot: None, section: None, is_airdrop: false, is_trash: false },
        SideEntry { label: "Documentos".into(), glyph: '\u{E8A5}', loc: Some(Location::Path(user_dir("Documents"))), tag_dot: None, section: None, is_airdrop: false, is_trash: false },
        SideEntry { label: "Downloads".into(), glyph: '\u{E896}', loc: Some(Location::Path(user_dir("Downloads"))), tag_dot: None, section: None, is_airdrop: false, is_trash: false },
    ];
    let mut first_loc = true;
    if let Some(od) = onedrive_dir() {
        s.push(SideEntry {
            label: "OneDrive".into(),
            glyph: '\u{E753}',
            loc: Some(Location::Path(od)),
            tag_dot: None,
            section: Some("Locais"),
            is_airdrop: false,
            is_trash: false,
        });
        first_loc = false;
    }
    s.push(SideEntry {
        label: "AirDrop".into(),
        glyph: '\u{E72D}',
        loc: Some(Location::Shared),
        tag_dot: None,
        section: if first_loc { Some("Locais") } else { None },
        is_airdrop: true,
        is_trash: false,
    });
    for d in drives().into_iter().take(3) {
        let lbl = d.to_string_lossy().trim_end_matches('\\').to_string();
        s.push(SideEntry { label: lbl, glyph: '\u{EDA2}', loc: Some(Location::Path(d)), tag_dot: None, section: None, is_airdrop: false, is_trash: false });
    }
    s.push(SideEntry { label: "Lixeira".into(), glyph: '\u{E74D}', loc: Some(Location::Trash), tag_dot: None, section: None, is_airdrop: false, is_trash: true });
    for (i, t) in TagColor::ALL.iter().enumerate() {
        s.push(SideEntry {
            label: t.label_pt().into(),
            glyph: '\u{E735}',
            loc: Some(Location::Tag(*t)),
            tag_dot: Some(*t),
            section: if i == 0 { Some("Etiquetas") } else { None },
            is_airdrop: false,
            is_trash: false,
        });
    }
    s
}

impl State {
    fn reload(&mut self) {
        self.items = read_location(&self.loc, self.show_hidden);
        self.sort_and_filter();
    }

    fn sort_and_filter(&mut self) {
        let q = self.query.trim().to_lowercase();
        let mut idxs: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| q.is_empty() || it.name.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect();
        let items = &self.items;
        let asc = self.sort_asc;
        idxs.sort_by(|&a, &b| {
            let (ia, ib) = (&items[a], &items[b]);
            // Folders first in Finder
            let ord = ib.is_dir.cmp(&ia.is_dir).then_with(|| match self.sort {
                SortBy::Name => ia.name.to_lowercase().cmp(&ib.name.to_lowercase()),
                SortBy::Date => ia.modified.cmp(&ib.modified),
                SortBy::Size => ia.size.cmp(&ib.size),
                SortBy::Kind => ia.kind.cmp(&ib.kind).then_with(|| ia.name.to_lowercase().cmp(&ib.name.to_lowercase())),
            });
            if asc { ord } else { ord.reverse() }
        });
        self.shown = idxs;
        self.sel_set.retain(|s| self.shown.contains(s));
        if let Some(s) = self.sel {
            if !self.shown.contains(&s) {
                self.sel = None;
            }
        }
    }

    fn navigate(&mut self, loc: Location, push_hist: bool) {
        if push_hist {
            self.history.truncate(self.hist_pos + 1);
            self.history.push(loc.clone());
            self.hist_pos = self.history.len() - 1;
        }
        self.loc = loc;
        self.sel = None;
        self.sel_set.clear();
        self.scroll = 0.0;
        self.quick_look = None;
        self.renaming = None;
        self.reload();
    }

    fn is_selected(&self, idx: usize) -> bool {
        self.sel == Some(idx) || self.sel_set.contains(&idx)
    }

    fn selected_file_paths(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for &idx in &self.shown {
            if self.is_selected(idx) {
                if let Some(it) = self.items.get(idx) {
                    if !it.is_dir {
                        out.push(it.path.clone());
                    }
                }
            }
        }
        out
    }

    fn selected_item(&self) -> Option<&Item> {
        self.sel.and_then(|i| self.items.get(i))
    }

    fn current_dir(&self) -> Option<PathBuf> {
        match &self.loc {
            Location::Path(p) => Some(p.clone()),
            Location::Shared => Some(crate::airdrop::downloads_dir()),
            _ => None,
        }
    }

    fn new_folder(&mut self) {
        let Some(dir) = self.current_dir() else { return };
        let mut name = "Nova Pasta".to_string();
        for n in 2..100 {
            if !dir.join(&name).exists() {
                break;
            }
            name = format!("Nova Pasta {n}");
        }
        let target = dir.join(&name);
        if fs::create_dir(&target).is_ok() {
            self.reload();
            if let Some(idx) = self.items.iter().position(|it| it.path == target) {
                self.sel = Some(idx);
                self.renaming = Some((idx, name));
            }
        }
    }

    fn duplicate_selected(&mut self) {
        let Some(it) = self.selected_item().cloned() else { return };
        if it.is_dir {
            return;
        }
        let parent = it.path.parent().unwrap_or_else(|| Path::new("."));
        let (stem, ext) = match it.name.rsplit_once('.') {
            Some((s, e)) => (s.to_string(), format!(".{e}")),
            None => (it.name.clone(), String::new()),
        };
        let mut dest = parent.join(format!("{stem} - cópia{ext}"));
        for n in 2..100 {
            if !dest.exists() {
                break;
            }
            dest = parent.join(format!("{stem} - cópia {n}{ext}"));
        }
        if fs::copy(&it.path, &dest).is_ok() {
            self.reload();
        }
    }

    fn trash_selected(&mut self) {
        let Some(it) = self.selected_item().cloned() else { return };
        let escaped = it.path.to_string_lossy().replace('\'', "''");
        let script = format!(
            "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::Delete{}('{}', 'OnlyErrorDialogs', 'SendToRecycleBin')",
            if it.is_dir { "Directory" } else { "File" },
            escaped
        );
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
            .status();
        self.sel = None;
        self.quick_look = None;
        self.reload();
    }

    fn commit_rename(&mut self) {
        let Some((idx, new_name)) = self.renaming.take() else { return };
        let clean = new_name.trim();
        if clean.is_empty() {
            return;
        }
        if let Some(it) = self.items.get(idx) {
            if let Some(parent) = it.path.parent() {
                let dest = parent.join(clean);
                if dest != it.path && !dest.exists() {
                    if fs::rename(&it.path, &dest).is_ok() {
                        if let Some(tag) = get_tag(&it.path) {
                            set_tag(&it.path, None);
                            set_tag(&dest, Some(tag));
                        }
                        self.reload();
                    }
                }
            }
        }
    }
}

fn work_area_at(x: i32, y: i32) -> windows::Win32::Foundation::RECT {
    unsafe {
        let pt = windows::Win32::Foundation::POINT { x, y };
        let hm = windows::Win32::Graphics::Gdi::MonitorFromPoint(pt, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST);
        let mut mi = windows::Win32::Graphics::Gdi::MONITORINFO {
            cbSize: std::mem::size_of::<windows::Win32::Graphics::Gdi::MONITORINFO>() as u32,
            ..Default::default()
        };
        if windows::Win32::Graphics::Gdi::GetMonitorInfoW(hm, &mut mi).as_bool() {
            mi.rcWork
        } else {
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: GetSystemMetrics(SM_CXSCREEN),
                bottom: GetSystemMetrics(SM_CYSCREEN),
            }
        }
    }
}

/// Minimum window `y` so the visible Finder title bar never goes behind the top menu bar.
fn min_top_y(x: i32, y: i32, dpi: f64) -> i32 {
    let wa = work_area_at(x, y);
    wa.top - (MARGIN * dpi as f32).round() as i32
}

/// Restore Finder (if minimized), center it cleanly inside the active monitor's work area,
/// bring it to front, and notify the top menu bar immediately.
pub fn center_in_view() {
    let (wa, dpi) = crate::display::cursor_work_area();
    let mut target_hwnd = None;
    STATE.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            let s = dpi as f32;
            st.dpi = dpi;
            st.maximized = false;
            let wa_w = (wa.right - wa.left) as f32 / s;
            let wa_h = (wa.bottom - wa.top) as f32 / s;
            st.w = DEFAULT_W.min(wa_w - 32.0).max(760.0);
            st.h = DEFAULT_H.min(wa_h - 32.0).max(480.0);
            let pw = ((st.w + 2.0 * MARGIN) * s).ceil() as i32;
            let ph = ((st.h + 2.0 * MARGIN) * s).ceil() as i32;
            let margin_px = (MARGIN * s).round() as i32;
            st.x = wa.left + ((wa.right - wa.left) - pw) / 2;
            st.y = (wa.top + ((wa.bottom - wa.top) - ph) / 2).max(wa.top - margin_px);
            target_hwnd = Some((st.hwnd, st.x, st.y, pw, ph));
        }
    });
    if let Some((hwnd, x, y, pw, ph)) = target_hwnd {
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetWindowPos(hwnd, HWND::default(), x, y, pw, ph, SWP_NOZORDER | SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
        }
        render();
        crate::push(crate::Ev::Foreground(hwnd.0 as isize));
    } else {
        open(HWND::default(), None);
    }
}

pub fn minimize_window() {
    let h = FINDER_HWND.load(std::sync::atomic::Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = ShowWindow(HWND(h as *mut _), SW_MINIMIZE);
        }
    }
}

pub fn close_window() {
    close_win();
}

pub fn toggle_zoom() {
    let mut changed = false;
    STATE.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            if st.maximized {
                let (ox, oy, ow, oh) = st.saved_rect;
                st.x = ox;
                st.y = oy;
                st.w = ow;
                st.h = oh;
                st.maximized = false;
            } else {
                st.saved_rect = (st.x, st.y, st.w, st.h);
                let wa = work_area_at(st.x + 40, st.y + 40);
                let s = st.dpi as f32;
                let margin_px = (MARGIN * s).round() as i32;
                st.x = wa.left - margin_px;
                st.y = wa.top - margin_px;
                st.w = ((wa.right - wa.left) as f32 / s).max(760.0);
                st.h = ((wa.bottom - wa.top) as f32 / s).max(480.0);
                st.maximized = true;
            }
            changed = true;
        }
    });
    if changed {
        render();
    }
}

pub fn snap_half(left: bool) {
    let mut changed = false;
    STATE.with(|c| {
        if let Some(st) = c.borrow_mut().as_mut() {
            let wa = work_area_at(st.x + 40, st.y + 40);
            let s = st.dpi as f32;
            let margin_px = (MARGIN * s).round() as i32;
            let half_w = (wa.right - wa.left) / 2;
            st.maximized = false;
            st.x = if left { wa.left - margin_px } else { wa.left + half_w - margin_px };
            st.y = wa.top - margin_px;
            st.w = (half_w as f32 / s).max(480.0);
            st.h = ((wa.bottom - wa.top) as f32 / s).max(420.0);
            changed = true;
        }
    });
    if changed {
        render();
    }
}

pub fn open(owner: HWND, start_path: Option<PathBuf>) {
    let existing = STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if existing.is_some() && start_path.is_none() {
        let h = existing.unwrap();
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        // Keep top menu bar in sync with Finder even if Windows skips EVENT_SYSTEM_FOREGROUND for same-PID windows.
        crate::push(crate::Ev::Foreground(h.0 as isize));
        return;
    }
    open_location(owner, Location::Path(start_path.unwrap_or_else(|| user_dir("Documents"))));
}

pub fn open_trash(owner: HWND) {
    open_location(owner, Location::Trash);
}

fn open_location(_owner: HWND, initial: Location) {
    let existing = STATE.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if let Some(h) = existing {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.navigate(initial, true);
            }
        });
        render();
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        crate::push(crate::Ev::Foreground(h.0 as isize));
        return;
    }

    let (wa, dpi) = crate::display::cursor_work_area();
    let s = dpi as f32;
    let wa_w = (wa.right - wa.left) as f32 / s;
    let wa_h = (wa.bottom - wa.top) as f32 / s;
    let w = DEFAULT_W.min(wa_w - 32.0).max(760.0);
    let h = DEFAULT_H.min(wa_h - 32.0).max(480.0);
    let pw = ((w + 2.0 * MARGIN) * s).ceil() as i32;
    let ph = ((h + 2.0 * MARGIN) * s).ceil() as i32;
    let margin_px = (MARGIN * s).round() as i32;
    let x = wa.left + ((wa.right - wa.left) - pw) / 2;
    let y = (wa.top + ((wa.bottom - wa.top) - ph) / 2).max(wa.top - margin_px);

    let dark = crate::config::Config::load().is_dark(crate::sysctl::dark());

    let hinst = unsafe { GetModuleHandleW(None).unwrap() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: w!("GoldenGlassFinderBeta"),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    // Pass HWND::default() (no owner) so Finder is an independent normal window and does NOT inherit
    // WS_EX_TOPMOST from the Dock.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_APPWINDOW,
            w!("GoldenGlassFinderBeta"),
            w!("Finder Beta — Golden Glass"),
            WS_POPUP | WS_MINIMIZEBOX,
            x,
            y,
            pw,
            ph,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        )
    };
    let Ok(hwnd) = hwnd else { return };
    FINDER_HWND.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);

    let mut st = State {
        hwnd,
        dpi,
        x,
        y,
        w,
        h,
        maximized: false,
        saved_rect: (x, y, w, h),
        dark,
        surface: None,
        shadow: None,
        loc: initial.clone(),
        history: vec![initial],
        hist_pos: 0,
        items: Vec::new(),
        shown: Vec::new(),
        sel: None,
        sel_set: std::collections::HashSet::new(),
        last_click: None,
        view: ViewMode::Icons,
        sort: SortBy::Name,
        sort_asc: true,
        show_hidden: false,
        scroll: 0.0,
        search_open: false,
        query: String::new(),
        renaming: None,
        quick_look: None,
        hover: None,
        spots: Vec::new(),
        side: build_sidebar(),
        dragging: None,
        marquee: None,
    };
    st.reload();
    STATE.with(|c| *c.borrow_mut() = Some(st));
    render();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    crate::push(crate::Ev::Foreground(hwnd.0 as isize));
}

fn close_win() {
    FINDER_HWND.store(0, std::sync::atomic::Ordering::Relaxed);
    let h = STATE.with(|c| c.borrow_mut().take().map(|s| s.hwnd));
    if let Some(h) = h {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn render() {
    STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(st) = guard.as_mut() else { return };
        let s = st.dpi as f32;
        let pw = ((st.w + 2.0 * MARGIN) * s).ceil() as u32;
        let ph = ((st.h + 2.0 * MARGIN) * s).ceil() as u32;
        if st.surface.as_ref().is_none_or(|sf| sf.w != pw || sf.h != ph) {
            st.surface = Surface::new(pw, ph);
        }
        let dark = st.dark;
        let (gx, gy, gw, gh, gr) = (MARGIN * s, MARGIN * s, st.w * s, st.h * s, 20.0 * s);

        if st.shadow.as_ref().is_none_or(|(sw, sh, _, _, _)| *sw != pw || *sh != ph) {
            st.shadow = gfx::rrect_shadow(gx, gy + 8.0 * s, gw, gh, gr, 16.0 * s, (0, 0, 0, 0x80))
                .map(|(sh, sx, sy)| (pw, ph, sh, sx.round() as i32, sy.round() as i32));
        }

        let Some(mut sf) = st.surface.take() else { return };
        let mut pm = sf.pixmap();
        pm.fill(Color::TRANSPARENT);

        if let Some((_, _, sh, sx, sy)) = st.shadow.as_ref() {
            gfx::blit_over(&mut pm, sh, *sx, *sy);
        }

        // Main window background (light clean macOS Tahoe look, or rich dark mode)
        let main_bg = if dark { (0x20, 0x1E, 0x1C, 0xF8) } else { (0xFF, 0xFF, 0xFF, 0xFA) };
        if let Some(path) = gfx::rrect(gx, gy, gw, gh, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color_rgba8(main_bg.0, main_bg.1, main_bg.2, main_bg.3);
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }

        // Left frosted sidebar panel
        let side_bg = if dark { (0x2B, 0x29, 0x27, 0xF4) } else { (0xF5, 0xF3, 0xF2, 0xF6) };
        if let Some(path) = gfx::rrect(gx, gy, SIDE_W * s, gh, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color_rgba8(side_bg.0, side_bg.1, side_bg.2, side_bg.3);
            pm.fill_path(&path, &p, FillRule::Winding, Transform::identity(), None);
        }
        // Square off the inner edge of the sidebar
        if let Some(rect) = tiny_skia::Rect::from_xywh(gx + (SIDE_W - 22.0) * s, gy, 22.0 * s, gh) {
            let mut p = Paint::default();
            p.set_color_rgba8(side_bg.0, side_bg.1, side_bg.2, side_bg.3);
            pm.fill_rect(rect, &p, Transform::identity(), None);
        }

        gfx::specular_rim(&mut pm, gx, gy, gw, gh, gr, 1.0 * s, if dark { 0x60 } else { 0x90 }, if dark { 0x28 } else { 0x40 });
        if let Some(border) = gfx::rrect(gx + 0.5, gy + 0.5, gw - 1.0, gh - 1.0, gr) {
            let mut p = Paint::default();
            p.anti_alias = true;
            p.set_color_rgba8(if dark { 255 } else { 0 }, if dark { 255 } else { 0 }, if dark { 255 } else { 0 }, if dark { 0x1E } else { 0x16 });
            pm.stroke_path(&border, &p, &Stroke { width: 1.0 * s, ..Default::default() }, Transform::identity(), None);
        }

        let ox = MARGIN;
        let oy = MARGIN;
        let fg = if dark { (245u8, 246u8, 250u8) } else { (28u8, 30u8, 34u8) };
        let muted = if dark { (155u8, 160u8, 172u8) } else { (110u8, 114u8, 124u8) };
        let div_col = if dark { (255u8, 255u8, 255u8, 0x1A) } else { (0u8, 0u8, 0u8, 0x12) };
        let pill_bg = if dark { (255u8, 255u8, 255u8, 0x18) } else { (0u8, 0u8, 0u8, 0x09) };
        let accent = (0xFFu8, 0x84u8, 0x0Au8, 0xFFu8); // BGRA #0A84FF

        let fill_rr = |pm: &mut tiny_skia::PixmapMut<'_>, x: f32, y: f32, w: f32, h: f32, r: f32, bgra: (u8, u8, u8, u8)| {
            if let Some(p) = gfx::rrect((ox + x) * s, (oy + y) * s, w * s, h * s, r * s) {
                let mut paint = Paint::default();
                paint.anti_alias = true;
                paint.set_color_rgba8(bgra.0, bgra.1, bgra.2, bgra.3);
                pm.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        };
        let draw_text = |pm: &mut tiny_skia::PixmapMut<'_>, text: &str, px: f32, weight: i32, rgb: (u8, u8, u8), x: f32, y: f32, max_w: f32| {
            let f = Font { face: gfx::ui_face(), px: (px * s).round() as i32, weight };
            let mut s_out = text.to_string();
            if max_w > 0.0 && (gfx::smooth_text_width(&s_out, f) / s as f64) as f32 > max_w {
                let est = ((max_w / (px * 0.56)).max(3.0) as usize).min(s_out.chars().count());
                s_out = s_out.chars().take(est).collect();
                while s_out.chars().count() > 2 && (gfx::smooth_text_width(&format!("{s_out}…"), f) / s as f64) as f32 > max_w {
                    s_out.pop();
                }
                s_out.push('…');
            }
            if let Some(t) = gfx::smooth_text_ex(&s_out, f, rgb) {
                gfx::blit_over(pm, &t, ((ox + x) * s).round() as i32, ((oy + y) * s).round() as i32);
            }
        };
        let draw_glyph = |pm: &mut tiny_skia::PixmapMut<'_>, ch: char, px: f32, rgb: (u8, u8, u8), cx: f32, cy: f32| {
            let f = Font { face: gfx::ICONS, px: (px * s).round() as i32, weight: 400 };
            if let Some(t) = gfx::text_ex(&ch.to_string(), f, rgb) {
                gfx::blit_over(
                    pm,
                    &t,
                    ((ox + cx) * s - t.width() as f32 / 2.0).round() as i32,
                    ((oy + cy) * s - t.height() as f32 / 2.0).round() as i32,
                );
            }
        };

        let mut spots = Vec::new();

        // Sidebar divider
        fill_rr(&mut pm, SIDE_W, 0.0, 1.0, st.h, 0.0, div_col);

        // Traffic lights (shared macOS GoldenGate 27 component; UpdateLayeredWindow surface is BGRA)
        let tl_cfg = crate::traffic_lights::TrafficConfig {
            x0: 24.0,
            cy: 24.0,
            radius: 6.0,
            step: 20.0,
            ids: [ID_CLOSE, ID_MIN, ID_MAX],
            active: [true, true, true],
            dark,
            bgra: true,
        };
        crate::traffic_lights::draw_pixmap(&mut pm, ox, oy, s, st.hover, &mut spots, &tl_cfg);

        // Sidebar items
        let mut sy = 56.0;
        for (i, entry) in st.side.iter().enumerate() {
            if let Some(sec) = entry.section {
                sy += 8.0;
                draw_text(&mut pm, sec, 10.5, 600, muted, 18.0, sy, SIDE_W - 28.0);
                sy += 19.0;
            }
            let active = entry.loc.as_ref().is_some_and(|l| l == &st.loc) && !entry.is_airdrop;
            let row_h = 26.0;
            let id = ID_SIDE + i as u32;
            let hov = st.hover == Some(id);
            if active {
                fill_rr(&mut pm, 10.0, sy, SIDE_W - 20.0, row_h, 8.0, if dark { (255, 255, 255, 0x22) } else { (0, 0, 0, 0x10) });
            } else if hov {
                fill_rr(&mut pm, 10.0, sy, SIDE_W - 20.0, row_h, 8.0, if dark { (255, 255, 255, 0x12) } else { (0, 0, 0, 0x08) });
            }
            if let Some(tag) = entry.tag_dot {
                fill_rr(&mut pm, 18.0, sy + 8.0, 10.0, 10.0, 5.0, tag.bgra());
            } else {
                let gcol = if entry.is_airdrop && crate::airdrop::is_running() {
                    (10, 132, 255)
                } else {
                    (10, 132, 255)
                };
                draw_glyph(&mut pm, entry.glyph, 13.5, gcol, 24.0, sy + row_h / 2.0);
            }
            draw_text(&mut pm, &entry.label, 12.5, if active { 600 } else { 500 }, fg, 40.0, sy + 5.5, SIDE_W - 52.0);
            spots.push((id, 10.0, sy, SIDE_W - 20.0, row_h));
            sy += row_h + 2.0;
        }

        // Top toolbar (right pane)
        let rx = SIDE_W + 14.0;
        let rw = st.w - SIDE_W - 28.0;
        let ty = 12.0;
        let th = 32.0;
        // Drag bar spot across empty toolbar space
        spots.push((ID_DRAG_BAR, SIDE_W, 0.0, st.w - SIDE_W, TOP_H));

        // Back / Forward pill
        fill_rr(&mut pm, rx, ty, 64.0, th, 16.0, pill_bg);
        let can_back = st.hist_pos > 0;
        let can_fwd = st.hist_pos + 1 < st.history.len();
        draw_glyph(&mut pm, '\u{E76B}', 11.5, if can_back { fg } else { muted }, rx + 16.0, ty + th / 2.0);
        fill_rr(&mut pm, rx + 32.0, ty + 7.0, 1.0, th - 14.0, 0.0, div_col);
        draw_glyph(&mut pm, '\u{E76C}', 11.5, if can_fwd { fg } else { muted }, rx + 48.0, ty + th / 2.0);
        spots.push((ID_BACK, rx, ty, 32.0, th));
        spots.push((ID_FWD, rx + 32.0, ty, 32.0, th));

        // Title
        let title = location_title(&st.loc);
        draw_text(&mut pm, &title, 15.0, 700, fg, rx + 76.0, ty + 6.5, (rw - 390.0).max(120.0));

        // Right toolbar controls (right-to-left)
        let mut bx = rx + rw;
        // Search circle
        bx -= 32.0;
        fill_rr(&mut pm, bx, ty, 32.0, th, 16.0, if st.search_open { accent } else { pill_bg });
        draw_glyph(&mut pm, '\u{E721}', 13.0, if st.search_open { (255, 255, 255) } else { fg }, bx + 16.0, ty + th / 2.0);
        spots.push((ID_SEARCH_BTN, bx, ty, 32.0, th));
        bx -= 10.0;

        // Actions pill: Share (AirDrop), Tag, More (...)
        bx -= 98.0;
        fill_rr(&mut pm, bx, ty, 98.0, th, 16.0, pill_bg);
        draw_glyph(&mut pm, '\u{E72D}', 13.0, fg, bx + 18.0, ty + th / 2.0);
        draw_glyph(&mut pm, '\u{E8EC}', 13.0, fg, bx + 49.0, ty + th / 2.0);
        draw_glyph(&mut pm, '\u{E712}', 13.0, fg, bx + 80.0, ty + th / 2.0);
        spots.push((ID_SHARE, bx, ty, 32.0, th));
        spots.push((ID_TAG_BTN, bx + 33.0, ty, 32.0, th));
        spots.push((ID_MORE, bx + 65.0, ty, 33.0, th));
        bx -= 10.0;

        // Sort button pill
        bx -= 44.0;
        fill_rr(&mut pm, bx, ty, 44.0, th, 16.0, pill_bg);
        draw_glyph(&mut pm, '\u{E8CB}', 13.0, fg, bx + 22.0, ty + th / 2.0);
        spots.push((ID_SORT, bx, ty, 44.0, th));
        bx -= 10.0;

        // View mode segmented pill (Icons | List | Columns | Gallery)
        let seg_w = 136.0;
        bx -= seg_w;
        fill_rr(&mut pm, bx, ty, seg_w, th, 16.0, pill_bg);
        for (i, (id, vm, g)) in [
            (ID_VIEW_ICONS, ViewMode::Icons, '\u{F0E2}'),
            (ID_VIEW_LIST, ViewMode::List, '\u{E8FD}'),
            (ID_VIEW_COLS, ViewMode::Columns, '\u{E89F}'),
            (ID_VIEW_GAL, ViewMode::Gallery, '\u{E8B9}'),
        ]
        .iter()
        .enumerate()
        {
            let ix = bx + 3.0 + i as f32 * 32.5;
            if st.view == *vm {
                fill_rr(&mut pm, ix, ty + 3.0, 31.0, th - 6.0, 13.0, if dark { (255, 255, 255, 0x2A) } else { (255, 255, 255, 0xFF) });
            }
            draw_glyph(&mut pm, *g, 13.0, if st.view == *vm { fg } else { muted }, ix + 15.5, ty + th / 2.0);
            spots.push((*id, ix, ty, 32.5, th));
        }

        // Optional inline search bar strip
        let mut cy0 = TOP_H + 4.0;
        if st.search_open {
            fill_rr(&mut pm, rx, cy0, rw, 30.0, 10.0, pill_bg);
            draw_glyph(&mut pm, '\u{E721}', 12.0, muted, rx + 16.0, cy0 + 15.0);
            let txt = if st.query.is_empty() { "Filtrar nesta pasta…" } else { st.query.as_str() };
            draw_text(&mut pm, txt, 12.5, 400, if st.query.is_empty() { muted } else { fg }, rx + 32.0, cy0 + 7.0, rw - 44.0);
            cy0 += 38.0;
        }

        let body_h = (st.h - cy0 - FOOT_H).max(120.0);

        // Render active view mode
        match st.view {
            ViewMode::Icons => {
                let cols = ((rw / 118.0).floor() as usize).max(3);
                let cell_w = rw / cols as f32;
                let cell_h = 112.0;
                for (pos, &idx) in st.shown.iter().enumerate() {
                    let r = pos / cols;
                    let c = pos % cols;
                    let ix = rx + c as f32 * cell_w;
                    let iy = cy0 + r as f32 * cell_h - st.scroll;
                    if iy + cell_h < cy0 || iy > cy0 + body_h {
                        continue;
                    }
                    let it = &st.items[idx];
                    let selected = st.is_selected(idx);
                    if selected {
                        fill_rr(&mut pm, ix + 8.0, iy + 4.0, cell_w - 16.0, cell_h - 8.0, 10.0, if dark { (0xFF, 0x84, 0x0A, 0x38) } else { (0xFF, 0x84, 0x0A, 0x20) });
                    }
                    if let Some(thumb) = get_thumb(it, 64) {
                        let tw = thumb.width() as f32 / s;
                        let th_px = thumb.height() as f32 / s;
                        let sc = (60.0 / tw.max(th_px).max(1.0)).min(1.0);
                        let dx = (ox + ix + (cell_w - 60.0) / 2.0 + (60.0 - tw * sc) / 2.0) * s;
                        let dy = (oy + iy + 10.0 + (60.0 - th_px * sc) / 2.0) * s;
                        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
                        pm.draw_pixmap(0, 0, thumb.as_ref(), &paint, Transform::from_scale(sc * s, sc * s).post_translate(dx, dy), None);
                    }
                    let tag = get_tag(&it.path);
                    let lbl = if let Some((ri, ref buf)) = st.renaming {
                        if ri == idx { format!("{buf}|") } else { it.name.clone() }
                    } else {
                        it.name.clone()
                    };
                    let name_max = cell_w - 16.0;
                    let f = Font { face: gfx::ui_face(), px: (11.5 * s).round() as i32, weight: if selected { 600 } else { 500 } };
                    let lw = (gfx::smooth_text_width(&lbl, f) / s as f64).min(name_max as f64) as f32;
                    let lx = ix + (cell_w - lw) / 2.0;
                    if let Some(tg) = tag {
                        fill_rr(&mut pm, lx - 12.0, iy + 81.0, 8.0, 8.0, 4.0, tg.bgra());
                    }
                    draw_text(&mut pm, &lbl, 11.5, if selected { 600 } else { 500 }, fg, lx, iy + 76.0, name_max);
                    spots.push((ID_ITEM + idx as u32, ix + 4.0, iy + 4.0, cell_w - 8.0, cell_h - 8.0));
                }
            }
            ViewMode::List => {
                // Header
                fill_rr(&mut pm, rx, cy0, rw, 26.0, 0.0, if dark { (255, 255, 255, 0x0A) } else { (0, 0, 0, 0x05) });
                let col_date = rx + rw - 290.0;
                let col_size = rx + rw - 160.0;
                let col_kind = rx + rw - 86.0;
                draw_text(&mut pm, "Nome", 11.5, 600, muted, rx + 30.0, cy0 + 6.0, 200.0);
                draw_text(&mut pm, "Modificado", 11.5, 600, muted, col_date, cy0 + 6.0, 120.0);
                draw_text(&mut pm, "Tamanho", 11.5, 600, muted, col_size, cy0 + 6.0, 70.0);
                draw_text(&mut pm, "Tipo", 11.5, 600, muted, col_kind, cy0 + 6.0, 80.0);
                spots.push((ID_COL_SORT_NAME, rx, cy0, col_date - rx, 26.0));
                spots.push((ID_COL_SORT_DATE, col_date, cy0, col_size - col_date, 26.0));
                spots.push((ID_COL_SORT_SIZE, col_size, cy0, col_kind - col_size, 26.0));
                spots.push((ID_COL_SORT_KIND, col_kind, cy0, rx + rw - col_kind, 26.0));

                let rh = 28.0;
                for (pos, &idx) in st.shown.iter().enumerate() {
                    let iy = cy0 + 28.0 + pos as f32 * rh - st.scroll;
                    if iy + rh < cy0 + 26.0 || iy > cy0 + body_h {
                        continue;
                    }
                    let it = &st.items[idx];
                    let selected = st.is_selected(idx);
                    if selected {
                        fill_rr(&mut pm, rx, iy, rw, rh, 6.0, accent);
                    } else if pos % 2 == 1 {
                        fill_rr(&mut pm, rx, iy, rw, rh, 4.0, if dark { (255, 255, 255, 0x06) } else { (0, 0, 0, 0x03) });
                    }
                    let rfg = if selected { (255, 255, 255) } else { fg };
                    let rmut = if selected { (230, 238, 255) } else { muted };
                    if let Some(tg) = get_tag(&it.path) {
                        fill_rr(&mut pm, rx + 8.0, iy + 10.0, 8.0, 8.0, 4.0, tg.bgra());
                    } else {
                        draw_glyph(&mut pm, if it.is_dir { '\u{E8B7}' } else { '\u{E8A5}' }, 13.0, if selected { (255, 255, 255) } else { (10, 132, 255) }, rx + 14.0, iy + rh / 2.0);
                    }
                    draw_text(&mut pm, &it.name, 12.0, 500, rfg, rx + 30.0, iy + 6.5, (col_date - rx - 38.0).max(80.0));
                    draw_text(&mut pm, &format_date(it.modified), 11.5, 400, rmut, col_date, iy + 6.5, 124.0);
                    let sz_txt = if it.is_dir { "--".to_string() } else { format_size(it.size) };
                    draw_text(&mut pm, &sz_txt, 11.5, 400, rmut, col_size, iy + 6.5, 68.0);
                    draw_text(&mut pm, &it.kind, 11.5, 400, rmut, col_kind, iy + 6.5, 82.0);
                    spots.push((ID_ITEM + idx as u32, rx, iy, rw, rh));
                }
            }
            ViewMode::Columns => {
                let c1_w = (rw * 0.42).max(180.0);
                fill_rr(&mut pm, rx + c1_w, cy0, 1.0, body_h, 0.0, div_col);
                let rh = 26.0;
                for (pos, &idx) in st.shown.iter().enumerate() {
                    let iy = cy0 + pos as f32 * rh - st.scroll;
                    if iy + rh < cy0 || iy > cy0 + body_h {
                        continue;
                    }
                    let it = &st.items[idx];
                    let selected = st.is_selected(idx);
                    if selected {
                        fill_rr(&mut pm, rx, iy, c1_w - 6.0, rh, 6.0, accent);
                    }
                    draw_glyph(&mut pm, if it.is_dir { '\u{E8B7}' } else { '\u{E8A5}' }, 12.5, if selected { (255, 255, 255) } else { (10, 132, 255) }, rx + 14.0, iy + rh / 2.0);
                    draw_text(&mut pm, &it.name, 12.0, 500, if selected { (255, 255, 255) } else { fg }, rx + 30.0, iy + 5.5, c1_w - 46.0);
                    spots.push((ID_ITEM + idx as u32, rx, iy, c1_w - 6.0, rh));
                }
                // Right preview pane
                if let Some(it) = st.selected_item() {
                    let px = rx + c1_w + 24.0;
                    let pw_col = rw - c1_w - 40.0;
                    if let Some(thumb) = get_thumb(it, 160) {
                        let tw = thumb.width() as f32 / s;
                        let th_px = thumb.height() as f32 / s;
                        let sc = (150.0 / tw.max(th_px).max(1.0)).min(1.0);
                        let dx = (ox + px + (pw_col - tw * sc) / 2.0) * s;
                        let dy = (oy + cy0 + 28.0) * s;
                        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
                        pm.draw_pixmap(0, 0, thumb.as_ref(), &paint, Transform::from_scale(sc * s, sc * s).post_translate(dx, dy), None);
                    }
                    draw_text(&mut pm, &it.name, 15.0, 700, fg, px, cy0 + 196.0, pw_col);
                    let meta_str = format!("{}  ·  {}", it.kind, if it.is_dir { "Pasta".to_string() } else { format_size(it.size) });
                    draw_text(&mut pm, &meta_str, 12.0, 400, muted, px, cy0 + 222.0, pw_col);
                    draw_text(&mut pm, &format!("Modificado: {}", format_date(it.modified)), 11.5, 400, muted, px, cy0 + 244.0, pw_col);
                } else {
                    draw_text(&mut pm, "Selecione um item para visualizar", 12.5, 400, muted, rx + c1_w + 24.0, cy0 + 40.0, rw - c1_w - 40.0);
                }
            }
            ViewMode::Gallery => {
                let strip_h = 84.0;
                let stage_h = (body_h - strip_h - 12.0).max(120.0);
                if let Some(it) = st.selected_item().or_else(|| st.shown.first().and_then(|&i| st.items.get(i))) {
                    if let Some(thumb) = get_thumb(it, 256) {
                        let tw = thumb.width() as f32 / s;
                        let th_px = thumb.height() as f32 / s;
                        let max_dim = stage_h.min(rw * 0.65) - 56.0;
                        let sc = (max_dim / tw.max(th_px).max(1.0)).min(1.0);
                        let dx = (ox + rx + (rw - tw * sc) / 2.0) * s;
                        let dy = (oy + cy0 + 16.0 + (max_dim - th_px * sc) / 2.0) * s;
                        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
                        pm.draw_pixmap(0, 0, thumb.as_ref(), &paint, Transform::from_scale(sc * s, sc * s).post_translate(dx, dy), None);
                    }
                    let info = format!("{}  ·  {}", it.name, if it.is_dir { "Pasta".to_string() } else { format_size(it.size) });
                    let f = Font { face: gfx::ui_face(), px: (12.5 * s).round() as i32, weight: 600 };
                    let iw = (gfx::smooth_text_width(&info, f) / s as f64).min(rw as f64) as f32;
                    draw_text(&mut pm, &info, 12.5, 600, fg, rx + (rw - iw) / 2.0, cy0 + stage_h - 24.0, rw);
                }
                let sy_strip = cy0 + stage_h + 6.0;
                fill_rr(&mut pm, rx, sy_strip, rw, strip_h, 10.0, pill_bg);
                let mut tx = rx + 10.0;
                for &idx in st.shown.iter().take(24) {
                    if tx + 64.0 > rx + rw {
                        break;
                    }
                    let it = &st.items[idx];
                    if st.sel == Some(idx) {
                        fill_rr(&mut pm, tx - 3.0, sy_strip + 6.0, 66.0, 72.0, 8.0, accent);
                    }
                    if let Some(thumb) = get_thumb(it, 64) {
                        let tw = thumb.width() as f32 / s;
                        let th_px = thumb.height() as f32 / s;
                        let sc = (54.0 / tw.max(th_px).max(1.0)).min(1.0);
                        let dx = (ox + tx + (60.0 - tw * sc) / 2.0) * s;
                        let dy = (oy + sy_strip + 14.0 + (54.0 - th_px * sc) / 2.0) * s;
                        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
                        pm.draw_pixmap(0, 0, thumb.as_ref(), &paint, Transform::from_scale(sc * s, sc * s).post_translate(dx, dy), None);
                    }
                    spots.push((ID_ITEM + idx as u32, tx - 2.0, sy_strip + 6.0, 64.0, 72.0));
                    tx += 68.0;
                }
            }
        }

        // Rubber-band marquee selection rectangle
        if let Some(((x0, y0), (x1, y1))) = st.marquee {
            let rx = x0.min(x1);
            let ry = y0.min(y1);
            let rw = (x1 - x0).abs();
            let rh = (y1 - y0).abs();
            if rw >= 2.0 || rh >= 2.0 {
                let bcol = (0xFF, 0x84, 0x0A, 0xD8); // macOS blue (BGRA)
                fill_rr(&mut pm, rx, ry, rw, rh, 3.0, (0xFF, 0x84, 0x0A, 0x28));
                fill_rr(&mut pm, rx, ry, rw, 1.2, 0.0, bcol);
                fill_rr(&mut pm, rx, ry + rh - 1.2, rw, 1.2, 0.0, bcol);
                fill_rr(&mut pm, rx, ry, 1.2, rh, 0.0, bcol);
                fill_rr(&mut pm, rx + rw - 1.2, ry, 1.2, rh, 0.0, bcol);
            }
        }

        // Bottom status bar
        fill_rr(&mut pm, SIDE_W, st.h - FOOT_H, st.w - SIDE_W, 1.0, 0.0, div_col);
        let sel_count = st.shown.iter().filter(|&&idx| st.is_selected(idx)).count();
        let status = if sel_count > 1 {
            format!("{} itens  ·  {} selecionados", st.shown.len(), sel_count)
        } else {
            match st.selected_item() {
                Some(it) if !it.is_dir => format!("{} itens  ·  1 selecionado  ·  {}", st.shown.len(), format_size(it.size)),
                Some(_) => format!("{} itens  ·  1 pasta selecionada", st.shown.len()),
                None => format!("{} itens", st.shown.len()),
            }
        };
        let f = Font { face: gfx::ui_face(), px: (11.0 * s).round() as i32, weight: 400 };
        let stw = (gfx::smooth_text_width(&status, f) / s as f64) as f32;
        draw_text(&mut pm, &status, 11.0, 400, muted, SIDE_W + (st.w - SIDE_W - stw) / 2.0, st.h - FOOT_H + 7.5, st.w - SIDE_W - 20.0);

        // Quick Look overlay (Spacebar)
        if let Some(qidx) = st.quick_look {
            if let Some(it) = st.items.get(qidx) {
                fill_rr(&mut pm, SIDE_W, TOP_H, st.w - SIDE_W, st.h - TOP_H, 0.0, (0, 0, 0, 0x80));
                let (qw, qh) = (520.0f32.min(st.w - SIDE_W - 40.0), 380.0f32.min(st.h - TOP_H - 40.0));
                let qx = SIDE_W + (st.w - SIDE_W - qw) / 2.0;
                let qy = TOP_H + (st.h - TOP_H - qh) / 2.0;
                fill_rr(&mut pm, qx, qy, qw, qh, 16.0, if dark { (0x24, 0x22, 0x20, 0xFA) } else { (0xFF, 0xFF, 0xFF, 0xFC) });
                draw_text(&mut pm, &it.name, 14.0, 700, fg, qx + 18.0, qy + 14.0, qw - 60.0);
                fill_rr(&mut pm, qx + qw - 34.0, qy + 12.0, 22.0, 22.0, 11.0, pill_bg);
                draw_glyph(&mut pm, '\u{E711}', 10.0, fg, qx + qw - 23.0, qy + 23.0);
                spots.push((ID_QL_CLOSE, qx + qw - 38.0, qy + 8.0, 30.0, 30.0));
                if is_image_ext(&it.ext) {
                    if let Some(img) = gfx::image_file(&it.path.to_string_lossy(), 512) {
                        let tw = img.width() as f32 / s;
                        let th_px = img.height() as f32 / s;
                        let sc = ((qw - 36.0) / tw.max(1.0)).min((qh - 70.0) / th_px.max(1.0)).min(1.0);
                        let dx = (ox + qx + (qw - tw * sc) / 2.0) * s;
                        let dy = (oy + qy + 48.0 + (qh - 66.0 - th_px * sc) / 2.0) * s;
                        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..Default::default() };
                        pm.draw_pixmap(0, 0, img.as_ref(), &paint, Transform::from_scale(sc * s, sc * s).post_translate(dx, dy), None);
                    }
                } else if is_text_ext(&it.ext) {
                    if let Ok(content) = fs::read_to_string(&it.path) {
                        let mut ly = qy + 48.0;
                        for line in content.lines().take(16) {
                            draw_text(&mut pm, line, 11.5, 400, fg, qx + 18.0, ly, qw - 36.0);
                            ly += 18.0;
                        }
                    }
                } else {
                    draw_text(&mut pm, &format!("{}  ·  {}", it.kind, format_size(it.size)), 13.0, 500, muted, qx + 18.0, qy + 64.0, qw - 36.0);
                    draw_text(&mut pm, &format!("Caminho: {}", it.path.to_string_lossy()), 11.5, 400, muted, qx + 18.0, qy + 92.0, qw - 36.0);
                }
            }
        }

        let _ = ID_COL_PARENT;
        st.spots = spots;
        sf.present(st.hwnd, st.x, st.y);
        st.surface = Some(sf);
    });
}

fn hit_at(st: &State, x: f32, y: f32) -> Option<u32> {
    st.spots.iter().rev().find(|(_, sx, sy, sw, sh)| x >= *sx && x <= *sx + *sw && y >= *sy && y <= *sy + *sh).map(|s| s.0)
}

fn handle_click(id: u32, sx: i32, sy: i32) {
    let mut should_close = false;
    STATE.with(|cell| {
        let mut g = cell.borrow_mut();
        let Some(st) = g.as_mut() else { return };
        if st.renaming.is_some() {
            st.commit_rename();
        }
        match id {
            ID_CLOSE => should_close = true,
            ID_MIN => unsafe {
                let _ = ShowWindow(st.hwnd, SW_MINIMIZE);
            },
            ID_MAX => {
                if st.maximized {
                    let (ox, oy, ow, oh) = st.saved_rect;
                    st.x = ox;
                    st.y = oy;
                    st.w = ow;
                    st.h = oh;
                    st.maximized = false;
                } else {
                    st.saved_rect = (st.x, st.y, st.w, st.h);
                    let wa = work_area_at(st.x + 40, st.y + 40);
                    let s = st.dpi as f32;
                    let margin_px = (MARGIN * s).round() as i32;
                    st.x = wa.left - margin_px;
                    st.y = wa.top - margin_px;
                    st.w = ((wa.right - wa.left) as f32 / s).max(760.0);
                    st.h = ((wa.bottom - wa.top) as f32 / s).max(480.0);
                    st.maximized = true;
                }
            }
            ID_BACK if st.hist_pos > 0 => {
                st.hist_pos -= 1;
                let loc = st.history[st.hist_pos].clone();
                st.navigate(loc, false);
            }
            ID_FWD if st.hist_pos + 1 < st.history.len() => {
                st.hist_pos += 1;
                let loc = st.history[st.hist_pos].clone();
                st.navigate(loc, false);
            }
            ID_VIEW_ICONS => st.view = ViewMode::Icons,
            ID_VIEW_LIST => st.view = ViewMode::List,
            ID_VIEW_COLS => st.view = ViewMode::Columns,
            ID_VIEW_GAL => st.view = ViewMode::Gallery,
            ID_COL_SORT_NAME => {
                st.sort_asc = if st.sort == SortBy::Name { !st.sort_asc } else { true };
                st.sort = SortBy::Name;
                st.sort_and_filter();
            }
            ID_COL_SORT_DATE => {
                st.sort_asc = if st.sort == SortBy::Date { !st.sort_asc } else { false };
                st.sort = SortBy::Date;
                st.sort_and_filter();
            }
            ID_COL_SORT_SIZE => {
                st.sort_asc = if st.sort == SortBy::Size { !st.sort_asc } else { false };
                st.sort = SortBy::Size;
                st.sort_and_filter();
            }
            ID_COL_SORT_KIND => {
                st.sort_asc = if st.sort == SortBy::Kind { !st.sort_asc } else { true };
                st.sort = SortBy::Kind;
                st.sort_and_filter();
            }
            ID_SORT => {
                let entries = vec![
                    Entry::item("Nome"),
                    Entry::item("Data de modificação"),
                    Entry::item("Tamanho"),
                    Entry::item("Tipo"),
                    Entry::Sep,
                    Entry::item(if st.sort_asc { "Crescente" } else { "Decrescente" }),
                ];
                if let Some(c) = popup(st.hwnd, &entries, Anchor::Point(sx, sy), st.dpi) {
                    match c {
                        0 => st.sort = SortBy::Name,
                        1 => st.sort = SortBy::Date,
                        2 => st.sort = SortBy::Size,
                        3 => st.sort = SortBy::Kind,
                        5 => st.sort_asc = !st.sort_asc,
                        _ => {}
                    }
                    st.sort_and_filter();
                }
            }
            ID_SHARE => {
                if let Some(it) = st.selected_item() {
                    if !it.is_dir {
                        crate::airdrop::add_shared_file(it.path.to_string_lossy().to_string());
                    }
                }
                crate::airdrop::start();
                crate::airdrop::open_folder();
            }
            ID_TAG_BTN => {
                if let Some(it) = st.selected_item().cloned() {
                    let mut entries: Vec<Entry> = TagColor::ALL.iter().map(|t| Entry::item(t.label_pt())).collect();
                    entries.push(Entry::Sep);
                    entries.push(Entry::item("Remover etiqueta"));
                    if let Some(c) = popup(st.hwnd, &entries, Anchor::Point(sx, sy), st.dpi) {
                        let tag = if c < 5 { Some(TagColor::ALL[c]) } else { None };
                        set_tag(&it.path, tag);
                    }
                }
            }
            ID_MORE => {
                let entries = vec![
                    Entry::item("Nova pasta"),
                    Entry::item("Abrir no Terminal"),
                    Entry::item("Abrir no Explorer"),
                    Entry::Sep,
                    Entry::item(if st.show_hidden { "Ocultar arquivos ocultos" } else { "Mostrar arquivos ocultos" }),
                ];
                if let Some(c) = popup(st.hwnd, &entries, Anchor::Point(sx, sy), st.dpi) {
                    match c {
                        0 => st.new_folder(),
                        1 => {
                            if let Some(d) = st.current_dir() {
                                crate::shell::launch(&format!("wt.exe -d \"{}\"", d.to_string_lossy()));
                            }
                        }
                        2 => {
                            if let Some(d) = st.current_dir() {
                                crate::shell::launch(&format!("explorer.exe \"{}\"", d.to_string_lossy()));
                            }
                        }
                        4 => {
                            st.show_hidden = !st.show_hidden;
                            st.reload();
                        }
                        _ => {}
                    }
                }
            }
            ID_SEARCH_BTN => {
                st.search_open = !st.search_open;
                if !st.search_open {
                    st.query.clear();
                    st.sort_and_filter();
                }
            }
            ID_QL_CLOSE => st.quick_look = None,
            id if (ID_SIDE..ID_SIDE + 50).contains(&id) => {
                let i = (id - ID_SIDE) as usize;
                if let Some(entry) = st.side.get(i) {
                    if entry.is_trash {
                        st.navigate(Location::Trash, true);
                    } else if entry.is_airdrop {
                        crate::airdrop::start();
                        st.navigate(Location::Shared, true);
                    } else if let Some(loc) = entry.loc.clone() {
                        st.navigate(loc, true);
                    }
                }
            }
            id if id >= ID_ITEM => {
                let idx = (id - ID_ITEM) as usize;
                let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16) & 0x8000 != 0 };
                let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16) & 0x8000 != 0 };
                let is_double = !ctrl && !shift && st.last_click.is_some_and(|(prev, at)| prev == idx && at.elapsed().as_millis() < 420);
                if ctrl {
                    if st.is_selected(idx) {
                        st.sel_set.remove(&idx);
                        if st.sel == Some(idx) {
                            st.sel = st.sel_set.iter().next().copied();
                        }
                    } else {
                        if let Some(prev) = st.sel {
                            st.sel_set.insert(prev);
                        }
                        st.sel_set.insert(idx);
                        st.sel = Some(idx);
                    }
                } else if shift {
                    if let Some(anchor) = st.sel {
                        if let (Some(a), Some(b)) = (
                            st.shown.iter().position(|&v| v == anchor),
                            st.shown.iter().position(|&v| v == idx),
                        ) {
                            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                            st.sel_set.clear();
                            for &v in &st.shown[lo..=hi] {
                                st.sel_set.insert(v);
                            }
                        }
                    } else {
                        st.sel_set.clear();
                        st.sel_set.insert(idx);
                    }
                    st.sel = Some(idx);
                } else {
                    st.sel_set.clear();
                    st.sel = Some(idx);
                }
                st.last_click = Some((idx, Instant::now()));
                if is_double {
                    if let Some(it) = st.items.get(idx).cloned() {
                        if it.is_dir {
                            st.navigate(Location::Path(it.path), true);
                        } else {
                            crate::shell::launch(&it.path.to_string_lossy());
                        }
                    }
                }
            }
            _ => {}
        }
    });
    if should_close {
        close_win();
    } else {
        render();
    }
}

fn handle_right_click(id: Option<u32>, sx: i32, sy: i32) {
    STATE.with(|cell| {
        let mut g = cell.borrow_mut();
        let Some(st) = g.as_mut() else { return };
        if let Some(i) = id.filter(|&v| v >= ID_ITEM) {
            let idx = (i - ID_ITEM) as usize;
            if !st.is_selected(idx) {
                st.sel_set.clear();
                st.sel = Some(idx);
            }
            let Some(it) = st.items.get(idx).cloned() else { return };
            if st.loc == Location::Trash {
                let entries = vec![
                    Entry::item("Restaurar"),
                    Entry::item("Visualização Rápida (Espaço)"),
                    Entry::Sep,
                    Entry::item("Excluir permanentemente"),
                    Entry::item("Esvaziar Lixeira"),
                ];
                if let Some(c) = popup(st.hwnd, &entries, Anchor::Point(sx, sy), st.dpi) {
                    match c {
                        0 => {
                            if restore_trash_item(&it) {
                                st.sel = None;
                                st.quick_look = None;
                                st.reload();
                            }
                        }
                        1 => st.quick_look = Some(idx),
                        3 => {
                            delete_trash_item_permanently(&it);
                            st.sel = None;
                            st.quick_look = None;
                            st.reload();
                        }
                        4 => {
                            empty_recycle_bin(st.hwnd);
                            st.sel = None;
                            st.quick_look = None;
                            st.reload();
                        }
                        _ => {}
                    }
                }
                return;
            }
            let sel_files = st.selected_file_paths();
            let airdrop_lbl = if sel_files.len() > 1 {
                format!("Enviar {} arquivos pelo AirDrop", sel_files.len())
            } else {
                "Enviar pelo AirDrop".to_string()
            };
            let entries = vec![
                Entry::item("Abrir"),
                Entry::item("Visualização Rápida (Espaço)"),
                Entry::Sep,
                Entry::item("Renomear"),
                Entry::item("Duplicar"),
                Entry::item(airdrop_lbl),
                Entry::item("Copiar caminho"),
                Entry::Sep,
                Entry::item("Etiqueta: Vermelho"),
                Entry::item("Etiqueta: Laranja"),
                Entry::item("Etiqueta: Verde"),
                Entry::item("Etiqueta: Azul"),
                Entry::item("Remover etiqueta"),
                Entry::Sep,
                Entry::item("Mover para Lixeira"),
            ];
            if let Some(c) = popup(st.hwnd, &entries, Anchor::Point(sx, sy), st.dpi) {
                match c {
                    0 => {
                        if it.is_dir {
                            st.navigate(Location::Path(it.path), true);
                        } else {
                            crate::shell::launch(&it.path.to_string_lossy());
                        }
                    }
                    1 => st.quick_look = Some(idx),
                    3 => st.renaming = Some((idx, it.name.clone())),
                    4 => st.duplicate_selected(),
                    5 => {
                        let paths = if sel_files.is_empty() && !it.is_dir {
                            vec![it.path.clone()]
                        } else {
                            sel_files
                        };
                        crate::airdrop::start();
                        let peers = crate::airdrop::peers();
                        if peers.is_empty() {
                            for p in &paths {
                                crate::airdrop::add_shared_file(p.to_string_lossy().to_string());
                            }
                            crate::airdrop::open_folder();
                        } else {
                            let mut peer_entries: Vec<Entry> = peers
                                .iter()
                                .map(|p| Entry::item(format!("Enviar para {} ({})", p.name, p.ip)))
                                .collect();
                            peer_entries.push(Entry::Sep);
                            peer_entries.push(Entry::item("Abrir pasta compartilhada"));
                            if let Some(pi) = popup(st.hwnd, &peer_entries, Anchor::Point(sx, sy), st.dpi) {
                                if let Some(peer) = peers.get(pi) {
                                    crate::airdrop::send_files_to_peer(peer.id.clone(), paths);
                                } else {
                                    crate::airdrop::open_folder();
                                }
                            }
                        }
                    }
                    6 => {
                        crate::shell::copy_text(&it.path.to_string_lossy());
                    }
                    8 => set_tag(&it.path, Some(TagColor::Red)),
                    9 => set_tag(&it.path, Some(TagColor::Orange)),
                    10 => set_tag(&it.path, Some(TagColor::Green)),
                    11 => set_tag(&it.path, Some(TagColor::Blue)),
                    12 => set_tag(&it.path, None),
                    14 => st.trash_selected(),
                    _ => {}
                }
            }
        } else {
            if st.loc == Location::Trash {
                let entries = vec![Entry::item("Esvaziar Lixeira"), Entry::Sep, Entry::item("Atualizar")];
                if let Some(c) = popup(st.hwnd, &entries, Anchor::Point(sx, sy), st.dpi) {
                    match c {
                        0 => {
                            empty_recycle_bin(st.hwnd);
                            st.sel = None;
                            st.quick_look = None;
                            st.reload();
                        }
                        2 => st.reload(),
                        _ => {}
                    }
                }
                return;
            }
            let entries = vec![
                Entry::item("Nova pasta"),
                Entry::item("Abrir no Terminal"),
                Entry::item("Abrir no Explorer"),
                Entry::Sep,
                Entry::item(if st.show_hidden { "Ocultar arquivos ocultos" } else { "Mostrar arquivos ocultos" }),
                Entry::item("Atualizar"),
            ];
            if let Some(c) = popup(st.hwnd, &entries, Anchor::Point(sx, sy), st.dpi) {
                match c {
                    0 => st.new_folder(),
                    1 => {
                        if let Some(d) = st.current_dir() {
                            crate::shell::launch(&format!("wt.exe -d \"{}\"", d.to_string_lossy()));
                        }
                    }
                    2 => {
                        if let Some(d) = st.current_dir() {
                            crate::shell::launch(&format!("explorer.exe \"{}\"", d.to_string_lossy()));
                        }
                    }
                    4 => {
                        st.show_hidden = !st.show_hidden;
                        st.reload();
                    }
                    5 => st.reload(),
                    _ => {}
                }
            }
        }
    });
    render();
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            let (px, py) = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
            let mut moved = false;
            let mut redraw = false;
            STATE.with(|c| {
                let mut g = c.borrow_mut();
                let Some(st) = g.as_mut() else { return };
                if let Some((sx0, sy0, wx0, wy0)) = st.dragging {
                    let mut pt = windows::Win32::Foundation::POINT::default();
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    let nx = wx0 + (pt.x - sx0);
                    let ny = wy0 + (pt.y - sy0);
                    let min_y = min_top_y(pt.x, pt.y, st.dpi);
                    st.x = nx;
                    st.y = ny.max(min_y);
                    moved = true;
                    return;
                }
                let (x, y) = (px / st.dpi as f32 - MARGIN, py / st.dpi as f32 - MARGIN);
                if let Some((start, _)) = st.marquee {
                    st.marquee = Some((start, (x, y)));
                    let rx0 = start.0.min(x);
                    let ry0 = start.1.min(y);
                    let rx1 = start.0.max(x);
                    let ry1 = start.1.max(y);
                    let mut first = None;
                    st.sel_set.clear();
                    for &(sid, sx, sy, sw, sh) in &st.spots {
                        if sid >= ID_ITEM && sid < ID_COL_PARENT {
                            if sx < rx1 && sx + sw > rx0 && sy < ry1 && sy + sh > ry0 {
                                let idx = (sid - ID_ITEM) as usize;
                                st.sel_set.insert(idx);
                                if first.is_none() {
                                    first = Some(idx);
                                }
                            }
                        }
                    }
                    st.sel = first;
                    redraw = true;
                    return;
                }
                let h = hit_at(st, x, y);
                if h != st.hover {
                    st.hover = h;
                    redraw = true;
                }
            });
            if moved {
                STATE.with(|c| {
                    if let Some(st) = c.borrow().as_ref() {
                        unsafe {
                            let _ = SetWindowPos(st.hwnd, HWND::default(), st.x, st.y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                    }
                });
            } else if redraw {
                render();
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let (px, py) = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
            let mut hit = None;
            let mut start_drag = false;
            STATE.with(|c| {
                let mut g = c.borrow_mut();
                let Some(st) = g.as_mut() else { return };
                let (x, y) = (px / st.dpi as f32 - MARGIN, py / st.dpi as f32 - MARGIN);
                let h = hit_at(st, x, y);
                if h == Some(ID_DRAG_BAR) {
                    let mut pt = windows::Win32::Foundation::POINT::default();
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    st.dragging = Some((pt.x, pt.y, st.x, st.y));
                    unsafe { SetCapture(hwnd) };
                    start_drag = true;
                } else if h.is_none() && x > SIDE_W && y > TOP_H && y < st.h - FOOT_H {
                    st.sel = None;
                    st.sel_set.clear();
                    st.marquee = Some(((x, y), (x, y)));
                    unsafe { SetCapture(hwnd) };
                    start_drag = true;
                    hit = None;
                } else {
                    hit = h;
                }
            });
            if !start_drag {
                let mut pt = windows::Win32::Foundation::POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                if let Some(id) = hit {
                    handle_click(id, pt.x, pt.y);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let mut redraw = false;
            STATE.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    if st.dragging.take().is_some() {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                    }
                    if st.marquee.take().is_some() {
                        unsafe {
                            let _ = ReleaseCapture();
                        }
                        redraw = true;
                    }
                }
            });
            if redraw {
                render();
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let (px, py) = ((lp.0 & 0xFFFF) as i16 as f32, ((lp.0 >> 16) & 0xFFFF) as i16 as f32);
            let id = STATE.with(|c| {
                let g = c.borrow();
                let st = g.as_ref()?;
                let (x, y) = (px / st.dpi as f32 - MARGIN, py / st.dpi as f32 - MARGIN);
                hit_at(st, x, y)
            });
            let mut pt = windows::Win32::Foundation::POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            handle_right_click(id, pt.x, pt.y);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as f32;
            STATE.with(|c| {
                if let Some(st) = c.borrow_mut().as_mut() {
                    st.scroll = (st.scroll - delta * 0.45).max(0.0);
                }
            });
            render();
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wp.0 as u32) {
                STATE.with(|c| {
                    let mut g = c.borrow_mut();
                    let Some(st) = g.as_mut() else { return };
                    if let Some((_, ref mut buf)) = st.renaming {
                        if ch == '\r' {
                            st.commit_rename();
                        } else if ch == '\u{8}' {
                            buf.pop();
                        } else if !ch.is_control() {
                            buf.push(ch);
                        }
                    } else if st.search_open {
                        if ch == '\u{8}' {
                            st.query.pop();
                            st.sort_and_filter();
                        } else if !ch.is_control() {
                            st.query.push(ch);
                            st.sort_and_filter();
                        }
                    } else if ch == ' ' {
                        st.quick_look = if st.quick_look.is_some() { None } else { st.sel };
                    }
                });
                render();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wp.0 as u32;
            let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
            let alt = unsafe { GetKeyState(VK_MENU.0 as i32) < 0 };
            let mut close = false;
            STATE.with(|c| {
                let mut g = c.borrow_mut();
                let Some(st) = g.as_mut() else { return };
                match vk {
                    0x1B => {
                        if st.quick_look.is_some() {
                            st.quick_look = None;
                        } else if st.renaming.is_some() {
                            st.renaming = None;
                        } else if st.search_open {
                            st.search_open = false;
                            st.query.clear();
                            st.sort_and_filter();
                        } else {
                            close = true;
                        }
                    }
                    0x71 => {
                        // F2: rename
                        if let Some(idx) = st.sel {
                            if let Some(it) = st.items.get(idx) {
                                st.renaming = Some((idx, it.name.clone()));
                            }
                        }
                    }
                    0x2E if st.renaming.is_none() && !st.search_open => st.trash_selected(),
                    0x08 if st.renaming.is_none() && !st.search_open && st.hist_pos > 0 => {
                        st.hist_pos -= 1;
                        let loc = st.history[st.hist_pos].clone();
                        st.navigate(loc, false);
                    }
                    0x25 if alt && st.hist_pos > 0 => {
                        st.hist_pos -= 1;
                        let loc = st.history[st.hist_pos].clone();
                        st.navigate(loc, false);
                    }
                    0x27 if alt && st.hist_pos + 1 < st.history.len() => {
                        st.hist_pos += 1;
                        let loc = st.history[st.hist_pos].clone();
                        st.navigate(loc, false);
                    }
                    0x0D if st.renaming.is_none() => {
                        if let Some(it) = st.selected_item().cloned() {
                            if it.is_dir {
                                st.navigate(Location::Path(it.path), true);
                            } else {
                                crate::shell::launch(&it.path.to_string_lossy());
                            }
                        }
                    }
                    0x46 if ctrl => st.search_open = true,
                    0x4E if ctrl && shift => st.new_folder(),
                    0x31 if ctrl => st.view = ViewMode::Icons,
                    0x32 if ctrl => st.view = ViewMode::List,
                    0x33 if ctrl => st.view = ViewMode::Columns,
                    0x34 if ctrl => st.view = ViewMode::Gallery,
                    _ => {}
                }
            });
            if close {
                close_win();
            } else {
                render();
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wp.0 & 0xFFFF) != 0 {
                crate::push(crate::Ev::Foreground(hwnd.0 as isize));
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}
