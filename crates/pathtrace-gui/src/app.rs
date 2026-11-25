//! PathTrace 主界面：工具栏 + 逐跳表格 + 结论条。

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Color32, RichText};

use pathtrace_core::engine::{run_trace, CancelToken};
use pathtrace_core::model::{
    parse_max_hops, parse_max_silent, HopResult, Protocol, TraceConfig, TraceEvent, TraceSummary,
    MAX_HOPS_DEFAULT, MAX_HOPS_MAX, MAX_HOPS_MIN, MAX_SILENT_DEFAULT, MAX_SILENT_MAX,
    MAX_SILENT_MIN,
};
use pathtrace_core::portprobe::{test_port, PortTestResult, PortVerdict};
use pathtrace_core::report::{conclusion, render_report};
use pathtrace_core::util;

use crate::font;
use crate::scale;
use crate::theme::{self, Palette, ThemeMode};
use crate::widgets;

/// 状态色来源，避免在绘制处散落魔数。
#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Ok,
    Warn,
    Bad,
    Info,
}

impl Tone {
    fn color(self, p: &Palette) -> Color32 {
        match self {
            Tone::Ok => p.ok_text,
            Tone::Warn => p.warn_text,
            Tone::Bad => p.bad_text,
            Tone::Info => p.text_secondary,
        }
    }
}

enum Msg {    Started(TraceConfig),
    Hop(HopResult),
    Port(PortTestResult),
    Finished(Box<TraceSummary>),
    Error(String),
}

/// 参数输入框的内容宽。`TextEdit::desired_width` 不含 margin，实际占位还要加
/// 左右各 2px（见 `num_field`），所以外框是 30。
const PARAM_FIELD_INNER_W: f32 = 26.0;

/// 参数组总宽：两对「标签 24 + 间距 8 + 输入框 30」，再加组间间距 8。
///
/// 这个数字必须精确：760px 窗口首行扣掉表单与主题开关后只剩约 146px（TCP）/
/// 140px（ICMP），组宽一旦超了就会掉行，切换协议时工具栏会上下跳。
const PARAM_GROUP_W: f32 = (24.0 + 8.0 + 30.0) * 2.0 + 8.0;

/// 窄参数输入框：两位数字够用，居中显示，高度与工具栏其它控件对齐。
fn num_field<'a>(buf: &'a mut String, hint: &'static str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(buf)
        .hint_text(hint)
        .desired_width(PARAM_FIELD_INNER_W)
        .margin(egui::Margin::symmetric(2, 7))
        .min_size(egui::Vec2::new(30.0, 34.0))
        .horizontal_align(egui::Align::Center)
}

/// 失焦归一：能解析就夹紧写回，不能解析（空、字母、超长）保留旧值，
/// 最后把缓冲重写成规范数字——输入框里永远只显示合法值。
///
/// 幂等，没有副作用，所以在禁用瞬间误触 `lost_focus` 也不会出问题。
fn sync_num_field(buf: &mut String, value: &mut u8, parse: fn(&str) -> Option<u8>) {
    if let Some(v) = parse(buf) {
        *value = v;
    }
    *buf = value.to_string();
}

/// 校验两个参数框的文本。成功返回夹紧后的值，失败返回可直接进状态栏的提示。
fn parse_params(hops: &str, silent: &str) -> Result<(u8, u8), String> {
    match (parse_max_hops(hops), parse_max_silent(silent)) {
        (Some(h), Some(s)) => Ok((h, s)),
        (None, _) => Err(format!(
            "最大跳数需为 {MAX_HOPS_MIN}–{MAX_HOPS_MAX} 之间的数字"
        )),
        (_, None) => Err(format!(
            "静默跳数需为 {MAX_SILENT_MIN}–{MAX_SILENT_MAX} 之间的数字"
        )),
    }
}

pub struct App {
    host: String,
    port: String,
    proto: Protocol,
    running: bool,
    cancel: Option<CancelToken>,
    rx: Option<Receiver<Msg>>,
    hops: Vec<HopResult>,
    summary: Option<TraceSummary>,
    port_result: Option<PortTestResult>,
    last_cfg: Option<TraceConfig>,
    error: Option<String>,
    is_admin: bool,
    copied_at: Option<Instant>,
    /// 当前主题选择（自动 / 浅色 / 深色）。
    theme_mode: ThemeMode,
    /// 已经同步给窗口装饰的主题。只用来避免每帧重复发 viewport 命令。
    applied_theme: Option<ThemeMode>,
    /// 延迟条比例尺上限（毫秒）。一次追踪内单调递增，避免条形来回缩水。
    scale_max: f32,
    /// 抖动条比例尺上限（百分比）。同样是单调递增。
    jitter_max: f32,
    /// 最大跳数：已提交的合法值。`start()`、状态栏兜底、非法输入回退都用它。
    max_hops: u8,
    /// 输入框缓冲，只在渲染与编辑时用。与 `max_hops` 在失焦和启动时同步。
    max_hops_buf: String,
    /// 连续无应答终止阈值，语义同上。
    max_silent: u8,
    max_silent_buf: String,
    #[cfg(debug_assertions)]
    auto_done: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        font::install(&cc.egui_ctx);
        theme::install(&cc.egui_ctx);

        // 调试用：PATHTRACE_THEME=light|dark|system 强制主题，方便无头截图比对
        #[cfg(debug_assertions)]
        let theme_mode = std::env::var("PATHTRACE_THEME")
            .ok()
            .and_then(|v| ThemeMode::parse(&v))
            .unwrap_or(ThemeMode::System);
        #[cfg(not(debug_assertions))]
        let theme_mode = ThemeMode::System;

        cc.egui_ctx.set_theme(theme_mode.preference());

        Self {
            host: String::new(),
            port: "443".to_string(),
            proto: Protocol::Tcp,
            running: false,
            cancel: None,
            rx: None,
            hops: Vec::new(),
            summary: None,
            port_result: None,
            last_cfg: None,
            error: None,
            is_admin: util::is_elevated(),
            copied_at: None,
            theme_mode,
            applied_theme: None,
            scale_max: 20.0,
            jitter_max: 20.0,
            max_hops: MAX_HOPS_DEFAULT,
            max_hops_buf: MAX_HOPS_DEFAULT.to_string(),
            max_silent: MAX_SILENT_DEFAULT,
            max_silent_buf: MAX_SILENT_DEFAULT.to_string(),
            #[cfg(debug_assertions)]
            auto_done: false,
        }
    }

    /// 仅调试：`PATHTRACE_AUTOTRACE="host|proto|port"` 启动即自动追踪一次。
    #[cfg(debug_assertions)]
    fn maybe_auto_run(&mut self) {
        if self.auto_done {
            return;
        }
        let Ok(spec) = std::env::var("PATHTRACE_AUTOTRACE") else {
            return;
        };
        self.auto_done = true;
        let parts: Vec<&str> = spec.split('|').map(str::trim).collect();
        self.host = parts.first().copied().unwrap_or_default().to_string();
        self.proto = parts
            .get(1)
            .and_then(|p| Protocol::parse(p))
            .unwrap_or(Protocol::Tcp);
        self.port = parts.get(2).copied().unwrap_or_default().to_string();
        if self.proto == Protocol::Tcp && self.port.is_empty() {
            self.port = "443".to_string();
        }
        self.start();
    }

    /// 仅调试：`PATHTRACE_DEMO=1` 注入一组假数据。
    ///
    /// 真实网络常常只有第 1 跳能应答，没法验证条形、抖动拖尾、无应答占位这些
    /// 渲染分支，改配色和间距时也不方便反复跑真网络。仅 debug 构建编译进去。
    #[cfg(debug_assertions)]
    fn maybe_load_demo(&mut self) {
        if std::env::var_os("PATHTRACE_DEMO").is_none() || !self.hops.is_empty() {
            return;
        }
        use pathtrace_core::model::ProbeStatus;
        use std::net::Ipv4Addr;

        let make = |hop: u8, ip: Option<&str>, rtts: [Option<f32>; 3]| -> HopResult {
            let addr = ip.map(|s| s.parse::<Ipv4Addr>().unwrap());
            let durations: Vec<Option<Duration>> = rtts
                .iter()
                .map(|r| r.map(|ms| Duration::from_secs_f32(ms / 1000.0)))
                .collect();
            let ok: Vec<f32> = rtts.iter().flatten().copied().collect();
            let statuses = rtts
                .iter()
                .map(|r| {
                    if r.is_some() {
                        ProbeStatus::TimeExceeded
                    } else {
                        ProbeStatus::Timeout
                    }
                })
                .collect();
            HopResult {
                hop,
                addr,
                rtts: durations,
                statuses,
                sent: 3,
                recv: ok.len() as u32,
                avg_ms: if ok.is_empty() {
                    None
                } else {
                    Some(ok.iter().sum::<f32>() / ok.len() as f32)
                },
                reached_target: false,
                notes: Vec::new(),
            }
        };

        self.host = "34.0.224.125".to_string();
        // 协议可覆盖：ComboBox 的宽度随文本变化（ICMP 比 TCP 宽约 6px），
        // 而工具栏首行余量只有 8–30px，折行与否必须三种协议都截一张核对。
        self.proto = std::env::var("PATHTRACE_PROTO")
            .ok()
            .and_then(|v| Protocol::parse(&v))
            .unwrap_or(Protocol::Tcp);
        self.port = if self.proto == Protocol::Icmp {
            String::new()
        } else {
            "443".to_string()
        };
        // 演示数据也当作已提权，免得文档截图里多出一条 debug 构建才有的权限提示
        self.is_admin = true;
        let mut hops = vec![
            make(1, Some("192.168.100.254"), [Some(1.8), Some(2.1), Some(2.0)]),
            make(2, Some("10.10.0.1"), [Some(4.9), Some(5.2), Some(5.3)]),
            make(3, Some("172.16.4.9"), [Some(11.2), Some(13.6), Some(12.6)]),
            make(4, Some("34.0.224.125"), [Some(28.1), Some(31.2), Some(29.4)]),
            make(5, None, [None, None, None]),
            make(6, None, [None, None, None]),
        ];
        // 默认 14 跳正好铺满窗口（无滚动条，适合截图）；调大才会触发滚动，
        // 例如 PATHTRACE_DEMO_HOPS=26 用来验证表头对齐与自动贴底。
        let total: u8 = std::env::var("PATHTRACE_DEMO_HOPS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(14)
            .clamp(1, 30);
        let answered = total.min(14);
        // 14 跳之后开始无应答：验证中断行高亮与虚线占位
        for h in 7..=total {
            let ip = format!("203.0.{}.{}", h, 10 + h);
            let base = 34.0 + f32::from(h) * 5.5;
            hops.push(if h <= answered {
                make(
                    h,
                    Some(&ip),
                    [Some(base), Some(base * 1.35), Some(base * 0.9)],
                )
            } else {
                make(h, None, [None, None, None])
            });
        }
        self.hops = hops;
        let peak = self.hops.iter().filter_map(|h| h.avg_ms).fold(0.0, f32::max);
        self.scale_max = scale::nice_ceiling(peak);
        let peak_jit = self
            .hops
            .iter()
            .filter_map(|h| h.jitter_pct())
            .fold(0.0, f32::max);
        self.jitter_max = scale::jitter_ceiling(peak_jit);
        let target: Ipv4Addr = "34.0.224.125".parse().unwrap();
        self.last_cfg = Some(TraceConfig::new("34.0.224.125", target, Protocol::Tcp));
        let last_responder = self
            .hops
            .iter()
            .rev()
            .find(|h| h.addr.is_some())
            .map(|h| (h.hop, h.addr.unwrap()));
        let responsive_hops = self.hops.iter().filter(|h| h.addr.is_some()).count();
        self.summary = Some(TraceSummary {
            hops: self.hops.clone(),
            target_reached: false,
            last_responder,
            cancelled: false,
            responsive_hops,
        });
        self.port_result = Some(PortTestResult {
            verdict: PortVerdict::Timeout,
            elapsed: Duration::from_secs(3),
            detail: "连接超时".to_string(),
        });
    }

    fn set_proto(&mut self, p: Protocol) {
        if self.running || self.proto == p {
            return;
        }
        self.proto = p;
        self.port = match p {
            Protocol::Tcp => "443".to_string(),
            Protocol::Udp | Protocol::Icmp => String::new(),
        };
    }

    /// 把两个参数框的文本提交为真值。成功时顺手把缓冲写成规范数字，
    /// 失败时返回可直接放进状态栏的中文提示。
    ///
    /// 失焦时已经归一过一次，这里只是保底：用户可能在没失焦的情况下直接点「开始」。
    fn commit_params(&mut self) -> Result<(), String> {
        let (h, s) = parse_params(&self.max_hops_buf, &self.max_silent_buf)?;
        self.max_hops = h;
        self.max_silent = s;
        self.max_hops_buf = h.to_string();
        self.max_silent_buf = s.to_string();
        Ok(())
    }

    fn start(&mut self) {
        let host = self.host.trim().to_string();
        if host.is_empty() {
            self.error = Some("请输入目标 IP 或域名".to_string());
            return;
        }
        if let Err(msg) = self.commit_params() {
            self.error = Some(msg);
            return;
        }
        let (max_hops, max_silent) = (self.max_hops, self.max_silent);
        let port_raw: u16 = self.port.trim().parse().unwrap_or(0);
        let port = if self.proto == Protocol::Icmp { 0 } else { port_raw };

        self.hops.clear();
        self.summary = None;
        self.port_result = None;
        self.error = None;
        self.copied_at = None;
        self.scale_max = 20.0;
        self.jitter_max = 20.0;
        self.running = true;

        let (tx, rx) = channel();
        self.rx = Some(rx);
        let cancel = CancelToken::new();
        self.cancel = Some(cancel.clone());
        let proto = self.proto;

        std::thread::spawn(move || {
            let target = match util::resolve_ipv4(&host) {
                Ok(ip) => ip,
                Err(e) => {
                    let _ = tx.send(Msg::Error(e.to_string()));
                    return;
                }
            };
            let mut cfg = TraceConfig::new(host, target, proto);
            if port != 0 {
                cfg.port = port;
            }
            cfg.max_hops = max_hops;
            cfg.max_consecutive_silent = max_silent;
            let _ = tx.send(Msg::Started(cfg.clone()));

            let tx_hop = tx.clone();
            let result = run_trace(&cfg, &cancel, move |ev| {
                let TraceEvent::Hop(hop) = ev;
                let _ = tx_hop.send(Msg::Hop(hop));
            });

            match result {
                Ok(summary) => {
                    if proto == Protocol::Tcp && !summary.cancelled {
                        let pr = test_port(cfg.target, cfg.effective_port(), Duration::from_secs(3));
                        let _ = tx.send(Msg::Port(pr));
                    }
                    let _ = tx.send(Msg::Finished(Box::new(summary)));
                }
                Err(e) => {
                    let _ = tx.send(Msg::Error(e.to_string()));
                }
            }
        });
    }

    fn stop(&mut self) {
        if let Some(c) = &self.cancel {
            c.cancel();
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        let mut done = false;
        let mut keep = true;
        loop {
            match rx.try_recv() {
                Ok(Msg::Started(cfg)) => self.last_cfg = Some(cfg),
                Ok(Msg::Hop(h)) => {
                    self.observe_scale(&h);
                    self.hops.push(h);
                }
                Ok(Msg::Port(p)) => self.port_result = Some(p),
                Ok(Msg::Finished(s)) => {
                    self.summary = Some(*s);
                    done = true;
                }
                Ok(Msg::Error(e)) => {
                    self.error = Some(e);
                    done = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    done = true;
                    keep = false;
                    break;
                }
            }
        }
        if done {
            self.running = false;
            self.cancel = None;
            keep = false;
        }
        if keep {
            self.rx = Some(rx);
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }

    /// 比例尺只放大不缩小：早期 2ms 的一跳不会因为后面出现 280ms 而反复变化。
    fn observe_scale(&mut self, hop: &HopResult) {
        if let Some(avg) = hop.avg_ms {
            self.scale_max = self.scale_max.max(scale::nice_ceiling(avg));
        }
        if let Some(cv) = hop.jitter_pct() {
            self.jitter_max = self.jitter_max.max(scale::jitter_ceiling(cv));
        }
    }

    /// 结论条的状态色：到达=绿，中断/端口关=橙，失败=红。
    fn tone(&self) -> Tone {
        if self.error.is_some() {
            return Tone::Bad;
        }
        let Some(s) = &self.summary else {
            return Tone::Info;
        };
        if s.cancelled {
            return Tone::Warn;
        }
        if s.target_reached {
            return Tone::Ok;
        }
        if let Some(pr) = &self.port_result {
            if pr.verdict.is_ok() {
                Tone::Ok
            } else if pr.verdict == PortVerdict::Refused {
                Tone::Warn
            } else {
                Tone::Bad
            }
        } else if s.last_responder.is_some() {
            Tone::Warn
        } else {
            Tone::Bad
        }
    }

    fn conclusion(&self) -> Option<String> {
        let cfg = self.last_cfg.as_ref()?;
        let summary = self.summary.as_ref()?;
        Some(conclusion(cfg, summary, self.port_result.as_ref()))
    }

    fn report_text(&self) -> Option<String> {
        let cfg = self.last_cfg.as_ref()?;
        let summary = self.summary.as_ref()?;
        Some(render_report(cfg, summary, self.port_result.as_ref()))
    }

    /// 把主题同步给窗口装饰（Windows 标题栏的明暗）。
    ///
    /// `ctx.set_theme` 只改 egui 内部状态；原生标题栏是 DWM 画的，不跟它走。
    /// 系统深色 + 应用浅色时，标题栏会一直黑着。这里发 viewport 命令，
    /// egui-winit 会转成 `window.set_theme(..)`，winit 再调 DWM 重画标题栏。
    fn sync_native_theme(&mut self, ctx: &egui::Context) {
        if self.applied_theme == Some(self.theme_mode) {
            return;
        }
        self.applied_theme = Some(self.theme_mode);
        let native = match self.theme_mode {
            ThemeMode::System => egui::SystemTheme::SystemDefault,
            ThemeMode::Light => egui::SystemTheme::Light,
            ThemeMode::Dark => egui::SystemTheme::Dark,
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(native));
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        let p = *theme::current(ctx);
        let mut toggle = false;
        let mut pick: Option<Protocol> = None;
        let mut submit = false;
        let mut theme_pick: Option<ThemeMode> = None;
        let running = self.running;
        let proto = self.proto;
        let mode = self.theme_mode;
        let effective_is_dark = ctx.theme() == egui::Theme::Dark;

        let frame = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin {
            left: 16,
            right: 16,
            top: 12,
            bottom: 10,
        });

        egui::TopBottomPanel::top("toolbar")
            .frame(frame)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let host = ui.add(
                        egui::TextEdit::singleline(&mut self.host)
                            .hint_text("目标 IP 或域名")
                            .desired_width(216.0)
                            .margin(egui::Margin::symmetric(10, 7)),
                    );
                    if host.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        submit = true;
                    }

                    // 端口：ICMP 探测不携带端口，用占位符避免误导
                    if proto == Protocol::Icmp {
                        let mut placeholder = String::new();
                        ui.add_enabled_ui(false, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut placeholder)
                                    .hint_text("—")
                                    .desired_width(56.0)
                                    .margin(egui::Margin::symmetric(10, 7)),
                            );
                        });
                    } else {
                        // 单行 TextEdit 收到 Enter 会主动 surrender_focus，
                        // 所以同帧 lost_focus() 为真，和上面目标框同一套判定。
                        let port = ui
                            .add_enabled_ui(!running, |ui| {
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.port)
                                        .hint_text("443")
                                        .desired_width(56.0)
                                        .margin(egui::Margin::symmetric(10, 7)),
                                )
                            })
                            .inner;
                        if port.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            submit = true;
                        }
                    }

                    egui::ComboBox::from_id_salt("protocol")
                        .width(70.0)
                        .selected_text(proto.as_str())
                        .show_ui(ui, |ui| {
                            for cand in [Protocol::Tcp, Protocol::Udp, Protocol::Icmp] {
                                if ui.selectable_label(proto == cand, cand.as_str()).clicked() {
                                    pick = Some(cand);
                                }
                            }
                        });

                    let (label, fill) = if running {
                        ("停止", p.bad)
                    } else {
                        ("开始", p.accent)
                    };
                    if ui.add(widgets::primary_button(&p, label, fill)).clicked() {
                        toggle = true;
                    }

                    // 参数组：整组不能拆行，所以放不下时主动断到下一行。
                    // `horizontal_wrapped` 会逐个 widget 判断换行，不管的话
                    // 「静默」标签和它的输入框会被拆到两行去。
                    let need = PARAM_GROUP_W + 8.0 + widgets::SWITCH_W;
                    // 必须用 available_size_before_wrap：wrapping 布局下
                    // available_width 返回的是整行宽度，判断永远为真。
                    if ui.available_size_before_wrap().x < need {
                        ui.end_row();
                    }

                    // 标签不可选中：否则 Ctrl+A 会把页面上的文字一起选中，
                    // 出现「跳数」被刷成蓝色高亮这种莫名其妙的画面。
                    ui.add(
                        egui::Label::new(RichText::new("跳数").size(12.0).color(p.text_tertiary))
                            .selectable(false),
                    )
                    .on_hover_text(format!(
                        "最大跳数 {MAX_HOPS_MIN}–{MAX_HOPS_MAX}，失焦或回车生效"
                    ));
                    let hops_field =
                        ui.add_enabled(!running, num_field(&mut self.max_hops_buf, "30"));
                    // 只认 lost_focus：单行 TextEdit 收到回车会自己 surrender_focus，
                    // 同一帧 lost_focus 已为真。这里绝不参与 submit 判定，
                    // 否则在参数框里按回车就会启动追踪。
                    if hops_field.lost_focus() {
                        sync_num_field(&mut self.max_hops_buf, &mut self.max_hops, parse_max_hops);
                        // 归一发生在 TextEdit 已经绘制之后，得再要一帧才能把
                        // 规范数字画出来，否则输入框会停在 "abc" 这种非法值上。
                        ui.ctx().request_repaint();
                    }

                    ui.add(
                        egui::Label::new(RichText::new("静默").size(12.0).color(p.text_tertiary))
                            .selectable(false),
                    )
                    .on_hover_text(format!(
                        "连续 {MAX_SILENT_MIN}–{MAX_SILENT_MAX} 跳无应答即停止"
                    ));
                    let silent_field =
                        ui.add_enabled(!running, num_field(&mut self.max_silent_buf, "6"));
                    if silent_field.lost_focus() {
                        sync_num_field(
                            &mut self.max_silent_buf,
                            &mut self.max_silent,
                            parse_max_silent,
                        );
                        ui.ctx().request_repaint();
                    }

                    // 右侧：太阳/月亮主题滑块
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if let Some(m) =
                                widgets::theme_switch(ui, &p, mode, effective_is_dark)
                            {
                                theme_pick = Some(m);
                            }
                        },
                    );
                });
            });

        if let Some(m) = theme_pick {
            self.theme_mode = m;
            ctx.set_theme(m.preference());
            // set_theme 只改 options，不会自己触发出帧
            ctx.request_repaint();
        }
        if let Some(new_proto) = pick {
            self.set_proto(new_proto);
        }
        if toggle {
            if running {
                self.stop();
            } else {
                self.start();
            }
        } else if submit && !running {
            self.start();
        }
    }

    fn status_bar(&mut self, ctx: &egui::Context) {
        let p = *theme::current(ctx);
        let conclusion = self.conclusion();
        let error = self.error.clone();
        let running = self.running;
        let hops = self.hops.len();
        let is_admin = self.is_admin;
        let proto = self.proto;
        let tone = self.tone();
        let max_hops = self
            .last_cfg
            .as_ref()
            .map(|c| c.max_hops)
            .unwrap_or(self.max_hops);
        let can_copy = self.report_text().is_some();
        let copied = self
            .copied_at
            .map(|t| t.elapsed() < Duration::from_secs(2))
            .unwrap_or(false);
        let mut copy = false;

        let frame = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin {
            left: 16,
            right: 16,
            top: 10,
            bottom: 12,
        });

        egui::TopBottomPanel::bottom("status")
            .frame(frame)
            .show(ctx, |ui| {
                let (text, color) = if let Some(err) = &error {
                    (format!("错误：{err}"), p.bad_text)
                } else if let Some(c) = &conclusion {
                    (c.clone(), tone.color(&p))
                } else if running {
                    (
                        format!("追踪中…（已完成 {hops} 跳）"),
                        p.text_secondary,
                    )
                } else {
                    (
                        "输入目标后点击「开始」".to_string(),
                        p.text_tertiary,
                    )
                };

                ui.horizontal(|ui| {
                    widgets::status_dot(ui, color);

                    // 结论比较长时要能截断。右侧按钮+meta 约需 190px，先给它留出来，
                    // 否则结论一长就把「复制结果」挤出窗口。
                    let room = (ui.available_width() - 190.0).max(120.0);
                    ui.scope(|ui| {
                        ui.set_max_width(room);
                        ui.add(
                            egui::Label::new(RichText::new(text).color(color).size(15.0))
                                .truncate(),
                        );
                    });

                    // 右侧：动作区在最右是常规做法
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            let label = if copied { "已复制" } else { "复制结果" };
                            let btn = egui::Button::new(
                                RichText::new(label)
                                    .color(if copied { p.ok_text } else { p.text_secondary })
                                    .size(12.0),
                            )
                            .min_size(egui::Vec2::new(72.0, 22.0));
                            if ui.add_enabled(can_copy, btn).clicked() {
                                copy = true;
                            }

                            if error.is_none() && conclusion.is_some() {
                                ui.label(
                                    RichText::new(format!(
                                        "{} · {}/{} 跳",
                                        proto.as_str(),
                                        hops,
                                        max_hops
                                    ))
                                    .color(p.text_tertiary)
                                    .size(12.0),
                                );
                            }
                        },
                    );
                });

                if !is_admin && proto != Protocol::Icmp {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("非管理员运行：TCP/UDP 需要管理员权限")
                            .color(p.warn_text)
                            .size(12.0),
                    );
                }
            });

        if copy {
            if let Some(text) = self.report_text() {
                ctx.copy_text(text);
                self.copied_at = Some(Instant::now());
            }
        }
        // 「已复制」两秒后要自己变回去，不能等下一次鼠标事件才重绘
        if copied {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    fn table(&mut self, ctx: &egui::Context) {
        let p = *theme::current(ctx);
        let last_responder = self
            .summary
            .as_ref()
            .and_then(|s| s.last_responder.map(|(hop, _)| hop));
        let reached = self
            .summary
            .as_ref()
            .map(|s| s.target_reached)
            .unwrap_or(false);
        let finished = self.summary.is_some();
        let scale_max = self.scale_max;
        let jitter_max = self.jitter_max;
        let running = self.running;
        let hops = &self.hops;

        let frame = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin {
            left: 16,
            right: 16,
            top: 0,
            bottom: 4,
        });

        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            // 卡片贴合内容高度：跳数少时不留一大片空洞，跳数多时由 ScrollArea 封顶。
            // 预算里扣掉卡片上下留白（4 + 6）和描边，否则最后一行的下边框会被裁掉。
            let viewport_h =
                (ui.available_height() - widgets::HEADER_H - 12.0).max(widgets::ROW_H * 2.0);
            let content_h = hops.len() as f32 * widgets::ROW_H;
            // 滚动条出现时内容区会变窄，表头必须用同一宽度，否则列会错开。
            // 这里自己判断是否需要滚动，不依赖 ScrollArea 滞后一帧的内部状态。
            let bar_w = if content_h > viewport_h {
                ui.spacing().scroll.allocated_width()
            } else {
                0.0
            };
            let row_w = (ui.available_width() - bar_w).max(240.0);

            widgets::card_frame(&p).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add_space(4.0);
                widgets::table_header(ui, &p, row_w);
                egui::ScrollArea::vertical()
                    .max_height(viewport_h)
                    .auto_shrink([false, true])
                    // 新的一跳到达时自动贴底；用户往回滚时 egui 会把
                    // scroll_stuck_to_end 置 false 自动脱离，滚回底部又重新吸附。
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        // 行自带分隔线，不要再叠 item_spacing，否则行距虚高一截
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if hops.is_empty() {
                            // 空态文案区分"还没开始"与"已经开始但第一跳还没回来"，
                            // 后者通常只有几百毫秒，但冷启动时足够让人以为界面卡住。
                            let placeholder = if running {
                                "正在探测…"
                            } else {
                                "还没有追踪结果"
                            };
                            widgets::empty_state(ui, &p, row_w, placeholder);
                        }
                        for hop in hops {
                            widgets::hop_row(
                                ui,
                                &p,
                                hop,
                                scale_max,
                                jitter_max,
                                last_responder,
                                finished,
                                reached,
                                row_w,
                            );
                        }
                    });
                ui.add_space(6.0);
            });
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        crate::shot::maybe_capture(ctx);
        #[cfg(debug_assertions)]
        self.maybe_load_demo();
        #[cfg(debug_assertions)]
        self.maybe_auto_run();

        self.poll(ctx);
        self.sync_native_theme(ctx);
        self.toolbar(ctx);
        self.status_bar(ctx);
        self.table(ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 输超范围就夹到边界，缓冲也重写成规范数字。
    #[test]
    fn sync_clamps_out_of_range() {
        let mut buf = "999".to_string();
        let mut v = 30u8;
        sync_num_field(&mut buf, &mut v, parse_max_hops);
        assert_eq!(v, MAX_HOPS_MAX, "999 应夹到上界");
        assert_eq!(buf, "64");
    }

    /// 非数字保留上一次的合法值——注意是"上一次"，不是默认值。
    #[test]
    fn sync_reverts_junk() {
        let mut buf = "abc".to_string();
        let mut v = 40u8;
        sync_num_field(&mut buf, &mut v, parse_max_hops);
        assert_eq!(v, 40, "非法输入必须保留旧值而不是回默认 30");
        assert_eq!(buf, "40");
    }

    #[test]
    fn sync_reverts_empty() {
        let mut buf = String::new();
        let mut v = 6u8;
        sync_num_field(&mut buf, &mut v, parse_max_silent);
        assert_eq!((v, buf.as_str()), (6, "6"));
    }

    #[test]
    fn sync_clamps_zero_to_min() {
        let mut buf = "0".to_string();
        let mut v = 6u8;
        sync_num_field(&mut buf, &mut v, parse_max_silent);
        assert_eq!((v, buf.as_str()), (MAX_SILENT_MIN, "1"));
    }

    #[test]
    fn commit_rejects_junk() {
        let err = parse_params("abc", "6").unwrap_err();
        assert!(err.contains("1–64"), "提示应带上范围：{err}");
        let err = parse_params("30", "abc").unwrap_err();
        assert!(err.contains("1–20"), "提示应带上范围：{err}");
        assert_eq!(parse_params(" 999 ", "100"), Ok((MAX_HOPS_MAX, MAX_SILENT_MAX)));
    }

    /// 760px 首行预算：内容宽 728 减去目标框 236、端口 76、
    /// 协议 70（最小）与开始按钮 84，再加 4 处 8px 间距。
    /// 剩下的必须装得下「间距 + 参数组 + 间距 + 主题开关」，两种 ComboBox 宽度都要过。
    #[test]
    fn param_group_fits_default_row() {
        const CONTENT_760: f32 = 728.0;
        const FIXED: f32 = 236.0 + 8.0 + 76.0 + 8.0 + 8.0 + 84.0;
        let need = 8.0 + PARAM_GROUP_W + 8.0 + widgets::SWITCH_W;
        for combo_w in [70.0_f32, 76.0] {
            let left = CONTENT_760 - FIXED - combo_w;
            assert!(
                need <= left,
                "ComboBox={combo_w} 时参数组放不下：需要 {need}，只剩 {left}"
            );
        }
    }

    /// 620px 最小窗必须折行，折行判断的阈值就用这条钉住。
    #[test]
    fn param_group_requires_break_at_min_width() {
        const CONTENT_620: f32 = 588.0;
        const FIXED: f32 = 236.0 + 8.0 + 76.0 + 8.0 + 8.0 + 84.0;
        let left = CONTENT_620 - FIXED - 70.0;
        assert!(
            8.0 + PARAM_GROUP_W + 8.0 + widgets::SWITCH_W > left,
            "620px 下应该折行，但算出来放得下（剩 {left}）"
        );
    }
}
