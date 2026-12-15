//! Visual styles: a plain light style with grey panels and blue
//! selections, and a matching dark style.

use crate::config::{Settings, SyntaxHighlighting, SyntaxItem, ThemeChoice};
use eframe::egui::{self, Color32, CornerRadius, Stroke, Theme, ThemePreference, Visuals};

/// Accent colour used for selections.
pub const ACCENT: Color32 = Color32::from_rgb(0x30, 0x8c, 0xc6);

fn light_visuals() -> Visuals {
    let mut v = Visuals::light();
    let window = Color32::from_rgb(0xef, 0xef, 0xef);
    v.panel_fill = window;
    v.window_fill = window;
    v.faint_bg_color = Color32::from_rgb(0xf7, 0xf7, 0xf7);
    v.extreme_bg_color = Color32::WHITE;
    v.text_edit_bg_color = Some(Color32::WHITE);
    v.code_bg_color = Color32::from_rgb(0xf4, 0xf4, 0xf4);
    v.selection.bg_fill = ACCENT;
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = Color32::from_rgb(0x00, 0x66, 0xcc);
    v.window_corner_radius = CornerRadius::same(4);
    v.menu_corner_radius = CornerRadius::same(2);
    v.override_text_color = Some(Color32::from_rgb(0x1e, 0x1e, 0x1e));

    let border = Color32::from_rgb(0xb4, 0xb4, 0xb4);
    let button = Color32::from_rgb(0xf6, 0xf6, 0xf6);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(2);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0xc8, 0xc8, 0xc8));
    v.widgets.noninteractive.bg_fill = window;
    v.widgets.inactive.weak_bg_fill = button;
    v.widgets.inactive.bg_fill = Color32::from_rgb(0xfc, 0xfc, 0xfc);
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, border);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0xe8, 0xf1, 0xf8);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0xe8, 0xf1, 0xf8);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0xd4, 0xe6, 0xf3);
    v.widgets.active.bg_fill = Color32::from_rgb(0xd4, 0xe6, 0xf3);
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.open.weak_bg_fill = Color32::from_rgb(0xdd, 0xdd, 0xdd);
    v
}

fn dark_visuals() -> Visuals {
    let mut v = Visuals::dark();
    let window = Color32::from_rgb(0x35, 0x35, 0x35);
    v.panel_fill = window;
    v.window_fill = window;
    v.faint_bg_color = Color32::from_rgb(0x2e, 0x2e, 0x2e);
    v.extreme_bg_color = Color32::from_rgb(0x23, 0x23, 0x23);
    v.code_bg_color = Color32::from_rgb(0x2a, 0x2a, 0x2a);
    v.selection.bg_fill = Color32::from_rgb(0x2a, 0x6f, 0xa3);
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.window_corner_radius = CornerRadius::same(4);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(2);
    }
    v
}

/// Background and text colour of a notice the user should not miss, and the
/// stronger ones that draw attention to it for a moment.
pub fn notice_colors(dark: bool, strong: bool) -> (Color32, Color32) {
    match (dark, strong) {
        (true, false) => (Color32::from_rgb(0x57, 0x41, 0x0c), Color32::from_rgb(0xff, 0xec, 0xbf)),
        (true, true) => (Color32::from_rgb(0xe0, 0x9a, 0x10), Color32::BLACK),
        (false, false) => (Color32::from_rgb(0xff, 0xec, 0xb3), Color32::from_rgb(0x4a, 0x33, 0x00)),
        (false, true) => (Color32::from_rgb(0xff, 0xb3, 0x1a), Color32::BLACK),
    }
}

/// Apply the theme and zoom factor from the settings.
pub fn apply(ctx: &egui::Context, settings: &Settings) {
    ctx.set_visuals_of(Theme::Light, light_visuals());
    ctx.set_visuals_of(Theme::Dark, dark_visuals());
    ctx.set_theme(match settings.theme {
        ThemeChoice::FollowDesktop => ThemePreference::System,
        ThemeChoice::Light => ThemePreference::Light,
        ThemeChoice::Dark => ThemePreference::Dark,
    });
    // The keys for zooming are handled by the application, which remembers
    // the zoom factor.
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.set_zoom_factor(settings.zoom);
    super::icons::set_toolbar_styles(ctx, settings.toolbar_styles);
}

/// Use another font size for the rest of `ui` (Preferences: font sizes of
/// the structure tree, the data grid and the results). 0 keeps the size.
/// Use an installed font family (Preferences) for the rest of `ui`; an
/// empty name keeps the built-in font.
pub fn set_font_family(ui: &mut egui::Ui, name: &str) {
    if name.is_empty() {
        return;
    }
    let family = super::fonts::family(ui.ctx(), name, false);
    let style = ui.style_mut();
    for text_style in [egui::TextStyle::Body, egui::TextStyle::Button] {
        if let Some(font) = style.text_styles.get_mut(&text_style) {
            font.family = family.clone();
        }
    }
}

pub fn set_font_size(ui: &mut egui::Ui, size: f32) {
    if size <= 0.0 {
        return;
    }
    let style = ui.style_mut();
    for text_style in [egui::TextStyle::Body, egui::TextStyle::Monospace, egui::TextStyle::Button] {
        if let Some(font) = style.text_styles.get_mut(&text_style) {
            font.size = size;
        }
    }
}

/// Colour and font style of one kind of text in the SQL editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TokenStyle {
    pub color: Color32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// Colours of the SQL editor and the cell editor: the syntax highlighting
/// table of Preferences > SQL, with the colours of the application style
/// where no colour is set.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntaxColors {
    pub keyword: TokenStyle,
    pub function: TokenStyle,
    pub table: TokenStyle,
    pub comment: TokenStyle,
    pub identifier: TokenStyle,
    pub string: TokenStyle,
    pub current_line: Color32,
    pub background: Color32,
    pub foreground: Color32,
    pub selection_bg: Color32,
    pub selection_fg: Color32,
    /// Background of matching parentheses.
    pub highlight: Color32,
    /// Background of matches marked by Find All.
    pub mark: Color32,
}

/// The default colour of an item of the syntax highlighting in the
/// style of `visuals`.
pub fn default_syntax_color(item: SyntaxItem, visuals: &Visuals) -> Color32 {
    let rgb = Color32::from_rgb;
    let background = visuals.text_edit_bg_color();
    match (item, visuals.dark_mode) {
        (SyntaxItem::Background, _) => background,
        (SyntaxItem::Foreground, _) => visuals.text_color(),
        (SyntaxItem::SelectionBackground, _) => visuals.selection.bg_fill,
        (SyntaxItem::SelectionForeground, _) => visuals.selection.stroke.color,
        (SyntaxItem::Keyword, false) => rgb(0x00, 0x00, 0x80),
        (SyntaxItem::Function, false) => rgb(0x00, 0x00, 0xff),
        (SyntaxItem::Table, false) => rgb(0x00, 0x80, 0x80),
        (SyntaxItem::Comment, false) => rgb(0x00, 0x80, 0x00),
        (SyntaxItem::Identifier, false) => rgb(0x80, 0x00, 0x80),
        (SyntaxItem::String, false) => rgb(0xff, 0x00, 0x00),
        (SyntaxItem::CurrentLine, false) => rgb(236, 236, 245),
        (SyntaxItem::Highlight, false) => rgb(0x00, 0xff, 0xff),
        (SyntaxItem::Keyword, true) => rgb(82, 148, 226),
        (SyntaxItem::Function, true) => rgb(0xff, 0xff, 0x00),
        (SyntaxItem::Table, true) => rgb(0x00, 0xff, 0xff),
        (SyntaxItem::Comment, true) => rgb(0x00, 0xff, 0x00),
        (SyntaxItem::Identifier, true) => rgb(221, 160, 221),
        (SyntaxItem::String, true) => rgb(0xc0, 0xc0, 0xc0),
        // The background, 50 % lighter.
        (SyntaxItem::CurrentLine, true) => {
            let [r, g, b, _] = background.to_array();
            let max = r.max(g).max(b).max(1) as f32;
            let scale = ((max * 1.5).min(255.0) / max).max(1.0);
            let light = |c: u8| ((c.max(1) as f32 * scale).round().min(255.0)) as u8;
            if max <= 1.0 { rgb(0x80, 0x80, 0x80) } else { rgb(light(r), light(g), light(b)) }
        }
        (SyntaxItem::Highlight, true) => rgb(79, 148, 205),
    }
}

pub fn syntax_colors(visuals: &Visuals, settings: &SyntaxHighlighting) -> SyntaxColors {
    let color = |item: SyntaxItem| settings.get(item).color.map_or_else(|| default_syntax_color(item, visuals), |[r, g, b]| Color32::from_rgb(r, g, b));
    let style = |item: SyntaxItem| {
        let f = settings.get(item);
        TokenStyle { color: color(item), bold: f.bold, italic: f.italic, underline: f.underline }
    };
    SyntaxColors {
        keyword: style(SyntaxItem::Keyword),
        function: style(SyntaxItem::Function),
        table: style(SyntaxItem::Table),
        comment: style(SyntaxItem::Comment),
        identifier: style(SyntaxItem::Identifier),
        string: style(SyntaxItem::String),
        current_line: color(SyntaxItem::CurrentLine),
        background: color(SyntaxItem::Background),
        foreground: color(SyntaxItem::Foreground),
        selection_bg: color(SyntaxItem::SelectionBackground),
        selection_fg: color(SyntaxItem::SelectionForeground),
        highlight: color(SyntaxItem::Highlight),
        mark: if visuals.dark_mode { Color32::from_rgb(0x61, 0x5a, 0x1e) } else { Color32::from_rgb(0xff, 0xec, 0x80) },
    }
}

/// Text colour used for NULL values in grids.
pub fn null_color(dark: bool) -> Color32 {
    if dark { Color32::from_gray(0x90) } else { Color32::from_gray(0x80) }
}

/// Background of NULL cells (slightly shaded).
pub fn null_bg(dark: bool) -> Color32 {
    if dark { Color32::from_rgba_unmultiplied(255, 255, 255, 10) } else { Color32::from_rgba_unmultiplied(0, 0, 0, 12) }
}
