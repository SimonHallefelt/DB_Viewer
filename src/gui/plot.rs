//! The Plot dock: plots columns of the Browse Data grid or of
//! the current query result. One column (or the row number) is the X axis;
//! any number of columns can be drawn against the left (Y1) or right (Y2)
//! axis. X values may be numbers, dates/times or text (categories).

use super::grid::DataGrid;
use crate::i18n::tr;
use crate::trf;
use crate::db::Database;
use eframe::egui::{self, Color32, RichText};
use egui_plot::{AxisHints, Bar, BarChart, GridMark, HPlacement, Legend, Line, MarkerShape, Plot, PlotPoints, Points};
use rusqlite::types::Value;
use std::path::PathBuf;

/// A series name and its points (tests).
#[cfg(test)]
pub type NamedPoints = (String, Vec<[f64; 2]>);

/// A Y column of a project file: name, right axis, colour.
pub type PlotAxis = (String, bool, Color32);

/// Rows plotted unless "Load all data" is on, and the limit when it is.
const DEFAULT_ROWS: usize = 10_000;
const MAX_ROWS: usize = 1_000_000;

/// Colours given to new series, in turn.
const PALETTE: [Color32; 8] = [
    Color32::from_rgb(0x1f, 0x77, 0xb4),
    Color32::from_rgb(0xd6, 0x27, 0x28),
    Color32::from_rgb(0x2c, 0xa0, 0x2c),
    Color32::from_rgb(0xff, 0x7f, 0x0e),
    Color32::from_rgb(0x94, 0x67, 0xbd),
    Color32::from_rgb(0x8c, 0x56, 0x4b),
    Color32::from_rgb(0x17, 0xbe, 0xcf),
    Color32::from_rgb(0xe3, 0x77, 0xc2),
];

/// The size of the point shapes, in points.
const MARKER_RADIUS: f32 = 3.5;

/// The line types of the plot (the position is the number projects
/// store).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    None,
    Line,
    /// Steps that keep the value of the left point.
    StepLeft,
    /// Steps that take the value of the right point.
    StepRight,
    /// Steps half way between the points.
    StepCenter,
    Impulse,
}

impl LineKind {
    const ALL: [LineKind; 6] = [LineKind::None, LineKind::Line, LineKind::StepLeft, LineKind::StepRight, LineKind::StepCenter, LineKind::Impulse];

    fn label(self) -> &'static str {
        match self {
            LineKind::None => tr("None"),
            LineKind::Line => tr("Line"),
            LineKind::StepLeft => tr("StepLeft"),
            LineKind::StepRight => tr("StepRight"),
            LineKind::StepCenter => tr("StepCenter"),
            LineKind::Impulse => tr("Impulse"),
        }
    }
}

/// The point shapes of the plot (number 1, "Dot", is not offered).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointShape {
    None,
    Cross,
    Plus,
    Circle,
    Disc,
    Square,
    Diamond,
    Star,
    Triangle,
    TriangleInverted,
    CrossSquare,
    PlusSquare,
    CrossCircle,
    PlusCircle,
    Peace,
}

impl PointShape {
    const ALL: [PointShape; 15] = [
        PointShape::None,
        PointShape::Cross,
        PointShape::Plus,
        PointShape::Circle,
        PointShape::Disc,
        PointShape::Square,
        PointShape::Diamond,
        PointShape::Star,
        PointShape::Triangle,
        PointShape::TriangleInverted,
        PointShape::CrossSquare,
        PointShape::PlusSquare,
        PointShape::CrossCircle,
        PointShape::PlusCircle,
        PointShape::Peace,
    ];

    fn label(self) -> &'static str {
        match self {
            PointShape::None => tr("None"),
            PointShape::Cross => tr("Cross"),
            PointShape::Plus => tr("Plus"),
            PointShape::Circle => tr("Circle"),
            PointShape::Disc => tr("Disc"),
            PointShape::Square => tr("Square"),
            PointShape::Diamond => tr("Diamond"),
            PointShape::Star => tr("Star"),
            PointShape::Triangle => tr("Triangle"),
            PointShape::TriangleInverted => tr("TriangleInverted"),
            PointShape::CrossSquare => tr("CrossSquare"),
            PointShape::PlusSquare => tr("PlusSquare"),
            PointShape::CrossCircle => tr("CrossCircle"),
            PointShape::PlusCircle => tr("PlusCircle"),
            PointShape::Peace => tr("Peace"),
        }
    }

    /// The egui_plot markers the shape is drawn with (shape, filled); the
    /// lines of Peace are drawn separately.
    fn markers(self) -> &'static [(MarkerShape, bool)] {
        match self {
            PointShape::None => &[],
            PointShape::Cross => &[(MarkerShape::Cross, false)],
            PointShape::Plus => &[(MarkerShape::Plus, false)],
            PointShape::Circle | PointShape::Peace => &[(MarkerShape::Circle, false)],
            PointShape::Disc => &[(MarkerShape::Circle, true)],
            PointShape::Square => &[(MarkerShape::Square, false)],
            PointShape::Diamond => &[(MarkerShape::Diamond, false)],
            PointShape::Star => &[(MarkerShape::Cross, false), (MarkerShape::Plus, false)],
            PointShape::Triangle => &[(MarkerShape::Up, false)],
            PointShape::TriangleInverted => &[(MarkerShape::Down, false)],
            PointShape::CrossSquare => &[(MarkerShape::Square, false), (MarkerShape::Cross, false)],
            PointShape::PlusSquare => &[(MarkerShape::Square, false), (MarkerShape::Plus, false)],
            PointShape::CrossCircle => &[(MarkerShape::Circle, false), (MarkerShape::Cross, false)],
            PointShape::PlusCircle => &[(MarkerShape::Circle, false), (MarkerShape::Plus, false)],
        }
    }

    /// The number projects store (1 is Dot).
    fn code(self) -> u8 {
        let i = PointShape::ALL.iter().position(|s| *s == self).unwrap_or(0) as u8;
        if i == 0 { 0 } else { i + 1 }
    }

    fn from_code(code: u8) -> PointShape {
        match code {
            0 => PointShape::None,
            // Dot, which is not offered.
            1 => PointShape::Disc,
            n => PointShape::ALL.get(usize::from(n) - 1).copied().unwrap_or(PointShape::None),
        }
    }
}

/// The X axis type chosen by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum XType {
    /// From the data: numbers, dates or labels.
    #[default]
    Auto,
    Numeric,
    Label,
    Date,
    DateTime,
    Time,
}

impl XType {
    const ALL: [XType; 6] = [XType::Auto, XType::Numeric, XType::Label, XType::Date, XType::DateTime, XType::Time];

    fn label(self) -> &'static str {
        match self {
            XType::Auto => tr("Automatic"),
            XType::Numeric => tr("Numeric"),
            XType::Label => tr("Label"),
            XType::Date => tr("Date"),
            XType::DateTime => tr("Date/Time"),
            XType::Time => tr("Time"),
        }
    }
}

/// What to do with the next screenshot of the plot.
#[derive(Clone)]
enum PlotCapture {
    Save(PathBuf),
    Copy,
    Print,
}

/// How the X values are interpreted.
#[derive(Debug, Clone, PartialEq)]
pub enum XKind {
    /// Numbers, or the row number.
    Numeric,
    /// Dates and times, as seconds since 1970-01-01 (UTC).
    DateTime,
    /// Dates (shown without the time), as seconds since 1970-01-01.
    Date,
    /// Times of the day (HH:MM[:SS]), as seconds since midnight.
    Time,
    /// Text: each distinct value is a category at 0, 1, 2, …
    Text(Vec<String>),
}

#[derive(Debug, Clone)]
struct YSeries {
    col: usize,
    right_axis: bool,
    color: Color32,
}

/// The data of the plot, read once and kept until something changes.
struct PlotData {
    key: String,
    x_kind: XKind,
    /// (name, colour, right axis, points sorted by x)
    series: Vec<(String, Color32, bool, Vec<[f64; 2]>)>,
    rows: usize,
    total: usize,
    error: Option<String>,
}

pub struct PlotState {
    /// The columns the choices refer to; the choices are reset when the
    /// source has other columns.
    columns: Vec<String>,
    /// X axis column; `None` is the row number.
    x: Option<usize>,
    y: Vec<YSeries>,
    pub line: LineKind,
    pub point: PointShape,
    pub all_rows: bool,
    /// Context menu options: legend, stacked bars, fixed number
    /// format and logarithmic scales.
    pub show_legend: bool,
    pub stacked_bars: bool,
    pub fixed_format: bool,
    pub log_x: bool,
    pub log_y: bool,
    pub x_type: XType,
    data: Option<PlotData>,
    /// The axis type of each column and the data they were found for.
    column_types: Option<(String, Vec<XType>)>,
    /// Save current plot: the outcome reported by the screenshot callback.
    save_result: std::sync::Arc<std::sync::Mutex<Option<Result<PathBuf, String>>>>,
    plot_rect: Option<egui::Rect>,
    /// The data changed: fit the view to it again, also after zooming.
    rescale: bool,
}

impl Default for PlotState {
    fn default() -> Self {
        PlotState {
            columns: Vec::new(),
            x: None,
            y: Vec::new(),
            line: LineKind::Line,
            point: PointShape::None,
            all_rows: false,
            show_legend: true,
            stacked_bars: false,
            fixed_format: false,
            log_x: false,
            log_y: false,
            x_type: XType::Auto,
            data: None,
            column_types: None,
            save_result: Default::default(),
            plot_rect: None,
            rescale: false,
        }
    }
}

/// A number from a cell: integers, reals and numeric text.
pub fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Integer(i) => Some(*i as f64),
        Value::Real(f) if f.is_finite() => Some(*f),
        Value::Text(t) => t.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `YYYY-MM-DD`, optionally followed by ` HH:MM[:SS[.fff]]` (or `T`), as
/// seconds since 1970-01-01 UTC.
pub fn parse_datetime(text: &str) -> Option<f64> {
    let t = text.trim();
    let (date, time) = match t.find([' ', 'T']) {
        Some(i) => (&t[..i], Some(t[i + 1..].trim())),
        None => (t, None),
    };
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) as f64 * 86_400.0;
    if let Some(time) = time {
        let time = time.trim_end_matches('Z');
        let parts: Vec<&str> = time.split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        let h: f64 = parts[0].parse().ok()?;
        let min: f64 = parts[1].parse().ok()?;
        let s: f64 = parts.get(2).map_or(Some(0.0), |s| s.parse().ok())?;
        if !(0.0..24.0).contains(&h) || !(0.0..60.0).contains(&min) || !(0.0..61.0).contains(&s) {
            return None;
        }
        secs += h * 3600.0 + min * 60.0 + s;
    }
    Some(secs)
}

/// Seconds since 1970 as `YYYY-MM-DD` or `YYYY-MM-DD HH:MM`.
pub fn format_datetime(secs: f64) -> String {
    let total = secs.round() as i64;
    let (y, m, d) = civil_from_days(total.div_euclid(86_400));
    let rest = total.rem_euclid(86_400);
    if rest == 0 {
        format!("{y:04}-{m:02}-{d:02}")
    } else {
        format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rest / 3600, rest % 3600 / 60)
    }
}

/// Grid marks for dates and times: whole minutes, hours, days, weeks,
/// months or years, far enough apart for their labels. egui_plot's
/// `base_step_size` corresponds to its minimum grid spacing of 8 points.
fn date_marks(input: egui_plot::GridInput) -> Vec<GridMark> {
    const DAY: f64 = 86_400.0;
    let min_step = input.base_step_size * 70.0 / 8.0;
    let (lo, hi) = input.bounds;
    let mut marks = Vec::new();
    let fixed = [1.0, 5.0, 15.0, 60.0, 300.0, 900.0, 3600.0, 3.0 * 3600.0, 6.0 * 3600.0, 12.0 * 3600.0, DAY, 2.0 * DAY, 7.0 * DAY, 14.0 * DAY];
    if let Some(&step) = fixed.iter().find(|s| **s >= min_step) {
        let mut v = (lo / step).ceil() * step;
        while v <= hi && marks.len() < 1000 {
            marks.push(GridMark { value: v, step_size: step });
            v += step;
        }
        return marks;
    }
    // Month starts, every 1, 3, 6, 12, … months.
    let months = [1i64, 3, 6, 12, 24, 60, 120, 600, 1200].into_iter().find(|m| *m as f64 * 30.4 * DAY >= min_step).unwrap_or(1200);
    let (y, m, _) = civil_from_days((lo / DAY).floor() as i64);
    let mut index = y * 12 + (m - 1);
    index += (months - index.rem_euclid(months)) % months;
    loop {
        let (year, month) = (index.div_euclid(12), index.rem_euclid(12) + 1);
        let v = days_from_civil(year, month, 1) as f64 * DAY;
        if v > hi || marks.len() >= 1000 {
            break;
        }
        if v >= lo {
            marks.push(GridMark { value: v, step_size: months as f64 * 30.4 * DAY });
        }
        index += months;
    }
    marks
}

/// Decimals needed to tell grid marks `step` apart.
fn decimals(step: f64) -> usize {
    if step <= 0.0 || !step.is_finite() {
        return 2;
    }
    (-step.log10().floor()).clamp(0.0, 10.0) as usize
}

/// A date label that fits the visible range: the time only when less than
/// two days are shown, the year only when the range spans more than one.
fn short_datetime(secs: f64, range: &std::ops::RangeInclusive<f64>) -> String {
    let full = format_datetime(secs);
    if range.end() - range.start() < 2.0 * 86_400.0 {
        return full;
    }
    let date = &full[..10];
    let same_year = format_datetime(*range.start()).get(..4) == format_datetime(*range.end()).get(..4);
    if same_year { date[5..].to_owned() } else { date.to_owned() }
}

/// `HH:MM` or `HH:MM:SS[.fff]` as seconds since midnight.
pub fn parse_time(text: &str) -> Option<f64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let s: f64 = parts.get(2).map_or(Some(0.0), |s| s.parse().ok())?;
    ((0.0..24.0).contains(&h) && (0.0..60.0).contains(&m) && (0.0..61.0).contains(&s)).then_some(h * 3600.0 + m * 60.0 + s)
}

/// Seconds since midnight as `HH:MM` or `HH:MM:SS`.
pub fn format_time(secs: f64) -> String {
    let total = secs.round().rem_euclid(86_400.0) as i64;
    let (h, m, s) = (total / 3600, total % 3600 / 60, total % 60);
    if s == 0 { format!("{h:02}:{m:02}") } else { format!("{h:02}:{m:02}:{s:02}") }
}

/// X values of the rows and how they are interpreted: numbers if every
/// value is a number, dates if every value is a date, else categories.
pub fn x_values(values: &[Value]) -> (Vec<Option<f64>>, XKind) {
    x_values_as(values, XType::Auto)
}

/// [`x_values`] with an axis type chosen by the user; values that do not
/// fit it are left out.
pub fn x_values_as(values: &[Value], x_type: XType) -> (Vec<Option<f64>>, XKind) {
    let present = || values.iter().filter(|v| **v != Value::Null);
    let date = |v: &Value| if let Value::Text(t) = v { parse_datetime(t) } else { None };
    match x_type {
        XType::Numeric => return (values.iter().map(number).collect(), XKind::Numeric),
        XType::DateTime => return (values.iter().map(date).collect(), XKind::DateTime),
        XType::Date => return (values.iter().map(date).collect(), XKind::Date),
        XType::Time => {
            let time = |v: &Value| if let Value::Text(t) = v { parse_time(t) } else { None };
            return (values.iter().map(time).collect(), XKind::Time);
        }
        _ => {}
    }
    if x_type == XType::Auto && present().all(|v| number(v).is_some()) {
        return (values.iter().map(number).collect(), XKind::Numeric);
    }
    if x_type == XType::Auto && present().all(|v| matches!(v, Value::Text(t) if parse_datetime(t).is_some())) {
        return (values.iter().map(|v| if let Value::Text(t) = v { parse_datetime(t) } else { None }).collect(), XKind::DateTime);
    }
    let mut labels: Vec<String> = Vec::new();
    let xs = values
        .iter()
        .map(|v| {
            if *v == Value::Null {
                return None;
            }
            let label = crate::sql::value_display(v, "NULL");
            let i = labels.iter().position(|l| *l == label).unwrap_or_else(|| {
                labels.push(label);
                labels.len() - 1
            });
            Some(i as f64)
        })
        .collect();
    (xs, XKind::Text(labels))
}

/// Rows read to find the axis types of the columns.
const TYPE_ROWS: usize = 1_000;

/// The axis type of a column from its values:
/// Numeric when all values are numbers (or the column is empty), Date,
/// Date/Time or Time when all are dates or times, otherwise Label.
pub fn column_type(values: &[Value]) -> XType {
    fn text(v: &Value) -> Option<&str> {
        if let Value::Text(t) = v { Some(t.as_str()) } else { None }
    }
    let present: Vec<&Value> = values.iter().filter(|v| **v != Value::Null).collect();
    if present.iter().all(|v| number(v).is_some()) {
        return XType::Numeric;
    }
    let dates: Option<Vec<f64>> = present.iter().map(|v| parse_datetime(text(v)?)).collect();
    if let Some(dates) = dates {
        // Dates without a time of day (00:00) make a Date column;
        // one value with a time makes it Date/Time.
        return if dates.iter().all(|d| d.rem_euclid(86_400.0) == 0.0) { XType::Date } else { XType::DateTime };
    }
    if present.iter().all(|v| text(v).and_then(parse_time).is_some()) {
        return XType::Time;
    }
    XType::Label
}

/// Points of a step line: horizontal to the next x, then vertical.
/// The points of a line of the given type: steps add corner points
/// (step left, step right and step centre).
fn steps(points: &[[f64; 2]], kind: LineKind) -> Vec<[f64; 2]> {
    let mut out = Vec::with_capacity(points.len() * 3);
    for (i, p) in points.iter().enumerate() {
        if let Some(prev) = i.checked_sub(1).map(|j| points[j]) {
            match kind {
                LineKind::StepLeft => out.push([p[0], prev[1]]),
                LineKind::StepRight => out.push([prev[0], p[1]]),
                LineKind::StepCenter => {
                    let mid = (prev[0] + p[0]) / 2.0;
                    out.push([mid, prev[1]]);
                    out.push([mid, p[1]]);
                }
                _ => {}
            }
        }
        out.push(*p);
    }
    out
}

impl PlotState {
    /// Find the axis types of the columns from their first rows (cached).
    fn update_column_types(&mut self, db: &Database, grid: &DataGrid) {
        let key = format!("{}|{:?}", db.generation(), grid.query);
        if self.column_types.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let rows = db.fetch_rows(&grid.query, &grid.columns, 0, TYPE_ROWS).unwrap_or_default();
        let types = (0..grid.columns.len()).map(|c| column_type(&rows.iter().map(|r| r.values.get(c).cloned().unwrap_or(Value::Null)).collect::<Vec<_>>())).collect();
        self.column_types = Some((key, types));
    }

    /// Read the plot data from the grid's query (cached).
    fn update_data(&mut self, db: &Database, grid: &DataGrid, source: &str) {
        let key = format!(
            "{source}|{}|{:?}|{:?}|{:?}|{}|{:?}",
            db.generation(),
            grid.query,
            self.x,
            self.y.iter().map(|y| (y.col, y.right_axis, y.color)).collect::<Vec<_>>(),
            self.all_rows,
            self.x_type
        );
        if self.data.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        let limit = if self.all_rows { MAX_ROWS } else { DEFAULT_ROWS };
        let total = grid.total_rows;
        let mut data = PlotData { key, x_kind: XKind::Numeric, series: Vec::new(), rows: 0, total, error: None };
        if !self.y.is_empty() {
            match db.fetch_rows(&grid.query, &grid.columns, 0, limit) {
                Ok(rows) => {
                    data.rows = rows.len();
                    let (xs, kind) = match self.x {
                        Some(c) => x_values_as(&rows.iter().map(|r| r.values.get(c).cloned().unwrap_or(Value::Null)).collect::<Vec<_>>(), self.x_type),
                        None => ((1..=rows.len()).map(|i| Some(i as f64)).collect(), XKind::Numeric),
                    };
                    data.x_kind = kind;
                    for y in &self.y {
                        let mut points: Vec<[f64; 2]> = rows
                            .iter()
                            .zip(&xs)
                            .filter_map(|(r, x)| Some([(*x)?, number(r.values.get(y.col)?)?]))
                            .collect();
                        points.sort_by(|a, b| a[0].total_cmp(&b[0]));
                        let name = self.columns.get(y.col).cloned().unwrap_or_default();
                        data.series.push((name, y.color, y.right_axis, points));
                    }
                }
                Err(e) => data.error = Some(e.to_string()),
            }
        }
        self.data = Some(data);
        self.rescale = true;
    }

    /// The plot of a table for a project file: the X column (empty: the
    /// row number) and the Y columns, if the plot shows these columns.
    pub fn project_settings(&self, columns: &[String]) -> Option<(String, Vec<PlotAxis>)> {
        if self.columns != columns || self.y.is_empty() {
            return None;
        }
        let x = self.x.and_then(|c| columns.get(c)).cloned().unwrap_or_default();
        let y = self.y.iter().filter_map(|y| columns.get(y.col).map(|n| (n.clone(), y.right_axis, y.color))).collect();
        Some((x, y))
    }

    /// Show the plot of a project for a table with these columns.
    /// The line style and point shape as projects number them.
    pub fn project_style(&self) -> (u8, u8) {
        let line = LineKind::ALL.iter().position(|l| *l == self.line).unwrap_or(1) as u8;
        (line, self.point.code())
    }

    /// Use the line style and point shape of a project.
    pub fn load_project_style(&mut self, (line, point): (u8, u8)) {
        self.line = LineKind::ALL.get(usize::from(line)).copied().unwrap_or(LineKind::Line);
        self.point = PointShape::from_code(point);
    }

    pub fn load_project_settings(&mut self, columns: &[String], x: &str, y: &[PlotAxis]) {
        if y.is_empty() {
            return;
        }
        self.columns = columns.to_vec();
        self.x = columns.iter().position(|c| c == x);
        self.y = y.iter().filter_map(|(name, right, color)| columns.iter().position(|c| c == name).map(|col| YSeries { col, right_axis: *right, color: *color })).collect();
        self.data = None;
    }

    #[cfg(test)]
    pub fn test_select(&mut self, columns: &[&str], x: Option<usize>, y: &[(usize, bool)]) {
        self.columns = columns.iter().map(|c| (*c).to_owned()).collect();
        self.x = x;
        self.y = y.iter().enumerate().map(|(i, &(col, right_axis))| YSeries { col, right_axis, color: PALETTE[i % PALETTE.len()] }).collect();
    }

    /// Tests: (x kind, series as (name, points)).
    #[cfg(test)]
    pub fn test_data(&mut self, db: &Database, grid: &DataGrid) -> (XKind, Vec<NamedPoints>) {
        self.update_data(db, grid, "test");
        let d = self.data.as_ref().unwrap();
        (d.x_kind.clone(), d.series.iter().map(|s| (s.0.clone(), s.3.clone())).collect())
    }
}

/// Draw the Plot dock for `grid` (the grid of the visible tab).
pub fn plot_dock(state: &mut PlotState, ui: &mut egui::Ui, db: Option<&Database>, grid: Option<&DataGrid>, source: &str) {
    // The result of the last Save current plot.
    if let Some(result) = state.save_result.lock().ok().and_then(|s| s.clone()) {
        let text = match &result {
            Ok(path) => RichText::new(trf!("Plot saved to {path}", path = path.display())).weak().small(),
            Err(e) => RichText::new(trf!("The plot could not be saved: {e}", e)).color(Color32::from_rgb(0xd0, 0x30, 0x30)).small(),
        };
        ui.label(text);
    }
    let (Some(db), Some(grid)) = (db, grid) else {
        ui.label(RichText::new(tr("Browse a table or run a query to plot its data.")).weak());
        return;
    };
    if state.columns != grid.columns {
        *state = PlotState {
            line: state.line,
            point: state.point,
            all_rows: state.all_rows,
            show_legend: state.show_legend,
            stacked_bars: state.stacked_bars,
            fixed_format: state.fixed_format,
            log_x: state.log_x,
            log_y: state.log_y,
            columns: grid.columns.clone(),
            ..Default::default()
        };
    }

    // Columns: X, Y1, Y2, colour and axis type.
    state.update_column_types(db, grid);
    let types = state.column_types.as_ref().map(|(_, t)| t.clone()).unwrap_or_default();
    egui::ScrollArea::vertical().id_salt("plot_columns").max_height(140.0).auto_shrink([false, true]).show(ui, |ui| {
        egui::Grid::new("plot_columns_grid").striped(true).num_columns(6).spacing([10.0, 2.0]).show(ui, |ui| {
            for h in [tr("Column"), "X", "Y1", "Y2", tr("Colour"), tr("Axis Type")] {
                ui.strong(h);
            }
            ui.end_row();
            ui.label(RichText::new(tr("(row number)")).italics());
            if ui.radio(state.x.is_none(), "").clicked() {
                state.x = None;
            }
            ui.end_row();
            for (c, name) in grid.columns.iter().enumerate() {
                let ty = types.get(c).copied().unwrap_or(XType::Numeric);
                ui.label(name);
                if ui.radio(state.x == Some(c), "").clicked() {
                    state.x = Some(c);
                }
                for right in [false, true] {
                    let mut on = state.y.iter().any(|y| y.col == c && y.right_axis == right);
                    // Only numeric columns can be drawn against a Y axis.
                    let enabled = on || ty == XType::Numeric;
                    let resp = ui.add_enabled(enabled, egui::Checkbox::without_text(&mut on));
                    let resp = if enabled { resp } else { resp.on_disabled_hover_text(tr("Only columns with numbers can be plotted on a Y axis")) };
                    if resp.changed() {
                        state.y.retain(|y| y.col != c);
                        if on {
                            let color = PALETTE[state.y.len() % PALETTE.len()];
                            state.y.push(YSeries { col: c, right_axis: right, color });
                        }
                    }
                }
                match state.y.iter_mut().find(|y| y.col == c) {
                    Some(y) => {
                        ui.color_edit_button_srgba(&mut y.color);
                    }
                    None => {
                        ui.label("");
                    }
                }
                ui.label(RichText::new(ty.label()).weak());
                ui.end_row();
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Line type:"));
        egui::ComboBox::from_id_salt("plot_line").width(80.0).selected_text(state.line.label()).show_ui(ui, |ui| {
            for k in LineKind::ALL {
                ui.selectable_value(&mut state.line, k, k.label());
            }
        });
        ui.label(tr("Point shape:"));
        egui::ComboBox::from_id_salt("plot_point").width(110.0).selected_text(state.point.label()).show_ui(ui, |ui| {
            for s in PointShape::ALL {
                ui.selectable_value(&mut state.point, s, s.label());
            }
        });
        ui.checkbox(&mut state.all_rows, tr("Load all data")).on_hover_text(trf!("Plot up to {max} rows instead of the first {first}", max = MAX_ROWS, first = DEFAULT_ROWS));
        ui.label(tr("X axis:"));
        egui::ComboBox::from_id_salt("plot_x_type").width(90.0).selected_text(state.x_type.label()).show_ui(ui, |ui| {
            for t in XType::ALL {
                ui.selectable_value(&mut state.x_type, t, t.label());
            }
        });
        if ui.add_enabled(state.plot_rect.is_some() && !state.y.is_empty(), egui::Button::image_and_text(super::icons::image(ui.ctx(), super::icons::Icon::Export), tr("Save current plot…"))).clicked() {
            save_dialog(ui.ctx());
        }
    });
    state.update_data(db, grid, source);
    let Some(data) = &state.data else { return };
    if let Some(e) = &data.error {
        ui.colored_label(Color32::from_rgb(0xd0, 0x30, 0x30), e);
        return;
    }
    if data.series.is_empty() {
        ui.label(RichText::new(tr("Choose one or more Y columns.")).weak());
        state.plot_rect = None;
        return;
    }
    if data.rows < data.total {
        ui.label(RichText::new(trf!("Showing the first {shown} of {total} rows.", shown = data.rows, total = data.total)).weak().small());
    }

    // The right axis: Y2 values are scaled into the range of Y1.
    let range = |right: bool| {
        let ys = data.series.iter().filter(|s| s.2 == right).flat_map(|s| s.3.iter().map(|p| p[1]));
        let (lo, hi) = ys.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| (lo.min(y), hi.max(y)));
        if lo.is_finite() { if hi > lo { Some((lo, hi)) } else { Some((lo - 1.0, hi + 1.0)) } } else { None }
    };
    let (left, right) = (range(false), range(true));
    let scale = match (left, right) {
        (Some((a1, b1)), Some((a2, b2))) => Some((a1, b1, a2, b2)),
        (None, Some((a2, b2))) => Some((a2, b2, a2, b2)),
        _ => None,
    };
    let to_left = move |v: f64| scale.map_or(v, |(a1, b1, a2, b2)| a1 + (v - a2) * (b1 - a1) / (b2 - a2));
    let from_left = move |v: f64| scale.map_or(v, |(a1, b1, a2, b2)| a2 + (v - a1) * (b2 - a2) / (b1 - a1));
    // Logarithmic scales: values are drawn as log10 and labelled as powers.
    let (log_x, log_y, fixed) = (state.log_x && data.x_kind == XKind::Numeric, state.log_y, state.fixed_format);
    let fmt_number = move |v: f64, step: f64, log: bool| {
        let v = if log { 10f64.powf(v) } else { v };
        let dec = if log { decimals(v.abs().max(1e-12) / 10.0) } else { decimals(step) };
        if fixed { format!("{v:.dec$}") } else { egui_plot::format_number(v, dec) }
    };
    let log_point = move |p: [f64; 2]| -> Option<[f64; 2]> {
        let x = if log_x { (p[0] > 0.0).then(|| p[0].log10())? } else { p[0] };
        let y = if log_y { (p[1] > 0.0).then(|| p[1].log10())? } else { p[1] };
        Some([x, y])
    };

    let x_kind = data.x_kind.clone();
    let x_fmt = move |mark: GridMark, range: &std::ops::RangeInclusive<f64>| match &x_kind {
        XKind::Numeric => fmt_number(mark.value, mark.step_size, log_x),
        XKind::DateTime => short_datetime(mark.value, range),
        XKind::Date => format_datetime(mark.value.div_euclid(86_400.0) * 86_400.0),
        XKind::Time => format_time(mark.value),
        XKind::Text(labels) => {
            let i = mark.value.round();
            if (mark.value - i).abs() < 1e-6 && i >= 0.0 { labels.get(i as usize).cloned().unwrap_or_default() } else { String::new() }
        }
    };
    let mut axes = vec![AxisHints::new_y().formatter(move |mark, _| fmt_number(mark.value, mark.step_size, log_y))];
    if right.is_some() && !log_y {
        axes.push(AxisHints::new_y().placement(HPlacement::Right).formatter(move |mark, _| {
            // The step in Y2 units decides how many decimals are useful.
            let step = (from_left(mark.step_size) - from_left(0.0)).abs();
            fmt_number(from_left(mark.value), step, false)
        }));
    }
    // Labels on the X axis are drawn as bars, grouped or stacked.
    let bars = matches!(data.x_kind, XKind::Text(_));
    let stacked = state.stacked_bars;
    let n_series = data.series.len().max(1) as f64;
    let x_label = state.x.and_then(|c| grid.columns.get(c)).cloned().unwrap_or_else(|| tr("row number").into());
    let (line, point) = (state.line, state.point);
    // The points of series drawn with the Peace shape, whose lines are
    // painted over the plot afterwards.
    let mut peace: Vec<(Vec<[f64; 2]>, Color32)> = Vec::new();
    let mut plot_widget = Plot::new("data_plot");
    if std::mem::take(&mut state.rescale) {
        plot_widget = plot_widget.reset();
    }
    if matches!(data.x_kind, XKind::DateTime | XKind::Date | XKind::Time) {
        plot_widget = plot_widget.x_grid_spacer(date_marks);
    }
    if state.show_legend {
        plot_widget = plot_widget.legend(Legend::default());
    }
    let resp = plot_widget
        .x_axis_label(x_label)
        .x_axis_formatter(x_fmt)
        .custom_y_axes(axes)
        .show(ui, |plot| {
            // Stacked bars: the top of the bars below, per X value.
            let mut base: std::collections::HashMap<i64, f64> = std::collections::HashMap::new();
            for (k, (name, color, on_right, points)) in data.series.iter().enumerate() {
                let pts: Vec<[f64; 2]> = if *on_right && !log_y { points.iter().map(|p| [p[0], to_left(p[1])]).collect() } else { points.clone() };
                let pts: Vec<[f64; 2]> = pts.into_iter().filter_map(log_point).collect();
                let label = if *on_right { format!("{name} (Y2)") } else { name.clone() };
                if bars {
                    let width = if stacked { 0.6 } else { 0.8 / n_series };
                    let chart: Vec<Bar> = pts
                        .iter()
                        .map(|p| {
                            if stacked {
                                let below = base.entry(p[0] as i64).or_insert(0.0);
                                let bar = Bar::new(p[0], p[1]).base_offset(*below).width(width).fill(*color);
                                *below += p[1];
                                bar
                            } else {
                                Bar::new(p[0] - 0.4 + width * (k as f64 + 0.5), p[1]).width(width).fill(*color)
                            }
                        })
                        .collect();
                    plot.bar_chart(BarChart::new(label, chart).color(*color));
                    continue;
                }
                match line {
                    LineKind::None => {}
                    LineKind::Impulse => {
                        let bars = pts.iter().map(|p| Bar::new(p[0], p[1]).width(0.0).fill(*color)).collect();
                        plot.bar_chart(BarChart::new(label.clone(), bars).color(*color));
                    }
                    kind => {
                        let series = steps(&pts, kind);
                        // Step corners share their X value with a point;
                        // egui_plot would draw such points as a band.
                        plot.line(Line::new(label.clone(), PlotPoints::from(series)).color(*color).width(1.5).allow_band(false));
                    }
                }
                // Without a line and a shape the points are still shown.
                let shape = if point == PointShape::None && line == LineKind::None { PointShape::Disc } else { point };
                for (marker, filled) in shape.markers() {
                    plot.points(Points::new(label.clone(), PlotPoints::from(pts.clone())).shape(*marker).color(*color).radius(MARKER_RADIUS).filled(*filled));
                }
                if shape == PointShape::Peace {
                    peace.push((pts, *color));
                }
            }
        });
    state.plot_rect = Some(resp.response.rect);
    let painter = ui.painter_at(resp.response.rect);
    for (pts, color) in &peace {
        let stroke = egui::Stroke::new(1.0, *color);
        let (r, d) = (MARKER_RADIUS, MARKER_RADIUS * std::f32::consts::FRAC_1_SQRT_2);
        for p in pts {
            let c = resp.transform.position_from_point(&egui_plot::PlotPoint::new(p[0], p[1]));
            painter.line_segment([c - egui::vec2(0.0, r), c + egui::vec2(0.0, r)], stroke);
            painter.line_segment([c, c + egui::vec2(-d, d)], stroke);
            painter.line_segment([c, c + egui::vec2(d, d)], stroke);
        }
    }
    resp.response.context_menu(|ui| {
        ui.checkbox(&mut state.show_legend, tr("Show legend"));
        ui.checkbox(&mut state.stacked_bars, tr("Stacked bars")).on_hover_text(tr("Bars of a label X axis are stacked instead of side by side"));
        ui.checkbox(&mut state.fixed_format, tr("Fixed number format")).on_hover_text(tr("Write the axis numbers without abbreviations"));
        ui.checkbox(&mut state.log_x, tr("Logarithmic scale (X)"));
        ui.checkbox(&mut state.log_y, tr("Logarithmic scale (Y)"));
        ui.separator();
        if ui.button(tr("Copy")).clicked() {
            capture(state, ui.ctx(), PlotCapture::Copy);
        }
        if ui.button(tr("Print…")).on_hover_text(tr("Open the plot as an image to print it")).clicked() {
            capture(state, ui.ctx(), PlotCapture::Print);
        }
        if ui.button(tr("Save current plot…")).clicked() {
            save_dialog(ui.ctx());
        }
    });
}

/// Ask for a file (PNG, JPG or BMP) and save the plot to it.
fn save_dialog(ctx: &egui::Context) {
    let dialog = super::file_dialog::new(super::file_dialog::Kind::Plot)
        .add_filter(tr("PNG image"), &["png"])
        .add_filter(tr("JPEG image"), &["jpg", "jpeg"])
        .add_filter(tr("BMP image"), &["bmp"])
        .add_filter(tr("PDF document"), &["pdf"])
        .set_file_name("plot.png");
    let ctx = ctx.clone();
    super::file_dialog::save_file(super::file_dialog::Kind::Plot, dialog, move |app, mut path| {
        if path.extension().is_none() {
            path.set_extension("png");
        }
        capture(&mut app.docks.plot, &ctx, PlotCapture::Save(path));
    });
}

/// Take a screenshot and use the part with the plot.
fn capture(state: &mut PlotState, ctx: &egui::Context, what: PlotCapture) {
    let Some(rect) = state.plot_rect else { return };
    let ppp = ctx.pixels_per_point();
    let slot = state.save_result.clone();
    let repaint = ctx.clone();
    let callback = egui::ScreenshotCallback::new(move |image| {
        let result = crop(&image, rect, ppp).and_then(|img| match &what {
            PlotCapture::Save(path) => save_image(&img, path).map(|()| Some(path.clone())),
            PlotCapture::Copy => {
                let size = [img.width() as usize, img.height() as usize];
                repaint.copy_image(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()));
                Ok(None)
            }
            PlotCapture::Print => {
                let mut png = Vec::new();
                img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).map_err(|e| e.to_string())?;
                super::print::open_private_file("plot", "png", &png, None).map(|_| None)
            }
        });
        if let Ok(mut s) = slot.lock() {
            match result {
                Ok(Some(path)) => *s = Some(Ok(path)),
                Ok(None) => {}
                Err(e) => *s = Some(Err(e)),
            }
        }
        repaint.request_repaint();
    });
    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
}

/// Crop the screenshot to the plot (`rect`, in points).
fn crop(image: &egui::ColorImage, rect: egui::Rect, pixels_per_point: f32) -> Result<image::RgbaImage, String> {
    let px = |v: f32| (v * pixels_per_point).round().max(0.0) as usize;
    let (x0, y0) = (px(rect.min.x).min(image.width()), px(rect.min.y).min(image.height()));
    let (x1, y1) = (px(rect.max.x).min(image.width()), px(rect.max.y).min(image.height()));
    let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in y0..y1 {
        for x in x0..x1 {
            rgba.extend_from_slice(&image.pixels[y * image.width() + x].to_array());
        }
    }
    image::RgbaImage::from_raw(w as u32, h as u32, rgba).ok_or_else(|| tr("The plot could not be captured.").to_owned())
}

/// A one-page PDF document that shows the image (embedded as JPEG), with a
/// page of the image's size at 96 dots per inch.
pub fn pdf_of(img: &image::RgbaImage) -> Result<Vec<u8>, String> {
    let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(&rgb).map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    let (pw, ph) = (f64::from(w) * 0.75, f64::from(h) * 0.75);
    let content = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im0 Do Q\n");
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    let mut object = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    object(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    object(&mut out, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    object(&mut out, format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>").as_bytes());
    let mut image_object = format!("<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>\nstream\n", jpeg.len()).into_bytes();
    image_object.extend_from_slice(&jpeg);
    image_object.extend_from_slice(b"\nendstream");
    object(&mut out, &image_object);
    object(&mut out, format!("<< /Length {} >>\nstream\n{content}endstream", content.len()).as_bytes());
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    Ok(out)
}

/// Save the plot image; the format follows the extension (PNG, JPEG, BMP,
/// PDF).
fn save_image(img: &image::RgbaImage, path: &std::path::Path) -> Result<(), String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        // JPEG has no transparency.
        "jpg" | "jpeg" => image::DynamicImage::ImageRgba8(img.clone()).to_rgb8().save_with_format(path, image::ImageFormat::Jpeg),
        "bmp" => img.save_with_format(path, image::ImageFormat::Bmp),
        "pdf" => return std::fs::write(path, pdf_of(img)?).map_err(|e| e.to_string()),
        _ => img.save_with_format(path, image::ImageFormat::Png),
    }
    .map_err(|e| e.to_string())
}

/// The name of a point shape in the Point shape drop-down.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_types_and_shapes() {
        let pts = [[0.0, 1.0], [2.0, 3.0]];
        assert_eq!(steps(&pts, LineKind::StepLeft), [[0.0, 1.0], [2.0, 1.0], [2.0, 3.0]]);
        assert_eq!(steps(&pts, LineKind::StepRight), [[0.0, 1.0], [0.0, 3.0], [2.0, 3.0]]);
        assert_eq!(steps(&pts, LineKind::StepCenter), [[0.0, 1.0], [1.0, 1.0], [1.0, 3.0], [2.0, 3.0]]);
        assert_eq!(steps(&pts, LineKind::Line), pts);
        // Project numbers (point shape 1, Dot, is not offered).
        let mut state = PlotState { line: LineKind::StepCenter, point: PointShape::Diamond, ..Default::default() };
        assert_eq!(state.project_style(), (4, 7));
        for (i, shape) in PointShape::ALL.into_iter().enumerate() {
            assert_eq!(PointShape::from_code(shape.code()), shape);
            assert_eq!(usize::from(shape.code()), if i == 0 { 0 } else { i + 1 });
        }
        state.load_project_style((5, 15));
        assert_eq!((state.line, state.point), (LineKind::Impulse, PointShape::Peace));
        state.load_project_style((9, 1));
        assert_eq!((state.line, state.point), (LineKind::Line, PointShape::Disc));
    }

    #[test]
    fn column_types() {
        let t = |s: &str| Value::Text(s.into());
        assert_eq!(column_type(&[Value::Integer(1), t(" 2.5"), Value::Null]), XType::Numeric);
        assert_eq!(column_type(&[]), XType::Numeric);
        assert_eq!(column_type(&[t("2024-01-01"), t("2024-02-01 00:00")]), XType::Date);
        assert_eq!(column_type(&[t("2024-01-01"), t("2024-02-01 10:30")]), XType::DateTime);
        assert_eq!(column_type(&[t("10:30"), t("23:59:59")]), XType::Time);
        assert_eq!(column_type(&[t("10:30"), t("x")]), XType::Label);
        assert_eq!(column_type(&[Value::Blob(vec![1])]), XType::Label);
    }

    #[test]
    fn dates() {
        assert_eq!(parse_datetime("1970-01-02"), Some(86_400.0));
        assert_eq!(parse_datetime("2024-02-29 12:30"), Some(1_709_209_800.0));
        assert_eq!(parse_datetime("2024-02-29T12:30:15.5"), Some(1_709_209_815.5));
        assert_eq!(parse_datetime("1969-12-31"), Some(-86_400.0));
        for bad in ["2024-13-01", "24-01-01", "2024-01-01 25:00", "hello", "2024-01-01 12"] {
            assert_eq!(parse_datetime(bad), None, "{bad}");
        }
        assert_eq!(format_datetime(1_709_209_800.0), "2024-02-29 12:30");
        assert_eq!(format_datetime(-86_400.0), "1969-12-31");
        for days in [-1000, 0, 19_782, 50_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn x_axis_kinds() {
        let (xs, kind) = x_values(&[Value::Integer(3), Value::Text("4.5".into()), Value::Null]);
        assert_eq!((xs, kind), (vec![Some(3.0), Some(4.5), None], XKind::Numeric));
        let (_, kind) = x_values(&[Value::Text("2024-01-01".into()), Value::Text("2024-01-02 10:00".into())]);
        assert_eq!(kind, XKind::DateTime);
        let (xs, kind) = x_values(&[Value::Text("b".into()), Value::Text("a".into()), Value::Text("b".into())]);
        assert_eq!((xs, kind), (vec![Some(0.0), Some(1.0), Some(0.0)], XKind::Text(vec!["b".into(), "a".into()])));
        assert_eq!(steps(&[[0.0, 1.0], [2.0, 3.0]], LineKind::StepLeft), [[0.0, 1.0], [2.0, 1.0], [2.0, 3.0]]);
        assert_eq!((decimals(10.0), decimals(1.0), decimals(0.25), decimals(0.01)), (0, 0, 1, 2));
        let jan = parse_datetime("2024-01-10").unwrap();
        assert_eq!(short_datetime(jan, &(jan..=jan + 30.0 * 86_400.0)), "01-10");
        assert_eq!(short_datetime(jan, &(jan..=jan + 400.0 * 86_400.0)), "2024-01-10");
        assert_eq!(short_datetime(jan + 3600.0, &(jan..=jan + 86_400.0)), "2024-01-10 01:00");
        // 60 days on 400 points: marks every two weeks, at midnight.
        let day = 86_400.0;
        let marks = date_marks(egui_plot::GridInput { bounds: (jan, jan + 60.0 * day), base_step_size: 60.0 * day / 400.0 * 8.0 });
        assert!(marks.iter().all(|m| m.value % day == 0.0 && m.step_size == 14.0 * day), "{marks:?}");
        // Two years: month starts.
        let marks = date_marks(egui_plot::GridInput { bounds: (jan, jan + 730.0 * day), base_step_size: 730.0 * day / 280.0 * 8.0 });
        assert!(marks.iter().all(|m| format_datetime(m.value).ends_with("-01")), "{marks:?}");
    }

    #[test]
    fn axis_types_and_image_formats() {
        let values = [Value::Integer(1), Value::Text("2".into())];
        assert_eq!(x_values_as(&values, XType::Label).1, XKind::Text(vec!["1".into(), "2".into()]));
        let (xs, kind) = x_values_as(&[Value::Text("2024-01-01".into()), Value::Text("x".into())], XType::DateTime);
        assert_eq!((xs[1], kind), (None, XKind::DateTime));
        let dir = crate::test_dir("plot_images");
        let img = image::RgbaImage::from_pixel(4, 3, image::Rgba([10, 20, 30, 255]));
        let pdf = pdf_of(&img).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.4") && pdf.ends_with(b"%%EOF\n"));
        // The cross-reference table points at the objects.
        let find = |needle: &[u8]| pdf.windows(needle.len()).rposition(|w| w == needle).unwrap();
        let tail = String::from_utf8(pdf[find(b"startxref")..].to_vec()).unwrap();
        let xref: usize = tail.lines().nth(1).unwrap().parse().unwrap();
        assert!(pdf[xref..].starts_with(b"xref"));
        let table = String::from_utf8(pdf[xref..].to_vec()).unwrap();
        for (i, line) in table.lines().skip(3).take(5).enumerate() {
            let offset: usize = line[..10].parse().unwrap();
            assert!(pdf[offset..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "object {}", i + 1);
        }
        let (xs, kind) = x_values_as(&[Value::Text("08:30".into()), Value::Text("23:59:59".into())], XType::Time);
        assert_eq!((xs, kind), (vec![Some(30_600.0), Some(86_399.0)], XKind::Time));
        assert_eq!(format_time(30_600.0), "08:30");
        for ext in ["png", "jpg", "bmp"] {
            let path = dir.join(format!("p.{ext}"));
            save_image(&img, &path).unwrap();
            let back = image::open(&path).unwrap();
            assert_eq!((back.width(), back.height()), (4, 3), "{ext}");
        }
        std::fs::remove_dir_all(dir).ok();
    }
}

