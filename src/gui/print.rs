//! Print (Ctrl+P, File > Print): the table of Browse Data or
//! the SQL of the editor is written as an HTML page and opened in the web
//! browser, whose print dialog opens by itself. The page is written to a
//! file only the user can read, in `$XDG_RUNTIME_DIR` when set; the
//! previous print file is removed when the next one is made.

use crate::cell_format::xml_escape;
use crate::trf;
use std::io::Write as _;
use std::path::{Path, PathBuf};

/// Most rows of a table that are printed.
pub const MAX_PRINT_ROWS: usize = 10_000;

/// An HTML page with a table.
pub fn table_html(title: &str, headers: &[String], rows: &[Vec<String>], note: Option<&str>) -> String {
    let mut body = String::from("<table>\n<thead><tr>");
    for h in headers {
        body.push_str(&format!("<th>{}</th>", xml_escape(h)));
    }
    body.push_str("</tr></thead>\n<tbody>\n");
    for row in rows {
        body.push_str("<tr>");
        for v in row {
            body.push_str(&format!("<td>{}</td>", xml_escape(v)));
        }
        body.push_str("</tr>\n");
    }
    body.push_str("</tbody>\n</table>\n");
    if let Some(n) = note {
        body.push_str(&format!("<p class=\"note\">{}</p>\n", xml_escape(n)));
    }
    page(title, &body)
}

/// An HTML page with preformatted text (SQL).
pub fn text_html(title: &str, text: &str) -> String {
    page(title, &format!("<pre>{}</pre>\n", xml_escape(text)))
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{t}</title>\n<style>\n\
         body {{ font-family: sans-serif; font-size: 10pt; }}\n\
         table {{ border-collapse: collapse; }}\n\
         th, td {{ border: 1px solid #999; padding: 2px 5px; text-align: left; vertical-align: top; white-space: pre-wrap; }}\n\
         th {{ background: #e6e6e6; }}\n\
         pre {{ font-family: monospace; white-space: pre-wrap; }}\n\
         .note {{ color: #666; }}\n\
         </style></head>\n<body onload=\"window.print()\">\n<h3>{t}</h3>\n{body}</body></html>\n",
        t = xml_escape(title)
    )
}

/// Write the page to a new private file and open it in the web browser.
/// Returns the file, so it can be removed later.
pub fn print_html(html: &str, previous: Option<&Path>) -> Result<PathBuf, String> {
    open_private_file("print", "html", html.as_bytes(), previous)
}

/// Write `bytes` to a new file that only the user can read (in
/// `$XDG_RUNTIME_DIR` when set) and open it in the default application.
/// `previous`, an earlier such file, is removed first.
pub fn open_private_file(kind: &str, extension: &str, bytes: &[u8], previous: Option<&Path>) -> Result<PathBuf, String> {
    let path = write_private_file(kind, extension, bytes, previous)?;
    super::open_file_in_browser(&path)?;
    Ok(path)
}

/// Write `bytes` to a new file that only the user can read (in
/// `$XDG_RUNTIME_DIR` when there is one); the previous one is removed.
pub fn write_private_file(kind: &str, extension: &str, bytes: &[u8], previous: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = previous {
        let _ = std::fs::remove_file(p);
    }
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_dir()).unwrap_or_else(std::env::temp_dir);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = dir.join(format!("db_viewer_{kind}_{}_{stamp}.{extension}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|e| trf!("Could not create the print file: {e}", e))?;
    file.write_all(bytes).map_err(|e| trf!("Could not write the print file: {e}", e))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_escaped() {
        let html = table_html("t <1>", &["a&b".into()], &[vec!["<script>x</script>".into()]], Some("first 1 of 2 rows"));
        assert!(html.contains("<th>a&amp;b</th>") && html.contains("<td>&lt;script&gt;x&lt;/script&gt;</td>"));
        assert!(html.contains("<title>t &lt;1&gt;</title>") && html.contains("first 1 of 2 rows"));
        assert_eq!(html.matches("<script").count(), 0);
        assert!(text_html("q", "SELECT 1 < 2;").contains("<pre>SELECT 1 &lt; 2;</pre>"));
    }
}
