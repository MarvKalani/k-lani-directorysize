<p align="center">
  <img src="assets/k-lani-directorysize.webp" alt="k-lani-directorysize" width="260">
</p>

<h1 align="center">K-LANI DirectorySize</h1>

<p align="center">
  <b>See where your disk space went, in seconds.</b><br>
  Disk usage analyzer and two-pane file manager: desktop app, terminal UI and MCP server for AI agents.
</p>

<p align="center">
  <a href="https://ko-fi.com/mkalani"><img src="https://img.shields.io/badge/Ko--fi-support-29abe0?logo=ko-fi&logoColor=white" alt="Ko-fi"></a>
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue" alt="MIT OR Apache-2.0">
  <a href="https://www.npmjs.com/package/@k-lani/k-dirsize"><img src="https://img.shields.io/badge/npm-%40k--lani%2Fk--dirsize-cb3837?logo=npm" alt="npm"></a>
</p>

## Download

| System | Download |
| :-- | :-- |
| **Windows** 10/11 (x64) | **[⬇ k-dirsize-windows-x64.zip](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-windows-x64.zip)** |
| **macOS** Apple Silicon (M-series) | **[⬇ k-dirsize-macos-arm64.zip](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-macos-arm64.zip)** |
| **macOS** Intel | [⬇ k-dirsize-macos-x64.zip](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-macos-x64.zip) |
| **Linux** x64 | **[⬇ k-dirsize-linux-x64.tar.gz](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-linux-x64.tar.gz)** |
| **Linux** ARM64 | [⬇ k-dirsize-linux-arm64.tar.gz](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-linux-arm64.tar.gz) |

Unpack and start **`K-LANI DirectorySize.app`** (macOS) or **`k-dirsize-gui`** (Windows, Linux). `k-dirsize` is the terminal version. No installer.
Windows is not code-signed yet: on first start click *More info → Run anyway*. The macOS app is notarized by Apple. · [All releases & checksums](https://github.com/MarvKalani/k-lani-directorysize/releases)

**With npm** (all systems): `npm i -g @k-lani/k-dirsize`

**Updates:** once a day the desktop app asks `registry.npmjs.org` for the latest version (no personal data; turn it off in Settings). An unpacked Windows or Linux copy updates with one click: the npm package is checked against its published SHA-512, then the app restarts. npm, winget and macOS copies only show how to update.

<details>
<summary><b>macOS</b>: terminal command, Full Disk Access, keys</summary>

- **Terminal command:** copy `k-dirsize` from the zip into your `PATH` (e.g. `/usr/local/bin`) or install it with npm.
- **Full Disk Access:** macOS blocks Mail, Messages, Safari and other apps' data until you allow it; those folders show as *no access*. Add `K-LANI DirectorySize.app` (or your terminal app) under System Settings → Privacy & Security → Full Disk Access, or skip them with *Exclude folders without access* in the error list.
- **Keys:** use `Cmd` wherever `Ctrl` is mentioned (the terminal UI keeps `Ctrl`). On a MacBook hold `fn` for `F3`, `F8`, `F9`. Zoom with `Cmd +` / `Cmd -` / `Cmd 0`.
- **Whole disk:** scanning `/` counts each file once, even though macOS shows the Data volume twice.

</details>

![Ring chart of /usr showing folder sizes and disk usage percentages. The pointer opens lib and returns to /usr.](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-ring-en.gif)

In this scan, `/usr/lib` accounts for 19.4 GB of the 32.5 GB used by `/usr`. Hover over a segment to inspect it, click a folder to explore its contents, or click the center to go back.

**Linux benchmarks.** On a Ryzen 5 7600X with warm filesystem caches, DirectorySize showed the size tree for 540,792 entries in `/usr` in 246 ms and the ring in 308 ms including the click (medians, five launches under Xvfb). [Compare with Baobab, Filelight, QDirStat and command-line tools, or run the tests yourself](docs/LINUX-PERFORMANCE.md).

## What it does

**Simple view** opens by default. Choose a folder or drive and explore the biggest files and folders. The chart and list use the same filtered totals. Scan exclusions, cleanup exceptions, protected data and, by default, system and application directories are left out. A file with a surviving hard link outside this scope cannot release its storage. Right-click a row to hide it and use **Exclusions** to bring it back.

The second step explains the cleanup suggestions for the whole scan. Only low-risk suggestions are selectable here. Nothing is selected initially. The final step lists the exact paths and the space that could become free after emptying the trash. Moving files to trash requires an explicit click. The guided selection is separate from the expert basket.

Choose **Expert mode** to keep working with the same scan, including program and system folders that were scanned. To open it directly next time, select **Settings → On startup → Expert mode**. Existing view and Commander startup preferences are retained.

**Storage profiles.** Open **Simple view → Storage profiles** after a scan. The app combines evidence for development, AI models, photos, video, documents and downloads, disk images and logs. These are storage categories inferred from filenames, folders and sizes. An application can include images, videos and models of its own. Each classified file contributes to at most one category. The first pass uses existing scan metadata.

Choose any combination for **Deep analysis**, or ignore a category across launches. This is a local read-only report. It checks matching-size candidates for identical contents, inspects eligible Rust incremental caches, compares installer versions and shows logical vs allocated disk image sizes. It reads log metadata to flag growth, large files and recent debug names. An open file or a name cannot tell you whether logging was intentional. Check the owning service before changing retention. No profile grants permission to delete or triggers an AI request.

To compare growth, save a daily reference under **Changes in the last 30 days**. Only the day, a scope identifier and totals are saved locally. The oldest matching reference in the last 30 days is used. Without a saved reference the app cannot reconstruct earlier growth.

```sh
k-dirsize profiles /work
k-dirsize profiles /work --only dev,ai,logs --deep --paths
```

**Find what takes the space.** Switch between the size tree and the ring without rescanning. Click a group of small entries to search its contents. Ctrl/Cmd-click ring segments to select several, Shift-click to span siblings and drag the selection into the basket. A fast scan of a folder or a whole drive shows the folder tree with sizes and share bars, the 100 biggest files and the space per file type. The ring chart shows up to six folder levels. Each branch keeps its color as you follow it outward. On Windows, scanning a whole NTFS drive as administrator reads its file table directly.

**Where is the rest?** After scanning a whole drive, k-dirsize compares the space the drive reports as used with what it found in folders and explains the gap: folders without access, snapshots, System Restore, file system overhead, deleted files still held open.

**What is this, can it go?** Well-known big folders and files such as `WinSxS`, `hiberfil.sys`, Docker data, iPhone backups or downloaded AI models get a colored mark: green can go, amber only with the right tool (the command is shown), blue keep.

**Free space safely.** Cleanup separates low-risk entries from rebuildable and uncertain items. A cache tag alone never enables bulk selection. The list includes the trash, caches and installer downloads with a newer matching file or a confirmed installation. Developer rules for build output and dependencies are opt-in. Duplicate files are found by content; a copy can be replaced by a hard link. Collect items from any view in the delete basket, check the total, then move them to the trash; `Ctrl+Z` brings them back.

**Compare photos.** Start with byte-identical files, including metadata. Protect archive folders or rank multiple preferred sources for this comparison and select individual copies, a range with Shift-click, or all eligible copies in a folder. Review which paths stay and how much space you could recover. Move confirmed copies to trash or replace them with hard links on the same volume. Linked paths share file contents and permissions.

For visually similar photos, adjust the similarity threshold and search groups by name or path. The percentage measures a brightness pattern against the reference photo. Different files can score 100%. Choose each photo you want to add to the basket. Use synchronized zoom to inspect details. The A/B view compares two separate folders by file content. Choose **Merge archives** to review and create a separate archive with one copy per byte-identical image. Both originals stay in place. Name conflicts are numbered. Only scanned JPG, PNG and WebP files participate, so keep the sources for other formats and sidecar files. Reviewed groups and preview size can be resumed. Deletion selections are never restored from disk.

**Understand reclaimable space.** The scan counts each hard-linked file once. Cleanup estimates each suggestion separately. The basket considers the combined selection and counts a shared file only when all its names are selected. Moving files to trash keeps the data until permanent deletion.

**Manage hard links.** See how many names a file has, where they appear in the scan, and how much space separate copies might use. Detach one path before editing it independently. Likely tool-managed groups are hidden by default and excluded from desktop detachment. Folder names are a hint. DirectorySize identifies its own groups using the local action log. Other groups have unknown origin. Compare duplicates byte for byte, optionally filter for NuGet-style package paths, and review the exact names before linking. Choose one or more backup folders to write and verify independent copies before linking. Put backups on physically separate devices for protection against drive failure.

**Choose how files share space.** The Hardlinks view defaults to copy-on-write. It verifies an independent filesystem clone before replacing a duplicate and stops if cloning fails. It never falls back to a hard link. Linux uses FICLONE, macOS uses the native clone operation and Windows requests block cloning on compatible volumes. Shared blocks do not protect against drive failure.

For hard links, choose writable or read-only. Write protection affects the source and all linked names. It can block updates and applications can remove it. Keep the local action log to restore the previous permissions. Before updating, unlock the group, then use **Detach folder** to review the scanned paths and required space. **Exclude folder** prevents future linking from or into that directory. It leaves existing links in place.

**Check linked content.** The Hardlinks view can compare one shared file or all filtered groups with their original SHA-512 checksums. For older links, record a trusted starting point first. A detected mismatch stays visible even if the bytes later match again. Checks run on demand and cannot detect a change that was reversed between checks. To recover a file, choose the backup folder and a destination. The recovered bytes must match both the backup checksum and the original reference. Recovery creates a new file without overwriting existing names. Clearing the local action log removes references and permission records.

**Updates matter.** If an updater writes directly to a hard-linked DLL, every linked name sees that update. Only link files that should keep sharing contents and permissions. Package names and versions are hints. They cannot guarantee how third-party software will write to a file.

**Work with files.** Open two panes with `F9`. Each has its own folder tabs, filters and sortable search results. Compare, copy and move, rename, select by pattern, pack and unpack archives, preview pictures and text, edit in the built-in editor or open a terminal in the folder. Back and forward return to the same view, item and scroll position.

**Cleanup history.** Review the last 7, 30, 90 or 365 days. The history separates processed bytes from observed changes in free space. Other disk activity can affect those measurements. History follows the local activity log setting.

**Ask AI directly.** In Cleanup choose Ollama, OpenAI or Anthropic, enter a model ID and review the outgoing question and up to 20 suggestions. Paths are optional and off by default. Each request requires a separate click on **Send once**. Replies are informational. See [AI access and privacy](docs/MCP.md#direct-advice-in-the-desktop-app).

**Reports and automation.** Export the biggest files filtered by type, size and age to CSV, HTML, Excel or PDF, once or every day (Task Scheduler on Windows, a systemd timer on Linux, launchd on macOS). Save snapshots and compare them later to see what grew. AI agents can ask the built-in MCP server.

**In the terminal.** `k-dirsize -t` runs the terminal UI, also over SSH: tree, Top 100, Cleanup and file types, two panes, editor and trash with undo. In Top 100 use `/` to filter by extension, minimum MiB and age in days, then `X` to export the matching list. `i` explains the folder under the cursor, `E` shows where the rest of the drive went.

![Terminal UI: cleanup, explanations, where the rest went](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-tui-cleanup.gif)

| | Desktop app | Terminal UI | Command |
| :-- | :-: | :-: | :-- |
| Folder tree, Top 100, file types | ✓ | ✓ | `scan` |
| Ring chart | ✓ | | |
| Where is the rest? | ✓ | `E` | `scan`, MCP |
| What is this, can it go? | ✓ | `i` | MCP |
| Cleanup finds | ✓ | ✓ | |
| Duplicate files | ✓ | | `duplicates`, `dedupe` |
| Hard links and independent backups | ✓ | | `hardlinks`, `verify-link`, `remember-link`, `detach`, `backup-links`, `verify-backup` |
| Similar photos | ✓ | | |
| Trash with undo, delete basket | ✓ | trash, undo | |
| Two panes, editor, archives | ✓ | ✓ | |
| Filtered reports, daily schedule | ✓ | | `report`, `schedule` |
| Snapshots and comparison | ✓ | | `snapshot`, `compare` |
| Sync folders | | | `sync` |

<details>
<summary><b>More demos</b>: Terminal UI, Commander mode and scan speed</summary>

![Terminal UI](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-tui.gif)
![Commander mode in the terminal](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-commander.gif)
![About 7× faster than du](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-speed.gif)

</details>

## Use

Run `k-dirsize /?` for the full [command-line reference (German)](docs/CLI.md), or `k-dirsize report --help` for one command. The same reference is available offline in the desktop settings.

The [feature checklist and tool comparison (German)](docs/ANALYSE-PLAN.md) covers the desktop and command-line workflows in detail.

```bash
k-dirsize-gui ~             # desktop app (macOS: open the app, or k-dirsize -g ~)
k-dirsize -t ~              # terminal UI (works over SSH)
k-dirsize scan . --top 20   # plain text output for scripts
```

`F8` moves to the trash, `Ctrl+Z` (macOS: `Cmd+Z`, terminal: `u`) undoes it, `F9` opens a second pane. The desktop app shows its keys in the bottom bar, the terminal UI lists them all on `F1`.

## Sync folders

```bash
k-dirsize sync D:\Photos E:\Backup\Photos             # copy new and changed files
k-dirsize sync ~/Photos /mnt/backup/Photos --mirror    # also remove files that are gone from the source
k-dirsize sync ~/Photos /mnt/backup/Photos --dry-run   # only show what would happen
k-dirsize sync ~/Pictures /Volumes/Backup/Pictures     # macOS: external drives are under /Volumes
```

It shows a preview and asks before changing anything. Files are written under a temporary name first, so an interrupted copy never looks complete. `--mirror` moves extra files to the trash, never deletes them. Every run is listed in `k-dirsize log`.

> **No warranty.** k-dirsize cannot detect failing drives, bad cables or memory errors. Check important backups and keep more than one copy. Provided "as is" (see the licenses below).

## For AI agents (MCP)

```bash
claude mcp add k-dirsize -- k-dirsize mcp
```

Your agent can then answer *"why is my disk full?"*: drives and free space, biggest folders, files and file types, search, where the rest of a drive went and what well-known folders are. Read-only by default. The `cleanup` tool offers read-only suggestions and separate plans for idle Rust incremental caches and trash. Cargo plans leave applications and settings outside the compiler cache untouched. Use **Cleanup → Connect an AI assistant (MCP)** for a directory-scoped client setup. Grant Cargo-only moves with `--root <DIR> --allow-cargo-trash`. Enable broader moves with `--allow-trash` and bin emptying separately with `--allow-empty-trash`. [Tools and setup for other clients](docs/MCP.md)

## Support

Free and open source. If it saved you some space: **[ko-fi.com/mkalani](https://ko-fi.com/mkalani)** · More projects: **[k-lani.com](https://k-lani.com)**

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE); third-party licenses are in every download (`THIRD-PARTY-LICENSES.txt`) · [Changelog](CHANGELOG.md) · [Security](SECURITY.md) · [Build from source](docs/BUILD.md)
