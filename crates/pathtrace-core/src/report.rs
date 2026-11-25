//! 纯文本报告：等宽对齐，可直接贴工单或聊天窗口。

use crate::model::{HopResult, TraceConfig, TraceSummary};
use crate::portprobe::PortTestResult;
use crate::util;

/// 生成完整报告文本。
pub fn render_report(
    cfg: &TraceConfig,
    summary: &TraceSummary,
    port: Option<&PortTestResult>,
) -> String {
    let mut out = String::new();
    out.push_str("PathTrace 路径追踪报告\n");

    let target_line = match cfg.protocol {
        crate::model::Protocol::Icmp => format!("目标：{}", cfg.target),
        _ => format!("目标：{}:{}", cfg.target, cfg.effective_port()),
    };
    out.push_str(&format!(
        "{:<28}{}\n",
        target_line,
        format!("协议：{}", cfg.protocol.as_str())
    ));
    out.push_str(&format!("时间：{}\n", util::now_local_string()));

    let (line1, line2) = conclusion_lines(cfg, summary, port);
    if line1 == line2 {
        out.push_str(&format!("结果：{line1}\n"));
    } else {
        out.push_str(&format!("结果：{line1}\n"));
        out.push_str(&format!("      {line2}\n"));
    }
    out.push('\n');

    out.push_str(&format!(
        "{:>3}  {:<20}  {:>7}  {}\n",
        "Hop", "IP", "Avg(ms)", "Recv"
    ));
    for hop in &summary.hops {
        out.push_str(&format_hop_line(hop));
        out.push('\n');
    }

    if summary.cancelled {
        out.push_str("\n（追踪被手动停止，结果不完整）\n");
    }

    out
}

/// 结论两行文字（界面底部结论条与报告共用）。
pub fn conclusion_lines(
    cfg: &TraceConfig,
    summary: &TraceSummary,
    port: Option<&PortTestResult>,
) -> (String, String) {
    let second = if summary.cancelled {
        "追踪已被手动停止".to_string()
    } else if summary.target_reached || port.map(|p| p.verdict.is_ok()).unwrap_or(false) {
        format!("路径已到达目标（{} 跳应答）", summary.responsive_hops)
    } else if let Some((hop, addr)) = summary.last_responder {
        format!("路径在第 {hop} 跳（{addr}）之后中断")
    } else {
        "未收到任何应答（可能被防火墙拦截）".to_string()
    };

    let first = match port {
        Some(p) => p.conclusion(cfg.target, cfg.effective_port()),
        None => second.clone(),
    };

    (first, second)
}

/// 单行跳数文本，与报告表格同一格式。
pub fn format_hop_line(hop: &HopResult) -> String {
    let ip = hop
        .addr
        .map(|a| a.to_string())
        .unwrap_or_else(|| "*".to_string());
    format!(
        "{:>3}  {:<20}  {:>7}  {}",
        hop.hop,
        ip,
        hop.avg_label(),
        hop.recv_label()
    )
}
