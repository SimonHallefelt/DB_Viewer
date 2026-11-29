//! One look for every row of tabs (the main tabs, the dock tabs, the data
//! browsers, the SQL tabs and the tabs of dialogs): a tab has a fixed
//! height, its title and its optional close button are centred
//! vertically, and the shown tab is highlighted. Toolbars are drawn as
//! framed bands (`band`), the same in every main tab.

use eframe::egui::{self, Align2, FontId, Sense, TextStyle};

/// Space between the edge of a tab and its title.
const PADDING: f32 = 8.0;
/// Size of the close button (✖) and the space before it.
const CLOSE_SIZE: f32 = 14.0;
const CLOSE_GAP: f32 = 4.0;

/// What happened to a tab in this frame.
pub struct TabOutput {
    /// The tab itself (clicks, double clicks, drags, context menu).
    pub response: egui::Response,
    /// The close button was clicked.
    pub close_clicked: bool,
}

/// Draw one tab. `close_tip` adds a close button (✖) inside the tab with
/// that tooltip; `sense` is what the tab reacts to (click, or click and
/// drag for tabs that can be moved).
pub fn tab(ui: &mut egui::Ui, title: &str, active: bool, close_tip: Option<&str>, sense: Sense) -> TabOutput {
    let height = ui.spacing().interact_size.y;
    let font = TextStyle::Button.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(title.to_owned(), font, egui::Color32::PLACEHOLDER);
    let close_width = if close_tip.is_some() { CLOSE_GAP + CLOSE_SIZE } else { 0.0 };
    let size = egui::vec2(PADDING + galley.size().x + close_width + PADDING, height);
    let (rect, response) = ui.allocate_exact_size(size, sense);
    // The close button is registered after the tab, so it gets the clicks
    // on it.
    let close = close_tip.map(|tip| {
        let close_rect = egui::Rect::from_center_size(egui::pos2(rect.right() - PADDING - CLOSE_SIZE / 2.0, rect.center().y), egui::vec2(CLOSE_SIZE, CLOSE_SIZE));
        let resp = ui.interact(close_rect, response.id.with("close"), Sense::click()).on_hover_text(tip);
        (close_rect, resp)
    });
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let hovered = response.hovered() || close.as_ref().is_some_and(|(_, r)| r.hovered());
        let (fill, text_color) = if active {
            (visuals.selection.bg_fill, visuals.selection.stroke.color)
        } else if hovered {
            (visuals.widgets.hovered.weak_bg_fill, visuals.widgets.hovered.text_color())
        } else {
            (visuals.widgets.inactive.weak_bg_fill, visuals.widgets.inactive.text_color())
        };
        let painter = ui.painter();
        painter.rect(rect, 4.0, fill, visuals.widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);
        let text_pos = egui::pos2(rect.left() + PADDING, rect.center().y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, text_color);
        if let Some((close_rect, resp)) = &close {
            if resp.hovered() {
                painter.rect_filled(close_rect.expand(1.0), 3.0, text_color.gamma_multiply(0.25));
            }
            painter.text(close_rect.center(), Align2::CENTER_CENTER, "✖", FontId::proportional(CLOSE_SIZE * 0.72), text_color);
        }
    }
    let close_clicked = close.is_some_and(|(_, r)| r.clicked());
    TabOutput { response, close_clicked }
}

/// A row of tabs for choosing one value, like `selectable_value` (the
/// tabs of dialogs). Returns whether the choice changed.
pub fn tab_row<T: PartialEq + Copy>(ui: &mut egui::Ui, current: &mut T, tabs: &[(T, String)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (value, label) in tabs {
            if tab(ui, label, *current == *value, None, Sense::click()).response.clicked() && *current != *value {
                *current = *value;
                changed = true;
            }
        }
    });
    changed
}

/// The kinds of toolbar rows (bands).
#[derive(Clone, Copy)]
pub enum Band {
    /// What is shown (the table band of Browse Data).
    Table,
    /// Buttons that act on it (the toolbars of every tab).
    Actions,
    /// The Format toolbar.
    Format,
}

/// One row of toolbar buttons in a frame of its own, each kind with its
/// own shade, so that the rows are easy to tell apart (also when a row
/// wraps onto a second line). Used by the toolbars of all main tabs.
pub fn band(ui: &mut egui::Ui, kind: Band, add: impl FnOnce(&mut egui::Ui)) {
    let v = ui.visuals();
    let fill = match kind {
        Band::Table => v.faint_bg_color,
        Band::Actions => v.extreme_bg_color,
        Band::Format => v.selection.bg_fill.gamma_multiply(0.22),
    };
    egui::Frame::new()
        .fill(fill)
        .stroke(v.widgets.noninteractive.bg_stroke)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 3))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(add);
        });
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every tab has the same height, whatever its title and whether it
    /// has a close button; clicking the close button does not click the
    /// tab.
    #[test]
    fn tabs_have_one_height() {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 100.0));
        let mut rects = Vec::new();
        let run = |events: Vec<egui::Event>| {
            let mut out = Vec::new();
            ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                ui.horizontal(|ui| {
                    for (title, active, close) in [("customers", true, true), ("orders", false, true), ("gy", false, false), ("Ägypten (2)", false, false)] {
                        let t = tab(ui, title, active, close.then_some("Close"), Sense::click());
                        out.push((t.response.rect, t.response.clicked(), t.close_clicked));
                    }
                });
            })
            .textures_delta
            .clear();
            out
        };
        rects.extend(run(Vec::new()));
        let heights: Vec<f32> = rects.iter().map(|(r, _, _)| r.height()).collect();
        assert!(heights.iter().all(|h| (h - heights[0]).abs() < 0.01), "{heights:?}");
        let tops: Vec<f32> = rects.iter().map(|(r, _, _)| r.top()).collect();
        assert!(tops.iter().all(|t| (t - tops[0]).abs() < 0.01), "{tops:?}");
        // Click the ✖ of the first tab.
        let at = egui::pos2(rects[0].0.right() - PADDING - CLOSE_SIZE / 2.0, rects[0].0.center().y);
        let press = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        run(vec![egui::Event::PointerMoved(at)]);
        run(vec![press(true)]);
        let out = run(vec![press(false)]);
        assert!(out[0].2 && !out[0].1, "the close button is clicked, not the tab");
    }
}
