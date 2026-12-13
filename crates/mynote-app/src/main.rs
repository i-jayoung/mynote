#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod theme;
mod ui;

use backend::{AppBackend, apply_window_branding, icon_art};
use gpui::{AppContext as _, AssetSource, Bounds, WindowBounds, WindowOptions, px, size};
use gpui_component::{Root, Theme, ThemeMode, TitleBar};
use gpui_kit_assets::Assets;
use std::sync::OnceLock;
use ui::{MyNoteApp, bind_app_shortcuts};

gpui_kit_assets::icon_assets!(ExtraIcons, [Lock, LockOpen, KeyRound]);

static LOGO_PNG_BYTES: OnceLock<Vec<u8>> = OnceLock::new();

fn logo_png() -> &'static [u8] {
    LOGO_PNG_BYTES.get_or_init(|| icon_art::render_logo_png(64))
}

struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == "mynote-logo.png" {
            return Ok(Some(std::borrow::Cow::Borrowed(logo_png())));
        }
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        Assets.load(path)
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<gpui::SharedString>> {
        let mut paths = Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        if "mynote-logo.png".starts_with(path) {
            paths.push("mynote-logo.png".into());
        }
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn main() {
    let backend = AppBackend::start().expect("Failed to start MyNote backend");

    gpui_platform::application()
        .with_assets(AppAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            #[cfg(target_os = "macos")]
            backend::mac::start(backend.clone(), cx);
            cx.set_reduce_motion(false);
            Theme::change(ThemeMode::Dark, None, cx);

            let shortcuts = backend.config.read().unwrap().shortcuts.clone();
            bind_app_shortcuts(None, &shortcuts, cx);

            let bounds = Bounds::centered(None, size(px(1240.), px(800.)), cx);
            let mut titlebar = TitleBar::title_bar_options();
            titlebar.title = Some("MyNote".into());
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(titlebar),
                ..Default::default()
            };

            let backend_clone = backend.clone();
            cx.open_window(opts, move |window, cx| {
                window.set_window_title("MyNote");
                apply_window_branding();
                let view = cx.new(|cx| MyNoteApp::new(backend_clone, window, cx));
                cx.new(|cx| Root::new(view, window, cx))
            })
            .detach();
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit_assets::IconName;

    #[test]
    fn test_lock_icons_loaded() {
        for icon in [IconName::Lock, IconName::LockOpen, IconName::KeyRound] {
            let p = icon.path();
            let bytes = AppAssets
                .load(p.as_ref())
                .expect("asset load error")
                .unwrap_or_else(|| panic!("missing icon asset: {}", p));
            assert!(bytes.len() > 20, "empty svg for {}", p);
        }
    }

    #[test]
    fn test_encrypt_shortcut_keystroke_parse() {
        let defaults = mynote_core::ShortcutConfig::default();
        assert_eq!(defaults.quick_capture, "alt-q");
        assert_eq!(defaults.toggle_window, "alt-e");
        assert_eq!(defaults.encrypt_note, "ctrl-shift-s");
        assert!(crate::backend::hotkeys::parse_global_hotkey(&defaults.quick_capture).is_some());
        assert!(crate::backend::hotkeys::parse_global_hotkey(&defaults.toggle_window).is_some());
        let ks = gpui::Keystroke::parse("ctrl-shift-s").expect("valid GPUI keystroke");
        assert!(ks.modifiers.control);
        assert!(ks.modifiers.shift);
        assert!(!ks.modifiers.alt);
        assert_eq!(ks.key, "s");
    }
}
