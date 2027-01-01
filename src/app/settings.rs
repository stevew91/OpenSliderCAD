//! Settings, kept beside the program so that a copy on a USB stick takes them
//! along. Nothing goes to the registry or to `%APPDATA%`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const FILE: &str = "OpenSliderCAD.settings.json";
const RECENT: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    pub show_code: bool,
    pub show_console: bool,
    pub show_hidden: bool,
    pub show_grid: bool,
    pub show_edges: bool,
    /// Shows which surfaces a slider moves, and the other way round.
    pub highlight: bool,
    pub orthographic: bool,
    /// Milliseconds between the last change and the new model.
    pub delay: u64,
    pub zoom: f32,
    pub window: Option<[f32; 2]>,
    pub recent: Vec<PathBuf>,
    /// Folders for `use` and `include`.
    pub libraries: Vec<PathBuf>,
    /// An `openscad.exe` for scripts this program cannot do. Off when empty.
    pub openscad: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dark: true,
            show_code: false,
            show_console: false,
            show_hidden: false,
            show_grid: true,
            show_edges: true,
            highlight: true,
            orthographic: false,
            delay: 200,
            zoom: 1.0,
            window: None,
            recent: Vec::new(),
            libraries: Vec::new(),
            openscad: None,
        }
    }
}

impl Settings {
    pub fn file() -> Option<PathBuf> {
        Some(std::env::current_exe().ok()?.parent()?.join(FILE))
    }

    /// Unreadable settings are the same as none.
    pub fn load(file: Option<&Path>) -> Self {
        let mut s: Settings =
            file.and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        s.delay = s.delay.clamp(150, 250);
        s.zoom = if s.zoom.is_finite() { s.zoom.clamp(0.5, 3.0) } else { 1.0 };
        s.window = s.window.filter(|w| w.iter().all(|v| (300.0..20000.0).contains(v)));
        s
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        std::fs::write(file, serde_json::to_string_pretty(self)? + "\n")
    }

    pub fn opened(&mut self, path: &Path) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_damage() {
        let f = std::env::temp_dir().join(format!("osc-settings-{}.json", std::process::id()));
        let mut s = Settings { dark: false, delay: 180, ..Default::default() };
        (0..20).for_each(|i| s.opened(Path::new(&format!("{i}.scad"))));
        s.opened(Path::new("15.scad"));
        assert_eq!((s.recent.len(), s.recent[0].to_str()), (RECENT, Some("15.scad")));
        s.save(&f).unwrap();
        assert_eq!(Settings::load(Some(&f)), s);
        // Unknown and missing fields do no harm, and odd values are bent.
        std::fs::write(&f, r#"{"delay": 9000, "later": 1, "zoom": 99}"#).unwrap();
        assert_eq!((Settings::load(Some(&f)).delay, Settings::load(Some(&f)).zoom), (250, 3.0));
        std::fs::write(&f, "{oops").unwrap();
        assert_eq!(Settings::load(Some(&f)), Settings::default());
        std::fs::remove_file(&f).unwrap();
    }
}
