//! File dialogs that start in the right folder (Preferences > General >
//! Default location) and remember the last folder of each kind of file.
//!
//! The dialogs are opened from many places that have no access to the
//! settings, so the folders live in a small process-wide state that
//! [`configure`] fills from the settings and [`last_dirs`] reads back.

use crate::config::{DefaultLocation, Settings};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The purpose of a file dialog; each remembers its own last folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Database,
    Project,
    Sql,
    Import,
    Export,
    /// Import and export of single cells.
    Cell,
    Plot,
    Settings,
}

impl Kind {
    const ALL: [Kind; 8] = [Kind::Database, Kind::Project, Kind::Sql, Kind::Import, Kind::Export, Kind::Cell, Kind::Plot, Kind::Settings];

    fn key(self) -> &'static str {
        match self {
            Kind::Database => "database",
            Kind::Project => "project",
            Kind::Sql => "sql",
            Kind::Import => "import",
            Kind::Export => "export",
            Kind::Cell => "cell",
            Kind::Plot => "plot",
            Kind::Settings => "settings",
        }
    }
}

struct State {
    mode: DefaultLocation,
    fixed: PathBuf,
    last: Vec<(Kind, PathBuf)>,
    /// Extensions (without "*.") of the database file filter.
    db_extensions: Vec<String>,
}

static STATE: Mutex<State> = Mutex::new(State { mode: DefaultLocation::Session, fixed: PathBuf::new(), last: Vec::new(), db_extensions: Vec::new() });

/// Take over the settings (at startup and when the preferences change).
pub fn configure(settings: &Settings) {
    let Ok(mut state) = STATE.lock() else { return };
    state.mode = settings.default_location;
    state.fixed = settings.default_location_path.clone();
    if settings.default_location == DefaultLocation::RememberLast {
        for (key, dir) in &settings.last_dirs {
            if let Some(kind) = Kind::ALL.into_iter().find(|k| k.key() == key) {
                if !state.last.iter().any(|(k, _)| *k == kind) {
                    state.last.push((kind, dir.clone()));
                }
            }
        }
    }
    state.db_extensions = parse_extensions(&settings.db_file_extensions);
}

/// The remembered folders, to be stored in the settings.
pub fn last_dirs() -> Vec<(String, PathBuf)> {
    STATE.lock().map(|s| s.last.iter().map(|(k, p)| (k.key().to_owned(), p.clone())).collect()).unwrap_or_default()
}

/// "*.db *.sqlite" → ["db", "sqlite"]. Only plain extensions are kept.
pub fn parse_extensions(patterns: &str) -> Vec<String> {
    patterns
        .split(|c: char| c.is_whitespace() || c == ';' || c == ',')
        .filter_map(|p| p.trim().strip_prefix("*."))
        .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .map(str::to_owned)
        .collect()
}

/// The folder a dialog of this kind starts in.
fn start_dir(kind: Kind) -> Option<PathBuf> {
    let state = STATE.lock().ok()?;
    let dir = match state.mode {
        DefaultLocation::Fixed => Some(state.fixed.clone()).filter(|p| !p.as_os_str().is_empty()),
        _ => state.last.iter().find(|(k, _)| *k == kind).map(|(_, p)| p.clone()),
    };
    // Without a known folder, start in the home folder.
    dir.filter(|d| d.is_dir()).or_else(|| std::env::var_os("HOME").map(PathBuf::from).filter(|h| h.is_dir()))
}

/// Remember the folder of a chosen file (or the chosen folder).
fn remember(kind: Kind, path: &Path) {
    let dir = if path.is_dir() { Some(path) } else { path.parent() };
    let Some(dir) = dir.filter(|d| d.is_absolute()) else { return };
    if let Ok(mut state) = STATE.lock() {
        state.last.retain(|(k, _)| *k != kind);
        state.last.push((kind, dir.to_path_buf()));
    }
}

/// A file dialog of this kind, starting in its folder.
pub fn new(kind: Kind) -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    match start_dir(kind) {
        Some(dir) => dialog.set_directory(dir),
        None => dialog,
    }
}

/// A dialog for database files: the database file filter of the
/// preferences, project files and all files.
pub fn database() -> rfd::FileDialog {
    let extensions = STATE.lock().map(|s| s.db_extensions.clone()).unwrap_or_default();
    let extensions = if extensions.is_empty() { parse_extensions(crate::config::DEFAULT_DB_EXTENSIONS) } else { extensions };
    new(Kind::Database)
        .add_filter(crate::i18n::tr("SQLite database files"), &extensions)
        .add_filter(crate::i18n::tr("Project files"), &[crate::project::EXTENSION])
        .add_filter(crate::i18n::tr("All files"), &["*"])
}

/// Show an open dialog and remember the folder of the chosen file.
pub fn pick_file(kind: Kind, dialog: rfd::FileDialog) -> Option<PathBuf> {
    let path = dialog.pick_file()?;
    remember(kind, &path);
    Some(path)
}

/// Show an open dialog for several files.
pub fn pick_files(kind: Kind, dialog: rfd::FileDialog) -> Option<Vec<PathBuf>> {
    let paths = dialog.pick_files()?;
    if let Some(first) = paths.first() {
        remember(kind, first);
    }
    Some(paths)
}

/// Show a save dialog and remember the folder of the chosen file.
pub fn save_file(kind: Kind, dialog: rfd::FileDialog) -> Option<PathBuf> {
    let path = dialog.save_file()?;
    remember(kind, &path);
    Some(path)
}

/// Show a folder dialog and remember the chosen folder.
pub fn pick_folder(kind: Kind, dialog: rfd::FileDialog) -> Option<PathBuf> {
    let path = dialog.pick_folder()?;
    remember(kind, &path);
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(parse_extensions("*.db *.sqlite;*.s3db, *.x/y readme *."), ["db", "sqlite", "s3db"]);
    }
}
