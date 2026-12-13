use std::{
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{self, TrySendError},
    },
    time::{Duration, Instant},
};

use eframe::egui;

use crate::{
    domain::diff::Threshold,
    jobs::{AnalysisRequest, Event, JobId, Request},
};

use super::{
    TrueRateApp, export,
    queue::{Entry, Pending},
    status::{self, Background, Poll},
};

impl TrueRateApp {
    pub(super) fn tick(&mut self, ctx: &egui::Context) {
        let close = ctx.input(|input| input.viewport().close_requested());
        if close && !self.close_ready {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = true;
            self.stop.store(true, Ordering::Release);
        }
        self.events();
        self.background();
        if self.closing {
            if let Some(jobs) = &self.jobs
                && !self.shutdown_sent
            {
                match jobs.try_send(Request::Shutdown) {
                    Ok(()) => self.shutdown_sent = true,
                    Err(TrySendError::Disconnected(_)) => self.jobs = None,
                    Err(TrySendError::Full(_)) => (),
                }
            }
            if self.jobs.is_none() && self.tool_check.is_none() && !self.close_ready {
                self.close_ready = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else {
            if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
                self.imports(None);
            }
            let paths = ctx.input(|input| {
                input
                    .raw
                    .dropped_files
                    .iter()
                    .map(|file| file.path().to_path_buf())
                    .collect::<Vec<_>>()
            });
            if !paths.is_empty() {
                self.imports(Some(paths));
            }
            self.dispatch();
            self.previews();
        }
        if self.closing
            || self.tool_check.is_some()
            || self.file_picker.is_some()
            || self.drop_import.is_some()
            || self.folder_picker.is_some()
            || self.preview_task.is_some()
            || !self.drop_backlog.is_empty()
            || self.rows.iter().any(|row| {
                row.running.is_some()
                    || row.pending.is_some()
                    || row.edited.is_some()
                        && row.ready.is_some()
                        && !row.debounce_elapsed(Instant::now())
            })
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn events(&mut self) {
        let Some(jobs) = &self.jobs else {
            return;
        };
        for _ in 0..32 {
            let event = match jobs.events().try_recv() {
                Ok(Event::ShutdownComplete) | Err(mpsc::TryRecvError::Disconnected) => {
                    self.jobs = None;
                    self.caps = None;
                    if !self.closing {
                        self.tool_error =
                            Some("Jobsteuerung beendet. Prüfe die Werkzeuge erneut.".into());
                        for row in &mut self.rows {
                            if let Some(run) = row.running {
                                row.event(Event::Finished {
                                    run,
                                    outcome: crate::jobs::Outcome::Failed(
                                        "Jobsteuerung wurde beendet.".into(),
                                    ),
                                });
                            }
                            row.pending = None;
                        }
                    }
                    return;
                }
                Ok(event) => event,
                Err(mpsc::TryRecvError::Empty) => break,
            };
            let id = match &event {
                Event::Status { run, .. }
                | Event::Finished { run, .. }
                | Event::Warning { run, .. }
                | Event::Report { run, .. } => run.id,
                Event::ShutdownComplete => unreachable!(),
            };
            if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
                row.event(event);
            }
        }
        if let Ok(progress) = jobs.progress().try_recv()
            && let Some(row) = self
                .rows
                .iter_mut()
                .find(|row| row.running == Some(progress.run))
            && !(progress.from_cuda && row.status == Some(crate::jobs::Status::RestartingOnCpu))
        {
            row.progress = Some(progress);
        }
    }

    fn background(&mut self) {
        if let Some(task) = &self.tool_check {
            match task.poll() {
                Poll::Pending => (),
                Poll::Done(Ok((jobs, caps))) => {
                    self.tool_check = None;
                    self.jobs = Some(jobs);
                    self.caps = Some(caps);
                }
                result => {
                    self.tool_check = None;
                    self.tool_error = Some(if let Poll::Done(Err(error)) = result {
                        error
                    } else {
                        "Werkzeugprüfung konnte nicht gestartet werden.".into()
                    });
                }
            }
        }
        if let Some((id, task)) = &self.folder_picker {
            match task.poll() {
                Poll::Pending => (),
                result => {
                    let id = *id;
                    self.folder_picker = None;
                    if let Poll::Done(Some(folder)) = result {
                        if let Some(id) = id {
                            if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
                                row.settings.target = Some(folder);
                            }
                        } else {
                            self.tool_folder = Some(folder);
                            self.tools();
                        }
                    }
                }
            }
        }
        if self.drop_import.is_none() && !self.drop_backlog.is_empty() {
            let paths = std::mem::take(&mut self.drop_backlog);
            self.drop_import = Some(status::import(move || paths));
        }
        for task in [&mut self.file_picker, &mut self.drop_import] {
            let result = match task.as_ref().map(Background::poll) {
                Some(Poll::Done(result)) => result,
                Some(Poll::Lost) => vec![Err("Dateiauswahl konnte nicht gestartet werden.".into())],
                _ => continue,
            };
            *task = None;
            for entry in result {
                match entry {
                    Ok(path) if self.seen.insert(path.clone()) => {
                        let id = JobId(self.rows.len() as u64 + 1);
                        self.rows.push(Entry::new(id, path));
                        self.selected = self.selected.or(Some(id));
                    }
                    Ok(path) => self
                        .notices
                        .push(format!("{} · Doppelt, übersprungen", path.display())),
                    Err(error) => self.notices.push(error),
                }
            }
        }
        if let Some((id, task)) = &self.preview_task {
            match task.poll() {
                Poll::Pending => (),
                result => {
                    let id = *id;
                    self.preview_task = None;
                    if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
                        row.preview = match result {
                            Poll::Done(preview) => Some(preview),
                            _ => export::preview_key(row).map(|key| {
                                (key, Err("Vorschau konnte nicht gestartet werden.".into()))
                            }),
                        };
                    }
                }
            }
        }
    }

    fn previews(&mut self) {
        if self.preview_task.is_some() {
            return;
        }
        let selected = self.rows.iter().filter(|row| Some(row.id) == self.selected);
        let others = self.rows.iter().filter(|row| Some(row.id) != self.selected);
        for row in selected.chain(others) {
            if let Some(key) = export::preview_key(row)
                && export::preview(row, key).is_none()
                && let Some((_, ready)) = row.current()
            {
                let ready = Arc::clone(ready);
                self.preview_task = Some((
                    row.id,
                    Background::spawn(move || {
                        (key, ready.preview(key.1).map_err(|error| error.to_string()))
                    }),
                ));
                break;
            }
        }
    }

    fn dispatch(&mut self) {
        let Some(jobs) = &self.jobs else {
            return;
        };
        if self.rows.iter().any(|row| row.running.is_some()) {
            return;
        }
        let now = Instant::now();
        for row in &mut self.rows {
            let run = row.next_run();
            let (request, exporting) = match row.pending.take() {
                Some(Pending::Analyze) => (
                    Request::Analyze(vec![AnalysisRequest {
                        run,
                        input: row.path.clone(),
                        stream: None,
                        profile: row.profile,
                        threshold: Threshold::from_hundredths(row.threshold),
                    }]),
                    false,
                ),
                Some(Pending::Export(request)) => {
                    if row.current().is_none_or(|(run, _)| run != request.analysis) {
                        row.exporting = true;
                        row.problem = Some("Export aus der Warteschlange verworfen. Die Bewertung hat sich geändert.".into());
                        continue;
                    }
                    (Request::Export(request), true)
                }
                None if row.debounce_elapsed(now)
                    && row
                        .ready
                        .as_ref()
                        .is_some_and(|(_, ready)| ready.source.profile == row.profile) =>
                {
                    if row.current().is_some() {
                        row.edited = None;
                        continue;
                    }
                    (
                        Request::Recompute {
                            run,
                            threshold: Threshold::from_hundredths(row.threshold),
                        },
                        false,
                    )
                }
                None => continue,
            };
            match jobs.try_send(request) {
                Ok(()) => {
                    if !exporting {
                        row.edited = None;
                    }
                    row.started(run, exporting);
                }
                Err(TrySendError::Full(request)) => {
                    row.pending = match request {
                        Request::Analyze(_) => Some(Pending::Analyze),
                        Request::Export(request) => Some(Pending::Export(request)),
                        _ => None,
                    };
                }
                Err(TrySendError::Disconnected(_)) => {
                    row.problem = Some(
                        "Jobsteuerung ist nicht erreichbar. Prüfe die Werkzeuge erneut.".into(),
                    );
                    row.edited = None;
                }
            }
            break;
        }
    }

    pub(super) fn cancel(&mut self, id: JobId) {
        if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
            row.edited = None;
            if row.pending.take().is_some() {
                row.problem = None;
                row.cancelled = true;
            } else if let (Some(jobs), Some(run)) = (&self.jobs, row.running)
                && jobs.try_send(Request::Cancel(run)).is_ok()
            {
                row.cancelling = true;
            }
        }
    }
}
