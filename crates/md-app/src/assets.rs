//! 位图资源缓存：公式 / 图表 / 图片 → egui 纹理。
//!
//! 旧版把这些交给浏览器（KaTeX 的 DOM、mermaid 的 SVG、img 标签）。原生渲染没有浏览器，
//! 所以这里负责把 Rust 内核产出的像素上传成 GPU 纹理，并按"内容哈希"缓存，
//! 避免每次重绘都重新排版/光栅化。

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use eframe::egui;
use md_core::{Bitmap, DiagramKind};

/// 已上传的一张纹理。
#[derive(Clone)]
pub struct Loaded {
    pub texture: egui::TextureHandle,
    /// 逻辑尺寸（点），已按 `pixels_per_point` 折算
    pub size: egui::Vec2,
    /// 基线距图片顶部的距离（点）——公式才有，用于和正文基线对齐
    pub baseline: Option<f32>,
}

enum Entry {
    Ready(Loaded),
    Failed(String),
}

#[derive(Default)]
pub struct AssetCache {
    math: HashMap<u64, Entry>,
    diagrams: HashMap<u64, Entry>,
    images: HashMap<u64, Entry>,
}

fn key(parts: &[&str]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for part in parts {
        part.hash(&mut hasher);
    }
    hasher.finish()
}

fn upload(ctx: &egui::Context, name: &str, bitmap: &Bitmap) -> egui::TextureHandle {
    let image = if bitmap.premultiplied {
        egui::ColorImage::from_rgba_premultiplied(
            [bitmap.width as usize, bitmap.height as usize],
            &bitmap.rgba,
        )
    } else {
        egui::ColorImage::from_rgba_unmultiplied(
            [bitmap.width as usize, bitmap.height as usize],
            &bitmap.rgba,
        )
    };
    ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
}

fn loaded(ctx: &egui::Context, bitmap: &Bitmap) -> Loaded {
    let ppp = ctx.pixels_per_point().max(0.5);
    Loaded {
        texture: upload(ctx, "md-bitmap", bitmap),
        size: egui::vec2(bitmap.width as f32 / ppp, bitmap.height as f32 / ppp),
        baseline: bitmap.baseline.map(|baseline| baseline / ppp),
    }
}

impl AssetCache {
    /// 公式 → 纹理。`px_per_em` 传"物理像素"值（逻辑字号 × pixels_per_point）。
    pub fn math(
        &mut self,
        ctx: &egui::Context,
        tex: &str,
        display: bool,
        px_per_em: f32,
        color: (u8, u8, u8),
    ) -> Result<Loaded, String> {
        let px = (px_per_em * 4.0).round() / 4.0; // 量化，避免字号微小变化导致缓存爆炸
        let cache_key = key(&[
            "math",
            tex,
            if display { "d" } else { "i" },
            &format!("{px:.2}"),
            &format!("{},{},{}", color.0, color.1, color.2),
        ]);
        match self.math.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return Ok(loaded.clone()),
            Some(Entry::Failed(err)) => return Err(err.clone()),
            None => {}
        }
        match md_core::mathimg::render(tex, display, px as f64, color) {
            Ok(bitmap) => {
                let loaded = loaded(ctx, &bitmap);
                self.math.insert(cache_key, Entry::Ready(loaded.clone()));
                Ok(loaded)
            }
            Err(err) => {
                self.math.insert(cache_key, Entry::Failed(err.clone()));
                Err(err)
            }
        }
    }

    /// 图表 → 纹理。`scale` 传 `pixels_per_point`，保证屏幕上是清晰的。
    pub fn diagram(
        &mut self,
        ctx: &egui::Context,
        kind: DiagramKind,
        source: &str,
        scale: f32,
    ) -> Result<Loaded, String> {
        let scale_q = (scale * 4.0).round() / 4.0;
        let cache_key = key(&["diagram", kind.as_str(), source, &format!("{scale_q:.2}")]);
        match self.diagrams.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return Ok(loaded.clone()),
            Some(Entry::Failed(err)) => return Err(err.clone()),
            None => {}
        }
        match md_core::diagram::render_bitmap(kind, source, scale_q) {
            Ok(bitmap) => {
                let loaded = loaded(ctx, &bitmap);
                self.diagrams.insert(cache_key, Entry::Ready(loaded.clone()));
                Ok(loaded)
            }
            Err(err) => {
                self.diagrams.insert(cache_key, Entry::Failed(err.clone()));
                Err(err)
            }
        }
    }

    /// 本地图片文件 → 纹理（网络图片不加载，只提示）。
    pub fn image_file(&mut self, ctx: &egui::Context, path: &Path) -> Result<Loaded, String> {
        let cache_key = key(&["image", &path.to_string_lossy()]);
        match self.images.get(&cache_key) {
            Some(Entry::Ready(loaded)) => return Ok(loaded.clone()),
            Some(Entry::Failed(err)) => return Err(err.clone()),
            None => {}
        }
        let result = (|| -> Result<Loaded, String> {
            let bytes = std::fs::read(path)
                .map_err(|err| format!("读取图片失败 {}：{err}", path.display()))?;
            let decoded = image::load_from_memory(&bytes)
                .map_err(|err| format!("解码图片失败 {}：{err}", path.display()))?
                .to_rgba8();
            let (width, height) = decoded.dimensions();
            let bitmap = Bitmap {
                width,
                height,
                rgba: decoded.into_raw(),
                premultiplied: false,
                baseline: None,
            };
            Ok(loaded(ctx, &bitmap))
        })();
        match &result {
            Ok(loaded) => {
                self.images
                    .insert(cache_key, Entry::Ready(loaded.clone()));
            }
            Err(err) => {
                self.images
                    .insert(cache_key, Entry::Failed(err.clone()));
            }
        }
        result
    }
}
