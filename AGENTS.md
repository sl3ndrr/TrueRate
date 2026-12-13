# TrueRate

Zielplattform ist Windows 11 x64 mit Rust stable, Edition 2024 und dem
MSVC-Ziel `x86_64-pc-windows-msvc`. Erhalte fremde Änderungen. Push und Release
erfordern einen Auftrag.

## Zuständigkeiten

- `domain` besitzt Zeitrechnung, Erkennung, Statistik, Exportplanung und
  Vergleiche. Verwende reine Daten und Berechnungen ohne Prozesse, Pfade,
  Systemzeit oder GUI.
- `media` sucht die Werkzeuge, startet FFmpeg und FFprobe über
  `std::process::Command`, liest Pipes und übersetzt deren Daten in Domain-Werte.
  Verwende getrennte Argumente, absolute Programmpfade und `Path` oder
  `OsStr` für Pfade. Starte die Werkzeuge mit `CREATE_NO_WINDOW`, leere beide
  Ausgabepipes, prüfe den Exitcode und warte jedes Kind ab.
- `jobs` steuert mit `domain` und `media` Reihenfolge, Lebenszyklus,
  Artefakte, Abbruch, Überprüfung und Freigabe. Widgets gehören in `ui`.
- `ui` zeigt Daten an, verarbeitet Eingaben und verwaltet den lokalen
  Ansichtsstatus. Übergib ausgewählte Pfade über die öffentliche Job-API.
  Der Renderpfad bleibt frei von blockierenden Aufrufen und Datei-I/O.
- `main` konfiguriert das Fenster, verbindet die Schichten und koordiniert
  das Beenden über öffentliche APIs.

## Regeln

- Schreibe UI-Texte und Meldungen für Nutzer auf Deutsch.
- Dokumentiere öffentliche Typen und Funktionen mit `///`. Gib die
  Einheiten und mögliche Fehler an.
- Strebe unter 250 Zeilen je handgeschriebener Datei an. Die Obergrenze
  beträgt 350 Zeilen.
- Verwende sicheres Rust und halte beide Crate-Wurzeln bei
  `#![forbid(unsafe_code)]`. Verzichte auf native Medienbindings und
  implizite Tool-Downloads. Gib bei ungültigen externen Daten Fehler zurück.
- Bewahre Quell-PTS, Zeitbasen, PTS-Paare und Audio-Offset. Leite
  Bildzeitpunkte aus den PTS ab und rechne mit gekürzten Brüchen und
  geprüften ganzzahligen Zwischenwerten.
- Kopiere Audio ausschließlich per Stream-Copy. Erhalte die Zeitbeziehung
  zwischen Audio und Video.
- Beende beim Abbruch gestartete Kindprozesse und warte deren Ende ab.
  Entferne nur temporäre Artefakte des abgebrochenen Laufs.
- Schütze Originaldateien und vorhandene Zielpfade vor Überschreiben.
  Nur `jobs` darf eine erfolgreich geprüfte Ausgabedatei freigeben.

## Prüfungen pro Auftrag

```powershell
cargo fmt --all -- --check
cargo check
cargo test
cargo clippy -- -D warnings
cargo clippy --all-targets --locked -- -D warnings
```

Prüfe Änderungen an Abhängigkeiten mit `cargo tree -d` und führe
`Cargo.lock` im Repository. Melde fehlende Prüfvoraussetzungen.

## Medientests und Windows-CI

- Halte die normale Testsuite unabhängig von FFmpeg und Netzwerkzugriffen.
  Markiere reale Medienfälle mit `#[ignore]` und erzeuge eigene Fixtures aus
  lavfi in exklusiven temporären Ordnern. Füge keine Clips oder Medienwerkzeuge
  zum Repository hinzu.
- Setze für lokale Medienfälle `TRUERATE_FFMPEG_DIR` auf den Ordner des
  Werkzeugpaars. Starte die CPU-Medienfälle mit
  `cargo test --locked --test e2e -- --ignored --nocapture --skip gpu_when_requested`.
  Der GPU-Fall erfordert `TRUERATE_TEST_GPU=1` und funktionsfähige Hardware.
- Prüfe reale Ausgabezeitachsen und Audioinhalte unabhängig vom Produktverifier.
  Halte CI-Downloads versioniert und prüfe das Archiv gegen den veröffentlichten
  SHA-256. Fehlende Pflichtvoraussetzungen müssen den Medienjob fehlschlagen lassen.
- Dokumentiere gemessene Abnahmeergebnisse, Grenzen und ausstehende Prüfungen
  in [docs/acceptance.md](docs/acceptance.md).
