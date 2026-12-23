//! The UI may call an existing default directory by its new name. Only paths
//! typed into folder dialogs need reverse mapping. Persisted paths stay intact.
use super::{Context, FolderInfo, MyNoteApp};
use mynote_core::vault::{DEFAULT_FOLDER, LEGACY_DEFAULT_FOLDER, normalize_folder};

#[derive(Clone, Copy, Default)]
pub(super) struct FolderNames {
    legacy: bool,
}

impl FolderNames {
    pub(super) fn new(root: &str) -> Self {
        Self {
            legacy: root == LEGACY_DEFAULT_FOLDER,
        }
    }

    pub(super) fn root(self) -> &'static str {
        if self.legacy {
            LEGACY_DEFAULT_FOLDER
        } else {
            DEFAULT_FOLDER
        }
    }
    fn swap(path: &str, from: &str, to: &str) -> String {
        match path.strip_prefix(from) {
            Some(suffix) if suffix.is_empty() || suffix.starts_with('/') => format!("{to}{suffix}"),
            _ => path.to_owned(),
        }
    }
    pub(super) fn label(self, path: &str) -> String {
        if self.legacy {
            Self::swap(path, LEGACY_DEFAULT_FOLDER, DEFAULT_FOLDER)
        } else {
            path.to_owned()
        }
    }
    pub(super) fn resolve(self, input: &str) -> String {
        let path = normalize_folder(input);
        if self.legacy {
            Self::swap(&path, DEFAULT_FOLDER, LEGACY_DEFAULT_FOLDER)
        } else {
            path
        }
    }
    fn prepare(folders: &mut [FolderInfo]) -> Self {
        if !folders.iter().any(|f| f.path == DEFAULT_FOLDER)
            && let Some(old) = folders.iter_mut().find(|f| f.path == LEGACY_DEFAULT_FOLDER)
        {
            old.name = DEFAULT_FOLDER.into();
            return Self::new(LEGACY_DEFAULT_FOLDER);
        }
        Self::default()
    }
}

fn remap_path(path: String, old: &str, new: Option<&str>) -> Option<String> {
    if let Some(rest) = path.strip_prefix(old)
        && (rest.is_empty() || rest.starts_with('/'))
    {
        return new.map(|target| format!("{target}{rest}"));
    }
    Some(path)
}

impl MyNoteApp {
    pub(super) fn remap_folder_settings(
        &mut self,
        old: &str,
        new: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let remap = |s| remap_path(s, old, new);
        let order = self
            .config
            .folder_order
            .iter()
            .cloned()
            .filter_map(remap)
            .collect();
        self.save_folder_order(order, cx);
        self.folder_tree.collapsed = self
            .folder_tree
            .collapsed
            .drain()
            .filter_map(remap)
            .collect();
        self.workspace.list_sorts = self
            .workspace
            .list_sorts
            .drain()
            .filter_map(|(view, sort)| {
                let key = if let Some(path) = view.strip_prefix("f:") {
                    format!("f:{}", remap(path.to_owned())?)
                } else {
                    view
                };
                Some((key, sort))
            })
            .collect();
        self.tab_ui.last_sync = None;
    }

    pub(super) fn set_folders(&mut self, mut folders: Vec<FolderInfo>) {
        self.folder_names = FolderNames::prepare(&mut folders);
        self.folders = folders;
    }
    pub(super) fn search_note(&self, n: &mynote_core::NoteSummary, q: &str) -> bool {
        self.search.matches(&n.id, q)
            || (self.folder_names.legacy
                && n.folder.starts_with(LEGACY_DEFAULT_FOLDER)
                && self
                    .folder_names
                    .label(&n.folder)
                    .to_lowercase()
                    .contains(q))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_preferences_follow_the_subtree_only() {
        assert_eq!(
            remap_path("每日/12".into(), "每日", Some("日志")).as_deref(),
            Some("日志/12")
        );
        assert_eq!(remap_path("每日".into(), "每日", None), None);
        assert_eq!(remap_path("每日/12".into(), "每日", None), None);
        assert_eq!(
            remap_path("每日计划".into(), "每日", None).as_deref(),
            Some("每日计划")
        );
    }
    fn folder(name: &str) -> FolderInfo {
        FolderInfo {
            path: name.into(),
            name: name.into(),
            parent: None,
            depth: 0,
            note_count: 1,
        }
    }
    #[test]
    fn old_root_round_trips_and_never_hides_a_conflict() {
        let mut folders = vec![folder("收件箱")];
        let names = FolderNames::prepare(&mut folders);
        assert_eq!(folders[0].name, "默认文件夹");
        assert_eq!(folders[0].path, "收件箱");
        for path in ["收件箱", "收件箱/子目录", "工作/收件箱", "收件箱备份"] {
            assert_eq!(names.resolve(&names.label(path)), path);
        }
        assert_eq!(names.label("收件箱/子目录"), "默认文件夹/子目录");
        assert_eq!(names.label("工作/收件箱"), "工作/收件箱");
        let mut both = [folder("收件箱"), folder("默认文件夹")];
        let names = FolderNames::prepare(&mut both);
        assert_ne!(both[0].name, both[1].name);
        assert_eq!(names.label("收件箱"), "收件箱");
        assert_eq!(names.resolve("默认文件夹"), "默认文件夹");
    }
}
