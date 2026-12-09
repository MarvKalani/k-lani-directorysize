# Ausbau der Speicherplatzanalyse

## 1. Große Dateien finden und Treffer exportieren

Die erste Ausbaustufe verbindet Dateiendung, Mindestgröße und Zeit seit der letzten Änderung. Alle Kriterien gelten gemeinsam und vor der Rangliste. In der Desktop-App gilt der ausgewählte Ordner als Wurzel, einschließlich seiner Unterordner. Die Ansicht zeigt maximal 100 Dateien. CSV und druckbares HTML enthalten dieselben Zeilen in derselben Reihenfolge mit Pfad, logischer Größe, belegten Bytes und Änderungsdatum in UTC.

Im Desktop unter „Top-Dateien“ die Filter anwenden und für CSV oder HTML einen Zielordner wählen. Die App vergibt einen neuen Dateinamen. In der CLI legt `--output` den Dateinamen und das Format fest. Der Standard sind die größten 100 Treffer nach belegtem Platz. `--logical` verwendet die logische Größe für Mindestgröße und Sortierung. Ein Alter von null Tagen hebt die Altersgrenze auf. Ein Beispiel für einen neuen Bericht:

```powershell
k-dirsize report 'C:\' --extension zip --min-mib 500 --min-age-days 365 --limit 100 --output alte-archive.csv
```

Der Befehl eignet sich auch als Aktion im Windows-Aufgabenplaner. Mit `--output 'archive-{timestamp}.csv'` erzeugt jeder Lauf einen datierten Bericht. Der Zielordner muss bereits existieren. Vorhandene Berichte bleiben erhalten.

## 2. Bereits geprüfte Treffer und Altersverteilung

**Klein.** Einzelne Treffer als geprüft markieren und diese Markierung im aktuellen Scan ein- oder ausblenden. Eine Markierung soll weder die Ordnersummen noch die Vormerkung zum Löschen ändern. Beim Ausblenden rücken weitere passende Dateien in die Rangliste nach.

**Klein bis mittel.** Im ausgewählten Teilbaum Dateizahl und belegte Bytes nach Änderungsalter gruppieren. Ein Klick öffnet die zugehörigen Dateien. Einträge mit unbekanntem Datum erhalten eine eigene Gruppe.

## 3. Wachstum nachvollziehen

**Klein für das Laufwerk, mittel für Ordner.** Zuerst belegten und freien Platz pro Laufwerk mit Zeitstempel speichern. Danach je Ordner Größen und Dateizahl festhalten und zwei Messungen vergleichen. Der Vergleich zeigt gewachsene, geschrumpfte, neue und entfallene Ordner. Scanwurzel, Backend, Rechte, Ausschlüsse und Lesefehler mitführen, damit ein geänderter Scanumfang erkennbar ist.

## 4. Inhaltsgleiche Dateien finden

**Mittel für eine lesende Suche.** Nach logischer Größe gruppieren, vorhandene Hardlinks berücksichtigen und nur Kandidaten inhaltlich vergleichen. Fortschritt und Abbruch gehören zur Suche. Bei zwischenzeitlich geänderten oder unlesbaren Dateien bleibt die Übereinstimmung unbestätigt. Zuerst bestätigte Gruppen und mögliches Einsparvolumen anzeigen. Automatisches Ersetzen durch Hardlinks wäre eine separate, größere Funktion.

## 5. Berichte und Zeitplanung erweitern

**Klein bis mittel.** Spaltenauswahl und wiederverwendbare Filter, anschließend XLSX und bei Bedarf direkter PDF-Export. Der HTML-Bericht lässt sich bereits über die Druckfunktion des Browsers als PDF speichern. Eine Windows-Oberfläche zum Anlegen und Ändern geplanter Aufgaben kann auf dem vorhandenen CLI-Befehl aufsetzen.

Der Bezug zwischen Filter, gewähltem Ordner und Bericht sowie das vorübergehende Ausblenden bereits geprüfter Dateien stammen aus den [SpaceSniffer-Tipps](https://www.uderzo.it/main_products/space_sniffer/tips_and_tricks.html). Explorer-Integration, Drag-and-drop und Navigation während eines Scans sind in K-LANI bereits vorhanden.
