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
   │     ├─ locations.rs          # 普通库本机 SQLite 目录和路径索引
   │     ├─ history.rs            # 本机版本与异常草稿
   │     ├─ clients.rs            # MCP 客户端凭据校验和目录授权
   │     ├─ review.rs             # 外部写入提案
   │     ├─ knowledge.rs          # 任务、链接、模板与每日笔记
   │     └─ mcp.rs                # 共享 MCP JSON-RPC 2.0 处理器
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

- **写入协调**　桌面端、便签、本地 REST 和 HTTP MCP 共享 `AppBackend.vault`。独立 Stdio MCP 可离线打开已有普通库。各进程通过按库划分的文件锁协调笔记写入，使用预期版本检查和原子文件替换。外部编辑器不会遵守该文件锁。编辑冲突优先尝试三方合并，有歧义时另存副本。
- **访问与修改**　工作区只在用户打开或激活笔记时更新最近访问。文件监听、后台同步、提案审批和索引刷新不记录访问。标签固定与笔记置顶分别保存。
- **外部编辑感知**：`backend/watcher.rs` 递归监听笔记目录，外部编辑器（如 VS Code）或网盘同步修改文件后自动触发刷新。
- **配置与数据隔离**　应用配置保存凭据引用。每库的设备目录另存工作区、目录索引、历史、客户端授权和提案。安全库用库密钥保护工作区、历史与授权记录，锁定后不读取正文。
- **启动和搜索**　普通库在 GPUI 初始化时并行读取本机 SQLite 目录和路径缓存。核对库根路径后，恢复活动文档及其选区。后台独立打开普通库并重建内存正文、待办和引用信息。启动期间的已保存改动优先于扫描快照。常规保存只替换单篇目录和搜索记录。

---

## 3. UI 布局与性能原则

- **原生绘制**　GPUI 在 Windows 和 macOS 上使用平台图形后端绘制界面与 Markdown。标签栏和普通列表只构造视口附近的条目。
- **防挤压滚动**：所有滚动区域统一采用「外层 `overflow_y_scrollbar()` + 内层 `v_flex().w_full()` + 子项 `flex_shrink_0()`」，确保列表条目、侧边栏与弹窗在任意内容量下都不会挤压裁切。
- **独立拖拽区**：自定义标题栏将交互控件（路径按钮、搜索框）与 `WindowControlArea::Drag` 隔离，避免 Windows 拖拽热区吞掉点击事件。
- **删除与恢复**　删除笔记时移入库内回收站。批量删除需确认，清理最近访问只修改本地访问记录。

## 桌面构建与分发

Cargo 工作区版本是唯一版本源。GitHub Actions 在 Windows x64、Windows ARM64 和两类 Mac 上生成四份归档；每份有原生向导、免安装包及对应摘要。桌面和 MCP 保持 Rust 原生实现。Python 仅在维护者电脑编排任务，不随应用安装。

`scripts/build_all.py` 核对 Git SHA、归档、程序架构和文件摘要。发布机使用 `scripts/Release-Desktop.ps1` 和 `scripts/publish-updates.mjs` 签发清单，Worker 只允许下载匹配版本的八类文件。安装版沿用旧平台键；便携版在其后追加 `-portable`。详见[发布指南](RELEASE.md)。
