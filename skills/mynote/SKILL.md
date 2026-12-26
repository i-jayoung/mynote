---
name: mynote
description: Read, search, create, archive, and organize notes and independent todos in both local vaults and end-to-end encrypted MyNote cloud accounts via MCP or loopback HTTP API, with automatic encrypted cloud capture fallback when desktop is offline. Use when the user asks to save a note, jot down a memo, look up past notes, summarize notes, manage todos or checklists, archive notes, manage tags, restore deleted notes, or organize folders in MyNote.
---

# MyNote Skill

## Unified Local & Cloud Capabilities

Both **local vaults** and **logged-in encrypted cloud accounts** support the full MCP toolset and full loopback HTTP API (`http://127.0.0.1:{{API_PORT}}`) whenever the MyNote desktop app is open, unlocked, and has API enabled for that space.

- **Space isolation**: Local vault and each cloud account have independent API switches, Bearer tokens, and per-client MCP grants. Never fall back from a cloud account to a local vault or vice versa; if the intended space is unclear, ask first.
- **Lock protection**: App Lock or Vault Lock immediately blocks all loopback API and MCP requests with HTTP `423` / `VAULT_LOCKED`. When locked, ask the user to unlock MyNote on desktop—never request passwords or recovery keys.
- **Cloud seamless fallback (`mynote-mcp --cloud`)**:
  - **Hybrid mode (`MYNOTE_MCP_TOKEN` + `MYNOTE_CLOUD_KEY` + `--vault-id`)**: When desktop is open, unlocked, and on that cloud space, all 23 MCP tools run live and sync automatically across devices. If desktop is closed, offline, locked, or switched to another space, `create_note` automatically encrypts locally and queues to the cloud capture inbox (`status: "queued"`, `mode: "cloud_fallback"`), while read/search/update tools report the offline or locked state cleanly.
  - **Scoped cloud mode (`MYNOTE_MCP_TOKEN` + `--vault-id`, no `MYNOTE_CLOUD_KEY`)**: Enforces the granted folder scope against the unlocked desktop cloud space.
  - **Write-only cloud mode (`MYNOTE_CLOUD_KEY` only, or CLI `mynote-mcp --capture`)**: Exposes only `create_note(title?, body?, folder?, tags?, pinned?)`. For CLI fallback without a connected MCP server, pipe one UTF-8 JSON object to `mynote-mcp --capture` using `MYNOTE_CLOUD_KEY` from the process environment (never pass the key in arguments, prompts, logs, or files, and never send plaintext to the Worker).
  - Always report `queued` / `cloud_fallback` honestly as queued for the next desktop sync—never claim it has already merged. If a capture request times out, do not automatically retry with a new envelope without checking first.

## Connection Priority

1. **MCP Server (preferred)**: Use the connected `mynote` MCP server (Stdio or Streamable HTTP). Respect the granted folder scope and never switch transports to bypass an authorization failure.
   - **Notes & Archive**:
     - `list_notes(query?, folder?, tag?, pinned?, archived?, source?, limit?)` (`archived`: `true` = archived only, `false` = active only, omit = all)
     - `search_notes(query, archived?, limit?)` returns snippets, `archivedAt` when archived, and zero-based UTF-8 byte offsets.
     - `read_note(id)` (accepts note ID or exact title; encrypted notes return metadata + notice only)
     - `create_note(title?, body?, folder?, tags?, pinned?)` (supply at least a non-empty `title` or `body`)
     - `append_to_note(id, content)` (appends immediately without overwriting)
     - `update_note(id, title?, body?, folder?, tags?, pinned?)` submits a proposal for desktop approval (`status: "pending"`).
     - `get_proposal_status(id)` returns `pending`, `approved`, or `rejected`. Never report pending edits as applied.
     - `archive_note(id, archived?)` archives (`archived: true`, default) or unarchives (`archived: false`) a note without modifying body or folder.
   - **Todos & In-Note Tasks** *(always check BOTH when reviewing the user's tasks!)*:
     - **Independent todos (`_mynote_todos.md`, full-vault scope)**:
       - `list_todos(done?, date?, query?, limit?)` (`date` accepts `YYYY-MM-DD` or `"today"`)
       - `create_todo(text, date?)` (`date` defaults to today)
       - `update_todo(id, text?, date?, done?)` (toggle completion, reschedule, or edit text)
     - **In-note Markdown checkboxes**:
       - `list_tasks(checked?, limit?)` (ordinary unencrypted notes only)
   - **Knowledge, History & Recycle Bin**:
     - `get_backlinks(id, limit?)`, `list_templates(limit?)`
     - `list_note_history(id)` (full-vault only; timestamps and sources only, no revision text)
     - `list_trash()`, `restore_note(id)`
   - **Folders, Tags & Vault Info** (full-vault scope):
     - `list_folders()`, `create_folder(path)`, `rename_folder(old_path, new_path)`
     - `list_tags()`, `rename_tag(old_tag, new_tag)`
     - `get_vault_info()` (includes note, archived, encrypted, trash, folder, tag, and independent todo counts)

2. **Loopback HTTP API (fallback when desktop is running & unlocked)**:
   - Disabled by default per space. When enabled, listens only on `http://127.0.0.1:{{API_PORT}}` with that space's dedicated Bearer token (never read secrets from local files).
   - Endpoints:
     - `GET /v1/health` (no auth; returns active space `"local"|"cloud"`, `locked`, `apiEnabled`, `port`, `version`)
     - `GET /v1/notes?q=&folder=&tag=&pinned=&archived=&source=&limit=`
     - `GET /v1/notes/{id}`
     - `POST /v1/notes` (`{"title","body","folder","tags","pinned"}`)
     - `PATCH /v1/notes/{id}` (pure `{"append":"..."}` applies immediately; any other change returns HTTP `202` with proposal `id`)
     - `POST /v1/notes/{id}/archive` (`{"archived": true|false}`, defaults to `true`)
     - `GET /v1/archive?limit=`
     - `GET /v1/proposals/{id}`
     - `GET /v1/tasks?checked=&limit=`
     - `GET /v1/todos?done=&date=&q=&limit=`
     - `POST /v1/todos` (`{"text","date"}`)
     - `PATCH /v1/todos/{id}` (`{"text","date","done"}`)
     - `GET /v1/trash`, `POST /v1/trash/{id}/restore`
     - `GET /v1/folders`, `POST /v1/folders` (`{"path"}`), `PATCH /v1/folders` (`{"oldPath","newPath"}`)
     - `GET /v1/tags`, `PATCH /v1/tags` (`{"oldTag","newTag"}`)
     - `GET /v1/events` (SSE real-time change stream; prefer the `Authorization` header)
     - `POST /mcp` (Streamable HTTP JSON-RPC 2.0 MCP endpoint, optional `X-MyNote-Vault` header, batches up to 100)

## Conventions & Safety Rules

- **Encrypted notes (`encrypted: true`)**: Body content is encrypted locally and cannot be read or overwritten via MCP/API (metadata like title, folder, tags, pinned, and archive status remains inspectable, and `archive_note` works without exposing plaintext). Skip encrypted bodies when summarizing and inform the user if they ask about one.
- **Todos vs. note checklists**: When asked for pending tasks or today's plan, inspect **both** `list_todos` (independent todos) and `list_tasks` (in-note checkboxes). Use `create_todo` / `update_todo` for standalone todos—never try to read or overwrite `_mynote_todos.md` as a note.
- **Archived notes**: By default `list_notes` includes archived notes unless `archived: false` is passed. Pass `archived: false` for active-only views or `archived: true` to review archived items.
- Write clean GitHub-Flavored Markdown: headings (`##`), checklists (`- [ ]`), tables, fenced code blocks, and quotes.
- Omit `folder` for quick notes unless specified; the server defaults to the granted directory or the vault's default folder (`默认文件夹`). Always use exact paths from `list_folders` (an older vault may store the displayed `默认文件夹` at `收件箱`; if both exist, keep them separate).
- Prefer `append_to_note` (or `PATCH` with `append`) over overwriting when adding entries to logs or daily notes.
- External deletion (`delete_note`, `delete_folder`, `delete_tag`, `delete_todo`, and HTTP `DELETE`) is disabled. Note edits other than pure append require desktop approval (`HTTP 202` / `pending`).

