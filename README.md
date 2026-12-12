# TrueRate

TrueRate ist eine lokale Windows-Anwendung für die geplante Analyse der
effektiven Bildrate von Videos. Der aktuelle Stand TR-01 startet ein Fenster
mit der Anzeige „Kein Video geladen.“ Analyse und Export folgen in späteren
Paketen.

## Voraussetzungen

- Windows 11 x64.
- Rust stable über rustup mit dem Standardhost `x86_64-pc-windows-msvc`.
  Das Cargo-Paket verwendet Edition 2024.
- Visual Studio Build Tools mit der Workload „Desktopentwicklung mit C++“,
  MSVC-x64-Tools und Windows SDK.

## Bauen und starten

Führe im Checkout aus:

```powershell
.\build.bat
.\target\release\truerate.exe
```

`build.bat` kann auch über seinen vollständigen Pfad aus einem anderen
Arbeitsverzeichnis aufgerufen werden. Es verwendet die Versionen aus
`Cargo.lock`. Das Release-Fenster startet ohne Konsole.

## Geplante Medienfunktionen

Die späteren Medienpakete verwenden lokal bereitgestellte `ffmpeg.exe` und
`ffprobe.exe`. Die Werkzeuge werden erst für Medienfunktionen benötigt.
Ein VFR-Export verwendet die Zeitpunkte der ausgewählten Bilder. Ein
CFR-Export ordnet die Bilder einem Raster mit konstanter Bildrate zu.
