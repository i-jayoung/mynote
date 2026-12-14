//! Windows System Tray icon, context menu, and hide/restore window helpers.

use super::AppBackend;
use super::icon_art::render_logo_rgba;
use std::sync::{Arc, mpsc};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone)]
pub enum TraySignal {
    ShowWindow,
    QuickCapture,
    DesktopCard,
    Quit,
}

pub(super) fn make_tray_icon() -> Option<Icon> {
    let size = 32u32;
    let rgba = render_logo_rgba(size);
    Icon::from_rgba(rgba, size, size).ok()
}

pub fn spawn_tray_icon(backend: Arc<AppBackend>) {
    let (tx, rx) = mpsc::channel::<TraySignal>();
    *backend.tray_rx.lock().unwrap() = Some(rx);

    std::thread::spawn(move || {
        let show_item = MenuItem::with_id("show", "显示 MyNote", true, None);
        let cap_item = MenuItem::with_id("capture", "快速记录", true, None);
        let card_item = MenuItem::with_id("card", "新建桌面卡片", true, None);
        let quit_item = MenuItem::with_id("quit", "退出 MyNote", true, None);
        let menu = Menu::new();
        let _ = menu.append(&show_item);
        let _ = menu.append(&cap_item);
        let _ = menu.append(&card_item);
        let _ = menu.append(&quit_item);

        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("MyNote");
        if let Some(icon) = make_tray_icon() {
            builder = builder.with_icon(icon);
        }
        let _tray = match builder.build() {
            Ok(t) => t,
            Err(_) => return,
        };

        let menu_rx = MenuEvent::receiver();
        let tray_rx = TrayIconEvent::receiver();

        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
            };
            let mut msg: MSG = unsafe { std::mem::zeroed() };
            loop {
                unsafe {
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                while let Ok(ev) = menu_rx.try_recv() {
                    match ev.id.0.as_str() {
                        "show" => {
                            #[cfg(windows)]
                            win_vis::show_async();
                            let _ = tx.send(TraySignal::ShowWindow);
                        }
                        "capture" => {
                            #[cfg(windows)]
                            win_vis::show_async();
                            let _ = tx.send(TraySignal::QuickCapture);
                        }
                        "card" => {
                            let _ = tx.send(TraySignal::DesktopCard);
                        }
                        "quit" => {
                            let _ = tx.send(TraySignal::Quit);
                        }
                        _ => {}
                    }
                }
                while let Ok(ev) = tray_rx.try_recv() {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = ev
                    {
                        #[cfg(windows)]
                        win_vis::show_async();
                        let _ = tx.send(TraySignal::ShowWindow);
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
    });
}

#[cfg(windows)]
mod win_vis {
    use super::super::icon_art::render_logo_png;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, CreateIconFromResourceEx, EnumWindows, GW_OWNER, GWL_EXSTYLE,
        GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowThreadProcessId, HICON, ICON_BIG,
        ICON_SMALL, IsIconic, IsWindow, IsWindowVisible, SW_HIDE, SW_RESTORE, SW_SHOW,
        SendMessageW, SetForegroundWindow, SetWindowTextW, ShowWindow, ShowWindowAsync, WM_SETICON,
        WS_EX_TOOLWINDOW,
    };

    static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

    pub fn set_main_hwnd(raw: isize) {
        MAIN_HWND.store(raw, Ordering::Release);
    }

    unsafe extern "system" fn find_main_hwnd(hwnd: HWND, lparam: LPARAM) -> i32 {
        let target_pid = std::process::id();
        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != target_pid {
                return 1;
            }
            // Skip owned / tool windows (e.g., tray, hotkey & floating desktop card windows)
            if !GetWindow(hwnd, GW_OWNER).is_null() {
                return 1;
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW) != 0 {
                return 1;
            }
            let out = &mut *(lparam as *mut Option<HWND>);
            *out = Some(hwnd);
            0
        }
    }

    fn get_main_hwnd() -> Option<HWND> {
        let cached = MAIN_HWND.load(Ordering::Acquire);
        if cached != 0 {
            let hwnd = cached as HWND;
            if unsafe { IsWindow(hwnd) } != 0 {
                return Some(hwnd);
            }
        }
        let mut found: Option<HWND> = None;
        unsafe {
            EnumWindows(
                Some(find_main_hwnd),
                (&mut found as *mut Option<HWND>) as LPARAM,
            );
        }
        if let Some(h) = found {
            MAIN_HWND.store(h as isize, Ordering::Release);
        }
        found
    }

    pub fn create_hicon_from_logo(size: u32) -> HICON {
        let png = render_logo_png(size);
        unsafe {
            CreateIconFromResourceEx(
                png.as_ptr(),
                png.len() as u32,
                1,
                0x0003_0000,
                size as i32,
                size as i32,
                0,
            )
        }
    }

    pub fn apply_branding() {
        let Some(hwnd) = get_main_hwnd() else {
            return;
        };
        let title_wide: Vec<u16> = "MyNote\0".encode_utf16().collect();
        let big = create_hicon_from_logo(64);
        let small = create_hicon_from_logo(32);
        unsafe {
            SetWindowTextW(hwnd, title_wide.as_ptr());
            if !big.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_BIG as WPARAM, big as LPARAM);
            }
            if !small.is_null() {
                SendMessageW(hwnd, WM_SETICON, ICON_SMALL as WPARAM, small as LPARAM);
            }
        }
    }

    pub fn hide() {
        if let Some(hwnd) = get_main_hwnd() {
            unsafe {
                ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    /// Non-blocking show for background threads (tray icon) to avoid cross-thread
    /// `SendMessage` deadlocks with the UI message pump; the UI thread finishes focus activation.
    pub fn show_async() {
        if let Some(hwnd) = get_main_hwnd() {
            unsafe {
                ShowWindowAsync(hwnd, SW_SHOW);
                if IsIconic(hwnd) != 0 {
                    ShowWindowAsync(hwnd, SW_RESTORE);
                }
            }
        }
    }

    pub fn show() {
        if let Some(hwnd) = get_main_hwnd() {
            unsafe {
                ShowWindow(hwnd, SW_SHOW);
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
            }
        }
    }

    /// Toggles the main window: hides to tray if currently visible & focused, otherwise shows & activates.
    /// Returns `true` if the window is now shown.
    pub fn toggle() -> bool {
        let Some(hwnd) = get_main_hwnd() else {
            return false;
        };
        unsafe {
            let visible = IsWindowVisible(hwnd) != 0;
            let minimized = IsIconic(hwnd) != 0;
            let foreground = GetForegroundWindow() == hwnd;
            if visible && !minimized && foreground {
                ShowWindow(hwnd, SW_HIDE);
                false
            } else {
                ShowWindow(hwnd, SW_SHOW);
                if minimized {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                true
            }
        }
    }
}

pub fn hide_current_process_window() {
    #[cfg(windows)]
    win_vis::hide();
    #[cfg(target_os = "macos")]
    super::mac::visible(Some(false));
}

pub fn show_current_process_window() {
    #[cfg(windows)]
    win_vis::show();
    #[cfg(target_os = "macos")]
    super::mac::visible(Some(true));
}

pub fn toggle_current_process_window() -> bool {
    #[cfg(windows)]
    {
        win_vis::toggle()
    }
    #[cfg(target_os = "macos")]
    return super::mac::visible(None);
    #[cfg(not(any(windows, target_os = "macos")))]
    true
}

pub fn apply_window_branding() {
    #[cfg(windows)]
    win_vis::apply_branding();
}

pub fn register_main_window(window: &gpui::Window) {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(h) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(w) = h.as_raw()
        {
            win_vis::set_main_hwnd(w.hwnd.get());
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::win_vis::create_hicon_from_logo;

    #[test]
    fn test_win32_hicon_creation() {
        let h32 = create_hicon_from_logo(32);
        let h64 = create_hicon_from_logo(64);
        assert!(!h32.is_null(), "32x32 Win32 HICON creation failed");
        assert!(!h64.is_null(), "64x64 Win32 HICON creation failed");
    }
}
