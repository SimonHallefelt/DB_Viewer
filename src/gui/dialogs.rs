//! Dialogs: Edit Table Definition, Create Index, Import CSV, Export,
//! Preferences and About.

use crate::i18n::{tr, tr_noop, Language};
use crate::trf;
use super::{theme, App};
use crate::config::{Settings, ThemeChoice};
use crate::db::{DataQuery, Database, DbError, ObjectKind, Schema, SchemaObject};
use crate::import_export::{self, CsvOptions, CsvSource, DumpContent, SqlDumpOptions};
use crate::sql::quote_ident;
use crate::table_def::{
    conflict_algorithm, parse_create_table, parse_table_constraint, ConstraintKind, ParsedColumn, ParsedTable, TableConstraintKind,
    TableConstraintParts, CONFLICT_ALGORITHMS,
};
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use std::path::{Path, PathBuf};

pub enum Dialog {
    EditTable(TableEditor),
    CreateIndex(IndexEditor),
    ImportCsv(ImportCsv),
    Export(Export),
    Preferences(Box<PreferencesDialog>),
    SaveView(SaveView),
    InsertValues(InsertValues),
    AttachDatabase(AttachDatabase),
    DisplayFormat(DisplayFormatDialog),
    ConditionalFormats(ConditionalFormatsDialog),
    About,
}

const ERROR_COLOR: Color32 = Color32::from_rgb(0xd0, 0x30, 0x30);
const WARNING_COLOR: Color32 = Color32::from_rgb(0xc0, 0x80, 0x10);
const COMMON_TYPES: &[&str] = &["INTEGER", "TEXT", "BLOB", "REAL", "NUMERIC"];

/// Draw the active dialog (if any).
pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut dialog) = app.dialog.take() else { return };
    let keep = egui::Modal::new(egui::Id::unique("dialog_modal"))
        .show(ctx, |ui| {
            let max = ctx.content_rect().size() * 0.9;
            ui.set_max_size(max);
            egui::ScrollArea::vertical().max_height(max.y).show(ui, |ui| match &mut dialog {
                Dialog::EditTable(d) => {
                    d.default_type.clone_from(&app.settings.default_field_type);
                    d.show(app, ui)
                }
                Dialog::CreateIndex(d) => d.show(app, ui),
                Dialog::ImportCsv(d) => d.show(app, ui),
                Dialog::Export(d) => d.show(app, ui),
                Dialog::Preferences(d) => preferences(app, ui, d),
                Dialog::SaveView(d) => d.show(app, ui),
                Dialog::InsertValues(d) => d.show(app, ui),
                Dialog::AttachDatabase(d) => d.show(app, ui),
                Dialog::DisplayFormat(d) => d.show(app, ui),
                Dialog::ConditionalFormats(d) => d.show(app, ui),
                Dialog::About => about(ui),
            })
            .inner
        })
        .inner;
    // A dialog may have opened another one (e.g. New Database).
    if keep && app.dialog.is_none() {
        app.dialog = Some(dialog);
    }
}

fn ok_cancel(ui: &mut egui::Ui, ok_label: &str, ok_enabled: bool) -> (bool, bool) {
    ui.add_space(6.0);
    ui.separator();
    let mut ok = false;
    let mut cancel = false;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            cancel = ui.button(tr("Cancel")).clicked();
            ok = ui.add_enabled(ok_enabled, egui::Button::new(ok_label)).clicked();
        });
    });
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        cancel = true;
    }
    (ok, cancel)
}

/// An editable drop-down for a field type: shows the whole type, offers the
/// common SQLite types and accepts any other type typed in, like an editable
/// combo box.
fn type_combo(ui: &mut egui::Ui, row: usize, ty: &mut String) {
    egui::ComboBox::from_id_salt(("field_type", row))
        .width(ui.available_width())
        .selected_text(ty.as_str())
        .truncate()
        // Clicks inside the list must not close it, or the custom-type box could not be used.
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            for t in COMMON_TYPES {
                if ui.selectable_label(ty.eq_ignore_ascii_case(t), *t).clicked() {
                    (*t).clone_into(ty);
                    ui.close();
                }
            }
            ui.separator();
            ui.label(RichText::new(tr("Other type:")).weak());
            let resp = ui.add(egui::TextEdit::singleline(ty).desired_width(160.0).hint_text(tr("e.g. VARCHAR(255)")));
            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                ui.close();
            }
        });
}

/// Drop-down for an `ON CONFLICT` algorithm (empty: none).
fn conflict_combo(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, value: &mut String) {
    egui::ComboBox::from_id_salt(id).width(90.0).selected_text(value.as_str()).show_ui(ui, |ui| {
        for algorithm in CONFLICT_ALGORITHMS {
            let label = if algorithm.is_empty() { tr("(none)") } else { algorithm };
            ui.selectable_value(value, (*algorithm).to_owned(), label);
        }
    });
}

/// A comma-separated column list with a menu to tick the columns.
fn column_list_edit(ui: &mut egui::Ui, list: &mut String, columns: &[String]) {
    ui.horizontal(|ui| {
        ui.add_sized([130.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(list));
        ui.add_enabled_ui(!columns.is_empty(), |ui| {
            ui.menu_button("⏷", |ui| choose_columns(ui, list, columns)).response.on_hover_text(tr("Choose the columns"));
        });
    });
}

/// The column chooser of a constraint (Available and Selected
/// lists): a click on an available column adds it; selected columns can
/// be moved and removed. Entries that are not plain columns (with DESC,
/// COLLATE or expressions) are kept as written.
fn choose_columns(ui: &mut egui::Ui, list: &mut String, columns: &[String]) {
    let mut items = split_list(list);
    let mut changed = false;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.strong(tr("Available"));
            egui::ScrollArea::vertical().id_salt("available_columns").max_height(220.0).show(ui, |ui| {
                let available: Vec<&String> = columns.iter().filter(|c| !items.iter().any(|i| item_is_column(i, c))).collect();
                for c in available {
                    if ui.button(format!("{c}  ➡")).on_hover_text(tr("Add this column")).clicked() {
                        items.push(quote_ident(c));
                        changed = true;
                    }
                }
            });
        });
        ui.separator();
        ui.vertical(|ui| {
            ui.strong(tr("Selected"));
            let count = items.len();
            let mut action = None;
            egui::ScrollArea::vertical().id_salt("selected_columns").max_height(220.0).show(ui, |ui| {
                for (i, item) in items.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button("⬅").on_hover_text(tr("Remove this column")).clicked() {
                            action = Some((i, None));
                        }
                        if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).on_hover_text(tr("Move up")).clicked() {
                            action = Some((i, Some(i - 1)));
                        }
                        if ui.add_enabled(i + 1 < count, egui::Button::new("⏷").small()).on_hover_text(tr("Move down")).clicked() {
                            action = Some((i, Some(i + 1)));
                        }
                        ui.label(item);
                    });
                }
            });
            match action {
                Some((i, None)) => {
                    items.remove(i);
                    changed = true;
                }
                Some((i, Some(j))) => {
                    items.swap(i, j);
                    changed = true;
                }
                None => {}
            }
        });
    });
    if changed {
        *list = items.join(", ");
    }
}

/// The entries of a comma-separated list; commas inside parentheses or
/// quotes do not split.
fn split_list(list: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut depth = 0i32;
    let mut start = 0;
    for t in crate::sql::tokenize(list) {
        match t.kind {
            crate::sql::TokenKind::LParen => depth += 1,
            crate::sql::TokenKind::RParen => depth -= 1,
            _ if depth == 0 && &list[t.range.clone()] == "," => {
                items.push(list[start..t.range.start].trim().to_owned());
                start = t.range.end;
            }
            _ => {}
        }
    }
    items.push(list[start..].trim().to_owned());
    items.retain(|i| !i.is_empty());
    items
}

/// The SQL of a constraint, shortened to one line.
fn sql_cell(ui: &mut egui::Ui, sql: &str) {
    let size = egui::vec2(200.0, ui.spacing().interact_size.y);
    ui.add_sized(size, egui::Label::new(RichText::new(sql).monospace().weak()).truncate()).on_hover_text(sql);
}

/// Identifier-like text: letters, digits and underscores.
fn is_simple_word(s: &str) -> bool {
    s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Column types may contain words, numbers and a parenthesised size.
fn is_valid_type(s: &str) -> bool {
    s.chars().all(|c| c.is_alphanumeric() || " _(),.+-".contains(c))
}

/// Whether the SQL text `text` names the column `column`.
fn uses_column(text: &str, column: &str) -> bool {
    crate::sql::tokenize(text).into_iter().any(|t| {
        matches!(t.kind, crate::sql::TokenKind::Ident | crate::sql::TokenKind::QuotedIdent | crate::sql::TokenKind::Keyword)
            && crate::table_def::unquote(&text[t.range]).eq_ignore_ascii_case(column)
    })
}

/// Default values that are used verbatim; everything else is quoted.
fn format_default(value: &str) -> String {
    let v = value.trim();
    let upper = v.to_ascii_uppercase();
    let is_number = v.parse::<f64>().is_ok();
    let is_keyword = matches!(upper.as_str(), "NULL" | "TRUE" | "FALSE" | "CURRENT_TIME" | "CURRENT_DATE" | "CURRENT_TIMESTAMP");
    let is_quoted = (v.starts_with('\'') && v.ends_with('\'') && v.len() >= 2) || (v.starts_with('(') && v.ends_with(')'));
    // A BLOB literal such as X'' or x'0A0B'.
    let is_blob = v.len() >= 3 && v[..2].eq_ignore_ascii_case("x'") && v.ends_with('\'') && v[2..v.len() - 1].chars().all(|c| c.is_ascii_hexdigit());
    let is_quoted = is_quoted || is_blob;
    if is_number || is_keyword || is_quoted { v.to_owned() } else { crate::sql::quote_literal(v) }
}

// ---------------------------------------------------------------------------
// Edit Table Definition
// ---------------------------------------------------------------------------

/// The default value that ticking NN gives a field without one, so that
/// rows inserted without a value for it are still valid: the current date
/// or time for date and time types, 0 for numbers, an empty BLOB for
/// BLOB columns and columns without a type, and an empty text otherwise.
fn not_null_default(ty: &str) -> &'static str {
    let t = ty.trim().to_ascii_uppercase();
    if t.contains("DATETIME") || t.contains("TIMESTAMP") {
        "CURRENT_TIMESTAMP"
    } else if t.contains("DATE") {
        "CURRENT_DATE"
    } else if t.contains("TIME") {
        "CURRENT_TIME"
    } else if crate::db::has_text_affinity(&t) {
        "''"
    } else if t.is_empty() || t.contains("BLOB") {
        "X''"
    } else {
        "0"
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct FieldDef {
    name: String,
    ty: String,
    not_null: bool,
    pk: bool,
    ai: bool,
    unique: bool,
    default: String,
    check: String,
    collate: String,
    /// Foreign key: the text after `REFERENCES`, e.g. `customers(id)`.
    fk: String,
    /// Generated column: its definition is kept as written and cannot be
    /// edited here.
    generated: bool,
    /// Column name in the existing table (Modify Table).
    original: Option<String>,
    /// The values the field was loaded with (Modify Table), to detect
    /// changes and keep unchanged constraints exactly as written.
    loaded: Option<Box<FieldDef>>,
}

impl FieldDef {
    /// The editable properties differ from those it was loaded with.
    fn properties_changed(&self) -> bool {
        let Some(l) = &self.loaded else { return false };
        (self.ty.trim(), self.not_null, self.pk, self.ai, self.unique, self.default.trim(), self.check.trim(), self.collate.trim(), self.fk.trim())
            != (l.ty.trim(), l.not_null, l.pk, l.ai, l.unique, l.default.trim(), l.check.trim(), l.collate.trim(), l.fk.trim())
    }

    fn from_parsed(col: &ParsedColumn, table_pk: &[(String, bool)]) -> Self {
        let pk_constraint = col.find(|k| matches!(k, ConstraintKind::PrimaryKey { .. }));
        let in_table_pk = table_pk.iter().find(|(n, _)| n.eq_ignore_ascii_case(&col.name));
        let text = |f: fn(&ConstraintKind) -> Option<&String>| col.constraints.iter().find_map(|c| f(&c.kind)).cloned().unwrap_or_default();
        let mut f = FieldDef {
            name: col.name.clone(),
            ty: col.ty.clone(),
            not_null: col.find(|k| *k == ConstraintKind::NotNull).is_some(),
            pk: pk_constraint.is_some() || in_table_pk.is_some(),
            ai: matches!(pk_constraint.map(|c| &c.kind), Some(ConstraintKind::PrimaryKey { autoincrement: true })) || in_table_pk.is_some_and(|(_, ai)| *ai),
            unique: col.find(|k| *k == ConstraintKind::Unique).is_some(),
            default: text(|k| if let ConstraintKind::Default(v) = k { Some(v) } else { None }),
            check: text(|k| if let ConstraintKind::Check(v) = k { Some(v) } else { None }),
            collate: text(|k| if let ConstraintKind::Collate(v) = k { Some(v) } else { None }),
            fk: text(|k| if let ConstraintKind::References(v) = k { Some(v) } else { None }),
            generated: col.is_generated(),
            original: Some(col.name.clone()),
            loaded: None,
        };
        f.loaded = Some(Box::new(f.clone()));
        f
    }
}

/// The tabs of the Edit Table dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableEditorTab {
    Fields,
    IndexConstraints,
    ForeignKeys,
    CheckConstraints,
}

/// A table constraint in the Edit Table dialog.
#[derive(Debug, Clone, PartialEq)]
struct ConstraintRow {
    /// `None`: a constraint the dialog cannot show in parts; it is edited as
    /// SQL text in `other`.
    kind: Option<TableConstraintKind>,
    parts: TableConstraintParts,
    other: String,
    /// Modify Table: the index in [`ParsedTable::constraints`] and the
    /// values the row was loaded with. Unchanged rows are written back
    /// exactly as they were.
    original: Option<(usize, TableConstraintParts, String)>,
}

impl ConstraintRow {
    fn new(kind: TableConstraintKind) -> Self {
        ConstraintRow { kind: Some(kind), parts: TableConstraintParts::default(), other: String::new(), original: None }
    }

    fn from_text(index: usize, text: &str) -> Self {
        let (kind, parts, other) = match parse_table_constraint(text) {
            Some((kind, parts)) => (Some(kind), parts, String::new()),
            None => (None, TableConstraintParts::default(), text.to_owned()),
        };
        ConstraintRow { kind, original: Some((index, parts.clone(), other.clone())), parts, other }
    }

    /// The index in the original table definition, if the row is unchanged.
    fn unchanged_index(&self) -> Option<usize> {
        self.original.as_ref().filter(|(_, p, o)| *p == self.parts && *o == self.other).map(|(i, _, _)| *i)
    }

    /// The constraint as SQL, built from its parts.
    fn sql(&self) -> String {
        let p = &self.parts;
        let Some(kind) = self.kind else { return self.other.trim().to_owned() };
        let mut out = if p.name.trim().is_empty() { String::new() } else { format!("CONSTRAINT {} ", quote_ident(p.name.trim())) };
        let conflict = if p.on_conflict.is_empty() { String::new() } else { format!(" ON CONFLICT {}", p.on_conflict) };
        match kind {
            TableConstraintKind::PrimaryKey => out.push_str(&format!("PRIMARY KEY({}){conflict}", p.columns.trim())),
            TableConstraintKind::Unique => out.push_str(&format!("UNIQUE({}){conflict}", p.columns.trim())),
            TableConstraintKind::Check => out.push_str(&format!("CHECK({})", p.check.trim())),
            TableConstraintKind::ForeignKey => {
                out.push_str(&format!("FOREIGN KEY({}) REFERENCES {}", p.columns.trim(), quote_ident(p.ref_table.trim())));
                if !p.ref_columns.trim().is_empty() {
                    out.push_str(&format!("({})", p.ref_columns.trim()));
                }
                if !p.clause.trim().is_empty() {
                    out.push(' ');
                    out.push_str(p.clause.trim());
                }
            }
        }
        out
    }

    /// What is wrong with the row, if anything.
    fn problem(&self) -> Option<&'static str> {
        let p = &self.parts;
        let texts = [&p.name, &p.columns, &p.ref_table, &p.ref_columns, &p.clause, &p.check, &self.other];
        if texts.iter().any(|t| t.contains(';')) {
            return Some(tr("must not contain ';'"));
        }
        match self.kind {
            None if self.other.trim().is_empty() => Some(tr("is empty")),
            Some(TableConstraintKind::PrimaryKey | TableConstraintKind::Unique | TableConstraintKind::ForeignKey) if p.columns.trim().is_empty() => {
                Some(tr("has no columns"))
            }
            Some(TableConstraintKind::ForeignKey) if p.ref_table.trim().is_empty() => Some(tr("has no referenced table")),
            Some(TableConstraintKind::Check) if p.check.trim().is_empty() => Some(tr("has no condition")),
            _ => None,
        }
    }
}

/// An entry of a comma-separated column list such as `a, "b c" DESC`
/// names `column`.
fn item_is_column(item: &str, column: &str) -> bool {
    let first = crate::sql::tokenize(item).into_iter().find(|t| t.kind != crate::sql::TokenKind::Whitespace);
    first.is_some_and(|t| crate::table_def::unquote(&item[t.range]).eq_ignore_ascii_case(column))
}

/// Whether a comma-separated column list contains `column`.
#[cfg(test)]
fn list_has_column(list: &str, column: &str) -> bool {
    split_list(list).iter().any(|item| item_is_column(item, column))
}

/// Add `column` to a comma-separated column list, or remove it.
#[cfg(test)]
fn toggle_column(list: &str, column: &str) -> String {
    let mut items = split_list(list);
    if items.iter().any(|i| item_is_column(i, column)) {
        items.retain(|i| !item_is_column(i, column));
    } else {
        items.push(quote_ident(column));
    }
    items.join(", ")
}

pub struct TableEditor {
    /// The database the table is in (`main`, `temp` or an attached one).
    schema: String,
    /// Modify Table: the database the table is in now; choosing another
    /// `schema` moves the table there.
    original_schema: String,
    original_name: Option<String>,
    name: String,
    fields: Vec<FieldDef>,
    without_rowid: bool,
    strict: bool,
    selected: Option<usize>,
    removed: Vec<String>,
    error: Option<String>,
    /// Table constraints (e.g. `UNIQUE (a, b)`, `FOREIGN KEY …`, `CHECK (…)`).
    constraints: Vec<ConstraintRow>,
    /// Conflict algorithm of the primary key (Advanced > On Conflict), and
    /// the one it was loaded with.
    pk_conflict: String,
    loaded_pk_conflict: String,
    tab: TableEditorTab,
    /// The parsed CREATE TABLE statement of the table being modified.
    /// `None` if it could not be parsed: then only ALTER TABLE changes
    /// (rename, add, drop) are possible.
    parsed: Option<ParsedTable>,
    /// Type of new fields (Preferences > Database > Default field type).
    pub(super) default_type: String,
}

impl TableEditor {
    pub fn new_table() -> Self {
        TableEditor {
            schema: "main".into(),
            original_schema: "main".into(),
            original_name: None,
            name: String::new(),
            fields: Vec::new(),
            without_rowid: false,
            strict: false,
            selected: None,
            removed: Vec::new(),
            error: None,
            constraints: Vec::new(),
            pk_conflict: String::new(),
            loaded_pk_conflict: String::new(),
            tab: TableEditorTab::Fields,
            parsed: None,
            default_type: String::new(),
        }
    }

    pub fn modify(table: &SchemaObject) -> Self {
        let parsed = table.sql.as_deref().and_then(parse_create_table);
        let fields = match &parsed {
            Some(p) => p.columns.iter().map(|c| FieldDef::from_parsed(c, &p.primary_key)).collect(),
            None => {
                // Fall back to what PRAGMA table_info reports.
                let sql_upper = table.sql.as_deref().unwrap_or("").to_ascii_uppercase();
                let pk_count = table.columns.iter().filter(|c| c.pk > 0).count();
                table
                    .columns
                    .iter()
                    .filter(|c| c.hidden == 0)
                    .map(|c| {
                        let mut f = FieldDef {
                            name: c.name.clone(),
                            ty: c.decl_type.clone(),
                            not_null: c.not_null,
                            pk: c.pk > 0,
                            ai: c.pk > 0 && pk_count == 1 && sql_upper.contains("AUTOINCREMENT"),
                            default: c.default.clone().unwrap_or_default(),
                            original: Some(c.name.clone()),
                            ..Default::default()
                        };
                        f.loaded = Some(Box::new(f.clone()));
                        f
                    })
                    .collect()
            }
        };
        // The conflict algorithm of the primary key, which is written as a
        // table constraint or as a column constraint.
        let pk_conflict = parsed
            .as_ref()
            .map(|p| {
                let column_pk = p.columns.iter().find_map(|c| c.find(|k| matches!(k, ConstraintKind::PrimaryKey { .. })));
                match column_pk {
                    Some(c) => conflict_algorithm(&c.raw),
                    None => p.primary_key_conflict.clone(),
                }
            })
            .unwrap_or_default();
        TableEditor {
            schema: table.schema.clone(),
            original_schema: table.schema.clone(),
            original_name: Some(table.name.clone()),
            name: table.name.clone(),
            fields,
            without_rowid: table.without_rowid,
            strict: parsed.as_ref().is_some_and(|p| p.strict),
            selected: None,
            removed: Vec::new(),
            error: None,
            constraints: parsed
                .as_ref()
                .map(|p| p.constraints.iter().enumerate().map(|(i, c)| ConstraintRow::from_text(i, c)).collect())
                .unwrap_or_default(),
            loaded_pk_conflict: pk_conflict.clone(),
            pk_conflict,
            tab: TableEditorTab::Fields,
            parsed,
            default_type: String::new(),
        }
    }

    /// The table name for SQL: qualified with the schema unless it is
    /// `main` (plain names for the main database).
    fn target(&self, name: &str) -> String {
        Self::target_in(&self.schema, name)
    }

    fn target_in(schema: &str, name: &str) -> String {
        if schema == "main" { quote_ident(name) } else { crate::db::qualified(schema, name) }
    }

    /// Modify Table moves the table to another database.
    fn moves(&self) -> bool {
        self.is_modify() && self.schema != self.original_schema
    }

    fn is_modify(&self) -> bool {
        self.original_name.is_some()
    }

    /// A field was removed: take it out of the column lists of primary key,
    /// unique and foreign key constraints, and remove constraints that have
    /// no columns left. Check constraints that use it
    /// are reported by `validate`.
    fn remove_from_constraints(&mut self, column: &str) {
        let is_column = |item: &str| {
            crate::sql::tokenize(item)
                .into_iter()
                .find(|t| !matches!(t.kind, crate::sql::TokenKind::Whitespace | crate::sql::TokenKind::Comment))
                .is_some_and(|t| crate::table_def::unquote(&item[t.range]).eq_ignore_ascii_case(column))
        };
        self.constraints.retain_mut(|row| {
            let Some(kind) = row.kind.filter(|k| *k != TableConstraintKind::Check) else { return true };
            let items = split_list(&row.parts.columns);
            let Some(pos) = items.iter().position(|i| is_column(i)) else { return true };
            let mut items = items;
            items.remove(pos);
            if kind == TableConstraintKind::ForeignKey {
                let mut refs = split_list(&row.parts.ref_columns);
                if refs.len() > pos {
                    refs.remove(pos);
                    row.parts.ref_columns = refs.join(", ");
                }
            }
            row.parts.columns = items.join(", ");
            !items.is_empty()
        });
    }

    /// Append a new field with a default name and type and select it.
    pub(super) fn add_field(&mut self) {
        let n = self.fields.len() + 1;
        let ty = if self.default_type.is_empty() { "INTEGER" } else { self.default_type.as_str() };
        self.fields.push(FieldDef { name: format!("Field{n}"), ty: ty.into(), ..Default::default() });
        self.selected = Some(self.fields.len() - 1);
    }

    /// Modify Table: the changes need a rebuild of the table, because
    /// ALTER TABLE cannot make them (types, constraints, order, options,
    /// removed columns).
    fn needs_rebuild(&self) -> bool {
        if self.moves() {
            return true;
        }
        let Some(parsed) = &self.parsed else {
            return self.fields.iter().any(|f| f.properties_changed() || (f.original.is_none() && (f.pk || f.unique)));
        };
        if !self.is_modify() {
            return false;
        }
        if self.without_rowid != parsed.without_rowid
            || self.strict != parsed.strict
            || !self.removed.is_empty()
            || self.constraints_changed(parsed)
            || self.pk_conflict != self.loaded_pk_conflict
        {
            return true;
        }
        let order: Vec<&str> = self.fields.iter().filter_map(|f| f.original.as_deref()).collect();
        let original: Vec<&str> = parsed.columns.iter().map(|c| c.name.as_str()).collect();
        if order != original {
            return true;
        }
        self.fields.iter().any(|f| {
            f.properties_changed()
                // ALTER TABLE ADD COLUMN cannot add these.
                || (f.original.is_none() && (f.pk || f.ai || f.unique || (f.not_null && f.default.trim().is_empty())))
        })
    }

    /// Modify Table: the change rebuilds a table that other tables
    /// reference while Foreign Keys are enabled, so it has to be made with
    /// Foreign Keys switched off (see `Database::with_foreign_keys_off`).
    fn needs_foreign_keys_off(&self, db: &Database) -> bool {
        self.referencing_tables(db).is_some_and(|t| !t.is_empty())
    }

    fn referencing_tables(&self, db: &Database) -> Option<Vec<String>> {
        let original = self.original_name.as_deref()?;
        if !self.needs_rebuild() {
            return None;
        }
        db.referencing_tables_if_enforced(&self.original_schema, original).ok()
    }

    /// The table constraints differ from those of the table in the database
    /// (a row was added, removed, moved or edited).
    fn constraints_changed(&self, parsed: &ParsedTable) -> bool {
        let rows: Vec<Option<usize>> = self.constraints.iter().map(ConstraintRow::unchanged_index).collect();
        let original: Vec<Option<usize>> = (0..parsed.constraints.len()).map(Some).collect();
        rows != original
    }

    /// The table constraints as SQL. Unchanged ones are taken as written
    /// from `base`, the table as it is in the database (after renames).
    fn constraint_sql(&self, base: Option<&ParsedTable>) -> Vec<String> {
        self.constraints
            .iter()
            .map(|row| match (row.unchanged_index(), base) {
                (Some(i), Some(base)) if i < base.constraints.len() => base.constraints[i].clone(),
                _ => row.sql(),
            })
            .collect()
    }

    fn validate(&self) -> Result<(), String> {
        for (tab, kinds) in [
            (tr_noop("Index Constraints"), &[Some(TableConstraintKind::PrimaryKey), Some(TableConstraintKind::Unique)][..]),
            (tr_noop("Foreign Keys"), &[Some(TableConstraintKind::ForeignKey)][..]),
            (tr_noop("Check Constraints"), &[Some(TableConstraintKind::Check), None][..]),
        ] {
            let rows = self.constraints.iter().filter(|r| kinds.contains(&r.kind));
            if let Some((n, problem)) = rows.enumerate().find_map(|(n, r)| r.problem().map(|p| (n + 1, p))) {
                return Err(trf!("{tab}: constraint {n} {problem}.", tab = tr(tab), n, problem));
            }
        }
        if !CONFLICT_ALGORITHMS.contains(&self.pk_conflict.as_str()) {
            return Err(tr("Unknown conflict algorithm.").into());
        }
        if self.name.trim().is_empty() {
            return Err(tr("Please enter a name for the table.").into());
        }
        if self.name.to_ascii_lowercase().starts_with("sqlite_") {
            return Err(tr("Table names starting with 'sqlite_' are reserved for internal use.").into());
        }
        if self.fields.is_empty() {
            return Err(tr("The table needs at least one field.").into());
        }
        for (i, f) in self.fields.iter().enumerate() {
            if f.name.trim().is_empty() {
                return Err(trf!("Field {n} has no name.", n = i + 1));
            }
            if self.fields[..i].iter().any(|o| o.name.as_str().eq_ignore_ascii_case(f.name.as_str())) {
                return Err(trf!("There is more than one field named '{name}'.", name = f.name));
            }
            if !is_valid_type(&f.ty) {
                return Err(trf!("The type of field '{name}' contains invalid characters.", name = f.name));
            }
            if !is_simple_word(&f.collate) {
                return Err(trf!("The collation of field '{name}' is not a valid name.", name = f.name));
            }
            // NOT NULL fields need a default value, so that rows inserted
            // without a value for them do not fail. Fields that already were
            // NOT NULL without one are left as they are.
            let newly_not_null = f.loaded.as_ref().is_none_or(|l| !l.not_null);
            if f.not_null && f.default.trim().is_empty() && !f.pk && !f.generated && newly_not_null {
                return Err(trf!("The field '{name}' is NOT NULL, so it needs a default value: rows added without a value for it would be refused. Enter a default value, e.g. {example}.", name = f.name, example = not_null_default(&f.ty)));
            }
            if [&f.check, &f.default, &f.fk].iter().any(|t| t.contains(';')) {
                return Err(trf!("Default value, check constraint and foreign key of field '{name}' must not contain ';'.", name = f.name));
            }
        }
        // A removed column must not be used by what is left (CHECK
        // constraints, defaults): SQLite would refuse the table.
        for removed in &self.removed {
            let texts = self.constraints.iter().map(ConstraintRow::sql).chain(self.fields.iter().flat_map(|f| [f.check.clone(), f.default.clone()]));
            if let Some(text) = texts.into_iter().find(|t| uses_column(t, removed)) {
                return Err(trf!("The field '{name}' cannot be removed while it is used by: {sql}\nChange or remove that constraint first.", name = removed, sql = text));
            }
        }
        let pks: Vec<&FieldDef> = self.fields.iter().filter(|f| f.pk).collect();
        let pk_constraints = self.constraints.iter().filter(|r| r.kind == Some(TableConstraintKind::PrimaryKey)).count();
        if pk_constraints > 1 || (pk_constraints == 1 && !pks.is_empty()) {
            return Err(tr("A table can have only one primary key: use either the PK column of the fields or one primary key constraint.").into());
        }
        if !self.pk_conflict.is_empty() && pks.is_empty() {
            return Err(tr("On Conflict needs a primary key field.").into());
        }
        if self.fields.iter().any(|f| f.ai) {
            if pks.len() != 1 || !pks[0].ai || !pks[0].ty.trim().eq_ignore_ascii_case("INTEGER") {
                return Err(tr("AUTOINCREMENT is only allowed for a single INTEGER primary key field.").into());
            }
            if self.without_rowid {
                return Err(tr("AUTOINCREMENT cannot be used in WITHOUT ROWID tables.").into());
            }
        }
        if self.without_rowid && pks.is_empty() && pk_constraints == 0 {
            return Err(tr("WITHOUT ROWID tables need a primary key.").into());
        }
        if self.is_modify() && self.parsed.is_none() && self.needs_rebuild() {
            return Err(tr("The definition of this table could not be read, so only renaming the table and renaming, adding and removing fields are possible.").into());
        }
        Ok(())
    }

    /// Column definition. `base` is the column as it is in the database (after
    /// renames): constraints whose value the user did not change are taken
    /// from it as written.
    fn column_def(f: &FieldDef, base: Option<&ParsedColumn>) -> String {
        let mut def = quote_ident(f.name.as_str());
        if !f.ty.trim().is_empty() {
            def.push(' ');
            def.push_str(f.ty.trim());
        }
        let loaded = f.loaded.as_deref();
        let unchanged = |get: fn(&FieldDef) -> String| loaded.is_some_and(|l| get(l).trim() == get(f).trim());
        let mut kept = std::collections::HashSet::new();
        // Constraints as written, if unchanged.
        if let Some(base) = base {
            for c in &base.constraints {
                let keep = match &c.kind {
                    ConstraintKind::NotNull => f.not_null && unchanged(|x| x.not_null.to_string()),
                    // The primary key is written as a table constraint.
                    ConstraintKind::PrimaryKey { .. } => false,
                    ConstraintKind::Unique => f.unique && unchanged(|x| x.unique.to_string()),
                    ConstraintKind::Check(_) => unchanged(|x| x.check.clone()),
                    ConstraintKind::Default(_) => unchanged(|x| x.default.clone()),
                    ConstraintKind::Collate(_) => unchanged(|x| x.collate.clone()),
                    ConstraintKind::References(_) => unchanged(|x| x.fk.clone()),
                    ConstraintKind::Generated | ConstraintKind::Other => true,
                };
                if keep {
                    def.push(' ');
                    def.push_str(&c.raw);
                    kept.insert(std::mem::discriminant(&c.kind));
                }
            }
        }
        let has = |k: ConstraintKind| kept.contains(&std::mem::discriminant(&k));
        if f.not_null && !has(ConstraintKind::NotNull) {
            def.push_str(" NOT NULL");
        }
        if !f.default.trim().is_empty() && !has(ConstraintKind::Default(String::new())) {
            def.push_str(" DEFAULT ");
            def.push_str(&format_default(&f.default));
        }
        if f.unique && !has(ConstraintKind::Unique) {
            def.push_str(" UNIQUE");
        }
        if !f.check.trim().is_empty() && !has(ConstraintKind::Check(String::new())) {
            def.push_str(&format!(" CHECK({})", f.check.trim()));
        }
        if !f.collate.trim().is_empty() && !has(ConstraintKind::Collate(String::new())) {
            def.push_str(&format!(" COLLATE {}", f.collate.trim()));
        }
        if !f.fk.trim().is_empty() && !has(ConstraintKind::References(String::new())) {
            def.push_str(&format!(" REFERENCES {}", f.fk.trim()));
        }
        def
    }

    /// The part of CREATE TABLE after the table name: the column list,
    /// primary key and table constraints, and the table options. `base` is
    /// the table as it is in the database (Modify Table).
    fn table_body(&self, base: Option<&ParsedTable>) -> String {
        let base_col = |f: &FieldDef| base.and_then(|b| b.columns.iter().find(|c| f.original.is_some() && c.name.eq_ignore_ascii_case(f.name.as_str())));
        let mut lines: Vec<String> = self.fields.iter().map(|f| format!("\t{}", Self::column_def(f, base_col(f)))).collect();
        let pks: Vec<&FieldDef> = self.fields.iter().filter(|f| f.pk).collect();
        if !pks.is_empty() {
            let cols: Vec<String> = pks
                .iter()
                .map(|f| if f.ai { format!("{} AUTOINCREMENT", quote_ident(f.name.as_str())) } else { quote_ident(f.name.as_str()) })
                .collect();
            let conflict = if self.pk_conflict.is_empty() { String::new() } else { format!(" ON CONFLICT {}", self.pk_conflict) };
            lines.push(format!("\tPRIMARY KEY({}){conflict}", cols.join(",")));
        }
        // Unchanged constraints are taken from the database as written
        // (renames have updated them there); edited ones are built from
        // their parts.
        lines.extend(self.constraint_sql(base).iter().map(|c| format!("\t{c}")));
        let mut options = Vec::new();
        if self.without_rowid {
            options.push("WITHOUT ROWID");
        }
        if self.strict {
            options.push("STRICT");
        }
        let options = if options.is_empty() { String::new() } else { format!(" {}", options.join(", ")) };
        format!("(\n{}\n){options}", lines.join(",\n"))
    }

    /// CREATE TABLE statement in the standard layout of the dialog.
    fn create_sql(&self) -> String {
        format!("CREATE TABLE {} {}", self.target(self.name.as_str()), self.table_body(None))
    }

    /// The CREATE TABLE statement of a table loaded with `modify`, in the
    /// standard layout of the dialog; constraints the dialog cannot edit (generated
    /// columns, …) are kept as written.
    fn normalized_sql(&self) -> String {
        format!("CREATE TABLE {} {}", self.target(self.name.as_str()), self.table_body(self.parsed.as_ref()))
    }

    /// Modify Table: renaming the table and its columns (done with ALTER
    /// TABLE, which also updates indices, triggers and views).
    fn rename_statements(&self) -> Vec<String> {
        let Some(original) = &self.original_name else { return Vec::new() };
        let mut out = Vec::new();
        let table = self.name.as_str();
        // Renames happen where the table is now, before a move.
        let here = |name: &str| Self::target_in(&self.original_schema, name);
        if table != original {
            if table.eq_ignore_ascii_case(original) {
                // SQLite refuses a new name that differs only in case
                // ("there is already another table"), so rename in two steps.
                let step = format!("dbv_temp_rename_{}", original.len());
                out.push(format!("ALTER TABLE {} RENAME TO {}", here(original), quote_ident(&step)));
                out.push(format!("ALTER TABLE {} RENAME TO {}", here(&step), quote_ident(table)));
            } else {
                out.push(format!("ALTER TABLE {} RENAME TO {}", here(original), quote_ident(table)));
            }
        }
        for f in &self.fields {
            if let Some(o) = f.original.as_ref().filter(|o| o.as_str() != f.name.as_str()) {
                out.push(format!("ALTER TABLE {} RENAME COLUMN {} TO {}", here(table), quote_ident(o), quote_ident(f.name.as_str())));
            }
        }
        out
    }

    /// ALTER TABLE statements for Modify Table when no rebuild is needed.
    fn alter_statements(&self) -> Vec<String> {
        let mut out = self.rename_statements();
        let table = self.name.as_str();
        for col in &self.removed {
            out.push(format!("ALTER TABLE {} DROP COLUMN {}", self.target(table), quote_ident(col)));
        }
        for f in self.fields.iter().filter(|f| f.original.is_none()) {
            out.push(format!("ALTER TABLE {} ADD COLUMN {}", self.target(table), Self::column_def(f, None)));
        }
        out
    }

    fn preview(&self) -> String {
        if !self.is_modify() {
            return format!("{};", self.create_sql());
        }
        if self.needs_rebuild() && self.parsed.is_some() {
            let mut out: Vec<String> = self.rename_statements().iter().map(|s| format!("{s};")).collect();
            out.push(format!(
                "{}\nCREATE TABLE {} {};",
                tr("-- The table is rebuilt: a new table is created, the data is copied and\n-- indices, triggers and views are recreated."),
                self.target(self.name.as_str()),
                self.table_body(self.parsed.as_ref())
            ));
            return out.join("\n");
        }
        let stmts = self.alter_statements();
        if stmts.is_empty() { tr("-- No changes").into() } else { stmts.iter().map(|s| format!("{s};")).collect::<Vec<_>>().join("\n") }
    }

    /// Apply the changes inside one atomic unit.
    fn apply_to(&self, db: &mut Database) -> Result<Vec<String>, String> {
        if !self.is_modify() {
            db.execute_change(&self.create_sql(), &[]).map_err(|e| e.to_string())?;
            return Ok(Vec::new());
        }
        let rebuild = self.needs_rebuild();
        // NOT NULL fields without a default need a value in every row:
        // say so instead of SQLite's error about the temporary table.
        if let Some(original) = &self.original_name {
            let table = Self::target_in(&self.original_schema, original);
            for f in self.fields.iter().filter(|f| f.not_null && f.default.trim().is_empty() && !f.generated) {
                let was_not_null = f.loaded.as_ref().is_some_and(|l| l.not_null);
                let sql = match &f.original {
                    _ if was_not_null => continue,
                    Some(o) => format!("SELECT count(*) FROM {table} WHERE {} IS NULL", quote_ident(o)),
                    None => format!("SELECT count(*) FROM {table}"),
                };
                let n: i64 = db.connection().query_row(&sql, [], |r| r.get(0)).map_err(|e| e.to_string())?;
                if n > 0 {
                    return Err(trf!(
                        "The field '{name}' is NOT NULL, but {n} row(s) have no value for it. Give it a default value, or fill in these rows first.",
                        name = f.name,
                        n
                    ));
                }
            }
        }
        db.atomic(|db| {
            if !rebuild {
                for stmt in self.alter_statements() {
                    db.execute_change(&stmt, &[])?;
                }
                return Ok(Vec::new());
            }
            for stmt in self.rename_statements() {
                db.execute_change(&stmt, &[])?;
            }
            // Re-read the definition: the renames have updated it.
            let table = self.name.as_str();
            let schema = db.schema()?;
            let sql = schema
                .all_objects()
                .find(|o| o.kind == ObjectKind::Table && o.schema == self.original_schema && o.name == table)
                .and_then(|t| t.sql.clone())
                .ok_or(tr("The table could not be found."))?;
            let base = parse_create_table(&sql).ok_or(tr("The table definition could not be read."))?;
            let copy: Vec<(String, String)> = self
                .fields
                .iter()
                .filter(|f| f.original.is_some() && !f.generated)
                .map(|f| (f.name.as_str().to_owned(), f.name.as_str().to_owned()))
                .collect();
            db.rebuild_table(&self.original_schema, table, &self.table_body(Some(&base)), &copy, &self.removed, &self.schema)
        })
        .map_err(|e| e.to_string())
    }

    fn apply(&self, app: &mut App) -> Result<(), String> {
        self.validate()?;
        let Some(db) = app.db.as_mut() else { return Err(tr("No database opened.").into()) };
        db.arm_undo(if self.is_modify() { tr("Modify Table") } else { tr("Create Table") });
        let dropped = if self.needs_foreign_keys_off(db) { db.with_foreign_keys_off(|db| self.apply_to(db).map_err(DbError::from)).map_err(|e| e.to_string())? } else { self.apply_to(db)? };
        app.reload_schema();
        app.browse.reload(app.db.as_ref(), &app.schema, app.settings.prefetch_size);
        app.status = if dropped.is_empty() {
            trf!("Table '{name}' saved.", name = self.name.as_str())
        } else {
            trf!("Table '{name}' saved. Indices on removed fields were deleted: {indices}", name = self.name.as_str(), indices = dropped.join(", "))
        };
        Ok(())
    }

    /// Tests: open tab `tab` (0 = Fields … 3 = Check Constraints) and add a
    /// constraint of every kind.
    #[cfg(test)]
    pub(super) fn add_test_constraints(&mut self, tab: usize) {
        self.tab = [TableEditorTab::Fields, TableEditorTab::IndexConstraints, TableEditorTab::ForeignKeys, TableEditorTab::CheckConstraints][tab];
        for kind in [TableConstraintKind::PrimaryKey, TableConstraintKind::Unique, TableConstraintKind::ForeignKey, TableConstraintKind::Check] {
            let mut row = ConstraintRow::new(kind);
            row.parts.columns = "\"Field1\", \"Field2\" DESC".into();
            row.parts.ref_table = "a table with a rather long name".into();
            row.parts.check = "Field1 > 0 AND Field2 < 100 AND Field3 IS NOT NULL AND length(Field4) < 20".into();
            self.constraints.push(row);
        }
        self.constraints.push(ConstraintRow::from_text(0, "SOMETHING ELSE"));
    }

    #[cfg(test)]
    pub(super) fn set_field_type_for_test(&mut self, field: usize, ty: &str) {
        self.fields[field].ty = ty.into();
    }

    /// Tests: a new table `name` with one field, in database `schema`.
    #[cfg(test)]
    pub(super) fn set_for_test(&mut self, schema: &str, name: &str) {
        self.schema = schema.into();
        self.name = name.into();
        self.add_field();
    }

    #[cfg(test)]
    pub(super) fn set_schema_for_test(&mut self, schema: &str) {
        self.schema = schema.into();
    }

    #[cfg(test)]
    pub(super) fn create_sql_for_test(&self) -> String {
        self.create_sql()
    }

    #[cfg(test)]
    pub(super) fn apply_for_test(&self, db: &mut Database) -> Result<Vec<String>, String> {
        self.apply_to(db)
    }

    /// The Fields tab: one row per field.
    fn fields_tab(&mut self, ui: &mut egui::Ui) {
            ui.horizontal(|ui| {
                if ui.button(tr("➕ Add")).clicked() {
                    self.add_field();
                }
                let sel = self.selected.filter(|&s| s < self.fields.len());
                if ui.add_enabled(sel.is_some(), egui::Button::new(tr("➖ Remove"))).clicked() && let Some(s) = sel {
                    let f = self.fields.remove(s);
                    self.remove_from_constraints(&f.name);
                    if let Some(o) = f.original {
                        self.removed.push(o);
                    }
                    self.selected = None;
                }
                {
                    let (up, down) = (sel.is_some_and(|s| s > 0), sel.is_some_and(|s| s + 1 < self.fields.len()));
                    if ui.add_enabled(up, egui::Button::new(tr("⏫ Move to top"))).clicked() {
                        let s = sel.unwrap_or(0);
                        let f = self.fields.remove(s);
                        self.fields.insert(0, f);
                        self.selected = Some(0);
                    }
                    if ui.add_enabled(up, egui::Button::new(tr("⏶ Move up"))).clicked() {
                        let s = sel.unwrap_or(0);
                        self.fields.swap(s, s - 1);
                        self.selected = Some(s - 1);
                    }
                    if ui.add_enabled(down, egui::Button::new(tr("⏷ Move down"))).clicked() {
                        let s = sel.unwrap_or(0);
                        self.fields.swap(s, s + 1);
                        self.selected = Some(s + 1);
                    }
                    if ui.add_enabled(down, egui::Button::new(tr("⏬ Move to bottom"))).clicked() {
                        let s = sel.unwrap_or(0);
                        let f = self.fields.remove(s);
                        self.fields.push(f);
                        self.selected = Some(self.fields.len() - 1);
                    }
                }
            });
            let row_h = ui.spacing().interact_size.y + 2.0;
            let selected = self.selected;
            let mut clicked: Option<usize> = None;
            TableBuilder::new(ui)
                .id_salt("fields_table")
                .striped(true)
                .auto_shrink([false, true])
                .min_scrolled_height(120.0)
                .max_scroll_height(260.0)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                // Clip cells so content can never widen a column.
                .column(Column::exact(18.0).clip(true))
                .column(Column::initial(140.0).at_least(60.0).resizable(true).clip(true))
                .column(Column::initial(150.0).at_least(90.0).resizable(true).clip(true))
                .columns(Column::exact(28.0).clip(true), 4)
                .column(Column::initial(90.0).at_least(40.0).resizable(true).clip(true))
                .column(Column::initial(90.0).at_least(40.0).resizable(true).clip(true))
                .column(Column::initial(80.0).at_least(40.0).resizable(true).clip(true))
                .column(Column::remainder().at_least(60.0).clip(true))
                .header(row_h, |mut h| {
                    for (label, tip) in [
                        ("", ""),
                        (tr_noop("Name"), tr_noop("Field name")),
                        (tr_noop("Type"), tr_noop("Field type")),
                        ("NN", tr_noop("Not null")),
                        ("PK", tr_noop("Primary key")),
                        ("AI", tr_noop("Autoincrement")),
                        ("U", tr_noop("Unique")),
                        (tr_noop("Default"), tr_noop("Default value")),
                        (tr_noop("Check"), tr_noop("Check constraint")),
                        (tr_noop("Collation"), tr_noop("Collation")),
                        (tr_noop("Foreign Key"), tr_noop("Referenced table and column, e.g. customers(id), optionally with actions such as ON DELETE CASCADE")),
                    ] {
                        h.col(|ui| {
                            ui.strong(tr(label)).on_hover_text(tr(tip));
                        });
                    }
                })
                .body(|body| {
                    body.rows(row_h, self.fields.len(), |mut row| {
                        let i = row.index();
                        let f = &mut self.fields[i];
                        // The definition of generated columns is kept as written.
                        let editable = !f.generated;
                        row.set_selected(selected == Some(i));
                        row.col(|ui| {
                            if ui.selectable_label(selected == Some(i), "").clicked() {
                                clicked = Some(i);
                            }
                        });
                        row.col(|ui| {
                            if ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(f32::INFINITY)).gained_focus() {
                                clicked = Some(i);
                            }
                        });
                        row.col(|ui| {
                            ui.add_enabled_ui(editable, |ui| type_combo(ui, i, &mut f.ty));
                        });
                        row.col(|ui| {
                            // A NOT NULL field gets a default value at once, so
                            // that every new row is valid; unticking removes it
                            // again if it was not changed.
                            if ui.add_enabled(editable, egui::Checkbox::without_text(&mut f.not_null)).changed() && !f.pk {
                                if f.not_null && f.default.trim().is_empty() {
                                    f.default = not_null_default(&f.ty).into();
                                } else if !f.not_null && f.default.trim() == not_null_default(&f.ty) && f.loaded.as_ref().is_none_or(|l| l.default.trim() != f.default.trim()) {
                                    f.default.clear();
                                }
                            }
                        });
                        row.col(|ui| {
                            // AUTOINCREMENT needs the primary key.
                            if ui.add_enabled(editable, egui::Checkbox::without_text(&mut f.pk)).changed() && !f.pk {
                                f.ai = false;
                            }
                        });
                        row.col(|ui| {
                            if ui.add_enabled(editable, egui::Checkbox::without_text(&mut f.ai)).changed() && f.ai {
                                f.pk = true;
                                f.ty = "INTEGER".into();
                            }
                        });
                        row.col(|ui| {
                            ui.add_enabled(editable, egui::Checkbox::without_text(&mut f.unique));
                        });
                        row.col(|ui| {
                            ui.add_enabled(editable, egui::TextEdit::singleline(&mut f.default).desired_width(f32::INFINITY));
                        });
                        row.col(|ui| {
                            ui.add_enabled(editable, egui::TextEdit::singleline(&mut f.check).desired_width(f32::INFINITY));
                        });
                        row.col(|ui| {
                            ui.add_enabled(editable, egui::TextEdit::singleline(&mut f.collate).desired_width(f32::INFINITY));
                        });
                        row.col(|ui| {
                            ui.add_enabled(editable, egui::TextEdit::singleline(&mut f.fk).hint_text(tr("table(column)")).desired_width(f32::INFINITY));
                        });
                    });
                });
            if clicked.is_some() {
                self.selected = clicked;
            }
    }

    /// Buttons to add constraint rows, and the rows of the given kinds as a
    /// grid with a remove button at the start of each row. `columns` are
    /// the headers after that button; `row` draws the cells of one row.
    fn constraint_grid(
        &mut self,
        ui: &mut egui::Ui,
        id: &str,
        kinds: &[Option<TableConstraintKind>],
        add: &[(&str, TableConstraintKind)],
        columns: &[(&str, &str)],
        mut row: impl FnMut(&mut egui::Ui, usize, &mut ConstraintRow, &[String]),
    ) {
        ui.horizontal(|ui| {
            for (label, kind) in add {
                if ui.button(tr(label)).clicked() {
                    self.constraints.push(ConstraintRow::new(*kind));
                }
            }
        });
        let fields: Vec<String> = self.fields.iter().map(|f| f.name.as_str().to_owned()).filter(|n| !n.is_empty()).collect();
        let mut remove = None;
        egui::ScrollArea::vertical().id_salt(id).max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new(id).striped(true).num_columns(columns.len() + 1).spacing([8.0, 4.0]).show(ui, |ui| {
                ui.label("");
                for (label, tip) in columns {
                    ui.strong(tr(label)).on_hover_text(tr(tip));
                }
                ui.end_row();
                for (i, r) in self.constraints.iter_mut().enumerate().filter(|(_, r)| kinds.contains(&r.kind)) {
                    if ui.small_button("✖").on_hover_text(tr("Remove this constraint")).clicked() {
                        remove = Some(i);
                    }
                    row(ui, i, r, &fields);
                    ui.end_row();
                }
            });
        });
        if let Some(i) = remove {
            self.constraints.remove(i);
        }
    }

    /// The Index Constraints tab: primary key and unique constraints.
    fn index_constraints_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(tr("Primary keys and unique constraints over one or more fields. A primary key of whole fields can also be set with the PK column of the Fields tab."))
                .weak()
                .small(),
        );
        self.constraint_grid(
            ui,
            "index_constraints",
            &[Some(TableConstraintKind::PrimaryKey), Some(TableConstraintKind::Unique)],
            &[(tr_noop("Add Primary Key"), TableConstraintKind::PrimaryKey), (tr_noop("Add Unique"), TableConstraintKind::Unique)],
            &[(tr_noop("Type"), ""), (tr_noop("Columns"), tr_noop("The fields of the constraint, e.g. a, b DESC")), (tr_noop("Name"), tr_noop("Optional constraint name")), (tr_noop("On Conflict"), tr_noop("Conflict algorithm")), ("SQL", "")],
            |ui, i, r, fields| {
                ui.label(if r.kind == Some(TableConstraintKind::PrimaryKey) { tr("Primary Key") } else { tr("Unique") });
                column_list_edit(ui, &mut r.parts.columns, fields);
                ui.add_sized([110.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut r.parts.name));
                conflict_combo(ui, ("constraint_conflict", i), &mut r.parts.on_conflict);
                sql_cell(ui, &r.sql());
            },
        );
    }

    /// The Foreign Keys tab.
    fn foreign_keys_tab(&mut self, ui: &mut egui::Ui, schema: &Schema) {
        ui.label(
            RichText::new(tr("Foreign keys over one or more fields. A foreign key of a single field can also be set in the Foreign Key column of the Fields tab."))
                .weak()
                .small(),
        );
        // Foreign keys can only refer to tables of the same database.
        let db_name = self.schema.clone();
        let same_db = |name: &str| schema.all_objects().find(|o| o.kind == ObjectKind::Table && o.schema == db_name && o.name == name).cloned();
        let tables: Vec<String> = schema.all_objects().filter(|o| o.kind == ObjectKind::Table && o.schema == db_name).map(|o| o.name.clone()).collect();
        self.constraint_grid(
            ui,
            "foreign_keys",
            &[Some(TableConstraintKind::ForeignKey)],
            &[(tr_noop("Add Foreign Key"), TableConstraintKind::ForeignKey)],
            &[
                (tr_noop("Columns"), tr_noop("The fields of this table")),
                (tr_noop("Referenced Table"), ""),
                (tr_noop("Referenced Columns"), tr_noop("Empty: the primary key of the referenced table")),
                (tr_noop("Clause"), tr_noop("e.g. ON DELETE CASCADE, ON UPDATE SET NULL, DEFERRABLE INITIALLY DEFERRED")),
                (tr_noop("Name"), tr_noop("Optional constraint name")),
                ("SQL", ""),
            ],
            |ui, _, r, fields| {
                column_list_edit(ui, &mut r.parts.columns, fields);
                ui.horizontal(|ui| {
                    ui.add_sized([110.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut r.parts.ref_table));
                    ui.menu_button("⏷", |ui| {
                        for t in &tables {
                            if ui.button(t).clicked() {
                                r.parts.ref_table = t.clone();
                            }
                        }
                    });
                });
                let ref_columns: Vec<String> = same_db(r.parts.ref_table.trim()).map(|t| t.visible_columns().map(|c| c.name.clone()).collect()).unwrap_or_default();
                column_list_edit(ui, &mut r.parts.ref_columns, &ref_columns);
                ui.add_sized([150.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut r.parts.clause).hint_text("ON DELETE …"));
                ui.add_sized([90.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut r.parts.name));
                sql_cell(ui, &r.sql());
            },
        );
    }

    /// The Check Constraints tab; also lists constraints that can only be
    /// edited as SQL text.
    fn check_constraints_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(tr("Conditions that every row must meet, e.g. a < b.")).weak().small());
        self.constraint_grid(
            ui,
            "check_constraints",
            &[Some(TableConstraintKind::Check), None],
            &[(tr_noop("Add Check"), TableConstraintKind::Check)],
            &[(tr_noop("Check"), tr_noop("The condition")), (tr_noop("Name"), tr_noop("Optional constraint name")), ("SQL", "")],
            |ui, _, r, _| {
                if r.kind.is_none() {
                    // Kept as written; edited as SQL.
                    ui.add_sized([300.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut r.other).font(egui::TextStyle::Monospace))
                        .on_hover_text(tr("This constraint is edited as SQL text"));
                    ui.label("");
                    sql_cell(ui, &r.sql());
                    return;
                }
                ui.add_sized([300.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut r.parts.check).font(egui::TextStyle::Monospace));
                ui.add_sized([110.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut r.parts.name));
                sql_cell(ui, &r.sql());
            },
        );
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        let modify = self.is_modify();
        // A fixed width keeps the auto-sized modal and the fields table from
        // feeding each other's widths and growing without bound.
        ui.set_width(ui.available_width().min(900.0));
        ui.heading(tr("Edit table definition"));
        ui.horizontal(|ui| {
            ui.label(tr("Table:"));
            ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(300.0).hint_text(tr("Table name")));
            // The database schema the table is created in.
            ui.label(tr("Schema:"));
            let mut schemas = app.schema.schema_names();
            if !schemas.iter().any(|s| s == "temp") {
                schemas.push("temp".into());
            }
            // Choosing another database for an existing table moves it there.
            egui::ComboBox::from_id_salt("table_schema").width(120.0).selected_text(&self.schema).show_ui(ui, |ui| {
                for name in schemas {
                    ui.selectable_value(&mut self.schema, name.clone(), name);
                }
            })
            .response
            .on_hover_text(if modify { tr("Choose another database to move the table there, with its indices and triggers") } else { tr("The database the table is created in") });
        });
        ui.add_space(4.0);
        let count = |kinds: &[Option<TableConstraintKind>]| self.constraints.iter().filter(|r| kinds.contains(&r.kind)).count();
        let tabs = [
            (TableEditorTab::Fields, trf!("Fields ({n})", n = self.fields.len())),
            (TableEditorTab::IndexConstraints, trf!("Index Constraints ({n})", n = count(&[Some(TableConstraintKind::PrimaryKey), Some(TableConstraintKind::Unique)]))),
            (TableEditorTab::ForeignKeys, trf!("Foreign Keys ({n})", n = count(&[Some(TableConstraintKind::ForeignKey)]))),
            (TableEditorTab::CheckConstraints, trf!("Check Constraints ({n})", n = count(&[Some(TableConstraintKind::Check), None]))),
        ];
        super::tabs::tab_row(ui, &mut self.tab, &tabs);
        ui.group(|ui| match self.tab {
            TableEditorTab::Fields => self.fields_tab(ui),
            TableEditorTab::IndexConstraints => self.index_constraints_tab(ui),
            TableEditorTab::ForeignKeys => self.foreign_keys_tab(ui, &app.schema),
            TableEditorTab::CheckConstraints => self.check_constraints_tab(ui),
        });
        let open = self.without_rowid || self.strict || !self.pk_conflict.is_empty();
        egui::CollapsingHeader::new(tr("Advanced")).id_salt("edit_table_advanced").default_open(open).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.without_rowid, tr("Without Rowid")).on_hover_text(tr("Make this a 'WITHOUT ROWID' table"));
                ui.checkbox(&mut self.strict, tr("Strict")).on_hover_text(tr("Make this a 'STRICT' table: values must match the column types (INT, INTEGER, REAL, TEXT, BLOB or ANY)"));
                ui.separator();
                ui.label(tr("On Conflict:")).on_hover_text(tr("What happens when an insert or update would give two rows the same primary key"));
                conflict_combo(ui, "pk_conflict", &mut self.pk_conflict);
            });
        });
        if let Some(tables) = app.db.as_ref().and_then(|db| self.referencing_tables(db)).filter(|t| !t.is_empty()) {
            ui.colored_label(
                WARNING_COLOR,
                trf!(
                    "Foreign keys of {tables} refer to this table. OK first writes all pending changes \
                     to the database file, then rebuilds the table with Foreign Keys switched off and writes the result. \
                     It cannot be undone.",
                    tables = tables.join(", ")
                ),
            );
        }
        if modify && self.needs_rebuild() {
            ui.label(
                RichText::new(tr(
                    "These changes rebuild the table: a new table is created, the data is copied and indices, \
                     triggers and views are recreated. Indices on removed fields are deleted.",
                ))
                .weak()
                .small(),
            );
        }
        ui.add_space(4.0);
        ui.label(tr("SQL statement:"));
        let mut preview = self.preview();
        // A copy that can be selected and copied but not changed.
        ui.add(egui::TextEdit::multiline(&mut preview).code_editor().desired_rows(6).desired_width(f32::INFINITY));
        let validation = self.validate().err();
        if let Some(e) = self.error.as_ref().or(validation.as_ref()) {
            ui.colored_label(ERROR_COLOR, e);
        }
        let (ok, cancel) = ok_cancel(ui, tr("OK"), validation.is_none());
        if ok {
            match self.apply(app) {
                Ok(()) => return false,
                Err(e) => self.error = Some(e),
            }
        } else if self.error.is_some() && ui.ctx().input(|i| i.pointer.any_click()) {
            // Clear an old error once the user edits something.
            self.error = None;
        }
        !cancel
    }
}

// ---------------------------------------------------------------------------
// Attach Database
// ---------------------------------------------------------------------------

/// Asks for the schema name of a database file to attach (asked after the file
/// was chosen).
pub struct AttachDatabase {
    path: PathBuf,
    name: String,
    error: Option<String>,
}

impl AttachDatabase {
    pub fn new(path: PathBuf) -> Self {
        // Default: the file name without extension, as an identifier.
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name: String = stem.chars().map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
        AttachDatabase { path, name, error: None }
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        ui.heading(tr("Attach Database"));
        ui.label(RichText::new(self.path.display().to_string()).weak());
        ui.add_space(4.0);
        ui.label(tr("Please specify the database name under which you want to access the attached database:"));
        let resp = ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(300.0));
        if let Some(e) = &self.error {
            ui.colored_label(ERROR_COLOR, e);
        }
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let (ok, cancel) = ok_cancel(ui, tr("OK"), !self.name.trim().is_empty());
        if ok || enter {
            let Some(db) = app.db.as_mut() else { return false };
            match db.attach(&self.path, &self.name) {
                Ok(()) => {
                    app.status = trf!("Database '{path}' attached as '{name}'.", path = self.path.display(), name = self.name.trim());
                    app.reload_schema();
                    return false;
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        !cancel
    }
}

// ---------------------------------------------------------------------------
// Edit Display Format / Edit Conditional Formats (Browse Data columns)
// ---------------------------------------------------------------------------

use super::format::{CellStyle, CondFormat, DisplayFormat, HAlign};

/// Choose how the values of a column are shown.
pub struct DisplayFormatDialog {
    col: usize,
    column: String,
    /// `None`: the default (values as stored).
    format: Option<DisplayFormat>,
    custom: String,
    /// The custom format failed the check against the database.
    error: Option<String>,
}

impl DisplayFormatDialog {
    pub fn new(col: usize, column: &str, format: Option<DisplayFormat>) -> Self {
        let custom = match &format {
            Some(DisplayFormat::Custom(e)) => e.clone(),
            _ => crate::sql::quote_ident(column),
        };
        DisplayFormatDialog { col, column: column.to_owned(), format, custom, error: None }
    }

    fn chosen(&self) -> Option<DisplayFormat> {
        match &self.format {
            Some(DisplayFormat::Custom(_)) => Some(DisplayFormat::Custom(self.custom.clone())),
            other => other.clone(),
        }
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        ui.set_width(520.0);
        ui.heading(tr("Display format"));
        ui.label(trf!(
            "Choose a display format for the column '{column}'. It is applied to each value before it is shown; the stored data does not change.",
            column = self.column
        ));
        ui.add_space(4.0);
        let label = self.format.as_ref().map_or(tr("Default"), |f| f.label()).to_owned();
        egui::ComboBox::from_id_salt("display_format").width(320.0).selected_text(label).show_ui(ui, |ui| {
            ui.selectable_value(&mut self.format, None, tr("Default"));
            for f in DisplayFormat::PREDEFINED {
                let label = f.label().to_owned();
                ui.selectable_value(&mut self.format, Some(f), label);
            }
            let custom = DisplayFormat::Custom(String::new());
            if ui.selectable_label(matches!(self.format, Some(DisplayFormat::Custom(_))), tr("Custom")).clicked() {
                self.format = Some(custom);
            }
        });
        if matches!(self.format, Some(DisplayFormat::Custom(_))) {
            ui.label(tr("SQL expression (refer to the column by its name):"));
            if ui.add(egui::TextEdit::singleline(&mut self.custom).font(egui::TextStyle::Monospace).desired_width(f32::INFINITY)).changed() {
                self.error = None;
            }
        }
        let chosen = self.chosen();
        let problem = match &chosen {
            Some(DisplayFormat::Custom(e)) => super::format::check_custom_expression(e, &self.column).err(),
            _ => None,
        };
        if let Some(f) = &chosen {
            ui.label(RichText::new(f.expression(&self.column)).monospace().weak());
            ui.label(RichText::new(tr("Cells of a column with a display format cannot be edited in the grid.")).weak().small());
        }
        if let Some(p) = problem.as_ref().or(self.error.as_ref()) {
            ui.colored_label(ERROR_COLOR, p);
        }
        let (ok, cancel) = ok_cancel(ui, tr("OK"), problem.is_none());
        if ok {
            if let Some(DisplayFormat::Custom(expr)) = &chosen {
                let source = app.browse.grid.as_ref().and_then(|g| Some(crate::db::qualified(g.query.schema_name()?, g.query.table_name()?)));
                if let (Some(db), Some(source)) = (app.db.as_ref(), source) && let Err(e) = check_custom_format_in_db(db, expr, &source) {
                    self.error = Some(e);
                    return true;
                }
            }
            let col = self.col;
            super::browse::set_column_format(app, col, |f| f.display = chosen);
            return false;
        }
        !cancel
    }
}

/// Check a custom display format against the table: the query
/// `SELECT <format> FROM <table>` must compile and return one column. The
/// statement is only prepared, never run.
fn check_custom_format_in_db(db: &Database, expr: &str, source: &str) -> Result<(), String> {
    let stmt = db
        .connection()
        .prepare(&format!("SELECT {expr} FROM {source} LIMIT 1"))
        .map_err(|e| trf!("Error in custom display format. Message from database engine:\n\n{e}", e))?;
    match stmt.column_count() {
        1 => Ok(()),
        n => Err(trf!("Custom display format must return only one column but it returned {n}.", n)),
    }
}

/// Edit the conditional formats of a column (Edit Conditional
/// Formats): a style for the rows that meet a condition in filter syntax.
pub struct ConditionalFormatsDialog {
    col: usize,
    column: String,
    rules: Vec<CondFormat>,
    selected: Option<usize>,
}

impl ConditionalFormatsDialog {
    pub fn new(col: usize, column: &str, rules: Vec<CondFormat>) -> Self {
        ConditionalFormatsDialog { col, column: column.to_owned(), rules, selected: None }
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        ui.set_width(ui.available_width().min(820.0));
        ui.heading(tr("Conditional formats"));
        ui.label(trf!(
            "Formats for the cells of the column '{column}' whose value meets a condition. The first matching condition applies. Conditions use the filter syntax, e.g. >100, =0, /^A/ or a text that must be contained.",
            column = self.column
        ));
        ui.horizontal(|ui| {
            if ui.button(tr("➕ Add")).clicked() {
                self.rules.push(CondFormat { condition: String::new(), style: CellStyle { bg: Some(Color32::from_rgb(0xff, 0xf2, 0xb3)), ..Default::default() } });
                self.selected = Some(self.rules.len() - 1);
            }
            let sel = self.selected.filter(|&s| s < self.rules.len());
            if ui.add_enabled(sel.is_some(), egui::Button::new(tr("➖ Remove"))).clicked() && let Some(s) = sel {
                self.rules.remove(s);
                self.selected = None;
            }
            if ui.add_enabled(sel.is_some_and(|s| s > 0), egui::Button::new(tr("⏶ Move up"))).clicked() && let Some(s) = sel {
                self.rules.swap(s, s - 1);
                self.selected = Some(s - 1);
            }
            if ui.add_enabled(sel.is_some_and(|s| s + 1 < self.rules.len()), egui::Button::new(tr("⏷ Move down"))).clicked() && let Some(s) = sel {
                self.rules.swap(s, s + 1);
                self.selected = Some(s + 1);
            }
        });
        egui::ScrollArea::vertical().id_salt("cond_formats").max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
            egui::Grid::new("cond_formats_grid").striped(true).num_columns(10).spacing([8.0, 4.0]).show(ui, |ui| {
                for label in ["", tr("Condition"), tr("Text colour"), tr("Background"), tr("Bold"), tr("Italic"), tr("Underline"), tr("Alignment"), tr("Font"), tr("Font size")] {
                    ui.strong(label);
                }
                ui.end_row();
                for (i, rule) in self.rules.iter_mut().enumerate() {
                    if ui.selectable_label(self.selected == Some(i), format!("{}", i + 1)).clicked() {
                        self.selected = Some(i);
                    }
                    let resp = ui.add_sized([180.0, ui.spacing().interact_size.y], egui::TextEdit::singleline(&mut rule.condition).hint_text(tr("e.g. >100")));
                    if resp.gained_focus() {
                        self.selected = Some(i);
                    }
                    optional_color(ui, &mut rule.style.fg, Color32::from_rgb(0xc0, 0x10, 0x10));
                    optional_color(ui, &mut rule.style.bg, Color32::from_rgb(0xff, 0xf2, 0xb3));
                    ui.checkbox(&mut rule.style.bold, "");
                    ui.checkbox(&mut rule.style.italic, "");
                    ui.checkbox(&mut rule.style.underline, "");
                    align_combo(ui, ("cond_align", i), &mut rule.style.align);
                    super::fonts::family_combo(ui, ("cond_font", i), &mut rule.style.font_family);
                    font_size_choice(ui, &mut rule.style.font_size);
                    ui.end_row();
                }
            });
        });
        let problem = self.rules.iter().position(|r| r.condition.trim().is_empty()).map(|i| trf!("Condition {n} is empty.", n = i + 1));
        if let Some(p) = &problem {
            ui.colored_label(ERROR_COLOR, p);
        }
        let (ok, cancel) = ok_cancel(ui, tr("OK"), problem.is_none());
        if ok {
            let (col, rules) = (self.col, self.rules.clone());
            super::browse::set_column_format(app, col, |f| f.conditions = rules);
            return false;
        }
        !cancel
    }
}

/// A check box that turns a colour on or off, and its colour button.
pub(super) fn optional_color(ui: &mut egui::Ui, color: &mut Option<Color32>, default: Color32) {
    ui.horizontal(|ui| {
        let mut on = color.is_some();
        if ui.checkbox(&mut on, "").changed() {
            *color = on.then_some(color.unwrap_or(default));
        }
        if let Some(c) = color {
            ui.color_edit_button_srgba(c);
        }
    });
}

/// A font size for cells: a check box for "own size" and the size.
pub(super) fn font_size_choice(ui: &mut egui::Ui, size: &mut Option<u8>) {
    ui.horizontal(|ui| {
        let mut own = size.is_some();
        if ui.checkbox(&mut own, "").on_hover_text(tr("Use an own font size")).changed() {
            *size = own.then_some(12);
        }
        if let Some(s) = size {
            ui.add(egui::DragValue::new(s).range(super::format::CELL_FONT_SIZES).suffix(" pt"));
        }
    });
}

/// Drop-down for the alignment of a cell (`None`: by data type).
pub(super) fn align_combo(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, align: &mut Option<HAlign>) {
    let label = |a: Option<HAlign>| match a {
        None => tr("Default"),
        Some(HAlign::Left) => tr("Left"),
        Some(HAlign::Center) => tr("Center"),
        Some(HAlign::Right) => tr("Right"),
        Some(HAlign::Justify) => tr("Justify"),
    };
    egui::ComboBox::from_id_salt(id).width(80.0).selected_text(label(*align)).show_ui(ui, |ui| {
        for a in [None, Some(HAlign::Left), Some(HAlign::Center), Some(HAlign::Right), Some(HAlign::Justify)] {
            ui.selectable_value(align, a, label(a));
        }
    });
}

// ---------------------------------------------------------------------------
// Create Index
// ---------------------------------------------------------------------------

/// Export SQL without "Write CREATE statements as stored": the CREATE
/// statements of the tables (and their indices) in the layout of the Edit
/// Table and Edit Index dialogs. Objects that cannot be read completely
/// (virtual tables, unusual statements) keep their original statements.
fn normalized_statements(schema: &Schema, tables: &[String]) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for name in tables {
        let Some(obj) = schema.table(name).filter(|t| t.schema == "main") else { continue };
        let Some(sql) = obj.sql.as_deref() else { continue };
        if sql.trim_start().get(..14).is_some_and(|s| s.eq_ignore_ascii_case("CREATE VIRTUAL")) || parse_create_table(sql).is_none() {
            continue;
        }
        out.insert(obj.name.clone(), TableEditor::modify(obj).normalized_sql());
        for index in schema.of_kind(ObjectKind::Index).filter(|i| i.schema == "main" && i.table.eq_ignore_ascii_case(&obj.name)) {
            if let Some(sql) = IndexEditor::modify(schema, index).and_then(|e| e.sql().ok()) {
                out.insert(index.name.clone(), sql);
            }
        }
    }
    out
}

/// A column of the table or an expression column of the Edit Index dialog.
#[derive(Clone)]
struct IndexItem {
    /// The column name (unquoted) or the SQL expression as written.
    text: String,
    expression: bool,
    /// Whether the item is part of the index (expressions always are).
    selected: bool,
    desc: bool,
}

pub struct IndexEditor {
    name: String,
    /// The qualified table name (see `SchemaObject::qualified_name`).
    table: String,
    /// The table's database and plain name.
    table_schema: Option<(String, String)>,
    unique: bool,
    /// The table's columns and the expression columns, in index order.
    items: Vec<IndexItem>,
    partial: String,
    error: Option<String>,
    /// Modify Index: the index being changed (it is dropped and created
    /// again with the new definition).
    original: Option<(String, String)>,
}

impl IndexEditor {
    pub fn new(schema: &Schema, table: Option<&str>) -> Self {
        let table = table.map(str::to_owned).or_else(|| schema.table_names().into_iter().next()).unwrap_or_default();
        let mut e = IndexEditor {
            name: String::new(),
            table: String::new(),
            table_schema: None,
            unique: false,
            items: Vec::new(),
            partial: String::new(),
            error: None,
            original: None,
        };
        e.set_table(schema, &table);
        e
    }

    /// Modify Index. `None` when the statement
    /// cannot be shown in the dialog (then it is edited as SQL).
    pub fn modify(schema: &Schema, index: &SchemaObject) -> Option<Self> {
        let table = if index.schema == "main" { index.table.clone() } else { format!("{}.{}", index.schema, index.table) };
        let mut e = Self::new(schema, Some(&table));
        let names: Vec<String> = e.items.iter().map(|c| c.text.clone()).collect();
        let parsed = crate::table_def::parse_create_index(index.sql.as_deref()?, &names)?;
        // The indexed columns and expressions first, in their order, then
        // the other columns of the table.
        let mut items: Vec<IndexItem> = parsed
            .items
            .iter()
            .map(|(text, expression, desc)| IndexItem { text: text.clone(), expression: *expression, selected: true, desc: *desc })
            .collect();
        let rest: Vec<IndexItem> = e.items.iter().filter(|c| !items.iter().any(|x| !x.expression && x.text == c.text)).cloned().collect();
        items.extend(rest);
        e.items = items;
        e.name = index.name.clone();
        e.unique = parsed.unique;
        e.partial = parsed.partial;
        e.original = Some((index.schema.clone(), index.name.clone()));
        Some(e)
    }

    fn set_table(&mut self, schema: &Schema, table: &str) {
        self.table = table.to_owned();
        self.table_schema = schema.table(table).map(|t| (t.schema.clone(), t.name.clone()));
        self.items = schema
            .table(table)
            .map(|t| t.visible_columns().map(|c| IndexItem { text: c.name.clone(), expression: false, selected: false, desc: false }).collect())
            .unwrap_or_default();
    }

    fn sql(&self) -> Result<String, String> {
        if self.name.trim().is_empty() {
            return Err(tr("Please enter a name for the index.").into());
        }
        let mut cols: Vec<String> = Vec::new();
        for item in self.items.iter().filter(|i| i.selected && !i.text.trim().is_empty()) {
            let order = if item.desc { "DESC" } else { "ASC" };
            if !item.expression {
                cols.push(format!("{} {order}", quote_ident(&item.text)));
            } else if item.text.contains(';') {
                return Err(tr("An expression column must not contain ';'.").into());
            } else {
                cols.push(format!("{} {order}", item.text.trim()));
            }
        }
        if cols.is_empty() {
            return Err(tr("Please select at least one column.").into());
        }
        if self.partial.contains(';') {
            return Err(tr("The partial index condition must not contain ';'.").into());
        }
        // The index is created in the database of its table; the table is
        // named without a schema there.
        let (index, table) = match &self.table_schema {
            Some((schema, table)) if schema != "main" => (crate::db::qualified(schema, self.name.as_str()), quote_ident(table)),
            Some((_, table)) => (quote_ident(self.name.as_str()), quote_ident(table)),
            None => (quote_ident(self.name.as_str()), quote_ident(&self.table)),
        };
        let mut sql = format!(
            "CREATE {}INDEX {} ON {} (\n\t{}\n)",
            if self.unique { "UNIQUE " } else { "" },
            index,
            table,
            cols.join(",\n\t")
        );
        if !self.partial.trim().is_empty() {
            sql.push_str(&format!(" WHERE {}", self.partial.trim()));
        }
        Ok(sql)
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        ui.heading(if self.original.is_some() { tr("Edit Index Definition") } else { tr("Create New Index") });
        egui::Grid::new("index_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Index name:"));
            ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(260.0));
            ui.end_row();
            ui.label(tr("Table:"));
            let mut chosen = None;
            let table_fixed = self.original.is_some();
            ui.add_enabled_ui(!table_fixed, |ui| egui::ComboBox::from_id_salt("index_table").width(260.0).selected_text(&self.table).show_ui(ui, |ui| {
                for t in app.schema.table_names() {
                    if ui.selectable_label(t == self.table, &t).clicked() {
                        chosen = Some(t);
                    }
                }
            }));
            if let Some(t) = chosen {
                self.set_table(&app.schema, &t);
            }
            ui.end_row();
            ui.label(tr("Unique:"));
            ui.checkbox(&mut self.unique, "");
            ui.end_row();
        });
        ui.add_space(4.0);
        ui.strong(tr("Index columns"));
        let mut swap = None;
        let mut remove = None;
        let count = self.items.len();
        egui::Grid::new("index_cols").num_columns(3).striped(true).show(ui, |ui| {
            for (i, item) in self.items.iter_mut().enumerate() {
                if item.expression {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut item.text).desired_width(180.0).hint_text(tr("expression, e.g. lower(name)")).id_salt(("index_expr", i)));
                        if ui.small_button("✖").on_hover_text(tr("Remove this expression column")).clicked() {
                            remove = Some(i);
                        }
                    });
                } else {
                    ui.checkbox(&mut item.selected, item.text.as_str());
                }
                ui.add_enabled_ui(item.selected, |ui| {
                    egui::ComboBox::from_id_salt(("order", i))
                        .width(70.0)
                        .selected_text(if item.desc { "DESC" } else { "ASC" })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut item.desc, false, "ASC");
                            ui.selectable_value(&mut item.desc, true, "DESC");
                        });
                });
                // The order of the list is the order in the index.
                ui.horizontal(|ui| {
                    if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).on_hover_text(tr("Move up")).clicked() {
                        swap = Some((i, i - 1));
                    }
                    if ui.add_enabled(i + 1 < count, egui::Button::new("⏷").small()).on_hover_text(tr("Move down")).clicked() {
                        swap = Some((i, i + 1));
                    }
                });
                ui.end_row();
            }
        });
        if let Some((a, b)) = swap {
            self.items.swap(a, b);
        }
        if let Some(i) = remove {
            self.items.remove(i);
        }
        if ui.button(tr("Add expression column")).on_hover_text(tr("Index an SQL expression instead of a column")).clicked() {
            self.items.push(IndexItem { text: String::new(), expression: true, selected: true, desc: false });
        }
        ui.horizontal(|ui| {
            ui.label(tr("Partial index clause (WHERE):"));
            ui.add(egui::TextEdit::singleline(&mut self.partial).desired_width(260.0).hint_text(tr("optional")));
        });
        let sql = self.sql();
        let mut preview = match &sql {
            Ok(s) => format!("{s};"),
            Err(_) => String::new(),
        };
        ui.add(egui::TextEdit::multiline(&mut preview).code_editor().desired_rows(4).desired_width(f32::INFINITY));
        if let Some(e) = self.error.as_ref().or(sql.as_ref().err()) {
            ui.colored_label(ERROR_COLOR, e);
        }
        let (ok, cancel) = ok_cancel(ui, tr("OK"), sql.is_ok());
        if ok {
            if let (Ok(sql), Some(original), Some(db)) = (&sql, &self.original, app.db.as_mut()) {
                // Modify Index: drop the old index and create the new one as
                // one change.
                let drop = format!("DROP INDEX {};", crate::db::qualified(&original.0, &original.1));
                db.arm_undo(tr("Modify Index"));
                match db.atomic(|db| {
                    db.execute_change_batch(&drop)?;
                    db.execute_change(sql, &[])
                }) {
                    Ok(_) => {
                        app.reload_schema();
                        app.status = trf!("Index '{name}' changed.", name = self.name.as_str());
                        return false;
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
                return true;
            }
            if let (Ok(sql), Some(db)) = (sql, app.db.as_mut()) {
                db.arm_undo(tr("Create Index"));
                match db.execute_change(&sql, &[]) {
                    Ok(_) => {
                        app.reload_schema();
                        app.status = trf!("Index '{name}' created.", name = self.name.as_str());
                        return false;
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
        }
        !cancel
    }
}

// ---------------------------------------------------------------------------
// Import CSV
// ---------------------------------------------------------------------------

/// Largest amount of pasted CSV text accepted by the import dialog.
const MAX_PASTED_CSV: usize = 64 * 1024 * 1024;

const SEPARATORS: &[(&str, char)] = &[(",", ','), (";", ';'), (tr_noop("Tab"), '\t'), ("|", '|')];
const QUOTES: &[(&str, Option<char>)] = &[("\"", Some('"')), ("'", Some('\'')), (tr_noop("(none)"), None)];

/// A one-character text field for "Other" separators and quotes: any
/// printable character, also one that is not ASCII.
fn other_char(ui: &mut egui::Ui, id: &str, value: char) -> Option<char> {
    let mut text = if value.is_control() { String::new() } else { value.to_string() };
    let resp = ui.add(egui::TextEdit::singleline(&mut text).id_salt(id).char_limit(1).desired_width(24.0));
    let c = text.chars().next().filter(|c| !c.is_control());
    resp.changed().then_some(c).flatten()
}

/// "Other (code)" (import dialog): the character as a Unicode code
/// point.
fn code_char(ui: &mut egui::Ui, value: char) -> Option<char> {
    let mut code = u32::from(value);
    let resp = ui.add(egui::DragValue::new(&mut code).range(1..=0x10_FFFF).speed(1.0)).on_hover_text(tr("The Unicode code of the character, e.g. 9 for a tab"));
    resp.changed().then(|| char::from_u32(code)).flatten().filter(|c| !matches!(c, '\n' | '\r'))
}

/// The "Other" choices: one field for a printable character, and in the
/// import dialog also "Other (code)".
#[derive(Clone, Copy, PartialEq)]
enum OtherKind {
    None,
    Printable,
    Code,
}

/// Remember which "Other" choice is open (the value alone cannot tell).
fn other_kind(ui: &egui::Ui, id: &str, is_other: bool, value: char) -> OtherKind {
    let key = ui.scope_id().with(("csv_other_kind", id));
    let stored = ui.ctx().data(|d| d.get_temp::<bool>(key));
    match (is_other, stored) {
        (false, _) => OtherKind::None,
        (true, Some(true)) => OtherKind::Code,
        (true, Some(false)) => OtherKind::Printable,
        (true, None) => if value.is_control() || value == ' ' { OtherKind::Code } else { OtherKind::Printable },
    }
}

fn set_other_kind(ui: &egui::Ui, id: &str, code: bool) {
    ui.ctx().data_mut(|d| d.insert_temp(ui.scope_id().with(("csv_other_kind", id)), code));
}

/// Field separator: the common ones or another character (with
/// `with_code`, also "Other (code)"). Returns whether it changed.
fn separator_choice(ui: &mut egui::Ui, id: &str, separator: &mut char, with_code: bool) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (label, sep) in SEPARATORS {
            changed |= ui.radio_value(separator, *sep, tr(label)).changed();
        }
        let other = !SEPARATORS.iter().any(|(_, s)| s == separator);
        let kind = other_kind(ui, id, other, *separator);
        let printable_label = if with_code { tr("Other (printable)") } else { tr("Other") };
        if ui.radio(kind == OtherKind::Printable, printable_label).clicked() && kind != OtherKind::Printable {
            set_other_kind(ui, id, false);
            if !other {
                *separator = ':';
            }
            changed = true;
        }
        if kind == OtherKind::Printable && let Some(c) = other_char(ui, id, *separator) {
            *separator = c;
            changed = true;
        }
        if with_code {
            if ui.radio(kind == OtherKind::Code, tr("Other (code)")).clicked() && kind != OtherKind::Code {
                set_other_kind(ui, id, true);
                if !other {
                    *separator = ':';
                }
                changed = true;
            }
            if kind == OtherKind::Code && let Some(c) = code_char(ui, *separator) {
                *separator = c;
                changed = true;
            }
        }
    });
    changed
}

/// Quote character: the common ones, none or another character (with
/// `with_code`, also "Other (code)").
fn quote_choice(ui: &mut egui::Ui, id: &str, quote: &mut Option<char>, with_code: bool) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        for (label, q) in QUOTES {
            changed |= ui.radio_value(quote, *q, tr(label)).changed();
        }
        let other = !QUOTES.iter().any(|(_, q)| q == quote);
        let kind = other_kind(ui, id, other, quote.unwrap_or('`'));
        let printable_label = if with_code { tr("Other (printable)") } else { tr("Other") };
        if ui.radio(kind == OtherKind::Printable, printable_label).clicked() && kind != OtherKind::Printable {
            set_other_kind(ui, id, false);
            if !other {
                *quote = Some('`');
            }
            changed = true;
        }
        if let (OtherKind::Printable, Some(q)) = (kind, *quote) && let Some(c) = other_char(ui, id, q) {
            *quote = Some(c);
            changed = true;
        }
        if with_code {
            if ui.radio(kind == OtherKind::Code, tr("Other (code)")).clicked() && kind != OtherKind::Code {
                set_other_kind(ui, id, true);
                if !other {
                    *quote = Some('`');
                }
                changed = true;
            }
            if let (OtherKind::Code, Some(q)) = (kind, *quote) && let Some(c) = code_char(ui, q) {
                *quote = Some(c);
                changed = true;
            }
        }
    });
    changed
}

/// Header and first rows of a CSV file.
type CsvPreview = (Vec<String>, Vec<Vec<String>>);

pub struct ImportCsv {
    /// The file to import; `None` imports `text` (pasted CSV data).
    path: Option<PathBuf>,
    text: String,
    table: String,
    opts: CsvOptions,
    preview: Option<Result<CsvPreview, String>>,
    error: Option<String>,
    /// Several files: each with whether it is imported. `path` is the one
    /// shown in the preview.
    files: Vec<(PathBuf, bool)>,
    /// Several files: each into a table named after it, or all into `table`.
    separate_tables: bool,
    /// The choices of the last import were taken from the settings.
    remembered: bool,
}

impl ImportCsv {
    /// Import several files in one dialog: by default each into a
    /// table of its own.
    pub fn new_many(paths: Vec<PathBuf>) -> Option<Self> {
        let first = paths.first()?.clone();
        let mut dialog = Self::new(first);
        if paths.len() > 1 {
            dialog.files = paths.into_iter().map(|p| (p, true)).collect();
        }
        Some(dialog)
    }

    /// The table a file is imported into.
    fn table_for(&self, path: &Path) -> String {
        if self.files.len() > 1 && self.separate_tables {
            path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "imported".into())
        } else {
            self.table.trim().to_owned()
        }
    }
    pub fn new(path: PathBuf) -> Self {
        let table = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "imported".into());
        let opts = CsvOptions {
            separator: if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")) { '\t' } else { ',' },
            ..Default::default()
        };
        ImportCsv { path: Some(path), text: String::new(), table, opts, preview: None, error: None, files: Vec::new(), separate_tables: true, remembered: false }
    }

    /// Import into this table (command line `-t`): all files go into it.
    pub fn set_table(&mut self, table: &str) {
        self.table = table.to_owned();
        self.separate_tables = false;
    }

    /// Import CSV data pasted from the clipboard (Import > Table
    /// from CSV data in Clipboard).
    pub fn from_clipboard() -> Self {
        let opts = CsvOptions::default();
        ImportCsv { path: None, text: String::new(), table: "imported".into(), opts, preview: None, error: None, files: Vec::new(), separate_tables: true, remembered: false }
    }

    fn source(&self) -> CsvSource<'_> {
        match &self.path {
            Some(p) => CsvSource::File(p),
            None => CsvSource::Text(&self.text),
        }
    }

    /// Use the choices of the last import (they are remembered); a .tsv
    /// file keeps the tab as separator.
    fn use_remembered(&mut self, settings: &crate::config::Settings) {
        let tab = self.opts.separator == '\t';
        self.opts = settings.transfer.import_csv.clone();
        if tab {
            self.opts.separator = '\t';
        }
    }

    fn remember(&self, app: &mut App) {
        app.settings.transfer.import_csv = self.opts.clone();
        app.save_settings();
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        if !self.remembered {
            self.remembered = true;
            self.use_remembered(&app.settings);
        }
        let mut changed = self.preview.is_none();
        match &self.path {
            Some(path) if self.files.len() > 1 => {
                ui.heading(tr("Import CSV file"));
                let mut show = None;
                egui::ScrollArea::vertical().id_salt("csv_files").max_height(110.0).show(ui, |ui| {
                    for (i, (file, on)) in self.files.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.checkbox(on, "");
                            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                            if ui.selectable_label(file == path, name).on_hover_text(file.display().to_string()).clicked() {
                                show = Some(i);
                            }
                        });
                    }
                });
                let mut match_similar = false;
                ui.horizontal(|ui| {
                    if ui.button(tr("Select All")).clicked() {
                        self.files.iter_mut().for_each(|f| f.1 = true);
                    }
                    if ui.button(tr("Deselect All")).clicked() {
                        self.files.iter_mut().for_each(|f| f.1 = false);
                    }
                    match_similar = ui.button(tr("Match Similar")).on_hover_text(tr("Select the files with the same columns as the shown one")).clicked();
                    ui.checkbox(&mut self.separate_tables, tr("Separate tables")).on_hover_text(tr("Import each file into a table named after it"));
                });
                if match_similar {
                    let header = |p: &Path| import_export::csv_preview(CsvSource::File(p), &self.opts, 1).ok().map(|(h, _)| h);
                    let wanted = header(path);
                    for (file, on) in &mut self.files {
                        *on = wanted.is_some() && header(file) == wanted;
                    }
                }
                if let Some(i) = show {
                    self.path = Some(self.files[i].0.clone());
                    changed = true;
                }
            }
            Some(path) => {
                ui.heading(tr("Import CSV file"));
                ui.label(RichText::new(path.display().to_string()).weak());
            }
            None => {
                ui.set_width(ui.available_width().min(700.0));
                ui.heading(tr("Import CSV data from the clipboard"));
                ui.label(tr("Paste the CSV data here (Ctrl+V):"));
                let resp = egui::ScrollArea::vertical()
                    .id_salt("csv_paste")
                    .max_height(140.0)
                    .show(ui, |ui| ui.add(egui::TextEdit::multiline(&mut self.text).code_editor().desired_rows(6).desired_width(f32::INFINITY)))
                    .inner;
                if resp.changed() {
                    if self.text.len() > MAX_PASTED_CSV {
                        let mut cut = MAX_PASTED_CSV;
                        while !self.text.is_char_boundary(cut) {
                            cut -= 1;
                        }
                        self.text.truncate(cut);
                        self.error = Some(tr("The pasted data is too large and was cut off; import it from a file instead.").into());
                    }
                    changed = true;
                }
            }
        }
        egui::Grid::new("csv_opts").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label(tr("Table name:"));
            let own_tables = self.files.len() > 1 && self.separate_tables;
            ui.add_enabled(!own_tables, egui::TextEdit::singleline(&mut self.table).desired_width(260.0))
                .on_disabled_hover_text(tr("Each file is imported into a table named after it"));
            ui.end_row();
            ui.label(tr("Column names in first line:"));
            changed |= ui.checkbox(&mut self.opts.header, "").changed();
            ui.end_row();
            ui.label(tr("Field separator:"));
            changed |= separator_choice(ui, "import_sep", &mut self.opts.separator, true);
            ui.end_row();
            ui.label(tr("Quote character:"));
            changed |= quote_choice(ui, "import_quote", &mut self.opts.quote, true);
            ui.end_row();
            if self.path.is_some() {
                ui.label(tr("Encoding:"));
                egui::ComboBox::from_id_salt("import_encoding").selected_text(self.opts.encoding.label()).show_ui(ui, |ui| {
                    for enc in crate::text_encoding::TextEncoding::all() {
                        changed |= ui.selectable_value(&mut self.opts.encoding, enc, enc.label()).changed();
                    }
                });
                ui.end_row();
            }
            ui.label(tr("Trim fields:"));
            changed |= ui.checkbox(&mut self.opts.trim_fields, "").changed();
            ui.end_row();
        });
        egui::CollapsingHeader::new(tr("Advanced")).id_salt("import_advanced").show(ui, |ui| {
            changed |= ui.checkbox(&mut self.opts.sanitize_names, tr("Replace non-alphanumeric characters in column names")).changed();
            ui.checkbox(&mut self.opts.ignore_defaults, tr("Ignore default values"))
                .on_hover_text(tr("When importing into an existing table, empty fields stay empty instead of getting the default value of the column"));
            ui.checkbox(&mut self.opts.fail_on_missing, tr("Stop when a value is missing"))
                .on_hover_text(tr("Stop the import at an empty field of a NOT NULL column without default value"));
            ui.checkbox(&mut self.opts.type_detection, tr("Data type detection"))
                .on_hover_text(tr("Use INTEGER and REAL for columns with numbers; when off, all columns of a new table are TEXT"));
            ui.checkbox(&mut self.opts.local_numbers, tr("Read numbers in the local format")).on_hover_text(tr("Read numbers with a decimal comma, like 1 234,5"));
            ui.horizontal(|ui| {
                ui.label(tr("Conflict strategy:"));
                use import_export::Conflict;
                ui.radio_value(&mut self.opts.on_conflict, Conflict::Abort, tr("Abort import"));
                ui.radio_value(&mut self.opts.on_conflict, Conflict::Ignore, tr("Ignore row"));
                ui.radio_value(&mut self.opts.on_conflict, Conflict::Replace, tr("Replace existing row"));
            });
        });
        if changed {
            self.preview = Some(import_export::csv_preview(self.source(), &self.opts, 12).map_err(|e| e.to_string()));
        }
        ui.add_space(4.0);
        match &self.preview {
            Some(Ok((header, rows))) => {
                egui::ScrollArea::horizontal().id_salt("csv_preview").show(ui, |ui| {
                    egui::Grid::new("csv_preview_grid").striped(true).show(ui, |ui| {
                        for h in header {
                            ui.strong(h);
                        }
                        ui.end_row();
                        for r in rows {
                            for v in r {
                                ui.label(v);
                            }
                            ui.end_row();
                        }
                    });
                });
            }
            Some(Err(e)) => {
                ui.colored_label(ERROR_COLOR, e);
            }
            None => {}
        }
        let exists = !(self.files.len() > 1 && self.separate_tables) && app.schema.table(self.table.trim()).is_some();
        if exists {
            ui.label(RichText::new(trf!("A table named '{name}' already exists. The data will be appended to it.", name = self.table.trim())).color(Color32::from_rgb(0xd0, 0x80, 0x00)));
        }
        if let Some(e) = &self.error {
            ui.colored_label(ERROR_COLOR, e);
        }
        let many = self.files.len() > 1;
        let any = !many || self.files.iter().any(|f| f.1);
        let valid = (many && self.separate_tables || !self.table.trim().is_empty()) && matches!(self.preview, Some(Ok(_))) && any;
        let (ok, cancel) = ok_cancel(ui, tr("OK"), valid);
        if ok && many {
            // Every selected file, one after the other; the first error stops.
            let selected: Vec<PathBuf> = self.files.iter().filter(|f| f.1).map(|f| f.0.clone()).collect();
            let mut total = 0;
            let mut last_table = String::new();
            for file in &selected {
                let table = self.table_for(file);
                app.reload_schema();
                let schema = app.schema.clone();
                let Some(db) = app.db.as_mut() else { break };
                db.arm_undo(tr("Import CSV"));
                match import_export::import_csv(db, &schema, CsvSource::File(file), &table, &self.opts) {
                    Ok(n) => {
                        total += n;
                        last_table = table;
                    }
                    Err(e) => {
                        app.reload_schema();
                        self.error = Some(format!("{}: {e}", file.display()));
                        return true;
                    }
                }
            }
            app.reload_schema();
            if !last_table.is_empty() {
                app.browse_table(&last_table);
            }
            app.status = trf!("Imported {n} rows from {files} files.", n = total, files = selected.len());
            self.remember(app);
            return false;
        }
        if ok {
            let table = self.table.trim().to_owned();
            let schema = app.schema.clone();
            if let Some(db) = app.db.as_mut() {
                db.arm_undo(tr("Import CSV"));
                match import_export::import_csv(db, &schema, self.source(), &table, &self.opts) {
                    Ok(n) => {
                        app.reload_schema();
                        app.browse_table(&table);
                        app.status = trf!("Imported {n} rows into '{table}'.", n, table);
                        self.remember(app);
                        return false;
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
        }
        !cancel
    }
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    Csv,
    Json,
    Sql,
}

pub struct Export {
    kind: ExportKind,
    /// (name, selected)
    tables: Vec<(String, bool)>,
    /// Export the results of a query instead of tables.
    query: Option<DataQuery>,
    /// Suggested file name (without extension) for `query`.
    query_name: String,
    csv: CsvOptions,
    json_pretty: bool,
    sql: SqlDumpOptions,
    error: Option<String>,
    /// The choices of the last export were taken from the settings.
    remembered: bool,
}

/// Make a table name safe for use as a file name (no path separators,
/// no leading dots, no control characters).
pub fn safe_file_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { '_' })
        .collect();
    let s = s.trim_start_matches('.').trim().to_owned();
    if s.is_empty() { "table".into() } else { s }
}

impl Export {
    pub fn new(kind: ExportKind, schema: &Schema, preselect: Option<&str>) -> Self {
        let tables = match kind {
            // SQL dumps contain tables; CSV/JSON can export views too.
            // SQLite's own tables (sqlite_sequence, sqlite_stat1) cannot be
            // created; the AUTOINCREMENT counters are written with the data
            // of their tables.
            ExportKind::Sql => schema.of_kind(ObjectKind::Table).filter(|o| !o.name.to_ascii_lowercase().starts_with("sqlite_")).map(|o| o.name.clone()).collect::<Vec<_>>(),
            _ => schema.browsable().map(|o| o.qualified_name()).collect(),
        };
        let all = preselect.is_none() && kind == ExportKind::Sql;
        let tables = tables.into_iter().map(|t| {
            let sel = all || preselect == Some(t.as_str());
            (t, sel)
        });
        Export {
            kind,
            tables: tables.collect(),
            query: None,
            query_name: String::new(),
            csv: CsvOptions::default(),
            json_pretty: true,
            sql: SqlDumpOptions::default(),
            error: None,
            remembered: false,
        }
    }

    pub fn for_query(query: DataQuery) -> Self {
        Self::for_query_as(query, ExportKind::Csv, "results")
    }

    /// Export the rows of a query (for example the filtered and sorted
    /// data of Browse Data) in the given format.
    pub fn for_query_as(query: DataQuery, kind: ExportKind, name: &str) -> Self {
        Export {
            kind,
            tables: Vec::new(),
            query: Some(query),
            query_name: name.to_owned(),
            csv: CsvOptions::default(),
            json_pretty: true,
            sql: SqlDumpOptions::default(),
            error: None,
            remembered: false,
        }
    }

    fn extension(&self) -> &'static str {
        match self.kind {
            ExportKind::Csv => "csv",
            ExportKind::Json => "json",
            ExportKind::Sql => "sql",
        }
    }

    /// Ask for the file (or the folder for several tables), then export.
    fn save_dialog(&self, name: &str) {
        let ext = self.extension();
        let kind = super::file_dialog::Kind::Export;
        let dialog = super::file_dialog::new(kind)
            .add_filter(trf!("{format} files", format = ext.to_ascii_uppercase()), &[ext])
            .add_filter(tr("All files"), &["*"])
            .set_file_name(format!("{}.{ext}", safe_file_name(name)));
        super::file_dialog::save_file(kind, dialog, Self::finish);
    }

    fn export_one(&self, app: &App, query: &DataQuery, path: &Path) -> Result<usize, String> {
        let db = app.db.as_ref().ok_or(tr("No database opened."))?;
        match self.kind {
            ExportKind::Csv => import_export::export_csv(db, query, path, &self.csv),
            ExportKind::Json => import_export::export_json(db, query, path, self.json_pretty),
            ExportKind::Sql => unreachable!(),
        }
        .map_err(|e| e.to_string())
    }

    fn selected_tables(&self) -> Vec<String> {
        self.tables.iter().filter(|t| t.1).map(|t| t.0.clone()).collect()
    }

    /// The tables chosen for CSV or JSON, with their queries.
    fn table_queries(&self, app: &App) -> Vec<(String, DataQuery)> {
        let Some(db) = app.db.as_ref() else { return Vec::new() };
        self.selected_tables().into_iter().filter_map(|t| db.browse_source(&app.schema, &t).map(|s| (t, DataQuery::new(s)))).collect()
    }

    /// Ask where to export to; the dialog stays open until that is done.
    pub(super) fn start(&self, app: &App) {
        if self.query.is_some() {
            return self.save_dialog(&self.query_name);
        }
        if self.kind == ExportKind::Sql {
            let name = app.db.as_ref().map(|d| d.file_name()).unwrap_or_default();
            return self.save_dialog(name.rsplit_once('.').map(|(a, _)| a).unwrap_or(&name));
        }
        match self.table_queries(app).as_slice() {
            [(name, _)] => self.save_dialog(name),
            _ => {
                let kind = super::file_dialog::Kind::Export;
                super::file_dialog::pick_folder(Some(kind), super::file_dialog::new(kind), Self::finish);
            }
        }
    }

    /// Export to the chosen file or folder and close the dialog, or show the
    /// error in it.
    fn finish(app: &mut App, path: PathBuf) {
        let Some(Dialog::Export(mut export)) = app.dialog.take() else { return };
        match export.run(app, &path) {
            Ok(()) => {
                let t = &mut app.settings.transfer;
                t.export_csv = export.csv;
                t.export_json_pretty = export.json_pretty;
                t.sql_column_names = export.sql.column_names;
                t.sql_multi_row = export.sql.multi_row_insert;
                t.sql_keep_original = export.sql.keep_original;
                t.sql_if_not_exists = export.sql.if_not_exists;
                app.save_settings();
            }
            Err(e) => {
                export.error = Some(e);
                app.dialog = Some(Dialog::Export(export));
            }
        }
    }

    /// Run the export to a file, or to a folder for several tables.
    fn run(&self, app: &mut App, path: &Path) -> Result<(), String> {
        if let Some(query) = &self.query {
            let n = self.export_one(app, query, path)?;
            app.status = trf!("Exported {n} rows to {path}.", n, path = path.display());
            return Ok(());
        }
        if self.kind == ExportKind::Sql {
            let selected = self.selected_tables();
            let db = app.db.as_ref().ok_or(tr("No database opened."))?;
            let mut opts = self.sql.clone();
            if !opts.keep_original {
                opts.normalized = normalized_statements(&app.schema, &selected);
            }
            import_export::export_sql(db, &app.schema, &selected, path, &opts).map_err(|e| e.to_string())?;
            app.status = trf!("Database exported to {path}.", path = path.display());
            return Ok(());
        }
        match self.table_queries(app).as_slice() {
            [(_, q)] => {
                let n = self.export_one(app, q, path)?;
                app.status = trf!("Exported {n} rows to {path}.", n, path = path.display());
            }
            queries => {
                for (name, q) in queries {
                    let file = path.join(format!("{}.{}", safe_file_name(name), self.extension()));
                    self.export_one(app, q, &file)?;
                }
                app.status = trf!("Exported {n} tables to {dir}.", n = queries.len(), dir = path.display());
            }
        }
        Ok(())
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        // The choices of the last export.
        if !self.remembered {
            self.remembered = true;
            let t = &app.settings.transfer;
            self.csv = t.export_csv.clone();
            self.json_pretty = t.export_json_pretty;
            self.sql.column_names = t.sql_column_names;
            self.sql.multi_row_insert = t.sql_multi_row;
            self.sql.keep_original = t.sql_keep_original;
            self.sql.if_not_exists = t.sql_if_not_exists;
        }
        ui.heading(match (self.kind, self.query.is_some()) {
            (_, true) => tr("Export results"),
            (ExportKind::Csv, _) => tr("Save the data in a CSV file"),
            (ExportKind::Json, _) => tr("Save the data in a JSON file"),
            (ExportKind::Sql, _) => tr("Export SQL"),
        });
        if self.query.is_some() {
            ui.horizontal(|ui| {
                ui.label(tr("Format:"));
                ui.radio_value(&mut self.kind, ExportKind::Csv, "CSV");
                ui.radio_value(&mut self.kind, ExportKind::Json, "JSON");
            });
        } else {
            ui.horizontal(|ui| {
                ui.strong(tr("Tables"));
                if ui.small_button(tr("Select All")).clicked() {
                    self.tables.iter_mut().for_each(|t| t.1 = true);
                }
                if ui.small_button(tr("Deselect All")).clicked() {
                    self.tables.iter_mut().for_each(|t| t.1 = false);
                }
            });
            egui::ScrollArea::vertical().id_salt("export_tables").max_height(180.0).show(ui, |ui| {
                for (name, sel) in &mut self.tables {
                    ui.checkbox(sel, name.as_str());
                }
            });
        }
        ui.add_space(4.0);
        match self.kind {
            ExportKind::Csv => {
                egui::Grid::new("export_csv").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label(tr("Column names in first line:"));
                    ui.checkbox(&mut self.csv.header, "");
                    ui.end_row();
                    ui.label(tr("Field separator:"));
                    separator_choice(ui, "export_sep", &mut self.csv.separator, false);
                    ui.end_row();
                    ui.label(tr("Quote character:"));
                    quote_choice(ui, "export_quote", &mut self.csv.quote, false);
                    ui.end_row();
                    // The encoding of the file.
                    ui.label(tr("Encoding:"));
                    egui::ComboBox::from_id_salt("export_encoding").selected_text(self.csv.encoding.label()).show_ui(ui, |ui| {
                        for enc in crate::text_encoding::TextEncoding::all() {
                            ui.selectable_value(&mut self.csv.encoding, enc, enc.label());
                        }
                    });
                    ui.end_row();
                    ui.label(tr("New line characters:"));
                    ui.horizontal(|ui| {
                        let end = &mut self.csv.line_end;
                        for (label, value) in [("LF", "\n"), ("CR+LF", "\r\n"), ("CR", "\r")] {
                            if ui.radio(end == value, label).clicked() {
                                *end = value.into();
                            }
                        }
                        let other = !["\n", "\r\n", "\r"].contains(&end.as_str());
                        if ui.radio(other, tr("Other")).clicked() && !other {
                            *end = "|".into();
                        }
                        if other {
                            // Any text without line breaks (they are the
                            // choices above).
                            ui.add(egui::TextEdit::singleline(end).id_salt("export_line_end").char_limit(16).desired_width(60.0))
                                .on_hover_text(tr("The characters written at the end of each line"));
                            end.retain(|c| c != '\n' && c != '\r');
                        }
                    });
                    ui.end_row();
                });
            }
            ExportKind::Json => {
                ui.checkbox(&mut self.json_pretty, tr("Pretty print"));
            }
            ExportKind::Sql => {
                ui.checkbox(&mut self.sql.column_names, tr("Name the columns in each INSERT"));
                ui.checkbox(&mut self.sql.multi_row_insert, tr("Several rows in each INSERT (VALUES lists)"));
                ui.horizontal(|ui| {
                    ui.label(tr("Export"));
                    ui.radio_value(&mut self.sql.content, DumpContent::SchemaAndData, tr("Everything"));
                    ui.radio_value(&mut self.sql.content, DumpContent::SchemaOnly, tr("Schema only"));
                    ui.radio_value(&mut self.sql.content, DumpContent::DataOnly, tr("Data only"));
                });
                ui.checkbox(&mut self.sql.keep_original, tr("Write CREATE statements as stored"))
                    .on_hover_text(tr("Write the statements as they were written when the objects were created (with comments) instead of in DB Viewer's layout"));
                if ui.checkbox(&mut self.sql.if_not_exists, tr("Leave existing tables in place (CREATE TABLE IF NOT EXISTS)")).changed() && self.sql.if_not_exists {
                    self.sql.drop_tables = false;
                }
                if ui.checkbox(&mut self.sql.drop_tables, tr("Replace existing tables (DROP TABLE before CREATE TABLE)")).changed() && self.sql.drop_tables {
                    self.sql.if_not_exists = false;
                }
            }
        }
        if let Some(e) = &self.error {
            ui.colored_label(ERROR_COLOR, e);
        }
        let any = self.query.is_some() || self.tables.iter().any(|t| t.1);
        let (ok, cancel) = ok_cancel(ui, tr("Save"), any);
        if ok {
            self.error = None;
            self.start(app);
        }
        !cancel
    }
}

// ---------------------------------------------------------------------------
// Insert Values
// ---------------------------------------------------------------------------

/// One field of the Insert Values dialog.
struct InsertField {
    name: String,
    ty: String,
    not_null: bool,
    default: Option<String>,
    /// The entered value; `None` while the field is unchanged, so SQLite
    /// uses the default value (or NULL).
    value: Option<String>,
    /// Set to NULL explicitly.
    null: bool,
    /// Primary key or foreign key column (shown with an icon).
    key: bool,
    foreign_key: bool,
    /// The constraints shown as a tooltip (auto-increment, unique,
    /// check, foreign key and default value).
    tooltip: String,
}

/// The value of a field for the INSERT statement, typed: a
/// number is a number unless the column has text affinity.
fn insert_value(text: &str, ty: &str) -> rusqlite::types::Value {
    let upper = ty.to_ascii_uppercase();
    let text_affinity = !upper.contains("INT") && ["CHAR", "CLOB", "TEXT"].iter().any(|t| upper.contains(t));
    if !text_affinity {
        if let Ok(i) = text.trim().parse::<i64>() {
            return rusqlite::types::Value::Integer(i);
        }
        if let Ok(f) = text.trim().parse::<f64>() && f.is_finite() {
            return rusqlite::types::Value::Real(f);
        }
    }
    rusqlite::types::Value::Text(text.to_owned())
}

/// Insert a record with values for each field (New Record > Insert
/// Values…, the "Add New Record" dialog). Fields that are left unchanged
/// are not inserted, so they get their default value.
pub struct InsertValues {
    schema: String,
    table: String,
    fields: Vec<InsertField>,
    error: Option<String>,
    /// "Are you sure you want to restore all the entered values to their
    /// defaults?" is shown.
    confirm_restore: bool,
}

impl InsertValues {
    pub fn new(table: &SchemaObject, db: Option<&Database>) -> Self {
        let parsed = table.sql.as_deref().and_then(crate::table_def::parse_create_table);
        let foreign_keys = db.and_then(|db| db.foreign_keys(&table.schema, &table.name).ok()).unwrap_or_default();
        let fields = table
            .columns
            .iter()
            // Hidden and generated columns cannot be inserted into.
            .filter(|c| c.hidden == 0)
            .map(|c| {
                let column = parsed.as_ref().and_then(|p| p.columns.iter().find(|pc| pc.name.eq_ignore_ascii_case(&c.name)));
                let find = |pred: &dyn Fn(&ConstraintKind) -> bool| column.and_then(|pc| pc.constraints.iter().find(|k| pred(&k.kind))).map(|k| k.kind.clone());
                let autoincrement = matches!(find(&|k| matches!(k, ConstraintKind::PrimaryKey { .. })), Some(ConstraintKind::PrimaryKey { autoincrement: true }))
                    || parsed.as_ref().is_some_and(|p| p.primary_key.iter().any(|(n, auto)| *auto && n.eq_ignore_ascii_case(&c.name)));
                let foreign_key = match find(&|k| matches!(k, ConstraintKind::References(_))) {
                    Some(ConstraintKind::References(r)) => Some(r),
                    _ => foreign_keys.iter().find(|(from, _, _)| from.eq_ignore_ascii_case(&c.name)).map(|(_, t, to)| match to {
                        Some(to) => format!("{}({})", quote_ident(t), quote_ident(to)),
                        None => quote_ident(t),
                    }),
                };
                let mut tips = Vec::new();
                if autoincrement {
                    tips.push(tr("Auto-increment").to_owned());
                }
                if find(&|k| *k == ConstraintKind::Unique).is_some() {
                    tips.push(tr("Unique constraint").to_owned());
                }
                if let Some(ConstraintKind::Check(check)) = find(&|k| matches!(k, ConstraintKind::Check(_))) {
                    tips.push(trf!("Check constraint: {check}", check));
                }
                if let Some(fk) = &foreign_key {
                    tips.push(trf!("Foreign key: {fk}", fk));
                }
                if let Some(default) = &c.default {
                    tips.push(trf!("Default value: {default}", default));
                }
                InsertField {
                    name: c.name.clone(),
                    ty: c.decl_type.clone(),
                    not_null: c.not_null,
                    default: c.default.clone(),
                    value: None,
                    null: false,
                    key: c.pk > 0,
                    foreign_key: foreign_key.is_some(),
                    tooltip: tips.join("\n"),
                }
            })
            .collect();
        InsertValues { schema: table.schema.clone(), table: table.name.clone(), fields, error: None, confirm_restore: false }
    }

    /// The INSERT statement for executing (with parameters) and for showing
    /// (with the values as SQL literals), and the values. Unchanged fields
    /// are left out, so SQLite uses their default.
    fn statement(&self) -> (String, String, Vec<rusqlite::types::Value>) {
        let mut names = Vec::new();
        let mut values = Vec::new();
        for f in &self.fields {
            let value = match (&f.value, f.null) {
                (_, true) => rusqlite::types::Value::Null,
                (Some(v), false) => insert_value(v, &f.ty),
                (None, false) => continue,
            };
            names.push(quote_ident(&f.name));
            values.push(value);
        }
        let table = format!("{}.{}", quote_ident(&self.schema), quote_ident(&self.table));
        if names.is_empty() {
            let sql = format!("INSERT INTO {table} DEFAULT VALUES");
            return (sql.clone(), sql, values);
        }
        let sql = format!("INSERT INTO {table} ({}) VALUES ({})", names.join(", "), vec!["?"; names.len()].join(", "));
        let literals: Vec<String> = values.iter().map(crate::sql::value_to_sql_literal).collect();
        let shown = format!("INSERT INTO {table}\n({})\nVALUES ({})", names.join(", "), literals.join(", "));
        (sql, shown, values)
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        ui.set_width(ui.available_width().min(640.0));
        ui.heading(tr("Add New Record"));
        ui.label(tr("Type the values of the new row. Bold fields must have a value."));
        let null_text = app.settings.null_text.clone();
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            egui::Grid::new("insert_values").num_columns(4).spacing([10.0, 6.0]).striped(true).show(ui, |ui| {
                ui.strong(tr("Name"));
                ui.strong(tr("Type"));
                ui.strong(tr("Value")).on_hover_text(tr("The values of the new row. Default values that are left unchanged are filled in by the database."));
                ui.strong("NULL");
                ui.end_row();
                for f in &mut self.fields {
                    // NOT NULL fields are bold; keys get an icon.
                    let mark = if f.key { "🔑 " } else if f.foreign_key { "🔗 " } else { "" };
                    let label = RichText::new(format!("{mark}{}", f.name));
                    ui.label(if f.not_null { label.strong() } else { label });
                    let ty = ui.label(RichText::new(&f.ty).weak());
                    if !f.tooltip.is_empty() {
                        ty.on_hover_text(&f.tooltip);
                    }
                    // An unchanged field shows its default value (or NULL) in
                    // italics; typing replaces it.
                    let placeholder = f.default.clone().unwrap_or_else(|| null_text.clone());
                    let mut text = f.value.clone().unwrap_or_default();
                    let mut edit = egui::TextEdit::singleline(&mut text).desired_width(300.0);
                    if f.value.is_none() {
                        edit = edit.hint_text(RichText::new(placeholder).italics());
                    }
                    let resp = ui.add_enabled(!f.null, edit);
                    if resp.changed() {
                        f.value = Some(text);
                    }
                    let resp = if f.tooltip.is_empty() { resp } else { resp.on_hover_text(&f.tooltip) };
                    if resp.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::Delete)) {
                        f.null = true;
                    }
                    resp.context_menu(|ui| {
                        if ui.add(egui::Button::new(tr("Set to NULL")).shortcut_text("Alt+Del")).clicked() {
                            f.null = true;
                        }
                    });
                    ui.checkbox(&mut f.null, "");
                    ui.end_row();
                }
            });
        });
        let (_, shown, _) = self.statement();
        ui.label(tr("SQL statement:"));
        let mut preview = format!("{shown};");
        ui.add(egui::TextEdit::multiline(&mut preview).code_editor().desired_rows(3).desired_width(f32::INFINITY));
        if let Some(e) = &self.error {
            ui.colored_label(ERROR_COLOR, e);
        }
        if self.confirm_restore {
            ui.separator();
            ui.label(tr("Replace all the values you typed with the defaults?"));
            ui.horizontal(|ui| {
                if ui.button(tr("Restore Defaults")).clicked() {
                    for f in &mut self.fields {
                        f.value = None;
                        f.null = false;
                    }
                    self.confirm_restore = false;
                }
                if ui.button(tr("Cancel")).clicked() {
                    self.confirm_restore = false;
                }
            });
            return true;
        }
        ui.add_space(6.0);
        let changed = self.fields.iter().any(|f| f.value.is_some() || f.null);
        if ui.add_enabled(changed, egui::Button::new(tr("Restore Defaults"))).clicked() {
            self.confirm_restore = true;
        }
        let (ok, cancel) = ok_cancel(ui, tr("Save"), true);
        if ok {
            let (sql, _, values) = self.statement();
            // Text that is not a number cannot go into an INTEGER or REAL
            // column (request 5).
            let wrong: Vec<&str> = self
                .fields
                .iter()
                .filter(|f| !f.null && f.value.as_deref().is_some_and(|v| !crate::db::value_fits_column(&f.ty, &insert_value(v, &f.ty))))
                .map(|f| f.name.as_str())
                .collect();
            // An entered empty value in a NOT NULL number or date column.
            let empty: Vec<&str> = self
                .fields
                .iter()
                .filter(|f| {
                    let info = crate::db::ColumnInfo { name: f.name.clone(), decl_type: f.ty.clone(), not_null: f.not_null, default: None, pk: 0, hidden: 0 };
                    !f.null && f.value.as_deref().is_some_and(|v| crate::db::empties_not_null_column(&info, &rusqlite::types::Value::Text(v.to_owned())))
                })
                .map(|f| f.name.as_str())
                .collect();
            if !empty.is_empty() {
                self.error = Some(crate::db::empty_not_null_message(&empty));
                return false;
            }
            if !wrong.is_empty() {
                self.error = Some(crate::db::not_a_number_message(&wrong));
                return false;
            }
            if let Some(db) = app.db.as_mut() {
                db.arm_undo(tr("Insert Values"));
                match db.execute_change(&sql, &values) {
                    Ok(_) => {
                        app.browse.reload(app.db.as_ref(), &app.schema, app.settings.prefetch_size);
                        if let Some(grid) = app.browse.grid.as_mut().filter(|g| g.total_rows > 0) {
                            let last = grid.total_rows - 1;
                            grid.select_cell(last, 0);
                        }
                        app.status = tr("Record inserted.").into();
                        return false;
                    }
                    Err(e) => self.error = Some(trf!("Error adding record. Message from database engine:\n\n{e}", e)),
                }
            }
        }
        !cancel
    }
}

// ---------------------------------------------------------------------------
// Save as View
// ---------------------------------------------------------------------------

/// Save the current Browse Data view (with filters and sort order) or a
/// query result as a view.
pub struct SaveView {
    name: String,
    select: String,
    error: Option<String>,
}

impl SaveView {
    pub fn new(select: String) -> Self {
        SaveView { name: String::new(), select, error: None }
    }

    fn sql(&self) -> String {
        format!("CREATE VIEW {} AS {}", quote_ident(self.name.trim()), self.select)
    }

    fn show(&mut self, app: &mut App, ui: &mut egui::Ui) -> bool {
        ui.set_width(ui.available_width().min(640.0));
        ui.heading(tr("Save as View"));
        ui.horizontal(|ui| {
            ui.label(tr("View name:"));
            ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(260.0));
        });
        ui.label(tr("SQL statement:"));
        let mut preview = format!("{};", self.sql());
        ui.add(egui::TextEdit::multiline(&mut preview).code_editor().desired_rows(4).desired_width(f32::INFINITY));
        let name = self.name.trim();
        let validation = if name.is_empty() {
            Some(tr("Please enter a name for the view.").to_owned())
        } else if app.schema.find(name).is_some() {
            Some(trf!("An object named '{name}' already exists.", name))
        } else {
            None
        };
        if let Some(e) = self.error.as_ref().or(validation.as_ref()) {
            ui.colored_label(ERROR_COLOR, e);
        }
        let (ok, cancel) = ok_cancel(ui, tr("Save"), validation.is_none());
        if ok {
            let sql = self.sql();
            if let Some(db) = app.db.as_mut() {
                db.arm_undo(tr("Save as View"));
                match db.execute_change(&sql, &[]) {
                    Ok(_) => {
                        app.reload_schema();
                        app.status = trf!("View '{name}' created.", name = self.name.trim());
                        return false;
                    }
                    Err(e) => self.error = Some(e.to_string()),
                }
            }
        }
        !cancel
    }
}

// ---------------------------------------------------------------------------
// Preferences and About
// ---------------------------------------------------------------------------

/// The tabs of the Preferences dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PreferencesTab {
    General,
    Database,
    DataBrowser,
    Sql,
    Extensions,
}

/// Edit > Preferences: a copy of the settings that is applied with OK.
pub struct PreferencesDialog {
    settings: Settings,
    tab: PreferencesTab,
    message: Option<String>,
}

impl PreferencesDialog {
    pub fn new(settings: &Settings) -> Self {
        PreferencesDialog { settings: settings.clone(), tab: PreferencesTab::General, message: None }
    }

    /// Show tab number `n` (tests).
    #[cfg(test)]
    pub fn select_tab(&mut self, n: usize) {
        let tabs = [PreferencesTab::General, PreferencesTab::Database, PreferencesTab::DataBrowser, PreferencesTab::Sql, PreferencesTab::Extensions];
        self.tab = tabs[n % tabs.len()];
    }
}

/// An optional colour of the preferences (`None`: the style's colour).
fn pref_color(ui: &mut egui::Ui, color: &mut Option<[u8; 3]>, default: Color32) {
    let mut c = color.map(|[r, g, b]| Color32::from_rgb(r, g, b));
    optional_color(ui, &mut c, default);
    *color = c.map(|c| [c.r(), c.g(), c.b()]);
}

/// A font size where 0 means "the normal size".
fn pref_font_size(ui: &mut egui::Ui, size: &mut f32) {
    ui.horizontal(|ui| {
        let mut custom = *size > 0.0;
        if ui.checkbox(&mut custom, "").changed() {
            *size = if custom { 13.0 } else { 0.0 };
        }
        if custom {
            ui.add(egui::DragValue::new(size).range(6.0..=48.0).suffix(" pt"));
        } else {
            ui.label(RichText::new(tr("Normal size")).weak());
        }
    });
}

/// Preferences > SQL: the colours and font styles of the syntax
/// highlighting, as a table.
fn syntax_highlighting_table(ui: &mut egui::Ui, syntax: &mut crate::config::SyntaxHighlighting) {
    use crate::config::SyntaxItem;
    let visuals = ui.visuals().clone();
    egui::Grid::new("pref_syntax").striped(true).num_columns(5).spacing([12.0, 4.0]).show(ui, |ui| {
        for heading in [tr("Context"), tr("Colour"), tr("Bold"), tr("Italic"), tr("Underline")] {
            ui.strong(heading);
        }
        ui.end_row();
        for item in SyntaxItem::ALL {
            let format = syntax.get_mut(item);
            ui.label(item.label());
            ui.horizontal(|ui| {
                let default = theme::default_syntax_color(item, &visuals);
                let mut c = format.color.map_or(default, |[r, g, b]| Color32::from_rgb(r, g, b));
                if ui.color_edit_button_srgba(&mut c).changed() {
                    format.color = Some([c.r(), c.g(), c.b()]);
                }
                ui.monospace(format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()));
                if format.color.is_some() && ui.small_button("↺").on_hover_text(tr("Use the colour of the application style")).clicked() {
                    format.color = None;
                }
            });
            if item.has_font_style() {
                ui.checkbox(&mut format.bold, "");
                ui.checkbox(&mut format.italic, "");
                ui.checkbox(&mut format.underline, "");
            }
            ui.end_row();
        }
    });
}

fn preferences(app: &mut App, ui: &mut egui::Ui, d: &mut PreferencesDialog) -> bool {
    ui.heading(tr("Preferences"));
    let tabs = [
        (PreferencesTab::General, tr("General").to_owned()),
        (PreferencesTab::Database, tr("Database").to_owned()),
        (PreferencesTab::DataBrowser, tr("Data Browser").to_owned()),
        (PreferencesTab::Sql, tr("SQL").to_owned()),
        (PreferencesTab::Extensions, tr("Extensions").to_owned()),
    ];
    super::tabs::tab_row(ui, &mut d.tab, &tabs);
    ui.separator();
    let s = &mut d.settings;
    let dark = ui.visuals().dark_mode;
    egui::Grid::new(("prefs", d.tab as u8)).num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| match d.tab {
        PreferencesTab::General => {
            ui.label(tr("Default location"));
            ui.vertical(|ui| {
                egui::ComboBox::from_id_salt("pref_location").width(320.0).selected_text(s.default_location.label()).show_ui(ui, |ui| {
                    for l in crate::config::DefaultLocation::ALL {
                        ui.selectable_value(&mut s.default_location, l, l.label());
                    }
                });
                if s.default_location == crate::config::DefaultLocation::Fixed {
                    ui.horizontal(|ui| {
                        let mut text = s.default_location_path.display().to_string();
                        if ui.add(egui::TextEdit::singleline(&mut text).desired_width(260.0)).changed() {
                            s.default_location_path = PathBuf::from(text);
                        }
                        if ui.button("…").on_hover_text(tr("Choose a folder")).clicked() {
                            super::file_dialog::pick_folder(None, rfd::FileDialog::new(), |app, dir| {
                                if let Some(Dialog::Preferences(d)) = &mut app.dialog {
                                    d.settings.default_location_path = dir;
                                }
                            });
                        }
                    });
                }
            });
            ui.end_row();
            ui.label(tr("Language:"));
            let name = |l: Option<Language>| match l {
                None => format!("{} ({})", tr("System"), Language::from_environment().native_name()),
                Some(l) => l.native_name().to_owned(),
            };
            egui::ComboBox::from_id_salt("pref_language").width(200.0).selected_text(name(s.language)).show_ui(ui, |ui| {
                for l in std::iter::once(None).chain(Language::ALL.into_iter().map(Some)) {
                    ui.selectable_value(&mut s.language, l, name(l));
                }
            });
            ui.end_row();
            ui.label(tr("Application style:"));
            let theme_before = s.theme;
            egui::ComboBox::from_id_salt("pref_theme").width(200.0).selected_text(s.theme.label()).show_ui(ui, |ui| {
                for c in [ThemeChoice::FollowDesktop, ThemeChoice::Light, ThemeChoice::Dark] {
                    ui.selectable_value(&mut s.theme, c, c.label());
                }
            });
            // Another style brings its own colours for the data
            // grids and the syntax highlighting.
            if s.theme != theme_before {
                s.cell_colors = Default::default();
                for format in &mut s.syntax.0 {
                    format.color = None;
                }
            }
            ui.end_row();
            ui.label(tr("Zoom:"));
            ui.add(egui::Slider::new(&mut s.zoom, crate::config::ZOOM_RANGE).step_by(0.05).custom_formatter(|v, _| format!("{:.0} %", v * 100.0)));
            ui.end_row();
            for area in crate::config::ToolbarArea::ALL {
                let label = if area == crate::config::ToolbarArea::Main { tr("Toolbar style:") } else { "" };
                ui.label(label);
                ui.horizontal(|ui| {
                    let style = &mut s.toolbar_styles[area.index()];
                    egui::ComboBox::from_id_salt(("pref_toolbar", area.index())).width(230.0).selected_text(style.label()).show_ui(ui, |ui| {
                        for t in crate::config::ToolbarStyle::ALL {
                            ui.selectable_value(style, t, t.label());
                        }
                    });
                    ui.label(area.label());
                });
                ui.end_row();
            }
            ui.label(tr("Max Recent Files:"));
            ui.add(egui::DragValue::new(&mut s.max_recent_files).range(1..=40));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.recent_read_only_shortcuts, tr("Use Ctrl+Shift+1 … 9 to open recent files read-only"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.auto_load_last_db, tr("Open the most recent database when DB Viewer starts"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.prompt_sql_tabs_in_new_project, tr("Ask whether to keep SQL tabs in a new project file"))
                .on_hover_text(tr("Ask whether to save changed SQL tabs that are not linked to a file in a project file when quitting"));
            ui.end_row();
            ui.label(tr("DB file extensions:"));
            ui.add(egui::TextEdit::singleline(&mut s.db_file_extensions).desired_width(300.0))
                .on_hover_text(tr("File name patterns of the Open Database dialog, separated by spaces, e.g. *.db *.sqlite"));
            ui.end_row();
        }
        PreferencesTab::Database => {
            ui.label(tr("Database encoding"));
            egui::ComboBox::from_id_salt("pref_encoding").selected_text(if s.new_db_utf16 { "UTF-16" } else { "UTF-8" }).show_ui(ui, |ui| {
                ui.selectable_value(&mut s.new_db_utf16, false, "UTF-8");
                ui.selectable_value(&mut s.new_db_utf16, true, "UTF-16");
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.foreign_keys_on_open, tr("Foreign keys")).on_hover_text(tr("Turn on foreign key checks when a database is opened"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.ask_collations, tr("Ask before creating unknown collations"))
                .on_hover_text(tr("A database can need a collation function that DB Viewer does not know; it can then be replaced by a simple text comparison"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.schema_remove_line_breaks, tr("Show schema statements on one line"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.refresh_read_only_on_change, tr("When read-only, refresh on changed file"))
                .on_hover_text(tr("Show the data again when another program changes a database that is opened read-only"));
            ui.end_row();
            ui.label(tr("Default field type"));
            egui::ComboBox::from_id_salt("pref_field_type").selected_text(&s.default_field_type).show_ui(ui, |ui| {
                for t in crate::config::FIELD_TYPES {
                    ui.selectable_value(&mut s.default_field_type, t.to_owned(), t);
                }
            });
            ui.end_row();
            ui.label(tr("Font size of the Database Structure tab"));
            pref_font_size(ui, &mut s.structure_font_size);
            ui.end_row();
            ui.label(tr("Prefetch block size:"));
            ui.add(egui::DragValue::new(&mut s.prefetch_size).range(16..=100_000));
            ui.end_row();
            ui.label(tr("SQL run each time a database is opened"));
            ui.add(egui::TextEdit::multiline(&mut s.sql_after_open).code_editor().desired_rows(4).desired_width(360.0));
            ui.end_row();
        }
        PreferencesTab::DataBrowser => {
            ui.label(tr("Font"));
            super::fonts::family_setting(ui, "pref_data_font", &mut s.data_font);
            ui.end_row();
            ui.label(tr("Font size"));
            pref_font_size(ui, &mut s.data_font_size);
            ui.end_row();
            ui.label(tr("Text for NULL values:"));
            ui.add(egui::TextEdit::singleline(&mut s.null_text).desired_width(200.0));
            ui.end_row();
            let text = ui.visuals().text_color();
            let base = ui.visuals().extreme_bg_color;
            for (label, fg, bg, fg_default, bg_default) in [
                (tr("NULL"), &mut s.cell_colors.null_fg, &mut s.cell_colors.null_bg, theme::null_color(dark), theme::null_bg(dark)),
                (tr("Regular"), &mut s.cell_colors.reg_fg, &mut s.cell_colors.reg_bg, text, base),
                (tr("Formatted"), &mut s.cell_colors.formatted_fg, &mut s.cell_colors.formatted_bg, text, base),
                (tr("Binary"), &mut s.cell_colors.bin_fg, &mut s.cell_colors.bin_bg, theme::null_color(dark), base),
            ] {
                ui.label(trf!("{kind}: text / background colour", kind = label));
                ui.horizontal(|ui| {
                    pref_color(ui, fg, fg_default);
                    pref_color(ui, bg, bg_default);
                });
                ui.end_row();
            }
            ui.label(tr("Most characters shown per cell"));
            ui.add(egui::DragValue::new(&mut s.symbol_limit).range(1..=1000)).on_hover_text(tr("Most characters shown in a cell of the grid"));
            ui.end_row();
            ui.label(tr("Row limit for auto-completion and selection totals"));
            ui.add(egui::DragValue::new(&mut s.complete_threshold).range(0..=10_000_000));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.show_images_in_cell, tr("Draw images inside cells"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.cell_word_wrap, tr("Wrap long text in cells")).on_hover_text(tr("Long text in a cell continues on the next line."));
            ui.end_row();
            ui.label(tr("Delay time (ms)"));
            ui.add(egui::DragValue::new(&mut s.filter_delay_ms).range(0..=10_000)).on_hover_text(tr("Time after the last key press before a filter is applied"));
            ui.end_row();
            ui.label(tr("Escape character"));
            ui.add(egui::TextEdit::singleline(&mut s.filter_escape).char_limit(1).desired_width(30.0))
                .on_hover_text(tr("Write it before an operator character to search for that character, e.g. \\=1"));
            ui.end_row();
        }
        PreferencesTab::Sql => {
            ui.label(tr("Syntax highlighting"));
            syntax_highlighting_table(ui, &mut s.syntax);
            ui.end_row();
            ui.label(tr("SQL editor font"));
            super::fonts::family_setting(ui, "pref_editor_font", &mut s.editor_font);
            ui.end_row();
            ui.label(tr("SQL editor font size:"));
            ui.add(egui::DragValue::new(&mut s.editor_font_size).range(6.0..=48.0));
            ui.end_row();
            ui.label(tr("Results font size"));
            pref_font_size(ui, &mut s.results_font_size);
            ui.end_row();
            ui.label(tr("Tab size"));
            ui.add(egui::DragValue::new(&mut s.tab_size).range(1..=16));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.indent_with_tabs, tr("Indent with tab characters")).on_hover_text(tr("When off, the Tab key inserts spaces up to the next tab stop"));
            ui.end_row();
            ui.label(tr("Wrap lines"));
            egui::ComboBox::from_id_salt("pref_wrap").width(220.0).selected_text(s.wrap_lines.label()).show_ui(ui, |ui| {
                for w in crate::config::WrapLines::ALL {
                    ui.selectable_value(&mut s.wrap_lines, w, w.label());
                }
            });
            ui.end_row();
            ui.label(tr("Quotes for identifiers"));
            egui::ComboBox::from_id_salt("pref_quotes").width(360.0).selected_text(s.identifier_quotes.label()).show_ui(ui, |ui| {
                for q in crate::config::IdentifierQuotes::ALL {
                    ui.selectable_value(&mut s.identifier_quotes, q, q.label());
                }
            })
            .response
            .on_hover_text(tr("The quotes that auto-completion writes around names that need them"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.auto_completion, tr("Code completion"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.keywords_upper, tr("Write SQL keywords in capitals"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.error_indicators, tr("Error indicators")).on_hover_text(tr("Underline the part of the SQL that caused an error"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.horizontal_tiling, tr("Horizontal tiling")).on_hover_text(tr("Show the editor and the results side by side"));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.close_button_on_tabs, tr("Show a close button on each tab"));
            ui.end_row();
        }
        PreferencesTab::Extensions => {
            ui.label("");
            ui.checkbox(&mut s.disable_regex, tr("Turn off the REGEXP function"))
                .on_hover_text(tr("Do not provide the REGEXP function (also used by /pattern/ filters). Takes effect when a database is opened."));
            ui.end_row();
            ui.label("");
            ui.label(RichText::new(tr("Loading other extensions is not supported for security reasons.")).weak());
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button(tr("Restore Defaults")).clicked() {
            let recent = std::mem::take(&mut d.settings.recent_files);
            d.settings = Settings { recent_files: recent, ..Settings::default() };
        }
        if ui.button(tr("Clear recent files list")).clicked() {
            d.settings.recent_files.clear();
        }
        if ui.button(tr("Export Settings…")).on_hover_text(tr("Save these settings to a file")).clicked() {
            let kind = super::file_dialog::Kind::Settings;
            let dialog = super::file_dialog::new(kind).add_filter(tr("Settings files"), &["conf"]).set_file_name("db_viewer_settings.conf");
            super::file_dialog::save_file(kind, dialog, |app, path| {
                if let Some(Dialog::Preferences(d)) = &mut app.dialog {
                    d.message = Some(match d.settings.export_to(&path) {
                        Ok(()) => trf!("Settings exported to {path}.", path = path.display()),
                        Err(e) => e.to_string(),
                    });
                }
            });
        }
        if ui.button(tr("Import Settings…")).on_hover_text(tr("Read settings from a file written by Export Settings or from an INI settings file")).clicked() {
            let kind = super::file_dialog::Kind::Settings;
            let dialog = super::file_dialog::new(kind)
                .add_filter(tr("Settings files"), &["conf"])
                .add_filter(tr("Initialization File (*.ini)"), &["ini"])
                .add_filter(tr("All files"), &["*"]);
            super::file_dialog::pick_file(kind, dialog, |app, path| {
                let Some(Dialog::Preferences(d)) = &mut app.dialog else { return };
                match Settings::import_from(&path, &d.settings) {
                    Ok(imported) => {
                        let recent = std::mem::take(&mut d.settings.recent_files);
                        d.settings = Settings { recent_files: recent, ..imported };
                        d.message = Some(tr("Settings imported. Press OK to use them.").into());
                    }
                    Err(e) => d.message = Some(e),
                }
            });
        }
    });
    if let Some(m) = &d.message {
        ui.label(RichText::new(m).weak());
    }
    let (ok, cancel) = ok_cancel(ui, tr("OK"), true);
    if ok {
        let prefetch_changed = app.settings.prefetch_size != d.settings.prefetch_size;
        app.settings = d.settings.clone();
        crate::i18n::set_language(app.settings.effective_language());
        theme::apply(ui.ctx(), &app.settings);
        super::file_dialog::configure(&app.settings);
        crate::sql::set_filter_escape(&app.settings.filter_escape);
        // Restore Defaults and Import Settings change this too.
        app.docks.set_no_wrap(!app.settings.editor_word_wrap);
        app.save_settings();
        // Re-create grids so the new prefetch size is used.
        if prefetch_changed && let Some(name) = app.browse.table.clone() {
            app.browse.set_table(app.db.as_ref(), &app.schema, &name, app.settings.prefetch_size);
        }
        return false;
    }
    !cancel
}

fn about(ui: &mut egui::Ui) -> bool {
    ui.vertical_centered(|ui| {
        ui.heading(super::APP_NAME);
        ui.label(trf!("Version {version}", version = env!("CARGO_PKG_VERSION")));
        ui.add_space(6.0);
        ui.label(tr("View, create and edit SQLite databases."));
        ui.label(tr("Written in Rust."));
        ui.add_space(6.0);
        ui.label(trf!("SQLite version {version}", version = crate::db::Database::sqlite_version()));
        ui.label(tr("Built with egui/eframe and rusqlite."));
        ui.add_space(6.0);
        if ui.link(super::REPOSITORY_URL).clicked() {
            // A failure is not worth a message box inside the About dialog.
            let _ = super::open_url(super::REPOSITORY_URL);
        }
        ui.label(tr("Licensed under the MIT license."));
    });
    ui.add_space(6.0);
    let close = ui.vertical_centered(|ui| ui.button(tr("Close")).clicked()).inner;
    !(close || ui.input(|i| i.key_pressed(egui::Key::Escape)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn field(name: &str, ty: &str) -> FieldDef {
        FieldDef { name: name.into(), ty: ty.into(), ..Default::default() }
    }

    /// Names are kept exactly, also with spaces at the ends: OK without changes renames nothing, a rebuild neither.
    #[test]
    fn names_with_spaces_are_kept() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE \" t \" (\" a \" INTEGER, b TEXT); INSERT INTO \" t \" VALUES (1, 'x');").unwrap();
        let names = |db: &Database| {
            let schema = db.schema().unwrap();
            let t = schema.table(" t ").expect("table keeps its name");
            t.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
        };
        let schema = db.schema().unwrap();
        TableEditor::modify(schema.table(" t ").unwrap()).apply_for_test(&mut db).unwrap();
        assert_eq!(names(&db), [" a ", "b"]);
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table(" t ").unwrap());
        ed.fields[1].ty = "VARCHAR(5)".into();
        ed.apply_for_test(&mut db).unwrap();
        assert_eq!(names(&db), [" a ", "b"], "after a rebuild");
    }

    /// Removing a column takes it out of key, unique and foreign key
    /// constraints; a CHECK that uses it is reported.
    #[test]
    fn remove_column_used_by_constraints() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE s(foo TEXT UNIQUE, bar TEXT, baz, FOREIGN KEY(bar) REFERENCES s(foo), UNIQUE(bar, baz), CHECK(length(baz) > 0)); INSERT INTO s VALUES ('a', 'a', 'b');").unwrap();
        let remove = |ed: &mut TableEditor, i: usize| {
            let f = ed.fields.remove(i);
            ed.remove_from_constraints(&f.name);
            ed.removed.push(f.original.unwrap());
        };
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("s").unwrap());
        remove(&mut ed, 1);
        ed.apply_for_test(&mut db).unwrap();
        let sql: String = db.connection().query_row("SELECT sql FROM sqlite_master WHERE name = 's'", [], |r| r.get(0)).unwrap();
        assert!(!sql.contains("FOREIGN KEY") && sql.contains("UNIQUE(\"baz\")") || sql.contains("UNIQUE(baz)"), "{sql}");
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("s").unwrap());
        remove(&mut ed, 1);
        let err = ed.validate().unwrap_err();
        assert!(err.contains("CHECK"), "{err}");
    }

    /// A new NOT NULL field without a default: works on an empty table,
    /// and a table with rows gets a clear message.
    #[test]
    fn new_not_null_field() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE e(a); CREATE TABLE r(a); INSERT INTO r VALUES (1);").unwrap();
        for (t, ok) in [("e", true), ("r", false)] {
            let schema = db.schema().unwrap();
            let mut ed = TableEditor::modify(schema.table(t).unwrap());
            ed.add_field();
            let n = ed.fields.len() - 1;
            ed.fields[n].not_null = true;
            let result = ed.apply_for_test(&mut db);
            assert_eq!(result.is_ok(), ok, "{t}: {result:?}");
            if !ok {
                assert!(result.unwrap_err().contains("1 row(s)"));
            }
        }
    }

    /// Changing only the case of the table name works.
    #[test]
    fn rename_table_case_only() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE r (a); CREATE VIEW v AS SELECT a FROM r;").unwrap();
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("r").unwrap());
        ed.name = "R".into();
        ed.apply_for_test(&mut db).unwrap();
        let names: Vec<String> = db.connection().prepare("SELECT name FROM sqlite_master WHERE type = 'table'").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(names, ["R"]);
        let view: String = db.connection().query_row("SELECT sql FROM sqlite_master WHERE name = 'v'", [], |r| r.get(0)).unwrap();
        assert!(view.contains("\"R\""), "{view}");
    }

    #[test]
    fn create_table_sql_runs() {
        let mut ed = TableEditor::new_table();
        ed.name = "my \"table\"".into();
        ed.fields = vec![
            FieldDef { pk: true, ai: true, not_null: true, ..field("id", "INTEGER") },
            FieldDef { default: "hello world".into(), unique: true, ..field("name", "TEXT") },
            FieldDef { default: "0".into(), check: "qty >= 0".into(), ..field("qty", "INTEGER") },
            FieldDef { collate: "NOCASE".into(), default: "CURRENT_TIMESTAMP".into(), ..field("created", "TEXT") },
        ];
        assert!(ed.validate().is_ok());
        let sql = ed.create_sql();
        assert!(sql.contains("PRIMARY KEY(\"id\" AUTOINCREMENT)"));
        assert!(sql.contains("DEFAULT 'hello world'"));
        let mut db = Database::open_in_memory().unwrap();
        db.execute_change(&sql, &[]).unwrap();
        db.connection().execute("INSERT INTO \"my \"\"table\"\"\"(qty) VALUES (1)", []).unwrap();
        let name: String = db.connection().query_row("SELECT name FROM \"my \"\"table\"\"\"", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "hello world");
        assert!(db.connection().execute("INSERT INTO \"my \"\"table\"\"\"(qty) VALUES (-1)", []).is_err());
    }

    #[test]
    fn modify_index() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t (a TEXT, b TEXT, c TEXT); CREATE UNIQUE INDEX i ON t (c DESC, a, lower(b)) WHERE a > 1;").unwrap();
        let schema = db.schema().unwrap();
        let ed = IndexEditor::modify(&schema, schema.find("i").unwrap()).unwrap();
        assert_eq!(ed.name, "i");
        assert!(ed.unique);
        assert_eq!(ed.partial, "a > 1");
        assert_eq!(ed.sql().unwrap(), "CREATE UNIQUE INDEX \"i\" ON \"t\" (\n\t\"c\" DESC,\n\t\"a\" ASC,\n\tlower(b) ASC\n) WHERE a > 1");
        // An expression before a column keeps its place.
        db.connection().execute_batch("CREATE INDEX j ON t (lower(a), b);").unwrap();
        let schema = db.schema().unwrap();
        let ed = IndexEditor::modify(&schema, schema.find("j").unwrap()).unwrap();
        assert_eq!(ed.sql().unwrap(), "CREATE INDEX \"j\" ON \"t\" (\n\tlower(a) ASC,\n\t\"b\" ASC\n)");
    }

    /// Export SQL without original statements writes normalized CREATE
    /// statements that create the same tables and indices.
    #[test]
    fn export_sql_normalized_statements() {
        let schema_sql = "CREATE TABLE p (id INTEGER PRIMARY KEY AUTOINCREMENT, -- the key\n name TEXT NOT NULL DEFAULT 'x' COLLATE NOCASE UNIQUE);
            CREATE TABLE c (k TEXT, pid INTEGER REFERENCES p(id) ON DELETE CASCADE, qty REAL CHECK (qty >= 0), twice GENERATED ALWAYS AS (qty * 2), PRIMARY KEY (k, pid)) WITHOUT ROWID;
            CREATE INDEX ci ON c (lower(k), qty DESC) WHERE qty > 1;
            CREATE VIEW v AS SELECT * FROM p;
            CREATE TRIGGER tr AFTER INSERT ON p BEGIN SELECT 1; END;
            INSERT INTO p (name) VALUES ('a');";
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch(schema_sql).unwrap();
        let schema = db.schema().unwrap();
        let tables = vec!["c".to_owned(), "p".to_owned()];
        let mut opts = SqlDumpOptions { normalized: normalized_statements(&schema, &tables), ..Default::default() };
        assert_eq!(opts.normalized.len(), 3);
        let dir = crate::test_dir("export_normalized");
        let path = dir.join("dump.sql");
        import_export::export_sql(&db, &schema, &tables, &path, &opts).unwrap();
        let dump = std::fs::read_to_string(&path).unwrap();
        assert!(!dump.contains("-- the key"), "{dump}");
        assert!(dump.contains("CREATE TABLE \"p\" (\n"), "{dump}");
        let copy = Database::open_in_memory().unwrap();
        copy.connection().execute_batch(&dump).unwrap();
        let describe = |db: &Database| -> Vec<String> {
            let mut out = Vec::new();
            for pragma in ["table_xinfo", "foreign_key_list", "index_xinfo"] {
                let kind = if pragma == "index_xinfo" { "index" } else { "table" };
                let q = format!("SELECT m.name, x.* FROM sqlite_master m, pragma_{pragma}(m.name) x WHERE m.type = '{kind}' AND m.name NOT LIKE 'sqlite_%' ORDER BY 1, 2");
                let mut stmt = db.connection().prepare(&q).unwrap();
                let n = stmt.column_count();
                let rows = stmt.query_map([], |r| Ok((0..n).map(|i| format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap())).collect::<Vec<_>>().join("|")));
                out.extend(rows.unwrap().map(Result::unwrap));
            }
            out
        };
        assert_eq!(describe(&db), describe(&copy));
        let partial: String = copy.connection().query_row("SELECT sql FROM sqlite_master WHERE name = 'ci'", [], |r| r.get(0)).unwrap();
        assert!(partial.ends_with("WHERE qty > 1"), "{partial}");
        // With the original statements the comment stays.
        opts.keep_original = true;
        import_export::export_sql(&db, &schema, &tables, &path, &opts).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("-- the key"));
        std::fs::remove_dir_all(dir).ok();
    }

    /// Custom display formats must compile and return one column.
    #[test]
    fn custom_format_checked_in_database() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t (price REAL)").unwrap();
        let source = crate::db::qualified("main", "t");
        assert!(check_custom_format_in_db(&db, "round(price, 1)", &source).is_ok());
        assert!(check_custom_format_in_db(&db, "round(price), upper(price)", &source).unwrap_err().contains("returned 2"));
        assert!(check_custom_format_in_db(&db, "nosuchfunction(price)", &source).unwrap_err().contains("nosuchfunction"));
    }

    #[test]
    fn several_csv_files() {
        let dir = crate::test_dir("several_csv");
        let paths: Vec<PathBuf> = ["a.csv", "b.csv"].iter().map(|n| dir.join(n)).collect();
        let mut d = ImportCsv::new_many(paths.clone()).unwrap();
        assert_eq!(d.files.len(), 2);
        assert_eq!(d.table_for(&paths[1]), "b");
        d.set_table("all");
        assert_eq!(d.table_for(&paths[1]), "all");
        assert!(ImportCsv::new_many(Vec::new()).is_none());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn index_with_expression_columns() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t (a TEXT, b TEXT);").unwrap();
        let schema = db.schema().unwrap();
        let mut ed = IndexEditor::new(&schema, Some("t"));
        ed.name = "i".into();
        ed.items[1].selected = true;
        ed.items.push(IndexItem { text: "lower(a)".into(), expression: true, selected: true, desc: true });
        let sql = ed.sql().unwrap();
        assert_eq!(sql, "CREATE INDEX \"i\" ON \"t\" (\n\t\"b\" ASC,\n\tlower(a) DESC\n)");
        db.connection().execute_batch(&sql).unwrap();
        ed.items[2].text = "a); DROP TABLE t; --".into();
        assert!(ed.sql().is_err());
    }

    #[test]
    fn validation_rejects_bad_input() {
        let mut ed = TableEditor::new_table();
        ed.name = "t".into();
        ed.fields = vec![field("a", "TEXT); DROP TABLE x; --")];
        assert!(ed.validate().is_err());
        ed.fields = vec![FieldDef { ai: true, pk: true, ..field("a", "TEXT") }];
        assert!(ed.validate().is_err());
        ed.fields = vec![field("a", "TEXT"), field("A", "TEXT")];
        assert!(ed.validate().is_err());
        ed.fields = vec![FieldDef { check: "1); DROP TABLE t; --".into(), ..field("a", "TEXT") }];
        assert!(ed.validate().is_err());
    }

    #[test]
    fn modify_table_alters() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t(a INTEGER PRIMARY KEY, b TEXT, c TEXT); INSERT INTO t VALUES (1,'x','y');").unwrap();
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("t").unwrap());
        ed.name = "t2".into();
        ed.fields[1].name = "b_renamed".into();
        let removed = ed.fields.remove(2);
        ed.removed.push(removed.original.unwrap());
        ed.fields.push(FieldDef { default: "5".into(), ..field("d", "INTEGER") });
        let stmts = ed.alter_statements();
        assert_eq!(stmts.len(), 4);
        db.atomic(|db| stmts.iter().try_for_each(|s| db.execute_change(s, &[]).map(|_| ()))).unwrap();
        let schema = db.schema().unwrap();
        let cols: Vec<String> = schema.table("t2").unwrap().columns.iter().map(|c| c.name.clone()).collect();
        assert_eq!(cols, vec!["a", "b_renamed", "d"]);

        // A failing statement rolls back the whole modification.
        let bad = ["ALTER TABLE t2 RENAME TO t3".to_owned(), "ALTER TABLE nope ADD COLUMN x".to_owned()];
        assert!(db.atomic(|db| bad.iter().try_for_each(|s| db.execute_change(s, &[]).map(|_| ()))).is_err());
        assert!(db.schema().unwrap().table("t2").is_some());
    }

    #[test]
    fn modify_table_rebuilds_and_keeps_constraints() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch(
                "CREATE TABLE customers (id INTEGER PRIMARY KEY);
                 INSERT INTO customers VALUES (1);
                 CREATE TABLE items (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    qty INT CHECK (qty >= 0),
                    name TEXT NOT NULL ON CONFLICT REPLACE DEFAULT 'none',
                    customer INTEGER REFERENCES customers(id) ON DELETE CASCADE,
                    total INT GENERATED ALWAYS AS (qty * 2) STORED,
                    obsolete TEXT,
                    UNIQUE (qty, name)
                 );
                 INSERT INTO items (qty, name, customer, obsolete) VALUES (3, 'a', 1, 'x'), (5, 'b', 1, 'y');
                 CREATE INDEX items_qty ON items(qty);
                 CREATE INDEX items_obsolete ON items(obsolete);",
            )
            .unwrap();
        db.write_changes().unwrap();
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("items").unwrap());
        assert!(ed.parsed.is_some());
        assert!(!ed.needs_rebuild());
        let names: Vec<&str> = ed.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["id", "qty", "name", "customer", "total", "obsolete"]);
        assert!(ed.fields[0].pk && ed.fields[0].ai && ed.fields[4].generated);
        assert_eq!(ed.fields[3].fk, "customers(id) ON DELETE CASCADE");

        // Rename qty (used by a CHECK, an index and a table constraint),
        // change the type of customer, move name to the end, remove a field
        // and add a NOT NULL field with a default.
        ed.fields[1].name = "quantity".into();
        ed.fields[3].ty = "BIGINT".into();
        let name = ed.fields.remove(2);
        ed.fields.push(name);
        let obsolete = ed.fields.remove(4);
        ed.removed.push(obsolete.original.unwrap());
        ed.fields.push(FieldDef { not_null: true, default: "1".into(), ..field("added", "INTEGER") });
        assert!(ed.validate().is_ok(), "{:?}", ed.validate());
        assert!(ed.needs_rebuild());
        db.arm_undo("Modify Table");
        let dropped = ed.apply_to(&mut db).unwrap();
        assert_eq!(dropped, ["items_obsolete"]);

        let schema = db.schema().unwrap();
        let sql = schema.table("items").unwrap().sql.clone().unwrap();
        // SQLite's RENAME COLUMN quotes the renamed identifier.
        for part in ["CHECK (\"quantity\" >= 0)", "NOT NULL ON CONFLICT REPLACE DEFAULT 'none'", "REFERENCES customers(id) ON DELETE CASCADE",
                     "GENERATED ALWAYS AS (\"quantity\" * 2) STORED", "UNIQUE (\"quantity\", name)", "\"customer\" BIGINT", "PRIMARY KEY(\"id\" AUTOINCREMENT)"] {
            assert!(sql.contains(part), "missing {part} in:\n{sql}");
        }
        assert!(!sql.contains("obsolete"));
        assert!(schema.find("items_qty").is_some(), "the index on the renamed column is kept");
        let cols: Vec<String> = schema.table("items").unwrap().columns.iter().map(|c| c.name.clone()).collect();
        assert_eq!(cols, ["id", "quantity", "customer", "total", "name", "added"]);
        let rows: Vec<(i64, i64, String, i64, i64)> = db
            .connection()
            .prepare("SELECT id, quantity, name, total, added FROM items ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(rows, [(1, 3, "a".into(), 6, 1), (2, 5, "b".into(), 10, 1)]);
        // AUTOINCREMENT still works and the whole change can be undone.
        assert_eq!(db.undo().unwrap(), "Modify Table");
        assert!(db.schema().unwrap().find("items_obsolete").is_some());
    }

    #[test]
    fn table_constraints_can_be_edited() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch("CREATE TABLE p (id INTEGER PRIMARY KEY, k TEXT UNIQUE); INSERT INTO p VALUES (2, 'x'); CREATE TABLE r (a INTEGER, b INTEGER, CONSTRAINT u UNIQUE (a, b) ON CONFLICT IGNORE); INSERT INTO r VALUES (1, 2);")
            .unwrap();
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("r").unwrap());
        assert_eq!(ed.constraints.len(), 1);
        let u = &ed.constraints[0];
        assert_eq!((u.kind, u.parts.name.as_str(), u.parts.columns.as_str(), u.parts.on_conflict.as_str()), (Some(TableConstraintKind::Unique), "u", "a, b", "IGNORE"));
        assert!(!ed.needs_rebuild());
        // Replace the unique constraint with a check and a foreign key.
        ed.constraints.clear();
        let mut check = ConstraintRow::new(TableConstraintKind::Check);
        check.parts.check = "a < b".into();
        ed.constraints.push(check);
        let mut fk = ConstraintRow::new(TableConstraintKind::ForeignKey);
        fk.parts.columns = toggle_column("", "b");
        fk.parts.ref_table = "p".into();
        fk.parts.clause = "ON DELETE CASCADE".into();
        ed.constraints.push(fk);
        assert!(ed.needs_rebuild());
        assert_eq!(ed.constraints[1].sql(), "FOREIGN KEY(\"b\") REFERENCES \"p\" ON DELETE CASCADE");
        ed.apply_to(&mut db).unwrap();
        let sql = db.schema().unwrap().table("r").unwrap().sql.clone().unwrap();
        assert!(sql.contains("CHECK(a < b)") && sql.contains("REFERENCES \"p\"") && !sql.contains("UNIQUE"), "{sql}");
        assert!(db.connection().execute("INSERT INTO r VALUES (5, 1)", []).is_err());

        // Unchanged constraints are written back exactly as they were.
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("r").unwrap());
        ed.strict = true;
        assert!(ed.needs_rebuild());
        assert!(ed.preview().contains("\tCHECK(a < b),\n\tFOREIGN KEY(\"b\") REFERENCES \"p\" ON DELETE CASCADE\n"), "{}", ed.preview());

        // A new table gets its constraints too; empty ones are rejected.
        let mut ed = TableEditor::new_table();
        ed.name = "n".into();
        ed.fields = vec![field("x", "INTEGER"), field("y", "INTEGER")];
        let mut pk = ConstraintRow::new(TableConstraintKind::PrimaryKey);
        pk.parts.columns = "x, y DESC".into();
        pk.parts.on_conflict = "REPLACE".into();
        ed.constraints.push(pk);
        assert!(ed.create_sql().ends_with("\tPRIMARY KEY(x, y DESC) ON CONFLICT REPLACE\n)"), "{}", ed.create_sql());
        assert!(ed.validate().is_ok());
        ed.fields[0].pk = true;
        assert!(ed.validate().is_err(), "two primary keys");
        ed.fields[0].pk = false;
        ed.constraints.push(ConstraintRow::new(TableConstraintKind::Unique));
        assert_eq!(ed.validate().unwrap_err(), "Index Constraints: constraint 2 has no columns.");
        ed.constraints[1].parts.columns = "x); DROP TABLE r; --".into();
        assert!(ed.validate().is_err());
    }

    /// Modify Table of a table that others reference while Foreign Keys are
    /// on: the rebuild runs with Foreign Keys off, so ON DELETE CASCADE does
    /// not delete the child rows, and a change that would break the
    /// references is rolled back.
    #[test]
    fn modify_referenced_table_with_foreign_keys_on() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch(
                "PRAGMA foreign_keys = 1;
                 CREATE TABLE parent (id INTEGER PRIMARY KEY, name TEXT);
                 CREATE TABLE child (p INTEGER REFERENCES parent(id) ON DELETE CASCADE);
                 INSERT INTO parent VALUES (1, 'a'); INSERT INTO child VALUES (1);",
            )
            .unwrap();
        // A pending change is written first.
        db.execute_change("INSERT INTO parent VALUES (2, 'b')", &[]).unwrap();
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("parent").unwrap());
        ed.fields[1].ty = "BLOB".into();
        assert!(ed.needs_foreign_keys_off(&db));
        db.with_foreign_keys_off(|db| ed.apply_to(db).map_err(DbError::from)).unwrap();
        let count = |db: &Database, sql: &str| db.connection().query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM child"), 1, "child rows are kept");
        assert_eq!(count(&db, "SELECT count(*) FROM parent"), 2);
        assert_eq!(count(&db, "PRAGMA foreign_keys"), 1, "Foreign Keys are on again");
        assert!(!db.is_dirty(), "the result is written");
        assert!(db.schema().unwrap().table("parent").unwrap().sql.as_deref().unwrap().contains("BLOB"));

        // Removing the key's NOCASE collation, so that the child row 'A' no
        // longer matches 'a', is refused and leaves the table as it was.
        db.connection()
            .execute_batch("CREATE TABLE p2 (code TEXT PRIMARY KEY COLLATE NOCASE); CREATE TABLE c2 (x REFERENCES p2(code)); INSERT INTO p2 VALUES ('a'); INSERT INTO c2 VALUES ('A');")
            .unwrap();
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("p2").unwrap());
        ed.fields[0].collate.clear();
        let err = db.with_foreign_keys_off(|db| ed.apply_to(db).map_err(DbError::from)).unwrap_err();
        assert!(err.0.contains("foreign keys"), "{err}");
        assert!(db.schema().unwrap().table("p2").unwrap().sql.as_deref().unwrap().contains("NOCASE"));
        assert_eq!(count(&db, "PRAGMA foreign_keys"), 1);
    }

    #[test]
    fn primary_key_on_conflict() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE c (id INTEGER PRIMARY KEY ON CONFLICT REPLACE, v TEXT); INSERT INTO c VALUES (1, 'a');").unwrap();
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("c").unwrap());
        assert_eq!(ed.pk_conflict, "REPLACE");
        assert!(!ed.needs_rebuild());
        // A rebuild keeps the conflict clause of a column primary key.
        ed.fields[1].ty = "BLOB".into();
        ed.apply_to(&mut db).unwrap();
        db.connection().execute("INSERT INTO c VALUES (1, 'b')", []).unwrap();
        let v: String = db.connection().query_row("SELECT v FROM c", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "b");
        // Changing it rebuilds the table.
        let schema = db.schema().unwrap();
        let mut ed = TableEditor::modify(schema.table("c").unwrap());
        assert_eq!(ed.pk_conflict, "REPLACE");
        ed.pk_conflict = "IGNORE".into();
        assert!(ed.needs_rebuild());
        ed.apply_to(&mut db).unwrap();
        db.connection().execute("INSERT INTO c VALUES (1, 'c')", []).unwrap();
        let v: String = db.connection().query_row("SELECT v FROM c", [], |r| r.get(0)).unwrap();
        assert_eq!(v, "b");
    }

    #[test]
    fn column_lists() {
        assert_eq!(toggle_column("a, \"b c\" DESC", "B C"), "a");
        assert_eq!(toggle_column("a", "b"), "a, \"b\"");
        assert!(list_has_column("x, [y] ASC", "y"));
        assert!(!list_has_column("x, yy", "y"));
        assert_eq!(toggle_column("", "a"), "\"a\"");
        assert_eq!(split_list("a, lower(b, c) DESC,, \"x,y\""), ["a", "lower(b, c) DESC", "\"x,y\""]);
        assert_eq!(toggle_column("lower(b, c), a", "a"), "lower(b, c)");
    }

    #[test]
    fn insert_values_statement() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE iv (a INTEGER, b TEXT DEFAULT 'd', c TEXT, g INT GENERATED ALWAYS AS (a * 2))").unwrap();
        let schema = db.schema().unwrap();
        let mut d = InsertValues::new(schema.table("iv").unwrap(), Some(&db));
        assert_eq!(d.fields.len(), 3, "generated columns are left out");
        assert_eq!(d.fields[1].tooltip, "Default value: 'd'");
        assert_eq!(d.statement().1, "INSERT INTO \"main\".\"iv\" DEFAULT VALUES", "unchanged fields are left out");
        d.fields[0].value = Some("21".into());
        d.fields[2].null = true;
        let (sql, shown, values) = d.statement();
        assert_eq!(sql, "INSERT INTO \"main\".\"iv\" (\"a\", \"c\") VALUES (?, ?)");
        assert_eq!(shown, "INSERT INTO \"main\".\"iv\"\n(\"a\", \"c\")\nVALUES (21, NULL)");
        db.execute_change(&sql, &values).unwrap();
        let row: (i64, String, Option<String>, i64) = db.connection().query_row("SELECT a, b, c, g FROM iv", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!(row, (21, "d".into(), None, 42));
    }

    #[test]
    fn index_sql() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t(a, b);").unwrap();
        let schema = db.schema().unwrap();
        let mut ed = IndexEditor::new(&schema, Some("t"));
        assert!(ed.sql().is_err());
        ed.name = "idx".into();
        ed.items[1].selected = true;
        ed.items[1].desc = true;
        ed.partial = "b IS NOT NULL".into();
        let sql = ed.sql().unwrap();
        assert!(sql.contains("\"b\" DESC") && sql.contains("WHERE b IS NOT NULL"));
        db.execute_change(&sql, &[]).unwrap();
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(safe_file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_file_name("..."), "table");
        assert_eq!(safe_file_name("my table"), "my table");
        assert!(!safe_file_name("a/b\\c\0d").contains(['/', '\\', '\0']));
    }

    #[test]
    fn defaults_are_quoted() {
        assert_eq!(format_default("12.5"), "12.5");
        assert_eq!(format_default("abc"), "'abc'");
        assert_eq!(format_default("it's"), "'it''s'");
        assert_eq!(format_default("current_timestamp"), "current_timestamp");
        assert_eq!(format_default("(1+2)"), "(1+2)");
    }

    // -- Regression tests ----------------------------------------------------

    fn editor_for(db: &Database, table: &str) -> TableEditor {
        TableEditor::modify(db.schema().unwrap().table(table).unwrap())
    }

    fn table_sql(db: &Database, table: &str) -> String {
        db.connection().query_row("SELECT sql FROM sqlite_master WHERE name = ?1", [table], |r| r.get(0)).unwrap()
    }

    fn count(db: &Database, sql: &str) -> i64 {
        db.connection().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// AUTOINCREMENT switched off and on again in
    /// Modify Table (also in WAL mode); PK and AI together.
    #[test]
    fn autoincrement_on_and_off() {
        let dir = crate::test_dir("autoincrement");
        let mut db = Database::create(&dir.join("ai.db")).unwrap();
        db.connection().execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT, a); INSERT INTO t(a) VALUES ('x');").unwrap();
        let mut ed = editor_for(&db, "t");
        assert!(ed.fields[0].ai);
        ed.fields[0].ai = false;
        assert!(ed.needs_rebuild());
        ed.apply_to(&mut db).unwrap();
        db.write_changes().unwrap();
        assert!(!table_sql(&db, "t").contains("AUTOINCREMENT"), "{}", table_sql(&db, "t"));
        let mut ed = editor_for(&db, "t");
        ed.fields[0].ai = true;
        ed.validate().unwrap();
        ed.apply_to(&mut db).unwrap();
        db.write_changes().unwrap();
        assert!(table_sql(&db, "t").contains("AUTOINCREMENT"));
        assert_eq!(count(&db, "SELECT count(*) FROM t WHERE a = 'x'"), 1);
        // Without the primary key, AUTOINCREMENT is refused with a message.
        let mut ed = editor_for(&db, "t");
        ed.fields[0].pk = false;
        assert!(ed.validate().is_err());
        drop(db);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Adding a primary key to a table with data; renaming the table and its key column (also only in
    /// case) in one go.
    #[test]
    fn primary_keys_and_renames() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t(id INTEGER, a TEXT); INSERT INTO t VALUES (1, 'x'), (2, 'y');").unwrap();
        let mut ed = editor_for(&db, "t");
        ed.fields[0].pk = true;
        ed.apply_to(&mut db).unwrap();
        assert!(table_sql(&db, "t").contains("PRIMARY KEY(\"id\")"));
        assert_eq!(count(&db, "SELECT count(*) FROM t"), 2);
        let mut ed = editor_for(&db, "t");
        ed.name = "items".into();
        ed.fields[0].name = "item_id".into();
        ed.fields[1].name = "A".into();
        ed.fields[1].ty = "VARCHAR".into();
        ed.apply_to(&mut db).unwrap();
        let schema = db.schema().unwrap();
        let cols: Vec<&str> = schema.table("items").unwrap().columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(cols, ["item_id", "A"]);
        assert!(table_sql(&db, "items").contains("PRIMARY KEY(\"item_id\")"));
        assert_eq!(count(&db, "SELECT count(*) FROM items WHERE A IN ('x', 'y')"), 2);
    }

    /// Tables with several foreign keys: changing
    /// one keeps the others on their columns, and none is doubled.
    #[test]
    fn several_foreign_keys() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch(
                "CREATE TABLE p(id INTEGER PRIMARY KEY); CREATE TABLE q(id INTEGER PRIMARY KEY);
                 CREATE TABLE c(a INTEGER REFERENCES p(id), b INTEGER, x TEXT, FOREIGN KEY(b) REFERENCES q(id));",
            )
            .unwrap();
        let mut ed = editor_for(&db, "c");
        assert_eq!(ed.fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["a", "b", "x"], "the FOREIGN KEY constraint is no column");
        ed.fields[0].fk = "p(id) ON DELETE CASCADE".into();
        ed.fields[2].ty = "INTEGER".into();
        ed.apply_to(&mut db).unwrap();
        let fks: Vec<(String, String, String)> = db
            .connection()
            .prepare("SELECT \"from\", \"table\", on_delete FROM pragma_foreign_key_list('c') ORDER BY \"from\"")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(fks, [("a".into(), "p".into(), "CASCADE".into()), ("b".into(), "q".into(), "NO ACTION".into())]);
    }

    /// Foreign keys made in Create Table, in the
    /// Fields tab and in the Foreign Keys tab.
    #[test]
    fn foreign_keys_in_create_table() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE p(id INTEGER PRIMARY KEY, code TEXT UNIQUE);").unwrap();
        let mut ed = TableEditor::new_table();
        ed.name = "c".into();
        ed.fields = vec![FieldDef { fk: "p(id)".into(), ..field("pid", "INTEGER") }, field("code", "TEXT")];
        let mut row = ConstraintRow::new(TableConstraintKind::ForeignKey);
        row.parts.columns = "\"code\"".into();
        row.parts.ref_table = "p".into();
        row.parts.ref_columns = "\"code\"".into();
        ed.constraints.push(row);
        ed.validate().unwrap();
        ed.apply_to(&mut db).unwrap();
        assert_eq!(count(&db, "SELECT count(*) FROM pragma_foreign_key_list('c')"), 2);
    }

    /// Check constraints can be changed and
    /// removed; several defaults; constraint names that are
    /// also column names.
    #[test]
    fn check_constraints_and_defaults() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch("CREATE TABLE t(a INT DEFAULT 1, b TEXT DEFAULT 'x', c REAL DEFAULT 2.5, CONSTRAINT a CHECK (a > 0), CONSTRAINT b CHECK (b <> ''));")
            .unwrap();
        let mut ed = editor_for(&db, "t");
        assert_eq!(ed.fields.len(), 3, "constraint names are not taken for columns");
        assert_eq!(ed.constraints.len(), 2);
        ed.constraints[0].parts.check = "a > 10".into();
        ed.constraints.remove(1);
        ed.fields[2].ty = "NUMERIC".into();
        ed.apply_to(&mut db).unwrap();
        let sql = table_sql(&db, "t");
        assert!(sql.contains("CHECK(a > 10)") && !sql.contains("b <> ''"), "{sql}");
        db.execute_change("INSERT INTO t DEFAULT VALUES", &[]).unwrap_err();
        db.execute_change("INSERT INTO t(a) VALUES (11)", &[]).unwrap();
        let row: (String, f64) = db.connection().query_row("SELECT b, c FROM t", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(row, ("x".into(), 2.5));
    }

    /// NOT NULL fields get a default that suits their type, and a new NOT
    /// NULL field without a default is refused.
    #[test]
    fn not_null_fields_need_a_default() {
        for (ty, default) in [("INTEGER", "0"), ("NUMERIC", "0"), ("REAL", "0"), ("TEXT", "''"), ("VARCHAR(20)", "''"), ("BLOB", "X''"), ("", "X''"), ("DATE", "CURRENT_DATE"), ("DATETIME", "CURRENT_TIMESTAMP"), ("TIME", "CURRENT_TIME")] {
            assert_eq!(not_null_default(ty), default, "{ty:?}");
            assert_eq!(format_default(default), default, "used as written");
        }
        let mut db = Database::open_in_memory().unwrap();
        let mut ed = TableEditor::new_table();
        ed.name = "t".into();
        ed.fields = vec![FieldDef { not_null: true, ..field("n", "NUMERIC") }];
        assert!(ed.validate().unwrap_err().contains("default"));
        for (f, ty) in [("n", "NUMERIC"), ("b", "BLOB"), ("d", "DATE"), ("s", "TEXT")] {
            ed.fields.retain(|x| x.name != f);
            ed.fields.push(FieldDef { not_null: true, default: not_null_default(ty).into(), ..field(f, ty) });
        }
        ed.validate().unwrap();
        ed.apply_to(&mut db).unwrap();
        db.execute_change("INSERT INTO t DEFAULT VALUES", &[]).unwrap();
        let row: (i64, Vec<u8>, String, String) = db.connection().query_row("SELECT n, b, d, s FROM t", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!((row.0, row.1.len(), row.2.len(), row.3.as_str()), (0, 0, 10, ""));
        // A table that already has NOT NULL fields without a default can
        // still be changed.
        db.connection().execute_batch("CREATE TABLE old(a INTEGER NOT NULL, b TEXT);").unwrap();
        let mut ed = editor_for(&db, "old");
        ed.name = "renamed".into();
        ed.validate().unwrap();
    }
}
