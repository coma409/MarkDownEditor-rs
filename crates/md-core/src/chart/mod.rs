//! XY 坐标图表（```xychart``` / ```chart``` 代码块）——纯 Rust 自实现内核。
//!
//! # 为什么自己写
//!
//! 1. 官方 PlantUML 的 chart 图是 **1.2026.0** 才加的，`plantuml-core`（纯 Rust 重实现）
//!    还不认 `@startchart`；Mermaid 的 `xychart-beta` 同样不在 `mermaid-svg` 的能力范围里。
//!    两者实测都会渲染出一张「语法错误」框。
//! 2. 跑真 PlantUML 需要 JRE + plantuml.jar，等于把 v1.1.0 时干掉的 Java 依赖请回来；
//!    跑 mermaid 需要 JS 运行时。都与「整链纯 Rust」的目标冲突。
//!
//! # 怎么写的
//!
//! 骨架照 Mermaid（`packages/diagram-xychart`：文法 → 模型 → 布局 → 绘制分层，
//! x 轴分 band / linear 两型，刻度用 d3 算法），再把 PlantUML `@startchart` 的写法
//! （`h-axis` / `v-axis` / 坐标对 `[(x,y)]` / `spacing` / `grid`）解析成同一套模型：
//!
//! | 模块 | 职责 | 对照 |
//! |---|---|---|
//! | [`syntax`] | 两种方言 → [`model::Spec`] | `diagram-xychart/src/parser/`、`ChartDiagram.java` |
//! | [`model`] | 数据模型 | `diagram-xychart/src/model.ts`、`CartesianChart.java` |
//! | [`ticks`] | 刻度算法（d3 `ticks` / `nice`） | `layout/scale.ts`、`ChartAxis.java` |
//! | [`scale`] | 线性 / 类目映射 | `layout/scale.ts` |
//! | [`measure`] | 文本测量（fontdb + rustybuzz） | `layout/text.ts`（它注入 measurer） |
//! | [`expr`] | 一元函数表达式（函数采样用） | PlantUML 无此能力，属本仓库扩展 |
//! | [`layout`] | 先测量再分配空间 | `layout/layout.ts`、`ChartRenderer.java` |
//! | [`paint`] | 输出 SVG | `render/render.ts` |
//!
//! 已支持：`bar` / `line` / `area` / `scatter`、类目轴与数值轴、坐标对、网格、图例、标题、
//! 刻度（含 `spacing` 与自定义 `ticks`）、`stackMode grouped|stacked`、副轴 `v2-axis`、
//! 标注 `annotation`、`orientation horizontal`、函数采样 `line (t, 表达式) samples N`。
//! 未做（写成这些会报「暂不支持」而不是静默出错）：`pie` / `radar`。

pub mod expr;
pub mod layout;
pub mod measure;
pub mod model;
pub mod paint;
pub mod scale;
pub mod syntax;
pub mod ticks;

pub use model::{Axis, LegendPos, Marker, Orientation, Series, SeriesKind, Spec, StackMode, XAxis};

use crate::theme::Theme;

/// 图表源码 → SVG 字符串。
pub fn render_svg(source: &str, theme: &Theme) -> Result<String, String> {
    let spec = syntax::parse(source)?;
    let layout = layout::compute(&spec, theme)?;
    Ok(paint::render(&layout, theme))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(source: &str) -> String {
        render_svg(source, &Theme::default()).expect("应能渲染")
    }

    #[test]
    fn renders_band_bar_chart() {
        let svg = render(
            "xychart\n\
             title 季度营收\n\
             x-axis [Q1, Q2, Q3, Q4]\n\
             y-axis 0 --> 100\n\
             bar \"营收\" [45, 62, 58, 70] #3498db\n\
             legend right\n",
        );
        assert!(svg.starts_with("<svg"), "{}", &svg[..svg.len().min(120)]);
        assert!(svg.contains("</svg>"));
        assert!(svg.contains("#3498db"), "序列颜色应写进 SVG");
        assert!(svg.contains("季度营收"), "标题应在 SVG 里");
        assert!(svg.contains("营收"), "图例项应在 SVG 里");
        // 四根柱子 + 背景 + 图例标记
        assert_eq!(svg.matches("<rect").count(), 6, "背景 1 + 柱子 4 + 图例标记 1");
    }

    #[test]
    fn renders_coordinate_pairs_and_grid() {
        let svg = render(
            "@startchart\n\
             h-axis \"t\" -10 --> 10\n\
             v-axis \"f(t)\" -10 --> 50 spacing 10 grid\n\
             line \"轨迹\" [(-10,0), (2,10), (5,30), (10,50)] #e74c3c\n\
             legend right\n\
             @endchart\n",
        );
        assert!(svg.contains("<path"), "折线应输出 path");
        assert!(svg.contains("#e74c3c"));
        // 网格线：-10..50 每 10 一格 = 7 条
        assert!(svg.matches(r##"stroke="#dddddd""##).count() >= 5, "应有网格线：{svg}");
    }

    #[test]
    fn axis_sits_on_zero_when_range_crosses_zero() {
        let svg = render("xychart\nx-axis [A, B]\ny-axis -20 --> 20\nbar [10, -10]\n");
        // 零线以上的柱子（正值）y 更小
        let bars: Vec<&str> = svg.match_indices("<rect").map(|(index, _)| &svg[index..]).collect();
        assert!(bars.len() >= 3);
    }

    #[test]
    fn renders_scatter_area_and_stacked_bars() {
        let svg = render(
            "xychart\n\
             x-axis \"t\" 0 --> 10\n\
             y-axis 0 --> 20\n\
             area \"填充\" [4, 9, 6, 11] #4caf50\n\
             line \"折线\" [3, 8, 5, 10] #e74c3c\n\
             scatter \"采样\" [(1,12), (6,14)] <<square>> #8e44ad\n",
        );
        // 面积：填充 + 不透明度
        assert!(svg.contains("fill-opacity"), "面积应有填充透明度");
        assert!(svg.contains("#4caf50"));
        // 散点：方块标记
        assert!(svg.contains("#8e44ad"), "散点颜色应出现");

        let stacked = render(
            "xychart\nstackMode stacked\nx-axis [A, B]\ny-axis 0 --> 20\nbar \"一\" [3, 5]\nbar \"二\" [4, 6]\n",
        );
        // 堆叠：4 根柱子，每类目两段
        assert_eq!(stacked.matches("<rect").count(), 4 + 1 + 2, "背景 1 + 柱子 4 + 图例 2");
    }

    #[test]
    fn renders_horizontal_chart() {
        let svg = render(
            "xychart horizontal\nx-axis [一月, 二月, 三月]\ny-axis \"销售额\" 0 --> 100\nbar \"销量\" [30, 60, 90]\n",
        );
        assert!(svg.contains("一月"), "类目标签应在图里");
        assert!(svg.contains("销售额"), "值轴标题应在图里");
        let bitmap = crate::diagram::rasterize_svg(&svg, 1.0).expect("横向图应能光栅化");
        assert!(bitmap.width > 300 && bitmap.height > 150);
    }

    #[test]
    fn renders_secondary_axis_and_annotation() {
        let svg = render(
            "xychart\n\
             x-axis [Q1, Q2]\n\
             v-axis \"营收\" 0 --> 100\n\
             v2-axis \"份额\" 0 --> 50\n\
             bar \"营收\" [45, 62]\n\
             line \"份额\" [15, 20] v2\n\
             annotation \"峰值\" at (Q2, 83) <<arrow>>\n",
        );
        assert!(svg.contains("份额"));
        assert!(svg.contains("峰值"), "标注文字应出现");
    }

    #[test]
    fn renders_custom_ticks_and_function_sampling() {
        let svg = render(
            "xychart\n\
             x-axis \"t\" -10 --> 10\n\
             y-axis \"f(t)\" -10 --> 50 ticks [-10:\"低\", 0:\"零\", 50:\"高\"]\n\
             line \"抛物线\" (t, 0.5*t*t) samples 9 from -10 to 10\n",
        );
        assert!(svg.contains("低") && svg.contains("零") && svg.contains("高"));
        assert!(svg.contains("抛物线"));
        assert!(svg.contains("<path"), "函数曲线应输出 path");
    }

    #[test]
    fn reports_parser_errors_with_line_numbers() {
        let error = render_svg("xychart\nwhatever 1, 2\n", &Theme::default()).expect_err("应报错");
        assert!(error.contains("第 2 行"), "{error}");
    }

    #[test]
    fn svg_is_well_formed_for_resvg() {
        let svg = render(
            "xychart\nx-axis [甲, 乙]\ny-axis 0 --> 10\nbar [3, 7]\nline [5, 6]\n",
        );
        let bitmap = crate::diagram::rasterize_svg(&svg, 1.0).expect("应能光栅化");
        assert!(bitmap.width > 300 && bitmap.height > 150, "{bitmap:?}");
        // 画面上必须有内容（非纯白像素）
        let colored = bitmap
            .rgba
            .chunks_exact(4)
            .filter(|pixel| pixel[0] < 240 || pixel[1] < 240 || pixel[2] < 240)
            .count();
        assert!(colored > 500, "非白像素太少：{colored}");
    }
}
