//! UI state types for MyNoteApp.

use gpui::{Pixels, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorMode {
    Edit,
    Split,
    Preview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveOverlay {
    None,
    Palette,
    QuickCapture,
    FolderDialog { mode: FolderDialogMode },
    TagDialog { mode: TagDialogMode },
    CryptoDialog { mode: CryptoDialogMode },
    ConfirmDelete(DeleteTarget),
    ConfirmClose,
    ConfirmBackup,
    BackupExitFailed,
    Settings(SettingsTab),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutField {
    QuickCapture,
    ToggleWindow,
    NewNote,
    OpenPalette,
    CycleMode,
    ToggleFocus,
    OpenSettings,
    SaveNow,
    EncryptNote,
    NextNote,
    PrevNote,
}

impl ShortcutField {
    pub fn label(&self) -> &'static str {
        match self {
            Self::QuickCapture => "快速记录",
            Self::ToggleWindow => "显示 / 唤醒主窗口",
            Self::NewNote => "新建笔记",
            Self::OpenPalette => "命令面板与全局搜索",
            Self::CycleMode => "切换编辑 / 分栏 / 预览",
            Self::ToggleFocus => "专注模式",
            Self::OpenSettings => "打开设置",
            Self::SaveNow => "立即保存",
            Self::EncryptNote => "加密 / 锁定当前笔记",
            Self::NextNote => "下一条笔记",
            Self::PrevNote => "上一条笔记",
        }
    }

    pub fn is_global(&self) -> bool {
        matches!(self, Self::QuickCapture | Self::ToggleWindow)
    }

    pub fn all() -> [ShortcutField; 11] {
        [
            Self::NewNote,
            Self::QuickCapture,
            Self::ToggleWindow,
            Self::OpenPalette,
            Self::CycleMode,
            Self::ToggleFocus,
            Self::PrevNote,
            Self::NextNote,
            Self::SaveNow,
            Self::EncryptNote,
            Self::OpenSettings,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderDialogMode {
    Create(String),
    Rename(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagDialogMode {
    AddToActive,
    RenameGlobal(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptoDialogMode {
    Encrypt { note_id: String, title: String },
    DecryptRemove { note_id: String, title: String },
    ChangePassword { note_id: String, title: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteTarget {
    Note { id: String, title: String },
    PurgeNote { id: String, title: String },
    EmptyTrash(usize),
    Folder(String),
    Tag(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Storage,
    Shortcuts,
    Api,
    Mcp,
    Backup,
    Account,
}

#[derive(Debug, Clone)]
pub enum ContextMenuKind {
    Note {
        note_id: String,
        title: String,
        pinned: bool,
        encrypted: bool,
        folder: String,
        file_path: String,
    },
    Folder {
        path: String,
        can_delete: bool,
    },
    FolderSection,
    Tag {
        name: String,
    },
    TagSection,
}

#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub kind: ContextMenuKind,
    pub position: Point<Pixels>,
    pub seq: usize,
}

#[derive(Debug, Clone)]
pub struct FolderDropdownState {
    pub position: Point<Pixels>,
    pub seq: usize,
}

#[derive(Debug, Clone)]
pub struct ToastState {
    pub message: String,
    pub is_api: bool,
}
