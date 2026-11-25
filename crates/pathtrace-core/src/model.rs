use std::net::Ipv4Addr;
use std::time::Duration;

/// 抖动计算时用作分母地板的平均 RTT（ms）。
///
/// 1ms 量级的链路上，0.3ms 的固有测量噪声除以 1ms 会得出 15% 的"抖动"，
/// 实际上这个波动完全无感。把分母抬到 5ms 可压掉这段噪声，同时不影响
/// 任何真实的中高延迟链路。
pub const JITTER_FLOOR_MS: f32 = 5.0;

/// 最大跳数的取值范围。
///
/// 字段类型是 `u8`，物理上限 255，但界面按 64 收口：公网路径极少超过 30 跳，
/// 64 已经覆盖异常路由；再放宽只会让误输一个数字的人等上几分钟（255 × 1.2s）。
/// 范围本身是 `TraceConfig` 字段的语义约束，所以放在 core，GUI 与 CLI 共用同一套。
pub const MAX_HOPS_MIN: u8 = 1;
pub const MAX_HOPS_MAX: u8 = 64;
pub const MAX_HOPS_DEFAULT: u8 = 30;

/// 连续无应答终止阈值的取值范围。
///
/// 语义是「连续 N 跳没人应答就停」，所以最小 1；超过 20 基本等于永不提前终止，
/// 那样黑洞路径要一路探到 max_hops，反而失去了这条捷径的意义。
pub const MAX_SILENT_MIN: u8 = 1;
pub const MAX_SILENT_MAX: u8 = 20;
pub const MAX_SILENT_DEFAULT: u8 = 6;

pub fn clamp_max_hops(v: u32) -> u8 {
    v.clamp(MAX_HOPS_MIN as u32, MAX_HOPS_MAX as u32) as u8
}

pub fn clamp_max_silent(v: u32) -> u8 {
    v.clamp(MAX_SILENT_MIN as u32, MAX_SILENT_MAX as u32) as u8
}

/// 解析用户输入或命令行数字：纯数字则夹紧到合法范围，非数字返回 `None`
/// （调用方据此保留上一个合法值）。超出 `u32` 的长数字也返回 `None`。
pub fn parse_max_hops(s: &str) -> Option<u8> {
    s.trim().parse::<u32>().ok().map(clamp_max_hops)
}

pub fn parse_max_silent(s: &str) -> Option<u8> {
    s.trim().parse::<u32>().ok().map(clamp_max_silent)
}

/// 探测协议。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Protocol {
    Tcp,
    Udp,
    Icmp,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::Tcp => "TCP",
            Protocol::Udp => "UDP",
            Protocol::Icmp => "ICMP",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tcp" => Some(Protocol::Tcp),
            "udp" => Some(Protocol::Udp),
            "icmp" | "ping" => Some(Protocol::Icmp),
            _ => None,
        }
    }

    /// 该协议是否需要原始套接字（管理员权限）。
    pub fn needs_raw_socket(self) -> bool {
        !matches!(self, Protocol::Icmp)
    }
}

/// 一次追踪的参数。
#[derive(Clone, Debug)]
pub struct TraceConfig {
    /// 用户原始输入（用于显示）。
    pub host: String,
    /// 解析后的目标 IPv4 地址。
    pub target: Ipv4Addr,
    pub protocol: Protocol,
    /// TCP/UDP 目的端口；ICMP 忽略。
    pub port: u16,
    pub max_hops: u8,
    pub probes_per_hop: u8,
    /// 单跳探测的等待上限。
    pub probe_timeout: Duration,
    /// 连续多少跳无应答后提前终止（避免在黑洞路径上耗尽最大跳数）。
    pub max_consecutive_silent: u8,
}

impl TraceConfig {
    pub fn new(host: impl Into<String>, target: Ipv4Addr, protocol: Protocol) -> Self {
        let port = match protocol {
            Protocol::Tcp => 443,
            Protocol::Udp => 0,
            Protocol::Icmp => 0,
        };
        Self {
            host: host.into(),
            target,
            protocol,
            port,
            max_hops: MAX_HOPS_DEFAULT,
            probes_per_hop: 3,
            probe_timeout: match protocol {
                Protocol::Tcp => Duration::from_millis(1200),
                _ => Duration::from_millis(1500),
            },
            max_consecutive_silent: MAX_SILENT_DEFAULT,
        }
    }

    pub fn target_label(&self) -> String {
        match self.protocol {
            Protocol::Icmp => self.target.to_string(),
            _ => format!("{}:{}", self.target, self.effective_port()),
        }
    }

    /// UDP 未指定端口时按 classic traceroute 规则编码；TCP 默认 443。
    pub fn effective_port(&self) -> u16 {
        match self.protocol {
            Protocol::Tcp => {
                if self.port == 0 {
                    443
                } else {
                    self.port
                }
            }
            Protocol::Udp => {
                if self.port == 0 {
                    33434
                } else {
                    self.port
                }
            }
            Protocol::Icmp => 0,
        }
    }
}

/// 单个探测的结果类别。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProbeStatus {
    /// ICMP Echo Reply：目标已到达。
    EchoReply,
    /// ICMP Time Exceeded：中间路由回应。
    TimeExceeded,
    /// TCP 三次握手成功：目标已到达。
    Connected,
    /// 目标明确拒绝（TCP RST / UDP 端口不可达）：目标已到达。
    Refused,
    /// 网络/主机/协议不可达。
    Unreachable,
    /// 无任何应答。
    Timeout,
    /// 被用户取消。
    Cancelled,
}

impl ProbeStatus {
    /// 该状态是否意味着探测已经抵达目标本身。
    pub fn is_target_reply(self) -> bool {
        matches!(
            self,
            ProbeStatus::EchoReply | ProbeStatus::Connected | ProbeStatus::Refused
        )
    }

    /// 该状态是否收到了来自网络的应答（用于 Recv 计数）。
    pub fn has_reply(self) -> bool {
        !matches!(self, ProbeStatus::Timeout | ProbeStatus::Cancelled)
    }
}

/// 单个探测的完整结果。
#[derive(Clone, Debug)]
pub struct ProbeResult {
    pub hop: u8,
    pub index: u8,
    pub from: Option<Ipv4Addr>,
    pub status: ProbeStatus,
    pub rtt: Option<Duration>,
    pub note: Option<String>,
}

impl ProbeResult {
    pub fn new(hop: u8, index: u8) -> Self {
        Self {
            hop,
            index,
            from: None,
            status: ProbeStatus::Timeout,
            rtt: None,
            note: None,
        }
    }
}

/// 一跳的汇总结果（对应界面上的一行）。
#[derive(Clone, Debug)]
pub struct HopResult {
    pub hop: u8,
    pub addr: Option<Ipv4Addr>,
    pub rtts: Vec<Option<Duration>>,
    pub statuses: Vec<ProbeStatus>,
    pub sent: u32,
    pub recv: u32,
    pub avg_ms: Option<f32>,
    /// 该跳即为目标主机。
    pub reached_target: bool,
    /// 每个探测的诊断信息（错误原因等），用于 CLI/日志排查。
    pub notes: Vec<Option<String>>,
}

impl HopResult {
    pub fn recv_label(&self) -> String {
        format!("{}/{}", self.recv, self.sent)
    }

    pub fn avg_label(&self) -> String {
        match self.avg_ms {
            Some(v) => format!("{:.2}", v),
            None => "*".to_string(),
        }
    }

    /// 相对抖动：RTT 的样本标准差 / max(平均值, [`JITTER_FLOOR_MS`])，单位 %。
    ///
    /// 用变异系数而不是方差，是因为方差单位是 ms²，无法解读；也不用极差，
    /// 因为三次探测里一个离群值就能把它带偏，而且极差随延迟放大——跨洋跳
    /// 差 10ms 属正常，局域网跳差 10ms 已是异常，两者不该用同一个标尺。
    ///
    /// 分母设 5ms 地板：局域网 1ms 量级的测量噪声若直接做分母，0.3ms 的
    /// 正常浮动会被算成 15%，全是红色就失去意义了。
    ///
    /// 有效样本不足 2 个、或均值为 0 时返回 `None`。
    pub fn jitter_pct(&self) -> Option<f32> {
        let vals: Vec<f64> = self
            .rtts
            .iter()
            .flatten()
            .map(|d| d.as_secs_f64() * 1000.0)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .collect();

        let n = vals.len();
        if n < 2 {
            return None;
        }

        let nf = n as f64;
        let sum: f64 = vals.iter().sum();
        let mean = sum / nf;
        if mean <= 0.0 {
            return None;
        }

        // 样本方差（贝塞尔校正，n−1）。max(0.0) 兜住浮点抵消产生的负值。
        let sumsq: f64 = vals.iter().map(|v| v * v).sum();
        let var = ((sumsq - sum * sum / nf) / (nf - 1.0)).max(0.0);
        let sd = var.sqrt();

        let denom = mean.max(f64::from(JITTER_FLOOR_MS));
        let cv = sd / denom * 100.0;
        cv.is_finite().then_some(cv as f32)
    }

    /// 抖动列显示文案：有效样本不足时显示 `—`。
    pub fn jitter_label(&self) -> String {
        match self.jitter_pct() {
            Some(v) => format!("{v:.1}%"),
            None => "—".to_string(),
        }
    }
}

/// 一次追踪的最终结论。
#[derive(Clone, Debug)]
pub struct TraceSummary {
    pub hops: Vec<HopResult>,
    pub target_reached: bool,
    /// 最后一个有应答的跳 (ttl, addr)。
    pub last_responder: Option<(u8, Ipv4Addr)>,
    pub cancelled: bool,
    pub responsive_hops: usize,
}

/// 追踪过程中回传的事件。
#[derive(Clone, Debug)]
pub enum TraceEvent {
    /// 一跳完成（界面刷新一行）。
    Hop(HopResult),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 按毫秒构造一跳，`None` 表示该次探测超时。
    fn hop(rtts: &[Option<f64>]) -> HopResult {
        let rtts: Vec<Option<Duration>> = rtts
            .iter()
            .map(|v| v.map(|ms| Duration::from_secs_f64(ms / 1000.0)))
            .collect();
        let recv = rtts.iter().filter(|r| r.is_some()).count() as u32;
        HopResult {
            hop: 1,
            addr: None,
            sent: rtts.len() as u32,
            rtts,
            statuses: Vec::new(),
            recv,
            avg_ms: None,
            reached_target: false,
            notes: Vec::new(),
        }
    }

    fn assert_cv(rtts: &[Option<f64>], want: f32) {
        let got = hop(rtts).jitter_pct().expect("应能算出抖动值");
        assert!(
            (got - want).abs() < 0.05,
            "{rtts:?} 得到 {got:.2}%，期望 {want:.2}%"
        );
    }

    #[test]
    fn jitter_zero_for_three_identical() {
        assert_cv(&[Some(10.0), Some(10.0), Some(10.0)], 0.0);
    }

    #[test]
    fn jitter_two_samples() {
        // 均值 15，样本标准差 7.071 → 47.14%
        assert_cv(&[Some(10.0), Some(20.0)], 47.14);
    }

    #[test]
    fn jitter_three_samples() {
        // 均值 13.33，样本标准差 5.774 → 43.30%
        assert_cv(&[Some(10.0), Some(10.0), Some(20.0)], 43.30);
    }

    #[test]
    fn jitter_floors_denominator_on_low_rtt() {
        // 均值 1.03、标准差 0.153：不设地板会算成 14.8%（一片红），
        // 除以 5ms 地板后是 3.06%，符合"这条链路很稳"的实际观感。
        assert_cv(&[Some(1.0), Some(1.2), Some(0.9)], 3.06);
    }

    #[test]
    fn jitter_severe() {
        assert_cv(&[Some(30.0), Some(180.0), Some(40.0)], 100.64);
    }

    #[test]
    fn jitter_needs_two_samples() {
        assert_eq!(hop(&[Some(10.0)]).jitter_pct(), None);
    }

    #[test]
    fn jitter_ignores_timeouts() {
        // 只有 1 个有效样本 → 无法定义抖动，即使 sent 是 3
        assert_eq!(hop(&[Some(10.0), None, None]).jitter_pct(), None);
    }

    #[test]
    fn jitter_all_timeouts_is_none() {
        assert_eq!(hop(&[None, None, None]).jitter_pct(), None);
    }

    #[test]
    fn jitter_zero_mean_is_none() {
        assert_eq!(hop(&[Some(0.0), Some(0.0)]).jitter_pct(), None);
    }

    #[test]
    fn jitter_label_formats() {
        assert_eq!(hop(&[Some(10.0), Some(12.0), Some(14.0)]).jitter_label(), "16.7%");
        assert_eq!(hop(&[Some(10.0), None, None]).jitter_label(), "—");
    }

    #[test]
    fn clamp_max_hops_bounds() {
        for (raw, want) in [
            (0, 1),
            (1, 1),
            (30, 30),
            (64, 64),
            (65, 64),
            (999, 64),
            (u32::MAX, 64),
        ] {
            assert_eq!(clamp_max_hops(raw), want, "clamp_max_hops({raw})");
        }
    }

    #[test]
    fn clamp_max_silent_bounds() {
        for (raw, want) in [(0, 1), (1, 1), (6, 6), (20, 20), (21, 20), (999, 20)] {
            assert_eq!(clamp_max_silent(raw), want, "clamp_max_silent({raw})");
        }
    }

    /// 输入框里敲什么都要有个确定的结果：数字就夹紧，其余交给调用方回退旧值。
    #[test]
    fn parse_max_hops_accepts_and_clamps() {
        for (raw, want) in [
            ("30", 30),
            (" 30 ", 30),
            ("0", 1),
            ("64", 64),
            ("999", 64),
        ] {
            assert_eq!(parse_max_hops(raw), Some(want), "parse_max_hops({raw:?})");
        }
    }

    #[test]
    fn parse_max_hops_rejects_junk() {
        for raw in ["", "  ", "abc", "12.5", "-1", "1e3"] {
            assert_eq!(parse_max_hops(raw), None, "parse_max_hops({raw:?}) 应拒绝");
        }
    }

    #[test]
    fn parse_max_silent_accepts_and_clamps() {
        for (raw, want) in [("6", 6), ("0", 1), ("100", 20)] {
            assert_eq!(parse_max_silent(raw), Some(want), "parse_max_silent({raw:?})");
        }
        for raw in ["", "x", "20.0"] {
            assert_eq!(parse_max_silent(raw), None, "parse_max_silent({raw:?}) 应拒绝");
        }
    }

    /// 默认值只能有一个来源，否则界面显示 30、引擎跑 32 这种偏差迟早出现。
    #[test]
    fn defaults_match_config() {
        let c = TraceConfig::new("example.com", Ipv4Addr::LOCALHOST, Protocol::Tcp);
        assert_eq!(c.max_hops, MAX_HOPS_DEFAULT);
        assert_eq!(c.max_consecutive_silent, MAX_SILENT_DEFAULT);
    }
}
