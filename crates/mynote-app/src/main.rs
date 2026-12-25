#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;
mod markdown_font;
mod theme;
mod ui;

use backend::{AppBackend, apply_window_branding, icon_art, register_main_window};
use gpui::{
    AppContext as _, AssetSource, Bounds, Menu, MenuItem, WindowBounds, WindowOptions, actions, px,
    size,
};
#[cfg(target_os = "macos")]
use gpui::{KeyBinding, point};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Root, Theme, ThemeMode, TitleBar};
use gpui_kit_assets::Assets;
use std::sync::OnceLock;
use ui::{MyNoteApp, bind_app_shortcuts};

actions!(mynote_app, [HideApp, AppQuit]);

gpui_kit_assets::icon_assets!(
    ExtraIcons,
    [
        Archive,
        ArchiveRestore,
        Lock,
        LockOpen,
        KeyRound,
        Pin,
        PinOff,
        ArrowRightToLine,
        ArrowUpRight,
        ArrowDownLeft,
        ArrowUpDown,
        ArrowLeftRight,
        Columns2,
        Eye,
        Files,
        Link,
        Unlink,
        GripVertical,
        ExternalLink,
        Clock,
        AlarmClock,
        Calendar,
        ChevronLeft,
        ChevronRight,
        ChevronDown,
        X,
        SquareCheck,
        ClipboardCheck,
        Paperclip,
        Pencil,
        Ellipsis,
        EyeOff,
        Circle,
        Tag,
        Check,
        CalendarDays,
        ArrowRight,
        Download,
        FileType,
        FileCode,
        File,
        FileText,
        Image,
        Folder,
        Star,
        ChevronUp,
        Plus
    ]
);

static LOGO_PNG_BYTES: OnceLock<Vec<u8>> = OnceLock::new();

fn logo_png() -> &'static [u8] {
    LOGO_PNG_BYTES.get_or_init(|| icon_art::render_logo_png(64))
}

struct AppAssets;

#[test]
fn archive_icons_are_bundled() {
    for path in ["icons/archive.svg", "icons/archive-restore.svg"] {
        assert!(AppAssets.load(path).unwrap().is_some(), "{path}");
    }
}

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if path == "mynote-logo.png" {
            return Ok(Some(std::borrow::Cow::Borrowed(logo_png())));
        }
        if path == "home-hills.svg" {
            return Ok(Some(std::borrow::Cow::Borrowed(include_bytes!(
                "../assets/home-hills.svg"
            ))));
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
        if "home-hills.svg".starts_with(path) {
            paths.push("home-hills.svg".into());
        }
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn configure_theme(cx: &mut gpui::App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        // Let every pane, including the typewriter, share the native fade and idle timer.
        theme.scrollbar_mode = gpui_component::scroll::ScrollbarMode::Scrolling;
        theme.highlight_theme = HighlightTheme::default_dark();
        theme.colors.background = crate::theme::bg2();
        theme.colors.foreground = crate::theme::fg();
        theme.colors.muted_foreground = crate::theme::fg2();
        theme.colors.muted = crate::theme::bg0();
        theme.colors.accent = crate::theme::amber_bg();
        theme.colors.accent_foreground = crate::theme::amber();
        theme.colors.link = crate::theme::teal();
        theme.colors.link_hover = crate::theme::amber();
        theme.colors.link_active = crate::theme::amber_hover();
        theme.colors.border = crate::theme::line2();
        theme.colors.table_head = crate::theme::bg3();
        theme.colors.table_head_foreground = crate::theme::fg();
        theme.colors.table_hover = crate::theme::hover_subtle();
        theme.colors.selection = gpui::rgba(0xe3b25f38).into();
        theme.colors.caret = crate::theme::amber();
    });
}

fn main() {
    let backend = AppBackend::start().expect("Failed to start MyNote backend");

    let startup = ui::StartupCatalog::start(&backend);
    let app = markdown_font::application()
        .with_assets(AppAssets)
        .with_http_client(std::sync::Arc::new(
            backend::image_loader::MyNoteHttpClient::new(backend.clone()),
        ));
    app.on_reopen(|cx| {
        cx.activate(true);
        backend::show_current_process_window();
        if let Some(win) = cx.windows().into_iter().next() {
            let _ = win.update(cx, |_, window, _| window.activate_window());
        }
    });
    app.run(move |cx| {
        cx.set_app_identity("app.mynote.desktop", "MyNote");
        gpui_component::init(cx);
        ui::desktop_card::DesktopCardManager::init(cx);
        #[cfg(target_os = "macos")]
        backend::mac::start(backend.clone(), cx);

        configure_theme(cx);

        let shortcuts = backend.config.read().unwrap().shortcuts.clone();
        bind_app_shortcuts(None, &shortcuts, cx);

        #[cfg(target_os = "macos")]
        {
            cx.bind_keys([
                KeyBinding::new("cmd-h", HideApp, None),
                KeyBinding::new("cmd-q", AppQuit, None),
            ]);
        }
        cx.on_action(|_: &HideApp, cx| {
            #[cfg(target_os = "macos")]
            {
                let _ = cx;
                backend::hide_current_process_window();
            }
            #[cfg(not(target_os = "macos"))]
            {
                cx.hide();
            }
        });
        cx.on_action(|_: &AppQuit, cx| ui::desktop_card::DesktopCardManager::request_quit(cx));
        cx.set_menus(vec![Menu {
            name: "MyNote".into(),
            items: vec![
                MenuItem::action("新建笔记", ui::NewNote),
                MenuItem::action("命令面板与搜索", ui::OpenPalette),
                MenuItem::action("设置…", ui::OpenSettings),
                MenuItem::separator(),
                MenuItem::action("隐藏 MyNote", HideApp),
                MenuItem::action("退出 MyNote", AppQuit),
            ],
            disabled: false,
        }]);

        let bounds = ui::initial_bounds(cx, &backend.config.read().unwrap()).unwrap_or_else(|| {
            let mut width = 1340.0_f32;
            let mut height = 820.0_f32;
            if let Some(screen) = cx.primary_display().map(|d| d.visible_bounds()) {
                width = width.min((f32::from(screen.size.width) - 24.).max(780.));
                height = height.min((f32::from(screen.size.height) - 24.).max(480.));
            }
            Bounds::centered(None, size(px(width), px(height)), cx)
        });
        let mut titlebar = TitleBar::title_bar_options();
        titlebar.title = Some("MyNote".into());
        titlebar.appears_transparent = true;
        #[cfg(target_os = "macos")]
        {
            // Vertically center native macOS traffic lights inside the 38px custom titlebar.
            titlebar.traffic_light_position = Some(point(px(12.), px(13.)));
        }
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(titlebar),
            app_owns_titlebar_drag: cfg!(target_os = "macos"),
            ..Default::default()
        };

        let backend_clone = backend.clone();
        cx.open_window(opts, move |window, cx| {
            window.set_window_title("MyNote");
            register_main_window(window);
            apply_window_branding();
            let view = cx.new(|cx| MyNoteApp::with_catalog(backend_clone, startup, window, cx));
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
    fn app_icons_are_bundled() {
        for icon in [
            IconName::Lock,
            IconName::LockOpen,
            IconName::KeyRound,
            IconName::Pin,
            IconName::PinOff,
            IconName::ArrowRightToLine,
            IconName::ArrowUpRight,
            IconName::ArrowDownLeft,
            IconName::ArrowUpDown,
            IconName::Files,
            IconName::Network,
            IconName::Link,
            IconName::Unlink,
            IconName::GripVertical,
            IconName::ExternalLink,
            IconName::Clock,
            IconName::AlarmClock,
            IconName::Calendar,
            IconName::ChevronLeft,
            IconName::ChevronRight,
            IconName::ChevronDown,
            IconName::X,
            IconName::SquareCheck,
            IconName::ClipboardCheck,
            IconName::Paperclip,
            IconName::Pencil,
            IconName::EyeOff,
            IconName::Circle,
            IconName::Tag,
            IconName::Check,
            IconName::CalendarDays,
            IconName::ArrowRight,
            IconName::Download,
            IconName::FileType,
            IconName::FileCode,
            IconName::File,
            IconName::FileText,
            IconName::Image,
            IconName::Folder,
            IconName::Star,
            IconName::ChevronUp,
            IconName::Plus,
        ] {
            let p = icon.path();
            let bytes = AppAssets
                .load(p.as_ref())
                .expect("asset load error")
                .unwrap_or_else(|| panic!("missing icon asset: {}", p));
            assert!(bytes.len() > 20, "empty svg for {}", p);
        }
    }

    #[test]
    fn sort_icon_renders_at_button_size() {
        use resvg::{tiny_skia, usvg};
        let path = IconName::ArrowUpDown.path();
        let svg = AppAssets.load(path.as_ref()).unwrap().unwrap();
        let tree =
            usvg::Tree::from_str(std::str::from_utf8(&svg).unwrap(), &Default::default()).unwrap();
        let mut image = tiny_skia::Pixmap::new(16, 16).unwrap();
        let scale = 16. / tree.size().width().max(tree.size().height());
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut image.as_mut(),
        );
        // A clickable button alone does not prove either arrow was painted.
        for side in [0..8, 8..16] {
            assert!(
                image
                    .data()
                    .chunks(16 * 4)
                    .any(|row| { side.clone().any(|x| row[x * 4 + 3] > 128) })
            );
        }
    }

    #[test]
    fn test_encrypt_shortcut_keystroke_parse() {
        let defaults = mynote_core::ShortcutConfig::default();
        let mut ids = std::collections::HashSet::new();
        for (spec, _) in crate::backend::hotkeys::bindings(&defaults) {
            let key = crate::backend::hotkeys::parse_global_hotkey(&spec).unwrap();
            assert!(ids.insert(key.id()));
        }
        assert_eq!(ids.len(), 5);
        assert!(
            !ids.contains(
                &crate::backend::hotkeys::parse_global_hotkey("ctrl-alt-s")
                    .unwrap()
                    .id()
            )
        );
        assert!(crate::backend::hotkeys::parse_global_hotkey("n").is_none());
        let spec = "ctrl-shift-s";
        assert_eq!(defaults.encrypt_note, spec);
        let ks = gpui::Keystroke::parse(spec).expect("valid GPUI keystroke");
        assert!(ks.modifiers.control);
        assert!(!ks.modifiers.platform);
        assert!(ks.modifiers.shift);
        assert!(!ks.modifiers.alt);
        assert_eq!(ks.key, "s");
    }
}
