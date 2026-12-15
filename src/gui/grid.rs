//! Spreadsheet-like data grid used by the Browse Data tab and for the
//! results of the Execute SQL tab. Rows are fetched lazily in chunks so
//! tables with millions of rows can be scrolled smoothly.

use crate::i18n::{tr, tr_noop};
use crate::trf;
use super::format::{CellStyle, ColumnFormat, HAlign};
use crate::text_encoding::TextEncoding;
use super::theme;
use crate::db::{DataQuery, DataRow, DataSource, Database, DbResult, SortOrder};
use crate::sql::{quote_ident, value_display, value_to_sql_literal, value_to_text};
use eframe::egui::{self, Color32, FontId, Key, RichText, Sense, TextEdit};
use egui_extras::{Column, TableBuilder};
use rusqlite::types::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Characters drawn per cell at most, whatever the symbol limit is (a
/// cell is one line, so more would only cost time).
const MAX_CELL_CHARS: usize = 1000;
/// Most decoded images kept for Show images in cell.
const MAX_CACHED_IMAGES: usize = 200;

/// How the grid shows values (from the preferences).
#[derive(Clone)]
pub struct GridOptions {
    /// Text shown for NULL.
    pub null_text: String,
    pub colors: crate::config::CellColors,
    /// Most characters shown in a cell.
    pub symbol_limit: usize,
    /// Show images stored in cells as small pictures.
    pub show_images: bool,
    /// Font size (0: the normal size).
    pub font_size: f32,
    /// An installed font family (empty: the built-in font).
    pub font_family: String,
    /// Milliseconds after typing into a filter before it is applied.
    pub filter_delay_ms: u64,
    /// Wrap long values in rows with adjusted heights.
    pub word_wrap: bool,
}

impl Default for GridOptions {
    fn default() -> Self {
        GridOptions { null_text: "NULL".into(), colors: Default::default(), symbol_limit: 5000, show_images: false, font_size: 0.0, font_family: String::new(), filter_delay_ms: 0, word_wrap: true }
    }
}

impl GridOptions {
    /// The options of the Browse Data grid.
    pub fn browse(settings: &crate::config::Settings) -> Self {
        GridOptions {
            null_text: settings.null_text.clone(),
            colors: settings.cell_colors,
            symbol_limit: settings.symbol_limit,
            show_images: settings.show_images_in_cell,
            font_size: settings.data_font_size,
            font_family: settings.data_font.clone(),
            filter_delay_ms: settings.filter_delay_ms,
            word_wrap: settings.cell_word_wrap,
        }
    }

    /// The options of the Execute SQL results.
    pub fn results(settings: &crate::config::Settings) -> Self {
        GridOptions { font_size: settings.results_font_size, ..Self::browse(settings) }
    }
}

fn rgb(c: Option<[u8; 3]>) -> Option<Color32> {
    c.map(|[r, g, b]| Color32::from_rgb(r, g, b))
}
/// Number of cached chunks kept before the cache is cleared.
const MAX_CACHED_CHUNKS: usize = 64;

/// Most rows laid out at once. Positions on screen are 32-bit floating-point
/// numbers, which get too coarse further down, so the grid lays out a part of
/// a larger table and moves it along when the user scrolls to within
/// `WINDOW_MARGIN` rows of its ends.
const WINDOW_ROWS: usize = 50_000;
const WINDOW_MARGIN: usize = 5_000;

/// The distance of the rows of a large table whose rowids are looked up in
/// the background.
const INDEX_STEP: usize = 50_000;

/// The width of the scroll bar of a grid with more than `WINDOW_ROWS` rows.
const SCROLL_BAR_WIDTH: f32 = 12.0;

/// Something the user did in the grid that the owner has to handle.
#[derive(Debug, Clone)]
pub enum GridEvent {
    /// Filters or sorting changed: the data must be reloaded.
    QueryChanged,
    /// The user finished editing a cell.
    CommitEdit { row: usize, col: usize, value: Value },
    /// Set the selected cells to NULL.
    SetNull,
    /// Set the selected cells to an empty text (Delete key).
    SetEmpty,
    /// The selection was copied; empty it (Ctrl+X): NOT NULL columns get an
    /// empty text, the others NULL.
    Cut,
    /// Tab in the last cell: insert a new record at the end.
    AppendRecord,
    /// Print the selection or the table (Ctrl+P is handled globally).
    Print,
    /// Delete the selected rows.
    DeleteRows,
    /// Insert a copy of the row under the cursor.
    DuplicateRow,
    /// The user tried to change data that cannot be changed.
    EditRefused,
    /// Selection moved (the cell editor dock follows it).
    SelectionChanged,
    /// Paste clipboard text (Ctrl+V or the context menu) at the selection.
    Paste(String),
    /// Browse the row that the foreign key in this cell refers to.
    JumpToForeignKey { row: usize, col: usize },
    /// Open the Edit Display Format dialog for a column.
    EditDisplayFormat(usize),
    /// Open the Edit Conditional Formats dialog for a column.
    EditConditionalFormats(usize),
    /// Add a conditional format with this condition to a column.
    AddConditionalFormat(usize, String),
    /// Remove the conditional formats of a column.
    ClearConditionalFormats(usize),
    /// Ctrl+Shift+click: open a URL or file name stored in a cell.
    OpenValue(String),
    /// Unlock view editing with this key column, or lock it again.
    UnlockView(Option<String>),
    /// Set Encoding: use this text encoding for all tables from now on.
    SetDefaultEncoding(Option<TextEncoding>),
}

/// How many frames a Paste chosen in the context menu waits for the
/// clipboard text before it is given up.
const PASTE_REQUEST_FRAMES: u64 = 10;

/// Tooltip of the filter boxes: the filter syntax.
pub const FILTER_HELP: &str = tr_noop(
    "text: contains the text\n\
=value, <>value, >value, >=value, <value, <=value: compare\n\
low~high: between two values\n\
/pattern/: matches the regular expression\n\
=NULL, <>NULL: is (not) NULL; =: is empty",
);

/// Column widths are fitted to the header and this many rows when a grid
/// is first shown, within these limits (in points).
const FIT_ROWS: usize = 50;
const MIN_COLUMN_WIDTH: f32 = 40.0;
const MAX_COLUMN_WIDTH: f32 = 300.0;
/// The widest a column gets by double-clicking its right border, and the
/// widest remembered width that is used.
const MAX_FITTED_WIDTH: f32 = 2000.0;

/// The last cells copied from a grid: the clipboard text and the values
/// it was made from.
struct CellCopy {
    text: String,
    values: Vec<Vec<Value>>,
}

thread_local! {
    static LAST_COPY: std::cell::RefCell<Option<CellCopy>> = const { std::cell::RefCell::new(None) };
}

/// The values of the cells that were copied last, if `text` is the text
/// that copy put on the clipboard. Pasting them again keeps
/// their types, so binary data stays a BLOB instead of becoming its hex
/// text, and a single cell is one value even with tabs or
/// line breaks.
pub fn copied_values(text: &str) -> Option<Vec<Vec<Value>>> {
    LAST_COPY.with(|c| c.borrow().as_ref().filter(|copy| copy.text == text).map(|copy| copy.values.clone()))
}

/// Parse tab-separated clipboard text (as written by Copy and by
/// spreadsheets) into rows of fields. Fields may be quoted with `"` at
/// their start, which allows tabs, line breaks and doubled quotes inside
/// them. A final line break does not start a new row. An empty
/// unquoted field is NULL (`None`), and the character 0x01, which some
/// spreadsheets write for a tab inside a cell, becomes a tab again.
pub fn parse_clipboard_table(text: &str) -> Vec<Vec<Option<String>>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    let mut at_field_start = true;
    let finish = |field: &mut String, quoted: &mut bool| -> Option<String> {
        let value = std::mem::take(field).replace('\u{1}', "\t");
        let was_quoted = std::mem::replace(quoted, false);
        (was_quoted || !value.is_empty()).then_some(value)
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if at_field_start => {
                // Quoted field: read up to the closing quote. It only is one
                // if that quote ends the field; otherwise the quote is part
                // of the text (a lone quote must not take the rest of
                // the clipboard).
                let mut look = chars.clone();
                let mut value = String::new();
                let mut closed = false;
                while let Some(q) = look.next() {
                    if q == '"' {
                        if look.peek() == Some(&'"') {
                            look.next();
                            value.push('"');
                        } else {
                            closed = matches!(look.peek(), None | Some('\t' | '\n' | '\r'));
                            break;
                        }
                    } else {
                        value.push(q);
                    }
                }
                if closed {
                    chars = look;
                    field.push_str(&value);
                    quoted = true;
                } else {
                    field.push('"');
                }
                at_field_start = false;
            }
            '\t' => {
                row.push(finish(&mut field, &mut quoted));
                at_field_start = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(finish(&mut field, &mut quoted));
                rows.push(std::mem::take(&mut row));
                at_field_start = true;
            }
            c => {
                field.push(c);
                at_field_start = false;
            }
        }
    }
    if !at_field_start || !field.is_empty() || !row.is_empty() {
        row.push(finish(&mut field, &mut quoted));
        rows.push(row);
    }
    rows
}

struct CellEdit {
    row: usize,
    col: usize,
    text: String,
    focus_requested: bool,
    /// Foreign key cells: the values of the referenced column, offered in
    /// a drop-down below the editor.
    choices: Vec<String>,
    /// Where the drop-down was drawn in the last frame.
    popup: Option<egui::Rect>,
}

/// Most values of a referenced column offered while editing a foreign key.
const MAX_FK_CHOICES: usize = 1000;

/// The selected rows and columns.
type CellSelection = Option<(std::ops::RangeInclusive<usize>, std::ops::RangeInclusive<usize>)>;

/// What decides which rows a grid shows and in which order: the sort order,
/// the column filters and the global filter.
type RowOrder = (Vec<(usize, SortOrder)>, Vec<String>, String);

pub struct DataGrid {
    salt: u64,
    pub query: DataQuery,
    pub columns: Vec<String>,
    pub total_rows: usize,
    cache: HashMap<usize, Vec<DataRow>>,
    chunk_size: usize,
    pub error: Option<String>,
    /// Selection anchor and cursor (row, column); the selection is the
    /// rectangle between them.
    pub anchor: Option<(usize, usize)>,
    pub cursor: Option<(usize, usize)>,
    editing: Option<CellEdit>,
    pub show_filters: bool,
    scroll_to: Option<usize>,
    /// The selection was made with the row numbers: whole records are
    /// selected, so Delete deletes them.
    whole_rows: bool,
    /// Column to scroll into view sideways in the next frame.
    scroll_to_col: Option<usize>,
    has_focus: bool,
    /// Frame in which Paste was chosen in the context menu. The clipboard
    /// text arrives as a paste event a frame later; it is accepted for a few
    /// frames even though the menu click removed the grid's focus.
    paste_requested: Option<u64>,
    /// Initial widths of the row number column and the data columns,
    /// fitted to their contents when the grid is first shown.
    fitted_widths: Option<(f32, Vec<f32>)>,
    /// Widths to start with instead of fitted ones (remembered per table
    /// and stored in projects); 0 means "fit".
    pub saved_widths: Vec<f32>,
    /// The width of each column as drawn in the last frame (0: not drawn).
    pub column_widths: Vec<f32>,
    /// A column whose right border was double-clicked and the width that
    /// fits its loaded values, to be set in the next frame.
    fit_column: Option<(usize, f32)>,
    /// Columns picked by Shift+click on their names, to hide them or all
    /// others, and the cell selection at that time: they are forgotten
    /// when it changes.
    picked: BTreeSet<usize>,
    picked_with: CellSelection,
    /// First and last row index drawn in the last frame.
    pub visible_rows: (usize, usize),
    /// Columns hidden by the user (display only; filters still apply).
    pub hidden: Vec<bool>,
    /// Show the rowid (read-only) after the row numbers.
    pub show_rowid: bool,
    /// Per column: the column is a single-column foreign key.
    pub foreign_keys: Vec<bool>,
    /// Per column: the referenced table (as SQL) and column of a foreign
    /// key, for the drop-down of values while editing.
    pub fk_targets: Vec<Option<(String, String)>>,
    /// The grid shows a view (it can be unlocked for editing).
    pub is_view: bool,
    /// Adjust rows to contents (a checkable item of the row number
    /// menu): the rows on screen are made tall enough for their values.
    pub adjust_rows: bool,
    /// Rows made taller to show multi-line values, by row index.
    pub row_heights: HashMap<usize, f32>,
    /// Rows whose height fits their values, and the column widths (negative
    /// for hidden columns) they were measured with.
    measured_rows: HashSet<usize>,
    measured_widths: Vec<f32>,
    /// Per column: display format, style and conditional formats.
    pub formats: Vec<ColumnFormat>,
    /// Number of leading visible columns that stay in place when scrolling
    /// sideways.
    pub frozen: usize,
    /// Vertical scroll offset shared by the frozen and the scrolling part,
    /// and whether the scrolling part must follow it in the next frame.
    v_offset: f32,
    sync_main: bool,
    /// A filter was typed into: apply it at this time (filter delay).
    filter_due: Option<std::time::Instant>,
    /// Decoded images of cells (Show images in cell), by (row, column).
    images: HashMap<(usize, usize), Option<egui::TextureHandle>>,
    /// How far the number of rows is known ("determining row
    /// count…", ">= n").
    pub row_count: RowCount,
    /// Positions and rowids of rows read before, and of every
    /// `INDEX_STEP`-th row of a large table: rows far down are found from the
    /// nearest of them (see `fetch_chunk`).
    known_rows: BTreeMap<usize, i64>,
    /// The rows that are laid out, when there are more than `WINDOW_ROWS`:
    /// the first one. `v_offset` counts from there.
    window: usize,
    /// The height of the rows on screen in the last frame.
    view_height: f32,
    /// The height of a row that is not taller, without the space below it.
    base_height: f32,
    /// The number of digits that fit the column of the row numbers.
    number_digits: usize,
    /// The user tried to change data that cannot be changed.
    edit_refused: bool,
    /// The order of the rows read last.
    row_order: RowOrder,
    /// The row count running on another connection.
    pending_count: Option<PendingCount>,
}

/// How far the number of rows of a grid is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowCount {
    Complete,
    /// At least `total_rows` rows; the count is still running.
    Partial,
}

/// A row count on a read-only connection of its own, so that a large table
/// can be browsed while it is counted.
struct PendingCount {
    rx: std::sync::mpsc::Receiver<Counted>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    interrupt: std::sync::Arc<std::sync::Mutex<Option<rusqlite::InterruptHandle>>>,
}

/// What the connection that counts the rows finds.
enum Counted {
    Rows(DbResult<usize>),
    /// Positions and rowids of some rows of a large table.
    Index(Vec<(usize, i64)>),
}

impl Drop for PendingCount {
    /// A count that is no longer needed is stopped (it would also keep a
    /// read lock that delays writing the changes).
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Ok(Some(handle)) = self.interrupt.lock().as_deref() {
            handle.interrupt();
        }
    }
}

impl DataGrid {
    pub fn new(db: &Database, query: DataQuery, chunk_size: usize, show_filters: bool) -> DbResult<Self> {
        let columns = db.source_columns(&query.source)?;
        let mut grid = Self::from_parts(query, columns, 0, chunk_size, show_filters);
        grid.start_count(db)?;
        Ok(grid)
    }

    /// The number of rows is known.
    pub(super) fn set_total(&mut self, n: usize) {
        self.total_rows = n;
        self.row_count = RowCount::Complete;
    }

    /// Find the number of rows: from the first rows when there are only a
    /// few, otherwise by counting, on another connection while the table
    /// can be browsed (a file database without unwritten changes), or here.
    fn start_count(&mut self, db: &Database) -> DbResult<()> {
        self.pending_count = None;
        self.known_rows.clear();
        if let DataSource::Static { rows, .. } = &self.query.source {
            let n = rows.len();
            self.set_total(n);
            return Ok(());
        }
        let first = db.fetch_rows(&self.query, &self.columns, 0, self.chunk_size)?;
        let loaded = first.len();
        self.cache.insert(0, first);
        if loaded < self.chunk_size {
            self.set_total(loaded);
            return Ok(());
        }
        let background = matches!(&self.query.source, DataSource::Table { schema, .. } if schema == "main") && !db.is_in_memory() && !db.is_dirty() && db.path().is_file();
        if !background {
            let n = db.count_rows(&self.query, &self.columns)?;
            self.set_total(n);
            return Ok(());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let interrupt = std::sync::Arc::new(std::sync::Mutex::new(None));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let (path, query, columns, handle) = (db.path().to_path_buf(), self.query.clone(), self.columns.clone(), interrupt.clone());
        std::thread::spawn(move || {
            let counter = match Database::open(&path, true) {
                Ok(counter) => counter,
                Err(e) => {
                    let _ = tx.send(Counted::Rows(Err(e)));
                    return;
                }
            };
            if let Ok(mut h) = handle.lock() {
                *h = Some(counter.connection().get_interrupt_handle());
            }
            let result = counter.count_rows(&query, &columns);
            let large = result.as_ref().is_ok_and(|n| *n > INDEX_STEP);
            let _ = tx.send(Counted::Rows(result));
            if large && query.is_rowid_order() && let Ok(index) = counter.rowid_index(&query, INDEX_STEP, &stopped) {
                let _ = tx.send(Counted::Index(index));
            }
        });
        self.pending_count = Some(PendingCount { rx, stop, interrupt });
        self.total_rows = loaded;
        self.row_count = RowCount::Partial;
        Ok(())
    }

    /// Take the result of a running count; while it runs, more rows become
    /// reachable as the user scrolls to the end. A count that failed on the
    /// other connection (e.g. a function only this one has) is done here.
    fn poll_count(&mut self, ctx: &egui::Context, db: &Database) {
        let Some(pending) = &self.pending_count else {
            // The count was stopped (see `stop_count`).
            self.complete_count(db);
            return;
        };
        match pending.rx.try_recv() {
            Ok(Counted::Rows(Ok(n))) => {
                // The index may follow.
                if self.row_count != RowCount::Complete {
                    self.set_total(n);
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Ok(Counted::Index(index)) => {
                self.known_rows.extend(index);
                self.pending_count = None;
            }
            Ok(Counted::Rows(Err(_))) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending_count = None;
                self.complete_count(db);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                if self.row_count != RowCount::Complete && self.visible_rows.1 + 1 >= self.total_rows {
                    let chunk = self.total_rows / self.chunk_size;
                    let more = db.fetch_rows(&self.query, &self.columns, chunk * self.chunk_size, self.chunk_size).map(|r| r.len()).unwrap_or(0);
                    if more < self.chunk_size {
                        self.set_total(chunk * self.chunk_size + more);
                        return;
                    }
                    self.total_rows = (chunk + 1) * self.chunk_size;
                }
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
    }

    /// Stop a running count; it is done here in the next frame.
    pub fn stop_count(&mut self) {
        self.pending_count = None;
    }

    /// Make sure the number of rows is known (for actions on all rows).
    pub fn complete_count(&mut self, db: &Database) {
        if self.row_count == RowCount::Complete {
            return;
        }
        match db.count_rows(&self.query, &self.columns) {
            Ok(n) => self.set_total(n),
            Err(e) => {
                self.pending_count = None;
                self.row_count = RowCount::Complete;
                self.error = Some(e.to_string());
            }
        }
    }

    /// A grid whose columns and row count are already known (computed by
    /// the SQL execution thread).
    pub fn from_parts(query: DataQuery, columns: Vec<String>, total_rows: usize, chunk_size: usize, show_filters: bool) -> Self {
        static NEXT_SALT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut query = query;
        query.filters.resize(columns.len(), String::new());
        let mut grid = DataGrid {
            salt: NEXT_SALT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            query,
            columns,
            total_rows,
            cache: HashMap::new(),
            chunk_size: chunk_size.max(16),
            error: None,
            anchor: None,
            cursor: None,
            editing: None,
            show_filters,
            scroll_to: None,
            whole_rows: false,
            scroll_to_col: None,
            has_focus: false,
            paste_requested: None,
            fitted_widths: None,
            saved_widths: Vec::new(),
            column_widths: Vec::new(),
            fit_column: None,
            picked: BTreeSet::new(),
            picked_with: None,
            visible_rows: (0, 0),
            hidden: Vec::new(),
            show_rowid: false,
            foreign_keys: Vec::new(),
            fk_targets: Vec::new(),
            is_view: false,
            adjust_rows: false,
            row_heights: HashMap::new(),
            measured_rows: HashSet::new(),
            measured_widths: Vec::new(),
            formats: Vec::new(),
            frozen: 0,
            v_offset: 0.0,
            sync_main: false,
            filter_due: None,
            images: HashMap::new(),
            row_count: RowCount::Complete,
            edit_refused: false,
            row_order: Default::default(),
            known_rows: BTreeMap::new(),
            window: 0,
            view_height: 0.0,
            base_height: 0.0,
            number_digits: 0,
            pending_count: None,
        };
        grid.row_order = grid.current_order();
        grid.hidden = vec![false; grid.columns.len()];
        grid.formats = vec![ColumnFormat::default(); grid.columns.len()];
        grid
    }

    fn current_order(&self) -> RowOrder {
        (self.query.sort.clone(), self.query.filters.clone(), self.query.global_filter.clone())
    }

    /// Show the first row, and select it if a cell was selected: after
    /// sorting or filtering, other records are at the old position.
    fn go_to_top(&mut self) {
        self.window = 0;
        self.v_offset = 0.0;
        self.sync_main = true;
        self.scroll_to = None;
        self.whole_rows = false;
        self.cursor = self.cursor.map(|(_, c)| (0, c));
        self.anchor = self.cursor;
        // Columns picked by Shift+click stay picked.
        self.picked_with = self.selection();
    }

    /// Re-read the row count and drop cached rows (after edits, filter
    /// changes, ...). When the sort order or a filter changed, the grid goes
    /// to the first row. Errors are kept in `self.error`.
    pub fn reload(&mut self, db: &Database) {
        self.cache.clear();
        // Values may have changed: measure the rows again.
        self.measured_rows.clear();
        self.images.clear();
        self.filter_due = None;
        self.editing = None;
        let order = self.current_order();
        if order != self.row_order {
            self.row_order = order;
            // The heights belong to the rows that were there.
            self.row_heights.clear();
            self.go_to_top();
        }
        match self.start_count(db) {
            Ok(()) => self.error = None,
            Err(e) => {
                self.set_total(0);
                self.error = Some(e.to_string());
            }
        }
        if let Some((r, c)) = self.cursor {
            if self.total_rows == 0 {
                self.cursor = None;
                self.anchor = None;
            } else if r >= self.total_rows {
                self.cursor = Some((self.total_rows - 1, c));
                self.anchor = self.cursor;
            }
        }
    }

    pub fn is_editable(&self) -> bool {
        self.query.is_editable()
    }

    /// Read rows from `offset` on. SQLite has to step over all rows before
    /// them, so in a table shown in its stored order the steps are counted
    /// from the nearest row whose rowid is known, or from the end (`total`).
    fn fetch_chunk(known_rows: &mut BTreeMap<usize, i64>, total: Option<usize>, db: &Database, query: &DataQuery, columns: &[String], offset: usize, limit: usize) -> DbResult<Vec<DataRow>> {
        if !query.is_rowid_order() {
            return db.fetch_rows(query, columns, offset, limit);
        }
        let limit = total.map_or(limit, |t| limit.min(t.saturating_sub(offset)));
        let before = known_rows.range(..=offset).next_back().map(|(&n, &rowid)| (n, rowid));
        let end = offset + limit;
        let after = known_rows.range(end..).next().map(|(&n, &rowid)| (n, Some(rowid))).or(total.map(|t| (t, None)));
        let skip = offset - before.map_or(0, |(n, _)| n);
        let rows = match after {
            Some((n, from)) if n - end < skip => db.fetch_rows_near(query, columns, from, true, n - end, limit)?,
            _ => db.fetch_rows_near(query, columns, before.map(|(_, rowid)| rowid), false, skip, limit)?,
        };
        if let Some(Value::Integer(rowid)) = rows.first().and_then(|r| r.key.first()) {
            known_rows.insert(offset, *rowid);
        }
        Ok(rows)
    }

    /// The background has finished counting and looking up rows.
    #[cfg(test)]
    pub(super) fn is_indexed(&self) -> bool {
        self.pending_count.is_none() && self.row_count == RowCount::Complete
    }

    /// The number of rows, if it is known.
    fn known_total(&self) -> Option<usize> {
        (self.row_count == RowCount::Complete).then_some(self.total_rows)
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_chunk(cache: &mut HashMap<usize, Vec<DataRow>>, known_rows: &mut BTreeMap<usize, i64>, total: Option<usize>, db: &Database, query: &DataQuery, columns: &[String], chunk_size: usize, chunk: usize) -> Option<String> {
        if cache.contains_key(&chunk) {
            return None;
        }
        if cache.len() >= MAX_CACHED_CHUNKS {
            cache.clear();
        }
        match Self::fetch_chunk(known_rows, total, db, query, columns, chunk * chunk_size, chunk_size) {
            Ok(rows) => {
                cache.insert(chunk, rows);
                None
            }
            Err(e) => {
                cache.insert(chunk, Vec::new());
                Some(e.to_string())
            }
        }
    }

    /// Get a row, fetching it from the database if needed.
    pub fn row(&mut self, db: &Database, index: usize) -> Option<&DataRow> {
        let chunk = index / self.chunk_size;
        let total = self.known_total();
        if let Some(err) = Self::ensure_chunk(&mut self.cache, &mut self.known_rows, total, db, &self.query, &self.columns, self.chunk_size, chunk) {
            self.error = Some(err);
        }
        self.cache.get(&chunk)?.get(index % self.chunk_size)
    }

    pub fn value_at(&mut self, db: &Database, row: usize, col: usize) -> Option<Value> {
        self.row(db, row)?.values.get(col).cloned()
    }

    /// Selected rectangle as (rows, columns) inclusive ranges.
    pub fn selection(&self) -> Option<(std::ops::RangeInclusive<usize>, std::ops::RangeInclusive<usize>)> {
        let (cr, cc) = self.cursor?;
        let (ar, ac) = self.anchor.unwrap_or((cr, cc));
        Some((ar.min(cr)..=ar.max(cr), ac.min(cc)..=ac.max(cc)))
    }

    /// The column is shown with a display format; its cells show computed
    /// text and cannot be edited in the grid.
    pub fn has_display_format(&self, col: usize) -> bool {
        self.formats.get(col).is_some_and(|f| f.display.is_some())
    }

    /// Put the display formats and the conditions of the conditional
    /// formats into the query. Call `reload` afterwards.
    pub fn apply_formats(&mut self) {
        self.formats.resize(self.columns.len(), ColumnFormat::default());
        self.query.display = self.formats.iter().zip(&self.columns).map(|(f, c)| f.display.as_ref().map(|d| d.expression(c))).collect();
        self.query.flags = self
            .formats
            .iter()
            .enumerate()
            .flat_map(|(c, f)| f.conditions.iter().map(move |cond| (c, cond.condition.clone())))
            .collect();
    }

    /// Give the grid the keyboard focus (arrow keys, typing to edit).
    pub fn focus(&mut self) {
        self.has_focus = true;
    }

    /// Whether any column filter or the global filter is set.
    pub fn has_filters(&self) -> bool {
        self.query.filters.iter().any(|f| !f.is_empty()) || !self.query.global_filter.is_empty()
    }

    /// Clear the column filters and the global filter.
    pub fn clear_filters(&mut self) {
        self.query.filters.iter_mut().for_each(String::clear);
        self.query.global_filter.clear();
    }

    /// Adjust rows to contents: make each row tall enough for the most
    /// lines of its visible cells (at most 30 lines). `count_lines` counts
    /// the lines of a text in a column (more than its line breaks when long
    /// lines wrap).
    fn adjust_rows_to_contents(&mut self, db: &Database, rows: &[usize], row_height: f32, count_lines: &dyn Fn(usize, &str) -> usize) {
        let line = row_height - 4.0;
        let vis = self.visible_columns();
        for &r in rows {
            let lines = vis
                .iter()
                .filter_map(|&c| Some((c, self.value_at(db, r, c)?)))
                .map(|(c, v)| match v {
                    Value::Text(t) => count_lines(c, &t).max(1),
                    _ => 1,
                })
                .max()
                .unwrap_or(1)
                .min(30);
            if lines > 1 {
                self.row_heights.insert(r, row_height + (lines - 1) as f32 * line);
            } else {
                self.row_heights.remove(&r);
            }
        }
    }

    /// Adjust rows to contents for the rows on screen that were not measured
    /// yet (all of them again when column widths change while words wrap or
    /// columns are hidden or shown).
    fn adjust_visible_rows(&mut self, ui: &egui::Ui, db: &Database, options: &GridOptions, row_height: f32) {
        let key: Vec<f32> = self.column_widths.iter().enumerate().map(|(c, &w)| if self.hidden.get(c).copied().unwrap_or(false) { -1.0 } else if options.word_wrap { w } else { 0.0 }).collect();
        if key != self.measured_widths {
            self.measured_rows.clear();
            self.measured_widths = key;
        }
        let (from, to) = self.visible_rows;
        // A few rows beyond the screen, since shorter rows let more in.
        let rows: Vec<usize> = (from..(to + 20).min(self.total_rows)).filter(|r| !self.measured_rows.contains(r)).collect();
        if rows.is_empty() {
            return;
        }
        let widths = self.column_widths.clone();
        let font = egui::TextStyle::Body.resolve(ui.style());
        let font = if options.font_size > 0.0 { egui::FontId::new(options.font_size, font.family) } else { font };
        let wrap = options.word_wrap;
        let ctx = ui.ctx().clone();
        let count = |c: usize, text: &str| text_lines(&ctx, text, &font, widths.get(c).copied().filter(|_| wrap));
        let before: Vec<Option<f32>> = rows.iter().map(|r| self.row_heights.get(r).copied()).collect();
        self.adjust_rows_to_contents(db, &rows, row_height, &count);
        self.measured_rows.extend(rows.iter().copied());
        if rows.iter().zip(before).any(|(r, b)| self.row_heights.get(r).copied() != b) {
            ui.ctx().request_repaint();
        }
    }

    /// Scroll the column into view in the next frame.
    pub fn scroll_to_column(&mut self, col: usize) {
        self.scroll_to_col = Some(col);
    }

    /// Select a whole column (all its rows), without scrolling up or down.
    pub fn select_column(&mut self, col: usize) {
        self.whole_rows = false;
        self.anchor = Some((0, col));
        self.cursor = Some((self.total_rows.saturating_sub(1), col));
    }

    /// Shift+click on a column name: pick the column, or no longer. The
    /// first one is added to columns that are selected as a whole.
    pub(super) fn toggle_picked(&mut self, col: usize) {
        let selection = self.selection();
        if self.picked.is_empty() && !self.whole_rows && self.total_rows > 1 && let Some((rows, cols)) = &selection && rows.end() - rows.start() + 1 == self.total_rows {
            let hidden = &self.hidden;
            self.picked = cols.clone().filter(|&c| !hidden.get(c).copied().unwrap_or(false)).collect();
        }
        if !self.picked.remove(&col) {
            self.picked.insert(col);
        }
        self.picked_with = selection;
    }

    pub fn select_cell(&mut self, row: usize, col: usize) {
        self.whole_rows = false;
        self.cursor = Some((row, col));
        self.anchor = Some((row, col));
        self.scroll_to = Some(row);
    }

    /// Keys of all selected rows (for deleting records).
    pub fn selected_keys(&mut self, db: &Database) -> Vec<Vec<Value>> {
        let Some((rows, _)) = self.selection() else { return Vec::new() };
        rows.filter_map(|r| self.row(db, r).map(|row| row.key.clone())).collect()
    }

    /// The rows are identified by a rowid, which can be shown.
    pub fn has_rowid(&self) -> bool {
        matches!(&self.query.source, crate::db::DataSource::Table { key_columns: Some(k), .. } if k.len() == 1 && (k[0] == "_rowid_" || k[0] == "rowid"))
    }

    /// Indices of the columns that are not hidden.
    pub fn visible_columns(&self) -> Vec<usize> {
        (0..self.columns.len()).filter(|&c| !self.hidden.get(c).copied().unwrap_or(false)).collect()
    }

    /// The nearest visible column at or after (`forward`) / before `c`.
    fn step_column(&self, c: usize, forward: bool) -> usize {
        let vis = self.visible_columns();
        let found = if forward { vis.iter().find(|&&v| v > c) } else { vis.iter().rev().find(|&&v| v < c) };
        found.copied().unwrap_or(c)
    }

    /// Selected rows as INSERT statements ("Copy as SQL").
    pub fn copy_as_sql(&mut self, db: &Database) -> String {
        let Some(table) = self.query.table_name().map(str::to_owned) else { return String::new() };
        let Some((rows, cols)) = self.selection() else { return String::new() };
        let cols: Vec<usize> = cols.filter(|c| !self.hidden.get(*c).copied().unwrap_or(false)).collect();
        let names: Vec<String> = cols.iter().map(|&c| quote_ident(&self.columns[c])).collect();
        let mut out = String::new();
        for r in rows {
            let values: Vec<String> = cols.iter().map(|&c| value_to_sql_literal(&self.value_at(db, r, c).unwrap_or(Value::Null))).collect();
            out.push_str(&format!("INSERT INTO {}({}) VALUES ({});\n", quote_ident(&table), names.join(","), values.join(",")));
        }
        out
    }

    /// Selected cells as tab separated text.
    /// Print: the headers and texts of the selected cells (if more than one
    /// is selected) or of all rows (at most `limit`), and the number of rows
    /// that would be printed without the limit.
    pub fn rows_for_print(&mut self, db: &Database, limit: usize) -> (Vec<String>, Vec<Vec<String>>, usize) {
        let visible = self.visible_columns();
        let (rows, cols): (std::ops::Range<usize>, Vec<usize>) = match self.selection() {
            Some((r, c)) if r.start() != r.end() || c.start() != c.end() => {
                (*r.start()..*r.end() + 1, visible.iter().copied().filter(|v| c.contains(v)).collect())
            }
            _ => (0..self.total_rows, visible),
        };
        let total = rows.len();
        let headers = cols.iter().map(|&c| self.columns[c].clone()).collect();
        let null = "NULL";
        let out = rows
            .take(limit)
            .map(|r| cols.iter().map(|&c| self.value_at(db, r, c).map(|v| value_display(&v, null)).unwrap_or_default()).collect())
            .collect();
        (headers, out, total)
    }

    pub fn copy_selection(&mut self, db: &Database, with_headers: bool) -> String {
        let Some((rows, cols)) = self.selection() else { return String::new() };
        let hidden = self.hidden.clone();
        let cols: Vec<usize> = cols.filter(|c| !hidden.get(*c).copied().unwrap_or(false)).collect();
        if cols.is_empty() {
            return String::new();
        }
        let mut out = String::new();
        // Fields with tabs, line breaks (also a lone CR) or quotes are
        // quoted. An empty text is written as "" so that pasting it gives
        // an empty text again, not NULL (an empty field).
        let quote = |s: String| -> String {
            if s.is_empty() || s.contains(['\t', '\n', '\r', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
        };
        if with_headers {
            let names: Vec<String> = cols.iter().map(|&c| quote(self.columns[c].clone())).collect();
            out.push_str(&names.join("\t"));
            out.push('\n');
        }
        let single = rows.start() == rows.end() && cols.len() == 1 && !with_headers;
        let mut copied = Vec::new();
        for r in rows {
            let row: Vec<Value> = cols.iter().map(|&c| self.value_at(db, r, c).unwrap_or(Value::Null)).collect();
            let texts: Vec<String> = row
                .iter()
                .map(|v| match v {
                    Value::Null if !single => String::new(),
                    v if single => value_to_text(v),
                    v => quote(value_to_text(v)),
                })
                .collect();
            out.push_str(&texts.join("\t"));
            out.push('\n');
            copied.push(row);
        }
        if single {
            out.pop();
        }
        // With the header line, the text is pasted as text.
        let copy = (!with_headers).then(|| CellCopy { text: out.clone(), values: copied });
        LAST_COPY.with(|c| *c.borrow_mut() = copy);
        out
    }

    /// Start editing a cell. `initial` replaces the current value (the user
    /// started typing into the selected cell).
    fn start_edit(&mut self, db: &Database, row: usize, col: usize, initial: Option<String>) {
        if !self.is_editable() {
            self.edit_refused = true;
            return;
        }
        if self.has_display_format(col) {
            return;
        }
        let value = self.value_at(db, row, col).unwrap_or(Value::Null);
        if crate::sql::is_binary(&value) {
            // Binary data can only be edited in the Edit Database Cell dock;
            // BLOBs that hold text can be edited here.
            return;
        }
        let text = match (initial, value) {
            (Some(t), _) => t,
            (None, Value::Null) => String::new(),
            (None, v) => value_to_text(&v),
        };
        let choices = match self.fk_targets.get(col).cloned().flatten() {
            Some((table, column)) => {
                let column = quote_ident(&column);
                let sql = format!("SELECT DISTINCT {column} FROM {table} WHERE {column} IS NOT NULL ORDER BY 1 LIMIT {MAX_FK_CHOICES}");
                db.connection()
                    .prepare(&sql)
                    .and_then(|mut stmt| stmt.query_map([], |r| r.get::<_, Value>(0)).map(|rows| rows.filter_map(Result::ok).map(|v| value_to_text(&v)).collect()))
                    .unwrap_or_default()
            }
            None => Vec::new(),
        };
        self.editing = Some(CellEdit { row, col, text, focus_requested: false, choices, popup: None });
    }

    /// Process keyboard navigation while the grid has focus.
    #[cfg(test)]
    pub(super) fn set_focus_for_test(&mut self, focus: bool) {
        self.has_focus = focus;
    }

    /// Widths for the row number column and each data column that fit the
    /// header and the first rows when a table is shown.
    fn fit_widths(&mut self, ui: &egui::Ui, db: &Database, null_text: &str) -> (f32, Vec<f32>) {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let measure = |text: &str| {
            let text: String = text.chars().take(80).collect();
            ui.painter().layout_no_wrap(text, font.clone(), Color32::WHITE).size().x
        };
        // Cell padding; headers also leave room for a sort arrow.
        let pad = ui.spacing().item_spacing.x * 2.0 + 8.0;
        let mut widths: Vec<f32> = self.columns.iter().map(|c| measure(c) + pad + 20.0).collect();
        let mut texts: Vec<Vec<String>> = Vec::new();
        for r in 0..self.total_rows.min(FIT_ROWS) {
            if let Some(row) = self.row(db, r) {
                texts.push(row.values.iter().map(|v| value_display(v, null_text)).collect());
            }
        }
        for row in &texts {
            for (w, text) in widths.iter_mut().zip(row) {
                *w = w.max(measure(text) + pad);
            }
        }
        let numbers = (measure(&self.total_rows.max(1).to_string()) + pad).max(32.0);
        (numbers, widths.into_iter().map(|w| w.clamp(MIN_COLUMN_WIDTH, MAX_COLUMN_WIDTH)).collect())
    }

    /// The width that shows the title and the widest loaded value of a
    /// column completely.
    fn fitted_width(&self, ui: &egui::Ui, col: usize, options: &GridOptions) -> f32 {
        let body = egui::TextStyle::Body.resolve(ui.style());
        let pad = ui.spacing().item_spacing.x * 2.0 + 8.0;
        let measure = |text: String, font: FontId| ui.painter().layout_no_wrap(text, font, Color32::WHITE).size().x;
        // The title leaves room for a sort arrow.
        let title = self.columns.get(col).map_or(0.0, |name| measure(name.clone(), body.clone()) + 20.0);
        // The fonts of the column's style and of its conditional formats.
        let fonts: Vec<FontId> = match self.formats.get(col) {
            Some(f) => std::iter::once(&f.style).chain(f.conditions.iter().map(|c| &c.style)).map(|s| cell_font(ui.ctx(), s, &body).0).collect(),
            None => vec![body],
        };
        let flag_base: usize = self.formats.iter().take(col).map(|f| f.conditions.len()).sum();
        let limit = options.symbol_limit.clamp(1, MAX_CELL_CHARS);
        // Adding up the widths of the characters is fast enough for all
        // loaded rows; only the widest line is laid out.
        let mut widest = (0.0, String::new(), 0);
        ui.ctx().fonts_mut(|f| {
            for (chunk, rows) in &self.cache {
                for (i, row) in rows.iter().enumerate() {
                    let Some(value) = row.values.get(col) else { continue };
                    let font = (1..fonts.len()).find(|k| row.flags.get(flag_base + k - 1).copied().unwrap_or(false)).unwrap_or(0);
                    let multi_line = self.row_heights.contains_key(&(chunk * self.chunk_size + i));
                    for line in shown_text(value, &options.null_text, limit, multi_line).lines() {
                        let width: f32 = line.chars().map(|c| f.glyph_width(&fonts[font], c)).sum();
                        if width > widest.0 {
                            widest = (width, line.to_owned(), font);
                        }
                    }
                }
            }
        });
        let (width, text, font) = widest;
        let value = measure(text, fonts[font].clone()).max(width);
        (title.max(value) + pad).clamp(MIN_COLUMN_WIDTH, MAX_FITTED_WIDTH)
    }

    /// Paste the clipboard at the selection, as chosen in the context menu.
    /// The windowing layer reads the clipboard and sends its text as a
    /// paste event in a later frame (see `take_requested_paste`).
    pub(super) fn request_paste(&mut self, ctx: &egui::Context) {
        self.paste_requested = Some(ctx.cumulative_frame_nr());
        ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
    }

    /// Turn the clipboard text requested by the context menu's Paste into a
    /// paste event.
    fn take_requested_paste(&mut self, ui: &egui::Ui, events: &mut Vec<GridEvent>) {
        let Some(frame) = self.paste_requested else { return };
        if ui.ctx().cumulative_frame_nr() > frame + PASTE_REQUEST_FRAMES {
            self.paste_requested = None;
            return;
        }
        let text = ui.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Paste(text) => Some(text.clone()),
                _ => None,
            })
        });
        if let Some(text) = text {
            self.paste_requested = None;
            self.has_focus = true;
            if self.is_editable() {
                events.push(GridEvent::Paste(text));
            }
        } else {
            ui.ctx().request_repaint();
        }
    }

    fn handle_keys(&mut self, ui: &egui::Ui, db: &Database, events: &mut Vec<GridEvent>) {
        let pasted_from_menu = events.iter().any(|e| matches!(e, GridEvent::Paste(_)));
        if !self.has_focus || self.editing.is_some() || ui.ctx().memory(|m| m.focused().is_some()) {
            return;
        }
        let Some((mut r, mut c)) = self.cursor else { return };
        let (shift, ctrl) = ui.input(|i| (i.modifiers.shift, i.modifiers.command));
        let page = (self.visible_rows.1.saturating_sub(self.visible_rows.0)).max(1);
        let last_row = self.total_rows.saturating_sub(1);
        let last_col = self.columns.len().saturating_sub(1);
        let mut moved = false;
        ui.input(|i| {
            for key in [Key::ArrowUp, Key::ArrowDown, Key::ArrowLeft, Key::ArrowRight, Key::PageUp, Key::PageDown, Key::Home, Key::End] {
                if i.key_pressed(key) {
                    moved = true;
                    match key {
                        Key::ArrowUp => r = r.saturating_sub(1),
                        Key::ArrowDown => r = (r + 1).min(last_row),
                        Key::ArrowLeft => c = self.step_column(c, false),
                        Key::ArrowRight => c = self.step_column(c, true),
                        Key::PageUp => r = r.saturating_sub(page),
                        Key::PageDown => r = (r + page).min(last_row),
                        Key::Home if ctrl => r = 0,
                        Key::Home => c = self.visible_columns().first().copied().unwrap_or(0),
                        Key::End if ctrl => r = last_row,
                        Key::End => c = self.visible_columns().last().copied().unwrap_or(last_col),
                        _ => {}
                    }
                }
            }
        });
        // Tab and Shift+Tab move through the cells row by row; Tab in the
        // last cell of the last row inserts a new record.
        let tab = ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::SHIFT, Key::Tab) {
                Some(false)
            } else if i.consume_key(egui::Modifiers::NONE, Key::Tab) {
                Some(true)
            } else {
                None
            }
        });
        if let Some(forward) = tab {
            let vis = self.visible_columns();
            let pos = vis.iter().position(|&v| v == c).unwrap_or(0);
            if forward {
                if pos + 1 < vis.len() {
                    c = vis[pos + 1];
                } else if r < last_row {
                    r += 1;
                    c = vis.first().copied().unwrap_or(0);
                } else if self.is_editable() && self.selection().is_some_and(|(rows, cols)| rows.start() == rows.end() && cols.start() == cols.end()) {
                    events.push(GridEvent::AppendRecord);
                }
            } else if pos > 0 {
                c = vis[pos - 1];
            } else if r > 0 {
                r -= 1;
                c = vis.last().copied().unwrap_or(0);
            }
            moved = true;
        }
        // Ctrl+Space selects the column, Shift+Space the row.
        let (select_column, select_row) = ui.input_mut(|i| (i.consume_key(egui::Modifiers::COMMAND, Key::Space), i.consume_key(egui::Modifiers::SHIFT, Key::Space)));
        if select_column || select_row {
            if select_column {
                self.anchor = Some((0, c));
                self.cursor = Some((last_row, c));
                self.whole_rows = false;
            } else {
                let vis = self.visible_columns();
                self.anchor = Some((r, vis.first().copied().unwrap_or(0)));
                self.cursor = Some((r, vis.last().copied().unwrap_or(0)));
                self.whole_rows = true;
            }
            // The space must not start editing.
            ui.ctx().input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(t) if t == " ")));
            events.push(GridEvent::SelectionChanged);
            return;
        }
        let (del, backspace) = ui.input_mut(|i| {
            let del = if i.consume_key(egui::Modifiers::ALT, Key::Delete) {
                Some(true)
            } else if i.consume_key(egui::Modifiers::NONE, Key::Delete) {
                Some(false)
            } else {
                None
            };
            (del, i.consume_key(egui::Modifiers::NONE, Key::Backspace))
        });
        if self.is_editable() {
            match (del, backspace) {
                (Some(true), _) => events.push(GridEvent::SetNull),
                (Some(false), _) if self.whole_rows => events.push(GridEvent::DeleteRows),
                (Some(false), _) | (None, true) => events.push(GridEvent::SetEmpty),
                _ => {}
            }
        } else if del.is_some() || backspace {
            self.edit_refused = true;
        }
        let (copy_headers, copy_sql, cut, upper, duplicate) = ui.input_mut(|i| {
            let ctrl_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
            let ctrl_alt = egui::Modifiers::COMMAND | egui::Modifiers::ALT;
            // Patterns with more modifiers first: Ctrl+' also matches Ctrl+Shift+'.
            let duplicate = i.consume_key(ctrl_shift, Key::Quote);
            (
                i.consume_key(ctrl_shift, Key::C),
                i.consume_key(ctrl_alt, Key::C),
                i.events.iter().any(|e| matches!(e, egui::Event::Cut)),
                !duplicate && i.consume_key(egui::Modifiers::COMMAND, Key::Quote),
                duplicate,
            )
        });
        if copy_headers {
            let text = self.copy_selection(db, true);
            ui.ctx().copy_text(text);
        }
        if copy_sql {
            let text = self.copy_as_sql(db);
            ui.ctx().copy_text(text);
        }
        if cut && self.is_editable() {
            let text = self.copy_selection(db, false);
            ui.ctx().copy_text(text);
            events.push(GridEvent::Cut);
        }
        if (cut || duplicate) && !self.is_editable() {
            self.edit_refused = true;
        }
        if duplicate && self.is_editable() {
            events.push(GridEvent::DuplicateRow);
        } else if upper && r > 0 {
            // Copy the value of the cell above (spreadsheets: Ctrl+').
            match self.value_at(db, r - 1, c) {
                Some(Value::Blob(b)) if self.is_editable() => events.push(GridEvent::CommitEdit { row: r, col: c, value: Value::Blob(b) }),
                Some(v) => {
                    let text = if v == Value::Null { String::new() } else { value_to_text(&v) };
                    self.start_edit(db, r, c, Some(text));
                    return;
                }
                None => {}
            }
        }
        if moved {
            self.cursor = Some((r, c));
            if !shift || tab.is_some() {
                self.anchor = Some((r, c));
                self.whole_rows = false;
            }
            self.scroll_to = Some(r);
            events.push(GridEvent::SelectionChanged);
        }
        let (edit, copy, paste) = ui.input(|i| {
            (
                i.key_pressed(Key::F2) || i.key_pressed(Key::Enter),
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(text) => Some(text.clone()),
                    _ => None,
                }),
            )
        });
        if let Some(text) = paste.filter(|_| !pasted_from_menu) {
            if self.is_editable() {
                events.push(GridEvent::Paste(text));
            } else {
                self.edit_refused = true;
            }
        }
        // Typing into a selected cell starts editing it, like a spreadsheet.
        let typed: String = if ctrl {
            String::new()
        } else {
            ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::Text(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect()
            })
        };
        if edit {
            self.start_edit(db, r, c, None);
        } else if !typed.is_empty() {
            self.start_edit(db, r, c, Some(typed));
        }
        if copy {
            let text = self.copy_selection(db, false);
            ui.ctx().copy_text(text);
        }
    }

    /// The height of the rows, which may be taller than `row_step`.
    fn height_of(&self, rows: std::ops::Range<usize>, row_step: f32) -> f64 {
        let base = f64::from(self.base_height);
        let taller: f64 = self.row_heights.iter().filter(|(r, _)| rows.contains(r)).map(|(_, &h)| f64::from(h) - base).sum();
        rows.len() as f64 * f64::from(row_step) + taller
    }

    /// Lay out the rows around `top` and scroll so that `above` points are
    /// hidden above its upper edge.
    fn set_window(&mut self, top: usize, above: f64, row_step: f32) {
        // An even number, so that the stripes stay on the same rows.
        let last = (self.total_rows.saturating_sub(WINDOW_ROWS) + 1) & !1;
        self.window = (top.saturating_sub(WINDOW_ROWS / 2) & !1).min(last);
        // Not beyond the last row: the scroll area would spring back, and
        // frozen columns would follow it.
        let end = (self.window + WINDOW_ROWS).min(self.total_rows);
        let most = self.height_of(self.window..end, row_step) - f64::from(self.view_height);
        self.v_offset = (self.height_of(self.window..top, row_step) + above).min(most).max(0.0) as f32;
        self.sync_main = true;
    }

    /// The row at the upper edge of the view and how many points of it are
    /// hidden.
    fn top_row(&self, row_step: f32) -> (usize, f64) {
        let step = f64::from(row_step);
        let (mut row, mut above) = (self.window, f64::from(self.v_offset));
        let mut taller: Vec<usize> = self.row_heights.keys().copied().filter(|r| *r >= self.window).collect();
        taller.sort_unstable();
        for r in taller {
            let between = (r - row) as f64 * step;
            if above < between {
                break;
            }
            above -= between;
            row = r;
            let height = self.height_of(r..r + 1, row_step);
            if above < height {
                return (row, above);
            }
            above -= height;
            row += 1;
        }
        let rows = (above / step).floor();
        ((row + rows as usize).min(self.total_rows.saturating_sub(1)), above - rows * step)
    }

    /// Large tables: scroll the row `scroll_to` into view, and move the part
    /// that is laid out when the view comes near its ends.
    fn move_window(&mut self, scroll_to: Option<usize>, row_step: f32, view_height: f32) {
        let rows = self.window..(self.window + WINDOW_ROWS).min(self.total_rows);
        if let Some(r) = scroll_to.map(|r| r.min(self.total_rows - 1)) {
            if !rows.contains(&r) {
                // Far away: show it in the middle.
                self.set_window(r, f64::from(row_step - view_height) / 2.0, row_step);
                return;
            }
            let top = self.height_of(self.window..r, row_step);
            let bottom = top + self.height_of(r..r + 1, row_step) - f64::from(view_height);
            let offset = f64::from(self.v_offset).max(bottom).min(top);
            if (offset - f64::from(self.v_offset)).abs() > 0.01 {
                self.v_offset = offset as f32;
                self.sync_main = true;
            }
            return;
        }
        let (top, above) = self.top_row(row_step);
        let near_start = rows.start > 0 && top < rows.start + WINDOW_MARGIN;
        let near_end = rows.end < self.total_rows && top + WINDOW_MARGIN > rows.end;
        if near_start || near_end || rows.start >= self.total_rows {
            self.set_window(top.min(self.total_rows - 1), above, row_step);
        }
    }

    /// The scroll bar of a large table, for all its rows.
    fn scroll_bar(&mut self, ui: &mut egui::Ui, track: egui::Rect, row_step: f32) {
        if track.height() < 1.0 {
            return;
        }
        let page = f64::from(track.height() / row_step);
        let last_top = (self.total_rows as f64 - page).max(1.0);
        let (row, above) = self.top_row(row_step);
        let at_end = row as f64 + above / f64::from(row_step);
        let handle_height = (track.height() * (page / self.total_rows as f64) as f32).max(24.0).min(track.height());
        let room = track.height() - handle_height;
        let place = |part: f64| egui::Rect::from_min_size(egui::pos2(track.left() + 2.0, track.top() + room * part as f32), egui::vec2(track.width() - 4.0, handle_height));
        let mut handle = place((at_end / last_top).clamp(0.0, 1.0));
        let id = ui.scope_id().with(("grid_scroll_bar", self.salt));
        let resp = ui.interact(track, id, Sense::click_and_drag());
        if let Some(pointer) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on()) {
            // Where the handle was grabbed; a press beside it centres it there.
            let grabbed = if ui.input(|i| i.pointer.any_pressed()) {
                let grab = if handle.y_range().contains(pointer.y) { pointer.y - handle.top() } else { handle_height / 2.0 };
                ui.data_mut(|d| d.insert_temp(id, grab));
                grab
            } else {
                ui.data(|d| d.get_temp(id)).unwrap_or(handle_height / 2.0)
            };
            let part = f64::from(((pointer.y - grabbed - track.top()) / room.max(1.0)).clamp(0.0, 1.0));
            // Holding the handle still keeps the rows where they are.
            if (place(part).top() - handle.top()).abs() > 0.01 {
                handle = place(part);
                let target = part * last_top;
                self.set_window(target as usize, target.fract() * f64::from(row_step), row_step);
                ui.ctx().request_repaint();
            }
        }
        let visuals = ui.visuals();
        ui.painter().rect_filled(track, 0.0, visuals.extreme_bg_color);
        ui.painter().rect_filled(handle, 4.0, ui.style().interact(&resp).fg_stroke.color.gamma_multiply(0.5));
    }

    /// Draw the grid. `db` is only read; changes are reported as events.
    pub fn show(&mut self, ui: &mut egui::Ui, db: &Database, options: &GridOptions) -> Vec<GridEvent> {
        let mut events = Vec::new();
        let null_text = options.null_text.as_str();
        super::theme::set_font_size(ui, options.font_size);
        super::theme::set_font_family(ui, &options.font_family);
        // A filter typed a moment ago is applied once the delay is over.
        if let Some(due) = self.filter_due {
            let now = std::time::Instant::now();
            if now >= due {
                self.filter_due = None;
                events.push(GridEvent::QueryChanged);
            } else {
                ui.ctx().request_repaint_after(due - now);
            }
        }
        if let Some(err) = &self.error {
            ui.colored_label(Color32::from_rgb(0xd0, 0x30, 0x30), trf!("Error: {err}", err));
        }
        self.poll_count(ui.ctx(), db);
        // Moving to the end or selecting everything needs all rows.
        if self.row_count != RowCount::Complete && self.has_focus && ui.input(|i| i.modifiers.command && (i.key_pressed(egui::Key::End) || i.key_pressed(egui::Key::A))) {
            self.complete_count(db);
        }
        self.take_requested_paste(ui, &mut events);
        self.handle_keys(ui, db, &mut events);

        let dark = ui.visuals().dark_mode;
        let colors = options.colors;
        let null_color = rgb(colors.null_fg).unwrap_or(theme::null_color(dark));
        let null_bg = rgb(colors.null_bg).unwrap_or(theme::null_bg(dark));
        let sel_bg = ui.visuals().selection.bg_fill;
        let sel_fg = ui.visuals().selection.stroke.color;
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
        let header_height = if self.show_filters { row_height * 2.0 + 6.0 } else { row_height + 2.0 };
        let editable = self.is_editable();
        let selection = self.selection();
        if selection != self.picked_with {
            self.picked.clear();
        }
        let picked = self.picked.clone();
        let vis = self.visible_columns();
        let any_hidden = vis.len() < self.columns.len();
        let available_height = ui.available_height();

        let scroll_to = self.scroll_to.take();
        let scroll_to_col = self.scroll_to_col.take();
        let is_view = self.is_view && !db.is_read_only();
        let total = self.total_rows;
        let sort = self.query.sort.clone();
        let table_source = self.query.table_name().is_some();
        let show_rowid = self.show_rowid && self.has_rowid();
        let can_show_rowid = self.has_rowid();
        let foreign_keys = self.foreign_keys.clone();

        if self.fitted_widths.as_ref().is_none_or(|(_, w)| w.len() != self.columns.len()) {
            let (numbers, mut widths) = self.fit_widths(ui, db, null_text);
            // Remembered widths win over fitted ones.
            for (w, saved) in widths.iter_mut().zip(&self.saved_widths) {
                if *saved > 0.0 {
                    *w = saved.clamp(MIN_COLUMN_WIDTH / 2.0, MAX_FITTED_WIDTH);
                }
            }
            self.fitted_widths = Some((numbers, widths));
        }
        self.column_widths.resize(self.columns.len(), 0.0);
        // More digits than expected, because the rows were still counted.
        let digits = total.max(1).to_string();
        let fit_numbers = digits.len() > self.number_digits;
        if fit_numbers {
            self.number_digits = digits.len();
            let font = egui::TextStyle::Body.resolve(ui.style());
            let width = ui.painter().layout_no_wrap(digits, font, Color32::WHITE).size().x + ui.spacing().item_spacing.x * 2.0 + 8.0;
            if let Some((numbers, _)) = &mut self.fitted_widths {
                *numbers = width.max(32.0);
            }
            ui.ctx().request_repaint();
        }
        let (number_width, widths) = self.fitted_widths.clone().unwrap_or_default();

        // Where each column's conditional format flags start in a row.
        let mut flag_base = Vec::with_capacity(self.formats.len());
        let mut n = 0;
        for f in &self.formats {
            flag_base.push(n);
            n += f.conditions.len();
        }
        let frozen = self.frozen.min(vis.len());
        let row_step = row_height + ui.spacing().item_spacing.y;
        self.base_height = row_height;
        let windowed = total > WINDOW_ROWS;
        let scroll_to = if windowed {
            let height = if self.view_height > 0.0 { self.view_height } else { available_height - header_height };
            self.move_window(scroll_to, row_step, height);
            None
        } else {
            if self.window > 0 {
                // There are fewer rows than before.
                self.window = 0;
                self.v_offset = 0.0;
                self.sync_main = true;
            }
            scroll_to
        };
        let window = self.window;
        let main_offset = if self.sync_main && scroll_to.is_none() { Some(self.v_offset) } else { None };
        let frozen_offset = self.v_offset;
        if self.images.len() > MAX_CACHED_IMAGES {
            self.images.clear();
        }
        let known_total = self.known_total();
        let DataGrid { cache, known_rows, query, columns, chunk_size, editing, error, salt, formats, images, row_heights, .. } = self;
        let mut d = DrawCtx {
            db,
            cache,
            known_rows,
            known_total,
            query,
            columns,
            chunk_size: *chunk_size,
            editing,
            error,
            salt: *salt,
            formats,
            flag_base,
            null_text,
            selection: selection.clone(),
            picked: &picked,
            sort: &sort,
            vis: &vis,
            any_hidden,
            can_show_rowid,
            show_rowid,
            table_source,
            has_filters: self.show_filters,
            editable,
            foreign_keys: &foreign_keys,
            row_height,
            header_height,
            colors: (null_color, null_bg, sel_bg, sel_fg),
            cell_colors: colors,
            symbol_limit: options.symbol_limit.clamp(1, MAX_CELL_CHARS),
            word_wrap: options.word_wrap,
            images: options.show_images.then_some(images),
            frozen,
            window,
            window_rows: if windowed { WINDOW_ROWS.min(total - window) } else { total },
            windowed,
            view_height: 0.0,
            scroll_to_col,
            is_view,
            row_heights,
            adjust_rows: self.adjust_rows,
            out: Interactions::default(),
        };
        let fit_column = self.fit_column.take();
        if fit_column.is_some() {
            // The new width is drawn one frame later.
            ui.ctx().request_repaint();
        }
        let layout = TableLayout { fit_column, fit_numbers, number_width, widths: &widths, max_height: available_height - header_height, scroll_to };
        // As tall as the other part, which may have a scroll bar below its
        // rows: otherwise they cannot both be scrolled to the last row.
        let frozen_height = if self.view_height > 0.0 { layout.max_height.min(self.view_height) } else { layout.max_height };
        let frozen_layout = TableLayout { max_height: frozen_height, ..layout };
        let (frozen_cols, rest) = vis.split_at(frozen);
        let mut frozen_out = None;
        // A part of the rows: room for the scroll bar of all rows.
        let area = ui.available_rect_before_wrap();
        let mut table_ui;
        let table = if windowed {
            let rect = area.with_max_x(area.right() - SCROLL_BAR_WIDTH);
            table_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            &mut table_ui
        } else {
            &mut *ui
        };
        let main_out = if frozen_cols.is_empty() {
            egui::ScrollArea::horizontal()
                .id_salt(("grid_h", d.salt))
                .auto_shrink(false)
                .show(table, |ui| d.table(ui, "grid", &vis, true, &layout, main_offset, false))
                .inner
        } else {
            // Frozen columns: a table of their own on the left that follows
            // the vertical scrolling of the main table.
            // Each part is laid out top to bottom (header above rows).
            table.horizontal_top(|ui| {
                frozen_out = Some(ui.vertical(|ui| d.table(ui, "grid_frozen", frozen_cols, true, &frozen_layout, Some(frozen_offset), true)).inner);
                ui.vertical(|ui| {
                    egui::ScrollArea::horizontal()
                        .id_salt(("grid_h", d.salt))
                        .auto_shrink(false)
                        .show(ui, |ui| d.table(ui, "grid", rest, false, &layout, main_offset, false))
                        .inner
                })
                .inner
            })
            .inner
        };
        let view_height = d.view_height;
        // Keep both parts at the same vertical position: whichever part the
        // user scrolled leads.
        match frozen_out {
            Some(f) if (f - frozen_offset).abs() > 0.5 && scroll_to.is_none() => {
                self.v_offset = f;
                self.sync_main = true;
                ui.ctx().request_repaint();
            }
            Some(_) => {
                if (main_out - frozen_offset).abs() > 0.5 {
                    ui.ctx().request_repaint();
                }
                self.v_offset = main_out;
                self.sync_main = false;
            }
            None => {
                self.v_offset = main_out;
                self.sync_main = false;
            }
        }
        let Interactions {
            clicked_cell,
            double_clicked,
            row_header_clicked,
            sort_clicked,
            pick_column,
            hide_columns,
            select_column,
            widths,
            fit_column,
            toggle_adjust_rows,
            show_all_columns,
            filters_changed,
            context_action,
            copy_request,
            copy_sql_request,
            paste_request,
            cut_request,
            set_filter,
            edit_commit,
            edit_cancel,
            visible,
            toggle_rowid,
            jump,
            freeze,
            encoding,
        } = d.out;
        let mut any_cell_clicked = false;
        if let Some(n) = freeze {
            self.frozen = n;
        }
        if let Some((enc, all)) = encoding {
            self.query.encoding = enc;
            events.push(GridEvent::QueryChanged);
            if all {
                events.push(GridEvent::SetDefaultEncoding(enc));
            }
        }

        if visible.0 != usize::MAX {
            self.visible_rows = visible;
        } else {
            self.visible_rows = (0, 0);
        }
        self.view_height = view_height;
        if windowed {
            ui.advance_cursor_after_rect(area);
            let top = area.top() + header_height;
            let track = egui::Rect::from_min_max(egui::pos2(area.right() - SCROLL_BAR_WIDTH, top), egui::pos2(area.right(), (top + view_height).min(area.bottom())));
            self.scroll_bar(ui, track, row_step);
        }

        // Apply interactions collected while drawing.
        if sort_clicked.is_some() || filters_changed {
            // Rows move: the adjusted heights no longer fit.
            self.row_heights.clear();
            self.measured_rows.clear();
        }
        if let Some((i, add)) = sort_clicked {
            toggle_sort(&mut self.query.sort, i, add);
            events.push(GridEvent::QueryChanged);
        }
        if let Some(c) = pick_column {
            self.toggle_picked(c);
        }
        if !hide_columns.is_empty() {
            self.picked.clear();
        }
        for &i in &hide_columns {
            if let Some(h) = self.hidden.get_mut(i) {
                *h = true;
            }
        }
        // Move the cursor off hidden columns.
        if let Some((r, c)) = self.cursor.filter(|&(_, c)| hide_columns.contains(&c)) {
            let next = self.visible_columns().into_iter().min_by_key(|v| v.abs_diff(c)).unwrap_or(0);
            self.cursor = Some((r, next));
            self.anchor = self.cursor;
        }
        for (c, w) in widths {
            if let Some(slot) = self.column_widths.get_mut(c) {
                *slot = w;
            }
        }
        if let Some(c) = fit_column {
            self.fit_column = Some((c, self.fitted_width(ui, c, options)));
            ui.ctx().request_repaint();
        }
        if toggle_adjust_rows {
            self.adjust_rows = !self.adjust_rows;
            self.row_heights.clear();
            self.measured_rows.clear();
        }
        if self.adjust_rows {
            self.adjust_visible_rows(ui, db, options, row_height);
        }
        if let Some(c) = select_column {
            self.select_column(c);
            events.push(GridEvent::SelectionChanged);
        }
        if show_all_columns {
            self.hidden.iter_mut().for_each(|h| *h = false);
        }
        if toggle_rowid {
            self.show_rowid = !self.show_rowid;
        }
        if let Some((row, col)) = jump {
            events.push(GridEvent::JumpToForeignKey { row, col });
        }
        if filters_changed {
            if options.filter_delay_ms == 0 {
                events.push(GridEvent::QueryChanged);
            } else {
                self.filter_due = Some(std::time::Instant::now() + std::time::Duration::from_millis(options.filter_delay_ms));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(options.filter_delay_ms));
            }
        }
        if let Some((r, c, shift)) = clicked_cell {
            any_cell_clicked = true;
            self.whole_rows = false;
            self.cursor = Some((r, c));
            if !shift || self.anchor.is_none() {
                self.anchor = Some((r, c));
            }
            events.push(GridEvent::SelectionChanged);
        }
        if let Some((r, shift)) = row_header_clicked {
            any_cell_clicked = true;
            self.whole_rows = true;
            let first = vis.first().copied().unwrap_or(0);
            let last = vis.last().copied().unwrap_or(0);
            if shift && self.anchor.is_some() {
                let (ar, _) = self.anchor.unwrap_or((r, 0));
                self.anchor = Some((ar, first));
            } else {
                self.anchor = Some((r, first));
            }
            self.cursor = Some((r, last));
            events.push(GridEvent::SelectionChanged);
        }
        if let Some((r, c)) = double_clicked {
            self.start_edit(db, r, c, None);
        }
        if edit_cancel {
            self.editing = None;
        } else if let Some((r, c, text)) = edit_commit {
            self.editing = None;
            let original = self.value_at(db, r, c).unwrap_or(Value::Null);
            let unchanged = match &original {
                Value::Null => text.is_empty(),
                v => value_to_text(v) == text,
            };
            if !unchanged {
                // A BLOB that held text stays a BLOB.
                let value = if matches!(original, Value::Blob(_)) { Value::Blob(text.into_bytes()) } else { Value::Text(text) };
                events.push(GridEvent::CommitEdit { row: r, col: c, value });
            }
        }
        if let Some(with_headers) = copy_request {
            let text = self.copy_selection(db, with_headers);
            ui.ctx().copy_text(text);
        }
        if copy_sql_request {
            let text = self.copy_as_sql(db);
            ui.ctx().copy_text(text);
        }
        if paste_request {
            self.request_paste(ui.ctx());
        }
        if cut_request {
            let text = self.copy_selection(db, false);
            ui.ctx().copy_text(text);
            events.push(GridEvent::Cut);
        }
        if let Some((c, filter)) = set_filter && let Some(f) = self.query.filters.get_mut(c) {
            *f = filter;
            events.push(GridEvent::QueryChanged);
        }
        if let Some(action) = context_action {
            events.push(action);
        }

        if std::mem::take(&mut self.edit_refused) {
            events.push(GridEvent::EditRefused);
        }

        // Track keyboard focus: a click on a cell focuses the grid, a click
        // anywhere else removes the focus.
        if any_cell_clicked {
            self.has_focus = true;
            ui.ctx().memory_mut(|m| m.stop_text_input());
        } else if ui.input(|i| i.pointer.any_pressed()) {
            self.has_focus = false;
        }
        events
    }
}

fn ui_shift(resp: &egui::Response) -> bool {
    resp.ctx.input(|i| i.modifiers.shift)
}

fn ui_ctrl(resp: &egui::Response) -> bool {
    resp.ctx.input(|i| i.modifiers.command)
}

/// Update the sort order after a click on column `col`: a plain
/// click sorts by that column only (ascending, then descending, then
/// unsorted); with `add` (Ctrl+click) the column is added to the sort order
/// or its direction is toggled, and a descending column is removed.
pub fn toggle_sort(sort: &mut Vec<(usize, SortOrder)>, col: usize, add: bool) {
    let pos = sort.iter().position(|(c, _)| *c == col);
    if add {
        match pos {
            Some(p) if sort[p].1 == SortOrder::Ascending => sort[p].1 = SortOrder::Descending,
            Some(p) => {
                sort.remove(p);
            }
            None => sort.push((col, SortOrder::Ascending)),
        }
    } else {
        *sort = match (pos, sort.len()) {
            (Some(p), 1) if sort[p].1 == SortOrder::Ascending => vec![(col, SortOrder::Descending)],
            (Some(_), 1) => Vec::new(),
            _ => vec![(col, SortOrder::Ascending)],
        };
    }
}

/// What the user did while the grid was drawn; applied afterwards.
#[derive(Default)]
struct Interactions {
    /// (row, column, Shift held)
    clicked_cell: Option<(usize, usize, bool)>,
    double_clicked: Option<(usize, usize)>,
    row_header_clicked: Option<(usize, bool)>,
    /// (column, add to the existing sort order)
    sort_clicked: Option<(usize, bool)>,
    /// Shift+click on a column name.
    pick_column: Option<usize>,
    hide_columns: Vec<usize>,
    select_column: Option<usize>,
    /// (column, drawn width) of the header cells.
    widths: Vec<(usize, f32)>,
    /// The column whose right border was double-clicked.
    fit_column: Option<usize>,
    /// Adjust rows to contents: the rows; reset all heights with `None`.
    toggle_adjust_rows: bool,
    show_all_columns: bool,
    filters_changed: bool,
    context_action: Option<GridEvent>,
    copy_request: Option<bool>,
    copy_sql_request: bool,
    paste_request: bool,
    cut_request: bool,
    /// Use as Filter: (column, filter).
    set_filter: Option<(usize, String)>,
    edit_commit: Option<(usize, usize, String)>,
    edit_cancel: bool,
    /// First and last row drawn.
    visible: (usize, usize),
    toggle_rowid: bool,
    jump: Option<(usize, usize)>,
    /// New number of frozen columns.
    freeze: Option<usize>,
    /// Set Encoding: the new encoding and whether it is for all tables.
    encoding: Option<(Option<TextEncoding>, bool)>,
}

/// Column widths and height shared by the parts of the grid.
struct TableLayout<'a> {
    number_width: f32,
    widths: &'a [f32],
    max_height: f32,
    scroll_to: Option<usize>,
    /// The column of the row numbers gets its width now.
    fit_numbers: bool,
    /// A column that gets this width now.
    fit_column: Option<(usize, f32)>,
}

/// Everything needed to draw (a part of) the grid in one frame.
struct DrawCtx<'a> {
    db: &'a Database,
    cache: &'a mut HashMap<usize, Vec<DataRow>>,
    known_rows: &'a mut BTreeMap<usize, i64>,
    known_total: Option<usize>,
    query: &'a mut DataQuery,
    columns: &'a [String],
    chunk_size: usize,
    editing: &'a mut Option<CellEdit>,
    error: &'a mut Option<String>,
    salt: u64,
    formats: &'a [ColumnFormat],
    flag_base: Vec<usize>,
    null_text: &'a str,
    selection: Option<(std::ops::RangeInclusive<usize>, std::ops::RangeInclusive<usize>)>,
    /// Columns picked by Shift+click on their names.
    picked: &'a BTreeSet<usize>,
    sort: &'a [(usize, SortOrder)],
    vis: &'a [usize],
    any_hidden: bool,
    can_show_rowid: bool,
    show_rowid: bool,
    table_source: bool,
    /// Whether the grid has a filter row (the filter items of the context
    /// menu are hidden otherwise).
    has_filters: bool,
    editable: bool,
    foreign_keys: &'a [bool],
    row_height: f32,
    header_height: f32,
    /// null text, null background, selection background, selection text
    colors: (Color32, Color32, Color32, Color32),
    frozen: usize,
    /// The first row that is laid out and the number of them.
    window: usize,
    window_rows: usize,
    /// The rows laid out are only a part: the grid has its own scroll bar.
    windowed: bool,
    /// The height of the rows on screen.
    view_height: f32,
    scroll_to_col: Option<usize>,
    is_view: bool,
    row_heights: &'a HashMap<usize, f32>,
    adjust_rows: bool,
    /// Colours of the preferences for regular, formatted and binary cells.
    cell_colors: crate::config::CellColors,
    symbol_limit: usize,
    word_wrap: bool,
    /// The image cache when images are shown in cells.
    images: Option<&'a mut HashMap<(usize, usize), Option<egui::TextureHandle>>>,
    out: Interactions,
}

impl DrawCtx<'_> {
    /// Draw a table with the columns `cols` (and the row numbers and rowid
    /// if `numbers`). Returns its vertical scroll offset. `offset` forces
    /// the scroll position; `hide_bar` hides the vertical scroll bar.
    #[allow(clippy::too_many_arguments)]
    fn table(&mut self, ui: &mut egui::Ui, id: &str, cols: &[usize], numbers: bool, layout: &TableLayout, offset: Option<f32>, hide_bar: bool) -> f32 {
        if self.out.visible == (0, 0) && self.out.clicked_cell.is_none() {
            self.out.visible = (usize::MAX, 0);
        }
        // The borders between the columns are widgets of the table. (Its own
        // handling of double-clicks looks for them under another id, and
        // would only fit the rows on screen.)
        let borders = ui.scope_id().with(egui::IdSalt::new((id, self.salt))).with("resize_column");
        let first = if numbers { 1 + usize::from(self.show_rowid) } else { 0 };
        for (k, &i) in cols.iter().enumerate() {
            if ui.ctx().read_response(borders.with(first + k)).is_some_and(|r| r.double_clicked()) {
                self.out.fit_column = Some(i);
            }
        }
        let mut builder = TableBuilder::new(ui)
            .id_salt((id, self.salt))
            .striped(true)
            .resizable(true)
            .sense(Sense::click())
            // The table is only as tall as its rows, so the column lines end
            // at the last row instead of running to the bottom of the view.
            .auto_shrink([hide_bar, true])
            .min_scrolled_height(0.0)
            .max_scroll_height(layout.max_height)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        if hide_bar || self.windowed {
            builder = builder.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        }
        if numbers {
            let column = Column::initial(layout.number_width).clip(true);
            builder = builder.column(if layout.fit_numbers { column.range(layout.number_width..=layout.number_width) } else { column.at_least(32.0) });
            if self.show_rowid {
                builder = builder.column(Column::initial(70.0).at_least(30.0).clip(true).resizable(true));
            }
        }
        for &i in cols {
            let width = layout.widths.get(i).copied().unwrap_or(120.0);
            let column = Column::initial(width).clip(true).resizable(true);
            builder = builder.column(match layout.fit_column {
                Some((c, w)) if c == i => column.range(w..=w),
                _ => column.at_least(30.0),
            });
        }
        if let Some(r) = layout.scroll_to {
            builder = builder.scroll_to_row(r, None);
        } else if let Some(y) = offset {
            builder = builder.vertical_scroll_offset(y);
        }
        let (first, total) = (self.window, self.window_rows);
        let out = builder
            .header(self.header_height, |mut header| {
                if numbers {
                    header.col(|ui| {
                        ui.vertical(|ui| {
                            ui.add_space(2.0);
                            ui.label("");
                        });
                    });
                    if self.show_rowid {
                        header.col(|ui| {
                            ui.label(RichText::new("rowid").strong().italics()).on_hover_text(tr("The rowid of each record (read-only)"));
                        });
                    }
                }
                for &i in cols {
                    self.header_cell(&mut header, i);
                }
            })
            .body(|body| {
                if self.row_heights.is_empty() {
                    body.rows(self.row_height, total, |mut row| self.body_row(&mut row, cols, numbers));
                } else {
                    let (heights, base) = (self.row_heights, self.row_height);
                    body.heterogeneous_rows((first..first + total).map(|r| heights.get(&r).copied().unwrap_or(base)), |mut row| self.body_row(&mut row, cols, numbers));
                }
            });
        self.view_height = out.inner_rect.height();
        out.state.clamped_offset().y
    }

    fn header_cell(&mut self, header: &mut egui_extras::TableRow<'_, '_>, i: usize) {
        let name = &self.columns[i];
        let sort = self.sort;
        let formatted = self.formats.get(i).is_some_and(|f| f.display.is_some());
        let mut filters_changed = false;
        let (mut use_for_format, mut edit_formats, mut clear_formats) = (None, false, false);
        // Only grids with a filter row (Browse Data) get a filter box; the
        // header of other grids (query results) has room for the title only.
        let filter = if self.has_filters { self.query.filters.get_mut(i) } else { None };
        let picked = self.picked.contains(&i);
        let (title_height, (_, _, sel_bg, sel_fg)) = (self.row_height + 2.0, self.colors);
        let (rect, resp) = header.col(|ui| {
            if picked {
                let mut title = ui.max_rect();
                title.max.y = title.max.y.min(title.top() + title_height);
                ui.painter().rect_filled(title, 0.0, sel_bg);
            }
            ui.vertical(|ui| {
                let arrow = match sort.iter().position(|(c, _)| *c == i) {
                    Some(p) => {
                        let a = if sort[p].1 == SortOrder::Ascending { "⏶" } else { "⏷" };
                        if sort.len() > 1 { format!(" {a}{}", p + 1) } else { format!(" {a}") }
                    }
                    None => String::new(),
                };
                let mut title = RichText::new(format!("{name}{arrow}")).strong();
                if formatted {
                    title = title.italics();
                }
                if picked {
                    title = title.color(sel_fg);
                }
                ui.add(egui::Label::new(title).truncate().selectable(false));
                if let Some(filter) = filter {
                    let (edit, cleared) = clearable_text_edit(ui, filter, tr("Filter"), f32::INFINITY);
                    let edit = edit.on_hover_text(tr(FILTER_HELP));
                    if edit.changed() || cleared {
                        filters_changed = true;
                    }
                    edit.context_menu(|ui| {
                        ui.menu_button(tr("Set Filter Expression"), |ui| {
                            // The value already typed is kept after the operator.
                            let value = filter.trim_start_matches(['=', '<', '>', '!', '/']).trim_end_matches('/').to_owned();
                            for (label, text) in [
                                (tr("Equal to"), format!("={value}")),
                                (tr("Not equal to"), format!("<>{value}")),
                                (tr("Greater than"), format!(">{value}")),
                                (tr("Less than"), format!("<{value}")),
                                (tr("Greater or equal"), format!(">={value}")),
                                (tr("Less or equal"), format!("<={value}")),
                                (tr("In range"), format!("{value}~")),
                                (tr("Regular expression"), format!("/{value}/")),
                                (tr("Containing"), value.clone()),
                                (tr("Not containing"), format!("/^((?!{value}).)*$/")),
                                (tr("Is NULL"), "=NULL".to_owned()),
                                (tr("Is not NULL"), "<>NULL".to_owned()),
                                (tr("Is empty"), "=''".to_owned()),
                                (tr("Is not empty"), "<>''".to_owned()),
                            ] {
                                if ui.button(label).clicked() {
                                    *filter = text;
                                    filters_changed = true;
                                }
                            }
                        });
                        ui.separator();
                        if ui.add_enabled(!filter.trim().is_empty(), egui::Button::new(tr("Base a Conditional Format on This"))).clicked() {
                            use_for_format = Some(filter.trim().to_owned());
                        }
                        if ui.button(tr("Edit Conditional Formats…")).clicked() {
                            edit_formats = true;
                        }
                        if ui.button(tr("Remove All Conditional Formats")).clicked() {
                            clear_formats = true;
                        }
                    });
                }
            });
        });
        self.out.filters_changed |= filters_changed;
        self.out.widths.push((i, rect.width()));
        if let Some(condition) = use_for_format {
            self.out.context_action = Some(GridEvent::AddConditionalFormat(i, condition));
        }
        if edit_formats {
            self.out.context_action = Some(GridEvent::EditConditionalFormats(i));
        }
        if clear_formats {
            self.out.context_action = Some(GridEvent::ClearConditionalFormats(i));
        }
        // The whole title area (above the filter box) sorts.
        let in_title = resp.interact_pointer_pos().is_some_and(|p| p.y < rect.top() + self.row_height + 2.0);
        if resp.clicked() && in_title {
            if ui_shift(&resp) {
                self.out.pick_column = Some(i);
            } else {
                self.out.sort_clicked = Some((i, ui_ctrl(&resp)));
            }
        }
        let mut tip = format!("{name}\n{}", tr("Click to sort by this column, Ctrl+click to add it to the sort order"));
        tip.push_str(&format!("\n{}", tr("Shift+click to select several columns, right-click to hide or show columns")));
        if let Some(d) = self.formats.get(i).and_then(|f| f.display.as_ref()) {
            tip.push_str(&format!("\n{}", trf!("Display format: {format} (cells cannot be edited in the grid)", format = d.label())));
        }
        if self.scroll_to_col == Some(i) {
            resp.scroll_to_me(None);
        }
        let resp = resp.on_hover_text(tip);
        let position = self.vis.iter().position(|&v| v == i).unwrap_or(0);
        resp.context_menu(|ui| {
            if ui.button(tr("Select column")).on_hover_text("Ctrl+Space").clicked() {
                self.out.select_column = Some(i);
            }
            if ui.button(tr("Copy column name")).clicked() {
                ui.ctx().copy_text(self.columns[i].clone());
            }
            ui.separator();
            // With several selected columns, all of them are hidden.
            let selected: Vec<usize> = match &self.selection {
                _ if self.picked.contains(&i) => self.picked.iter().copied().collect(),
                _ if !self.picked.is_empty() => vec![i],
                Some((_, cols)) if cols.contains(&i) && cols.start() != cols.end() => self.vis.iter().copied().filter(|c| cols.contains(c)).collect(),
                _ => vec![i],
            };
            let label = if selected.len() > 1 { tr("Hide Columns") } else { tr("Hide Column") };
            if ui.add_enabled(self.vis.len() > selected.len(), egui::Button::new(label)).clicked() {
                self.out.hide_columns = selected.clone();
            }
            // The columns to keep: the picked or selected ones, else this one.
            let keep = if self.picked.is_empty() { selected } else { self.picked.iter().copied().collect() };
            if self.vis.len() > keep.len() {
                let label = if keep == [i] { tr("Hide All Except This Column") } else { tr("Hide All Except Selected") };
                if ui.button(label).clicked() {
                    self.out.hide_columns = self.vis.iter().copied().filter(|c| !keep.contains(c)).collect();
                }
            }
            if self.any_hidden && ui.button(tr("Show All Columns")).clicked() {
                self.out.show_all_columns = true;
            }
            if self.can_show_rowid {
                let mut on = self.show_rowid;
                if ui.checkbox(&mut on, tr("Show rowid column")).clicked() {
                    self.out.toggle_rowid = true;
                }
            }
            ui.separator();
            if ui.button(tr("Freeze columns")).on_hover_text(tr("Keep the columns up to this one in place when scrolling sideways")).clicked() {
                self.out.freeze = Some(position + 1);
            }
            if self.frozen > 0 && ui.button(tr("Unfreeze columns")).clicked() {
                self.out.freeze = Some(0);
            }
            if let (true, crate::db::DataSource::Table { key_columns, .. }) = (self.is_view, &self.query.source) {
                ui.separator();
                match key_columns {
                    None => {
                        if ui.button(tr("Unlock view editing")).on_hover_text(tr("Edit this view, using this column to identify the rows. The view needs INSTEAD OF triggers.")).clicked() {
                            self.out.context_action = Some(GridEvent::UnlockView(Some(self.columns[i].clone())));
                        }
                    }
                    Some(_) => {
                        if ui.button(tr("Lock view editing")).clicked() {
                            self.out.context_action = Some(GridEvent::UnlockView(None));
                        }
                    }
                }
            }
            if self.table_source {
                ui.separator();
                let current = self.query.encoding.unwrap_or(TextEncoding::Utf8);
                ui.menu_button(tr("Set Encoding"), |ui| {
                    ui.label(RichText::new(tr("Encoding of the text stored in this table")).weak());
                    egui::ScrollArea::vertical().id_salt("set_encoding_list").max_height(360.0).show(ui, |ui| {
                        for enc in TextEncoding::all() {
                            if ui.radio(current == enc, enc.label()).clicked() {
                                let enc = (enc != TextEncoding::Utf8).then_some(enc);
                                self.out.encoding = Some((enc, false));
                            }
                        }
                    });
                    ui.separator();
                    if ui.button(tr("Use for all tables")).on_hover_text(tr("Use this encoding for every table shown from now on")).clicked() {
                        self.out.encoding = Some((self.query.encoding, true));
                    }
                });
                if ui.button(tr("Edit Display Format…")).clicked() {
                    self.out.context_action = Some(GridEvent::EditDisplayFormat(i));
                }
                if ui.button(tr("Edit Conditional Formats…")).clicked() {
                    self.out.context_action = Some(GridEvent::EditConditionalFormats(i));
                }
            }
        });
    }

    fn body_row(&mut self, row: &mut egui_extras::TableRow<'_, '_>, cols: &[usize], numbers: bool) {
        let r = self.window + row.index();
        self.out.visible.0 = self.out.visible.0.min(r);
        self.out.visible.1 = self.out.visible.1.max(r);
        let chunk = r / self.chunk_size;
        if let Some(err) = DataGrid::ensure_chunk(self.cache, self.known_rows, self.known_total, self.db, self.query, self.columns, self.chunk_size, chunk) {
            *self.error = Some(err);
        }
        let data = self.cache.get(&chunk).and_then(|c| c.get(r % self.chunk_size));
        let row_selected = self.selection.as_ref().is_some_and(|(rows, _)| rows.contains(&r));
        let (null_color, null_bg, sel_bg, sel_fg) = self.colors;
        let null_text = self.null_text;
        let cell_colors = self.cell_colors;
        let symbol_limit = self.symbol_limit;
        let multi_line = self.row_heights.contains_key(&r);
        let wrap = multi_line && self.word_wrap;

        if numbers {
            let (_, resp) = row.col(|ui| {
                let text = RichText::new((r + 1).to_string()).weak();
                ui.label(if row_selected { text.strong() } else { text });
            });
            if resp.clicked() {
                self.out.row_header_clicked = Some((r, ui_shift(&resp)));
            }
            if resp.secondary_clicked() && !row_selected {
                self.out.row_header_clicked = Some((r, false));
            }
            let editable = self.editable;
            let mut adjusted = self.adjust_rows;
            let out = &mut self.out;
            resp.context_menu(|ui| {
                if ui.checkbox(&mut adjusted, tr("Fit row heights to contents")).on_hover_text(tr("Make the rows tall enough for values with several lines")).clicked() {
                    out.toggle_adjust_rows = true;
                    ui.close();
                }
                if editable {
                    ui.separator();
                    if ui.button(tr("Duplicate record")).clicked() {
                        out.context_action = Some(GridEvent::DuplicateRow);
                    }
                    if ui.button(tr("Delete Record(s)")).clicked() {
                        out.context_action = Some(GridEvent::DeleteRows);
                    }
                }
            });
            if self.show_rowid {
                row.col(|ui| {
                    let key = data.and_then(|d| d.key.first()).map(|v| value_display(v, null_text)).unwrap_or_default();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(key).weak().italics());
                    });
                });
            }
        }

        for &c in cols {
            let selected = self.selection.as_ref().is_some_and(|(rows, cols)| rows.contains(&r) && cols.contains(&c));
            let is_editing = self.editing.as_ref().is_some_and(|e| e.row == r && e.col == c);
            // The first conditional format that applies, else the column's style.
            let style: Option<&CellStyle> = self.formats.get(c).map(|f| {
                let base = self.flag_base.get(c).copied().unwrap_or(0);
                f.conditions
                    .iter()
                    .enumerate()
                    .find(|(k, _)| data.is_some_and(|d| d.flags.get(base + k).copied().unwrap_or(false)))
                    .map_or(&f.style, |(_, cond)| &cond.style)
            });
            let salt = self.salt;
            let mut commit = None;
            let mut cancel = false;
            let editing = &mut *self.editing;
            let images = &mut self.images;
            let formatted = self.formats.get(c).is_some_and(|f| f.display.is_some());
            let (_, resp) = row.col(|ui| {
                if is_editing {
                    let edit = editing.as_mut().expect("editing state");
                    let edit_id = egui::Id::unique(("cell_edit", salt));
                    let te = ui.add(TextEdit::singleline(&mut edit.text).id(edit_id).desired_width(f32::INFINITY).margin(egui::vec2(2.0, 0.0)));
                    if !edit.focus_requested {
                        te.request_focus();
                        // Put the cursor at the end of the text.
                        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), edit_id).unwrap_or_default();
                        let end = egui::text::CCursor::new(edit.text.chars().count());
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                        state.store(ui.ctx(), edit_id);
                        edit.focus_requested = true;
                    }
                    // Foreign keys: the referenced values that contain the text.
                    let pointer = ui.input(|i| i.pointer.hover_pos());
                    let on_popup = edit.popup.zip(pointer).is_some_and(|(rect, p)| rect.contains(p));
                    if !edit.choices.is_empty() {
                        let needle = edit.text.to_lowercase();
                        let shown: Vec<&String> = edit.choices.iter().filter(|v| v.to_lowercase().contains(&needle)).take(12).collect();
                        let area = egui::Area::new(egui::Id::unique(("fk_choices", salt)))
                            .order(egui::Order::Foreground)
                            .fixed_pos(te.rect.left_bottom())
                            .show(ui.ctx(), |ui| {
                                egui::Frame::popup(ui.style()).show(ui, |ui| {
                                    for v in &shown {
                                        if ui.selectable_label(**v == edit.text, v.as_str()).clicked() {
                                            commit = Some((r, c, (*v).clone()));
                                        }
                                    }
                                    if shown.is_empty() {
                                        ui.label(RichText::new(tr("No matching value")).weak());
                                    }
                                });
                            });
                        edit.popup = Some(area.response.rect);
                    }
                    if commit.is_some() {
                        return;
                    }
                    if ui.input(|i| i.key_pressed(Key::Escape)) {
                        cancel = true;
                    } else if te.lost_focus() && !on_popup {
                        commit = Some((r, c, edit.text.clone()));
                    } else if !te.has_focus() && !on_popup && ui.input(|i| i.pointer.any_pressed()) {
                        // The editor lost the focus to the drop-down, then
                        // the user clicked elsewhere.
                        commit = Some((r, c, edit.text.clone()));
                    }
                    return;
                }
                let rect = ui.max_rect();
                let value = data.and_then(|d| d.values.get(c));
                // The colours of the preferences: NULL, binary, formatted
                // (display format) or regular values.
                let (pref_fg, pref_bg) = match value {
                    Some(Value::Null) => (Some(null_color), Some(null_bg)),
                    Some(v) if crate::sql::is_binary(v) => (rgb(cell_colors.bin_fg).or(Some(null_color)), rgb(cell_colors.bin_bg)),
                    _ if formatted => (rgb(cell_colors.formatted_fg), rgb(cell_colors.formatted_bg)),
                    _ => (rgb(cell_colors.reg_fg), rgb(cell_colors.reg_bg)),
                };
                if selected {
                    ui.painter().rect_filled(rect, 0.0, sel_bg);
                } else if let Some(bg) = style.and_then(|s| s.bg).or(pref_bg) {
                    ui.painter().rect_filled(rect, 0.0, bg);
                }
                let Some(value) = value else {
                    ui.label(RichText::new("…").weak());
                    return;
                };
                if let (Some(images), Value::Blob(bytes)) = (images.as_deref_mut(), value) {
                    let texture = images.entry((r, c)).or_insert_with(|| cell_image(ui.ctx(), bytes));
                    if let Some(texture) = texture {
                        let size = texture.size_vec2();
                        let scale = (rect.height() / size.y).min(rect.width() / size.x).min(1.0);
                        ui.add(egui::Image::new((texture.id(), size * scale)));
                        return;
                    }
                }
                draw_value(ui, value, null_text, style, selected, pref_fg, sel_fg, symbol_limit, multi_line, wrap);
            });
            if cancel {
                self.out.edit_cancel = true;
            }
            if commit.is_some() {
                self.out.edit_commit = commit;
            }
            if resp.clicked() && resp.ctx.input(|i| i.modifiers.command && i.modifiers.shift) {
                // Ctrl+Shift+click follows a foreign key or opens a URL or file.
                if self.foreign_keys.get(c).copied().unwrap_or(false) {
                    self.out.jump = Some((r, c));
                } else if let Some(Value::Text(t)) = data.and_then(|d| d.values.get(c)) {
                    self.out.context_action = Some(GridEvent::OpenValue(t.clone()));
                }
            } else if resp.clicked() {
                self.out.clicked_cell = Some((r, c, ui_shift(&resp)));
            }
            if resp.double_clicked() {
                self.out.double_clicked = Some((r, c));
            }
            if resp.secondary_clicked() && !selected {
                self.out.clicked_cell = Some((r, c, false));
            }
            let editable = self.editable;
            let table_source = self.table_source;
            let has_filters = self.has_filters;
            let is_fk = self.foreign_keys.get(c).copied().unwrap_or(false);
            let out = &mut self.out;
            let filter_value = data.and_then(|d| d.values.get(c)).and_then(filter_text);
            resp.context_menu(|ui| {
                if has_filters {
                    ui.add_enabled_ui(filter_value.is_some(), |ui| {
                        let value = filter_value.clone().unwrap_or_default();
                        if ui.button(tr("Filter by This Exact Value")).clicked() {
                            out.set_filter = Some((c, format!("={value}")));
                        }
                        ui.menu_button(tr("Add to Filter"), |ui| {
                            // Containing: a leading operator character is escaped.
                            let containing = if value.starts_with(['<', '>', '=', '/']) { format!("{}{value}", crate::sql::filter_escape()) } else { value.clone() };
                            let items: [(&str, String); 9] = [
                                (tr("Containing"), containing),
                                (tr("Not containing"), format!("/^((?!{value}).)*$/")),
                                (tr("Not equal to"), format!("<>{value}")),
                                (tr("Greater than"), format!(">{value}")),
                                (tr("Less than"), format!("<{value}")),
                                (tr("Greater or equal"), format!(">={value}")),
                                (tr("Less or equal"), format!("<={value}")),
                                (tr("Between this and…"), format!("{value}~")),
                                (tr("Regular expression"), format!("/{value}/")),
                            ];
                            for (label, filter) in items {
                                if ui.button(label).clicked() {
                                    out.set_filter = Some((c, filter));
                                }
                            }
                        });
                    });
                }
                if table_source && has_filters && ui.button(tr("Edit Conditional Formats…")).clicked() {
                    out.context_action = Some(GridEvent::EditConditionalFormats(c));
                }
                ui.separator();
                // Editing items are shown disabled for read-only data.
                if ui.add_enabled(editable, egui::Button::new(tr("Set to NULL")).shortcut_text("Alt+Del")).clicked() {
                    out.context_action = Some(GridEvent::SetNull);
                }
                ui.separator();
                if ui.add_enabled(editable, egui::Button::new(tr("Cut")).shortcut_text("Ctrl+X")).clicked() {
                    out.cut_request = true;
                }
                if ui.add(egui::Button::new(tr("Copy")).shortcut_text("Ctrl+C")).clicked() {
                    out.copy_request = Some(false);
                }
                if ui.add(egui::Button::new(tr("Copy with Headers")).shortcut_text("Ctrl+Shift+C")).clicked() {
                    out.copy_request = Some(true);
                }
                if table_source && ui.add(egui::Button::new(tr("Copy as SQL")).shortcut_text("Ctrl+Alt+C")).clicked() {
                    out.copy_sql_request = true;
                }
                if ui.add_enabled(editable, egui::Button::new(tr("Paste")).shortcut_text("Ctrl+V")).clicked() {
                    out.paste_request = true;
                }
                ui.separator();
                if ui.add(egui::Button::new(tr("Print…")).shortcut_text("Ctrl+P")).clicked() {
                    out.context_action = Some(GridEvent::Print);
                }
                if is_fk && ui.button(tr("Jump to referenced record")).clicked() {
                    out.jump = Some((r, c));
                }
                if editable {
                    ui.separator();
                    if ui.button(tr("Duplicate record")).on_hover_text("Ctrl+\"").clicked() {
                        out.context_action = Some(GridEvent::DuplicateRow);
                    }
                    if ui.button(tr("Delete Record(s)")).clicked() {
                        out.context_action = Some(GridEvent::DeleteRows);
                    }
                }
            });
        }
    }
}

/// The text of a value for a filter made from a cell (Use as
/// Filter): NULL is `NULL`, an empty text `''`. Binary values cannot be
/// used.
fn filter_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some("NULL".into()),
        Value::Blob(_) => None,
        v => {
            let t = value_to_text(v);
            Some(if t.is_empty() { "''".into() } else { t })
        }
    }
}

/// A small picture of an image stored in a cell, or `None` if the value is
/// not an image.
fn cell_image(ctx: &egui::Context, bytes: &[u8]) -> Option<egui::TextureHandle> {
    crate::cell_format::image_format(bytes)?;
    let (pixels, size) = crate::cell_format::decode_thumbnail(bytes, 64).ok()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
    Some(ctx.load_texture("cell_image", image, egui::TextureOptions::LINEAR))
}

/// The number of lines of a text in a cell; with a column width, long lines
/// wrap at it.
fn text_lines(ctx: &egui::Context, text: &str, font: &egui::FontId, width: Option<f32>) -> usize {
    let text = visible_controls(text);
    match width {
        // The cell has a margin of a few points on each side.
        Some(w) if w > 12.0 => ctx.fonts_mut(|f| f.layout(text, font.clone(), Color32::WHITE, w - 8.0).rows.len()),
        _ => text.lines().count(),
    }
}

/// Line breaks that Unicode knows (CR LF, CR, vertical tab, form feed,
/// NEL, line and paragraph separator) become "\n", which is the only line
/// break egui draws; other control characters are shown as their Unicode
/// control pictures (␀, ␛, …) so they can be seen; tabs stay. Only the
/// display changes, never the value.
fn visible_controls(text: &str) -> String {
    if !text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\n' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            '\t' => out.push('\t'),
            '\u{7F}' => out.push('\u{2421}'),
            c if (c as u32) < 0x20 => out.push(char::from_u32(0x2400 + c as u32).unwrap_or('\u{FFFD}')),
            // Other C1 control characters.
            c if c.is_control() => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

/// A one-line text box with a small ✖ at its right end while it holds
/// text: clicking it empties the box and puts the cursor in it, so the
/// next filter can be typed at once. Returns the text box's response and
/// whether the ✖ was clicked.
pub(super) fn clearable_text_edit(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> (egui::Response, bool) {
    clearable(ui, text, tr("Clear the filter"), |edit| edit.hint_text(hint).desired_width(width))
}

/// Like [`clearable_text_edit`] for a search box: `configure` sets up the
/// text box (hint, width, id), `clear_tip` is the tooltip of the ✖.
pub(super) fn clearable(ui: &mut egui::Ui, text: &mut String, clear_tip: &str, configure: impl for<'a> FnOnce(TextEdit<'a>) -> TextEdit<'a>) -> (egui::Response, bool) {
    const BUTTON: f32 = 16.0;
    let edit = ui.add(configure(TextEdit::singleline(text).margin(egui::Margin { left: 4, right: BUTTON as i8 + 2, top: 2, bottom: 2 })));
    let mut cleared = false;
    if !text.is_empty() {
        let rect = egui::Rect::from_min_size(egui::pos2(edit.rect.right() - BUTTON - 1.0, edit.rect.top()), egui::vec2(BUTTON, edit.rect.height()));
        let button = egui::Button::new(RichText::new("✖").small().weak()).frame(false);
        if ui.put(rect, button).on_hover_text(clear_tip).clicked() {
            text.clear();
            edit.request_focus();
            cleared = true;
        }
    }
    (edit, cleared)
}

/// The text of a value as the grid shows it: at most `limit` characters,
/// and only the first line unless the row is taller (`multi_line`).
fn shown_text(value: &Value, null_text: &str, limit: usize, multi_line: bool) -> String {
    let mut text = visible_controls(&value_display(value, null_text));
    if !multi_line && let Some(pos) = text.find('\n') {
        text.truncate(pos);
        text.push_str(" …");
    }
    if text.chars().count() > limit {
        text = text.chars().take(limit).collect::<String>() + "…";
    }
    text
}

/// The font of a cell with this style, where `body` is the normal one, and
/// whether bold text has to be drawn without a bold face.
fn cell_font(ctx: &egui::Context, style: &CellStyle, body: &FontId) -> (FontId, bool) {
    let mut font = body.clone();
    if let Some(size) = style.font_size {
        font.size = super::format::cell_text_size(size);
    }
    // An installed family with a bold face draws bold text with it.
    let mut bold = style.bold;
    if let Some(name) = style.font_family.as_deref() {
        match bold.then(|| super::fonts::bold_family(ctx, name)).flatten() {
            Some(family) => {
                font.family = family;
                bold = false;
            }
            None => font.family = super::fonts::family(ctx, name, false),
        }
    }
    (font, bold)
}

/// Draw a cell value with its style. `pref_fg` is the text colour of the
/// preferences for this kind of value; `limit` the most characters shown.
/// Values in taller rows (`multi_line`) show all their lines, which `wrap`
/// breaks at the column width.
#[allow(clippy::too_many_arguments)]
fn draw_value(ui: &mut egui::Ui, value: &Value, null_text: &str, style: Option<&CellStyle>, selected: bool, pref_fg: Option<Color32>, sel_fg: Color32, limit: usize, multi_line: bool, wrap: bool) {
    let mut rich = RichText::new(shown_text(value, null_text, limit, multi_line));
    let mut bold = false;
    if let Some(style) = style {
        let (font, draw_bold) = cell_font(ui.ctx(), style, &egui::TextStyle::Body.resolve(ui.style()));
        rich = rich.font(font);
        bold = draw_bold;
    }
    let fg = style.and_then(|s| s.fg).or(pref_fg);
    if matches!(value, Value::Null) || crate::sql::is_binary(value) {
        rich = rich.italics();
    }
    if let Some(s) = style {
        if s.italic {
            rich = rich.italics();
        }
        if s.underline {
            rich = rich.underline();
        }
    }
    if let Some(fg) = fg {
        rich = rich.color(fg);
    }
    if selected {
        rich = rich.color(sel_fg);
    }
    let align = style.and_then(|s| s.align).unwrap_or(if matches!(value, Value::Integer(_) | Value::Real(_)) { HAlign::Right } else { HAlign::Left });
    // Taller rows show their lines from the top.
    let v = if multi_line { egui::Align::Min } else { egui::Align::Center };
    let layout = match align {
        HAlign::Left | HAlign::Justify => egui::Layout::left_to_right(v),
        HAlign::Right => egui::Layout::right_to_left(v),
        HAlign::Center => egui::Layout::centered_and_justified(egui::Direction::TopDown),
    };
    ui.with_layout(layout, |ui| {
        let label = egui::Label::new(rich).selectable(false);
        let label = match (multi_line, wrap) {
            (true, true) => label.wrap(),
            (true, false) => label.wrap_mode(egui::TextWrapMode::Extend),
            _ => label.truncate(),
        };
        if bold {
            // No bold face (the bundled fonts): draw the text twice, the
            // second time half a pixel to the right.
            let (pos, galley, _) = label.layout_in_ui(ui);
            let color = ui.visuals().text_color();
            ui.painter().galley(pos, galley.clone(), color);
            ui.painter().galley(pos + egui::vec2(0.6, 0.0), galley, color);
        } else {
            ui.add(label);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{parse_clipboard_table, toggle_sort, visible_controls};
    use crate::db::SortOrder::{Ascending as A, Descending as D};

    /// Unicode line breaks and other control characters in cells.
    #[test]
    fn control_characters_are_visible() {
        assert_eq!(visible_controls("plain"), "plain");
        assert_eq!(visible_controls("a\r\nb\rc\u{0B}d\u{0C}e\u{85}f\u{2028}g\u{2029}h"), "a\nb\nc\nd\ne\nf\ng\nh");
        assert_eq!(visible_controls("x\u{0}y\u{1B}z\u{7F}\tq"), "x\u{2400}y\u{241B}z\u{2421}\tq");
        assert_eq!(visible_controls("e\u{301}"), "e\u{301}", "combining marks are not control characters");
    }

    #[test]
    fn sorting_clicks() {
        let mut s = Vec::new();
        toggle_sort(&mut s, 2, false);
        assert_eq!(s, vec![(2, A)]);
        toggle_sort(&mut s, 2, false);
        assert_eq!(s, vec![(2, D)]);
        toggle_sort(&mut s, 2, false);
        assert!(s.is_empty());
        toggle_sort(&mut s, 1, false);
        toggle_sort(&mut s, 3, true);
        assert_eq!(s, vec![(1, A), (3, A)]);
        toggle_sort(&mut s, 3, true);
        assert_eq!(s, vec![(1, A), (3, D)]);
        toggle_sort(&mut s, 3, true);
        assert_eq!(s, vec![(1, A)]);
        toggle_sort(&mut s, 3, true);
        toggle_sort(&mut s, 3, false);
        assert_eq!(s, vec![(3, A)], "a plain click starts a new sort order");
    }

    /// Small results are counted from their first rows; larger file
    /// tables are counted on another connection while ">= n" rows show.
    #[test]
    fn background_row_count() {
        use super::RowCount;
        use crate::db::{DataQuery, Database};
        let dir = crate::test_dir("background_count");
        let path = dir.join("count.db");
        let db = Database::create(&path).unwrap();
        db.connection().execute_batch("CREATE TABLE big (n); WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c LIMIT 1000) INSERT INTO big SELECT n FROM c; CREATE TABLE small (n); INSERT INTO small VALUES (1), (2);").unwrap();
        let schema = db.schema().unwrap();
        let small = crate::gui::grid::DataGrid::new(&db, DataQuery::new(db.browse_source(&schema, "small").unwrap()), 100, true).unwrap();
        assert_eq!((small.row_count, small.total_rows), (RowCount::Complete, 2));
        let mut big = crate::gui::grid::DataGrid::new(&db, DataQuery::new(db.browse_source(&schema, "big").unwrap()), 100, true).unwrap();
        assert_eq!((big.row_count, big.total_rows), (RowCount::Partial, 100));
        let ctx = egui::Context::default();
        for _ in 0..500 {
            big.poll_count(&ctx, &db);
            if big.row_count == RowCount::Complete {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!((big.row_count, big.total_rows), (RowCount::Complete, 1000));
        drop(db);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn adjust_rows_to_contents() {
        use crate::db::{DataQuery, Database};
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE m (a, b); INSERT INTO m VALUES ('x', 'one\ntwo\nthree'), (1, 'y');").unwrap();
        let schema = db.schema().unwrap();
        let mut grid = crate::gui::grid::DataGrid::new(&db, DataQuery::new(db.browse_source(&schema, "m").unwrap()), 100, true).unwrap();
        grid.adjust_rows_to_contents(&db, &[0, 1], 20.0, &|_, t| t.lines().count());
        assert_eq!(grid.row_heights.get(&0), Some(&52.0), "three lines of 16 points");
        assert_eq!(grid.row_heights.get(&1), None);
        // Word wrap: a long line takes several lines in a narrow column.
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        let font = egui::FontId::proportional(14.0);
        let long = "word ".repeat(40);
        assert_eq!(super::text_lines(&ctx, &long, &font, None), 1);
        assert!(super::text_lines(&ctx, &long, &font, Some(100.0)) > 5);
        assert_eq!(super::text_lines(&ctx, "a\r\nb", &font, Some(100.0)), 2);
        // The Adjust rows to contents mode measures the rows on screen.
        grid.row_heights.clear();
        grid.adjust_rows = true;
        let ctx = egui::Context::default();
        for _ in 0..2 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                grid.show(ui, &db, &super::GridOptions::default());
            })
            .textures_delta
            .clear();
        }
        assert!(grid.row_heights.get(&0).is_some_and(|&h| h > grid.row_heights.get(&1).copied().unwrap_or(0.0)));
        assert!(!grid.row_heights.contains_key(&1));
        // Rows of different heights draw (also with a frozen column).
        for frozen in [0, 1] {
            grid.frozen = frozen;
            for _ in 0..2 {
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    grid.show(ui, &db, &super::GridOptions::default());
                })
                .textures_delta
                .clear();
            }
        }
    }

    /// Editing a foreign key offers the values of the referenced column.
    #[test]
    fn foreign_key_choices() {
        use crate::db::{DataQuery, Database};
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE p (id INTEGER PRIMARY KEY); INSERT INTO p VALUES (3), (1); CREATE TABLE c (pid REFERENCES p); INSERT INTO c VALUES (1);").unwrap();
        let schema = db.schema().unwrap();
        let mut grid = crate::gui::grid::DataGrid::new(&db, DataQuery::new(db.browse_source(&schema, "c").unwrap()), 100, true).unwrap();
        grid.fk_targets = vec![Some(("\"main\".\"p\"".into(), "id".into()))];
        grid.start_edit(&db, 0, 0, None);
        assert_eq!(grid.editing.as_ref().unwrap().choices, ["1", "3"]);
    }

    #[test]
    fn clipboard_parsing() {
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(parse_clipboard_table("a\tb\nc\td\n"), vec![vec![s("a"), s("b")], vec![s("c"), s("d")]]);
        assert_eq!(parse_clipboard_table("single"), vec![vec![s("single")]]);
        // Empty fields are NULL, an empty quoted field is an empty text.
        assert_eq!(parse_clipboard_table("x\t\r\n\"\"\ty"), vec![vec![s("x"), None], vec![s(""), s("y")]]);
        assert_eq!(parse_clipboard_table("\"a\tb\"\t\"say \"\"hi\"\"\"\n\"line\nbreak\""), vec![vec![s("a\tb"), s("say \"hi\"")], vec![s("line\nbreak")]]);
        // Quotes inside a field are kept; 0x01 is a tab.
        assert_eq!(parse_clipboard_table("5\" disk\ta\u{1}b"), vec![vec![s("5\" disk"), s("a\tb")]]);
        assert!(parse_clipboard_table("").is_empty());
        // A quote that does not end its field is text.
        assert_eq!(parse_clipboard_table("\"Hello world\nsecond line\n\"quoted\" end\nlast"), vec![vec![s("\"Hello world")], vec![s("second line")], vec![s("\"quoted\" end")], vec![s("last")]]);
        assert_eq!(parse_clipboard_table("\"open"), vec![vec![s("\"open")]]);
    }

    /// Columns start out as wide as their header and contents, within
    /// limits.
    #[test]
    fn column_widths_fit_contents() {
        use super::{DataGrid, MAX_COLUMN_WIDTH, MIN_COLUMN_WIDTH};
        use crate::db::{DataQuery, Database};
        let db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch(&format!("CREATE TABLE w (a, long_header_name, c); INSERT INTO w VALUES (1, 2, 'short'), (2, 3, '{}');", "x".repeat(500)))
            .unwrap();
        let schema = db.schema().unwrap();
        let mut grid = DataGrid::new(&db, DataQuery::new(db.browse_source(&schema, "w").unwrap()), 100, true).unwrap();
        let ctx = eframe::egui::Context::default();
        ctx.run_ui(Default::default(), |ui| {
            grid.show(ui, &db, &super::GridOptions::default());
        })
        .textures_delta
        .clear();
        let (_, widths) = grid.fitted_widths.clone().expect("widths are fitted on the first frame");
        assert_eq!(widths.len(), 3);
        assert!(widths[0] >= MIN_COLUMN_WIDTH && widths[0] < widths[1], "{widths:?}");
        assert_eq!(widths[2], MAX_COLUMN_WIDTH, "long values are capped");
    }
}
