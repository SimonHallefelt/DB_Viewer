//! User preferences and the recent files list.
//!
//! Stored as a simple `key=value` text file in
//! `$XDG_CONFIG_HOME/db_viewer/settings.conf` (or `~/.config/...`). The file
//! is created with owner-only permissions because the recent files list
//! reveals file system paths.

use std::path::PathBuf;

use crate::i18n::{tr, Language};

/// The file name patterns of the Open Database dialog (the common
/// extensions of SQLite files).
pub const DEFAULT_DB_EXTENSIONS: &str = "*.db *.sqlite *.sqlite3 *.db3 *.s3db *.sl3";

/// The types offered as Default field type (Preferences > Database).
pub const FIELD_TYPES: [&str; 5] = ["INTEGER", "TEXT", "BLOB", "REAL", "NUMERIC"];

/// Default and largest number of recent files.
const MAX_RECENT: usize = 5;
const MAX_RECENT_LIMIT: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeChoice {
    FollowDesktop,
    Light,
    Dark,
}

impl ThemeChoice {
    fn as_str(self) -> &'static str {
        match self {
            ThemeChoice::FollowDesktop => "system",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "light" => ThemeChoice::Light,
            "dark" => ThemeChoice::Dark,
            _ => ThemeChoice::FollowDesktop,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeChoice::FollowDesktop => tr("Follow desktop style"),
            ThemeChoice::Light => tr("Light style"),
            ThemeChoice::Dark => tr("Dark style"),
        }
    }
}

/// Where file dialogs start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultLocation {
    /// The last folder used, also after a restart.
    RememberLast,
    /// Always the folder `default_location_path`.
    Fixed,
    /// The last folder used while the program runs; the home folder at
    /// first (the default).
    Session,
}

impl DefaultLocation {
    pub const ALL: [DefaultLocation; 3] = [DefaultLocation::RememberLast, DefaultLocation::Fixed, DefaultLocation::Session];

    pub fn label(self) -> &'static str {
        match self {
            DefaultLocation::RememberLast => tr("Remember last location"),
            DefaultLocation::Fixed => tr("Always start in this folder"),
            DefaultLocation::Session => tr("Remember last location for current session only"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            DefaultLocation::RememberLast => "last",
            DefaultLocation::Fixed => "fixed",
            DefaultLocation::Session => "session",
        }
    }
}

/// The toolbars that have their own style (Preferences > General >
/// Toolbar style).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarArea {
    /// The toolbars of the main window (DB, Extra DB, Project).
    Main,
    Structure,
    Browse,
    Sql,
    EditCell,
}

impl ToolbarArea {
    pub const ALL: [ToolbarArea; 5] = [ToolbarArea::Main, ToolbarArea::Structure, ToolbarArea::Browse, ToolbarArea::Sql, ToolbarArea::EditCell];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            ToolbarArea::Main => tr("Main Window"),
            ToolbarArea::Structure => tr("Database Structure"),
            ToolbarArea::Browse => tr("Browse Data"),
            ToolbarArea::Sql => tr("Execute SQL"),
            ToolbarArea::EditCell => tr("Edit Database Cell"),
        }
    }

    /// The key in the settings file.
    fn key(self) -> &'static str {
        match self {
            ToolbarArea::Main => "toolbar_style",
            ToolbarArea::Structure => "toolbar_style_structure",
            ToolbarArea::Browse => "toolbar_style_browse",
            ToolbarArea::Sql => "toolbar_style_sql",
            ToolbarArea::EditCell => "toolbar_style_edit_cell",
        }
    }

    /// The defaults: text beside the icon in the main window and the
    /// Database Structure tab, icons only elsewhere.
    fn default_style(self) -> ToolbarStyle {
        match self {
            ToolbarArea::Main | ToolbarArea::Structure => ToolbarStyle::TextBesideIcon,
            _ => ToolbarStyle::IconOnly,
        }
    }
}

/// How toolbar buttons are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarStyle {
    IconOnly,
    TextOnly,
    TextBesideIcon,
    TextUnderIcon,
}

impl ToolbarStyle {
    pub const ALL: [ToolbarStyle; 4] = [ToolbarStyle::IconOnly, ToolbarStyle::TextOnly, ToolbarStyle::TextBesideIcon, ToolbarStyle::TextUnderIcon];

    pub fn label(self) -> &'static str {
        match self {
            ToolbarStyle::IconOnly => tr("Show just the icon"),
            ToolbarStyle::TextOnly => tr("Show just the text"),
            ToolbarStyle::TextBesideIcon => tr("Text to the right of the icon"),
            ToolbarStyle::TextUnderIcon => tr("Text below the icon"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            ToolbarStyle::IconOnly => "icon",
            ToolbarStyle::TextOnly => "text",
            ToolbarStyle::TextBesideIcon => "beside",
            ToolbarStyle::TextUnderIcon => "under",
        }
    }
}

/// Line wrapping of the SQL editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapLines {
    Never,
    /// At word boundaries.
    Word,
    /// At any character.
    Character,
    /// At whitespace.
    Whitespace,
}

impl WrapLines {
    pub const ALL: [WrapLines; 4] = [WrapLines::Never, WrapLines::Word, WrapLines::Character, WrapLines::Whitespace];

    pub fn label(self) -> &'static str {
        match self {
            WrapLines::Never => tr("Never"),
            WrapLines::Word => tr("At word boundaries"),
            WrapLines::Character => tr("At character boundaries"),
            WrapLines::Whitespace => tr("At whitespace boundaries"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            WrapLines::Never => "never",
            WrapLines::Word => "word",
            WrapLines::Character => "character",
            WrapLines::Whitespace => "whitespace",
        }
    }
}

/// Quotes for identifiers in SQL that DB Viewer writes into the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentifierQuotes {
    /// "Double quotes" (standard SQL, the default).
    Double,
    /// `Grave accents`.
    Grave,
    /// [Square brackets].
    Brackets,
}

impl IdentifierQuotes {
    pub const ALL: [IdentifierQuotes; 3] = [IdentifierQuotes::Double, IdentifierQuotes::Grave, IdentifierQuotes::Brackets];

    pub fn label(self) -> &'static str {
        match self {
            IdentifierQuotes::Double => tr("\"Double quotes\" (standard SQL, recommended)"),
            IdentifierQuotes::Grave => tr("`Grave accents`"),
            IdentifierQuotes::Brackets => tr("[Square brackets]"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            IdentifierQuotes::Double => "double",
            IdentifierQuotes::Grave => "grave",
            IdentifierQuotes::Brackets => "brackets",
        }
    }

    /// Quote a name with these quotes.
    pub fn quote(self, name: &str) -> String {
        match self {
            IdentifierQuotes::Double => crate::sql::quote_ident(name),
            IdentifierQuotes::Grave => format!("`{}`", name.replace('`', "``")),
            IdentifierQuotes::Brackets if !name.contains(']') => format!("[{name}]"),
            // A ']' cannot be escaped inside brackets.
            IdentifierQuotes::Brackets => crate::sql::quote_ident(name),
        }
    }
}

/// An optional colour stored as `#rrggbb` (empty: the style's colour).
fn parse_color(value: &str) -> Option<[u8; 3]> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

fn color_text(c: Option<[u8; 3]>) -> String {
    c.map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}")).unwrap_or_default()
}

/// Colours of the cells of the data grids (Preferences > Data Browser):
/// text and background for NULL, regular, formatted and binary values.
/// `None` uses the colour of the style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellColors {
    pub null_fg: Option<[u8; 3]>,
    pub null_bg: Option<[u8; 3]>,
    pub reg_fg: Option<[u8; 3]>,
    pub reg_bg: Option<[u8; 3]>,
    pub formatted_fg: Option<[u8; 3]>,
    pub formatted_bg: Option<[u8; 3]>,
    pub bin_fg: Option<[u8; 3]>,
    pub bin_bg: Option<[u8; 3]>,
}

impl CellColors {
    const KEYS: [&'static str; 8] = ["null_fg", "null_bg", "reg_fg", "reg_bg", "formatted_fg", "formatted_bg", "bin_fg", "bin_bg"];

    fn slots(&mut self) -> [&mut Option<[u8; 3]>; 8] {
        [&mut self.null_fg, &mut self.null_bg, &mut self.reg_fg, &mut self.reg_bg, &mut self.formatted_fg, &mut self.formatted_bg, &mut self.bin_fg, &mut self.bin_bg]
    }
}

/// The items of the syntax highlighting table (Preferences > SQL), as in
/// the INI settings group "syntaxhighlighter". The first six are kinds of
/// text with a colour and a font style; the others are only colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxItem {
    Keyword,
    Function,
    Table,
    Comment,
    Identifier,
    String,
    CurrentLine,
    Background,
    Foreground,
    SelectionBackground,
    SelectionForeground,
    Highlight,
}

impl SyntaxItem {
    pub const ALL: [SyntaxItem; 12] = [
        SyntaxItem::Keyword,
        SyntaxItem::Function,
        SyntaxItem::Table,
        SyntaxItem::Comment,
        SyntaxItem::Identifier,
        SyntaxItem::String,
        SyntaxItem::CurrentLine,
        SyntaxItem::Background,
        SyntaxItem::Foreground,
        SyntaxItem::SelectionBackground,
        SyntaxItem::SelectionForeground,
        SyntaxItem::Highlight,
    ];

    /// The name in INI settings files (`<key>_colour`, `<key>_bold`, …).
    pub fn key(self) -> &'static str {
        match self {
            SyntaxItem::Keyword => "keyword",
            SyntaxItem::Function => "function",
            SyntaxItem::Table => "table",
            SyntaxItem::Comment => "comment",
            SyntaxItem::Identifier => "identifier",
            SyntaxItem::String => "string",
            SyntaxItem::CurrentLine => "currentline",
            SyntaxItem::Background => "background",
            SyntaxItem::Foreground => "foreground",
            SyntaxItem::SelectionBackground => "selected_bg",
            SyntaxItem::SelectionForeground => "selected_fg",
            SyntaxItem::Highlight => "highlight",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SyntaxItem::Keyword => tr("Keyword"),
            SyntaxItem::Function => tr("Function"),
            SyntaxItem::Table => tr("Table"),
            SyntaxItem::Comment => tr("Comment"),
            SyntaxItem::Identifier => tr("Identifier"),
            SyntaxItem::String => tr("String"),
            SyntaxItem::CurrentLine => tr("Current line"),
            SyntaxItem::Background => tr("Background"),
            SyntaxItem::Foreground => tr("Foreground"),
            SyntaxItem::SelectionBackground => tr("Selection background"),
            SyntaxItem::SelectionForeground => tr("Selection foreground"),
            SyntaxItem::Highlight => tr("Highlight"),
        }
    }

    /// Whether the item has Bold, Italic and Underline (kinds of text).
    pub fn has_font_style(self) -> bool {
        (self as usize) < 6
    }

    fn from_key(key: &str) -> Option<SyntaxItem> {
        SyntaxItem::ALL.into_iter().find(|i| i.key() == key)
    }
}

/// Colour and font style of one item of the syntax highlighting. `None`
/// uses the colour of the application style.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SyntaxFormat {
    pub color: Option<[u8; 3]>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// Syntax highlighting of the SQL editor and the cell editor, one entry
/// per [`SyntaxItem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxHighlighting(pub [SyntaxFormat; 12]);

impl Default for SyntaxHighlighting {
    /// The defaults: keywords, functions and tables are bold.
    fn default() -> Self {
        let mut formats = [SyntaxFormat::default(); 12];
        for item in [SyntaxItem::Keyword, SyntaxItem::Function, SyntaxItem::Table] {
            formats[item as usize].bold = true;
        }
        SyntaxHighlighting(formats)
    }
}

impl SyntaxHighlighting {
    pub fn get(&self, item: SyntaxItem) -> SyntaxFormat {
        self.0[item as usize]
    }

    pub fn get_mut(&mut self, item: SyntaxItem) -> &mut SyntaxFormat {
        &mut self.0[item as usize]
    }

    /// Read `<item>_<color|bold|italic|underline>` (the part of a settings
    /// key after `syntax_`).
    fn set(&mut self, key: &str, value: &str) {
        let (item, attribute) = ["_color", "_bold", "_italic", "_underline"]
            .iter()
            .find_map(|a| key.strip_suffix(a).map(|item| (item, *a)))
            .unwrap_or((key, ""));
        let Some(item) = SyntaxItem::from_key(item) else { return };
        let format = self.get_mut(item);
        match attribute {
            "_color" => format.color = parse_color(value),
            "_bold" if item.has_font_style() => format.bold = value == "true",
            "_italic" if item.has_font_style() => format.italic = value == "true",
            "_underline" if item.has_font_style() => format.underline = value == "true",
            _ => {}
        }
    }
}

/// The choices of the import and export dialogs, kept between sessions
/// (INI groups importcsv, exportcsv, exportjson, exportsql).
#[derive(Debug, Clone)]
pub struct TransferSettings {
    pub export_csv: crate::import_export::CsvOptions,
    pub import_csv: crate::import_export::CsvOptions,
    pub export_json_pretty: bool,
    pub sql_column_names: bool,
    pub sql_multi_row: bool,
    pub sql_keep_original: bool,
    pub sql_if_not_exists: bool,
}

impl Default for TransferSettings {
    fn default() -> Self {
        let sql = crate::import_export::SqlDumpOptions::default();
        TransferSettings {
            export_csv: Default::default(),
            import_csv: Default::default(),
            export_json_pretty: true,
            sql_column_names: sql.column_names,
            sql_multi_row: sql.multi_row_insert,
            sql_keep_original: sql.keep_original,
            sql_if_not_exists: sql.if_not_exists,
        }
    }
}

impl TransferSettings {
    /// Read one `key=value` line; false if the key is not one of these.
    fn parse_line(&mut self, key: &str, value: &str) -> bool {
        let flag = || value == "true";
        let ch = || value.parse::<u32>().ok().and_then(char::from_u32);
        let (group, name) = match key.split_once('.') {
            Some(parts) => parts,
            None => return false,
        };
        let csv = match group {
            "export_csv" => &mut self.export_csv,
            "import_csv" => &mut self.import_csv,
            "export_json" if name == "pretty" => {
                self.export_json_pretty = flag();
                return true;
            }
            "export_sql" => {
                match name {
                    "column_names" => self.sql_column_names = flag(),
                    "multi_row" => self.sql_multi_row = flag(),
                    "keep_original" => self.sql_keep_original = flag(),
                    "if_not_exists" => self.sql_if_not_exists = flag(),
                    _ => return false,
                }
                return true;
            }
            _ => return false,
        };
        match name {
            "header" => csv.header = flag(),
            "separator" => csv.separator = ch().unwrap_or(','),
            "quote" => csv.quote = if value.is_empty() { None } else { ch() },
            "line_end" => csv.line_end = value.replace("\\r", "\r").replace("\\n", "\n"),
            "encoding" => csv.encoding = crate::text_encoding::TextEncoding::from_codec_name(value).unwrap_or(crate::text_encoding::TextEncoding::Utf8),
            "trim" => csv.trim_fields = flag(),
            "type_detection" => csv.type_detection = flag(),
            "local_numbers" => csv.local_numbers = flag(),
            "sanitize_names" => csv.sanitize_names = flag(),
            _ => return false,
        }
        true
    }

    fn write(&self, put: &mut dyn FnMut(&str, &dyn std::fmt::Display)) {
        for (group, csv) in [("export_csv", &self.export_csv), ("import_csv", &self.import_csv)] {
            put(&format!("{group}.header"), &csv.header);
            put(&format!("{group}.separator"), &u32::from(csv.separator));
            put(&format!("{group}.quote"), &csv.quote.map(|q| u32::from(q).to_string()).unwrap_or_default());
            put(&format!("{group}.encoding"), &csv.encoding.codec_name());
            if group == "export_csv" {
                put("export_csv.line_end", &csv.line_end.replace('\r', "\\r").replace('\n', "\\n"));
            } else {
                put("import_csv.trim", &csv.trim_fields);
                put("import_csv.type_detection", &csv.type_detection);
                put("import_csv.local_numbers", &csv.local_numbers);
                put("import_csv.sanitize_names", &csv.sanitize_names);
            }
        }
        put("export_json.pretty", &self.export_json_pretty);
        put("export_sql.column_names", &self.sql_column_names);
        put("export_sql.multi_row", &self.sql_multi_row);
        put("export_sql.keep_original", &self.sql_keep_original);
        put("export_sql.if_not_exists", &self.sql_if_not_exists);
    }
}

/// The zoom factors that can be chosen (1.0 = 100 %).
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.3..=5.0;

#[derive(Debug, Clone)]
pub struct Settings {
    /// The choices of the import and export dialogs.
    pub transfer: TransferSettings,
    pub theme: ThemeChoice,
    /// Language of the interface; `None` follows the desktop language.
    pub language: Option<Language>,
    /// UI zoom factor (1.0 = 100 %).
    pub zoom: f32,
    /// Text shown for NULL values in the data grids.
    pub null_text: String,
    /// Number of rows fetched at a time while scrolling.
    pub prefetch_size: usize,
    /// Threshold for completion and calculation on selection: the sum,
    /// average, minimum and maximum of selected cells are shown for fewer
    /// cells than this.
    pub complete_threshold: usize,
    /// Ask to save changed SQL tabs that are not linked to a file in a
    /// project file when quitting ("Prompt to save SQL tabs in new
    /// project file").
    pub prompt_sql_tabs_in_new_project: bool,
    /// Font size of the SQL editor in points.
    pub editor_font_size: f32,
    /// Show the Edit Database Cell dock.
    pub show_edit_cell: bool,
    /// Show the SQL Log dock.
    pub show_sql_log: bool,
    /// Show the DB Schema dock.
    pub show_schema_dock: bool,
    /// Show the Plot dock.
    pub show_plot_dock: bool,
    /// Where each dock is shown, in the order of [`DockId::ALL`].
    pub dock_places: [DockPlace; 4],
    /// Toolbars (View > Toolbars).
    pub show_db_toolbar: bool,
    pub show_extra_db_toolbar: bool,
    pub show_project_toolbar: bool,
    /// The Format toolbar of Browse Data (kept between sessions like the
    /// other toolbars).
    pub show_format_toolbar: bool,
    pub recent_files: Vec<PathBuf>,
    /// The main tabs that are open (Database Structure, Browse Data, Edit
    /// Pragmas, Execute SQL); closed ones can be shown from the View menu.
    pub open_tabs: [bool; 4],
    /// Number of recent files listed.
    pub max_recent_files: usize,
    /// Open the last opened database file at startup.
    pub auto_load_last_db: bool,
    /// Ctrl+Shift+1 … 9 open the recent files read-only.
    pub recent_read_only_shortcuts: bool,
    /// When read-only, refresh the data when another program changes the
    /// database file.
    pub refresh_read_only_on_change: bool,

    // -- General --
    /// Where file dialogs start.
    pub default_location: DefaultLocation,
    pub default_location_path: PathBuf,
    /// The last folder of each kind of file dialog (with
    /// `DefaultLocation::RememberLast`).
    pub last_dirs: Vec<(String, PathBuf)>,
    /// How toolbar buttons are shown.
    /// Per [`ToolbarArea`].
    pub toolbar_styles: [ToolbarStyle; 5],
    /// File name patterns of the Open Database dialog, separated by spaces
    /// (e.g. `*.db *.sqlite`).
    pub db_file_extensions: String,

    // -- Database --
    /// Use UTF-16 instead of UTF-8 for new databases.
    pub new_db_utf16: bool,
    /// Turn foreign key checks on when a database is opened (on by default).
    pub foreign_keys_on_open: bool,
    /// Ask before creating a collation a database needs that DB Viewer
    /// does not know.
    pub ask_collations: bool,
    /// Show the CREATE statements on one line in the schema tree.
    pub schema_remove_line_breaks: bool,
    /// Type of new fields in the Edit Table dialog.
    pub default_field_type: String,
    /// Font size of the schema tree (0: the normal size).
    pub structure_font_size: f32,
    /// SQL executed after a database was opened.
    pub sql_after_open: String,

    // -- Data Browser --
    /// Font size of the Browse Data grid (0: the normal size).
    pub data_font_size: f32,
    pub cell_colors: CellColors,
    /// Most characters shown in a cell.
    pub symbol_limit: usize,
    /// Show images stored in cells as small pictures.
    pub show_images_in_cell: bool,
    /// Installed font families of the data grids and the SQL editor
    /// (empty: the built-in fonts).
    pub data_font: String,
    pub editor_font: String,
    /// Most rows shown in a grid (INI: databrowser/rows_limit, no field
    /// in the preferences).
    pub rows_limit: usize,
    /// Wrap long values at the column width in rows made taller with
    /// Adjust rows to contents.
    pub cell_word_wrap: bool,
    /// Word wrap in the Edit Database Cell dock (INI:
    /// databrowser/editor_word_wrap); kept between sessions.
    pub editor_word_wrap: bool,
    /// Milliseconds after the last key press before a filter is applied.
    pub filter_delay_ms: u64,
    /// Escape character of filters (prefix to search for an operator
    /// character, e.g. `\=`).
    pub filter_escape: String,

    // -- SQL --
    /// Font size of the Execute SQL results (0: the normal size).
    pub results_font_size: f32,
    pub tab_size: usize,
    /// Tab inserts a tab character instead of spaces.
    pub indent_with_tabs: bool,
    pub wrap_lines: WrapLines,
    pub identifier_quotes: IdentifierQuotes,
    pub auto_completion: bool,
    /// Auto-completion writes keywords in upper case.
    pub keywords_upper: bool,
    /// Underline the failing part of a statement.
    pub error_indicators: bool,
    /// Editor and results side by side.
    pub horizontal_tiling: bool,
    /// A close button on each SQL tab.
    pub close_button_on_tabs: bool,
    /// Colours and font styles of the syntax highlighting.
    pub syntax: SyntaxHighlighting,

    // -- Extensions --
    /// Do not provide the REGEXP function.
    pub disable_regex: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            transfer: TransferSettings::default(),
            theme: ThemeChoice::FollowDesktop,
            language: None,
            zoom: 1.0,
            null_text: "NULL".to_owned(),
            prefetch_size: 512,
            complete_threshold: 1000,
            prompt_sql_tabs_in_new_project: true,
            editor_font_size: 13.0,
            show_edit_cell: true,
            show_sql_log: true,
            show_schema_dock: true,
            show_plot_dock: true,
            dock_places: [DockPlace::Right; 4],
            show_db_toolbar: true,
            show_extra_db_toolbar: true,
            show_project_toolbar: false,
            show_format_toolbar: false,
            recent_files: Vec::new(),
            open_tabs: [true; 4],
            max_recent_files: MAX_RECENT,
            auto_load_last_db: false,
            recent_read_only_shortcuts: false,
            refresh_read_only_on_change: false,
            default_location: DefaultLocation::Session,
            default_location_path: PathBuf::new(),
            last_dirs: Vec::new(),
            toolbar_styles: ToolbarArea::ALL.map(ToolbarArea::default_style),
            db_file_extensions: DEFAULT_DB_EXTENSIONS.to_owned(),
            new_db_utf16: false,
            foreign_keys_on_open: true,
            ask_collations: true,
            schema_remove_line_breaks: true,
            default_field_type: "INTEGER".to_owned(),
            structure_font_size: 0.0,
            sql_after_open: String::new(),
            data_font_size: 0.0,
            cell_colors: CellColors::default(),
            symbol_limit: 5000,
            show_images_in_cell: false,
            data_font: String::new(),
            editor_font: String::new(),
            rows_limit: 10_000_000,
            cell_word_wrap: true,
            editor_word_wrap: true,
            filter_delay_ms: 200,
            filter_escape: "\\".to_owned(),
            results_font_size: 0.0,
            tab_size: 4,
            indent_with_tabs: true,
            wrap_lines: WrapLines::Never,
            identifier_quotes: IdentifierQuotes::Double,
            auto_completion: true,
            keywords_upper: true,
            error_indicators: true,
            horizontal_tiling: false,
            close_button_on_tabs: true,
            syntax: SyntaxHighlighting::default(),
            disable_regex: false,
        }
    }
}

/// The settings file given with `-S/--settings` or the environment
/// variable `DB_VIEWER_SETTINGS_FILE`, used instead of the default file.
static SETTINGS_FILE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Use another settings file for this run (command line `-S`).
pub fn set_settings_file(path: PathBuf) {
    let _ = SETTINGS_FILE.set(path);
}

/// Settings set with `-o/--option` for this run only: the key and the value
/// it has in the settings file. They are written back with that value.
static TEMPORARY: std::sync::Mutex<Vec<(String, String, String)>> = std::sync::Mutex::new(Vec::new());

/// Keys that cannot be set from the command line.
fn settable_key(key: &str) -> bool {
    !key.is_empty() && key != "recent" && !key.starts_with("last_dir_")
}

/// A setting with an INI name (`group/name=value`, as `-o` takes it) as the key
/// and value of DB Viewer's settings file. `None` for settings DB Viewer
/// does not have under that name.
pub fn ini_setting(group: &str, name: &str, value: &str) -> Option<(&'static str, String)> {
    let int = || value.trim().parse::<i64>().ok();
    let pick = |keys: &[&'static str]| int().and_then(|i| usize::try_from(i).ok()).and_then(|i| keys.get(i).map(|k| (*k).to_owned()));
    let same = || Some(value.to_owned());
    let (key, value): (&'static str, Option<String>) = match (group, name) {
        // The choices of the import and export dialogs. Separators and
        // quotes are character codes (0: none).
        ("exportcsv", "firstrowheader") => ("export_csv.header", same()),
        ("exportcsv", "separator") => ("export_csv.separator", same()),
        ("exportcsv", "quotecharacter") => ("export_csv.quote", Some(if value.trim() == "0" { String::new() } else { value.to_owned() })),
        ("exportcsv", "newlinecharacters") => ("export_csv.line_end", Some(value.replace('\r', "\\r").replace('\n', "\\n"))),
        ("exportjson", "prettyprint") => ("export_json.pretty", same()),
        ("exportsql", "insertcolnames") => ("export_sql.column_names", same()),
        ("exportsql", "insertmultiple") => ("export_sql.multi_row", same()),
        ("exportsql", "keeporiginal") => ("export_sql.keep_original", same()),
        ("exportsql", "oldschema") => ("export_sql.if_not_exists", same()),
        ("importcsv", "firstrowheader") => ("import_csv.header", same()),
        ("importcsv", "separator") => ("import_csv.separator", same()),
        ("importcsv", "quotecharacter") => ("import_csv.quote", Some(if value.trim() == "0" { String::new() } else { value.to_owned() })),
        ("importcsv", "trimfields") => ("import_csv.trim", same()),
        ("importcsv", "encoding") => ("import_csv.encoding", same()),
        ("importcsv", "localconventions") => ("import_csv.local_numbers", same()),
        ("importcsv", "replacenonalnum") => ("import_csv.sanitize_names", same()),
        ("db", "defaultencoding") => ("new_db_encoding", same()),
        // 0: remember the last folder, 1: a fixed folder, 2: the last
        // folder of this session.
        ("db", "savedefaultlocation") => ("default_location", pick(&["last", "fixed", "session"])),
        ("db", "defaultlocation") => ("default_location_path", same()),
        ("db", "hideschemalinebreaks") => ("schema_remove_line_breaks", same()),
        ("db", "foreignkeys") => ("foreign_keys_on_open", same()),
        ("db", "dont_ask_collation") => ("ask_collations", Some((value != "true").to_string())),
        ("db", "prefetchsize") => ("prefetch_size", same()),
        ("db", "defaultsqltext") => ("sql_after_open", same()),
        ("db", "fontsize") => ("structure_font_size", same()),
        ("db", "watcher") => ("refresh_read_only_on_change", same()),
        // 0: follow the desktop, 1: dark, 2: light.
        ("General", "appStyle") => ("theme", pick(&["system", "dark", "light"])),
        ("General", "maxRecentFiles") => ("max_recent_files", same()),
        ("General", "recentfileshortcuts") => ("recent_read_only_shortcuts", same()),
        // INI files use names like "sv_SE".
        ("General", "language") => ("language", Some(crate::i18n::locale_code(value))),
        // Toolbar style: 0 icon only, 1 text only, 2 text beside the
        // icon, 3 text under the icon.
        ("General", "toolbarStyle") => ("toolbar_style", pick(&["icon", "text", "beside", "under"])),
        ("General", "toolbarStyleStructure") => ("toolbar_style_structure", pick(&["icon", "text", "beside", "under"])),
        ("General", "toolbarStyleBrowse") => ("toolbar_style_browse", pick(&["icon", "text", "beside", "under"])),
        ("General", "toolbarStyleSql") => ("toolbar_style_sql", pick(&["icon", "text", "beside", "under"])),
        ("General", "toolbarStyleEditCell") => ("toolbar_style_edit_cell", pick(&["icon", "text", "beside", "under"])),
        ("General", "DBFileExtensions") => ("db_file_extensions", same()),
        ("General", "promptsqltabsinnewproject") => ("prompt_sql_tabs_in_new_project", same()),
        ("databrowser", "fontsize") => ("data_font_size", same()),
        ("databrowser", "symbol_limit") => ("symbol_limit", same()),
        ("databrowser", "complete_threshold") => ("complete_threshold", same()),
        ("databrowser", "image_preview") => ("show_images_in_cell", same()),
        // The generic default families mean the built-in fonts here.
        ("databrowser", "font") => ("data_font", Some(if ["Sans Serif", "Monospace"].contains(&value) { String::new() } else { value.to_owned() })),
        ("editor", "font") => ("editor_font", Some(if ["Sans Serif", "Monospace"].contains(&value) { String::new() } else { value.to_owned() })),
        ("databrowser", "rows_limit") => ("rows_limit", same()),
        ("databrowser", "cell_word_wrap") => ("cell_word_wrap", same()),
        ("databrowser", "editor_word_wrap") => ("editor_word_wrap", same()),
        ("databrowser", "null_text") => ("null_text", same()),
        ("databrowser", "filter_escape") => ("filter_escape", same()),
        ("databrowser", "filter_delay") => ("filter_delay_ms", same()),
        ("databrowser", "null_fg_colour") => ("color_null_fg", same()),
        ("databrowser", "null_bg_colour") => ("color_null_bg", same()),
        ("databrowser", "reg_fg_colour") => ("color_reg_fg", same()),
        ("databrowser", "reg_bg_colour") => ("color_reg_bg", same()),
        ("databrowser", "formatted_fg_colour") => ("color_formatted_fg", same()),
        ("databrowser", "formatted_bg_colour") => ("color_formatted_bg", same()),
        ("databrowser", "bin_fg_colour") => ("color_bin_fg", same()),
        ("databrowser", "bin_bg_colour") => ("color_bin_bg", same()),
        ("editor", "fontsize") => ("editor_font_size", same()),
        ("log", "fontsize") => ("results_font_size", same()),
        ("editor", "tabsize") => ("tab_size", same()),
        ("editor", "indentation_use_tabs") => ("indent_with_tabs", same()),
        // 0: none, 1: word, 2: character, 3: white space.
        ("editor", "wrap_lines") => ("wrap_lines", pick(&["never", "word", "character", "whitespace"])),
        // 0: "double quotes", 1: `grave accents`, 2: [brackets].
        ("editor", "identifier_quotes") => ("identifier_quotes", pick(&["double", "grave", "brackets"])),
        ("editor", "auto_completion") => ("auto_completion", same()),
        ("editor", "upper_keywords") => ("keywords_upper", same()),
        ("editor", "error_indicators") => ("error_indicators", same()),
        ("editor", "horizontal_tiling") => ("horizontal_tiling", same()),
        ("editor", "close_button_on_tabs") => ("close_button_on_tabs", same()),
        ("extension", "disableregex") => ("disable_regex", same()),
        _ => return None,
    };
    Some((key, value?))
}

/// [`ini_setting`], plus the settings of the syntax highlighting
/// (group "syntaxhighlighter", e.g. `keyword_colour=#000080`).
pub fn ini_setting_any(group: &str, name: &str, value: &str) -> Option<(String, String)> {
    if group == "syntaxhighlighter" {
        let (item, attribute) = [("_colour", "color"), ("_bold", "bold"), ("_italic", "italic"), ("_underline", "underline")]
            .iter()
            .find_map(|(suffix, attribute)| name.strip_suffix(suffix).map(|item| (item, *attribute)))?;
        let item = SyntaxItem::from_key(item)?;
        if attribute != "color" && !item.has_font_style() {
            return None;
        }
        return Some((format!("syntax_{}_{attribute}", item.key()), value.to_owned()));
    }
    ini_setting(group, name, value).map(|(key, value)| (key.to_owned(), value))
}

/// Read an INI settings file (with the groups and names of
/// [`ini_setting`]) as lines of DB Viewer's settings file. Settings
/// that DB Viewer does not have are left out. `None` if the text has no
/// `[group]` line.
fn ini_settings_lines(text: &str) -> Option<String> {
    let mut group: Option<String> = None;
    let mut out = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            // INI files write the group "General" as "%General" ("[General]" holds
            // keys without a group).
            group = Some(name.strip_prefix('%').unwrap_or(name).to_owned());
            continue;
        }
        let (Some(group), Some((name, value))) = (group.as_deref(), line.split_once('=')) else { continue };
        let Some(value) = ini_value(value.trim()) else { continue };
        if let Some((key, value)) = ini_setting_any(group, name.trim(), &value) && !value.contains('\n') {
            out.push_str(&format!("{key}={value}\n"));
        }
    }
    group.map(|_| out)
}

/// A value of an INI file as text: quotes and escapes removed, and
/// colours (`@Variant(…)` holding a colour) as `#rrggbb`. `None` for other
/// variants and lists.
fn ini_value(raw: &str) -> Option<String> {
    if let Some(inner) = raw.strip_prefix("@Variant(").and_then(|v| v.strip_suffix(')')) {
        // The serialised colour at the end: spec (1 byte; 1 is RGB),
        // then alpha, red, green, blue and padding (2 bytes each).
        let bytes: Vec<u32> = ini_unescape(inner).chars().map(u32::from).collect();
        let color = bytes.get(bytes.len().checked_sub(11)?..)?;
        if color[0] != 1 || color.iter().any(|b| *b > 0xff) {
            return None;
        }
        return Some(format!("#{:02x}{:02x}{:02x}", color[3], color[5], color[7]));
    }
    if raw.starts_with('@') {
        return None;
    }
    if let Some(quoted) = raw.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        return Some(ini_unescape(quoted));
    }
    // A comma outside quotes separates the items of a list.
    if raw.contains(',') {
        return None;
    }
    Some(ini_unescape(raw))
}

/// Undo the escapes of INI values (`\\`, `\"`, `\n`, `\t`, `\r`, `\0`
/// and `\x` followed by hexadecimal digits).
fn ini_unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('x') => {
                let mut code: u32 = 0;
                while let Some(d) = chars.peek().and_then(|d| d.to_digit(16)) {
                    code = code.saturating_mul(16).saturating_add(d).min(0xffff);
                    chars.next();
                }
                out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Apply command line options of the form `[group/]setting=value`
/// (`-o`: for this run; `-O`: also saved). Returns an error for options
/// that are not in that form.
pub fn apply_command_line_options(temporary: &[String], permanent: &[String]) -> Result<(), String> {
    let parse = |option: &String| -> Result<(String, String), String> {
        let (setting, value) = option.split_once('=').ok_or_else(|| format!("The option '{option}' must have the form group/setting=value"))?;
        // INI names are translated; other settings are named as in DB
        // Viewer's settings file.
        if let Some((group, name)) = setting.trim().split_once('/') && let Some((key, value)) = ini_setting_any(group, name, value.trim()) {
            return Ok((key, value));
        }
        let key = setting.rsplit('/').next().unwrap_or(setting).trim().to_owned();
        if !settable_key(&key) {
            return Err(format!("The setting '{key}' cannot be set from the command line"));
        }
        Ok((key, value.trim().to_owned()))
    };
    let temporary: Vec<(String, String)> = temporary.iter().map(parse).collect::<Result<_, _>>()?;
    let permanent: Vec<(String, String)> = permanent.iter().map(parse).collect::<Result<_, _>>()?;
    if !permanent.is_empty() {
        let mut text = Settings::load().to_text();
        for (k, v) in &permanent {
            text.push_str(&format!("{k}={v}\n"));
        }
        Settings::parse(&text).save().map_err(|e| e.to_string())?;
    }
    if !temporary.is_empty() {
        let base = Settings::load().to_text();
        let mut list = TEMPORARY.lock().map_err(|e| e.to_string())?;
        for (k, v) in temporary {
            let original = base.lines().find_map(|l| l.split_once('=').filter(|(lk, _)| *lk == k).map(|(_, lv)| lv.to_owned())).unwrap_or_default();
            list.push((k, v, original));
        }
    }
    Ok(())
}

fn config_path() -> Option<PathBuf> {
    if let Some(path) = SETTINGS_FILE.get() {
        return Some(path.clone());
    }
    if let Some(path) = std::env::var_os("DB_VIEWER_SETTINGS_FILE").map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Some(path);
    }
    Some(crate::platform::config_dir()?.join("db_viewer").join("settings.conf"))
}

/// The docks of the main window.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DockId {
    EditCell,
    SqlLog,
    #[default]
    Schema,
    Plot,
}

impl DockId {
    pub const ALL: [DockId; 4] = [DockId::EditCell, DockId::SqlLog, DockId::Schema, DockId::Plot];

    pub fn key(self) -> &'static str {
        match self {
            DockId::EditCell => "edit_cell",
            DockId::SqlLog => "sql_log",
            DockId::Schema => "schema",
            DockId::Plot => "plot",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DockId::EditCell => tr("Edit Database Cell"),
            DockId::SqlLog => tr("SQL Log"),
            DockId::Schema => tr("DB Schema"),
            DockId::Plot => tr("Plot"),
        }
    }

    pub fn index(self) -> usize {
        DockId::ALL.iter().position(|d| *d == self).unwrap_or(0)
    }
}

/// Where a dock is shown (View > Dock Positions).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockPlace {
    Right,
    Left,
    Bottom,
    Top,
    /// In a window of its own.
    Floating,
}

impl DockPlace {
    pub const ALL: [DockPlace; 5] = [DockPlace::Right, DockPlace::Left, DockPlace::Bottom, DockPlace::Top, DockPlace::Floating];

    pub fn key(self) -> &'static str {
        match self {
            DockPlace::Right => "right",
            DockPlace::Left => "left",
            DockPlace::Bottom => "bottom",
            DockPlace::Top => "top",
            DockPlace::Floating => "floating",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DockPlace::Right => tr("Right"),
            DockPlace::Left => tr("Left"),
            DockPlace::Bottom => tr("Bottom"),
            DockPlace::Top => tr("Top"),
            DockPlace::Floating => tr("Floating window"),
        }
    }

    /// Index of the place (Right 0, Left 1, Bottom 2, Top 3; Floating 4).
    pub fn index(self) -> usize {
        DockPlace::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }

    fn from_key(key: &str) -> Option<DockPlace> {
        DockPlace::ALL.into_iter().find(|p| p.key() == key)
    }
}

impl Settings {
    /// The language to show: the chosen one, or the desktop language.
    pub fn effective_language(&self) -> Language {
        self.language.unwrap_or_else(Language::from_environment)
    }

    /// Whether a dock is shown (View menu).
    pub fn dock_shown(&self, id: DockId) -> bool {
        match id {
            DockId::EditCell => self.show_edit_cell,
            DockId::SqlLog => self.show_sql_log,
            DockId::Schema => self.show_schema_dock,
            DockId::Plot => self.show_plot_dock,
        }
    }

    pub fn dock_shown_mut(&mut self, id: DockId) -> &mut bool {
        match id {
            DockId::EditCell => &mut self.show_edit_cell,
            DockId::SqlLog => &mut self.show_sql_log,
            DockId::Schema => &mut self.show_schema_dock,
            DockId::Plot => &mut self.show_plot_dock,
        }
    }

    /// The docks shown at `place`.
    pub fn docks_at(&self, place: DockPlace) -> Vec<DockId> {
        DockId::ALL.into_iter().filter(|d| self.dock_shown(*d) && self.dock_places[d.index()] == place).collect()
    }

    pub fn load() -> Self {
        // Tests neither read nor write the user's settings.
        if cfg!(test) {
            return Settings::default();
        }
        let text = config_path().and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
        // Options of the command line (-o) win for this run.
        let temporary = TEMPORARY.lock().map(|t| t.iter().map(|(k, v, _)| format!("{k}={v}\n")).collect::<String>()).unwrap_or_default();
        Settings::parse(&format!("{text}\n{temporary}"))
    }

    /// Read settings from the text of a settings file. Unknown keys and
    /// invalid values are ignored (the defaults are kept).
    pub fn parse(text: &str) -> Self {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            if s.transfer.parse_line(key.trim(), value) {
                continue;
            }
            match key.trim() {
                "theme" => s.theme = ThemeChoice::parse(value),
                "language" => s.language = Language::from_code(value),
                "zoom" => s.zoom = value.parse::<f32>().ok().filter(|z| ZOOM_RANGE.contains(z)).unwrap_or(1.0),
                "null_text" => s.null_text = value.to_owned(),
                "prefetch_size" => s.prefetch_size = value.parse::<usize>().ok().filter(|n| (16..=100_000).contains(n)).unwrap_or(512),
                "complete_threshold" => s.complete_threshold = value.parse::<usize>().ok().filter(|n| *n <= 10_000_000).unwrap_or(1000),
                "prompt_sql_tabs_in_new_project" => s.prompt_sql_tabs_in_new_project = value == "true",
                "editor_font_size" => s.editor_font_size = value.parse::<f32>().ok().filter(|z| (6.0..=48.0).contains(z)).unwrap_or(13.0),
                "show_edit_cell" => s.show_edit_cell = value == "true",
                "show_sql_log" => s.show_sql_log = value == "true",
                "show_schema_dock" => s.show_schema_dock = value == "true",
                "show_plot_dock" => s.show_plot_dock = value == "true",
                k if k.starts_with("dock_") => {
                    if let (Some(id), Some(place)) = (DockId::ALL.iter().position(|d| format!("dock_{}", d.key()) == k), DockPlace::from_key(value)) {
                        s.dock_places[id] = place;
                    }
                }
                "show_db_toolbar" => s.show_db_toolbar = value == "true",
                // Renamed when the toolbar became visible by default.
                "extra_db_toolbar" => s.show_extra_db_toolbar = value == "true",
                "show_project_toolbar" => s.show_project_toolbar = value == "true",
                "show_format_toolbar" => s.show_format_toolbar = value == "true",
                "recent" => {
                    let p = PathBuf::from(value);
                    if p.is_absolute() && s.recent_files.len() < MAX_RECENT_LIMIT {
                        s.recent_files.push(p);
                    }
                }
                "open_tabs" => {
                    let open: Vec<bool> = value.chars().map(|c| c == '1').collect();
                    if open.len() == 4 && open.iter().any(|o| *o) {
                        s.open_tabs.copy_from_slice(&open);
                    }
                }
                "max_recent_files" => s.max_recent_files = value.parse::<usize>().ok().filter(|n| (1..=MAX_RECENT_LIMIT).contains(n)).unwrap_or(MAX_RECENT),
                "auto_load_last_db" => s.auto_load_last_db = value == "true",
                "recent_read_only_shortcuts" => s.recent_read_only_shortcuts = value == "true",
                "refresh_read_only_on_change" => s.refresh_read_only_on_change = value == "true",
                "default_location" => s.default_location = DefaultLocation::ALL.into_iter().find(|d| d.key() == value).unwrap_or(DefaultLocation::Session),
                "default_location_path" => s.default_location_path = PathBuf::from(value),
                k if k.starts_with("last_dir_") => {
                    let p = PathBuf::from(value);
                    if p.is_absolute() && s.last_dirs.len() < 32 {
                        s.last_dirs.push((k["last_dir_".len()..].to_owned(), p));
                    }
                }
                k if k.starts_with("toolbar_style") => {
                    if let Some(area) = ToolbarArea::ALL.into_iter().find(|a| a.key() == k) {
                        s.toolbar_styles[area.index()] = ToolbarStyle::ALL.into_iter().find(|t| t.key() == value).unwrap_or(area.default_style());
                    }
                }
                "db_file_extensions" if !value.is_empty() => s.db_file_extensions = value.to_owned(),
                "new_db_encoding" => s.new_db_utf16 = value == "UTF-16",
                "foreign_keys_on_open" => s.foreign_keys_on_open = value == "true",
                "ask_collations" => s.ask_collations = value == "true",
                "schema_remove_line_breaks" => s.schema_remove_line_breaks = value == "true",
                "default_field_type" if FIELD_TYPES.contains(&value) => s.default_field_type = value.to_owned(),
                "structure_font_size" => s.structure_font_size = font_size(value),
                // Stored with \n for line breaks.
                "sql_after_open" => s.sql_after_open = unescape_line(value),
                "data_font_size" => s.data_font_size = font_size(value),
                k if k.starts_with("color_") => {
                    if let Some(i) = CellColors::KEYS.iter().position(|c| format!("color_{c}") == k) {
                        *s.cell_colors.slots()[i] = parse_color(value);
                    }
                }
                "symbol_limit" => s.symbol_limit = value.parse::<usize>().ok().filter(|n| (1..=1_000_000).contains(n)).unwrap_or(5000),
                "show_images_in_cell" => s.show_images_in_cell = value == "true",
                "data_font" => s.data_font = value.chars().take(200).collect(),
                "editor_font" => s.editor_font = value.chars().take(200).collect(),
                "rows_limit" => s.rows_limit = value.parse::<usize>().ok().filter(|n| *n >= 1).unwrap_or(10_000_000),
                "cell_word_wrap" => s.cell_word_wrap = value == "true",
                "editor_word_wrap" => s.editor_word_wrap = value == "true",
                "filter_delay_ms" => s.filter_delay_ms = value.parse::<u64>().ok().filter(|n| *n <= 10_000).unwrap_or(200),
                "filter_escape" => s.filter_escape = value.chars().take(1).collect(),
                "results_font_size" => s.results_font_size = font_size(value),
                "tab_size" => s.tab_size = value.parse::<usize>().ok().filter(|n| (1..=16).contains(n)).unwrap_or(4),
                "indent_with_tabs" => s.indent_with_tabs = value == "true",
                "wrap_lines" => s.wrap_lines = WrapLines::ALL.into_iter().find(|w| w.key() == value).unwrap_or(WrapLines::Never),
                "identifier_quotes" => s.identifier_quotes = IdentifierQuotes::ALL.into_iter().find(|q| q.key() == value).unwrap_or(IdentifierQuotes::Double),
                "auto_completion" => s.auto_completion = value == "true",
                "keywords_upper" => s.keywords_upper = value == "true",
                "error_indicators" => s.error_indicators = value == "true",
                "horizontal_tiling" => s.horizontal_tiling = value == "true",
                "close_button_on_tabs" => s.close_button_on_tabs = value == "true",
                k if k.starts_with("syntax_") => s.syntax.set(&k["syntax_".len()..], value),
                "disable_regex" => s.disable_regex = value == "true",
                _ => {}
            }
        }
        s
    }

    /// The settings as the text of a settings file.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        let mut put = |key: &str, value: &dyn std::fmt::Display| text.push_str(&format!("{key}={value}\n"));
        put("theme", &self.theme.as_str());
        self.transfer.write(&mut put);
        put("language", &self.language.map_or("system", Language::code));
        put("zoom", &self.zoom);
        put("null_text", &self.null_text.replace('\n', " "));
        put("prefetch_size", &self.prefetch_size);
        put("complete_threshold", &self.complete_threshold);
        put("prompt_sql_tabs_in_new_project", &self.prompt_sql_tabs_in_new_project);
        put("editor_font_size", &self.editor_font_size);
        put("show_edit_cell", &self.show_edit_cell);
        put("show_sql_log", &self.show_sql_log);
        put("show_schema_dock", &self.show_schema_dock);
        put("show_plot_dock", &self.show_plot_dock);
        for (id, place) in DockId::ALL.iter().zip(self.dock_places) {
            put(&format!("dock_{}", id.key()), &place.key());
        }
        put("show_db_toolbar", &self.show_db_toolbar);
        put("extra_db_toolbar", &self.show_extra_db_toolbar);
        put("show_project_toolbar", &self.show_project_toolbar);
        put("show_format_toolbar", &self.show_format_toolbar);
        put("open_tabs", &self.open_tabs.iter().map(|o| if *o { '1' } else { '0' }).collect::<String>());
        put("max_recent_files", &self.max_recent_files);
        put("auto_load_last_db", &self.auto_load_last_db);
        put("recent_read_only_shortcuts", &self.recent_read_only_shortcuts);
        put("refresh_read_only_on_change", &self.refresh_read_only_on_change);
        put("default_location", &self.default_location.key());
        put_path(&mut put, "default_location_path", &self.default_location_path);
        if self.default_location == DefaultLocation::RememberLast {
            for (kind, dir) in &self.last_dirs {
                put_path(&mut put, &format!("last_dir_{kind}"), dir);
            }
        }
        for area in ToolbarArea::ALL {
            put(area.key(), &self.toolbar_styles[area.index()].key());
        }
        put("db_file_extensions", &self.db_file_extensions.replace('\n', " "));
        put("new_db_encoding", &if self.new_db_utf16 { "UTF-16" } else { "UTF-8" });
        put("foreign_keys_on_open", &self.foreign_keys_on_open);
        put("ask_collations", &self.ask_collations);
        put("schema_remove_line_breaks", &self.schema_remove_line_breaks);
        put("default_field_type", &self.default_field_type);
        put("structure_font_size", &self.structure_font_size);
        put("sql_after_open", &self.sql_after_open.replace('\\', "\\\\").replace('\r', "").replace('\n', "\\n"));
        put("data_font_size", &self.data_font_size);
        let mut colors = self.cell_colors;
        for (key, slot) in CellColors::KEYS.iter().zip(colors.slots()) {
            put(&format!("color_{key}"), &color_text(*slot));
        }
        put("symbol_limit", &self.symbol_limit);
        put("show_images_in_cell", &self.show_images_in_cell);
        put("data_font", &self.data_font.replace('\n', " "));
        put("editor_font", &self.editor_font.replace('\n', " "));
        put("rows_limit", &self.rows_limit);
        put("cell_word_wrap", &self.cell_word_wrap);
        put("editor_word_wrap", &self.editor_word_wrap);
        put("filter_delay_ms", &self.filter_delay_ms);
        put("filter_escape", &self.filter_escape);
        put("results_font_size", &self.results_font_size);
        put("tab_size", &self.tab_size);
        put("indent_with_tabs", &self.indent_with_tabs);
        put("wrap_lines", &self.wrap_lines.key());
        put("identifier_quotes", &self.identifier_quotes.key());
        put("auto_completion", &self.auto_completion);
        put("keywords_upper", &self.keywords_upper);
        put("error_indicators", &self.error_indicators);
        put("horizontal_tiling", &self.horizontal_tiling);
        put("close_button_on_tabs", &self.close_button_on_tabs);
        for item in SyntaxItem::ALL {
            let format = self.syntax.get(item);
            put(&format!("syntax_{}_color", item.key()), &color_text(format.color));
            if item.has_font_style() {
                put(&format!("syntax_{}_bold", item.key()), &format.bold);
                put(&format!("syntax_{}_italic", item.key()), &format.italic);
                put(&format!("syntax_{}_underline", item.key()), &format.underline);
            }
        }
        put("disable_regex", &self.disable_regex);
        for p in &self.recent_files {
            put_path(&mut put, "recent", p);
        }
        format!("# DB Viewer settings\n{text}")
    }

    pub fn save(&self) -> std::io::Result<()> {
        if cfg!(test) {
            return Ok(());
        }
        let Some(path) = config_path() else { return Ok(()) };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_private(&path, without_temporary(&self.to_text()).as_bytes())
    }

    /// Preferences > Export Settings: write the settings to a file.
    pub fn export_to(&self, path: &std::path::Path) -> std::io::Result<()> {
        write_private(path, self.to_text().as_bytes())
    }

    /// Preferences > Import Settings: read settings from a file written by
    /// Export Settings, or an INI settings file; the
    /// settings that an INI file does not have keep their values in
    /// `current`.
    pub fn import_from(path: &std::path::Path, current: &Settings) -> Result<Settings, String> {
        const MAX_SIZE: u64 = 1024 * 1024;
        let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        if size > MAX_SIZE {
            return Err(tr("The file is too large to be a settings file.").into());
        }
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        if text.starts_with("# DB Viewer settings") {
            return Ok(Settings::parse(&text));
        }
        match ini_settings_lines(&text) {
            Some(lines) => Ok(Settings::parse(&format!("{}{lines}", current.to_text()))),
            None => Err(tr("The file is not a DB Viewer settings file.").into()),
        }
    }

    /// Move `path` to the top of the recent files list.
    pub fn add_recent(&mut self, path: PathBuf) {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        self.recent_files.retain(|p| p != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(self.max_recent_files.clamp(1, MAX_RECENT_LIMIT));
    }
}

/// The settings text with the values set by `-o` for this run replaced by
/// the values of the settings file, unless they were changed meanwhile.
fn without_temporary(text: &str) -> String {
    let Ok(temporary) = TEMPORARY.lock() else { return text.to_owned() };
    if temporary.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match line.split_once('=').and_then(|(k, v)| temporary.iter().find(|(tk, tv, _)| tk == k && tv == v)) {
            Some((k, _, original)) => out.push_str(&format!("{k}={original}")),
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Undo the escaping of multi-line values: `\\n` is a line break and
/// `\\\\` a backslash.
fn unescape_line(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

/// A font size from the settings file (0 or 6 to 48 points).
fn font_size(value: &str) -> f32 {
    value.parse::<f32>().ok().filter(|z| *z == 0.0 || (6.0..=48.0).contains(z)).unwrap_or(0.0)
}

/// Write `key=path`, skipping paths that cannot be stored in one line.
fn put_path(put: &mut impl FnMut(&str, &dyn std::fmt::Display), key: &str, path: &std::path::Path) {
    let s = path.to_string_lossy();
    if !s.contains('\n') && !s.is_empty() {
        put(key, &s);
    }
}

/// The settings file is readable only by the user.
fn write_private(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    write_file_safely(path, data, Some(0o600))
}

/// Write `data` to `path` so that the old content is only replaced once the
/// new content is completely on disk: the data goes to a new temporary file
/// in the same folder, which then takes the place of the old file. A crash
/// or a full disk while writing therefore never leaves an empty or cut-off
/// file. The file keeps its permissions
/// (or gets `mode` on Unix), and a symbolic link stays a link to the file.
pub fn write_file_safely(path: &std::path::Path, data: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    use std::io::Write;
    replace_file_with(path, mode, |out| out.write_all(data))
}

/// Like [`write_file_safely`], with the content written by `write` (for
/// exports, which are too large to be put together in memory first). When
/// `write` or writing to the disk fails, the old file is kept as it was
/// (a failed export must not leave a cut-off file).
pub fn replace_file_with<E: From<std::io::Error>>(
    path: &std::path::Path,
    mode: Option<u32>,
    write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> Result<(), E>,
) -> Result<(), E> {
    use std::io::Write;
    let target = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(path)?,
        _ => path.to_path_buf(),
    };
    let dir = target.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let name = target.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name"))?;
    let old_permissions = std::fs::metadata(&target).ok().map(|m| m.permissions());
    let mut options = std::fs::OpenOptions::new();
    // create_new never opens an existing file or follows a link.
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(mode.or(old_permissions.as_ref().map(|p| p.mode() & 0o7777)).unwrap_or(0o666));
    }
    // Windows has no Unix modes: files get the access rights of their
    // folder, and the settings and temporary folders are the user's own.
    #[cfg(not(unix))]
    let _ = (mode, &old_permissions);
    let (tmp, file) = (0..100)
        .find_map(|n| {
            let tmp = dir.join(format!(".{}.{}-{n}.tmp", name.to_string_lossy(), std::process::id()));
            match options.open(&tmp) {
                Ok(f) => Some(Ok((tmp, f))),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => Some(Err(e)),
            }
        })
        .unwrap_or_else(|| Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, "no free temporary file name")))?;
    let result = (|| {
        let mut out = std::io::BufWriter::new(file);
        write(&mut out)?;
        out.flush()?;
        let file = out.into_inner().map_err(std::io::IntoInnerError::into_error)?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            // Also when the umask made the new file stricter or looser.
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    } else if let Ok(d) = std::fs::File::open(dir) {
        // Make the rename itself durable.
        let _ = d.sync_all();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The choices of the import and export dialogs are kept, also
    /// those read from INI settings.
    #[test]
    fn transfer_settings_round_trip() {
        let mut s = Settings::default();
        s.transfer.export_csv.separator = ';';
        s.transfer.export_csv.quote = None;
        s.transfer.export_csv.line_end = "\r\n".into();
        s.transfer.export_csv.encoding = crate::text_encoding::TextEncoding::Latin1;
        s.transfer.import_csv.separator = '§';
        s.transfer.import_csv.trim_fields = false;
        s.transfer.sql_multi_row = true;
        s.transfer.export_json_pretty = false;
        let back = Settings::parse(&s.to_text());
        let (a, b) = (&back.transfer, &s.transfer);
        assert_eq!((a.export_csv.separator, a.export_csv.quote, a.export_csv.line_end.as_str()), (';', None, "\r\n"));
        assert_eq!(a.export_csv.encoding, b.export_csv.encoding);
        assert_eq!((a.import_csv.separator, a.import_csv.trim_fields), ('§', false));
        assert!(a.sql_multi_row && !a.export_json_pretty);
        assert_eq!(ini_setting("exportcsv", "quotecharacter", "0"), Some(("export_csv.quote", String::new())));
    }

    /// Files are replaced as a whole, keep their permissions, and a link
    /// stays a link; no temporary files are left behind.
    #[cfg(unix)]
    #[test]
    fn files_are_written_safely() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_dir("write_safely");
        let file = dir.join("p.sqbpro");
        std::fs::write(&file, "old").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_file_safely(&file, b"new", None).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "new");
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        let link = dir.join("link.sqbpro");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        write_file_safely(&link, b"via link", None).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "via link");
        write_file_safely(&dir.join("settings"), b"x", Some(0o600)).unwrap();
        assert_eq!(std::fs::metadata(dir.join("settings")).unwrap().permissions().mode() & 0o777, 0o600);
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Every setting survives writing and reading the settings file, and
    /// invalid values fall back to the defaults.
    #[test]
    fn settings_round_trip() {
        let mut s = Settings {
            default_location: DefaultLocation::Fixed,
            default_location_path: PathBuf::from("/home/user/db"),
            toolbar_styles: [ToolbarStyle::IconOnly, ToolbarStyle::TextUnderIcon, ToolbarStyle::TextOnly, ToolbarStyle::TextBesideIcon, ToolbarStyle::IconOnly],
            new_db_utf16: true,
            foreign_keys_on_open: false,
            default_field_type: "TEXT".into(),
            sql_after_open: "PRAGMA cache_size = 1000;\nSELECT 'a\\nb';".into(),
            ..Default::default()
        };
        s.cell_colors.null_bg = Some([0x12, 0xab, 0xff]);
        s.filter_escape = "#".into();
        s.wrap_lines = WrapLines::Word;
        s.identifier_quotes = IdentifierQuotes::Brackets;
        s.open_tabs = [true, false, true, true];
        s.disable_regex = true;
        let back = Settings::parse(&s.to_text());
        assert_eq!(back.to_text(), s.to_text());
        assert_eq!(back.sql_after_open, s.sql_after_open);
        assert_eq!(back.cell_colors.null_bg, Some([0x12, 0xab, 0xff]));

        let bad = Settings::parse("tab_size=99\ndefault_field_type=EVIL\ncolor_null_fg=#12\nsymbol_limit=0\n");
        assert_eq!(bad.tab_size, 4);
        assert_eq!(bad.default_field_type, "INTEGER");
        assert_eq!(bad.cell_colors.null_fg, None);
        assert_eq!(bad.symbol_limit, 5000);
    }

    #[test]
    fn identifier_quotes() {
        assert_eq!(IdentifierQuotes::Double.quote("a\"b"), "\"a\"\"b\"");
        assert_eq!(IdentifierQuotes::Grave.quote("a`b"), "`a``b`");
        assert_eq!(IdentifierQuotes::Brackets.quote("a b"), "[a b]");
        assert_eq!(IdentifierQuotes::Brackets.quote("a]b"), "\"a]b\"");
    }

    /// Settings given with -o are used for this run, but the settings file
    /// keeps its own values unless the user changed them meanwhile.
    #[test]
    fn ini_option_names() {
        assert_eq!(ini_setting("editor", "tabsize", "8"), Some(("tab_size", "8".into())));
        assert_eq!(ini_setting("General", "toolbarStyle", "3"), Some(("toolbar_style", "under".into())));
        assert_eq!(ini_setting("General", "toolbarStyle", "9"), None);
        assert_eq!(ini_setting("General", "language", "sv_SE"), Some(("language", "sv".into())));
        assert_eq!(ini_setting("General", "language", "zh_TW"), Some(("language", "zh_TW".into())));
        assert_eq!(ini_setting("db", "savedefaultlocation", "1"), Some(("default_location", "fixed".into())));
        assert_eq!(ini_setting("databrowser", "null_fg_colour", "#ff0000"), Some(("color_null_fg", "#ff0000".into())));
        assert_eq!(ini_setting("General", "recentFileList", "x"), None);
        let s = Settings::parse(&format!("{}={}\n", "wrap_lines", ini_setting("editor", "wrap_lines", "2").unwrap().1));
        assert_eq!(s.wrap_lines, WrapLines::Character);
    }

    #[test]
    fn syntax_highlighting_settings() {
        let mut s = Settings::default();
        assert!(s.syntax.get(SyntaxItem::Keyword).bold && !s.syntax.get(SyntaxItem::Comment).bold, "the defaults");
        s.syntax.get_mut(SyntaxItem::Comment).italic = true;
        s.syntax.get_mut(SyntaxItem::String).color = Some([0xff, 0, 0x10]);
        s.syntax.get_mut(SyntaxItem::SelectionBackground).color = Some([1, 2, 3]);
        let back = Settings::parse(&s.to_text());
        assert_eq!(back.syntax, s.syntax);
        assert_eq!(ini_setting_any("syntaxhighlighter", "selected_bg_colour", "#010203"), Some(("syntax_selected_bg_color".into(), "#010203".into())));
        assert_eq!(ini_setting_any("syntaxhighlighter", "background_bold", "true"), None, "colour only");
        assert_eq!(ini_setting_any("editor", "tabsize", "8"), Some(("tab_size".into(), "8".into())));
    }

    /// INI settings files can be imported.
    #[test]
    fn ini_settings_file() {
        let ini = "[%General]\nappStyle=1\nlanguage=sv_SE\nrecentFileList=/a.db, /b.db\n\n[databrowser]\n\
            null_bg_colour=@Variant(\\0\\0\\0\\x43\\x1\\xff\\xff\\x12\\x12\\xab\\xab\\xff\\xff\\0\\0)\n\
            null_text=\"x, y\"\n[syntaxhighlighter]\nkeyword_colour=#123456\nkeyword_bold=false\ncomment_italic=true\n[editor]\ntabsize=8\n";
        let lines = ini_settings_lines(ini).unwrap();
        let s = Settings::parse(&format!("{}{lines}", Settings::default().to_text()));
        assert_eq!(s.theme, ThemeChoice::Dark);
        assert_eq!(s.language, Some(Language::from_code("sv").unwrap()));
        assert_eq!(s.cell_colors.null_bg, Some([0x12, 0xab, 0xff]));
        assert_eq!(s.null_text, "x, y");
        assert_eq!(s.syntax.get(SyntaxItem::Keyword), SyntaxFormat { color: Some([0x12, 0x34, 0x56]), bold: false, italic: false, underline: false });
        assert!(s.syntax.get(SyntaxItem::Comment).italic);
        assert_eq!(s.tab_size, 8);
        assert!(s.recent_files.is_empty(), "lists are not read");
        assert_eq!(ini_settings_lines("tab_size=4\n"), None, "not an INI file");
    }

    #[test]
    fn temporary_options() {
        assert!(apply_command_line_options(&["tab_size".into()], &[]).is_err());
        assert!(apply_command_line_options(&["General/recent=/x.db".into()], &[]).is_err());
        apply_command_line_options(&["editor/keywords_upper=false".into()], &[]).unwrap();
        let loaded = Settings::parse(&format!("{}\nkeywords_upper=false\n", Settings::default().to_text()));
        assert!(!loaded.keywords_upper);
        let saved = without_temporary(&loaded.to_text());
        assert!(saved.contains("keywords_upper=true\n"), "the file keeps its value");
        let changed = Settings { keywords_upper: true, ..loaded };
        assert!(without_temporary(&changed.to_text()).contains("keywords_upper=true\n"));
        TEMPORARY.lock().unwrap().clear();
    }
}
