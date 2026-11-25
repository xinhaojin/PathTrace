//! 追踪编排器：逐跳调度、每跳并行探测、结果汇总、取消控制。

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::icmp;
use crate::icmp_listener::{IcmpListener, Registry};
use crate::model::{HopResult, ProbeResult, ProbeStatus, Protocol, TraceConfig, TraceEvent, TraceSummary};
use crate::util;
use crate::{tcp, udp};

/// 取消令牌（GUI 停止按钮 / Ctrl-C 使用）。
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone)]
pub enum TraceError {
    /// 目标解析失败。
    Resolve(String),
    /// 原始套接字创建失败（通常是权限不足）。
    RawSocket(String),
    Internal(String),
}

impl fmt::Display for TraceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TraceError::Resolve(m) => write!(f, "目标解析失败：{m}"),
            TraceError::RawSocket(m) => write!(f, "{m}"),
            TraceError::Internal(m) => write!(f, "内部错误：{m}"),
        }
    }
}

impl std::error::Error for TraceError {}

/// 执行一次完整追踪。每完成一跳通过 `on_event` 回调实时通知调用方。
pub fn run_trace<F>(
    cfg: &TraceConfig,
    cancel: &CancelToken,
    mut on_event: F,
) -> Result<TraceSummary, TraceError>
where
    F: FnMut(TraceEvent),
{
    let local_ip = util::local_ip_for(cfg.target)
        .map_err(|e| TraceError::Resolve(format!("无法确定本地出口地址：{e}")))?;

    let listener = if cfg.protocol.needs_raw_socket() {
        Some(IcmpListener::spawn(local_ip, cfg.target).map_err(|e| {
            TraceError::RawSocket(format!(
                "无法创建 ICMP 收包通道：{}。请以管理员身份运行。",
                util::describe_os_error(&e)
            ))
        })?)
    } else {
        None
    };
    let capture_backend = listener
        .as_ref()
        .map(|l| l.backend().label().to_string())
        .unwrap_or_default();
    let registry = listener.as_ref().map(|l| l.registry());

    let mut hops: Vec<HopResult> = Vec::new();
    let mut silent_streak = 0u32;
    let mut target_reached = false;
    let mut cancelled = false;

    for ttl in 1..=cfg.max_hops.max(1) {
        if cancel.is_cancelled() {
            cancelled = true;
            break;
        }

        let results: Vec<ProbeResult> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for idx in 0..cfg.probes_per_hop.max(1) {
                let registry = registry.clone();
                handles.push(scope.spawn(move || {
                    probe_once(cfg, ttl, idx, registry.as_deref(), cancel)
                }));
            }
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| ProbeResult::new(ttl, 0)))
                .collect()
        });

        let hop = merge_hop(ttl, cfg.target, results);
        if hop.addr.is_some() {
            silent_streak = 0;
        } else {
            silent_streak += 1;
        }
        if hop.reached_target {
            target_reached = true;
        }
        let done = hop.reached_target;
        on_event(TraceEvent::Hop(hop.clone()));
        hops.push(hop);

        if done {
            break;
        }
        if silent_streak >= cfg.max_consecutive_silent.max(1) as u32 {
            break;
        }
    }

    if cancel.is_cancelled() {
        cancelled = true;
    }

    let last_responder = hops
        .iter()
        .rev()
        .find_map(|h| h.addr.map(|a| (h.hop, a)));
    let responsive_hops = hops.iter().filter(|h| h.recv > 0).count();

    Ok(TraceSummary {
        hops,
        target_reached,
        last_responder,
        cancelled,
        responsive_hops,
        capture_backend,
    })
}

fn probe_once(
    cfg: &TraceConfig,
    ttl: u8,
    index: u8,
    registry: Option<&Registry>,
    cancel: &CancelToken,
) -> ProbeResult {
    match cfg.protocol {
        Protocol::Icmp => icmp::probe(cfg.target, ttl, cfg.probe_timeout, ttl, index),
        Protocol::Tcp => match registry {
            Some(reg) => tcp::probe(cfg, ttl, index, reg, cancel),
            None => {
                let mut r = ProbeResult::new(ttl, index);
                r.note = Some("内部错误：缺少 ICMP 监听器".into());
                r
            }
        },
        Protocol::Udp => {
            let dport = if cfg.port != 0 {
                cfg.port
            } else {
                udp::classic_dest_port(ttl, index)
            };
            match registry {
                Some(reg) => udp::probe(cfg, ttl, index, dport, reg, cancel),
                None => {
                    let mut r = ProbeResult::new(ttl, index);
                    r.note = Some("内部错误：缺少 ICMP 监听器".into());
                    r
                }
            }
        }
    }
}

/// 将同一跳的多个探测合并为表格中的一行。
fn merge_hop(hop: u8, target: std::net::Ipv4Addr, results: Vec<ProbeResult>) -> HopResult {
    let sent = results.len() as u32;
    let mut addr = None;
    let mut recv = 0u32;
    let mut reached = false;
    let mut rtts = Vec::with_capacity(results.len());
    let mut rtt_sum = 0f64;
    let mut rtt_cnt = 0u32;

    for r in &results {
        rtts.push(r.rtt);
        if let Some(from) = r.from {
            if !from.is_unspecified() {
                if addr.is_none() {
                    addr = Some(from);
                }
                if r.status.has_reply() {
                    recv += 1;
                    if let Some(d) = r.rtt {
                        rtt_sum += d.as_secs_f64() * 1000.0;
                        rtt_cnt += 1;
                    }
                }
                if from == target && r.status.is_target_reply() {
                    reached = true;
                }
            }
        }
        if matches!(r.status, ProbeStatus::Connected | ProbeStatus::Refused) && r.from.is_none() {
            // 到达目标但没有记录来源时兜底
            reached = true;
        }
    }

    // 目标主机自身的应答即便来源相同也确保标记为到达
    if addr == Some(target) && results.iter().any(|r| r.status.is_target_reply()) {
        reached = true;
    }

    let avg_ms = if rtt_cnt > 0 {
        Some((rtt_sum / rtt_cnt as f64) as f32)
    } else {
        None
    };

    HopResult {
        hop,
        addr,
        rtts,
        notes: results.iter().map(|r| r.note.clone()).collect(),
        statuses: results.iter().map(|r| r.status).collect(),
        sent,
        recv,
        avg_ms,
        reached_target: reached,
    }
}

/// 探测总时长上限（用于 GUI 估算，不参与调度）。
pub fn worst_case_duration(cfg: &TraceConfig) -> Duration {
    cfg.probe_timeout * cfg.max_hops as u32
}
