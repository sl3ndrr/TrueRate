//! Werkzeugsuche und Ermittlung der FFmpeg-Funktionen.

use std::{
    env,
    ffi::OsStr,
    fmt, io,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
    time::Duration,
};

use super::process::{self, ProcessError};

/// Absolute Pfade zu den beiden Werkzeugen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolPaths {
    /// Pfad zu FFmpeg.
    pub ffmpeg: PathBuf,
    /// Pfad zu FFprobe.
    pub ffprobe: PathBuf,
}

/// Fehler beim Suchen eines Werkzeugs.
#[derive(Debug)]
pub enum DiscoveryError {
    /// Der Pfad der laufenden Anwendung konnte nicht bestimmt werden.
    AppDirectory(io::Error),
    /// Das genannte Werkzeug wurde in keinem Suchordner gefunden.
    Missing(&'static str),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AppDirectory(error) => {
                write!(f, "App-Ordner konnte nicht ermittelt werden: {error}")
            }
            Self::Missing(name) => write!(f, "{name} wurde nicht gefunden."),
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::AppDirectory(error) => Some(error),
            Self::Missing(_) => None,
        }
    }
}

impl ToolPaths {
    /// Sucht pro Tool im gewählten Ordner, im Unterordner `tools` neben der
    /// Anwendung und danach in `PATH`. Meldet ein fehlendes Werkzeug als Fehler.
    pub fn discover(selected: Option<&Path>) -> Result<Self, DiscoveryError> {
        let exe = env::current_exe().map_err(DiscoveryError::AppDirectory)?;
        let app_dir = exe.parent().ok_or_else(|| {
            DiscoveryError::AppDirectory(io::Error::other(
                "Die Anwendung hat keinen übergeordneten Ordner.",
            ))
        })?;
        Self::discover_in(selected, app_dir, env::var_os("PATH").as_deref())
    }

    fn discover_in(
        selected: Option<&Path>,
        app_dir: &Path,
        path: Option<&OsStr>,
    ) -> Result<Self, DiscoveryError> {
        let app_tools = app_dir.join("tools");
        let dirs: Vec<_> = selected
            .into_iter()
            .chain(std::iter::once(app_tools.as_path()))
            .map(Path::to_path_buf)
            .chain(
                path.into_iter()
                    .flat_map(env::split_paths)
                    .filter(|p| !p.as_os_str().is_empty()),
            )
            .collect();
        let find = |name| {
            dirs.iter()
                .map(|dir| dir.join(name))
                .filter(|candidate| candidate.is_file())
                .find_map(|candidate| candidate.canonicalize().ok())
                .ok_or(DiscoveryError::Missing(name))
        };
        Ok(Self {
            ffmpeg: find("ffmpeg.exe")?,
            ffprobe: find("ffprobe.exe")?,
        })
    }
}

/// Das Ergebnis einer Abfrage der installierten Medienwerkzeuge.
#[derive(Debug)]
pub struct ToolCapabilities {
    /// Ausgabe von FFmpeg `-version`.
    pub ffmpeg_version: String,
    /// Ausgabe von FFprobe `-version`.
    pub ffprobe_version: String,
    /// Der Filter `fsync` ist gelistet.
    pub fsync: bool,
    /// Der Filter `fps` ist gelistet.
    pub fps: bool,
    /// Der Bitstream-Filter `setts` ist gelistet.
    pub setts: bool,
    /// `-stats_enc_pre` steht in der Hilfe.
    pub stats_enc_pre: bool,
    /// `-fps_mode` steht in der Hilfe.
    pub fps_mode: bool,
    /// `-enc_time_base` steht in der Hilfe.
    pub enc_time_base: bool,
    /// Gelistete Hardware-Beschleunigungsmethoden.
    pub hwaccels: Vec<String>,
    /// Ergebnisse je ausgewähltem Videoencoder in Aufrufreihenfolge.
    pub encoders: Vec<EncoderCapability>,
}

/// Angezeigte und tatsächlich getestete Verfügbarkeit eines Videoencoders.
#[derive(Debug)]
pub struct EncoderCapability {
    /// Übergebener FFmpeg-Name des Encoders.
    pub name: String,
    /// Der Videoencoder steht in der Encoderliste.
    pub listed: bool,
    /// Ausgabe von `-h encoder=NAME` oder Fehler bei der Abfrage.
    pub help: Result<String, ProcessError>,
    /// Erfolg oder Fehler des Encodiertests mit drei Bildern.
    pub test: Result<(), ProcessError>,
}

/// Fragt Versionen, Funktionslisten und Hilfe ab und testet die gewählten Videoencoder.
///
/// Das Zeitlimit gilt pro Prozess. Pflichtabfragen und Abbruch liefern einen Gesamtfehler.
/// Hilfe und Test jedes Encoders haben eigene Ergebnisse, damit ein NVENC-Fehler
/// einen funktionierenden CPU-Encoder verfügbar lässt.
pub fn inspect(
    paths: &ToolPaths,
    encoders: &[&str],
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<ToolCapabilities, ProcessError> {
    let ffmpeg = |args: &[&str]| run_text(&paths.ffmpeg, args, timeout, cancelled);
    let ffmpeg_version = ffmpeg(&["-version"])?;
    let ffprobe_version = run_text(&paths.ffprobe, &["-version"], timeout, cancelled)?;
    let filters = ffmpeg(&["-hide_banner", "-filters"])?;
    let bsfs = ffmpeg(&["-hide_banner", "-bsfs"])?;
    let listed_encoders = ffmpeg(&["-hide_banner", "-encoders"])?;
    let hwaccels = ffmpeg(&["-hide_banner", "-hwaccels"])?;
    let help = ffmpeg(&["-hide_banner", "-h", "full"])?;
    let encoders = encoders
        .iter()
        .map(|&name| {
            let help =
                keep_encoder_result(ffmpeg(&["-hide_banner", "-h", &format!("encoder={name}")]))?;
            let test = keep_encoder_result(
                ffmpeg(&[
                    "-hide_banner",
                    "-nostdin",
                    "-v",
                    "error",
                    "-xerror",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=c=black:s=256x256:r=30",
                    "-frames:v",
                    "3",
                    "-c:v",
                    name,
                    "-f",
                    "null",
                    "-",
                ])
                .map(drop),
            )?;
            Ok(EncoderCapability {
                name: name.to_owned(),
                listed: table_names(&listed_encoders, |flags| {
                    flags.starts_with('V') && flags.len() == 6
                })
                .any(|entry| entry == name),
                help,
                test,
            })
        })
        .collect::<Result<_, ProcessError>>()?;
    Ok(ToolCapabilities {
        ffmpeg_version,
        ffprobe_version,
        fsync: table_names(&filters, |_| true).any(|name| name == "fsync"),
        fps: table_names(&filters, |_| true).any(|name| name == "fps"),
        setts: section_names(&bsfs, "Bitstream filters:").any(|name| name == "setts"),
        stats_enc_pre: has_option(&help, "-stats_enc_pre"),
        fps_mode: has_option(&help, "-fps_mode"),
        enc_time_base: has_option(&help, "-enc_time_base"),
        hwaccels: section_names(&hwaccels, "Hardware acceleration methods:")
            .map(str::to_owned)
            .collect(),
        encoders,
    })
}

fn run_text(
    program: &Path,
    args: &[&str],
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<String, ProcessError> {
    let args: Vec<_> = args.iter().map(OsStr::new).collect();
    let output = process::run(program, &args, timeout, cancelled)?;
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok(text)
}

fn keep_encoder_result<T>(
    result: Result<T, ProcessError>,
) -> Result<Result<T, ProcessError>, ProcessError> {
    match result {
        Err(ProcessError::Cancelled) => Err(ProcessError::Cancelled),
        result => Ok(result),
    }
}

fn table_names(text: &str, accept_flags: impl Fn(&str) -> bool) -> impl Iterator<Item = &str> {
    text.lines().filter_map(move |line| {
        let mut words = line.split_whitespace();
        let flags = words.next()?;
        if !accept_flags(flags) || !flags.bytes().all(|c| c == b'.' || c.is_ascii_uppercase()) {
            return None;
        }
        let name = words.next()?;
        (name != "=").then_some(name)
    })
}

fn section_names<'a>(text: &'a str, header: &str) -> impl Iterator<Item = &'a str> {
    text.lines()
        .map(str::trim)
        .skip_while(move |line| *line != header)
        .skip(1)
        .skip_while(|line| line.is_empty())
        .take_while(|line| !line.is_empty() && !line.contains(char::is_whitespace))
}

fn has_option(help: &str, option: &str) -> bool {
    help.lines().any(|line| {
        let name = line.split_whitespace().next().unwrap_or_default();
        name.split('[').next() == Some(option)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn search_order_is_per_tool_and_missing_tools_are_reported() {
        let root = env::temp_dir().join(format!("TrueRate Werkzeugsuche {}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let selected = root.join("gewählt");
        let app = root.join("App");
        let app_tools = app.join("tools");
        let path_dir = root.join("Pfad mit Leerzeichen");
        for dir in [&selected, &app_tools, &path_dir] {
            fs::create_dir_all(dir).unwrap();
        }
        let path = env::join_paths([&path_dir]).unwrap();
        let discover = || ToolPaths::discover_in(Some(&selected), &app, Some(&path));
        assert!(matches!(
            discover(),
            Err(DiscoveryError::Missing("ffmpeg.exe"))
        ));

        let ffmpeg = selected.join("ffmpeg.exe");
        fs::write(&ffmpeg, []).unwrap();
        fs::write(app_tools.join("ffmpeg.exe"), []).unwrap();
        assert!(matches!(
            discover(),
            Err(DiscoveryError::Missing("ffprobe.exe"))
        ));

        let path_probe = path_dir.join("ffprobe.exe");
        fs::write(&path_probe, []).unwrap();
        let found = discover().unwrap();
        assert_eq!(found.ffmpeg, ffmpeg.canonicalize().unwrap());
        assert_eq!(found.ffprobe, path_probe.canonicalize().unwrap());

        let app_probe = app_tools.join("ffprobe.exe");
        fs::write(&app_probe, []).unwrap();
        assert_eq!(
            discover().unwrap().ffprobe,
            app_probe.canonicalize().unwrap()
        );
    }

    #[test]
    fn recognizes_exact_names_and_stream_options() {
        let filters =
            "Filters:\n .. fps V->V description\n T.C fsync V->V description\n .. fps2 V->V";
        assert_eq!(
            table_names(filters, |_| true).collect::<Vec<_>>(),
            ["fps", "fsync", "fps2"]
        );
        let help = "  -stats_enc_pre_fmt[:specifier] format\n  -fps_mode[:specifier] string\n  -enc_time_base ratio";
        assert!(!has_option(help, "-stats_enc_pre"));
        assert!(has_option(help, "-fps_mode"));
        assert!(has_option(help, "-enc_time_base"));
        assert_eq!(
            section_names(
                "Bitstream filters:\nsetts\nsetts_extra\n\nExiting with code 0",
                "Bitstream filters:"
            )
            .collect::<Vec<_>>(),
            ["setts", "setts_extra"]
        );
    }
}
