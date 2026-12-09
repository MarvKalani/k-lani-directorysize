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

![k-dirsize desktop app](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-gui-cleanup.gif)

<details>
<summary><b>More demos</b>: two panes, editor, terminal UI, speed vs. <code>du</code></summary>

![Two panes: compare, copy, move](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-gui.gif)
![Preview, editor, themes, settings](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-gui-tools.gif)
![Terminal UI](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-tui.gif)
![Commander mode in the terminal](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-commander.gif)
![About 7× faster than du](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-speed.gif)

</details>

## Use

Run `k-dirsize /?` for the full [command-line reference (German)](docs/CLI.md), or `k-dirsize report --help` for one command. The same reference is available offline in the desktop settings.

Open **Analysis** after a scan to explore folder sizes as rings, find duplicate files, or save a snapshot for a later comparison. **Top files** exports the selected columns and filtered results to CSV, HTML, XLSX or PDF. The [feature checklist and tool comparison (German)](docs/ANALYSE-PLAN.md) covers the desktop and command-line workflows.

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

Your agent can then answer *"why is my disk full?"*: drives and free space, biggest folders, files and file types, search. Read-only; add `--allow-trash` to let it move things to the trash. [Tools and setup for other clients](docs/MCP.md)

## Support

Free and open source. If it saved you some space: **[ko-fi.com/mkalani](https://ko-fi.com/mkalani)** · More projects: **[k-lani.com](https://k-lani.com)**

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE); third-party licenses are in every download (`THIRD-PARTY-LICENSES.txt`) · [Changelog](CHANGELOG.md) · [Security](SECURITY.md) · [Build from source](docs/BUILD.md)
