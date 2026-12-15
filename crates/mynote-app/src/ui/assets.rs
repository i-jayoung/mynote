use super::helpers::Pressable as _;
use super::helpers::action_btn;
use super::*;
use gpui::{
    Image, ImageFormat, MouseButton, Pixels, Point, StatefulInteractiveElement, StyledImage,
};
use gpui_component::Sizable as _;
use gpui_component::scroll::ScrollableElement as _;

#[derive(Default)]
pub(super) struct Browser {
    paths: Vec<String>,
    selected: Option<usize>,
    image: Option<Arc<Image>>,
    message: String,
    zoom: f32,
    pan: Point<Pixels>,
    drag: Option<Point<Pixels>>,
    page: usize,
}

fn image_format(path: &str) -> Option<ImageFormat> {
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
    pub(super) fn open_assets(&mut self, cx: &mut Context<Self>) {
        let result = self.backend.vault.read().unwrap().list_assets();
        let Ok(paths) = result else {
            self.show_toast("无法读取附件目录", false, cx);
            return;
        };
        self.assets = Browser {
            paths,
            ..Default::default()
        };
        self.open_overlay(ActiveOverlay::Assets, cx);
        if !self.assets.paths.is_empty() {
            self.select_asset(0, cx);
        }
    }

    fn select_asset(&mut self, index: usize, cx: &mut Context<Self>) {
        let browser = &mut self.assets;
        browser.reset();
        let Some(path) = browser.paths.get(index) else {
            return;
        };
        browser.selected = Some(index);
        browser.image = None;
        browser.message = "此格式仅支持复制路径".into();
        if let Some(format) = image_format(path) {
            let vault = self.backend.vault.read().unwrap();
            if vault.root() == self.config.vault_path && !vault.locked() {
                match vault.preview_asset(path) {
                    Ok(bytes) => browser.image = Some(Arc::new(Image::from_bytes(format, bytes))),
                    Err(_) => browser.message = "无法读取图片或文件超过 32 MB".into(),
                }
            }
        }
        cx.notify();
    }

    pub(super) fn asset_modal(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.assets.paths.is_empty() {
            return self
                .empty_library_panel(
                    window,
                    cx,
                    gpui_kit_assets::IconName::Paperclip,
                    "库内附件",
                    "还没有附件",
                    "在笔记中插入图片或文件后，可以在这里查看。",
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
        let pages = browser.paths.len().div_ceil(PAGE).max(1);
        let list = v_flex()
            .id("assets-list")
            .flex_1()
            .min_h(px(0.))
            .pr(px(super::SCROLL_GUTTER))
            .overflow_y_scrollbar()
            .id(("assets-scroll", browser.page))
            .children(
                browser
                    .paths
                    .iter()
                    .enumerate()
                    .skip(browser.page * PAGE)
                    .take(PAGE)
                    .map(|(index, path)| {
                        let name = path.trim_start_matches("assets/").to_owned();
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
        let mut preview = div()
            .id("asset-image")
            .rounded(px(9.))
            .border_1()
            .border_color(t::line())
            .relative()
            .w(image_width)
            .h(height)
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
                        .top(height * ((1. - browser.zoom) * 0.5) + browser.pan.y)
                        .w(image_width * browser.zoom)
                        .h(height * browser.zoom)
                        .object_fit(gpui::ObjectFit::Contain),
                );
        } else {
            preview = preview.child(browser.message.clone());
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
                h_flex()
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
                            .child(format!("库内附件 · {}", browser.paths.len())),
                    )
                    .when(browser.image.is_some() && width >= px(570.), |row| {
                        row.child(format!(
                            "滚轮缩放 · 拖动平移 · 双击复位   {:.0}%",
                            browser.zoom * 100.
                        ))
                    })
                    .when(browser.selected.is_some(), |row| {
                        row.child(action_btn("copy-asset", "复制路径", false).on_click(
                            cx.listener(|app, _, _, cx| {
                                if let Some(path) =
                                    app.assets.selected.and_then(|i| app.assets.paths.get(i))
                                {
                                    cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                                    app.show_toast("已复制附件相对路径", true, cx);
                                }
                            }),
                        ))
                    })
                    .child(
                        action_btn("close-assets", "关闭", false)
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
                    .child(preview),
            )
            .into_any_element()
    }
}
