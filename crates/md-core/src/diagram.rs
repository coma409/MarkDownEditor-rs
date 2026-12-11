//! 图表渲染：mermaid / plantuml / chart 代码块 → SVG → 位图。
//!
//! 对照旧实现：旧版把 ```plantuml``` 交给 `java -jar plantuml.jar -pipe -tsvg`（还要
//! Graphviz 的 dot.exe），把 ```mermaid``` 交给浏览器里的 mermaid.js。
//! 现在三者都是纯 Rust（`plantuml-core`、`mermaid-svg`、本仓库的 [`crate::chart`]），
//! 都产出 SVG 后用 `resvg` 光栅化。
//!
//! # XY 图表的两条路
//!
//! | 写法 | 引擎 |
//! |---|---|
//! | ` ```xychart ` / ` ```chart ` 里的 Mermaid 方言 | [`crate::chart`]（我们的实现：方言解析、函数采样、标签、图例换列） |
//! | ` ```plantuml ` 里的 `@startchart`，或 ` ```chart ` 里写 PlantUML 方言 | `plantuml-core` 自带的 chart 引擎（0.6.0 起内置，对上游 fixtures 100% 达标） |
//!
//! 也就是说 PlantUML 那套（`bar`/`area`/`scatter`/`stackMode`/`annotation`/`v2-axis`/
//! `orientation`/`pie`/`radar`）只保留 `plantuml-core` 一份实现，我们不再重复实现。

use std::sync::{Arc, OnceLock};

use resvg::tiny_skia;
use resvg::usvg;

use crate::bitmap::Bitmap;
use crate::chart;
use crate::theme::Theme;

/// 支持的图表种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramKind {
    Mermaid,
    Plantuml,
    /// XY 坐标图表：`xychart` / `xychart-beta`（Mermaid 写法）与 `@startchart`（PlantUML 写法）
    Chart,
}

impl DiagramKind {
    /// 按代码块 info string 判断是不是图表。
    ///
    /// 只看**第一个词**：官方写法允许在语言名后面跟参数
    /// （`xychart horizontal`、`mermaid renderer=...`、`plantuml format=svg`），
    /// 整串比对会把它们当成普通代码块。
    pub fn from_lang(lang: &str) -> Option<Self> {
        let word = lang.trim().split_whitespace().next()?.to_ascii_lowercase();
        match word.as_str() {
            "mermaid" => Some(Self::Mermaid),
            "plantuml" | "puml" | "uml" => Some(Self::Plantuml),
            "xychart" | "xychart-beta" | "chart" | "xy" => Some(Self::Chart),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mermaid => "mermaid",
            Self::Plantuml => "plantuml",
            Self::Chart => "chart",
        }
    }
}

/// 把围栏 info string 里的参数并进源码首行（` ```xychart horizontal ` 这种写法）。
///
/// Mermaid 的官方写法是把方向写进块内首行（` ```mermaid ` 里第一行 `xychart horizontal`），
/// 但把参数写在围栏上也常见。这里把参数补成一行 `xychart <参数>`，两种写法都能生效。
/// 没有参数时原样借用，不做多余分配（预览每帧都会调用）。
pub fn chart_source<'a>(lang: &str, code: &'a str) -> std::borrow::Cow<'a, str> {
    let mut words = lang.split_whitespace();
    let _keyword = words.next();
    let rest: Vec<&str> = words.collect();
    if rest.is_empty() {
        return std::borrow::Cow::Borrowed(code);
    }
    // 块内首行已经写了 xychart / orientation 就不再补
    let first_line = code.lines().next().unwrap_or("").trim().to_ascii_lowercase();
    if first_line.starts_with("xychart") || first_line.starts_with("orientation") {
        return std::borrow::Cow::Borrowed(code);
    }
    std::borrow::Cow::Owned(format!("xychart {}\n{code}", rest.join(" ")))
}

/// 图表源码 → SVG 字符串。
pub fn render_svg(kind: DiagramKind, source: &str) -> Result<String, String> {
    render_svg_with_theme(kind, source, &Theme::default())
}

/// 同上，但颜色跟随给定主题（HTML 导出与预览共用）。
pub fn render_svg_with_theme(
    kind: DiagramKind,
    source: &str,
    theme: &Theme,
) -> Result<String, String> {
    match kind {
        DiagramKind::Mermaid => {
            mermaid_svg::render(source).map_err(|err| format!("Mermaid 渲染失败：{err:?}"))
        }
        DiagramKind::Plantuml => {
            // `@startchart` 交给 `plantuml-core` 自己的 chart 引擎（0.6.0 起已内置，PLAN 里
            // CHART 类 fixtures 217/217 达标）——保真度贴近上游 Java 版。
            // 我们自研的 `chart` 内核只负责 Mermaid 方言（`xychart`）与它没有的扩展
            // （函数采样、图例换列等），不再拦截 PlantUML 写法。
            plantuml_core::render(source).map_err(|err| format!("PlantUML 渲染失败：{err:?}"))
        }
        DiagramKind::Chart => {
            // PlantUML 方言（`@startchart` / `h-axis` / `pie` …）交回 plantuml-core：
            // 那套图表它有完整实现，我们只保留 Mermaid 方言与自己的扩展。
            if is_plantuml_chart(source) {
                let wrapped = plantuml_chart_source(source);
                plantuml_core::render(&wrapped)
                    .map_err(|err| format!("PlantUML 图表渲染失败：{err:?}"))
            } else {
                chart::render_svg(source, theme)
            }
        }
    }
}

/// 判断一段图表源码是不是 PlantUML 方言。
///
/// 判据只看**首行关键字**与包装行，不猜内容：`@startchart` / `h-axis` / `v-axis` /
/// `v2-axis` / `a-axis` / `r-axis` / `pie` / `radar` / `stackMode` / `annotation` /
/// `orientation` / `area` / `scatter`。
pub fn is_plantuml_chart(source: &str) -> bool {
    const KEYWORDS: [&str; 16] = [
        "h-axis",
        "haxis",
        "v-axis",
        "vaxis",
        "v2-axis",
        "a-axis",
        "r-axis",
        "pie",
        "radar",
        "stackmode",
        "annotation",
        "orientation",
        "area",
        "scatter",
        "@startchart",
        "startchart",
    ];
    // 扫**每一行**的首词：`stackMode` / `annotation` / `orientation` 这类语句常出现在中段，
    // 只看前三行会漏掉，然后被我们的 Mermaid 解析器当成错误。
    source
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(400)
        .filter_map(|line| line.split_whitespace().next())
        .map(|word| word.to_ascii_lowercase())
        .any(|word| KEYWORDS.contains(&word.as_str()))
}

/// 把 PlantUML 方言包成 `@startchart … @endchart`（已经是完整写法的原样返回）。
fn plantuml_chart_source(source: &str) -> std::borrow::Cow<'_, str> {
    if source.contains("@startchart") || source.contains("@startuml") {
        return std::borrow::Cow::Borrowed(source);
    }
    std::borrow::Cow::Owned(format!("@startchart\n{source}\n@endchart\n"))
}

/// 渲染并返回**排版出的逻辑尺寸**——预览要在光栅化完成前拿它精确占位。
pub fn render_svg_sized(
    kind: DiagramKind,
    source: &str,
    theme: &Theme,
) -> Result<(String, f32, f32), String> {
    if kind == DiagramKind::Chart && !is_plantuml_chart(source) {
        return chart::render_svg_sized(source, theme);
    }
    let svg = render_svg_with_theme(kind, source, theme)?;
    let tree = usvg::Tree::from_str(&svg, &usvg_options(), &usvg_resolvers())
        .map_err(|err| format!("SVG 解析失败：{err}"))?;
    let size = tree.size();
    Ok((svg, size.width().round(), size.height().round()))
}

pub(crate) fn font_db() -> &'static Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

/// usvg 0.51 起字体不再挂在 `Options` 上，而是作为 `Resolvers.font` 传入；
/// 这里复用同一份 fontdb（图表测量与光栅化必须同源，否则量出来的宽度画不出来）。
fn font_resolver() -> &'static usvg::FontdbResolver {
    static RESOLVER: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    RESOLVER.get_or_init(|| usvg::FontdbResolver::new(|| font_db().clone()))
}

fn usvg_options() -> usvg::Options {
    usvg::Options::default()
}

fn usvg_resolvers() -> usvg::Resolvers<'static> {
    usvg::Resolvers {
        font: font_resolver(),
        ..usvg::Resolvers::default()
    }
}

/// SVG → 位图。`scale` 为像素倍率（1.0 = 按 SVG 自身尺寸）。
pub fn rasterize_svg(svg: &str, scale: f32) -> Result<Bitmap, String> {
    let options = usvg_options();
    let tree = usvg::Tree::from_str(svg, &options, &usvg_resolvers())
        .map_err(|err| format!("SVG 解析失败：{err}"))?;
    let size = tree.size();
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let width = (size.width() * scale).ceil().max(1.0) as u32;
    let height = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| format!("位图分配失败：{width}x{height}"))?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Ok(Bitmap {
        width,
        height,
        rgba: pixmap.take(),
        premultiplied: true,
        baseline: None,
    })
}

/// 图表源码一路渲染到位图。
pub fn render_bitmap(kind: DiagramKind, source: &str, scale: f32) -> Result<Bitmap, String> {
    let svg = render_svg(kind, source)?;
    rasterize_svg(&svg, scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_diagram_languages() {
        assert_eq!(DiagramKind::from_lang("mermaid"), Some(DiagramKind::Mermaid));
        assert_eq!(DiagramKind::from_lang("plantuml"), Some(DiagramKind::Plantuml));
        assert_eq!(DiagramKind::from_lang("puml"), Some(DiagramKind::Plantuml));
        assert_eq!(DiagramKind::from_lang("xychart"), Some(DiagramKind::Chart));
        assert_eq!(DiagramKind::from_lang("chart"), Some(DiagramKind::Chart));
        // 语言名后面带参数（官方写法：`xychart horizontal`）
        assert_eq!(
            DiagramKind::from_lang("xychart horizontal"),
            Some(DiagramKind::Chart)
        );
        assert_eq!(
            DiagramKind::from_lang("  xychart-beta  "),
            Some(DiagramKind::Chart)
        );
        assert_eq!(DiagramKind::from_lang("rust"), None);
    }

    #[test]
    fn chart_source_merges_fence_parameters() {
        // 无参数：原样借用，不分配
        assert!(matches!(
            chart_source("xychart", "title t\nbar [1]\n"),
            std::borrow::Cow::Borrowed(_)
        ));
        // 参数并成首行
        assert_eq!(
            chart_source("xychart horizontal", "title t\nbar [1]\n").as_ref(),
            "xychart horizontal\ntitle t\nbar [1]\n"
        );
        // 块内首行已有 xychart 时不重复补
        assert_eq!(
            chart_source("chart horizontal", "xychart vertical\ntitle t\n").as_ref(),
            "xychart vertical\ntitle t\n"
        );
    }

    #[test]
    fn renders_xy_chart_and_routes_startchart() {
        let source = "xychart\nx-axis [甲, 乙, 丙]\ny-axis 0 --> 10\nbar \"数据\" [3, 7, 5]\n";
        let svg = render_svg(DiagramKind::Chart, source).expect("图表应能渲染");
        assert!(svg.contains("<svg") && svg.contains("数据"));
        let bitmap = rasterize_svg(&svg, 1.0).expect("图表 SVG 应能光栅化");
        assert!(bitmap.width > 300 && bitmap.height > 120);

        // ```plantuml``` 里写 @startchart 也要能出图（plantuml-core 不支持它）
        let routed = render_svg(
            DiagramKind::Plantuml,
            "@startchart\nh-axis [A, B]\nv-axis 0 --> 10\nbar [1, 2]\n@endchart\n",
        )
        .expect("应转交自实现的图表内核");
        assert!(routed.contains("<rect"));
    }

    #[test]
    fn renders_mermaid_flowchart() {
        let svg = render_svg(DiagramKind::Mermaid, "flowchart TD\nA[开始] --> B{判断}\nB -->|是| C[结束]\n")
            .expect("mermaid 应能渲染");
        assert!(svg.contains("<svg"), "{}", &svg[..svg.len().min(160)]);
        let bitmap = rasterize_svg(&svg, 1.0).expect("mermaid SVG 应能光栅化");
        assert!(bitmap.width > 10 && bitmap.height > 10);
    }

    #[test]
    fn renders_mermaid_sequence() {
        let svg = render_svg(
            DiagramKind::Mermaid,
            "sequenceDiagram\nparticipant A\nparticipant B\nA->>B: 你好\nB-->>A: 收到\n",
        )
        .expect("时序图应能渲染");
        assert!(svg.starts_with("<svg") || svg.contains("<svg"));
    }

    #[test]
    fn renders_plantuml_sequence_and_class() {
        let seq = render_svg(
            DiagramKind::Plantuml,
            "@startuml\nAlice -> Bob: hi\nBob --> Alice: ok\n@enduml\n",
        )
        .expect("plantuml 时序图应能渲染");
        assert!(seq.contains("<svg"), "{}", &seq[..seq.len().min(160)]);

        let class = render_svg(
            DiagramKind::Plantuml,
            "@startuml\nclass A {\n+x()\n}\nclass B\nA <|-- B\n@enduml\n",
        )
        .expect("plantuml 类图应能渲染");
        assert!(class.contains("<svg"));

        let bitmap = rasterize_svg(&seq, 1.0).expect("plantuml SVG 应能光栅化");
        assert!(bitmap.width > 10 && bitmap.height > 10);
    }

    #[test]
    fn reports_parse_errors() {
        assert!(render_svg(DiagramKind::Plantuml, "这不是 plantuml").is_err());
    }
}
