#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod cli;
mod icons;
mod language;
mod theme;
mod tray;
mod views;

use app::UninstallerApp;
use uninstaller_core::SingleInstanceGuard;

fn main() -> eframe::Result {
    // Clean up any `.exe.old` left behind by a completed atomic self-update.
    uninstaller_core::cleanup_previous_update_backup();

    // Support headless CLI automation (`--list`, `--scan`, `--export`, `--json`)
    // without launching the GUI window.
    if let Some(exit_code) = cli::try_run_cli() {
        std::process::exit(exit_code);
    }

    // Enforce single running GUI instance (`Local\ThisUninstallerMutex`).
    let _instance_guard = match SingleInstanceGuard::acquire(r"Local\ThisUninstallerMutex") {
        Ok(guard) if !guard.is_already_running() => Some(guard),
        Ok(_) => return Ok(()),
        Err(_) => None,
    };

    let options = eframe::NativeOptions {
        persistence_path: std::env::var_os("APPDATA").filter(|path| !path.is_empty()).map(|path| {
            std::path::PathBuf::from(path).join("ThisUninstaller").join("data").join("app.ron")
        }),
        viewport: egui::ViewportBuilder::default()
            .with_title("ThisUninstaller")
            .with_decorations(false)
            .with_drag_and_drop(true)
            .with_icon(icons::generate_window_icon())
            .with_inner_size([836.0, 540.0])
            .with_min_inner_size([680.0, 420.0]),
        ..Default::default()
    };

    eframe::run_native(
        "ThisUninstaller",
        options,
        Box::new(|cc| Ok(Box::new(UninstallerApp::new(cc)))),
    )
}
