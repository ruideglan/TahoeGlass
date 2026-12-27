use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedApp {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub icon_color: Option<String>,
    #[serde(default)]
    pub badge_text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlassConfig {
    pub theme: ThemeMode,
    /// Opacidade do vidro (0.15 a 0.95)
    pub opacity: f32,
    /// Raio dos cantos da Dock e do painel Applications
    pub corner_radius: i32,
    /// Cor de destaque em hex (#RRGGBB)
    pub accent_hex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopBarConfig {
    pub enabled: bool,
    pub height: i32,
    pub show_app_menus: bool,
    pub show_battery: bool,
    pub show_clock: bool,
    pub show_input_badge: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DockConfig {
    pub enabled: bool,
    pub icon_size: i32,
    pub max_magnification: f32,
    pub spacing: i32,
    pub margin_bottom: i32,
    pub hide_windows_taskbar: bool,
    pub show_downloads: bool,
    pub show_trash: bool,
    pub pinned: Vec<PinnedApp>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LauncherConfig {
    pub columns: usize,
    pub width: i32,
    pub height: i32,
    pub hotkey_alt_space: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TahoeConfig {
    pub glass: GlassConfig,
    pub top_bar: TopBarConfig,
    pub dock: DockConfig,
    pub launcher: LauncherConfig,
}

impl Default for TahoeConfig {
    fn default() -> Self {
        Self {
            glass: GlassConfig {
                theme: ThemeMode::Light,
                opacity: 0.72,
                corner_radius: 22,
                accent_hex: "#0A84FF".to_string(),
            },
            top_bar: TopBarConfig {
                enabled: true,
                height: 30,
                show_app_menus: true,
                show_battery: true,
                show_clock: true,
                show_input_badge: true,
            },
            dock: DockConfig {
                enabled: true,
                icon_size: 48,
                max_magnification: 1.48,
                spacing: 10,
                margin_bottom: 12,
                hide_windows_taskbar: false,
                show_downloads: true,
                show_trash: true,
                pinned: vec![
                    PinnedApp {
                        name: "Explorador".into(),
                        path: "explorer.exe".into(),
                        args: String::new(),
                        icon_color: Some("#38A3F1".into()),
                        badge_text: Some("Ex".into()),
                    },
                    PinnedApp {
                        name: "Applications".into(),
                        path: ":launcher".into(),
                        args: String::new(),
                        icon_color: Some("#5E5CE6".into()),
                        badge_text: Some("Ap".into()),
                    },
                    PinnedApp {
                        name: "Navegador".into(),
                        path: "msedge.exe".into(),
                        args: String::new(),
                        icon_color: Some("#0A84FF".into()),
                        badge_text: Some("Br".into()),
                    },
                    PinnedApp {
                        name: "Notas".into(),
                        path: "notepad.exe".into(),
                        args: String::new(),
                        icon_color: Some("#FFD60A".into()),
                        badge_text: Some("Nt".into()),
                    },
                    PinnedApp {
                        name: "Terminal".into(),
                        path: "wt.exe".into(),
                        args: String::new(),
                        icon_color: Some("#1C1C1E".into()),
                        badge_text: Some(">_".into()),
                    },
                    PinnedApp {
                        name: "Configurações".into(),
                        path: "ms-settings:".into(),
                        args: String::new(),
                        icon_color: Some("#8E8E93".into()),
                        badge_text: Some("Cf".into()),
                    },
                ],
            },
            launcher: LauncherConfig {
                columns: 7,
                width: 820,
                height: 520,
                hotkey_alt_space: true,
            },
        }
    }
}

impl TahoeConfig {
    pub fn config_path() -> PathBuf {
        let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join("TahoeGlass").join("config.toml")
    }

    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(parsed) = toml::from_str::<TahoeConfig>(&content) {
                return parsed;
            }
        }
        let default = Self::default();
        let _ = default.save();
        default
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let raw = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&path, raw).map_err(|e| e.to_string())
    }
}
