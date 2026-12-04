//! The differences between the operating systems DB Viewer runs on (Linux
//! and Windows): the standard folders, and opening files and links with the
//! desktop's default application. Programs are always started directly,
//! never through a shell.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The user's home folder (`$HOME`; `%USERPROFILE%` on Windows).
pub fn home_dir() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The folder that holds DB Viewer's settings folder: `$XDG_CONFIG_HOME` or
/// `~/.config` on Linux, `%APPDATA%` on Windows.
pub fn config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(PathBuf::from).filter(|p| p.is_absolute());
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

/// The folders with installed fonts.
pub fn font_dirs() -> Vec<PathBuf> {
    if cfg!(windows) {
        let mut dirs: Vec<PathBuf> = windows_dir().map(|w| w.join("Fonts")).into_iter().collect();
        // Fonts installed for the current user only.
        dirs.extend(std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute()).map(|d| d.join("Microsoft").join("Windows").join("Fonts")));
        return dirs;
    }
    // The folders fontconfig reads by default on Linux.
    let mut dirs = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    dirs.extend(data_home.map(|d| d.join("fonts")));
    dirs.extend(home.map(|h| h.join(".fonts")));
    dirs
}

/// Whether `path` names a file on another computer (Windows: `\\server\share`,
/// `//server/share`, `\\?\UNC\…`) or a device (`\\.\…`). Windows connects
/// to the server as soon as such a path is merely checked, and may send the
/// user's sign-in name and password hash to it. Paths that come from data
/// (cells, project files) are therefore never touched when they are network
/// paths. On Linux these are ordinary local paths: always `false`.
pub fn is_network_path(path: &std::path::Path) -> bool {
    cfg!(windows) && is_windows_network_path(&path.to_string_lossy())
}

/// [`is_network_path`] for a Windows path given as text: every path that
/// starts with two slashes or backslashes, except a long local path
/// (`\\?\C:\…`).
fn is_windows_network_path(path: &str) -> bool {
    let p = path.replace('/', "\\");
    let Some(rest) = p.strip_prefix("\\\\") else { return false };
    let local = rest.strip_prefix("?\\").is_some_and(|r| {
        let b = r.as_bytes();
        b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
    });
    !local
}

/// The program that opens a file or link with its default application, as
/// named in messages.
pub const OPENER: &str = if cfg!(windows) { "explorer" } else { "xdg-open" };

/// Open `target` (an absolute file name or a checked link) with the
/// desktop's default application. Returns once the program is started.
pub fn open_with_default(target: &OsStr) -> std::io::Result<()> {
    let program = if cfg!(windows) { system_program(&["explorer.exe"]) } else { PathBuf::from(OPENER) };
    start(Command::new(program).arg(target))
}

/// Windows: show the system's "Open with" dialog for `file`, so the user
/// can choose any installed application.
pub fn choose_application(file: &OsStr) -> std::io::Result<()> {
    let mut command = Command::new(system_program(&["System32", "rundll32.exe"]));
    command.arg("shell32.dll,OpenAs_RunDLL").arg(file);
    start(&mut command)
}

/// Start a program without input or output, and reap it in the background
/// when it exits so that it does not linger.
pub fn start(command: &mut Command) -> std::io::Result<()> {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|mut child| {
        std::thread::spawn(move || child.wait());
    })
}

/// The Windows folder (`%SystemRoot%`).
fn windows_dir() -> Option<PathBuf> {
    std::env::var_os("SystemRoot").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// A program of the Windows folder by its full path, so that no program of
/// the same name elsewhere is started; just the name if the folder is
/// unknown.
fn system_program(parts: &[&str]) -> PathBuf {
    match windows_dir() {
        Some(dir) => parts.iter().fold(dir, |p, part| p.join(part)),
        None => PathBuf::from(parts[parts.len() - 1]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The standard folders are absolute, and the opener has a name.
    #[test]
    fn folders_and_opener() {
        if let Some(home) = home_dir() {
            assert!(home.is_absolute());
        }
        assert!(font_dirs().iter().all(|d| d.is_absolute()), "{:?}", font_dirs());
        assert!(!OPENER.is_empty());
        if cfg!(windows) {
            assert!(system_program(&["System32", "rundll32.exe"]).ends_with("rundll32.exe"));
        }
    }

    /// Windows network and device paths are recognised; local ones are not.
    #[test]
    fn network_paths() {
        for p in [r"\\server\share\x.db", "//server/share/x.db", r"\\?\UNC\server\share\x.db", r"\\.\pipe\x", r"\/server\share", r"\\?\GLOBALROOT\Device\x"] {
            assert!(is_windows_network_path(p), "{p}");
        }
        for p in [r"C:\data\x.db", "C:/data/x.db", r"\\?\C:\data\x.db", r"\data\x.db", "/home/u/x.db", "x.db", ""] {
            assert!(!is_windows_network_path(p), "{p}");
        }
        // Linux has no network paths of this kind.
        if !cfg!(windows) {
            assert!(!is_network_path(std::path::Path::new("//server/share/x.db")));
        }
    }
}
