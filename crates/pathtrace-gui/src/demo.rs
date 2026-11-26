//! 演示数据：只在 debug 构建与单测里编译。
//!
//! 真实网络常常只有第 1 跳能应答（很多 ISP 不回中途路由器的 ICMP），没法验证条形、
//! 抖动拖尾、无应答占位这些渲染分支；改配色和间距时也不方便反复跑真网络。
//!
//! 假数据必须**看起来像真的**：目标只出现在最后一跳（到达即停），每跳的 RTT 与抖动
//! 各不相同。早期版本用公式生成（三样本固定比例 `[b, 1.35b, 0.9b]`），结果每跳的变异
//! 系数完全一样、RTT 严格等差，截图放到 README 里一眼就能看出是编的。

use std::net::Ipv4Addr;
use std::time::Duration;

use pathtrace_core::model::{HopResult, ProbeStatus, JITTER_FLOOR_MS};

/// 前 13 跳：(IP, 平均 RTT ms, 相对抖动 %)。`None` 表示该跳无应答。
///
/// 取值模仿一条「家宽 → 城域网 → 国际出口 → 美西」的路径：前四跳个位数毫秒，
/// 出海后跳到几十毫秒，抖动在 5%–18% 之间起伏。写成常量表而不是公式，是为了让
/// RTT 的增量不规律、每跳抖动都不同——这正是真实路径的样子。
const PATH: [(Option<&str>, f32, f32); 13] = [
    (Some("192.168.100.254"), 1.94, 5.6),
    (Some("10.10.0.1"), 5.12, 6.1),
    (Some("172.16.4.9"), 11.43, 9.4),
    (Some("100.64.0.1"), 13.28, 12.6),
    (None, 0.0, 0.0),
    (Some("202.97.12.65"), 17.62, 7.2),
    (Some("202.97.94.150"), 21.35, 14.8),
    (Some("219.158.16.34"), 25.08, 18.2),
    (Some("108.170.241.97"), 68.35, 11.2),
    (Some("108.170.232.33"), 96.42, 15.8),
    (Some("108.170.248.5"), 104.77, 9.1),
    (None, 0.0, 0.0),
    (Some("108.170.226.19"), 118.31, 14.4),
];

/// 三个样本取 `[avg-sd, avg, avg+sd]`：对称展开后样本标准差恰好等于 `sd`，
/// 于是界面算出来的抖动就等于传进来的 `cv`，表里不会出现「写的 12% 显示 9%」。
///
/// 平均值低于 5ms 时抖动算式的分母是 5ms 地板，所以按地板反推标准差；
/// `avg * 0.9` 是兜底，避免极端 cv 把最小的样本压成负数。
fn samples(avg: f32, cv: f32) -> [Option<f32>; 3] {
    let sd = (cv / 100.0 * avg.max(JITTER_FLOOR_MS)).min(avg * 0.9);
    [Some(avg - sd), Some(avg), Some(avg + sd)]
}

fn build(
    hop: u8,
    ip: Option<Ipv4Addr>,
    rtts: [Option<f32>; 3],
    status: ProbeStatus,
    reached: bool,
) -> HopResult {
    let durations: Vec<Option<Duration>> = rtts
        .iter()
        .map(|r| r.map(|ms| Duration::from_secs_f32(ms / 1000.0)))
        .collect();
    let statuses: Vec<ProbeStatus> = rtts
        .iter()
        .map(|r| {
            if r.is_some() {
                status
            } else {
                ProbeStatus::Timeout
            }
        })
        .collect();
    let ok: Vec<f32> = rtts.iter().flatten().copied().collect();

    HopResult {
        hop,
        addr: ip,
        rtts: durations,
        statuses,
        sent: 3,
        recv: ok.len() as u32,
        avg_ms: (!ok.is_empty()).then(|| ok.iter().sum::<f32>() / ok.len() as f32),
        reached_target: reached,
        notes: Vec::new(),
    }
}

/// 生成 `total` 跳的演示数据，最后一跳是目标且已到达。
pub fn hops(total: u8, target: Ipv4Addr) -> Vec<HopResult> {
    let total = total.max(1);
    let mut out = Vec::with_capacity(total as usize);

    for h in 1..total {
        let entry = PATH.get((h - 1) as usize).copied();
        let (ip, avg, cv) = match entry {
            Some((Some(ip), avg, cv)) => (Some(ip.to_string()), avg, cv),
            Some((None, _, _)) => (None, 0.0, 0.0),
            // 只有把 PATHTRACE_DEMO_HOPS 调到 14 以上才会走到这里：确定性补足，
            // 仍保证 RTT 单调递增、抖动逐跳不同（用于验证长路径的滚动与贴底）。
            None => {
                let hf = f32::from(h);
                let ip = format!("108.170.{}.{}", 200 + h, 10 + h);
                (
                    Some(ip),
                    118.0 + hf * 3.1 + (hf % 4.0) * 1.7,
                    6.0 + (hf % 5.0) * 3.2,
                )
            }
        };

        out.push(match ip {
            Some(ip) => {
                let addr = ip.parse::<Ipv4Addr>().expect("演示 IP 必须合法");
                build(
                    h,
                    Some(addr),
                    samples(avg, cv),
                    ProbeStatus::TimeExceeded,
                    false,
                )
            }
            None => build(h, None, [None, None, None], ProbeStatus::Timeout, false),
        });
    }

    let last_avg = out.iter().rev().find_map(|h| h.avg_ms).unwrap_or(24.0);
    out.push(build(
        total,
        Some(target),
        samples(last_avg + 2.4, 6.3),
        ProbeStatus::Connected,
        true,
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Ipv4Addr {
        "34.0.224.125".parse().unwrap()
    }

    /// 目标只能出现在最后一跳——否则会出现「已经到达却继续往下探」的自相矛盾。
    #[test]
    fn target_is_only_the_last_hop() {
        let hops = hops(14, target());
        assert_eq!(hops.len(), 14);
        let last = hops.last().unwrap();
        assert_eq!(last.addr, Some(target()));
        assert!(last.reached_target);
        assert!(hops[..13].iter().all(|h| h.addr != Some(target())));
    }

    /// 抖动要落在合理区间，且取值足够分散；全表同一个数就说明还在用公式生成。
    #[test]
    fn jitter_varies_within_band() {
        let vals: Vec<f32> = hops(14, target())
            .iter()
            .filter(|h| h.addr.is_some() && !h.reached_target)
            .filter_map(|h| h.jitter_pct())
            .collect();
        assert!(vals.iter().all(|v| (5.0..=20.0).contains(v)), "{vals:?}");

        let mut uniq: Vec<i32> = vals.iter().map(|v| (v * 10.0).round() as i32).collect();
        uniq.sort_unstable();
        uniq.dedup();
        assert!(
            uniq.len() >= 4,
            "抖动只有 {} 种取值，仍像公式生成",
            uniq.len()
        );
    }

    /// 相邻跳的 RTT 差值不能是一条水平线（等差数列的典型特征）。
    #[test]
    fn rtt_is_not_arithmetic() {
        let rtts: Vec<f32> = hops(14, target()).iter().filter_map(|h| h.avg_ms).collect();
        let steps: Vec<f32> = rtts.windows(2).map(|w| w[1] - w[0]).collect();
        let max = steps.iter().copied().fold(f32::MIN, f32::max);
        let min = steps.iter().copied().fold(f32::MAX, f32::min);
        assert!(max - min > 10.0, "相邻差值 {steps:?} 太像等差数列");
    }

    /// 只探一跳时不能 panic，也不该出现「目标在中间」。
    #[test]
    fn single_hop_is_the_target() {
        let hops = hops(1, target());
        assert_eq!(hops.len(), 1);
        assert_eq!(hops[0].addr, Some(target()));
        assert!(hops[0].reached_target);
    }
}
