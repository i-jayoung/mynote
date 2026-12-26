# 部署与维护

## 生产环境

| 环境 | Worker | 私有 R2 桶 |
|---|---|---|
| 正式 | https://mynote.demoo.org | mynote-sync、mynote-backups、mynote-updates |

打开[健康检查](https://mynote.demoo.org/v1/health)查看当前服务版本。服务端与桌面端独立发布。本次生产部署目标为 v0.7.3，沿用原有路由、Coordinator 与三个桶。Worker 自 v0.4.4 起已内置 Windows x64 / ARM64、macOS ARM64 / x86_64 安装版与便携版共八类文件的下载白名单；只要文件名规则不变，后续桌面版本无需重新部署 Worker。不得重置账号或重建 Coordinator。保留同步和备份桶，更新清单及八个包只写入独立的 `mynote-updates` 桶。详见[更新说明](UPDATES.md)。

路由为 `mynote.demoo.org/*`，目标 Worker 为 `mynote-sync`。正式客户端仅使用 `https://mynote.demoo.org`。更换服务域名前请确认笔记已同步，更换后重新登录。新域名不读取其他地址的凭据或缓存。自建服务请在编译前修改 `crates/mynote-app/src/backend/sync.rs` 中的 `SERVICE`。

### 三个桶分别存放什么

| 私有桶 | 内容 | 维护方式 |
| --- | --- | --- |
| `mynote-sync` | 设备同步所需的加密对象 | 与 Coordinator 的元数据配套维护 |
| `mynote-backups` | 用户主动或定时创建的备份快照 | 通过备份功能管理保留和恢复 |
| `mynote-updates` | 桌面安装包、便携包与签名清单 | 由[桌面发布流程](RELEASE.md)管理，通过 `/v1/updates/` 读取 |

三个桶承担不同用途。清理旧桌面版本时只处理更新桶内的版本目录。检查桌面版本请核对[更新清单](https://mynote.demoo.org/v1/updates/latest.json)，检查 Worker 请访问[健康检查](https://mynote.demoo.org/v1/health)。

## 在另一 Cloudflare 账号部署

桌面端日常运行不需要 Node、Git、Rust 或常驻外部服务。以下命令供部署维护使用。

1. 安装 Rust 稳定版、Node 22.23 或更新兼容版本、PowerShell 7 和编译工具。切换到 `crates/mynote-cloud`。
2. 在自己的账号启用 R2。创建正式更新桶 `mynote-updates`，再创建两个正式私有桶 `mynote-sync` 和 `mynote-backups`。如需临时测试环境，再创建两个带 `-staging` 后缀的独立私有桶。关闭存储桶的公开访问和公共域名。核对账号、资源名和用量费用。构建时生成的 Build Output Specification 将 WASM 作为私有模块上传。
3. 首次部署前先跑本地测试和预演。脚本使用当前账号，需有 Worker、Durable Object 和 R2 权限。

```powershell
rustup target add wasm32-unknown-unknown
cargo install worker-build --version 0.9.0 --locked
npm ci
npx cf auth login
npx cf auth whoami
./Deploy.ps1 -Mode staging -DryRun
# 按需创建独立测试环境，正常更新不需要创建测试 Worker
# ./Deploy.ps1 -Mode staging -FirstInstall
./Deploy.ps1 -Mode production -DryRun
./Deploy.ps1 -Mode production -FirstInstall
```

脚本在 Windows 使用随机 32 字节初始化凭据。首次部署用临时私密文件传入 Secret，结束后清理。初始化凭据在本机以 `bootstrap-production.dpapi` 保存，桌面应用不会读取部署凭据。不要把凭据放进 Git、聊天或笔记。正式初始化成功后服务拒绝再次初始化。

在 macOS 或 CI 使用 `npm run staging -- --dry-run` 与 `npm run production -- --dry-run`。首次上线使用 `npm run staging -- --secrets-file /安全目录/staging.json`，JSON 中的 BOOTSTRAP 为独立强随机字符串，正式环境换成 production 及另一份私密文件。新部署时由管理员使用带初始化凭据的管理客户端通过 /v1/auth/bootstrap 创建首个账号。新版桌面端仅提供已部署服务的登录入口。日常更新先在本地模拟器验证。需要独立云端测试时单独创建临时环境。在确认没有外部修改后运行 `./Deploy.ps1 -Mode production`。勿在已有环境再次使用 FirstInstall。不要删除 Coordinator 命名空间，丢失元数据会影响全部版本和认证。

## 验证和恢复

- 在云端目录执行 `npm run local`，然后在仓库根目录另开终端执行 `cargo test -p mynote-sync local_worker -- --ignored`。模拟器监听 127.0.0.1:8806，存储仅在该进程有效。测试用的固定初始化值仅用于本地模拟器。
- `cargo test --workspace` 测试存储、认证拦截、备份和同步。用 `cargo test --release -p mynote-sync ten_thousand -- --ignored` 运行大库测试。测试使用模拟远端，不代表真实网络吞吐量。
- 云端集成测试仅允许专用 staging 子域。通过进程环境注入 MYNOTE_STAGING、MYNOTE_INIT、MYNOTE_TEST_ACCOUNT、MYNOTE_TEST_MASTER，再运行 `cargo test -p mynote-sync staging_worker -- --ignored`。它会创建测试库、登录设备、撤销测试设备、上传样例并修改该测试库密码。
- 已创建默认云空间的账号不支持强制重置密码。修改密码必须在登录后通过「修改密码」完成，以同时更新数据密钥封装。
- 升级前保留独立备份。在 Cloudflare 控制台观察 CPU、错误率、存储和操作量。历史版本目前不会自动清理。不要对同步桶设置粗粒度自动过期策略。R2 数据与协调数据库必须同时可用。若损坏，优先用独立备份恢复到新库，核对后再关联。

参考 [Cloudflare CLI](https://developers.cloudflare.com/cf/)、[R2 私有桶](https://developers.cloudflare.com/r2/buckets/public-buckets/)、[Durable Objects SQLite](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/)、[Workers 限制](https://developers.cloudflare.com/workers/platform/limits/)。
