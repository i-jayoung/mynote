# MyNote

一个 **100% 纯 Rust** 编写的暗色系桌面端 Markdown 笔记应用 —— 基于 Zed 的 **GPUI** 原生 GPU 渲染引擎（零 WebView、无 Node/Electron），支持本地 `.md` 自定义存储位置、多级文件夹与标签管理、全局快捷键、原生 GPU 交互动画，以及开箱即用的 **本地 HTTP API**、**MCP Server** 与 **AI Skill**。

## 安装与更新

**已有 v0.3.10 或更高版本**，点击左下角版本号，选择「检查更新」。也可以从「设置 → 关于与更新」进入。这里能开启自动检查、自动下载和 Windows 退出时安装。用户不需要安装编译工具或下载源码。

**首次安装或从更早版本升级**，请选择对应的 v0.4.0 安装包。安装后可通过「检查更新」获取已发布的新版本。

[Windows x64 安装向导](https://mynote.demoo.org/v1/updates/0.4.0/MyNote-0.4.0-windows-x64-Setup.exe) · [Mac Apple Silicon](https://mynote.demoo.org/v1/updates/0.4.0/MyNote-0.4.0-macos-arm64.pkg) · [Mac Intel](https://mynote.demoo.org/v1/updates/0.4.0/MyNote-0.4.0-macos-x86_64.pkg)

更新清单使用 Ed25519 签名。本版安装包尚无 Windows 代码签名和 Apple 签名、公证。详见[安装步骤](#安装桌面版)和[更新说明与故障排查](docs/UPDATES.md)。

## v0.4.5 日常构建

[在 GitHub Actions 下载日常包](https://github.com/i-jayoung/mynote/actions/runs/49364451567) · [查看全部日常构建](https://github.com/i-jayoung/mynote/actions/workflows/build-daily.yml)

登录 GitHub 后，在任务页的 **Artifacts** 区域选择 `mynote-windows-x64` 或 `mynote-macos-arm64`。解压外层归档后，可选安装向导或单独解压便携 ZIP。日常包有保留期限，应用内更新渠道仍为 v0.4.0。

- 修复加密桌面卡片展开时密码面板重复淡入的问题，避免后台刷新打断展开和拖动。
- 中文组词下划线对齐当前输入位置。打字机模式下移到正文右边缘可显示和拖动滚动条。
- 关联笔记各分组使用独立图标，区分文内链接、反向链接、相关笔记和重复正文。
- 完整构建支持 Windows x64、Windows ARM64、Mac Intel 和 Mac Apple Silicon 四种目标，日常构建只打包上述两种常用版本。
- 正文 `[[收件箱/zerotier]]` 可单击跳转；Alt / Option 单击编辑，Ctrl / ⌘ 单击或中键保留目标标签。失效链接可在右侧修复。
- 关联笔记与正文并排，附件和版本历史弹窗同尺寸。修复打字机模式滚动闪退，完善滚动条与加密笔记删除保护。

[历次更新](docs/CHANGELOG.md) · [工作区与升级指南](docs/V0.4.0.md)

## 账号与同步

默认同步服务为 [mynote.demoo.org](https://mynote.demoo.org/v1/health)，只允许已有账号登录。公开源码不提供公共注册。切换服务地址后请重新登录。客户端不会将其他地址的凭据和缓存传到新地址。

不登录就使用本地 Markdown 笔记。打开 **设置 → 账号与同步**，输入用户名和密码即可进入云端空间。登录后自动同步，退出后返回原来的本地目录。原本地笔记不会被自动上传。

管理员登录后可以创建独立账号。需要额外保护时，右键单独加密笔记。详见 [使用说明](docs/SECURITY.md)、[部署与维护](docs/CLOUD_DEPLOYMENT.md) 和 [同步协议](docs/SYNC_PROTOCOL.md)。

## 核心特性

- **原生 GPU 渲染（零 WebView）**：基于 `gpui` + `gpui-component`，DirectX 原生渲染，自带暗色系原生滚动条与流畅 `ease_out_cubic` 过渡动画。
- **普通库本地 `.md` 存储**：YAML Frontmatter + 标准 Markdown，原子写入、外部编辑自动监听刷新、原生文件夹选择器随时切换库位置，删除优先进库内回收站。
- **完整组织能力**：
  - 多级嵌套文件夹（新建、新建子文件夹、重命名、删除）
  - 标签完整增删改（单篇添加/移除 + 跨库全局重命名/删除）
  - 笔记列表右键上下文菜单（打开、置顶笔记、快捷移动文件夹、删除等，本地模式可复制路径和在文件管理器中定位）
  - 所有删除操作均带二次确认弹窗
- **Markdown 编辑与预览**：**编辑 / 分栏 / 预览** 三模式切换、快捷格式工具栏、GFM 表格、任务清单、`syntect` 代码块语法高亮、引用与链接。
- **AI 与自动化**支持本地 HTTP REST API、SSE、Stdio 和 HTTP MCP Server（工具、Resources、Prompts），也可一键安装 AI Skill。

## 备份与恢复

打开 **设置 → 备份与恢复**。每次使用一个目标，切换平台会保留各平台参数。v0.4.0 为新快照增加库标识，按库列出和清理快照。旧快照请保留并核对来源。

| 目标 | 需要填写的内容 |
|---|---|
| 本地目录或同步盘 | 选择笔记库以外的可写文件夹，支持移动硬盘和同步盘本地目录。 |
| WebDAV | 服务器地址、账号、应用密码和远端目录。群晖和 Alist 的预设地址需要替换成自己的域名。 |
| S3 兼容存储 | Endpoint、Bucket、Region、Access Key、Secret Key 和目录前缀。根据服务商选择路径式或虚拟主机式寻址。 |
| GitHub 或 Gitee | 填写已有私有仓库的 `用户名/仓库名`、已有分支、可读写仓库内容的 Token 和目录。应用通过 API 提交快照，无需安装 Git。 |
| 同步云端 | 选择已关联的笔记库，使用与增量同步独立的私有 R2 桶。 |

1. 点击 **测试连接**。本地、WebDAV 和 S3 会写入并删除临时文件。Git 检查仓库可见性和可用的权限信息，首次提交时才能验证分支写入权限。
2. 选择 **关闭定时、每小时、每 6 小时或每天**，独立设置是否在关闭到托盘或退出时备份。点击 **保存设置**。定时检查仅在应用运行时生效，包括托盘运行。首次到期会自动执行，内容无变化时跳过。
3. 点击 **立即备份** 可保存设置并强制创建一份快照。成功后默认保留最近 10 份。Git 只从当前分支移除旧 ZIP，提交历史仍会占用空间。
4. 在 **历史快照** 选择版本，或通过 **恢复本地 ZIP** 选择 MyNote 生成的文件。恢复前请暂停外部编辑及同步，确认后应用会校验清单和 SHA-256 摘要，再保存恢复前快照。Windows 上可从 `%APPDATA%\mynote\rollback-backups` 选择该快照回滚。该目录独立于自动清理，请按需管理。

快照包含 Markdown、目录结构、`assets/` 和可选的 `.trash/`。未包含回收站的快照在恢复时保留现有回收站。请只恢复可信来源的 MyNote v2 文件，校验摘要无法验证发送者身份。普通库的本地 ZIP 备份采用临时文件流式写入。远端传输、恢复和安全库快照仍可能需要整包内存，大型附件库也受服务商单文件大小限制。

**隐私提示**  ZIP 未做整包加密。加密笔记的正文保留磁盘密文，文件名、标题、附件与普通笔记仍可读取。Windows 通过 DPAPI 保护 API 与备份凭据，macOS 使用本机密钥文件加密，配置文件保存凭据引用。安全库固定使用加密 .mnbak。请保护本地配置，远端优先使用 HTTPS 和专用凭据。

## 快捷键

在主窗口和悬浮便签的输入框中，按 `Tab` 前进、`Shift + Tab` 返回。打开弹窗后，焦点在弹窗内循环。笔记正文、便签正文和快速记录使用这两个键增加和减少缩进。快捷键设置保留这两个按键，原有冲突项恢复默认值。

| 功能 | Windows / Linux | macOS | 范围 |
|---|---|---|---|
| 全局快速记录 | `Alt + Q` | `⌃⌥Q` | 全局 |
| 全局唤醒主窗口 | `Alt + E` | `⌃⌥E` | 全局 |
| 新建笔记 | `Ctrl + N` | `⌘N` | 应用内 |
| 命令面板与全局搜索 | `Ctrl + K` | `⌘K` | 应用内 |
| 切换编辑 / 分栏 / 预览 | `Ctrl + E` | `⌘E` | 应用内 |
| 专注模式 | `Ctrl + \` | `⌘\` | 应用内 |
| 上一条 / 下一条笔记 | `Alt + ↑` / `Alt + ↓` | `⌥↑` / `⌥↓` | 应用内 |
| 立即保存 | `Ctrl + S` | `⌘S` | 应用内 |
| 加密 / 锁定当前笔记 | `Ctrl + Shift + S` | `⇧⌘S` | 应用内 |
| 打开设置 | `Ctrl + ,` | `⌘,` | 应用内 |
| 关闭弹窗 / 退出专注模式 | `Esc` | `Esc` | 应用内 |

## 安装桌面版

请先保存笔记并完全退出旧版，包括托盘或菜单栏中的实例。首次从便携版迁移时保留原库备份，不要将程序安装到笔记目录。安装完成后可在左下角核对三段版本号，本地 API 端口仍可在设置中查看。

- Windows x64 / ARM64 双击对应架构的 `MyNote-<版本>-windows-<架构>-Setup.exe`，按中文向导选择安装位置和桌面快捷方式。默认安装到当前用户的 `%LOCALAPPDATA%\Programs\MyNote`。后续版本使用同一安装标识，可直接覆盖升级。卸载请用 Windows 的“已安装的应用”，笔记和个人设置会保留。
- macOS 使用对应芯片的 `MyNote-<版本>-macos-<架构>.pkg`，按系统安装器提示授权，完成后从“应用程序”打开 MyNote。应用包内含 MCP，无须手动拖放。Apple Silicon 和 Intel 安装包分别构建。
- 便携版：完整解压对应 ZIP，保留整个文件夹，运行 `mynote.exe` 或 `MyNote.app`。免安装不等于将数据保存在程序旁；设置、系统凭据和笔记库仍沿用原路径。升级时请退出主程序与 MCP，再解压到新目录。
- 原来指向便携版的第三方 MCP 配置需要在新版本的设置中重新生成。不要把可执行文件从安装目录单独移走。

## 开发与发布

维护者先更新版本、更新记录并推送 `main`。一般用户只需上方下载入口。

| 入口 | 作用 |
| --- | --- |
| [Build-Daily.cmd](Build-Daily.cmd) | 日常构建 Windows x64 和 Mac Apple Silicon 的安装版、便携版与离线合集，不发布 |
| [Build-All.cmd](Build-All.cmd) | 只构建、校验并生成四平台八个独立包及离线合集，不发布 |
| [Publish-All.cmd](Publish-All.cmd) | 可信发布机确认后推送版本标签、构建、上传草稿、签署清单、分发并回读，最后公开 GitHub Release |

准备环境、输出目录及重试步骤见[桌面发布指南](docs/RELEASE.md)。

本地开发调试可使用 `cargo run -p mynote`。

## 进阶文档

- 架构与代码模块说明：[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- 本地 HTTP API、MCP 与 AI Skill 完整文档：[docs/API_AND_MCP.md](docs/API_AND_MCP.md)
- AI Skill 模板：[skills/mynote/SKILL.md](skills/mynote/SKILL.md)
