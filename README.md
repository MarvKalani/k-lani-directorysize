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

Unpack and start **`k-dirsize-gui`** (desktop app) or **`k-dirsize`** (terminal). No installer.
The builds are not code-signed yet: on Windows click *More info → Run anyway*, on macOS right-click → *Open* the first time.
[All releases & checksums](https://github.com/MarvKalani/k-lani-directorysize/releases)

**With npm** (all systems): `npm i -g @k-lani/k-dirsize`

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
k-dirsize-gui ~             # desktop app
k-dirsize -t ~              # terminal UI (works over SSH)
k-dirsize scan . --top 20   # plain text output for scripts
```

`F8` moves to the trash, `Ctrl+Z` (terminal: `u`) undoes it, `F9` opens a second pane. The desktop app shows its keys in the bottom bar, the terminal UI lists them all on `F1`.

## For AI agents (MCP)

```bash
claude mcp add k-dirsize -- k-dirsize mcp
```

Your agent can then answer *"why is my disk full?"*: drives and free space, biggest folders, files and file types, search. Read-only; add `--allow-trash` to let it move things to the trash. [Tools and setup for other clients](docs/MCP.md)

## Support

Free and open source. If it saved you some space: **[ko-fi.com/mkalani](https://ko-fi.com/mkalani)** · More projects: **[k-lani.com](https://k-lani.com)**

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) · [Changelog](CHANGELOG.md) · [Security](SECURITY.md) · [Build from source](docs/BUILD.md)
