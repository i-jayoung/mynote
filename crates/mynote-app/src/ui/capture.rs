//! Quick capture belongs to one vault session and has its own native input focus.
use super::helpers::{Pressable as _, action_btn};
use super::*;
use crate::backend::card_window::{DesktopRect, NativeCardWindow, active_work_area};
use gpui::{
    AnyWindowHandle, Bounds, MouseButton, StatefulInteractiveElement, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, point, size,
};
use gpui_component::{Icon, Sizable as _, input::Textarea};
use gpui_kit_assets::IconName as I;
use std::{cell::RefCell, rc::Rc};
use zeroize::Zeroizing;
mod attachments;
mod picker;
mod save;
use super::attachments::{Attachment, with_links};
use picker::Picker;
pub(super) use save::Destination;
use save::Plan;

#[derive(Default)]
pub(super) struct State {
    pub(super) draft: Zeroizing<String>,
    pub(super) window: Option<AnyWindowHandle>,
    input: Option<Entity<TextareaState>>,
    opening: bool,
    #[cfg(all(test, windows))]
    popup: Option<gpui::WeakEntity<Capture>>,
    plan: Option<Rc<RefCell<Plan>>>,
}

impl State {
    fn stash(&mut self, c: &App) {
        if let Some(input) = self.input.take() {
            self.draft = Zeroizing::new(input.read(c).value().to_string());
        }
        self.window = None;
        #[cfg(all(test, windows))]
        {
            self.popup = None;
        }
    }

    pub(super) fn suspend(&mut self, c: &mut App) {
        self.opening = false;
        if let Some(handle) = self.window {
            self.stash(c);
            let _ = handle.update(c, |_, w, _| w.remove_window());
        }
    }
}

fn available(a: &MyNoteApp, c: &App) -> bool {
    !app_lock::locked(c)
        && !a.guard.locked
        && !a.guard.exclusive()
        && a.guard.quitting.is_none()
        && !a.backup.blocked()
}

fn capture_parts(raw: &str) -> (String, String) {
    let (line, rest) = raw.trim().split_once('\n').unwrap_or((raw.trim(), ""));
    let title = line.trim_start_matches('#').trim();
    if title.is_empty() {
        return ("快速记录".into(), raw.trim().to_owned());
    }
    // A pasted paragraph or URL must survive the title length limit.
    let body = if title.chars().count() > 60 {
        raw.trim()
    } else {
        rest.trim()
    };
    (title.chars().take(60).collect(), body.into())
}

impl MyNoteApp {
    pub(super) fn open_quick_capture(&mut self, _: &mut Window, c: &mut Context<Self>) {
        if !available(self, c) || self.capture.opening {
            return;
        }
        if self.capture.window.is_some() && self.capture.input.is_none() {
            // A repeat shortcut during the save confirmation starts a fresh capture.
            self.capture.suspend(c);
        }
        if let Some(handle) = self.capture.window {
            let input = self.capture.input.clone();
            if handle
                .update(c, |_, w, c| {
                    if !cfg!(test)
                        && let Some(native) = NativeCardWindow::from_window(w)
                    {
                        native.bring_to_front_and_focus();
                    }
                    if !cfg!(test) {
                        w.activate_window();
                    }
                    if let Some(input) = input {
                        input.update(c, |s, c| s.focus(w, c));
                    }
                })
                .is_ok()
            {
                return;
            }
            self.capture.stash(c);
        }
        self.capture.opening = true;
        let owner = c.weak_entity();
        let session = self.session.clone();
        let attempt = session.clone();
        let work = active_work_area();
        let width = 642_f32.min(work.w - 24.);
        let height = 368_f32.min(work.h - 24.);
        let rect = DesktopRect::new(
            work.x + (work.w - width) * 0.5,
            work.y + (work.h - height) * 0.39,
            width,
            height,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(rect.x), px(rect.y)),
                size(px(width), px(height)),
            ))),
            titlebar: None,
            kind: WindowKind::PopUp,
            window_background: WindowBackgroundAppearance::Transparent,
            focus: false,
            show: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        let task = c.open_window(options, move |w, c| {
            w.set_window_title("快速记录 · MyNote");
            let handle = w.window_handle();
            let input = c.new(|c| {
                TextareaState::new(w, c)
                    .placeholder("写下想法…   # 选择标签   @ 选择文件夹")
                    .soft_wrap(true)
            });
            let draft = owner
                .update(c, |a, c| {
                    if !Arc::ptr_eq(&a.session, &session)
                        || !std::mem::take(&mut a.capture.opening)
                        || !available(a, c)
                    {
                        return None;
                    }
                    a.capture.window = Some(handle);
                    a.capture.input = Some(input.clone());
                    if a.capture.plan.is_none() {
                        a.capture.plan = Some(Rc::new(RefCell::new(Plan {
                            target: a.workspace.capture_destination.clone(),
                            ..Default::default()
                        })));
                    }
                    Some(std::mem::take(&mut a.capture.draft))
                })
                .ok()
                .flatten();
            if let Some(draft) = &draft
                && !draft.is_empty()
            {
                input.update(c, |i, c| {
                    i.set_value(draft.as_str().to_owned(), w, c);
                    i.set_selected_range(draft.len()..draft.len(), c);
                });
            }
            let popup = c.new(|c| Capture::new(input.clone(), owner.clone(), session, w, c));
            if draft.is_none() {
                w.remove_window();
                return popup;
            }
            let weak = popup.downgrade();
            #[cfg(all(test, windows))]
            let _ = owner.update(c, |a, _| a.capture.popup = Some(weak.clone()));
            w.on_window_should_close(c, move |_, c| {
                let _ = weak.update(c, |v, c| v.stash(handle, c));
                true
            });
            input.update(c, |i, c| i.focus(w, c));
            popup.update(c, |_, c| {
                c.spawn_in(w, async move |weak, c| {
                    let _ = weak.update_in(c, |v, w, c| {
                        if !v.live(w, c) {
                            w.remove_window();
                            return;
                        }
                        if let Some(native) = NativeCardWindow::from_window(w) {
                            native.configure_floating();
                            native.set_frame(rect);
                            if !cfg!(test) {
                                native.show_window(true);
                            }
                            native.invalidate_shadow();
                        }
                        if !cfg!(test) {
                            w.activate_window();
                        }
                        v.input.update(c, |i, c| i.focus(w, c));
                        w.refresh();
                    });
                })
                .detach()
            });
            popup
        });
        c.spawn(async move |weak, c| {
            if task.await.is_err() {
                let _ = weak.update(c, |a, c| {
                    if Arc::ptr_eq(&a.session, &attempt) {
                        a.capture.opening = false;
                        a.show_toast("无法打开快速记录，请重试", false, c);
                    }
                });
            }
        })
        .detach();
    }
}

struct Capture {
    input: Entity<TextareaState>,
    owner: gpui::WeakEntity<MyNoteApp>,
    session: Arc<()>,
    caret: Entity<editor::SmoothCaretOverlay>,
    error: Option<&'static str>,
    saved: Option<&'static str>,
    plan: Rc<RefCell<Plan>>,
    before_todo: Option<Destination>,
    filter: Entity<InputState>,
    picker: Option<Picker>,
    // Closed and expanded native frames, kept while the picker is open.
    picker_frames: Option<(DesktopRect, DesktopRect)>,
    scroll: ScrollHandle,
    importing: bool,
    _subscriptions: Vec<Subscription>,
}

impl Capture {
    fn new(
        input: Entity<TextareaState>,
        owner: gpui::WeakEntity<MyNoteApp>,
        session: Arc<()>,
        w: &mut Window,
        c: &mut Context<Self>,
    ) -> Self {
        let caret = c.new(|cx| editor::SmoothCaretOverlay::for_textarea(&input, t::bg2(), cx));
        let filter = c.new(|c| InputState::new(w, c).placeholder("输入关键词筛选…"));
        let plan = owner
            .upgrade()
            .and_then(|a| a.read(c).capture.plan.clone())
            .unwrap_or_default();
        let handle = w.window_handle();
        let popup = c.weak_entity();
        let subs = vec![
            // GPUI can still dispatch the capture phase after an interceptor stops
            // propagation. Own navigation and Escape here, never in both handlers.
            c.intercept_keystrokes(move |event, w, c| {
                if w.window_handle() != handle
                    || event.input_preference == gpui::InputPreference::CharacterInput
                    || !matches!(
                        event.keystroke.key.as_str(),
                        "up" | "down" | "enter" | "escape" | "home" | "end" | "left" | "right"
                    )
                {
                    return;
                }
                let e = KeyDownEvent {
                    keystroke: event.keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                };
                let _ = popup.update(c, |p, c| {
                    if p.input.read(c).is_composing() || p.filter.read(c).is_composing() {
                        return;
                    }
                    if p.picker.is_some() {
                        if !p.picker_key(&e, w, c) {
                            return;
                        }
                    } else if state::shortcut_matches(&e, "escape") {
                        p.dismiss(w, c);
                    } else {
                        return;
                    }
                    w.prevent_default();
                    c.stop_propagation();
                });
            }),
            c.subscribe_in(&filter, w, |v, _, event: &InputEvent, w, c| {
                if matches!(event, InputEvent::Change) {
                    if let Some(p) = &mut v.picker {
                        p.index = 0;
                    }
                    v.scroll.set_offset(Default::default());
                    v.resize_picker(w, c);
                    c.notify();
                }
            }),
            c.observe(&input, |_, entity, c| {
                let i = entity.read(c);
                if i.is_composing() || !i.decorations().is_empty() {
                    entity.update(c, editor::sync_ime_runs);
                }
            }),
            c.subscribe_in(&input, w, |v, _, event: &InputEvent, w, c| match event {
                InputEvent::PressEnter {
                    secondary: true, ..
                } => v.save(false, w, c),
                InputEvent::Change => {
                    v.error = None;
                    v.inline_picker(c);
                    v.resize_picker(w, c);
                    app_lock::touch(c);
                    let _ = v.owner.update(c, |a, _| {
                        if Arc::ptr_eq(&a.session, &v.session) {
                            a.guard.activity = std::time::Instant::now();
                        }
                    });
                    c.notify();
                }
                _ => (),
            }),
        ];
        Self {
            input,
            owner,
            session,
            caret,
            error: None,
            plan,
            before_todo: None,
            filter,
            picker: None,
            picker_frames: None,
            scroll: ScrollHandle::new(),
            importing: false,
            saved: None,
            _subscriptions: subs,
        }
    }

    fn live(&self, w: &Window, c: &App) -> bool {
        self.owner.upgrade().is_some_and(|a| {
            let a = a.read(c);
            Arc::ptr_eq(&self.session, &a.session)
                && a.capture.window == Some(w.window_handle())
                && available(a, c)
        })
    }

    fn stash(&self, handle: AnyWindowHandle, c: &mut App) {
        let _ = self.owner.update(c, |a, c| {
            if Arc::ptr_eq(&a.session, &self.session) && a.capture.window == Some(handle) {
                a.capture.stash(c);
            }
        });
    }

    fn dismiss(&self, w: &mut Window, c: &mut Context<Self>) {
        self.stash(w.window_handle(), c);
        w.remove_window();
    }

    fn save(&mut self, today: bool, w: &mut Window, c: &mut Context<Self>) {
        if self.saved.is_some()
            || self.importing
            || !self.live(w, c)
            || self.input.read(c).is_composing()
        {
            return;
        }
        let text = self.input.read(c).value().trim().to_owned();
        if self.picker.is_some() {
            self.close_picker(w, c);
        }
        let mut plan = self.plan.borrow().clone();
        if today {
            plan.target = Destination::Today;
        }
        if text.is_empty() && plan.files.is_empty() {
            self.input.update(c, |i, c| i.focus(w, c));
            return;
        }
        let result = self.owner.update(c, |a, c| {
            a.commit_capture(&text, &plan, c)?;
            a.capture.input = None;
            a.capture.plan = None;
            Ok::<_, &'static str>(())
        });
        match result {
            Ok(Ok(())) => {
                self.saved = Some(match plan.target {
                    Destination::Today => "已追加到今日笔记",
                    Destination::Note(_) => "已追加到笔记",
                    Destination::Todo => "已加入今日待办",
                    _ => "笔记已保存",
                });
                w.blur(c);
                c.spawn_in(w, async move |weak, c| {
                    c.background_executor()
                        .timer(Duration::from_millis(360))
                        .await;
                    let _ = weak.update_in(c, |v, w, c| v.dismiss(w, c));
                })
                .detach();
            }
            Ok(Err(message)) => self.error = Some(message),
            Err(_) => self.error = Some("无法访问当前笔记库"),
        }
        c.notify();
    }
}

impl Render for Capture {
    fn render(&mut self, w: &mut Window, c: &mut Context<Self>) -> impl IntoElement {
        if !self.live(w, c) {
            return div().size_full().into_any_element();
        }
        let paste_target = c.weak_entity();
        let hint = self.destination_hint(c);
        let title = h_flex()
            .w_full()
            .h(px(46.))
            .flex_shrink_0()
            .items_center()
            .pl(px(18.))
            .pr(px(10.))
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .items_center()
                    .gap(px(8.))
                    .window_control_area(gpui::WindowControlArea::Drag)
                    .when(cfg!(target_os = "macos"), |d| {
                        d.on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                    })
                    .child(Icon::new(I::Pencil).small().text_color(t::amber()))
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_size(px(13.))
                            .child("快速记录"),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .flex_1()
                            .truncate()
                            .text_color(t::fg2())
                            .text_size(px(12.))
                            .child(hint),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_color(t::fg3())
                            .text_size(px(11.))
                            .child(format!(
                                "{} 保存   Esc 收起",
                                mynote_core::format_shortcut_display("secondary-enter")
                            )),
                    ),
            )
            .child(
                div()
                    .id("hide-capture")
                    .size(px(28.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .pressable()
                    .hover(|d| d.bg(t::bg4()).text_color(t::fg()))
                    .text_color(t::fg2())
                    .child(Icon::new(I::X).small())
                    .on_click(c.listener(|v, _, w, c| v.dismiss(w, c))),
            );
        let content = if let Some(message) = self.saved {
            let done = h_flex()
                .flex_1()
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_color(t::amber())
                .text_size(px(14.))
                .child(Icon::new(I::Check).small())
                .child(message);
            if c.reduce_motion() {
                done.into_any_element()
            } else {
                done.with_animation(
                    "capture-saved",
                    Animation::new(Duration::from_millis(crate::ui::motion::MENU))
                        .with_easing(ease_out_cubic),
                    |s, p| s.opacity(p),
                )
                .into_any_element()
            }
        } else {
            v_flex()
                .flex_1()
                .w_full()
                .min_h(px(0.))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(0.))
                        .w_full()
                        .overflow_hidden()
                        .child(
                            Textarea::new(&self.input)
                                .on_paste(move |item, w, c| Self::paste(&paste_target, item, w, c))
                                .appearance(false)
                                .bordered(false)
                                .pl(px(18.))
                                .pr(px(18.))
                                .pb(px(12.))
                                .h_full(),
                        )
                        .child(self.caret.clone()),
                )
                .when_some(self.error, |d, message| {
                    d.child(
                        div()
                            .px(px(18.))
                            .pb(px(7.))
                            .text_color(t::red())
                            .text_size(px(12.))
                            .child(message),
                    )
                })
                .child(self.footer(c))
                .into_any_element()
        };
        let surface = v_flex()
            .relative()
            .size_full()
            .bg(t::bg2())
            .border_1()
            .border_color(t::line2())
            .rounded(px(14.))
            .overflow_hidden()
            .text_color(t::fg())
            .child(app_lock::mouse_activity())
            .child(title)
            .child(content)
            .when(self.saved.is_none(), |s| s.children(self.picker_panel(c)))
            .capture_key_down(c.listener(|v, e: &KeyDownEvent, w, c| {
                if v.saved.is_some() {
                    c.stop_propagation();
                    w.prevent_default();
                    return;
                }
                if !v.input.read(c).is_composing()
                    && !v.filter.read(c).is_composing()
                    && state::shortcut_matches(
                        e,
                        if cfg!(target_os = "macos") {
                            "cmd-enter"
                        } else {
                            "ctrl-enter"
                        },
                    )
                {
                    c.stop_propagation();
                    w.prevent_default();
                    v.save(false, w, c);
                }
            }));
        let panel = if c.reduce_motion() {
            surface.into_any_element()
        } else {
            surface
                .with_animation(
                    "capture-arrive",
                    Animation::new(Duration::from_millis(crate::ui::motion::MODAL))
                        .with_easing(ease_out_cubic),
                    |d, p| d.top(px(6. * (1. - p))).opacity(0.4 + 0.6 * p),
                )
                .into_any_element()
        };
        div().size_full().p(px(7.)).child(panel).into_any_element()
    }
}

#[cfg(all(test, windows))]
pub(super) async fn check_window(
    view: &Entity<MyNoteApp>,
    main: AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
) {
    let before = cx.update(|c| view.read(c).workspace.id().map(str::to_owned));
    let draft = "灵感速记\n窗口测试";
    for step in 0..8 {
        cx.update(|c| {
            if matches!(step, 0 | 2 | 4 | 6) {
                main.update(c, |_, w, c| {
                    view.update(c, |a, c| {
                        a.open_from_shortcut(false, false, w, c);
                        a.open_quick_capture(w, c);
                    })
                })
                .unwrap();
                return;
            }
            let app = view.read(c);
            let h = app.capture.window.expect("capture opened");
            assert_ne!(main, h);
            let input = app.capture.input.clone().unwrap();
            h.update(c, |_, w, c| {
                w.draw(c).clear(c);
                if step == 1 || step == 5 {
                    input.update(c, |i, c| i.set_value(draft, w, c));
                } else {
                    assert_eq!(input.read(c).value().as_ref(), draft);
                }
                if step == 5 {
                    return;
                }
                w.draw(c).clear(c);
                if step == 7 {
                    let s = w.viewport_size();
                    super::smoke::click_at(point(s.width - px(145.), s.height - px(34.)), w, c);
                } else {
                    w.dispatch_event(
                        gpui::PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: gpui::Keystroke::parse(if step == 1 {
                                "escape"
                            } else {
                                "ctrl-enter"
                            })
                            .unwrap(),
                            is_held: false,
                            prefer_character_input: false,
                        }),
                        c,
                    );
                }
            })
            .unwrap();
            if step == 5 {
                view.update(c, |a, c| a.capture.suspend(c));
            }
        });
        cx.background_executor()
            .timer(Duration::from_millis(if step == 3 || step == 7 {
                500
            } else {
                210
            }))
            .await;
    }
    cx.update(|c| {
        let a = view.read(c);
        assert!(a.capture.window.is_none() && a.capture.draft.is_empty());
        assert_eq!(a.workspace.id(), before.as_deref());
        assert!(a.split_visible());
        let vault = a.backend.vault.read().unwrap();
        let records = a
            .notes
            .iter()
            .filter(|n| n.title == "灵感速记")
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 1);
        assert_eq!(
            vault.get_note(&records[0].id).unwrap().body.trim(),
            "窗口测试"
        );
        let daily = a
            .notes
            .iter()
            .find(|n| n.title == mynote_core::clock::local_now().date().to_string())
            .unwrap();
        assert!(vault.get_note(&daily.id).unwrap().body.contains(draft));
        assert_eq!(a.workspace.capture_destination, Destination::Today);
        vault.create_folder("代购").unwrap();
        drop(vault);
        view.update(c, |a, c| {
            let plan = Plan {
                target: Destination::Folder("代购".into()),
                tags: vec!["客户".into()],
                files: vec![Attachment {
                    name: "报价单.pdf".into(),
                    data: Arc::new(b"pdf bytes".to_vec()),
                    image: false,
                }],
            };
            a.commit_capture("项目记录\n订单", &plan, c).unwrap();
            let id = a
                .notes
                .iter()
                .find(|n| n.title == "项目记录")
                .unwrap()
                .id
                .clone();
            assert_eq!(a.undo_label(), Some("撤销新建"));
            let dest = Destination::Note(id.clone());
            a.commit_capture(
                "尾行",
                &Plan {
                    target: dest.clone(),
                    tags: vec!["确认".into()],
                    ..Default::default()
                },
                c,
            )
            .unwrap();
            let n = a.backend.vault.read().unwrap().get_note(&id).unwrap();
            assert!(n.body.contains("[报价单.pdf](assets/") && n.body.ends_with("尾行"));
            assert_eq!(a.undo_label(), Some("撤销追加"));
            assert_eq!(n.tags, ["客户", "确认"]);
            assert_eq!(n.folder, "代购");
            assert_eq!(a.workspace.capture_destination, dest);
            assert!(
                a.commit_capture(
                    "未保存",
                    &Plan {
                        target: Destination::Note("missing".into()),
                        ..Default::default()
                    },
                    c
                )
                .is_err()
            );
            assert_eq!(a.workspace.capture_destination, dest);
            a.commit_capture(
                "第一条\n\n第二条",
                &Plan {
                    target: Destination::Todo,
                    ..Default::default()
                },
                c,
            )
            .unwrap();
            assert_eq!(a.undo_label(), Some("撤销新建"));
            let store = a.backend.vault.read().unwrap().load_todos().unwrap();
            assert!(
                store.items.iter().any(|t| t.text == "第一条")
                    && store.items.iter().any(|t| t.text == "第二条")
            );
            let vault = a.backend.vault.read().unwrap();
            for i in 0..12 {
                vault.create_folder(&format!("列表测试{i}")).unwrap();
            }
            a.folders = vault.list_folders().unwrap();
        });
        main.update(c, |_, w, c| {
            view.update(c, |a, c| a.open_quick_capture(w, c))
        })
        .unwrap();
    });
    cx.background_executor()
        .timer(Duration::from_millis(300))
        .await;
    cx.update(|c| {
        // The preceding saves refresh the catalog asynchronously. Set both halves
        // of the temporary workspace's order after that refresh, as a drag would.
        view.update(c, |a, _| {
            a.config.folder_order = vec![
                "列表测试9".into(),
                "代购".into(),
                a.folder_names.root().into(),
            ];
            a.backend
                .config
                .write()
                .unwrap()
                .folder_order
                .clone_from(&a.config.folder_order);
        });
        let a = view.read(c);
        let h = a.capture.window.unwrap();
        let popup = a.capture.popup.clone().unwrap();
        h.update(c, |_, w, c| {
            w.draw(c).clear(c);
            let native = NativeCardWindow::from_window(w).unwrap();
            let closed = native.frame().unwrap();
            let folders = popup
                .update(c, |p, c| {
                    p.show_picker(picker::Kind::Folder, w, c);
                    p.folder_choices(c)
                })
                .unwrap();
            assert!(folders.len() > 10);
            assert_eq!(&folders[..3], &["列表测试9", "代购", ""]);
            assert_eq!(
                folders,
                view.read(c)
                    .ordered_folders()
                    .into_iter()
                    .map(|f| {
                        if f.path == view.read(c).folder_names.root() {
                            String::new()
                        } else {
                            f.path
                        }
                    })
                    .collect::<Vec<_>>()
            );
            let expanded = native.frame().unwrap();
            assert!(
                expanded.h > closed.h + 80.,
                "picker must extend below the editor"
            );
            assert!(expanded.bottom() <= native.work_area().bottom() + 1.);
            let key = |s: &'static str, w: &mut Window, c: &mut App| {
                w.draw(c).clear(c);
                w.dispatch_event(
                    gpui::PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: gpui::Keystroke::parse(s).unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    c,
                );
            };
            for (k, index) in (1..=folders.len())
                .map(|i| ("down", i % folders.len()))
                .chain((0..folders.len()).rev().map(|i| ("up", i)))
            {
                key(k, w, c);
                popup
                    .update(c, |p, _| {
                        assert_eq!(p.picker.as_ref().unwrap().index, index, "one row per {k}")
                    })
                    .unwrap();
            }
            key("up", w, c);
            key("enter", w, c);
            popup
                .update(c, |p, c| {
                    assert_eq!(
                        p.plan.borrow().target,
                        Destination::Folder(folders.last().unwrap().clone())
                    );
                    p.show_picker(picker::Kind::Note, w, c);
                })
                .unwrap();
            key("escape", w, c);
            assert!((native.frame().unwrap().h - closed.h).abs() < 1.);
            assert_eq!(
                view.read(c).capture.window,
                Some(h),
                "Escape should dismiss only the picker"
            );
            popup
                .update(c, |p, c| {
                    assert!(p.picker.is_none());
                    assert!(p.input.read(c).focus_handle(c).is_focused(w));
                })
                .unwrap();
        })
        .unwrap();
    });
    for text in ["#测试标签", "@代购"] {
        cx.update(|c| {
            let a = view.read(c);
            let h = a.capture.window.unwrap();
            let input = a.capture.input.clone().unwrap();
            h.update(c, |_, w, c| {
                w.draw(c).clear(c);
                input.update(c, |i, c| i.insert(text, w, c));
            })
            .unwrap();
        });
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
        cx.update(|c| {
            let a = view.read(c);
            let h = a.capture.window.unwrap();
            let popup = a.capture.popup.clone().unwrap();
            h.update(c, |_, w, c| {
                w.draw(c).clear(c);
                popup
                    .update(c, |p, c| {
                        assert!(p.picker.is_some(), "missing inline picker for {text}");
                        assert!(p.has_results(c), "missing choice for {text}");
                    })
                    .unwrap();
                w.dispatch_event(
                    gpui::PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: gpui::Keystroke::parse("enter").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    c,
                );
                w.draw(c).clear(c);
                popup
                    .update(c, |p, c| {
                        assert!(
                            p.picker.is_none(),
                            "Enter did not confirm {text}, text {:?}",
                            p.input.read(c).value()
                        );
                        assert!(
                            p.input.read(c).value().is_empty(),
                            "token not removed: {:?}",
                            p.input.read(c).value()
                        );
                    })
                    .unwrap();
            })
            .unwrap();
        });
    }
    cx.update(|c| {
        let a = view.read(c);
        let plan = a.capture.plan.as_ref().unwrap().borrow();
        assert_eq!(plan.target, Destination::Folder("代购".into()));
        assert_eq!(plan.tags, ["测试标签"]);
        assert!(a.capture.input.as_ref().unwrap().read(c).value().is_empty());
        drop(plan);
        let popup = a.capture.popup.clone().unwrap();
        a.capture
            .window
            .unwrap()
            .update(c, |_, w, c| {
                let image =
                    gpui::Image::from_bytes(gpui::ImageFormat::Png, crate::logo_png().to_vec());
                assert!(Capture::paste(
                    &popup,
                    &ClipboardItem::new_image(&image),
                    w,
                    c
                ));
            })
            .unwrap();
    });
    cx.update(|c| {
        view.update(c, |a, c| {
            assert_eq!(a.capture.plan.as_ref().unwrap().borrow().files.len(), 1);
            a.capture.suspend(c);
        })
    });
    eprintln!(
        "independent quick capture, escape, re-open, save, suspend, append and retained split passed"
    );
}

#[cfg(test)]
mod tests {
    use super::capture_parts;
    #[test]
    fn quick_capture_preserves_long_pastes() {
        assert_eq!(
            capture_parts("# 标题\r\n正文"),
            ("标题".into(), "正文".into())
        );
        let long = "中文".repeat(65);
        let (title, body) = capture_parts(&long);
        assert_eq!(title.chars().count(), 60);
        assert_eq!(body, long);
        assert_eq!(capture_parts("###").1, "###");
    }
}
