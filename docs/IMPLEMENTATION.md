# DB Viewer – Implementation

DB Viewer is a program for viewing and editing SQLite databases, written
in Rust. This document describes the architecture and the important design decisions.

## Technology

| Purpose | Crate | Notes |
|---|---|---|
| GUI | `eframe`/`egui`/`egui_extras` 0.37.0 (pinned exactly) | Immediate-mode GUI, OpenGL (glow) renderer, Wayland and X11, clipboard; `egui_extras` provides `TableBuilder` for all tables and grids |
| SQLite | `rusqlite` 0.43 (`bundled`, `collation`, `column_decltype`, `functions`) | Compiles a current SQLite into the binary; `functions` for REGEXP, `collation` for UTF16/UTF16CI and the fallback for unknown collations |
| File dialogs | `rfd` 0.18 (`xdg-portal`, `wayland`) | Uses the XDG desktop portal, so no GTK is needed |
| CSV | `csv` 1.4 | Import and export |
| Text encodings | `encoding_rs` 0.8.44 | The encodings of Set Encoding and Import CSV beyond UTF-8/16, Latin-1/9 and Windows-1252 (no advisories in OSV on 2026-11-14) |
| Plot dock | `egui_plot` 0.38.0 (pinned exactly) | Made for egui 0.37 by the egui authors; adds no other crates (no advisories in OSV on 2026-11-13). Needs Rust 1.95. |
| Regular expressions | `regex` 1.13 (`std`, `unicode`; no `perf`) | The REGEXP function; adds `regex-automata` and `regex-syntax` (no advisories in OSV on 2026-11-13) |
| CLI | `clap` 4 (`derive`) | Command line options and subcommands |
| Images | `image` 0.25.10 (`png`, `jpeg`, `gif`, `bmp`, `ico`; pinned exactly) | Decodes the icon PNGs and images in cells. eframe already depends on this version; JPEG adds `zune-jpeg`/`zune-core`, GIF adds `gif`, `color_quant` and `weezl` (pure Rust, no advisories in OSV on 2026-11-13) |

Default features of eframe and egui are switched off and only the needed
ones are enabled (see the comments in `Cargo.toml`). `Cargo.lock` contains
337 packages in total (336 from crates.io, none with advisories in
OSV on 2026-11-29). The release profile uses thin LTO, one codegen
unit and strips the binary.

### Why not GPUI?

The first prototype used the GPUI framework. GPUI does not provide
text inputs, tables, menus or file dialogs as ready-made widgets, its
crates.io release is not intended for third-party use, and it pulled in
more than 700 crates. egui provides all widgets needed for a desktop database UI
with a much smaller dependency tree.

## Source layout

```
build.rs            Windows only: embeds the icon and version information in the .exe files
src/
  main.rs           Command line (GUI by default, plus info/tables/schema/view/query)
  lib.rs            Crate root (`#![forbid(unsafe_code)]`)
  platform.rs       Linux and Windows differences: folders, opening files and links
  text_encoding.rs  Text encodings for Set Encoding and Import CSV (built-in ones and encoding_rs)
  project.rs        Project files (.sqbpro)
  cell_format.rs    JSON/XML checks and formatting, image detection and decoding, hex
  db.rs             Database access, schema model, change tracking, pragmas, SQL log
  sql.rs            Tokenizer, statement splitter, quoting, filter syntax
  geometry.rs       SpatiaLite geometry BLOBs as SVG (SQL function geom_to_svg)
  table_def.rs      CREATE TABLE parser (keeps constraints as written) for Modify Table
  import_export.rs  CSV import/export, JSON export, SQL dump
  config.rs         Preferences and recent files
  i18n.rs           Translations: tr(), tr_ctx(), trf!, language choice
  gui/
    mod.rs          Main window: menus, toolbar, tabs, status bar, shortcuts, workflow
    search.rs       Find and Replace All of Browse Data on a worker thread
    grid.rs         Lazy-loading data grid (Browse Data and query results)
    structure.rs    Database Structure tab and the schema tree (also used by the DB Schema dock)
    browse.rs       Browse Data tab
    pragmas.rs      Edit Pragmas tab
    execute.rs      Execute SQL tab (editor, highlighting, find/replace, execution plan and worker)
    docks.rs        Edit Database Cell, SQL Log and DB Schema docks
    file_dialog.rs  File dialogs: start folder per kind of file (Preferences > Default location)
    dialogs.rs      Edit Table, Create Index, Import CSV, Export, Save as View, Preferences, About
    theme.rs        Light and dark styles, syntax colours
    print.rs        Print: HTML page opened in the web browser
    plot.rs         Plot dock: series from a grid, date axes, line, point and bar charts, PNG/JPEG/BMP/PDF export
    format.rs       Display formats, cell styles and conditional formats of grid columns
    icons.rs        Toolbar and tree icons (embedded PNGs from images/)
    menu_keys.rs    Mnemonics (underlined letters) of the menu items
    tabs.rs         One look for all rows of tabs and the toolbar bands
    open_with.rs    Open with: installed applications from desktop entries
    fonts.rs        Installed font families: finding them and loading them into egui
    regression_tests.rs  GUI regression tests
    usability_tests.rs   Tests of the requested usability changes
tests/
  regressions.rs    Regression tests through the library interface
  performance.rs    Timing checks (ignored by default, see Testing)
translations/
  <code>.txt        The 19 translations, built into the binary (see translations/README.md)
images/
  *.png             Icons rendered at 32×32 pixels and embedded in the binary
  app_icon.png      The application (window) icon, 256×256
  src/*.svg         Sources of the icons, drawn for DB Viewer (see images/README.md)
packaging/
  db_viewer.desktop Desktop entry (its name matches the Wayland app id "db_viewer")
  install.sh        Installs the program, desktop entry and icon (also --uninstall)
  make_release.sh   Tests, builds and packs the Linux release archive (target/distribution-release-builds/)
  windows/Containerfile  Build image for Windows: MinGW-w64 and Wine (for the tests)
```

## Making a release

The short, step-by-step version is in Building_Releases.md; this section
and the next one describe how it works.

1. Set the new version in `Cargo.toml` and add its section to `CHANGELOG.md`.
2. Run `cargo update`, check the locked crates against OSV (see Checking
   dependencies) and regenerate `THIRD_PARTY_LICENSES.md` when they
   changed.
3. Commit, then run `packaging/make_release.sh`. It refuses uncommitted
   changes and builds both systems with podman (see the next section),
   running the tests of each first:
   * Linux in the official Rust image for Debian 11 (pinned by digest; Rust
     1.95, glibc 2.31). A binary built on a newer system would need that
     system's glibc (2.44 on Fedora 45), so the script refuses a binary that
     needs a glibc newer than 2.31. It writes
     `target/distribution-release-builds/db_viewer-<version>-linux-x86_64.tar.gz` (program, install
     script, desktop entry, icon, README, CHANGELOG and licences).
   * Windows in the image of `packaging/windows/Containerfile` (built or
     updated by the script), with the tests run by Wine. It checks that
     `db_viewer.exe` is a GUI and `db_viewer-cli.exe` a console program and
     writes `target/distribution-release-builds/db_viewer-<version>-windows-x86_64.zip` (both
     programs, README, CHANGELOG and licences).

   Each archive gets a `.sha256` checksum file. Both archives are
   reproducible: the same commit gives the same files.
4. Tag the commit (`v<version>`), push the tag and create a GitHub release
   from it with the two archives, their checksum files and the CHANGELOG
   section.

## Release builds with podman

`packaging/make_release.sh` runs all of the following and packs both
archives; the commands are for building or testing one system by hand.
Each system is built in a container, into a folder named after it:

```
target/builds/linux-x86_64/release/db_viewer
target/builds/windows-x86_64/x86_64-pc-windows-gnu/release/db_viewer.exe
```

The crates downloaded for the builds are kept in `target/container/cargo`.
`--security-opt label=disable` lets the container read the project folder
without SELinux relabelling it.

### Linux

In the official Rust image for Debian 11 (glibc 2.31), so that the program
runs on older distributions too (`packaging/make_release.sh` does the same
and packs the archive):

```bash
podman run --rm --security-opt label=disable -v "$PWD":/src -w /src \
    -e CARGO_HOME=/src/target/container/cargo \
    -e CARGO_TARGET_DIR=/src/target/builds/linux-x86_64 \
    docker.io/library/rust:1.95-bullseye cargo build --release --locked
```

### Windows

Build the image once (and again when `packaging/windows/Containerfile`
changes). It adds the MinGW-w64 compiler, the Windows target of Rust,
clippy and Wine to the official Rust 1.95 image (Debian 13):

```bash
podman build -t db_viewer-windows-build packaging/windows
```

Then test and build. `cargo test` runs the Windows test programs with Wine.
The second build, with the feature `console`, is the terminal program:

```bash
win() {
    podman run --rm --security-opt label=disable -v "$PWD":/src -w /src \
        -e CARGO_HOME=/src/target/container/cargo \
        -e CARGO_TARGET_DIR=/src/target/builds/windows-x86_64 \
        db_viewer-windows-build "$@"
}
OUT=target/builds/windows-x86_64/x86_64-pc-windows-gnu/release
win cargo test --release --locked
win cargo build --release --locked --features console
cp $OUT/db_viewer.exe $OUT/db_viewer-cli.exe
win cargo build --release --locked
```

`db_viewer.exe` is a Windows GUI program (no console window) and
`db_viewer-cli.exe` a console program; `objdump -p <file> | grep Subsystem`
shows which. Both need only the DLLs of Windows itself.

`build.rs` embeds the icon (`images/app_icon.ico`) and the version
information (name, version from `Cargo.toml`, licence) in both programs:
it writes a resource script and compiles it with `windres` of MinGW-w64,
using only the standard library. For other systems it does nothing.
`7z l <file>.exe` lists the embedded resources. To pack them:

```bash
V=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml); D=target/distribution-release-builds/db_viewer-$V-windows-x86_64
mkdir -p $D && cp $OUT/db_viewer.exe $OUT/db_viewer-cli.exe README.md CHANGELOG.md LICENSE THIRD_PARTY_LICENSES.md $D/
(cd target/distribution-release-builds && python3 -m zipfile -c db_viewer-$V-windows-x86_64.zip db_viewer-$V-windows-x86_64 \
    && sha256sum db_viewer-$V-windows-x86_64.zip > db_viewer-$V-windows-x86_64.zip.sha256)
```

The window can be checked without Windows by running `db_viewer.exe` with
Wine in the container on the XWayland display (mount `/tmp/.X11-unix` and
`$XAUTHORITY`, set `DISPLAY`, install `libgl1-mesa-dri` in the container,
set `LIBGL_ALWAYS_SOFTWARE=1` and the Wine registry value
`HKCU\Software\Wine\X11 Driver` `UseXVidMode=N`). This is not part of
the tests.

### What differs on Windows

`platform.rs` holds the differences, so the rest of the code is the same:
settings in `%APPDATA%\db_viewer`, the home folder from `%USERPROFILE%`,
installed fonts from the Windows and the per-user font folder, and files
and links opened with `explorer.exe`, started by its full path in the
Windows folder and never through a shell. "Open with" in the Edit
Database Cell dock shows the system's own dialog
(`rundll32.exe shell32.dll,OpenAs_RunDLL`) instead of the list read from
Linux desktop entries. Unix file modes do not exist on Windows: the
settings and temporary files are in the user's own folders. Windows does
not let another program replace an open database file, so the check for a
replaced file (and its test) applies to Linux only.

## GUI structure

`App` (in `gui/mod.rs`) owns the open `Database`, the cached `Schema`, the
settings and the state of every tab and dock. Each frame draws the menu bar,
toolbar and status bar, the dock panel (right, left, top, bottom or floating), the active main tab and
finally at most one modal dialog (`app.dialog`), confirmation
(`app.confirm`) and message box (`app.message`). Keyboard shortcuts and
dropped files are ignored while a modal is open.

Actions that would lose pending changes (New, Open, Close, Exit) go through
`App::request`, which first shows the "save the changes?" confirmation and
then runs the action with `App::perform`.

After anything that may change the schema (Execute SQL, Create/Modify/Delete,
imports, Revert Changes) the schema is re-read with `App::reload_schema` and
the Browse Data grid is reloaded.

### Layout pitfalls in egui

egui sizes containers from their content of the previous frame. Two rules
keep layouts stable:

* `TextEdit::desired_width` does not include the widget's margins. To fill
  a space exactly, use `ui.add_sized(size, TextEdit…)`; place buttons
  first with a right-to-left layout and give the text field the rest.
  (The schema tree's filter box once made the dock panel wider on every
  frame this way.)
* Scroll areas inside panels use `auto_shrink([false, false])` where their
  content may be wider than the panel, so they do not report the content
  size back to the panel.
* Widgets inside `TableBuilder` cells must not be wider than the cell.
  A resizable column grows to fit its content, so content that is a few
  pixels too wide makes the column (and an auto-sized dialog) grow on every
  frame. Columns in dialogs use `.clip(true)`, and widgets are sized from
  `ui.available_width()` including button widths and item spacing.
* Modal dialogs that contain tables get a fixed width
  (`ui.set_width(...)`), so the dialog and the table do not feed each other's
  sizes.

The tests `gui::tests::edit_table_dialog_has_stable_size` and
`gui::tests::dock_panel_has_stable_size` render the Edit Table dialog and
the dock panel headlessly for 60 frames and check that their sizes settle.

## Undo

Each user action calls `Database::arm_undo(label)` before it changes
anything. The first change of the action (every change goes through
`Database::ensure_savepoint`) then opens the savepoint `UNDO_n` nested inside
`RESTOREPOINT`; `Database::undo` rolls back to it and releases it. Actions
that change nothing leave no step behind, so a SELECT in Execute SQL does not
make the database "dirty". Write Changes and Revert Changes clear the steps,
and so do transaction statements typed in Execute SQL (BEGIN, COMMIT, END,
ROLLBACK, SAVEPOINT, RELEASE), because they can release or roll back the
savepoints.

`Database::generation` increases whenever a change starts or is reverted.
Views that cache information (the row counts of Show Row Counts) compare it
to decide when to refresh.

## Large tables in the grid

Positions on screen are 32-bit floating-point numbers, which cannot tell the
rows apart far down in a table. `DataGrid` therefore lays out at most
`WINDOW_ROWS` rows at once, starting at `window`; `move_window` moves this
part along when the user scrolls near its ends, and `scroll_bar` draws a
scroll bar for all rows. Smaller tables use the scroll bar of the table
widget.

The rows are fetched in blocks, of which `MAX_CACHED_CHUNKS` are kept in
memory. With OFFSET, SQLite steps over all rows before the block. A table
in its stored order (`DataQuery::is_rowid_order`) is read from the nearest
row whose rowid is known instead (`fetch_chunk`): rows read before, the end
of the table, and every `INDEX_STEP`-th row, which the thread that counts
the rows looks up afterwards.

## Background execution (Execute SQL)

Execution is split into three parts:

1. `ExecuteState::plan` (GUI thread) works out the statements to run from
   the editor text, the selection and the mode.
2. `execute::run_plan` (worker thread) executes them. It only uses the
   `Database`, which is moved to the thread (`App::db` is `None`
   meanwhile). For the last SELECT it also counts the rows, so slow queries
   do not block the window.
3. `ExecuteState::apply` (GUI thread) shows the result; `App::poll_running`
   receives the database and the result through a channel.

While the worker runs, `App::busy_view` replaces the main tabs and the
menus, toolbar and shortcuts are disabled, so nothing else can use the
database. Stop calls SQLite's interrupt handle
(`Connection::get_interrupt_handle`). Closing the window stops the
execution first. A panic in the worker is caught and the database is still
sent back.

Find and Replace all of Browse Data (`gui/search.rs`) use the same
mechanism: `App::start_search` moves the database to a thread that reads the
rows with one statement (`Database::scan_rows`). The window waits 200 ms for
the result, so that a near match shows no progress; after that
`App::search_view` shows the cells searched so far. Once Replace all writes
its changes it cannot be stopped, because SQLite rolls back the whole
transaction, with all unwritten changes, when a writing statement is
interrupted.

## File dialogs

A file dialog can stay open for minutes, and a window that does not answer
the desktop meanwhile is reported as not responding. `gui/file_dialog.rs`
therefore shows every dialog on a thread of its own. The functions return at
once; what to do with the chosen file is passed as a closure, which
`file_dialog::poll` calls with the `App` at the start of a later frame. Until
then `App::file_dialog_window` dims the window and keeps the user from
changing anything. Steps that depend on the file (closing after saving)
belong in the closure. Never call the dialogs of `rfd` directly.

## Modify Table and table rebuilds

`table_def::parse_create_table` splits a CREATE TABLE statement into
columns (name, type and constraints) and table constraints and options.
Every constraint keeps its original text. The Edit Table dialog loads its
fields from it and remembers the loaded values (`FieldDef::loaded`).

Changes that ALTER TABLE can make (renaming, adding plain columns) use ALTER
TABLE. Everything else rebuilds the table, following
<https://sqlite.org/lang_altertable.html#otheralter>:

1. Rename the table and columns with ALTER TABLE first, so SQLite updates
   indices, triggers, views and constraints that refer to them.
2. Re-read and parse the (renamed) definition and generate the new one.
   For each field, constraints whose value the user did not change are
   copied as written from the re-read definition; changed values are
   generated. Table constraints are split into their parts with
   `table_def::parse_table_constraint` and shown in the constraint tabs;
   each row remembers its original text and position (`ConstraintRow`), and
   unchanged rows are copied as written from the re-read definition.
3. `Database::rebuild_table`: drop all triggers and views (they can block
   the rename), create the new table as `dbv_temp_table_N`, copy the data,
   drop the old table, rename the new one, and recreate indices (except
   those on removed columns, which are reported), triggers and views.

All of it runs in `Database::atomic`, a nested savepoint: if any statement
fails, nothing is changed. It is one undo step.

The bundled SQLite enables foreign keys by default (rusqlite's build
setting). With foreign keys on, dropping the old table deletes its rows
first, which would run ON DELETE actions in referencing tables, and
`PRAGMA foreign_keys` cannot be changed inside a transaction. When another
table references the table, the dialog therefore uses
`Database::with_foreign_keys_off`: write the pending changes,
switch Foreign Keys off, rebuild inside a savepoint, run
`PRAGMA foreign_key_check` (any violation rolls the rebuild back), write
the result and switch Foreign Keys on again. Such a change cannot be undone;
the dialog says so before OK is clicked. `rebuild_table` itself still
refuses to run in this situation.

## Attached databases

`Database::attach` runs `ATTACH DATABASE ? AS "name"` with the file name as
a bound parameter; `detach` runs `DETACH DATABASE`. Both need autocommit
mode (no pending changes). `Database::schema` loads the objects of `main`
into `Schema::objects` and those of every other database (from
`pragma_database_list`; `temp` only if it has objects) into
`Schema::attached`. Every `SchemaObject` and `DataSource::Table` knows its
schema, and all generated SQL qualifies table names with it
(`db::qualified`). The GUI refers to objects by `qualified_name`: the plain
name for `main`, `schema.name` otherwise; `Schema::find` looks in `main`
first, so names that contain a dot keep working. When a table of an
attached database is rebuilt, its indices, triggers and views are recreated
in that database (`sql::with_schema`).

## Project files

`project.rs` reads and writes `.sqbpro` files with the elements
`sqlb_project`, `db`, `attached`, `main_tabs`,
`tab_browse`/`browse_table_settings` and `tab_sql`, a widely used layout
that other versions and tools can read. Styles are stored as a font
string and an alignment number per conditional format; a column's own
style is a format with an empty condition. The XML is read with
`cell_format::parse_xml` (well-formedness check, nesting limit, 64 MiB file
limit). `App::open_project` opens the database, attaches the databases,
hands the table settings to `BrowseState::load_table_settings` (columns by
position; out-of-range entries are dropped) and loads the SQL tabs. Nothing
is executed.

## Change tracking (Write / Revert Changes)

DB Viewer never writes modifications straight to disk. Before
the first modification, `Database::ensure_savepoint` starts the savepoint
`RESTOREPOINT`. *Write Changes* releases it (or commits an explicit
transaction the user started), *Revert Changes* rolls everything back. The
database is "dirty" while SQLite is not in autocommit mode. Statements that
cannot run inside a transaction (VACUUM, ATTACH, DETACH, pragma assignments)
are refused while there are pending changes.

Multi-statement operations generated by the application (Modify Table,
Paste) run inside a nested savepoint (`Database::atomic`,
`Database::update_cells`), so either all statements succeed or none do. CSV imports also run inside the
`RESTOREPOINT` savepoint and can therefore be reverted.

Every statement that DB Viewer or the user runs is recorded in the SQL Log
(`Database::log`, at most 2000 entries) with its source (User or
Application).

Paste uses `Database::update_cells`, which runs all cell updates inside the
same nested savepoint, so a failing cell leaves every cell unchanged. egui
cannot read the clipboard directly: Paste in the context menu sends
`ViewportCommand::RequestPaste`, and the grid accepts the paste event that
eframe delivers in one of the next frames (`DataGrid::request_paste`).

When the application exits, pending changes that the user did not choose to
save are rolled back.

## Browsing large tables

Several data browsers (New Data Browser) are kept in `App::browsers`; the
visible one is moved into `App::browse`, so all other code works with one
`BrowseState`. Switching tabs swaps the states and reloads the shown one.

`DataGrid` never loads a whole table. It counts the rows once and then
fetches the visible rows in chunks (`LIMIT/OFFSET`, chunk size configurable
as "prefetch block size", default 512). At most 64 chunks are cached; then
the cache is cleared. Cells show at most the symbol limit (Preferences >
Data Browser, 5000 characters by default) and only the first line of
multi-line values, unless the row has been made taller (Fit row heights to
contents). Filters and sorting are translated into a
`WHERE`/`ORDER BY` clause with bound parameters. Rows are identified for
editing by `_rowid_` (`rowid` for virtual tables), or by the primary key for
`WITHOUT ROWID` tables; views and tables of read-only databases are
read-only.

Display formats (`gui/format.rs`) are SQL expressions that replace the
column in the select list (`DataQuery::display`). Conditional formats add a
`CASE WHEN <condition> THEN 1 ELSE 0 END` column per rule
(`DataQuery::flags`, read into `DataRow::flags`); the condition is built
with the filter code, with values written as quoted literals so the
parameters of the WHERE clause stay in order. Frozen columns are drawn as a
second `TableBuilder` left of the horizontally scrolling one; each frame the
part the user scrolled sets the vertical offset of the other
(`DataGrid::v_offset`).

Text values are read from their stored bytes (`ValueRef::Text`) and decoded
with the table's encoding (`DataQuery::encoding`, `text_encoding.rs`; UTF-8
with replacement characters by default). Edits in another encoding are
encoded and written with `CAST(? AS TEXT)` (`Database::update_cell_as`), so
SQLite stores the bytes unchanged.

Results of `SELECT`/`WITH`/`VALUES` statements in Execute SQL are paged the
same way by wrapping the statement as a sub-query. Results of other
statements that return rows (e.g. `PRAGMA`) are collected up to 100,000 rows.


## New Record

`Database::insert_default_row` builds the INSERT statement: columns with
a default are left out, NOT NULL columns without a default get `0` when the
type has integer affinity (it contains "INT") and `''` otherwise, other
columns get NULL, and generated columns are skipped. An `INTEGER PRIMARY KEY`
(rowid alias) gets NULL, so SQLite picks the next rowid and respects
AUTOINCREMENT. A single NOT NULL key column of another type, and the key of a
WITHOUT ROWID table, gets `max(CAST(key AS INTEGER)) + 1`. All values are
bound as parameters. For composite WITHOUT ROWID keys the computed value is
used for the last key column.

## Translations

The interface texts are written in English in the code and translated at
run time, so a missing translation shows the English text
instead of breaking anything:

* `tr("Open Database…")` translates a text; `tr_ctx("menu", "View")` a
  text whose meaning depends on where it is used (the View menu versus a
  database view).
* `trf!("Opened {path}", path = p.display())` translates a message and then
  fills in named values, so a translation may change their order.
* `tr_noop("…")` marks texts in constant tables (pragma names, Help links,
  table headers) that are translated with `tr()` where they are shown.
* SQL keywords, file name extensions, URLs and symbols are not translated.
  SQLite's own error messages stay in English.

The translations are plain text files (`translations/<code>.txt`) embedded
with `include_str!`, so no files are read at run time and no dependency is
needed. The language is stored in the settings (`language=system` or a language
code such as `en_GB`, `sv` or `zh_TW`);
"System" uses `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG` like gettext.
Changing it in Preferences takes effect on the next frame.

The test `i18n::tests::translations_are_complete` scans the sources for
`tr(`, `tr_ctx(`, `tr_noop(` and `trf!(` and fails if a translation file
lacks a text, has a text twice, has a text that is no longer used, or
changes the placeholders of a message. Tests always run in English.

## Security measures

* `#![forbid(unsafe_code)]` for the whole crate.
* Identifiers are always quoted with `sql::quote_ident`; values are bound
  as statement parameters. Pragma names come from a static table and pragma
  values are validated before use.
* Databases are opened with `SQLITE_DBCONFIG_DEFENSIVE` and
  `SQLITE_DBCONFIG_TRUSTED_SCHEMA = 0`. Extension loading is not compiled in
  and URI file names are not enabled.
* REGEXP uses the regex crate, which matches in linear time (no
  catastrophic backtracking); compiled patterns are limited to 10 MiB. The
  function is registered as deterministic and innocuous.
* Print pages are HTML-escaped, created with `create_new` and mode 0600
  in `$XDG_RUNTIME_DIR` (on Windows in the user's temporary folder), and
  only files DB Viewer wrote are passed to `xdg-open` (`explorer` on
  Windows).
* Images in cells are decoded with limits (at most 16384 × 16384 pixels and
  512 MiB of memory), and the JSON and XML checks refuse nesting deeper
  than 512 levels, so hostile values cannot exhaust memory or the stack.
* File names derived from table names (multi-table export) are sanitised so
  they cannot contain path separators or start with a dot.
* Size limits: SQL files loaded into the editor (64 MiB), files imported into
  a cell (256 MiB), hex editing (1 MiB; larger values show 64 KiB), syntax highlighting (256 KiB of
  text) and rows collected from statements that cannot be paged (100,000).
* Default values, check constraints and partial index clauses entered in the
  dialogs must not contain `;`, and types and collations are restricted to
  safe characters.
* The settings file (`$XDG_CONFIG_HOME/db_viewer/settings.conf`, usually
  `~/.config/db_viewer/settings.conf`; `%APPDATA%\db_viewer` on Windows) is
  written with mode 0600 on Linux. Only
  absolute paths are accepted as recent files, and values read from it are
  range-checked.
* File dialogs use the XDG desktop portal on Linux and the system dialogs on
  Windows, so DB Viewer only sees files the user picked.
* eframe's link support (the `webbrowser` crate) is not enabled. The Help
  menu and the About dialog open fixed `https://` links by starting
  `xdg-open` (`explorer` on Windows) with the URL as a single argument (no
  shell); `gui::open_url`
  refuses anything else.
* Filter values saved into a view are written as quoted SQL literals
  (`sql::filter_condition_literal`); everywhere else they are bound as
  parameters.
* The `accesskit` (screen reader) feature of eframe is disabled because it
  depends on crates flagged as unmaintained (RUSTSEC-2026-0370/0371/0372).
  Checked again on 2026-11-13: enabling it still pulls in zvariant 5.15.1,
  zvariant_derive 5.15.1 and zbus_names 4.3.5, which carry these
  advisories.

### Checking dependencies

`cargo audit` can be used if installed. Without it, all locked crates can be
checked against the OSV database (which includes RustSec) by sending the
names and versions from `Cargo.lock` to `https://api.osv.dev/v1/querybatch`.
At the last check (2026-12-15, 338 locked crates, before the 1.2.0
release) no advisories affected the locked versions, and none of them was
yanked from crates.io. Versions published less than a week before were left
for the next release.
Check again whenever `Cargo.lock` changes.

## Testing

`cargo test` runs 251 tests (230 in the library, 21 in
`tests/regressions.rs`; the list below names the main areas);
`cargo test --release -- --ignored` also runs the performance tests and
the checks against the fonts and applications installed on the computer:

* `sql.rs`: quoting, statement splitting (including triggers), adding a
  schema to CREATE statements, WITHOUT ROWID detection, filters and
  literals
* `cell_format.rs`: JSON and XML validation (with positions, nesting limit)
  and formatting, the XML tree reader, hex round trip, image detection and decoding
* `table_def.rs`: parsing of columns, constraints, table constraints (also
  into their parts), conflict clauses and options; unsupported statements
* `db.rs`: schema reading and browsing (filters, global filter,
  multi-column sort, view SQL), foreign key lists, New Record values and
  Duplicate Record, atomic multi-cell updates (Paste), undo steps, table
  rebuilds, Save As, statement execution and error offsets, pragma
  validation, REGEXP (filters, SQL, views, invalid patterns)
* `import_export.rs`: CSV round trip (from a file and from pasted text) and
  SQL dump
* `gui/dialogs.rs`: the SQL generated by the Edit Table and Create Index
  dialogs (executed against in-memory databases), an end-to-end Modify
  Table rebuild (also with Foreign Keys on), editing table constraints and
  the primary key's On Conflict, column lists, Insert Values, validation,
  quoting of default values and safe export file names
* `gui/grid.rs`: parsing of tab-separated clipboard text, sort order
  clicks, column widths fitted to their contents
* `gui/execute.rs`: find and replace, Un/comment, auto-completion
  suggestions, running a plan and applying the result, stopping a running
  query
* `gui/structure.rs`: the schema tree filter
* `gui/mod.rs` (headless GUI tests): the Edit Table dialog (on every tab)
  and the dock panel keep a stable size, jumping to a foreign key, Find and
  Replace in cells, Paste from the context menu, Edit Database Cell modes
  (auto-switch, JSON check, hex editing), column formats and frozen
  columns, Set Encoding (decode, write back, refuse), saving and opening a
  project, What's This? input handling and issue links, plot data, several data
  browsers, rows to print, dock places, attached databases
  (browse, edit, modify, create, detach), selecting a new record (sorted,
  filtered, WITHOUT ROWID), auto-completion by typing (keyboard and mouse),
  every glyph used in button texts exists in the bundled fonts, and the
  Execute SQL editor fills its panel without growing (stacked and side by
  side)
* `project.rs`: round trip, reading a complete project file
* `text_encoding.rs`: decoding and encoding round trips, unmappable
  characters
* `gui/print.rs`: HTML escaping of print pages
* `gui/plot.rs`: date parsing and formatting, X axis kinds, axis types of
  columns, steps, axis decimals, date grid marks
* `gui/format.rs`: every display format is valid SQL with the expected
  result; custom formats must apply a function to the column
* `gui/icons.rs`: every embedded icon decodes to a non-empty 32×32 image;
  `gui/mod.rs`: the application icon decodes to 256×256
* `gui/menu_keys.rs`: choosing the letters, a letter chooses its item, a
  submenu's letter opens it and then its items get the letters
* `gui/regression_tests.rs` and `tests/regressions.rs`: behaviour that
  once was or easily could be wrong (sorting, paste, filters, exports,
  protected SQLite tables, project files and more)
* `gui/usability_tests.rs`: the usability changes of
  Additional_Feature_Requests.txt (requests 6 to 14)
* `i18n.rs`: every translation file is complete and has no unused texts

### Performance tests

Timing checks of the operations whose cost grows with the data are marked
`#[ignore]` and run with

```
cargo test --release --test performance -- --ignored --nocapture
cargo test --release perf_ -- --ignored --nocapture
```

They print the time of each step and fail only when a generous limit is
exceeded. Measured on 2026-11-14 (release build, in-memory databases):

| Operation | Size | Time |
|---|---|---|
| Copy a whole column and paste it into another (GUI path) | 50,000 cells | 20 ms + 58 ms |
| Paste into a column (database part) | 50,000 cells | 25 ms |
| Paste a whole row | 200 cells | 1 ms |
| Count rows, first and last block of 512 rows | 200,000 rows | ≤ 1 ms |
| Sort by a column without index (first block) | 200,000 rows | 6 ms |
| Filter: contains / regular expression / any column | 200,000 rows | 6 / 52 / 29 ms |
| Delete records, then revert | 50,000 rows | 9 ms + 0 ms |
| Export CSV / import CSV / export SQL | 200,000 rows | 91 / 206 / 107 ms |
| Read a schema | 1,500 objects | 10 ms |
| Find the last match / Replace All | 300,000 cells | 76 / 130 ms |

Multi-cell updates (Paste, Set as NULL, Replace All) and deleting several
records prepare each statement once and write one SQL Log entry per
statement instead of one per cell; this halved the time of large pastes.
Debug builds are 3 to 5 times slower.

Tests never read or write the user's settings file (`Settings::load` and
`save` do nothing under `cfg!(test)`). Use the `test_db/` folder for all databases used for testing. Tests that
need files create them in their own folder `test_db/tmp_<name>_<process
id>` (`crate::test_dir`) and remove it afterwards; such folders are ignored
by git. `test_db/test.db` can hold a database for trying the program by
hand; it is ignored by git as well.

`cargo clippy --all-targets` should report no warnings.

The GUI can also be checked by hand: run it under XWayland
(`env -u WAYLAND_DISPLAY cargo run`) and take a screenshot of the window
only, e.g. `magick x:"DB Viewer - /path/to/file.db" shot.png`.
