# TrueRate

TrueRate analysiert lokal die effektive Bildrate von Videos und exportiert die
geprüfte Zeitachse als VFR oder CFR. Die deutschsprachige Oberfläche zeigt
Stream-Timing, geschätzte effektive Bildrate, Duplikatanteil und Inhaltsrhythmus.

## Voraussetzungen

- Windows 11 x64.
- Rust stable mit dem Standardhost `x86_64-pc-windows-msvc`. Das Paket verwendet
  Edition 2024.
- Visual Studio Build Tools mit der Workload „Desktopentwicklung mit C++“,
  MSVC-x64-Tools und Windows SDK.
- Für Analyse und Export lokal bereitgestellte `ffmpeg.exe` und `ffprobe.exe`.
  TrueRate sucht im gewählten Ordner, im Unterordner `tools` neben der
  Anwendung und in `PATH`. Unter **Einstellungen** lassen sich der Ordner
  wählen, die Werkzeuge erneut prüfen und Fehlerdetails kopieren.

## Bauen und starten

```powershell
cargo run --locked
```

Für den Release-Build im Checkout:

```powershell
.\build.bat
.\target\release\truerate.exe
```

`build.bat` kann auch über seinen vollständigen Pfad aus einem anderen
Arbeitsverzeichnis aufgerufen werden. Es verwendet die Versionen aus
`Cargo.lock`. Das Release-Fenster startet ohne Konsole.

## Analyse und Export

- Videos ins Fenster ziehen oder mit **Strg+O** auswählen. Doppelte Pfade
  werden übersprungen. Wartende Einträge lassen sich ziehen oder nach Fokus
  auf dem Dateinamen mit **Alt+↑** und **Alt+↓** umsortieren.
- Eine Datei oder alle wartenden Dateien analysieren. Beide Diagramme
  teilen Zeitachse und Cursor. Ziehen verschiebt die Zeitachse, **+** und **−**,
  **Strg** plus Mausrad oder Ziehen an der Zeitachse zoomen. Ein Doppelklick oder
  **Ansicht zurücksetzen** stellt die Übersicht wieder her.
- Die MAD-Schwelle per Preset, Schieber oder Zahlenfeld setzen. Nach 150 ms
  ohne weitere Änderung kann die Jobsteuerung die Neubewertung starten.
  Der Export braucht eine aktuelle Bewertung mit belegten Quell-PTS und
  belegtem Videoende.
- VFR **Strikt** behält die ausgewählten Original-PTS.
  **Player-kompatibel** ergänzt echte Haltebilder. CFR verwendet den
  eindeutigen Vorschlag oder eine manuelle Rate. TrueRate zeigt vor dem
  Export die geplante Änderung der Videolaufzeit.
- Container, Encoder, Qualität und Zielordner werden je Datei eingestellt.
  Markierte Dateien übernehmen sie mit **Auf Auswahl anwenden**.
  **Alle bereiten exportieren** zeigt die Zielordner, Ausnahmen und eventuell
  entfallende Spuren vor der Bestätigung. Audio wird per Stream-Copy kopiert.
  Der Prüfbericht zeigt nach der Freigabe PTS-Prüfung, Tonprüfung, Änderung
  der Videolaufzeit und Dateigröße.
- Unter 1180 logischen Punkten öffnet sich der Export über die Kopfleiste.
  Unter 900 logischen Punkten liegt auch die Warteschlange in einer eigenen Ansicht.

## Durchgeführte Sichtprüfungen für TR-07

Die Anwendung lief auf Windows mit lokalem FFmpeg und FFprobe. Die Prüfdaten
waren zwei erzeugte fünfsekündige MP4-Clips, ein bewegtes 60-fps-Video mit
Framepaaren und ein Standbild mit 30 Stream-FPS.

| Skalierung | Beobachtete Ansichten |
| --- | --- |
| 100 % | Leerzustand, Wiederherstellung nach fehlenden Werkzeugen per Ordnerwahl, nativer Dateidialog mit zwei ausgewählten Clips, Fortschritt, Kennzahlen, Diagramm-Hover, gekoppelter Zoom und Reset. Der Bewegungsclip zeigte 30 effektive FPS bei 60 Stream-FPS. Das Standbild zeigte den Hinweis auf zu wenig Bewegung und neun zusätzliche Haltebilder für kompatibles VFR. Ein abgelehnter Hardlink bei der Exportfreigabe wurde in Warteschlange und Exportansicht angezeigt. |
| 125 % | Warteschlange und Analyse nebeneinander, Export über die Schublade. |
| 150 % | Stapelanalyse und Stapelexport-Dialog mit beiden Dateinamen und Zielordnern. |
| 200 % | Eigene Warteschlangenansicht mit erreichbaren Stapelaktionen. |

125 %, 150 % und 200 % wurden im nativen Fenster mit dem egui-Zoom bei
konstanter Fensterpixelgröße geprüft. Änderungen der Windows-Systemskalierung
und DPI-Wechsel zwischen Monitoren wurden dabei nicht geprüft.
