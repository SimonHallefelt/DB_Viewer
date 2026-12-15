//! "Browse Data" tab: shows the contents of a table or view with per-column
//! filters, sorting, inline editing, and record insertion/deletion.

use crate::i18n::tr;
use crate::trf;
use super::grid::{DataGrid, GridEvent};
use super::icons::{self, Icon};
use super::{dialogs, App};
use crate::db::{DataQuery, Database, ObjectKind, Schema, SortOrder};

/// How the user left a table: filters, global filter, sort order and
/// hidden columns. Restored when the table is shown again.
#[derive(Clone)]
struct RememberedView {
    filters: Vec<String>,
    global_filter: String,
    sort: Vec<(usize, SortOrder)>,
    hidden: Vec<bool>,
    show_rowid: bool,
    formats: Vec<super::format::ColumnFormat>,
    frozen: usize,
    encoding: Option<TextEncoding>,
    /// Column widths (0: fitted to the contents).
    widths: Vec<f32>,
    /// The names of the columns the settings above belong to, in order.
    columns: Vec<String>,
}
impl RememberedView {
    fn of(grid: &DataGrid) -> Self {
        RememberedView {
            columns: grid.columns.clone(),
            filters: grid.query.filters.clone(),
            global_filter: grid.query.global_filter.clone(),
            sort: grid.query.sort.clone(),
            hidden: grid.hidden.clone(),
            show_rowid: grid.show_rowid,
            formats: grid.formats.clone(),
            frozen: grid.frozen,
            encoding: grid.query.encoding,
            // Widths drawn last, else those the grid was started with.
            widths: (0..grid.columns.len())
                .map(|c| grid.column_widths.get(c).copied().filter(|w| *w > 0.0).or_else(|| grid.saved_widths.get(c).copied()).unwrap_or(0.0))
                .collect(),
        }
    }

    /// The settings for a table whose columns are now `columns`: each
    /// setting follows its column by name, so adding, removing or moving
    /// columns (Modify Table) does not give them to other columns.
    fn for_columns(&self, columns: &[String]) -> RememberedView {
        if self.columns == columns {
            return self.clone();
        }
        let old_index = |name: &String| {
            self.columns.iter().position(|c| c == name).or_else(|| self.columns.iter().position(|c| c.eq_ignore_ascii_case(name)))
        };
        let map: Vec<Option<usize>> = columns.iter().map(old_index).collect();
        RememberedView {
            filters: map.iter().map(|i| i.and_then(|i| self.filters.get(i).cloned()).unwrap_or_default()).collect(),
            global_filter: self.global_filter.clone(),
            sort: self.sort.iter().filter_map(|(old, order)| map.iter().position(|i| *i == Some(*old)).map(|new| (new, *order))).collect(),
            hidden: map.iter().map(|i| i.and_then(|i| self.hidden.get(i).copied()).unwrap_or(false)).collect(),
            show_rowid: self.show_rowid,
            formats: map.iter().map(|i| i.and_then(|i| self.formats.get(i).cloned()).unwrap_or_default()).collect(),
            frozen: self.frozen.min(columns.len()),
            encoding: self.encoding,
            widths: map.iter().map(|i| i.and_then(|i| self.widths.get(i).copied()).unwrap_or(0.0)).collect(),
            columns: columns.to_vec(),
        }
    }
}

use eframe::egui::{self, RichText};
use crate::text_encoding::TextEncoding;
use rusqlite::types::Value;
use super::search::{SearchAction, SearchJob, SearchOutcome, SearchResult};
use std::collections::HashMap;


/// The Find / Replace bar of Browse Data.
#[derive(Default)]
pub struct FindCells {
    pub open: bool,
    pub replace: bool,
    pub(super) query: String,
    pub(super) replacement: String,
    pub(super) case_sensitive: bool,
    /// Match the whole cell instead of a part of it.
    pub(super) whole_cell: bool,
    /// The query is a regular expression.
    pub(super) regex: bool,
    pub(super) message: String,
    focus_query: bool,
}

/// A compiled search of the Find bar.
pub(super) enum CellMatcher {
    Plain { query: String, case_sensitive: bool, whole_cell: bool },
    Regex(regex::Regex),
}

impl CellMatcher {
    pub(super) fn matches(&self, text: &str) -> bool {
        match self {
            CellMatcher::Plain { query, case_sensitive, whole_cell } => cell_matches(text, query, *case_sensitive, *whole_cell),
            CellMatcher::Regex(re) => re.is_match(text),
        }
    }

    /// The new text of a matching cell. With a regular expression, `$1`
    /// or `${name}` in the replacement insert the groups of the match.
    pub(super) fn replace(&self, text: &str, replacement: &str) -> String {
        match self {
            CellMatcher::Plain { query, case_sensitive, whole_cell } => replace_in_cell(text, query, replacement, *case_sensitive, *whole_cell),
            CellMatcher::Regex(re) => re.replace_all(text, replacement).into_owned(),
        }
    }
}

impl FindCells {
    /// The search for the current options, or the error of an invalid
    /// regular expression.
    fn matcher(&self) -> Result<CellMatcher, String> {
        if !self.regex {
            return Ok(CellMatcher::Plain { query: self.query.clone(), case_sensitive: self.case_sensitive, whole_cell: self.whole_cell });
        }
        let pattern = if self.whole_cell { format!("^(?:{})$", self.query) } else { self.query.clone() };
        regex::RegexBuilder::new(&pattern)
            .case_insensitive(!self.case_sensitive)
            .size_limit(1 << 20)
            .build()
            .map(CellMatcher::Regex)
            .map_err(|e| trf!("Invalid regular expression: {e}", e))
    }
}

/// Does a cell's text match the search?
pub fn cell_matches(text: &str, query: &str, case_sensitive: bool, whole_cell: bool) -> bool {
    if query.is_empty() {
        return false;
    }
    match (case_sensitive, whole_cell) {
        (true, true) => text == query,
        (true, false) => text.contains(query),
        (false, true) => text.to_lowercase() == query.to_lowercase(),
        (false, false) => text.to_lowercase().contains(&query.to_lowercase()),
    }
}

/// The new text of a matching cell after replacing.
pub fn replace_in_cell(text: &str, query: &str, replacement: &str, case_sensitive: bool, whole_cell: bool) -> String {
    if whole_cell {
        return replacement.to_owned();
    }
    if case_sensitive {
        return text.replace(query, replacement);
    }
    crate::gui::execute::replace_all_text(text, query, replacement, false).0
}

#[derive(Default)]
pub struct BrowseState {
    /// The title given with Rename Data Browser (`None`: the table name).
    pub custom_title: Option<String>,
    pub find: FindCells,
    pub find_column: FindColumn,
    /// Show the Format toolbar (bold, italic, colours, alignment, …).
    pub show_format_toolbar: bool,
    /// Set Encoding > Use for all tables: the text encoding of tables that
    /// have none of their own (`None`: UTF-8).
    pub default_encoding: Option<TextEncoding>,
    pub table: Option<String>,
    pub grid: Option<DataGrid>,
    /// Filters and sort order remembered per table while the database is open.
    remembered: HashMap<String, RememberedView>,
    /// Views unlocked for editing, with the
    /// column that identifies a row. Editing needs INSTEAD OF triggers.
    pub unlocked: HashMap<String, String>,
    goto_text: String,
    /// When the user last tried to change read-only data.
    pub(super) edit_refused: Option<std::time::Instant>,
}

impl BrowseState {
    /// The data source of a table or view; unlocked views get their key
    /// column so they can be edited.
    fn source(&self, db: &Database, schema: &Schema, name: &str) -> Option<crate::db::DataSource> {
        let mut source = db.browse_source(schema, name)?;
        let is_view = schema.find(name).is_some_and(|o| o.kind == ObjectKind::View);
        if let (true, false, Some(key), crate::db::DataSource::Table { key_columns, columns, .. }) = (is_view, db.is_read_only(), self.unlocked.get(name), &mut source) && columns.contains(key) {
            *key_columns = Some(vec![key.clone()]);
        }
        Some(source)
    }

    pub fn set_table(&mut self, db: Option<&Database>, schema: &Schema, name: &str, chunk: usize) {
        // Remember the filters of the table we leave.
        if let (Some(old), Some(grid)) = (&self.table, &self.grid) {
            self.remembered.insert(old.clone(), RememberedView::of(grid));
        }
        self.table = Some(name.to_owned());
        // Adjust rows to contents stays on for the next table.
        let adjust_rows = self.grid.take().is_some_and(|g| g.adjust_rows);
        let Some(db) = db else { return };
        let Some(source) = self.source(db, schema, name) else { return };
        let columns = db.source_columns(&source).unwrap_or_default();
        let mut query = DataQuery::new(source);
        let remembered = self.remembered.get(name).map(|v| v.for_columns(&columns));
        if let Some(view) = &remembered {
            query.filters = view.filters.clone();
            query.global_filter = view.global_filter.clone();
            query.sort = view.sort.clone();
        }
        query.encoding = remembered.as_ref().map_or(self.default_encoding, |v| v.encoding);
        match DataGrid::new(db, query, chunk, true) {
            Ok(mut grid) => {
                if let Some(view) = remembered.filter(|v| v.hidden.len() == grid.columns.len()) {
                    grid.hidden = view.hidden;
                    grid.show_rowid = view.show_rowid;
                    grid.frozen = view.frozen;
                    if view.widths.len() == grid.columns.len() {
                        grid.saved_widths = view.widths;
                    }
                    if view.formats.len() == grid.columns.len() {
                        grid.formats = view.formats;
                        grid.apply_formats();
                        grid.reload(db);
                    }
                }
                let fks = grid.query.schema_name().zip(grid.query.table_name()).and_then(|(schema, table)| db.foreign_keys(schema, table).ok()).unwrap_or_default();
                grid.foreign_keys = grid.columns.iter().map(|c| fks.iter().any(|(from, _, _)| from.eq_ignore_ascii_case(c))).collect();
                grid.is_view = schema.find(name).is_some_and(|o| o.kind == ObjectKind::View);
                // The referenced table and column of each foreign key.
                let db_schema = grid.query.schema_name().unwrap_or("main").to_owned();
                grid.fk_targets = grid
                    .columns
                    .iter()
                    .map(|c| {
                        let (_, target, to) = fks.iter().find(|(from, _, _)| from.eq_ignore_ascii_case(c))?;
                        let qualified = if db_schema == "main" { target.clone() } else { format!("{db_schema}.{target}") };
                        let column = to.clone().or_else(|| schema.table(&qualified)?.columns.iter().find(|col| col.pk == 1).map(|col| col.name.clone()))?;
                        Some((crate::db::qualified(&db_schema, target), column))
                    })
                    .collect();
                grid.adjust_rows = adjust_rows;
                self.grid = Some(grid);
            }
            Err(_) => {
                // A remembered filter may be invalid after schema changes.
                if let Some(source) = self.source(db, schema, name) {
                    self.grid = DataGrid::new(db, DataQuery::new(source), chunk, true).ok().map(|mut g| {
                        g.adjust_rows = adjust_rows;
                        g
                    });
                }
            }
        }
    }

    /// The Browse Data settings of every table that has some, for a project
    /// file (the shown table included).
    pub fn table_settings(&self, schema: &Schema) -> Vec<crate::project::TableSettings> {
        let mut views: Vec<(String, RememberedView)> = self.remembered.iter().map(|(n, v)| (n.clone(), v.clone())).collect();
        if let (Some(name), Some(grid)) = (&self.table, &self.grid) {
            views.retain(|(n, _)| n != name);
            views.push((name.clone(), RememberedView::of(grid)));
        }
        views.sort_by(|a, b| a.0.cmp(&b.0));
        views
            .into_iter()
            .filter_map(|(name, v)| {
                let obj = schema.find(&name)?;
                Some(crate::project::TableSettings {
                    schema: obj.schema.clone(),
                    name: obj.name.clone(),
                    show_rowid: v.show_rowid,
                    encoding: v.encoding,
                    frozen: v.frozen,
                    sort: v.sort.clone(),
                    filters: v.filters.iter().enumerate().filter(|(_, f)| !f.is_empty()).map(|(i, f)| (i, f.clone())).collect(),
                    global_filter: v.global_filter.clone(),
                    hidden: v.hidden.iter().enumerate().filter(|(_, h)| **h).map(|(i, _)| i).collect(),
                    formats: v.formats.iter().enumerate().filter(|(_, f)| !f.is_default()).map(|(i, f)| (i, f.clone())).collect(),
                    plot_x: String::new(),
                    plot_y: Vec::new(),
                    plot_style: (1, 0),
                    widths: v.widths.iter().enumerate().filter(|(_, w)| **w > 0.0).map(|(i, w)| (i, *w)).collect(),
                    unlock_key: self.unlocked.get(&name).cloned().unwrap_or_default(),
                })
            })
            .collect()
    }

    /// Use the Browse Data settings of a project. Settings of tables that
    /// do not exist or columns that are out of range are ignored.
    pub fn load_table_settings(&mut self, settings: &[crate::project::TableSettings], schema: &Schema) {
        for t in settings {
            let name = t.qualified_name();
            let Some(obj) = schema.find(&name) else { continue };
            let n = obj.visible_columns().count();
            let mut v = RememberedView {
                columns: obj.visible_columns().map(|c| c.name.clone()).collect(),
                filters: vec![String::new(); n],
                global_filter: t.global_filter.clone(),
                sort: t.sort.iter().copied().filter(|(c, _)| *c < n).collect(),
                hidden: vec![false; n],
                show_rowid: t.show_rowid,
                formats: vec![Default::default(); n],
                frozen: t.frozen.min(n),
                encoding: t.encoding,
                widths: vec![0.0; n],
            };
            for (c, w) in &t.widths {
                if let Some(slot) = v.widths.get_mut(*c) {
                    *slot = *w;
                }
            }
            for (c, f) in &t.filters {
                if let Some(slot) = v.filters.get_mut(*c) {
                    slot.clone_from(f);
                }
            }
            for c in &t.hidden {
                if let Some(h) = v.hidden.get_mut(*c) {
                    *h = true;
                }
            }
            for (c, f) in &t.formats {
                if let Some(slot) = v.formats.get_mut(*c) {
                    *slot = f.clone();
                }
            }
            if !t.unlock_key.is_empty() && obj.kind == ObjectKind::View {
                self.unlocked.insert(name.clone(), t.unlock_key.clone());
            }
            self.remembered.insert(name, v);
        }
    }

    /// Reload after data or schema changes, keeping filters and selection.
    pub fn reload(&mut self, db: Option<&Database>, schema: &Schema, chunk: usize) {
        // No table shown yet (a new, empty database got its first table) or
        // the shown table was dropped or renamed: show the first one.
        if self.table.as_ref().is_none_or(|name| schema.find(name).is_none()) {
            self.table = None;
            self.grid = None;
            if let Some(first) = schema.browsable().next().map(|o| o.name.clone()) {
                self.set_table(db, schema, &first, chunk);
            }
            return;
        }
        let Some(name) = self.table.clone() else { return };
        let (cursor, anchor) = self.grid.as_ref().map(|g| (g.cursor, g.anchor)).unwrap_or((None, None));
        let structure_changed = match (db, &self.grid) {
            (Some(db), Some(grid)) => self.source(db, schema, &name).as_ref() != Some(&grid.query.source),
            _ => true,
        };
        if structure_changed {
            self.set_table(db, schema, &name, chunk);
        } else if let (Some(db), Some(grid)) = (db, &mut self.grid) {
            grid.reload(db);
        }
        if let Some(grid) = &mut self.grid && cursor.is_some_and(|(r, c)| r < grid.total_rows && c < grid.columns.len()) {
            grid.cursor = cursor;
            grid.anchor = anchor;
        }
    }
}

/// Open the Find (Ctrl+F) or Find and Replace (Ctrl+H) bar.
pub fn open_find(app: &mut App, replace: bool) {
    // One search bar at a time.
    app.browse.find_column.open = false;
    let find = &mut app.browse.find;
    find.open = true;
    find.replace = replace && app.browse.grid.as_ref().is_some_and(DataGrid::is_editable);
    find.focus_query = true;
}

/// Text of a cell for searching; NULL and binary values never match.
pub(super) fn searchable_text(value: &Value) -> Option<String> {
    match value {
        Value::Null | Value::Blob(_) => None,
        v => Some(crate::sql::value_to_text(v)),
    }
}

/// The search of the Find bar as a job for the worker thread; `None` when
/// there is nothing to search (the reason, if any, is shown in the bar).
fn search_job(app: &mut App, action: impl FnOnce(&DataGrid, &[usize]) -> SearchAction) -> Option<SearchJob> {
    let grid = app.browse.grid.as_ref()?;
    let find = &mut app.browse.find;
    let visible = grid.visible_columns();
    if visible.is_empty() || grid.total_rows == 0 || find.query.is_empty() {
        return None;
    }
    let matcher = match find.matcher() {
        Ok(m) => m,
        Err(e) => {
            find.message = e;
            return None;
        }
    };
    find.message.clear();
    let mut query = grid.query.clone();
    // The conditional formats do not matter here.
    query.flags.clear();
    Some(SearchJob {
        query,
        columns: grid.columns.clone(),
        action: action(grid, &visible),
        visible,
        total_rows: (grid.row_count == super::grid::RowCount::Complete).then_some(grid.total_rows),
        matcher,
    })
}

/// Select the next (or previous) matching cell, row by row through the
/// visible columns, starting after the current cell and wrapping around.
pub(super) fn find_next(app: &mut App, forward: bool) {
    let job = search_job(app, |grid, visible| SearchAction::Find {
        forward,
        from: grid.cursor.map(|(r, c)| (r, visible.iter().position(|&v| v == c).unwrap_or(0))),
    });
    if let Some(job) = job {
        app.start_search(job);
    }
}

/// Show the result of a search (the database is back from its thread).
pub(super) fn finish_search(app: &mut App, outcome: SearchOutcome) {
    let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) else { return };
    if let Some(n) = outcome.counted {
        grid.set_total(n);
    }
    let find = &mut app.browse.find;
    match outcome.result {
        SearchResult::Found(r, c) => {
            grid.select_cell(r, c);
            grid.scroll_to_column(c);
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        }
        SearchResult::NotFound => {
            find.message = tr("Not found").into();
        }
        SearchResult::Replaced(n) => {
            grid.reload(db);
            find.message = trf!("{n} replaced", n);
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        }
        SearchResult::Stopped => find.message = tr("Search stopped").into(),
        SearchResult::Failed(e) if outcome.replacing => app.show_error(tr("Replace All"), e),
        SearchResult::Failed(e) => find.message = e,
    }
}

/// Replace the text in the current cell if it matches, then find the next.
pub(super) fn replace_current(app: &mut App) {
    let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) else { return };
    let find = &mut app.browse.find;
    let matcher = match find.matcher() {
        Ok(m) => m,
        Err(e) => {
            find.message = e;
            return;
        }
    };
    let mut change = None;
    if let Some((r, c)) = grid.cursor && let Some(text) = grid.value_at(db, r, c).as_ref().and_then(searchable_text).filter(|t| matcher.matches(t)) {
        change = Some((r, c, matcher.replace(&text, &find.replacement)));
    }
    if let Some((r, c, new)) = change {
        arm_undo(app, tr("Replace"));
        apply_edit(app, r, c, Value::Text(new));
    }
    find_next(app, true);
}

/// Replace every match in the visible columns as one change.
pub(super) fn replace_all(app: &mut App) {
    if !app.browse.grid.as_ref().is_some_and(DataGrid::is_editable) {
        return;
    }
    let replacement = app.browse.find.replacement.clone();
    if let Some(job) = search_job(app, |_, _| SearchAction::ReplaceAll { replacement }) {
        app.start_search(job);
    }
}

/// The Find / Replace bar below the grid, above the record navigation: the search on the first row, the replacement on a second one.
fn find_bar(app: &mut App, ui: &mut egui::Ui) {
    let editable = app.browse.grid.as_ref().is_some_and(DataGrid::is_editable);
    let mut next: Option<bool> = None;
    let mut replace_one = false;
    let mut replace_every = false;
    let find = &mut app.browse.find;
    ui.horizontal_wrapped(|ui| {
        let (resp, cleared) = super::grid::clearable(ui, &mut find.query, tr("Clear the search"), |e| e.hint_text(tr("Find in table")).desired_width(200.0).id_salt("browse_find"));
        let resp = resp.on_hover_text(tr("Text to search for, using the options next to it"));
        if cleared {
            find.message.clear();
        }
        if find.focus_query {
            resp.request_focus();
            find.focus_query = false;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            next = Some(!ui.input(|i| i.modifiers.shift));
            resp.request_focus();
            // The bar is hidden during a long search: keep typing in it
            // afterwards.
            find.focus_query = true;
        }
        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            find.open = false;
        }
        if ui.button("⏶").on_hover_text(tr("Previous match (Shift+F3)")).clicked() {
            next = Some(false);
        }
        if ui.button("⏷").on_hover_text(tr("Next match (Enter, F3)")).clicked() {
            next = Some(true);
        }
        ui.checkbox(&mut find.case_sensitive, tr("Case Sensitive")).on_hover_text(tr("Upper and lower case must match"));
        ui.checkbox(&mut find.whole_cell, tr("Whole Cell")).on_hover_text(tr("The found pattern must match the whole cell"));
        ui.checkbox(&mut find.regex, tr("Regular Expression")).on_hover_text(tr("Interpret the search pattern as a regular expression"));
        ui.label(RichText::new(&find.message).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("✖").on_hover_text(tr("Close Find Bar")).clicked() {
                find.open = false;
            }
        });
    });
    if find.replace && editable {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut find.replacement).hint_text(tr("Replace with")).desired_width(200.0).id_salt("browse_replace"))
                .on_hover_text(tr("Replacement text"));
            replace_one = ui.button(tr("Replace")).on_hover_text(tr("Replace next match")).clicked();
            replace_every = ui.button(tr("Replace all")).on_hover_text(tr("Replace all matches")).clicked();
        });
    }
    if let Some(forward) = next {
        find_next(app, forward);
    }
    if replace_one {
        replace_current(app);
    }
    if replace_every {
        replace_all(app);
    }
}

/// The Find Column bar of Browse Data: selects the next or
/// previous column whose name contains the text.
#[derive(Default)]
pub struct FindColumn {
    pub open: bool,
    pub(super) query: String,
    pub(super) case_sensitive: bool,
    focus_query: bool,
    message: String,
}

/// Open the Find Column bar.
pub fn open_find_column(app: &mut App) {
    // One search bar at a time.
    app.browse.find.open = false;
    app.browse.find_column.open = true;
    app.browse.find_column.focus_query = true;
}

/// The next (`forward`) or previous visible column after `current` whose
/// name contains `query`, wrapping around. With `include_current`, the
/// current column itself is tried first.
pub fn next_matching_column(columns: &[String], visible: &[usize], current: Option<usize>, query: &str, case_sensitive: bool, forward: bool, include_current: bool) -> Option<usize> {
    if query.is_empty() || visible.is_empty() {
        return None;
    }
    let matches = |name: &str| if case_sensitive { name.contains(query) } else { name.to_lowercase().contains(&query.to_lowercase()) };
    let n = visible.len();
    let start = current.and_then(|c| visible.iter().position(|&v| v == c));
    let first = usize::from(!include_current);
    (first..first + n)
        .map(|step| match (start, forward) {
            (Some(s), true) => (s + step) % n,
            (Some(s), false) => (s + n - step) % n,
            (None, true) => step - first,
            (None, false) => (n + first - step - 1) % n,
        })
        .map(|i| visible[i])
        .find(|&c| matches(&columns[c]))
}

/// Select the next or previous column of the Find Column bar (the whole
/// column).
pub(super) fn find_column(app: &mut App, forward: bool, include_current: bool) {
    let Some(grid) = app.browse.grid.as_mut() else { return };
    let fc = &mut app.browse.find_column;
    let current = grid.cursor.map(|(_, c)| c);
    match next_matching_column(&grid.columns, &grid.visible_columns(), current, &fc.query, fc.case_sensitive, forward, include_current) {
        Some(c) => {
            // The whole column is selected.
            if grid.total_rows > 0 {
                grid.select_column(c);
            }
            grid.scroll_to_column(c);
            fc.message.clear();
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        }
        None if fc.query.is_empty() => fc.message.clear(),
        None => fc.message = tr("No column found").into(),
    }
}

/// The Find Column bar, below the grid.
fn find_column_bar(app: &mut App, ui: &mut egui::Ui) {
    let mut next: Option<bool> = None;
    let mut typed = false;
    let fc = &mut app.browse.find_column;
    ui.horizontal(|ui| {
        let (resp, cleared) = super::grid::clearable(ui, &mut fc.query, tr("Clear the search"), |e| e.hint_text(tr("Enter column name")).desired_width(200.0).id_salt("browse_find_column"));
        if cleared {
            fc.message.clear();
        }
        if fc.focus_query {
            resp.request_focus();
            fc.focus_query = false;
        }
        if resp.changed() {
            // While typing, the current column stays selected if it matches.
            next = Some(true);
            typed = true;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            next = Some(!ui.input(|i| i.modifiers.shift));
            resp.request_focus();
        }
        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            fc.open = false;
        }
        if ui.button("⏴").on_hover_text(tr("Find previous column")).clicked() {
            next = Some(false);
        }
        if ui.button("⏵").on_hover_text(tr("Find next column")).clicked() {
            next = Some(true);
        }
        ui.checkbox(&mut fc.case_sensitive, tr("Case Sensitive"));
        ui.label(RichText::new(&fc.message).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("✖").on_hover_text(tr("Close column search")).clicked() {
                fc.open = false;
            }
        });
    });
    if let Some(forward) = next {
        find_column(app, forward, typed);
    }
}

/// Start an undo step for the next change (see `Database::arm_undo`).
pub(super) fn arm_undo(app: &mut App, label: &str) {
    if let Some(db) = app.db.as_mut() {
        db.arm_undo(label);
    }
}

/// Show the data again after the sort order, a filter or the encoding
/// changed. Another record may be at the selected position now, so the Edit
/// Database Cell dock has to follow: it writes to the position it shows.
/// Edits in it that were not applied are asked about first.
pub(super) fn reload_changed_query(app: &mut App) {
    let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) else { return };
    let selected = grid.cursor.is_some();
    if selected {
        app.docks.cell.keep_unapplied();
    }
    grid.reload(db);
    if selected {
        app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    }
}

/// Apply in the Edit Database Cell dock: write to the record the dock shows,
/// also if another one took its place in the grid in the meantime.
pub(super) fn apply_from_dock(app: &mut App, value: Value) {
    let cell = &app.docks.cell;
    let Some((row, col)) = cell.position else { return };
    let (key, table, column) = (cell.key.clone(), cell.table.clone(), cell.column.clone());
    let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) else { return };
    let in_place = grid.query.table_name() == table.as_deref() && grid.row(db, row).is_some_and(|r| r.key == key) && grid.columns.get(col) == Some(&column);
    if in_place {
        arm_undo(app, tr("Edit Cell"));
        apply_edit(app, row, col, value);
    } else if grid.query.table_name() == table.as_deref() && !key.is_empty() {
        arm_undo(app, tr("Edit Cell"));
        apply_unsaved(app, super::docks::UnsavedCell { table, row, col, key, column, value });
        app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
    }
}

/// Apply edits that were left in the Edit Database Cell dock to the record
/// they belong to, found by its key.
pub(super) fn apply_unsaved(app: &mut App, unsaved: super::docks::UnsavedCell) {
    let (Some(db), Some(grid)) = (app.db.as_mut(), app.browse.grid.as_mut()) else { return };
    let crate::db::DataSource::Table { schema, name, key_columns: Some(keys), .. } = grid.query.source.clone() else { return };
    if unsaved.key.is_empty() {
        return apply_edit(app, unsaved.row, unsaved.col, unsaved.value);
    }
    let (value, as_text) = match encode_value(grid.query.encoding, unsaved.value) {
        Ok(v) => v,
        Err(e) => return app.show_error(tr("Edit Cell"), e),
    };
    match db.update_cell_as(&schema, &name, &keys, &unsaved.key, &unsaved.column, value, as_text) {
        Ok(()) => grid.reload(db),
        Err(e) => app.show_error(tr("Edit Cell"), e.to_string()),
    }
}

/// Apply a grid edit event to the database (shared with the cell dock).
/// The caller arms the undo step.
pub(super) fn apply_edit(app: &mut App, row: usize, col: usize, value: Value) {
    let (Some(db), Some(grid)) = (app.db.as_mut(), app.browse.grid.as_mut()) else { return };
    let crate::db::DataSource::Table { schema, name, key_columns: Some(keys), columns } = grid.query.source.clone() else { return };
    let Some(key) = grid.row(db, row).map(|r| r.key.clone()) else { return };
    let Some(column) = columns.get(col) else { return };
    let (value, as_text) = match encode_value(grid.query.encoding, value) {
        Ok(v) => v,
        Err(e) => {
            app.show_error(tr("Edit Cell"), e);
            return;
        }
    };
    match db.update_cell_new_key(&schema, &name, &keys, &key, column, value, as_text) {
        Ok(new_key) => {
            grid.reload(db);
            // The row may have moved (a changed key or sort column): keep it
            // selected where it is now, so that the next edit does not go to
            // another record.
            let position = new_key.as_deref().and_then(|k| db.row_position(&grid.query, &grid.columns, k).ok().flatten());
            if let Some(pos) = position.filter(|p| *p != row) {
                grid.select_cell(pos, col);
            }
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        }
        Err(e) => app.show_error(tr("Edit Cell"), e.to_string()),
    }
}

fn handle_events(app: &mut App, events: Vec<GridEvent>) {
    for event in events {
        match event {
            GridEvent::QueryChanged => {
                reload_changed_query(app);
            }
            GridEvent::CommitEdit { row, col, value } => {
                arm_undo(app, tr("Edit Cell"));
                apply_edit(app, row, col, value);
            }
            GridEvent::SetNull => set_selection(app, tr("Set as NULL"), |_| Value::Null),
            GridEvent::SetEmpty => set_selection(app, tr("Delete"), |_| Value::Text(String::new())),
            GridEvent::Cut => {
                // NOT NULL columns get an empty text, the others NULL.
                let not_null: Vec<bool> = match (app.browse.table.as_deref().and_then(|t| app.schema.table(t)), app.browse.grid.as_ref()) {
                    (Some(t), Some(grid)) => grid.columns.iter().map(|c| t.columns.iter().any(|tc| tc.name.eq_ignore_ascii_case(c) && tc.not_null)).collect(),
                    _ => Vec::new(),
                };
                set_selection(app, tr("Cut"), |c| if not_null.get(c).copied().unwrap_or(false) { Value::Text(String::new()) } else { Value::Null });
            }
            GridEvent::AppendRecord => new_record(app),
            GridEvent::Print => app.print(),
            GridEvent::DeleteRows => delete_selected(app),
            GridEvent::DuplicateRow => duplicate_current(app),
            GridEvent::JumpToForeignKey { row, col } => jump_to_foreign_key(app, row, col),
            GridEvent::Paste(text) => paste(app, &text),
            GridEvent::SetDefaultEncoding(enc) => {
                app.browse.default_encoding = enc;
                app.status = trf!("Text encoding for all tables: {encoding}", encoding = enc.unwrap_or(TextEncoding::Utf8).label());
            }
            GridEvent::EditDisplayFormat(col) => open_display_format(app, col),
            GridEvent::EditConditionalFormats(col) => open_conditional_formats(app, col),
            GridEvent::AddConditionalFormat(col, condition) => {
                // A new rule with a highlight colour, then the
                // dialog to adjust it.
                let style = super::format::CellStyle { bg: Some(egui::Color32::from_rgb(0xff, 0xf2, 0xb3)), ..Default::default() };
                set_column_format(app, col, |f| f.conditions.push(super::format::CondFormat { condition, style }));
                open_conditional_formats(app, col);
            }
            GridEvent::ClearConditionalFormats(col) => set_column_format(app, col, |f| f.conditions.clear()),
            GridEvent::OpenValue(text) => open_value(app, &text),
            GridEvent::UnlockView(key) => {
                let Some(table) = app.browse.table.clone() else { continue };
                match key {
                    Some(key) => {
                        app.browse.unlocked.insert(table.clone(), key.clone());
                        app.status = trf!("The view can be edited now; rows are identified by '{key}'. Editing needs INSTEAD OF triggers on the view.", key);
                    }
                    None => {
                        app.browse.unlocked.remove(&table);
                    }
                }
                app.browse.reload(app.db.as_ref(), &app.schema, app.settings.prefetch_size);
            }
            GridEvent::EditRefused => {
                app.browse.edit_refused = Some(std::time::Instant::now());
                app.hide_read_only_notice = false;
            }
            GridEvent::SelectionChanged => {
                app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
                if let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) {
                    app.status = selection_summary(grid, db, app.settings.complete_threshold);
                }
            }
        }
    }
}

/// The status bar text for a selection of several cells: the
/// number of rows and columns and, for fewer cells than `threshold`, the
/// sum, average, minimum and maximum of their numeric values (text that is
/// not a number counts as 0).
pub fn selection_summary(grid: &mut DataGrid, db: &Database, threshold: usize) -> String {
    let Some((rows, cols)) = grid.selection() else { return String::new() };
    let cols: Vec<usize> = cols.filter(|c| !grid.hidden.get(*c).copied().unwrap_or(false)).collect();
    let (nrows, ncols) = (rows.clone().count(), cols.len());
    let cells = nrows * ncols;
    if cells < 2 {
        return String::new();
    }
    let mut text = trf!("{rows} row(s), {columns} column(s)", rows = nrows, columns = ncols);
    if cells < threshold {
        let (mut sum, mut min, mut max) = (0.0f64, f64::INFINITY, f64::NEG_INFINITY);
        for r in rows {
            for &c in &cols {
                let n = match grid.value_at(db, r, c) {
                    Some(Value::Integer(i)) => i as f64,
                    Some(Value::Real(f)) => f,
                    Some(Value::Text(t)) => t.trim().parse::<f64>().unwrap_or(0.0),
                    _ => 0.0,
                };
                sum += n;
                min = min.min(n);
                max = max.max(n);
            }
        }
        let average = sum / cells as f64;
        text.push_str(&trf!(". Sum: {sum}; Average: {average}; Min: {min}; Max: {max}", sum = number(sum), average = number(average), min = number(min), max = number(max)));
    }
    text
}

/// A number for the status bar: whole numbers without decimals, others
/// with at most six significant digits.
fn number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let digits = (6 - n.abs().log10().floor() as i32 - 1).clamp(0, 15) as usize;
        let s = format!("{n:.digits$}");
        if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
    }
}

/// Set every selected cell (of the visible columns) to `value(column)`, as
/// one undo step.
fn set_selection(app: &mut App, label: &str, value: impl Fn(usize) -> Value) {
    let (Some(db), Some(grid)) = (app.db.as_mut(), app.browse.grid.as_mut()) else { return };
    let crate::db::DataSource::Table { schema, name, key_columns: Some(keys), columns } = grid.query.source.clone() else { return };
    let Some((rows, cols)) = grid.selection() else { return };
    let cols: Vec<usize> = cols.filter(|c| !grid.hidden.get(*c).copied().unwrap_or(false) && !grid.has_display_format(*c)).collect();
    let mut updates = Vec::new();
    for r in rows {
        let Some(key) = grid.row(db, r).map(|row| row.key.clone()) else { continue };
        for &c in &cols {
            updates.push((key.clone(), columns[c].clone(), value(c)));
        }
    }
    if updates.is_empty() {
        return;
    }
    // An empty text in every selected cell would also go into INTEGER or
    // REAL columns where it is not a valid value. Check every
    // column first and change nothing if one of them would get a value of
    // the wrong type.
    let object = app.schema.all_objects().find(|o| o.kind == ObjectKind::Table && o.schema == schema && o.name == name);
    let mut wrong: Vec<&str> = Vec::new();
    let mut empty: Vec<&str> = Vec::new();
    for (_, column, value) in &updates {
        let info = object.and_then(|o| o.columns.iter().find(|c| c.name.eq_ignore_ascii_case(column)));
        if info.is_some_and(|c| crate::db::empties_not_null_column(c, value)) {
            if !empty.contains(&column.as_str()) {
                empty.push(column);
            }
        } else if info.is_some_and(|c| !crate::db::value_fits_column(&c.decl_type, value)) && !wrong.contains(&column.as_str()) {
            wrong.push(column);
        }
    }
    // NOT NULL columns that are not text columns must keep a value.
    if !empty.is_empty() {
        app.show_error(label, crate::db::empty_not_null_message(&empty));
        return;
    }
    if !wrong.is_empty() {
        let columns = wrong.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
        app.show_error(label, trf!("No cells were changed: an empty value is not valid in the number columns {columns}. Leave these columns out of the selection, or use Set as NULL (Alt+Delete) if they allow NULL.", columns = columns));
        return;
    }
    db.arm_undo(label);
    match db.update_cells_as(&schema, &name, &keys, &updates, false) {
        Ok(_) => {
            grid.reload(db);
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        }
        Err(e) => app.show_error(label, e.to_string()),
    }
}

/// Ctrl+Shift+click on a cell: open a URL in the web browser or a file
/// name (relative to the database's folder) in its default application.
fn open_value(app: &mut App, text: &str) {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    let result = if ["http://", "https://", "ftp://", "mailto:"].iter().any(|p| lower.starts_with(p)) {
        super::open_url(text)
    } else {
        let path = std::path::Path::new(text);
        let path = if path.is_absolute() {
            path.to_path_buf()
        } else {
            app.db.as_ref().and_then(|d| d.path().parent()).map(|dir| dir.join(path)).unwrap_or_else(|| path.to_path_buf())
        };
        if crate::platform::is_network_path(&path) {
            Err(trf!("Refusing to open '{path}'.", path = path.display()))
        } else if path.is_file() {
            super::open_file_in_browser(&path)
        } else { Err(trf!("Value is not a valid URL or filename: {value}", value = text)) }
    };
    match result {
        Ok(()) => app.status = trf!("Opening '{value}'…", value = text),
        Err(e) => app.status = e,
    }
}

/// Paste tab-separated text at the selection: a single value
/// fills every selected cell; a block is pasted starting at the top-left
/// selected cell and cut off at the last row and column. All cells are
/// updated as one unit.
/// Paste (tests).
#[cfg(test)]
pub(super) fn paste_text(app: &mut App, text: &str) {
    paste(app, text);
}

/// The Delete key on selected cells (empty text).
#[cfg(test)]
pub(super) fn delete_cell_contents(app: &mut App) {
    set_selection(app, tr("Delete"), |_| Value::Text(String::new()));
}

fn paste(app: &mut App, text: &str) {
    let Some(grid) = app.browse.grid.as_ref() else { return };
    let Some((sel_rows, sel_cols)) = grid.selection() else { return };
    let data = clipboard_cells(text);
    let columns = data.iter().map(Vec::len).max().unwrap_or(0);
    // Ask when the clipboard does not fit the selection.
    let single = data.len() == 1 && columns == 1;
    let (rows, cols) = (sel_rows.clone().count(), sel_cols.clone().count());
    if !single && !data.is_empty() && (data.len() != rows || columns != cols) {
        let bigger = data.len() > rows || columns > cols;
        app.confirm = Some(super::Confirm::PasteLarger(text.to_owned(), bigger));
        return;
    }
    paste_confirmed(app, text);
}

/// The cells of pasted text: the values of cells copied from DB Viewer
/// (with their types), other text a table of tab-separated values, where
/// an empty field is NULL.
fn clipboard_cells(text: &str) -> Vec<Vec<Value>> {
    super::grid::copied_values(text).unwrap_or_else(|| {
        super::grid::parse_clipboard_table(text).into_iter().map(|row| row.into_iter().map(|v| v.map_or(Value::Null, Value::Text)).collect()).collect()
    })
}

/// Paste without checking the size of the selection.
pub(super) fn paste_confirmed(app: &mut App, text: &str) {
    let (Some(db), Some(grid)) = (app.db.as_mut(), app.browse.grid.as_mut()) else { return };
    let crate::db::DataSource::Table { schema, name, key_columns: Some(keys), columns } = grid.query.source.clone() else { return };
    let Some((sel_rows, sel_cols)) = grid.selection() else { return };
    let data = clipboard_cells(text);
    if data.is_empty() {
        return;
    }
    let mut targets: Vec<(usize, usize, Value)> = Vec::new();
    if data.len() == 1 && data[0].len() == 1 {
        for r in sel_rows.clone() {
            for c in sel_cols.clone() {
                targets.push((r, c, data[0][0].clone()));
            }
        }
    } else {
        let (top, left) = (*sel_rows.start(), *sel_cols.start());
        for (dr, values) in data.iter().enumerate() {
            let r = top + dr;
            if r >= grid.total_rows {
                break;
            }
            for (dc, v) in values.iter().enumerate() {
                let c = left + dc;
                if c < columns.len() {
                    targets.push((r, c, v.clone()));
                }
            }
        }
    }
    let mut updates = Vec::with_capacity(targets.len());
    for (r, c, v) in &targets {
        let Some(key) = grid.row(db, *r).map(|row| row.key.clone()) else { continue };
        updates.push((key, columns[*c].clone(), v.clone()));
    }
    let first = targets.iter().fold((usize::MAX, usize::MAX), |(mr, mc), (r, c, _)| (mr.min(*r), mc.min(*c)));
    let last = targets.iter().fold((0, 0), |(mr, mc), (r, c, _)| (mr.max(*r), mc.max(*c)));
    let (updates, as_text) = match encode_updates(grid.query.encoding, updates) {
        Ok(u) => u,
        Err(e) => {
            app.show_error(tr("Paste"), e);
            return;
        }
    };
    db.arm_undo(tr("Paste"));
    match db.update_cells_as(&schema, &name, &keys, &updates, as_text) {
        Ok(n) => {
            grid.reload(db);
            // Select the pasted block.
            if !targets.is_empty() {
                grid.anchor = Some(first);
                grid.cursor = Some(last);
            }
            app.status = trf!("{n} cell(s) pasted.", n);
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        }
        Err(e) => app.show_error(tr("Paste"), e.to_string()),
    }
}

/// Browse the record that a foreign key value refers to: the referenced
/// table, filtered on the referenced column.
pub(super) fn jump_to_foreign_key(app: &mut App, row: usize, col: usize) {
    let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) else { return };
    let (Some(schema), Some(table), Some(column)) = (grid.query.schema_name().map(str::to_owned), grid.query.table_name().map(str::to_owned), grid.columns.get(col).cloned()) else {
        return;
    };
    let Some(value) = grid.value_at(db, row, col) else { return };
    if value == Value::Null {
        app.status = tr("The foreign key is NULL; there is no referenced record.").into();
        return;
    }
    let fks = db.foreign_keys(&schema, &table).unwrap_or_default();
    let Some((_, target, to)) = fks.into_iter().find(|(from, _, _)| from.eq_ignore_ascii_case(&column)) else { return };
    // Foreign keys refer to tables of the same database.
    let target = if schema == "main" { target } else { format!("{schema}.{target}") };
    // Without a column name the key refers to the primary key.
    let target_column = to.or_else(|| app.schema.table(&target).and_then(|t| t.columns.iter().find(|c| c.pk == 1)).map(|c| c.name.clone()));
    let Some(target_column) = target_column else {
        app.show_error(tr("Jump to referenced record"), trf!("The table '{target}' has no primary key to look up.", target));
        return;
    };
    if app.schema.table(&target).is_none() {
        app.show_error(tr("Jump to referenced record"), trf!("The referenced table '{target}' does not exist.", target));
        return;
    }
    let filter = match &value {
        Value::Integer(i) => format!("={i}"),
        Value::Real(f) => format!("={}", crate::sql::real_text(*f)),
        // Quoted, so text that looks like a number is compared as text.
        v => format!("={}", crate::sql::quote_literal(&crate::sql::value_to_text(v))),
    };
    app.browse_table(&target);
    let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) else { return };
    if let Some(idx) = grid.columns.iter().position(|c| c.eq_ignore_ascii_case(&target_column)) {
        grid.clear_filters();
        grid.query.filters[idx] = filter;
        grid.reload(db);
        if grid.total_rows > 0 {
            grid.select_cell(0, idx);
        }
        app.status = trf!("Showing the record of '{target}' referenced by '{column}'.", target, column);
    }
}

fn duplicate_current(app: &mut App) {
    let (Some(db), Some(grid)) = (app.db.as_mut(), app.browse.grid.as_mut()) else { return };
    let crate::db::DataSource::Table { schema, name, key_columns: Some(keys), .. } = grid.query.source.clone() else { return };
    let Some((row, _)) = grid.cursor else { return };
    let Some(key) = grid.row(db, row).map(|r| r.key.clone()) else { return };
    db.arm_undo(tr("Duplicate Record"));
    match db.duplicate_row(&schema, &name, &keys, &key) {
        Ok(()) => {
            grid.reload(db);
            app.status = tr("Record duplicated.").into();
        }
        Err(e) => app.show_error(tr("Duplicate Record"), e.to_string()),
    }
}

fn delete_selected(app: &mut App) {
    let (Some(db), Some(grid)) = (app.db.as_mut(), app.browse.grid.as_mut()) else { return };
    let crate::db::DataSource::Table { schema, name, key_columns: Some(keys), .. } = grid.query.source.clone() else { return };
    let selected = grid.selected_keys(db);
    if selected.is_empty() {
        return;
    }
    db.arm_undo(tr("Delete Record"));
    match db.delete_rows(&schema, &name, &keys, &selected) {
        Ok(n) => {
            grid.reload(db);
            app.status = trf!("{n} record(s) deleted.", n);
        }
        Err(e) => app.show_error(tr("Delete Record"), e.to_string()),
    }
}

pub(super) fn new_record(app: &mut App) {
    let (Some(db), Some(grid)) = (app.db.as_mut(), app.browse.grid.as_mut()) else { return };
    let (Some(schema), Some(name)) = (grid.query.schema_name().map(str::to_owned), grid.query.table_name().map(str::to_owned)) else { return };
    db.arm_undo(tr("New Record"));
    match db.insert_default_row(&schema, &name) {
        Ok(key) => {
            grid.reload(db);
            // Select the new row where the current filters and sort order
            // put it. If the filters hide it, clear them so it is shown.
            let mut position = db.row_position(&grid.query, &grid.columns, &key).ok().flatten();
            let mut status = tr("New record inserted.").to_owned();
            if position.is_none() && !key.is_empty() && grid.has_filters() {
                grid.clear_filters();
                grid.reload(db);
                position = db.row_position(&grid.query, &grid.columns, &key).ok().flatten();
                status = tr("New record inserted. The filters were cleared to show it.").into();
            }
            // Without a known key the new row is usually the last one.
            let row = position.or_else(|| grid.total_rows.checked_sub(1));
            if let Some(row) = row {
                let col = grid.visible_columns().first().copied().unwrap_or(0);
                grid.select_cell(row, col);
                grid.focus();
            }
            app.status = status;
            app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
        }
        Err(e) => app.show_error(
            tr("New Record"),
            trf!("Could not insert a new record:\n{e}\n\nA CHECK, UNIQUE or foreign key constraint may require values that cannot be chosen automatically. Use Execute SQL to insert the record.", e),
        ),
    }
}

/// Open the file of the database again, with its attached databases and the
/// table shown.
fn reopen(app: &mut App, read_only: bool) {
    let Some(path) = app.db.as_ref().map(|db| db.path().to_path_buf()) else { return };
    let attached: Vec<(String, String)> = app.schema.attached.iter().filter(|a| a.name != "temp" && !a.file.is_empty()).map(|a| (a.name.clone(), a.file.clone())).collect();
    let (table, project) = (app.browse.table.clone(), app.project_file.clone());
    app.open_path(&path, read_only);
    let Some(db) = app.db.as_mut() else { return };
    for (name, file) in &attached {
        let _ = db.attach(std::path::Path::new(file), name);
    }
    app.project_file = project;
    app.reload_schema();
    if let Some(t) = table.filter(|t| app.schema.find(t).is_some()) {
        app.browse.set_table(app.db.as_ref(), &app.schema, &t, app.settings.prefetch_size);
    }
}

/// Why the data shown in Browse Data cannot be changed.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum ReadOnlyReason {
    /// The user opened the database read-only.
    Opened,
    /// The file cannot be written to: its path, and whether it is the main
    /// database.
    File(String, bool),
    /// A view; `true` if it has INSTEAD OF triggers and can be unlocked.
    View(bool),
}

impl ReadOnlyReason {
    pub(super) fn text(&self) -> String {
        match self {
            ReadOnlyReason::Opened => tr("The database was opened read-only, so its data cannot be changed.").into(),
            ReadOnlyReason::File(path, _) => trf!("The file {path} cannot be written to, so its data cannot be changed. Check its permissions and open it again.", path),
            ReadOnlyReason::View(false) => tr("This is a view: it shows data of tables and cannot be changed here. Change the data in its tables.").into(),
            ReadOnlyReason::View(true) => trf!("This is a view. To change its data, right-click the name of a column that identifies the rows and choose \"{item}\".", item = tr("Unlock view editing")),
        }
    }
}

/// The data of this table or view cannot be changed (as it is now).
fn is_locked(app: &App, object: &crate::db::SchemaObject) -> bool {
    let Some(db) = &app.db else { return false };
    db.is_schema_read_only(&object.schema) || (object.kind == ObjectKind::View && !app.browse.unlocked.contains_key(&object.qualified_name()))
}

/// Why the data shown cannot be changed, or `None` if it can.
pub(super) fn read_only_reason(app: &App) -> Option<ReadOnlyReason> {
    let (db, grid) = (app.db.as_ref()?, app.browse.grid.as_ref()?);
    if grid.is_editable() {
        return None;
    }
    if db.was_opened_read_only() {
        return Some(ReadOnlyReason::Opened);
    }
    let object = app.schema.find(app.browse.table.as_deref()?)?;
    if db.is_schema_read_only(&object.schema) {
        let attached = app.schema.attached.iter().find(|a| a.name == object.schema);
        return Some(ReadOnlyReason::File(attached.map_or_else(|| db.path().display().to_string(), |a| a.file.clone()), attached.is_none()));
    }
    let can_unlock = app.schema.all_objects().any(|o| {
        o.kind == ObjectKind::Trigger && o.schema == object.schema && o.table.eq_ignore_ascii_case(&object.name) && o.sql.as_deref().is_some_and(|s| s.to_ascii_uppercase().contains("INSTEAD"))
    });
    Some(ReadOnlyReason::View(can_unlock))
}

/// How long the notice is highlighted after an attempt to change the data.
const NOTICE_FLASH: std::time::Duration = std::time::Duration::from_millis(1500);

/// The notice above read-only data: that it cannot be changed, why, and what
/// to do about it.
fn read_only_notice(app: &mut App, ui: &mut egui::Ui) {
    let Some(reason) = read_only_reason(app) else {
        app.browse.edit_refused = None;
        return;
    };
    if app.hide_read_only_notice {
        return;
    }
    let flash = app.browse.edit_refused.is_some_and(|t| t.elapsed() < NOTICE_FLASH);
    if flash {
        ui.ctx().request_repaint_after(NOTICE_FLASH);
    }
    let (fill, text) = super::theme::notice_colors(ui.visuals().dark_mode, flash);
    let (mut edit, mut save_as) = (false, false);
    let mut close = false;
    egui::Frame::new().fill(fill).corner_radius(4.0).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.add(icons::image(ui.ctx(), Icon::Lock));
            ui.label(RichText::new(tr("Read only")).strong().color(text));
            ui.label(RichText::new(reason.text()).color(text));
            if reason == ReadOnlyReason::Opened {
                edit = ui.button(tr("Open for Editing")).on_hover_text(tr("Open the database again so that its data can be changed")).clicked();
            }
            if matches!(reason, ReadOnlyReason::File(_, true)) {
                save_as = ui.button(tr("Save Database As…")).on_hover_text(tr("Write a copy of the database to a new file and continue with it")).clicked();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.add(egui::Button::new(RichText::new("✖").color(text)).frame(false)).on_hover_text(tr("Hide this notice; click the lock next to the table to show it again")).clicked();
            });
        });
    });
    ui.add_space(2.0);
    app.hide_read_only_notice = close;
    if edit {
        reopen(app, false);
    } else if save_as {
        app.request(super::PendingAction::SaveDatabaseAs);
    }
}

/// Refresh: read the schema and the data of the shown table again (F5,
/// Ctrl+R, Ctrl+Enter), so that tables and columns that another
/// program added, changed or dropped are shown.
pub fn refresh(app: &mut App) {
    // Another program replaced the file: open the new one,
    // unless there are changes that would be lost.
    if let Some(db) = app.db.as_ref().filter(|d| d.file_was_replaced() && !d.is_dirty()) {
        let read_only = db.was_opened_read_only();
        reopen(app, read_only);
        app.status = tr("The database file was replaced by another program; it was opened again.").into();
        return;
    }
    if app.db.is_some() {
        app.reload_schema();
    }
    app.browse.reload(app.db.as_ref(), &app.schema, app.settings.prefetch_size);
}

/// Show the previous or next table of the table selector (Ctrl+PageUp,
/// Ctrl+PageDown).
pub fn step_table(app: &mut App, forward: bool) {
    let names: Vec<String> = app.schema.browsable().map(|o| o.name.clone()).collect();
    if names.is_empty() {
        return;
    }
    let current = app.browse.table.as_ref().and_then(|t| names.iter().position(|n| n == t));
    let next = match (current, forward) {
        (Some(i), true) => (i + 1) % names.len(),
        (Some(i), false) => (i + names.len() - 1) % names.len(),
        (None, _) => 0,
    };
    app.browse_table(&names[next]);
    if let Some(grid) = app.browse.grid.as_mut() {
        grid.focus();
    }
}

/// Export the filtered and sorted data of the shown table (Save Table As…).
fn export_shown(app: &mut App, kind: dialogs::ExportKind) {
    if let (Some(grid), Some(table)) = (&app.browse.grid, &app.browse.table) {
        let name = table.rsplit('.').next().unwrap_or(table);
        app.dialog = Some(dialogs::Dialog::Export(dialogs::Export::for_query_as(grid.query.clone(), kind, name)));
    }
}

/// The Browse Data toolbar, on the row of the table
/// selector, with the "Filter on every column" box at its right end.
fn toolbar(app: &mut App, ui: &mut egui::Ui) -> Option<String> {
    let names: Vec<(ObjectKind, String, bool)> = app.schema.browsable().map(|o| (o.kind, o.name.clone(), is_locked(app, o))).collect();
    let editable = app.browse.grid.as_ref().is_some_and(DataGrid::is_editable);
    let has_grid = app.browse.grid.is_some();
    let has_selection = app.browse.grid.as_ref().is_some_and(|g| g.selection().is_some());
    let (has_filters, has_sort) = app.browse.grid.as_ref().map(|g| (g.has_filters(), !g.query.sort.is_empty())).unwrap_or((false, false));
    // Why the disabled buttons cannot be used.
    let read_only = read_only_reason(app).map(|r| r.text()).unwrap_or_default();
    let mut chosen: Option<String> = None;
    // The table band: which table and how its rows are filtered and sorted.
    // Each band wraps inside its own frame when the window is narrow, so
    // its buttons stay together.
    super::tabs::band(ui, super::tabs::Band::Table, |ui| {
        ui.label(tr("Table:"));
        let current = app.browse.table.clone().unwrap_or_default();
        egui::ComboBox::from_id_salt("browse_table")
            .width(220.0)
            // Tall enough to see many tables at once (the default is 200).
            .height(300.0)
            .selected_text(&current)
            .show_ui(ui, |ui| {
                for (kind, name, locked) in &names {
                    let icon = icons::image(ui.ctx(), super::structure::kind_icon(*kind));
                    let mut entry = egui::Atoms::new((icon, name.as_str()));
                    if *locked {
                        // At the right end, so that the locks are in line.
                        entry.push_right(egui::Atom::grow());
                        entry.push_right(icons::image_sized(ui.ctx(), Icon::Lock, 14.0));
                    }
                    if ui.selectable_label(*name == current, entry).clicked() {
                        chosen = Some(name.clone());
                    }
                }
            })
            .response
            .on_hover_text(tr("Table or view whose data is shown"));
        if !read_only.is_empty() {
            // The lock: why the data cannot be changed, also when the notice
            // was closed.
            if ui.add(icons::icon_button(ui.ctx(), Icon::Lock)).on_hover_text(&read_only).clicked() {
                app.hide_read_only_notice = !app.hide_read_only_notice;
            }
        }
        ui.separator();
        if ui.add(icons::icon_button(ui.ctx(), Icon::NewBrowser)).on_hover_text(tr("Open a new data browser for another table")).clicked() {
            app.new_data_browser();
        }
        if ui.add(icons::icon_button(ui.ctx(), Icon::Refresh)).on_hover_text(tr("Refresh the data in the selected table (F5, Ctrl+R)")).clicked() {
            refresh(app);
        }
        if ui.add_enabled(has_filters, icons::button(ui.ctx(), crate::config::ToolbarArea::Browse, Icon::ClearFilters, tr("Clear Filters"))).on_hover_text(tr("Clear all filters")).clicked() && let Some(grid) = app.browse.grid.as_mut() {
            grid.clear_filters();
            reload_changed_query(app);
        }
        if ui.add_enabled(has_sort, icons::button(ui.ctx(), crate::config::ToolbarArea::Browse, Icon::ClearSorting, tr("Clear Sorting"))).on_hover_text(tr("Show the rows in their stored order again")).clicked() && let Some(grid) = app.browse.grid.as_mut() {
            grid.query.sort.clear();
            reload_changed_query(app);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(grid) = app.browse.grid.as_mut() {
                let (resp, cleared) = super::grid::clearable_text_edit(ui, &mut grid.query.global_filter, tr("Filter on every column"), 160.0);
                let resp = resp.on_hover_text(format!("{}\n\n{}", tr("Show only rows where any column matches:"), tr(super::grid::FILTER_HELP)));
                if resp.changed() || cleared {
                    reload_changed_query(app);
                }
            }
        });
    });
    // The action band: saving, records, formats and searching.
    super::tabs::band(ui, super::tabs::Band::Actions, |ui| {
        super::keep_on_one_line(ui, tr("Save Table As…"), 0.0);
        ui.add_enabled_ui(has_grid, |ui| {
            ui.menu_image_text_button(icons::image(ui.ctx(), Icon::SaveTable), tr("Save Table As…"), |ui| {
                if ui.button(tr("Export to CSV")).on_hover_text(tr("Save the rows that pass the filters as CSV")).clicked() {
                    export_shown(app, dialogs::ExportKind::Csv);
                }
                if ui.button(tr("Export to JSON")).on_hover_text(tr("Save the rows that pass the filters as JSON")).clicked() {
                    export_shown(app, dialogs::ExportKind::Json);
                }
                if ui.button(tr("Save as view")).on_hover_text(tr("Create a view with the filters, sorting and display formats shown here")).clicked() && let Some(grid) = &app.browse.grid {
                    app.dialog = Some(dialogs::Dialog::SaveView(dialogs::SaveView::new(grid.query.view_select(&grid.columns))));
                }
            })
            .response
            .on_hover_text(tr("Save the table as it is shown now"));
            if ui.add(icons::icon_button(ui.ctx(), Icon::Print)).on_hover_text(tr("Print currently browsed table data (Ctrl+P)")).clicked() {
                app.print();
            }
        });
        ui.separator();
        if ui.add_enabled(editable, icons::button(ui.ctx(), crate::config::ToolbarArea::Browse, Icon::NewRecord, tr("New Record"))).on_hover_text(tr("Add a row to the table shown")).on_disabled_hover_text(&read_only).clicked() {
            new_record(app);
        }
        ui.add_enabled_ui(editable, |ui| {
            ui.menu_button("⏷", |ui| {
                if ui.button(tr("New Record")).on_hover_text(tr("Add a row with the default values to the table shown")).clicked() {
                    new_record(app);
                }
                if ui.button(tr("Insert Values…")).on_hover_text(tr("Type the values of a new row in a dialog")).clicked() && let Some(t) = app.browse.table.as_deref().and_then(|t| app.schema.table(t)) {
                    app.dialog = Some(dialogs::Dialog::InsertValues(dialogs::InsertValues::new(t, app.db.as_ref())));
                }
            });
        });
        if ui.add_enabled(editable && has_selection, icons::button(ui.ctx(), crate::config::ToolbarArea::Browse, Icon::DeleteRecord, tr("Delete Record"))).on_hover_text(tr("Delete the selected record(s)")).on_disabled_hover_text(if editable { tr("Delete the selected record(s)") } else { &read_only }).clicked() {
            delete_selected(app);
        }
        ui.separator();
        ui.toggle_value(&mut app.browse.show_format_toolbar, tr("Format"))
            .on_hover_text(tr("Show the Format toolbar: font, colours and alignment of the selected columns, display and conditional formats"));
        if ui.add_enabled(has_grid, icons::icon_button(ui.ctx(), Icon::Find)).on_hover_text(tr("Find in cells (Ctrl+F)")).clicked() {
            open_find(app, false);
        }
        if ui.add_enabled(editable, icons::button(ui.ctx(), crate::config::ToolbarArea::Browse, Icon::Replace, tr("Replace"))).on_hover_text(tr("Replace text in cells (Ctrl+H)")).on_disabled_hover_text(&read_only).clicked() {
            open_find(app, true);
        }
        if ui.add_enabled(has_grid, icons::button(ui.ctx(), crate::config::ToolbarArea::Browse, Icon::FindColumn, tr("Find Column"))).on_hover_text(tr("Find a column by its name (Ctrl+Shift+F)")).clicked() {
            open_find_column(app);
        }
    });
    chosen
}


pub fn show(app: &mut App, ui: &mut egui::Ui) {
    if app.db.is_none() {
        ui.centered_and_justified(|ui| ui.label(RichText::new(tr("No database opened.")).weak()));
        return;
    }
    browser_tabs(app, ui);
    let chosen = toolbar(app, ui);
    if app.browse.show_format_toolbar {
        format_toolbar(app, ui);
    }
    read_only_notice(app, ui);
    if let Some(name) = chosen {
        app.browse.set_table(app.db.as_ref(), &app.schema, &name, app.settings.prefetch_size);
        app.docks.cell.clear();
    }

    // Below the grid: the find bar, the column search and the record
    // navigation (scroll buttons and "Go to").
    let mut goto: Option<usize> = None;
    egui::Panel::bottom("browse_nav").show(ui, |ui| {
        if app.browse.find.open {
            find_bar(app, ui);
            ui.separator();
        }
        if app.browse.find_column.open {
            find_column_bar(app, ui);
            ui.separator();
        }
        ui.horizontal(|ui| {
            if let Some(grid) = &app.browse.grid {
                let total = grid.total_rows;
                let (first, last) = grid.visible_rows;
                if ui.button("⏮").on_hover_text(tr("Scroll to the beginning")).clicked() {
                    goto = Some(0);
                }
                if ui.button("⏴").on_hover_text(tr("Go up one page")).clicked() {
                    goto = Some(first.saturating_sub(last.saturating_sub(first)));
                }
                let (first, last) = (first + 1, (last + 1).min(total));
                if total == 0 {
                    ui.label(tr("0 – 0 of 0"));
                } else if grid.row_count == super::grid::RowCount::Partial {
                    // The count is still running.
                    ui.label(trf!("{first} – {last} of ≥ {total}", first, last, total)).on_hover_text(tr("determining row count…"));
                } else {
                    ui.label(trf!("{first} – {last} of {total}", first, last, total));
                }
                if ui.button("⏵").on_hover_text(tr("Go down one page")).clicked() {
                    goto = Some(last + (last - first.min(last)));
                }
                if ui.button("⏭").on_hover_text(tr("Go to the last row")).clicked() {
                    goto = Some(total.saturating_sub(1));
                }
                ui.separator();
                let mut go = ui.button(tr("Go to:")).on_hover_text(tr("Click here to jump to the specified record")).clicked();
                let resp = ui.add(egui::TextEdit::singleline(&mut app.browse.goto_text).hint_text("1").desired_width(80.0))
                    .on_hover_text(tr("Row number to go to"));
                go |= resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if go && let Ok(n) = app.browse.goto_text.trim().parse::<usize>() {
                    goto = Some(n.saturating_sub(1));
                }
            }
        });
    });
    if app.running.is_some() {
        // A long search took the database; its progress is shown from the
        // next frame on.
        return;
    }
    if let (Some(row), Some(grid)) = (goto, app.browse.grid.as_mut()) {
        if row + 1 >= grid.total_rows && let Some(db) = app.db.as_ref() {
            grid.complete_count(db);
        }
        if grid.total_rows > 0 {
            let col = grid.cursor.map(|(_, c)| c).unwrap_or(0);
            grid.select_cell(row.min(grid.total_rows - 1), col);
        }
    }

    let events = match (app.db.as_ref(), app.browse.grid.as_mut()) {
        (Some(db), Some(grid)) => grid.show(ui, db, &super::grid::GridOptions::browse(&app.settings)),
        _ => {
            ui.label(RichText::new(tr("The database does not contain any tables or views.")).weak());
            Vec::new()
        }
    };
    handle_events(app, events);
}

/// Header context menu: Edit Display Format…
fn open_display_format(app: &mut App, col: usize) {
    let Some(grid) = app.browse.grid.as_ref() else { return };
    let (Some(name), Some(format)) = (grid.columns.get(col), grid.formats.get(col)) else { return };
    app.dialog = Some(dialogs::Dialog::DisplayFormat(dialogs::DisplayFormatDialog::new(col, name, format.display.clone())));
}

/// Header context menu: Edit Conditional Formats…
fn open_conditional_formats(app: &mut App, col: usize) {
    let Some(grid) = app.browse.grid.as_ref() else { return };
    let (Some(name), Some(format)) = (grid.columns.get(col), grid.formats.get(col)) else { return };
    app.dialog = Some(dialogs::Dialog::ConditionalFormats(dialogs::ConditionalFormatsDialog::new(col, name, format.conditions.clone())));
}

/// Change the formats of a column of the Browse Data grid and show the
/// data again.
pub(super) fn set_column_format(app: &mut App, col: usize, change: impl FnOnce(&mut super::format::ColumnFormat)) {
    let (Some(db), Some(grid)) = (app.db.as_ref(), app.browse.grid.as_mut()) else { return };
    let Some(format) = grid.formats.get_mut(col) else { return };
    change(format);
    grid.apply_formats();
    grid.reload(db);
    app.docks.cell.load_from_browse(app.db.as_ref(), &mut app.browse.grid);
}

/// Ctrl+B / Ctrl+U: switch bold or underline for the columns of the
/// selection.
pub fn toggle_bold_underline(app: &mut App, bold: bool) {
    let Some(grid) = app.browse.grid.as_ref().filter(|g| g.query.table_name().is_some()) else { return };
    let Some((_, cols)) = grid.selection() else { return };
    let cols: Vec<usize> = cols.collect();
    let on = !cols.iter().all(|c| grid.formats.get(*c).is_some_and(|f| if bold { f.style.bold } else { f.style.underline }));
    for c in cols {
        set_column_format(app, c, |f| if bold { f.style.bold = on } else { f.style.underline = on });
    }
}

/// The Format toolbar: the default style of the columns of the
/// selection, and the format dialogs for the current column.
fn format_toolbar(app: &mut App, ui: &mut egui::Ui) {
    use super::format::CellStyle;
    let Some(grid) = app.browse.grid.as_ref() else { return };
    let cols: Vec<usize> = match grid.selection() {
        Some((_, cols)) => cols.filter(|c| !grid.hidden.get(*c).copied().unwrap_or(false)).collect(),
        None => Vec::new(),
    };
    let current = grid.cursor.map(|(_, c)| c);
    let enabled = !cols.is_empty() && grid.query.table_name().is_some();
    let mut style: CellStyle = cols.first().and_then(|c| grid.formats.get(*c)).map(|f| f.style.clone()).unwrap_or_default();
    let before = style.clone();
    let mut clear = false;
    let mut open: Option<GridEvent> = None;
    super::tabs::band(ui, super::tabs::Band::Format, |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            // One wrapping row for all controls: a second block in a
            // wrapping row would get only the space left at its end.
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr("Format:")).strong());
                ui.toggle_value(&mut style.bold, RichText::new(tr("B")).strong()).on_hover_text(tr("Bold (Ctrl+B)"));
                ui.toggle_value(&mut style.italic, RichText::new(tr("I")).italics()).on_hover_text(tr("Italic"));
                ui.toggle_value(&mut style.underline, RichText::new(tr("U")).underline()).on_hover_text(tr("Underline (Ctrl+U)"));
                ui.separator();
                use super::format::HAlign;
                for (align, label, tip) in [
                    (HAlign::Left, "⇤", tr("Align Left")),
                    (HAlign::Center, "↔", tr("Center Horizontally")),
                    (HAlign::Right, "⇥", tr("Align Right")),
                    (HAlign::Justify, "☰", tr("Justify")),
                ] {
                    if ui.selectable_label(style.align == Some(align), label).on_hover_text(tip).clicked() {
                        // A second click returns to the alignment by data type.
                        style.align = if style.align == Some(align) { None } else { Some(align) };
                    }
                }
                ui.separator();
                ui.label(tr("Font:"));
                super::fonts::family_combo(ui, "format_toolbar_font", &mut style.font_family);
                ui.label(tr("Font size:"));
                dialogs::font_size_choice(ui, &mut style.font_size);
                ui.separator();
                ui.label(tr("Text colour:"));
                dialogs::optional_color(ui, &mut style.fg, egui::Color32::from_rgb(0xc0, 0x10, 0x10));
                ui.label(tr("Background:"));
                dialogs::optional_color(ui, &mut style.bg, egui::Color32::from_rgb(0xff, 0xf2, 0xb3));
                ui.separator();
                if ui.button(tr("Clear Format")).on_hover_text(tr("Remove the style, display format and conditional formats of the selected columns")).clicked() {
                    clear = true;
                }
                ui.separator();
                if ui.add_enabled(current.is_some(), egui::Button::new(tr("Display Format…"))).clicked() {
                    open = current.map(GridEvent::EditDisplayFormat);
                }
                if ui.add_enabled(current.is_some(), egui::Button::new(tr("Conditional Formats…"))).clicked() {
                    open = current.map(GridEvent::EditConditionalFormats);
                }
            });
        });
        if !enabled {
            ui.label(RichText::new(tr("Select cells to format their columns.")).weak());
        }
    });
    if clear {
        for c in &cols {
            set_column_format(app, *c, |f| *f = Default::default());
        }
    } else if style != before {
        // Only the property that was changed is set in every column.
        for c in &cols {
            let style = style.clone();
            let before = before.clone();
            set_column_format(app, *c, move |f| {
                let s = &mut f.style;
                if style.bold != before.bold {
                    s.bold = style.bold;
                }
                if style.italic != before.italic {
                    s.italic = style.italic;
                }
                if style.underline != before.underline {
                    s.underline = style.underline;
                }
                if style.align != before.align {
                    s.align = style.align;
                }
                if style.fg != before.fg {
                    s.fg = style.fg;
                }
                if style.bg != before.bg {
                    s.bg = style.bg;
                }
                if style.font_size != before.font_size {
                    s.font_size = style.font_size;
                }
                if style.font_family != before.font_family {
                    s.font_family = style.font_family.clone();
                }
            });
        }
    }
    match open {
        Some(GridEvent::EditDisplayFormat(c)) => open_display_format(app, c),
        Some(GridEvent::EditConditionalFormats(c)) => open_conditional_formats(app, c),
        _ => {}
    }
}

/// A value to write into a table shown in another text encoding (Set
/// Encoding): text is encoded and stored as TEXT with those bytes. Returns
/// the value and whether it must be stored with `as_text`.
fn encode_value(encoding: Option<TextEncoding>, value: Value) -> Result<(Value, bool), String> {
    match (encoding, value) {
        (Some(enc), Value::Text(t)) if enc != TextEncoding::Utf8 => {
            enc.encode(&t).map(|b| (Value::Blob(b), true)).map_err(|c| trf!("The character '{c}' cannot be stored in the encoding {encoding}.", c, encoding = enc.label()))
        }
        (_, v) => Ok((v, false)),
    }
}

type CellUpdates = Vec<(Vec<Value>, String, Value)>;

/// [`encode_value`] for several cells.
pub(super) fn encode_updates(encoding: Option<TextEncoding>, updates: CellUpdates) -> Result<(CellUpdates, bool), String> {
    let mut as_text = false;
    let mut out = Vec::with_capacity(updates.len());
    for (key, column, value) in updates {
        let (value, text) = encode_value(encoding, value)?;
        as_text |= text;
        out.push((key, column, value));
    }
    Ok((out, as_text))
}

/// A data browser title as shown: "&&" stands for "&" and a
/// single "&" (a keyboard shortcut marker) is not shown.
pub fn display_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut chars = title.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                chars.next();
                out.push('&');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The tabs of the data browsers, shown when there
/// is more than one or the one has been renamed.
fn browser_tabs(app: &mut App, ui: &mut egui::Ui) {
    let titles = app.data_browser_titles();
    if titles.len() < 2 && app.browse.custom_title.is_none() && app.renaming_browser.is_none() {
        return;
    }
    let several = titles.len() > 1;
    let mut switch = None;
    let mut close = None;
    let mut rename_start = None;
    let mut rename_done: Option<(usize, Option<String>)> = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, title) in titles.iter().enumerate() {
            if let Some((_, text)) = app.renaming_browser.as_mut().filter(|(r, _)| *r == i) {
                let edit = ui.add(egui::TextEdit::singleline(text).desired_width(140.0).id_salt(("rename_data_browser", i)));
                if !edit.has_focus() && !edit.lost_focus() {
                    edit.request_focus();
                }
                if ui.input(|inp| inp.key_pressed(egui::Key::Escape)) {
                    rename_done = Some((i, None));
                } else if edit.lost_focus() {
                    rename_done = Some((i, Some(text.clone())));
                }
                continue;
            }
            // One tab: the title and its close button (✖) inside it.
            let tab = super::tabs::tab(ui, title, i == app.active_browser, several.then_some(tr("Close this data browser")), egui::Sense::click());
            let resp = tab.response;
            if resp.clicked() {
                switch = Some(i);
            }
            if resp.double_clicked() {
                rename_start = Some(i);
            }
            if tab.close_clicked {
                close = Some(i);
            }
            resp.context_menu(|ui| {
                if ui.button(tr("Rename Data Browser")).on_hover_text(tr("Set a new name for the data browser. An empty name shows the table name again.")).clicked() {
                    rename_start = Some(i);
                }
                if ui.add_enabled(several, egui::Button::new(tr("Close Data Browser"))).clicked() {
                    close = Some(i);
                }
            });
        }
    });
    if let Some(i) = rename_start {
        let current = app.data_browser_title(i).unwrap_or_else(|| titles[i].clone());
        app.renaming_browser = Some((i, current));
    }
    if let Some((i, title)) = rename_done {
        if let Some(title) = title {
            app.rename_data_browser(i, &title);
        }
        app.renaming_browser = None;
    }
    if let Some(i) = switch {
        app.switch_data_browser(i);
    }
    if let Some(i) = close {
        app.close_data_browser(i);
    }
}
