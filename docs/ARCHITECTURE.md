# MyNote 架构与模块说明

V0.3.0 在登录后切换到账号专属云端空间，未登录时使用原有本地目录。云端数据在桌面端使用加密工作缓存。桌面端使用 mynote-core 与 mynote-sync，mynote-cloud 独立构建为 WASM。普通库保持下文的 Markdown 路径模型，安全库通过虚拟目录访问加密对象。详见 [安全边界](SECURITY.md) 和 [云端协议](SYNC_PROTOCOL.md)。


MyNote 采用 **纯 Rust Workspace + 分层解耦架构**，核心业务不依赖任何 GUI 框架，桌面端采用 Zed 开源的 **GPUI** 原生 GPU 渲染引擎（无 WebView / Electron）。

---

## 1. 目录结构

```
mynote/
├─ Cargo.toml                     # Workspace 配置与 Release 优化参数
├─ README.md                      # 项目总览与快速上手
├─ docs/
│  ├─ ARCHITECTURE.md             # 本文件：架构与模块职责
│  └─ API_AND_MCP.md              # HTTP REST API、SSE、MCP 与 AI Skill 完整接口文档
├─ skills/
│  └─ mynote/SKILL.md             # AI Agent Skill 模板（应用内可一键安装）
└─ crates/
   ├─ mynote-core/                # 核心存储与协议层（零 GUI 依赖，可独立单测/复用）
   │  └─ src/
   │     ├─ lib.rs                # 对外导出
   │     ├─ backup.rs             # 快照、内容摘要、恢复与本地/WebDAV/S3/Git 提供方
   │     ├─ config.rs             # AppConfig 持久化（%APPDATA%/mynote/config.json）与令牌生成
   │     ├─ models.rs             # Note / NoteSummary / FolderInfo / TagInfo / VaultEvent
   │     ├─ frontmatter.rs        # YAML Frontmatter 解析与序列化
   │     ├─ vault.rs              # .md 原子读写、多级文件夹 CRUD、标签全局增删改、回收站删除
   │     └─ mcp.rs                # 共享 MCP JSON-RPC 2.0 处理器（10 Tools + Resources + Prompts）
   ├─ mynote-mcp/                 # 独立 Stdio MCP Server 二进制
   │  └─ src/main.rs              # 读取 stdin/stdout JSON-RPC，无需打开桌面端即可读写笔记
   └─ mynote-app/                 # GPUI 原生桌面端
      └─ src/
         ├─ main.rs               # 启动入口、主题与快捷键绑定、主窗口创建
         ├─ theme.rs              # 暗灰 + 琥珀金 / 青绿 / 紫罗兰语义色板
         ├─ backend/              # 后台服务层（与 GPUI 视图解耦）
         │  ├─ mod.rs             # AppBackend 状态协调、Skill 安装、MCP 配置生成
         │  ├─ backup.rs          # 后台任务、定时判断、恢复写锁与配置持久化
         │  ├─ api.rs             # Axum 本地 REST API + SSE + Streamable HTTP MCP
         │  ├─ watcher.rs         # notify 文件系统监听（400ms 防抖，自动跟随切换目录）
         │  └─ hotkeys.rs         # global-hotkey 系统级全局快捷键
         └─ ui/                   # GPUI 视图层（按区域和职责拆分）
            ├─ mod.rs             # MyNoteApp 主视图、Actions、CRUD 协调与根 Render
            ├─ state.rs           # EditorMode / ActiveOverlay / DeleteTarget / NoteContextMenu
            ├─ helpers.rs         # 缓动函数（ease_out_cubic）、公共小组件与时间格式化
            ├─ titlebar.rs        # 自定义 38px 标题栏（独立拖拽区 + 搜索入口 + 原生窗口控制）
            ├─ sidebar.rs         # 左侧导航栏（新建、视图、多级文件夹、标签增删改、API/设置底栏）
            ├─ note_list.rs       # 中栏笔记列表（筛选、原生滚动条、指示条动画、右键菜单触发）
            ├─ editor.rs          # 右栏编辑器（面包屑、编辑/分栏/预览、格式工具栏、Markdown 预览）
            ├─ modals.rs          # 命令面板、快速记录、文件夹/标签弹窗、二次删除确认弹窗
            ├─ settings.rs        # 本地模式 6 个标签，登录后隐藏存储位置，默认打开账号与同步
            ├─ backup.rs          # 平台表单、快照历史、二次确认、任务调度和退出等待
            └─ context_menu.rs    # 笔记卡片浮动右键上下文菜单
```

---

## 2. 数据流与同步机制

```
用户编辑 / 快捷键 ──┐
本地 HTTP API ─────┼──▶ Vault (mynote-core) ──▶ 本地 *.md 文件（原子重命名写入）
MCP (HTTP / Stdio) ┘            │
                                ▼
                     broadcast::Sender<VaultEvent>
                                │
             ┌──────────────────┴──────────────────┐
             ▼                                     ▼
     GPUI 后台轮询任务                      SSE (/v1/events)
   实时刷新列表 + 弹窗提示                 推送给外部自动化脚本
```

- **单一写入源**：桌面端 UI、本地 REST API、Streamable HTTP MCP 均通过 `AppBackend.vault` 操作同一份本地 `.md` 文件，避免状态分裂。
- **外部编辑感知**：`backend/watcher.rs` 递归监听笔记目录，外部编辑器（如 VS Code）或网盘同步修改文件后自动触发刷新。
- **配置与数据隔离**：`AppConfig`（含 API Token）保存在系统配置目录，不写入笔记文件夹，防止 Git / 网盘同步泄露令牌。

---

## 3. UI 布局与性能原则

- **零 WebView**：全部 UI 与 Markdown 渲染均由 GPUI 通过 DirectX GPU 原生绘制。
- **防挤压滚动**：所有滚动区域统一采用「外层 `overflow_y_scrollbar()` + 内层 `v_flex().w_full()` + 子项 `flex_shrink_0()`」，确保列表条目、侧边栏与弹窗在任意内容量下都不会挤压裁切。
- **独立拖拽区**：自定义标题栏将交互控件（路径按钮、搜索框）与 `WindowControlArea::Drag` 隔离，避免 Windows 拖拽热区吞掉点击事件。
- **防误删保护**：笔记、文件夹、全局标签的删除均经过 `ConfirmDelete` 二次确认弹窗，文件删除优先进入系统回收站（`trash` crate）。
