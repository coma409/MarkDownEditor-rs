//! 位图载体：Rust 渲染内核产出、GUI/导出消费的通用像素缓冲。

/// 一张 RGBA 位图。
#[derive(Clone, Debug, PartialEq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    /// 逐行 RGBA 字节（长度 = width * height * 4）
    pub rgba: Vec<u8>,
    /// `true` = 预乘 alpha（tiny-skia/resvg 产出），`false` = 直通 alpha（KaTeX 光栅器产出）
    pub premultiplied: bool,
    /// 基线距顶部的像素数（公式才用得上）
    pub baseline: Option<f32>,
}

impl Bitmap {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0 || self.rgba.is_empty()
    }
}
