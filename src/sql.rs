//! SQL text utilities: identifier quoting, a lightweight SQLite tokenizer
//! (used for statement splitting and syntax highlighting), value formatting
//! and the Browse Data filter syntax.
//!
//! Everything that ends up inside generated SQL goes through [`quote_ident`]
//! or is bound as a statement parameter, so table, column and filter values
//! coming from a database file or the user can never break out of their
//! intended position in a statement.

use rusqlite::types::Value;
use std::ops::Range;

/// Quote an SQL identifier (table, column, index ...) with double quotes,
/// doubling any embedded quote characters.
pub fn quote_ident(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    out.push('"');
    for ch in name.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// Quote a string as an SQL string literal.
pub fn quote_literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// Render a value as an SQL literal (used by the SQL dump exporter).
pub fn value_to_sql_literal(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::Integer(i) => i.to_string(),
        Value::Real(f) => {
            if f.is_nan() {
                "NULL".to_owned()
            } else if f.is_infinite() {
                if *f > 0.0 { "9e999".to_owned() } else { "-9e999".to_owned() }
            } else {
                let s = format!("{f:?}");
                // `{:?}` always yields a decimal point or exponent, which keeps
                // the REAL type when the dump is re-imported.
                s
            }
        }
        Value::Text(t) => quote_literal(t),
        Value::Blob(b) => format!("X'{}'", hex_string(b)),
    }
}

/// Hexadecimal representation of a byte slice (upper case, no separators).
pub fn hex_string(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[(b >> 4) as usize] as char);
        s.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    s
}

/// Human readable display form of a value as shown in the data grids.
/// BLOBs that contain text are shown as that text.
pub fn value_display(value: &Value, null_text: &str) -> String {
    match value {
        Value::Null => null_text.to_owned(),
        Value::Integer(i) => i.to_string(),
        Value::Real(f) => real_text(*f),
        Value::Text(t) => t.clone(),
        Value::Blob(b) => blob_text(b).map_or_else(|| "BLOB".to_owned(), str::to_owned),
    }
}

/// A REAL value as text, laid out like SQLite writes it:
/// always with a decimal point ("3.0"), and with an exponent of at least
/// two digits for very large or small numbers ("1.0e+20", "2.5e-05"). The
/// digits are the shortest that read back as the same number, so the text
/// keeps the value and its type when it is entered again.
pub fn real_text(f: f64) -> String {
    if f.is_nan() {
        return "NaN".to_owned();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Inf".to_owned() } else { "-Inf".to_owned() };
    }
    if f == 0.0 {
        return "0.0".to_owned();
    }
    // `{:e}` gives the shortest round-trip digits, e.g. "-1.2345e-7".
    let sci = format!("{f:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let (sign, mantissa) = mantissa.strip_prefix('-').map_or(("", mantissa), |m| ("-", m));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    if !(-4..17).contains(&exp) {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        let exp_sign = if exp < 0 { '-' } else { '+' };
        return format!("{sign}{first}.{rest}e{exp_sign}{:02}", exp.unsigned_abs());
    }
    if exp < 0 {
        let zeros = "0".repeat(exp.unsigned_abs() as usize - 1);
        return format!("{sign}0.{zeros}{digits}");
    }
    let int_len = exp as usize + 1;
    if digits.len() <= int_len {
        format!("{sign}{digits}{}.0", "0".repeat(int_len - digits.len()))
    } else {
        format!("{sign}{}.{}", &digits[..int_len], &digits[int_len..])
    }
}

/// The text of a BLOB that holds only text (valid UTF-8 without NUL bytes,
/// and not an image), or `None` for binary data.
pub fn blob_text(bytes: &[u8]) -> Option<&str> {
    if bytes.contains(&0) || crate::cell_format::image_format(bytes).is_some() {
        return None;
    }
    std::str::from_utf8(bytes).ok()
}

/// Standard Base64 (RFC 4648, with padding), used for BLOBs in CSV
/// and JSON exports.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Whether a value is binary data (a BLOB that is not text).
pub fn is_binary(value: &Value) -> bool {
    matches!(value, Value::Blob(b) if blob_text(b).is_none())
}

/// Value as plain text for clipboard and CSV export (BLOBs as hex).
pub fn value_to_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Integer(i) => i.to_string(),
        Value::Real(f) => real_text(*f),
        Value::Text(t) => t.clone(),
        Value::Blob(b) => match std::str::from_utf8(b) {
            Ok(s) => s.to_owned(),
            Err(_) => hex_string(b),
        },
    }
}

// ---------------------------------------------------------------------------
// Tokenizer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Whitespace,
    Comment,
    /// String literal in single quotes.
    String,
    /// Identifier in double quotes, backticks or square brackets.
    QuotedIdent,
    /// Unquoted word that is an SQL keyword.
    Keyword,
    /// Unquoted word that is not a keyword.
    Ident,
    Number,
    /// Blob literal, `X'0A0B'`.
    Blob,
    /// `?`, `?NNN`, `:name`, `@name`, `$name`.
    Parameter,
    Semicolon,
    LParen,
    RParen,
    Operator,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub range: Range<usize>,
}

/// SQLite keywords (see <https://sqlite.org/lang_keywords.html>) plus the
/// common type names, which are highlighted the same way.
pub const KEYWORDS: &[&str] = &[
    "ABORT", "ACTION", "ADD", "AFTER", "ALL", "ALTER", "ALWAYS", "ANALYZE", "AND", "AS", "ASC",
    "ATTACH", "AUTOINCREMENT", "BEFORE", "BEGIN", "BETWEEN", "BY", "CASCADE", "CASE", "CAST",
    "CHECK", "COLLATE", "COLUMN", "COMMIT", "CONFLICT", "CONSTRAINT", "CREATE", "CROSS", "CURRENT",
    "CURRENT_DATE", "CURRENT_TIME", "CURRENT_TIMESTAMP", "DATABASE", "DEFAULT", "DEFERRABLE",
    "DEFERRED", "DELETE", "DESC", "DETACH", "DISTINCT", "DO", "DROP", "EACH", "ELSE", "END",
    "ESCAPE", "EXCEPT", "EXCLUDE", "EXCLUSIVE", "EXISTS", "EXPLAIN", "FAIL", "FILTER", "FIRST",
    "FOLLOWING", "FOR", "FOREIGN", "FROM", "FULL", "GENERATED", "GLOB", "GROUP", "GROUPS",
    "HAVING", "IF", "IGNORE", "IMMEDIATE", "IN", "INDEX", "INDEXED", "INITIALLY", "INNER",
    "INSERT", "INSTEAD", "INTERSECT", "INTO", "IS", "ISNULL", "JOIN", "KEY", "LAST", "LEFT",
    "LIKE", "LIMIT", "MATCH", "MATERIALIZED", "NATURAL", "NO", "NOT", "NOTHING", "NOTNULL",
    "NULL", "NULLS", "OF", "OFFSET", "ON", "OR", "ORDER", "OTHERS", "OUTER", "OVER", "PARTITION",
    "PLAN", "PRAGMA", "PRECEDING", "PRIMARY", "QUERY", "RAISE", "RANGE", "RECURSIVE",
    "REFERENCES", "REGEXP", "REINDEX", "RELEASE", "RENAME", "REPLACE", "RESTRICT", "RETURNING",
    "RIGHT", "ROLLBACK", "ROW", "ROWID", "ROWS", "SAVEPOINT", "SELECT", "SET", "STRICT", "TABLE",
    "TEMP", "TEMPORARY", "THEN", "TIES", "TO", "TRANSACTION", "TRIGGER", "UNBOUNDED", "UNION",
    "UNIQUE", "UPDATE", "USING", "VACUUM", "VALUES", "VIEW", "VIRTUAL", "WHEN", "WHERE", "WINDOW",
    "WITH", "WITHOUT", "TRUE", "FALSE",
    // Type names
    "INTEGER", "INT", "TEXT", "BLOB", "REAL", "NUMERIC", "BOOLEAN", "DATE", "DATETIME",
    "VARCHAR", "CHAR", "DOUBLE", "FLOAT", "DECIMAL", "BIGINT", "ANY",
];

pub fn is_keyword(word: &str) -> bool {
    KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(word))
}

/// Split SQL text into tokens. The tokenizer never fails: unterminated
/// strings or comments simply extend to the end of the input.
pub fn tokenize(sql: &str) -> Vec<Token> {
    let bytes = sql.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    let len = bytes.len();

    // Advance to the next char boundary after `pos` (for non-ASCII input).
    let next_char = |pos: usize| -> usize {
        let mut p = pos + 1;
        while p < len && !sql.is_char_boundary(p) {
            p += 1;
        }
        p
    };

    while i < len {
        let start = i;
        let c = bytes[i];
        let kind = if c.is_ascii_whitespace() {
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            TokenKind::Whitespace
        } else if c == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            TokenKind::Comment
        } else if c == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i < len && !(bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            TokenKind::Comment
        } else if c == b'\'' || c == b'"' || c == b'`' {
            // Quoted, with the quote character doubled as escape.
            i += 1;
            loop {
                if i >= len {
                    break;
                }
                if bytes[i] == c {
                    if i + 1 < len && bytes[i + 1] == c {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            if c == b'\'' { TokenKind::String } else { TokenKind::QuotedIdent }
        } else if c == b'[' {
            while i < len && bytes[i] != b']' {
                i += 1;
            }
            i = (i + 1).min(len);
            TokenKind::QuotedIdent
        } else if (c == b'x' || c == b'X') && i + 1 < len && bytes[i + 1] == b'\'' {
            i += 2;
            while i < len && bytes[i] != b'\'' {
                i += 1;
            }
            i = (i + 1).min(len);
            TokenKind::Blob
        } else if c.is_ascii_digit() || (c == b'.' && i + 1 < len && bytes[i + 1].is_ascii_digit()) {
            if c == b'0' && i + 1 < len && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
                i += 2;
                while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
            } else {
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b'_') {
                    i += 1;
                }
                if i < len && (bytes[i] == b'e' || bytes[i] == b'E') {
                    let mut j = i + 1;
                    if j < len && (bytes[j] == b'+' || bytes[j] == b'-') {
                        j += 1;
                    }
                    if j < len && bytes[j].is_ascii_digit() {
                        i = j;
                        while i < len && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                }
            }
            TokenKind::Number
        } else if c == b'?' || ((c == b':' || c == b'@' || c == b'$') && i + 1 < len && is_ident_byte(bytes[i + 1])) {
            i += 1;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            TokenKind::Parameter
        } else if is_ident_start(c) {
            while i < len && (is_ident_byte(bytes[i]) || bytes[i] >= 0x80) {
                i = next_char(i);
            }
            if is_keyword(&sql[start..i]) { TokenKind::Keyword } else { TokenKind::Ident }
        } else if c == b';' {
            i += 1;
            TokenKind::Semicolon
        } else if c == b'(' {
            i += 1;
            TokenKind::LParen
        } else if c == b')' {
            i += 1;
            TokenKind::RParen
        } else {
            i = next_char(i);
            TokenKind::Operator
        };
        tokens.push(Token { kind, range: start..i });
    }
    tokens
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_' || c >= 0x80
}

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// Split SQL text into the byte ranges of the individual statements
/// (without the terminating semicolon). Statements that only consist of
/// whitespace or comments are skipped. `CREATE TRIGGER ... BEGIN ... END;`
/// bodies are kept together.
pub fn split_statements(sql: &str) -> Vec<Range<usize>> {
    let tokens = tokenize(sql);
    let mut result = Vec::new();
    let mut stmt_start: Option<usize> = None;
    // Significant (non-whitespace, non-comment) words of the current statement,
    // used to detect CREATE [TEMP] TRIGGER.
    let mut leading_words: Vec<String> = Vec::new();
    let mut is_trigger = false;
    let mut depth: i32 = 0; // BEGIN/CASE ... END nesting inside a trigger
    let mut begun = false;

    for tok in &tokens {
        match tok.kind {
            TokenKind::Whitespace | TokenKind::Comment => continue,
            _ => {}
        }
        if stmt_start.is_none() {
            if tok.kind == TokenKind::Semicolon {
                continue;
            }
            stmt_start = Some(tok.range.start);
            leading_words.clear();
            is_trigger = false;
            depth = 0;
            begun = false;
        }
        let text = &sql[tok.range.clone()];
        if leading_words.len() < 4 && matches!(tok.kind, TokenKind::Keyword | TokenKind::Ident) {
            leading_words.push(text.to_ascii_uppercase());
            let w: Vec<&str> = leading_words.iter().map(String::as_str).collect();
            if matches!(w.as_slice(), ["CREATE", "TRIGGER"] | ["CREATE", "TEMP", "TRIGGER"] | ["CREATE", "TEMPORARY", "TRIGGER"]) {
                is_trigger = true;
            }
        }
        if is_trigger && tok.kind == TokenKind::Keyword {
            if text.eq_ignore_ascii_case("BEGIN") || text.eq_ignore_ascii_case("CASE") {
                depth += 1;
                begun = true;
            } else if text.eq_ignore_ascii_case("END") {
                depth -= 1;
            }
        }
        if tok.kind == TokenKind::Semicolon && (!is_trigger || (begun && depth <= 0)) {
            if let Some(s) = stmt_start.take() {
                result.push(s..tok.range.start);
            }
        }
    }
    if let Some(s) = stmt_start {
        // Trim trailing whitespace/comments of the last statement.
        let mut end = sql.len();
        for tok in tokens.iter().rev() {
            if matches!(tok.kind, TokenKind::Whitespace | TokenKind::Comment) && tok.range.start >= s {
                end = tok.range.start;
            } else {
                break;
            }
        }
        if end > s {
            result.push(s..end);
        }
    }
    result
}

/// The first keyword of a statement in upper case (e.g. `SELECT`).
pub fn first_keyword(sql: &str) -> String {
    tokenize(sql)
        .into_iter()
        .find(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .map(|t| sql[t.range].to_ascii_uppercase())
        .unwrap_or_default()
}

/// True if a `CREATE TABLE` statement declares the table `WITHOUT ROWID`.
/// Put `schema` in front of the object name of a `CREATE INDEX`, `CREATE
/// TRIGGER` or `CREATE VIEW` statement as stored in `sqlite_master` (which
/// names no schema), so it is recreated in that database. Statements for
/// `main`, statements that already name a schema and other statements are
/// returned unchanged.
pub fn with_schema(create_sql: &str, schema: &str) -> String {
    if schema == "main" {
        return create_sql.to_owned();
    }
    let toks: Vec<Token> = tokenize(create_sql).into_iter().filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment)).collect();
    let word = |i: usize| toks.get(i).filter(|t| matches!(t.kind, TokenKind::Keyword | TokenKind::Ident)).map(|t| create_sql[t.range.clone()].to_ascii_uppercase());
    let mut i = 0;
    if word(i).as_deref() != Some("CREATE") {
        return create_sql.to_owned();
    }
    i += 1;
    while matches!(word(i).as_deref(), Some("TEMP" | "TEMPORARY" | "UNIQUE")) {
        i += 1;
    }
    if !matches!(word(i).as_deref(), Some("INDEX" | "TRIGGER" | "VIEW")) {
        return create_sql.to_owned();
    }
    i += 1;
    if word(i).as_deref() == Some("IF") {
        i += 3; // IF NOT EXISTS
    }
    let Some(name) = toks.get(i) else { return create_sql.to_owned() };
    let qualified_already = toks.get(i + 1).is_some_and(|t| t.kind == TokenKind::Operator && &create_sql[t.range.clone()] == ".");
    if qualified_already {
        return create_sql.to_owned();
    }
    format!("{}{}.{}", &create_sql[..name.range.start], quote_ident(schema), &create_sql[name.range.start..])
}

pub fn is_without_rowid(create_sql: &str) -> bool {
    let tokens: Vec<Token> = tokenize(create_sql)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment))
        .collect();
    // Find the closing parenthesis of the column definition list.
    let mut depth = 0;
    let mut close_idx = None;
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.kind {
            TokenKind::LParen => depth += 1,
            TokenKind::RParen => {
                depth -= 1;
                if depth == 0 {
                    close_idx = Some(idx);
                }
            }
            _ => {}
        }
    }
    let Some(close) = close_idx else { return false };
    let words: Vec<String> = tokens[close + 1..]
        .iter()
        .map(|t| create_sql[t.range.clone()].to_ascii_uppercase())
        .collect();
    words.windows(2).any(|w| w[0] == "WITHOUT" && w[1] == "ROWID")
}

/// Convert a 0-based byte offset into a 1-based line number.
pub fn line_of_offset(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].bytes().filter(|&b| b == b'\n').count() + 1
}

// ---------------------------------------------------------------------------
// Browse Data filters
// ---------------------------------------------------------------------------

/// Translate a filter expression typed into the filter row of the Browse
/// Data tab into an SQL condition plus bound parameters. The syntax:
///
/// * `text`      – column contains `text` (case-insensitive `LIKE`)
/// * `=value`    – equals; `<>value` / `!=value` – not equal
/// * `>v`, `>=v`, `<v`, `<=v` – comparisons (numeric if `v` is a number)
/// * `a~b`       – value between `a` and `b`
/// * `=NULL` / `<>NULL` – `IS NULL` / `IS NOT NULL`
/// * `/regex/`   – matches the regular expression (REGEXP)
///
/// `column_expr` must already be a quoted identifier.
pub fn filter_condition(column_expr: &str, filter: &str) -> Option<(String, Vec<Value>)> {
    let mut params = Vec::new();
    let cond = filter_condition_with(column_expr, filter, true, &mut |v| {
        params.push(v);
        "?".to_owned()
    })?;
    Some((cond, params))
}

/// Like [`filter_condition`], with the values written into the SQL as
/// quoted literals (for saving a filter as a view, which cannot have
/// parameters).
pub fn filter_condition_literal(column_expr: &str, filter: &str) -> Option<String> {
    filter_condition_with(column_expr, filter, false, &mut |v| value_to_sql_literal(&v))
}

/// Build a filter condition; `bind` turns each value into SQL text
/// (a parameter placeholder or a literal). With `unicode`, a text search
/// ignores the case of all letters with DB Viewer's function
/// `dbviewer_contains`; without (filters saved in views, which other
/// programs read), it uses LIKE.
fn filter_condition_with(column_expr: &str, filter: &str, unicode: bool, bind: &mut dyn FnMut(Value) -> String) -> Option<String> {
    let f = filter.trim();
    if f.is_empty() {
        return None;
    }
    let up = f.to_ascii_uppercase();
    if up == "=NULL" || up == "IS NULL" {
        return Some(format!("{column_expr} IS NULL"));
    }
    if up == "<>NULL" || up == "!=NULL" || up == "IS NOT NULL" {
        return Some(format!("{column_expr} IS NOT NULL"));
    }
    // The "Not containing" filter: /^((?!text).)*$/ (the regex crate
    // has no look-ahead, so it becomes a plain text search).
    if let Some(text) = f.strip_prefix("/^((?!").and_then(|t| t.strip_suffix(").)*$/")) {
        if !text.is_empty() {
            return Some(format!("instr({column_expr}, {}) = 0", bind(Value::Text(text.to_owned()))));
        }
    }
    // /pattern/ matches a regular expression (REGEXP).
    if f.len() >= 2 && f.starts_with('/') && f.ends_with('/') {
        let pattern = &f[1..f.len() - 1];
        if !pattern.is_empty() {
            return Some(format!("{column_expr} REGEXP {}", bind(Value::Text(pattern.to_owned()))));
        }
    }
    if up == "=''" || f == "=" {
        return Some(format!("{column_expr} = ''"));
    }
    for op in ["<>", "!=", ">=", "<=", "=", ">", "<"] {
        if let Some(rest) = f.strip_prefix(op) {
            let sql_op = if op == "!=" { "<>" } else { op };
            let value = if sql_op == "=" || sql_op == "<>" { exact_literal(rest.trim()) } else { parse_literal(rest.trim()) };
            return Some(format!("{column_expr} {sql_op} {}", bind(value)));
        }
    }
    if let Some((a, b)) = f.split_once('~') {
        if !a.trim().is_empty() && !b.trim().is_empty() {
            let low = bind(parse_literal(a.trim()));
            let high = bind(parse_literal(b.trim()));
            return Some(format!("{column_expr} BETWEEN {low} AND {high}"));
        }
    }
    // Default: substring match. Escape LIKE wildcards in the user's text.
    // The escape character before an operator character searches for that
    // character ("\=1" contains "=1").
    let esc = filter_escape();
    let f = match f.strip_prefix(esc) {
        Some(rest) if rest.starts_with(['<', '>', '=', '/']) => rest,
        _ => f,
    };
    if unicode {
        // SQLite's LIKE ignores case only for ASCII letters; this function
        // also finds "Ü" with "ü".
        return Some(format!("dbviewer_contains(CAST({column_expr} AS TEXT), {})", bind(Value::Text(f.to_owned()))));
    }
    let mut escaped = String::with_capacity(f.len() + 2);
    for c in f.chars() {
        if c == esc || c == '%' || c == '_' {
            escaped.push(esc);
        }
        escaped.push(c);
    }
    Some(format!("{column_expr} LIKE {} ESCAPE {}", bind(Value::Text(format!("%{escaped}%"))), quote_literal(&esc.to_string())))
}

/// The escape character of filters (Preferences > Data Browser), a
/// backslash by default.
static FILTER_ESCAPE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new('\\' as u32);

/// Set the escape character of filters. Whitespace, wildcards and quotes
/// cannot be used; an invalid choice selects the backslash.
pub fn set_filter_escape(text: &str) {
    let c = text.chars().next().filter(|c| !c.is_whitespace() && !"%_'\"".contains(*c)).unwrap_or('\\');
    FILTER_ESCAPE.store(c as u32, std::sync::atomic::Ordering::Relaxed);
}

/// The escape character of filters.
pub fn filter_escape() -> char {
    char::from_u32(FILTER_ESCAPE.load(std::sync::atomic::Ordering::Relaxed)).unwrap_or('\\')
}

/// SQL on one line (Preferences > Remove line breaks in schema view):
/// each line break and the white space around it become one space;
/// other spaces, for example inside string literals, are kept.
pub fn without_line_breaks(sql: &str) -> String {
    sql.split(['\r', '\n']).map(str::trim).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Split the "Filter on every column" text into terms: the terms are
/// separated by spaces and each one must match some column. A regular
/// expression term `/…/` may contain spaces; it ends at an unescaped `/`
/// followed by a space or the end of the text. If such a slash is followed
/// by something else, or a term starting with `/` is not closed, the text
/// is split at every space instead.
pub fn global_filter_terms(value: &str) -> Vec<String> {
    let legacy = || value.split(' ').filter(|t| !t.is_empty()).map(str::to_owned).collect();
    let chars: Vec<char> = value.chars().collect();
    let mut terms = Vec::new();
    let mut pos = 0;
    while pos < chars.len() {
        while pos < chars.len() && chars[pos] == ' ' {
            pos += 1;
        }
        if pos == chars.len() {
            break;
        }
        let start = pos;
        if chars[start] != '/' {
            while pos < chars.len() && chars[pos] != ' ' {
                pos += 1;
            }
            terms.push(chars[start..pos].iter().collect());
            continue;
        }
        let mut closed = false;
        pos = start + 1;
        while pos < chars.len() {
            if chars[pos] == '/' {
                let backslashes = chars[start..pos].iter().rev().take_while(|c| **c == '\\').count();
                let unescaped = backslashes % 2 == 0;
                let at_end = pos + 1 == chars.len() || chars[pos + 1] == ' ';
                if unescaped && !at_end {
                    return legacy();
                }
                if unescaped {
                    terms.push(chars[start..=pos].iter().collect());
                    pos += 1;
                    closed = true;
                    break;
                }
            }
            pos += 1;
        }
        if !closed {
            return legacy();
        }
    }
    terms
}

/// Interpret a literal typed by the user: integer, real or text.
/// The value of an exact-match filter (`=value`, `<>value`): like
/// [`parse_literal`], but a number is only compared as a number when it
/// is written the way it reads back (`5`, `-2`, `1.5`); otherwise it is
/// compared as text, so that `=007` finds the text "007" and `=1.50` the
/// text "1.50" (as numbers they would become 7 and 1.5). In columns with
/// a type the column's affinity still turns the text into a number, and
/// computed columns without a type (`count(*)`) still find numbers.
pub fn exact_literal(text: &str) -> Value {
    match parse_literal(text) {
        Value::Integer(i) if i.to_string() != text => Value::Text(text.to_owned()),
        Value::Real(f) if real_text(f) != text && f.to_string() != text => Value::Text(text.to_owned()),
        value => value,
    }
}

pub fn parse_literal(text: &str) -> Value {
    if let Ok(i) = text.parse::<i64>() {
        Value::Integer(i)
    } else if let Ok(f) = text.parse::<f64>() {
        if f.is_finite() { Value::Real(f) } else { Value::Text(text.to_owned()) }
    } else {
        let t = text
            .strip_prefix('\'')
            .and_then(|t| t.strip_suffix('\''))
            .map(|t| t.replace("''", "'"))
            .unwrap_or_else(|| text.to_owned());
        Value::Text(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REALs are written like SQLite writes them, and read
    /// back as the same number.
    #[test]
    fn reals_as_text() {
        let cases = [
            (3.0, "3.0"),
            (-2.5, "-2.5"),
            (0.1, "0.1"),
            (1e20, "1.0e+20"),
            (1e-7, "1.0e-07"),
            (2.5e-5, "2.5e-05"),
            (1e15, "1000000000000000.0"),
            (1e16, "10000000000000000.0"),
            (1.2345678901234568e17, "1.2345678901234568e+17"),
            (1e300, "1.0e+300"),
            (100000.5, "100000.5"),
            (0.30000000000000004, "0.30000000000000004"),
            (0.0001, "0.0001"),
            (-0.0, "0.0"),
        ];
        for (f, text) in cases {
            assert_eq!(real_text(f), text);
            assert_eq!(text.parse::<f64>().unwrap(), f);
        }
        for f in [1.0 / 3.0, std::f64::consts::PI * 1e-9, -123456.789e30, f64::MAX, f64::MIN_POSITIVE] {
            assert_eq!(real_text(f).parse::<f64>().unwrap(), f);
        }
    }

    #[test]
    fn line_breaks_removed() {
        assert_eq!(without_line_breaks("CREATE TABLE t (\n    a  TEXT DEFAULT 'x  y',\r\n\n  b\n)  "), "CREATE TABLE t ( a  TEXT DEFAULT 'x  y', b )");
    }

    #[test]
    fn global_filter_terms_split() {
        assert_eq!(global_filter_terms("  a  bc "), vec!["a", "bc"]);
        assert!(global_filter_terms("   ").is_empty());
        assert_eq!(global_filter_terms("/a b/ c"), vec!["/a b/", "c"]);
        assert_eq!(global_filter_terms(r"/a\/ b/ x"), vec![r"/a\/ b/", "x"]);
        // An unclosed or badly closed expression falls back to spaces.
        assert_eq!(global_filter_terms("/a b"), vec!["/a", "b"]);
        assert_eq!(global_filter_terms("/a/b c/"), vec!["/a/b", "c/"]);
    }

    /// BLOBs that hold text are shown as text.
    #[test]
    fn blob_display() {
        assert_eq!(value_display(&Value::Blob(b"plain text".to_vec()), "NULL"), "plain text");
        assert_eq!(value_display(&Value::Blob(b"Parent\x1fChild".to_vec()), "NULL"), "Parent\u{1f}Child");
        assert_eq!(value_display(&Value::Blob(vec![b'a', 0, b'b']), "NULL"), "BLOB");
        assert_eq!(value_display(&Value::Blob(vec![0xE4, 0x20]), "NULL"), "BLOB", "not UTF-8");
        assert_eq!(value_display(&Value::Blob(b"\x89PNG\r\n\x1a\nxxxx".to_vec()), "NULL"), "BLOB");
        assert!(!is_binary(&Value::Blob(b"x".to_vec())) && is_binary(&Value::Blob(vec![0])));
    }

    #[test]
    fn base64_like_rfc4648() {
        for (input, encoded) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(input.as_bytes()), encoded);
        }
        assert_eq!(base64(&[0xFF, 0x00, 0xFE]), "/wD+");
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
        assert_eq!(quote_literal("it's"), "'it''s'");
    }

    #[test]
    fn split_simple() {
        let sql = "SELECT 1; SELECT ';'; -- c\n SELECT 2";
        let parts: Vec<&str> = split_statements(sql).into_iter().map(|r| &sql[r]).collect();
        assert_eq!(parts, vec!["SELECT 1", "SELECT ';'", "SELECT 2"]);
    }

    #[test]
    fn split_trigger() {
        let sql = "CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE b SET x = CASE WHEN 1 THEN 2 END; DELETE FROM c; END; SELECT 1;";
        let parts: Vec<&str> = split_statements(sql).into_iter().map(|r| &sql[r]).collect();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].ends_with("END"));
        assert_eq!(parts[1], "SELECT 1");
    }

    #[test]
    fn without_rowid() {
        assert!(is_without_rowid("CREATE TABLE t(a PRIMARY KEY) WITHOUT ROWID"));
        assert!(is_without_rowid("CREATE TABLE t(a PRIMARY KEY) STRICT, WITHOUT ROWID"));
        assert!(!is_without_rowid("CREATE TABLE \"WITHOUT ROWID\"(a)"));
    }

    #[test]
    fn filters() {
        let (sql, p) = filter_condition("\"c\"", ">5").unwrap();
        assert_eq!(sql, "\"c\" > ?");
        assert_eq!(p, vec![Value::Integer(5)]);
        // Text searches ignore the case of all letters (dbviewer_contains);
        // saved views use LIKE with escaped wildcards.
        let (sql, p) = filter_condition("\"c\"", "50%").unwrap();
        assert_eq!(sql, "dbviewer_contains(CAST(\"c\" AS TEXT), ?)");
        assert_eq!(p, vec![Value::Text("50%".into())]);
        assert_eq!(filter_condition_literal("\"c\"", "50%").unwrap(), "\"c\" LIKE '%50\\%%' ESCAPE '\\'");
        let (sql, _) = filter_condition("\"c\"", "=NULL").unwrap();
        assert_eq!(sql, "\"c\" IS NULL");
        let (sql, p) = filter_condition("\"c\"", "/^((?!ab).)*$/").unwrap();
        assert_eq!(sql, "instr(\"c\", ?) = 0");
        assert_eq!(p, vec![Value::Text("ab".into())]);
        let (_, p) = filter_condition("\"c\"", "\\=1").unwrap();
        assert_eq!(p, vec![Value::Text("=1".into())]);
        let (sql, p) = filter_condition("\"c\"", "1~9").unwrap();
        assert!(sql.contains("BETWEEN"));
        assert_eq!(p.len(), 2);
    }

    /// Exact-match filters keep the written form of numbers that would
    /// read back differently: `=007` finds the text "007".
    #[test]
    fn exact_filters_keep_written_numbers() {
        for (filter, value) in [
            ("=5", Value::Integer(5)),
            ("=-2", Value::Integer(-2)),
            ("<>1.5", Value::Real(1.5)),
            ("=3.0", Value::Real(3.0)),
            ("=007", Value::Text("007".into())),
            ("=+5", Value::Text("+5".into())),
            ("=1.50", Value::Text("1.50".into())),
            ("<>1e5", Value::Text("1e5".into())),
            ("=12345678901234567890", Value::Text("12345678901234567890".into())),
            ("='5'", Value::Text("5".into())),
            (">007", Value::Integer(7)),
        ] {
            assert_eq!(filter_condition("\"c\"", filter).unwrap().1, vec![value], "{filter}");
        }
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE t(a TEXT, r REAL, n INT); INSERT INTO t VALUES ('007', 1.5, 5), ('7', 2.0, 6);").unwrap();
        let count = |column: &str, filter: &str| -> i64 {
            let (cond, params) = filter_condition(column, filter).unwrap();
            conn.query_row(&format!("SELECT count(*) FROM t WHERE {cond}"), rusqlite::params_from_iter(params), |r| r.get(0)).unwrap()
        };
        assert_eq!(count("a", "=007"), 1);
        assert_eq!(count("a", "=7"), 1);
        assert_eq!(count("r", "=1.50"), 1, "the REAL affinity still compares numbers");
        assert_eq!(count("n", "=05"), 1);
        assert_eq!(count("(n + 0)", "=5"), 1, "a computed column finds the number");
    }

    #[test]
    fn literals() {
        assert_eq!(value_to_sql_literal(&Value::Real(1.0)), "1.0");
        assert_eq!(value_to_sql_literal(&Value::Blob(vec![0xab, 1])), "X'AB01'");
    }

    #[test]
    fn statements_get_a_schema() {
        assert_eq!(with_schema("CREATE INDEX i ON t(a)", "main"), "CREATE INDEX i ON t(a)");
        assert_eq!(with_schema("CREATE UNIQUE INDEX \"i\" ON t(a)", "aux"), "CREATE UNIQUE INDEX \"aux\".\"i\" ON t(a)");
        assert_eq!(with_schema("CREATE TRIGGER IF NOT EXISTS tr AFTER INSERT ON t BEGIN SELECT 1; END", "a b"), "CREATE TRIGGER IF NOT EXISTS \"a b\".tr AFTER INSERT ON t BEGIN SELECT 1; END");
        assert_eq!(with_schema("CREATE VIEW x.v AS SELECT 1", "aux"), "CREATE VIEW x.v AS SELECT 1");
        assert_eq!(with_schema("CREATE TABLE t (a)", "aux"), "CREATE TABLE t (a)");
    }
}
