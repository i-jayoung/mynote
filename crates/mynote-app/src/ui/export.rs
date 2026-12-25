//! A single-note export is a local copy. Never use a note's on-disk
//! representation (front matter, encryption envelope, or stale autosave).
mod document;
mod html;
mod pdf;
mod word;

use super::helpers::Pressable as _;
use super::*;
use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, StatefulInteractiveElement, point};
use gpui_component::{Icon, Sizable as _};
use gpui_kit_assets::IconName as I;
use std::{
    io::Write,
    path::{Path, PathBuf},
};

pub(super) const WIDTH: f32 = 190.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Word,
    Pdf,
    Text,
    Html,
    Markdown,
}
impl Format {
    fn info(self) -> (&'static str, &'static str, I) {
        match self {
            Self::Word => ("Word 文档 (.docx)", "docx", I::FileText),
            Self::Pdf => ("PDF 文档 (.pdf)", "pdf", I::FileType),
            Self::Text => ("纯文本 (.txt)", "txt", I::File),
            Self::Html => ("HTML 网页 (.html)", "html", I::FileCode),
            Self::Markdown => ("Markdown (.md)", "md", I::FileCode),
        }
    }
}

impl MyNoteApp {
    pub(super) fn export_button(
        &self,
        side: bool,
        locked: bool,
        c: &mut Context<Self>,
    ) -> AnyElement {
        let active = matches!(self.context_menu.as_ref().map(|m|&m.kind),Some(ContextMenuKind::Export{side:s,..}) if *s==side);
        div()
            .id("btn-export")
            .track_scroll(&self.export_anchors[side as usize])
            .size(px(if self.split_visible() { 27. } else { 30. }))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .text_color(t::fg3())
            .when(active, |s| s.bg(t::amber_bg()).text_color(t::amber()))
            .when(locked, |s| s.opacity(0.45))
            .when(!locked, |s| {
                s.pressable()
                    .hover(|h| h.bg(t::bg3()).text_color(t::amber()))
                    .active(|a| a.bg(t::bg4()))
                    .on_click(c.listener(move |a, _, _, c| {
                        c.stop_propagation();
                        let Some(note) = a.export_note(side, c) else {
                            return;
                        };
                        let note_id = note.id.clone();
                        let b = a.export_anchors[side as usize].bounds();
                        a.open_context_menu(
                            ContextMenuKind::Export { note_id, side },
                            point(
                                b.origin.x + b.size.width - px(WIDTH),
                                b.origin.y + b.size.height + px(5.),
                            ),
                            c,
                        );
                    }))
            })
            .tooltip(move |_, cx| {
                cx.new(|_| {
                    super::tab_view::TabBadge(
                        0,
                        if locked {
                            "解锁后可导出"
                        } else {
                            "导出笔记"
                        }
                        .into(),
                    )
                })
                .into()
            })
            .child(Icon::new(I::Download).xsmall())
            .into_any_element()
    }

    pub(super) fn export_rows(
        &self,
        id: &str,
        side: bool,
        c: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        [
            Format::Word,
            Format::Pdf,
            Format::Html,
            Format::Text,
            Format::Markdown,
        ]
        .into_iter()
        .map(|format| {
            let (label, _, icon) = format.info();
            let id = id.to_owned();
            super::cascade::item(label, icon, false)
                .on_click(c.listener(move |a, _, _, c| {
                    a.close_context_menu(c);
                    a.start_export(id.clone(), side, format, c);
                }))
                .into_any_element()
        })
        .collect()
    }

    fn export_note(&self, side: bool, c: &App) -> Option<&Note> {
        if self.guard.locked
            || self.guard.exclusive()
            || self.guard.quitting.is_some()
            || app_lock::locked(c)
            || self.is_trash_view()
            || self.backup.blocked()
        {
            return None;
        }
        let n = if side {
            self.asset_side()?.0
        } else {
            self.active_note.as_ref()?
        };
        (!n.encrypted || self.backend.is_note_unlocked(&n.id)).then_some(n)
    }

    pub(super) fn export_content(&self, side: bool, c: &App) -> Option<(String, String)> {
        let n = self.export_note(side, c)?;
        if side {
            return self.export_side(c);
        }
        Some((
            if self.dirty_title {
                self.title_input.read(c).value().to_string()
            } else {
                n.title.clone()
            },
            if self.dirty_body {
                self.body_input.read(c).value().to_string()
            } else {
                n.body.clone()
            },
        ))
    }

    fn start_export(&mut self, id: String, side: bool, format: Format, c: &mut Context<Self>) {
        let Some(note) = self.export_note(side, c).filter(|n| n.id == id) else {
            return;
        };
        let encrypted = note.encrypted;
        let title = if side {
            self.export_side_title(c).unwrap_or_default()
        } else if self.dirty_title {
            self.title_input.read(c).value().to_string()
        } else {
            note.title.clone()
        };
        let lock_seq = self.app_lock.lock_seq;
        let (label, ext, _) = format.info();
        let name = format!("{}.{ext}", mynote_core::vault::sanitize_filename(&title));
        let session = self.session.clone();
        let root = self.config.vault_path.clone();
        let mut roots: Vec<_> = self.config.linked.keys().cloned().collect();
        // Include inactive libraries and signed-out caches.
        roots.extend(self.config.profiles.keys().cloned());
        roots.extend(self.config.replicas.keys().cloned());
        roots.push(mynote_core::config_file_path().with_file_name("account-cache"));
        roots.push(root.clone());
        roots.extend(self.config.local_path.clone());
        let backend = self.backend.clone();
        let valid = move |a: &Self, c: &App| {
            lock_seq == a.app_lock.lock_seq
                && Arc::ptr_eq(&session, &a.session)
                && a.config.vault_path == root
                && a.export_note(side, c)
                    .is_some_and(|n| n.id == id && n.encrypted == encrypted)
        };
        let vault_root = self.config.vault_path.clone();
        c.spawn(async move |weak, c| {
            if encrypted
                && rfd::AsyncMessageDialog::new()
                    .set_title("导出加密笔记")
                    .set_description(
                        "导出文件不含密码保护，任何能访问该文件的人都可阅读。确定继续吗？",
                    )
                    .set_level(rfd::MessageLevel::Warning)
                    .set_buttons(rfd::MessageButtons::YesNo)
                    .show()
                    .await
                    != rfd::MessageDialogResult::Yes
            {
                return;
            }
            if !weak.update(c, |a, c| valid(a, c)).unwrap_or(false) {
                return;
            }
            let Some(file) = rfd::AsyncFileDialog::new()
                .set_title("导出笔记")
                .add_filter(label, &[ext])
                .set_file_name(name)
                .save_file()
                .await
            else {
                return;
            };
            let Ok(Some((title, body))) = weak.update(c, |a, c| {
                if !valid(a, c) {
                    return None;
                }
                a.show_toast("正在导出笔记…", false, c);
                a.export_content(side, c)
            }) else {
                return;
            };
            let path = file.path().to_owned();
            let result = c
                .background_executor()
                .spawn(async move {
                    let (target, append_ext) = destination(path, ext, &roots)?;
                    let doc = document::render(format, &title, &body, |path| {
                        let vault = backend.vault.read().ok()?;
                        if encrypted || vault.locked() || vault.root() != vault_root {
                            return None;
                        }
                        vault.preview_asset(path).ok()
                    })?;
                    Ok::<_, anyhow::Error>((target, append_ext, doc))
                })
                .await;
            let (target, no_replace, doc) = match result {
                Ok(data) => data,
                Err(e) => {
                    let _ = weak.update(c, |a, c| {
                        if valid(a, c) {
                            a.show_toast(format!("导出失败 · {e}"), false, c);
                        }
                    });
                    return;
                }
            };
            if !weak.update(c, |a, c| valid(a, c)).unwrap_or(false) {
                return;
            }
            let missed = doc.missing;
            let staged = c
                .background_executor()
                .spawn(async move {
                    let tmp = stage(&target, &doc.bytes)?;
                    Ok::<_, std::io::Error>((tmp, target))
                })
                .await;
            let _ = weak.update(c, |a, c| {
                // A session change or lock drops the staged copy instead of publishing it.
                if !valid(a, c) {
                    return;
                }
                let saved = staged.and_then(|(tmp, target)| commit(tmp, &target, no_replace));
                let msg = match saved {
                    Err(_) => "保存失败，请检查文件是否被占用或选择其他位置".to_string(),
                    Ok(()) if missed > 0 => {
                        format!("已导出，{missed} 张图片未嵌入，已保留文字引用")
                    }
                    Ok(()) => format!("已导出为 {label}"),
                };
                a.show_toast(msg, false, c);
            });
        })
        .detach();
    }
}

fn destination(mut path: PathBuf, ext: &str, roots: &[PathBuf]) -> anyhow::Result<(PathBuf, bool)> {
    let append = path.extension().is_none();
    if append {
        path.set_extension(ext);
    }
    anyhow::ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case(ext)),
        "请使用 .{ext} 扩展名"
    );
    let dir = path
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .ok_or_else(|| anyhow::anyhow!("无法访问保存目录"))?;
    anyhow::ensure!(
        !roots
            .iter()
            .filter_map(|p| p.canonicalize().ok())
            .any(|r| dir.starts_with(r)),
        "请保存到笔记库以外的目录"
    );
    // Publish through the same resolved directory that was checked above.
    let path = dir.join(
        path.file_name()
            .ok_or_else(|| anyhow::anyhow!("文件名无效"))?,
    );
    anyhow::ensure!(!append || !path.exists(), "同名文件已存在，请更换文件名");
    let no_replace = append || !path.exists();
    Ok((path, no_replace))
}

fn stage(path: &Path, bytes: &[u8]) -> std::io::Result<tempfile::NamedTempFile> {
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

fn commit(tmp: tempfile::NamedTempFile, path: &Path, no_replace: bool) -> std::io::Result<()> {
    if no_replace {
        tmp.persist_noclobber(path)?;
    } else {
        tmp.persist(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read};

    fn save(path: &Path, bytes: &[u8], no_replace: bool) -> std::io::Result<()> {
        commit(stage(path, bytes)?, path, no_replace)
    }

    #[test]
    fn markdown_guide_exports_as_a_standalone_page() {
        let md = include_str!("../../../../docs/Markdown-Example.md");
        let doc =
            document::render(Format::Html, "MyNote · Markdown 示例", md, |_| panic!()).unwrap();
        if let Some(dir) = std::env::var_os("MYNOTE_EXPORT_FIXTURES") {
            save(
                &PathBuf::from(dir).join("Markdown-Example.html"),
                &doc.bytes,
                true,
            )
            .unwrap();
        }
        let s = std::str::from_utf8(&doc.bytes).unwrap();
        assert_eq!(s.matches("data:image/png;base64,").count(), 5);
        for part in [
            "<h2 id=\"图表\">",
            "<blockquote class=\"TIP\">",
            "<details open>",
            "<math ",
            "<table>",
            "<progress ",
            "<pre><code>",
        ] {
            assert!(s.contains(part), "{part}");
        }
    }
    #[test]
    fn charts_are_embedded_in_offline_formats() {
        let md = "~~~mermaid\nflowchart TD\n A-->B\n~~~\n\n~~~chart\ntype: line\nseries: [{data: [2,3,1]}]\n~~~";
        for format in [Format::Html, Format::Pdf, Format::Word] {
            let doc = document::render(format, "图表", md, |_| panic!()).unwrap();
            assert_eq!(doc.missing, 0);
            match format {
                Format::Html => assert_eq!(
                    std::str::from_utf8(&doc.bytes)
                        .unwrap()
                        .matches("data:image/png;base64,")
                        .count(),
                    2
                ),
                Format::Word => assert!(doc.bytes.windows(4).any(|s| s == b".png")),
                Format::Pdf => assert!(doc.bytes.windows(6).any(|s| s == b"/Image")),
                _ => unreachable!(),
            }
            if let Some(dir) = std::env::var_os("MYNOTE_EXPORT_FIXTURES") {
                save(
                    &PathBuf::from(dir).join(format!("charts.{}", format.info().1)),
                    &doc.bytes,
                    true,
                )
                .unwrap();
            }
        }
    }
    #[test]
    fn exports_are_real_documents_with_unicode_and_local_images() {
        let title = "出差计划 & <会议>";
        let body = format!(
            "## 行程\n\n**客户**与报价 < 5 & 6\n\n- [x] 已预订\n- [ ] 带资料\n\n![示例](assets/local.png)\n\n> 注意时间\n\n~~~rs\nlet a = 2;\n~~~\n\n{}结束标记",
            "中文段落，Export document text 1234567890。\n".repeat(108)
        );
        let dir = tempfile::tempdir().unwrap();
        let target = std::env::var_os("MYNOTE_EXPORT_FIXTURES")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.path().into());
        for f in [
            Format::Html,
            Format::Markdown,
            Format::Text,
            Format::Word,
            Format::Pdf,
        ] {
            let output = document::render(f, title, &body, |path| {
                assert_eq!(path, "assets/local.png");
                Some(crate::icon_art::render_logo_png(64))
            })
            .unwrap();
            assert_eq!(output.missing, 0);
            let bytes = output.bytes;
            save(&target.join(format!("sample.{}", f.info().1)), &bytes, true).unwrap();
            match f {
                Format::Html => {
                    let s = std::str::from_utf8(&bytes).unwrap();
                    assert!(
                        s.starts_with("<!doctype html>")
                            && s.contains("出差计划 &amp; &lt;会议&gt;")
                            && s.contains("data:image/png;base64,")
                            && s.contains("结束标记")
                    );
                }
                Format::Text => {
                    let s = String::from_utf8(bytes).unwrap();
                    assert!(
                        s.contains("[x] 已预订") && !s.contains("**") && s.contains("结束标记")
                    );
                }
                Format::Markdown => assert!(bytes.ends_with(body.as_bytes())),
                Format::Word => {
                    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
                    let mut xml = String::new();
                    z.by_name("word/document.xml")
                        .unwrap()
                        .read_to_string(&mut xml)
                        .unwrap();
                    assert!(
                        xml.contains("&amp; &lt;会议&gt;")
                            && xml.contains("结束标记")
                            && xml.contains("<w:b/>")
                    );
                    assert!(z.by_name("word/media/image0.png").is_ok());
                }
                Format::Pdf => assert!(
                    bytes.starts_with(b"%PDF-") && bytes.windows(10).any(|w| w == b"/ToUnicode")
                ),
            }
        }
    }

    #[test]
    fn export_preserves_indented_code_currency_and_footnotes() {
        let body = "    # 标题\n    必须保留\n\nPrices $5 and $10.[^a]\n\n[^a]: 说明";
        let txt = document::render(Format::Text, "标题", body, |_| panic!()).unwrap();
        let txt = String::from_utf8(txt.bytes).unwrap();
        assert!(
            txt.contains("必须保留") && txt.contains("$5 and $10") && txt.contains("[a] 说明"),
            "{txt}"
        );
        let html = document::render(Format::Html, "标题", body, |_| panic!()).unwrap();
        let html = String::from_utf8(html.bytes).unwrap();
        assert!(
            html.contains("<h1>标题</h1>")
                && html.contains("必须保留")
                && html.contains("$5 and $10")
        );
        let txt =
            document::render(Format::Text, "标题", "\n  # 标题\n\n引言", |_| panic!()).unwrap();
        assert_eq!(String::from_utf8(txt.bytes).unwrap(), "标题\n\n引言");
    }

    #[test]
    fn export_protects_multiple_roots_and_nested_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let roots = ["local", "account-cache", "previous"].map(|name| tmp.path().join(name));
        for root in &roots {
            std::fs::create_dir_all(root.join("a/b")).unwrap();
        }
        for root in &roots {
            assert!(destination(root.join("a/b/secret.html"), "html", &roots).is_err());
        }
        assert!(destination(tmp.path().join("copy.html"), "html", &roots).is_ok());
        #[cfg(unix)]
        {
            let link = tmp.path().join("alias");
            std::os::unix::fs::symlink(&roots[0], &link).unwrap();
            assert!(destination(link.join("note.txt"), "txt", &roots).is_err());
        }
    }

    #[test]
    fn export_does_not_read_external_images_or_overwrite_vault_files() {
        let doc = document::render(
            Format::Word,
            "笔记",
            "![a](https://example.org/a.png) ![b](assets/../secret.png) ![c](file:///x.png)",
            |_| panic!("outside local vault"),
        )
        .unwrap();
        assert_eq!(doc.missing, 3);
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("vault");
        std::fs::create_dir(&root).unwrap();
        assert!(destination(root.join("source.md"), "md", &[root]).is_err());
        assert!(destination(dir.path().join("a.exe"), "txt", &[]).is_err());
        let (target, auto) = destination(dir.path().join("note"), "txt", &[]).unwrap();
        assert!(auto);
        save(&target, b"old", auto).unwrap();
        assert!(save(&target, b"new", auto).is_err());
        assert_eq!(std::fs::read(target).unwrap(), b"old");
    }
}
