//! Toolbar and tree icons.
//!
//! The icons were drawn for DB Viewer (sources in `images/src/*.svg`) and
//! rendered to 32×32 PNG files in `images/`. No artwork is taken from DB
//! Browser for SQLite. The PNG files are embedded in the binary and decoded
//! once, on first use, into textures that are kept in egui's memory.

use eframe::egui::{self, load::SizedTexture, Context, Id, TextureHandle, TextureOptions, Vec2, WidgetText};
use crate::config::{ToolbarArea, ToolbarStyle};
use std::sync::Arc;

/// Size in points at which icons are drawn.
pub const SIZE: f32 = 16.0;

macro_rules! icons {
    ($($variant:ident => $file:literal,)*) => {
        /// An icon from the `images` folder.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Icon {
            $($variant,)*
        }

        impl Icon {
            pub const ALL: &'static [Icon] = &[$(Icon::$variant,)*];

            fn png(self) -> &'static [u8] {
                match self {
                    $(Icon::$variant => include_bytes!(concat!("../../images/", $file, ".png")),)*
                }
            }

            fn name(self) -> &'static str {
                match self {
                    $(Icon::$variant => $file,)*
                }
            }
        }
    };
}

icons! {
    Database => "database",
    NewDatabase => "database_new",
    AttachDatabase => "attach_database",
    SaveDatabaseAs => "save_database_as",
    OpenProject => "open_project",
    SaveProject => "save_project",
    SaveAll => "save_all",
    OpenDatabase => "database_open",
    CloseDatabase => "database_close",
    WriteChanges => "write_changes",
    RevertChanges => "revert_changes",
    Undo => "undo",
    Table => "table",
    View => "view",
    Index => "index",
    Trigger => "trigger",
    CreateTable => "create_table",
    CreateIndex => "create_index",
    ModifyTable => "modify_table",
    Delete => "delete",
    Refresh => "refresh",
    NewRecord => "new_record",
    DeleteRecord => "delete_record",
    Find => "find",
    OpenTab => "open_tab",
    OpenSql => "open_sql",
    ExecuteAll => "execute_all",
    ExecuteLine => "execute_line",
    Stop => "stop",
    Info => "info",
    Warning => "warning",
    Sun => "sun",
    Moon => "moon",
    Print => "print",
    ClearFilters => "clear_filters",
    ClearSorting => "clear_sorting",
    SaveTable => "save_table",
    Replace => "replace",
    FindColumn => "find_column",
    Comment => "comment",
    NewBrowser => "new_browser",
    Import => "import",
    Export => "export",
    SetNull => "set_null",
    Apply => "apply",
    OpenExternal => "open_external",
    Preferences => "preferences",
}

/// Decode an embedded PNG file.
fn decode(icon: Icon) -> Result<egui::ColorImage, String> {
    let img = image::load_from_memory_with_format(icon.png(), image::ImageFormat::Png)
        .map_err(|e| format!("{}: {e}", icon.name()))?
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// The textures of all icons, in the order of [`Icon::ALL`]. A broken
/// image becomes a transparent texture so the UI keeps working.
fn textures(ctx: &Context) -> Arc<Vec<TextureHandle>> {
    let id = Id::unique("db_viewer_icon_textures");
    if let Some(t) = ctx.data(|d| d.get_temp::<Arc<Vec<TextureHandle>>>(id)) {
        return t;
    }
    let handles: Vec<TextureHandle> = Icon::ALL
        .iter()
        .map(|&icon| {
            let image = decode(icon).unwrap_or_else(|_| egui::ColorImage::filled([1, 1], egui::Color32::TRANSPARENT));
            ctx.load_texture(format!("icon_{}", icon.name()), image, TextureOptions::LINEAR)
        })
        .collect();
    let handles = Arc::new(handles);
    ctx.data_mut(|d| d.insert_temp(id, handles.clone()));
    handles
}

/// The icon as an image of the standard size.
pub fn image(ctx: &Context, icon: Icon) -> egui::Image<'static> {
    image_sized(ctx, icon, SIZE)
}

/// The icon as an image of `size` × `size` points.
pub fn image_sized(ctx: &Context, icon: Icon, size: f32) -> egui::Image<'static> {
    let index = Icon::ALL.iter().position(|&i| i == icon).unwrap_or(0);
    let id = textures(ctx)[index].id();
    egui::Image::from_texture(SizedTexture::new(id, Vec2::splat(size)))
}

/// Set how [`button`] shows toolbar buttons in each area (Preferences >
/// General > Toolbar style).
pub fn set_toolbar_styles(ctx: &Context, styles: [ToolbarStyle; 5]) {
    ctx.data_mut(|d| d.insert_temp(Id::unique("db_viewer_toolbar_styles"), styles));
}

fn toolbar_style(ctx: &Context, area: ToolbarArea) -> ToolbarStyle {
    let styles: Option<[ToolbarStyle; 5]> = ctx.data(|d| d.get_temp(Id::unique("db_viewer_toolbar_styles")));
    styles.map_or(ToolbarStyle::TextBesideIcon, |s| s[area.index()])
}

/// A toolbar button with an icon and a text, shown as the toolbar style of
/// its area says: icon only, text only, text beside or under the icon.
pub fn button(ctx: &Context, area: ToolbarArea, icon: Icon, text: impl Into<WidgetText>) -> ToolButton {
    let text = text.into();
    let button = match toolbar_style(ctx, area) {
        ToolbarStyle::IconOnly => egui::Button::image(image(ctx, icon)),
        ToolbarStyle::TextOnly => egui::Button::new(text),
        ToolbarStyle::TextBesideIcon => egui::Button::image_and_text(image(ctx, icon), text),
        ToolbarStyle::TextUnderIcon => return ToolButton::Under(image(ctx, icon), text),
    };
    ToolButton::Plain(button)
}

/// A toolbar button: an egui button, or an icon with its text below.
pub enum ToolButton {
    Plain(egui::Button<'static>),
    Under(egui::Image<'static>, WidgetText),
}

impl egui::Widget for ToolButton {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let (image, text) = match self {
            ToolButton::Plain(button) => return ui.add(button),
            ToolButton::Under(image, text) => (image, text),
        };
        let padding = ui.spacing().button_padding;
        let galley = text.into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::TextStyle::Button);
        let gap = 2.0;
        let width = SIZE.max(galley.size().x) + padding.x * 2.0;
        let height = SIZE + gap + galley.size().y + padding.y * 2.0;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact(&response);
            let frame = response.hovered() || response.has_focus() || response.is_pointer_button_down_on();
            if frame {
                ui.painter().rect(rect.expand(visuals.expansion), visuals.corner_radius, visuals.weak_bg_fill, visuals.bg_stroke, egui::StrokeKind::Inside);
            }
            let icon_rect = egui::Rect::from_min_size(egui::pos2(rect.center().x - SIZE / 2.0, rect.top() + padding.y), Vec2::splat(SIZE));
            let tint = if ui.is_enabled() { egui::Color32::WHITE } else { egui::Color32::from_white_alpha(110) };
            image.tint(tint).paint_at(ui, icon_rect);
            let text_pos = egui::pos2(rect.center().x - galley.size().x / 2.0, icon_rect.bottom() + gap);
            ui.painter().galley(text_pos, galley, visuals.text_color());
        }
        response
    }
}

/// A button with only an icon (give it a hover text).
pub fn icon_button(ctx: &Context, icon: Icon) -> egui::Button<'static> {
    egui::Button::image(image(ctx, icon))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Text under the icon makes a taller button than text beside it; each
    /// area has its own style.
    #[test]
    fn toolbar_styles_per_area() {
        let ctx = Context::default();
        let mut styles = [ToolbarStyle::TextBesideIcon; 5];
        styles[ToolbarArea::Sql.index()] = ToolbarStyle::TextUnderIcon;
        let mut sizes = Vec::new();
        ctx.run_ui(egui::RawInput::default(), |ui| {
            set_toolbar_styles(ui.ctx(), styles);
            for area in [ToolbarArea::Main, ToolbarArea::Sql] {
                sizes.push(ui.add(button(ui.ctx(), area, Icon::Find, "Find")).rect.size());
            }
        })
        .textures_delta
        .clear();
        assert!(matches!(button(&ctx, ToolbarArea::Sql, Icon::Find, "Find"), ToolButton::Under(..)));
        assert!(sizes[1].y > sizes[0].y + 10.0, "{sizes:?}");
        assert!(sizes[1].x < sizes[0].x, "{sizes:?}");
    }

    /// Every embedded icon decodes to a 32×32 image that is not empty.
    #[test]
    fn all_icons_decode() {
        for &icon in Icon::ALL {
            let image = decode(icon).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(image.size, [32, 32], "{}", icon.name());
            assert!(image.pixels.iter().any(|p| p.a() > 0), "{} is empty", icon.name());
        }
    }
}
