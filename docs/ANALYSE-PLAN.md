# Speicherplatzanalyse im Vergleich

Stand vom 9. Dezember 2026. Die TreeSize-Liste bezieht sich auf die Produktfamilie. Die verfügbare Ausstattung hängt von der Edition ab. [TreeSize](https://www.jam-software.com/treesize)

## Aufgabenliste und Umsetzung

| Erledigt | Funktion | Wo sich die Funktion ausprobieren lässt |
| --- | --- | --- |
| ✓ | Große Dateien nach Typ, Mindestgröße und Änderungsalter finden | Unter **Top-Dateien** einen Ordner wählen und die Filter anwenden. Alle Kriterien gelten vor der Rangliste. Die CLI unterstützt ein frei wählbares Trefferlimit. |
| ✓ | Bereits geprüfte Treffer ausblenden | Mit dem Häkchen links eine Datei als geprüft markieren. **Geprüfte ausblenden** lässt weitere Treffer nachrücken. Die Markierungen gehören zum Scan und sind vom Löschkorb unabhängig. |
| ✓ | Speicherbedarf nach Alter untersuchen | **Top-Dateien → Änderungsalter** zeigt Anzahl und belegte Bytes je Altersgruppe für den gesamten ausgewählten Teilbaum. Ein Klick filtert die Liste. Unbekannte Zeitstempel bilden eine eigene Gruppe. |
| ✓ | Detaillierte Ordneranalyse und grafische Navigation | Verzeichnisbaum, Dateitypen, logische und belegte Größe. Unter **Analyse → Ordner als Ringdiagramm** zeigen bis zu sechs Ringe die Verteilung. Einen Ordner anklicken, um hineinzunavigieren, die Mitte führt zurück. |
| ✓ | Inhaltsgleiche Dateien finden | Unter **Analyse → Dateiinhalte vergleichen** wird nur der ausgewählte Teilbaum durchsucht. Gleich große Kandidaten werden gelesen und anschließend byteweise verglichen. Die Anzeige nennt Gruppen, redundante Inhaltsbytes und übersprungene Kandidaten. |
| ✓ | Benutzerbestimmte Deduplizierung | Original und einzelne Kopie wählen, anschließend Papierkorb oder Hardlink bestätigen. Die CLI bietet dieselbe Auswahl mit einer Vorschau. |
| ✓ | Laufwerks- und Ordnerwachstum vergleichen | Unter **Analyse → Speicherverlauf** den ersten Scanstand speichern, später dieselbe Wurzel scannen und vergleichen. Die CLI kann zwei gespeicherte Stände offline vergleichen. |
| ✓ | Individuelle Berichte exportieren | Unter **Top-Dateien → Berichtsspalten** die Auswahl treffen und als CSV, HTML, Excel-Arbeitsmappe oder PDF exportieren. PDF benötigt Edge, Chrome oder Chromium. Filter und Spalten lassen sich als JSON-Vorlage speichern und wieder laden. |
| ✓ | CLI-Hilfe pro Befehl | `k-dirsize /?` öffnet die vollständige Referenz. `k-dirsize report /?` zeigt direkt die Optionen für Berichte. Die Desktop-Einstellungen enthalten dieselbe Referenz. |
| ✓ | Zeitgesteuerte Berichte | In **Analyse → Geplante Berichte** eine tägliche Aufgabe für den ausgewählten Ordner anlegen: unter Windows in der Aufgabenplanung, unter Linux als systemd-Benutzer-Timer, unter macOS als LaunchAgent. Im Terminal dasselbe mit `k-dirsize schedule add`, `list` und `remove`. Unter Linux und macOS listet die App die angelegten Berichte und entfernt sie auf Wunsch; unter Windows geschieht das im Aufgabenplaner. |

Die CLI-Referenz enthält die vollständigen Aufrufe, Formatnamen, Standardwerte und Beispiele. [CLI-Anleitung](CLI.md)

## Schwerpunkte weiterer Werkzeuge

| Werkzeug | Plattform | Schwerpunkt | Bezug zu K-LANI DirectorySize |
| --- | --- | --- | --- |
| [SpaceObServer 8.6](https://www.jam-software.de/SpaceObServer-Update-8.6.shtml) | Windows | Datenbankgestützte Analyse vieler Scans, schnellere Pfadfilter und Wiederverwendung identischer NTFS-Berechtigungen | Zwei gespeicherte Ordnerscanstände lassen sich direkt vergleichen. Datenbankindizes wären für wiederkehrende Abfragen über viele Stände interessant. |
| [WinDirStat](https://windirstat.net/) | Windows | Größte Dateien und Dateitypen, grafische Ansichten, Duplikatsuche, logische und physische Größe | Ranglisten, Dateitypen, Ringansicht und bestätigte Duplikate im jeweiligen Teilbaum. |
| [SpaceSniffer](https://www.uderzo.it/main_products/space_sniffer/tips_and_tricks.html) | Windows | Interaktiver Wechsel in Unterordner, Markieren und Filtern bei der Untersuchung | Sitzungsmarkierungen und Filter beziehen sich auf die ausgewählte Verzeichniswurzel. |
| [DaisyDisk](https://daisydiskapp.com/guide/4/en/UnderstandingSunburst) | macOS | Größenanteile als Ringsegmente, Klick zur nächsten Ebene, Hinweise auf verborgenen Platz | Ringnavigation und vorhandene Anzeige von Lesefehlern. APFS-Snapshots und löschbarer Systemspeicher wären gesonderte Datenquellen. |
| [GrandPerspective](https://grandperspectiv.sourceforge.net/HelpDocumentation/CreatingViews.html) | macOS | Gefilterte Ansichten, erneutes Laden früherer Scans, synchronisierte Ansichten | Filtervorlagen und gespeicherte Ordnersummen für Zeitvergleiche. |
| [GNOME Disk Usage Analyzer (Baobab)](https://apps.gnome.org/Baobab/) | Linux | Geräteübersicht, Baum und grafische Ordneranalyse einschließlich Onlinekonten | Geräte, lokale und eingehängte Pfade sowie eine Ordnergrafik. Eine eigene Kontenanbindung wäre ein separates Projekt. |
| [KDE Filelight](https://apps.kde.org/filelight/) | Linux, Windows | Konzentrische Ringe und interaktive Ordnernavigation | Die Ringansicht nutzt denselben Scan und dieselbe Größeneinstellung wie der Baum. |
| [ncdu](https://dev.yorhel.nl/ncdu/man) | Linux, macOS und weitere Unix-Systeme | Terminalnavigation, Export und Import von Scanständen, Nutzung über SSH | TUI und skriptfähige Messungen. Die JSON-Scanstände enthalten die Ordnerdaten für den Vergleich und verwenden ein eigenes Format. |

## Grenzen des Vergleichs

Die redundanten Inhaltsbytes sind eine logische Größe. Vorhandene Hardlinks, Kompression, Sparse-Dateien, Copy-on-Write und der Papierkorb beeinflussen, wie viel physischer Speicher tatsächlich frei wird. Berichte über Wachstum zeigen die gemessenen Unterschiede. Lesefehler, andere Rechte oder geänderte Ausschlüsse können ebenfalls Unterschiede verursachen.

Cloud-Konten, APFS-Systembereinigung, NTFS-Dateiwiederherstellung und eine vollständige Offline-Dateiverwaltung liegen außerhalb dieser Ausbaustufe.
