//! Nicht blockierende Job-API und Eigentümerin der FIFO.

use std::{
    collections::{HashMap, VecDeque},
    io,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError},
    },
    thread,
    time::Duration,
};

use crate::media::tools::ToolPaths;

use super::{
    Event, ExportRequest, JobId, JobRun, Outcome, Progress, Request, Status,
    export::Assessment,
    worker::{self, Active, Shared, Task},
    workspace::Cache,
};

const CONTROL_POLL: Duration = Duration::from_millis(10);

/// Zugang zur Job-FIFO mit separaten Kanälen für Ereignisse und Fortschritt.
/// Die Steuerung besitzt höchstens einen aktiven Jobthread.
pub struct JobQueue {
    requests: SyncSender<Request>,
    events: Receiver<Event>,
    progress: Receiver<Progress>,
}

impl JobQueue {
    /// Startet den Steuerthread. `root` ist der übergeordnete Ordner für eigene
    /// Arbeits- und Cacheverzeichnisse. `timeout` gilt pro Werkzeugaufruf.
    /// Meldet einen Fehler, wenn der Steuerthread nicht gestartet werden kann.
    pub fn start(tools: ToolPaths, root: PathBuf, timeout: Duration) -> io::Result<Self> {
        let (requests, commands) = mpsc::sync_channel(32);
        let (events_out, events) = mpsc::channel();
        let (progress_out, progress) = mpsc::sync_channel(1);
        let shared = Arc::new(Shared {
            tools,
            root,
            timeout,
            events: events_out,
            progress: progress_out,
            last_progress: Mutex::default(),
            tested: Mutex::default(),
        });
        thread::Builder::new()
            .name("truerate-warteschlange".into())
            .spawn(move || {
                Controller::new(shared).run(commands);
            })?;
        Ok(Self {
            requests,
            events,
            progress,
        })
    }

    /// Reiht einen Befehl ohne Wartezeit ein. Bei voller Queue oder nach dem
    /// Abschalten wird der Befehl im Fehler zurückgegeben.
    pub fn try_send(&self, request: Request) -> Result<(), TrySendError<Request>> {
        self.requests.try_send(request)
    }

    /// Liefert den zuverlässigen Status- und Endereigniskanal.
    pub fn events(&self) -> &Receiver<Event> {
        &self.events
    }

    /// Liefert den begrenzten, verlustbehafteten Fortschrittskanal.
    pub fn progress(&self) -> &Receiver<Progress> {
        &self.progress
    }
}

struct Controller {
    shared: Arc<Shared>,
    pending: VecDeque<Task>,
    generations: HashMap<JobId, Generations>,
    cache: HashMap<JobId, Arc<Cache>>,
    active: Option<Active>,
    shutting_down: bool,
}

#[derive(Default)]
struct Generations {
    latest: Option<u64>,
    observed: Option<u64>,
    decode: Option<u64>,
    assessment: Option<u64>,
    ready: Option<Assessment>,
}

impl Controller {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            pending: VecDeque::new(),
            generations: HashMap::new(),
            cache: HashMap::new(),
            active: None,
            shutting_down: false,
        }
    }

    fn run(mut self, commands: Receiver<Request>) {
        while !self.shutting_down {
            self.finish_active();

            // Bereits eingetroffene Steuerbefehle vor dem nächsten Start bearbeiten.
            let mut closed = false;
            for _ in 0..32 {
                match commands.try_recv() {
                    Ok(request) => self.handle(request),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
                if self.shutting_down {
                    break;
                }
            }
            if closed {
                self.handle(Request::Shutdown);
            }
            if self.shutting_down {
                break;
            }

            if self.active.is_none() {
                if let Some(task) = self.pending.pop_front() {
                    self.start(task);
                    continue;
                }
                self.handle(commands.recv().unwrap_or(Request::Shutdown));
            } else {
                match commands.recv_timeout(CONTROL_POLL) {
                    Ok(request) => self.handle(request),
                    Err(RecvTimeoutError::Disconnected) => self.handle(Request::Shutdown),
                    Err(RecvTimeoutError::Timeout) => (),
                }
            }
        }
        drop(commands);
        while self.active.is_some() {
            self.finish_active();
            if self.active.is_some() {
                thread::sleep(CONTROL_POLL);
            }
        }
        self.cache.clear();
        self.send(Event::ShutdownComplete);
    }

    fn handle(&mut self, request: Request) {
        match request {
            Request::Analyze(batch) => {
                for request in batch {
                    self.enqueue(Task::Analyze(request));
                }
            }
            Request::Recompute { run, threshold } => self.enqueue(Task::Recompute(run, threshold)),
            Request::Export(request) => self.enqueue_export(request),
            Request::Cancel(run) => {
                if self.is_latest(run) {
                    self.cancel_pending(|queued| queued.run() == run);
                    self.cancel_active(|active| active.run == run);
                }
            }
            Request::CancelAll | Request::Shutdown => {
                self.cancel_pending(|_| true);
                self.cancel_active(|_| true);
                self.shutting_down = matches!(request, Request::Shutdown);
            }
        }
    }

    fn enqueue(&mut self, task: Task) {
        let run = task.run();
        let generations = self.generations.entry(run.id).or_default();
        if generations
            .observed
            .is_some_and(|seen| run.generation <= seen)
        {
            return;
        }
        generations.observed = Some(run.generation);
        generations.latest = Some(run.generation);
        generations.assessment = Some(run.generation);
        generations.ready = None;
        let decoding = matches!(task, Task::Analyze(_));
        if decoding {
            generations.decode = Some(run.generation);
            self.cache.remove(&run.id);
        }
        // Eine Neubewertung übernimmt die Messreihe eines vorher eingereihten Decodes.
        self.cancel_pending(|queued| {
            queued.run().id == run.id
                && (decoding || matches!(queued, Task::Recompute(..) | Task::Export(..)))
        });
        self.cancel_active(|active| active.run.id == run.id && (decoding || !active.decoding));
        self.waiting(task);
    }

    fn enqueue_export(&mut self, request: ExportRequest) {
        let run = request.run;
        let generations = self.generations.entry(run.id).or_default();
        if generations
            .observed
            .is_some_and(|seen| run.generation <= seen)
        {
            return;
        }
        generations.observed = Some(run.generation);
        let assessment = generations.ready.clone().filter(|_| {
            request.analysis.id == run.id
                && generations.assessment == Some(request.analysis.generation)
        });
        let Some(assessment) = assessment else {
            // Eine abgelehnte Anfrage darf den laufenden Decode oder die Neubewertung
            // weder verdrängen noch deren Generation für einen gezielten Abbruch sperren.
            self.send(Event::Finished {
                run,
                outcome: Outcome::Failed("Export benötigt eine aktuelle abgeschlossene Bewertung mit geprüfter Zeitachse.".into()),
            });
            return;
        };
        generations.latest = Some(run.generation);
        self.cancel_pending(|queued| {
            queued.run().id == run.id && matches!(queued, Task::Export(..))
        });
        self.cancel_active(|active| active.run.id == run.id && active.exporting);
        self.waiting(Task::Export(request, assessment));
    }

    fn waiting(&mut self, task: Task) {
        let run = task.run();
        self.pending.push_back(task);
        self.send(Event::Status {
            run,
            status: Status::Waiting,
        });
    }

    fn cancel_pending(&mut self, mut matches: impl FnMut(&Task) -> bool) {
        let events = &self.shared.events;
        self.pending.retain(|task| {
            let run = task.run();
            if matches(task) {
                let _ = events.send(Event::Finished {
                    run,
                    outcome: Outcome::Cancelled,
                });
                false
            } else {
                true
            }
        });
    }

    fn cancel_active(&self, matches: impl FnOnce(&Active) -> bool) {
        if let Some(active) = &self.active
            && matches(active)
        {
            active.stop.cancel();
        }
    }

    fn start(&mut self, task: Task) {
        let run = task.run();
        match worker::spawn(
            task,
            self.cache.get(&run.id).cloned(),
            Arc::clone(&self.shared),
        ) {
            Ok(active) => self.active = Some(active),
            Err(error) => self.send(Event::Finished {
                run,
                outcome: Outcome::Failed(format!("Jobthread konnte nicht starten: {error}")),
            }),
        }
    }

    fn finish_active(&mut self) {
        if !self
            .active
            .as_ref()
            .is_some_and(|active| active.thread.is_finished())
        {
            return;
        }
        let Active { run, thread, .. } = self.active.take().expect("Aktiver Lauf wurde geprüft");
        let outcome = match thread.join() {
            Ok(completion) => {
                if let Some(cache) = completion.cache
                    && self.generations.get(&run.id).and_then(|seen| seen.decode)
                        == Some(run.generation)
                    && !self.shutting_down
                {
                    self.cache.insert(run.id, Arc::new(cache));
                }
                if let Outcome::Ready(ready) = &completion.outcome
                    && let Some(generations) = self.generations.get_mut(&run.id)
                    && generations.assessment == Some(run.generation)
                {
                    generations.ready = Assessment::from_ready(ready);
                }
                completion.outcome
            }
            Err(_) => Outcome::Failed("Der Jobthread ist fehlgeschlagen.".into()),
        };
        self.send(Event::Finished { run, outcome });
    }

    fn is_latest(&self, run: JobRun) -> bool {
        self.generations.get(&run.id).and_then(|seen| seen.latest) == Some(run.generation)
    }

    fn send(&self, event: Event) {
        let _ = self.shared.events.send(event);
    }
}
