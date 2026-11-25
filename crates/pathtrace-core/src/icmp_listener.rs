//! ICMP 错误报文监听：TCP / UDP 探测的中间跳信息全部来自这里。
//!
//! 两条后端路径：
//! 1. **WinDivert（首选）**：网络层旁路复制 ICMP 超时/不可达报文。
//!    Windows 会把与 TCP/UDP 连接相关的 ICMP 错误交给传输层后丢弃，
//!    原始套接字拿不到，因此需要驱动级旁路。
//! 2. **原始套接字 + SIO_RCVALL（退化）**：不需要驱动，但实测拿不到远端
//!    路由器针对本机 TCP/UDP 探测回送的 ICMP 错误，仅作兜底。

use std::collections::HashMap;
use std::io;
use std::mem::MaybeUninit;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use socket2::{Domain, Protocol as SockProtocol, Socket, Type};

use crate::model::ProbeStatus;
use crate::windivert::{WdAddress, WinDivert};

const IPPROTO_ICMP: u8 = 1;
const ICMP_TYPE_DEST_UNREACH: u8 = 3;
const ICMP_TYPE_TIME_EXCEEDED: u8 = 11;

/// 只关心与本机探测相关的 ICMP 错误报文。
const WINDIVERT_FILTER: &str = "inbound and icmp and (icmp.Type == 3 or icmp.Type == 11)";

/// 探测匹配键：(IP 协议号, 探测报文源端口)。TCP=6，UDP=17。
pub type ProbeKey = (u8, u16);

/// 原始 ICMP 报文解析出来的应答。
#[derive(Clone, Copy, Debug)]
pub struct RawReply {
    /// 报文来源地址：中间跳 = 路由器地址；端口不可达 = 目标地址。
    pub from: Ipv4Addr,
    pub status: ProbeStatus,
}

/// 收包后端。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    WinDivert,
    RawSocket,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::WinDivert => "WinDivert",
            Backend::RawSocket => "原始套接字",
        }
    }
}

/// 活跃探测登记表：源端口 → 等待应答的通道。
#[derive(Default)]
pub struct Registry {
    inner: Mutex<HashMap<ProbeKey, Sender<RawReply>>>,
}

impl Registry {
    pub fn register(&self, key: ProbeKey) -> Receiver<RawReply> {
        let (tx, rx) = channel();
        self.inner.lock().unwrap().insert(key, tx);
        rx
    }

    pub fn unregister(&self, key: ProbeKey) {
        self.inner.lock().unwrap().remove(&key);
    }

    fn dispatch(&self, key: ProbeKey, reply: RawReply) {
        let map = self.inner.lock().unwrap();
        if let Some(tx) = map.get(&key) {
            let _ = tx.send(reply);
        }
    }
}

/// 探测返回时自动注销，避免登记表残留。
pub struct RegGuard<'a> {
    registry: &'a Registry,
    key: ProbeKey,
}

impl<'a> RegGuard<'a> {
    pub fn new(registry: &'a Registry, key: ProbeKey) -> Self {
        Self { registry, key }
    }
}

impl Drop for RegGuard<'_> {
    fn drop(&mut self) {
        self.registry.unregister(self.key);
    }
}

/// 开启 SIO_RCVALL（混杂接收），让原始套接字能收到本机网卡上的 IPv4 报文。
pub fn enable_rcvall(sock: &Socket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::WSAIoctl;

    const SIO_RCVALL: u32 = 0x9800_0001;
    const RCVALL_ON: u32 = 1;

    let mut ret = 0u32;
    let rc = unsafe {
        WSAIoctl(
            sock.as_raw_socket() as usize,
            SIO_RCVALL,
            &RCVALL_ON as *const u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
            std::ptr::null_mut(),
            0,
            &mut ret,
            std::ptr::null_mut(),
            None,
        )
    };
    if rc != 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// 独占一个线程收取 ICMP 错误报文。
pub struct IcmpListener {
    registry: Arc<Registry>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    wd: Option<Arc<WinDivert>>,
    backend: Backend,
}

impl IcmpListener {
    /// `local_ip` 是到达目标所使用的本地出口地址（退化路径需要它来绑定网卡）。
    pub fn spawn(local_ip: Ipv4Addr, target: Ipv4Addr) -> io::Result<Self> {
        let registry = Arc::new(Registry::default());
        let stop = Arc::new(AtomicBool::new(false));

        // 首选：WinDivert 旁路收包
        if let Ok(dll) = crate::assets::ensure_windivert() {
            if let Ok(wd) = WinDivert::open(&dll, WINDIVERT_FILTER) {
                let worker_wd = wd.clone();
                let worker_reg = registry.clone();
                let worker_stop = stop.clone();
                let join = thread::spawn(move || {
                    windivert_loop(worker_wd, worker_reg, worker_stop, target)
                });
                return Ok(Self {
                    registry,
                    stop,
                    join: Some(join),
                    wd: Some(wd),
                    backend: Backend::WinDivert,
                });
            }
        }

        // 退化：原始套接字 + RCVALL
        let sock = Socket::new(Domain::IPV4, Type::RAW, Some(SockProtocol::ICMPV4))?;
        sock.bind(&std::net::SocketAddrV4::new(local_ip, 0).into())?;
        let _ = enable_rcvall(&sock);
        sock.set_read_timeout(Some(Duration::from_millis(80)))?;

        let worker_reg = registry.clone();
        let worker_stop = stop.clone();
        let join = thread::spawn(move || raw_loop(sock, worker_reg, worker_stop, target));
        Ok(Self {
            registry,
            stop,
            join: Some(join),
            wd: None,
            backend: Backend::RawSocket,
        })
    }

    pub fn registry(&self) -> Arc<Registry> {
        self.registry.clone()
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }
}

impl Drop for IcmpListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(wd) = &self.wd {
            wd.shutdown();
        }
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}

fn windivert_loop(
    wd: Arc<WinDivert>,
    registry: Arc<Registry>,
    stop: Arc<AtomicBool>,
    target: Ipv4Addr,
) {
    let mut buf = vec![0u8; 65535];
    let mut addr = WdAddress {
        timestamp: 0,
        flags: 0,
        reserved: 0,
        data: [0u8; 64],
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match wd.recv(&mut buf, &mut addr) {
            Ok(n) => {
                if let Some((key, reply)) = parse_icmp(&buf[..n], target) {
                    registry.dispatch(key, reply);
                }
            }
            Err(e) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                // ERROR_NO_DATA(232)：队列暂时为空，稍等再读
                if e.raw_os_error() == Some(232) {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                break;
            }
        }
    }
}

fn raw_loop(
    sock: Socket,
    registry: Arc<Registry>,
    stop: Arc<AtomicBool>,
    target: Ipv4Addr,
) {
    let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match sock.recv_from(&mut buf) {
            Ok((n, _from)) => {
                let data = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, n) };
                if let Some((key, reply)) = parse_icmp(data, target) {
                    registry.dispatch(key, reply);
                }
            }
            Err(e) => match e.kind() {
                io::ErrorKind::WouldBlock
                | io::ErrorKind::TimedOut
                | io::ErrorKind::Interrupted => continue,
                _ if e.raw_os_error() == Some(10040) => continue,
                _ => break,
            },
        }
    }
}

/// 诊断用：一次抓到的报文摘要。
#[derive(Clone, Debug)]
pub struct IcmpPacket {
    pub src: Ipv4Addr,
    pub dst: Ipv4Addr,
    pub ttl: u8,
    /// IP 协议号：1=ICMP，6=TCP，17=UDP。
    pub proto: u8,
    pub len: usize,
    /// ICMP 类型/代码（非 ICMP 报文为 255）。
    pub ty: u8,
    pub code: u8,
    /// TCP 标志位（非 TCP 为 0）。
    pub tcp_flags: u8,
    /// ICMP 错误报文中内嵌的原始报文信息（协议号、源端口、目的地址）。
    pub inner_proto: Option<u8>,
    pub inner_sport: Option<u16>,
    pub inner_dst: Option<Ipv4Addr>,
}

impl std::fmt::Display for IcmpPacket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.proto {
            1 => {
                let kind = match (self.ty, self.code) {
                    (0, 0) => "EchoReply".to_string(),
                    (3, c) => format!("DestUnreach(code={c})"),
                    (8, 0) => "EchoRequest".to_string(),
                    (11, c) => format!("TimeExceeded(code={c})"),
                    _ => format!("type={} code={}", self.ty, self.code),
                };
                write!(
                    f,
                    "{} -> {} ttl={:<3} ICMP {:<22} len={}",
                    self.src, self.dst, self.ttl, kind, self.len
                )?;
            }
            6 => {
                let mut flags = Vec::new();
                if self.tcp_flags & 0x02 != 0 {
                    flags.push("SYN");
                }
                if self.tcp_flags & 0x10 != 0 {
                    flags.push("ACK");
                }
                if self.tcp_flags & 0x01 != 0 {
                    flags.push("FIN");
                }
                if self.tcp_flags & 0x04 != 0 {
                    flags.push("RST");
                }
                write!(
                    f,
                    "{} -> {} ttl={:<3} TCP  {:<22} len={}",
                    self.src,
                    self.dst,
                    self.ttl,
                    flags.join("+"),
                    self.len
                )?;
            }
            17 => write!(
                f,
                "{} -> {} ttl={:<3} UDP  len={}",
                self.src, self.dst, self.ttl, self.len
            )?,
            other => write!(
                f,
                "{} -> {} ttl={:<3} proto={other} len={}",
                self.src, self.dst, self.ttl, self.len
            )?,
        }
        if let (Some(p), Some(sp), Some(dst)) = (self.inner_proto, self.inner_sport, self.inner_dst) {
            let proto = match p {
                6 => "TCP",
                17 => "UDP",
                1 => "ICMP",
                _ => "?",
            };
            write!(f, " | 内嵌 {proto} sport={sp} dst={dst}")?;
        }
        Ok(())
    }
}

/// 诊断用：在指定时间内抓取报文（需要管理员权限）。
pub fn listen_dump(
    bind_ip: Ipv4Addr,
    duration: Duration,
    include_non_icmp: bool,
    mut on_packet: impl FnMut(IcmpPacket),
) -> io::Result<()> {
    let proto = if include_non_icmp {
        SockProtocol::from(0)
    } else {
        SockProtocol::ICMPV4
    };
    let sock = Socket::new(Domain::IPV4, Type::RAW, Some(proto))?;
    let bind_addr = std::net::SocketAddrV4::new(bind_ip, 0);
    sock.bind(&bind_addr.into())?;
    let _ = enable_rcvall(&sock);
    sock.set_read_timeout(Some(Duration::from_millis(200)))?;
    let deadline = std::time::Instant::now() + duration;
    let mut buf = [MaybeUninit::<u8>::uninit(); 65535];
    while std::time::Instant::now() < deadline {
        match sock.recv_from(&mut buf) {
            Ok((n, _)) => {
                let data = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, n) };
                if let Some(pkt) = parse_any(data) {
                    if include_non_icmp || pkt.proto == IPPROTO_ICMP {
                        on_packet(pkt);
                    }
                }
            }
            Err(e) => match e.kind() {
                io::ErrorKind::WouldBlock
                | io::ErrorKind::TimedOut
                | io::ErrorKind::Interrupted => continue,
                _ if e.raw_os_error() == Some(10040) => continue,
                _ => return Err(e),
            },
        }
    }
    Ok(())
}

/// 把任意 IPv4 报文解析成摘要（诊断用）。
pub(crate) fn parse_any(buf: &[u8]) -> Option<IcmpPacket> {
    if buf.len() < 20 || buf[0] >> 4 != 4 {
        return None;
    }
    let ihl = ((buf[0] & 0x0f) as usize) * 4;
    if ihl < 20 || buf.len() < ihl {
        return None;
    }
    let src = Ipv4Addr::new(buf[12], buf[13], buf[14], buf[15]);
    let dst = Ipv4Addr::new(buf[16], buf[17], buf[18], buf[19]);
    let tot_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
    let mut pkt = IcmpPacket {
        src,
        dst,
        ttl: buf[8],
        proto: buf[9],
        len: if tot_len == 0 { buf.len() } else { tot_len },
        ty: 255,
        code: 0,
        tcp_flags: 0,
        inner_proto: None,
        inner_sport: None,
        inner_dst: None,
    };

    let l4 = &buf[ihl..];
    match pkt.proto {
        IPPROTO_ICMP if l4.len() >= 8 => {
            pkt.ty = l4[0];
            pkt.code = l4[1];
            if pkt.ty == ICMP_TYPE_TIME_EXCEEDED || pkt.ty == ICMP_TYPE_DEST_UNREACH {
                let inner = &l4[8..];
                if inner.len() >= 20 && inner[0] >> 4 == 4 {
                    let inner_ihl = ((inner[0] & 0x0f) as usize) * 4;
                    if inner_ihl >= 20 && inner.len() >= inner_ihl + 8 {
                        pkt.inner_proto = Some(inner[9]);
                        pkt.inner_dst =
                            Some(Ipv4Addr::new(inner[16], inner[17], inner[18], inner[19]));
                        let inner_l4 = &inner[inner_ihl..];
                        pkt.inner_sport = Some(u16::from_be_bytes([inner_l4[0], inner_l4[1]]));
                    }
                }
            }
        }
        6 if l4.len() >= 14 => pkt.tcp_flags = l4[13],
        _ => {}
    }
    Some(pkt)
}

/// 解析 ICMP 错误报文并匹配探测。
///
/// Time Exceeded / Destination Unreachable 的载荷 = 原始 IP 头 + 原始报文前 8 字节，
/// 对 TCP/UDP 而言前 8 字节即 源端口(2) + 目的端口(2) + 后续字段(4)，足以匹配探测。
pub fn parse_icmp(buf: &[u8], target: Ipv4Addr) -> Option<(ProbeKey, RawReply)> {
    if buf.len() < 28 {
        return None;
    }
    if buf[0] >> 4 != 4 {
        return None;
    }
    let outer_ihl = ((buf[0] & 0x0f) as usize) * 4;
    if outer_ihl < 20 || buf.len() < outer_ihl + 8 {
        return None;
    }
    if buf[9] != IPPROTO_ICMP {
        return None;
    }
    let outer_src = Ipv4Addr::new(buf[12], buf[13], buf[14], buf[15]);

    let icmp = &buf[outer_ihl..];
    let ty = icmp[0];
    let code = icmp[1];
    if ty != ICMP_TYPE_TIME_EXCEEDED && ty != ICMP_TYPE_DEST_UNREACH {
        return None;
    }

    let inner = &icmp[8..];
    if inner.len() < 20 || inner[0] >> 4 != 4 {
        return None;
    }
    let inner_ihl = ((inner[0] & 0x0f) as usize) * 4;
    if inner_ihl < 20 || inner.len() < inner_ihl + 8 {
        return None;
    }
    let inner_proto = inner[9];
    if inner_proto != 6 && inner_proto != 17 {
        return None;
    }
    // 只认发往本次目标的数据包，避免同机其它程序的 ICMP 串扰。
    let inner_dst = Ipv4Addr::new(inner[16], inner[17], inner[18], inner[19]);
    if inner_dst != target {
        return None;
    }

    let l4 = &inner[inner_ihl..];
    let sport = u16::from_be_bytes([l4[0], l4[1]]);
    let status = if ty == ICMP_TYPE_TIME_EXCEEDED {
        ProbeStatus::TimeExceeded
    } else {
        match code {
            // 端口不可达 = 目标已到达（UDP 探测的到达信号）
            3 => ProbeStatus::Refused,
            _ => ProbeStatus::Unreachable,
        }
    };

    Some((
        (inner_proto, sport),
        RawReply {
            from: outer_src,
            status,
        },
    ))
}
