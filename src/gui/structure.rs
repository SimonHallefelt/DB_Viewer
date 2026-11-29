//! "Database Structure" tab: a tree of all tables, indices, views and
//! triggers with their columns and CREATE statements.

use crate::i18n::tr;
use crate::trf;
use super::icons::{self, Icon};
use super::{dialogs, App, Confirm};
use crate::db::{ObjectKind, Schema, SchemaObject};
use eframe::egui::{self, RichText, Sense};
use egui_extras::{Column, TableBuilder};
use std::collections::HashSet;

#[derive(Default)]
pub struct StructureState {
    /// Groups (schema, kind) and attached databases (schema, `None`) the
    /// user collapsed; they are expanded by default.
    collapsed_groups: HashSet<(String, Option<ObjectKind>)>,
    /// Objects the user expanded to show their columns.
    expanded: HashSet<String>,
    /// Selected object (kind, name).
    pub selected: Option<(ObjectKind, String)>,
    /// Text typed into the tree's filter box (matches object and column
    /// names, ignoring case).
    pub filter: String,
    /// Show the number of rows of each table and view (Tools > Show Row Counts).
    pub show_row_counts: bool,
    /// Cached row counts by qualified object name, filled while
    /// `show_row_counts` is on.
    pub row_counts: std::collections::HashMap<String, String>,
    /// `Database::generation` the row counts were computed for.
    counts_generation: u64,
    /// Show the CREATE statements without line breaks (Preferences).
    pub remove_line_breaks: bool,
    /// The items selected with Ctrl+click (for copying or dragging several
    /// names at once).
    multi: Vec<TreeTarget>,
    /// Clipboard/Drop Options of the DB Schema dock.
    pub drop_kind: DropKind,
    pub drop_qualified: bool,
    pub drop_enquoted: bool,
    /// The context menu was opened on the Schema column: Copy copies the
    /// CREATE statement (and a table's rows).
    menu_on_schema: bool,
}

impl StructureState {
    /// A fresh state for another database that keeps the user's options.
    pub fn keeping_options(old: &StructureState) -> Self {
        StructureState {
            show_row_counts: old.show_row_counts,
            drop_kind: old.drop_kind,
            drop_qualified: old.drop_qualified,
            drop_enquoted: old.drop_enquoted,
            ..Default::default()
        }
    }

    pub fn selected_table(&self, schema: &Schema) -> Option<String> {
        match &self.selected {
            Some((ObjectKind::Table, name)) if schema.table(name).is_some() => Some(name.clone()),
            _ => None,
        }
    }
}

/// One visible line of the tree.
pub(super) struct TreeRow {
    depth: usize,
    expandable: bool,
    expanded: bool,
    name: String,
    type_text: String,
    schema_text: String,
    full_sql: String,
    target: TreeTarget,
}

impl TreeRow {
    /// Tests: the row is the node of the attached database `name`.
    #[cfg(test)]
    pub(super) fn is_database(&self, name: &str) -> bool {
        matches!(&self.target, TreeTarget::Database(n) if n == name)
    }
}

#[derive(Clone, PartialEq, Eq)]
enum TreeTarget {
    /// An attached database (by schema name).
    Database(String),
    /// The group of one kind of object in a database.
    Group(String, ObjectKind),
    /// The "Browsables" and "All" groups of the DB Schema dock.
    TopGroup(&'static str),
    /// An object, by kind and qualified name.
    Object(ObjectKind, String),
    /// A column: the qualified name of its table or view, and its name.
    Column(String, String),
}

/// What dragging or copying an item of the schema tree produces
/// (Clipboard/Drop Options of the DB Schema dock).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DropKind {
    /// `SELECT * FROM table;` or `SELECT column FROM table;`
    #[default]
    Select,
    /// `INSERT INTO table DEFAULT VALUES;` or with the column.
    Insert,
    /// Only the name.
    Names,
}

/// SQL text dragged from the schema tree (an egui drag-and-drop payload);
/// the SQL editor inserts it where it is dropped.
pub struct SqlDrop(pub String);

/// The name of an object or column for dropping or copying.
fn drop_name(schema: &str, object: &str, field: Option<&str>, qualified: bool, enquoted: bool) -> String {
    let q = |n: &str| if enquoted { crate::sql::quote_ident(n) } else { n.to_owned() };
    let mut parts = Vec::new();
    if qualified && schema != "main" {
        parts.push(q(schema));
    }
    if field.is_none() || qualified {
        parts.push(q(object));
    }
    if let Some(f) = field {
        parts.push(q(f));
    }
    parts.join(".")
}

/// The text for dragging or copying several tree items (Ctrl+click): the
/// columns of one table become one statement (`SELECT a, b FROM t;`),
/// anything else a list of names.
fn drop_text_many(schema: &Schema, targets: &[TreeTarget], options: &StructureState) -> Option<String> {
    let enquoted = options.drop_enquoted;
    let q = |n: &str| if enquoted { crate::sql::quote_ident(n) } else { n.to_owned() };
    let tables: Vec<&String> = targets.iter().filter_map(|t| if let TreeTarget::Column(table, _) = t { Some(table) } else { None }).collect();
    if tables.len() == targets.len() && tables.windows(2).all(|w| w[0] == w[1]) {
        let obj = schema.find(tables[0])?;
        let table = drop_name(&obj.schema, &obj.name, None, options.drop_qualified || obj.schema != "main", enquoted);
        let columns: Vec<&String> = targets.iter().filter_map(|t| if let TreeTarget::Column(_, c) = t { Some(c) } else { None }).collect();
        let names: Vec<String> = columns.iter().map(|c| drop_name(&obj.schema, &obj.name, Some(c), options.drop_qualified, enquoted)).collect();
        return Some(match options.drop_kind {
            DropKind::Select => format!("SELECT {} FROM {table};", names.join(", ")),
            DropKind::Insert => format!("INSERT INTO {table} ({}) VALUES ({});", names.join(", "), columns.iter().map(|c| format!("?{c}")).collect::<Vec<_>>().join(", ")),
            DropKind::Names => names.join(", "),
        });
    }
    let names: Vec<String> = targets
        .iter()
        .filter_map(|t| match t {
            TreeTarget::Object(_, n) => schema.find(n).map(|o| drop_name(&o.schema, &o.name, None, options.drop_qualified, enquoted)),
            TreeTarget::Column(_, c) => Some(q(c)),
            _ => None,
        })
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

/// The text for dragging or copying a tree item with the drop options.
fn drop_text(schema: &Schema, target: &TreeTarget, options: &StructureState) -> Option<String> {
    let split = |qualified_name: &str| -> Option<(String, String)> {
        let obj = schema.find(qualified_name)?;
        Some((obj.schema.clone(), obj.name.clone()))
    };
    let (qualified, enquoted) = (options.drop_qualified, options.drop_enquoted);
    match target {
        TreeTarget::Database(name) => Some(if enquoted { crate::sql::quote_ident(name) } else { name.clone() }),
        TreeTarget::Object(kind, name) => {
            let (db, obj) = split(name)?;
            let table = drop_name(&db, &obj, None, qualified || db != "main", enquoted);
            Some(match (kind, options.drop_kind) {
                (ObjectKind::Table, DropKind::Select) => format!("SELECT * FROM {table};"),
                (ObjectKind::Table, DropKind::Insert) => format!("INSERT INTO {table} DEFAULT VALUES;"),
                _ => drop_name(&db, &obj, None, qualified, enquoted),
            })
        }
        TreeTarget::Column(table_name, column) => {
            let (db, obj) = split(table_name)?;
            let table = drop_name(&db, &obj, None, qualified || db != "main", enquoted);
            let field = drop_name(&db, &obj, Some(column), qualified, enquoted);
            Some(match options.drop_kind {
                DropKind::Select => format!("SELECT {field} FROM {table};"),
                DropKind::Insert => format!("INSERT INTO {table} ({field}) VALUES (?{column});"),
                DropKind::Names => field,
            })
        }
        TreeTarget::Group(..) | TreeTarget::TopGroup(_) => None,
    }
}

/// The text for copying or dragging an item by its Schema column:
/// the CREATE statement as shown and, for a table, an INSERT statement for
/// each row with the values as SQL literals.
fn schema_column_text(db: Option<&crate::db::Database>, obj: &SchemaObject, shown_sql: &str) -> String {
    let mut text = format!("{shown_sql};\n");
    let Some(db) = db.filter(|_| obj.kind == ObjectKind::Table) else { return text };
    let table = format!("{}.{}", crate::sql::quote_ident(&obj.schema), crate::sql::quote_ident(&obj.name));
    let rows = (|| -> rusqlite::Result<Vec<String>> {
        let mut stmt = db.connection().prepare(&format!("SELECT * FROM {table}"))?;
        let n = stmt.column_count();
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let values: Vec<String> = (0..n).map(|i| row.get::<_, rusqlite::types::Value>(i).map(|v| crate::sql::value_to_sql_literal(&v))).collect::<rusqlite::Result<_>>()?;
            out.push(format!("INSERT INTO {table} VALUES({});\n", values.join(",")));
        }
        Ok(out)
    })();
    // The data is left out when it cannot be read completely.
    if let Ok(rows) = rows {
        text.extend(rows);
    }
    text
}

pub(super) fn tree_rows(schema: &Schema, state: &StructureState, with_schema_text: bool) -> Vec<TreeRow> {
    let mut rows = Vec::new();
    // The DB Schema dock (without the schema column) has two top
    // groups: "Browsables" (all tables and views) and "All".
    let top = usize::from(!with_schema_text);
    if !with_schema_text {
        let filter = state.filter.trim().to_lowercase();
        let browsables: Vec<_> = schema.browsable().filter(|o| filter.is_empty() || o.name.to_lowercase().contains(&filter)).collect();
        let expanded = !state.collapsed_groups.contains(&(String::new(), Some(ObjectKind::View)));
        rows.push(TreeRow {
            depth: 0,
            expandable: !browsables.is_empty(),
            expanded,
            name: format!("{} ({})", tr("Browsables"), browsables.len()),
            type_text: String::new(),
            schema_text: String::new(),
            full_sql: String::new(),
            target: TreeTarget::TopGroup("browsables"),
        });
        if expanded {
            for obj in browsables {
                rows.push(TreeRow {
                    depth: 1,
                    expandable: false,
                    expanded: false,
                    name: obj.qualified_name(),
                    type_text: String::new(),
                    schema_text: String::new(),
                    full_sql: obj.sql.clone().unwrap_or_default(),
                    target: TreeTarget::Object(obj.kind, obj.qualified_name()),
                });
            }
        }
        let all_expanded = !state.collapsed_groups.contains(&(String::new(), None));
        rows.push(TreeRow {
            depth: 0,
            expandable: true,
            expanded: all_expanded,
            name: tr("All").into(),
            type_text: String::new(),
            schema_text: String::new(),
            full_sql: String::new(),
            target: TreeTarget::TopGroup("all"),
        });
        if !all_expanded {
            return rows;
        }
    }
    // The main database at the top level; attached databases
    // below it, each as a node of its own.
    push_database_rows(&mut rows, "main", &schema.objects, top, state, with_schema_text);
    for db in &schema.attached {
        let key = (db.name.clone(), None);
        let expanded = !state.collapsed_groups.contains(&key);
        rows.push(TreeRow {
            depth: top,
            expandable: true,
            expanded,
            name: db.name.clone(),
            type_text: if db.name == "temp" { tr("temporary").into() } else { tr("attached").into() },
            schema_text: if with_schema_text { db.file.clone() } else { String::new() },
            full_sql: db.file.clone(),
            target: TreeTarget::Database(db.name.clone()),
        });
        if expanded {
            push_database_rows(&mut rows, &db.name, &db.objects, top + 1, state, with_schema_text);
        }
    }
    rows
}

/// The groups, objects and columns of one database.
fn push_database_rows(rows: &mut Vec<TreeRow>, db: &str, all: &[SchemaObject], depth: usize, state: &StructureState, with_schema_text: bool) {
    let filter = state.filter.trim().to_lowercase();
    let matches = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
    for kind in ObjectKind::ALL {
        // With a filter, keep objects whose name matches or that have a
        // matching column (those are expanded to show the matching columns).
        let objects: Vec<_> = all
            .iter()
            .filter(|o| o.kind == kind)
            .filter(|o| matches(&o.name) || o.columns.iter().any(|c| matches(&c.name)))
            .collect();
        let group_expanded = !state.collapsed_groups.contains(&(db.to_owned(), Some(kind)));
        rows.push(TreeRow {
            depth,
            expandable: !objects.is_empty(),
            expanded: group_expanded,
            name: format!("{} ({})", tr(kind.plural_label()), objects.len()),
            type_text: String::new(),
            schema_text: String::new(),
            full_sql: String::new(),
            target: TreeTarget::Group(db.to_owned(), kind),
        });
        if !group_expanded {
            continue;
        }
        for obj in objects {
            let qualified = obj.qualified_name();
            let key = format!("{:?}:{}", kind, qualified);
            let name_matches = matches(&obj.name);
            // Objects shown only because of a column are always expanded.
            let expanded = state.expanded.contains(&key) || !name_matches;
            let count = if state.show_row_counts { state.row_counts.get(&qualified) } else { None };
            let sql = obj.sql.clone().unwrap_or_default();
            rows.push(TreeRow {
                depth: depth + 1,
                expandable: !obj.columns.is_empty(),
                expanded,
                name: match count {
                    Some(n) => trf!("{name} ({n} rows)", name = obj.name, n),
                    None => obj.name.clone(),
                },
                type_text: match kind {
                    ObjectKind::Index | ObjectKind::Trigger => trf!("on {table}", table = obj.table),
                    _ => String::new(),
                },
                schema_text: match (with_schema_text, state.remove_line_breaks) {
                    (false, _) => String::new(),
                    (true, true) => obj.sql_one_line(),
                    (true, false) => sql.clone(),
                },
                full_sql: sql,
                target: TreeTarget::Object(kind, qualified.clone()),
            });
            if expanded {
                for col in obj.columns.iter().filter(|c| name_matches || matches(&c.name)) {
                    let mut def = format!("{} {}", crate::sql::quote_ident(&col.name), col.decl_type);
                    if col.not_null {
                        def.push_str(" NOT NULL");
                    }
                    if let Some(d) = &col.default {
                        def.push_str(&format!(" DEFAULT {d}"));
                    }
                    rows.push(TreeRow {
                        depth: depth + 2,
                        expandable: false,
                        expanded: false,
                        name: col.name.clone(),
                        type_text: col.decl_type.clone(),
                        schema_text: if with_schema_text { def.trim_end().to_owned() } else { String::new() },
                        full_sql: String::new(),
                        target: TreeTarget::Column(qualified.clone(), col.name.clone()),
                    });
                }
            }
        }
    }
}

pub(super) fn kind_icon(kind: ObjectKind) -> Icon {
    match kind {
        ObjectKind::Table => Icon::Table,
        ObjectKind::View => Icon::View,
        ObjectKind::Index => Icon::Index,
        ObjectKind::Trigger => Icon::Trigger,
    }
}

/// Draw the schema tree. Used by the tab and (compact) by the DB Schema dock.
/// Returns an object that was double-clicked.
pub(super) fn tree(app: &mut App, ui: &mut egui::Ui, id: &str, compact: bool) -> Option<(ObjectKind, String)> {
    // The filter box with its ✖ inside, like the other filter boxes,
    // exactly as wide as the space (a wider box would widen the dock panel
    // on every frame; the desired width includes the margins).
    let width = ui.available_width().max(40.0);
    super::grid::clearable(ui, &mut app.structure.filter, tr("Clear the filter"), |e| e.id_salt((id, "filter")).hint_text(tr("Filter tables and columns")).desired_width(width));
    if app.structure.show_row_counts {
        refresh_row_counts(app);
    }
    app.structure.remove_line_breaks = app.settings.schema_remove_line_breaks;
    super::theme::set_font_size(ui, app.settings.structure_font_size);
    let rows = tree_rows(&app.schema, &app.structure, !compact);
    let writable = app.is_writable();
    let mut toggle_group: Option<(String, Option<ObjectKind>)> = None;
    let mut toggle_object: Option<String> = None;
    let mut multi_click: Option<(TreeTarget, bool)> = None;
    let mut select: Option<(ObjectKind, String)> = None;
    let mut activate: Option<(ObjectKind, String)> = None;
    let mut action: Option<ContextAction> = None;
    let row_height = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
    let selected = app.structure.selected.clone();

    let mut builder = TableBuilder::new(ui)
        .id_salt(id)
        .striped(true)
        .resizable(true)
        .sense(Sense::click_and_drag())
        .auto_shrink(false)
        .max_scroll_height(f32::INFINITY)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(if compact { 200.0 } else { 260.0 }).at_least(80.0).clip(true));
    builder = if compact {
        builder.column(Column::remainder().clip(true))
    } else {
        builder
            .column(Column::initial(140.0).at_least(40.0).clip(true))
            .column(Column::remainder().clip(true))
    };
    builder
        .header(row_height, |mut header| {
            header.col(|ui| {
                ui.strong(tr("Name"));
            });
            header.col(|ui| {
                ui.strong(tr("Type"));
            });
            if !compact {
                header.col(|ui| {
                    ui.strong(tr("Schema"));
                });
            }
        })
        .body(|body| {
            body.rows(row_height, rows.len(), |mut row| {
                let r = &rows[row.index()];
                let is_selected = matches!((&r.target, &selected), (TreeTarget::Object(k, n), Some((sk, sn))) if k == sk && n == sn)
                    || (app.structure.multi.len() > 1 && app.structure.multi.contains(&r.target));
                row.set_selected(is_selected);
                let (_, name_resp) = row.col(|ui| {
                    ui.add_space(r.depth as f32 * 16.0);
                    // A fixed-width slot keeps names aligned whether or not a row has an arrow.
                    let (arrow_rect, _) = ui.allocate_exact_size(egui::vec2(16.0, row_height), Sense::hover());
                    if r.expandable {
                        let arrow = if r.expanded { "⏷" } else { "⏵" };
                        ui.painter().text(
                            arrow_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            arrow,
                            egui::TextStyle::Body.resolve(ui.style()),
                            ui.visuals().weak_text_color(),
                        );
                    }
                    let label = match &r.target {
                        TreeTarget::Database(_) => {
                            ui.add(icons::image(ui.ctx(), Icon::Database));
                            RichText::new(&r.name).strong()
                        }
                        TreeTarget::Group(_, k) => {
                            ui.add(icons::image(ui.ctx(), kind_icon(*k)));
                            RichText::new(&r.name).strong()
                        }
                        TreeTarget::TopGroup(key) => {
                            ui.add(icons::image(ui.ctx(), if *key == "all" { Icon::Database } else { Icon::View }));
                            RichText::new(&r.name).strong()
                        }
                        TreeTarget::Object(k, _) => {
                            ui.add(icons::image(ui.ctx(), kind_icon(*k)));
                            RichText::new(&r.name)
                        }
                        TreeTarget::Column(..) => RichText::new(&r.name),
                    };
                    ui.add(egui::Label::new(label).truncate().selectable(false));
                });
                let (_, type_resp) = row.col(|ui| {
                    ui.add(egui::Label::new(&r.type_text).truncate().selectable(false));
                });
                let schema_resp = if !compact {
                    let (_, resp) = row.col(|ui| {
                        ui.add(egui::Label::new(RichText::new(&r.schema_text).monospace()).truncate().selectable(false));
                    });
                    let resp = if r.full_sql.is_empty() { resp } else { resp.on_hover_text(RichText::new(&r.full_sql).monospace()) };
                    Some(resp)
                } else {
                    None
                };
                // Dragging or copying by the Schema column gives the CREATE
                // statement (and a table's rows) instead of the drop options.
                let schema_text = |app: &App| match &r.target {
                    TreeTarget::Object(_, n) => app.schema.find(n).map(|obj| schema_column_text(app.db.as_ref(), obj, if r.schema_text.is_empty() { &r.full_sql } else { &r.schema_text })),
                    _ => None,
                };
                let schema_drag = schema_resp.as_ref().filter(|s| s.drag_started()).and_then(|_| schema_text(app));
                let on_schema = schema_resp.as_ref().is_some_and(egui::Response::secondary_clicked);
                let resp = match schema_resp {
                    Some(s) => name_resp.union(type_resp).union(s),
                    None => name_resp.union(type_resp),
                };
                if resp.secondary_clicked() {
                    app.structure.menu_on_schema = on_schema;
                }
                // Clicking anywhere on a row selects it and expands or collapses it.
                // A double-click toggles twice, so it leaves the row as it was.
                let ctrl = resp.ctx.input(|i| i.modifiers.command);
                if resp.clicked() && matches!(r.target, TreeTarget::Object(..) | TreeTarget::Column(..)) {
                    // Ctrl+click adds or removes an item of a multiple selection.
                    multi_click = Some((r.target.clone(), ctrl));
                }
                if resp.clicked() && !ctrl {
                    match &r.target {
                        TreeTarget::Database(db) => toggle_group = Some((db.clone(), None)),
                        TreeTarget::Group(db, k) => toggle_group = Some((db.clone(), Some(*k))),
                        TreeTarget::TopGroup(key) => toggle_group = Some((String::new(), (*key == "browsables").then_some(ObjectKind::View))),
                        TreeTarget::Object(k, n) => {
                            select = Some((*k, n.clone()));
                            if r.expandable {
                                toggle_object = Some(format!("{k:?}:{n}"));
                            }
                        }
                        TreeTarget::Column(..) => {}
                    }
                }
                // Drag the item into the SQL editor (or copy it).
                let in_multi = app.structure.multi.len() > 1 && app.structure.multi.contains(&r.target);
                let drop = if in_multi { drop_text_many(&app.schema, &app.structure.multi, &app.structure) } else { drop_text(&app.schema, &r.target, &app.structure) };
                if let Some(text) = schema_drag.as_ref().or(drop.as_ref()) {
                    if resp.drag_started() {
                        resp.dnd_set_drag_payload(SqlDrop(text.clone()));
                    }
                }
                if resp.double_clicked() {
                    if let TreeTarget::Object(k, n) = &r.target {
                        activate = Some((*k, n.clone()));
                    }
                }
                if let TreeTarget::Database(db) = &r.target {
                    if db != "temp" {
                        resp.context_menu(|ui| {
                            if ui.button(tr("Detach Database")).on_hover_text(tr("Detach this database (DETACH DATABASE)")).clicked() {
                                action = Some(ContextAction::Detach(db.clone()));
                            }
                        });
                    }
                }
                if let TreeTarget::Column(..) = &r.target {
                    resp.context_menu(|ui| {
                        if ui.add_enabled(drop.is_some(), egui::Button::new(tr("Copy"))).clicked() {
                            ui.ctx().copy_text(drop.clone().unwrap_or_default());
                        }
                        drop_options_menu(&mut app.structure, ui);
                    });
                }
                if let TreeTarget::Object(kind, name) = &r.target {
                    resp.context_menu(|ui| {
                        if matches!(kind, ObjectKind::Table | ObjectKind::View) && ui.button(tr("Browse Table")).clicked() {
                            action = Some(ContextAction::Browse(name.clone()));
                        }
                        let (modifiable, deletable) = (can_modify(&app.schema, name), can_delete(&app.schema, name));
                        if ui.add_enabled(writable && modifiable, egui::Button::new(format!("{}…", modify_title(*kind)))).internal_note_unless(modifiable).clicked() {
                            action = Some(ContextAction::Modify(*kind, name.clone()));
                        }
                        if ui.add_enabled(writable && deletable, egui::Button::new(format!("{}…", super::delete_title(*kind)))).internal_note_unless(deletable).clicked() {
                            action = Some(ContextAction::Delete(*kind, name.clone()));
                        }
                        if matches!(kind, ObjectKind::Table | ObjectKind::View) && ui.button(tr("Export as CSV file…")).clicked() {
                            action = Some(ContextAction::ExportCsv(name.clone()));
                        }
                        ui.separator();
                        if app.structure.menu_on_schema {
                            if ui.button(tr("Copy")).on_hover_text(tr("Copy the CREATE statement and, for a table, INSERT statements with its data")).clicked() {
                                ui.ctx().copy_text(schema_text(app).unwrap_or_default());
                            }
                        } else if ui.add_enabled(drop.is_some(), egui::Button::new(tr("Copy"))).on_hover_text(tr("Copy as set in Clipboard/Drop Options")).clicked() {
                            ui.ctx().copy_text(drop.clone().unwrap_or_default());
                        }
                        if ui.button(tr("Copy Name")).clicked() {
                            ui.ctx().copy_text(name.clone());
                        }
                        if ui.button(tr("Copy Create statement")).clicked() {
                            // All selected objects, each statement with its ";"
                            // on its own line.
                            let text = if in_multi {
                                app.structure
                                    .multi
                                    .iter()
                                    .filter_map(|t| if let TreeTarget::Object(_, n) = t { app.schema.find(n).and_then(|o| o.sql.clone()) } else { None })
                                    .map(|sql| crate::import_export::terminated(&sql))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            } else {
                                crate::import_export::terminated(&r.full_sql)
                            };
                            ui.ctx().copy_text(text);
                        }
                        drop_options_menu(&mut app.structure, ui);
                    });
                }
            });
        });

    if let Some((target, ctrl)) = multi_click {
        let multi = &mut app.structure.multi;
        if !ctrl {
            *multi = vec![target];
        } else if let Some(p) = multi.iter().position(|t| *t == target) {
            multi.remove(p);
        } else {
            multi.push(target);
        }
    }
    if let Some(k) = toggle_group {
        if !app.structure.collapsed_groups.remove(&k) {
            app.structure.collapsed_groups.insert(k);
        }
    }
    if let Some(key) = toggle_object {
        if !app.structure.expanded.remove(&key) {
            app.structure.expanded.insert(key);
        }
    }
    if let Some(s) = select {
        app.structure.selected = Some(s);
    }
    if let Some(a) = action {
        match a {
            ContextAction::Browse(n) => app.browse_table(&n),
            ContextAction::Modify(k, n) => modify_object(app, k, &n),
            ContextAction::Delete(k, n) => app.confirm = Some(Confirm::DeleteObject(k, n)),
            ContextAction::Detach(db) => app.detach_database(&db),
            ContextAction::ExportCsv(n) => {
                app.dialog = Some(dialogs::Dialog::Export(dialogs::Export::new(dialogs::ExportKind::Csv, &app.schema, Some(&n))));
            }
        }
    }
    activate
}

/// Count the rows of the tables and views that are not counted yet.
fn refresh_row_counts(app: &mut App) {
    let Some(db) = app.db.as_ref() else { return };
    if db.generation() != app.structure.counts_generation {
        app.structure.row_counts.clear();
        app.structure.counts_generation = db.generation();
    }
    for obj in app.schema.browsable() {
        let name = obj.qualified_name();
        if app.structure.row_counts.contains_key(&name) {
            continue;
        }
        let count = db
            .browse_source(&app.schema, &name)
            .and_then(|s| {
                let cols = db.source_columns(&s).ok()?;
                db.count_rows(&crate::db::DataQuery::new(s), &cols).ok()
            })
            .map(|n| n.to_string())
            .unwrap_or_else(|| "?".into());
        app.structure.row_counts.insert(name, count);
    }
}

enum ContextAction {
    Detach(String),
    Browse(String),
    Modify(ObjectKind, String),
    Delete(ObjectKind, String),
    ExportCsv(String),
}

/// "Modify Table", "Modify View", … for the toolbar and menus.
pub(super) fn modify_title(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => tr("Modify Table"),
        ObjectKind::View => tr("Modify View"),
        ObjectKind::Index => tr("Modify Index"),
        ObjectKind::Trigger => tr("Modify Trigger"),
    }
}

/// Modify an object: a table in the Edit Table dialog; a view,
/// index or trigger as DROP and CREATE statements in a new Execute SQL tab,
/// to be edited and executed.
/// The plain name (without schema) of the object `name` names.
fn plain_name<'a>(schema: &'a crate::db::Schema, name: &'a str) -> &'a str {
    schema.find(name).map_or(name, |o| o.name.as_str())
}

/// SQLite refuses to change its own tables (sqlite_sequence, sqlite_stat1,
/// …) with ALTER TABLE, so Modify Table is not offered for them.
pub(super) fn can_modify(schema: &crate::db::Schema, name: &str) -> bool {
    !plain_name(schema, name).to_ascii_lowercase().starts_with("sqlite_")
}

/// SQLite refuses to drop sqlite_sequence (the statistics tables of
/// ANALYZE can be dropped).
pub(super) fn can_delete(schema: &crate::db::Schema, name: &str) -> bool {
    !plain_name(schema, name).eq_ignore_ascii_case("sqlite_sequence")
}

/// Adds the explanation of [`internal_table_note`] to a button that is
/// disabled because the table is one of SQLite's own.
pub(super) trait InternalNote {
    fn internal_note_unless(self, allowed: bool) -> Self;
}

impl InternalNote for egui::Response {
    fn internal_note_unless(self, allowed: bool) -> Self {
        if allowed { self } else { self.on_disabled_hover_text(internal_table_note()) }
    }
}

/// Why Modify or Delete is not offered for an internal table.
pub(super) fn internal_table_note() -> &'static str {
    tr("This is one of SQLite's own tables, which SQLite manages and does not let you change or delete. sqlite_sequence keeps the largest AUTOINCREMENT value of each table, so that values are never used twice; it is created when a table has AUTOINCREMENT. Its rows can be edited to reset a counter.")
}

pub(super) fn modify_object(app: &mut App, kind: ObjectKind, name: &str) {
    if kind == ObjectKind::Table {
        if let Some(t) = app.schema.table(name) {
            app.dialog = Some(dialogs::Dialog::EditTable(dialogs::TableEditor::modify(t)));
        }
        return;
    }
    let Some(obj) = app.schema.find(name) else { return };
    if kind == ObjectKind::Index {
        if let Some(editor) = dialogs::IndexEditor::modify(&app.schema, obj) {
            app.dialog = Some(dialogs::Dialog::CreateIndex(editor));
            return;
        }
    }
    let target = if obj.schema == "main" { crate::sql::quote_ident(&obj.name) } else { crate::db::qualified(&obj.schema, &obj.name) };
    let (drop, title) = match kind {
        ObjectKind::View => (format!("DROP VIEW IF EXISTS {target};"), trf!("Edit View {name}", name = obj.name)),
        ObjectKind::Index => (format!("DROP INDEX IF EXISTS {target};"), trf!("Edit Index {name}", name = obj.name)),
        _ => (format!("DROP TRIGGER IF EXISTS {target};"), trf!("Edit Trigger {name}", name = obj.name)),
    };
    let create = crate::sql::with_schema(obj.sql.as_deref().unwrap_or_default(), &obj.schema);
    app.execute.new_tab_with(&title, &format!("{drop}\n{create};\n"));
    app.show_tab(super::MainTab::Execute);
    app.status = tr("Edit the statements and execute them to change the object.").into();
}

/// The Clipboard/Drop Options submenu of the schema tree.
fn drop_options_menu(state: &mut StructureState, ui: &mut egui::Ui) {
    ui.menu_button(tr("Clipboard/Drop Options"), |ui| {
        ui.radio_value(&mut state.drop_kind, DropKind::Select, tr("SELECT Statement"));
        ui.radio_value(&mut state.drop_kind, DropKind::Insert, tr("INSERT Statement"));
        ui.radio_value(&mut state.drop_kind, DropKind::Names, tr("Just Names"));
        ui.separator();
        ui.checkbox(&mut state.drop_qualified, tr("Qualified Names")).on_hover_text(tr("Write names with their table (and database)"));
        ui.checkbox(&mut state.drop_enquoted, tr("Enquoted Names")).on_hover_text(tr("Write names in quotes"));
    });
}

/// Print the structure of the database (Database Structure tab, Ctrl+P).
pub(super) fn structure_html(app: &App) -> String {
    let mut rows = Vec::new();
    let mut add = |schema: &str, objects: &[crate::db::SchemaObject]| {
        for obj in objects {
            let prefix = if schema == "main" { String::new() } else { format!("{schema}.") };
            rows.push(vec![format!("{prefix}{}", obj.name), tr(obj.kind.label()).to_owned(), obj.sql.clone().unwrap_or_default()]);
            for c in &obj.columns {
                rows.push(vec![format!("    {}", c.name), c.decl_type.clone(), String::new()]);
            }
        }
    };
    add("main", &app.schema.objects);
    for db in &app.schema.attached {
        add(&db.name, &db.objects);
    }
    let title = app.db.as_ref().map(|d| d.file_name()).unwrap_or_default();
    super::print::table_html(&title, &[tr("Name").into(), tr("Type").into(), tr("Schema").into()], &rows, None)
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let writable = app.is_writable();
    let selected = app.structure.selected.clone();
    let selected_table = app.structure.selected_table(&app.schema);
    super::tabs::band(ui, super::tabs::Band::Actions, |ui| {
        if ui.add_enabled(writable, icons::button(ui.ctx(), crate::config::ToolbarArea::Structure, Icon::CreateTable, tr("Create Table"))).clicked() {
            app.dialog = Some(dialogs::Dialog::EditTable(dialogs::TableEditor::new_table()));
        }
        if ui.add_enabled(writable, icons::button(ui.ctx(), crate::config::ToolbarArea::Structure, Icon::CreateIndex, tr("Create Index"))).clicked() {
            app.dialog = Some(dialogs::Dialog::CreateIndex(dialogs::IndexEditor::new(&app.schema, selected_table.as_deref())));
        }
        let modify_label = selected.as_ref().map_or(tr("Modify Table"), |(k, _)| modify_title(*k));
        let modifiable = selected.as_ref().is_none_or(|(_, n)| can_modify(&app.schema, n));
        let deletable = selected.as_ref().is_none_or(|(_, n)| can_delete(&app.schema, n));
        if ui
            .add_enabled(writable && selected.is_some() && modifiable, icons::button(ui.ctx(), crate::config::ToolbarArea::Structure, Icon::ModifyTable, modify_label))
            .internal_note_unless(modifiable)
            .clicked()
        {
            if let Some((k, n)) = selected.clone() {
                modify_object(app, k, &n);
            }
        }
        let delete_label = match &selected {
            Some((k, _)) => super::delete_title(*k).to_owned(),
            None => tr("Delete Table").to_owned(),
        };
        if ui
            .add_enabled(writable && selected.is_some() && deletable, icons::button(ui.ctx(), crate::config::ToolbarArea::Structure, Icon::Delete, delete_label))
            .internal_note_unless(deletable)
            .clicked()
        {
            if let Some((k, n)) = selected.clone() {
                app.confirm = Some(Confirm::DeleteObject(k, n));
            }
        }
        ui.separator();
        if ui.add_enabled(app.db.is_some(), icons::icon_button(ui.ctx(), Icon::Print)).on_hover_text(tr("Print the structure of the database (Ctrl+P)")).clicked() {
            app.print();
        }
        if ui.add_enabled(app.db.is_some(), icons::icon_button(ui.ctx(), Icon::Refresh)).on_hover_text(tr("Reload the database structure (F5)")).clicked() {
            app.reload_schema();
        }
    });
    if app.db.is_none() {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new(tr("No database opened.\nUse File > New Database or File > Open Database, or drop a file here.")).weak());
        });
        return;
    }
    if let Some((ObjectKind::Table | ObjectKind::View, name)) = tree(app, ui, "structure_tree", false) {
        app.browse_table(&name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    /// Copying a table by its Schema column: CREATE and INSERT statements
    /// with SQL literals, which recreate the table.
    #[test]
    fn schema_column_copy_with_data() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t (a, b); INSERT INTO t VALUES (1, 'it''s'), (2.5, NULL), (X'00FF', 'x'); CREATE VIEW v AS SELECT a FROM t;").unwrap();
        let schema = db.schema().unwrap();
        let t = schema.find("t").unwrap();
        let text = schema_column_text(Some(&db), t, t.sql.as_deref().unwrap());
        assert_eq!(
            text,
            "CREATE TABLE t (a, b);\nINSERT INTO \"main\".\"t\" VALUES(1,'it''s');\nINSERT INTO \"main\".\"t\" VALUES(2.5,NULL);\nINSERT INTO \"main\".\"t\" VALUES(X'00FF','x');\n"
        );
        let v = schema.find("v").unwrap();
        assert_eq!(schema_column_text(Some(&db), v, "CREATE VIEW v AS SELECT a FROM t"), "CREATE VIEW v AS SELECT a FROM t;\n", "views without data");
        // The text recreates the table in another database.
        let other = Database::open_in_memory().unwrap();
        other.connection().execute_batch(&text).unwrap();
        let n: i64 = other.connection().query_row("SELECT count(*) FROM t WHERE b IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn tree_filter() {
        let db = Database::open_in_memory().unwrap();
        db.connection()
            .execute_batch(
                "CREATE TABLE customers (id INTEGER, email TEXT, city TEXT);
                 CREATE TABLE orders (id INTEGER, customer_email TEXT, total REAL);
                 CREATE TABLE products (id INTEGER, title TEXT);",
            )
            .unwrap();
        let schema = db.schema().unwrap();
        let mut state = StructureState::default();
        let names = |state: &StructureState| -> Vec<String> { tree_rows(&schema, state, true).into_iter().map(|r| r.name).collect() };

        // Without a filter all tables are listed, collapsed.
        assert_eq!(names(&state)[..4], ["Tables (3)", "customers", "orders", "products"]);

        // A column filter expands matching tables and shows only matching columns.
        state.filter = "EMAIL".into();
        assert_eq!(names(&state)[..5], ["Tables (2)", "customers", "email", "orders", "customer_email"]);

        // A table name match shows the table collapsed, as usual.
        state.filter = "prod".into();
        assert_eq!(names(&state)[..2], ["Tables (1)", "products"]);
        assert_eq!(names(&state)[2], "Indices (0)");
    }

    /// The DB Schema dock has the groups Browsables and All; dragging or
    /// copying gives SELECT, INSERT or names as set in the options.
    #[test]
    fn schema_dock_groups_and_drop_text() {
        let db = Database::open_in_memory().unwrap();
        db.connection().execute_batch("CREATE TABLE t (id INTEGER, \"my col\" TEXT); CREATE VIEW v AS SELECT id FROM t;").unwrap();
        let schema = db.schema().unwrap();
        let mut state = StructureState::default();
        let names: Vec<String> = tree_rows(&schema, &state, false).into_iter().map(|r| r.name).collect();
        assert_eq!(names[..5], ["Browsables (2)", "t", "v", "All", "Tables (1)"]);

        let table = TreeTarget::Object(ObjectKind::Table, "t".into());
        let column = TreeTarget::Column("t".into(), "my col".into());
        let text = |state: &StructureState, target: &TreeTarget| drop_text(&schema, target, state).unwrap();
        state.drop_enquoted = true;
        assert_eq!(text(&state, &table), "SELECT * FROM \"t\";");
        assert_eq!(text(&state, &column), "SELECT \"my col\" FROM \"t\";");
        state.drop_kind = DropKind::Insert;
        assert_eq!(text(&state, &table), "INSERT INTO \"t\" DEFAULT VALUES;");
        assert_eq!(text(&state, &column), "INSERT INTO \"t\" (\"my col\") VALUES (?my col);");
        state.drop_kind = DropKind::Names;
        state.drop_qualified = true;
        assert_eq!(text(&state, &column), "\"t\".\"my col\"");
        state.drop_enquoted = false;
        state.drop_qualified = false;
        assert_eq!(text(&state, &TreeTarget::Object(ObjectKind::View, "v".into())), "v");
        // Several columns of one table, and several tables.
        let two = [TreeTarget::Column("t".into(), "id".into()), TreeTarget::Column("t".into(), "my col".into())];
        state.drop_kind = DropKind::Select;
        state.drop_enquoted = true;
        assert_eq!(drop_text_many(&schema, &two, &state).unwrap(), "SELECT \"id\", \"my col\" FROM \"t\";");
        let objects = [TreeTarget::Object(ObjectKind::Table, "t".into()), TreeTarget::Object(ObjectKind::View, "v".into())];
        assert_eq!(drop_text_many(&schema, &objects, &state).unwrap(), "\"t\", \"v\"");
    }
}
