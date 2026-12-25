use super::*;
use gpui::{Bounds, WindowBounds, WindowOptions, size};
use gpui_component::Root;
use std::sync::atomic::AtomicUsize;

pub(super) fn click_at(position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut App) {
    mouse_gesture(position, position, Default::default(), window, cx);
}

pub(super) fn mouse_gesture(
    position: gpui::Point<gpui::Pixels>,
    release: gpui::Point<gpui::Pixels>,
    modifiers: gpui::Modifiers,
    window: &mut Window,
    cx: &mut App,
) {
    window.dispatch_event(
        gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
            position,
            ..Default::default()
        }),
        cx,
    );
    window.dispatch_event(
        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
            position,
            modifiers,
            button: gpui::MouseButton::Left,
            click_count: 1,
            ..Default::default()
        }),
        cx,
    );
    window.draw(cx).clear(cx);
    if release != position {
        let start = position + gpui::point(px(9.), px(0.));
        window.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: start,
                pressed_button: Some(gpui::MouseButton::Left),
                modifiers,
            }),
            cx,
        );
        window.draw(cx).clear(cx);
        window.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position: release,
                pressed_button: Some(gpui::MouseButton::Left),
                modifiers,
            }),
            cx,
        );
        window.draw(cx).clear(cx);
    }
    window.dispatch_event(
        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
            position: release,
            modifiers,
            button: gpui::MouseButton::Left,
            click_count: 1,
        }),
        cx,
    );
    window.draw(cx).clear(cx);
}

#[test]
#[ignore = "requires native Windows GPUI and a graphical session"]
fn native_workspace_smoke() -> anyhow::Result<()> {
    if let Some(path) = std::env::var_os("MYNOTE_SMOKE_CATALOG") {
        let vault = mynote_core::Vault::open_existing_plain(path.into())?;
        return run_window(
            vault,
            vec![std::env::var("MYNOTE_SMOKE_ACTIVE")?],
            true,
            true,
        );
    }
    let dir = tempfile::tempdir()?;
    let vault = mynote_core::Vault::open(dir.path().into())?;
    vault.save_asset("logo.png", crate::logo_png())?;
    let mut ids = Vec::new();
    for index in 0..50 {
        ids.push(vault.create_note(CreateNoteInput{
            title:Some(format!("项目计划 {index}")),
            body:Some(format!("# 计划 {index}\n\n[[测试]]\n- [ ] 任务\n\n| 标题 | 说明 |\n| --- | --- |\n| 一 | 二 |\n")),
            ..Default::default()
        })?.id);
    }
    let stress = std::env::var_os("MYNOTE_WORKSPACE_STRESS").is_some();
    if !stress {
        vault.create_note(CreateNoteInput {
            title: Some("长笔记定位".into()),
            body: Some(format!(
                "{}- [ ] 深处的任务 🐾\n- [ ] 动画校验\n- [ ] 动画校验\n- [ ] 动画校验\n{}",
                "中文段落\n".repeat(510),
                "结束段落\n".repeat(60)
            )),
            ..Default::default()
        })?;
    }
    let vault = if stress {
        let existing = vault.list_notes(&Default::default())?.len();
        for index in existing..10_000 {
            let content = format!(
                "---\nid: warm-{index}\ntitle: 索引笔记 {index}\n---\n\n{}\n",
                "中文 Markdown 示例段落 ".repeat(30)
            );
            std::fs::write(dir.path().join(format!("warm-{index}.md")), content)?;
        }
        let summaries = vault.list_notes(&Default::default())?;
        assert_eq!(summaries.len(), 10_000);
        vault.index_catalog(&summaries)?;
        let mut session = workspace::Workspace::default();
        session.open(&ids[0], false);
        session.save(&vault)?;
        // Use separate processes so GPUI, font and window initialization are included.
        use std::os::windows::process::CommandExt;
        let mut samples = Vec::new();
        for _ in 0..20 {
            let output = std::process::Command::new(std::env::current_exe()?)
                .creation_flags(0x08000000)
                .args([
                    "--exact",
                    "ui::smoke::native_workspace_smoke",
                    "--ignored",
                    "--nocapture",
                ])
                .env("MYNOTE_SMOKE_CATALOG", dir.path())
                .env("MYNOTE_SMOKE_ACTIVE", &ids[0])
                .output()?;
            anyhow::ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let log = String::from_utf8(output.stdout)?;
            let sample = log
                .lines()
                .find_map(|line| line.split_once("first_frame_us=").map(|(_, value)| value))
                .ok_or_else(|| anyhow::anyhow!("missing first frame measurement"))?;
            samples.push(sample.parse::<u64>()?);
        }
        samples.sort();
        println!(
            "10k workspace first hidden frame p95 {:?}",
            Duration::from_micros(samples[18])
        );
        mynote_core::Vault::open_existing_plain(dir.path().into())?
    } else {
        vault
    };
    run_window(vault, ids, stress, false)
}

#[test]
#[ignore = "requires native Windows GPUI and a graphical session"]
fn native_split_smoke() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let vault = mynote_core::Vault::open(dir.path().into())?;
    let mut ids = vec![];
    for title in ["本周计划", "会议记录", "产品资料"] {
        ids.push(
            vault
                .create_note(CreateNoteInput {
                    title: Some(title.into()),
                    body: Some(format!("# {title}\n\n原文")),
                    ..Default::default()
                })?
                .id,
        );
    }
    run_window(vault, ids, false, true)
}

fn run_window(
    vault: mynote_core::Vault,
    ids: Vec<String>,
    stress: bool,
    first_frame_only: bool,
) -> anyhow::Result<()> {
    let started = std::time::Instant::now();
    let config = AppConfig {
        vault_path: vault.root().to_owned(),
        ..Default::default()
    };
    let backend = Arc::new(AppBackend::new(config, vault));
    let startup = StartupCatalog::start(&backend);
    let phase = Arc::new(AtomicUsize::new(0));
    let reached = phase.clone();
    crate::markdown_font::application()
        .with_assets(crate::AppAssets)
        .run(move |cx| {
            gpui_component::init(cx);
            desktop_card::DesktopCardManager::init(cx);
            crate::configure_theme(cx);
            assert_eq!(
                gpui_component::Theme::global(cx).scrollbar_mode,
                gpui_component::scroll::ScrollbarMode::Scrolling,
            );
            bind_app_shortcuts(None, &ShortcutConfig::default(), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1240.), px(800.)),
                    cx,
                ))),
                show: false,
                focus: false,
                ..Default::default()
            };
            let holder = std::rc::Rc::new(std::cell::RefCell::new(None));
            let output = holder.clone();
            let opening = cx.open_window(options, move |window, cx| {
                let view = cx.new(|cx| MyNoteApp::with_catalog(backend, startup, window, cx));
                output.replace(Some(view.clone()));
                cx.new(|cx| Root::new(view, window, cx))
            });
            cx.spawn(async move |cx| {
                match opening.await {
                    Ok(handle) => {
                        let view = holder.borrow().clone().unwrap();
                        // Hidden Win32 windows can retain CW_USEDEFAULT until their first resize.
                        cx.update(|cx| {
                            cx.update_window(handle.into(), |_, window, _| {
                                window.resize(size(px(1240.), px(800.)));
                            })
                            .unwrap();
                        });
                        if stress {
                            let size = std::env::var("MYNOTE_PROBE_SIZE")
                                .ok()
                                .and_then(|s| s.parse::<usize>().ok())
                                .unwrap_or(10000);
                            let full_probe = std::env::var_os("MYNOTE_PROBE_SIZE").is_some();
                            let (mut frame, mut first, mut active, mut last, mut gap) =
                                (0u128, 0u128, 0u128, 0u128, 0u128);
                            let mut finished = false;
                            for _ in 0..6000 {
                                finished = cx.update(|cx| {
                                    cx.update_window(handle.into(), |_, window, cx| {
                                        if window.viewport_size().width < px(1000.) {
                                            return false;
                                        }
                                        let now = started.elapsed().as_micros();
                                        if last != 0 {
                                            gap = gap.max(now - last);
                                        }
                                        last = now;
                                        let app = view.read(cx);
                                        let notes = app.notes.len();
                                        let opened = app
                                            .active_note
                                            .as_ref()
                                            .is_some_and(|n| n.id == ids[0]);
                                        let ready = notes == size
                                            && opened
                                            && (!full_probe || app.catalog_job.is_none());
                                        if frame == 0
                                            || first == 0 && notes > 0
                                            || active == 0 && opened
                                            || ready
                                        {
                                            window.draw(cx).clear(cx);
                                        }
                                        let t = started.elapsed().as_micros();
                                        if frame == 0 {
                                            frame = t;
                                        }
                                        if first == 0 && notes > 0 {
                                            first = t;
                                        }
                                        if active == 0 && opened {
                                            active = t;
                                        }
                                        if ready {
                                            println!("probe_us={frame},{first},{active},{t},{gap}");
                                            println!("first_frame_us={t}");
                                        }
                                        ready
                                    })
                                    .unwrap()
                                });
                                if finished {
                                    break;
                                }
                                cx.background_executor()
                                    .timer(Duration::from_millis(5))
                                    .await;
                            }
                            assert!(finished, "timed out waiting for workspace");
                            if first_frame_only {
                                reached.store(2010, Ordering::Release);
                                close_test_windows(cx).await;
                                return;
                            }
                        }
                        for _ in 0..1200 {
                            if cx.update(|cx| {
                                view.read(cx).catalog_job.is_none()
                                    && view.read(cx).todos.loaded
                                    && cx
                                        .update_window(handle.into(), |_, window, _| {
                                            window.viewport_size().width >= px(1000.)
                                        })
                                        .unwrap()
                            }) {
                                break;
                            }
                            cx.background_executor()
                                .timer(Duration::from_millis(25))
                                .await;
                        }
                        if first_frame_only && !stress {
                            cx.update(|c| {
                                if super::windows_motion::remote() {
                                    assert!(!c.reduce_motion(), "RDP must allow MyNote animations");
                                    eprintln!("Remote desktop session: MyNote animations enabled");
                                }
                            });
                            super::split::check_pair(&view, handle.into(), &ids, cx).await;
                            super::capture::check_window(&view, handle.into(),cx).await;
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    check_markdown_alarm(&view, &ids[0], w, c);
                                    open_test_finder(&view,&ids[0],w,c);
                                }).unwrap();
                            });
                            cx.background_executor().timer(Duration::from_millis(300)).await;
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    check_new_features(&view, &ids[0], w, c);
                                }).unwrap();
                            });
                            cx.background_executor().timer(Duration::from_millis(150)).await;
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    check_slash(&view, w, c);
                                    view.update(c, |a,c| {
                                        super::attachments::check_insert(a, &ids[0], w, c);
                                        a.check_note_assets(&ids[2],w,c);
                                    });
                                    w.draw(c).clear(c);
                                    assert_eq!(view.read(c).tab_ui.modal_bounds.bounds().size, super::modals::library_modal_size(w));
                                    view.update(c, |a,c| {
                                        a.close_overlay(c);
                                        super::split::check_protected_pair(a, &ids, w, c);
                                    });
                                }).unwrap();
                            });
                            check_settings_window(&view, cx).await;
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    check_relogin_transition(&view, w, c);
                                }).unwrap();
                            });
                            reached.store(50, Ordering::Release);
                            close_test_windows(cx).await;
                            return;
                        }
                        if !stress {
                            check_archive(&view, handle.into(), cx).await;
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    check_list_header(&view, w, c);
                                }).unwrap();
                            });
                            for step in 0..24 {
                                if step == 1 {
                                    use super::list_sort::ListSort;
                                    for (index, expected) in
                                        [(5, ListSort::Title), (0, ListSort::Default)]
                                    {
                                        let button = cx.update(|c| {
                                            view.read(c).note_list_follow.sort_anchor.bounds()
                                        });
                                        assert!(button.size.width > px(20.));
                                        let option = gpui::point(
                                            button.origin.x - px(55.),
                                            button.origin.y
                                                + button.size.height
                                                + px(25. + index as f32 * 32.),
                                        );
                                        for pos in [button.center(), option] {
                                            cx.update(|c| {
                                                c.update_window(handle.into(), |_, w, c| {
                                                    click_at(pos, w, c);
                                                    w.draw(c).clear(c);
                                                })
                                                .unwrap()
                                            });
                                            cx.background_executor()
                                                .timer(Duration::from_millis(210))
                                                .await;
                                            cx.update(|c| {
                                                c.update_window(handle.into(), |_, w, c| {
                                                    w.draw(c).clear(c)
                                                })
                                                .unwrap()
                                            });
                                        }
                                        assert_eq!(
                                            cx.update(|c| view.read(c).list_sort()),
                                            expected
                                        );
                                    }
                                    eprintln!("list sort popup, A-Z and default order passed");
                                    let probe =
                                        cx.update(|c| view.read(c).todos.filter_probe.clone());
                                    let (_, start) =
                                        probe.get().expect("filter background painted");
                                    let center = start.center();
                                    let horizontal =
                                        gpui::point(center.x + start.size.width + px(6.), center.y);
                                    let lower =
                                        gpui::point(horizontal.x + px(26.), center.y + px(36.));
                                    let mut in_flight = false;
                                    for position in [horizontal, lower, center] {
                                        cx.update(|c| {
                                            c.update_window(handle.into(), |_, w, c| {
                                                click_at(position, w, c);
                                            })
                                            .unwrap()
                                        });
                                        for _ in 0..if position == center { 30 } else { 2 } {
                                            cx.background_executor()
                                                .timer(Duration::from_millis(16))
                                                .await;
                                            cx.update(|c| {
                                                c.update_window(handle.into(), |_, w, c| {
                                                    w.draw(c).clear(c)
                                                })
                                                .unwrap()
                                            });
                                            let (actual, target) = probe.get().unwrap();
                                            assert!(
                                                target.contains(&position),
                                                "wrong selected button: {target:?} vs {position:?}"
                                            );
                                            in_flight |= actual != target;
                                        }
                                    }
                                    let (actual, target) = probe.get().unwrap();
                                    assert_eq!(target, start);
                                    assert_eq!(actual, target);
                                    assert!(in_flight || cx.update(|c| c.reduce_motion()));
                                    eprintln!("filter slide across rows and interruption passed");
                                }
                                if step == 2 {
                                    let (calendar, shortcuts) = cx.update(|c| {
                                        let t = &view.read(c).todos;
                                        (t.calendar_probe.clone(), t.quick_probe.clone())
                                    });
                                    assert!(calendar.get().is_none(), "calendar starts collapsed");
                                    let compact = cx.update(|c|view.read(c).tab_ui.modal_bounds.bounds().size.height);
                                    for expand in [true,false] {
                                        let toggle=cx.update(|c|view.read(c).todos.toggle_probe.bounds());
                                        assert!(toggle.size.width>px(200.));
                                        cx.update(|c|c.update_window(handle.into(),|_,w,c|click_at(toggle.center(),w,c)).unwrap());
                                        let mut samples=Vec::new();
                                        for _ in 0..20 {
                                            cx.background_executor().timer(Duration::from_millis(22)).await;
                                            samples.push(cx.update(|c|{
                                                c.update_window(handle.into(),|_,w,c|w.draw(c).clear(c)).unwrap();
                                                view.read(c).tab_ui.modal_bounds.bounds().size.height
                                            }));
                                        }
                                        if !cx.update(|c|c.reduce_motion()) {
                                            assert!(samples.iter().any(|&h|h>compact+px(1.) && h<compact+px(277.)), "calendar should animate: {samples:?}");
                                        }
                                        if !expand {
                                            assert_eq!(*samples.last().unwrap(),compact);
                                            break;
                                        }
                                        assert!(*samples.last().unwrap()>compact+px(260.));
                                    let mut origins = None;
                                    for button in [0., 1., 2., 0.] {
                                        for _ in 0..5 {
                                            cx.background_executor()
                                                .timer(Duration::from_millis(32))
                                                .await;
                                            cx.update(|c| {
                                                c.update_window(handle.into(), |_, w, c| {
                                                    w.draw(c).clear(c)
                                                })
                                                .unwrap()
                                            });
                                        }
                                        let (_, day) =
                                            calendar.get().expect("calendar open after toggle");
                                        let (_, selected) =
                                            shortcuts.get().expect("date shortcut selected");
                                        assert!(day.top() > selected.bottom());
                                        let start = *origins.get_or_insert(selected);
                                        assert_eq!(selected.size, start.size);
                                        assert_eq!(selected.top(), start.top());
                                        let point = gpui::point(
                                            start.center().x + (start.size.width + px(7.)) * button,
                                            start.center().y,
                                        );
                                        cx.update(|c| {
                                            c.update_window(handle.into(), |_, w, c| {
                                                click_at(point, w, c)
                                            })
                                            .unwrap()
                                        });
                                        assert!(shortcuts.get().unwrap().1.contains(&point));
                                    }
                                    }
                                    eprintln!(
                                        "collapsed calendar, animated expansion, date shortcuts and collapse passed"
                                    );
                                }
                                if step == 3 {
                                    check_row_slide(&view,handle.into(),cx);
                                }
                                if step==4 {
                                    cx.update(|c|c.update_window(handle.into(),|_,w,c|{
                                        let menu=view.update(c,|a,c|{a.closing_overlay=None; c.notify();a.todos.menu.take()});
                                        w.draw(c).clear(c);
                                        let alarm=view.read(c).alarms.probes[0].bounds();
                                        let list=view.read(c).tab_ui.task_scroll.bounds();
                                        assert!(alarm.size.width>=px(21.) && list.contains(&alarm.center()),"alarm {alarm:?} clipped in {list:?}");
                                        let before=view.read(c).workspace.reminders.clone();
                                        click_at(alarm.center(),w,c);
                                        w.draw(c).clear(c);
                                        assert!(view.read(c).overlay==ActiveOverlay::Reminders);
                                        let close=view.read(c).alarms.probes[1].bounds();
                                        click_at(close.center(),w,c);
                                        w.draw(c).clear(c);
                                        assert!(view.read(c).overlay==ActiveOverlay::None);
                                        assert_eq!(view.read(c).workspace.reminders,before);
                                        assert_eq!(view.read(c).alarms.probes[0].bounds(),alarm);
                                        view.update(c,|a,c|{a.todos.menu=menu;c.notify()});
                                    }).unwrap());
                                    eprintln!("long task title, detail, alarm open and close passed");
                                }
                                if step == 5 {
                                    check_task_card(&view,handle.into(),cx).await;
                                    let backend = cx.update(|c| view.read(c).backend.clone());
                                    desktop_card::check_restore(backend, &ids[..2], cx).await;
                                }
                                if step==12{
                                    check_note_task_motion(&view,handle.into(),cx).await;
                                }
                                if step == 11 {
                                    // Single-item list isolates layout from the expected sort.
                                    cx.background_executor()
                                        .timer(Duration::from_millis(220))
                                        .await;
                                    let before =
                                        cx.update(|c| view.read(c).todos.first_text.bounds());
                                    assert!(before.size.width > px(30.));
                                    for expected in [false, true] {
                                        cx.update(|c| {
                                            c.update_window(handle.into(), |_, w, c| {
                                                click_at(
                                                    gpui::point(
                                                        before.left() - px(17.),
                                                        before.center().y,
                                                    ),
                                                    w,
                                                    c,
                                                );
                                            })
                                            .unwrap();
                                        });
                                        for _ in 0..5 {
                                            cx.background_executor()
                                                .timer(Duration::from_millis(28))
                                                .await;
                                            cx.update(|c| {
                                                c.update_window(handle.into(), |_, w, c| {
                                                    w.draw(c).clear(c);
                                                    let app = view.read(c);
                                                    assert_eq!(app.probe_checked(), expected);
                                                    assert_eq!(
                                                        app.todos.first_text.bounds(),
                                                        before,
                                                        "checkbox moved task text"
                                                    );
                                                })
                                                .unwrap();
                                            });
                                        }
                                    }
                                    eprintln!("checkbox layout stable over 10 samples");
                                }
                                for _ in 0..400 {
                                    if cx.update(|cx| !view.read(cx).todos.busy) {
                                        break;
                                    }
                                    cx.background_executor()
                                        .timer(Duration::from_millis(5))
                                        .await;
                                }
                                cx.update(|cx| {
                                    cx.update_window(handle.into(), |_, w, c| {
                                        view.update(c, |app, c| app.probe_todos(step, w, c));
                                        w.draw(c).clear(c);
                                    })
                                    .unwrap()
                                });
                                cx.background_executor()
                                    .timer(Duration::from_millis(16))
                                    .await;
                            }
                            eprintln!("native todo workflow passed");
                        }
                        let mut times = Vec::new();
                        let mut switches = Vec::new();
                        let samples: usize = if stress { 2000 } else { 40 };
                        for step in 0..(samples + 9) {
                            if stress && step >= 9 && (step - 9).is_multiple_of(500) {
                                println!(
                                    "switch_sample={} at {} ms",
                                    step - 9,
                                    started.elapsed().as_millis()
                                );
                            }
                            if step >= 9 && stress && step % 10 == 0 {
                                cx.background_executor()
                                    .timer(Duration::from_millis(1))
                                    .await;
                            }
                            let start = std::time::Instant::now();
                            cx.update(|cx| {
                                cx.update_window(handle.into(), |_, window, cx| {
                                    view.update(cx, |app, cx| match step {
                                        0 => {
                                            assert!(app.notes.len() >= 50);
                                            app.open_recent(window, cx);
                                            for id in &ids {
                                                app.open_from_list(id.clone(), false, window, cx);
                                            }
                                            assert_eq!(app.workspace.tabs.len(), 1);
                                        }
                                        1 => app.tab_change(window, cx, workspace::Workspace::home),
                                        2 => {
                                            for id in &ids {
                                                app.open_from_list(id.clone(), true, window, cx);
                                            }
                                            assert_eq!(app.workspace.tabs.len(), 50);
                                            app.workspace.move_to(2, 45);
                                            app.workspace.pin(45);
                                            app.activate_tab(0, false, window, cx);
                                        }
                                        3 => app.open_palette(window, cx),
                                        4 => {
                                            app.close_overlay(cx);
                                            app.tab_ui.knowledge = true;
                                            app.view = "tasks".into();
                                        }
                                        5 => app.open_reviews(0, cx),
                                        6 => {
                                            app.close_overlay(cx);
                                            app.open_settings(SettingsTab::Mcp, cx);
                                        }
                                        7 => {
                                            app.close_overlay(cx);
                                            app.open_assets(cx);
                                        }
                                        8 => {
                                            app.close_overlay(cx);
                                            app.tab_ui.knowledge = false;
                                            app.view = "all".into();
                                        }
                                        _ => {
                                            let slot = if stress {
                                                (step - 9) % 49 + 1
                                            } else {
                                                step - 8
                                            };
                                            app.activate_tab(slot, false, window, cx);
                                            assert_eq!(app.workspace.active, slot);
                                            assert_eq!(
                                                app.workspace.id(),
                                                app.active_note
                                                    .as_ref()
                                                    .map(|note| note.id.as_str())
                                            );
                                        }
                                    });
                                    if step >= 9 {
                                        switches.push(start.elapsed());
                                    }
                                    window.draw(cx).clear(cx);
                                    if step == 4 {
                                        let app = view.read(cx);
                                        let scroll = &app.tab_ui.task_scroll;
                                        assert!(scroll.bounds().size.height > px(0.));
                                        assert!(scroll.max_offset().y > px(0.));
                                        assert!(
                                            app.tab_ui.knowledge_scroll.bounds().size.width
                                                > px(0.)
                                        );
                                    }
                                    if step == 9 {
                                        eprintln!(
                                            "viewport {:?}, tab region {:?}",
                                            window.viewport_size(),
                                            view.read(cx).tab_ui.scroll.bounds()
                                        );
                                    }
                                    if step >= 9 {
                                        let app = view.read(cx);
                                        let scroll = &app.tab_ui.scroll;
                                        let width = app.tab_ui.rail.width;
                                        let x = scroll.offset().x
                                            + px((app.workspace.active as f32 * width).round());
                                        assert!(
                                            x >= px(-1.)
                                                && x + px(width)
                                                    <= scroll.bounds().size.width + px(1.),
                                            "tab is outside viewport: {step}, {x:?}, {:?}",
                                            scroll.bounds()
                                        );
                                    }
                                })
                                .unwrap();
                            });
                            if step >= 9 {
                                times.push(start.elapsed());
                            }
                            reached.store(step + 1, Ordering::Release);
                        }
                        cx.update(|cx| {
                            cx.update_window(handle.into(), |_, window, cx| {
                                view.update(cx, |app, cx| {
                                    let id = app.workspace.id().unwrap().to_owned();
                                    app.set_editor_mode(EditorMode::Edit, window, cx);
                                    app.body_input
                                        .update(cx, |input, cx| input.set_selected_range(0..1, cx));
                                    app.checkpoint_workspace(true, cx);
                                    let visits = app.workspace.recent.len();
                                    app.workspace = Default::default();
                                    app.active_note = None;
                                    let session = workspace::Workspace::load(
                                        &app.backend.vault.read().unwrap(),
                                    );
                                    app.apply_stage(
                                        search::Stage::Session(Box::new(session)),
                                        window,
                                        cx,
                                    );
                                    app.passive_select(
                                        app.workspace.id().map(str::to_owned),
                                        window,
                                        cx,
                                    );
                                    assert_eq!(app.workspace.tabs.len(), 50);
                                    assert!(app.workspace.tabs[0].pinned);
                                    assert_eq!(app.workspace.recent.len(), visits);
                                    assert_eq!(app.workspace.id(), Some(id.as_str()));
                                    assert_eq!(app.body_input.read(cx).selected_range(), 0..1);
                                    // Simulate a different writer moving the file to trash while typing.
                                    app.body_input.update(cx, |input, cx| {
                                        input.replace("未保存", window, cx)
                                    });
                                    app.on_editor_keystroke(false, true, cx);
                                    app.backend.vault.read().unwrap().delete_note(&id).unwrap();
                                    let index = app.workspace.active;
                                    app.tab_change(window, cx, |ws| ws.close(index));
                                    assert!(app.saving && app.save_failed);
                                    assert_eq!(app.workspace.id(), Some(id.as_str()));
                                    assert!(
                                        app.body_input
                                            .read(cx)
                                            .text()
                                            .to_string()
                                            .starts_with("未保存")
                                    );
                                    app.backend.vault.read().unwrap().restore_note(&id).unwrap();
                                    app.flush_save_sync(cx);
                                    assert!(!app.saving);
                                    assert!(
                                        app.backend
                                            .vault
                                            .read()
                                            .unwrap()
                                            .get_note(&id)
                                            .unwrap()
                                            .body
                                            .starts_with("未保存")
                                    );
                                });
                            })
                            .unwrap();
                        });
                        if !stress {
                            cx.update(|cx| {
                                cx.update_window(handle.into(), |_, window, cx| {
                                    window.draw(cx).clear(cx);
                                    let before = view.read(cx).body_input.read(cx).input_bounds();
                                    let button = view.read(cx).tab_ui.typewriter_button.bounds();
                                    view.update(cx, |app, cx| {
                                        app.toggle_knowledge(cx);
                                        app.tab_ui.knowledge_motion = None;
                                    });
                                    window.draw(cx).clear(cx);
                                    let app = view.read(cx);
                                    let after = app.body_input.read(cx).input_bounds();
                                    let dock = app.tab_ui.knowledge_scroll.bounds();
                                    assert!(
                                        dock.size.width > px(180.) && after.right() <= dock.left()
                                    );
                                    assert!(
                                        before.size.width - after.size.width
                                            >= dock.size.width - px(1.)
                                    );
                                    assert_eq!(button, app.tab_ui.typewriter_button.bounds());
                                    assert!(dock.bottom() <= button.top());
                                    for mode in
                                        [EditorMode::Split, EditorMode::Preview, EditorMode::Edit]
                                    {
                                        view.update(cx, |app, cx| {
                                            app.set_editor_mode(mode, window, cx)
                                        });
                                        window.draw(cx).clear(cx);
                                        let app = view.read(cx);
                                        let dock = app.tab_ui.knowledge_scroll.bounds();
                                        if mode != EditorMode::Edit {
                                            assert!(
                                                app.preview_scroll.bounds().right() <= dock.left()
                                            );
                                        }
                                        if mode != EditorMode::Preview {
                                            assert!(
                                                app.body_input.read(cx).input_bounds().right()
                                                    <= dock.left()
                                            );
                                        }
                                    }
                                    view.update(cx, |app, cx| {
                                        app.toggle_knowledge(cx);
                                        app.tab_ui.knowledge_motion = None;
                                    });
                                    window.draw(cx).clear(cx);
                                    assert_eq!(
                                        before.size.width,
                                        view.read(cx).body_input.read(cx).input_bounds().size.width
                                    );
                                })
                                .unwrap();
                            });
                            cx.update(|cx| {
                                cx.update_window(handle.into(), |_, window, cx| {
                                    view.update(cx, |app, cx| {
                                        let text = "打字机连续帧测试\n".repeat(80);
                                        let end = text.len();
                                        app.body_input.update(cx, |input, cx| {
                                            input.set_value(text, window, cx);
                                            input.set_selected_range(end..end, cx);
                                        });
                                    });
                                    window.draw(cx).clear(cx);
                                    let button = view.read(cx).tab_ui.typewriter_button.bounds();
                                    assert!(button.size.width > px(0.));
                                    click_at(button.center(), window, cx);
                                    assert!(view.read(cx).workspace.typewriter);
                                    assert!(view.read(cx).tab_ui.typing.pending);
                                    let app = view.read(cx);
                                    let old = (
                                        app.note_switch_seq,
                                        app.mode_switch_seq,
                                        app.tab_ui.typing.epoch,
                                    );
                                    click_at(button.center(), window, cx);
                                    click_at(button.center(), window, cx);
                                    view.update(cx, |app, cx| {
                                        app.typewriter_frame(old, window, cx)
                                    });
                                    assert!(view.read(cx).tab_ui.typing.pending);
                                    assert_eq!(view.read(cx).tab_ui.typing.inset, 0.);
                                })
                                .unwrap();
                            });
                            for _ in 0..100 {
                                cx.background_executor()
                                    .timer(Duration::from_millis(16))
                                    .await;
                                if cx.update(|cx| {
                                    cx.update_window(handle.into(), |_, window, cx| {
                                        view.update(cx, |app, cx| {
                                            step_typing(app, window, cx);
                                        });
                                        window.draw(cx).clear(cx);
                                        !view.read(cx).tab_ui.typing.pending
                                    })
                                    .unwrap()
                                }) {
                                    break;
                                }
                            }
                            cx.update(|cx| {
                                cx.update_window(handle.into(), |_, window, cx| {
                                    let app = view.read(cx);
                                    assert!(!app.tab_ui.typing.pending, "frame loop stalled");
                                    assert!(app.tab_ui.typing.inset > 0.);
                                    let button = app.tab_ui.typewriter_button.bounds();
                                    click_at(button.center(), window, cx);
                                    assert!(!view.read(cx).workspace.typewriter);
                                })
                                .unwrap();
                            });
                            let initial = cx.update(|cx| {
                                cx.update_window(handle.into(), |_, window, cx| {
                                    for overlay in [
                                        ActiveOverlay::Reviews,
                                        ActiveOverlay::History,
                                        ActiveOverlay::Assets,
                                    ] {
                                        view.update(cx, |a, c| {
                                            if overlay == ActiveOverlay::History {
                                                a.history = Some(history::History::new(
                                                    a.active_note.clone().unwrap(),
                                                    vec![],
                                                ));
                                            }
                                            a.open_overlay(overlay, c)
                                        });
                                        window.draw(cx).clear(cx);
                                        let sz = view.read(cx).tab_ui.modal_bounds.bounds().size;
                                        assert!(
                                            sz.width <= px(461.)
                                                && sz.height < px(340.)
                                                && sz.height > px(90.),
                                            "unexpected empty panel {sz:?}"
                                        );
                                        view.update(cx, |a, c| a.close_overlay(c));
                                    }
                                    view.update(cx, |app, cx| app.open_assets(cx));
                                    window.draw(cx).clear(cx);
                                    let assets_size =
                                        view.read(cx).tab_ui.modal_bounds.bounds().size;
                                    // The logo fixture is in this vault but not linked by this note.
                                    assert!(assets_size.width <= px(461.) && assets_size.height > px(90.) && assets_size.height < px(340.));
                                    view.update(cx, |app, cx| {
                                        app.close_overlay(cx);
                                        let note = app.active_note.clone().unwrap();
                                        let versions = (0..45)
                                            .map(|time| mynote_core::history::Revision {
                                                time,
                                                title: note.title.clone(),
                                                body: "历史版本长文滚动检查\n".repeat(100),
                                                source: "版本恢复".into(),
                                                metadata: None,
                                            })
                                            .collect();
                                        app.history = Some(history::History::new(note, versions));
                                        app.open_overlay(ActiveOverlay::History, cx);
                                    });
                                    window.draw(cx).clear(cx);
                                    assert_eq!(
                                        view.read(cx).tab_ui.modal_bounds.bounds().size,
                                        size(px(850.), px(540.))
                                    );
                                    let history = view.read(cx).history.as_ref().unwrap();
                                    for scroll in [&history.list_scroll, &history.diff_scroll] {
                                        assert!(scroll.bounds().size.height > px(0.));
                                        assert!(
                                            scroll.max_offset().y > px(120.),
                                            "history has no overflow"
                                        );
                                    }
                                    let wheel = gpui::ScrollEvent {
                                        position: history.list_scroll.bounds().center(),
                                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                                            px(0.),
                                            px(-100.),
                                        )),
                                        ..Default::default()
                                    };
                                    window.dispatch_event(gpui::PlatformInput::Scroll(wheel), cx);
                                    window.draw(cx).clear(cx);
                                    let history = view.read(cx).history.as_ref().unwrap();
                                    assert!(history.list_scroll.offset().y < px(0.));
                                    assert_eq!(history.diff_scroll.offset().y, px(0.));
                                    view.update(cx, |app, cx| {
                                        app.close_overlay(cx);
                                        let text = "打字机滚动和中文换行\n".repeat(80);
                                        let end = text.len();
                                        app.body_input.update(cx, |input, cx| {
                                            input.set_value(text, window, cx);
                                            input.set_selected_range(end..end, cx);
                                        });
                                        app.toggle_typewriter(window, cx);
                                    });
                                    window.draw(cx).clear(cx);
                                    let initial = view
                                        .read(cx)
                                        .body_input
                                        .read(cx)
                                        .input_bounds()
                                        .size
                                        .height;
                                    let mut previous = 0.;
                                    // The easing is time-based. Hidden release windows can draw
                                    // hundreds of frames per second without waiting for vsync.
                                    let started = std::time::Instant::now();
                                    while view.read(cx).tab_ui.typing.pending {
                                        assert!(
                                            started.elapsed() < Duration::from_secs(1),
                                            "follow did not settle"
                                        );
                                        view.update(cx, |app, cx| step_typing(app, window, cx));
                                        window.draw(cx).clear(cx);
                                        let input = view.read(cx).body_input.read(cx);
                                        let y = f32::from(input.scroll_offset().y);
                                        assert!(
                                            y <= previous + 1.0,
                                            "typewriter reversed direction"
                                        );
                                        previous = y;
                                    }
                                    let app = view.read(cx);
                                    let geom =
                                        app.body_input.read(cx).prepaint_caret_geometry().unwrap();
                                    let error = f32::from(
                                        geom.cursor_bounds().center().y
                                            - geom.input_bounds().top()
                                            - initial * 0.5,
                                    );
                                    println!(
                                        "typewriter caret error {error} px, inset {}",
                                        app.tab_ui.typing.inset
                                    );
                                    assert!(error.abs() < 3., "typewriter caret error {error}");
                                    for _ in 0..3 {
                                        view.update(cx, |app, cx| {
                                            app.body_input.update(cx, |input, cx| {
                                                input.replace("\n继续输入", window, cx)
                                            });
                                            app.on_editor_keystroke(false, true, cx);
                                        });
                                        window.draw(cx).clear(cx);
                                        let started = std::time::Instant::now();
                                        while view.read(cx).tab_ui.typing.pending {
                                            assert!(
                                                started.elapsed() < Duration::from_secs(1),
                                                "newline did not settle"
                                            );
                                            view.update(cx, |app, cx| step_typing(app, window, cx));
                                            window.draw(cx).clear(cx);
                                        }
                                        let geom = view
                                            .read(cx)
                                            .body_input
                                            .read(cx)
                                            .prepaint_caret_geometry()
                                            .unwrap();
                                        let error = f32::from(
                                            geom.cursor_bounds().center().y
                                                - geom.input_bounds().top()
                                                - initial * 0.5,
                                        );
                                        assert!(error.abs() < 3., "newline caret error {error}");
                                    }
                                    view.update(cx, |app, cx| app.tab_ui.typing.request(cx));
                                    let input = view.read(cx).body_input.read(cx);
                                    let wheel = gpui::ScrollEvent {
                                        position: input.input_bounds().center(),
                                        delta: gpui::ScrollDelta::Pixels(gpui::point(
                                            px(0.),
                                            px(-120. - input.scroll_y_f64() as f32),
                                        )),
                                        ..Default::default()
                                    };
                                    window.dispatch_event(gpui::PlatformInput::Scroll(wheel), cx);
                                    assert!(!view.read(cx).tab_ui.typing.pending, "wheel ignored");
                                    initial
                                })
                                .unwrap()
                            });
                            cx.update(|cx| {
                                cx.update_window(handle.into(), |_, window, cx| {
                                    window.draw(cx).clear(cx);
                                    assert_eq!(view.read(cx).tab_ui.typing.inset, 0.);
                                    let after_wheel =
                                        view.read(cx).body_input.read(cx).scroll_y_f64();
                                    assert!(
                                        (after_wheel + 120.).abs() < 1.,
                                        "wheel bounced to {after_wheel}"
                                    );
                                    view.update(cx, |app, cx| app.toggle_typewriter(window, cx));
                                    window.draw(cx).clear(cx);
                                    assert_eq!(
                                        view.read(cx)
                                            .body_input
                                            .read(cx)
                                            .input_bounds()
                                            .size
                                            .height,
                                        initial
                                    );
                                    view.update(cx, |app, cx| {
                                        app.toggle_typewriter(window, cx);
                                        assert!(app.tab_ui.typing.pending);
                                        let next =
                                            (app.workspace.active + 1) % app.workspace.tabs.len();
                                        app.activate_tab(next, false, window, cx);
                                        assert_eq!(app.workspace.active, next);
                                        assert!(!app.tab_ui.typing.pending);
                                        assert_eq!(app.tab_ui.typing.inset, 0.);
                                    });
                                    let prefix = "长文滚动和中文换行\n".repeat(42) + "中间";
                                    let offset = prefix.len();
                                    let text = prefix + "继续输入\n" + &"后续正文\n".repeat(40);
                                    view.read(cx).body_input.clone().update(cx, |input, cx| {
                                        input.set_value(text, window, cx);
                                        input.set_selected_range(offset..offset, cx);
                                        input.focus(window, cx);
                                    });
                                    window.draw(cx).clear(cx);
                                })
                                .unwrap();
                            });
                            for step in 0..5 {
                                cx.update(|cx| {
                                    cx.update_window(handle.into(), |_, window, cx| {
                                        use gpui::EntityInputHandler as _;
                                        let body = view.read(cx).body_input.clone();
                                        window.draw(cx).clear(cx);
                                        let input = body.read(cx);
                                        assert!(input.scroll_y_f64() < 0.);
                                        if matches!(step,1..=3){
                                            let caret=view.read(cx).caret_for(&body).unwrap();
                                            let (marked,x,target,ink)=caret.read(cx).frame();
                                            println!("IME frame {step} composing={marked} x={x} target={target} ink={ink}");
                                            assert_eq!(marked,step!=3);
                                            if step==3{assert_eq!(ink,1);}
                                            if step==1{assert!(x<target);}
                                        }
                                        if matches!(step, 1 | 2) {
                                            assert!(input.is_composing());
                                            assert_eq!(
                                                input.decorations()[0].range,
                                                0..input.text().len()
                                            );
                                            let cursor = input.cursor();
                                            let row =
                                                input.range_to_bounds(&(cursor..cursor)).unwrap();
                                            let caret = input.prepaint_caret_geometry().unwrap();
                                            assert!(
                                                (row.center().y - caret.cursor_bounds().center().y)
                                                    .abs()
                                                    < caret.line_height() * 0.5
                                            );
                                        }
                                        if step == 4 {
                                            assert!(!input.is_composing());
                                            assert!(input.decorations().is_empty());
                                            assert!(input.value().contains("中间拼音继续输入"));
                                            check_wiki_links(&view, window, cx);
                                            check_menus_and_preview(&view, window, cx);
                                            return;
                                        }
                                        body.update(cx, |input, cx| match step {
                                            0 => input.replace_and_mark_text_in_range(
                                                None, "pin", None, window, cx,
                                            ),
                                            1 => input.replace_and_mark_text_in_range(
                                                None, "pinyin", None, window, cx,
                                            ),
                                            2 => input
                                                .replace_text_in_range(None, "拼音", window, cx),
                                            _ => {
                                                assert!(input.decorations().is_empty());
                                                input.replace_and_mark_text_in_range(
                                                    None, "qu", None, window, cx,
                                                );
                                                input.replace_and_mark_text_in_range(
                                                    None, "", None, window, cx,
                                                );
                                            }
                                        });
                                    })
                                    .unwrap();
                                });
                            }
                            if std::env::var_os("MYNOTE_SMOKE_MARKDOWN").is_some(){
                                for _ in 0..200{
                                    cx.background_executor().timer(Duration::from_millis(50)).await;
                                    let ready=cx.update(|c|!view.read(c).preview_state.read(c).rendered_text().as_str().is_empty());
                                    if ready{break}
                                }
                                cx.update(|c|c.update_window(handle.into(),|_,w,c|{
                                    w.draw(c).clear(c);
                                    verify_fixture(&view,w,c);
                                }).unwrap());
                            }
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    view.update(c, |a, c| a.open_from_list(ids[0].clone(), false, w, c));
                                    w.draw(c).clear(c);
                                }).unwrap();
                            });
                            check_mode_frames(&view, handle.into(), cx).await;
                            check_folder_hover(&view, handle.into(), cx).await;
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    view.update(c, |a, c| check_note_protection(a, w, c));
                                }).unwrap();
                                let app = view.read(c);
                                let backend = app.backend.clone();
                                let id = app.active_note.as_ref().unwrap().id.clone();
                                let encrypted = backend.vault.read().unwrap().encrypt_note(&id, "card-test").unwrap();
                                desktop_card::DesktopCardManager::publish_protection(&backend, encrypted, c);
                                let app = view.read(c);
                                assert!(app.is_active_note_locked());
                                assert!(app.notes.iter().any(|n| n.id == id && n.encrypted));
                                assert!(app.search.cached(&id).is_none());
                                println!("native card protection notification passed");
                            });
                            // Let the real refresh and accessibility focus notifications
                            // finish while the native HWND still exists.
                            for _ in 0..200 {
                                cx.background_executor().timer(Duration::from_millis(50)).await;
                                if cx.update(|c| {
                                    let a = view.read(c);
                                    !a.pending_refresh && a.refresh_job.is_none() && a.catalog_job.is_none()
                                }) { break; }
                            }
                            cx.update(|c| {
                                let a = view.read(c);
                                assert!(!a.pending_refresh && a.refresh_job.is_none() && a.catalog_job.is_none());
                                let note = a.active_note.as_ref().unwrap();
                                assert!(a.is_active_note_locked() && note.body.is_empty());
                                assert!(a.notes.iter().any(|n| n.id == note.id && n.encrypted));
                                assert!(a.search.cached(&note.id).is_none());
                                assert!(!a.search.matches(&note.id, "synthetic-body-47291"));
                            });
                            // Closing the desktop task card must not stop the main poller
                            // responsible for security, sync and watcher notifications.
                            let before = cx.update(|c| view.read(c).guard.tick);
                            cx.background_executor().timer(Duration::from_millis(400)).await;
                            assert!(cx.update(|c| view.read(c).guard.tick > before));
                            println!("post-lock refresh and main window polling passed");
                            cx.update(|c| {
                                c.update_window(handle.into(), |_, w, c| {
                                    view.update(c, check_workspace_pull);
                                    super::app_lock::check_native_lock(&view, w, c);
                                }).unwrap();
                            });
                        }
                        reached.store(samples + 10, Ordering::Release);
                        times.sort();
                        switches.sort();
                        let p95 = samples * 95 / 100 - 1;
                        println!("50 tab switch before draw p95 {:?}", switches[p95]);
                        println!("50 tab switch and hidden GPUI draw p95 {:?}", times[p95]);
                    }
                    Err(error) => eprintln!("window failed {error}"),
                }
                close_test_windows(cx).await;
            })
            .detach();
        });
    assert_eq!(
        phase.load(Ordering::Acquire),
        if stress { 2010 } else { 50 }
    );
    Ok(())
}

fn check_workspace_pull(a: &mut MyNoteApp, c: &mut Context<MyNoteApp>) {
    let selected = a.active_note.as_ref().unwrap().id.clone();
    let before = serde_json::to_value(&a.workspace).unwrap();
    let mut other = a.workspace.clone();
    other.widths = Some([222., 333.]);
    other.collapsed.insert("remote-folder".into());
    other
        .list_sorts
        .insert("f:remote-folder".into(), super::list_sort::ListSort::Title);
    other.home();
    let next = serde_json::to_value(other).unwrap();
    a.receive_workspace(before, next, c);
    assert_eq!(a.active_note.as_ref().unwrap().id, selected);
    assert!(a.folder_tree.collapsed.contains("remote-folder"));
    assert_eq!(a.workspace.widths, Some([222., 333.]));
    assert_eq!(
        a.workspace.list_sorts.get("f:remote-folder"),
        Some(&super::list_sort::ListSort::Title)
    );
    let saved = super::workspace::Workspace::load(&a.backend.vault.read().unwrap())
        .unwrap()
        .unwrap();
    assert!(saved.id().is_none());
    assert!(saved.collapsed.contains("remote-folder"));
    println!("incoming workspace applied without switching the active editor");
}

fn check_note_protection(a: &mut MyNoteApp, w: &mut Window, c: &mut Context<MyNoteApp>) {
    const MARKER: &str = "synthetic-body-47291";
    let note = a
        .backend
        .vault
        .read()
        .unwrap()
        .create_note(CreateNoteInput {
            title: Some("加密回归测试".into()),
            body: Some(format!("{MARKER}\n- [ ] {MARKER}")),
            ..Default::default()
        })
        .unwrap();
    let id = &note.id;
    a.update_catalog_note(&note);
    a.select_note(Some(id.clone()), w, c);
    assert!(a.search.matches(id, MARKER));
    assert_eq!(a.search.knowledge[id].tasks.len(), 1);

    // Keep a catalog scan in flight and inspect the very same UI turn.
    a.refresh_vault_async(true, w, c);
    a.open_crypto_dialog(
        CryptoDialogMode::Encrypt {
            note_id: id.clone(),
            title: note.title.clone(),
        },
        w,
        c,
    );
    for input in [&a.crypto_pass_input, &a.crypto_confirm_input] {
        input.update(c, |s, c| s.set_value("test-only", w, c));
    }
    a.confirm_crypto_dialog(w, c);
    assert!(a.is_active_note_locked());
    assert!(a.body_input.read(c).value().is_empty());
    let row = a.notes.iter().find(|n| n.id == *id).unwrap();
    assert!(
        row.encrypted && !row.snippet.contains(MARKER),
        "locked note retained plaintext list row"
    );
    assert!(a.catalog_edits.contains(id));
    let persisted = a.backend.vault.read().unwrap().get_note(id).unwrap();
    assert!(persisted.encrypted && !persisted.body.contains(MARKER));
    // Simulate the completion of an older scan after the lock.
    let mut stale = vec![NoteSummary::from(&note)];
    let mut index = search::Index::default();
    index.update(&note);
    a.merge_catalog_edits(&mut stale, &mut index, false);
    assert!(
        stale
            .iter()
            .any(|n| n.id == *id && n.encrypted && !n.snippet.contains(MARKER))
    );
    a.search = index;
    assert!(a.search.cached(id).is_none());
    assert!(!a.search.matches(id, MARKER));
    assert!(a.search.knowledge[id].tasks.is_empty());

    // A history modal may already contain plaintext when another surface locks the note.
    for tray in [false, true] {
        a.unlock_input
            .update(c, |s, c| s.set_value("test-only", w, c));
        a.unlock_active_note(w, c);
        assert!(a.active_note.as_ref().unwrap().body.contains(MARKER));
        assert!(!a.search.matches(id, MARKER));
        a.history = Some(history::History::new(
            a.active_note.clone().unwrap(),
            vec![],
        ));
        a.open_overlay(ActiveOverlay::History, c);
        if tray {
            a.relock_all_notes(w, c);
        } else {
            a.lock_note(id, w, c);
        }
        assert!(a.is_active_note_locked());
        assert!(a.history.is_none() && a.overlay == ActiveOverlay::None);
        assert!(a.body_input.read(c).value().is_empty());
        assert!(a.active_note.as_ref().unwrap().body.is_empty());
        assert!(a.active_note_base.as_ref().unwrap().body.is_empty());
        assert!(a.cached_outline.is_empty());
        assert_eq!(a.cached_words, 0);
    }

    a.open_crypto_dialog(
        CryptoDialogMode::DecryptRemove {
            note_id: id.clone(),
            title: note.title.clone(),
        },
        w,
        c,
    );
    a.crypto_pass_input
        .update(c, |s, c| s.set_value("test-only", w, c));
    a.confirm_crypto_dialog(w, c);
    let row = a.notes.iter().find(|n| n.id == *id).unwrap();
    assert!(!row.encrypted && row.snippet.contains(MARKER));
    assert!(a.search.matches(id, MARKER));
    assert_eq!(a.search.knowledge[id].tasks.len(), 1);
    println!("native note protection passed");
}

// Win32 schedules HWND destruction on the foreground executor. Drop the
// windows while the message pump is still running, before TLS teardown.
async fn close_test_windows(cx: &mut gpui::AsyncApp) {
    cx.update(|cx| {
        for handle in cx.windows() {
            let _ = cx.update_window(handle, |_, window, _| window.remove_window());
        }
    });
    // Let posted HWND teardown and IME messages drain before closing the pump.
    cx.background_executor()
        .timer(Duration::from_millis(80))
        .await;
    cx.update(|cx| cx.quit());
}

fn step_typing(app: &mut MyNoteApp, window: &mut Window, cx: &mut Context<MyNoteApp>) {
    let seq = (
        app.note_switch_seq,
        app.mode_switch_seq,
        app.tab_ui.typing.epoch,
    );
    app.typewriter_frame(seq, window, cx);
}

fn check_wiki_links(view: &Entity<MyNoteApp>, window: &mut Window, cx: &mut App) {
    let app = view.read(cx);
    let source = app.workspace.id().unwrap().to_owned();
    let target = app
        .notes
        .iter()
        .find(|note| note.id != source && !note.encrypted)
        .unwrap();
    let destination = target.id.clone();
    let body = format!(
        "参考 [[{}|{}末尾说明]] 和 `[[{}]]`\n\n[[不存在的目标]]",
        target.title,
        "中文换行".repeat(16),
        target.title
    );
    let offset = body.find("[[").unwrap() + 2;
    view.update(cx, |app, cx| {
        if app.workspace.typewriter {
            app.toggle_typewriter(window, cx);
        }
        app.set_editor_mode(EditorMode::Edit, window, cx);
        app.body_input
            .update(cx, |input, cx| input.set_value(body.clone(), window, cx));
        app.on_editor_keystroke(false, true, cx);
        app.flush_save_sync(cx);
    });
    for mode in [EditorMode::Edit, EditorMode::Split, EditorMode::Preview] {
        view.update(cx, |app, cx| app.set_editor_mode(mode, window, cx));
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        let app = view.read(cx);
        let tail = body.find("末尾说明").unwrap();
        let caret_at = |offset| {
            if mode == EditorMode::Edit {
                app.body_input.read(cx).range_to_bounds(&(offset..offset))
            } else {
                app.preview_state.read(cx).bounds_for_source_offset(
                    offset,
                    gpui_component::text::CaretAffinity::Downstream,
                )
            }
            .expect("wiki link is visible")
        };
        let first = caret_at(offset).center() + gpui::point(px(3.), px(0.));
        let last = caret_at(tail).center() + gpui::point(px(3.), px(0.));
        assert!(last.y > first.y, "wiki link wraps in {mode:?}");
        if mode == EditorMode::Edit {
            mouse_gesture(
                first,
                first,
                gpui::Modifiers {
                    alt: true,
                    ..Default::default()
                },
                window,
                cx,
            );
            assert_eq!(view.read(cx).workspace.id(), Some(source.as_str()));
            mouse_gesture(
                first,
                first + gpui::point(px(32.), px(0.)),
                Default::default(),
                window,
                cx,
            );
            assert!(
                !view
                    .read(cx)
                    .body_input
                    .read(cx)
                    .selected_range()
                    .is_empty()
            );
            assert_eq!(view.read(cx).workspace.id(), Some(source.as_str()));
        }
        click_at(
            if mode == EditorMode::Preview {
                first
            } else {
                last
            },
            window,
            cx,
        );
        assert_eq!(
            view.read(cx).workspace.id(),
            Some(destination.as_str()),
            "wiki jump {mode:?}"
        );
        view.update(cx, |app, cx| app.navigate(true, window, cx));
        assert_eq!(view.read(cx).workspace.id(), Some(source.as_str()));
        assert_eq!(
            view.read(cx).active_note.as_ref().unwrap().body.trim_end(),
            body
        );
    }
    view.update(cx, |app, cx| {
        app.set_editor_mode(EditorMode::Edit, window, cx)
    });
    window.draw(cx).clear(cx);
    for marker in ["`[[", "[[不存在"] {
        let offset = body.find(marker).unwrap() + 2;
        let input = view.read(cx).body_input.read(cx);
        let rect = input.range_to_bounds(&(offset..offset)).unwrap();
        click_at(rect.center() + gpui::point(px(2.), px(0.)), window, cx);
        assert_eq!(view.read(cx).workspace.id(), Some(source.as_str()));
    }
    assert_eq!(view.read(cx).tab_ui.repair.as_deref(), Some("不存在的目标"));
}

async fn check_mode_frames(
    view: &Entity<MyNoteApp>,
    handle: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
) {
    for mode in [
        EditorMode::Edit,
        EditorMode::Split,
        EditorMode::Preview,
        EditorMode::Edit,
    ] {
        let frame = |cx: &mut gpui::AsyncApp, switch: bool| {
            cx.update(|c| {
                handle
                    .update(c, |_, w, c| {
                        if switch {
                            view.update(c, |a, c| a.set_editor_mode(mode, w, c));
                        }
                        w.draw(c).clear(c);
                        let app = view.read(c);
                        let input = app.body_input.read(c);
                        let editor = (mode != EditorMode::Preview).then(|| input.input_bounds());
                        let preview =
                            (mode != EditorMode::Edit).then(|| app.preview_scroll.bounds());
                        let has_content = mode == EditorMode::Edit
                            || !app
                                .preview_state
                                .read(c)
                                .rendered_text()
                                .as_str()
                                .is_empty();
                        (editor, preview, has_content)
                    })
                    .unwrap()
            })
        };
        let first = frame(cx, true);
        cx.background_executor()
            .timer(Duration::from_millis(260))
            .await;
        let settled = frame(cx, false);
        assert_eq!(first, settled, "layout shifted in {mode:?}");
        assert!(first.2, "no first-frame content in {mode:?}");
    }

    // A cold, uncached preview must not drop the prefix while parsing the tail.
    cx.update(|c| {
        handle
            .update(c, |_, w, c| {
                view.update(c, |a, c| {
                    let body = "## 测试\n\n长文章的段落\n\n".repeat(300) + "全文结束";
                    a.body_input.update(c, |s, c| s.set_value(body, w, c));
                    a.dirty_body = true;
                    a.set_editor_mode(EditorMode::Split, w, c);
                });
                w.draw(c).clear(c);
            })
            .unwrap()
    });
    for frame in 0..80 {
        let complete = cx.update(|c| {
            handle
                .update(c, |_, w, c| {
                    if frame == 1 {
                        view.update(c, |a, c| a.set_editor_mode(EditorMode::Preview, w, c));
                    }
                    w.draw(c).clear(c);
                    let text = view.read(c).preview_state.read(c).rendered_text();
                    assert!(
                        text.as_str().contains("长文章的段落"),
                        "blank frame {frame}"
                    );
                    text.as_str().contains("全文结束")
                })
                .unwrap()
        });
        if complete && frame > 0 {
            return;
        }
        cx.background_executor()
            .timer(Duration::from_millis(25))
            .await;
    }
    panic!("preview never finished parsing");
}

async fn check_folder_hover(
    view: &Entity<MyNoteApp>,
    handle: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
) {
    let paths: Vec<_> = (0..=12).map(|d| vec!["A"; d].join("/")).collect();
    let hover = |position, w: &mut Window, c: &mut App| {
        w.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position,
                ..Default::default()
            }),
            c,
        );
        w.draw(c).clear(c);
    };
    let wait = |cx: &gpui::AsyncApp| cx.background_executor().timer(Duration::from_millis(240));
    for kind in [
        ContextMenuKind::Note {
            note_id: "demo".into(),
            title: "demo".into(),
            folder: String::new(),
            encrypted: false,
            pinned: false,
            file_path: String::new(),
        },
        ContextMenuKind::Batch,
        ContextMenuKind::Move,
    ] {
        let multi = !matches!(kind, ContextMenuKind::Note { .. });
        let tags = !matches!(kind, ContextMenuKind::Move);
        cx.update(|c| {
            handle
                .update(c, |_, w, c| {
                    view.update(c, |a, c| {
                        if multi && !a.batch.enabled {
                            for index in 0..2 {
                                a.select_batch(a.notes[index].id.clone(), false, c);
                            }
                        }
                        let old = std::mem::take(&mut a.folders);
                        for (depth, path) in paths.iter().skip(1).enumerate() {
                            a.folders.push(FolderInfo {
                                path: path.clone(),
                                name: "A".into(),
                                depth,
                                parent: path.rsplit_once('/').map(|(p, _)| p.to_owned()),
                                note_count: 0,
                            });
                        }
                        if multi {
                            for i in 0..24 {
                                let name = format!("B{i}");
                                a.folders.push(FolderInfo {
                                    path: name.clone(),
                                    name,
                                    depth: 0,
                                    parent: None,
                                    note_count: 0,
                                });
                            }
                        }
                        let x = if multi { 1200. } else { 310. };
                        a.open_context_menu(kind, gpui::point(px(x), px(250.)), c);
                        a.folders = old;
                    });
                    w.draw(c).clear(c);
                })
                .unwrap()
        });
        wait(cx).await;
        if tags {
            cx.update(|c| {
                handle
                    .update(c, |_, w, c| {
                        w.draw(c).clear(c);
                        let root = view.read(c).cascade.scroll("").bounds();
                        hover(gpui::point(root.center().x, root.top() - px(48.)), w, c);
                    })
                    .unwrap()
            });
            wait(cx).await;
        }
        for (depth, parent) in paths.iter().take(if tags { 4 } else { 12 }).enumerate() {
            cx.update(|c| {
                handle
                    .update(c, |_, w, c| {
                        w.draw(c).clear(c);
                        let app = view.read(c);
                        assert_eq!(app.tags_open(), tags && depth == 0);
                        assert_eq!(app.batch.ids.len(), if multi { 2 } else { 0 });
                        let bounds = app.cascade.scroll(parent).bounds();
                        assert!(
                            bounds.size.width > px(50.),
                            "missing submenu for {parent:?}"
                        );
                        assert!(
                            bounds.left() >= px(0.) && bounds.right() <= w.viewport_size().width
                        );
                        let point = bounds.origin + gpui::point(px(36.), px(16.));
                        hover(point, w, c);
                        if depth == 0 {
                            w.dispatch_event(
                                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                                    position: point,
                                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-5.))),
                                    ..Default::default()
                                }),
                                c,
                            );
                            w.draw(c).clear(c);
                        }
                    })
                    .unwrap()
            });
            wait(cx).await;
        }
        cx.update(|c| {
            handle
                .update(c, |_, w, c| {
                    w.draw(c).clear(c);
                    assert!(view.read(c).open_depth() > 0);
                    hover(gpui::point(px(12.), px(700.)), w, c);
                })
                .unwrap()
        });
        wait(cx).await;
        cx.update(|c| {
            assert_eq!(view.read(c).open_depth(), 0);
            assert!(view.read(c).context_menu.is_some());
        });
    }
}

fn check_menus_and_preview(view: &Entity<MyNoteApp>, window: &mut Window, cx: &mut App) {
    view.update(cx, |a, c| {
        let id = a.active_note.as_ref().unwrap().id.clone();
        let old = std::mem::take(&mut a.folders);
        for parent in ["", "A00", "A00/A00"] {
            for i in 0..25 {
                let name = format!("A{i:02}");
                a.folders.push(FolderInfo {
                    path: if parent.is_empty() {
                        name.clone()
                    } else {
                        format!("{parent}/{name}")
                    },
                    name,
                    parent: (!parent.is_empty()).then(|| parent.to_owned()),
                    depth: 0,
                    note_count: 0,
                });
            }
        }
        a.select_batch(id.clone(), false, c);
        a.note_batch_menu(&id, gpui::point(px(310.), px(250.)), c);
        a.folders = old;
        assert!(matches!(
            a.context_menu.as_ref().unwrap().kind,
            ContextMenuKind::Batch
        ));
        assert!(a.overlay == ActiveOverlay::None);
    });
    window.draw(cx).clear(cx);
    for key in ["down", "right", "right", "end"] {
        view.update(cx, |a, c| assert!(a.cascade_key(key, window, c)));
        window.draw(cx).clear(cx);
    }
    let scroll = |s: &str| view.read(cx).cascade.scroll(s);
    assert!(scroll("A00/A00").max_offset().y > px(200.));
    assert!(scroll("A00/A00").offset().y < px(0.));
    assert_eq!(scroll("A00").offset().y, px(0.));
    let target = scroll("A00/A00").bounds().center();
    let prior = scroll("A00/A00").offset().y;
    window.dispatch_event(
        gpui::PlatformInput::Scroll(gpui::ScrollEvent {
            position: target,
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(96.))),
            ..Default::default()
        }),
        cx,
    );
    window.draw(cx).clear(cx);
    assert!(view.read(cx).cascade.scroll("A00/A00").offset().y > prior);
    assert_eq!(view.read(cx).cascade.scroll("").offset().y, px(0.));
    assert_eq!(view.read(cx).cascade.scroll("A00").offset().y, px(0.));
    view.update(cx, |a, c| {
        a.tags = (0..80)
            .map(|i| TagInfo {
                name: format!("标签{i:02}"),
                count: 1,
            })
            .collect();
        a.open_context_menu(ContextMenuKind::Labels, gpui::point(px(310.), px(250.)), c);
    });
    window.draw(cx).clear(cx);
    let tags = view.read(cx).cascade.scroll("#tags/");
    assert!(tags.max_offset().y > px(1000.));
    view.update(cx, |a, c| assert!(a.cascade_key("up", window, c)));
    window.draw(cx).clear(cx);
    assert!(tags.offset().y < px(0.));
    view.update(cx, |a, c| {
        a.batch_input
            .update(c, |i, c| i.set_value("标签79", window, c))
    });
    window.draw(cx).clear(cx);
    window.draw(cx).clear(cx);
    assert_eq!(tags.offset().y, px(0.));
    assert_eq!(tags.max_offset().y, px(0.));
    view.update(cx,|a,c|{
let id=a.batch.ids.first().unwrap().clone();
a.select_batch(id,false,c);
assert!(!a.batch.enabled&&a.context_menu.is_none());
a.set_editor_mode(EditorMode::Preview,window,c);
a.outline_open_preview=false;
a.toggle_outline(c);
a.toggle_outline(c);
assert!(!a.outline_enabled());
let html=rich_html::prepare("<font color='red'>红色文字</font>\n\n<span style='background-color:yellow'>底色</span>\n\n<details open>\n<summary>标题</summary>\n\n- 一个\n- 两个\n\n</details>\n\n<progress value='70' max='100'>70%</progress>");
a.preview_state=c.new(|c|TextViewState::markdown(&html,c).hit_testable(true));
});
    window.draw(cx).clear(cx);
    window.draw(cx).clear(cx);
    assert!(
        rich_html::RENDERED.load(Ordering::Relaxed) & 7 == 7,
        "missing native markup rendering"
    );
    for expected in [false, true] {
        let (point, open) = rich_html::FOLD.take().unwrap();
        assert_ne!(open, expected);
        click_at(point, window, cx);
        window.draw(cx).clear(cx);
        window.draw(cx).clear(cx);
        assert_eq!(rich_html::FOLD.get().unwrap().1, expected, "fold toggle");
    }

    // Optional local fixture. Keep private documents out of source control.
    if let Some(path) = std::env::var_os("MYNOTE_SMOKE_MARKDOWN") {
        let data = std::fs::read_to_string(path).unwrap();
        let source = rich_html::prepare(&data);
        assert_eq!(source.len(), data.len());
        view.update(cx, |a, c| {
            a.preview_state = c.new(|c| TextViewState::markdown(&source, c).hit_testable(true));
            c.notify()
        });
        for _ in 0..3 {
            window.draw(cx).clear(cx);
        }
    }
}

fn verify_fixture(view: &Entity<MyNoteApp>, window: &mut Window, cx: &mut App) {
    let state = view.read(cx).preview_state.read(cx);
    let rendered = state.rendered_text();
    let text = rendered.as_str();
    println!("rendered bytes {}", text.len());
    let path = std::env::var_os("MYNOTE_SMOKE_MARKDOWN").unwrap();
    let data = std::fs::read_to_string(path).unwrap();
    for (input, output) in [
        ("X^2^", "X²"),
        ("H~2~O", "H₂O"),
        (":smile:", "😄"),
        (":heart:", "❤️"),
        (":star:", "⭐"),
        (":rocket:", "🚀"),
        (":fire:", "🔥"),
    ] {
        if data.contains(input) {
            assert!(text.contains(output), "missing {output}")
        }
    }
    if data.contains("<progress") && data.contains("</progress> 70%") {
        assert_eq!(text.matches("70%").count(), data.matches("70%").count());
    }
    let mut count = 0;
    for block in data.split("```mermaid").skip(1) {
        let (chart, _) = block.split_once("```").unwrap();
        assert!(
            super::mermaid::test_diagram(chart.trim()),
            "diagram {}",
            count + 1
        );
        count += 1;
    }
    println!("rendered {count} diagrams");
    let max = view.read(cx).preview_scroll.max_offset().y;
    for page in 0..=((f32::from(max) / 440.).ceil() as i32).min(160) {
        view.read(cx)
            .preview_scroll
            .set_offset(gpui::point(px(0.), -px(440. * page as f32).min(max)));
        window.refresh();
        window.draw(cx).clear(cx);
    }
    assert!(!text.is_empty());
}

async fn check_note_task_motion(
    view: &Entity<MyNoteApp>,
    handle: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
) {
    let draw = |cx: &mut gpui::AsyncApp, action: usize| {
        cx.update(|c| {
            c.update_window(handle, |_, w, c| {
                if action != 0 {
                    view.update(c, |a, c| a.probe_note_motion(action, w, c));
                }
                w.draw(c).clear(c);
                let a = view.read(c);
                (
                    a.todos.first_text.bounds().top(),
                    a.note_task_motion_state(),
                    a.todos.busy,
                    c.reduce_motion(),
                )
            })
            .unwrap()
        })
    };
    draw(cx, 1);
    cx.background_executor()
        .timer(Duration::from_millis(200))
        .await;
    let (top, _, _, reduced) = draw(cx, 0);
    for action in [2, 3] {
        draw(cx, action);
        let mut moved = false;
        let mut settled = false;
        for _ in 0..100 {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let (y, (done, running), busy, _) = draw(cx, 0);
            if running && y > top + px(0.5) && y < top + px(61.5) {
                moved = true;
            }
            if !busy && !running && done == (action == 2) && (y - top).abs() < px(0.5) {
                settled = true;
                break;
            }
        }
        assert!(
            settled && (reduced || moved),
            "note task animation {action} moved={moved} settled={settled}"
        );
    }
    draw(cx, 4);
    eprintln!("three duplicate Markdown tasks reorder smoothly in both directions");
}
fn check_row_slide(
    view: &Entity<MyNoteApp>,
    handle: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
) {
    let moved = cx.update(|c| {
        c.update_window(handle, |_, w, c| {
            let probe = view.read(c).todos.row_probe.clone();
            let before = view.read(c).todos.first_text.bounds();
            let selected = view.read(c).workspace.todo.selected.clone();
            for index in [0, 2] {
                view.update(c, |a, c| {
                    a.workspace.todo.selected = a.todos.rows[index].key.clone();
                    c.notify()
                });
                w.draw(c).clear(c);
            }
            assert_eq!(before, view.read(c).todos.first_text.bounds());
            view.update(c, |a, c| {
                a.workspace.todo.selected = selected;
                c.notify()
            });
            probe
                .get()
                .map(|(actual, goal)| (actual.top() != goal.top(), c.reduce_motion()))
        })
        .unwrap()
    });
    assert!(
        moved.is_some_and(|(sliding, reduced)| sliding || reduced),
        "missing task selection movement"
    );
    eprintln!("todo selection glides independently of row layout");
}

async fn check_settings_window(view: &Entity<MyNoteApp>, cx: &mut gpui::AsyncApp) {
    cx.update(|c| view.update(c, |a, c| a.open_settings_window(SettingsTab::Shortcuts, c)));
    let mut found = None;
    for _ in 0..150 {
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
        found = cx.update(|c| view.read(c).settings_window.as_ref().and_then(|s| s.handle));
        if found.is_some() {
            break;
        }
    }
    let settings = found.expect("native settings did not open");
    let escape = || {
        gpui::PlatformInput::KeyDown(KeyDownEvent {
            keystroke: gpui::Keystroke::parse("escape").unwrap(),
            is_held: false,
            prefer_character_input: false,
        })
    };
    cx.update(|c| {
        settings
            .update(c, |_, w, c| {
                w.draw(c).clear(c);
                assert!(view.read(c).settings_selected(SettingsTab::Shortcuts));
                view.update(c, |a, c| {
                    a.start_recording_shortcut(ShortcutField::NewNote, w, c)
                });
                w.dispatch_event(escape(), c);
                assert!(view.read(c).recording_shortcut.is_none());
                assert!(view.read(c).is_settings_window(w));
                view.update(c, |a, c| {
                    a.in_workspace(w, c, |a, main, c| {
                        assert_eq!(main.window_handle(), a.workspace_window);
                        main.focus(&a.focus_handle, c);
                        a.open_settings_window(SettingsTab::Privacy, c);
                    })
                });
            })
            .unwrap();
    });
    cx.update(|c| {
        settings
            .update(c, |_, w, c| {
                w.draw(c).clear(c);
                assert!(view.read(c).is_settings_window(w));
                assert!(view.read(c).settings_selected(SettingsTab::Privacy));
                for tab in [SettingsTab::Account, SettingsTab::Backup] {
                    view.update(c, |a, c| {
                        a.open_settings_window(tab, c);
                        a.modal_focus_pending = false;
                        a.request_settings_focus();
                        assert!(!a.modal_focus_pending);
                    });
                    w.draw(c).clear(c);
                    assert!(view.read(c).overlay_focus.is_focused(w));
                    assert!(view.read(c).settings_selected(tab));
                }
                w.dispatch_event(escape(), c);
                assert!(view.read(c).settings_window.is_none());
            })
            .unwrap();
    });
    cx.update(|c| assert!(settings.update(c, |_, _, _| ()).is_err()));
    eprintln!("settings window reuse, shortcut cancellation, privacy and close passed");
}

// Exercise the expired-session UI in the disposable window. Feed the command
// result through the normal poller without using credentials or a network.
fn check_relogin_transition(view: &Entity<MyNoteApp>, w: &mut Window, c: &mut App) {
    use crate::backend::sync::Command;

    let (tx, rx) = std::sync::mpsc::channel();
    view.update(c, |a, c| {
        assert!(a.guard.running.is_none());
        a.config.local_path = Some(a.config.vault_path.clone());
        a.guard.locked = true;
        assert!(a.guard.show_lock_page());
        c.notify();
    });
    w.draw(c).clear(c);
    view.update(c, |a, c| {
        a.guard.running = Some((Command::Login, rx));
        a.backend.set_transition_stage("正在验证账号凭据…");
        c.notify();
    });
    w.draw(c).clear(c);
    view.update(c, |a, c| {
        assert!(a.guard.locked && a.guard.exclusive() && !a.guard.show_lock_page());
        a.backend
            .set_transition_stage("正在同步全部云端笔记与附件…");
        a.poll_security(w, c);
        assert_eq!(a.guard.last_transition_stage, "正在同步全部云端笔记与附件…");
    });
    w.draw(c).clear(c);
    tx.send(Err(anyhow::anyhow!("用户名或密码不正确"))).unwrap();
    view.update(c, |a, c| {
        a.poll_security(w, c);
        assert!(a.guard.locked && !a.guard.exclusive() && a.guard.show_lock_page());
        assert!(a.guard.last_transition_stage.is_empty());
    });
    eprintln!("expired login, credential check, sync progress and failed retry passed");
}

async fn check_archive(
    view: &Entity<MyNoteApp>,
    handle: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
) {
    let (id, second, total) = cx.update(|c| {
        handle
            .update(c, |_, w, c| {
                w.draw(c).clear(c);
                let app = view.read(c);
                let list = app.filtered_notes(c);
                let id = list[0].id.clone();
                let second = list[1].id.clone();
                let total = list.len();
                let target = app.folder_tree.nav_probe.borrow()["archive"].0.center();
                let source = app.note_list_follow.card_center(0);
                mouse_gesture(source, target, Default::default(), w, c);
                assert!(
                    view.read(c).batch_busy,
                    "drop onto archive should start a metadata write"
                );
                (id, second, total)
            })
            .unwrap()
    });
    for step in 0..7 {
        for _ in 0..150 {
            cx.background_executor()
                .timer(Duration::from_millis(25))
                .await;
            let ready = cx.update(|c| {
                handle
                    .update(c, |_, w, c| {
                        w.draw(c).clear(c);
                        let a = view.read(c);
                        !a.batch_busy && a.refresh_job.is_none() && !a.pending_refresh
                    })
                    .unwrap()
            });
            if ready {
                break;
            }
        }
        cx.update(|c| {
            handle
                .update(c, |_, w, c| {
                    view.update(c, |a, c| {
                        assert!(!a.batch_busy);
                        let archived =
                            |id: &str| a.notes.iter().find(|n| n.id == id).unwrap().archived_at;
                        match step {
                            0 => {
                                assert!(archived(&id).is_some());
                                assert!(!a.filtered_notes(c).iter().any(|n| n.id == id));
                                assert!(!a.recent_notes("").iter().any(|n| n.id == id));
                                a.show_toast("另一条通知", false, c);
                                assert_eq!(a.undo_label(), Some("撤销归档"));
                                a.check_archive_finder(&id, w, c);
                                a.undo_last(w, c);
                            }
                            1 => {
                                assert_eq!(archived(&id), None);
                                a.view = "all".into();
                                a.archive_notes(vec![id.clone(), second.clone()], true, w, c);
                            }
                            2 => {
                                assert!(archived(&id).is_some() && archived(&second).is_some());
                                a.view = "archive".into();
                                assert_eq!(a.filtered_notes(c).len(), 2);
                                a.archive_notes(vec![id.clone(), second.clone()], false, w, c);
                            }
                            3 => {
                                assert_eq!(archived(&id), None);
                                assert!(a.filtered_notes(c).is_empty());
                                a.view = "all".into();
                                assert_eq!(a.filtered_notes(c).len(), total);
                                a.apply_batch(
                                    vec![id.clone(), second.clone()],
                                    batch::Action::Delete,
                                    w,
                                    c,
                                );
                            }
                            4 => {
                                assert_eq!(a.undo_label(), Some("撤销删除"));
                                assert!(!a.notes.iter().any(|n| n.id == id || n.id == second));
                                a.undo_last(w, c);
                            }
                            5 => {
                                assert_eq!(a.filtered_notes(c).len(), total);
                                a.offer_undo("旧操作", "撤销旧操作", c, |_, _, _| {
                                    panic!("旧操作不能执行")
                                });
                                a.offer_undo("最新操作", "撤销最新操作", c, |a, _, c| {
                                    a.show_toast("已撤销", false, c)
                                });
                                assert_eq!(a.undo_label(), Some("撤销最新操作"));
                                a.undo_last(w, c);
                                assert_eq!(a.undo_label(), None);
                                a.defer_removal(
                                    DeleteTarget::Folder(a.notes[0].folder.clone()),
                                    w,
                                    c,
                                );
                                assert_eq!(a.undo_label(), Some("取消删除"));
                                a.undo_last(w, c);
                                assert!(a.undo.is_none());
                            }
                            _ => {
                                c.notify();
                            }
                        }
                    });
                    w.draw(c).clear(c);
                })
                .unwrap()
        });
    }
    eprintln!("archive drop, task search, undo and bulk restore passed");
}

fn check_sidebar_colors(view: &Entity<MyNoteApp>, w: &mut Window, c: &mut App) {
    let rows = view.read(c).folder_tree.nav_probe.clone();
    w.draw(c).clear(c);
    // Move off the selected item before changing views, as in a real click.
    // Otherwise a stale layout hover can be hidden by the new pointer event.
    for (selected, hovered) in [
        ("all", "tasks"),
        ("all", "pinned"),
        ("pinned", "pinned"),
        ("pinned", "recent"),
        ("recent", "recent"),
        ("recent", "archive"),
        ("archive", "archive"),
        ("archive", "trash"),
        ("trash", "trash"),
        ("trash", "tasks"),
        ("tasks", "tasks"),
        ("tasks", "pinned"),
        ("all", "all"),
    ] {
        let position = rows.borrow()[hovered].0.center();
        w.dispatch_event(
            gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                position,
                ..Default::default()
            }),
            c,
        );
        view.update(c, |a, c| {
            a.view = selected.into();
            c.notify();
        });
        w.draw(c).clear(c);
        for name in [
            "all", "tasks", "pinned", "today", "recent", "api", "archive", "trash",
        ] {
            let expected = if selected == name {
                t::list_selected_text()
            } else if hovered == name || name == "all" {
                t::fg()
            } else if matches!(name, "pinned" | "tasks") {
                t::fg2()
            } else {
                t::fg2().opacity(0.82)
            };
            assert_eq!(
                rows.borrow()[name].1,
                expected,
                "{name} selected={selected} hovered={hovered}"
            );
        }
    }
}

fn check_list_header(view: &Entity<MyNoteApp>, w: &mut Window, c: &mut App) {
    let original = view.read(c).workspace.widths;
    let initial = view.read(c).view.clone();
    check_sidebar_colors(view, w, c);
    for width in [245., 299., 300., 304., 490.] {
        let mut reference = None;
        for (name, batch) in [
            ("all", false),
            ("tasks", false),
            ("pinned", false),
            ("recent", false),
            ("api", false),
            ("trash", false),
            (
                "f:很长的文件夹名称不应该换行或者挤压列表上方的搜索框以及排序按钮",
                false,
            ),
            (
                "t:很长的标签名称不应该换行或者挤压列表上方的搜索框以及排序按钮",
                false,
            ),
            ("tasks", true),
            ("all", true),
            ("all", false),
        ] {
            view.update(c, |a, c| {
                a.workspace.widths = Some([232., width]);
                a.view = name.into();
                a.batch = Default::default();
                if batch {
                    a.select_all_rows(c);
                }
                c.notify();
            });
            for _ in 0..2 {
                w.draw(c).clear(c);
                let app = view.read(c);
                assert_eq!(app.batch.enabled, batch);
                let list = &app.note_list_follow;
                let title = list.title_anchor.bounds();
                let search = list.search_anchor.bounds();
                let sort = list.sort_anchor.bounds();
                assert!(title.size.width > px(0.) && search.size.width > px(0.));
                assert_eq!(search.origin.x, title.origin.x);
                assert_eq!(search.origin.y, sort.origin.y);
                assert_eq!(search.size.height, sort.size.height);
                assert_eq!(search.right() + px(6.), sort.left());
                let actual = (title.origin, title.size.height, search, sort);
                assert_eq!(
                    *reference.get_or_insert(actual),
                    actual,
                    "{name} at {width}"
                );
            }
        }
        eprintln!("list header stable at {width} px: {:?}", reference.unwrap());
    }
    view.update(c, |a, c| {
        a.view = "tasks".into();
        a.search_input
            .update(c, |s, c| s.set_value("深处的任务", w, c));
        c.notify();
    });
    w.draw(c).clear(c);
    view.update(c, |a, c| {
        assert_eq!(a.note_list_follow.result_badge, Some(1));
        a.view = "all".into();
        assert_eq!(a.filtered_notes(c).len(), a.notes.len());
        c.notify();
    });
    w.draw(c).clear(c);
    assert_eq!(view.read(c).note_list_follow.result_badge, None);
    view.update(c, |a, c| {
        a.open_tasks(w, c);
        assert_eq!(a.search_input.read(c).value(), "深处的任务");
        a.search_input.update(c, |s, c| s.set_value("", w, c));
        c.notify();
    });
    w.draw(c).clear(c);
    view.update(c, |a, c| {
        a.workspace.widths = original;
        a.view = initial;
        c.notify();
    });
    w.draw(c).clear(c);
}

async fn check_task_card(
    view: &Entity<MyNoteApp>,
    handle: gpui::AnyWindowHandle,
    cx: &mut gpui::AsyncApp,
) {
    let pin = |cx: &mut gpui::AsyncApp| {
        cx.update(|c| {
            c.update_window(handle, |_, w, c| {
                view.update(c, |app, c| app.probe_pin_todos(w, c));
            })
            .unwrap()
        });
    };
    pin(cx);
    for _ in 0..120 {
        if cx.update(|c| view.read(c).probe_card(0).is_some()) {
            break;
        }
        cx.background_executor()
            .timer(Duration::from_millis(20))
            .await;
    }
    let frame = |cx: &mut gpui::AsyncApp, click: Option<(f32, f32)>| {
        cx.update(|c| {
            let card = view
                .read(c)
                .probe_card_window()
                .expect("desktop todo window");
            card.update(c, |_, w, c| {
                w.draw(c).clear(c);
                if let Some((x, y)) = click {
                    click_at(gpui::point(px(x), px(y)), w, c);
                    w.draw(c).clear(c);
                }
            })
            .unwrap();
            view.read(c).probe_card_frame()
        })
    };
    let reduced = cx.update(|c| c.reduce_motion());
    let background = cx.background_executor().clone();
    let wait = |ms| background.timer(Duration::from_millis(ms));
    wait(380).await;
    let initial = frame(cx, None);
    assert_eq!((initial.0, initial.3), (218., 2));
    let saved =
        |cx: &mut gpui::AsyncApp| cx.update(|c| view.update(c, |a, c| a.probe_saved_card(c)));
    assert_eq!(saved(cx), (2, false), "normal quit retains both pins");
    // Force an atomic replacement failure in the temporary vault. A successful
    // retry must not require restarting or discarding the in-memory workspace.
    cx.update(|c| {
        view.update(c, |a, c| {
            let path = workspace::Workspace::path(&a.backend.vault.read().unwrap()).unwrap();
            let previous = path.with_extension("probe-backup");
            std::fs::rename(&path, &previous).unwrap();
            std::fs::create_dir(&path).unwrap();
            let paused = a.workspace.paused;
            a.workspace.paused = !paused;
            a.checkpoint_workspace(true, c);
            assert!(a.tab_ui.write_failed);
            std::fs::remove_dir(&path).unwrap();
            std::fs::rename(previous, &path).unwrap();
            a.checkpoint_workspace(true, c);
            assert!(!a.tab_ui.write_failed);
            a.workspace.paused = paused;
        })
    });
    assert_eq!(saved(cx), (2, false));
    let restart = |cx: &mut gpui::AsyncApp| {
        cx.update(|c| {
            handle
                .update(c, |_, w, c| {
                    view.update(c, |a, c| a.probe_restore_card(w, c))
                })
                .unwrap();
        })
    };
    restart(cx);
    wait(380).await;
    assert_eq!(frame(cx, None).3, 2, "normal restart restores both tasks");
    assert!(frame(cx, Some((120., 84.))).4, "card-local selection");
    for index in 0..2 {
        let original = cx.update(|c| view.read(c).probe_card(index).unwrap().1);
        for done in [!original, original] {
            let before = frame(cx, Some((28., 84. + 55. * index as f32))).1;
            for _ in 0..150 {
                if cx.update(|c| {
                    let a = view.read(c);
                    !a.todos.busy && a.probe_card(index).is_some_and(|v| v.1 == done)
                }) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(15))
                    .await;
            }
            assert_eq!(
                cx.update(|c| view.read(c).probe_card(index).unwrap().1),
                done
            );
            frame(cx, None);
            wait(70).await;
            let mid = frame(cx, None).1;
            wait(330).await;
            let after = frame(cx, None).1;
            if !reduced {
                assert!(
                    mid > before.min(after) && mid < before.max(after),
                    "progress {before} -> {mid} -> {after}"
                );
            }
        }
    }
    for (x, goal, menu) in [(258., 58., false), (290., 218., true), (290., 218., false)] {
        frame(cx, Some((x, 28.)));
        wait(25).await;
        frame(cx, None);
        wait(50).await;
        let mid = frame(cx, None).0;
        wait(300).await;
        let state = frame(cx, None);
        assert_eq!(
            (state.0, state.2, state.3),
            (goal, menu, if goal == 58. { 0 } else { 2 })
        );
        if !reduced && (goal == 58. || menu) {
            assert!(mid > 58. && mid < 218., "card height {mid}");
        }
    }
    frame(cx, Some((290., 28.)));
    wait(180).await;
    assert!(frame(cx, None).2);
    frame(cx, Some((245., 134.)));
    let status = |cx: &mut gpui::AsyncApp| cx.update(|c| view.read(c).probe_card_status());
    wait(40).await;
    frame(cx, None);
    wait(320).await;
    let empty = frame(cx, None);
    assert_eq!(
        status(cx),
        (0, false, true),
        "clearing pins keeps the card open"
    );
    assert_eq!(empty, (163., 0., false, 0, false));
    frame(cx, Some((290., 28.)));
    wait(300).await;
    assert_eq!(
        frame(cx, None),
        (163., 0., true, 0, false),
        "menu must fit the empty card"
    );
    frame(cx, Some((70., 80.)));
    wait(170).await;
    assert_eq!(frame(cx, None), empty);
    cx.update(|c| {
        handle
            .update(c, |_, w, c| {
                // The hidden list has not drawn since the card changed completion and sort order.
                let scroll = view.read(c).tab_ui.task_scroll.clone();
                let offset = scroll.offset();
                scroll.set_offset(Default::default());
                w.draw(c).clear(c);
                let previous = view.read(c).workspace.todo.selected.clone();
                let key = view.read(c).todos.rows[1].key.clone();
                let note = view.read(c).workspace.id().map(str::to_owned);
                view.update(c, |a, c| {
                    a.workspace.todo.selected = key.clone();
                    c.notify()
                });
                w.draw(c).clear(c);
                let text = view.read(c).todos.first_text.bounds();
                let point = gpui::point(text.right() + px(20.), text.center().y);
                for count in [1, 0] {
                    assert_eq!(view.read(c).todos.rows[1].key, key, "selected task changed");
                    assert!(
                        !view
                            .read(c)
                            .todos
                            .row_probe
                            .get()
                            .unwrap()
                            .1
                            .contains(&point)
                    );
                    click_at(point, w, c);
                    let app = view.read(c);
                    assert_eq!(
                        app.probe_card_status(),
                        (count, false, true),
                        "row pin toggle"
                    );
                    assert_eq!(app.todos.first_text.bounds(), text);
                    assert_eq!(app.workspace.todo.selected, key);
                    assert_eq!(app.workspace.id(), note.as_deref());
                    assert!(!app.todos.busy);
                }
                scroll.set_offset(offset);
                view.update(c, |a, c| {
                    a.workspace.todo.selected = previous;
                    c.notify()
                });
            })
            .unwrap();
    });
    eprintln!("unselected task row pin toggled without moving text or opening a note");
    pin(cx);
    wait(80).await;
    assert_eq!(status(cx), (2, false, true));
    frame(cx, Some((290., 28.)));
    wait(185).await;
    frame(cx, Some((245., 100.)));
    assert_eq!(saved(cx), (2, true), "hide is durable before the fade ends");
    wait(350).await;
    assert_eq!(status(cx), (2, true, false), "hide retains both pins");
    restart(cx);
    wait(100).await;
    assert_eq!(
        status(cx),
        (2, true, false),
        "hidden stays hidden across restart"
    );
    cx.update(|c| {
        handle
            .update(c, |_, w, c| view.update(c, |a, c| a.show_todo_card(w, c)))
            .unwrap()
    });
    wait(380).await;
    assert_eq!(frame(cx, None).3, 2);
    for remaining in [1, 0] {
        cx.update(|c| {
            let card = view.read(c).probe_card_window().unwrap();
            card.update(c, |_, w, c| {
                w.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: gpui::point(px(316.), px(84.)),
                        ..Default::default()
                    }),
                    c,
                );
                w.draw(c).clear(c);
            })
            .unwrap();
        });
        frame(cx, Some((316., 84.)));
        wait(40).await;
        assert_eq!(
            status(cx),
            (remaining, false, true),
            "row removal keeps the card"
        );
        frame(cx, None);
        wait(300).await;
        assert_eq!(frame(cx, None).0, 163.);
    }
    assert_eq!(saved(cx), (0, false));
    restart(cx);
    wait(380).await;
    assert_eq!(
        status(cx),
        (0, false, true),
        "a deliberately open empty card is restored"
    );
    pin(cx);
    wait(90).await;
    frame(cx, Some((258., 28.)));
    wait(40).await;
    frame(cx, None);
    wait(300).await;
    assert_eq!(frame(cx, None).0, 58.);
    frame(cx, Some((322., 28.)));
    assert_eq!(
        saved(cx),
        (0, true),
        "quit during fade must not restore pins"
    );
    pin(cx);
    // The hidden native test window has no compositor frames while we wait.
    // Draw the reopened card once so its expansion starts before checking the rows.
    frame(cx, None);
    wait(380).await;
    assert_eq!(
        status(cx),
        (2, false, true),
        "an old fade cannot close a reopened card"
    );
    assert_eq!(frame(cx, None).3, 2);
    frame(cx, Some((322., 28.)));
    assert_eq!(saved(cx), (0, true));
    for _ in 0..60 {
        wait(20).await;
        if status(cx) == (0, true, false) {
            restart(cx);
            wait(180).await;
            assert_eq!(
                status(cx),
                (0, true, false),
                "closed stays closed after restart"
            );
            eprintln!(
                "desktop task card selection, checks, progress, fold, menu, clear while open and close with unpin passed"
            );
            return;
        }
    }
    panic!("close did not remove pins and dismiss the desktop task card");
}

fn check_markdown_alarm(view: &Entity<MyNoteApp>, id: &str, w: &mut Window, c: &mut App) {
    let original = view.update(c, |a, c| {
        a.end_split(false, w, c);
        a.open_from_list(id.to_string(), true, w, c);
        a.set_editor_mode(EditorMode::Edit, w, c);
        let original = (
            a.workspace.widths,
            a.view.clone(),
            a.active_note.as_ref().unwrap().body.clone(),
        );
        a.view = "tasks".into();
        a.set_filter(1, c);
        a.search_input
            .update(c, |s, c| s.set_value("整理配置", w, c));
        original
    });
    let short = "一\n二\n三\n四\n- [ ] 整理配置";
    let long = format!("{short}{}", "1234567890完整".repeat(60));
    for (index, body) in [short, long.as_str()].into_iter().enumerate() {
        view.update(c, |a, c| {
            a.body_input
                .update(c, |input, c| input.set_value(body.to_owned(), w, c));
            a.on_editor_keystroke(false, true, c);
            a.flush_save_sync(c);
            assert!(!a.saving);
            a.prepare_todos(w, c);
            assert_eq!(a.todos.rows.len(), 1);
            let row = &a.todos.rows[0];
            assert!(row.text.starts_with("整理配置"));
            let pin = row.pin();
            let key = row.key.clone();
            if index == 0 {
                a.open_reminders(Some(super::reminders::Target::Task(pin.clone())), w, c);
                a.save_alarm(c);
                a.closing_overlay = None;
            }
            assert!(
                a.task_alarm_time(&pin).is_some(),
                "reminder lost after edit"
            );
            a.workspace.todo.selected = key;
            c.notify();
        });
        for width in [245., 300., 490.] {
            view.update(c, |a, c| {
                a.workspace.widths = Some([232., width]);
                a.alarms.probes[0] = gpui::ScrollHandle::default();
                c.notify();
            });
            w.draw(c).clear(c);
            let a = view.read(c);
            let bell = a.alarms.probes[0].bounds();
            let list = a.tab_ui.task_scroll.bounds();
            let label = a.todos.first_text.bounds();
            assert!(
                bell.size.width >= px(21.)
                    && (bell.center().y - label.center().y).abs() <= px(1.)
                    && bell.left() >= label.right()
                    && bell.right() + px(22.) <= list.right()
                    && bell.top() >= list.top()
                    && bell.bottom() <= list.bottom(),
                "alarm {bell:?} label {label:?} list {list:?}"
            );
        }
    }
    let bell = view.read(c).alarms.probes[0].bounds();
    click_at(bell.center(), w, c);
    w.draw(c).clear(c);
    assert!(view.read(c).overlay == ActiveOverlay::Reminders);
    view.update(c, |a, c| {
        a.close_overlay(c);
        a.closing_overlay = None;
        a.workspace.reminders.clear();
        a.search_input.update(c, |s, c| s.set_value("", w, c));
        a.workspace.widths = original.0;
        a.view = original.1;
        a.body_input.update(c, |i, c| i.set_value(original.2, w, c));
        a.on_editor_keystroke(false, true, c);
        a.flush_save_sync(c);
        a.checkpoint_workspace(true, c);
    });
    eprintln!("line 5 alarm retained and clickable after long edit at 245, 300 and 490 px");
}

fn open_test_finder(view: &Entity<MyNoteApp>, id: &str, w: &mut Window, c: &mut App) {
    view.update(c, |a, c| {
        a.end_split(false, w, c);
        a.open_from_list(id.to_owned(), true, w, c);
        a.set_editor_mode(EditorMode::Edit, w, c);
        a.open_palette(w, c);
        assert!(a.finder_contains(id, c));
    });
    w.draw(c).clear(c);
}
fn check_new_features(view: &Entity<MyNoteApp>, id: &str, w: &mut Window, c: &mut App) {
    w.draw(c).clear(c);
    super::finder::check_navigation(view, w, c);
    for mac in [true, false] {
        view.update(c, |a, c| {
            a.tab_ui.test_mac_titlebar = mac;
            c.notify();
        });
        w.draw(c).clear(c);
        let bell = view.read(c).tab_ui.reminder_button.bounds();
        let margin = w.viewport_size().width - bell.origin.x - bell.size.width;
        assert!(bell.size.width >= px(24.), "{bell:?}");
        if mac {
            assert!(
                (margin - px(6.)).abs() <= px(1.),
                "macOS bell margin {margin:?}"
            );
        } else {
            assert!(margin >= px(132.), "Windows controls margin {margin:?}");
        }
    }
    view.update(c, |a, c| {
        a.palette_input
            .update(c, |i, c| i.set_value("is:encrypted", w, c));
        assert!(!a.finder_contains(id, c));
    });
    w.draw(c).clear(c);
    view.update(c, |a, c| {
        a.open_reminders(Some(super::reminders::Target::Note(id.to_owned())), w, c);
    });
    w.draw(c).clear(c);
    let choices = view.read(c).alarms.choices.clone();
    let initial = choices.clone().map(|p| p.get().unwrap().1);
    for option in [3, 1, 0] {
        view.update(c, |a, c| a.probe_alarm_options(option, c));
        w.draw(c).clear(c);
        for (i, probe) in choices.iter().enumerate() {
            let (rect, target) = probe.get().unwrap();
            // The whole modal translates vertically during its entrance.
            let origin = choices[0].get().unwrap().1.top();
            assert_eq!(target.top() - origin, initial[i].top() - initial[0].top());
            assert_eq!(target.left() == initial[i].left(), option == 0);
            if option == 3 && !c.reduce_motion() {
                assert_ne!(rect, target);
            }
        }
    }
    view.update(c, |a, c| {
        a.check_alarm_delivery(w, c);
        a.open_reminders(None, w, c);
    });
    w.draw(c).clear(c);
    view.update(c, |a, c| a.open_overlay(ActiveOverlay::SyncCenter, c));
    w.draw(c).clear(c);
    view.update(c, |a, c| {
        a.close_overlay(c);
        a.closing_overlay = None;
        a.body_input.update(c, |i, c| {
            i.focus(w, c);
            let end = i.value().len();
            i.set_selected_range(end..end, c);
            i.insert("\n/表格".to_string(), w, c);
        });
    });
    w.draw(c).clear(c);
}

fn check_slash(view: &Entity<MyNoteApp>, w: &mut Window, c: &mut App) {
    w.draw(c).clear(c);
    view.update(c, |a, c| {
        let popup = a.slash_popup(w, c).is_some();
        let input = a.body_input.read(c);
        assert!(input.value().ends_with("/表格"));
        assert!(input.focus_handle(c).is_focused(w));
        assert!(
            popup,
            "pos={} len={} bounds={:?} geometry={}",
            input.cursor(),
            input.value().len(),
            input.range_to_bounds(&(input.cursor()..input.cursor())),
            input.prepaint_caret_geometry().is_some()
        );
        a.run_slash(0, w, c);
        assert!(a.body_input.read(c).value().contains("| 列一 | 列二 |"));
        a.flush_save_sync(c);
    });
    w.draw(c).clear(c);
}
