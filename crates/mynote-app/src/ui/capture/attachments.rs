use super::super::attachments::{MAX, SIZE_ERROR, choose_files, clipboard_files, read_files};
use super::*;
use std::path::PathBuf;

impl Capture {
    pub(super) fn paste(
        owner: &gpui::WeakEntity<Self>,
        item: &ClipboardItem,
        w: &mut Window,
        c: &mut App,
    ) -> bool {
        let (paths, image) = clipboard_files(item);
        if paths.is_empty() && image.is_none() {
            return false;
        }
        let owner = owner.clone();
        w.defer(c, move |w, c| {
            let _ = owner.update(c, |v, c| {
                if !v.live(w, c) || v.saved.is_some() {
                    return;
                }
                if !paths.is_empty() {
                    v.import(Some(paths), w, c);
                } else if let Some(img) = image {
                    if v.importing {
                        v.error = Some("请等待附件读取完成");
                    } else if img.bytes().len() > v.remaining() {
                        v.error = Some(SIZE_ERROR);
                    } else {
                        let mut plan = v.plan.borrow_mut();
                        let name =
                            format!("截图-{}.{}", plan.files.len() + 1, img.format().extension());
                        plan.files.push(Attachment {
                            name,
                            data: Arc::new(img.bytes().to_vec()),
                            image: true,
                        });
                        v.error = None;
                    }
                    c.notify();
                }
            });
        });
        true
    }

    fn remaining(&self) -> usize {
        MAX.saturating_sub(self.plan.borrow().files.iter().map(|f| f.data.len()).sum())
    }

    pub(super) fn import(
        &mut self,
        paths: Option<Vec<PathBuf>>,
        w: &mut Window,
        c: &mut Context<Self>,
    ) {
        if self.importing || self.saved.is_some() || !self.live(w, c) {
            return;
        }
        let budget = self.remaining();
        self.importing = true;
        self.error = None;
        self.close_picker(w, c);
        c.notify();
        c.spawn_in(w, async move |weak, c| {
            let paths = match paths {
                Some(paths) => paths,
                None => choose_files().await,
            };
            let result = c
                .background_executor()
                .spawn(async move { read_files(paths, budget) })
                .await;
            let _ = weak.update_in(c, |v, w, c| {
                v.importing = false;
                if !v.live(w, c) {
                    return;
                }
                match result {
                    Ok(files) => {
                        v.plan.borrow_mut().files.extend(files);
                    }
                    Err(msg) => v.error = Some(msg),
                }
                v.input.update(c, |i, c| i.focus(w, c));
                c.notify();
            });
        })
        .detach();
    }
}
