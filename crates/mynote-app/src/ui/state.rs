//! UI state types for MyNoteApp.

use gpui::{Pixels, Point};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EditorMode {
    Edit,
    Split,
    Preview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveOverlay {
    None,
    Palette,
    Reminders,
    SyncCenter,
    LinkNote,
    History,
    Reviews,
    Table,
    Assets,
    Todo,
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
    DesktopCard,
    ToggleWindow,
    NewNote,
    OpenPalette,
    CycleMode,
    ToggleFocus,
    OpenSettings,
    SaveNow,
    EncryptNote,
    LockApp,
    NextNote,
    PrevNote,
    Workspace(usize),
}

pub(super) fn shortcut_matches(ev: &gpui::KeyDownEvent, mut spec: &str) -> bool {
    if spec.is_empty() {
        return false;
    }
    let k = &ev.keystroke;
    for (pressed, prefix) in [
        (k.modifiers.control, "ctrl-"),
        (k.modifiers.alt, "alt-"),
        (k.modifiers.shift, "shift-"),
        (k.modifiers.platform, "cmd-"),
    ] {
        if pressed {
            let Some(rest) = spec.strip_prefix(prefix) else {
                return false;
            };
            spec = rest;
        }
    }
    k.key.eq_ignore_ascii_case(spec)
}

impl ShortcutField {
    pub fn label(&self) -> &'static str {
        match self {
            Self::QuickCapture => "快速记录",
            Self::DesktopCard => "桌面悬浮卡片",
            Self::ToggleWindow => "显示 / 唤醒主窗口",
            Self::NewNote => "新建笔记",
            Self::OpenPalette => "命令面板与全局搜索",
            Self::CycleMode => "切换编辑 / 分栏 / 预览",
            Self::ToggleFocus => "专注模式",
            Self::OpenSettings => "打开设置",
            Self::SaveNow => "立即保存",
            Self::EncryptNote => "加密 / 锁定当前笔记",
            Self::LockApp => "锁定应用",
            Self::NextNote => "下一条笔记",
            Self::PrevNote => "上一条笔记",
            Self::Workspace(index) => [
                "新标签页",
                "关闭当前标签",
                "恢复关闭的标签",
                "下一标签页",
                "上一标签页",
                "最近访问",
                "后退",
                "前进",
                "新标签打开搜索结果",
                "切换到第 1 个标签",
                "切换到第 2 个标签",
                "切换到第 3 个标签",
                "切换到第 4 个标签",
                "切换到第 5 个标签",
                "切换到第 6 个标签",
                "切换到第 7 个标签",
                "切换到第 8 个标签",
                "最后一个标签",
            ][*index],
        }
    }

    pub fn is_global(&self) -> bool {
        matches!(
            self,
            Self::NewNote
                | Self::QuickCapture
                | Self::DesktopCard
                | Self::ToggleWindow
                | Self::OpenPalette
        )
    }

    pub fn all() -> [ShortcutField; 31] {
        [
            Self::NewNote,
            Self::QuickCapture,
            Self::DesktopCard,
            Self::ToggleWindow,
            Self::OpenPalette,
            Self::LockApp,
            Self::CycleMode,
            Self::ToggleFocus,
            Self::PrevNote,
            Self::NextNote,
            Self::SaveNow,
            Self::EncryptNote,
            Self::OpenSettings,
            Self::Workspace(0),
            Self::Workspace(1),
            Self::Workspace(2),
            Self::Workspace(3),
            Self::Workspace(4),
            Self::Workspace(5),
            Self::Workspace(6),
            Self::Workspace(7),
            Self::Workspace(8),
            Self::Workspace(9),
            Self::Workspace(10),
            Self::Workspace(11),
            Self::Workspace(12),
            Self::Workspace(13),
            Self::Workspace(14),
            Self::Workspace(15),
            Self::Workspace(16),
            Self::Workspace(17),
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
    Batch(Vec<String>),
    Folder(String),
    Tag(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Privacy,
    Storage,
    Shortcuts,
    Api,
    Mcp,
    Backup,
    Account,
    Updates,
}

#[derive(Debug, Clone)]
pub enum ContextMenuKind {
    Export {
        note_id: String,
        side: bool,
    },
    SplitDivider,
    Batch,
    Move,
    Labels,
    ListSort,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineHeading {
    pub level: u8,
    pub text: String,
    pub byte_start: usize,
    pub byte_end: usize,
}

/// Tracks top-level code and display math blocks for outline extraction and preview slicing.
#[derive(Default)]
pub(super) struct MarkdownFence(Option<(u8, usize)>);

impl MarkdownFence {
    pub(super) fn contains_line(&mut self, line: &str) -> bool {
        let trimmed = line.trim_start_matches(' ');
        if line.len() - trimmed.len() > 3 {
            return self.0.is_some();
        }
        if let Some((marker, width)) = self.0 {
            let count = trimmed.bytes().take_while(|&b| b == marker).count();
            if count >= width && trimmed[count..].trim().is_empty() {
                self.0 = None;
            }
            return true;
        }
        let Some(&marker @ (b'`' | b'~' | b'$')) = trimmed.as_bytes().first() else {
            return false;
        };
        let count = trimmed.bytes().take_while(|&b| b == marker).count();
        let suffix = &trimmed[count..];
        if marker == b'$' {
            if count < 2 || suffix.contains('$') {
                return false;
            }
        } else if count < 3 || (marker == b'`' && suffix.contains('`')) {
            return false;
        }
        self.0 = Some((marker, count));
        true
    }
}

/// Extracts ATX and single-line Setext Markdown headings while ignoring fenced code and display math.
pub fn parse_markdown_outline(src: &str) -> Vec<OutlineHeading> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut fence = MarkdownFence::default();
    let mut previous = None;

    for raw_line in src.split_inclusive('\n') {
        let line_len = raw_line.len();
        let line = raw_line.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim_start_matches(' ');

        let candidate = previous.take();
        if fence.contains_line(line) {
            offset += line_len;
            continue;
        }

        let leading_spaces = line.len() - trimmed.len();
        let content = trimmed.trim_end();
        if leading_spaces <= 3 && !content.is_empty() && !content.starts_with('\t') {
            if content.bytes().all(|b| b == b'=') || content.bytes().all(|b| b == b'-') {
                if let Some((start, end)) = candidate {
                    let text = strip_inline_md(&src[start..end]);
                    if !text.is_empty() {
                        out.push(OutlineHeading {
                            level: if content.starts_with('=') { 1 } else { 2 },
                            text,
                            byte_start: start,
                            byte_end: end,
                        });
                    }
                }
            } else if !content.starts_with(['#', '>', '<', '|'])
                && !["- ", "* ", "+ "].iter().any(|s| content.starts_with(s))
                && ![". ", ") "].iter().any(|s| {
                    content
                        .trim_start_matches(|c: char| c.is_ascii_digit())
                        .starts_with(s)
                })
            {
                previous = Some((
                    offset + leading_spaces,
                    offset + leading_spaces + content.len(),
                ));
            }
        }
        if leading_spaces <= 3 && trimmed.starts_with('#') {
            let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) {
                let rest = &trimmed[hashes..];
                if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
                    // Strip optional closing `###` sequence and basic inline Markdown syntax for clean display.
                    let content = rest.trim_end();
                    let without_hashes = content.trim_end_matches('#');
                    let text = strip_inline_md(if without_hashes.ends_with([' ', '\t']) {
                        without_hashes.trim()
                    } else {
                        content.trim()
                    });
                    if !text.is_empty() {
                        let content_offset =
                            offset + leading_spaces + hashes + rest.len() - rest.trim_start().len();
                        let content_end = offset + line.len();
                        out.push(OutlineHeading {
                            level: hashes as u8,
                            text,
                            byte_start: content_offset.min(src.len()),
                            byte_end: content_end.min(src.len()),
                        });
                    }
                }
            }
        }
        offset += line_len;
    }
    out
}

fn strip_inline_md(input: &str) -> String {
    let mut s = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // `[label](url)` -> `label`
        if chars[i] == '['
            && let Some(close_br) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let close_idx = i + 1 + close_br;
            if close_idx + 1 < chars.len()
                && chars[close_idx + 1] == '('
                && let Some(close_par) = chars[close_idx + 2..].iter().position(|&c| c == ')')
            {
                for &c in &chars[i + 1..close_idx] {
                    if !matches!(c, '*' | '_' | '`' | '~') {
                        s.push(c);
                    }
                }
                i = close_idx + 2 + close_par + 1;
                continue;
            }
        }
        let c = chars[i];
        if !matches!(c, '*' | '`' | '~') {
            s.push(c);
        }
        i += 1;
    }
    s.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::parse_markdown_outline;

    #[test]
    fn setext_heading_ranges_skip_code_and_rules() {
        let src = "标题\r\n===\r\n\r\n**详情**\n---\n\n---\n\n~~~text\nhidden\n===\n~~~\n";
        let h = parse_markdown_outline(src);
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].level, h[1].level, h[1].text.as_str()), (1, 2, "详情"));
        assert_eq!(&src[h[0].byte_start..h[0].byte_end], "标题");
    }

    #[test]
    fn outline_preserves_c_sharp_and_ignores_math() {
        let src = "# C# ###\r\n$$\r\n# hidden\r\n$$\r\n$$x$$\n## 中文#\n";
        let headings = parse_markdown_outline(src);
        assert_eq!(
            headings.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(),
            ["C#", "中文#"]
        );
        assert_eq!(&src[headings[1].byte_start..headings[1].byte_end], "中文#");
    }

    #[test]
    fn outline_extracts_headings_and_skips_code_fences() {
        let md = "\
# 主标题
普通段落
```python
# 代码注释不应进入大纲
## 也不是标题
```
## **二级** `标题`
~~~bash
# 波浪号代码块内的注释
~~~
### [链接标题](https://example.com) ###
";
        let outline = parse_markdown_outline(md);
        assert_eq!(outline.len(), 3);
        assert_eq!((outline[0].level, outline[0].text.as_str()), (1, "主标题"));
        assert_eq!(
            (outline[1].level, outline[1].text.as_str()),
            (2, "二级 标题")
        );
        assert_eq!(
            (outline[2].level, outline[2].text.as_str()),
            (3, "链接标题")
        );
        for h in &outline {
            assert!(h.byte_start < h.byte_end && h.byte_end <= md.len());
        }
    }
}
