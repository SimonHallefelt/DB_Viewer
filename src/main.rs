//! DB Viewer entry point.
//!
//! Without a subcommand the graphical application is started, optionally
//! opening a database file (`db_viewer [FILE]`). The subcommands
//! offer quick read-only inspection from the terminal.
//!
//! On Windows, `db_viewer.exe` is a desktop application that opens no
//! console window; built with the feature `console` it is the terminal
//! program `db_viewer-cli.exe`, whose subcommands print their output.
#![cfg_attr(all(windows, not(feature = "console")), windows_subsystem = "windows")]

use clap::{Parser, Subcommand};
use db_viewer::db::{DataQuery, Database, ObjectKind, StatementOutcome};
use db_viewer::gui::{self, StartOptions};
use db_viewer::sql::value_display;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "db_viewer", version, about = "DB Viewer - view and edit SQLite databases")]
#[command(args_conflicts_with_subcommands = true, disable_version_flag = true)]
struct Cli {
    /// Open this SQLite database, this project file (*.sqbpro), or import
    /// this CSV file into an in-memory database.
    #[arg(value_name = "DATABASE|PROJECT|CSV-FILE")]
    database: Option<PathBuf>,

    /// Open the database read-only.
    #[arg(short = 'R', long = "read-only")]
    read_only: bool,

    /// Execute this SQL file after opening the database (can be repeated).
    #[arg(short = 's', long = "sql", value_name = "FILE")]
    sql: Vec<PathBuf>,

    /// Browse this table, or use it as target of a data import.
    #[arg(short = 't', long = "table", value_name = "TABLE")]
    table: Option<String>,

    /// Import this CSV file into the passed database or into a new
    /// in-memory database (can be repeated).
    #[arg(long = "import-csv", value_name = "FILE")]
    import_csv: Vec<PathBuf>,

    /// Exit after running the SQL files and imports (without the window);
    /// the changes are written to the database.
    #[arg(short = 'q', long = "quit")]
    quit: bool,

    /// Run the application based on this settings file.
    #[arg(short = 'S', long = "settings", value_name = "SETTINGS_FILE")]
    settings: Option<PathBuf>,

    /// Run the application with this setting temporarily set to a value
    /// (setting=value with the names of DB Viewer's settings file, or
    /// group/setting=value with INI names; see README.md).
    #[arg(short = 'o', long = "option", value_name = "GROUP/SETTING=VALUE")]
    option: Vec<String>,

    /// Run the application saving this value for this setting.
    #[arg(short = 'O', long = "save-option", value_name = "GROUP/SETTING=VALUE")]
    save_option: Vec<String>,

    /// Display the current version.
    #[arg(short = 'v', long = "version", action = clap::ArgAction::Version)]
    version: (),

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Show general information about a database.
    Info { database: PathBuf },
    /// List the tables and views of a database with their row counts.
    Tables { database: PathBuf },
    /// Print the schema (CREATE statements) of a database.
    Schema { database: PathBuf },
    /// Print the rows of a table or view.
    View {
        database: PathBuf,
        table: String,
        /// Number of rows per page.
        #[arg(short = 's', long = "size", default_value_t = 100)]
        page_size: usize,
        /// Page number (starting at 1).
        #[arg(short = 'p', long = "page", default_value_t = 1)]
        page: usize,
    },
    /// Execute SQL and print the result. The database is opened read-only
    /// unless --write is given (changes are then committed).
    Query {
        database: PathBuf,
        sql: String,
        /// Allow modifications.
        #[arg(long)]
        write: bool,
    },
}

fn print_table(columns: &[String], rows: &[Vec<String>]) {
    let mut widths: Vec<usize> = columns.iter().map(|c| c.chars().count()).collect();
    for row in rows {
        for (i, v) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(i) {
                *w = (*w).max(v.chars().count().min(60));
            }
        }
    }
    let fmt_row = |values: &[String]| -> String {
        values
            .iter()
            .zip(&widths)
            .map(|(v, w)| {
                let v: String = v.replace(['\n', '\r', '\t'], " ").chars().take(60).collect();
                format!("{v:<w$}", w = *w)
            })
            .collect::<Vec<_>>()
            .join(" | ")
    };
    println!("{}", fmt_row(columns));
    println!("{}", widths.iter().map(|w| "-".repeat(*w)).collect::<Vec<_>>().join("-+-"));
    for row in rows {
        println!("{}", fmt_row(row));
    }
}

fn run_command(command: Command) -> Result<(), String> {
    let open = |path: &PathBuf, read_only: bool| Database::open(path, read_only).map_err(|e| e.to_string());
    match command {
        Command::Info { database } => {
            let db = open(&database, true)?;
            let schema = db.schema().map_err(|e| e.to_string())?;
            let pragma = |name: &str| db.read_pragma(name).map(|v| value_display(&v, "NULL")).unwrap_or_default();
            println!("File:          {}", database.display());
            println!("File size:     {} bytes", db.file_size());
            println!("SQLite:        {}", Database::sqlite_version());
            println!("Page size:     {}", pragma("page_size"));
            println!("Journal mode:  {}", pragma("journal_mode"));
            println!("User version:  {}", pragma("user_version"));
            for kind in ObjectKind::ALL {
                println!("{:<14} {}", format!("{}:", kind.plural_label()), schema.of_kind(kind).count());
            }
        }
        Command::Tables { database } => {
            let db = open(&database, true)?;
            let schema = db.schema().map_err(|e| e.to_string())?;
            let mut rows = Vec::new();
            for obj in schema.browsable() {
                let source = db.browse_source(&schema, &obj.qualified_name()).ok_or("unknown table")?;
                let q = DataQuery::new(source);
                let cols = db.source_columns(&q.source).map_err(|e| e.to_string())?;
                let count = db.count_rows(&q, &cols).map(|n| n.to_string()).unwrap_or_else(|e| format!("error: {e}"));
                rows.push(vec![obj.name.clone(), obj.kind.label().to_owned(), cols.len().to_string(), count]);
            }
            print_table(&["Name".into(), "Type".into(), "Columns".into(), "Rows".into()], &rows);
        }
        Command::Schema { database } => {
            let db = open(&database, true)?;
            let schema = db.schema().map_err(|e| e.to_string())?;
            for obj in &schema.objects {
                if let Some(sql) = &obj.sql {
                    println!("{sql};");
                }
            }
        }
        Command::View { database, table, page_size, page } => {
            let db = open(&database, true)?;
            let schema = db.schema().map_err(|e| e.to_string())?;
            let source = db.browse_source(&schema, &table).ok_or_else(|| format!("No table or view named '{table}'."))?;
            let q = DataQuery::new(source);
            let cols = db.source_columns(&q.source).map_err(|e| e.to_string())?;
            let total = db.count_rows(&q, &cols).map_err(|e| e.to_string())?;
            let page_size = page_size.max(1);
            let offset = page.max(1).saturating_sub(1).saturating_mul(page_size);
            let rows = db.fetch_rows(&q, &cols, offset, page_size).map_err(|e| e.to_string())?;
            let text: Vec<Vec<String>> = rows.iter().map(|r| r.values.iter().map(|v| value_display(v, "NULL")).collect()).collect();
            print_table(&cols, &text);
            let pages = total.div_ceil(page_size).max(1);
            println!("\nPage {} of {pages} ({total} rows)", page.max(1));
        }
        Command::Query { database, sql, write } => {
            let mut db = open(&database, !write)?;
            for range in db_viewer::sql::split_statements(&sql) {
                let stmt = &sql[range];
                match db.execute_user_statement(stmt, 1_000_000).map_err(|e| e.to_string())? {
                    StatementOutcome::Query { sql: q } => {
                        let q = DataQuery::new(db_viewer::db::DataSource::Query { sql: q });
                        let cols = db.source_columns(&q.source).map_err(|e| e.to_string())?;
                        let rows = db.fetch_rows(&q, &cols, 0, usize::MAX >> 1).map_err(|e| e.to_string())?;
                        let text: Vec<Vec<String>> = rows.iter().map(|r| r.values.iter().map(|v| value_display(v, "NULL")).collect()).collect();
                        print_table(&cols, &text);
                    }
                    StatementOutcome::Rows { columns, rows, .. } => {
                        let text: Vec<Vec<String>> = rows.iter().map(|r| r.iter().map(|v| value_display(v, "NULL")).collect()).collect();
                        print_table(&columns, &text);
                    }
                    StatementOutcome::Changes { rows_affected } => println!("{rows_affected} rows affected"),
                }
            }
            if write {
                db.write_changes().map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

/// `-q/--quit`: open the database (or an in-memory one), import the CSV
/// files, run the SQL files, write the changes and exit without a window.
fn run_without_window(database: Option<PathBuf>, read_only: bool, sql_files: &[PathBuf], table: Option<&str>, csv_files: &[PathBuf]) -> Result<(), String> {
    let mut db = match &database {
        Some(path) => Database::open(path, read_only).map_err(|e| e.to_string())?,
        None => Database::open_in_memory().map_err(|e| e.to_string())?,
    };
    for csv in csv_files {
        let name = table.map(str::to_owned).unwrap_or_else(|| csv.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "imported".into()));
        let schema = db.schema().map_err(|e| e.to_string())?;
        let opts = db_viewer::import_export::CsvOptions {
            separator: if csv.extension().is_some_and(|e| e.eq_ignore_ascii_case("tsv")) { '\t' } else { ',' },
            ..Default::default()
        };
        let n = db_viewer::import_export::import_csv(&mut db, &schema, db_viewer::import_export::CsvSource::File(csv), &name, &opts)
            .map_err(|e| format!("{}: {e}", csv.display()))?;
        println!("{}: {n} rows imported into '{name}'", csv.display());
    }
    for file in sql_files {
        let sql = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let statements = db_viewer::sql::split_statements(&sql);
        for range in &statements {
            db.execute_user_statement(&sql[range.clone()], 0).map_err(|e| format!("{}: {e}", file.display()))?;
        }
        println!("{}: {} statements executed", file.display(), statements.len());
    }
    if !read_only {
        db.write_changes().map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Some(path) = &cli.settings {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        db_viewer::config::set_settings_file(path);
    }
    if let Err(e) = db_viewer::config::apply_command_line_options(&cli.option, &cli.save_option) {
        eprintln!("Error: {e}");
        return ExitCode::FAILURE;
    }
    // A CSV file as argument is imported into an in-memory database.
    let mut database = cli.database;
    let mut import_csv = cli.import_csv;
    if database.as_ref().is_some_and(|p| p.extension().is_some_and(|e| ["csv", "tsv"].iter().any(|x| e.eq_ignore_ascii_case(x)))) {
        import_csv.insert(0, database.take().unwrap_or_default());
    }
    for file in cli.sql.iter().chain(&import_csv) {
        if !file.is_file() {
            eprintln!("Error: the file {} does not exist", file.display());
            return ExitCode::FAILURE;
        }
    }
    let result = match cli.command {
        Some(command) => run_command(command),
        None if cli.quit => run_without_window(database, cli.read_only, &cli.sql, cli.table.as_deref(), &import_csv),
        None => gui::run(StartOptions { database, read_only: cli.read_only, sql_files: cli.sql, table: cli.table, import_csv }),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            ExitCode::FAILURE
        }
    }
}
