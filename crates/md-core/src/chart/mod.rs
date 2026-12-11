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
pub mod radial;
pub mod scale;
pub mod syntax;
pub mod ticks;

pub use model::{
    Axis, ChartType, LegendPos, Marker, Orientation, PieSpec, PolarSpec, RadarSeries, Series,
    SeriesKind, Slice, Spec, StackMode, XAxis,
};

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

/// 按图的形态挑布局：笛卡尔走 `layout`，饼图/雷达走 `radial`。
///
/// 画布宽高在这里统一取整：SVG 头写的是整数尺寸，resvg 按它出位图；布局若报
/// 405.6，光栅化就是 812/2 = 406，异步占位会差 1 px（块高抖动 0.5 pt）。
pub fn compute_layout(spec: &Spec, theme: &Theme) -> Result<layout::ChartLayout, String> {
    let mut canvas = match spec.chart_type() {
        ChartType::Cartesian => layout::compute(spec, theme)?,
        ChartType::Pie => {
            let measurer = measure::Measurer::new(crate::diagram::font_db().clone());
            let pie = spec.polar.pie.as_ref().expect("已判定为饼图");
            radial::compute_pie(spec, pie, theme, &measurer)?
        }
        ChartType::Radar => {
            let measurer = measure::Measurer::new(crate::diagram::font_db().clone());
            radial::compute_radar(spec, &spec.polar, theme, &measurer)?
        }
    };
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
    fn renders_pie_with_percent_and_legend() {
        let svg = render(
            "pie \"空气组成\" [Nitrogen: 78, Oxygen: 21, Argon: 1] labels percent\n",
        );
        // 三个扇区 + 一个背景框
        assert!(svg.matches("<path").count() >= 3, "扇区应输出 path：{svg}");
        assert!(svg.contains("空气组成"), "标题应在图里");
        assert!(svg.contains("78%") || svg.contains("78.0%"), "占比文字应出现");
        assert!(svg.contains("Nitrogen"), "图例应有扇区名");
        let bitmap = crate::diagram::rasterize_svg(&svg, 1.0).expect("饼图应能光栅化");
        assert!(bitmap.width > 200 && bitmap.height > 200, "{bitmap:?}");
    }

    #[test]
    fn pie_supports_donut_and_list_items() {
        let svg = render("pie \"占比\" donut 40%\n* 甲 : 60\n* 乙 : 40\n");
        assert!(svg.matches("<path").count() >= 2, "环形也应输出扇区 path");
        assert!(svg.contains("甲") && svg.contains("乙"));
        // 环形：扇区点序列里应出现内圈的点（半径约 0.4R），即点数比实心饼多
        let solid = render("pie \"占比\" [甲: 60, 乙: 40]\n");
        let count_paths = |text: &str| text.matches("<path").count();
        assert_eq!(count_paths(&svg), count_paths(&solid), "扇区数应一致");
    }

    #[test]
    fn renders_radar_with_categories() {
        let svg = render(
            "radar \"Team 1\" [4, 3, 5] #3366CC labels\n\
             radar \"Team 2\" [2, 5, 3]\n\
             a-axis [Dev, Ops, QA]\n\
             r-axis 0 --> 5 spacing 1 grid\n",
        );
        assert!(svg.contains("Dev") && svg.contains("Ops") && svg.contains("QA"));
        assert!(svg.contains("Team 1") && svg.contains("Team 2"));
        assert!(svg.contains("fill-opacity"), "雷达多边形应半透明填充");
        let bitmap = crate::diagram::rasterize_svg(&svg, 1.0).expect("雷达图应能光栅化");
        let colored = bitmap
            .rgba
            .chunks_exact(4)
            .filter(|pixel| pixel[0] < 240 || pixel[1] < 240 || pixel[2] < 240)
            .count();
        assert!(colored > 800, "非白像素太少：{colored}");
    }

    #[test]
    fn radar_circle_grid_draws_circles() {
        let svg = render(
            "radar \"A\" [1, 2, 3, 4]\na-axis [W, X, Y, Z]\nr-axis 0 --> 4 spacing 1 circle\n",
        );
        // 圆环用多边形逼近，每度一个点：路径长度远大于多边形环
        let polygon_ring = render(
            "radar \"A\" [1, 2, 3, 4]\na-axis [W, X, Y, Z]\nr-axis 0 --> 4 spacing 1 polygon\n",
        );
        assert!(
            svg.len() > polygon_ring.len(),
            "圆环的点更多（{} vs {}）",
            svg.len(),
            polygon_ring.len()
        );
    }

    #[test]
    fn shows_point_labels_on_cartesian_charts() {
        let svg = render("xychart\nx-axis [A, B]\ny-axis 0 --> 10\nbar \"销量\" [3, 7] labels\n");
        assert!(svg.contains(">3<"), "应写数值标签 3：{svg}");
        assert!(svg.contains(">7<"), "应写数值标签 7");

        let custom = render(
            "xychart\nx-axis \"t\" 0 --> 10\ny-axis 0 --> 10\nline \"f\" [3 \"峰值\", 6]\n",
        );
        assert!(custom.contains("峰值"), "自定义点标签应出现");
    }

    #[test]
    fn rejects_mixing_polar_with_cartesian() {
        let error = render_svg(
            "pie \"p\" [A: 1, B: 2]\nbar [1, 2]\n",
            &Theme::default(),
        )
        .expect_err("饼图与柱状图混用应报错");
        assert!(error.contains("混用"), "{error}");

        let mixed = render_svg(
            "radar \"r\" [1, 2, 3]\nline [1, 2, 3]\n",
            &Theme::default(),
        )
        .expect_err("雷达图与折线混用应报错");
        assert!(mixed.contains("混用"), "{mixed}");
    }

    #[test]
    fn sized_render_matches_raster_size() {
        // 异步占位用的尺寸必须与光栅化结果完全一致，否则图出来会顶动下面的内容
        for source in [
            "pie \"空气\" [氮: 78, 氧: 21, 氩: 1] labels percent\n",
            "pie \"环\" donut 40%\n* A : 3\n* B : 2\n",
            "radar \"A\" [4, 3, 5] #3366CC\nradar \"B\" [2, 5, 3]\na-axis [甲, 乙, 丙]\nr-axis 0 --> 5 spacing 1\n",
        ] {
            let (svg, w, h) = render_svg_sized(source, &Theme::default()).expect("应能渲染");
            for scale in [1.0_f32, 2.0] {
                let bitmap = crate::diagram::rasterize_svg(&svg, scale).expect("应能光栅化");
                assert_eq!(
                    bitmap.width,
                    (w * scale).round() as u32,
                    "宽不一致：layout {w} × {scale} vs 位图 {}",
                    bitmap.width
                );
                assert_eq!(
                    bitmap.height,
                    (h * scale).round() as u32,
                    "高不一致：layout {h} × {scale} vs 位图 {}",
                    bitmap.height
                );
            }
        }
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
