# Changelog

Format nach [Keep a Changelog](https://keepachangelog.com/de/1.1.0/), Versionierung nach [SemVer](https://semver.org/lang/de/).

## [Unreleased]

## [0.1.2701021] – Kleine Einträge ausblenden

- Die Desktop-App kann kleine Einträge ausblenden: Der Schalter „Ab 1 GB“ zeigt in der einfachen Ansicht, im Größenbaum und in der klassischen Ansicht nur Ordner und Dateien ab dieser Größe. Wie viele Einträge mit welcher Summe ausgeblendet sind, steht unter der Liste. Die Grenze ist über den Pfeil daneben einstellbar und bleibt gespeichert. Zweispaltige Ansicht, Ring und Top-Dateien zeigen weiterhin alles.

## [0.1.2612261] – Übersichtliche Liste im Terminal

- `k-dirsize scan` listet standardmäßig nur noch Einträge ab 1 GiB einzeln auf und fasst kleinere je Ordner zusammen. `--min 500M` ändert die Grenze, `--min 0` zeigt alles. `--top` wählt jetzt die größten Einträge des ganzen Baums. Bisher schnitt es die Liste nach N Zeilen ab, dadurch konnten große Ordner fehlen. Mit `--logical` ist die Liste jetzt auch nach der logischen Größe sortiert.

## [0.1.2612131] – Einfache Ansicht, Speicherprofile und Hardlinks

- Kombinierbare Speicherprofile für Entwicklung, KI-Modelle, Fotos, Video, Dokumente und Downloads, virtuelle Datenträger und Protokolle. Die einfache Ansicht nutzt die vorhandenen Scandaten und berücksichtigt Ausnahmen. Einzelne Profile lassen sich dauerhaft ignorieren.
- Eine optionale lokale Tiefenanalyse untersucht ausgewählte Bereiche ohne Löschaktion. Sie trennt Belegung, risikoarme Rust-Caches, exakte Duplikate und Hinweise auf Logwachstum. Die Terminalvariante ist über `k-dirsize profiles` erreichbar.
- Auf Wunsch lassen sich tägliche Summen je Scanbereich merken und Änderungen über bis zu 30 Tage vergleichen.

- Die neue einfache Ansicht führt von der Speicherbelegung über risikoarme Vorschläge zur Prüfung der Pfade und des freigebbaren Platzes. Verschieben in den Papierkorb ist erst nach ausdrücklicher Auswahl möglich. Im Expertenmodus bleiben die bisherigen Werkzeuge erhalten. Der Startmodus ist unter Einstellungen → Beim Start wählbar.
- Ring, Ordnergrößen, Anteile und größte Dateien der einfachen Ansicht berücksichtigen Ausnahmen auch innerhalb von Unterordnern. Geschützte Bereiche und standardmäßig System- und Programmordner bleiben ausgeblendet. Rechtsklick blendet weitere Einträge aus. Über „Ausnahmen“ lassen sie sich wieder einblenden.

- Mehrfachauswahl im Ring mit Strg/Cmd und Umschalt, gemeinsame Übergabe an den Löschkorb. Hardlinks werden nach Herkunft gefiltert und erkannte Werkzeugpfade vor dem Entkoppeln geschützt.
- Fotos nach mehreren bevorzugten Ordnern priorisieren und zwei Archive nach Konfliktprüfung in einem neuen Ordner zusammenführen. Beide Quellen bleiben erhalten.
- Commander mit unabhängigen Tabs pro Seite und sortierbaren Suchtreffern. Im Terminal lassen sich die Top 100 filtern und exportieren.
- Aufräumverlauf mit getrennten Werten für bearbeitete Daten und gemessene Platzänderung. Direkte KI-Anfragen an Ollama, OpenAI und Anthropic benötigen für jede Übermittlung eine ausdrückliche Freigabe.
- Automatische Linux-Scans erhöhen bei anhaltenden Wartezeiten die Zahl der Lese-Threads. Der Vergleichstest mit verzögertem Datenträger läuft in einer isolierten VM.
- Windows-Pfade mit Schrägstrichen werden beim Fotovergleich korrekt hervorgehoben. Die schreibgeschützte MCP-Vorschau erkennt das Home-Verzeichnis auch über einen symbolischen Pfad.

- Aufräumen, Löschkorb und MCP berücksichtigen den Speicherplatz einer mehrfach verknüpften Datei einmal, wenn alle Namen ausgewählt sind. Bei einem verbleibenden Hardlink bleibt der Platz belegt. Die Größen im Scan bleiben unverändert.
- Beim Leeren des Papierkorbs prüft das MCP die erwartete Änderung der Linkzahl nach dem Entfernen eines Namens am geöffneten Datei-Handle. Damit kann es weitere ausgewählte Namen derselben Datei prüfen und entfernen.

- Der Hardlinker bevorzugt unabhängige Copy-on-Write-Klone unter Linux, macOS und Windows. Bei fehlender Unterstützung stoppt der Vorgang. Echte Hardlinks erfordern eine ausdrückliche Auswahl und können gemeinsam schreibgeschützt werden.
- Programmordner lassen sich von neuen Verknüpfungen ausschließen. Vor Updates kann man die erfassten Hardlinks eines Ordners nach Vorschau trennen. Die Wiederherstellung vergleicht Sicherung und ursprüngliche SHA-512-Referenz und legt eine neue Datei ohne Überschreiben an.

- Beim Verknüpfen speichert DirectorySize die SHA-512-Prüfsumme im Aktionsprotokoll. Im Hardlinker kann man einzelne oder gefilterte Gruppen manuell prüfen und für ältere Hardlinks einen Ausgangsstand festhalten. Eine erkannte Abweichung bleibt auch nach Wiederherstellung erkennbar. CLI-Befehle `verify-link` und `remember-link`.

- Der Hardlinker zeigt bekannte Pfade, Linkzahl auf dem Volume, geschätzte Ersparnis und Platzbedarf zum Auflösen. Der ausgewählte Name lässt sich nach Byteprüfung in eine unabhängige Kopie umwandeln.
- Für Programmdateien ist eine Sammelauswahl auf gleiche versionierte Paketpfade beschränkt. Vor dem Verknüpfen lassen sich unabhängige Kopien an mehreren Zielen mit SHA-512 prüfen. Ein Sicherungsfehler stoppt den Auftrag vor dem ersten Verknüpfen.
- Neue CLI-Befehle `hardlinks`, `detach`, `backup-links` und `verify-backup`. Die schreibenden Befehle benötigen `--apply`.

- Aufräumen unterscheidet risikoarme, neu erzeugbare, unklare und geschützte Inhalte. Nur risikoarme Treffer lassen sich gesammelt vormerken. Eine Cache-Markierung umgeht ausgeschaltete Rust- und Python-Regeln nicht mehr.
- Rust-Aufräumpläne berücksichtigen nur geprüfte inkrementelle Compiler-Caches. Aktive und kürzlich geänderte Caches, unbekannte Dateien und Sicherungen bleiben aus der Automatik heraus. Programme, Einstellungen und Berichte neben den Caches bleiben erhalten.
- MCP bietet eine schreibgeschützte Vorschau mit Risikostufen. Das starre Limit von einer Million Einträgen entfällt. Die Speicherprüfung berücksichtigt Pfadlängen, häufig genutzte Plan-IDs bleiben bei wiederholten Teilvorschauen gültig.

- Größenbaum und Ring sind direkt erreichbar. Die Ringansicht bietet eine durchsuchbare Liste der kleineren Einträge. Bei Laufwerksscans zeigt der Kopf die Differenz zur gemeldeten Belegung.
- Aufräumen erhält Erklärungen, dauerhafte Pfadausnahmen, benannte Filterprofile und eine Ergebnisbilanz. Eine KI kann per MCP für einen Ordner eingerichtet werden. Die optionale Berechtigung `--allow-cargo-trash` erlaubt ausschließlich Papierkorb-Aktionen an geprüften Rust-Compiler-Caches im freigegebenen Bereich.
- Im Commander werden Quelle und Ziel vor dem Kopieren oder Verschieben geprüft. Treffer können in einem Panel angezeigt werden. Ziehen zwischen den Panels öffnet die Prüfung. Tabs behalten beide Seiten.
- Die Fotoanalyse ergänzt synchrones Vergrößern, A/B-Ordnervergleich, hervorgehobene Pfadunterschiede sowie die Wiederaufnahme geprüfter Gruppen ohne gespeicherte Löschfreigabe.

- Fotoanalyse: Bei bytegleichen Dateien zeigt die Vorschau pro Kopie das verbleibende Original. Kopien einzeln, per Umschalt-Klick oder für den gewählten Ordner samt Unterordnern markieren und vor dem Verschieben oder Verknüpfen prüfen. Mehrere Ordner lassen sich für die aktuelle Fotoanalyse schützen.
- Ähnliche Motive lassen sich gruppenweise nach Name oder Pfad durchsuchen. Jedes Bild muss einzeln für den Löschkorb ausgewählt werden. Im Fotovergleich bleibt mindestens ein Bild der Gruppe unmarkiert.

## [0.1.2612121] – Sicherheitsupdate für Datei- und Ordneraktionen

### Datensicherheit

**Bitte aktualisieren.** In v0.1.2612103 konnte eine Aktion aus der Aufräumliste die Datei an derselben Position in der Top-Liste betreffen. Im Commander konnten die oberen Löschschaltflächen bei aktivem rechten Panel die linke Auswahl verwenden.

- In der Terminalansicht beziehen sich Aktionen im Tab „Aufräumen“ auf die dort angezeigte Zeile. Beim Wechsel der Listen werden Markierungen zurückgesetzt.
- Im Commander beziehen sich die Löschschaltflächen auf das aktive Panel. Verdeckte oder veraltete Auswahlen werden verworfen. Die Bestätigung für endgültiges Löschen blockiert weitere Aktionen und zeigt alle Zielpfade in einer scrollbaren Liste.
- Vor dem Löschen prüft die App den aktuellen Bestand gegen den Scan. Geänderte Ziele, nicht erfasste Inhalte und eingehängte Dateisysteme können die Aktion abbrechen. Bei einem Abbruch bleiben bereits ausgeführte Schritte wirksam.
- Der Ordnerabgleich prüft den Plan vor der Ausführung erneut und prüft beim Spiegeln die betroffenen Unterordner unmittelbar vor dem Entfernen. Lesefehler, Kopierfehler und fehlgeschlagene Konfliktauflösungen stoppen die weitere Bearbeitung.
- Beim Kopieren, Umbenennen, Entpacken und bei Updates werden bestehende fremde Ziele geschützt. Zum Entpacken einen neuen Zielordner wählen. Rückgängig entfernt einen neu angelegten Ordner nur, solange er leer ist. Alte Kopier- und Ordnerprotokolle ohne Identitätsnachweis sind von automatischer Rücknahme ausgenommen.
- Der Editor überprüft das Ziel vor dem Speichern und ersetzt die Datei atomar. Bei Hardlinks wird nur der bearbeitete Name auf die neue Fassung umgestellt.

## [0.1.2612103] – Kompakte MCP-Aufräumpläne und Fotoanalyse

- Das MCP-Tool `cleanup` plant Cargo- und Papierkorbbereinigungen mit kurzen IDs, Listen- oder Baumformat, Seiten und Ein-/Ausschlüssen. Größen werden in ganzen MB ausgegeben. Reguläre Pläne lassen Kandidaten unter 1 MB aus; direktes Papierkorbleeren schließt sie ein. Echte Durchläufe liefern einen wiederabrufbaren Beleg; das Leeren erfordert `--allow-empty-trash`. Das MCP-Aktionsprotokoll berücksichtigt `--root`.

- Die Navigation unter der Scanleiste gruppiert Datenansichten und Werkzeuge. Die Fotoanalyse ist direkt erreichbar und zeigt den untersuchten Ordner.

## [0.1.2612102] – Einheitliche Commander-Panels und Navigation

- Im Commander sind Verlauf, Pfadzeile und Spaltenköpfe in beiden Panels gleich angeordnet. „Eine Ebene höher“ sitzt direkt am jeweiligen Pfad. Die Aktionsleiste verwendet eine gemeinsame Schaltflächenhöhe und Schriftgröße.

- Beide Commander-Panels haben dieselben anklickbaren Spaltenköpfe und Rechtsklick-Menüs. Sortierung, Filtern, Suche und das Kopieren der Liste beziehen sich auf das gewählte Panel.

## [0.1.2612101] – Fotovergleich, Aufräumvorschläge und Löschfortschritt

- Beim Löschen in der Desktop-App zeigt ein Dialog den aktuellen Pfad und zählt abgeschlossene Einträge. Endgültiges Löschen lässt sich auch innerhalb eines Ordners pausieren, fortsetzen und stoppen. Teilweise gelöschte Ordner werden neu eingelesen. Papierkorb- und Duplikataktionen verwenden denselben Dialog.

- Der Fotovergleich öffnet als Ansicht im Hauptfenster mit App-Symbol. Bei 100 % müssen Dateien einschließlich Metadaten bytegleich sein. Für die optionale Motivsuche zeigt jede Vorschau die Übereinstimmung zum Referenzfoto und den Herkunftsordner. Die Gruppenliste erlaubt den direkten Sprung per Nummer. Für bytegleiche Kopien zeigt die Ordnerliste das Löschpotenzial inklusive Unterordnern. Vor dem Verschieben in den Papierkorb oder dem Ersetzen durch Hardlinks zeigt eine Vorschau die verbleibenden Originale, alle betroffenen Pfade und den geschätzten Platzgewinn nach Leeren des Papierkorbs.

- Aufräumen zeigt standardmäßig den Papierkorb, ausdrücklich markierte Caches und Installer mit nachvollziehbarem Ersatz. Die Vorschau nennt die neuere Datei oder das installierte Paket. Entwicklerregeln lassen sich in den Einstellungen zuschalten.
- Nach dem Öffnen einer Top-100-Datei führt „← Top 100“ zurück zur markierten Zeile und Scrollposition. Auch die Rücktaste führt von dort zur Liste zurück.

## [0.1.2612094] – Ringnavigation und Dateikennzeichnung

### Verbessert

- Im Ring sind Ordner einfarbig und Dateien schraffiert. Legende und Auswahl zeigen den Typ auch als Symbol oder Text. Die Segmente einer Ebene werden gemeinsam gezeichnet. Neue Zeigereingaben können den laufenden Zoom sofort beenden.
- Beim Öffnen eines Ordners im Ringdiagramm wächst sein Segment in 220 ms zur neuen Ansicht. Ein breiter Lichtstreifen wandert einmal diagonal über die gesamte neue Scheibe. Der vorherige Ring bleibt dahinter sichtbar. Ein Klick auf seinen freiliegenden Rand führt zurück, auch nach einem Sprung über mehrere Ebenen. „Bewegung reduzieren“ unter Einstellungen → Oberfläche & Darstellung erhält die Staffelung bei direktem Wechsel und zeigt nach dem Löschen eine statische Erfolgsmeldung.

## [0.1.2612093] – Größenbaum, Ringdiagramm und TUI-Terminalende

### Behoben

- Beim Schließen des Terminals beendet sich die TUI auch ohne Hangup-Signal. Zuvor konnte sie im Hintergrund einen CPU-Kern auslasten.

### Verbessert

- Das Ringdiagramm beschriftet größere Segmente direkt. Farbfamilien verbinden Ordner mit ihren Unterordnern, die Außenskala zeigt den Anteil am geöffneten Ordner. Bei wenig Breite steht die Legende unter dem Ring.

- In der Desktop-App lassen sich Baumzeilen, Ringsegmente und Einträge der Ringliste in die Löschkorbleiste ziehen. Beim Überfahren zeigt der Ring den Inhalt des Ordners. Gesammeltes wird grau dargestellt. Erst nach bestätigtem, erfolgreichem endgültigem Löschen erscheint ein kurzer Konfettieffekt. System- und Programmverzeichnisse erhalten Hinweise und sind standardmäßig von Aufräumvorschlägen und Löschkorb ausgenommen (Einstellungen → Aufräumen).

- Der Startbildschirm zeigt die erkannten Laufwerke mit Belegung, verfügbarem Platz und einem Scan-Knopf je Laufwerk. Der persönliche Ordner ist separat erreichbar.

- In der Desktop-App zeigt der neue Größenbaum Ordner und Dateien in einer aufklappbaren Tabelle. Eine Auswahl öffnet Details und Aktionen. Unter Einstellungen → Oberfläche lässt sich die klassische Ansicht mit getrenntem Ordnerbaum wählen. Gespeicherte klassische Konfigurationen bleiben erhalten.

- Beim parallelen Ordnerscan holen Worker bis zu 16 Ordner pro Zugriff aus der gemeinsamen Warteschlange. Bei wenigen wartenden Ordnern bleiben Aufgaben für andere Worker verfügbar.

## [0.1.2612092] – Wo ist der Rest?, Was ist das?, ähnliche Fotos, Updates mit einem Klick

### Neu

- **Ko-fi in der TUI:** Der Unterstützen-Link steht wie in der Desktop-App rechts in der Titelzeile (nur bei genug Breite). Wurde in einer Sitzung etwas in den Papierkorb gelegt oder gelöscht, nennt k-dirsize beim Beenden die Menge und den Link. `npm fund` zeigt den Link bei global installierten Paketen grundsätzlich nicht an; im Paket ist er hinterlegt und erscheint auf npmjs.com
- **Aufräumen in der TUI:** Die Terminalansicht hat jetzt wie die Desktop-App einen Aufräumen-Tab (`t` wechselt Details → Top-100 → Aufräumen → Dateitypen) mit Build-Ordnern, Abhängigkeiten, Caches und Altlasten samt Größe und Alter. Markieren, F8, Enter zum Hinspringen und `i` funktionieren dort wie in den Top-100
- **Geplante Berichte unter Linux und macOS:** In der Analyse legt die App jetzt auch einen systemd-Benutzer-Timer (Linux) oder einen LaunchAgent (macOS) an, listet die angelegten Berichte und entfernt sie. Neu im Terminal: `k-dirsize schedule add PFAD --output DATEI [--time HH:MM]`, `list` und `remove` auf allen Systemen; `--print` zeigt vorher, was angelegt würde. Scheitert das Starten, bleiben keine halben Dateien zurück
- **Ähnliche Fotos (Analyse):** Serienbilder und fast gleiche Fotos (JPEG, PNG, WebP) werden über einen Bild-Fingerabdruck (perzeptueller dHash) gefunden, lokal, ohne KI-Modell und ohne neue Bibliothek. Bei JPEGs reicht meist das eingebettete EXIF-Vorschaubild, das macht die Suche schnell. Drei Genauigkeitsstufen (fast gleich, ähnlich, Serie). Jede Gruppe zeigt Vorschaubilder mit Auflösung, Größe und Datum; das größte Foto ist zum Behalten vorgeschlagen, die übrigen kommen mit einem Klick in den Löschkorb. Gelöscht wird erst dort
- **Was ist das, kann das weg?** Bekannte große Ordner und Dateien bekommen in der Liste ein farbiges „i“: grün kann weg, gelb nur mit dem passenden Werkzeug, blau behalten. Der Tooltip und das Kontextmenü erklären, was es ist und wie man den Platz freigibt, etwa `WinSxS`, `hiberfil.sys`, `Windows.old`, Docker- und Podman-Daten, das systemd-Journal, Snap und Flatpak, iOS-Simulatoren und -Backups, Hugging-Face- und Ollama-Modelle, Android SDK, Conda, nvm und rustup. Alles, was die Aufräum-Regeln kennen, wird ebenfalls erklärt. In der TUI steht die Erklärung in der Fußzeile, `i` zeigt den Weg. Im MCP-Server tragen solche Einträge `about`
- **Wo ist der Rest?** Nach dem Scan eines ganzen Laufwerks vergleicht k-dirsize, was das Laufwerk als belegt meldet, mit dem, was der Scan in Ordnern gefunden hat, und nennt die wahrscheinlichen Gründe für den Unterschied: Ordner ohne Leserecht (mit Knopf zur Liste), ausgelassene Ordner, Snapshots und andere Subvolumes (btrfs, ZFS), APFS-Container und lokale Time-Machine-Snapshots, Windows-Schattenkopien, Dateisystemverwaltung und gelöschte, aber noch geöffnete Dateien. In der Desktop-App oben in der Analyse, im Terminal in `k-dirsize scan` und in der TUI unter `E`, für KI-Assistenten als `drive_check` im MCP-Server
- **Update-Prüfung (GUI):** Einmal am Tag fragt die App bei `registry.npmjs.org` nach der neuesten Version; unten rechts erscheint dann „Update verfügbar: vX“. In den Einstellungen abschaltbar, Microsoft-Store- und Mac-App-Store-Versionen prüfen nicht
- **Update mit einem Klick** für entpackte Windows- und Linux-Kopien: Das npm-Paket wird mit der dort veröffentlichten SHA-512-Prüfsumme verglichen, die Programmdateien werden ausgetauscht (die alten bleiben bis zum nächsten Start als `.old` liegen), dann startet die App mit dem offenen Ordner neu. Mit npm oder winget installierte Kopien zeigen den passenden Befehl, macOS verweist auf die Download-Seite
- Top-Dateien lassen sich im ausgewählten Ordner nach Endung, Mindestgröße und Änderungsalter filtern und als CSV oder druckbares HTML speichern. Für Skripte und geplante Aufgaben gibt es `k-dirsize report`. [Bedienung und Ausbauplan](docs/ANALYSE-PLAN.md)
- Die Windows-Desktop-App bietet unter Standardrechten „Als Administrator öffnen“ an. Der gewählte Pfad öffnet sich nach der Windows-Freigabe in einem eigenen Fenster. Bei ganzen lokalen NTFS-Laufwerken kann der automatische Scan dort die MFT direkt lesen.

### Verbessert

- **Ringdiagramm (Analyse):** bis zu sechs Ebenen, große Dateien tief im Baum erscheinen außen als eigene Stücke. Farben laufen nach Position durch den Farbkreis, Dateien sind gedämpft; saubere Fugen und glatte Kanten. In der Mitte stehen Name, Größe und Anteil des Eintrags unter der Maus, sein Zweig wird hervorgehoben. Daneben eine klickbare Legende; in hellem und dunklem Design abgestimmt, standardmäßig aufgeklappt
- **Zurück führt dorthin, wo man war (GUI):** Nach einem Klick in den Top-Dateien bringt Zurück wieder zu den Top-Dateien, an dieselbe Scrollposition und mit dem angeklickten Eintrag markiert; wurde er inzwischen gelöscht, ist der Eintrag markiert, der jetzt an seiner Stelle steht. Das gilt auch für die Detailliste. Die angeklickte Datei steht in den Details ausgewählt und mittig im Bild
- **Nach oben (GUI):** Geht man in einen höheren Ordner zurück (Backspace, Pfeil nach oben, Zurück oder Pfadleiste), ist der Ordner ausgewählt, aus dem man kam, und die Liste rollt zu ihm, auch wenn er nach dem Löschen weit unten steht
- Bekannte Dateiendungen benötigen beim Scannen keine temporäre Heap-Allokation mehr. Der NTFS-MFT-Scanner reserviert den Wurzelknoten beim Baumaufbau mit. Die Desktop-App verwendet die Speicherstatistik für die Statusleiste erneut, solange sich der Baum nicht ändert. Die [Windows-Messhistorie](docs/WINDOWS-PERFORMANCE.md#drei-optimierungen-am-9-dezember-2026) enthält die Vorher-Nachher-Messungen auf `C:\`.

## [0.1.2612091] – Windows-Scan mit 8 Threads, Kopfleiste, Versionsanzeige

### Verbessert
- **Windows-Scan auf kleinen Rechnern viel schneller:** „Automatisch“ nutzt unter Windows jetzt immer 8 Threads. Vorher blieb ein CPU-Kern frei, auf Rechnern mit 2 Kernen lief der Scan dadurch mit einem einzigen Thread (Laufwerk C: mit 877 000 Einträgen: 33,6 s). Ein Laufwerks-Scan wartet meist auf die SSD; die Scan-Threads laufen mit niedriger Priorität, der Desktop bleibt flüssig
- **Kopfleiste (GUI):** Einstellungen, Protokoll und Ko-fi bleiben bei schmalem Fenster sichtbar; stattdessen wird das Pfadfeld schmaler
- **Versionsnummer** steht jetzt unten rechts in der Statusleiste

## [0.1.2612086] – Aufräumen, Löschkorb, ausgelassene Ordner, Zoom, schnellerer Mac-Scan, Store-Pakete, Lizenzhinweise

### Hinzugefügt
- **Aufräumen (GUI):** Neuer Tab mit Lösch-Vorschlägen aus dem Scan, gruppiert nach Regel, mit Größe, Alter und Altersfilter (7/30/90/180 Tage). Eingebaut für macOS, Windows und Linux: Rust-`target` (nur mit `Cargo.toml` daneben und Cargo-Markierung, nie ein beliebiger Ordner namens `target`), `node_modules`, Python-venv, Gradle, Maven, Xcode DerivedData, Paket- und Programm-Caches, `CACHEDIR.TAG`-Ordner, Papierkorb, alte Installer in „Downloads“, alte Logs. Eigene Regeln (Name mit `*`/`?`, optional Datei daneben, Mindestalter, Mindestgröße) und Regeln an/aus in den Einstellungen. Gelöscht wird nie automatisch; die Lösch-Rückfrage warnt je erkannter Regel
- **Zum Löschen vormerken (GUI):** Einträge per `B`, Rechtsklick, Markierungssymbol oder Häkchen (Top-Dateien, Aufräumen) sammeln; die Leiste rechts zeigt Liste und Summe und löscht alles auf einmal – endgültig oder in den Papierkorb. Die Liste bleibt beim Wechseln von Ordnern und Ansichten erhalten
- **Startansicht wählbar:** Ordner, Top-Dateien, Dateitypen oder Aufräumen (Einstellungen → Ansicht & Start)
- **Mac App Store:** Build-Skript für eine Sandbox-Version (`scripts/macos-app-store-build.sh`) mit Lizenzhinweisen im Paket
- **Microsoft-Store-Paket (MSIX):** Jeder Release-Build erzeugt ein Store-Paket (Artefakt `msix-win32-x64`), das der Store selbst signiert – ohne eigenes Code-Signing-Zertifikat, ohne SmartScreen-Warnung. Enthält die Desktop-App und den Befehl `k-dirsize` für Terminals. Einrichtung: `packaging/README.md`
- **Lizenzhinweise Dritter:** Jeder Download (Zip/Tarball, macOS-App unter `Contents/Resources`, Store-Paket, npm-Plattformpakete) enthält jetzt `THIRD-PARTY-LICENSES.txt` mit Lizenz und Copyright aller eingebauten Crates und der egui-Schriften sowie `RUST-STD-COPYRIGHT.html` (Rust-Standardbibliothek). Erzeugt von `scripts/third-party-licenses.py` aus `Cargo.lock`. Windows-Dateieigenschaften und macOS-Info nennen jetzt den Urheber
- **winget-Manifeste:** `scripts/winget-manifest.sh` erzeugt sie für ein Release (portable Zip, Befehle `k-dirsize` und `k-dirsize-gui`); einreichbar ab diesem Release, dessen Zip die Lizenzhinweise enthält
- **Explorer-Menü in der Store-Version:** Store-Apps dürfen das Rechtsklickmenü nicht selbst eintragen; das Häkchen speichert dann wie bei TreeSize eine `.reg`-Datei in „Downloads“, die per Doppelklick übernommen wird. Sie zeigt auf den festen App-Alias und übersteht so Updates
- **Kontextmenü der Spaltenköpfe (Detailansicht):** Rechtsklick auf einen Spaltenkopf: aufsteigend/absteigend sortieren, Standardsortierung, Spalte ausblenden, Spalten einzeln ein-/ausblenden, alle einblenden, Liste als tabulatorgetrennten Text kopieren (fügt sich in Tabellen ein). Je Spalte zusätzlich: Name – im Ordner filtern, Filter aufheben, im ganzen Scan suchen, automatische Breite; Größe/Belegt – Einheit (KB/KiB/kB); % Anteil – bezogen auf Belegt oder Größe
- **Ausgelassene Ordner:** Eine Liste von Ordnern und Mustern, die der Scanner nicht öffnet, gilt für Desktop-App und TUI (`scan_exclude=` in `settings.conf`). Eintragen per Rechtsklick „Beim Scannen auslassen“, per Ordnerauswahl oder als Muster (`node_modules`, `*.photoslibrary`, `/Volumes/*/Backups`). Eigene Seite mit Suche, Gruppen „Selbst eingetragen“ / „Ohne Zugriff übernommen“ und „Erneut prüfen“. Ordner ohne Zugriff aus dem letzten Scan lassen sich mit einem Klick übernehmen; vom System gesperrte (macOS-Datenschutz, je Ordner bis zu einige Millisekunden) sind getrennt von solchen ohne Unix-Leserechte ausgewiesen. Im Baum erscheinen ausgelassene Ordner gedimmt als „ausgelassen“
- **Zoom der ganzen Oberfläche (GUI):** 50–300 % in festen Stufen wie in Word oder im Browser: Strg/Cmd + Plus/Minus, Strg/Cmd+0 für 100 %, Strg/Cmd + Mausrad, Menü über die Prozentanzeige oben rechts und in den Einstellungen. Bleibt nach dem Neustart erhalten (`ui_zoom=` in `settings.conf`)

### Verbessert
- **Scan unter macOS ~40 % schneller** (`/` mit 2,1 Mio. Einträgen auf einem 16-GB-Mac: 22,8 s → 13,5 s). macOS hält nur rund 250 000 Dateieinträge im Kernel-Cache, ein großer Scan liest die Metadaten daher jedes Mal neu von der SSD. Neues Backend `macos-posix` (`open` + `readdir` + `fstatat`) reicht gefundene Unterordner sofort an andere Worker weiter statt erst nach dem ganzen Ordner, und „automatisch“ nutzt auf dem Mac 48 statt 8 Threads (wartende Threads kosten keine Rechenzeit; einstellbar bis 64). Der Baum bleibt identisch, die Live-Ansicht bleibt erhalten. `getattrlistbulk` wurde gemessen und war auf APFS langsamer
- **Backend-Auswahl:** zeigt nur die Backends des laufenden Systems (macOS: „Auto (macos-posix)“ statt der Linux-Bezeichnung)
- **Editor (GUI und TUI):** gilt nur noch als geändert, wenn der Text wirklich vom gespeicherten Stand abweicht – etwas tippen und wieder löschen oder per Rückgängig zurücknehmen fragt beim Schließen nicht mehr nach dem Speichern
- **Editor-Werkzeugleiste (GUI):** Symbole statt Beschriftung für Speichern, Rückgängig, Wiederholen, Kopieren, Einfügen, Suchen, Zeilennummern und Umbruch; Bezeichnung und Tastenkürzel im Tooltip. Nicht nutzbare Knöpfe (nichts zu speichern, nichts rückgängig zu machen) sind ausgegraut
- **Vorschau (F3):** F4 öffnet die angezeigte Datei direkt im Editor (vorher passierte nichts). Das Fenster ist größer (80 % des App-Fensters), lässt sich frei verschieben und behält seine Größe; ein langer Pfad verbreitert es nicht mehr. Bearbeiten, Zeilennummern und Extern öffnen als Symbole
- **Editor-Fenster:** wuchs nach dem Öffnen von selbst nach unten; jetzt feste Größe, verschiebbar

## [0.1.2612085] – Schneller Windows-Scan, NTFS-MFT-Modus, Live-Baum mit Pause/Stopp, macOS-App

### Verbessert
- **Windows-Scan:** Eigenes Backend mit `FindFirstFileExW` (`FindExInfoBasic`, `LARGE_FETCH`): Größe, Datum und Typ kommen direkt aus der Ordnerliste, keine Datei wird mehr einzeln geöffnet (vorher ein `CreateFileW` plus Virenscanner-Prüfung pro Datei). „Belegt“ wird auf die Clustergröße gerundet, nur in der Cloud liegende OneDrive-Dateien zählen 0 Bytes
- **NTFS-MFT-Modus (Windows, als Administrator, ganzes Laufwerk):** liest die Master File Table in einem Durchgang statt Ordner für Ordner. Ohne Adminrechte, auf anderen Dateisystemen oder bei unbekanntem Aufbau wird automatisch normal gescannt. Mit `mkntfs`/`ntfs-3g`-Abbildern getestet (4K-Sektoren, 512-Byte- bis 64-KiB-Cluster) und gegen beschädigte MFTs abgesichert
- **Live-Baum:** Der Baum baut sich während des Scans sichtbar auf und lässt sich schon durchsehen; aufgeklappte Ordner und Auswahl bleiben erhalten
- **Pause / Weiter / Stopp:** Stopp behält das Teilergebnis („Scan gestoppt, Teilergebnis“). Löschen, Verschieben und Umbenennen warten, bis der Scan fertig ist
- **F9 (zweites Panel):** übernimmt den Ordner aus dem bereits gescannten Baum, statt ihn im GUI-Thread neu einzulesen; während eines laufenden Scans erscheint ein Hinweis statt eines Einfrierens
- **macOS:** Die Desktop-App kommt als signierte, notarisierte und „gestaplte“ `K-LANI DirectorySize.app` mit Icon; Gatekeeper lässt sie per Doppelklick starten (ein nacktes Programm wurde abgelehnt). `k-dirsize` findet die GUI in der App
- **README:** Abschnitt „Sync folders“ mit Haftungsausschluss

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
