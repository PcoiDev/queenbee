//! Windows 10 look (Metro / Fluent "v1") for egui.
//!
//! - follows the system light/dark theme (eframe switches automatically);
//! - uses the Windows accent color (Settings > Personalization > Colors);
//! - Segoe UI (Light for big titles) and Segoe MDL2 Assets icons;
//! - square corners, flat gray buttons with a 2 px border on hover,
//!   pure white / pure black page background, like Windows 10 Settings.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontFamily, FontId, Margin, Stroke, TextStyle, Theme,
    Visuals, epaint::text::FontInsert, epaint::text::FontPriority, epaint::text::InsertFontFamily,
};
use windows::UI::ViewManagement::{UIColorType, UISettings};

/// Font family for big page titles (Segoe UI Light).
pub const LIGHT_FAMILY: &str = "segoe-light";
/// Font family for small titles (Segoe UI Bold).
pub const STRONG_FAMILY: &str = "segoe-strong";

/// Segoe MDL2 Assets glyphs (same code points in Segoe Fluent Icons).
pub mod icon {
    pub const PLAY: &str = "\u{E768}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const EDIT: &str = "\u{E70F}";
    pub const DELETE: &str = "\u{E74D}";
    pub const KEY: &str = "\u{E192}";
    pub const DOWNLOAD: &str = "\u{E896}";
    pub const WARNING: &str = "\u{E7BA}";
    pub const ERROR: &str = "\u{EA39}";
    pub const SUCCESS: &str = "\u{E930}";
    pub const INFO: &str = "\u{E946}";
    pub const LINK: &str = "\u{E8A7}";
    pub const DESKTOP: &str = "\u{E7F4}";
}

/// Colors that egui's `Visuals` doesn't have, for one theme (light or dark).
#[derive(Clone, Copy)]
pub struct Colors {
    /// Background of a list item (a "row" in Windows 10 Settings).
    pub surface_fill: Color32,
    pub text_secondary: Color32,
    /// Accent-filled button background and its text color.
    pub accent_fill: Color32,
    pub on_accent: Color32,
    /// 2 px border drawn around a hovered button.
    pub hover_border: Color32,
    pub success: Color32,
    pub caution: Color32,
    pub critical: Color32,
    pub caution_bg: Color32,
    pub critical_bg: Color32,
}

/// Colors of both themes.
#[derive(Clone, Copy)]
pub struct Palette {
    light: Colors,
    dark: Colors,
}

impl Palette {
    /// Colors matching the theme currently shown by `ui`.
    pub fn of(&self, ui: &egui::Ui) -> &Colors {
        if ui.visuals().dark_mode {
            &self.dark
        } else {
            &self.light
        }
    }

    /// Same, when we only have the context (e.g. before opening a dialog).
    pub fn for_ctx(&self, ctx: &egui::Context) -> &Colors {
        if ctx.theme() == Theme::Dark {
            &self.dark
        } else {
            &self.light
        }
    }
}

/// Windows accent color (fallback: default Windows 10 blue #0078D7).
fn system_accent() -> Color32 {
    let read = || -> windows::core::Result<Color32> {
        let color = UISettings::new()?.GetColorValue(UIColorType::Accent)?;
        Ok(Color32::from_rgb(color.R, color.G, color.B))
    };
    read().unwrap_or(Color32::from_rgb(0x00, 0x78, 0xD7))
}

/// Applies the whole look to the egui context and returns the extra colors.
/// Call it once at startup.
pub fn install(ctx: &egui::Context) -> Palette {
    install_fonts(ctx);
    let accent = system_accent();

    // Values from the Windows 10 (UWP) theme resources.
    let light = Colors {
        surface_fill: Color32::from_rgb(0xF2, 0xF2, 0xF2), // ChromeLow
        text_secondary: Color32::from_rgb(0x66, 0x66, 0x66), // BaseMedium
        accent_fill: accent,
        on_accent: Color32::WHITE,
        hover_border: Color32::from_rgb(0x7A, 0x7A, 0x7A),
        success: Color32::from_rgb(0x10, 0x7C, 0x10),
        caution: Color32::from_rgb(0x9D, 0x5D, 0x00),
        critical: Color32::from_rgb(0xE8, 0x11, 0x23),
        caution_bg: Color32::from_rgb(0xFF, 0xF4, 0xCE),
        critical_bg: Color32::from_rgb(0xFD, 0xE7, 0xE9),
    };
    let dark = Colors {
        surface_fill: Color32::from_rgb(0x1F, 0x1F, 0x1F), // ChromeMedium
        text_secondary: Color32::from_rgb(0x99, 0x99, 0x99),
        accent_fill: accent,
        on_accent: Color32::WHITE,
        hover_border: Color32::from_rgb(0x99, 0x99, 0x99),
        success: Color32::from_rgb(0x6C, 0xCB, 0x5F),
        caution: Color32::from_rgb(0xFC, 0xE1, 0x00),
        critical: Color32::from_rgb(0xFF, 0x99, 0xA4),
        caution_bg: Color32::from_rgb(0x43, 0x35, 0x19),
        critical_bg: Color32::from_rgb(0x44, 0x27, 0x26),
    };

    ctx.set_visuals_of(Theme::Light, light_visuals(&light));
    ctx.set_visuals_of(Theme::Dark, dark_visuals(&dark));

    // Sizes and spacing of the Windows 10 controls (15 px body text).
    ctx.all_styles_mut(|style| {
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Body, FontId::proportional(15.0)),
            (TextStyle::Button, FontId::proportional(15.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
            (
                TextStyle::Heading,
                FontId::new(34.0, FontFamily::Name(LIGHT_FAMILY.into())),
            ),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 5.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.window_margin = Margin::same(24);
    });

    Palette { light, dark }
}

/// Common part of both themes: square corners, flat controls, accent focus.
fn metro_visuals(mut visuals: Visuals, colors: &Colors) -> Visuals {
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::ZERO;
        widget.expansion = 0.0; // controls don't grow on hover
    }
    // Hover = 2 px border, the Windows 10 signature.
    visuals.widgets.hovered.bg_stroke = Stroke::new(2.0, colors.hover_border);
    visuals.widgets.open.bg_stroke = Stroke::new(2.0, colors.hover_border);

    visuals.window_corner_radius = CornerRadius::ZERO;
    visuals.menu_corner_radius = CornerRadius::ZERO;
    visuals.hyperlink_color = colors.accent_fill;
    visuals.selection.bg_fill = colors.accent_fill.gamma_multiply(0.6);
    // Focused text boxes get an accent border.
    visuals.selection.stroke = Stroke::new(2.0, colors.accent_fill);
    visuals.warn_fg_color = colors.caution;
    visuals.error_fg_color = colors.critical;
    visuals
}

fn light_visuals(colors: &Colors) -> Visuals {
    let mut v = Visuals::light();
    let text = Color32::BLACK;
    let button = Color32::from_rgb(0xCC, 0xCC, 0xCC); // BaseLow
    let pressed = Color32::from_rgb(0x99, 0x99, 0x99);

    v.panel_fill = Color32::WHITE;
    v.window_fill = Color32::from_rgb(0xF2, 0xF2, 0xF2); // dialogs
    v.window_stroke = Stroke::new(1.0, colors.accent_fill);
    v.faint_bg_color = Color32::from_rgb(0xF2, 0xF2, 0xF2);
    v.extreme_bg_color = Color32::WHITE;
    v.text_edit_bg_color = Some(Color32::WHITE);

    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0xE6, 0xE6, 0xE6));
    w.noninteractive.fg_stroke = Stroke::new(1.0, text);
    for state in [&mut w.inactive, &mut w.hovered] {
        state.weak_bg_fill = button;
        state.bg_fill = button;
        state.fg_stroke = Stroke::new(1.0, text);
    }
    // No border at rest: Windows 10 buttons only show one on hover.
    w.inactive.bg_stroke = Stroke::NONE;
    w.active.weak_bg_fill = pressed;
    w.active.bg_fill = pressed;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.0, text);
    w.open = w.hovered;

    metro_visuals(v, colors)
}

fn dark_visuals(colors: &Colors) -> Visuals {
    let mut v = Visuals::dark();
    let text = Color32::WHITE;
    let button = Color32::from_rgb(0x33, 0x33, 0x33); // BaseLow
    let pressed = Color32::from_rgb(0x66, 0x66, 0x66);

    v.panel_fill = Color32::BLACK;
    v.window_fill = Color32::from_rgb(0x2B, 0x2B, 0x2B); // dialogs
    v.window_stroke = Stroke::new(1.0, colors.accent_fill);
    v.faint_bg_color = Color32::from_rgb(0x1F, 0x1F, 0x1F);
    v.extreme_bg_color = Color32::BLACK;
    v.text_edit_bg_color = Some(Color32::BLACK);

    let w = &mut v.widgets;
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x33, 0x33, 0x33));
    w.noninteractive.fg_stroke = Stroke::new(1.0, text);
    for state in [&mut w.inactive, &mut w.hovered] {
        state.weak_bg_fill = button;
        state.bg_fill = button;
        state.fg_stroke = Stroke::new(1.0, text);
    }
    w.inactive.bg_stroke = Stroke::NONE;
    w.active.weak_bg_fill = pressed;
    w.active.bg_fill = pressed;
    w.active.bg_stroke = Stroke::NONE;
    w.active.fg_stroke = Stroke::new(1.0, text);
    w.open = w.hovered;

    metro_visuals(v, colors)
}

/// Loads the Windows fonts from `C:\Windows\Fonts`. If a file is missing,
/// egui simply keeps its built-in font.
fn install_fonts(ctx: &egui::Context) {
    let fonts_dir = std::path::PathBuf::from(
        std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()),
    )
    .join("Fonts");
    let load = |file: &str| {
        std::fs::read(fonts_dir.join(file))
            .ok()
            .map(FontData::from_owned)
    };
    let insert = |name: &str, data: FontData, families: &[(FontFamily, FontPriority)]| {
        let families = families
            .iter()
            .map(|(family, priority)| InsertFontFamily {
                family: family.clone(),
                priority: *priority,
            })
            .collect();
        ctx.add_font(FontInsert::new(name, data, families));
    };
    let light = FontFamily::Name(LIGHT_FAMILY.into());
    let strong = FontFamily::Name(STRONG_FAMILY.into());

    // Main text: Segoe UI, before egui's default font.
    if let Some(data) = load("segoeui.ttf") {
        insert(
            "segoe-ui",
            data,
            &[(FontFamily::Proportional, FontPriority::Highest)],
        );
    }
    // Big titles: Segoe UI Light (falls back to Segoe UI).
    if let Some(data) = load("segoeuil.ttf").or_else(|| load("segoeui.ttf")) {
        insert(
            "segoe-ui-light",
            data,
            &[(light.clone(), FontPriority::Highest)],
        );
    }
    // Small titles: Segoe UI Bold (falls back to Segoe UI).
    if let Some(data) = load("segoeuib.ttf").or_else(|| load("segoeui.ttf")) {
        insert(
            "segoe-ui-bold",
            data,
            &[(strong.clone(), FontPriority::Highest)],
        );
    }
    // Icons: Segoe MDL2 Assets (Windows 10), or Segoe Fluent Icons if MDL2
    // is missing. Last fallback, so only the icon code points use it.
    if let Some(data) = load("segmdl2.ttf").or_else(|| load("SegoeIcons.ttf")) {
        insert(
            "segoe-icons",
            data,
            &[
                (FontFamily::Proportional, FontPriority::Lowest),
                (light, FontPriority::Lowest),
                (strong, FontPriority::Lowest),
            ],
        );
    }
}
