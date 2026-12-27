#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod taskbar;
mod theme;

#[cfg(windows)]
mod win_app {
    use crate::taskbar;
    use crate::theme::{apply_glass_window, draw_text_line, fill_round_rect, make_font, palette_for, parse_hex, rgb};
    use std::cell::RefCell;
    use tahoeglass_apps::{
        discover_apps, downloads_dir, launch_target, open_recycle_bin, recycle_bin_count,
        AppCategory, AppEntry,
    };
    use tahoeglass_config::{TahoeConfig, ThemeMode};
    use tahoeglass_menu_bridge::{execute_action, read_active_app, ActiveAppSnapshot, MenuAction};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, DeleteObject, EndPaint, FillRect, CreateSolidBrush, InvalidateRect,
        SelectObject, PAINTSTRUCT,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetClientRect, GetCursorPos, GetMessageW, GetSystemMetrics,
        KillTimer, LoadCursorW, PostQuitMessage, RegisterClassW, ScreenToClient, SetForegroundWindow,
        SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, CREATESTRUCTW,
        HWND_TOPMOST, IDC_ARROW, MF_SEPARATOR, MF_STRING, MSG, SM_CXSCREEN, SM_CYSCREEN,
        SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD,
        TPM_TOPALIGN, WM_CHAR, WM_COMMAND, WM_DESTROY, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN,
        WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP,
    };

    const TIMER_REFRESH: usize = 1;
    const HOTKEY_LAUNCHER: i32 = 10;
    const HOTKEY_PANIC: i32 = 11;

    const CMD_RELOAD_CFG: usize = 9001;
    const CMD_OPEN_CFG: usize = 9002;
    const CMD_TOGGLE_THEME: usize = 9003;
    const CMD_TOGGLE_TASKBAR: usize = 9004;
    const CMD_OPEN_LAUNCHER: usize = 9005;
    const CMD_QUIT: usize = 9099;

    #[derive(Clone)]
    struct ClickRect {
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        id: usize,
    }

    impl ClickRect {
        fn contains(&self, px: i32, py: i32) -> bool {
            px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
        }
    }

    struct AppState {
        config: TahoeConfig,
        active_app: ActiveAppSnapshot,
        apps: Vec<AppEntry>,
        trash_count: i64,
        selected_category: AppCategory,
        search_query: String,
        launcher_visible: bool,
        dock_hover_idx: Option<usize>,
        top_hwnd: HWND,
        dock_hwnd: HWND,
        launcher_hwnd: HWND,
        top_menu_rects: Vec<ClickRect>,
        top_search_rect: Option<ClickRect>,
        top_settings_rect: Option<ClickRect>,
        dock_item_rects: Vec<(ClickRect, String)>,
        launcher_tab_rects: Vec<(ClickRect, AppCategory)>,
        launcher_app_rects: Vec<(ClickRect, String)>,
    }

    thread_local! {
        static STATE: RefCell<Option<AppState>> = const { RefCell::new(None) };
    }

    fn w(s: &str) -> Vec<u16> {
        format!("{s}\0").encode_utf16().collect()
    }

    fn screen_size() -> (i32, i32) {
        unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) }
    }

    fn format_clock() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        // Exibe hora local usando API do sistema Windows
        let mut st = windows::Win32::Foundation::SYSTEMTIME::default();
        unsafe {
            windows::Win32::System::SystemInformation::GetLocalTime(&mut st);
        }
        let weekdays = ["Dom", "Seg", "Ter", "Qua", "Qui", "Sex", "Sáb"];
        let months = ["Jan", "Fev", "Mar", "Abr", "Mai", "Jun", "Jul", "Ago", "Set", "Out", "Nov", "Dez"];
        let wd = weekdays.get(st.wDayOfWeek as usize).copied().unwrap_or("Hoje");
        let mo = months
            .get((st.wMonth as usize).saturating_sub(1))
            .copied()
            .unwrap_or("Mês");
        let _ = secs;
        format!("{wd} {} {mo}  {:02}:{:02}", st.wDay, st.wHour, st.wMinute)
    }

    fn read_battery_text() -> String {
        let mut s = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut s) }.is_ok() {
            if s.BatteryLifePercent <= 100 {
                let bolt = if s.ACLineStatus == 1 { "+" } else { "" };
                return format!("{}%{}", s.BatteryLifePercent, bolt);
            }
        }
        "AC".to_string()
    }

    pub fn run() {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let config = TahoeConfig::load_or_create();
        let apps = discover_apps();
        let trash_count = recycle_bin_count();

        taskbar::spawn_watchdog();
        if config.dock.hide_windows_taskbar {
            taskbar::set_windows_taskbar_visible(false);
        }

        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
        let (sw, sh) = screen_size();

        register_class(hinstance, "TahoeTopBar", Some(top_bar_proc));
        register_class(hinstance, "TahoeDock", Some(dock_proc));
        register_class(hinstance, "TahoeLauncher", Some(launcher_proc));

        let ex_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED;
        let top_cls = w("TahoeTopBar");
        let top_title = w("TahoeGlass Bar");
        let top_hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(top_cls.as_ptr()),
                PCWSTR(top_title.as_ptr()),
                WS_POPUP,
                0,
                0,
                sw,
                config.top_bar.height,
                None,
                None,
                hinstance,
                None,
            )
            .expect("create top bar")
        };

        let dock_w = compute_dock_width(&config);
        let dock_h = config.dock.icon_size + 26;
        let dock_x = (sw - dock_w) / 2;
        let dock_y = sh - dock_h - config.dock.margin_bottom;
        let dock_cls = w("TahoeDock");
        let dock_title = w("TahoeGlass Dock");
        let dock_hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(dock_cls.as_ptr()),
                PCWSTR(dock_title.as_ptr()),
                WS_POPUP,
                dock_x,
                dock_y,
                dock_w,
                dock_h,
                None,
                None,
                hinstance,
                None,
            )
            .expect("create dock")
        };

        let lw = config.launcher.width.min(sw - 60);
        let lh = config.launcher.height.min(sh - 160);
        let lx = (sw - lw) / 2;
        let ly = (sh - lh) / 2 - 20;
        let l_cls = w("TahoeLauncher");
        let l_title = w("TahoeGlass Applications");
        let launcher_hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                PCWSTR(l_cls.as_ptr()),
                PCWSTR(l_title.as_ptr()),
                WS_POPUP,
                lx,
                ly,
                lw,
                lh,
                None,
                None,
                hinstance,
                None,
            )
            .expect("create launcher")
        };

        let is_dark = config.glass.theme == ThemeMode::Dark;
        apply_glass_window(top_hwnd, is_dark, false, config.glass.opacity);
        apply_glass_window(dock_hwnd, is_dark, true, config.glass.opacity);
        apply_glass_window(launcher_hwnd, is_dark, true, (config.glass.opacity + 0.14).min(0.96));

        if config.top_bar.enabled {
            unsafe {
                let _ = ShowWindow(top_hwnd, SW_SHOW);
            }
        }
        if config.dock.enabled {
            unsafe {
                let _ = ShowWindow(dock_hwnd, SW_SHOW);
            }
        }

        unsafe {
            if config.launcher.hotkey_alt_space {
                let _ = RegisterHotKey(top_hwnd, HOTKEY_LAUNCHER, MOD_ALT, 0x20); // Alt+Space
            }
            let _ = RegisterHotKey(top_hwnd, HOTKEY_PANIC, MOD_CONTROL | MOD_ALT | MOD_SHIFT, 0x7B); // F12
            let _ = SetTimer(top_hwnd, TIMER_REFRESH, 500, None);
        }

        STATE.with(|cell| {
            *cell.borrow_mut() = Some(AppState {
                config,
                active_app: ActiveAppSnapshot::default(),
                apps,
                trash_count,
                selected_category: AppCategory::All,
                search_query: String::new(),
                launcher_visible: false,
                dock_hover_idx: None,
                top_hwnd,
                dock_hwnd,
                launcher_hwnd,
                top_menu_rects: Vec::new(),
                top_search_rect: None,
                top_settings_rect: None,
                dock_item_rects: Vec::new(),
                launcher_tab_rects: Vec::new(),
                launcher_app_rects: Vec::new(),
            });
        });

        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = KillTimer(top_hwnd, TIMER_REFRESH);
            let _ = UnregisterHotKey(top_hwnd, HOTKEY_LAUNCHER);
            let _ = UnregisterHotKey(top_hwnd, HOTKEY_PANIC);
        }

        taskbar::set_windows_taskbar_visible(true);
    }

    fn compute_dock_width(cfg: &TahoeConfig) -> i32 {
        let mut count = cfg.dock.pinned.len() as i32;
        if cfg.dock.show_downloads { count += 1; }
        if cfg.dock.show_trash { count += 1; }
        let divider_extra = if cfg.dock.show_downloads || cfg.dock.show_trash { 18 } else { 0 };
        (count * (cfg.dock.icon_size + cfg.dock.spacing)) + 34 + divider_extra
    }

    fn register_class(
        hinstance: HINSTANCE,
        name: &str,
        wnd_proc: Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>,
    ) {
        let cls = w(name);
        let wc = WNDCLASSW {
            lpfnWndProc: wnd_proc,
            hInstance: hinstance,
            lpszClassName: PCWSTR(cls.as_ptr()),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }
    }

    fn toggle_launcher() {
        STATE.with(|cell| {
            let mut opt = cell.borrow_mut();
            let Some(st) = opt.as_mut() else { return };
            st.launcher_visible = !st.launcher_visible;
            unsafe {
                if st.launcher_visible {
                    st.search_query.clear();
                    let _ = ShowWindow(st.launcher_hwnd, SW_SHOW);
                    let _ = SetForegroundWindow(st.launcher_hwnd);
                    let _ = InvalidateRect(st.launcher_hwnd, None, true);
                } else {
                    let _ = ShowWindow(st.launcher_hwnd, SW_HIDE);
                }
            }
        });
    }

    fn hide_launcher() {
        STATE.with(|cell| {
            let mut opt = cell.borrow_mut();
            let Some(st) = opt.as_mut() else { return };
            if st.launcher_visible {
                st.launcher_visible = false;
                unsafe {
                    let _ = ShowWindow(st.launcher_hwnd, SW_HIDE);
                }
            }
        });
    }

    fn show_settings_menu(hwnd: HWND) {
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let items = [
                (CMD_OPEN_LAUNCHER, "Abrir Applications\tAlt+Espaço"),
                (CMD_TOGGLE_THEME, "Alternar Tema Claro / Escuro"),
                (CMD_TOGGLE_TASKBAR, "Esconder / Mostrar Barra do Windows"),
                (CMD_OPEN_CFG, "Abrir config.toml"),
                (CMD_RELOAD_CFG, "Recarregar config.toml"),
            ];
            for (id, label) in items {
                let txt = w(label);
                let _ = AppendMenuW(menu, MF_STRING, id, PCWSTR(txt.as_ptr()));
            }
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let q = w("Sair do TahoeGlass");
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(q.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let chosen = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD, pt.x, pt.y, 0, hwnd, None).0 as usize;
            let _ = DestroyMenu(menu);
            handle_settings_cmd(chosen);
        }
    }

    fn handle_settings_cmd(cmd: usize) {
        match cmd {
            CMD_OPEN_LAUNCHER => toggle_launcher(),
            CMD_OPEN_CFG => {
                let path = TahoeConfig::config_path();
                launch_target("notepad.exe", &path.to_string_lossy());
            }
            CMD_RELOAD_CFG => {
                let fresh = TahoeConfig::load_or_create();
                apply_new_config(fresh);
            }
            CMD_TOGGLE_THEME => {
                let next = STATE.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let st = opt.as_mut()?;
                    st.config.glass.theme = match st.config.glass.theme {
                        ThemeMode::Light => ThemeMode::Dark,
                        ThemeMode::Dark => ThemeMode::Light,
                    };
                    let _ = st.config.save();
                    Some(st.config.clone())
                });
                if let Some(cfg) = next {
                    apply_new_config(cfg);
                }
            }
            CMD_TOGGLE_TASKBAR => {
                STATE.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    if let Some(st) = opt.as_mut() {
                        st.config.dock.hide_windows_taskbar = !st.config.dock.hide_windows_taskbar;
                        taskbar::set_windows_taskbar_visible(!st.config.dock.hide_windows_taskbar);
                        let _ = st.config.save();
                    }
                });
            }
            CMD_QUIT => unsafe {
                taskbar::set_windows_taskbar_visible(true);
                PostQuitMessage(0);
            },
            _ => {}
        }
    }

    fn apply_new_config(cfg: TahoeConfig) {
        STATE.with(|cell| {
            let mut opt = cell.borrow_mut();
            let Some(st) = opt.as_mut() else { return };
            let (sw, sh) = screen_size();
            let dock_w = compute_dock_width(&cfg);
            let dock_h = cfg.dock.icon_size + 26;
            let is_dark = cfg.glass.theme == ThemeMode::Dark;
            apply_glass_window(st.top_hwnd, is_dark, false, cfg.glass.opacity);
            apply_glass_window(st.dock_hwnd, is_dark, true, cfg.glass.opacity);
            apply_glass_window(st.launcher_hwnd, is_dark, true, (cfg.glass.opacity + 0.14).min(0.96));
            unsafe {
                let _ = SetWindowPos(
                    st.dock_hwnd,
                    HWND_TOPMOST,
                    (sw - dock_w) / 2,
                    sh - dock_h - cfg.dock.margin_bottom,
                    dock_w,
                    dock_h,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = InvalidateRect(st.top_hwnd, None, true);
                let _ = InvalidateRect(st.dock_hwnd, None, true);
                let _ = InvalidateRect(st.launcher_hwnd, None, true);
            }
            taskbar::set_windows_taskbar_visible(!cfg.dock.hide_windows_taskbar);
            st.config = cfg;
        });
    }

    unsafe extern "system" fn top_bar_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_TIMER => {
                let my_pid = std::process::id();
                STATE.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let Some(st) = opt.as_mut() else { return };
                    if let Some(snap) = read_active_app(my_pid) {
                        st.active_app = snap;
                    }
                    st.trash_count = recycle_bin_count();
                    let _ = InvalidateRect(st.top_hwnd, None, false);
                    let _ = InvalidateRect(st.dock_hwnd, None, false);
                });
                LRESULT(0)
            }
            WM_HOTKEY => {
                let id = wparam.0 as i32;
                if id == HOTKEY_LAUNCHER {
                    toggle_launcher();
                } else if id == HOTKEY_PANIC {
                    taskbar::set_windows_taskbar_visible(true);
                    PostQuitMessage(0);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut open_menu_idx: Option<usize> = None;
                let mut open_launcher = false;
                let mut open_settings = false;

                STATE.with(|cell| {
                    let opt = cell.borrow();
                    let Some(st) = opt.as_ref() else { return };
                    if st.top_search_rect.as_ref().map(|r| r.contains(x, y)).unwrap_or(false) {
                        open_launcher = true;
                    } else if st.top_settings_rect.as_ref().map(|r| r.contains(x, y)).unwrap_or(false) {
                        open_settings = true;
                    } else if let Some(hit) = st.top_menu_rects.iter().find(|r| r.contains(x, y)) {
                        open_menu_idx = Some(hit.id);
                    }
                });

                if open_launcher {
                    toggle_launcher();
                } else if open_settings {
                    show_settings_menu(hwnd);
                } else if let Some(idx) = open_menu_idx {
                    open_active_app_submenu(hwnd, idx);
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_settings_menu(hwnd);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                STATE.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let Some(st) = opt.as_mut() else { return };
                    let pal = palette_for(&st.config.glass.theme, &st.config.glass.accent_hex);
                    let bg = CreateSolidBrush(COLORREF(pal.glass_bg));
                    let _ = FillRect(hdc, &rc, bg);
                    let _ = DeleteObject(bg);

                    let f_bold = make_font(13, true);
                    let f_norm = make_font(13, false);
                    let old_f = SelectObject(hdc, f_bold);

                    // Logo minimalista + nome do app ativo
                    draw_text_line(hdc, "◈", 12, 0, 20, rc.bottom, pal.text_primary, true);
                    let app_w = (st.active_app.app_name.len() as i32 * 8 + 16).clamp(60, 180);
                    draw_text_line(hdc, &st.active_app.app_name, 34, 0, app_w, rc.bottom, pal.text_primary, false);

                    SelectObject(hdc, f_norm);
                    st.top_menu_rects.clear();
                    if st.config.top_bar.show_app_menus {
                        let mut mx = 34 + app_w + 8;
                        for (idx, m) in st.active_app.menus.iter().enumerate() {
                            let mw = (m.title.len() as i32 * 7 + 18).max(40);
                            if mx + mw > rc.right - 290 {
                                break;
                            }
                            draw_text_line(hdc, &m.title, mx, 0, mw, rc.bottom, pal.text_primary, true);
                            st.top_menu_rects.push(ClickRect { x: mx, y: 0, w: mw, h: rc.bottom, id: idx });
                            mx += mw + 2;
                        }
                    }

                    // Status à direita: relógio, ajustes, busca, bateria, idioma
                    let mut rx = rc.right - 14;
                    if st.config.top_bar.show_clock {
                        let clock = format_clock();
                        let cw = 132;
                        rx -= cw;
                        draw_text_line(hdc, &clock, rx, 0, cw, rc.bottom, pal.text_primary, false);
                    }
                    rx -= 30;
                    st.top_settings_rect = Some(ClickRect { x: rx, y: 0, w: 28, h: rc.bottom, id: 0 });
                    draw_text_line(hdc, "⚙", rx, 0, 28, rc.bottom, pal.text_primary, true);

                    rx -= 30;
                    st.top_search_rect = Some(ClickRect { x: rx, y: 0, w: 28, h: rc.bottom, id: 0 });
                    draw_text_line(hdc, "⌕", rx, 0, 28, rc.bottom, pal.text_primary, true);

                    if st.config.top_bar.show_battery {
                        let bat = read_battery_text();
                        rx -= 48;
                        draw_text_line(hdc, &bat, rx, 0, 44, rc.bottom, pal.text_primary, true);
                    }
                    if st.config.top_bar.show_input_badge {
                        rx -= 28;
                        fill_round_rect(hdc, rx, 6, 22, rc.bottom - 12, 4, pal.pill_bg, None);
                        draw_text_line(hdc, "A", rx, 0, 22, rc.bottom, pal.text_primary, true);
                    }

                    SelectObject(hdc, old_f);
                    let _ = DeleteObject(f_bold);
                    let _ = DeleteObject(f_norm);
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                taskbar::set_windows_taskbar_visible(true);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn open_active_app_submenu(hwnd: HWND, menu_idx: usize) {
        let items = STATE.with(|cell| {
            let opt = cell.borrow();
            let st = opt.as_ref()?;
            st.active_app.menus.get(menu_idx).map(|m| m.items.clone())
        });
        let Some(items) = items else { return };
        unsafe {
            let Ok(popup) = CreatePopupMenu() else { return };
            for (i, leaf) in items.iter().enumerate() {
                match leaf.action {
                    MenuAction::Separator => {
                        let _ = AppendMenuW(popup, MF_SEPARATOR, 0, PCWSTR::null());
                    }
                    _ => {
                        let txt = if leaf.shortcut.is_empty() {
                            leaf.label.clone()
                        } else {
                            format!("{}\t{}", leaf.label, leaf.shortcut)
                        };
                        let wide = w(&txt);
                        let _ = AppendMenuW(popup, MF_STRING, i + 1, PCWSTR(wide.as_ptr()));
                    }
                }
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let chosen = TrackPopupMenu(popup, TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD, pt.x, pt.y, 0, hwnd, None).0 as usize;
            let _ = DestroyMenu(popup);
            if chosen > 0 {
                if let Some(leaf) = items.get(chosen - 1) {
                    execute_action(&leaf.action);
                }
            }
        }
    }

    unsafe extern "system" fn dock_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                STATE.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let Some(st) = opt.as_mut() else { return };
                    let found = st
                        .dock_item_rects
                        .iter()
                        .position(|(r, _)| r.contains(x, y));
                    if found != st.dock_hover_idx {
                        st.dock_hover_idx = found;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                });
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let target = STATE.with(|cell| {
                    let opt = cell.borrow();
                    let st = opt.as_ref()?;
                    st.dock_item_rects
                        .iter()
                        .find(|(r, _)| r.contains(x, y))
                        .map(|(_, path)| path.clone())
                });
                if let Some(path) = target {
                    match path.as_str() {
                        ":launcher" => toggle_launcher(),
                        ":downloads" => launch_target(&downloads_dir(), ""),
                        ":trash" => open_recycle_bin(),
                        other => launch_target(other, ""),
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_settings_menu(hwnd);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                STATE.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let Some(st) = opt.as_mut() else { return };
                    let pal = palette_for(&st.config.glass.theme, &st.config.glass.accent_hex);

                    let bg = CreateSolidBrush(COLORREF(pal.glass_bg));
                    let _ = FillRect(hdc, &rc, bg);
                    let _ = DeleteObject(bg);

                    fill_round_rect(
                        hdc,
                        1,
                        1,
                        rc.right - 2,
                        rc.bottom - 2,
                        st.config.glass.corner_radius,
                        pal.glass_bg,
                        Some(pal.border),
                    );

                    let f_badge = make_font(16, true);
                    let old_f = SelectObject(hdc, f_badge);

                    let base = st.config.dock.icon_size;
                    let spacing = st.config.dock.spacing;
                    let mut x = 18;
                    st.dock_item_rects.clear();

                    let mut draw_tile = |label: &str, color_hex: &str, path: &str, idx: usize, dot_color: Option<u32>| {
                        let hovered = st.dock_hover_idx == Some(idx);
                        let grow = if hovered { 8 } else { 0 };
                        let sz = base + grow;
                        let y = rc.bottom - sz - 12;
                        let col = parse_hex(color_hex, pal.accent);
                        fill_round_rect(hdc, x, y, sz, sz, 12, col, None);
                        draw_text_line(hdc, label, x, y, sz, sz, rgb(255, 255, 255), true);
                        if let Some(dc) = dot_color {
                            fill_round_rect(hdc, x + sz / 2 - 3, rc.bottom - 8, 6, 4, 2, dc, None);
                        }
                        st.dock_item_rects.push((ClickRect { x, y, w: sz, h: sz, id: idx }, path.to_string()));
                        x += base + spacing;
                    };

                    let mut idx = 0usize;
                    for p in st.config.dock.pinned.clone() {
                        let badge = p.badge_text.as_deref().unwrap_or_else(|| {
                            if p.name.len() >= 2 { &p.name[..2] } else { &p.name }
                        });
                        let hex = p.icon_color.as_deref().unwrap_or("#0A84FF");
                        let active_dot = if st.active_app.app_name.eq_ignore_ascii_case(&p.name) {
                            Some(pal.text_primary)
                        } else {
                            None
                        };
                        draw_tile(badge, hex, &p.path, idx, active_dot);
                        idx += 1;
                    }

                    if st.config.dock.show_downloads || st.config.dock.show_trash {
                        let div_brush = CreateSolidBrush(COLORREF(pal.border));
                        let div_rc = RECT {
                            left: x + 2,
                            top: 14,
                            right: x + 4,
                            bottom: rc.bottom - 14,
                        };
                        let _ = FillRect(hdc, &div_rc, div_brush);
                        let _ = DeleteObject(div_brush);
                        x += 14;
                    }

                    if st.config.dock.show_downloads {
                        draw_tile("Dl", "#38A3F1", ":downloads", idx, None);
                        idx += 1;
                    }
                    if st.config.dock.show_trash {
                        let trash_dot = if st.trash_count > 0 { Some(rgb(255, 159, 10)) } else { None };
                        let trash_hex = if st.trash_count > 0 { "#636366" } else { "#8E8E93" };
                        draw_tile("Lx", trash_hex, ":trash", idx, trash_dot);
                    }

                    SelectObject(hdc, old_f);
                    let _ = DeleteObject(f_badge);
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn launcher_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        match msg {
            WM_KEYDOWN => {
                match wparam.0 as u32 {
                    0x1B => hide_launcher(), // Escape
                    0x08 => {
                        STATE.with(|cell| {
                            if let Some(st) = cell.borrow_mut().as_mut() {
                                st.search_query.pop();
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        });
                    }
                    0x0D => {
                        // Enter abre o primeiro resultado
                        let first = STATE.with(|cell| {
                            let opt = cell.borrow();
                            let st = opt.as_ref()?;
                            st.launcher_app_rects.first().map(|(_, p)| p.clone())
                        });
                        if let Some(path) = first {
                            hide_launcher();
                            launch_target(&path, "");
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CHAR => {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    if !ch.is_control() {
                        STATE.with(|cell| {
                            if let Some(st) = cell.borrow_mut().as_mut() {
                                st.search_query.push(ch);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        });
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut launched: Option<String> = None;
                let mut tab_hit: Option<AppCategory> = None;

                STATE.with(|cell| {
                    let opt = cell.borrow();
                    let Some(st) = opt.as_ref() else { return };
                    if let Some((_, cat)) = st.launcher_tab_rects.iter().find(|(r, _)| r.contains(x, y)) {
                        tab_hit = Some(*cat);
                    } else if let Some((_, path)) = st.launcher_app_rects.iter().find(|(r, _)| r.contains(x, y)) {
                        launched = Some(path.clone());
                    }
                });

                if let Some(cat) = tab_hit {
                    STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.selected_category = cat;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    });
                } else if let Some(path) = launched {
                    hide_launcher();
                    launch_target(&path, "");
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                STATE.with(|cell| {
                    let mut opt = cell.borrow_mut();
                    let Some(st) = opt.as_mut() else { return };
                    let pal = palette_for(&st.config.glass.theme, &st.config.glass.accent_hex);

                    let bg = CreateSolidBrush(COLORREF(pal.glass_card));
                    let _ = FillRect(hdc, &rc, bg);
                    let _ = DeleteObject(bg);

                    fill_round_rect(
                        hdc,
                        1,
                        1,
                        rc.right - 2,
                        rc.bottom - 2,
                        24,
                        pal.glass_card,
                        Some(pal.border),
                    );

                    // Barra de busca superior estilo macOS Tahoe
                    let f_search = make_font(22, false);
                    let f_tab = make_font(13, true);
                    let f_label = make_font(12, false);
                    let f_icon = make_font(18, true);

                    let old_f = SelectObject(hdc, f_search);
                    let query_display = if st.search_query.is_empty() {
                        "Applications".to_string()
                    } else {
                        st.search_query.clone()
                    };
                    let q_col = if st.search_query.is_empty() {
                        pal.text_secondary
                    } else {
                        pal.text_primary
                    };
                    draw_text_line(hdc, "⌕", 24, 16, 28, 36, pal.text_secondary, true);
                    draw_text_line(hdc, &query_display, 56, 16, rc.right - 120, 36, q_col, false);

                    // Pílulas de categoria
                    SelectObject(hdc, f_tab);
                    st.launcher_tab_rects.clear();
                    let tab_count = AppCategory::TABS.len() as i32;
                    let total_w = rc.right - 48;
                    let tab_gap = 8;
                    let tab_w = (total_w - tab_gap * (tab_count - 1)) / tab_count;
                    for (i, cat) in AppCategory::TABS.iter().enumerate() {
                        let tx = 24 + (i as i32) * (tab_w + tab_gap);
                        let ty = 64;
                        let th = 30;
                        let active = st.selected_category == *cat;
                        fill_round_rect(
                            hdc,
                            tx,
                            ty,
                            tab_w,
                            th,
                            15,
                            if active { pal.pill_active } else { pal.pill_bg },
                            None,
                        );
                        draw_text_line(hdc, cat.label(), tx, ty, tab_w, th, pal.text_primary, true);
                        st.launcher_tab_rects.push((ClickRect { x: tx, y: ty, w: tab_w, h: th, id: i }, *cat));
                    }

                    // Grade de apps (7 colunas, fiel à imagem de referência)
                    let cols = st.config.launcher.columns.max(4) as i32;
                    let q = st.search_query.to_lowercase();
                    let filtered: Vec<&AppEntry> = st
                        .apps
                        .iter()
                        .filter(|a| st.selected_category == AppCategory::All || a.category == st.selected_category)
                        .filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q))
                        .take((cols * 4) as usize)
                        .collect();

                    let cell_w = (rc.right - 48) / cols;
                    let cell_h = 92;
                    let start_y = 114;
                    st.launcher_app_rects.clear();

                    for (idx, app) in filtered.iter().enumerate() {
                        let r = (idx as i32) / cols;
                        let c = (idx as i32) % cols;
                        let ax = 24 + c * cell_w;
                        let ay = start_y + r * cell_h;
                        if ay + cell_h > rc.bottom - 12 {
                            break;
                        }
                        let icon_sz = 52;
                        let ix = ax + (cell_w - icon_sz) / 2;
                        let icon_col = category_color(app.category);
                        fill_round_rect(hdc, ix, ay, icon_sz, icon_sz, 14, icon_col, None);

                        SelectObject(hdc, f_icon);
                        let initials: String = app.name.chars().take(2).collect();
                        draw_text_line(hdc, &initials, ix, ay, icon_sz, icon_sz, rgb(255, 255, 255), true);

                        SelectObject(hdc, f_label);
                        draw_text_line(hdc, &app.name, ax + 2, ay + icon_sz + 4, cell_w - 4, 24, pal.text_primary, true);

                        st.launcher_app_rects.push((ClickRect { x: ax, y: ay, w: cell_w, h: cell_h, id: idx }, app.path.clone()));
                    }

                    SelectObject(hdc, old_f);
                    let _ = DeleteObject(f_search);
                    let _ = DeleteObject(f_tab);
                    let _ = DeleteObject(f_label);
                    let _ = DeleteObject(f_icon);
                });
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    fn category_color(cat: AppCategory) -> u32 {
        match cat {
            AppCategory::Social => rgb(10, 132, 255),
            AppCategory::Creativity => rgb(191, 90, 242),
            AppCategory::Productivity => rgb(48, 209, 88),
            AppCategory::Utilities => rgb(99, 99, 102),
            AppCategory::Other | AppCategory::All => rgb(255, 159, 10),
        }
    }
}

fn main() {
    env_logger::init();
    #[cfg(windows)]
    win_app::run();
}
