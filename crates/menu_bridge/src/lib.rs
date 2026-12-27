/// Representa um item clicável de menu exibido na barra superior do TahoeGlass.
#[derive(Debug, Clone)]
pub enum MenuAction {
    /// Comando real Win32 (`WM_COMMAND`) enviado direto para a janela ativa
    Win32Command { hwnd: isize, command_id: u32 },
    /// Atalho de teclado real enviado para a janela ativa (apps modernos Chrome/Electron/UWP)
    Hotkey { ctrl: bool, shift: bool, alt: bool, vk: u16 },
    /// Ação interna (ex.: fechar janela)
    CloseWindow { hwnd: isize },
    /// Separador visual
    Separator,
}

#[derive(Debug, Clone)]
pub struct MenuLeaf {
    pub label: String,
    pub shortcut: String,
    pub action: MenuAction,
}

#[derive(Debug, Clone)]
pub struct TopMenu {
    pub title: String,
    pub items: Vec<MenuLeaf>,
}

#[derive(Debug, Clone)]
pub struct ActiveAppSnapshot {
    pub hwnd: isize,
    pub app_name: String,
    pub menus: Vec<TopMenu>,
    pub is_native_menu: bool,
}

impl Default for ActiveAppSnapshot {
    fn default() -> Self {
        Self {
            hwnd: 0,
            app_name: "Desktop".to_string(),
            menus: fallback_menus(0, "Desktop"),
            is_native_menu: false,
        }
    }
}

/// Menus fiéis ao macOS Tahoe com atalhos reais do Windows quando o app ativo não expõe HMENU clássico.
pub fn fallback_menus(hwnd: isize, _app_name: &str) -> Vec<TopMenu> {
    vec![
        TopMenu {
            title: "Arquivo".into(),
            items: vec![
                MenuLeaf {
                    label: "Novo".into(),
                    shortcut: "Ctrl+N".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x4E },
                },
                MenuLeaf {
                    label: "Abrir…".into(),
                    shortcut: "Ctrl+O".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x4F },
                },
                MenuLeaf {
                    label: "Salvar".into(),
                    shortcut: "Ctrl+S".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x53 },
                },
                MenuLeaf { label: String::new(), shortcut: String::new(), action: MenuAction::Separator },
                MenuLeaf {
                    label: "Fechar Janela".into(),
                    shortcut: "Alt+F4".into(),
                    action: MenuAction::CloseWindow { hwnd },
                },
            ],
        },
        TopMenu {
            title: "Editar".into(),
            items: vec![
                MenuLeaf {
                    label: "Desfazer".into(),
                    shortcut: "Ctrl+Z".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x5A },
                },
                MenuLeaf {
                    label: "Refazer".into(),
                    shortcut: "Ctrl+Y".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x59 },
                },
                MenuLeaf { label: String::new(), shortcut: String::new(), action: MenuAction::Separator },
                MenuLeaf {
                    label: "Recortar".into(),
                    shortcut: "Ctrl+X".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x58 },
                },
                MenuLeaf {
                    label: "Copiar".into(),
                    shortcut: "Ctrl+C".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x43 },
                },
                MenuLeaf {
                    label: "Colar".into(),
                    shortcut: "Ctrl+V".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x56 },
                },
                MenuLeaf {
                    label: "Selecionar Tudo".into(),
                    shortcut: "Ctrl+A".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x41 },
                },
            ],
        },
        TopMenu {
            title: "Visualizar".into(),
            items: vec![
                MenuLeaf {
                    label: "Buscar".into(),
                    shortcut: "Ctrl+F".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x46 },
                },
                MenuLeaf {
                    label: "Atualizar".into(),
                    shortcut: "F5".into(),
                    action: MenuAction::Hotkey { ctrl: false, shift: false, alt: false, vk: 0x74 },
                },
                MenuLeaf {
                    label: "Tela Cheia".into(),
                    shortcut: "F11".into(),
                    action: MenuAction::Hotkey { ctrl: false, shift: false, alt: false, vk: 0x7A },
                },
            ],
        },
        TopMenu {
            title: "Janela".into(),
            items: vec![
                MenuLeaf {
                    label: "Alternar Apps".into(),
                    shortcut: "Alt+Tab".into(),
                    action: MenuAction::Hotkey { ctrl: false, shift: false, alt: true, vk: 0x09 },
                },
                MenuLeaf {
                    label: "Fechar Aba".into(),
                    shortcut: "Ctrl+W".into(),
                    action: MenuAction::Hotkey { ctrl: true, shift: false, alt: false, vk: 0x57 },
                },
            ],
        },
        TopMenu {
            title: "Ajuda".into(),
            items: vec![
                MenuLeaf {
                    label: "Ajuda do App".into(),
                    shortcut: "F1".into(),
                    action: MenuAction::Hotkey { ctrl: false, shift: false, alt: false, vk: 0x70 },
                },
            ],
        },
    ]
}

#[cfg(windows)]
pub fn read_active_app(ignore_pid: u32) -> Option<ActiveAppSnapshot> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetMenu, GetMenuItemCount, GetWindowThreadProcessId,
    };

    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }

    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == ignore_pid || pid == 0 {
        return None;
    }

    let app_name = resolve_app_name(hwnd, pid);
    let hmenu = unsafe { GetMenu(hwnd) };
    if !hmenu.0.is_null() {
        let top_count = unsafe { GetMenuItemCount(hmenu) };
        if top_count > 0 {
            let native_menus = extract_win32_menus(hwnd, hmenu, top_count.min(10));
            if !native_menus.is_empty() {
                return Some(ActiveAppSnapshot {
                    hwnd: hwnd.0 as isize,
                    app_name,
                    menus: native_menus,
                    is_native_menu: true,
                });
            }
        }
    }

    Some(ActiveAppSnapshot {
        hwnd: hwnd.0 as isize,
        app_name: app_name.clone(),
        menus: fallback_menus(hwnd.0 as isize, &app_name),
        is_native_menu: false,
    })
}

#[cfg(windows)]
fn resolve_app_name(hwnd: windows::Win32::Foundation::HWND, pid: u32) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;

    if let Ok(proc_h) = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                proc_h,
                PROCESS_NAME_WIN32,
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        let _ = unsafe { CloseHandle(proc_h) };
        if ok.is_ok() && len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            if let Some(stem) = std::path::Path::new(&full)
                .file_stem()
                .and_then(|s| s.to_str())
            {
                let nice = match stem.to_lowercase().as_str() {
                    "explorer" => "Finder".to_string(),
                    "msedge" => "Edge".to_string(),
                    "chrome" => "Chrome".to_string(),
                    "code" => "VS Code".to_string(),
                    "notepad" => "Notas".to_string(),
                    "windowsterminal" => "Terminal".to_string(),
                    _ => {
                        let mut c = stem.chars();
                        match c.next() {
                            Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                            None => stem.to_string(),
                        }
                    }
                };
                return nice;
            }
        }
    }

    let mut title = [0u16; 256];
    let n = unsafe { GetWindowTextW(hwnd, &mut title) };
    if n > 0 {
        let s = String::from_utf16_lossy(&title[..n as usize]);
        let short = s.split(" - ").last().unwrap_or(&s).trim();
        if !short.is_empty() {
            return short.to_string();
        }
    }
    "Desktop".to_string()
}

#[cfg(windows)]
fn extract_win32_menus(
    hwnd: windows::Win32::Foundation::HWND,
    hmenu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    top_count: i32,
) -> Vec<TopMenu> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMenuItemCount, GetMenuItemID, GetMenuStringW, GetSubMenu, MF_BYPOSITION,
    };

    let mut menus = Vec::new();
    for i in 0..top_count {
        let mut buf = [0u16; 128];
        let len = unsafe { GetMenuStringW(hmenu, i as u32, Some(&mut buf), MF_BYPOSITION) };
        if len <= 0 {
            continue;
        }
        let raw_title = String::from_utf16_lossy(&buf[..len as usize]);
        let title = raw_title.replace('&', "").trim().to_string();
        if title.is_empty() {
            continue;
        }

        let sub = unsafe { GetSubMenu(hmenu, i) };
        if sub.0.is_null() {
            continue;
        }
        let sub_count = unsafe { GetMenuItemCount(sub) }.min(24);
        let mut items = Vec::new();
        for j in 0..sub_count {
            let id = unsafe { GetMenuItemID(sub, j) };
            let mut sbuf = [0u16; 192];
            let slen = unsafe { GetMenuStringW(sub, j as u32, Some(&mut sbuf), MF_BYPOSITION) };
            if slen <= 0 {
                items.push(MenuLeaf {
                    label: String::new(),
                    shortcut: String::new(),
                    action: MenuAction::Separator,
                });
                continue;
            }
            let full = String::from_utf16_lossy(&sbuf[..slen as usize]).replace('&', "");
            let mut parts = full.split('\t');
            let label = parts.next().unwrap_or("").trim().to_string();
            let shortcut = parts.next().unwrap_or("").trim().to_string();
            if label.is_empty() || id == u32::MAX {
                continue;
            }
            items.push(MenuLeaf {
                label,
                shortcut,
                action: MenuAction::Win32Command {
                    hwnd: hwnd.0 as isize,
                    command_id: id,
                },
            });
        }
        if !items.is_empty() {
            menus.push(TopMenu { title, items });
        }
    }
    menus
}

#[cfg(windows)]
pub fn execute_action(action: &MenuAction) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VIRTUAL_KEY,
        VK_CONTROL, VK_MENU, VK_SHIFT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, SetForegroundWindow, WM_CLOSE, WM_COMMAND,
    };

    match *action {
        MenuAction::Win32Command { hwnd, command_id } => {
            if hwnd != 0 {
                let target = HWND(hwnd as *mut core::ffi::c_void);
                unsafe {
                    let _ = SetForegroundWindow(target);
                    let _ = PostMessageW(target, WM_COMMAND, WPARAM(command_id as usize), LPARAM(0));
                }
            }
        }
        MenuAction::CloseWindow { hwnd } => {
            if hwnd != 0 {
                let target = HWND(hwnd as *mut core::ffi::c_void);
                unsafe {
                    let _ = PostMessageW(target, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        MenuAction::Hotkey { ctrl, shift, alt, vk } => {
            let mut inputs: Vec<INPUT> = Vec::new();
            let push_key = |list: &mut Vec<INPUT>, key: u16, up: bool| {
                list.push(INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(key),
                            wScan: 0,
                            dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                });
            };
            if ctrl { push_key(&mut inputs, VK_CONTROL.0, false); }
            if shift { push_key(&mut inputs, VK_SHIFT.0, false); }
            if alt { push_key(&mut inputs, VK_MENU.0, false); }
            push_key(&mut inputs, vk, false);
            push_key(&mut inputs, vk, true);
            if alt { push_key(&mut inputs, VK_MENU.0, true); }
            if shift { push_key(&mut inputs, VK_SHIFT.0, true); }
            if ctrl { push_key(&mut inputs, VK_CONTROL.0, true); }
            unsafe {
                SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
            }
        }
        MenuAction::Separator => {}
    }
}

#[cfg(not(windows))]
pub fn read_active_app(_ignore_pid: u32) -> Option<ActiveAppSnapshot> {
    Some(ActiveAppSnapshot::default())
}

#[cfg(not(windows))]
pub fn execute_action(_action: &MenuAction) {}
