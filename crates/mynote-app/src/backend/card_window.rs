//! Cross-platform native floating window controller (Windows Win32 & macOS AppKit)
//! for MyNote desktop quick cards: topmost floating, work-area clamping, smooth frame
//! animation, cursor-delta dragging, and reliable global-hotkey focus activation.

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// Logical screen rectangle with top-left origin (`+x` right, `+y` down) across all platforms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DesktopRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl DesktopRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[cfg(test)]
    pub fn lerp(self, to: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            x: self.x + (to.x - self.x) * t,
            y: self.y + (to.y - self.y) * t,
            w: self.w + (to.w - self.w) * t,
            h: self.h + (to.h - self.h) * t,
        }
    }

    /// Clamps this rectangle inside `area` keeping at least `margin` px inset.
    pub fn clamp_into(self, area: DesktopRect, margin: f32) -> Self {
        let max_w = (area.w - margin * 2.0).max(160.0);
        let max_h = (area.h - margin * 2.0).max(80.0);
        let w = self.w.min(max_w);
        let h = self.h.min(max_h);
        let min_x = area.x + margin;
        let max_x = (area.right() - w - margin).max(min_x);
        let min_y = area.y + margin;
        let max_y = (area.bottom() - h - margin).max(min_y);
        Self {
            x: self.x.clamp(min_x, max_x),
            y: self.y.clamp(min_y, max_y),
            w,
            h,
        }
    }
}

/// Returns the active display's logical work area (excluding taskbar / menu bar / Dock).
pub fn active_work_area() -> DesktopRect {
    #[cfg(windows)]
    {
        win_impl::cursor_work_area()
    }
    #[cfg(target_os = "macos")]
    {
        mac_impl::cursor_work_area()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        DesktopRect::new(0.0, 0.0, 1440.0, 900.0)
    }
}

/// Platform handle to a floating desktop card window.
#[derive(Clone, Copy)]
pub struct NativeCardWindow {
    #[cfg(windows)]
    hwnd: isize,
    #[cfg(target_os = "macos")]
    ns_view: usize,
    #[cfg(not(any(windows, target_os = "macos")))]
    _stub: (),
}

impl NativeCardWindow {
    pub fn from_window(window: &Window) -> Option<Self> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            #[cfg(windows)]
            RawWindowHandle::Win32(h) => Some(Self { hwnd: h.hwnd.get() }),
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(h) => Some(Self {
                ns_view: h.ns_view.as_ptr() as usize,
            }),
            _ => None,
        }
    }

    /// Configures native floating/topmost properties so cards stay visible across app switches
    /// without cluttering the taskbar or hiding when the main app deactivates.
    pub fn configure_floating(&self) {
        #[cfg(windows)]
        win_impl::configure_floating(self.hwnd);
        #[cfg(target_os = "macos")]
        mac_impl::configure_floating(self.ns_view);
    }

    pub fn work_area(&self) -> DesktopRect {
        #[cfg(windows)]
        {
            win_impl::window_work_area(self.hwnd)
        }
        #[cfg(target_os = "macos")]
        {
            mac_impl::window_work_area(self.ns_view)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            active_work_area()
        }
    }

    pub fn frame(&self) -> Option<DesktopRect> {
        #[cfg(windows)]
        {
            win_impl::get_frame(self.hwnd)
        }
        #[cfg(target_os = "macos")]
        {
            mac_impl::get_frame(self.ns_view)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            None
        }
    }

    pub fn set_frame(&self, rect: DesktopRect) {
        #[cfg(windows)]
        win_impl::set_frame(self.hwnd, rect);
        #[cfg(target_os = "macos")]
        mac_impl::set_frame(self.ns_view, rect);
    }

    /// Moves the window to `(x, y)` without changing its size (avoids `WM_SIZE` /
    /// DirectX `ResizeBuffers` and macOS Metal drawable reallocations during animations & drags).
    pub fn set_position(&self, x: f32, y: f32) {
        #[cfg(windows)]
        win_impl::set_position(self.hwnd, x, y);
        #[cfg(target_os = "macos")]
        mac_impl::set_position(self.ns_view, x, y);
    }

    pub fn cursor_pos(&self) -> Option<(f32, f32)> {
        #[cfg(windows)]
        {
            win_impl::cursor_pos_for_window(self.hwnd)
        }
        #[cfg(target_os = "macos")]
        {
            mac_impl::cursor_pos()
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            None
        }
    }

    /// Use a single coordinate space for polling a floating tab. AppKit can
    /// dispatch synthetic exit events when a non-key panel is redrawn.
    pub fn pointer_inside(&self, margin: f32) -> Option<bool> {
        #[cfg(target_os = "macos")]
        let (x, y, w, h) = mac_impl::local_pointer(self.ns_view)?;
        #[cfg(not(target_os = "macos"))]
        let (x, y, w, h) = {
            let (x, y) = self.cursor_pos()?;
            let f = self.frame()?;
            (x - f.x, y - f.y, f.w, f.h)
        };
        Some(x >= -margin && y >= -margin && x <= w + margin && y <= h + margin)
    }

    pub fn bring_to_front_and_focus(&self) {
        #[cfg(windows)]
        win_impl::bring_to_front_and_focus(self.hwnd);
        #[cfg(target_os = "macos")]
        mac_impl::bring_to_front_and_focus(self.ns_view);
    }

    #[cfg(target_os = "macos")]
    pub fn restore_input_responder(&self) {
        mac_impl::restore_input_responder(self.ns_view);
    }

    /// Reveals a newly configured floating window (created with `show: false` so it never
    /// flashes as an unstyled `WS_OVERLAPPED` box before `WS_POPUP` + frame are applied).
    pub fn show_window(&self, activate: bool) {
        #[cfg(windows)]
        win_impl::show_window(self.hwnd, activate);
        #[cfg(target_os = "macos")]
        mac_impl::show_window(self.ns_view, activate);
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            let _ = activate;
        }
    }

    /// Refreshes OS-level window shadow after shape/size changes (macOS caches window
    /// shadow masks for transparent windows until invalidated).
    pub fn invalidate_shadow(&self) {
        #[cfg(target_os = "macos")]
        mac_impl::invalidate_shadow(self.ns_view);
    }
}

/// Returns true while the OS reports the requested mouse button is physically pressed.
/// Used during window drag/resize so dragging never loses tracking even if the cursor
/// briefly leaves the narrow 36px docked edge strip.
pub fn is_mouse_button_down(right: bool) -> bool {
    #[cfg(windows)]
    {
        win_impl::is_mouse_button_down(right)
    }
    #[cfg(target_os = "macos")]
    {
        mac_impl::is_mouse_button_down(right)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = right;
        false
    }
}

#[cfg(windows)]
mod win_impl {
    use super::DesktopRect;
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
        MonitorFromWindow,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetForegroundWindow,
        GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, SW_SHOW,
        SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow,
        WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
    };

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut core::ffi::c_void,
        cb_data: usize,
    }

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    /// Resets DWM's WindowCompositionAttribute accent policy to `ACCENT_DISABLED` (0).
    /// GPUI sets `ACCENT_ENABLE_TRANSPARENTGRADIENT` (2) for `WindowBackgroundAppearance::Transparent`,
    /// which on Windows 11 with `WS_EX_NOREDIRECTIONBITMAP` + `WS_POPUP` renders a solid `#010101`
    /// black backdrop box; DirectComposition (`DXGI_ALPHA_MODE_PREMULTIPLIED`) already handles
    /// crisp per-pixel transparency natively with `ACCENT_DISABLED`.
    unsafe fn disable_dwm_accent_backdrop(hwnd: HWND) {
        type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;
        let user32 = unsafe { GetModuleHandleA(c"user32.dll".as_ptr().cast()) };
        if user32.is_null() {
            return;
        }
        let Some(proc) =
            (unsafe { GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast()) })
        else {
            return;
        };
        let set_wca: SetWcaFn = unsafe { core::mem::transmute(proc) };
        let mut accent = AccentPolicy {
            accent_state: 0, // ACCENT_DISABLED
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: 0x13, // WCA_ACCENT_POLICY
            pv_data: (&raw mut accent).cast(),
            cb_data: core::mem::size_of::<AccentPolicy>(),
        };
        let _ = unsafe { set_wca(hwnd, &raw mut data) };
    }

    fn dpi_scale(hwnd: HWND) -> f32 {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 }
    }

    fn monitor_dpi_scale(mon: HMONITOR) -> f32 {
        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        if unsafe { GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) } == 0
            && dpi_x >= 96
        {
            dpi_x as f32 / 96.0
        } else {
            1.0
        }
    }

    fn monitor_work_area(mon: HMONITOR, scale: f32) -> DesktopRect {
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(mon, &mut info) } != 0 {
            let r = info.rcWork;
            DesktopRect::new(
                r.left as f32 / scale,
                r.top as f32 / scale,
                (r.right - r.left) as f32 / scale,
                (r.bottom - r.top) as f32 / scale,
            )
        } else {
            DesktopRect::new(0.0, 0.0, 1440.0, 900.0)
        }
    }

    pub fn cursor_work_area() -> DesktopRect {
        unsafe {
            let mut pt = POINT { x: 0, y: 0 };
            let _ = GetCursorPos(&mut pt);
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let scale = monitor_dpi_scale(mon);
            monitor_work_area(mon, scale)
        }
    }

    pub fn window_work_area(hwnd_raw: isize) -> DesktopRect {
        let hwnd = hwnd_raw as HWND;
        let scale = dpi_scale(hwnd);
        let mon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        monitor_work_area(mon, scale)
    }

    pub fn configure_floating(hwnd_raw: isize) {
        let hwnd = hwnd_raw as HWND;
        unsafe {
            // Switch from WS_OVERLAPPED (0x0) to true borderless WS_POPUP so Windows 10/11
            // never draws a 1px non-client outline, never enforces 136/144px min-width on
            // narrow 36px docked tabs, and never clips transparent rounded corners.
            let cur_style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let keep_visible = cur_style & WS_VISIBLE;
            let desired_style = WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN | keep_visible;
            if cur_style != desired_style {
                SetWindowLongW(hwnd, GWL_STYLE, desired_style as i32);
            }
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let desired_ex = ex | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            if desired_ex != ex {
                SetWindowLongW(hwnd, GWL_EXSTYLE, desired_ex as i32);
            }
            // Clear GPUI's ACCENT_ENABLE_TRANSPARENTGRADIENT so DWM never draws a black
            // `#010101` box behind DirectComposition premultiplied-alpha transparent areas.
            disable_dwm_accent_backdrop(hwnd);
            // Prevent Windows 11 DWM from forcing its own 8px corner clipping over our
            // custom transparent 12px rounded cards and flush right-edge docked tabs.
            let corner_pref = DWMWCP_DONOTROUND as u32;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &corner_pref as *const u32 as *const _,
                std::mem::size_of::<u32>() as u32,
            );
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
            );
        }
    }

    pub fn show_window(hwnd_raw: isize, activate: bool) {
        let hwnd = hwnd_raw as HWND;
        unsafe {
            ShowWindow(hwnd, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if activate {
                bring_to_front_and_focus(hwnd_raw);
            } else {
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
    }

    pub fn get_frame(hwnd_raw: isize) -> Option<DesktopRect> {
        let hwnd = hwnd_raw as HWND;
        let scale = dpi_scale(hwnd);
        let mut r = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if unsafe { GetWindowRect(hwnd, &mut r) } != 0 {
            Some(DesktopRect::new(
                r.left as f32 / scale,
                r.top as f32 / scale,
                (r.right - r.left) as f32 / scale,
                (r.bottom - r.top) as f32 / scale,
            ))
        } else {
            None
        }
    }

    pub fn set_frame(hwnd_raw: isize, rect: DesktopRect) {
        let hwnd = hwnd_raw as HWND;
        let scale = dpi_scale(hwnd);
        let x = (rect.x * scale).round() as i32;
        let y = (rect.y * scale).round() as i32;
        let w = (rect.w * scale).round().max(24.0) as i32;
        let h = (rect.h * scale).round().max(48.0) as i32;
        unsafe {
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    pub fn set_position(hwnd_raw: isize, x_log: f32, y_log: f32) {
        let hwnd = hwnd_raw as HWND;
        let scale = dpi_scale(hwnd);
        let x = (x_log * scale).round() as i32;
        let y = (y_log * scale).round() as i32;
        unsafe {
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    pub fn cursor_pos_for_window(hwnd_raw: isize) -> Option<(f32, f32)> {
        let hwnd = hwnd_raw as HWND;
        let scale = dpi_scale(hwnd);
        let mut pt = POINT { x: 0, y: 0 };
        if unsafe { GetCursorPos(&mut pt) } != 0 {
            Some((pt.x as f32 / scale, pt.y as f32 / scale))
        } else {
            None
        }
    }

    pub fn bring_to_front_and_focus(hwnd_raw: isize) {
        let hwnd = hwnd_raw as HWND;
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER,
            );
            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.is_null() {
                GetWindowThreadProcessId(fg, std::ptr::null_mut())
            } else {
                0
            };
            let attached =
                fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            if attached {
                AttachThreadInput(cur_tid, fg_tid, 0);
            }
        }
    }

    pub fn is_mouse_button_down(right: bool) -> bool {
        let vk = if right { VK_RBUTTON } else { VK_LBUTTON } as i32;
        unsafe { ((GetAsyncKeyState(vk) as u16) & 0x8000) != 0 }
    }
}

#[cfg(target_os = "macos")]
mod mac_impl {
    use super::DesktopRect;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_app_kit::{
        NSColor, NSEvent, NSFloatingWindowLevel, NSPanel, NSScreen, NSView, NSWindow,
        NSWindowCollectionBehavior, NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    fn primary_screen_height(mtm: MainThreadMarker) -> f64 {
        let screens = NSScreen::screens(mtm);
        if let Some(first) = screens.firstObject() {
            first.frame().size.height
        } else if let Some(main) = NSScreen::mainScreen(mtm) {
            main.frame().size.height
        } else {
            900.0
        }
    }

    fn appkit_rect_to_top_left(r: NSRect, primary_h: f64) -> DesktopRect {
        let top_y = primary_h - (r.origin.y + r.size.height);
        DesktopRect::new(
            r.origin.x as f32,
            top_y as f32,
            r.size.width as f32,
            r.size.height as f32,
        )
    }

    fn top_left_to_appkit_rect(r: DesktopRect, primary_h: f64) -> NSRect {
        let appkit_y = primary_h - (r.y as f64 + r.h as f64);
        NSRect::new(
            NSPoint::new(r.x as f64, appkit_y),
            NSSize::new(r.w as f64, r.h as f64),
        )
    }

    fn ns_window_from_view(ns_view_raw: usize) -> Option<Retained<NSWindow>> {
        if ns_view_raw == 0 {
            return None;
        }
        let view = unsafe { &*(ns_view_raw as *const NSView) };
        view.window()
    }

    pub fn cursor_work_area() -> DesktopRect {
        let Some(mtm) = MainThreadMarker::new() else {
            return DesktopRect::new(0.0, 28.0, 1440.0, 860.0);
        };
        let primary_h = primary_screen_height(mtm);
        let mouse = NSEvent::mouseLocation();
        let screens = NSScreen::screens(mtm);
        for screen in screens.iter() {
            let f = screen.frame();
            if mouse.x >= f.origin.x
                && mouse.x <= f.origin.x + f.size.width
                && mouse.y >= f.origin.y
                && mouse.y <= f.origin.y + f.size.height
            {
                return appkit_rect_to_top_left(screen.visibleFrame(), primary_h);
            }
        }
        if let Some(main) = NSScreen::mainScreen(mtm) {
            appkit_rect_to_top_left(main.visibleFrame(), primary_h)
        } else {
            DesktopRect::new(0.0, 28.0, 1440.0, 860.0)
        }
    }

    pub fn window_work_area(ns_view_raw: usize) -> DesktopRect {
        let Some(mtm) = MainThreadMarker::new() else {
            return DesktopRect::new(0.0, 28.0, 1440.0, 860.0);
        };
        let primary_h = primary_screen_height(mtm);
        if let Some(win) = ns_window_from_view(ns_view_raw)
            && let Some(screen) = win.screen()
        {
            return appkit_rect_to_top_left(screen.visibleFrame(), primary_h);
        }
        cursor_work_area()
    }

    pub fn configure_floating(ns_view_raw: usize) {
        let Some(win) = ns_window_from_view(ns_view_raw) else {
            return;
        };
        // Strip NSWindowStyleMask::Titled so macOS Sequoia/Tahoe does NOT apply its native
        // ~18px titled-window corner clipping mask (which would chop off the 4 corners of our
        // 12px pinned border and round the top/bottom of our 36px right-edge docked pill).
        let desired_mask = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        if win.styleMask() != desired_mask {
            win.setStyleMask(desired_mask);
            // A style change can detach the GPUI content view from the key
            // responder chain even though the GPUI input remains focused.
            restore_input_responder(ns_view_raw);
        }
        // Crucial on macOS: NSPanel defaults to hidesOnDeactivate = YES, which would
        // hide pinned & docked cards whenever the user clicks another application.
        win.setHidesOnDeactivate(false);
        win.setLevel(NSFloatingWindowLevel);
        win.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        win.setMovableByWindowBackground(false);
        win.setAcceptsMouseMovedEvents(true);
        win.setOpaque(false);
        win.setBackgroundColor(Some(&NSColor::clearColor()));
        win.setHasShadow(true);
        win.invalidateShadow();
        if let Ok(panel) = win.downcast::<NSPanel>() {
            panel.setFloatingPanel(true);
            panel.setBecomesKeyOnlyIfNeeded(false);
        }
    }

    pub fn invalidate_shadow(ns_view_raw: usize) {
        if let Some(win) = ns_window_from_view(ns_view_raw) {
            win.invalidateShadow();
        }
    }

    pub fn get_frame(ns_view_raw: usize) -> Option<DesktopRect> {
        let mtm = MainThreadMarker::new()?;
        let primary_h = primary_screen_height(mtm);
        let win = ns_window_from_view(ns_view_raw)?;
        Some(appkit_rect_to_top_left(win.frame(), primary_h))
    }

    pub fn set_frame(ns_view_raw: usize, rect: DesktopRect) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let primary_h = primary_screen_height(mtm);
        let Some(win) = ns_window_from_view(ns_view_raw) else {
            return;
        };
        let ns_rect = top_left_to_appkit_rect(rect, primary_h);
        win.setFrame_display(ns_rect, true);
    }

    pub fn set_position(ns_view_raw: usize, x: f32, y: f32) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let primary_h = primary_screen_height(mtm);
        let Some(win) = ns_window_from_view(ns_view_raw) else {
            return;
        };
        let cur_h = win.frame().size.height;
        let appkit_y = primary_h - (y as f64 + cur_h);
        win.setFrameOrigin(NSPoint::new(x as f64, appkit_y));
    }

    pub fn local_pointer(ns_view_raw: usize) -> Option<(f32, f32, f32, f32)> {
        let _mtm = MainThreadMarker::new()?;
        let win = ns_window_from_view(ns_view_raw)?;
        let point = win.mouseLocationOutsideOfEventStream();
        let size = win.frame().size;
        Some((
            point.x as f32,
            point.y as f32,
            size.width as f32,
            size.height as f32,
        ))
    }

    pub fn cursor_pos() -> Option<(f32, f32)> {
        let mtm = MainThreadMarker::new()?;
        let primary_h = primary_screen_height(mtm);
        let pt = NSEvent::mouseLocation();
        Some((pt.x as f32, (primary_h - pt.y) as f32))
    }

    pub fn restore_input_responder(ns_view_raw: usize) {
        let Some(_mtm) = MainThreadMarker::new() else {
            return;
        };
        let Some(win) = ns_window_from_view(ns_view_raw) else {
            return;
        };
        // The window handle points at the GPUI NSView, which implements
        // NSTextInputClient. Its NSWindow owns it for this synchronous call.
        let view = unsafe { &*(ns_view_raw as *const NSView) };
        win.makeFirstResponder(Some(view));
    }

    pub fn bring_to_front_and_focus(ns_view_raw: usize) {
        let Some(win) = ns_window_from_view(ns_view_raw) else {
            return;
        };
        win.makeKeyAndOrderFront(None);
        restore_input_responder(ns_view_raw);
        win.orderFrontRegardless();
    }

    pub fn show_window(ns_view_raw: usize, activate: bool) {
        if activate {
            bring_to_front_and_focus(ns_view_raw);
        } else if let Some(win) = ns_window_from_view(ns_view_raw) {
            win.orderFrontRegardless();
        }
    }

    pub fn is_mouse_button_down(right: bool) -> bool {
        let mask = NSEvent::pressedMouseButtons();
        if right {
            (mask & 2) != 0
        } else {
            (mask & 1) != 0
        }
    }
}
