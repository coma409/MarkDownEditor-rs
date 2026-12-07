//! 代码高亮：syntect（替代旧版的 prismjs）。
//!
//! 同时服务两个消费者：原生渲染器拿"逐行彩色片段"，HTML 导出拿内联样式 `<span>`。

use std::sync::OnceLock;

use syntect::easy::HighlightLines;
use syntect::highlighting::{Style, Theme, ThemeSet};
use syntect::parsing::SyntaxSet;

/// 一段同色文本。
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub color: (u8, u8, u8),
    pub bold: bool,
    pub italic: bool,
}

struct Assets {
    syntaxes: SyntaxSet,
    theme: Theme,
}

fn assets() -> &'static Assets {
    static ASSETS: OnceLock<Assets> = OnceLock::new();
    ASSETS.get_or_init(|| {
        let syntaxes = SyntaxSet::load_defaults_newlines();
        let themes = ThemeSet::load_defaults();
        // 浅色主题优先：InspiredGitHub 前景 #323232、对比度足够；
        // Solarized (light) 的前景 #657b83 偏淡，作为备选。
        let theme = themes
            .themes
            .get("InspiredGitHub")
            .or_else(|| themes.themes.get("Solarized (light)"))
            .or_else(|| themes.themes.get("base16-ocean.light"))
            .or_else(|| themes.themes.values().next())
            .cloned()
            .unwrap_or_default();
        Assets { syntaxes, theme }
    })
}

/// 语法的统一显示名（未知语言返回原文）。
pub fn display_lang(lang: Option<&str>) -> String {
    let Some(lang) = lang.map(str::trim).filter(|l| !l.is_empty()) else {
        return "text".to_string();
    };
    assets()
        .syntaxes
        .find_syntax_by_token(lang)
        .map(|syntax| syntax.name.clone())
        .unwrap_or_else(|| lang.to_ascii_lowercase())
}

fn style_to_span(style: Style, text: &str) -> Span {
    let fg = style.foreground;
    Span {
        text: text.to_string(),
        color: (fg.r, fg.g, fg.b),
        bold: style.font_style.contains(syntect::highlighting::FontStyle::BOLD),
        italic: style
            .font_style
            .contains(syntect::highlighting::FontStyle::ITALIC),
    }
}

/// 逐行高亮。返回 `lines` 行，每行若干同色片段。
pub fn highlight(code: &str, lang: Option<&str>) -> Vec<Vec<Span>> {
    let assets = assets();
    let syntax = lang
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .and_then(|l| assets.syntaxes.find_syntax_by_token(l))
        .unwrap_or_else(|| assets.syntaxes.find_syntax_plain_text());

    let mut highlighter = HighlightLines::new(syntax, &assets.theme);
    let mut out = Vec::new();
    for line in syntect::util::LinesWithEndings::from(code) {
        match highlighter.highlight_line(line, &assets.syntaxes) {
            Ok(ranges) => {
                let mut spans = Vec::new();
                for (style, text) in ranges {
                    let text = text.trim_end_matches(['\r', '\n']);
                    if !text.is_empty() {
                        spans.push(style_to_span(style, text));
                    }
                }
                out.push(spans);
            }
            Err(_) => {
                out.push(vec![Span {
                    text: line.trim_end_matches(['\r', '\n']).to_string(),
                    color: (101, 123, 131),
                    bold: false,
                    italic: false,
                }]);
            }
        }
    }
    if out.is_empty() {
        out.push(Vec::new());
    }
    out
}

/// 高亮为内联样式的 HTML 片段（导出用，不依赖外部 CSS）。
pub fn to_inline_html(code: &str, lang: Option<&str>) -> String {
    let mut html = String::with_capacity(code.len() * 2);
    for line in highlight(code, lang) {
        for span in line {
            let color = format!("#{:02x}{:02x}{:02x}", span.color.0, span.color.1, span.color.2);
            let mut style = format!("color:{color}");
            if span.bold {
                style.push_str(";font-weight:bold");
            }
            if span.italic {
                style.push_str(";font-style:italic");
            }
            html.push_str(&format!(
                "<span style=\"{}\">{}</span>",
                style,
                escape_html(&span.text)
            ));
        }
        html.push('\n');
    }
    html
}

/// HTML 反转义工具（导出多处复用）。
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// 代码块整体背景色（导出时用，与主题背景一致）。
pub fn background_css() -> String {
    let theme = &assets().theme;
    match theme.settings.background {
        Some(bg) => format!("#{:02x}{:02x}{:02x}", bg.r, bg.g, bg.b),
        None => "#fdf6e3".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust_code() {
        let lines = highlight("fn main() {\n    let x = 1;\n}\n", Some("rust"));
        assert_eq!(lines.len(), 3);
        let text: String = lines[0].iter().map(|s| s.text.clone()).collect();
        assert!(text.contains("fn main()"));
        // 至少有一个非默认色的片段
        assert!(lines.iter().flatten().any(|s| s.color != (101, 123, 131)));
    }

    #[test]
    fn falls_back_to_plain_text() {
        let lines = highlight("随便一段没有语言的文本\n", None);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0][0].text, "随便一段没有语言的文本");
    }

    #[test]
    fn exports_inline_styled_html() {
        let html = to_inline_html("let x = 1;", Some("rust"));
        assert!(html.contains("<span style=\"color:#"));
        assert!(html.contains("let"));
    }

    #[test]
    fn escapes_html_entities() {
        assert_eq!(escape_html("<a & b>"), "&lt;a &amp; b&gt;");
    }
}
