//! The UI may call an existing default directory by its new name. Only paths
//! typed into folder dialogs need reverse mapping. Persisted paths stay intact.
use super::{FolderInfo, MyNoteApp};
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

impl MyNoteApp {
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
