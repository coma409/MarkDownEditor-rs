//! 图表渲染：mermaid / plantuml 代码块 → SVG → 位图。
//!
//! 对照旧实现：旧版把 ```plantuml``` 交给 `java -jar plantuml.jar -pipe -tsvg`（还要
//! Graphviz 的 dot.exe），把 ```mermaid``` 交给浏览器里的 mermaid.js。
//! 现在两者都是纯 Rust：`plantuml-core`、`mermaid-svg`，产出 SVG 后用 `resvg` 光栅化。

use std::sync::{Arc, OnceLock};

use resvg::tiny_skia;
use resvg::usvg;

use crate::bitmap::Bitmap;

/// 支持的图表种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagramKind {
    Mermaid,
    Plantuml,
}

impl DiagramKind {
    /// 按代码块 info string 判断是不是图表。
    pub fn from_lang(lang: &str) -> Option<Self> {
        match lang.trim().to_ascii_lowercase().as_str() {
            "mermaid" => Some(Self::Mermaid),
            "plantuml" | "puml" | "uml" => Some(Self::Plantuml),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mermaid => "mermaid",
            Self::Plantuml => "plantuml",
        }
    }
}

/// 图表源码 → SVG 字符串。
pub fn render_svg(kind: DiagramKind, source: &str) -> Result<String, String> {
    match kind {
        DiagramKind::Mermaid => {
            mermaid_svg::render(source).map_err(|err| format!("Mermaid 渲染失败：{err:?}"))
        }
        DiagramKind::Plantuml => plantuml_core::render(source)
            .map_err(|err| format!("PlantUML 渲染失败：{err:?}")),
    }
}

fn font_db() -> &'static Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
}

fn usvg_options() -> usvg::Options<'static> {
    let mut options = usvg::Options::default();
    options.fontdb = font_db().clone();
    options
}

/// SVG → 位图。`scale` 为像素倍率（1.0 = 按 SVG 自身尺寸）。
pub fn rasterize_svg(svg: &str, scale: f32) -> Result<Bitmap, String> {
    let options = usvg_options();
    let tree = usvg::Tree::from_str(svg, &options).map_err(|err| format!("SVG 解析失败：{err}"))?;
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
        assert_eq!(DiagramKind::from_lang("rust"), None);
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
