//! FIFO-Steuerung und Lebenszyklus für die Analyse bis zum Zustand „Bereit“.

mod analyze;
mod messages;
mod queue;
mod worker;
mod workspace;

pub use messages::{
    AnalysisProfile, AnalysisRequest, Event, JobId, JobRun, Metrics, Outcome, Progress,
    ReadyAnalysis, Request, SourceKey, Status,
};
pub use queue::JobQueue;
