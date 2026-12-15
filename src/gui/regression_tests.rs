//! Regression tests of the application: behaviour that once was or easily
//! could be wrong.

use super::*;
use rusqlite::types::Value;

fn test_app(ctx: &egui::Context, setup_sql: &str) -> App {
    let mut app = None;
    ctx.run_ui(egui::RawInput::default(), |ui| app = Some(App::new(ui.ctx(), StartOptions::default()))).textures_delta.clear();
    let mut app = app.expect("app is created");
    app.settings = Settings::default();
    let db = Database::open_in_memory().unwrap();
    db.connection().execute_batch(setup_sql).unwrap();
    app.db = Some(db);
    app.reload_schema();
    app
}

fn grid(app: &mut App) -> &mut grid::DataGrid {
    app.browse.grid.as_mut().expect("a table is shown")
}

fn value(app: &mut App, row: usize, col: usize) -> Option<Value> {
    let db = app.db.as_ref().unwrap();
    app.browse.grid.as_mut().unwrap().value_at(db, row, col)
}

fn reload(app: &mut App) {
    let db = app.db.as_ref().unwrap();
    app.browse.grid.as_mut().unwrap().reload(db);
}

/// Refresh, sorting
/// and Show rowid keep the filters, the sort order and hidden columns.
#[test]
fn refresh_and_sorting_keep_the_view() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a, b, c); INSERT INTO t VALUES (1, 'x', 3), (2, 'y', 2), (3, 'x', 1);");
    app.browse_table("t");
    let g = grid(&mut app);
    g.query.filters = vec![String::new(), "x".into(), String::new()];
    g.query.sort = vec![(2, crate::db::SortOrder::Ascending)];
    g.hidden = vec![true, false, false];
    reload(&mut app);
    assert_eq!(grid(&mut app).total_rows, 2);
    browse::refresh(&mut app);
    let g = grid(&mut app);
    assert_eq!((g.total_rows, g.hidden.clone(), g.query.sort.clone()), (2, vec![true, false, false], vec![(2, crate::db::SortOrder::Ascending)]));
    assert_eq!(value(&mut app, 0, 0), Some(Value::Integer(3)));
    // Hiding a second column, then sorting by another one.
    let g = grid(&mut app);
    g.hidden[1] = true;
    grid::toggle_sort(&mut g.query.sort, 1, false);
    reload(&mut app);
    assert_eq!(grid(&mut app).hidden, [true, true, false]);
    grid(&mut app).show_rowid = true;
    browse::refresh(&mut app);
    let g = grid(&mut app);
    assert!(g.show_rowid);
    assert_eq!(g.query.filters[1], "x");
}

/// Refresh shows schema changes made by
/// another program (here: on the connection, outside DB Viewer's view).
#[test]
fn refresh_reads_schema_changes() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a); CREATE TABLE u(x); INSERT INTO t VALUES (1);");
    app.browse_table("t");
    grid(&mut app).query.filters = vec!["1".into()];
    reload(&mut app);
    app.db.as_ref().unwrap().connection().execute_batch("ALTER TABLE t ADD COLUMN b DEFAULT 'new';").unwrap();
    browse::refresh(&mut app);
    let g = grid(&mut app);
    assert_eq!(g.columns, ["a", "b"]);
    assert_eq!(g.query.filters[0], "1", "the filter stays with its column");
    assert_eq!(value(&mut app, 0, 1), Some(Value::Text("new".into())));
    app.db.as_ref().unwrap().connection().execute_batch("DROP TABLE t;").unwrap();
    browse::refresh(&mut app);
    assert_eq!(app.browse.table.as_deref(), Some("u"), "another table is shown");
}

/// Two data browsers of the same table keep their own
/// filters.
#[test]
fn filters_per_data_browser() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a); INSERT INTO t VALUES (1), (2), (3);");
    app.browse_table("t");
    grid(&mut app).query.filters = vec!["1".into()];
    reload(&mut app);
    app.new_data_browser();
    assert_eq!(app.browse.table.as_deref(), Some("t"));
    grid(&mut app).query.filters = vec!["2".into()];
    reload(&mut app);
    app.switch_data_browser(0);
    assert_eq!(grid(&mut app).query.filters, ["1"]);
    app.switch_data_browser(1);
    assert_eq!(grid(&mut app).query.filters, ["2"]);
}

/// Copying with headers changes nothing; closing the
/// database clears the status bar, the cell editor and the table.
#[test]
fn copy_and_close() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a, b); INSERT INTO t VALUES (1, 2), (3, 4);");
    app.browse_table("t");
    let g = grid(&mut app);
    g.anchor = Some((0, 0));
    g.cursor = Some((1, 1));
    let db = app.db.as_ref().unwrap();
    let copied = app.browse.grid.as_mut().unwrap().copy_selection(db, true);
    assert_eq!(copied, "a\tb\n1\t2\n3\t4\n");
    assert!(!app.is_dirty());
    app.status = browse::selection_summary(app.browse.grid.as_mut().unwrap(), app.db.as_ref().unwrap(), 1000);
    assert!(!app.status.is_empty());
    app.close_database();
    assert!(app.status.is_empty() && app.browse.grid.is_none());
}

/// A BLOB with NUL bytes is shown in Binary mode, also when
/// the rest is text; one without them in Text mode.
#[test]
fn binary_detection_in_the_cell_editor() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE b(v); INSERT INTO b VALUES (CAST('ab' || char(0) || 'c' AS BLOB)), (CAST('plain' AS BLOB));");
    app.browse_table("b");
    grid(&mut app).select_cell(0, 0);
    app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    assert_eq!(app.docks.cell.test_state().0, docks::CellMode::Binary);
    grid(&mut app).select_cell(1, 0);
    app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    assert_eq!(app.docks.cell.test_state().0, docks::CellMode::Text);
}

/// The word wrap of the cell editor is kept in the
/// settings (also from imported INI settings) and applied when preferences
/// change.
#[test]
fn cell_editor_word_wrap_setting() {
    let mut s = Settings { editor_word_wrap: false, ..Settings::default() };
    assert!(!Settings::parse(&s.to_text()).editor_word_wrap);
    s.editor_word_wrap = true;
    assert!(Settings::parse(&s.to_text()).editor_word_wrap);
    assert_eq!(crate::config::ini_setting("databrowser", "editor_word_wrap", "false"), Some(("editor_word_wrap", "false".into())));
}

/// Refresh after another program replaced the database file (a
/// new file renamed over it) shows the new file's data. Windows does not
/// let another program replace a file that is open, so this is Unix only.
#[cfg(unix)]
#[test]
fn refresh_after_the_file_was_replaced() {
    let dir = crate::test_dir("replaced");
    let path = dir.join("db.sqlite");
    rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE t(v); INSERT INTO t VALUES ('old');").unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "");
    app.open_path(&path, false);
    app.browse_table("t");
    assert_eq!(value(&mut app, 0, 0), Some(Value::Text("old".into())));
    let new = dir.join("new.sqlite");
    rusqlite::Connection::open(&new).unwrap().execute_batch("CREATE TABLE t(v); INSERT INTO t VALUES ('new');").unwrap();
    std::fs::rename(&new, &path).unwrap();
    assert!(app.db.as_ref().unwrap().file_was_replaced());
    browse::refresh(&mut app);
    assert_eq!(app.browse.table.as_deref(), Some("t"));
    assert_eq!(value(&mut app, 0, 0), Some(Value::Text("new".into())));
    assert!(!app.db.as_ref().unwrap().file_was_replaced());
    app.close_database();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A new, empty database shows no table in Browse Data; once its first
/// table is created, Browse Data shows that table.
#[test]
fn first_table_of_a_new_database_is_browsed() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "");
    app.browse.reload(app.db.as_ref(), &app.schema, app.settings.prefetch_size);
    assert_eq!(app.browse.table, None);
    app.db.as_ref().unwrap().connection().execute_batch("CREATE TABLE first(a); INSERT INTO first VALUES (1);").unwrap();
    app.reload_schema();
    app.browse.reload(app.db.as_ref(), &app.schema, app.settings.prefetch_size);
    assert_eq!(app.browse.table.as_deref(), Some("first"));
    assert_eq!(value(&mut app, 0, 0), Some(Value::Integer(1)));
}

/// Stands for the lock icon among the texts that [`Window`] finds.
const LOCK: &str = "[lock]";

/// Draws Browse Data with the docks in a window and clicks in it like a
/// user.
struct Window {
    ctx: egui::Context,
    time: f64,
}

impl Window {
    fn new(app: &mut App, ctx: &egui::Context) -> Self {
        app.settings.toolbar_styles = [crate::config::ToolbarStyle::TextOnly; 5];
        theme::apply(ctx, &app.settings);
        app.tab = MainTab::Browse;
        Window { ctx: ctx.clone(), time: 0.0 }
    }

    /// One frame; returns the texts drawn and their positions.
    fn frame(&mut self, app: &mut App, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        self.time += 0.5;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 800.0));
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(self.time), events, ..Default::default() };
        let mut out = self.ctx.run_ui(input, |ui| {
            app.dock_panel(ui);
            egui::CentralPanel::default().show(ui, |ui| browse::show(app, ui));
        });
        out.textures_delta.clear();
        let lock = match super::icons::image(&self.ctx, super::icons::Icon::Lock).source(&self.ctx) {
            egui::ImageSource::Texture(texture) => texture.id,
            _ => unreachable!("icons are textures"),
        };
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.brush.as_ref().is_some_and(|b| b.fill_texture_id == lock) => Some((LOCK.to_owned(), r.rect.center())),
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + egui::vec2(3.0, 5.0))),
                _ => None,
            })
            .collect()
    }

    fn texts(&mut self, app: &mut App) -> Vec<(String, egui::Pos2)> {
        for _ in 0..3 {
            self.frame(app, Vec::new());
        }
        self.frame(app, Vec::new())
    }

    fn shows(&mut self, app: &mut App, text: &str) -> bool {
        self.texts(app).iter().any(|(t, _)| t.contains(text))
    }

    /// Click the text (the first one that is exactly this).
    fn click(&mut self, app: &mut App, text: &str, times: usize) {
        let texts = self.texts(app);
        let pos = texts.iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("no \"{text}\" in {texts:?}")).1;
        self.click_at(app, pos, times);
    }

    /// Where the lock beside the table selector is, if there is one.
    fn table_lock(&mut self, app: &mut App) -> Option<egui::Pos2> {
        let texts = self.texts(app);
        let row = texts.iter().find(|(t, _)| t == "Table:").expect("the table selector").1.y;
        texts.iter().find(|(t, pos)| t == LOCK && (pos.y - row).abs() < 12.0).map(|(_, pos)| *pos)
    }

    fn click_at(&mut self, app: &mut App, pos: egui::Pos2, times: usize) {
        self.frame(app, vec![egui::Event::PointerMoved(pos)]);
        for _ in 0..times {
            // Fast enough for a double-click.
            self.time -= 0.45;
            for pressed in [true, false] {
                self.time -= 0.45;
                self.frame(app, vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
            }
        }
        self.texts(app);
    }
}

fn names(app: &App) -> Vec<String> {
    app.db.as_ref().unwrap().connection().prepare("SELECT name FROM t ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
}

/// After sorting or filtering, Apply in the Edit Database Cell dock wrote to
/// the record that had taken the place of the one shown there. The whole way
/// a user goes: select a cell, sort with the column title, edit, Apply.
#[test]
fn apply_after_sorting_changes_the_record_shown() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'anna'), (2, 'bo'), (3, 'cilla');");
    app.browse_table("t");
    let mut window = Window::new(&mut app, &ctx);
    window.click(&mut app, "bo", 1);
    assert_eq!(app.docks.cell.key, [Value::Integer(2)]);
    // Descending by name: "cilla" comes first.
    window.click(&mut app, "name", 1);
    window.click(&mut app, "name ⏶", 1);
    assert_eq!(value(&mut app, 0, 1), Some(Value::Text("cilla".into())));
    assert_eq!(grid(&mut app).cursor, Some((0, 1)));
    assert_eq!(app.docks.cell.key, [Value::Integer(3)], "the dock shows the selected record");
    app.docks.cell.test_edit("changed");
    window.click(&mut app, "Apply", 1);
    assert_eq!(names(&app), ["anna", "bo", "changed"]);

    // The same with a filter.
    window.click(&mut app, "changed", 1);
    grid(&mut app).query.filters[1] = "b".into();
    browse::reload_changed_query(&mut app);
    assert_eq!(app.docks.cell.key, [Value::Integer(2)]);
    app.docks.cell.test_edit("bosse");
    window.click(&mut app, "Apply", 1);
    assert_eq!(names(&app), ["anna", "bosse", "changed"]);
}

/// Apply finds the record by its key, also when the rows moved without the
/// dock being told (for example by a kind of reload added later).
#[test]
fn apply_finds_the_record_by_its_key() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'anna'), (2, 'bo'), (3, 'cilla');");
    app.browse_table("t");
    grid(&mut app).select_cell(0, 1);
    app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    grid(&mut app).query.sort = vec![(0, crate::db::SortOrder::Descending)];
    reload(&mut app);
    browse::apply_from_dock(&mut app, Value::Text("eva".into()));
    assert_eq!(names(&app), ["eva", "bo", "cilla"]);
    // The record is not shown any more, or another table is.
    grid(&mut app).select_cell(2, 1);
    app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    grid(&mut app).query.filters = vec![String::new(), "cilla".into()];
    reload(&mut app);
    browse::apply_from_dock(&mut app, Value::Text("eva 2".into()));
    assert_eq!(names(&app), ["eva 2", "bo", "cilla"]);
    app.db.as_ref().unwrap().connection().execute_batch("CREATE TABLE u(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO u VALUES (1, 'other'), (2, 'other');").unwrap();
    grid(&mut app).select_cell(0, 1);
    app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    app.reload_schema();
    app.browse_table("u");
    browse::apply_from_dock(&mut app, Value::Text("wrong".into()));
    let n: i64 = app.db.as_ref().unwrap().connection().query_row("SELECT count(*) FROM u WHERE name = 'other'", [], |r| r.get(0)).unwrap();
    assert_eq!((n, names(&app).contains(&"wrong".to_owned())), (2, false));
}

/// Read-only data is marked with the reason, trying to change it draws
/// attention to that, and a database opened read-only can be opened for
/// editing from there.
#[test]
fn read_only_data_says_why() {
    use browse::ReadOnlyReason;
    let dir = crate::test_dir("read_only_notice");
    let path = dir.join("ro.db");
    Database::create(&path).unwrap().connection().execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'anna'); CREATE VIEW v AS SELECT * FROM t; CREATE VIEW w AS SELECT * FROM t; CREATE TRIGGER wt INSTEAD OF UPDATE ON w BEGIN SELECT 1; END;").unwrap();
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "");
    app.open_path(&path, true);
    app.browse_table("t");
    let mut window = Window::new(&mut app, &ctx);
    assert_eq!(browse::read_only_reason(&app), Some(ReadOnlyReason::Opened));
    assert!(window.shows(&mut app, "Read only") && window.shows(&mut app, "was opened read-only"));
    assert!(app.browse.edit_refused.is_none());
    window.click(&mut app, "anna", 2);
    assert!(app.browse.edit_refused.is_some(), "a double-click to edit highlights the notice");

    window.click(&mut app, "Open for Editing", 1);
    assert_eq!((browse::read_only_reason(&app), app.browse.table.as_deref()), (None, Some("t")));
    assert!(!window.shows(&mut app, "Read only"));
    window.click(&mut app, "anna", 2);
    assert!(app.browse.edit_refused.is_none());

    app.browse_table("v");
    assert_eq!(browse::read_only_reason(&app), Some(ReadOnlyReason::View(false)));
    assert!(window.shows(&mut app, "This is a view"));
    app.browse_table("w");
    assert_eq!(browse::read_only_reason(&app), Some(ReadOnlyReason::View(true)));
    assert!(window.shows(&mut app, "Unlock view editing"));
    app.browse.unlocked.insert("w".into(), "id".into());
    app.browse_table("w");
    assert_eq!(browse::read_only_reason(&app), None);

    // A file that cannot be written to, opened normally and attached.
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    let writable = permissions.clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    // (The administrator can write to it anyway.)
    if std::fs::OpenOptions::new().append(true).open(&path).is_err() {
        app.open_path(&path, false);
        app.browse_table("t");
        let shown = path.display().to_string();
        assert_eq!(browse::read_only_reason(&app), Some(ReadOnlyReason::File(shown.clone(), true)));
        assert!(!app.is_writable() && window.shows(&mut app, "cannot be written to") && window.shows(&mut app, "Save Database As…"));
        let other = dir.join("other.db");
        drop(Database::create(&other).unwrap());
        app.open_path(&other, false);
        app.db.as_mut().unwrap().attach(&path, "att").unwrap();
        app.reload_schema();
        app.browse_table("att.t");
        assert!(matches!(browse::read_only_reason(&app), Some(ReadOnlyReason::File(_, false))));
        assert!(app.is_writable());
    }
    app.close_database();
    std::fs::set_permissions(&path, writable).unwrap();
    std::fs::remove_dir_all(dir).ok();
}

/// A file dialog must not stop the window: the desktop calls a program that
/// does not answer "not responding" while the user looks for a file.
#[test]
fn file_dialogs_do_not_block_the_window() {
    use file_dialog::tests::{answer_with, finish};
    let dir = crate::test_dir("file_dialogs");
    let (path, other) = (dir.join("a.db"), dir.join("b.db"));
    for p in [&path, &other] {
        Database::create(p).unwrap().connection().execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'anna');").unwrap();
    }
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "");
    app.db = None;
    // The dialog stays open until the test chooses a file.
    let (choose, chosen) = std::sync::mpsc::channel::<Option<Vec<PathBuf>>>();
    answer_with(move || chosen.recv().unwrap());
    let start = std::time::Instant::now();
    app.perform(PendingAction::OpenDialog { read_only: false });
    assert!(start.elapsed().as_millis() < 1_000 && file_dialog::is_open());
    for _ in 0..5 {
        file_dialog::poll(&mut app);
        let out = ctx.run_ui(egui::RawInput::default(), |ui| app.file_dialog_window(ui.ctx()));
        let repaint = out.viewport_output.values().map(|v| v.repaint_delay).min().unwrap();
        assert!(repaint <= std::time::Duration::from_millis(100), "the window looks for the answer again");
        let mut out = out;
        out.textures_delta.clear();
    }
    assert!(app.db.is_none() && file_dialog::is_open());
    // Only one dialog at a time.
    app.perform(PendingAction::NewDatabase);
    choose.send(Some(vec![path.clone()])).unwrap();
    finish(&mut app);
    assert_eq!(app.db.as_ref().unwrap().path(), path);

    // Cancelled, and given up: nothing changes.
    answer_with(|| None);
    app.perform(PendingAction::OpenDialog { read_only: false });
    finish(&mut app);
    let late = other.clone();
    answer_with(move || Some(vec![late]));
    app.perform(PendingAction::OpenDialog { read_only: false });
    file_dialog::give_up();
    std::thread::sleep(std::time::Duration::from_millis(20));
    file_dialog::poll(&mut app);
    assert_eq!(app.db.as_ref().unwrap().path(), path);

    // Import into a cell goes to the cell the dock shows.
    app.browse_table("t");
    grid(&mut app).select_cell(0, 1);
    app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    let text = dir.join("text.txt");
    std::fs::write(&text, "from a file").unwrap();
    answer_with(move || Some(vec![text]));
    let mut window = Window::new(&mut app, &ctx);
    window.click(&mut app, "Import…", 1);
    finish(&mut app);
    assert_eq!(names(&app), ["from a file"]);

    // Export: the dialog closes when the file was written, and shows the
    // error otherwise.
    let (bad, good) = (dir.join("missing").join("t.csv"), dir.join("t.csv"));
    for (file, closes) in [(bad, false), (good.clone(), true)] {
        app.dialog = Some(Dialog::Export(dialogs::Export::new(dialogs::ExportKind::Csv, &app.schema, Some("t"))));
        answer_with(move || Some(vec![file]));
        let Some(Dialog::Export(export)) = &app.dialog else { unreachable!() };
        export.start(&app);
        finish(&mut app);
        assert_eq!(app.dialog.is_none(), closes);
    }
    assert!(std::fs::read_to_string(&good).unwrap().contains("from a file"));
    app.revert_changes();
    drop(app);
    std::fs::remove_dir_all(dir).ok();
}

/// "Save" before closing: the database or tab is only closed once it really
/// was saved, not when the file dialog was cancelled or saving failed.
#[test]
fn closing_waits_for_the_file_dialog() {
    use file_dialog::tests::{answer_with, finish};
    let dir = crate::test_dir("close_and_save");
    let path = dir.join("saved.db");
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'anna');");
    answer_with(|| None);
    app.save_database_as(Some(PendingAction::CloseDatabase));
    assert!(app.db.is_some(), "nothing is closed while the dialog is open");
    finish(&mut app);
    assert!(app.db.as_ref().is_some_and(Database::is_in_memory), "cancelled");
    let missing = dir.join("missing").join("x.db");
    answer_with(move || Some(vec![missing]));
    app.save_database_as(Some(PendingAction::CloseDatabase));
    finish(&mut app);
    assert!(app.db.as_ref().is_some_and(Database::is_in_memory) && app.message.take().is_some(), "could not be saved");
    let to = path.clone();
    answer_with(move || Some(vec![to]));
    app.save_database_as(Some(PendingAction::CloseDatabase));
    finish(&mut app);
    assert!(app.db.is_none(), "saved and closed");

    // An SQL tab that is kept in a project.
    app.open_path(&path, false);
    assert_eq!(names(&app), ["anna"]);
    let project = dir.join("p.sqbpro");
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    for (answer, saved) in [(None, false), (Some(vec![project.clone()]), true)] {
        let flag = closed.clone();
        answer_with(move || answer);
        app.save_project_then(false, move |_| flag.set(true));
        assert!(!closed.get());
        finish(&mut app);
        assert_eq!((closed.get(), project.is_file()), (saved, saved));
    }
    drop(app);
    std::fs::remove_dir_all(dir).ok();
}

/// The notice above read-only data can be closed; the lock next to the table
/// stays and shows it again, as does trying to change the data.
#[test]
fn read_only_notice_can_be_closed() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(id INTEGER PRIMARY KEY, name TEXT); INSERT INTO t VALUES (1, 'anna'); CREATE VIEW v AS SELECT * FROM t;");
    app.browse_table("t");
    let mut window = Window::new(&mut app, &ctx);
    assert!(!window.shows(&mut app, LOCK), "a table that can be edited has no lock");
    app.browse_table("v");
    assert!(window.shows(&mut app, "This is a view"));
    window.click(&mut app, "✖", 1);
    assert!(!window.shows(&mut app, "This is a view") );
    let lock = window.table_lock(&mut app).expect("the lock stays");
    window.click_at(&mut app, lock, 1);
    assert!(window.shows(&mut app, "This is a view"));
    window.click(&mut app, "✖", 1);
    window.click(&mut app, "anna", 2);
    assert!(window.shows(&mut app, "This is a view"));
}
