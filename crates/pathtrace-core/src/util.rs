use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub const WSAEWOULDBLOCK: i32 = 10035;
pub const WSAEACCES: i32 = 10013;
pub const WSAENETDOWN: i32 = 10050;
pub const WSAENETUNREACH: i32 = 10051;
pub const WSAETIMEDOUT: i32 = 10060;
pub const WSAECONNREFUSED: i32 = 10061;
pub const WSAEHOSTUNREACH: i32 = 10065;

/// 把主机名/IP 解析为 IPv4 地址。只支持 IPv4。
pub fn resolve_ipv4(host: &str) -> io::Result<Ipv4Addr> {
    let host = host.trim();
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return Ok(ip);
    }
    let mut addrs = (host, 0u16)
        .to_socket_addrs()
        .map_err(|e| io::Error::new(io::ErrorKind::NotFound, format!("域名解析失败：{e}")))?;
    addrs
        .find_map(|a| match a {
            SocketAddr::V4(v4) => Some(*v4.ip()),
            SocketAddr::V6(_) => None,
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("未能解析出 IPv4 地址：{host}"),
            )
        })
}

/// 通过 UDP 路由探测本机发往目标所使用的本地源地址。
pub fn local_ip_for(target: Ipv4Addr) -> io::Result<Ipv4Addr> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    sock.connect((target, 53))?;
    match sock.local_addr()? {
        SocketAddr::V4(v4) => Ok(*v4.ip()),
        SocketAddr::V6(_) => Err(io::Error::other("无法确定本地 IPv4 地址")),
    }
}

static PORT_CURSOR: AtomicU32 = AtomicU32::new(0);

/// 分配一个用于 ICMP 载荷匹配的源端口（进程内唯一，落在 40000-59999）。
pub fn next_source_port() -> u16 {
    let start = PORT_CURSOR.fetch_add(1, Ordering::Relaxed);
    (40000 + (start % 20000)) as u16
}

/// 等待套接字可写（用于非阻塞 connect 的完成检测）。
pub fn wait_writable(socket: &socket2::Socket, timeout: Duration) -> io::Result<bool> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{WSAPoll, WSAPOLLFD, POLLWRNORM};

    let mut pfd = WSAPOLLFD {
        fd: socket.as_raw_socket() as usize,
        events: POLLWRNORM,
        revents: 0,
    };
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    let n = unsafe { WSAPoll(&mut pfd, 1, ms) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(n > 0 && (pfd.revents & POLLWRNORM) != 0)
}

/// 当前进程是否以管理员身份运行。
pub fn is_elevated() -> bool {
    unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 }
}

/// 以管理员权限重新启动当前可执行文件（弹 UAC）。
///
/// 应用清单里已经声明了 `requireAdministrator`，正常情况下进程一启动就是提权的；
/// 这里是兜底：万一被以「绕过清单」的方式拉起（某些启动器 / 兼容层会这么干），
/// 至少不会退化成「只有 ICMP 能用、TCP/UDP 报权限错误」这种费解的状态。
///
/// 返回 `true` 表示提权进程已成功拉起，调用方**应当立刻退出**；
/// 返回 `false` 表示用户拒绝了 UAC 或系统阻止，调用方可以继续以当前权限运行。
pub fn relaunch_as_admin() -> bool {
    use std::os::windows::ffi::OsStrExt;

    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut path: Vec<u16> = exe.as_os_str().encode_wide().collect();
    path.push(0);
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();

    // ShellExecuteW 返回值 > 32 表示成功（<= 32 是历史遗留的错误码）。
    let ret = unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            path.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    ret as isize > 32
}

/// 弹一个系统错误对话框。
///
/// GUI 版是 windows 子系统（没有控制台），致命错误如果只往 stderr 写，
/// 用户看到的就是「双击了，什么都没发生」。
pub fn show_error_message(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK,
    };

    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// 本地时间字符串：`2026-11-25 10:43:39`。
pub fn now_local_string() -> String {
    let mut st = unsafe { std::mem::zeroed::<windows_sys::Win32::Foundation::SYSTEMTIME>() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st) };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

/// 把 WinSock 错误码翻译成可读中文。
pub fn describe_os_error(err: &io::Error) -> String {
    match err.raw_os_error() {
        Some(WSAEACCES) => "权限不足（需要管理员权限创建原始套接字）".into(),
        Some(WSAECONNREFUSED) => "连接被拒绝".into(),
        Some(WSAETIMEDOUT) => "连接超时".into(),
        Some(WSAENETUNREACH) => "网络不可达".into(),
        Some(WSAEHOSTUNREACH) => "主机不可达".into(),
        Some(WSAENETDOWN) => "网络已断开".into(),
        _ => err.to_string(),
    }
}

/// 构造 `0.0.0.0:port` 的绑定地址。
pub fn bind_all(port: u16) -> SocketAddr {
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))
}
