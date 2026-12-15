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

/// Wait for a search on the worker thread and show its result.
fn finish_search(app: &mut App, ctx: &egui::Context) {
    let start = std::time::Instant::now();
    while app.running.is_some() {
        assert!(start.elapsed().as_secs() < 60, "the search ends");
        app.poll_running(ctx);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Find and Replace All look at every cell, also far beyond a million, in
/// both directions; unwritten changes are searched too.
#[test]
fn search_has_no_limit() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a, b, c, d, e); WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 250000) INSERT INTO t SELECT 1, 2, 3, 4, 5 FROM n; UPDATE t SET d = 'needle' WHERE rowid IN (2, 249999);");
    app.browse_table("t");
    app.browse.find.query = "Needle".into();
    let step = |app: &mut App, forward| {
        browse::find_next(app, forward);
        finish_search(app, &ctx);
        app.browse.grid.as_ref().unwrap().cursor
    };
    assert_eq!(step(&mut app, true), Some((1, 3)));
    assert_eq!(step(&mut app, true), Some((249_998, 3)), "more than a million cells away");
    assert_eq!(step(&mut app, true), Some((1, 3)), "wraps around");
    assert_eq!(step(&mut app, false), Some((249_998, 3)), "backwards, wraps around");
    assert_eq!(step(&mut app, false), Some((1, 3)), "backwards through all blocks");
    app.browse.find.query = "nowhere".into();
    assert_eq!(step(&mut app, true), Some((1, 3)), "the selection stays");
    assert_eq!(app.browse.find.message, "Not found");
    app.browse.find.query = "needle".into();
    app.browse.find.replacement = "pin".into();
    browse::replace_all(&mut app);
    finish_search(&mut app, &ctx);
    assert_eq!(app.browse.find.message, "2 replaced");
    let n: i64 = app.db.as_ref().unwrap().connection().query_row("SELECT count(*) FROM t WHERE d = 'pin'", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 2);
}

/// A search that is stopped gives the database back with its unwritten
/// changes, and replaces nothing. The progress is shown meanwhile.
#[test]
fn search_can_be_stopped() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a); INSERT INTO t VALUES ('x');");
    app.db.as_mut().unwrap().insert_default_row("main", "t").unwrap();
    assert!(app.is_dirty());
    // A query that takes very long to count and to search.
    app.db.as_ref().unwrap().connection().execute_batch("CREATE VIEW slow AS WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 100000000000) SELECT x FROM n;").unwrap();
    let job = search::SearchJob {
        query: crate::db::DataQuery::new(crate::db::DataSource::Query { sql: "SELECT x FROM slow".into() }),
        columns: vec!["x".into()],
        visible: vec![0],
        total_rows: None,
        rows_limit: usize::MAX,
        matcher: browse::CellMatcher::Plain { query: "none".into(), case_sensitive: false, whole_cell: false },
        action: search::SearchAction::Find { forward: true, from: None },
    };
    app.browse_table("t");
    app.start_search(job);
    assert!(app.running.is_some() && app.db.is_none());
    ctx.run_ui(egui::RawInput::default(), |ui| app.search_view(ui)).textures_delta.clear();
    app.stop_sql();
    finish_search(&mut app, &ctx);
    assert_eq!(app.browse.find.message, "Search stopped");
    assert!(app.db.is_some() && app.is_dirty());
    // Once the changes are written, a search is not interrupted any more.
    let handle = app.db.as_ref().unwrap().connection().get_interrupt_handle();
    let progress = search::SearchProgress::new(handle);
    assert!(progress.can_stop() && progress.stop() && !progress.can_stop());
}

/// Double-clicking the right border of a column fits it to the widest
/// loaded value, wider or narrower, also next to frozen columns.
#[test]
fn double_click_on_a_border_fits_the_column() {
    for frozen in [0, 1] {
        let ctx = egui::Context::default();
        let mut app = test_app(&ctx, "CREATE TABLE t(a, b); INSERT INTO t SELECT 'x', 'y' FROM pragma_function_list LIMIT 100;");
        // Not among the rows whose values the first width is fitted to.
        app.db.as_ref().unwrap().connection().execute("UPDATE t SET b = ?1 WHERE rowid = 90", ["wide ".repeat(30)]).unwrap();
        app.browse_table("t");
        app.browse.grid.as_mut().unwrap().frozen = frozen;
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 500.0));
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
            ctx.run_ui(input, |ui| {
                let options = grid::GridOptions::browse(&app.settings);
                let grid = app.browse.grid.as_mut().unwrap();
                grid.show(ui, app.db.as_ref().unwrap(), &options);
            })
            .textures_delta
            .clear();
            app.browse.grid.as_ref().unwrap().column_widths.clone()
        };
        let mut widths = Vec::new();
        for _ in 0..4 {
            widths = frame(&mut app, Vec::new());
        }
        assert!(widths[1] < 100.0, "{widths:?}");
        // Find the border of column b: the pointer changes over it.
        let mut x = 60.0;
        let mut border = None;
        while x < 600.0 {
            let at = egui::pos2(x, 10.0);
            frame(&mut app, vec![egui::Event::PointerMoved(at)]);
            let mut on_border = false;
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                let options = grid::GridOptions::browse(&app.settings);
                app.browse.grid.as_mut().unwrap().show(ui, app.db.as_ref().unwrap(), &options);
                on_border = ui.ctx().output(|o| o.cursor_icon == egui::CursorIcon::ResizeColumn);
            })
            .textures_delta
            .clear();
            if on_border {
                border = Some(at);
            }
            x += 3.0;
        }
        let mut at = border.expect("the last border");
        let mut double_click = |app: &mut App, at: egui::Pos2| {
            frame(app, vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false, true, false] {
                frame(app, vec![egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }]);
            }
            for _ in 0..20 {
                frame(app, Vec::new());
            }
            frame(app, Vec::new())
        };
        let wide = double_click(&mut app, at);
        assert!(wide[1] > 500.0 && wide[1] < 2000.0, "frozen {frozen}: {widths:?} -> {wide:?}");
        assert!((wide[0] - widths[0]).abs() < 1.0, "the other column keeps its width");
        // The long value is gone: the column gets narrow again.
        app.db.as_ref().unwrap().connection().execute("UPDATE t SET b = 'y'", []).unwrap();
        let db = app.db.as_ref().unwrap();
        app.browse.grid.as_mut().unwrap().reload(db);
        at.x += wide[1] - widths[1];
        let narrow = double_click(&mut app, at);
        assert!(narrow[1] < 100.0, "frozen {frozen}: {narrow:?}");
    }
}

/// Ctrl++ and Ctrl+- change the zoom factor within its range and remember it.
#[test]
fn zoom_with_the_keyboard() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a);");
    let press = |app: &mut App, key| {
        let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::COMMAND };
        let input = egui::RawInput { events: vec![event], ..Default::default() };
        ctx.run_ui(input, |ui| app.zoom_shortcuts(ui.ctx())).textures_delta.clear();
        app.settings.zoom
    };
    assert_eq!(press(&mut app, egui::Key::Plus), 1.1);
    assert_eq!(press(&mut app, egui::Key::Minus), 1.0);
    for _ in 0..60 {
        press(&mut app, egui::Key::Plus);
    }
    assert_eq!(app.settings.zoom, *crate::config::ZOOM_RANGE.end());
    assert_eq!(Settings::parse(&app.settings.to_text()).zoom, 5.0);
    for _ in 0..60 {
        press(&mut app, egui::Key::Minus);
    }
    assert_eq!(app.settings.zoom, *crate::config::ZOOM_RANGE.start());
    assert_eq!(Settings::parse(&app.settings.to_text()).zoom, 0.3);
}

/// Shift+click on column names picks several columns; the menu of the
/// column names hides all others and offers to show hidden columns only
/// when there are some.
#[test]
fn hide_all_columns_except_the_selected_ones() {
    let ctx = egui::Context::default();
    let mut app = test_app(&ctx, "CREATE TABLE t(a, b, c, d); INSERT INTO t VALUES (1, 2, 3, 4), (5, 6, 7, 8);");
    app.browse_table("t");
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 500.0));
    let mut time = 0.0;
    // One frame; returns the texts drawn and where they are.
    let mut frame = |app: &mut App, events: Vec<egui::Event>| {
        time += 0.5;
        let input = egui::RawInput { screen_rect: Some(screen), time: Some(time), events, ..Default::default() };
        let mut out = ctx.run_ui(input, |ui| {
            let options = grid::GridOptions::browse(&app.settings);
            app.browse.grid.as_mut().unwrap().show(ui, app.db.as_ref().unwrap(), &options);
        });
        out.textures_delta.clear();
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + egui::vec2(3.0, 5.0))),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut click = |app: &mut App, text: &str, button, modifiers| {
        frame(app, Vec::new());
        let texts = frame(app, Vec::new());
        let pos = texts.iter().find(|(t, _)| t == text).unwrap_or_else(|| panic!("{text} in {texts:?}")).1;
        frame(app, vec![egui::Event::ModifiersChanged(modifiers), egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(app, vec![egui::Event::PointerButton { pos, button, pressed, modifiers }]);
        }
        frame(app, vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
        frame(app, Vec::new()).into_iter().map(|(t, _)| t).collect::<Vec<_>>()
    };
    let (left, right) = (egui::PointerButton::Primary, egui::PointerButton::Secondary);
    let (none, shift) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    let has = |texts: &[String], text: &str| texts.iter().any(|t| t == text);

    for name in ["a", "b", "d", "b"] {
        click(&mut app, name, left, shift);
    }
    assert!(app.browse.grid.as_ref().unwrap().query.sort.is_empty(), "Shift+click does not sort");
    let menu = click(&mut app, "d", right, none);
    assert!(has(&menu, "Hide All Except Selected") && !has(&menu, "Show All Columns"), "{menu:?}");
    click(&mut app, "Hide All Except Selected", left, none);
    assert_eq!(app.browse.grid.as_ref().unwrap().hidden, [false, true, true, false]);

    let menu = click(&mut app, "a", right, none);
    assert!(has(&menu, "Show All Columns") && has(&menu, "Hide All Except This Column"), "{menu:?}");
    click(&mut app, "Show All Columns", left, none);
    assert_eq!(app.browse.grid.as_ref().unwrap().hidden, [false; 4]);

    // Columns selected as a whole are kept when another one is added.
    app.browse.grid.as_mut().unwrap().select_column(1);
    click(&mut app, "c", left, shift);
    click(&mut app, "c", right, none);
    click(&mut app, "Hide All Except Selected", left, none);
    assert_eq!(app.browse.grid.as_ref().unwrap().hidden, [true, false, false, true]);
}
