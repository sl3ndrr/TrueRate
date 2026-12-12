//! Startet das native TrueRate-Fenster.
#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    eframe::run_native(
        "TrueRate",
        eframe::NativeOptions::default(),
        Box::new(|_| Ok(Box::new(truerate::ui::TrueRateApp))),
    )
}
