//! "Edit Pragmas" tab.

use crate::i18n::tr;
use super::App;
use crate::db::{Database, PragmaKind, PRAGMAS};
use eframe::egui::{self, RichText};
use rusqlite::types::Value;

#[derive(Default)]
pub struct PragmaState {
    /// Current value of each pragma in `PRAGMAS` as text (None = unavailable).
    values: Vec<Option<String>>,
    edited: Vec<Option<String>>,
    /// The frame in which the tab was last drawn.
    last_frame: Option<u64>,
}

impl PragmaState {
    pub fn load(&mut self, db: Option<&Database>) {
        self.values = PRAGMAS
            .iter()
            .map(|p| {
                db.and_then(|db| db.read_pragma(p.name).ok()).map(|v| match v {
                    Value::Integer(i) => i.to_string(),
                    Value::Text(t) => t.to_ascii_lowercase(),
                    Value::Real(f) => crate::sql::real_text(f),
                    _ => String::new(),
                })
            })
            .collect();
        self.edited = self.values.clone();
    }

    fn is_modified(&self) -> bool {
        self.values != self.edited
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    if app.db.is_none() {
        ui.centered_and_justified(|ui| ui.label(RichText::new(tr("No database opened.")).weak()));
        return;
    }
    // The values are read again whenever the tab is shown,
    // since PRAGMA statements in Execute SQL may have changed them,
    // unless the user has edited values that are not saved.
    let frame = ui.ctx().cumulative_frame_nr();
    let just_shown = app.pragmas.last_frame.is_none_or(|f| f + 1 < frame);
    app.pragmas.last_frame = Some(frame);
    if app.pragmas.values.len() != PRAGMAS.len() || (just_shown && !app.pragmas.is_modified()) {
        app.pragmas.load(app.db.as_ref());
    }
    let writable = app.is_writable();
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        egui::Grid::new("pragma_grid").num_columns(2).spacing([24.0, 6.0]).striped(true).show(ui, |ui| {
            for (i, def) in PRAGMAS.iter().enumerate() {
                ui.label(tr(def.label)).on_hover_text(format!("PRAGMA {}", def.name));
                let Some(value) = app.pragmas.edited[i].as_mut() else {
                    ui.label(RichText::new(tr("not available")).weak());
                    ui.end_row();
                    continue;
                };
                ui.add_enabled_ui(writable, |ui| match def.kind {
                    PragmaKind::Bool => {
                        let mut on = value == "1";
                        if ui.checkbox(&mut on, "").changed() {
                            *value = if on { "1".into() } else { "0".into() };
                        }
                    }
                    PragmaKind::Int => {
                        ui.add(egui::TextEdit::singleline(value).desired_width(140.0));
                    }
                    PragmaKind::Choice(choices) => {
                        let idx = value.parse::<usize>().unwrap_or(0);
                        egui::ComboBox::from_id_salt(def.name)
                            .width(140.0)
                            .selected_text(choices.get(idx).copied().unwrap_or("?"))
                            .show_ui(ui, |ui| {
                                for (n, label) in choices.iter().enumerate() {
                                    if ui.selectable_label(n == idx, *label).clicked() {
                                        *value = n.to_string();
                                    }
                                }
                            });
                    }
                    PragmaKind::Keyword(choices) => {
                        egui::ComboBox::from_id_salt(def.name)
                            .width(140.0)
                            .selected_text(value.to_ascii_uppercase())
                            .show_ui(ui, |ui| {
                                for kw in choices {
                                    if ui.selectable_label(value == kw, kw.to_ascii_uppercase()).clicked() {
                                        *value = (*kw).to_owned();
                                    }
                                }
                            });
                    }
                });
                ui.end_row();
            }
        });
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let modified = app.pragmas.is_modified();
            if ui.add_enabled(writable && modified, egui::Button::new(tr("Save"))).clicked() {
                save(app);
            }
            if ui.add_enabled(modified, egui::Button::new(tr("Cancel"))).on_hover_text(tr("Discard the edited values")).clicked() {
                app.pragmas.edited = app.pragmas.values.clone();
            }
        });
    });
}

fn save(app: &mut App) {
    let Some(db) = app.db.as_mut() else { return };
    let mut vacuum = false;
    let mut errors = Vec::new();
    for (i, def) in PRAGMAS.iter().enumerate() {
        let (Some(old), Some(new)) = (&app.pragmas.values[i], &app.pragmas.edited[i]) else { continue };
        if old == new {
            continue;
        }
        match db.write_pragma(def, new.trim()) {
            Ok(()) => vacuum |= def.needs_vacuum,
            Err(e) => errors.push(format!("{}: {e}", tr(def.label))),
        }
    }
    if vacuum && errors.is_empty() {
        if let Err(e) = db.vacuum() {
            errors.push(format!("VACUUM: {e}"));
        }
    }
    let wanted = app.pragmas.edited.clone();
    app.pragmas.load(app.db.as_ref());
    // SQLite keeps the page size without an error in WAL mode.
    if let Some(i) = PRAGMAS.iter().position(|p| p.name == "page_size") {
        let (asked, now) = (wanted[i].as_deref().map(str::trim), app.pragmas.values[i].as_deref());
        if errors.is_empty() && asked.is_some() && asked != now {
            errors.push(tr("Page Size: SQLite kept the old value. The page size cannot be changed while the journal mode is WAL.").to_owned());
        }
    }
    if errors.is_empty() {
        app.status = tr("Pragmas saved.").into();
    } else {
        app.show_error(tr("Edit Pragmas"), errors.join("\n"));
    }
}
