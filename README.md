# DB Viewer

DB Viewer is a graphical program for creating, viewing and editing SQLite
databases, written in Rust. Its window has a menu bar and toolbar, the four main tabs **Database Structure**, **Browse Data**, **Edit
Pragmas** and **Execute SQL**, dock panels for **Edit Database Cell**, **SQL Log**,
**DB Schema** and **Plot**, and a status bar.

It is built with [egui/eframe](https://github.com/emilk/egui) 0.37 (native,
OpenGL, runs on Wayland and X11) and [rusqlite](https://github.com/rusqlite/rusqlite)
0.43 with a bundled, current SQLite. It runs on Linux and Windows (64-bit);
development happens on Fedora (GNOME, Wayland).

The current version is 1.2.0; see [CHANGELOG.md](CHANGELOG.md) for what each
release contains. [docs/Implemented_Features.txt](docs/Implemented_Features.txt)
describes everything DB Viewer does, and [docs/Roadmap.txt](docs/Roadmap.txt)
lists what is planned and known problems.

## Features

* **Databases**: create, open, open read-only, save as and close database
  files; in-memory databases; a recent files list (5 entries by default, up to 40); drag and
  drop of database, `.sql` and `.csv`/`.tsv`/`.txt` files onto the window.
* **Write Changes / Revert Changes**: every modification is
  collected in a savepoint and only written to disk when you choose
  *Write Changes* (Ctrl+S). Closing the database, opening another one,
  creating a new one or quitting with pending changes asks first
  (Save / Discard / Cancel).
* **Database Structure**: a tree of tables, indices, views and triggers with
  their columns, types and CREATE statements, a filter box for table and
  column names and optional row counts. Click a row to select it and expand
  or collapse it; double-click a table or view to browse it. Toolbar and
  context menu: Create Table, Create Index, Modify Table, Delete, Browse
  Table, Export as CSV, Copy Name, Copy Create statement.
* **Edit Table Definition** (Create Table / Modify Table): fields with name,
  type (an editable drop-down with the common SQLite types), NN, PK, AI, U,
  Default, Check, Collation and Foreign Key, table constraints, *Without
  Rowid*, *Strict* and a live preview of the SQL. Modify Table can change everything; when
  ALTER TABLE cannot make a change, the table is rebuilt, keeping
  the data, indices, triggers, views and all constraints the dialog does not
  show.
* **Undo** (Ctrl+Z) of single changes, in addition to Revert Changes.
* **Create Index**: name, table, unique, columns with ASC/DESC order and an
  optional partial index (WHERE) clause.
* **Browse Data**: a grid that loads rows lazily, so tables with millions of
  rows scroll smoothly; per-column filters (`text`, `=5`,
  `>10`, `1~9`, `=NULL`, `<>NULL`, …) and a filter for all columns; sorting
  by one or (with Ctrl+click) several columns; hiding columns and showing
  the rowid; editing by double-click, F2, Enter or simply typing; New,
  Duplicate and Delete Record, Insert Values, Set as NULL; Copy, Copy with
  Headers and Copy as SQL; Paste (Ctrl+V) of single values or whole blocks;
  Find and Replace in cells; jumping to the record a foreign key refers to;
  Save as View; record navigation and *Go to*. Filters, sorting and hidden columns are remembered
  per table while the file is open. Views and read-only databases are shown
  read-only, with a notice that says why.
* **Edit Pragmas**: 20 pragmas, including auto vacuum, case sensitive like,
  foreign keys, journal mode, page size, synchronous and user version, with
  Save and Cancel.
* **Execute SQL**: several editor tabs, syntax highlighting, line numbers,
  execute all or the selection (F5, Ctrl+Return, Ctrl+R) or the current
  statement (Shift+F5) in a background thread with *Stop*, auto-completion
  of names and keywords, Find and Replace
  (Ctrl+F, Ctrl+H), comment or uncomment lines (Ctrl+/), the error position
  selected in the editor, a result grid, execution messages with row
  counts, timing and line numbers, open (several at once) and save SQL
  files, export the results to CSV or JSON or save them as a view.
* **Edit Database Cell** dock: the selected cell as text, right-to-left
  text, binary (hex), image, JSON or XML, or as an SQL expression that is
  evaluated; word wrap, Format JSON, import a cell from a file and export it
  to a file, open it in another application, Set as NULL, Apply
  (Ctrl+Return).
* **SQL Log** dock: the statements submitted by the user and by the
  application, filterable by source.
* **DB Schema** dock: a compact version of the schema tree.
* **Plot** dock: line, point and bar charts of table or query columns,
  saved as PNG, JPEG, BMP or PDF.
* **Import** a database from an SQL file or a table from a CSV file or from
  pasted CSV data (with
  preview, separator, quote and trim options, header line, column type
  detection and appending to an existing table).
* **Export** the database to an SQL dump, and tables, views or query results
  to CSV and JSON.
* **Tools**: Compact Database (VACUUM), Integrity Check, Quick Integrity
  Check, Foreign-Key Check, Optimize and Show Row Counts.
* **Appearance**: light, dark or follow-desktop style (the ☀/🌙 button at
  the right end of the toolbar switches between light and dark), zoom, a configurable
  text for NULL values and SQL editor font size.
* **Languages**: Brazilian Portuguese, British English, Czech, Dutch, English, French, German, Indonesian, Italian, Japanese, Korean, Polish, Punjabi, Romanian, Russian, Simplified Chinese, Spanish, Swedish, Traditional Chinese, Turkish and Ukrainian (Preferences > Language; "System"
  follows the desktop language). See
  [translations/README.md](translations/README.md) to add a language.

## Installing

### Linux

Download the release archive `db_viewer-<version>-linux-x86_64.tar.gz` from
the [releases page](https://github.com/SimonHallefelt/DB_Viewer/releases),
unpack it and run the install script:

```bash
tar xzf db_viewer-1.2.0-linux-x86_64.tar.gz
cd db_viewer-1.2.0-linux-x86_64
./install.sh                 # installs into ~/.local, no root needed
./install.sh --uninstall     # removes it again
```

The program runs on 64-bit (x86_64) Linux with glibc 2.31 or newer, which
includes every common distribution released since 2020 (Ubuntu 20.04,
Debian 11, Fedora 32 and later), on Wayland and X11.

The script installs the program to `~/.local/bin/db_viewer`, and a desktop
entry and icon so that DB Viewer appears in the applications overview and
can open SQLite files from the file manager. `PREFIX=/usr/local ./install.sh`
(as root) installs it for all users. The program itself is a single file
and can also be run directly without installing.

### Windows

Download `db_viewer-<version>-windows-x86_64.zip` from the releases page and
unpack it into a folder of your choice. It needs no installation and runs on
64-bit Windows 10 and 11. The folder holds two programs:

* `db_viewer.exe`: the application. Start it by double-clicking; you can pin
  it to the Start menu or the taskbar.
* `db_viewer-cli.exe`: the same program for the terminal (Command Prompt or
  PowerShell), where the subcommands under Usage print their output, e.g.
  `db_viewer-cli.exe tables shop.db`.

Windows may warn that the program comes from an unknown publisher, because
it is not signed with a code signing certificate; choose "More info" and
"Run anyway".

## Building

Requirements: a Rust toolchain (1.95 or newer) and a C compiler (for the
bundled SQLite). On Fedora: `sudo dnf install gcc`.

```bash
cargo build --release
cargo test
```

The binary is `target/release/db_viewer`; `packaging/install.sh` installs it
with its desktop entry and icon, as described above.

To build the release files for Linux and Windows, run
`packaging/make_release.sh` (it needs only podman); see
[docs/Building_Releases.md](docs/Building_Releases.md) for the steps.

## Usage

```bash
# Start the GUI
db_viewer

# Open a database
db_viewer my_database.db
db_viewer --read-only my_database.db         # or -R
db_viewer --table customers my_database.db   # or -t: open and browse a table
db_viewer --sql script.sql my_database.db    # or -s: open and execute an SQL file (can be repeated)
db_viewer my_project.sqbpro                  # open a project
db_viewer data.csv                           # import a CSV file into an in-memory database
db_viewer --import-csv data.csv -t people my_database.db   # import into a table of a database

# Without a window: import, run the scripts, write the changes and exit
db_viewer -q --import-csv data.csv -s cleanup.sql my_database.db

# Settings for this run (-o) or saved (-O): the names of DB Viewer's
# settings file or INI names (group/setting)
db_viewer -o editor/tabsize=8 my_database.db
db_viewer -o keywords_upper=false my_database.db
db_viewer -S other_settings.conf             # use another settings file
db_viewer -v                                 # show the version
```

Command line tools for quick inspection from a terminal. All of them open the
database read-only, except `query --write`:

```bash
db_viewer info   my_database.db            # file size, SQLite version, pragmas, object counts
db_viewer tables my_database.db            # tables and views with column and row counts
db_viewer schema my_database.db            # CREATE statements
db_viewer view   my_database.db customers --size 50 --page 2    # or -s / -p
db_viewer query  my_database.db "SELECT count(*) FROM customers"
db_viewer query  my_database.db --write "UPDATE t SET x = 1"    # commits the changes
```

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| Alt+F, Alt+E, Alt+V, Alt+L, Alt+H | Open the File, Edit, View, Tools or Help menu |
| Ctrl+N | New Database |
| Ctrl+O / Ctrl+Shift+O | Open Database / Open Database Read Only |
| Ctrl+S | Write Changes |
| Ctrl+F4, Alt+Shift+W | Close Database |
| Ctrl+Z | Undo the last change (when no text field has the focus) |
| Ctrl+Q | Exit |
| Alt+1 … Alt+4 | Switch to the main tab 1–4 |
| F5, Ctrl+Return, Ctrl+R | Execute SQL: execute all or the selection |
| Shift+F5 | Execute SQL: execute the current statement |
| Ctrl+T | Execute SQL: open a new tab |
| Ctrl+W | Execute SQL: close the current tab |
| Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+PageDown, Ctrl+PageUp | Execute SQL: next / previous tab |
| F3, Shift+F3 | Find next / previous (when the find bar is open) |
| Ctrl+Shift+T | Execute SQL: open SQL files |
| Ctrl+F / Ctrl+H | Execute SQL and Browse Data: find / find and replace |
| Ctrl+Shift+F | Browse Data: find a column |
| Ctrl++, Ctrl+- | Zoom in / out |
| Ctrl+Space | Execute SQL: show completions |
| Ctrl+/ | Execute SQL: comment or uncomment the selected lines |
| F5, Ctrl+R, Ctrl+Return | Browse Data: refresh |
| Ctrl+PageUp, Ctrl+PageDown | Browse Data: previous / next table |
| Double-click, F2, Enter, typing | Browse Data: edit the cell |
| Double-click on the right border of a header | Fit the column to its widest loaded value |
| Shift+click on a header | Select several columns, to hide them or all others |
| Ctrl+click on a header | Browse Data: add the column to the sort order |
| Escape | Cancel editing a cell; close a dialog |
| Arrow keys, Page Up/Down, Home/End, Ctrl+Home/End | Move in the grid (with Shift: extend the selection) |
| Ctrl+C | Copy the selected cells |
| Ctrl+Shift+C, Ctrl+Alt+C | Copy with headers, copy as SQL |
| Ctrl+V, Ctrl+X | Browse Data: paste into / cut the selected cells |
| Delete, Alt+Delete | Browse Data: empty the selected cells (delete whole selected records) / set them to NULL |
| Ctrl+', Ctrl+Shift+' | Browse Data: copy the value of the cell above / duplicate the record |
| Tab, Shift+Tab | Browse Data: next / previous cell (Tab in the last cell adds a record) |
| Ctrl+Space, Shift+Space | Browse Data: select the column / the row |
| Ctrl+Return | Edit Database Cell: apply |

## Configuration

Settings and the recent files list are stored in
`$XDG_CONFIG_HOME/db_viewer/settings.conf` (usually
`~/.config/db_viewer/settings.conf`; on Windows
`%APPDATA%\db_viewer\settings.conf`). On Linux the file is created with
owner-only permissions (0600). Another file can be used with `-S FILE` or the
environment variable `DB_VIEWER_SETTINGS_FILE` (an absolute path).

The file is a list of `setting=value` lines. These names are also used
by `-o` and `-O` on the command line (INI names in the form
`group/setting=value` work too). Examples: `theme` (system,
light, dark), `language` (system or a language code such as en, en_GB,
de, sv or zh_TW), `null_text`, `prefetch_size`,
`foreign_keys_on_open`, `default_field_type`, `symbol_limit`,
`filter_delay_ms`, `tab_size`, `indent_with_tabs`, `wrap_lines` (never,
word, character, whitespace), `identifier_quotes` (double, grave,
brackets), `auto_completion`, `keywords_upper`, `horizontal_tiling`,
`disable_regex`. Edit > Preferences shows all of them; Export Settings
writes a complete file.

## Security

* No `unsafe` code in this crate (`#![forbid(unsafe_code)]`).
* All identifiers are quoted and all values are bound as parameters; pragma
  names come from a fixed list and pragma values are validated.
* Databases are opened with SQLite's *defensive* mode and
  `trusted_schema = OFF`, so schema objects of an untrusted file cannot call
  functions with side effects. Loading SQLite extensions is not offered, and
  URI file names are not enabled. DB Viewer makes no network connections;
  the Help menu only opens fixed `https://` links (the project's issue page
  with the version numbers filled in) with `xdg-open` (on Windows with
  `explorer`).
* Size limits protect against huge files: SQL files in the editor (64 MiB),
  cell imports (256 MiB), the hex view (64 KiB) and rows collected from
  statements that cannot be paged (100,000).
* Dependencies are pinned and checked against the RustSec/OSV advisory
  database (see [docs/IMPLEMENTATION.md](docs/IMPLEMENTATION.md)).

## Documentation

| File | Contents |
|---|---|
| [CHANGELOG.md](CHANGELOG.md) | What each release contains |
| [docs/Building_Releases.md](docs/Building_Releases.md) | Building and publishing the Linux and Windows releases, step by step |
| [docs/Development_plan.txt](docs/Development_plan.txt) | Goal, current status and next steps |
| [docs/IMPLEMENTATION.md](docs/IMPLEMENTATION.md) | Architecture, design decisions, security, testing |
| [docs/Implemented_Features.txt](docs/Implemented_Features.txt) | What DB Viewer already does |
| [docs/Roadmap.txt](docs/Roadmap.txt) | Planned features and known problems |
| [docs/Intentional_Exclusions.txt](docs/Intentional_Exclusions.txt) | Features left out on purpose (encryption, extensions) and why |
| [docs/Feature_Specification.txt](docs/Feature_Specification.txt) | Reference: the intended features and user interface of DB Viewer |
| [docs/Additional_Feature_Requests.txt](docs/Additional_Feature_Requests.txt) | Feature requests from users |
| [translations/README.md](translations/README.md) | Translations of the interface and how to add a language |
| [images/README.md](images/README.md) | The icons and how they are made |
| [LICENSE](LICENSE) | The licence of DB Viewer (MIT) |
| [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) | Licences of the libraries and fonts built into the program |

## License

DB Viewer is released under the MIT License; see [LICENSE](LICENSE).
The licences of the libraries and fonts built into the program are listed in
[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md); include both files when
distributing the program.
