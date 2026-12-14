# 关于与更新

左下角版本号和设置中的「关于与更新」打开同一页面。本地和云端模式共用这台设备的更新偏好，保存在配置目录的 desktop-updates.json 中，不随账号同步。

默认启动 10 秒后检查一次，之后每 6 小时检查一次。手动检查会重新计时。检查只请求固定服务的 /v1/updates/latest.json，不带笔记、账号、GitHub 或同步凭据。发现新版时左下角指示点变金色。关闭自动检查后仍可手动检查。自动下载和 Windows 退出时安装可分别关闭。

Windows 使用原安装目录中的 MyNote 启动更新。应用走原来的保存、同步、备份和退出流程。最小化到托盘不会安装。更新前请关闭单独运行的 MCP 工具。手动「更新并重启」会请求安装器成功后打开应用，自动退出安装则保持关闭。上次安装未完成时仅允许手动重试。macOS 下载对应架构的 PKG，点击后退出并打开系统安装器，由用户确认。

## 启用前准备

1. 在可信发布机上为正式和测试环境分别生成 Ed25519 密钥对，私钥使用 PKCS#8 PEM。使用系统凭据保护的目录保存并做好离线备份。私钥不得写入源码、Worker、安装包、日志或普通构建任务。
2. 发布时将 MYNOTE_UPDATE_KEY_FILE 指向私钥文件。下面的命令只输出对应的公钥。将它设为仓库 Actions 变量 MYNOTE_UPDATE_PUBLIC_KEY，本机编译也要设置同名环境变量。构建时默认使用 crates/mynote-app/update-public-key.txt 内的公钥。非空的 MYNOTE_UPDATE_PUBLIC_KEY 会覆盖默认值，必须与发布机一致。正式发布密钥不得用于测试环境。密钥更换需要先向旧客户端分发受旧密钥信任的新客户端。
3. 创建专用私有 R2 桶 mynote-updates，测试环境使用 mynote-updates-staging。正式部署默认绑定更新桶。测试环境可设置 MYNOTE_ENABLE_UPDATES=1，显式设置为 0 可禁用。未启用时，普通同步和备份照旧，更新端点返回 503。该路由允许匿名下载指定安装包及最新清单，不能访问源代码、私有笔记、备份或任意 R2 对象。
4. 发布机安装支持条件写入的 AWS CLI v2，配置 CLOUDFLARE_ACCOUNT_ID 以及仅授权对应更新桶的 R2 S3 凭据。正式安装包须先按 [桌面发布说明](RELEASE.md) 完成平台签名和公证。更新清单签名与操作系统签名各自独立。

```sh
node --input-type=module -e "import {readFileSync} from 'node:fs'; import {createPrivateKey} from 'node:crypto'; import {publicKey} from './scripts/publish-updates.mjs'; console.log(publicKey(createPrivateKey(readFileSync(process.env.MYNOTE_UPDATE_KEY_FILE))))"
```

## 发布流程

GitHub Actions 构建三个平台的包。正式发布单独执行，避免测试构建触达用户。将已签名的 Windows x64、macOS arm64、macOS x86_64 安装包放在同一目录，版本应与 Cargo.toml 一致。更新说明为 UTF-8 纯文本，最多 2000 个字符。以下假设待发布版本为 0.3.10。

```sh
node scripts/publish-updates.mjs prepare 0.3.10 notes.txt dist
node scripts/publish-updates.mjs staging 0.3.10 notes.txt dist
node scripts/publish-updates.mjs production 0.3.10 notes.txt dist
```

在 Windows 发布机上，若私钥用当前 Windows 账户的 DPAPI 保护，可设置 MYNOTE_UPDATE_KEY_FILE 为单个减号，从标准输入读取 PEM。下面的 PowerShell 示例只在本地生成清单，不上传。请在安全环境另行备份密钥，DPAPI 文件本身不能保证跨设备恢复。

```powershell
$env:MYNOTE_UPDATE_KEY_FILE = '-'
$key = Get-Content -LiteralPath "$env:LOCALAPPDATA/MyNote-Release/desktop-ed25519.dpapi" -Raw | ConvertTo-SecureString
[Net.NetworkCredential]::new('', $key).Password | node scripts/publish-updates.mjs prepare 0.3.10 notes.txt dist
```

prepare 仅生成本地 latest.json。staging 和 production 分别向对应环境写入数据，使用各自的密钥和凭据。正式客户端始终请求 https://mynote.demoo.org/v1/updates/ 。现有 v0.3.9 没有更新入口，首次启用需手动安装含公钥的新版本。

发布脚本按数值比较版本，禁止降级和覆盖同版本不同内容。三个安装包写入后逐个回读核对 SHA-256，再写入版本清单并按旧 ETag 条件切换 latest.json。完成后在 desktop/ 下保留当前版和最近三个历史版。只删除更早版本的三种指定安装包和 manifest.json，其他对象不参与清理。发布失败时用完全相同的产物重试。该策略不删除 Git 标签、GitHub 发布、构建机 dist 或用户手动下载的文件。

客户端只接受签名有效、版本更新、平台匹配的正式包。下载写入临时文件，校验长度和 SHA-256 后原子替换。启动安装前再次校验。新版启动时清理系统缓存目录 mynote/updates 中本平台不高于当前版本的安装包，不扫描笔记目录。

## 本地验证

```sh
cargo test --workspace --locked
node --test scripts/publish-updates.test.mjs
cd crates/mynote-cloud
node package-worker.mjs staging
node --test updates.test.mjs
```

最后两步使用本地 Wasm 构建及 Miniflare，不会部署。正式启用前，在干净的 Windows 和两种 Mac 系统上分别验证已签名安装包的首次安装、升级和失败处理。
