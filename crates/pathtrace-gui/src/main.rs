//! PathTrace GUI 主程序。

// 发布版用 windows 子系统：双击后只有窗口，不会附带一个控制台黑框。
// debug 版保留控制台，方便看日志和处理 panic。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(any(debug_assertions, test))]
mod demo;
mod font;
mod scale;
mod settings;
mod theme;
mod widgets;
#[cfg(debug_assertions)]
mod shot;

use eframe::egui;
use pathtrace_core::util;

fn main() -> eframe::Result<()> {
    // 清单已声明 requireAdministrator，正常双击就是提权的。
    // 这里再兜一层，防止被绕过清单的方式拉起后缺权限。
    // PATHTRACE_NO_ELEVATE 是调试开关（构建自查时用来避免 UAC 阻塞）。
    if !util::is_elevated()
        && std::env::var_os("PATHTRACE_NO_ELEVATE").is_none()
        && util::relaunch_as_admin()
    {
        return Ok(());
    }

    // 渲染后端降级链：OpenGL 失败 → wgpu(DX12/Vulkan)，覆盖老显卡与远程桌面场景
    let mut last_err = None;
    for renderer in [eframe::Renderer::Glow, eframe::Renderer::Wgpu] {
        // 调试用：PATHTRACE_WINDOW="620x520" 覆盖初始窗口尺寸，验证窄窗布局
        #[cfg(debug_assertions)]
        let size = std::env::var("PATHTRACE_WINDOW")
            .ok()
            .and_then(|s| {
                let (w, h) = s.split_once('x')?;
                Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?])
            })
            .unwrap_or([760.0, 720.0]);
        #[cfg(not(debug_assertions))]
        let size = [760.0, 720.0];

        let options = eframe::NativeOptions {
            renderer,
            viewport: egui::ViewportBuilder::default()
                .with_inner_size(size)
                .with_min_inner_size([620.0, 520.0])
                .with_title("PathTrace 路径追踪"),
            ..Default::default()
        };
        match eframe::run_native(
            "PathTrace",
            options,
            Box::new(|cc| Ok(Box::new(app::App::new(cc)))),
        ) {
            Ok(()) => return Ok(()),
            Err(e) => last_err = Some(e),
        }
    }

    // 两个后端都起不来。没有控制台，stderr 没人看得见，必须弹窗。
    let err = last_err.expect("渲染后端列表为空");
    util::show_error_message(
        "PathTrace 启动失败",
        &format!("没有可用的图形渲染后端（OpenGL / DX12 / Vulkan 均失败）。\n\n{err}"),
    );
    Err(err)
}
