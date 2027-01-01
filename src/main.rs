//! Opens the window; everything else is in the library.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() -> eframe::Result {
    let file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    open_slider_cad::app::run(file)
}
