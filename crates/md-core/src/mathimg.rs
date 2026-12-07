//! 数学公式渲染：katex-rs（KaTeX 的 Rust 实现）版式 → 原生位图 / SVG。
//!
//! 对照旧实现：浏览器里的 KaTeX + auto-render 扩展。这里没有 DOM：
//! `katex-native` 把 KaTeX 的 CSS 规则用字体度量算成显示列表，
//! 再直接光栅化（预览）或写成独立 SVG（HTML 导出）。

use std::sync::OnceLock;

use katex_native::katex::KatexContext;
use katex_native::raster::rasterize;
use katex_native::{Color, layout};

use crate::bitmap::Bitmap;

/// 全局 KaTeX 上下文（函数表/符号表，构造一次复用）。
pub fn context() -> &'static KatexContext {
    static CONTEXT: OnceLock<KatexContext> = OnceLock::new();
    CONTEXT.get_or_init(KatexContext::default)
}

fn color(fg: (u8, u8, u8)) -> Color {
    Color {
        r: fg.0,
        g: fg.1,
        b: fg.2,
        a: 255,
    }
}

fn css_color(fg: (u8, u8, u8)) -> String {
    format!("rgb({},{},{})", fg.0, fg.1, fg.2)
}

/// 把 TeX 公式排好版并光栅化为位图。
///
/// * `px_per_em` —— 1em 对应多少像素（一般取当前字号的像素值）
/// * `fg` —— 未被 `\color` 覆盖时的文字颜色
pub fn render(tex: &str, display: bool, px_per_em: f64, fg: (u8, u8, u8)) -> Result<Bitmap, String> {
    let tex = tex.trim();
    if tex.is_empty() {
        return Err("空公式".to_string());
    }
    let laid_out = layout(context(), tex, display).map_err(|err| format!("公式解析失败：{err}"))?;
    let raster = rasterize(&laid_out, px_per_em, color(fg)).ok_or_else(|| "公式为空".to_string())?;
    Ok(Bitmap {
        width: raster.width,
        height: raster.height,
        rgba: raster.rgba,
        premultiplied: false,
        baseline: Some(raster.baseline as f32),
    })
}

/// 把 TeX 公式输出为独立 SVG（自包含 HTML 导出用）。
///
/// `display` 为真时按行间公式排版：`block_width_em` 是可用宽度（em），
/// 公式居中、编号贴右边——与浏览器里 KaTeX 的 display 模式一致。
pub fn svg(
    tex: &str,
    display: bool,
    px_per_em: f64,
    fg: (u8, u8, u8),
    block_width_em: f64,
) -> Result<String, String> {
    let tex = tex.trim();
    if tex.is_empty() {
        return Err("空公式".to_string());
    }
    let laid_out = layout(context(), tex, display).map_err(|err| format!("公式解析失败：{err}"))?;
    let paint = css_color(fg);
    Ok(if display {
        katex_native::svg::to_svg_display(&laid_out, px_per_em, &paint, block_width_em)
    } else {
        katex_native::svg::to_svg(&laid_out, px_per_em, &paint)
    })
}

/// 公式的排版尺寸（em）：(宽, 基线以上高度, 基线以下深度)。
pub fn measure(tex: &str, display: bool) -> Option<(f64, f64, f64)> {
    let laid_out = layout(context(), tex.trim(), display).ok()?;
    Some((laid_out.width, laid_out.height, laid_out.depth))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_inline_formula_to_bitmap() {
        let bitmap = render("a^2+b^2=c^2", false, 18.0, (30, 30, 30)).expect("公式应能渲染");
        assert!(
            bitmap.width > 10 && bitmap.height > 5,
            "位图尺寸异常: {}x{}",
            bitmap.width,
            bitmap.height
        );
        assert_eq!(
            bitmap.rgba.len(),
            (bitmap.width * bitmap.height * 4) as usize
        );
    }

    #[test]
    fn renders_display_formula_to_svg() {
        let svg = svg("\\int_0^1 x^2\\,dx = \\frac{1}{3}", true, 20.0, (0, 0, 0), 40.0)
            .expect("公式应能出 SVG");
        assert!(
            svg.contains("<svg"),
            "SVG 输出异常: {}",
            &svg[..svg.len().min(120)]
        );
    }

    #[test]
    fn measures_formula() {
        let (width, height, depth) = measure("x", false).expect("应能量出尺寸");
        assert!(width > 0.0 && height > 0.0 && depth >= 0.0);
    }

    #[test]
    fn rejects_empty_formula() {
        assert!(render("   ", false, 16.0, (0, 0, 0)).is_err());
    }
}
