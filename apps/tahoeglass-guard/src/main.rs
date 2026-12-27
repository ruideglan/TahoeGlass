#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, INFINITE, PROCESS_SYNCHRONIZE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, ShowWindow, SW_SHOW};

    let args: Vec<String> = std::env::args().collect();
    let Some(pid) = args.get(1).and_then(|s| s.parse::<u32>().ok()) else {
        return;
    };

    unsafe {
        if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(handle, INFINITE);
            let _ = CloseHandle(handle);
        }

        // Restaura a barra de tarefas do Windows imediatamente caso o TahoeGlass feche ou trave
        let cls: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        if let Ok(tray) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) {
            if !tray.0.is_null() {
                let _ = ShowWindow(tray, SW_SHOW);
            }
        }
        let sec_cls: Vec<u16> = "Shell_SecondaryTrayWnd\0".encode_utf16().collect();
        if let Ok(sec) = FindWindowW(PCWSTR(sec_cls.as_ptr()), PCWSTR::null()) {
            if !sec.0.is_null() {
                let _ = ShowWindow(sec, SW_SHOW);
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {}
