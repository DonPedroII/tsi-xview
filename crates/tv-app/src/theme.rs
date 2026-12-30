use egui::{
    Button, Color32, Context, CornerRadius, FontFamily, FontId, Frame, Margin, RichText, Stroke,
    TextStyle, Ui, Vec2, Visuals,
};

pub const BG_CANVAS: Color32 = Color32::from_rgb(14, 18, 25);
pub const BG_PANEL: Color32 = Color32::from_rgb(20, 26, 35);
pub const BG_CARD: Color32 = Color32::from_rgb(26, 33, 45);
pub const BG_WIDGET: Color32 = Color32::from_rgb(33, 42, 56);
pub const BG_WIDGET_HOVER: Color32 = Color32::from_rgb(44, 56, 75);
pub const BG_WIDGET_ACTIVE: Color32 = Color32::from_rgb(25, 118, 175);
pub const ACCENT: Color32 = Color32::from_rgb(56, 182, 240);
pub const ACCENT_FILL: Color32 = Color32::from_rgb(24, 128, 190);
pub const ACCENT_FILL_HOVER: Color32 = Color32::from_rgb(36, 148, 214);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(52, 64, 82);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(76, 94, 120);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(232, 238, 246);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(148, 163, 184);
pub const SUCCESS: Color32 = Color32::from_rgb(92, 214, 148);
pub const WARNING: Color32 = Color32::from_rgb(246, 192, 92);

/// Applies a cohesive dark clinical dental workstation theme across `egui`.
pub fn apply_theme(ctx: &Context) {
    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_PANEL;
    visuals.window_fill = BG_CARD;
    visuals.faint_bg_color = Color32::from_rgb(24, 30, 41);
    visuals.extreme_bg_color = BG_CANVAS;
    visuals.code_bg_color = BG_CANVAS;
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);

    visuals.selection.bg_fill = Color32::from_rgb(24, 108, 164);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.hyperlink_color = ACCENT;

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = BG_WIDGET;
    visuals.widgets.inactive.weak_bg_fill = BG_WIDGET;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = BG_WIDGET_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_WIDGET_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = BG_WIDGET_ACTIVE;
    visuals.widgets.active.weak_bg_fill = BG_WIDGET_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.widgets.open.bg_fill = BG_WIDGET_HOVER;
    visuals.widgets.open.weak_bg_fill = BG_WIDGET_HOVER;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);

    visuals.striped = true;
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(7.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size = Vec2::new(36.0, 26.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.bar_inner_margin = 3.0;
    style.spacing.scroll.floating = false;

    style
        .text_styles
        .insert(TextStyle::Heading, FontId::new(16.5, FontFamily::Proportional));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::new(13.0, FontFamily::Proportional));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::new(12.5, FontFamily::Proportional));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::new(11.0, FontFamily::Proportional));
    style
        .text_styles
        .insert(TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace));

    ctx.set_style(style);
}

/// Primary accent CTA button (medical cyan fill with rounded corners).
pub fn primary_button(ui: &mut Ui, label: &str) -> egui::Response {
    let btn = Button::new(RichText::new(label).color(Color32::WHITE).strong())
        .fill(ACCENT_FILL)
        .stroke(Stroke::new(1.0_f32, ACCENT))
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn)
}

/// Enabled/disabled variant of the primary accent CTA button.
pub fn primary_button_enabled(ui: &mut Ui, enabled: bool, label: &str) -> egui::Response {
    let fill = if enabled { ACCENT_FILL } else { BG_WIDGET };
    let stroke = if enabled {
        Stroke::new(1.0_f32, ACCENT)
    } else {
        Stroke::new(1.0_f32, BORDER_SUBTLE)
    };
    let text_col = if enabled { Color32::WHITE } else { TEXT_MUTED };
    let btn = Button::new(RichText::new(label).color(text_col).strong())
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 28.0));
    ui.add_enabled(enabled, btn)
}

/// Styled navigation tab pill for switching main workspace views.
pub fn tab_button(ui: &mut Ui, active: bool, label: &str) -> egui::Response {
    let fill = if active {
        ACCENT_FILL
    } else {
        Color32::from_rgb(28, 35, 48)
    };
    let stroke = if active {
        Stroke::new(1.0_f32, ACCENT)
    } else {
        Stroke::new(1.0_f32, BORDER_SUBTLE)
    };
    let text = if active {
        RichText::new(label).color(Color32::WHITE).strong()
    } else {
        RichText::new(label).color(Color32::from_rgb(205, 214, 228))
    };
    let btn = Button::new(text)
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(72.0, 26.0));
    let resp = ui.add(btn);
    if !active && resp.hovered() {
        ui.painter().rect_stroke(
            resp.rect,
            CornerRadius::same(6),
            Stroke::new(1.0_f32, BORDER_STRONG),
            egui::StrokeKind::Inside,
        );
    }
    resp
}

/// Elevated subtle rounded card frame for grouped controls.
pub fn section_card() -> Frame {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(12))
}

/// Hover helper for custom-styled action button fill.
#[allow(dead_code)]
pub fn button_fill(hovered: bool, active: bool) -> Color32 {
    if active {
        ACCENT_FILL
    } else if hovered {
        ACCENT_FILL_HOVER
    } else {
        BG_WIDGET
    }
}
