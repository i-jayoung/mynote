use super::*;
use std::{io::Read, path::PathBuf};
pub(super) const MAX: usize = 32 * 1024 * 1024;
pub(super) const SIZE_ERROR: &str = "本次添加的附件总大小不能超过 32 MB";

pub(super) fn read_files(
    paths: Vec<PathBuf>,
    mut remaining: usize,
) -> Result<Vec<Attachment>, &'static str> {
    let mut files = vec![];
    for path in paths {
        if !path.is_file() {
            return Err("请选择文件，不支持文件夹或不可用的路径");
        }
        let name = path
            .file_name()
            .ok_or("文件名不可用")?
            .to_string_lossy()
            .to_string();
        let mut data = vec![];
        std::fs::File::open(&path)
            .map_err(|_| "无法打开文件，请检查权限")?
            .take(remaining as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| "读取文件失败")?;
        remaining = remaining.checked_sub(data.len()).ok_or(SIZE_ERROR)?;
        let image = super::assets::image_format(&name).is_some();
        files.push(Attachment {
            name,
            data: Arc::new(data),
            image,
        });
    }
    Ok(files)
}

#[derive(Clone)]
pub(super) struct Attachment {
    pub name: String,
    pub data: Arc<Vec<u8>>,
    pub image: bool,
}

pub(super) fn with_links(
    files: &[Attachment],
    text: &str,
    v: &mynote_core::Vault,
) -> Result<String, &'static str> {
    v.append_asset_links(text, &asset_inputs(files))
        .map_err(|_| "附件保存失败，内容已保留")
}

pub(super) fn asset_inputs(files: &[Attachment]) -> Vec<(&str, &[u8], bool)> {
    files
        .iter()
        .map(|f| (f.name.as_str(), f.data.as_slice(), f.image))
        .collect()
}

// Length prefix, assets/<hash>[-31].<ext> and encryption overhead.
fn validate_cloud_size(len: usize) -> Result<(), &'static str> {
    if len > MAX - (2 + 7 + 64 + 3 + 1 + 16 + 40) {
        return Err("单个附件加密后可能超过云端 32 MiB 限制，请缩小文件后重试");
    }
    Ok(())
}

impl MyNoteApp {
    pub(super) fn validate_attachments(&self, files: &[Attachment]) -> Result<(), &'static str> {
        if self.config.local_path.is_some()
            || self.config.linked.contains_key(&self.config.vault_path)
        {
            for f in files {
                validate_cloud_size(f.data.len())?;
            }
        }
        Ok(())
    }
}

pub(super) fn clipboard_files(item: &ClipboardItem) -> (Vec<PathBuf>, Option<gpui::Image>) {
    let mut paths = Vec::new();
    let mut image = None;
    for entry in item.entries() {
        match entry {
            gpui::ClipboardEntry::ExternalPaths(p) => paths.extend_from_slice(p.paths()),
            gpui::ClipboardEntry::Image(img) if image.is_none() => image = Some(img.clone()),
            _ => {}
        }
    }
    (paths, image)
}

pub(super) fn paste_handler(
    owner: gpui::WeakEntity<MyNoteApp>,
    seq: usize,
    side: bool,
    input: Entity<TextareaState>,
) -> impl Fn(&ClipboardItem, &mut Window, &mut App) -> bool {
    move |item, w, c| {
        let (paths, image) = clipboard_files(item);
        if paths.is_empty() && image.is_none() {
            return false;
        }
        let owner = owner.clone();
        let input = input.clone();
        w.defer(c, move |w, c| {
            let _ = owner.update(c, |a, c| {
                if seq != a.note_switch_seq
                    || !a.accepts_attachments(c)
                    || a.attachment_target(side)
                        .is_none_or(|(_, body)| *body != input)
                {
                    return;
                }
                if !paths.is_empty() {
                    a.attach_files(Some(paths), side, w, c);
                } else if let Some(img) = image {
                    if img.bytes().len() > MAX {
                        a.show_toast(SIZE_ERROR, false, c);
                        return;
                    }
                    a.insert_attachments(
                        &[Attachment {
                            name: format!("图片.{}", img.format().extension()),
                            data: Arc::new(img.bytes().to_vec()),
                            image: true,
                        }],
                        side,
                        w,
                        c,
                    );
                }
            });
        });
        true
    }
}

pub(super) async fn choose_files() -> Vec<PathBuf> {
    rfd::AsyncFileDialog::new()
        .pick_files()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|file| file.path().to_owned())
        .collect()
}

impl MyNoteApp {
    fn accepts_attachments(&self, c: &App) -> bool {
        !app_lock::locked(c)
            && !self.guard.locked
            && !self.guard.exclusive()
            && self.guard.quitting.is_none()
            && !self.backup.blocked()
            && !self.is_trash_view()
            && self.active_note.is_some()
    }

    fn attachment_target(&self, side: bool) -> Option<(&Note, &Entity<TextareaState>)> {
        if side {
            self.asset_side()
        } else {
            Some((self.active_note.as_ref()?, &self.body_input))
        }
    }

    pub(super) fn attach_files(
        &mut self,
        paths: Option<Vec<PathBuf>>,
        side: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        if !self.accepts_attachments(c) {
            return;
        }
        let Some((note, input)) = self.attachment_target(side) else {
            return;
        };
        if note.encrypted {
            self.show_toast("单篇加密不保护独立附件，无法添加附件", false, c);
            return;
        }
        let id = note.id.clone();
        let input = input.clone();
        let session = self.session.clone();
        let seq = self.note_switch_seq;
        c.spawn_in(w, async move |weak, c| {
            let paths = match paths {
                Some(paths) => paths,
                None => choose_files().await,
            };
            if paths.is_empty() {
                return;
            }
            let files = c
                .background_executor()
                .spawn(async move { read_files(paths, MAX) })
                .await;
            let _ = weak.update_in(c, |a, w, c| {
                if !Arc::ptr_eq(&a.session, &session) || !a.accepts_attachments(c) {
                    return;
                }
                if a.note_switch_seq != seq
                    || a.attachment_target(side)
                        .is_none_or(|(n, body)| n.id != id || n.encrypted || *body != input)
                {
                    a.show_toast("笔记已切换或加密，已取消添加附件", false, c);
                    return;
                }
                match files {
                    Ok(files) => a.insert_attachments(&files, side, w, c),
                    Err(error) => a.show_toast(error, false, c),
                }
            });
        })
        .detach();
    }

    pub(super) fn insert_attachments(
        &mut self,
        files: &[Attachment],
        side: bool,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        if files.is_empty() || !self.accepts_attachments(c) {
            return;
        }
        let Some((note, input)) = self.attachment_target(side) else {
            return;
        };
        let input = input.clone();
        if note.encrypted {
            self.show_toast("单篇加密不保护独立附件，无法添加附件", false, c);
            return;
        }
        if let Err(error) = self.validate_attachments(files) {
            self.show_toast(error, false, c);
            return;
        }
        let links = {
            let vault = self.backend.vault.read().unwrap();
            if vault.locked() || vault.root() != self.config.vault_path {
                return;
            }
            match vault.get_note(&note.id) {
                Ok(disk) if disk.id == note.id && !disk.encrypted => {
                    self.backend.mark_internal_write();
                    with_links(files, "", &vault)
                }
                _ => Err("原笔记已更改，已取消添加附件"),
            }
        };
        let markdown = match links {
            Ok(markdown) => markdown,
            Err(error) => return self.show_toast(error, false, c),
        };
        if !side && self.mode != EditorMode::Preview {
            self.ensure_body_input_synced(w, c);
        }
        let before = if !side && self.mode == EditorMode::Preview {
            self.active_note.as_ref().unwrap().body.clone()
        } else {
            input.read(c).value().to_string()
        };
        if side {
            input.update(c, |body, c| {
                body.insert(&markdown, w, c);
                body.focus(w, c);
            });
        } else {
            self.insert_markdown_snippet(&markdown, w, c);
        }
        self.offer_editor_undo(side, before, "已插入附件", "撤销插入", c);
    }

    // Undo the Markdown edit only. Another note may already refer to the asset.
    pub(super) fn offer_editor_undo(
        &mut self,
        side: bool,
        before: String,
        message: &str,
        label: &'static str,
        c: &mut Context<Self>,
    ) {
        let Some((note, input)) = self.attachment_target(side) else {
            return;
        };
        if note.encrypted {
            self.show_toast(message, false, c);
            return;
        }
        let id = note.id.clone();
        let editor = input.entity_id();
        let expected = compute_content_hash(&id, &input.read(c).value());
        if expected == compute_content_hash(&id, &before) {
            return;
        }
        self.offer_undo(message, label, c, move |a, w, c| {
            let Some((note, input)) = a.attachment_target(side) else {
                return a.undo_changed(c);
            };
            if a.is_trash_view()
                || note.encrypted
                || note.id != id
                || input.entity_id() != editor
                || compute_content_hash(&id, &input.read(c).value()) != expected
            {
                return a.undo_changed(c);
            }
            input.clone().update(c, |body, c| {
                body.set_selected_range(0..body.text().len(), c);
                body.replace(before, w, c);
                body.focus(w, c);
            });
            if !side {
                a.on_editor_keystroke(false, true, c);
            }
            a.show_toast("已撤销编辑", false, c);
        });
    }
}
#[cfg(all(test, windows))]
pub(super) fn check_insert(
    a: &mut MyNoteApp,
    id: &str,
    w: &mut Window,
    c: &mut Context<MyNoteApp>,
) {
    a.end_split(false, w, c);
    a.open_from_list(id.to_owned(), true, w, c);
    let tmp = tempfile::tempdir().unwrap();
    let pdf = tmp.path().join("报价.pdf");
    let png = tmp.path().join("照片.png");
    std::fs::write(&pdf, b"sample file").unwrap();
    std::fs::write(&png, crate::logo_png()).unwrap();
    let md = tmp.path().join("README.md");
    std::fs::write(&md, "预览内容").unwrap();
    let files = read_files(vec![pdf, png, md], MAX).unwrap();
    a.backend
        .vault
        .read()
        .unwrap()
        .save_asset("unused.txt", b"unlinked")
        .unwrap();
    a.insert_attachments(&files, false, w, c);
    a.insert_markdown_snippet("\n\n[失效文件.txt](assets/missing.txt)", w, c);
    a.flush_save_sync(c);
    let saved = a.backend.vault.read().unwrap().get_note(id).unwrap();
    assert!(
        saved.body.contains("[报价.pdf](assets/") && saved.body.contains("![照片.png](assets/")
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cloud_size_accounts_for_the_envelope() {
        assert!(validate_cloud_size(MAX).is_err());
        assert!(validate_cloud_size(MAX - 133).is_ok());
        assert!(validate_cloud_size(MAX - 132).is_err());
    }
    #[test]
    fn file_selection_is_bounded_and_preserves_names() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("客户清单.xlsx");
        std::fs::write(&file, b"test").unwrap();
        assert!(read_files(vec![file.clone()], 3).is_err());
        let files = read_files(vec![file], 4).unwrap();
        assert_eq!(files[0].name, "客户清单.xlsx");
        assert!(!files[0].image);
        assert_eq!(&*files[0].data, b"test");
    }
}
