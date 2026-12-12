# Exportzeitpläne

TR‑05 erzeugt aus geprüften Original-PTS und einem bestätigten exklusiven
Videoende einen Zeitplan. Die Analyse liefert die Auswahl der Inhaltsbilder.
Der Aufrufer übergibt die gespeicherten Originalmesswerte, die PTS-Bestätigung
und das gesicherte Ende an SourceTimeline. Für die FFmpeg-Argumente übergibt
er außerdem die Originalpfade, Spurmetadaten und den Nachweis progressiver
Frames mit konstantem Pixelformat und konstanten Farbparametern.

## VFR

Strikt hält das erste Bild und jedes weitere von der Analyse als neu
klassifizierte Bild an seinem Originalzeitpunkt. Player-Kompatibilität nimmt
bei Lücken über 500 ms den letzten echten Quell-PTS bis einschließlich der
500-ms-Grenze. Das gilt auch für den Abstand bis zum exklusiven Videoende E.
Der Plan zählt zusätzliche Haltebilder separat. Eine native Lücke ohne
passenden Quell-PTS sperrt diesen Modus. CFR bleibt eine mögliche Wahl.

Bei der Quellzeitbasis A/B erhält jedes gehaltene Bild mit PTS p eine
Zeile der Form p, p×A und 1/B, jeweils durch genau ein Leerzeichen getrennt.
Die Map besteht aus ASCII-Zeilen mit LF. Der Job legt sie unter dem
relativen Namen keep.map in seinem Arbeitsverzeichnis ab. Die Zahlen in
der zweiten Spalte stehen bereits in der Ausgabebasis 1/B.

120 Quellbilder in 2 s bei 1/15360 haben 256 Ticks pro Frame. Bei identischen
Bildpaaren hält der Plan 60 Bilder mit je 512 Ticks Abstand. Die erste,
zweite und letzte Zeile lauten im Beispiel

~~~text
0 0 1/15360
512 512 1/15360
30208 30208 1/15360
~~~

E liegt bei 30720 Ticks. Die Restzeit ab dem letzten PTS ist
512/15360 s = 1/30 s. Die nullbasierte letzte Paketnummer ist 59.

~~~text
settb=expr=1/15360,fsync=file=keep.map
setts=pts=PTS:dts=DTS:duration=if(eq(N\,59)\,(1/30)/TB\,NEXT_PTS-PTS)
~~~

Die Backslashes vor den drei Kommata gehören zum einzelnen Bitstream-
Filterargument. Ein Standbild über 10 s bei 60 fps ergibt strikt ein Bild
mit 10 s Dauer. Player-Kompatibilität ergibt ein Inhaltsbild plus 19
Haltebilder bei 0, 0,5, …, 9,5 s und 0,5 s Schlussdauer.
[FFmpeg fsync](https://ffmpeg.org/ffmpeg-filters.html#fsync) ·
[FFmpeg setts](https://ffmpeg.org/ffmpeg-bitstream-filters.html#setts)

## CFR

CFR sampelt alle Originalbilder auf der gewählten Rate P/Q. Dazu zählen
exakte Vorschläge aus der Analyse, manuelle Brüche wie 30000/1001 sowie
Dezimalraten wie 29,97 = 2997/100. Bei Videodauer D entstehen
M = max(1, round(D × P/Q)) Bilder. Halbe Werte runden auf. Die Solldauer
ist M × Q/P und der j-te sichtbare Zeitpunkt ist t₀ + j × Q/P.
L = kgV(B,P) ist die Zahl der Videoticks pro Sekunde und S = t₀ × L
ist der erste Ausgabe-PTS. Die Addition von S stellt den Originalstart
wieder her. Für ein Einzelbild setzt der Filter den einzigen PTS direkt
auf S.

Aus 2 s Material bei B = 15360, P/Q = 30/1 und t₀ = 0 folgen
M = 60, L = 15360 und S = 0. Die PTS reichen von 0 bis 30208 und die
Schlussdauer beträgt 512 Ticks.

~~~text
setpts=PTS-STARTPTS,fps=fps=30/1:round=near:eof_action=round,tpad=stop_mode=clone:stop=1,trim=end_frame=60,settb=expr=1/15360,setpts=PTS+(0)
setts=pts=PTS:dts=DTS:duration=(1/30)/TB
~~~

Die absolute Dauerdifferenz muss kleiner sein als die kürzere von
Quell- und Zielperiode. Bei variablen PTS zählt der kleinste gesicherte
positive Abstand einschließlich der Schlussdauer. Bei 61 Bildern
über 61/60 s und einem Ziel von 30 fps runden 30,5 Bilder auf 31.
Sowohl 30 als auch 31 Bilder verfehlen die Quelldauer exakt um 1/60 s.
Damit greift die Sperre. Wenn die Audiozeitachse beim Kopieren exakt
erhalten bleibt, kann sie die Änderung der Gesamtspanne nur verkleinern
oder auf demselben Betrag halten.
[FFmpeg fps](https://ffmpeg.org/ffmpeg-filters.html#fps)

## Container und Prüfung

MP4 nutzt L für die Videospur und den gemeinsamen passenden Maßstab H
für die Movie-Zeitachse. H ist das kgV aus L und den gekürzten Nennern
der Audiostarts. Matroska wird separat gewählt und erfordert für dieses
Profil exakte Videozeitpunkte und Audioticks auf dem Millisekundenraster.
Der Plan prüft die darstellbaren Zeitwerte, die benötigten FFmpeg-Optionen,
den getesteten Encoder, sein unterstütztes Pixelformat und bekannte
Farbwerte. Die Argumente übernehmen alle Audiostreams per Stream-Copy.
[FFmpeg MP4-Zeitskalen](https://ffmpeg.org/ffmpeg-formats.html#mov_002c-mp4_002c-ismv) ·
[FFmpeg Matroska](https://ffmpeg.org/ffmpeg-formats.html#matroska)

Der isolierte Medientest verwendet testsrc2 mit 320×180 Pixeln, 30 fps
und 2 s Dauer. Die Quell-MP4 wird mit fps=60, libx264, CRF 0 und
Zeitskala 15360 erzeugt. ffprobe prüft bei beiden Argumentfolgen
alle Bild- und Paket-PTS, die Bildzahl 60, die Schlussdauer von
512 Ticks und die Gesamtdauer von 30720 Ticks. Eine zweite Quelle
mit B‑Frames prüft zusätzlich die VFR-Bildzuordnung per Hash der
dekodierten Frames. TR‑06 übernimmt den Dateistand- und PTS-Abgleich,
die Prüfung der Audio- und Ausgabezeitachsen und die Freigabe.
