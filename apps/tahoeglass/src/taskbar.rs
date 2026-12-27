#[cfg(windows)]
pub fn set_windows_taskbar_visible(visible: bool) {
    use windows::core::PCWSTR;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, ShowWindow, SW_HIDE, SW_SHOW};
    let cmd = if visible { SW_SHOW } else { SW_HIDE };
    unsafe {
        let cls: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        if let Ok(tray) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) {
            if !tray.0.is_null() {
                let _ = ShowWindow(tray, cmd);
            }
        }
        let sec_cls: Vec<u16> = "Shell_SecondaryTrayWnd\0".encode_utf16().collect();
        if let Ok(sec) = FindWindowW(PCWSTR(sec_cls.as_ptr()), PCWSTR::null()) {
            if !sec.0.is_null() {
                let _ = ShowWindow(sec, cmd);
            }
        }
    }
}

#[cfg(windows)]
pub fn spawn_watchdog() {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let guard = dir.join("tahoeglass-guard.exe");
            if guard.exists() {
                let pid = std::process::id().to_string();
                let _ = std::process::Command::new(guard).arg(pid).spawn();
            }
        }
    }
}

#[cfg(not(windows))]
pub fn set_windows_taskbar_visible(_visible: bool) {}

#[cfg(not(windows))]
pub fn spawn_watchdog() {}
