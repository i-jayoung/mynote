# 桌面发布指南

用户安装和更新见[下载页](../README.md#安装与更新)和[更新说明](UPDATES.md)。以下步骤面向维护者。所有命令均在仓库根目录执行。

## 选择构建范围

| 任务 | Windows 双击 | 命令行 |
| --- | --- | --- |
| 日常使用，只打 Windows x64 和 Mac ARM64 | `Build-Daily.cmd` | `python -I -X utf8 -u scripts/build_all.py --daily` |
| 只打包，不上传生产 | `Build-All.cmd` | `python -I -X utf8 -u scripts/build_all.py` |
| 构建并正式分发 | `Publish-All.cmd`，确认 Y | `python -I -X utf8 -u scripts/build_all.py --publish` |

安装 Python 3.11+、Git 和 GitHub CLI，执行一次 `gh auth login`，核对仓库及 Actions 写权限。发布还需下方的 Windows 发布机配置和 GitHub Release 写权限。构建脚本不自动提交任何文件，也不会把本地未提交内容上传。

### 日常构建

提交并推送 main 后双击 `Build-Daily.cmd`。输出到 `dist/daily/v版本/构建编号/`，包含两个安装向导、两个便携包、校验文件和双平台离线合集。默认在 Intel Mac 交叉编译 Apple Silicon，命令行追加 `--native` 可请求原生机器。日常构建不打版本标签、不签署更新清单、不修改生产下载。只需补建一个平台时，在 Actions 的 Daily desktop packages 里选择对应的 platform，下载该任务的归档。

### 正式发布

1. 更新根目录 Cargo.toml 的工作区版本、Cargo.lock 及 [CHANGELOG.md](CHANGELOG.md) 的 `## VX.Y.Z` 小节。版本说明使用 UTF-8，最多 2000 个字符。
2. 提交并推送到 main，确保工作区干净。首次分发 v0.4.4 要先按[部署指南](CLOUD_DEPLOYMENT.md)更新 Worker 的下载白名单；普通桌面发布不要重部署同步服务。
3. 选择一个入口。打包模式复用相同提交的已验证产物；没有产物时触发手动构建。发布模式只在本地 main 与远端一致时推送版本标签，并且只接受该标签触发的构建。提交仅改动本指南等打包工具时可复用原标签，不允许把不同桌面代码当成同一正式版本。
4. 发布机先核对归档与成品，上传 18 个文件到 GitHub 草稿，核对远端摘要，再签名上传。八个文件均通过客户端域名回读后才切换最新版。再次核对签名和全部下载后公开 GitHub Release。只有 ZIP 合集、合集校验文件及各单包的校验文件不进入更新桶。

## 产物清单

每次构建独立存放于 `dist/v版本/构建编号/`。下表省略 `MyNote-版本-` 前缀。两种 Windows 的主程序、MCP 分别按 PE 架构校验，Inno Setup 使用兼容加载器。两个 Mac 包用 lipo 检查架构。

| 系统 | 安装向导 | 便携版 |
| --- | --- | --- |
| Windows Intel / AMD 64 位 | windows-x64-Setup.exe | windows-x64-portable.zip |
| Windows ARM64 | windows-arm64-Setup.exe | windows-arm64-portable.zip |
| Mac Intel | macos-x86_64.pkg | macos-x86_64-portable.zip |
| Mac Apple Silicon | macos-arm64.pkg | macos-arm64-portable.zip |

每个包附有 `.sha256`。额外生成 `MyNote-版本-All-提交前八位-构建编号.zip` 和摘要。完整解压后双击 `Install-Windows.cmd` 或 `Install-Mac.command` 自动选择并校验安装包。需要便携版时不要运行安装引导，另行解压对应 ZIP。安装与便携版均含 MyNote、MCP 和文档，不包含个人配置。

## 重试与恢复

- GitHub 排队：可关闭终端再打开同一入口。遇到明确的构建机容量取消，脚本只重试失败任务，最多五轮。其他异常检查 Actions 日志，修正源码后使用新版本。不得重打已发布标签。
- 手动构建默认可用 Intel Mac 交叉构建 ARM64；新任务可加 `--native`。交叉构建的测试运行在主机，不代替 ARM64 真机验证。版本标签默认使用原生主机。
- 下载断开：重跑会复用摘要正确的归档。文件缺失、损坏、架构错误、提交不匹配时不会切换线上版本。已发布的同名包不覆盖。若生产已切换但 GitHub 仍为草稿，使用相同产物重试，先核对线上清单。
- 生产保留当前版及最近三个历史版本。修复已发布问题时升版本号，不把旧版本号改回最新版。勿删除用户笔记、配置、历史库、签名密钥和兼容性样本。
- 打包旧版：`python -I -X utf8 -u scripts/build_all.py --tag v0.4.3`。v0.4.3 及以前的三个安装包沿用旧清单格式，不伪造缺失的便携版。
- 只验证生产：`node scripts/publish-updates.mjs verify 0.4.4`。此命令不需要私钥。

## 手工发布备用入口

若需外部平台签名和公证，先在可信原生环境完成，重新生成最终文件摘要。将八个包和同名 `.sha256` 放在一个目录中。以下手工模式不代替 GitHub 来源校验，也不会自动发布 GitHub Release。

```powershell
./scripts/Release-Desktop.ps1 -Version 0.4.4 -PackageDir dist/verified
./scripts/Release-Desktop.ps1 -Version 0.4.4 -PackageDir dist/verified -Notes target/notes-0.4.4.txt -Publish
node scripts/publish-updates.mjs verify 0.4.4
```

## 发布机配置

- 安装 PowerShell 7.4+、Node.js 22.23+、curl、Git 和 GitHub CLI。运行 `gh auth status`，确保可读取仓库 Actions。若在另一台机器打了标签，先执行 `git fetch origin --tags`。
- 在仓库根目录执行 `npm ci --prefix crates/mynote-cloud`。使用该目录里的 cf CLI 登录有权管理 `mynote-updates` 的 Cloudflare 账户。脚本只操作该桶的 `desktop/` 路径。桶和路由已配置时，普通桌面版本不需要部署 Worker。
- 默认脚本使用当前 Windows 账户保护的 `%LOCALAPPDATA%\MyNote-Release\desktop-ed25519.dpapi`，通过标准输入交给 Node。正式私钥只放在可信发布机并单独做安全备份，不放入仓库、Worker 或普通构建任务。详见[签名和环境配置](UPDATES.md)。
- cf CLI 路径只适合单一发布者。脚本写入前复查 ETag，无法原子地阻止另一台机器同时写入。需要并发保护时，请使用[带条件写入的 S3 发布方式](UPDATES.md)。
- 当前 Actions 工作流未配置 Windows 代码签名证书及 Apple 签名与公证。Ed25519 保护更新清单和安装包摘要，操作系统仍可能提示未知发布者。需要平台签名时，使用下方的原生打包流程和 `-PackageDir` 发布最终文件。

## 版本管理

根目录 Cargo.toml 的 `[workspace.package].version` 是产品版本的唯一来源。修改后在仓库根目录执行 `cargo check --workspace --offline` 更新锁文件，缺少依赖时去掉离线参数。随版本一并保存 Cargo.lock。各 crate 继承版本。应用左下角和安装向导标题只显示三段版本号，例如 V0.3.0。API、MCP、安装记录和产物文件名保留预发布序号，便于区分不同构建。带更新功能的已安装客户端可以在应用中升级。

使用 `x.y.z-alpha.N`、`x.y.z-beta.N`、`x.y.z-rc.N` 或 `x.y.z`。预发布序号 N 的范围是 1 至 32，主版本 0 至 98，次版本和修订号 0 至 99。不要重复使用已分发的版本号。

- Windows 产品版本保留完整后缀。文件版本为 `x.y.z.rank`，alpha、beta、rc 分别从 1、33、65 起算，正式版为 99。
- macOS 的 CFBundleShortVersionString 使用三段产品版本。CFBundleVersion 和安装组件内部版本使用 `(100x + y + 1).z.rank`。系统安装器标题和应用左下角使用相同的三段版本号。
- 两个平台都从同一份 Rust 函数取得数值版本，使用应用内现有的图标渲染器生成多尺寸图标。产品 ID 和 Windows AppId 在常规更新中保持固定。

## Windows x64 与 ARM64

在安装 Rust MSVC、Windows SDK、PowerShell 7.2+ 和 [Inno Setup 7](https://jrsoftware.org/isdl.php) 的 Windows 电脑执行以下命令。Inno 需包含 ChineseSimplified.isl。开发机可使用仓库 target 下的本地编译器，也可以设置 `ISCC_PATH` 指向 ISCC.exe。

```powershell
./scripts/Build-Windows.ps1
```

脚本校验版本顺序，执行工作区测试、Release 编译，检查两个 PE 和安装器的版本并写入 SHA-256。使用与目标相同的 MSVC Rust 工具链，检测主程序和 MCP 的机器码。建议在同步目录以外设置 CARGO_TARGET_DIR，避免同步软件干扰链接。当前发布渠道仅签署更新清单。

在未安装 MyNote 的干净测试账号中可运行回归脚本。它在 target 下生成独立测试目录和低版本测试包，检验注册记录、程序摘要、重装、降级拦截和保留用户文件。不会启动桌面应用。请勿分发测试目录里的产物。

```powershell
$version = (cargo pkgid --locked -p mynote).Split('@')[-1]
./scripts/Test-WindowsInstaller.ps1 -Installer "dist/MyNote-$version-windows-x64-Setup.exe"
```

## macOS

在安装 Rust、Xcode 及其命令行工具的 Mac 运行 `bash scripts/build-macos.sh`。脚本按本机架构构建，Apple Silicon 和 Intel 分开打包。请使用与当前架构一致的原生工具链。脚本执行版本测试和工作区测试，在临时目录准备应用、图标与 MCP，运行 pkgbuild 和 productbuild，展开成品对比两个程序。将通过检查的 .pkg、便携 ZIP 和对应摘要放入 dist。

未配置证书时只有本地临时签名，用户可能看到系统警告。启用开发者签名与公证时，配置以下环境变量并重新打包。签名身份和公证凭据需预先保存在构建机钥匙串，勿把密钥写入仓库。

| 环境变量 | 用途 |
| --- | --- |
| MYNOTE_APP_SIGN | Developer ID Application 身份 |
| MYNOTE_INSTALLER_SIGN | Developer ID Installer 身份 |
| MYNOTE_NOTARY_PROFILE | notarytool 钥匙串配置名，启用提交、公证票据装订与验证 |

参考 [Apple 的 macOS 软件分发说明](https://developer.apple.com/documentation/xcode/packaging-mac-software-for-distribution)。请在干净系统验证首次安装、升级、旧版拒绝或跳过、退出提示、钥匙串访问、锁屏及 MCP。旧版手工放置在其他目录的副本不会自动移除。程序文件夹不用于存储笔记，整包升级会替换应用内容。
