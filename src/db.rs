//! Database access layer.
//!
//! All modifications are collected inside a
//! savepoint (`RESTOREPOINT`) until the user chooses *Write Changes*
//! (release/commit) or *Revert Changes* (rollback).

use crate::i18n::tr;
use crate::trf;
use crate::sql::{self, quote_ident};
use rusqlite::config::DbConfig;
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, OpenFlags, OptionalExtension};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Name of the savepoint that wraps all uncommitted changes.
const RESTOREPOINT: &str = "RESTOREPOINT";
/// Maximum number of entries kept in the SQL log.
const MAX_LOG_ENTRIES: usize = 2000;

pub type DbResult<T> = Result<T, DbError>;

/// Error type used throughout the application.
#[derive(Debug)]
pub struct DbError(pub String);

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DbError {}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        DbError(e.to_string())
    }
}

impl From<std::io::Error> for DbError {
    fn from(e: std::io::Error) -> Self {
        DbError(e.to_string())
    }
}

impl From<csv::Error> for DbError {
    fn from(e: csv::Error) -> Self {
        DbError(e.to_string())
    }
}

impl From<String> for DbError {
    fn from(s: String) -> Self {
        DbError(s)
    }
}

impl From<&str> for DbError {
    fn from(s: &str) -> Self {
        DbError(s.to_owned())
    }
}

// ---------------------------------------------------------------------------
// Schema model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    Table,
    View,
    Index,
    Trigger,
}

impl ObjectKind {
    pub fn sql_keyword(self) -> &'static str {
        match self {
            ObjectKind::Table => "TABLE",
            ObjectKind::View => "VIEW",
            ObjectKind::Index => "INDEX",
            ObjectKind::Trigger => "TRIGGER",
        }
    }

    pub fn plural_label(self) -> &'static str {
        match self {
            ObjectKind::Table => crate::i18n::tr_noop("Tables"),
            ObjectKind::View => crate::i18n::tr_noop("Views"),
            ObjectKind::Index => crate::i18n::tr_noop("Indices"),
            ObjectKind::Trigger => crate::i18n::tr_noop("Triggers"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ObjectKind::Table => crate::i18n::tr_noop("Table"),
            ObjectKind::View => crate::i18n::tr_noop("View"),
            ObjectKind::Index => crate::i18n::tr_noop("Index"),
            ObjectKind::Trigger => crate::i18n::tr_noop("Trigger"),
        }
    }

    pub const ALL: [ObjectKind; 4] = [ObjectKind::Table, ObjectKind::Index, ObjectKind::View, ObjectKind::Trigger];
}

#[derive(Debug, Clone, Default)]
pub struct ColumnInfo {
    pub name: String,
    pub decl_type: String,
    pub not_null: bool,
    pub default: Option<String>,
    /// 1-based position within the primary key, 0 if not part of it.
    pub pk: i64,
    /// Hidden or generated column (from `table_xinfo`).
    pub hidden: i64,
}

#[derive(Debug, Clone)]
pub struct SchemaObject {
    pub kind: ObjectKind,
    /// The database the object is in: `main`, `temp` or the name of an
    /// attached database.
    pub schema: String,
    pub name: String,
    /// Table the object belongs to (indices and triggers).
    pub table: String,
    pub sql: Option<String>,
    pub columns: Vec<ColumnInfo>,
    pub without_rowid: bool,
}

impl SchemaObject {
    /// The name used to refer to the object in the GUI: the plain name for
    /// objects of the main database, `schema.name` for others.
    pub fn qualified_name(&self) -> String {
        if self.schema == "main" { self.name.clone() } else { format!("{}.{}", self.schema, self.name) }
    }

    /// One-line form of the CREATE statement, as shown in the schema tree.
    pub fn sql_one_line(&self) -> String {
        sql::without_line_breaks(self.sql.as_deref().unwrap_or(""))
    }

    /// Visible (non-hidden) columns.
    pub fn visible_columns(&self) -> impl Iterator<Item = &ColumnInfo> {
        self.columns.iter().filter(|c| c.hidden == 0 || c.hidden == 2 || c.hidden == 3)
    }
}

/// The objects of the main database and of attached databases.
#[derive(Debug, Clone, Default)]
pub struct Schema {
    /// Objects of the main database.
    pub objects: Vec<SchemaObject>,
    /// Attached databases (and `temp` if it has objects), in attach order.
    pub attached: Vec<AttachedSchema>,
}

/// An attached database and its objects.
#[derive(Debug, Clone, Default)]
pub struct AttachedSchema {
    /// The schema name given when attaching (or `temp`).
    pub name: String,
    /// The database file; empty for in-memory and temporary databases.
    pub file: String,
    pub objects: Vec<SchemaObject>,
}

impl Schema {
    /// Objects of the main database of one kind.
    pub fn of_kind(&self, kind: ObjectKind) -> impl Iterator<Item = &SchemaObject> {
        self.objects.iter().filter(move |o| o.kind == kind)
    }

    /// All objects: those of the main database first, then those of the
    /// attached databases.
    pub fn all_objects(&self) -> impl Iterator<Item = &SchemaObject> {
        self.objects.iter().chain(self.attached.iter().flat_map(|a| a.objects.iter()))
    }

    /// Find an object by its qualified name (see
    /// [`SchemaObject::qualified_name`]). Objects of the main database win,
    /// so names that contain a dot still work.
    pub fn find(&self, name: &str) -> Option<&SchemaObject> {
        self.objects.iter().find(|o| o.name == name).or_else(|| self.all_objects().find(|o| o.schema != "main" && o.qualified_name() == name))
    }

    pub fn table(&self, name: &str) -> Option<&SchemaObject> {
        self.find(name)
            .filter(|o| o.kind == ObjectKind::Table)
            .or_else(|| self.all_objects().find(|o| o.kind == ObjectKind::Table && o.qualified_name() == name))
    }

    /// Tables and views of all databases, which can be browsed.
    pub fn browsable(&self) -> impl Iterator<Item = &SchemaObject> {
        self.all_objects().filter(|o| matches!(o.kind, ObjectKind::Table | ObjectKind::View))
    }

    /// Qualified names of the tables of all databases.
    pub fn table_names(&self) -> Vec<String> {
        self.all_objects().filter(|o| o.kind == ObjectKind::Table).map(SchemaObject::qualified_name).collect()
    }

    /// The schema names: `main`, then the attached databases.
    pub fn schema_names(&self) -> Vec<String> {
        std::iter::once("main".to_owned()).chain(self.attached.iter().map(|a| a.name.clone())).collect()
    }
}

/// `"schema"."name"`.
pub fn qualified(schema: &str, name: &str) -> String {
    format!("{}.{}", quote_ident(schema), quote_ident(name))
}

// ---------------------------------------------------------------------------
// Data queries (Browse Data and query results)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum DataSource {
    /// A table or view of the database `schema`. `key_columns` identify a
    /// row for editing (`_rowid_` or the primary key of a WITHOUT ROWID
    /// table); `None` makes the data read-only (views).
    Table {
        schema: String,
        name: String,
        columns: Vec<String>,
        key_columns: Option<Vec<String>>,
    },
    /// A read-only SELECT statement, wrapped for paging.
    Query { sql: String },
    /// Pre-computed result rows (e.g. from PRAGMA statements).
    Static {
        columns: Vec<String>,
        rows: Vec<Vec<Value>>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Ascending,
    Descending,
}

/// A data source plus the user's filters and sort order.
#[derive(Debug, Clone)]
pub struct DataQuery {
    pub source: DataSource,
    /// One filter text per column (may be empty).
    pub filters: Vec<String>,
    /// Filter applied to all columns: a row matches if any column matches.
    pub global_filter: String,
    /// Sort columns in priority order (empty: unsorted).
    pub sort: Vec<(usize, SortOrder)>,
    /// Display format per column: an SQL expression that is selected
    /// instead of the column. Filters and
    /// sorting still use the stored values.
    pub display: Vec<Option<String>>,
    /// Conditions in filter syntax, as (column, condition). Each row gets a
    /// flag per condition (see [`DataRow::flags`]) for conditional
    /// formatting.
    pub flags: Vec<(usize, String)>,
    /// Encoding of the stored text; `None` is UTF-8.
    pub encoding: Option<crate::text_encoding::TextEncoding>,
}

/// One row of data with its key (for editable tables).
#[derive(Debug, Clone)]
pub struct DataRow {
    pub key: Vec<Value>,
    pub values: Vec<Value>,
    /// Whether the row meets each condition of [`DataQuery::flags`].
    pub flags: Vec<bool>,
}

impl DataQuery {
    pub fn new(source: DataSource) -> Self {
        DataQuery { source, filters: Vec::new(), global_filter: String::new(), sort: Vec::new(), display: Vec::new(), flags: Vec::new(), encoding: None }
    }

    pub fn is_editable(&self) -> bool {
        matches!(&self.source, DataSource::Table { key_columns: Some(_), .. })
    }

    pub fn table_name(&self) -> Option<&str> {
        match &self.source {
            DataSource::Table { name, .. } => Some(name),
            _ => None,
        }
    }

    /// The database (`main` or an attached one) of a table source.
    pub fn schema_name(&self) -> Option<&str> {
        match &self.source {
            DataSource::Table { schema, .. } => Some(schema),
            _ => None,
        }
    }

    /// The name of a table source as used in the GUI (see
    /// [`SchemaObject::qualified_name`]).
    pub fn qualified_table_name(&self) -> Option<String> {
        match &self.source {
            DataSource::Table { schema, name, .. } if schema == "main" => Some(name.clone()),
            DataSource::Table { schema, name, .. } => Some(format!("{schema}.{name}")),
            _ => None,
        }
    }

    pub fn key_column_count(&self) -> usize {
        match &self.source {
            DataSource::Table { key_columns: Some(k), .. } => k.len(),
            _ => 0,
        }
    }

    /// Build `FROM ... WHERE ... ORDER BY ...` for the current source,
    /// returning the select list, the clause and its parameters.
    fn build(&self, column_names: &[String]) -> (String, String, Vec<Value>) {
        let (list, clause, order, params) = self.build_parts(column_names);
        (list, format!("{clause}{order}"), params)
    }

    /// Like [`DataQuery::build`], with the `ORDER BY …` part (or an empty
    /// string) separate from `FROM … WHERE …`.
    fn build_parts(&self, column_names: &[String]) -> (String, String, String, Vec<Value>) {
        let mut params = Vec::new();
        let (mut list, clause, order) = self.build_with(column_names, true, &mut |col, filter| {
            sql::filter_condition(col, filter).map(|(cond, mut p)| {
                params.append(&mut p);
                cond
            })
        });
        // Conditional formatting flags. Their values are written as quoted
        // literals, so the parameters stay those of the WHERE clause.
        for (col, condition) in &self.flags {
            let cond = column_names.get(*col).and_then(|name| sql::filter_condition_literal(&self.filter_column(name, true), condition));
            list.push_str(&format!(", CASE WHEN {} THEN 1 ELSE 0 END", cond.as_deref().unwrap_or("1")));
        }
        // Without an ORDER BY, SQLite may read the rows in the order of an
        // index. The same order in every query is needed here too.
        let order = if self.is_rowid_order() { " ORDER BY _rowid_ ASC".to_owned() } else { order };
        (list, clause, order, params)
    }

    /// All rows of a table are shown in the order of their rowid, which is
    /// the only key: they can be found quickly from any known rowid.
    pub fn is_rowid_order(&self) -> bool {
        matches!(&self.source, DataSource::Table { key_columns: Some(k), columns, .. }
            if k.as_slice() == ["_rowid_"] && !columns.iter().any(|c| c.eq_ignore_ascii_case("_rowid_")))
            && self.sort.is_empty()
            && self.filters.iter().all(String::is_empty)
            && self.global_filter.is_empty()
    }

    /// A SELECT statement for the current view of the data (filters and
    /// sort order), with the filter values written as literals. Used to
    /// save the view as an SQL view.
    pub fn view_select(&self, column_names: &[String]) -> String {
        if let DataSource::Query { sql } = &self.source && self.filters.iter().all(String::is_empty) && self.global_filter.is_empty() && self.sort.is_empty() {
            return sql.clone();
        }
        let (list, clause, order) = self.build_with(column_names, false, &mut sql::filter_condition_literal);
        let clause = format!("{clause}{order}");
        // Key columns are only needed for editing.
        let list = match &self.source {
            DataSource::Table { columns, .. } if !columns.is_empty() => columns.iter().map(|c| quote_ident(c)).collect::<Vec<_>>().join(", "),
            _ => list,
        };
        format!("SELECT {list}{clause}")
    }

    /// Build the select list, `FROM ... WHERE ...` and ` ORDER BY ...` (empty
    /// if unsorted); `condition` turns a column expression and a filter text
    /// into SQL.
    /// The column as filters see it: with Set Encoding (and `decode`), its
    /// text decoded from the table's encoding, so that filters find text in
    /// other encodings.
    fn filter_column(&self, name: &str, decode: bool) -> String {
        match self.encoding {
            Some(e) if decode && e != crate::text_encoding::TextEncoding::Utf8 => format!("dbviewer_decode({}, {})", quote_ident(name), sql::quote_literal(e.codec_name())),
            _ => quote_ident(name),
        }
    }

    /// Build the select list, `FROM ... WHERE ...` and ` ORDER BY ...`; with
    /// `decode`, filters decode text in the table's encoding (not for saved
    /// views, which other programs read).
    fn build_with(&self, column_names: &[String], decode: bool, condition: &mut dyn FnMut(&str, &str) -> Option<String>) -> (String, String, String) {
        let (select_list, from) = match &self.source {
            DataSource::Table { schema, name, columns, key_columns } => {
                let mut list: Vec<String> = Vec::new();
                if let Some(keys) = key_columns {
                    list.extend(keys.iter().map(|k| quote_ident(k)));
                }
                list.extend(columns.iter().enumerate().map(|(i, c)| match self.display.get(i).and_then(Option::as_ref) {
                    Some(expr) => format!("({expr}) AS {}", quote_ident(c)),
                    None => quote_ident(c),
                }));
                if list.is_empty() {
                    list.push("*".into());
                }
                (list.join(", "), qualified(schema, name))
            }
            DataSource::Query { sql } => ("*".to_owned(), format!("({sql})")),
            DataSource::Static { .. } => unreachable!("static sources are not queried"),
        };
        let mut conditions = Vec::new();
        for (idx, filter) in self.filters.iter().enumerate() {
            let Some(col) = column_names.get(idx) else { continue };
            if let Some(cond) = condition(&self.filter_column(col, decode), filter) {
                conditions.push(cond);
            }
        }
        // The global filter: every term must match some column.
        for term in sql::global_filter_terms(&self.global_filter) {
            let mut any = Vec::new();
            for col in column_names {
                if let Some(cond) = condition(&self.filter_column(col, decode), &term) {
                    any.push(cond);
                }
            }
            if !any.is_empty() {
                conditions.push(format!("({})", any.join(" OR ")));
            }
        }
        let mut clause = format!(" FROM {from}");
        if !conditions.is_empty() {
            clause.push_str(" WHERE ");
            clause.push_str(&conditions.join(" AND "));
        }
        // Table columns are named with the table: a bare name would refer to
        // the result column, which shows the display format, so a formatted
        // column would be sorted by its text.
        let table_source = matches!(self.source, DataSource::Table { .. });
        let order: Vec<String> = self
            .sort
            .iter()
            .filter_map(|(col, order)| {
                let name = column_names.get(*col)?;
                let formatted = table_source && self.display.get(*col).is_some_and(Option::is_some);
                let prefix = if formatted { format!("{from}.") } else { String::new() };
                Some(format!("{prefix}{} {}", quote_ident(name), if *order == SortOrder::Ascending { "ASC" } else { "DESC" }))
            })
            .collect();
        let mut order = order;
        // Rows with equal sort values are ordered by their key, so that
        // their order is the same in every query: the rows are fetched page
        // by page (LIMIT … OFFSET), and an undefined order of ties could
        // show a row twice and leave another out, or select the wrong row
        // after an edit.
        // Saved views (not `decode`) do not need it.
        if let DataSource::Table { key_columns: Some(keys), .. } = &self.source && decode && !order.is_empty() {
            order.extend(keys.iter().map(|k| format!("{from}.{} ASC", quote_ident(k))));
        }
        let order = if order.is_empty() { String::new() } else { format!(" ORDER BY {}", order.join(", ")) };
        (select_list, clause, order)
    }
}

/// Largest compiled regular expression (bytes), so a pattern cannot use
/// up the memory.
const REGEX_SIZE_LIMIT: usize = 10 * 1024 * 1024;

/// Register `regexp(pattern, text)`, which SQLite calls for
/// `text REGEXP pattern`. The regex crate matches in
/// linear time; compiled patterns are cached per statement. NULL gives NULL.
/// The function has no side effects, so it is marked innocuous and also
/// works in views (`TRUSTED_SCHEMA` is off).
fn register_regexp(conn: &Connection) -> DbResult<()> {
    use rusqlite::functions::FunctionFlags;
    use rusqlite::types::ValueRef;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS;
    conn.create_scalar_function("regexp", 2, flags, |ctx| {
        if matches!(ctx.get_raw(0), ValueRef::Null) || matches!(ctx.get_raw(1), ValueRef::Null) {
            return Ok(None);
        }
        let re = ctx.get_or_create_aux(0, |pattern| -> Result<regex::Regex, Box<dyn std::error::Error + Send + Sync>> {
            let pattern = pattern.as_str().map_err(|_| "REGEXP: the pattern must be text")?;
            Ok(regex::RegexBuilder::new(pattern).size_limit(REGEX_SIZE_LIMIT).dfa_size_limit(REGEX_SIZE_LIMIT).build()?)
        })?;
        let matched = match ctx.get_raw(1) {
            ValueRef::Text(t) | ValueRef::Blob(t) => re.is_match(&String::from_utf8_lossy(t)),
            ValueRef::Integer(i) => re.is_match(&i.to_string()),
            ValueRef::Real(f) => re.is_match(&sql::real_text(f)),
            ValueRef::Null => return Ok(None),
        };
        Ok(Some(matched))
    })?;
    Ok(())
}

/// `dbviewer_contains(text, part)`: whether `text` contains `part`, ignoring
/// the case of all letters (Unicode lower case) unless `case_sensitive`
/// (PRAGMA case_sensitive_like) is set; NULL if either is NULL. Used by the
/// text filters of Browse Data.
fn register_contains(conn: &Connection, case_sensitive: std::sync::Arc<std::sync::atomic::AtomicBool>) -> DbResult<()> {
    use rusqlite::functions::FunctionFlags;
    use rusqlite::types::ValueRef;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS;
    // Not deterministic: the result depends on the pragma.
    let flags = flags - FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("dbviewer_contains", 2, flags, move |ctx| {
        let exact = case_sensitive.load(std::sync::atomic::Ordering::Relaxed);
        let fold = |t: &[u8]| if exact { String::from_utf8_lossy(t).into_owned() } else { String::from_utf8_lossy(t).to_lowercase() };
        let text = |i: usize| match ctx.get_raw(i) {
            ValueRef::Text(t) | ValueRef::Blob(t) => Some(fold(t)),
            ValueRef::Integer(n) => Some(n.to_string()),
            ValueRef::Real(f) => Some(sql::real_text(f)),
            ValueRef::Null => None,
        };
        let part = ctx.get_or_create_aux(1, |v| -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
            Ok(match v {
                ValueRef::Null => String::new(),
                ValueRef::Text(t) | ValueRef::Blob(t) => fold(t),
                ValueRef::Integer(n) => n.to_string(),
                ValueRef::Real(f) => sql::real_text(f),
            })
        })?;
        if matches!(ctx.get_raw(1), ValueRef::Null) {
            return Ok(None);
        }
        Ok(text(0).map(|t| t.contains(part.as_str())))
    })?;
    Ok(())
}

/// `dbviewer_decode(value, encoding)`: text and BLOBs decoded from the
/// encoding (a codec name such as 'ISO-8859-1'), other values unchanged.
/// Filters of tables shown with Set Encoding use it.
fn register_decode(conn: &Connection) -> DbResult<()> {
    use rusqlite::functions::FunctionFlags;
    use rusqlite::types::{ToSqlOutput, ValueRef};
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS;
    conn.create_scalar_function("dbviewer_decode", 2, flags, |ctx| {
        let encoding = ctx.get::<String>(1).ok().and_then(|n| crate::text_encoding::TextEncoding::from_codec_name(&n));
        Ok(match (ctx.get_raw(0), encoding) {
            (ValueRef::Text(b) | ValueRef::Blob(b), Some(e)) => ToSqlOutput::Owned(Value::Text(e.decode(b))),
            (ValueRef::Text(b), None) => ToSqlOutput::Owned(Value::Text(String::from_utf8_lossy(b).into_owned())),
            (ValueRef::Blob(b), None) => ToSqlOutput::Owned(Value::Blob(b.to_vec())),
            (ValueRef::Integer(i), _) => ToSqlOutput::Owned(Value::Integer(i)),
            (ValueRef::Real(f), _) => ToSqlOutput::Owned(Value::Real(f)),
            (ValueRef::Null, _) => ToSqlOutput::Owned(Value::Null),
        })
    })?;
    Ok(())
}

/// `geom_to_svg(geometry)`: a SpatiaLite geometry as SVG text, NULL for
/// other values (the display format "SpatiaLite geometry as an SVG picture").
fn register_geometry_svg(conn: &Connection) -> DbResult<()> {
    use rusqlite::functions::FunctionFlags;
    use rusqlite::types::ValueRef;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC | FunctionFlags::SQLITE_INNOCUOUS;
    conn.create_scalar_function("geom_to_svg", 1, flags, |ctx| {
        Ok(match ctx.get_raw(0) {
            ValueRef::Blob(b) => crate::geometry::geometry_to_svg(b),
            _ => None,
        })
    })?;
    Ok(())
}

/// Collations that a statement needed and that were created as a simple
/// text comparison without asking; the GUI warns about them (see
/// [`take_needed_collations`]).
static NEEDED_COLLATIONS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// The collations created since the last call.
pub fn take_needed_collations() -> Vec<String> {
    NEEDED_COLLATIONS.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
}

/// What happens when a statement needs a collation SQLite does not know.
#[derive(Default)]
struct CollationPolicy {
    /// Ask first; otherwise the
    /// collation is created at once and reported afterwards (command line,
    /// "Don't ask again").
    ask: bool,
    /// Collations the user agreed to (lower case).
    approved: Vec<String>,
    /// Collations the user refused (lower case); SQLite may ask several
    /// times for one statement. Cleared when SQL is executed again.
    refused: Vec<String>,
    /// Collations that were refused or asked for on the GUI thread, where
    /// the statement cannot wait; the GUI asks about them afterwards.
    pending: Vec<String>,
    /// A statement on a worker thread waits for the answer about this
    /// collation: (name, answer).
    question: Option<(String, Option<bool>)>,
}

static COLLATIONS: std::sync::Mutex<CollationPolicy> = std::sync::Mutex::new(CollationPolicy { ask: false, approved: Vec::new(), refused: Vec::new(), pending: Vec::new(), question: None });
static COLLATION_ANSWERED: std::sync::Condvar = std::sync::Condvar::new();

thread_local! {
    /// The thread may wait for the user's answer (the Execute SQL worker).
    static MAY_WAIT_FOR_ANSWER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Tests: ask or not on this thread, whatever other tests set.
    static ASK_ON_THIS_THREAD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether to ask before creating a collation (on this thread).
fn asking(policy: &CollationPolicy) -> bool {
    ASK_ON_THIS_THREAD.with(|a| a.get()).unwrap_or(policy.ask)
}

/// Ask before creating unknown collations (the GUI turns this on unless
/// the user chose "Don't ask again").
pub fn set_ask_for_collations(ask: bool) {
    if let Ok(mut p) = COLLATIONS.lock() {
        p.ask = ask;
    }
}

/// Let the current thread wait for the answer about a collation (the
/// thread that runs Execute SQL; the GUI thread must never wait).
pub fn allow_waiting_for_collation_answers() {
    MAY_WAIT_FOR_ANSWER.with(|w| w.set(true));
    if let Ok(mut p) = COLLATIONS.lock() {
        p.refused.clear();
    }
}

/// The collation the user should be asked about: one a statement on a
/// worker thread waits for (`true`), or one a statement on the GUI thread
/// failed on (`false`; ask, then repeat the action).
pub fn collation_question() -> Option<(String, bool)> {
    let p = COLLATIONS.lock().ok()?;
    if let Some((name, None)) = &p.question {
        return Some((name.clone(), true));
    }
    p.pending.first().map(|n| (n.clone(), false))
}

/// The user's answer about a collation: create it (`yes`), and stop asking
/// for any collation (`dont_ask_again`).
pub fn answer_collation(name: &str, yes: bool, dont_ask_again: bool) {
    if let Ok(mut p) = COLLATIONS.lock() {
        let key = name.to_lowercase();
        if yes && !p.approved.contains(&key) {
            p.approved.push(key.clone());
        }
        if !yes && !p.refused.contains(&key) {
            p.refused.push(key.clone());
        }
        if dont_ask_again {
            p.ask = false;
        }
        p.pending.retain(|n| n.to_lowercase() != key);
        if let Some((q, answer)) = &mut p.question && q.to_lowercase() == key {
            *answer = Some(yes);
        }
    }
    COLLATION_ANSWERED.notify_all();
}

/// Whether to create a collation a statement needs: at once when not
/// asking or approved before; otherwise ask, waiting for the answer on a
/// worker thread or failing the statement on the GUI thread.
fn collation_allowed(name: &str) -> bool {
    let Ok(mut p) = COLLATIONS.lock() else { return true };
    let key = name.to_lowercase();
    if !asking(&p) || p.approved.contains(&key) {
        return true;
    }
    if p.refused.contains(&key) {
        return false;
    }
    if !MAY_WAIT_FOR_ANSWER.with(|w| w.get()) {
        if !p.pending.iter().any(|n| n.to_lowercase() == key) && p.pending.len() < 100 {
            p.pending.push(name.to_owned());
        }
        return false;
    }
    p.question = Some((name.to_owned(), None));
    loop {
        if let Some((_, Some(answer))) = &p.question {
            let answer = *answer;
            p.question = None;
            return answer;
        }
        match COLLATION_ANSWERED.wait_timeout(p, std::time::Duration::from_millis(200)) {
            Ok((guard, _)) => p = guard,
            Err(_) => return false,
        }
    }
}

/// The UTF16 and UTF16CI collations, and a fallback for unknown
/// collations: a table or query that uses a collation SQLite does not
/// know gets a simple text comparison instead of failing, and the name is
/// recorded so the user can be warned.
fn register_collations(conn: &Connection) -> DbResult<()> {
    conn.create_collation("UTF16", |a: &str, b: &str| a.cmp(b))?;
    conn.create_collation("UTF16CI", |a: &str, b: &str| a.to_lowercase().cmp(&b.to_lowercase()))?;
    conn.collation_needed(|conn, name| {
        let asking = COLLATIONS.lock().is_ok_and(|p| asking(&p));
        if !collation_allowed(name) {
            // Without the collation the statement fails ("no such
            // collation sequence").
            return Ok(());
        }
        conn.create_collation(name, |a: &str, b: &str| a.cmp(b))?;
        if !asking
            && let Ok(mut needed) = NEEDED_COLLATIONS.lock()
            && !needed.iter().any(|n| n == name)
            && needed.len() < 100
        {
            needed.push(name.to_owned());
        }
        Ok(())
    })?;
    Ok(())
}

// ---------------------------------------------------------------------------
// SQL log
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogSource {
    /// Statements typed or loaded by the user.
    User,
    /// Statements generated by the application.
    Application,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub source: LogSource,
    pub sql: String,
}

// ---------------------------------------------------------------------------
// Pragmas (Edit Pragmas tab)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub enum PragmaKind {
    Bool,
    Int,
    /// Fixed list of choices. The value stored is the index into the list
    /// (the numeric value SQLite reports for these pragmas), except for
    /// `journal_mode` and `locking_mode`, which use keyword values.
    Choice(&'static [&'static str]),
    /// Keyword choice whose value is the keyword itself.
    Keyword(&'static [&'static str]),
}

#[derive(Debug, Clone, Copy)]
pub struct PragmaDef {
    pub name: &'static str,
    pub label: &'static str,
    pub kind: PragmaKind,
    /// The change only takes effect after a VACUUM.
    pub needs_vacuum: bool,
}

pub const PRAGMAS: &[PragmaDef] = &[
    PragmaDef { name: "analysis_limit", label: crate::i18n::tr_noop("Analysis Limit"), kind: PragmaKind::Int, needs_vacuum: false },
    PragmaDef { name: "auto_vacuum", label: crate::i18n::tr_noop("Auto Vacuum"), kind: PragmaKind::Choice(&["None", "Full", "Incremental"]), needs_vacuum: true },
    PragmaDef { name: "automatic_index", label: crate::i18n::tr_noop("Automatic Index"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "case_sensitive_like", label: crate::i18n::tr_noop("Case Sensitive Like"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "checkpoint_fullfsync", label: crate::i18n::tr_noop("Checkpoint Full FSYNC"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "foreign_keys", label: crate::i18n::tr_noop("Foreign Keys"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "fullfsync", label: crate::i18n::tr_noop("Full FSYNC"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "ignore_check_constraints", label: crate::i18n::tr_noop("Ignore Check Constraints"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "journal_mode", label: crate::i18n::tr_noop("Journal Mode"), kind: PragmaKind::Keyword(&["delete", "truncate", "persist", "memory", "wal", "off"]), needs_vacuum: false },
    PragmaDef { name: "journal_size_limit", label: crate::i18n::tr_noop("Journal Size Limit"), kind: PragmaKind::Int, needs_vacuum: false },
    PragmaDef { name: "locking_mode", label: crate::i18n::tr_noop("Locking Mode"), kind: PragmaKind::Keyword(&["normal", "exclusive"]), needs_vacuum: false },
    PragmaDef { name: "max_page_count", label: crate::i18n::tr_noop("Max Page Count"), kind: PragmaKind::Int, needs_vacuum: false },
    PragmaDef { name: "page_size", label: crate::i18n::tr_noop("Page Size"), kind: PragmaKind::Int, needs_vacuum: true },
    PragmaDef { name: "query_only", label: crate::i18n::tr_noop("Query Only"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "recursive_triggers", label: crate::i18n::tr_noop("Recursive Triggers"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "secure_delete", label: crate::i18n::tr_noop("Secure Delete"), kind: PragmaKind::Bool, needs_vacuum: false },
    PragmaDef { name: "synchronous", label: crate::i18n::tr_noop("Synchronous"), kind: PragmaKind::Choice(&["Off", "Normal", "Full", "Extra"]), needs_vacuum: false },
    PragmaDef { name: "temp_store", label: crate::i18n::tr_noop("Temp Store"), kind: PragmaKind::Choice(&["Default", "File", "Memory"]), needs_vacuum: false },
    PragmaDef { name: "user_version", label: crate::i18n::tr_noop("User Version"), kind: PragmaKind::Int, needs_vacuum: false },
    PragmaDef { name: "wal_autocheckpoint", label: crate::i18n::tr_noop("WAL Auto Checkpoint"), kind: PragmaKind::Int, needs_vacuum: false },
];

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

/// Outcome of executing a single statement from the Execute SQL tab.
pub enum StatementOutcome {
    /// A read-only query whose rows are fetched lazily.
    Query { sql: String },
    /// Rows returned by a statement that cannot be re-run safely for paging.
    Rows { columns: Vec<String>, rows: Vec<Vec<Value>>, truncated: bool },
    /// A statement without result rows.
    Changes { rows_affected: u64 },
}

pub struct Database {
    conn: Connection,
    path: PathBuf,
    read_only: bool,
    /// The database was opened for writing, but its file cannot be written
    /// to (for example because of its permissions); SQLite opens it read-only
    /// then, and so `read_only` is set too.
    write_protected: bool,
    pub log: Vec<LogEntry>,
    /// Value of `PRAGMA case_sensitive_like`, which SQLite cannot report.
    case_sensitive_like: bool,
    /// The same, shared with the function `dbviewer_contains`.
    like_case: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Byte offset of the token that caused the last error of
    /// `execute_user_statement`, if SQLite reported one.
    pub last_error_offset: Option<usize>,
    /// Undo steps (labels), innermost last. Step `n` (1-based) is the
    /// savepoint `UNDO_n` nested inside `RESTOREPOINT`.
    undo_steps: Vec<String>,
    /// Label of the undo step to open at the next change (see `arm_undo`).
    armed_undo: Option<String>,
    /// A transaction the user started with BEGIN in Execute SQL is open (as
    /// the savepoint USER_TRANSACTION inside the pending changes).
    user_transaction: bool,
    /// Increases whenever data or schema may have changed (a change starts,
    /// or changes are reverted), so views can refresh cached information.
    generation: u64,
    /// The identity (device and inode) of the file when it was opened, to
    /// notice when another program replaces it.
    file_id: Option<(u64, u64)>,
}

impl Database {
    /// Open an existing database file.
    pub fn open(path: &Path, read_only: bool) -> DbResult<Self> {
        if !path.is_file() {
            return Err(DbError(trf!("The file '{path}' does not exist.", path = path.display())));
        }
        // The file exists (checked above); SQLITE_OPEN_CREATE lets ATTACH in
        // Execute SQL create a new database file.
        let flags = if read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX
        };
        Self::open_with(path, flags, read_only)
    }

    /// Create a new, empty database file. An existing file at `path` is
    /// replaced (the save dialog has already asked the user to confirm).
    pub fn create(path: &Path) -> DbResult<Self> {
        Self::create_with_encoding(path, false)
    }

    /// [`Database::create`] with the text encoding of the new database
    /// (Preferences > Database > Database encoding): UTF-16 or UTF-8.
    pub fn create_with_encoding(path: &Path, utf16: bool) -> DbResult<Self> {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Self::open_with(path, flags, false)?;
        // The encoding can only be set before the file is written.
        if utf16 {
            db.conn.execute_batch("PRAGMA encoding = 'UTF-16';")?;
        }
        // Make sure the file is written to disk as a valid database.
        db.conn.execute_batch("PRAGMA user_version = 0;")?;
        Ok(db)
    }

    /// Settings applied after opening a database (Preferences): foreign
    /// key checks, the REGEXP function and SQL to execute after opening.
    /// Returns the error of that SQL, if any.
    pub fn apply_open_options(&mut self, foreign_keys: bool, disable_regex: bool, sql_after_open: &str) -> DbResult<()> {
        if self.conn.is_autocommit() {
            let pragma = if foreign_keys { "PRAGMA foreign_keys = 1;" } else { "PRAGMA foreign_keys = 0;" };
            self.log_sql(LogSource::Application, pragma);
            self.conn.execute_batch(pragma)?;
        }
        if disable_regex {
            self.conn.remove_function("regexp", 2)?;
        }
        let sql = sql_after_open.trim();
        if !sql.is_empty() {
            self.log_sql(LogSource::Application, sql);
            self.conn.execute_batch(sql)?;
        }
        Ok(())
    }

    /// Open an in-memory database (used by tests).
    pub fn open_in_memory() -> DbResult<Self> {
        let conn = Connection::open_in_memory()?;
        let db = Database { conn, path: PathBuf::from(":memory:"), read_only: false, write_protected: false, log: Vec::new(), case_sensitive_like: false, like_case: Default::default(), last_error_offset: None, undo_steps: Vec::new(), armed_undo: None, generation: 0, user_transaction: false, file_id: None };
        db.harden()?;
        Ok(db)
    }

    fn open_with(path: &Path, flags: OpenFlags, read_only: bool) -> DbResult<Self> {
        let conn = Connection::open_with_flags(path, flags)?;
        let mut db = Database { conn, path: path.to_path_buf(), read_only, write_protected: false, log: Vec::new(), case_sensitive_like: false, like_case: Default::default(), last_error_offset: None, undo_steps: Vec::new(), armed_undo: None, generation: 0, user_transaction: false, file_id: file_id(path) };
        db.harden()?;
        db.write_protected = !read_only && db.conn.is_readonly("main")?;
        db.read_only |= db.write_protected;
        // Reading the schema validates that the file really is a database.
        db.conn
            .query_row("SELECT count(*) FROM main.sqlite_master", [], |r| r.get::<_, i64>(0))
            .map_err(|e| DbError(trf!("Could not open '{path}': {e}", path = path.display(), e)))?;
        Ok(db)
    }

    /// Security hardening for databases from untrusted sources.
    fn harden(&self) -> DbResult<()> {
        // Defensive mode prevents corrupting the file via writable_schema etc.
        self.conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        // Do not run SQL functions with side effects from schema objects
        // (views, triggers, defaults) of an untrusted file.
        self.conn.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        self.conn.busy_timeout(Duration::from_secs(5))?;
        register_regexp(&self.conn)?;
        register_contains(&self.conn, self.like_case.clone())?;
        register_decode(&self.conn)?;
        register_geometry_svg(&self.conn)?;
        register_collations(&self.conn)?;
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Whether the file at the database's path is no longer the one that
    /// was opened: another program replaced it (wrote a new file and
    /// renamed it, as many programs save), so this connection still reads
    /// the old one.
    pub fn file_was_replaced(&self) -> bool {
        self.file_id.is_some() && file_id(&self.path).is_some_and(|now| Some(now) != self.file_id)
    }

    pub fn is_in_memory(&self) -> bool {
        self.path == Path::new(":memory:")
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// The user opened the database read-only (and it is not just its file
    /// that cannot be written to).
    pub fn was_opened_read_only(&self) -> bool {
        self.read_only && !self.write_protected
    }

    /// The data of this database (`main` or an attached one) cannot be
    /// changed.
    pub fn is_schema_read_only(&self, schema: &str) -> bool {
        self.read_only || self.conn.is_readonly(schema).unwrap_or(false)
    }

    /// True while there are changes that have not been written to disk.
    pub fn is_dirty(&self) -> bool {
        !self.conn.is_autocommit()
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn log_sql(&mut self, source: LogSource, sql: &str) {
        if self.log.len() >= MAX_LOG_ENTRIES {
            self.log.drain(..MAX_LOG_ENTRIES / 4);
        }
        self.log.push(LogEntry { source, sql: sql.to_owned() });
    }

    /// Start the savepoint that collects changes, if not already active.
    /// See the `generation` field.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn ensure_savepoint(&mut self) -> DbResult<()> {
        if self.read_only {
            return Err(tr("The database is opened read-only.").into());
        }
        self.generation += 1;
        if self.conn.is_autocommit() {
            let stmt = format!("SAVEPOINT {};", quote_ident(RESTOREPOINT));
            self.log_sql(LogSource::Application, &stmt);
            self.conn.execute_batch(&stmt)?;
            // Old undo steps cannot exist outside the restore point.
            self.undo_steps.clear();
        }
        if let Some(label) = self.armed_undo.take() {
            let stmt = format!("SAVEPOINT {};", quote_ident(&format!("UNDO_{}", self.undo_steps.len() + 1)));
            self.log_sql(LogSource::Application, &stmt);
            self.conn.execute_batch(&stmt)?;
            self.undo_steps.push(label);
        }
        Ok(())
    }

    /// Start a new undo step: the next change opens a savepoint that
    /// `undo` can roll back to. Arming again replaces the label; actions
    /// that change nothing leave no step behind.
    pub fn arm_undo(&mut self, label: &str) {
        if !self.read_only {
            self.armed_undo = Some(label.to_owned());
        }
    }

    /// Forget an armed undo step that was not used.
    pub fn disarm_undo(&mut self) {
        self.armed_undo = None;
    }

    /// Label of the step `undo` would revert.
    pub fn undo_label(&self) -> Option<&str> {
        if self.conn.is_autocommit() {
            return None;
        }
        self.undo_steps.last().map(String::as_str)
    }

    /// Revert the last undo step. Returns its label.
    pub fn undo(&mut self) -> DbResult<String> {
        self.armed_undo = None;
        // The user's transaction began after the step that is undone.
        self.user_transaction = false;
        let label = self.undo_label().map(str::to_owned).ok_or(tr("There is nothing to undo."))?;
        let sp = quote_ident(&format!("UNDO_{}", self.undo_steps.len()));
        let stmt = format!("ROLLBACK TO {sp}; RELEASE {sp};");
        self.log_sql(LogSource::Application, &stmt);
        self.generation += 1;
        if let Err(e) = self.conn.execute_batch(&stmt) {
            // The savepoint is gone (e.g. the user committed in Execute SQL).
            self.undo_steps.clear();
            return Err(DbError(trf!("The change can no longer be undone: {e}", e)));
        }
        self.undo_steps.pop();
        Ok(label)
    }

    /// Write all pending changes to disk.
    pub fn write_changes(&mut self) -> DbResult<()> {
        self.user_transaction = false;
        self.undo_steps.clear();
        self.armed_undo = None;
        if self.conn.is_autocommit() {
            return Ok(());
        }
        let release = format!("RELEASE {};", quote_ident(RESTOREPOINT));
        self.log_sql(LogSource::Application, &release);
        if self.conn.execute_batch(&release).is_err() || !self.conn.is_autocommit() {
            // The user started an explicit transaction in Execute SQL.
            self.log_sql(LogSource::Application, "COMMIT;");
            self.conn.execute_batch("COMMIT;")?;
        }
        Ok(())
    }

    /// Discard all pending changes.
    pub fn revert_changes(&mut self) -> DbResult<()> {
        self.user_transaction = false;
        self.undo_steps.clear();
        self.armed_undo = None;
        self.generation += 1;
        if self.conn.is_autocommit() {
            return Ok(());
        }
        self.log_sql(LogSource::Application, "ROLLBACK;");
        self.conn.execute_batch("ROLLBACK;")?;
        Ok(())
    }

    /// Execute application-generated SQL inside the change savepoint.
    pub fn execute_change(&mut self, sql: &str, params: &[Value]) -> DbResult<usize> {
        self.ensure_savepoint()?;
        self.log_sql(LogSource::Application, &sql_with_values(sql, params));
        Ok(self.conn.execute(sql, params_from_iter(params.iter()))?)
    }

    /// Execute a batch of application-generated statements inside the
    /// change savepoint.
    pub fn execute_change_batch(&mut self, sql: &str) -> DbResult<()> {
        self.ensure_savepoint()?;
        self.log_sql(LogSource::Application, sql);
        Ok(self.conn.execute_batch(sql)?)
    }

    /// Run `f` as one unit: if it fails, everything it changed is rolled
    /// back. Runs inside the change savepoint.
    pub fn atomic<T>(&mut self, f: impl FnOnce(&mut Self) -> DbResult<T>) -> DbResult<T> {
        self.ensure_savepoint()?;
        let sp = quote_ident("DBVIEWER_ATOMIC");
        self.conn.execute_batch(&format!("SAVEPOINT {sp};"))?;
        match f(self) {
            Ok(v) => {
                self.conn.execute_batch(&format!("RELEASE {sp};"))?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch(&format!("ROLLBACK TO {sp}; RELEASE {sp};"));
                Err(e)
            }
        }
    }

    /// Execute one application statement inside the change savepoint and
    /// log it.
    fn run_logged(&mut self, sql: &str) -> DbResult<()> {
        self.ensure_savepoint()?;
        self.log_sql(LogSource::Application, sql);
        self.conn.execute_batch(sql).map_err(|e| DbError(format!("{e}\n\nIn statement:\n{sql}")))
    }

    /// Tables other than `table` whose foreign keys reference it, if
    /// Foreign Keys are enabled (empty otherwise). Rebuilding such a table
    /// needs [`Database::with_foreign_keys_off`].
    pub fn referencing_tables_if_enforced(&self, schema: &str, table: &str) -> DbResult<Vec<String>> {
        let fk: i64 = self.conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        if fk == 0 {
            return Ok(Vec::new());
        }
        let names = self
            .conn
            .prepare(
                &format!(
                    "SELECT DISTINCT m.name FROM {}.sqlite_master m, pragma_foreign_key_list(m.name, ?2) f
                     WHERE m.type = 'table' AND m.name <> ?1 AND f.\"table\" = ?1 COLLATE NOCASE ORDER BY m.name",
                    quote_ident(schema)
                ),
            )?
            .query_map([table, schema], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        Ok(names)
    }

    /// Run `f` with Foreign Keys switched off, as needed when rebuilding
    /// a table that other tables reference: dropping the old table would
    /// otherwise fire their ON DELETE actions. SQLite only changes
    /// `PRAGMA foreign_keys` outside a transaction, so pending changes are
    /// written first and the result of `f` is written afterwards (it cannot
    /// be undone). If `PRAGMA foreign_key_check` then reports violations,
    /// everything `f` did is rolled back. Foreign Keys are switched on again
    /// in every case.
    pub fn with_foreign_keys_off<T>(&mut self, f: impl FnOnce(&mut Self) -> DbResult<T>) -> DbResult<T> {
        self.write_changes()?;
        self.log_sql(LogSource::Application, "PRAGMA foreign_keys = 0;");
        self.conn.execute_batch("PRAGMA foreign_keys = 0;")?;
        let result = self.atomic(|db| {
            let value = f(db)?;
            let violations: Vec<(String, String)> = db
                .conn
                .prepare("SELECT \"table\", \"parent\" FROM pragma_foreign_key_check")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            if let Some((table, parent)) = violations.first() {
                return Err(DbError(trf!(
                    "The change was not made: afterwards, {n} row(s) would break foreign keys (e.g. a row of '{table}' that refers to '{parent}').",
                    n = violations.len(),
                    table,
                    parent,
                )));
            }
            Ok(value)
        });
        let finish = if result.is_ok() { self.write_changes() } else { self.revert_changes() };
        self.log_sql(LogSource::Application, "PRAGMA foreign_keys = 1;");
        let restore = self.conn.execute_batch("PRAGMA foreign_keys = 1;");
        let value = result?;
        finish?;
        restore?;
        Ok(value)
    }

    /// Rebuild `table` with a new definition, following the procedure
    /// in <https://sqlite.org/lang_altertable.html#otheralter>:
    /// create the new table under a temporary name, copy the data, drop the
    /// old table, rename the new one and recreate indices, triggers and
    /// views. `definition` is everything after `CREATE TABLE <name>`;
    /// `copy` lists (new column, old column) pairs whose data is copied.
    /// Indices that use a column listed in `removed` are dropped; their
    /// names are returned. `target` is the database the rebuilt table goes
    /// to; the indices and triggers of
    /// the table move with it. Call it inside [`Database::atomic`].
    pub fn rebuild_table(&mut self, schema: &str, table: &str, definition: &str, copy: &[(String, String)], removed: &[String], target: &str) -> DbResult<Vec<String>> {
        if target != schema {
            let sql = format!("SELECT count(*) FROM {}.sqlite_master WHERE type = 'table' AND name = ?1 COLLATE NOCASE", quote_ident(target));
            if self.conn.query_row(&sql, [table], |r| r.get::<_, i64>(0))? > 0 {
                return Err(DbError(trf!("A table with the name '{table}' already exists in schema '{schema}'.", table, schema = target)));
            }
        }
        // With foreign keys enabled, dropping the old table deletes its rows
        // first, which would fire ON DELETE actions (e.g. CASCADE) in other
        // tables that reference it. Refuse in that case; callers use
        // `with_foreign_keys_off`.
        let referencing = self.referencing_tables_if_enforced(schema, table)?;
        if !referencing.is_empty() {
            return Err(DbError(trf!(
                "This change requires rebuilding the table, but the table is referenced by foreign keys of {tables} \
                 and Foreign Keys are enabled, so rows in those tables could be deleted.",
                tables = referencing.join(", ")
            )));
        }
        // Indices of the table, and all triggers and views (they can block
        // the rename and are recreated afterwards), in creation order.
        let mut stmt = self.conn.prepare(&format!(
            "SELECT type, name, tbl_name, sql FROM {}.sqlite_master
             WHERE sql IS NOT NULL AND type IN ('index', 'trigger', 'view') ORDER BY rowid",
            quote_ident(schema)
        ))?;
        let objects: Vec<(String, String, String, String)> =
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        drop(stmt);
        // (statement, the database it is recreated in)
        let mut keep: Vec<(String, &str)> = Vec::new();
        let mut dropped_indices = Vec::new();
        for (kind, name, tbl, sql) in objects {
            // Indices and triggers of the table move with it.
            let to = if tbl == table && kind != "view" { target } else { schema };
            if kind == "index" {
                if tbl != table {
                    continue;
                }
                let cols: Vec<String> = self
                    .conn
                    .prepare("SELECT name FROM pragma_index_info(?1, ?2)")?
                    .query_map([name.as_str(), schema], |r| r.get::<_, Option<String>>(0))?
                    .filter_map(|c| c.ok().flatten())
                    .collect();
                if cols.iter().any(|c| removed.iter().any(|r| r.eq_ignore_ascii_case(c))) {
                    dropped_indices.push(name);
                    continue;
                }
            } else {
                let keyword = if kind == "view" { "VIEW" } else { "TRIGGER" };
                self.run_logged(&format!("DROP {keyword} {};", qualified(schema, &name)))?;
            }
            keep.push((sql, to));
        }
        let mut n = 1;
        let tmp = loop {
            let candidate = format!("dbv_temp_table_{n}");
            let sql = format!("SELECT count(*) FROM {}.sqlite_master WHERE name = ?1", quote_ident(target));
            if self.conn.query_row(&sql, [&candidate], |r| r.get::<_, i64>(0))? == 0 {
                break candidate;
            }
            n += 1;
        };
        self.run_logged(&format!("CREATE TABLE {} {definition};", qualified(target, &tmp)))?;
        if !copy.is_empty() {
            let mut new_cols: Vec<String> = copy.iter().map(|(n, _)| quote_ident(n)).collect();
            let mut old_cols: Vec<String> = copy.iter().map(|(_, o)| quote_ident(o)).collect();
            // Keep the rowids: other tables or programs may
            // refer to them. Not needed when the new table has an INTEGER
            // PRIMARY KEY (it is the rowid and is copied as a column).
            if let Some((old_name, new_name)) = self.rowid_names_for_copy(schema, table, target, &tmp)? {
                new_cols.insert(0, new_name.to_owned());
                old_cols.insert(0, old_name.to_owned());
            }
            self.run_logged(&format!(
                "INSERT INTO {} ({}) SELECT {} FROM {};",
                qualified(target, &tmp),
                new_cols.join(", "),
                old_cols.join(", "),
                qualified(schema, table)
            ))?;
        }
        self.run_logged(&format!("DROP TABLE {};", qualified(schema, table)))?;
        self.run_logged(&format!("ALTER TABLE {} RENAME TO {};", qualified(target, &tmp), quote_ident(table)))?;
        for (sql, to) in keep {
            // Statements in sqlite_master name no schema; they are recreated
            // in the database of the table they belong to.
            self.run_logged(&format!("{};", sql::with_schema(&sql, to)))?;
        }
        Ok(dropped_indices)
    }

    /// The names under which the rowid of the old and of the new table can
    /// be read and written when a table is rebuilt, or `None` if a table
    /// has no rowid (WITHOUT ROWID) or the new one has an INTEGER PRIMARY
    /// KEY. A column named like the rowid hides that name, so `_rowid_`,
    /// `rowid` and `oid` are tried in turn.
    fn rowid_names_for_copy(&self, schema: &str, old: &str, target: &str, new: &str) -> DbResult<Option<(&'static str, &'static str)>> {
        if self.is_without_rowid(schema, old)? || self.is_without_rowid(target, new)? {
            return Ok(None);
        }
        let new_columns = self.columns_of(target, new)?;
        let pk: Vec<&ColumnInfo> = new_columns.iter().filter(|c| c.pk > 0).collect();
        if pk.len() == 1 && pk[0].decl_type.eq_ignore_ascii_case("INTEGER") {
            return Ok(None);
        }
        let free = |cols: &[ColumnInfo]| ["_rowid_", "rowid", "oid"].into_iter().find(|n| !cols.iter().any(|c| c.name.eq_ignore_ascii_case(n)));
        Ok(free(&self.columns_of(schema, old)?).zip(free(&new_columns)))
    }

    // -- Attached databases ---------------------------------------------------

    /// Attach another database file under the schema name `name`
    /// (File > Attach Database…). SQLite cannot attach inside a transaction,
    /// so there must be no pending changes.
    pub fn attach(&mut self, path: &Path, name: &str) -> DbResult<()> {
        let name = name.trim();
        if name.is_empty() {
            return Err(tr("Please enter a schema name for the attached database.").into());
        }
        if ["main", "temp"].iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(format!("'{name}' is reserved; please choose another name.").into());
        }
        let used: Vec<String> = self.conn.prepare("SELECT name FROM pragma_database_list")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if used.iter().any(|u| u.eq_ignore_ascii_case(name)) {
            return Err(format!("A database named '{name}' is already attached.").into());
        }
        if self.is_dirty() {
            return Err(tr("Please write or revert the pending changes first: SQLite cannot attach a database inside a transaction.").into());
        }
        let file = path.to_str().ok_or(tr("The file name is not valid UTF-8."))?;
        let sql = format!("ATTACH DATABASE ? AS {}", quote_ident(name));
        self.log_sql(LogSource::Application, &format!("ATTACH DATABASE {} AS {};", sql::quote_literal(file), quote_ident(name)));
        self.conn.execute(&sql, [file])?;
        Ok(())
    }

    /// Detach an attached database.
    pub fn detach(&mut self, name: &str) -> DbResult<()> {
        if self.is_dirty() {
            return Err(tr("Please write or revert the pending changes first: SQLite cannot detach a database inside a transaction.").into());
        }
        let sql = format!("DETACH DATABASE {};", quote_ident(name));
        self.log_sql(LogSource::Application, &sql);
        self.conn.execute_batch(&sql)?;
        Ok(())
    }

    // -- Schema ------------------------------------------------------------

    pub fn schema(&self) -> DbResult<Schema> {
        let objects = self.schema_objects("main")?;
        let mut attached = Vec::new();
        let databases: Vec<(String, String)> = self
            .conn
            .prepare("SELECT name, file FROM pragma_database_list WHERE name <> 'main' ORDER BY seq")?
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default())))?
            .collect::<Result<_, _>>()?;
        for (name, file) in databases {
            let objects = self.schema_objects(&name)?;
            // The temp database always exists; show it only when it is used.
            if name == "temp" && objects.is_empty() {
                continue;
            }
            attached.push(AttachedSchema { name, file, objects });
        }
        Ok(Schema { objects, attached })
    }

    /// The tables, views, indices and triggers of one database.
    fn schema_objects(&self, schema: &str) -> DbResult<Vec<SchemaObject>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT type, name, tbl_name, sql FROM {}.sqlite_master \
             WHERE type IN ('table','view','index','trigger') ORDER BY name COLLATE NOCASE",
            quote_ident(schema)
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut objects = Vec::new();
        for row in rows {
            let (kind, name, table, sql_text) = row?;
            let kind = match kind.as_str() {
                "table" => ObjectKind::Table,
                "view" => ObjectKind::View,
                "index" => ObjectKind::Index,
                _ => ObjectKind::Trigger,
            };
            let columns = match kind {
                ObjectKind::Table | ObjectKind::View => self.columns_of(schema, &name).unwrap_or_default(),
                ObjectKind::Index => self.index_columns(schema, &name).unwrap_or_default(),
                ObjectKind::Trigger => Vec::new(),
            };
            let without_rowid = kind == ObjectKind::Table
                && sql_text.as_deref().map(sql::is_without_rowid).unwrap_or(false);
            objects.push(SchemaObject { kind, schema: schema.to_owned(), name, table, sql: sql_text, columns, without_rowid });
        }
        Ok(objects)
    }

    pub fn columns_of(&self, schema: &str, table: &str) -> DbResult<Vec<ColumnInfo>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?1, ?2)",
        )?;
        let rows = stmt.query_map([table, schema], |r| {
            Ok(ColumnInfo {
                name: r.get(0)?,
                decl_type: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                not_null: r.get::<_, i64>(2)? != 0,
                default: r.get(3)?,
                pk: r.get(4)?,
                hidden: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Single-column foreign keys of a table: (column, referenced table,
    /// referenced column or `None` for the primary key).
    pub fn foreign_keys(&self, schema: &str, table: &str) -> DbResult<Vec<(String, String, Option<String>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT \"from\", \"table\", \"to\" FROM pragma_foreign_key_list(?1, ?2)
             WHERE id IN (SELECT id FROM pragma_foreign_key_list(?1, ?2) GROUP BY id HAVING count(*) = 1)",
        )?;
        let rows = stmt.query_map([table, schema], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn index_columns(&self, schema: &str, index: &str) -> DbResult<Vec<ColumnInfo>> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM pragma_index_info(?1, ?2) ORDER BY seqno")?;
        let rows = stmt.query_map([index, schema], |r| {
            Ok(ColumnInfo {
                name: r.get::<_, Option<String>>(0)?.unwrap_or_else(|| "<expression>".into()),
                ..Default::default()
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Data source for browsing a table or view.
    pub fn browse_source(&self, schema: &Schema, name: &str) -> Option<DataSource> {
        let obj = schema.find(name)?;
        let columns: Vec<String> = obj.visible_columns().map(|c| c.name.clone()).collect();
        let key_columns = match obj.kind {
            ObjectKind::Table if self.is_schema_read_only(&obj.schema) => None,
            ObjectKind::Table if obj.without_rowid => {
                let mut pk: Vec<&ColumnInfo> = obj.columns.iter().filter(|c| c.pk > 0).collect();
                pk.sort_by_key(|c| c.pk);
                Some(pk.into_iter().map(|c| c.name.clone()).collect())
            }
            ObjectKind::Table if obj.sql.as_deref().is_some_and(|s| s.trim_start().to_ascii_uppercase().starts_with("CREATE VIRTUAL")) => {
                Some(vec!["rowid".to_owned()])
            }
            ObjectKind::Table => Some(vec!["_rowid_".to_owned()]),
            _ => None,
        };
        Some(DataSource::Table { schema: obj.schema.clone(), name: obj.name.clone(), columns, key_columns })
    }

    // -- Data access ---------------------------------------------------------

    /// Column names of a data source (without key columns).
    pub fn source_columns(&self, source: &DataSource) -> DbResult<Vec<String>> {
        match source {
            DataSource::Table { columns, .. } => Ok(columns.clone()),
            DataSource::Query { sql } => {
                let stmt = self.conn.prepare(sql)?;
                Ok(stmt.column_names().map(str::to_owned).collect())
            }
            DataSource::Static { columns, .. } => Ok(columns.clone()),
        }
    }

    pub fn count_rows(&self, query: &DataQuery, columns: &[String]) -> DbResult<usize> {
        if let DataSource::Static { rows, .. } = &query.source {
            return Ok(rows.len());
        }
        let (_, clause, params) = query.build(columns);
        let sql = format!("SELECT count(*){clause}");
        let n: i64 = self.conn.query_row(&sql, params_from_iter(params.iter()), |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    pub fn fetch_rows(&self, query: &DataQuery, columns: &[String], offset: usize, limit: usize) -> DbResult<Vec<DataRow>> {
        let mut out = Vec::new();
        self.scan_rows(query, columns, offset, limit, |row| {
            out.push(row);
            true
        })?;
        Ok(out)
    }

    /// Read up to `limit` rows from `offset` on with a single statement and
    /// pass each one to `each`, until that returns `false`.
    pub fn scan_rows(&self, query: &DataQuery, columns: &[String], offset: usize, limit: usize, mut each: impl FnMut(DataRow) -> bool) -> DbResult<()> {
        if let DataSource::Static { rows, .. } = &query.source {
            for r in rows.iter().skip(offset).take(limit) {
                if !each(DataRow { key: Vec::new(), values: r.clone(), flags: Vec::new() }) {
                    break;
                }
            }
            return Ok(());
        }
        let (select_list, clause, params) = query.build(columns);
        self.read_rows(query, format!("SELECT {select_list}{clause}"), params, offset, limit, each)
    }

    /// Like [`Database::fetch_rows`], but counting from a known row instead
    /// of the first one, which is much faster far down in a large table.
    /// Only for queries with [`DataQuery::is_rowid_order`]. Forwards, `skip`
    /// rows are left out from the row with the rowid `from` on; `backwards`,
    /// before that row (`None`: from the end of the table).
    pub fn fetch_rows_near(&self, query: &DataQuery, columns: &[String], from: Option<i64>, backwards: bool, skip: usize, limit: usize) -> DbResult<Vec<DataRow>> {
        let (select_list, clause, _, mut params) = query.build_parts(columns);
        let (compare, order) = if backwards { ("<", "DESC") } else { (">=", "ASC") };
        let mut sql = format!("SELECT {select_list}{clause}");
        if let Some(from) = from {
            sql.push_str(&format!(" WHERE _rowid_ {compare} ?"));
            params.push(Value::Integer(from));
        }
        sql.push_str(&format!(" ORDER BY _rowid_ {order}"));
        let mut out = Vec::new();
        self.read_rows(query, sql, params, skip, limit, |row| {
            out.push(row);
            true
        })?;
        if backwards {
            out.reverse();
        }
        Ok(out)
    }

    /// The rowid of every `step`-th row (with its position) of a query with
    /// [`DataQuery::is_rowid_order`], until `stop` is set. Every step is a
    /// query of its own, so that no lock is held for long.
    pub fn rowid_index(&self, query: &DataQuery, step: usize, stop: &std::sync::atomic::AtomicBool) -> DbResult<Vec<(usize, i64)>> {
        let DataSource::Table { schema, name, .. } = &query.source else { return Ok(Vec::new()) };
        let mut stmt = self.conn.prepare(&format!("SELECT _rowid_ FROM {} WHERE _rowid_ >= ? ORDER BY _rowid_ LIMIT 1 OFFSET ?", qualified(schema, name)))?;
        let (mut index, mut from, mut position) = (Vec::new(), i64::MIN, 0);
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let Some(rowid) = stmt.query_row((from, step as i64), |r| r.get::<_, i64>(0)).optional()? else { break };
            position += step;
            index.push((position, rowid));
            from = rowid;
        }
        Ok(index)
    }

    /// Run a query with LIMIT and OFFSET added and pass on its rows.
    fn read_rows(&self, query: &DataQuery, select: String, mut params: Vec<Value>, offset: usize, limit: usize, mut each: impl FnMut(DataRow) -> bool) -> DbResult<()> {
        let sql = format!("{select} LIMIT ? OFFSET ?");
        params.push(Value::Integer(limit as i64));
        params.push(Value::Integer(offset as i64));
        let key_count = query.key_column_count();
        let flag_count = query.flags.len();
        let mut stmt = self.conn.prepare(&sql)?;
        let col_count = stmt.column_count();
        let value_end = col_count.saturating_sub(flag_count);
        let mut rows = stmt.query(params_from_iter(params.iter()))?;
        while let Some(row) = rows.next()? {
            let mut key = Vec::with_capacity(key_count);
            let mut values = Vec::with_capacity(value_end.saturating_sub(key_count));
            let mut flags = Vec::with_capacity(flag_count);
            for i in 0..col_count {
                let v: Value = match row.get_ref(i)? {
                    // Decode the stored bytes of text: in the chosen encoding
                    // (Set Encoding), else as UTF-8 with invalid bytes
                    // replaced, so such text does not stop the table from
                    // being shown.
                    rusqlite::types::ValueRef::Text(bytes) if i >= key_count && i < value_end => {
                        Value::Text(query.encoding.unwrap_or(crate::text_encoding::TextEncoding::Utf8).decode(bytes))
                    }
                    _ => row.get(i)?,
                };
                if i < key_count {
                    key.push(v)
                } else if i < value_end {
                    values.push(v)
                } else {
                    flags.push(v == Value::Integer(1))
                }
            }
            if !each(DataRow { key, values, flags }) {
                break;
            }
        }
        Ok(())
    }

    /// The position of the row with this key among the rows of `query`
    /// (with its filters and sort order), or `None` if it is filtered out.
    pub fn row_position(&self, query: &DataQuery, columns: &[String], key: &[Value]) -> DbResult<Option<usize>> {
        let DataSource::Table { key_columns: Some(key_columns), .. } = &query.source else { return Ok(None) };
        if key.len() != key_columns.len() || key.is_empty() {
            return Ok(None);
        }
        let (_, clause, order, mut params) = query.build_parts(columns);
        let keys: Vec<String> = key_columns.iter().map(|k| quote_ident(k)).collect();
        let sql = format!(
            "SELECT n FROM (SELECT {}, row_number() OVER ({}) - 1 AS n{clause}) WHERE {}",
            keys.join(", "),
            order.trim_start(),
            Self::key_condition(key_columns)
        );
        params.extend(key.iter().cloned());
        let n: Option<i64> = self.conn.query_row(&sql, params_from_iter(params.iter()), |r| r.get(0)).optional()?;
        Ok(n.map(|n| n.max(0) as usize))
    }

    fn key_condition(key_columns: &[String]) -> String {
        key_columns
            .iter()
            .map(|k| format!("{} IS ?", quote_ident(k)))
            .collect::<Vec<_>>()
            .join(" AND ")
    }

    /// Update several cells as one unit (used by Paste): either all updates
    /// succeed or none are applied. Each entry is (row key, column, value).
    pub fn update_cells(&mut self, schema: &str, table: &str, key_columns: &[String], updates: &[(Vec<Value>, String, Value)]) -> DbResult<usize> {
        self.update_cells_as(schema, table, key_columns, updates, false)
    }

    /// Like [`Database::update_cells`]; with `as_text`, BLOB values are
    /// stored as TEXT with their bytes unchanged (text in another encoding,
    /// see `text_encoding`).
    pub fn update_cells_as(&mut self, schema: &str, table: &str, key_columns: &[String], updates: &[(Vec<Value>, String, Value)], as_text: bool) -> DbResult<usize> {
        let typed = self.typed_updates(schema, table, updates)?;
        let updates = typed.as_slice();
        self.ensure_savepoint()?;
        let sp = quote_ident("DBVIEWER_EDIT");
        self.conn.execute_batch(&format!("SAVEPOINT {sp};"))?;
        // One prepared statement per column and kind of value, and one SQL
        // Log entry per statement, so that pasting many cells stays fast.
        let is_view = self.is_view(schema, table);
        let mut logged: Vec<String> = Vec::new();
        let result = (|| -> DbResult<usize> {
            for (key, column, value) in updates {
                let placeholder = if as_text && matches!(value, Value::Blob(_)) { "CAST(? AS TEXT)" } else { "?" };
                let sql = format!("UPDATE {} SET {} = {placeholder} WHERE {}", qualified(schema, table), quote_ident(column), Self::key_condition(key_columns));
                let mut stmt = self.conn.prepare_cached(&sql)?;
                let params = std::iter::once(value).chain(key.iter());
                let n = stmt.execute(params_from_iter(params))?;
                if n == 0 && !is_view {
                    return Err(tr("The row could not be found. It may have been changed or deleted.").into());
                }
                if !logged.contains(&sql) {
                    logged.push(sql);
                }
            }
            Ok(updates.len())
        })();
        for sql in &logged {
            self.log_sql(LogSource::Application, sql);
        }
        match result {
            Ok(n) => {
                self.conn.execute_batch(&format!("RELEASE {sp};"))?;
                Ok(n)
            }
            Err(e) => {
                let _ = self.conn.execute_batch(&format!("ROLLBACK TO {sp}; RELEASE {sp};"));
                Err(e)
            }
        }
    }

    pub fn update_cell(&mut self, schema: &str, table: &str, key_columns: &[String], key: &[Value], column: &str, value: Value) -> DbResult<()> {
        self.update_cell_as(schema, table, key_columns, key, column, value, false)
    }

    /// Like [`Database::update_cell`]; with `as_text`, a BLOB value is stored
    /// as TEXT with its bytes unchanged (`CAST(? AS TEXT)`).
    #[allow(clippy::too_many_arguments)]
    pub fn update_cell_as(&mut self, schema: &str, table: &str, key_columns: &[String], key: &[Value], column: &str, value: Value, as_text: bool) -> DbResult<()> {
        self.update_cell_new_key(schema, table, key_columns, key, column, value, as_text).map(|_| ())
    }

    /// Like [`Database::update_cell_as`]; returns the key of the row after
    /// the change (it changes when a key column is edited), or `None` for
    /// views, so the grid can select the row where it is now.
    #[allow(clippy::too_many_arguments)]
    pub fn update_cell_new_key(&mut self, schema: &str, table: &str, key_columns: &[String], key: &[Value], column: &str, value: Value, as_text: bool) -> DbResult<Option<Vec<Value>>> {
        let value = self.typed_updates(schema, table, &[(Vec::new(), column.to_owned(), value)])?.remove(0).2;
        let placeholder = if as_text && matches!(value, Value::Blob(_)) { "CAST(? AS TEXT)" } else { "?" };
        let mut sql = format!(
            "UPDATE {} SET {} = {placeholder} WHERE {}",
            qualified(schema, table),
            quote_ident(column),
            Self::key_condition(key_columns)
        );
        let mut params = vec![value];
        params.extend(key.iter().cloned());
        // INSTEAD OF triggers of views do not count changed rows and cannot
        // return them.
        if self.is_view(schema, table) {
            self.execute_change(&sql, &params)?;
            return Ok(None);
        }
        // Virtual tables (FTS5, …) do not support RETURNING; their key is
        // the rowid, which changes only when it is the edited column.
        if self.is_virtual(schema, table) {
            if self.execute_change(&sql, &params)? == 0 {
                return Err(tr("The row could not be found. It may have been changed or deleted.").into());
            }
            let mut new_key = key.to_vec();
            if let Some(i) = key_columns.iter().position(|k| k.eq_ignore_ascii_case(column)) {
                new_key[i] = params[0].clone();
            }
            return Ok(Some(new_key));
        }
        sql.push_str(&format!(" RETURNING {}", key_columns.iter().map(|k| quote_ident(k)).collect::<Vec<_>>().join(", ")));
        self.ensure_savepoint()?;
        self.log_sql(LogSource::Application, &sql_with_values(&sql, &params));
        let n = key_columns.len();
        let new_key = self
            .conn
            .query_row(&sql, params_from_iter(params.iter()), |r| (0..n).map(|i| r.get::<_, Value>(i)).collect::<Result<Vec<_>, _>>())
            .optional()?;
        match new_key {
            Some(k) => Ok(Some(k)),
            None => Err(tr("The row could not be found. It may have been changed or deleted.").into()),
        }
    }

    /// The values of `updates` as they are stored ([`typed_input`]), after
    /// checking that each suits its column ([`value_fits_column`]): when a
    /// value does not, nothing is changed and the error names the columns
    /// (Additional_Feature_Requests.txt, request 5).
    fn typed_updates(&self, schema: &str, table: &str, updates: &[(Vec<Value>, String, Value)]) -> DbResult<Vec<(Vec<Value>, String, Value)>> {
        let columns = self.columns_of(schema, table)?;
        let info = |name: &str| columns.iter().find(|c| c.name.eq_ignore_ascii_case(name));
        let mut wrong: Vec<&str> = Vec::new();
        let mut empty: Vec<&str> = Vec::new();
        let mut out = Vec::with_capacity(updates.len());
        for (key, column, value) in updates {
            let ty = info(column).map_or("", |c| c.decl_type.as_str());
            if info(column).is_some_and(|c| empties_not_null_column(c, value)) {
                if !empty.contains(&column.as_str()) {
                    empty.push(column);
                }
            } else if !value_fits_column(ty, value) && !wrong.contains(&column.as_str()) {
                wrong.push(column);
            }
            out.push((key.clone(), column.clone(), typed_input(ty, value.clone())));
        }
        if !empty.is_empty() {
            return Err(DbError(empty_not_null_message(&empty)));
        }
        if !wrong.is_empty() {
            return Err(DbError(not_a_number_message(&wrong)));
        }
        Ok(out)
    }

    /// Whether `table` of database `schema` is a view (unlocked for editing).
    fn is_virtual(&self, schema: &str, table: &str) -> bool {
        self.conn
            .query_row("SELECT type = 'virtual' FROM pragma_table_list WHERE schema = ?2 AND name = ?1 COLLATE NOCASE", [table, schema], |r| r.get::<_, bool>(0))
            .unwrap_or(false)
    }

    fn is_view(&self, schema: &str, table: &str) -> bool {
        let sql = format!("SELECT type = 'view' FROM {}.sqlite_master WHERE name = ?1", quote_ident(schema));
        self.conn.query_row(&sql, [table], |r| r.get::<_, bool>(0)).unwrap_or(false)
    }

    /// Insert a new, empty record:
    ///
    /// * columns with a default value are left out, so SQLite applies it;
    /// * NOT NULL columns without a default get `0` (integer affinity) or an
    ///   empty string (all other types);
    /// * other columns without a default get NULL;
    /// * a single-column primary key gets NULL (SQLite assigns the rowid),
    ///   or the largest value plus one if it is NOT NULL and not a rowid
    ///   alias, or in a WITHOUT ROWID table;
    /// * generated and hidden columns are skipped.
    ///
    /// For WITHOUT ROWID tables with a composite key, the last key column gets
    /// the largest value plus one so the new key is unique.
    ///
    /// Returns the key of the new row, as used by [`Database::browse_source`]:
    /// the rowid, or the primary key values of a WITHOUT ROWID table (empty
    /// if a key column got its default value and so is not known).
    pub fn insert_default_row(&mut self, schema: &str, table: &str) -> DbResult<Vec<Value>> {
        let plan = self.new_record_plan(schema, table)?;
        let mut pk: Vec<ColumnInfo> = self.columns_of(schema, table)?.into_iter().filter(|c| c.pk > 0).collect();
        pk.sort_by_key(|c| c.pk);
        let without_rowid = self.is_without_rowid(schema, table)?;
        let planned_key: Option<Vec<Value>> =
            pk.iter().map(|c| plan.iter().find(|p| p.name == c.name).and_then(|p| p.value.clone())).collect();
        let (names, values): (Vec<String>, Vec<Value>) =
            plan.into_iter().filter_map(|c| c.value.map(|v| (quote_ident(&c.name), v))).unzip();
        let sql = if names.is_empty() {
            format!("INSERT INTO {} DEFAULT VALUES", qualified(schema, table))
        } else {
            format!(
                "INSERT INTO {} ({}) VALUES ({})",
                qualified(schema, table),
                names.join(", "),
                vec!["?"; names.len()].join(", ")
            )
        };
        self.execute_change(&sql, &values)?;
        if without_rowid {
            Ok(planned_key.unwrap_or_default())
        } else {
            Ok(vec![Value::Integer(self.conn.last_insert_rowid())])
        }
    }

    /// Insert a copy of the row identified by `key` ("Duplicate
    /// record"). Primary key columns and the columns of UNIQUE constraints and
    /// unique indices get new values as for New Record; all other columns
    /// are copied.
    pub fn duplicate_row(&mut self, schema: &str, table: &str, key_columns: &[String], key: &[Value]) -> DbResult<()> {
        let plan = self.new_record_plan(schema, table)?;
        let unique = self.unique_columns(schema, table)?;
        let mut names = Vec::new();
        let mut exprs = Vec::new();
        let mut params = Vec::new();
        for col in plan {
            // Key columns and columns of a UNIQUE constraint or unique index
            // get the values of New Record instead of a copy, which would
            // violate the constraint.
            if col.is_pk || unique.contains(&col.name) {
                // Leave out columns that use their default.
                let Some(v) = col.value else { continue };
                exprs.push("?".to_owned());
                params.push(v);
            } else {
                exprs.push(quote_ident(&col.name));
            }
            names.push(quote_ident(&col.name));
        }
        params.extend(key.iter().cloned());
        let sql = format!(
            "INSERT INTO {t} ({}) SELECT {} FROM {t} WHERE {}",
            names.join(", "),
            exprs.join(", "),
            Self::key_condition(key_columns),
            t = qualified(schema, table)
        );
        let n = self.execute_change(&sql, &params)?;
        if n == 0 {
            return Err(tr("The row could not be found. It may have been changed or deleted.").into());
        }
        Ok(())
    }

    /// The columns of a table that belong to a UNIQUE constraint or a
    /// unique index (not the primary key). Columns of indices on
    /// expressions are not included.
    fn unique_columns(&self, schema: &str, table: &str) -> DbResult<Vec<String>> {
        let indices: Vec<String> = self
            .conn
            .prepare("SELECT name FROM pragma_index_list(?1, ?2) WHERE \"unique\" AND origin <> 'pk'")?
            .query_map([table, schema], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut columns = Vec::new();
        let mut stmt = self.conn.prepare("SELECT name FROM pragma_index_info(?1, ?2) WHERE name IS NOT NULL")?;
        for index in indices {
            for name in stmt.query_map([index.as_str(), schema], |r| r.get::<_, String>(0))? {
                let name = name?;
                if !columns.contains(&name) {
                    columns.push(name);
                }
            }
        }
        Ok(columns)
    }

    /// Whether a table is a WITHOUT ROWID table.
    fn is_without_rowid(&self, schema: &str, table: &str) -> DbResult<bool> {
        let create_sql: Option<String> = self
            .conn
            .query_row(&format!("SELECT sql FROM {}.sqlite_master WHERE type = 'table' AND name = ?1", quote_ident(schema)), [table], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(create_sql.as_deref().is_some_and(sql::is_without_rowid))
    }

    /// The value a NOT NULL column without a default gets when a row is
    /// added without a value for it (New Record, CSV import): the current
    /// date or time for date and time types, 0 for other number columns,
    /// and an empty text for text, BLOB and untyped columns. A NOT NULL
    /// number or date column is never left empty (see
    /// [`empties_not_null_column`]).
    pub fn not_null_fill(&self, decl_type: &str) -> DbResult<Value> {
        let t = decl_type.to_ascii_uppercase();
        let now = |expr: &str| self.conn.query_row(&format!("SELECT {expr}"), [], |r| r.get::<_, Value>(0));
        Ok(if has_text_affinity(&t) || has_blob_affinity(&t) {
            Value::Text(String::new())
        } else if t.contains("DATETIME") || t.contains("TIMESTAMP") {
            now("CURRENT_TIMESTAMP")?
        } else if t.contains("DATE") {
            now("CURRENT_DATE")?
        } else if t.contains("TIME") {
            now("CURRENT_TIME")?
        } else {
            Value::Integer(0)
        })
    }

    /// The values New Record inserts, per visible column (see
    /// [`Database::insert_default_row`]). `value: None` means the column is
    /// left out so its default applies.
    fn new_record_plan(&self, schema: &str, table: &str) -> DbResult<Vec<PlannedColumn>> {
        let columns = self.columns_of(schema, table)?;
        let without_rowid = self.is_without_rowid(schema, table)?;
        let pk_count = columns.iter().filter(|c| c.pk > 0).count();
        let last_pk = columns.iter().filter(|c| c.pk > 0).max_by_key(|c| c.pk).map(|c| c.name.clone());

        let mut plan = Vec::new();
        for col in columns.iter().filter(|c| c.hidden == 0) {
            let is_pk = col.pk > 0;
            let rowid_alias = !without_rowid && pk_count == 1 && is_pk && col.decl_type.eq_ignore_ascii_case("INTEGER");
            // Primary key columns of WITHOUT ROWID tables are always NOT NULL.
            let not_null = col.not_null || (without_rowid && is_pk);
            let value = if rowid_alias {
                // NULL makes SQLite choose the next rowid (respecting AUTOINCREMENT).
                Value::Null
            } else if col.default.is_some() {
                // Leave the column out so its default is used, also for
                // key columns.
                plan.push(PlannedColumn { name: col.name.clone(), is_pk, value: None });
                continue;
            } else if is_pk && last_pk.as_deref() == Some(col.name.as_str()) && not_null {
                // The last key column gets the next free number, also in
                // keys of several columns.
                let max: Option<i64> = self.conn.query_row(
                    &format!("SELECT max(CAST({} AS INTEGER)) FROM {}", quote_ident(&col.name), qualified(schema, table)),
                    [],
                    |r| r.get(0),
                )?;
                let next = max.unwrap_or(0).saturating_add(1);
                if has_integer_affinity(&col.decl_type) || col.decl_type.is_empty() { Value::Integer(next) } else { Value::Text(next.to_string()) }
            } else if not_null {
                self.not_null_fill(&col.decl_type)?
            } else {
                Value::Null
            };
            plan.push(PlannedColumn { name: col.name.clone(), is_pk, value: Some(value) });
        }
        Ok(plan)
    }

    pub fn delete_rows(&mut self, schema: &str, table: &str, key_columns: &[String], keys: &[Vec<Value>]) -> DbResult<usize> {
        let sql = format!(
            "DELETE FROM {} WHERE {}",
            qualified(schema, table),
            Self::key_condition(key_columns)
        );
        // One prepared statement and one SQL Log entry; all rows or none.
        self.ensure_savepoint()?;
        self.log_sql(LogSource::Application, &sql);
        let sp = quote_ident("DBVIEWER_DELETE");
        self.conn.execute_batch(&format!("SAVEPOINT {sp};"))?;
        let result = (|| -> DbResult<usize> {
            let mut stmt = self.conn.prepare_cached(&sql)?;
            let mut total = 0;
            for key in keys {
                total += stmt.execute(params_from_iter(key.iter()))?;
            }
            Ok(total)
        })();
        match result {
            Ok(n) => {
                self.conn.execute_batch(&format!("RELEASE {sp};"))?;
                Ok(n)
            }
            Err(e) => {
                let _ = self.conn.execute_batch(&format!("ROLLBACK TO {sp}; RELEASE {sp};"));
                Err(e)
            }
        }
    }

    pub fn drop_object(&mut self, kind: ObjectKind, schema: &str, name: &str) -> DbResult<()> {
        let sql = format!("DROP {} {};", kind.sql_keyword(), qualified(schema, name));
        self.execute_change_batch(&sql)
    }

    // -- Execute SQL ----------------------------------------------------------

    /// Execute one user statement. Changes are collected in the savepoint.
    pub fn execute_user_statement(&mut self, stmt_sql: &str, max_rows: usize) -> DbResult<StatementOutcome> {
        self.log_sql(LogSource::User, stmt_sql);
        self.execute_user_statement_unlogged(stmt_sql, max_rows)
    }

    /// Like [`Database::execute_user_statement`], without an entry in the
    /// SQL Log (SQL files of any size, which would fill the memory).
    pub fn execute_user_statement_unlogged(&mut self, stmt_sql: &str, max_rows: usize) -> DbResult<StatementOutcome> {
        self.last_error_offset = None;
        if let Some(outcome) = self.user_transaction_statement(stmt_sql)? {
            return Ok(outcome);
        }
        let keyword = sql::first_keyword(stmt_sql);
        let mut stmt = match self.conn.prepare(stmt_sql) {
            Ok(s) => s,
            Err(e) => {
                if let rusqlite::Error::SqlInputError { offset, .. } = &e {
                    self.last_error_offset = usize::try_from(*offset).ok().filter(|o| *o <= stmt_sql.len());
                }
                return Err(e.into());
            }
        };
        let readonly = stmt.readonly();
        let col_count = stmt.column_count();

        if needs_no_transaction(stmt_sql) {
            if self.is_dirty() {
                return Err(DbError(trf!(
                    "{keyword} cannot be executed while there are pending changes. Please write or revert your changes first.",
                    keyword
                )));
            }
        } else if !readonly && !self.read_only && !matches!(keyword.as_str(), "BEGIN" | "COMMIT" | "END" | "ROLLBACK" | "SAVEPOINT" | "RELEASE") {
            drop(stmt);
            self.ensure_savepoint()?;
            stmt = self.conn.prepare(stmt_sql)?;
        }

        if matches!(keyword.as_str(), "BEGIN" | "COMMIT" | "END" | "ROLLBACK" | "SAVEPOINT" | "RELEASE") {
            // The user manages transactions; DB Viewer's undo savepoints
            // may be released or rolled back by this statement.
            self.undo_steps.clear();
        }
        if col_count > 0 && readonly && matches!(keyword.as_str(), "SELECT" | "WITH" | "VALUES") {
            return Ok(StatementOutcome::Query { sql: stmt_sql.to_owned() });
        }
        if col_count > 0 {
            let columns: Vec<String> = stmt.column_names().map(str::to_owned).collect();
            let mut rows_iter = stmt.query([])?;
            let mut rows = Vec::new();
            let mut truncated = false;
            while let Some(row) = rows_iter.next()? {
                if rows.len() >= max_rows {
                    truncated = true;
                    break;
                }
                let mut values = Vec::with_capacity(col_count);
                for i in 0..col_count {
                    values.push(row.get::<_, Value>(i)?);
                }
                rows.push(values);
            }
            return Ok(StatementOutcome::Rows { columns, rows, truncated });
        }
        stmt.raw_execute()?;
        drop(stmt);
        if keyword == "PRAGMA" && stmt_sql.to_ascii_lowercase().contains("case_sensitive_like") {
            self.refresh_case_sensitive_like();
        }
        let rows_affected = if readonly { 0 } else { self.conn.changes() };
        Ok(StatementOutcome::Changes { rows_affected })
    }

    /// BEGIN, COMMIT/END and ROLLBACK typed in Execute SQL, while the
    /// database is writable. Like all other changes, the user's transaction
    /// stays inside the pending changes, which Write Changes writes: BEGIN starts a savepoint, COMMIT releases
    /// it and ROLLBACK undoes only the changes since BEGIN. This also makes
    /// BEGIN work after other changes. COMMIT and
    /// ROLLBACK without BEGIN are run as they are (they write or discard
    /// all pending changes). Returns `None` for other statements.
    fn user_transaction_statement(&mut self, stmt_sql: &str) -> DbResult<Option<StatementOutcome>> {
        if self.read_only {
            return Ok(None);
        }
        let words: Vec<String> = sql::tokenize(stmt_sql)
            .into_iter()
            .filter(|t| matches!(t.kind, sql::TokenKind::Keyword | sql::TokenKind::Ident | sql::TokenKind::QuotedIdent | sql::TokenKind::String))
            .map(|t| stmt_sql[t.range].to_ascii_uppercase())
            .collect();
        let w: Vec<&str> = words.iter().map(String::as_str).collect();
        let sp = quote_ident(USER_TRANSACTION);
        let open = self.user_transaction && !self.conn.is_autocommit();
        let batch = match w.as_slice() {
            ["BEGIN"] | ["BEGIN", "TRANSACTION"] | ["BEGIN", "DEFERRED" | "IMMEDIATE" | "EXCLUSIVE"] | ["BEGIN", "DEFERRED" | "IMMEDIATE" | "EXCLUSIVE", "TRANSACTION"] => {
                if open {
                    // SQLite's own message (not translated, like other SQLite errors).
                    return Err(DbError("cannot start a transaction within a transaction".to_owned()));
                }
                self.ensure_savepoint()?;
                self.user_transaction = true;
                format!("SAVEPOINT {sp};")
            }
            ["COMMIT" | "END"] | ["COMMIT" | "END", "TRANSACTION"] if open => {
                self.user_transaction = false;
                format!("RELEASE {sp};")
            }
            ["ROLLBACK"] | ["ROLLBACK", "TRANSACTION"] if open => {
                self.user_transaction = false;
                self.generation += 1;
                format!("ROLLBACK TO {sp}; RELEASE {sp};")
            }
            _ => return Ok(None),
        };
        self.log_sql(LogSource::Application, &batch);
        self.conn.execute_batch(&batch)?;
        Ok(Some(StatementOutcome::Changes { rows_affected: 0 }))
    }

    /// Find out whether LIKE is case-sensitive (`PRAGMA case_sensitive_like`
    /// cannot be read) and tell the filters.
    fn refresh_case_sensitive_like(&mut self) {
        self.case_sensitive_like = self.conn.query_row("SELECT 'x' NOT LIKE 'X'", [], |r| r.get::<_, bool>(0)).unwrap_or(false);
        self.like_case.store(self.case_sensitive_like, std::sync::atomic::Ordering::Relaxed);
    }

    // -- Pragmas --------------------------------------------------------------

    pub fn read_pragma(&self, name: &str) -> DbResult<Value> {
        // `name` comes from the static PRAGMAS table, never from user input.
        debug_assert!(PRAGMAS.iter().any(|p| p.name == name));
        if name == "case_sensitive_like" {
            // Write-only pragma: report the value DB Viewer last set.
            return Ok(Value::Integer(i64::from(self.case_sensitive_like)));
        }
        let sql = format!("PRAGMA main.{name}");
        Ok(self.conn.query_row(&sql, [], |r| r.get::<_, Value>(0))?)
    }

    /// Set a pragma. `value` must be a validated integer or a keyword from
    /// the pragma's static choice list.
    pub fn write_pragma(&mut self, def: &PragmaDef, value: &str) -> DbResult<()> {
        let valid = match def.kind {
            PragmaKind::Bool | PragmaKind::Int | PragmaKind::Choice(_) => value.parse::<i64>().is_ok(),
            PragmaKind::Keyword(choices) => choices.contains(&value),
        };
        if !valid {
            return Err(DbError(trf!("Invalid value '{value}' for {pragma}", value, pragma = tr(def.label))));
        }
        if self.is_dirty() {
            return Err(tr("Pragmas cannot be changed while there are pending changes. Please write or revert your changes first.").into());
        }
        // case_sensitive_like applies to the connection, not to a schema.
        let schema = if def.name == "case_sensitive_like" { "" } else { "main." };
        let sql = format!("PRAGMA {schema}{} = {};", def.name, value);
        self.log_sql(LogSource::Application, &sql);
        self.conn.execute_batch(&sql)?;
        if def.name == "case_sensitive_like" {
            self.refresh_case_sensitive_like();
        }
        Ok(())
    }

    /// Write a copy of the database to `target` (File > Save Database As).
    /// There must be no pending changes. An existing file at `target` is
    /// replaced (the save dialog has already asked the user to confirm).
    pub fn save_as(&mut self, target: &Path) -> DbResult<()> {
        if self.is_dirty() {
            return Err(tr("Please write or revert pending changes first.").into());
        }
        if std::fs::canonicalize(target).ok().is_some_and(|t| std::fs::canonicalize(&self.path).ok() == Some(t)) {
            return Err(tr("Please choose a different file than the current database.").into());
        }
        if target.exists() {
            std::fs::remove_file(target)?;
        }
        let path = target.to_str().ok_or(tr("The file name is not valid UTF-8."))?;
        self.log_sql(LogSource::Application, "VACUUM INTO ?;");
        self.conn.execute("VACUUM INTO ?1", [path])?;
        Ok(())
    }

    /// Run VACUUM (Tools > Compact Database).
    pub fn vacuum(&mut self) -> DbResult<()> {
        self.vacuum_schema("main")
    }

    /// VACUUM one database (`main` or an attached one).
    pub fn vacuum_schema(&mut self, schema: &str) -> DbResult<()> {
        if self.is_dirty() {
            return Err(tr("Please write or revert pending changes before compacting the database.").into());
        }
        let sql = format!("VACUUM {};", quote_ident(schema));
        self.log_sql(LogSource::Application, &sql);
        self.conn.execute_batch(&sql)?;
        Ok(())
    }

    /// Statistics shown in the CLI `info` command.
    pub fn file_size(&self) -> u64 {
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }

    pub fn sqlite_version() -> &'static str {
        rusqlite::version()
    }
}

/// A column of a new record (see `Database::new_record_plan`).
struct PlannedColumn {
    name: String,
    is_pk: bool,
    /// Value to insert, or `None` to use the column default.
    value: Option<Value>,
}

/// The device and inode of a file (Unix), which change when the file is
/// replaced by another one.
fn file_id(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// A statement for the SQL Log with its `?` parameters replaced by their
/// values as SQL literals, so the log shows what was written.
/// Values longer than [`MAX_LOGGED_VALUE`] characters stay `?`.
pub fn sql_with_values(sql: &str, params: &[Value]) -> String {
    if params.is_empty() {
        return sql.to_owned();
    }
    let mut out = String::with_capacity(sql.len() + 16 * params.len());
    let mut values = params.iter();
    let mut last = 0;
    for t in sql::tokenize(sql).into_iter().filter(|t| t.kind == sql::TokenKind::Parameter && &sql[t.range.clone()] == "?") {
        let Some(v) = values.next() else { break };
        out.push_str(&sql[last..t.range.start]);
        let literal = sql::value_to_sql_literal(v);
        out.push_str(if literal.chars().count() <= MAX_LOGGED_VALUE { &literal } else { "?" });
        last = t.range.end;
    }
    out.push_str(&sql[last..]);
    out
}

/// Longest value written into a statement of the SQL Log.
const MAX_LOGGED_VALUE: usize = 200;

/// The savepoint that stands for a transaction the user began in Execute SQL.
const USER_TRANSACTION: &str = "USER_TRANSACTION";

/// Statements that SQLite refuses to run inside a transaction, so pending
/// changes have to be written first: VACUUM, ATTACH, DETACH and setting a
/// pragma (except defer_foreign_keys, which belongs in a transaction).
pub fn needs_no_transaction(stmt_sql: &str) -> bool {
    let keyword = sql::first_keyword(stmt_sql);
    matches!(keyword.as_str(), "VACUUM" | "ATTACH" | "DETACH")
        || (keyword == "PRAGMA" && stmt_sql.contains('=') && !stmt_sql.to_ascii_lowercase().contains("defer_foreign_keys"))
}

/// The error for values that are not numbers in INTEGER or REAL columns.
pub fn not_a_number_message(columns: &[&str]) -> String {
    let columns = columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
    trf!("Nothing was changed: the column(s) {columns} only take numbers (type INTEGER or REAL), but the new value is not a number.", columns)
}

/// SQLite's first column affinity rule: a declared type containing "INT"
/// has INTEGER affinity (<https://sqlite.org/datatype3.html#affname>).
fn has_integer_affinity(decl_type: &str) -> bool {
    decl_type.to_ascii_uppercase().contains("INT")
}

/// Whether a column of type `decl_type` has INTEGER or REAL affinity,
/// following SQLite's affinity rules in order
/// (<https://sqlite.org/datatype3.html#affname>). Columns with NUMERIC
/// affinity (DATE, DATETIME, BOOLEAN, DECIMAL, …) are not included: they
/// commonly hold text such as dates.
pub fn has_number_affinity(decl_type: &str) -> bool {
    let t = decl_type.to_ascii_uppercase();
    if t.contains("INT") {
        return true;
    }
    if ["CHAR", "CLOB", "TEXT", "BLOB"].iter().any(|s| t.contains(s)) {
        return false;
    }
    ["REAL", "FLOA", "DOUB"].iter().any(|s| t.contains(s))
}

/// Whether a column of type `decl_type` has BLOB affinity (no type, or a
/// type that contains "BLOB"), so SQLite stores values as they are given.
fn has_blob_affinity(decl_type: &str) -> bool {
    let t = decl_type.to_ascii_uppercase();
    t.trim().is_empty() || (t.contains("BLOB") && !t.contains("INT") && !["CHAR", "CLOB", "TEXT"].iter().any(|s| t.contains(s)))
}

/// Whether `text` is a number that SQLite turns into an INTEGER or REAL in
/// a column with number affinity.
fn is_number_text(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && (t.parse::<i64>().is_ok() || t.parse::<f64>().is_ok_and(f64::is_finite))
}

/// Whether storing `value` in a column of type `decl_type` keeps the
/// column's type: text in an INTEGER or REAL column must be a number that
/// SQLite converts, otherwise it would be stored as text (an empty text in
/// an INTEGER column, for example). Other values are left to SQLite.
pub fn value_fits_column(decl_type: &str, value: &Value) -> bool {
    match value {
        Value::Text(text) if has_number_affinity(decl_type) => is_number_text(text),
        _ => true,
    }
}

/// Whether a column of type `decl_type` has TEXT affinity
/// (<https://sqlite.org/datatype3.html#affname>), where an empty text is a
/// real value.
pub fn has_text_affinity(decl_type: &str) -> bool {
    let t = decl_type.to_ascii_uppercase();
    !t.contains("INT") && (t.contains("CHAR") || t.contains("CLOB") || t.contains("TEXT"))
}

/// An empty text (also only spaces) or an empty BLOB.
fn is_empty_value(value: &Value) -> bool {
    match value {
        Value::Text(t) => t.trim().is_empty(),
        Value::Blob(b) => b.is_empty(),
        _ => false,
    }
}

/// Whether `value` would leave the NOT NULL column `column` without a real
/// value: an empty value in a number or date column (INTEGER, REAL or
/// NUMERIC affinity). In text, BLOB and untyped columns an empty value is
/// a value of its own.
pub fn empties_not_null_column(column: &ColumnInfo, value: &Value) -> bool {
    column.not_null && !has_text_affinity(&column.decl_type) && !has_blob_affinity(&column.decl_type) && is_empty_value(value)
}

/// The error for empty values in NOT NULL columns.
pub fn empty_not_null_message(columns: &[&str]) -> String {
    let columns = columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
    trf!("Nothing was changed: the column(s) {columns} are NOT NULL and need a value; an empty value is not allowed there.", columns)
}

/// The value to store for text that the user entered in a column of type
/// `decl_type`: in a column without a type (BLOB affinity), text that is
/// exactly a number (written as SQLite would write it, so "007" or "2.50"
/// stay text) is stored as that number. Other
/// values are returned unchanged; SQLite applies the other affinities.
pub fn typed_input(decl_type: &str, value: Value) -> Value {
    let Value::Text(text) = &value else { return value };
    if !has_blob_affinity(decl_type) {
        return value;
    }
    if let Ok(i) = text.parse::<i64>() && i.to_string() == *text {
        return Value::Integer(i);
    }
    if let Ok(f) = text.parse::<f64>() && f.is_finite() && (sql::real_text(f) == *text || format!("{f:?}") == *text || f.to_string() == *text) && text.contains(['.', 'e', 'E']) {
        return Value::Real(f);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Database {
        let db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch(
                "CREATE TABLE \"we\"\"ird\"(id INTEGER PRIMARY KEY, name TEXT NOT NULL DEFAULT 'x', score REAL);
                 INSERT INTO \"we\"\"ird\"(name, score) VALUES ('alpha', 1.5), ('beta', 2.5), ('gamma', NULL);
                 CREATE VIEW v AS SELECT name FROM \"we\"\"ird\";
                 CREATE INDEX idx_name ON \"we\"\"ird\"(name);",
            )
            .unwrap();
        db
    }

    #[test]
    fn schema_and_browse() {
        let mut db = sample();
        let schema = db.schema().unwrap();
        assert_eq!(schema.of_kind(ObjectKind::Table).count(), 1);
        assert_eq!(schema.of_kind(ObjectKind::View).count(), 1);
        assert_eq!(schema.of_kind(ObjectKind::Index).count(), 1);
        let source = db.browse_source(&schema, "we\"ird").unwrap();
        let mut q = DataQuery::new(source);
        let cols = db.source_columns(&q.source).unwrap();
        assert_eq!(cols, vec!["id", "name", "score"]);
        assert_eq!(db.count_rows(&q, &cols).unwrap(), 3);
        q.filters = vec![String::new(), "a".into()];
        q.sort = vec![(1, SortOrder::Descending)];
        let rows = db.fetch_rows(&q, &cols, 0, 10).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].values[1], Value::Text("gamma".into()));

        // The global filter matches any column; sorting by several columns.
        let mut g = DataQuery::new(q.source.clone());
        g.global_filter = "2.5".into();
        assert_eq!(db.count_rows(&g, &cols).unwrap(), 1);
        g.global_filter = "mm".into();
        assert_eq!(db.count_rows(&g, &cols).unwrap(), 1);
        // Several terms: each must match some column.
        g.global_filter = "a 2.5".into();
        assert_eq!(db.count_rows(&g, &cols).unwrap(), 1);
        g.global_filter = "mm 2.5".into();
        assert_eq!(db.count_rows(&g, &cols).unwrap(), 0);
        g.global_filter.clear();
        g.sort = vec![(2, SortOrder::Ascending), (1, SortOrder::Descending)];
        let sorted = db.fetch_rows(&g, &cols, 0, 10).unwrap();
        assert_eq!(sorted[0].values[1], Value::Text("gamma".into()), "NULL scores sort first");

        // The current view as SQL with literal values (Save as View).
        g.filters = vec![String::new(), "it's".into(), ">1".into()];
        assert_eq!(
            g.view_select(&cols),
            "SELECT \"id\", \"name\", \"score\" FROM \"main\".\"we\"\"ird\" WHERE \"name\" LIKE '%it''s%' ESCAPE '\\' AND \"score\" > 1 ORDER BY \"score\" ASC, \"name\" DESC"
        );

        // Editing happens inside the savepoint and can be reverted.
        let key = rows[0].key.clone();
        db.update_cell("main", "we\"ird", &["_rowid_".into()], &key, "name", Value::Text("changed".into())).unwrap();
        assert!(db.is_dirty());
        db.revert_changes().unwrap();
        assert!(!db.is_dirty());
        let rows = db.fetch_rows(&q, &cols, 0, 10).unwrap();
        assert_eq!(rows[0].values[1], Value::Text("gamma".into()));

        db.insert_default_row("main", "we\"ird").unwrap();
        db.write_changes().unwrap();
        assert_eq!(db.count_rows(&DataQuery::new(q.source.clone()), &cols).unwrap(), 4);
    }

    #[test]
    fn new_record_fills_not_null_columns() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch(
                "CREATE TABLE t (id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, name TEXT NOT NULL, qty INTEGER NOT NULL,
                     price REAL NOT NULL, note TEXT, status TEXT NOT NULL DEFAULT 'new',
                     total INTEGER GENERATED ALWAYS AS (qty * 2));
                 CREATE TABLE w (code TEXT PRIMARY KEY, label TEXT NOT NULL) WITHOUT ROWID;
                 CREATE TABLE c (a INTEGER, b INTEGER, PRIMARY KEY (a, b)) WITHOUT ROWID;
                 CREATE TABLE only_defaults (x TEXT DEFAULT 'd');",
            )
            .unwrap();
        db.insert_default_row("main", "t").unwrap();
        db.insert_default_row("main", "t").unwrap();
        // Duplicating copies everything except the key.
        db.connection().execute("UPDATE t SET name = 'copy me', qty = 7 WHERE id = 1", []).unwrap();
        db.duplicate_row("main", "t", &["_rowid_".to_owned()], &[Value::Integer(1)]).unwrap();
        let dup: (i64, String, i64) = db.connection().query_row("SELECT id, name, qty FROM t WHERE id = 3", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(dup, (3, "copy me".into(), 7));
        db.connection().execute("DELETE FROM t WHERE id = 3", []).unwrap();
        db.duplicate_row("main", "w", &["code".to_owned()], &[Value::Text("missing".into())]).unwrap_err();
        let row: (i64, String, i64, Value, Value, String) = db
            .connection()
            .query_row("SELECT id, name, qty, price, note, status FROM t ORDER BY id DESC", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .unwrap();
        // A NOT NULL REAL column gets 0, not an empty text.
        assert_eq!(row, (2, String::new(), 0, Value::Real(0.0), Value::Null, "new".into()));

        db.insert_default_row("main", "w").unwrap();
        db.insert_default_row("main", "w").unwrap();
        let codes: Vec<String> = db.connection().prepare("SELECT code FROM w ORDER BY code").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(codes, ["1", "2"]);

        db.insert_default_row("main", "c").unwrap();
        db.insert_default_row("main", "c").unwrap();
        let n: i64 = db.connection().query_row("SELECT count(*) FROM c", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);

        db.insert_default_row("main", "only_defaults").unwrap();
        let x: String = db.connection().query_row("SELECT x FROM only_defaults", [], |r| r.get(0)).unwrap();
        assert_eq!(x, "d");
    }

    #[test]
    fn save_as_copies_the_database() {
        let dir = crate::test_dir("save_as");
        let target = dir.join("copy.db");
        let mut db = sample();
        db.execute_change("INSERT INTO \"we\"\"ird\"(name) VALUES ('delta')", &[]).unwrap();
        assert!(db.save_as(&target).is_err(), "pending changes must be written first");
        db.write_changes().unwrap();
        db.save_as(&target).unwrap();
        // Saving again replaces the file.
        db.save_as(&target).unwrap();
        let copy = Database::open(&target, true).unwrap();
        let n: i64 = copy.connection().query_row("SELECT count(*) FROM \"we\"\"ird\"", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 4);
        drop(copy);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn undo_steps() {
        let mut db = sample();
        let count = |db: &Database| db.connection().query_row("SELECT count(*) FROM \"we\"\"ird\"", [], |r| r.get::<_, i64>(0)).unwrap();
        assert!(db.undo_label().is_none());
        db.arm_undo("New Record");
        db.insert_default_row("main", "we\"ird").unwrap();
        db.arm_undo("Delete Record");
        db.delete_rows("main", "we\"ird", &["_rowid_".to_owned()], &[vec![Value::Integer(1)], vec![Value::Integer(2)]]).unwrap();
        // An armed step without a change leaves nothing behind.
        db.arm_undo("Nothing");
        assert_eq!(count(&db), 2);
        assert_eq!(db.undo().unwrap(), "Delete Record");
        assert_eq!(count(&db), 4);
        assert_eq!(db.undo().unwrap(), "New Record");
        assert_eq!(count(&db), 3);
        assert!(db.undo().is_err());
        // The changes stay pending until written; writing clears the steps.
        db.arm_undo("Edit");
        db.update_cell("main", "we\"ird", &["_rowid_".into()], &[Value::Integer(1)], "name", Value::Text("x".into())).unwrap();
        db.write_changes().unwrap();
        assert!(db.undo_label().is_none());
        // A COMMIT in Execute SQL removes the steps as well.
        db.arm_undo("Execute SQL");
        db.execute_user_statement("UPDATE \"we\"\"ird\" SET score = 1", 10).unwrap();
        db.execute_user_statement("COMMIT", 10).unwrap();
        assert!(db.undo_label().is_none());
    }

    #[test]
    fn rebuild_keeps_data_and_dependents() {
        let mut db = sample();
        db.connection().execute_batch("CREATE TRIGGER tr AFTER INSERT ON \"we\"\"ird\" BEGIN SELECT 1; END;
             CREATE INDEX idx_score ON \"we\"\"ird\"(score);").unwrap();
        let dropped = db
            .atomic(|db| {
                db.rebuild_table("main", 
                    "we\"ird",
                    "(\"id\" INTEGER PRIMARY KEY, \"name\" TEXT NOT NULL COLLATE NOCASE, \"extra\" TEXT DEFAULT 'x')",
                    &[("id".into(), "id".into()), ("name".into(), "name".into())],
                    &["score".into()],
                    "main",
                )
            })
            .unwrap();
        assert_eq!(dropped, ["idx_score"]);
        let schema = db.schema().unwrap();
        assert!(schema.find("idx_name").is_some(), "indices are recreated");
        assert!(schema.find("tr").is_some(), "triggers are recreated");
        assert!(schema.find("v").is_some(), "views are recreated");
        let rows: Vec<(String, String)> = db.connection().prepare("SELECT name, extra FROM \"we\"\"ird\" ORDER BY id").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        assert_eq!(rows[0], ("alpha".into(), "x".into()));
        // A failing rebuild changes nothing.
        let before = db.schema().unwrap().find("we\"ird").unwrap().sql.clone();
        assert!(db.atomic(|db| db.rebuild_table("main", "we\"ird", "(id INTEGER, CHECK (nope > 0))", &[("id".into(), "id".into())], &[], "main")).is_err());
        assert_eq!(db.schema().unwrap().find("we\"ird").unwrap().sql, before);
        // With foreign keys on, a table that others reference is not rebuilt.
        db.write_changes().unwrap();
        db.connection().execute_batch("PRAGMA foreign_keys = 1; CREATE TABLE child (p INTEGER REFERENCES \"we\"\"ird\"(id) ON DELETE CASCADE);").unwrap();
        let err = db.atomic(|db| db.rebuild_table("main", "we\"ird", "(id INTEGER PRIMARY KEY)", &[], &[], "main")).unwrap_err();
        assert!(err.to_string().contains("child"), "{err}");
    }

    #[test]
    fn foreign_key_list() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch(
            "CREATE TABLE p (id INTEGER PRIMARY KEY, code TEXT UNIQUE, x, y, UNIQUE (x, y));
             CREATE TABLE c (a REFERENCES p, b REFERENCES p(code), x, y, FOREIGN KEY (x, y) REFERENCES p(x, y));",
        ).unwrap();
        let mut fks = db.foreign_keys("main", "c").unwrap();
        fks.sort();
        assert_eq!(fks, [("a".into(), "p".into(), None), ("b".into(), "p".into(), Some("code".into()))], "composite keys are left out");
    }

    /// Rebuilding a table keeps the rowids, also when a column
    /// is called "rowid".
    #[test]
    fn rebuild_keeps_rowids() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE r(a, b); INSERT INTO r VALUES (1, 2), (3, 4), (5, 6); DELETE FROM r WHERE a = 3;
             CREATE TABLE s(rowid TEXT, b); INSERT INTO s VALUES ('x', 1), ('y', 2); DELETE FROM s WHERE b = 1;").unwrap();
        let copy = |cols: &[&str]| cols.iter().map(|c| (c.to_string(), c.to_string())).collect::<Vec<_>>();
        db.rebuild_table("main", "r", "(a NOT NULL, b)", &copy(&["a", "b"]), &[], "main").unwrap();
        let rowids: Vec<i64> = db.connection().prepare("SELECT rowid FROM r").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(rowids, [1, 3]);
        db.rebuild_table("main", "s", "(rowid TEXT NOT NULL, b)", &copy(&["rowid", "b"]), &[], "main").unwrap();
        let oid: i64 = db.connection().query_row("SELECT _rowid_ FROM s", [], |r| r.get(0)).unwrap();
        assert_eq!(oid, 2);
    }

    /// New Record: the default of a key column is used, and a
    /// key of several NOT NULL columns gets a new value each time.
    #[test]
    fn new_record_keys() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch(
            "CREATE TABLE tk(id TEXT NOT NULL DEFAULT ('k' || lower(hex(randomblob(4)))), name, PRIMARY KEY(id));
             CREATE TABLE k(ID INTEGER NOT NULL, Name TEXT NOT NULL, ID2 INTEGER NOT NULL, PRIMARY KEY(ID, ID2));",
        )
        .unwrap();
        for _ in 0..2 {
            db.insert_default_row("main", "tk").unwrap();
            db.insert_default_row("main", "k").unwrap();
        }
        let ids: Vec<String> = db.connection().prepare("SELECT id FROM tk ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert!(ids.len() == 2 && ids.iter().all(|i| i.len() == 9 && i.starts_with('k')), "{ids:?}");
        let n: i64 = db.connection().query_row("SELECT count(*) FROM k", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
    }

    /// BEGIN/COMMIT/ROLLBACK in Execute SQL stay inside the pending changes.
    #[test]
    fn user_transactions_stay_pending() {
        let mut db = Database::open_in_memory().unwrap();
        let run = |db: &mut Database, sql: &str| {
            for r in sql::split_statements(sql) {
                db.execute_user_statement(&sql[r], 100)?;
            }
            Ok::<_, DbError>(())
        };
        let count = |db: &Database, t: &str| db.connection().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap_or(-1);
        run(&mut db, "-- comment\nBEGIN TRANSACTION; CREATE TABLE a(x); INSERT INTO a VALUES (1); COMMIT;").unwrap();
        assert!(db.is_dirty(), "the changes wait for Write Changes");
        db.revert_changes().unwrap();
        assert_eq!(count(&db, "a"), -1, "Revert undoes them");
        run(&mut db, "CREATE TABLE p(id INTEGER); BEGIN; INSERT INTO p VALUES (1); ROLLBACK; INSERT INTO p VALUES (2);").unwrap();
        assert_eq!(count(&db, "p"), 1, "ROLLBACK only undoes what came after BEGIN");
        run(&mut db, "BEGIN; BEGIN;").unwrap_err();
        run(&mut db, "END TRANSACTION;").unwrap();
        db.write_changes().unwrap();
        assert!(!db.is_dirty());
        assert_eq!(count(&db, "p"), 1);
    }

    /// ATTACH in Execute SQL creates a database file that does not exist
    /// yet.
    #[test]
    fn attach_creates_new_file() {
        let dir = crate::test_dir("attach_new");
        let main = dir.join("main.db");
        Database::create(&main).unwrap();
        let mut db = Database::open(&main, false).unwrap();
        let new = dir.join("new.db3");
        db.execute_user_statement(&format!("ATTACH {} AS new", sql::quote_literal(&new.to_string_lossy())), 10).unwrap();
        assert!(new.is_file());
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A column with a display format is sorted by its stored values.
    #[test]
    fn sorting_ignores_display_format() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE p(price REAL); INSERT INTO p VALUES (10.25), (9.5), (100);").unwrap();
        let cols = vec!["price".to_owned()];
        let mut q = DataQuery::new(DataSource::Table { schema: "main".into(), name: "p".into(), columns: cols.clone(), key_columns: Some(vec!["_rowid_".into()]) });
        q.display = vec![Some("printf('%.2f', \"price\")".into())];
        q.sort = vec![(0, SortOrder::Ascending)];
        let rows = db.fetch_rows(&q, &cols, 0, 10).unwrap();
        let shown: Vec<Value> = rows.into_iter().map(|r| r.values[0].clone()).collect();
        assert_eq!(shown, [Value::Text("9.50".into()), Value::Text("10.25".into()), Value::Text("100.00".into())]);
        assert_eq!(db.row_position(&q, &cols, &[Value::Integer(3)]).unwrap(), Some(2));
    }

    /// An empty value is refused in NOT NULL number and date columns, but
    /// allowed in NOT NULL text and BLOB columns and in columns that allow
    /// NULL.
    #[test]
    fn empty_values_in_not_null_columns() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch("CREATE TABLE t(id INTEGER PRIMARY KEY, n NUMERIC NOT NULL, b BLOB NOT NULL, d DATE NOT NULL, t TEXT NOT NULL, free NUMERIC); INSERT INTO t VALUES (1, 5, x'01', '2024-01-01', 'x', 1);")
            .unwrap();
        let key = vec!["id".to_string()];
        let set = |db: &mut Database, col: &str, v: Value| db.update_cell("main", "t", &key, &[Value::Integer(1)], col, v);
        for col in ["n", "d"] {
            let e = set(&mut db, col, Value::Text(String::new())).unwrap_err();
            assert!(e.to_string().contains("NOT NULL"), "{col}: {e}");
            assert!(set(&mut db, col, Value::Text("  ".into())).is_err(), "{col}");
        }
        // An empty BLOB is a value of its own.
        set(&mut db, "b", Value::Blob(Vec::new())).unwrap();
        // New Record fills NOT NULL columns with values that fit them.
        let key = db.insert_default_row("main", "t").unwrap();
        let row: (Value, Value, String, String) = db
            .connection()
            .query_row("SELECT n, b, d, t FROM t WHERE id = ?1", [&key[0]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!((row.0, row.1, row.2.len(), row.3.as_str()), (Value::Integer(0), Value::Text(String::new()), 10, ""));
        set(&mut db, "t", Value::Text(String::new())).unwrap();
        set(&mut db, "free", Value::Text(String::new())).unwrap();
        set(&mut db, "n", Value::Text("12".into())).unwrap();
    }

    /// The SQL Log shows the values of application statements.
    #[test]
    fn logged_statements_show_values() {
        assert_eq!(
            sql_with_values("INSERT INTO \"t?\" (a, b, c) VALUES (?, ?, '?')", &[Value::Text("it's".into()), Value::Integer(3)]),
            "INSERT INTO \"t?\" (a, b, c) VALUES ('it''s', 3, '?')"
        );
        let long = Value::Blob(vec![0; 500]);
        assert_eq!(sql_with_values("UPDATE t SET a = ? WHERE b IS ?", &[long, Value::Null]), "UPDATE t SET a = ? WHERE b IS NULL");
        let mut db = Database::open_in_memory().unwrap();
        db.execute_change_batch("CREATE TABLE t(a NOT NULL);").unwrap();
        db.insert_default_row("main", "t").unwrap();
        assert!(db.log.iter().any(|e| e.sql.contains("VALUES ('')")), "{:?}", db.log.iter().map(|e| &e.sql).collect::<Vec<_>>());
    }

    /// Rows with equal sort values come in the same order on every page.
    #[test]
    fn sort_ties_are_ordered_by_key() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE s(g INT); WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 50) INSERT INTO s SELECT i % 3 FROM n;").unwrap();
        let cols = vec!["g".to_owned()];
        let mut q = DataQuery::new(DataSource::Table { schema: "main".into(), name: "s".into(), columns: cols.clone(), key_columns: Some(vec!["_rowid_".into()]) });
        q.sort = vec![(0, SortOrder::Descending)];
        let mut keys: Vec<Value> = Vec::new();
        for page in 0..10 {
            keys.extend(db.fetch_rows(&q, &cols, page * 5, 5).unwrap().into_iter().map(|r| r.key[0].clone()));
        }
        let expected: Vec<Value> = [2, 1, 0].iter().flat_map(|g| (1..=50i64).filter(move |i| i % 3 == *g)).map(Value::Integer).collect();
        assert_eq!(keys, expected);
        assert_eq!(db.row_position(&q, &cols, &[Value::Integer(5)]).unwrap(), Some(1));
        assert!(!q.view_select(&cols).contains("_rowid_"), "saved views are not ordered by the key");
    }

    /// Text filters ignore the case of all letters, not only ASCII ones, unless Case Sensitive Like is on.
    #[test]
    fn filters_ignore_unicode_case() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE w(word); INSERT INTO w VALUES ('Über'), ('über'), ('uber'), (12);").unwrap();
        let cols = vec!["word".to_owned()];
        let mut q = DataQuery::new(DataSource::Table { schema: "main".into(), name: "w".into(), columns: cols.clone(), key_columns: None });
        q.filters = vec!["ü".into()];
        assert_eq!(db.count_rows(&q, &cols).unwrap(), 2);
        q.filters = vec!["2".into()];
        assert_eq!(db.count_rows(&q, &cols).unwrap(), 1, "numbers are searched as text");
        let def = PRAGMAS.iter().find(|p| p.name == "case_sensitive_like").unwrap();
        db.write_pragma(def, "1").unwrap();
        q.filters = vec!["ü".into()];
        assert_eq!(db.count_rows(&q, &cols).unwrap(), 1);
    }

    /// Filters find text stored in another encoding (Set Encoding).
    #[test]
    fn filters_with_set_encoding() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE l(t); INSERT INTO l VALUES (CAST(x'636166E9' AS TEXT)), ('tea');").unwrap();
        let cols = vec!["t".to_owned()];
        let mut q = DataQuery::new(DataSource::Table { schema: "main".into(), name: "l".into(), columns: cols.clone(), key_columns: None });
        q.encoding = Some(crate::text_encoding::TextEncoding::Latin1);
        q.filters = vec!["É".into()];
        assert_eq!(db.count_rows(&q, &cols).unwrap(), 1, "café in Latin-1");
        q.filters = vec!["=café".into()];
        assert_eq!(db.count_rows(&q, &cols).unwrap(), 1);
        assert!(!q.view_select(&cols).contains("dbviewer_decode"), "saved views use the plain column");
    }

    /// SQLite is built with SQLITE_ENABLE_MATH_FUNCTIONS (.cargo/config.toml).
    #[test]
    fn math_functions() {
        let db = Database::open_in_memory().unwrap();
        let v: (f64, f64, f64) = db.connection().query_row("SELECT ceil(1.2), mod(7, 4), sqrt(16)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(v, (2.0, 3.0, 4.0));
    }

    #[test]
    fn values_fit_column_types() {
        let text = |t: &str| Value::Text(t.into());
        for number in ["INTEGER", "int", "BIGINT", "REAL", "DOUBLE", "FLOAT", "CHARINT"] {
            assert!(!value_fits_column(number, &text("")), "{number}");
            assert!(!value_fits_column(number, &text("abc")), "{number}");
            assert!(value_fits_column(number, &text(" 12 ")), "{number}");
            assert!(value_fits_column(number, &text("-1.5e3")), "{number}");
            assert!(value_fits_column(number, &Value::Null), "NOT NULL is checked by SQLite");
        }
        // NUMERIC affinity columns commonly hold text such as dates.
        for other in ["TEXT", "VARCHAR(20)", "BLOB", "", "CLOB", "DATE", "DATETIME", "BOOLEAN", "NUMERIC", "DECIMAL(10,2)"] {
            assert!(value_fits_column(other, &text("2024-01-01")), "{other}");
            assert!(value_fits_column(other, &text("")), "{other}");
        }
    }

    /// Numbers typed into columns without a type are stored as numbers; text that would change stays text.
    #[test]
    fn typed_input_in_untyped_columns() {
        let text = |t: &str| Value::Text(t.into());
        assert_eq!(typed_input("", text("42")), Value::Integer(42));
        assert_eq!(typed_input("BLOB", text("-1.5")), Value::Real(-1.5));
        for kept in ["007", "2.50", "1e3", " 4", "abc", ""] {
            assert_eq!(typed_input("", text(kept)), text(kept), "{kept}");
        }
        assert_eq!(typed_input("TEXT", text("42")), text("42"));
        assert_eq!(typed_input("INTEGER", text("42")), text("42"), "SQLite converts it");
    }

    /// Request 5: no update stores text that is not a number in an INTEGER
    /// or REAL column; nothing is changed then.
    #[test]
    fn updates_check_number_columns() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t(n INTEGER, d DATE, u); INSERT INTO t VALUES (1, '2024-01-01', 'x');").unwrap();
        let keys = vec!["_rowid_".to_owned()];
        let key = vec![Value::Integer(1)];
        let err = db.update_cell("main", "t", &keys, &key, "n", Value::Text("abc".into())).unwrap_err().to_string();
        assert!(err.contains("\"n\""), "{err}");
        let both = vec![(key.clone(), "d".to_owned(), Value::Text("".into())), (key.clone(), "n".to_owned(), Value::Text("".into()))];
        assert!(db.update_cells("main", "t", &keys, &both).is_err());
        let d: String = db.connection().query_row("SELECT d FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(d, "2024-01-01", "nothing was changed");
        db.update_cell("main", "t", &keys, &key, "n", Value::Text("7".into())).unwrap();
        db.update_cell("main", "t", &keys, &key, "u", Value::Text("12".into())).unwrap();
        let (n, u): (Value, Value) = db.connection().query_row("SELECT n, u FROM t", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((n, u), (Value::Integer(7), Value::Integer(12)));
    }

    #[test]
    fn update_cells_is_atomic() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE p (a TEXT, b INTEGER CHECK (b >= 0)); INSERT INTO p VALUES ('x', 1), ('y', 2);").unwrap();
        let keys = vec!["_rowid_".to_owned()];
        let ok = vec![(vec![Value::Integer(1)], "a".to_owned(), Value::Text("new".into())), (vec![Value::Integer(2)], "b".to_owned(), Value::Text("5".into()))];
        assert_eq!(db.update_cells("main", "p", &keys, &ok).unwrap(), 2);
        let b: Value = db.connection().query_row("SELECT b FROM p WHERE rowid = 2", [], |r| r.get(0)).unwrap();
        // Pasted text is converted by the column affinity.
        assert_eq!(b, Value::Integer(5));
        let bad = vec![(vec![Value::Integer(1)], "a".to_owned(), Value::Text("other".into())), (vec![Value::Integer(2)], "b".to_owned(), Value::Integer(-1))];
        assert!(db.update_cells("main", "p", &keys, &bad).is_err());
        let a: String = db.connection().query_row("SELECT a FROM p WHERE rowid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(a, "new", "a failed paste must not change any cell");
    }

    #[test]
    fn execute_statements() {
        let mut db = sample();
        // Syntax errors report the position of the offending token.
        assert!(db.execute_user_statement("SELECT * FROMM v", 100).is_err());
        assert_eq!(db.last_error_offset, Some(9));
        assert!(db.execute_user_statement("SELECT 1", 100).is_ok());
        assert_eq!(db.last_error_offset, None);
        match db.execute_user_statement("SELECT * FROM v", 100).unwrap() {
            StatementOutcome::Query { .. } => {}
            _ => panic!("expected lazily fetched query"),
        }
        match db.execute_user_statement("DELETE FROM \"we\"\"ird\" WHERE score IS NULL", 100).unwrap() {
            StatementOutcome::Changes { rows_affected } => assert_eq!(rows_affected, 1),
            _ => panic!("expected changes"),
        }
        assert!(db.is_dirty());
        assert!(db.execute_user_statement("VACUUM", 100).is_err());
        db.write_changes().unwrap();
        match db.execute_user_statement("PRAGMA table_info(v)", 100).unwrap() {
            StatementOutcome::Rows { rows, .. } => assert_eq!(rows.len(), 1),
            _ => panic!("expected rows"),
        }
    }

    #[test]
    fn pragma_validation() {
        let mut db = sample();
        let def = PRAGMAS.iter().find(|p| p.name == "user_version").unwrap();
        assert!(db.write_pragma(def, "1; DROP TABLE x").is_err());
        db.write_pragma(def, "7").unwrap();
        assert_eq!(db.read_pragma("user_version").unwrap(), Value::Integer(7));

        let like = PRAGMAS.iter().find(|p| p.name == "case_sensitive_like").unwrap();
        let matches = |db: &Database| db.connection().query_row("SELECT 'ABC' LIKE 'abc'", [], |r| r.get::<_, bool>(0)).unwrap();
        assert!(matches(&db));
        db.write_pragma(like, "1").unwrap();
        assert_eq!(db.read_pragma("case_sensitive_like").unwrap(), Value::Integer(1));
        assert!(!matches(&db));
    }

    /// Unknown collations get a simple text comparison and are reported;
    /// UTF16 and UTF16CI exist.
    #[test]
    fn collations() {
        ASK_ON_THIS_THREAD.with(|a| a.set(Some(false)));
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE c (t TEXT COLLATE my_special); INSERT INTO c VALUES ('b'), ('a');").unwrap();
        let first: String = db.connection().query_row("SELECT t FROM c ORDER BY t", [], |r| r.get(0)).unwrap();
        assert_eq!(first, "a");
        assert!(take_needed_collations().contains(&"my_special".to_owned()));
        let same: bool = db.connection().query_row("SELECT 'ABC' = 'abc' COLLATE UTF16CI", [], |r| r.get(0)).unwrap();
        assert!(same);

        // Asking first. On this (GUI) thread the statement fails and the
        // question comes afterwards; after Yes it works.
        ASK_ON_THIS_THREAD.with(|a| a.set(Some(true)));
        let sql = "SELECT 'a' = 'A' COLLATE asked_first";
        let err = db.connection().query_row(sql, [], |r| r.get::<_, bool>(0)).unwrap_err();
        assert!(err.to_string().contains("asked_first"), "{err}");
        assert_eq!(collation_question(), Some(("asked_first".to_owned(), false)));
        answer_collation("asked_first", true, false);
        assert_eq!(collation_question(), None);
        assert!(db.connection().query_row(sql, [], |r| r.get::<_, bool>(0)).is_ok());
        // A worker thread waits for the answer: No makes its statement fail.
        let worker = std::thread::spawn(|| {
            ASK_ON_THIS_THREAD.with(|a| a.set(Some(true)));
            allow_waiting_for_collation_answers();
            let db = Database::open_in_memory().unwrap();
            db.connection().query_row("SELECT 'a' = 'b' COLLATE refused", [], |r| r.get::<_, bool>(0)).is_ok()
        });
        let mut question = None;
        for _ in 0..500 {
            question = collation_question();
            if question.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let question = question.expect("the worker asks");
        assert_eq!(question, ("refused".to_owned(), true));
        answer_collation("refused", false, false);
        assert!(!worker.join().unwrap());
    }

    /// `/pattern/` filters and the REGEXP operator, also inside a view
    /// (the function is innocuous) and with invalid patterns.
    #[test]
    fn regular_expressions() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE r (s TEXT, n INTEGER); INSERT INTO r VALUES ('abc', 12), ('ABC', 7), ('xabcx', NULL), (NULL, 123);").unwrap();
        let schema = db.schema().unwrap();
        let source = db.browse_source(&schema, "r").unwrap();
        let columns = db.source_columns(&source).unwrap();
        let mut q = DataQuery::new(source);
        q.filters = vec!["/^a.c$/".into(), String::new()];
        assert_eq!(db.count_rows(&q, &columns).unwrap(), 1);
        q.filters = vec!["/(?i)^abc$/".into(), String::new()];
        assert_eq!(db.count_rows(&q, &columns).unwrap(), 2);
        q.filters = vec![String::new(), "/^1\\d+$/".into()];
        assert_eq!(db.count_rows(&q, &columns).unwrap(), 2, "numbers are matched as text");
        q.filters = vec!["/(/".into(), String::new()];
        assert!(db.count_rows(&q, &columns).is_err(), "invalid pattern");
        let n: i64 = db.connection().query_row("SELECT count(*) FROM r WHERE s REGEXP 'b'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        let null: Option<bool> = db.connection().query_row("SELECT NULL REGEXP 'a'", [], |r| r.get(0)).unwrap();
        assert_eq!(null, None);
        // A filter saved as a view keeps working.
        q.filters = vec!["/c$/".into(), String::new()];
        db.connection().execute_batch(&format!("CREATE VIEW v AS {}", q.view_select(&columns))).unwrap();
        let n: i64 = db.connection().query_row("SELECT count(*) FROM v", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }
}
