//! Ausführung eines einzelnen Laufs und Synchronisation von Abbruch und Freigabe.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc::{Sender, SyncSender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    domain::diff::Threshold,
    media::tools::{ToolCapabilities, ToolPaths},
};

use super::{
    AnalysisRequest, Event, ExportRequest, JobRun, Outcome, Progress, Status,
    analyze::{Analyzer, JobResult},
    export::{self, Assessment, Profile},
    workspace::Cache,
};

const RUNNING: u8 = 0;
const CANCELLING: u8 = 1;
const PUBLISHING: u8 = 2;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct Cancellation {
    state: AtomicU8,
    signal: AtomicBool,
}

impl Cancellation {
    pub fn cancel(&self) {
        if self
            .state
            .compare_exchange(RUNNING, CANCELLING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.signal.store(true, Ordering::Release);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.load(Ordering::Acquire) == CANCELLING
    }

    pub fn signal(&self) -> &AtomicBool {
        &self.signal
    }

    pub fn publish(&self) -> bool {
        self.state
            .compare_exchange(RUNNING, PUBLISHING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

pub(super) enum Task {
    Analyze(AnalysisRequest),
    Recompute(JobRun, Threshold),
    Export(ExportRequest, Assessment),
}

impl Task {
    pub fn run(&self) -> JobRun {
        match self {
            Self::Analyze(request) => request.run,
            Self::Recompute(run, _) => *run,
            Self::Export(request, _) => request.run,
        }
    }
}

pub(super) struct Shared {
    pub tools: ToolPaths,
    pub root: PathBuf,
    pub timeout: Duration,
    pub events: Sender<Event>,
    pub progress: SyncSender<Progress>,
    pub last_progress: Mutex<Option<Instant>>,
    pub tested: Mutex<HashMap<Profile, Arc<ToolCapabilities>>>,
}

pub(super) struct Completion {
    pub outcome: Outcome,
    pub cache: Option<Cache>,
}

pub(super) struct Active {
    pub run: JobRun,
    pub decoding: bool,
    pub exporting: bool,
    pub stop: Arc<Cancellation>,
    pub thread: JoinHandle<Completion>,
}

pub(super) fn spawn(
    task: Task,
    cache: Option<Arc<Cache>>,
    shared: Arc<Shared>,
) -> std::io::Result<Active> {
    let run = task.run();
    let decoding = matches!(task, Task::Analyze(_));
    let exporting = matches!(task, Task::Export(..));
    let stop = Arc::new(Cancellation::default());
    let signal = Arc::clone(&stop);
    let thread = thread::Builder::new()
        .name("truerate-job".into())
        .spawn(move || {
            if let Task::Export(request, assessment) = task {
                let outcome = export::run(
                    &request,
                    &assessment,
                    cache.as_deref(),
                    &shared,
                    &signal,
                    |status| {
                        let _ = shared.events.send(Event::Status { run, status });
                    },
                    |frames, encode_permille| {
                        send_progress(
                            &shared,
                            Progress {
                                run,
                                frames,
                                total_frames: None,
                                from_cuda: false,
                                encode_permille,
                            },
                        )
                    },
                );
                return Completion {
                    outcome,
                    cache: None,
                };
            }
            let result = execute(task, cache, &shared, &signal);
            if signal.publish() {
                match result {
                    Ok((ready, cache)) => Completion {
                        outcome: Outcome::Ready(Box::new(ready)),
                        cache,
                    },
                    Err(error) => Completion {
                        outcome: Outcome::Failed(error),
                        cache: None,
                    },
                }
            } else {
                Completion {
                    outcome: Outcome::Cancelled,
                    cache: None,
                }
            }
        })?;
    Ok(Active {
        run,
        decoding,
        exporting,
        stop,
        thread,
    })
}

fn execute(
    task: Task,
    cache: Option<Arc<Cache>>,
    shared: &Shared,
    stop: &Cancellation,
) -> JobResult<(super::ReadyAnalysis, Option<Cache>)> {
    let run = task.run();
    let status = |status| {
        let _ = shared.events.send(Event::Status { run, status });
    };
    let analyzer = Analyzer {
        tools: &shared.tools,
        root: &shared.root,
        timeout: shared.timeout,
        cancelled: &stop.signal,
    };
    match task {
        Task::Analyze(request) => {
            let (ready, cache) =
                analyzer.analyze(request, status, |frames, total_frames, from_cuda| {
                    send_progress(
                        shared,
                        Progress {
                            run,
                            frames,
                            total_frames,
                            from_cuda,
                            encode_permille: None,
                        },
                    );
                })?;
            Ok((ready, Some(cache)))
        }
        Task::Recompute(_, threshold) => {
            status(Status::Recomputing);
            let cache = cache.ok_or("Für diesen Eintrag ist keine Messreihe vorhanden.")?;
            Ok((analyzer.recompute(&cache, threshold)?, None))
        }
        Task::Export(..) => unreachable!("Export wird getrennt ausgeführt"),
    }
}

fn send_progress(shared: &Shared, progress: Progress) {
    let Ok(mut last) = shared.last_progress.try_lock() else {
        return;
    };
    let now = Instant::now();
    if last.is_none_or(|last| now.duration_since(last) >= PROGRESS_INTERVAL) {
        *last = Some(now);
        let _ = shared.progress.try_send(progress);
    }
}
