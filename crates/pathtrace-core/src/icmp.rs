//! ICMP 探测：直接调用 Windows IcmpSendEcho（tracert.exe 使用的同一机制）。
//!
//! 该接口免管理员权限，由系统内核完成应答匹配，并在 TTL 超时时直接返回
//! IP_TTL_EXPIRED_TRANSIT 状态与路由器地址。

use std::mem::size_of;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{GetLastError, INVALID_HANDLE_VALUE};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY, IP_OPTION_INFORMATION,
};

use crate::model::{ProbeResult, ProbeStatus};

const IP_SUCCESS: u32 = 0;
const IP_DEST_NET_UNREACHABLE: u32 = 11002;
const IP_DEST_HOST_UNREACHABLE: u32 = 11003;
const IP_DEST_PROT_UNREACHABLE: u32 = 11004;
const IP_DEST_PORT_UNREACHABLE: u32 = 11005;
const IP_REQ_TIMED_OUT: u32 = 11010;
const IP_TTL_EXPIRED_TRANSIT: u32 = 11013;
const IP_TTL_EXPIRED_REASSEM: u32 = 11014;

/// 发起一次 ICMP Echo 探测。
pub fn probe(target: Ipv4Addr, ttl: u8, timeout: Duration, hop: u8, index: u8) -> ProbeResult {
    let mut result = ProbeResult::new(hop, index);

    unsafe {
        let handle = IcmpCreateFile();
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            result.note = Some(format!("IcmpCreateFile 失败：{}", GetLastError()));
            return result;
        }

        let mut payload = [0u8; 32];
        payload[0..4].copy_from_slice(b"PATH");
        payload[4] = hop;
        payload[5] = index;

        let options = IP_OPTION_INFORMATION {
            Ttl: ttl,
            Tos: 0,
            Flags: 0,
            OptionsSize: 0,
            OptionsData: std::ptr::null_mut(),
        };

        // 官方文档要求额外容纳 8 字节 ICMP 错误报文
        let reply_size = size_of::<ICMP_ECHO_REPLY>() + 8 + payload.len() + 8;
        let mut reply = vec![0u8; reply_size];
        let dest = u32::from_ne_bytes(target.octets());

        let t0 = Instant::now();
        let n = IcmpSendEcho(
            handle,
            dest,
            payload.as_ptr() as *const core::ffi::c_void,
            payload.len() as u16,
            &options,
            reply.as_mut_ptr() as *mut core::ffi::c_void,
            reply_size as u32,
            timeout.as_millis().min(u32::MAX as u128) as u32,
        );
        let elapsed = t0.elapsed();
        IcmpCloseHandle(handle);

        if n == 0 {
            let err = GetLastError();
            result.note = Some(if err == IP_REQ_TIMED_OUT {
                "应答超时".to_string()
            } else {
                format!("IcmpSendEcho 错误码 {err}")
            });
            result.status = ProbeStatus::Timeout;
            return result;
        }

        let r = &*(reply.as_ptr() as *const ICMP_ECHO_REPLY);
        let from = Ipv4Addr::from(r.Address.to_ne_bytes());
        let rtt = if r.RoundTripTime > 0 {
            Duration::from_millis(r.RoundTripTime as u64)
        } else {
            elapsed
        };

        match r.Status {
            IP_SUCCESS => {
                result.from = Some(from);
                result.status = ProbeStatus::EchoReply;
                result.rtt = Some(rtt);
            }
            IP_TTL_EXPIRED_TRANSIT | IP_TTL_EXPIRED_REASSEM => {
                result.from = Some(from);
                result.status = ProbeStatus::TimeExceeded;
                result.rtt = Some(rtt);
            }
            IP_DEST_PORT_UNREACHABLE => {
                result.from = Some(from);
                result.status = ProbeStatus::Refused;
                result.rtt = Some(rtt);
            }
            IP_DEST_NET_UNREACHABLE | IP_DEST_HOST_UNREACHABLE | IP_DEST_PROT_UNREACHABLE => {
                result.from = Some(from);
                result.status = ProbeStatus::Unreachable;
                result.rtt = Some(rtt);
            }
            IP_REQ_TIMED_OUT => {
                result.status = ProbeStatus::Timeout;
            }
            other => {
                result.status = ProbeStatus::Timeout;
                result.note = Some(format!("ICMP 状态码 {other}"));
            }
        }
        result
    }
}
