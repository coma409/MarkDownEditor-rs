//! 自包含 HTML 导出（对应旧版 `save-as` 里选 `.html` 的那条路径）。
//!
//! 与旧版的关键差异：旧版导出的是"浏览器渲染结果 + 内联 KaTeX/Prism 的 CSS"，字体仍需
//! 系统里有 KaTeX 字体；这里改成公式直接内联 SVG、代码直接内联着色、图表内联 SVG，
//! 并把 KaTeX 字体以 `@font-face` + base64 嵌入，产出的 HTML **完全自包含**。

use crate::ast::{Align, Block, Cell, Inline, ListItem, code_lang, inlines_text};
use crate::diagram::{self, DiagramKind};
use crate::highlight::{self, escape_html};
use crate::mathimg;
use crate::theme::{Rgb, Theme};

/// 导出参数。
#[derive(Clone, Debug)]
pub struct HtmlExportOptions {
    pub title: String,
    pub theme: Theme,
    /// 公式 SVG 的 1em 像素数（导出固定值，保证缩放前尺寸正常）
    pub math_px: f64,
}

impl Default for HtmlExportOptions {
    fn default() -> Self {
        Self {
            title: "Markdown".to_string(),
            theme: Theme::default(),
            math_px: 18.0,
        }
    }
}

const BODY_FONT: &str = "-apple-system, BlinkMacSystemFont, 'Segoe UI', 'Microsoft YaHei', 'PingFang SC', Roboto, Arial, sans-serif";
const MONO_FONT: &str = "'Cascadia Code', 'Consolas', 'Monaco', 'Courier New', monospace";

/// 生成完整 HTML 文档。
pub fn document(blocks: &[Block], options: &HtmlExportOptions) -> String {
    let theme = &options.theme;
    let body = blocks_to_html(blocks, theme, options.math_px);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>\n{fonts}\n{base_css}\n</style>\n</head>\n<body>\n\
         <article class=\"markdown-body\">\n{body}</article>\n</body>\n</html>\n",
        title = escape_html(&options.title),
        fonts = katex_fonts_css(),
        base_css = base_css(theme),
        body = body,
    )
}

fn base_css(theme: &Theme) -> String {
    let code_bg = theme.code_export_bg();
    format!(
        "html {{ background: #ffffff; }}
body {{ margin: 0; padding: 0; background: #ffffff; color: {text}; font-family: {font}; font-size: {body_px}px; line-height: 1.65; }}
.markdown-body {{ max-width: 980px; margin: 0 auto; padding: 40px 24px 80px; }}
h1, h2, h3, h4, h5, h6 {{ color: {heading}; line-height: 1.3; margin: 1.6em 0 0.6em; font-weight: 600; }}
h1 {{ font-size: {h1}px; border-bottom: 1px solid {rule}; padding-bottom: 0.3em; }}
h2 {{ font-size: {h2}px; border-bottom: 1px solid {rule}; padding-bottom: 0.3em; }}
h3 {{ font-size: {h3}px; }}
h4 {{ font-size: {h4}px; }}
h5 {{ font-size: {h5}px; }}
h6 {{ font-size: {h6}px; }}
p {{ margin: 0.7em 0; }}
a {{ color: {link}; text-decoration: none; }}
a:hover {{ text-decoration: underline; }}
hr {{ border: none; border-top: 1px solid {rule}; margin: 1.6em 0; }}
blockquote {{ margin: 0.8em 0; padding: 0.1em 1em; border-left: 4px solid {quote_bar}; color: {muted}; }}
blockquote > :first-child {{ margin-top: 0; }}
blockquote > :last-child {{ margin-bottom: 0; }}
ul, ol {{ padding-left: 1.8em; margin: 0.7em 0; }}
li > p {{ margin: 0.2em 0; }}
li.task {{ list-style: none; margin-left: -1.4em; }}
table {{ border: 1px solid {table_border}; border-collapse: collapse; margin: 1em 0; }}
th {{ padding: 6px 13px; border-bottom: 2px solid #ebebeb; background: {table_header_bg}; text-align: left; }}
td {{ padding: 6px 13px; border-top: 1px solid #ebebeb; }}
pre {{ background: {code_bg}; padding: 14px 16px; border-radius: 6px; overflow: auto; line-height: 1.45; margin: 1em 0; }}
pre code {{ font-family: {mono}; font-size: {code_px}px; background: none; padding: 0; }}
code {{ font-family: {mono}; font-size: 0.92em; background: {inline_code_bg}; padding: 1px 5px; border-radius: 3px; }}
figure.diagram {{ margin: 1.2em 0; text-align: center; }}
figure.diagram svg {{ max-width: 100%; height: auto; }}
span.math-inline {{ display: inline-block; vertical-align: middle; }}
div.math-block {{ text-align: center; margin: 1.1em 0; overflow-x: auto; }}
div.math-block svg {{ max-width: 100%; height: auto; }}
pre.diagram-error {{ color: {error}; background: #fdf0ef; border: 1px solid #f5c2bd; }}
",
        text = theme.text.css(),
        heading = theme.heading.css(),
        muted = theme.muted.css(),
        link = theme.link.css(),
        rule = theme.rule.css(),
        quote_bar = theme.quote_bar.css(),
        table_border = theme.table_border.css(),
        table_header_bg = theme.table_header_bg.css(),
        code_bg = code_bg,
        inline_code_bg = theme.inline_code_bg.css(),
        error = theme.error.css(),
        font = BODY_FONT,
        mono = MONO_FONT,
        body_px = theme.body_px,
        code_px = theme.code_px,
        h1 = theme.heading_px(1),
        h2 = theme.heading_px(2),
        h3 = theme.heading_px(3),
        h4 = theme.heading_px(4),
        h5 = theme.heading_px(5),
        h6 = theme.heading_px(6),
    )
}

/// KaTeX 字体的 `@font-face` 声明（base64 内嵌，保证导出文件不依赖本机字体）。
fn katex_fonts_css() -> String {
    let mut css = String::new();
    for file in katex_native::FONTS {
        let family = file.font.family.name();
        let style = if file.font.italic { "italic" } else { "normal" };
        let weight = if file.font.bold { "700" } else { "400" };
        css.push_str(&format!(
            "@font-face {{ font-family: '{family}'; font-style: {style}; font-weight: {weight}; \
             src: url(data:font/ttf;base64,{data}) format('truetype'); }}\n",
            data = base64(file.data),
        ));
    }
    css
}

/// 极简 base64 编码（避免为一行字符串引入额外依赖）。
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) as usize & 0x3f] as char);
        out.push(TABLE[(triple >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(triple >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[triple as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

fn blocks_to_html(blocks: &[Block], theme: &Theme, math_px: f64) -> String {
    let mut html = String::new();
    for block in blocks {
        html.push_str(&block_to_html(block, theme, math_px));
    }
    html
}

fn block_to_html(block: &Block, theme: &Theme, math_px: f64) -> String {
    match block {
        Block::Heading { level, inlines } => {
            let level = (*level).clamp(1, 6);
            format!(
                "<h{level}>{}</h{level}>\n",
                inlines_to_html(inlines, theme, math_px)
            )
        }
        Block::Paragraph { inlines } => format!(
            "<p>{}</p>\n",
            inlines_to_html(inlines, theme, math_px)
        ),
        Block::Code { lang, code } => {
            let lang_id = code_lang(lang);
            if let Some(kind) = lang_id.as_deref().and_then(DiagramKind::from_lang) {
                return diagram_html(kind, code);
            }
            let label = escape_html(&highlight::display_lang(lang_id.as_deref()));
            format!(
                "<pre data-lang=\"{label}\"><code>{}</code></pre>\n",
                highlight::to_inline_html(code, lang_id.as_deref())
            )
        }
        Block::Quote { blocks } => format!(
            "<blockquote>\n{}</blockquote>\n",
            blocks_to_html(blocks, theme, math_px)
        ),
        Block::List {
            ordered,
            start,
            items,
            ..
        } => {
            let tag = if *ordered { "ol" } else { "ul" };
            let start_attr = if *ordered && *start > 1 {
                format!(" start=\"{start}\"")
            } else {
                String::new()
            };
            let mut out = format!("<{tag}{start_attr}>\n");
            for item in items {
                out.push_str(&list_item_to_html(item, theme, math_px));
            }
            out.push_str(&format!("</{tag}>\n"));
            out
        }
        Block::Table {
            aligns,
            header,
            rows,
        } => {
            let mut out = String::from("<table>\n");
            if !header.is_empty() {
                out.push_str("<thead>\n<tr>");
                for (index, cell) in header.iter().enumerate() {
                    out.push_str(&cell_html("th", cell, aligns.get(index), theme, math_px));
                }
                out.push_str("</tr>\n</thead>\n");
            }
            if !rows.is_empty() {
                out.push_str("<tbody>\n");
                for row in rows {
                    out.push_str("<tr>");
                    for (index, cell) in row.iter().enumerate() {
                        out.push_str(&cell_html("td", cell, aligns.get(index), theme, math_px));
                    }
                    out.push_str("</tr>\n");
                }
                out.push_str("</tbody>\n");
            }
            out.push_str("</table>\n");
            out
        }
        Block::Math { tex, display } => {
            match mathimg::svg(tex, *display, math_px, theme.text.tuple(), 40.0) {
                Ok(svg) => {
                    let svg = strip_xml_decl(&svg);
                    if *display {
                        format!("<div class=\"math-block\">{svg}</div>\n")
                    } else {
                        format!("<span class=\"math-inline\">{svg}</span>\n")
                    }
                }
                Err(err) => format!(
                    "<pre class=\"diagram-error\">{}</pre>\n",
                    escape_html(&format!("{err}\n{tex}"))
                ),
            }
        }
        Block::Image { url, title, alt } => image_html(url, title, alt),
        Block::Rule => "<hr>\n".to_string(),
        Block::RawHtml { html } => format!("{html}\n"),
    }
}

fn list_item_to_html(item: &ListItem, theme: &Theme, math_px: f64) -> String {
    let inner = blocks_to_html(&item.blocks, theme, math_px);
    match item.checked {
        Some(checked) => format!(
            "<li class=\"task\"><input type=\"checkbox\" disabled{}> {}</li>\n",
            if checked { " checked" } else { "" },
            inner
        ),
        None => format!("<li>{inner}</li>\n"),
    }
}

fn cell_html(
    tag: &str,
    cell: &Cell,
    align: Option<&Align>,
    theme: &Theme,
    math_px: f64,
) -> String {
    let style = match align.copied().unwrap_or(Align::None) {
        Align::None => String::new(),
        other => format!(" style=\"text-align:{}\"", other.css()),
    };
    format!(
        "<{tag}{style}>{}</{tag}>",
        inlines_to_html(cell, theme, math_px)
    )
}

fn inlines_to_html(inlines: &[Inline], theme: &Theme, math_px: f64) -> String {
    let mut html = String::new();
    for inline in inlines {
        html.push_str(&inline_to_html(inline, theme, math_px));
    }
    html
}

fn inline_to_html(inline: &Inline, theme: &Theme, math_px: f64) -> String {
    match inline {
        Inline::Text(text) => escape_html(text),
        Inline::Code(code) => format!("<code>{}</code>", escape_html(code)),
        Inline::Emph(children) => format!("<em>{}</em>", inlines_to_html(children, theme, math_px)),
        Inline::Strong(children) => {
            format!("<strong>{}</strong>", inlines_to_html(children, theme, math_px))
        }
        Inline::Strike(children) => format!("<del>{}</del>", inlines_to_html(children, theme, math_px)),
        Inline::Link { url, children } => format!(
            "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>",
            escape_html(url),
            inlines_to_html(children, theme, math_px)
        ),
        Inline::Image { url, title, alt } => image_html(url, title, alt),
        Inline::Math { tex, display } => {
            match mathimg::svg(tex, *display, math_px, theme.text.tuple(), 40.0) {
            Ok(svg) => {
                let svg = strip_xml_decl(&svg);
                if *display {
                    format!("<div class=\"math-block\">{svg}</div>")
                } else {
                    format!("<span class=\"math-inline\">{svg}</span>")
                }
            }
            Err(err) => format!(
                "<code title=\"{}\">{}</code>",
                escape_html(&err),
                escape_html(&format!("${tex}$"))
            ),
            }
        }
        Inline::SoftBreak => " ".to_string(),
        Inline::HardBreak => "<br>\n".to_string(),
    }
}

fn image_html(url: &str, title: &str, alt: &str) -> String {
    let img = format!(
        "<img src=\"{}\" alt=\"{}\"{}>",
        escape_html(url),
        escape_html(alt),
        if title.is_empty() {
            String::new()
        } else {
            format!(" title=\"{}\"", escape_html(title))
        }
    );
    // 旧版行为：外链图片同时套一层 <a>，方便点开原图
    if url.starts_with("http://") || url.starts_with("https://") {
        format!("<p><a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{img}</a></p>\n", escape_html(url))
    } else {
        format!("<p>{img}</p>\n")
    }
}

fn diagram_html(kind: DiagramKind, source: &str) -> String {
    match diagram::render_svg(kind, source) {
        Ok(svg) => format!(
            "<figure class=\"diagram\">{}</figure>\n",
            strip_xml_decl(&svg)
        ),
        Err(err) => format!(
            "<pre class=\"diagram-error\">{}</pre>\n",
            escape_html(&format!("{err}\n\n{source}"))
        ),
    }
}

fn strip_xml_decl(svg: &str) -> &str {
    let trimmed = svg.trim_start();
    if let Some(rest) = trimmed.strip_prefix("<?xml") {
        if let Some(end) = rest.find("?>") {
            return rest[end + 2..].trim_start();
        }
    }
    trimmed
}

/// 便捷函数：Markdown 文本 → 完整 HTML 文档。
pub fn render_markdown(markdown: &str, title: &str) -> String {
    let blocks = crate::markdown::parse(markdown);
    document(
        &blocks,
        &HtmlExportOptions {
            title: title.to_string(),
            ..Default::default()
        },
    )
}

/// 纯文本插图用的行内文本（供渲染器复用）。
pub fn inline_plain_text(inlines: &[Inline]) -> String {
    inlines_text(inlines)
}

/// RGB → CSS 颜色（供外部拼样式）。
pub fn css_color(color: Rgb) -> String {
    color.css()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_heading_table_and_code() {
        let md = "# 标题\n\n| a | b |\n| :- | -: |\n| 1 | 2 |\n\n```rust\nlet x = 1;\n```\n";
        let html = render_markdown(md, "测试");
        assert!(html.contains("<h1>标题</h1>"));
        assert!(html.contains("<th"));
        assert!(html.contains("<table>"));
        assert!(html.contains("<span style=\"color:#"));
        assert!(html.contains("@font-face"));
    }

    #[test]
    fn embeds_math_as_svg() {
        let html = render_markdown("行内 $a^2$ 公式\n\n$$\n\\frac{1}{2}\n$$\n", "数学");
        assert!(html.contains("class=\"math-inline\""));
        assert!(html.contains("class=\"math-block\""));
        assert!(html.contains("<svg"));
    }

    #[test]
    fn embeds_diagrams_as_svg() {
        let md = "```mermaid\nflowchart TD\nA --> B\n```\n\n```plantuml\n@startuml\nA -> B: hi\n@enduml\n```\n";
        let html = render_markdown(md, "图表");
        assert_eq!(html.matches("<figure class=\"diagram\">").count(), 2);
    }

    #[test]
    fn degrades_broken_diagram_gracefully() {
        let html = render_markdown("```plantuml\n完全不是 plantuml\n```\n", "坏图");
        assert!(html.contains("diagram-error"));
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
    }

    #[test]
    fn escapes_raw_html_in_text() {
        let html = render_markdown("文本 <script>alert(1)</script>\n", "转义");
        assert!(!html.contains("<script>alert"));
    }
}
