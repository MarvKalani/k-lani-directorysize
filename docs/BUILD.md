# Build from source

Needs Rust stable. On Linux the desktop app also needs the usual X11/Wayland development headers (Debian/Ubuntu: `libxkbcommon-dev libwayland-dev`).

```bash
cargo build --release
cargo build --release -p dirsize-cli --no-default-features  # minimal CLI (without MCP/sync)
./target/release/k-dirsize-gui ~        # desktop app
./target/release/k-dirsize -t ~         # terminal UI
./scripts/install-desktop.sh            # Linux: copy to ~/.local/bin and add a menu entry
cargo test --workspace                  # tests
k-dirsize verify                        # performance and correctness checks (KPI 1–5)
k-dirsize bench ~ --compare-du          # benchmark against du
```

`core` and `viewmodel` use only the Rust standard library, the scanner adds `libc`, the desktop app uses `eframe`/`egui`. Architecture notes (German): [ARCHITEKTUR.md](ARCHITEKTUR.md), [ABHAENGIGKEITEN.md](ABHAENGIGKEITEN.md).
