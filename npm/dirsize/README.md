# K-LANI DirectorySize

The npm package is `@k-lani/k-dirsize`. Run `k-dirsize /?` for the command-line reference or `k-dirsize report /?` for report options.

**Find out where your disk space went – fast.** A disk usage analyzer and Midnight-Commander-style file manager in Rust, with a terminal UI, a desktop GUI and an MCP server for AI agents. About 7× faster than `du`, deletes and moves update sizes in place without rescanning.

![Explore disk usage by folder in the interactive ring chart](https://github.com/MarvKalani/k-lani-directorysize/releases/download/media/k-dirsize-ring-en.gif)

```bash
npm i -g @k-lani/k-dirsize

k-dirsize ~            # GUI on a desktop, TUI over SSH
k-dirsize -t ~         # terminal UI
k-dirsize-gui ~        # desktop GUI
k-dirsize scan . --depth 2 --top 25    # static output for scripts

npx @k-lani/k-dirsize scan . --top 20  # without installing
```

**MCP server for AI agents** (read-only by default; the `cleanup` tool previews compact plans, with separate opt-ins for moving to trash and emptying it):

```bash
claude mcp add k-dirsize -- k-dirsize mcp
```

```json
{ "mcpServers": { "k-dirsize": { "command": "npx", "args": ["-y", "@k-lani/k-dirsize", "mcp"] } } }
```

The native binaries (CLI/TUI ~1.2 MB and the desktop GUI) come from a platform package that npm picks automatically via `optionalDependencies`: `linux-x64`, `linux-arm64`, `darwin-arm64`, `darwin-x64`, `win32-x64`. **No JavaScript dependencies and no `postinstall` scripts.**

- Source, docs and demos: https://github.com/MarvKalani/k-lani-directorysize
- Support: https://ko-fi.com/mkalani
- Made by https://k-lani.com

License: `MIT OR Apache-2.0`
