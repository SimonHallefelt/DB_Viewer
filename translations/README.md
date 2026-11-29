# Translations

Each file in this folder translates the interface of DB Viewer into one
language. The files are built into the program, so they are only read when
DB Viewer is compiled.

| File | Language |
|---|---|
| `cs.txt` | Czech (Čeština) |
| `de.txt` | German (Deutsch) |
| `es.txt` | Spanish (Español) |
| `fr.txt` | French (Français) |
| `id.txt` | Indonesian (Bahasa Indonesia) |
| `it.txt` | Italian (Italiano) |
| `ja.txt` | Japanese (日本語) |
| `ko.txt` | Korean (한국어) |
| `nl.txt` | Dutch (Nederlands) |
| `pa.txt` | Punjabi, Gurmukhi script (ਪੰਜਾਬੀ) |
| `pl.txt` | Polish (Polski) |
| `pt.txt` | Brazilian Portuguese (Português do Brasil) |
| `ro.txt` | Romanian (Română) |
| `ru.txt` | Russian (Русский) |
| `sv.txt` | Swedish (Svenska) |
| `tr.txt` | Turkish (Türkçe) |
| `uk.txt` | Ukrainian (Українська) |
| `zh.txt` | Simplified Chinese (简体中文) |
| `zh_TW.txt` | Traditional Chinese (繁體中文) |

English is the source language and needs no file. Its texts use British
spelling, so "English (United Kingdom)" (`en_GB`, a language of its own in
the Language list) shows them too.

## File format

The file is a list of pairs: a line with the English text, then a line with
the translation.

```
en: Open Database…
sv: Öppna databas…
```

* Empty lines and lines starting with `#` are ignored.
* `\n` stands for a line break and `\\` for a backslash.
* Names in braces, such as `{path}` or `{n}`, are filled in by the program.
  They must appear in the translation with exactly the same names, but may
  be moved: `en: Opened {path}` → `sv: Öppnade {path}`.
* A few texts carry a context before a `|` because the same English word
  has several meanings, for example `menu|View` (the View menu, Swedish
  "Visa") as opposed to `View` (a database view, Swedish "Vy").

## Adding a language

1. Copy `sv.txt` to `<code>.txt`, where `<code>` is the ISO 639-1 code of
   the language (for example `de` for German), and replace the `sv:`
   lines with translations (keeping the `en:` lines unchanged).
2. In `src/i18n.rs`, add the language to `Language` (`ALL`, `code`,
   `native_name`, `source` and `index`); `table` and `from_index` work for
   every language in `ALL` without changes.
3. Run `cargo test`. The test `translations_are_complete` reports texts
   that are missing, duplicated, no longer used or have wrong placeholders.

## Changing texts in the code

When a text in a `tr(…)`, `tr_ctx(…)`, `tr_noop(…)` or `trf!(…)` call is
added or changed, add or update its entry in every translation file;
`cargo test` lists what is missing.
