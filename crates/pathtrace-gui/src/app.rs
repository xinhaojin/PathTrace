//! PathTrace 主界面：工具栏 + 逐跳表格 + 结论条。

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Color32, RichText};

use pathtrace_core::engine::{run_trace, CancelToken};
use pathtrace_core::model::{
    parse_max_hops, parse_max_silent, HopResult, Protocol, TraceConfig, TraceEvent, TraceSummary,
};
use pathtrace_core::portprobe::{test_port, PortTestResult, PortVerdict};
use pathtrace_core::report::{conclusion, render_report};
use pathtrace_core::util;

use crate::font;
use crate::scale;
use crate::settings::{self, Settings};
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
    /// 延迟条比例尺上限（毫秒）。一次追踪内单调递增，避免条形来回缩水。
    scale_max: f32,
    /// 抖动条比例尺上限（百分比）。同样是单调递增。
    jitter_max: f32,
    /// 用户偏好：跳数、静默阈值、默认协议、主题。持久化到 settings.ini。
    ///
    /// 以前这四项分散在工具栏上（主题是滑块、两个数字框内联），但「跳数」
    /// 「静默」两个词对不熟悉 traceroute 的人不成立，统一收进设置面板后
    /// 才有整行空间写解释。
    settings: Settings,
    /// 当前实际生效的主题。只用来避免每帧重复 set_theme + viewport 命令。
    applied_theme: Option<ThemeMode>,
    /// 设置面板是否展开。
    settings_open: bool,
    /// 两个数字框的输入缓冲。值在 `settings` 里，缓冲只负责显示与编辑中的文本。
    hops_buf: String,
    silent_buf: String,
    #[cfg(debug_assertions)]
    auto_done: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        font::install(&cc.egui_ctx);
        theme::install(&cc.egui_ctx);

        let settings = Settings::load();
        // 调试用：PATHTRACE_THEME=light|dark|system 强制主题，方便无头截图比对
        #[cfg(debug_assertions)]
        let settings = {
            let mut s = settings;
            if let Some(m) = std::env::var("PATHTRACE_THEME")
                .ok()
                .and_then(|v| ThemeMode::parse(&v))
            {
                s.theme = m;
            }
            s
        };

        cc.egui_ctx.set_theme(settings.theme.preference());

        Self {
            host: String::new(),
            port: match settings.proto {
                Protocol::Tcp => "443".to_string(),
                Protocol::Udp | Protocol::Icmp => String::new(),
            },
            proto: settings.proto,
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
            applied_theme: None,
            scale_max: 20.0,
            jitter_max: 20.0,
            settings_open: cfg!(debug_assertions)
                && std::env::var_os("PATHTRACE_OPEN_SETTINGS").is_some(),
            hops_buf: settings.max_hops.to_string(),
            silent_buf: settings.max_silent.to_string(),
            settings,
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

    /// 设置面板改了「默认协议」时把当前选择也跟上。
    ///
    /// 不同步的话面板显示 ICMP、工具栏仍是 TCP，用户会以为设置没生效。
    /// 运行中不打断正在进行的追踪，保留到下次——面板里有一行提示说明这点。
    fn apply_settings_proto(&mut self, p: Protocol) {
        if !self.running {
            self.set_proto(p);
        }
    }

    fn start(&mut self) {
        let host = self.host.trim().to_string();
        if host.is_empty() {
            self.error = Some("请输入目标 IP 或域名".to_string());
            return;
        }
        // 值域由设置面板保证（失焦即夹紧回写），这里直接用
        let (max_hops, max_silent) = (self.settings.max_hops, self.settings.max_silent);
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

    /// 把设置里的主题同时应用到 egui 调色板与窗口装饰（Windows 标题栏明暗）。
    ///
    /// 两件事必须一起做：`ctx.set_theme` 只改 egui 内部状态，原生标题栏是 DWM
    /// 画的，不跟它走（系统深色 + 应用浅色时标题栏会一直黑着）；而只发 viewport
    /// 命令又管不到自己的调色板。
    ///
    /// 在 `update()` 开头调用、而不是在设置面板里当场改，这样一帧之内所有面板
    /// 用的是同一个调色板，不会出现"主界面还是旧色、弹层已换新色"的错位。
    fn sync_theme(&mut self, ctx: &egui::Context) {
        let mode = self.settings.theme;
        if self.applied_theme == Some(mode) {
            return;
        }
        self.applied_theme = Some(mode);
        ctx.set_theme(mode.preference());
        let native = match mode {
            ThemeMode::System => egui::SystemTheme::SystemDefault,
            ThemeMode::Light => egui::SystemTheme::Light,
            ThemeMode::Dark => egui::SystemTheme::Dark,
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(native));
    }

    /// 设置面板。改动即时生效，值一变就落盘——四个都是无副作用的偏好项，
    /// 改错再改回来即可，所以没有「确定 / 取消」。
    fn settings_panel(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let p = *theme::current(ctx);
        let running = self.running;
        let before = self.settings;

        let resp = egui::Modal::new(egui::Id::new("settings_modal"))
            .backdrop_color(Color32::from_black_alpha(120))
            .frame(settings::frame(&p))
            .show(ctx, |ui| {
                settings::ui(
                    ui,
                    &p,
                    &mut self.settings,
                    &mut self.hops_buf,
                    &mut self.silent_buf,
                    running,
                )
            });

        // should_close 内部会消费 Esc，所以只能调一次；先取它再取 inner，
        // 反过来会把 resp 部分移走，借用检查不过
        let escaped = resp.should_close();
        let out = resp.inner;

        if out.reset {
            self.settings = Settings::default();
            self.hops_buf = self.settings.max_hops.to_string();
            self.silent_buf = self.settings.max_silent.to_string();
        }
        if out.done || escaped {
            // Esc / 点遮罩不会触发 lost_focus，这里补一次归一，
            // 否则输入框里会留着 "abc" 这种非法文本，下次打开还在
            settings::sync_num_field(
                &mut self.hops_buf,
                &mut self.settings.max_hops,
                parse_max_hops,
            );
            settings::sync_num_field(
                &mut self.silent_buf,
                &mut self.settings.max_silent,
                parse_max_silent,
            );
            self.settings_open = false;
            ctx.memory_mut(|m| m.stop_text_input());
        }
        if self.settings.proto != before.proto {
            self.apply_settings_proto(self.settings.proto);
        }
        if self.settings != before {
            self.settings.save();
            // 主题的生效在下一帧开头（sync_theme），得主动要一帧
            ctx.request_repaint();
        }
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        let p = *theme::current(ctx);
        let mut toggle = false;
        let mut pick: Option<Protocol> = None;
        let mut submit = false;
        let mut open_settings = false;
        let running = self.running;
        let proto = self.proto;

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

                    // 右端：设置入口。主题、最大跳数、连续无应答阈值都收进了面板，
                    // 工具栏因此只剩「目标 · 端口 · 协议 · 开始」这组常用控件，
                    // 620px 最小窗也不会折行。
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if widgets::settings_button(ui, &p) {
                                open_settings = true;
                            }
                        },
                    );
                });
            });

        if open_settings {
            self.settings_open = true;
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
            .unwrap_or(self.settings.max_hops);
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
        self.sync_theme(ctx);
        self.toolbar(ctx);
        self.status_bar(ctx);
        self.table(ctx);
        self.settings_panel(ctx);
    }

    /// 点 X / Alt+F4 退出时的兜底。主路径是「设置一改就写盘」，这里只是把
    /// 万一没写成功的再补一次。
    ///
    /// 注意不能指望 `App::save()`：那个回调只在 `persistence` 特性下才会被调，
    /// 本 crate 为了保持零依赖没开。
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.settings.save();
    }
}

#[cfg(test)]
mod tests {
    /// 工具栏首行在最小窗口下也放得下：目标框 236、端口 76、协议 76（ICMP 最宽）、
    /// 开始按钮 84、齿轮 32，再加 4 处 8px 间距。
    #[test]
    fn toolbar_fits_min_width() {
        const FIXED: f32 = 236.0 + 76.0 + 76.0 + 84.0 + 32.0 + 4.0 * 8.0;
        // (内容宽, 至少要剩多少) —— 620 最小窗不能折行，760 下要留出右端余地
        for (content_w, min_left) in [(588.0_f32, 0.0_f32), (728.0, 150.0)] {
            let left = content_w - FIXED;
            assert!(
                left >= min_left,
                "内容宽 {content_w} 时只剩 {left}，至少要 {min_left}"
            );
        }
    }
}
