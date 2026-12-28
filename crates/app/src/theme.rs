mod public_input;
use crate::model::WalletSetup;
use eframe::egui::{
    self, Align, Color32, Event, FontFamily, FontId, Frame, Layout, Margin, PointerButton,
    RichText, Sense, Stroke, TextStyle, Ui,
};
pub(crate) use public_input::{
    PublicInput, TabControls, TabGroup, reset_search, search_editor, search_returning_tab,
};

/// Visual theme mode for the Keylet window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// Resolves whether dark mode should be active given the OS system theme.
    pub const fn resolve_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

/// Complete semantic color palette for a theme mode (Light or Dark).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub sidebar: Color32,
    pub canvas: Color32,
    pub surface: Color32,
    pub soft: Color32,
    pub selected: Color32,
    pub border: Color32,
    pub field_border: Color32,
    pub hover: Color32,
    pub active_overlay: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub sidebar_ink: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    pub accent_pressed: Color32,
    pub accent_ink: Color32,
    pub accent_text: Color32,
    pub accent_subtle_ink: Color32,
    pub focus: Color32,
    pub emerald: Color32,
    pub amber: Color32,
    pub danger: Color32,
    pub danger_ink: Color32,
    pub danger_hover: Color32,
    pub danger_pressed: Color32,
    pub danger_soft: Color32,
    pub secondary: Color32,
    pub secondary_hover: Color32,
    pub secondary_pressed: Color32,
    pub control_hover: Color32,
    pub selection_bg: Color32,
    pub toast_bg: Color32,
    pub toast_ink: Color32,
    pub toast_action: Color32,
    pub shadow: Color32,
}

// Pure macOS Sequoia / Apple Passwords palette: pure neutral grays in both Light and Dark
// modes, delicate hairlines, Apple systemBlue primary accent, and WCAG AA contrast throughout.
pub const LIGHT: Palette = Palette {
    sidebar: Color32::from_rgb(237, 237, 239),
    canvas: Color32::from_rgb(245, 245, 247),
    surface: Color32::from_rgb(255, 255, 255),
    soft: Color32::from_rgb(238, 238, 240),
    selected: Color32::from_rgb(228, 228, 232),
    border: Color32::from_rgb(230, 230, 234),
    field_border: Color32::from_rgb(134, 134, 140),
    hover: Color32::from_black_alpha(10),
    active_overlay: Color32::from_black_alpha(18),
    ink: Color32::from_rgb(29, 29, 31),
    muted: Color32::from_rgb(92, 92, 97),
    sidebar_ink: Color32::from_rgb(72, 72, 77),
    accent: Color32::from_rgb(0, 122, 255),
    accent_hover: Color32::from_rgb(0, 108, 230),
    accent_pressed: Color32::from_rgb(0, 95, 205),
    accent_ink: Color32::from_rgb(255, 255, 255),
    accent_text: Color32::from_rgb(0, 102, 214),
    accent_subtle_ink: Color32::from_rgb(224, 238, 255),
    focus: Color32::from_rgb(0, 122, 255),
    emerald: Color32::from_rgb(25, 119, 53),
    amber: Color32::from_rgb(142, 72, 0),
    danger: Color32::from_rgb(215, 0, 21),
    danger_ink: Color32::from_rgb(215, 0, 21),
    danger_hover: Color32::from_rgb(195, 0, 19),
    danger_pressed: Color32::from_rgb(170, 0, 16),
    danger_soft: Color32::from_rgb(255, 236, 236),
    secondary: Color32::from_rgb(229, 229, 234),
    secondary_hover: Color32::from_rgb(220, 220, 226),
    secondary_pressed: Color32::from_rgb(209, 209, 214),
    control_hover: Color32::from_rgb(242, 242, 245),
    selection_bg: Color32::from_rgb(179, 215, 255),
    toast_bg: Color32::from_rgb(44, 44, 46),
    toast_ink: Color32::from_rgb(255, 255, 255),
    toast_action: Color32::from_rgb(100, 210, 255),
    shadow: Color32::from_black_alpha(26),
};

pub const DARK: Palette = Palette {
    sidebar: Color32::from_rgb(38, 38, 38),
    canvas: Color32::from_rgb(30, 30, 30),
    surface: Color32::from_rgb(42, 42, 42),
    soft: Color32::from_rgb(52, 52, 54),
    selected: Color32::from_rgb(62, 62, 66),
    border: Color32::from_rgb(58, 58, 60),
    field_border: Color32::from_rgb(122, 122, 128),
    hover: Color32::from_rgba_premultiplied(14, 14, 14, 14),
    active_overlay: Color32::from_rgba_premultiplied(24, 24, 24, 24),
    ink: Color32::from_rgb(245, 245, 247),
    muted: Color32::from_rgb(178, 178, 184),
    sidebar_ink: Color32::from_rgb(198, 198, 204),
    accent: Color32::from_rgb(0, 113, 227),
    accent_hover: Color32::from_rgb(0, 102, 209),
    accent_pressed: Color32::from_rgb(0, 88, 184),
    accent_ink: Color32::from_rgb(255, 255, 255),
    accent_text: Color32::from_rgb(90, 174, 255),
    accent_subtle_ink: Color32::from_rgb(220, 236, 255),
    focus: Color32::from_rgb(90, 174, 255),
    emerald: Color32::from_rgb(48, 209, 88),
    amber: Color32::from_rgb(255, 179, 64),
    danger: Color32::from_rgb(217, 38, 38),
    danger_ink: Color32::from_rgb(255, 105, 97),
    danger_hover: Color32::from_rgb(200, 30, 30),
    danger_pressed: Color32::from_rgb(175, 24, 24),
    danger_soft: Color32::from_rgb(54, 26, 26),
    secondary: Color32::from_rgb(58, 58, 60),
    secondary_hover: Color32::from_rgb(70, 70, 74),
    secondary_pressed: Color32::from_rgb(82, 82, 86),
    control_hover: Color32::from_rgb(52, 52, 54),
    selection_bg: Color32::from_rgb(35, 84, 140),
    toast_bg: Color32::from_rgb(56, 56, 58),
    toast_ink: Color32::from_rgb(245, 245, 247),
    toast_action: Color32::from_rgb(100, 210, 255),
    shadow: Color32::from_black_alpha(88),
};

/// Returns the active color palette for the current `Ui`.
pub fn palette(ui: &Ui) -> Palette {
    palette_for(ui.visuals().dark_mode)
}

/// Returns the color palette for a dark-mode boolean.
pub const fn palette_for(dark: bool) -> Palette {
    if dark { DARK } else { LIGHT }
}

pub const PAGE_MARGIN: Margin = Margin::symmetric(24, 14);
/// Width kept clear for the window's traffic-light buttons.
pub const TRAFFIC_LIGHTS: f32 = 78.0;
pub const TOOLBAR_HEIGHT: f32 = 38.0;
pub const WALLET_ROW_HEIGHT: f32 = 44.0;
/// Line weight shared by the toolbar glyphs so they read as one set.
const TOOLBAR_STROKE: f32 = 1.5;
pub const ACCENT_INK: Color32 = LIGHT.accent_ink;
#[cfg(test)]
pub const DANGER: Color32 = LIGHT.danger;
#[cfg(test)]
pub const SECONDARY: Color32 = LIGHT.secondary;
pub const TRANSPARENT: Color32 = Color32::TRANSPARENT;
const CARD_RADIUS: u8 = 10;
const ROW_PADDING: egui::Vec2 = egui::vec2(14.0, 10.0);
const MEDIUM: &str = "medium";

/// A tile's vertical gradient, lighter at the top like the generated icons in
/// Passwords. A solid color has equal ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tile {
    top: Color32,
    bottom: Color32,
}

impl From<Color32> for Tile {
    fn from(color: Color32) -> Self {
        Self {
            top: color,
            bottom: color,
        }
    }
}

const fn tile(top: [u8; 3], bottom: [u8; 3]) -> Tile {
    Tile {
        top: Color32::from_rgb(top[0], top[1], top[2]),
        bottom: Color32::from_rgb(bottom[0], bottom[1], bottom[2]),
    }
}

/// Monogram tile colors, picked per wallet name like Passwords' generated icons:
/// Apple's system colors at the bottom, each lifted 18% toward white at the top.
const TILES: [Tile; 8] = [
    tile([46, 146, 255], [0, 122, 255]),   // blue
    tile([85, 190, 209], [48, 176, 199]),  // teal
    tile([89, 209, 119], [52, 199, 89]),   // green
    tile([255, 168, 46], [255, 149, 0]),   // orange
    tile([255, 94, 85], [255, 59, 48]),    // red
    tile([255, 83, 116], [255, 45, 85]),   // pink
    tile([179, 154, 123], [162, 132, 94]), // brown
    tile([87, 188, 234], [50, 173, 230]),  // cyan
];
const CREATE_TILE: Tile = tile([46, 146, 255], [0, 122, 255]); // systemBlue
/// Apple systemTeal gradient for device-local signing keys, echoing Passkeys in Passwords.
pub const SIGNER_TILE: Tile = tile([90, 200, 250], [48, 176, 199]);

/// Fills a rounded rect with a tile's vertical gradient. egui fills shapes with one
/// color, so the rect is tessellated and each vertex recolored by its height; the
/// anti-aliasing fringe keeps its coverage through the vertex alpha.
fn paint_tile(painter: &egui::Painter, rect: egui::Rect, radius: f32, tile: Tile) {
    if tile.top == tile.bottom {
        painter.rect_filled(rect, radius, tile.top);
        return;
    }
    let mut mesh = egui::Mesh::default();
    egui::epaint::Tessellator::new(
        painter.pixels_per_point(),
        egui::epaint::TessellationOptions::default(),
        [1, 1],
        Vec::new(),
    )
    .tessellate_rect(
        &egui::epaint::RectShape::filled(rect, radius, Color32::WHITE),
        &mut mesh,
    );
    for vertex in &mut mesh.vertices {
        let t = ((vertex.pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let coverage = f32::from(vertex.color.a()) / 255.0;
        vertex.color = tile
            .top
            .lerp_to_gamma(tile.bottom, t)
            .gamma_multiply(coverage);
    }
    painter.add(egui::Shape::mesh(mesh));
    // Whisper-soft inner specular rim like macOS Passwords app icons.
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
        egui::StrokeKind::Inside,
    );
}

pub fn configure(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/SFNS.ttf") {
        fonts.font_data.insert(
            "macOS system".into(),
            egui::FontData::from_owned(bytes).into(),
        );
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "macOS system".into());
    }
    let mut medium = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    // SFNS.ttf only exposes its regular instance to egui; Helvetica Neue Medium
    // stands in for SF semibold titles and falls back to the system font.
    if let Ok(bytes) = std::fs::read("/System/Library/Fonts/HelveticaNeue.ttc") {
        let mut data = egui::FontData::from_owned(bytes);
        data.index = 10;
        fonts.font_data.insert("macOS medium".into(), data.into());
        medium.insert(0, "macOS medium".into());
    }
    fonts
        .families
        .insert(FontFamily::Name(MEDIUM.into()), medium);
    ctx.set_fonts(fonts);
    apply_appearance(ctx, Appearance::Light, false);
}

/// Applies System, Light, or Dark visuals and typography to the egui context.
pub fn apply_appearance(ctx: &egui::Context, appearance: Appearance, system_dark: bool) {
    let dark = appearance.resolve_dark(system_dark);
    ctx.set_theme(match appearance {
        Appearance::System => egui::ThemePreference::System,
        Appearance::Light => egui::ThemePreference::Light,
        Appearance::Dark => egui::ThemePreference::Dark,
    });
    let p = palette_for(dark);
    let mut style = (*ctx.style()).clone();
    style.visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.override_text_color = Some(p.ink);
    style.visuals.weak_text_color = Some(p.muted);
    style.visuals.panel_fill = p.canvas;
    style.visuals.extreme_bg_color = p.surface;
    style.visuals.text_edit_bg_color = Some(p.surface);
    style.visuals.faint_bg_color = p.soft;
    style.visuals.code_bg_color = p.soft;
    style.visuals.window_fill = p.surface;
    style.visuals.window_stroke = Stroke::new(1.0_f32, p.border);
    style.visuals.window_shadow.color = p.shadow;
    style.visuals.popup_shadow.color = p.shadow;
    style.visuals.menu_corner_radius = 9.into();
    style.visuals.window_corner_radius = 12.into();
    style.visuals.hyperlink_color = p.accent_text;
    style.visuals.warn_fg_color = p.amber;
    style.visuals.error_fg_color = p.danger_ink;
    style.visuals.text_cursor.stroke.color = p.focus;
    style.visuals.selection.bg_fill = p.selection_bg;
    style.visuals.selection.stroke = Stroke::new(1.0_f32, p.ink);
    style.visuals.widgets.noninteractive.fg_stroke.color = p.ink;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.border);
    let widgets = &mut style.visuals.widgets;
    for (widget, fill, border) in [
        (&mut widgets.inactive, p.surface, p.field_border),
        (&mut widgets.hovered, p.control_hover, p.muted),
        (&mut widgets.active, p.selected, p.focus),
        (&mut widgets.open, p.selected, p.border),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, border);
        widget.fg_stroke.color = p.ink;
        widget.corner_radius = 6.into();
        widget.expansion = 0.0;
    }
    style.spacing.item_spacing = egui::vec2(8.0, 6.0);
    style.spacing.button_padding = egui::vec2(12.0, 5.0);
    style.spacing.menu_margin = Margin::same(6);
    style.spacing.interact_size.y = 26.0;
    style.spacing.icon_width = 16.0;
    style.text_styles.extend([
        (TextStyle::Heading, medium_font(20.0)),
        (TextStyle::Body, FontId::proportional(13.0)),
        (TextStyle::Button, FontId::proportional(13.0)),
        (TextStyle::Small, FontId::proportional(11.5)),
        (TextStyle::Monospace, FontId::monospace(12.0)),
    ]);
    ctx.set_style(style);
}

pub fn medium_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(MEDIUM.into()))
}

fn button(ui: &mut Ui, label: &str, tone: Tone) -> egui::Response {
    let p = palette(ui);
    let (fills, ink) = match tone {
        Tone::Primary => ([p.accent, p.accent_hover, p.accent_pressed], p.accent_ink),
        Tone::Secondary => ([p.secondary, p.secondary_hover, p.secondary_pressed], p.ink),
        Tone::Danger => ([p.danger, p.danger_hover, p.danger_pressed], p.accent_ink),
    };
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            for (visual, fill) in [
                (&mut widgets.inactive, fills[0]),
                (&mut widgets.hovered, fills[1]),
                (&mut widgets.active, fills[2]),
            ] {
                // macOS alert buttons: filled, borderless, softly rounded.
                visual.weak_bg_fill = fill;
                visual.bg_stroke = Stroke::NONE;
                visual.corner_radius = 8.into();
                visual.expansion = 0.0;
            }
            ui.spacing_mut().button_padding.x = 16.0;
            ui.add(
                egui::Button::new((
                    egui::Atom::grow(),
                    RichText::new(label).font(medium_font(13.0)).color(ink),
                    egui::Atom::grow(),
                ))
                .min_size(egui::vec2(80.0, 32.0)),
            )
        })
        .inner;
    focus_ring(ui, response.rect, response.has_focus());
    response
}

pub fn primary(ui: &mut Ui, label: &str) -> egui::Response {
    button(ui, label, Tone::Primary)
}

pub fn secondary_compact(ui: &mut Ui, label: &str) -> egui::Response {
    let p = palette(ui);
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            for (visual, fill) in [
                (&mut widgets.inactive, p.secondary),
                (&mut widgets.hovered, p.secondary_hover),
                (&mut widgets.active, p.secondary_pressed),
            ] {
                visual.weak_bg_fill = fill;
                visual.bg_stroke = Stroke::NONE;
                visual.corner_radius = 7.into();
                visual.expansion = 0.0;
            }
            ui.spacing_mut().button_padding = egui::vec2(10.0, 4.0);
            ui.add(
                egui::Button::new(RichText::new(label).font(medium_font(12.0)).color(p.ink))
                    .min_size(egui::vec2(0.0, 26.0)),
            )
        })
        .inner;
    focus_ring(ui, response.rect, response.has_focus());
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// macOS-style segmented control shared across curve, appearance, and setup selectors.
pub fn segmented<T: Copy + PartialEq>(
    ui: &mut Ui,
    items: &[(T, &str)],
    current: &mut T,
    min_width: f32,
) -> egui::Response {
    segmented_with_tabs(ui, items, current, min_width, None)
}

pub(crate) fn segmented_with_tabs<T: Copy + PartialEq>(
    ui: &mut Ui,
    items: &[(T, &str)],
    current: &mut T,
    min_width: f32,
    mut tabs: Option<&mut TabControls<'_>>,
) -> egui::Response {
    let p = palette(ui);
    let previous = *current;
    let mut switched = false;
    let thumb_fill = if ui.visuals().dark_mode {
        Color32::from_rgb(82, 82, 86)
    } else {
        p.surface
    };
    let mut response = Frame::new()
        .fill(p.selected)
        .corner_radius(7)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Keep the row compact and preserve visual order in trailing toolbars.
            ui.horizontal(|ui| {
                let rtl = ui.layout().prefer_right_to_left();
                let item_at = |i| items[if rtl { items.len() - 1 - i } else { i }];
                if let Some(tabs) = tabs.as_deref_mut() {
                    tabs.choices(items.len(), |i| {
                        let next = item_at(i).0;
                        let change = next != *current;
                        switched |= change;
                        *current = next;
                        change
                    });
                }
                for i in 0..items.len() {
                    let (value, label) = item_at(i);
                    let selected = *current == value;
                    let item = ui.add(
                        egui::Button::new(if selected {
                            RichText::new(label).font(medium_font(12.5)).color(p.ink)
                        } else {
                            RichText::new(label).size(12.5).color(p.muted)
                        })
                        .selected(selected)
                        .min_size(egui::vec2(min_width, 22.0))
                        .fill(if selected { thumb_fill } else { TRANSPARENT })
                        .stroke(if selected && !ui.visuals().dark_mode {
                            Stroke::new(0.75_f32, p.border)
                        } else {
                            Stroke::NONE
                        })
                        .corner_radius(5),
                    );
                    if selected && !ui.visuals().dark_mode {
                        // Subtle bottom bevel under the active segment thumb like macOS Sequoia.
                        ui.painter().hline(
                            (item.rect.left() + 4.0)..=(item.rect.right() - 4.0),
                            item.rect.bottom() + 0.5,
                            Stroke::new(1.0_f32, Color32::from_black_alpha(16)),
                        );
                    }
                    item.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::RadioButton,
                            ui.is_enabled(),
                            selected,
                            label,
                        )
                    });
                    focus_ring(ui, item.rect, item.has_focus());
                    if tabs
                        .as_deref_mut()
                        .map_or_else(|| item.clicked(), |tabs| tabs.choice_clicked(&item))
                    {
                        *current = value;
                    }
                }
            });
        })
        .response;
    if switched || *current != previous {
        response.mark_changed();
    }
    response
}

/// Quiet horizontal step indicator for multi-step setup wizards.
pub fn stepper(ui: &mut Ui, steps: &[&str], current: usize) {
    let p = palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (index, title) in steps.iter().enumerate() {
            let done = index < current;
            let active = index == current;
            let (fill, ink) = if done || active {
                (p.accent, p.accent_ink)
            } else {
                (p.selected, p.muted)
            };
            let (rect, _) = ui.allocate_exact_size(egui::vec2(17.0, 17.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 8.5, fill);
            let badge_text = if done {
                "✓".to_owned()
            } else {
                (index + 1).to_string()
            };
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                badge_text,
                medium_font(10.0),
                ink,
            );
            let label = if active {
                RichText::new(*title).font(medium_font(12.0)).color(p.ink)
            } else {
                RichText::new(*title).size(12.0).color(p.muted)
            };
            ui.add(egui::Label::new(label).selectable(false));
            if index + 1 < steps.len() {
                let (sep, _) = ui.allocate_exact_size(egui::vec2(14.0, 17.0), Sense::hover());
                ui.painter().hline(
                    sep.x_range(),
                    sep.center().y,
                    Stroke::new(1.0_f32, if done { p.accent } else { p.border }),
                );
            }
        }
    });
    ui.add_space(6.0);
}

/// Whisper-thin 2.5pt progress hairline used inside the revealed seed phrase card.
/// Reserves identical vertical height when `remaining_secs` is `None` so buttons stay in place.
pub fn progress_hairline(ui: &mut Ui, remaining_secs: Option<u64>, total_secs: u64) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 2.5), Sense::hover());
    let Some(remaining_secs) = remaining_secs else {
        return;
    };
    let p = palette(ui);
    let ratio = if total_secs == 0 {
        0.0
    } else {
        (remaining_secs.min(total_secs) as f32) / (total_secs as f32)
    };
    ui.painter().rect_filled(rect, 1.25, p.soft);
    let fill = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * ratio, rect.height()));
    ui.painter().rect_filled(fill, 1.25, p.accent);
}

/// macOS floating capsule toast shown at the bottom center (with optional trailing action).
pub fn floating_toast(ui: &mut Ui, text: &str, action_label: Option<&str>) -> bool {
    let p = palette(ui);
    let mut clicked = false;
    ui.horizontal(|ui| {
        let action_extra = action_label.map_or(0.0, |a| a.len() as f32 * 7.5 + 18.0);
        let content_width =
            (text.len() as f32 * 6.8 + action_extra + 30.0).min(ui.available_width() - 16.0);
        let pad = ((ui.available_width() - content_width) / 2.0).max(0.0);
        ui.add_space(pad);
        Frame::new()
            .fill(p.toast_bg)
            .stroke(if ui.visuals().dark_mode {
                Stroke::new(1.0_f32, p.border)
            } else {
                Stroke::NONE
            })
            .shadow(egui::Shadow {
                offset: [0, 3],
                blur: 10,
                spread: 0,
                color: Color32::from_black_alpha(38),
            })
            .corner_radius(15)
            .inner_margin(Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(
                    egui::Label::new(RichText::new(text).size(12.0).color(p.toast_ink))
                        .selectable(false),
                );
                if let Some(action_label) = action_label {
                    ui.add(
                        egui::Label::new(
                            RichText::new("·")
                                .size(12.0)
                                .color(p.toast_ink.gamma_multiply(0.55)),
                        )
                        .selectable(false),
                    );
                    let action = ui.add(
                        egui::Button::new(
                            RichText::new(action_label)
                                .font(medium_font(12.0))
                                .color(p.toast_action),
                        )
                        .frame(false)
                        .min_size(egui::vec2(0.0, 0.0)),
                    );
                    if action
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        clicked = true;
                    }
                }
            });
    });
    clicked
}

/// Section header with a custom right-aligned control (such as a segmented switcher).
pub fn section_with_trailing<R>(ui: &mut Ui, text: &str, trailing: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    ui.add_space(16.0);
    let inner = ui
        .horizontal(|ui| {
            ui.add_space(ROW_PADDING.x);
            ui.add(
                egui::Label::new(RichText::new(text).font(medium_font(13.0)).color(p.ink))
                    .selectable(false),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| trailing(ui))
                .inner
        })
        .inner;
    ui.add_space(6.0);
    inner
}

/// macOS System Settings disclosure row with an optional right-side value and `›` chevron.
pub fn disclosure_row(
    ui: &mut Ui,
    label: &str,
    value: Option<&str>,
    accent_label: bool,
) -> egui::Response {
    let p = palette(ui);
    let width = ui.available_width();
    let height = 18.0 + 2.0 * ROW_PADDING.y;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click());
    let painter = ui.painter();
    if response.is_pointer_button_down_on() {
        painter.rect_filled(rect.shrink(3.0), 7, p.active_overlay);
    } else if response.hovered() {
        painter.rect_filled(rect.shrink(3.0), 7, p.hover);
    }
    let label_color = if accent_label { p.accent_text } else { p.ink };
    painter.text(
        egui::pos2(rect.left() + ROW_PADDING.x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        label_color,
    );
    let chevron_x = rect.right() - ROW_PADDING.x - 4.0;
    let stroke = Stroke::new(1.5_f32, p.muted.gamma_multiply(0.75));
    let mid = egui::pos2(chevron_x, rect.center().y);
    painter.line_segment(
        [mid + egui::vec2(-3.5, -4.0), mid + egui::vec2(1.0, 0.0)],
        stroke,
    );
    painter.line_segment(
        [mid + egui::vec2(-3.5, 4.0), mid + egui::vec2(1.0, 0.0)],
        stroke,
    );
    if let Some(value) = value {
        painter.text(
            egui::pos2(chevron_x - 10.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            value,
            FontId::proportional(13.0),
            p.muted,
        );
    }
    focus_ring(ui, rect.shrink(1.0), response.has_focus());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The icon tile for creating or importing, shared by the choice cards and alerts.
pub(crate) fn choice_tile(choice: WalletSetup) -> Tile {
    match choice {
        WalletSetup::Create => CREATE_TILE,
        WalletSetup::Import => TILES[7],
    }
}

fn choice_card(
    ui: &mut Ui,
    size: egui::Vec2,
    title: &str,
    paint: impl FnOnce(&egui::Painter, egui::Rect, &Palette),
) -> egui::Response {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let painter = ui.painter();
    painter.rect(
        rect,
        CARD_RADIUS,
        if response.is_pointer_button_down_on() {
            p.soft
        } else {
            p.surface
        },
        Stroke::new(
            1.0_f32,
            if response.hovered() {
                p.field_border
            } else {
                p.border
            },
        ),
        egui::StrokeKind::Inside,
    );
    paint(painter, rect, &p);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    focus_ring(ui, rect, response.has_focus());
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(crate) fn wallet_choice(ui: &mut Ui, width: f32, choice: WalletSetup) -> egui::Response {
    let swatch = choice_tile(choice);
    let (title, detail) = match choice {
        WalletSetup::Create => ("Create wallet", "New seed phrase"),
        WalletSetup::Import => ("Import wallet", "Existing seed phrase"),
    };
    choice_card(ui, egui::vec2(width, 112.0), title, |painter, rect, p| {
        let icon = egui::Rect::from_center_size(
            egui::pos2(rect.center().x, rect.top() + 34.0),
            egui::vec2(36.0, 36.0),
        );
        paint_tile(painter, icon, 9.0, swatch);
        let center = icon.center();
        let point = |x, y| center + egui::vec2(x, y);
        let stroke = Stroke::new(2.0_f32, p.accent_ink);
        if matches!(choice, WalletSetup::Create) {
            painter.line_segment([point(-7.0, 0.0), point(7.0, 0.0)], stroke);
            painter.line_segment([point(0.0, -7.0), point(0.0, 7.0)], stroke);
        } else {
            painter.line_segment([point(0.0, -8.0), point(0.0, 3.0)], stroke);
            painter.line(
                vec![point(-5.0, -2.0), point(0.0, 3.0), point(5.0, -2.0)],
                stroke,
            );
            painter.line(
                vec![
                    point(-8.0, 3.0),
                    point(-8.0, 8.0),
                    point(8.0, 8.0),
                    point(8.0, 3.0),
                ],
                stroke,
            );
        }
        painter.text(
            egui::pos2(rect.center().x, rect.top() + 68.0),
            egui::Align2::CENTER_CENTER,
            title,
            medium_font(13.0),
            p.ink,
        );
        painter.text(
            egui::pos2(rect.center().x, rect.top() + 86.0),
            egui::Align2::CENTER_CENTER,
            detail,
            FontId::proportional(11.5),
            p.muted,
        );
    })
}

/// Full-width card for creating a device-local signing key on the Add screen.
pub fn signer_choice(ui: &mut Ui, width: f32) -> egui::Response {
    choice_card(
        ui,
        egui::vec2(width, 64.0),
        "New Signer",
        |painter, rect, p| {
            let icon = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 14.0, rect.center().y - 18.0),
                egui::vec2(36.0, 36.0),
            );
            paint_signer_tile(painter, icon);
            let text_left = icon.right() + 12.0;
            painter.text(
                egui::pos2(text_left, rect.center().y - 8.0),
                egui::Align2::LEFT_CENTER,
                "New Signer",
                medium_font(13.0),
                p.ink,
            );
            painter.text(
                egui::pos2(text_left, rect.center().y + 9.0),
                egui::Align2::LEFT_CENTER,
                "Device-bound signing key · signatures only",
                FontId::proportional(11.5),
                p.muted,
            );
        },
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Primary,
    Secondary,
    Danger,
}

/// A button in a form or alert action row.
#[derive(Clone, Copy)]
pub struct Action<'a> {
    label: &'a str,
    tone: Tone,
    enabled: bool,
}

impl<'a> Action<'a> {
    pub fn primary(label: &'a str) -> Self {
        Self {
            label,
            tone: Tone::Primary,
            enabled: true,
        }
    }

    pub fn secondary(label: &'a str) -> Self {
        Self {
            tone: Tone::Secondary,
            ..Self::primary(label)
        }
    }

    pub fn danger(label: &'a str) -> Self {
        Self {
            tone: Tone::Danger,
            ..Self::primary(label)
        }
    }

    pub fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }
}

// Only the last click survives in egui's pointer snapshot. For an
// earlier button press, require a matching release on the same layer
// and reject drags even if they end back inside the button.
fn primary_click(ui: &Ui, rect: egui::Rect, previous: Option<egui::Pos2>) -> Option<usize> {
    if (previous.is_none() && !ui.input(|i| i.pointer.primary_pressed()))
        || !ui.memory(|m| m.is_above_modal_layer(ui.layer_id()))
    {
        return None;
    }
    let max_dist = ui.ctx().options(|o| o.input_options.max_click_dist);
    let (index, origin, pos) = ui.input(|input| {
        // A carried press was already hit-tested on this action when painted.
        let mut down = previous;
        for (index, event) in input.events.iter().enumerate() {
            match event {
                Event::PointerButton {
                    button: PointerButton::Primary,
                    pos,
                    pressed,
                    ..
                } => {
                    if *pressed {
                        down = rect.contains(*pos).then_some(*pos);
                    } else if let Some(origin) = down.take()
                        && rect.contains(*pos)
                        && pos.distance(origin) <= max_dist
                    {
                        return Some((index, origin, *pos));
                    }
                }
                Event::PointerMoved(pos) if down.is_some_and(|p| pos.distance(p) > max_dist) => {
                    down = None;
                }
                Event::PointerGone => down = None,
                _ => {}
            }
        }
        None
    })?;
    [origin, pos]
        .iter()
        .all(|&p| ui.ctx().layer_id_at(p) == Some(ui.layer_id()))
        .then_some(index)
}

pub struct ButtonClicks {
    default_button: egui::Response,
    pub default: bool,
    pub secondary: bool,
    pub leading: bool,
}

/// Draw the optional leading action first, then the default and secondary buttons
/// from right to left.
pub fn button_bar(
    ui: &mut Ui,
    leading: Option<Action<'_>>,
    secondary: Option<&str>,
    default: Action<'_>,
) -> ButtonClicks {
    let (leading, default_button, secondary) = button_responses(ui, leading, secondary, default);
    ButtonClicks {
        default: default_button.clicked(),
        default_button,
        secondary: secondary.is_some_and(|button| button.clicked()),
        leading,
    }
}

fn button_responses(
    ui: &mut Ui,
    leading: Option<Action<'_>>,
    secondary: Option<&str>,
    default: Action<'_>,
) -> (bool, egui::Response, Option<egui::Response>) {
    let draw = |ui: &mut Ui, action: Action<'_>| {
        ui.add_enabled_ui(action.enabled, |ui| button(ui, action.label, action.tone))
            .inner
    };
    ui.horizontal(|ui| {
        let leading = leading.is_some_and(|action| draw(ui, action).clicked());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let response = draw(ui, default);
            let secondary = secondary.map(|label| draw(ui, Action::secondary(label)));
            (leading, response, secondary)
        })
        .inner
    })
    .inner
}

pub fn backup_buttons(ui: &mut Ui, leading: Option<Action<'_>>, primary: &str) -> ButtonClicks {
    button_bar(ui, leading, Some("Cancel"), Action::primary(primary))
}

pub fn hint(ui: &mut Ui, text: &str) {
    let p = palette(ui);
    ui.label(RichText::new(text).size(11.5).color(p.muted));
}

pub fn label(ui: &mut Ui, text: &str) -> egui::Response {
    ui.label(RichText::new(text).font(medium_font(12.0)))
}

/// Caption above a grouped card, aligned with the card's row text.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.add_space(ROW_PADDING.x);
        ui.add(egui::Label::new(RichText::new(text).font(medium_font(13.0))).selectable(false));
    });
    ui.add_space(4.0);
}

pub fn footnote(ui: &mut Ui, text: &str) -> egui::Response {
    let p = palette(ui);
    footnote_tinted(ui, text, p.muted)
}

pub fn footnote_tinted(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    ui.add_space(5.0);
    ui.horizontal(|ui| {
        ui.add_space(ROW_PADDING.x);
        ui.add(egui::Label::new(RichText::new(text).size(11.5).color(color)).wrap());
    })
    .response
}

/// A footnote with a trailing text action, such as "Hide". Returns its click.
pub fn footnote_action(ui: &mut Ui, text: &str, action: &str) -> egui::Response {
    let p = palette(ui);
    ui.add_space(5.0);
    ui.horizontal(|ui| {
        ui.add_space(ROW_PADDING.x);
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            ui.add_space(ROW_PADDING.x);
            let link = ui.add(
                egui::Button::new(RichText::new(action).size(12.0).color(p.accent_text))
                    .frame(false)
                    .min_size(egui::vec2(0.0, 0.0)),
            );
            focus_ring(ui, link.rect, link.has_focus());
            ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                ui.add(egui::Label::new(RichText::new(text).size(11.5).color(p.muted)).wrap());
            });
            link.on_hover_cursor(egui::CursorIcon::PointingHand)
        })
        .inner
    })
    .inner
}

pub fn page_header(ui: &mut Ui, title: &str, wallet: Option<&str>) -> egui::Response {
    let p = palette(ui);
    let response = ui
        .horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(title).heading()).wrap());
            if let Some(wallet) = wallet {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    Frame::new()
                        .fill(p.selected)
                        .corner_radius(6)
                        .inner_margin(Margin::symmetric(8, 3))
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(wallet).size(12.0)).truncate());
                        });
                });
            }
        })
        .response;
    ui.add_space(4.0);
    response
}

/// A wallet and a signer can share a name, but have distinct icons and selections.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub enum ListItem<'a> {
    Wallet(&'a str),
    Signer(&'a str),
}

impl<'a> ListItem<'a> {
    pub(crate) fn name(self) -> &'a str {
        match self {
            Self::Wallet(name) | Self::Signer(name) => name,
        }
    }

    fn paint_icon(self, ui: &Ui, rect: egui::Rect) {
        match self {
            Self::Wallet(name) => paint_monogram(ui, rect, name),
            Self::Signer(_) => paint_signer_tile(ui.painter(), rect),
        }
    }
}

/// The same icon as the sidebar row, enlarged next to the title and subtitle.
pub fn detail_header(ui: &mut Ui, item: ListItem<'_>, subtitle: &str) -> egui::Response {
    let p = palette(ui);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(54.0), Sense::hover());
        item.paint_icon(ui, rect);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.add_space(5.0);
            ui.add(egui::Label::new(RichText::new(item.name()).font(medium_font(22.0))).truncate());
            ui.label(RichText::new(subtitle).size(12.5).color(p.muted));
        });
    })
    .response
}

pub fn input_frame_ui(ui: &Ui) -> Frame {
    input_frame_for(ui.visuals().dark_mode)
}

fn input_frame_for(dark: bool) -> Frame {
    let p = palette_for(dark);
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.field_border))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(9, 6))
}

pub(crate) const INCOMPLETE_INPUT: &str = "Input too long. Clear or replace this entire field.";

pub(crate) fn with_ime_commits(
    ui: &mut Ui,
    edit: impl FnOnce(&mut Ui) -> egui::Response,
) -> egui::Response {
    route_ime(ui, |_, ime| matches!(ime, egui::ImeEvent::Commit(_)), edit)
}

fn route_ime(
    ui: &mut Ui,
    mut accept: impl FnMut(usize, &egui::ImeEvent) -> bool,
    edit: impl FnOnce(&mut Ui) -> egui::Response,
) -> egui::Response {
    use egui::{Event, ImeEvent};

    // egui can collapse a composition selection on focus changes and discard
    // the commit. Feed only committed text through the normal editing path,
    // moving strings back afterwards so other widgets see the original events.
    let mut ime = Vec::new();
    ui.input_mut(|input| {
        for (index, event) in input.events.iter_mut().enumerate() {
            let Event::Ime(update) = event else { continue };
            let accepted = accept(index, update);
            let text = match (accepted, update) {
                (true, ImeEvent::Commit(text)) => std::mem::take(text),
                (true, ImeEvent::Preedit(_)) => continue,
                _ => String::new(),
            };
            ime.push((index, accepted, std::mem::replace(event, Event::Text(text))));
        }
    });
    let response = edit(ui);
    if !ime.is_empty() {
        ui.input_mut(|input| {
            for (index, accepted, mut original) in ime {
                let slot = &mut input.events[index];
                if accepted
                    && let (Event::Ime(ImeEvent::Commit(commit)), Event::Text(text)) =
                        (&mut original, &mut *slot)
                {
                    *commit = std::mem::take(text);
                }
                *slot = original;
            }
        });
    }
    response
}

pub fn public_field(ui: &mut Ui, title: &str, text: &mut PublicInput) -> egui::Id {
    labeled_field(ui, title, text, public_input::FieldEvents::default()).id
}

fn labeled_field(
    ui: &mut Ui,
    title: &str,
    text: &mut PublicInput,
    tabs: public_input::FieldEvents<'_>,
) -> egui::Response {
    let label = label(ui, title);
    let field = field_with_tabs(ui, text, f32::INFINITY, tabs).labelled_by(label.id);
    ui.add_space(4.);
    field
}

/// A 64pt rounded tile with a glyph and an optional corner badge, like the app icon
/// with an overlay that macOS alerts show.
pub fn alert_icon(ui: &mut Ui, tile: impl Into<Tile>, glyph: &str, badge: Option<Color32>) {
    let p = palette(ui);
    let size = 64.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let painter = ui.painter();
    paint_tile(painter, rect, size * 0.225, tile.into());
    painter.text(
        rect.center() + egui::vec2(0.0, 1.0),
        egui::Align2::CENTER_CENTER,
        glyph,
        medium_font(30.0),
        p.accent_ink,
    );
    if let Some(badge) = badge {
        paint_alert_badge(painter, rect, badge, p.canvas, p.accent_ink);
    }
}

/// Alert icon for a local signer with an Apple systemTeal key tile.
pub fn signer_alert_icon(ui: &mut Ui, badge: Option<Color32>) {
    let p = palette(ui);
    let size = 64.0;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    let painter = ui.painter();
    paint_signer_tile(painter, rect);
    if let Some(badge) = badge {
        paint_alert_badge(painter, rect, badge, p.canvas, p.accent_ink);
    }
}

fn paint_alert_badge(
    painter: &egui::Painter,
    rect: egui::Rect,
    badge: Color32,
    ring: Color32,
    ink: Color32,
) {
    let center = rect.right_bottom() - egui::vec2(6.0, 6.0);
    painter.circle(center, 12.0, badge, Stroke::new(2.5_f32, ring));
    painter.line_segment(
        [center - egui::vec2(5.0, 0.0), center + egui::vec2(5.0, 0.0)],
        Stroke::new(2.5_f32, ink),
    );
}

/// Icon for a wallet: its monogram tile and letter.
pub fn wallet_alert_icon(ui: &mut Ui, name: &str, badge: Option<Color32>) {
    alert_icon(ui, tile_color(name), &initial(name), badge);
}

/// macOS alert layout: the icon on the left; a bold title, body text and the
/// alert's own controls on the right.
pub fn alert<R>(
    ui: &mut Ui,
    icon: impl FnOnce(&mut Ui),
    title: &str,
    body: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        icon(ui);
        ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.add(egui::Label::new(RichText::new(title).font(medium_font(15.0))).wrap());
            ui.add(egui::Label::new(RichText::new(body).size(13.0)).wrap());
            ui.add_space(4.0);
            add(ui)
        })
        .inner
    })
    .inner
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirmation {
    Cancel,
    Confirm,
}

#[derive(Default)]
pub struct ConfirmationButtons {
    last_layout: Option<(u64, egui::Rect, egui::Rect)>,
    press: Option<(Confirmation, egui::Pos2)>,
}

impl ConfirmationButtons {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        cancel_label: &str,
        confirm_label: &str,
        enabled: bool,
    ) -> Option<Confirmation> {
        ui.add_space(8.0);
        let (_, confirm, cancel) = button_responses(
            ui,
            None,
            Some(cancel_label),
            Action::danger(confirm_label).enabled(enabled),
        );
        let cancel = cancel?;
        // A reused dialog can still receive a click aimed at its previous
        // contents. Paint it before accepting input, including on extra passes.
        let frame = ui.ctx().cumulative_frame_nr();
        let active = |button: &egui::Response| {
            if button.enabled() {
                button.interact_rect
            } else {
                egui::Rect::NOTHING
            }
        };
        let (last_frame, last_cancel, last_confirm) =
            self.last_layout
                .replace((frame, active(&cancel), active(&confirm)))?;
        if last_frame == frame {
            return None;
        }
        // Only the last pass was painted. A resize cannot transfer a held
        // press to another action or turn a disabled button into a target.
        let previous = self
            .press
            .take()
            .filter(|&(action, pos)| action == Confirmation::Cancel || last_confirm.contains(pos));
        // egui shares the press origin and drag threshold across buttons. Only
        // a new primary press can start (or restart) a click after interruption.
        self.press = ui
            .input(|input| {
                let pointer = &input.pointer;
                let last = input.events.iter().rev().find(|event| {
                    matches!(event, Event::PointerButton { .. } | Event::PointerGone)
                });
                let origin = match last {
                    Some(Event::PointerButton {
                        button: PointerButton::Primary,
                        pressed: true,
                        pos,
                        ..
                    }) => {
                        if last_cancel.contains(*pos) {
                            Some((Confirmation::Cancel, *pos))
                        } else {
                            last_confirm
                                .contains(*pos)
                                .then_some((Confirmation::Confirm, *pos))
                        }
                    }
                    None => previous,
                    _ => None,
                };
                origin.filter(|_| {
                    pointer.primary_down()
                        && pointer.has_pointer()
                        && pointer.could_any_button_be_click()
                })
            })
            .filter(|&(_, pos)| {
                ui.memory(|m| {
                    m.is_above_modal_layer(ui.layer_id())
                        && m.layer_id_at(pos) == Some(ui.layer_id())
                })
            });

        // Honor Cancel where it was visible even if layout moved in this
        // pass. Confirmation also needs egui activation and the current hit.
        let pointer_click = |action, rect| {
            let origin = previous.and_then(|(held, pos)| (held == action).then_some(pos));
            primary_click(ui, rect, origin).is_some()
        };
        let confirm_rect = confirm.interact_rect.intersect(last_confirm);
        if cancel.enabled()
            && ((cancel.clicked() && !cancel.clicked_by(PointerButton::Primary))
                || pointer_click(Confirmation::Cancel, last_cancel))
        {
            Some(Confirmation::Cancel)
        } else if enabled
            && confirm.clicked()
            && (!confirm.clicked_by(PointerButton::Primary)
                || (confirm.contains_pointer()
                    && pointer_click(Confirmation::Confirm, confirm_rect)))
        {
            Some(Confirmation::Confirm)
        } else {
            None
        }
    }
}

/// A bordered single-line field for use inside a `form_row`, at most `width` wide.
pub fn text_field(ui: &mut Ui, value: &mut PublicInput, width: f32) -> egui::Response {
    field_with_tabs(ui, value, width, public_input::FieldEvents::default())
}

fn field_with_tabs(
    ui: &mut Ui,
    value: &mut PublicInput,
    width: f32,
    tabs: public_input::FieldEvents<'_>,
) -> egui::Response {
    let frame = input_frame_ui(ui);
    let chrome = frame.total_margin().sum().x;
    let width = width.min(ui.available_width() - chrome).max(40.0);
    let field = frame.show(ui, |ui| {
        ui.set_width(width);
        value.show(ui, tabs)
    });
    if value.complete().is_err() {
        let p = palette(ui);
        let rect = field.response.rect;
        let painter = ui.painter();
        painter.rect_stroke(
            rect,
            6,
            Stroke::new(2.0_f32, p.danger_ink),
            egui::StrokeKind::Outside,
        );
        let center = rect.right_top() + egui::vec2(-2.0, 3.0);
        painter.circle_filled(center, 6.5, p.danger_ink);
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            "!",
            medium_font(11.0),
            p.surface,
        );
        ui.interact(
            egui::Rect::from_center_size(center, egui::Vec2::splat(14.0)),
            field.inner.id.with("overflow"),
            Sense::hover(),
        )
        .on_hover_text(INCOMPLETE_INPUT);
    } else {
        focus_ring(ui, field.response.rect, field.inner.has_focus());
    }
    field.inner
}

/// Rounded card holding rows, like a grouped form section.
pub fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let p = palette(ui);
    let shadow_alpha = if ui.visuals().dark_mode { 28 } else { 10 };
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0_f32, p.border))
        .shadow(egui::Shadow {
            offset: [0, 1],
            blur: 3,
            spread: 0,
            color: Color32::from_black_alpha(shadow_alpha),
        })
        .corner_radius(CARD_RADIUS)
        .inner_margin(Margin::same(1))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui)
        })
}

pub fn group_separator(ui: &mut Ui) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        (rect.left() + ROW_PADDING.x)..=rect.right(),
        rect.center().y,
        Stroke::new(0.75_f32, p.border),
    );
}

#[derive(Clone, Copy)]
pub enum RowValue<'a> {
    Mono(&'a str),
    Text(&'a str),
    Muted(&'a str),
    Warning(&'a str),
}

/// One row of a grouped card: a caption on the left, a wrapping value, and an optional
/// trailing action that brightens while the row is hovered.
pub fn field_row(
    ui: &mut Ui,
    label: &str,
    value: RowValue<'_>,
    trailing: Option<&str>,
) -> egui::Response {
    draw_field_row(ui, label, value, trailing, trailing.is_some())
}

/// A status uses the trailing column without making the row clickable.
pub fn status_row(ui: &mut Ui, label: &str, value: RowValue<'_>, status: &str) {
    draw_field_row(ui, label, value, Some(status), false);
}

fn draw_field_row(
    ui: &mut Ui,
    label: &str,
    value: RowValue<'_>,
    trailing: Option<&str>,
    interactive: bool,
) -> egui::Response {
    let p = palette(ui);
    let width = ui.available_width();
    let label_width = (width * 0.26).clamp(72.0, 108.0);
    let trailing_is_copied = trailing == Some("Copied");
    let trailing = trailing.map(|text| {
        ui.painter().layout_no_wrap(
            text.to_owned(),
            FontId::proportional(12.0),
            Color32::PLACEHOLDER,
        )
    });
    let trailing_width = trailing.as_ref().map_or(0.0, |g| g.size().x + 12.0);
    let value_width = (width - 2.0 * ROW_PADDING.x - label_width - trailing_width).max(40.0);
    let (text, font, color) = match value {
        RowValue::Mono(text) => (text, FontId::monospace(12.0), p.ink),
        RowValue::Text(text) => (text, FontId::proportional(13.0), p.ink),
        RowValue::Muted(text) => (text, FontId::proportional(13.0), p.muted),
        RowValue::Warning(text) => (text, FontId::proportional(13.0), p.amber),
    };
    let value = ui
        .painter()
        .layout(text.to_owned(), font, color, value_width);
    let caption =
        ui.painter()
            .layout_no_wrap(label.to_owned(), FontId::proportional(13.0), p.muted);
    // Center the caption on the value's first line so mixed fonts share a midline.
    let first_line = value
        .rows
        .first()
        .map_or(caption.size().y, |row| row.height());
    let line = first_line.max(caption.size().y).max(18.0);
    let value_offset = (line - first_line) / 2.0;
    let height = (value_offset + value.size().y).max(line) + 2.0 * ROW_PADDING.y;
    let sense = if interactive {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), sense);
    let painter = ui.painter();
    if interactive && response.is_pointer_button_down_on() {
        painter.rect_filled(rect.shrink(3.0), 7, p.active_overlay);
    } else if interactive && response.hovered() {
        painter.rect_filled(rect.shrink(3.0), 7, p.hover);
    }
    let top = rect.top() + ROW_PADDING.y;
    let caption_y = top + (line - caption.size().y) / 2.0;
    painter.galley(
        egui::pos2(rect.left() + ROW_PADDING.x, caption_y),
        caption,
        p.muted,
    );
    painter.galley(
        egui::pos2(
            rect.left() + ROW_PADDING.x + label_width,
            top + value_offset,
        ),
        value,
        color,
    );
    if let Some(trailing) = trailing {
        let pos = egui::pos2(
            rect.right() - ROW_PADDING.x - trailing.size().x,
            top + (line - trailing.size().y) / 2.0,
        );
        let tint = if trailing_is_copied {
            p.emerald
        } else if interactive && (response.hovered() || response.has_focus()) {
            p.accent_text
        } else {
            p.muted
        };
        painter.galley(pos, trailing, tint);
    }
    if !interactive {
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, label));
        return response;
    }
    focus_ring(ui, rect.shrink(1.0), response.has_focus());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A cached address stays abbreviated until that exact address has been copied.
pub fn address_row(ui: &mut Ui, label: &str, address: &str, copied: bool) -> egui::Response {
    if copied {
        field_row(ui, label, RowValue::Mono(address), Some("Copied"))
    } else {
        field_row(
            ui,
            label,
            RowValue::Mono(&abbreviate_address(address)),
            Some("Copy"),
        )
    }
}

/// A full-width text action row, like "Delete Password" in Passwords.
pub fn destructive_row(ui: &mut Ui, label: &str) -> egui::Response {
    let p = palette(ui);
    let width = ui.available_width();
    let sense = if ui.is_enabled() {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, 18.0 + 2.0 * ROW_PADDING.y), sense);
    if ui.is_enabled() && response.is_pointer_button_down_on() {
        ui.painter()
            .rect_filled(rect.shrink(3.0), 7, p.active_overlay);
    } else if response.hovered() && ui.is_enabled() {
        ui.painter().rect_filled(rect.shrink(3.0), 7, p.hover);
    }
    ui.painter().text(
        egui::pos2(rect.left() + ROW_PADDING.x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        if ui.is_enabled() {
            p.danger_ink
        } else {
            p.danger_ink.gamma_multiply(0.45)
        },
    );
    focus_ring(ui, rect.shrink(1.0), response.has_focus());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Caption column on the left and a control on the right, aligned with `field_row`.
pub fn form_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = palette(ui);
    let label_width = (ui.available_width() * 0.26).clamp(72.0, 108.0);
    Frame::new()
        .inner_margin(Margin::symmetric(ROW_PADDING.x as i8, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // Controls in these rows are about 28pt tall; give the caption the
                // same height so the row's center alignment lines them up.
                let height = 28.0;
                ui.set_min_height(height);
                ui.allocate_ui_with_layout(
                    egui::vec2(label_width - ui.spacing().item_spacing.x, height),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_size(egui::vec2(
                            label_width - ui.spacing().item_spacing.x,
                            height,
                        ));
                        ui.add(
                            egui::Label::new(RichText::new(label).size(13.0).color(p.muted))
                                .selectable(false)
                                .truncate(),
                        );
                    },
                );
                add(ui)
            })
            .inner
        })
        .inner
}

fn toolbar_button(ui: &mut Ui) -> egui::Response {
    let p = palette(ui);
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
            let widgets = &mut ui.visuals_mut().widgets;
            widgets.hovered.weak_bg_fill = p.hover;
            widgets.active.weak_bg_fill = p.active_overlay;
            widgets.hovered.bg_stroke = Stroke::NONE;
            widgets.active.bg_stroke = Stroke::NONE;
            ui.add(
                egui::Button::new(RichText::new("").size(17.0).color(p.sidebar_ink))
                    .min_size(egui::vec2(28.0, 28.0))
                    .frame_when_inactive(false),
            )
        })
        .inner;
    focus_ring(ui, response.rect, response.has_focus());
    response
}

fn labeled(ui: &Ui, response: egui::Response, label: &str) -> egui::Response {
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.on_hover_text(label)
}

pub fn add_button(ui: &mut Ui) -> egui::Response {
    let p = palette(ui);
    let response = toolbar_button(ui);
    let center = response.rect.center();
    let stroke = Stroke::new(TOOLBAR_STROKE, p.sidebar_ink);
    ui.painter().line_segment(
        [center - egui::vec2(6.5, 0.0), center + egui::vec2(6.5, 0.0)],
        stroke,
    );
    ui.painter().line_segment(
        [center - egui::vec2(0.0, 6.5), center + egui::vec2(0.0, 6.5)],
        stroke,
    );
    labeled(ui, response, "Add wallet or signer")
}

/// Quiet `</>` toolbar icon for copying Node.js / Python / CLI snippets.
pub fn code_button(ui: &mut Ui) -> egui::Response {
    let p = palette(ui);
    let response = toolbar_button(ui);
    let center = response.rect.center();
    let stroke = Stroke::new(TOOLBAR_STROKE, p.sidebar_ink);
    for side in [-1.0, 1.0] {
        ui.painter().line(
            vec![
                center + egui::vec2(side * 3.0, -4.5),
                center + egui::vec2(side * 7.0, 0.0),
                center + egui::vec2(side * 3.0, 4.5),
            ],
            stroke,
        );
    }
    labeled(ui, response, "Copy SDK snippet")
}

pub fn more_button(ui: &mut Ui) -> egui::Response {
    let p = palette(ui);
    let response = toolbar_button(ui);
    let center = response.rect.center();
    let stroke = Stroke::new(TOOLBAR_STROKE, p.sidebar_ink);
    ui.painter().circle_stroke(center, 8.0, stroke);
    for x in [-3.75, 0.0, 3.75] {
        ui.painter()
            .circle_filled(center + egui::vec2(x, 0.0), 1.3, p.sidebar_ink);
    }
    labeled(ui, response, "More actions")
}

/// Compact circular `×` clear button inside the macOS search bar.
pub fn clear_search_button(ui: &mut Ui) -> egui::Response {
    let p = palette(ui);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), Sense::click());
    let center = rect.center();
    let fill = if response.hovered() {
        p.muted
    } else {
        p.muted.gamma_multiply(0.65)
    };
    ui.painter().circle_filled(center, 6.5, fill);
    let stroke = Stroke::new(1.3_f32, p.surface);
    ui.painter().line_segment(
        [
            center + egui::vec2(-2.5, -2.5),
            center + egui::vec2(2.5, 2.5),
        ],
        stroke,
    );
    ui.painter().line_segment(
        [
            center + egui::vec2(2.5, -2.5),
            center + egui::vec2(-2.5, 2.5),
        ],
        stroke,
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Clear search"));
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn search_icon(ui: &mut Ui) {
    let p = palette(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::hover());
    paint_search_icon(ui, rect, p.muted);
}

pub fn search_button(ui: &mut Ui) -> egui::Response {
    let p = palette(ui);
    let response = toolbar_button(ui);
    paint_search_icon(
        ui,
        egui::Rect::from_center_size(
            response.rect.center() + egui::vec2(1.0, 1.0),
            egui::vec2(16.0, 16.0),
        ),
        p.sidebar_ink,
    );
    labeled(ui, response, "Search")
}

fn paint_search_icon(ui: &Ui, rect: egui::Rect, color: Color32) {
    let center = rect.center() - egui::vec2(2.0, 2.0);
    let stroke = Stroke::new(TOOLBAR_STROKE, color);
    ui.painter().circle_stroke(center, 4.5, stroke);
    ui.painter().line_segment(
        [
            center + egui::vec2(3.5, 3.5),
            rect.right_bottom() - egui::vec2(1.5, 1.5),
        ],
        stroke,
    );
}

pub fn navigation_button(ui: &mut Ui, label: &str, sidebar: Option<bool>) -> egui::Response {
    let p = palette(ui);
    let response = toolbar_button(ui);
    let stroke = Stroke::new(TOOLBAR_STROKE, p.sidebar_ink);
    let painter = ui.painter();
    if sidebar.is_some() {
        let rect = egui::Rect::from_center_size(response.rect.center(), egui::vec2(19.0, 15.0));
        painter.rect_stroke(rect, 3.5, stroke, egui::StrokeKind::Inside);
        painter.line_segment(
            [
                egui::pos2(rect.left() + 6.5, rect.top() + 1.0),
                egui::pos2(rect.left() + 6.5, rect.bottom() - 1.0),
            ],
            stroke,
        );
    } else {
        let tint = if ui.is_enabled() {
            p.sidebar_ink
        } else {
            p.muted.gamma_multiply(0.5)
        };
        let stroke = Stroke::new(1.8_f32, tint);
        let left = egui::pos2(response.rect.center().x - 3.0, response.rect.center().y);
        painter.line_segment([left, left + egui::vec2(6.0, -6.0)], stroke);
        painter.line_segment([left, left + egui::vec2(6.0, 6.0)], stroke);
    }
    labeled(ui, response, label)
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('K')
        .to_uppercase()
        .to_string()
}

fn tile_color(name: &str) -> Tile {
    let hash = name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    TILES[hash as usize % TILES.len()]
}

fn paint_monogram(ui: &Ui, rect: egui::Rect, name: &str) {
    let painter = ui.painter();
    paint_tile(painter, rect, rect.width() * 0.225, tile_color(name));
    painter.text(
        rect.center() + egui::vec2(0.0, rect.height() * 0.02),
        egui::Align2::CENTER_CENTER,
        initial(name),
        medium_font(rect.height() * 0.5),
        ACCENT_INK,
    );
}

/// Apple systemTeal rounded-square icon with a clean SF-Symbol-style key silhouette.
pub fn signer_tile(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
    paint_signer_tile(ui.painter(), rect);
}

fn paint_signer_tile(painter: &egui::Painter, rect: egui::Rect) {
    paint_tile(painter, rect, rect.width() * 0.225, SIGNER_TILE);
    let center = rect.center();
    let s = rect.width();
    let stroke = Stroke::new((s * 0.075).clamp(1.6, 3.0), ACCENT_INK);
    let bow = center + egui::vec2(-s * 0.14, 0.0);
    let r = s * 0.14;
    painter.circle_stroke(bow, r, stroke);
    let shaft_start = bow + egui::vec2(r, 0.0);
    let shaft_end = center + egui::vec2(s * 0.30, 0.0);
    painter.line_segment([shaft_start, shaft_end], stroke);
    let tooth = center + egui::vec2(s * 0.20, 0.0);
    painter.line_segment([tooth, tooth + egui::vec2(0.0, s * 0.13)], stroke);
}

pub fn sidebar_row(
    ui: &mut Ui,
    item: ListItem<'_>,
    selected: bool,
    subtitle: impl FnOnce() -> String,
) -> egui::Response {
    let name = item.name();
    let width = ui.available_width();
    let (_, rect) = ui.allocate_space(egui::vec2(width, WALLET_ROW_HEIGHT));
    let row = ui.interact(rect, ui.make_persistent_id(item), Sense::click());
    row.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            name,
        )
    });
    // Keep offscreen rows in the focus order and accessibility tree, but skip
    // text shaping and painting. Allow for the two-point focus ring.
    let row = row.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect.expand(2.0)) {
        return row;
    }
    let p = palette(ui);
    let painter = ui.painter();
    // Like macOS lists, the selection is blue only while the window is active.
    let active = selected && ui.ctx().input(|input| input.focused);
    if active {
        painter.rect_filled(rect, 7, p.accent);
    } else if selected {
        painter.rect_filled(rect, 7, p.selected);
    } else if row.hovered() {
        painter.rect_filled(rect, 7, p.hover);
    }
    let icon = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 8.0, rect.center().y - 14.0),
        egui::vec2(28.0, 28.0),
    );
    item.paint_icon(ui, icon);
    let text_left = icon.right() + 9.0;
    let text_width = (rect.right() - 8.0 - text_left).max(0.0);
    let (title_ink, subtitle_ink) = if active {
        (p.accent_ink, p.accent_subtle_ink)
    } else {
        (p.ink, p.muted)
    };
    let truncated = |text: String, font: FontId, color| {
        let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_width);
        ui.painter().layout_job(job)
    };
    let title = truncated(name.to_owned(), FontId::proportional(13.0), title_ink);
    let subtitle = truncated(subtitle(), FontId::proportional(11.0), subtitle_ink);
    let block = title.size().y + subtitle.size().y + 1.0;
    let top = rect.center().y - block / 2.0;
    let subtitle_top = top + title.size().y + 1.0;
    painter.galley(egui::pos2(text_left, top), title, title_ink);
    painter.galley(egui::pos2(text_left, subtitle_top), subtitle, subtitle_ink);
    focus_ring(ui, rect, row.has_focus());
    row
}

/// `0xad12…c38b10`: the prefix (with `0x` when present) plus four characters, then
/// the last six. Used wherever an address is shown before the person asks for it.
pub fn abbreviate_address(address: &str) -> String {
    let head = if address.starts_with("0x") { 6 } else { 4 };
    let mut middle = address.char_indices();
    // Replace the middle only if the ellipsis shortens the displayed address.
    match (middle.nth(head), middle.nth_back(5)) {
        (Some((start, _)), Some((end, _))) if middle.next().is_some() => {
            format!("{}…{}", &address[..start], &address[end..])
        }
        _ => address.to_owned(),
    }
}

pub fn focus_ring(ui: &Ui, rect: egui::Rect, focused: bool) {
    if focused {
        let p = palette(ui);
        ui.painter().rect_stroke(
            rect,
            6,
            Stroke::new(2.0_f32, p.focus.gamma_multiply(0.7)),
            egui::StrokeKind::Outside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui;

    #[test]
    fn interrupted_presses_cannot_confirm_on_a_later_release() {
        for (from_blank, gone) in [(true, false), (false, false), (false, true)] {
            let ctx = test_ui::context();
            let screen = || test_ui::screen(400., 120.);
            let mut buttons = ConfirmationButtons::default();
            let mut draw = |input| {
                test_ui::panel(&ctx, input, |ui| {
                    assert_eq!(buttons.show(ui, "Cancel", "Delete", true), None);
                })
            };
            let out = draw(screen());
            let delete = test_ui::text_rect(&out, "Delete").center();
            let blank = egui::pos2(10., 100.);
            let mut down = screen();
            test_ui::click(&mut down, if from_blank { blank } else { delete });
            down.events.pop();
            if gone {
                down.events.push(Event::PointerGone);
                down.events.push(Event::PointerMoved(delete));
            } else {
                down.events.push(Event::PointerMoved(blank));
                down.events.push(Event::PointerMoved(delete));
                down.events.push(Event::PointerButton {
                    pos: delete,
                    button: PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            draw(down);
            let mut up = screen();
            up.events.push(Event::PointerButton {
                pos: delete,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            draw(up);
        }
    }

    #[test]
    fn resizing_cannot_move_delete_under_a_click() {
        let ctx = test_ui::context();
        let screen = |width| test_ui::screen(width, 120.);
        let mut buttons = ConfirmationButtons::default();
        let mut draw = |input, expected| {
            test_ui::panel(&ctx, input, |ui| {
                assert_eq!(buttons.show(ui, "Cancel", "Delete", true), expected);
            })
        };
        let out = draw(screen(400.), None);
        let cancel = test_ui::text_rect(&out, "Cancel").center();
        let delete = test_ui::text_rect(&out, "Delete").center();
        let narrow = || screen(400. - (delete.x - cancel.x));

        // Delete takes the place of Cancel while the pointer is down.
        let mut down = screen(400.);
        test_ui::click(&mut down, cancel);
        let mut up = narrow();
        up.events.push(down.events.pop().unwrap());
        draw(down, None);
        draw(narrow(), None);
        test_ui::click(&mut up, egui::pos2(10., 100.));
        up.events.push(Event::PointerMoved(cancel));
        draw(up, None);

        // A click at the next position followed by hovering the old one
        // must not combine into a click on Delete during the resize.
        let mut expand = screen(400.);
        test_ui::click(&mut expand, delete);
        expand.events.push(Event::PointerMoved(cancel));
        draw(expand, None);
        let mut confirm = screen(400.);
        test_ui::click(&mut confirm, delete);
        draw(confirm, Some(Confirmation::Confirm));

        // A real click near the visible Cancel edge still wins when the
        // narrower layout no longer contains that edge.
        let mut conflict = screen(380.);
        test_ui::click(&mut conflict, cancel + egui::vec2(32., 0.));
        test_ui::click(&mut conflict, delete);
        draw(conflict, Some(Confirmation::Cancel));
    }

    #[test]
    fn cancel_follows_the_painted_button_across_layout_passes() {
        for shift in [0., 2.] {
            let ctx = test_ui::context();
            let screen = |width| test_ui::screen(width, 120.);
            let mut buttons = ConfirmationButtons::default();
            let mut draw = |input, resize, expected| {
                test_ui::panel(&ctx, input, |ui| {
                    ui.vertical(|ui| {
                        if resize && ctx.current_pass_index() == 0 {
                            ui.set_width(270.);
                            ctx.request_discard("measure narrow layout");
                        }
                        assert_eq!(buttons.show(ui, "Cancel", "Delete", true), expected);
                    });
                })
            };
            let out = draw(screen(400.), false, None);
            let cancel = test_ui::text_rect(&out, "Cancel").center();
            let delete = test_ui::text_rect(&out, "Delete").center();
            let edge = cancel - egui::vec2(39., 0.);
            let mut down = screen(400.);
            test_ui::click(&mut down, edge);
            let mut up = screen(400. + shift);
            let mut release = down.events.pop().unwrap();
            draw(down, false, None);
            draw(screen(400. + shift), true, None);
            if let Event::PointerButton { pos, .. } = &mut release {
                pos.x += shift;
            }
            up.events.push(release);
            test_ui::click(&mut up, delete);
            draw(up, false, Some(Confirmation::Cancel));
        }
    }

    #[test]
    fn confirmation_buttons_follow_clicks_not_the_final_hover() {
        use Confirmation::{Cancel, Confirm};
        #[derive(Debug)]
        enum Then {
            Click(&'static str),
            Hover(&'static str),
            Release,
        }
        use Then::{Click, Hover, Release};

        for (first, next, enabled, expected) in [
            ("Cancel", Release, true, Some(Cancel)),
            ("Delete", Release, true, Some(Confirm)),
            ("Delete", Release, false, None),
            ("Blank", Click("Delete"), true, Some(Confirm)),
            ("Cancel", Click("Delete"), true, Some(Cancel)),
            ("Cancel", Click("Delete"), false, Some(Cancel)),
            ("Delete", Click("Cancel"), true, Some(Cancel)),
            ("Delete", Click("Delete"), true, Some(Confirm)),
            ("Blank", Hover("Delete"), true, None),
            ("Blank", Hover("Cancel"), true, None),
            ("Cancel", Hover("Delete"), true, Some(Cancel)),
            ("Delete", Hover("Cancel"), true, None),
            ("Delete", Hover("Blank"), true, None),
            ("Cancel", Hover("Blank"), true, Some(Cancel)),
        ] {
            for (split, prefix) in [(false, false), (true, false), (true, true)] {
                let ctx = test_ui::context();
                let screen = || test_ui::screen(400., 120.);
                let mut buttons = ConfirmationButtons::default();
                let mut draw = |input, expected| {
                    test_ui::panel(&ctx, input, |ui| {
                        let action = buttons.show(ui, "Cancel", "Delete", enabled);
                        assert_eq!(
                            action, expected,
                            "{first} then {next:?}, split={split}, prefix={prefix}, enabled={enabled}"
                        );
                    })
                };
                let out = draw(screen(), None);
                let pos = |label| match label {
                    "Blank" => egui::pos2(10., 100.),
                    _ => test_ui::text_rect(&out, label).center(),
                };
                let mut input = screen();
                if prefix {
                    test_ui::click(&mut input, pos("Blank"));
                }
                test_ui::click(&mut input, pos(first));
                if split {
                    let release = input.events.pop().unwrap();
                    draw(input, None);
                    draw(screen(), None);
                    input = screen();
                    input.events.push(release);
                }
                match next {
                    Click(label) => test_ui::click(&mut input, pos(label)),
                    Hover(label) => input.events.push(Event::PointerMoved(pos(label))),
                    Release => {}
                }
                draw(input, expected);
            }
        }
    }

    #[test]
    fn add_wallet_choices_fit_side_by_side_at_narrow_width() {
        let ctx = test_ui::context();
        test_ui::padded_panel(&ctx, test_ui::screen(292.0, 200.0), 16, |ui| {
            let bounds = ui.max_rect();
            let width = ((ui.available_width() - ui.spacing().item_spacing.x) / 2.0).floor();
            ui.horizontal(|ui| {
                for choice in [WalletSetup::Create, WalletSetup::Import] {
                    let card = wallet_choice(ui, width, choice);
                    assert!(bounds.contains_rect(card.rect));
                    assert!((card.rect.width() - width).abs() < 0.5);
                }
            });
        });
    }

    #[test]
    fn palette_keeps_text_and_focus_legible() {
        fn luminance(color: Color32) -> f32 {
            [color.r(), color.g(), color.b()]
                .into_iter()
                .zip([0.2126, 0.7152, 0.0722])
                .map(|(channel, weight)| {
                    let value = f32::from(channel) / 255.0;
                    weight
                        * if value <= 0.04045 {
                            value / 12.92
                        } else {
                            ((value + 0.055) / 1.055).powf(2.4)
                        }
                })
                .sum()
        }
        let contrast = |a, b| {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for p in [LIGHT, DARK] {
            for surface in [
                p.sidebar,
                p.canvas,
                p.surface,
                p.soft,
                p.selected,
                p.control_hover,
            ] {
                assert!(contrast(p.ink, surface) >= 4.5);
                assert!(contrast(p.muted, surface) >= 4.5);
                assert!(contrast(p.focus, surface) >= 3.0);
            }
            // systemBlue itself measures 4.0:1 under white, as on Apple's own buttons.
            for fill in [p.accent, p.accent_hover, p.accent_pressed] {
                assert!(contrast(p.accent_ink, fill) >= 4.0);
            }
            for fill in [p.danger, p.danger_hover, p.danger_pressed] {
                assert!(contrast(p.accent_ink, fill) >= 4.5);
            }
            assert!(contrast(p.accent_subtle_ink, p.accent) >= 3.0);
            assert!(contrast(p.danger_ink, p.danger_soft) >= 4.5);
            assert!(contrast(p.toast_ink, p.toast_bg) >= 4.5);
            assert!(contrast(p.toast_action, p.toast_bg) >= 4.5);
            for surface in [p.canvas, p.surface] {
                assert!(contrast(p.field_border, surface) >= 3.0);
            }
            assert!(contrast(p.amber, p.surface) >= 4.5);
            assert!(contrast(p.danger_ink, p.surface) >= 4.5);
            assert!(contrast(p.focus, p.surface) >= 3.0);
        }
        // Monogram letters are decorative, as on Apple's system-color tiles; the floor
        // only stops a tile from washing out the white letter entirely.
        for tile in TILES.iter().chain([&CREATE_TILE, &SIGNER_TILE]) {
            assert!(contrast(ACCENT_INK, tile.top) >= 1.8);
            assert!(contrast(ACCENT_INK, tile.bottom) >= 2.0);
        }
    }

    #[test]
    fn page_heading_wraps_long_names_without_overflow() {
        for width in [280.0, 452.0] {
            let ctx = test_ui::context();
            test_ui::padded_panel(&ctx, test_ui::screen(width + 32.0, 400.0), 16, |ui| {
                let bounds = ui.max_rect();
                for name in [
                    "demo",
                    "long-wallet-name-with-no-spaces-".repeat(4).as_str(),
                    "我的钱包",
                ] {
                    let heading = page_header(ui, name, None);
                    assert!(bounds.contains_rect(heading.rect));
                    if name.len() > 64 {
                        assert!(heading.rect.height() > 30.0);
                    }
                }
            });
        }
    }

    #[test]
    fn wallet_rows_fit_sidebar_and_narrow_window() {
        for width in [124.0, 164.0, 192.0, 236.0, 364.0] {
            let ctx = test_ui::context();
            let raw = test_ui::screen(width + 32.0, 200.0);
            test_ui::padded_panel(&ctx, raw, 16, |ui| {
                let bounds = ui.max_rect();
                let row = sidebar_row(
                    ui,
                    ListItem::Wallet(&"long-wallet-".repeat(5)),
                    true,
                    || "0xf39F…2266".into(),
                );
                assert!(bounds.contains_rect(row.rect));
                assert!(row.rect.width() <= width + 1.0);
                assert!((row.rect.height() - WALLET_ROW_HEIGHT).abs() < 0.5);
                let signer = sidebar_row(
                    ui,
                    ListItem::Signer(&"long-signer-".repeat(5)),
                    false,
                    || "Ed25519 · Random".into(),
                );
                assert!(bounds.contains_rect(signer.rect));
                assert!((signer.rect.height() - WALLET_ROW_HEIGHT).abs() < 0.5);
            });
        }
    }

    #[test]
    fn offscreen_rows_keep_distinct_accessible_controls_without_shaping_text() {
        let ctx = test_ui::context();
        ctx.enable_accesskit();
        let output = test_ui::panel(&ctx, test_ui::screen(200., 120.), |ui| {
            ui.add_space(200.);
            for item in [ListItem::Wallet("shared"), ListItem::Signer("shared")] {
                sidebar_row(ui, item, false, || panic!("offscreen subtitle"));
            }
        });
        let tree = output.platform_output.accesskit_update.unwrap();
        assert_eq!(
            tree.nodes
                .iter()
                .filter(|(_, node)| node.label() == Some("shared"))
                .count(),
            2
        );
    }

    #[test]
    fn wallet_row_can_be_activated_with_the_keyboard() {
        {
            let ctx = test_ui::context();
            for activate in [false, true] {
                let mut input = egui::RawInput::default();
                if activate {
                    test_ui::press(&mut input, egui::Key::Enter);
                }
                test_ui::panel(&ctx, input, |ui| {
                    let row = sidebar_row(ui, ListItem::Wallet("Public fixture"), false, || {
                        "Not synced".into()
                    });
                    if activate {
                        assert!(row.has_focus());
                        assert!(row.clicked());
                    } else {
                        row.request_focus();
                    }
                });
            }
        }
    }

    #[test]
    fn addresses_abbreviate_to_four_and_six_characters() {
        assert_eq!(
            abbreviate_address("0xad123ab6983b7568b117621db94c34b8dfc38b10"),
            "0xad12…c38b10"
        );
        assert_eq!(
            abbreviate_address("HeFJTg9Z4zCrBfvmQ4FftpkjvShG8uYVDJr8Ud4htxbj"),
            "HeFJ…4htxbj"
        );
        assert_eq!(abbreviate_address("0x1234567890a"), "0x1234567890a");
        assert_eq!(abbreviate_address("short"), "short");
        assert_eq!(abbreviate_address("四个汉字12abcdef"), "四个汉字…abcdef");
    }

    #[test]
    fn grouped_rows_wrap_addresses_inside_the_card() {
        for width in [280.0, 404.0, 520.0] {
            let ctx = test_ui::context();
            test_ui::padded_panel(&ctx, test_ui::screen(width + 32.0, 400.0), 16, |ui| {
                let bounds = ui.max_rect();
                let card = group(ui, |ui| {
                    let eth = field_row(
                        ui,
                        "Ethereum",
                        RowValue::Mono("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266"),
                        Some("Copy"),
                    );
                    group_separator(ui);
                    let phrase = field_row(
                        ui,
                        "Seed phrase",
                        RowValue::Text("••••••••••••"),
                        Some("Show"),
                    );
                    group_separator(ui);
                    let delete = destructive_row(ui, "Delete wallet…");
                    [eth.rect, phrase.rect, delete.rect]
                });
                assert!(bounds.contains_rect(card.response.rect));
                for row in card.inner {
                    assert!(card.response.rect.contains_rect(row));
                }
                if width >= 520.0 {
                    assert!(card.inner[0].height() < 44.0);
                }
            });
        }
    }

    #[test]
    fn field_rows_without_an_action_are_not_buttons() {
        let ctx = test_ui::context();
        test_ui::panel(&ctx, egui::RawInput::default(), |ui| {
            let plain = field_row(ui, "Ethereum", RowValue::Muted("Not synced"), None);
            assert!(!plain.sense.senses_click());
            assert!(!plain.sense.is_focusable());
            let action = field_row(ui, "Seed phrase", RowValue::Text("••••"), Some("Show"));
            assert!(action.sense.senses_click());
        });
    }

    #[test]
    fn system_font_and_form_render_without_overflow() {
        let ctx = test_ui::context();
        let raw = test_ui::screen(440.0, 560.0);
        let mut text = "public form fixture".into();
        test_ui::panel(&ctx, raw, |ui| {
            let bounds = ui.max_rect();
            ui.set_max_width(380.0);
            ui.heading("Name your new wallet");
            public_field(ui, "Wallet name", &mut text);
            let button = primary(ui, "Continue");
            assert!(bounds.contains_rect(button.rect));
            assert!(button.rect.width() <= 200.0);
            assert!(button.rect.height() <= 36.0);
        });
    }

    #[test]
    fn dark_theme_and_apple_components_render_without_overflow() {
        let ctx = test_ui::context();
        apply_appearance(&ctx, Appearance::Dark, true);
        let raw = test_ui::screen(520.0, 560.0);
        test_ui::padded_panel(&ctx, raw, 16, |ui| {
            let bounds = ui.max_rect();
            stepper(ui, &["Setup", "Passphrase", "Backup", "Verify"], 1);
            progress_hairline(ui, Some(42), 60);
            progress_hairline(ui, None, 60);
            let choice = signer_choice(ui, ui.available_width());
            assert!(bounds.contains_rect(choice.rect));
            let row = disclosure_row(ui, "Signing Session", Some("Ask every time"), false);
            assert!(bounds.contains_rect(row.rect));
            let _ = floating_toast(ui, "Copied Ethereum · Clears in 54s", Some("Clear"));
            let _ = floating_toast(ui, "Synced from Keychain", None);
            let clear = clear_search_button(ui);
            assert!(bounds.contains_rect(clear.rect));
        });
    }

    #[test]
    fn segmented_leaves_room_for_the_next_form_field() {
        let ctx = test_ui::context();
        for height in [440.0, 640.0] {
            let mut choice = 0_u8;
            test_ui::padded_panel(&ctx, test_ui::screen(400.0, height), 16, |ui| {
                let top = ui.cursor().top();
                segmented(ui, &[(0, "Ethereum"), (1, "Solana")], &mut choice, 110.0);
                let field = ui.label("Wallet name");
                assert!(field.rect.top() - top < 50.0, "field={:?}", field.rect);
            });
        }
    }

    #[test]
    fn segmented_keeps_left_to_right_order_inside_right_to_left_layout() {
        let ctx = test_ui::context();
        let mut choice = 0_u8;
        let output = test_ui::padded_panel(&ctx, test_ui::screen(440.0, 120.0), 16, |ui| {
            section_with_trailing(ui, "Derived Accounts", |ui| {
                segmented(ui, &[(0, "Ethereum"), (1, "Solana")], &mut choice, 72.0);
            });
        });
        let eth = test_ui::text_rect(&output, "Ethereum");
        let sol = test_ui::text_rect(&output, "Solana");
        assert!(eth.left() < sol.left(), "eth={eth:?}, sol={sol:?}");
    }
}
