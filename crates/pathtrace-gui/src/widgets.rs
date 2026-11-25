//! 自绘控件：卡片、主按钮、表格行、延迟条。
//!
//! 表格之所以不用 `egui::Grid`：Grid 按内容宽度分配列，右侧永远留一大片空白，
//! 也没法把延迟条拉到行尾。这里直接按行矩形手绘，列位由 `columns()` 统一算。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2,
};

use pathtrace_core::model::HopResult;

use crate::scale;
use crate::theme::Palette;

/// 行高（15px 正文 + 上下留白）。
pub const ROW_H: f32 = 36.0;
/// 表头高度。
pub const HEADER_H: f32 = 32.0;

const PAD: f32 = 20.0;
const BAR_H: f32 = 7.0;

/// 行内各列的 x 坐标。表头与数据行共用，保证严格对齐。
pub struct Columns {
    pub hop_x: f32,
    pub ip_x: f32,
    /// 平均值的右边界（数字右对齐）。
    pub avg_right: f32,
    /// 收包计数的右边界。
    pub recv_right: f32,
    pub bar_x: f32,
    pub bar_w: f32,
}

pub fn columns(rect: Rect) -> Columns {
    let bar_w = (rect.width() * 0.32).clamp(110.0, 220.0);
    let bar_x = rect.right() - PAD - bar_w;
    Columns {
        hop_x: rect.left() + 24.0,
        ip_x: rect.left() + 80.0,
        avg_right: bar_x - 86.0,
        recv_right: bar_x - 20.0,
        bar_x,
        bar_w,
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

/// 三次探测的最小/最大值（毫秒）。用于画抖动拖尾。
fn probe_range(hop: &HopResult) -> Option<(f32, f32)> {
    let mut it = hop
        .rtts
        .iter()
        .flatten()
        .map(|d| d.as_secs_f32() * 1000.0);
    let first = it.next()?;
    Some(it.fold((first, first), |(lo, hi), v| (lo.min(v), hi.max(v))))
}

/// 延迟条颜色：按绝对阈值取色，跨次追踪可比，与比例尺无关。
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

/// 表头。`width` 由调用方给定，必须与数据行宽度一致——右侧滚动条出现时
/// 内容区会变窄，若这里用 `available_width()` 就会和数据行错开。
pub fn table_header(ui: &mut Ui, p: &Palette, scale_max: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), Sense::hover());
    let c = columns(rect);
    let y = rect.center().y;
    let font = FontId::proportional(12.0);

    ui.painter()
        .text(Pos2::new(c.hop_x, y), Align2::LEFT_CENTER, "HOP", font.clone(), p.text_tertiary);
    ui.painter()
        .text(Pos2::new(c.ip_x, y), Align2::LEFT_CENTER, "地址", font.clone(), p.text_tertiary);
    ui.painter()
        .text(Pos2::new(c.avg_right, y), Align2::RIGHT_CENTER, "平均", font.clone(), p.text_tertiary);
    ui.painter()
        .text(Pos2::new(c.recv_right, y), Align2::RIGHT_CENTER, "收包", font.clone(), p.text_tertiary);
    // 把比例尺写在表头上，读者才知道条长是在比「量级」而不是线性比例
    ui.painter().text(
        Pos2::new(c.bar_x, y),
        Align2::LEFT_CENTER,
        format!("延迟 · 0–{:.0}ms √", scale_max),
        font,
        p.text_tertiary,
    );

    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + PAD, rect.bottom()),
            Pos2::new(rect.right() - PAD, rect.bottom()),
        ],
        Stroke::new(1.0_f32, p.border),
    );
}

/// 画一行跳数，返回该行的交互响应。`width` 与表头保持一致。
pub fn hop_row(
    ui: &mut Ui,
    p: &Palette,
    hop: &HopResult,
    scale_max: f32,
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
        Some(addr) => {
            painter.text(
                Pos2::new(c.ip_x, cy),
                Align2::LEFT_CENTER,
                addr.to_string(),
                f_num.clone(),
                text_main,
            )
        }
        None => painter.text(
            Pos2::new(c.ip_x, cy),
            Align2::LEFT_CENTER,
            "无应答",
            f_txt,
            p.text_tertiary,
        ),
    };

    // 平均 RTT
    let avg_label = hop
        .avg_ms
        .map(|v| format!("{v:.2}"))
        .unwrap_or_else(|| "—".to_string());
    painter.text(
        Pos2::new(c.avg_right, cy),
        Align2::RIGHT_CENTER,
        avg_label,
        f_num.clone(),
        text_main,
    );

    // 收包计数
    painter.text(
        Pos2::new(c.recv_right, cy),
        Align2::RIGHT_CENTER,
        hop.recv_label(),
        f_small,
        text_dim,
    );

    // 延迟条
    let bar_y = cy - BAR_H / 2.0;
    match hop.avg_ms {
        Some(avg) => {
            let color = match state {
                RowState::Reached => p.ok,
                RowState::LastResponder => p.warn,
                _ => rtt_color(p, avg),
            };
            let avg_w = (c.bar_w * scale::frac(avg, scale_max)).max(4.0);
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(c.bar_x, bar_y), Vec2::new(avg_w, BAR_H)),
                CornerRadius::same(4),
                color,
            );
            // 抖动拖尾：平均值之后到三次最大值之间
            if let Some((_lo, hi)) = probe_range(hop) {
                let max_w = c.bar_w * scale::frac(hi, scale_max);
                if max_w > avg_w + 1.5 {
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(c.bar_x + avg_w, bar_y),
                            Vec2::new(max_w - avg_w, BAR_H),
                        ),
                        CornerRadius::same(4),
                        color.gamma_multiply(0.28),
                    );
                }
            }
        }
        None => {
            // 无应答：画一条虚线占位，避免右侧整块空掉
            let dash = p.text_tertiary.gamma_multiply(0.55);
            let mut x = c.bar_x;
            while x < c.bar_x + c.bar_w {
                let x2 = (x + 4.0).min(c.bar_x + c.bar_w);
                painter.line_segment(
                    [Pos2::new(x, cy), Pos2::new(x2, cy)],
                    Stroke::new(1.5_f32, dash),
                );
                x += 9.0;
            }
        }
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
    ui.painter()
        .circle_filled(rect.center(), 4.0, color);
}
