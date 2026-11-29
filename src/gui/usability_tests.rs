//! Tests of usability changes requested for DB Viewer (see
//! docs/Additional_Feature_Requests.txt, requests 6 to 14).

use super::*;

fn test_app(ctx: &egui::Context, setup_sql: &str) -> App {
    let mut app = None;
    ctx.run_ui(egui::RawInput::default(), |ui| app = Some(App::new(ui.ctx(), StartOptions::default()))).textures_delta.clear();
    let mut app = app.expect("app is created");
    app.settings = Settings::default();
    let db = Database::open_in_memory().unwrap();
    db.connection().execute_batch(setup_sql).unwrap();
    app.db = Some(db);
    app.reload_schema();
    app
}

/// SQLite's own tables cannot be modified, and sqlite_sequence cannot be
/// deleted; other tables can.
#[test]
fn internal_tables_are_protected() {
    let ctx = egui::Context::default();
    let app = test_app(&ctx, "CREATE TABLE t(id INTEGER PRIMARY KEY AUTOINCREMENT); INSERT INTO t DEFAULT VALUES; CREATE INDEX i ON t(id); ANALYZE;");
    assert!(app.schema.find("sqlite_sequence").is_some());
    assert!(!structure::can_modify(&app.schema, "sqlite_sequence") && !structure::can_delete(&app.schema, "sqlite_sequence"));
    assert!(!structure::can_modify(&app.schema, "sqlite_stat1") && structure::can_delete(&app.schema, "sqlite_stat1"));
    assert!(structure::can_modify(&app.schema, "t") && structure::can_delete(&app.schema, "t"));
}

/// The column search selects the whole column; opening one
/// search bar closes the other.
#[test]
fn column_search_and_search_bars() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(alpha, beta, gamma); INSERT INTO t VALUES (1, 2, 3), (4, 5, 6), (7, 8, 9);");
    app.browse_table("t");
    browse::open_find(&mut app, false);
    browse::open_find_column(&mut app);
    assert!(app.browse.find_column.open && !app.browse.find.open);
    app.browse.find_column.query = "gam".into();
    browse::find_column(&mut app, true, true);
    let grid = app.browse.grid.as_ref().unwrap();
    assert_eq!(grid.selection(), Some((0..=2, 2..=2)), "all rows of the column");
    browse::open_find(&mut app, true);
    assert!(app.browse.find.open && !app.browse.find_column.open);
    // The SQL editor: the find bar and the Find and Replace dialog.
    app.execute.open_find(false);
    app.execute.open_find(true);
    assert!(app.execute.find.dialog && !app.execute.find.open);
    app.execute.open_find(false);
    assert!(app.execute.find.open && !app.execute.find.dialog);
}

/// The Format toolbar is kept in the settings.
#[test]
fn format_toolbar_is_remembered() {
    let s = Settings { show_format_toolbar: true, ..Settings::default() };
    assert!(Settings::parse(&s.to_text()).show_format_toolbar);
    assert!(!Settings::default().show_format_toolbar);
}

/// The ✖ of a filter box empties it.
#[test]
fn filter_boxes_can_be_cleared() {
    let ctx = egui::Context::default();
    let mut text = "abc".to_owned();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 100.0));
    // One frame; returns whether the ✖ was clicked and the box's rectangle.
    let frame = |events: Vec<egui::Event>, text: &mut String| {
        let (mut cleared, mut rect) = (false, egui::Rect::NOTHING);
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            let (resp, c) = grid::clearable_text_edit(ui, text, "Filter", 200.0);
            rect = resp.rect;
            cleared = c;
        })
        .textures_delta
        .clear();
        (cleared, rect)
    };
    let (_, rect) = frame(Vec::new(), &mut text);
    let at = egui::pos2(rect.right() - 9.0, rect.center().y);
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    frame(vec![egui::Event::PointerMoved(at)], &mut text);
    frame(vec![press(true)], &mut text);
    assert!(frame(vec![press(false)], &mut text).0, "the ✖ was clicked");
    assert!(text.is_empty());
}

/// The search boxes (Find, Find Column, the SQL editor's find bar and
/// Find and Replace dialog) have the same ✖ (request 14).
#[test]
fn search_boxes_can_be_cleared() {
    let ctx = egui::Context::default();
    let mut text = "select".to_owned();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 100.0));
    let frame = |events: Vec<egui::Event>, text: &mut String| {
        let (mut cleared, mut rect) = (false, egui::Rect::NOTHING);
        ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
            let (resp, c) = grid::clearable(ui, text, "Clear the search", |e| e.hint_text("Find").desired_width(180.0).id_salt("find_query"));
            rect = resp.rect;
            cleared = c;
        })
        .textures_delta
        .clear();
        (cleared, rect)
    };
    let (_, rect) = frame(Vec::new(), &mut text);
    let at = egui::pos2(rect.right() - 9.0, rect.center().y);
    let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    frame(vec![egui::Event::PointerMoved(at)], &mut text);
    frame(vec![press(true)], &mut text);
    assert!(frame(vec![press(false)], &mut text).0);
    assert!(text.is_empty());
    // The cursor is in the box afterwards, ready for the next search.
    let (_, rect) = frame(Vec::new(), &mut text);
    assert!(ctx.memory(|m| m.focused()).is_some(), "{rect:?}");
}
