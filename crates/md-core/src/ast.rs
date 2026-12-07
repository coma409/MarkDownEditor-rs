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

/// 代码块的语言标识（小写、去空白）。
pub fn code_lang(lang: &Option<String>) -> Option<String> {
    lang.as_ref()
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
}
