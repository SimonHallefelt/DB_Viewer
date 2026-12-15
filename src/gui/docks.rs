//! Dock panels on the right side of the main window: Edit Database Cell,
//! SQL Log and DB Schema.

use crate::i18n::tr;
use crate::trf;
use super::grid::DataGrid;
use super::{browse, structure, App, MainTab};
use crate::cell_format;
use crate::config::{DockId, DockPlace};
use crate::db::{Database, LogSource};
use eframe::egui::{self, RichText};
use rusqlite::types::Value;

/// Largest file that can be imported into a single cell.
const MAX_CELL_IMPORT: u64 = 256 * 1024 * 1024;
/// Largest binary value that can be edited as hex.
const MAX_HEX_EDIT: usize = 1024 * 1024;
/// How much of a larger value the hex view shows.
const MAX_HEX_PREVIEW: usize = 64 * 1024;


#[derive(Default)]
pub struct DockState {
    pub cell: CellEditor,
    pub plot: super::plot::PlotState,
    /// The selected tab of the docks at each place (Right, Left, Bottom,
    /// Top).
    selected: [DockId; 4],
    log_source: Option<LogSource>,
    pub ctx: Option<egui::Context>,
    /// Edit Database Cell: wrap long lines (on by default).
    no_wrap: bool,
    /// Rectangle of the Edit Database Cell panel in the last frame (tests).
    pub cell_panel_rect: Option<egui::Rect>,
    /// The last file opened in an external application (removed when the
    /// next one is made).
    open_file: Option<std::path::PathBuf>,
    /// The cell (row, column) whose data `open_file` holds while it is
    /// edited in another application; its changes can be applied.
    external_cell: Option<(usize, usize)>,
    /// The installed applications for Open with (read when first needed).
    applications: Option<Vec<super::open_with::Application>>,
}

impl DockState {
    pub fn set_no_wrap(&mut self, no_wrap: bool) {
        self.no_wrap = no_wrap;
    }
}

/// The editor modes of the Edit Database Cell dock.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CellMode {
    #[default]
    Text,
    /// Right-to-left text (shown right-aligned).
    RtlText,
    Binary,
    Image,
    Json,
    Xml,
    /// An SQL expression that is evaluated; its result is stored.
    Evaluation,
}

impl CellMode {
    const ALL: [CellMode; 7] = [CellMode::Text, CellMode::RtlText, CellMode::Binary, CellMode::Image, CellMode::Json, CellMode::Xml, CellMode::Evaluation];

    fn label(self) -> &'static str {
        match self {
            CellMode::Text => tr("Text"),
            CellMode::RtlText => tr("RTL Text"),
            CellMode::Evaluation => tr("Evaluation"),
            CellMode::Binary => tr("Binary"),
            CellMode::Image => tr("Image"),
            CellMode::Json => "JSON",
            CellMode::Xml => "XML",
        }
    }

    /// The mode that suits a value.
    fn for_value(value: &Value) -> CellMode {
        match value {
            Value::Blob(b) if cell_format::image_format(b).is_some() => CellMode::Image,
            // Like the grid: text without NUL bytes.
            Value::Blob(b) => match crate::sql::blob_text(b) {
                Some(t) => Self::for_text(t),
                None => CellMode::Binary,
            },
            Value::Text(t) => Self::for_text(t),
            _ => CellMode::Text,
        }
    }

    fn for_text(t: &str) -> CellMode {
        let s = t.trim_start();
        if (s.starts_with('{') || s.starts_with('[')) && cell_format::check_json(t).is_ok() {
            CellMode::Json
        } else if s.starts_with('<') && cell_format::check_xml(t).is_ok() {
            CellMode::Xml
        } else {
            CellMode::Text
        }
    }
}

/// Options of the Edit Database Cell dock that are kept from cell to cell.
#[derive(Clone, Copy)]
pub struct CellOptions {
    /// Choose the mode from the data (on by default).
    pub auto_switch: bool,
    /// The mode chosen by the user when Auto-switch is off.
    pub mode: CellMode,
    /// JSON and XML: pretty-print on loading, compact on saving.
    pub auto_format: bool,
    /// JSON with auto-format: sort the keys of objects.
    pub sort_keys: bool,
}

impl Default for CellOptions {
    fn default() -> Self {
        CellOptions { auto_switch: true, mode: CellMode::Text, auto_format: true, sort_keys: false }
    }
}

/// State of the "Edit Database Cell" dock.
/// Edits of a cell that was left without applying them: the record is
/// remembered by its key and column name, so they go to that cell even
/// when filters or the sort order have moved it.
#[derive(Clone, Debug)]
pub struct UnsavedCell {
    pub table: Option<String>,
    /// The cell's position when it was left.
    pub row: usize,
    pub col: usize,
    pub key: Vec<Value>,
    pub column: String,
    pub value: Value,
}

#[derive(Default)]
pub struct CellEditor {
    pub options: CellOptions,
    /// Grid position of the cell being shown.
    pub(super) position: Option<(usize, usize)>,
    pub(super) column: String,
    /// The value in the database.
    original: Option<Value>,
    /// The value shown: the original or one changed in another mode.
    current: Option<Value>,
    mode: CellMode,
    /// The editor text (hex digits in Binary mode).
    text: String,
    /// The text cannot be edited (binary data in a text mode, or too large
    /// for the hex editor).
    locked: Option<String>,
    editable: bool,
    modified: bool,
    /// Image mode: the decoded image, created when it is first drawn.
    image: Option<Result<(egui::TextureHandle, [usize; 2]), String>>,
    /// The text checked last and what is wrong with it (JSON, XML and hex).
    checked: Option<(String, Option<String>)>,
    /// The table of the grid the cell belongs to (for unsaved edits).
    pub(super) table: Option<String>,
    /// The key of the cell's row (for unsaved edits).
    pub(super) key: Vec<Value>,
    /// Unapplied edits of the cell that was left. The user is asked whether
    /// to apply them.
    pub(super) unsaved: Option<UnsavedCell>,
    /// Apply was pressed for JSON or XML that is not valid: ask first.
    confirm_invalid: bool,
    /// Image mode: zoom factor (`None`: fit to the panel).
    zoom: Option<f32>,
}

impl CellEditor {
    /// Edits in the editor that were not applied become `unsaved`, so that
    /// the user is asked about them (before quitting). Returns
    /// whether there were such edits.
    pub fn keep_unapplied(&mut self) -> bool {
        if !(self.modified && self.editable && self.locked.is_none()) {
            return false;
        }
        let Some((row, col)) = self.position else { return false };
        let Some(value) = self.edited_value().ok().filter(|v| Some(v) != self.original.as_ref()) else { return false };
        self.unsaved = Some(UnsavedCell { table: self.table.clone(), row, col, key: self.key.clone(), column: self.column.clone(), value });
        self.modified = false;
        true
    }

    fn load(&mut self, value: Option<Value>, position: Option<(usize, usize)>, column: String, editable: bool) {
        let options = self.options;
        // Leaving a cell with edits that were not applied asks first.
        let unsaved = match (self.modified && self.editable && self.locked.is_none() && position != self.position, self.position) {
            (true, Some((r, c))) => self
                .edited_value()
                .ok()
                .filter(|v| Some(v) != self.original.as_ref())
                .map(|value| UnsavedCell { table: self.table.clone(), row: r, col: c, key: self.key.clone(), column: self.column.clone(), value }),
            _ => None,
        }
        .or(self.unsaved.take());
        let zoom = self.zoom;
        *self = CellEditor { options, position, column, editable, unsaved, zoom, ..Default::default() };
        let Some(value) = value else { return };
        let mode = if options.auto_switch { CellMode::for_value(&value) } else { options.mode };
        self.original = Some(value.clone());
        self.current = Some(value);
        self.show_as(mode);
    }

    /// Show `current` in `mode`.
    fn show_as(&mut self, mode: CellMode) {
        self.mode = mode;
        self.image = None;
        self.checked = None;
        self.locked = None;
        self.text.clear();
        let bytes: Option<Vec<u8>> = match &self.current {
            None | Some(Value::Null) => None,
            Some(Value::Integer(i)) => Some(i.to_string().into_bytes()),
            Some(Value::Real(f)) => Some(crate::sql::real_text(*f).into_bytes()),
            Some(Value::Text(t)) => Some(t.clone().into_bytes()),
            Some(Value::Blob(b)) => Some(b.clone()),
        };
        let Some(bytes) = bytes else { return };
        if mode == CellMode::Evaluation {
            // The value as an SQL literal, to be changed into an expression.
            self.text = self.current.as_ref().map(crate::sql::value_to_sql_literal).unwrap_or_default();
            return;
        }
        match mode {
            CellMode::Evaluation => {}
            CellMode::Text | CellMode::RtlText | CellMode::Json | CellMode::Xml => match String::from_utf8(bytes) {
                Ok(t) => {
                    let pretty = match mode {
                        CellMode::Json if self.options.auto_format && self.options.sort_keys => cell_format::sort_json_keys(&t).and_then(|s| cell_format::format_json(&s)),
                        CellMode::Json if self.options.auto_format && cell_format::check_json(&t).is_ok() => cell_format::format_json(&t),
                        CellMode::Xml if self.options.auto_format => cell_format::format_xml(&t),
                        _ => None,
                    };
                    self.text = pretty.unwrap_or(t);
                }
                Err(_) => self.locked = Some(tr("Binary data cannot be shown as text. Use the Binary or Image mode.").into()),
            },
            CellMode::Binary => {
                if bytes.len() > MAX_HEX_EDIT {
                    self.text = cell_format::to_hex(&bytes[..MAX_HEX_PREVIEW]);
                    self.text.push_str(&format!("\n{}", trf!("… ({n} more bytes)", n = bytes.len() - MAX_HEX_PREVIEW)));
                    self.locked = Some(trf!("Values larger than {n} MiB cannot be edited as hex. Use Import and Export.", n = MAX_HEX_EDIT / (1024 * 1024)));
                } else {
                    self.text = cell_format::to_hex(&bytes);
                }
            }
            CellMode::Image => {}
        }
    }

    /// The value the editor holds now, as it would be applied.
    fn edited_value(&self) -> Result<Value, String> {
        // Text edited in a BLOB that held text stays a BLOB.
        let typed = |text: String| if matches!(self.original, Some(Value::Blob(_))) { Value::Blob(text.into_bytes()) } else { Value::Text(text) };
        match self.mode {
            CellMode::Text | CellMode::RtlText => Ok(typed(self.text.clone())),
            // Evaluated when it is applied (it needs the database).
            CellMode::Evaluation => Ok(Value::Text(self.text.clone())),
            CellMode::Json => {
                cell_format::check_json(&self.text).map_err(|e| trf!("Invalid JSON: {e}", e))?;
                Ok(typed(if self.options.auto_format { cell_format::compact_json(&self.text) } else { self.text.clone() }))
            }
            CellMode::Xml => {
                cell_format::check_xml(&self.text).map_err(|e| trf!("Invalid XML: {e}", e))?;
                let text = if self.options.auto_format { cell_format::compact_xml(&self.text).unwrap_or_else(|| self.text.clone()) } else { self.text.clone() };
                Ok(typed(text))
            }
            CellMode::Binary => cell_format::parse_hex(&self.text).map(Value::Blob).map_err(|e| trf!("Invalid hex data: {e}", e)),
            CellMode::Image => Ok(self.current.clone().unwrap_or(Value::Null)),
        }
    }

    /// Switch the mode; edits made so far are carried over.
    fn switch_mode(&mut self, mode: CellMode) -> Result<(), String> {
        if self.modified && self.locked.is_none() {
            self.current = Some(self.edited_value()?);
        }
        self.show_as(mode);
        Ok(())
    }

    /// What is wrong with the text in JSON, XML or Binary mode (cached
    /// until the text changes).
    fn problem(&mut self) -> Option<String> {
        if self.locked.is_some() || !matches!(self.mode, CellMode::Json | CellMode::Xml | CellMode::Binary) || self.current.as_ref().is_none_or(|v| *v == Value::Null) && self.text.is_empty() {
            return None;
        }
        if let Some((text, problem)) = &self.checked && *text == self.text {
            return problem.clone();
        }
        let problem = self.edited_value().err();
        self.checked = Some((self.text.clone(), problem.clone()));
        problem
    }

    /// Show no cell; the options are kept.
    pub fn clear(&mut self) {
        self.load(None, None, String::new(), false);
    }

    /// Follow the cursor of the Browse Data grid (editable).
    pub fn load_from_browse(&mut self, db: Option<&Database>, grid: &mut Option<DataGrid>) {
        let (Some(db), Some(grid)) = (db, grid.as_mut()) else {
            self.load(None, None, String::new(), false);
            return;
        };
        // Columns with a display format show computed text, which must not
        // be written back.
        let editable = grid.is_editable() && !grid.cursor.is_some_and(|(_, c)| grid.has_display_format(c));
        self.load_from(db, grid, editable);
    }

    /// Follow the cursor of a (read-only) query result grid.
    pub fn load_from_grid(&mut self, db: &Database, grid: &mut DataGrid) {
        self.load_from(db, grid, false);
    }

    fn load_from(&mut self, db: &Database, grid: &mut DataGrid, editable: bool) {
        let table = grid.query.table_name().map(str::to_owned);
        match grid.cursor {
            Some((r, c)) => {
                let value = grid.value_at(db, r, c);
                let column = grid.columns.get(c).cloned().unwrap_or_default();
                self.load(value, Some((r, c)), column, editable);
                self.table = table;
                self.key = grid.row(db, r).map(|row| row.key.clone()).unwrap_or_default();
            }
            None => self.load(None, None, String::new(), false),
        }
    }

    fn type_description(&self) -> String {
        let image = match &self.image {
            Some(Ok((_, [w, h]))) => format!("\n{}", trf!("Image: {w} × {h} pixels", w, h)),
            _ => String::new(),
        };
        match &self.current {
            None => String::new(),
            Some(Value::Null) => tr("Type of data currently in cell: NULL").into(),
            Some(Value::Integer(_)) | Some(Value::Real(_)) => trf!("Type of data currently in cell: Numeric\n{n} characters", n = self.text.chars().count()),
            Some(Value::Text(t)) => trf!("Type of data currently in cell: Text / Numeric\n{n} characters", n = t.chars().count()),
            Some(Value::Blob(b)) => trf!("Type of data currently in cell: Binary\n{n} bytes", n = b.len()) + &image,
        }
    }

    /// The bytes of the value (Export, Open in default application).
    fn bytes(&self) -> Vec<u8> {
        match &self.current {
            Some(Value::Blob(b)) => b.clone(),
            Some(Value::Null) | None => Vec::new(),
            Some(Value::Integer(i)) => i.to_string().into_bytes(),
            Some(Value::Real(f)) => crate::sql::real_text(*f).into_bytes(),
            Some(Value::Text(t)) => t.clone().into_bytes(),
        }
    }

    /// File name suggested by Export.
    fn export_name(&self) -> &'static str {
        match (&self.current, self.mode) {
            // BLOBs that hold text are named by the mode, like text.
            (Some(Value::Blob(b)), _) if crate::sql::blob_text(b).is_none() => match cell_format::image_format(b) {
                Some(image::ImageFormat::Png) => "cell.png",
                Some(image::ImageFormat::Jpeg) => "cell.jpg",
                Some(image::ImageFormat::Gif) => "cell.gif",
                Some(image::ImageFormat::Bmp) => "cell.bmp",
                Some(image::ImageFormat::Ico) => "cell.ico",
                _ => "cell.bin",
            },
            (_, CellMode::Json) => "cell.json",
            (_, CellMode::Xml) => "cell.xml",
            _ => "cell.txt",
        }
    }

    #[cfg(test)]
    pub fn test_state(&self) -> (CellMode, &str, bool) {
        (self.mode, &self.text, self.locked.is_some())
    }

    #[cfg(test)]
    pub fn test_edit(&mut self, text: &str) {
        self.text = text.to_owned();
        self.modified = true;
    }

    #[cfg(test)]
    pub fn test_switch(&mut self, mode: CellMode) -> Result<(), String> {
        self.switch_mode(mode)
    }

    #[cfg(test)]
    pub fn test_value(&mut self) -> Result<Value, String> {
        self.problem().map_or_else(|| self.edited_value(), Err)
    }
}

fn edit_cell_dock(app: &mut App, ui: &mut egui::Ui) {
    let read_only = browse::read_only_reason(app);
    let cell = &mut app.docks.cell;
    if cell.position.is_none() {
        ui.label(RichText::new(tr("Select a cell in Browse Data or in the results of Execute SQL.")).weak());
        return;
    }
    let editable = cell.editable && app.tab == MainTab::Browse;
    let read_only = if app.tab == MainTab::Browse { read_only } else { None };
    let mut apply: Option<Value> = None;
    let mut error: Option<String> = None;
    let mut wrap_changed = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Mode:"));
        let mut mode = cell.mode;
        egui::ComboBox::from_id_salt("cell_mode").width(80.0).selected_text(mode.label()).show_ui(ui, |ui| {
            for m in CellMode::ALL {
                ui.selectable_value(&mut mode, m, m.label());
            }
        });
        if mode != cell.mode {
            match cell.switch_mode(mode) {
                Ok(()) => {
                    cell.options.mode = mode;
                    // Choosing a mode by hand turns Auto-switch off.
                    cell.options.auto_switch = false;
                }
                Err(e) => error = Some(format!("{e}\n\n{}", tr("Correct it or undo the edit before switching the mode."))),
            }
        }
        ui.checkbox(&mut cell.options.auto_switch, tr("Auto-switch"))
            .on_hover_text(tr("Choose the mode that fits the data of each cell (text, binary, image, JSON or XML)"));
        if matches!(cell.mode, CellMode::Json | CellMode::Xml) && ui.checkbox(&mut cell.options.auto_format, tr("Auto-format"))
            .on_hover_text(tr("Indent the data when it is loaded and remove the indentation when it is saved"))
            .changed()
        {
            let modified = cell.modified;
            if !modified {
                cell.show_as(cell.mode);
            }
        }
        if cell.mode == CellMode::Json
            && cell.options.auto_format
            && ui.checkbox(&mut cell.options.sort_keys, tr("Sort Keys")).on_hover_text(tr("Sort the keys of JSON objects when the data is formatted")).changed()
            && !cell.modified
        {
            cell.show_as(cell.mode);
        }
        if let Some((r, _)) = cell.position {
            ui.label(RichText::new(trf!("Editing row={row}, column={column}", row = r + 1, column = cell.column)).weak());
        }
        if let Some(reason) = read_only {
            let (fill, text) = super::theme::notice_colors(ui.visuals().dark_mode, false);
            egui::Frame::new()
                .fill(fill)
                .corner_radius(3.0)
                .inner_margin(egui::Margin::symmetric(5, 1))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.add(super::icons::image_sized(ui.ctx(), super::icons::Icon::Lock, 14.0));
                    ui.label(RichText::new(tr("Read only")).color(text));
                })
                .response
                .on_hover_text(reason.text());
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(editable, super::icons::button(ui.ctx(), crate::config::ToolbarArea::EditCell, super::icons::Icon::Import, tr("Import…"))).on_hover_text(tr("Import a file into this cell")).clicked() {
            let dialog = super::file_dialog::new(super::file_dialog::Kind::Cell).add_filter(tr("All files"), &["*"]).add_filter(tr("Images"), &["png", "jpg", "jpeg", "gif", "bmp", "ico"]);
            super::file_dialog::pick_file(super::file_dialog::Kind::Cell, dialog, |app, path| match file_value(&path) {
                Ok(value) => browse::apply_from_dock(app, value),
                Err(e) => app.show_error(tr("Edit Database Cell"), e),
            });
        }
        if ui.add(super::icons::button(ui.ctx(), crate::config::ToolbarArea::EditCell, super::icons::Icon::Export, tr("Export…"))).on_hover_text(tr("Export the contents of this cell to a file")).clicked() {
            let dialog = super::file_dialog::new(super::file_dialog::Kind::Cell).set_file_name(cell.export_name());
            let bytes = cell.bytes();
            super::file_dialog::save_file(super::file_dialog::Kind::Cell, dialog, move |app, path| {
                if let Err(e) = std::fs::write(&path, bytes) {
                    app.show_error(tr("Edit Database Cell"), e.to_string());
                }
            });
        }
        if ui.add_enabled(editable, egui::Button::new(tr("Save file reference…"))).on_hover_text(tr("Store the name of a file in this cell instead of its contents")).clicked() {
            let dialog = super::file_dialog::new(super::file_dialog::Kind::Cell);
            super::file_dialog::pick_file(super::file_dialog::Kind::Cell, dialog, |app, path| browse::apply_from_dock(app, Value::Text(path.display().to_string())));
        }
        let ext = cell.export_name().rsplit('.').next().unwrap_or("bin").to_owned();
        if ui.add(super::icons::button(ui.ctx(), crate::config::ToolbarArea::EditCell, super::icons::Icon::OpenExternal, tr("Open in default application"))).on_hover_text(tr("Open the contents of this cell in the default application; changes saved there can be applied to the cell")).clicked() {
            match super::print::open_private_file("cell", &ext, &cell.bytes(), app.docks.open_file.as_deref()) {
                Ok(path) => {
                    app.docks.open_file = Some(path);
                    app.docks.external_cell = cell.position;
                }
                Err(e) => error = Some(e),
            }
        }
        // Open with: the installed applications for this kind of data. On
        // Windows the system's own "Open with" dialog lists them.
        let mut chosen: Option<super::open_with::Application> = None;
        if cfg!(windows) {
            if ui.button(tr("Open with…")).on_hover_text(tr("Open the contents of this cell in an application you choose")).clicked() {
                match super::print::write_private_file("cell", &ext, &cell.bytes(), app.docks.open_file.as_deref()).and_then(|path| {
                    crate::platform::choose_application(path.as_os_str()).map_err(|e| trf!("Could not start '{name}': {e}", name = "rundll32", e))?;
                    Ok(path)
                }) {
                    Ok(path) => {
                        app.docks.open_file = Some(path);
                        app.docks.external_cell = cell.position;
                    }
                    Err(e) => error = Some(e),
                }
            }
        } else {
            ui.menu_button(tr("Open with"), |ui| {
                let apps = app.docks.applications.get_or_insert_with(super::open_with::applications);
                let mime = super::open_with::mime_type(&ext);
                let (fitting, others): (Vec<_>, Vec<_>) = apps.iter().partition(|a| a.opens(mime));
                egui::ScrollArea::vertical().id_salt("open_with_list").max_height(360.0).show(ui, |ui| {
                    if fitting.is_empty() {
                        ui.label(RichText::new(tr("No application for this kind of data")).weak());
                    }
                    for a in fitting {
                        if ui.button(&a.name).clicked() {
                            chosen = Some(a.clone());
                        }
                    }
                });
                ui.separator();
                ui.menu_button(tr("Other Application"), |ui| {
                    egui::ScrollArea::vertical().id_salt("open_with_others").max_height(360.0).show(ui, |ui| {
                        for a in others {
                            if ui.button(&a.name).clicked() {
                                chosen = Some(a.clone());
                            }
                        }
                    });
                });
            })
            .response
            .on_hover_text(tr("Open the contents of this cell in an application you choose"));
        }
        if let Some(application) = chosen {
            match super::print::write_private_file("cell", &ext, &cell.bytes(), app.docks.open_file.as_deref()).and_then(|path| {
                application.launch(&path)?;
                Ok(path)
            }) {
                Ok(path) => {
                    app.docks.open_file = Some(path);
                    app.docks.external_cell = cell.position;
                }
                Err(e) => error = Some(e),
            }
        }
        // Open in application: the text of the cell is a link or the
        // name of a file.
        let link = cell_link(&cell.text).filter(|_| matches!(cell.current, Some(Value::Text(_))));
        if ui.add_enabled(link.is_some(), egui::Button::new(tr("Open in application"))).on_hover_text(tr("Open the link (http, https, ftp, mailto) or the file named in this cell")).clicked() && let Err(e) = link.map_or(Ok(()), |l| open_link(&l)) {
            error = Some(e);
        }
        if cell.mode == CellMode::Binary && ui.button(tr("Copy Hex and Characters")).on_hover_text("Ctrl+Shift+C").clicked() {
            ui.ctx().copy_text(hex_and_ascii(&cell.bytes()));
        }
        if ui.add(super::icons::button(ui.ctx(), crate::config::ToolbarArea::EditCell, super::icons::Icon::Print, tr("Print…"))).on_hover_text(tr("Text is printed from the web browser; images are opened in the image viewer to print them")).clicked() {
            let result = match (cell.mode, &cell.current) {
                // An image is opened as it is, in the default image viewer.
                (CellMode::Image, Some(Value::Blob(b))) if cell_format::image_format(b).is_some() => {
                    let ext = cell.export_name().rsplit('.').next().unwrap_or("png");
                    super::print::open_private_file("cell", ext, b, app.docks.open_file.as_deref())
                }
                _ => super::print::print_html(&super::print::text_html(&cell.column, &cell.text), app.docks.open_file.as_deref()),
            };
            match result {
                Ok(path) => app.docks.open_file = Some(path),
                Err(e) => error = Some(e),
            }
        }
        if ui.add_enabled(editable, super::icons::button(ui.ctx(), crate::config::ToolbarArea::EditCell, super::icons::Icon::SetNull, tr("Set as NULL"))).on_hover_text(tr("Set as NULL")).clicked() {
            apply = Some(Value::Null);
        }
        if cell.mode != CellMode::Image {
            let mut wrap = !app.docks.no_wrap;
            if ui.checkbox(&mut wrap, tr("Word wrap")).changed() {
                app.docks.no_wrap = !wrap;
                wrap_changed = Some(wrap);
            }
        }
    });
    // The word wrap choice is kept for the next start.
    if let Some(wrap) = wrap_changed {
        app.settings.editor_word_wrap = wrap;
        app.save_settings();
    }
    let cell = &mut app.docks.cell;
    // The data is open in another application: apply the saved new data
    // to the cell or cancel any changes.
    if let (Some(path), true) = (app.docks.open_file.clone(), app.docks.external_cell.is_some() && app.docks.external_cell == cell.position) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("The data of this cell is open in another application. Save it there, then apply it to the cell.")).weak());
            if ui.add_enabled(editable, egui::Button::new(tr("Apply Saved Data"))).on_hover_text(tr("Store the file saved in the other application in this cell")).clicked() {
                match file_value(&path) {
                    Ok(value) => apply = Some(value),
                    Err(e) => error = Some(e),
                }
            }
            if ui.button(tr("Close")).on_hover_text(tr("Keep the cell as it is")).clicked() {
                app.docks.external_cell = None;
            }
        });
    }
    let problem = cell.problem();
    // Invalid JSON or XML can still be applied after asking.
    let invalid_text = problem.is_some() && matches!(cell.mode, CellMode::Json | CellMode::Xml);
    let can_apply = editable && cell.modified && cell.locked.is_none() && (problem.is_none() || invalid_text);
    if cell.mode == CellMode::Binary && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::C)) {
        ui.ctx().copy_text(hex_and_ascii(&cell.bytes()));
    }
    // Ctrl+Return applies the edit (consumed before the text edit sees it).
    let text_id = egui::Id::unique("cell_editor_text");
    if can_apply && ui.memory(|m| m.has_focus(text_id)) && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
        apply = cell.edited_value().ok();
    }
    let text_height = (ui.available_height() - 80.0).max(60.0);
    if cell.mode == CellMode::Image {
        if cell.image.is_none() {
            cell.image = Some(match &cell.current {
                Some(Value::Blob(b)) => cell_format::decode_image(b).map(|(pixels, size)| {
                    let image = egui::ColorImage::from_rgba_unmultiplied(size, &pixels);
                    (ui.ctx().load_texture("cell_image", image, egui::TextureOptions::LINEAR), size)
                }),
                Some(Value::Null) | None => Err("NULL".into()),
                Some(_) => Err(tr("The cell does not contain an image.").into()),
            });
        }
        if matches!(cell.image, Some(Ok(_))) {
            ui.horizontal(|ui| {
                if ui.button(tr("Fit to window")).clicked() {
                    cell.zoom = None;
                }
                if ui.button(tr("Original size")).clicked() {
                    cell.zoom = Some(1.0);
                }
                let mut zoom = cell.zoom.unwrap_or(1.0) * 100.0;
                if ui.add(egui::Slider::new(&mut zoom, 10.0..=800.0).logarithmic(true).suffix(" %").text(tr("Zoom"))).changed() {
                    cell.zoom = Some(zoom / 100.0);
                }
            });
        }
        let zoom = cell.zoom;
        egui::ScrollArea::both().id_salt("cell_image").auto_shrink([false, false]).max_height(text_height).show(ui, |ui| match &cell.image {
            Some(Ok((texture, size))) => {
                let size = egui::vec2(size[0] as f32, size[1] as f32);
                // Fit: shrink large images to the panel; small ones keep their size.
                let scale = zoom.unwrap_or_else(|| (ui.available_width() / size.x).min(text_height / size.y).min(1.0));
                ui.add(egui::Image::new(egui::load::SizedTexture::new(texture.id(), size * scale)));
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).weak());
            }
            None => {}
        });
    } else {
        let no_wrap = app.docks.no_wrap;
        // The scroll area fills the space the panel gives it and never reports
        // its content size back: otherwise the text box (available width plus
        // its own margins) would make the dock wider on every frame.
        egui::ScrollArea::both().id_salt("cell_scroll").auto_shrink([false, false]).max_height(text_height).show(ui, |ui| {
            let read_only = !editable || cell.locked.is_some();
            // Text uses the data font of the preferences; hex digits stay in the monospace font.
            let mut font = egui::TextStyle::Monospace.resolve(ui.style());
            if cell.mode != CellMode::Binary {
                font.family = super::fonts::family(ui.ctx(), &app.settings.data_font, true);
                if app.settings.data_font_size > 0.0 {
                    font.size = app.settings.data_font_size;
                }
            }
            // The colours of Preferences > SQL.
            let colors = super::theme::syntax_colors(ui.visuals(), &app.settings.syntax);
            let color = colors.foreground;
            ui.visuals_mut().selection.bg_fill = colors.selection_bg;
            ui.visuals_mut().selection.stroke.color = colors.selection_fg;
            // Without word wrap, lines are laid out with unlimited width.
            let mode = cell.mode;
            let background = colors.background;
            let bold_colors = colors.clone();
            let bold_font = font.clone();
            let mut layouter = move |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                let width = if no_wrap { f32::INFINITY } else { wrap_width };
                let text = buf.as_str();
                // JSON and XML are highlighted (not very large values).
                let spans = match mode {
                    CellMode::Json if text.len() <= MAX_HIGHLIGHT => Some(json_spans(text)),
                    CellMode::Xml if text.len() <= MAX_HIGHLIGHT => Some(xml_spans(text)),
                    _ => None,
                };
                let mut job = match spans {
                    Some(spans) => highlighted_job(text, &spans, &font, &colors, None),
                    None => egui::text::LayoutJob::simple(text.to_owned(), font.clone(), color, width),
                };
                job.wrap.max_width = width;
                ui.ctx().fonts_mut(|f| f.layout_job(job))
            };
            let binary = cell.mode == CellMode::Binary;
            let rtl = cell.mode == CellMode::RtlText;
            ui.horizontal_top(|ui| {
                // Binary mode: the ASCII text of each line next to the hex digits.
                let ascii_width = if binary { 150.0 } else { 0.0 };
                // Read-only text stays selectable: it is shown in
                // an editor of a copy, so typing changes nothing.
                let mut read_only_copy = cell.text.clone();
                let buffer = if read_only { &mut read_only_copy } else { &mut cell.text };
                let mut edit = egui::TextEdit::multiline(buffer)
                    .id(text_id)
                    .code_editor()
                    .background_color(background)
                    .layouter(&mut layouter);
                if rtl {
                    edit = edit.align(egui::Align2::RIGHT_TOP);
                }
                let width = ui.available_width() - ascii_width;
                let output = edit.desired_width(width).min_size(egui::vec2(width, text_height)).show(ui);
                paint_bold_overlay(ui, &output, &cell.text, mode, &bold_font, &bold_colors);
                let resp = output.response;
                if resp.changed() && !read_only {
                    cell.modified = true;
                }
                if binary {
                    let ascii: Vec<String> = cell.text.lines().map(|l| cell_format::parse_hex(l).map(|b| ascii_of(&b)).unwrap_or_default()).collect();
                    ui.add(egui::Label::new(RichText::new(ascii.join("\n")).monospace().weak()).selectable(true));
                }
            });
        });
    }
    if let Some(note) = &cell.locked {
        ui.label(RichText::new(note).weak().small());
    }
    if let Some(p) = &problem {
        ui.colored_label(egui::Color32::from_rgb(0xd0, 0x30, 0x30), RichText::new(p).small());
    }
    ui.label(RichText::new(cell.type_description()).small());
    ui.horizontal(|ui| {
        if ui.add_enabled(can_apply, super::icons::button(ui.ctx(), crate::config::ToolbarArea::EditCell, super::icons::Icon::Apply, tr("Apply"))).on_hover_text(tr("Apply the changes to the cell (Ctrl+Return)")).clicked() {
            if invalid_text {
                cell.confirm_invalid = true;
            } else {
                apply = cell.edited_value().ok();
            }
        }
    });
    if cell.confirm_invalid {
        ui.label(tr("The data is not valid. Do you really want to apply it to the cell?"));
        ui.horizontal(|ui| {
            if ui.button(tr("Yes")).clicked() {
                cell.confirm_invalid = false;
                // As written; a BLOB stays a BLOB.
                apply = Some(if matches!(cell.original, Some(Value::Blob(_))) { Value::Blob(cell.text.clone().into_bytes()) } else { Value::Text(cell.text.clone()) });
            }
            if ui.button(tr("No")).clicked() {
                cell.confirm_invalid = false;
            }
        });
    }
    // Evaluation mode: the expression is evaluated by SQLite.
    if let (Some(Value::Text(expr)), CellMode::Evaluation) = (&apply, cell.mode) {
        let evaluated = app.db.as_ref().map(|db| db.connection().query_row(&format!("SELECT {expr}"), [], |r| r.get::<_, Value>(0)));
        match evaluated {
            Some(Ok(v)) => apply = Some(v),
            Some(Err(e)) => {
                apply = None;
                error = Some(trf!("The expression could not be evaluated: {e}", e));
            }
            None => apply = None,
        }
    }
    if let Some(e) = error {
        app.show_error(tr("Edit Database Cell"), e);
    }
    if let Some(value) = apply {
        browse::apply_from_dock(app, value);
    }
}

/// Largest value that is highlighted in JSON and XML mode.
const MAX_HIGHLIGHT: usize = 256 * 1024;

/// Kinds of text for JSON and XML highlighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Span {
    /// A JSON object key.
    Key,
    String,
    Number,
    /// true, false and null.
    Keyword,
    /// `{`, `}`, `[`, `]`, `:` and `,`.
    Operator,
    /// XML tags (`<name`, `>`, `/>`).
    Tag,
    /// XML attribute names.
    Name,
    Comment,
    Text,
}

/// Split JSON text into highlighted parts (it need not be valid).
/// The layout job of highlighted JSON or XML, with its own choice of
/// colours. With `bold_overlay` set, only the bold text is visible (text
/// inside the selection in the selection colour): egui's built-in fonts
/// have no bold face, so it is drawn again slightly to the right.
fn highlighted_job(
    text: &str,
    spans: &[(std::ops::Range<usize>, Span)],
    font: &egui::FontId,
    colors: &super::theme::SyntaxColors,
    bold_overlay: Option<Option<(usize, usize)>>,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    for (range, kind) in spans {
        let style = match kind {
            Span::Keyword | Span::Tag => Some(colors.keyword),
            Span::Operator => Some(colors.function),
            Span::Number => Some(colors.table),
            Span::String => Some(colors.string),
            Span::Comment => Some(colors.comment),
            Span::Key | Span::Name => Some(colors.identifier),
            Span::Text => None,
        };
        let mut format = egui::TextFormat { font_id: font.clone(), color: colors.foreground, ..Default::default() };
        if let Some(style) = style {
            format.color = style.color;
            format.italics = style.italic;
            if style.underline {
                format.underline = egui::Stroke::new(1.0, style.color);
            }
        }
        let Some(selection) = bold_overlay else {
            job.append(&text[range.clone()], 0.0, format);
            continue;
        };
        let bold = style.is_some_and(|s| s.bold);
        let overlay = egui::TextFormat {
            font_id: font.clone(),
            color: if bold { format.color } else { egui::Color32::TRANSPARENT },
            italics: format.italics,
            ..Default::default()
        };
        match selection.filter(|&(a, b)| bold && a < range.end && b > range.start) {
            Some((a, b)) => {
                let (a, b) = (a.max(range.start), b.min(range.end));
                job.append(&text[range.start..a], 0.0, overlay.clone());
                job.append(&text[a..b], 0.0, egui::TextFormat { color: colors.selection_fg, ..overlay.clone() });
                job.append(&text[b..range.end], 0.0, overlay);
            }
            None => job.append(&text[range.clone()], 0.0, overlay),
        }
    }
    job
}

/// Draw the bold JSON or XML text of the cell editor a second time, half a
/// pixel to the right.
fn paint_bold_overlay(ui: &egui::Ui, output: &egui::text_edit::TextEditOutput, text: &str, mode: CellMode, font: &egui::FontId, colors: &super::theme::SyntaxColors) {
    let spans = match mode {
        CellMode::Json if text.len() <= MAX_HIGHLIGHT => json_spans(text),
        CellMode::Xml if text.len() <= MAX_HIGHLIGHT => xml_spans(text),
        _ => return,
    };
    let any_bold = [&colors.keyword, &colors.function, &colors.table, &colors.comment, &colors.identifier, &colors.string].iter().any(|s| s.bold);
    if !any_bold {
        return;
    }
    let byte = |i: usize| text.char_indices().nth(i).map_or(text.len(), |(b, _)| b);
    let selection = output.cursor_range.filter(|r| r.primary != r.secondary).map(|r| {
        let (a, b) = (byte(r.primary.index.0), byte(r.secondary.index.0));
        (a.min(b), a.max(b))
    });
    let mut job = highlighted_job(text, &spans, font, colors, Some(selection));
    job.wrap = output.galley.job.wrap.clone();
    let galley = ui.ctx().fonts_mut(|f| f.layout_job(job));
    let clip = output.response.rect.intersect(ui.clip_rect());
    ui.painter().with_clip_rect(clip).galley(output.galley_pos + egui::vec2(0.6, 0.0), galley, colors.foreground);
}

fn json_spans(text: &str) -> Vec<(std::ops::Range<usize>, Span)> {
    let b = text.as_bytes();
    let mut out: Vec<(std::ops::Range<usize>, Span)> = Vec::new();
    let mut push = |range: std::ops::Range<usize>, kind: Span| match out.last_mut() {
        Some((last, k)) if *k == kind && last.end == range.start => last.end = range.end,
        _ => out.push((range, kind)),
    };
    let mut i = 0;
    while i < b.len() {
        let start = i;
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i = (i + 1).min(b.len());
                // A string followed by ':' is a key.
                let next = text[i..].trim_start().as_bytes().first().copied();
                push(start..i, if next == Some(b':') { Span::Key } else { Span::String });
            }
            b'-' | b'0'..=b'9' => {
                while i < b.len() && matches!(b[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    i += 1;
                }
                push(start..i, Span::Number);
            }
            b't' | b'f' | b'n' if ["true", "false", "null"].iter().any(|w| text[i..].starts_with(w)) => {
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                push(start..i, Span::Keyword);
            }
            b'{' | b'}' | b'[' | b']' | b':' | b',' => {
                i += 1;
                push(start..i, Span::Operator);
            }
            _ => {
                i += text[i..].chars().next().map_or(1, char::len_utf8);
                push(start..i, Span::Text);
            }
        }
    }
    out
}

/// Split XML text into highlighted parts (it need not be well-formed).
fn xml_spans(text: &str) -> Vec<(std::ops::Range<usize>, Span)> {
    let mut out: Vec<(std::ops::Range<usize>, Span)> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").map_or(text.len(), |e| i + e + 3);
            out.push((i..end, Span::Comment));
            i = end;
        } else if let Some(after) = rest.strip_prefix('<') {
            // The tag name, then attributes until '>'.
            let name_end = after.find(|c: char| c.is_whitespace() || c == '>' || c == '/').map_or(text.len(), |e| i + 1 + e);
            out.push((i..name_end, Span::Tag));
            i = name_end;
            let mut closed = false;
            while i < text.len() && !text[i..].starts_with('>') {
                let r = &text[i..];
                let c = r.chars().next().unwrap_or(' ');
                if c == '"' || c == '\'' {
                    let end = r[1..].find(c).map_or(text.len(), |e| i + e + 2);
                    out.push((i..end, Span::String));
                    i = end;
                } else if r.starts_with("/>") {
                    out.push((i..i + 2, Span::Tag));
                    i += 2;
                    closed = true;
                    break;
                } else if c.is_alphanumeric() || c == '_' || c == ':' || c == '-' {
                    let end = r.find(|ch: char| !(ch.is_alphanumeric() || "_:-.".contains(ch))).map_or(text.len(), |e| i + e);
                    out.push((i..end, Span::Name));
                    i = end;
                } else {
                    out.push((i..i + c.len_utf8(), Span::Text));
                    i += c.len_utf8();
                }
            }
            if !closed && i < text.len() {
                out.push((i..i + 1, Span::Tag));
                i += 1;
            }
        } else {
            let end = rest.find('<').map_or(text.len(), |e| i + e);
            out.push((i..end, Span::Text));
            i = end;
        }
    }
    out
}

/// Printable ASCII of bytes; others as dots.
fn ascii_of(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' }).collect()
}

/// A hex dump with the ASCII text of each line (Copy Hex and ASCII).
pub fn hex_and_ascii(bytes: &[u8]) -> String {
    bytes
        .chunks(16)
        .enumerate()
        .map(|(i, chunk)| {
            let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
            format!("{:08x}  {:<47}  {}", i * 16, hex.join(" "), ascii_of(chunk))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn sql_log_dock(app: &mut App, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(tr("Submitted by:"));
        egui::ComboBox::from_id_salt("log_source")
            .selected_text(match app.docks.log_source {
                None => tr("All"),
                Some(LogSource::User) => tr("User"),
                Some(LogSource::Application) => tr("Application"),
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut app.docks.log_source, None, tr("All"));
                ui.selectable_value(&mut app.docks.log_source, Some(LogSource::User), tr("User"));
                ui.selectable_value(&mut app.docks.log_source, Some(LogSource::Application), tr("Application"));
            });
        if ui.button(tr("Clear")).clicked() && let Some(db) = &mut app.db {
            db.log.clear();
        }
    });
    let Some(db) = &app.db else { return };
    let filter = app.docks.log_source;
    egui::ScrollArea::both().id_salt("sql_log").auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
        for entry in db.log.iter().filter(|e| filter.is_none_or(|f| f == e.source)) {
            let prefix = match entry.source {
                LogSource::User => tr("-- User"),
                LogSource::Application => tr("-- Application"),
            };
            ui.label(RichText::new(prefix).monospace().weak());
            ui.add(egui::Label::new(RichText::new(&entry.sql).monospace()).selectable(true));
        }
    });
}

/// Draw one dock.
fn draw_dock(app: &mut App, ui: &mut egui::Ui, id: DockId) {
    match id {
        DockId::EditCell => edit_cell_dock(app, ui),
        DockId::SqlLog => sql_log_dock(app, ui),
        DockId::Plot => {
            // The data of the visible tab: a query result or Browse Data.
            let (grid, source) = if app.tab == MainTab::Execute {
                (app.execute.current_grid(), format!("sql:{}", app.execute.current_tab_id()))
            } else {
                (app.browse.grid.as_ref(), format!("browse:{}", app.browse.table.as_deref().unwrap_or("")))
            };
            super::plot::plot_dock(&mut app.docks.plot, ui, app.db.as_ref(), grid, &source);
        }
        DockId::Schema => {
            if app.db.is_some()
                && let Some((kind, name)) = structure::tree(app, ui, &format!("schema_dock_tree_{:?}", app.settings.dock_places[DockId::Schema.index()]), true)
                && matches!(kind, crate::db::ObjectKind::Table | crate::db::ObjectKind::View)
            {
                app.browse_table(&name);
            }
        }
    }
}

/// A "⏷" menu to move the docks shown at a place, or to hide them.
fn move_menu(app: &mut App, ui: &mut egui::Ui, docks: &[DockId]) {
    ui.menu_button("⏷", |ui| {
        for &id in docks {
            ui.menu_button(id.label(), |ui| {
                for place in DockPlace::ALL {
                    let current = app.settings.dock_places[id.index()] == place;
                    if ui.radio(current, trf!("Move to: {place}", place = place.label())).clicked() {
                        app.settings.dock_places[id.index()] = place;
                        app.save_settings();
                    }
                }
                ui.separator();
                if ui.button(tr("Hide")).clicked() {
                    *app.settings.dock_shown_mut(id) = false;
                    app.save_settings();
                }
            });
        }
    })
    .response
    .on_hover_text(tr("Move or hide these docks"));
}

/// Draw the docks placed at `place` (not floating): Edit Database Cell on
/// top, the others as tabs below it (the default layout).
/// The header of a dock area: a tab for each dock (one also when the dock
/// is alone, so every dock looks the same) and the menu to move them at
/// the right. Returns the dock that is shown.
fn dock_header(app: &mut App, ui: &mut egui::Ui, docks: &[DockId], mut current: DockId) -> DockId {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for &id in docks {
            if super::tabs::tab(ui, id.label(), current == id, None, egui::Sense::click()).response.clicked() {
                current = id;
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| move_menu(app, ui, docks));
    });
    current
}

pub fn show(app: &mut App, ui: &mut egui::Ui, place: DockPlace) {
    let docks = app.settings.docks_at(place);
    let has_cell = docks.contains(&DockId::EditCell);
    let tabbed: Vec<DockId> = docks.iter().copied().filter(|d| *d != DockId::EditCell).collect();
    if has_cell {
        if !tabbed.is_empty() {
            let resp = egui::Panel::top(egui::Id::unique(("edit_cell_dock", place.key())))
                .resizable(true)
                .default_size(ui.available_height() * 0.5)
                .size_range(120.0..=ui.available_height() - 80.0)
                .show(ui, |ui| {
                    dock_header(app, ui, &[DockId::EditCell], DockId::EditCell);
                    edit_cell_dock(app, ui);
                });
            app.docks.cell_panel_rect = Some(resp.response.rect);
        } else {
            dock_header(app, ui, &[DockId::EditCell], DockId::EditCell);
            edit_cell_dock(app, ui);
            return;
        }
    }
    if tabbed.is_empty() {
        return;
    }
    // Tabbed dock area (SQL Log | Plot | DB Schema).
    let slot = place.index();
    let mut current = app.docks.selected[slot];
    if !tabbed.contains(&current) {
        current = tabbed[0];
    }
    current = dock_header(app, ui, &tabbed, current);
    app.docks.selected[slot] = current;
    ui.separator();
    draw_dock(app, ui, current);
}

/// Docks in floating windows; closing a window hides the dock.
pub fn show_floating(app: &mut App, ctx: &egui::Context) {
    for id in app.settings.docks_at(DockPlace::Floating) {
        let mut open = true;
        egui::Window::new(id.label())
            .id(egui::Id::unique(("floating_dock", id.key())))
            .open(&mut open)
            .default_size([360.0, 420.0])
            .default_pos(ctx.content_rect().center() - egui::vec2(180.0, 210.0))
            .resizable(true)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    move_menu(app, ui, &[id]);
                    ui.label(RichText::new(tr("Floating dock")).weak().small());
                });
                draw_dock(app, ui, id);
            });
        if !open {
            *app.settings.dock_shown_mut(id) = false;
            app.save_settings();
        }
    }
}

/// The value of a file for a cell: text when it is UTF-8 (and not an
/// image), otherwise a BLOB.
fn file_value(path: &std::path::Path) -> Result<Value, String> {
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > MAX_CELL_IMPORT {
        return Err(tr("The file is too large to be imported into a cell.").into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) if cell_format::image_format(s.as_bytes()).is_none() => Value::Text(s),
        Ok(s) => Value::Blob(s.into_bytes()),
        Err(e) => Value::Blob(e.into_bytes()),
    })
}

/// Open in application: the link or file a cell's text names. Only web and
/// mail links and existing files are opened; other schemes could start
/// arbitrary handlers.
fn cell_link(text: &str) -> Option<String> {
    let t = text.trim();
    if t.is_empty() || t.len() > 4096 || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let lower = t.to_ascii_lowercase();
    if ["http://", "https://", "ftp://", "mailto:"].iter().any(|s| lower.starts_with(s)) {
        return Some(t.to_owned());
    }
    let path = std::path::Path::new(t.strip_prefix("file://").unwrap_or(t));
    // This runs while the cell is shown: a network path is not even
    // checked, so that no other computer is contacted.
    (path.is_absolute() && !crate::platform::is_network_path(path) && path.exists()).then(|| path.display().to_string())
}

/// Open a link from [`cell_link`] with the desktop's default application.
fn open_link(link: &str) -> Result<(), String> {
    if cell_link(link).as_deref() != Some(link) {
        return Err(trf!("Refusing to open the link '{url}'.", url = link));
    }
    crate::platform::open_with_default(std::ffi::OsStr::new(link)).map_err(|e| trf!("Could not start the web browser ({program}): {e}", program = crate::platform::OPENER, e))
}

#[cfg(test)]
mod tests {
    use super::{json_spans, xml_spans, Span};

    /// The parts cover the whole text in order.
    fn covers(text: &str, spans: &[(std::ops::Range<usize>, Span)]) -> bool {
        spans.first().is_none_or(|s| s.0.start == 0) && spans.windows(2).all(|w| w[0].0.end == w[1].0.start) && spans.last().is_none_or(|s| s.0.end == text.len())
    }

    #[test]
    fn highlighting() {
        let json = r#"{"key": "välue", "n": -1.5e3, "t": true, "x": [null, "a\"b"]}"#;
        let spans = json_spans(json);
        assert!(covers(json, &spans));
        let kind = |s: &str| spans.iter().find(|(r, _)| &json[r.clone()] == s).map(|(_, k)| *k);
        assert_eq!(kind("\"key\""), Some(Span::Key));
        assert_eq!(kind("\"välue\""), Some(Span::String));
        assert_eq!(kind("-1.5e3"), Some(Span::Number));
        assert_eq!(kind("\"a\\\"b\""), Some(Span::String));
        let xml = "<a x='1'><!-- c --><b/>tëxt</a";
        let spans = xml_spans(xml);
        assert!(covers(xml, &spans));
        let kind = |s: &str| spans.iter().find(|(r, _)| &xml[r.clone()] == s).map(|(_, k)| *k);
        assert_eq!(kind("<a"), Some(Span::Tag));
        assert_eq!(kind("x"), Some(Span::Name));
        assert_eq!(kind("'1'"), Some(Span::String));
        assert_eq!(kind("<!-- c -->"), Some(Span::Comment));
        assert_eq!(kind("tëxt"), Some(Span::Text));
    }

    /// JSON's true, false and null are keywords; with the default colours they,
    /// the operators (Function) and numbers (Table) are bold, and the bold
    /// overlay shows only them.
    #[test]
    fn bold_json_keywords() {
        let json = r#"{"a": true, "b": [1]}"#;
        let spans = json_spans(json);
        let kind = |s: &str| spans.iter().find(|(r, _)| &json[r.clone()] == s).map(|(_, k)| *k);
        assert_eq!(kind("true"), Some(Span::Keyword));
        assert_eq!(kind("["), Some(Span::Operator));
        let colors = crate::gui::theme::syntax_colors(&eframe::egui::Visuals::light(), &Default::default());
        let font = eframe::egui::FontId::monospace(12.0);
        let overlay = super::highlighted_job(json, &spans, &font, &colors, Some(None));
        let visible: String = overlay
            .sections
            .iter()
            .filter(|s| s.format.color != eframe::egui::Color32::TRANSPARENT)
            .map(|s| &overlay.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert_eq!(visible, "{:true,:[1]}");
        let full = super::highlighted_job(json, &spans, &font, &colors, None);
        assert_eq!(full.text, json);
    }
}

#[cfg(test)]
mod link_tests {
    #[test]
    fn cell_links() {
        use super::cell_link;
        assert_eq!(cell_link(" https://example.org/a?b=1 ").as_deref(), Some("https://example.org/a?b=1"));
        assert_eq!(cell_link("MAILTO:x@example.org").as_deref(), Some("MAILTO:x@example.org"));
        assert_eq!(cell_link("javascript:alert(1)"), None);
        assert_eq!(cell_link("smb://server/share"), None);
        assert_eq!(cell_link("https://a b"), None);
        assert_eq!(cell_link("relative/file.txt"), None);
        assert_eq!(cell_link("/no/such/file/here.db"), None);
        let dir = crate::test_dir("cell_link");
        let file = dir.join("f.txt");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(cell_link(&file.display().to_string()), Some(file.display().to_string()));
        assert_eq!(cell_link(&format!("file://{}", file.display())), Some(file.display().to_string()));
        assert_eq!(super::file_value(&file), Ok(rusqlite::types::Value::Text("x".into())));
        std::fs::remove_dir_all(dir).ok();
    }
}
