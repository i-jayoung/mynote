# MyNote

一个 **100% 纯 Rust** 编写的暗色系原生桌面 Markdown 笔记应用 —— 基于 Zed 开源的 **GPUI** GPU 渲染引擎（零 WebView、无 Node / Electron 运行时）。

MyNote 坚持**本地优先**与**隐私保护**：不登录即可直接管理任意本地 `.md` 目录，登录云端后自动切换到端到端加密的专属云空间；内置多标签工作区、双向链接、悬浮桌面便签、多平台加密备份，以及开箱即用的 **本地 HTTP API**、**MCP Server** 与 **AI Skill**。

- **当前正式版本**：`v0.5.1`（[GitHub Releases](https://github.com/i-jayoung/mynote/releases/latest) · [历次更新](docs/CHANGELOG.md)）
- **云端同步服务**：[mynote.demoo.org](https://mynote.demoo.org/v1/health)
- **开源协议**：[MIT License](LICENSE)

---

## 待办与批量操作

[使用步骤与性能对照](docs/TODO_TRIAL_0.5.0.md)。多设备同步时请先升级所有客户端。旧版可能把待办文件当作普通笔记，请勿用旧版编辑该文件。

- 点击「待办事项 → ＋新增待办」，输入一行内容，按 Enter 保存。日期默认今天，月历直接展开。点「今天、明天、下周一」或日历改期，左下角可核对完整日期。选中未加密笔记中的文字后，右键「添加到待办」会保留原文。
- 「全部」「独立待办」「来自笔记」「未完成」「已完成」「今天」「其他日期」每次选一个，底色滑到当前选项，还可以叠加搜索。「今天」包含已完成事项。笔记标题等于当天日期，或任务文字中含当天日期，都能匹配。
- 单击独立待办选中并在右栏显示起始页，双击或右键选择「编辑」修改。单击笔记任务会定位并高亮原文。在待办列表右键可忽略整篇笔记，展开「来自笔记 → 已忽略的笔记」可以恢复。**删除笔记任务会在确认后删除原文对应行**，可通过短时提示撤销。
- 右键选择「多选」或 Ctrl / Cmd 单击可进入选择模式。Shift 单击连续选择。列表获得焦点后，Ctrl / Cmd + A 全选，Esc 退出。批量改期只修改独立待办。最近访问的「移除记录」保留笔记。
- 独立待办保存在库根目录的 `_mynote_todos.md`，随库同步和备份。保留这个文件和每行末尾的编号。安全库沿用加密存储。待办列表出现「核对同步冲突」时，恢复副本后核对重复或不同的内容。

## 下载与安装（v0.5.1）

### 方式一：应用内一键更新（推荐）

**已有 v0.3.10 或更高版本**，点击左下角版本号或打开 **设置 → 关于与更新 → 检查更新** 即可自动获取并校验 `v0.5.1`。安装版支持自动下载与退出时升级；便携版下载同架构压缩包后手动解压替换。无需安装编译工具或下载源码。

### 方式二：直接下载 v0.5.1 安装包或便携版

所有官方构建均包含桌面应用 `MyNote` 与同架构 `mynote-mcp`：

| 平台与架构 | 安装向导（推荐） | 免安装便携版 |
| --- | --- | --- |
| **Windows x64**（Intel / AMD 64 位） | [MyNote-0.5.1-windows-x64-Setup.exe](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-windows-x64-Setup.exe) | [MyNote-0.5.1-windows-x64-portable.zip](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-windows-x64-portable.zip) |
| **Windows ARM64** | [MyNote-0.5.1-windows-arm64-Setup.exe](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-windows-arm64-Setup.exe) | [MyNote-0.5.1-windows-arm64-portable.zip](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-windows-arm64-portable.zip) |
| **macOS Apple Silicon**（M 系列） | [MyNote-0.5.1-macos-arm64.pkg](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-macos-arm64.pkg) | [MyNote-0.5.1-macos-arm64-portable.zip](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-macos-arm64-portable.zip) |
| **macOS Intel**（x86_64） | [MyNote-0.5.1-macos-x86_64.pkg](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-macos-x86_64.pkg) | [MyNote-0.5.1-macos-x86_64-portable.zip](https://mynote.demoo.org/v1/updates/0.5.1/MyNote-0.5.1-macos-x86_64-portable.zip) |

如需含离线自动选架构引导器（`Install-Windows.cmd` / `Install-Mac.command`）与完整 `.sha256` 校验文件的合集包，请前往 [GitHub Releases](https://github.com/i-jayoung/mynote/releases/latest) 下载。

> **签名提示**：更新清单与安装包摘要使用 **Ed25519** 签名校验，但当前安装包尚未配置 Windows Authenticode 代码签名和 Apple Developer ID 签名/公证，操作系统首次运行时可能提示未知发布者。详见[安装步骤](#安装说明)与[更新说明与故障排查](docs/UPDATES.md)。

### v0.5.1 主要更新

- 输入时光标平滑跟随，连续按键保留移动速度。中文组词期间保留输入法原生显示，确认后整词轻微上浮、淡入。支持系统减少动态效果设置。
- 笔记和待办多选时隐藏左侧竖线，取消最后一项勾选自动退出。批量操作菜单在指针旁展开。右键菜单随内容调整宽度，标签页菜单保留纯文字。
- 移动笔记时只列出一级文件夹，悬停逐级展开子目录。各层长列表单独滚动，添加标签时可搜索。大纲抽屉增加开合动画，标签页悬停 3 秒后显示完整标题。
- Markdown 预览支持常用 HTML 字色、字号、底色、可折叠内容和进度条。
- 缩小没有内容时的提案审阅、版本历史和附件弹窗，优化附件列表与预览布局。

### v0.5.0 主要更新

- 独立待办与笔记任务统一显示，支持按日期筛选、跳转原文、改期、批量编辑和撤销删除。
- 列表可按类型、来源、创建时间、修改时间或拼音排序。每个列表单独记住排序方式。
- 启动时先展示缓存或首批笔记，后台继续索引。批量编辑每页显示 8 项，减少一次性创建的控件。
- 外部修改后重新核对任务行。库迁移遇到同名待办时保留可恢复副本。实时连接断开时自动恢复轮询。

完整变更记录见 [docs/CHANGELOG.md](docs/CHANGELOG.md)，工作区升级细节见 [docs/V0.4.0.md](docs/V0.4.0.md)。

---

## 核心特性

### 1. 原生 GPU 渲染与极致性能
- 基于 `gpui` + `gpui-component` 原生图形后端（Windows DirectX / macOS Metal），零 WebView、冷启动快、内存占用低。
- 暗灰 + 琥珀金 / 青绿 / 紫罗兰语义色板，统一暗色系原生滚动条、平滑 `ease_out_cubic` 动效与中英文一致斜体补偿。

### 2. 多标签工作区与写作体验
- **多标签与工作区恢复**：单击预览标签、双击或编辑保留标签，支持固定、拖拽排序、关闭恢复、前进/后退导航与最近访问记录。
- **Markdown 三模式与富扩展**：支持 **编辑 / 分栏 / 预览** 一键切换、快捷格式工具栏、GFM 可视化表格编辑、任务清单、`syntect` 代码高亮与本地 **Mermaid** 图表绘制。
- **打字机模式与悬浮便签**：专注写作时保持光标视觉居中；支持将笔记钉到桌面作为独立置顶悬浮小卡片，支持吸边收起与单篇密码锁定。
- **知识管理**：多级嵌套文件夹、全局标签管理、`[[Wiki 链接]]` 双向关联与失效链接修复、跨库待办汇总、自定义模板、今日笔记与附件预览。

### 3. 本地优先与端到端加密云同步
- **不登录即纯本地**：普通库采用标准 `.md` + YAML Frontmatter，原子写入、外部编辑器变更自动监听刷新，删除优先进入库内回收站。
- **端到端加密云端空间**：在 **设置 → 账号与同步** 登录后进入独立云空间（默认服务 [mynote.demoo.org](https://mynote.demoo.org/v1/health)，公开源码不提供公共注册，原本地笔记不会自动上传）。采用 **OPAQUE** 零知识认证、**XChaCha20-Poly1305** 客户端加密、Cloudflare Durable Object WebSocket 实时推送与行级三方智能合并。
- **单篇独立加密**：右键任意笔记可单独设置密码，密文落盘，并受删除保护（含批量删除、删目录与清空回收站拦截）。

### 4. 多平台备份与本地版本历史
- 内置本地版本历史、差异对比、异常草稿恢复与单篇快照恢复。
- 在 **设置 → 备份与恢复** 支持 5 类备份目标，保留最近 10 份快照并支持定时与退出时自动备份：

| 备份目标 | 所需配置 |
| --- | --- |
| **本地目录 / 同步盘** | 笔记库以外的任意可写目录（支持移动硬盘、OneDrive / iCloud 等本地同步目录） |
| **WebDAV** | 服务器地址、账号、应用密码与远端路径（支持群晖、Alist 等） |
| **S3 兼容存储** | Endpoint、Bucket、Region、Access Key、Secret Key 与目录前缀 |
| **GitHub / Gitee** | 私有仓库 `用户名/仓库名`、已有分支、读写 Token 与目录（内置 API 提交，无需安装 Git） |
| **同步云端** | 登录后关联的独立私有 R2 备份桶（安全库固定使用加密 `.mnbak`） |

> **隐私提示**：普通库 ZIP 备份未做整包加密（单篇加密笔记正文仍保持密文）；系统凭据在 Windows 使用 DPAPI、在 macOS 使用本机密钥文件保护。详见[安全边界与使用说明](docs/SECURITY.md)。

### 5. AI 与自动化（HTTP API / MCP / AI Skill）
- **本地 HTTP REST API + SSE**：默认关闭，开启后仅监听 `127.0.0.1:7878`，强制 Bearer Token 与本机 `Origin` 校验。
- **双模 MCP Server**：提供独立 Stdio 二进制（`mynote-mcp`）与桌面端 Streamable HTTP（`/mcp`），支持按客户端与目录范围分别授权。
- **外部写入审阅**：新建与追加立即生效，覆盖或修改元数据自动生成待审提案（**来自 AI / API → 审阅提案**），外部删除已禁用。
- **一键安装 AI Skill**：在 **设置 → AI 与 MCP** 一键生成 `~/.agents/skills/mynote/SKILL.md`，让 AI 助手直接检索、整理与写入笔记。

完整接口与配置示例见 [docs/API_AND_MCP.md](docs/API_AND_MCP.md)。

---

## 快捷键速查

在主窗口与悬浮便签的输入框中按 `Tab` / `Shift + Tab` 切换焦点；在正文编辑区用于增减缩进。所有快捷键均可在设置中自定义。

| 功能 | Windows / Linux | macOS | 范围 |
| --- | --- | --- | --- |
| 全局快速记录 | `Alt + Q` | `⌃⌥Q` | 全局 |
| 全局打开桌面便签 | `Alt + W` | `⌃⌥W` | 全局 |
| 全局唤醒主窗口 | `Alt + E` | `⌃⌥E` | 全局 |
| 新建笔记 / 新标签页 | `Ctrl + N` / `Ctrl + T` | `⌘N` / `⌘T` | 应用内 |
| 关闭 / 恢复关闭标签 | `Ctrl + W` / `Ctrl + Shift + T` | `⌘W` / `⌘⇧T` | 应用内 |
| 切换标签页 | `Ctrl + Tab` / `Ctrl + 1..9` | `⌃Tab` / `⌘1..9` | 应用内 |
| 后退 / 前进 | `Alt + ←` / `Alt + →` | `⌘[` / `⌘]` | 应用内 |
| 命令面板与全局搜索 | `Ctrl + K` | `⌘K` | 应用内 |
| 最近访问 | `Ctrl + Shift + H` | `⌘⇧H` | 应用内 |
| 切换编辑 / 分栏 / 预览 | `Ctrl + E` | `⌘E` | 应用内 |
| 专注模式 | `Ctrl + \` | `⌘\` | 应用内 |
| 上一条 / 下一条笔记 | `Alt + ↑` / `Alt + ↓` | `⌥↑` / `⌥↓` | 应用内 |
| 立即保存 | `Ctrl + S` | `⌘S` | 应用内 |
| 加密 / 锁定当前笔记 | `Ctrl + Shift + S` | `⇧⌘S` | 应用内 |
| 打开设置 | `Ctrl + ,` | `⌘,` | 应用内 |
| 关闭弹窗 / 退出专注模式 | `Esc` | `Esc` | 应用内 |

---

## 安装说明

安装或升级前，请先保存笔记并**完全退出旧版 MyNote**（包括系统托盘 / 菜单栏图标以及正在调用 MCP 的外部工具）。不要将程序安装到笔记库目录内。

- **Windows 安装版（x64 / ARM64）**：双击对应架构的 `Setup.exe`，默认安装到 `%LOCALAPPDATA%\Programs\MyNote`，后续可直接覆盖升级。卸载通过 Windows「已安装的应用」执行，笔记与个人设置均会保留。
- **macOS 安装版（Apple Silicon / Intel）**：双击对应芯片的 `.pkg`，按系统向导授权安装至「应用程序」。应用包内已包含 `mynote-mcp`。
- **免安装便携版**：完整解压对应 `portable.zip`，保留整个目录与 `MyNote.portable` 标记文件后直接运行 `mynote.exe` 或 `MyNote.app`。便携版复用当前用户的配置、系统凭据和笔记库路径，不将个人数据写入程序目录。
- **MCP 路径提示**：从便携版迁移到安装版或更换便携目录后，请在 **设置 → AI 与 MCP** 重新生成客户端配置。

---

## 项目结构

MyNote 采用 5-Crate Rust Workspace 分层解耦架构：

```text
mynote/
├─ Cargo.toml                     # Workspace 配置、统一版本源与编译优化参数
├─ LICENSE                        # MIT 开源许可
├─ README.md                      # 项目总览与安装使用指南
├─ Build-Daily.cmd                # 维护者入口：日常双平台打包（不发布）
├─ Build-All.cmd                  # 维护者入口：四平台全量打包与离线合集（不发布）
├─ Publish-All.cmd                # 维护者入口：打标、构建、签名、发布线上与 GitHub Release
├─ .github/workflows/             # GitHub Actions 自动化构建工作流（正式发布 / 日常构建）
├─ crates/
│  ├─ mynote-core/                # 核心存储、加密、索引、历史、知识图谱、备份与 MCP 协议层（零 GUI 依赖）
│  ├─ mynote-mcp/                 # 独立 Stdio MCP Server 二进制（支持普通库离线与安全库回环代理）
│  ├─ mynote-sync/                # 端到端加密同步引擎、OPAQUE 认证、WebSocket 实时推送与三方合并
│  ├─ mynote-cloud/               # Cloudflare Worker + Durable Object + R2 云同步与桌面更新分发服务（WASM）
│  └─ mynote-app/                 # GPUI 原生桌面应用（后台服务层 backend/ + 视图组件层 ui/）
├─ docs/                          # 架构、API/MCP、安全、同步、部署、更新与发布文档
├─ scripts/                       # 跨平台打包、签名发布、安装器回归与性能基准脚本
└─ skills/mynote/SKILL.md         # AI Agent Skill 模板（应用内可一键安装）
```

详细模块职责与数据流图见 [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)。

---

## 开发、构建与发布

### 本地开发与测试

需要安装最新稳定版 Rust 工具链：

```powershell
# 启动桌面端调试
cargo run -p mynote

# 运行工作区全量测试与静态检查
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings

# 运行打包与更新发布脚本测试
python -m unittest discover -s scripts -p "test_*.py"
node --test scripts/publish-updates.test.mjs
```

### 维护者打包与发布入口

维护者更新版本号与 [docs/CHANGELOG.md](docs/CHANGELOG.md) 并推送 `main` 后，可在仓库根目录使用以下入口：

| 入口 | 作用 |
| --- | --- |
| [Build-Daily.cmd](Build-Daily.cmd) | 日常构建 Windows x64 与 Mac Apple Silicon 的安装版、便携版与离线合集，不发布 |
| [Build-All.cmd](Build-All.cmd) | 构建并校验四平台八个独立包及离线合集，不发布 |
| [Publish-All.cmd](Publish-All.cmd) | 可信发布机确认后推送版本标签、四平台构建、上传草稿、Ed25519 签名发布并回读验证，最终公开 GitHub Release |

详细环境要求、签名配置与重试流程见 [docs/RELEASE.md](docs/RELEASE.md)。

---

## 文档导航

| 文档 | 内容说明 |
| --- | --- |
| [docs/CHANGELOG.md](docs/CHANGELOG.md) | 历次桌面版本更新记录 |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | 工程目录、5-Crate 模块职责、数据流与 UI 架构 |
| [docs/V0.4.0.md](docs/V0.4.0.md) | v0.4 系列工作区功能、快捷键与升级说明 |
| [docs/API_AND_MCP.md](docs/API_AND_MCP.md) | 本地 HTTP REST API、SSE、MCP Server 与 AI Skill 完整文档 |
| [docs/SECURITY.md](docs/SECURITY.md) | 本地 / 云端使用方式、加密边界与隐私说明 |
| [docs/SYNC_PROTOCOL.md](docs/SYNC_PROTOCOL.md) | 同步协议 v1、OPAQUE 认证、对象加密与冲突合并规范 |
| [docs/CLOUD_DEPLOYMENT.md](docs/CLOUD_DEPLOYMENT.md) | Cloudflare Worker / Durable Object / R2 部署与维护指南 |
| [docs/UPDATES.md](docs/UPDATES.md) | 应用内更新机制、签名校验、线上核验与故障排查 |
| [docs/RELEASE.md](docs/RELEASE.md) | 维护者四平台打包、离线合集与正式发布流程 |
| [docs/VALIDATION.md](docs/VALIDATION.md) | 各版本回归测试、性能基准与验收记录 |
| [skills/mynote/SKILL.md](skills/mynote/SKILL.md) | AI Agent Skill 源模板 |
