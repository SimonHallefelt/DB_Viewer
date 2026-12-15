//! "Execute SQL" tab: multiple SQL editor tabs with syntax highlighting and
//! line numbers, a result grid and a message pane.

use crate::i18n::tr;
use crate::trf;
use super::grid::{DataGrid, GridEvent};
use super::icons::{self, Icon};
use super::{dialogs, theme, App};
use crate::db::{DataQuery, DataSource, Database, StatementOutcome};
use crate::sql::{self, TokenKind};
use eframe::egui::{self, text::LayoutJob, Color32, FontId, RichText, TextFormat};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Instant;
use crate::config::{IdentifierQuotes, WrapLines};

/// Rows collected for statements whose results cannot be paged lazily.
const MAX_STATIC_ROWS: usize = 100_000;
/// Files larger than this are not loaded into the editor.
const MAX_SQL_FILE: u64 = 64 * 1024 * 1024;
/// Texts larger than this are shown without syntax highlighting.
const MAX_HIGHLIGHT_LEN: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecMode {
    /// The whole editor, or the selection if there is one.
    All,
    /// Only the statement under the cursor.
    CurrentStatement,
}

pub struct SqlTab {
    id: u64,
    title: String,
    pub text: String,
    file: Option<PathBuf>,
    /// Modification time of `file` when it was read or written, to notice
    /// changes by other programs.
    file_mtime: Option<std::time::SystemTime>,
    /// "Yes to All" (`Some(true)`: reload without asking) or "No to All"
    /// (`Some(false)`: ignore changes) for this file; saving asks again.
    follow: Option<bool>,
    pub(super) modified: bool,
    /// Byte range of the error of the last run (error indicator).
    error_range: Option<(usize, usize)>,
    /// SQLite documentation of the statement that failed.
    help_url: Option<String>,
    grid: Option<DataGrid>,
    message: String,
    message_is_error: bool,
}

/// The find bar (Ctrl+F) and the Find and Replace dialog (Ctrl+H) of the
/// SQL editor, which share the search text and options.
#[derive(Default)]
pub struct FindBar {
    /// The find bar is shown.
    pub open: bool,
    /// The Find and Replace dialog is shown.
    pub dialog: bool,
    /// Find and Replace: Find Next and Replace search backwards.
    backwards: bool,
    query: String,
    replacement: String,
    case_sensitive: bool,
    /// Match only whole words.
    whole_words: bool,
    /// The query is a regular expression.
    regex: bool,
    /// Wrap around turned off: the search stops at the end (or the start)
    /// of the text instead of continuing from the other end.
    no_wrap: bool,
    /// Find All: the matches marked in a tab (tab id, byte ranges).
    marked: Option<(u64, Vec<(usize, usize)>)>,
    /// Selection only: search and replace in this part of a tab (tab id,
    /// byte range), taken from the selection when the option is checked.
    in_selection: Option<(u64, usize, usize)>,
    message: String,
    /// Move the keyboard focus to the search box in the next frame.
    focus_query: bool,
}

impl FindBar {
    /// The regular expression for Whole Words or Regular Expression, or
    /// `None` for a plain text search.
    fn pattern(&self) -> Option<Result<regex::Regex, String>> {
        if !self.whole_words && !self.regex {
            return None;
        }
        let mut pattern = if self.regex { self.query.clone() } else { regex::escape(&self.query) };
        if self.whole_words {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        Some(
            regex::RegexBuilder::new(&pattern)
                .case_insensitive(!self.case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| trf!("Invalid regular expression: {e}", e)),
        )
    }
}

/// Find the next (or previous) match of `re` from byte `from`, wrapping
/// around. Empty matches are skipped.
pub fn find_regex(text: &str, re: &regex::Regex, from: usize, forward: bool) -> Option<(usize, usize)> {
    let matches: Vec<(usize, usize)> = re.find_iter(text).filter(|m| !m.is_empty()).map(|m| (m.start(), m.end())).collect();
    if forward {
        matches.iter().find(|m| m.0 >= from).or(matches.first()).copied()
    } else {
        matches.iter().rev().find(|m| m.0 < from).or(matches.last()).copied()
    }
}

pub struct ExecuteState {
    tabs: Vec<SqlTab>,
    current: usize,
    next_id: u64,
    pub find: FindBar,
    /// Select this byte range in the editor of the given tab in the next
    /// frame (found text, error position).
    pending_select: Option<(u64, usize, usize)>,
    /// The open auto-completion popup.
    completion: Option<Completion>,
    /// Rename Tab: (tab id, new title) while the title is being edited.
    renaming: Option<(u64, String)>,
    /// When the SQL files were last checked for changes on disk.
    last_file_check: Option<Instant>,
}

/// Auto-completion popup of the SQL editor.
struct Completion {
    tab_id: u64,
    /// Byte range of the word being completed.
    start: usize,
    cursor: usize,
    items: Vec<String>,
    selected: usize,
    /// Screen position of the popup and its rectangle in the last frame.
    pos: Option<egui::Pos2>,
    rect: Option<egui::Rect>,
}

/// The modification time of a file, if it can be read.
fn file_mtime(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Put the editor's cursor (or selection) at the byte range `a..b`.
fn set_editor_cursor(ctx: &egui::Context, editor_id: egui::Id, text: &str, a: usize, b: usize) {
    let mut state = egui::text_edit::TextEditState::load(ctx, editor_id).unwrap_or_default();
    let (ca, cb) = (text[..a.min(text.len())].chars().count(), text[..b.min(text.len())].chars().count());
    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(ca), egui::text::CCursor::new(cb))));
    state.store(ctx, editor_id);
    ctx.memory_mut(|m| m.request_focus(editor_id));
}

/// Replace the word being completed with `item` and move the cursor
/// after it.
fn accept_completion(ctx: &egui::Context, editor_id: egui::Id, tab: &mut SqlTab, c: &Completion, item: &str) {
    if c.start <= c.cursor && c.cursor <= tab.text.len() && tab.text.is_char_boundary(c.start) && tab.text.is_char_boundary(c.cursor) {
        tab.text.replace_range(c.start..c.cursor, item);
        tab.modified = true;
        let end = c.start + item.len();
        set_editor_cursor(ctx, editor_id, &tab.text, end, end);
    }
}

impl ExecuteState {
    pub fn new() -> Self {
        let mut s = ExecuteState {
            tabs: Vec::new(),
            current: 0,
            next_id: 1,
            find: FindBar::default(),
            pending_select: None,
            completion: None,
            renaming: None,
            last_file_check: None,
        };
        s.new_tab();
        s
    }

    pub fn new_tab(&mut self) {
        let title = format!("SQL {}", self.next_id);
        self.new_tab_with(&title, "");
    }

    pub fn new_tab_with(&mut self, title: &str, text: &str) {
        self.tabs.push(SqlTab {
            id: self.next_id,
            title: title.to_owned(),
            text: text.to_owned(),
            file: None,
            file_mtime: None,
            follow: None,
            modified: false,
            error_range: None,
            help_url: None,
            grid: None,
            message: String::new(),
            message_is_error: false,
        });
        self.next_id += 1;
        self.current = self.tabs.len() - 1;
    }

    /// The number of SQL tabs.
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Index of the shown tab.
    pub fn current_index(&self) -> usize {
        self.current
    }

    /// Index of the tab with this id.
    pub fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// Title, file and modified flag of a tab.
    pub fn tab_info(&self, index: usize) -> Option<(&str, Option<&Path>, bool)> {
        self.tabs.get(index).map(|t| (t.title.as_str(), t.file.as_deref(), t.modified))
    }

    /// Show the next or previous tab (Ctrl+Tab, Ctrl+PageDown, …).
    pub fn step_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        if n > 1 {
            self.current = if forward { (self.current + 1) % n } else { (self.current + n - 1) % n };
        }
    }

    /// Close a tab without asking. An empty tab is opened when it was the
    /// last one.
    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let id = self.tabs.remove(index).id;
        if self.completion.as_ref().is_some_and(|c| c.tab_id == id) {
            self.completion = None;
        }
        if self.tabs.is_empty() {
            self.new_tab();
        }
        if index < self.current || self.current >= self.tabs.len() {
            self.current = self.current.saturating_sub(1).min(self.tabs.len() - 1);
        }
    }

    /// Duplicate Tab: a new tab with the same SQL, named
    /// ("SQL 1 (1)", "SQL 1 (2)", …).
    pub fn duplicate_tab(&mut self, index: usize) {
        let Some(tab) = self.tabs.get(index) else { return };
        let (base, text) = (tab.title.clone(), tab.text.clone());
        let title = (1..).map(|i| format!("{base} ({i})")).find(|t| !self.tabs.iter().any(|tab| &tab.title == t)).unwrap_or(base);
        self.new_tab_with(&title, &text);
    }

    /// Move a tab to another position (drag and drop in the tab strip).
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let current_id = self.tabs[self.current].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.current = self.tab_index(current_id).unwrap_or(0);
    }

    /// Rename a tab.
    pub fn rename_tab(&mut self, index: usize, title: &str) {
        let title = title.trim();
        if let (Some(tab), false) = (self.tabs.get_mut(index), title.is_empty()) {
            tab.title = title.to_owned();
        }
    }

    /// Whether quitting should ask to save SQL tabs: SQL files with
    /// changes, or (with `unattached`) changed tabs that are not linked to
    /// a file and are kept only in a project.
    pub fn needs_saving(&self, unattached: bool) -> bool {
        self.tabs.iter().any(|t| t.modified && (t.file.is_some() || (unattached && !t.text.trim().is_empty())))
    }

    /// The tabs that are not linked to a file were saved in a project.
    pub fn mark_saved_in_project(&mut self) {
        for t in self.tabs.iter_mut().filter(|t| t.file.is_none()) {
            t.modified = false;
        }
    }

    /// Save a tab to the file it is linked to.
    pub fn save_tab(&mut self, index: usize) -> Result<(), String> {
        match self.tabs.get(index).and_then(|t| t.file.clone()) {
            Some(path) => self.save_tab_to(index, path),
            None => Ok(()),
        }
    }

    /// Save a tab to this file and link it to it.
    fn save_tab_to(&mut self, index: usize, path: PathBuf) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(index) else { return Ok(()) };
        crate::config::write_file_safely(&path, tab.text.as_bytes(), None).map_err(|e| trf!("Could not write '{path}':\n{e}", path = path.display(), e))?;
        tab.title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        tab.file_mtime = file_mtime(&path);
        tab.file = Some(path);
        tab.modified = false;
        tab.follow = None;
        Ok(())
    }

    /// Reload the file of a tab from disk.
    pub fn reload_file(&mut self, id: u64) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) else { return };
        let Some(path) = tab.file.clone() else { return };
        if let Ok(bytes) = std::fs::read(&path) {
            tab.text = String::from_utf8_lossy(&bytes).into_owned();
            tab.modified = false;
        }
        tab.file_mtime = file_mtime(&path);
    }

    /// Yes to All / No to All: reload (or ignore) later changes of this
    /// file without asking.
    pub fn set_follow(&mut self, id: u64, reload: bool) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.follow = Some(reload);
        }
    }

    /// Keep the changed text of a tab although its file changed on disk
    /// (the tab then counts as modified).
    pub fn ignore_file_change(&mut self, id: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.file_mtime = tab.file.as_deref().and_then(file_mtime);
            tab.modified = true;
        }
    }

    /// Whether any tab is linked to a file (which is then watched).
    pub fn has_files(&self) -> bool {
        self.tabs.iter().any(|t| t.file.is_some())
    }

    /// Look for SQL files that other programs changed (at most once a
    /// second). Unchanged tabs are reloaded at once; the id of a changed
    /// tab whose file changed too is returned, so the user can be asked.
    pub fn check_files(&mut self) -> Option<u64> {
        if self.last_file_check.is_some_and(|t| t.elapsed().as_secs_f32() < 1.0) {
            return None;
        }
        self.last_file_check = Some(Instant::now());
        let changed: Vec<(u64, bool, Option<bool>)> = self
            .tabs
            .iter()
            .filter(|t| t.file.as_deref().is_some_and(|f| t.file_mtime.is_some() && file_mtime(f).is_some_and(|m| Some(m) != t.file_mtime)))
            .map(|t| (t.id, t.modified, t.follow))
            .collect();
        let mut ask = None;
        for (id, modified, follow) in changed {
            if follow == Some(false) {
                self.ignore_file_change(id);
            } else if modified {
                // Even "Yes to All" asks when the tab has changes.
                ask = ask.or(Some(id));
            } else {
                self.reload_file(id);
            }
        }
        ask
    }

    /// The SQL tabs for a project file, and the current one.
    pub fn project_tabs(&self) -> (Vec<crate::project::SqlTabSettings>, usize) {
        let tabs = self
            .tabs
            .iter()
            .map(|t| crate::project::SqlTabSettings { name: t.title.clone(), text: t.text.clone(), file: t.file.clone() })
            .collect();
        (tabs, self.current)
    }

    /// Replace the SQL tabs with those of a project. Tabs linked to a file
    /// load it; nothing is executed.
    pub fn load_project_tabs(&mut self, tabs: &[crate::project::SqlTabSettings], current: usize, message: &mut Option<(String, String, bool)>) {
        self.tabs.clear();
        self.completion = None;
        self.pending_select = None;
        for t in tabs {
            match &t.file {
                Some(file) => {
                    self.new_tab_with(&t.name, "");
                    self.open_file(file, message);
                }
                None => self.new_tab_with(&t.name, &t.text),
            }
        }
        if self.tabs.is_empty() {
            self.new_tab();
        }
        self.current = current.min(self.tabs.len() - 1);
    }

    /// Save the SQL tabs that are linked to a file and were changed (Save
    /// All). Returns the number of files written.
    pub fn save_modified_files(&mut self) -> Result<usize, String> {
        let mut n = 0;
        for tab in self.tabs.iter_mut().filter(|t| t.modified) {
            if let Some(file) = &tab.file {
                crate::config::write_file_safely(file, tab.text.as_bytes(), None).map_err(|e| trf!("Could not save '{file}': {e}", file = file.display(), e))?;
                tab.file_mtime = file_mtime(file);
                tab.modified = false;
                n += 1;
            }
        }
        Ok(n)
    }

    /// The result grid of the current tab (Plot dock).
    pub fn current_grid(&self) -> Option<&DataGrid> {
        self.tabs.get(self.current).and_then(|t| t.grid.as_ref())
    }

    /// A plan that executes a large SQL file without loading it into the
    /// editor (Import Database from SQL file); the current tab shows the
    /// result.
    pub fn plan_file(&mut self, path: &Path) -> RunPlan {
        let tab = &mut self.tabs[self.current];
        tab.grid = None;
        tab.message = tr("Executing…").into();
        tab.message_is_error = false;
        let log_header = trf!("-- EXECUTING FILE '{file}'\n--", file = path.display());
        RunPlan { tab_id: tab.id, text: String::new(), statements: Vec::new(), log_header, commit_pending: false, file: Some(path.to_path_buf()) }
    }

    /// Whether a file is too large to be opened in the editor.
    pub fn too_large_for_editor(path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_SQL_FILE)
    }

    /// Show a message in the tab of a plan that is not run.
    pub fn set_message(&mut self, tab_id: u64, message: &str) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.message = message.to_owned();
            tab.message_is_error = true;
        }
    }

    pub fn clear_results(&mut self) {
        for tab in &mut self.tabs {
            tab.grid = None;
            tab.message.clear();
        }
    }

    /// Load an SQL file into a new tab (or the current one when it is empty).
    pub fn open_file(&mut self, path: &Path, message: &mut Option<(String, String, bool)>) {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_SQL_FILE {
            *message = Some((tr("Open SQL File").into(), trf!("The file is too large to be opened in the editor ({n} MiB).", n = size / 1024 / 1024), true));
            return;
        }
        match std::fs::read(path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "SQL".into());
                let reuse = self.tabs.get(self.current).is_some_and(|t| t.text.is_empty() && t.file.is_none());
                if reuse {
                    let tab = &mut self.tabs[self.current];
                    tab.title = title;
                    tab.text = text;
                } else {
                    self.new_tab_with(&title, &text);
                }
                let tab = &mut self.tabs[self.current];
                tab.file = Some(path.to_path_buf());
                tab.file_mtime = file_mtime(path);
                tab.modified = false;
            }
            Err(e) => *message = Some((tr("Open SQL File").into(), trf!("Could not read '{path}':\n{e}", path = path.display(), e), true)),
        }
    }

    /// Open the find bar (Ctrl+F) or the Find and Replace dialog (Ctrl+H).
    pub fn open_find(&mut self, replace: bool) {
        // One search at a time: the bar or the dialog.
        self.find.dialog = replace;
        self.find.open = !replace;
        self.find.focus_query = true;
        // Search for the selected text, like most editors.
        if let Some(tab) = self.tabs.get(self.current) && let Some((a, b)) = tab.pending_selection().filter(|(a, b)| a != b) {
            let selected = &tab.text[a..b];
            if !selected.contains('\n') {
                self.find.query = selected.to_owned();
            }
        }
    }

    /// Select the next (or previous) match after the current selection.
    pub fn find_next(&mut self, forward: bool) {
        let Some(tab) = self.tabs.get(self.current) else { return };
        if self.find.query.is_empty() {
            return;
        }
        let (a, b) = tab.pending_selection().unwrap_or((0, 0));
        let from = if forward { b } else { a };
        // Selection only: search the range and wrap around inside it.
        let (lo, hi) = self.search_range(tab);
        let part = &tab.text[lo..hi];
        let from = from.clamp(lo, hi) - lo;
        let found = match self.find.pattern() {
            None => find_text(part, &self.find.query, from, forward, self.find.case_sensitive),
            Some(Ok(re)) => find_regex(part, &re, from, forward),
            Some(Err(e)) => {
                self.find.message = e;
                return;
            }
        }
        .map(|(s, e)| (s + lo, e + lo));
        // Without Wrap around, a match on the other side of the cursor does
        // not count (Selection only always wraps inside the selection).
        let wrapped = |&(s, _): &(usize, usize)| if forward { s < from + lo } else { s >= from + lo };
        let found = found.filter(|m| !(self.find.no_wrap && self.find.in_selection.is_none() && wrapped(m)));
        match found {
            Some((s, e)) => {
                self.pending_select = Some((tab.id, s, e));
                self.find.message.clear();
            }
            None => self.find.message = tr("Not found").into(),
        }
    }

    /// Replace the current match and select the next one.
    fn replace_current(&mut self) {
        let pattern = self.find.pattern();
        let Some(tab) = self.tabs.get_mut(self.current) else { return };
        if let Some((a, b)) = tab.pending_selection() {
            let selected = &tab.text[a..b];
            let replacement = match &pattern {
                None => {
                    let same = if self.find.case_sensitive { selected == self.find.query } else { selected.to_lowercase() == self.find.query.to_lowercase() };
                    same.then(|| self.find.replacement.clone())
                }
                // The selection must be exactly one match.
                Some(Ok(re)) => re.find(selected).filter(|m| m.start() == 0 && m.end() == selected.len()).map(|_| {
                    if self.find.regex { re.replace(selected, self.find.replacement.as_str()).into_owned() } else { self.find.replacement.clone() }
                }),
                Some(Err(e)) => {
                    self.find.message = e.clone();
                    return;
                }
            };
            if let (false, Some(replacement)) = (a == b, replacement) {
                tab.text.replace_range(a..b, &replacement);
                tab.modified = true;
                // Continue searching after (or, backwards, before) the
                // replacement.
                let at = if self.find.backwards { a } else { a + replacement.len() };
                SELECTION.with(|s| *s.borrow_mut() = Some((tab.id, at, at)));
                self.pending_select = Some((tab.id, at, at));
            }
        }
        self.find_next(!self.find.backwards);
    }

    /// F3 / Shift+F3: the next match in the search direction or against it
    /// (the direction is backwards when the Find and Replace dialog says so).
    pub fn find_again(&mut self, reverse: bool) {
        let forward = !(self.find.dialog && self.find.backwards);
        self.find_next(forward != reverse);
    }

    /// The part of a tab that is searched: the Selection only range, or
    /// the whole text.
    fn search_range(&self, tab: &SqlTab) -> (usize, usize) {
        match self.find.in_selection {
            Some((id, a, b)) if id == tab.id && b <= tab.text.len() && tab.text.is_char_boundary(a) && tab.text.is_char_boundary(b) => (a, b),
            _ => (0, tab.text.len()),
        }
    }

    /// Selection only: take the editor's selection as the search range.
    pub fn set_selection_only(&mut self, on: bool) {
        self.find.in_selection = None;
        if !on {
            return;
        }
        if let Some(tab) = self.tabs.get(self.current) {
            match tab.pending_selection().filter(|(a, b)| a < b) {
                Some((a, b)) => self.find.in_selection = Some((tab.id, a, b)),
                None => self.find.message = tr("Select the text to search in first.").into(),
            }
        }
    }

    /// Find All: mark every match in the current tab.
    pub fn find_all(&mut self) {
        let Some(tab) = self.tabs.get(self.current) else { return };
        let (lo, hi) = self.search_range(tab);
        if self.find.query.is_empty() {
            self.find.marked = None;
            return;
        }
        let matches: Vec<(usize, usize)> = match self.find.pattern() {
            None => {
                let mut out = Vec::new();
                let mut from = 0;
                while let Some((a, b)) = find_text(&tab.text, &self.find.query, from, true, self.find.case_sensitive) {
                    if a < from || out.contains(&(a, b)) {
                        break;
                    }
                    out.push((a, b));
                    from = b;
                }
                out
            }
            Some(Ok(re)) => re.find_iter(&tab.text).filter(|m| !m.is_empty()).map(|m| (m.start(), m.end())).collect(),
            Some(Err(e)) => {
                self.find.message = e;
                return;
            }
        };
        let matches: Vec<(usize, usize)> = matches.into_iter().filter(|(a, b)| *a >= lo && *b <= hi).collect();
        self.find.message = trf!("{n} found", n = matches.len());
        self.find.marked = Some((tab.id, matches));
    }

    fn replace_all(&mut self) {
        let pattern = self.find.pattern();
        let Some(tab) = self.tabs.get(self.current) else { return };
        let (lo, hi) = self.search_range(tab);
        let Some(tab) = self.tabs.get_mut(self.current) else { return };
        let part = &tab.text[lo..hi];
        let replaced = match pattern {
            None => replace_all_text(part, &self.find.query, &self.find.replacement, self.find.case_sensitive),
            Some(Ok(re)) => {
                let n = re.find_iter(part).filter(|m| !m.is_empty()).count();
                let text = if self.find.regex {
                    re.replace_all(part, self.find.replacement.as_str()).into_owned()
                } else {
                    re.replace_all(part, regex::NoExpand(&self.find.replacement)).into_owned()
                };
                (text, n)
            }
            Some(Err(e)) => {
                self.find.message = e;
                return;
            }
        };
        let (text, n) = replaced;
        if n > 0 {
            let new_hi = lo + text.len();
            tab.text = format!("{}{text}{}", &tab.text[..lo], &tab.text[hi..]);
            tab.modified = true;
            // The range now ends after the replaced text.
            if let Some((_, _, b)) = self.find.in_selection.as_mut() {
                *b = new_hi;
            }
        }
        self.find.message = trf!("{n} replaced", n);
    }

    /// Identifier of the current tab (stable while the tab is open).
    pub fn current_tab_id(&self) -> u64 {
        self.tabs[self.current].id
    }

    /// The SQL of the current tab.
    pub fn current_text(&self) -> &str {
        &self.tabs[self.current].text
    }

    #[cfg(test)]
    pub fn completion_rect(&self) -> Option<egui::Rect> {
        self.completion.as_ref().and_then(|c| c.rect)
    }

    #[cfg(test)]
    pub fn completion_items(&self) -> Option<Vec<String>> {
        self.completion.as_ref().map(|c| c.items.clone())
    }

    /// Un/comment the selected lines of the current tab (Ctrl+/).
    pub fn toggle_comment_current(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.current) else { return };
        let (a, b) = tab.pending_selection().unwrap_or((0, 0));
        let new_text = toggle_comment(&tab.text, a, b);
        if new_text != tab.text {
            tab.text = new_text;
            tab.modified = true;
        }
    }

    pub(super) fn editor_id(tab_id: u64) -> egui::Id {
        egui::Id::unique(("sql_editor", tab_id))
    }

    /// Work out what to execute in the current tab. Returns `None` (and
    /// shows a message) when there is nothing to run.
    pub fn plan(&mut self, mode: ExecMode) -> Option<RunPlan> {
        let tab = self.tabs.get_mut(self.current)?;
        let selection = tab.pending_selection();
        let text = tab.text.clone();
        // The header written to the SQL Log.
        let log_header = match (mode, selection) {
            (ExecMode::All, Some((a, b))) if a != b => trf!("-- EXECUTING SELECTION IN '{tab}'\n--", tab = tab.title),
            (ExecMode::All, _) => trf!("-- EXECUTING ALL IN '{tab}'\n--", tab = tab.title),
            (ExecMode::CurrentStatement, _) => trf!("-- EXECUTING LINE IN '{tab}'\n--", tab = tab.title),
        };
        // Determine the part of the text to execute (byte range).
        let (base, end) = match (mode, selection) {
            (ExecMode::All, Some((a, b))) if a != b => (a.min(b), a.max(b)),
            (ExecMode::All, _) => (0, text.len()),
            (ExecMode::CurrentStatement, sel) => {
                let cursor = sel.map(|(a, _)| a).unwrap_or(0);
                let ranges = sql::split_statements(&text);
                // The statement containing the cursor, or the one right before it.
                let found = ranges
                    .iter()
                    .find(|r| cursor >= r.start && cursor <= r.end + 1)
                    .or_else(|| ranges.iter().rev().find(|r| r.end <= cursor))
                    .cloned();
                match found {
                    Some(r) => (r.start, r.end),
                    None => (0, 0),
                }
            }
        };
        // Statement ranges relative to the whole text.
        let statements: Vec<Range<usize>> = sql::split_statements(&text[base..end]).into_iter().map(|r| base + r.start..base + r.end).collect();
        if statements.is_empty() {
            tab.message = tr("No SQL statement to execute.").into();
            tab.message_is_error = false;
            return None;
        }
        tab.grid = None;
        tab.message = tr("Executing…").into();
        tab.message_is_error = false;
        Some(RunPlan { tab_id: tab.id, text, statements, log_header, commit_pending: false, file: None })
    }

    /// Show the result of a run in its tab (if the tab still exists).
    pub fn apply(&mut self, result: RunResult, chunk: usize) {
        self.apply_with_encoding(result, chunk, None);
    }

    /// Like [`ExecuteState::apply`]; query results show their text in
    /// `encoding` (Browse Data's "Set encoding for all tables").
    pub fn apply_with_encoding(&mut self, result: RunResult, chunk: usize, encoding: Option<crate::text_encoding::TextEncoding>) {
        if let Some(select) = result.select {
            self.pending_select = Some((result.tab_id, select.0, select.1));
        }
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == result.tab_id) else { return };
        tab.error_range = result.select.filter(|_| result.is_error);
        tab.help_url = result.help_url;
        tab.message = result.message;
        tab.message_is_error = result.is_error;
        tab.grid = result.grid.map(|g| match g {
            ResultGrid::Query { sql, columns, total } => {
                let mut query = DataQuery::new(DataSource::Query { sql });
                query.encoding = encoding;
                DataGrid::from_parts(query, columns, total, chunk, false)
            }
            ResultGrid::Static { columns, rows } => {
                let total = rows.len();
                DataGrid::from_parts(DataQuery::new(DataSource::Static { columns: columns.clone(), rows }), columns, total, chunk, false)
            }
        });
    }
}

/// The statements of one Execute SQL run (prepared on the GUI thread).
pub struct RunPlan {
    tab_id: u64,
    /// The whole editor text (for line numbers and error positions).
    text: String,
    /// Byte ranges of the statements to run, in `text`.
    statements: Vec<Range<usize>>,
    /// Comment for the SQL Log ("-- EXECUTING ALL IN 'SQL 1'").
    pub log_header: String,
    /// The user agreed that pending changes are written before VACUUM or
    /// setting a pragma.
    pub commit_pending: bool,
    /// Import Database from SQL file of a file too large for the editor:
    /// it is read and executed piece by piece.
    file: Option<PathBuf>,
}

/// Result grid of a run, created on the GUI thread.
pub enum ResultGrid {
    /// A query that is paged lazily; columns and row count are known.
    Query { sql: String, columns: Vec<String>, total: usize },
    Static { columns: Vec<String>, rows: Vec<Vec<rusqlite::types::Value>> },
}

/// Outcome of [`run_plan`].
pub struct RunResult {
    tab_id: u64,
    message: String,
    is_error: bool,
    /// The database may have been modified.
    pub modified: bool,
    grid: Option<ResultGrid>,
    /// Byte range to select in the editor (error position).
    select: Option<(usize, usize)>,
    /// The SQLite documentation of the failed statement.
    help_url: Option<String>,
}

impl RunResult {
    /// The run failed before it could report anything (e.g. a panic).
    pub fn failed(plan_tab: u64, message: String) -> Self {
        RunResult { tab_id: plan_tab, message, is_error: true, modified: true, grid: None, select: None, help_url: None }
    }
}

impl RunPlan {
    pub fn tab_id(&self) -> u64 {
        self.tab_id
    }

    /// Whether running the plan needs the question "Setting PRAGMA
    /// values or vacuuming will commit your current transaction": it sets a
    /// pragma or vacuums, and there are pending changes or statements before
    /// it that may make some.
    pub fn needs_commit_question(&self, dirty: bool) -> bool {
        self.statements.iter().enumerate().any(|(i, r)| crate::db::needs_no_transaction(&self.text[r.clone()]) && (dirty || i > 0))
    }
}

/// Execute the statements of a plan. Runs on the SQL execution thread, so
/// it only uses the database (no GUI state). Execution stops at the first
/// error, including an interruption by the Stop button.
pub fn run_plan(db: &mut Database, plan: &RunPlan) -> RunResult {
    if let Some(path) = &plan.file {
        return run_file(db, plan, path);
    }
    let text = &plan.text;
    let mut result = RunResult { tab_id: plan.tab_id, message: String::new(), is_error: false, modified: false, grid: None, select: None, help_url: None };
    let total_start = Instant::now();
    let count = plan.statements.len();
    // The last query whose result is not shown yet.
    let mut last_query: Option<ResultGrid> = None;
    let (mut counted, mut line_no) = (0usize, 1usize);
    for (i, range) in plan.statements.iter().enumerate() {
        let stmt_sql = &text[range.clone()];
        // Counted from the previous statement: counting from the start of
        // the text for each statement would make long scripts slow.
        line_no += text[counted.min(range.start)..range.start].bytes().filter(|&b| b == b'\n').count();
        counted = range.start;
        let line = line_no;
        let is_last = i + 1 == count;
        let start = Instant::now();
        if plan.commit_pending && db.is_dirty() && crate::db::needs_no_transaction(stmt_sql) {
            if let Err(e) = db.write_changes() {
                result.message = trf!("Execution aborted by errors.\nResult: {e}{position}\nAt line {line}:\n{sql}", e, position = "", line, sql = stmt_sql);
                result.is_error = true;
                result.modified = true;
                return result;
            }
            result.modified = true;
        }
        let outcome = db.execute_user_statement(stmt_sql, MAX_STATIC_ROWS).and_then(|o| match o {
            // Count the rows of the last query here, so slow queries do not
            // block the window either.
            StatementOutcome::Query { sql: q } if is_last => {
                let query = DataQuery::new(DataSource::Query { sql: q.clone() });
                let columns = db.source_columns(&query.source)?;
                let total = db.count_rows(&query, &columns)?;
                Ok((Some(ResultGrid::Query { sql: q, columns, total }), Some(total), false, None))
            }
            // An earlier query: remembered, and shown if no later statement
            // returns rows.
            StatementOutcome::Query { sql: q } => {
                last_query = Some(ResultGrid::Query { sql: q, columns: Vec::new(), total: 0 });
                Ok((None, None, false, None))
            }
            StatementOutcome::Rows { columns, rows, truncated } => {
                let n = rows.len();
                Ok((Some(ResultGrid::Static { columns, rows }), Some(n), truncated, None))
            }
            StatementOutcome::Changes { rows_affected } => Ok((None, None, false, Some(rows_affected))),
        });
        match outcome {
            Ok((grid, rows, truncated, affected)) => {
                let ms = start.elapsed().as_millis();
                // Anything but a plain query may have changed the database.
                if rows.is_none() || affected.is_some() || grid.as_ref().is_some_and(|g| matches!(g, ResultGrid::Static { .. })) {
                    result.modified = true;
                }
                result.message = match (rows, affected) {
                    (_, Some(n)) => trf!("Execution finished without errors.\nResult: query executed successfully. Took {ms}ms, {n} rows affected\nAt line {line}:\n{sql}", ms, n, line, sql = stmt_sql),
                    (Some(n), None) if truncated => trf!("Execution finished without errors.\nResult: {n} rows returned (truncated) in {ms}ms\nAt line {line}:\n{sql}", n, ms, line, sql = stmt_sql),
                    (Some(n), None) => trf!("Execution finished without errors.\nResult: {n} rows returned in {ms}ms\nAt line {line}:\n{sql}", n, ms, line, sql = stmt_sql),
                    (None, None) => trf!("Execution finished without errors.\nResult: query executed successfully. Took {ms}ms\nAt line {line}:\n{sql}", ms, line, sql = stmt_sql),
                };
                if grid.is_some() {
                    result.grid = grid;
                    last_query = None;
                }
            }
            Err(e) => {
                let mut position = String::new();
                if let Some(offset) = db.last_error_offset {
                    // Select the token SQLite complained about.
                    let start = (range.start + offset).min(text.len());
                    let len = text[start..].find(|c: char| c.is_whitespace() || ",;()".contains(c)).unwrap_or(text.len() - start).max(1);
                    let end = (start + len).min(text.len());
                    if text.is_char_boundary(end) {
                        result.select = Some((start, end));
                    }
                    let err_line = sql::line_of_offset(text, start);
                    let col = text[..start].rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
                    position = format!(" {}", trf!("(line {line}, column {col})", line = err_line, col));
                }
                result.message = trf!("Execution aborted by errors.\nResult: {e}{position}\nAt line {line}:\n{sql}", e, position, line, sql = stmt_sql);
                result.is_error = true;
                result.modified = true;
                result.grid = None;
                result.help_url = Some(help_url(stmt_sql));
                return result;
            }
        }
    }
    if let Some(ResultGrid::Query { sql: q, .. }) = last_query {
        // The last query was followed by statements without results.
        let query = DataQuery::new(DataSource::Query { sql: q.clone() });
        if let Ok((columns, total)) = db.source_columns(&query.source).and_then(|c| db.count_rows(&query, &c).map(|n| (c, n))) {
            result.grid = Some(ResultGrid::Query { sql: q, columns, total });
        }
    }
    if count > 1 {
        result.message.push_str(&format!("\n\n{}", trf!("{count} statements executed in {ms}ms.", count, ms = total_start.elapsed().as_millis())));
    }
    result
}

/// Execute an SQL file statement by statement, reading it in pieces, so
/// that files of any size can be imported. Stops at the first
/// error; the changes stay pending like those of Execute SQL.
fn run_file(db: &mut Database, plan: &RunPlan, path: &Path) -> RunResult {
    use std::io::Read;
    let mut result = RunResult { tab_id: plan.tab_id, message: String::new(), is_error: false, modified: true, grid: None, select: None, help_url: None };
    let start = Instant::now();
    let fail = |result: &mut RunResult, message: String| {
        result.message = message;
        result.is_error = true;
    };
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => {
            fail(&mut result, trf!("Could not read '{path}':\n{e}", path = path.display(), e));
            return result;
        }
    };
    // Text not executed yet, and bytes of a character cut off at the end
    // of the last piece.
    let mut text = String::new();
    let mut pending: Vec<u8> = Vec::new();
    // Small pieces in tests, so statements are cut at piece boundaries.
    let mut chunk = vec![0u8; if cfg!(test) { 64 * 1024 } else { 4 * 1024 * 1024 }];
    let mut count = 0usize;
    let mut line = 1usize;
    loop {
        let n = match file.read(&mut chunk) {
            Ok(n) => n,
            Err(e) => {
                fail(&mut result, trf!("Could not read '{path}':\n{e}", path = path.display(), e));
                return result;
            }
        };
        let at_end = n == 0;
        pending.extend_from_slice(&chunk[..n]);
        let valid = match std::str::from_utf8(&pending) {
            Ok(_) => pending.len(),
            Err(e) if e.error_len().is_none() && !at_end => e.valid_up_to(),
            Err(_) => pending.len(),
        };
        text.push_str(&String::from_utf8_lossy(&pending[..valid]));
        pending.drain(..valid);
        // Statements that are complete (followed by ";"), and at the end of
        // the file also the last one.
        let ranges = sql::split_statements(&text);
        let mut done = 0;
        // Line numbers are counted from statement to statement.
        let (mut counted, mut stmt_line) = (0, line);
        for r in &ranges {
            let complete = text[r.end..].starts_with(';');
            if !complete && !at_end {
                break;
            }
            let stmt = &text[r.clone()];
            stmt_line += text[counted..r.start].matches('\n').count();
            counted = r.start;
            if let Err(e) = db.execute_user_statement_unlogged(stmt, MAX_STATIC_ROWS) {
                fail(&mut result, trf!("Execution aborted by errors.\nResult: {e}{position}\nAt line {line}:\n{sql}", e, position = "", line = stmt_line, sql = stmt));
                result.help_url = Some(help_url(stmt));
                return result;
            }
            count += 1;
            done = if complete { r.end + 1 } else { text.len() };
        }
        line = stmt_line + text[counted.min(done)..done].matches('\n').count();
        text.drain(..done);
        if at_end {
            break;
        }
    }
    result.message = trf!("{count} statements executed in {ms}ms.", count, ms = start.elapsed().as_millis());
    db.log_sql(crate::db::LogSource::User, &result.message);
    result
}

impl SqlTab {
    /// Current selection of the editor as byte offsets (start, end).
    fn pending_selection(&self) -> Option<(usize, usize)> {
        // The egui context is not available here; the selection is stored
        // by `show` in a thread-local after every frame.
        SELECTION.with(|s| {
            let s = s.borrow();
            s.filter(|(id, _, _)| *id == self.id).map(|(_, a, b)| (a, b))
        })
    }
}

thread_local! {
    /// (tab id, start byte, end byte) of the editor selection in the last frame.
    static SELECTION: std::cell::RefCell<Option<(u64, usize, usize)>> = const { std::cell::RefCell::new(None) };
}

/// The page of the SQLite documentation for a statement (the Help button
/// of an error message).
pub fn help_url(statement: &str) -> String {
    let words: Vec<String> = sql::tokenize(statement)
        .into_iter()
        .filter(|t| !matches!(t.kind, TokenKind::Comment | TokenKind::Whitespace))
        .take(4)
        .map(|t| statement[t.range].to_ascii_uppercase())
        .collect();
    let w = |i: usize| words.get(i).map(String::as_str).unwrap_or("");
    let page = match w(0) {
        "SELECT" | "VALUES" => "lang_select.html",
        "WITH" => "lang_with.html",
        "INSERT" | "REPLACE" => "lang_insert.html",
        "UPDATE" => "lang_update.html",
        "DELETE" => "lang_delete.html",
        "PRAGMA" => "pragma.html",
        "ALTER" => "lang_altertable.html",
        "ATTACH" => "lang_attach.html",
        "DETACH" => "lang_detach.html",
        "VACUUM" => "lang_vacuum.html",
        "ANALYZE" => "lang_analyze.html",
        "REINDEX" => "lang_reindex.html",
        "EXPLAIN" => "lang_explain.html",
        "BEGIN" | "COMMIT" | "END" | "ROLLBACK" => "lang_transaction.html",
        "SAVEPOINT" | "RELEASE" => "lang_savepoint.html",
        "CREATE" | "DROP" => {
            let object = [w(1), w(2), w(3)].into_iter().find(|x| ["TABLE", "INDEX", "VIEW", "TRIGGER"].contains(x)).unwrap_or("TABLE");
            match (w(0), object) {
                ("CREATE", "INDEX") => "lang_createindex.html",
                ("CREATE", "VIEW") => "lang_createview.html",
                ("CREATE", "TRIGGER") => "lang_createtrigger.html",
                ("CREATE", _) => "lang_createtable.html",
                (_, "INDEX") => "lang_dropindex.html",
                (_, "VIEW") => "lang_dropview.html",
                (_, "TRIGGER") => "lang_droptrigger.html",
                _ => "lang_droptable.html",
            }
        }
        _ => "lang.html",
    };
    format!("https://sqlite.org/{page}")
}

/// Argument lists of SQLite functions for call tips.
const SIGNATURES: &[(&str, &str)] = &[
    ("abs", "abs(X)"),
    ("avg", "avg(X)"),
    ("changes", "changes()"),
    ("char", "char(X1, X2, …, XN)"),
    ("coalesce", "coalesce(X, Y, …)"),
    ("count", "count(X) or count(*)"),
    ("date", "date(time-value, modifier, …)"),
    ("datetime", "datetime(time-value, modifier, …)"),
    ("format", "format(FORMAT, …)"),
    ("glob", "glob(X, Y)"),
    ("group_concat", "group_concat(X, Y)"),
    ("hex", "hex(X)"),
    ("ifnull", "ifnull(X, Y)"),
    ("iif", "iif(X, Y, Z)"),
    ("instr", "instr(X, Y)"),
    ("json", "json(X)"),
    ("json_array", "json_array(value1, value2, …)"),
    ("json_extract", "json_extract(X, P1, P2, …)"),
    ("json_object", "json_object(label1, value1, …)"),
    ("julianday", "julianday(time-value, modifier, …)"),
    ("last_insert_rowid", "last_insert_rowid()"),
    ("length", "length(X)"),
    ("like", "like(X, Y) or like(X, Y, Z)"),
    ("lower", "lower(X)"),
    ("ltrim", "ltrim(X) or ltrim(X, Y)"),
    ("max", "max(X, Y, …)"),
    ("min", "min(X, Y, …)"),
    ("nullif", "nullif(X, Y)"),
    ("printf", "printf(FORMAT, …)"),
    ("quote", "quote(X)"),
    ("random", "random()"),
    ("replace", "replace(X, Y, Z)"),
    ("round", "round(X) or round(X, Y)"),
    ("rtrim", "rtrim(X) or rtrim(X, Y)"),
    ("sign", "sign(X)"),
    ("strftime", "strftime(format, time-value, modifier, …)"),
    ("substr", "substr(X, Y, Z) or substr(X, Y)"),
    ("sum", "sum(X)"),
    ("time", "time(time-value, modifier, …)"),
    ("total", "total(X)"),
    ("trim", "trim(X) or trim(X, Y)"),
    ("typeof", "typeof(X)"),
    ("unicode", "unicode(X)"),
    ("unixepoch", "unixepoch(time-value, modifier, …)"),
    ("upper", "upper(X)"),
];

/// Call tip: the argument list of the function whose parentheses the
/// cursor (a byte offset) is in, e.g. "substr(X, Y, Z)".
pub fn call_tip(text: &str, cursor: usize) -> Option<&'static str> {
    let before = text.get(..cursor.min(text.len()))?;
    // The innermost unclosed parenthesis before the cursor, on this statement.
    let mut depth = 0i32;
    for (i, c) in before.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' if depth > 0 => depth -= 1,
            '(' => {
                let name_end = before[..i].trim_end().len();
                let name_start = before[..name_end].rfind(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')).map_or(0, |p| p + 1);
                let name = before[name_start..name_end].to_ascii_lowercase();
                return SIGNATURES.iter().find(|(n, _)| *n == name).map(|(_, sig)| *sig);
            }
            ';' => return None,
            _ => {}
        }
    }
    None
}

/// Common SQLite functions offered by auto-completion.
const FUNCTIONS: &[&str] = &[
    "abs", "avg", "changes", "char", "coalesce", "count", "date", "datetime", "format", "glob", "group_concat", "hex", "ifnull",
    "iif", "instr", "json", "json_array", "json_extract", "json_object", "julianday", "last_insert_rowid", "length", "like",
    "lower", "ltrim", "max", "min", "nullif", "printf", "quote", "random", "replace", "round", "rtrim", "sign", "strftime",
    "substr", "sum", "time", "total", "trim", "typeof", "unicode", "unixepoch", "upper",
];

/// Most suggestions shown at once.
const MAX_COMPLETIONS: usize = 15;

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Write a name as SQL: plain if it is a simple word, quoted otherwise.
fn sql_name(name: &str, quotes: IdentifierQuotes) -> String {
    let simple = name.bytes().all(is_word_byte) && !name.starts_with(|c: char| c.is_ascii_digit()) && !sql::is_keyword(name);
    if simple && !name.is_empty() { name.to_owned() } else { quotes.quote(name) }
}

/// How auto-completion writes names and keywords (Preferences > SQL).
#[derive(Clone, Copy)]
pub struct CompletionStyle {
    pub quotes: IdentifierQuotes,
    pub upper_keywords: bool,
}

impl Default for CompletionStyle {
    fn default() -> Self {
        CompletionStyle { quotes: IdentifierQuotes::Double, upper_keywords: true }
    }
}

/// Auto-completion: the start of the word before `cursor` (a byte offset)
/// and the suggestions for it. After `table.` only that table's columns
/// are offered. Returns `None` when there is nothing to suggest.
#[cfg(test)]
pub fn completions(text: &str, cursor: usize, schema: &crate::db::Schema) -> Option<(usize, Vec<String>)> {
    completions_with(text, cursor, schema, CompletionStyle::default())
}

/// [`completions`] with the quotes and keyword case of the preferences.
pub fn completions_with(text: &str, cursor: usize, schema: &crate::db::Schema, style: CompletionStyle) -> Option<(usize, Vec<String>)> {
    let cursor = cursor.min(text.len());
    let bytes = text.as_bytes();
    let mut start = cursor;
    while start > 0 && is_word_byte(bytes[start - 1]) {
        start -= 1;
    }
    let prefix = text[start..cursor].to_lowercase();
    let matches = |s: &str| s.to_lowercase().starts_with(&prefix) && s.len() > prefix.len();
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    if start > 0 && bytes[start - 1] == b'.' {
        // Columns of the table before the dot (plain or quoted name).
        let before = &text[..start - 1];
        let qualifier = if let Some(inner) = before.strip_suffix('"') {
            // Find the opening quote, skipping doubled quotes ("a""b").
            let b = inner.as_bytes();
            let mut i = b.len();
            let mut open = None;
            while i > 0 {
                i -= 1;
                if b[i] == b'"' {
                    if i > 0 && b[i - 1] == b'"' {
                        i -= 1;
                    } else {
                        open = Some(i);
                        break;
                    }
                }
            }
            open.map(|q| inner[q + 1..].replace("\"\"", "\""))
        } else {
            let b = before.as_bytes();
            let mut q = b.len();
            while q > 0 && is_word_byte(b[q - 1]) {
                q -= 1;
            }
            (q < b.len()).then(|| before[q..].to_owned())
        }?;
        let table = schema.browsable().find(|o| o.name.eq_ignore_ascii_case(&qualifier))?;
        for c in table.visible_columns().filter(|c| prefix.is_empty() || matches(&c.name)) {
            push(sql_name(&c.name, style.quotes));
        }
    } else {
        if prefix.is_empty() {
            return None;
        }
        for o in schema.browsable().filter(|o| matches(&o.name)) {
            push(sql_name(&o.name, style.quotes));
        }
        for o in schema.browsable() {
            for c in o.visible_columns().filter(|c| matches(&c.name)) {
                push(sql_name(&c.name, style.quotes));
            }
        }
        for f in FUNCTIONS.iter().filter(|f| matches(f)) {
            push(format!("{f}("));
        }
        for k in sql::KEYWORDS.iter().filter(|k| matches(k)) {
            push(if style.upper_keywords { (*k).to_owned() } else { k.to_lowercase() });
        }
    }
    out.truncate(MAX_COMPLETIONS);
    (!out.is_empty()).then_some((start, out))
}

/// Does `query` occur in `text` at byte `start`? Returns the end byte.
fn match_at(text: &str, start: usize, query: &str, case_sensitive: bool) -> Option<usize> {
    let mut t = text[start..].char_indices();
    for q in query.chars() {
        let (_, c) = t.next()?;
        let same = if case_sensitive { c == q } else { c.to_lowercase().eq(q.to_lowercase()) };
        if !same {
            return None;
        }
    }
    Some(t.next().map_or(text.len(), |(i, _)| start + i))
}

/// Find `query` in `text`, searching forward from byte `from` (or backward
/// from it) and wrapping around. Returns the byte range of the match.
pub fn find_text(text: &str, query: &str, from: usize, forward: bool, case_sensitive: bool) -> Option<(usize, usize)> {
    if query.is_empty() {
        return None;
    }
    let from = from.min(text.len());
    let starts: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    let hit = |&s: &usize| match_at(text, s, query, case_sensitive).map(|e| (s, e));
    if forward {
        starts.iter().filter(|&&s| s >= from).find_map(hit).or_else(|| starts.iter().find_map(hit))
    } else {
        starts.iter().rev().filter(|&&s| s < from).find_map(hit).or_else(|| starts.iter().rev().find_map(hit))
    }
}

/// Replace every occurrence of `query`; returns the new text and the count.
pub fn replace_all_text(text: &str, query: &str, replacement: &str, case_sensitive: bool) -> (String, usize) {
    if query.is_empty() {
        return (text.to_owned(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    let mut i = 0;
    while i < text.len() {
        if let Some(end) = match_at(text, i, query, case_sensitive) {
            out.push_str(replacement);
            count += 1;
            i = end;
        } else {
            let c = text[i..].chars().next().expect("char boundary");
            out.push(c);
            i += c.len_utf8();
        }
    }
    (out, count)
}

/// Comment or uncomment the lines touched by the byte range `start..end`,
/// ("Un/comment block of SQL code"). If every non-empty line is
/// already a `--` comment the markers are removed, otherwise `-- ` is added
/// to each non-empty line. Returns the new text.
pub fn toggle_comment(text: &str, start: usize, end: usize) -> String {
    let start = start.min(text.len());
    let end = end.clamp(start, text.len());
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    // A selection that ends right at the start of a line does not include it.
    let end = if end > start && text[..end].ends_with('\n') { end - 1 } else { end };
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    let block = &text[line_start..line_end];
    let lines: Vec<&str> = block.split('\n').collect();
    let all_commented = lines.iter().filter(|l| !l.trim().is_empty()).all(|l| l.trim_start().starts_with("--"));
    let changed: Vec<String> = lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                return (*line).to_owned();
            }
            let indent = line.len() - line.trim_start().len();
            let (head, rest) = line.split_at(indent);
            if all_commented {
                let rest = rest.strip_prefix("--").unwrap_or(rest);
                format!("{head}{}", rest.strip_prefix(' ').unwrap_or(rest))
            } else {
                format!("{head}-- {rest}")
            }
        })
        .collect();
    format!("{}{}{}", &text[..line_start], changed.join("\n"), &text[line_end..])
}

fn char_to_byte(text: &str, char_index: usize) -> usize {
    text.char_indices().nth(char_index).map(|(b, _)| b).unwrap_or(text.len())
}

/// What the SQL editor highlights besides the kinds of tokens: the colours
/// (Preferences > SQL), the names of tables and views, how double quotes
/// are read, the underlined error, the Find All matches and the
/// parenthesis at the cursor with its partner.
pub struct Highlighting<'a> {
    pub colors: &'a theme::SyntaxColors,
    /// Lower-case names of the tables and views of all schemas.
    pub tables: &'a std::collections::HashSet<String>,
    pub quotes: IdentifierQuotes,
    pub error: Option<(usize, usize)>,
    pub marks: &'a [(usize, usize)],
    pub brace: Option<(usize, Option<usize>)>,
}

/// The lower-case names of the tables and views in `schema`, which the
/// editor shows in the Table colour.
pub fn table_names(schema: &crate::db::Schema) -> std::collections::HashSet<String> {
    use crate::db::ObjectKind;
    let main = schema.objects.iter();
    let attached = schema.attached.iter().flat_map(|a| a.objects.iter());
    main.chain(attached).filter(|o| matches!(o.kind, ObjectKind::Table | ObjectKind::View)).map(|o| o.name.to_lowercase()).collect()
}

fn is_function(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    FUNCTIONS.contains(&lower.as_str()) || SIGNATURES.iter().any(|(n, _)| *n == lower)
}

/// Sloppy brace matching: the parenthesis before the cursor (or
/// else the one after it) and the byte offset of its partner, if any.
pub fn matching_brace(text: &str, cursor: usize) -> Option<(usize, Option<usize>)> {
    if text.len() > MAX_HIGHLIGHT_LEN {
        return None;
    }
    let parens: Vec<(usize, bool)> = sql::tokenize(text)
        .into_iter()
        .filter_map(|t| match t.kind {
            TokenKind::LParen => Some((t.range.start, true)),
            TokenKind::RParen => Some((t.range.start, false)),
            _ => None,
        })
        .collect();
    let at = parens.iter().position(|(p, _)| *p + 1 == cursor).or_else(|| parens.iter().position(|(p, _)| *p == cursor))?;
    let (pos, open) = parens[at];
    let mut depth = 0i32;
    let partner = if open {
        parens[at..].iter().find(|(_, o)| {
            depth += if *o { 1 } else { -1 };
            depth == 0
        })
    } else {
        parens[..=at].iter().rev().find(|(_, o)| {
            depth += if *o { -1 } else { 1 };
            depth == 0
        })
    };
    Some((pos, partner.map(|(p, _)| *p)))
}

/// Build a syntax highlighted layout job for the SQL editor. Tokens inside
/// `error` are underlined in red (error indicator).
///
/// egui's built-in fonts have no bold face, so bold text is drawn twice:
/// with `bold_overlay` set, the job contains only the bold text (the rest
/// is transparent, and text inside `selection` gets the selection colour),
/// to be drawn again slightly to the right of the editor's text.
fn highlight(text: &str, font: &FontId, h: &Highlighting, bold_overlay: Option<Option<(usize, usize)>>) -> LayoutJob {
    let colors = h.colors;
    let mut job = LayoutJob::default();
    let plain = TextFormat { font_id: font.clone(), color: colors.foreground, ..Default::default() };
    if text.len() > MAX_HIGHLIGHT_LEN {
        if bold_overlay.is_none() {
            job.append(text, 0.0, plain);
        }
        return job;
    }
    let unmatched = Color32::from_rgb(0xff, 0x00, 0x00);
    for tok in sql::tokenize(text) {
        let word = &text[tok.range.clone()];
        let style = match tok.kind {
            TokenKind::Keyword => Some(colors.keyword),
            TokenKind::Ident if is_function(word) => Some(colors.function),
            TokenKind::Ident if h.tables.contains(&word.to_lowercase()) => Some(colors.table),
            TokenKind::Ident => Some(colors.identifier),
            TokenKind::String | TokenKind::Blob => Some(colors.string),
            TokenKind::Comment => Some(colors.comment),
            // "Double quotes" are identifiers only when they are the quotes
            // for identifiers (Preferences > SQL).
            TokenKind::QuotedIdent if word.starts_with('"') && h.quotes != IdentifierQuotes::Double => Some(colors.string),
            TokenKind::QuotedIdent => Some(colors.identifier),
            _ => None,
        };
        let mut format = plain.clone();
        let mut bold = false;
        if let Some(style) = style {
            format.color = style.color;
            format.italics = style.italic;
            if style.underline {
                format.underline = egui::Stroke::new(1.0, style.color);
            }
            bold = style.bold;
        }
        if let Some((at, partner)) = h.brace && (tok.range.start == at || Some(tok.range.start) == partner) {
            match partner {
                Some(_) => format.background = colors.highlight,
                None => format.color = unmatched,
            }
        }
        if h.error.is_some_and(|(a, b)| tok.range.start < b && tok.range.end > a) {
            format.underline = egui::Stroke::new(1.5, Color32::from_rgb(0xe0, 0x20, 0x20));
        }
        if let Some(selection) = bold_overlay {
            // Only the bold text, in the colour the editor shows it in.
            let color = if bold { format.color } else { Color32::TRANSPARENT };
            let overlay = TextFormat { font_id: font.clone(), color, italics: format.italics, ..Default::default() };
            match selection.filter(|&(a, b)| bold && a < tok.range.end && b > tok.range.start) {
                Some((a, b)) => {
                    let (a, b) = (a.max(tok.range.start), b.min(tok.range.end));
                    job.append(&text[tok.range.start..a], 0.0, overlay.clone());
                    job.append(&text[a..b], 0.0, TextFormat { color: colors.selection_fg, ..overlay.clone() });
                    job.append(&text[b..tok.range.end], 0.0, overlay);
                }
                None => job.append(word, 0.0, overlay),
            }
            continue;
        }
        // Find All: parts of the token inside a match get a background.
        let mut pos = tok.range.start;
        for &(a, b) in h.marks.iter().filter(|(a, b)| *a < tok.range.end && *b > tok.range.start) {
            let (a, b) = (a.max(tok.range.start), b.min(tok.range.end));
            if a > pos {
                job.append(&text[pos..a], 0.0, format.clone());
            }
            let mut marked = format.clone();
            marked.background = colors.mark;
            job.append(&text[a..b], 0.0, marked);
            pos = b;
        }
        if pos < tok.range.end {
            job.append(&text[pos..tok.range.end], 0.0, format);
        }
    }
    job
}

/// Paint what egui's text field does not: the editor background and the
/// current line (Preferences > SQL colours) below the text, and the bold
/// text a second time, slightly to the right, above it.
fn paint_editor_extras(
    ui: &egui::Ui,
    output: &egui::text_edit::TextEditOutput,
    text: &str,
    font: &FontId,
    h: &Highlighting,
    background: egui::layers::ShapeIdx,
    wrap: WrapLines,
) {
    let rect = output.response.rect;
    let mut shapes = vec![egui::Shape::rect_filled(rect, 2.0, h.colors.background)];
    let galley = &output.galley;
    if let Some(range) = output.cursor_range {
        // The whole line of the cursor, also when it is wrapped.
        let cursor = range.primary.index.0;
        let chars: Vec<char> = text.chars().collect();
        let start = chars[..cursor.min(chars.len())].iter().rposition(|c| *c == '\n').map_or(0, |p| p + 1);
        let end = chars[cursor.min(chars.len())..].iter().position(|c| *c == '\n').map_or(chars.len(), |p| cursor + p);
        let top = galley.pos_from_cursor(egui::text::CCursor::new(start)).min.y;
        let bottom = galley.pos_from_cursor(egui::text::CCursor::new(end)).max.y;
        let line = egui::Rect::from_x_y_ranges(rect.x_range(), (output.galley_pos.y + top)..=(output.galley_pos.y + bottom));
        shapes.push(egui::Shape::rect_filled(line.intersect(rect), 0.0, h.colors.current_line));
    }
    ui.painter().set(background, egui::Shape::Vec(shapes));

    let any_bold = [&h.colors.keyword, &h.colors.function, &h.colors.table, &h.colors.comment, &h.colors.identifier, &h.colors.string].iter().any(|s| s.bold);
    if !any_bold || text.is_empty() {
        return;
    }
    let selection = output.cursor_range.filter(|r| r.primary != r.secondary).map(|r| {
        let (a, b) = (char_to_byte(text, r.primary.index.0), char_to_byte(text, r.secondary.index.0));
        (a.min(b), a.max(b))
    });
    let mut job = highlight(text, font, h, Some(selection));
    if wrap != WrapLines::Never {
        job.wrap = galley.job.wrap.clone();
    }
    let bold = ui.ctx().fonts_mut(|f| f.layout_job(job));
    ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley(output.galley_pos + egui::vec2(0.6, 0.0), bold, h.colors.foreground);
}

fn find_bar(state: &mut ExecuteState, ui: &mut egui::Ui) {
    let mut next: Option<bool> = None;
    let mut find_all = false;
    ui.horizontal_wrapped(|ui| {
        let (resp, cleared) = super::grid::clearable(ui, &mut state.find.query, tr("Clear the search"), |e| e.hint_text(tr("Find")).desired_width(180.0).id_salt("find_query"));
        if cleared {
            state.find.message.clear();
            state.find.marked = None;
        }
        if state.find.focus_query {
            resp.request_focus();
            state.find.focus_query = false;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            next = Some(!ui.input(|i| i.modifiers.shift));
            resp.request_focus();
        }
        if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.find.open = false;
        }
        if ui.button("⏶").on_hover_text(tr("Previous match (Shift+F3)")).clicked() {
            next = Some(false);
        }
        if ui.button("⏷").on_hover_text(tr("Next match (Enter, F3)")).clicked() {
            next = Some(true);
        }
        if ui.button(tr("Find All")).on_hover_text(tr("Mark all matches")).clicked() {
            find_all = true;
        }
        ui.checkbox(&mut state.find.case_sensitive, tr("Case Sensitive")).on_hover_text(tr("Upper and lower case must match"));
        ui.checkbox(&mut state.find.whole_words, tr("Whole Words")).on_hover_text(tr("Matches must be whole words"));
        ui.checkbox(&mut state.find.regex, tr("Regular Expression")).on_hover_text(tr("Interpret the search pattern as a regular expression"));
        let mut selection_only = state.find.in_selection.is_some();
        let mut wrap = !state.find.no_wrap;
        if ui
            .add_enabled(!selection_only, egui::Checkbox::new(&mut wrap, tr("Wrap around")))
            .on_hover_text(tr("At the end of the text, continue searching from the other end"))
            .changed()
        {
            state.find.no_wrap = !wrap;
        }
        if ui.checkbox(&mut selection_only, tr("Selection only")).on_hover_text(tr("Search and replace only in the text that was selected when this was checked")).changed() {
            state.set_selection_only(selection_only);
        }
        ui.label(RichText::new(&state.find.message).weak());
        if ui.small_button("✖").on_hover_text(tr("Close Find Bar")).clicked() {
            state.find.open = false;
        }
    });
    if let Some(forward) = next {
        state.find_next(forward);
    }
    if find_all {
        state.find_all();
    }
    if !state.find.open && !state.find.dialog {
        state.find.marked = None;
    }
}

/// The Find and Replace dialog.
fn find_replace_dialog(state: &mut ExecuteState, ctx: &egui::Context) {
    let mut open = true;
    let (mut find, mut find_all, mut replace_one, mut replace_all, mut close) = (false, false, false, false, false);
    egui::Window::new(tr("Find and Replace")).id(egui::Id::unique("sql_find_replace")).open(&mut open).resizable(false).collapsible(false).show(ctx, |ui| {
        egui::Grid::new("find_replace_grid").num_columns(2).spacing([8.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Find text:"));
            let (resp, cleared) = super::grid::clearable(ui, &mut state.find.query, tr("Clear the search"), |e| e.desired_width(260.0).id_salt("dialog_find_query"));
            if cleared {
                state.find.message.clear();
                state.find.marked = None;
            }
            if state.find.focus_query {
                resp.request_focus();
                state.find.focus_query = false;
            }
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                find = true;
                resp.request_focus();
            }
            ui.end_row();
            ui.label(tr("Replace with:"));
            ui.add(egui::TextEdit::singleline(&mut state.find.replacement).desired_width(260.0).id_salt("dialog_replacement"));
            ui.end_row();
        });
        ui.add_space(4.0);
        let f = &mut state.find;
        ui.checkbox(&mut f.case_sensitive, tr("Match exact case"));
        ui.checkbox(&mut f.whole_words, tr("Whole words only"));
        let selection_only = f.in_selection.is_some();
        let mut wrap = !f.no_wrap;
        if ui
            .add_enabled(!selection_only, egui::Checkbox::new(&mut wrap, tr("Wrap around")))
            .on_hover_text(tr("At the end of the text, continue searching from the other end"))
            .changed()
        {
            f.no_wrap = !wrap;
        }
        ui.checkbox(&mut f.backwards, tr("Search backwards")).on_hover_text(tr("Search towards the start of the text instead of towards the end"));
        let mut selection = selection_only;
        if ui.checkbox(&mut selection, tr("Selection only")).on_hover_text(tr("When checked, the pattern to find is searched only in the current selection.")).changed() {
            state.set_selection_only(selection);
        }
        ui.checkbox(&mut state.find.regex, tr("Use regular expressions")).on_hover_text(tr("Interpret the search pattern as a regular expression"));
        if !state.find.message.is_empty() {
            ui.label(RichText::new(&state.find.message).weak());
        }
        ui.separator();
        ui.horizontal(|ui| {
            let has_query = !state.find.query.is_empty();
            find = ui
                .add_enabled(has_query, egui::Button::new(tr("Find Next")).shortcut_text("F3"))
                .on_hover_text(tr("Go to the next match after the cursor (or before it, when searching backwards)"))
                .clicked()
                || find;
            replace_one = ui.add_enabled(has_query, egui::Button::new(tr("Replace"))).clicked();
            find_all = ui.add_enabled(has_query, egui::Button::new(tr("Find All"))).on_hover_text(tr("Mark every match in the text")).clicked();
            replace_all = ui.add_enabled(has_query, egui::Button::new(tr("Replace All"))).on_hover_text(tr("Replace every match in the text")).clicked();
            close = ui.button(tr("Close")).clicked();
        });
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
    });
    if find {
        state.find_next(!state.find.backwards);
    }
    if replace_one {
        state.replace_current();
    }
    if find_all {
        state.find_all();
    }
    if replace_all {
        state.replace_all();
    }
    if close || !open {
        state.find.dialog = false;
        if !state.find.open {
            state.find.marked = None;
        }
    }
}

/// Actions of the editor's context menu that need the whole state.
enum EditorAction {
    Find,
    Replace,
    Comment,
    Print,
}

/// The context menu of the SQL editor: Cut, Copy, Paste, Select All,
/// Find…, Find and Replace…, Un/comment and Print….
fn editor_context_menu(response: &egui::Response, editor_id: egui::Id, tab: &mut SqlTab, action: &mut Option<EditorAction>) {
    let (a, b) = tab.pending_selection().unwrap_or((0, 0));
    let has_selection = a < b && b <= tab.text.len();
    response.context_menu(|ui| {
        let ctx = ui.ctx().clone();
        if ui.add_enabled(has_selection, egui::Button::new(tr("Cut")).shortcut_text("Ctrl+X")).clicked() {
            ctx.copy_text(tab.text[a..b].to_owned());
            tab.text.replace_range(a..b, "");
            tab.modified = true;
            set_editor_cursor(&ctx, editor_id, &tab.text, a, a);
        }
        if ui.add_enabled(has_selection, egui::Button::new(tr("Copy")).shortcut_text("Ctrl+C")).clicked() {
            ctx.copy_text(tab.text[a..b].to_owned());
            set_editor_cursor(&ctx, editor_id, &tab.text, a, b);
        }
        if ui.add(egui::Button::new(tr("Paste")).shortcut_text("Ctrl+V")).clicked() {
            // The text arrives as a paste event for the focused editor.
            set_editor_cursor(&ctx, editor_id, &tab.text, a, b);
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        if ui.add(egui::Button::new(tr("Select All")).shortcut_text("Ctrl+A")).clicked() {
            set_editor_cursor(&ctx, editor_id, &tab.text, 0, tab.text.len());
        }
        ui.separator();
        if ui.add(egui::Button::new(tr("Find…")).shortcut_text("Ctrl+F")).clicked() {
            *action = Some(EditorAction::Find);
        }
        if ui.add(egui::Button::new(tr("Find and Replace…")).shortcut_text("Ctrl+H")).clicked() {
            *action = Some(EditorAction::Replace);
        }
        if ui.add(egui::Button::new(tr("Un/comment")).shortcut_text("Ctrl+/")).clicked() {
            *action = Some(EditorAction::Comment);
        }
        ui.separator();
        if ui.add(egui::Button::new(tr("Print…")).shortcut_text("Ctrl+P")).clicked() {
            *action = Some(EditorAction::Print);
        }
    });
}

/// Ask for one or more SQL files and open each in a tab.
pub fn open_files_dialog() {
    use super::file_dialog::{self, Kind};
    let dialog = file_dialog::new(Kind::Sql).add_filter(tr("SQL files"), &["sql"]).add_filter(tr("All files"), &["*"]);
    file_dialog::pick_files(Kind::Sql, dialog, |app, files| {
        for path in files {
            app.execute.open_file(&path, &mut app.message);
        }
    });
}

/// Save the current tab to its file, or ask for one.
fn save_current(app: &mut App, save_as: bool) {
    use super::file_dialog::{self, Kind};
    let index = app.execute.current;
    let Some(tab) = app.execute.tabs.get(index) else { return };
    if tab.file.is_some() && !save_as {
        if let Err(e) = app.execute.save_tab(index) {
            app.show_error(tr("Save SQL File"), e);
        }
        return;
    }
    let dialog = file_dialog::new(Kind::Sql)
        .add_filter(tr("SQL files"), &["sql"])
        .add_filter(tr("All files"), &["*"])
        .set_file_name(format!("{}.sql", tab.title.trim_end_matches(".sql")));
    let id = tab.id;
    file_dialog::save_file(Kind::Sql, dialog, move |app, path| {
        if let Some(index) = app.execute.tab_index(id) && let Err(e) = app.execute.save_tab_to(index, path) {
            app.show_error(tr("Save SQL File"), e);
        }
    });
}

/// Close a tab, asking first when it has unsaved changes.
pub fn request_close_tab(app: &mut App, index: usize) {
    let Some(tab) = app.execute.tabs.get(index) else { return };
    let unsaved = tab.modified && (tab.file.is_some() || !tab.text.trim().is_empty());
    if unsaved {
        app.confirm = Some(super::Confirm::CloseSqlTab(tab.id));
    } else {
        app.execute.close_tab(index);
    }
}

/// The SQL tabs: click to show, double-click or the context menu to
/// rename, drag to reorder; the context menu also duplicates and closes.
fn tab_strip(app: &mut App, ui: &mut egui::Ui) {
    let mut close: Option<usize> = None;
    let mut duplicate: Option<usize> = None;
    let mut moved: Option<(usize, usize)> = None;
    let mut rename_done: Option<(usize, Option<String>)> = None;
    let close_buttons = app.settings.close_button_on_tabs;
    let state = &mut app.execute;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, tab) in state.tabs.iter().enumerate() {
            ui.horizontal(|ui| {
                if let Some((_, text)) = state.renaming.as_mut().filter(|(id, _)| *id == tab.id) {
                    let edit = ui.add(egui::TextEdit::singleline(text).desired_width(120.0).id_salt(("rename_sql_tab", tab.id)));
                    if !edit.has_focus() && !edit.lost_focus() {
                        edit.request_focus();
                    }
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        rename_done = Some((i, None));
                    } else if edit.lost_focus() {
                        rename_done = Some((i, Some(text.clone())));
                    }
                    return;
                }
                let title = if tab.modified { format!("{}*", tab.title) } else { tab.title.clone() };
                let out = super::tabs::tab(ui, &title, i == state.current, close_buttons.then_some(tr("Close tab")), egui::Sense::click_and_drag());
                if out.close_clicked {
                    close = Some(i);
                }
                let mut resp = out.response;
                if let Some(file) = &tab.file {
                    resp = resp.on_hover_text(file.display().to_string());
                }
                if resp.clicked() {
                    state.current = i;
                }
                resp.dnd_set_drag_payload(i);
                if let Some(from) = resp.dnd_release_payload::<usize>() {
                    moved = Some((*from, i));
                }
                if resp.double_clicked() {
                    state.renaming = Some((tab.id, tab.title.clone()));
                }
                resp.context_menu(|ui| {
                    if ui.button(tr("Rename Tab")).clicked() {
                        state.renaming = Some((tab.id, tab.title.clone()));
                    }
                    if ui.button(tr("Duplicate Tab")).clicked() {
                        duplicate = Some(i);
                    }
                    if ui.add(egui::Button::new(tr("Close Tab")).shortcut_text("Ctrl+W")).clicked() {
                        close = Some(i);
                    }
                });
            });
        }
    });
    if let Some((i, title)) = rename_done {
        if let Some(title) = title {
            state.rename_tab(i, &title);
        }
        state.renaming = None;
    }
    if let Some((from, to)) = moved {
        state.move_tab(from, to);
    }
    if let Some(i) = duplicate {
        state.duplicate_tab(i);
    }
    if let Some(i) = close {
        request_close_tab(app, i);
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let has_db = app.db.is_some();
    let mut run: Option<ExecMode> = None;

    // The SQL tabs first and the toolbar below them, like the data
    // browsers and the toolbar of Browse Data: the toolbar acts on the
    // shown tab.
    tab_strip(app, ui);
    super::tabs::band(ui, super::tabs::Band::Actions, |ui| {
        if ui.add(icons::icon_button(ui.ctx(), Icon::OpenTab)).on_hover_text(tr("Open tab (Ctrl+T)")).clicked() {
            app.execute.new_tab();
        }
        if ui.add(icons::button(ui.ctx(), crate::config::ToolbarArea::Sql, Icon::OpenSql, tr("Open SQL file(s)"))).on_hover_text(tr("Open one or more SQL files in new tabs (Ctrl+Shift+T)")).clicked() {
            open_files_dialog();
        }
        super::keep_on_one_line(ui, tr("Save SQL file"), 24.0);
        ui.menu_image_text_button(icons::image(ui.ctx(), Icon::WriteChanges), tr("Save SQL file"), |ui| {
            if ui.button(tr("Save SQL file")).clicked() {
                save_current(app, false);
            }
            if ui.button(tr("Save SQL file as…")).clicked() {
                save_current(app, true);
            }
        });
        ui.separator();
        if ui.add_enabled(has_db, icons::button(ui.ctx(), crate::config::ToolbarArea::Sql, Icon::ExecuteAll, tr("Execute all"))).on_hover_text(tr("Execute all/selected SQL (F5, Ctrl+Return)")).clicked() {
            run = Some(ExecMode::All);
        }
        if ui.add_enabled(has_db, icons::button(ui.ctx(), crate::config::ToolbarArea::Sql, Icon::ExecuteLine, tr("Execute current line"))).on_hover_text(tr("Execute the statement under the cursor (Shift+F5)")).clicked() {
            run = Some(ExecMode::CurrentStatement);
        }
        ui.separator();
        if ui.add(icons::button(ui.ctx(), crate::config::ToolbarArea::Sql, Icon::Comment, tr("Un/comment"))).on_hover_text(tr("Comment or uncomment the selected lines (Ctrl+/)")).clicked() {
            app.execute.toggle_comment_current();
        }
        if ui.add(icons::button(ui.ctx(), crate::config::ToolbarArea::Sql, Icon::Find, tr("Find"))).on_hover_text(tr("Find text in the SQL editor (Ctrl+F)")).clicked() {
            app.execute.open_find(false);
        }
        if ui.add(icons::button(ui.ctx(), crate::config::ToolbarArea::Sql, Icon::Replace, tr("Replace"))).on_hover_text(tr("Find or replace text in the SQL editor (Ctrl+H)")).clicked() {
            app.execute.open_find(true);
        }
        ui.separator();
        let has_results = app.execute.tabs.get(app.execute.current).is_some_and(|t| t.grid.is_some());
        let results = app.execute.tabs.get(app.execute.current).and_then(|t| t.grid.as_ref());
        let is_query = results.is_some_and(|g| matches!(g.query.source, DataSource::Query { .. }));
        super::keep_on_one_line(ui, tr("Save these results"), 0.0);
        ui.add_enabled_ui(has_results, |ui| {
            ui.menu_image_text_button(icons::image(ui.ctx(), Icon::SaveTable), tr("Save these results"), |ui| {
                if ui.button(tr("Export to CSV or JSON…")).clicked() && let Some(grid) = results {
                    app.dialog = Some(dialogs::Dialog::Export(dialogs::Export::for_query(grid.query.clone())));
                }
                if ui.add_enabled(is_query, egui::Button::new(tr("Save as view…"))).on_hover_text(tr("Only SELECT results can be saved as a view")).clicked() && let Some(grid) = results {
                    app.dialog = Some(dialogs::Dialog::SaveView(dialogs::SaveView::new(grid.query.view_select(&grid.columns))));
                }
            });
        });
    });

    if app.execute.find.open {
        find_bar(&mut app.execute, ui);
    }
    if app.execute.find.dialog {
        find_replace_dialog(&mut app.execute, ui.ctx());
    }

    let font_size = app.settings.editor_font_size;
    let editor_font = app.settings.editor_font.clone();
    let grid_options = super::grid::GridOptions::results(&app.settings);
    let horizontal_tiling = app.settings.horizontal_tiling;
    let wrap = app.settings.wrap_lines;
    let error_indicators = app.settings.error_indicators;
    let auto_completion = app.settings.auto_completion;
    let completion_style = CompletionStyle { quotes: app.settings.identifier_quotes, upper_keywords: app.settings.keywords_upper };
    let (tab_size, indent_with_tabs) = (app.settings.tab_size.max(1), app.settings.indent_with_tabs);
    let current = app.execute.current;
    let pending_select = app.execute.pending_select.take();
    let mut completion = app.execute.completion.take().filter(|c| app.execute.tabs.get(current).is_some_and(|t| t.id == c.tab_id));
    let mut editor_action: Option<EditorAction> = None;
    let marked = app.execute.find.marked.clone();
    let mut marks_stale = false;
    let syntax = app.settings.syntax;
    let quotes = app.settings.identifier_quotes;
    let Some(tab) = app.execute.tabs.get_mut(current) else { return };
    let schema = &app.schema;

    // Message pane at the bottom
    egui::Panel::bottom(("sql_message", tab.id))
        .resizable(true)
        .default_size(130.0)
        .size_range(70.0..=600.0)
        .show(ui, |ui| {
            section(ui, tr("Messages"), |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    let mut text = RichText::new(&tab.message).monospace();
                    if tab.message_is_error {
                        text = text.color(Color32::from_rgb(0xd0, 0x30, 0x30));
                    }
                    if let (true, Some(url)) = (tab.message_is_error, &tab.help_url) && ui.button(tr("Help")).on_hover_text(url.as_str()).clicked() {
                        let _ = super::open_url(url);
                    }
                    ui.add(egui::Label::new(text).selectable(true));
                });
            });
        });

    // Editor at the top (or at the left with horizontal tiling)
    let tab_id = tab.id;
    let editor_panel = |ui: &mut egui::Ui| {
            // Preferences > SQL > SQL editor font (else the built-in one).
            let font = FontId::new(font_size, super::fonts::family(ui.ctx(), &editor_font, true));
            let editor_id = ExecuteState::editor_id(tab.id);
            if let Some((_, a, b)) = pending_select.filter(|(id, _, _)| *id == tab.id) {
                set_editor_cursor(ui.ctx(), editor_id, &tab.text, a, b);
            }
            // Keys for the completion popup are taken before the editor
            // sees them. Ctrl+Space opens the popup.
            let focused = ui.ctx().memory(|m| m.has_focus(editor_id));
            let force_completion = focused && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space));
            // Preferences: Tab inserts spaces up to the next tab stop.
            if focused && !indent_with_tabs && completion.is_none() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
                let (a, b) = tab.pending_selection().unwrap_or((tab.text.len(), tab.text.len()));
                let (a, b) = (a.min(tab.text.len()), b.min(tab.text.len()));
                if tab.text.is_char_boundary(a) && tab.text.is_char_boundary(b) {
                    let column = tab.text[..a].rsplit('\n').next().map_or(0, |l| l.chars().count());
                    let spaces = " ".repeat(tab_size - column % tab_size);
                    tab.text.replace_range(a..b, &spaces);
                    tab.modified = true;
                    let end = a + spaces.len();
                    SELECTION.with(|s| *s.borrow_mut() = Some((tab.id, end, end)));
                    set_editor_cursor(ui.ctx(), editor_id, &tab.text, end, end);
                }
            }
            // egui takes the focus from a text field on Escape before this
            // code runs; when Escape only closes the popup, give it back.
            if completion.is_some() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
                completion = None;
                ui.ctx().memory_mut(|m| m.request_focus(editor_id));
            }
            if let (true, Some(c)) = (focused, completion.as_mut()) {
                let (down, up, accept) = ui.input_mut(|i| {
                    (
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab),
                    )
                });
                if down {
                    c.selected = (c.selected + 1) % c.items.len();
                }
                if up {
                    c.selected = (c.selected + c.items.len() - 1) % c.items.len();
                }
                if accept {
                    let item = c.items[c.selected].clone();
                    accept_completion(ui.ctx(), editor_id, tab, c, &item);
                }
                if accept {
                    completion = None;
                }
            }
            let scroll = if wrap == WrapLines::Never { egui::ScrollArea::both() } else { egui::ScrollArea::vertical() };
            let error = tab.error_range.filter(|_| error_indicators);
            let marks: Vec<(usize, usize)> = marked.as_ref().filter(|(id, _)| *id == tab.id).map(|(_, m)| m.clone()).unwrap_or_default();
            let colors = theme::syntax_colors(ui.visuals(), &syntax);
            let tables = table_names(schema);
            // The parenthesis at the cursor of the last frame; corrected
            // with a repaint below when the cursor moved.
            let cursor_before = egui::TextEdit::load_state(ui.ctx(), editor_id)
                .and_then(|s| s.cursor.char_range())
                .filter(|r| r.primary == r.secondary)
                .map(|r| char_to_byte(&tab.text, r.primary.index.0));
            let brace = cursor_before.and_then(|c| matching_brace(&tab.text, c));
            // The editor fills its panel, so its background ends at the
            // panel's edge (rounded down, so the panel never grows).
            let row_height = ui.ctx().fonts_mut(|f| f.row_height(&font)).max(1.0);
            let fill_rows = (((ui.available_height() - 8.0) / row_height).floor() as usize).max(1);
            scroll.id_salt(("sql_scroll", tab.id)).auto_shrink(false).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    // Line numbers
                    let lines = tab.text.split('\n').count().max(1);
                    let numbers: String = (1..=lines).map(|n| format!("{n}\n")).collect();
                    ui.add(egui::Label::new(RichText::new(numbers.trim_end()).font(font.clone()).color(Color32::GRAY)).selectable(false));
                    let highlighting = Highlighting { colors: &colors, tables: &tables, quotes, error, marks: &marks, brace };
                    let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                        let mut job = highlight(buf.as_str(), &font, &highlighting, None);
                        if wrap != WrapLines::Never {
                            job.wrap.max_width = wrap_width;
                            job.wrap.break_anywhere = wrap == WrapLines::Character;
                        }
                        ui.ctx().fonts_mut(|f| f.layout_job(job))
                    };
                    // The background and the current line are painted
                    // below the text once the editor's size is known.
                    let background = ui.painter().add(egui::Shape::Noop);
                    ui.visuals_mut().selection.bg_fill = colors.selection_bg;
                    ui.visuals_mut().selection.stroke.color = colors.selection_fg;
                    let output = egui::TextEdit::multiline(&mut tab.text)
                        .id(editor_id)
                        .code_editor()
                        .font(font.clone())
                        .text_color(colors.foreground)
                        .background_color(Color32::TRANSPARENT)
                        .lock_focus(true)
                        .desired_width(f32::INFINITY)
                        .desired_rows(fill_rows)
                        .hint_text(tr("Type SQL here, then press F5 or Ctrl+Return to execute it."))
                        .layouter(&mut layouter)
                        .show(ui);
                    paint_editor_extras(ui, &output, &tab.text, &font, &highlighting, background, wrap);
                    let cursor_after = output.cursor_range.filter(|r| r.primary == r.secondary).map(|r| char_to_byte(&tab.text, r.primary.index.0));
                    if cursor_after != cursor_before {
                        ui.ctx().request_repaint();
                    }
                    if output.response.changed() {
                        tab.modified = true;
                        tab.error_range = None;
                        marks_stale = true;
                    }
                    editor_context_menu(&output.response, editor_id, tab, &mut editor_action);
                    // A name or statement dragged from the schema tree is
                    // inserted where it is dropped.
                    if let Some(drop) = output.response.dnd_release_payload::<super::structure::SqlDrop>() {
                        let pos = ui.input(|i| i.pointer.interact_pos()).unwrap_or(output.galley_pos);
                        let ccursor = output.galley.cursor_from_pos(pos - output.galley_pos);
                        let at = char_to_byte(&tab.text, ccursor.index.0);
                        tab.text.insert_str(at, &drop.0);
                        tab.modified = true;
                        let end = at + drop.0.len();
                        SELECTION.with(|s| *s.borrow_mut() = Some((tab.id, end, end)));
                        set_editor_cursor(ui.ctx(), editor_id, &tab.text, end, end);
                    } else if output.response.dnd_hover_payload::<super::structure::SqlDrop>().is_some() {
                        ui.painter().rect_stroke(output.response.rect, 2.0, ui.visuals().selection.stroke, egui::StrokeKind::Inside);
                    }
                    let mut cursor_byte = None;
                    if let Some(range) = output.cursor_range {
                        let a = char_to_byte(&tab.text, range.primary.index.0);
                        let b = char_to_byte(&tab.text, range.secondary.index.0);
                        SELECTION.with(|s| *s.borrow_mut() = Some((tab.id, a.min(b), a.max(b))));
                        if a == b {
                            cursor_byte = Some((a, range.primary));
                        }
                    }
                    // Open or update the popup while typing a word of at
                    // least three letters, after "table.", or on Ctrl+Space.
                    match cursor_byte {
                        Some((cur, _)) if (output.response.changed() && auto_completion) || force_completion => {
                            completion = completions_with(&tab.text, cur, schema, completion_style)
                                .filter(|(start, _)| force_completion || cur - start >= 3 || tab.text[..*start].ends_with('.'))
                                .map(|(start, items)| Completion { tab_id: tab.id, start, cursor: cur, items, selected: 0, pos: None, rect: None });
                        }
                        // The cursor moved elsewhere: close the popup.
                        Some((cur, _)) if completion.as_ref().is_some_and(|c| c.cursor != cur) => completion = None,
                        // The editor lost the focus (Escape, a click elsewhere), unless
                        // the mouse is on the popup to pick a suggestion.
                        None => {
                            let pointer = ui.input(|i| i.pointer.hover_pos());
                            if !completion.as_ref().is_some_and(|c| c.rect.zip(pointer).is_some_and(|(r, p)| r.contains(p))) {
                                completion = None;
                            }
                        }
                        _ => {}
                    }
                    if let (Some(c), Some((_, ccursor))) = (completion.as_mut(), cursor_byte) {
                        c.pos = Some(output.galley_pos + output.galley.pos_from_cursor(ccursor).left_bottom().to_vec2());
                    }
                    // Call tip: the arguments of the function being typed.
                    if let (Some((cur, ccursor)), true) = (cursor_byte, completion.is_none()) && let Some(tip) = call_tip(&tab.text, cur) {
                        let pos = output.galley_pos + output.galley.pos_from_cursor(ccursor).left_bottom().to_vec2();
                        egui::Area::new(egui::Id::unique(("sql_call_tip", tab.id)))
                            .order(egui::Order::Tooltip)
                            .fixed_pos(pos)
                            .interactable(false)
                            .show(ui.ctx(), |ui| {
                                egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(RichText::new(tip).font(font.clone())));
                            });
                    }
                    // Draw the popup below the cursor.
                    if let Some((c, pos)) = completion.as_mut().and_then(|c| c.pos.map(|p| (c, p))) {
                        let mut chosen = None;
                        let area = egui::Area::new(egui::Id::unique(("sql_completion", tab.id)))
                            .order(egui::Order::Foreground)
                            .fixed_pos(pos)
                            .show(ui.ctx(), |ui| {
                                egui::Frame::popup(ui.style()).show(ui, |ui| {
                                    for (i, item) in c.items.iter().enumerate() {
                                        if ui.selectable_label(i == c.selected, RichText::new(item).font(font.clone())).clicked() {
                                            chosen = Some(item.clone());
                                        }
                                    }
                                });
                            });
                        c.rect = Some(area.response.rect);
                        if let Some(item) = chosen {
                            accept_completion(ui.ctx(), editor_id, tab, c, &item);
                            completion = None;
                        }
                    }
                });
            });
    };
    if horizontal_tiling {
        egui::Panel::left(("sql_editor_panel_left", tab_id)).resizable(true).default_size(420.0).size_range(150.0..=2000.0).show(ui, editor_panel);
    } else {
        egui::Panel::top(("sql_editor_panel", tab_id)).resizable(true).default_size(260.0).size_range(80.0..=2000.0).show(ui, editor_panel);
    }

    app.execute.completion = completion;
    if marks_stale {
        // The marks and the search range no longer fit the edited text.
        app.execute.find.marked = None;
        app.execute.find.in_selection = None;
    }

    // Results
    egui::CentralPanel::default().show(ui, |ui| {
        section(ui, tr("Results"), |ui| {
            if let (Some(db), Some(grid)) = (app.db.as_ref(), tab.grid.as_mut()) {
                let events = grid.show(ui, db, &grid_options);
                for e in events {
                    match e {
                        GridEvent::QueryChanged => {
                            grid.reload(db);
                            if grid.cursor.is_some() {
                                app.docks.cell.load_from_grid(db, grid);
                            }
                        }
                        GridEvent::SelectionChanged => app.docks.cell.load_from_grid(db, grid),
                        // Query results are read-only.
                        _ => {}
                    }
                }
            }
        });
    });

    match editor_action {
        Some(EditorAction::Find) => app.execute.open_find(false),
        Some(EditorAction::Replace) => app.execute.open_find(true),
        Some(EditorAction::Comment) => app.execute.toggle_comment_current(),
        Some(EditorAction::Print) => app.print(),
        None => {}
    }
    if let Some(mode) = run {
        app.execute_sql(mode);
    }
}

/// A framed part of the Execute SQL tab with a title strip, so that the
/// results and the messages stand apart from the editor. It fills the
/// space it is given.
fn section(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    let visuals = ui.visuals().clone();
    egui::Frame::new()
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(4.0)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::Frame::new()
                .fill(visuals.faint_bg_color)
                .corner_radius(egui::CornerRadius { nw: 4, ne: 4, sw: 0, se: 0 })
                .inner_margin(egui::Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(title).strong());
                });
            let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().rect_filled(line, 0.0, visuals.widgets.noninteractive.bg_stroke.color);
            egui::Frame::new().inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                add(ui);
            });
        });
}

#[cfg(test)]
mod tests {
    use eframe::egui;
    use super::{completions, find_regex, find_text, replace_all_text, run_plan, toggle_comment, ExecMode, ExecuteState};
    use crate::db::Database;

    /// Rename, Duplicate, Close and moving of SQL tabs, switching tabs and
    /// the unsaved-changes check.
    #[test]
    fn tab_management() {
        let mut s = ExecuteState::new();
        s.tabs[0].text = "SELECT 1;".into();
        s.duplicate_tab(0);
        assert_eq!(s.tab_count(), 2);
        assert_eq!(s.tab_info(1).unwrap().0, "SQL 1 (1)");
        assert_eq!(s.tabs[1].text, "SELECT 1;");
        s.duplicate_tab(0);
        assert_eq!(s.tab_info(2).unwrap().0, "SQL 1 (2)", "the next free number");
        s.rename_tab(2, "  Report  ");
        s.rename_tab(1, "   ");
        assert_eq!(s.tab_info(2).unwrap().0, "Report");
        assert_eq!(s.tab_info(1).unwrap().0, "SQL 1 (1)", "an empty name is ignored");
        assert_eq!(s.current_index(), 2);
        s.move_tab(2, 0);
        assert_eq!(s.tab_info(0).unwrap().0, "Report");
        assert_eq!(s.current_index(), 0, "the shown tab stays shown");
        s.step_tab(false);
        assert_eq!(s.current_index(), 2, "wraps around");
        s.step_tab(true);
        assert_eq!(s.current_index(), 0);
        s.close_tab(0);
        assert_eq!(s.tab_count(), 2);
        s.close_tab(0);
        s.close_tab(0);
        assert_eq!(s.tab_count(), 1, "the last tab is replaced by an empty one");

        assert!(!s.needs_saving(true));
        s.tabs[0].text = "SELECT 2;".into();
        s.tabs[0].modified = true;
        assert!(s.needs_saving(true));
        assert!(!s.needs_saving(false), "unattached tabs only count with the prompt setting");
        s.mark_saved_in_project();
        assert!(!s.needs_saving(true));
    }

    /// A file changed by another program is reloaded unless the tab has
    /// changes of its own.
    #[test]
    fn sql_files_changed_on_disk() {
        let dir = crate::test_dir("sql_reload");
        let path = dir.join("a.sql");
        std::fs::write(&path, "SELECT 1;").unwrap();
        let mut s = ExecuteState::new();
        let mut message = None;
        s.open_file(&path, &mut message);
        assert_eq!(s.current_text(), "SELECT 1;");
        // Make the modification time differ even on coarse file systems.
        std::fs::write(&path, "SELECT 2;").unwrap();
        s.tabs[0].file_mtime = Some(std::time::UNIX_EPOCH);
        assert_eq!(s.check_files(), None);
        assert_eq!(s.current_text(), "SELECT 2;", "reloaded");
        s.tabs[0].text.push_str(" -- mine");
        s.tabs[0].modified = true;
        s.tabs[0].file_mtime = Some(std::time::UNIX_EPOCH);
        s.last_file_check = None;
        let id = s.tabs[0].id;
        assert_eq!(s.check_files(), Some(id), "asks for a changed tab");
        s.ignore_file_change(id);
        s.last_file_check = None;
        assert_eq!(s.check_files(), None);
        assert_eq!(s.current_text(), "SELECT 2; -- mine");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn find_all_marks_matches() {
        let mut s = ExecuteState::new();
        s.tabs[0].text = "select a, A from aa".into();
        s.find.query = "a".into();
        s.find_all();
        let id = s.tabs[0].id;
        assert_eq!(s.find.marked, Some((id, vec![(7, 8), (10, 11), (17, 18), (18, 19)])));
        s.find.whole_words = true;
        s.find_all();
        assert_eq!(s.find.marked, Some((id, vec![(7, 8), (10, 11)])));
        let colors = crate::gui::theme::syntax_colors(&egui::Visuals::light(), &Default::default());
        let tables = Default::default();
        let h = super::Highlighting { colors: &colors, tables: &tables, quotes: crate::config::IdentifierQuotes::Double, error: None, marks: &[(1, 3)], brace: None };
        let job = super::highlight(&s.tabs[0].text, &egui::FontId::monospace(12.0), &h, None);
        let text: String = job.sections.iter().map(|sec| &job.text[sec.byte_range.start.0..sec.byte_range.end.0]).collect();
        assert_eq!(text, s.tabs[0].text, "marks split tokens without losing text");
        assert!(job.sections.iter().any(|sec| &job.text[sec.byte_range.start.0..sec.byte_range.end.0] == "el" && sec.format.background != egui::Color32::TRANSPARENT));
    }

    /// Keywords, functions, tables, other names and strings
    /// each have their colour; double quotes are strings unless they are
    /// the quotes for identifiers.
    #[test]
    fn highlighting_classes() {
        let colors = crate::gui::theme::syntax_colors(&egui::Visuals::light(), &Default::default());
        let tables = std::collections::HashSet::from(["users".to_owned()]);
        let text = "SELECT count(x), \"q\" FROM Users -- c";
        let color_of = |quotes, word: &str| {
            let h = super::Highlighting { colors: &colors, tables: &tables, quotes, error: None, marks: &[], brace: None };
            let job = super::highlight(text, &egui::FontId::monospace(12.0), &h, None);
            job.sections.iter().find(|sec| &job.text[sec.byte_range.start.0..sec.byte_range.end.0] == word).map(|sec| sec.format.color)
        };
        assert_eq!(color_of(crate::config::IdentifierQuotes::Double, "SELECT"), Some(colors.keyword.color));
        assert_eq!(color_of(crate::config::IdentifierQuotes::Double, "count"), Some(colors.function.color));
        assert_eq!(color_of(crate::config::IdentifierQuotes::Double, "x"), Some(colors.identifier.color));
        assert_eq!(color_of(crate::config::IdentifierQuotes::Double, "Users"), Some(colors.table.color));
        assert_eq!(color_of(crate::config::IdentifierQuotes::Double, "\"q\""), Some(colors.identifier.color));
        assert_eq!(color_of(crate::config::IdentifierQuotes::Grave, "\"q\""), Some(colors.string.color));
        assert_eq!(color_of(crate::config::IdentifierQuotes::Double, "-- c"), Some(colors.comment.color));
        // The bold overlay holds only the bold text.
        let h = super::Highlighting { colors: &colors, tables: &tables, quotes: crate::config::IdentifierQuotes::Double, error: None, marks: &[], brace: None };
        let overlay = super::highlight(text, &egui::FontId::monospace(12.0), &h, Some(None));
        let visible: String = overlay.sections.iter().filter(|sec| sec.format.color != egui::Color32::TRANSPARENT).map(|sec| &overlay.text[sec.byte_range.start.0..sec.byte_range.end.0]).collect();
        assert_eq!(visible, "SELECTcountFROMUsers");
    }

    #[test]
    fn brace_matching() {
        use super::matching_brace;
        let t = "f(a, (b), ')') x(";
        assert_eq!(matching_brace(t, 2), Some((1, Some(13))), "after the opening parenthesis");
        assert_eq!(matching_brace(t, 14), Some((13, Some(1))), "after the closing one");
        assert_eq!(matching_brace(t, 5), Some((5, Some(7))), "before an opening one");
        assert_eq!(matching_brace(t, 17), Some((16, None)), "unmatched");
        assert_eq!(matching_brace(t, 3), None);
        assert_eq!(matching_brace(t, 11), None, "parentheses in strings do not count");
    }

    #[test]
    fn selection_only() {
        let mut s = ExecuteState::new();
        s.tabs[0].text = "a a [a a] a".into();
        let id = s.tabs[0].id;
        s.find.in_selection = Some((id, 4, 9));
        s.find.query = "a".into();
        s.find_all();
        assert_eq!(s.find.marked, Some((id, vec![(5, 6), (7, 8)])));
        s.find.replacement = "bb".into();
        s.replace_all();
        assert_eq!(s.current_text(), "a a [bb bb] a");
        assert_eq!(s.find.in_selection, Some((id, 4, 11)));
    }

    /// Without Wrap around the search stops at the end of the text.
    #[test]
    fn find_without_wrap_around() {
        let mut s = ExecuteState::new();
        s.tabs[0].text = "x a x".into();
        let id = s.tabs[0].id;
        s.find.query = "x".into();
        s.find.no_wrap = true;
        // The editor shows the found text selected.
        let select = |a: usize, b: usize| super::SELECTION.with(|x| *x.borrow_mut() = Some((id, a, b)));
        select(4, 5);
        s.find_next(true);
        assert_eq!(s.find.message, "Not found");
        s.find_next(false);
        assert_eq!(s.pending_select, Some((id, 0, 1)));
        select(0, 1);
        s.find.message.clear();
        s.find_next(false);
        assert_eq!(s.find.message, "Not found");
        s.find.no_wrap = false;
        s.find_next(false);
        assert_eq!(s.pending_select, Some((id, 4, 5)), "wraps around");
    }

    /// Ctrl+H opens the Find and Replace dialog; Search backwards turns
    /// F3 and Replace around.
    #[test]
    fn find_and_replace_dialog() {
        let mut s = ExecuteState::new();
        s.tabs[0].text = "x a x a x".into();
        let id = s.tabs[0].id;
        s.open_find(true);
        assert!(s.find.dialog && !s.find.open);
        s.find.query = "x".into();
        s.find.backwards = true;
        let select = |a: usize, b: usize| super::SELECTION.with(|x| *x.borrow_mut() = Some((id, a, b)));
        select(4, 5);
        s.find_again(false);
        assert_eq!(s.pending_select, Some((id, 0, 1)), "F3 goes backwards");
        s.find_again(true);
        assert_eq!(s.pending_select, Some((id, 8, 9)), "Shift+F3 goes forwards");
        // Replace the selected match, then select the one before it.
        select(8, 9);
        s.find.replacement = "y".into();
        s.replace_current();
        assert_eq!(s.current_text(), "x a x a y");
        assert_eq!(s.pending_select, Some((id, 4, 5)));
    }

    #[test]
    fn call_tips_and_help_pages() {
        use super::{call_tip, help_url};
        let t = "SELECT substr(name, 1, max(2, 3";
        assert_eq!(call_tip(t, t.len()), Some("max(X, Y, …)"));
        assert_eq!(call_tip(t, 21), Some("substr(X, Y, Z) or substr(X, Y)"));
        assert_eq!(call_tip("SELECT abs(1) + 2", 17), None);
        assert_eq!(call_tip("SELECT f(1", 10), None, "unknown function");
        assert_eq!(help_url("  -- x\n create unique index i on t(a)"), "https://sqlite.org/lang_createindex.html");
        assert_eq!(help_url("drop view v"), "https://sqlite.org/lang_dropview.html");
        assert_eq!(help_url("pragma x"), "https://sqlite.org/pragma.html");
    }

    #[test]
    fn find_with_regular_expressions() {
        let t = "select a from T; SELECT ab FROM t;";
        let re = regex::RegexBuilder::new(r"\ba\b").build().unwrap();
        assert_eq!(find_regex(t, &re, 0, true), Some((7, 8)));
        assert_eq!(find_regex(t, &re, 8, true), Some((7, 8)), "whole words skip 'ab' and wrap");
        let re = regex::RegexBuilder::new("select").case_insensitive(true).build().unwrap();
        assert_eq!(find_regex(t, &re, 34, false), Some((17, 23)));
        let mut s = ExecuteState::new();
        s.tabs[0].text = t.into();
        s.find.query = "(a+)b".into();
        s.find.regex = true;
        s.find.replacement = "<$1>".into();
        s.replace_all();
        assert_eq!(s.current_text(), "select a from T; SELECT <a> FROM t;");
        s.find.query = "t".into();
        s.find.regex = false;
        s.find.whole_words = true;
        s.find.case_sensitive = true;
        s.find.replacement = "$x".into();
        s.replace_all();
        assert_eq!(s.current_text(), "select a from T; SELECT <a> FROM $x;", "plain replacement text");
    }

    #[test]
    fn auto_completion() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE customers (id INTEGER, \"full name\" TEXT, city TEXT); CREATE TABLE \"order\" (cust_id INTEGER);").unwrap();
        let schema = db.schema().unwrap();
        let at_end = |t: &str| completions(t, t.len(), &schema);
        let (start, items) = at_end("SELECT * FROM cus").unwrap();
        assert_eq!(start, 14);
        assert_eq!(items[..2], ["customers", "cust_id"]);
        assert!(at_end("SELECT * FROM").is_none_or(|(_, i)| !i.contains(&"FROM".to_owned())), "the word itself is not offered");
        let (_, items) = at_end("sel").unwrap();
        assert_eq!(items, ["SELECT"]);
        let (_, items) = at_end("SELECT coa").unwrap();
        assert_eq!(items, ["coalesce("]);
        // After "table." only its columns; names that need quotes are quoted.
        let (start, items) = at_end("SELECT customers.").unwrap();
        assert_eq!(start, 17);
        assert_eq!(items, ["id", "\"full name\"", "city"]);
        assert_eq!(at_end("SELECT \"order\".c").unwrap().1, ["cust_id"]);
        db.connection().execute_batch("CREATE TABLE \"a\"\"b\" (inner_col INTEGER)").unwrap();
        let schema = db.schema().unwrap();
        assert_eq!(completions("SELECT \"a\"\"b\".in", 18, &schema).unwrap().1, ["inner_col"]);
        assert!(at_end("SELECT nothing.").is_none());
        assert!(at_end("SELECT ").is_none());
    }

    #[test]
    fn run_and_apply() {
        let mut db = Database::open_in_memory().unwrap();
        let mut state = ExecuteState::new();
        state.tabs[0].text = "CREATE TABLE t(x);\nINSERT INTO t VALUES (1), (2), (3);\nSELECT * FROM t WHERE x > 1;".into();
        let plan = state.plan(ExecMode::All).unwrap();
        let result = run_plan(&mut db, &plan);
        assert!(result.modified);
        state.apply(result, 100);
        let tab = &state.tabs[0];
        assert!(!tab.message_is_error, "{}", tab.message);
        assert!(tab.message.contains("2 rows returned"), "{}", tab.message);
        assert_eq!(tab.grid.as_ref().map(|g| g.total_rows), Some(2));

        // Errors select the offending token in the editor.
        state.tabs[0].text = "SELECT 1;\nSELEC 2;".into();
        let plan = state.plan(ExecMode::All).unwrap();
        state.apply(run_plan(&mut db, &plan), 100);
        assert!(state.tabs[0].message_is_error);
        assert!(state.tabs[0].message.contains("line 2, column 1"), "{}", state.tabs[0].message);
        assert_eq!(state.pending_select.map(|(_, a, b)| (a, b)), Some((10, 15)));
    }

    /// The result of the last query is shown even when statements without
    /// results follow; VACUUM and pragmas ask first when there
    /// are pending changes.
    #[test]
    fn last_query_result_and_commit_question() {
        let mut db = Database::open_in_memory().unwrap();
        let mut state = ExecuteState::new();
        state.tabs[0].text = "CREATE TABLE s(x); INSERT INTO s VALUES (1), (2); SELECT * FROM s; CREATE TABLE s3(y);".into();
        let plan = state.plan(ExecMode::All).unwrap();
        state.apply(run_plan(&mut db, &plan), 100);
        assert_eq!(state.tabs[0].grid.as_ref().map(|g| g.total_rows), Some(2), "{}", state.tabs[0].message);

        state.tabs[0].text = "DELETE FROM s; VACUUM;".into();
        let mut plan = state.plan(ExecMode::All).unwrap();
        assert!(plan.needs_commit_question(db.is_dirty()));
        plan.commit_pending = true;
        state.apply(run_plan(&mut db, &plan), 100);
        assert!(!state.tabs[0].message_is_error, "{}", state.tabs[0].message);
        assert!(!db.is_dirty(), "the changes were written before VACUUM");
        state.tabs[0].text = "VACUUM; PRAGMA defer_foreign_keys = 1;".into();
        assert!(!state.plan(ExecMode::All).unwrap().needs_commit_question(false), "VACUUM first, without changes");
    }

    /// Large SQL files are executed from the file.
    #[test]
    fn run_sql_file_in_pieces() {
        let dir = crate::test_dir("run_sql_file");
        let path = dir.join("big.sql");
        let mut text = String::from("BEGIN TRANSACTION;\nCREATE TABLE t(x TEXT);\nCREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1; END;\n");
        for i in 0..100_000 {
            text.push_str(&format!("INSERT INTO t VALUES ('ä; {i}');\n"));
        }
        text.push_str("COMMIT;\nINSERT INTO t VALUES ('last')");
        std::fs::write(&path, &text).unwrap();
        let mut db = Database::open_in_memory().unwrap();
        let mut state = ExecuteState::new();
        let plan = state.plan_file(&path);
        state.apply(run_plan(&mut db, &plan), 100);
        assert!(!state.tabs[0].message_is_error, "{}", state.tabs[0].message);
        let n: i64 = db.connection().query_row("SELECT count(*) FROM t", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 100_001);
        std::fs::write(&path, "CREATE TABLE u(a);\nINSERT INTO nowhere VALUES (1);").unwrap();
        let plan = state.plan_file(&path);
        state.apply(run_plan(&mut db, &plan), 100);
        assert!(state.tabs[0].message_is_error && state.tabs[0].message.contains("line 2"), "{}", state.tabs[0].message);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stop_interrupts_a_running_query() {
        let mut db = Database::open_in_memory().unwrap();
        let mut state = ExecuteState::new();
        state.tabs[0].text = "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c) SELECT count(*) FROM c;".into();
        let plan = state.plan(ExecMode::All).unwrap();
        let interrupt = db.connection().get_interrupt_handle();
        let worker = std::thread::spawn(move || run_plan(&mut db, &plan));
        std::thread::sleep(std::time::Duration::from_millis(200));
        interrupt.interrupt();
        let result = worker.join().unwrap();
        state.apply(result, 100);
        assert!(state.tabs[0].message_is_error);
        assert!(state.tabs[0].message.contains("interrupt"), "{}", state.tabs[0].message);
    }

    #[test]
    fn find_and_replace() {
        let t = "select a from T; SELECT b FROM t;";
        assert_eq!(find_text(t, "SELECT", 0, true, false), Some((0, 6)));
        assert_eq!(find_text(t, "SELECT", 1, true, false), Some((17, 23)));
        assert_eq!(find_text(t, "SELECT", 1, true, true), Some((17, 23)));
        assert_eq!(find_text(t, "SELECT", 18, true, false), Some((0, 6)), "wraps around");
        assert_eq!(find_text(t, "from", 33, false, false), Some((26, 30)));
        assert_eq!(find_text(t, "nope", 0, true, false), None);
        assert_eq!(find_text("ÅÄÖ åäö", "åä", 0, true, false), Some((0, 4)));
        assert_eq!(replace_all_text(t, "t", "x", true), ("selecx a from T; SELECT b FROM x;".into(), 2));
        assert_eq!(replace_all_text(t, "from", "FROM", false).1, 2);
    }

    #[test]
    fn comment_toggling() {
        let sql = "SELECT 1;\n  SELECT 2;\n\nSELECT 3;";
        // Cursor inside the second line only.
        let one = toggle_comment(sql, 14, 14);
        assert_eq!(one, "SELECT 1;\n  -- SELECT 2;\n\nSELECT 3;");
        assert_eq!(toggle_comment(&one, 14, 14), sql);
        // A selection over all lines; empty lines stay empty.
        let all = toggle_comment(sql, 0, sql.len());
        assert_eq!(all, "-- SELECT 1;\n  -- SELECT 2;\n\n-- SELECT 3;");
        assert_eq!(toggle_comment(&all, 0, all.len()), sql);
        // Mixed lines are commented, not uncommented.
        assert_eq!(toggle_comment("--a\nb", 0, 5), "-- --a\n-- b");
        // A selection ending at the start of a line does not include that line.
        assert_eq!(toggle_comment("a\nb", 0, 2), "-- a\nb");
    }
}
