//! TCP 探测：普通 socket + IP_TTL + 非阻塞 connect，中间跳由原始 ICMP 套接字提供。

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol as SockProtocol, Socket, Type};

use crate::engine::CancelToken;
use crate::icmp_listener::{RegGuard, Registry};
use crate::model::{ProbeResult, ProbeStatus, TraceConfig};
use crate::util;

const IPPROTO_TCP: u8 = 6;

/// 发起一次 TCP SYN 探测（TTL 由 ttl 指定）。
pub fn probe(
    cfg: &TraceConfig,
    ttl: u8,
    index: u8,
    registry: &Registry,
    cancel: &CancelToken,
) -> ProbeResult {
    let mut result = ProbeResult::new(ttl, index);
    if cancel.is_cancelled() {
        result.status = ProbeStatus::Cancelled;
        return result;
    }

    let (sock, sport) = match bind_tcp(ttl) {
        Ok(v) => v,
        Err(e) => {
            result.status = ProbeStatus::Unreachable;
            result.note = Some(util::describe_os_error(&e));
            return result;
        }
    };

    let rx = registry.register((IPPROTO_TCP, sport));
    let _guard = RegGuard::new(registry, (IPPROTO_TCP, sport));

    let dest = SocketAddr::V4(SocketAddrV4::new(cfg.target, cfg.port));
    let start = Instant::now();

    match sock.connect(&dest.into()) {
        Ok(_) => {
            result.from = Some(cfg.target);
            result.status = ProbeStatus::Connected;
            result.rtt = Some(start.elapsed());
            return result;
        }
        Err(ref e) if is_in_progress(e) => {}
        Err(e) => {
            result.status = classify_error(&e);
            if result.status == ProbeStatus::Refused {
                result.from = Some(cfg.target);
            }
            result.note = Some(util::describe_os_error(&e));
            result.rtt = Some(start.elapsed());
            return result;
        }
    }

    let deadline = start + cfg.probe_timeout;
    loop {
        if cancel.is_cancelled() {
            result.status = ProbeStatus::Cancelled;
            return result;
        }
        // 1) 中间跳 ICMP 应答优先（能拿到路由器地址）
        if let Ok(reply) = rx.try_recv() {
            result.from = Some(reply.from);
            result.status = reply.status;
            result.rtt = Some(start.elapsed());
            return result;
        }
        // 2) 连接状态（到达目标 / RST / 不可达）
        match sock.take_error() {
            Ok(Some(e)) => {
                result.status = classify_error(&e);
                if result.status == ProbeStatus::Refused {
                    result.from = Some(cfg.target);
                }
                result.note = Some(util::describe_os_error(&e));
                if result.status != ProbeStatus::Timeout {
                    result.rtt = Some(start.elapsed());
                    return result;
                }
            }
            Ok(None) => {}
            Err(_) => {}
        }

        let now = Instant::now();
        if now >= deadline {
            result.status = ProbeStatus::Timeout;
            return result;
        }
        let slice = (deadline - now).min(Duration::from_millis(15));
        let writable = util::wait_writable(&sock, slice).unwrap_or(false);
        if writable {
            // 可写且无 SO_ERROR 挂起 = 三次握手完成
            match sock.take_error() {
                Ok(None) => {
                    result.from = Some(cfg.target);
                    result.status = ProbeStatus::Connected;
                    result.rtt = Some(start.elapsed());
                    return result;
                }
                Ok(Some(e)) => {
                    result.status = classify_error(&e);
                    result.from = Some(cfg.target);
                    result.note = Some(util::describe_os_error(&e));
                    result.rtt = Some(start.elapsed());
                    return result;
                }
                Err(e) => {
                    result.status = classify_error(&e);
                    result.note = Some(util::describe_os_error(&e));
                    result.rtt = Some(start.elapsed());
                    return result;
                }
            }
        }
    }
}

/// 建立已设置 TTL 的 TCP 套接字，并绑定唯一源端口。
fn bind_tcp(ttl: u8) -> io::Result<(Socket, u16)> {
    let mut last_err = None;
    for _ in 0..16 {
        let sport = util::next_source_port();
        let sock = Socket::new(Domain::IPV4, Type::STREAM, Some(SockProtocol::TCP))?;
        if let Err(e) = sock.set_ttl_v4(ttl as u32) {
            return Err(e);
        }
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

fn is_in_progress(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::WouldBlock
        || e.raw_os_error() == Some(util::WSAEWOULDBLOCK)
        || e.kind() == io::ErrorKind::TimedOut
}

fn classify_error(e: &io::Error) -> ProbeStatus {
    match e.raw_os_error() {
        Some(util::WSAECONNREFUSED) => ProbeStatus::Refused,
        Some(util::WSAENETUNREACH) | Some(util::WSAEHOSTUNREACH) | Some(util::WSAENETDOWN) => {
            ProbeStatus::Unreachable
        }
        Some(util::WSAETIMEDOUT) => ProbeStatus::Timeout,
        _ => ProbeStatus::Unreachable,
    }
}

/// 端口连通性测试：完整 TTL 的 TCP 握手。
pub fn connect_once(
    target: Ipv4Addr,
    port: u16,
    timeout: Duration,
) -> io::Result<(bool, Duration)> {
    let sock = Socket::new(Domain::IPV4, Type::STREAM, Some(SockProtocol::TCP))?;
    let _ = sock.set_ttl_v4(128);
    sock.set_nonblocking(true)?;
    let dest = SocketAddr::V4(SocketAddrV4::new(target, port));
    let start = Instant::now();

    match sock.connect(&dest.into()) {
        Ok(_) => return Ok((true, start.elapsed())),
        Err(ref e) if is_in_progress(e) => {}
        Err(e) => return Err(e),
    }

    let deadline = start + timeout;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "连接超时"));
        }
        let slice = (deadline - now).min(Duration::from_millis(20));
        if util::wait_writable(&sock, slice)? {
            match sock.take_error() {
                Ok(None) => return Ok((true, start.elapsed())),
                Ok(Some(e)) => return Err(e),
                Err(e) => return Err(e),
            }
        }
    }
}
