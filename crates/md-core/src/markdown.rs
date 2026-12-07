//! Markdown → [`Block`] 解析（comrak 驱动）。
//!
//! 对照旧实现：`marked` + 三个自定义扩展（表格/代码/链接 renderer 与 KaTeX、mermaid、
//! PlantUML 的 tokenizer）。这里只负责"解析成结构"，渲染交给 `md-app`（原生）或
//! `html`（导出）——数学/图表在旧版是解析期的副作用，现在是独立的渲染步骤。

use comrak::nodes::{AstNode, ListType, NodeValue, TableAlignment};
use comrak::{Arena, Options, parse_document};

use crate::ast::{Align, Block, Inline, ListItem, inlines_text};

/// 解析 Markdown 文本为块级结构。
pub fn parse(markdown: &str) -> Vec<Block> {
    parse_with_lines(markdown).0
}

/// 解析 Markdown，并返回每个块在源码中的**起始行号**（1-based），与块一一对应。
///
/// 用途是"源码 ↔ 预览"按行同步滚动（参考 VNote 的 `data-source-line` + `NodeLineMapper`）：
/// 渲染侧每个块都知道自己从第几行开始，就能把"编辑器视口顶部行号"换算成预览的像素位置，
/// 比按滚动比例联动准得多——图片、代码块、表格高度不均匀时按比例必然错位。
pub fn parse_with_lines(markdown: &str) -> (Vec<Block>, Vec<usize>) {
    let opts = options();
    let arena = Arena::new();
    let root = parse_document(&arena, markdown, &opts);
    let mut blocks = Vec::new();
    let mut lines = Vec::new();
    for node in root.children() {
        let line = node.data.borrow().sourcepos.start.line;
        match block_of(node) {
            Some(block) => {
                blocks.push(block);
                lines.push(line.max(1));
            }
            None => {
                // 解析不出块（例如只有空白）也要占位，保证 lines 与 blocks 同步
            }
        }
    }
    // 行号必须单调不减，二分查找才成立
    for index in 1..lines.len() {
        if lines[index] < lines[index - 1] {
            lines[index] = lines[index - 1];
        }
    }
    (blocks, lines)
}

fn options() -> Options<'static> {
    let mut opts = Options::default();
    // 与旧版 marked(gfm: true) 对齐，并额外打开任务列表与 `$…$` / `$$…$$` 数学
    opts.extension.table = true;
    opts.extension.strikethrough = true;
    opts.extension.autolink = true;
    opts.extension.tasklist = true;
    opts.extension.footnotes = true;
    opts.extension.math_dollars = true;
    opts.extension.math_dollars_block = true;
    opts.extension.superscript = true;
    opts.extension.subscript = true;
    opts.parse.smart = false;
    opts
}

fn blocks_of<'a>(parent: &'a AstNode<'a>) -> Vec<Block> {
    let mut out = Vec::new();
    for node in parent.children() {
        if let Some(block) = block_of(node) {
            out.push(block);
        }
    }
    out
}

fn block_of<'a>(node: &'a AstNode<'a>) -> Option<Block> {
    let value = node.data.borrow().value.clone();
    match value {
        NodeValue::Paragraph => {
            let inlines = inlines_of(node);
            // 整段只有一张图（`![](…)` 单独成行是最常见的写法，内嵌 base64 图片尤其如此）：
            // 提升为块级图片，让它按内容宽度缩放、并参与块级高度估算。
            if let Some((url, title, alt)) = only_image(&inlines) {
                return Some(Block::Image { url, title, alt });
            }
            // `$$ … $$` 单独成段时按块级公式处理
            if let [Inline::Math { tex, .. }] = inlines.as_slice() {
                return Some(Block::Math {
                    tex: tex.clone(),
                    display: true,
                });
            }
            if inlines.is_empty() {
                return None;
            }
            Some(Block::Paragraph { inlines })
        }
        NodeValue::Heading(heading) => Some(Block::Heading {
            level: heading.level,
            inlines: inlines_of(node),
        }),
        NodeValue::CodeBlock(code) => Some(Block::Code {
            lang: Some(code.info.clone()).filter(|info| !info.trim().is_empty()),
            code: code.literal,
        }),
        NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => Some(Block::Quote {
            blocks: blocks_of(node),
        }),
        NodeValue::List(list) => {
            let ordered = matches!(list.list_type, ListType::Ordered);
            let mut items = Vec::new();
            for item in node.children() {
                let checked = match &item.data.borrow().value {
                    // `- [x]` / `- [ ]`：symbol 是方括号里的字符，None 表示未勾选
                    NodeValue::TaskItem(task) => Some(task.symbol.is_some()),
                    _ => None,
                };
                items.push(ListItem {
                    checked,
                    blocks: blocks_of(item),
                });
            }
            Some(Block::List {
                ordered,
                start: list.start as u64,
                tight: list.tight,
                items,
            })
        }
        NodeValue::Table(table) => {
            let aligns = table
                .alignments
                .iter()
                .map(|align| match align {
                    TableAlignment::Left => Align::Left,
                    TableAlignment::Center => Align::Center,
                    TableAlignment::Right => Align::Right,
                    _ => Align::None,
                })
                .collect::<Vec<_>>();
            let mut header: Vec<crate::ast::Cell> = Vec::new();
            let mut rows: Vec<Vec<crate::ast::Cell>> = Vec::new();
            for row in node.children() {
                let is_header = match &row.data.borrow().value {
                    NodeValue::TableRow(table_row) => table_row.header,
                    _ => false,
                };
                let mut cells = Vec::new();
                for cell in row.children() {
                    cells.push(inlines_of(cell));
                }
                if is_header && header.is_empty() {
                    header = cells;
                } else {
                    rows.push(cells);
                }
            }
            Some(Block::Table {
                aligns,
                header,
                rows,
            })
        }
        NodeValue::Math(math) => Some(Block::Math {
            tex: math.literal,
            display: math.display_math,
        }),
        NodeValue::MathBlock(math) => Some(Block::Math {
            tex: math.literal,
            display: true,
        }),
        NodeValue::ThematicBreak(_) => Some(Block::Rule),
        NodeValue::HtmlBlock(html) => Some(Block::RawHtml {
            html: html.literal,
        }),
        _ => None,
    }
}

fn inlines_of<'a>(parent: &'a AstNode<'a>) -> Vec<Inline> {
    let mut out = Vec::new();
    for node in parent.children() {
        inline_of(node, &mut out);
    }
    merge_text(&mut out);
    out
}

fn inline_of<'a>(node: &'a AstNode<'a>, out: &mut Vec<Inline>) {
    let value = node.data.borrow().value.clone();
    match value {
        NodeValue::Text(text) => out.push(Inline::Text(text.to_string())),
        NodeValue::Code(code) => out.push(Inline::Code(code.literal)),
        NodeValue::Emph(_) => out.push(Inline::Emph(inlines_of(node))),
        NodeValue::Strong(_) => out.push(Inline::Strong(inlines_of(node))),
        NodeValue::Strikethrough(_) => out.push(Inline::Strike(inlines_of(node))),
        NodeValue::Link(link) => out.push(Inline::Link {
            url: link.url,
            children: inlines_of(node),
        }),
        NodeValue::Image(image) => out.push(Inline::Image {
            url: image.url,
            title: image.title,
            alt: inlines_text(&inlines_of(node)),
        }),
        NodeValue::Math(math) => out.push(Inline::Math {
            tex: math.literal,
            display: math.display_math,
        }),
        NodeValue::SoftBreak => out.push(Inline::SoftBreak),
        NodeValue::LineBreak => out.push(Inline::HardBreak),
        // 内联原始 HTML：不做标记解释，但不该把标签本身显示出来
        // （笔记里常见 <br>、<kbd>、<sup> 之类；旧版交给浏览器，这里是原生渲染）
        NodeValue::HtmlInline(html) => match inline_html_to_inline(&html) {
            Some(inline) => out.push(inline),
            None => {}
        },
        NodeValue::FootnoteReference(reference) => {
            out.push(Inline::Text(format!("[{}]", reference.name)))
        }
        _ => {
            let text = inlines_text(&inlines_of(node));
            if !text.is_empty() {
                out.push(Inline::Text(text));
            }
        }
    }
}


/// 把行内 HTML 片段翻译成原生渲染能看到的东西。
///
/// * `<br>` / `<br/>` / `</br>` → 硬换行
/// * 其它标签（`<kbd>`、`<sup>`、`<span style=…>`…）→ 丢弃，只保留标签外的正文，
///   避免把标签文本当代码显示出来（旧版是交给浏览器解释的）。
fn inline_html_to_inline(html: &str) -> Option<Inline> {
    let lowered = html.trim().to_ascii_lowercase();
    if lowered.starts_with("<br") {
        return Some(Inline::HardBreak);
    }
    None
}

/// 合并相邻的 `Text`，减少渲染时的 span 数量。
fn merge_text(inlines: &mut Vec<Inline>) {
    let mut merged: Vec<Inline> = Vec::with_capacity(inlines.len());
    for inline in inlines.drain(..) {
        match (&inline, merged.last_mut()) {
            (Inline::Text(next), Some(Inline::Text(prev))) => prev.push_str(next),
            _ => merged.push(inline),
        }
    }
    *inlines = merged;
}

/// 段落里"只有一张图"时取出它（空白/软换行忽略）。
fn only_image(inlines: &[Inline]) -> Option<(String, String, String)> {
    let mut found: Option<(String, String, String)> = None;
    for inline in inlines {
        match inline {
            Inline::Image { url, title, alt } => {
                if found.is_some() {
                    return None;
                }
                found = Some((url.clone(), title.clone(), alt.clone()));
            }
            Inline::Text(text) if text.trim().is_empty() => {}
            Inline::SoftBreak | Inline::HardBreak => {}
            _ => return None,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_and_paragraphs() {
        let blocks = parse("# 标题\n\n正文 **加粗** 与 *斜体*。\n");
        assert!(matches!(&blocks[0], Block::Heading { level: 1, inlines } if inlines_text(inlines) == "标题"));
        assert!(matches!(&blocks[1], Block::Paragraph { .. }));
    }

    #[test]
    fn parses_gfm_table() {
        let md = "| a | b |\n| :- | -: |\n| 1 | 2 |\n";
        let blocks = parse(md);
        match &blocks[0] {
            Block::Table {
                aligns,
                header,
                rows,
            } => {
                assert_eq!(aligns.len(), 2);
                assert_eq!(header.len(), 2);
                assert_eq!(rows.len(), 1);
                assert_eq!(inlines_text(&header[0]), "a");
                assert_eq!(inlines_text(&rows[0][1]), "2");
            }
            other => panic!("期望表格，实际 {other:?}"),
        }
    }

    #[test]
    fn parses_task_list() {
        let blocks = parse("- [x] done\n- [ ] todo\n");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items.len(), 2);
                assert_eq!(items[0].checked, Some(true));
                assert_eq!(items[1].checked, Some(false));
            }
            other => panic!("期望列表，实际 {other:?}"),
        }
    }

    #[test]
    fn parses_inline_and_block_math() {
        let blocks = parse("行内 $a^2+b^2=c^2$ 公式\n\n$$\n\\int_0^1 x\\,dx\n$$\n");
        match &blocks[0] {
            Block::Paragraph { inlines } => {
                assert!(
                    inlines
                        .iter()
                        .any(|i| matches!(i, Inline::Math { display: false, .. }))
                );
            }
            other => panic!("期望段落，实际 {other:?}"),
        }
        match &blocks[1] {
            Block::Math { tex, display } => {
                assert!(tex.contains("\\int"), "公式文本异常：{tex}");
                assert!(*display);
            }
            other => panic!("期望块级公式，实际 {other:?}"),
        }
    }

    #[test]
    fn keeps_fenced_code_language() {
        let blocks = parse("```plantuml\nAlice -> Bob: hi\n```\n");
        match &blocks[0] {
            Block::Code { lang, code } => {
                assert_eq!(lang.as_deref(), Some("plantuml"));
                assert!(code.contains("Alice -> Bob"));
            }
            other => panic!("期望代码块，实际 {other:?}"),
        }
    }

    #[test]
    fn parses_links_and_images() {
        let blocks = parse("[链接](https://example.com) 与 ![图](https://example.com/a.png)\n");
        match &blocks[0] {
            Block::Paragraph { inlines } => {
                assert!(inlines.iter().any(|i| matches!(i, Inline::Link { .. })));
                assert!(inlines.iter().any(|i| matches!(i, Inline::Image { .. })));
            }
            other => panic!("期望段落，实际 {other:?}"),
        }
    }

    #[test]
    fn promotes_lone_image_paragraph_to_block() {
        let blocks = parse("![](data:image/png;base64,QUJD)");
        match &blocks[0] {
            Block::Image { url, .. } => assert!(url.starts_with("data:image/png;base64,")),
            other => panic!("应提升为块级图片，实际 {other:?}"),
        }
    }

    #[test]
    fn keeps_image_with_text_as_paragraph() {
        let blocks = parse("前 ![](a.png) 后");
        assert!(matches!(blocks[0], Block::Paragraph { .. }), "带文字时不应提升");
    }
}
