//! 仅调试构建：设置环境变量 `PATHTRACE_SHOT=<bmp路径>` 后，
//! 程序启动会自动截取自身窗口、写成 BMP 并退出，用于界面核验。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use eframe::egui;

static START: OnceLock<Instant> = OnceLock::new();
static REQUESTED: AtomicBool = AtomicBool::new(false);

fn delay() -> Duration {
    std::env::var("PATHTRACE_SHOT_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_millis(1200))
}

pub fn maybe_capture(ctx: &egui::Context) {
    let Ok(path) = std::env::var("PATHTRACE_SHOT") else {
        return;
    };
    let start = *START.get_or_init(Instant::now);

    if let Some(image) = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    }) {
        match save_bmp(&path, &image) {
            Ok(()) => eprintln!("screenshot saved: {path}"),
            Err(e) => eprintln!("screenshot failed: {e}"),
        }
        std::process::exit(0);
    }

    if start.elapsed() > delay() && !REQUESTED.swap(true, Ordering::SeqCst) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
    }
    ctx.request_repaint_after(Duration::from_millis(120));
}

fn save_bmp(path: &str, img: &egui::ColorImage) -> std::io::Result<()> {    let w = img.width() as i32;
    let h = img.height() as i32;
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in (0..h as usize).rev() {
        for x in 0..w as usize {
            let p = img.pixels[y * w as usize + x];
            data.extend_from_slice(&[p.b(), p.g(), p.r(), 255]);
        }
    }

    let mut out = Vec::with_capacity(54 + data.len());
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + data.len()) as u32).to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40i32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    out.extend_from_slice(&data);
    std::fs::write(path, out)
}
