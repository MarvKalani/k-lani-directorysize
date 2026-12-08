<p align="center">
  <img src="assets/k-lani-directorysize.webp" alt="k-lani-directorysize" width="260">
</p>

<h1 align="center">k-dirsize</h1>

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
| **macOS** Apple Silicon (M1–M4) | **[⬇ k-dirsize-macos-arm64.zip](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-macos-arm64.zip)** |
| **macOS** Intel | [⬇ k-dirsize-macos-x64.zip](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-macos-x64.zip) |
| **Linux** x64 | **[⬇ k-dirsize-linux-x64.tar.gz](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-linux-x64.tar.gz)** |
| **Linux** ARM64 | [⬇ k-dirsize-linux-arm64.tar.gz](https://github.com/MarvKalani/k-lani-directorysize/releases/latest/download/k-dirsize-linux-arm64.tar.gz) |

Unpack and start the desktop app: **`K-LANI DirectorySize.app`** on macOS (drag it to *Applications* if you like), **`k-dirsize-gui`** on Windows and Linux. **`k-dirsize`** is the terminal version. No installer.
The macOS app is signed and notarized by Apple. The Windows build is not code-signed yet: click *More info → Run anyway* the first time.
[All releases & checksums](https://github.com/MarvKalani/k-lani-directorysize/releases)

**With npm** (all systems): `npm i -g @k-lani/k-dirsize`

<details>
<summary><b>macOS</b>: terminal command, Full Disk Access, keys</summary>

- **Terminal command:** the zip also contains `k-dirsize`. Copy it to a folder in your `PATH`, e.g. `sudo mkdir -p /usr/local/bin && sudo cp k-dirsize /usr/local/bin/`, or install it with npm. `k-dirsize -g ~` then opens the app, also after you moved it to *Applications*.
- **Full Disk Access:** macOS privacy protection blocks some folders (Mail, Messages, Safari, other apps' containers in `~/Library`) until you allow it. They show up as *no access* after a scan, and each one costs time. Either give the app *Full Disk Access* (System Settings → Privacy & Security → Full Disk Access, add `K-LANI DirectorySize.app`; for the terminal UI add your terminal app) and then use *Check again* on the *Excluded folders* page, or skip them once via *Exclude folders without access* in the scan error list.
- **Keys:** in the desktop app `Cmd` works wherever `Ctrl` is mentioned (`Cmd+Z`, `Cmd+F`, `Cmd+S` in the editor); the terminal UI keeps `Ctrl`. On a MacBook keyboard press `fn` with `F3`, `F8`, `F9` …, or turn on *Use F1, F2, etc. keys as standard function keys* (System Settings → Keyboard → Keyboard Shortcuts → Function Keys).
- **Zoom:** `Cmd +` / `Cmd -` / `Cmd 0`, or the percentage at the top right.
- **Trash:** `F8` moves items to your Trash (`~/.Trash`); undo them in k-dirsize with `Cmd+Z`.
- **Whole disk:** scanning `/` counts your files once. macOS shows the Data volume under `/` as well as under `/System/Volumes/Data`; that second copy is skipped.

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

It always shows a preview first and asks before changing anything. Files are written to a temporary file and renamed when complete, and `--mirror` moves extra files in the target to the trash instead of deleting them. Every run is recorded in `k-dirsize log`.

> **No warranty.** k-dirsize copies carefully, but it cannot detect failing drives, bad cables, memory errors or a file system that loses data. It does not guarantee that files arrive intact on the other side. Check important backups yourself, and keep more than one copy of data you cannot lose. The software is provided "as is", without warranty of any kind (see [LICENSE-MIT](LICENSE-MIT) / [LICENSE-APACHE](LICENSE-APACHE)).

## For AI agents (MCP)

```bash
claude mcp add k-dirsize -- k-dirsize mcp
```

Your agent can then answer *"why is my disk full?"*: drives and free space, biggest folders, files and file types, search. Read-only; add `--allow-trash` to let it move things to the trash. [Tools and setup for other clients](docs/MCP.md)

## Support

Free and open source. If it saved you some space: **[ko-fi.com/mkalani](https://ko-fi.com/mkalani)** · More projects: **[k-lani.com](https://k-lani.com)**

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE); every download also contains `THIRD-PARTY-LICENSES.txt` (licenses of the bundled crates and fonts) and `RUST-STD-COPYRIGHT.html` · [Changelog](CHANGELOG.md) · [Security](SECURITY.md) · [Build from source](docs/BUILD.md)
