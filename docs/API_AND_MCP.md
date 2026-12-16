# MyNote 云端与本地 API、MCP 与 AI Skill 文档

四种架构均自带同架构 MCP。Windows 位于主程序旁的 `mynote-mcp.exe`；Mac 位于 `MyNote.app/Contents/MacOS/mynote-mcp`。安装版和便携版使用相同协议。移动免安装目录或切换架构后，请检查客户端启动路径，在设置中重新生成配置。不要将令牌打进分发包。

## 登录账号后使用云端投递

登录并同步成功后，本地回环监听停止，云端接收新增笔记，无需启动桌面程序。云端凭据仅能投递，无法读取已有内容或调用本地工具。原本的本地 Stdio 授权仍只指向原本地库。需要云端写入的调用方请更换配置。

1. 在 **设置 → AI 与 MCP** 复制云端配置，替换旧配置后重启 MCP 客户端。新配置运行 `mynote-mcp --cloud`，用环境变量 `MYNOTE_CLOUD_KEY` 接收投递密钥，只提供 `create_note`。请保护含密钥的客户端配置。
2. 命令行和 Skill 也可使用 **设置 → 云端 API → 复制投递密钥**，在可信调用端通过密钥管理器设置同名环境变量。向 `mynote-mcp --capture` 的标准输入写入一条 UTF-8 JSON。标题、正文至少填一项，文件夹可省略。示例输入如下。

```json
{"title":"周报","body":"- [ ] 整理资料","tags":["项目"],"pinned":false}
```

返回 `queued` 表示密文进入队列，桌面端解锁并同步后才出现在笔记库。暂停同步期间仍可投递。请求超时后先核对，重新调用命令会生成新编号。单条加密前数据最多 512 KiB，每个空间每分钟最多 60 次投递，最多积压 500 条。密钥泄露时在设置中重置并更新全部调用端。退出桌面账号不会撤销已发出的投递密钥。

自建调用方建议直接使用随包命令，或使用 Rust 的 `mynote_core::key_manager::capture::Writer`。向 `https://mynote.demoo.org/v1/notes` 发出的 POST 只携带 `writer.bearer()` 派生的 Bearer 和 `writer.encrypt(input)` 生成的 JSON 密文信封。不要上传导出的密钥或明文。重试同一信封可去重。协议细节见[同步协议](SYNC_PROTOCOL.md)。

## 未登录的本地模式

MyNote 提供三种自动化与 AI 接入方式，访问当前已授权的本地笔记库。安全库锁定时返回 HTTP 423 或 VAULT_LOCKED，解锁后沿用原有授权。独立 MCP 对安全库使用桌面端的回环接口，需同时启动桌面应用并启用 API。

---

## 1. 认证与安全

- 本地 HTTP API 默认关闭，不监听端口。从测试版升级时也默认关闭。需要时在设置里开启，后续会记住选择。启用后仅监听本机 127.0.0.1，默认端口 7878。关闭或切换端口会终止现有事件连接。普通库的 Stdio MCP 使用独立授权，桌面端关闭时也能工作。
- 除 `/v1/health` 外，所有接口均要求携带 Bearer Token：
  ```
  Authorization: Bearer <YOUR_TOKEN>
  ```
- 在桌面端 **设置 → 本地 API** 查看、复制或重置 REST 令牌。此令牌用于整个当前库，不能用于 `/mcp`。新版配置文件只含操作系统凭据引用，请勿把引用当成令牌。
- 自动拒绝来自非 `localhost` / `127.0.0.1` 的浏览器 `Origin` 请求，防止网页跨站调用。

---

## 2. 本地 HTTP REST API

`source` 可取 `user`、`api` 或 `mcp`。例如 `GET /v1/notes?source=mcp` 只列出 MCP 来源的笔记。界面以紫色突出 AI、API 和 MCP 来源，筛选参数中没有 `ai` 这一项。若旧库同时存在「收件箱」与「默认文件夹」，按实际路径分别授权。

创建或单独追加成功后即可读取结果。覆盖正文或修改笔记属性时，收到 HTTP 202 表示提案等待审阅。请在桌面端核对差异，MCP 客户端可调用 `get_proposal_status` 追踪结果。

| 方法 | 路径 | 说明 |
|---|---|---|
| `GET` | `/v1/health` | 健康检查（无需鉴权） |
| `GET` | `/v1/notes` | 列出或搜索笔记，支持 `?q=&folder=&tag=&pinned=&source=&limit=` |
| `GET` | `/v1/notes/{id}` | 按 ID 或精确标题读取完整笔记（含正文与元数据） |
| `POST` | `/v1/notes` | 新建笔记：`{"title","body","folder","tags","pinned"}` |
| `PATCH` | `/v1/notes/{id}` | 单独提交非空 `{"append": "..."}` 立即追加。其他有效变更返回 HTTP 202 和提案 ID，需在桌面端批准 |
| `DELETE` | `/v1/notes/{id}` | 外部删除已禁用，返回 HTTP 403 |
| `GET` | `/v1/trash` | 列出已删除笔记 |
| `POST` | `/v1/trash/{id}/restore` | 恢复笔记 |
| `GET` | `/v1/folders` | 列出所有文件夹（含嵌套路径与笔记数） |
| `POST` | `/v1/folders` | 新建文件夹：`{"path": "工作/项目A"}` |
| `PATCH` | `/v1/folders` | 重命名文件夹：`{"oldPath": "...", "newPath": "..."}` |
| `DELETE` | `/v1/folders?path=...` | 外部删除已禁用，返回 HTTP 403 |
| `GET` | `/v1/tags` | 列出所有标签及使用次数 |
| `PATCH` | `/v1/tags` | 重命名标签，传入 `oldTag` 和 `newTag` |
| `DELETE` | `/v1/tags?name=...` | 外部删除已禁用，返回 HTTP 403 |
| `GET` | `/v1/events` | SSE 实时事件流。推荐使用认证头，兼容 `?token=<TOKEN>`。锁库、换库或重置令牌后需重新连接 |
| `POST` | `/mcp` | Streamable HTTP MCP JSON-RPC 2.0 端点 |

### 示例：创建与追加笔记

新建笔记时可省略 `folder`，应用将写入默认文件夹。限定目录的 MCP 客户端优先使用授权目录。新库的实际路径为 `默认文件夹`。只有旧版 `收件箱` 的库继续使用原路径，在桌面端显示为「默认文件夹」。如需指定目录，请使用 `GET /v1/folders` 或 `list_folders` 返回的实际路径。

```bash
# 请先设置环境变量 MYNOTE_TOKEN，指向设置中复制的本机令牌。
# 新建笔记
curl -X POST http://127.0.0.1:7878/v1/notes \
  -H "Authorization: Bearer $MYNOTE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"title":"AI 每日摘要","tags":["AI"],"body":"## 今日重点\n- 完成架构整理"}'

# 设置 NOTE_ID 后，向已有笔记末尾追加内容
curl -X PATCH "http://127.0.0.1:7878/v1/notes/$NOTE_ID" \
  -H "Authorization: Bearer $MYNOTE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"append":"- [ ] 晚间复盘"}'
```

---

## 3. MCP Server（Claude Desktop / Cursor / Antigravity）

从旧版升级至 v0.4.0 后需要重新授权旧客户端。打开 **设置 → AI 与 MCP**，核对授权范围，为每个客户端分别点击「授权并复制配置」。如果只允许访问特定目录，先在左侧打开该文件夹再进入设置。子目录也在授权范围内。撤销后，客户端的下一次请求会失败。复制的配置含私密令牌，请勿提交到版本库。

新建和追加立即生效。外部覆盖或修改笔记属性会生成本机提案。打开 **来自 AI / API → 审阅提案** 查看差异，批准或拒绝。批准前会再次核对原文，已变化的提案需重新提交。单篇加密笔记不接受提案。外部客户端没有批准权限。

### 方式一：Stdio MCP

以下示例适用于普通本地目录，可以独立运行。安全库请使用桌面端生成的配置，保留 `--secure` 参数。桌面端需要开启本地 API 并解锁对应库。即使缓存目录被清理，该参数也能防止误建普通库。
```json
{
  "mcpServers": {
    "mynote": {
      "command": "C:\\path\\to\\mynote-mcp.exe",
      "args": ["--vault", "D:\\Notes"],
      "env": { "MYNOTE_MCP_TOKEN": "<client-token>" }
    }
  }
}
```

### 方式二：Streamable HTTP MCP（桌面端实时联动弹窗）
```json
{
  "mcpServers": {
    "mynote": {
      "url": "http://127.0.0.1:7878/mcp",
      "headers": {
        "Authorization": "Bearer <client-token>"
      }
    }
  }
}
```

### 已实现的 MCP 能力
- 笔记工具包括 `list_notes`、`read_note`、`create_note`、`update_note`、`append_to_note`。调用 `update_note` 返回 `{"status":"pending","id":"…"}` 后，通过 `get_proposal_status` 查询审批结果。
- 知识库工具包括 `search_notes`、`list_tasks`、`get_backlinks`、`list_templates`。搜索位置使用 UTF-8 字节偏移量。
- 全库授权还提供 `list_note_history`（仅时间与来源）、`list_trash`、`restore_note`、`list_folders`、`create_folder`、`rename_folder`、`list_tags`、`rename_tag`、`get_vault_info`。以客户端实际收到的 `tools/list` 为准。
- **Resources** 仅列出授权范围内的 `mynote://notes/{id}`，加密笔记隐藏正文。
- **Prompts**：`daily_summary`（汇总近期笔记并提炼待办）、`organize_inbox`（整理默认文件夹与标签）

---

## 4. AI Skill

Skill 模板位于 [skills/mynote/SKILL.md](../skills/mynote/SKILL.md)。
在桌面端 **设置 → AI 与 MCP** 点击 **一键安装 Skill**，会按当前端口生成 `~/.agents/skills/mynote/SKILL.md`。模板不写入令牌和私有笔记库路径。更改端口或升级模板后可重新安装。
