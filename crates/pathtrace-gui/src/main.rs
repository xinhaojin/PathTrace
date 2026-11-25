//! PathTrace GUI 主程序。

mod app;
mod font;
#[cfg(debug_assertions)]
mod shot;

use eframe::egui;

fn main() -> eframe::Result<()> {
    // 渲染后端降级链：OpenGL 失败 → wgpu(DX12/Vulkan)，覆盖老显卡与远程桌面场景
    let mut last_err = None;
    for renderer in [eframe::Renderer::Glow, eframe::Renderer::Wgpu] {
        let options = eframe::NativeOptions {
            renderer,
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([690.0, 680.0])
                .with_min_inner_size([560.0, 460.0])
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
    Err(last_err.expect("没有可用的渲染后端"))
}
