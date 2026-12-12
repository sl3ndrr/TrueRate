//! Bibliothek für die Fachlogik und Oberfläche von TrueRate.
#![forbid(unsafe_code)]

// Das Startprofil bindet diese Crates für die nachfolgenden Pakete ein.
use {egui_plot as _, rfd as _};

pub mod domain;
pub mod jobs;
pub mod media;
pub mod ui;
