//! Shared global shortcuts for the Windows message pump and macOS main loop.

use super::AppBackend;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeySignal {
    NewNote,
    OpenPalette,
    QuickCapture,
    CaptureSelection,
    DesktopCard,
    ToggleWindow,
}

/// Parses a GPUI canonical shortcut string (e.g. `"ctrl-shift-space"`) into an OS `HotKey`.
pub fn parse_global_hotkey(spec: &str) -> Option<HotKey> {
    let mut mods = Modifiers::empty();
    let mut code: Option<Code> = None;

    for part in spec.split('-').map(|s| s.trim().to_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "alt" | "option" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            "cmd" | "command" | "super" | "win" | "meta" | "platform" => mods |= Modifiers::META,
            "secondary" => {
                if cfg!(target_os = "macos") {
                    mods |= Modifiers::META;
                } else {
                    mods |= Modifiers::CONTROL;
                }
            }
            k => {
                code = parse_key_code(k);
            }
        }
    }

    let c = code?;
    // A former in-app shortcut must never take over ordinary typing system-wide.
    if !mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META)
        && !matches!(
            c,
            Code::F1
                | Code::F2
                | Code::F3
                | Code::F4
                | Code::F5
                | Code::F6
                | Code::F7
                | Code::F8
                | Code::F9
                | Code::F10
                | Code::F11
                | Code::F12
        )
    {
        return None;
    }
    let m = if mods.is_empty() { None } else { Some(mods) };
    Some(HotKey::new(m, c))
}

fn parse_key_code(k: &str) -> Option<Code> {
    match k {
        "a" => Some(Code::KeyA),
        "b" => Some(Code::KeyB),
        "c" => Some(Code::KeyC),
        "d" => Some(Code::KeyD),
        "e" => Some(Code::KeyE),
        "f" => Some(Code::KeyF),
        "g" => Some(Code::KeyG),
        "h" => Some(Code::KeyH),
        "i" => Some(Code::KeyI),
        "j" => Some(Code::KeyJ),
        "k" => Some(Code::KeyK),
        "l" => Some(Code::KeyL),
        "m" => Some(Code::KeyM),
        "n" => Some(Code::KeyN),
        "o" => Some(Code::KeyO),
        "p" => Some(Code::KeyP),
        "q" => Some(Code::KeyQ),
        "r" => Some(Code::KeyR),
        "s" => Some(Code::KeyS),
        "t" => Some(Code::KeyT),
        "u" => Some(Code::KeyU),
        "v" => Some(Code::KeyV),
        "w" => Some(Code::KeyW),
        "x" => Some(Code::KeyX),
        "y" => Some(Code::KeyY),
        "z" => Some(Code::KeyZ),
        "0" => Some(Code::Digit0),
        "1" => Some(Code::Digit1),
        "2" => Some(Code::Digit2),
        "3" => Some(Code::Digit3),
        "4" => Some(Code::Digit4),
        "5" => Some(Code::Digit5),
        "6" => Some(Code::Digit6),
        "7" => Some(Code::Digit7),
        "8" => Some(Code::Digit8),
        "9" => Some(Code::Digit9),
        "space" => Some(Code::Space),
        "enter" => Some(Code::Enter),
        "tab" => Some(Code::Tab),
        "up" => Some(Code::ArrowUp),
        "down" => Some(Code::ArrowDown),
        "left" => Some(Code::ArrowLeft),
        "right" => Some(Code::ArrowRight),
        "f1" => Some(Code::F1),
        "f2" => Some(Code::F2),
        "f3" => Some(Code::F3),
        "f4" => Some(Code::F4),
        "f5" => Some(Code::F5),
        "f6" => Some(Code::F6),
        "f7" => Some(Code::F7),
        "f8" => Some(Code::F8),
        "f9" => Some(Code::F9),
        "f10" => Some(Code::F10),
        "f11" => Some(Code::F11),
        "f12" => Some(Code::F12),
        "," => Some(Code::Comma),
        "." => Some(Code::Period),
        "\\" => Some(Code::Backslash),
        "/" => Some(Code::Slash),
        _ => None,
    }
}

pub type Bindings = [(String, HotkeySignal); 6];

pub fn bindings(s: &mynote_core::ShortcutConfig) -> Bindings {
    [
        (s.new_note.clone(), HotkeySignal::NewNote),
        (s.quick_capture.clone(), HotkeySignal::QuickCapture),
        (s.capture_selection.clone(), HotkeySignal::CaptureSelection),
        (s.desktop_card.clone(), HotkeySignal::DesktopCard),
        (s.toggle_window.clone(), HotkeySignal::ToggleWindow),
        (s.open_palette.clone(), HotkeySignal::OpenPalette),
    ]
}

pub fn register(
    manager: Option<&GlobalHotKeyManager>,
    active: &mut Vec<(HotKey, HotkeySignal)>,
    bindings: Bindings,
    backend: &AppBackend,
) {
    if let Some(manager) = manager {
        for (key, _) in active.drain(..) {
            let _ = manager.unregister(key);
        }
    }
    let mut failures = Vec::new();
    for (spec, action) in bindings {
        if spec.is_empty() {
            continue;
        }
        if let Some(manager) = manager
            && let Some(key) = parse_global_hotkey(&spec)
            && manager.register(key).is_ok()
        {
            active.push((key, action));
        } else {
            failures.push(spec);
        }
    }
    *backend.hotkey_failures.write().unwrap() = failures;
}

pub fn spawn_global_hotkeys(backend: Arc<AppBackend>) {
    let (sig_tx, sig_rx) = mpsc::channel::<HotkeySignal>();
    let (reload_tx, reload_rx) = mpsc::channel::<Bindings>();
    *backend.hotkey_rx.lock().unwrap() = Some(sig_rx);
    *backend.hotkey_reload_tx.lock().unwrap() = Some(reload_tx);
    backend.reload_hotkeys(&backend.config.read().unwrap());
    std::thread::spawn(move || {
        let manager = GlobalHotKeyManager::new().ok();
        let mut active = Vec::new();
        let receiver = GlobalHotKeyEvent::receiver();
        loop {
            // Pump Win32 message queue on this thread so Windows delivers WM_HOTKEY to global-hotkey
            #[cfg(windows)]
            {
                use windows_sys::Win32::UI::WindowsAndMessaging::{
                    DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
                };
                let mut msg: MSG = unsafe { std::mem::zeroed() };
                unsafe {
                    while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
            }

            while let Ok(bindings) = reload_rx.try_recv() {
                register(manager.as_ref(), &mut active, bindings, &backend);
            }
            while let Ok(event) = receiver.try_recv() {
                if event.state == HotKeyState::Pressed
                    && let Some((_, action)) = active.iter().find(|(k, _)| k.id() == event.id)
                {
                    let _ = sig_tx.send(*action);
                }
            }

            std::thread::sleep(Duration::from_millis(25));
        }
    });
}
