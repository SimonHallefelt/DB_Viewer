//! Regression tests through the library interface: mistakes that are easy
//! to make in a program like this one, kept so that DB Viewer stays free
//! of them.

use db_viewer::db::{Database, PRAGMAS};
use rusqlite::types::Value;

/// A table `t(id INTEGER PRIMARY KEY, a TEXT, b INT)` with an index on `b`
/// and two rows, written to the database.
fn sample() -> Database {
    let mut db = Database::open_in_memory().unwrap();
    db.execute_change_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, a TEXT, b INT); CREATE INDEX ib ON t(b); INSERT INTO t VALUES (1, 'x', 2), (2, 'y', 3);").unwrap();
    db.write_changes().unwrap();
    db
}

fn copy(columns: &[&str]) -> Vec<(String, String)> {
    columns.iter().map(|c| (c.to_string(), c.to_string())).collect()
}

fn set_a(db: &mut Database, text: &str) {
    db.update_cell("main", "t", &["id".into()], &[Value::Integer(1)], "a", Value::Text(text.into())).unwrap();
}

/// An empty folder inside the project's `test_db/` folder.
fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("test_db").join(format!("tmp_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// "no such savepoint" when writing after Modify Table, and
/// editing and undoing afterwards.
#[test]
fn edits_after_modify_table_and_write() {
    let mut db = sample();
    set_a(&mut db, "z");
    db.arm_undo("Modify table");
    db.atomic(|db| db.rebuild_table("main", "t", "(id INTEGER PRIMARY KEY, a TEXT, b INT, c TEXT)", &copy(&["id", "a", "b"]), &[], "main")).unwrap();
    db.write_changes().unwrap();
    db.arm_undo("Edit");
    set_a(&mut db, "w");
    db.undo().unwrap();
    set_a(&mut db, "v");
    db.write_changes().unwrap();
    let a: String = db.connection().query_row("SELECT a FROM t WHERE id = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(a, "v");
}

/// Removing an indexed column drops its index.
#[test]
fn removing_an_indexed_column() {
    let mut db = sample();
    let dropped = db.atomic(|db| db.rebuild_table("main", "t", "(id INTEGER PRIMARY KEY, a TEXT)", &copy(&["id", "a"]), &["b".into()], "main")).unwrap();
    assert_eq!(dropped, ["ib"]);
    db.write_changes().unwrap();
}

/// Removing a column of a primary key of two columns.
#[test]
fn removing_a_primary_key_column() {
    let mut db = Database::open_in_memory().unwrap();
    db.execute_change_batch("CREATE TABLE k(a INT, b INT, c TEXT, PRIMARY KEY(a, b));").unwrap();
    db.write_changes().unwrap();
    db.atomic(|db| db.rebuild_table("main", "k", "(a INT, c TEXT, PRIMARY KEY(a))", &copy(&["a", "c"]), &["b".into()], "main")).unwrap();
    db.write_changes().unwrap();
}

/// DELETE FROM a table of an attached database; ALTER TABLE
/// RENAME in Execute SQL.
#[test]
fn statements_on_attached_tables_and_renames() {
    let dir = test_dir("candidates_attach");
    let other = dir.join("other.db");
    rusqlite::Connection::open(&other).unwrap().execute_batch("CREATE TABLE x(v); INSERT INTO x VALUES (1), (2);").unwrap();
    let mut db = sample();
    db.attach(&other, "o").unwrap();
    db.execute_user_statement("DELETE FROM o.x WHERE v = 1", 100).unwrap();
    db.write_changes().unwrap();
    let n: i64 = db.connection().query_row("SELECT count(*) FROM o.x", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
    db.execute_user_statement("ALTER TABLE t RENAME TO t2", 100).unwrap();
    db.write_changes().unwrap();
    db.detach("o").unwrap();
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Large values of user_version in Edit Pragmas.
#[test]
fn large_user_version() {
    let mut db = sample();
    let def = PRAGMAS.iter().find(|p| p.name == "user_version").unwrap();
    db.write_pragma(def, "2000000000").unwrap();
    assert_eq!(db.read_pragma("user_version").unwrap(), Value::Integer(2_000_000_000));
}

/// With deferred foreign keys, Write Changes fails while a key
/// is broken, and works once it is fixed.
#[test]
fn deferred_foreign_keys() {
    let mut db = Database::open_in_memory().unwrap();
    db.connection()
        .execute_batch("PRAGMA foreign_keys = 1; CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE c(pid REFERENCES p(id) DEFERRABLE INITIALLY DEFERRED);")
        .unwrap();
    db.execute_user_statement("INSERT INTO c VALUES (5)", 10).unwrap();
    assert!(db.write_changes().is_err());
    assert!(db.is_dirty(), "the changes are kept");
    db.execute_user_statement("INSERT INTO p VALUES (5)", 10).unwrap();
    db.write_changes().unwrap();
    assert!(!db.is_dirty());
}

fn keys(n: i64) -> Vec<Value> {
    vec![Value::Integer(n)]
}

/// Deleting a row that other rows refer to fails as a whole and the
/// row stays; changing a key that others refer to with ON UPDATE
/// CASCADE changes them too.
#[test]
fn foreign_keys_when_editing() {
    let mut db = Database::open_in_memory().unwrap();
    db.connection()
        .execute_batch(
            "PRAGMA foreign_keys = 1;
             CREATE TABLE p(id INTEGER PRIMARY KEY);
             CREATE TABLE c(pid REFERENCES p(id) ON UPDATE CASCADE);
             INSERT INTO p VALUES (1), (2); INSERT INTO c VALUES (2);",
        )
        .unwrap();
    let key = vec!["id".to_string()];
    assert!(db.delete_rows("main", "p", &key, &[keys(1), keys(2)]).is_err());
    let n: i64 = db.connection().query_row("SELECT count(*) FROM p", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 2, "no row was deleted");
    db.update_cell("main", "p", &key, &keys(2), "id", Value::Integer(7)).unwrap();
    let pid: i64 = db.connection().query_row("SELECT pid FROM c", [], |r| r.get(0)).unwrap();
    assert_eq!(pid, 7);
}

/// A New Record that breaks a UNIQUE constraint gives an error and
/// leaves the database usable; emptying an INTEGER PRIMARY KEY gives
/// a clear message.
#[test]
fn constraint_errors_when_editing() {
    let mut db = Database::open_in_memory().unwrap();
    db.connection().execute_batch("CREATE TABLE u(id INTEGER PRIMARY KEY, code TEXT NOT NULL UNIQUE DEFAULT 'a');").unwrap();
    db.insert_default_row("main", "u").unwrap();
    assert!(db.insert_default_row("main", "u").is_err());
    let e = db.update_cell("main", "u", &["id".into()], &keys(1), "id", Value::Text(String::new())).unwrap_err();
    assert!(e.to_string().contains("only take numbers"), "{e}");
    db.write_changes().unwrap();
    let n: i64 = db.connection().query_row("SELECT count(*) FROM u", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

/// A view with INSTEAD OF triggers can be edited when it is
/// unlocked (its key column chosen); an empty one can be browsed.
#[test]
fn editing_views_with_instead_of_triggers() {
    use db_viewer::db::{DataQuery, DataSource};
    let mut db = Database::open_in_memory().unwrap();
    db.connection()
        .execute_batch(
            "CREATE TABLE t(id INTEGER PRIMARY KEY, a);
             CREATE VIEW v AS SELECT id, a FROM t;
             CREATE TRIGGER vu INSTEAD OF UPDATE ON v BEGIN UPDATE t SET a = NEW.a WHERE id = OLD.id; END;",
        )
        .unwrap();
    let cols = vec!["id".to_string(), "a".to_string()];
    let q = DataQuery::new(DataSource::Table { schema: "main".into(), name: "v".into(), columns: cols.clone(), key_columns: Some(vec!["id".into()]) });
    assert_eq!(db.count_rows(&q, &cols).unwrap(), 0);
    assert!(db.fetch_rows(&q, &cols, 0, 10).unwrap().is_empty());
    db.execute_change("INSERT INTO t VALUES (1, 'old')", &[]).unwrap();
    db.update_cell("main", "v", &["id".into()], &keys(1), "a", Value::Text("new".into())).unwrap();
    let a: String = db.connection().query_row("SELECT a FROM t", [], |r| r.get(0)).unwrap();
    assert_eq!(a, "new");
}

/// Rows of FTS5 tables are shown and can be edited by rowid.
#[test]
fn fts5_tables() {
    let mut db = Database::open_in_memory().unwrap();
    db.connection().execute_batch("CREATE VIRTUAL TABLE f USING fts5(body); INSERT INTO f VALUES ('hello world');").unwrap();
    let schema = db.schema().unwrap();
    let source = db.browse_source(&schema, "f").expect("FTS5 tables can be browsed");
    let q = db_viewer::db::DataQuery::new(source.clone());
    let cols = db.source_columns(&source).unwrap();
    let rows = db.fetch_rows(&q, &cols, 0, 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert!(q.is_editable());
    let db_viewer::db::DataSource::Table { key_columns: Some(key), .. } = &source else { unreachable!() };
    db.update_cell("main", "f", key, &rows[0].key, "body", Value::Text("changed".into())).unwrap();
    let n: i64 = db.connection().query_row("SELECT count(*) FROM f WHERE f MATCH 'changed'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

/// Set as NULL on a selection of several cells.
#[test]
fn set_null_on_several_cells() {
    let mut db = sample();
    let updates: Vec<(Vec<Value>, String, Value)> = [1, 2].iter().flat_map(|k| ["a", "b"].map(|c| (keys(*k), c.to_string(), Value::Null))).collect();
    assert_eq!(db.update_cells("main", "t", &["id".into()], &updates).unwrap(), 4);
    let n: i64 = db.connection().query_row("SELECT count(*) FROM t WHERE a IS NULL AND b IS NULL", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 2);
}

/// The same file attached twice; a table of one of them is rebuilt.
#[test]
fn same_file_attached_twice() {
    let dir = test_dir("candidates_twice");
    let file = dir.join("twice.db");
    rusqlite::Connection::open(&file).unwrap().execute_batch("CREATE TABLE x(v INT); INSERT INTO x VALUES (1);").unwrap();
    let mut db = sample();
    db.attach(&file, "one").unwrap();
    db.attach(&file, "two").unwrap();
    db.atomic(|db| db.rebuild_table("two", "x", "(v TEXT)", &copy(&["v"]), &[], "two")).unwrap();
    db.write_changes().unwrap();
    let sql: String = db.connection().query_row("SELECT sql FROM one.sqlite_master WHERE name = 'x'", [], |r| r.get(0)).unwrap();
    assert!(sql.contains("v TEXT"), "{sql}");
    let n: i64 = db.connection().query_row("SELECT count(*) FROM one.x", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Scripts with triggers (WHEN, CASE … END inside BEGIN …
/// END) are split into the right statements; a large script
/// with BEGIN TRANSACTION … COMMIT runs.
#[test]
fn scripts_with_triggers_and_transactions() {
    let script = "BEGIN TRANSACTION;
        CREATE TABLE x(a, b); CREATE TABLE y(v);
        CREATE TRIGGER tr AFTER INSERT ON x WHEN new.a > 0 BEGIN
            UPDATE x SET b = CASE WHEN new.a > 5 THEN 'big' ELSE 'small; or not' END WHERE rowid = new.rowid;
            INSERT INTO y VALUES (new.a);
        END;
        INSERT INTO x(a) VALUES (1), (9);
        COMMIT;
        SELECT count(*) FROM y;";
    let ranges = db_viewer::sql::split_statements(script);
    assert_eq!(ranges.len(), 7);
    assert!(script[ranges[3].clone()].trim_end().ends_with("END"));
    let mut db = Database::open_in_memory().unwrap();
    for r in &ranges {
        db.execute_user_statement(&script[r.clone()], 100).unwrap();
    }
    db.write_changes().unwrap();
    let rows: Vec<String> = db.connection().prepare("SELECT b FROM x ORDER BY a").unwrap().query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
    assert_eq!(rows, ["small; or not", "big"]);
}

/// A double-quoted text in LIKE is taken as a string when no
/// column has that name (SQLite's rule for double-quoted strings).
#[test]
fn double_quoted_text_in_like() {
    let mut db = sample();
    assert!(db.execute_user_statement("SELECT * FROM t WHERE a LIKE \"x%\"", 10).is_ok());
    let n: i64 = db.connection().query_row("SELECT count(*) FROM t WHERE a LIKE \"x%\"", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);
}

/// A backslash is no escape character in SQL strings and names, so
/// `ESCAPE '\'` and `"\"` end where they should (highlighting, splitting).
#[test]
fn backslashes_in_strings() {
    use db_viewer::sql::{tokenize, TokenKind};
    let sql = r#"SELECT * FROM t WHERE a LIKE 'x\%' ESCAPE '\' OR "\" = 1; SELECT 2"#;
    let kinds: Vec<(TokenKind, &str)> = tokenize(sql).into_iter().filter(|t| t.kind != TokenKind::Whitespace).map(|t| (t.kind, &sql[t.range])).collect();
    assert!(kinds.contains(&(TokenKind::String, r"'\'")));
    assert!(kinds.contains(&(TokenKind::QuotedIdent, r#""\""#)));
    assert_eq!(db_viewer::sql::split_statements(sql).len(), 2);
}

// Duplicate Record, filters, paste and exports.

/// Duplicate Record in a WITHOUT ROWID table with a key of two
/// columns, and in tables with UNIQUE columns (which are not copied).
#[test]
fn duplicate_record_with_composite_keys_and_unique_columns() {
    let mut db = Database::open_in_memory().unwrap();
    db.execute_change_batch(
        "CREATE TABLE w(a INT, b INT, c TEXT, PRIMARY KEY(a, b)) WITHOUT ROWID; INSERT INTO w VALUES (1, 1, 'x');
         CREATE TABLE u(id INTEGER PRIMARY KEY, code TEXT UNIQUE, n INT, d TEXT UNIQUE DEFAULT 'none'); INSERT INTO u VALUES (1, 'A', 3, 'D');
         CREATE TABLE u2(id INTEGER PRIMARY KEY, x INT, y INT, z INT, UNIQUE(x, y)); INSERT INTO u2 VALUES (1, 1, 2, 3);
         CREATE TABLE u3(id INTEGER PRIMARY KEY, e TEXT, f TEXT); CREATE UNIQUE INDEX u3e ON u3(e); INSERT INTO u3 VALUES (1, 'e', 'f');",
    )
    .unwrap();
    db.duplicate_row("main", "w", &["a".into(), "b".into()], &[Value::Integer(1), Value::Integer(1)]).unwrap();
    let n: i64 = db.connection().query_row("SELECT count(*) FROM w WHERE c = 'x'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 2);
    db.duplicate_row("main", "u", &["_rowid_".into()], &[Value::Integer(1)]).unwrap();
    let row: (Value, i64, String) = db.connection().query_row("SELECT code, n, d FROM u WHERE id = 2", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(row, (Value::Null, 3, "none".into()), "UNIQUE columns get their default or NULL; the others are copied");
    db.duplicate_row("main", "u2", &["_rowid_".into()], &[Value::Integer(1)]).unwrap();
    let row: (Value, Value, i64) = db.connection().query_row("SELECT x, y, z FROM u2 WHERE id = 2", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(row, (Value::Null, Value::Null, 3));
    db.duplicate_row("main", "u3", &["_rowid_".into()], &[Value::Integer(1)]).unwrap();
    let row: (Value, String) = db.connection().query_row("SELECT e, f FROM u3 WHERE id = 2", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(row, (Value::Null, "f".into()), "also columns of a unique index");
}

/// A bare VALUES query shows its rows; a comment in
/// front of VACUUM does not put it into a transaction.
#[test]
fn values_queries_and_comments_before_vacuum() {
    use db_viewer::db::{DataQuery, DataSource, StatementOutcome};
    let mut db = Database::open_in_memory().unwrap();
    let StatementOutcome::Query { sql } = db.execute_user_statement("VALUES (3),(1),(2)", 100).unwrap() else { panic!("not a query") };
    let source = DataSource::Query { sql };
    let columns = db.source_columns(&source).unwrap();
    assert_eq!(db.count_rows(&DataQuery::new(source), &columns).unwrap(), 3);
    db.execute_user_statement("-- compact\nVACUUM", 100).unwrap();
}

/// CHECK … ON CONFLICT and NULL ON CONFLICT are understood, so
/// the Edit Table dialog keeps every constraint of such a table.
#[test]
fn check_and_null_with_on_conflict() {
    let p = db_viewer::table_def::parse_create_table("CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT NULL ON CONFLICT IGNORE NOT NULL UNIQUE, CHECK(a > 0) ON CONFLICT ROLLBACK)").unwrap();
    assert_eq!(p.constraints, ["CHECK(a > 0) ON CONFLICT ROLLBACK"]);
    let raw: Vec<&str> = p.columns[1].constraints.iter().map(|c| c.raw.as_str()).collect();
    assert_eq!(raw, ["NULL ON CONFLICT IGNORE", "NOT NULL", "UNIQUE"]);
}

/// A lone CR after a quoted last field, and a last record of
/// only "" without a line break; quoting on export.
#[test]
fn csv_line_breaks_and_empty_last_record() {
    use db_viewer::import_export::{csv_preview, csv_record, CsvOptions, CsvSource};
    let opts = CsvOptions { header: false, trim_fields: false, ..CsvOptions::default() };
    let rows = |text: &str| csv_preview(CsvSource::Text(text), &opts, 10).unwrap().1;
    assert_eq!(rows("a,\"b\"\rc,d\r"), [["a", "b"], ["c", "d"]]);
    assert_eq!(rows("a,b\n\"\""), [vec!["a", "b"], vec![""]]);
    let crlf = CsvOptions { line_end: "\r\n".into(), ..CsvOptions::default() };
    assert_eq!(csv_record(&["a\rb", "c\nd", "é,"], &crlf), "\"a\rb\",\"c\nd\",\"é,\"\r\n");
    let no_quote = CsvOptions { quote: None, ..CsvOptions::default() };
    assert_eq!(csv_record(&["h1", "h2"], &no_quote), "h1,h2\n");
}

/// A temporary table of the same name does not get the rows of
/// a CSV import into a new table.
#[test]
fn csv_import_next_to_a_temporary_table() {
    use db_viewer::import_export::{import_csv, CsvOptions, CsvSource};
    let mut db = Database::open_in_memory().unwrap();
    db.execute_change_batch("CREATE TEMP TABLE t(x);").unwrap();
    let schema = db.schema().unwrap();
    import_csv(&mut db, &schema, CsvSource::Text("a,b\n1,2\n"), "t", &CsvOptions::default()).unwrap();
    let count = |table: &str| -> i64 { db.connection().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap() };
    assert_eq!((count("main.t"), count("temp.t")), (1, 0));
}

/// Broken project files give an error with the line, at once.
#[test]
fn broken_project_files() {
    let path = std::path::Path::new("x.sqbpro");
    for text in ["", "<sqlb_project><db path=\"a.db\"", "<sqlb_project><tab_browse><table schema=\"main\" name=\"t\"/>", "<<<>>>", "<sqlb_project></wrong>"] {
        let error = db_viewer::project::Project::from_xml(text, path).err().unwrap_or_default();
        assert!(error.contains("line 1"), "{text:?}: {error}");
    }
}
