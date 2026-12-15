//! Find and Replace All of Browse Data on a worker thread: every row of
//! the table is searched, however many there are, while the window shows
//! the progress and the search can be stopped.

use super::browse::{CellMatcher, encode_updates, searchable_text};
use crate::db::{DataQuery, DataRow, DataSource, Database, DbResult};
use crate::i18n::tr;
use rusqlite::types::Value;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// Searching backwards reads blocks of rows, each this many times larger
/// than the one before, so that a near match is found quickly and a far one
/// without reading the rows before it again and again.
const FIRST_BLOCK: usize = 10_000;
const BLOCK_GROWTH: usize = 4;

/// How far a search is, shared with the window.
pub struct SearchProgress {
    /// Cells looked at so far.
    pub cells: AtomicUsize,
    /// Cells to look at (0: not known yet).
    pub total: AtomicUsize,
    stop: AtomicBool,
    /// Stops the statement that is running. `None` once Replace All writes
    /// its changes: interrupting a statement that writes makes SQLite roll
    /// back the whole transaction, with all unwritten changes of the user.
    interrupt: Mutex<Option<rusqlite::InterruptHandle>>,
}

impl SearchProgress {
    pub fn new(interrupt: rusqlite::InterruptHandle) -> Self {
        SearchProgress { cells: AtomicUsize::new(0), total: AtomicUsize::new(0), stop: AtomicBool::new(false), interrupt: Mutex::new(Some(interrupt)) }
    }

    /// Stop searching. Returns `false` when it is too late for that.
    pub fn stop(&self) -> bool {
        // The lock is held while interrupting, so that `start_writing` waits.
        let Ok(handle) = self.interrupt.lock() else { return false };
        let Some(handle) = handle.as_ref() else { return false };
        self.stop.store(true, Ordering::Relaxed);
        handle.interrupt();
        true
    }

    pub fn can_stop(&self) -> bool {
        !self.stopped() && self.interrupt.lock().is_ok_and(|h| h.is_some())
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// From now on the search cannot be stopped. Returns `false` if it
    /// already was.
    fn start_writing(&self) -> bool {
        if let Ok(mut handle) = self.interrupt.lock() {
            *handle = None;
        }
        !self.stopped()
    }
}

pub enum SearchAction {
    /// Find the next (or previous) match after the cell `from` (row and
    /// position among the visible columns), wrapping around.
    Find { forward: bool, from: Option<(usize, usize)> },
    /// Replace every match as one change.
    ReplaceAll { replacement: String },
}

pub struct SearchJob {
    pub query: DataQuery,
    pub columns: Vec<String>,
    /// The columns searched, in their order on screen.
    pub visible: Vec<usize>,
    /// The number of rows, if it is known already.
    pub total_rows: Option<usize>,
    /// The grid shows at most this many rows.
    pub rows_limit: usize,
    pub matcher: CellMatcher,
    pub action: SearchAction,
}

#[derive(Debug, PartialEq)]
pub enum SearchResult {
    /// Row and column of the match.
    Found(usize, usize),
    NotFound,
    Replaced(usize),
    Stopped,
    Failed(String),
}

pub struct SearchOutcome {
    /// The number of rows of the query, if it had to be counted.
    pub counted: Option<usize>,
    pub replacing: bool,
    pub result: SearchResult,
}

impl SearchJob {
    /// Do the search (on the worker thread).
    pub fn run(&self, db: &mut Database, progress: &SearchProgress) -> SearchOutcome {
        let mut counted = None;
        let result = match self.search(db, progress, &mut counted) {
            // Stopping makes the running statement fail.
            _ if progress.stopped() => SearchResult::Stopped,
            Ok(result) => result,
            Err(e) => SearchResult::Failed(e),
        };
        SearchOutcome { counted, replacing: self.is_replacing(), result }
    }

    pub fn is_replacing(&self) -> bool {
        matches!(self.action, SearchAction::ReplaceAll { .. })
    }

    fn search(&self, db: &mut Database, progress: &SearchProgress, counted: &mut Option<usize>) -> Result<SearchResult, String> {
        let rows = match self.total_rows {
            Some(n) => n,
            None => {
                let n = db.count_rows(&self.query, &self.columns).map_err(|e| e.to_string())?;
                *counted = Some(n);
                n.min(self.rows_limit)
            }
        };
        progress.total.store(rows.saturating_mul(self.visible.len()), Ordering::Relaxed);
        if rows == 0 {
            return Ok(SearchResult::NotFound);
        }
        match &self.action {
            SearchAction::Find { forward, from } => {
                let found = self.find(db, progress, rows, *forward, *from).map_err(|e| e.to_string())?;
                Ok(found.map_or(SearchResult::NotFound, |(r, c)| SearchResult::Found(r, c)))
            }
            SearchAction::ReplaceAll { replacement } => self.replace_all(db, progress, rows, replacement),
        }
    }

    fn find(&self, db: &Database, progress: &SearchProgress, rows: usize, forward: bool, from: Option<(usize, usize)>) -> DbResult<Option<(usize, usize)>> {
        // Without a selection, every row is searched from the first (or
        // last) one on.
        let Some((row, pos)) = from.map(|(r, p)| (r.min(rows - 1), p)) else {
            return if forward { self.first_match(db, progress, 0..rows, &|_, _| true) } else { self.last_match(db, progress, 0..rows, &|_, _| true) };
        };
        // The start cell itself comes last.
        if forward {
            let after = self.first_match(db, progress, row..rows, &|r, p| r > row || p > pos)?;
            if after.is_some() || progress.stopped() {
                return Ok(after);
            }
            self.first_match(db, progress, 0..row + 1, &|r, p| r < row || p <= pos)
        } else {
            let before = self.last_match(db, progress, 0..row + 1, &|r, p| r < row || p < pos)?;
            if before.is_some() || progress.stopped() {
                return Ok(before);
            }
            self.last_match(db, progress, row..rows, &|r, p| r > row || p >= pos)
        }
    }

    /// Pass the rows of a range to `each` until it returns `false` or the
    /// search is stopped.
    fn scan(&self, db: &Database, progress: &SearchProgress, rows: Range<usize>, mut each: impl FnMut(usize, DataRow) -> bool) -> DbResult<()> {
        let mut index = rows.start;
        db.scan_rows(&self.query, &self.columns, rows.start, rows.len(), |row| {
            let more = each(index, row);
            index += 1;
            progress.cells.fetch_add(self.visible.len(), Ordering::Relaxed);
            more && !progress.stopped()
        })
    }

    fn matches(&self, row: &DataRow, col: usize) -> bool {
        row.values.get(col).and_then(searchable_text).is_some_and(|t| self.matcher.matches(&t))
    }

    /// The first match in the rows among the cells that `accept` (row,
    /// position among the visible columns) lets through.
    fn first_match(&self, db: &Database, progress: &SearchProgress, rows: Range<usize>, accept: &dyn Fn(usize, usize) -> bool) -> DbResult<Option<(usize, usize)>> {
        let mut found = None;
        self.scan(db, progress, rows, |r, row| {
            found = self.visible.iter().enumerate().find(|&(p, &c)| accept(r, p) && self.matches(&row, c)).map(|(_, &c)| (r, c));
            found.is_none()
        })?;
        Ok(found)
    }

    /// Like `first_match`, for the last match.
    fn last_match(&self, db: &Database, progress: &SearchProgress, rows: Range<usize>, accept: &dyn Fn(usize, usize) -> bool) -> DbResult<Option<(usize, usize)>> {
        let (mut end, mut size) = (rows.end, FIRST_BLOCK);
        while end > rows.start && !progress.stopped() {
            let start = end.saturating_sub(size).max(rows.start);
            let mut found = None;
            self.scan(db, progress, start..end, |r, row| {
                if let Some((_, &c)) = self.visible.iter().enumerate().rev().find(|&(p, &c)| accept(r, p) && self.matches(&row, c)) {
                    found = Some((r, c));
                }
                true
            })?;
            if found.is_some() {
                return Ok(found);
            }
            end = start;
            size = size.saturating_mul(BLOCK_GROWTH);
        }
        Ok(None)
    }

    fn replace_all(&self, db: &mut Database, progress: &SearchProgress, rows: usize, replacement: &str) -> Result<SearchResult, String> {
        let DataSource::Table { schema, name, key_columns: Some(keys), columns } = &self.query.source else { return Ok(SearchResult::NotFound) };
        let mut updates = Vec::new();
        self.scan(db, progress, 0..rows, |_, row| {
            for &c in &self.visible {
                let Some(text) = row.values.get(c).and_then(searchable_text) else { continue };
                if self.matcher.matches(&text) {
                    updates.push((row.key.clone(), columns[c].clone(), Value::Text(self.matcher.replace(&text, replacement))));
                }
            }
            true
        })
        .map_err(|e| e.to_string())?;
        if updates.is_empty() {
            return Ok(SearchResult::NotFound);
        }
        let (updates, as_text) = encode_updates(self.query.encoding, updates)?;
        if !progress.start_writing() {
            return Ok(SearchResult::Stopped);
        }
        db.arm_undo(tr("Replace All"));
        db.update_cells_as(schema, name, keys, &updates, as_text).map(SearchResult::Replaced).map_err(|e| e.to_string())
    }
}
