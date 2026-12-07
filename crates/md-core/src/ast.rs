//! 解析后的文档模型。
//!
//! 这一层刻意与 comrak 的具体 AST 解耦：`parse` 产出的结构只描述"要画什么"，
//! 既供 egui 原生渲染器（`md-app`）使用，也供 HTML 导出器（`html`）使用。

/// 表格列对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    None,
    Left,
    Center,
    Right,
}

impl Align {
    /// 导出 HTML 用的 `text-align` 值。
    pub fn css(self) -> &'static str {
        match self {
            Align::None => "",
            Align::Left => "left",
            Align::Center => "center",
            Align::Right => "right",
        }
    }
}

/// 列表项（可带任务列表勾选状态）。
#[derive(Clone, Debug, Default)]
pub struct ListItem {
    /// `None` = 普通列表项；`Some(true/false)` = `- [x]` / `- [ ]`
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

/// 表格单元格内容。
pub type Cell = Vec<Inline>;

/// 块级元素。
#[derive(Clone, Debug)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph {
        inlines: Vec<Inline>,
    },
    /// 围栏/缩进代码块。`lang` 为 info string（可能为空）。
    Code {
        lang: Option<String>,
        code: String,
    },
    Quote {
        blocks: Vec<Block>,
    },
    List {
        ordered: bool,
        start: u64,
        /// 紧凑列表（项内段落不额外留白）
        tight: bool,
        items: Vec<ListItem>,
    },
    Table {
        aligns: Vec<Align>,
        header: Vec<Cell>,
        rows: Vec<Vec<Cell>>,
    },
    /// 块级数学公式（`$$…$$`）。
    Math {
        tex: String,
        display: bool,
    },
    Image {
        url: String,
        title: String,
        alt: String,
    },
    Rule,
    /// 原样保留的 HTML 块：原生渲染器会显示为代码块，导出时原样输出。
    RawHtml {
        html: String,
    },
}

/// 行内元素。
#[derive(Clone, Debug)]
pub enum Inline {
    Text(String),
    Code(String),
    Emph(Vec<Inline>),
    Strong(Vec<Inline>),
    Strike(Vec<Inline>),
    Link {
        url: String,
        children: Vec<Inline>,
    },
    Image {
        url: String,
        title: String,
        alt: String,
    },
    Math {
        tex: String,
        display: bool,
    },
    /// 源码里的软换行（预览按空格处理）。
    SoftBreak,
    /// 显式硬换行。
    HardBreak,
}

impl Inline {
    /// 行内元素的纯文本近似（用于标题锚点、alt 文本、搜索等）。
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.push_text(&mut out);
        out
    }

    fn push_text(&self, out: &mut String) {
        match self {
            Inline::Text(t) | Inline::Code(t) => out.push_str(t),
            Inline::Emph(children) | Inline::Strong(children) | Inline::Strike(children) => {
                for c in children {
                    c.push_text(out);
                }
            }
            Inline::Link { children, .. } => {
                for c in children {
                    c.push_text(out);
                }
            }
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::Math { tex, .. } => out.push_str(tex),
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push('\n'),
        }
    }
}

/// 把行内序列拼成纯文本。
pub fn inlines_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for i in inlines {
        i.push_text(&mut out);
    }
    out
}


impl Block {
    /// 块的"内容指纹"：同样的 Markdown 内容得到同样的值。
    ///
    /// 用途是**编辑后的增量重排**：一次改动只影响少数块，其余块的高度缓存可以继续用；
    /// 靠指纹比对找出"没变的前缀/后缀"，就不用每次敲字都把整篇重新测量一遍。
    /// 只哈希影响高度的内容（文本、代码、表格、层级），不追求密码学强度。
    pub fn fingerprint(&self) -> u64 {
        use std::hash::Hasher;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.hash_into(&mut hasher);
        hasher.finish()
    }

    fn hash_into<H: std::hash::Hasher>(&self, hasher: &mut H) {
        use std::hash::Hash;
        match self {
            Block::Heading { level, inlines } => {
                0u8.hash(hasher);
                level.hash(hasher);
                hash_inlines(inlines, hasher);
            }
            Block::Paragraph { inlines } => {
                1u8.hash(hasher);
                hash_inlines(inlines, hasher);
            }
            Block::Code { lang, code } => {
                2u8.hash(hasher);
                lang.hash(hasher);
                code.hash(hasher);
            }
            Block::Quote { blocks } => {
                3u8.hash(hasher);
                for inner in blocks {
                    inner.hash_into(hasher);
                }
            }
            Block::List {
                ordered,
                start,
                tight,
                items,
            } => {
                4u8.hash(hasher);
                ordered.hash(hasher);
                start.hash(hasher);
                tight.hash(hasher);
                for item in items {
                    item.checked.hash(hasher);
                    for inner in &item.blocks {
                        inner.hash_into(hasher);
                    }
                }
            }
            Block::Table {
                aligns,
                header,
                rows,
            } => {
                5u8.hash(hasher);
                aligns.len().hash(hasher);
                for cell in header {
                    hash_inlines(cell, hasher);
                }
                for row in rows {
                    for cell in row {
                        hash_inlines(cell, hasher);
                    }
                }
            }
            Block::Math { tex, display } => {
                6u8.hash(hasher);
                tex.hash(hasher);
                display.hash(hasher);
            }
            Block::Image { url, title, alt } => {
                7u8.hash(hasher);
                url.hash(hasher);
                title.hash(hasher);
                alt.hash(hasher);
            }
            Block::Rule => 8u8.hash(hasher),
            Block::RawHtml { html } => {
                9u8.hash(hasher);
                html.hash(hasher);
            }
        }
    }
}

fn hash_inlines<H: std::hash::Hasher>(inlines: &[Inline], hasher: &mut H) {
    use std::hash::Hash;
    for inline in inlines {
        match inline {
            Inline::Text(text) => {
                0u8.hash(hasher);
                text.hash(hasher);
            }
            Inline::Code(code) => {
                1u8.hash(hasher);
                code.hash(hasher);
            }
            Inline::Emph(children) => {
                2u8.hash(hasher);
                hash_inlines(children, hasher);
            }
            Inline::Strong(children) => {
                3u8.hash(hasher);
                hash_inlines(children, hasher);
            }
            Inline::Strike(children) => {
                4u8.hash(hasher);
                hash_inlines(children, hasher);
            }
            Inline::Link { url, children } => {
                5u8.hash(hasher);
                url.hash(hasher);
                hash_inlines(children, hasher);
            }
            Inline::Image { url, title, alt } => {
                6u8.hash(hasher);
                url.hash(hasher);
                title.hash(hasher);
                alt.hash(hasher);
            }
            Inline::Math { tex, display } => {
                7u8.hash(hasher);
                tex.hash(hasher);
                display.hash(hasher);
            }
            Inline::SoftBreak => 8u8.hash(hasher),
            Inline::HardBreak => 9u8.hash(hasher),
        }
    }
}

/// 代码块的语言标识（小写、去空白）。
pub fn code_lang(lang: &Option<String>) -> Option<String> {
    lang.as_ref()
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
}
