# 桌面发布指南

普通用户下载安装见 [README 下载入口](../README.md#下载与安装) 与 [更新说明](UPDATES.md)。本文面向项目维护者，所有命令均在仓库根目录执行。

## 选择构建范围

| 任务 | Windows 双击入口 | 命令行 |
| --- | --- | --- |
| 日常使用（仅构建 Windows x64 与 Mac ARM64） | `Build-Daily.cmd` | `python -I -X utf8 -u scripts/build_all.py --daily` |
| 全量四平台打包并生成离线合集（不发布） | `Build-All.cmd` | `python -I -X utf8 -u scripts/build_all.py` |
| 正式构建、签名发布线上与 GitHub Release | `Publish-All.cmd`（确认 `Y`） | `python -I -X utf8 -u scripts/build_all.py --publish` |

前置要求：安装 Python 3.11+、Git 与 GitHub CLI，完成一次 `gh auth login` 并确认仓库与 Actions 写权限。正式发布还需配置下方 Windows 发布机环境与 GitHub Release 写权限。脚本不会自动提交改动，也不会上传未提交的本地文件。

### 日常构建

提交并推送 `main` 后运行 `Build-Daily.cmd`。产物输出到 `dist/daily/v<版本>/<构建编号>/`，包含 Windows x64 与 Mac Apple Silicon 的安装版、便携版、校验文件与离线合集。默认在 Intel Mac 上交叉编译 Apple Silicon，命令行追加 `--native` 可请求原生 ARM64 构建机。日常构建不打标签、不签署更新清单、不影响生产渠道。

### 正式发布流程

**V0.6.4、V0.6.5 和 V0.6.6 仅发布 Windows x64 和 macOS Apple Silicon。** 这三个标签的构建矩阵与 `scripts/release-targets.json` 对应，包含两份归档、四个独立包和一个 `Desktop` 合集。加上同名校验文件，GitHub Release 共 10 项。更新清单仅列出这四个包。Windows ARM64 与 Intel Mac 仍可从 README 下载 V0.6.3。其他正式版沿用下方默认流程。

1. 更新根目录 `Cargo.toml` 的 `[workspace.package].version`、`Cargo.lock` 及 [CHANGELOG.md](CHANGELOG.md) 中的 `## VX.Y.Z` 小节（UTF-8 纯文本，1 至 2000 字符）。
2. 运行测试与静态检查，提交并推送到 `origin/main`，确保工作区完全干净。线上 Worker `0.4.4+` 已包含四平台八类包下载白名单；只要文件名规则不变，普通桌面发版无需重新部署 Worker。
3. 在可信 Windows 发布机运行 `Publish-All.cmd`（或命令行加 `--publish`）。脚本在确认本地 `main` 与远端一致后创建并推送 `vX.Y.Z` 标签，并只接受该标签触发的 `Build Desktop Installers` 构建。
4. 构建完成后，脚本核对四份归档的提交 SHA、文件摘要、PE/Mach-O 架构与便携标记，组装离线合集；将全部 18 个文件上传至 GitHub Release 草稿并核对远端摘要；接着签名并上传八个包与清单至 Cloudflare R2 `mynote-updates` 桶；通过客户端生产域名回读核验全部八个文件与 Ed25519 签名后切换 `latest.json`，最后将 GitHub Release 公开为 Latest。

### 发布前检查

- 核对 [README 下载表](../README.md#下载与安装) 中的八个文件名和版本。安装器、便携包和 macOS 应用都随附 `docs/GUIDE.md`。改名时同步维护 `scripts/windows.iss`、`scripts/Build-Windows.ps1` 和 `scripts/build-macos.sh`。
- Git 标签只触发构建。发布完成后检查 GitHub 最新公开 Release 有 18 个文件，再运行下文的只读校验，确认签名清单与八个实际下载一致。服务健康检查中的版本只代表 Worker。
- 标签推送后若需修改桌面代码，创建新版本并重新构建。保留旧标签供追溯。

## 产物清单

每次正式构建独立输出至 `dist/v<版本>/<构建编号>/`（下表省略 `MyNote-<版本>-` 前缀）：

| 系统与架构 | 安装向导 | 免安装便携版 |
| --- | --- | --- |
| Windows Intel / AMD 64 位 | `windows-x64-Setup.exe` | `windows-x64-portable.zip` |
| Windows ARM64 | `windows-arm64-Setup.exe` | `windows-arm64-portable.zip` |
| Mac Intel（x86_64） | `macos-x86_64.pkg` | `macos-x86_64-portable.zip` |
| Mac Apple Silicon（ARM64） | `macos-arm64.pkg` | `macos-arm64-portable.zip` |

每个独立包均附带同名 `.sha256`。同时生成离线合集 `MyNote-<版本>-All-<提交前8位>-<构建编号>.zip` 及其 `.sha256`。完整解压后双击 `Install-Windows.cmd` 或 `Install-Mac.command` 可自动识别架构、核对校验值并启动安装向导。所有包均包含 `MyNote`、`mynote-mcp` 与内置文档，不包含个人笔记或凭据。

## 重试与恢复

- **GitHub 构建机排队或容量取消**：关闭终端后重跑同一入口即可自动接续；遇到明确的 Runner 容量取消时，脚本自动仅重试失败任务（最多 5 轮）。源码报错请修正后升级版本号，严禁覆盖已发布标签。
- **下载中断**：重跑自动复用已校验通过的本地归档缓存；任意文件缺失、损坏、架构或提交不匹配均不会切换线上版本。
- **版本保留策略**：线上 `mynote-updates` 桶保留当前版本及最近 3 个历史版本，自动清理更早版本。修复线上问题请升级版本号，禁止降级或替换同名已发布包。
- **重打包历史标签**：`python -I -X utf8 -u scripts/build_all.py --tag v0.4.3`（仅打包，不发布）。
- **只读验证线上状态**（无需私钥）：`node scripts/publish-updates.mjs verify 0.5.8`。

## 手工发布备用入口

如需在外部环境完成平台代码签名或 Apple 公证，先将最终签名后的八个包和同名 `.sha256` 放入同一目录，再执行：

```powershell
./scripts/Release-Desktop.ps1 -Version 0.5.8 -PackageDir dist/verified
./scripts/Release-Desktop.ps1 -Version 0.5.8 -PackageDir dist/verified -Notes target/notes-0.5.8.txt -Publish
node scripts/publish-updates.mjs verify 0.5.8
```

手工模式不替代 GitHub 来源校验，也不会自动创建或公开 GitHub Release。

## 发布机配置

- 安装 PowerShell 7.4+、Node.js 22.23+、Python 3.11+、curl、Git 与 GitHub CLI，确认 `gh auth status` 有效。
- 在仓库根目录运行 `npm ci --prefix crates/mynote-cloud`，并使用其中的 `cf` CLI 登录具备 `mynote-updates` 桶权限的 Cloudflare 账户。
- 默认发布脚本从当前 Windows 账户 DPAPI 保护的 `%LOCALAPPDATA%\MyNote-Release\desktop-ed25519.dpapi` 解封 Ed25519 私钥并通过标准输入交给 Node。私钥仅存放于可信发布机并做好离线安全备份，严禁提交至仓库或 CI。
- `cf` CLI 路径适用于单发布机；如需多机并发条件写入保护，请改用 [S3 条件写入方式](UPDATES.md#s3-条件写入发布方式备用)。

## 版本号规范

根目录 `Cargo.toml` 的 `[workspace.package].version` 是唯一版本源。修改后运行 `cargo check --workspace --offline` 同步 `Cargo.lock`（缺依赖时去掉 `--offline`）。

支持 `x.y.z-alpha.N`、`x.y.z-beta.N`、`x.y.z-rc.N` 与正式版 `x.y.z`（主版本 0–98，次版本/修订号 0–99，预发布序号 1–32）。应用左下角与安装向导标题显示三段版本号（如 `V0.5.8`），API、MCP、系统安装记录与产物文件名保留完整版本字符串。

- **Windows**：文件版本为 `x.y.z.rank`（alpha / beta / rc 分别自 1 / 33 / 65 起算，正式版为 99）。
- **macOS**：`CFBundleShortVersionString` 为三段版本，`CFBundleVersion` 为 `(100x + y + 1).z.rank`。

## 本地独立构建脚本

### Windows（x64 / ARM64）

在安装了 Rust MSVC 工具链、Windows SDK、PowerShell 7.2+ 与 Inno Setup 7（含 `ChineseSimplified.isl`）的机器执行：

```powershell
./scripts/Build-Windows.ps1
```

隔离回归测试（不启动桌面应用，验证安装、升级、降级拦截、修复与卸载保留用户文件）：

```powershell
$version = (cargo pkgid --locked -p mynote).Split('@')[-1]
./scripts/Test-WindowsInstaller.ps1 -Installer "dist/MyNote-$version-windows-x64-Setup.exe"
```

### macOS（Apple Silicon / Intel）

在安装了 Rust 与 Xcode Command Line Tools 的 Mac 执行 `bash scripts/build-macos.sh`（可显式传入 `arm64` 或 `x86_64`）。未配置签名环境变量时仅进行本地 ad-hoc 签名；启用开发者签名与公证时配置：

| 环境变量 | 用途 |
| --- | --- |
| `MYNOTE_APP_SIGN` | Developer ID Application 证书身份 |
| `MYNOTE_INSTALLER_SIGN` | Developer ID Installer 证书身份 |
| `MYNOTE_NOTARY_PROFILE` | `notarytool` 钥匙串配置名（启用公证提交、装订与验证） |
