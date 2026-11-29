//! Performance checks of common edits on larger tables. They run with
//! `cargo test --release --test performance -- --ignored --nocapture`
//! and print how long each step takes; the limits are generous so they
//! only catch serious slowdowns.

use db_viewer::db::{DataQuery, Database};
use rusqlite::types::Value;
use std::time::Instant;

const ROWS: i64 = 50_000;

fn table(columns: usize) -> Database {
    let db = Database::open_in_memory().unwrap();
    let cols: Vec<String> = (0..columns).map(|i| format!("c{i} TEXT")).collect();
    db.connection().execute_batch(&format!("CREATE TABLE t ({});", cols.join(", "))).unwrap();
    let values: Vec<String> = (0..columns).map(|i| format!("'value {i} ' || x")).collect();
    db.connection()
        .execute_batch(&format!("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < {ROWS}) INSERT INTO t SELECT {} FROM n;", values.join(", ")))
        .unwrap();
    db
}

fn timed<T>(label: &str, limit_ms: u128, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    let ms = start.elapsed().as_millis();
    println!("{label}: {ms} ms");
    assert!(ms < limit_ms, "{label} took {ms} ms (limit {limit_ms} ms)");
    out
}

/// Copy a whole column (50,000 cells) to another column, like selecting
/// the column, Ctrl+C, selecting the other column and Ctrl+V.
#[test]
#[ignore]
fn paste_a_whole_column() {
    let mut db = table(2);
    let schema = db.schema().unwrap();
    let source = db.browse_source(&schema, "t").unwrap();
    let query = DataQuery::new(source);
    let columns = db.source_columns(&query.source).unwrap();
    let rows = timed("read the column", 2_000, || db.fetch_rows(&query, &columns, 0, ROWS as usize).unwrap());
    let updates: Vec<(Vec<Value>, String, Value)> = rows.iter().map(|r| (r.key.clone(), "c1".to_owned(), r.values[0].clone())).collect();
    let keys = vec!["_rowid_".to_owned()];
    let n = timed("paste 50,000 cells into a column", 5_000, || db.update_cells("main", "t", &keys, &updates).unwrap());
    assert_eq!(n, ROWS as usize);
    let same: i64 = db.connection().query_row("SELECT count(*) FROM t WHERE c0 = c1", [], |r| r.get(0)).unwrap();
    assert_eq!(same, ROWS);
}

/// Copy a whole row of a wide table (200 columns) to another row.
#[test]
#[ignore]
fn paste_a_whole_row() {
    let mut db = table(200);
    let schema = db.schema().unwrap();
    let source = db.browse_source(&schema, "t").unwrap();
    let query = DataQuery::new(source);
    let columns = db.source_columns(&query.source).unwrap();
    let rows = db.fetch_rows(&query, &columns, 0, 2).unwrap();
    let keys = vec!["_rowid_".to_owned()];
    let updates: Vec<(Vec<Value>, String, Value)> = columns.iter().zip(&rows[0].values).map(|(c, v)| (rows[1].key.clone(), c.clone(), v.clone())).collect();
    timed("paste a row of 200 cells", 500, || db.update_cells("main", "t", &keys, &updates).unwrap());
}

/// A larger table for browsing: 200,000 rows of a number, a text and a
/// date.
fn big_table() -> Database {
    let db = Database::open_in_memory().unwrap();
    db.connection()
        .execute_batch(
            "CREATE TABLE big (id INTEGER PRIMARY KEY, n INTEGER, name TEXT, day TEXT);
             WITH RECURSIVE s(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM s WHERE x < 200000)
             INSERT INTO big (n, name, day) SELECT (x * 7919) % 100000, 'name ' || x, date('2020-01-01', '+' || (x % 2000) || ' days') FROM s;",
        )
        .unwrap();
    db
}

fn big_query(db: &Database) -> (DataQuery, Vec<String>) {
    let schema = db.schema().unwrap();
    let mut query = DataQuery::new(db.browse_source(&schema, "big").unwrap());
    let columns = db.source_columns(&query.source).unwrap();
    query.filters.resize(columns.len(), String::new());
    (query, columns)
}

/// Browsing a table of 200,000 rows: counting, the first and the last
/// block of rows (scrolling to the end), sorting and filtering.
#[test]
#[ignore]
fn browse_a_large_table() {
    let db = big_table();
    let (mut query, columns) = big_query(&db);
    timed("count 200,000 rows", 500, || db.count_rows(&query, &columns).unwrap());
    timed("first block of 512 rows", 200, || db.fetch_rows(&query, &columns, 0, 512).unwrap());
    timed("last block of 512 rows", 500, || db.fetch_rows(&query, &columns, 199_488, 512).unwrap());
    query.sort = vec![(1, db_viewer::db::SortOrder::Descending)];
    timed("sort by a column without index", 2_000, || db.fetch_rows(&query, &columns, 0, 512).unwrap());
    query.sort.clear();
    query.filters[2] = "99".into();
    let n = timed("filter: contains", 1_000, || db.count_rows(&query, &columns).unwrap());
    assert!(n > 0);
    query.filters[2] = "/9{4}$/".into();
    timed("filter: regular expression", 3_000, || db.count_rows(&query, &columns).unwrap());
    query.filters[2].clear();
    query.global_filter = "1234".into();
    timed("filter in any column", 3_000, || db.count_rows(&query, &columns).unwrap());
}

/// Deleting many records at once and undoing all changes.
#[test]
#[ignore]
fn delete_many_records() {
    let mut db = big_table();
    let (query, columns) = big_query(&db);
    let keys: Vec<Vec<Value>> = timed("read 50,000 keys", 1_000, || db.fetch_rows(&query, &columns, 0, 50_000).unwrap()).into_iter().map(|r| r.key).collect();
    let n = timed("delete 50,000 records", 3_000, || db.delete_rows("main", "big", &["_rowid_".to_owned()], &keys).unwrap());
    assert_eq!(n, 50_000);
    timed("revert the changes", 2_000, || db.revert_changes().unwrap());
    let left: i64 = db.connection().query_row("SELECT count(*) FROM big", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 200_000);
}

/// Export to CSV and SQL, and importing the CSV file again.
#[test]
#[ignore]
fn import_and_export() {
    use db_viewer::import_export::{export_csv, export_sql, import_csv, CsvOptions, CsvSource, SqlDumpOptions};
    let mut db = big_table();
    let (query, _) = big_query(&db);
    let dir = std::env::temp_dir().join(format!("db_viewer_perf_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let csv = dir.join("big.csv");
    timed("export 200,000 rows to CSV", 3_000, || export_csv(&db, &query, &csv, &CsvOptions::default()).unwrap());
    let schema = db.schema().unwrap();
    timed("import 200,000 rows from CSV", 5_000, || import_csv(&mut db, &schema, CsvSource::File(&csv), "copy", &CsvOptions::default()).unwrap());
    let schema = db.schema().unwrap();
    let sql = dir.join("big.sql");
    timed("export the database to SQL", 5_000, || export_sql(&db, &schema, &["big".into()], &sql, &SqlDumpOptions::default()).unwrap());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Reading the schema of a database with many tables, indices and views.
#[test]
#[ignore]
fn schema_with_many_objects() {
    let db = Database::open_in_memory().unwrap();
    let mut sql = String::new();
    for i in 0..500 {
        sql.push_str(&format!("CREATE TABLE t{i} (id INTEGER PRIMARY KEY, a TEXT, b REAL, c BLOB); CREATE INDEX i{i} ON t{i}(a); CREATE VIEW v{i} AS SELECT a FROM t{i};"));
    }
    db.connection().execute_batch(&sql).unwrap();
    let schema = timed("read a schema of 1,500 objects", 2_000, || db.schema().unwrap());
    assert_eq!(schema.objects.len(), 1500);
}
