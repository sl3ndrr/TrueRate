use std::io;

use serde::Deserialize;

use crate::domain::verify::{AudioPacket, invalid};

use super::{Probe, ProcessError, valid_pts};

#[derive(Deserialize)]
struct Packet {
    stream_index: u32,
    pts: Option<i64>,
    duration: Option<i64>,
    data_hash: Option<String>,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Deserialize)]
struct SideData {
    side_data_type: String,
    skip_samples: Option<u32>,
    discard_padding: Option<u32>,
}

impl Packet {
    fn into_evidence(self) -> io::Result<AudioPacket> {
        let at = |field| invalid(format!("Audiospur {}: {field}.", self.stream_index));
        let pts = self
            .pts
            .filter(|&pts| valid_pts(pts))
            .ok_or_else(|| at("Paket-PTS fehlt"))?;
        let duration = self
            .duration
            .filter(|&duration| duration > 0)
            .ok_or_else(|| at("Paketdauer fehlt"))?;
        let hash = self
            .data_hash
            .and_then(|value| {
                let (kind, hex) = value.split_once(':')?;
                (kind.eq_ignore_ascii_case("sha256")
                    && hex.len() == 64
                    && hex.bytes().all(|c| c.is_ascii_hexdigit()))
                .then(|| hex.to_ascii_lowercase())
            })
            .ok_or_else(|| at("SHA-256 des Pakets fehlt oder ist ungültig"))?;
        let (skip, padding) = match self.side_data_list.as_slice() {
            [] => (0, 0),
            [side] if side.side_data_type == "Skip Samples" => {
                let (Some(skip), Some(padding)) = (side.skip_samples, side.discard_padding) else {
                    return Err(at("Priming oder Padding ist nicht belegt"));
                };
                (skip, padding)
            }
            _ => return Err(at("Paket-Zusatzdaten lassen sich nicht sicher prüfen")),
        };
        Ok(AudioPacket {
            pts,
            duration,
            hash,
            skip,
            padding,
        })
    }
}

impl Probe<'_> {
    pub fn audio_packets(
        &self,
        mut packet: impl FnMut(u32, AudioPacket) -> io::Result<()> + Send,
    ) -> Result<(), ProcessError> {
        self.records(
            &[
                "-select_streams", "a", "-show_packets", "-show_data_hash", "sha256", "-show_entries",
                "packet=stream_index,pts,duration,data_hash:packet_side_data=side_data_type,skip_samples,discard_padding",
            ],
            "packets",
            |value: Packet| packet(value.stream_index, value.into_evidence()?),
        )
    }
}
