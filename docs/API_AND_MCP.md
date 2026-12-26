# MyNote 云端与本地 API、MCP 与 AI Skill 文档

四种架构均自带同架构 MCP。Windows 位于主程序旁的 `mynote-mcp.exe`；Mac 位于 `MyNote.app/Contents/MacOS/mynote-mcp`。安装版和便携版使用相同协议。移动免安装目录或切换架构后，请检查客户端启动路径，在设置中重新生成配置。不要将令牌打进分发包。

**本地笔记库与已登录的加密云端空间均支持完整的 HTTP REST API、Streamable HTTP MCP 与 Stdio MCP。** 本地空间和每个云端账号的 API 开关、REST 访问令牌、MCP 客户端授权列表完全相互隔离；启用应用锁或安全库锁定时，所有本机接口均自动返回 HTTP `423` / `VAULT_LOCKED`。

---

## 1. 认证与安全

- 本机 HTTP API **按空间默认关闭**，不监听端口。本地空间与每个云端账号分别维护独立的开关和 Bearer 令牌（保存在系统凭据存储中，不参与云端同步）。开启后仅监听 `127.0.0.1`（默认端口 `7878`）。
- 除 `/v1/health` 外，所有 REST 接口均要求携带当前空间的 Bearer Token：
  ```
  Authorization: Bearer <YOUR_TOKEN>
  ```
- 在桌面端 **设置 → 本地 API**（云端空间为 **设置 → API 与投递**）查看、复制或重置当前空间的 REST 令牌。此令牌不可用于 `/mcp`。
- 启用**应用锁**或安全库上锁后，所有本机 REST、SSE 与 `/mcp` 请求均返回 HTTP `423`（`VAULT_LOCKED`），并立即断开已有 SSE 事件流；解锁后自动恢复。
- 自动拒绝来自非 `localhost` / `127.0.0.1` 的浏览器 `Origin` 请求，防止网页跨站调用。
- 云端空间和安全库支持 `X-MyNote-Vault: <vault-id>` 请求头校验，防止切换账号或空间后误访问其他库。

---

## 2. 本机 HTTP REST API（本地库与已解锁云端空间通用）

`source` 可取 `user`、`api` 或 `mcp`。例如 `GET /v1/notes?source=mcp` 只列出 MCP 来源的笔记。界面以紫色突出 AI、API 和 MCP 来源。通过本机 API/MCP 在云端空间写入笔记、归档或更新待办后，桌面端会自动刷新并触发增量云端同步。

创建笔记、归档/取消归档、单独追加、独立待办增改立即生效；覆盖正文或修改笔记属性时，收到 HTTP `202` 表示提案等待审阅，可通过 `GET /v1/proposals/{id}` 或 MCP `get_proposal_status` 追踪结果。

| 方法 | 路径 | 说明 |
|---|---|---|
| `GET` | `/v1/health` | 健康检查（无需鉴权），返回当前空间类型 `space`（`local`/`cloud`）、`locked`、`apiEnabled` 与 `port` |
| `GET` | `/v1/notes` | 列出或搜索笔记，支持 `?q=&folder=&tag=&pinned=&archived=&source=&limit=` |
| `GET` | `/v1/notes/{id}` | 按 ID 或精确标题读取完整笔记（含正文与元数据；单篇加密笔记隐藏正文） |
| `POST` | `/v1/notes` | 新建笔记：`{"title","body","folder","tags","pinned"}` |
| `PATCH` | `/v1/notes/{id}` | 单独提交非空 `{"append": "..."}` 立即追加。其他有效变更返回 HTTP `202` 和提案 ID，需在桌面端批准 |
| `POST` | `/v1/notes/{id}/archive` | 归档或取消归档笔记：可选请求体 `{"archived": true\|false}`（省略时默认为 `true`） |
| `DELETE` | `/v1/notes/{id}` | 外部删除已禁用，返回 HTTP `403` |
| `GET` | `/v1/archive` | 列出已归档笔记，支持 `?limit=` |
| `GET` | `/v1/proposals/{id}` | 查询修改提案审批状态（`pending` / `approved` / `rejected`） |
| `GET` | `/v1/tasks` | 列出未加密笔记正文中的 Markdown 复选框任务，支持 `?checked=&limit=` |
| `GET` | `/v1/todos` | 列出独立待办（`_mynote_todos.md`），支持 `?done=&date=&q=&limit=`（`date` 支持 `YYYY-MM-DD` 或 `today`） |
| `POST` | `/v1/todos` | 新建独立待办：`{"text": "...", "date": "2026-12-31"}`（`date` 可省略，默认今天） |
| `PATCH` | `/v1/todos/{id}` | 修改独立待办：`{"text"?, "date"?, "done"?}` |
| `DELETE` | `/v1/todos/{id}` | 外部删除已禁用，返回 HTTP `403` |
| `GET` | `/v1/trash` | 列出已删除笔记 |
| `POST` | `/v1/trash/{id}/restore` | 恢复笔记 |
| `GET` | `/v1/folders` | 列出所有文件夹（含嵌套路径与笔记数） |
| `POST` | `/v1/folders` | 新建文件夹：`{"path": "工作/项目A"}` |
| `PATCH` | `/v1/folders` | 重命名文件夹：`{"oldPath": "...", "newPath": "..."}` |
| `DELETE` | `/v1/folders?path=...` | 外部删除已禁用，返回 HTTP `403` |
| `GET` | `/v1/tags` | 列出所有标签及使用次数 |
| `PATCH` | `/v1/tags` | 重命名标签，传入 `oldTag` 和 `newTag` |
| `DELETE` | `/v1/tags?name=...` | 外部删除已禁用，返回 HTTP `403` |
| `GET` | `/v1/events` | SSE 实时事件流。推荐使用认证头，兼容 `?token=<TOKEN>`。锁屏、锁库、换库或重置令牌后立即断开 |
| `POST` | `/mcp` | Streamable HTTP MCP JSON-RPC 2.0 端点（单条或最多 100 条批处理） |

### 示例：创建笔记、独立待办与归档

```bash
# 请先设置环境变量 MYNOTE_TOKEN，指向当前空间 API 设置中复制的本机令牌。
# 新建笔记
curl -X POST http://127.0.0.1:7878/v1/notes \
  -H "Authorization: Bearer $MYNOTE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"title":"AI 每日摘要","tags":["AI"],"body":"## 今日重点\n- 完成架构整理"}'

# 新建独立待办（日期省略默认今天）
curl -X POST http://127.0.0.1:7878/v1/todos \
  -H "Authorization: Bearer $MYNOTE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"text":"核对本周发版清单","date":"today"}'

# 查询已归档笔记
curl "http://127.0.0.1:7878/v1/notes?archived=true" \
  -H "Authorization: Bearer $MYNOTE_TOKEN"
```

---

## 3. MCP Server（Claude Desktop / Cursor / Antigravity / Codex）

打开 **设置 → AI 与 MCP**，核对授权范围，为每个客户端分别点击「授权并复制配置」。本地空间与每个云端账号各自维护独立的授权客户端列表，且不会上传到云端。若只允许访问特定目录，先在左侧打开目标文件夹再进入设置，子目录也在授权范围内。撤销后客户端的下一次请求立即失效。复制的配置含私密令牌，请勿提交到版本库。

### 方式一：Stdio MCP

#### 1) 云端账号空间（在线全功能 + 离线自动降级加密投递）

全库授权配置同时携带当前账号的本机运行时授权 `MYNOTE_MCP_TOKEN` 与云端加密投递密钥 `MYNOTE_CLOUD_KEY`：

- **桌面端在线、已解锁且开启本机 API 时**：自动连接本机桌面端，享有**全部 23 个 MCP 工具**（全文检索、阅读、独立待办、归档、反链、审阅提案等），写入立即触发云端同步。
- **桌面端关闭、离线或应用锁锁定时**：`create_note` 自动降级为调用端本地加密后投递到云端队列（返回 `status: "queued"`、`mode: "cloud_fallback"`），下次解锁同步后自动合并；读取/搜索/修改工具明确返回离线或 `VAULT_LOCKED` 提示，不绕过锁定。
- **若在桌面端撤销该客户端授权**：请求会被明确拒绝，不会静默绕过。
- **目录限定授权**：若从侧栏特定文件夹生成云端 Stdio 配置，配置只含 `MYNOTE_MCP_TOKEN` 与 `--vault-id`（不包含全库范围的 `MYNOTE_CLOUD_KEY`），严格受限于目标目录且需桌面端解锁在线。

```json
{
  "mcpServers": {
    "mynote": {
      "command": "C:\\path\\to\\mynote-mcp.exe",
      "args": ["--cloud", "--vault-id", "<vault-id>"],
      "env": {
        "MYNOTE_MCP_TOKEN": "<client-token>",
        "MYNOTE_CLOUD_KEY": "<cloud-writer-key>"
      }
    }
  }
}
```

#### 2) 本地笔记库

普通本地目录可独立运行，桌面端关闭也能离线读写。旧版加密库保留 `--secure` 参数，需桌面端运行、解锁并开启 API。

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

### 方式二：Streamable HTTP MCP（本地库与云端空间均支持实时联动）

在当前空间开启本机 HTTP API 后，可直接以 Streamable HTTP 接入；云端空间与安全库配置还会附带 `X-MyNote-Vault` 以绑定目标空间：

```json
{
  "mcpServers": {
    "mynote": {
      "url": "http://127.0.0.1:7878/mcp",
      "headers": {
        "Authorization": "Bearer <client-token>",
        "X-MyNote-Vault": "<vault-id>"
      }
    }
  }
}
```

### 方式三：纯离线云端投递（只写，适合无桌面环境/远程脚本）

若仅需在未安装桌面端的机器上离线写入新笔记，可在 **设置 → API 与投递** 复制 `MYNOTE_CLOUD_KEY`，或在 **AI 与 MCP** 复制仅含 `MYNOTE_CLOUD_KEY` 的纯投递配置（只暴露 `create_note`）。命令行同样支持：

```bash
echo '{"title":"周报","body":"- [ ] 整理资料","tags":["项目"],"pinned":false}' | mynote-mcp --capture
```

返回 `queued` 表示密文进入云端队列，桌面端解锁并同步后自动合并。单条加密前数据最多 512 KiB，每个空间每分钟最多 60 次投递，最多积压 500 条。密钥泄露时在设置中重置投递密钥并更新调用端。协议细节见[同步协议](SYNC_PROTOCOL.md)。

### 已实现的 MCP 能力（23 个工具）

- **笔记与归档**：`list_notes`（支持 `archived` 筛选）、`search_notes`（支持 `archived` 筛选，返回 UTF-8 字节偏移与摘要）、`read_note`、`create_note`（标题与正文至少填一项）、`append_to_note`、`update_note`（提交审批提案）、`get_proposal_status`、`archive_note`（归档/取消归档，支持目录作用域与单篇加密笔记）
- **待办与任务**：
  - 独立待办（全库授权）：`list_todos`（支持 `done`/`date`/`query`/`limit`）、`create_todo`（默认今天）、`update_todo`
  - 笔记内复选框：`list_tasks`
- **知识库**：`get_backlinks`、`list_templates`
- **全库管理**（全库授权）：`list_note_history`（仅时间与来源）、`list_trash`、`restore_note`、`list_folders`、`create_folder`、`rename_folder`、`list_tags`、`rename_tag`、`get_vault_info`（含归档数与独立待办数）
- **Resources**：仅列出授权范围内的 `mynote://notes/{id}`，加密笔记隐藏正文。
- **Prompts**：`daily_summary`（汇总近期笔记、独立待办与笔记任务）、`organize_inbox`（整理默认文件夹与标签）

---

## 4. AI Skill

Skill 模板位于 [skills/mynote/SKILL.md](../skills/mynote/SKILL.md)。
在桌面端 **设置 → AI 与 MCP** 点击 **一键安装 Skill**（或 **重新安装 Skill**），会按当前端口生成 `~/.agents/skills/mynote/SKILL.md`。模板不写入令牌和私有路径。更新端口或升级软件后可重新安装。

