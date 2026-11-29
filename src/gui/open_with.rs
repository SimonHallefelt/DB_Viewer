//! "Open with": the installed applications (from their desktop entries, as
//! the desktop's own "Open With" list shows them) that can open a file of a MIME type, and
//! starting one with a file. The program is started directly, never
//! through a shell.

use std::path::{Path, PathBuf};

/// An application of a desktop entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Application {
    pub name: String,
    /// The Exec key, still with its quoting and field codes.
    exec: String,
    /// The MIME types it opens.
    mime_types: Vec<String>,
}

/// Most desktop entries read (a guard against unusual folders).
const MAX_ENTRIES: usize = 5000;

/// The MIME type of a file extension used for cell data.
pub fn mime_type(extension: &str) -> &'static str {
    match extension.to_ascii_lowercase().as_str() {
        "txt" => "text/plain",
        "json" => "application/json",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "html" | "htm" => "text/html",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "ico" => "image/vnd.microsoft.icon",
        _ => "application/octet-stream",
    }
}

impl Application {
    /// Whether the application opens files of `mime` (text editors also
    /// open JSON and XML).
    pub fn opens(&self, mime: &str) -> bool {
        let text = matches!(mime, "application/json" | "application/xml" | "image/svg+xml" | "text/html");
        self.mime_types.iter().any(|m| m == mime || (text && m == "text/plain") || (m.ends_with("/*") && mime.starts_with(&m[..m.len() - 1])))
    }

    /// Start the application with `file`.
    pub fn launch(&self, file: &Path) -> Result<(), String> {
        let args = command_line(&self.exec, &self.name, file)?;
        let (program, rest) = args.split_first().ok_or_else(|| crate::trf!("'{name}' has no program to start.", name = self.name))?;
        std::process::Command::new(program)
            .args(rest)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut child| {
                // Reap the process when it exits so it does not linger.
                std::thread::spawn(move || child.wait());
            })
            .map_err(|e| crate::trf!("Could not start '{name}': {e}", name = self.name, e))
    }
}

/// Read a desktop entry: `None` unless it is an application that is shown
/// in menus and can be started with a file.
pub fn parse_desktop_entry(text: &str) -> Option<Application> {
    let mut in_entry = false;
    let (mut name, mut exec, mut mime) = (None, None, Vec::new());
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_entry) else { continue };
        match key.trim() {
            "Type" if value.trim() != "Application" => return None,
            "NoDisplay" | "Hidden" if value.trim() == "true" => return None,
            "Name" => name = Some(value.trim().to_owned()),
            "Exec" => exec = Some(value.trim().to_owned()),
            "MimeType" => mime = value.split(';').map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned).collect(),
            _ => {}
        }
    }
    Some(Application { name: name?, exec: exec?, mime_types: mime })
}

/// The folders with desktop entries: `$XDG_DATA_HOME` and `$XDG_DATA_DIRS`
/// (with their defaults) plus the Flatpak exports.
fn application_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    let data_dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut dirs: Vec<PathBuf> = data_home.into_iter().collect();
    dirs.extend(data_dirs.split(':').map(PathBuf::from).filter(|p| p.is_absolute()));
    dirs.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    if let Some(h) = home {
        dirs.push(h.join(".local/share/flatpak/exports/share"));
    }
    let mut out = Vec::new();
    for d in dirs.into_iter().map(|d| d.join("applications")) {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

/// The installed applications, sorted by name. An entry in an earlier
/// folder hides one with the same file name in a later folder.
pub fn applications() -> Vec<Application> {
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for dir in application_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten().take(MAX_ENTRIES) {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "desktop") || !seen.insert(entry.file_name()) {
                continue;
            }
            // Desktop entries are small; skip anything that is not.
            if entry.metadata().is_ok_and(|m| m.len() > 256 * 1024) {
                continue;
            }
            if let Some(app) = std::fs::read_to_string(&path).ok().as_deref().and_then(parse_desktop_entry) {
                apps.push(app);
            }
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.dedup_by(|a, b| a.name == b.name && a.exec == b.exec);
    apps
}

/// The arguments of an Exec value for `file` (Desktop Entry
/// Specification: quoting, escapes and field codes; without a file field
/// code the file is appended).
pub fn command_line(exec: &str, name: &str, file: &Path) -> Result<Vec<String>, String> {
    // Escapes of the value itself (\s, \n, \t, \r, \\).
    let mut value = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('s') => value.push(' '),
                Some('n') => value.push('\n'),
                Some('t') => value.push('\t'),
                Some('r') => value.push('\r'),
                Some(o) => {
                    value.push('\\');
                    value.push(o);
                }
                None => value.push('\\'),
            }
        } else {
            value.push(c);
        }
    }
    // Split into arguments; double quotes group, and inside them a
    // backslash escapes ", `, $ and \.
    let mut args: Vec<(String, bool)> = Vec::new();
    let (mut current, mut quoted, mut in_quotes, mut started) = (String::new(), false, false, false);
    let mut it = value.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
                quoted = true;
                started = true;
            }
            '\\' if in_quotes => match it.next() {
                Some(e @ ('"' | '`' | '$' | '\\')) => current.push(e),
                Some(o) => {
                    current.push('\\');
                    current.push(o);
                }
                None => current.push('\\'),
            },
            c if c.is_whitespace() && !in_quotes => {
                if started {
                    args.push((std::mem::take(&mut current), quoted));
                    (quoted, started) = (false, false);
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if in_quotes {
        return Err(crate::trf!("The command of '{name}' has an unclosed quote.", name));
    }
    if started {
        args.push((current, quoted));
    }
    // Field codes.
    let file = file.to_string_lossy().into_owned();
    let mut out = Vec::new();
    let mut has_file = false;
    for (arg, _) in args {
        match arg.as_str() {
            "%f" | "%F" | "%u" | "%U" => {
                out.push(file.clone());
                has_file = true;
            }
            "%i" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" | "%k" => {}
            "%c" => out.push(name.to_owned()),
            _ => {
                let mut text = String::new();
                let mut cs = arg.chars();
                while let Some(c) = cs.next() {
                    if c != '%' {
                        text.push(c);
                        continue;
                    }
                    match cs.next() {
                        Some('%') => text.push('%'),
                        Some('f' | 'u') => {
                            text.push_str(&file);
                            has_file = true;
                        }
                        Some('c') => text.push_str(name),
                        // Other codes are dropped.
                        _ => {}
                    }
                }
                out.push(text);
            }
        }
    }
    if !has_file {
        out.push(file);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entries() {
        let entry = "[Desktop Entry]\nType=Application\nName=Text Editor\nName[sv]=Textredigerare\nExec=text-editor %U\nMimeType=text/plain;application/xml;\n[Desktop Action new]\nExec=other\n";
        let app = parse_desktop_entry(entry).unwrap();
        assert_eq!(app.name, "Text Editor");
        assert!(app.opens("text/plain") && app.opens("application/json"), "text editors open JSON");
        assert!(!app.opens("image/png"));
        assert!(parse_desktop_entry("[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n").is_none());
        assert!(parse_desktop_entry("[Desktop Entry]\nType=Link\nName=X\nURL=x\n").is_none());
        let viewer = parse_desktop_entry("[Desktop Entry]\nType=Application\nName=V\nExec=v\nMimeType=image/*;\n").unwrap();
        assert!(viewer.opens("image/png"));
    }

    /// The applications of this computer (run by hand with --ignored).
    #[test]
    #[ignore]
    fn installed_applications() {
        let apps = applications();
        for a in apps.iter().filter(|a| a.opens("text/plain")) {
            println!("{} -> {:?}", a.name, command_line(&a.exec, &a.name, Path::new("/tmp/x.txt")));
        }
        assert!(!apps.is_empty());
    }

    #[test]
    fn exec_lines() {
        let f = Path::new("/tmp/a b.json");
        assert_eq!(command_line("editor %U", "Editor", f).unwrap(), ["editor", "/tmp/a b.json"]);
        assert_eq!(command_line("prog --new-window", "P", f).unwrap(), ["prog", "--new-window", "/tmp/a b.json"]);
        assert_eq!(command_line("\"/opt/my app/run\" --file=%f %i --class %c", "My App", f).unwrap(), ["/opt/my app/run", "--file=/tmp/a b.json", "--class", "My App"]);
        assert_eq!(command_line("sh -c \"echo \\\"\\$HOME\\\"\" %f", "S", f).unwrap(), ["sh", "-c", "echo \"$HOME\"", "/tmp/a b.json"]);
        assert_eq!(command_line("prog 100%%", "P", f).unwrap(), ["prog", "100%", "/tmp/a b.json"]);
        assert!(command_line("prog \"open", "P", f).is_err());
        // Shell syntax is passed on as text, never interpreted.
        assert_eq!(command_line("prog ; rm x", "P", f).unwrap(), ["prog", ";", "rm", "x", "/tmp/a b.json"]);
        assert_eq!(mime_type("JSON"), "application/json");
    }
}
