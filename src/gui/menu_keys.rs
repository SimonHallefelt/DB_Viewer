//! Mnemonics of the items inside the menus, such as "&New Database":
//! each item of an open menu has one letter underlined, and pressing that
//! letter (without Ctrl or Alt) chooses the item. The letters are given in
//! the order of the items: the first free initial of a word, else any free
//! letter or digit, so translated menus get letters too.

use eframe::egui::{self, Color32, Event, Key, Modifiers, Response, Ui, WidgetText};
use std::cell::{Cell, RefCell};

/// The methods take `&self` so that an item can be written as
/// `m.hit(&ui.button(m.text(label)))`.
pub struct MenuKeys {
    /// Memory key: whether a submenu of this menu was open in the last
    /// frame (then the submenu gets the keys).
    id: egui::Id,
    used: RefCell<Vec<char>>,
    /// The letter pressed in this frame, if this menu gets the keys.
    pressed: Cell<Option<char>>,
    /// The letter of the item made last by [`MenuKeys::text`].
    last: Cell<Option<char>>,
}

impl MenuKeys {
    /// Start the mnemonics of the menu that is drawn into `ui`.
    pub fn new(ui: &Ui) -> Self {
        let id = ui.scope_id().with("menu_keys_child_open");
        let ctx = ui.ctx();
        let child_open = ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<bool>(id)));
        // An open menu takes the letters, also from a focused text field.
        let pressed = if child_open { None } else { take_letter(ctx) };
        MenuKeys { id, used: RefCell::new(Vec::new()), pressed: Cell::new(pressed), last: Cell::new(None) }
    }

    /// The label with its mnemonic underlined (and the letter remembered
    /// for the next call of [`MenuKeys::hit`] or [`MenuKeys::toggled`]).
    pub fn text(&self, label: impl AsRef<str>) -> WidgetText {
        let label = label.as_ref();
        let index = standard_letter(label).filter(|i| label.chars().nth(*i).is_some_and(|c| !self.used.borrow().contains(&c.to_ascii_lowercase()))).or_else(|| pick(label, &self.used.borrow()));
        let letter = index.and_then(|i| label.chars().nth(i)).map(|c| c.to_ascii_lowercase());
        self.last.set(letter);
        if let Some(c) = letter {
            self.used.borrow_mut().push(c);
        }
        underlined(label, index)
    }

    /// Whether the item was clicked or its letter pressed (enabled items
    /// only). A pressed letter closes the menus.
    pub fn hit(&self, resp: &Response) -> bool {
        let letter = self.last.take();
        if resp.clicked() {
            return true;
        }
        if resp.enabled() && letter.is_some() && letter == self.pressed.get() {
            self.pressed.set(None);
            egui::Popup::close_all(&resp.ctx);
            return true;
        }
        false
    }

    /// [`MenuKeys::hit`] for a check box: a pressed letter switches it.
    pub fn toggled(&self, resp: &Response, value: &mut bool) -> bool {
        if resp.changed() {
            self.last.set(None);
            return true;
        }
        if self.hit(resp) {
            *value = !*value;
            return true;
        }
        false
    }

    /// A submenu whose letter opens it.
    pub fn submenu<R>(&self, ui: &mut Ui, label: impl AsRef<str>, add_contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let text = self.text(label);
        let parent = self.id;
        let inner = ui.menu_button(text, |ui| {
            // The submenu is open: it gets the keys in the next frame.
            ui.ctx().data_mut(|d| d.insert_temp(parent, true));
            add_contents(ui)
        });
        let letter = self.last.take();
        if inner.response.enabled() && letter.is_some() && letter == self.pressed.get() {
            self.pressed.set(None);
            // egui keeps the open submenu in the state of the parent menu.
            let id = egui::containers::menu::SubMenu::id_from_widget_id(inner.response.id);
            egui::containers::menu::MenuState::from_ui(ui, |state, _| state.open_item = Some(id));
            // Otherwise egui closes a submenu that was not shown before.
            egui::containers::menu::MenuState::mark_shown(ui.ctx(), id);
            ui.ctx().request_repaint();
        }
        inner.inner
    }
}

/// The first letter key (or digit) pressed without Ctrl or Alt in this
/// frame; it is taken out of the input so that nothing else reacts to it.
fn take_letter(ctx: &egui::Context) -> Option<char> {
    ctx.input_mut(|i| {
        let found = i.events.iter().find_map(|e| match e {
            Event::Key { key, pressed: true, modifiers, .. } if !modifiers.ctrl && !modifiers.alt && !modifiers.command => key_char(*key).map(|c| (*key, *modifiers, c)),
            _ => None,
        });
        let (key, modifiers, c) = found?;
        i.consume_key(Modifiers { shift: modifiers.shift, ..Modifiers::NONE }, key);
        i.events.retain(|e| !matches!(e, Event::Text(t) if t.eq_ignore_ascii_case(&c.to_string())));
        Some(c)
    })
}

/// The letter or digit of a key.
fn key_char(key: Key) -> Option<char> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

/// The English menu items with their standard letters ("&" marks the
/// letter). Translated items get their letters automatically.
const STANDARD_LETTERS: &[&str] = &[
    "&New Database…",
    "New In-&Memory Database",
    "&Open Database…",
    "Open Data&base Read Only…",
    "&Attach Database…",
    "&Recent Files",
    "Save Database &As…",
    "&Close Database",
    "&Write Changes",
    "&Revert Changes",
    "&Undo",
    "&Import",
    "&Export",
    "&Database from SQL file…",
    "&Table from CSV file…",
    "&Database to SQL file…",
    "&Table(s) as CSV file…",
    "Table(&s) to JSON…",
    "Open &Project…",
    "Sa&ve Project",
    "&Save Project As…",
    "Close Pro&ject",
    "Save A&ll",
    "E&xit",
    "&Create Table…",
    "&Modify Table…",
    "&Delete Table…",
    "Create &Index…",
    "&Preferences…",
    "&DB Toolbar",
    "Compact &Database…",
    "&Integrity Check",
    "&Quick Integrity Check",
    "&Foreign-Key Check",
    "&Optimize",
    "Show &Row Counts",
    "W&hat's This?",
    "Bug &Report…",
    "Feature Re&quest…",
    "&About…",
];

/// The standard letter of an English menu item (an Undo item such as "Undo Edit
/// Cell" uses the U of "&Undo").
fn standard_letter(label: &str) -> Option<usize> {
    if label.starts_with("Undo") {
        return Some(0);
    }
    STANDARD_LETTERS.iter().find(|l| l.replace('&', "") == label).and_then(|l| l.chars().position(|c| c == '&'))
}

/// The character index of the mnemonic: the first free initial of a word,
/// else the first free letter or digit.
fn pick(label: &str, used: &[char]) -> Option<usize> {
    let chars: Vec<char> = label.chars().collect();
    let free = |i: &usize| chars[*i].is_ascii_alphanumeric() && !used.contains(&chars[*i].to_ascii_lowercase());
    let initial = |i: &usize| *i == 0 || !chars[*i - 1].is_alphanumeric();
    (0..chars.len()).filter(free).find(initial).or_else(|| (0..chars.len()).find(free))
}

/// The label with the character at `index` underlined. Only letters and
/// digits that can be typed as a key (ASCII) are underlined: the others
/// cannot be pressed, and underlining a single character of scripts such
/// as Gurmukhi would split it from its vowel signs.
pub fn underlined(label: &str, index: Option<usize>) -> WidgetText {
    let plain = egui::TextFormat { color: Color32::PLACEHOLDER, ..Default::default() };
    let line = egui::TextFormat { underline: egui::Stroke::new(1.0, Color32::PLACEHOLDER), ..plain.clone() };
    let at = index
        .and_then(|n| label.char_indices().nth(n))
        .filter(|(_, c)| c.is_ascii_alphanumeric())
        .map(|(i, c)| (i, i + c.len_utf8()));
    let mut job = egui::text::LayoutJob::default();
    match at {
        Some((a, b)) => {
            job.append(&label[..a], 0.0, plain.clone());
            job.append(&label[a..b], 0.0, line);
            job.append(&label[b..], 0.0, plain);
        }
        None => job.append(label, 0.0, plain),
    }
    WidgetText::LayoutJob(job.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only letters that can be pressed are underlined; a Gurmukhi label
    /// stays in one piece so that it is shaped correctly.
    #[test]
    fn underlining() {
        let sections = |text: WidgetText| match text {
            WidgetText::LayoutJob(job) => job.sections.iter().filter(|s| !s.byte_range.is_empty()).count(),
            _ => 0,
        };
        assert_eq!(sections(underlined("File", Some(0))), 2);
        assert_eq!(sections(underlined("ਫ਼ਾਈਲ", Some(0))), 1);
        assert_eq!(sections(underlined("Файл", Some(0))), 1);
    }

    #[test]
    fn letters() {
        let mut used = Vec::new();
        let mut take = |label: &str| {
            let i = pick(label, &used).unwrap();
            let c = label.chars().nth(i).unwrap().to_ascii_lowercase();
            used.push(c);
            c
        };
        assert_eq!(take("New Database…"), 'n');
        assert_eq!(take("New In-Memory Database"), 'i', "the next free initial");
        assert_eq!(take("Open Database…"), 'o');
        assert_eq!(take("Open Database Read Only…"), 'd');
        assert_eq!(take("Do Not Disturb"), 't', "no free initial: the first free letter");
        assert_eq!(take("1 /tmp/a.db"), '1');
        assert_eq!(pick("…", &[]), None);
        assert_eq!(key_char(Key::A), Some('a'));
        assert_eq!(key_char(Key::Num1), Some('1'));
        assert_eq!(key_char(Key::Enter), None);
    }

    /// Pressing an item's letter chooses it; in a parent menu whose submenu
    /// is open nothing happens.
    #[test]
    fn standard_letters() {
        assert_eq!(standard_letter("Open Database Read Only…"), Some(9));
        assert_eq!(standard_letter("Exit"), Some(1));
        assert_eq!(standard_letter("Undo Edit Cell"), Some(0));
        assert_eq!(standard_letter("Zoom In"), None, "not a standard item: chosen automatically");
        for l in STANDARD_LETTERS {
            assert_eq!(l.matches('&').count(), 1, "{l}");
        }
    }

    #[test]
    fn pressing_a_letter() {
        let ctx = egui::Context::default();
        let press = |key: Key| egui::RawInput {
            events: vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }, Event::Text(key.name().to_lowercase())],
            ..Default::default()
        };
        let mut chosen = Vec::new();
        for input in [egui::RawInput::default(), press(Key::O)] {
            ctx.run_ui(input, |ui| {
                let m = MenuKeys::new(ui);
                for label in ["New", "Open"] {
                    let text = m.text(label);
                    if m.hit(&ui.button(text)) {
                        chosen.push(label);
                    }
                }
                // The key was taken out of the input.
                assert!(!ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Text(_)))));
            })
            .textures_delta
            .clear();
        }
        assert_eq!(chosen, ["Open"]);
    }

    /// A submenu's letter opens it, and then its items get the letters.
    #[test]
    fn submenu_letter() {
        let ctx = egui::Context::default();
        let press = |key: Key| egui::RawInput {
            events: vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }],
            ..Default::default()
        };
        let mut chosen = Vec::new();
        // The menu opens in the first frame (a sizing pass without
        // interaction).
        for input in [egui::RawInput::default(), egui::RawInput::default(), press(Key::I), egui::RawInput::default(), press(Key::C), egui::RawInput::default()] {
            ctx.run_ui(input, |ui| {
                egui::MenuBar::new().ui(ui, |ui| {
                    let r = ui.push_id("test_menu", |ui| {
                        ui.menu_button("File", |ui| {
                            let m = MenuKeys::new(ui);
                            m.submenu(ui, "Import", |ui| {
                                let m = MenuKeys::new(ui);
                                if m.hit(&ui.button(m.text("CSV"))) {
                                    chosen.push("CSV");
                                }
                            });
                            if m.hit(&ui.button(m.text("Close"))) {
                                chosen.push("Close");
                            }
                        })
                    });
                    // Open the File menu (as a click on it would).
                    if r.inner.inner.is_none() && chosen.is_empty() {
                        egui::Popup::open_id(ui.ctx(), r.inner.response.id.with("popup"));
                    }
                });
            })
            .textures_delta
            .clear();
        }
        assert_eq!(chosen, ["CSV"], "C goes to the open submenu, not to Close");
    }
}
