# 关于与更新

## 怎样更新

**先区分版本。** 安装版使用系统向导，便携版下载 ZIP。四种架构分别为 Windows x64、Windows ARM64、Intel Mac、Apple Silicon Mac。老版 Windows x64 在 ARM 电脑上仍接收 x64 更新；如需原生 ARM64，请退出旧版，手动选择 ARM64 包。

1. 点击左下角版本号，或打开「设置 → 关于与更新」，点击「检查更新」。
2. 有新版时查看说明。启用自动下载后等待「已下载并通过校验」，关闭自动下载时手动下载。
3. Windows 安装版可选择「更新并重启」，也可开启退出时安装并从托盘完全退出。macOS 安装版打开系统安装器后按提示确认。
4. 便携版选择「打开便携包所在目录」，退出应用和 MCP 后将 ZIP 完整解压到新目录，保留 MyNote.portable。Mac 请保留整个 MyNote.app。便携版不执行退出安装，也不自动迁移个人数据。

v0.3.9 及更早版本首次升级需要[手动安装](../README.md#安装与更新)。安装版用户后续直接使用应用内更新，无需运行源码、重新构建或注册 GitHub 账号。

## 常见问题

| 现象 | 处理方式 |
| --- | --- |
| GitHub 已有新标签，应用仍显示当前已是最新版本 | 对比应用版本和[线上更新清单](https://mynote.demoo.org/v1/updates/latest.json)中 payload 的 version。相同或更低时客户端不会提示。维护者需[发布已构建的安装包](RELEASE.md)。 |
| 提示更新服务暂未开放 | 维护者检查更新路由的访问权限和 Worker 的 UPDATES 绑定。更新接口需要允许匿名读取。 |
| 提示暂未发布更新清单 | 检查生产桶中的 desktop/latest.json 是否已发布。 |
| 下载或校验失败 | 重新检查网络并重试。维护者用下方命令排查签名、文件大小与摘要，勿跳过校验安装。 |
| 退出后没有升级 | 最小化到托盘仍在运行。等保存、同步和备份完成，关闭单独运行的 MCP 工具，再尝试手动更新。 |
| Worker 健康检查显示另一个版本 | 健康检查显示服务端版本，客户端只认签名清单中的桌面版本。 |

维护者可在仓库根目录执行以下只读检查。参数为预期上线的桌面版本。

```sh
node scripts/publish-updates.mjs verify 0.3.13
```

## 自动检查与安装时机

左下角版本号和设置中的「关于与更新」打开同一页面。本地和云端模式共用这台设备的更新偏好，保存在配置目录的 desktop-updates.json 中，不随账号同步。

默认启动 10 秒后检查一次，之后每 6 小时检查一次。手动检查会重新计时。检查只请求固定服务的 /v1/updates/latest.json，不带笔记、账号、GitHub 或同步凭据。发现新版时左下角指示点变金色。关闭自动检查后仍可手动检查。自动下载和 Windows 退出时安装可分别关闭。

Windows 使用原安装目录中的 MyNote 启动更新。应用走原来的保存、同步、备份和退出流程。最小化到托盘不会安装。更新前请关闭单独运行的 MCP 工具。手动「更新并重启」会请求安装器成功后打开应用，自动退出安装则保持关闭。上次安装未完成时仅允许手动重试。macOS 下载对应架构的 PKG，点击后退出并打开系统安装器，由用户确认。

## 维护者首次配置

日常发布请直接使用[桌面发布指南](RELEASE.md)。下列步骤仅用于准备发布环境或迁移。

1. 在可信发布机上为正式和测试环境分别生成 Ed25519 密钥对，私钥使用 PKCS#8 PEM。使用系统凭据保护的目录保存并做好离线备份。私钥不得写入源码、Worker、安装包、日志或普通构建任务。
2. 发布时将 MYNOTE_UPDATE_KEY_FILE 指向私钥文件。下面的命令只输出对应的公钥。将它设为仓库 Actions 变量 MYNOTE_UPDATE_PUBLIC_KEY，本机编译也要设置同名环境变量。构建时默认使用 crates/mynote-app/update-public-key.txt 内的公钥。非空的 MYNOTE_UPDATE_PUBLIC_KEY 会覆盖默认值，必须与发布机一致。正式发布密钥不得用于测试环境。密钥更换需要先向旧客户端分发受旧密钥信任的新客户端。
3. 创建专用私有 R2 桶 mynote-updates，测试环境使用 mynote-updates-staging。正式部署默认绑定更新桶。测试环境可设置 MYNOTE_ENABLE_UPDATES=1，显式设置为 0 可禁用。未启用时，普通同步和备份照旧，更新端点返回 503。该路由允许匿名下载指定安装包及最新清单，不能访问源代码、私有笔记、备份或任意 R2 对象。
4. 仅使用下方 S3 方式时，发布机需要安装支持条件写入的 AWS CLI v2，配置 CLOUDFLARE_ACCOUNT_ID 以及仅授权对应更新桶的 R2 S3 凭据。平台签名和公证的配置见[桌面发布说明](RELEASE.md)。更新清单签名与操作系统签名各自独立。

```sh
node --input-type=module -e "import {readFileSync} from 'node:fs'; import {createPrivateKey} from 'node:crypto'; import {publicKey} from './scripts/publish-updates.mjs'; console.log(publicKey(createPrivateKey(readFileSync(process.env.MYNOTE_UPDATE_KEY_FILE))))"
```

## S3 条件写入发布方式

将四种架构的安装包和便携包放在同一目录，版本应与 Cargo.toml 一致。更新说明为 UTF-8 纯文本，最多 2000 个字符。预发布环境和正式环境分开执行，使用各自的密钥和桶。

```sh
node scripts/publish-updates.mjs prepare 0.3.14 notes.txt dist
node scripts/publish-updates.mjs staging 0.3.14 notes.txt dist
node scripts/publish-updates.mjs production 0.3.14 notes.txt dist
```

在 Windows 发布机上，若私钥用当前 Windows 账户的 DPAPI 保护，可设置 MYNOTE_UPDATE_KEY_FILE 为单个减号，从标准输入读取 PEM。下面的 PowerShell 示例只在本地生成清单，不上传。请在安全环境另行备份密钥，DPAPI 文件本身不能保证跨设备恢复。

```powershell
$env:MYNOTE_UPDATE_KEY_FILE = '-'
$key = Get-Content -LiteralPath "$env:LOCALAPPDATA/MyNote-Release/desktop-ed25519.dpapi" -Raw | ConvertTo-SecureString
[Net.NetworkCredential]::new('', $key).Password | node scripts/publish-updates.mjs prepare 0.3.14 notes.txt dist
```

prepare 仅生成本地 latest.json。staging 和 production 分别向对应环境写入数据，使用各自的密钥和凭据。正式客户端始终请求 https://mynote.demoo.org/v1/updates/ 。现有 v0.3.9 没有更新入口，首次启用需手动安装含公钥的新版本。

S3 脚本按数值比较版本，禁止降级和同版替换。八个包逐一回读核对 SHA-256，再写版本清单并按旧 ETag 条件切换 latest.json。保留当前及之前三个版本，只清理更早版本明确命名的包及 manifest.json。失败时用相同产物重试。不会删除 Git 标签、GitHub 发布或用户文件。

客户端只接受签名有效、版本更新、平台匹配的正式包。下载写入临时文件，校验长度和 SHA-256 后原子替换。启动安装前再次校验。新版启动时清理系统缓存目录 mynote/updates 中本平台不高于当前版本的安装包，不扫描笔记目录。

## 本地验证

```sh
cargo test --workspace --locked
node --test scripts/publish-updates.test.mjs
cd crates/mynote-cloud
node package-worker.mjs staging
node --test updates.test.mjs
```

最后两步使用本地 Wasm 构建及 Miniflare，不会部署。发布前应分别在 Windows x64、Windows ARM64、Intel Mac 和 Apple Silicon Mac 上验证首次安装、升级、便携运行和失败处理。脚本验证不能替代这些真机检查。
