# Sicherheitsrichtlinie / Security Policy

## Unterstützte Versionen

| Version | Unterstützt |
|---------|-------------|
| 0.1.x   | ✅          |

## Schwachstelle melden

Bitte **keine öffentlichen Issues** für Sicherheitslücken anlegen.

Melde Schwachstellen vertraulich über
**GitHub → Security → „Report a vulnerability“** (Private Vulnerability Reporting) dieses Repositorys.

Hilfreich sind: betroffene Version/Plattform, Schritte zur Reproduktion, erwartete vs. tatsächliche Auswirkung.
Wir bestätigen den Eingang in der Regel innerhalb von 7 Tagen und veröffentlichen nach dem Fix ein GitHub Security Advisory.

## Please report privately

Do **not** open public issues for vulnerabilities. Use **Security → Report a vulnerability** on GitHub.

## Was automatisch geprüft wird

- `cargo-deny`: RustSec-Advisories (wöchentlich + bei jedem Push), Lizenzen, Quellen
- GitHub CodeQL (Rust, JavaScript, GitHub Actions), `security-extended`
- Dependabot für Cargo, npm und GitHub Actions
- Release-Binaries mit GitHub Build-Provenance; npm-Pakete mit `--provenance`

Binary prüfen: `gh attestation verify k-dirsize -R MarvKalani/k-lani-directorysize`

## Sicherheitsrelevantes Verhalten des Tools

- Löschen geht standardmäßig in den Papierkorb; System-Wurzeln, `..`-Pfade und das Home-Verzeichnis sind gesperrt.
- Archiv-Einträge, die mit `-` beginnen, werden als `./-name` an `tar`/`zip` übergeben; `tar` nutzt `--force-local` gegen Remote-Host-Parsing (`:`).
- Unter Windows werden Dateien über `explorer.exe` statt `cmd /C start` geöffnet; Ordnerdialoge übergeben Pfade per Umgebungsvariable (`K_DIRSIZE_INIT_DIR`) bzw. `osascript`-`argv` ohne String-Interpolation.
- TUI und `k-dirsize scan` neutralisieren Terminal-Steuerzeichen (C0/C1/ESC/OSC-52) und Unicode-Bidi-Overrides (`U+202E`) aus Dateinamen.
- `k-dirsize mcp` ist standardmäßig read-only, begrenzt Nachrichten- und Batch-Größen, unterstützt `--root <DIR>`-Scoping und schützt `~/.ssh`, `~/.gnupg`, `~/.aws` sowie `~/.kube` vor `move_to_trash`.
