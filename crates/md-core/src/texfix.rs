//! 送进 KaTeX 之前的 TeX 改写：把我们这条链路里**必然出错**的写法换成等价写法。
//!
//! 为什么需要这一层：`katex-rs` 0.4 / `katex-native` 0.1.1 对若干命令的处理与上游 KaTeX 0.19.1
//! 不一致，而且**多数不报错、直接画错**：
//!
//! | 写法 | 上游 KaTeX | 我们的引擎（改写前） |
//! |---|---|---|
//! | `\tag{1}` | 公式右侧编号 | 静默丢弃（宽度与不加标签完全相同） |
//! | `\htmlId{a}{X}` / `\htmlClass{a}{X}` / `\htmlStyle{css}{X}` | 输出内容 X + HTML 属性 | 把命令名当文字画成“htmlId” |
//! | `\href{url}{X}` / `\url{…}` | 内容 X（带链接） | 画成“\href” / “\url” |
//! | `\includegraphics[..]{f}` | 插图（trust 模式） | 画成“\includegraphics” |
//! | `\newcommand{\R}{…}`（零参） | 定义宏 | `Undefined control sequence` |
//! | `\renewcommand{\f}[1]{…}`（带参） | 定义宏 | `Undefined control sequence` |
//!
//! 策略是「保留语义里能在原生排版中表达的部分」：
//!
//! - `\tag` 交给引擎自己画（`Layout.tag` 有值，`to_svg` 会在公式后 1em 处补上）——见 `mathimg::rasterize`
//! - `\htmlStyle` 里的 `color:` 变成 `\textcolor`，其余属性丢弃（原生排版没有 HTML）
//! - `\href` / `\htmlId` / `\htmlClass` 只留内容
//! - `\url` 变成 `\texttt`
//! - `\includegraphics` 整个删除（原生排版无法加载图片）
//! - `\newcommand` / `\renewcommand` 一律改写成 `\def` 形式（引擎的 `\def` 是好的，与参数无关）
//!
//! 改写只认**参数个数固定**的这几个命令；括号/引号配对失败时原样放回，绝不猜。

/// `\includegraphics` 的占位：1em 见方、不可见，但占住版位。
const PLACEHOLDER: &str = r"\phantom{\rule{1em}{1em}}";

/// 改写 TeX。已经是合法写法的公式会原样返回（只在命中已知问题时分配新字符串）。
pub fn rewrite(tex: &str) -> String {
    if !matches!(
        tex.as_bytes(),
        _ if tex.contains("\\html")
            || tex.contains("\\href")
            || tex.contains("\\url")
            || tex.contains("\\includegraphics")
            || tex.contains("\\newcommand")
            || tex.contains("\\renewcommand")
            || tex.contains("\\par")
            || tex.contains("\\makeatletter")
            || tex.contains("\\makeatother")
            || tex.contains("\\cline")
            || tex.contains("\\multicolumn")
    ) {
        return tex.to_string();
    }

    let chars: Vec<char> = tex.chars().collect();
    let mut out = String::with_capacity(tex.len());
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch != '\\' {
            out.push(ch);
            index += 1;
            continue;
        }
        // 读命令名
        let name_start = index + 1;
        let mut name_end = name_start;
        while name_end < chars.len() && chars[name_end].is_ascii_alphabetic() {
            name_end += 1;
        }
        let name: String = chars[name_start..name_end].iter().collect();
        let after_name = name_end;

        match name.as_str() {
            "htmlId" | "htmlClass" | "htmlData" => {
                // {属性}{内容} → {内容}
                if let Some((_, next)) = take_group(&chars, after_name) {
                    if let Some((content, next2)) = take_group(&chars, next) {
                        out.push_str(&format!("{{{}}}", content));
                        index = next2;
                        continue;
                    }
                }
            }
            "html" => {
                // {任意 HTML} → 去掉标签后剩下的文字
                //
                // 上游 KaTeX 根本没有 `\html` 这个命令（只有 `\htmlId` / `\htmlClass` /
                // `\htmlStyle` / `\htmlData`），这里是我们的降级：内容里若带标签，
                // 只留文字——原生排版没有 HTML 概念，但把整段命令名画出来更没意义。
                //
                // `\html@mathml{…}{…}` 是 KaTeX 内部宏，不能当 `\html` 处理：
                // 命令名后面紧跟 `@` 时原样放行。
                if !matches!(chars.get(after_name), Some('@') | Some('*')) {
                    if let Some((content, next)) = take_group(&chars, after_name) {
                        out.push_str(&format!("{{{}}}", strip_tags(&content)));
                        index = next;
                        continue;
                    }
                }
            }
            "htmlStyle" => {
                // {CSS}{内容} → 有 color 就 \textcolor，否则只留内容
                if let Some((css, next)) = take_group(&chars, after_name) {
                    if let Some((content, next2)) = take_group(&chars, next) {
                        match css_color_value(&css) {
                            Some(color) => {
                                out.push_str(&format!("\\textcolor{{{color}}}{{{content}}}"))
                            }
                            None => out.push_str(&format!("{{{content}}}")),
                        }
                        index = next2;
                        continue;
                    }
                }
            }
            "href" => {
                // {URL}{内容} → {内容}
                if let Some((_, next)) = take_group(&chars, after_name) {
                    if let Some((content, next2)) = take_group(&chars, next) {
                        out.push_str(&format!("{{{content}}}"));
                        index = next2;
                        continue;
                    }
                }
            }
            "url" => {
                // {URL} → \texttt{转义后的 URL}
                //
                // URL 里的 `_` `#` `%` `&` 在 TeX 里是特殊字符，直接塞进 `\texttt` 会报
                // “Expected 'EOF', got '_'”——KaTeX 的 `\url` 内部就是替我们做了转义。
                if let Some((target, next)) = take_group(&chars, after_name) {
                    out.push_str(&format!("\\texttt{{{}}}", escape_text(&target)));
                    index = next;
                    continue;
                }
            }
            "includegraphics" => {
                // [选项]{文件} → 占位（原生排版加载不了图片，但要留出空间，
                // 否则整条公式只剩图片时会退化成「空公式」这种无意义的报错）
                let mut cursor = after_name;
                if chars.get(cursor) == Some(&'[') {
                    if let Some((_, next)) = take_group_with(&chars, cursor, '[', ']') {
                        cursor = next;
                    }
                }
                if let Some((_, next)) = take_group(&chars, cursor) {
                    out.push_str(PLACEHOLDER);
                    index = next;
                    continue;
                }
            }
            "newcommand" | "renewcommand" => {
                // {选项}\名字[n]{定义} / \名字[n]{定义} → \def\名字#1#2{定义}
                if let Some((replacement, next)) = rewrite_macro_definition(&chars, after_name) {
                    out.push_str(&replacement);
                    index = next;
                    continue;
                }
            }
            // `\par`：TeX 的段落分隔。公式里没有段落，降级成一个词间空格。
            //
            // 上游 KaTeX 同样不实现它（`\par` 只作为 `\parallel` 的前缀出现在源码里），
            // 所以这里不是"追平"，而是让 `a \par b` 这类从 LaTeX 粘来的写法能出图。
            "par" => {
                out.push_str("\\ ");
                // 顺手吞掉后面的空白：不然 `a \par b` 会变成两个空格
                let mut cursor = after_name;
                while cursor < chars.len() && chars[cursor].is_whitespace() {
                    cursor += 1;
                }
                index = cursor;
                continue;
            }
            // `\makeatletter` / `\makeatother`：切换 `@` 的字母类别，只影响宏名解析。
            // KaTeX 不实现；我们的宏改写（`\newcommand` → `\def`）也不依赖它，直接吞掉。
            "makeatletter" | "makeatother" => {
                index = after_name;
                continue;
            }
            // `\cline{a-b}`：表格里某一列范围的上横线。原生排版没有"部分列"的概念，
            // 降级成整行横线 `\hline`（位置对、跨度近似）。
            "cline" => {
                if let Some((_, next)) = take_group(&chars, after_name) {
                    out.push_str("\\hline");
                    index = next;
                    continue;
                }
            }
            // `\multicolumn{n}{对齐}{内容}`：合并 n 列。原生排版没有跨列单元格，
            // 只保留内容（列数按 1 处理），至少文字不会丢。
            "multicolumn" => {
                if let Some((_, next)) = take_group(&chars, after_name) {
                    if let Some((_, next2)) = take_group(&chars, next) {
                        if let Some((content, next3)) = take_group(&chars, next2) {
                            out.push_str(&format!("{{{content}}}"));
                            index = next3;
                            continue;
                        }
                    }
                }
            }
            _ => {}
        }

        // 未命中：原样输出这个命令名
        out.push('\\');
        out.extend(&chars[name_start..after_name]);
        index = after_name;
    }
    out
}

/// 从 `start` 处的 `{` 取出内容（不含外层花括号），返回 `(内容, 结束后下标)`。
fn take_group(chars: &[char], start: usize) -> Option<(String, usize)> {
    take_group_with(chars, start, '{', '}')
}

/// 从 `start` 处的 `open` 取出内容（支持嵌套），返回 `(内容, 结束后下标)`。
fn take_group_with(chars: &[char], start: usize, open: char, close: char) -> Option<(String, usize)> {
    // 允许前导空白（TeX 里命令与参数之间可以有空格）
    let mut cursor = start;
    while cursor < chars.len() && chars[cursor].is_whitespace() {
        cursor += 1;
    }
    if chars.get(cursor) != Some(&open) {
        return None;
    }
    let inner_start = cursor + 1;
    let mut depth = 1usize;
    let mut index = inner_start;
    while index < chars.len() {
        match chars[index] {
            ch if ch == open => depth += 1,
            ch if ch == close => {
                depth -= 1;
                if depth == 0 {
                    let content: String = chars[inner_start..index].iter().collect();
                    return Some((content, index + 1));
                }
            }
            '\\' => {
                // 跳过被转义的字符（\{ \}），避免误判嵌套
                index += 1;
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// TeX 文本模式下的特殊字符转义（`\url` → `\texttt` 时用）。
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '#' | '$' | '%' | '&' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            '~' => out.push_str("\\textasciitilde{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            _ => out.push(ch),
        }
    }
    out
}

/// 去掉 HTML 标签，只留文字（`\html{<b>x</b>}` → `x`）。
///
/// 只处理尖括号标签与最常见的实体；其余原样保留——这里的目标是"别把标签当公式画出来"，
/// 不是实现一个 HTML 解析器。
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if in_tag => {}
            _ => out.push(ch),
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .replace("&nbsp;", " ")
}

/// 从 CSS 片段里取 `color: xxx;` 的色值（`\htmlStyle{color:red;}{…}`）。
fn css_color_value(css: &str) -> Option<String> {
    for declaration in css.split(';') {
        let (key, value) = declaration.split_once(':')?;
        if key.trim().eq_ignore_ascii_case("color") {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// `\newcommand` / `\renewcommand` → `\def`。
///
/// `after_name` 指向命令名之后；成功时返回 `(替换文本, 新下标)`。
fn rewrite_macro_definition(chars: &[char], after_name: usize) -> Option<(String, usize)> {
    let mut cursor = after_name;
    while cursor < chars.len() && chars[cursor].is_whitespace() {
        cursor += 1;
    }
    // \newcommand* 与 \newcommand 等价（星号表示"不允许 \par"）
    if chars.get(cursor) == Some(&'*') {
        cursor += 1;
    }

    // 宏名：`{\R}` 或裸 `\R`
    let name_text;
    if chars.get(cursor) == Some(&'{') {
        let (inner, next) = take_group(chars, cursor)?;
        name_text = inner.trim().to_string();
        cursor = next;
    } else if chars.get(cursor) == Some(&'\\') {
        let start = cursor;
        let mut end = start + 1;
        while end < chars.len() && chars[end].is_ascii_alphabetic() {
            end += 1;
        }
        name_text = chars[start..end].iter().collect();
        cursor = end;
    } else {
        return None;
    }
    if !name_text.starts_with('\\') {
        return None;
    }

    // 可选参数个数 `[n]`
    while cursor < chars.len() && chars[cursor].is_whitespace() {
        cursor += 1;
    }
    let mut arity = 0usize;
    if chars.get(cursor) == Some(&'[') {
        let (inner, next) = take_group_with(chars, cursor, '[', ']')?;
        arity = inner.trim().parse().ok()?;
        cursor = next;
    }

    // 定义体 `{...}`
    let (body, next) = take_group(chars, cursor)?;

    let mut replacement = format!("\\def{name_text}");
    for slot in 1..=arity {
        replacement.push('#');
        replacement.push_str(&slot.to_string());
    }
    replacement.push('{');
    replacement.push_str(&body);
    replacement.push('}');
    Some((replacement, next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_ordinary_tex_alone() {
        for tex in [
            r"\frac{a}{b}",
            r"\text{中文} + x^2",
            r"\begin{cases} 1 & x>0 \\ 0 & x\le0 \end{cases}",
            r"\href", // 命令名出现但没有参数：原样保留
        ] {
            assert_eq!(rewrite(tex), tex, "不该改写：{tex}");
        }
    }

    #[test]
    fn html_wrappers_keep_their_content() {
        assert_eq!(rewrite(r"\htmlId{myid}{X}"), "{X}");
        assert_eq!(rewrite(r"\htmlClass{c}{X}"), "{X}");
        assert_eq!(rewrite(r"\htmlStyle{color:red;}{X}"), r"\textcolor{red}{X}");
        assert_eq!(rewrite(r"\htmlStyle{font-size:2em;}{X}"), "{X}");
        assert_eq!(rewrite(r"a \htmlId{i}{b} c"), "a {b} c");
    }

    #[test]
    fn links_keep_their_content() {
        assert_eq!(rewrite(r"\href{https://example.com}{X}"), "{X}");
        assert_eq!(rewrite(r"\url{https://example.com}"), r"\texttt{https://example.com}");
        // URL 里的 TeX 特殊字符要转义，否则 `\texttt` 会因为 `_` 报错
        assert_eq!(
            rewrite(r"\url{https://a.com/b_c?x=1&y=2#frag}"),
            r"\texttt{https://a.com/b\_c?x=1\&y=2\#frag}"
        );
        assert_eq!(
            rewrite(r"\includegraphics[height=10px]{a.png}"),
            PLACEHOLDER,
            "图片位置留占位空间"
        );
        assert_eq!(
            rewrite(r"a\includegraphics{b.png}b"),
            format!("a{PLACEHOLDER}b")
        );
    }

    #[test]
    fn macros_become_def() {
        assert_eq!(rewrite(r"\newcommand{\R}{\mathbb{R}}"), r"\def\R{\mathbb{R}}");
        assert_eq!(rewrite(r"\newcommand\R{\mathbb{R}}"), r"\def\R{\mathbb{R}}");
        assert_eq!(
            rewrite(r"\newcommand{\f}[2]{#1+#2}"),
            r"\def\f#1#2{#1+#2}"
        );
        assert_eq!(rewrite(r"\renewcommand{\f}[1]{#1^2}"), r"\def\f#1{#1^2}");
        // 定义体里带花括号要能整体取出
        assert_eq!(
            rewrite(r"\newcommand{\norm}[1]{\left\|#1\right\|}"),
            r"\def\norm#1{\left\|#1\right\|}"
        );
    }

    #[test]
    fn nested_braces_and_escapes_are_respected() {
        assert_eq!(rewrite(r"\htmlId{a}{\frac{1}{2}}"), r"{\frac{1}{2}}");
        // \{ \} 不该被当成嵌套
        assert_eq!(rewrite(r"\href{u}{\{x\}}"), r"{\{x\}}");
    }

    #[test]
    fn broken_input_is_left_alone() {
        // 缺参数：原样保留，交给引擎报有意义的错
        assert_eq!(rewrite(r"\htmlId{only-one}"), r"\htmlId{only-one}");
        assert_eq!(rewrite(r"\newcommand{\R}"), r"\newcommand{\R}");
    }

    #[test]
    fn latex_only_commands_degrade() {
        // 这五条上游 KaTeX 都不实现，这里做等价降级（详见模块注释）
        assert_eq!(rewrite(r"a \par b"), r"a \ b");
        assert_eq!(rewrite(r"\makeatletter\def\a{b}\makeatother"), r"\def\a{b}");
        assert_eq!(
            rewrite(r"\begin{array}{cc} a & b \\ \cline{1-1} c & d \end{array}"),
            r"\begin{array}{cc} a & b \\ \hline c & d \end{array}"
        );
        assert_eq!(
            rewrite(r"\begin{array}{cc}\multicolumn{2}{c}{x}\end{array}"),
            r"\begin{array}{cc}{x}\end{array}"
        );
        // `\html` 去标签留文字；`\html@mathml` 是 KaTeX 内部宏，不能碰
        assert_eq!(rewrite(r"\html{<b>x</b>}"), r"{x}");
        assert_eq!(rewrite(r"\html{a &amp; b}"), r"{a & b}");
        assert_eq!(rewrite(r"\html@mathml{a}{b}"), r"\html@mathml{a}{b}");
        // 名字前缀相同的命令不能被误改
        assert_eq!(rewrite(r"a \parallel b"), r"a \parallel b");
        assert_eq!(rewrite(r"\partial x"), r"\partial x");
    }

    #[test]
    fn html_data_keeps_its_content() {
        // `\htmlData` 上游有，之前漏在规则外
        assert_eq!(rewrite(r"\htmlData{a=1}{x}"), r"{x}");
    }
}
