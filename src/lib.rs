//! DB Viewer: a graphical program for viewing and editing SQLite
//! databases, written in Rust.
//!
//! * [`cell_format`] – JSON/XML checks and formatting, images and hex for
//!   the Edit Database Cell dock
//! * [`db`] – database access, schema model, change tracking (savepoints)
//! * [`geometry`] – SpatiaLite geometries as SVG (a display format)
//! * [`sql`] – SQL tokenizer, statement splitting, quoting and filters
//! * [`table_def`] – `CREATE TABLE` parser used by Modify Table
//! * [`import_export`] – CSV import/export, SQL dumps and JSON export
//! * [`config`] – persisted user preferences
//! * [`i18n`] – translations of the user interface
//! * [`project`] – project files (.sqbpro)
//! * [`text_encoding`] – text encodings for Browse Data (Set Encoding)
//! * [`platform`] – differences between Linux and Windows (folders,
//!   opening files and links)
//! * [`gui`] – the egui based user interface

#![forbid(unsafe_code)]

pub mod cell_format;
pub mod config;
pub mod db;
pub mod geometry;
pub mod gui;
pub mod i18n;
pub mod import_export;
pub mod platform;
pub mod project;
pub mod sql;
pub mod table_def;
pub mod text_encoding;

/// Tests: an empty folder for test databases and files, inside the
/// project's `test_db/` folder (`test_db/tmp_<name>_<process id>`). The
/// test removes it when it is done. The path is absolute also on Windows,
/// where a project path from another system can lack the drive letter.
#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("test_db").join(format!("tmp_{name}_{}", std::process::id()));
    let dir = std::path::absolute(&dir).unwrap_or(dir);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("test folder can be created");
    dir
}
