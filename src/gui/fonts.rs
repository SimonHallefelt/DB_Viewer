//! Font families of the computer (the font choices of the
//! preferences, the Format toolbar and conditional formats). DB Viewer
//! normally draws with its built-in fonts; installed fonts are found by
//! reading the names in the font files of the usual font folders, and a
//! family is loaded into egui only when it is used. Characters a font does
//! not have come from the built-in fonts.

use eframe::egui;
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// A font file (and the font in a collection) of a family.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FontFile {
    path: PathBuf,
    index: u32,
}

/// Largest font file that is loaded, and most files looked at.
const MAX_FONT_FILE: u64 = 64 * 1024 * 1024;
const MAX_FILES: usize = 10_000;

/// The installed families: the face used normally (the regular one when
/// there is one) and the bold face, by family name.
struct Installed {
    regular: BTreeMap<String, FontFile>,
    bold: BTreeMap<String, FontFile>,
}

static FAMILIES: OnceLock<Installed> = OnceLock::new();
static SCANNING: Mutex<bool> = Mutex::new(false);

/// The installed families, found now if the background search has not
/// finished yet.
fn installed() -> &'static BTreeMap<String, FontFile> {
    &FAMILIES.get_or_init(|| scan(&font_dirs())).regular
}

/// Characters that the built-in fonts do not have (Chinese, Arabic, …)
/// are drawn with an installed font that has them (egui asks once per
/// character and family).
pub struct InstalledFallback;

impl egui::epaint::text::FontProvider for InstalledFallback {
    fn font_for(&self, request: &egui::epaint::text::FallbackRequest<'_>) -> Option<egui::epaint::text::FontInsert> {
        let c = request.cluster.chars().next()?;
        if c.is_control() || c.is_whitespace() {
            return None;
        }
        let (name, file) = fallback_for(c)?;
        let bytes = read_limited(&file.path).ok()?;
        let mut data = egui::FontData::from_owned(bytes);
        data.index = file.index;
        Some(egui::epaint::text::FontInsert::new(&format!("fallback:{name}"), data, Vec::new()))
    }
}

/// An installed family with a glyph for `c`: the families made for many
/// scripts first (Noto, DejaVu, Droid), then the others by name.
fn fallback_for(c: char) -> Option<(String, FontFile)> {
    let families = installed();
    let rank = |name: &str| ["Noto Sans", "DejaVu Sans", "Droid Sans", "Liberation Sans", "Noto Serif"].iter().position(|p| name.starts_with(p)).unwrap_or(9);
    let mut names: Vec<&String> = families.keys().collect();
    names.sort_by_key(|n| (rank(n), n.contains("Mono"), n.to_lowercase()));
    names.into_iter().find_map(|name| {
        let file = &families[name];
        covers(file, c).then(|| (name.clone(), file.clone()))
    })
}

/// The character ranges of each font, read once.
type CharMaps = std::collections::HashMap<(PathBuf, u32), Vec<(u32, u32)>>;

/// Whether a font has a glyph for `c`.
fn covers(file: &FontFile, c: char) -> bool {
    static CMAPS: Mutex<Option<CharMaps>> = Mutex::new(None);
    let Ok(mut cache) = CMAPS.lock() else { return false };
    let map = cache.get_or_insert_with(Default::default);
    let ranges = map.entry((file.path.clone(), file.index)).or_insert_with(|| char_ranges(&file.path, file.index).unwrap_or_default());
    let code = u32::from(c);
    ranges
        .binary_search_by(|&(a, b)| if b < code { std::cmp::Ordering::Less } else if a > code { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal })
        .is_ok()
}

/// The character ranges of a font's `cmap` table (format 12, else 4),
/// sorted. Format 4 segments count as covered as a whole.
fn char_ranges(path: &Path, index: u32) -> std::io::Result<Vec<(u32, u32)>> {
    let mut file = std::fs::File::open(path)?;
    let mut head = [0u8; 12];
    file.read_exact(&mut head)?;
    let offset = if &head[..4] == b"ttcf" {
        let mut at = [0u8; 4];
        file.seek(SeekFrom::Start(12 + u64::from(index.min(31)) * 4))?;
        file.read_exact(&mut at)?;
        u64::from(u32::from_be_bytes(at))
    } else {
        0
    };
    let Some(table) = read_table(&mut file, offset, b"cmap", 4 * 1024 * 1024)? else { return Ok(Vec::new()) };
    Ok(parse_cmap(&table))
}

/// A table of the font at `offset`, at most `limit` bytes.
fn read_table<F: Read + Seek>(file: &mut F, offset: u64, tag: &[u8; 4], limit: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut head = [0u8; 12];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut head)?;
    let tables = u16::from_be_bytes([head[4], head[5]]).min(128) as usize;
    let mut dir = vec![0u8; tables * 16];
    file.read_exact(&mut dir)?;
    let Some(record) = dir.chunks(16).find(|r| &r[..4] == tag) else { return Ok(None) };
    let at = u64::from(u32::from_be_bytes([record[8], record[9], record[10], record[11]]));
    let len = (u32::from_be_bytes([record[12], record[13], record[14], record[15]]) as usize).min(limit);
    let mut table = vec![0u8; len];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut table)?;
    Ok(Some(table))
}

fn parse_cmap(t: &[u8]) -> Vec<(u32, u32)> {
    let u16_at = |i: usize| t.get(i..i + 2).map(|b| u32::from(u16::from_be_bytes([b[0], b[1]])));
    let u32_at = |i: usize| t.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let count = u16_at(2).unwrap_or(0) as usize;
    let mut best: Option<(u32, usize)> = None;
    for i in 0..count.min(64) {
        let (Some(platform), Some(encoding), Some(offset)) = (u16_at(4 + i * 8), u16_at(6 + i * 8), u32_at(8 + i * 8)) else { break };
        let unicode = platform == 0 || (platform == 3 && (encoding == 1 || encoding == 10));
        let Some(format) = u16_at(offset as usize).filter(|_| unicode) else { continue };
        if (format == 12 || format == 4) && best.is_none_or(|(f, _)| f == 4 && format == 12) {
            best = Some((format, offset as usize));
        }
    }
    let Some((format, at)) = best else { return Vec::new() };
    let mut ranges = Vec::new();
    if format == 12 {
        let groups = u32_at(at + 12).unwrap_or(0) as usize;
        for g in 0..groups.min(200_000) {
            let (Some(a), Some(b)) = (u32_at(at + 16 + g * 12), u32_at(at + 20 + g * 12)) else { break };
            ranges.push((a, b));
        }
    } else {
        let segments = u16_at(at + 6).unwrap_or(0) as usize / 2;
        for i in 0..segments {
            let (Some(end), Some(start)) = (u16_at(at + 14 + i * 2), u16_at(at + 16 + segments * 2 + i * 2)) else { break };
            if start != 0xFFFF {
                ranges.push((start, end));
            }
        }
    }
    ranges.retain(|(a, b)| a <= b);
    ranges.sort_unstable();
    // Merge overlapping ranges so that a binary search works.
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    merged
}

/// Start finding the installed fonts in the background.
pub fn start_scan() {
    let Ok(mut scanning) = SCANNING.lock() else { return };
    if *scanning || FAMILIES.get().is_some() {
        return;
    }
    *scanning = true;
    std::thread::spawn(|| {
        installed();
    });
}

/// The names of the installed font families (sorted), or `None` while
/// they are still being found.
pub fn families() -> Option<Vec<String>> {
    start_scan();
    let map = FAMILIES.get()?;
    let mut names: Vec<String> = map.regular.keys().cloned().collect();
    names.sort_by_key(|n| n.to_lowercase());
    Some(names)
}

/// A drop-down of the installed font families; `None` (or an empty name)
/// is the default font. Returns whether the choice changed.
pub fn family_combo(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, family: &mut Option<String>) -> bool {
    let before = family.clone();
    let shown = family.clone().unwrap_or_else(|| crate::i18n::tr("Default").to_owned());
    egui::ComboBox::from_id_salt(("font_family", id)).width(170.0).selected_text(shown).show_ui(ui, |ui| {
        if ui.selectable_label(family.is_none(), crate::i18n::tr("Default")).clicked() {
            *family = None;
        }
        match families() {
            None => {
                ui.label(egui::RichText::new(crate::i18n::tr("Finding the installed fonts…")).weak());
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            Some(names) => {
                egui::ScrollArea::vertical().id_salt("font_family_list").max_height(320.0).show(ui, |ui| {
                    for name in names {
                        if ui.selectable_label(family.as_deref() == Some(name.as_str()), &name).clicked() {
                            *family = Some(name);
                        }
                    }
                });
            }
        }
    });
    *family != before
}

/// [`family_combo`] for a setting where an empty name is the default.
pub fn family_setting(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, name: &mut String) {
    let mut family = (!name.is_empty()).then(|| name.clone());
    if family_combo(ui, id, &mut family) {
        *name = family.unwrap_or_default();
    }
}

/// The egui font family for an installed family. It is loaded the first
/// time and can be used from the next frame on; until then (and for
/// unknown families) the built-in font is used.
pub fn family(ctx: &egui::Context, name: &str, monospace: bool) -> egui::FontFamily {
    let fallback = if monospace { egui::FontFamily::Monospace } else { egui::FontFamily::Proportional };
    if name.is_empty() {
        return fallback;
    }
    let wanted = egui::FontFamily::Name(Arc::from(family_key(name, monospace)));
    if ctx.fonts(|f| f.families().contains(&wanted)) {
        return wanted;
    }
    load(ctx, name, monospace, false);
    fallback
}

/// The egui family of the bold face of an installed family, once it is
/// loaded (`None` until then, or when the family has no bold face).
pub fn bold_family(ctx: &egui::Context, name: &str) -> Option<egui::FontFamily> {
    let wanted = egui::FontFamily::Name(Arc::from(format!("bold:{name}")));
    if ctx.fonts(|f| f.families().contains(&wanted)) {
        return Some(wanted);
    }
    load(ctx, name, false, true);
    None
}

/// The name of the egui family (the fallback fonts depend on whether it
/// replaces the proportional or the monospace font).
fn family_key(name: &str, monospace: bool) -> String {
    format!("{}{name}", if monospace { "mono:" } else { "font:" })
}

/// Load an installed family (or its bold face) into egui (once; failures
/// are remembered).
fn load(ctx: &egui::Context, name: &str, monospace: bool, bold: bool) {
    static TRIED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let key = if bold { format!("bold:{name}") } else { family_key(name, monospace) };
    {
        let Ok(mut tried) = TRIED.lock() else { return };
        if tried.contains(&key) {
            return;
        }
        tried.push(key.clone());
    }
    let faces = FAMILIES.get_or_init(|| scan(&font_dirs()));
    let Some(file) = (if bold { faces.bold.get(name) } else { faces.regular.get(name) }) else { return };
    let Ok(bytes) = read_limited(&file.path) else { return };
    let mut definitions = ctx.fonts(|f| f.definitions().clone());
    let data_name = format!("installed:{}{name}", if bold { "bold:" } else { "" });
    let mut data = egui::FontData::from_owned(bytes);
    data.index = file.index;
    definitions.font_data.insert(data_name.clone(), Arc::new(data));
    let base = if monospace { egui::FontFamily::Monospace } else { egui::FontFamily::Proportional };
    let mut list = vec![data_name];
    list.extend(definitions.families.get(&base).cloned().unwrap_or_default());
    definitions.families.insert(egui::FontFamily::Name(Arc::from(key)), list);
    ctx.set_fonts(definitions);
    ctx.request_repaint();
}

fn read_limited(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > MAX_FONT_FILE {
        return Err(std::io::Error::other("font file too large"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_FONT_FILE).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The folders fontconfig reads by default on Linux.
fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data_home = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| home.as_ref().map(|h| h.join(".local/share")));
    dirs.extend(data_home.map(|d| d.join("fonts")));
    dirs.extend(home.map(|h| h.join(".fonts")));
    dirs
}

/// Find the font families in `dirs` (and their subfolders): the regular
/// face of each family, else its first face.
fn scan(dirs: &[PathBuf]) -> Installed {
    let mut files = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = dirs.iter().map(|d| (d.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if files.len() >= MAX_FILES {
                break;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() && depth < 6 {
                stack.push((path, depth + 1));
            } else if kind.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["ttf", "otf", "ttc", "otc"].contains(&e.to_ascii_lowercase().as_str())) {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut out: BTreeMap<String, (FontFile, bool)> = BTreeMap::new();
    let mut bold: BTreeMap<String, FontFile> = BTreeMap::new();
    for path in files {
        let Ok(faces) = read_names(&path) else { continue };
        for (index, family, style) in faces {
            let file = FontFile { path: path.clone(), index };
            if style == "bold" {
                bold.entry(family.clone()).or_insert_with(|| file.clone());
            }
            let regular = matches!(style.as_str(), "regular" | "book" | "roman" | "normal" | "");
            match out.get(&family) {
                Some((_, true)) => {}
                Some((_, false)) if !regular => {}
                _ => {
                    out.insert(family, (file, regular));
                }
            }
        }
    }
    let regular: BTreeMap<String, FontFile> = out.into_iter().map(|(k, (f, _))| (k, f)).collect();
    bold.retain(|family, _| regular.contains_key(family));
    Installed { regular, bold }
}

/// The faces of a font file: (index in the collection, family name,
/// style in lower case).
fn read_names(path: &Path) -> std::io::Result<Vec<(u32, String, String)>> {
    let mut file = std::fs::File::open(path)?;
    let mut head = [0u8; 12];
    file.read_exact(&mut head)?;
    let offsets: Vec<u64> = if &head[..4] == b"ttcf" {
        let count = u32::from_be_bytes([head[8], head[9], head[10], head[11]]).min(32);
        let mut buf = vec![0u8; count as usize * 4];
        file.read_exact(&mut buf)?;
        buf.chunks(4).map(|c| u64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))).collect()
    } else {
        vec![0]
    };
    let mut faces = Vec::new();
    for (index, offset) in offsets.into_iter().enumerate() {
        if let Some((family, style)) = face_name(&mut file, offset)? {
            faces.push((index as u32, family, style));
        }
    }
    Ok(faces)
}

/// The family name of the font at `offset` (the table directory).
fn face_name<F: Read + Seek>(file: &mut F, offset: u64) -> std::io::Result<Option<(String, String)>> {
    let mut head = [0u8; 12];
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut head)?;
    let tables = u16::from_be_bytes([head[4], head[5]]).min(128) as usize;
    let mut dir = vec![0u8; tables * 16];
    file.read_exact(&mut dir)?;
    let Some(record) = dir.chunks(16).find(|r| &r[..4] == b"name") else { return Ok(None) };
    let at = u64::from(u32::from_be_bytes([record[8], record[9], record[10], record[11]]));
    let len = u32::from_be_bytes([record[12], record[13], record[14], record[15]]).min(256 * 1024) as usize;
    let mut table = vec![0u8; len];
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(&mut table)?;
    Ok(parse_name_table(&table))
}

/// The family (typographic family, else family) and the style (lower
/// case; empty when the table names none), from a `name` table.
fn parse_name_table(t: &[u8]) -> Option<(String, String)> {
    let u16_at = |i: usize| t.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let count = usize::from(u16_at(2)?);
    let strings = usize::from(u16_at(4)?);
    // (name id, score, text); a higher score is a better match.
    let mut best: BTreeMap<u16, (u8, String)> = BTreeMap::new();
    for r in 0..count.min(1024) {
        let base = 6 + r * 12;
        let (platform, encoding, language, id, length, offset) = (u16_at(base)?, u16_at(base + 2)?, u16_at(base + 4)?, u16_at(base + 6)?, u16_at(base + 8)?, u16_at(base + 10)?);
        if ![1, 2, 16, 17].contains(&id) {
            continue;
        }
        let start = strings + usize::from(offset);
        let Some(bytes) = t.get(start..start + usize::from(length)) else { continue };
        let (score, text) = match (platform, encoding) {
            (3, 1 | 10) | (0, _) => {
                let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
                (if platform == 3 && language == 0x0409 { 3 } else { 2 }, String::from_utf16_lossy(&units))
            }
            (1, 0) if language == 0 => (1, bytes.iter().map(|&b| if b.is_ascii() { b as char } else { '?' }).collect()),
            _ => continue,
        };
        let text = text.trim().to_owned();
        if text.is_empty() || text.len() > 200 || text.chars().any(char::is_control) {
            continue;
        }
        if best.get(&id).is_none_or(|(s, _)| score > *s) {
            best.insert(id, (score, text));
        }
    }
    let family = best.get(&16).or_else(|| best.get(&1))?.1.clone();
    let style = best.get(&17).or_else(|| best.get(&2)).map(|(_, s)| s.to_lowercase()).unwrap_or_default();
    Some((family, style))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `name` table with the given (platform, encoding, language, id,
    /// text) records (UTF-16BE except for platform 1).
    fn name_table(records: &[(u16, u16, u16, u16, &str)]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut heads = Vec::new();
        for &(p, e, l, id, text) in records {
            let bytes: Vec<u8> = if p == 1 { text.bytes().collect() } else { text.encode_utf16().flat_map(u16::to_be_bytes).collect() };
            for v in [p, e, l, id, bytes.len() as u16, strings.len() as u16] {
                heads.extend(v.to_be_bytes());
            }
            strings.extend(bytes);
        }
        let mut t = Vec::new();
        for v in [0u16, records.len() as u16, (6 + heads.len()) as u16] {
            t.extend(v.to_be_bytes());
        }
        t.extend(heads);
        t.extend(strings);
        t
    }

    /// The fallback finds an installed font for characters it has, and the
    /// provider gives egui that font (nothing on a computer without fonts).
    #[test]
    fn fallback_fonts() {
        use egui::epaint::text::{FallbackRequest, FontProvider};
        if installed().is_empty() {
            return;
        }
        let latin = fallback_for('A').expect("an installed font has A");
        assert!(covers(&latin.1, 'A'));
        let family = egui::FontFamily::Proportional;
        assert!(InstalledFallback.font_for(&FallbackRequest { cluster: "A", family: &family }).is_some());
        assert!(InstalledFallback.font_for(&FallbackRequest { cluster: "\n", family: &family }).is_none());
        assert!(fallback_for('\u{10FFFD}').is_none(), "a private-use character no font has");
        println!("CJK: {:?}, Arabic: {:?}", fallback_for('漢').map(|f| f.0), fallback_for('ع').map(|f| f.0));
    }

    /// Format 4 and 12 character maps; damaged ones give nothing.
    #[test]
    fn character_maps() {
        // A format 4 subtable with the segment 0x41–0x5A and the end mark.
        let mut f4 = Vec::new();
        for v in [4u16, 32, 0, 4, 4, 1, 0] {
            f4.extend(v.to_be_bytes());
        }
        for v in [0x5Au16, 0xFFFF, 0, 0x41, 0xFFFF, 0, 0, 0, 0] {
            f4.extend(v.to_be_bytes());
        }
        let mut t = Vec::new();
        for v in [0u16, 1, 3, 1] {
            t.extend(v.to_be_bytes());
        }
        t.extend(12u32.to_be_bytes());
        t.extend(&f4);
        assert_eq!(parse_cmap(&t), [(0x41, 0x5A)]);
        // Format 12 is preferred.
        let mut f12 = Vec::new();
        f12.extend(12u16.to_be_bytes());
        f12.extend(0u16.to_be_bytes());
        f12.extend(40u32.to_be_bytes());
        f12.extend(0u32.to_be_bytes());
        f12.extend(2u32.to_be_bytes());
        for v in [0x4E00u32, 0x9FFF, 1, 0x20000, 0x2A6DF, 2] {
            f12.extend(v.to_be_bytes());
        }
        let mut t2 = Vec::new();
        for v in [0u16, 2, 3, 1] {
            t2.extend(v.to_be_bytes());
        }
        t2.extend(20u32.to_be_bytes());
        for v in [3u16, 10] {
            t2.extend(v.to_be_bytes());
        }
        t2.extend((20 + f4.len() as u32).to_be_bytes());
        t2.extend(&f4);
        t2.extend(&f12);
        assert_eq!(parse_cmap(&t2), [(0x4E00, 0x9FFF), (0x20000, 0x2A6DF)]);
        for cut in 0..t2.len() {
            let _ = parse_cmap(&t2[..cut]);
        }
    }

    #[test]
    fn name_tables() {
        let t = name_table(&[(1, 0, 0, 1, "Mac Name"), (3, 1, 0x0409, 1, "Noto Sans"), (3, 1, 0x0409, 2, "Bold"), (3, 1, 0x0407, 1, "Anders")]);
        assert_eq!(parse_name_table(&t), Some(("Noto Sans".into(), "bold".into())));
        let t = name_table(&[(3, 1, 0x0409, 1, "Noto Sans Light"), (3, 1, 0x0409, 16, "Noto Sans"), (3, 1, 0x0409, 17, "Regular")]);
        assert_eq!(parse_name_table(&t), Some(("Noto Sans".into(), "regular".into())), "the typographic family");
        assert_eq!(parse_name_table(&name_table(&[(1, 0, 0, 1, "Old Mac")])), Some(("Old Mac".into(), String::new())));
        // Damaged tables give nothing instead of failing.
        let t = name_table(&[(3, 1, 0x0409, 1, "Noto Sans")]);
        for cut in 0..t.len() {
            let _ = parse_name_table(&t[..cut]);
        }
        assert_eq!(parse_name_table(&[0, 0, 0xFF, 0xFF, 0, 6]), None);
    }

    /// The font families of this computer (run by hand with --ignored).
    #[test]
    #[ignore]
    fn installed_fonts() {
        let start = std::time::Instant::now();
        let found = scan(&font_dirs()).regular;
        println!("{} families in {:?}: {:?}", found.len(), start.elapsed(), found.keys().take(25).collect::<Vec<_>>());
        assert!(!found.is_empty());
    }

    /// An installed family is loaded and used from the next frame on (the
    /// test does nothing on a computer without fonts).
    #[test]
    fn loading_an_installed_family() {
        start_scan();
        for _ in 0..300 {
            if FAMILIES.get().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let Some(name) = families().and_then(|f| f.into_iter().next()) else { return };
        let ctx = egui::Context::default();
        let mut used = Vec::new();
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let family = family(ui.ctx(), &name, false);
                ui.label(egui::RichText::new("Abc").family(family.clone()));
                used.push(family);
            })
            .textures_delta
            .clear();
        }
        assert_eq!(used[0], egui::FontFamily::Proportional, "the built-in font until it is loaded");
        assert_eq!(used[2], egui::FontFamily::Name(Arc::from(family_key(&name, false))));
        assert_eq!(family(&ctx, "No Such Font Family", false), egui::FontFamily::Proportional);
    }

    /// The bold face of an installed family is loaded for bold text (the
    /// test does nothing on a computer without such a family).
    #[test]
    fn loading_a_bold_face() {
        let faces = FAMILIES.get_or_init(|| scan(&font_dirs()));
        let Some(name) = faces.bold.keys().next().cloned() else { return };
        let ctx = egui::Context::default();
        let mut found = Vec::new();
        for _ in 0..3 {
            ctx.run_ui(egui::RawInput::default(), |ui| found.push(bold_family(ui.ctx(), &name))).textures_delta.clear();
        }
        assert_eq!(found[0], None, "not loaded yet");
        assert_eq!(found[2], Some(egui::FontFamily::Name(Arc::from(format!("bold:{name}")))));
        assert_ne!(faces.bold[&name], faces.regular[&name], "a different face");
    }

    /// A font file is found in a folder and its family read.
    #[test]
    fn scanning_a_folder() {
        let dir = crate::test_dir("fonts");
        let table = name_table(&[(3, 1, 0x0409, 1, "Test Family"), (3, 1, 0x0409, 2, "Regular")]);
        let mut font = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        font.extend(b"name");
        font.extend([0u8; 4]);
        font.extend(28u32.to_be_bytes());
        font.extend((table.len() as u32).to_be_bytes());
        font.extend(&table);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("sub/test.ttf"), &font).unwrap();
        std::fs::write(dir.join("broken.otf"), b"nothing").unwrap();
        let found = scan(std::slice::from_ref(&dir)).regular;
        assert_eq!(found.keys().collect::<Vec<_>>(), ["Test Family"]);
        assert_eq!(found["Test Family"].path, dir.join("sub/test.ttf"));
        std::fs::remove_dir_all(dir).ok();
    }
}
