//! 双主题调色板与样式应用。
//!
//! egui 0.31 的主题模型是「每套 Theme 各存一份 Style」，所以这里不调
//! `ctx.set_visuals`（那会把两套主题压成同一份），而是用 `style_mut_of`
//! 分别给浅色和深色注册各自的调色板，切换主题只改 `ThemePreference`。

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Stroke, TextStyle, Theme, ThemePreference, Vec2,
};

/// 语义化调色板。字段按用途命名，不按色相命名，方便两套主题各自取值。
#[derive(Clone, Copy)]
pub struct Palette {
    /// 窗口底色。
    pub panel: Color32,
    /// 卡片/输入框底色。
    pub card: Color32,
    /// 卡片描边、控件描边。
    pub border: Color32,
    /// 表格行分隔线、更弱的分隔。
    pub divider: Color32,
    /// 条形底轨、开关轨道。比 border 略深，否则在白卡片上几乎看不见。
    pub track: Color32,
    /// 开关滑块。深色主题下不能复用 `card`——那比轨道还暗，滑块会读成一个洞。
    pub knob: Color32,
    /// 滚动条滑块。
    pub scroll: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_tertiary: Color32,
    /// 主按钮与活跃态。
    pub accent: Color32,
    /// 主按钮上的文字色。
    pub on_accent: Color32,
    /// 到达目标。
    pub ok: Color32,
    pub ok_text: Color32,
    pub ok_tint: Color32,
    /// 路径中断点（最后一个应答跳）。
    pub warn: Color32,
    pub warn_text: Color32,
    pub warn_tint: Color32,
    /// 不可达 / 错误。
    pub bad: Color32,
    pub bad_text: Color32,
}

pub const LIGHT: Palette = Palette {
    panel: Color32::from_rgb(0xF7, 0xF8, 0xFA),
    card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    border: Color32::from_rgb(0xE7, 0xEA, 0xEF),
    divider: Color32::from_rgb(0xF1, 0xF3, 0xF6),
    track: Color32::from_rgb(0xE3, 0xE7, 0xED),
    knob: Color32::from_rgb(0xFF, 0xFF, 0xFF),
    scroll: Color32::from_rgb(0xC3, 0xCB, 0xD7),
    text_primary: Color32::from_rgb(0x1D, 0x29, 0x39),
    text_secondary: Color32::from_rgb(0x47, 0x54, 0x67),
    text_tertiary: Color32::from_rgb(0x98, 0xA2, 0xB3),
    accent: Color32::from_rgb(0x3B, 0x6E, 0xF6),
    on_accent: Color32::WHITE,
    ok: Color32::from_rgb(0x12, 0xB7, 0x6A),
    ok_text: Color32::from_rgb(0x06, 0x76, 0x47),
    ok_tint: Color32::from_rgb(0xF2, 0xFB, 0xF6),
    warn: Color32::from_rgb(0xF7, 0x90, 0x09),
    warn_text: Color32::from_rgb(0xB5, 0x47, 0x08),
    warn_tint: Color32::from_rgb(0xFF, 0xFC, 0xF5),
    bad: Color32::from_rgb(0xF0, 0x44, 0x38),
    bad_text: Color32::from_rgb(0xB4, 0x23, 0x18),
};

pub const DARK: Palette = Palette {
    panel: Color32::from_rgb(0x0F, 0x11, 0x15),
    card: Color32::from_rgb(0x16, 0x1A, 0x20),
    border: Color32::from_rgb(0x24, 0x2B, 0x36),
    divider: Color32::from_rgb(0x1F, 0x24, 0x2E),
    track: Color32::from_rgb(0x2C, 0x34, 0x40),
    knob: Color32::from_rgb(0x3C, 0x47, 0x58),
    scroll: Color32::from_rgb(0x44, 0x4F, 0x5F),
    text_primary: Color32::from_rgb(0xF0, 0xF4, 0xFA),
    text_secondary: Color32::from_rgb(0xC2, 0xCB, 0xDA),
    text_tertiary: Color32::from_rgb(0x6E, 0x77, 0x87),
    accent: Color32::from_rgb(0x6E, 0x8B, 0xFF),
    on_accent: Color32::from_rgb(0x06, 0x0E, 0x2A),
    ok: Color32::from_rgb(0x34, 0xD3, 0x99),
    ok_text: Color32::from_rgb(0x34, 0xD3, 0x99),
    ok_tint: Color32::from_rgb(0x12, 0x29, 0x1F),
    warn: Color32::from_rgb(0xFB, 0xBF, 0x24),
    warn_text: Color32::from_rgb(0xFB, 0xBF, 0x24),
    warn_tint: Color32::from_rgb(0x2A, 0x21, 0x11),
    bad: Color32::from_rgb(0xF8, 0x71, 0x71),
    bad_text: Color32::from_rgb(0xF8, 0x71, 0x71),
};

/// 用户选的主题。持久化到 settings.ini，所以 `parse` 不能只在 debug 下可用。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn preference(self) -> ThemePreference {
        match self {
            ThemeMode::System => ThemePreference::System,
            ThemeMode::Light => ThemePreference::Light,
            ThemeMode::Dark => ThemePreference::Dark,
        }
    }

    /// 写配置用的规范名。与 `parse` 严格互为逆运算。
    pub fn as_str(self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
    }

    /// 读配置 / `PATHTRACE_THEME=light|dark|system` 共用。
    /// `auto` 是历史别名，保留以免旧配置文件失效。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "system" | "auto" => Some(ThemeMode::System),
            "light" => Some(ThemeMode::Light),
            "dark" => Some(ThemeMode::Dark),
            _ => None,
        }
    }
}

/// 当前实际生效的调色板（跟随系统时由 egui 解析出具体 Theme）。
pub fn current(ctx: &egui::Context) -> &'static Palette {
    palette_for(ctx.theme())
}

pub fn palette_for(theme: Theme) -> &'static Palette {
    match theme {
        Theme::Light => &LIGHT,
        Theme::Dark => &DARK,
    }
}

/// 启动时给两套主题各注册一次样式。只需调用一次。
pub fn install(ctx: &egui::Context) {
    ctx.style_mut_of(Theme::Light, |s| apply_palette(s, &LIGHT));
    ctx.style_mut_of(Theme::Dark, |s| apply_palette(s, &DARK));
}

pub fn apply_palette(style: &mut egui::Style, p: &Palette) {
    let v = &mut style.visuals;
    v.panel_fill = p.panel;
    v.window_fill = p.card;
    v.extreme_bg_color = p.card;
    v.faint_bg_color = p.divider;
    v.window_stroke = Stroke::new(1.0_f32, p.border);
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.selection.bg_fill = p.accent.gamma_multiply(0.30);
    v.selection.stroke = Stroke::new(1.0_f32, p.text_primary);
    v.hyperlink_color = p.accent;
    v.striped = false;

    // 普通文本（label）取 noninteractive 的前景色
    v.widgets.noninteractive.bg_fill = p.panel;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, p.divider);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(8);

    v.widgets.inactive.bg_fill = p.scroll;
    v.widgets.inactive.weak_bg_fill = p.card;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, p.text_secondary);
    v.widgets.inactive.corner_radius = CornerRadius::same(8);

    v.widgets.hovered.bg_fill = p.scroll;
    v.widgets.hovered.weak_bg_fill = p.card;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, p.text_tertiary);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.hovered.corner_radius = CornerRadius::same(8);
    v.widgets.hovered.expansion = 0.0;

    v.widgets.active.bg_fill = p.scroll;
    v.widgets.active.weak_bg_fill = p.divider;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, p.accent);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.active.corner_radius = CornerRadius::same(8);
    v.widgets.active.expansion = 0.0;

    v.widgets.open.bg_fill = p.card;
    v.widgets.open.weak_bg_fill = p.card;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, p.border);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, p.text_primary);
    v.widgets.open.corner_radius = CornerRadius::same(8);

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.interact_size.y = 34.0;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating = false;
    // floating() 默认 foreground_color = true，滑块会取 fg_stroke（深灰）画成一条黑杠。
    // 关掉它，滑块改用下面的 bg_fill = p.scroll。
    style.spacing.scroll.foreground_color = false;
    style.spacing.scroll.bar_outer_margin = 0.0;

    apply_typography(style);
}

/// 字号基准 15px：比 16px 收一档，表格一屏能多放两跳。
pub fn apply_typography(style: &mut egui::Style) {
    style.text_styles = [
        (TextStyle::Body, FontId::proportional(15.0)),
        (TextStyle::Button, FontId::proportional(15.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Heading, FontId::proportional(19.0)),
        (TextStyle::Monospace, FontId::monospace(15.0)),
    ]
    .into();
}

#[cfg(test)]
mod tests {
    use super::ThemeMode;

    #[test]
    fn theme_mode_round_trips() {
        for m in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
            assert_eq!(ThemeMode::parse(m.as_str()), Some(m));
        }
    }

    #[test]
    fn theme_mode_parse_is_forgiving() {
        assert_eq!(ThemeMode::parse("  LIGHT "), Some(ThemeMode::Light));
        // 历史别名：旧配置文件里可能还写着 auto
        assert_eq!(ThemeMode::parse("auto"), Some(ThemeMode::System));
        assert_eq!(ThemeMode::parse("purple"), None);
    }
}
