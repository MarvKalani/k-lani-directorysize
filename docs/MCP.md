# k-dirsize as an MCP server

`k-dirsize mcp` speaks the [Model Context Protocol](https://modelcontextprotocol.io) over stdio. An AI agent can ask *"why is my disk full?"* and gets structured answers in about a second instead of parsing `du` output. The scanned tree stays in memory, so follow-up questions about subfolders need no rescan.

## Setup

Claude Code:

```bash
claude mcp add k-dirsize -- k-dirsize mcp
```

Other clients (Claude Desktop, Cursor, VS Code, …), works without a global install:

```json
{
  "mcpServers": {
    "k-dirsize": { "command": "npx", "args": ["-y", "@k-lani/k-dirsize", "mcp"] }
  }
}
```

If you downloaded a release instead, use the full path to `k-dirsize` (`k-dirsize.exe` on Windows) as `command` and `["mcp"]` as `args`.

## Tools

| Tool | Returns |
| :-- | :-- |
| `disk_overview` | drives with total, used and free space |
| `analyze_directory` | total size and the largest entries, nested up to 4 levels |
| `largest_files` | the biggest single files below a folder |
| `file_types` | space per file extension |
| `find_entries` | files or folders by name or wildcard (`*.iso`), biggest first |
| `action_log` | recent trash, move, copy and restore actions |
| `move_to_trash` | only with `--allow-trash`: recoverable, logged, undoable; never deletes permanently |

- Read-only by default. `k-dirsize mcp --allow-trash` adds `move_to_trash`.
- Use `--root <DIR>` (repeatable) to restrict all tools and `move_to_trash` to specific directory trees (recommended together with `--allow-trash`). Sensitive user directories (`~`, `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`) are always protected from `move_to_trash`.
- Paths must be absolute; `~` is expanded.
- Sizes come as bytes plus a human-readable string. Every result says how old its scan is; pass `rescan: true` after files changed.
- Stays on one file system unless `cross_filesystems: true`, like `du -x`.
- On macOS, a scan of `/` or the startup disk includes the Data volume's visible folders through macOS firmlinks. The scanner skips their duplicate tree under `/System/Volumes/Data` when encountered inside a scan. Start at `/System/Volumes/Data` to scan only that volume. Entries in `analyze_directory` that are well-known places (`WinSxS`, `hiberfil.sys`, Docker data, AI model caches …) carry `about` with `can_delete` (`yes`, `only_with_tool`, `no`), what it is and how to free the space; prefer the named tool over moving such folders to the trash. After a scan of a whole drive, `scan.drive_check` compares the space the drive reports as used with what the scan found and lists likely reasons for a difference (folders without access, snapshots, file system bookkeeping); `approximate: true` marks pooled file systems such as btrfs, ZFS and APFS. Check `scan.skipped_unreadable` for access errors, and use `disk_overview` to measure the change in free space after cleanup.
- Actions are logged like in the app. If the action log is set to *this session only*, the log lives in the memory of this MCP server process.
- Protocol versions 2025-06-18, 2025-03-26 and 2024-11-05. No extra dependencies: the JSON handling is built in.

## MCP Registry release

`server.json` describes the read-only stdio launch. Keep its two version fields in sync with `npm/dirsize/package.json` and keep its name in sync with that package's `mcpName`. Publish the matching npm release before submitting the descriptor so the Registry can verify the package. Authenticate with the GitHub identity that controls the descriptor's namespace. The [Registry quickstart](https://github.com/modelcontextprotocol/registry/blob/main/docs/modelcontextprotocol-io/quickstart.mdx) documents validation and publication.
