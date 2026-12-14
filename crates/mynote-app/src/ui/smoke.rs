use super::*;
use gpui::{Bounds, WindowBounds, WindowOptions, size};
use gpui_component::Root;
use std::sync::atomic::AtomicUsize;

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
                            for _ in 0..120 {
                                if cx.update(|cx| {
                                    cx.update_window(handle.into(), |_, window, cx| {
                                        if window.viewport_size().width < px(1000.) {
                                            return false;
                                        }
                                        window.draw(cx).clear(cx);
                                        let app = view.read(cx);
                                        assert_eq!(app.notes.len(), 10_000);
                                        assert_eq!(app.active_note.as_ref().unwrap().id, ids[0]);
                                        println!(
                                            "first_frame_us={}",
                                            started.elapsed().as_micros()
                                        );
                                        true
                                    })
                                    .unwrap()
                                }) {
                                    if first_frame_only {
                                        reached.store(2010, Ordering::Release);
                                        cx.update(|cx| cx.quit());
                                        return;
                                    }
                                    break;
                                }
                                cx.background_executor()
                                    .timer(Duration::from_millis(5))
                                    .await;
                            }
                        }
                        assert!(!first_frame_only, "timed out waiting for window geometry");
                        for _ in 0..1200 {
                            if cx.update(|cx| {
                                view.read(cx).catalog_job.is_none()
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
                                    app.restore_workspace(window, cx);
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
                            let initial = cx.update(|cx| {
                                cx.update_window(handle.into(), |_, window, cx| {
                                    view.update(cx, |app, cx| {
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
                                        view.update(cx, |app, cx| {
                                            app.advance_typewriter(window, cx)
                                        });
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
                                            view.update(cx, |app, cx| {
                                                app.advance_typewriter(window, cx)
                                            });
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
                                })
                                .unwrap();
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
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    assert_eq!(
        phase.load(Ordering::Acquire),
        if stress { 2010 } else { 50 }
    );
    Ok(())
}
