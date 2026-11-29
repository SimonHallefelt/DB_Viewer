//! SpatiaLite geometries as SVG, for the display format "SpatiaLite
//! Geometry to SVG". SpatiaLite itself builds such a picture with its
//! functions (AsSVG, ScaleCoords, ST_Translate), which need its extension;
//! DB Viewer does not load extensions, so the BLOB format is read here and
//! the SQL function `geom_to_svg` gives the same kind of picture: the
//! shape moved to the origin, scaled to 639 points, drawn with a dark blue
//! line and a light blue fill.
//!
//! The format (SpatiaLite "BLOB-Geometry"): 0x00, the byte order (0 big,
//! 1 little endian), the SRID, the bounding box (4 doubles), 0x7C, the
//! geometry class, its data and 0xFE. Collections hold entities that start
//! with 0x69 and their class.

/// Most points and nesting read from one geometry (a guard against
/// damaged or hostile data).
const MAX_POINTS: usize = 2_000_000;
const MAX_DEPTH: usize = 8;

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    little: bool,
    points: usize,
}

impl Reader<'_> {
    fn bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let b = self.data.get(self.pos..self.pos + N)?.try_into().ok()?;
        self.pos += N;
        Some(b)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes::<1>().map(|b| b[0])
    }

    fn i32(&mut self) -> Option<i32> {
        let b = self.bytes::<4>()?;
        Some(if self.little { i32::from_le_bytes(b) } else { i32::from_be_bytes(b) })
    }

    fn count(&mut self) -> Option<usize> {
        usize::try_from(self.i32()?).ok()
    }

    fn f64(&mut self) -> Option<f64> {
        let b = self.bytes::<8>()?;
        let v = if self.little { f64::from_le_bytes(b) } else { f64::from_be_bytes(b) };
        v.is_finite().then_some(v)
    }

    /// One point of a geometry with `dims` coordinates (x and y are kept).
    fn point(&mut self, dims: usize) -> Option<(f64, f64)> {
        self.points += 1;
        if self.points > MAX_POINTS {
            return None;
        }
        let (x, y) = (self.f64()?, self.f64()?);
        for _ in 2..dims {
            self.f64()?;
        }
        Some((x, y))
    }

    fn line(&mut self, dims: usize) -> Option<Vec<(f64, f64)>> {
        let n = self.count()?;
        // Each point needs at least 16 bytes.
        if n > (self.data.len() - self.pos) / 16 {
            return None;
        }
        (0..n).map(|_| self.point(dims)).collect()
    }
}

/// The shapes of a geometry: points, lines and polygons (rings).
#[derive(Debug, Default, PartialEq)]
struct Shapes {
    points: Vec<(f64, f64)>,
    lines: Vec<Vec<(f64, f64)>>,
    rings: Vec<Vec<(f64, f64)>>,
}

/// Read a geometry of `class` (1 point, 2 line string, 3 polygon, 4–6
/// their multi forms, 7 collection; +1000 Z, +2000 M, +3000 ZM).
fn read_geometry(r: &mut Reader, class: i32, shapes: &mut Shapes, depth: usize) -> Option<()> {
    if depth > MAX_DEPTH {
        return None;
    }
    let dims = match class / 1000 {
        0 => 2,
        1 | 2 => 3,
        3 => 4,
        // Compressed geometries are not read.
        _ => return None,
    };
    match class % 1000 {
        1 => shapes.points.push(r.point(dims)?),
        2 => shapes.lines.push(r.line(dims)?),
        3 => {
            for _ in 0..r.count()?.min(MAX_POINTS) {
                shapes.rings.push(r.line(dims)?);
            }
        }
        4..=7 => {
            for _ in 0..r.count()?.min(MAX_POINTS) {
                if r.u8()? != 0x69 {
                    return None;
                }
                let inner = r.i32()?;
                read_geometry(r, inner, shapes, depth + 1)?;
            }
        }
        _ => return None,
    }
    Some(())
}

/// Read a SpatiaLite BLOB geometry.
fn parse(blob: &[u8]) -> Option<(Shapes, [f64; 4])> {
    if blob.len() < 44 || blob[0] != 0x00 || blob[38] != 0x7C || blob[blob.len() - 1] != 0xFE {
        return None;
    }
    let little = match blob[1] {
        0 => false,
        1 => true,
        _ => return None,
    };
    let mut r = Reader { data: &blob[..blob.len() - 1], pos: 6, little, points: 0 };
    let mbr = [r.f64()?, r.f64()?, r.f64()?, r.f64()?];
    r.pos = 39;
    let class = r.i32()?;
    let mut shapes = Shapes::default();
    read_geometry(&mut r, class, &mut shapes, 0)?;
    Some((shapes, mbr))
}

/// The SVG of a SpatiaLite geometry (the display format); `None`
/// when the value is not such a geometry.
pub fn geometry_to_svg(blob: &[u8]) -> Option<String> {
    let (shapes, [min_x, min_y, max_x, max_y]) = parse(blob)?;
    let size = (max_x - min_x).max(max_y - min_y);
    let scale = if size > 0.0 { 639.0 / size } else { 1.0 };
    let at = |(x, y): (f64, f64)| format!("{} {}", number((x - min_x) * scale), number((max_y - y) * scale));
    let mut d: Vec<String> = Vec::new();
    for p in &shapes.points {
        // A small circle for each point.
        d.push(format!("M {} m -3 0 a 3 3 0 1 0 6 0 a 3 3 0 1 0 -6 0", at(*p)));
    }
    for (path, close) in shapes.lines.iter().map(|l| (l, false)).chain(shapes.rings.iter().map(|r| (r, true))) {
        let mut part = String::new();
        for (i, p) in path.iter().enumerate() {
            part.push_str(if i == 0 { "M " } else { " L " });
            part.push_str(&at(*p));
        }
        if close && !part.is_empty() {
            part.push_str(" Z");
        }
        d.push(part);
    }
    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\"><path d=\"{}\" stroke=\"darkblue\" fill=\"#b5cfed\" stroke-width=\"1\"/></svg>",
        d.join(" ")
    ))
}

/// A coordinate with at most 5 decimals (like the precision of AsSVG).
fn number(v: f64) -> String {
    let s = format!("{v:.5}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".to_owned() } else { s.to_owned() }
}

#[cfg(test)]
pub mod tests {
    /// A little-endian SpatiaLite BLOB of `class` with `body`.
    pub fn blob(class: i32, mbr: [f64; 4], body: &[u8]) -> Vec<u8> {
        let mut b = vec![0x00, 0x01];
        b.extend(4326i32.to_le_bytes());
        for v in mbr {
            b.extend(v.to_le_bytes());
        }
        b.push(0x7C);
        b.extend(class.to_le_bytes());
        b.extend(body);
        b.push(0xFE);
        b
    }

    fn points(p: &[(f64, f64)]) -> Vec<u8> {
        let mut b = (p.len() as i32).to_le_bytes().to_vec();
        for (x, y) in p {
            b.extend(x.to_le_bytes());
            b.extend(y.to_le_bytes());
        }
        b
    }

    #[test]
    fn polygons_lines_and_points() {
        let mut body = 1i32.to_le_bytes().to_vec();
        body.extend(points(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 0.0)]));
        let svg = super::geometry_to_svg(&blob(3, [0.0, 0.0, 10.0, 5.0], &body)).unwrap();
        assert!(svg.contains("d=\"M 0 319.5 L 639 319.5 L 639 0 L 0 319.5 Z\""), "{svg}");
        assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\">"));
        // A multi line string with a Z line inside.
        let mut multi = 1i32.to_le_bytes().to_vec();
        multi.push(0x69);
        multi.extend(1002i32.to_le_bytes());
        multi.extend(2i32.to_le_bytes());
        for v in [0.0f64, 0.0, 9.0, 2.0, 2.0, 9.0] {
            multi.extend(v.to_le_bytes());
        }
        let svg = super::geometry_to_svg(&blob(5, [0.0, 0.0, 2.0, 2.0], &multi)).unwrap();
        assert!(svg.contains("M 0 639 L 639 0\""), "{svg}");
        let point = super::geometry_to_svg(&blob(1, [1.0, 1.0, 1.0, 1.0], &[1.0f64.to_le_bytes(), 1.0f64.to_le_bytes()].concat())).unwrap();
        assert!(point.contains("M 0 0 m -3 0"), "{point}");
    }

    #[test]
    fn damaged_data_is_refused() {
        let good = blob(2, [0.0, 0.0, 1.0, 1.0], &points(&[(0.0, 0.0), (1.0, 1.0)]));
        assert!(super::geometry_to_svg(&good).is_some());
        for cut in 0..good.len() - 1 {
            assert!(super::geometry_to_svg(&good[..cut]).is_none(), "cut at {cut}");
        }
        // A count far larger than the data.
        let huge = blob(2, [0.0, 0.0, 1.0, 1.0], &i32::MAX.to_le_bytes());
        assert!(super::geometry_to_svg(&huge).is_none());
        // Endless nesting.
        let mut nested = Vec::new();
        for _ in 0..20 {
            nested.extend(1i32.to_le_bytes());
            nested.push(0x69);
            nested.extend(7i32.to_le_bytes());
        }
        assert!(super::geometry_to_svg(&blob(7, [0.0, 0.0, 1.0, 1.0], &nested)).is_none());
        assert!(super::geometry_to_svg(b"not a geometry at all, just some text....").is_none());
    }
}
