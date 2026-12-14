# 桌面发布指南

已安装 MyNote 的用户请看[检查更新](UPDATES.md)。以下步骤供维护者在仓库根目录执行。以 `0.3.14` 为示例，请换成实际版本。

## 一键生成离线合集

安装 Python 3.11+、Git 和 GitHub CLI，执行一次 `gh auth login`，确保对本仓库有 Actions 写权限。把改动提交并推送至 `main`，保持工作区干净。在 Windows 双击仓库根目录 `Build-All.cmd`，或在任意开发机运行 `python -I -u scripts/build_all.py`。无需在 Windows 安装 Xcode，也不会上传本机未提交文件、创建标签、读取发布私钥或切换生产。

程序按提交 SHA 查找同一工作流的成功构建，或接续进行中的任务。没有可复用构建时，调用 GitHub Actions 在 Windows 上生成安装向导，并在 Intel Mac 构建 Intel 和 Apple Silicon 两套包。后一套使用 `aarch64-apple-darwin` 目标；通过 `lipo` 检查架构和解包比较，并不代表已在 Apple Silicon 上运行。新任务加 `--native` 可改用两台不同架构的 Mac。标签自动构建始终优先使用原生架构。`python -I -u scripts/build_all.py --tag v0.4.3` 可复用历史版本，旧版工作流沿用当时的主机配置。网络中断后重跑可复用已校验的下载。

产物位于 `dist/MyNote-版本-All-提交前八位-构建编号.zip`，旁边有整包 `.sha256`。先核对来源并完整解压。Windows 用户双击 `Install-Windows.cmd`；Mac 用户双击 `Install-Mac.command`，由其选择芯片架构并校验后打开原生安装向导。也可直接使用对应的 `Setup.exe` 或 `.pkg`。所有安装包都包含桌面应用和 MCP。合集内的校验值只能发现文件损坏，不能替代可信发布者签名。合集不是更新清单，不用于自动更新。

## 从修改代码到用户收到更新

### 1. 提交版本并触发打包

先将需要发布的代码提交到 main。把根目录 `Cargo.toml` 中 `[workspace.package]` 的 `version` 改为新版本，更新 README 中的下载地址和版本说明，再执行以下命令。

```powershell
$v = '0.3.14'
if ((git branch --show-current) -ne 'main') { throw '请先切到 main' }
cargo metadata --format-version 1 > $null
if ($LASTEXITCODE -or (cargo pkgid --locked -p mynote) -notlike "*mynote@$v") { throw '版本不匹配' }
git add Cargo.toml Cargo.lock README.md
git diff --cached --stat
git commit -m "Release v$v"
if ($LASTEXITCODE) { throw '请核对版本提交' }
git tag "v$v"
if ($LASTEXITCODE) { throw '标签已存在或创建失败' }
git push --atomic origin main "refs/tags/v$v"
```

在 [Build Desktop Installers](https://github.com/i-jayoung/mynote/actions/workflows/build-desktop.yml) 等待这个标签的三个任务全部成功。Windows x64 和两种 Mac 安装包由 GitHub 自动生成，无需在自己的电脑重复编译。只推送 main、上传 GitHub Release 或重新部署 Worker 都不会切换客户端看见的版本。

### 2. 在发布机执行一次发布

使用当前 Windows 发布账户和 PowerShell 7.4 以上版本。首次配置见下文。发布说明会展示给用户，请用 UTF-8 纯文本，最多 2000 个字符。确认本次分发的安装包符合签名要求后执行。

```powershell
$v = '0.3.14'
New-Item -ItemType Directory -Force target | Out-Null
'修复笔记列表滚动问题。' | Set-Content -Encoding utf8NoBOM "target/notes-$v.txt"
./scripts/Release-Desktop.ps1 -Version $v -Notes "target/notes-$v.txt" -Publish
```

脚本核对 Git 标签、提交、Actions 任务结果、归档摘要、文件名和安装包校验值。随后在本地签名，向生产桶上传三个安装包，逐个从客户端使用的域名下载并检查 SHA-256。全部通过后才写入该版本的记录和 `desktop/latest.json`。最后回读最新清单，保留当前版本和最近三个历史版本。全过程无需启动 MyNote。

省略 `-Publish` 仅下载并校验，文件保存在 `target/desktop-release/v<版本>/`。重试会复用摘要匹配的归档。下载或上传中断后，请用相同文件和说明重新执行。已经上线的版本不能更换安装包或更新说明。要修正内容，请发布更高版本。

### 3. 确认用户能查到

```powershell
node scripts/publish-updates.mjs verify 0.3.14
```

这个命令只读取生产服务，使用仓库里的公钥验签并核对三个安装包的大小与 SHA-256。它不需要私钥或云端登录。旧客户端点击「设置 → 关于与更新 → 检查更新」应能看到新版本，同版本应显示「当前已是最新版本」。

## 已有打包文件时怎样上传

将同一版本的下列六个文件放在一个可信目录中，例如 `dist`。用 `-PackageDir` 跳过 GitHub 下载。若平台签名或公证改变了包内容，请先为最终文件重新生成校验值。

```text
MyNote-0.3.14-windows-x64-Setup.exe
MyNote-0.3.14-windows-x64-Setup.exe.sha256
MyNote-0.3.14-macos-arm64.pkg
MyNote-0.3.14-macos-arm64.pkg.sha256
MyNote-0.3.14-macos-x86_64.pkg
MyNote-0.3.14-macos-x86_64.pkg.sha256
```

每个校验文件写一行 SHA-256 十六进制值、两个空格和对应的安装包文件名。请在可信构建机生成，勿为未知来源的文件补填校验值。

```powershell
./scripts/Release-Desktop.ps1 -Version 0.3.14 -PackageDir dist
./scripts/Release-Desktop.ps1 -Version 0.3.14 -PackageDir dist -Notes target/notes-0.3.14.txt -Publish
```

手工模式由发布者确认文件来源和架构，跳过了 Git 标签和 Actions 归档校验。不要将裸 `mynote.exe`、测试安装器或调试包作为更新上传。Windows 安装向导已包含 MyNote 与 MCP。GitHub Release 可另作存档，草稿状态不影响客户端检查。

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

## Windows x64

在安装 Rust MSVC、Windows SDK、PowerShell 7.2+ 和 [Inno Setup 7](https://jrsoftware.org/isdl.php) 的 Windows 电脑执行以下命令。Inno 需包含 ChineseSimplified.isl。开发机可使用仓库 target 下的本地编译器，也可以设置 `ISCC_PATH` 指向 ISCC.exe。

```powershell
./scripts/Build-Windows.ps1
```

脚本校验版本顺序，执行工作区测试、Release 编译，检查两个 PE 和安装器的版本并写入 SHA-256。默认产物未使用代码签名证书。公开分发前请使用可信发布者证书签名，重新生成最终文件的校验值。

在未安装 MyNote 的干净测试账号中可运行回归脚本。它在 target 下生成独立测试目录和低版本测试包，检验注册记录、程序摘要、重装、降级拦截和保留用户文件。不会启动桌面应用。请勿分发测试目录里的产物。

```powershell
$version = (cargo pkgid --locked -p mynote).Split('@')[-1]
./scripts/Test-WindowsInstaller.ps1 -Installer "dist/MyNote-$version-windows-x64-Setup.exe"
```

## macOS

在安装 Rust、Xcode 及其命令行工具的 Mac 运行 `bash scripts/build-macos.sh`。脚本按本机架构构建，Apple Silicon 和 Intel 分开打包。请使用与当前架构一致的原生工具链。脚本执行版本测试和工作区测试，在临时目录准备应用、图标与 MCP，运行 pkgbuild 和 productbuild，展开成品对比两个程序。只把通过检查的 .pkg 和 .sha256 放入 dist。

未配置证书时只生成本机测试用安装器。公开分发时，配置以下环境变量并重新打包。签名身份和公证凭据需预先保存在构建机钥匙串，勿把密钥写入仓库。

| 环境变量 | 用途 |
| --- | --- |
| MYNOTE_APP_SIGN | Developer ID Application 身份 |
| MYNOTE_INSTALLER_SIGN | Developer ID Installer 身份 |
| MYNOTE_NOTARY_PROFILE | notarytool 钥匙串配置名，启用提交、公证票据装订与验证 |

参考 [Apple 的 macOS 软件分发说明](https://developer.apple.com/documentation/xcode/packaging-mac-software-for-distribution)。请在干净系统验证首次安装、升级、旧版拒绝或跳过、退出提示、钥匙串访问、锁屏及 MCP。旧版手工放置在其他目录的副本不会自动移除。程序文件夹不用于存储笔记，整包升级会替换应用内容。
