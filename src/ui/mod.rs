//! Native Oberfläche von TrueRate.

use eframe::egui;

/// Zeigt den Leerzustand des Hauptfensters.
pub struct TrueRateApp;

impl eframe::App for TrueRateApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default_margins().show(ui, |ui| {
            ui.centered_and_justified(|ui| ui.label("Kein Video geladen."));
        });
    }
}
