//! File dialogs that start in the right folder (Preferences > General >
//! Default location) and remember the last folder of each kind of file.
//!
//! The dialogs are opened from many places that have no access to the
//! settings, so the folders live in a small process-wide state that
//! [`configure`] fills from the settings and [`last_dirs`] reads back.
//!
//! A dialog can stay open for minutes. It runs on a thread of its own, so
//! that the window goes on answering the desktop, which would call the
//! program unresponsive otherwise. What to do with the chosen file is given
//! as a function; [`poll`] calls it at the start of a later frame. Nothing
//! else can be done in the window until then (see `App::file_dialog_window`).

use crate::config::{DefaultLocation, Settings};
use std::path::{Path, PathBuf};
use super::App;
use std::cell::RefCell;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};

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
            if let Some(kind) = Kind::ALL.into_iter().find(|k| k.key() == key) && !state.last.iter().any(|(k, _)| *k == kind) {
                state.last.push((kind, dir.clone()));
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
    dir.filter(|d| d.is_dir()).or_else(|| crate::platform::home_dir().filter(|h| h.is_dir()))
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

/// What to do with the chosen files (`None`: the dialog was cancelled).
type Then = Box<dyn FnOnce(&mut App, Option<Vec<PathBuf>>)>;

/// The dialog that is open.
struct Open {
    kind: Option<Kind>,
    rx: Receiver<Option<Vec<PathBuf>>>,
    then: Then,
}

thread_local! {
    /// Only used by the thread of the window.
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
}

/// Show a dialog (`run`, on a thread of its own) and call `then` with the
/// chosen files in a later frame. There is one dialog at a time.
fn ask(kind: Option<Kind>, run: impl FnOnce() -> Option<Vec<PathBuf>> + Send + 'static, then: impl FnOnce(&mut App, Option<Vec<PathBuf>>) + 'static) {
    if is_open() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    #[cfg(test)]
    let run = tests::instead_of(run);
    std::thread::spawn(move || {
        // Nobody waits any more if the user gave up on the dialog.
        let _ = tx.send(run());
    });
    OPEN.with(|o| *o.borrow_mut() = Some(Open { kind, rx, then: Box::new(then) }));
}

/// A file dialog is open, or its answer was not handled yet.
pub fn is_open() -> bool {
    OPEN.with(|o| o.borrow().is_some())
}

/// Stop waiting for the dialog; what is chosen in it is ignored.
pub fn give_up() {
    OPEN.with(|o| *o.borrow_mut() = None);
}

/// Handle the answer of the dialog once it is there.
pub fn poll(app: &mut App) {
    let answer = OPEN.with(|o| match o.borrow().as_ref()?.rx.try_recv() {
        Ok(files) => Some(files),
        Err(TryRecvError::Empty) => None,
        Err(TryRecvError::Disconnected) => Some(None),
    });
    let Some(files) = answer else { return };
    // Taken out first: `then` may show another dialog.
    let Some(open) = OPEN.with(|o| o.borrow_mut().take()) else { return };
    let files = files.filter(|f| !f.is_empty());
    if let (Some(kind), Some(first)) = (open.kind, files.as_ref().and_then(|f| f.first())) {
        remember(kind, first);
    }
    (open.then)(app, files);
}

fn first(files: Option<Vec<PathBuf>>) -> Option<PathBuf> {
    files.and_then(|f| f.into_iter().next())
}

/// Show an open dialog; `then` gets the chosen file. The folder is
/// remembered. Nothing happens when the dialog is cancelled.
pub fn pick_file(kind: Kind, dialog: rfd::FileDialog, then: impl FnOnce(&mut App, PathBuf) + 'static) {
    pick_file_or_cancel(kind, dialog, |app, path| {
        if let Some(path) = path {
            then(app, path);
        }
    });
}

/// Like [`pick_file`]; `then` is also called when the dialog is cancelled.
pub fn pick_file_or_cancel(kind: Kind, dialog: rfd::FileDialog, then: impl FnOnce(&mut App, Option<PathBuf>) + 'static) {
    ask(Some(kind), move || dialog.pick_file().map(|p| vec![p]), |app, files| then(app, first(files)));
}

/// Show an open dialog for several files.
pub fn pick_files(kind: Kind, dialog: rfd::FileDialog, then: impl FnOnce(&mut App, Vec<PathBuf>) + 'static) {
    ask(Some(kind), move || dialog.pick_files(), |app, files| {
        if let Some(files) = files {
            then(app, files);
        }
    });
}

/// Show a save dialog; `then` gets the chosen file.
pub fn save_file(kind: Kind, dialog: rfd::FileDialog, then: impl FnOnce(&mut App, PathBuf) + 'static) {
    ask(Some(kind), move || dialog.save_file().map(|p| vec![p]), |app, files| {
        if let Some(path) = first(files) {
            then(app, path);
        }
    });
}

/// Show a folder dialog; the folder is remembered for `kind`, if given.
pub fn pick_folder(kind: Option<Kind>, dialog: rfd::FileDialog, then: impl FnOnce(&mut App, PathBuf) + 'static) {
    ask(kind, move || dialog.pick_folder().map(|p| vec![p]), |app, files| {
        if let Some(path) = first(files) {
            then(app, path);
        }
    });
}

#[cfg(test)]
pub mod tests {
    use super::*;

    type Run = Box<dyn FnOnce() -> Option<Vec<PathBuf>> + Send>;

    thread_local! {
        static ANSWER: RefCell<std::collections::VecDeque<Run>> = const { RefCell::new(std::collections::VecDeque::new()) };
    }

    /// Tests show no real dialogs: the next one is replaced by `run`.
    pub fn answer_with(run: impl FnOnce() -> Option<Vec<PathBuf>> + Send + 'static) {
        ANSWER.with(|a| a.borrow_mut().push_back(Box::new(run)));
    }

    pub(super) fn instead_of(_: impl FnOnce() -> Option<Vec<PathBuf>> + Send + 'static) -> Run {
        ANSWER.with(|a| a.borrow_mut().pop_front()).unwrap_or_else(|| Box::new(|| None))
    }

    /// Wait for the answer of the dialog and handle it.
    pub fn finish(app: &mut App) {
        for _ in 0..5_000 {
            if !is_open() {
                return;
            }
            poll(app);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the file dialog was not answered");
    }

    #[test]
    fn extensions() {
        assert_eq!(parse_extensions("*.db *.sqlite;*.s3db, *.x/y readme *."), ["db", "sqlite", "s3db"]);
    }
}
