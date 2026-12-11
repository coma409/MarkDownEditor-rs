//! XY 坐标图表（```xychart``` 代码块）——**只做 PlantUML 做不到的部分**。
//!
//! # 分工（2026-12 调整）
//!
//! PlantUML 的 `@startchart` 从 `plantuml-core` 0.6 起已内置（`bar`/`line`/`area`/`scatter`/
//! `stackMode`/`annotation`/`v2-axis`/`orientation`/`pie`/`donut`/`radar`/`ticks`/`spacing`
//! 全都有，且对上游 fixtures 100% 达标），所以那些能力**不再在本模块重复实现**：
//! ` ```plantuml ` 围栏里的 `@startchart` 直接交给 `plantuml-core`（见 `diagram.rs` 的路由）。
//!
//! 本模块保留的是 plantuml-core 给不了的：
//!
//! | 模块 | 职责 | 对照 |
//! |---|---|---|
//! | [`syntax`] | Mermaid `xychart` 方言 → [`model::Spec`] | `diagram-xychart/grammar/xychart.ebnf` |
//! | [`model`] | 数据模型 | `diagram-xychart/src/model.ts` |
//! | [`ticks`] | 刻度算法（d3 `ticks` / `nice`） | `layout/scale.ts` |
//! | [`scale`] | 线性 / 类目映射 | `layout/scale.ts` |
//! | [`measure`] | 文本测量（fontdb + rustybuzz） | `layout/text.ts`（它注入 measurer） |
//! | [`expr`] | 一元函数表达式（函数采样，**我们的扩展**） | PlantUML 无此能力 |
//! | [`layout`] | 先测量再分配空间 | `layout/layout.ts` |
//! | [`paint`] | 输出 SVG | `render/render.ts` |
//!
//! 我们相对两个上游的净增量：Mermaid 方言、函数采样 `(t, 0.5*t*t) samples 41`、
//! 数值/逐点标签、图例自动换列换行、跟随主题配色、异步光栅化。

pub mod expr;
pub mod layout;
pub mod measure;
pub mod model;
pub mod paint;
pub mod scale;
pub mod syntax;
pub mod ticks;

pub use model::{Axis, FunctionSeries, LegendPos, Series, SeriesKind, Spec, XAxis};

use crate::theme::Theme;

/// 图表源码 → SVG 字符串。
pub fn render_svg(source: &str, theme: &Theme) -> Result<String, String> {
    render_svg_sized(source, theme).map(|(svg, _, _)| svg)
}

/// 同上，同时返回排版出的逻辑宽高——预览要拿它在光栅化完成前**精确占位**。
pub fn render_svg_sized(source: &str, theme: &Theme) -> Result<(String, f32, f32), String> {
    let spec = syntax::parse(source)?;
    let layout = compute_layout(&spec, theme)?;
    let svg = paint::render(&layout, theme);
    Ok((svg, layout.width, layout.height))
}

/// `Spec` → 布局。画布宽高在这里统一取整：SVG 头写的是整数尺寸，resvg 按它出位图；
/// 布局若报 405.6，光栅化就是 812/2 = 406，异步占位会差 1 px（块高抖动 0.5 pt）。
pub fn compute_layout(spec: &Spec, theme: &Theme) -> Result<layout::ChartLayout, String> {
    let mut canvas = layout::compute(spec, theme)?;
    canvas.width = canvas.width.round().max(1.0);
    canvas.height = canvas.height.round().max(1.0);
    Ok(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(source: &str) -> String {
        render_svg(source, &Theme::default()).expect("应能渲染")
    }

    #[test]
    fn renders_bar_and_line_with_legend() {
        let svg = render(
            "xychart\ntitle 季度营收\nx-axis \"季度\" [Q1, Q2, Q3, Q4]\ny-axis \"金额\" 0 --> 100\n\
             bar \"营收\" [45, 62, 58, 70] #3498db\nline \"目标\" [50, 55, 60, 65] #e74c3c\nlegend right\n",
        );
        assert!(svg.starts_with("<svg"));
        assert!(svg.ends_with("</svg>"));
        assert!(svg.contains("季度营收") && svg.contains("Q1") && svg.contains("营收"));
        // 背景 1 + 柱子 4 + 图例里「柱」那一条的色块 1（折线图例是 line+circle）
        assert_eq!(svg.matches("<rect").count(), 6, "{}", &svg[..svg.len().min(120)]);
        assert!(svg.contains("#3498db") && svg.contains("#e74c3c"));
        let bitmap = crate::diagram::rasterize_svg(&svg, 1.0).expect("应能光栅化");
        assert!(bitmap.width > 300 && bitmap.height > 150, "{bitmap:?}");
    }

    #[test]
    fn renders_function_sampling_and_labels() {
        let svg = render(
            "xychart\ntitle 函数\nx-axis \"t\" -6.5 --> 6.5\ny-axis \"f(t)\" -1.5 --> 1.5\n\
             line \"sin\" (t, sin(t)) samples 121 #3498db\nline \"cos\" (t, cos(t)) samples 121 #e74c3c\n",
        );
        assert_eq!(svg.matches("<path").count(), 2, "两条折线");
        let labelled = render("xychart\nx-axis [A, B]\ny-axis 0 --> 10\nbar \"s\" [5 \"峰值\", 6] labels\n");
        assert!(labelled.contains("峰值"));
        let values = render("xychart\nx-axis [A, B]\ny-axis 0 --> 10\nline \"l\" [3, 4] labels\n");
        assert!(values.contains(">3<") && values.contains(">4<"), "{values}");
    }

    #[test]
    fn sized_render_matches_raster_size() {
        let source = "xychart\nx-axis [Q1, Q2]\ny-axis 0 --> 100\nbar \"s\" [45, 62]\nlegend right\n";
        let (svg, w, h) = render_svg_sized(source, &Theme::default()).expect("应能渲染");
        for scale in [1.0_f32, 2.0] {
            let bitmap = crate::diagram::rasterize_svg(&svg, scale).expect("应能光栅化");
            assert_eq!(bitmap.width, (w * scale).round() as u32, "宽不一致");
            assert_eq!(bitmap.height, (h * scale).round() as u32, "高不一致");
        }
    }

    #[test]
    fn plantuml_dialect_is_rejected_with_a_hint() {
        let error = render_svg("pie \"share\" [A: 1, B: 2]\n", &Theme::default()).expect_err("应报错");
        assert!(error.contains("plantuml"), "{error}");
    }
}
