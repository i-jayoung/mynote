use super::helpers::Pressable as _;
use super::helpers::action_btn;
use super::*;
mod references;
pub(super) fn indexed_files(body: &str) -> Vec<(String, String)> {
    if !body.contains("assets/") {
        return vec![];
    }
    references::parse(body)
        .into_iter()
        .map(|r| (r.name, r.path))
        .collect()
}
use gpui::{
    Image, ImageFormat, MouseButton, Pixels, Point, StatefulInteractiveElement, StyledImage,
};
use gpui_component::Sizable as _;
use gpui_component::scroll::ScrollableElement as _;
pub(super) use references::asset_path;
use references::{Reference, parse};

#[derive(Default)]
pub(super) struct Browser {
    origin: Option<(String, bool)>,
    items: Vec<Reference>,
    bytes: Option<usize>,
    text: Option<String>,
    selected: Option<usize>,
    image: Option<Arc<Image>>,
    message: String,
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<Point<Pixels>>,
    page: usize,
}

pub(super) fn image_format(path: &str) -> Option<ImageFormat> {
    let ext = std::path::Path::new(path)
        .extension()?
        .to_str()?
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => {
            ImageFormat::from_mime_type(&format!("image/{ext}"))
        }
        _ => None,
    }
}

impl Browser {
    fn reset(&mut self) {
        self.zoom = 1.;
        self.pan = Default::default();
        self.drag = None;
    }
}

impl MyNoteApp {
    #[cfg(all(test, windows))]
    pub(super) fn check_note_assets(&mut self, other: &str, w: &mut Window, c: &mut Context<Self>) {
        self.open_assets(c);
        assert_eq!(
            self.assets
                .items
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["报价.pdf", "照片.png", "README.md", "失效文件.txt"]
        );
        self.select_asset(1, c);
        assert!(self.assets.image.is_some());
        self.select_asset(3, c);
        assert!(self.assets.image.is_none() && self.assets.bytes.is_none());
        self.select_asset(2, c);
        assert_eq!(self.assets.text.as_deref(), Some("预览内容"));
        self.close_overlay(c);
        self.split_with(other, None, w, c);
        self.prepare_side(w, c);
        self.open_note_assets(true, c);
        assert!(self.assets.items.is_empty());
        self.close_overlay(c);
        self.open_note_assets(false, c);
        assert_eq!(self.assets.items.len(), 4);
        self.select_asset(2, c);
    }

    fn asset_note(&self, side: bool) -> Option<&Note> {
        if self.guard.locked || self.is_trash_view() {
            return None;
        }
        let n = if side {
            self.asset_side()?.0
        } else {
            self.active_note.as_ref()?
        };
        (!n.encrypted).then_some(n)
    }

    fn note_attachments(&self, side: bool, c: &App) -> Vec<Reference> {
        let Some(n) = self.asset_note(side) else {
            return vec![];
        };
        if side && let Some((_, body)) = self.asset_side() {
            return parse(&body.read(c).value());
        }
        if !side && self.dirty_body {
            return parse(&self.body_input.read(c).value());
        }
        parse(&n.body)
    }

    pub(super) fn check_asset_source(&mut self, c: &mut Context<Self>) {
        if self.overlay == ActiveOverlay::Assets
            && let Some((id, side)) = &self.assets.origin
            && self.asset_note(*side).is_none_or(|n| n.id != *id)
        {
            self.close_overlay(c);
        }
    }

    pub(super) fn export_attachment(&mut self, url: &str, side: bool, c: &mut Context<Self>) {
        let Some(path) = asset_path(url) else {
            self.show_toast("附件路径无效", false, c);
            return;
        };
        self.export_note_file(&path, side, c);
    }

    fn export_note_file(&mut self, path: &str, side: bool, c: &mut Context<Self>) {
        let Some(note) = self.asset_note(side) else {
            return;
        };
        let id = note.id.clone();
        let Some(Reference { name, path }) = self
            .note_attachments(side, c)
            .into_iter()
            .find(|r| r.path == path)
        else {
            self.show_toast("当前笔记已不再引用这个附件", false, c);
            return;
        };
        let session = self.session.clone();
        c.spawn(async move |weak, c| {
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title("附件另存为")
                .set_file_name(&name)
                .save_file()
                .await
            else {
                return;
            };
            let Ok(Some(data)) = weak.update(c, |a, c| {
                if !Arc::ptr_eq(&a.session, &session)
                    || app_lock::locked(c)
                    || a.guard.locked
                    || a.guard.exclusive()
                    || a.asset_note(side).is_none_or(|n| n.id != id)
                    || !a.note_attachments(side, c).iter().any(|r| r.path == path)
                {
                    return None;
                }
                let data = {
                    let vault = a.backend.vault.read().unwrap();
                    if vault.root() != a.config.vault_path || vault.locked() {
                        return None;
                    }
                    vault.preview_asset(&path)
                };
                if data.is_err() {
                    a.show_toast("无法读取附件，请检查是否已同步", false, c);
                }
                data.ok()
            }) else {
                return;
            };
            let ok = file.write(&data).await.is_ok();
            let _ = weak.update(c, |a, c| {
                if Arc::ptr_eq(&a.session, &session) {
                    a.show_toast(
                        if ok {
                            "附件已导出"
                        } else {
                            "导出附件失败"
                        },
                        false,
                        c,
                    );
                }
            });
        })
        .detach();
    }

    pub(super) fn open_assets(&mut self, c: &mut Context<Self>) {
        self.open_note_assets(false, c);
    }

    pub(super) fn open_note_assets(&mut self, side: bool, c: &mut Context<Self>) {
        self.open_asset_at(side, None, c)
    }

    pub(super) fn open_asset_at(&mut self, side: bool, path: Option<&str>, c: &mut Context<Self>) {
        let Some(note) = self.asset_note(side) else {
            return;
        };
        let items = self.note_attachments(side, c);
        let index = if let Some(path) = path {
            let Some(i) = items.iter().position(|item| item.path == path) else {
                self.show_toast("附件已变更，请重新搜索", false, c);
                return;
            };
            i
        } else {
            0
        };
        self.assets = Browser {
            origin: Some((note.id.clone(), side)),
            items,
            ..Default::default()
        };
        self.open_overlay(ActiveOverlay::Assets, c);
        if !self.assets.items.is_empty() {
            self.select_asset(index, c);
        }
    }

    fn select_asset(&mut self, index: usize, c: &mut Context<Self>) {
        let browser = &mut self.assets;
        let Some(path) = browser.items.get(index).map(|r| r.path.clone()) else {
            return;
        };
        browser.reset();
        browser.selected = Some(index);
        browser.image = None;
        browser.text = None;
        browser.bytes = None;
        browser.message = "文件不可用，请检查同步状态或文件大小".into();
        let vault = self.backend.vault.read().unwrap();
        if vault.root() == self.config.vault_path
            && !vault.locked()
            && let Ok(bytes) = vault.preview_asset(&path)
        {
            browser.bytes = Some(bytes.len());
            browser.message = "此文件可另存到本机后查看".into();
            if let Some(format) = image_format(&path) {
                browser.image = Some(Arc::new(Image::from_bytes(format, bytes)));
            } else if matches!(
                path.rsplit('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .as_str(),
                "md" | "markdown"
                    | "txt"
                    | "csv"
                    | "tsv"
                    | "json"
                    | "log"
                    | "yaml"
                    | "yml"
                    | "toml"
                    | "xml"
                    | "rs"
                    | "js"
                    | "ts"
                    | "py"
                    | "css"
                    | "html"
            ) {
                const LIMIT: usize = 32 * 1024;
                if bytes.is_empty() {
                    browser.message = "这是一个空文件".into();
                } else if let Ok(text) = std::str::from_utf8(&bytes) {
                    browser.text = Some(if text.len() > LIMIT {
                        format!(
                            "{}\n\n… 仅预览前 32 KB，另存后可查看全文",
                            &text[..text.floor_char_boundary(LIMIT)]
                        )
                    } else {
                        text.to_owned()
                    });
                } else {
                    browser.message = "无法以 UTF-8 预览，请另存后查看".into();
                }
            }
        }
        c.notify();
    }

    pub(super) fn asset_modal(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.assets.items.is_empty() {
            return self
                .empty_library_panel(
                    window,
                    cx,
                    gpui_kit_assets::IconName::Paperclip,
                    "本篇附件",
                    "这篇笔记还没有附件",
                    "点编辑工具栏的「附件」，或在正文中粘贴图片和文件。",
                )
                .into_any_element();
        }
        let browser = &self.assets;
        let size = super::modals::library_modal_size(window);
        let padding = px(16.);
        let header = px(32.);
        let gap = px(14.);
        let width = (size.width - padding * 2.).max(px(0.));
        let height = (size.height - padding * 2. - header - gap).max(px(0.));
        let side = (width * 0.32).min(px(242.));
        let image_width = (width - side - px(12.)).max(px(0.));
        const PAGE: usize = 50;
        let pages = browser.items.len().div_ceil(PAGE).max(1);
        let list = v_flex()
            .id("assets-list")
            .flex_1()
            .min_h(px(0.))
            .pr(px(super::SCROLL_GUTTER))
            .overflow_y_scrollbar()
            .id(("assets-scroll", browser.page))
            .children(
                browser
                    .items
                    .iter()
                    .enumerate()
                    .skip(browser.page * PAGE)
                    .take(PAGE)
                    .map(|(index, item)| {
                        let name = item.name.clone();
                        let path = &item.path;
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(6.))
                            .id(("asset", index))
                            .px(px(8.))
                            .py(px(7.))
                            .flex_shrink_0()
                            .pressable()
                            .text_ellipsis()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .when(browser.selected == Some(index), |it| {
                                it.bg(t::amber_bg()).text_color(t::amber())
                            })
                            .hover(|it| it.bg(t::bg3()))
                            .child(
                                gpui_component::Icon::new(if image_format(path).is_some() {
                                    gpui_kit_assets::IconName::Image
                                } else {
                                    gpui_kit_assets::IconName::FileText
                                })
                                .small(),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_ellipsis()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(name),
                            )
                            .on_click(cx.listener(move |app, _, _, cx| app.select_asset(index, cx)))
                    }),
            );
        let current = browser.selected.and_then(|i| browser.items.get(i));
        let details_height = px(42.);
        let view_height = (height - details_height).max(px(0.));
        let mut preview = div()
            .id("asset-image")
            .rounded(px(9.))
            .border_1()
            .border_color(t::line())
            .relative()
            .w(image_width)
            .h(view_height)
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(t::bg0());
        if let Some(image) = &browser.image {
            preview = preview
                .on_scroll(cx.listener(|app, event: &gpui::ScrollEvent, _, cx| {
                    let delta = f32::from(event.delta.pixel_delta(px(32.)).y);
                    let state = &mut app.assets;
                    state.zoom = (state.zoom * (delta * 0.004).exp()).clamp(0.25, 8.);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, event: &gpui::MouseDownEvent, _, cx| {
                        if event.click_count == 2 {
                            app.assets.reset();
                            cx.notify();
                        } else {
                            app.assets.drag = Some(event.position);
                        }
                    }),
                )
                .on_mouse_move(cx.listener(|app, event: &gpui::MouseMoveEvent, _, cx| {
                    if event.pressed_button != Some(MouseButton::Left) {
                        app.assets.drag = None;
                        return;
                    }
                    if let Some(start) = app.assets.drag {
                        app.assets.pan += event.position - start;
                        app.assets.drag = Some(event.position);
                        cx.notify();
                    }
                }))
                .child(
                    gpui::img(image.clone())
                        .absolute()
                        .left(image_width * ((1. - browser.zoom) * 0.5) + browser.pan.x)
                        .top(view_height * ((1. - browser.zoom) * 0.5) + browser.pan.y)
                        .w(image_width * browser.zoom)
                        .h(view_height * browser.zoom)
                        .object_fit(gpui::ObjectFit::Contain),
                );
        } else if let Some(text) = &browser.text {
            preview = preview.child(
                div()
                    .id(("asset-text", browser.selected.unwrap_or_default()))
                    .size_full()
                    .p(px(15.))
                    .text_size(px(13.))
                    .text_color(t::fg())
                    .overflow_y_scrollbar()
                    .child(text.clone()),
            );
        } else {
            preview = preview.child(
                v_flex()
                    .items_center()
                    .gap(px(12.))
                    .p(px(12.))
                    .child(
                        gpui_component::Icon::new(gpui_kit_assets::IconName::FileText)
                            .size(px(28.))
                            .text_color(t::fg3()),
                    )
                    .child(browser.message.clone()),
            );
        }
        v_flex()
            .w(size.width)
            .h(size.height)
            .overflow_hidden()
            .rounded(px(11.))
            .bg(t::bg2())
            .text_color(t::fg2())
            .text_size(px(13.))
            .p(padding)
            .gap(gap)
            .child(
                super::modals::panel_header()
                    .h(header)
                    .flex_shrink_0()
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_color(t::fg())
                            .text_size(px(15.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .when(cfg!(target_os = "macos"), |s| s.text_right())
                            .child(format!("本篇附件 · {}", browser.items.len())),
                    )
                    .when(browser.image.is_some() && width >= px(730.), |row| {
                        row.child(format!(
                            "滚轮缩放 · 拖动平移 · 双击复位   {:.0}%",
                            browser.zoom * 100.
                        ))
                    })
                    .when(browser.bytes.is_some(), |row| {
                        row.child(
                            action_btn("save-asset", "另存为", true).on_click(cx.listener(
                                |a, _, _, c| {
                                    if let Some(item) =
                                        a.assets.selected.and_then(|i| a.assets.items.get(i))
                                        && let Some((_, side)) = &a.assets.origin
                                    {
                                        a.export_note_file(&item.path.clone(), *side, c);
                                    }
                                },
                            )),
                        )
                    })
                    .when(browser.selected.is_some(), |row| {
                        row.child(action_btn("copy-asset", "复制路径", false).on_click(
                            cx.listener(|app, _, _, cx| {
                                if let Some(path) =
                                    app.assets.selected.and_then(|i| app.assets.items.get(i))
                                {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        path.path.clone(),
                                    ));
                                    app.show_toast("已复制附件相对路径", true, cx);
                                }
                            }),
                        ))
                    })
                    .child(
                        super::modals::panel_close("close-assets")
                            .on_click(cx.listener(|app, _, _, cx| app.close_overlay(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(v_flex().gap(px(8.)).w(side).h(height).child(list).when(
                        pages > 1,
                        |col| {
                            col.child(
                                h_flex()
                                    .gap(px(6.))
                                    .items_center()
                                    .child(action_btn("asset-prev", "‹", false).on_click(
                                        cx.listener(|app, _, _, cx| {
                                            app.assets.page = app.assets.page.saturating_sub(1);
                                            app.select_asset(app.assets.page * PAGE, cx);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(format!("{}/{}", browser.page + 1, pages))
                                    .child(action_btn("asset-next", "›", false).on_click(
                                        cx.listener(move |app, _, _, cx| {
                                            app.assets.page = (app.assets.page + 1).min(pages - 1);
                                            app.select_asset(app.assets.page * PAGE, cx);
                                            cx.notify();
                                        }),
                                    )),
                            )
                        },
                    ))
                    .child(
                        v_flex()
                            .w(image_width)
                            .h(height)
                            .child(
                                h_flex()
                                    .h(details_height)
                                    .gap(px(10.))
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .truncate()
                                            .text_color(t::fg())
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .child(
                                                current.map(|r| r.name.clone()).unwrap_or_default(),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(12.))
                                            .text_color(t::fg3())
                                            .child(match browser.bytes {
                                                Some(n) if n >= 1024 * 1024 => {
                                                    format!("{:.1} MB", n as f64 / 1048576.)
                                                }
                                                Some(n) if n >= 1024 => {
                                                    format!("{:.1} KB", n as f64 / 1024.)
                                                }
                                                Some(n) => format!("{n} B"),
                                                None => "文件不可用".to_owned(),
                                            }),
                                    ),
                            )
                            .child(preview),
                    ),
            )
            .into_any_element()
    }
}
