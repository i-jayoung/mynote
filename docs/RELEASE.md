# 桌面版本与安装包

更新公钥设置、安装包发布及历史版本清理见[关于与更新](UPDATES.md)。

## 版本管理

根目录 Cargo.toml 的 `[workspace.package].version` 是产品版本的唯一来源。修改后在仓库根目录执行 `cargo check --workspace --offline` 更新锁文件，缺少依赖时去掉离线参数。随版本一并保存 Cargo.lock。各 crate 继承版本。应用左下角和安装向导标题只显示三段版本号，例如 V0.3.0。API、MCP、安装记录和产物文件名保留预发布序号，便于区分不同构建。更新由用户运行新安装器完成。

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
