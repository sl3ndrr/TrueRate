# Abnahme TR-08

Stand 13. Dezember 2026 auf dem lokalen Checkout von TR-07
(`1e310f5`) mit den TR-08-Änderungen.

## Prüfstand

| Komponente | Lokaler Lauf |
| --- | --- |
| Betriebssystem | Windows 11 Home 26H2 x64, Build 26300.10251 |
| Rust | rustc 1.100.1 (`20ddd0171`, 2026-11-25), `x86_64-pc-windows-msvc` |
| Linker und SDK | Mit Rust ausgelieferter LLVM-Linker, MSVC-CRT und Windows SDK 10.0.26100 lokal bereitgestellt |
| Medienwerkzeuge | FFmpeg und FFprobe `9.1-essentials_build-www.gyan.dev`, GCC 16.2.0 (MSYS2, Rev6) |
| CPU | AMD Ryzen 7 3700X, 8 Kerne, 16 logische Prozessoren |
| Hardwarelauf | NVIDIA GeForce RTX 5070, Treiber 621.47 |

Das lokale ZIP und die Versionsbindung in Windows-CI verwenden
`b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd`
für `ffmpeg-9.1-essentials_build.zip`. [Versionsarchiv und veröffentlichter SHA-256](https://github.com/GyanD/codexffmpeg/releases/expanded_assets/9.1)

## Bestandene Medienfälle

Alle Quellen entstanden beim Test aus festen lavfi-Graphen. Die Tests
steuern Analyse und Freigabe über die öffentliche Job-Queue. Separate
ffprobe-Aufrufe prüfen Bild- und Paket-PTS, Paketdauer und sichtbares Ende
gegen erwartete rationale Zeitwerte. Die Audioprüfung vergleicht pro Spur
Codec, Kanäle, Abtastrate, Start, Dauer und alle Paket-PTS, DTS, Dauern,
AAC-Zusatzdaten und SHA-256-Payload-Hashes. Der Lumatest liest die dekodierten
Bilder mit einem separaten FFmpeg-Aufruf.

| Fall | Lokal beobachtetes Ergebnis |
| --- | --- |
| MP4/H.264 mit Stereo-AAC (44,1 kHz) | Schwelle 0, 240 Eingangsframes, 120 Inhaltsbilder und genau 50 % Duplikate. VFR strikt, VFR kompatibel und CFR 30 erzeugten je 120 Bilder über 4 s. Audio blieb paketgleich. |
| Variable PTS und Schlussstandzeit | Ein Quell-PTS bei 150 ms fehlt. Strikt erschienen vier Bilder bei 0, 100, 200 und 300 ms. Kompatibles VFR ergänzte Haltebilder bei 800, 1300 und 1800 ms. Beide Dateien endeten bei 2000 ms. Dekodierte Luma-Stufen 30, 70, 110 und 150 belegten die Reihenfolge. Die Haltebilder zeigten jeweils Stufe 150. Die Ausgaben waren stumm. |
| Inhaltsrhythmen | 24-in-60 ergab 48 von 120 Inhaltsbildern, der Wechsel 24/30 in 60 ergab 108 von 240, und 30000/1001 in 60000/1001 ergab 60 von 120. Letzterer Fall exportierte mit exaktem CFR 30000/1001 nach MP4/HEVC (libx265). |
| Einzelbild und Audio-Versatz | MOV/H.264 mit einem sichtbaren 500-ms-Bild und zwei AAC-Spuren exportierte nach MP4 mit CFR 2. Die zweite Spur startete bei 6176 von 48000 Ticks nach Videostart. Beide Spuren blieben zeit- und paketgleich. |
| Eingabematrix und MKV-Ausgabe | CPU-Analyse akzeptierte MP4/H.264, MOV/HEVC, MKV/AV1, AVI/H.264 ohne B-Frames und WebM/VP9 mit je 20 Bildern. Die MKV/AV1-Quelle exportierte als stummes MKV/H.264 mit exakt 20 CFR-Bildern im Millisekundenraster. |
| Fehler und Abbruch | Der auf 64 Byte gekürzte MP4-Clip lieferte einen Analysefehler. Vorhandenes Ziel und Quelle blieben beim Export bytegleich, neue Ausgaben erhielten numerische Suffixe. Ein Abbruch nach Decode-Fortschritt beendete den aktiven Lauf und räumte seinen Cache auf. |
| CUDA und NVENC | CUDA dekodierte die H.264-Quelle ohne CPU-Rückfall und bestätigte dieselbe Bildauswahl wie die CPU. H.264 NVENC und HEVC NVENC erzeugten je einen stummen MP4-Export mit 60 CFR-Bildern bei 30 fps. |

## Grenzen und ausgelassene Kombinationen

- Die Matrix prüft die genannten Container-Codec-Paare. Für AVI und WebM
  ist die Analyse belegt. AVI mit B-Frames, weitere Codec-Container-Paare
  und alle Kombinationen aus Eingabe, Ausgabe und Encoder sind offen.
- MKV-Ausgabe ist über CFR 20 mit stummer Quelle geprüft. MKV mit Ton,
  MKV-VFR, Audioformate außer AAC und Codecwechsel bei Audio sind in dieser
  Serie ausgelassen. MKV setzt exakt darstellbare Video- und Audioticks
  auf dem Millisekundenraster voraus.
- Exportnachweise gelten für progressive SDR-Quellen mit konstanten
  Formateigenschaften. HDR, Interlacing, wechselnde Pixelformate,
  zusätzliche Videospuren und Untertitel sind hier nicht abgedeckt.
- Hardwaretests decken H.264-Decode mit CUDA und beide NVENC-Encoder für
  CFR/MP4 auf der genannten Karte ab. Andere Karten, GPU-Decode weiterer
  Codecs und VFR/NVENC sind offen. Es wurden keine GPU-Leistungswerte erhoben.
- Der aktive Abbruch ist für die CPU-Analyse gemessen. Der alte
  Sicherheits-Testzugang prüft Exportabbruch mit lokalen Ersatzprozessen.

## Release-Benchmark 1080p60

Quelle war `testsrc2=size=1920x1080:rate=60:duration=6`, stumm, H.264
`libx264 -preset ultrafast -crf 18 -threads:v 4`, yuv420p/BT.709, 360
Bilder. Die Clip-Erzeugung lag außerhalb der Messung. Die Analyse lief
mit CPU-Decode und Schwelle 0. Die native Desktop-Messung lief dreimal
bei der Standardfenstergröße von 1360 × 860 logischen Punkten mit jeweils
frisch gestartetem Release-Prozess.

| Lauf | Analysezeit | Durchsatz | TrueRate Peak-Working-Set | FFmpeg Peak-Working-Set | UI-CPU-Framezeit Median / P95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1 | 0,339 s | 1061,0 Bilder/s | 92,1 MiB | 149,6 MiB | 0,90 / 1,58 ms |
| 2 | 0,343 s | 1049,6 Bilder/s | 92,5 MiB | 149,1 MiB | 1,00 / 3,35 ms |
| 3 | 0,343 s | 1050,3 Bilder/s | 92,4 MiB | 149,2 MiB | 1,00 / 2,67 ms |

Die Release-Kopie für die Messung reihte den synthetischen Clip nach der
Werkzeugprüfung über den regulären UI-Auftrag ein. Gestoppt wurde beim
Eintreffen des Analyseergebnisses in der UI. Die CPU-Framezeit stammt aus
`eframe::Frame::info().cpu_usage` während des Auftrags, mit 24 Samples
je Lauf und dem Perzentil nach nächstgrößerem Rang. Sie beschreibt die
CPU-Zeit der Fensterintegration. Präsentationszeiten am Bildschirm wurden
nicht erhoben. Die Prozess-Peaks wurden mit `PeakWorkingSet64` getrennt
erfasst (Polling mit 12 ms Sollintervall). FFprobe erreichte höchstens
20,0 MiB in den beobachteten Samples. Die Instrumentierung lag außerhalb
des Repositorys.

Der reproduzierbare Release-Test über die öffentliche Queue maß **1128,9
Bilder/s** (0,319 s) und **15,54 ms Abbruchlatenz** von `Request::Cancel`
nach dem ersten Decode-Fortschritt bis `Outcome::Cancelled`. Diese
Einzelmessung enthält keinen Fenster- oder Eingabeweg.

~~~powershell
cargo test --release --locked --test e2e damaged_source_and_active_cancellation -- --ignored --nocapture
~~~

## Lokale Abschlussprüfungen

| Prüfung | Ergebnis |
| --- | --- |
| `cargo fmt --all -- --check` und `cargo check` | Bestanden |
| `cargo test` mit `CARGO_NET_OFFLINE=true` | 53 bestanden, 10 ignoriert |
| `cargo clippy -- -D warnings` und `cargo clippy --all-targets --locked -- -D warnings` | Bestanden |
| `cargo test --test e2e -- --ignored --nocapture` mit `TRUERATE_TEST_GPU=1` | 7 bestanden |
| CPU-Aufruf aus dem CI-Workflow | 6 bestanden, GPU-Fall ausgefiltert |
| Vorhandener Medienfall `real_export_profiles` | Bestanden |
| `.\build.bat` | Release mit `Cargo.lock` gebaut |

## Übergabestatus

- Windows-CI ist für Push und Pull Request konfiguriert. Der Pflichtjob für
  CPU-Medien benötigt das geprüfte Werkzeugpaar und führt alle sechs
  CPU-Fälle aus. Der erwartete Fehler ohne Werkzeugpfad wurde lokal geprüft.
  Der gehostete Workflowlauf steht aus.
- Die lokale Codex-Dateisystem-Sandbox verweigerte Hardlinks. Die
  Freigabetests bestanden im lokalen Lauf außerhalb dieser Sandbox.
  Ohne verfügbare SDK-Bibliotheken und Linker schlug der erste Buildversuch
  fehl. Mit lokal bereitgestelltem CRT, SDK und Rust-LLVM-Linker bestand
  `build.bat`.
- In den lokalen Abnahmefällen sind keine Produktfehler offen. Die
  handgeschriebenen Dateien liegen bei höchstens 350 Zeilen. Der Testhelfer
  `tests/support/mod.rs` erreicht 350 Zeilen, `tests/e2e.rs` hat 337 Zeilen.

## Windows-Toolchain und Abhängigkeiten, 16. Dezember 2026

Verglichen wurden `main` bei `5aa9496` und der Update-Branch mit
`eframe` 0.38.1 und `egui_plot` 0.39.0. Beide liefen auf Windows 11 26H2
(Build 26300.10253) mit Rust 1.100.1 für `x86_64-pc-windows-msvc`, dem
LLVM-Linker aus Rust und Windows SDK 10.0.26100. Das vorhandene
FFmpeg-/FFprobe-Paket 9.1 wurde erneut heruntergeladen und gegen den oben
angegebenen Anbieter-Hash geprüft. Der CI-Installationsschritt prüft nun
zusätzlich die benötigten Encoder.

| Prüfung | Ergebnis auf beiden Ständen |
| --- | --- |
| `cargo fmt --all -- --check`, `cargo check --locked` und beide Clippy-Aufrufe der Windows-CI | Bestanden |
| `cargo test --locked` | 53 bestanden, 10 ignoriert. Der simulierte CUDA-Fehler löste den CPU-Rückfall aus. |
| Reale FFmpeg-Fälle | Sechs CPU-Fälle und der separate Test `real_export_profiles` bestanden. Geprüft wurden Formate, Bild- und Paketzeitstempel, Audio-Stream-Copy, Export und Abbruch. |
| `gpu_when_requested` mit `TRUERATE_TEST_GPU=1` | Bestanden auf einer RTX 5070 mit Treiber 621.47. CUDA lieferte dieselbe Bildauswahl wie die CPU. H.264-NVENC und HEVC-NVENC lieferten je 60 CFR-Bilder bei 30 fps. |
| `build.bat` und Windows-Start | Beide Builds öffneten ein reagierendes Hauptfenster und beendeten sich mit Exitcode 0. Die Update-EXE wurde aus einem lokal im bisherigen Release-Aufbau erstellten ZIP gestartet. |
