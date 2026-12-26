<p align="center">
  <img src="crates/mynote-app/assets/mynote-logo.svg" width="76" height="76" alt="">
</p>

# MyNote

MyNote 是一款面向 Windows 和 macOS 的原生 Markdown 笔记应用。选一个本地文件夹就能开始写，已有的 `.md` 文件可以直接打开。你也可以登录加密云空间，在不同设备间同步笔记。

[下载安装](#下载与安装) · [使用指南](docs/GUIDE.md) · [更新记录](docs/CHANGELOG.md) · [接入 MCP](docs/API_AND_MCP.md) · [MIT 许可](LICENSE)

## 下载与安装

**桌面版 v0.7.3**　[GitHub Release 与 SHA-256 校验文件](https://github.com/i-jayoung/mynote/releases/tag/v0.7.3) · [查看最新公开版本](https://github.com/i-jayoung/mynote/releases/latest)

已安装 v0.3.10 或更高版本时，打开 **设置 → 关于与更新 → 检查更新** 即可。首次安装按设备选择一行。

| 设备 | 安装版 | 便携版 |
| --- | --- | --- |
| **Windows x64**（Intel / AMD 64 位） | [下载 EXE](https://mynote.demoo.org/v1/updates/0.7.3/MyNote-0.7.3-windows-x64-Setup.exe) | [下载 ZIP](https://mynote.demoo.org/v1/updates/0.7.3/MyNote-0.7.3-windows-x64-portable.zip) |
| **Windows ARM64**（v0.6.3） | [下载 EXE](https://mynote.demoo.org/v1/updates/0.6.3/MyNote-0.6.3-windows-arm64-Setup.exe) | [下载 ZIP](https://mynote.demoo.org/v1/updates/0.6.3/MyNote-0.6.3-windows-arm64-portable.zip) |
| **macOS Apple Silicon**（M 系列） | [下载 PKG](https://mynote.demoo.org/v1/updates/0.7.3/MyNote-0.7.3-macos-arm64.pkg) | [下载 ZIP](https://mynote.demoo.org/v1/updates/0.7.3/MyNote-0.7.3-macos-arm64-portable.zip) |
| **macOS Intel**（x86_64）（v0.6.3） | [下载 PKG](https://mynote.demoo.org/v1/updates/0.6.3/MyNote-0.6.3-macos-x86_64.pkg) | [下载 ZIP](https://mynote.demoo.org/v1/updates/0.6.3/MyNote-0.6.3-macos-x86_64-portable.zip) |

- **Windows** 运行 `Setup.exe`。多数 Intel 和 AMD 电脑请选择 x64。
- **macOS** 在「关于本机」查看芯片，M 系列选择 Apple Silicon，运行 `.pkg` 安装。
- **便携版** 完整解压到新目录，保留 `MyNote.portable` 或完整的 `MyNote.app`。程序沿用当前用户的配置。请把笔记库放在程序目录之外。
- **离线安装** 在 GitHub Release 下载带 `Desktop` 的合集，完整解压后运行 `Install-Windows.cmd` 或 `Install-Mac.command`。本版合集仅含 Windows x64 和 macOS Apple Silicon。

手动升级前先保存笔记，退出托盘或菜单栏中的 MyNote 和独立 MCP 进程。应用内更新会验证 Ed25519 签名及文件摘要。当前安装包尚无 Windows Authenticode 签名和 Apple Developer ID 签名及公证，系统可能提示未知发布者。请核对下载来源，详见[更新与排错](docs/UPDATES.md)。

## 从一篇笔记开始

每条待办右侧都显示图钉，点击即可加入[桌面待办卡片](docs/GUIDE.md#桌面待办卡片)。左下角的[同步状态](docs/GUIDE.md#识别来源与同步状态)会保留上次结果，空闲检查时不再反复显示「同步中」。

1. **打开笔记库。** 无需登录。新库的快速记录会进入「默认文件夹」。旧库若只存在「收件箱」，界面会显示新名称，磁盘路径和已有链接保持原样。
2. **写下今天的计划。** 打开今日笔记，试着写入下面几行。用 `Ctrl + E` 切换编辑、分栏与预览。
3. **回到工作现场。** 在「待办事项」点一条笔记任务，编辑器会定位并高亮对应行。勾选会修改原文，删除笔记任务也会删除对应行。想单独管理一件事，可选「＋新增待办」。

```markdown
# 周会
和 [[产品路线图]] 对齐下周的目标。

- [ ] 整理用户反馈
- [x] 发出会议邀请
```

独立待办保存于库根目录的 `_mynote_todos.md`。请保留文件和行尾元数据，多设备使用时先升级所有客户端。

## 写作和整理

| 场景 | 用法 |
| --- | --- |
| 连续写作 | 中文拼音选词和英文输入共用平滑光标，文字在原位渐显。打字机模式可让编辑行跟随视口中央。滚动条在滚动时淡入，静止后淡出 |
| 阅读长文 | 用大纲跳转，用关联笔记追踪双向链接。预览支持表格、脚注、代码、常用 HTML 文字样式、折叠内容、进度条和 Mermaid 图 |
| 管理标签页 | 单击笔记临时预览，双击保留。按 `Esc` 回到新标签页，已有空白页时直接复用 |
| 批量整理 | 右键进入多选，Shift 连选。逐层展开目录，每层可以独立滚动，也可搜索标签。取消最后一项勾选即退出 |
| 全局快捷键 | Windows 按住 `Ctrl + Alt`，macOS 按住 `Control + Option`，再按 `N` 新建笔记、`Q` 快速记录、`W` 唤起桌面卡片、`E` 显示或隐藏主窗口、`K` 打开命令面板搜索 |

更多操作见[快捷键与使用指南](docs/GUIDE.md#默认快捷键)。

## 数据放在哪里

- **本地库** 直接使用你选择的目录。普通 Markdown 和附件可被具有文件权限的程序读取。本机历史、草稿和工作区按库保存。
- **加密云空间** 登录后切换到独立的账号空间。请先确认当前空间，再导入内容。同步会传播修改和删除，建议另外保留可恢复的备份。
- **备份** 可选本地目录、WebDAV、S3、GitHub、Gitee 等。普通库 ZIP 内的普通笔记和附件是明文，安全库使用加密快照。详见[安全与恢复](docs/SECURITY.md)。
- **AI 与自动化**　本地库与已登录的云端空间均支持完整的本机 HTTP API、Streamable HTTP MCP、Stdio MCP 与独立待办/归档读写，且各空间凭据相互隔离、受应用锁保护。云端全库 Stdio 配置在桌面端关闭或锁定时，`create_note` 会自动降级为调用端加密云端投递。各空间 HTTP API 默认关闭。[查看配置示例](docs/API_AND_MCP.md)

## 从源码运行

桌面端使用 Rust 和 GPUI。准备 Rust 工具链和本机平台编译工具后，在仓库根目录执行以下命令。运行开发版前先退出已安装的 MyNote，建议用临时库试用。

```sh
cargo run --locked -p mynote
cargo test --workspace --locked
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

| 需要了解 | 文档 |
| --- | --- |
| 桌面端、核心库与服务如何协作 | [架构与代码目录](docs/ARCHITECTURE.md) · [同步协议](docs/SYNC_PROTOCOL.md) |
| 如何检查改动和复测性能 | [验证记录与测试命令](docs/VALIDATION.md) |
| 如何构建四个平台的安装包 | [桌面打包与发布](docs/RELEASE.md) · [应用内更新](docs/UPDATES.md) |
| 如何维护自建服务 | [Cloudflare 部署与存储](docs/CLOUD_DEPLOYMENT.md) |
