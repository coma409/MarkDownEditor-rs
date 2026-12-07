//! `md-core` —— Markdown 编辑器 Demo 的纯 Rust 渲染内核。
//!
//! 旧架构里这些工作分散在：marked（Markdown）、KaTeX（数学）、mermaid.js（图表）、
//! 主进程 spawn `java -jar plantuml.jar`（PlantUML）、prismjs（高亮）、DOMPurify（净化）。
//! 现在全部由本 crate 用纯 Rust 实现完成，GUI 与 HTML 导出共用同一套解析结果。
//!
//! ```
//! let blocks = md_core::markdown::parse("# 标题\n\n行内 $a^2$ 公式\n");
//! let html = md_core::html::document(&blocks, &md_core::html::HtmlExportOptions::default());
//! assert!(html.contains("<h1>标题</h1>"));
//! ```

pub mod ast;
pub mod bitmap;
pub mod diagram;
pub mod doc;
pub mod highlight;
pub mod html;
pub mod markdown;
pub mod mathimg;
pub mod search;
pub mod theme;

pub use ast::{Align, Block, Cell, Inline, ListItem, code_lang, inlines_text};
pub use bitmap::Bitmap;
pub use diagram::DiagramKind;
pub use doc::Document;
pub use html::HtmlExportOptions;
pub use theme::{Rgb, Theme};

/// 解析一段 Markdown（便捷入口）。
pub fn parse(markdown: &str) -> Vec<Block> {
    markdown::parse(markdown)
}

/// 解析并导出为自包含 HTML（便捷入口）。
pub fn to_html(markdown: &str, title: &str) -> String {
    html::render_markdown(markdown, title)
}

#[cfg(test)]
mod tests {
    #[test]
    fn end_to_end_pipeline_works() {
        let md = "\
# 演示

| 名称 | 值 |
| :--- | ---: |
| 甲 | 1 |

行内公式 $e^{i\\pi}+1=0$。

```rust
fn main() { println!(\"hi\"); }
```

```mermaid
flowchart LR
A --> B
```
";
        let blocks = crate::parse(md);
        assert!(blocks.len() >= 4);
        let html = crate::to_html(md, "演示");
        assert!(html.contains("<table>"));
        assert!(html.contains("<svg"));
        // 代码高亮会把 "fn main()" 拆成多个 span，这里只校验关键词出现
        assert!(html.contains("main"));
    }
}

#[cfg(test)]
mod fingerprint_tests {
    use super::parse;

    #[test]
    fn same_content_same_fingerprint() {
        let a = parse("段落一\n\n## 标题\n\n```rust\nlet x = 1;\n```\n");
        let b = parse("段落一\n\n## 标题\n\n```rust\nlet x = 1;\n```\n");
        let fa: Vec<u64> = a.iter().map(|block| block.fingerprint()).collect();
        let fb: Vec<u64> = b.iter().map(|block| block.fingerprint()).collect();
        assert_eq!(fa, fb, "相同内容必须得到相同指纹");
    }

    #[test]
    fn changed_block_changes_only_its_fingerprint() {
        let a = parse("第一段\n\n第二段\n\n第三段\n");
        let b = parse("第一段\n\n第二段改了\n\n第三段\n");
        let fa: Vec<u64> = a.iter().map(|block| block.fingerprint()).collect();
        let fb: Vec<u64> = b.iter().map(|block| block.fingerprint()).collect();
        assert_eq!(fa[0], fb[0], "第一段没变，指纹应一致");
        assert_ne!(fa[1], fb[1], "第二段变了，指纹应变化");
        assert_eq!(fa[2], fb[2], "第三段没变，指纹应一致");
    }

    #[test]
    fn fingerprint_sees_code_and_math_changes() {
        let a = parse("```rust\nlet x = 1;\n```\n");
        let b = parse("```rust\nlet x = 2;\n```\n");
        assert_ne!(a[0].fingerprint(), b[0].fingerprint());
        let c = parse("$a^2$\n");
        let d = parse("$a^3$\n");
        assert_ne!(c[0].fingerprint(), d[0].fingerprint());
    }
}
