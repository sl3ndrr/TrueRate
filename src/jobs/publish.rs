//! Freigabe mit atomarer Namensreservierung auf dem Zielvolume.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

use super::worker::Cancellation;

pub(super) fn verified(
    temporary: &Path,
    directory: &Path,
    stem: &OsStr,
    extension: &str,
    stop: &Cancellation,
    publishing: impl FnOnce(),
) -> io::Result<PathBuf> {
    if !stop.publish() {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Der Export wurde abgebrochen.",
        ));
    }
    publishing();
    for number in 1_u64.. {
        let mut name = stem.to_os_string();
        name.push("_fixed");
        if number != 1 {
            name.push(format!("_{number}"));
        }
        name.push(".");
        name.push(extension);
        let target = directory.join(name);
        match fs::hard_link(temporary, &target) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                let reason = if error.kind() == io::ErrorKind::Unsupported
                    || cfg!(windows) && matches!(error.raw_os_error(), Some(1 | 50))
                {
                    "Das Zielvolume unterstützt keine Hardlinks. Wähle ein geeignetes Volume."
                } else {
                    "Ausgabe konnte nicht per Hardlink freigegeben werden."
                };
                return Err(io::Error::new(
                    error.kind(),
                    format!("{reason} {} ({error})", target.display()),
                ));
            }
        }
    }
    unreachable!("Dateisystem unterstützt keine u64-Anzahl an Namensvarianten.")
}
