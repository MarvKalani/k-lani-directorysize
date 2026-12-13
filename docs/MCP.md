# k-dirsize as an MCP server

`k-dirsize mcp` speaks the [Model Context Protocol](https://modelcontextprotocol.io) over stdio. An AI agent can ask *"why is my disk full?"* and gets structured answers in about a second instead of parsing `du` output. The scanned tree stays in memory, so follow-up questions about subfolders need no rescan.

## Direct advice in the desktop app

Open **Cleanup → Ask AI directly**. Choose the provider, enter an available model ID and optionally ask a question. The system curl executable is required. The model service and any associated charges are managed by the user.

| Provider | Endpoint | Access |
| --- | --- | --- |
| [Ollama](https://docs.ollama.com/api/chat) | http://127.0.0.1:11434/api/chat | Start the local service and choose a local model. |
| [OpenAI](https://platform.openai.com/docs/api-reference/chat/create) | https://api.openai.com/v1/chat/completions | Set OPENAI_API_KEY in the GUI process environment. |
| [Anthropic](https://platform.claude.com/docs/en/api/messages/create) | https://api.anthropic.com/v1/messages | Set ANTHROPIC_API_KEY in the GUI process environment. |

The preview shows the provider, model and message. A request contains the question and at most 20 visible suggestions in the current folder with rule, risk and whole MB. Relative paths require opting in. Review free text for sensitive information. The app does not read photo contents or other file contents into the request. **Send once** approves only the displayed request. The service may charge for or retain the data. A local service can forward requests if configured to do so.

The direct assistant shows text only. It has no filesystem tools and no access to the MCP grants below. API keys are not saved to settings or passed as command-line arguments. Keep them out of the question.

## Delegate a cleanup from the desktop

Open **Cleanup → Connect an AI assistant (MCP)**. Check the directory, copy the server configuration into a trusted MCP client, reconnect and paste the request. The companion CLI must be alongside the GUI for this shortcut. Copying does not start a client, upload a scan or authorize a remote service. The client decides what it sends to its model provider. File names, paths, activity history and disk information can be sensitive.

Start read-only. For example, ask the assistant to explain which large folders are rebuildable, which need a package manager and which should be left alone. Check unfamiliar names independently.

To delegate Cargo cleanup only, enable the checkbox before copying the configuration. The equivalent invocation is:

```sh
k-dirsize mcp --root /absolute/path/to/work --allow-cargo-trash
```

This grant is valid for the lifetime of the server. It requires a root and cannot be combined with either broader write flag. The agent can preview and apply eligible Rust compiler cache plans **without another desktop confirmation** under the configured roots. The server verifies the manifest and checks the Cargo lock again before acting. There is no general move tool or permanent removal under this grant. Limit the scope and exclude any directories that need to stay intact. The drive inventory remains visible. Remove the flag from the client configuration and restart the server to revoke it. Changing the checkbox does not modify existing clients.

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

Connecting and listing tools sends only the schema. No filesystem walk or manifest is generated until a tool is called. `cleanup` defaults to a read-only preview. File identities and the manifest stay in the server process. Keep the same stdio session for follow-up calls. The four most recently used plans are retained; an expired ID requires a fresh preview.

| Call | Effect |
|---|---|
| `{"kind":"suggestions","path":"/work"}` | Read-only list using the saved cleanup rules. Returns `[path,MB,risk,rule]`, no actionable IDs. Each call rescans. |
| `{"kind":"cargo_target","path":"/work"}` | Explicitly inspect Rust incremental caches. Only low-risk caches enter the plan. Honors scan and cleanup path exclusions. |
| `{"kind":"trash"}` | Preview the current user's accessible system bins. An optional absolute `path` limits discovery to bins below it. |
| `{"action":"apply","plan_id":"p_…","include_only":[1,8],"exclude_patterns":["*.mp3"]}` | Apply that selection to the stored manifest. Cargo moves require `--allow-cargo-trash` or `--allow-trash`; irreversible bin removal requires the separate `--allow-empty-trash` flag. |
| `{"action":"empty_trash","exclude_patterns":["*.mp3"]}` | With `--allow-empty-trash`, capture and empty the eligible bin contents in one call. Each direct call captures a new plan. |

The desktop, TUI and `suggestions` use the configured rules. Rust suggestions are opt-in. The dedicated `cargo_target` request explicitly asks for a Rust check independently of the desktop choice. The `risk` field uses `low`, `rebuild` or `review`. Protected locations do not become suggestions. A generic cache tag alone never permits automatic cleanup. The general-purpose `--allow-trash` grant is broader than a cleanup plan. Direct requests for recognized Cargo targets or their children must use a cleanup plan instead.

A Cargo plan targets only `target/[<triple>/]{debug,release}/incremental` under a recognized Cargo project. It checks crate and session names, recognized compiler outputs, and a dependency graph. A recent modification (under 24 hours), unknown contents, symbolic links, missing or busy Cargo locks, detected active use or a backup location prevent automatic selection. On Linux, visible process handles provide an extra best-effort check. Build executables, `deps`, SDKs, release packages and adjacent settings are outside this scope. The next build may take longer. The optional `withheld` counts describe rejected cache directories, not files that will be removed. The trash operation remains separate and can permanently remove files with its own grant.

A default preview lists up to ten candidate roots, largest first, with one base path. Use `format:"list"` for `[id,relative_path,allocated_mb,entry_count]` rows, or `"tree"` for shared directory prefixes under `p`. The default `"auto"` chooses the shorter serialized representation. Very deep trees combine the suffix into a slash-separated key after 47 levels. IDs refer to individual paths within the manifest and are the same in either format.

- Ordinary plans skip each candidate whose selected contents occupy less than 1 MB after exclusions. The threshold applies separately to each incremental cache or top-level trash item after filtering. Small children can qualify together. A hard-linked file counts toward that threshold only if the candidate contains all of its names. Direct `empty_trash` includes small items as well. Sizes use 1 MB = 1,000,000 bytes, truncated toward zero. `total_mb` is calculated from the combined allocation before rounding; expanded children and direct-empty receipts can show 0 MB.
- Hard links count once in the estimate when every name on the volume is included in the selected candidates. A surviving name, even outside the scan, keeps the allocation. Applied totals count only successful operations. Moving a cache to trash defers reclamation until its contents are permanently removed.
- `limit:0` returns just totals and an empty page. `limit` can be 0–100. Pass `next_cursor` back as `cursor` with the returned plan ID. `expand:ID` previews that directory's immediate selected children and their IDs. Totals describe the whole selection; pages and expansions only change the view.
- `include_only` omitted selects the whole plan; `[]` selects nothing. `exclude_ids` and `exclude_patterns` take precedence. IDs select a subtree. Up to 128 case-insensitive basename patterns with `*` and `?` apply at every depth. Unknown IDs reject the request before any removal. Excluded files and their parent directories are retained.
- For a dry run of a selection, call `preview` with the plan ID and filters. A narrowed preview returns a new plan ID with those exclusions bound. Use **that returned ID** for `apply`. Applying affects the entire selected plan, including entries outside the displayed page.
- A candidate whose contents or identity changed since preview is skipped. New top-level trash arrivals are outside the plan. Mutation results append a status to each row: `trashed`, `removed`, `changed`, `skipped`, or `partial`. Applied totals count successful entries and report their estimated allocated space in whole MB. When available, the signed `observed_free_delta_mb` reports free-space change in whole MB across affected volumes, including concurrent system activity. Moving a build to trash keeps its data recoverable. A busy filesystem is not a transaction: concurrent changes during apply can produce a partial result. On Unix a build move that would require a cross-volume copy is skipped.
- Retry `apply` with the same plan ID for its cached receipt, also available in pages. Reusing an applied ID with conflicting filters is an error. Start a new preview to retry failed entries. There is no fixed one-million-entry ceiling. Manifests use a storage budget based on available memory (one eighth on Linux when available, otherwise 512 MiB) and account for path lengths. Exceeding the budget or nesting deeper than 256 levels fails before applying.
- Freedesktop bins use verified payload and `.trashinfo` pairs; macOS also supports Finder trash. Windows uses the current token's SID and matching Recycle Bin payload/metadata pairs on discovered drives. Trash paths in the output use a virtual `trash:/` base. Under `--root`, both payload and any companion metadata must be in scope. Inaccessible or unrecognized items are left in place. Symlinks are treated as entries; their targets are never traversed by the manifest.

## MCP Registry release

`server.json` describes the read-only stdio launch. Keep its two version fields in sync with `npm/dirsize/package.json` and keep its name in sync with that package's `mcpName`. Publish the matching npm release before submitting the descriptor so the Registry can verify the package. Authenticate with the GitHub identity that controls the descriptor's namespace. The [Registry quickstart](https://github.com/modelcontextprotocol/registry/blob/main/docs/modelcontextprotocol-io/quickstart.mdx) documents validation and publication.
