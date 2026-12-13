//! AppKit menu and event registrations must live on the main thread.
use super::{AppBackend, HotkeySignal, TraySignal, hotkeys::parse_global_hotkey};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use objc2_app_kit::{NSApplication, NSNormalWindowLevel, NSWorkspace};
use objc2_foundation::{
    NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSString,
};
use std::{
    ptr::NonNull,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tray_icon::{
    TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
static LOCK: AtomicBool = AtomicBool::new(false);
pub fn take_lock() -> bool {
    LOCK.swap(false, Ordering::AcqRel)
}
pub fn visible(on: Option<bool>) -> bool {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    let windows = app.windows();
    let has_visible_main = windows
        .iter()
        .any(|w| w.level() == NSNormalWindowLevel && w.isVisible());
    let has_floating_cards = windows.iter().any(|w| w.level() > NSNormalWindowLevel);
    let show = on.unwrap_or_else(|| !(app.isActive() && has_visible_main));
    if show {
        app.unhide(None);
        for w in windows.iter() {
            if w.level() == NSNormalWindowLevel {
                w.makeKeyAndOrderFront(None);
            }
        }
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    } else if has_floating_cards {
        // Keep floating desktop cards visible when hiding the main window on macOS.
        for w in windows.iter() {
            if w.level() == NSNormalWindowLevel {
                w.orderOut(None);
            }
        }
    } else {
        app.hide(None);
    }
    show
}
fn observe(center: &NSNotificationCenter, name: &str) {
    let block =
        block2::RcBlock::new(|_: NonNull<NSNotification>| LOCK.store(true, Ordering::Release));
    // Both the center and the observer live for the process lifetime.
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(&NSString::from_str(name)),
            None,
            None,
            &block,
        )
    };
    std::mem::forget(token);
}
pub fn start(backend: Arc<AppBackend>, cx: &mut gpui::App) {
    observe(
        &NSDistributedNotificationCenter::defaultCenter(),
        "com.apple.screenIsLocked",
    );
    let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
    for event in [
        "NSWorkspaceWillSleepNotification",
        "NSWorkspaceSessionDidResignActiveNotification",
        "NSWorkspaceScreensDidSleepNotification",
    ] {
        observe(&workspace, event);
    }
    observe(
        &NSNotificationCenter::defaultCenter(),
        "NSApplicationWillHideNotification",
    );
    let (tx, rx) = mpsc::channel();
    *backend.tray_rx.lock().unwrap() = Some(rx);
    let menu = Menu::new();
    for (id, title) in [
        ("show", "显示 MyNote"),
        ("capture", "快速记录"),
        ("card", "新建桌面卡片"),
        ("quit", "退出 MyNote"),
    ] {
        let _ = menu.append(&MenuItem::with_id(id, title, true, None));
    }
    let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("MyNote");
    if let Some(icon) = super::tray::make_tray_icon() {
        builder = builder.with_icon(icon);
    }
    let tray = builder.build().ok();
    let (sig, rx) = mpsc::channel();
    let (reload, updates) = mpsc::channel::<(String, String, String)>();
    *backend.hotkey_rx.lock().unwrap() = Some(rx);
    *backend.hotkey_reload_tx.lock().unwrap() = Some(reload.clone());
    let shortcuts = backend.config.read().unwrap().shortcuts.clone();
    let _ = reload.send((
        shortcuts.quick_capture,
        shortcuts.desktop_card,
        shortcuts.toggle_window,
    ));
    let manager = GlobalHotKeyManager::new().ok();
    cx.spawn(async move |cx| {
        let _tray = tray;
        let mut keys = Vec::new();
        loop {
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                let _ = tx.send(match ev.id.as_ref() {
                    "show" => TraySignal::ShowWindow,
                    "capture" => TraySignal::QuickCapture,
                    "card" => TraySignal::DesktopCard,
                    "quit" => TraySignal::Quit,
                    _ => continue,
                });
            }
            if let Some(ref m) = manager {
                while let Ok((a, card, b)) = updates.try_recv() {
                    for (key, _) in keys.drain(..) {
                        let _ = m.unregister(key);
                    }
                    for (spec, action) in [
                        (a, HotkeySignal::QuickCapture),
                        (card, HotkeySignal::DesktopCard),
                        (b, HotkeySignal::ToggleWindow),
                    ] {
                        if let Some(k) = parse_global_hotkey(&spec)
                            && m.register(k).is_ok()
                        {
                            keys.push((k, action));
                        }
                    }
                }
                while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
                    if ev.state == HotKeyState::Pressed
                        && let Some((_, a)) = keys.iter().find(|(k, _)| k.id() == ev.id)
                    {
                        let _ = sig.send(a.clone());
                    }
                }
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(50))
                .await;
        }
    })
    .detach();
}
