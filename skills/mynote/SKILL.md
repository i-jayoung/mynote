---
name: mynote
description: Queue end-to-end encrypted new notes in a MyNote cloud account, or read and organize a separately authorized local MyNote vault. Use when the user asks to save a note, jot down a memo, look up past notes, summarize notes, extract todos, manage tags, restore deleted notes, or organize folders in MyNote.
---

# MyNote Skill

## Cloud account (v0.6.0+)

- Use the configured `mynote-cloud` server (`mynote-mcp --cloud`) for cloud notes. Its only tool is `create_note(title?, body?, folder?, tags?, pinned?)`. Supply a nonempty title or body. Never send a plaintext note or the exported key directly to the Worker.
- When the user requests a cloud capture without a connected MCP server, run the bundled `mynote-mcp --capture` with one UTF-8 JSON object on stdin and an already configured `MYNOTE_CLOUD_KEY` in the process environment. The helper encrypts locally. Do not put the key in command arguments, prompts, logs or files. If access is missing, direct the user to Settings → Cloud API or AI & MCP.
- Report `queued` as accepted for later desktop sync. Do not claim the note has already merged. If a request times out, do not automatically create another note. Cloud mode cannot search, read, update or delete notes. Never fall back to a local vault when a cloud operation fails or vice versa. If the intended space is unclear, ask first.

## Local vault

Use the configured MyNote tools. Stdio and HTTP MCP require a per-client credential issued by the desktop app. Respect the granted folder scope and never switch transports to bypass an authorization failure. A secure vault is available only through the running desktop application after local unlock. On HTTP 423 or VAULT_LOCKED, ask the user to unlock MyNote. Never request the master password or recovery key.

### Local connection priority

1. **MCP Server (preferred)**: If the `mynote` MCP server is connected (Stdio or Streamable HTTP), call its tools directly:
   - **Notes**:
     - `list_notes(query?, folder?, tag?, pinned?, source?, limit?)`
     - `search_notes(query, limit?)` returns snippets and UTF-8 byte offsets.
     - `list_tasks(checked?, limit?)`, `get_backlinks(id, limit?)`, `list_templates(limit?)` (read-only, ordinary notes only).
     - `read_note(id)` (accepts note ID or exact title)
     - `create_note(title, body?, folder?, tags?, pinned?)`
     - `update_note(id, title?, body?, folder?, tags?, pinned?)` submits a proposal for approval in the desktop app.
     - `append_to_note(id, content)`
     - `get_proposal_status(id)` returns pending, approved or rejected. Never report pending edits as applied.
   - **Recycle Bin**:
     - `list_note_history(id)` lists timestamps and sources for full-vault clients. Revision text stays local.
     - `list_trash()`
     - `restore_note(id)`
   - **Folders**:
     - `list_folders()`, `create_folder(path)`, `rename_folder(old_path, new_path)`
   - **Tags & Vault**:
     - `list_tags()`, `rename_tag(old_tag, new_tag)`, `get_vault_info()`

2. **HTTP API (fallback when MyNote is running)**:
   - Disabled by default. When enabled, listens only on `http://127.0.0.1:{{API_PORT}}`.
   - Use the configured Bearer credential. Never read credentials from local files.
   - Endpoints:
     - `GET /v1/health` (no auth required; returns active port & status)
     - `GET /v1/notes?q=&folder=&tag=&pinned=&source=&limit=`
     - `GET /v1/notes/{id}`
     - `POST /v1/notes` (`{"title","body","folder","tags","pinned"}`)
     - `PATCH /v1/notes/{id}` (`{"title","body","append","folder","tags","pinned"}`)
     - `GET /v1/trash`, `POST /v1/trash/{id}/restore`
     - `GET /v1/folders`, `POST /v1/folders` (`{"path"}`), `PATCH /v1/folders` (`{"oldPath","newPath"}`)
     - `GET /v1/tags`, `PATCH /v1/tags` (`{"oldTag","newTag"}`)
     - `GET /v1/events` (SSE real-time change stream, use the Authorization header)
     - `POST /mcp` (Streamable HTTP JSON-RPC 2.0 MCP endpoint, single requests or batches of up to 100)

## Conventions & Safety Rules

- **Encrypted notes (`encrypted: true`)**: Body content is encrypted locally on disk and cannot be read or overwritten via MCP/API (only metadata such as title, folder, tags, and pinned status can be inspected). Skip encrypted notes when summarizing content and inform the user if they ask about one.
- Write clean GitHub-Flavored Markdown: headings (`##`), checklists (`- [ ]`), tables, fenced code blocks, and quotes.
- Omit the folder for quick notes unless the user specifies one. The server defaults to the granted directory or the vault’s default folder (默认文件夹). Use the exact paths returned by `list_folders` for explicit destinations. An older vault may store the displayed 默认文件夹 at 收件箱. If both names exist, keep them separate.
- Keep `_mynote_todos.md` and its metadata intact. Manage independent tasks in the desktop app. To add a checklist to an ordinary note, use a Markdown task line such as `- [ ] Follow up`.
- Prefer `append_to_note` (or `PATCH` with `append`) over overwriting when adding entries to an existing log or daily note.
- External deletion is disabled. Note PATCH requests other than a pure append require desktop approval and return HTTP 202.
