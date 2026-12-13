---
name: mynote
description: Read, search, create, append, restore, and organize Markdown notes, folders, and tags in the user's MyNote desktop app via MCP tools or HTTP API. Use when the user asks to save a note, jot down a memo, look up past notes, summarize notes, extract todos, manage tags, restore deleted notes, or organize folders in MyNote.
---

# MyNote Skill

Use the configured MyNote tools. A secure vault is available only through the running desktop application after local unlock. On HTTP 423 or VAULT_LOCKED, ask the user to unlock MyNote. Never request the master password or recovery key.

## Connection Priority

1. **MCP Server (preferred)**: If the `mynote` MCP server is connected (Stdio or Streamable HTTP), call its tools directly:
   - **Notes**:
     - `list_notes(query?, folder?, tag?, pinned?, source?, limit?)`
     - `read_note(id)` (accepts note ID or exact title)
     - `create_note(title, body?, folder?, tags?, pinned?)`
     - `update_note(id, title?, body?, folder?, tags?, pinned?)`
     - `append_to_note(id, content)`
     - `delete_note(id)` (moves note to MyNote's in-app Recycle Bin `.trash/`)
   - **Recycle Bin**:
     - `list_trash()`
     - `restore_note(id)`
   - **Folders**:
     - `list_folders()`, `create_folder(path)`, `rename_folder(old_path, new_path)`, `delete_folder(path)`
   - **Tags & Vault**:
     - `list_tags()`, `rename_tag(old_tag, new_tag)`, `delete_tag(tag)`, `get_vault_info()`

2. **HTTP API (fallback when MyNote is running)**:
   - Listens on `0.0.0.0:{{API_PORT}}` (local access: `http://127.0.0.1:{{API_PORT}}`, LAN access: `http://<host-ip>:{{API_PORT}}`)
   - Use the configured Bearer credential. Never read credentials from local files.
   - Endpoints:
     - `GET /v1/health` (no auth required; returns active port & status)
     - `GET /v1/notes?q=&folder=&tag=&pinned=&source=&limit=`
     - `GET /v1/notes/{id}`
     - `POST /v1/notes` (`{"title","body","folder","tags","pinned"}`)
     - `PATCH /v1/notes/{id}` (`{"title","body","append","folder","tags","pinned"}`)
     - `DELETE /v1/notes/{id}` (moves to `.trash/`)
     - `GET /v1/trash`, `POST /v1/trash/{id}/restore`
     - `GET /v1/folders`, `POST /v1/folders` (`{"path"}`), `PATCH /v1/folders` (`{"oldPath","newPath"}`), `DELETE /v1/folders?path=...`
     - `GET /v1/tags`, `PATCH /v1/tags` (`{"oldTag","newTag"}`), `DELETE /v1/tags?name=...`
     - `GET /v1/events?token=<token>` (SSE real-time change stream)
     - `POST /mcp` (Streamable HTTP JSON-RPC 2.0 MCP endpoint, supports single & batch requests)

## Conventions & Safety Rules

- **Encrypted notes (`encrypted: true`)**: Body content is encrypted locally on disk and cannot be read or overwritten via MCP/API (only metadata such as title, folder, tags, and pinned status can be inspected/updated). Skip encrypted notes when summarizing content and inform the user if they ask about one.
- Write clean GitHub-Flavored Markdown: headings (`##`), checklists (`- [ ]`), tables, fenced code blocks, and quotes.
- Default folder for new quick notes or AI summaries is `收件箱` unless the user specifies another folder.
- Prefer `append_to_note` (or `PATCH` with `append`) over overwriting when adding entries to an existing log or daily note.
- Confirm with the user before deleting notes, folders, or tags. Never delete the default `收件箱` folder.
