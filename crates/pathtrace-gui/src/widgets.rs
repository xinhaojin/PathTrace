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
use crate::theme::Palette;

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
/// 它是这一列最宽的元素，列间距要按它留。
const AVG_HEADER_W: f32 = 82.0;
/// 抖动数字槽宽（`100.6%` 约 40px）。
const JIT_NUM_W: f32 = 52.0;
/// 数字与条形之间的间隙。
const BAR_GAP: f32 = 6.0;
/// 平均组与抖动组之间的间隙。
const GROUP_GAP: f32 = 24.0;

/// 各列「数据」的典型宽度，只用来让表头文字居中于数据之上。
///
/// 表头用的是 12px 比例字体、数据是 13/15px 等宽字体，两者宽度没有换算关系，
/// 所以居中的基准必须取数据的宽度，而不是表头自身的宽度。等宽字体 15px 的
/// 字符宽约 9px、13px 约 7.8px（Hack 的 advance 是 0.6em）。
const HOP_TEXT_W: f32 = 12.0;
const IP_TEXT_W: f32 = 108.0;
const RECV_TEXT_W: f32 = 24.0;
/// 平均延迟数字的典型宽度：`120.7` / `25.08` 都是 5 个等宽字符。
/// 不能直接用槽宽 `NUM_W`——那按 6 字符留的，按它居中会让表头偏左半个字符。
const AVG_TEXT_W: f32 = 44.0;
const JIT_TEXT_W: f32 = 32.0;

/// 行内各列的 x 坐标。表头与数据行共用，保证严格对齐。
///
/// 数据列沿用左/右锚点（数字右对齐才便于纵向比大小），表头则额外算出一个
/// `*_center`：列名居中于该列数据之上，而不是贴着数据的某一侧。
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
    /// 表头文字的水平中心点。
    pub hop_center: f32,
    pub ip_center: f32,
    pub recv_center: f32,
    pub avg_center: f32,
    pub jit_center: f32,
}

/// 从左固定占位、让两根条平分剩余宽度，右端精确贴到 `right - PAD`。
pub fn columns(rect: Rect) -> Columns {
    let left = rect.left();
    let bar_y = rect.center().y - BAR_H / 2.0;

    let hop_x = left + 24.0;
    let ip_x = left + 56.0;
    let recv_right = ip_x + IP_W + 52.0;
    // 平均延迟列与「收包」列之间必须容得下「平均延迟 (ms)」这个表头，
    // 否则表头居中后左缘会压到「收包」。这里按表头宽度反推间隙，再留 8px 呼吸。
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
        hop_center: hop_x + HOP_TEXT_W / 2.0,
        ip_center: ip_x + IP_TEXT_W / 2.0,
        recv_center: recv_right - RECV_TEXT_W / 2.0,
        avg_center: avg_right - AVG_TEXT_W / 2.0,
        jit_center: jit_right - JIT_TEXT_W / 2.0,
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
///
/// 五个列名一律居中于各自列的数据之上：数据仍保持左/右对齐（数字右对齐才
/// 便于纵向比大小），但列名贴着某一侧时会显得整个表头向左塌，尤其是
/// 「平均延迟 (ms)」右对齐时左缘会多伸出半个词。
pub fn table_header(ui: &mut Ui, p: &Palette, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, HEADER_H), Sense::hover());
    let c = columns(rect);
    let y = rect.center().y;
    let font = FontId::proportional(12.0);
    let painter = ui.painter();

    painter.text(
        Pos2::new(c.hop_center, y),
        Align2::CENTER_CENTER,
        "HOP",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.ip_center, y),
        Align2::CENTER_CENTER,
        "地址",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.recv_center, y),
        Align2::CENTER_CENTER,
        "收包",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.avg_center, y),
        Align2::CENTER_CENTER,
        "平均延迟 (ms)",
        font.clone(),
        p.text_tertiary,
    );
    painter.text(
        Pos2::new(c.jit_center, y),
        Align2::CENTER_CENTER,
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
pub(crate) fn draw_sun(painter: &egui::Painter, c: Pos2, color: Color32) {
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
/// 图标正下方的底色：分段控件里就是 `seg_bg()` 返回的那个值。
pub(crate) fn draw_moon(painter: &egui::Painter, c: Pos2, color: Color32, cutout: Color32) {
    painter.circle_filled(c, 4.6, color);
    painter.circle_filled(c + Vec2::new(1.9, -1.5), 3.9, cutout);
}

/// 齿轮轮廓的顶点。8 齿，齿根 / 齿顶两档半径交替。
///
/// 抽成纯函数是为了能单测：几何一改（齿数、半径）测试就跟着发现。
fn gear_points(c: Pos2) -> Vec<Pos2> {
    const TEETH: usize = 8;
    // 齿根 6.2 / 齿顶 8.6：外接半径 8.6，在 20px 的图标盒里留 1.4px 余量
    const R_ROOT: f32 = 6.2;
    const R_TIP: f32 = 8.6;
    let mut pts = Vec::with_capacity(TEETH * 4);
    for i in 0..TEETH {
        let a = std::f32::consts::TAU * i as f32 / TEETH as f32;
        for (r, da) in [
            (R_ROOT, -0.28),
            (R_TIP, -0.14),
            (R_TIP, 0.14),
            (R_ROOT, 0.28),
        ] {
            pts.push(c + Vec2::angled(a + da) * r);
        }
    }
    pts
}

/// 齿轮图标：外轮廓描边 + 内孔描边。
///
/// 齿轮是凹多边形，`Shape::convex_polygon` 只对凸多边形做扇形三角化，凹处会被
/// 填平，所以走 `closed_line`。内孔也用描边而不是挖洞——按钮 hover 时底色会变，
/// 挖洞色就得跟着变，多一个容易画错的隐式依赖。
pub(crate) fn draw_gear(painter: &egui::Painter, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.3_f32, color);
    painter.add(egui::Shape::closed_line(gear_points(c), stroke));
    painter.circle_stroke(c, 2.7, stroke);
}

/// 工具栏右端的齿轮按钮（打开设置）。返回是否被点击。
pub(crate) fn settings_button(ui: &mut Ui, p: &Palette) -> bool {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
    let resp = ui
        .interact(rect, ui.id().with("settings_btn"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text("设置");
    let color = if resp.hovered() {
        ui.painter().rect_filled(rect, CornerRadius::same(8), p.track);
        p.text_primary
    } else {
        p.text_secondary
    };
    draw_gear(ui.painter(), rect.center(), color);
    resp.clicked()
}

/// 分段控件的高度。
pub(crate) const SEG_H: f32 = 30.0;

/// 分段内可选的图标。主题那两个选项借用太阳/月亮，和原来的开关图标保持同一套。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegIcon {
    Sun,
    Moon,
}

/// 分段控件的一段。
pub(crate) struct Seg<'a> {
    pub label: &'a str,
    pub icon: Option<SegIcon>,
}

/// 段的底色。选中段是 `knob`（像被托起来的一枚胶囊），未选中是轨道色。
///
/// 单独抽出来是因为 `draw_moon` 的挖洞色必须**精确**等于它，否则月牙内侧会
/// 露出一个错色的小圈。测试直接断言这两个值同源。
fn seg_bg(p: &Palette, selected: bool) -> Color32 {
    if selected {
        p.knob
    } else {
        p.track
    }
}

/// 把整条矩形均分成 `n` 段。首尾相接、互不重叠。
fn seg_rects(rect: Rect, n: usize) -> Vec<Rect> {
    let w = rect.width() / n.max(1) as f32;
    (0..n)
        .map(|i| {
            Rect::from_min_size(
                Pos2::new(rect.left() + w * i as f32, rect.top()),
                Vec2::new(w, rect.height()),
            )
        })
        .collect()
}

/// 横向分段选择器（主题、默认协议共用）。返回新选中的下标，未点击返回 `None`。
///
/// 相比两态开关的好处是能容纳第三个状态：主题的「跟随系统」以前只能在启动时
/// 生效，选了显式主题就再也回不去，除非重启。
pub(crate) fn segmented(
    ui: &mut Ui,
    p: &Palette,
    salt: &str,
    items: &[Seg<'_>],
    selected: usize,
    width: f32,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, SEG_H), Sense::hover());

    // 交互必须先全部注册完，之后才能拿 `&Painter`——`ui.painter()` 借的是 ui，
    // 中途再 `ui.interact` 会撞借用检查。
    let hits: Vec<(Rect, Response)> = seg_rects(rect, items.len())
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let resp = ui
                .interact(r, ui.id().with((salt, i)), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            (r, resp)
        })
        .collect();

    let painter = ui.painter();
    let radius = CornerRadius::same(8);
    painter.rect_filled(rect, radius, p.track);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0_f32, p.border),
        StrokeKind::Inside,
    );

    let mut clicked = None;
    for (i, (r, resp)) in hits.iter().enumerate() {
        let sel = i == selected;
        if sel {
            let pill = r.shrink(2.5);
            painter.rect_filled(pill, CornerRadius::same(6), p.knob);
            painter.rect_stroke(
                pill,
                CornerRadius::same(6),
                Stroke::new(1.0_f32, p.border),
                StrokeKind::Inside,
            );
        }
        // 未选中段靠文字色表达可点：hover 时从次要色提到主色，不额外铺底色，
        // 免得挖洞色又多一种情况
        let fg = if sel || resp.hovered() {
            p.text_primary
        } else {
            p.text_secondary
        };

        let galley = painter.layout_no_wrap(items[i].label.to_owned(), FontId::proportional(13.0), fg);
        let icon_w = if items[i].icon.is_some() { 13.0 } else { 0.0 };
        let x0 = r.center().x - (icon_w + galley.size().x) / 2.0;
        if let Some(icon) = items[i].icon {
            let ic = Pos2::new(x0 + 5.5, r.center().y);
            match icon {
                SegIcon::Sun => draw_sun(painter, ic, fg),
                SegIcon::Moon => draw_moon(painter, ic, fg, seg_bg(p, sel)),
            }
        }
        let text_pos = Pos2::new(x0 + icon_w, r.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, fg);

        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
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
            // 「平均延迟 (ms)」居中于数字槽，左缘不能压进「收包」表头
            assert!(
                c.avg_center - AVG_HEADER_W / 2.0 >= c.recv_right + 8.0,
                "row_w={row_w} 平均延迟表头与收包只隔 {}px",
                c.avg_center - AVG_HEADER_W / 2.0 - c.recv_right
            );
        }
    }

    /// 表头改居中后，五个列名之间仍然不能互相压住。
    #[test]
    fn header_centers_do_not_overlap() {
        // 半宽按各自表头文字的宽度估算：HOP 12、两个汉字 12、平均延迟 (ms) 41
        for row_w in [728.0_f32, 712.0, 588.0, 572.0] {
            let c = cols(row_w);
            assert!(
                c.hop_center + 12.0 < c.ip_center - 12.0,
                "row_w={row_w} HOP 压到地址"
            );
            assert!(
                c.ip_center + 12.0 < c.recv_center - 12.0,
                "row_w={row_w} 地址压到收包"
            );
            assert!(
                c.recv_center + 12.0 < c.avg_center - AVG_HEADER_W / 2.0,
                "row_w={row_w} 收包压到平均延迟"
            );
            assert!(
                c.avg_center + AVG_HEADER_W / 2.0 < c.jit_center - 12.0,
                "row_w={row_w} 平均延迟压到抖动"
            );
        }
    }

    /// 表头中心必须落在各自数据的中间，不能退化成贴左/贴右。
    #[test]
    fn header_centers_sit_inside_their_columns() {
        let c = cols(728.0);
        assert!((c.ip_center - (c.ip_x + IP_TEXT_W / 2.0)).abs() < 0.01);
        assert!((c.recv_center - (c.recv_right - RECV_TEXT_W / 2.0)).abs() < 0.01);
        assert!((c.avg_center - (c.avg_right - AVG_TEXT_W / 2.0)).abs() < 0.01);
        assert!((c.jit_center - (c.jit_right - JIT_TEXT_W / 2.0)).abs() < 0.01);
    }

    #[test]
    fn columns_headers_do_not_overlap_bars() {
        let c = cols(572.0);
        // 数据的数字仍右对齐在 avg_right，不会伸到条上（条起点在 avg_right + BAR_GAP）
        assert!(c.avg_right + BAR_GAP <= c.avg_bar.left() + 0.01);
        // 表头居中后左缘仍落在「收包」右缘之外
        assert!(c.avg_center - AVG_HEADER_W / 2.0 >= c.recv_right);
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

    /// 齿轮必须整体落在 20px 的图标盒内：齿数 8、半径只有齿根/齿顶两档。
    #[test]
    fn gear_fits_icon_box() {
        let c = Pos2::new(50.0, 50.0);
        let pts = gear_points(c);
        assert_eq!(pts.len(), 32, "8 齿 × 每齿 4 点");
        let mut radii: Vec<f32> = pts.iter().map(|p| (*p - c).length()).collect();
        radii.sort_by(|a, b| a.partial_cmp(b).unwrap());
        radii.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        assert_eq!(radii.len(), 2, "半径应只有两档：{radii:?}");
        assert!(radii[1] <= 9.0, "外接半径 {} 超出图标盒", radii[1]);
    }

    /// 三段必须首尾相接、等宽、不重叠，并且总宽正好等于控件宽。
    #[test]
    fn segmented_covers_width() {
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), Vec2::new(210.0, SEG_H));
        let segs = seg_rects(rect, 3);
        assert_eq!(segs.len(), 3);
        assert!((segs[0].left() - rect.left()).abs() < 0.01);
        assert!((segs[2].right() - rect.right()).abs() < 0.01);
        for w in segs.windows(2) {
            assert!((w[0].right() - w[1].left()).abs() < 0.01, "段之间有缝或重叠");
            assert!((w[0].width() - w[1].width()).abs() < 0.01);
        }
    }

    /// 点击落在第几段：按 x 均分（210/3 = 每段 70px）。
    #[test]
    fn segmented_hit_maps_to_index() {
        let rect = Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(210.0, SEG_H));
        let segs = seg_rects(rect, 3);
        let idx = |x: f32| segs.iter().position(|r| r.contains(Pos2::new(x, 10.0)));
        assert_eq!(idx(5.0), Some(0));
        assert_eq!(idx(69.0), Some(0));
        assert_eq!(idx(71.0), Some(1));
        assert_eq!(idx(130.0), Some(1));
        assert_eq!(idx(150.0), Some(2));
        assert_eq!(idx(205.0), Some(2));
    }

    /// 月牙的挖洞色必须就是该段底色，否则内侧会冒出错色小圈。
    #[test]
    fn moon_cutout_matches_segment_bg() {
        let light = crate::theme::LIGHT;
        assert_eq!(seg_bg(&light, true), light.knob);
        assert_eq!(seg_bg(&light, false), light.track);
        let dark = crate::theme::DARK;
        assert_eq!(seg_bg(&dark, true), dark.knob);
        assert_eq!(seg_bg(&dark, false), dark.track);
        // 选中段的胶囊色和轨道色必须真的不同，否则"选中"看不出来
        assert_ne!(light.knob, light.track);
        assert_ne!(dark.knob, dark.track);
    }
}
