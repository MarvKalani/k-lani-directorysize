# Changelog

Format nach [Keep a Changelog](https://keepachangelog.com/de/1.1.0/), Versionierung nach [SemVer](https://semver.org/lang/de/).

## [Unreleased]

## [0.1.2612084] – Apple Developer ID Signierung & Notarisierung, TUI-Dateinamen-Fußzeile, ClamAV & Gitleaks

### Verbessert
- **TUI-Fußzeile:** Zeigt immer zuerst fett den vollen Dateinamen des markierten Eintrags (auch im Dual-Pane) und kürzt lange Pfade im Tab „Top-Dateien“ links statt rechts am Dateinamen
- **macOS:** Vollständig mit Apple Developer ID signiert (`codesign --options runtime --timestamp`) und über Apple `notarytool` notarisiert – startet ohne Gatekeeper-Warnung
- **Windows:** Eingebettete PE-Versionsmetadaten (`K-LANI DirectorySize`, Beschreibung, Version) und statisch gelinkte CRT (`+crt-static`, keine externe VC++-Runtime nötig)
- **Sicherheit & CI:** Automatischer Gitleaks-Secret-Scan (Git-History), ClamAV-Malware-Scan aller Release-Binaries vor dem Publish und passwortloses npm OIDC Trusted Publishing
- **Lizenz & Metadaten:** `https://k-lani.com` als Homepage in `Cargo.toml`, npm-Paketen und `LICENSE-MIT`

## [0.1.2612083] – erstes öffentliches Release

### Hinzugefügt
- Rust-Scanner (Linux `statx`/`io_uring`, portabel für macOS/Windows), ~7,5× schneller als `du`, byte-genaue Parität
- Terminal-UI (TUI) und Desktop-GUI (egui) mit Baum, Top-Dateien, Dateiendungen, Treemap-Balken
- In-Place-Löschen (Papierkorb/endgültig) und gezielter Teilbaum-Refresh ohne Neuscan
- Midnight-Commander-Funktionen: Split-Ansicht (F9), Kopieren/Verschieben (F5/F6), Umbenennen, chmod, Symlinks, Archive, Suche, Lesezeichen
- GUI-Split-Ansicht in beide Richtungen per Tastatur: Tab wechselt das aktive Panel, Einfg/Shift+Pfeile/Strg+A markieren, F3–F8, Shift+F4/F6 und Shift+Entf wirken im aktiven Panel, Strg+U tauscht die Panels
- Kopieren übernimmt die Änderungszeit der Quelle (wie `cp -p` bzw. MC), auch bei schreibgeschützten Dateien und Ordnern – ein erneuter Ordnervergleich zeigt danach keine Unterschiede mehr
- GUI-Ordnervergleich (`=`) markiert fehlende/neuere Einträge in beiden Panels; die TUI markiert weiterhin nur im aktiven Panel
- Integrierter Notepad-Editor mit Multi-Cursor, Undo/Redo, Suche, Zeilennummern und Zeilenumbruch (GUI: Alt+Z, TUI: F3)
- Verstellbare Name-Spalte, Dateinamen werden mittig gekürzt (Endung bleibt sichtbar)
- „Mit Standardprogramm öffnen“ und „Im Dateimanager zeigen“ (markiert die Datei)
- npm-Verteilung `@k-lani/k-dirsize` mit TUI und GUI (`k-dirsize`, `k-dirsize-gui`; vorkompilierte Binaries, keine `postinstall`-Skripte)
- MCP-Server `k-dirsize mcp` (stdio, JSON-RPC, ohne zusätzliche Abhängigkeiten): `disk_overview`, `analyze_directory`, `largest_files`, `file_types`, `find_entries`, `action_log`; nur lesend, `move_to_trash` nur mit `--allow-trash` (Papierkorb, protokolliert, nie endgültig). Scans bleiben im Speicher, Folgefragen zu Unterordnern ohne Neuscan
- GUI: Strg+Z macht die letzte Aktion rückgängig; Editor: Strg+Pos1/Strg+Ende springen an Dokumentanfang/-ende
- Einstellungen „Sortierung beim Start“ (Größe, Name, Geändert) und „Mit Split-Ansicht starten“ für GUI und TUI; Sortierung nach Name zeigt Ordner zuerst und ignoriert Groß-/Kleinschreibung
- GUI-Schnellzugriff in der Seitenleiste: Ordner per Rechtsklick anheften (Baum, Liste, rechtes Panel), per Ziehen oder „Nach oben/unten“ sortieren, abschaltbar; nutzt dieselbe Liste wie die Lesezeichen
- „Mit k-dirsize öffnen“ im Rechtsklickmenü des Dateimanagers, per Einstellung ein- und ausschaltbar: Windows-Explorer (Ordner, Ordnerhintergrund, Laufwerke; nur für das eigene Benutzerkonto, ohne Adminrechte), Dolphin, Nautilus (Skripte) und Nemo. Ändert nicht das Standardprogramm für Ordner; erkennt, wenn der Eintrag auf ein verschobenes Programm zeigt
- GUI: Einstellungen und Protokoll nur noch als Symbole oben rechts statt zusätzlich als Tabs; Esc führt zurück
- Aktions-Protokoll wahlweise speichern oder „nur diese Sitzung“ (im Speicher, Rückgängig funktioniert trotzdem) – gilt für GUI, TUI und MCP
- Release-Archive mit festen Namen (`k-dirsize-windows-x64.zip` usw.), README verlinkt direkt auf den neuesten Download
- Dateien ohne Endung heißen in der englischen Oberfläche „(none)“ statt „(keine)“
- Ko-fi-Link (ko-fi.com/mkalani) in GUI (Kopfleiste, Einstellungen → Über & Unterstützen), TUI-Hilfe und `--help`

### Sicherheit
- Archiv-Erstellung & -Entpacken: Schutz vor Options-Injection (`./-name`) und GNU-`tar` Remote-Host-Parsing (`--force-local`)
- Windows & macOS: kein `cmd /C start` mehr; Ordnerdialoge & Terminal-Start ohne String-Interpolation (Umgebungsvariable / `osascript argv` / `CREATE_NEW_CONSOLE`)
- Windows-Papierkorb: Rückfrage statt stillem endgültigen Löschen (`FOF_WANTNUKEWARNING`)
- Löschschutz für `..`-Pfade und das Home-Verzeichnis
- Editor & Ordner-Sync: atomares Schreiben mit `create_new` (`O_EXCL`, kein Symlink-Overwrite); Mirror-Modus schützt Zielordner bei Quell-Lesefehlern
- TUI & CLI (`scan`): Neutralisierung von Terminal-Escape-Sequenzen (ESC/OSC-52/C1) und Unicode-Bidi-Zeichen (`U+202E`) in Dateinamen
- MCP-Server: Stdin-/Batch-Limits, optionales `--root <DIR>`-Scoping, Schutz sensibler Nutzerordner (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`) und Prompt-Injection-Framing
- CI/CD: 7 Tage Dependabot-Cooldown, exakt gepinntes npm mit `--ignore-scripts` im Release-Job, `cargo-deny` über `all-features`
