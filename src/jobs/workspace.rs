//! Exklusive Arbeitsverzeichnisse und datenträgergestützter Messreihencache.

use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use crate::{
    domain::{
        diff::FrameSample,
        media::MediaInfo,
        time::{Rate, Stamp, TimeBase},
    },
    media::raw::check_cancelled,
};

use super::SourceKey;

pub(super) struct WorkDir(PathBuf);

impl WorkDir {
    pub fn create(root: &Path, purpose: &str) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        Self::create_in(root, purpose)
    }

    fn create_in(root: &Path, purpose: &str) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = root.canonicalize()?;
        loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("{purpose}-{}-{number}", std::process::id());
            let path = root.join(name);
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn close(mut self) -> io::Result<()> {
        fs::remove_dir_all(&self.0)?;
        self.0.clear();
        Ok(())
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

pub(super) struct ExportDir {
    path: PathBuf,
    files: Vec<PathBuf>,
}

impl ExportDir {
    pub fn create(target: &Path) -> io::Result<Self> {
        let mut dir = WorkDir::create_in(target, "truerate-export")?;
        let path = std::mem::take(&mut dir.0);
        Ok(Self {
            path,
            files: Vec::new(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn create_file(&mut self, name: &str) -> io::Result<(PathBuf, File)> {
        let path = self.path.join(name);
        let file = File::create_new(&path)?;
        self.files.push(path.clone());
        Ok((path, file))
    }

    pub fn tool_output(&mut self, name: &str) -> io::Result<PathBuf> {
        let path = self.path.join(name);
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.files.push(path.clone());
                Ok(path)
            }
            Err(error) => Err(error),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Temporärer Dateiname ist belegt.",
            )),
        }
    }

    pub fn close(mut self) -> io::Result<()> {
        self.clean()
    }

    fn clean(&mut self) -> io::Result<()> {
        let mut failure = None;
        for path in self.files.drain(..) {
            if let Err(error) = fs::remove_file(path)
                && error.kind() != io::ErrorKind::NotFound
            {
                failure.get_or_insert(error);
            }
        }
        let path = std::mem::take(&mut self.path);
        if !path.as_os_str().is_empty()
            && let Err(error) = fs::remove_dir(path)
        {
            failure.get_or_insert(error);
        }
        failure.map_or(Ok(()), Err)
    }
}

impl Drop for ExportDir {
    fn drop(&mut self) {
        let _ = self.clean();
    }
}

pub(super) struct Source {
    pub key: SourceKey,
    pub original_path: PathBuf,
    pub media: Arc<MediaInfo>,
    pub time_base: TimeBase,
    pub rate: Option<Rate>,
    pub pts_verified: bool,
    pub verified_end: Option<Stamp>,
    pub preview_end: Option<Stamp>,
}

pub(super) struct Cache {
    dir: WorkDir,
    pub source: Source,
    count: usize,
}

impl Cache {
    pub fn store(
        root: &Path,
        source: Source,
        samples: &[FrameSample],
        cancelled: &AtomicBool,
    ) -> io::Result<Self> {
        let dir = WorkDir::create(root, "summen")?;
        let mut writer = BufWriter::new(File::create_new(dir.path().join("frames.bin"))?);
        for sample in samples {
            check_cancelled(cancelled)?;
            writer.write_all(&sample.pts.pts().to_le_bytes())?;
            // Die Differenz von 320 × 180 Grauwerten passt in u32.
            writer.write_all(&(sample.difference.unwrap_or(0) as u32).to_le_bytes())?;
        }
        writer.flush()?;
        Ok(Self {
            dir,
            source,
            count: samples.len(),
        })
    }

    pub fn load(&self, cancelled: &AtomicBool) -> io::Result<Vec<FrameSample>> {
        let mut reader = BufReader::new(File::open(self.dir.path().join("frames.bin"))?);
        let mut samples = Vec::with_capacity(self.count);
        for index in 0..self.count {
            check_cancelled(cancelled)?;
            let mut pts = [0; 8];
            let mut sum = [0; 4];
            reader.read_exact(&mut pts)?;
            reader.read_exact(&mut sum)?;
            samples.push(FrameSample {
                pts: Stamp::new(i64::from_le_bytes(pts), self.source.time_base),
                difference: (index != 0).then(|| u64::from(u32::from_le_bytes(sum))),
            });
        }
        Ok(samples)
    }
}
