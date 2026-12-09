//! 纯 Rust 原生 Markdown 编辑器（egui/eframe）。
//!
//! 旧架构（Vue 3 + TypeScript + Vite 5 + Electron）在这里被整体替换：
//! 没有 WebView、没有 JavaScript、没有 Node —— 窗口、排版、预览、文件 IO 全是 Rust。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
#[cfg(windows)]
mod winbg;
mod assets;
mod dialogs;
mod editor;
mod fonts;
mod preview;
mod selftest;
mod split;
mod view;

fn main() -> eframe::Result<()> {
    // release 版没有控制台（windows_subsystem = "windows"），panic 会无声无息；
    // 把 panic 落到临时目录的日志里，排查时不至于两眼一抹黑。
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let path = std::env::temp_dir().join("md-app-panic.log");
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let message = match info.payload().downcast_ref::<&str>() {
            Some(text) => (*text).to_string(),
            None => match info.payload().downcast_ref::<String>() {
                Some(text) => text.clone(),
                None => "（无法读取 panic 信息）".to_string(),
            },
        };
        let backtrace = std::backtrace::Backtrace::force_capture();
        let _ = std::fs::write(&path, format!("{location}\n{message}\n\n{backtrace}\n"));
        default_hook(info);
    }));

    // 自检用：`--window-size 1200x800` 指定初始窗口尺寸（验证分栏比例随窗口缩放）
    let window_size = window_size_from_args().unwrap_or([1440.0, 900.0]);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size([900.0, 560.0])
            .with_title("Rust Markdown 编辑器")
            .with_icon(window_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "rust-markdown-editor",
        options,
        Box::new(|cc| Ok(Box::new(app::MdApp::new(cc)))),
    )
}

/// 任务栏/标题栏用的图标（编译期嵌入 256px PNG，运行时解码成 egui 图标）。
///
/// exe 文件本身的图标由 `build.rs` + `assets/icon/icon.ico` 负责，两者是同源的：
/// 都来自 `assets/icon/icon-1024.png` 的缩放结果。
fn window_icon() -> std::sync::Arc<eframe::egui::IconData> {
    const PNG: &[u8] = include_bytes!("../../../assets/icon/icon-256.png");
    let icon = image::load_from_memory(PNG)
        .ok()
        .map(|img| {
            let rgba = img.to_rgba8();
            let (width, height) = rgba.dimensions();
            eframe::egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            }
        })
        .unwrap_or_else(|| eframe::egui::IconData {
            rgba: vec![0; 4 * 32 * 32],
            width: 32,
            height: 32,
        });
    std::sync::Arc::new(icon)
}

/// 解析 `--window-size 宽x高`（自检用；不写就用默认 1440x900）。
fn window_size_from_args() -> Option<[f32; 2]> {
    let args: Vec<String> = std::env::args().collect();
    let index = args.iter().position(|arg| arg == "--window-size")?;
    let value = args.get(index + 1)?;
    let (width, height) = value.split_once(['x', 'X'])?;
    let width: f32 = width.trim().parse().ok()?;
    let height: f32 = height.trim().parse().ok()?;
    (width >= 320.0 && height >= 320.0).then_some([width, height])
}
