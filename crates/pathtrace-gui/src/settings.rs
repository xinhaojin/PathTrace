//! 设置面板：四个偏好项的编辑、校验与落盘。
//!
//! 参数以前内联在工具栏上，但「跳数」「静默」这两个词对不熟悉 traceroute 的人
//! 不成立——面板里有整行空间写解释，顺手把主题和默认协议也收进来，工具栏因此
//! 只剩「目标 · 端口 · 协议 · 开始」和右端一个齿轮。
//!
//! 持久化用极简的 `key=value`，不引 serde：整个文件就四个标量，手写解析比多一个
//! 依赖划算，发布物也仍然是单文件零依赖。

use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText, Ui};

use pathtrace_core::model::{
    parse_max_hops, parse_max_silent, Protocol, MAX_HOPS_DEFAULT, MAX_HOPS_MAX, MAX_HOPS_MIN,
    MAX_SILENT_DEFAULT, MAX_SILENT_MAX, MAX_SILENT_MIN,
};

use crate::theme::{Palette, ThemeMode};
use crate::widgets::{self, Seg, SegIcon};

/// 面板内容宽（不含 Frame 内边距）。
const PANEL_W: f32 = 360.0;
/// Frame 内边距。四周等宽，视觉上更像一张卡片。
const PAD: i8 = 18;
/// 左侧标签列固定宽。最长的「连续无应答跳数」7 个字约 91px，正好右对齐成一条竖边。
const LABEL_W: f32 = 96.0;
/// 行与行之间的间距。
const ROW_GAP: f32 = 12.0;
/// 数字框内容宽。够放两位数字加光标。
const NUM_FIELD_W: f32 = 64.0;
/// 三段控件宽：3 × 70。
const SEG_W: f32 = 210.0;

/// 四个持久化偏好项。只有值，没有输入缓冲——缓冲里有非法中间态，混进来会误写盘。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    pub max_hops: u8,
    pub max_silent: u8,
    pub proto: Protocol,
    pub theme: ThemeMode,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_hops: MAX_HOPS_DEFAULT,
            max_silent: MAX_SILENT_DEFAULT,
            proto: Protocol::Tcp,
            theme: ThemeMode::System,
        }
    }
}

/// 配置文件路径。`PATHTRACE_SETTINGS` 可覆盖，调试/截图时不必污染真实配置。
pub fn default_path() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("PATHTRACE_SETTINGS") {
        if !custom.is_empty() {
            return Some(PathBuf::from(custom));
        }
    }
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("PathTrace").join("settings.ini"))
}

pub fn render_settings(s: &Settings) -> String {
    format!(
        "# PathTrace 设置。删掉本文件即恢复默认值。\n\
         version=1\n\
         max_hops={}\n\
         max_silent={}\n\
         proto={}\n\
         theme={}\n",
        s.max_hops,
        s.max_silent,
        s.proto.as_str().to_ascii_lowercase(),
        s.theme.as_str(),
    )
}

/// 解析配置文件。缺键、坏值、未知键一律忽略（保留默认值），永不失败。
///
/// 超范围的数字会夹紧（`max_hops=999` → 64），非数字则保留默认——与界面里
/// 「失焦即夹紧回写」是同一套口径。
pub fn parse_settings(text: &str) -> Settings {
    let mut s = Settings::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "max_hops" => {
                if let Some(v) = parse_max_hops(value) {
                    s.max_hops = v;
                }
            }
            "max_silent" => {
                if let Some(v) = parse_max_silent(value) {
                    s.max_silent = v;
                }
            }
            "proto" => {
                if let Some(v) = Protocol::parse(value) {
                    s.proto = v;
                }
            }
            "theme" => {
                if let Some(v) = ThemeMode::parse(value) {
                    s.theme = v;
                }
            }
            // version 与任何未知键：忽略，向前兼容
            _ => {}
        }
    }
    s
}

impl Settings {
    /// 读取真实配置。任何 IO 错误都静默回默认，不打扰用户。
    pub fn load() -> Settings {
        default_path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Settings {
        std::fs::read_to_string(path)
            .map(|t| parse_settings(&t))
            .unwrap_or_default()
    }

    /// 写真实配置。失败静默：管理员运行 + 只读目录 + 杀软拦截都可能失败，
    /// 但丢一个偏好项不值得弹窗。
    pub fn save(&self) {
        if let Some(path) = default_path() {
            let _ = self.save_to(&path);
        }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)?;
            }
        }
        std::fs::write(path, render_settings(self))
    }
}

/// 数字输入框。`desired_width` 只是内容宽，外框还要加 margin。
pub(crate) fn num_field<'a>(buf: &'a mut String, hint: &'static str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(buf)
        .hint_text(hint)
        .desired_width(NUM_FIELD_W)
        .margin(egui::Margin::symmetric(8, 7))
        .min_size(egui::Vec2::new(NUM_FIELD_W + 16.0, 34.0))
        .horizontal_align(egui::Align::Center)
}

/// 失焦归一：能解析就夹紧写回，不能解析（空、字母、超长）保留旧值，
/// 最后把缓冲重写成规范数字——输入框里永远只显示合法值。
///
/// 幂等，没有副作用，所以按 Esc 关闭面板时补一次归一也不会出问题
/// （`should_close()` 不会触发 `lost_focus`，不补的话下次打开会看到脏值）。
pub(crate) fn sync_num_field(buf: &mut String, value: &mut u8, parse: fn(&str) -> Option<u8>) {
    if let Some(v) = parse(buf) {
        *value = v;
    }
    *buf = value.to_string();
}

/// 面板外框。圆角比卡片大一点，浮在遮罩上更像一层。
pub(crate) fn frame(p: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.card)
        .stroke(egui::Stroke::new(1.0_f32, p.border))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(PAD))
}

/// 面板的返回动作。改动本身直接写进 `&mut Settings`，这里只报"要关"和"要复位"。
#[derive(Default)]
pub(crate) struct Outcome {
    pub done: bool,
    pub reset: bool,
}

pub(crate) fn ui(
    ui: &mut Ui,
    p: &Palette,
    s: &mut Settings,
    hops_buf: &mut String,
    silent_buf: &mut String,
    running: bool,
) -> Outcome {
    let mut out = Outcome::default();
    ui.set_width(PANEL_W);

    ui.label(RichText::new("设置").size(16.0).color(p.text_primary));
    if running {
        ui.add_space(2.0);
        ui.label(
            RichText::new("追踪进行中：跳数改动从下一次追踪开始生效。")
                .size(12.0)
                .color(p.warn_text),
        );
    }
    ui.add_space(10.0);

    // 极端缩放/小窗口下说明文字可能多折一行，交给滚动兜底
    let max_h = (ui.ctx().screen_rect().height() - 160.0).max(240.0);
    egui::ScrollArea::vertical()
        .max_height(max_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            // 1. 最大跳数
            row(ui, p, "最大跳数", |ui| {
                if ui.add(num_field(hops_buf, "30")).lost_focus() {
                    sync_num_field(hops_buf, &mut s.max_hops, parse_max_hops);
                    // 归一发生在 TextEdit 绘制之后，得再要一帧才画得出来
                    ui.ctx().request_repaint();
                }
                hint(
                    ui,
                    p,
                    &format!(
                        "最多探测到第几跳（{MAX_HOPS_MIN}–{MAX_HOPS_MAX}）。公网路径通常不超过 30 跳。"
                    ),
                );
            });

            // 2. 连续无应答阈值
            row(ui, p, "连续无应答跳数", |ui| {
                if ui.add(num_field(silent_buf, "6")).lost_focus() {
                    sync_num_field(silent_buf, &mut s.max_silent, parse_max_silent);
                    ui.ctx().request_repaint();
                }
                hint(
                    ui,
                    p,
                    &format!(
                        "连续多少跳没有回包就提前结束（{MAX_SILENT_MIN}–{MAX_SILENT_MAX}）。设大了等于一路探到底。"
                    ),
                );
            });

            // 3. 默认协议
            row(ui, p, "默认协议", |ui| {
                let items = [
                    Seg {
                        label: "TCP",
                        icon: None,
                    },
                    Seg {
                        label: "UDP",
                        icon: None,
                    },
                    Seg {
                        label: "ICMP",
                        icon: None,
                    },
                ];
                let sel = proto_index(s.proto);
                if let Some(i) = widgets::segmented(ui, p, "settings_proto", &items, sel, SEG_W) {
                    s.proto = proto_at(i);
                }
                hint(ui, p, "启动时默认选中；工具栏的下拉仍可临时切换。");
            });

            // 4. 主题
            row(ui, p, "主题", |ui| {
                let items = [
                    Seg {
                        label: "跟随系统",
                        icon: None,
                    },
                    Seg {
                        label: "浅色",
                        icon: Some(SegIcon::Sun),
                    },
                    Seg {
                        label: "深色",
                        icon: Some(SegIcon::Moon),
                    },
                ];
                let sel = theme_index(s.theme);
                if let Some(i) = widgets::segmented(ui, p, "settings_theme", &items, sel, SEG_W) {
                    s.theme = theme_at(i);
                }
                hint(ui, p, "跟随系统会随 Windows 明暗自动切换。");
            });
        });

    // 分隔线 + 底部按钮
    ui.add_space(12.0);
    let y = ui.cursor().top();
    ui.painter().hline(
        ui.max_rect().x_range(),
        y,
        egui::Stroke::new(1.0_f32, p.divider),
    );
    ui.add_space(10.0);

    ui.horizontal(|ui| {
        let reset_btn = egui::Button::new(
            RichText::new("恢复默认").size(13.0).color(p.text_secondary),
        )
        .fill(Color32::TRANSPARENT)
        .stroke(egui::Stroke::NONE)
        .corner_radius(egui::CornerRadius::same(6));
        if ui.add(reset_btn).clicked() {
            out.reset = true;
        }
        ui.with_layout(
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                if ui.add(widgets::primary_button(p, "完成", p.accent)).clicked() {
                    out.done = true;
                }
            },
        );
    });

    out
}

/// 一行设置：标签列固定宽并右对齐，右侧是「控件 + 说明」。
///
/// 没用 `egui::Grid`：Grid 会把整行高度算成最高单元格，标签因此在行内垂直居中，
/// 于是标签会掉到输入框下面一截（说明文字折行越多偏得越多）。手排两列、标签顶部
/// 下移 8px，正好和右侧 34px 输入框的文字行对齐。
fn row(ui: &mut Ui, p: &Palette, label_text: &str, add_control: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::Vec2::new(LABEL_W, 0.0),
            egui::Layout::top_down(egui::Align::Max),
            |ui| {
                ui.set_min_width(LABEL_W);
                ui.add_space(8.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(label_text).size(13.0).color(p.text_secondary),
                    )
                    .selectable(false),
                );
            },
        );
        ui.vertical(|ui| add_control(ui));
    });
    ui.add_space(ROW_GAP);
}

/// 说明文字。这是「跳数 / 静默」看不懂的正解——不是 tooltip，而是常驻的整句。
fn hint(ui: &mut Ui, p: &Palette, text: &str) {
    ui.add_space(5.0);
    ui.add(
        egui::Label::new(RichText::new(text).size(12.0).color(p.text_tertiary))
            .selectable(false),
    );
}

pub(crate) fn proto_index(p: Protocol) -> usize {
    match p {
        Protocol::Tcp => 0,
        Protocol::Udp => 1,
        Protocol::Icmp => 2,
    }
}

fn proto_at(i: usize) -> Protocol {
    match i {
        1 => Protocol::Udp,
        2 => Protocol::Icmp,
        _ => Protocol::Tcp,
    }
}

fn theme_index(m: ThemeMode) -> usize {
    match m {
        ThemeMode::System => 0,
        ThemeMode::Light => 1,
        ThemeMode::Dark => 2,
    }
}

fn theme_at(i: usize) -> ThemeMode {
    match i {
        1 => ThemeMode::Light,
        2 => ThemeMode::Dark,
        _ => ThemeMode::System,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Settings {
        Settings {
            max_hops: 24,
            max_silent: 3,
            proto: Protocol::Icmp,
            theme: ThemeMode::Dark,
        }
    }

    fn temp_path(tag: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "pathtrace-settings-{}-{}.ini",
            std::process::id(),
            tag
        ));
        p
    }

    #[test]
    fn defaults_match_core() {
        let d = Settings::default();
        assert_eq!(d.max_hops, MAX_HOPS_DEFAULT);
        assert_eq!(d.max_silent, MAX_SILENT_DEFAULT);
        assert_eq!(d.proto, Protocol::Tcp);
        assert_eq!(d.theme, ThemeMode::System);
    }

    #[test]
    fn render_parse_round_trip() {
        let s = sample();
        assert_eq!(parse_settings(&render_settings(&s)), s);
    }

    #[test]
    fn out_of_range_is_clamped() {
        let s = parse_settings("max_hops=999\nmax_silent=0\n");
        assert_eq!(s.max_hops, MAX_HOPS_MAX);
        assert_eq!(s.max_silent, MAX_SILENT_MIN);
    }

    #[test]
    fn junk_values_keep_defaults() {
        let s = parse_settings("max_hops=abc\nmax_silent=\nproto=xyz\ntheme=purple\n");
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn missing_keys_keep_defaults() {
        assert_eq!(parse_settings(""), Settings::default());
        let s = parse_settings("proto=udp\n");
        assert_eq!(s.proto, Protocol::Udp);
        assert_eq!(s.max_hops, MAX_HOPS_DEFAULT);
    }

    #[test]
    fn tolerates_crlf_spaces_and_comments() {
        let s = parse_settings("  max_hops = 12 \r\n# 注释\r\ntheme = LIGHT \r\n");
        assert_eq!(s.max_hops, 12);
        assert_eq!(s.theme, ThemeMode::Light);
    }

    #[test]
    fn unknown_keys_ignored() {
        let s = parse_settings("version=1\nfoo=bar\nmax_hops=10\n");
        assert_eq!(s.max_hops, 10);
    }

    #[test]
    fn file_round_trip() {
        let path = temp_path("roundtrip");
        let s = sample();
        s.save_to(&path).expect("写入失败");
        assert_eq!(Settings::load_from(&path), s);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("version=1"));
        assert!(text.contains("proto=icmp"), "落盘写小写更好读：{text}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_default() {
        let path = temp_path("missing");
        let _ = std::fs::remove_file(&path);
        assert_eq!(Settings::load_from(&path), Settings::default());
    }

    #[test]
    fn save_creates_parent_dir() {
        let dir = std::env::temp_dir().join(format!("pathtrace-cfg-{}", std::process::id()));
        let path = dir.join("nested").join("settings.ini");
        let _ = std::fs::remove_dir_all(&dir);
        sample().save_to(&path).expect("应当自动建目录");
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn index_mapping_round_trips() {
        for p in [Protocol::Tcp, Protocol::Udp, Protocol::Icmp] {
            assert_eq!(proto_at(proto_index(p)), p);
        }
        for m in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
            assert_eq!(theme_at(theme_index(m)), m);
        }
    }

    #[test]
    fn numeric_field_clamps_and_reverts() {
        let mut v = MAX_HOPS_DEFAULT;
        let mut buf = "999".to_string();
        sync_num_field(&mut buf, &mut v, parse_max_hops);
        assert_eq!((v, buf.as_str()), (MAX_HOPS_MAX, "64"));

        // 非法输入保留旧值，并把缓冲重写成规范数字
        let mut v = 40u8;
        let mut buf = "abc".to_string();
        sync_num_field(&mut buf, &mut v, parse_max_hops);
        assert_eq!((v, buf.as_str()), (40, "40"));

        // 空输入同样保留旧值
        let mut v = 12u8;
        let mut buf = String::new();
        sync_num_field(&mut buf, &mut v, parse_max_silent);
        assert_eq!((v, buf.as_str()), (12, "12"));

        // 0 夹到最小值
        let mut v = MAX_SILENT_DEFAULT;
        let mut buf = "0".to_string();
        sync_num_field(&mut buf, &mut v, parse_max_silent);
        assert_eq!((v, buf.as_str()), (MAX_SILENT_MIN, "1"));
    }
}
