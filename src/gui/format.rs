//! Column formats of the data grid: display formats (SQL
//! expressions that change how values are shown), the default style of a
//! column (Format toolbar) and conditional formats (a style for rows that
//! meet a condition in filter syntax).

use crate::i18n::tr;
use crate::sql::quote_ident;
use eframe::egui::Color32;

/// How the values of a column are shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisplayFormat {
    Decimal,
    Exponent,
    HexBlob,
    HexNumber,
    Octal,
    Round,
    /// Seconds since 2001-01-01 00:00 UTC.
    Seconds2001,
    /// Milliseconds since 1970-01-01 00:00 UTC.
    Millis1970,
    /// Ticks of 100 nanoseconds since 0001-01-01 00:00.
    Ticks0001,
    JulianDay,
    UnixEpoch,
    UnixEpochLocal,
    /// Microseconds since 1601-01-01 00:00 UTC.
    Micros1601,
    Micros1601Local,
    /// Days (with a fraction for the time) since 1899-12-30 00:00.
    Days1899,
    DayMonthYear,
    Lower,
    Upper,
    /// A 16-byte binary GUID as text (the first three groups stored little-endian).
    Guid,
    /// A SpatiaLite geometry as an SVG picture (see `geometry.rs`).
    GeometrySvg,
    /// The value as JSON (`json()`).
    Json,
    /// An SQL expression typed by the user; it refers to the column by name.
    Custom(String),
}

impl DisplayFormat {
    /// The predefined formats, in the order of the dialog.
    pub const PREDEFINED: [DisplayFormat; 21] = [
        DisplayFormat::Decimal,
        DisplayFormat::Exponent,
        DisplayFormat::HexBlob,
        DisplayFormat::HexNumber,
        DisplayFormat::Octal,
        DisplayFormat::Round,
        DisplayFormat::Seconds2001,
        DisplayFormat::Millis1970,
        DisplayFormat::Ticks0001,
        DisplayFormat::JulianDay,
        DisplayFormat::UnixEpoch,
        DisplayFormat::UnixEpochLocal,
        DisplayFormat::Micros1601,
        DisplayFormat::Micros1601Local,
        DisplayFormat::Days1899,
        DisplayFormat::DayMonthYear,
        DisplayFormat::Lower,
        DisplayFormat::Upper,
        DisplayFormat::Guid,
        DisplayFormat::GeometrySvg,
        DisplayFormat::Json,
    ];

    pub fn label(&self) -> &str {
        match self {
            DisplayFormat::Decimal => tr("Decimal number"),
            DisplayFormat::Exponent => tr("Exponent notation"),
            DisplayFormat::HexBlob => tr("Hex blob"),
            DisplayFormat::HexNumber => tr("Hex number"),
            DisplayFormat::Octal => tr("Octal number"),
            DisplayFormat::Round => tr("Round number"),
            DisplayFormat::Seconds2001 => tr("Seconds since 2001 to date"),
            DisplayFormat::Millis1970 => tr("Milliseconds since 1970 to date"),
            DisplayFormat::Ticks0001 => tr("Ticks (100 ns) since year 1 to date"),
            DisplayFormat::JulianDay => tr("Julian day number to date"),
            DisplayFormat::UnixEpoch => tr("Seconds since 1970 to date"),
            DisplayFormat::UnixEpochLocal => tr("Seconds since 1970 to local time"),
            DisplayFormat::Micros1601 => tr("Microseconds since 1601 to date"),
            DisplayFormat::Micros1601Local => tr("Microseconds since 1601 to local time"),
            DisplayFormat::Guid => tr("16-byte GUID to text"),
            DisplayFormat::GeometrySvg => tr("SpatiaLite geometry as an SVG picture"),
            DisplayFormat::Json => "JSON",
            DisplayFormat::Days1899 => tr("Days since 1899-12-30 to date"),
            DisplayFormat::DayMonthYear => tr("Date as dd/mm/yyyy"),
            DisplayFormat::Lower => tr("Lower case"),
            DisplayFormat::Upper => tr("Upper case"),
            DisplayFormat::Custom(_) => tr("Custom"),
        }
    }

    /// The SQL expression that shows `column` in this format.
    pub fn expression(&self, column: &str) -> String {
        let c = quote_ident(column);
        match self {
            DisplayFormat::Decimal => format!("printf('%d', {c})"),
            DisplayFormat::Exponent => format!("printf('%e', {c})"),
            DisplayFormat::HexBlob => format!("hex({c})"),
            DisplayFormat::HexNumber => format!("printf('0x%x', {c})"),
            DisplayFormat::Octal => format!("printf('%o', {c})"),
            DisplayFormat::Round => format!("round({c})"),
            DisplayFormat::Seconds2001 => format!("datetime('2001-01-01', {c} || ' seconds')"),
            DisplayFormat::Millis1970 => format!("strftime('%Y-%m-%d %H:%M:%f', {c} / 1000.0, 'unixepoch')"),
            DisplayFormat::Ticks0001 => format!("datetime({c} / 10000000 - 62135596800, 'unixepoch')"),
            DisplayFormat::JulianDay => format!("datetime({c})"),
            DisplayFormat::UnixEpoch => format!("datetime({c}, 'unixepoch')"),
            DisplayFormat::UnixEpochLocal => format!("datetime({c}, 'unixepoch', 'localtime')"),
            DisplayFormat::Micros1601 => format!("datetime({c} / 1e6 - 11644473600, 'unixepoch')"),
            DisplayFormat::Micros1601Local => format!("datetime({c} / 1e6 - 11644473600, 'unixepoch', 'localtime')"),
            DisplayFormat::Guid => {
                let part = |start: usize, len: usize| format!("substr(hex({c}), {start}, {len})");
                format!(
                    "{} || {} || {} || {} || '-' || {} || {} || '-' || {} || {} || '-' || {} || '-' || {}",
                    part(7, 2), part(5, 2), part(3, 2), part(1, 2), part(11, 2), part(9, 2), part(15, 2), part(13, 2), part(17, 4), part(21, 12)
                )
            }
            DisplayFormat::Json => format!("json({c})"),
            DisplayFormat::GeometrySvg => format!("geom_to_svg({c})"),
            DisplayFormat::Days1899 => format!("datetime('1899-12-30', {c} || ' days')"),
            DisplayFormat::DayMonthYear => format!("strftime('%d/%m/%Y', {c})"),
            DisplayFormat::Lower => format!("lower({c})"),
            DisplayFormat::Upper => format!("upper({c})"),
            DisplayFormat::Custom(expr) => expr.trim().to_owned(),
        }
    }

    /// Stable name for saving (project files).
    pub fn key(&self) -> &'static str {
        match self {
            DisplayFormat::Decimal => "decimal",
            DisplayFormat::Exponent => "exponent",
            DisplayFormat::HexBlob => "hexblob",
            DisplayFormat::HexNumber => "hex",
            DisplayFormat::Octal => "octal",
            DisplayFormat::Round => "round",
            DisplayFormat::Seconds2001 => "appleDate",
            DisplayFormat::Millis1970 => "javaEpoch",
            DisplayFormat::Ticks0001 => "dotNetTicks",
            DisplayFormat::JulianDay => "julian",
            DisplayFormat::UnixEpoch => "epoch",
            DisplayFormat::UnixEpochLocal => "epochLocalTime",
            DisplayFormat::Micros1601 => "webkitEpoch",
            DisplayFormat::Micros1601Local => "webkitEpochLocalTime",
            DisplayFormat::Guid => "guid",
            DisplayFormat::GeometrySvg => "geomToSVG",
            DisplayFormat::Json => "json",
            DisplayFormat::Days1899 => "windowsDate",
            DisplayFormat::DayMonthYear => "ddmmyyyydate",
            DisplayFormat::Lower => "lower",
            DisplayFormat::Upper => "upper",
            DisplayFormat::Custom(_) => "custom",
        }
    }

    pub fn from_key(key: &str, custom: &str) -> Option<DisplayFormat> {
        if key == "custom" {
            return Some(DisplayFormat::Custom(custom.to_owned()));
        }
        // Alternative names of two formats.
        let key = match key {
            "winDate" => "windowsDate",
            "ddmmyyyyDate" => "ddmmyyyydate",
            k => k,
        };
        Self::PREDEFINED.into_iter().find(|f| f.key() == key)
    }
}

/// Check a custom display format expression of `column`: it is
/// the column itself or contains a function call applied to the column
/// (written quoted, or plain when the name is a plain identifier).
pub fn check_custom_expression(expr: &str, column: &str) -> Result<(), String> {
    let expr = expr.trim();
    if expr.is_empty() {
        return Err(tr("Please enter an SQL expression.").into());
    }
    if expr.contains(';') {
        return Err(tr("The expression must not contain ';'.").into());
    }
    let quoted = quote_ident(column);
    if expr == quoted || expr == column {
        return Ok(());
    }
    let plain = column.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && column.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let name = if plain { format!("(?:{}|\\b{}\\b)", regex::escape(&quoted), regex::escape(column)) } else { regex::escape(&quoted) };
    let call = regex::RegexBuilder::new(&format!("[a-z]+[a-z_0-9]* *\\(.*{name}.*\\)")).case_insensitive(true).dot_matches_new_line(true).build();
    match call {
        Ok(re) if re.is_match(expr) => Ok(()),
        _ => Err(crate::trf!("Custom display format must contain a function call applied to {column}", column = quoted)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HAlign {
    Left,
    Center,
    Right,
    /// Justified text. Cells show a single line, so it
    /// looks like left alignment.
    Justify,
}

impl HAlign {
    pub fn key(self) -> &'static str {
        match self {
            HAlign::Left => "left",
            HAlign::Center => "center",
            HAlign::Right => "right",
            HAlign::Justify => "justify",
        }
    }

    pub fn from_key(key: &str) -> Option<HAlign> {
        [HAlign::Left, HAlign::Center, HAlign::Right, HAlign::Justify].into_iter().find(|a| a.key() == key)
    }
}

/// Font, colours and alignment of cells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub fg: Option<Color32>,
    pub bg: Option<Color32>,
    /// `None`: numbers right, everything else left.
    pub align: Option<HAlign>,
    /// Font size in points (`None`: the size of the grid).
    pub font_size: Option<u8>,
    /// An installed font family (`None`: the font of the grid).
    pub font_family: Option<String>,
}

/// Font sizes that can be chosen for cells.
pub const CELL_FONT_SIZES: std::ops::RangeInclusive<u8> = 6..=24;

/// The egui text size for a font size in points; 10 pt is egui's
/// normal 14-point body text.
pub fn cell_text_size(points: u8) -> f32 {
    f32::from(points) * 1.4
}

impl CellStyle {
    pub fn is_default(&self) -> bool {
        *self == CellStyle::default()
    }
}

/// A style for the cells of a column whose row meets `condition`
/// (filter syntax, e.g. `>100` or `/^A/`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CondFormat {
    pub condition: String,
    pub style: CellStyle,
}

/// The formats of one column.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnFormat {
    pub display: Option<DisplayFormat>,
    /// The style of cells that meet none of the conditions.
    pub style: CellStyle,
    /// Conditional formats; the first one whose condition is met applies.
    pub conditions: Vec<CondFormat>,
}

impl ColumnFormat {
    pub fn is_default(&self) -> bool {
        *self == ColumnFormat::default()
    }
}

/// `#rrggbb` for saving colours.
pub fn color_to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

pub fn color_from_hex(s: &str) -> Option<Color32> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

#[cfg(test)]
mod tests {
    #[test]
    fn guid_webkit_and_json_formats() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE g (v); INSERT INTO g VALUES (x'33221100554477668899AABBCCDDEEFF');").unwrap();
        let eval = |f: DisplayFormat| -> String { conn.query_row(&format!("SELECT {} FROM g", f.expression("v")), [], |r| r.get(0)).unwrap() };
        assert_eq!(eval(DisplayFormat::Guid), "00112233-4455-6677-8899-AABBCCDDEEFF");
        conn.execute_batch("UPDATE g SET v = 13253932800000000;").unwrap();
        assert_eq!(eval(DisplayFormat::Micros1601), "2021-01-01 00:00:00");
        conn.execute_batch("UPDATE g SET v = '{ \"a\" : 1 }';").unwrap();
        assert_eq!(eval(DisplayFormat::Json), "{\"a\":1}");
        assert_eq!(DisplayFormat::from_key("winDate", ""), Some(DisplayFormat::Days1899));
    }

    use super::*;
    use crate::db::Database;

    /// Every predefined format is a valid SQL expression that gives the
    /// expected text.
    #[test]
    fn display_formats() {
        let db = Database::open_in_memory().unwrap();
        let show = |f: &DisplayFormat, value: &str| -> String {
            let sql = format!("SELECT {} FROM (SELECT {value} AS \"v x\")", f.expression("v x"));
            db.connection().query_row(&sql, [], |r| r.get::<_, rusqlite::types::Value>(0)).map(|v| crate::sql::value_display(&v, "NULL")).unwrap()
        };
        assert_eq!(show(&DisplayFormat::HexNumber, "255"), "0xff");
        let point = crate::geometry::tests::blob(1, [2.0, 3.0, 2.0, 3.0], &[2.0f64.to_le_bytes(), 3.0f64.to_le_bytes()].concat());
        let hex: String = point.iter().map(|b| format!("{b:02X}")).collect();
        assert!(show(&DisplayFormat::GeometrySvg, &format!("x'{hex}'")).starts_with("<svg xmlns="));
        assert_eq!(show(&DisplayFormat::GeometrySvg, "'text'"), "NULL");
        assert_eq!(show(&DisplayFormat::Octal, "8"), "10");
        assert_eq!(show(&DisplayFormat::HexBlob, "x'0aff'"), "0AFF");
        assert_eq!(show(&DisplayFormat::UnixEpoch, "86400"), "1970-01-02 00:00:00");
        assert_eq!(show(&DisplayFormat::Millis1970, "1500"), "1970-01-01 00:00:01.500");
        assert_eq!(show(&DisplayFormat::Seconds2001, "60"), "2001-01-01 00:01:00");
        assert_eq!(show(&DisplayFormat::Days1899, "2"), "1900-01-01 00:00:00");
        assert_eq!(show(&DisplayFormat::Ticks0001, "621355968000000000"), "1970-01-01 00:00:00");
        assert_eq!(show(&DisplayFormat::JulianDay, "2440587.5"), "1970-01-01 00:00:00");
        assert_eq!(show(&DisplayFormat::DayMonthYear, "'2024-03-07'"), "07/03/2024");
        assert_eq!(show(&DisplayFormat::Upper, "'abc'"), "ABC");
        assert_eq!(show(&DisplayFormat::Round, "2.6"), "3.0", "round() returns a REAL, shown like SQLite");
        assert_eq!(show(&DisplayFormat::Custom("\"v x\" * 2".into()), "21"), "42");
        for f in DisplayFormat::PREDEFINED {
            assert_eq!(DisplayFormat::from_key(f.key(), ""), Some(f.clone()));
            show(&f, "1");
        }
        assert!(check_custom_expression("1; DROP TABLE x", "x").is_err());
        assert!(check_custom_expression("\"v x\"", "v x").is_ok());
        assert!(check_custom_expression("upper(\"v x\")", "v x").is_ok());
        assert!(check_custom_expression("printf('%.2f', price * 1.25)", "price").is_ok());
        assert!(check_custom_expression("\"v x\" * 2", "v x").is_err(), "no function call");
        assert!(check_custom_expression("upper(v)", "v x").is_err(), "names with spaces are quoted");
        assert!(check_custom_expression("upper(prices)", "price").is_err(), "another column");
        assert_eq!(color_from_hex(&color_to_hex(Color32::from_rgb(1, 2, 250))), Some(Color32::from_rgb(1, 2, 250)));
    }
}
