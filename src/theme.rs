//! Studio's dark navy-slate theme palette, egui visuals, and dock chrome styling.
//! Rustudio's name and bundled app icon stay its own.

use egui::{Color32, CornerRadius, Stroke};

/// Deep canvas / dock backdrop (#0F1117).
pub const BG: Color32 = Color32::from_rgb(15, 17, 23);
/// Panel body surface (#181C26).
pub const PANEL: Color32 = Color32::from_rgb(24, 28, 38);
/// Elevated inputs, dropdowns, and pills (#1F2432).
pub const PANEL_ALT: Color32 = Color32::from_rgb(31, 36, 50);
/// Chrome, ribbon, and panel header surface (#161A23).
pub const PANEL_DARK: Color32 = Color32::from_rgb(22, 26, 35);
/// Top menu bar and status bar surface (#12151E).
pub const MENU_BAR: Color32 = Color32::from_rgb(18, 21, 30);
/// Selected ribbon tab / toggled tool pill (#2C3345).
pub const ACTIVE_TAB: Color32 = Color32::from_rgb(44, 51, 69);
/// Crisp subtle 1px borders and dividers (#2A303E).
pub const DIVIDER: Color32 = Color32::from_rgb(42, 48, 62);
/// Primary readable text (#E8ECF4).
pub const TEXT: Color32 = Color32::from_rgb(232, 236, 244);
/// Muted secondary text (#8E96A8).
pub const TEXT_DIM: Color32 = Color32::from_rgb(142, 150, 168);
/// Vibrant Studio accent blue (#1D63FF).
pub const ACCENT: Color32 = Color32::from_rgb(29, 99, 255);
/// Accent hover blue (#2563EB).
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(37, 99, 235);
/// Selection highlight blue (#2563EB).
pub const SELECT: Color32 = Color32::from_rgb(37, 99, 235);
/// Selection background fill (#1D3566).
pub const SELECT_BG: Color32 = Color32::from_rgb(29, 53, 102);
/// Clean slate hover fill (#272E3E).
pub const HOVER_BG: Color32 = Color32::from_rgb(39, 46, 62);
/// 3D hover outline (Studio's "Hover Over Color").
pub const HOVER_3D: Color32 = Color32::from_rgb(179, 230, 255);
pub const WARN: Color32 = Color32::from_rgb(245, 194, 84);
pub const ERROR: Color32 = Color32::from_rgb(239, 83, 80);

/// Hero card background for update / modal cards (#191C24).
pub const CARD_BG: Color32 = Color32::from_rgb(25, 28, 36);
/// Hero card subtle 1px border (#2A2F3D).
pub const CARD_BORDER: Color32 = Color32::from_rgb(42, 47, 61);
/// Dark pill button background (#1A1F2B).
pub const PILL_BG: Color32 = Color32::from_rgb(26, 31, 43);
/// Dark pill button hover background (#252C3C).
pub const PILL_HOVER: Color32 = Color32::from_rgb(37, 44, 60);

pub fn apply(ctx: &egui::Context) {
    // eframe can report the system theme after app creation. Select our
    // dark style before customizing it so later frames keep using it.
    ctx.set_theme(egui::Theme::Dark);
    let mut style = (*ctx.global_style()).clone();
    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = PANEL_DARK;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = SELECT_BG;
    v.selection.stroke = Stroke::new(1.0, SELECT);
    v.hyperlink_color = ACCENT;
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v.window_stroke = Stroke::new(1.0, DIVIDER);
    v.popup_shadow = egui::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(130),
    };
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, DIVIDER);
    v.widgets.inactive.weak_bg_fill = PANEL_ALT;
    v.widgets.inactive.bg_fill = PANEL_ALT;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0, DIVIDER);
    v.widgets.hovered.weak_bg_fill = HOVER_BG;
    v.widgets.hovered.bg_fill = HOVER_BG;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(64, 74, 96));
    v.widgets.active.weak_bg_fill = SELECT_BG;
    v.widgets.active.bg_fill = SELECT_BG;
    v.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    v.widgets.open.weak_bg_fill = ACTIVE_TAB;
    v.widgets.open.bg_fill = ACTIVE_TAB;
    v.widgets.open.bg_stroke = Stroke::new(1.0, DIVIDER);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(5);
    }
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    // Studio's menus and panels appear at once (no fades).
    style.animation_time = 0.0;
    style.spacing.button_padding = egui::vec2(8.0, 3.0);
    // Studio's scroll bars take their own strip beside the content.
    style.spacing.scroll = egui::style::ScrollStyle::solid();
    ctx.set_global_style(style);
}

pub fn dock_style(style: &egui::Style) -> egui_dock::Style {
    let mut s = egui_dock::Style::from_egui(style);
    s.dock_area_padding = Some(egui::Margin::same(4));
    s.main_surface_border_stroke = Stroke::NONE;
    s.tab_bar.bg_fill = PANEL_DARK;
    s.tab_bar.hline_color = DIVIDER;
    s.tab_bar.height = if cfg!(target_os = "android") { 28.0 } else { 26.0 };
    s.tab_bar.corner_radius = CornerRadius {
        nw: 8,
        ne: 8,
        sw: 0,
        se: 0,
    };
    // Studio's panels have a full-width title bar with the name centred.
    s.tab_bar.fill_tab_bar = true;
    s.tab.active.bg_fill = PANEL_DARK;
    s.tab.active.text_color = TEXT;
    s.tab.active.outline_color = DIVIDER;
    s.tab.active.corner_radius = CornerRadius {
        nw: 6,
        ne: 6,
        sw: 0,
        se: 0,
    };
    s.tab.focused.bg_fill = PANEL_DARK;
    s.tab.focused.text_color = Color32::WHITE;
    s.tab.focused.outline_color = DIVIDER;
    s.tab.focused.corner_radius = CornerRadius {
        nw: 6,
        ne: 6,
        sw: 0,
        se: 0,
    };
    s.tab.inactive.bg_fill = PANEL_DARK;
    s.tab.inactive.text_color = TEXT_DIM;
    s.tab.inactive.outline_color = Color32::TRANSPARENT;
    s.tab.hovered.bg_fill = HOVER_BG;
    s.tab.hovered.text_color = TEXT;
    s.tab.tab_body.bg_fill = PANEL;
    s.tab.tab_body.stroke = Stroke::new(1.0, DIVIDER);
    s.tab.tab_body.corner_radius = CornerRadius {
        nw: 0,
        ne: 0,
        sw: 8,
        se: 8,
    };
    s.tab.tab_body.inner_margin = egui::Margin::same(4);
    s.separator.width = if cfg!(target_os = "android") { 6.0 } else { 4.0 };
    s.separator.extra_interact_width = if cfg!(target_os = "android") { 16.0 } else { 8.0 };
    s.separator.color_idle = BG;
    s.separator.color_hovered = ACCENT;
    s.separator.color_dragged = SELECT;
    s.overlay.selection_color = ACCENT.gamma_multiply(0.35);
    s
}
