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
| `action_log` | recent trash, move, copy and restore actions within the configured roots |
| `cleanup` | compact, session-local cleanup plans for Cargo build directories and the current user’s trash |
| `move_to_trash` | only with `--allow-trash`: recoverable, logged, undoable; never deletes permanently |

- Read-only by default. `k-dirsize mcp --allow-trash` adds `move_to_trash`.
- Use `--root <DIR>` (repeatable) to restrict path-based operations and action-log paths to specific directory trees. `disk_overview` remains a drive inventory. Sensitive user directories (`~`, `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`) are always protected from `move_to_trash`.
- Paths must be absolute; `~` is expanded.
- Scan tools report bytes and human-readable sizes; cleanup reports whole decimal MB. Cached scan tools say how old their scan is; pass `rescan: true` after files changed.
- Stays on one file system unless `cross_filesystems: true`, like `du -x`.
- On macOS, a scan of `/` or the startup disk includes the Data volume's visible folders through macOS firmlinks. The scanner skips their duplicate tree under `/System/Volumes/Data` when encountered inside a scan. Start at `/System/Volumes/Data` to scan only that volume. Entries in `analyze_directory` that are well-known places (`WinSxS`, `hiberfil.sys`, Docker data, AI model caches …) carry `about` with `can_delete` (`yes`, `only_with_tool`, `no`), what it is and how to free the space; prefer the named tool over moving such folders to the trash. After a scan of a whole drive, `scan.drive_check` compares the space the drive reports as used with what the scan found and lists likely reasons for a difference (folders without access, snapshots, file system bookkeeping); `approximate: true` marks pooled file systems such as btrfs, ZFS and APFS. Check `scan.skipped_unreadable` for access errors, and use `disk_overview` to measure the change in free space after cleanup.
- Actions are logged like in the app. If the action log is set to *this session only*, the log lives in the memory of this MCP server process.
- Protocol versions 2025-06-18, 2025-03-26 and 2024-11-05. No extra dependencies: the JSON handling is built in.

## Cleanup in one tool

Connecting and listing tools sends only the schema. No filesystem walk or manifest is generated until a tool is called. `cleanup` defaults to a read-only preview. File identities and the manifest stay in the server process. Keep the same stdio session for follow-up calls. The four most recently created plans are retained; an expired ID requires a fresh preview.

| Call | Effect |
|---|---|
| `{"kind":"cargo_target","path":"/work"}` | Find actual `target` directories next to a Cargo manifest with a Cargo marker. Respect scan exclusions. |
| `{"kind":"trash"}` | Preview the current user's accessible system bins. An optional absolute `path` limits discovery to bins below it. |
| `{"action":"apply","plan_id":"p_…","include_only":[1,8],"exclude_patterns":["*.mp3"]}` | Apply that selection to the stored manifest. Cargo moves require `--allow-trash`; irreversible bin removal requires the separate `--allow-empty-trash` flag. |
| `{"action":"empty_trash","exclude_patterns":["*.mp3"]}` | With `--allow-empty-trash`, capture and empty the eligible bin contents in one call. Each direct call captures a new plan. |

A default preview lists up to ten candidate roots, largest first, with one base path. Use `format:"list"` for `[id,relative_path,allocated_mb,entry_count]` rows, or `"tree"` for shared directory prefixes under `p`. The default `"auto"` chooses the shorter serialized representation. Very deep trees combine the suffix into a slash-separated key after 47 levels. IDs refer to individual paths within the manifest and are the same in either format.

- Ordinary plans skip each candidate whose selected contents occupy less than 1 MB after exclusions. The threshold applies to a whole Cargo target or top-level trash item, so many small files can qualify together. Direct `empty_trash` includes small items as well. Sizes use 1 MB = 1,000,000 bytes, truncated toward zero. `total_mb` is calculated from the combined allocation before rounding; expanded children and direct-empty receipts can show 0 MB.
- `limit:0` returns just totals and an empty page. `limit` can be 0–100. Pass `next_cursor` back as `cursor` with the returned plan ID. `expand:ID` previews that directory's immediate selected children and their IDs. Totals describe the whole selection; pages and expansions only change the view.
- `include_only` omitted selects the whole plan; `[]` selects nothing. `exclude_ids` and `exclude_patterns` take precedence. IDs select a subtree. Up to 128 case-insensitive basename patterns with `*` and `?` apply at every depth. Unknown IDs reject the request before any removal. Excluded files and their parent directories are retained.
- For a dry run of a selection, call `preview` with the plan ID and filters. A narrowed preview returns a new plan ID with those exclusions bound. Use **that returned ID** for `apply`. Applying affects the entire selected plan, including entries outside the displayed page.
- A candidate whose contents or identity changed since preview is skipped. New top-level trash arrivals are outside the plan. Mutation results append a status to each row: `trashed`, `removed`, `changed`, `skipped`, or `partial`. Applied totals count successful entries and report their estimated allocated space in whole MB. When available, the signed `observed_free_delta_mb` reports free-space change in whole MB across affected volumes, including concurrent system activity. Moving a build to trash keeps its data recoverable. A busy filesystem is not a transaction: concurrent changes during apply can produce a partial result. On Unix a build move that would require a cross-volume copy is skipped.
- Retry `apply` with the same plan ID for its cached receipt, also available in pages. Reusing an applied ID with conflicting filters is an error. Start a new preview to retry failed entries. A request exceeding one million snapshot entries or a candidate depth of 256 fails before applying.
- Freedesktop bins use verified payload and `.trashinfo` pairs; macOS also supports Finder trash. Windows uses the current token's SID and matching Recycle Bin payload/metadata pairs on discovered drives. Trash paths in the output use a virtual `trash:/` base. Under `--root`, both payload and any companion metadata must be in scope. Inaccessible or unrecognized items are left in place. Symlinks are treated as entries; their targets are never traversed by the manifest.

## MCP Registry release

`server.json` describes the read-only stdio launch. Keep its two version fields in sync with `npm/dirsize/package.json` and keep its name in sync with that package's `mcpName`. Publish the matching npm release before submitting the descriptor so the Registry can verify the package. Authenticate with the GitHub identity that controls the descriptor's namespace. The [Registry quickstart](https://github.com/modelcontextprotocol/registry/blob/main/docs/modelcontextprotocol-io/quickstart.mdx) documents validation and publication.
