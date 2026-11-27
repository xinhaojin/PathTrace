//! 端口连通性测试：复用 TCP 握手逻辑，按四种结果给出结论短语。
//!
//! 结论不写「通 / 半通 / 不通」这类前缀：界面上的圆点与文字颜色已经表达
//! 好与坏，而「半通」是需要额外解释的自造词——它指的只是「目标可达、端口
//! 未开放」，直接写出来即可。

use std::net::Ipv4Addr;
use std::time::Duration;

use crate::tcp;
use crate::util;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PortVerdict {
    /// 端口开放，TCP 握手成功。
    Open,
    /// 主机可达但端口未开放（收到 RST）。
    Refused,
    /// 无应答（大概率被防火墙丢弃）。
    Timeout,
    /// 网络或主机不可达。
    Unreachable,
}

impl PortVerdict {
    pub fn is_ok(self) -> bool {
        self == PortVerdict::Open
    }
}

#[derive(Clone, Debug)]
pub struct PortTestResult {
    pub verdict: PortVerdict,
    pub elapsed: Duration,
    pub detail: String,
}

impl PortTestResult {
    /// 端口维度的结论短语，例如「223.5.5.5:80 端口开放」。
    ///
    /// 只描述端口本身，不掺路径信息——路径中断位置由 `report::conclusion` 追加。
    pub fn conclusion(&self, target: Ipv4Addr, port: u16) -> String {
        match self.verdict {
            PortVerdict::Open => format!("{target}:{port} 端口开放"),
            PortVerdict::Refused => format!("{target}:{port} 端口未开放"),
            PortVerdict::Timeout => format!("{target}:{port} 无应答"),
            PortVerdict::Unreachable => format!("{target}:{port} 不可达"),
        }
    }
}

/// 对目标端口做一次完整 TTL 的 TCP 握手测试（不需要管理员权限）。
pub fn test_port(target: Ipv4Addr, port: u16, timeout: Duration) -> PortTestResult {
    match tcp::connect_once(target, port, timeout) {
        Ok((_, elapsed)) => PortTestResult {
            verdict: PortVerdict::Open,
            elapsed,
            detail: "TCP 三次握手成功".into(),
        },
        Err(e) => {
            let verdict = match e.raw_os_error() {
                Some(util::WSAECONNREFUSED) => PortVerdict::Refused,
                Some(util::WSAETIMEDOUT) => PortVerdict::Timeout,
                Some(util::WSAENETUNREACH)
                | Some(util::WSAEHOSTUNREACH)
                | Some(util::WSAENETDOWN) => PortVerdict::Unreachable,
                _ if e.kind() == std::io::ErrorKind::TimedOut => PortVerdict::Timeout,
                _ => PortVerdict::Unreachable,
            };
            PortTestResult {
                verdict,
                elapsed: Duration::ZERO,
                detail: util::describe_os_error(&e),
            }
        }
    }
}
