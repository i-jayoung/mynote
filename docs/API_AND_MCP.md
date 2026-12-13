# MyNote 本地 HTTP API、MCP 与 AI Skill 文档

MyNote 提供三种自动化与 AI 接入方式，访问当前已授权的本地笔记库。安全库锁定时返回 HTTP 423 或 VAULT_LOCKED，解锁后沿用原有授权。独立 MCP 对安全库使用桌面端的回环接口，需同时启动桌面应用并启用 API。

---

## 1. 认证与安全

- 本地 HTTP API 默认关闭，不监听端口。从测试版升级时也默认关闭。需要时在设置里开启，后续会记住选择。启用后仅监听本机 127.0.0.1，默认端口 7878。关闭或切换端口会终止现有事件连接。普通本地目录的独立 Stdio MCP 仍可直接访问目录。
- 除 `/v1/health` 外，所有接口均要求携带 Bearer Token：
  ```
  Authorization: Bearer <YOUR_TOKEN>
  ```
- 在桌面端 **设置 → 本地 API** 查看、复制或重置令牌。新版配置文件只含操作系统凭据引用，请勿把引用当成令牌。
- 自动拒绝来自非 `localhost` / `127.0.0.1` 的浏览器 `Origin` 请求，防止网页跨站调用。

---

## 2. 本地 HTTP REST API

| 方法 | 路径 | 说明 |
|---|---|---|
| `GET` | `/v1/health` | 健康检查（无需鉴权） |
| `GET` | `/v1/notes` | 列出或搜索笔记，支持 `?q=&folder=&tag=&pinned=&source=&limit=` |
| `GET` | `/v1/notes/{id}` | 按 ID 或精确标题读取完整笔记（含正文与元数据） |
| `POST` | `/v1/notes` | 新建笔记：`{"title","body","folder","tags","pinned"}` |
| `PATCH` | `/v1/notes/{id}` | 更新笔记；支持 `{"append": "..."}` 在末尾追加内容 |
| `DELETE` | `/v1/notes/{id}` | 将笔记移入应用内回收站 |
| `GET` | `/v1/trash` | 列出已删除笔记 |
| `POST` | `/v1/trash/{id}/restore` | 恢复笔记 |
| `GET` | `/v1/folders` | 列出所有文件夹（含嵌套路径与笔记数） |
| `POST` | `/v1/folders` | 新建文件夹：`{"path": "工作/项目A"}` |
| `PATCH` | `/v1/folders` | 重命名文件夹：`{"oldPath": "...", "newPath": "..."}` |
| `DELETE` | `/v1/folders?path=...` | 删除文件夹（移入回收站） |
| `GET` | `/v1/tags` | 列出所有标签及使用次数 |
| `PATCH` | `/v1/tags` | 重命名标签，传入 `oldTag` 和 `newTag` |
| `DELETE` | `/v1/tags?name=...` | 删除标签，保留笔记 |
| `GET` | `/v1/events` | SSE 实时事件流。推荐使用认证头，兼容 `?token=<TOKEN>`。锁库、换库或重置令牌后需重新连接 |
| `POST` | `/mcp` | Streamable HTTP MCP JSON-RPC 2.0 端点 |

### 示例：创建与追加笔记

```bash
# 请先设置环境变量 MYNOTE_TOKEN，指向设置中复制的本机令牌。
# 新建笔记
curl -X POST http://127.0.0.1:7878/v1/notes \
  -H "Authorization: Bearer $MYNOTE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"title":"AI 每日摘要","folder":"收件箱","tags":["AI"],"body":"## 今日重点\n- 完成架构整理"}'

# 设置 NOTE_ID 后，向已有笔记末尾追加内容
curl -X PATCH "http://127.0.0.1:7878/v1/notes/$NOTE_ID" \
  -H "Authorization: Bearer $MYNOTE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"append":"- [ ] 晚间复盘"}'
```

---

## 3. MCP Server（Claude Desktop / Cursor / Antigravity）

支持两种模式，均在桌面端 **设置 → AI 与 MCP** 中提供一键复制配置：

### 方式一：Stdio MCP

以下示例适用于普通本地目录，可以独立运行。安全库请使用桌面端生成的配置，保留 `--secure` 参数。桌面端需要开启本地 API 并解锁对应库。即使缓存目录被清理，该参数也能防止误建普通库。
```json
{
  "mcpServers": {
    "mynote": {
      "command": "C:\\path\\to\\mynote-mcp.exe",
      "args": ["--vault", "D:\\Notes"]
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
        "Authorization": "Bearer $MYNOTE_TOKEN"
      }
    }
  }
}
```

### 已实现的 MCP 能力
- **16 个工具**包括 `list_notes`、`read_note`、`create_note`、`update_note`、`append_to_note`、`delete_note`、`list_trash`、`restore_note`、`list_folders`、`create_folder`、`rename_folder`、`delete_folder`、`list_tags`、`rename_tag`、`delete_tag` 和 `get_vault_info`。
- **Resources**：`mynote://notes/{id}`（读取任意笔记 Markdown 内容）
- **Prompts**：`daily_summary`（汇总近期笔记并提炼待办）、`organize_inbox`（整理收件箱文件夹与标签）

---

## 4. AI Skill

Skill 模板位于 [skills/mynote/SKILL.md](../skills/mynote/SKILL.md)。
在桌面端 **设置 → AI 与 MCP** 点击 **一键安装 Skill**，会按当前端口生成 `~/.agents/skills/mynote/SKILL.md`。模板不写入令牌和私有笔记库路径。更改端口或升级模板后可重新安装。
