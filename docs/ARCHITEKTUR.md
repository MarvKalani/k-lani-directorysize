# Architektur: K-LANI DirectorySize

## 1. Schichtenmodell & strikte Modularität

Jede Schicht sitzt in einem eigenen Crate mit klaren Trait-Grenzen und kann unabhängig getestet oder ausgetauscht werden:

```text
┌─────────────────────────────────────────────────────────────────────────┐
│  PRÄSENTATION (austauschbare Views)                                     │
│  • crates/cli   TUI, scan, bench, verify, MCP-Server                    │
│  • crates/gui   eframe/egui, default-features=false, Glow               │
└───────────────────────────────────┬───────────────────────────────▲─────┘
                                    │ Command                       │ VisibleRow-Slice
                                    ▼                               │
┌─────────────────────────────────────────────────────────────────────────┐
│  VIEWMODEL: crates/viewmodel (dirsize-viewmodel – 0 ext. Crates)        │
│  • Hält UI-Zustand: expanded, selection, sort_by, size_mode             │
│  • Cached Projection: visible_rows: Vec<VisibleRow>                     │
│    (recomputed NUR bei tree_generation-Änderung oder View-Command)      │
│  • Hintergrundaufträge für Scans und Teilbaum-Aktualisierungen          │
└───────────────────────────────────┬───────────────────────────────▲─────┘
                                    │ ScanOptions / Mutations       │ TreeStore / Progress
                                    ▼                               │
┌───────────────────────────────────┴───────────────────────────────┴─────┐
│  SCANNER: crates/scanner (libc auf Unix, direkte Windows-FFI)           │
│  • FsBackend-Trait (austauschbar per BackendKind)                       │
│    ├─ LinuxPosixBackend    (openat + getdents64 + statx auf dirfd)      │
│    ├─ LinuxIoUringBackend  (getdents64 + IORING_OP_STATX Batch via libc)│
│    ├─ PortableStdBackend   (std::fs Cross-Platform Fallback)            │
│    ├─ macOS: readdir und fstatat relativ zum offenen Ordner             │
│    └─ Windows: Verzeichnisabfragen oder NTFS-Dateitabelle               │
│  • Paralleler std::thread Work-Queue-Pool (kein rayon/tokio)            │
└───────────────────────────────────┬─────────────────────────────────────┘
                                    │ baut / aktualisiert
                                    ▼
┌─────────────────────────────────────────────────────────────────────────┐
│  CORE: crates/core (zstd optional für den Mac App Store)                │
│  • TreeStore: Flat Arena (Vec<Node>) + StringSlab (Vec<u8>)             │
│  • Intrusive Doubly-Linked Sibling List (O(1) Unlink/Insert)            │
│  • HardlinkTable ((dev, ino) -> refcount + canonical size)              │
│  • ExtensionTable (u16 interned extensions + Aggregat-Statistik)        │
│  • Delta-Engine: delete_subtree & replace_subtree in O(Tiefe)           │
│  • SystemDeleteProvider für Papierkorb und permanentes Löschen          │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## 2. Daten- & Speicherlayout (`dirsize-core`)

### `Node` (56 Bytes, `#[repr(C)]`)
```rust
#[repr(C)]
pub struct Node {
    pub logical_size: u64,   // Eigene Größe (Datei) bzw. rekursive Summe (Ordner)
    pub allocated_size: u64, // On-Disk Größe (st_blocks * 512) bzw. rekursive Summe
    pub mtime_secs: i64,     // Letzte Änderung (Unix-Sekunden)
    pub parent: NodeId,      // NodeId::NONE bei Root
    pub first_child: NodeId, // Intrusive Child-Liste
    pub prev_sibling: NodeId,// O(1) Aushängen bei Delete/Replace
    pub next_sibling: NodeId,// Intrusive Sibling-Liste
    pub file_count: u32,     // Rekursive Anzahl Dateien im Unterbaum
    pub dir_count: u32,      // Rekursive Anzahl Unterverzeichnisse im Unterbaum
    pub name_offset: u32,    // Byte-Offset im StringSlab
    pub name_len: u16,       // Byte-Länge im StringSlab
    pub ext_id: u16,         // Internierte Dateiendung (0 = keine/Ordner)
    pub flags: u16,          // Bitflags: DIR, SYMLINK, HARDLINK, DELETED, ERROR, CLOUD
    pub _reserved: u16,      // Alignment-Padding
}
```

### Warum dieses Layout?
1. **Kein `Vec<NodeId>` pro Ordner:** Spart hunderttausende kleine Heap-Allokationen und erlaubt $O(1)$-Entfernen beim Löschen oder Subtree-Tausch.
2. **Kein `String` pro Datei:** Alle Namen liegen dicht im `StringSlab` (`Vec<u8>`). Bei 1 Mio. Dateien spart das ~24 MB Header-Overhead plus massive Allocator-Fragmentierung.
3. **Cache-Lokalität:** 56 Bytes passen komplett in eine einzige 64-Byte-CPU-Cacheline.

---

## 3. Delta-Algorithmen

### A. In-Place Delete (`TreeStore::delete_subtree(id)`)
1. `SystemDeleteProvider::delete(&path, mode)` führt die Dateioperation auf dem jeweiligen Betriebssystem aus. Der Standardmodus verwendet den Papierkorb.
2. `TreeStore` hängt `id` in $O(1)$ über `prev_sibling`/`next_sibling` aus der Kinderliste des `parent` aus.
3. Rekursiver Durchlauf über den ausgehängten Teilbaum markiert Nodes als `DELETED`, dekrementiert Extension-Stats und aktualisiert `HardlinkTable`:
   * Besitzt eine Hardlink-Gruppe noch weitere lebende Links (`refcount > 0`), wird deren Speicherplatz **nicht** als freigegeben gezählt (oder an einen verbleibenden Link übergeben).
4. Das berechnete Delta `(delta_logical, delta_allocated, delta_files, delta_dirs)` wird einmal die `parent`-Kette bis `Root` hoch subtrahiert (**$O(\text{Tiefe})$**, typisch < 5–20 µs).
5. `tree_generation += 1`.

### B. Targeted Subtree-Refresh (`TreeStore::replace_subtree(target_id, fresh_subtree)`)
1. Der Scanner liest **ausschließlich** `full_path(target_id)` neu in eine kompakte Sub-Arena ein.
2. Die alten Kinder von `target_id` werden ausgehängt und bereinigt; die Knoten aus `fresh_subtree` werden in die Haupt-Arena eingehängt (`remapped NodeIds`).
3. Die Vorzeichen-behafteten Differenzen (`new - old` für `logical`, `allocated`, `files`, `dirs`) werden über die `parent`-Kette von `target_id` bis `Root` propagiert (**$O(\text{Tiefe})$**).
4. `tree_generation += 1`. Alle anderen Ordner, Aufklappzustände und die Scrollposition bleiben 100 % erhalten.

---

## 4. Linux `io_uring` Batch-Design (`dirsize-scanner`)

* Jeder Worker-Thread hält ein lokales `IoUring` (128 SQEs, 256 CQEs) plus wiederverwendbare Puffer (`dirent_buf: Vec<u8>` à 128 KiB, `statx_out: Vec<libc::statx>` à 128 Einträge).
* Pro `getdents64`-Chunk werden bis zu 64–128 Verzeichniseinträge gesammelt.
* Ihre NUL-terminierten Namen zeigen **direkt (Zero-Copy)** in den `dirent_buf`, während für jeden Eintrag eine `IORING_OP_STATX`-SQE (`opcode = 21`) mit `fd = dirfd`, `AT_SYMLINK_NOFOLLOW` und minimaler `STATX`-Maske gefüllt wird.
* Ein einziger `SYS_io_uring_enter`-Aufruf mit `IORING_ENTER_GETEVENTS` submittiert und erntet den kompletten Batch.
* Bei fehlender Kernel-/Sandbox-Unterstützung (`ENOSYS`/`EPERM`/`ENOMEM`) fällt das System automatisch und verlustfrei auf `LinuxPosixBackend` zurück.

---

## 5. MCP-Server (`k-dirsize mcp`, `crates/cli/src/mcp.rs`)

* Transport: stdio, JSON-RPC 2.0, eine Nachricht pro Zeile. stdout trägt ausschließlich Protokollnachrichten, Hinweise gehen nach stderr. Eigener kleiner JSON-Parser/-Writer (`crates/cli/src/json.rs`, Surrogatpaare, Tiefenlimit) statt `serde`, damit die CLI abhängigkeitsfrei bleibt.
* Protokollversionen `2025-06-18`, `2025-03-26`, `2024-11-05` (die des Clients wird übernommen, sonst die neueste).
* Werkzeuge: `disk_overview`, `analyze_directory`, `largest_files`, `file_types`, `find_entries`, `action_log` – alle `readOnlyHint`. `cleanup` hält Manifeste und Belege im MCP-Prozess, bietet eine kompakte Vorschau, verschiebt Cargo-Artefakte mit `--allow-trash` und leert den Benutzerpapierkorb ausschließlich mit `--allow-empty-trash`. `move_to_trash` erscheint nur mit `--allow-trash`, läuft über denselben `ViewModel`-Löschpfad wie GUI/TUI (Baum-Delta, Aktionsprotokoll, Undo) und löscht nie endgültig.
* Scan-Cache: bis zu 4 gescannte Bäume (LRU). Ein Pfad unterhalb eines gecachten Baums wird ohne Neuscan beantwortet; jedes Ergebnis nennt das Alter des Scans, `rescan=true` erzwingt einen neuen.
* Ausgabe immer Englisch, Größen als Bytes plus lesbarer Text; Werkzeugfehler kommen als Ergebnis mit `isError`, Panics in einem Werkzeug beenden die Sitzung nicht.

