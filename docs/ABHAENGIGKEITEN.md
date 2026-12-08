# Abhängigkeits-Register: K-LANI DirectorySize

> **Grundsatz:** So wenige Abhängigkeiten wie möglich – jede externe Abhängigkeit muss zwingend notwendig, klein, permissiv lizenziert (`MIT`/`Apache-2.0`) und klar isoliert sein.

## MVP v0.1 (Engine-First)

| Crate im Workspace | Externe Dependencies | Begründung | Lizenz der Dependency |
| :--- | :--- | :--- | :--- |
| `dirsize-core` | **Keine (0)** | 100 % Rust `std` – Arena, String-Slab, Hardlinks, Delta-Engine, XDG-Trash, Formatierung | – |
| `dirsize-viewmodel` | **Keine (0)** | 100 % Rust `std` – Commands, `visible_rows`-Projection, Async-Job-Orchestrierung | – |
| `dirsize-cli` | **`libc`** (bereits vom Scanner genutzt, kein zusätzliches Crate) | Rust `std` + Terminal-Rohmodus (termios) – CLI-Parser, TUI, Tree-Renderer, Benchmark- & Verify-Harness | `MIT OR Apache-2.0` |
| `dirsize-scanner` (Unix/Linux/macOS/Android/iOS) | **`libc = "0.2"` (1 Crate, 0 transitive Crates)** | Direkte OS-Syscalls (`openat`, `getdents64`, `statx`, `SYS_io_uring_setup`, `SYS_io_uring_enter`, `mmap`, künftig `getattrlistbulk`) | `MIT OR Apache-2.0` |
| `dirsize-scanner` (Windows) | **`windows-sys` (geplant in M3)** | Dünne Win32/NT-Header-Bindings (`FindFirstFileExW`, `NtQueryDirectoryFile`, `$MFT`) | `MIT OR Apache-2.0` |
| `npm/@k-lani/dirsize` (+ Plattform-Pakete) | **Keine (0 JS-Deps, kein `postinstall`)** | Reines Node-Built-in-Launcher-Skript (`optionalDependencies` für native Binaries nach esbuild/biome-Muster) | `MIT OR Apache-2.0` |

**Gesamtanzahl externer Crates im Linux-MVP v0.1:** **1 (`libc`)** – 0 transitive Abhängigkeiten!

---

## Geplante Abhängigkeiten ab Meilenstein 2+

| Meilenstein | Crate | Geplante Dependency | Begründung & Einschränkung |
| :--- | :--- | :--- | :--- |
| **M2 (Desktop-GUI)** | `dirsize-gui` | `eframe` / `egui` (`default-features = false`, Glow-Renderer) | Cross-Platform Fenster/HiDPI/Text/Input für Linux, Windows, macOS ohne eigenen Font-/Widget-Stack; streng isoliert in `crates/gui`, Engine bleibt komplett frei davon |
| **M4 (Mobile)** | `dirsize-ffi` | **Keine (0)** | Direktes `extern "C"`-ABI auf `dirsize-viewmodel` für Kotlin/Compose (Android) und SwiftUI (iOS) |
