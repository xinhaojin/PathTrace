//! 自检：在同一进程内发送 ICMP Echo 并用原始套接字抓包，
//! 用于判断当前系统/环境是否允许原始 ICMP 接收。

use std::io;
use std::mem::MaybeUninit;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol as SockProtocol, Socket, Type};

use crate::icmp;
use crate::icmp_listener::{parse_any, IcmpPacket};
use crate::model::{ProbeStatus, Protocol, TraceConfig};
use crate::util;

#[derive(Debug)]
pub struct RawDiagReport {
    pub bind_ip: Ipv4Addr,
    /// IcmpSendEcho 成功收到 Echo Reply 的次数
    pub echo_ok: u32,
    /// 同一时段内原始套接字抓到的 ICMP 报文
    pub captured: Vec<IcmpPacket>,
}

/// 执行原始套接字自检（需管理员权限）。
pub fn diag_raw_icmp(target: Ipv4Addr, rounds: u32) -> io::Result<RawDiagReport> {
    let bind_ip = util::local_ip_for(target)?;
    let sock = Socket::new(Domain::IPV4, Type::RAW, Some(SockProtocol::ICMPV4))?;
    sock.bind(&SocketAddrV4::new(bind_ip, 0).into())?;
    sock.set_read_timeout(Some(Duration::from_millis(120)))?;

    let mut captured = Vec::new();
    let mut echo_ok = 0u32;

    for _ in 0..rounds.max(1) {
        let cfg = TraceConfig::new(
            target.to_string(),
            target,
            Protocol::Icmp,
        );
        let r = icmp::probe(
            target,
            128,
            cfg.probe_timeout.min(Duration::from_millis(900)),
            1,
            0,
        );
        if r.status == ProbeStatus::EchoReply {
            echo_ok += 1;
        }

        let deadline = Instant::now() + Duration::from_millis(350);
        while Instant::now() < deadline {
            let mut buf = [MaybeUninit::<u8>::uninit(); 2048];
            match sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    let data =
                        unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, n) };
                    if let Some(pkt) = parse_any(data) {
                        captured.push(pkt);
                    }
                }
                Err(e) => match e.kind() {
                    io::ErrorKind::WouldBlock
                    | io::ErrorKind::TimedOut
                    | io::ErrorKind::Interrupted => continue,
                    _ => return Err(e),
                },
            }
        }
    }

    Ok(RawDiagReport {
        bind_ip,
        echo_ok,
        captured,
    })
}

/// 变体：开启 SIO_RCVALL（混杂接收）后抓 ICMP，验证另一条无驱动路径。
pub fn diag_raw_icmp_rcvall(target: Ipv4Addr, rounds: u32) -> io::Result<RawDiagReport> {
    let bind_ip = util::local_ip_for(target)?;
    let sock = Socket::new(Domain::IPV4, Type::RAW, Some(SockProtocol::ICMPV4))?;
    sock.bind(&SocketAddrV4::new(bind_ip, 0).into())?;
    crate::icmp_listener::enable_rcvall(&sock)?;

    sock.set_read_timeout(Some(Duration::from_millis(120)))?;
    let mut captured = Vec::new();
    let mut echo_ok = 0u32;

    for _ in 0..rounds.max(1) {
        let cfg = TraceConfig::new(target.to_string(), target, Protocol::Icmp);
        let r = icmp::probe(
            target,
            128,
            cfg.probe_timeout.min(Duration::from_millis(900)),
            1,
            0,
        );
        if r.status == ProbeStatus::EchoReply {
            echo_ok += 1;
        }
        let deadline = Instant::now() + Duration::from_millis(350);
        while Instant::now() < deadline {
            let mut buf = [MaybeUninit::<u8>::uninit(); 2048];
            match sock.recv_from(&mut buf) {
                Ok((n, _)) => {
                    let data =
                        unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, n) };
                    if let Some(pkt) = parse_any(data) {
                        captured.push(pkt);
                    }
                }
                Err(e) => match e.kind() {
                    io::ErrorKind::WouldBlock
                    | io::ErrorKind::TimedOut
                    | io::ErrorKind::Interrupted => continue,
                    _ => return Err(e),
                },
            }
        }
    }

    Ok(RawDiagReport {
        bind_ip,
        echo_ok,
        captured,
    })
}
