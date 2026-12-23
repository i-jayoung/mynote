//! Read only the focused external control's selection after an explicit shortcut.
//! Never simulate copy or substitute unrelated clipboard contents.
use super::*;

impl MyNoteApp {
    pub(in crate::ui) fn capture_selection(&mut self, w: &mut Window, c: &mut Context<Self>) {
        if !available(self, c) || self.capture.selecting {
            return;
        }
        self.capture.selecting = true;
        let session = self.session.clone();
        c.spawn_in(w, async move |weak, c| {
            let result = c
                .background_executor()
                .spawn(async { selected_text() })
                .await;
            let _ = MyNoteApp::update_owner(&weak, c, |a, w, c| {
                if !Arc::ptr_eq(&session, &a.session) {
                    return;
                }
                if !std::mem::take(&mut a.capture.selecting) {
                    return;
                }
                if !available(a, c) {
                    return;
                }
                a.open_quick_capture(w, c);
                let text = result.filter(|t| !t.trim().is_empty());
                if let Some(h) = a.capture.window
                    && let Some(input) = a.capture.input.clone()
                {
                    let _ = h.update(c, |_, w, c| {
                        if let Some(t) = text {
                            input.update(c, |i, c| {
                                let end = i.value().len();
                                i.set_selected_range(end..end, c);
                                i.insert(format!("{}{t}", if end == 0 { "" } else { "\n" }), w, c);
                            });
                        } else if let Some(p) = a.capture.popup.as_ref() {
                            let _ = p.update(c, |p, c| {
                                p.error = Some(MISSING);
                                c.notify()
                            });
                        }
                    });
                } else if let Some(t) = text {
                    if !a.capture.draft.is_empty() {
                        a.capture.draft.push('\n');
                    }
                    a.capture.draft.push_str(&t);
                } else {
                    a.capture.notice = Some(MISSING);
                }
            });
        })
        .detach();
    }
}

#[cfg(target_os = "macos")]
const MISSING: &str = "未读到选区，请检查辅助功能权限，或复制后粘贴";
#[cfg(not(target_os = "macos"))]
const MISSING: &str = "未读到选区，请先选中文字，或复制后粘贴";

#[cfg(windows)]
fn selected_text() -> Option<String> {
    use windows::Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::{
            CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId,
        },
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    // The apartment and all COM references live only on this worker thread.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let element = automation.GetFocusedElement().ok()?;
        if element.CurrentIsPassword().ok()?.as_bool()
            || element.CurrentProcessId().ok()? as u32 == std::process::id()
        {
            return None;
        }
        let pattern: IUIAutomationTextPattern =
            element.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
        let selection = pattern.GetSelection().ok()?;
        let mut parts = Vec::new();
        for i in 0..selection.Length().ok()? {
            let s = selection.GetElement(i).ok()?.GetText(-1).ok()?.to_string();
            if !s.is_empty() {
                parts.push(s);
            }
        }
        Some(parts.join("\n"))
    }
}

#[cfg(target_os = "macos")]
fn selected_text() -> Option<String> {
    use std::ffi::{CStr, c_char, c_void};
    type Ref = *const c_void;
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXUIElementCreateSystemWide() -> Ref;
        fn AXUIElementCopyAttributeValue(e: Ref, key: Ref, out: *mut Ref) -> i32;
        fn AXUIElementGetPid(e: Ref, pid: *mut i32) -> i32;
        fn AXUIElementGetTypeID() -> usize;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(v: Ref);
        fn CFGetTypeID(v: Ref) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFStringCreateWithCString(allocator: Ref, s: *const c_char, encoding: u32) -> Ref;
        fn CFStringGetLength(s: Ref) -> isize;
        fn CFStringGetCString(s: Ref, buffer: *mut c_char, length: isize, encoding: u32) -> u8;
    }
    const UTF8: u32 = 0x08000100;
    struct Owned(Ref);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CFRelease(self.0) }
        }
    }
    impl Owned {
        fn take(r: Ref) -> Option<Self> {
            (!r.is_null()).then(|| Self(r))
        }
        fn attr(&self, key: &CStr) -> Option<Self> {
            unsafe {
                let attr = Self::take(CFStringCreateWithCString(
                    std::ptr::null(),
                    key.as_ptr(),
                    UTF8,
                ))?;
                let mut result = std::ptr::null();
                if AXUIElementCopyAttributeValue(self.0, attr.0, &mut result) != 0 {
                    return None;
                }
                Self::take(result)
            }
        }
    }
    unsafe {
        let system = Owned::take(AXUIElementCreateSystemWide())?;
        let el = system.attr(c"AXFocusedUIElement")?;
        let mut pid = 0;
        if CFGetTypeID(el.0) != AXUIElementGetTypeID()
            || AXUIElementGetPid(el.0, &mut pid) != 0
            || pid as u32 == std::process::id()
        {
            return None;
        }
        let text = el.attr(c"AXSelectedText")?;
        if CFGetTypeID(text.0) != CFStringGetTypeID() {
            return None;
        }
        let length = CFStringGetLength(text.0).checked_mul(4)?.checked_add(1)?;
        let mut buffer = vec![0u8; usize::try_from(length).ok()?];
        if CFStringGetCString(text.0, buffer.as_mut_ptr().cast(), length, UTF8) == 0 {
            return None;
        }
        Some(
            CStr::from_bytes_until_nul(&buffer)
                .ok()?
                .to_string_lossy()
                .into_owned(),
        )
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
fn selected_text() -> Option<String> {
    None
}
