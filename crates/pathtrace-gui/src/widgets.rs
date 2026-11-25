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
/// 空表内容区高度。取两行，卡片不至于塌成一条细边，也不会为一行字留出
/// 半屏空白——它要看起来像"一张还没有内容的表"，而不是一条孤零零的标签。
pub const EMPTY_H: f32 = ROW_H * 2.0;

/// 行右端留白。
const PAD: f32 = 20.0;
const BAR_H: f32 = 7.0;
/// 地址列宽度：15 字符 IPv4（`255.255.255.255`）等宽 15px 约 135px。
const IP_W: f32 = 140.0;
/// 平均延迟数字槽宽（`120.25` 约 54px）。
const NUM_W: f32 = 56.0;
/// 表头「平均延迟 (ms)」的估算宽度：4 个 12px 汉字 48px + 空格与 `(ms)` 约 30px。
/// 它右对齐到 `avg_right`，所以左缘要落在「收包」表头右缘之外。
const AVG_HEADER_W: f32 = 82.0;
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
    // 表头「平均延迟 (ms)」右对齐到 avg_right，其左缘 = avg_right - AVG_HEADER_W
    // 必须落在「收包」右缘之外，所以这里的间隙由表头宽度反推，另外再留 8px 呼吸。
    let avg_num_x = recv_right + (AVG_HEADER_W + 8.0 - NUM_W);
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
///
/// 所有行一视同仁——「到达目标」「最后应答跳」不覆盖这个颜色，否则读者会把
/// 橙条读成"这跳更慢"，而它其实只是"路径在这里断了"。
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
        "平均延迟 (ms)",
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

/// 空表占位：占住固定高度，文字在内容区正中。
///
/// 早先是一个左对齐的 `ui.label`，离表头只有 20px、离左边只有 4px，读起来
/// 像漏排的文字而不是空态。改成居中后，它与表头构成正常的"表头 + 空内容区"
/// 关系，左右也不再需要额外的缩进。
pub fn empty_state(ui: &mut Ui, p: &Palette, width: f32, text: &str) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, EMPTY_H), Sense::hover());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(13.0),
        p.text_tertiary,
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
            // 条色只表达延迟档位。「到达目标 / 最后应答跳」是「发生了什么」，
            // 不是「有多慢」，用行底色 + 左侧竖条 + 文字色表达就够了；一旦让状态
            // 覆盖条色，就会出现「橙条比蓝条短」这种颜色与长度互相打架的读法。
            bar_fill(painter, c.avg_bar, scale::frac(avg, rtt_scale), rtt_color(p, avg));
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
/// 图标正下方的底色：画在轨道上传 `p.track`，画在滑块上传滑块填充色。
fn draw_moon(painter: &egui::Painter, c: Pos2, color: Color32, cutout: Color32) {
    painter.circle_filled(c, 4.6, color);
    painter.circle_filled(c + Vec2::new(1.9, -1.5), 3.9, cutout);
}

/// 主题开关的视觉尺寸。
///
/// 宽度对外可见：工具栏要在折行前判断「参数组 + 开关」是否放得下。
pub(crate) const SWITCH_W: f32 = 60.0;
const SWITCH_H: f32 = 30.0;
/// 滑块与轨道内缘的留白。
const SWITCH_INSET: f32 = 3.0;
/// 滑块半径。60×30 的轨道行程因此是 60 - 2×3 - 2×12 = 30px。
const SWITCH_R: f32 = (SWITCH_H - SWITCH_INSET * 2.0) / 2.0;

/// 滑块圆心 x。`t = 0` 贴左（浅色），`t = 1` 贴右（深色）。
fn thumb_x(rect: Rect, t: f32) -> f32 {
    let x0 = rect.left() + SWITCH_INSET + SWITCH_R;
    let x1 = rect.right() - SWITCH_INSET - SWITCH_R;
    x0 + (x1 - x0) * t.clamp(0.0, 1.0)
}

/// 太阳/月亮双态主题开关。返回用户点击的目标模式，未点击返回 `None`。
///
/// 整条是一个命中区（再外扩 4px），点哪里都翻到另一侧——只有两个状态，
/// 分左右两个半区反而会出现"点已选中的那侧没反应"。滑块位置跟
/// `effective_is_dark`（当前实际生效的主题）走，200ms 缓动滑过去，动画途中
/// 再点一下会平滑折返。`mode` 为 `System` 时滑块画成空心的，用形状本身
/// 告诉用户"颜色是跟着系统走的"。
pub fn theme_switch(
    ui: &mut Ui,
    p: &Palette,
    mode: ThemeMode,
    effective_is_dark: bool,
) -> Option<ThemeMode> {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(SWITCH_W, SWITCH_H), Sense::hover());

    // 视觉尺寸不变，命中区向外扩 4px。动画进行中 egui 会自己 request_repaint。
    let hit = ui
        .interact(
            rect.expand(4.0),
            ui.id().with("theme_switch"),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if effective_is_dark {
            "切换到浅色"
        } else {
            "切换到深色"
        });
    let t = ui.ctx().animate_bool_with_time_and_easing(
        ui.id().with("theme_slide"),
        effective_is_dark,
        0.20,
        egui::emath::easing::cubic_out,
    );

    let painter = ui.painter();
    let cy = rect.center().y;
    let radius = CornerRadius::same(15);
    let thumb_c = Pos2::new(thumb_x(rect, t), cy);
    // 跟随系统时滑块是空心的，它脚下的底色就是轨道色
    let thumb_bg = if mode == ThemeMode::System {
        p.track
    } else {
        p.knob
    };

    // 1. 轨道
    painter.rect_filled(rect, radius, p.track);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(
            1.0_f32,
            if hit.hovered() {
                p.text_tertiary.gamma_multiply(0.8)
            } else {
                p.border
            },
        ),
        StrokeKind::Inside,
    );

    // 2. 两端图标常驻弱色，提示"这个开关有两档"。它们在滑块下面一层，
    //    被盖住就看不见了，所以这里不必判断"图标底下压着什么颜色"。
    let sun_c = Pos2::new(rect.left() + SWITCH_INSET + SWITCH_R, cy);
    let moon_c = Pos2::new(rect.right() - SWITCH_INSET - SWITCH_R, cy);
    let dim = p.text_tertiary;
    draw_sun(painter, sun_c, dim);
    draw_moon(painter, moon_c, dim, p.track);

    // 3. 滑块：显式选择时实心，跟随系统时空心。必须画在图标之上——不透明
    //    且最后落笔，滑过哪端就盖住哪端（旧实现靠"猜脚下底色"来挖月牙，
    //    滑块一动就会在途中闪出一个错色的圈）。
    if mode != ThemeMode::System {
        painter.circle_filled(thumb_c, SWITCH_R, p.knob);
    }
    painter.circle_stroke(
        thumb_c,
        SWITCH_R,
        Stroke::new(
            1.0_f32,
            if mode == ThemeMode::System || hit.hovered() {
                p.text_tertiary.gamma_multiply(0.7)
            } else {
                p.border
            },
        ),
    );

    // 4. 滑块上的主动图标，跟着滑块一起滑
    if effective_is_dark {
        draw_moon(painter, thumb_c, p.text_primary, thumb_bg);
    } else {
        draw_sun(painter, thumb_c, p.text_primary);
    }

    if hit.clicked() {
        Some(if effective_is_dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        })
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
            // 「平均延迟 (ms)」右对齐到 avg_right，左缘不能压进「收包」表头
            assert!(
                c.avg_right - AVG_HEADER_W >= c.recv_right + 8.0,
                "row_w={row_w} 平均延迟表头与收包只隔 {}px",
                c.avg_right - AVG_HEADER_W - c.recv_right
            );
        }
    }

    #[test]
    fn columns_headers_do_not_overlap_bars() {
        let c = cols(572.0);
        // 表头右对齐在 avg_right，不可能伸到条上（条起点本来就在 avg_right + BAR_GAP）
        assert!(c.avg_right + BAR_GAP <= c.avg_bar.left() + 0.01);
        // 表头左缘落在「收包」右缘之外
        assert!(c.avg_right - AVG_HEADER_W >= c.recv_right);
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

    #[test]
    fn rtt_color_thresholds() {
        let p = crate::theme::LIGHT;
        assert_eq!(rtt_color(&p, 9.9), p.ok);
        assert_eq!(rtt_color(&p, 10.0), p.accent);
        assert_eq!(rtt_color(&p, 49.9), p.accent);
        assert_eq!(rtt_color(&p, 50.0), p.warn);
        assert_eq!(rtt_color(&p, 149.9), p.warn);
        assert_eq!(rtt_color(&p, 150.0), p.bad);
    }

    /// 滑块必须始终整个落在轨道内，且两端各留 `SWITCH_INSET`。
    #[test]
    fn thumb_travels_inside_track() {
        let rect = Rect::from_min_size(Pos2::new(100.0, 40.0), Vec2::new(SWITCH_W, SWITCH_H));
        let left = thumb_x(rect, 0.0);
        let right = thumb_x(rect, 1.0);
        assert!((left - (rect.left() + SWITCH_INSET + SWITCH_R)).abs() < 0.01);
        assert!((right - (rect.right() - SWITCH_INSET - SWITCH_R)).abs() < 0.01);
        // 行程 30px，滑块两端都不越界
        assert!((right - left - 30.0).abs() < 0.01, "行程 {}", right - left);
        assert!(left - SWITCH_R > rect.left());
        assert!(right + SWITCH_R < rect.right());
        // 单调，且越界输入被夹住
        assert!(thumb_x(rect, 0.5) > left && thumb_x(rect, 0.5) < right);
        assert!((thumb_x(rect, -1.0) - left).abs() < 0.01);
        assert!((thumb_x(rect, 2.0) - right).abs() < 0.01);
    }
}
