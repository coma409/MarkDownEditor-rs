//! 纯 Rust 原生 Markdown 编辑器（egui/eframe）。
//!
//! 旧架构（Vue 3 + TypeScript + Vite 5 + Electron）在这里被整体替换：
//! 没有 WebView、没有 JavaScript、没有 Node —— 窗口、排版、预览、文件 IO 全是 Rust。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod dialogs;
mod editor;
mod fonts;
mod preview;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([900.0, 560.0])
            .with_title("Rust Markdown 编辑器"),
        ..Default::default()
    };
    eframe::run_native(
        "rust-markdown-editor",
        options,
        Box::new(|cc| Ok(Box::new(app::MdApp::new(cc)))),
    )
}
