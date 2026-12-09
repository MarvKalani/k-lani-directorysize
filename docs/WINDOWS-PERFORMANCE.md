# Windows-Scan und Messhistorie

## Messaufbau

Gemessen wird der vollständige Scan von `C:\` mit einem optimierten CLI-Build. Die CLI und die Desktop-App verwenden dieselbe Scan-Engine. Die CLI misst die Engine inklusive Baumaufbau und gibt das tatsächlich verwendete Backend aus. Sie fordert während des Scans keine Zwischenkopien des Baums an.

```powershell
cargo build --locked --release -p dirsize-cli --no-default-features
.\target\release\k-dirsize.exe scan 'C:\' --depth 0 --top 0 --ext-top 0
```

Testsystem am 9. Dezember 2026 mit Windows-Build 22621, zwei logischen CPUs und einem lokalen NTFS-Systemlaufwerk mit 4.096 Bytes pro Cluster. Der Windows-Dateisystemcache bleibt aktiv. Das laufende System ändert Dateien zwischen den Messungen.

## Drei Optimierungen am 9. Dezember 2026

Für den Vorher-Nachher-Vergleich wurde die bisherige Release-EXE gesichert (SHA-256 beginnt mit `753BB6D10B`, beim optimierten Build mit `8B3B6F9768`). Beide Versionen scannten dasselbe laufende System mit identischen Optionen. Die Reihenfolge je Serie war vorher, nachher, nachher, vorher, vorher, nachher. Die Tabelle enthält alle Läufe einschließlich des jeweils ersten. Der Windows-Dateisystemcache blieb aktiv.

| Backend und Rechte | Drei Läufe vorher in s | Drei Läufe nachher in s | Median vorher | Median nachher |
|---|---|---|---:|---:|
| NT-Verzeichnisabfrage, Standardrechte, 8 Worker | 32,7130 / 16,5332 / 15,8822 | 42,7202 / 16,4586 / 15,2915 | 16,5332 s | 16,4586 s |
| Gleicher Vergleich nach den Desktop-Scans | 90,8903 / 54,4117 / 39,5277 | 59,9234 / 42,3490 / 39,6960 | 54,4117 s | 42,3490 s |

Ohne Adminrechte lag der Median der ersten Serie um 74,6 ms (0,45 %) niedriger. In der zweiten Serie lag er um 12,0627 s (22,2 %) niedriger. In dieser Serie sanken die Zeiten bei beiden Versionen im Verlauf deutlich. Das TreeSize-Ergebnisfenster wurde während der Serie geschlossen. Aus diesen Messungen lässt sich kein verlässlicher prozentualer Zeitgewinn für den Vollscan ableiten. Alle zwölf Scans meldeten 187,4 GiB belegten Speicher und 191 Fehler bei 897.857 bis 897.862 Knoten.

- Die Endungstabelle normalisiert bis zu 16 ASCII-Zeichen auf dem Stack. Eine Million Abfragen für die bereits bekannte Endung `.txt` verursachten vorher eine Million temporäre Heap-Allokationen und anschließend keine.
- Der MFT-Baum reserviert zusätzlich zu den Namenseinträgen einen Platz für den Wurzelknoten. Bei einer Million Kanten wuchs der Knotenpuffer zuvor auf 112.000.000 Bytes. Mit der neuen Reservierung genügten 56.000.056 Bytes ohne erneute Allokation. Das sind Kapazitäten dieses Puffers im isolierten Test.
- Die GUI berechnet die Speicherstatistik für die Statusleiste einmal je Baumgeneration. Ein neuer Scan, ein Zwischenstand oder eine Änderung am Baum liefert wieder aktuelle Werte. Diese Änderung betrifft die Oberfläche und geht nicht in die CLI-Zeiten ein.

### Vorreservierung beim Baumaufbau im RAM

Ein isolierter Release-Test fügte je Lauf 1.000 Ordner mit je 999 Dateien in einen `TreeStore` ein. Mit der Wurzel ergibt das 1.000.001 Knoten. Die Namen lagen vor dem Start bereit. Gemessen wurden das Anlegen des Baums und das Einfügen der Einträge mit `add_entry_unpropagated`. Laufwerkzugriffe, MFT-Parsing und nachträgliche Summenbildung waren ausgeklammert. Jede Variante lief nach einem Aufwärmlauf sechsmal, die Reihenfolge wechselte über alle sechs möglichen Anordnungen.

| Anfangskapazität in Knoten | Median |
|---:|---:|
| 4.096, Vorgabe beim Verzeichnisscan | 108,77 ms |
| 1.000.000, Platz für die Wurzel fehlt | 105,22 ms |
| 1.000.001, einschließlich Wurzel | 86,61 ms |

Die passende Reservierung sparte in diesem Test rund 22 ms gegenüber der kleinen Anfangskapazität und rund 19 ms gegenüber der um eins zu kleinen Kapazität. Beim normalen Verzeichnisscan ist die endgültige Knotenzahl erst nach dem Einlesen bekannt. Der MFT-Scanner kann die Zahl der Namenseinträge vor dem Aufbau zählen.

### Desktop-Vergleich mit TreeSize Free Portable 4.8.1

Auf demselben PC wurde in beiden geöffneten Desktop-Apps ein vollständiger Neuscan von `C:\` ausgelöst, zuerst in TreeSize und danach in K-LANI. Je Programm wurde ein Neuscan mit Standardrechten gemessen. Beide Apps hatten das Laufwerk vorher bereits einmal eingelesen.

| Desktop-App | Zeit für den Neuscan | Dateien | Ordner | Logische Größe laut Anzeige | Belegt laut Anzeige | Fehler |
|---|---:|---:|---:|---:|---:|---:|
| K-LANI, optimierter Release | 20,7699 s | 689.148 | 208.712 | 187,9 GB | 187,4 GB | 191 |
| TreeSize Free Portable 4.8.1 | 60,7–65,3 s | 689.089 | 208.768 | 187,9 GB | 187,8 GB | 191 |

K-LANI meldet die interne Scanzeit in der Statusleiste und verwendete `windows-nt-directory` mit acht Workern. Bei TreeSize lief die Uhr ab dem Klick auf „Aktualisieren“. Die letzte Abfrage mit aktivem „Scan abbrechen“ begann bei 60,665 s. Die erste Abfrage mit deaktivierter Schaltfläche und vollständigem Ergebnis endete bei 65,299 s. Das Intervall enthält die Auflösung und den Aufwand der UI-Abfrage. Anzahl und Größen stammen aus der jeweiligen Ergebnisansicht. Die Ursache der Differenz beim belegten Platz ist offen.

Ein Kontrollordner mit einer Datei, einem Unterordner und einer Junction auf diesen Unterordner ergab in K-LANI zwei Dateien und einen Ordner, in TreeSize eine Datei und zwei Ordner. Ein weiterer Verzeichnisscan unter Standardrechten fand auf `C:\` genau 56 von K-LANI als Datei gezählte Verzeichnisverknüpfungen. Das entspricht der Ordnerdifferenz im Vergleich. Nach gleicher Einordnung bleiben drei zusätzliche Einträge bei K-LANI. Ihre Pfade lassen sich aus den zeitversetzten Summen nicht bestimmen.

Für den aktuellen MFT-Vorher-Nachher-Vergleich und TreeSize mit Adminrechten steht die Windows-Freigabe noch aus. Windows meldete den Start der erhöhten Messsitzung als abgebrochen. Die 3,1334 s im folgenden Abschnitt stammen aus der Messung vor diesen drei Änderungen.

## Direktvergleich auf dem Systemlaufwerk mit und ohne Adminrechte

Am 9. Dezember 2026 liefen beide Verfahren mit derselben Release-EXE auf `C:\`. Zuerst erfolgten drei Scans mit `--backend windows-mft` in einer per Windows-Adminfreigabe erhöhten Sitzung. Ein zusätzlicher erhöhter `Auto`-Lauf wählte `windows-ntfs-mft` und benötigte 3.326,1 ms für 1.030.525 Knoten. Danach liefen drei Scans mit `--backend windows-directory` unter dem Standardtoken. Die Scans liefen nacheinander, der Cache wurde zwischen den Läufen nicht geleert. Der zusätzliche `Auto`-Lauf geht nicht in den Median ein.

| Betriebsart | Läufe in ms | Median in ms | Einträge | Belegt | Gemeldete Fehler je Lauf |
|---|---|---:|---:|---:|---:|
| Direkte NTFS-MFT mit Adminrechten | 6.667,4 / 3.129,4 / 3.133,4 | 3.133,4 | 1.030.525 | 190,8 GiB | 0 |
| Verzeichnisabfrage ohne Adminrechte | 29.917,0 / 16.747,0 / 15.690,4 | 16.747,0 | 897.804–897.805 | 187,2 GiB | 191 |

Der MFT-Scan benötigte im Median 81,3 Prozent weniger Zeit und erfasste rund 132.720 zusätzliche Einträge. Die Fehlerzahl bezieht sich auf die vom jeweiligen Backend gemeldeten Fehler.

Im separat gestarteten Desktop-Release mit Adminrechten zeigte die Statusleiste für `C:\` das Backend `windows-ntfs-mft`, 1.030.556 Einträge, 5.019,4 ms und 0 gemeldete Fehler. Die Ergebnisansicht meldete 190,8 GiB belegten Speicher. Dies war ein einzelner GUI-Startlauf.

## Ausgangsstand

Commit `15b6ce0`. Ohne Adminrechte liefert `FindFirstFileExW` bereits Dateinamen und Metadaten zusammen und nutzt einen vergrößerten Abfragepuffer. Der bisherige Windows-Standard sind acht Worker. [FindFirstFileExW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-findfirstfileexw)

| Lauf | Worker | Zeit | Einträge | Fehler |
|---|---:|---:|---:|---:|
| Vom Nutzer gemeldet | — | 47.672,1 ms | 894.583 | — |
| Release, Auto | 8 | 27.028,2 ms | 894.659 | 192 |
| Release, ergänzende Messung | 16 | 27.047,5 ms | 894.660 | 192 |
| Release, ergänzende Messung | 32 | 52.356,6 ms | 894.665 | 192 |
| Release, ergänzende Messung | 4 | 48.098,4 ms | 894.667 | 192 |

Die Einzelmessungen zeigen, dass mehr Worker auf diesem Rechner keinen verlässlichen Gewinn bringen. Für Entscheidungen werden die Kandidaten abwechselnd auf demselben Laufwerk gemessen.

## Gebündelte Verzeichnisabfrage ohne Adminrechte

| Backend | Worker | Läufe in ms | Median in ms |
|---|---:|---|---:|
| `windows-findfirstfileex` | 8 | 16.725,3 / 20.496,9 | 18.611,1 |
| `windows-nt-directory` | 8 | 15.444,7 / 16.087,7 | 15.766,2 |
| `windows-nt-directory` | 16 | 16.468,0 | — |

Die Reihenfolge war NT, Win32, Win32, NT, NT mit 16 Workern. Die ersten drei Läufe erfassten je 894.718 Einträge, die beiden folgenden 894.719 und 894.720. Alle meldeten 191 Zugriffs- und Lesefehler. Die NT-Abfrage verkürzte den Median der beiden Vergleichsläufe um 15,3 Prozent. Sie ist jetzt der Standard für Verzeichnis-Scans. Wenn eine Verzeichnisabfrage auf dem Dateisystem nicht unterstützt wird, springt der Scanner für dieses Verzeichnis auf Win32 zurück.

Die abschließende Release-Serie verglich den ursprünglichen Build mit der aktuellen Standardabfrage. Beide verwendeten acht Worker und meldeten in allen Läufen 191 Fehler. Die Knotenanzahl schwankte zwischen 896.118 und 896.131.

| Version | Läufe in ms | Median in ms |
|---|---|---:|
| Ausgangsstand `15b6ce0` | 23.296,3 / 18.027,8 / 16.834,3 | 18.027,8 |
| Gebündelte NT-Verzeichnisabfrage mit einem Lock für Baum und Slot-Tabelle | 15.955,8 / 15.239,6 / 15.095,4 | 15.239,6 |

Die aktuelle Standardabfrage verkürzte den Median dieser Serie um 15,5 Prozent. Die Reihenfolge war Ausgangsstand, aktuell, aktuell, Ausgangsstand, Ausgangsstand, aktuell.

Zum Wiederholen stehen `--backend windows-directory` und `--backend windows-find` für `scan` und `bench` zur Verfügung. `Auto` versucht für ein lokales Laufwerksstammverzeichnis zuerst NTFS-MFT. `--backend windows-mft` meldet einen Fehler, wenn der MFT-Scan nicht möglich ist, und eignet sich damit für eindeutige Admin-Messungen.

Zwei weitere Varianten blieben draußen. Die Suche per Datei-ID öffnete 50.000 bekannte Verzeichnisse im Median in 1.175,7 ms gegenüber 1.724,7 ms per Pfad. Im vollständigen Scan im Codex-Desktop-Kontext übersprang sie rund 304.000 Einträge: Das Handle zur Datei-ID zeigte bei `AppData` auf das umgeleitete Paketverzeichnis, während die Namensabfrage beide Ansichten zusammenführte. Eine Tiefensuche mit acht Workern hielt den Umfang ein, war mit 18.765,1 ms im Median aber langsamer als die Verzeichnisabfrage mit der bisherigen Reihenfolge (15.534,1 ms). [OpenFileById](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-openfilebyid) · [MSIX-Dateiumleitung](https://learn.microsoft.com/en-us/windows/msix/desktop/flexible-virtualization)

Ein Verzeichnistest unter normalen Rechten zeigte 64 MiB logische und 0 Byte belegte Größe für eine Sparse-Datei, entsprechend `GetCompressedFileSizeW`. Eine Junction zum selben Testordner erschien als Verknüpfung. Ihre Zieleinträge tauchten nur über den regulären Ordner auf.

Eine weitere Messreihe vom 9. Dezember 2026 verglich die Standardabfrage auf `C:\` mit dem kompakteren `FileDirectoryInformation`, das bei Reparse Points eine zweite Abfrage für den Tag benötigte. Mit acht Workern lief die kompakte Variante in 16.993,6 ms. Die beiden Kontrollläufe lagen bei 15.997,9 und 16.160,6 ms. Mit vier Workern brauchte die Standardabfrage 16.215,7 ms. Alle Läufe erfassten 898.269 oder 898.270 Knoten und meldeten 191 Fehler. Die Standardabfrage mit acht Workern bleibt aktiv. [FileDirectoryInformation](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/b38bf518-9057-4c88-9ddd-5e2d3976a64b)

Das direkte Öffnen per `NtOpenFile` wurde in sechs abwechselnden Vollscans von `C:\` mit dem Öffnen über die Rust-Standardbibliothek verglichen. Abfrageformat und acht Worker waren identisch. Alle Läufe erfassten zwischen 898.359 und 898.361 Knoten bei 191 Fehlern. Die Messreihe zeigt keinen Geschwindigkeitsgewinn durch `NtOpenFile`. [NtOpenFile](https://learn.microsoft.com/en-us/windows/win32/api/winternl/nf-winternl-ntopenfile)

| Öffnen der Verzeichnisse | Läufe in ms | Median in ms |
|---|---|---:|
| Rust `OpenOptions` | 19.989,8 / 15.753,2 / 16.188,0 | 16.188,0 |
| `NtOpenFile` mit DOS-Pfadübersetzung | 18.500,4 / 15.935,0 / 16.268,5 | 16.268,5 |

Der anschließende Lauf des Release-Builds im Modus `Auto` erfasste ohne Adminrechte 898.403 Knoten in 21.740,9 ms. Er wählte `windows-nt-directory` mit acht Workern und meldete 191 Fehler.

## Live-Anzeige in der Desktop-App

Nach dem Wechsel zur NT-Verzeichnisabfrage lagen drei Release-Scans in der geöffneten Oberfläche bei 33.533,9, 34.077,1 und 30.894,4 ms für rund 898.000 Knoten. Ein Kontrolllauf über das ViewModel ohne gezeichnetes Fenster zeigte ohne Zwischenstände 30.192,9 und 31.956,6 ms. Mit dem bisherigen Intervall wurden in zwei Durchläufen 54 beziehungsweise 49 Teilbäume kopiert. Die Dateisystemlaufzeit schwankte zwischen diesen Durchläufen.

Unter Windows liegt zwischen den weiteren Baumkopien jetzt ein Mindestabstand von 2,5 Sekunden. Bis zum ersten sichtbaren Zwischenstand gelten die bisherigen 250 ms zwischen den Anfragen. Die Oberfläche setzt den Timer für die automatische Aktualisierung während der Live-Ansicht auf 100 ms. Eingaben lösen sofort eine Aktualisierung aus.

| Gruppe im direkten GUI-Vergleich | Zeit | Knoten | Fehler |
|---|---:|---:|---:|
| Aktuell | 21.887,7 ms | 898.201 | 191 |
| Vor der Anpassung der Live-Anzeige | 33.559,0 ms | 898.209 | 191 |
| Aktuell | 17.777,4 ms | 898.212 | 191 |

Der Median der zwei aktuellen GUI-Scans lag bei 19.832,6 ms. Im ersten Lauf war der wachsende Baum sichtbar. Beide Scanergebnisse erschienen in der Abschlussansicht mit über 898.000 Knoten.

Die abschließende Release-Nachprüfung erfasste beim Start der neu gebauten App 898.344 Knoten in 29.780,0 ms. Der direkt folgende Scan im offenen Fenster erfasste 898.347 Knoten in 20.028,2 ms. Beide Läufe verwendeten `windows-nt-directory` mit acht Workern und meldeten 191 Fehler.

## NTFS-MFT mit Adminrechten

Der Scanner fragt die NTFS-Geometrie und die Zuordnung aller MFT-Extents beim Kernel ab und liest die Records in Blöcken direkt vom Datenträger. Beim Baumaufbau verwendet er einen Namenspuffer und verknüpft Eltern und Kinder über ihre Record-Nummern. Alle gültigen Hardlink-Namen bleiben sichtbar, der belegte Platz zählt einmal. Ausschlüsse werden auch beim Aufbau aus der MFT angewendet. [NTFS_VOLUME_DATA_BUFFER](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-ntfs_volume_data_buffer) · [FSCTL_GET_RETRIEVAL_POINTERS](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_get_retrieval_pointers)

Der Test der Windows-Schnittstelle für eine reguläre Datei mit 7.001 Bytes lieferte einen Extent mit zwei Clustern und bestätigte die Feldpositionen im Rückgabepuffer.

Wenn sich die Extents beim Kernel nicht abfragen lassen, liest der Scanner die MFT-Zuordnung aus dem Bootsektor und den NTFS-Datensätzen. Bei einer auf mehrere Datensätze verteilten MFT verfolgt er deren `$ATTRIBUTE_LIST`, bis alle initialisierten Records abgedeckt sind. Der Regressionstest umfasst drei physisch getrennte Extents, eine residente und eine separat gespeicherte Attributliste sowie die Ablehnung einer veralteten Record-Referenz. [NTFS Master File Table](https://learn.microsoft.com/en-us/windows/win32/devnotes/master-file-table) · [Attribute List Entry](https://learn.microsoft.com/en-us/windows/win32/devnotes/attribute-list-entry)

Ein formatiertes NTFS-Testabbild mit 80 zusätzlichen Hardlink-Namen ergab 1.841 statt 1.761 sichtbare Knoten. Die logischen 79.506 Byte und die belegten 53.248 Byte stimmten mit der erzeugten Stichprobe überein. Das Abbild prüft den NTFS-Parser unabhängig vom Windows-Volumezugriff. Der explizite MFT-Scan ohne Erhöhung meldete „Zugriff verweigert“.

Die Nachprüfung mit dem erweiterten NTFS-Leser lieferte dieselben 1.841 Knoten und Größensummen auch bei ungepuffertem Zugriff auf diese Abbilddatei.

| Parser-Messung im Release-Build | Knoten | Median vorher | Median aktuell |
|---|---:|---:|---:|
| Formatiertes Abbild, 20 Läufe je Version nach Aufwärmen | 1.761 / 1.841 | 1,704 ms | 1,578 ms |
| Synthetische MFT im RAM, drei Läufe je Version | 899.001 | 815,5 ms | 590,9 ms |

Die große Stichprobe umfasst 894.000 Dateien und 5.000 Verzeichnisse plus Wurzel. Sie misst Parsing und Baumaufbau mit identischen Eingabedaten. Die Laufzeit für das Lesen einer physischen MFT ist in dieser Stichprobe nicht enthalten. Das formatierte Abbild wurde mit DiscUtils erzeugt. [DiscUtils NTFS](https://www.nuget.org/packages/LTRData.DiscUtils.Ntfs/1.0.90)

### Lesen und Auswerten überlappen

Auf dem Windows-Testsystem mit SATA-SSD wurde dieselbe synthetische MFT in eine reguläre Datei mit 920.604.672 Bytes geschrieben und mit `FILE_FLAG_NO_BUFFERING` und dem Windows-Lesecode des Scanners ausgewertet. Beide Varianten lieferten in jedem Lauf 899.001 Knoten und identische Größensummen. Der Test umfasst I/O, Parsing und Baumaufbau. [Ungepufferte I/O unter Windows](https://learn.microsoft.com/en-us/windows/win32/fileio/file-buffering)

| Windows-Leser | Läufe in ms | Median in ms |
|---|---|---:|
| Lesen und Auswerten nacheinander | 2.242,9 / 2.362,9 / 2.349,3 / 2.327,0 | 2.338,2 |
| Lesen und Auswerten mit zwei Puffern | 1.956,6 / 1.952,2 / 1.934,0 / 2.009,3 | 1.954,4 |

Der überlappende Zugriff verkürzte den Median um 16,4 Prozent. Ein I/O-Thread kann den nächsten Block in einen zweiten ausgerichteten Puffer lesen, während der Scan-Thread den aktuellen Block auswertet. Ab vier Blöcken und zwei verfügbaren logischen CPUs nutzt der überarbeitete Windows-MFT-Pfad dieses Verfahren. Kleine Tabellen werden weiterhin sequenziell gelesen.

## Windows-APIs

- `NtQueryDirectoryFile` kann mehrere Verzeichniseinträge in einem Puffer liefern. Die Klasse `FileFullDirectoryInformation` enthält logische Größe, belegte Bytes und den Reparse-Tag. So bleiben Dateinamen, Größen und Verknüpfungen mit einem Verzeichnis-Handle abfragbar. [NtQueryDirectoryFile](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/ntifs/nf-ntifs-ntquerydirectoryfile) · [FileFullDirectoryInformation](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/e8d926d1-3a22-4654-be9c-58317a85540b)
- Die NTFS-Masterdateitabelle enthält Dateigrößen und Datenattribute. Ein sequenzieller Durchlauf über ihre Extents kann die Verzeichnisabfragen für ein ganzes Laufwerk ersetzen. Der Zugriff auf den Datenträger erfolgt lesend mit einem erhöhten Windows-Token. [Master File Table](https://learn.microsoft.com/en-us/windows/win32/fileio/master-file-table) · [Zugriff auf Windows-Volumes](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew#physical-disks-and-volumes)
- `FSCTL_ENUM_USN_DATA` liefert unter anderem Dateinamen, Referenzen und Attribute. Die USN-Datensätze enthalten keine logische oder belegte Dateigröße. `FSCTL_GET_NTFS_FILE_RECORD` liefert jeweils einen aktiven MFT-Datensatz und eignet sich besonders für einzelne Referenzen. [FSCTL_ENUM_USN_DATA](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_enum_usn_data) · [USN_RECORD_V2](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-usn_record_v2) · [FSCTL_GET_NTFS_FILE_RECORD](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_get_ntfs_file_record)
