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

On Windows, Auto uses the NTFS Master File Table for full local drive scans when raw volume access is available. Folder scans and non-elevated runs use batched directory queries. The [Windows scan measurements](WINDOWS-PERFORMANCE.md) include commands for comparing the backends.

## macOS App Sandbox preview

Run `bash scripts/macos-app-store-preview.sh` with the Rust toolchain on macOS. Open the app in `target/macos-app-store` and choose a folder with the native Browse dialog. The app can read and write folders chosen through that dialog during the current session. Settings and the action log stay in its sandbox container.

The preview uses a separate bundle identifier and an ad-hoc signature for local testing. App Store submission requires the final App Store Connect bundle identifier, distribution signing and packaging, and review of the file-management operations under the sandbox.

The Store app stages archives in its container because the system compression tools cannot use the app's folder grants. It includes a Zstandard codec for `.tar.zst`. Archive output reports conflicts with existing entries. Trash actions use the app's recoverable Trash, accessible from the action log. Select the original folder again before restoring an item after relaunch.

## Mac App Store build

Install the `aarch64-apple-darwin` and `x86_64-apple-darwin` Rust targets for the active toolchain. Build the universal release locally without uploading anything:

```bash
bash scripts/macos-app-store-build.sh target/store-candidate 0.1.0 1
```

The result uses `com.k-lani.directorysize` and an ad-hoc signature. Set `K_DIRSIZE_MAS_BUNDLE_ID` if the App Store Connect record uses a different identifier. For a signed installer, pass the Apple Distribution and Mac Installer Distribution identities as the fourth and fifth arguments and use a fresh output directory. Both identities must be available to the signing tools. The script produces a package locally. It does not submit it.
