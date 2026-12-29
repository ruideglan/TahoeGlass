//! MacDock Settings: every setting in one floating window, applied as it changes.
//!
//! The window keeps its own copy of the config for drawing and sends each change to the app as
//! `Ev::Settings`; the app writes it into the dock's config (the one that gets saved) and redoes what
//! depends on it. Menu bar, desktop widgets, the Alt+Tab switcher and the Claude login option are set up at
//! start, so changing them lights up "Restart MacDock". Close / minimize / full screen are macOS traffic
//! lights; the title row drags the window.

use crate::config::{self, Config};
use crate::flyout::{white, Cmd, Content, Ui, ACCENT};
use crate::i18n::{t, LANGUAGES};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{AppendMenuW, CreatePopupMenu, DestroyMenu, SetMenuInfo, TrackPopupMenu, MENUINFO, MIM_MAXHEIGHT, TPM_BOTTOMALIGN, MF_CHECKED, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD};
use crate::{push, Ev};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    IconSize,
    Magnify,
    AutoHide,
    Recents,
    WindowFan,
    Downloads,
    Batteries,
    Tiles,
    Badges,
    HideTaskbar,
    MenuBar,
    MenuBarAllMonitors,
    Widgets,
    Switcher,
    ThisScreen,
    PerWindow,
    WinSpotlight,
    /// Alt+Space opens Spotlight (main.rs registers the hotkey)
    SpotlightHotkey,
    BatteryPct,
    SecondaryDocks,
    AiUsage,
    ClaudeOAuth,
    TrayIcons,
    Genie,
    GenieMs,
    MagnifySpeed,
    HideDelay,
    HideSpeed,
    ReduceMotion,
    LiveGlass,
    LaunchBounce,
    BounceUntilOpened,
    /// index into config::TINTS
    DockTint,
    /// index into config::TINT_COLORS
    DockTintColor,
    DockTintStrength,
    /// the gap between the dock and the screen edge it sits on, in DIPs
    DockGap,
    /// 0 left, 1 bottom, 2 right
    DockPosition,
    /// 0 auto, 1 English, 2 Indonesian, 3 Simplified Chinese
    Language,
    InterfaceFont,
    /// 0 the Apps window, 1 the classic full-screen Launchpad
    LaunchpadStyle,
    /// 0 auto (December), 1 on, 2 off
    Seasonal,
    Snow,
    /// the menu bar goes solid while a maximized window is under it
    MenuBarSolid,
    FullscreenReveal,
    /// 0 the fan of cards, 1 the picker (live previews)
    WindowPreview,
    WindowDots,
    ClickCycles,
    MenuBarFullscreen,
    /// Alt+` cycles through an app's windows while the switcher is on
    AltBacktick,
    /// index into config::APPEARANCES (0 auto, 1 light, 2 dark)
    Appearance,
    /// Control Center scale slider (0.85..=1.25)
    ControlCenterScale,
    /// Show Task Manager in the Finder/desktop menu bar
    MenuTaskMgr,
    /// Show the audio Dynamic Island pill in the menu bar ("media", "always", "never")
    DynamicIsland,
    /// Menu bar clock format preset
    MenuClockFormat,
    /// Menu bar section placement (0 left, 1 center, 2 right)
    MenuPosLogo,
    MenuPosApp,
    MenuPosMenus,
    MenuPosStatus,
    MenuPosClock,
    MenuPosIsland,
    /// Optional live Dock clock style
    DockClock,
    /// Show day/date text on the live Dock clock
    DockClockShowText,
    /// Optional quick-action tiles in the Dock
    DockNotes,
    DockTasks,
    DockTaskMgr,
    DockCalc,
    DockTerminal,
    DockSnip,
}

pub enum Change {
    /// a switch (value 0/1), a slider value or a choice; `done` is false while a slider is still being dragged
    Set(Key, f64, bool),
    ResetAnimations,
    /// every setting in this window back to its default (pinned apps, icons and widget layout stay)
    ResetAll,
    Restart,
    OpenConfig,
    Open,
    /// the Edit Widgets window, with this tile picked (usize::MAX: none)
    EditWidgets(usize),
    /// Persist and hot-reload custom keyboard shortcut remaps.
    SyncRemaps(Vec<config::KeyRemap>),
    /// Persist and immediately redraw Menu Bar status icons order.
    SyncStatusOrder(Vec<String>),
    /// Persist and immediately reload pinned Dock apps.
    SyncPinned(Vec<String>),
}

const STYLES: [&str; 2] = ["apps", "classic"];
const STYLE_NAMES: [&str; 2] = ["Apps window", "Full screen"];
const SEASONS: [&str; 7] = ["auto", "christmas", "newyear", "easter", "cats", "robots", "off"];
const SEASON_NAMES: [&str; 7] = ["Auto", "Natal", "Ano Novo", "Páscoa", "Gatos", "Robôs", "Off"];
const ISLAND_MODES: [&str; 3] = ["media", "always", "never"];
const ISLAND_NAMES: [&str; 3] = ["Com mídia", "Sempre", "Nunca"];
const CLOCK_FMT_NAMES: [&str; 6] = [
    "seg, 28 dez 15:06",
    "seg 15:06",
    "28/12 15:06",
    "15:06",
    "15:06:41",
    "seg, 28 dez 15:06:41",
];
const PREVIEWS: [&str; 2] = ["fan", "picker"];
const PREVIEW_NAMES: [&str; 2] = ["Fan", "Previews"];
const POS_NAMES: [&str; 3] = ["Left", "Bottom", "Right"];
/// the choice rows, in the order their option ids are numbered (ID_CHOICE + 10 * row + option)
const CHOICES: [Key; 14] = [
    Key::LaunchpadStyle, Key::Seasonal, Key::DockTint, Key::DockTintColor, Key::WindowPreview, Key::Appearance,
    Key::MenuPosLogo, Key::MenuPosApp, Key::MenuPosMenus, Key::MenuPosStatus, Key::MenuPosClock, Key::MenuPosIsland,
    Key::DockClock, Key::DynamicIsland,
];
const DOCK_CLOCK_NAMES: [&str; 6] = ["Off", "Analog", "Minimal", "hh:mm", "Flip", "Neon"];
const BAR_SIDE_NAMES: [&str; 3] = ["Left", "Center", "Right"];
const APPEARANCE_NAMES: [&str; 3] = ["Auto", "Light", "Dark"];
const TINT_NAMES: [&str; 5] = ["None", "Auto", "Dark", "Light", "Colour"];
const TINT_COLOR_NAMES: [&str; 6] = ["Blue", "Purple", "Pink", "Orange", "Green", "Custom…"];
/// Tint colour option that opens the Windows colour picker (any colour)
const TINT_CUSTOM: usize = 5;
/// A picked colour travels as a value: CUSTOM_RGB + 0xRRGGBB
const CUSTOM_RGB: f64 = 1000.0;

/// Write a change into a config. Returns false if nothing changed.
pub fn apply(c: &mut Config, k: Key, v: f64) -> bool {
    let on = v >= 0.5;
    let before = (c.icon_size, c.magnify, c.genie_ms, c.magnify_speed, c.hide_delay_ms, c.hide_speed, c.dock_gap);
    let flag = match k {
        Key::IconSize => {
            c.icon_size = v.round().clamp(config::ICON_SIZE.0, config::ICON_SIZE.1);
            None
        }
        Key::Magnify => {
            c.magnify = ((v * 20.0).round() / 20.0).clamp(config::MAGNIFY.0, config::MAGNIFY.1);
            None
        }
        Key::GenieMs => {
            c.genie_ms = ((v / 10.0).round() * 10.0).clamp(config::GENIE_MS.0, config::GENIE_MS.1);
            None
        }
        Key::MagnifySpeed => {
            c.magnify_speed = ((v * 20.0).round() / 20.0).clamp(config::SPEED.0, config::SPEED.1);
            None
        }
        Key::HideDelay => {
            c.hide_delay_ms = ((v / 10.0).round() * 10.0).clamp(config::HIDE_DELAY_MS.0, config::HIDE_DELAY_MS.1);
            None
        }
        Key::HideSpeed => {
            c.hide_speed = ((v * 20.0).round() / 20.0).clamp(config::SPEED.0, config::SPEED.1);
            None
        }
        Key::InterfaceFont => {
            let fonts = crate::gfx::interface_fonts();
            let face = &fonts[(v.round() as usize).min(fonts.len() - 1)];
            let changed = &c.interface_font != face;
            c.interface_font.clone_from(face);
            return changed;
        }
        Key::Language => {
            let l = LANGUAGES[(v.round() as usize).min(LANGUAGES.len() - 1)].0;
            let changed = c.language != l;
            c.language = l.into();
            return changed;
        }
        Key::LaunchpadStyle => {
            let l = STYLES[(v.round() as usize).min(STYLES.len() - 1)];
            let changed = c.launchpad_style != l;
            c.launchpad_style = l.into();
            return changed;
        }
        Key::Seasonal => {
            let s = SEASONS[(v.round() as usize).min(SEASONS.len() - 1)];
            let changed = c.seasonal != s;
            c.seasonal = s.into();
            return changed;
        }
        Key::WindowPreview => {
            let p = PREVIEWS[(v.round() as usize).min(PREVIEWS.len() - 1)];
            let changed = c.window_preview != p;
            c.window_preview = p.into();
            return changed;
        }
        Key::DockPosition => {
            let p = config::POSITIONS[(v.round() as usize).min(config::POSITIONS.len() - 1)];
            let changed = c.dock_position != p;
            c.dock_position = p.into();
            return changed;
        }
        Key::FullscreenReveal => Some(&mut c.fullscreen_reveal),
        Key::WindowDots => Some(&mut c.window_dots),
        Key::ClickCycles => Some(&mut c.click_cycles),
        Key::MenuBarFullscreen => Some(&mut c.menu_bar_fullscreen),
        Key::DockTint => {
            let s = config::TINTS[(v.round() as usize).min(config::TINTS.len() - 1)];
            let changed = c.dock_tint != s;
            c.dock_tint = s.into();
            return changed;
        }
        Key::DockTintColor => {
            let s = if v >= CUSTOM_RGB {
                format!("#{:06X}", (v - CUSTOM_RGB).round() as u32 & 0xFF_FFFF)
            } else if (v.round() as usize) < config::TINT_COLORS.len() {
                config::TINT_COLORS[v.round() as usize].0.to_string()
            } else {
                return false; // "Custom…" itself: the picker sends the colour
            };
            let changed = c.dock_tint_color != s || c.dock_tint != "color";
            c.dock_tint_color = s;
            c.dock_tint = "color".into(); // picking a colour is asking for it
            return changed;
        }
        Key::DockGap => {
            c.dock_gap = v.round().clamp(config::DOCK_GAP.0, config::DOCK_GAP.1);
            None
        }
        Key::DockTintStrength => {
            let s = ((v * 20.0).round() / 20.0).clamp(0.0, 1.0);
            let changed = c.dock_tint_strength != s;
            c.dock_tint_strength = s;
            return changed;
        }
        Key::Appearance => {
            let s = config::APPEARANCES[(v.round() as usize).min(config::APPEARANCES.len() - 1)];
            let changed = c.appearance != s;
            c.appearance = s.into();
            return changed;
        }
        Key::ControlCenterScale => {
            let s = ((v * 20.0).round() / 20.0).clamp(config::CC_SCALE.0, config::CC_SCALE.1);
            let changed = (c.cc_scale - s).abs() > f64::EPSILON;
            c.cc_scale = s;
            return changed;
        }
        Key::MenuTaskMgr => Some(&mut c.menu_task_mgr),
        Key::DynamicIsland => {
            let s = ISLAND_MODES[(v.round() as usize).min(ISLAND_MODES.len() - 1)];
            let changed = c.dynamic_island_mode != s;
            c.dynamic_island_mode = s.into();
            c.dynamic_island = s != "never";
            return changed;
        }
        Key::MenuClockFormat => {
            let s = config::CLOCK_FORMATS[(v.round() as usize).min(config::CLOCK_FORMATS.len() - 1)];
            let changed = c.menu_clock_format != s;
            c.menu_clock_format = s.into();
            return changed;
        }
        Key::DockClockShowText => Some(&mut c.dock_clock_show_text),
        Key::MenuPosLogo => {
            let s = config::BAR_SIDES[(v.round() as usize).min(config::BAR_SIDES.len() - 1)];
            let changed = c.menu_pos_logo != s;
            c.menu_pos_logo = s.into();
            return changed;
        }
        Key::MenuPosApp => {
            let s = config::BAR_SIDES[(v.round() as usize).min(config::BAR_SIDES.len() - 1)];
            let changed = c.menu_pos_app != s;
            c.menu_pos_app = s.into();
            return changed;
        }
        Key::MenuPosMenus => {
            let s = config::BAR_SIDES[(v.round() as usize).min(config::BAR_SIDES.len() - 1)];
            let changed = c.menu_pos_menus != s;
            c.menu_pos_menus = s.into();
            return changed;
        }
        Key::MenuPosStatus => {
            let s = config::BAR_SIDES[(v.round() as usize).min(config::BAR_SIDES.len() - 1)];
            let changed = c.menu_pos_status != s;
            c.menu_pos_status = s.into();
            return changed;
        }
        Key::MenuPosClock => {
            let s = config::BAR_SIDES[(v.round() as usize).min(config::BAR_SIDES.len() - 1)];
            let changed = c.menu_pos_clock != s;
            c.menu_pos_clock = s.into();
            return changed;
        }
        Key::MenuPosIsland => {
            let s = config::BAR_SIDES[(v.round() as usize).min(config::BAR_SIDES.len() - 1)];
            let changed = c.menu_pos_island != s;
            c.menu_pos_island = s.into();
            return changed;
        }
        Key::DockClock => {
            let s = config::DOCK_CLOCKS[(v.round() as usize).min(config::DOCK_CLOCKS.len() - 1)];
            let changed = c.dock_clock != s;
            c.dock_clock = s.into();
            return changed;
        }
        Key::DockNotes => Some(&mut c.dock_notes),
        Key::DockTasks => Some(&mut c.dock_tasks),
        Key::DockTaskMgr => Some(&mut c.dock_taskmgr),
        Key::DockCalc => Some(&mut c.dock_calc),
        Key::DockTerminal => Some(&mut c.dock_terminal),
        Key::DockSnip => Some(&mut c.dock_snip),
        Key::Snow => Some(&mut c.snow),
        Key::AutoHide => Some(&mut c.auto_hide),
        Key::Recents => Some(&mut c.show_recents),
        Key::WindowFan => Some(&mut c.window_fan),
        Key::Downloads => Some(&mut c.downloads_stack),
        Key::Batteries => Some(&mut c.dock_batteries),
        Key::Tiles => Some(&mut c.icon_tiles),
        Key::Badges => Some(&mut c.badges),
        Key::HideTaskbar => Some(&mut c.hide_taskbar),
        Key::MenuBar => Some(&mut c.menu_bar),
        Key::MenuBarAllMonitors => Some(&mut c.menu_bar_all_monitors),
        Key::Widgets => Some(&mut c.desktop_widgets),
        Key::Switcher => Some(&mut c.app_switcher),
        Key::ThisScreen => Some(&mut c.switcher_this_screen),
        Key::PerWindow => Some(&mut c.switcher_per_window),
        Key::AltBacktick => Some(&mut c.alt_backtick),
        Key::WinSpotlight => Some(&mut c.win_spotlight),
        Key::SpotlightHotkey => Some(&mut c.spotlight_hotkey),
        Key::BatteryPct => Some(&mut c.battery_percent),
        Key::SecondaryDocks => Some(&mut c.secondary_docks),
        Key::AiUsage => Some(&mut c.ai_usage),
        Key::ClaudeOAuth => Some(&mut c.claude_usage_oauth),
        Key::TrayIcons => Some(&mut c.tray_icons),
        Key::MenuBarSolid => Some(&mut c.menu_bar_solid),
        Key::Genie => Some(&mut c.genie),
        Key::ReduceMotion => Some(&mut c.reduce_motion),
        Key::LiveGlass => Some(&mut c.live_glass),
        Key::LaunchBounce => Some(&mut c.launch_bounce),
        Key::BounceUntilOpened => Some(&mut c.attention_repeat),
    };
    match flag {
        Some(f) => {
            let changed = *f != on;
            *f = on;
            changed
        }
        None => before != (c.icon_size, c.magnify, c.genie_ms, c.magnify_speed, c.hide_delay_ms, c.hide_speed, c.dock_gap),
    }
}

pub fn reset_animations(c: &mut Config) {
    let d = Config::default();
    c.genie_ms = d.genie_ms;
    c.magnify_speed = d.magnify_speed;
    c.hide_delay_ms = d.hide_delay_ms;
    c.hide_speed = d.hide_speed;
    c.reduce_motion = d.reduce_motion;
    c.launch_bounce = d.launch_bounce;
    c.attention_repeat = d.attention_repeat;
}

/// The settings in this window whose value differs from the default, with the default value.
pub fn defaults_differing(c: &Config) -> Vec<(Key, f64)> {
    let d = Config::default();
    ALL.iter().filter_map(|&k| {
        let v = value_of(&d, k);
        (value_of(c, k) != v).then_some((k, v))
    }).collect()
}

/// Set up once at start: a change only takes effect after a restart.
fn needs_restart(k: Key) -> bool {
    matches!(k, Key::MenuBar | Key::Widgets | Key::Switcher | Key::ClaudeOAuth)
}

/// The restart-only settings, in the order `Settings::started` keeps them.
fn restart_state(c: &Config) -> [bool; 4] {
    [c.menu_bar, c.desktop_widgets, c.app_switcher, c.claude_usage_oauth]
}

enum Row {
    Dropdown(Key),
    /// label on the left, a popup menu of these options on the right
    Menu(Key, &'static str, &'static [&'static str]),
    Switch(Key, &'static str),
    Slider(Key, &'static str, f64, f64),
    /// a segmented control: one of these options
    Choice(Key, &'static str, &'static [&'static str]),
    /// grey explanation under the rows above
    Note(&'static str),
    /// colour dots for a choice, the last one opening the colour picker
    Swatches(Key, &'static str),
}

const ID_RESTART: u32 = 100;
const ID_CONFIG: u32 = 101;
const ID_RESET: u32 = 102;
const ID_RESET_ALL: u32 = 103;
const ID_WIDGETS: u32 = 104;
const ID_CLOSE: u32 = 110;
const ID_MIN: u32 = 111;
const ID_ZOOM: u32 = 112;
const ID_CHOICE: u32 = 200; // 200 + option index
const ID_LANGUAGE: u32 = 113;
const ID_FONT: u32 = 114;
const ID_DOCK_POS: u32 = 115;
const ID_SEARCH: u32 = 116;
const ID_SEARCH_CLEAR: u32 = 117;
const ID_BACK: u32 = 118;
const ID_FWD: u32 = 119;
const ID_EXPORT: u32 = 135;
const ID_IMPORT: u32 = 136;
const ID_CLOCK_FMT: u32 = 137;
const ID_SEASONAL: u32 = 138;
const ID_STATUS_ITEM: u32 = 400; // 400..420: drag/reorder status icons in Layout do Menu
const ID_DOCK_CLOCK_TILE: u32 = 440; // 440..446: visual preview thumbnails for Dock clock
const ID_WALLPAPER_TILE: u32 = 450; // 450..454: GoldenGate 27 bundled wallpapers (2 light, 2 dark)
const ID_WIZ_PREV: u32 = 910;
const ID_WIZ_SKIP: u32 = 911;
const ID_WIZ_NEXT: u32 = 912;
const ID_REMAP_ADD: u32 = 500;
const ID_REMAP_PRESET_FINDER: u32 = 501;
const ID_REMAP_TOGGLE: u32 = 520; // 520..552
const ID_REMAP_CAPTURE: u32 = 560; // 560..592
const ID_REMAP_ACTION: u32 = 600; // 600..632
const ID_REMAP_DEL: u32 = 640; // 640..672
const ID_REMAP_TARGET: u32 = 680; // 680..712
const ID_REMAP_BROWSE: u32 = 720; // 720..752
const ID_PIN_OPEN: u32 = 760;
const ID_PIN_CLOSE: u32 = 761;
const ID_PIN_GRID: u32 = 762;
const ID_PIN_LIST: u32 = 763;
const ID_PIN_SEARCH: u32 = 764;
const ID_PIN_SEARCH_CLEAR: u32 = 765;
const ID_PIN_APP: u32 = 1000; // 1000..1200: installed programs picker (grid/list) to pin on Dock

/// Exact 1:1 square visible panel: W - 2*MARGIN = 620, TITLE_H + 14 + PANE_H + 28 = 620.
const W: f32 = 646.0;
const COL_GAP: f32 = 20.0;
const SWITCH_H: f32 = 34.0;
const SLIDER_H: f32 = 50.0;
const CHOICE_H: f32 = 40.0;
const GROUP_R: f32 = 12.0;
const INSET: f32 = 14.0;
/// the title row, which drags the window
const TITLE_H: f32 = 30.0;

/// 10 focused macOS-style sidebar menus (indices match `pane_groups` and `self.pane`): (title, vector_icon_id, tile_rgb).
const PANES: [(&str, u8, (u8, u8, u8)); 10] = [
    ("Dock", 0, (16, 16, 20)),
    ("Extras da Dock", 1, (50, 173, 230)),
    ("Appearance", 2, (16, 16, 20)),
    ("Menu Bar", 3, (142, 142, 147)),
    ("Layout do Menu", 4, (142, 142, 147)),
    ("Monitores", 5, (0, 122, 255)),
    ("Desktop", 6, (50, 173, 230)),
    ("Atalhos e Busca", 7, (142, 142, 147)),
    ("Animation", 8, (255, 69, 58)),
    ("General", 9, (142, 142, 147)),
];
/// Visual sidebar ordering matching Config.Esquerda.png.
const SIDEBAR_ORDER: [usize; 10] = [9, 2, 0, 5, 3, 4, 7, 1, 6, 8];
const ID_PANE: u32 = 120; // 120 + page
const SIDE_W: f32 = 190.0;
/// Exact 1:1 square height so visible panel is 620 × 620 DIP (fits cleanly on 1080p@150%).
const PANE_H: f32 = 548.0;

/// Custom vector icons matching the macOS 27 System Settings sidebar screenshot.
fn draw_macos_icon(ui: &mut Ui, id: u8, x: f32, y: f32, sz: f32, (r, g, b): (u8, u8, u8)) {
    let rad = sz * 0.26;
    ui.fill(x, y, sz, sz, rad, (r, g, b, 255));
    let cx = x + sz / 2.0;
    let cy = y + sz / 2.0;
    match id {
        0 => {
            // Desktop & Dock: outlined screen box, thin top menu strip, solid bottom dock strip
            ui.fill(x + 3.0, y + 4.0, sz - 6.0, sz - 8.0, 2.2, white(0xF0));
            ui.fill(x + 4.1, y + 5.1, sz - 8.2, sz - 10.2, 1.3, (r, g, b, 255));
            ui.fill(x + 4.2, y + 5.2, sz - 8.4, 1.5, 0.5, white(0xF0));
            ui.fill(x + 5.2, y + sz - 6.8, sz - 10.4, 1.9, 0.9, white(0xF5));
        }
        1 => {
            // Extras / Wallpaper: delicate 6-petal white flower rosette
            for i in 0..6 {
                let a = i as f32 * std::f32::consts::TAU / 6.0;
                ui.circle(cx + a.cos() * 3.1, cy + a.sin() * 3.1, 2.6, white(0xDC));
            }
            ui.circle(cx, cy, 2.0, (r, g, b, 255));
            ui.circle(cx, cy, 1.1, white(0xF5));
        }
        2 => {
            // Appearance: crisp macOS half-light / half-dark circle inside black squircle
            ui.circle(cx, cy, 6.0, white(0xF5));
            ui.circle(cx, cy, 4.9, (r, g, b, 255));
            ui.fill(cx - 4.9, cy - 4.9, 4.9, 9.8, 3.8, white(0xF5));
            ui.fill(cx - 1.6, cy - 4.8, 1.6, 9.6, 0.0, white(0xF5));
        }
        3 => {
            // Menu Bar: two stacked macOS toggle pills (exact reference icon)
            let pw = 11.4;
            let ph = 4.6;
            ui.fill(cx - pw / 2.0, cy - ph - 0.8, pw, ph, ph / 2.0, white(0xA8));
            ui.circle(cx + pw / 2.0 - ph / 2.0, cy - ph / 2.0 - 0.8, ph / 2.0 - 0.5, white(0xFF));
            ui.fill(cx - pw / 2.0, cy + 0.8, pw, ph, ph / 2.0, white(0x70));
            ui.circle(cx - pw / 2.0 + ph / 2.0, cy + ph / 2.0 + 0.8, ph / 2.0 - 0.5, white(0xFF));
        }
        4 => {
            // Layout do Menu: 3 crisp horizontal pill bars (left / center / right)
            ui.fill(x + 3.0, cy - 4.1, 5.2, 2.1, 1.0, white(0xF5));
            ui.fill(cx - 2.6, cy - 1.0, 5.2, 2.1, 1.0, white(0xDC));
            ui.fill(x + sz - 8.2, cy + 2.1, 5.2, 2.1, 1.0, white(0xF5));
        }
        5 => {
            // Displays: bright white sun dot + 8 fine crisp rays
            ui.circle(cx, cy, 2.8, white(0xFF));
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                let (dx, dy) = (a.cos(), a.sin());
                ui.line(cx + dx * 4.3, cy + dy * 4.3, cx + dx * 6.3, cy + dy * 6.3, 1.25, white(0xF5));
            }
        }
        6 => {
            // Desktop: crisp wallpaper frame + cyan horizon circle
            ui.fill(x + 3.0, y + 4.0, sz - 6.0, sz - 8.0, 2.0, white(0xF5));
            ui.fill(x + 4.2, y + 5.2, sz - 8.4, sz - 10.4, 1.2, (r, g, b, 255));
            ui.circle(cx - 2.0, cy - 1.0, 1.4, white(0xE8));
            ui.fill(x + 4.2, y + sz - 7.8, sz - 8.4, 2.6, 0.8, white(0xC8));
        }
        7 => {
            // Spotlight: thin crisp white magnifying glass ring + diagonal handle
            ui.circle(cx - 1.1, cy - 1.1, 4.2, white(0xF5));
            ui.circle(cx - 1.1, cy - 1.1, 3.0, (r, g, b, 255));
            ui.line(cx + 2.0, cy + 2.0, cx + 5.3, cy + 5.3, 1.4, white(0xF5));
        }
        8 => {
            // Animation: sleek orange motion trail + leading spark
            ui.circle(cx + 2.8, cy - 2.5, 2.2, white(0xFF));
            ui.line(cx - 5.0, cy + 4.2, cx + 1.4, cy - 1.2, 1.6, white(0xE0));
            ui.line(cx - 5.2, cy + 0.5, cx - 1.2, cy - 2.6, 1.1, white(0xA0));
            ui.line(cx - 1.2, cy + 5.0, cx + 2.8, cy + 1.8, 1.1, white(0xA0));
        }
        _ => {
            // General: exact macOS hollow gear with fine radial spokes & concentric rings
            ui.circle(cx, cy, 6.2, white(0xE6));
            ui.circle(cx, cy, 5.2, (r, g, b, 255));
            for i in 0..6 {
                let a = i as f32 * std::f32::consts::TAU / 6.0;
                let (dx, dy) = (a.cos(), a.sin());
                ui.line(cx + dx * 2.1, cy + dy * 2.1, cx + dx * 5.6, cy + dy * 5.6, 1.1, white(0xF0));
            }
            ui.circle(cx, cy, 2.4, white(0xF0));
            ui.circle(cx, cy, 1.4, (r, g, b, 255));
        }
    }
}

/// A page's groups: (title, rows); rows that do nothing in the current setup are left out.
fn pane_groups(p: usize, c: &Config) -> Vec<(&'static str, Vec<Row>)> {
    let mut v: Vec<(&'static str, Vec<Row>)> = Vec::new();
    match p {
        // 0: Dock
        0 => {
            v.push(("", vec![
                Row::Slider(Key::IconSize, "Size", 32.0, 96.0),
                Row::Slider(Key::Magnify, "Magnification", 1.0, 3.0),
                Row::Slider(Key::DockGap, "Distance from the screen edge", config::DOCK_GAP.0, config::DOCK_GAP.1),
                Row::Menu(Key::DockPosition, "Dock position screen", &POS_NAMES),
            ]));
            let mut dock = vec![
                Row::Switch(Key::AutoHide, "Automatically hide the dock"),
                Row::Switch(Key::FullscreenReveal, "Show dock over full-screen apps"),
                Row::Switch(Key::Recents, "Show recent apps"),
                Row::Switch(Key::WindowFan, "Show an app's windows on hover"),
            ];
            if c.window_fan { dock.push(Row::Choice(Key::WindowPreview, "Windows on hover", &PREVIEW_NAMES)); }
            dock.extend([
                Row::Switch(Key::WindowDots, "A dot for each window"),
                Row::Switch(Key::ClickCycles, "Click cycles through an app's windows"),
                Row::Switch(Key::Downloads, "Show Downloads stack"),
            ]);
            v.push(("", dock));
        }
        // 1: Extras da Dock
        1 => {
            let mut clk = Vec::new();
            if c.dock_clock != "off" && c.dock_clock != "analog" {
                clk.push(Row::Switch(Key::DockClockShowText, "Exibir dia/data no relógio"));
            }
            clk.extend([
                Row::Switch(Key::DockNotes, "Notas rápidas na Dock"),
                Row::Switch(Key::DockTasks, "Tarefas na Dock"),
                Row::Switch(Key::DockTaskMgr, "Monitor / Gerenciador de Tarefas"),
                Row::Switch(Key::DockCalc, "Calculadora na Dock"),
                Row::Switch(Key::DockTerminal, "Terminal na Dock"),
                Row::Switch(Key::DockSnip, "Captura de tela na Dock"),
            ]);
            v.push(("Ferramentas rápidas", clk));
            v.push(("Indicadores", vec![
                Row::Switch(Key::Batteries, "Wireless device batteries"),
                Row::Switch(Key::Badges, "Notification badges"),
            ]));
        }
        // 2: Aparência
        2 => {
            let mut glass = vec![
                Row::Choice(Key::Appearance, "Appearance", &APPEARANCE_NAMES),
                Row::Switch(Key::LiveGlass, "Show windows through the glass"),
                Row::Switch(Key::Tiles, "Icons on rounded tiles"),
                Row::Choice(Key::DockTint, "Glass tint", &TINT_NAMES),
            ];
            if c.dock_tint == "color" { glass.push(Row::Swatches(Key::DockTintColor, "Tint colour")); }
            glass.push(Row::Slider(Key::ControlCenterScale, "Control Center size", config::CC_SCALE.0, config::CC_SCALE.1));
            v.push(("Tema", glass));
            v.push(("", vec![Row::Dropdown(Key::InterfaceFont)]));
        }
        // 3: Barra de Menus
        3 => {
            let mut bar = vec![Row::Switch(Key::MenuBar, "Menu bar")];
            if c.menu_bar {
                bar.push(Row::Switch(Key::BatteryPct, "Battery percentage"));
                bar.push(Row::Switch(Key::TrayIcons, "Tray icons in the menu bar"));
                bar.push(Row::Switch(Key::AiUsage, "AI usage in the menu bar"));
                if c.ai_usage { bar.push(Row::Switch(Key::ClaudeOAuth, "Claude limits from your Claude login")); }
                bar.push(Row::Switch(Key::MenuBarSolid, "Solid menu bar when a window is maximized"));
                bar.push(Row::Switch(Key::MenuBarFullscreen, "Menu bar over full-screen apps"));
                bar.push(Row::Switch(Key::MenuTaskMgr, "Task Manager in desktop menu"));
                bar.push(Row::Choice(Key::DynamicIsland, "Ilha Dinâmica (áudio)", &ISLAND_NAMES));
            }
            v.push(("", bar));
            v.push(("", vec![Row::Switch(Key::HideTaskbar, "Hide the Windows taskbar")]));
        }
        // 4: Layout do Menu
        4 => {
            v.push(("Posição dos blocos", vec![
                Row::Choice(Key::MenuPosLogo, "Apple logo position", &BAR_SIDE_NAMES),
                Row::Choice(Key::MenuPosApp, "App name position", &BAR_SIDE_NAMES),
                Row::Choice(Key::MenuPosMenus, "App menus position", &BAR_SIDE_NAMES),
                Row::Choice(Key::MenuPosIsland, "Dynamic Island position", &BAR_SIDE_NAMES),
                Row::Choice(Key::MenuPosStatus, "Status icons position", &BAR_SIDE_NAMES),
                Row::Choice(Key::MenuPosClock, "Clock position", &BAR_SIDE_NAMES),
                Row::Dropdown(Key::MenuClockFormat),
            ]));
            v.push(("", vec![
                Row::Note("Clique em ‹ ou › nos chips abaixo (ou arraste) para reordenar os ícones de status com transição suave."),
            ]));
        }
        // 5: Monitores
        5 => {
            v.push(("Segundo monitor", vec![
                Row::Switch(Key::SecondaryDocks, "Mostrar Dock em todos os monitores"),
                Row::Switch(Key::MenuBarAllMonitors, "Mostrar Barra de Menus em todos os monitores"),
                Row::Note("A Dock aparece em todos os monitores quando posicionada Embaixo. Na lateral, fica apenas na borda externa do conjunto."),
            ]));
            if c.app_switcher {
                v.push(("Alternador", vec![
                    Row::Switch(Key::ThisScreen, "Alt+Tab: windows on this screen only"),
                ]));
            }
        }
        // 6: Área de Trabalho
        6 => {
            v.push(("", vec![Row::Switch(Key::Widgets, "Desktop widgets")]));
        }
        // 7: Atalhos e Busca
        7 => {
            let mut tab = vec![Row::Switch(Key::Switcher, "Mac-style Alt+Tab")];
            if c.app_switcher {
                tab.push(Row::Switch(Key::PerWindow, "Alt+Tab: one entry per window"));
                tab.push(Row::Switch(Key::AltBacktick, "Alt+` switches between an app's windows"));
            }
            v.push(("Alternador de janelas", tab));
            v.push(("Spotlight e Apps", vec![
                Row::Switch(Key::WinSpotlight, "Windows key opens Spotlight"),
                Row::Switch(Key::SpotlightHotkey, "Alt+Space opens Spotlight"),
                Row::Choice(Key::LaunchpadStyle, "All apps", &STYLE_NAMES),
            ]));
        }
        // 8: Animação
        8 => {
            let mut a = vec![Row::Switch(Key::Genie, "Genie effect when minimizing")];
            if c.genie { a.push(Row::Slider(Key::GenieMs, "Minimize duration", config::GENIE_MS.0, 1200.0)); }
            v.push(("", a));
            v.push(("", vec![
                Row::Slider(Key::MagnifySpeed, "Magnification speed", config::SPEED.0, 3.0),
                Row::Slider(Key::HideSpeed, "Dock show / hide speed", config::SPEED.0, 3.0),
                Row::Slider(Key::HideDelay, "Hide delay", 0.0, 1500.0),
            ]));
            v.push(("", vec![
                Row::Switch(Key::LaunchBounce, "Bounce icons while apps open"),
                Row::Switch(Key::BounceUntilOpened, "Keep bouncing until a waiting app is opened"),
                Row::Switch(Key::ReduceMotion, "Reduce motion"),
                Row::Note("Reduce motion snaps the dock instead of animating it. Turn the Genie effect off to minimize with the Windows animation."),
            ]));
            let mut xmas = vec![
                Row::Dropdown(Key::Seasonal),
                Row::Note("O tema sazonal aparece na borda superior da Dock."),
            ];
            if c.seasonal != "off" { xmas.insert(1, Row::Switch(Key::Snow, "Efeito animado no topo da barra")); }
            v.push(("Sazonal", xmas));
        }
        // 9: Geral
        _ => v.push(("", vec![Row::Dropdown(Key::Language)])),
    }
    v
}

// Dimensions and coordinates are in screen pixels, including on monitors above the primary.
fn font_menu_layout(anchor_y: i32, top: i32, bottom: i32, dpi: u32) -> (i32, u32, bool) {
    let px = |dip: i32| (dip * dpi as i32 + 48) / 96;
    let field_top = anchor_y - px(26);
    let above = (field_top - top - px(8)).max(0);
    let below = (bottom - anchor_y - px(8)).max(0);
    let limit = px(280);
    if below < limit && above > below {
        (field_top, above.min(limit).max(1) as u32, true)
    } else {
        (anchor_y, below.min(limit).max(1) as u32, false)
    }
}

fn font_name(index: usize) -> &'static str {
    if index == 0 { t("Auto") } else { &crate::gfx::interface_fonts()[index] }
}

pub struct Settings {
    cfg: Config,
    /// the restart-only settings as this process started with them
    started: [bool; 4],
    /// "Reset to Defaults" was clicked once: the next click on it resets
    confirm_reset: bool,
    /// the sidebar page shown
    pane: usize,
    /// navigation history stacks for `< | >`
    back_stack: Vec<usize>,
    fwd_stack: Vec<usize>,
    /// live search box inside the sidebar
    search: String,
    search_focus: bool,
    /// vertical scroll offset inside the right pane
    scroll: f32,
    max_scroll: f32,
    /// transient status reorder highlight (index, timestamp) for smooth transition feedback
    status_flash: Option<(usize, std::time::Instant)>,
    /// index of status icon currently being dragged horizontally
    status_drag: Option<usize>,
    /// last rendered bounds of the status icon reorder strip: (x, pad, chip_w, chip_gap)
    status_strip: Option<(f32, f32, f32, f32)>,
    /// brief feedback message after export/import config
    status_msg: Option<String>,
    /// index of the key remap currently waiting for a key press in `winkey`
    remap_capture: Option<usize>,
    /// index of the custom command target field currently focused for typing
    remap_focus: Option<usize>,
    /// when true, shows a guided 10-tab setup tour bar in the header (Voltar / Pular / Continuar)
    wizard_mode: bool,
    /// when true, opens the compact Launchpad/Apps-style Dock pin picker inside the Dock pane
    pin_picker_open: bool,
    /// true = grid mode (Launchpad-style), false = list mode
    pin_picker_grid: bool,
    /// search query inside the Dock pin picker modal
    pin_search: String,
    pin_search_focus: bool,
}

impl Settings {
    pub fn new(cfg: &Config) -> Settings {
        Settings {
            cfg: cfg.clone(),
            started: restart_state(cfg),
            confirm_reset: false,
            pane: 0,
            back_stack: Vec::new(),
            fwd_stack: Vec::new(),
            search: String::new(),
            search_focus: false,
            scroll: 0.0,
            max_scroll: 0.0,
            status_flash: None,
            status_drag: None,
            status_strip: None,
            status_msg: None,
            remap_capture: None,
            remap_focus: None,
            wizard_mode: false,
            pin_picker_open: false,
            pin_picker_grid: true,
            pin_search: String::new(),
            pin_search_focus: false,
        }
    }

    /// Enable guided 10-tab onboarding tour controls in the Settings header.
    pub fn set_wizard_mode(&mut self, on: bool) {
        self.wizard_mode = on;
        if on {
            self.pane = 0;
            self.scroll = 0.0;
            crate::launchpad::refresh();
        }
    }

    /// The restart-only settings this process is actually running with.
    pub fn set_started(&mut self, started: [bool; 4]) {
        self.started = started;
    }

    fn restart_due(&self) -> bool {
        restart_state(&self.cfg) != self.started
    }

    fn value(&self, k: Key) -> f64 {
        value_of(&self.cfg, k)
    }

    fn label(&self, k: Key) -> String {
        let v = self.value(k);
        match k {
            Key::IconSize | Key::DockGap => crate::i18n::fmt!("{v:.0} px", "{v:.0} 像素"),
            Key::Magnify => {
                if v <= 1.001 {
                    t("Off").into()
                } else {
                    format!("{v:.2}×")
                }
            }
            Key::GenieMs | Key::HideDelay => crate::i18n::fmt!("{:.2} s", "{:.2} 秒", v / 1000.0),
            Key::MagnifySpeed | Key::HideSpeed => format!("{v:.2}×"),
            Key::DockTintStrength => format!("{:.0}%", v * 100.0),
            _ => String::new(),
        }
    }

    /// A slider's min and max as drawn; None for switches and choices.
    fn range(k: Key) -> Option<(f64, f64)> {
        if k == Key::DockTintStrength {
            return Some((0.0, 1.0));
        }
        let mut every = Config::default();
        (every.dock_tint, every.seasonal) = ("color".into(), "on".into());
        (every.menu_bar, every.ai_usage, every.app_switcher, every.genie) = (true, true, true, true);
        (0..PANES.len()).flat_map(|p| pane_groups(p, &every)).flat_map(|(_, rows)| rows).find_map(|r| match r {
            Row::Slider(key, _, lo, hi) if key == k => Some((lo, hi)),
            _ => None,
        })
    }

    fn key_of(id: u32) -> Option<Key> {
        ALL.get(id.checked_sub(1)? as usize).copied()
    }

    fn slider_of(id: u32) -> Option<(Key, f64, f64)> {
        let k = Self::key_of(id)?;
        Self::range(k).map(|(lo, hi)| (k, lo, hi))
    }

    fn set(&mut self, k: Key, v: f64, done: bool) {
        if apply(&mut self.cfg, k, v) || done {
            if k == Key::Language {
                crate::i18n::set(&self.cfg.language); // this window redraws before the app sees the change
            }
            if k == Key::InterfaceFont { crate::gfx::set_interface_font(&self.cfg.interface_font); }
            push(Ev::Settings(Change::Set(k, v, done)));
        }
    }

    fn slide(&mut self, id: u32, fx: f32, done: bool) {
        let Some((k, lo, hi)) = Self::slider_of(id) else { return };
        self.set(k, lo + (hi - lo) * fx.clamp(0.0, 1.0) as f64, done);
    }

    fn group(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, title: &str, rows: &[Row]) -> f32 {
        let dark = self.cfg.is_dark(crate::sysctl::dark());
        let fg = |a: u8| if dark { (255u8, 255u8, 255u8, a) } else { (24u8, 26u8, 32u8, a) };
        let fg_muted = |a: u8| if dark { (175u8, 180u8, 192u8, a) } else { (98u8, 102u8, 114u8, a) };
        let card_bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF6, 0xF6, 0xF8, 0xFF) };
        let card_border = if dark { (255, 255, 255, 0x0C) } else { (0, 0, 0, 0x05) };
        let sep_col = if dark { (255, 255, 255, 0x10) } else { (0, 0, 0, 0x09) };
        let ctrl_bg = if dark { (255, 255, 255, 0x18) } else { (0, 0, 0, 0x0B) };
        let ctrl_hov = if dark { (255, 255, 255, 0x28) } else { (0, 0, 0, 0x14) };
        let seg_active = if dark { (255, 255, 255, 0x46) } else { (255, 255, 255, 0xFF) };

        let top = if title.is_empty() { y } else {
            ui.text(x + 4.0, y, t(title), 12.5, 600, fg(0xD8), 0.0);
            y + 22.0
        };
        let h: f32 = rows
            .iter()
            .map(|r| match r {
                Row::Switch(..) => SWITCH_H,
                Row::Slider(..) => SLIDER_H,
                Row::Dropdown(_) | Row::Menu(..) | Row::Choice(..) | Row::Swatches(..) => CHOICE_H,
                Row::Note(s) => note_h(ui, t(s), w),
            })
            .sum();
        ui.fill(x - 1.0, top - 1.0, w + 2.0, h + 2.0, GROUP_R + 1.0, card_border);
        ui.fill(x, top, w, h, GROUP_R, card_bg);
        let mut ry = top;
        let n = rows.len();
        for (i, r) in rows.iter().enumerate() {
            match *r {
                Row::Switch(k, label) => {
                    let label = t(label);
                    ui.text_mid(x + INSET, ry + SWITCH_H / 2.0, label, 13.0, 400, fg(0xF5), w - 90.0);
                    if needs_restart(k) {
                        let lw = ui.text_w(label, 13.0, 400);
                        ui.text_mid(x + INSET + lw + 6.0, ry + SWITCH_H / 2.0 + 1.0, t("restart"), 10.5, 400, fg_muted(0xC0), 0.0);
                    }
                    ui.switch(id_of(k), x + w - INSET - 36.0, ry + (SWITCH_H - 20.0) / 2.0, self.value(k) >= 0.5);
                    ry += SWITCH_H;
                }
                Row::Slider(k, label, lo, hi) => {
                    ui.text_mid(x + INSET, ry + 17.0, t(label), 13.0, 400, fg(0xF5), w - 110.0);
                    let val = self.label(k);
                    let vw = ui.text_w(&val, 12.0, 400);
                    ui.text_mid(x + w - INSET - vw, ry + 17.0, &val, 12.0, 400, fg_muted(0xD8), 0.0);
                    let f = ((self.value(k) - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
                    slider(ui, id_of(k), x + INSET, ry + 30.0, w - 2.0 * INSET, f);
                    ry += SLIDER_H;
                }
                Row::Menu(key, caption, opts) => {
                    let selected = (self.value(key) as usize).min(opts.len() - 1);
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(caption), 13.0, 400, fg(0xF5), 0.0);
                    let name = t(opts[selected]);
                    let width = 132.0;
                    let left = x + w - INSET - width;
                    let hover = ui.hit(ID_DOCK_POS, left, cy - 13.0, width, 26.0);
                    ui.fill(left, cy - 13.0, width, 26.0, 7.0, if hover { ctrl_hov } else { ctrl_bg });
                    ui.text_mid(left + 10.0, cy, name, 12.0, 500, fg(0xF5), width - 36.0);
                    ui.glyph(left + width - 14.0, cy, '\u{E70D}', 10.0, fg_muted(0xE0));
                    ry += CHOICE_H;
                }
                Row::Dropdown(key) => {
                    let selected = self.value(key) as usize;
                    let (id, caption, name) = if key == Key::InterfaceFont {
                        (ID_FONT, "Interface font", font_name(selected))
                    } else if key == Key::MenuClockFormat {
                        (ID_CLOCK_FMT, "Formato do relógio", CLOCK_FMT_NAMES[selected.min(CLOCK_FMT_NAMES.len() - 1)])
                    } else if key == Key::Seasonal {
                        (ID_SEASONAL, "Tema sazonal (na Dock)", SEASON_NAMES[selected.min(SEASON_NAMES.len() - 1)])
                    } else {
                        (ID_LANGUAGE, "Language", t(LANGUAGES[selected].1))
                    };
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(caption), 13.0, 400, fg(0xF5), 0.0);
                    let width = if key == Key::InterfaceFont {
                        w - 2.0 * INSET - ui.text_w(t(caption), 13.0, 400) - 12.0
                    } else if key == Key::MenuClockFormat {
                        178.0
                    } else { 132.0 };
                    let left = x + w - INSET - width;
                    let hover = ui.hit(id, left, cy - 13.0, width, 26.0);
                    ui.fill(left, cy - 13.0, width, 26.0, 7.0, if hover { ctrl_hov } else { ctrl_bg });
                    ui.text_mid(left + 10.0, cy, name, 12.0, 500, fg(0xF5), width - 36.0);
                    ui.glyph(left + width - 14.0, cy, '\u{E70D}', 10.0, fg_muted(0xE0));
                    ry += CHOICE_H;
                }
                Row::Choice(k, label, opts) => {
                    ui.text_mid(x + INSET, ry + CHOICE_H / 2.0, t(label), 13.0, 400, fg(0xF5), 0.0);
                    let cur = self.value(k).round() as usize;
                    let text_w: Vec<f32> = opts.iter().map(|o| ui.text_w(t(o), 12.0, 500)).collect();
                    let room = w - 2.0 * INSET - ui.text_w(t(label), 13.0, 400) - 16.0;
                    let pad = ((room - text_w.iter().sum::<f32>()) / opts.len() as f32).clamp(10.0, 22.0);
                    let seg_w: Vec<f32> = text_w.iter().map(|tw| tw + pad).collect();
                    let total: f32 = seg_w.iter().sum();
                    let (sx, sy, sh) = (x + w - INSET - total, ry + (CHOICE_H - 26.0) / 2.0, 26.0);
                    ui.fill(sx, sy, total, sh, 7.0, ctrl_bg);
                    let mut cx = sx;
                    for (j, o) in opts.iter().enumerate() {
                        let sw = seg_w[j];
                        let row = CHOICES.iter().position(|&key| key == k).unwrap() as u32;
                        let hov = ui.hit(ID_CHOICE + 10 * row + j as u32, cx, sy, sw, sh);
                        if j == cur {
                            ui.fill(cx + 2.0, sy + 2.0, sw - 4.0, sh - 4.0, 5.5, seg_active);
                        } else if hov {
                            ui.fill(cx + 2.0, sy + 2.0, sw - 4.0, sh - 4.0, 5.5, ctrl_hov);
                        }
                        ui.text_mid(cx + pad / 2.0, sy + sh / 2.0, t(o), 12.0, 500, if j == cur { fg(0xFF) } else { fg_muted(0xD8) }, 0.0);
                        cx += sw;
                    }
                    ry += CHOICE_H;
                }
                Row::Swatches(k, label) => {
                    let cy = ry + CHOICE_H / 2.0;
                    ui.text_mid(x + INSET, cy, t(label), 13.0, 400, fg(0xF5), 0.0);
                    let row = CHOICES.iter().position(|&key| key == k).unwrap() as u32;
                    let cur = self.value(k).round() as usize;
                    let custom = config::tint_rgb(&self.cfg.dock_tint_color).filter(|_| cur == TINT_CUSTOM);
                    const R: f32 = 9.0;
                    const STEP: f32 = 28.0;
                    let n = TINT_COLOR_NAMES.len();
                    let x0 = x + w - INSET - R - (n - 1) as f32 * STEP;
                    for j in 0..n {
                        let cx = x0 + j as f32 * STEP;
                        let hov = ui.hit(ID_CHOICE + 10 * row + j as u32, cx - R - 3.0, cy - R - 3.0, 2.0 * R + 6.0, 2.0 * R + 6.0);
                        if hov || j == cur { ui.circle(cx, cy, R + 3.0, if j == cur { (ACCENT.0, ACCENT.1, ACCENT.2, 0xD8) } else { ctrl_hov }); }
                        if j < config::TINT_COLORS.len() {
                            let (r, g, b) = config::TINT_COLORS[j].1;
                            ui.circle(cx, cy, R, (r, g, b, 255));
                            ui.outline(cx - R, cy - R, 2.0 * R, 2.0 * R, R, 0.75, (0, 0, 0, 0x18));
                        } else if let Some((r, g, b)) = custom {
                            ui.circle(cx, cy, R, (r, g, b, 255));
                            ui.outline(cx - R, cy - R, 2.0 * R, 2.0 * R, R, 0.75, (0, 0, 0, 0x18));
                        } else {
                            for (q, (_, (r, g, b))) in config::TINT_COLORS.iter().enumerate() {
                                let a = q as f32 / config::TINT_COLORS.len() as f32 * std::f32::consts::TAU;
                                ui.circle(cx + 4.5 * a.cos(), cy + 4.5 * a.sin(), 4.6, (*r, *g, *b, 255));
                            }
                            ui.glyph(cx, cy, '\u{E710}', 8.0, white(0xFF));
                        }
                        if j == cur { ui.circle(cx, cy, 3.0, white(0xFF)); }
                    }
                    ry += CHOICE_H;
                }
                Row::Note(s) => {
                    let s = t(s);
                    let nh = note_h(ui, s, w);
                    ui.text_wrap(x + INSET, ry + 8.0, s, 11.5, 400, fg_muted(0xD8), w - 2.0 * INSET);
                    ry += nh;
                }
            }
            if i + 1 < n && !matches!(rows[i + 1], Row::Note(_)) {
                ui.fill(x + INSET, ry - 0.5, w - 2.0 * INSET, 1.0, 0.0, sep_col);
            }
        }
        ry
    }
}

/// A setting's value as the window shows it: a switch as 0/1, a choice as its index.
fn value_of(c: &Config, k: Key) -> f64 {
    let b = |x: bool| if x { 1.0 } else { 0.0 };
    match k {
        Key::IconSize => c.icon_size,
        Key::Magnify => c.magnify,
        Key::GenieMs => c.genie_ms,
        Key::MagnifySpeed => c.magnify_speed,
        Key::HideDelay => c.hide_delay_ms,
        Key::HideSpeed => c.hide_speed,
        Key::InterfaceFont => crate::gfx::interface_font_index(&c.interface_font) as f64,
        Key::Language => LANGUAGES.iter().position(|&(code, _)| code == c.language).unwrap_or(0) as f64,
        Key::LaunchpadStyle => STYLES.iter().position(|l| *l == c.launchpad_style).unwrap_or(0) as f64,
        Key::Seasonal => SEASONS.iter().position(|l| *l == c.seasonal).unwrap_or(0) as f64,
        Key::WindowPreview => PREVIEWS.iter().position(|l| *l == c.window_preview).unwrap_or(0) as f64,
        Key::DockPosition => config::POSITIONS.iter().position(|l| *l == c.dock_position).unwrap_or(1) as f64,
        Key::FullscreenReveal => b(c.fullscreen_reveal),
        Key::WindowDots => b(c.window_dots),
        Key::ClickCycles => b(c.click_cycles),
        Key::MenuBarFullscreen => b(c.menu_bar_fullscreen),
        Key::DockTint => config::TINTS.iter().position(|l| *l == c.dock_tint).unwrap_or(0) as f64,
        // a #RRGGBB from config.json highlights none of the named ones
        Key::DockTintColor => config::TINT_COLORS.iter().position(|(n, _)| n.eq_ignore_ascii_case(&c.dock_tint_color)).map_or(TINT_CUSTOM as f64, |i| i as f64),
        Key::DockTintStrength => c.dock_tint_strength,
        Key::Appearance => config::APPEARANCES.iter().position(|l| *l == c.appearance).unwrap_or(0) as f64,
        Key::ControlCenterScale => c.cc_scale,
        Key::MenuTaskMgr => b(c.menu_task_mgr),
        Key::DynamicIsland => ISLAND_MODES.iter().position(|l| *l == c.dynamic_island_mode).unwrap_or(0) as f64,
        Key::MenuClockFormat => config::CLOCK_FORMATS.iter().position(|l| *l == c.menu_clock_format).unwrap_or(0) as f64,
        Key::MenuPosLogo => config::BAR_SIDES.iter().position(|l| *l == c.menu_pos_logo).unwrap_or(0) as f64,
        Key::MenuPosApp => config::BAR_SIDES.iter().position(|l| *l == c.menu_pos_app).unwrap_or(0) as f64,
        Key::MenuPosMenus => config::BAR_SIDES.iter().position(|l| *l == c.menu_pos_menus).unwrap_or(0) as f64,
        Key::MenuPosStatus => config::BAR_SIDES.iter().position(|l| *l == c.menu_pos_status).unwrap_or(2) as f64,
        Key::MenuPosClock => config::BAR_SIDES.iter().position(|l| *l == c.menu_pos_clock).unwrap_or(2) as f64,
        Key::MenuPosIsland => config::BAR_SIDES.iter().position(|l| *l == c.menu_pos_island).unwrap_or(1) as f64,
        Key::DockClock => config::DOCK_CLOCKS.iter().position(|l| *l == c.dock_clock).unwrap_or(0) as f64,
        Key::DockClockShowText => b(c.dock_clock_show_text),
        Key::DockNotes => b(c.dock_notes),
        Key::DockTasks => b(c.dock_tasks),
        Key::DockTaskMgr => b(c.dock_taskmgr),
        Key::DockCalc => b(c.dock_calc),
        Key::DockTerminal => b(c.dock_terminal),
        Key::DockSnip => b(c.dock_snip),
        Key::DockGap => c.dock_gap,
        Key::Snow => b(c.snow),
        Key::AutoHide => b(c.auto_hide),
        Key::Recents => b(c.show_recents),
        Key::WindowFan => b(c.window_fan),
        Key::Downloads => b(c.downloads_stack),
        Key::Batteries => b(c.dock_batteries),
        Key::Tiles => b(c.icon_tiles),
        Key::Badges => b(c.badges),
        Key::HideTaskbar => b(c.hide_taskbar),
        Key::MenuBar => b(c.menu_bar),
        Key::MenuBarAllMonitors => b(c.menu_bar_all_monitors),
        Key::Widgets => b(c.desktop_widgets),
        Key::Switcher => b(c.app_switcher),
        Key::ThisScreen => b(c.switcher_this_screen),
        Key::PerWindow => b(c.switcher_per_window),
        Key::AltBacktick => b(c.alt_backtick),
        Key::WinSpotlight => b(c.win_spotlight),
        Key::SpotlightHotkey => b(c.spotlight_hotkey),
        Key::BatteryPct => b(c.battery_percent),
        Key::SecondaryDocks => b(c.secondary_docks),
        Key::AiUsage => b(c.ai_usage),
        Key::ClaudeOAuth => b(c.claude_usage_oauth),
        Key::TrayIcons => b(c.tray_icons),
        Key::MenuBarSolid => b(c.menu_bar_solid),
        Key::Genie => b(c.genie),
        Key::ReduceMotion => b(c.reduce_motion),
        Key::LiveGlass => b(c.live_glass),
        Key::LaunchBounce => b(c.launch_bounce),
        Key::BounceUntilOpened => b(c.attention_repeat),
    }
}

fn note_h(ui: &Ui, s: &str, w: f32) -> f32 {
    let lines = ui.wrapped_lines(s, 11.5, 400, w - 2.0 * INSET);
    lines.len() as f32 * ui.line_h(11.5, 400) + 16.0
}

const ALL: [Key; 68] = [
    Key::IconSize, Key::Magnify, Key::AutoHide, Key::Recents, Key::WindowFan, Key::Downloads, Key::Batteries, Key::Tiles, Key::Badges,
    Key::HideTaskbar, Key::MenuBar, Key::MenuBarAllMonitors, Key::Widgets, Key::Switcher, Key::ThisScreen, Key::PerWindow, Key::AltBacktick, Key::WinSpotlight, Key::SpotlightHotkey, Key::BatteryPct, Key::AiUsage, Key::ClaudeOAuth,
    Key::TrayIcons, Key::SecondaryDocks, Key::Genie, Key::GenieMs, Key::MagnifySpeed, Key::HideDelay, Key::HideSpeed, Key::ReduceMotion,
    Key::Language, Key::InterfaceFont, Key::LaunchpadStyle, Key::Seasonal, Key::Snow, Key::LiveGlass, Key::LaunchBounce, Key::BounceUntilOpened,
    Key::DockTint, Key::DockTintColor, Key::DockTintStrength, Key::DockGap, Key::DockPosition, Key::MenuBarSolid,
    Key::FullscreenReveal, Key::WindowPreview, Key::WindowDots, Key::ClickCycles, Key::MenuBarFullscreen,
    Key::Appearance, Key::ControlCenterScale, Key::MenuTaskMgr, Key::DynamicIsland, Key::MenuClockFormat,
    Key::MenuPosLogo, Key::MenuPosApp, Key::MenuPosMenus, Key::MenuPosStatus, Key::MenuPosClock, Key::MenuPosIsland,
    Key::DockClock, Key::DockClockShowText, Key::DockNotes, Key::DockTasks, Key::DockTaskMgr, Key::DockCalc, Key::DockTerminal, Key::DockSnip,
];

fn id_of(k: Key) -> u32 {
    ALL.iter().position(|&x| x == k).unwrap_or(0) as u32 + 1
}

const KNOB: f32 = 9.0;

/// macOS settings slider: thin track, accent fill up to a white knob.
pub(crate) fn slider(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, f: f32) {
    let dark = Config::load().is_dark(crate::sysctl::dark());
    // the spot spans the track exactly, so the press fraction is the value
    ui.hit(id, x, y - 6.0, w, 2.0 * KNOB + 12.0);
    let cy = y + KNOB;
    ui.fill(x, cy - 2.0, w, 4.0, 2.0, if dark { white(0x33) } else { (0, 0, 0, 0x1E) });
    let kx = x + w * f;
    ui.fill(x, cy - 2.0, (kx - x).max(4.0), 4.0, 2.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
    let kx = kx.clamp(x + KNOB, x + w - KNOB);
    ui.circle(kx, cy + 1.0, KNOB + 0.6, (0, 0, 0, if dark { 0x45 } else { 0x22 }));
    ui.circle(kx, cy, KNOB, white(255));
    ui.outline(kx - KNOB, cy - KNOB, 2.0 * KNOB, 2.0 * KNOB, KNOB, 0.75, if dark { (0, 0, 0, 0x28) } else { (0, 0, 0, 0x1A) });
}

pub(crate) fn button(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, text: &str, primary: bool) {
    let dark = Config::load().is_dark(crate::sysctl::dark());
    let hov = ui.hit(id, x, y, w, 30.0);
    let fill = match (primary, hov, dark) {
        (true, false, _) => (ACCENT.0, ACCENT.1, ACCENT.2, 255),
        (true, true, _) => (0x30, 0x98, 0xFF, 255),
        (false, false, true) => white(0x1C),
        (false, true, true) => white(0x2A),
        (false, false, false) => (0, 0, 0, 0x0B),
        (false, true, false) => (0, 0, 0, 0x14),
    };
    let fg = if primary || dark { white(0xF5) } else { (24u8, 26u8, 32u8, 0xFF) };
    ui.fill(x, y, w, 30.0, 8.0, fill);
    let tw = ui.text_w(text, 13.0, 500);
    ui.text_mid(x + (w - tw) / 2.0, y + 15.0, text, 13.0, 500, fg, 0.0);
}

/// A button for a step that cannot be undone, asking to be clicked again.
pub(crate) fn button_red(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, text: &str) {
    let hov = ui.hit(id, x, y, w, 30.0);
    ui.fill(x, y, w, 30.0, 8.0, if hov { (0xFF, 0x4D, 0x45, 255) } else { (0xE5, 0x3E, 0x36, 255) });
    let tw = ui.text_w(text, 13.0, 500);
    ui.text_mid(x + (w - tw) / 2.0, y + 15.0, text, 13.0, 500, white(0xFF), 0.0);
}

/// Close, minimize, zoom: macOS window buttons at the left of the title row, their marks shown on hover.
pub(crate) fn traffic_lights(ui: &mut Ui, cy: f32) {
    let cfg = crate::traffic_lights::TrafficConfig::ui_default(cy, [ID_CLOSE, ID_CLOSE + 1, ID_CLOSE + 2], true);
    crate::traffic_lights::draw_ui(ui, &cfg);
}

impl Content for Settings {
    fn width(&self) -> f32 {
        W
    }

    fn padding(&self) -> (f32, f32) {
        (20.0, 14.0)
    }

    fn drag_area(&self, _x: f32, y: f32) -> bool {
        y < TITLE_H + 4.0
    }

    fn redraw_on_move(&self) -> bool {
        false // rows light up per spot; a slider being dragged redraws through the press
    }

    fn left_sidebar(&self) -> Option<(f32, (u8, u8, u8, u8))> {
        let dark = self.cfg.is_dark(crate::sysctl::dark());
        let side_bg = if dark { (0x1E, 0x1F, 0x24, 0xC4) } else { (0xF2, 0xF1, 0xEF, 0xB8) };
        Some((SIDE_W + 36.0, side_bg))
    }

    fn wheel(&mut self, delta: i32) {
        if self.max_scroll <= 0.0 {
            return;
        }
        let step = -(delta as f32) / 120.0 * 44.0;
        self.scroll = (self.scroll + step).clamp(0.0, self.max_scroll);
    }

    fn char(&mut self, c: char) -> Cmd {
        if let Some(idx) = self.remap_focus {
            if idx < self.cfg.key_remaps.len() {
                match c {
                    '\u{8}' => {
                        self.cfg.key_remaps[idx].target.pop();
                        push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                    }
                    '\u{1b}' | '\r' | '\n' => {
                        self.remap_focus = None;
                        push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                    }
                    ch if !ch.is_control() && self.cfg.key_remaps[idx].target.chars().count() < 260 => {
                        self.cfg.key_remaps[idx].target.push(ch);
                        push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                    }
                    _ => {}
                }
                return Cmd::None;
            }
            self.remap_focus = None;
        }
        if self.pin_picker_open && self.pin_search_focus {
            match c {
                '\u{8}' => {
                    self.pin_search.pop();
                    self.scroll = 0.0;
                }
                '\u{1b}' => {
                    if !self.pin_search.is_empty() {
                        self.pin_search.clear();
                        self.scroll = 0.0;
                    } else {
                        self.pin_search_focus = false;
                        self.pin_picker_open = false;
                        self.scroll = 0.0;
                    }
                }
                '\r' | '\n' => {
                    self.pin_search_focus = false;
                }
                ch if !ch.is_control() && self.pin_search.chars().count() < 40 => {
                    self.pin_search.push(ch);
                    self.scroll = 0.0;
                }
                _ => {}
            }
            return Cmd::None;
        }
        if !self.search_focus {
            return Cmd::None;
        }
        match c {
            '\u{8}' => {
                self.search.pop();
                self.scroll = 0.0;
            }
            '\u{1b}' => {
                self.search.clear();
                self.search_focus = false;
                self.scroll = 0.0;
            }
            '\r' | '\n' => {
                self.search_focus = false;
            }
            ch if !ch.is_control() && self.search.chars().count() < 40 => {
                self.search.push(ch);
                self.scroll = 0.0;
            }
            _ => {}
        }
        Cmd::None
    }

    fn key(&mut self, vk: u32) -> Cmd {
        if let Some(idx) = self.remap_focus {
            if idx < self.cfg.key_remaps.len() {
                if vk == 0x1B || vk == 0x0D {
                    self.remap_focus = None;
                    push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                } else if vk == 0x08 {
                    self.cfg.key_remaps[idx].target.pop();
                    push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                }
                return Cmd::None;
            }
            self.remap_focus = None;
        }
        if self.pin_picker_open && self.pin_search_focus {
            if vk == 0x1B {
                if !self.pin_search.is_empty() {
                    self.pin_search.clear();
                    self.scroll = 0.0;
                } else {
                    self.pin_search_focus = false;
                    self.pin_picker_open = false;
                    self.scroll = 0.0;
                }
            } else if vk == 0x08 {
                self.pin_search.pop();
                self.scroll = 0.0;
            } else if vk == 0x0D {
                self.pin_search_focus = false;
            }
            return Cmd::None;
        }
        if vk == 0x1B && self.pin_picker_open && !self.search_focus {
            self.pin_picker_open = false;
            self.scroll = 0.0;
            return Cmd::None;
        }
        if !self.search_focus {
            return Cmd::None;
        }
        if vk == 0x1B {
            self.search.clear();
            self.search_focus = false;
        } else if vk == 0x08 {
            self.search.pop();
        }
        Cmd::None
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let cw = ui.w;
        let dark = self.cfg.is_dark(crate::sysctl::dark());
        let fg = |a: u8| if dark { (255u8, 255u8, 255u8, a) } else { (22u8, 24u8, 30u8, a) };
        let fg_muted = |a: u8| if dark { (175u8, 180u8, 192u8, a) } else { (98u8, 102u8, 114u8, a) };
        let div_col = if dark { (255, 255, 255, 0x16) } else { (0, 0, 0, 0x12) };
        let pill_bg = if dark { (255, 255, 255, 0x14) } else { (0, 0, 0, 0x0A) };

        traffic_lights(ui, TITLE_H / 2.0 + 2.0);

        // White frosted macOS 27 Search capsule inside sidebar
        let sby = TITLE_H + 14.0;
        ui.hit(ID_SEARCH, 0.0, sby, SIDE_W, 29.0);
        if self.search_focus {
            ui.fill(-1.5, sby - 1.5, SIDE_W + 3.0, 32.0, 16.0, (ACCENT.0, ACCENT.1, ACCENT.2, 0xB8));
        } else {
            ui.fill(-0.6, sby - 0.6, SIDE_W + 1.2, 30.2, 15.1, if dark { (255, 255, 255, 0x14) } else { (0, 0, 0, 0x16) });
        }
        ui.fill(0.0, sby, SIDE_W, 29.0, 14.5, if dark { (255, 255, 255, 0x12) } else { (255, 255, 255, 0xCC) });
        ui.glyph(12.5, sby + 14.5, '\u{E721}', 11.0, fg_muted(0xCC));
        let query_show = if self.search.is_empty() {
            if self.search_focus { "|" } else { "Buscar" }
        } else {
            self.search.as_str()
        };
        let qcol = if self.search.is_empty() && !self.search_focus { fg_muted(0xC8) } else { fg(0xFF) };
        ui.text_mid(28.0, sby + 14.0, query_show, 12.5, 400, qcol, SIDE_W - 48.0);
        if !self.search.is_empty() {
            ui.hit(ID_SEARCH_CLEAR, SIDE_W - 23.0, sby + 4.0, 20.0, 20.0);
            ui.text_mid(SIDE_W - 15.0, sby + 14.0, "×", 13.0, 600, fg_muted(0xE0), 0.0);
        }

        let top = TITLE_H + 14.0;
        let bottom = top + PANE_H;
        let mut sy = sby + 42.0;
        for (slot, &i) in SIDEBAR_ORDER.iter().enumerate() {
            let (name, icon_id, rgb) = PANES[i];
            if slot == 1 || slot == 7 {
                sy += 10.0; // exact macOS System Settings section spacer
            }
            let row_h = 30.0;
            let hov = ui.hit(ID_PANE + i as u32, 0.0, sy, SIDE_W, row_h);
            let sel = i == self.pane;
            if sel {
                ui.fill(0.0, sy, SIDE_W, row_h, 8.0, (0, 122, 255, 255));
            } else if hov {
                ui.fill(0.0, sy, SIDE_W, row_h, 8.0, pill_bg);
            }
            draw_macos_icon(ui, icon_id, 7.0, sy + 4.0, 22.0, rgb);
            ui.text_mid(37.0, sy + row_h / 2.0, t(name), 13.0, if sel { 600 } else { 400 }, if sel { white(0xFF) } else { fg(0xF0) }, SIDE_W - 44.0);
            sy += 32.0;
        }
        let due = self.restart_due();
        if due {
            let msg = t("Restart MacDock to apply the menu bar, widgets and Alt+Tab changes.");
            let mh = ui.wrapped_lines(msg, 11.5, 400, SIDE_W - 8.0).len() as f32 * ui.line_h(11.5, 400);
            ui.text_wrap(4.0, bottom - 40.0 - mh - 8.0, msg, 11.5, 400, fg(0xE0), SIDE_W - 8.0);
            button(ui, ID_RESTART, 0.0, bottom - 30.0, SIDE_W, t("Restart MacDock"), true);
        }

        // Right content pane header: show "< | >" navigation pill only once history exists
        let x = SIDE_W + COL_GAP + 8.0;
        let pw = cw - x;
        let (pname, _, _) = PANES[self.pane];
        let hy = TITLE_H / 2.0 + 2.0;
        let can_back = !self.back_stack.is_empty();
        let can_fwd = !self.fwd_stack.is_empty();
        let title_max_w = if self.wizard_mode { (pw - 285.0).max(80.0) } else { pw - 8.0 };
        if !self.wizard_mode && (can_back || can_fwd) {
            let nav_border = if dark { (255, 255, 255, 0x1E) } else { (0, 0, 0, 0x16) };
            let nav_bg = if dark { (255, 255, 255, 0x12) } else { (255, 255, 255, 0xFF) };
            ui.fill(x - 0.5, hy - 14.0, 67.0, 31.0, 15.5, (0, 0, 0, if dark { 0x30 } else { 0x0C }));
            ui.fill(x - 0.8, hy - 15.8, 67.6, 31.6, 15.8, nav_border);
            ui.fill(x, hy - 15.0, 66.0, 30.0, 15.0, nav_bg);
            ui.hit(ID_BACK, x, hy - 15.0, 33.0, 30.0);
            ui.hit(ID_FWD, x + 33.0, hy - 15.0, 33.0, 30.0);
            ui.text_mid(x + 12.0, hy - 1.0, "‹", 19.0, 500, if can_back { fg(0xF0) } else { fg_muted(0x66) }, 0.0);
            ui.fill(x + 33.0, hy - 8.5, 1.0, 17.0, 0.0, if dark { (255, 255, 255, 0x1E) } else { (0, 0, 0, 0x14) });
            ui.text_mid(x + 45.5, hy - 1.0, "›", 19.0, 500, if can_fwd { fg(0xF0) } else { fg_muted(0x66) }, 0.0);
            ui.text_mid(x + 80.0, hy, t(pname), 19.0, 700, fg(0xFF), pw - 86.0);
        } else {
            ui.text_mid(x + 2.0, hy, t(pname), 19.0, 700, fg(0xFF), title_max_w);
        }
        if self.wizard_mode {
            let rx = x + pw;
            let last = self.pane + 1 >= PANES.len();
            let next_lbl = if last { "Concluir" } else { "Continuar ›" };
            let next_w = 88.0;
            let skip_w = 54.0;
            let prev_w = 64.0;
            let gap = 6.0;
            let bh = 26.0;
            let by = hy - bh / 2.0;

            let nx = rx - next_w;
            let nhov = ui.hit(ID_WIZ_NEXT, nx, by, next_w, bh);
            ui.fill(nx, by, next_w, bh, bh / 2.0, (ACCENT.0, ACCENT.1, ACCENT.2, if nhov { 255 } else { 235 }));
            let ntw = ui.text_w(next_lbl, 11.5, 600);
            ui.text_mid(nx + (next_w - ntw) / 2.0, hy, next_lbl, 11.5, 600, white(0xFF), next_w - 8.0);

            let sx = nx - gap - skip_w;
            let shov = ui.hit(ID_WIZ_SKIP, sx, by, skip_w, bh);
            ui.fill(sx, by, skip_w, bh, bh / 2.0, if dark { white(if shov { 0x26 } else { 0x16 }) } else { (0, 0, 0, if shov { 0x14 } else { 0x0A }) });
            let stw = ui.text_w("Pular", 11.0, 600);
            ui.text_mid(sx + (skip_w - stw) / 2.0, hy, "Pular", 11.0, 600, fg(0xE8), skip_w - 6.0);

            let px = sx - gap - prev_w;
            if self.pane > 0 {
                let phov = ui.hit(ID_WIZ_PREV, px, by, prev_w, bh);
                ui.fill(px, by, prev_w, bh, bh / 2.0, if dark { white(if phov { 0x26 } else { 0x16 }) } else { (0, 0, 0, if phov { 0x14 } else { 0x0A }) });
                let ptw = ui.text_w("‹ Voltar", 11.0, 600);
                ui.text_mid(px + (prev_w - ptw) / 2.0, hy, "‹ Voltar", 11.0, 600, fg(0xE8), prev_w - 6.0);
            }

            let step_txt = format!("{}/{}", self.pane + 1, PANES.len());
            let sw = ui.text_w(&step_txt, 11.0, 600);
            let step_x = if self.pane > 0 { px - 10.0 - sw } else { sx - 10.0 - sw };
            ui.text_mid(step_x, hy, &step_txt, 11.0, 600, fg_muted(0xCC), sw + 4.0);
        }

        // Fixed 1:1 scrollable right viewport
        let view_y = top + 16.0;
        let view_h = PANE_H - 16.0;
        let mut final_end = view_y;
        ui.layer(x - 4.0, view_y, pw + 8.0, view_h, 1.0, 1.0, [8.0, 12.0, 0.0, 0.0], |ui| {
            let mut y = view_y - self.scroll;

            // Compact Launchpad/Apps-style installed programs picker inside Config > Dock
            if self.pane == 0 && self.pin_picker_open {
                let card_bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF6, 0xF6, 0xF8, 0xFF) };
                let sep_col = if dark { (255, 255, 255, 0x10) } else { (0, 0, 0, 0x09) };
                let all_apps = crate::launchpad::list_apps_with_icons();
                let q_low = self.pin_search.trim().to_lowercase();
                let apps: Vec<_> = if q_low.is_empty() {
                    all_apps.iter().collect()
                } else {
                    all_apps.iter().filter(|(n, _, _)| n.to_lowercase().contains(&q_low)).collect()
                };
                let total = apps.len().min(200);
                let pinned_in_list = all_apps.iter().filter(|(_, spec, _)| self.cfg.pinned.iter().any(|p| p.eq_ignore_ascii_case(spec))).count();

                // Header bar: Back button + Title + Segmented Grid/List toggle
                let back_w = 72.0;
                let bh = 28.0;
                let bhov = ui.hit(ID_PIN_CLOSE, x, y, back_w, bh);
                ui.fill(x, y, back_w, bh, 8.0, if bhov { if dark { white(0x22) } else { (0, 0, 0, 0x10) } } else { card_bg });
                ui.glyph(x + 14.0, y + bh / 2.0, '\u{E76B}', 10.5, fg(0xF0));
                ui.text_mid(x + 26.0, y + bh / 2.0, "Voltar", 12.0, 600, fg(0xF5), back_w - 30.0);

                // Segmented Grid / List toggle
                let seg_w = 128.0;
                let seg_x = x + pw - seg_w;
                ui.fill(seg_x, y, seg_w, bh, 8.0, card_bg);
                let half = (seg_w - 4.0) / 2.0;
                let g_sel = self.pin_picker_grid;
                let g_hov = ui.hit(ID_PIN_GRID, seg_x + 2.0, y + 2.0, half, bh - 4.0);
                let l_hov = ui.hit(ID_PIN_LIST, seg_x + 2.0 + half, y + 2.0, half, bh - 4.0);
                if g_sel {
                    ui.fill(seg_x + 2.0, y + 2.0, half, bh - 4.0, 6.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                } else if g_hov {
                    ui.fill(seg_x + 2.0, y + 2.0, half, bh - 4.0, 6.0, if dark { white(0x16) } else { (0, 0, 0, 0x08) });
                }
                if !g_sel {
                    ui.fill(seg_x + 2.0 + half, y + 2.0, half, bh - 4.0, 6.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                } else if l_hov {
                    ui.fill(seg_x + 2.0 + half, y + 2.0, half, bh - 4.0, 6.0, if dark { white(0x16) } else { (0, 0, 0, 0x08) });
                }
                ui.glyph(seg_x + 15.0, y + bh / 2.0, '\u{E80A}', 11.0, if g_sel { white(0xFF) } else { fg_muted(0xDC) });
                ui.text_mid(seg_x + 26.0, y + bh / 2.0, "Grade", 11.0, 600, if g_sel { white(0xFF) } else { fg_muted(0xDC) }, half - 26.0);
                ui.glyph(seg_x + half + 16.0, y + bh / 2.0, '\u{E8FD}', 11.0, if !g_sel { white(0xFF) } else { fg_muted(0xDC) });
                ui.text_mid(seg_x + half + 27.0, y + bh / 2.0, "Lista", 11.0, 600, if !g_sel { white(0xFF) } else { fg_muted(0xDC) }, half - 27.0);

                ui.text_mid(x + back_w + 10.0, y + bh / 2.0, "Programas instalados", 13.0, 600, fg(0xFA), pw - back_w - seg_w - 18.0);
                y += bh + 8.0;

                // Search bar inside the modal
                let sbh = 30.0;
                let s_hov = ui.hit(ID_PIN_SEARCH, x, y, pw - if self.pin_search.is_empty() { 0.0 } else { 28.0 }, sbh);
                ui.fill(x, y, pw, sbh, 8.0, card_bg);
                if self.pin_search_focus {
                    ui.outline(x, y, pw, sbh, 8.0, 1.5, (ACCENT.0, ACCENT.1, ACCENT.2, 230));
                } else if s_hov {
                    ui.outline(x, y, pw, sbh, 8.0, 1.0, if dark { white(0x2A) } else { (0, 0, 0, 0x16) });
                }
                ui.glyph(x + 15.0, y + sbh / 2.0, '\u{E721}', 12.0, fg_muted(0xCC));
                if self.pin_search.is_empty() {
                    ui.text_mid(x + 31.0, y + sbh / 2.0, "Buscar programa instalado…", 12.0, 400, fg_muted(0xAA), pw - 62.0);
                } else {
                    ui.text_mid(x + 31.0, y + sbh / 2.0, &self.pin_search, 12.0, 400, fg(0xFA), pw - 62.0);
                    let cx_btn = x + pw - 26.0;
                    if ui.hit(ID_PIN_SEARCH_CLEAR, cx_btn, y, 26.0, sbh) {
                        ui.circle(cx_btn + 13.0, y + sbh / 2.0, 9.0, if dark { white(0x20) } else { (0, 0, 0, 0x10) });
                    }
                    ui.glyph(cx_btn + 13.0, y + sbh / 2.0, '\u{E711}', 9.5, fg_muted(0xE0));
                }
                y += sbh + 8.0;

                let sub = if q_low.is_empty() {
                    format!("{pinned_in_list} de {} fixado(s) na Dock · clique para marcar ou desmarcar", all_apps.len())
                } else {
                    format!("{} resultado(s) para \"{}\" · {pinned_in_list} fixado(s)", apps.len(), self.pin_search.trim())
                };
                ui.text(x + 2.0, y, &sub, 11.0, 400, fg_muted(0xD8), pw - 4.0);
                y += 20.0;

                if all_apps.is_empty() {
                    ui.fill(x, y, pw, 64.0, 12.0, card_bg);
                    ui.text_mid(x + 16.0, y + 32.0, "Carregando programas instalados…", 12.5, 400, fg_muted(0xD8), pw - 32.0);
                    y += 74.0;
                } else if apps.is_empty() {
                    ui.fill(x, y, pw, 56.0, 12.0, card_bg);
                    ui.text_mid(x + 16.0, y + 28.0, "Nenhum programa encontrado com esse nome.", 12.0, 400, fg_muted(0xD8), pw - 32.0);
                    y += 66.0;
                } else if self.pin_picker_grid {
                    // Launchpad-style 4-column grid
                    let cols = 4usize;
                    let gap = 8.0;
                    let tile_w = (pw - gap * (cols as f32 - 1.0)) / cols as f32;
                    let tile_h = 84.0;
                    let rows = (total + cols - 1) / cols;
                    for (i, (name, spec, icon)) in apps.iter().take(total).enumerate() {
                        let col = i % cols;
                        let row = i / cols;
                        let tx = x + col as f32 * (tile_w + gap);
                        let ty = y + row as f32 * (tile_h + gap);
                        let hov = ui.hit(ID_PIN_APP + i as u32, tx, ty, tile_w, tile_h);
                        let pinned = self.cfg.pinned.iter().any(|p| p.eq_ignore_ascii_case(spec));
                        let bg = if pinned {
                            (ACCENT.0, ACCENT.1, ACCENT.2, if hov { 0x38 } else { 0x26 })
                        } else if hov {
                            if dark { white(0x18) } else { (0, 0, 0, 0x0A) }
                        } else {
                            card_bg
                        };
                        ui.fill(tx, ty, tile_w, tile_h, 12.0, bg);
                        if pinned {
                            ui.outline(tx, ty, tile_w, tile_h, 12.0, 1.5, (ACCENT.0, ACCENT.1, ACCENT.2, 0xDD));
                        }
                        let isz = 42.0;
                        let ix = tx + (tile_w - isz) / 2.0;
                        let iy = ty + 10.0;
                        if let Some(pm) = icon {
                            ui.image(pm, ix, iy, isz, isz);
                        } else {
                            ui.fill(ix, iy, isz, isz, 10.0, if dark { white(0x16) } else { (0, 0, 0, 0x0A) });
                            ui.glyph(ix + isz / 2.0, iy + isz / 2.0, '\u{E71D}', 18.0, fg_muted(0xB8));
                        }
                        if pinned {
                            let bx = tx + tile_w - 13.0;
                            let by = ty + 13.0;
                            ui.circle(bx, by, 8.5, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                            ui.glyph(bx, by, '\u{E73E}', 9.5, white(0xFF));
                        }
                        let nw = ui.text_w(name, 10.5, if pinned { 600 } else { 400 }).min(tile_w - 10.0);
                        ui.text_mid(tx + (tile_w - nw) / 2.0, ty + 66.0, name, 10.5, if pinned { 600 } else { 400 }, fg(if pinned { 0xFF } else { 0xE2 }), tile_w - 10.0);
                    }
                    y += rows as f32 * (tile_h + gap) + 12.0;
                } else {
                    // List mode with icons, checkboxes, and "Fixado" pill
                    let row_h = 38.0;
                    let card_h = total as f32 * row_h;
                    ui.fill(x, y, pw, card_h, 12.0, card_bg);
                    for (i, (name, spec, icon)) in apps.iter().take(total).enumerate() {
                        let ry = y + i as f32 * row_h;
                        let hov = ui.hit(ID_PIN_APP + i as u32, x, ry, pw, row_h);
                        if hov {
                            ui.fill(x + 4.0, ry + 2.0, pw - 8.0, row_h - 4.0, 8.0, if dark { white(0x16) } else { (0, 0, 0, 0x08) });
                        }
                        let pinned = self.cfg.pinned.iter().any(|p| p.eq_ignore_ascii_case(spec));
                        let cx = x + 18.0;
                        let cy = ry + row_h / 2.0;
                        if pinned {
                            ui.circle(cx, cy, 8.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                            ui.glyph(cx, cy, '\u{E73E}', 9.5, white(0xFF));
                        } else {
                            ui.outline(cx - 8.0, cy - 8.0, 16.0, 16.0, 8.0, 1.3, fg_muted(0x90));
                        }
                        let isz = 24.0;
                        let ix = x + 34.0;
                        if let Some(pm) = icon {
                            ui.image(pm, ix, cy - isz / 2.0, isz, isz);
                        } else {
                            ui.fill(ix, cy - isz / 2.0, isz, isz, 6.0, if dark { white(0x14) } else { (0, 0, 0, 0x08) });
                            ui.glyph(ix + isz / 2.0, cy, '\u{E71D}', 12.0, fg_muted(0xB8));
                        }
                        ui.text_mid(ix + isz + 10.0, cy, name, 12.5, if pinned { 600 } else { 400 }, fg(if pinned { 0xFA } else { 0xDC }), pw - 134.0);
                        if pinned {
                            ui.fill(x + pw - 62.0, cy - 9.0, 50.0, 18.0, 9.0, (ACCENT.0, ACCENT.1, ACCENT.2, 0x26));
                            ui.text_mid(x + pw - 54.0, cy, "Fixado", 10.0, 600, (ACCENT.0, ACCENT.1, ACCENT.2, 255), 40.0);
                        }
                        if i + 1 < total {
                            ui.fill(ix, ry + row_h - 0.5, pw - 46.0, 1.0, 0.0, sep_col);
                        }
                    }
                    y += card_h + 14.0;
                }
                final_end = y;
                return;
            }

            // Exact macOS Golden Gate Appearance hero card (Appearance thumbnails + Liquid Glass preview + real Tint Strength slider)
            if self.pane == 2 {
                let card_bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF6, 0xF6, 0xF8, 0xFF) };
                let card_border = if dark { (255, 255, 255, 0x0C) } else { (0, 0, 0, 0x05) };
                let inner_div = if dark { (255, 255, 255, 0x10) } else { (0, 0, 0, 0x09) };
                let ch = 228.0;
                ui.fill(x - 1.0, y - 1.0, pw + 2.0, ch + 2.0, 13.0, card_border);
                ui.fill(x, y, pw, ch, 12.0, card_bg);

                // Row 1: Appearance thumbnails (Light / Dark / Auto)
                ui.text_mid(x + 16.0, y + 44.0, t("Appearance"), 13.0, 500, fg(0xF5), 110.0);
                let tw = 64.0;
                let th = 44.0;
                let gap = 12.0;
                let tx0 = x + pw - 16.0 - (3.0 * tw + 2.0 * gap);
                let cur_app = self.cfg.appearance.as_str();
                let app_row = CHOICES.iter().position(|&k| k == Key::Appearance).unwrap() as u32;
                for (j, (code, label)) in [("light", "Claro"), ("dark", "Escuro"), ("auto", "Auto")].iter().enumerate() {
                    let tx = tx0 + j as f32 * (tw + gap);
                    let ty = y + 16.0;
                    let active = cur_app == *code;
                    let id_opt = ID_CHOICE + 10 * app_row + match *code { "light" => 1, "dark" => 2, _ => 0 };
                    ui.hit(id_opt, tx - 3.0, ty - 3.0, tw + 6.0, th + 24.0);
                    if active {
                        ui.fill(tx - 3.0, ty - 3.0, tw + 6.0, th + 6.0, 9.0, (ACCENT.0, ACCENT.1, ACCENT.2, 0xFF));
                    }
                    match *code {
                        "light" => {
                            ui.fill(tx, ty, tw, th, 7.0, (0xDC, 0xEB, 0xFC, 0xFF));
                            ui.fill(tx + 8.0, ty + 12.0, tw - 16.0, th - 12.0, 5.0, (255, 255, 255, 0xFF));
                            ui.circle(tx + 14.0, ty + 18.0, 2.0, (0xFF, 0x5F, 0x57, 0xFF));
                            ui.circle(tx + 20.0, ty + 18.0, 2.0, (0xFE, 0xBC, 0x2E, 0xFF));
                            ui.circle(tx + 26.0, ty + 18.0, 2.0, (0x28, 0xC8, 0x40, 0xFF));
                        }
                        "dark" => {
                            ui.fill(tx, ty, tw, th, 7.0, (0x1B, 0x1F, 0x2E, 0xFF));
                            ui.fill(tx + 8.0, ty + 12.0, tw - 16.0, th - 12.0, 5.0, (0x2C, 0x30, 0x3F, 0xFF));
                            ui.circle(tx + 14.0, ty + 18.0, 2.0, (0xFF, 0x5F, 0x57, 0xFF));
                            ui.circle(tx + 20.0, ty + 18.0, 2.0, (0xFE, 0xBC, 0x2E, 0xFF));
                            ui.circle(tx + 26.0, ty + 18.0, 2.0, (0x28, 0xC8, 0x40, 0xFF));
                        }
                        _ => {
                            ui.fill(tx, ty, tw / 2.0, th, 7.0, (0xDC, 0xEB, 0xFC, 0xFF));
                            ui.fill(tx + tw / 2.0 - 7.0, ty, 7.0, th, 0.0, (0xDC, 0xEB, 0xFC, 0xFF));
                            ui.fill(tx + tw / 2.0, ty, tw / 2.0, th, 7.0, (0x1B, 0x1F, 0x2E, 0xFF));
                            ui.fill(tx + tw / 2.0, ty, 7.0, th, 0.0, (0x1B, 0x1F, 0x2E, 0xFF));
                            ui.fill(tx + 8.0, ty + 12.0, tw / 2.0 - 8.0, th - 12.0, 4.0, (255, 255, 255, 0xFF));
                            ui.fill(tx + tw / 2.0 - 4.0, ty + 12.0, 4.0, th - 12.0, 0.0, (255, 255, 255, 0xFF));
                            ui.fill(tx + tw / 2.0, ty + 12.0, tw / 2.0 - 8.0, th - 12.0, 4.0, (0x2C, 0x30, 0x3F, 0xFF));
                            ui.fill(tx + tw / 2.0, ty + 12.0, 4.0, th - 12.0, 0.0, (0x2C, 0x30, 0x3F, 0xFF));
                            ui.circle(tx + 14.0, ty + 18.0, 2.0, (0xFF, 0x5F, 0x57, 0xFF));
                            ui.circle(tx + 20.0, ty + 18.0, 2.0, (0xFE, 0xBC, 0x2E, 0xFF));
                            ui.circle(tx + 26.0, ty + 18.0, 2.0, (0x28, 0xC8, 0x40, 0xFF));
                        }
                    }
                    let lw = ui.text_w(label, 11.0, if active { 600 } else { 400 });
                    ui.text(tx + (tw - lw) / 2.0, ty + th + 6.0, label, 11.0, if active { 600 } else { 400 }, if active { fg(0xFF) } else { fg_muted(0xE0) }, 0.0);
                }

                // Divider
                ui.fill(x + 16.0, y + 88.0, pw - 32.0, 1.0, 0.0, inner_div);

                // Row 2: Liquid Glass live preview banner + real glass strength slider
                ui.text(x + 16.0, y + 104.0, "Liquid Glass", 13.0, 500, fg(0xF5), 110.0);
                let px0 = x + pw - 16.0 - 216.0;
                let py0 = y + 104.0;
                let pbw = 216.0;
                let pbh = 68.0;
                ui.fill(px0, py0, pbw, pbh, 12.0, (0x5A, 0x9E, 0xDF, 0xFF));
                ui.fill(px0, py0 + 38.0, pbw, pbh - 38.0, 10.0, (0x3D, 0x7A, 0x42, 0xFF));
                ui.fill(px0, py0 + 35.0, pbw, 7.0, 3.0, (255, 255, 255, 0x2A));
                let ga = (0x55 as f32 + self.cfg.dock_tint_strength as f32 * 130.0).clamp(60.0, 220.0) as u8;
                let glass_pill = if dark { (0x1C, 0x1E, 0x24, ga) } else { (255, 255, 255, ga) };
                let pill_rim = if dark { (255, 255, 255, 0x3A) } else { (255, 255, 255, 0xA8) };
                let bar_y = py0 + 13.0;
                ui.fill(px0 + 10.0, bar_y + 1.5, 62.0, 26.0, 13.0, (0, 0, 0, 0x18));
                ui.fill(px0 + 10.0, bar_y, 62.0, 26.0, 13.0, glass_pill);
                ui.outline(px0 + 10.0, bar_y, 62.0, 26.0, 13.0, 0.8, pill_rim);
                ui.glyph(px0 + 26.0, bar_y + 13.0, '\u{E72D}', 11.0, fg(0xE0));
                ui.glyph(px0 + 52.0, bar_y + 13.0, '\u{E712}', 11.0, fg(0xE0));
                ui.fill(px0 + 80.0, bar_y + 1.5, 28.0, 26.0, 13.0, (0, 0, 0, 0x18));
                ui.fill(px0 + 80.0, bar_y, 28.0, 26.0, 13.0, glass_pill);
                ui.outline(px0 + 80.0, bar_y, 28.0, 26.0, 13.0, 0.8, pill_rim);
                ui.glyph(px0 + 94.0, bar_y + 13.0, '\u{E8C8}', 10.5, fg(0xE0));
                ui.fill(px0 + 116.0, bar_y + 1.5, 90.0, 26.0, 13.0, (0, 0, 0, 0x18));
                ui.fill(px0 + 116.0, bar_y, 90.0, 26.0, 13.0, glass_pill);
                ui.outline(px0 + 116.0, bar_y, 90.0, 26.0, 13.0, 0.8, pill_rim);
                ui.glyph(px0 + 130.0, bar_y + 13.0, '\u{E721}', 10.0, fg_muted(0xE0));
                ui.text_mid(px0 + 142.0, bar_y + 13.0, "Buscar", 10.5, 400, fg_muted(0xE0), 54.0);

                let frac = self.cfg.dock_tint_strength.clamp(0.0, 1.0) as f32;
                ui.fill(px0 - 18.0, py0 + pbh + 22.0, 12.0, 10.0, 3.0, if dark { (255, 255, 255, 0x26) } else { (0, 0, 0, 0x16) });
                ui.fill(px0 + pbw + 6.0, py0 + pbh + 22.0, 12.0, 10.0, 3.0, if dark { (255, 255, 255, 0x62) } else { (0, 0, 0, 0x42) });
                slider(ui, id_of(Key::DockTintStrength), px0, py0 + pbh + 18.0, pbw, frac);

                y += ch + 16.0;
            }

            // Polished mini-desktop Liquid Glass Dock preview card on the Dock page
            if self.pane == 0 {
                let ch = 82.0;
                // Sky + horizon desktop wallpaper background
                ui.fill(x, y, pw, ch, 14.0, if dark { (0x1B, 0x22, 0x36, 0xFF) } else { (0xC6, 0xDC, 0xF5, 0xFF) });
                ui.fill(x, y + 48.0, pw, ch - 48.0, 10.0, if dark { (0x12, 0x18, 0x27, 0xFF) } else { (0x98, 0xB8, 0xDE, 0xFF) });
                ui.fill(x, y + 46.0, pw, 6.0, 3.0, if dark { (255, 255, 255, 0x0A) } else { (255, 255, 255, 0x38) });
                ui.outline(x, y, pw, ch, 14.0, 0.9, if dark { (255, 255, 255, 0x1A) } else { (0, 0, 0, 0x10) });
                let base_sz = (self.cfg.icon_size as f32 * 0.44).clamp(18.0, 32.0);
                let mag_sz = (base_sz * (self.cfg.magnify as f32).clamp(1.0, 1.38)).min(38.0);
                let icon_ids: [(u8, (u8, u8, u8)); 5] = [
                    (0, (0x0A, 0x84, 0xFF)), // Finder-style Dock
                    (5, (0x30, 0xD1, 0x58)), // Safari/Displays
                    (6, (0xFF, 0x9F, 0x0A)), // Desktop
                    (8, (0xBF, 0x5A, 0xF2)), // Animation
                    (9, (0x8E, 0x8E, 0x93)), // Settings gear
                ];
                let gap = 9.0;
                let total_w: f32 = (0..5).map(|i| if i == 2 { mag_sz } else { base_sz }).sum::<f32>() + gap * 4.0 + 26.0;
                let pill_x = x + (pw - total_w) / 2.0;
                let pill_h = base_sz + 14.0;
                let pill_y = y + ch - pill_h - 8.0;
                let glass_rim = if dark { (255, 255, 255, 0x24) } else { (255, 255, 255, 0xCC) };
                let tint = self.cfg.dock_tint_rgba(dark).unwrap_or(if dark { (255, 255, 255, 0x26) } else { (255, 255, 255, 0x9E) });
                ui.fill(pill_x - 1.0, pill_y - 1.0, total_w + 2.0, pill_h + 2.0, (pill_h + 2.0) * 0.36, glass_rim);
                ui.fill(pill_x, pill_y, total_w, pill_h, pill_h * 0.36, tint);
                let mut ix = pill_x + 13.0;
                for (i, &(vec_id, rgb)) in icon_ids.iter().enumerate() {
                    let sz = if i == 2 { mag_sz } else { base_sz };
                    let iy = pill_y + pill_h - sz - 8.0;
                    ui.fill(ix, iy + 1.5, sz, sz, sz * 0.24, (0, 0, 0, 0x24));
                    draw_macos_icon(ui, vec_id, ix, iy, sz, rgb);
                    if i == 0 || i == 2 {
                        ui.circle(ix + sz / 2.0, pill_y + pill_h - 3.5, 1.5, if dark { white(0xD8) } else { (0, 0, 0, 0x55) });
                    }
                    ix += sz + gap;
                }
                y += ch + 14.0;
            }

            let query_low = self.search.trim().to_lowercase();
            let filtering = !query_low.is_empty();
            if filtering {
                let mut matched_groups: Vec<(&'static str, Vec<Row>)> = Vec::new();
                for p_idx in 0..PANES.len() {
                    let (p_title, _, _) = PANES[p_idx];
                    let mut rows_out = Vec::new();
                    for (g_title, rows) in pane_groups(p_idx, &self.cfg.clone()) {
                        for row in rows {
                            let label = match row {
                                Row::Switch(_, l) | Row::Slider(_, l, _, _) | Row::Choice(_, l, _) | Row::Menu(_, l, _) | Row::Swatches(_, l) => t(l),
                                Row::Dropdown(_) => t("Interface font"),
                                Row::Note(l) => t(l),
                            };
                            if label.to_lowercase().contains(&query_low) || t(p_title).to_lowercase().contains(&query_low) || t(g_title).to_lowercase().contains(&query_low) {
                                rows_out.push(row);
                            }
                        }
                    }
                    if !rows_out.is_empty() {
                        matched_groups.push((p_title, rows_out));
                    }
                }
                if matched_groups.is_empty() {
                    ui.text(x + 4.0, y + 8.0, "Nenhum ajuste encontrado.", 13.0, 400, fg_muted(0xE0), pw - 8.0);
                    y += 40.0;
                } else {
                    for (title, rows) in matched_groups {
                        y = self.group(ui, x, y, pw, title, &rows) + 14.0;
                    }
                }
            } else {
                for (title, rows) in pane_groups(self.pane, &self.cfg.clone()) {
                    y = self.group(ui, x, y, pw, title, &rows) + 16.0;
                }
            }
            let bw = (pw - 10.0) / 2.0;
            match self.pane {
                0 => {
                    // Button card to open the compact Launchpad/Apps-style installed programs picker (grid/list)
                    ui.text(x + 4.0, y, "FIXAR PROGRAMAS INSTALADOS NA DOCK", 11.0, 600, fg_muted(0xD8), pw - 8.0);
                    y += 18.0;
                    let card_bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF6, 0xF6, 0xF8, 0xFF) };
                    let bh = 54.0;
                    let hov = ui.hit(ID_PIN_OPEN, x, y, pw, bh);
                    ui.fill(x, y, pw, bh, 12.0, if hov { if dark { (0x2E, 0x30, 0x38, 0xF8) } else { (0xEE, 0xF0, 0xF5, 0xFF) } } else { card_bg });
                    if hov {
                        ui.outline(x, y, pw, bh, 12.0, 1.0, (ACCENT.0, ACCENT.1, ACCENT.2, 0x80));
                    }
                    ui.fill(x + 12.0, y + 11.0, 32.0, 32.0, 8.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                    ui.glyph(x + 28.0, y + 27.0, '\u{E80A}', 15.0, white(0xFF));
                    ui.text_mid(x + 54.0, y + 20.0, "Escolher programas na Dock", 13.0, 600, fg(0xFA), pw - 96.0);
                    let pcount = self.cfg.pinned.len();
                    let sub = format!("{pcount} fixado(s) · abrir em grade ou lista");
                    ui.text_mid(x + 54.0, y + 36.0, &sub, 11.0, 400, fg_muted(0xD8), pw - 96.0);
                    ui.glyph(x + pw - 20.0, y + bh / 2.0, '\u{E76C}', 11.5, fg_muted(0xB8));
                    y += bh + 14.0;
                }
                1 => {
                    // Visual miniature previews for the Dock Clock style (instead of text list)
                    ui.text(x + 4.0, y, "ESTILO DO RELÓGIO NA DOCK", 11.0, 600, fg_muted(0xD8), pw - 8.0);
                    y += 18.0;
                    let n = config::DOCK_CLOCKS.len();
                    let gap = 8.0;
                    let tw = (pw - gap * (n as f32 - 1.0)) / n as f32;
                    let th = 54.0;
                    for (i, &style) in config::DOCK_CLOCKS.iter().enumerate() {
                        let tx = x + i as f32 * (tw + gap);
                        let sel = self.cfg.dock_clock == style;
                        let hov = ui.hit(ID_DOCK_CLOCK_TILE + i as u32, tx, y, tw, th);
                        let bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF2, 0xF3, 0xF7, 0xFF) };
                        ui.fill(tx, y, tw, th, 10.0, bg);
                        if sel {
                            ui.outline(tx, y, tw, th, 10.0, 2.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                        } else if hov {
                            ui.outline(tx, y, tw, th, 10.0, 1.0, if dark { white(0x38) } else { (0, 0, 0, 0x24) });
                        }
                        let cx = tx + tw / 2.0;
                        let cy = y + th / 2.0;
                        if style == "off" {
                            ui.outline(cx - 10.0, cy - 10.0, 20.0, 20.0, 10.0, 1.6, fg_muted(0x88));
                            ui.line(cx - 7.0, cy + 7.0, cx + 7.0, cy - 7.0, 1.6, fg_muted(0x88));
                        } else if let Some(pv) = crate::dock_extras::clock_icon_ex(96, style, dark, self.cfg.dock_clock_show_text) {
                            let isz = 40.0;
                            ui.image_uncached(&pv, cx - isz / 2.0, cy - isz / 2.0, isz, isz);
                        }
                    }
                    y += th + 14.0;
                }
                2 => {
                    // GoldenGate 27 bundled wallpapers (2 light, 2 dark)
                    ui.text(x + 4.0, y, &t("Wallpapers").to_uppercase(), 11.0, 600, fg_muted(0xD8), pw - 8.0);
                    y += 18.0;
                    let gap = 10.0;
                    let tw = (pw - gap) / 2.0;
                    let th = (tw * 0.56).round();
                    for (i, &(_, label, is_dark, _)) in crate::tahoe_pack::WALLPAPERS.iter().enumerate() {
                        let col = (i % 2) as f32;
                        let row = (i / 2) as f32;
                        let tx = x + col * (tw + gap);
                        let ty = y + row * (th + 24.0);
                        let hov = ui.hit(ID_WALLPAPER_TILE + i as u32, tx, ty, tw, th + 18.0);
                        let bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF2, 0xF3, 0xF7, 0xFF) };
                        ui.fill(tx, ty, tw, th, 10.0, bg);
                        if let Some(img) = crate::tahoe_pack::wallpaper_thumb(i) {
                            ui.image(&img, tx + 2.0, ty + 2.0, tw - 4.0, th - 4.0);
                        }
                        if hov {
                            ui.outline(tx, ty, tw, th, 10.0, 2.0, (ACCENT.0, ACCENT.1, ACCENT.2, 255));
                        } else {
                            ui.outline(tx, ty, tw, th, 10.0, 1.0, if dark { white(0x28) } else { (0, 0, 0, 0x1A) });
                        }
                        let mode_lbl = if is_dark { t("Dark") } else { t("Light") };
                        ui.text(tx + 2.0, ty + th + 4.0, &format!("{} · {mode_lbl}", t(label)), 11.0, 500, fg(0xE8), tw - 4.0);
                    }
                    y += 2.0 * (th + 24.0) + 8.0;
                }
                4 => {
                    // Horizontal icon-only drag & drop strip for Menu Bar status icons
                    ui.text(x + 4.0, y, "ARRASTE OS ÍCONES PARA REORDENAR", 11.0, 600, fg_muted(0xD8), pw - 8.0);
                    y += 18.0;
                    let card_bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF6, 0xF6, 0xF8, 0xFF) };
                    let order = self.cfg.menu_status_order.clone();
                    let n = order.len().max(1);
                    let pad = 8.0;
                    let chip_gap = 6.0;
                    let chip_w = ((pw - pad * 2.0 - chip_gap * (n as f32 - 1.0)) / n as f32).max(26.0);
                    let strip_h = 46.0;
                    self.status_strip = Some((x, pad, chip_w, chip_gap));
                    ui.fill(x, y, pw, strip_h, 12.0, card_bg);
                    let flash_idx = self.status_flash.and_then(|(idx, at)| if at.elapsed().as_millis() < 420 { Some(idx) } else { None });
                    for (idx, key) in order.iter().enumerate() {
                        let cx = x + pad + idx as f32 * (chip_w + chip_gap);
                        let cy = y + 7.0;
                        let ch = 32.0;
                        let hov = ui.hit(ID_STATUS_ITEM + idx as u32, cx, cy, chip_w, ch);
                        let active = flash_idx == Some(idx) || self.status_drag == Some(idx);
                        let cbg = if active {
                            (ACCENT.0, ACCENT.1, ACCENT.2, 0x3A)
                        } else if hov {
                            if dark { white(0x22) } else { (0, 0, 0, 0x12) }
                        } else {
                            if dark { white(0x10) } else { (0, 0, 0, 0x06) }
                        };
                        ui.fill(cx, cy, chip_w, ch, 8.0, cbg);
                        if active {
                            ui.outline(cx, cy, chip_w, ch, 8.0, 1.4, (ACCENT.0, ACCENT.1, ACCENT.2, 230));
                        }
                        let glyph = match key.as_str() {
                            "chevron" => '\u{E70E}',
                            "ai" => '\u{E945}',
                            "battery" => '\u{E83F}',
                            "net" => '\u{E701}',
                            "bt" => '\u{E702}',
                            "apps" => '\u{E71D}',
                            "search" => '\u{E721}',
                            "cc" => '\u{E9E9}',
                            "update" => '\u{E896}',
                            "clock" => '\u{E823}',
                            "notif" => '\u{EA8F}',
                            _ => '\u{E712}',
                        };
                        ui.glyph(cx + chip_w / 2.0, cy + ch / 2.0, glyph, 14.0, fg(0xF5));
                    }
                    y += strip_h + 14.0;
                }
                6 => {
                    button(ui, ID_WIDGETS, x, y, pw, t("Edit Widgets…"), false);
                    y += 40.0;
                }
                7 => {
                    // Consume a newly captured key combination from the low-level hook.
                    if let Some(idx) = self.remap_capture {
                        if let Some((vk, mods, label)) = crate::winkey::take_captured() {
                            if idx < self.cfg.key_remaps.len() {
                                self.cfg.key_remaps[idx].vk = vk;
                                self.cfg.key_remaps[idx].mods = mods;
                                self.cfg.key_remaps[idx].key = label;
                                self.cfg.save();
                                push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                            }
                            self.remap_capture = None;
                        } else if !crate::winkey::is_capturing() {
                            // User hit Esc to cancel capture.
                            self.remap_capture = None;
                        }
                    }

                    ui.text(x + 6.0, y, "ATALHOS PERSONALIZADOS (AUTOHOTKEY NATIVO)", 10.5, 600, fg_muted(0x90), pw - 12.0);
                    y += 18.0;
                    y += ui.text_wrap(
                        x + 6.0,
                        y,
                        "Intercepta qualquer tecla ou atalho (ex.: Win+E ou botão extra do teclado Dell) e executa outra ação. Vale somente enquanto o Golden Glass estiver rodando.",
                        11.0,
                        400,
                        fg_muted(0xC0),
                        pw - 12.0,
                    ) + 8.0;

                    if !self.cfg.key_remaps.is_empty() {
                        let mut card_h = 0.0;
                        for r in &self.cfg.key_remaps {
                            card_h += if r.action == "custom" { 74.0 } else { 40.0 };
                        }
                        let card_bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xF6, 0xF6, 0xF8, 0xFF) };
                        let card_bdr = if dark { (255, 255, 255, 0x16) } else { (0, 0, 0, 0x12) };
                        let sep_col = if dark { (255, 255, 255, 0x12) } else { (0, 0, 0, 0x0A) };
                        ui.fill(x, y, pw, card_h, GROUP_R, card_bg);
                        ui.outline(x, y, pw, card_h, GROUP_R, 1.0, card_bdr);

                        let mut ry = y;
                        let count = self.cfg.key_remaps.len();
                        for i in 0..count {
                            let r = self.cfg.key_remaps[i].clone();
                            let row_h = if r.action == "custom" { 74.0 } else { 40.0 };
                            let cy = ry + 20.0;

                            // On/Off switch
                            ui.switch(ID_REMAP_TOGGLE + i as u32, x + 10.0, cy - 9.0, r.enabled);

                            // Key capture button
                            let cap_x = x + 54.0;
                            let cap_w = 128.0;
                            let capturing_this = self.remap_capture == Some(i);
                            let cap_hov = ui.hit(ID_REMAP_CAPTURE + i as u32, cap_x, cy - 12.0, cap_w, 24.0);
                            let cap_fill = if capturing_this {
                                (ACCENT.0, ACCENT.1, ACCENT.2, 235)
                            } else if cap_hov {
                                if dark { white(0x28) } else { (0, 0, 0, 0x13) }
                            } else {
                                if dark { white(0x18) } else { (0, 0, 0, 0x09) }
                            };
                            ui.fill(cap_x, cy - 12.0, cap_w, 24.0, 6.0, cap_fill);
                            let cap_txt = if capturing_this {
                                "Pressione…"
                            } else if r.key.is_empty() {
                                "Capturar tecla…"
                            } else {
                                &r.key
                            };
                            let cap_fg = if capturing_this {
                                white(255)
                            } else if r.key.is_empty() {
                                fg_muted(0xA0)
                            } else {
                                fg(0xF5)
                            };
                            ui.text_mid(cap_x + 8.0, cy, cap_txt, 11.5, 500, cap_fg, cap_w - 16.0);

                            // Arrow
                            ui.text_mid(cap_x + cap_w + 6.0, cy, "→", 12.0, 500, fg_muted(0xA0), 0.0);

                            // Action dropdown button
                            let act_x = cap_x + cap_w + 22.0;
                            let del_w = 24.0;
                            let act_w = (pw - (act_x - x) - del_w - 14.0).max(96.0);
                            let act_hov = ui.hit(ID_REMAP_ACTION + i as u32, act_x, cy - 12.0, act_w, 24.0);
                            ui.fill(
                                act_x,
                                cy - 12.0,
                                act_w,
                                24.0,
                                6.0,
                                if act_hov {
                                    if dark { white(0x28) } else { (0, 0, 0, 0x13) }
                                } else {
                                    if dark { white(0x18) } else { (0, 0, 0, 0x09) }
                                },
                            );
                            let act_lbl = config::remap_action_label(&r.action);
                            ui.text_mid(act_x + 8.0, cy, act_lbl, 11.5, 500, fg(0xF0), act_w - 24.0);
                            ui.text_mid(act_x + act_w - 15.0, cy, "▾", 10.5, 500, fg_muted(0xB0), 0.0);

                            // Delete button
                            let del_x = x + pw - del_w - 8.0;
                            let del_hov = ui.hit(ID_REMAP_DEL + i as u32, del_x, cy - 12.0, del_w, 24.0);
                            if del_hov {
                                ui.fill(del_x, cy - 12.0, del_w, 24.0, 6.0, (0xE5, 0x3E, 0x36, 0x30));
                            }
                            ui.text_mid(del_x + 7.5, cy - 0.5, "×", 14.0, 600, if del_hov { (0xFF, 0x55, 0x4E, 255) } else { fg_muted(0x90) }, 0.0);

                            // Optional target path/command row when action == "custom"
                            if r.action == "custom" {
                                let ty = ry + 41.0;
                                let tx = x + 54.0;
                                let br_w = 28.0;
                                let tw = (pw - 54.0 - br_w - 14.0).max(80.0);
                                let focused = self.remap_focus == Some(i);
                                let _hov_t = ui.hit(ID_REMAP_TARGET + i as u32, tx, ty, tw, 24.0);
                                ui.fill(tx, ty, tw, 24.0, 6.0, if dark { white(0x14) } else { (0, 0, 0, 0x07) });
                                ui.outline(
                                    tx,
                                    ty,
                                    tw,
                                    24.0,
                                    6.0,
                                    if focused { 1.4 } else { 0.8 },
                                    if focused { (ACCENT.0, ACCENT.1, ACCENT.2, 230) } else { card_bdr },
                                );
                                let t_txt = if r.target.is_empty() && !focused {
                                    "Caminho (.exe), URL ou comando…"
                                } else {
                                    &r.target
                                };
                                let t_fg = if r.target.is_empty() && !focused { fg_muted(0x90) } else { fg(0xF0) };
                                ui.text_mid(tx + 8.0, ty + 12.0, t_txt, 11.0, 400, t_fg, tw - 16.0);

                                let br_x = tx + tw + 6.0;
                                let br_hov = ui.hit(ID_REMAP_BROWSE + i as u32, br_x, ty, br_w, 24.0);
                                ui.fill(
                                    br_x,
                                    ty,
                                    br_w,
                                    24.0,
                                    6.0,
                                    if br_hov {
                                        if dark { white(0x28) } else { (0, 0, 0, 0x13) }
                                    } else {
                                        if dark { white(0x18) } else { (0, 0, 0, 0x09) }
                                    },
                                );
                                ui.text_mid(br_x + 8.0, ty + 11.0, "…", 13.0, 600, fg(0xE0), 0.0);
                            }

                            if i + 1 < count {
                                ui.fill(x + 12.0, ry + row_h - 0.5, pw - 24.0, 1.0, 0.0, sep_col);
                            }
                            ry += row_h;
                        }
                        y += card_h + 10.0;
                    }

                    let has_win_e = self.cfg.key_remaps.iter().any(|r| r.vk == 0x45 && r.mods == crate::winkey::MOD_WIN);
                    button(ui, ID_REMAP_ADD, x, y, bw, "+ Adicionar atalho", true);
                    if !has_win_e {
                        button(ui, ID_REMAP_PRESET_FINDER, x + bw + 10.0, y, bw, "+ Win+E → Finder", false);
                    }
                    y += 40.0;
                }
                8 => {
                    button(ui, ID_RESET, x, y, bw, t("Reset Animations"), false);
                    y += 40.0;
                }
                9 => {
                    y += ui.text_wrap(x + 4.0, y, t("Changes apply right away and are saved to config.json."), 11.5, 400, fg_muted(0xD8), pw - 8.0) + 10.0;
                    button(ui, ID_RESTART, x, y, bw, "Reiniciar Golden Glass", due);
                    button(ui, ID_CONFIG, x + bw + 10.0, y, bw, t("Open config.json"), false);
                    y += 40.0;
                    button(ui, ID_EXPORT, x, y, bw, "Exportar config…", false);
                    button(ui, ID_IMPORT, x + bw + 10.0, y, bw, "Importar config…", false);
                    y += 40.0;
                    if let Some(msg) = &self.status_msg {
                        y += ui.text_wrap(x + 4.0, y, msg, 11.5, 500, (ACCENT.0, ACCENT.1, ACCENT.2, 255), pw - 8.0) + 8.0;
                    }
                    if self.confirm_reset {
                        button_red(ui, ID_RESET_ALL, x, y, bw, t("Click again to reset"));
                    } else {
                        button(ui, ID_RESET_ALL, x, y, bw, t("Reset to Defaults"), false);
                    }
                    y += 40.0;
                }
                _ => {}
            }
            final_end = y;
        });

        let content_h = (final_end + self.scroll) - view_y;
        self.max_scroll = (content_h - view_h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, self.max_scroll);

        // Ultra-slim macOS overlay scrollbar thumb when content overflows
        if self.max_scroll > 0.0 {
            let thumb_h = (view_h * (view_h / content_h.max(1.0))).clamp(28.0, view_h - 16.0);
            let frac = (self.scroll / self.max_scroll).clamp(0.0, 1.0);
            let thumb_y = view_y + 4.0 + frac * (view_h - thumb_h - 8.0);
            ui.fill(x + pw + 7.0, thumb_y, 3.5, thumb_h, 1.75, if dark { (255, 255, 255, 0x36) } else { (0, 0, 0, 0x1E) });
        }

        bottom
    }

    fn press(&mut self, id: u32, fx: f32) {
        if (ID_STATUS_ITEM..ID_STATUS_ITEM + 20).contains(&id) {
            let idx = (id - ID_STATUS_ITEM) as usize;
            if idx < self.cfg.menu_status_order.len() {
                self.status_drag = Some(idx);
            }
            return;
        }
        self.slide(id, fx, false);
    }

    fn drag(&mut self, id: u32, fx: f32) {
        if !(ID_STATUS_ITEM..ID_STATUS_ITEM + 20).contains(&id) {
            self.slide(id, fx, false);
        }
    }

    fn drag_xy(&mut self, id: u32, fx: f32, x: f32, _y: f32) {
        if (ID_STATUS_ITEM..ID_STATUS_ITEM + 20).contains(&id) {
            if let (Some(cur), Some((strip_x, pad, chip_w, chip_gap))) = (self.status_drag, self.status_strip) {
                let len = self.cfg.menu_status_order.len();
                if len > 1 {
                    let step = (chip_w + chip_gap).max(1.0);
                    let rel = (x - (strip_x + pad)) / step;
                    let desired = (rel.floor() as isize).clamp(0, (len - 1) as isize) as usize;
                    if desired != cur {
                        let item = self.cfg.menu_status_order.remove(cur);
                        self.cfg.menu_status_order.insert(desired, item);
                        self.status_drag = Some(desired);
                        self.status_flash = Some((desired, std::time::Instant::now()));
                        self.cfg.save();
                        push(Ev::Settings(Change::SyncStatusOrder(self.cfg.menu_status_order.clone())));
                    }
                }
            }
            return;
        }
        self.slide(id, fx, false);
    }

    fn release(&mut self, id: u32, fx: f32) {
        if (ID_STATUS_ITEM..ID_STATUS_ITEM + 20).contains(&id) {
            if self.status_drag.take().is_some() {
                self.cfg.save();
                push(Ev::Settings(Change::SyncStatusOrder(self.cfg.menu_status_order.clone())));
            }
            return;
        }
        self.slide(id, fx, true);
    }

    fn click_at(&mut self, id: u32, fx: f32, owner: HWND, anchor: (i32, i32)) -> Cmd {
        let (key, options): (Key, Vec<&str>) = match id {
            ID_LANGUAGE => (Key::Language, LANGUAGES.iter().map(|&(_, name)| t(name)).collect()),
            ID_DOCK_POS => (Key::DockPosition, POS_NAMES.iter().copied().map(t).collect()),
            ID_FONT => (Key::InterfaceFont, (0..crate::gfx::interface_fonts().len()).map(font_name).collect()),
            ID_CLOCK_FMT => (Key::MenuClockFormat, CLOCK_FMT_NAMES.to_vec()),
            ID_SEASONAL => (Key::Seasonal, SEASON_NAMES.to_vec()),
            ID_EXPORT => {
                if let Some(path) = pick_config_file(owner, true) {
                    self.status_msg = Some(match self.cfg.export_to(&path) {
                        Ok(()) => format!("Backup salvo em {path}"),
                        Err(e) => format!("Erro ao exportar: {e}"),
                    });
                }
                return Cmd::None;
            }
            id if (ID_REMAP_ACTION..ID_REMAP_ACTION + 32).contains(&id) => {
                let idx = (id - ID_REMAP_ACTION) as usize;
                if idx < self.cfg.key_remaps.len() {
                    let cur = self.cfg.key_remaps[idx].action.clone();
                    unsafe {
                        let Ok(menu) = CreatePopupMenu() else { return Cmd::None };
                        for (i, &(act_id, label)) in config::REMAP_ACTIONS.iter().enumerate() {
                            let w = crate::shell::wide(label);
                            let flags = if act_id == cur { MF_STRING | MF_CHECKED } else { MF_STRING };
                            let _ = AppendMenuW(menu, flags, i + 1, PCWSTR(w.as_ptr()));
                        }
                        let pick = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, anchor.0, anchor.1, 0, owner, None).0;
                        let _ = DestroyMenu(menu);
                        if pick > 0 {
                            if let Some(&(act_id, _)) = config::REMAP_ACTIONS.get((pick - 1) as usize) {
                                self.cfg.key_remaps[idx].action = act_id.into();
                                if act_id == "custom" {
                                    self.remap_focus = Some(idx);
                                } else if self.remap_focus == Some(idx) {
                                    self.remap_focus = None;
                                }
                                self.cfg.save();
                                push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                            }
                        }
                    }
                }
                return Cmd::None;
            }
            id if (ID_REMAP_BROWSE..ID_REMAP_BROWSE + 32).contains(&id) => {
                let idx = (id - ID_REMAP_BROWSE) as usize;
                if idx < self.cfg.key_remaps.len() {
                    if let Some(path) = pick_app_file(owner) {
                        self.cfg.key_remaps[idx].target = path;
                        self.cfg.save();
                        push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                    }
                }
                return Cmd::None;
            }
            ID_IMPORT => {
                if let Some(path) = pick_config_file(owner, false) {
                    match Config::import_from(&path) {
                        Some(new_cfg) => {
                            self.cfg = new_cfg;
                            self.status_msg = Some("Configuração importada! Clique em Reiniciar Golden Glass para aplicar tudo.".into());
                        }
                        None => {
                            self.status_msg = Some("Arquivo inválido ou ilegível.".into());
                        }
                    }
                }
                return Cmd::None;
            }
            _ if id == ID_CHOICE + 10 * CHOICES.iter().position(|&k| k == Key::DockTintColor).unwrap() as u32 + TINT_CUSTOM as u32 => {
                if let Some(rgb) = pick_colour(owner, config::tint_rgb(&self.cfg.dock_tint_color).unwrap_or((10, 132, 255))) {
                    self.set(Key::DockTintColor, CUSTOM_RGB + ((rgb.0 as u32) << 16 | (rgb.1 as u32) << 8 | rgb.2 as u32) as f64, true);
                }
                return Cmd::None;
            }
            _ => return self.click(id, fx),
        };
        let selected = self.value(key) as usize;
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return Cmd::None };
            for (index, name) in options.iter().enumerate() {
                let label = crate::shell::wide(name);
                let flags = if index == selected { MF_STRING | MF_CHECKED } else { MF_STRING };
                if AppendMenuW(menu, flags, index + 1, PCWSTR(label.as_ptr())).is_err() {
                    let _ = DestroyMenu(menu);
                    return Cmd::None;
                }
            }
            let mut flags = TPM_RETURNCMD | TPM_NONOTIFY;
            let mut y = anchor.1;
            if id == ID_FONT {
                let dpi = GetDpiForWindow(owner).max(96);
                let monitor = MonitorFromPoint(POINT { x: anchor.0, y }, MONITOR_DEFAULTTONEAREST);
                let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                let height = if GetMonitorInfoW(monitor, &mut mi).as_bool() {
                    let (edge, height, upwards) = font_menu_layout(y, mi.rcWork.top, mi.rcWork.bottom, dpi);
                    y = edge;
                    if upwards { flags |= TPM_BOTTOMALIGN; }
                    height
                } else {
                    280 * dpi / 96
                };
                let info = MENUINFO { cbSize: std::mem::size_of::<MENUINFO>() as u32, fMask: MIM_MAXHEIGHT, cyMax: height, ..Default::default() };
                if SetMenuInfo(menu, &info).is_err() {
                    let _ = DestroyMenu(menu);
                    return Cmd::None;
                }
            }
            let choice = TrackPopupMenu(menu, flags, anchor.0, y, 0, owner, None).0;
            let _ = DestroyMenu(menu);
            if choice > 0 {
                self.set(key, (choice - 1) as f64, true);
            }
        }
        Cmd::None
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        // a second click on Reset to Defaults confirms it; anything else in between cancels
        let confirming = std::mem::take(&mut self.confirm_reset);
        match id {
            ID_RESET_ALL if !confirming => self.confirm_reset = true,
            ID_RESET_ALL => {
                for (k, v) in defaults_differing(&self.cfg) {
                    apply(&mut self.cfg, k, v);
                }
                crate::i18n::set(&self.cfg.language);
                push(Ev::Settings(Change::ResetAll));
            }
            ID_CLOSE => {
                if self.wizard_mode {
                    push(Ev::FinishSetup);
                }
                return Cmd::Close;
            }
            ID_WIZ_PREV => {
                if self.pane > 0 {
                    self.pane -= 1;
                    self.scroll = 0.0;
                    if self.remap_capture.take().is_some() {
                        crate::winkey::stop_capture();
                    }
                    self.remap_focus = None;
                }
            }
            ID_WIZ_SKIP => {
                self.wizard_mode = false;
                push(Ev::FinishSetup);
            }
            ID_WIZ_NEXT => {
                if self.pane + 1 < PANES.len() {
                    self.pane += 1;
                    self.scroll = 0.0;
                    if self.remap_capture.take().is_some() {
                        crate::winkey::stop_capture();
                    }
                    self.remap_focus = None;
                } else {
                    self.wizard_mode = false;
                    push(Ev::FinishSetup);
                    return Cmd::Close;
                }
            }
            ID_MIN => return Cmd::Minimize,
            ID_ZOOM => return Cmd::Zoom,
            ID_SEARCH => {
                self.search_focus = true;
            }
            ID_SEARCH_CLEAR => {
                self.search.clear();
                self.search_focus = false;
            }
            ID_BACK => {
                if let Some(prev) = self.back_stack.pop() {
                    self.fwd_stack.push(self.pane);
                    self.pane = prev;
                    self.scroll = 0.0;
                }
            }
            ID_FWD => {
                if let Some(next) = self.fwd_stack.pop() {
                    self.back_stack.push(self.pane);
                    self.pane = next;
                    self.scroll = 0.0;
                    self.pin_picker_open = false;
                }
            }
            ID_RESTART => push(Ev::Settings(Change::Restart)),
            ID_REMAP_ADD => {
                if self.cfg.key_remaps.len() < 32 {
                    self.cfg.key_remaps.push(config::KeyRemap::default());
                    let idx = self.cfg.key_remaps.len() - 1;
                    self.remap_capture = Some(idx);
                    self.remap_focus = None;
                    crate::winkey::start_capture();
                    self.cfg.save();
                    push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                }
            }
            ID_REMAP_PRESET_FINDER => {
                if self.cfg.key_remaps.len() < 32 {
                    self.cfg.key_remaps.push(config::KeyRemap {
                        enabled: true,
                        key: "Win+E".into(),
                        vk: 0x45,
                        mods: crate::winkey::MOD_WIN,
                        action: "explorer".into(),
                        target: String::new(),
                    });
                    self.cfg.save();
                    push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                }
            }
            ID_PIN_OPEN => {
                crate::launchpad::refresh();
                self.pin_picker_open = true;
                self.pin_search.clear();
                self.pin_search_focus = true;
                self.search_focus = false;
                self.scroll = 0.0;
            }
            ID_PIN_CLOSE => {
                self.pin_picker_open = false;
                self.pin_search_focus = false;
                self.scroll = 0.0;
            }
            ID_PIN_SEARCH => {
                self.pin_search_focus = true;
                self.search_focus = false;
            }
            ID_PIN_SEARCH_CLEAR => {
                self.pin_search.clear();
                self.pin_search_focus = true;
                self.scroll = 0.0;
            }
            ID_PIN_GRID => {
                self.pin_picker_grid = true;
                self.scroll = 0.0;
            }
            ID_PIN_LIST => {
                self.pin_picker_grid = false;
                self.scroll = 0.0;
            }
            id if (ID_PIN_APP..ID_PIN_APP + 200).contains(&id) => {
                let idx = (id - ID_PIN_APP) as usize;
                let all_apps = crate::launchpad::list_apps();
                let q_low = self.pin_search.trim().to_lowercase();
                let spec_opt = if q_low.is_empty() {
                    all_apps.get(idx).map(|(_, s)| s.clone())
                } else {
                    all_apps
                        .iter()
                        .filter(|(n, _)| n.to_lowercase().contains(&q_low))
                        .nth(idx)
                        .map(|(_, s)| s.clone())
                };
                if let Some(spec) = spec_opt {
                    if let Some(pos) = self.cfg.pinned.iter().position(|p| p.eq_ignore_ascii_case(&spec)) {
                        self.cfg.pinned.remove(pos);
                    } else {
                        self.cfg.pinned.push(spec);
                    }
                    self.cfg.save();
                    push(Ev::Settings(Change::SyncPinned(self.cfg.pinned.clone())));
                }
            }
            id if (ID_REMAP_TOGGLE..ID_REMAP_TOGGLE + 32).contains(&id) => {
                let idx = (id - ID_REMAP_TOGGLE) as usize;
                if idx < self.cfg.key_remaps.len() {
                    self.cfg.key_remaps[idx].enabled = !self.cfg.key_remaps[idx].enabled;
                    self.cfg.save();
                    push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                }
            }
            id if (ID_REMAP_CAPTURE..ID_REMAP_CAPTURE + 32).contains(&id) => {
                let idx = (id - ID_REMAP_CAPTURE) as usize;
                if idx < self.cfg.key_remaps.len() {
                    self.remap_focus = None;
                    if self.remap_capture == Some(idx) {
                        self.remap_capture = None;
                        crate::winkey::stop_capture();
                    } else {
                        self.remap_capture = Some(idx);
                        crate::winkey::start_capture();
                    }
                }
            }
            id if (ID_REMAP_TARGET..ID_REMAP_TARGET + 32).contains(&id) => {
                let idx = (id - ID_REMAP_TARGET) as usize;
                if idx < self.cfg.key_remaps.len() {
                    self.remap_capture = None;
                    crate::winkey::stop_capture();
                    self.remap_focus = Some(idx);
                    self.search_focus = false;
                }
            }
            id if (ID_REMAP_DEL..ID_REMAP_DEL + 32).contains(&id) => {
                let idx = (id - ID_REMAP_DEL) as usize;
                if idx < self.cfg.key_remaps.len() {
                    if self.remap_capture == Some(idx) {
                        self.remap_capture = None;
                        crate::winkey::stop_capture();
                    }
                    self.remap_focus = None;
                    self.cfg.key_remaps.remove(idx);
                    self.cfg.save();
                    push(Ev::Settings(Change::SyncRemaps(self.cfg.key_remaps.clone())));
                }
            }
            id if (ID_DOCK_CLOCK_TILE..ID_DOCK_CLOCK_TILE + 6).contains(&id) => {
                let idx = (id - ID_DOCK_CLOCK_TILE) as usize;
                self.set(Key::DockClock, idx as f64, true);
            }
            id if (ID_WALLPAPER_TILE..ID_WALLPAPER_TILE + 4).contains(&id) => {
                let idx = (id - ID_WALLPAPER_TILE) as usize;
                if crate::tahoe_pack::apply_wallpaper(idx) {
                    self.status_msg = Some(format!("{} ✓", t(crate::tahoe_pack::WALLPAPERS[idx].1)));
                }
            }
            id if (ID_STATUS_ITEM..ID_STATUS_ITEM + 20).contains(&id) => {
                // Drag-only reordering: a plain click must never randomly swap icons.
            }
            _ if (ID_PANE..ID_PANE + PANES.len() as u32).contains(&id) => {
                let next = (id - ID_PANE) as usize;
                if next != self.pane {
                    self.back_stack.push(self.pane);
                    self.fwd_stack.clear();
                    self.pane = next;
                    self.scroll = 0.0;
                    self.pin_picker_open = false;
                    if self.remap_capture.take().is_some() {
                        crate::winkey::stop_capture();
                    }
                    self.remap_focus = None;
                }
                self.search_focus = false;
            }
            ID_CONFIG => push(Ev::Settings(Change::OpenConfig)),
            ID_WIDGETS => push(Ev::Settings(Change::EditWidgets(usize::MAX))),
            ID_RESET => {
                reset_animations(&mut self.cfg);
                push(Ev::Settings(Change::ResetAnimations));
            }
            _ if (ID_CHOICE..ID_CHOICE + 10 * CHOICES.len() as u32).contains(&id) => {
                let offset = id - ID_CHOICE;
                self.set(CHOICES[(offset / 10) as usize], (offset % 10) as f64, true)
            }
            _ => {
                if let Some(k) = Self::key_of(id).filter(|&k| Self::range(k).is_none()) {
                    let v = if self.value(k) >= 0.5 { 0.0 } else { 1.0 };
                    self.set(k, v, true);
                }
            }
        }
        Cmd::None
    }
}

/// Native Windows file dialog to export (save=true) or import (save=false) config.json.
fn pick_app_file(owner: HWND) -> Option<String> {
    use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    let filter: Vec<u16> = "Apps (*.exe;*.lnk;*.bat;*.cmd)\0*.exe;*.lnk;*.bat;*.cmd\0All Files (*.*)\0*.*\0\0".encode_utf16().collect();
    let mut buf = vec![0u16; 1024];
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    unsafe { GetOpenFileNameW(&mut ofn) }.as_bool().then(|| {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    })
}

fn pick_config_file(owner: HWND, save: bool) -> Option<String> {
    use windows::Win32::UI::Controls::Dialogs::{GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW};
    let filter: Vec<u16> = "JSON (*.json)\0*.json\0All Files (*.*)\0*.*\0\0".encode_utf16().collect();
    let mut buf = vec![0u16; 1024];
    if save {
        let def: Vec<u16> = "golden-glass-config.json".encode_utf16().collect();
        buf[..def.len()].copy_from_slice(&def);
    }
    let ext: Vec<u16> = "json\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrDefExt: PCWSTR(ext.as_ptr()),
        Flags: if save { OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST } else { OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST },
        ..Default::default()
    };
    let ok = unsafe { if save { GetSaveFileNameW(&mut ofn) } else { GetOpenFileNameW(&mut ofn) } };
    ok.as_bool().then(|| {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    })
}

/// The Windows colour picker, opened on `start`; the picked colour, or None when cancelled.
fn pick_colour(owner: HWND, start: (u8, u8, u8)) -> Option<(u8, u8, u8)> {
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::UI::Controls::Dialogs::{ChooseColorW, CHOOSECOLORW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT};
    thread_local! {
        // the picker's 16 custom colour slots, kept while MacDock runs
        static SLOTS: std::cell::RefCell<[COLORREF; 16]> = const { std::cell::RefCell::new([COLORREF(0xFFFFFF); 16]) };
    }
    let bgr = |(r, g, b): (u8, u8, u8)| COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16);
    SLOTS.with(|slots| {
        let mut slots = slots.borrow_mut();
        let mut cc = CHOOSECOLORW {
            lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
            hwndOwner: owner,
            rgbResult: bgr(start),
            lpCustColors: slots.as_mut_ptr(),
            Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
            ..Default::default()
        };
        unsafe { ChooseColorW(&mut cc) }.as_bool().then(|| {
            let c = cc.rgbResult.0;
            ((c & 0xFF) as u8, (c >> 8 & 0xFF) as u8, (c >> 16 & 0xFF) as u8)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_colour_from_the_picker() {
        let mut c = Config::default();
        assert!(apply(&mut c, Key::DockTintColor, CUSTOM_RGB + 0x12AB34 as f64));
        assert_eq!((c.dock_tint.as_str(), c.dock_tint_color.as_str()), ("color", "#12AB34"));
        assert_eq!(value_of(&c, Key::DockTintColor), TINT_CUSTOM as f64);
        assert!(!apply(&mut c, Key::DockTintColor, TINT_CUSTOM as f64), "Custom… alone changes nothing");
        assert!(apply(&mut c, Key::DockTintColor, 1.0));
        assert_eq!(c.dock_tint_color, "purple");
    }

    #[test]
    fn switches_toggle_and_sliders_clamp() {
        let mut c = Config::default();
        assert!(apply(&mut c, Key::SecondaryDocks, 0.0));
        assert!(!c.secondary_docks);
        assert!(apply(&mut c, Key::SecondaryDocks, 1.0));
        assert!(c.secondary_docks);
        assert!(apply(&mut c, Key::AutoHide, 1.0));
        assert!(c.auto_hide);
        assert!(!apply(&mut c, Key::AutoHide, 1.0));
        apply(&mut c, Key::GenieMs, 99999.0);
        assert_eq!(c.genie_ms, config::GENIE_MS.1);
        apply(&mut c, Key::IconSize, 47.6);
        assert_eq!(c.icon_size, 48.0);
        assert!(apply(&mut c, Key::Language, 2.0));
        assert_eq!(c.language, "id");
        assert!(apply(&mut c, Key::Language, 3.0));
        assert_eq!(c.language, "zh-CN");
        c.reduce_motion = true;
        reset_animations(&mut c);
        assert!(!c.reduce_motion);
        assert_eq!(c.genie_ms, 560.0);
    }

    #[test]
    fn font_menu_fits_the_work_area() {
        assert_eq!(font_menu_layout(100, 0, 900, 96), (100, 280, false));
        assert_eq!(font_menu_layout(830, 0, 900, 96), (804, 280, true));
        assert_eq!(font_menu_layout(-90, -400, 0, 144), (-129, 259, true));
        assert_eq!(font_menu_layout(140, 0, 300, 96), (140, 152, false));
    }

    #[test]
    fn reset_all_brings_every_setting_back() {
        let mut c = Config::default();
        assert!(defaults_differing(&c).is_empty());
        c.pinned = vec!["x.exe".into()];
        apply(&mut c, Key::IconSize, 80.0);
        apply(&mut c, Key::WindowFan, 0.0);
        apply(&mut c, Key::Language, 2.0);
        apply(&mut c, Key::ReduceMotion, 1.0);
        let diff = defaults_differing(&c);
        assert_eq!(diff.len(), 4);
        for (k, v) in diff {
            apply(&mut c, k, v);
        }
        assert!(defaults_differing(&c).is_empty());
        assert_eq!(c.pinned, vec!["x.exe".to_string()]); // not a setting of this window
    }

    #[test]
    fn dock_gap_rounds_and_clamps() {
        let mut c = Config::default();
        assert_eq!(c.dock_gap, 6.0, "the default keeps the dock where it was");
        assert!(apply(&mut c, Key::DockGap, 0.4));
        assert_eq!(c.dock_gap, 0.0);
        assert!(apply(&mut c, Key::DockGap, 99.0));
        assert_eq!(c.dock_gap, config::DOCK_GAP.1);
    }

    #[test]
    fn every_key_has_an_id() {
        for (i, k) in ALL.iter().enumerate() {
            assert_eq!(id_of(*k), i as u32 + 1);
            assert_eq!(Settings::key_of(i as u32 + 1), Some(*k));
        }
        assert!(ALL.len() < ID_RESTART as usize);
    }

    /// Render the window to target/settings.png and settings_id.png (cargo test snapshot -- --ignored).
    #[test]
    #[ignore]
    fn snapshot() {
        for (lang, file) in [("en", "settings"), ("id", "settings_id"), ("zh-CN", "settings_zh_cn")] {
            crate::i18n::set(lang);
            let mut s = Settings::new(&Config::default());
            s.cfg.menu_bar = false; // show the restart state
            s.cfg.language = lang.into();
            let (w, h, px) = crate::flyout::snapshot(&mut s, 1.25);
            let path = format!(r"{}\target\{file}.png", env!("CARGO_MANIFEST_DIR"));
            assert!(crate::gfx::save_png(&path, w, h, &px));
            if crate::gfx::interface_fonts().len() > 1 {
                assert!(apply(&mut s.cfg, Key::InterfaceFont, 1.0));
                crate::gfx::set_interface_font(&s.cfg.interface_font);
                assert_eq!(crate::gfx::ui_face(), s.cfg.interface_font);
                let (_, _, alternate) = crate::flyout::snapshot(&mut s, 1.25);
                assert_ne!(alternate.as_slice(), px.as_slice(), "font selection should repaint Settings");
                crate::gfx::set_interface_font("auto");
            }
        }
        crate::i18n::set("en");
    }
}
