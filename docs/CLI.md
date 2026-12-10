# K-LANI DirectorySize im Terminal

`k-dirsize [PFAD]` öffnet die in den Einstellungen gewählte Oberfläche. Im Automatikmodus wird die Desktop-App bei verfügbarer grafischer Oberfläche bevorzugt. Pfade mit Leerzeichen in Anführungszeichen setzen. Eckige Klammern in der Anleitung kennzeichnen optionale Angaben.

## Hilfe

`k-dirsize /?`, `k-dirsize --help`, `k-dirsize -h` und `k-dirsize help` zeigen diese Referenz. Für einen einzelnen Befehl funktionieren beispielsweise `k-dirsize report /?` und `k-dirsize help report`. Ein Hilfeaufruf startet keine Aktion.

## gui

`k-dirsize gui [PFAD]` öffnet die Desktop-App. `-g` und `--gui` sind gleichwertig. Mit Pfad beginnt die App einen Scan. Die installierte App enthält diese Anleitung auch in den Einstellungen.

## tui

`k-dirsize tui [PFAD] [--backend NAME] [--threads N] [--cross-fs]` öffnet die interaktive Terminalansicht. `-t` und `--tui` sind gleichwertig. Standardpfad ist das aktuelle Verzeichnis.

- `--backend NAME` wählt das Scanverfahren aus dem Abschnitt Backends. Standard ist `auto`.
- `--threads N` setzt die Workerzahl für Verfahren mit paralleler Verzeichnissuche. Bei 0 wird die Anzahl automatisch bestimmt.
- `--cross-fs` erlaubt das Überschreiten von Dateisystemgrenzen.

## scan

`k-dirsize scan [PFAD] [OPTIONEN]` gibt den Verzeichnisbaum und eine Zusammenfassung im Terminal aus. Standardpfad ist das aktuelle Verzeichnis.

- `--depth N` zeigt bis zu N Baumebenen an. Standard ist 2. Der Scan erfasst auch tiefere Ebenen.
- `--top N` begrenzt die Ausgabe auf N Baumzeilen. Standard ist 30.
- `--ext-top N` zeigt die N größten Dateitypen nach belegtem Platz. Standard ist 8.
- `--logical` verwendet die logische Dateigröße für die Baumansicht. Voreingestellt ist der belegte Platz.
- `--show-errors` gibt Beispiele der beim Scan aufgetretenen Fehler aus.
- `--backend NAME` wählt das Scanverfahren. Standard ist `auto`. Siehe Backends.
- `--threads N` setzt die Workerzahl. 0 bedeutet automatische Auswahl.
- `--cross-fs` schließt eingebundene Dateisysteme in die Suche ein.

Wird ein ganzes Laufwerk gescannt (`/`, ein Einhängepunkt oder `C:\`), folgt der Abschnitt „Wo ist der Rest?“: belegter Platz laut Laufwerk, im Scan gefundener Platz und die wahrscheinlichen Gründe für einen Unterschied, etwa Ordner ohne Leserecht, Snapshots oder Dateisystemverwaltung. Mit `--cross-fs` entfällt der Vergleich.

## report

`k-dirsize report PFAD --output DATEI [OPTIONEN]` exportiert die größten passenden Dateien im gesamten Teilbaum. Die Filter werden gemeinsam vor der Rangliste angewendet.

- `--output DATEI` ist erforderlich. Die Endung bestimmt das Format (.csv, .html, .xlsx oder .pdf). XLSX verwendet unter Windows das Systemprogramm `tar.exe`, unter Linux und macOS `zip`. PDF verwendet einen lokal installierten Edge, Chrome oder Chromium. Der Zielordner muss existieren. Bestehende Berichte werden geschützt. `{timestamp}` im Dateinamen wird durch den UTC-Zeitpunkt ersetzt.
- `--columns LISTE` wählt die Spalten in Ausgabereihenfolge. Standard ist `path,logical_bytes,allocated_bytes,modified_utc`. Die Namen stehen für Pfad, logische Bytes, belegte Bytes und Änderungsdatum in UTC.
- `--preset DATEI.json` lädt eine in der Desktop-App gespeicherte Filter- und Spaltenvorlage. Nachfolgende Optionen überschreiben einzelne Werte.
- `--extension ENDUNG` filtert beispielsweise mit `zip`, `.zip` oder `*.zip` unabhängig von der Großschreibung. Ohne Angabe passen alle Endungen.
- `--min-mib N` setzt die Mindestgröße in MiB (1.048.576 Bytes). Standard ist 0.
- `--min-age-days N` verlangt mindestens N Tage seit der letzten Änderung. Standard ist 0. Bei aktivem Filter entfallen unbekannte Zeitstempel.
- `--limit N` begrenzt die Zahl der exportierten Dateien. Standard ist 100.
- `--logical` verwendet die logische Größe für Mindestgröße und Rangfolge. Standard ist der belegte Platz.
- `--backend NAME` wählt das Scanverfahren. Standard ist `auto`. Siehe Backends.

Beispiel für die Windows-Aufgabenplanung mit dem vollständigen Pfad zu `k-dirsize.exe` als Programm und folgenden Argumenten (Zielordner vorher anlegen):

```text
report C:\ --min-mib 100 --output "D:\Berichte\gross-{timestamp}.html"
```

## schedule

`k-dirsize schedule add PFAD --output DATEI [--time HH:MM] [--name NAME] [--print]` legt einen täglichen Bericht an, der `k-dirsize report PFAD --output DATEI` ausführt. Unter Windows entsteht eine Aufgabe in der Aufgabenplanung, unter Linux ein systemd-Benutzer-Timer (`~/.config/systemd/user/k-dirsize-report-NAME.timer`), unter macOS ein LaunchAgent (`~/Library/LaunchAgents/de.k-lani.k-dirsize.report.NAME.plist`).

- `--output DATEI` ist erforderlich und muss `{timestamp}` enthalten, damit ältere Berichte erhalten bleiben. Die Endung bestimmt das Format wie bei `report`.
- `--time HH:MM` setzt die Uhrzeit. Standard ist 18:00.
- `--name NAME` benennt die Aufgabe. Standard ist der Ordnername.
- `--print` zeigt nur, was angelegt würde, ohne etwas zu ändern.

`k-dirsize schedule list` zeigt die von k-dirsize angelegten Berichte unter Linux und macOS, `k-dirsize schedule remove NAME` entfernt einen. Unter Windows geschieht beides in der Aufgabenplanung. Ein systemd-Benutzer-Timer läuft, solange der Benutzer angemeldet ist, und holt verpasste Läufe nach; `loginctl enable-linger` lässt ihn auch ohne Anmeldung laufen.

## duplicates

`k-dirsize duplicates PFAD [--backend NAME]` sucht im Teilbaum nach inhaltsgleichen Dateien. `--backend` bestimmt das Scanverfahren, voreingestellt ist `auto`. Zuerst werden nichtleere Dateien gleicher Größe nach Inhalt gruppiert. Jeder Treffer muss einen byteweisen Vergleich bestehen. Bereits verknüpfte Namen derselben Datei zählen einmal. Die Suche verändert keine Dateien. GUI-Suchen lassen sich abbrechen.

## dedupe

`k-dirsize dedupe ORIGINAL KOPIE [--hardlink] [--apply]` prüft die beiden benannten Dateien erneut. Der erste Pfad bleibt das Original. Ohne `--apply` zeigt der Befehl eine Vorschau.

- `--apply` verschiebt die gewählte Kopie in den Papierkorb. Platz wird normalerweise beim Leeren des Papierkorbs frei.
- `--hardlink` wählt den Ersatz der Kopie durch einen weiteren Namen für das Original. Erst zusammen mit `--apply` wird die alte Kopie in den Papierkorb verschoben und der zweite Name angelegt. Beide Pfade teilen danach Inhalt und Dateirechte. Dafür müssen sie auf demselben hardlinkfähigen Dateisystem liegen, z. B. NTFS, APFS oder ext4.

Dateien mit zusätzlichen NTFS-Datenströmen oder einem macOS-Resource-Fork sind von der Bereinigung ausgenommen. Dateirechte und weitere Metadaten können sich auch bei gleichem Inhalt unterscheiden.

## snapshot

`k-dirsize snapshot PFAD --output DATEI.json [--backend NAME]` speichert eine Messung mit UTC-Zeit, Laufwerksbelegung, logischer und belegter Größe sowie Dateizahl je Ordner.

- `--output DATEI.json` gibt den neuen Snapshot an. `{timestamp}` im Dateinamen ermöglicht regelmäßige Messungen. Für unverfälschte Vergleiche einen Zielordner außerhalb der Scanwurzel wählen.
- `--backend NAME` wählt das Scanverfahren. Standard ist `auto`. Die Messung hält Backend, Rechte, Ausschlüsse und die Zahl der Scanfehler fest.

## compare

`k-dirsize compare FRÜHER.json SPÄTER.json` vergleicht zwei gespeicherte Messungen derselben Wurzel offline. Positive Differenzen zeigen Wachstum, negative einen Rückgang. Neue und entfallene Ordner stehen als `new` und `removed` in der Ausgabe. Jeder Ordner enthält die Summe seiner Nachkommen. Die Zeilen dürfen deshalb nicht addiert werden.

## sync

`k-dirsize sync QUELLE ZIEL [--mirror] [--dry-run] [--yes]` plant die Aktualisierung des Zielordners mit neuen und neueren Dateien. Interaktiv fragt die CLI vor der Ausführung nach. Erfordert das Build-Feature `sync`.

- `--mirror` spiegelt die Quelle und verschiebt überzählige Einträge im Ziel in den Papierkorb.
- `--dry-run` oder `-n` zeigt nur den Plan.
- `--yes` oder `-y` führt den Plan ohne Rückfrage aus.

## log

`k-dirsize log [--limit N]` zeigt das Aktionsprotokoll. `--limit N` oder `-n N` begrenzt die Ausgabe. Standard sind 50 Einträge.

## bench

`k-dirsize bench [PFAD] [OPTIONEN]` misst die Scanleistung. Ohne Pfad erzeugt der Benchmark temporäre Testdaten.

- `--backend NAME` beschränkt die Messung auf ein Verfahren. Siehe Backends.
- `--synthetic-files N` legt die Dateianzahl im synthetischen Test fest. Standard ist 50000.
- `--runs N` setzt die Wiederholungen pro Verfahren. Standard ist 3.
- `--threads N` setzt die Workerzahl. 0 wählt automatisch.
- `--compare-du` zieht auf unterstützten Systemen das installierte Programm `du` zum Vergleich heran.

## verify

`k-dirsize verify` prüft die Scanergebnisse an einem erzeugten Testbestand. Der Prozessstatus meldet Erfolg oder Fehlschlag.

## mcp

`k-dirsize mcp [--root ORDNER] [--allow-trash] [--allow-empty-trash]` startet den MCP-Server über Standardein- und -ausgabe. Erfordert das Build-Feature `mcp`.

- `--root ORDNER` begrenzt Zugriffe auf diesen Verzeichnisbaum. Mehrfach angeben, um mehrere Wurzeln zu erlauben. Ohne Angabe gelten die Zugriffsrechte des Prozesses.
- `--allow-trash` gibt die Papierkorbfunktion für den Client frei. Standardmäßig ist der Server lesend.
- `cleanup` erstellt kompakte Aufräumpläne. `--allow-trash` erlaubt das Verschieben erkannter Cargo-Buildordner, `--allow-empty-trash` zusätzlich oder separat das endgültige Entfernen geplanter Papierkorbeinträge. Beispiele in [MCP.md](MCP.md).

## Backends

- `auto` wählt ein verfügbares Verfahren für Betriebssystem, Pfad und Berechtigungen.
- `portable` (auch `std`) nutzt die portable Verzeichnissuche.
- `posix` (auch `statx`, `linux-posix`) verwendet den Linux-POSIX-Scanner.
- `io-uring` (auch `iouring`, `uring`) verwendet unter Linux io_uring.
- `windows-directory` verwendet unter Windows die native Verzeichnisabfrage.
- `windows-find` verwendet unter Windows die FindFirst-/FindNext-Verzeichnissuche.
- `windows-mft` liest die NTFS-Metadaten an einer lokalen Laufwerkswurzel wie `C:\`. Dafür sind erhöhte Rechte erforderlich. Mit `auto` kann die App auf die Verzeichnissuche zurückfallen.
