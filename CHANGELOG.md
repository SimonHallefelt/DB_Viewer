# Changelog

All notable changes to DB Viewer are listed here. The version numbers follow
[Semantic Versioning](https://semver.org/).

## 1.2.0 – 2026-12-15

Large tables without limits, clear notices for read-only data, and an
important fix for editing cells after sorting or filtering.

### Added

- A notice above data that cannot be changed says why: the database was
  opened read-only (with a button to open it for editing), its file cannot be
  written to, or it is a view. Trying to change the data highlights the
  notice, and the Edit Database Cell dock is marked too. The notice can be
  closed; a lock next to the table selector stays and shows it again.
- A search in Browse Data that takes longer shows how many cells were
  searched, and can be stopped.
- Shift+click on column names selects several columns, also ones that are
  not next to each other; the menu of the column names can hide all other
  columns.
- Ctrl++ and Ctrl+- zoom in and out, and the zoom factor is remembered.

### Fixed

- The desktop no longer says that DB Viewer is not responding while a file
  dialog is open: the window keeps running, dimmed, until a file is chosen.
- After sorting or filtering, the Edit Database Cell dock still showed the
  record that was selected before, and Apply wrote to the record that had
  taken its place. The dock now shows the selected record; edits that were
  not applied are asked about and go to the record they belong to, and
  Apply finds the record by its key.
- A database file that cannot be written to (for example because of its
  permissions) is shown as read-only. Before, it looked as if it could be
  edited, and every change failed.
- Tables and results with more than 10,000,000 rows are shown and searched
  completely; the limit (the setting `rows_limit`) is gone. Going far down
  in a large table that is not sorted or filtered is also much faster.
- Frozen columns scroll to the last row like the other columns.
- The column of the row numbers is wide enough for large tables.
- Find and Replace all in Browse Data search the whole table; they stopped
  after 1,000,000 cells.
- Double-clicking the right border of a column fits the column to its
  widest loaded value.
- Browse Data shows the first table of a new database: after creating a
  new database and its first table, the table is selected when you switch
  to Browse Data.

### Security

- **Windows**: file names from data are never checked or opened when they
  name another computer (`\\server\share\…`, `//server/share/…`) or a
  device. Before, just showing a cell with such a name in the Edit Database
  Cell dock made Windows contact that server, which may send the user's
  sign-in name and password hash. Ctrl+Shift+click on such a cell is
  refused, and a project file that names a database on another computer is
  not opened.

### Changed

- Zoom goes from 30 % to 500 % (before: 50 % to 300 %).
- The list of tables in Browse Data is 50 % taller when there are many
  tables.
- Sorting and filtering go to the first row, instead of staying at a
  position where other records are now.
- Show All Columns is only in the menu when columns are hidden.
- The release builds are written to `target/distribution-release-builds`
  (before: `target/dist`).
- Libraries updated to current versions and checked for known security
  problems.

## 1.1.0 – 2026-11-30

DB Viewer now also runs on Windows.

### Added

- **Windows**: DB Viewer runs on 64-bit Windows 10 and 11, as
  `db_viewer.exe` (the application) and `db_viewer-cli.exe` (for the
  terminal). Settings are kept in `%APPDATA%\db_viewer`; links and files
  open with the default programs of Windows, and "Open with…" in the Edit
  Database Cell dock shows the Windows dialog. Both programs carry the DB
  Viewer icon and version information.
- The release builds for Linux and Windows are made with podman, each in
  its own labelled folder (`target/builds/linux-x86_64`,
  `target/builds/windows-x86_64`).

## 1.0.0 – 2026-11-29

The first stable release of DB Viewer, a graphical program for creating,
viewing and editing SQLite databases on Linux.

### Highlights

- **Four main tabs**: Database Structure (schema tree with filter, drag and
  drop of names into the SQL editor), Browse Data (lazy-loading grid for
  tables with millions of rows, filters, multi-column sorting, display and
  conditional formats, frozen columns, find and replace), Edit Pragmas and
  Execute SQL (several tabs, syntax highlighting, auto-completion, call tips,
  background execution with Stop).
- **Safe editing**: every change is collected and only written with Write
  Changes; Revert Changes and step-by-step Undo; multi-cell changes succeed
  or fail as one unit, and values are checked before they are stored.
- **Edit Table Definition**: create and modify tables, including changes
  that need a table rebuild, keeping data, indices, triggers, views and all
  constraints.
- **Docks**: Edit Database Cell (text, binary, image, JSON, XML and
  evaluation modes), SQL Log, DB Schema and Plot (line, point and bar
  charts, saved as PNG, JPEG, BMP or PDF).
- **Import and export**: CSV (36 encodings, several files at once), JSON,
  SQL dumps; attached databases; project files.
- **21 languages**, light and dark styles, configurable toolbars, fonts and
  colours.
- **Command line**: open databases, projects and CSV files, run SQL files
  without a window (`-q`), and the `info`, `tables`, `schema`, `view` and
  `query` tools.
- **Desktop integration**: an application icon and a desktop entry, with
  `packaging/install.sh` to install them for the current user.
- **Runs on most Linux systems**: the release binary needs glibc 2.31 or
  newer (Ubuntu 20.04, Debian 11, Fedora 32 and later), on Wayland and X11.

### Security

- No `unsafe` code; all identifiers are quoted and all values bound as
  parameters.
- Databases are opened in SQLite's defensive mode with untrusted schemas;
  extension loading is not available.
- No network connections; the Help menu only opens fixed `https://` links.
- All 336 locked crates were checked against the OSV advisory database on
  2026-11-29 with no advisories.

See [docs/Implemented_Features.txt](docs/Implemented_Features.txt) for the
complete list of features.
