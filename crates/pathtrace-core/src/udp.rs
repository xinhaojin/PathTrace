//! UDP 探测：普通 UDP 套接字 + IP_TTL + 原始 ICMP 收 Time Exceeded / Port Unreachable。

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol as SockProtocol, Socket, Type};

use crate::engine::CancelToken;
use crate::icmp_listener::{RegGuard, Registry};
use crate::model::{ProbeResult, ProbeStatus, TraceConfig};
use crate::util;

const IPPROTO_UDP: u8 = 17;

/// classic traceroute 风格的目的端口编码。
pub fn classic_dest_port(hop: u8, index: u8) -> u16 {
    33434u16.saturating_add((hop as u16 - 1) * 3 + index as u16)
}

pub fn probe(
    cfg: &TraceConfig,
    ttl: u8,
    index: u8,
    dport: u16,
    registry: &Registry,
    cancel: &CancelToken,
) -> ProbeResult {
    let mut result = ProbeResult::new(ttl, index);
    if cancel.is_cancelled() {
        result.status = ProbeStatus::Cancelled;
        return result;
    }

    let (sock, sport) = match bind_udp(ttl) {
        Ok(v) => v,
        Err(e) => {
            result.status = ProbeStatus::Unreachable;
            result.note = Some(util::describe_os_error(&e));
            return result;
        }
    };

    // 24 字节载荷：带上跳数与序号，便于抓包比对。
    let mut payload = [0u8; 24];
    payload[0..4].copy_from_slice(b"PATH");
    payload[4] = ttl;
    payload[5] = index;
    for (i, b) in payload.iter_mut().enumerate().skip(6) {
        *b = (i as u8).wrapping_mul(17).wrapping_add(ttl);
    }

    let rx = registry.register((IPPROTO_UDP, sport));
    let _guard = RegGuard::new(registry, (IPPROTO_UDP, sport));

    let dest = SocketAddr::V4(SocketAddrV4::new(cfg.target, dport));
    let start = Instant::now();
    if let Err(e) = sock.send_to(&payload, &dest.into()) {
        result.status = ProbeStatus::Unreachable;
        result.note = Some(util::describe_os_error(&e));
        return result;
    }

    let deadline = start + cfg.probe_timeout;
    loop {
        if cancel.is_cancelled() {
            result.status = ProbeStatus::Cancelled;
            return result;
        }
        if let Ok(reply) = rx.try_recv() {
            result.from = Some(reply.from);
            result.status = reply.status;
            result.rtt = Some(start.elapsed());
            return result;
        }
        let now = Instant::now();
        if now >= deadline {
            result.status = ProbeStatus::Timeout;
            return result;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(6)));
    }
}

fn bind_udp(ttl: u8) -> io::Result<(Socket, u16)> {
    let mut last_err = None;
    for _ in 0..16 {
        let sport = util::next_source_port();
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(SockProtocol::UDP))?;
        sock.set_ttl_v4(ttl as u32)?;
        match sock.bind(&util::bind_all(sport).into()) {
            Ok(()) => {
                sock.set_nonblocking(true)?;
                return Ok((sock, sport));
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("无法分配源端口")))
}

/// 目标地址（供调用方判断「到达目标」时复用）。
pub fn dest_of(target: Ipv4Addr, port: u16) -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(target, port))
}
