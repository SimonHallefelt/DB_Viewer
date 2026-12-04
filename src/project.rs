//! Project files (`.sqbpro`): the database, attached databases,
//! the open main tab, the Browse Data settings of each table and the SQL
//! tabs. The element and attribute names of the XML follow a fixed, widely
//! used layout, so the files stay readable by other versions and tools.
//!
//! Opening a project never executes SQL; the SQL tabs are only loaded.

use crate::i18n::tr;
use crate::trf;
use crate::cell_format::{parse_xml, xml_escape, XmlElement};
use crate::db::SortOrder;
use crate::gui::format::{color_from_hex, color_to_hex, CellStyle, ColumnFormat, CondFormat, DisplayFormat, HAlign};
use crate::text_encoding::TextEncoding;
use eframe::egui::Color32;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// File extension of project files.
pub const EXTENSION: &str = "sqbpro";
/// Largest project file that is read.
const MAX_PROJECT_SIZE: u64 = 64 * 1024 * 1024;

/// The tab names used in `<main_tabs open="…">`.
const TAB_NAMES: [&str; 4] = ["structure", "browser", "pragmas", "query"];

/// The pragmas stored with the database of a project and sets again
/// when the project is opened.
pub const PROJECT_PRAGMAS: [&str; 5] = ["foreign_keys", "case_sensitive_like", "temp_store", "wal_autocheckpoint", "synchronous"];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Project {
    pub db_path: PathBuf,
    pub read_only: bool,
    /// Values of [`PROJECT_PRAGMAS`] (integers).
    pub pragmas: Vec<(String, i64)>,
    /// (schema name, file)
    pub attached: Vec<(String, PathBuf)>,
    /// 0 = Database Structure, 1 = Browse Data, 2 = Edit Pragmas, 3 = Execute SQL
    pub main_tab: usize,
    /// The table shown in Browse Data (qualified name).
    pub browse_table: Option<String>,
    /// The tables of all data browsers, in order;
    /// empty when there is only the one of `browse_table`.
    pub browsers: Vec<String>,
    /// The titles given to the data browsers with Rename Data Browser,
    /// in the order of `browsers` (`None`: the table name is shown).
    pub browser_titles: Vec<Option<String>>,
    pub default_encoding: Option<TextEncoding>,
    pub tables: Vec<TableSettings>,
    pub sql_tabs: Vec<SqlTabSettings>,
    pub current_sql_tab: usize,
}

/// Browse Data settings of one table. Columns are given by position.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TableSettings {
    pub schema: String,
    pub name: String,
    pub show_rowid: bool,
    pub encoding: Option<TextEncoding>,
    pub frozen: usize,
    pub sort: Vec<(usize, SortOrder)>,
    pub filters: Vec<(usize, String)>,
    pub global_filter: String,
    pub hidden: Vec<usize>,
    pub formats: Vec<(usize, ColumnFormat)>,
    /// The Plot dock for this table: the X column (empty: row number) and
    /// the Y columns (name, right axis, colour).
    pub plot_x: String,
    pub plot_y: Vec<(String, bool, Color32)>,
    /// The line style and point shape of the plot, as project files
    /// number them.
    pub plot_style: (u8, u8),
    /// Unlock view editing: the key column of a view (empty: locked).
    pub unlock_key: String,
    /// Column widths: (column, width).
    pub widths: Vec<(usize, f32)>,
}

impl TableSettings {
    /// The name used in the GUI (see `SchemaObject::qualified_name`).
    pub fn qualified_name(&self) -> String {
        if self.schema == "main" || self.schema.is_empty() { self.name.clone() } else { format!("{}.{}", self.schema, self.name) }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqlTabSettings {
    pub name: String,
    pub text: String,
    /// The SQL file the tab is linked to; its text is read from there.
    pub file: Option<PathBuf>,
}

/// The font description of project files: family, size, pixel size,
/// style hint, weight, italic, underline, strike out, fixed pitch, raw mode.
fn font_string(style: &CellStyle) -> String {
    let size = style.font_size.unwrap_or(10);
    // Commas would end the family name; font strings cannot hold them.
    let family = style.font_family.as_deref().map(|f| f.replace(',', " ")).unwrap_or_else(|| "Sans Serif".into());
    format!("{family},{size},-1,5,{},{},{},0,0,0", if style.bold { 75 } else { 50 }, u8::from(style.italic), u8::from(style.underline))
}

fn parse_font(font: &str, style: &mut CellStyle) {
    let fields: Vec<&str> = font.split(',').collect();
    // The generic default font means the font of the grid.
    style.font_family = fields.first().map(|f| f.trim()).filter(|f| !f.is_empty() && !["Sans Serif", "MS Shell Dlg 2", "Monospace"].contains(f)).map(|f| f.chars().take(200).collect());
    // Bold is written as 75 by older files and as 700 by newer ones.
    style.bold = fields.get(4).and_then(|w| w.trim().parse::<u32>().ok()).is_some_and(|w| (63..100).contains(&w) || w >= 600);
    style.italic = fields.get(5).is_some_and(|v| v.trim() == "1");
    style.underline = fields.get(6).is_some_and(|v| v.trim() == "1");
    // Files store the default size (10 points) for every format.
    style.font_size = fields
        .get(1)
        .and_then(|v| v.trim().parse::<f32>().ok())
        .map(|v| v.round() as u8)
        .filter(|v| *v != 10 && crate::gui::format::CELL_FONT_SIZES.contains(v));
}

/// Alignment flags: left 1, right 2, horizontal centre 4, justify 8.
fn align_number(align: Option<HAlign>) -> u32 {
    match align {
        None => 0,
        Some(HAlign::Left) => 1,
        Some(HAlign::Right) => 2,
        Some(HAlign::Center) => 4,
        Some(HAlign::Justify) => 8,
    }
}

fn parse_align(value: &str) -> Option<HAlign> {
    let n: u32 = value.trim().parse().ok()?;
    if n & 8 != 0 {
        Some(HAlign::Justify)
    } else if n & 4 != 0 {
        Some(HAlign::Center)
    } else if n & 2 != 0 {
        Some(HAlign::Right)
    } else if n & 1 != 0 {
        Some(HAlign::Left)
    } else {
        None
    }
}

fn write_format(out: &mut String, condition: &str, style: &CellStyle) {
    let _ = write!(out, "<format condition=\"{}\"", xml_escape(condition));
    if let Some(bg) = style.bg {
        let _ = write!(out, " background=\"{}\"", color_to_hex(bg));
    }
    if let Some(fg) = style.fg {
        let _ = write!(out, " foreground=\"{}\"", color_to_hex(fg));
    }
    let _ = write!(out, " font=\"{}\" align=\"{}\"/>", font_string(style), align_number(style.align));
}

fn read_style(el: &XmlElement) -> CellStyle {
    let mut style = CellStyle {
        bg: el.attr("background").and_then(color_from_hex),
        fg: el.attr("foreground").and_then(color_from_hex),
        align: el.attr("align").and_then(parse_align),
        ..Default::default()
    };
    if let Some(font) = el.attr("font") {
        parse_font(font, &mut style);
    }
    style
}

fn bool_attr(el: &XmlElement, name: &str) -> bool {
    el.attr(name).is_some_and(|v| v.trim() == "1")
}

fn index_attr(el: &XmlElement) -> Option<usize> {
    el.attr("index")?.trim().parse().ok()
}

impl Project {
    /// The project file as XML. Paths of a database next to the project
    /// file are written relative to it.
    pub fn to_xml(&self, project_file: &Path) -> String {
        let mut x = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<sqlb_project>\n");
        let db_path = match (self.db_path.parent(), project_file.parent()) {
            (Some(a), Some(b)) if a == b => PathBuf::from(self.db_path.file_name().unwrap_or_default()),
            _ => self.db_path.clone(),
        };
        let pragmas: String = self.pragmas.iter().map(|(name, value)| format!(" {name}=\"{value}\"")).collect();
        let _ = writeln!(x, "  <db path=\"{}\" readonly=\"{}\"{pragmas}/>", xml_escape(&db_path.to_string_lossy()), u8::from(self.read_only));
        x.push_str("  <attached>\n");
        for (schema, path) in &self.attached {
            let _ = writeln!(x, "    <db schema=\"{}\" path=\"{}\"/>", xml_escape(schema), xml_escape(&path.to_string_lossy()));
        }
        x.push_str("  </attached>\n");
        let _ = writeln!(x, "  <window><main_tabs open=\"{}\" current=\"{}\"/></window>", TAB_NAMES.join(" "), self.main_tab.min(3));
        x.push_str("  <tab_browse>\n");
        // One entry per data browser (the table as a serialised
        // identifier), then the shown one.
        for (i, t) in self.browsers.iter().enumerate() {
            let custom = self.browser_titles.get(i).cloned().flatten();
            let _ = writeln!(
                x,
                "    <table title=\"{}\" custom_title=\"{}\" dock_id=\"{}\" table=\"{}\"/>",
                xml_escape(custom.as_deref().unwrap_or(t)),
                u8::from(custom.is_some()),
                i + 1,
                xml_escape(&serialise_table(t))
            );
        }
        if let Some(t) = &self.browse_table {
            let _ = writeln!(x, "    <current_table name=\"{}\"/>", xml_escape(t));
        }
        let _ = writeln!(x, "    <default_encoding codec=\"{}\"/>", self.default_encoding.map_or("", TextEncoding::codec_name));
        x.push_str("    <browse_table_settings>\n");
        for t in &self.tables {
            let _ = writeln!(
                x,
                "      <table schema=\"{}\" name=\"{}\" show_row_id=\"{}\" encoding=\"{}\" plot_x_axis=\"{}\" unlock_view_pk=\"{}\" freeze_columns=\"{}\">",
                xml_escape(&t.schema),
                xml_escape(&t.name),
                u8::from(t.show_rowid),
                t.encoding.map_or("", TextEncoding::codec_name),
                xml_escape(&t.plot_x),
                xml_escape(if t.unlock_key.is_empty() { "_rowid_" } else { &t.unlock_key }),
                t.frozen
            );
            x.push_str("        <sort>");
            for (c, order) in &t.sort {
                let _ = write!(x, "<column index=\"{c}\" mode=\"{}\"/>", u8::from(*order == SortOrder::Descending));
            }
            x.push_str("</sort>\n        <column_widths>");
            for (c, w) in &t.widths {
                let _ = write!(x, "<column index=\"{c}\" value=\"{}\"/>", w.round() as i64);
            }
            x.push_str("</column_widths>\n        <filter_values>");
            for (c, f) in &t.filters {
                let _ = write!(x, "<column index=\"{c}\" value=\"{}\"/>", xml_escape(f));
            }
            x.push_str("</filter_values>\n        <conditional_formats>");
            for (c, f) in t.formats.iter().filter(|(_, f)| !f.conditions.is_empty() || !f.style.is_default()) {
                let _ = write!(x, "<column index=\"{c}\">");
                for cond in &f.conditions {
                    write_format(&mut x, &cond.condition, &cond.style);
                }
                // The style of the whole column is a format without a
                // condition (it matches every row).
                if !f.style.is_default() {
                    write_format(&mut x, "", &f.style);
                }
                x.push_str("</column>");
            }
            x.push_str("</conditional_formats>\n        <display_formats>");
            for (c, f) in &t.formats {
                if let Some(d) = &f.display {
                    // The expression is stored; the format name helps to
                    // show the right choice in the dialog again.
                    let column = String::new();
                    let value = match d {
                        DisplayFormat::Custom(e) => e.clone(),
                        _ => d.expression(&column),
                    };
                    let _ = write!(x, "<column index=\"{c}\" value=\"{}\" format=\"{}\"/>", xml_escape(&value), d.key());
                }
            }
            x.push_str("</display_formats>\n        <hidden_columns>");
            for c in &t.hidden {
                let _ = write!(x, "<column index=\"{c}\" value=\"1\"/>");
            }
            x.push_str("</hidden_columns>\n        <plot_y_axes>");
            for (name, right, colour) in &t.plot_y {
                let element = if *right { "y2_axis" } else { "y_axis" };
                let _ = write!(x, "<{element} name=\"{}\" line_style=\"{}\" point_shape=\"{}\" colour=\"{}\" active=\"1\"/>", xml_escape(name), t.plot_style.0, t.plot_style.1, color_to_hex(*colour));
            }
            x.push_str("</plot_y_axes>\n");
            // One <filter> per term of "Filter on every column".
            x.push_str("        <global_filter>");
            for term in crate::sql::global_filter_terms(&t.global_filter) {
                let _ = write!(x, "<filter value=\"{}\"/>", xml_escape(&term));
            }
            x.push_str("</global_filter>\n");
            x.push_str("      </table>\n");
        }
        x.push_str("    </browse_table_settings>\n  </tab_browse>\n  <tab_sql>\n");
        for tab in &self.sql_tabs {
            match &tab.file {
                Some(file) => {
                    let _ = writeln!(x, "    <sql name=\"{}\" filename=\"{}\">-- Reference to file \"{}\"</sql>", xml_escape(&tab.name), xml_escape(&file.to_string_lossy()), xml_escape(&file.to_string_lossy()));
                }
                None => {
                    let _ = writeln!(x, "    <sql name=\"{}\">{}</sql>", xml_escape(&tab.name), xml_escape(&tab.text));
                }
            }
        }
        let _ = writeln!(x, "    <current_tab id=\"{}\"/>\n  </tab_sql>\n</sqlb_project>", self.current_sql_tab);
        x
    }

    /// Read a project from XML. Relative database paths are resolved
    /// against the folder of `project_file`.
    pub fn from_xml(text: &str, project_file: &Path) -> Result<Project, String> {
        let root = parse_xml(text).map_err(|e| trf!("The project file is not valid XML: {e}", e))?;
        if root.name != "sqlb_project" {
            return Err(tr("This is not a DB Viewer project file.").into());
        }
        let base = project_file.parent().unwrap_or(Path::new(""));
        let resolve = |p: &str| {
            let path = PathBuf::from(p);
            if path.is_absolute() { path } else { base.join(path) }
        };
        let db = root.child("db").ok_or(tr("The project names no database."))?;
        let mut project = Project {
            db_path: resolve(db.attr("path").ok_or(tr("The project names no database."))?),
            read_only: bool_attr(db, "readonly"),
            pragmas: PROJECT_PRAGMAS
                .iter()
                .filter_map(|name| Some(((*name).to_owned(), db.attr(name)?.trim().parse::<i64>().ok()?)))
                .collect(),
            ..Default::default()
        };
        if let Some(attached) = root.child("attached") {
            for d in attached.children_named("db") {
                if let (Some(schema), Some(path)) = (d.attr("schema"), d.attr("path")) {
                    project.attached.push((schema.to_owned(), resolve(path)));
                }
            }
        }
        // A project file may come from anyone: a database on another
        // computer is refused, so that opening the project contacts no
        // server (see `platform::is_network_path`).
        if let Some(path) = std::iter::once(&project.db_path).chain(project.attached.iter().map(|(_, p)| p)).find(|p| crate::platform::is_network_path(p)) {
            return Err(trf!("The project names a database on another computer ({path}). Project files may only name databases on this computer.", path = path.display()));
        }
        if let Some(tabs) = root.child("window").and_then(|w| w.child("main_tabs")) {
            // `current` counts the open tabs; map it to the tab name.
            let open: Vec<&str> = tabs.attr("open").unwrap_or("structure browser pragmas query").split_whitespace().collect();
            let current: usize = tabs.attr("current").and_then(|c| c.parse().ok()).unwrap_or(0);
            project.main_tab = open.get(current).and_then(|n| TAB_NAMES.iter().position(|t| t == n)).unwrap_or(0);
        }
        if let Some(browse) = root.child("tab_browse") {
            for t in browse.children_named("table") {
                let Some(table) = t.attr("table").map(deserialise_table).filter(|t| !t.is_empty()) else { continue };
                project.browsers.push(table);
                project.browser_titles.push(t.attr("title").filter(|_| t.attr("custom_title") == Some("1")).map(str::to_owned));
            }
            // Older project files have the shown table here, serialised or as
            // "schema.name" or "name".
            project.browse_table = browse
                .child("current_table")
                .and_then(|t| t.attr("name"))
                .map(|t| {
                    let t = deserialise_table(t);
                    t.strip_prefix("main.").map(str::to_owned).unwrap_or(t)
                })
                .or_else(|| project.browsers.first().cloned())
                .filter(|t| !t.is_empty());
            project.default_encoding = browse.child("default_encoding").and_then(|e| e.attr("codec")).and_then(TextEncoding::from_codec_name);
            if let Some(settings) = browse.child("browse_table_settings") {
                for t in settings.children_named("table") {
                    project.tables.push(read_table(t));
                }
            }
        }
        if let Some(sql) = root.child("tab_sql") {
            for s in sql.children_named("sql") {
                let file = s.attr("filename").filter(|f| !f.is_empty()).map(resolve);
                // A linked tab holds only a placeholder; its text is the file's.
                let text = if file.is_some() { String::new() } else { s.text.clone() };
                project.sql_tabs.push(SqlTabSettings { name: s.attr("name").unwrap_or("SQL").to_owned(), text, file });
            }
            project.current_sql_tab = sql.child("current_tab").and_then(|c| c.attr("id")).and_then(|i| i.parse().ok()).unwrap_or(0);
        }
        Ok(project)
    }

    /// Write the project file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::config::write_file_safely(path, self.to_xml(path).as_bytes(), None).map_err(|e| trf!("Could not save the project '{path}': {e}", path = path.display(), e))
    }

    /// Read a project file.
    pub fn load(path: &Path) -> Result<Project, String> {
        let size = std::fs::metadata(path).map_err(|e| trf!("Could not open '{path}': {e}", path = path.display(), e))?.len();
        if size > MAX_PROJECT_SIZE {
            return Err(tr("The project file is too large.").into());
        }
        let text = std::fs::read_to_string(path).map_err(|e| trf!("Could not read '{path}': {e}", path = path.display(), e))?;
        Project::from_xml(&text, path)
    }
}

/// A table in the serialised form of project files:
/// "<schema length>,<name length>:<schema><name>".
fn serialise_table(qualified: &str) -> String {
    let (schema, name) = match qualified.split_once('.') {
        Some((s, n)) if !s.is_empty() && !s.contains(['"', '[', '`']) => (s, n),
        _ => ("main", qualified),
    };
    format!("{},{}:{schema}{name}", schema.len(), name.len())
}

/// The qualified name (as `SchemaObject::qualified_name`) of a table in
/// the serialised form; other text is taken as a name.
fn deserialise_table(text: &str) -> String {
    let parsed = (|| {
        let (lengths, rest) = text.split_once(':')?;
        let (a, b) = lengths.split_once(',')?;
        let (a, b): (usize, usize) = (a.parse().ok()?, b.parse().ok()?);
        let schema = rest.get(..a)?;
        let name = rest.get(a..a.checked_add(b)?)?;
        (a + b == rest.len()).then(|| if schema == "main" || schema.is_empty() { name.to_owned() } else { format!("{schema}.{name}") })
    })();
    parsed.unwrap_or_else(|| text.to_owned())
}

fn read_table(t: &XmlElement) -> TableSettings {
    let mut s = TableSettings {
        schema: t.attr("schema").unwrap_or("main").to_owned(),
        name: t.attr("name").unwrap_or_default().to_owned(),
        show_rowid: bool_attr(t, "show_row_id"),
        encoding: t.attr("encoding").and_then(TextEncoding::from_codec_name).filter(|e| *e != TextEncoding::Utf8),
        frozen: t.attr("freeze_columns").and_then(|f| f.parse().ok()).unwrap_or(0),
        plot_x: t.attr("plot_x_axis").unwrap_or_default().to_owned(),
        unlock_key: t.attr("unlock_view_pk").filter(|k| !k.is_empty() && *k != "_rowid_").unwrap_or_default().to_owned(),
        ..Default::default()
    };
    if let Some(axes) = t.child("plot_y_axes") {
        for (element, right) in [("y_axis", false), ("y2_axis", true)] {
            for a in axes.children_named(element).filter(|a| a.attr("active").is_none_or(|v| v.trim() != "0")) {
                let name = a.attr("name").unwrap_or_default();
                if !name.is_empty() {
                    let colour = a.attr("colour").and_then(color_from_hex).unwrap_or(Color32::from_rgb(0x1f, 0x77, 0xb4));
                    s.plot_y.push((name.to_owned(), right, colour));
                    let number = |attr: &str| a.attr(attr).and_then(|v| v.trim().parse::<u8>().ok()).unwrap_or(0);
                    s.plot_style = (number("line_style"), number("point_shape"));
                }
            }
        }
    }
    let columns = |name: &str| t.child(name).into_iter().flat_map(|e| e.children_named("column")).filter_map(|c| index_attr(c).map(|i| (i, c)));
    for (i, c) in columns("sort") {
        let order = if c.attr("mode").is_some_and(|m| m.trim() == "1") { SortOrder::Descending } else { SortOrder::Ascending };
        s.sort.push((i, order));
    }
    for (i, c) in columns("column_widths") {
        if let Some(w) = c.attr("value").and_then(|v| v.trim().parse::<f32>().ok()).filter(|w| *w > 0.0 && *w < 5000.0) {
            s.widths.push((i, w));
        }
    }
    for (i, c) in columns("filter_values") {
        s.filters.push((i, c.attr("value").unwrap_or_default().to_owned()));
    }
    for (i, c) in columns("hidden_columns") {
        if c.attr("value").is_none_or(|v| v.trim() != "0") {
            s.hidden.push(i);
        }
    }
    let format_of = |i: usize, s: &mut TableSettings| -> usize {
        match s.formats.iter().position(|(c, _)| *c == i) {
            Some(p) => p,
            None => {
                s.formats.push((i, ColumnFormat::default()));
                s.formats.len() - 1
            }
        }
    };
    for (i, c) in columns("conditional_formats") {
        let p = format_of(i, &mut s);
        for f in c.children_named("format") {
            let condition = f.attr("condition").unwrap_or_default().to_owned();
            let style = read_style(f);
            if condition.trim().is_empty() {
                s.formats[p].1.style = style;
            } else {
                s.formats[p].1.conditions.push(CondFormat { condition, style });
            }
        }
    }
    for (i, c) in columns("display_formats") {
        let value = c.attr("value").unwrap_or_default();
        let display = c.attr("format").and_then(|k| DisplayFormat::from_key(k, value)).unwrap_or_else(|| DisplayFormat::Custom(value.to_owned()));
        if !value.trim().is_empty() && !value.contains(';') {
            let p = format_of(i, &mut s);
            s.formats[p].1.display = Some(display);
        }
    }
    s.formats.sort_by_key(|(c, _)| *c);
    s.global_filter = t
        .child("global_filter")
        .map(|g| g.children_named("filter").filter_map(|f| f.attr("value")).collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shown table of older project files.
    #[test]
    fn current_table_of_old_projects() {
        for (name, expected) in [("4,1:maint", "t"), ("main.t", "t"), ("t", "t"), ("3,1:auxt", "aux.t")] {
            let xml = format!(r#"<?xml version="1.0"?><sqlb_project><db path="x.db"/><tab_browse><current_table name="{name}"/></tab_browse></sqlb_project>"#);
            let p = Project::from_xml(&xml, Path::new("/tmp/p.sqbpro")).unwrap();
            assert_eq!(p.browse_table.as_deref(), Some(expected), "{name}");
        }
    }
    use eframe::egui::Color32;

    fn sample() -> Project {
        let style = CellStyle { bold: true, underline: true, fg: Some(Color32::from_rgb(200, 0, 0)), align: Some(HAlign::Center), font_size: Some(14), font_family: Some("DejaVu Serif".into()), ..Default::default() };
        Project {
            db_path: PathBuf::from("/data/x/shop.db"),
            read_only: true,
            pragmas: vec![("foreign_keys".into(), 1), ("synchronous".into(), 2)],
            attached: vec![("aux".into(), PathBuf::from("/other/a b.db"))],
            main_tab: 3,
            browse_table: Some("aux.items".into()),
            browsers: vec!["t1".into(), "aux.items".into()],
            browser_titles: vec![Some("Orders & more".into()), None],
            default_encoding: Some(TextEncoding::Windows1252),
            tables: vec![TableSettings {
                schema: "aux".into(),
                name: "items & <stuff>".into(),
                show_rowid: true,
                encoding: Some(TextEncoding::Latin1),
                frozen: 2,
                sort: vec![(1, SortOrder::Descending), (0, SortOrder::Ascending)],
                filters: vec![(2, ">5 \"q\"".into())],
                global_filter: "abc /x y/".into(),
                hidden: vec![3],
                plot_x: "when".into(),
                unlock_key: "code".into(),
                widths: vec![(0, 80.0), (2, 140.0)],
                plot_style: (5, 7),
                plot_y: vec![("price".into(), false, Color32::from_rgb(1, 2, 3)), ("count".into(), true, Color32::from_rgb(4, 5, 6))],
                formats: vec![
                    (0, ColumnFormat { display: Some(DisplayFormat::UnixEpoch), ..Default::default() }),
                    (1, ColumnFormat { display: Some(DisplayFormat::Custom("upper(x)".into())), style: style.clone(), conditions: vec![CondFormat { condition: "/^a/".into(), style }] }),
                ],
            }],
            sql_tabs: vec![
                SqlTabSettings { name: "SQL 1".into(), text: "SELECT '<&>', 'a\u{1f}b';\n-- x".into(), file: None },
                SqlTabSettings { name: "q.sql".into(), text: String::new(), file: Some(PathBuf::from("/data/x/q.sql")) },
            ],
            current_sql_tab: 1,
        }
    }

    #[test]
    fn round_trip() {
        let p = sample();
        let file = Path::new("/data/x/shop.sqbpro");
        let xml = p.to_xml(file);
        assert!(xml.contains("<db path=\"shop.db\""), "relative path next to the project: {xml}");
        let back = Project::from_xml(&xml, file).unwrap();
        assert_eq!(back, p);
    }

    /// A complete project file (abridged) is read.
    #[test]
    fn reads_project_xml() {
        let xml = r##"<?xml version="1.0" encoding="UTF-8"?><sqlb_project><db path="test.db" readonly="0" foreign_keys="1" case_sensitive_like="0" temp_store="0" wal_autocheckpoint="1000" synchronous="2"/><attached/><window><main_tabs open="structure browser query" current="2"/></window><tab_structure><column_width id="0" width="300"/></tab_structure><tab_browse><table title="t" custom_title="0" dock_id="1" table="4,1:maint"/><dock_state state="00"/><default_encoding codec=""/><browse_table_settings><table schema="main" name="t" show_row_id="0" encoding="" plot_x_axis="" unlock_view_pk="_rowid_" freeze_columns="1"><sort><column index="0" mode="1"/></sort><column_widths><column index="0" value="80"/></column_widths><filter_values><column index="0" value="&gt;3"/></filter_values><conditional_formats><column index="0"><format condition="=4" background="#ffff00" foreground="#000000" font="Sans Serif,10,-1,5,700,1,0,0,0,0,0,0,0,0,0,1" align="132"/></column></conditional_formats><row_id_formats/><display_formats><column index="0" value="printf('%x', &quot;a&quot;)"/></display_formats><hidden_columns/><plot_y_axes/><global_filter/></table></browse_table_settings></tab_browse><tab_sql><sql name="SQL 1">SELECT * FROM t;</sql><current_tab id="0"/></tab_sql></sqlb_project>"##;
        let p = Project::from_xml(xml, Path::new("/home/u/p.sqbpro")).unwrap();
        assert_eq!(p.db_path, PathBuf::from("/home/u/test.db"));
        assert_eq!(p.main_tab, 3, "the third open tab is Execute SQL");
        let t = &p.tables[0];
        assert_eq!((t.frozen, t.sort.clone(), t.filters.clone()), (1, vec![(0, SortOrder::Descending)], vec![(0, ">3".to_owned())]));
        let f = &t.formats[0].1;
        assert_eq!(f.display, Some(DisplayFormat::Custom("printf('%x', \"a\")".into())));
        let s = &f.conditions[0].style;
        assert!(s.bold && s.italic && !s.underline);
        assert_eq!((s.bg, s.align), (Some(Color32::from_rgb(255, 255, 0)), Some(HAlign::Center)));
        assert_eq!(p.sql_tabs[0].text, "SELECT * FROM t;");
        assert!(Project::from_xml("<other/>", Path::new("x")).is_err());
        assert_eq!(p.browse_table.as_deref(), Some("t"), "serialised table");
        assert_eq!(p.pragmas.len(), 5);
        assert!(p.pragmas.contains(&("wal_autocheckpoint".to_owned(), 1000)));
        assert_eq!(p.browsers, ["t"]);
        assert_eq!(deserialise_table("3,5:auxitems"), "aux.items");
        assert_eq!(deserialise_table("4,3:mainé"), "4,3:mainé", "lengths in bytes must fit");
        assert_eq!(deserialise_table("plain"), "plain");
        assert_eq!(serialise_table("aux.items"), "3,5:auxitems");
        assert_eq!(serialise_table("t"), "4,1:maint");
    }

    /// Alignments are written as flags and read back, also with the
    /// vertical-centre flag (128) that some files add.
    #[test]
    fn alignment_flags() {
        for a in [None, Some(HAlign::Left), Some(HAlign::Right), Some(HAlign::Center), Some(HAlign::Justify)] {
            assert_eq!(parse_align(&align_number(a).to_string()), a);
        }
        assert_eq!(parse_align("136"), Some(HAlign::Justify));
    }
}
