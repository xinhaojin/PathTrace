//! 内嵌资源的运行时释放：WinDivert.dll + WinDivert64.sys。
//!
//! 两个文件都编进 exe，首次运行时释放到 `%LOCALAPPDATA%\PathTrace\windivert-<版本>\`，
//! 之后每次启动零解压。这也是「单文件分发」的实现方式。

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const WINDIVERT_VERSION: &str = "2.2.2";

static DLL_BYTES: &[u8] = include_bytes!("../assets/WinDivert.dll");
static SYS_BYTES: &[u8] = include_bytes!("../assets/WinDivert64.sys");

/// 确保 WinDivert 已释放到本地，返回 dll 路径。
pub fn ensure_windivert() -> io::Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("无法定位 LOCALAPPDATA 目录"))?;
    let dir = base
        .join("PathTrace")
        .join(format!("windivert-{WINDIVERT_VERSION}"));
    fs::create_dir_all(&dir)?;

    let dll = dir.join("WinDivert.dll");
    let sys = dir.join("WinDivert64.sys");
    write_if_needed(&dll, DLL_BYTES)?;
    write_if_needed(&sys, SYS_BYTES)?;
    Ok(dll)
}

fn write_if_needed(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Ok(meta) = fs::metadata(path) {
        if meta.len() == bytes.len() as u64 {
            return Ok(());
        }
    }
    fs::write(path, bytes)
}
