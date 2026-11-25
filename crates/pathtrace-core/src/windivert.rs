//! 最小 WinDivert 封装：只用「被动收包」(SNIFF) 捕获 ICMP 超时/不可达报文。
//!
//! 为什么需要它：Windows 协议栈会把与本机 TCP/UDP 连接相关的 ICMP 错误报文
//! 交给传输层后丢弃，不复制给原始套接字，导致无驱动方案拿不到中间跳 IP。
//! WinDivert 在网络层旁路复制报文，可以稳定拿到这些 ICMP 错误。
//!
//! 探测报文的**发送**仍使用普通 socket + IP_TTL，不经过 WinDivert。

use std::ffi::c_void;
use std::io;
use std::path::Path;
use std::sync::Arc;

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

const WINDIVERT_LAYER_NETWORK: u32 = 0;
/// 嗅探模式：报文被旁路复制，不会从协议栈中移除，无需回注。
const WINDIVERT_FLAG_SNIFF: u64 = 0x0001;
const WINDIVERT_SHUTDOWN_BOTH: u32 = 0x3;

type Handle = isize;

/// WinDivert 的 WINDIVERT_ADDRESS，实际大小 80 字节（含 64 字节 union）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WdAddress {
    pub timestamp: i64,
    pub flags: u32,
    pub reserved: u32,
    pub data: [u8; 64],
}

const _: () = assert!(std::mem::size_of::<WdAddress>() == 80);

type FnOpen = unsafe extern "system" fn(*const u8, u32, i16, u64) -> Handle;
type FnRecv =
    unsafe extern "system" fn(Handle, *mut c_void, u32, *mut u32, *mut WdAddress) -> i32;
type FnShutdown = unsafe extern "system" fn(Handle, u32) -> i32;
type FnClose = unsafe extern "system" fn(Handle) -> i32;

/// 一个已打开的 WinDivert 收包句柄。
pub struct WinDivert {
    _dll: HMODULE,
    recv: FnRecv,
    shutdown: FnShutdown,
    close: FnClose,
    handle: Handle,
}

// WinDivert 句柄可在多线程间共享（内部基于句柄的系统调用）。
unsafe impl Send for WinDivert {}
unsafe impl Sync for WinDivert {}

impl WinDivert {
    /// 打开一个嗅探句柄。`dll_path` 指向已释放到本地的 WinDivert.dll。
    pub fn open(dll_path: &Path, filter: &str) -> io::Result<Arc<Self>> {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = dll_path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dll = unsafe { LoadLibraryW(wide.as_ptr()) };
        if dll.is_null() {
            return Err(io::Error::last_os_error());
        }

        let open: FnOpen = unsafe { resolve(dll, b"WinDivertOpen\0")? };
        let recv: FnRecv = unsafe { resolve(dll, b"WinDivertRecv\0")? };
        let shutdown: FnShutdown = unsafe { resolve(dll, b"WinDivertShutdown\0")? };
        let close: FnClose = unsafe { resolve(dll, b"WinDivertClose\0")? };

        let mut filter_bytes = filter.as_bytes().to_vec();
        filter_bytes.push(0);
        let handle = unsafe {
            open(
                filter_bytes.as_ptr(),
                WINDIVERT_LAYER_NETWORK,
                0,
                WINDIVERT_FLAG_SNIFF,
            )
        };
        if handle == 0 || handle == -1 {
            let err = io::Error::last_os_error();
            unsafe { close(handle) };
            return Err(err);
        }

        Ok(Arc::new(Self {
            _dll: dll,
            recv,
            shutdown,
            close,
            handle,
        }))
    }

    /// 阻塞读取一个报文，返回读取长度。
    pub fn recv(&self, buf: &mut [u8], addr: &mut WdAddress) -> io::Result<usize> {
        let mut recv_len = 0u32;
        let ok = unsafe {
            (self.recv)(
                self.handle,
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut recv_len,
                addr,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(recv_len as usize)
    }

    /// 唤醒阻塞中的 recv。
    pub fn shutdown(&self) {
        unsafe {
            (self.shutdown)(self.handle, WINDIVERT_SHUTDOWN_BOTH);
        }
    }
}

impl Drop for WinDivert {
    fn drop(&mut self) {
        self.shutdown();
        unsafe {
            (self.close)(self.handle);
        }
    }
}

unsafe fn resolve<T: Copy>(dll: HMODULE, name: &[u8]) -> io::Result<T> {
    let p = GetProcAddress(dll, name.as_ptr());
    if p.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "WinDivert.dll 缺少导出函数 {}",
                String::from_utf8_lossy(&name[..name.len() - 1])
            ),
        ));
    }
    Ok(std::mem::transmute_copy(&p))
}
