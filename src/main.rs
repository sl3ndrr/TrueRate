//! Startet das native TrueRate-Fenster.
#![forbid(unsafe_code)]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> eframe::Result {
    let font = std::env::var_os("WINDIR").and_then(|windows| {
        let fonts = std::path::PathBuf::from(windows).join("Fonts");
        ["segoeui.ttf", "SegoeUIVariable.ttf"]
            .into_iter()
            .find_map(|file| std::fs::read(fonts.join(file)).ok())
    });
    eframe::run_native(
        "TrueRate",
        eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_inner_size([1360.0, 860.0])
                .with_min_inner_size([480.0, 360.0])
                .with_drag_and_drop(true),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(truerate::ui::TrueRateApp::new(&cc.egui_ctx, font)))),
    )
}
