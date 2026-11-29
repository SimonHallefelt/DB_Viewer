//! Parser for `CREATE TABLE` statements, used by Modify Table.
//!
//! SQLite's `ALTER TABLE` cannot change column types or constraints, so
//! DB Viewer rebuilds the table from a new
//! `CREATE TABLE` statement. To avoid losing anything the dialog does not
//! show, the original statement is parsed here and every constraint keeps
//! its original text: constraints the user did not change are written back
//! exactly as they were (conflict clauses, named constraints, foreign key
//! actions, generated columns, table constraints, …).

use crate::sql::{tokenize, Token, TokenKind};

/// Kind of a column constraint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstraintKind {
    NotNull,
    /// `PRIMARY KEY`, with `AUTOINCREMENT` if given.
    PrimaryKey { autoincrement: bool },
    Unique,
    /// `CHECK (expr)`; holds `expr`.
    Check(String),
    /// `DEFAULT value`; holds the value as written.
    Default(String),
    /// `COLLATE name`; holds the name.
    Collate(String),
    /// `REFERENCES …`; holds the text after `REFERENCES`.
    References(String),
    /// `GENERATED ALWAYS AS (…)` or `AS (…)`.
    Generated,
    /// An explicit `NULL` or anything else that is kept as written.
    Other,
}

/// A column constraint and its original text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnConstraint {
    pub kind: ConstraintKind,
    /// The constraint as written, including a `CONSTRAINT name` prefix and
    /// conflict clauses.
    pub raw: String,
    /// The constraint has a name, a conflict clause or other details that
    /// the dialog does not show.
    pub has_details: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedColumn {
    pub name: String,
    pub ty: String,
    pub constraints: Vec<ColumnConstraint>,
}

impl ParsedColumn {
    pub fn find(&self, pred: impl Fn(&ConstraintKind) -> bool) -> Option<&ColumnConstraint> {
        self.constraints.iter().find(|c| pred(&c.kind))
    }

    pub fn is_generated(&self) -> bool {
        self.find(|k| *k == ConstraintKind::Generated).is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTable {
    pub name: String,
    pub columns: Vec<ParsedColumn>,
    /// Columns of a plain `PRIMARY KEY (a, b)` table constraint, with
    /// `AUTOINCREMENT` flags. Folded into the columns by the dialog.
    pub primary_key: Vec<(String, bool)>,
    /// The conflict algorithm of that primary key (`ON CONFLICT …`), upper
    /// case, or empty.
    pub primary_key_conflict: String,
    /// All other table constraints, as written.
    pub constraints: Vec<String>,
    pub without_rowid: bool,
    pub strict: bool,
}

/// Remove the quotes of an identifier (`"a""b"`, `[a]`, `` `a` ``).
/// The parts of a CREATE INDEX statement that the Edit Index dialog shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedIndex {
    pub unique: bool,
    /// The indexed items in order: the text (a column name, unquoted, or an
    /// expression as written) whether it is an expression, and DESC.
    pub items: Vec<(String, bool, bool)>,
    /// The WHERE clause of a partial index.
    pub partial: String,
}

/// Parse `CREATE [UNIQUE] INDEX … ON table (items) [WHERE …]`. `columns`
/// are the table's column names (to tell columns from expressions).
pub fn parse_create_index(sql: &str, columns: &[String]) -> Option<ParsedIndex> {
    use crate::sql::TokenKind;
    let tokens: Vec<_> = crate::sql::tokenize(sql).into_iter().filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment)).collect();
    let word = |i: usize| tokens.get(i).map(|t| sql[t.range.clone()].to_ascii_uppercase()).unwrap_or_default();
    if word(0) != "CREATE" {
        return None;
    }
    let unique = word(1) == "UNIQUE";
    let on = (0..tokens.len()).find(|&i| word(i) == "ON")?;
    let open = (on..tokens.len()).find(|&i| tokens[i].kind == TokenKind::LParen)?;
    // The items between the parentheses, split at top-level commas.
    let mut depth = 0;
    let mut items: Vec<(usize, usize)> = Vec::new();
    let mut start = tokens.get(open + 1)?.range.start;
    let mut close = None;
    for (i, t) in tokens.iter().enumerate().skip(open + 1) {
        match t.kind {
            TokenKind::LParen => depth += 1,
            TokenKind::RParen if depth == 0 => {
                items.push((start, t.range.start));
                close = Some(i);
                break;
            }
            TokenKind::RParen => depth -= 1,
            TokenKind::Operator if depth == 0 && &sql[t.range.clone()] == "," => {
                items.push((start, t.range.start));
                start = t.range.end;
            }
            _ => {}
        }
    }
    let close = close?;
    let mut parsed = Vec::new();
    for (a, b) in items {
        let mut text = sql[a..b].trim().to_owned();
        let upper = text.to_ascii_uppercase();
        let desc = upper.ends_with(" DESC");
        if desc || upper.ends_with(" ASC") {
            text.truncate(text.len() - if desc { 5 } else { 4 });
            text = text.trim_end().to_owned();
        }
        let name = unquote(&text);
        match columns.iter().find(|c| c.eq_ignore_ascii_case(&name)) {
            Some(c) => parsed.push((c.clone(), false, desc)),
            None => parsed.push((text, true, desc)),
        }
    }
    let partial = match tokens.get(close + 1) {
        Some(t) if word(close + 1) == "WHERE" => sql[t.range.end..].trim().trim_end_matches(';').trim().to_owned(),
        _ => String::new(),
    };
    Some(ParsedIndex { unique, items: parsed, partial })
}

pub fn unquote(ident: &str) -> String {
    let b = ident.as_bytes();
    if b.len() >= 2 {
        match (b[0], b[b.len() - 1]) {
            (b'"', b'"') => return ident[1..ident.len() - 1].replace("\"\"", "\""),
            (b'`', b'`') => return ident[1..ident.len() - 1].replace("``", "`"),
            (b'[', b']') => return ident[1..ident.len() - 1].to_owned(),
            (b'\'', b'\'') => return ident[1..ident.len() - 1].replace("''", "'"),
            _ => {}
        }
    }
    ident.to_owned()
}

/// Words that end a column type and start a column constraint.
const CONSTRAINT_START: &[&str] = &[
    "CONSTRAINT", "PRIMARY", "NOT", "NULL", "UNIQUE", "CHECK", "DEFAULT", "COLLATE", "REFERENCES", "GENERATED", "AS",
];

struct Cursor<'a> {
    sql: &'a str,
    toks: Vec<Token>,
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn text(&self, i: usize) -> &'a str {
        &self.sql[self.toks[i].range.clone()]
    }

    fn word(&self, i: usize) -> Option<String> {
        let t = self.toks.get(i)?;
        matches!(t.kind, TokenKind::Keyword | TokenKind::Ident).then(|| self.text(i).to_ascii_uppercase())
    }

    fn is_word(&self, i: usize, w: &str) -> bool {
        self.word(i).as_deref() == Some(w)
    }

    fn is_comma(&self, i: usize) -> bool {
        self.toks.get(i).is_some_and(|t| t.kind == TokenKind::Operator) && self.text(i) == ","
    }

    /// Index after the parenthesised group starting at `i` (an `(`).
    fn skip_group(&self, i: usize) -> usize {
        let mut depth = 0;
        let mut j = i;
        while j < self.toks.len() {
            match self.toks[j].kind {
                TokenKind::LParen => depth += 1,
                TokenKind::RParen => {
                    depth -= 1;
                    if depth == 0 {
                        return j + 1;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        j
    }

    /// Source text from token `a` to token `b` (exclusive).
    fn span(&self, a: usize, b: usize) -> String {
        if a >= b || a >= self.toks.len() {
            return String::new();
        }
        self.sql[self.toks[a].range.start..self.toks[b - 1].range.end].to_owned()
    }

    /// Text inside the parentheses starting at token `i`.
    fn inner(&self, i: usize) -> String {
        let end = self.skip_group(i);
        self.span(i + 1, end.saturating_sub(1))
    }
}

/// Parse a `CREATE TABLE` statement. Returns `None` for statements that are
/// not plain table definitions (e.g. `CREATE VIRTUAL TABLE`, `AS SELECT`).
pub fn parse_create_table(sql: &str) -> Option<ParsedTable> {
    let toks: Vec<Token> = tokenize(sql).into_iter().filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment)).collect();
    let mut c = Cursor { sql, toks, pos: 0 };
    if !c.is_word(0, "CREATE") {
        return None;
    }
    c.pos = 1;
    if c.is_word(c.pos, "TEMP") || c.is_word(c.pos, "TEMPORARY") {
        c.pos += 1;
    }
    if !c.is_word(c.pos, "TABLE") {
        return None;
    }
    c.pos += 1;
    if c.is_word(c.pos, "IF") {
        c.pos += 3; // IF NOT EXISTS
    }
    // [schema .] name
    let mut name = unquote(c.text(c.pos.min(c.toks.len() - 1)));
    c.pos += 1;
    if c.toks.get(c.pos).is_some_and(|t| t.kind == TokenKind::Operator) && c.text(c.pos) == "." {
        name = unquote(c.toks.get(c.pos + 1).map(|_| c.text(c.pos + 1))?);
        c.pos += 2;
    }
    if c.toks.get(c.pos)?.kind != TokenKind::LParen {
        return None;
    }
    let body_end = c.skip_group(c.pos) - 1; // index of the closing ')'
    if body_end >= c.toks.len() || c.toks[body_end].kind != TokenKind::RParen {
        return None;
    }

    // Split the body at top-level commas.
    let mut items: Vec<(usize, usize)> = Vec::new();
    let mut start = c.pos + 1;
    let mut j = start;
    while j < body_end {
        if c.toks[j].kind == TokenKind::LParen {
            j = c.skip_group(j);
            continue;
        }
        if c.is_comma(j) {
            items.push((start, j));
            start = j + 1;
        }
        j += 1;
    }
    items.push((start, body_end));

    let mut table = ParsedTable {
        name,
        columns: Vec::new(),
        primary_key: Vec::new(),
        primary_key_conflict: String::new(),
        constraints: Vec::new(),
        without_rowid: false,
        strict: false,
    };
    for (a, b) in items {
        if a >= b {
            return None;
        }
        let first = c.word(a).unwrap_or_default();
        if matches!(first.as_str(), "CONSTRAINT" | "PRIMARY" | "UNIQUE" | "CHECK" | "FOREIGN") {
            if let Some((pk, conflict)) = simple_primary_key(&c, a, b) {
                table.primary_key = pk;
                table.primary_key_conflict = conflict;
            } else {
                table.constraints.push(c.span(a, b));
            }
        } else {
            table.columns.push(parse_column(&c, a, b)?);
        }
    }

    // Table options: WITHOUT ROWID, STRICT (comma separated).
    let mut k = body_end + 1;
    while k < c.toks.len() {
        match c.word(k).as_deref() {
            Some("WITHOUT") if c.is_word(k + 1, "ROWID") => {
                table.without_rowid = true;
                k += 2;
            }
            Some("STRICT") => {
                table.strict = true;
                k += 1;
            }
            _ if c.is_comma(k) || c.toks[k].kind == TokenKind::Semicolon => k += 1,
            // `AS SELECT` or something unknown: not supported.
            _ => return None,
        }
    }
    if table.columns.is_empty() {
        return None;
    }
    Some(table)
}

/// `PRIMARY KEY (a, b [AUTOINCREMENT]) [ON CONFLICT algorithm]` without
/// name or sort order: returns the columns and the conflict algorithm.
fn simple_primary_key(c: &Cursor<'_>, a: usize, b: usize) -> Option<(Vec<(String, bool)>, String)> {
    if !(c.is_word(a, "PRIMARY") && c.is_word(a + 1, "KEY") && c.toks.get(a + 2)?.kind == TokenKind::LParen) {
        return None;
    }
    let end = c.skip_group(a + 2);
    let conflict = if end == b {
        String::new()
    } else if end + 3 == b && c.is_word(end, "ON") && c.is_word(end + 1, "CONFLICT") {
        c.word(end + 2)?
    } else {
        return None;
    };
    if !CONFLICT_ALGORITHMS.contains(&conflict.as_str()) {
        return None;
    }
    let mut cols = Vec::new();
    let mut j = a + 3;
    while j < end - 1 {
        let tok = &c.toks[j];
        if !matches!(tok.kind, TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::Keyword | TokenKind::String) {
            return None;
        }
        let name = unquote(c.text(j));
        j += 1;
        let mut ai = false;
        if c.is_word(j, "AUTOINCREMENT") {
            ai = true;
            j += 1;
        }
        cols.push((name, ai));
        if c.is_comma(j) {
            j += 1;
        } else if j != end - 1 {
            return None; // ASC/DESC/COLLATE: keep as written
        }
    }
    (!cols.is_empty()).then_some((cols, conflict))
}

/// The conflict algorithms of `ON CONFLICT`; the empty string means none.
pub const CONFLICT_ALGORITHMS: &[&str] = &["", "ROLLBACK", "ABORT", "FAIL", "IGNORE", "REPLACE"];

/// The algorithm of an `ON CONFLICT` clause in a constraint's text (upper
/// case), or an empty string.
pub fn conflict_algorithm(constraint: &str) -> String {
    let toks: Vec<Token> = tokenize(constraint).into_iter().filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment)).collect();
    let c = Cursor { sql: constraint, toks, pos: 0 };
    (0..c.toks.len())
        .find(|&i| c.is_word(i, "ON") && c.is_word(i + 1, "CONFLICT"))
        .and_then(|i| c.word(i + 2))
        .filter(|w| CONFLICT_ALGORITHMS.contains(&w.as_str()))
        .unwrap_or_default()
}

/// Kind of a table constraint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableConstraintKind {
    PrimaryKey,
    Unique,
    ForeignKey,
    Check,
}

/// The parts of a table constraint, as shown in the Edit Table dialog.
/// Texts are kept as written (e.g. `a DESC, b COLLATE NOCASE`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableConstraintParts {
    /// Name after `CONSTRAINT`, unquoted; empty if none.
    pub name: String,
    /// The indexed columns (primary key, unique) or the child columns
    /// (foreign key), as written between the parentheses.
    pub columns: String,
    /// Conflict algorithm (primary key, unique), upper case, or empty.
    pub on_conflict: String,
    /// Foreign key: the referenced table (unquoted) and columns (as written).
    pub ref_table: String,
    pub ref_columns: String,
    /// Foreign key: everything after the referenced columns, e.g.
    /// `ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED`.
    pub clause: String,
    /// Check constraint: the expression.
    pub check: String,
}

/// Parse a table constraint (one entry of [`ParsedTable::constraints`]).
/// Returns `None` if it has a form the dialog cannot show in parts.
pub fn parse_table_constraint(text: &str) -> Option<(TableConstraintKind, TableConstraintParts)> {
    let toks: Vec<Token> = tokenize(text).into_iter().filter(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Comment)).collect();
    let c = Cursor { sql: text, toks, pos: 0 };
    let n = c.toks.len();
    let is_paren = |i: usize| c.toks.get(i).is_some_and(|t| t.kind == TokenKind::LParen);
    let mut parts = TableConstraintParts::default();
    let mut j = 0;
    if c.is_word(0, "CONSTRAINT") {
        let tok = c.toks.get(1)?;
        if !matches!(tok.kind, TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::Keyword | TokenKind::String) {
            return None;
        }
        parts.name = unquote(c.text(1));
        j = 2;
    }
    // `( … )` at `j`: its inner text and the index after it.
    let group = |j: usize| -> Option<(String, usize)> {
        if !is_paren(j) {
            return None;
        }
        let end = c.skip_group(j);
        (end <= n && c.toks.get(end - 1).is_some_and(|t| t.kind == TokenKind::RParen)).then(|| (c.inner(j), end))
    };
    let kind = match c.word(j)?.as_str() {
        "PRIMARY" | "UNIQUE" => {
            let kind = if c.is_word(j, "PRIMARY") {
                if !c.is_word(j + 1, "KEY") {
                    return None;
                }
                j += 2;
                TableConstraintKind::PrimaryKey
            } else {
                j += 1;
                TableConstraintKind::Unique
            };
            let (cols, end) = group(j)?;
            parts.columns = cols;
            j = end;
            if c.is_word(j, "ON") && c.is_word(j + 1, "CONFLICT") {
                parts.on_conflict = c.word(j + 2).filter(|w| CONFLICT_ALGORITHMS.contains(&w.as_str()))?;
                j += 3;
            }
            kind
        }
        "CHECK" => {
            let (expr, end) = group(j + 1)?;
            parts.check = expr;
            j = end;
            TableConstraintKind::Check
        }
        "FOREIGN" => {
            if !(c.is_word(j + 1, "KEY")) {
                return None;
            }
            let (cols, end) = group(j + 2)?;
            parts.columns = cols;
            j = end;
            if !c.is_word(j, "REFERENCES") {
                return None;
            }
            let tok = c.toks.get(j + 1)?;
            if !matches!(tok.kind, TokenKind::Ident | TokenKind::QuotedIdent | TokenKind::Keyword | TokenKind::String) {
                return None;
            }
            parts.ref_table = unquote(c.text(j + 1));
            j += 2;
            if let Some((cols, end)) = group(j) {
                parts.ref_columns = cols;
                j = end;
            }
            parts.clause = c.span(j, n);
            j = n;
            TableConstraintKind::ForeignKey
        }
        _ => return None,
    };
    (j == n).then_some((kind, parts))
}

fn parse_column(c: &Cursor<'_>, a: usize, b: usize) -> Option<ParsedColumn> {
    let name = unquote(c.text(a));
    // Type: everything up to the first constraint keyword.
    let mut j = a + 1;
    while j < b {
        if c.word(j).is_some_and(|w| CONSTRAINT_START.contains(&w.as_str())) {
            break;
        }
        j = if c.toks[j].kind == TokenKind::LParen { c.skip_group(j) } else { j + 1 };
    }
    let ty = c.span(a + 1, j);
    let mut constraints = Vec::new();
    while j < b {
        let cstart = j;
        let mut named = false;
        if c.is_word(j, "CONSTRAINT") {
            named = true;
            j += 2;
        }
        let word = c.word(j).unwrap_or_default();
        let mut has_details = named;
        let kind = match word.as_str() {
            "PRIMARY" => {
                j += 2; // PRIMARY KEY
                let mut ai = false;
                while j < b && !c.word(j).is_some_and(|w| CONSTRAINT_START.contains(&w.as_str())) {
                    if c.is_word(j, "AUTOINCREMENT") {
                        ai = true;
                    } else {
                        has_details = true; // ASC/DESC/ON CONFLICT
                    }
                    j += 1;
                }
                ConstraintKind::PrimaryKey { autoincrement: ai }
            }
            "NOT" => {
                j += 2; // NOT NULL
                j = skip_conflict(c, j, b, &mut has_details);
                ConstraintKind::NotNull
            }
            "UNIQUE" => {
                j = skip_conflict(c, j + 1, b, &mut has_details);
                ConstraintKind::Unique
            }
            "CHECK" => {
                let expr = c.inner(j + 1);
                j = c.skip_group(j + 1);
                ConstraintKind::Check(expr)
            }
            "DEFAULT" => {
                j += 1;
                let vstart = j;
                if c.toks.get(j).is_some_and(|t| t.kind == TokenKind::LParen) {
                    j = c.skip_group(j);
                } else {
                    // A sign followed by a number, or a single literal.
                    if c.toks.get(j).is_some_and(|t| t.kind == TokenKind::Operator) && matches!(c.text(j), "+" | "-") {
                        j += 1;
                    }
                    j += 1;
                }
                ConstraintKind::Default(c.span(vstart, j))
            }
            "COLLATE" => {
                let n = c.text((j + 1).min(b - 1)).to_owned();
                j += 2;
                ConstraintKind::Collate(n)
            }
            "REFERENCES" => {
                let rstart = j + 1;
                j += 1;
                while j < b && !c.word(j).is_some_and(|w| CONSTRAINT_START.contains(&w.as_str()) && w != "NOT" && w != "NULL") {
                    j = if c.toks[j].kind == TokenKind::LParen { c.skip_group(j) } else { j + 1 };
                }
                // `NOT DEFERRABLE` belongs to the foreign key clause.
                ConstraintKind::References(c.span(rstart, j))
            }
            "GENERATED" | "AS" => {
                while j < b && c.toks[j].kind != TokenKind::LParen {
                    j += 1;
                }
                j = c.skip_group(j);
                if c.is_word(j, "STORED") || c.is_word(j, "VIRTUAL") {
                    j += 1;
                }
                ConstraintKind::Generated
            }
            "NULL" => {
                j = skip_conflict(c, j + 1, b, &mut has_details);
                ConstraintKind::Other
            }
            _ => return None,
        };
        if j > b {
            return None;
        }
        constraints.push(ColumnConstraint { kind, raw: c.span(cstart, j), has_details });
    }
    Some(ParsedColumn { name, ty, constraints })
}

/// Skip an optional `ON CONFLICT <algorithm>`.
fn skip_conflict(c: &Cursor<'_>, j: usize, b: usize, has_details: &mut bool) -> usize {
    if j + 2 < b + 1 && c.is_word(j, "ON") && c.is_word(j + 1, "CONFLICT") {
        *has_details = true;
        return j + 3;
    }
    j
}

#[cfg(test)]
mod tests {
    use super::parse_create_index;

    #[test]
    fn create_index_statements() {
        let cols: Vec<String> = ["a", "b", "my col"].map(String::from).to_vec();
        let p = parse_create_index("CREATE UNIQUE INDEX \"i\" ON t (b DESC, lower(a, 'x,y'), \"my col\" ASC) WHERE b > 1;", &cols).unwrap();
        assert!(p.unique);
        assert_eq!(p.items, [("b".into(), false, true), ("lower(a, 'x,y')".into(), true, false), ("my col".into(), false, false)]);
        assert_eq!(p.partial, "b > 1");
        let p = parse_create_index("create index x on t(a)", &cols).unwrap();
        assert!(!p.unique && p.partial.is_empty());
        assert_eq!(p.items, [("a".into(), false, false)]);
        assert!(parse_create_index("SELECT 1", &cols).is_none());
    }

    use super::*;

    #[test]
    fn parses_columns_and_constraints() {
        let sql = r#"CREATE TABLE "order items" (
            "id" INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
            name VARCHAR(255) NOT NULL ON CONFLICT REPLACE DEFAULT 'it''s' COLLATE NOCASE,
            qty INT CHECK (qty >= 0) DEFAULT -1 UNIQUE,
            customer INTEGER REFERENCES customers(id) ON DELETE CASCADE,
            total REAL GENERATED ALWAYS AS (qty * 2) STORED,
            [note] TEXT CONSTRAINT nn NOT NULL,
            CONSTRAINT u UNIQUE (name, qty),
            FOREIGN KEY (customer) REFERENCES customers(id)
        ) WITHOUT ROWID, STRICT"#;
        let t = parse_create_table(sql).unwrap();
        assert_eq!(t.name, "order items");
        assert!(t.without_rowid && t.strict);
        let names: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "name", "qty", "customer", "total", "note"]);
        assert_eq!(t.columns[1].ty, "VARCHAR(255)");
        assert_eq!(t.columns[0].constraints[1].kind, ConstraintKind::PrimaryKey { autoincrement: true });
        let name = &t.columns[1];
        assert_eq!(name.constraints[0].raw, "NOT NULL ON CONFLICT REPLACE");
        assert!(name.constraints[0].has_details);
        assert_eq!(name.constraints[1].kind, ConstraintKind::Default("'it''s'".into()));
        assert_eq!(name.constraints[2].kind, ConstraintKind::Collate("NOCASE".into()));
        let qty = &t.columns[2];
        assert_eq!(qty.constraints[0].kind, ConstraintKind::Check("qty >= 0".into()));
        assert_eq!(qty.constraints[1].kind, ConstraintKind::Default("-1".into()));
        assert_eq!(qty.constraints[2].kind, ConstraintKind::Unique);
        assert_eq!(t.columns[3].constraints[0].kind, ConstraintKind::References("customers(id) ON DELETE CASCADE".into()));
        assert!(t.columns[4].is_generated());
        assert_eq!(t.columns[5].constraints[0].raw, "CONSTRAINT nn NOT NULL");
        assert_eq!(t.constraints, ["CONSTRAINT u UNIQUE (name, qty)", "FOREIGN KEY (customer) REFERENCES customers(id)"]);
    }

    #[test]
    fn simple_table_primary_key_is_folded() {
        let t = parse_create_table("CREATE TABLE t (a INTEGER, b TEXT, PRIMARY KEY(\"a\" AUTOINCREMENT))").unwrap();
        assert_eq!(t.primary_key, vec![("a".to_owned(), true)]);
        assert!(t.constraints.is_empty());
        let t = parse_create_table("CREATE TABLE t (a, b, PRIMARY KEY(a DESC, b))").unwrap();
        assert!(t.primary_key.is_empty());
        assert_eq!(t.constraints, ["PRIMARY KEY(a DESC, b)"]);
        // Columns without a type.
        assert_eq!(t.columns[0].ty, "");
    }

    #[test]
    fn unsupported_statements() {
        assert!(parse_create_table("CREATE VIRTUAL TABLE v USING fts5(x)").is_none());
        assert!(parse_create_table("CREATE TABLE c AS SELECT 1").is_none());
        assert!(parse_create_table("CREATE INDEX i ON t(x)").is_none());
    }

    #[test]
    fn parses_table_constraints() {
        use TableConstraintKind::*;
        let (k, p) = parse_table_constraint("CONSTRAINT \"u 1\" UNIQUE (a DESC, b) ON CONFLICT replace").unwrap();
        assert_eq!((k, p.name.as_str(), p.columns.as_str(), p.on_conflict.as_str()), (Unique, "u 1", "a DESC, b", "REPLACE"));
        let (k, p) = parse_table_constraint("PRIMARY KEY(a COLLATE NOCASE)").unwrap();
        assert_eq!((k, p.columns.as_str()), (PrimaryKey, "a COLLATE NOCASE"));
        let (k, p) = parse_table_constraint("CHECK (a < (b + 1))").unwrap();
        assert_eq!((k, p.check.as_str()), (Check, "a < (b + 1)"));
        let (k, p) = parse_table_constraint("FOREIGN KEY (a, b) REFERENCES [other t](x, y) ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED").unwrap();
        assert_eq!(k, ForeignKey);
        assert_eq!((p.columns.as_str(), p.ref_table.as_str(), p.ref_columns.as_str()), ("a, b", "other t", "x, y"));
        assert_eq!(p.clause, "ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED");
        let (_, p) = parse_table_constraint("FOREIGN KEY (a) REFERENCES t").unwrap();
        assert_eq!((p.ref_table.as_str(), p.ref_columns.as_str(), p.clause.as_str()), ("t", "", ""));
        for bad in ["UNIQUE a", "CHECK (a", "PRIMARY KEY (a) extra", "UNIQUE (a) ON CONFLICT DROP", "FOREIGN KEY (a)", "SOMETHING (a)"] {
            assert!(parse_table_constraint(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn primary_key_conflict_clause() {
        let t = parse_create_table("CREATE TABLE t (a, b, PRIMARY KEY (a, b) ON CONFLICT IGNORE)").unwrap();
        assert_eq!(t.primary_key, [("a".to_owned(), false), ("b".to_owned(), false)]);
        assert_eq!(t.primary_key_conflict, "IGNORE");
        assert!(t.constraints.is_empty());
        assert_eq!(conflict_algorithm("PRIMARY KEY ASC ON CONFLICT Replace AUTOINCREMENT"), "REPLACE");
        assert_eq!(conflict_algorithm("PRIMARY KEY"), "");
    }
}
