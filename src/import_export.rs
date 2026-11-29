//! Import and export: CSV files, SQL dumps and JSON.

use crate::i18n::tr;
use crate::trf;
use crate::db::{DataQuery, Database, DbError, DbResult, LogSource, ObjectKind, Schema};
use crate::sql::{quote_ident, quote_literal, value_to_sql_literal, value_to_text};
use rusqlite::types::Value;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// Number of rows fetched per batch while exporting.
const EXPORT_CHUNK: usize = 5000;

// ---------------------------------------------------------------------------
// CSV
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CsvOptions {
    pub header: bool,
    /// Any character, also one that is not ASCII.
    pub separator: char,
    /// `None` disables quoting.
    pub quote: Option<char>,
    pub trim_fields: bool,
    /// Writing: the characters that end a line ("\n", "\r\n", "\r" or
    /// any other text; empty means "\n").
    pub line_end: String,
    /// Import: the encoding of the file.
    pub encoding: crate::text_encoding::TextEncoding,
    /// Import: choose INTEGER and REAL columns from the data (otherwise all
    /// columns are TEXT).
    pub type_detection: bool,
    /// Import: numbers with a decimal comma ("1 234,5") are read as numbers.
    pub local_numbers: bool,
    /// Import into an existing table: empty fields stay empty instead of
    /// getting the column's default value.
    pub ignore_defaults: bool,
    /// Import: stop at an empty field of a NOT NULL column without default.
    pub fail_on_missing: bool,
    /// Import: what happens with rows that violate a UNIQUE constraint.
    pub on_conflict: Conflict,
    /// Import: replace characters other than letters, digits and `_` in
    /// the column names of a new table.
    pub sanitize_names: bool,
}

/// Conflict strategy of a CSV import (Abort import, Ignore row,
/// Replace existing row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Conflict {
    #[default]
    Abort,
    Ignore,
    Replace,
}

impl Default for CsvOptions {
    fn default() -> Self {
        CsvOptions {
            header: true,
            separator: ',',
            quote: Some('"'),
            trim_fields: true,
            line_end: "\n".into(),
            encoding: crate::text_encoding::TextEncoding::Utf8,
            type_detection: true,
            local_numbers: false,
            ignore_defaults: false,
            fail_on_missing: false,
            on_conflict: Conflict::Abort,
            sanitize_names: false,
        }
    }
}

/// Largest CSV file that is read into memory to change its encoding.
const MAX_RECODED_CSV: u64 = 1024 * 1024 * 1024;

/// "1 234,5" or "1.234,5" with a decimal comma as a number text ("1234.5"),
/// or `None` if the field is no such number.
fn local_number(field: &str) -> Option<String> {
    if !field.contains(',') {
        return None;
    }
    let candidate: String = field.chars().filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '.')).map(|c| if c == ',' { '.' } else { c }).collect();
    candidate.parse::<f64>().ok().filter(|f| f.is_finite()).map(|_| candidate)
}

/// Where CSV data comes from: a file or text (pasted from the clipboard).
#[derive(Debug, Clone, Copy)]
pub enum CsvSource<'a> {
    File(&'a Path),
    Text(&'a str),
}

/// A CSV reader whose records are lists of fields. The csv crate handles
/// one-byte separators and quotes only; other characters are replaced by
/// control characters that do not occur in the data before reading, and
/// back in the fields afterwards.
struct CsvInput<'a> {
    reader: csv::Reader<Box<dyn std::io::Read + 'a>>,
    /// (stand-in byte, character) pairs to put back into the fields.
    stand_ins: Vec<(char, char)>,
}

impl<'a> CsvInput<'a> {
    /// The records, each as a list of fields.
    fn records(&mut self) -> impl Iterator<Item = DbResult<Vec<String>>> + use<'_, 'a> {
        self.records_with_lines().map(|r| r.map(|(_, fields)| fields))
    }

    /// The records with the line each one starts on (counted from 1; a
    /// quoted field can span several lines).
    fn records_with_lines(&mut self) -> impl Iterator<Item = DbResult<(u64, Vec<String>)>> + use<'_, 'a> {
        let stand_ins = self.stand_ins.clone();
        self.reader.records().map(move |record| {
            let record = record?;
            let line = record.position().map_or(0, csv::Position::line);
            Ok((line, record
                .iter()
                .map(|field| {
                    let mut field = field.to_owned();
                    for (stand_in, c) in &stand_ins {
                        if field.contains(*stand_in) {
                            field = field.replace(*stand_in, &c.to_string());
                        }
                    }
                    field
                })
                .collect()))
        })
    }
}

fn csv_reader<'a>(source: CsvSource<'a>, opts: &CsvOptions) -> DbResult<CsvInput<'a>> {
    use crate::text_encoding::TextEncoding;
    let wide = !opts.separator.is_ascii() || opts.quote.is_some_and(|q| !q.is_ascii());
    let read_text = |path: &Path| -> DbResult<String> {
        if std::fs::metadata(path)?.len() > MAX_RECODED_CSV {
            return Err(tr("The file is too large to be converted from its encoding.").into());
        }
        let bytes = std::fs::read(path)?;
        let text = if opts.encoding == TextEncoding::Utf8 { String::from_utf8_lossy(&bytes).into_owned() } else { opts.encoding.decode(&bytes) };
        Ok(text.strip_prefix('\u{feff}').map(str::to_owned).unwrap_or(text))
    };
    let mut stand_ins = Vec::new();
    let (separator, quote, input): (u8, Option<u8>, Box<dyn std::io::Read + 'a>) = if wide {
        let mut text = match source {
            CsvSource::File(path) => read_text(path)?,
            CsvSource::Text(text) => text.to_owned(),
        };
        // Control characters other than tab and line breaks that the data
        // does not contain stand in for the wide characters.
        let mut free = (1u8..0x20).filter(|b| !matches!(b, b'\t' | b'\n' | b'\r') && !text.contains(char::from(*b))).collect::<Vec<u8>>().into_iter();
        let mut stand_in = |c: char| -> DbResult<u8> {
            if c.is_ascii() {
                return Ok(c as u8);
            }
            let b = free.next().ok_or(tr("The data contains too many control characters to read it with this separator or quote character."))?;
            text = text.replace(c, &char::from(b).to_string());
            stand_ins.push((char::from(b), c));
            Ok(b)
        };
        let separator = stand_in(opts.separator)?;
        let quote = opts.quote.map(&mut stand_in).transpose()?;
        (separator, quote, Box::new(std::io::Cursor::new(text.into_bytes())))
    } else {
        let input: Box<dyn std::io::Read + 'a> = match source {
            CsvSource::File(path) if opts.encoding != TextEncoding::Utf8 => Box::new(std::io::Cursor::new(read_text(path)?.into_bytes())),
            CsvSource::File(path) => Box::new(File::open(path)?),
            CsvSource::Text(text) => Box::new(text.as_bytes()),
        };
        (opts.separator as u8, opts.quote.map(|q| q as u8), input)
    };
    let mut builder = csv::ReaderBuilder::new();
    builder
        .has_headers(false)
        .flexible(true)
        .delimiter(separator)
        .trim(if opts.trim_fields { csv::Trim::All } else { csv::Trim::None });
    match quote {
        Some(q) => builder.quote(q).quoting(true),
        None => builder.quoting(false),
    };
    Ok(CsvInput { reader: builder.from_reader(input), stand_ins })
}

/// Read the first `max_rows` records for the import preview. The first
/// record is returned separately as header when `opts.header` is set.
pub fn csv_preview(source: CsvSource<'_>, opts: &CsvOptions, max_rows: usize) -> DbResult<(Vec<String>, Vec<Vec<String>>)> {
    let mut reader = csv_reader(source, opts)?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for record in reader.records().take(max_rows + 1) {
        rows.push(record?);
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    let header = if opts.header && !rows.is_empty() {
        let mut h = rows.remove(0);
        h.resize(width, String::new());
        h
    } else {
        rows.truncate(max_rows);
        Vec::new()
    };
    let header = make_column_names(&header, width, opts.sanitize_names);
    Ok((header, rows))
}

/// Turn header fields into unique, non-empty column names; with `sanitize`
/// other characters than letters, digits and `_` become `_`.
fn make_column_names(header: &[String], width: usize, sanitize: bool) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(width);
    for i in 0..width {
        let base = header.get(i).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| format!("field{}", i + 1));
        let base = if sanitize { base.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect() } else { base };
        let mut name = base.clone();
        let mut n = 1;
        while names.iter().any(|existing| existing.eq_ignore_ascii_case(&name)) {
            n += 1;
            name = format!("{base}_{n}");
        }
        names.push(name);
    }
    names
}

/// Whether a field is a number written with leading zeros ("007",
/// "-0123"); "0" and "0.5" are not.
fn has_leading_zero(field: &str) -> bool {
    let digits = field.trim().trim_start_matches(['+', '-']).as_bytes();
    digits.len() > 1 && digits[0] == b'0' && digits[1].is_ascii_digit()
}

#[derive(Clone, Copy, PartialEq)]
enum Inferred {
    Integer,
    Real,
    Text,
}

/// Import a CSV file into `table`. A new table is created when it does not
/// exist; column types are inferred from the data. Returns the number of
/// imported rows. All changes are part of the pending changes savepoint.
pub fn import_csv(db: &mut Database, schema: &Schema, source: CsvSource<'_>, table: &str, opts: &CsvOptions) -> DbResult<usize> {
    // First pass: column count, names and types.
    let mut reader = csv_reader(source, opts)?;
    let mut header: Vec<String> = Vec::new();
    let mut types: Vec<Inferred> = Vec::new();
    let mut first = true;
    let mut width = 0;
    for record in reader.records() {
        let record = record?;
        if first && opts.header {
            header = record;
            width = width.max(header.len());
            first = false;
            continue;
        }
        first = false;
        width = width.max(record.len());
        if types.len() < width {
            types.resize(width, Inferred::Integer);
        }
        for (i, field) in record.iter().enumerate() {
            if field.is_empty() {
                continue;
            }
            let field = field.as_str();
            let local = if opts.local_numbers { local_number(field) } else { None };
            let field = local.as_deref().unwrap_or(field);
            let t = &mut types[i];
            // Numbers with leading zeros ("0805", ZIP codes, phone numbers)
            // would lose them as numbers, so the column stays TEXT.
            if has_leading_zero(field) {
                *t = Inferred::Text;
            }
            if *t == Inferred::Integer && field.parse::<i64>().is_err() {
                *t = Inferred::Real;
            }
            if *t == Inferred::Real && field.parse::<f64>().map(|f| !f.is_finite()).unwrap_or(true) {
                *t = Inferred::Text;
            }
        }
    }
    if width == 0 {
        return Err(tr("The CSV file does not contain any data.").into());
    }
    types.resize(width, Inferred::Text);
    if !opts.type_detection {
        types.iter_mut().for_each(|t| *t = Inferred::Text);
    }

    let existing = schema.table(table);
    let columns: Vec<String> = match existing {
        Some(obj) => {
            let cols: Vec<String> = obj.visible_columns().map(|c| c.name.clone()).collect();
            // With column names in the first line that all name columns of
            // the table, the data goes into those columns, in any order; otherwise the columns are filled in order.
            let by_name: Option<Vec<String>> = (opts.header && header.len() == width)
                .then(|| header.iter().map(|h| cols.iter().find(|c| c.eq_ignore_ascii_case(h.trim())).cloned()).collect::<Option<Vec<_>>>())
                .flatten()
                .filter(|names| names.iter().enumerate().all(|(i, n)| !names[..i].contains(n)));
            if let Some(names) = by_name {
                names
            } else if cols.len() < width {
                return Err(DbError(trf!(
                    "The table '{table}' has {n} columns but the CSV file has {width}.",
                    table,
                    n = cols.len(),
                    width,
                )));
            } else {
                cols.into_iter().take(width).collect()
            }
        }
        None => make_column_names(&header, width, opts.sanitize_names),
    };
    // Existing tables: the default value (evaluated once) and NOT NULL of
    // each imported column.
    let mut defaults: Vec<Option<Value>> = vec![None; width];
    let mut not_null = vec![false; width];
    let mut fills = vec![Value::Text(String::new()); width];
    if let Some(obj) = existing {
        for (i, name) in columns.iter().enumerate() {
            let Some(col) = obj.columns.iter().find(|c| &c.name == name) else { continue };
            not_null[i] = col.not_null;
            if col.not_null {
                fills[i] = db.not_null_fill(&col.decl_type)?;
            }
            if let (Some(expr), false) = (&col.default, opts.ignore_defaults) {
                defaults[i] = db.connection().query_row(&format!("SELECT {expr}"), [], |r| r.get::<_, Value>(0)).ok();
            }
        }
    }
    db.atomic(|db| insert_csv_rows(db, source, opts, table, &columns, &types, existing.is_none(), &defaults, &not_null, &fills))
}

/// Create the table (if `create`) and insert the rows of the CSV data.
#[allow(clippy::too_many_arguments)]
fn insert_csv_rows(
    db: &mut Database,
    source: CsvSource<'_>,
    opts: &CsvOptions,
    table: &str,
    columns: &[String],
    types: &[Inferred],
    create: bool,
    defaults: &[Option<Value>],
    not_null: &[bool],
    fills: &[Value],
) -> DbResult<usize> {
    let width = columns.len();
    if create {
        let defs: Vec<String> = columns
            .iter()
            .zip(types)
            .map(|(c, t)| {
                let ty = match t {
                    Inferred::Integer => "INTEGER",
                    Inferred::Real => "REAL",
                    Inferred::Text => "TEXT",
                };
                format!("\t{} {ty}", quote_ident(c))
            })
            .collect();
        let create = format!("CREATE TABLE {} (\n{}\n);", quote_ident(table), defs.join(",\n"));
        db.execute_change_batch(&create)?;
    }

    let verb = match opts.on_conflict {
        Conflict::Abort => "INSERT",
        Conflict::Ignore => "INSERT OR IGNORE",
        Conflict::Replace => "INSERT OR REPLACE",
    };
    let insert = format!(
        "{verb} INTO \"main\".{} ({}) VALUES ({})",
        quote_ident(table),
        columns.iter().map(|c| quote_ident(c)).collect::<Vec<_>>().join(", "),
        vec!["?"; width].join(", ")
    );
    db.log_sql(LogSource::Application, &insert);
    let mut reader = csv_reader(source, opts)?;
    let mut count = 0;
    {
        let conn = db.connection();
        let mut stmt = conn.prepare(&insert)?;
        let mut skip_header = opts.header;
        for record in reader.records_with_lines() {
            let (line, record) = record?;
            if skip_header {
                skip_header = false;
                continue;
            }
            let mut values: Vec<Value> = Vec::with_capacity(width);
            for i in 0..width {
                let field = record.get(i).map_or("", String::as_str);
                // Empty fields: NULL in a new table; in
                // an existing one the column's default, else for NOT NULL
                // columns a value that fits them (0, the current date, an
                // empty text: `Database::not_null_fill`), else NULL.
                let value = if field.is_empty() {
                    match &defaults[i] {
                        _ if create => Value::Null,
                        Some(d) => d.clone(),
                        None if not_null[i] && opts.fail_on_missing => {
                            return Err(DbError(trf!("Missing value for the NOT NULL column '{column}' in line {line}.", column = columns[i], line)));
                        }
                        None if not_null[i] => fills[i].clone(),
                        None => Value::Null,
                    }
                } else {
                    match (opts.local_numbers && types[i] != Inferred::Text).then(|| local_number(field)).flatten() {
                        Some(n) => Value::Text(n),
                        None => Value::Text(field.to_owned()),
                    }
                };
                values.push(value);
            }
            // Say where the row that failed is.
            stmt.execute(rusqlite::params_from_iter(values.iter())).map_err(|e| DbError(trf!("Line {line}: {e}", line, e)))?;
            count += 1;
        }
    }
    Ok(count)
}

/// One CSV line with its line end. Fields are quoted when they contain
/// the separator, the quote character, a line break (any Unicode one) or
/// the line end (with
/// quote characters doubled), and a line of one empty field is written as
/// two quotes so that it is not an empty line.
pub fn csv_record<S: AsRef<str>>(fields: &[S], opts: &CsvOptions) -> String {
    let line_end = if opts.line_end.is_empty() { "\n" } else { opts.line_end.as_str() };
    let separator = opts.separator;
    let mut out = String::new();
    for (i, field) in fields.iter().enumerate() {
        let field = field.as_ref();
        if i > 0 {
            out.push(separator);
        }
        match opts.quote {
            // All Unicode line breaks (vertical tab, form feed, NEL, line
            // and paragraph separator too).
            Some(q) if field.contains([separator, q, '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}']) || field.contains(line_end) || (fields.len() == 1 && field.is_empty()) => {
                out.push(q);
                out.push_str(&field.replace(q, &format!("{q}{q}")));
                out.push(q);
            }
            _ => out.push_str(field),
        }
    }
    out.push_str(line_end);
    out
}

/// A value as a CSV field: binary BLOBs in Base64;
/// BLOBs that hold text as that text.
fn csv_field(value: &Value) -> String {
    match value {
        Value::Blob(b) if crate::sql::blob_text(b).is_none() => crate::sql::base64(b),
        v => value_to_text(v),
    }
}

/// Export the rows of a data query (table, view or query result) to CSV.
pub fn export_csv(db: &Database, query: &DataQuery, path: &Path, opts: &CsvOptions) -> DbResult<usize> {
    let mut rows = 0;
    crate::config::replace_file_with(path, None, |out| write_csv(db, query, out, opts).map(|n| rows = n))?;
    Ok(rows)
}

fn write_csv(db: &Database, query: &DataQuery, writer: &mut BufWriter<File>, opts: &CsvOptions) -> DbResult<usize> {
    let columns = db.source_columns(&query.source)?;
    // In the chosen encoding.
    let encode = |line: String| -> DbResult<Vec<u8>> {
        opts.encoding.encode(&line).map_err(|c| DbError(trf!("The character '{c}' cannot be stored in the encoding {encoding}.", c, encoding = opts.encoding.label())))
    };
    if opts.encoding.is_utf16() {
        // A byte order mark, so that programs recognise UTF-16.
        writer.write_all(&opts.encoding.encode("\u{feff}").unwrap_or_default())?;
    }
    if opts.header {
        writer.write_all(&encode(csv_record(&columns, opts))?)?;
    }
    let mut offset = 0;
    loop {
        let rows = db.fetch_rows(query, &columns, offset, EXPORT_CHUNK)?;
        for row in &rows {
            let fields: Vec<String> = row.values.iter().map(csv_field).collect();
            writer.write_all(&encode(csv_record(&fields, opts))?)?;
        }
        offset += rows.len();
        if rows.len() < EXPORT_CHUNK {
            break;
        }
    }
    Ok(offset)
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_value(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Integer(i) => i.to_string(),
        Value::Real(f) if f.is_finite() => format!("{f:?}"),
        Value::Real(_) => "null".into(),
        Value::Text(t) => json_string(t),
        // Base64.
        Value::Blob(b) => json_string(&crate::sql::base64(b)),
    }
}

/// Export a data query as a JSON array of objects.
pub fn export_json(db: &Database, query: &DataQuery, path: &Path, pretty: bool) -> DbResult<usize> {
    let mut rows = 0;
    crate::config::replace_file_with(path, None, |out| write_json(db, query, out, pretty).map(|n| rows = n))?;
    Ok(rows)
}

fn write_json(db: &Database, query: &DataQuery, out: &mut BufWriter<File>, pretty: bool) -> DbResult<usize> {
    let columns = db.source_columns(&query.source)?;
    let keys: Vec<String> = columns.iter().map(|c| json_string(c)).collect();
    let (nl, indent, sep) = if pretty { ("\n", "    ", ": ") } else { ("", "", ":") };
    write!(out, "[{nl}")?;
    let mut offset = 0;
    loop {
        let rows = db.fetch_rows(query, &columns, offset, EXPORT_CHUNK)?;
        for (i, row) in rows.iter().enumerate() {
            if offset + i > 0 {
                write!(out, ",{nl}")?;
            }
            write!(out, "{indent}{{")?;
            for (c, value) in row.values.iter().enumerate() {
                if c > 0 {
                    write!(out, ",")?;
                }
                if pretty {
                    write!(out, "{nl}{indent}{indent}")?;
                }
                write!(out, "{}{sep}{}", keys[c], json_value(value))?;
            }
            write!(out, "{nl}{indent}}}")?;
        }
        offset += rows.len();
        if rows.len() < EXPORT_CHUNK {
            break;
        }
    }
    write!(out, "{nl}]{nl}")?;
    Ok(offset)
}

// ---------------------------------------------------------------------------
// SQL dump
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DumpContent {
    SchemaAndData,
    SchemaOnly,
    DataOnly,
}

#[derive(Debug, Clone)]
pub struct SqlDumpOptions {
    pub content: DumpContent,
    /// Write column names in INSERT statements.
    pub column_names: bool,
    /// Use `CREATE TABLE IF NOT EXISTS` (keep old schema).
    pub if_not_exists: bool,
    /// Emit `DROP TABLE IF EXISTS` before each `CREATE TABLE`.
    pub drop_tables: bool,
    /// Several rows per INSERT statement (`VALUES (…),(…)`).
    pub multi_row_insert: bool,
    /// Keep original CREATE statements: when off, the statements in
    /// `normalized` are written instead (the statements as the parser
    /// sees them, without comments and in its layout).
    pub keep_original: bool,
    /// Normalized CREATE statements (without ';') by table or index name.
    pub normalized: std::collections::HashMap<String, String>,
}

impl Default for SqlDumpOptions {
    fn default() -> Self {
        SqlDumpOptions {
            content: DumpContent::SchemaAndData,
            column_names: true,
            if_not_exists: false,
            drop_tables: false,
            multi_row_insert: false,
            keep_original: false,
            normalized: Default::default(),
        }
    }
}

impl SqlDumpOptions {
    /// The CREATE statement written for an object: the original one, or
    /// the normalized one when there is one and originals are not kept.
    fn create_statement<'a>(&'a self, name: &str, original: &'a str) -> &'a str {
        match self.normalized.get(name) {
            Some(sql) if !self.keep_original => sql,
            _ => original,
        }
    }
}

/// Most rows and bytes of one INSERT statement with several rows (SQLite
/// limits a statement to 1 GB by default; smaller ones are easier to edit).
const MULTI_INSERT_ROWS: usize = 500;
const MULTI_INSERT_BYTES: usize = 1 << 20;

/// A statement with its `;`. After a `--` comment at the end, the `;` goes
/// on a new line; otherwise it would be part of the comment.
pub fn terminated(sql: &str) -> String {
    let ends_in_comment = crate::sql::tokenize(sql)
        .iter()
        .rev()
        .find(|t| t.kind != crate::sql::TokenKind::Whitespace)
        .is_some_and(|t| t.kind == crate::sql::TokenKind::Comment && sql[t.range.clone()].starts_with("--"));
    if ends_in_comment { format!("{sql}\n;") } else { format!("{sql};") }
}

fn add_if_not_exists(sql: &str, kind: ObjectKind) -> String {
    let keyword = kind.sql_keyword();
    // Insert `IF NOT EXISTS` after "CREATE [UNIQUE|TEMP|VIRTUAL] <KIND>".
    let upper = sql.to_ascii_uppercase();
    if upper.contains("IF NOT EXISTS") {
        return sql.to_owned();
    }
    if let Some(pos) = upper.find(keyword) {
        let end = pos + keyword.len();
        return format!("{} IF NOT EXISTS{}", &sql[..end], &sql[end..]);
    }
    sql.to_owned()
}

/// Write an SQL dump of the selected tables (and, with schema content, all
/// indices, views and triggers that belong to them).
pub fn export_sql(db: &Database, schema: &Schema, tables: &[String], path: &Path, opts: &SqlDumpOptions) -> DbResult<()> {
    crate::config::replace_file_with(path, None, |out| write_sql_dump(db, schema, tables, out, opts))
}

fn write_sql_dump(db: &Database, schema: &Schema, tables: &[String], out: &mut BufWriter<File>, opts: &SqlDumpOptions) -> DbResult<()> {
    writeln!(out, "BEGIN TRANSACTION;")?;
    let with_schema = opts.content != DumpContent::DataOnly;
    let with_data = opts.content != DumpContent::SchemaOnly;
    for name in tables {
        let Some(obj) = schema.table(name) else { continue };
        if name.to_ascii_lowercase().starts_with("sqlite_") {
            // SQLite's internal tables cannot be created.
            continue;
        }
        if with_schema {
            if let Some(sql) = &obj.sql {
                if opts.drop_tables {
                    writeln!(out, "DROP TABLE IF EXISTS {};", quote_ident(name))?;
                }
                let sql = opts.create_statement(name, sql);
                let sql = if opts.if_not_exists { add_if_not_exists(sql, ObjectKind::Table) } else { sql.to_owned() };
                writeln!(out, "{}", terminated(&sql))?;
            }
        }
        if with_data && name != "sqlite_sequence" && !name.starts_with("sqlite_stat") {
            let columns: Vec<String> = obj.columns.iter().filter(|c| c.hidden == 0).map(|c| c.name.clone()).collect();
            let query = DataQuery::new(crate::db::DataSource::Table {
                schema: "main".into(),
                name: name.clone(),
                columns: columns.clone(),
                key_columns: None,
            });
            let prefix = if opts.column_names {
                format!("INSERT INTO {} ({}) VALUES ", quote_ident(name), columns.iter().map(|c| quote_ident(c)).collect::<Vec<_>>().join(","))
            } else {
                format!("INSERT INTO {} VALUES ", quote_ident(name))
            };
            // Rows of the INSERT statement being written (multi-row mode).
            let mut pending: Vec<String> = Vec::new();
            let mut pending_bytes = 0;
            let flush = |out: &mut BufWriter<File>, pending: &mut Vec<String>, bytes: &mut usize| -> std::io::Result<()> {
                if !pending.is_empty() {
                    writeln!(out, "{prefix}{};", pending.join(",\n"))?;
                    pending.clear();
                    *bytes = 0;
                }
                Ok(())
            };
            let mut offset = 0;
            loop {
                let rows = db.fetch_rows(&query, &columns, offset, EXPORT_CHUNK)?;
                for row in &rows {
                    let values: Vec<String> = row.values.iter().map(value_to_sql_literal).collect();
                    let tuple = format!("({})", values.join(","));
                    if opts.multi_row_insert {
                        pending_bytes += tuple.len();
                        pending.push(tuple);
                        if pending.len() >= MULTI_INSERT_ROWS || pending_bytes >= MULTI_INSERT_BYTES {
                            flush(out, &mut pending, &mut pending_bytes)?;
                        }
                    } else {
                        writeln!(out, "{prefix}{tuple};")?;
                    }
                }
                offset += rows.len();
                if rows.len() < EXPORT_CHUNK {
                    break;
                }
            }
            flush(out, &mut pending, &mut pending_bytes)?;
        }
    }
    // The AUTOINCREMENT counters of the exported tables, as the sqlite3
    // shell's .dump writes them.
    if with_data && schema.table("sqlite_sequence").is_some() {
        let mut stmt = db.connection().prepare("SELECT name, seq FROM main.sqlite_sequence")?;
        let rows: Vec<(String, Value)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        let rows: Vec<&(String, Value)> = rows.iter().filter(|(t, _)| tables.iter().any(|x| x == t)).collect();
        if !rows.is_empty() {
            writeln!(out, "DELETE FROM sqlite_sequence;")?;
            for (t, seq) in rows {
                writeln!(out, "INSERT INTO sqlite_sequence VALUES({},{});", quote_literal(t), value_to_sql_literal(seq))?;
            }
        }
    }
    if with_schema {
        for kind in [ObjectKind::Index, ObjectKind::View, ObjectKind::Trigger] {
            for obj in schema.of_kind(kind) {
                let belongs = kind == ObjectKind::View || tables.iter().any(|t| t == &obj.table);
                if let (true, Some(sql)) = (belongs, &obj.sql) {
                    if opts.drop_tables {
                        writeln!(out, "DROP {} IF EXISTS {};", kind.sql_keyword(), quote_ident(&obj.name))?;
                    }
                    let sql = opts.create_statement(&obj.name, sql);
                    let sql = if opts.if_not_exists { add_if_not_exists(sql, kind) } else { sql.to_owned() };
                    writeln!(out, "{}", terminated(&sql))?;
                }
            }
        }
    }
    writeln!(out, "COMMIT;")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> std::path::PathBuf {
        crate::test_dir("import_export")
    }

    /// Separators and quotes that are not ASCII, also in
    /// data that contains the stand-in characters' neighbours.
    #[test]
    fn csv_with_wide_separator_and_quote() {
        let opts = CsvOptions { separator: '§', quote: Some('¦'), header: false, ..Default::default() };
        let fields = ["a§b", "say ¦hi¦", "plain", "x,\"y\"\u{1}"];
        let line = csv_record(&fields, &opts);
        assert_eq!(line, "¦a§b¦§¦say ¦¦hi¦¦¦§plain§x,\"y\"\u{1}\n");
        let (_, rows) = csv_preview(CsvSource::Text(&line), &opts, 10).unwrap();
        assert_eq!(rows, vec![fields.iter().map(|f| f.to_string()).collect::<Vec<_>>()]);
        // An ASCII separator with a wide quote, and a wide separator alone.
        let opts = CsvOptions { separator: ';', quote: Some('«'), header: false, ..Default::default() };
        let (_, rows) = csv_preview(CsvSource::Text("«a;b«;c;\"d\"\n"), &opts, 10).unwrap();
        assert_eq!(rows, vec![vec!["a;b".to_owned(), "c".into(), "\"d\"".into()]]);
        let opts = CsvOptions { separator: '→', quote: None, header: false, ..Default::default() };
        let (_, rows) = csv_preview(CsvSource::Text("1→2\n3→4"), &opts, 10).unwrap();
        assert_eq!(rows, vec![vec!["1".to_owned(), "2".into()], vec!["3".into(), "4".into()]]);
    }

    /// Numbers with leading zeros keep them: the column becomes TEXT.
    #[test]
    fn csv_import_keeps_leading_zeros() {
        let mut db = Database::open_in_memory().unwrap();
        let schema = db.schema().unwrap();
        let data = "zip,n,r\n0805,0,0.5\n1234,7,-0.25\n";
        import_csv(&mut db, &schema, CsvSource::Text(data), "z", &CsvOptions::default()).unwrap();
        let types: Vec<String> = db.connection().prepare("SELECT type FROM pragma_table_info('z')").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(types, ["TEXT", "INTEGER", "REAL"]);
        let zip: String = db.connection().query_row("SELECT zip FROM z WHERE rowid = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(zip, "0805");
    }

    /// A dump can be imported again: views ending with a comment
    /// and AUTOINCREMENT counters.
    #[test]
    fn sql_dump_reimports() {
        let dir = crate::test_dir("sql_dump_reimports");
        let db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch("CREATE TABLE a(id INTEGER PRIMARY KEY AUTOINCREMENT, t); INSERT INTO a(t) VALUES ('x'), ('y'); DELETE FROM a WHERE id = 2; CREATE VIEW v AS SELECT * FROM a -- a comment\n;")
            .unwrap();
        let schema = db.schema().unwrap();
        let path = dir.join("dump.sql");
        export_sql(&db, &schema, &["a".to_owned(), "sqlite_sequence".to_owned()], &path, &SqlDumpOptions { keep_original: true, ..Default::default() }).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let back = rusqlite::Connection::open_in_memory().unwrap();
        back.execute_batch(&text).unwrap();
        let seq: i64 = back.query_row("SELECT seq FROM sqlite_sequence WHERE name = 'a'", [], |r| r.get(0)).unwrap();
        assert_eq!(seq, 2);
        let n: i64 = back.query_row("SELECT count(*) FROM v", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// CSV export in another encoding, and binary BLOBs in
    /// Base64.
    #[test]
    fn csv_export_encoding_and_blobs() {
        let dir = crate::test_dir("csv_export_encoding");
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t(a, b); INSERT INTO t VALUES ('café', x'00FF');").unwrap();
        let q = DataQuery::new(crate::db::DataSource::Table { schema: "main".into(), name: "t".into(), columns: vec!["a".into(), "b".into()], key_columns: None });
        let path = dir.join("t.csv");
        let opts = CsvOptions { encoding: crate::text_encoding::TextEncoding::Latin1, ..Default::default() };
        export_csv(&db, &q, &path, &opts).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"a,b\ncaf\xE9,AP8=\n");
        db.connection().execute_batch("INSERT INTO t VALUES ('€', NULL);").unwrap();
        assert!(export_csv(&db, &q, &path, &opts).is_err(), "€ is not in Latin-1");
        // A failed export keeps the file of the last one
        // and leaves no temporary file behind.
        assert_eq!(std::fs::read(&path).unwrap(), b"a,b\ncaf\xE9,AP8=\n");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Import into an existing table by the names in the header line.
    #[test]
    fn csv_import_by_header_names() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE inv(id INTEGER, name TEXT, total REAL);").unwrap();
        let schema = db.schema().unwrap();
        import_csv(&mut db, &schema, CsvSource::Text("Total,ID,name\n9.5,1,x\n"), "inv", &CsvOptions::default()).unwrap();
        let row: (i64, String, f64) = db.connection().query_row("SELECT id, name, total FROM inv", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(row, (1, "x".into(), 9.5));
        // Other names: by position, as before.
        import_csv(&mut db, &schema, CsvSource::Text("a,b,c\n2,y,1.5\n"), "inv", &CsvOptions::default()).unwrap();
        let n: i64 = db.connection().query_row("SELECT count(*) FROM inv WHERE id = 2 AND name = 'y'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn csv_quotes_unicode_line_breaks() {
        let opts = CsvOptions { separator: '\t', ..Default::default() };
        assert_eq!(csv_record(&["a\u{2028}b", "c"], &opts), "\"a\u{2028}b\"\tc\n");
        assert_eq!(csv_record(&["x\u{85}"], &opts), "\"x\u{85}\"\n");
    }

    #[test]
    fn csv_round_trip_and_dump() {
        let dir = temp_dir();
        let csv_path = dir.join("in.csv");
        std::fs::write(&csv_path, "id,name,score\n1,\"Smith, J\",2.5\n2,O'Neil,\n").unwrap();
        let mut db = Database::open_in_memory().unwrap();
        let schema = db.schema().unwrap();
        let n = import_csv(&mut db, &schema, CsvSource::File(&csv_path), "people", &CsvOptions::default()).unwrap();
        // Pasted text is imported the same way.
        let schema = db.schema().unwrap();
        let pasted = "name;age\nCarol;41\n";
        let opts = CsvOptions { separator: ';', ..Default::default() };
        assert_eq!(csv_preview(CsvSource::Text(pasted), &opts, 5).unwrap().0, ["name", "age"]);
        assert_eq!(import_csv(&mut db, &schema, CsvSource::Text(pasted), "pasted", &opts).unwrap(), 1);
        assert_eq!(n, 2);
        db.write_changes().unwrap();
        let schema = db.schema().unwrap();
        let t = schema.table("people").unwrap();
        assert_eq!(t.columns[0].decl_type, "INTEGER");
        assert_eq!(t.columns[2].decl_type, "REAL");

        let source = db.browse_source(&schema, "people").unwrap();
        let out = dir.join("out.csv");
        export_csv(&db, &DataQuery::new(source.clone()), &out, &CsvOptions::default()).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        assert_eq!(text, "id,name,score\n1,\"Smith, J\",2.5\n2,O'Neil,\n");
        // Line ends of several characters; fields containing them are quoted.
        let opts = CsvOptions { line_end: "<br>".into(), separator: ';', ..Default::default() };
        export_csv(&db, &DataQuery::new(source.clone()), &out, &opts).unwrap();
        let text = std::fs::read_to_string(&out).unwrap();
        assert_eq!(text, "id;name;score<br>1;Smith, J;2.5<br>2;O'Neil;<br>");
        assert_eq!(csv_record(&["a<br>b", "say \"hi\"", "x"], &opts), "\"a<br>b\";\"say \"\"hi\"\"\";x<br>");
        assert_eq!(csv_record(&[""], &CsvOptions { line_end: "\r\n".into(), ..Default::default() }), "\"\"\r\n");
        assert_eq!(csv_record(&["a,b"], &CsvOptions { quote: None, ..Default::default() }), "a,b\n");

        let json = dir.join("out.json");
        export_json(&db, &DataQuery::new(source), &json, false).unwrap();
        let text = std::fs::read_to_string(&json).unwrap();
        assert_eq!(text, "[{\"id\":1,\"name\":\"Smith, J\",\"score\":2.5},{\"id\":2,\"name\":\"O'Neil\",\"score\":null}]");

        let dump = dir.join("dump.sql");
        export_sql(&db, &schema, &["people".into()], &dump, &SqlDumpOptions::default()).unwrap();
        let sql = std::fs::read_to_string(&dump).unwrap();
        assert!(sql.contains("INSERT INTO \"people\" (\"id\",\"name\",\"score\") VALUES (2,'O''Neil',NULL);"));

        // The dump can be re-imported.
        let db2 = Database::open_in_memory().unwrap();
        db2.connection().execute_batch(&sql).unwrap();
        let count: i64 = db2.connection().query_row("SELECT count(*) FROM people", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 2);
        std::fs::remove_dir_all(dir).ok();
    }

    /// Encoding, decimal commas, no type detection, sanitized names,
    /// defaults, missing values and conflict strategies of the CSV import.
    #[test]
    fn csv_import_options() {
        let dir = crate::test_dir("import_options");
        let latin1 = dir.join("latin1.csv");
        // "Ström;1,5" in ISO-8859-1.
        std::fs::write(&latin1, b"na me;value\nStr\xf6m;1,5\n").unwrap();
        let mut db = Database::open_in_memory().unwrap();
        let schema = db.schema().unwrap();
        let opts = CsvOptions {
            separator: ';',
            encoding: crate::text_encoding::TextEncoding::Latin1,
            local_numbers: true,
            sanitize_names: true,
            ..Default::default()
        };
        import_csv(&mut db, &schema, CsvSource::File(&latin1), "l", &opts).unwrap();
        let (name, value): (String, f64) = db.connection().query_row("SELECT na_me, value FROM l", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((name.as_str(), value), ("Ström", 1.5));

        let plain = dir.join("plain.csv");
        std::fs::write(&plain, "a,b\n1,2\n").unwrap();
        let schema = db.schema().unwrap();
        import_csv(&mut db, &schema, CsvSource::File(&plain), "t", &CsvOptions { type_detection: false, ..Default::default() }).unwrap();
        let ty: String = db.connection().query_row("SELECT type FROM pragma_table_info('t') WHERE name = 'a'", [], |r| r.get(0)).unwrap();
        assert_eq!(ty, "TEXT");

        // Existing table: defaults for empty fields, NOT NULL and conflicts.
        db.connection().execute_batch("CREATE TABLE e (id INTEGER PRIMARY KEY, n TEXT NOT NULL, d TEXT DEFAULT 'dflt');").unwrap();
        let rows = dir.join("rows.csv");
        std::fs::write(&rows, "id,n,d\n1,x,\n").unwrap();
        let schema = db.schema().unwrap();
        import_csv(&mut db, &schema, CsvSource::File(&rows), "e", &CsvOptions::default()).unwrap();
        let d: String = db.connection().query_row("SELECT d FROM e WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(d, "dflt");
        assert!(import_csv(&mut db, &schema, CsvSource::File(&rows), "e", &CsvOptions::default()).is_err(), "abort on a conflict");
        std::fs::write(&rows, "id,n,d\n1,y,z\n2,w,v\n").unwrap();
        let n = import_csv(&mut db, &schema, CsvSource::File(&rows), "e", &CsvOptions { on_conflict: Conflict::Ignore, ..Default::default() }).unwrap();
        assert_eq!(n, 2);
        let n_value: String = db.connection().query_row("SELECT n FROM e WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(n_value, "x", "ignored");
        import_csv(&mut db, &schema, CsvSource::File(&rows), "e", &CsvOptions { on_conflict: Conflict::Replace, ..Default::default() }).unwrap();
        let n_value: String = db.connection().query_row("SELECT n FROM e WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(n_value, "y", "replaced");
        std::fs::write(&rows, "id,n,d\n3,,z\n").unwrap();
        let err = import_csv(&mut db, &schema, CsvSource::File(&rows), "e", &CsvOptions { fail_on_missing: true, ..Default::default() }).unwrap_err();
        assert!(err.to_string().contains("line 2"), "{err}");
        let count: i64 = db.connection().query_row("SELECT count(*) FROM e", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 2, "a failed import changes nothing");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn multi_row_insert_dump() {
        let dir = crate::test_dir("multi_row_insert");
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE m (a); INSERT INTO m VALUES (1), (2), ('x');").unwrap();
        let schema = db.schema().unwrap();
        let path = dir.join("multi.sql");
        export_sql(&db, &schema, &["m".into()], &path, &SqlDumpOptions { multi_row_insert: true, ..Default::default() }).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("INSERT INTO").count(), 1, "{text}");
        assert!(text.contains("(1),\n(2),\n('x');"), "{text}");
        let copy = Database::open_in_memory().unwrap();
        copy.connection().execute_batch(&text).unwrap();
        let n: i64 = copy.connection().query_row("SELECT count(*) FROM m", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
        db.vacuum_schema("main").unwrap();
        std::fs::remove_dir_all(dir).ok();
    }

    /// Empty fields follow the import rules; errors name the line of
    /// the row; rows keep their order; names
    /// come from the header; text that looks like SQL is data.
    #[test]
    fn csv_import_rules() {
        let mut db = Database::open_in_memory().unwrap();
        let schema = db.schema().unwrap();
        let text = "name,n,note\n\"Robert'); DROP TABLE x;--\",3,\na,,\"two\nlines\"\nc,1,z\n";
        import_csv(&mut db, &schema, CsvSource::Text(text), "new", &CsvOptions::default()).unwrap();
        let rows: Vec<(String, Option<i64>, Option<String>)> = db
            .connection()
            .prepare("SELECT name, n, note FROM new ORDER BY rowid")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows[0], ("Robert'); DROP TABLE x;--".into(), Some(3), None), "empty fields of a new table are NULL");
        assert_eq!(rows[1], ("a".into(), None, Some("two\nlines".into())));
        assert_eq!(rows[2].0, "c");

        db.connection().execute_batch("CREATE TABLE e (a INTEGER NOT NULL, b TEXT NOT NULL, c TEXT, d INT DEFAULT 7, u UNIQUE);").unwrap();
        let schema = db.schema().unwrap();
        import_csv(&mut db, &schema, CsvSource::Text(",,,,1\n"), "e", &CsvOptions { header: false, ..Default::default() }).unwrap();
        let row: (i64, String, Option<String>, i64) = db.connection().query_row("SELECT a, b, c, d FROM e", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!(row, (0, String::new(), None, 7));
        let e = import_csv(&mut db, &schema, CsvSource::Text("1,x,,,2\n2,\"a\nb\",,,3\n3,y,,,2\n"), "e", &CsvOptions { header: false, ..Default::default() }).unwrap_err();
        assert!(e.to_string().starts_with("Line 4:"), "{e}");
        let n: i64 = db.connection().query_row("SELECT count(*) FROM e", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "nothing of the failed import is kept");
    }
}
