# TrueRate

TrueRate analysiert lokal die effektive Bildrate von Videos und exportiert die
geprüfte Zeitachse als VFR oder CFR. Die deutschsprachige Oberfläche zeigt
Stream-Timing, geschätzte effektive Bildrate, Duplikatanteil und Inhaltsrhythmus.

## Download für Windows 11 x64

1. Öffne das [aktuelle Release](https://github.com/sl3ndrr/TrueRate/releases/latest),
   lade das Windows-x64-ZIP unter **Assets** herunter und entpacke es vollständig.
2. Starte `truerate.exe`. Rust und die Build Tools brauchst du nur zum
   Kompilieren.
3. TrueRate benötigt `ffmpeg.exe` und `ffprobe.exe`. Beide sind separat
   erhältlich, etwa im [getesteten FFmpeg-9.1-Paket](https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip).
   Entpacke das Paket und wähle in **Einstellungen → Ordner wählen** den
   enthaltenen Ordner `bin`. Alternativ kannst du die beiden EXE-Dateien in
   einen Unterordner `tools` neben `truerate.exe` legen.
4. Ziehe ein Video ins Fenster und klicke auf **Analysieren**. Wähle zum
   Exportieren VFR für die ursprünglichen Bildzeitpunkte oder CFR für eine
   feste Bildrate.

## Voraussetzungen für den eigenen Build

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

## Diagnosen und Grenzen

- Unter **Einstellungen** FFmpeg und FFprobe aus demselben Build wählen und
  erneut prüfen. Bei einem blockierten Export den Grund in der Exportansicht
  und die kopierbaren Fehlerdetails prüfen. VFR braucht den Filter `fsync`,
  CFR den Filter `fps`. Beide Profile brauchen den Bitstreamfilter `setts`
  und einen funktionsfähigen Encoder.
- **Abbrechen** stoppt den laufenden Auftrag bis zum Beginn der Freigabe.
  Exportiere in einen beschreibbaren Ordner auf einem Volume mit Hardlinks.
  Bei einem belegten Namen erhöht TrueRate den Dateisuffix. Ein Fehler bei
  der Freigabe kann von Dateisystem oder Zugriffsrechten kommen.
- Exporte setzen belegte PTS und ein belegtes Videoende sowie progressive
  Bilder mit konstantem Pixelformat und konstanten Farbparametern voraus.
  Lange native Lücken können kompatibles VFR sperren. CFR prüft die Änderung
  der Laufzeit gegen die kürzere Quell- oder Zielperiode.
- Die Ausgabeprofile schreiben MP4 oder MKV. MKV erfordert exakt darstellbare
  Zeitwerte auf dem Millisekundenraster. Audio bleibt Stream-Copy. Spuren mit
  unpassendem Codec oder ungesicherter Zeitachse können den Export sperren.
  Die CPU ist der Referenzpfad. CUDA und NVENC hängen von Treiber, Hardware,
  Quellformat und FFmpeg-Build ab.

Die Zeitregeln stehen in [Exportzeitpläne](docs/timing.md). Die getestete
Formatmatrix und Messergebnisse stehen in [Abnahme TR-08](docs/acceptance.md).

## Lokale Tests

Die normale Suite nutzt für Medienprozesse lokale Testprogramme und benötigt
weder FFmpeg noch Testvideos. Bei bereits gecachten Rust-Abhängigkeiten läuft
sie mit `cargo test --locked --offline` ohne Netzwerk. Die Medienfälle
sind als ignoriert markiert und erzeugen ihre Clips beim Lauf mit FFmpeg/lavfi.

~~~powershell
cargo fmt --all -- --check
cargo check
cargo test --locked --offline
cargo clippy --all-targets --locked -- -D warnings

$env:TRUERATE_FFMPEG_DIR = 'C:\Werkzeuge\ffmpeg-9.1-essentials_build\bin'
cargo test --locked --test e2e -- --ignored --nocapture --skip gpu_when_requested
~~~

Verwende einen Hardlink-fähigen temporären Ordner. Falls nötig, gib mit
`TRUERATE_TEST_TEMP` einen bestehenden beschreibbaren Ordner auf einem
geeigneten Volume an. Die Tests erzeugen und entfernen darunter ihre eigenen
Unterordner. Für den zusätzlichen NVIDIA-Fall mit tatsächlich nutzbarem
CUDA-Decode und beiden NVENC-Encodern:

~~~powershell
$env:TRUERATE_TEST_GPU = '1'
cargo test --locked --test e2e gpu_when_requested -- --ignored --nocapture
~~~

`TRUERATE_FFMPEG_DIR` ist für die Medienfälle erforderlich. Der
[CI-Workflow](.github/workflows/ci.yml) zeigt Download, SHA-256 und
Voraussetzungen des Referenzbuilds.

## Mitwirkende

- [@sl3ndrr](https://github.com/sl3ndrr) – Projektleitung und Entwicklung
- [@codex](https://github.com/codex) – KI-Unterstützung bei Planung,
  Implementierung, Tests und Release-Dokumentation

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
