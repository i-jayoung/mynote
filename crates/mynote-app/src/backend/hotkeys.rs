//! System-wide global hotkeys (Quick Capture & Window Activation) with dynamic reload.

use super::AppBackend;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum HotkeySignal {
    QuickCapture,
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

pub fn spawn_global_hotkeys(backend: Arc<AppBackend>) {
    let (sig_tx, sig_rx) = mpsc::channel::<HotkeySignal>();
    let (reload_tx, reload_rx) = mpsc::channel::<(String, String, String)>();
    *backend.hotkey_rx.lock().unwrap() = Some(sig_rx);
    *backend.hotkey_reload_tx.lock().unwrap() = Some(reload_tx);

    let (init_cap, init_card, init_tog) = {
        let cfg = backend.config.read().unwrap();
        (
            cfg.shortcuts.quick_capture.clone(),
            cfg.shortcuts.desktop_card.clone(),
            cfg.shortcuts.toggle_window.clone(),
        )
    };

    std::thread::spawn(move || {
        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => m,
            Err(_) => return,
        };

        let mut hk_capture: Option<HotKey> = parse_global_hotkey(&init_cap);
        let mut hk_card: Option<HotKey> = parse_global_hotkey(&init_card);
        let mut hk_toggle: Option<HotKey> = parse_global_hotkey(&init_tog);
        if let Some(hk) = hk_capture {
            let _ = manager.register(hk);
        }
        if let Some(hk) = hk_card {
            let _ = manager.register(hk);
        }
        if let Some(hk) = hk_toggle {
            let _ = manager.register(hk);
        }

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

            // Handle dynamic shortcut updates
            while let Ok((new_cap, new_card, new_tog)) = reload_rx.try_recv() {
                if let Some(old) = hk_capture.take() {
                    let _ = manager.unregister(old);
                }
                if let Some(old) = hk_card.take() {
                    let _ = manager.unregister(old);
                }
                if let Some(old) = hk_toggle.take() {
                    let _ = manager.unregister(old);
                }
                hk_capture = parse_global_hotkey(&new_cap);
                hk_card = parse_global_hotkey(&new_card);
                hk_toggle = parse_global_hotkey(&new_tog);
                if let Some(hk) = hk_capture {
                    let _ = manager.register(hk);
                }
                if let Some(hk) = hk_card {
                    let _ = manager.register(hk);
                }
                if let Some(hk) = hk_toggle {
                    let _ = manager.register(hk);
                }
            }

            while let Ok(event) = receiver.try_recv() {
                if event.state == HotKeyState::Pressed {
                    if hk_capture.map(|h| h.id()) == Some(event.id) {
                        let _ = sig_tx.send(HotkeySignal::QuickCapture);
                    } else if hk_card.map(|h| h.id()) == Some(event.id) {
                        let _ = sig_tx.send(HotkeySignal::DesktopCard);
                    } else if hk_toggle.map(|h| h.id()) == Some(event.id) {
                        let _ = sig_tx.send(HotkeySignal::ToggleWindow);
                    }
                }
            }

            std::thread::sleep(Duration::from_millis(25));
        }
    });
}
