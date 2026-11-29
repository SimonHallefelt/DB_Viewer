//! Translations of the user interface.
//!
//! The English text is the key: [`tr`] returns the
//! translation into the current language, or the English text itself when
//! there is none, so an untranslated text never breaks the interface.
//! Messages with values use [`trf!`](crate::trf) and named placeholders
//! (`"Opened {path}"`), so a translation can put the values in a different
//! order.
//!
//! The translations are plain text files in `translations/` that are built
//! into the program (see `translations/README.md`). The language is chosen
//! in Preferences; "System" follows the desktop language (`LANGUAGE`,
//! `LC_ALL`, `LC_MESSAGES`, `LANG`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::OnceLock;

/// A language of the user interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Swedish,
    German,
    French,
    Italian,
    Portuguese,
    Russian,
    Dutch,
    Polish,
    Ukrainian,
    Czech,
    Turkish,
    Chinese,
    Japanese,
    Korean,
    Romanian,
    Indonesian,
    ChineseTraditional,
    Spanish,
    /// British English: the English texts, which use British spelling
    /// (listed as a language of its own).
    EnglishUk,
    /// Punjabi in the Gurmukhi script.
    Punjabi,
}

impl Language {
    /// In the order of the language menu (English, then by native name).
    pub const ALL: [Language; 21] = [Language::English, Language::EnglishUk, Language::Indonesian, Language::Czech, Language::German, Language::Spanish, Language::French, Language::Italian, Language::Dutch, Language::Polish, Language::Portuguese, Language::Romanian, Language::Swedish, Language::Turkish, Language::Russian, Language::Ukrainian, Language::Punjabi, Language::Chinese, Language::ChineseTraditional, Language::Japanese, Language::Korean];

    /// ISO 639-1 code, used in the settings file.
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::EnglishUk => "en_GB",
            Language::Punjabi => "pa",
            Language::Swedish => "sv",
            Language::German => "de",
            Language::French => "fr",
            Language::Spanish => "es",
            Language::ChineseTraditional => "zh_TW",
            Language::Indonesian => "id",
            Language::Romanian => "ro",
            Language::Korean => "ko",
            Language::Japanese => "ja",
            Language::Chinese => "zh",
            Language::Turkish => "tr",
            Language::Czech => "cs",
            Language::Ukrainian => "uk",
            Language::Polish => "pl",
            Language::Dutch => "nl",
            Language::Russian => "ru",
            Language::Portuguese => "pt",
            Language::Italian => "it",
        }
    }

    pub fn from_code(code: &str) -> Option<Language> {
        Language::ALL.into_iter().find(|l| l.code() == code)
    }

    /// The name of the language in that language, as language menus show it.
    pub fn native_name(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::EnglishUk => "English (United Kingdom)",
            Language::Punjabi => "ਪੰਜਾਬੀ",
            Language::Swedish => "Svenska",
            Language::German => "Deutsch",
            Language::French => "Français",
            Language::Spanish => "Español",
            Language::ChineseTraditional => "繁體中文",
            Language::Indonesian => "Bahasa Indonesia",
            Language::Romanian => "Română",
            Language::Korean => "한국어",
            Language::Japanese => "日本語",
            Language::Chinese => "简体中文",
            Language::Turkish => "Türkçe",
            Language::Czech => "Čeština",
            Language::Ukrainian => "Українська",
            Language::Polish => "Polski",
            Language::Dutch => "Nederlands",
            Language::Russian => "Русский",
            Language::Portuguese => "Português (Brasil)",
            Language::Italian => "Italiano",
        }
    }

    /// The translation file, or `None` for English (the source language).
    fn source(self) -> Option<&'static str> {
        match self {
            Language::English | Language::EnglishUk => None,
            Language::Swedish => Some(include_str!("../translations/sv.txt")),
            Language::Punjabi => Some(include_str!("../translations/pa.txt")),
            Language::German => Some(include_str!("../translations/de.txt")),
            Language::French => Some(include_str!("../translations/fr.txt")),
            Language::Spanish => Some(include_str!("../translations/es.txt")),
            Language::ChineseTraditional => Some(include_str!("../translations/zh_TW.txt")),
            Language::Indonesian => Some(include_str!("../translations/id.txt")),
            Language::Romanian => Some(include_str!("../translations/ro.txt")),
            Language::Korean => Some(include_str!("../translations/ko.txt")),
            Language::Japanese => Some(include_str!("../translations/ja.txt")),
            Language::Chinese => Some(include_str!("../translations/zh.txt")),
            Language::Turkish => Some(include_str!("../translations/tr.txt")),
            Language::Czech => Some(include_str!("../translations/cs.txt")),
            Language::Ukrainian => Some(include_str!("../translations/uk.txt")),
            Language::Polish => Some(include_str!("../translations/pl.txt")),
            Language::Dutch => Some(include_str!("../translations/nl.txt")),
            Language::Russian => Some(include_str!("../translations/ru.txt")),
            Language::Portuguese => Some(include_str!("../translations/pt.txt")),
            Language::Italian => Some(include_str!("../translations/it.txt")),
        }
    }

    fn index(self) -> u8 {
        match self {
            Language::English => 0,
            Language::EnglishUk => 19,
            Language::Punjabi => 20,
            Language::Swedish => 1,
            Language::German => 2,
            Language::French => 3,
            Language::Spanish => 4,
            Language::ChineseTraditional => 18,
            Language::Indonesian => 17,
            Language::Romanian => 16,
            Language::Korean => 15,
            Language::Japanese => 14,
            Language::Chinese => 13,
            Language::Turkish => 12,
            Language::Czech => 11,
            Language::Ukrainian => 10,
            Language::Polish => 9,
            Language::Dutch => 8,
            Language::Russian => 7,
            Language::Portuguese => 6,
            Language::Italian => 5,
        }
    }

    fn from_index(i: u8) -> Language {
        Language::ALL.into_iter().find(|l| l.index() == i).unwrap_or(Language::English)
    }

    /// The desktop language, from the usual locale variables (in the order
    /// gettext uses). Unknown languages give English.
    pub fn from_environment() -> Language {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let locale = var("LC_ALL").or_else(|| var("LC_MESSAGES")).or_else(|| var("LANG")).unwrap_or_default();
        // LANGUAGE is a list of preferences, but is ignored for the C locale.
        let mut candidates: Vec<String> = Vec::new();
        if !matches!(locale.as_str(), "" | "C" | "POSIX") && !locale.starts_with("C.") {
            if let Some(list) = var("LANGUAGE") {
                candidates.extend(list.split(':').map(str::to_owned));
            }
        }
        candidates.push(locale);
        candidates
            .iter()
            .find_map(|c| Language::from_code(&locale_code(c)))
            .unwrap_or(Language::English)
    }
}

/// The language code of a locale such as `sv_SE.UTF-8`: the language,
/// `zh_TW` for Chinese in Taiwan, Hong Kong and Macau or in the
/// traditional script (`zh_Hant`), or `en_GB` for English in the United
/// Kingdom.
pub fn locale_code(locale: &str) -> String {
    let name = locale.split(['.', '@']).next().unwrap_or("");
    let mut parts = name.split(['_', '-']);
    let language = parts.next().unwrap_or("").to_ascii_lowercase();
    let rest: Vec<String> = parts.map(str::to_ascii_uppercase).collect();
    let has = |codes: &[&str]| rest.iter().any(|p| codes.contains(&p.as_str()));
    match language.as_str() {
        "zh" if has(&["TW", "HK", "MO", "HANT"]) => "zh_TW".to_owned(),
        "en" if has(&["GB", "UK"]) => "en_GB".to_owned(),
        _ => language,
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Changes the language of the interface; takes effect on the next frame.
pub fn set_language(language: Language) {
    CURRENT.store(language.index(), Ordering::Relaxed);
}

pub fn language() -> Language {
    Language::from_index(CURRENT.load(Ordering::Relaxed))
}

/// Translates `text` into the current language.
pub fn tr(text: &str) -> &str {
    translate(language(), text)
}

/// Translates a text whose meaning depends on where it is used, such as
/// "View" (the menu, or a database view). The translation file has the
/// key `context|text`; without a translation the text itself is returned.
pub fn tr_ctx<'a>(context: &str, text: &'a str) -> &'a str {
    let Some(table) = table(language()) else { return text };
    table.get(&format!("{context}|{text}")).map_or(text, String::as_str)
}

/// Marks a text for translation without translating it, for constant
/// tables whose texts are translated with [`tr`] where they are shown.
pub const fn tr_noop(text: &'static str) -> &'static str {
    text
}

/// Translates `text` into `language`, or returns it unchanged.
pub fn translate(language: Language, text: &str) -> &str {
    table(language).and_then(|t| t.get(text)).map_or(text, String::as_str)
}

/// The parsed translation table of a language (parsed once, on first use).
fn table(language: Language) -> Option<&'static HashMap<String, String>> {
    static TABLES: [OnceLock<HashMap<String, String>>; Language::ALL.len()] = [const { OnceLock::new() }; Language::ALL.len()];
    let source = language.source()?;
    let cell = TABLES.get(usize::from(language.index()))?;
    Some(cell.get_or_init(|| parse(source).map(|entries| entries.into_iter().collect()).unwrap_or_default()))
}

/// Parses a translation file: pairs of `en: <English>` and `<code>: <text>`
/// lines. Empty lines and lines starting with `#` are ignored. In the texts,
/// `\n` is a line break and `\\` a backslash.
pub fn parse(source: &str) -> Result<Vec<(String, String)>, String> {
    let mut entries = Vec::new();
    let mut english: Option<(usize, String)> = None;
    for (n, line) in source.lines().enumerate() {
        let n = n + 1;
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, text)) = line.split_once(": ") else {
            return Err(format!("line {n}: expected \"en: <text>\" or \"<language>: <text>\""));
        };
        let text = unescape(text).map_err(|e| format!("line {n}: {e}"))?;
        match (key, english.take()) {
            ("en", None) => english = Some((n, text)),
            ("en", Some((first, _))) => return Err(format!("line {first}: the English text has no translation")),
            (_, Some((_, source))) => entries.push((source, text)),
            (_, None) => return Err(format!("line {n}: a translation without an English text")),
        }
    }
    match english {
        Some((n, _)) => Err(format!("line {n}: the English text has no translation")),
        None => Ok(entries),
    }
}

fn unescape(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            other => return Err(format!("unknown escape \\{}", other.map(String::from).unwrap_or_default())),
        }
    }
    Ok(out)
}

/// Replaces the named placeholders (`{name}`) in a translated text. Used
/// by [`trf!`](crate::trf); `{{` and `}}` stand for literal braces.
pub fn substitute(template: &str, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if rest[i..].starts_with("{{") {
            out.push('{');
            rest = &rest[i + 2..];
        } else if rest[i..].starts_with("}}") {
            out.push('}');
            rest = &rest[i + 2..];
        } else if let Some(end) = after.find('}').filter(|_| rest.as_bytes()[i] == b'{') {
            let name = &after[..end];
            match values.iter().find(|(n, _)| *n == name) {
                Some((_, value)) => out.push_str(&value.to_string()),
                None => out.push_str(&rest[i..i + end + 2]),
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[i..i + 1]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The placeholder names in a text, for checking translations.
pub fn placeholders(text: &str) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        if rest[i..].starts_with("{{") {
            rest = &rest[i + 2..];
            continue;
        }
        let Some(end) = rest[i..].find('}') else { break };
        names.push(&rest[i + 1..i + end]);
        rest = &rest[i + end + 1..];
    }
    names.sort_unstable();
    names
}

/// Translates a message and fills in named values:
/// `trf!("Opened {path}", path = p.display())`. A value can be given by
/// name alone when a variable of that name exists: `trf!("Error: {e}", e)`.
#[macro_export]
macro_rules! trf {
    ($text:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        $crate::i18n::substitute(
            $crate::i18n::tr($text),
            &[$((stringify!($name), &$crate::trf!(@value $name $(= $value)?) as &dyn ::std::fmt::Display)),*],
        )
    };
    (@value $name:ident = $value:expr) => { $value };
    (@value $name:ident) => { $name };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn substitutes_named_values() {
        let path = "/tmp/a.db";
        assert_eq!(substitute("Opened {path}{ro}", &[("path", &path), ("ro", &" (read only)")]), "Opened /tmp/a.db (read only)");
        assert_eq!(substitute("{{x}} {unknown} }", &[]), "{x} {unknown} }");
        let e = "boom";
        assert_eq!(crate::trf!("Error: {e} ({n})", e, n = 3), "Error: boom (3)");
    }

    #[test]
    fn parses_translation_files() {
        let entries = parse("# comment\n\nen: Open\\n\nsv: Öppna\\\\\n").unwrap();
        assert_eq!(entries, [("Open\n".to_owned(), "Öppna\\".to_owned())]);
        assert!(parse("en: a\nen: b\nsv: c").is_err());
        assert!(parse("sv: c").is_err());
        assert!(parse("en: a").is_err());
        assert!(parse("en: a\\x\nsv: b").is_err());
    }

    #[test]
    fn falls_back_to_english() {
        assert_eq!(translate(Language::Swedish, "No such text in any file"), "No such text in any file");
        assert_eq!(translate(Language::English, "File"), "File");
        assert_eq!(translate(Language::Swedish, "File"), "Arkiv");
        assert_eq!(translate(Language::German, "File"), "Datei");
        assert_eq!(translate(Language::German, "menu|View"), "Ansicht");
    }

    #[test]
    fn language_codes() {
        for l in Language::ALL {
            assert_eq!(Language::from_code(l.code()), Some(l));
        }
    }

    /// The Rust string literals passed to `tr(` or `trf!(` in the sources.
    fn source_texts() -> BTreeSet<String> {
        fn visit(dir: &std::path::Path, out: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    // Only the code above the tests, without comments.
                    let code: String = text
                        .split("\n#[cfg(test)]\nmod tests")
                        .next()
                        .unwrap_or("")
                        .lines()
                        .filter(|l| !l.trim_start().starts_with("//"))
                        .map(|l| format!("{l}\n"))
                        .collect();
                    out.extend(literals_after(&code, &["tr(", "tr_noop(", "tr_ctx(", "trf!("]));
                }
            }
        }
        let mut out = BTreeSet::new();
        visit(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut out);
        out
    }

    /// String literals that directly follow one of `calls` (which must not
    /// be preceded by a letter, digit or underscore, so `attr(` is skipped).
    fn literals_after(code: &str, calls: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        for call in calls {
            let mut from = 0;
            while let Some(i) = code[from..].find(call) {
                let start = from + i;
                from = start + call.len();
                let before = code[..start].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some((text, rest)) = string_literal(&code[from..]) else { continue };
                if *call == "tr_ctx(" {
                    // tr_ctx("context", "text"): the key is "context|text".
                    let rest = rest.trim_start().strip_prefix(',').unwrap_or(rest);
                    if let Some((second, _)) = string_literal(rest) {
                        out.push(format!("{text}|{second}"));
                    }
                } else {
                    out.push(text);
                }
            }
        }
        out
    }

    /// The value of the Rust string literal at the start of `code` (after
    /// white space), and the code after it.
    fn string_literal(code: &str) -> Option<(String, &str)> {
        let body = code.trim_start().strip_prefix('"')?;
        let mut text = String::new();
        let mut chars = body.char_indices();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return Some((text, &body[i + 1..])),
                '\\' => match chars.next().map(|(_, c)| c) {
                    Some('n') => text.push('\n'),
                    Some('t') => text.push('\t'),
                    Some('\n') => {
                        // Line continuation: skip the leading spaces.
                        while chars.clone().next().is_some_and(|(_, c)| c.is_whitespace()) {
                            chars.next();
                        }
                    }
                    Some(c) => text.push(c),
                    None => {}
                },
                c => text.push(c),
            }
        }
        None
    }

    /// Every translation file is valid, translates every text of the
    /// interface exactly once, keeps the placeholders and has no texts that
    /// are no longer used.
    #[test]
    fn locales() {
        assert_eq!(locale_code("sv_SE.UTF-8"), "sv");
        assert_eq!(locale_code("zh_CN.UTF-8"), "zh");
        assert_eq!(locale_code("zh_TW.UTF-8"), "zh_TW");
        assert_eq!(locale_code("zh_Hant_HK"), "zh_TW");
        assert_eq!(locale_code("de_DE@euro"), "de");
        assert_eq!(locale_code("en_GB.UTF-8"), "en_GB");
        assert_eq!(locale_code("en_US.UTF-8"), "en");
        assert_eq!(Language::from_code("zh_TW"), Some(Language::ChineseTraditional));
    }

    #[test]
    fn translations_are_complete() {
        let used = source_texts();
        assert!(used.len() > 100, "the scan of the sources found too few texts");
        for language in Language::ALL {
            let Some(source) = language.source() else { continue };
            let entries = parse(source).unwrap_or_else(|e| panic!("{}: {e}", language.code()));
            let mut seen = BTreeSet::new();
            let mut unused = Vec::new();
            for (english, text) in &entries {
                assert!(seen.insert(english.as_str()), "{}: \"{english}\" is translated twice", language.code());
                assert_eq!(placeholders(english), placeholders(text), "{}: placeholders of \"{english}\"", language.code());
                assert!(!text.trim().is_empty(), "{}: empty translation of \"{english}\"", language.code());
                if !used.contains(english) {
                    unused.push(english.as_str());
                }
            }
            let missing: Vec<&String> = used.iter().filter(|t| !seen.contains(t.as_str())).collect();
            assert!(unused.is_empty() && missing.is_empty(), "{}: texts no longer used: {unused:#?}\nmissing translations: {missing:#?}", language.code());
        }
    }
}
