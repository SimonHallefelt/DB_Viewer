//! Text encodings for Browse Data. Text is normally
//! UTF-8; a table whose text was stored in another encoding (e.g. Latin-1
//! bytes in a UTF-8 database) can be shown and edited in that encoding.
//!
//! The common Western encodings and UTF-16 are implemented here; the
//! others (ISO-8859-x, Windows-125x, KOI8, Shift_JIS, GBK, Big5, …) come
//! from encoding_rs. ISO-8859-1 is real Latin-1 here: the WHATWG standard
//! that encoding_rs follows treats that name as Windows-1252.

/// Encodings that text cells can be read and written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextEncoding {
    Utf8,
    /// ISO-8859-1 (Latin-1)
    Latin1,
    /// ISO-8859-15 (Latin-9, with €)
    Latin9,
    Windows1252,
    Utf16Le,
    Utf16Be,
    /// Another encoding of the WHATWG Encoding Standard.
    Other(&'static encoding_rs::Encoding),
}

/// The encodings of encoding_rs that are offered besides the built-in ones
/// (in the order of the menus).
fn others() -> [&'static encoding_rs::Encoding; 30] {
    use encoding_rs as e;
    [
        e::ISO_8859_2,
        e::ISO_8859_3,
        e::ISO_8859_4,
        e::ISO_8859_5,
        e::ISO_8859_6,
        e::ISO_8859_7,
        e::ISO_8859_8,
        e::ISO_8859_10,
        e::ISO_8859_13,
        e::ISO_8859_14,
        e::ISO_8859_16,
        e::WINDOWS_1250,
        e::WINDOWS_1251,
        e::WINDOWS_1253,
        e::WINDOWS_1254,
        e::WINDOWS_1255,
        e::WINDOWS_1256,
        e::WINDOWS_1257,
        e::WINDOWS_1258,
        e::WINDOWS_874,
        e::KOI8_R,
        e::KOI8_U,
        e::IBM866,
        e::MACINTOSH,
        e::SHIFT_JIS,
        e::EUC_JP,
        e::EUC_KR,
        e::GBK,
        e::GB18030,
        e::BIG5,
    ]
}

/// Windows-1252 characters for the bytes 0x80–0x9F (the WHATWG mapping;
/// undefined bytes map to the C1 control of the same value).
const WINDOWS_1252_HIGH: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008D, 0x017D, 0x008F,
    0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

/// The bytes where ISO-8859-15 differs from ISO-8859-1.
const LATIN9_DIFF: [(u8, char); 8] =
    [(0xA4, '€'), (0xA6, 'Š'), (0xA8, 'š'), (0xB4, 'Ž'), (0xB8, 'ž'), (0xBC, 'Œ'), (0xBD, 'œ'), (0xBE, 'Ÿ')];

impl TextEncoding {
    /// All encodings, the common ones first.
    pub fn all() -> Vec<TextEncoding> {
        let common = [TextEncoding::Utf8, TextEncoding::Latin1, TextEncoding::Latin9, TextEncoding::Windows1252, TextEncoding::Utf16Le, TextEncoding::Utf16Be];
        common.into_iter().chain(others().into_iter().map(TextEncoding::Other)).collect()
    }

    pub fn label(self) -> &'static str {
        match self {
            TextEncoding::Utf8 => "UTF-8",
            TextEncoding::Latin1 => "ISO-8859-1 (Latin-1)",
            TextEncoding::Latin9 => "ISO-8859-15 (Latin-9)",
            TextEncoding::Windows1252 => "Windows-1252",
            TextEncoding::Utf16Le => "UTF-16LE",
            TextEncoding::Utf16Be => "UTF-16BE",
            TextEncoding::Other(e) => e.name(),
        }
    }

    /// The codec name used in project files.
    pub fn codec_name(self) -> &'static str {
        match self {
            TextEncoding::Utf8 => "UTF-8",
            TextEncoding::Latin1 => "ISO-8859-1",
            TextEncoding::Latin9 => "ISO-8859-15",
            TextEncoding::Windows1252 => "windows-1252",
            TextEncoding::Utf16Le => "UTF-16LE",
            TextEncoding::Utf16Be => "UTF-16BE",
            TextEncoding::Other(e) => e.name(),
        }
    }

    /// The encoding for a codec name; `None` for unknown names.
    pub fn from_codec_name(name: &str) -> Option<TextEncoding> {
        let n = name.trim().to_ascii_lowercase().replace('_', "-");
        Some(match n.as_str() {
            "utf-8" | "utf8" => TextEncoding::Utf8,
            "iso-8859-1" | "latin1" | "latin-1" => TextEncoding::Latin1,
            "iso-8859-15" | "latin9" | "latin-9" => TextEncoding::Latin9,
            "windows-1252" | "cp1252" => TextEncoding::Windows1252,
            "utf-16le" => TextEncoding::Utf16Le,
            "utf-16be" => TextEncoding::Utf16Be,
            // The codec names of project files are mostly WHATWG
            // labels too; only the offered encodings are accepted.
            _ => {
                let e = encoding_rs::Encoding::for_label(n.as_bytes())?;
                return others().contains(&e).then_some(TextEncoding::Other(e));
            }
        })
    }

    /// Decode stored bytes. Invalid sequences become U+FFFD.
    pub fn decode(self, bytes: &[u8]) -> String {
        match self {
            TextEncoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            TextEncoding::Latin1 => bytes.iter().map(|&b| b as char).collect(),
            TextEncoding::Latin9 => bytes.iter().map(|&b| LATIN9_DIFF.iter().find(|(x, _)| *x == b).map_or(b as char, |(_, c)| *c)).collect(),
            TextEncoding::Windows1252 => bytes
                .iter()
                .map(|&b| match b {
                    0x80..=0x9F => char::from_u32(u32::from(WINDOWS_1252_HIGH[usize::from(b - 0x80)])).unwrap_or('\u{FFFD}'),
                    _ => b as char,
                })
                .collect(),
            TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
                let units = bytes.chunks(2).map(|c| {
                    let pair = [c[0], c.get(1).copied().unwrap_or(0)];
                    if self == TextEncoding::Utf16Le { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) }
                });
                char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')).collect()
            }
            TextEncoding::Other(e) => e.decode_without_bom_handling(bytes).0.into_owned(),
        }
    }

    /// UTF-16 in either byte order (written with a byte order mark).
    pub fn is_utf16(self) -> bool {
        matches!(self, TextEncoding::Utf16Le | TextEncoding::Utf16Be)
    }

    /// Encode text; fails with the first character the encoding cannot
    /// represent.
    pub fn encode(self, text: &str) -> Result<Vec<u8>, char> {
        let single = |map: &dyn Fn(char) -> Option<u8>| text.chars().map(|c| map(c).ok_or(c)).collect::<Result<Vec<u8>, char>>();
        match self {
            TextEncoding::Utf8 => Ok(text.as_bytes().to_vec()),
            TextEncoding::Latin1 => single(&|c| u8::try_from(u32::from(c)).ok()),
            TextEncoding::Latin9 => single(&|c| {
                if let Some((b, _)) = LATIN9_DIFF.iter().find(|(_, x)| *x == c) {
                    return Some(*b);
                }
                u8::try_from(u32::from(c)).ok().filter(|b| !LATIN9_DIFF.iter().any(|(x, _)| x == b))
            }),
            TextEncoding::Windows1252 => single(&|c| {
                let code = u32::from(c);
                if let Some(i) = WINDOWS_1252_HIGH.iter().position(|&u| u32::from(u) == code) {
                    return Some(0x80 + i as u8);
                }
                u8::try_from(code).ok().filter(|b| !(0x80..=0x9F).contains(b))
            }),
            TextEncoding::Utf16Le => Ok(text.encode_utf16().flat_map(u16::to_le_bytes).collect()),
            TextEncoding::Utf16Be => Ok(text.encode_utf16().flat_map(u16::to_be_bytes).collect()),
            TextEncoding::Other(e) => encode_with(e, text),
        }
    }
}

/// Encode with encoding_rs, failing at the first character the encoding
/// cannot represent (instead of writing an HTML character reference).
fn encode_with(encoding: &'static encoding_rs::Encoding, text: &str) -> Result<Vec<u8>, char> {
    let mut encoder = encoding.new_encoder();
    let mut out = Vec::with_capacity(text.len() + 16);
    let mut rest = text;
    loop {
        let needed = encoder.max_buffer_length_from_utf8_without_replacement(rest.len()).unwrap_or(rest.len() * 4 + 16);
        let start = out.len();
        out.resize(start + needed.max(16), 0);
        let (result, read, written) = encoder.encode_from_utf8_without_replacement(rest, &mut out[start..], true);
        out.truncate(start + written);
        rest = &rest[read..];
        match result {
            encoding_rs::EncoderResult::InputEmpty => return Ok(out),
            encoding_rs::EncoderResult::OutputFull => {}
            encoding_rs::EncoderResult::Unmappable(c) => return Err(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TextEncoding::*;

    #[test]
    fn round_trips() {
        let text = "Ærø € Œuvre – „quoted“";
        assert_eq!(Windows1252.decode(&Windows1252.encode(text).unwrap()), text);
        assert_eq!(Windows1252.encode("€").unwrap(), [0x80]);
        assert_eq!(Windows1252.decode(&[0x80, 0x9F, 0xE9]), "€Ÿé");
        assert_eq!(Latin1.decode(&[0x41, 0xE9, 0xA4]), "Aé¤");
        assert_eq!(Latin1.encode("é").unwrap(), [0xE9]);
        assert_eq!(Latin1.encode("€"), Err('€'));
        assert_eq!(Latin9.decode(&[0xA4, 0xE9]), "€é");
        assert_eq!(Latin9.encode("€é").unwrap(), [0xA4, 0xE9]);
        assert_eq!(Latin9.encode("¤"), Err('¤'), "¤ is not in Latin-9");
        for enc in [Utf16Le, Utf16Be, Utf8] {
            assert_eq!(enc.decode(&enc.encode("x 😀 ü").unwrap()), "x 😀 ü");
        }
        assert_eq!(Utf16Le.encode("A").unwrap(), [0x41, 0]);
        assert_eq!(Utf8.decode(&[0xE9]), "\u{FFFD}");
    }

    #[test]
    fn other_encodings() {
        use super::TextEncoding;
        let sjis = TextEncoding::from_codec_name("Shift_JIS").unwrap();
        assert_eq!(sjis.decode(&sjis.encode("日本語 abc").unwrap()), "日本語 abc");
        let cyrillic = TextEncoding::from_codec_name("windows-1251").unwrap();
        assert_eq!(cyrillic.encode("Привет").unwrap().len(), 6);
        assert_eq!(cyrillic.encode("日"), Err('日'));
        assert_eq!(TextEncoding::from_codec_name("KOI8-R").unwrap().label(), "KOI8-R");
        assert_eq!(TextEncoding::from_codec_name("ISO-8859-1"), Some(Latin1), "real Latin-1");
        assert_eq!(TextEncoding::from_codec_name("x-user-defined"), None);
        for enc in TextEncoding::all() {
            assert_eq!(TextEncoding::from_codec_name(enc.codec_name()), Some(enc), "{}", enc.label());
            assert_eq!(enc.decode(&enc.encode("abc 123").unwrap()), "abc 123", "{}", enc.label());
        }
    }
}
