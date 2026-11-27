//! 纯文本报告：等宽对齐，可直接贴工单或聊天窗口。

use crate::model::{HopResult, TraceConfig, TraceSummary};
use crate::portprobe::{PortTestResult, PortVerdict};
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
        "{:<28}协议：{}\n",
        target_line,
        cfg.protocol.as_str()
    ));
    out.push_str(&format!("时间：{}\n", util::now_local_string()));
    out.push_str(&format!("结果：{}\n", conclusion(cfg, summary, port)));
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

/// 一句话结论（界面底部结论条与报告共用）。
///
/// 设计原则：一行说清「端口层面发生了什么 + 断在哪」，不再加「通 / 不通」
/// 这类前缀——那是同一件事的第二次编码，且四档状态压成两档必然造出
/// 「半通」这种需要解释的词。好坏由界面上的圆点与文字颜色表达。
pub fn conclusion(cfg: &TraceConfig, summary: &TraceSummary, port: Option<&PortTestResult>) -> String {
    if summary.cancelled {
        return "已手动停止，结果不完整".to_string();
    }

    // 探满 max_hops 仍未到达：这不是「断在第 N 跳」，而是跳数预算用完了
    let hit_cap = !summary.target_reached && summary.hops.len() >= cfg.max_hops as usize;
    let break_at = if hit_cap {
        Some(format!("{} 跳内未到达", cfg.max_hops))
    } else {
        summary
            .last_responder
            .map(|(hop, _)| format!("第 {hop} 跳后中断"))
    };

    let Some(p) = port else {
        return if summary.target_reached {
            "已到达目标".to_string()
        } else {
            break_at.unwrap_or_else(|| "全程无回包".to_string())
        };
    };

    let base = p.conclusion(cfg.target, cfg.effective_port());
    match (p.verdict, break_at) {
        // 只有「无应答」才值得说断在哪；端口明明回了 RST，路径本身是通的
        (PortVerdict::Timeout | PortVerdict::Unreachable, Some(at)) => format!("{base} · {at}"),
        (PortVerdict::Timeout, None) => format!("{base}（全程无回包）"),
        _ => base,
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Protocol, TraceConfig};

    fn cfg(proto: Protocol, port: u16) -> TraceConfig {
        let mut c = TraceConfig::new("t", "15.34.97.182".parse().unwrap(), proto);
        c.port = port;
        c
    }

    fn summary(last: Option<(u8, &str)>, reached: bool, cancelled: bool) -> TraceSummary {
        TraceSummary {
            hops: Vec::new(),
            target_reached: reached,
            last_responder: last.map(|(h, a)| (h, a.parse().unwrap())),
            cancelled,
            responsive_hops: 0,
        }
    }

    fn port(verdict: PortVerdict) -> PortTestResult {
        PortTestResult {
            verdict,
            elapsed: std::time::Duration::ZERO,
            detail: String::new(),
        }
    }

    /// 只有一个应答的最小 HopResult，用于凑跳数。
    fn hop(hop: u8, addr: &str) -> crate::model::HopResult {
        crate::model::HopResult {
            hop,
            addr: Some(addr.parse().unwrap()),
            rtts: vec![Some(std::time::Duration::from_millis(10))],
            statuses: vec![crate::model::ProbeStatus::TimeExceeded],
            sent: 1,
            recv: 1,
            avg_ms: Some(10.0),
            reached_target: false,
            notes: Vec::new(),
        }
    }

    /// 探满 max_hops 仍未到达：不能说「断在第 30 跳」，那是跳数预算用完了。
    #[test]
    fn full_hop_budget_is_not_a_break() {
        let mut c = cfg(Protocol::Icmp, 0);
        c.max_hops = 2;
        let mut s = summary(Some((2, "10.0.0.2")), false, false);
        s.hops = vec![hop(1, "10.0.0.1"), hop(2, "10.0.0.2")];
        assert_eq!(conclusion(&c, &s, None), "2 跳内未到达");
    }

    /// 提前静默终止（未用满跳数）仍按「断在第 N 跳」表述。
    #[test]
    fn early_silence_is_a_break() {
        let mut c = cfg(Protocol::Icmp, 0);
        c.max_hops = 30;
        let mut s = summary(Some((2, "10.0.0.2")), false, false);
        s.hops = vec![hop(1, "10.0.0.1"), hop(2, "10.0.0.2")];
        assert_eq!(conclusion(&c, &s, None), "第 2 跳后中断");
    }

    /// 用户实际遇到的场景：端口无应答，路径断在第 5 跳。
    #[test]
    fn timeout_appends_break_hop() {
        let c = cfg(Protocol::Tcp, 13050);
        let s = summary(Some((5, "34.0.224.98")), false, false);
        let p = port(PortVerdict::Timeout);
        assert_eq!(
            conclusion(&c, &s, Some(&p)),
            "15.34.97.182:13050 无应答 · 第 5 跳后中断"
        );
    }

    #[test]
    fn timeout_without_any_reply() {
        let c = cfg(Protocol::Tcp, 13050);
        let s = summary(None, false, false);
        let p = port(PortVerdict::Timeout);
        assert_eq!(
            conclusion(&c, &s, Some(&p)),
            "15.34.97.182:13050 无应答（全程无回包）"
        );
    }

    /// 端口无应答且跳数预算用完：断点要说「30 跳内未到达」，不是「第 30 跳后中断」。
    #[test]
    fn timeout_with_full_hop_budget() {
        let mut c = cfg(Protocol::Tcp, 13050);
        c.max_hops = 2;
        let mut s = summary(Some((2, "10.0.0.2")), false, false);
        s.hops = vec![hop(1, "10.0.0.1"), hop(2, "10.0.0.2")];
        let p = port(PortVerdict::Timeout);
        assert_eq!(
            conclusion(&c, &s, Some(&p)),
            "15.34.97.182:13050 无应答 · 2 跳内未到达"
        );
    }

    #[test]
    fn unreachable_appends_break_hop() {
        let c = cfg(Protocol::Tcp, 443);
        let s = summary(Some((3, "10.0.0.2")), false, false);
        let p = port(PortVerdict::Unreachable);
        assert_eq!(
            conclusion(&c, &s, Some(&p)),
            "15.34.97.182:443 不可达 · 第 3 跳后中断"
        );
    }

    #[test]
    fn open_needs_no_path_note() {
        let c = cfg(Protocol::Tcp, 443);
        let s = summary(Some((9, "1.1.1.1")), true, false);
        let p = port(PortVerdict::Open);
        assert_eq!(conclusion(&c, &s, Some(&p)), "15.34.97.182:443 端口开放");
    }

    /// 目标可达但端口没开：直接说结果，不用「半通」这种自造词。
    #[test]
    fn refused_names_the_port_state() {
        let c = cfg(Protocol::Tcp, 80);
        let s = summary(Some((9, "1.1.1.1")), true, false);
        let p = port(PortVerdict::Refused);
        assert_eq!(conclusion(&c, &s, Some(&p)), "15.34.97.182:80 端口未开放");
    }

    #[test]
    fn icmp_reached_is_terse() {
        let c = cfg(Protocol::Icmp, 0);
        let s = summary(Some((1, "192.168.100.254")), true, false);
        assert_eq!(conclusion(&c, &s, None), "已到达目标");
    }

    #[test]
    fn icmp_interrupted() {
        let c = cfg(Protocol::Icmp, 0);
        let s = summary(Some((1, "192.168.100.254")), false, false);
        assert_eq!(conclusion(&c, &s, None), "第 1 跳后中断");
    }

    /// 连第 1 跳都没回：不能只说「无任何应答」就完事，要说明是全程没有回包。
    #[test]
    fn no_reply_at_all() {
        let c = cfg(Protocol::Icmp, 0);
        let s = summary(None, false, false);
        assert_eq!(conclusion(&c, &s, None), "全程无回包");
    }

    #[test]
    fn cancelled_wins() {
        let c = cfg(Protocol::Tcp, 443);
        let s = summary(Some((3, "1.1.1.1")), false, true);
        assert_eq!(conclusion(&c, &s, None), "已手动停止，结果不完整");
    }
}
