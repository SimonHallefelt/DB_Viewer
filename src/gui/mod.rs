//! Graphical user interface:
//! menu bar, main toolbar, the four main tabs (Database Structure, Browse
//! Data, Edit Pragmas, Execute SQL), dockable panels on the right
//! (Edit Database Cell, SQL Log, DB Schema) and a status bar.

mod browse;
mod dialogs;
mod docks;
mod execute;
mod file_dialog;
mod fonts;
pub mod format;
mod grid;
mod icons;
mod menu_keys;
mod open_with;
pub mod plot;
mod pragmas;
mod print;
mod search;
mod structure;
mod tabs;
mod theme;

use structure::InternalNote;

use crate::i18n::{tr, tr_ctx, tr_noop};
use crate::trf;
use crate::config::Settings;
use crate::db::{Database, ObjectKind, Schema};
use dialogs::Dialog;
use icons::Icon;
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, RichText, ViewportCommand};
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "DB Viewer";

/// Options passed from the command line.
#[derive(Debug, Default, Clone)]
pub struct StartOptions {
    pub database: Option<PathBuf>,
    pub read_only: bool,
    /// SQL files to load into Execute SQL tabs and run, in this order.
    pub sql_files: Vec<PathBuf>,
    /// Table to show in the Browse Data tab, or the table to import CSV
    /// files into.
    pub table: Option<String>,
    /// CSV files to import (each opens the Import CSV dialog).
    pub import_csv: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    Structure,
    Browse,
    Pragmas,
    Execute,
}

impl MainTab {
    pub const ALL: [MainTab; 4] = [MainTab::Structure, MainTab::Browse, MainTab::Pragmas, MainTab::Execute];

    /// Position in [`MainTab::ALL`] (and in `Settings::open_tabs`).
    pub fn index(self) -> usize {
        MainTab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    fn label(self) -> &'static str {
        match self {
            MainTab::Structure => tr("Database Structure"),
            MainTab::Browse => tr("Browse Data"),
            MainTab::Pragmas => tr("Edit Pragmas"),
            MainTab::Execute => tr("Execute SQL"),
        }
    }
}

/// Actions that may have to wait until the user decided what to do with
/// pending changes.
#[derive(Debug, Clone)]
pub enum PendingAction {
    OpenDialog { read_only: bool },
    OpenFile { path: PathBuf, read_only: bool },
    /// A file of the Recent Files list (Ctrl+1 … 9, Ctrl+Shift for read-only).
    OpenRecent { path: PathBuf, read_only: bool },
    OpenProjectDialog,
    NewDatabase,
    NewInMemoryDatabase,
    SaveDatabaseAs,
    CloseDatabase,
    Quit,
}

/// Simple modal confirmations.
#[derive(Debug, Clone)]
pub enum Confirm {
    /// "Do you want to save the changes made to the database file?"
    SaveChanges(PendingAction),
    /// An in-memory database with content is about to be closed.
    SaveInMemory(PendingAction),
    DeleteObject(ObjectKind, String),
    /// Compact Database: the databases and whether each is compacted.
    Compact(Vec<(String, bool)>),
    /// An SQL tab with unsaved changes is about to be closed (tab id).
    CloseSqlTab(u64),
    /// SQL tabs have unsaved changes and the action would lose them.
    SaveSqlTabs(PendingAction),
    /// The SQL file of a tab with changes was changed by another program.
    ReloadSqlFile(u64),
    /// Import > Database from SQL file: into a new database or the open one?
    ImportSql(PathBuf),
    /// The Edit Database Cell dock has unapplied changes of a cell that
    /// was left.
    UnsavedCell,
    /// A statement needs a collation DB Viewer does not know: create it as
    /// a simple text comparison? (name; whether Execute SQL waits for the
    /// answer, otherwise the action is repeated after Yes).
    Collation(String, bool),
    /// Paste: the clipboard does not fit the selected cells (the text;
    /// whether it is bigger than the selection).
    PasteLarger(String, bool),
    /// Execute SQL sets a pragma or vacuums while there are pending
    /// changes: write them first?
    CommitBeforePragma(execute::ExecMode),
    /// Files were dropped on the window while a database is open: open,
    /// attach or import them?
    DroppedFiles(Vec<PathBuf>),
}

/// What a worker thread does with the database.
enum Task {
    Sql(rusqlite::InterruptHandle),
    Search(std::sync::Arc<search::SearchProgress>),
}

/// The result of a worker thread.
enum TaskResult {
    Sql(execute::RunResult),
    Search(search::SearchOutcome),
}

/// How long the window waits for a search before it shows the progress, so
/// that it does not flicker when the next match is near.
const QUICK_SEARCH: std::time::Duration = std::time::Duration::from_millis(200);

/// SQL that is being executed, or a search, on a worker thread. The database
/// is moved to the thread and comes back with the result.
pub struct Running {
    rx: std::sync::mpsc::Receiver<(Database, TaskResult)>,
    task: Task,
    started: std::time::Instant,
    stopping: bool,
    /// Quit once the execution has finished (the window was closed).
    quit_after: bool,
}

pub struct App {
    pub db: Option<Database>,
    /// The notice above read-only data was closed (for this database).
    pub hide_read_only_notice: bool,
    /// Set while SQL or a search runs in the background; `db` is `None` meanwhile.
    pub running: Option<Running>,
    pub schema: Schema,
    pub settings: Settings,
    pub tab: MainTab,
    pub structure: structure::StructureState,
    pub browse: browse::BrowseState,
    pub execute: execute::ExecuteState,
    pub pragmas: pragmas::PragmaState,
    pub docks: docks::DockState,
    pub dialog: Option<Dialog>,
    pub confirm: Option<Confirm>,
    /// (title, text, is_error)
    pub message: Option<(String, String, bool)>,
    /// The user agreed to write pending changes before a pragma or VACUUM
    /// in Execute SQL (used by the next run).
    commit_confirmed: bool,
    pub status: String,
    allow_close: bool,
    last_title: String,
    /// The open project file (File > Open/Save Project).
    pub project_file: Option<PathBuf>,
    /// Help > What's This? (Shift+F1): tooltips appear at once and the next
    /// click only ends the mode.
    pub whats_this: bool,
    /// New Data Browser: all Browse Data tabs. The active one lives in
    /// `browse`; its slot here is `None`.
    pub browsers: Vec<Option<browse::BrowseState>>,
    pub active_browser: usize,
    /// Rename Data Browser: (browser, new title) while it is being edited.
    pub renaming_browser: Option<(usize, String)>,
    /// The last print page, removed when the next one is made.
    print_file: Option<PathBuf>,
    /// The press of that click was swallowed; swallow its release too.
    swallow_release: bool,
    /// The text encoding of the open database (PRAGMA encoding).
    db_encoding: String,
    /// CSV files of the command line still to import, and their table.
    pending_imports: Vec<PathBuf>,
    import_target: Option<String>,
    /// Popup ids of the File, Edit, View, Tools and Help menus (Alt+letter
    /// opens them).
    menu_ids: [Option<egui::Id>; 5],
    /// Modification time of a read-only database file and when it was
    /// last checked (refresh on changed file).
    db_watch: Option<(Option<std::time::SystemTime>, std::time::Instant)>,
}

/// The application icon (images/src/app_icon.svg rendered at 256×256).
const APP_ICON_PNG: &[u8] = include_bytes!("../../images/app_icon.png");

/// The application icon as window icon data; `None` if it cannot be
/// decoded (the window then gets the desktop's default icon).
fn app_icon() -> Option<egui::IconData> {
    let image = image::load_from_memory_with_format(APP_ICON_PNG, image::ImageFormat::Png).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData { rgba: image.into_raw(), width, height })
}

/// Start the GUI. Blocks until the window is closed.
pub fn run(options: StartOptions) -> Result<(), String> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        // Matches the desktop entry db_viewer.desktop (see packaging/).
        .with_app_id("db_viewer")
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([640.0, 400.0])
        .with_drag_and_drop(true);
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let native_options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        APP_NAME,
        native_options,
        Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, options)))),
    )
    .map_err(|e| e.to_string())
}

impl App {
    fn new(ctx: &egui::Context, options: StartOptions) -> Self {
        let settings = Settings::load();
        file_dialog::configure(&settings);
        crate::sql::set_filter_escape(&settings.filter_escape);
        crate::i18n::set_language(settings.effective_language());
        theme::apply(ctx, &settings);
        // Characters the built-in fonts lack (Chinese, Arabic, …) come from
        // installed fonts.
        ctx.add_font_provider(std::sync::Arc::new(fonts::InstalledFallback));
        fonts::start_scan();
        let mut docks = docks::DockState::default();
        docks.ctx = Some(ctx.clone());
        docks.set_no_wrap(!settings.editor_word_wrap);
        let show_format_toolbar = settings.show_format_toolbar;
        let mut app = App {
            db: None,
            schema: Schema::default(),
            settings,
            tab: MainTab::Structure,
            structure: Default::default(),
            browse: Default::default(),
            execute: execute::ExecuteState::new(),
            pragmas: Default::default(),
            docks,
            dialog: None,
            confirm: None,
            message: None,
            commit_confirmed: false,
            status: String::new(),
            allow_close: false,
            last_title: String::new(),
            project_file: None,
            whats_this: false,
            browsers: vec![None],
            active_browser: 0,
            renaming_browser: None,
            print_file: None,
            swallow_release: false,
            hide_read_only_notice: false,
            running: None,
            db_encoding: String::new(),
            db_watch: None,
            pending_imports: Vec::new(),
            import_target: None,
            menu_ids: [None; 5],
        };
        app.browse.show_format_toolbar = show_format_toolbar;
        if let Some(first) = MainTab::ALL.into_iter().find(|t| app.settings.open_tabs[t.index()]) {
            app.tab = first;
        }
        let database = options.database.or_else(|| {
            // Preferences: automatically load the last opened database.
            app.settings.auto_load_last_db.then(|| app.settings.recent_files.first().cloned()).flatten().filter(|p| p.is_file())
        });
        if let Some(path) = database {
            app.open_path(&path, options.read_only);
        }
        if app.db.is_some() {
            if let (Some(table), true) = (&options.table, options.import_csv.is_empty()) {
                // -t/--table with a name that is not in the database.
                if app.schema.find(table).is_some() {
                    app.browse_table(table);
                } else {
                    app.show_error(tr("Browse Data"), trf!("The table '{table}' does not exist.", table));
                }
            }
            app.run_sql_files(&options.sql_files);
        }
        if !options.import_csv.is_empty() {
            // Import into the opened database or into a new in-memory one.
            if app.db.is_none() {
                match Database::open_in_memory() {
                    Ok(db) => app.set_database(db),
                    Err(e) => app.show_error(tr("Import CSV"), e.to_string()),
                }
            }
            app.import_target = options.table.clone();
            app.pending_imports = options.import_csv.clone();
        }
        app
    }

    /// Run SQL files given on the command line: each is loaded into an
    /// Execute SQL tab and executed (one after the other, before the
    /// window is shown).
    fn run_sql_files(&mut self, files: &[PathBuf]) {
        for file in files {
            self.execute.open_file(file, &mut self.message);
            let Some(plan) = self.execute.plan(execute::ExecMode::All) else { continue };
            let Some(mut db) = self.db.take() else { return };
            db.log_sql(crate::db::LogSource::User, &plan.log_header);
            db.arm_undo(tr("Execute SQL"));
            let result = execute::run_plan(&mut db, &plan);
            db.disarm_undo();
            self.db = Some(db);
            self.execute.apply_with_encoding(result, self.settings.prefetch_size, self.browse.default_encoding);
            self.tab = MainTab::Execute;
        }
        if !files.is_empty() {
            self.reload_schema();
            self.browse.reload(self.db.as_ref(), &self.schema, self.settings.prefetch_size);
        }
    }

    /// Open the Import CSV dialog for the next file of the command line.
    fn next_pending_import(&mut self) {
        if self.dialog.is_some() || self.pending_imports.is_empty() || !self.is_writable() {
            return;
        }
        // All files in one dialog.
        let Some(mut dialog) = dialogs::ImportCsv::new_many(std::mem::take(&mut self.pending_imports)) else { return };
        if let Some(table) = &self.import_target {
            dialog.set_table(table);
        }
        self.dialog = Some(Dialog::ImportCsv(dialog));
    }

    // -- Messages ------------------------------------------------------------

    pub fn show_error(&mut self, title: &str, text: impl Into<String>) {
        self.message = Some((title.to_owned(), text.into(), true));
    }

    pub fn show_info(&mut self, title: &str, text: impl Into<String>) {
        self.message = Some((title.to_owned(), text.into(), false));
    }

    // -- Database lifecycle ---------------------------------------------------

    pub fn is_dirty(&self) -> bool {
        self.db.as_ref().is_some_and(Database::is_dirty)
    }

    pub fn is_writable(&self) -> bool {
        self.db.as_ref().is_some_and(|d| !d.is_read_only())
    }

    /// An in-memory database that would be lost when closed.
    fn in_memory_with_content(&self) -> bool {
        self.db.as_ref().is_some_and(Database::is_in_memory) && !self.schema.objects.is_empty()
    }

    /// Run an action, asking first what to do with pending changes.
    pub fn request(&mut self, action: PendingAction) {
        // Unapplied edits in the cell editor are asked about first.
        if matches!(action, PendingAction::Quit) && self.docks.cell.keep_unapplied() {
            return;
        }
        // Quitting or opening another project loses the SQL tabs.
        // Opening a project file (also from Recent Files)
        // replaces the SQL tabs too.
        let is_project = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(crate::project::EXTENSION));
        let loses_tabs = match &action {
            PendingAction::Quit | PendingAction::OpenProjectDialog => true,
            PendingAction::OpenRecent { path, .. } | PendingAction::OpenFile { path, .. } => is_project(path),
            _ => false,
        };
        if loses_tabs && self.execute.needs_saving(self.settings.prompt_sql_tabs_in_new_project) {
            self.confirm = Some(Confirm::SaveSqlTabs(action));
            return;
        }
        self.request_keeping_tabs(action);
    }

    /// [`App::request`] after the SQL tabs were dealt with.
    fn request_keeping_tabs(&mut self, action: PendingAction) {
        let in_memory_with_content = self.in_memory_with_content();
        let leaves_db = !matches!(action, PendingAction::SaveDatabaseAs);
        if in_memory_with_content && leaves_db {
            self.confirm = Some(Confirm::SaveInMemory(action));
        } else if self.is_dirty() {
            self.confirm = Some(Confirm::SaveChanges(action));
        } else {
            self.perform(action);
        }
    }

    fn perform(&mut self, action: PendingAction) {
        match action {
            PendingAction::OpenDialog { read_only } => {
                file_dialog::pick_file(file_dialog::Kind::Database, file_dialog::database(), move |app, path| app.open_path(&path, read_only));
            }
            PendingAction::OpenFile { path, read_only } => self.open_path(&path, read_only),
            PendingAction::OpenRecent { path, read_only } => {
                self.open_path(&path, read_only);
                if self.db.is_some() && self.message.is_none() {
                    let name = path.display();
                    self.status = if read_only { trf!("Opened '{name}' in read-only mode from recent file list", name) } else { trf!("Opened '{name}' from recent file list", name) };
                }
            }
            PendingAction::OpenProjectDialog => {
                file_dialog::pick_file(file_dialog::Kind::Project, project_file_dialog(), |app, path| app.open_project(&path));
            }
            PendingAction::NewDatabase => {
                file_dialog::save_file(file_dialog::Kind::Database, file_dialog::database().set_file_name("database.db"), |app, path| {
                    app.close_database();
                    match Database::create_with_encoding(&path, app.settings.new_db_utf16) {
                        Ok(db) => {
                            app.set_database(db);
                            app.status = trf!("Created new database {path}", path = path.display());
                            // Offer to create the first table right away.
                            app.dialog = Some(Dialog::EditTable(dialogs::TableEditor::new_table()));
                        }
                        Err(e) => app.show_error(tr("Create Database"), trf!("Could not create the database file:\n{e}", e)),
                    }
                });
            }
            PendingAction::NewInMemoryDatabase => {
                self.close_database();
                match Database::open_in_memory() {
                    Ok(db) => {
                        self.set_database(db);
                        self.status = tr("Created a new in-memory database. Use File > Save Database As to keep it.").into();
                        self.dialog = Some(Dialog::EditTable(dialogs::TableEditor::new_table()));
                    }
                    Err(e) => self.show_error(tr("New In-Memory Database"), e.to_string()),
                }
            }
            PendingAction::SaveDatabaseAs => self.save_database_as(None),
            PendingAction::CloseDatabase => self.close_database(),
            PendingAction::Quit => {
                self.allow_close = true;
                if let Some(ctx) = self.docks.ctx.clone() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    pub fn open_path(&mut self, path: &Path, read_only: bool) {
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case(crate::project::EXTENSION)) {
            self.open_project(path);
            return;
        }
        self.close_database();
        match Database::open(path, read_only) {
            Ok(db) => {
                let read_only = db.is_read_only();
                self.set_database(db);
                self.status = if read_only { trf!("Opened {path} (read only)", path = path.display()) } else { trf!("Opened {path}", path = path.display()) };
            }
            Err(e) => self.show_error(tr("Open Database"), e.to_string()),
        }
    }

    fn set_database(&mut self, mut db: Database) {
        if db.path().is_absolute() || db.path().exists() {
            self.settings.add_recent(db.path().to_path_buf());
            self.save_settings();
        }
        let s = &self.settings;
        if let Err(e) = db.apply_open_options(s.foreign_keys_on_open, s.disable_regex, &s.sql_after_open) {
            self.message = Some((tr("SQL run each time a database is opened").into(), e.to_string(), true));
        }
        self.db = Some(db);
        self.reload_schema();
        self.pragmas.load(self.db.as_ref());
        // Show the first table when switching to Browse Data.
        if let Some(first) = self.schema.browsable().next().map(|o| o.qualified_name()) {
            self.browse.set_table(self.db.as_ref(), &self.schema, &first, self.settings.prefetch_size);
        }
    }

    pub fn close_database(&mut self) {
        if let Some(db) = &mut self.db {
            // Pending changes were handled by the caller; make sure nothing
            // is left half-committed.
            let _ = db.revert_changes();
        }
        self.db = None;
        self.project_file = None;
        self.schema = Schema::default();
        self.db_encoding.clear();
        // A new Browse Data state, keeping whether the Format toolbar is shown.
        let format_toolbar = self.browse.show_format_toolbar;
        self.browse = Default::default();
        self.hide_read_only_notice = false;
        self.browse.show_format_toolbar = format_toolbar;
        // Only one data browser is left.
        self.browsers = vec![None];
        self.active_browser = 0;
        self.pragmas = Default::default();
        // Keep the Show Row Counts choice for the next database.
        self.structure = structure::StructureState::keeping_options(&self.structure);
        self.docks.cell.clear();
        self.execute.clear_results();
        // A selection summary or message about the closed database;
        // callers that open another one set a new text.
        self.status.clear();
    }

    // -- Project files ----------------------------------------------------------

    /// Open a project: its database, attached databases, Browse Data
    /// settings, SQL tabs and main tab. Pending changes have been handled
    /// by `request`. No SQL is executed.
    pub fn open_project(&mut self, path: &Path) {
        let mut project = match crate::project::Project::load(path) {
            Ok(p) => p,
            Err(e) => return self.show_error(tr("Open Project"), e),
        };
        if !project.db_path.is_file() {
            // Ask for the database file; without one,
            // the SQL tabs of the project are still opened.
            let dialog = file_dialog::database().set_title(trf!("The database '{path}' of the project was not found. Where is it?", path = project.db_path.display()));
            let project_path = path.to_path_buf();
            file_dialog::pick_file_or_cancel(file_dialog::Kind::Database, dialog, move |app, found| match found {
                Some(found) => {
                    project.db_path = found;
                    app.load_project(&project_path, project);
                }
                None => {
                    app.execute.load_project_tabs(&project.sql_tabs, project.current_sql_tab, &mut app.message);
                    app.tab = MainTab::Execute;
                    app.show_error(
                        tr("Open Project"),
                        trf!("The database '{path}' of the project was not found. Only the SQL tabs of the project were opened.", path = project.db_path.display()),
                    );
                }
            });
            return;
        }
        self.load_project(path, project);
    }

    /// Open the database of a project and restore its settings and tabs.
    fn load_project(&mut self, path: &Path, project: crate::project::Project) {
        self.close_database();
        let db = match Database::open(&project.db_path, project.read_only) {
            Ok(db) => db,
            Err(e) => return self.show_error(tr("Open Project"), trf!("The database of the project could not be opened:\n{e}", e)),
        };
        self.set_database(db);
        let mut problems = Vec::new();
        if let Some(db) = self.db.as_mut() {
            // The pragmas stored with the project are set again.
            for (name, value) in &project.pragmas {
                let Some(def) = crate::db::PRAGMAS.iter().find(|p| p.name == name.as_str()) else { continue };
                if db.read_pragma(def.name).ok() == Some(rusqlite::types::Value::Integer(*value)) {
                    continue;
                }
                if let Err(e) = db.write_pragma(def, &value.to_string()) {
                    problems.push(format!("{}: {e}", tr(def.label)));
                }
            }
            for (schema, file) in &project.attached {
                if let Err(e) = db.attach(file, schema) {
                    problems.push(trf!("Could not attach '{file}' as '{schema}': {e}", file = file.display(), schema, e));
                }
            }
        }
        self.reload_schema();
        // Edit Pragmas shows the values of the project.
        self.pragmas.load(self.db.as_ref());
        self.browse.default_encoding = project.default_encoding;
        self.browse.load_table_settings(&project.tables, &self.schema);
        let table = project.browse_table.as_deref().filter(|t| self.schema.find(t).is_some()).map(str::to_owned);
        if let Some(t) = table.or_else(|| self.schema.browsable().next().map(|o| o.qualified_name())) {
            // Start from a clean grid so the project's settings are used.
            self.browse.table = None;
            self.browse.grid = None;
            self.browse.set_table(self.db.as_ref(), &self.schema, &t, self.settings.prefetch_size);
            if let (Some(settings), Some(grid)) = (project.tables.iter().find(|s| s.qualified_name() == t), &self.browse.grid) {
                self.docks.plot.load_project_settings(&grid.columns, &settings.plot_x, &settings.plot_y);
                if !settings.plot_y.is_empty() {
                    self.docks.plot.load_project_style(settings.plot_style);
                }
            }
        }
        // The other data browsers of the project, then the shown one.
        let shown = project.browsers.iter().position(|t| Some(t) == project.browse_table.as_ref()).unwrap_or(0);
        self.browse.custom_title = project.browser_titles.get(shown).cloned().flatten();
        for (i, t) in project.browsers.iter().enumerate().filter(|(i, _)| *i != shown) {
            if self.schema.find(t).is_none() {
                continue;
            }
            let mut b = browse::BrowseState::default();
            b.custom_title = project.browser_titles.get(i).cloned().flatten();
            b.show_format_toolbar = self.browse.show_format_toolbar;
            b.default_encoding = self.browse.default_encoding;
            b.load_table_settings(&project.tables, &self.schema);
            b.set_table(self.db.as_ref(), &self.schema, t, self.settings.prefetch_size);
            // Keep the order of the project: before or after the shown one.
            if i < shown {
                self.browsers.insert(self.active_browser, Some(b));
                self.active_browser += 1;
            } else {
                self.browsers.push(Some(b));
            }
        }
        self.execute.load_project_tabs(&project.sql_tabs, project.current_sql_tab, &mut self.message);
        self.tab = [MainTab::Structure, MainTab::Browse, MainTab::Pragmas, MainTab::Execute][project.main_tab.min(3)];
        self.project_file = Some(path.to_path_buf());
        self.settings.add_recent(path.to_path_buf());
        self.save_settings();
        self.status = trf!("Opened project {path}", path = path.display());
        if !problems.is_empty() {
            self.show_error(tr("Open Project"), problems.join("\n"));
        }
    }

    /// The current state as a project, if a database file is open.
    pub fn current_project(&self) -> Option<crate::project::Project> {
        let db = self.db.as_ref().filter(|d| !d.is_in_memory())?;
        let (sql_tabs, current_sql_tab) = self.execute.project_tabs();
        Some(crate::project::Project {
            db_path: std::fs::canonicalize(db.path()).unwrap_or_else(|_| db.path().to_path_buf()),
            read_only: db.was_opened_read_only(),
            pragmas: crate::project::PROJECT_PRAGMAS
                .iter()
                .filter_map(|name| match db.read_pragma(name) {
                    Ok(rusqlite::types::Value::Integer(v)) => Some(((*name).to_owned(), v)),
                    _ => None,
                })
                .collect(),
            attached: self.schema.attached.iter().filter(|a| a.name != "temp" && !a.file.is_empty()).map(|a| (a.name.clone(), PathBuf::from(&a.file))).collect(),
            main_tab: match self.tab {
                MainTab::Structure => 0,
                MainTab::Browse => 1,
                MainTab::Pragmas => 2,
                MainTab::Execute => 3,
            },
            browse_table: self.browse.table.clone(),
            browsers: if self.save_browsers() { self.all_browsers().filter_map(|b| b.table.clone()).collect() } else { Vec::new() },
            browser_titles: if self.save_browsers() { self.all_browsers().filter(|b| b.table.is_some()).map(|b| b.custom_title.clone()).collect() } else { Vec::new() },
            default_encoding: self.browse.default_encoding,
            tables: {
                // The settings of every data browser; the shown one wins
                // for a table that several of them show.
                let mut tables = self.browse.table_settings(&self.schema);
                for b in self.browsers.iter().flatten() {
                    for t in b.table_settings(&self.schema) {
                        if !tables.iter().any(|x| x.qualified_name() == t.qualified_name()) {
                            tables.push(t);
                        }
                    }
                }
                tables.sort_by_key(crate::project::TableSettings::qualified_name);
                // The Plot dock belongs to the shown table.
                if let (Some(name), Some(grid)) = (&self.browse.table, &self.browse.grid) && let (Some(t), Some((x, y))) = (tables.iter_mut().find(|t| &t.qualified_name() == name), self.docks.plot.project_settings(&grid.columns)) {
                    t.plot_x = x;
                    t.plot_y = y;
                    t.plot_style = self.docks.plot.project_style();
                }
                tables
            },
            sql_tabs,
            current_sql_tab,
        })
    }

    /// File > Save Project (As…).
    pub fn save_project(&mut self, save_as: bool) {
        self.save_project_then(save_as, |_| {});
    }

    /// Save the project, asking for a file if it has none (or `save_as`).
    /// `then` is called only if the project was saved.
    fn save_project_then(&mut self, save_as: bool, then: impl FnOnce(&mut App) + 'static) {
        let Some(project) = self.current_project() else {
            self.show_error(tr("Save Project"), tr("A project needs a database file. Save the in-memory database with Save Database As first."));
            return;
        };
        if let (Some(path), false) = (self.project_file.clone(), save_as) {
            if self.write_project(&project, path) {
                then(self);
            }
            return;
        }
        let name = project.db_path.file_stem().map(|s| format!("{}.{}", s.to_string_lossy(), crate::project::EXTENSION)).unwrap_or_default();
        file_dialog::save_file(file_dialog::Kind::Project, project_file_dialog().set_file_name(name), move |app, mut path| {
            if path.extension().is_none() {
                path.set_extension(crate::project::EXTENSION);
            }
            if app.write_project(&project, path) {
                then(app);
            }
        });
    }

    /// Write the project file. Returns whether that worked.
    fn write_project(&mut self, project: &crate::project::Project, path: PathBuf) -> bool {
        match project.save(&path) {
            Ok(()) => {
                self.status = trf!("Project saved to {path}", path = path.display());
                self.settings.add_recent(path.clone());
                self.save_settings();
                self.project_file = Some(path);
                self.execute.mark_saved_in_project();
                true
            }
            Err(e) => {
                self.show_error(tr("Save Project"), e);
                false
            }
        }
    }

    /// File > Save All: write the changes to the database, the changed SQL
    /// files and the project.
    fn save_all(&mut self) {
        if self.is_dirty() {
            self.write_changes();
        }
        if let Err(e) = self.execute.save_modified_files() {
            self.show_error(tr("Save All"), e);
            return;
        }
        if self.project_file.is_some() {
            self.save_project(false);
        } else {
            self.status = tr("All changes saved.").into();
        }
    }

    /// File > Save Database As: write a copy and continue with the copy.
    /// Pending changes have been written or reverted by `request` before this
    /// runs. The action `then` follows only if the copy was made.
    fn save_database_as(&mut self, then: Option<PendingAction>) {
        let Some(db) = self.db.as_ref() else { return };
        let name = if db.is_in_memory() { "database.db".to_owned() } else { db.file_name() };
        file_dialog::save_file(file_dialog::Kind::Database, file_dialog::database().set_file_name(name), move |app, path| {
            let Some(db) = app.db.as_mut() else { return };
            match db.save_as(&path) {
                Ok(()) => {
                    // The copy is a new file of the user's: it opens writable,
                    // also when the original was opened read-only.
                    app.open_path(&path, false);
                    app.status = trf!("Database saved as {path}", path = path.display());
                    // Only if the copy could be opened.
                    if let Some(action) = then.filter(|_| app.db.as_ref().is_some_and(|d| !d.is_in_memory())) {
                        app.perform(action);
                    }
                }
                Err(e) => app.show_error(tr("Save Database As"), e.to_string()),
            }
        });
    }

    pub fn write_changes(&mut self) {
        // A row count on another connection holds a read lock that would
        // delay writing; it is stopped and done again afterwards.
        let grids = std::iter::once(&mut self.browse).chain(self.browsers.iter_mut().flatten()).filter_map(|b| b.grid.as_mut());
        grids.for_each(grid::DataGrid::stop_count);
        if let Some(db) = &mut self.db {
            match db.write_changes() {
                Ok(()) => self.status = tr("Changes written to disk.").into(),
                Err(e) => self.show_error(tr("Write Changes"), e.to_string()),
            }
        }
        self.pragmas.load(self.db.as_ref());
    }

    /// Edit > Undo: revert the last change (cell edit, record, table, SQL).
    pub fn undo(&mut self) {
        let Some(db) = &mut self.db else { return };
        match db.undo() {
            Ok(label) => self.status = trf!("Undone: {label}", label),
            Err(e) => self.show_error(tr("Undo"), e.to_string()),
        }
        self.reload_schema();
        self.browse.reload(self.db.as_ref(), &self.schema, self.settings.prefetch_size);
        self.docks.cell.load_from_browse(self.db.as_ref(), &mut self.browse.grid);
    }

    pub fn revert_changes(&mut self) {
        if let Some(db) = &mut self.db {
            match db.revert_changes() {
                Ok(()) => self.status = tr("All changes reverted.").into(),
                Err(e) => self.show_error(tr("Revert Changes"), e.to_string()),
            }
        }
        self.reload_schema();
        self.browse.reload(self.db.as_ref(), &self.schema, self.settings.prefetch_size);
        self.pragmas.load(self.db.as_ref());
    }

    /// Re-read the schema after a structural change.
    pub fn reload_schema(&mut self) {
        self.schema = match &self.db {
            Some(db) => db.schema().unwrap_or_else(|e| {
                self.message = Some((tr("Schema").into(), trf!("Could not read the database schema:\n{e}", e), true));
                Schema::default()
            }),
            None => Schema::default(),
        };
        self.db_encoding = self.db.as_ref().and_then(|db| db.connection().query_row("PRAGMA encoding", [], |r| r.get::<_, String>(0)).ok()).unwrap_or_default();
    }

    /// File > Print (Ctrl+P): the Browse Data table (or the selected cells)
    /// or the SQL of the editor.
    pub fn print(&mut self) {
        let html = match self.tab {
            MainTab::Browse => {
                let (Some(db), Some(grid)) = (self.db.as_ref(), self.browse.grid.as_mut()) else { return };
                let (headers, rows, total) = grid.rows_for_print(db, print::MAX_PRINT_ROWS);
                let note = (rows.len() < total).then(|| trf!("The first {shown} of {total} rows.", shown = rows.len(), total));
                print::table_html(self.browse.table.as_deref().unwrap_or(tr("Data")), &headers, &rows, note.as_deref())
            }
            MainTab::Execute => print::text_html("SQL", self.execute.current_text()),
            MainTab::Structure if self.db.is_some() => structure::structure_html(self),
            _ => {
                self.show_info(tr("Print"), tr("Printing is available in the Database Structure, Browse Data and Execute SQL tabs."));
                return;
            }
        };
        match print::print_html(&html, self.print_file.as_deref()) {
            Ok(path) => {
                self.print_file = Some(path);
                self.status = tr("The page to print was opened in the web browser.").into();
            }
            Err(e) => self.show_error(tr("Print"), e),
        }
    }

    /// New Data Browser: another Browse Data tab, showing the same table.
    /// When read-only and the preference is on, show the data again after
    /// another program changed the database file (checked once a second).
    fn watch_read_only_file(&mut self) {
        let Some(db) = self.db.as_ref().filter(|d| d.is_read_only() && !d.is_in_memory() && self.settings.refresh_read_only_on_change) else {
            self.db_watch = None;
            return;
        };
        let now = std::time::Instant::now();
        if self.db_watch.is_some_and(|(_, t)| now.duration_since(t).as_secs_f32() < 1.0) {
            return;
        }
        let mtime = std::fs::metadata(db.path()).and_then(|m| m.modified()).ok();
        let changed = self.db_watch.is_some_and(|(old, _)| old != mtime);
        self.db_watch = Some((mtime, now));
        if changed {
            // Also when the file was replaced by a new one.
            browse::refresh(self);
            self.status = tr("The database file was changed by another program; the data was refreshed.").into();
        }
        if let Some(ctx) = &self.docks.ctx {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    /// Show a main tab, opening it if it was closed.
    pub fn show_tab(&mut self, tab: MainTab) {
        if !self.settings.open_tabs[tab.index()] {
            self.set_tab_open(tab, true);
        }
        if tab == MainTab::Pragmas && self.tab != MainTab::Pragmas {
            self.pragmas.load(self.db.as_ref());
        }
        self.tab = tab;
    }

    /// Open or close a main tab (View menu, ✖ on the tab). Closing the
    /// shown tab shows the next open one.
    pub fn set_tab_open(&mut self, tab: MainTab, open: bool) {
        self.settings.open_tabs[tab.index()] = open;
        if !open && self.tab == tab && let Some(next) = MainTab::ALL.into_iter().find(|t| self.settings.open_tabs[t.index()]) {
            self.show_tab(next);
        }
        self.save_settings();
    }

    /// View > Window Layout > Reset Window Layout (Ctrl+0): all tabs and
    /// docks shown, docks on the right, the default toolbars.
    pub fn reset_window_layout(&mut self) {
        let defaults = Settings::default();
        self.settings.open_tabs = defaults.open_tabs;
        self.settings.dock_places = defaults.dock_places;
        for id in crate::config::DockId::ALL {
            *self.settings.dock_shown_mut(id) = true;
        }
        self.settings.show_db_toolbar = defaults.show_db_toolbar;
        self.settings.show_extra_db_toolbar = defaults.show_extra_db_toolbar;
        self.settings.show_project_toolbar = defaults.show_project_toolbar;
        self.save_settings();
    }

    /// View > Window Layout > Simplify Window Layout (Alt+Shift+0): close
    /// Edit Pragmas and hide all docks.
    pub fn simplify_window_layout(&mut self) {
        self.set_tab_open(MainTab::Pragmas, false);
        for id in crate::config::DockId::ALL {
            *self.settings.dock_shown_mut(id) = false;
        }
        self.save_settings();
    }

    /// View > Window Layout > Dock Windows at …: move all docks there.
    pub fn move_docks_to(&mut self, place: crate::config::DockPlace) {
        self.settings.dock_places = [place; 4];
        self.save_settings();
    }

    /// Toggle a dock (View menu, Ctrl+E, Ctrl+L, Ctrl+I, Ctrl+D).
    pub fn toggle_dock(&mut self, id: crate::config::DockId) {
        let shown = self.settings.dock_shown_mut(id);
        *shown = !*shown;
        self.save_settings();
    }

    /// The recent files shown in the menu (Max Recent Files).
    fn recent_files(&self) -> Vec<PathBuf> {
        self.settings.recent_files.iter().take(self.settings.max_recent_files).cloned().collect()
    }

    pub fn new_data_browser(&mut self) {
        let mut b = browse::BrowseState::default();
        b.show_format_toolbar = self.browse.show_format_toolbar;
        b.default_encoding = self.browse.default_encoding;
        if let Some(t) = self.browse.table.clone().or_else(|| self.schema.browsable().next().map(|o| o.qualified_name())) {
            b.set_table(self.db.as_ref(), &self.schema, &t, self.settings.prefetch_size);
        }
        let old = std::mem::replace(&mut self.browse, b);
        self.browsers[self.active_browser] = Some(old);
        self.browsers.push(None);
        self.active_browser = self.browsers.len() - 1;
        self.tab = MainTab::Browse;
        self.docks.cell.clear();
    }

    /// Show another Browse Data tab. Its data is read again, because it may
    /// have changed while the tab was in the background.
    pub fn switch_data_browser(&mut self, index: usize) {
        if index == self.active_browser || index >= self.browsers.len() {
            return;
        }
        let Some(next) = self.browsers[index].take() else { return };
        let old = std::mem::replace(&mut self.browse, next);
        self.browsers[self.active_browser] = Some(old);
        self.active_browser = index;
        self.browse.reload(self.db.as_ref(), &self.schema, self.settings.prefetch_size);
        self.docks.cell.load_from_browse(self.db.as_ref(), &mut self.browse.grid);
    }

    /// Close a Browse Data tab (not the last one).
    pub fn close_data_browser(&mut self, index: usize) {
        if self.browsers.len() <= 1 || index >= self.browsers.len() {
            return;
        }
        if index == self.active_browser {
            let next = if index + 1 < self.browsers.len() { index + 1 } else { index - 1 };
            self.switch_data_browser(next);
        }
        self.browsers.remove(index);
        self.renaming_browser = None;
        if self.active_browser > index {
            self.active_browser -= 1;
        }
    }

    /// All data browsers in their order, the shown one included.
    fn all_browsers(&self) -> impl Iterator<Item = &browse::BrowseState> {
        self.browsers.iter().enumerate().filter_map(|(i, b)| if i == self.active_browser { Some(&self.browse) } else { b.as_ref() })
    }

    /// Whether a project lists the data browsers: when there are several,
    /// or one has a title of its own.
    fn save_browsers(&self) -> bool {
        self.browsers.len() > 1 || self.browse.custom_title.is_some()
    }

    /// The titles of the Browse Data tabs: the name given with Rename Data
    /// Browser, or the table.
    pub fn data_browser_titles(&self) -> Vec<String> {
        self.all_browsers()
            .map(|b| match &b.custom_title {
                Some(title) => browse::display_title(title),
                None => b.table.clone().unwrap_or_else(|| tr("(no table)").into()),
            })
            .collect()
    }

    /// The title of a data browser for editing (Rename Data Browser).
    pub fn data_browser_title(&self, index: usize) -> Option<String> {
        self.all_browsers().nth(index).and_then(|b| b.custom_title.as_deref().map(browse::display_title))
    }

    /// Rename Data Browser: an empty title shows the table name again. The
    /// title is stored with "&" written as "&&".
    pub fn rename_data_browser(&mut self, index: usize, title: &str) {
        let title = (!title.trim().is_empty()).then(|| title.replace('&', "&&"));
        if index == self.active_browser {
            self.browse.custom_title = title;
        } else if let Some(Some(b)) = self.browsers.get_mut(index) {
            b.custom_title = title;
        }
    }

    pub fn browse_table(&mut self, name: &str) {
        self.browse.set_table(self.db.as_ref(), &self.schema, name, self.settings.prefetch_size);
        self.tab = MainTab::Browse;
    }

    pub fn save_settings(&mut self) {
        self.settings.last_dirs = file_dialog::last_dirs();
        if let Err(e) = self.settings.save() {
            self.status = trf!("Could not save settings: {e}", e);
        }
    }

    /// Execute SQL of the current editor tab on a worker thread, so the
    /// window stays responsive and the execution can be stopped.
    pub fn execute_sql(&mut self, mode: execute::ExecMode) {
        if self.running.is_some() {
            return;
        }
        if self.db.is_none() {
            self.show_error(tr("Execute SQL"), tr("Please open a database first."));
            return;
        }
        let Some(mut plan) = self.execute.plan(mode) else { return };
        if std::mem::take(&mut self.commit_confirmed) {
            plan.commit_pending = true;
        } else if plan.needs_commit_question(self.is_dirty()) {
            self.confirm = Some(Confirm::CommitBeforePragma(mode));
            self.execute.set_message(plan.tab_id(), "");
            return;
        }
        self.run_plan_in_background(plan);
    }

    /// Run the statements of a plan on the SQL execution thread.
    fn run_plan_in_background(&mut self, plan: execute::RunPlan) {
        if let Some(ctx) = self.docks.ctx.clone() {
            self.update_title(&ctx);
        }
        let Some(mut db) = self.db.take() else { return };
        db.log_sql(crate::db::LogSource::User, &plan.log_header);
        db.arm_undo(tr("Execute SQL"));
        let interrupt = db.connection().get_interrupt_handle();
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.docks.ctx.clone();
        std::thread::spawn(move || {
            // Statements here wait for the user's answer about unknown
            // collations in a message box.
            crate::db::allow_waiting_for_collation_answers();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute::run_plan(&mut db, &plan)));
            let result = outcome.unwrap_or_else(|_| execute::RunResult::failed(plan.tab_id(), tr("Execution aborted: internal error.").into()));
            db.disarm_undo();
            // The receiver is gone only if the application is exiting.
            let _ = tx.send((db, TaskResult::Sql(result)));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        self.running = Some(Running { rx, task: Task::Sql(interrupt), started: std::time::Instant::now(), stopping: false, quit_after: false });
        self.status = tr("Executing SQL…").into();
    }

    /// Search the table of Browse Data on a worker thread. A search that is
    /// done at once is finished here, a longer one by `poll_running`.
    fn start_search(&mut self, job: search::SearchJob) {
        if self.running.is_some() {
            return;
        }
        if let Some(ctx) = self.docks.ctx.clone() {
            self.update_title(&ctx);
        }
        let Some(mut db) = self.db.take() else { return };
        let progress = std::sync::Arc::new(search::SearchProgress::new(db.connection().get_interrupt_handle()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (ctx, shared) = (self.docks.ctx.clone(), progress.clone());
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run(&mut db, &shared)));
            let outcome = outcome.unwrap_or_else(|_| search::SearchOutcome {
                counted: None,
                replacing: job.is_replacing(),
                result: search::SearchResult::Failed(tr("Execution aborted: internal error.").into()),
            });
            db.disarm_undo();
            // The receiver is gone only if the application is exiting.
            let _ = tx.send((db, TaskResult::Search(outcome)));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        let started = std::time::Instant::now();
        let quick = rx.recv_timeout(QUICK_SEARCH);
        self.running = Some(Running { rx, task: Task::Search(progress), started, stopping: false, quit_after: false });
        if let Ok((db, result)) = quick {
            self.finish_running(db, result);
        }
    }

    /// Stop the running SQL or search (SQLite stops at its next opportunity).
    pub fn stop_sql(&mut self) {
        if let Some(r) = &mut self.running {
            match &r.task {
                Task::Sql(interrupt) => interrupt.interrupt(),
                // Too late when Replace All is writing its changes.
                Task::Search(progress) if !progress.stop() => return,
                Task::Search(_) => {}
            }
            r.stopping = true;
            // A statement waiting for the answer about a collation gets No.
            if let Some((name, true)) = crate::db::collation_question() {
                crate::db::answer_collation(&name, false, false);
                self.confirm = None;
            }
        }
    }

    /// Take back the database when the worker thread has finished.
    fn poll_running(&mut self, ctx: &egui::Context) {
        let Some(running) = &self.running else { return };
        match running.rx.try_recv() {
            Ok((db, result)) => self.finish_running(db, result),
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                // Cannot happen: the thread always sends the database back.
                self.running = None;
                self.close_database();
                self.show_error(tr("Execute SQL"), tr("The SQL execution failed unexpectedly and the database was closed. Unsaved changes were lost."));
            }
        }
    }

    /// Take back the database and show the result of the worker thread.
    fn finish_running(&mut self, db: Database, result: TaskResult) {
        let Some(running) = self.running.take() else { return };
        self.db = Some(db);
        match result {
            TaskResult::Sql(result) => {
                let secs = running.started.elapsed().as_secs_f32();
                let modified = result.modified;
                self.execute.apply_with_encoding(result, self.settings.prefetch_size, self.browse.default_encoding);
                if modified {
                    self.reload_schema();
                    self.browse.reload(self.db.as_ref(), &self.schema, self.settings.prefetch_size);
                }
                self.status = if running.stopping { tr("Execution stopped.").into() } else { trf!("Execution finished in {secs} s.", secs = format!("{secs:.1}")) };
            }
            TaskResult::Search(outcome) => browse::finish_search(self, outcome),
        }
        if running.quit_after {
            self.request(PendingAction::Quit);
        }
    }

    /// The dock panels on the right, the left and at the bottom. Returns
    /// the rectangle of the right one (for tests).
    fn dock_panel(&mut self, ui: &mut egui::Ui) -> Option<egui::Rect> {
        use crate::config::DockPlace;
        let mut right = None;
        if !self.settings.docks_at(DockPlace::Bottom).is_empty() {
            egui::Panel::bottom("docks_bottom")
                .resizable(true)
                .default_size(240.0)
                .size_range(120.0..=600.0)
                .show(ui, |ui| docks::show(self, ui, DockPlace::Bottom));
        }
        if !self.settings.docks_at(DockPlace::Top).is_empty() {
            egui::Panel::top("docks_top")
                .resizable(true)
                .default_size(220.0)
                .size_range(100.0..=600.0)
                .show(ui, |ui| docks::show(self, ui, DockPlace::Top));
        }
        if !self.settings.docks_at(DockPlace::Right).is_empty() {
            let resp = egui::Panel::right("docks")
                .resizable(true)
                .default_size(330.0)
                .size_range(200.0..=900.0)
                .show(ui, |ui| docks::show(self, ui, DockPlace::Right));
            right = Some(resp.response.rect);
        }
        if !self.settings.docks_at(DockPlace::Left).is_empty() {
            egui::Panel::left("docks_left")
                .resizable(true)
                .default_size(330.0)
                .size_range(200.0..=900.0)
                .show(ui, |ui| docks::show(self, ui, DockPlace::Left));
        }
        right
    }

    /// A one-line "Executing SQL… [Stop]" bar shown above the Execute SQL tab.
    fn busy_strip(&mut self, ui: &mut egui::Ui) {
        let Some(running) = &self.running else { return };
        let secs = running.started.elapsed().as_secs_f32();
        let stopping = running.stopping;
        let mut stop = false;
        ui.horizontal(|ui| {
            ui.spinner();
            ui.strong(if stopping { tr("Stopping SQL execution…") } else { tr("Executing SQL…") });
            ui.label(format!("{secs:.1} s"));
            stop = ui.add_enabled(!stopping, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::Stop, tr("Stop SQL execution"))).clicked();
        });
        if stop {
            self.stop_sql();
        }
    }

    /// Shown instead of the main tabs during a search that takes longer:
    /// how many cells were searched, and a button to stop.
    fn search_view(&mut self, ui: &mut egui::Ui) {
        use std::sync::atomic::Ordering::Relaxed;
        let Some(Running { task: Task::Search(progress), started, .. }) = &self.running else { return };
        let total = progress.total.load(Relaxed);
        let done = progress.cells.load(Relaxed).min(total);
        let mut stop = false;
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.spinner();
            ui.heading(tr("Searching…"));
            if total > 0 {
                ui.add(egui::ProgressBar::new(done as f32 / total as f32).desired_width(320.0).show_percentage());
                ui.label(trf!("{done} of {total} cells searched", done, total));
            }
            ui.label(format!("{:.1} s", started.elapsed().as_secs_f32()));
            ui.add_space(8.0);
            stop = ui.add_enabled(progress.can_stop(), icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::Stop, tr("Stop searching"))).clicked();
        });
        if stop {
            self.stop_sql();
        }
    }

    /// Shown instead of the main tabs while SQL is executing.
    fn busy_view(&mut self, ui: &mut egui::Ui) {
        let Some(running) = &self.running else { return };
        let secs = running.started.elapsed().as_secs_f32();
        let stopping = running.stopping;
        let mut stop = false;
        ui.vertical_centered(|ui| {
            ui.add_space(60.0);
            ui.spinner();
            ui.heading(if stopping { tr("Stopping SQL execution…") } else { tr("Executing SQL…") });
            ui.label(format!("{secs:.1} s"));
            ui.add_space(8.0);
            stop = ui.add_enabled(!stopping, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::Stop, tr("Stop SQL execution"))).clicked();
            ui.add_space(8.0);
            ui.label(RichText::new(tr("The database cannot be used until the execution has finished or was stopped.")).weak());
        });
        if stop {
            self.stop_sql();
        }
    }

    /// Turn the What's This? mode on or off.
    pub fn set_whats_this(&mut self, ctx: &egui::Context, on: bool) {
        self.whats_this = on;
        ctx.global_style_mut(|s| s.interaction.tooltip_delay = if on { 0.0 } else { 0.5 });
    }

    /// Help > Check for Updates: DB Viewer makes no network connections by
    /// itself, so it shows its version and opens the releases page.
    fn check_for_updates(&mut self) {
        let url = format!("{REPOSITORY_URL}/releases");
        let text = trf!(
            "This is DB Viewer {version} (SQLite {sqlite}).\n\nDB Viewer does not connect to the internet by itself. The releases page, which lists the newest version, is opened in the web browser:\n{url}",
            version = env!("CARGO_PKG_VERSION"),
            sqlite = Database::sqlite_version(),
            url,
        );
        match open_url(&url) {
            Ok(()) => self.show_info(tr("Check for Updates"), text),
            Err(e) => self.show_error(tr("Check for Updates"), e),
        }
    }

    /// File > Attach Database…: choose a file, then a schema name.
    fn attach_database(&mut self) {
        if self.is_dirty() {
            self.show_error(tr("Attach Database"), tr("Please write or revert the pending changes first: SQLite cannot attach a database inside a transaction."));
            return;
        }
        file_dialog::pick_file(file_dialog::Kind::Database, file_dialog::database().set_title(tr("Choose a database file to attach")), |app, path| {
            app.dialog = Some(Dialog::AttachDatabase(dialogs::AttachDatabase::new(path)));
        });
    }

    /// Detach an attached database (schema tree context menu).
    pub fn detach_database(&mut self, name: &str) {
        let Some(db) = self.db.as_mut() else { return };
        match db.detach(name) {
            Ok(()) => {
                self.status = trf!("Database '{name}' detached.", name);
                self.reload_schema();
            }
            Err(e) => self.show_error(tr("Detach Database"), e.to_string()),
        }
    }

    /// Drop an object; `name` is its qualified name (see
    /// `SchemaObject::qualified_name`).
    pub fn drop_object(&mut self, kind: ObjectKind, name: &str) {
        let (schema, plain) = match self.schema.find(name) {
            Some(o) => (o.schema.clone(), o.name.clone()),
            None => ("main".to_owned(), name.to_owned()),
        };
        let Some(db) = self.db.as_mut() else { return };
        db.arm_undo(delete_title(kind));
        match db.drop_object(kind, &schema, &plain) {
            Ok(()) => {
                self.status = trf!("{kind} '{name}' deleted.", kind = tr(kind.label()), name);
                self.reload_schema();
                self.browse.reload(self.db.as_ref(), &self.schema, self.settings.prefetch_size);
            }
            Err(e) => self.show_error(tr("Delete"), e.to_string()),
        }
    }

    // -- Frame parts ------------------------------------------------------------

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let sc = |m: Modifiers, k: Key| KeyboardShortcut::new(m, k);
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        let pressed = |s: KeyboardShortcut| ctx.input_mut(|i| i.consume_shortcut(&s));
        if matches!(self.tab, MainTab::Browse | MainTab::Execute | MainTab::Structure) && pressed(sc(Modifiers::COMMAND, Key::P)) {
            self.print();
        }
        // Alt+letter opens a menu.
        for (i, (label, index)) in menu_mnemonics().iter().enumerate() {
            if let (Some(key), Some(id)) = (mnemonic_key(label, *index), self.menu_ids[i]) && pressed(sc(Modifiers::ALT, key)) {
                egui::Popup::open_id(ctx, id);
            }
        }
        if pressed(sc(Modifiers::SHIFT, Key::F1)) {
            let on = !self.whats_this;
            self.set_whats_this(ctx, on);
        }

        if pressed(sc(ctrl_shift, Key::O)) {
            self.request(PendingAction::OpenDialog { read_only: true });
        } else if pressed(sc(Modifiers::COMMAND, Key::O)) {
            self.request(PendingAction::OpenDialog { read_only: false });
        }
        if pressed(sc(Modifiers::COMMAND, Key::N)) {
            self.request(PendingAction::NewDatabase);
        }
        // Ctrl+Shift+S must be checked first: Ctrl+S also matches it.
        if pressed(sc(ctrl_shift, Key::S)) {
            if self.db.is_some() {
                self.save_all();
            }
        } else if pressed(sc(Modifiers::COMMAND, Key::S)) && self.is_dirty() {
            self.write_changes();
        }
        // Ctrl+Z undoes database changes unless a text field has the focus
        // (text fields have their own undo).
        let text_focused = ctx.memory(|m| m.focused().is_some());
        if !text_focused && self.db.as_ref().is_some_and(|d| d.undo_label().is_some()) && pressed(sc(Modifiers::COMMAND, Key::Z)) {
            self.undo();
        }
        if (pressed(sc(ctrl_shift, Key::W)) || pressed(sc(ctrl_shift, Key::F4))) && self.project_file.is_some() {
            self.request(PendingAction::CloseDatabase);
        }
        if (pressed(sc(Modifiers::COMMAND, Key::F4)) || pressed(sc(Modifiers::ALT | Modifiers::SHIFT, Key::W))) && self.db.is_some() {
            self.request(PendingAction::CloseDatabase);
        }
        if pressed(sc(Modifiers::COMMAND, Key::Q)) {
            self.request(PendingAction::Quit);
        }
        for (key, tab) in [(Key::Num1, MainTab::Structure), (Key::Num2, MainTab::Browse), (Key::Num3, MainTab::Pragmas), (Key::Num4, MainTab::Execute)] {
            if pressed(sc(Modifiers::ALT, key)) {
                self.show_tab(tab);
            }
        }
        // Recent files: Ctrl+1 … Ctrl+9, read-only with Ctrl+Shift (when
        // enabled in the preferences).
        let digits = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
        for (i, key) in digits.into_iter().enumerate() {
            let read_only = self.settings.recent_read_only_shortcuts && pressed(sc(ctrl_shift, key));
            if (read_only || pressed(sc(Modifiers::COMMAND, key))) && let Some(path) = self.recent_files().get(i).cloned() {
                self.request(PendingAction::OpenRecent { path, read_only });
            }
        }
        if pressed(sc(Modifiers::NONE, Key::F1)) && let Err(e) = open_url(HELP_LINKS[0].1) {
            self.show_error(tr("Open Link"), e);
        }
        if pressed(sc(Modifiers::COMMAND, Key::Num0)) {
            self.reset_window_layout();
        }
        if pressed(sc(Modifiers::ALT | Modifiers::SHIFT, Key::Num0)) {
            self.simplify_window_layout();
        }
        for (key, id) in [(Key::E, crate::config::DockId::EditCell), (Key::L, crate::config::DockId::SqlLog), (Key::I, crate::config::DockId::Schema), (Key::D, crate::config::DockId::Plot)] {
            if pressed(sc(Modifiers::COMMAND, key)) {
                self.toggle_dock(id);
            }
        }
        match self.tab {
            MainTab::Execute => {
                if pressed(sc(Modifiers::SHIFT, Key::F5)) {
                    self.execute_sql(execute::ExecMode::CurrentStatement);
                } else if pressed(sc(Modifiers::NONE, Key::F5)) || pressed(sc(Modifiers::COMMAND, Key::Enter)) || pressed(sc(Modifiers::COMMAND, Key::R)) {
                    self.execute_sql(execute::ExecMode::All);
                }
                // Ctrl+Shift+T must be checked first: Ctrl+T also matches it.
                if pressed(sc(ctrl_shift, Key::T)) {
                    execute::open_files_dialog();
                } else if pressed(sc(Modifiers::COMMAND, Key::T)) {
                    self.execute.new_tab();
                }
                if pressed(sc(Modifiers::COMMAND, Key::Slash)) {
                    self.execute.toggle_comment_current();
                }
                if pressed(sc(Modifiers::COMMAND, Key::W)) {
                    let current = self.execute.current_index();
                    execute::request_close_tab(self, current);
                }
                if pressed(sc(ctrl_shift, Key::Tab)) || pressed(sc(Modifiers::COMMAND, Key::PageUp)) {
                    self.execute.step_tab(false);
                } else if pressed(sc(Modifiers::COMMAND, Key::Tab)) || pressed(sc(Modifiers::COMMAND, Key::PageDown)) {
                    self.execute.step_tab(true);
                }
                if self.execute.find.open || self.execute.find.dialog {
                    if pressed(sc(Modifiers::SHIFT, Key::F3)) {
                        self.execute.find_again(true);
                    } else if pressed(sc(Modifiers::NONE, Key::F3)) {
                        self.execute.find_again(false);
                    }
                }
                if pressed(sc(Modifiers::COMMAND, Key::F)) {
                    self.execute.open_find(false);
                }
                if pressed(sc(Modifiers::COMMAND, Key::H)) {
                    self.execute.open_find(true);
                }

            }
            MainTab::Structure if pressed(sc(Modifiers::NONE, Key::F5)) && self.db.is_some() => {
                self.reload_schema();
            }
            MainTab::Browse => {
                if pressed(sc(Modifiers::NONE, Key::F5)) || pressed(sc(Modifiers::COMMAND, Key::R)) || pressed(sc(Modifiers::COMMAND, Key::Enter)) {
                    browse::refresh(self);
                }
                if self.browse.find.open {
                    if pressed(sc(Modifiers::SHIFT, Key::F3)) {
                        browse::find_next(self, false);
                    } else if pressed(sc(Modifiers::NONE, Key::F3)) {
                        browse::find_next(self, true);
                    }
                }
                if !text_focused {
                    if pressed(sc(Modifiers::COMMAND, Key::PageUp)) {
                        browse::step_table(self, false);
                    } else if pressed(sc(Modifiers::COMMAND, Key::PageDown)) {
                        browse::step_table(self, true);
                    }
                }
                if !text_focused && pressed(sc(Modifiers::COMMAND, Key::B)) {
                    browse::toggle_bold_underline(self, true);
                }
                if !text_focused && pressed(sc(Modifiers::COMMAND, Key::U)) {
                    browse::toggle_bold_underline(self, false);
                }
                // Ctrl+Shift+F must be checked first: Ctrl+F also matches it.
                if pressed(sc(ctrl_shift, Key::F)) {
                    browse::open_find_column(self);
                } else if pressed(sc(Modifiers::COMMAND, Key::F)) {
                    browse::open_find(self, false);
                }
                if pressed(sc(Modifiers::COMMAND, Key::H)) {
                    browse::open_find(self, true);
                }
            }
            _ => {}
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        self.drop_files(dropped);
    }

    /// Zoom In and Zoom Out: change the size of everything in the window, in
    /// steps of 10 %, and remember it.
    fn zoom_by(&mut self, ctx: &egui::Context, step: f32) {
        let zoom = ((self.settings.zoom + step) * 10.0).round() / 10.0;
        self.settings.zoom = zoom.clamp(*crate::config::ZOOM_RANGE.start(), *crate::config::ZOOM_RANGE.end());
        theme::apply(ctx, &self.settings);
        self.save_settings();
    }

    /// Ctrl++ and Ctrl+-, also while a message or dialog is open (it may be
    /// hard to read). The Preferences dialog has its own zoom slider.
    fn zoom_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        if matches!(self.dialog, Some(Dialog::Preferences(_))) {
            return;
        }
        let pressed = |key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, key)));
        if pressed(Key::Plus) || pressed(Key::Equals) {
            self.zoom_by(ctx, 0.1);
        } else if pressed(Key::Minus) {
            self.zoom_by(ctx, -0.1);
        }
    }

    /// Files dropped on the window.
    fn drop_files(&mut self, dropped: Vec<PathBuf>) {
        let Some(path) = dropped.first().cloned() else { return };
        let is_sql = |p: &PathBuf| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sql"));
        // SQL files are opened in Execute SQL tabs.
        if dropped.iter().all(is_sql) {
            for p in &dropped {
                self.execute.open_file(p, &mut self.message);
            }
            self.tab = MainTab::Execute;
            return;
        }
        // Without an open database the file is opened (a CSV
        // file is imported); otherwise the user chooses what to do.
        if self.db.is_some() {
            self.confirm = Some(Confirm::DroppedFiles(dropped));
            return;
        }
        let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "csv" | "tsv" | "txt" | "dsv" | "dat" => self.import_csv_files(dropped),
            _ => self.request(PendingAction::OpenFile { path, read_only: false }),
        }
    }

    /// Import CSV files (one, or several in one dialog).
    fn import_csv_files(&mut self, mut paths: Vec<PathBuf>) {
        paths.retain(|p| p.is_file());
        if let Some(d) = dialogs::ImportCsv::new_many(paths) {
            self.dialog = Some(Dialog::ImportCsv(d));
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let has_db = self.db.is_some();
        let writable = self.is_writable();
        let dirty = self.is_dirty();
        let mnemonics = menu_mnemonics();
        egui::MenuBar::new().ui(ui, |ui| {
            let menu_0 = ui.menu_button(menu_label(&mnemonics, 0), |ui| {
                let m = menu_keys::MenuKeys::new(ui);
                if m.hit(&ui.add(egui::Button::image_and_text(icons::image(ui.ctx(), Icon::NewDatabase), m.text(tr("New Database…"))).shortcut_text("Ctrl+N"))) {
                    self.request(PendingAction::NewDatabase);
                }
                if m.hit(&ui.button(m.text(tr("New In-Memory Database")))) {
                    self.request(PendingAction::NewInMemoryDatabase);
                }
                if m.hit(&ui.add(egui::Button::image_and_text(icons::image(ui.ctx(), Icon::OpenDatabase), m.text(tr("Open Database…"))).shortcut_text("Ctrl+O"))) {
                    self.request(PendingAction::OpenDialog { read_only: false });
                }
                if m.hit(&ui.add(egui::Button::image_and_text(icons::image(ui.ctx(), Icon::OpenDatabase), m.text(tr("Open Database Read Only…"))).shortcut_text("Ctrl+Shift+O"))) {
                    self.request(PendingAction::OpenDialog { read_only: true });
                }
                if m.hit(&ui.add_enabled(has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::AttachDatabase), m.text(tr("Attach Database…")))).on_hover_text(tr("Open another database file in addition, under a schema name"))) {
                    ui.close();
                    self.attach_database();
                }
                let attached: Vec<String> = self.schema.schema_names().into_iter().skip(1).filter(|n| n != "temp").collect();
                ui.add_enabled_ui(!attached.is_empty(), |ui| {
                    m.submenu(ui, tr("Detach Database"), |ui| {
                        let m = menu_keys::MenuKeys::new(ui);
                        for name in &attached {
                            if m.hit(&ui.button(m.text(name)).on_hover_text(tr("Detach this database (DETACH DATABASE)"))) {
                                self.detach_database(name);
                            }
                        }
                    });
                });
                m.submenu(ui, tr("Recent Files"), |ui| {
                    let m = menu_keys::MenuKeys::new(ui);
                    let recent = self.recent_files();
                    if recent.is_empty() {
                        ui.label(RichText::new(tr("No recent files")).weak());
                    }
                    for (i, path) in recent.iter().enumerate() {
                        let mut button = egui::Button::new(m.text(format!("{} {}", i + 1, path.display())));
                        if i < 9 {
                            button = button.shortcut_text(format!("Ctrl+{}", i + 1));
                        }
                        let mut resp = ui.add(button);
                        if self.settings.recent_read_only_shortcuts && i < 9 {
                            resp = resp.on_hover_text(trf!("Ctrl+Shift+{n}: open read-only", n = i + 1));
                        }
                        if m.hit(&resp) {
                            self.request(PendingAction::OpenRecent { path: path.clone(), read_only: false });
                        }
                    }
                    ui.separator();
                    let resp = ui.checkbox(&mut self.settings.auto_load_last_db, m.text(tr("Open the most recent database when DB Viewer starts")));
                    if m.toggled(&resp, &mut self.settings.auto_load_last_db) {
                        self.save_settings();
                    }
                    if m.hit(&ui.add_enabled(!recent.is_empty(), egui::Button::new(m.text(tr("Clear List"))))) {
                        self.settings.recent_files.clear();
                        self.save_settings();
                    }
                });
                if m.hit(&ui.add_enabled(has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::SaveDatabaseAs), m.text(tr("Save Database As…")))).on_hover_text(tr("Write a copy of the database to a new file and continue with it"))) {
                    self.request(PendingAction::SaveDatabaseAs);
                }
                if m.hit(&ui.add_enabled(has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::CloseDatabase), m.text(tr("Close Database"))).shortcut_text("Ctrl+F4"))) {
                    self.request(PendingAction::CloseDatabase);
                }
                ui.separator();
                if m.hit(&ui.add_enabled(dirty, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::WriteChanges), m.text(tr("Write Changes"))).shortcut_text("Ctrl+S"))) {
                    self.write_changes();
                }
                if m.hit(&ui.add_enabled(dirty, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::RevertChanges), m.text(tr("Revert Changes"))))) {
                    self.revert_changes();
                }
                let undo_label = self.db.as_ref().and_then(|d| d.undo_label()).map(|l| trf!("Undo {l}", l));
                if m.hit(&ui.add_enabled(undo_label.is_some(), egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Undo), m.text(undo_label.as_deref().unwrap_or(tr("Undo")))).shortcut_text("Ctrl+Z"))) {
                    self.undo();
                }
                ui.separator();
                m.submenu(ui, tr("Import"), |ui| {
                    let m = menu_keys::MenuKeys::new(ui);
                    if m.hit(&ui.add_enabled(writable || !has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Import), m.text(tr("Database from SQL file…"))))) {
                        self.import_sql_file();
                    }
                    if m.hit(&ui.add_enabled(writable, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Import), m.text(tr("Table from CSV file…"))))) {
                        // Several files are imported one after the other,
                        // each into its own table.
                        file_dialog::pick_files(
                            file_dialog::Kind::Import,
                            file_dialog::new(file_dialog::Kind::Import).add_filter(tr("Text files"), &["csv", "tsv", "txt"]).add_filter(tr("All files"), &["*"]),
                            |app, paths| {
                                app.import_target = None;
                                app.pending_imports = paths;
                            },
                        );
                    }
                    if m.hit(&ui.add_enabled(writable, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Import), m.text(tr("Table from CSV data in Clipboard…"))))) {
                        self.dialog = Some(Dialog::ImportCsv(dialogs::ImportCsv::from_clipboard()));
                    }
                });
                m.submenu(ui, tr("Export"), |ui| {
                    let m = menu_keys::MenuKeys::new(ui);
                    if m.hit(&ui.add_enabled(has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Export), m.text(tr("Database to SQL file…"))))) {
                        self.dialog = Some(Dialog::Export(dialogs::Export::new(dialogs::ExportKind::Sql, &self.schema, None)));
                    }
                    if m.hit(&ui.add_enabled(has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Export), m.text(tr("Table(s) as CSV file…"))))) {
                        self.dialog = Some(Dialog::Export(dialogs::Export::new(dialogs::ExportKind::Csv, &self.schema, None)));
                    }
                    if m.hit(&ui.add_enabled(has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Export), m.text(tr("Table(s) to JSON…"))))) {
                        self.dialog = Some(Dialog::Export(dialogs::Export::new(dialogs::ExportKind::Json, &self.schema, None)));
                    }
                });
                ui.separator();
                if m.hit(&ui.add(egui::Button::image_and_text(icons::image(ui.ctx(), Icon::OpenProject), m.text(tr("Open Project…")))).on_hover_text(tr("Open a project file (.sqbpro): database, settings and SQL tabs"))) {
                    self.request(PendingAction::OpenProjectDialog);
                }
                let has_file = self.db.as_ref().is_some_and(|d| !d.is_in_memory());
                if m.hit(&ui.add_enabled(has_file, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::SaveProject), m.text(tr("Save Project")))).on_hover_text(tr("Save the database file name, Browse Data settings and SQL tabs as a project"))) {
                    self.save_project(false);
                }
                if m.hit(&ui.add_enabled(has_file, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::SaveProject), m.text(tr("Save Project As…"))))) {
                    self.save_project(true);
                }
                if m.hit(&ui.add_enabled(self.project_file.is_some(), egui::Button::new(m.text(tr("Close Project"))).shortcut_text("Ctrl+Shift+W")).on_hover_text(tr("Close the project and its database"))) {
                    self.request(PendingAction::CloseDatabase);
                }
                ui.separator();
                if m.hit(&ui.add_enabled(has_db, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::SaveAll), m.text(tr("Save All"))).shortcut_text("Ctrl+Shift+S")).on_hover_text(tr("Write changes, save changed SQL files and the project"))) {
                    self.save_all();
                }
                ui.separator();
                if m.hit(&ui.add(egui::Button::new(m.text(tr("Exit"))).shortcut_text("Ctrl+Q"))) {
                    self.request(PendingAction::Quit);
                }
            });
            self.menu_ids[0] = Some(menu_0.response.id.with("popup"));
            let menu_1 = ui.menu_button(menu_label(&mnemonics, 1), |ui| {
                let m = menu_keys::MenuKeys::new(ui);
                if m.hit(&ui.add_enabled(writable, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::CreateTable), m.text(tr("Create Table…"))))) {
                    self.dialog = Some(Dialog::EditTable(dialogs::TableEditor::new_table()));
                }
                // The table shown in Browse Data, or the one selected in
                // Database Structure.
                let browsed = self.browse.table.clone().filter(|t| self.tab == MainTab::Browse && self.schema.table(t).is_some());
                let selected_table = browsed.or_else(|| self.structure.selected_table(&self.schema));
                let modifiable = selected_table.as_deref().is_none_or(|t| structure::can_modify(&self.schema, t));
                let deletable = selected_table.as_deref().is_none_or(|t| structure::can_delete(&self.schema, t));
                if m.hit(&ui.add_enabled(writable && selected_table.is_some() && modifiable, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::ModifyTable), m.text(tr("Modify Table…")))).internal_note_unless(modifiable)) && let Some(t) = selected_table.clone() {
                    structure::modify_object(self, ObjectKind::Table, &t);
                }
                if m.hit(&ui.add_enabled(writable && selected_table.is_some() && deletable, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Delete), m.text(tr("Delete Table…")))).internal_note_unless(deletable)) && let Some(t) = selected_table.clone() {
                    self.confirm = Some(Confirm::DeleteObject(ObjectKind::Table, t));
                }
                ui.separator();
                if m.hit(&ui.add_enabled(writable, egui::Button::image_and_text(icons::image(ui.ctx(), Icon::CreateIndex), m.text(tr("Create Index…"))))) {
                    self.dialog = Some(Dialog::CreateIndex(dialogs::IndexEditor::new(&self.schema, selected_table.as_deref())));
                }
                ui.separator();
                if m.hit(&ui.add(egui::Button::image_and_text(icons::image(ui.ctx(), Icon::Preferences), m.text(tr("Preferences…"))))) {
                    self.dialog = Some(Dialog::Preferences(Box::new(dialogs::PreferencesDialog::new(&self.settings))));
                }
            });
            self.menu_ids[1] = Some(menu_1.response.id.with("popup"));
            let menu_2 = ui.menu_button(menu_label(&mnemonics, 2), |ui| {
                let m = menu_keys::MenuKeys::new(ui);
                let mut changed = false;
                for (id, key) in [
                    (crate::config::DockId::EditCell, "Ctrl+E"),
                    (crate::config::DockId::SqlLog, "Ctrl+L"),
                    (crate::config::DockId::Plot, "Ctrl+D"),
                    (crate::config::DockId::Schema, "Ctrl+I"),
                ] {
                    let shown = self.settings.dock_shown(id);
                    let label = if shown { format!("✔ {}", id.label()) } else { format!("    {}", id.label()) };
                    if m.hit(&ui.add(egui::Button::new(m.text(label)).shortcut_text(key))) {
                        self.toggle_dock(id);
                    }
                }
                ui.separator();
                for tab in MainTab::ALL {
                    let mut open = self.settings.open_tabs[tab.index()];
                    if m.toggled(&ui.checkbox(&mut open, m.text(tab.label())), &mut open) {
                        self.set_tab_open(tab, open);
                        if open {
                            self.show_tab(tab);
                        }
                    }
                }
                ui.separator();
                m.submenu(ui, tr("Window Layout"), |ui| {
                    let m = menu_keys::MenuKeys::new(ui);
                    if m.hit(&ui.add(egui::Button::new(m.text(tr("Reset Window Layout"))).shortcut_text("Ctrl+0"))) {
                        self.reset_window_layout();
                    }
                    if m.hit(&ui.add(egui::Button::new(m.text(tr("Simplify Window Layout"))).shortcut_text("Alt+Shift+0")).on_hover_text(tr("Close Edit Pragmas and hide all docks"))) {
                        self.simplify_window_layout();
                    }
                    if m.hit(&ui.button(m.text(tr("Docks at the Bottom")))) {
                        self.move_docks_to(crate::config::DockPlace::Bottom);
                    }
                    if m.hit(&ui.button(m.text(tr("Docks on the Left")))) {
                        self.move_docks_to(crate::config::DockPlace::Left);
                    }
                    if m.hit(&ui.button(m.text(tr("Docks at the Top")))) {
                        self.move_docks_to(crate::config::DockPlace::Top);
                    }
                    if m.hit(&ui.button(m.text(tr("Docks on the Right")))) {
                        self.move_docks_to(crate::config::DockPlace::Right);
                    }
                });
                m.submenu(ui, tr("Dock Positions"), |ui| {
                    let m = menu_keys::MenuKeys::new(ui);
                    for id in crate::config::DockId::ALL {
                        m.submenu(ui, id.label(), |ui| {
                            let m = menu_keys::MenuKeys::new(ui);
                            for place in crate::config::DockPlace::ALL {
                                if m.hit(&ui.radio(self.settings.dock_places[id.index()] == place, m.text(place.label()))) {
                                    self.settings.dock_places[id.index()] = place;
                                    *self.settings.dock_shown_mut(id) = true;
                                    changed = true;
                                }
                            }
                        });
                    }
                    ui.separator();
                    if m.hit(&ui.button(m.text(tr("Reset Dock Positions"))).on_hover_text(tr("All docks on the right, as at the start"))) {
                        self.settings.dock_places = [crate::config::DockPlace::Right; 4];
                        changed = true;
                    }
                });
                if m.hit(&ui.add_enabled(self.db.is_some(), egui::Button::new(m.text(tr("New Data Browser")))).on_hover_text(tr("Open another Browse Data tab"))) {
                    self.new_data_browser();
                }
                m.submenu(ui, tr("Toolbars"), |ui| {
                    let m = menu_keys::MenuKeys::new(ui);
                    changed |= m.toggled(&ui.checkbox(&mut self.settings.show_db_toolbar, m.text(tr("DB Toolbar"))), &mut self.settings.show_db_toolbar);
                    changed |= m.toggled(&ui.checkbox(&mut self.settings.show_extra_db_toolbar, m.text(tr("Extra DB Toolbar"))), &mut self.settings.show_extra_db_toolbar);
                    changed |= m.toggled(&ui.checkbox(&mut self.settings.show_project_toolbar, m.text(tr("Project Toolbar"))), &mut self.settings.show_project_toolbar);
                    let resp = ui.checkbox(&mut self.browse.show_format_toolbar, m.text(tr("Format Toolbar"))).on_hover_text(tr("The Format toolbar of the Browse Data tab"));
                    m.toggled(&resp, &mut self.browse.show_format_toolbar);
                });
                ui.separator();
                for choice in [crate::config::ThemeChoice::FollowDesktop, crate::config::ThemeChoice::Light, crate::config::ThemeChoice::Dark] {
                    if m.hit(&ui.radio(self.settings.theme == choice, m.text(choice.label()))) {
                        self.settings.theme = choice;
                        changed = true;
                    }
                }
                ui.separator();
                if m.hit(&ui.add(egui::Button::new(m.text(tr("Zoom In"))).shortcut_text("Ctrl++"))) {
                    self.zoom_by(ui.ctx(), 0.1);
                }
                if m.hit(&ui.add(egui::Button::new(m.text(tr("Zoom Out"))).shortcut_text("Ctrl+-"))) {
                    self.zoom_by(ui.ctx(), -0.1);
                }
                if m.hit(&ui.button(m.text(tr("Reset Zoom")))) {
                    self.settings.zoom = 1.0;
                    changed = true;
                }
                if changed {
                    theme::apply(ui.ctx(), &self.settings);
                    self.save_settings();
                }
            });
            self.menu_ids[2] = Some(menu_2.response.id.with("popup"));
            let menu_3 = ui.menu_button(menu_label(&mnemonics, 3), |ui| {
                let m = menu_keys::MenuKeys::new(ui);
                if m.hit(&ui.add_enabled(writable, egui::Button::new(m.text(tr("Compact Database…"))))) {
                    self.confirm = Some(Confirm::Compact(self.schema.schema_names().into_iter().filter(|n| n != "temp").map(|n| (n.clone(), n == "main")).collect()));
                }
                ui.separator();
                for (label, sql) in [
                    (tr_noop("Integrity Check"), "PRAGMA integrity_check;"),
                    (tr_noop("Quick Integrity Check"), "PRAGMA quick_check;"),
                    (tr_noop("Foreign-Key Check"), "PRAGMA foreign_key_check;"),
                    (tr_noop("Optimize"), "PRAGMA optimize;"),
                ] {
                    if m.hit(&ui.add_enabled(has_db, egui::Button::new(m.text(tr(label))))) {
                        // Run the check in a new Execute SQL tab.
                        self.execute.new_tab_with(tr(label), sql);
                        self.tab = MainTab::Execute;
                        self.execute_sql(execute::ExecMode::All);
                    }
                }
                ui.separator();
                let resp = ui.checkbox(&mut self.structure.show_row_counts, m.text(tr("Show Row Counts"))).on_hover_text(tr("Show the number of rows of each table and view in the schema tree"));
                if m.toggled(&resp, &mut self.structure.show_row_counts) {
                    self.structure.row_counts.clear();
                }
            });
            self.menu_ids[3] = Some(menu_3.response.id.with("popup"));
            let menu_4 = ui.menu_button(menu_label(&mnemonics, 4), |ui| {
                let m = menu_keys::MenuKeys::new(ui);
                // The order: What's This?, the web pages, reports, About.
                if m.hit(&ui.add(egui::Button::new(m.text(tr("What's This?"))).shortcut_text("Shift+F1")).on_hover_text(tr("Show what the buttons and fields do when the mouse is over them"))) {
                    self.set_whats_this(ui.ctx(), true);
                }
                ui.separator();
                for (i, (label, url)) in HELP_LINKS.iter().enumerate() {
                    let text = m.text(tr(label));
                    let button = if i == 0 { egui::Button::new(text).shortcut_text("F1") } else { egui::Button::new(text) };
                    if m.hit(&ui.add(button).on_hover_text(*url)) && let Err(e) = open_url(url) {
                        self.show_error(tr("Open Link"), e);
                    }
                }
                ui.separator();
                if m.hit(&ui.button(m.text(tr("Bug Report…"))).on_hover_text(tr("Report a problem on the project page (opens the web browser)"))) && let Err(e) = open_url(&issue_url("bug")) {
                    self.show_error(tr("Bug Report"), e);
                }
                if m.hit(&ui.button(m.text(tr("Feature Request…"))).on_hover_text(tr("Suggest a feature on the project page (opens the web browser)"))) && let Err(e) = open_url(&issue_url("enhancement")) {
                    self.show_error(tr("Feature Request"), e);
                }
                ui.separator();
                if m.hit(&ui.button(m.text(tr("About…")))) {
                    self.dialog = Some(Dialog::About);
                }
                if m.hit(&ui.button(m.text(tr("Check for Updates…")))) {
                    self.check_for_updates();
                }
            });
            self.menu_ids[4] = Some(menu_4.response.id.with("popup"));
        });
    }

    /// The toolbars on one row: DB Toolbar (New, Open, Write
    /// Changes, Revert Changes, Undo), Extra DB Toolbar (Attach Database,
    /// Close Database) and Project Toolbar, with the sun/moon button at
    /// the right end. The row wraps when the window is narrow.
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let dirty = self.is_dirty();
        let has_db = self.db.is_some();
        let has_file = self.db.as_ref().is_some_and(|d| !d.is_in_memory());
        ui.horizontal_wrapped(|ui| {
            if self.settings.show_db_toolbar {
                if ui.add(icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::NewDatabase, tr("New Database"))).on_hover_text(tr("Create a new database file (Ctrl+N)")).clicked() {
                    self.request(PendingAction::NewDatabase);
                }
                if ui.add(icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::OpenDatabase, tr("Open Database"))).on_hover_text(tr("Open an existing database file (Ctrl+O)")).clicked() {
                    self.request(PendingAction::OpenDialog { read_only: false });
                }
                ui.menu_button("⏷", |ui| {
                    if ui.button(tr("Open Database Read Only…")).clicked() {
                        self.request(PendingAction::OpenDialog { read_only: true });
                    }
                });
                ui.separator();
                if ui.add_enabled(dirty, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::WriteChanges, tr("Write Changes"))).on_hover_text(tr("Write changes to the database file (Ctrl+S)")).clicked() {
                    self.write_changes();
                }
                if ui.add_enabled(dirty, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::RevertChanges, tr("Revert Changes"))).on_hover_text(tr("Revert the database to the last saved state")).clicked() {
                    self.revert_changes();
                }
                let undo_label = self.db.as_ref().and_then(|d| d.undo_label()).map(str::to_owned);
                let undo_tip = match &undo_label {
                    Some(l) => trf!("Undo the last change: {l} (Ctrl+Z)", l),
                    None => tr("Nothing to undo").to_owned(),
                };
                if ui.add_enabled(undo_label.is_some(), icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::Undo, tr("Undo"))).on_hover_text(undo_tip).clicked() {
                    self.undo();
                }
                ui.separator();
            }
            if self.settings.show_extra_db_toolbar {
                if ui.add_enabled(has_db, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::AttachDatabase, tr("Attach Database"))).on_hover_text(tr("Open another database file under a schema name")).clicked() {
                    self.attach_database();
                }
                if ui.add_enabled(has_db, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::CloseDatabase, tr("Close Database"))).on_hover_text(tr("Close the database file (Ctrl+F4)")).clicked() {
                    self.request(PendingAction::CloseDatabase);
                }
                ui.separator();
            }
            if self.settings.show_project_toolbar {
                if ui.add(icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::OpenProject, tr("Open Project"))).on_hover_text(tr("Open a project file (.sqbpro)")).clicked() {
                    self.request(PendingAction::OpenProjectDialog);
                }
                if ui.add_enabled(has_file, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::SaveProject, tr("Save Project"))).on_hover_text(tr("Save the project")).clicked() {
                    self.save_project(false);
                }
                if ui.add_enabled(has_db, icons::button(ui.ctx(), crate::config::ToolbarArea::Main, Icon::SaveAll, tr("Save All"))).on_hover_text(tr("Write changes, save changed SQL files and the project")).clicked() {
                    self.save_all();
                }
            }
            // Sun/moon button: switch between the light and the dark style.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let dark = ui.visuals().dark_mode;
                let (icon, tip) = if dark { (Icon::Sun, tr("Switch to the light style")) } else { (Icon::Moon, tr("Switch to the dark style")) };
                if ui.add(icons::icon_button(ui.ctx(), icon)).on_hover_text(tip).clicked() {
                    self.settings.theme = if dark { crate::config::ThemeChoice::Light } else { crate::config::ThemeChoice::Dark };
                    theme::apply(ui.ctx(), &self.settings);
                    self.save_settings();
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(&self.status);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.db_encoding.is_empty() {
                    ui.label(&self.db_encoding).on_hover_text(tr("The text encoding of the database"));
                    ui.separator();
                }
                if let Some(running) = &self.running {
                    let what = if matches!(running.task, Task::Search(_)) { tr("Searching…") } else { tr("SQL is being executed") };
                    ui.label(RichText::new(tr("Busy")).strong()).on_hover_text(what);
                    ui.separator();
                }
                ui.label(format!("SQLite {}", Database::sqlite_version()));
                if let Some(db) = &self.db {
                    if db.is_read_only() {
                        ui.separator();
                        ui.label(RichText::new(tr("Read only")).strong());
                    }
                    if db.is_dirty() {
                        ui.separator();
                        ui.label(RichText::new(tr("Unsaved changes")).color(egui::Color32::from_rgb(0xd0, 0x80, 0x00)));
                    }
                }
            });
        });
    }

    fn import_sql_file(&mut self) {
        let dialog = file_dialog::new(file_dialog::Kind::Sql).add_filter(tr("SQL files"), &["sql"]).add_filter(tr("Text files"), &["txt"]).add_filter(tr("All files"), &["*"]);
        file_dialog::pick_file(file_dialog::Kind::Sql, dialog.set_title(tr("File to import")), |app, path| {
            if app.db.is_some() {
                // Ask whether to create a new database for the data.
                app.confirm = Some(Confirm::ImportSql(path));
            } else {
                app.import_sql_into_new_database(&path);
            }
        });
    }

    /// Create a new database file (asking for a name that does not exist
    /// yet) and import the SQL file into it.
    fn import_sql_into_new_database(&mut self, sql: &Path) {
        Self::ask_for_import_database(sql.to_path_buf(), tr("Name of the file to write").to_owned());
    }

    fn ask_for_import_database(sql: PathBuf, title: String) {
        let suggested = sql.file_stem().map(|s| format!("{}.db", s.to_string_lossy())).unwrap_or_else(|| "database.db".into());
        let dialog = file_dialog::database().set_title(&title).set_file_name(&suggested);
        file_dialog::save_file(file_dialog::Kind::Database, dialog, move |app, path| {
            if path.exists() {
                // Ask again until a name that does not exist is chosen. The
                // message is shown as the title of the next file dialog.
                return Self::ask_for_import_database(sql, trf!("File {file} already exists. Please choose a different name.", file = path.display()));
            }
            app.close_database();
            match Database::create_with_encoding(&path, app.settings.new_db_utf16) {
                Ok(db) => {
                    app.set_database(db);
                    app.run_sql_import(&sql);
                }
                Err(e) => app.show_error(tr("Create Database"), trf!("Could not create the database file:\n{e}", e)),
            }
        });
    }

    /// Load an SQL file into a new Execute SQL tab and execute it.
    fn run_sql_import(&mut self, sql: &Path) {
        self.tab = MainTab::Execute;
        if execute::ExecuteState::too_large_for_editor(sql) {
            // Executed from the file, piece by piece.
            let plan = self.execute.plan_file(sql);
            self.run_plan_in_background(plan);
            return;
        }
        self.execute.open_file(sql, &mut self.message);
        self.execute_sql(execute::ExecMode::All);
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        // While SQL runs the database is on the worker thread: keep the
        // title it had (`last_title` is set before the run starts).
        let title = match &self.db {
            None if self.running.is_some() => self.last_title.clone(),
            Some(db) => format!(
                "{APP_NAME} - {}{}{}",
                if db.is_in_memory() { tr("In-Memory Database").to_owned() } else { db.path().display().to_string() },
                if db.is_read_only() { tr(" [read only]") } else { "" },
                if db.is_dirty() { " *" } else { "" }
            ),
            None => APP_NAME.to_owned(),
        };
        if title != self.last_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }

    /// While a file dialog is open: the rest of the window is dimmed and
    /// cannot be used, so that the answer still fits what was asked for.
    fn file_dialog_window(&mut self, ctx: &egui::Context) {
        if !file_dialog::is_open() {
            return;
        }
        // Look for the answer again soon.
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        egui::Modal::new(egui::Id::unique("file_dialog_modal")).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Choose a file or folder in the dialog that was opened."));
            });
            ui.add_space(6.0);
            if ui.button(tr("Cancel")).clicked() {
                file_dialog::give_up();
            }
        });
    }

    fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(confirm) = self.confirm.clone() else { return };
        let modal = egui::Modal::new(egui::Id::unique("confirm_modal")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            match &confirm {
                Confirm::SaveChanges(action) => {
                    ui.heading(APP_NAME);
                    ui.label(tr("Do you want to save the changes made to the database file?"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Save")).clicked() {
                            self.confirm = None;
                            self.write_changes();
                            if !self.is_dirty() {
                                self.perform(action.clone());
                            }
                        }
                        if ui.button(tr("Discard")).clicked() {
                            self.confirm = None;
                            self.revert_changes();
                            self.perform(action.clone());
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::SaveInMemory(action) => {
                    ui.heading(APP_NAME);
                    ui.label(tr("The in-memory database will be lost. Do you want to save it to a file first?"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Save As…")).clicked() {
                            self.confirm = None;
                            if let Some(db) = &mut self.db {
                                // Save As needs the changes written (in memory).
                                let _ = db.write_changes();
                            }
                            self.save_database_as(Some(action.clone()));
                        }
                        if ui.button(tr("Discard")).clicked() {
                            self.confirm = None;
                            self.revert_changes();
                            self.perform(action.clone());
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::DeleteObject(kind, name) => {
                    ui.heading(delete_title(*kind));
                    ui.label(trf!("Are you sure you want to delete the {kind} '{name}'?\nAll data associated with it will be lost.", kind = tr(kind.label()).to_lowercase(), name));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Yes")).clicked() {
                            self.confirm = None;
                            self.drop_object(*kind, name);
                        }
                        if ui.button(tr("No")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::CloseSqlTab(id) => {
                    let Some(index) = self.execute.tab_index(*id) else {
                        self.confirm = None;
                        return;
                    };
                    let (title, file, _) = self.execute.tab_info(index).unwrap_or(("", None, false));
                    let has_file = file.is_some();
                    let text = match (file, &self.project_file) {
                        (Some(f), _) => trf!("Do you want to save the changes made to the SQL file {file}?", file = f.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
                        (None, Some(p)) => trf!("Do you want to save the changes made to this SQL tab in the project file '{file}'?", file = p.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()),
                        (None, None) => tr("This SQL tab has changes. Save them in a new project file?").into(),
                    };
                    ui.heading(title);
                    ui.label(text);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Save")).clicked() {
                            self.confirm = None;
                            let id = *id;
                            if has_file {
                                match self.execute.save_tab(index) {
                                    Ok(()) => self.execute.close_tab(index),
                                    Err(e) => self.show_error(tr("Save SQL File"), e),
                                }
                            } else {
                                self.save_project_then(false, move |app| {
                                    if let Some(index) = app.execute.tab_index(id) {
                                        app.execute.close_tab(index);
                                    }
                                });
                            }
                        }
                        if ui.button(tr("Discard")).clicked() {
                            self.confirm = None;
                            self.execute.close_tab(index);
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::SaveSqlTabs(action) => {
                    ui.heading(APP_NAME);
                    ui.label(tr("Some SQL tabs have unsaved changes. Do you want to save them? SQL files are saved to their files, the other tabs in the project file."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Save")).clicked() {
                            self.confirm = None;
                            let action = action.clone();
                            if let Err(e) = self.execute.save_modified_files() {
                                self.show_error(tr("Save SQL File"), e);
                            } else if self.execute.needs_saving(self.settings.prompt_sql_tabs_in_new_project) {
                                self.save_project_then(false, |app| app.request_keeping_tabs(action));
                            } else {
                                self.request_keeping_tabs(action);
                            }
                        }
                        if ui.button(tr("Discard")).clicked() {
                            self.confirm = None;
                            self.request_keeping_tabs(action.clone());
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::ReloadSqlFile(id) => {
                    let file = self.execute.tab_index(*id).and_then(|i| self.execute.tab_info(i)).and_then(|(_, f, _)| f.map(|f| f.display().to_string())).unwrap_or_default();
                    ui.heading(APP_NAME);
                    ui.label(trf!("The file \"{file}\" was modified by another program. Do you want to reload it?", file));
                    ui.label(RichText::new(tr("Reloading discards your changes.")).strong());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Yes")).clicked() {
                            self.confirm = None;
                            self.execute.reload_file(*id);
                        }
                        if ui.button(tr("No")).clicked() {
                            self.confirm = None;
                            self.execute.ignore_file_change(*id);
                        }
                        if ui.button(tr("Yes to All")).on_hover_text(tr("Reload the file on any external change without asking")).clicked() {
                            self.confirm = None;
                            self.execute.set_follow(*id, true);
                            self.execute.reload_file(*id);
                        }
                        if ui.button(tr("No to All")).on_hover_text(tr("Ignore any external change of the file without asking")).clicked() {
                            self.confirm = None;
                            self.execute.set_follow(*id, false);
                            self.execute.ignore_file_change(*id);
                        }
                    });
                    ui.label(RichText::new(tr("Asking resumes once the file is changed and saved.")).weak().small());
                }
                Confirm::DroppedFiles(paths) => {
                    let paths = paths.clone();
                    ui.heading(APP_NAME);
                    ui.label(tr("Select the action to apply to the dropped file(s).\nNote: only 'Import' will process more than one file."));
                    ui.add_space(8.0);
                    let writable = self.is_writable();
                    ui.vertical(|ui| {
                        if ui.button(tr("Open a Database or Project")).clicked() {
                            self.confirm = None;
                            self.request(PendingAction::OpenFile { path: paths[0].clone(), read_only: false });
                        }
                        if ui.button(tr("Attach Database…")).clicked() {
                            self.confirm = None;
                            if self.is_dirty() {
                                self.show_error(tr("Attach Database"), tr("Please write or revert the pending changes first: SQLite cannot attach a database inside a transaction."));
                            } else {
                                self.dialog = Some(Dialog::AttachDatabase(dialogs::AttachDatabase::new(paths[0].clone())));
                            }
                        }
                        if ui.add_enabled(writable, egui::Button::new(tr("Import CSV file(s)…"))).clicked() {
                            self.confirm = None;
                            self.import_csv_files(paths);
                        }
                        ui.add_space(4.0);
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::CommitBeforePragma(mode) => {
                    let mode = *mode;
                    ui.heading(tr("Execute SQL"));
                    ui.label(tr("Changing pragmas or compacting first writes all pending changes to the database.\nContinue?"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Yes")).clicked() {
                            self.confirm = None;
                            self.commit_confirmed = true;
                            self.execute_sql(mode);
                        }
                        if ui.button(tr("No")).clicked() {
                            self.confirm = None;
                            let id = self.execute.current_tab_id();
                            self.execute.set_message(id, tr("Execution stopped by the user"));
                        }
                    });
                }
                Confirm::PasteLarger(text, bigger) => {
                    ui.heading(tr("Paste"));
                    ui.label(if *bigger {
                        tr("The clipboard holds more cells than are selected.\nPaste all of them anyway?")
                    } else {
                        tr("The content of the clipboard is smaller than the range selected.\nDo you want to insert it anyway?")
                    });
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Yes")).clicked() {
                            let text = text.clone();
                            self.confirm = None;
                            browse::paste_confirmed(self, &text);
                        }
                        if ui.button(tr("No")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::ImportSql(path) => {
                    ui.heading(APP_NAME);
                    ui.label(tr("Import the SQL file into a new database file?\nChoose No to run it on the database that is open now."));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Yes")).clicked() {
                            self.confirm = None;
                            if self.is_dirty() || self.in_memory_with_content() {
                                // The open database is closed: handle its changes first.
                                self.show_info(APP_NAME, tr("Please write or revert the changes of the open database first."));
                            } else {
                                self.import_sql_into_new_database(path);
                            }
                        }
                        if ui.button(tr("No")).clicked() {
                            self.confirm = None;
                            if self.is_writable() {
                                self.run_sql_import(path);
                            }
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            self.confirm = None;
                        }
                    });
                }
                Confirm::Collation(name, waiting) => {
                    ui.heading(tr("Collation needed! Proceed?"));
                    ui.label(trf!(
                        "A table in this database requires a special collation function '{name}' that this application can't provide without further knowledge.\nIf you choose to proceed, be aware bad things can happen to your database.\nCreate a backup!",
                        name
                    ));
                    ui.add_space(8.0);
                    let mut answer = None;
                    ui.horizontal(|ui| {
                        if ui.button(tr("Yes, and don't ask again")).on_hover_text(tr("Create unknown collations without asking (Preferences > Database)")).clicked() {
                            answer = Some((true, true));
                        }
                        if ui.button(tr("Yes")).clicked() {
                            answer = Some((true, false));
                        }
                        if ui.button(tr("No")).clicked() {
                            answer = Some((false, false));
                        }
                    });
                    if let Some((yes, dont_ask)) = answer {
                        self.confirm = None;
                        crate::db::answer_collation(name, yes, dont_ask);
                        if dont_ask {
                            self.settings.ask_collations = false;
                            self.save_settings();
                        }
                        // The statement on the GUI thread failed: repeat it.
                        if yes && !waiting && self.db.is_some() {
                            self.reload_schema();
                            browse::refresh(self);
                        }
                    }
                }
                Confirm::UnsavedCell => {
                    ui.heading(tr("The cell editor has changes that are not applied"));
                    ui.label(tr("The cell editor contains data that has not been applied to the database yet.\nDo you want to apply the edited data to the cell it came from?"));
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Apply")).clicked() {
                            self.confirm = None;
                            if let Some(unsaved) = self.docks.cell.unsaved.take() {
                                let same_table = self.browse.grid.as_ref().and_then(|g| g.query.table_name().map(str::to_owned)) == unsaved.table;
                                if same_table {
                                    // Keep the shown cell selected.
                                    let cursor = self.browse.grid.as_ref().and_then(|g| g.cursor);
                                    browse::arm_undo(self, tr("Edit Cell"));
                                    browse::apply_unsaved(self, unsaved);
                                    if let (Some(grid), Some(cursor)) = (self.browse.grid.as_mut(), cursor) {
                                        grid.cursor = Some(cursor);
                                    }
                                    self.docks.cell.load_from_browse(self.db.as_ref(), &mut self.browse.grid);
                                }
                            }
                        }
                        if ui.button(tr("Discard")).clicked() {
                            self.confirm = None;
                            self.docks.cell.unsaved = None;
                        }
                    });
                }
                Confirm::Compact(databases) => {
                    let mut databases = databases.clone();
                    ui.heading(tr("Compact Database"));
                    ui.label(tr("Compacting the database rebuilds the file to reclaim unused space (VACUUM). This may take a while for large databases."));
                    ui.label(tr("Select the databases to compact:"));
                    for (name, on) in &mut databases {
                        ui.checkbox(on, name.as_str());
                    }
                    if self.is_dirty() {
                        ui.colored_label(egui::Color32::from_rgb(0xd0, 0x80, 0x00), tr("Compacting writes all pending changes to the database first."));
                    }
                    ui.add_space(8.0);
                    let any = databases.iter().any(|(_, on)| *on);
                    let mut close = false;
                    ui.horizontal(|ui| {
                        if ui.add_enabled(any, egui::Button::new(tr("OK"))).clicked() {
                            close = true;
                            if self.is_dirty() {
                                self.write_changes();
                            }
                            if let Some(db) = self.db.as_mut().filter(|d| !d.is_dirty()) {
                                let result = databases.iter().filter(|(_, on)| *on).try_for_each(|(name, _)| db.vacuum_schema(name));
                                match result {
                                    Ok(()) => self.status = tr("Database compacted.").into(),
                                    Err(e) => self.message = Some((tr("Compact Database").into(), e.to_string(), true)),
                                }
                            }
                        }
                        if ui.button(tr("Cancel")).clicked() {
                            close = true;
                        }
                    });
                    self.confirm = if close { None } else { Some(Confirm::Compact(databases)) };
                }
            }
        });
        if modal.should_close() && self.confirm.is_some() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.confirm = None;
        }
    }

    fn message_window(&mut self, ctx: &egui::Context) {
        let Some((title, text, is_error)) = self.message.clone() else { return };
        let modal = egui::Modal::new(egui::Id::unique("message_modal")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.horizontal(|ui| {
                ui.add(icons::image_sized(ui.ctx(), if is_error { Icon::Warning } else { Icon::Info }, 32.0));
                ui.heading(&title);
            });
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                ui.add(egui::Label::new(&text).selectable(true));
            });
            ui.add_space(8.0);
            ui.vertical_centered(|ui| ui.button("   OK   ").clicked()).inner
        });
        if modal.inner || modal.should_close() {
            self.message = None;
        }
    }
}

/// The project page (Bug Report, Feature Request, Check for Updates).
pub const REPOSITORY_URL: &str = "https://github.com/SimonHallefelt/DB_Viewer";

/// The title of the Delete dialog (and the Undo label) of an object kind.
/// The labels of the main menus and their mnemonic letters (Alt+letter
/// opens the menu): fixed letters in English (F, E, V, L, H); in other
/// languages the first letter of each label that is not used yet.
fn menu_mnemonics() -> [(String, usize); 5] {
    let labels = [tr("File"), tr("Edit"), tr_ctx("menu", "View"), tr("Tools"), tr("Help")];
    let english = ["File", "Edit", "View", "Tools", "Help"];
    let preferred = ['f', 'e', 'v', 'l', 'h'];
    let mut used: Vec<char> = Vec::new();
    let mut out: [(String, usize); 5] = Default::default();
    for (i, label) in labels.iter().enumerate() {
        let chars: Vec<char> = label.chars().collect();
        let pick = if *label == english[i] {
            chars.iter().position(|c| c.to_ascii_lowercase() == preferred[i])
        } else {
            chars.iter().position(|c| c.is_alphabetic() && c.is_ascii() && !used.contains(&c.to_ascii_lowercase()))
        };
        let index = pick.unwrap_or(0);
        if let Some(c) = chars.get(index) {
            used.push(c.to_ascii_lowercase());
        }
        out[i] = ((*label).to_owned(), index);
    }
    out
}

/// The key of a mnemonic letter.
fn mnemonic_key(label: &str, index: usize) -> Option<Key> {
    let c = label.chars().nth(index)?.to_ascii_uppercase();
    Key::from_name(&c.to_string())
}

/// A menu label with its mnemonic letter underlined.
fn menu_label(mnemonics: &[(String, usize); 5], menu: usize) -> egui::WidgetText {
    let (label, index) = &mnemonics[menu];
    menu_keys::underlined(label, Some(*index))
}

/// In a wrapping toolbar, start a new row when a menu button with `text`
/// does not fit any more; otherwise egui breaks its text into pieces.
pub(super) fn keep_on_one_line(ui: &mut egui::Ui, text: &str, extra: f32) {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = ui.painter().layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE).size().x + ui.spacing().button_padding.x * 2.0 + extra;
    if ui.available_size_before_wrap().x < width {
        ui.end_row();
    }
}

pub(super) fn delete_title(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => tr("Delete Table"),
        ObjectKind::View => tr("Delete View"),
        ObjectKind::Index => tr("Delete Index"),
        ObjectKind::Trigger => tr("Delete Trigger"),
    }
}

/// A new issue on the project page with the version numbers filled in.
/// `label` is `bug` or `enhancement`.
pub fn issue_url(label: &str) -> String {
    let body = format!(
        "DB Viewer {}\nSQLite {}\nSystem: {}\n\n{}",
        env!("CARGO_PKG_VERSION"),
        Database::sqlite_version(),
        std::env::consts::OS,
        if label == "bug" { "What happened, and what did you expect?\n" } else { "Describe the feature:\n" }
    );
    format!("{REPOSITORY_URL}/issues/new?labels={label}&body={}", percent_encode(&body))
}

/// Percent-encode text for a URL query (everything but unreserved ASCII).
fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Fixed web pages offered in the Help menu.
pub const HELP_LINKS: &[(&str, &str)] = &[
    (tr_noop("SQLite Documentation"), "https://sqlite.org/docs.html"),
    (tr_noop("SQLite SQL Syntax"), "https://sqlite.org/lang.html"),
];

/// Open a local file that DB Viewer wrote (the print page) in the web
/// browser.
pub fn open_file_in_browser(path: &Path) -> Result<(), String> {
    if !path.is_absolute() || crate::platform::is_network_path(path) || !path.is_file() {
        return Err(trf!("Refusing to open '{path}'.", path = path.display()));
    }
    crate::platform::open_with_default(path.as_os_str()).map_err(|e| trf!("Could not start the web browser ({program}): {e}", program = crate::platform::OPENER, e))
}

/// Open one of the fixed `https://` links of this application in the
/// desktop's web browser (eframe's own link support is disabled to avoid an
/// extra dependency). Only links from this source code may be passed here.
pub fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(trf!("Refusing to open the link '{url}'.", url));
    }
    crate::platform::open_with_default(std::ffi::OsStr::new(url)).map_err(|e| trf!("Could not start the web browser ({program}): {e}", program = crate::platform::OPENER, e))
}

/// File dialog for project files.
fn project_file_dialog() -> rfd::FileDialog {
    file_dialog::new(file_dialog::Kind::Project).add_filter(tr("Project files"), &[crate::project::EXTENSION]).add_filter(tr("All files"), &["*"])
}

impl eframe::App for App {
    /// What's This?: the click (or Escape) that ends the mode does not reach
    /// the widget under the mouse.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if !self.whats_this && !self.swallow_release {
            return;
        }
        let mut end = false;
        raw_input.events.retain(|e| match e {
            egui::Event::PointerButton { pressed: true, .. } if self.whats_this => {
                end = true;
                self.swallow_release = true;
                false
            }
            egui::Event::PointerButton { pressed: false, .. } if self.swallow_release => {
                self.swallow_release = false;
                false
            }
            egui::Event::Key { key: Key::Escape, pressed: true, .. } if self.whats_this => {
                end = true;
                false
            }
            _ => true,
        });
        if end {
            self.set_whats_this(ctx, false);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.docks.ctx = Some(ctx.clone());

        self.poll_running(&ctx);
        if self.running.is_none() {
            file_dialog::poll(self);
        }
        let file_dialog_open = file_dialog::is_open();
        if file_dialog_open {
            // Only `file_dialog_window` reacts to the user meanwhile.
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut)));
        }
        self.zoom_shortcuts(&ctx);
        // The Format toolbar is kept for the next start.
        if self.browse.show_format_toolbar != self.settings.show_format_toolbar {
            self.settings.show_format_toolbar = self.browse.show_format_toolbar;
            self.save_settings();
        }

        // Closing the window with unsaved changes asks first.
        if ctx.input(|i| i.viewport().close_requested()) {
            file_dialog::give_up();
            if let Some(r) = &mut self.running {
                // Stop the SQL first; the close is repeated when it is done.
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                r.quit_after = true;
                self.stop_sql();
            } else if !self.allow_close && self.docks.cell.keep_unapplied() {
                // First the question about the cell editor's edits; the
                // window is closed again afterwards.
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            } else if !self.allow_close && (self.is_dirty() || self.in_memory_with_content() || self.execute.needs_saving(self.settings.prompt_sql_tabs_in_new_project)) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.request(PendingAction::Quit);
            } else {
                self.save_settings();
            }
        }

        let busy = self.running.is_some();
        let modal_open = file_dialog_open || self.dialog.is_some() || self.confirm.is_some() || self.message.is_some();
        if !modal_open && !busy {
            self.handle_shortcuts(&ctx);
            self.handle_dropped_files(&ctx);
            // SQL files changed by other programs.
            if let Some(id) = self.execute.check_files() {
                self.confirm = Some(Confirm::ReloadSqlFile(id));
            }
            if self.execute.has_files() {
                ctx.request_repaint_after(std::time::Duration::from_secs(1));
            }
        }
        // A shortcut may have started SQL or a search.
        let busy = self.running.is_some();
        if !busy {
            self.watch_read_only_file();
        }
        if self.confirm.is_none() && self.docks.cell.unsaved.is_some() {
            self.confirm = Some(Confirm::UnsavedCell);
        }
        // Unknown collations: ask before creating them (also while SQL
        // runs: the statement waits for the answer).
        crate::db::set_ask_for_collations(self.settings.ask_collations);
        if self.confirm.is_none() && let Some((name, waiting)) = crate::db::collation_question() {
            self.confirm = Some(Confirm::Collation(name, waiting));
        }
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.update_title(&ctx);

        egui::Panel::top("menu_bar").show(ui, |ui| {
            ui.add_enabled_ui(!busy, |ui| self.menu_bar(ui));
        });
        if self.settings.show_db_toolbar || self.settings.show_extra_db_toolbar || self.settings.show_project_toolbar {
            egui::Panel::top("toolbar").show(ui, |ui| {
                ui.add_space(2.0);
                ui.add_enabled_ui(!busy, |ui| self.toolbar(ui));
                ui.add_space(2.0);
            });
        }
        if self.whats_this {
            egui::Panel::top("whats_this").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(icons::image(ui.ctx(), Icon::Info));
                    ui.strong(tr("What's This?"));
                    ui.label(tr("Move the mouse over a button or field to see what it does. Click or press Escape to leave."));
                });
            });
        }
        egui::Panel::bottom("status_bar").show(ui, |ui| self.status_bar(ui));

        if busy {
            egui::CentralPanel::default().show(ui, |ui| {
                if self.running.as_ref().is_some_and(|r| matches!(r.task, Task::Search(_))) {
                    self.search_view(ui);
                } else if self.tab == MainTab::Execute {
                    // The editor stays visible (read-only).
                    self.busy_strip(ui);
                    ui.separator();
                    ui.add_enabled_ui(false, |ui| execute::show(self, ui));
                } else {
                    self.busy_view(ui);
                }
            });
            return;
        }
        self.dock_panel(ui);

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let open: Vec<MainTab> = MainTab::ALL.into_iter().filter(|t| self.settings.open_tabs[t.index()]).collect();
                for tab in open {
                    if tabs::tab(ui, tab.label(), self.tab == tab, None, egui::Sense::click()).response.clicked() {
                        self.show_tab(tab);
                    }
                }
            });
            if !self.settings.open_tabs[self.tab.index()] {
                // Every tab is closed.
                ui.separator();
                ui.centered_and_justified(|ui| ui.label(RichText::new(tr("All tabs are closed. Show them again from the View menu.")).weak()));
                return;
            }
            ui.separator();
            match self.tab {
                MainTab::Structure => structure::show(self, ui),
                MainTab::Browse => browse::show(self, ui),
                MainTab::Pragmas => pragmas::show(self, ui),
                MainTab::Execute => execute::show(self, ui),
            }
        });

        docks::show_floating(self, &ctx);
        self.next_pending_import();
        dialogs::show(self, &ctx);
        self.confirm_window(&ctx);
        self.message_window(&ctx);
        self.file_dialog_window(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_settings();
        if let Some(db) = &mut self.db {
            // Never commit silently on exit: unsaved changes are discarded
            // unless the user chose "Save" in the confirmation dialog.
            let _ = db.revert_changes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression test: the dock panel (Edit Database Cell) grew on every
    /// frame while a cell was shown.
    #[test]
    fn dock_panel_has_stable_size() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let input = || egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let run = |f: &mut dyn FnMut(&mut egui::Ui)| ctx.run_ui(input(), |ui| f(ui)).textures_delta.clear();
        let mut app = None;
        run(&mut |ui| app = Some(App::new(ui.ctx(), StartOptions::default())));
        let mut app = app.expect("app is created");
        app.settings = Settings::default();
        let db = Database::open_in_memory().unwrap();
        let long = "word ".repeat(400) + &"\nline".repeat(200);
        db.connection().execute("CREATE TABLE t (a TEXT)", []).unwrap();
        db.connection().execute("INSERT INTO t VALUES (?1)", [&long]).unwrap();
        app.db = Some(db);
        app.reload_schema();
        app.browse_table("t");
        if let Some(grid) = app.browse.grid.as_mut() {
            grid.select_cell(0, 0);
        }
        app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);

        for no_wrap in [false, true] {
            app.docks.set_no_wrap(no_wrap);
            let mut rects = Vec::new();
            for _ in 0..60 {
                run(&mut |ui| rects.extend(app.dock_panel(ui)));
            }
            let last = *rects.last().unwrap();
            assert!(last.width() <= 900.0 && last.height() <= screen.height(), "dock too large: {last:?}");
            let settled = &rects[rects.len() - 20..];
            assert!(settled.iter().all(|r| (r.width() - last.width()).abs() < 0.5), "dock width keeps changing (no_wrap {no_wrap}): {:?}", settled.iter().map(|r| r.width()).collect::<Vec<_>>());
            assert!(last.width() < 400.0, "dock grew from its default width (no_wrap {no_wrap}): {}", last.width());
            let cell = app.docks.cell_panel_rect.expect("cell dock drawn");
            assert!(cell.height() < screen.height() * 0.8, "cell dock grew (no_wrap {no_wrap}): {cell:?}");
        }
    }

    /// Docks can be placed right, left, at the bottom or in windows; every
    /// combination draws, and the right panel keeps a stable width.
    #[test]
    fn dock_places() {
        use crate::config::{DockId, DockPlace};
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let mut app = test_app(&ctx, "CREATE TABLE t (a); INSERT INTO t VALUES (1);");
        app.settings = Settings::default();
        app.browse_table("t");
        for places in [
            [DockPlace::Left, DockPlace::Bottom, DockPlace::Right, DockPlace::Floating],
            [DockPlace::Floating; 4],
            [DockPlace::Bottom, DockPlace::Bottom, DockPlace::Left, DockPlace::Right],
            [DockPlace::Right; 4],
        ] {
            app.settings.dock_places = places;
            let mut widths = Vec::new();
            for _ in 0..30 {
                ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                    widths.extend(app.dock_panel(ui).map(|r| r.width()));
                    docks::show_floating(&mut app, ui.ctx());
                })
                .textures_delta
                .clear();
            }
            if let Some(last) = widths.last() {
                assert!(widths[widths.len() - 10..].iter().all(|w| (w - last).abs() < 0.5), "{places:?}: {widths:?}");
            }
            for id in DockId::ALL {
                assert!(app.settings.dock_shown(id), "{id:?} stays shown");
            }
        }
        assert_eq!(app.settings.docks_at(DockPlace::Right).len(), 4);
    }

    /// Main tabs can be closed and shown again; the Window Layout actions
    /// and the dock toggles change the settings.
    #[test]
    fn main_tabs_and_window_layout() {
        use crate::config::{DockId, DockPlace};
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t (a);");
        app.settings = Settings::default();
        app.show_tab(MainTab::Pragmas);
        app.set_tab_open(MainTab::Pragmas, false);
        assert_ne!(app.tab, MainTab::Pragmas, "another tab is shown");
        assert!(!app.settings.open_tabs[MainTab::Pragmas.index()]);
        app.show_tab(MainTab::Pragmas);
        assert!(app.settings.open_tabs[MainTab::Pragmas.index()], "showing a closed tab opens it");
        app.simplify_window_layout();
        assert!(!app.settings.open_tabs[MainTab::Pragmas.index()]);
        assert!(DockId::ALL.iter().all(|d| !app.settings.dock_shown(*d)));
        app.toggle_dock(DockId::SqlLog);
        assert!(app.settings.dock_shown(DockId::SqlLog));
        app.move_docks_to(DockPlace::Top);
        assert_eq!(app.settings.docks_at(DockPlace::Top), [DockId::SqlLog]);
        // Every place draws.
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 700.0));
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                app.dock_panel(ui);
            })
            .textures_delta
            .clear();
        }
        app.reset_window_layout();
        assert_eq!(app.settings.open_tabs, [true; 4]);
        assert!(DockId::ALL.iter().all(|d| app.settings.dock_shown(*d)));
        assert_eq!(app.settings.docks_at(DockPlace::Right).len(), 4);

        app.settings.recent_files = (0..8).map(|i| std::path::PathBuf::from(format!("/tmp/{i}.db"))).collect();
        app.settings.max_recent_files = 3;
        assert_eq!(app.recent_files().len(), 3);
        app.settings.add_recent(std::path::PathBuf::from("/nonexistent/new.db"));
        assert_eq!(app.settings.recent_files.len(), 3, "the list is cut to the maximum");
    }

    /// Every tab of the Preferences dialog draws; the settings that act when
    /// a database is opened work (foreign keys, REGEXP, SQL after opening,
    /// UTF-16 for new databases).
    #[test]
    fn preferences() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let mut app = test_app(&ctx, "");
        for tab in 0..5 {
            let mut dialog = dialogs::PreferencesDialog::new(&app.settings);
            dialog.select_tab(tab);
            app.dialog = Some(dialogs::Dialog::Preferences(Box::new(dialog)));
            for _ in 0..3 {
                ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| dialogs::show(&mut app, ui.ctx())).textures_delta.clear();
            }
            assert!(app.dialog.is_some(), "tab {tab} stays open");
        }

        let mut db = Database::open_in_memory().unwrap();
        db.apply_open_options(true, true, "CREATE TABLE after_open (a); INSERT INTO after_open VALUES (1);").unwrap();
        let fk: i64 = db.connection().query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
        assert_eq!(fk, 1);
        assert!(db.connection().query_row("SELECT 'a' REGEXP 'a'", [], |r| r.get::<_, bool>(0)).is_err(), "REGEXP is disabled");
        let n: i64 = db.connection().query_row("SELECT count(*) FROM after_open", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);

        let dir = crate::test_dir("utf16");
        let path = dir.join("new.db");
        let db = Database::create_with_encoding(&path, true).unwrap();
        let encoding: String = db.connection().query_row("PRAGMA encoding", [], |r| r.get(0)).unwrap();
        assert!(encoding.starts_with("UTF-16"), "{encoding}");
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Modify View and Trigger open DROP and CREATE statements in a new
    /// Execute SQL tab that recreates the object when executed.
    #[test]
    fn modify_view_index_trigger() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t (a); CREATE VIEW v AS SELECT a FROM t; CREATE INDEX i ON t(lower(a), a); CREATE INDEX k ON t(a); CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;");
        // Indices, also with expression columns, open the Edit Index dialog.
        for index in ["k", "i"] {
            structure::modify_object(&mut app, ObjectKind::Index, index);
            assert!(matches!(app.dialog, Some(dialogs::Dialog::CreateIndex(_))));
            app.dialog = None;
        }
        for (kind, name, expected) in [
            (ObjectKind::View, "v", "DROP VIEW IF EXISTS \"v\";\nCREATE VIEW v AS SELECT a FROM t;\n"),
            (ObjectKind::Trigger, "tr", "DROP TRIGGER IF EXISTS \"tr\";\nCREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;\n"),
        ] {
            structure::modify_object(&mut app, kind, name);
            assert_eq!(app.tab, MainTab::Execute);
            assert_eq!(app.execute.current_text(), expected);
            let mut db = app.db.take().unwrap();
            let plan = app.execute.plan(execute::ExecMode::All).unwrap();
            let result = execute::run_plan(&mut db, &plan);
            app.db = Some(db);
            app.execute.apply(result, 100);
            app.reload_schema();
            assert!(app.schema.find(name).is_some(), "{name} is recreated");
        }
    }

    /// Leaving a cell with unapplied edits asks; Apply writes them to the
    /// cell they came from. Hex dumps have an ASCII column.
    #[test]
    fn unsaved_cell_edits() {
        use rusqlite::types::Value;
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE u (v TEXT); INSERT INTO u VALUES ('a'), ('b');");
        app.browse_table("u");
        app.browse.grid.as_mut().unwrap().select_cell(0, 0);
        app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        app.docks.cell.test_edit("changed");
        app.browse.grid.as_mut().unwrap().select_cell(1, 0);
        app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        let unsaved = app.docks.cell.unsaved.clone().expect("asks");
        assert_eq!((unsaved.table.as_deref(), unsaved.row, unsaved.col, &unsaved.value), (Some("u"), 0, 0, &Value::Text("changed".into())));
        assert_eq!(app.browse.grid.as_ref().unwrap().cursor, Some((1, 0)));
        // A filter that hides the record does not send the edit elsewhere: it goes to the record by its key.
        app.browse.grid.as_mut().unwrap().query.filters = vec!["b".into()];
        app.browse.grid.as_mut().unwrap().reload(app.db.as_ref().unwrap());
        browse::arm_undo(&mut app, "Edit Cell");
        let unsaved = app.docks.cell.unsaved.take().unwrap();
        browse::apply_unsaved(&mut app, unsaved);
        let v: Vec<String> = app.db.as_ref().unwrap().connection().prepare("SELECT v FROM u ORDER BY rowid").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(v, ["changed", "b"]);
        let dump = docks::hex_and_ascii(b"AB\x00");
        assert!(dump.starts_with("00000000  41 42 00 ") && dump.ends_with("  AB.") && dump.len() == 10 + 47 + 2 + 3, "{dump}");
    }

    /// Unlock view editing: a view with INSTEAD OF triggers can be edited
    /// with a chosen key column.
    #[test]
    fn unlock_view_editing() {
        use rusqlite::types::Value;
        let ctx = egui::Context::default();
        let mut app = test_app(
            &ctx,
            "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'a'), (2, 'b');
             CREATE VIEW v AS SELECT id, name FROM t;
             CREATE TRIGGER v_upd INSTEAD OF UPDATE ON v BEGIN UPDATE t SET name = NEW.name WHERE id = OLD.id; END;",
        );
        app.browse_table("v");
        assert!(!app.browse.grid.as_ref().unwrap().is_editable());
        app.browse.unlocked.insert("v".into(), "id".into());
        app.browse.reload(app.db.as_ref(), &app.schema, 100);
        assert!(app.browse.grid.as_ref().unwrap().is_editable());
        browse::arm_undo(&mut app, "Edit Cell");
        browse::apply_edit(&mut app, 1, 1, Value::Text("changed".into()));
        assert!(app.message.is_none(), "{:?}", app.message);
        let name: String = app.db.as_ref().unwrap().connection().query_row("SELECT name FROM t WHERE id = 2", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "changed");
    }

    /// Alt+letter opens the menus; English uses fixed letters.
    #[test]
    fn menu_mnemonics_and_alt_keys() {
        let m = menu_mnemonics();
        let letters: Vec<char> = m.iter().map(|(l, i)| l.chars().nth(*i).unwrap()).collect();
        if crate::i18n::language() == crate::i18n::Language::English {
            assert_eq!(letters, ['F', 'E', 'V', 'l', 'H']);
        }
        let mut lower: Vec<char> = letters.iter().map(|c| c.to_ascii_lowercase()).collect();
        lower.dedup();
        assert_eq!(lower.len(), 5, "the letters differ");
        assert_eq!(mnemonic_key("Tools", 3), Some(Key::L));

        // Alt+F opens the File menu once the menu bar was drawn.
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 700.0));
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| app.menu_bar(ui)).textures_delta.clear();
        let alt_f = egui::Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::ALT };
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events: vec![alt_f], ..Default::default() }, |ui| {
            app.handle_shortcuts(ui.ctx());
            app.menu_bar(ui);
        })
        .textures_delta
        .clear();
        assert!(egui::Popup::is_id_open(&ctx, app.menu_ids[0].unwrap()), "File menu is open");
    }

    /// Column widths are remembered per table and used again.
    #[test]
    fn column_widths_are_remembered() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE a (x, y); CREATE TABLE b (z);");
        app.browse_table("a");
        let draw = |app: &mut App| {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let (db, grid) = (app.db.as_ref().unwrap(), app.browse.grid.as_mut().unwrap());
                grid.show(ui, db, &grid::GridOptions::default());
            })
            .textures_delta
            .clear();
        };
        draw(&mut app);
        let widths = app.browse.grid.as_ref().unwrap().column_widths.clone();
        assert!(widths.iter().all(|w| *w > 0.0), "{widths:?}");
        app.browse_table("b");
        app.browse_table("a");
        assert_eq!(app.browse.grid.as_ref().unwrap().saved_widths, widths);
        let settings = app.browse.table_settings(&app.schema);
        assert_eq!(settings.iter().find(|t| t.name == "a").unwrap().widths.len(), 2);
    }

    /// Performance of copying a whole column and pasting it into another
    /// one through the GUI, and of the frames drawn afterwards (run with
    /// `cargo test --release perf_ -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn perf_copy_and_paste_a_column() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t (a TEXT, b TEXT); WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 50000) INSERT INTO t SELECT 'value ' || x, NULL FROM n;");
        app.browse_table("t");
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let frame = |app: &mut App, label: &str| {
            let start = std::time::Instant::now();
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| eframe::App::ui(app, ui, &mut eframe::Frame::_new_kittest())).textures_delta.clear();
            println!("{label}: {} ms", start.elapsed().as_millis());
        };
        frame(&mut app, "first frame");
        let time = |label: &str, f: &mut dyn FnMut()| {
            let start = std::time::Instant::now();
            f();
            println!("{label}: {} ms", start.elapsed().as_millis());
        };
        let mut text = String::new();
        time("copy the column", &mut || {
            let grid = app.browse.grid.as_mut().unwrap();
            grid.anchor = Some((0, 0));
            grid.cursor = Some((49_999, 0));
            text = grid.copy_selection(app.db.as_ref().unwrap(), false);
        });
        time("paste into the other column", &mut || {
            let grid = app.browse.grid.as_mut().unwrap();
            grid.anchor = Some((0, 1));
            grid.cursor = Some((0, 1));
            // The column is larger than the selected cell: paste anyway.
            browse::paste_confirmed(&mut app, &text);
        });
        frame(&mut app, "frame after paste");
        frame(&mut app, "next frame");
        let n: i64 = app.db.as_ref().unwrap().connection().query_row("SELECT count(*) FROM t WHERE a = b", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 50_000);
    }

    /// Performance of Find and Replace All over 300,000 cells (run with
    /// `cargo test --release perf_ -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn perf_find_and_replace_all() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE f (a TEXT, b TEXT, c TEXT); WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 100000) INSERT INTO f SELECT 'a' || x, 'b' || x, 'c' || x FROM n;");
        app.browse_table("f");
        app.browse.find.query = "c100000".into();
        let start = std::time::Instant::now();
        browse::find_next(&mut app, true);
        while app.running.is_some() {
            app.poll_running(&ctx);
        }
        let ms = start.elapsed().as_millis();
        println!("find the last of 300,000 cells: {ms} ms");
        assert_eq!(app.browse.grid.as_ref().unwrap().cursor, Some((99_999, 2)));
        app.browse.find.query = "b".into();
        app.browse.find.replacement = "B".into();
        let start = std::time::Instant::now();
        browse::replace_all(&mut app);
        while app.running.is_some() {
            app.poll_running(&ctx);
        }
        println!("replace 100,000 matches: {} ms", start.elapsed().as_millis());
        assert!(start.elapsed().as_secs() < 10 && ms < 5_000);
    }

    /// An App with an in-memory database, for tests of GUI actions.
    fn test_app(ctx: &egui::Context, setup_sql: &str) -> App {
        let mut app = None;
        ctx.run_ui(egui::RawInput::default(), |ui| app = Some(App::new(ui.ctx(), StartOptions::default()))).textures_delta.clear();
        let mut app = app.expect("app is created");
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch(setup_sql).unwrap();
        app.db = Some(db);
        app.reload_schema();
        app
    }

    #[test]
    fn jump_to_foreign_key() {
        let ctx = egui::Context::default();
        let mut app = test_app(
            &ctx,
            "CREATE TABLE parent (id INTEGER PRIMARY KEY, code TEXT UNIQUE, name TEXT);
             INSERT INTO parent VALUES (1, '007', 'one'), (2, '7', 'two'), (3, 'x', 'three');
             CREATE TABLE child (p INTEGER REFERENCES parent, c TEXT REFERENCES parent(code));
             INSERT INTO child VALUES (2, '007');",
        );
        app.browse_table("child");
        assert_eq!(app.browse.grid.as_ref().unwrap().foreign_keys, [true, true]);
        browse::jump_to_foreign_key(&mut app, 0, 0);
        assert_eq!(app.browse.table.as_deref(), Some("parent"));
        let grid = app.browse.grid.as_mut().unwrap();
        assert_eq!(grid.total_rows, 1);
        let db = app.db.as_ref().unwrap();
        assert_eq!(grid.value_at(db, 0, 2), Some(rusqlite::types::Value::Text("two".into())));
        // Text keys are compared as text ('007' must not match '7').
        app.browse_table("child");
        browse::jump_to_foreign_key(&mut app, 0, 1);
        let grid = app.browse.grid.as_mut().unwrap();
        assert_eq!(grid.total_rows, 1);
        assert_eq!(grid.value_at(app.db.as_ref().unwrap(), 0, 2), Some(rusqlite::types::Value::Text("one".into())));
    }

    #[test]
    fn find_and_replace_in_cells() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE f (a TEXT, b TEXT); INSERT INTO f VALUES ('apple', 'Pear'), (NULL, 'apple pie'), ('plum', 'APPLE');");
        app.browse_table("f");
        app.browse.find.query = "apple".into();
        let cursor = |app: &App| app.browse.grid.as_ref().unwrap().cursor;
        browse::find_next(&mut app, true);
        assert_eq!(cursor(&app), Some((0, 0)));
        browse::find_next(&mut app, true);
        assert_eq!(cursor(&app), Some((1, 1)));
        browse::find_next(&mut app, true);
        assert_eq!(cursor(&app), Some((2, 1)), "matching ignores case");
        browse::find_next(&mut app, true);
        assert_eq!(cursor(&app), Some((0, 0)), "wraps around");
        browse::find_next(&mut app, false);
        assert_eq!(cursor(&app), Some((2, 1)), "previous wraps around");

        // Replace the current match, then all the others as one change.
        app.browse.find.replacement = "fig".into();
        browse::replace_current(&mut app);
        browse::replace_all(&mut app);
        let all: Vec<(Option<String>, String)> = app.db.as_ref().unwrap().connection().prepare("SELECT a, b FROM f ORDER BY rowid").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        assert_eq!(all, [(Some("fig".into()), "Pear".into()), (None, "fig pie".into()), (Some("plum".into()), "fig".into())]);
        assert_eq!(app.db.as_mut().unwrap().undo().unwrap(), "Replace All");
        let a: String = app.db.as_ref().unwrap().connection().query_row("SELECT a FROM f WHERE rowid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(a, "apple");
    }

    /// Find with a regular expression (with groups in the replacement),
    /// the column search and the selection summary of the status bar.
    #[test]
    fn regex_find_column_search_and_selection_summary() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE r (name TEXT, amount INTEGER, price REAL); INSERT INTO r VALUES ('a1', 2, 1.5), ('b22', 3, 2.5), ('c', 'x', NULL);");
        app.browse_table("r");
        app.browse.find.query = "^[a-z]([0-9]+)$".into();
        app.browse.find.regex = true;
        browse::find_next(&mut app, true);
        assert_eq!(app.browse.grid.as_ref().unwrap().cursor, Some((0, 0)));
        app.browse.find.replacement = "n$1".into();
        browse::replace_all(&mut app);
        let names: Vec<String> = app.db.as_ref().unwrap().connection().prepare("SELECT name FROM r ORDER BY rowid").unwrap()
            .query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(names, ["n1", "n22", "c"]);
        app.browse.find.query = "(".into();
        browse::find_next(&mut app, true);
        assert!(app.browse.find.message.contains("regular expression"));

        let columns: Vec<String> = ["name", "amount", "price"].map(String::from).to_vec();
        let all = [0, 1, 2];
        assert_eq!(browse::next_matching_column(&columns, &all, Some(0), "A", false, true, false), Some(1));
        assert_eq!(browse::next_matching_column(&columns, &all, Some(1), "a", false, true, false), Some(0), "wraps around");
        assert_eq!(browse::next_matching_column(&columns, &all, Some(1), "a", false, true, true), Some(1), "keeps a matching column while typing");
        assert_eq!(browse::next_matching_column(&columns, &all, Some(0), "A", true, true, false), None);
        assert_eq!(browse::next_matching_column(&columns, &all, None, "e", false, false, false), Some(2));

        let db = app.db.as_ref().unwrap();
        let grid = app.browse.grid.as_mut().unwrap();
        grid.anchor = Some((0, 1));
        grid.cursor = Some((2, 2));
        assert_eq!(browse::selection_summary(grid, db, 1000), "3 row(s), 2 column(s). Sum: 9; Average: 1.5; Min: 0; Max: 3");
        assert_eq!(browse::selection_summary(grid, db, 6), "3 row(s), 2 column(s)");
        grid.anchor = grid.cursor;
        assert_eq!(browse::selection_summary(grid, db, 1000), "");
    }

    /// Attach Database: the attached database's objects appear in the
    /// schema and the tree, and its tables can be browsed, edited, modified
    /// and get new tables and indices, all in that database.
    #[test]
    fn attached_databases() {
        let dir = crate::test_dir("attach");
        let file = dir.join("other.db");
        let _ = std::fs::remove_file(&file);
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT); CREATE INDEX t_v ON t(v); INSERT INTO t VALUES (1, 'x');")
            .unwrap();
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t (a);");
        let db = app.db.as_mut().unwrap();
        assert!(db.attach(&file, "main").is_err(), "reserved name");
        db.attach(&file, "other").unwrap();
        assert!(db.attach(&file, "OTHER").is_err(), "name in use");
        app.reload_schema();
        assert_eq!(app.schema.schema_names(), ["main", "other"]);
        let obj = app.schema.find("other.t").expect("attached table");
        assert_eq!((obj.schema.as_str(), obj.name.as_str(), obj.columns.len()), ("other", "t", 2));
        assert!(app.schema.find("t").is_some_and(|o| o.schema == "main"), "main objects win");
        let rows = structure::tree_rows(&app.schema, &app.structure, true);
        assert!(rows.iter().any(|r| r.is_database("other")));

        // Browse and edit.
        app.browse_table("other.t");
        browse::new_record(&mut app);
        let n: i64 = app.db.as_ref().unwrap().connection().query_row("SELECT count(*) FROM other.t", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        app.db.as_mut().unwrap().update_cell("other", "t", &["_rowid_".into()], &[rusqlite::types::Value::Integer(1)], "v", rusqlite::types::Value::Text("y".into())).unwrap();
        app.write_changes();

        // Modify Table rebuilds the table in the attached database and keeps
        // its index there.
        let mut ed = dialogs::TableEditor::modify(app.schema.table("other.t").unwrap());
        ed.set_field_type_for_test(1, "BLOB");
        ed.apply_for_test(app.db.as_mut().unwrap()).unwrap();
        let sql: String = app.db.as_ref().unwrap().connection().query_row("SELECT sql FROM other.sqlite_master WHERE name = 't'", [], |r| r.get(0)).unwrap();
        assert!(sql.contains("BLOB"), "{sql}");
        let idx: i64 = app.db.as_ref().unwrap().connection().query_row("SELECT count(*) FROM other.sqlite_master WHERE name = 't_v'", [], |r| r.get(0)).unwrap();
        assert_eq!(idx, 1);
        let v: String = app.db.as_ref().unwrap().connection().query_row("SELECT v FROM other.t WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "y");

        // A new table in the attached database.
        let mut ed = dialogs::TableEditor::new_table();
        ed.set_for_test("other", "fresh");
        assert!(ed.create_sql_for_test().starts_with("CREATE TABLE \"other\".\"fresh\""));
        ed.apply_for_test(app.db.as_mut().unwrap()).unwrap();
        app.write_changes();
        app.reload_schema();
        assert!(app.schema.find("other.fresh").is_some());
        assert!(app.schema.find("fresh").is_none());

        // Modify Table with another database moves the table there with
        // its data and index; a name that is taken there is refused.
        app.db.as_ref().unwrap().connection().execute_batch("INSERT INTO other.fresh VALUES (7); CREATE INDEX other.fresh_i ON fresh (Field1);").unwrap();
        app.write_changes();
        app.reload_schema();
        let mut ed = dialogs::TableEditor::modify(app.schema.table("other.t").unwrap());
        ed.set_schema_for_test("main");
        assert!(ed.apply_for_test(app.db.as_mut().unwrap()).unwrap_err().contains("already exists"));
        let mut ed = dialogs::TableEditor::modify(app.schema.table("other.fresh").unwrap());
        ed.set_schema_for_test("main");
        ed.apply_for_test(app.db.as_mut().unwrap()).unwrap();
        app.write_changes();
        app.reload_schema();
        assert!(app.schema.find("other.fresh").is_none());
        assert!(app.schema.find("fresh").is_some_and(|o| o.schema == "main"));
        let conn = app.db.as_ref().unwrap().connection();
        let n: i64 = conn.query_row("SELECT count(*) FROM main.fresh WHERE Field1 = 7", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "data moved");
        let idx: i64 = conn.query_row("SELECT count(*) FROM main.sqlite_master WHERE name = 'fresh_i'", [], |r| r.get(0)).unwrap();
        assert_eq!(idx, 1, "index moved");

        // Pending changes block detaching; afterwards it works.
        app.db.as_mut().unwrap().execute_change("INSERT INTO t VALUES (1)", &[]).unwrap();
        assert!(app.db.as_mut().unwrap().detach("other").is_err());
        app.write_changes();
        app.detach_database("other");
        assert!(app.schema.attached.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Edit Database Cell: Auto-switch picks the mode from the data, JSON
    /// is validated, binary data is edited as hex and edits survive a
    /// change of mode.
    #[test]
    fn cell_editor_modes() {
        use docks::CellMode;
        use rusqlite::types::Value;
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE c (v);");
        let mut png = Vec::new();
        image::RgbaImage::new(3, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let conn = app.db.as_ref().unwrap().connection();
        conn.execute("INSERT INTO c VALUES (?1)", ["plain text"]).unwrap();
        conn.execute("INSERT INTO c VALUES (?1)", [r#"{"a":[1,2]}"#]).unwrap();
        conn.execute("INSERT INTO c VALUES (?1)", ["<r><x>1</x></r>"]).unwrap();
        conn.execute("INSERT INTO c VALUES (?1)", [Value::Blob(png)]).unwrap();
        conn.execute("INSERT INTO c VALUES (?1)", [Value::Blob(vec![0, 159, 146, 150])]).unwrap();
        app.browse_table("c");
        let select = |app: &mut App, row: usize| {
            app.browse.grid.as_mut().unwrap().select_cell(row, 0);
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        };
        select(&mut app, 0);
        assert_eq!(app.docks.cell.test_state(), (CellMode::Text, "plain text", false));
        select(&mut app, 1);
        assert_eq!(app.docks.cell.test_state(), (CellMode::Json, "{\n  \"a\": [\n    1,\n    2\n  ]\n}", false));
        // Invalid JSON cannot be applied; valid JSON is saved compact.
        app.docks.cell.test_edit("{\"a\": [1, 2,]}");
        assert!(app.docks.cell.test_value().unwrap_err().starts_with("Invalid JSON"));
        app.docks.cell.test_edit("{\"a\": [1, 2, 3]}");
        assert_eq!(app.docks.cell.test_value().unwrap(), Value::Text("{\"a\":[1,2,3]}".into()));
        select(&mut app, 2);
        assert_eq!(app.docks.cell.test_state().0, CellMode::Xml);
        select(&mut app, 3);
        assert_eq!(app.docks.cell.test_state().0, CellMode::Image);
        select(&mut app, 4);
        assert_eq!(app.docks.cell.test_state(), (CellMode::Binary, "00 9F 92 96", false));
        // Binary data cannot be shown in Text mode; hex edits are kept.
        app.docks.cell.test_edit("00 9F 92 97");
        app.docks.cell.test_switch(CellMode::Text).unwrap();
        assert!(app.docks.cell.test_state().2, "locked in Text mode");
        app.docks.cell.test_switch(CellMode::Binary).unwrap();
        assert_eq!(app.docks.cell.test_state().1, "00 9F 92 97");
        app.docks.cell.test_edit("00 9F 9");
        assert!(app.docks.cell.test_switch(CellMode::Text).is_err(), "invalid hex blocks switching");
        app.docks.cell.test_edit("41 42");
        assert_eq!(app.docks.cell.test_value().unwrap(), Value::Blob(b"AB".to_vec()));
        // Text in Binary mode becomes editable hex.
        select(&mut app, 0);
        app.docks.cell.test_switch(CellMode::Binary).unwrap();
        assert_eq!(app.docks.cell.test_state().1, "70 6C 61 69 6E 20 74 65 78 74");
    }

    /// Display formats, conditional formats, the Format toolbar's styles and
    /// frozen columns in Browse Data.
    #[test]
    fn column_formats() {
        use format::{CellStyle, CondFormat, DisplayFormat};
        use rusqlite::types::Value;
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE f (n INTEGER, t TEXT); INSERT INTO f VALUES (255, 'a'), (16, 'b'), (1, 'c');");
        app.browse_table("f");
        browse::set_column_format(&mut app, 0, |f| f.display = Some(DisplayFormat::HexNumber));
        let red = CellStyle { fg: Some(egui::Color32::RED), bold: true, ..Default::default() };
        browse::set_column_format(&mut app, 1, |f| {
            f.conditions = vec![CondFormat { condition: "/^[ab]$/".into(), style: red.clone() }, CondFormat { condition: "a".into(), style: CellStyle::default() }];
        });
        let db = app.db.as_ref().unwrap();
        let grid = app.browse.grid.as_mut().unwrap();
        let row = grid.row(db, 0).unwrap().clone();
        assert_eq!(row.values, [Value::Text("0xff".into()), Value::Text("a".into())]);
        assert_eq!(row.flags, [true, true]);
        assert_eq!(grid.row(db, 2).unwrap().flags, [false, false]);
        assert!(grid.has_display_format(0) && !grid.has_display_format(1));
        // Filters and sorting use the stored values.
        grid.query.filters[0] = ">20".into();
        grid.reload(db);
        assert_eq!(grid.total_rows, 1);
        // Formatted cells cannot be edited in the dock either.
        grid.select_cell(0, 0);
        app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        assert_eq!(app.docks.cell.test_state().1, "0xff");

        // Frozen columns: the grid draws in two parts and stays usable.
        let grid = app.browse.grid.as_mut().unwrap();
        grid.frozen = 1;
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                grid.show(ui, app.db.as_ref().unwrap(), &grid::GridOptions::default());
            })
            .textures_delta
            .clear();
        }
        // The formats are remembered per table.
        app.browse_table("f");
        assert!(app.browse.grid.as_ref().unwrap().has_display_format(0));
        assert_eq!(app.browse.grid.as_ref().unwrap().frozen, 1);
    }

    /// Set Encoding: Latin-1 text in a UTF-8 database is shown decoded and
    /// edits are stored in Latin-1 again (as TEXT).
    #[test]
    fn text_encoding_in_browse_data() {
        use crate::text_encoding::TextEncoding;
        use rusqlite::types::Value;
        let ctx = egui::Context::default();
        // 'café' in Latin-1, stored as TEXT without conversion.
        let mut app = test_app(&ctx, "CREATE TABLE e (v TEXT); INSERT INTO e VALUES (CAST(x'636166e9' AS TEXT));");
        app.browse_table("e");
        let value = |app: &mut App| app.browse.grid.as_mut().unwrap().value_at(app.db.as_ref().unwrap(), 0, 0).unwrap();
        assert_eq!(value(&mut app), Value::Text("caf\u{FFFD}".into()), "UTF-8 by default");
        let grid = app.browse.grid.as_mut().unwrap();
        grid.query.encoding = Some(TextEncoding::Latin1);
        grid.reload(app.db.as_ref().unwrap());
        assert_eq!(value(&mut app), Value::Text("café".into()));
        browse::apply_edit(&mut app, 0, 0, Value::Text("crème".into()));
        let (hex, kind): (String, String) = app.db.as_ref().unwrap().connection().query_row("SELECT hex(v), typeof(v) FROM e", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((hex.as_str(), kind.as_str()), ("6372E86D65", "text"));
        assert_eq!(value(&mut app), Value::Text("crème".into()));
        // Characters that Latin-1 cannot store are refused.
        browse::apply_edit(&mut app, 0, 0, Value::Text("5 €".into()));
        assert!(app.message.take().is_some_and(|(_, text, _)| text.contains("cannot be stored")));
        assert_eq!(value(&mut app), Value::Text("crème".into()));
        // The encoding is remembered for the table.
        app.browse_table("e");
        assert_eq!(app.browse.grid.as_ref().unwrap().query.encoding, Some(TextEncoding::Latin1));
    }

    /// Save a project and open it again: database, attached database,
    /// Browse Data settings, SQL tabs and the main tab come back.
    #[test]
    fn project_round_trip() {
        use crate::text_encoding::TextEncoding;
        let dir = crate::test_dir("project");
        let (main, other, project) = (dir.join("main.db"), dir.join("other.db"), dir.join("work.sqbpro"));
        rusqlite::Connection::open(&main).unwrap().execute_batch("CREATE TABLE a (x INTEGER, y TEXT); INSERT INTO a VALUES (1, 'p'), (2, 'q');").unwrap();
        rusqlite::Connection::open(&other).unwrap().execute_batch("CREATE TABLE b (z); INSERT INTO b VALUES (7), (8);").unwrap();
        let ctx = egui::Context::default();
        let mut app = None;
        ctx.run_ui(egui::RawInput::default(), |ui| app = Some(App::new(ui.ctx(), StartOptions { database: Some(main.clone()), ..Default::default() }))).textures_delta.clear();
        let mut app = app.unwrap();
        app.db.as_mut().unwrap().attach(&other, "other").unwrap();
        app.reload_schema();
        app.browse_table("a");
        browse::set_column_format(&mut app, 0, |f| f.display = Some(format::DisplayFormat::HexNumber));
        let grid = app.browse.grid.as_mut().unwrap();
        grid.query.filters[1] = "q".into();
        grid.query.encoding = Some(TextEncoding::Latin1);
        grid.frozen = 1;
        // A second data browser on the attached table, with its own filter;
        // the first one stays the shown one.
        app.new_data_browser();
        app.browse_table("other.b");
        app.browse.grid.as_mut().unwrap().query.filters[0] = "8".into();
        app.switch_data_browser(0);
        app.execute.load_project_tabs(&[crate::project::SqlTabSettings { name: "Mine".into(), text: "SELECT 42;".into(), file: None }], 0, &mut app.message);
        app.tab = MainTab::Execute;
        app.project_file = Some(project.clone());
        let sync = crate::db::PRAGMAS.iter().find(|p| p.name == "synchronous").unwrap();
        app.db.as_mut().unwrap().write_pragma(sync, "1").unwrap();
        app.save_project(false);
        assert!(app.message.is_none() && app.status.starts_with("Project saved"));
        // Close the first window's database before the project is opened again.
        drop(app);

        let mut fresh = None;
        ctx.run_ui(egui::RawInput::default(), |ui| fresh = Some(App::new(ui.ctx(), StartOptions { database: Some(project.clone()), ..Default::default() }))).textures_delta.clear();
        let app = fresh.unwrap();
        assert!(app.message.is_none(), "{:?}", app.message);
        assert_eq!(app.project_file.as_deref(), Some(project.as_path()));
        assert_eq!(app.tab, MainTab::Execute);
        assert!(app.schema.find("other.b").is_some(), "attached again");
        assert_eq!(app.browse.table.as_deref(), Some("a"));
        let grid = app.browse.grid.as_ref().unwrap();
        assert_eq!(grid.query.filters, ["", "q"]);
        assert_eq!((grid.frozen, grid.query.encoding), (1, Some(TextEncoding::Latin1)));
        assert!(grid.has_display_format(0));
        assert_eq!(app.data_browser_titles(), ["a", "other.b"]);
        assert_eq!(app.db.as_ref().unwrap().read_pragma("synchronous").unwrap(), rusqlite::types::Value::Integer(1), "the project's pragma");
        assert_eq!(app.active_browser, 0);
        let second = app.browsers[1].as_ref().unwrap().grid.as_ref().unwrap();
        assert_eq!(second.query.filters, ["8"], "the settings of the second browser");
        let (tabs, _) = app.execute.project_tabs();
        assert_eq!((tabs[0].name.as_str(), tabs[0].text.as_str()), ("Mine", "SELECT 42;"));
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What's This?: the click that ends the mode reaches no widget, and
    /// the issue links carry the versions, percent-encoded.
    #[test]
    fn whats_this_and_issue_links() {
        use eframe::App as _;
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "");
        app.set_whats_this(&ctx, true);
        let button = |pressed| egui::Event::PointerButton { pos: egui::pos2(5.0, 5.0), button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        let mut input = egui::RawInput { events: vec![egui::Event::PointerMoved(egui::pos2(5.0, 5.0)), button(true)], ..Default::default() };
        app.raw_input_hook(&ctx, &mut input);
        assert_eq!(input.events.len(), 1, "the press is swallowed");
        assert!(!app.whats_this);
        let mut input = egui::RawInput { events: vec![button(false)], ..Default::default() };
        app.raw_input_hook(&ctx, &mut input);
        assert!(input.events.is_empty(), "and its release");
        let mut input = egui::RawInput { events: vec![button(true), button(false)], ..Default::default() };
        app.raw_input_hook(&ctx, &mut input);
        assert_eq!(input.events.len(), 2, "later clicks work normally");

        let url = issue_url("bug");
        assert!(url.starts_with("https://github.com/SimonHallefelt/DB_Viewer/issues/new?labels=bug&body=DB%20Viewer%20"));
        assert!(!url.chars().any(char::is_whitespace));
    }

    /// The application icon decodes to a square 256×256 image.
    #[test]
    fn app_icon_decodes() {
        let icon = app_icon().expect("the embedded icon decodes");
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }

    /// Plot dock: dates on the X axis, numbers (also numeric text) on Y1 and
    /// Y2, non-numeric values left out, points sorted by X; the dock draws.
    #[test]
    fn plot_data() {
        let ctx = egui::Context::default();
        let mut app = test_app(
            &ctx,
            "CREATE TABLE p (d TEXT, a, b); INSERT INTO p VALUES ('2024-01-03', 3, 30), ('2024-01-01', '1.5', 10), ('2024-01-02', 'x', 20);",
        );
        app.browse_table("p");
        let grid = app.browse.grid.as_ref().unwrap();
        let mut plot = plot::PlotState::default();
        plot.test_select(&["d", "a", "b"], Some(0), &[(1, false), (2, true)]);
        let (kind, series) = plot.test_data(app.db.as_ref().unwrap(), grid);
        assert_eq!(kind, plot::XKind::DateTime);
        let day = 86_400.0;
        let jan1 = plot::parse_datetime("2024-01-01").unwrap();
        assert_eq!(series[0], ("a".to_owned(), vec![[jan1, 1.5], [jan1 + 2.0 * day, 3.0]]));
        assert_eq!(series[1].1.len(), 3);
        // The dock draws without a panic (first frame and a cached frame).
        app.docks.plot.test_select(&["d", "a", "b"], Some(0), &[(1, false), (2, true)]);
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                plot::plot_dock(&mut app.docks.plot, ui, app.db.as_ref(), app.browse.grid.as_ref(), "browse:p");
            })
            .textures_delta
            .clear();
        }
    }

    /// New Data Browser: tabs with their own table and settings; a tab
    /// shows changes made while it was in the background.
    #[test]
    fn several_data_browsers() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE a (x); INSERT INTO a VALUES (1); CREATE TABLE b (y); INSERT INTO b VALUES (2), (3);");
        app.browse_table("a");
        app.browse.grid.as_mut().unwrap().query.filters[0] = "1".into();
        app.new_data_browser();
        assert_eq!(app.data_browser_titles(), ["a", "a"]);
        assert!(app.browse.grid.as_ref().unwrap().query.filters[0].is_empty(), "own settings");
        app.browse_table("b");
        assert_eq!(app.data_browser_titles(), ["a", "b"]);
        // Rename Data Browser: "&" is stored as "&&".
        app.rename_data_browser(0, "Orders & more");
        assert_eq!(app.data_browser_titles(), ["Orders & more", "b"]);
        assert_eq!(app.data_browser_title(0).as_deref(), Some("Orders & more"));
        assert_eq!(app.browsers[0].as_ref().unwrap().custom_title.as_deref(), Some("Orders && more"));
        app.rename_data_browser(0, " ");
        assert_eq!(app.data_browser_titles(), ["a", "b"], "an empty name shows the table again");
        // A change while browser 1 is in the background.
        app.db.as_mut().unwrap().execute_change("INSERT INTO a VALUES (1)", &[]).unwrap();
        app.switch_data_browser(0);
        assert_eq!(app.browse.table.as_deref(), Some("a"));
        assert_eq!(app.browse.grid.as_ref().unwrap().total_rows, 2, "reloaded, filter kept");
        app.close_data_browser(0);
        assert_eq!(app.data_browser_titles(), ["b"]);
        assert_eq!((app.active_browser, app.browse.table.as_deref()), (0, Some("b")));
        app.close_data_browser(0);
        assert_eq!(app.data_browser_titles(), ["b"], "the last one stays");
    }

    /// Paste: empty fields become NULL; a block that does not fit the
    /// selection is pasted only after the question.
    #[test]
    fn paste_tab_separated() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE p (a, b); INSERT INTO p VALUES (1, 2), (3, 4);");
        app.browse_table("p");
        let value = |app: &mut App, r, c| app.browse.grid.as_mut().unwrap().value_at(app.db.as_ref().unwrap(), r, c);
        let select = |app: &mut App, from, to| {
            let grid = app.browse.grid.as_mut().unwrap();
            grid.anchor = Some(from);
            grid.cursor = Some(to);
        };
        select(&mut app, (0, 0), (0, 1));
        browse::paste_text(&mut app, "x\t\n");
        assert!(app.confirm.is_none(), "the block fits the selection");
        assert_eq!(value(&mut app, 0, 0), Some(rusqlite::types::Value::Text("x".into())));
        assert_eq!(value(&mut app, 0, 1), Some(rusqlite::types::Value::Null), "an empty field is NULL");
        select(&mut app, (1, 0), (1, 0));
        browse::paste_text(&mut app, "5\t6\n7\t8");
        assert!(matches!(app.confirm, Some(Confirm::PasteLarger(_, true))), "asks first");
        assert_eq!(value(&mut app, 1, 0), Some(rusqlite::types::Value::Integer(3)), "nothing pasted yet");
        app.confirm = None;
        browse::paste_confirmed(&mut app, "5\t6\n7\t8");
        // A cell with line breaks copied from DB Viewer is pasted as one
        // value.
        app.db.as_mut().unwrap().connection().execute("UPDATE p SET a = 'one\ntwo' WHERE rowid = 1", []).unwrap();
        app.browse.grid.as_mut().unwrap().reload(app.db.as_ref().unwrap());
        select(&mut app, (0, 0), (0, 0));
        let copied = { let db = app.db.as_ref().unwrap(); app.browse.grid.as_mut().unwrap().copy_selection(db, false) };
        assert_eq!(copied, "one\ntwo");
        select(&mut app, (1, 0), (1, 0));
        browse::paste_text(&mut app, &copied);
        assert!(app.confirm.is_none());
        assert_eq!(value(&mut app, 1, 0), Some(rusqlite::types::Value::Text("one\ntwo".into())));
        // Fewer rows than selected: the question says so.
        select(&mut app, (0, 0), (1, 1));
        browse::paste_text(&mut app, "a\tb");
        assert!(matches!(app.confirm, Some(Confirm::PasteLarger(_, false))));
        app.confirm = None;
        assert_eq!(value(&mut app, 1, 1), Some(rusqlite::types::Value::Integer(6)), "pasted from the selected cell (a number in a column without type); rows that do not exist are left out");
        // Several cells: an empty text stays an empty text, not NULL, and a lone CR stays inside its value.
        app.db.as_mut().unwrap().connection().execute_batch("UPDATE p SET a = '' WHERE rowid = 1; UPDATE p SET b = 'r' || char(13) || 's' WHERE rowid = 1;").unwrap();
        app.browse.grid.as_mut().unwrap().reload(app.db.as_ref().unwrap());
        select(&mut app, (0, 0), (0, 1));
        let copied = { let db = app.db.as_ref().unwrap(); app.browse.grid.as_mut().unwrap().copy_selection(db, false) };
        assert_eq!(copied, "\"\"\t\"r\rs\"\n");
        select(&mut app, (1, 0), (1, 1));
        browse::paste_text(&mut app, &copied);
        assert!(app.confirm.is_none());
        assert_eq!(value(&mut app, 1, 0), Some(rusqlite::types::Value::Text(String::new())));
        assert_eq!(value(&mut app, 1, 1), Some(rusqlite::types::Value::Text("r\rs".into())));
        // Binary data copied from several cells stays binary when it is
        // pasted, not its hex text; other text is pasted
        // as text.
        app.db.as_mut().unwrap().connection().execute_batch("UPDATE p SET a = x'00ff10', b = x'8081' WHERE rowid = 1;").unwrap();
        app.browse.grid.as_mut().unwrap().reload(app.db.as_ref().unwrap());
        select(&mut app, (0, 0), (0, 1));
        let copied = { let db = app.db.as_ref().unwrap(); app.browse.grid.as_mut().unwrap().copy_selection(db, false) };
        select(&mut app, (1, 0), (1, 1));
        browse::paste_text(&mut app, &copied);
        assert_eq!(value(&mut app, 1, 0), Some(rusqlite::types::Value::Blob(vec![0, 0xff, 0x10])));
        assert_eq!(value(&mut app, 1, 1), Some(rusqlite::types::Value::Blob(vec![0x80, 0x81])));
        browse::paste_text(&mut app, &copied.replacen('0', "1", 1));
        assert!(matches!(value(&mut app, 1, 0), Some(rusqlite::types::Value::Text(_))), "changed text is not the copied cells");
    }

    /// Delete on cells of several columns: nothing changes when an empty
    /// text is not valid in one of them (additional feature request 5:
    /// the empty text is not stored in the INTEGER column).
    #[test]
    fn delete_checks_column_types() {
        use rusqlite::types::Value;
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE p (n INTEGER, r REAL NOT NULL, t TEXT, x); INSERT INTO p VALUES (1, 2.5, 'a', 'b');");
        app.browse_table("p");
        let value = |app: &mut App, c| app.browse.grid.as_mut().unwrap().value_at(app.db.as_ref().unwrap(), 0, c);
        let select = |app: &mut App, from, to| {
            let grid = app.browse.grid.as_mut().unwrap();
            grid.anchor = Some(from);
            grid.cursor = Some(to);
        };
        select(&mut app, (0, 0), (0, 3));
        browse::delete_cell_contents(&mut app);
        let (_, message, is_error) = app.message.take().expect("an error is shown");
        assert!(is_error);
        assert!(message.contains("\"r\"") && message.contains("NOT NULL"), "names the NOT NULL column first: {message}");
        assert_eq!(value(&mut app, 0), Some(Value::Integer(1)));
        select(&mut app, (0, 0), (0, 0));
        browse::delete_cell_contents(&mut app);
        let (_, message, _) = app.message.take().expect("an error is shown");
        assert!(message.contains("\"n\""), "names the number column: {message}");
        assert_eq!(value(&mut app, 2), Some(Value::Text("a".into())), "no cell was changed");
        // Text columns and columns without a type can be emptied.
        select(&mut app, (0, 2), (0, 3));
        browse::delete_cell_contents(&mut app);
        assert!(app.message.is_none());
        assert_eq!(value(&mut app, 2), Some(Value::Text(String::new())));
        assert_eq!(value(&mut app, 3), Some(Value::Text(String::new())));
    }

    /// After an edit moves a row (its key or sort value changed), the row
    /// stays selected, so the next edit changes the same record.
    #[test]
    fn edited_row_stays_selected() {
        use rusqlite::types::Value;
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c');");
        app.browse_table("t");
        app.browse.grid.as_mut().unwrap().select_cell(0, 0);
        browse::apply_edit(&mut app, 0, 0, Value::Text("10".into()));
        let cursor = app.browse.grid.as_ref().unwrap().cursor;
        assert_eq!(cursor, Some((2, 0)), "the record with id 10 is now the last row");
        browse::apply_edit(&mut app, 2, 1, Value::Text("changed".into()));
        let name: String = app.db.as_ref().unwrap().connection().query_row("SELECT name FROM t WHERE id = 10", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "changed");
    }

    /// Filters and hidden columns follow their columns by name when the
    /// table's columns change.
    #[test]
    fn table_settings_follow_column_names() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t (a, b, c); INSERT INTO t VALUES (1, 'x', 'y'), (2, 'z', 'w');");
        app.browse_table("t");
        {
            let grid = app.browse.grid.as_mut().unwrap();
            grid.query.filters = vec![String::new(), "x".into(), String::new()];
            grid.hidden = vec![false, false, true];
        }
        app.db.as_mut().unwrap().connection().execute_batch("CREATE TABLE t2 (n, a, b, c); INSERT INTO t2 (a, b, c) SELECT a, b, c FROM t; DROP TABLE t; ALTER TABLE t2 RENAME TO t;").unwrap();
        app.reload_schema();
        app.browse.reload(app.db.as_ref(), &app.schema, 100);
        let grid = app.browse.grid.as_ref().unwrap();
        assert_eq!(grid.columns, ["n", "a", "b", "c"]);
        assert_eq!(grid.query.filters, ["", "", "x", ""]);
        assert_eq!(grid.hidden, [false, false, false, true]);
        assert_eq!(grid.total_rows, 1);
    }

    /// Dropping files: SQL files open in tabs; with an open database the
    /// user chooses between open, attach and import.
    #[test]
    fn dropped_files() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE d (x);");
        let dir = crate::test_dir("drop");
        let (a, b, q) = (dir.join("a.csv"), dir.join("b.csv"), dir.join("q.sql"));
        std::fs::write(&a, "x\n1\n").unwrap();
        std::fs::write(&b, "x\n2\n").unwrap();
        std::fs::write(&q, "SELECT 1;").unwrap();
        app.drop_files(vec![q.clone()]);
        assert!(app.confirm.is_none() && app.tab == MainTab::Execute, "SQL files are opened");
        app.drop_files(vec![a.clone(), b.clone()]);
        assert!(matches!(&app.confirm, Some(Confirm::DroppedFiles(p)) if p.len() == 2));
        app.confirm = None;
        app.import_csv_files(vec![a, b, dir.join("missing.csv")]);
        assert!(matches!(app.dialog, Some(Dialog::ImportCsv(_))), "both files in one import dialog");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Print: the whole table, or only the selected cells, with a limit.
    #[test]
    fn rows_for_print() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE p (a, b, c); INSERT INTO p VALUES (1, 'x', NULL), (2, 'y', 3), (3, 'z', 4);");
        app.browse_table("p");
        let db = app.db.as_ref().unwrap();
        let grid = app.browse.grid.as_mut().unwrap();
        let (headers, rows, total) = grid.rows_for_print(db, 2);
        assert_eq!((headers, total), (vec!["a".to_owned(), "b".into(), "c".into()], 3));
        assert_eq!(rows, [vec!["1".to_owned(), "x".into(), "NULL".into()], vec!["2".into(), "y".into(), "3".into()]]);
        grid.select_cell(1, 1);
        grid.cursor = Some((2, 2));
        let (headers, rows, total) = grid.rows_for_print(db, 100);
        assert_eq!((headers, rows, total), (vec!["b".to_owned(), "c".into()], vec![vec!["y".to_owned(), "3".into()], vec!["z".into(), "4".into()]], 2));
    }

    /// New Record selects the new row where the sort order puts it, clears
    /// filters that hide it, and works for WITHOUT ROWID tables.
    #[test]
    fn new_record_is_selected() {
        let ctx = egui::Context::default();
        let mut app = test_app(
            &ctx,
            "CREATE TABLE n (a INTEGER DEFAULT 5, b TEXT); INSERT INTO n VALUES (1, 'x'), (9, 'y'), (3, 'z');
             CREATE TABLE k (id INTEGER PRIMARY KEY, v) WITHOUT ROWID; INSERT INTO k VALUES (10, 'a'), (20, 'b');",
        );
        let selected = |app: &mut App| {
            let grid = app.browse.grid.as_mut().unwrap();
            let (r, _) = grid.cursor.expect("a cell is selected");
            grid.row(app.db.as_ref().unwrap(), r).map(|row| row.values.clone()).unwrap()
        };
        app.browse_table("n");
        // Sorted by a, descending: the new row (a = 5) is the second one.
        app.browse.grid.as_mut().unwrap().query.sort = vec![(0, crate::db::SortOrder::Descending)];
        browse::new_record(&mut app);
        assert_eq!(app.browse.grid.as_ref().unwrap().cursor, Some((1, 0)));
        assert_eq!(selected(&mut app), [rusqlite::types::Value::Integer(5), rusqlite::types::Value::Null]);

        // A filter that hides the new row is cleared.
        let grid = app.browse.grid.as_mut().unwrap();
        grid.query.filters[1] = "x".into();
        grid.reload(app.db.as_ref().unwrap());
        browse::new_record(&mut app);
        assert!(!app.browse.grid.as_ref().unwrap().has_filters());
        assert_eq!(app.browse.grid.as_ref().unwrap().total_rows, 5);
        assert_eq!(selected(&mut app)[1], rusqlite::types::Value::Null);
        assert!(app.status.contains("filters were cleared"), "{}", app.status);

        app.browse_table("k");
        browse::new_record(&mut app);
        assert_eq!(selected(&mut app), [rusqlite::types::Value::Integer(21), rusqlite::types::Value::Null]);
    }

    /// Paste in the cell context menu: the clipboard text, which arrives a
    /// frame later, is pasted although the menu click took the grid's focus;
    /// without a request (or once it has expired) a paste event is ignored.
    #[test]
    fn paste_from_context_menu() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE p (a TEXT); INSERT INTO p VALUES ('x');");
        app.browse_table("p");
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let mut out = Vec::new();
            ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                let db = app.db.as_ref().unwrap();
                out = app.browse.grid.as_mut().unwrap().show(ui, db, &grid::GridOptions::default());
            })
            .textures_delta
            .clear();
            out.into_iter().filter_map(|e| if let grid::GridEvent::Paste(t) = e { Some(t) } else { None }).collect::<Vec<_>>()
        };
        let paste = || vec![egui::Event::Paste("y".into())];
        assert!(frame(&mut app, paste()).is_empty(), "an unfocused grid ignores pastes");
        app.browse.grid.as_mut().unwrap().request_paste(&ctx);
        assert!(frame(&mut app, vec![]).is_empty());
        assert_eq!(frame(&mut app, paste()), ["y"], "pasted exactly once");
        assert!(frame(&mut app, vec![]).is_empty());

        // A click elsewhere would remove the focus that the paste gave the grid.
        app.browse.grid.as_mut().unwrap().set_focus_for_test(false);
        app.browse.grid.as_mut().unwrap().request_paste(&ctx);
        for _ in 0..12 {
            frame(&mut app, vec![]);
        }
        assert!(frame(&mut app, paste()).is_empty(), "the request expires");
    }

    /// Execute SQL: the editor fills its panel, the framed Results and
    /// Messages sections are drawn, and no part keeps growing from frame
    /// to frame (stacked and side by side).
    #[test]
    fn sql_tab_has_stable_layout() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t (a INTEGER, b TEXT); INSERT INTO t VALUES (1, 'x'), (2, 'y');");
        app.tab = MainTab::Execute;
        app.execute.new_tab_with("Query", "SELECT a, b FROM t;");
        let mut db = app.db.take().unwrap();
        let plan = app.execute.plan(execute::ExecMode::All).unwrap();
        let result = execute::run_plan(&mut db, &plan);
        app.db = Some(db);
        app.execute.apply(result, 100);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0));
        let editor = execute::ExecuteState::editor_id(app.execute.current_tab_id());
        for tiling in [false, true] {
            app.settings.horizontal_tiling = tiling;
            let mut rects = Vec::new();
            for _ in 0..60 {
                ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| execute::show(&mut app, ui)).textures_delta.clear();
                rects.push(ctx.read_response(editor).expect("the editor is drawn").rect);
            }
            let last = *rects.last().unwrap();
            let settled = &rects[rects.len() - 20..];
            assert!(settled.iter().all(|r| (r.height() - last.height()).abs() < 0.5 && (r.width() - last.width()).abs() < 0.5), "the editor keeps changing size (tiling {tiling}): {settled:?}");
            assert!(last.height() > 180.0, "the editor fills its panel (tiling {tiling}): {last:?}");
            assert!(last.bottom() < screen.bottom(), "the editor stays on screen (tiling {tiling}): {last:?}");
        }
        assert_eq!(app.execute.current_grid().map(|g| g.total_rows), Some(2), "the results are shown");
    }

    /// Ctrl+H shows the Find and Replace dialog; Escape closes it.
    #[test]
    fn sql_find_replace_dialog_shows() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "");
        app.tab = MainTab::Execute;
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))), ..Default::default() };
            ctx.run_ui(input, |ui| {
                app.handle_shortcuts(ui.ctx());
                execute::show(app, ui);
            })
            .textures_delta
            .clear();
        };
        let ctrl_h = egui::Event::Key { key: Key::H, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::COMMAND };
        frame(&mut app, vec![ctrl_h]);
        assert!(app.execute.find.dialog);
        frame(&mut app, vec![]);
        let escape = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        frame(&mut app, vec![escape]);
        assert!(!app.execute.find.dialog);
    }

    /// Typing in the SQL editor opens the completion popup; Down and Enter
    /// insert the second suggestion.
    #[test]
    fn sql_auto_completion_by_typing() {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE customers (id INTEGER, cust_no INTEGER);");
        app.tab = MainTab::Execute;
        let key = |k: Key| egui::Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let frame = |app: &mut App, events: Vec<egui::Event>| {
            let input = egui::RawInput { events, screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 800.0))), ..Default::default() };
            ctx.run_ui(input, |ui| execute::show(app, ui)).textures_delta.clear();
        };
        frame(&mut app, vec![]);
        let editor = execute::ExecuteState::editor_id(app.execute.current_tab_id());
        ctx.memory_mut(|m| m.request_focus(editor));
        frame(&mut app, vec![]);
        frame(&mut app, vec![egui::Event::Text("SELECT * FROM cus".into())]);
        assert_eq!(app.execute.completion_items(), Some(vec!["customers".to_owned(), "cust_no".to_owned()]));
        frame(&mut app, vec![key(Key::ArrowDown)]);
        frame(&mut app, vec![key(Key::Enter)]);
        assert_eq!(app.execute.current_text(), "SELECT * FROM cust_no");
        assert!(app.execute.completion_items().is_none());
        // Typing on continues at the end of the inserted word.
        frame(&mut app, vec![egui::Event::Text(" WHERE id".into())]);
        assert_eq!(app.execute.current_text(), "SELECT * FROM cust_no WHERE id");
        // Escape closes the popup without changing the text.
        frame(&mut app, vec![egui::Event::Text(" AND cus".into())]);
        assert!(app.execute.completion_items().is_some());
        frame(&mut app, vec![key(Key::Escape)]);
        assert!(app.execute.completion_items().is_none());
        assert_eq!(app.execute.current_text(), "SELECT * FROM cust_no WHERE id AND cus");

        // A click on a suggestion inserts it.
        frame(&mut app, vec![egui::Event::Text("t".into())]);
        let rect = app.execute.completion_rect().expect("popup drawn");
        let first = rect.center_top() + egui::vec2(0.0, 14.0);
        let button = |pressed| egui::Event::PointerButton { pos: first, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        frame(&mut app, vec![egui::Event::PointerMoved(first)]);
        frame(&mut app, vec![button(true)]);
        frame(&mut app, vec![button(false)]);
        assert_eq!(app.execute.current_text(), "SELECT * FROM cust_no WHERE id AND customers");
        assert!(app.execute.completion_items().is_none());
    }

    /// Every glyph used as an icon in button texts must exist in the bundled fonts;
    /// otherwise egui draws a replacement box.
    #[test]
    fn icons_have_glyphs() {
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let icons = "⏫⏬⏭⏮⏴⏵⏶⏷✖➕➖➡⬅";
        let font = egui::FontId::proportional(14.0);
        let missing: String = icons.chars().filter(|c| !ctx.fonts_mut(|f| f.has_glyph(&font, *c))).collect();
        assert!(missing.is_empty(), "missing glyphs: {missing}");
    }

    /// Regression test: the Edit Table dialog used to grow wider on every
    /// frame once it contained fields, so it expanded without bound.
    #[test]
    fn edit_table_dialog_has_stable_size() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0));
        let input = || egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        // Texture updates are not uploaded anywhere in a headless test.
        let run = |f: &mut dyn FnMut(&egui::Context)| ctx.run_ui(input(), |ui| f(&ui.ctx().clone())).textures_delta.clear();
        let mut app = None;
        run(&mut |ctx| app = Some(App::new(ctx, StartOptions::default())));
        let mut app = app.expect("app is created");
        // Every tab, with constraints in each of them.
        for tab in 0..4 {
            let mut editor = dialogs::TableEditor::new_table();
            for _ in 0..5 {
                editor.add_field();
            }
            editor.add_test_constraints(tab);
            app.dialog = Some(dialogs::Dialog::EditTable(editor));

            let mut widths = Vec::new();
            for _ in 0..60 {
                run(&mut |ctx| dialogs::show(&mut app, ctx));
                let rect = ctx.memory(|m| m.area_rect(egui::Id::unique("dialog_modal")));
                if let Some(r) = rect {
                    widths.push(r.width());
                }
            }
            assert!(app.dialog.is_some(), "dialog stays open (tab {tab})");
            let last = *widths.last().expect("dialog area was laid out");
            assert!(last <= screen.width(), "dialog is wider than the screen on tab {tab}: {last}");
            let settled = &widths[widths.len() - 20..];
            assert!(settled.iter().all(|w| (w - last).abs() < 0.5), "dialog width keeps changing on tab {tab}: {settled:?}");
        }
    }
}

#[cfg(test)]
mod regression_tests;

#[cfg(test)]
mod usability_tests;
