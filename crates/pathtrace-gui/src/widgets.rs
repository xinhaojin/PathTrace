//! 自绘控件：卡片、主按钮、表格行、延迟条、主题滑块。
//!
//! 表格之所以不用 `egui::Grid`：Grid 按内容宽度分配列，右侧永远留一大片空白，
//! 也没法把延迟条拉到行尾。这里直接按行矩形手绘，列位由 `columns()` 统一算。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};

use pathtrace_core::model::HopResult;

use crate::scale;
use crate::theme::{Palette, ThemeMode};

/// 行高（15px 正文 + 上下留白）。
pub const ROW_H: f32 = 36.0;
/// 表头高度。
pub const HEADER_H: f32 = 32.0;

/// 行右端留白。
const PAD: f32 = 20.0;
const BAR_H: f32 = 7.0;
/// 地址列宽度：15 字符 IPv4（`255.255.255.255`）等宽 15px 约 135px。
const IP_W: f32 = 140.0;
/// 平均延迟数字槽宽（`120.25` 约 54px）。
const NUM_W: f32 = 56.0;
/// 抖动数字槽宽（`100.6%` 约 40px）。
const JIT_NUM_W: f32 = 52.0;
/// 数字与条形之间的间隙。
const BAR_GAP: f32 = 6.0;
/// 平均组与抖动组之间的间隙。
const GROUP_GAP: f32 = 24.0;

/// 行内各列的 x 坐标。表头与数据行共用，保证严格对齐。
pub struct Columns {
    pub hop_x: f32,
    pub ip_x: f32,
    /// 收包计数的右对齐锚点。
    pub recv_right: f32,
    /// 平均值（兼「平均延迟」表头）右对齐锚点。
    pub avg_right: f32,
    /// 平均条矩形（同时就是满量程底轨）。
    pub avg_bar: Rect,
    /// 抖动值（兼表头）右对齐锚点。
    pub jit_right: f32,
    pub jit_bar: Rect,
}

/// 从左固定占位、让两根条平分剩余宽度，右端精确贴到 `right - PAD`。
pub fn columns(rect: Rect) -> Columns {
    let left = rect.left();
    let bar_y = rect.center().y - BAR_H / 2.0;

    let hop_x = left + 24.0;
    let ip_x = left + 56.0;
    let recv_right = ip_x + IP_W + 52.0;
    let avg_num_x = recv_right + 16.0;
    let avg_right = avg_num_x + NUM_W;
    let avg_bar_x = avg_right + BAR_GAP;

    let bar_w = (((rect.right() - PAD) - avg_bar_x - GROUP_GAP - JIT_NUM_W) / 2.0)
        .clamp(64.0, 220.0);

    let jit_num_x = avg_bar_x + bar_w + GROUP_GAP;
    let jit_right = jit_num_x + JIT_NUM_W - BAR_GAP;
    let jit_bar_x = jit_num_x + JIT_NUM_W;

    let bar_at = |x: f32| Rect::from_min_size(Pos2::new(x, bar_y), Vec2::new(bar_w, BAR_H));

    Columns {
        hop_x,
        ip_x,
        recv_right,
        avg_right,
        avg_bar: bar_at(avg_bar_x),
        jit_right,
        jit_bar: bar_at(jit_bar_x),
    }
}

pub fn card_frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0_f32, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(0, 0))
}

/// 主操作按钮（开始 / 停止），accent 实心填充。
pub fn primary_button(p: &Palette, text: &str, fill: Color32) -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new(text.to_owned())
            .color(p.on_accent)
            .size(15.0),
    )
    .fill(fill)
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(84.0, 34.0))
}

/// 表格行的语义状态。
#[derive(Clone, Copy, PartialEq)]
enum RowState {
    Normal,
    Reached,
    LastResponder,
    Silent,
}

fn row_state(hop: &HopResult, last_responder: Option<u8>, finished: bool, reached: bool) -> RowState {
    if hop.addr.is_none() {
        RowState::Silent
    } else if hop.reached_target {
        RowState::Reached
    } else if finished && !reached && last_responder == Some(hop.hop) {
        RowState::LastResponder
    } else {
        RowState::Normal
    }
}

/// 平均延迟条颜色：按绝对阈值取色，跨次追踪可比，与比例尺无关。
fn rtt_color(p: &Palette, avg_ms: f32) -> Color32 {
    if avg_ms < 10.0 {
        p.ok
    } else if avg_ms < 50.0 {
        p.accent
    } else if avg_ms < 150.0 {
        p.warn
    } else {
        p.bad
    }
}

/// 抖动条颜色：同样按绝对百分比阈值取色。
///
/// 8/18/40 这三档是拿真实场景校准出来的，不是拍的：3 个样本时变异系数的
/// 相对标准误约 ±40%，阈值若收紧到 2/5/15，那么"局域网 1.0/1.2/0.9"（抖动
/// 只有 0.3ms）和"同城 28/31/29"（很稳）都会被判成橙色，整张表一路橙红，
/// 颜色就再也传不出信息了。
fn jitter_color(p: &Palette, cv: f32) -> Color32 {
    if cv < 8.0 {
        p.ok
    } else if cv < 18.0 {
        p.accent
    } else if cv < 40.0 {
        p.warn
    } else {
        p.bad
    }
}

/// 满量程底轨：让读者知道这根条最多能有多长。
fn bar_track(painter: &egui::Painter, p: &Palette, rect: Rect) {
    painter.rect_filled(rect, CornerRadius::same(4), p.track);
}

/// 在底轨上画实心段。最小 3px，保证极小的值也留一个可见的点。
fn bar_fill(painter: &egui::Painter, rect: Rect, frac: f32, color: Color32) {
    let w = (rect.width() * frac.clamp(0.0, 1.0)).max(3.0);
    painter.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(w, rect.height())),
        CornerRadius::same(4),
        color,
    );
}

/// 无数值时的虚线占位，避免右侧整块空掉。
fn bar_dashed(painter: &egui::Painter, p: &Palette, rect: Rect) {
    let dash = p.text_tertiary.gamma_multiply(0.7);
    let y = rect.center().y;
    let mut x = rect.left();
    while x < rect.right() {
        let x2 = (x + 4.0).min(rect.right());
        painter.line_segment(
            [Pos2::new(x, y), Pos2::new(x2, y)],
            Stroke::new(1.5_f32, dash),
        );
        x += 9.0;
    }
}

/// 表头。`width` 由调用方给定，必须与数据行宽度一致——右侧滚动条出现时
/// 内容区会变窄，若这里用 `available_width()` 就会和数据行错开。
pub fn table_header(ui: &mut Ui, p: &Palette, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), Sense::hover());
    let c = columns(rect);
    let y = rect.center().y;
    let font = FontId::proportional(12.0);
    let painter = ui.painter();

    painter.text(
        Pos2::new(c.hop_x, y),
        Align2::LEFT_CENTER,
        "HOP",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.ip_x, y),
        Align2::LEFT_CENTER,
        "地址",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.recv_right, y),
        Align2::RIGHT_CENTER,
        "收包",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.avg_right, y),
        Align2::RIGHT_CENTER,
        "平均延迟",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.jit_right, y),
        Align2::RIGHT_CENTER,
        "抖动",
        font,
        p.text_tertiary,
    );

    painter.line_segment(
        [
            Pos2::new(rect.left() + PAD, rect.bottom()),
            Pos2::new(rect.right() - PAD, rect.bottom()),
        ],
        Stroke::new(1.0_f32, p.border),
    );
}

/// 画一行跳数，返回该行的交互响应。`width` 与表头保持一致。
#[allow(clippy::too_many_arguments)]
pub fn hop_row(
    ui: &mut Ui,
    p: &Palette,
    hop: &HopResult,
    rtt_scale: f32,
    jitter_scale: f32,
    last_responder: Option<u8>,
    finished: bool,
    reached: bool,
    width: f32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, ROW_H), Sense::hover());
    let c = columns(rect);
    let state = row_state(hop, last_responder, finished, reached);
    let cy = rect.center().y;

    let (text_main, text_dim, tint, accent) = match state {
        RowState::Reached => (p.ok_text, p.ok_text, Some(p.ok_tint), Some(p.ok)),
        RowState::LastResponder => (p.warn_text, p.warn_text, Some(p.warn_tint), Some(p.warn)),
        RowState::Silent => (p.text_tertiary, p.text_tertiary, None, None),
        RowState::Normal => (p.text_primary, p.text_secondary, None, None),
    };

    let painter = ui.painter();
    if let Some(tint) = tint {
        painter.rect_filled(rect, 0.0, tint);
    }
    if resp.hovered() {
        painter.rect_filled(rect, 0.0, p.text_primary.gamma_multiply(0.04));
    }
    if let Some(accent) = accent {
        painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + 8.0, cy - 12.0),
                Vec2::new(3.0, 24.0),
            ),
            CornerRadius::same(2),
            accent,
        );
    }

    let f_num = FontId::monospace(15.0);
    let f_txt = FontId::proportional(15.0);
    let f_small = FontId::monospace(13.0);

    // Hop 序号
    painter.text(
        Pos2::new(c.hop_x, cy),
        Align2::LEFT_CENTER,
        hop.hop.to_string(),
        f_small.clone(),
        p.text_tertiary,
    );

    // 地址
    match hop.addr {
        Some(addr) => painter.text(
            Pos2::new(c.ip_x, cy),
            Align2::LEFT_CENTER,
            addr.to_string(),
            f_num.clone(),
            text_main,
        ),
        None => painter.text(
            Pos2::new(c.ip_x, cy),
            Align2::LEFT_CENTER,
            "无应答",
            f_txt,
            p.text_tertiary,
        ),
    };

    // 收包计数
    painter.text(
        Pos2::new(c.recv_right, cy),
        Align2::RIGHT_CENTER,
        hop.recv_label(),
        f_small,
        text_dim,
    );

    // —— 平均延迟：数字 + 条 ——
    let avg_label = match hop.avg_ms {
        Some(v) if v >= 100.0 => format!("{v:.1}"),
        Some(v) => format!("{v:.2}"),
        None => "—".to_string(),
    };
    painter.text(
        Pos2::new(c.avg_right, cy),
        Align2::RIGHT_CENTER,
        avg_label,
        f_num,
        text_main,
    );

    bar_track(painter, p, c.avg_bar);
    match hop.avg_ms {
        Some(avg) => {
            // 状态色只覆盖平均值条：抖动是质量指标，到达目标与否不改变它。
            let color = match state {
                RowState::Reached => p.ok,
                RowState::LastResponder => p.warn,
                _ => rtt_color(p, avg),
            };
            bar_fill(painter, c.avg_bar, scale::frac(avg, rtt_scale), color);
        }
        None => bar_dashed(painter, p, c.avg_bar),
    }

    // —— 抖动：数字 + 条 ——
    let jitter = hop.jitter_pct();
    painter.text(
        Pos2::new(c.jit_right, cy),
        Align2::RIGHT_CENTER,
        hop.jitter_label(),
        FontId::monospace(13.0),
        match jitter {
            Some(cv) => jitter_color(p, cv),
            None => p.text_tertiary,
        },
    );

    bar_track(painter, p, c.jit_bar);
    match jitter {
        Some(cv) => bar_fill(painter, c.jit_bar, scale::frac(cv, jitter_scale), jitter_color(p, cv)),
        None => bar_dashed(painter, p, c.jit_bar),
    }

    // 行分隔线（最后一行由容器边框收口，这里统一画，视觉上不碍事）
    painter.line_segment(
        [
            Pos2::new(rect.left() + PAD, rect.bottom()),
            Pos2::new(rect.right() - PAD, rect.bottom()),
        ],
        Stroke::new(1.0_f32, p.divider),
    );

    resp
}

/// 结论条前的状态圆点。
pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

/// 太阳图标：实心圆心 + 8 根射线。
fn draw_sun(painter: &egui::Painter, c: Pos2, color: Color32) {
    painter.circle_filled(c, 2.4, color);
    for i in 0..8 {
        let a = std::f32::consts::TAU * i as f32 / 8.0;
        let dir = Vec2::new(a.cos(), a.sin());
        painter.line_segment(
            [c + dir * 3.9, c + dir * 5.4],
            Stroke::new(1.2_f32, color),
        );
    }
}

/// 月牙图标：一个圆 + 一个偏移的"挖洞"圆。
///
/// 不能用多边形填充来近似月牙——epaint 的 `PathShape` 只对凸多边形做扇形
/// 三角化，凹的月牙会被填成实心圆。挖洞法的代价是挖洞色必须精确等于该
/// 图标正下方的底色，所以调用方要传对（在滑块上是 `card`，在轨道上是
/// `divider`）。
fn draw_moon(painter: &egui::Painter, c: Pos2, color: Color32, cutout: Color32) {
    painter.circle_filled(c, 4.6, color);
    painter.circle_filled(c + Vec2::new(1.9, -1.5), 3.9, cutout);
}

/// 太阳/月亮双态主题滑块。返回用户点击的目标模式，未点击返回 `None`。
///
/// 左右各是一个独立命中区，所以能分侧 hover 和 tooltip。滑块位置跟
/// `effective_is_dark`（当前实际生效的主题）走；`mode` 为 `System` 时滑块
/// 画成空心的，用形状本身告诉用户"颜色是跟着系统走的"。
pub fn theme_switch(
    ui: &mut Ui,
    p: &Palette,
    mode: ThemeMode,
    effective_is_dark: bool,
) -> Option<ThemeMode> {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(56.0, 28.0), Sense::hover());

    let half = rect.width() / 2.0;
    let left_rect = Rect::from_min_size(rect.min, Vec2::new(half, rect.height()));
    let right_rect = Rect::from_min_size(
        Pos2::new(rect.left() + half, rect.top()),
        Vec2::new(half, rect.height()),
    );
    let left = ui
        .interact(left_rect, ui.id().with("theme_light"), Sense::click())
        .on_hover_text("浅色");
    let right = ui
        .interact(right_rect, ui.id().with("theme_dark"), Sense::click())
        .on_hover_text("深色");

    let painter = ui.painter();
    let cy = rect.center().y;

    // 轨道
    painter.rect_filled(rect, CornerRadius::same(14), p.track);
    painter.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(1.0_f32, p.border),
        StrokeKind::Inside,
    );

    // 滑块：跟随系统时空心，显式选择时实心
    let thumb_r = rect.height() / 2.0 - 3.0;
    let thumb_x = if effective_is_dark {
        rect.right() - 3.0 - thumb_r
    } else {
        rect.left() + 3.0 + thumb_r
    };
    let thumb_c = Pos2::new(thumb_x, cy);
    painter.circle_filled(thumb_c, thumb_r, p.card);
    let thumb_stroke = if mode == ThemeMode::System {
        Stroke::new(1.0_f32, p.text_tertiary.gamma_multiply(0.55))
    } else {
        Stroke::new(1.0_f32, p.border)
    };
    painter.circle_stroke(thumb_c, thumb_r, thumb_stroke);

    // 图标。未选中侧在 hover 时提亮一档，给出可点的暗示。
    let sun_c = Pos2::new(rect.left() + 14.0, cy);
    let moon_c = Pos2::new(rect.right() - 14.0, cy);
    // 选中侧与悬停侧用主文字色，另一侧退一档——否则未选中图标在轨道上几乎看不见
    let sun_color = if !effective_is_dark || left.hovered() {
        p.text_primary
    } else {
        p.text_secondary
    };
    let moon_color = if effective_is_dark || right.hovered() {
        p.text_primary
    } else {
        p.text_secondary
    };

    // 挖洞色必须取图标正下方的底色：月亮被滑块盖住时是滑块色，落在轨道上
    // 则是轨道色。取错会在月牙内侧露出一个错色的小圈。
    let moon_bg = if effective_is_dark { p.card } else { p.track };

    draw_sun(painter, sun_c, sun_color);
    draw_moon(painter, moon_c, moon_color, moon_bg);

    if left.clicked() {
        Some(ThemeMode::Light)
    } else if right.clicked() {
        Some(ThemeMode::Dark)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols(row_w: f32) -> Columns {
        columns(Rect::from_min_size(Pos2::ZERO, Vec2::new(row_w, ROW_H)))
    }

    /// 列位在常见宽度下都必须成立：不重叠、不溢出、两根条都不被压成负宽度。
    #[test]
    fn columns_fit_common_widths() {
        // 760 无/有滚动条、620 无/有滚动条
        for row_w in [728.0_f32, 712.0, 588.0, 572.0] {
            let c = cols(row_w);
            let right = row_w;
            assert!(
                c.ip_x + IP_W < c.recv_right - 24.0,
                "row_w={row_w} 地址列压到收包列"
            );
            assert!(
                c.avg_right + BAR_GAP <= c.avg_bar.left() + 0.01,
                "row_w={row_w} 平均数字压到条"
            );
            assert!(
                c.avg_bar.right() < c.jit_bar.left() - 40.0,
                "row_w={row_w} 平均条压到抖动列"
            );
            assert!(
                (c.jit_bar.right() - (right - PAD)).abs() < 0.01,
                "row_w={row_w} 抖动条没有精确贴边：{}",
                c.jit_bar.right()
            );
            assert!(c.jit_bar.width() >= 64.0, "row_w={row_w} 条被压得太窄");
            // 两根条等宽，视觉节奏一致
            assert!((c.avg_bar.width() - c.jit_bar.width()).abs() < 0.01);
        }
    }

    #[test]
    fn columns_headers_do_not_overlap_bars() {
        let c = cols(572.0);
        // 「平均延迟」12px 约 48px 宽，右对齐到 avg_right 后不能压到条
        assert!(c.avg_right - 48.0 > c.avg_bar.left() - 56.0 - 6.0);
        // 「收包」24px 右对齐到 recv_right，不能碰地址列
        assert!(c.recv_right - 24.0 > c.ip_x + IP_W);
    }

    #[test]
    fn jitter_color_thresholds() {
        let p = crate::theme::LIGHT;
        assert_eq!(jitter_color(&p, 3.1), p.ok);
        assert_eq!(jitter_color(&p, 5.3), p.ok);
        assert_eq!(jitter_color(&p, 13.4), p.accent);
        assert_eq!(jitter_color(&p, 33.3), p.warn);
        assert_eq!(jitter_color(&p, 100.6), p.bad);
    }
}
