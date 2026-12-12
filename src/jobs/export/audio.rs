use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Write},
    path::PathBuf,
};

use crate::{
    domain::{
        media::AudioStream,
        verify::{
            AudioPacket, AudioTrack, Bounds, Check, VideoCheck, compare_audio, invalid, near,
        },
    },
    media::packets::Probe,
};

use crate::jobs::workspace::ExportDir;

pub(super) struct SourceAudio {
    tracks: Vec<Track>,
}

struct Track {
    evidence: AudioTrack,
    spool: PathBuf,
    audible: Bounds,
}

impl SourceAudio {
    pub fn read(
        probe: &Probe<'_>,
        streams: &[AudioStream],
        workspace: &mut ExportDir,
    ) -> Check<Self> {
        let indices = indices(streams)?;
        let mut tracks = streams
            .iter()
            .enumerate()
            .map(|(i, stream)| {
                let (spool, file) = workspace.create_file(&format!("audio-{i}.jsonl"))?;
                let writer = BufWriter::new(file);
                Ok((AudioTrack::new(stream)?, spool, writer))
            })
            .collect::<Check<Vec<_>>>()?;
        probe
            .audio_packets(|index, packet| {
                let (track, _, writer) = &mut tracks[slot(&indices, index)?];
                track.push(&packet)?;
                serde_json::to_writer(&mut *writer, &packet)?;
                writer.write_all(b"\n")
            })
            .map_err(std::io::Error::other)?;
        let tracks = tracks
            .into_iter()
            .zip(streams)
            .map(|((track, spool, mut writer), stream)| {
                writer.flush()?;
                Ok(Track {
                    audible: track.audible(stream)?,
                    evidence: track,
                    spool,
                })
            })
            .collect::<Check<Vec<_>>>()?;
        Ok(Self { tracks })
    }

    pub fn check_planned_span(&self, video: &VideoCheck<'_>) -> Check<()> {
        let mut source = video.source;
        let mut planned = video.expected()?;
        for track in &self.tracks {
            source.include(track.audible)?;
            planned.include(track.audible)?;
        }
        video.check_span(source, planned, "die geplante Gesamtspanne")
    }

    pub fn compare(
        &self,
        probe: &Probe<'_>,
        source_streams: &[AudioStream],
        output_streams: &[AudioStream],
        video: &VideoCheck<'_>,
        output_video: Bounds,
    ) -> Check<Bounds> {
        if source_streams.len() != output_streams.len() {
            return Err(invalid(format!(
                "{} Audiospuren in der Ausgabe. Erwartet wurden {}.",
                output_streams.len(),
                source_streams.len()
            )));
        }
        let indices = indices(output_streams)?;
        let mut tracks = source_streams
            .iter()
            .zip(output_streams)
            .zip(&self.tracks)
            .map(|((source, output), track)| {
                compare_audio(source, output)?;
                Ok((
                    AudioTrack::new(output)?,
                    BufReader::new(File::open(&track.spool)?),
                ))
            })
            .collect::<Check<Vec<_>>>()?;
        let mut line = String::new();
        let video_tick = video.half_tick()?;
        probe
            .audio_packets(|index, packet| {
                let i = slot(&indices, index)?;
                let (output, reader) = &mut tracks[i];
                let track = &self.tracks[i];
                line.clear();
                if reader.read_line(&mut line)? == 0 {
                    return Err(invalid(format!(
                        "Zusätzliches Paket in Audiospur {}.",
                        output.index
                    )));
                }
                let source: AudioPacket = serde_json::from_str(&line)?;
                track.evidence.compare_packet(
                    output,
                    &source,
                    &packet,
                    video.source,
                    output_video,
                    video_tick,
                )?;
                output.push(&packet)
            })
            .map_err(std::io::Error::other)?;
        let mut source_span = video.source;
        let mut target_span = output_video;
        let planned_end = video.expected()?.end;
        for ((source, (output, _)), stream) in self.tracks.iter().zip(tracks).zip(output_streams) {
            if source.evidence.count != output.count {
                return Err(invalid(format!(
                    "Audiospur {} enthält {} Pakete. Erwartet wurden {}.",
                    output.index, output.count, source.evidence.count
                )));
            }
            let audible = output.audible(stream)?;
            let tolerance = output.half_tick()?.add(video_tick)?;
            if !near(
                audible.start.sub(output_video.start)?,
                source.audible.start.sub(video.source.start)?,
                tolerance,
            )? {
                return Err(invalid(format!(
                    "Hörbarer Beginn von Audiospur {} weicht ab.",
                    output.index
                )));
            }
            if !near(
                audible.end.sub(output_video.end)?,
                source.audible.end.sub(planned_end)?,
                tolerance,
            )? {
                return Err(invalid(format!(
                    "Hörbares Ende von Audiospur {} weicht ab.",
                    output.index
                )));
            }
            source_span.include(source.audible)?;
            target_span.include(audible)?;
        }
        video.check_span(source_span, target_span, "die Gesamtspanne")?;
        Ok(target_span)
    }
}

fn indices(streams: &[AudioStream]) -> Check<HashMap<u32, usize>> {
    let indices: HashMap<_, _> = streams
        .iter()
        .enumerate()
        .map(|(i, s)| (s.info.index, i))
        .collect();
    if indices.len() != streams.len() {
        return Err(invalid("Doppelte Spurindizes im Audio."));
    }
    Ok(indices)
}

fn slot(indices: &HashMap<u32, usize>, index: u32) -> Check<usize> {
    indices
        .get(&index)
        .copied()
        .ok_or_else(|| invalid(format!("Paket in unbekannter Audiospur {index}.")))
}
