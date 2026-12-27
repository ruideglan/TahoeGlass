use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppCategory {
    All,
    Social,
    Creativity,
    Productivity,
    Utilities,
    Other,
}

impl AppCategory {
    pub fn label(self) -> &'static str {
        match self {
            AppCategory::All => "Todos",
            AppCategory::Social => "Social",
            AppCategory::Creativity => "Criatividade",
            AppCategory::Productivity => "Produtividade",
            AppCategory::Utilities => "Utilitários",
            AppCategory::Other => "Outros",
        }
    }

    pub const TABS: [AppCategory; 6] = [
        AppCategory::All,
        AppCategory::Social,
        AppCategory::Creativity,
        AppCategory::Productivity,
        AppCategory::Utilities,
        AppCategory::Other,
    ];
}

#[derive(Debug, Clone)]
pub struct AppEntry {
    pub name: String,
    pub path: String,
    pub category: AppCategory,
}

pub fn discover_apps() -> Vec<AppEntry> {
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for dir in start_menu_dirs() {
        walk_shortcuts(&dir, &mut entries, &mut seen);
    }

    // Garante apps nativos essenciais do Windows mesmo se não houver .lnk
    let builtins = [
        ("Explorador de Arquivos", "explorer.exe"),
        ("Bloco de Notas", "notepad.exe"),
        ("Calculadora", "calc.exe"),
        ("Paint", "mspaint.exe"),
        ("Terminal", "wt.exe"),
        ("Configurações", "ms-settings:"),
        ("Gerenciador de Tarefas", "taskmgr.exe"),
        ("Ferramenta de Captura", "snippingtool.exe"),
    ];
    for (name, path) in builtins {
        let key = name.to_lowercase();
        if seen.insert(key) {
            entries.push(AppEntry {
                name: name.to_string(),
                path: path.to_string(),
                category: classify_app(name),
            });
        }
    }

    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    entries
}

fn start_menu_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(pd) = std::env::var("ProgramData") {
        out.push(PathBuf::from(pd).join("Microsoft/Windows/Start Menu/Programs"));
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        out.push(PathBuf::from(ad).join("Microsoft/Windows/Start Menu/Programs"));
    }
    out
}

fn walk_shortcuts(
    dir: &Path,
    out: &mut Vec<AppEntry>,
    seen: &mut std::collections::HashSet<String>,
) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_shortcuts(&path, out, seen);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext != "lnk" && ext != "url" {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = stem.to_lowercase();
        if lower.contains("uninstall")
            || lower.contains("desinstalar")
            || lower.contains("readme")
            || lower.contains("manual")
            || lower.contains("help")
            || lower.contains("ajuda")
        {
            continue;
        }
        if seen.insert(lower) {
            out.push(AppEntry {
                name: stem.to_string(),
                path: path.to_string_lossy().to_string(),
                category: classify_app(stem),
            });
        }
    }
}

pub fn classify_app(name: &str) -> AppCategory {
    let n = name.to_lowercase();
    if [
        "discord", "whatsapp", "telegram", "slack", "teams", "zoom", "mail", "outlook", "edge",
        "chrome", "firefox", "brave", "opera", "spotify", "instagram", "skype",
    ]
    .iter()
    .any(|k| n.contains(k))
    {
        AppCategory::Social
    } else if [
        "photoshop", "illustrator", "figma", "blender", "gimp", "paint", "canva", "premiere",
        "obs", "capcut", "davinci", "audacity", "music", "video", "media", "photo", "foto",
        "captura", "snipping",
    ]
    .iter()
    .any(|k| n.contains(k))
    {
        AppCategory::Creativity
    } else if [
        "word", "excel", "powerpoint", "notion", "obsidian", "code", "studio", "cursor", "git",
        "office", "pdf", "notas", "notepad", "calc", "calendar", "calend", "finance", "banco",
        "docs", "sheets", "trello",
    ]
    .iter()
    .any(|k| n.contains(k))
    {
        AppCategory::Productivity
    } else if [
        "terminal", "powershell", "cmd", "config", "settings", "task", "gerenciador", "control",
        "painel", "explorador", "explorer", "7-zip", "winrar", "zip", "driver", "defender",
        "system", "sistema", "backup", "disk", "disco", "regedit",
    ]
    .iter()
    .any(|k| n.contains(k))
    {
        AppCategory::Utilities
    } else {
        AppCategory::Other
    }
}

pub fn downloads_dir() -> String {
    dirs::download_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "shell:Downloads".to_string())
}

#[cfg(windows)]
pub fn launch_target(target: &str, args: &str) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let verb: Vec<u16> = "open\0".encode_utf16().collect();
    let file: Vec<u16> = format!("{target}\0").encode_utf16().collect();
    let params: Vec<u16> = format!("{args}\0").encode_utf16().collect();
    let p_params = if args.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(params.as_ptr())
    };
    unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            p_params,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(not(windows))]
pub fn launch_target(_target: &str, _args: &str) {}

#[cfg(windows)]
pub fn recycle_bin_count() -> i64 {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    let ok = unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) };
    if ok.is_ok() {
        info.i64NumItems
    } else {
        0
    }
}

#[cfg(not(windows))]
pub fn recycle_bin_count() -> i64 {
    0
}

#[cfg(windows)]
pub fn open_recycle_bin() {
    launch_target("explorer.exe", "shell:RecycleBinFolder");
}

#[cfg(not(windows))]
pub fn open_recycle_bin() {}
