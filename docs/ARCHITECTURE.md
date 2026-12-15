# MyNote 架构与模块说明

MyNote 采用 **纯 Rust Workspace + 分层解耦架构**。核心数据、加密、同步与 MCP 协议不依赖任何 GUI 框架；桌面端基于 Zed 开源的 **GPUI** 原生 GPU 渲染引擎（零 WebView / Electron）；云端同步与桌面更新分发由 `mynote-cloud` 编译为 WebAssembly 运行于 Cloudflare Workers。

未登录时应用直接操作本地 Markdown 目录；登录后切换至账号专属的端到端加密云端空间（桌面端使用加密工作缓存）。详见 [安全边界](SECURITY.md) 与 [同步协议](SYNC_PROTOCOL.md)。

---

## 1. 仓库目录结构

```text
mynote/
├─ Cargo.toml                         # Workspace 配置、统一版本号与编译优化参数
├─ Cargo.lock                         # 锁定依赖树
├─ LICENSE                            # MIT 开源许可
├─ README.md                          # 项目总览、下载地址与快速上手
├─ Build-Daily.cmd                    # 双平台日常打包入口（不发布）
├─ Build-All.cmd                      # 四平台全量打包入口（不发布）
├─ Publish-All.cmd                    # 可信发布机一键发布入口
├─ .github/
│  └─ workflows/
│     ├─ build-desktop.yml            # 四平台正式发布构建工作流（Win x64/ARM64 + Mac ARM64/x86_64）
│     └─ build-daily.yml              # 双平台日常构建工作流（Win x64 + Mac ARM64）
├─ docs/                              # 全部设计与使用文档
│  ├─ API_AND_MCP.md                  # HTTP REST API、SSE、MCP 与 AI Skill 完整接口文档
│  ├─ ARCHITECTURE.md                 # 本文件：架构与模块职责
│  ├─ CHANGELOG.md                    # 历次版本更新记录（发布脚本读取源）
│  ├─ CLOUD_DEPLOYMENT.md             # Cloudflare Worker / R2 / DO 部署维护指南
│  ├─ RELEASE.md                      # 桌面端打包、校验与发布指南
│  ├─ SECURITY.md                     # 安全边界、加密机制与使用说明
│  ├─ SYNC_PROTOCOL.md                # 云端同步协议 v1 规范
│  ├─ UPDATES.md                      # 应用内更新机制与签名排查
│  ├─ GUIDE.md                        # 工作区、待办、快捷键与升级指南
│  └─ VALIDATION.md                   # 回归测试、性能基准与验收记录
├─ scripts/                           # 打包、签名、安装器与基准测试脚本
│  ├─ build_all.py                    # GitHub Actions 编排、归档验签、离线合集组装与发布入口
│  ├─ test_build_all.py               # build_all.py 单元测试
│  ├─ Build-Windows.ps1               # Windows x64/ARM64 编译、校验与 Inno Setup / 便携打包
│  ├─ build-macos.sh                  # macOS ARM64/x86_64 编译、签名、pkg 与便携打包
│  ├─ windows.iss                     # Inno Setup 7 中文安装向导脚本
│  ├─ desktop-build.rs                # Windows 版本信息与图标资源嵌入 build script
│  ├─ installer_assets.rs             # 跨平台版本号编码与多尺寸图标生成器
│  ├─ Install-Windows.cmd             # Windows 离线合集自动选架构与校验启动器
│  ├─ Install-Mac.command             # macOS 离线合集自动选架构与校验启动器
│  ├─ Release-Desktop.ps1             # Windows 发布机 DPAPI 私钥解封与发布包装脚本
│  ├─ publish-updates.mjs             # Ed25519 清单签名、R2 上传裁剪与线上回读验证
│  ├─ publish-updates.test.mjs        # publish-updates.mjs 单元测试
│  ├─ Test-WindowsInstaller.ps1       # Windows 安装/升级/降级拦截/卸载隔离回归脚本
│  └─ Test-WorkspacePerformance.ps1   # 万篇笔记原生窗口启动与切换压测脚本
├─ skills/
│  └─ mynote/SKILL.md                 # AI Agent Skill 源模板（应用内一键安装）
└─ crates/
   ├─ mynote-core/                    # 核心存储、加密、索引、历史、知识图谱、备份与 MCP 协议层
   ├─ mynote-mcp/                     # 独立 Stdio MCP Server 二进制
   ├─ mynote-sync/                    # 端到端加密同步客户端、引擎、实时推送与三方合并
   ├─ mynote-cloud/                   # Cloudflare Worker + Durable Object + R2 服务端（WASM）
   └─ mynote-app/                     # GPUI 原生桌面端
```

---

## 2. Workspace 各 Crate 模块职责

### 2.1 `crates/mynote-core`（零 GUI 依赖核心层）

| 模块 | 职责说明 |
| --- | --- |
| `models.rs` | `Note`、`NoteSummary`、`FolderInfo`、`TagInfo`、`VaultEvent` 等领域模型 |
| `frontmatter.rs` | YAML Frontmatter 解析与保真序列化 |
| `vault.rs` | 普通库 `.md` 原子读写、多级文件夹 CRUD、全局标签增删改、回收站与库迁移 |
| `secure_vault.rs` | 安全库加密对象存储、虚拟目录树与回收站管理 |
| `crypto.rs` | 单篇笔记加密与 XChaCha20-Poly1305 / Argon2id / HKDF 密码学原语 |
| `key_manager.rs` | 库主密钥封装、解锁、轮换与恢复密钥管理 |
| `credentials.rs` | 操作系统凭据保护（Windows DPAPI / macOS 本机密钥文件） |
| `config.rs` | `AppConfig`、快捷键配置、备份配置与令牌生成 |
| `locations.rs` | 普通库本机 SQLite 目录与路径缓存索引 |
| `history.rs` | 本机加密版本历史与异常草稿检查点 |
| `knowledge.rs` | 跨库待办任务、Wiki 链接 / 反向链接 / 重复正文检测、模板与每日笔记 |
| `clients.rs` | MCP 客户端独立令牌签发、哈希校验与目录作用域授权 |
| `review.rs` | 外部 AI / API 覆盖修改提案的存储、差异校验与审批 |
| `mcp.rs` | 共享 MCP JSON-RPC 2.0 协议处理器（工具、Resources、Prompts） |
| `snapshot.rs` | 安全库 `.mnbak` 加密快照与内容摘要 |
| `backup.rs` | 本地目录、WebDAV、S3、GitHub/Gitee 与同步云端备份提供方及恢复逻辑 |

### 2.2 `crates/mynote-mcp`（独立 Stdio MCP Server）

- `src/main.rs`：实现基于 `stdin`/`stdout` 的 JSON-RPC 2.0 MCP 服务。普通库可离线直接读写并带文件锁保护；安全库（或 `--secure` 参数）自动通过回环接口代理到运行中的桌面端 `/mcp` 端点。

### 2.3 `crates/mynote-sync`（端到端加密同步引擎）

| 模块 | 职责说明 |
| --- | --- |
| `protocol.rs` | 客户端与云端共享的同步协议数据结构与 OPAQUE / 对象请求模型 |
| `client.rs` | HTTPS 同步客户端、设备会话令牌刷新与 R2 对象传输 |
| `engine.rs` | 本地 SQLite 同步状态库（`objects` / `bases` / `inbox` / `outbox`）、增量推拉与冲突保护 |
| `merge.rs` | Frontmatter 字段级合并与正文行级三方合并（diff3） |
| `realtime.rs` | Durable Object WebSocket 实时变更订阅与自适应降级轮询 |

### 2.4 `crates/mynote-cloud`（Cloudflare Worker 云端服务）

- `src/lib.rs` / `src/service.rs`：WASM 网关与 SQLite Durable Object 协调器，处理 OPAQUE 认证、设备会话、限流、WebSocket Hibernation 实时推送与 R2 密文对象/备份路由。
- `src/updates.rs`：独立的匿名桌面更新下载白名单路由（`/v1/updates/latest.json` 及匹配版本号的四平台安装/便携包）。
- `package-worker.mjs` / `Deploy.ps1` / `local.mjs` / `updates.test.mjs`：Worker 构建、部署与 Miniflare 本地仿真测试脚本。

### 2.5 `crates/mynote-app`（GPUI 原生桌面端）

- **入口与基础层**：
  - `main.rs`：启动入口、图标资源注册、系统菜单、窗口创建与生命周期
  - `theme.rs`：暗灰 + 琥珀金 / 青绿 / 紫罗兰设计 Token
  - `markdown_font.rs` & `markdown_font/platform.rs`：跨平台中英文斜体合成与字体回退处理
- **后台服务层 `src/backend/`**：
  - `mod.rs`：`AppBackend` 状态协调、速率限制器、Skill 安装与 MCP 配置生成
  - `api.rs`：Axum 本地 REST API、SSE 事件流与 Streamable HTTP MCP 端点
  - `sync.rs`：云端登录/切换、后台同步调度与设备管理
  - `backup.rs`：定时备份调度、退出等待与恢复写锁
  - `updates.rs`：应用内更新检查、Ed25519 验签、下载校验与安装引导
  - `watcher.rs`：`notify` 文件系统监听（防抖与自写抑制）
  - `hotkeys.rs`、`tray.rs`、`card_window.rs`、`mac.rs`：全局快捷键、系统托盘、桌面便签窗口控制与 macOS 平台集成
  - `icon_art.rs`、`image_loader.rs`：矢量图标光栅化与受限并发/缓存的异步图片加载器
- **GPUI 视图层 `src/ui/`**：
  - **主框架与导航**：`mod.rs`（主视图与协调器）、`state.rs`、`helpers.rs`、`titlebar.rs`、`sidebar.rs`、`note_list.rs`、`tabs.rs`、`tab_view.rs`、`workspace.rs`、`search.rs`、`context_menu.rs`、`cascade.rs`、`folder_names.rs`、`list_sort.rs`、`batch.rs`、`todos.rs`
  - **编辑与渲染**：`editor.rs`、`editing.rs`、`typewriter.rs`、`markdown_ext.rs`、`rich_html.rs`、`mermaid.rs`、`table.rs`、`wiki.rs`、`assets.rs`
  - **待办与桌面卡片** `todos.rs` 管理列表、筛选和写入队列。`todos/motion.rs` 在固定布局上绘制勾线、删除线和文字渐变。`todos/card.rs` 管理独立窗口和本机钉选引用，操作回到对应库的主窗口复核，沿用同一写入队列。
  - **知识、历史与审阅**：`knowledge.rs`、`history.rs`、`review.rs`
  - **悬浮便签与弹窗设置**：`desktop_card.rs`、`modals.rs`、`settings.rs`、`security.rs`、`backup.rs`、`updates.rs`
  - **原生窗口回归测试**：`smoke.rs`（Windows 隐藏窗口交互与压测套件）

---

## 3. 数据流与同步机制

```text
用户编辑 / 快捷键 ──┐
本地 HTTP API ─────┼──▶ Vault (mynote-core) ──▶ 本地 *.md / 加密库对象（原子写入）
MCP (HTTP / Stdio) ┘            │
                                ▼
                     broadcast::Sender<VaultEvent>
                                │
        ┌───────────────────────┼───────────────────────┐
        ▼                       ▼                       ▼
 GPUI 界面实时刷新       SSE (/v1/events)       mynote-sync 后台引擎
（列表/标签/关联面板）   （外部自动化订阅）     （加密上传 + WS 实时推送）
```

- **写入协调**：桌面端、悬浮便签、本地 REST 与 HTTP MCP 共享 `AppBackend.vault`；独立 Stdio MCP 可离线打开普通库。各进程通过按库划分的文件锁与预期版本检查协调写入，编辑冲突优先尝试三方合并，有歧义时保留冲突副本。
- **访问与修改分离**：工作区只在用户主动打开或激活笔记时更新最近访问；文件监听、后台同步、提案审批与索引刷新不污染访问记录。标签固定与笔记置顶各自独立保存。
- **外部编辑感知**：`backend/watcher.rs` 递归监听普通笔记目录，外部编辑器（如 VS Code）或网盘同步写入后自动刷新界面。
- **配置与数据隔离**：主配置仅存凭据引用；每个库在设备应用数据目录内独立保存工作区、SQLite 路径索引、加密历史、客户端授权与提案。安全库使用库密钥加密工作区、历史与授权，锁库后不读取正文。
- **启动与搜索**：普通库在 GPUI 初始化时并行预读本机 SQLite 目录缓存，快速恢复活动标签与选区；后台独立重建内存全文、待办与双向链接索引，常规保存增量更新单篇记录。

---

## 4. UI 布局与交互原则

- **原生绘制与虚拟化**：GPUI 在 Windows 与 macOS 上原生绘制界面与 Markdown；标签栏与笔记列表按视口构造可见条目，测试条件与测量结果见[验证记录](VALIDATION.md)。
- **滚动条** 由 `main.rs` 的 `configure_theme` 统一指定 `ScrollbarMode::Scrolling`。普通容器、独立滚动句柄和正文输入共用主题的淡入、闲置及淡出时序。打字机模式仅处理光标跟随和底部留白。版本对比、目录各层和标签选择分别持有滚动位置。
- **输入与预览** 拼音预输入和确认后的光标共用运动轨迹。新文字按原字形位置渐显，避免改变行高。Markdown 预览在原生组件中处理支持的 HTML 样式、折叠区和进度条。
- **文件夹名称** 界面可以将旧库的「收件箱」显示为「默认文件夹」。路径选择保留两个实体目录并存的情况，避免更改链接、同步身份或授权范围。
- **独立拖拽区**：自定义 38px 标题栏将交互控件与 `WindowControlArea::Drag` 严格隔离，macOS 垂直居中原生交通灯按钮。
- **删除保护**：普通删除优先进入回收站，单篇加密笔记需先取消加密才允许删除，批量删除与危险操作均带二次确认。

---

## 5. 桌面构建与分发

根目录 `Cargo.toml` 的 `[workspace.package].version` 是唯一版本号来源。GitHub Actions 在 Windows x64、Windows ARM64、macOS Apple Silicon 与 macOS Intel 四种目标上生成原生安装器、免安装便携包及 `.sha256` 摘要。

维护者使用 `scripts/build_all.py` 校验 Git SHA、归档摘要、PE/Mach-O 架构与便携标记；正式发布经由 `scripts/Release-Desktop.ps1` 与 `scripts/publish-updates.mjs` 完成 Ed25519 签名、R2 生产上传、线上回读验签与 GitHub Release 公开。详见 [桌面发布指南](RELEASE.md)。
