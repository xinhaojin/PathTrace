//! PathTrace 主界面：工具栏 + 逐跳表格 + 结论条。

use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Color32, RichText};

use pathtrace_core::engine::{run_trace, CancelToken};
use pathtrace_core::model::{HopResult, Protocol, TraceConfig, TraceEvent, TraceSummary};
use pathtrace_core::portprobe::{test_port, PortTestResult};
use pathtrace_core::report::{conclusion_lines, render_report};
use pathtrace_core::util;

use crate::font;

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Ok,
    Warn,
    Bad,
    Info,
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
    #[cfg(debug_assertions)]
    auto_done: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        font::install(&cc.egui_ctx);
        cc.egui_ctx.set_visuals(egui::Visuals::light());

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

    fn start(&mut self) {
        let host = self.host.trim().to_string();
        if host.is_empty() {
            self.error = Some("请输入目标 IP 或域名".to_string());
            return;
        }
        let port_raw: u16 = self.port.trim().parse().unwrap_or(0);
        let port = if self.proto == Protocol::Icmp { 0 } else { port_raw };

        self.hops.clear();
        self.summary = None;
        self.port_result = None;
        self.error = None;
        self.copied_at = None;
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
                Ok(Msg::Hop(h)) => self.hops.push(h),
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

    fn conclusion(&self) -> Option<(String, String)> {
        let cfg = self.last_cfg.as_ref()?;
        let summary = self.summary.as_ref()?;
        Some(conclusion_lines(cfg, summary, self.port_result.as_ref()))
    }

    fn report_text(&self) -> Option<String> {
        let cfg = self.last_cfg.as_ref()?;
        let summary = self.summary.as_ref()?;
        Some(render_report(cfg, summary, self.port_result.as_ref()))
    }

    fn toolbar(&mut self, ctx: &egui::Context) {
        let mut toggle = false;
        let mut pick: Option<Protocol> = None;
        let mut submit = false;
        let running = self.running;
        let proto = self.proto;

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label("目标 IP/域名");
                let host = ui.add_sized(
                    [206.0, 24.0],
                    egui::TextEdit::singleline(&mut self.host).hint_text("223.5.5.5 或 www.qq.com"),
                );
                if host.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }

                ui.label("端口");
                if proto == Protocol::Icmp {
                    // ICMP 探测不携带端口，用占位符避免误导
                    let mut placeholder = String::new();
                    ui.add_enabled_ui(false, |ui| {
                        ui.add_sized(
                            [52.0, 24.0],
                            egui::TextEdit::singleline(&mut placeholder).hint_text("—"),
                        );
                    });
                } else {
                    ui.add_enabled_ui(!running, |ui| {
                        ui.add_sized(
                            [52.0, 24.0],
                            egui::TextEdit::singleline(&mut self.port).hint_text("443"),
                        );
                    });
                }

                egui::ComboBox::from_id_salt("protocol")
                    .width(72.0)
                    .selected_text(proto.as_str())
                    .show_ui(ui, |ui| {
                        for p in [Protocol::Tcp, Protocol::Udp, Protocol::Icmp] {
                            if ui.selectable_label(proto == p, p.as_str()).clicked() {
                                pick = Some(p);
                            }
                        }
                    });

                let label = if running { "停止" } else { "开始" };
                if ui
                    .add_sized([72.0, 26.0], egui::Button::new(RichText::new(label).size(14.0)))
                    .clicked()
                {
                    toggle = true;
                }
            });
            ui.add_space(6.0);
        });

        if let Some(p) = pick {
            self.set_proto(p);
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
        let conclusion = self.conclusion();
        let can_copy = conclusion.is_some();
        let mut copy = false;
        let error = self.error.clone();
        let running = self.running;
        let hops = self.hops.len();
        let backend = self
            .summary
            .as_ref()
            .map(|s| s.capture_backend.clone())
            .unwrap_or_default();
        let is_admin = self.is_admin;
        let proto = self.proto;
        let copied = self
            .copied_at
            .map(|t| t.elapsed() < Duration::from_secs(2))
            .unwrap_or(false);

        // 结论配色：到达 = 绿，部分到达/未达端口 = 橙，失败 = 红
        let tone = if error.is_some() {
            Tone::Bad
        } else if let Some(s) = &self.summary {
            if s.cancelled {
                Tone::Warn
            } else if s.target_reached {
                Tone::Ok
            } else if let Some(p) = &self.port_result {
                if p.verdict.is_ok() {
                    Tone::Ok
                } else if p.verdict == pathtrace_core::portprobe::PortVerdict::Refused {
                    Tone::Warn
                } else {
                    Tone::Bad
                }
            } else if s.last_responder.is_some() {
                Tone::Warn
            } else {
                Tone::Bad
            }
        } else {
            Tone::Info
        };

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let mut lines: Vec<(String, Color32)> = Vec::new();
                if let Some(err) = &error {
                    lines.push((format!("错误：{err}"), Color32::from_rgb(180, 30, 30)));
                } else if let Some((l1, l2)) = &conclusion {
                    let color = match tone {
                        Tone::Ok => Color32::from_rgb(0, 130, 60),
                        Tone::Warn => Color32::from_rgb(200, 120, 0),
                        Tone::Bad => Color32::from_rgb(180, 30, 30),
                        Tone::Info => ui.visuals().text_color(),
                    };
                    lines.push((l1.clone(), color));
                    if l1 != l2 {
                        lines.push((l2.clone(), color));
                    }
                } else if running {
                    lines.push((format!("追踪中…（已完成 {hops} 跳）"), ui.visuals().text_color()));
                } else {
                    lines.push(("输入目标后点击「开始」".to_string(), ui.visuals().weak_text_color()));
                }

                ui.vertical(|ui| {
                    for (text, color) in lines {
                        ui.label(RichText::new(text).color(color).size(14.0));
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(can_copy, egui::Button::new("复制结果"))
                        .clicked()
                    {
                        copy = true;
                    }
                    if copied {
                        ui.label(
                            RichText::new("已复制")
                                .color(Color32::from_rgb(0, 130, 60))
                                .size(12.0),
                        );
                    }
                });
            });

            ui.add_space(2.0);
            let mut info = Vec::new();
            if !backend.is_empty() {
                info.push(format!("收包后端：{backend}"));
            }
            if !is_admin && proto != Protocol::Icmp {
                info.push("非管理员运行：TCP/UDP 需要管理员权限".to_string());
            }
            if !info.is_empty() {
                ui.label(
                    RichText::new(info.join("    "))
                        .color(ui.visuals().weak_text_color())
                        .size(11.0),
                );
            }
            ui.add_space(4.0);
        });

        if copy {
            if let Some(text) = self.report_text() {
                ctx.copy_text(text);
                self.copied_at = Some(Instant::now());
            }
        }
    }

    fn table(&mut self, ctx: &egui::Context) {
        let last_responder = self
            .summary
            .as_ref()
            .and_then(|s| s.last_responder.map(|(hop, _)| hop));
        let target_reached = self.summary.as_ref().map(|s| s.target_reached);
        let finished = self.summary.is_some();

        egui::CentralPanel::default().show(ctx, |ui| {
            let text_color = ui.visuals().text_color();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Grid::new("hops")
                        .num_columns(4)
                        .striped(true)
                        .spacing([18.0, 5.0])
                        .min_col_width(72.0)
                        .show(ui, |ui| {
                            for title in ["Hop", "IP", "Avg(ms)", "Recv"] {
                                ui.label(RichText::new(title).strong().size(13.0));
                            }
                            ui.end_row();

                            for hop in &self.hops {
                                let is_last_responder = finished
                                    && !target_reached.unwrap_or(false)
                                    && last_responder == Some(hop.hop);
                                let (color, strong) = if hop.reached_target {
                                    (Color32::from_rgb(0, 130, 60), true)
                                } else if hop.addr.is_none() {
                                    (Color32::from_gray(165), false)
                                } else if is_last_responder {
                                    (Color32::from_rgb(200, 120, 0), false)
                                } else {
                                    (text_color, false)
                                };

                                let ip = hop
                                    .addr
                                    .map(|a| a.to_string())
                                    .unwrap_or_else(|| "*".to_string());

                                let cell = |text: String| {
                                    let mut t = RichText::new(text).color(color).monospace();
                                    if strong {
                                        t = t.strong();
                                    }
                                    t
                                };

                                ui.label(cell(hop.hop.to_string()));
                                ui.label(cell(ip));
                                ui.label(cell(hop.avg_label()));
                                ui.label(cell(hop.recv_label()));
                                ui.end_row();
                            }
                        });
                });
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(debug_assertions)]
        crate::shot::maybe_capture(ctx);
        #[cfg(debug_assertions)]
        self.maybe_auto_run();

        self.poll(ctx);
        self.toolbar(ctx);
        self.status_bar(ctx);
        self.table(ctx);
    }
}
