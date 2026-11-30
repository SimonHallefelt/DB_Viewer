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
