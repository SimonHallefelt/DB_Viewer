//! Formats of cell values for the Edit Database Cell dock: JSON and XML
//! validation and pretty-printing, image detection and hex conversion.
//!
//! The parsers only check well-formedness; they build no document tree.
//! Nesting is limited to [`MAX_DEPTH`] levels so that a hostile value cannot
//! exhaust the stack.

use crate::i18n::tr;
use crate::trf;

/// Deepest nesting of JSON arrays/objects and XML elements accepted.
pub const MAX_DEPTH: usize = 512;

/// A syntax error with its position (1-based line and column, counted in
/// characters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl std::fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", trf!("{message} (line {line}, column {column})", message = self.message, line = self.line, column = self.column))
    }
}

fn error_at(text: &str, byte: usize, message: impl Into<String>) -> SyntaxError {
    let before = &text[..byte.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
    SyntaxError { line, column, message: message.into() }
}

// ---------------------------------------------------------------------------
// JSON
// ---------------------------------------------------------------------------

/// Check that `text` is one valid JSON value (RFC 8259).
pub fn check_json(text: &str) -> Result<(), SyntaxError> {
    let mut p = JsonParser { s: text.as_bytes(), pos: 0, text };
    p.ws();
    p.value(0)?;
    p.ws();
    if p.pos < p.s.len() {
        return Err(p.err("Unexpected text after the JSON value"));
    }
    Ok(())
}

struct JsonParser<'a> {
    s: &'a [u8],
    pos: usize,
    text: &'a str,
}

impl JsonParser<'_> {
    fn err(&self, message: &str) -> SyntaxError {
        error_at(self.text, self.pos, message)
    }

    fn ws(&mut self) {
        while self.pos < self.s.len() && matches!(self.s[self.pos], b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.pos).copied()
    }

    fn expect(&mut self, c: u8) -> Result<(), SyntaxError> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(&trf!("Expected '{c}'", c = c as char)))
        }
    }

    fn value(&mut self, depth: usize) -> Result<(), SyntaxError> {
        if depth > MAX_DEPTH {
            return Err(self.err(tr("Too deeply nested")));
        }
        match self.peek() {
            Some(b'{') => {
                self.pos += 1;
                self.ws();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.ws();
                    if self.peek() != Some(b'"') {
                        return Err(self.err(tr("Expected a string as object key")));
                    }
                    self.string()?;
                    self.ws();
                    self.expect(b':')?;
                    self.ws();
                    self.value(depth + 1)?;
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b'}') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err(self.err(tr("Expected ',' or '}'"))),
                    }
                }
            }
            Some(b'[') => {
                self.pos += 1;
                self.ws();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Ok(());
                }
                loop {
                    self.ws();
                    self.value(depth + 1)?;
                    self.ws();
                    match self.peek() {
                        Some(b',') => self.pos += 1,
                        Some(b']') => {
                            self.pos += 1;
                            return Ok(());
                        }
                        _ => return Err(self.err(tr("Expected ',' or ']'"))),
                    }
                }
            }
            Some(b'"') => self.string(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(b't') => self.literal("true"),
            Some(b'f') => self.literal("false"),
            Some(b'n') => self.literal("null"),
            Some(_) => Err(self.err(tr("Expected a JSON value"))),
            None => Err(self.err(tr("Unexpected end of the text"))),
        }
    }

    fn literal(&mut self, word: &str) -> Result<(), SyntaxError> {
        if self.s[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(())
        } else {
            Err(self.err(tr("Expected a JSON value")))
        }
    }

    fn string(&mut self) -> Result<(), SyntaxError> {
        self.pos += 1; // opening quote
        loop {
            match self.peek() {
                None => return Err(self.err(tr("Unterminated string"))),
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(());
                }
                Some(b'\\') => {
                    self.pos += 1;
                    match self.peek() {
                        Some(b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't') => self.pos += 1,
                        Some(b'u') => {
                            self.pos += 1;
                            for _ in 0..4 {
                                if !self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                                    return Err(self.err(tr("Invalid \\u escape")));
                                }
                                self.pos += 1;
                            }
                        }
                        _ => return Err(self.err(tr("Invalid escape sequence"))),
                    }
                }
                Some(c) if c < 0x20 => return Err(self.err(tr("Control character in string"))),
                Some(_) => self.pos += 1,
            }
        }
    }

    fn number(&mut self) -> Result<(), SyntaxError> {
        let digits = |p: &mut Self| {
            let start = p.pos;
            while p.peek().is_some_and(|c| c.is_ascii_digit()) {
                p.pos += 1;
            }
            p.pos > start
        };
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        if self.peek() == Some(b'0') {
            self.pos += 1;
        } else if !digits(self) {
            return Err(self.err(tr("Invalid number")));
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !digits(self) {
                return Err(self.err(tr("Invalid number")));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !digits(self) {
                return Err(self.err(tr("Invalid number")));
            }
        }
        Ok(())
    }
}

/// Pretty-print JSON text with two-space indentation. Returns `None` if
/// the text does not look like a JSON object or array (brackets and
/// strings must be balanced). Values are not otherwise validated; use
/// [`check_json`] for that.
/// JSON with the keys of every object sorted,
/// in compact form. `None` if the text is not valid JSON.
pub fn sort_json_keys(text: &str) -> Option<String> {
    check_json(text).ok()?;
    let mut p = SortParser { s: text.as_bytes(), pos: 0 };
    let mut out = String::with_capacity(text.len());
    p.value(&mut out)?;
    Some(out)
}

/// Re-writes already checked JSON with sorted object keys.
struct SortParser<'a> {
    s: &'a [u8],
    pos: usize,
}

impl SortParser<'_> {
    fn ws(&mut self) {
        while self.pos < self.s.len() && self.s[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    /// The raw text of a string, including its quotes.
    fn string(&mut self) -> Option<String> {
        let start = self.pos;
        self.pos += 1;
        while *self.s.get(self.pos)? != b'"' {
            self.pos += if self.s[self.pos] == b'\\' { 2 } else { 1 };
        }
        self.pos += 1;
        String::from_utf8(self.s[start..self.pos].to_vec()).ok()
    }

    fn value(&mut self, out: &mut String) -> Option<()> {
        self.ws();
        match *self.s.get(self.pos)? {
            b'{' => {
                self.pos += 1;
                let mut members: Vec<(String, String)> = Vec::new();
                loop {
                    self.ws();
                    if self.s.get(self.pos) == Some(&b'}') {
                        self.pos += 1;
                        break;
                    }
                    let key = self.string()?;
                    self.ws();
                    self.pos += 1; // ':'
                    let mut v = String::new();
                    self.value(&mut v)?;
                    members.push((key, v));
                    self.ws();
                    if self.s.get(self.pos) == Some(&b',') {
                        self.pos += 1;
                    }
                }
                members.sort_by(|a, b| a.0.cmp(&b.0));
                out.push('{');
                for (i, (k, v)) in members.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(k);
                    out.push(':');
                    out.push_str(v);
                }
                out.push('}');
            }
            b'[' => {
                self.pos += 1;
                out.push('[');
                let mut first = true;
                loop {
                    self.ws();
                    if self.s.get(self.pos) == Some(&b']') {
                        self.pos += 1;
                        break;
                    }
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    self.value(out)?;
                    self.ws();
                    if self.s.get(self.pos) == Some(&b',') {
                        self.pos += 1;
                    }
                }
                out.push(']');
            }
            b'"' => out.push_str(&self.string()?),
            _ => {
                let start = self.pos;
                while self.pos < self.s.len() && !matches!(self.s[self.pos], b',' | b'}' | b']') && !self.s[self.pos].is_ascii_whitespace() {
                    self.pos += 1;
                }
                out.push_str(std::str::from_utf8(&self.s[start..self.pos]).ok()?);
            }
        }
        Some(())
    }
}

pub fn format_json(text: &str) -> Option<String> {
    let t = text.trim();
    if !(t.starts_with('{') || t.starts_with('[')) {
        return None;
    }
    let mut out = String::with_capacity(t.len() * 2);
    let mut stack: Vec<char> = Vec::new();
    let mut in_string = false;
    let mut escaped = false;
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                stack.push(if c == '{' { '}' } else { ']' });
                out.push(c);
                // Keep empty containers on one line.
                while chars.peek().is_some_and(|n| n.is_whitespace()) {
                    chars.next();
                }
                if chars.peek().is_some_and(|n| *n == '}' || *n == ']') {
                    continue;
                }
                newline(&mut out, stack.len());
            }
            '}' | ']' => {
                if stack.pop() != Some(c) {
                    return None;
                }
                if !(out.ends_with('{') || out.ends_with('[')) {
                    newline(&mut out, stack.len());
                }
                out.push(c);
            }
            ',' => {
                out.push(c);
                newline(&mut out, stack.len());
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    (stack.is_empty() && !in_string).then_some(out)
}

/// Remove the white space outside strings from JSON text (with
/// Auto-format, JSON is compacted when it is saved).
pub fn compact_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    for c in text.chars() {
        if in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// XML
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum XmlToken<'a> {
    /// `<?…?>`, `<!--…-->`, `<![CDATA[…]]>` or `<!DOCTYPE …>`, as written.
    Other(&'a str),
    /// A start tag as written; `empty` for `<a/>`.
    Start { raw: &'a str, empty: bool },
    End(&'a str),
    Text(&'a str),
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == ':'
}

fn is_name_char(c: char) -> bool {
    is_name_start(c) || c.is_numeric() || matches!(c, '-' | '.')
}

/// Check entity and character references in text or an attribute value.
fn check_references(text: &str, base: usize, all: &str) -> Result<(), SyntaxError> {
    let mut rest = text;
    let mut offset = 0;
    while let Some(i) = rest.find('&') {
        let after = &rest[i + 1..];
        let Some(end) = after.find(';') else { return Err(error_at(all, base + offset + i, tr("'&' must start a reference such as &amp;"))) };
        let name = &after[..end];
        let ok = match name.strip_prefix('#') {
            Some(n) => match n.strip_prefix('x') {
                Some(h) => !h.is_empty() && u32::from_str_radix(h, 16).ok().and_then(char::from_u32).is_some(),
                None => !n.is_empty() && n.parse::<u32>().ok().and_then(char::from_u32).is_some(),
            },
            // Named entities other than the predefined ones would need a DTD.
            None => matches!(name, "amp" | "lt" | "gt" | "quot" | "apos"),
        };
        if !ok {
            return Err(error_at(all, base + offset + i, trf!("Unknown reference '&{name};'", name)));
        }
        offset += i + 1 + end + 1;
        rest = &after[end + 1..];
    }
    Ok(())
}

/// Element name of a start or end tag body.
fn tag_name(body: &str) -> &str {
    let end = body.find(|c: char| c.is_whitespace() || c == '/' || c == '>').unwrap_or(body.len());
    &body[..end]
}

/// Check the attributes of a start tag (`rest` is what follows the name).
fn check_attributes(rest: &str, base: usize, all: &str) -> Result<(), SyntaxError> {
    let mut seen: Vec<&str> = Vec::new();
    let bytes = rest;
    let mut i = 0;
    let chars: Vec<(usize, char)> = bytes.char_indices().collect();
    let at = |k: usize| chars.get(k).map(|&(b, _)| b).unwrap_or(bytes.len());
    while i < chars.len() {
        if chars[i].1.is_whitespace() {
            i += 1;
            continue;
        }
        if i > 0 && !chars[i - 1].1.is_whitespace() {
            return Err(error_at(all, base + at(i), tr("Attributes must be separated by white space")));
        }
        let start = i;
        if !is_name_start(chars[i].1) {
            return Err(error_at(all, base + at(i), tr("Invalid attribute name")));
        }
        while i < chars.len() && is_name_char(chars[i].1) {
            i += 1;
        }
        let name = &bytes[at(start)..at(i)];
        if seen.contains(&name) {
            return Err(error_at(all, base + at(start), trf!("Duplicate attribute '{name}'", name)));
        }
        seen.push(name);
        while i < chars.len() && chars[i].1.is_whitespace() {
            i += 1;
        }
        if chars.get(i).map(|c| c.1) != Some('=') {
            return Err(error_at(all, base + at(i), trf!("Attribute '{name}' needs a value", name)));
        }
        i += 1;
        while i < chars.len() && chars[i].1.is_whitespace() {
            i += 1;
        }
        let Some(&(_, quote)) = chars.get(i).filter(|c| c.1 == '"' || c.1 == '\'') else {
            return Err(error_at(all, base + at(i), tr("Attribute values must be quoted")));
        };
        i += 1;
        let value_start = i;
        while i < chars.len() && chars[i].1 != quote {
            if chars[i].1 == '<' {
                return Err(error_at(all, base + at(i), tr("'<' is not allowed in attribute values")));
            }
            i += 1;
        }
        if i >= chars.len() {
            return Err(error_at(all, base + at(value_start), tr("Unterminated attribute value")));
        }
        check_references(&bytes[at(value_start)..at(i)], base + at(value_start), all)?;
        i += 1;
    }
    Ok(())
}

/// Split XML into tokens, checking the syntax of each.
fn xml_tokens(text: &str) -> Result<Vec<(usize, XmlToken<'_>)>, SyntaxError> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < text.len() {
        let rest = &text[pos..];
        if !rest.starts_with('<') {
            let end = rest.find('<').unwrap_or(rest.len());
            let t = &rest[..end];
            if let Some(i) = t.find("]]>") {
                return Err(error_at(text, pos + i, tr("']]>' is not allowed in text")));
            }
            check_references(t, pos, text)?;
            out.push((pos, XmlToken::Text(t)));
            pos += end;
            continue;
        }
        let (end_marker, kind) = if rest.starts_with("<?") {
            ("?>", 0)
        } else if rest.starts_with("<!--") {
            ("-->", 0)
        } else if rest.starts_with("<![CDATA[") {
            ("]]>", 0)
        } else if rest.starts_with("<!") {
            (">", 1) // DOCTYPE, possibly with an internal subset
        } else {
            (">", 2)
        };
        let len = if kind == 1 {
            // Skip a bracketed internal subset: <!DOCTYPE a [ <!ENTITY …> ]>
            let mut depth = 0i32;
            let mut quote: Option<char> = None;
            let mut found = None;
            for (i, c) in rest.char_indices() {
                match (quote, c) {
                    (Some(q), c) if c == q => quote = None,
                    (Some(_), _) => {}
                    (None, '"' | '\'') => quote = Some(c),
                    (None, '[') => depth += 1,
                    (None, ']') => depth -= 1,
                    (None, '>') if depth <= 0 => {
                        found = Some(i + 1);
                        break;
                    }
                    _ => {}
                }
            }
            found
        } else if kind == 2 {
            // A '>' inside a quoted attribute value does not end the tag.
            let mut quote: Option<char> = None;
            let mut found = None;
            for (i, c) in rest.char_indices().skip(1) {
                match (quote, c) {
                    (Some(q), c) if c == q => quote = None,
                    (Some(_), _) => {}
                    (None, '"' | '\'') => quote = Some(c),
                    (None, '<') => return Err(error_at(text, pos + i, tr("'<' inside a tag"))),
                    (None, '>') => {
                        found = Some(i + 1);
                        break;
                    }
                    _ => {}
                }
            }
            found
        } else {
            rest[1..].find(end_marker).map(|i| 1 + i + end_marker.len())
        };
        let Some(len) = len else { return Err(error_at(text, pos, tr("Unterminated markup"))) };
        let raw = &rest[..len];
        if kind == 2 {
            if let Some(body) = raw.strip_prefix("</") {
                let body = &body[..body.len() - 1];
                let name = tag_name(body);
                if name.is_empty() || !name.starts_with(is_name_start) || !name.chars().all(is_name_char) || !body[name.len()..].trim().is_empty() {
                    return Err(error_at(text, pos, tr("Invalid end tag")));
                }
                out.push((pos, XmlToken::End(name)));
            } else {
                let empty = raw.ends_with("/>");
                let body = &raw[1..raw.len() - if empty { 2 } else { 1 }];
                let name = tag_name(body);
                if name.is_empty() || !name.starts_with(is_name_start) || !name.chars().all(is_name_char) {
                    return Err(error_at(text, pos + 1, tr("Invalid element name")));
                }
                check_attributes(&body[name.len()..], pos + 1 + name.len(), text)?;
                out.push((pos, XmlToken::Start { raw, empty }));
            }
        } else {
            if raw.starts_with("<!--") && raw[4..raw.len() - 3].contains("--") {
                return Err(error_at(text, pos, tr("'--' is not allowed inside a comment")));
            }
            out.push((pos, XmlToken::Other(raw)));
        }
        pos += len;
    }
    Ok(out)
}

/// Check that `text` is a well-formed XML document: one root element,
/// matching tags, quoted unique attributes and valid references.
pub fn check_xml(text: &str) -> Result<(), SyntaxError> {
    let tokens = xml_tokens(text)?;
    let mut stack: Vec<&str> = Vec::new();
    let mut roots = 0;
    for (pos, tok) in &tokens {
        match tok {
            XmlToken::Start { raw, empty } => {
                if stack.is_empty() {
                    roots += 1;
                    if roots > 1 {
                        return Err(error_at(text, *pos, tr("There must be exactly one root element")));
                    }
                }
                if !empty {
                    if stack.len() >= MAX_DEPTH {
                        return Err(error_at(text, *pos, tr("Too deeply nested")));
                    }
                    stack.push(tag_name(&raw[1..]));
                }
            }
            XmlToken::End(name) => match stack.pop() {
                Some(open) if open == *name => {}
                Some(open) => return Err(error_at(text, *pos, trf!("Expected </{open}>", open))),
                None => return Err(error_at(text, *pos, format!("</{name}> has no start tag"))),
            },
            XmlToken::Text(t) if stack.is_empty() && !t.trim().is_empty() => {
                return Err(error_at(text, *pos, tr("Text outside the root element")));
            }
            XmlToken::Other(raw) if raw.starts_with("<![CDATA[") && stack.is_empty() => {
                return Err(error_at(text, *pos, tr("CDATA outside the root element")));
            }
            _ => {}
        }
    }
    if let Some(open) = stack.last() {
        return Err(error_at(text, text.len(), format!("<{open}> is not closed")));
    }
    if roots == 0 {
        return Err(error_at(text, 0, tr("There is no root element")));
    }
    Ok(())
}

/// Pretty-print well-formed XML with two-space indentation. Elements that
/// contain only text stay on one line; white space between elements is
/// replaced. Returns `None` if the text is not well-formed.
pub fn format_xml(text: &str) -> Option<String> {
    check_xml(text).ok()?;
    let positioned = xml_tokens(text).ok()?;
    // Where each token starts and ends in `text`.
    let spans: Vec<(usize, usize)> = positioned.iter().enumerate().map(|(k, (p, _))| (*p, positioned.get(k + 1).map_or(text.len(), |(q, _)| *q))).collect();
    let tokens: Vec<XmlToken> = positioned.into_iter().map(|(_, t)| t).collect();
    // The token that ends the element started at `i`.
    let matching_end = |i: usize| {
        let mut depth = 0usize;
        for (k, t) in tokens.iter().enumerate().skip(i) {
            match t {
                XmlToken::Start { empty: false, .. } => depth += 1,
                XmlToken::End(_) => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(k);
                    }
                }
                _ => {}
            }
        }
        None
    };
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    let mut depth = 0usize;
    let line = |out: &mut String, depth: usize, s: &str| {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(s);
    };
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            XmlToken::Start { raw, empty: true } => line(&mut out, depth, raw),
            XmlToken::Start { raw, empty: false } => {
                // An element that contains text (also mixed with elements,
                // such as <p>a <b>b</b> c</p>) is written as it is: added
                // line breaks would change its text.
                if let Some(j) = matching_end(i) {
                    // Text directly in this element (not in a child).
                    let mut level = 0usize;
                    let has_text = tokens[i + 1..j].iter().any(|t| match t {
                        XmlToken::Start { empty: false, .. } => {
                            level += 1;
                            false
                        }
                        XmlToken::End(_) => {
                            level = level.saturating_sub(1);
                            false
                        }
                        XmlToken::Text(x) => level == 0 && !x.trim().is_empty(),
                        _ => false,
                    });
                    if has_text {
                        line(&mut out, depth, &text[spans[i].0..spans[j].1]);
                        i = j + 1;
                        continue;
                    }
                }
                if let Some(XmlToken::End(n)) = tokens.get(i + 1) {
                    line(&mut out, depth, &format!("{raw}</{n}>"));
                    i += 2;
                    continue;
                }
                line(&mut out, depth, raw);
                depth += 1;
            }
            XmlToken::End(name) => {
                depth = depth.saturating_sub(1);
                line(&mut out, depth, &format!("</{name}>"));
            }
            XmlToken::Text(t) => {
                let t = t.trim();
                if !t.is_empty() {
                    line(&mut out, depth, t);
                }
            }
            XmlToken::Other(raw) => line(&mut out, depth, raw),
        }
        i += 1;
    }
    Some(out)
}

/// Remove white space between elements from well-formed XML (the
/// counterpart of [`format_xml`] used when saving). Returns `None` if the
/// text is not well-formed.
pub fn compact_xml(text: &str) -> Option<String> {
    check_xml(text).ok()?;
    let mut out = String::with_capacity(text.len());
    for (_, tok) in xml_tokens(text).ok()? {
        match tok {
            XmlToken::Text(t) if t.trim().is_empty() => {}
            XmlToken::Text(t) => out.push_str(t),
            XmlToken::Start { raw, .. } | XmlToken::Other(raw) => out.push_str(raw),
            XmlToken::End(name) => {
                out.push_str("</");
                out.push_str(name);
                out.push('>');
            }
        }
    }
    Some(out)
}

/// An element of a parsed XML document (see [`parse_xml`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<XmlElement>,
    /// The text directly inside the element (CDATA included), decoded.
    pub text: String,
}

impl XmlElement {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&XmlElement> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlElement> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }
}

/// Replace the predefined entities and character references.
fn decode_references(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find(';').unwrap_or(after.len());
        let name = &after[..end];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => match n.strip_prefix("#x") {
                Some(h) => u32::from_str_radix(h, 16).ok().and_then(char::from_u32),
                None => n.strip_prefix('#').and_then(|d| d.parse().ok()).and_then(char::from_u32),
            },
        };
        out.push(c.unwrap_or('\u{FFFD}'));
        rest = after.get(end + 1..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// The attributes of a start tag body (after the element name). The tag
/// has been checked by [`check_xml`].
fn parse_attributes(rest: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut s = rest.trim_start();
    while let Some(eq) = s.find('=') {
        let name = s[..eq].trim().to_owned();
        let after = s[eq + 1..].trim_start();
        let Some(quote) = after.chars().next() else { break };
        let Some(end) = after[1..].find(quote) else { break };
        out.push((name, decode_references(&after[1..1 + end])));
        s = after[1 + end + 1..].trim_start();
    }
    out
}

/// Parse a well-formed XML document into its root element. Comments,
/// processing instructions and the DOCTYPE are skipped; nesting is limited
/// like in [`check_xml`].
pub fn parse_xml(text: &str) -> Result<XmlElement, SyntaxError> {
    check_xml(text)?;
    let mut stack: Vec<XmlElement> = Vec::new();
    let mut root = None;
    for (_, tok) in xml_tokens(text)? {
        match tok {
            XmlToken::Start { raw, empty } => {
                let body = &raw[1..raw.len() - if empty { 2 } else { 1 }];
                let name = tag_name(body);
                let el = XmlElement { name: name.to_owned(), attributes: parse_attributes(&body[name.len()..]), ..Default::default() };
                if empty {
                    match stack.last_mut() {
                        Some(parent) => parent.children.push(el),
                        None => root = Some(el),
                    }
                } else {
                    stack.push(el);
                }
            }
            XmlToken::End(_) => {
                let Some(el) = stack.pop() else { break };
                match stack.last_mut() {
                    Some(parent) => parent.children.push(el),
                    None => root = Some(el),
                }
            }
            XmlToken::Text(t) => {
                if let Some(el) = stack.last_mut() {
                    el.text.push_str(&decode_references(t));
                }
            }
            XmlToken::Other(raw) => {
                if let (Some(el), Some(data)) = (stack.last_mut(), raw.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>"))) {
                    el.text.push_str(data);
                }
            }
        }
    }
    root.ok_or_else(|| error_at(text, 0, tr("There is no root element")))
}

/// Escape text for XML content and attribute values.
pub fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Keep line breaks and tabs in attribute values.
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            // Other control characters (SQL tabs of a project can contain
            // them) as character references; NUL cannot be
            // stored.
            '\0' => {}
            c if (c as u32) < 0x20 => out.push_str(&format!("&#x{:X};", c as u32)),
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Images and binary data
// ---------------------------------------------------------------------------

/// The image format of a value, recognised by its first bytes.
pub fn image_format(bytes: &[u8]) -> Option<image::ImageFormat> {
    use image::ImageFormat::*;
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(Gif)
    } else if bytes.starts_with(b"BM") && bytes.len() > 18 && is_bmp_header(bytes) {
        Some(Bmp)
    } else if bytes.starts_with(&[0, 0, 1, 0]) && bytes.len() > 6 {
        Some(Ico)
    } else {
        None
    }
}

/// Whether the bytes after "BM" are a BMP file header: text that starts
/// with "BM" is not an image. The size of the info header that
/// follows the 14-byte file header is one of the known BMP versions.
fn is_bmp_header(bytes: &[u8]) -> bool {
    let info = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    let offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
    matches!(info, 12 | 16 | 40 | 52 | 56 | 64 | 108 | 124) && offset >= 14 + info as usize && offset <= bytes.len()
}

/// Decode an image with limits on its size, so that a hostile value cannot
/// use up the memory. Returns RGBA pixels and the size.
pub fn decode_image(bytes: &[u8]) -> Result<(Vec<u8>, [usize; 2]), String> {
    let format = image_format(bytes).ok_or(tr("The data is not a supported image (PNG, JPEG, GIF, BMP or ICO)."))?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().map_err(|e| trf!("The image could not be read: {e}", e))?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Ok((img.into_raw(), size))
}

/// Decode an image (with the limits of [`decode_image`]) and shrink it to
/// at most `max` × `max` pixels, for small previews.
pub fn decode_thumbnail(bytes: &[u8], max: u32) -> Result<(Vec<u8>, [usize; 2]), String> {
    let (pixels, [w, h]) = decode_image(bytes)?;
    let img = image::RgbaImage::from_raw(w as u32, h as u32, pixels).ok_or(tr("The image could not be read."))?;
    let img = if w as u32 > max || h as u32 > max {
        let scale = max as f32 / w.max(h) as f32;
        image::imageops::thumbnail(&img, ((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1))
    } else {
        img
    };
    let size = [img.width() as usize, img.height() as usize];
    Ok((img.into_raw(), size))
}

/// Bytes as hex digits, 16 bytes per line (the editable form of the
/// Binary mode).
pub fn to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 3);
    for (i, chunk) in bytes.chunks(16).enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
        out.push_str(&line.join(" "));
    }
    out
}

/// Parse hex digits (white space between bytes is ignored).
pub fn parse_hex(text: &str) -> Result<Vec<u8>, SyntaxError> {
    let mut out = Vec::with_capacity(text.len() / 3);
    let mut high: Option<(usize, u8)> = None;
    for (i, c) in text.char_indices() {
        if c.is_whitespace() {
            if high.is_some() {
                return Err(error_at(text, i, tr("Each byte needs two hex digits")));
            }
            continue;
        }
        let Some(d) = c.to_digit(16) else { return Err(error_at(text, i, format!("'{c}' is not a hex digit"))) };
        match high.take() {
            Some((_, h)) => out.push(h << 4 | d as u8),
            None => high = Some((i, d as u8)),
        }
    }
    if let Some((i, _)) = high {
        return Err(error_at(text, i, tr("Each byte needs two hex digits")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn json_sort_keys() {
        assert_eq!(sort_json_keys(r#"{ "b": [3, {"z": 1, "a": "x,y"}], "a": null }"#).as_deref(), Some(r#"{"a":null,"b":[3,{"a":"x,y","z":1}]}"#));
        assert_eq!(sort_json_keys("[1, 2]").as_deref(), Some("[1,2]"));
        assert_eq!(sort_json_keys("{bad"), None);
    }

    use super::*;

    /// Formatting XML keeps namespaces, attributes and text.
    #[test]
    fn xml_formatting_keeps_content() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xml xmlns=\"http://www.wipo.int/classifications/ipc/masterfiles\"><note type=\"none\"><noteParagraph><text>Aux fins de  la <b>présente</b> sous-classe</text></noteParagraph></note></xml>";
        let pretty = format_xml(xml).unwrap();
        let compact = compact_xml(&pretty).unwrap();
        assert!(compact.contains("xmlns=\"http://www.wipo.int/classifications/ipc/masterfiles\""), "{compact}");
        assert!(compact.contains("<text>Aux fins de  la <b>présente</b> sous-classe</text>"), "{compact}");
        assert_eq!(compact_xml(&compact).unwrap(), compact);
    }

    #[test]
    fn json_validation() {
        for ok in ["{}", "[]", " {\"a\": [1, -2.5e3, true, false, null, \"x\\n\\u00e9\"]} ", "\"text\"", "0", "-0.5"] {
            assert!(check_json(ok).is_ok(), "{ok}");
        }
        let e = check_json("{\n  \"a\": 1,\n  \"b\": }").unwrap_err();
        assert_eq!((e.line, e.column), (3, 8), "{e}");
        for bad in ["", "{", "[1,]", "{a: 1}", "01", "1.", "\"a\tb\"", "[1] 2", "tru", "'x'", "\"\\q\""] {
            assert!(check_json(bad).is_err(), "{bad}");
        }
        assert!(check_json(&"[".repeat(MAX_DEPTH + 2)).is_err(), "deep nesting is refused");
        assert!(check_json(&format!("{}{}", "[".repeat(100), "]".repeat(100))).is_ok());
    }

    #[test]
    fn json_formatting() {
        assert_eq!(
            format_json(r#"{"a":1,"b":[true,null],"c":{},"d":"x, {y}: \"z\""}"#).unwrap(),
            "{\n  \"a\": 1,\n  \"b\": [\n    true,\n    null\n  ],\n  \"c\": {},\n  \"d\": \"x, {y}: \\\"z\\\"\"\n}"
        );
        assert_eq!(format_json("[ ]").unwrap(), "[]");
        assert!(format_json("{\"a\": [1}").is_none());
        assert!(format_json("plain text").is_none());
        assert!(format_json("{\"open").is_none());
    }

    #[test]
    fn xml_validation() {
        for ok in [
            "<a/>",
            "<?xml version=\"1.0\"?>\n<!-- c --><a x='1' y=\"&amp;&#65;&#x42;\"><b>t &lt; u</b><![CDATA[<raw>]]></a>\n",
            "<!DOCTYPE a [ <!ELEMENT a (#PCDATA)> ]><a>x</a>",
            "<a href=\"x>y\"/>",
        ] {
            assert!(check_xml(ok).is_ok(), "{ok}: {:?}", check_xml(ok));
        }
        let e = check_xml("<a>\n  <b></c>\n</a>").unwrap_err();
        assert_eq!((e.line, e.column, e.message.as_str()), (2, 6, "Expected </b>"));
        for bad in ["", "text", "<a>", "<a></a><b/>", "<a x=1/>", "<a x='1' x='2'/>", "<a>&nbsp;</a>", "<a>&</a>", "<1a/>", "<a><!-- -- --></a>", "x<a/>", "<a b='<'/>"] {
            assert!(check_xml(bad).is_err(), "{bad}");
        }
        let deep = format!("{}{}", "<a>".repeat(MAX_DEPTH + 1), "</a>".repeat(MAX_DEPTH + 1));
        assert!(check_xml(&deep).is_err());
    }

    #[test]
    fn xml_formatting() {
        assert_eq!(
            format_xml("<?xml version=\"1.0\"?><root a=\"1\"><item>one</item><empty/><item></item><x><y>2</y></x></root>").unwrap(),
            "<?xml version=\"1.0\"?>\n<root a=\"1\">\n  <item>one</item>\n  <empty/>\n  <item></item>\n  <x>\n    <y>2</y>\n  </x>\n</root>"
        );
        assert!(format_xml("<a>").is_none());
        let pretty = format_xml("<r><a>1</a><b x=\"y\"/></r>").unwrap();
        assert_eq!(compact_xml(&pretty).unwrap(), "<r><a>1</a><b x=\"y\"/></r>");
        assert_eq!(compact_json("{\n  \"a b\": [1, 2]\n}"), "{\"a b\":[1,2]}");
    }

    #[test]
    fn xml_tree() {
        let doc = parse_xml("<?xml version=\"1.0\"?><p a=\"x &amp; y\" b='&#10;'><c n=\"1\"/><c n=\"2\">t&lt;u<![CDATA[<v>]]></c><!-- x --></p>").unwrap();
        assert_eq!(doc.name, "p");
        assert_eq!(doc.attr("a"), Some("x & y"));
        assert_eq!(doc.attr("b"), Some("\n"));
        let cs: Vec<_> = doc.children_named("c").collect();
        assert_eq!(cs.len(), 2);
        assert_eq!(cs[1].attr("n"), Some("2"));
        assert_eq!(cs[1].text, "t<u<v>");
        let text = "a<b>\"c\"&'\n\t";
        let round = parse_xml(&format!("<r v=\"{}\">{}</r>", xml_escape(text), xml_escape(text))).unwrap();
        assert_eq!((round.attr("v"), round.text.as_str()), (Some(text), text));
        assert!(parse_xml("<a>").is_err());
    }

    #[test]
    fn hex_round_trip() {
        let bytes: Vec<u8> = (0..=40).collect();
        let hex = to_hex(&bytes);
        assert_eq!(hex.lines().count(), 3);
        assert!(hex.starts_with("00 01 02"));
        assert_eq!(parse_hex(&hex).unwrap(), bytes);
        assert_eq!(parse_hex("de AD\nbeEF").unwrap(), [0xDE, 0xAD, 0xBE, 0xEF]);
        assert!(parse_hex("ABC").is_err());
        assert!(parse_hex("A B").is_err());
        assert_eq!(parse_hex("0G").unwrap_err().column, 2);
    }

    #[test]
    fn images_are_recognised_and_decoded() {
        // A 2×1 PNG made by the image crate itself.
        let mut png = Vec::new();
        image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(image_format(&png), Some(image::ImageFormat::Png));
        let (pixels, size) = decode_image(&png).unwrap();
        assert_eq!(size, [2, 1]);
        assert_eq!(&pixels[..4], &[255, 0, 0, 255]);
        assert_eq!(image_format(b"GIF89a....."), Some(image::ImageFormat::Gif));
        assert_eq!(image_format(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(image::ImageFormat::Jpeg));
        assert_eq!(image_format(b"hello"), None);
        // Text that starts with "BM" is no BMP image.
        assert_eq!(image_format(b"BMD and some more text that is long"), None);
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&58u32.to_le_bytes());
        bmp.extend_from_slice(&[0; 4]);
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.resize(58, 0);
        assert_eq!(image_format(&bmp), Some(image::ImageFormat::Bmp));
        assert!(decode_image(b"\x89PNG\r\n\x1a\nbroken").is_err());
    }
}
