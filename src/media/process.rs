//! Start, Überwachung und Ausgabe von Medienprozessen.

use std::{
    ffi::OsStr,
    fmt,
    io::{self, Read, Write},
    path::Path,
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread::{self, ScopedJoinHandle},
    time::{Duration, Instant},
};

const STDERR_LIMIT: usize = 64 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Fehler beim Überwachen oder Auswerten eines Prozesses.
#[derive(Debug)]
pub enum ProcessError {
    /// Der Programmpfad ist relativ.
    RelativeProgram,
    /// Unter Windows muss das Programm eine EXE-Datei sein.
    NotExecutable,
    /// Ein Prozess- oder Thread-Aufruf ist fehlgeschlagen.
    Io(io::Error),
    /// Das Lesen einer Pipe oder Schreiben der Ausgabe ist fehlgeschlagen.
    Reader {
        /// Name der betroffenen Pipe.
        stream: &'static str,
        /// Ursache des Fehlers.
        source: io::Error,
    },
    /// Der Prozess wurde abgebrochen.
    Cancelled,
    /// Das Zeitlimit wurde überschritten.
    TimedOut,
    /// Das Programm meldete einen Fehlerstatus.
    Exit {
        /// Vom Betriebssystem gemeldeter Status.
        status: ExitStatus,
        /// Höchstens die letzten 64 KiB der Standardfehlerausgabe.
        stderr: Vec<u8>,
    },
}

impl fmt::Display for ProcessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RelativeProgram => write!(f, "Der Programmpfad muss absolut sein."),
            Self::NotExecutable => {
                write!(f, "Unter Windows muss das Programm eine EXE-Datei sein.")
            }
            Self::Io(source) => write!(f, "Prozessüberwachung fehlgeschlagen: {source}"),
            Self::Reader { stream, source } => write!(f, "Fehler in {stream}: {source}"),
            Self::Cancelled => write!(f, "Der Prozess wurde abgebrochen."),
            Self::TimedOut => write!(f, "Das Zeitlimit des Prozesses wurde überschritten."),
            Self::Exit { status, stderr } => write!(
                f,
                "Das Werkzeug meldet einen Fehler ({status}): {}",
                String::from_utf8_lossy(stderr).trim()
            ),
        }
    }
}

impl std::error::Error for ProcessError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(source) | Self::Reader { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Vollständige Standardausgabe und begrenzte Fehlerausgabe eines erfolgreichen Prozesses.
#[derive(Debug)]
pub struct ProcessOutput {
    /// Standardausgabe als unveränderte Bytes.
    pub stdout: Vec<u8>,
    /// Höchstens die letzten 64 KiB der Standardfehlerausgabe.
    pub stderr: Vec<u8>,
}

/// Führt ein absolutes Programm mit getrennten Argumenten aus und sammelt seine Ausgabe.
/// Unter Windows muss der Pfad auf eine EXE-Datei zeigen.
///
/// Ein gesetztes Abbruchsignal oder ein überschrittenes Zeitlimit beendet das Kind.
/// Start-, Pipe- und Exitfehler werden als `ProcessError` zurückgegeben.
pub fn run(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<ProcessOutput, ProcessError> {
    let (stdout, stderr) = run_to(program, args, timeout, cancelled, Vec::new())?;
    Ok(ProcessOutput { stdout, stderr })
}

/// Schreibt die binäre Standardausgabe während des Laufs in `stdout`.
///
/// Bei Erfolg werden der Writer und höchstens die letzten 64 KiB von stderr
/// zurückgegeben. Der Writer läuft auf einem Reader-Thread und muss ohne
/// unbefristetes Blockieren schreiben und flushen können. Bei Fehlern kann er
/// bereits Teilausgaben geschrieben haben.
pub fn run_to<W: Write + Send + 'static>(
    program: &Path,
    args: &[&OsStr],
    timeout: Duration,
    cancelled: &AtomicBool,
    mut stdout: W,
) -> Result<(W, Vec<u8>), ProcessError> {
    run_reader(program, args, None, timeout, cancelled, |mut pipe| {
        io::copy(&mut pipe, &mut stdout)?;
        stdout.flush()?;
        Ok(stdout)
    })
}

pub(crate) fn run_reader<T: Send>(
    program: &Path,
    args: &[&OsStr],
    working_dir: Option<&Path>,
    timeout: Duration,
    cancelled: &AtomicBool,
    read_stdout: impl FnOnce(ChildStdout) -> io::Result<T> + Send,
) -> Result<(T, Vec<u8>), ProcessError> {
    if !program.is_absolute() {
        return Err(ProcessError::RelativeProgram);
    }
    #[cfg(windows)]
    if !program
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        return Err(ProcessError::NotExecutable);
    }
    let started = Instant::now();
    check_stop(started, timeout, cancelled)?;

    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(working_dir) = working_dir {
        command.current_dir(working_dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }

    let child = command.spawn().map_err(ProcessError::Io)?;
    thread::scope(|scope| {
        let mut child = child;
        let stdout_pipe = child.stdout.take().expect("stdout wurde als Pipe geöffnet");
        let stderr_pipe = child.stderr.take().expect("stderr wurde als Pipe geöffnet");
        let mut supervisor = Supervisor { child };
        let stdout_reader =
            thread::Builder::new().spawn_scoped(scope, move || read_stdout(stdout_pipe));
        let mut stdout_reader = match stdout_reader {
            Ok(reader) => Reader::new("stdout", reader),
            Err(error) => {
                supervisor.reap(true)?;
                return Err(ProcessError::Io(error));
            }
        };
        let stderr_reader =
            thread::Builder::new().spawn_scoped(scope, move || read_stderr(stderr_pipe));
        let mut stderr_reader = match stderr_reader {
            Ok(reader) => Reader::new("stderr", reader),
            Err(error) => {
                let reaped = supervisor.reap(true);
                let _ = stdout_reader.finish();
                reaped?;
                return Err(ProcessError::Io(error));
            }
        };

        let watched = supervisor.watch(
            started,
            timeout,
            cancelled,
            &mut stdout_reader,
            &mut stderr_reader,
        );
        let status = supervisor.reap(watched.is_err());
        let stdout = stdout_reader.finish();
        let stderr = stderr_reader.finish();
        let status = status?;
        watched?;
        let stdout = stdout?;
        let stderr = stderr?;
        if !status.success() {
            return Err(ProcessError::Exit { status, stderr });
        }
        Ok((stdout, stderr))
    })
}

struct Supervisor {
    child: Child,
}

impl Supervisor {
    fn watch<W>(
        &mut self,
        started: Instant,
        timeout: Duration,
        cancelled: &AtomicBool,
        stdout: &mut Reader<'_, W>,
        stderr: &mut Reader<'_, Vec<u8>>,
    ) -> Result<(), ProcessError> {
        loop {
            check_stop(started, timeout, cancelled)?;
            stdout.poll()?;
            stderr.poll()?;
            if self.child.try_wait().map_err(ProcessError::Io)?.is_some() {
                return Ok(());
            }
            thread::sleep(POLL_INTERVAL.min(timeout.saturating_sub(started.elapsed())));
        }
    }

    fn reap(&mut self, terminate: bool) -> Result<ExitStatus, ProcessError> {
        let kill_error = if terminate {
            self.child.kill().err()
        } else {
            None
        };
        // Auch wenn das Kind zeitgleich mit kill regulär endet, muss es abgewartet werden.
        self.child
            .wait()
            .map_err(|error| ProcessError::Io(kill_error.unwrap_or(error)))
    }
}

fn check_stop(
    start: Instant,
    timeout: Duration,
    cancelled: &AtomicBool,
) -> Result<(), ProcessError> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(ProcessError::Cancelled);
    }
    if start.elapsed() >= timeout {
        return Err(ProcessError::TimedOut);
    }
    Ok(())
}

struct Reader<'scope, T> {
    stream: &'static str,
    thread: Option<ScopedJoinHandle<'scope, io::Result<T>>>,
    output: Option<T>,
}

impl<'scope, T> Reader<'scope, T> {
    fn new(stream: &'static str, thread: ScopedJoinHandle<'scope, io::Result<T>>) -> Self {
        Self {
            stream,
            thread: Some(thread),
            output: None,
        }
    }

    fn poll(&mut self) -> Result<(), ProcessError> {
        if self
            .thread
            .as_ref()
            .is_some_and(ScopedJoinHandle::is_finished)
        {
            self.output = Some(self.finish()?);
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<T, ProcessError> {
        if let Some(output) = self.output.take() {
            return Ok(output);
        }
        self.thread
            .take()
            .ok_or_else(|| self.error(io::Error::other("Reader ohne Ausgabe")))?
            .join()
            .map_err(|_| self.error(io::Error::other("Reader-Thread ist fehlgeschlagen")))?
            .map_err(|source| self.error(source))
    }

    fn error(&self, source: io::Error) -> ProcessError {
        ProcessError::Reader {
            stream: self.stream,
            source,
        }
    }
}

fn read_stderr(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut tail = std::collections::VecDeque::with_capacity(STDERR_LIMIT);
    let mut buffer = [0; 8192];
    loop {
        let read = match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let overflow = (tail.len() + read).saturating_sub(STDERR_LIMIT);
        tail.drain(..overflow);
        tail.extend(&buffer[..read]);
    }
    Ok(tail.into())
}
