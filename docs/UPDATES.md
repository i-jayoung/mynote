# 关于与更新

## 怎样更新

**先区分版本与架构。** 安装版使用系统向导，便携版下载 ZIP。四种架构分别为 Windows x64、Windows ARM64、Intel Mac 与 Apple Silicon Mac。旧版 Windows x64 在 ARM64 电脑上默认继续接收 x64 更新；如需切换原生 ARM64，请先完全退出旧版，手动下载并安装 ARM64 包。

1. 点击左下角版本号，或打开 **设置 → 关于与更新**，点击 **检查更新**。
2. 发现新版本后可查看更新说明。开启自动下载后等待状态变为「已下载并通过校验」，关闭自动下载时可手动触发下载。
3. **Windows 安装版**可点击「更新并重启」，也可开启「退出时安装」并在托盘完全退出应用；**macOS 安装版**点击后会退出应用并打开系统 `.pkg` 安装器。
4. **便携版**下载完成后点击「打开便携包所在目录」，退出 MyNote 与独立 MCP 后将 ZIP 完整解压到新目录，保留 `MyNote.portable`（macOS 请保留整个 `MyNote.app`）。便携版不执行退出自动安装，也不自动迁移个人数据目录。

v0.3.9 及更早版本首次升级需[手动安装](../README.md#下载与安装)。v0.3.10 及以上安装版用户后续可直接使用应用内更新，无需编译源码或登录 GitHub。

v0.5.8 优化了登录同步、状态提示和实时连接重试。每条待办都可直接点行尾图钉加入桌面卡片。更新会保留原笔记路径和本机钉选。详见[本版使用指南](GUIDE.md)。

## 常见问题

| 现象 | 处理方式 |
| --- | --- |
| GitHub 已有新标签，应用仍显示已是最新 | 对比本地版本与[线上更新清单](https://mynote.demoo.org/v1/updates/latest.json)中 `payload` 字符串解码后的 `version`。线上版本未高于本地时客户端不会提示。维护者需完成[正式发布](RELEASE.md)。 |
| 提示更新服务暂未开放 | 维护者检查更新路由的访问权限及 Worker 的 `UPDATES` R2 绑定，更新接口须允许匿名只读访问。 |
| 提示暂未发布更新清单 | 检查生产桶 `mynote-updates` 中的 `desktop/latest.json` 是否存在。 |
| 下载或校验失败 | 检查网络后重试。维护者可用下方只读命令核验签名、文件长度与 SHA-256，切勿跳过校验安装。 |
| 退出后未自动升级 | 最小化到系统托盘仍处于运行状态。请等待保存、同步与备份完成，关闭独立 MCP 进程，从托盘彻底退出或改用手动「更新并重启」。 |
| Worker 健康检查显示另一个版本 | `/v1/health` 返回云端同步服务版本；桌面客户端仅以签名清单中的桌面版本号为准。 |

维护者可在仓库根目录执行只读线上校验（不需要私钥）：

```sh
node scripts/publish-updates.mjs verify 0.5.8
```

## 自动检查与安装时机

左下角版本号与 **设置 → 关于与更新** 打开同一页面。更新偏好按设备保存在配置目录的 `desktop-updates.json` 中，本地与云端模式共用，不随账号同步。

应用启动 10 秒后自动检查一次，之后每 6 小时检查一次，手动检查会重置计时。检查仅请求固定域名的 `/v1/updates/latest.json`，不携带笔记、账号、GitHub 或同步凭据。发现新版时左下角指示点变为琥珀金色。自动检查、自动下载与 Windows 退出时安装均可独立开关。

Windows 更新启动原安装目录中的更新器，并走完整的保存、同步、备份与退出流程；最小化到托盘不会触发安装。手动「更新并重启」会在安装成功后重新打开 MyNote，退出时自动安装则保持关闭。若上次安装未完成，仅允许手动重试。

## 维护者首次配置

日常发版请直接参考[桌面发布指南](RELEASE.md)。以下仅用于初始化新发布机或迁移环境：

1. 在可信发布机上为正式与测试环境分别生成 Ed25519 密钥对（PKCS#8 PEM），使用系统凭据保护目录保存并做离线加密备份。私钥严禁写入仓库、Worker、安装包、日志或普通 CI 任务。
2. 发布时将 `MYNOTE_UPDATE_KEY_FILE` 指向私钥文件（或 `-` 从标准输入读入）。以下命令仅输出对应公钥，将其配置为仓库 Actions 变量 `MYNOTE_UPDATE_PUBLIC_KEY`；仓库内默认公钥位于 `crates/mynote-app/update-public-key.txt`，非空环境变量会覆盖默认值，必须与发布私钥一致。
3. 创建专用私有 R2 桶 `mynote-updates`（测试环境为 `mynote-updates-staging`）。正式部署默认绑定更新桶；测试环境可通过 `MYNOTE_ENABLE_UPDATES=1` 启用或 `0` 禁用。更新路由只允许匿名读取白名单内安装包和 `latest.json`，无法访问源码、同步或备份桶。
4. 若使用下方 S3 条件写入方式，需安装支持条件写入的 AWS CLI v2，配置 `CLOUDFLARE_ACCOUNT_ID` 与仅授权更新桶的 R2 S3 凭据。平台代码签名与公证见[桌面发布指南](RELEASE.md)。

```sh
node --input-type=module -e "import {readFileSync} from 'node:fs'; import {createPrivateKey} from 'node:crypto'; import {publicKey} from './scripts/publish-updates.mjs'; console.log(publicKey(createPrivateKey(readFileSync(process.env.MYNOTE_UPDATE_KEY_FILE))))"
```

## S3 条件写入发布方式（备用）

将四平台共八个包放在同一目录，版本号与 `Cargo.toml` 一致，更新说明为 UTF-8 纯文本（最多 2000 字符）：

```sh
node scripts/publish-updates.mjs prepare 0.5.8 notes.txt dist
node scripts/publish-updates.mjs staging 0.5.8 notes.txt dist
node scripts/publish-updates.mjs production 0.5.8 notes.txt dist
```

在 Windows 发布机上，若私钥使用当前账户 DPAPI 保护，可通过标准输入传入 PEM：

```powershell
$env:MYNOTE_UPDATE_KEY_FILE = '-'
$key = Get-Content -LiteralPath "$env:LOCALAPPDATA/MyNote-Release/desktop-ed25519.dpapi" -Raw | ConvertTo-SecureString
[Net.NetworkCredential]::new('', $key).Password | node scripts/publish-updates.mjs prepare 0.5.8 notes.txt dist
```

发布脚本按数值比较版本，拒绝降级与同版本替换；八个包逐一回读校验 SHA-256 后写入版本清单，并按旧 ETag 条件切换 `desktop/latest.json`；线上保留当前版本及最近 3 个历史版本，自动清理更早版本。客户端仅接受签名有效、版本更高且平台匹配的安装包，并在新版启动时自动清理缓存目录 `mynote/updates` 中不高于当前版本的旧包。

## 本地验证

```sh
cargo test --workspace --locked
node --test scripts/publish-updates.test.mjs
cd crates/mynote-cloud
node package-worker.mjs staging
node --test updates.test.mjs
```

最后两步使用本地 WASM 构建与 Miniflare 仿真，不会触发线上部署。正式发布前仍建议在目标架构真机抽查首次安装、升级、便携运行与失败恢复。
