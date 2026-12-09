# Abhängigkeiten von K-LANI DirectorySize

Wir bevorzugen die Standardbibliothek und vorhandene Projektfunktionen. Für jede zusätzliche externe Bibliothek dokumentieren wir ihren konkreten Zweck und die betroffenen Plattformen.

## Bibliotheken im Programm

Die Tabelle nennt die direkten externen Abhängigkeiten. Die tatsächlich aufgelösten Versionen einschließlich transitiver Pakete stehen in [Cargo.lock](../Cargo.lock).

| Komponente | Direkte externe Bibliotheken | Verwendung |
| --- | --- | --- |
| [Core](../crates/core/Cargo.toml) | `zstd` beim Mac-App-Store-Build | Arena, Größenberechnung und Dateiaktionen nutzen die Rust-Standardbibliothek. Die Store-App bindet den Zstandard-Codec für Archive ein. |
| [Scanner](../crates/scanner/Cargo.toml) | `libc` auf Unix | Dateisystemaufrufe und plattformspezifische Backends. Der Windows-Scanner bindet die benötigten Windows-Funktionen direkt über FFI ein. |
| [ViewModel](../crates/viewmodel/Cargo.toml) | Keine | Verwendet die Workspace-Crates für den Baum und den Scan. |
| [Analyse](../crates/analysis/Cargo.toml) | Auf Unix `libc`, auf Windows `windows-sys`, beide bereits im Workspace | Dateiidentität, Datenströme und sicheres Speichern. Excel-Export, Scanstände und Filtervorlagen nutzen die vorhandenen Archiv- und JSON-Funktionen. |
| [CLI und TUI](../crates/cli/Cargo.toml) | `libc` auf Unix | Terminalsteuerung. Berichte und Duplikatsuche verwenden das Analyse-Crate. |
| [Desktop-App](../crates/gui/Cargo.toml) | `eframe` mit egui, `image`, `flate2`, auf Windows `windows-sys`, für den Mac App Store `objc2`, `objc2-app-kit`, `objc2-foundation` | Oberfläche und Schriften, Bildvorschau, komprimierte Daten und Betriebssystemintegration. |

Der Node-Launcher `@k-lani/k-dirsize` verwendet Node-Bordmittel. Seine optionalen Plattformpakete liefern die nativen Programme. [npm-Manifest](../npm/dirsize/package.json)

## Externe Werkzeuge

- Der PDF-Export startet einen lokal installierten Microsoft Edge, Google Chrome oder Chromium mit einem temporären Profil. Für Excel erzeugt die Anwendung ein SpreadsheetML-Arbeitsblatt und verpackt es als XLSX mit dem vorhandenen Archivwerkzeug, unter Windows mit dem mitgelieferten `tar.exe`, unter Unix mit `zip`. [Berichtsexport](../crates/analysis/src/report.rs) · [XLSX](../crates/analysis/src/xlsx.rs) · [Formatbeschreibung von Microsoft](https://learn.microsoft.com/en-us/office/open-xml/spreadsheet/structure-of-a-spreadsheetml-document)
- Die Windows-Aufgabenplanung verwendet PowerShell und die ScheduledTasks-Cmdlets des Betriebssystems. [Aufgabenplanung](../crates/analysis/src/schedule.rs)
- Für Archivoperationen verwendet die Anwendung je nach Plattform und Format unter anderem `tar`, `zip` und `unzip`. [Archivfunktionen](../crates/core/src/mc_tools.rs)
- Der Funktionsvergleich mit TreeSize, SpaceSniffer, WinDirStat und weiteren Programmen verweist auf die jeweiligen Hersteller- und Projektseiten. Der Vergleich beschreibt beobachtete Funktionen. [Vergleich und Quellen](ANALYSE-PLAN.md)

## Lizenzen und Auslieferung

Für den Projektcode gilt die Wahl zwischen [MIT](../LICENSE-MIT) und [Apache-2.0](../LICENSE-APACHE). Die Lizenzen der eingebundenen Bibliotheken und Schriften stehen in den mitgelieferten Hinweisen. Dazu gehören die Schriften aus `epaint_default_fonts` sowie die BSD-lizenzierte Zstandard-Implementierung für den Mac App Store.

Der Release-Workflow erzeugt `THIRD-PARTY-LICENSES.txt` aus den gesperrten Cargo-Versionen für die fünf Release-Ziele einschließlich optionaler Store-Funktionen. Die gemeinsame Liste kann deshalb mehr Komponenten enthalten als ein einzelnes Paket. `RUST-STD-COPYRIGHT.html` stammt aus der verwendeten Rust-Toolchain. [Generator](../scripts/third-party-licenses.py) · [Paketierung](../.github/workflows/release.yml) · [Hinweise zu Zstandard](../assets/macos/Zstandard-Licenses.txt)

Die automatischen Prüfwerkzeuge und die Verifikation heruntergeladener Programme sind in der [Security Policy](../SECURITY.md) beschrieben.
