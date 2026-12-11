//! 语法解析：只认 **Mermaid 的 `xychart` 方言** + 我们的扩展。
//!
//! PlantUML `@startchart` 的写法（`h-axis` / `v-axis` / `area` / `stackMode` / `pie` /
//! `radar` …）由 `plantuml-core` 渲染，这里**明确拒绝并给出指路**，而不是悄悄按自己的规矩解释
//! ——两套引擎同时"尽力猜"只会产生更难查的偏差。
//!
//! 支持的语句：
//!
//! ```text
//! xychart[-beta]              图表框架标记（Mermaid）
//! title <文本>                 标题
//! x-axis [甲, 乙, 丙]          类目轴
//! x-axis "t" 0 --> 10         数值轴
//! y-axis "金额" 0 --> 100 [grid]
//! bar  "营收" [45, 62, 58] #3498db
//! line "目标" [45, 55] #e74c3c
//! line "sin(t)" (t, sin(t)) samples 121 [from -6.5 to 6.5]
//! bar  "营收" [45 "低谷", 62] labels      逐点标签 / 每点数值
//! legend right|bottom
//! grid
//! ```

use crate::theme::Rgb;

use super::expr::Expr;
use super::model::{Axis, FunctionSeries, LegendPos, Series, SeriesKind, Spec, XAxis};

/// 默认采样点数（函数采样没写 `samples N` 时）
const DEFAULT_SAMPLES: usize = 121;

/// 属于 PlantUML chart 方言、由 plantuml-core 渲染的关键字。
///
/// 命中就把"去用 ```plantuml 围栏"说清楚——这类写法我们不再自己解释。
const PLANTUML_ONLY: [&str; 14] = [
    "h-axis",
    "haxis",
    "v-axis",
    "vaxis",
    "v2-axis",
    "v2axis",
    "a-axis",
    "aaxis",
    "r-axis",
    "raxis",
    "stackmode",
    "annotation",
    "orientation",
    "scatter",
];

/// 解析图表源码。错误信息带行号，方便直接对着源码改。
pub fn parse(source: &str) -> Result<Spec, String> {
    let mut spec = Spec::default();
    let mut saw_header = false;

    for (index, raw_line) in source.lines().enumerate() {
        let line_no = index + 1;
        // 去掉 BOM 与首尾空白：有些编辑器（以及 PowerShell 的 `Set-Content -Encoding UTF8`）
        // 会在文件开头留一个 U+FEFF，粘进代码块就成了「无法识别的关键字」
        let line = raw_line.trim().trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with("//") || line.starts_with('\'') {
            continue;
        }
        // PlantUML 的包装行：交回 plantuml 围栏
        if line.starts_with("@start") || line.starts_with("@end") {
            return Err(plantuml_hint(line_no, line));
        }

        let (keyword, rest) = split_keyword(line);
        let lower = keyword.to_ascii_lowercase();

        if PLANTUML_ONLY.contains(&lower.as_str()) || lower == "area" || lower == "pie" || lower == "radar"
        {
            return Err(plantuml_hint(line_no, line));
        }

        match lower.as_str() {
            "xychart" | "xychart-beta" => {
                saw_header = true;
                // `xychart horizontal` 是 PlantUML 的写法（Mermaid 没有横向 xychart）
                let rest = rest.trim();
                if !rest.is_empty() {
                    let word = rest.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
                    if word == "horizontal" {
                        return Err(plantuml_hint(line_no, line));
                    }
                    if word != "vertical" {
                        return Err(format!(
                            "第 {line_no} 行：xychart 后面只认 vertical（Mermaid 没有横向 xychart，需要横向请用 ```plantuml 围栏）"
                        ));
                    }
                }
            }
            "title" => spec.title = unquote(rest).trim().to_string(),
            "x-axis" | "xaxis" => {
                if spec.x.is_some() {
                    return Err(format!("第 {line_no} 行：x 轴只能定义一次"));
                }
                spec.x = Some(parse_x_axis(rest, line_no)?);
            }
            "y-axis" | "yaxis" => spec.y = parse_y_axis(rest, line_no, &mut spec.grid)?,
            "bar" => spec.series.push(parse_series(SeriesKind::Bar, rest, line_no)?),
            "line" => spec.series.push(parse_series(SeriesKind::Line, rest, line_no)?),
            "legend" => spec.legend = Some(parse_legend(rest)),
            "grid" => spec.grid = true,
            other => {
                return Err(format!(
                    "第 {line_no} 行无法识别：{other}（原文：{line}）"
                ));
            }
        }
    }

    if !saw_header && spec.series.is_empty() && spec.title.is_empty() && spec.x.is_none() {
        return Err("图表是空的".to_string());
    }
    if spec.series.is_empty() {
        return Err("没有数据序列：至少写一条 bar 或 line".to_string());
    }
    Ok(spec)
}

/// 引用 PlantUML 方言时的统一提示。
fn plantuml_hint(line_no: usize, line: &str) -> String {
    format!(
        "第 {line_no} 行：`{}` 属于 PlantUML chart 写法，请把它放进 ```plantuml 围栏（由 plantuml-core 渲染，保真度与 Java 版一致）",
        line.split_whitespace().next().unwrap_or(line)
    )
}

/// 把一行切成「关键字 + 余下文本」。
fn split_keyword(line: &str) -> (String, &str) {
    let trimmed = line.trim_start();
    let end = trimmed
        .find(|ch: char| ch.is_whitespace())
        .unwrap_or(trimmed.len());
    (trimmed[..end].to_string(), &trimmed[end..])
}

// ── 轴 ────────────────────────────────────────────────────────────────

/// `x-axis [甲, 乙]` / `x-axis "t" 0 --> 10` / `x-axis "t"`。
fn parse_x_axis(rest: &str, line_no: usize) -> Result<XAxis, String> {
    let text = rest.trim();
    if text.is_empty() {
        return Err(format!(
            "第 {line_no} 行：x-axis 需要类目列表或数值范围（如 x-axis [甲, 乙] 或 x-axis \"t\" 0 --> 10）"
        ));
    }
    if let Some(inner) = bracket_content(text) {
        let categories: Vec<String> = split_top_level(inner, ',')
            .into_iter()
            .map(|item| unquote(item).trim().to_string())
            .filter(|item| !item.is_empty())
            .collect();
        if categories.is_empty() {
            return Err(format!("第 {line_no} 行：类目列表是空的"));
        }
        let title = text
            .split_once('[')
            .map(|(head, _)| unquote(head).trim().to_string())
            .unwrap_or_default();
        return Ok(XAxis::Band { categories, title });
    }
    if let Some((min, max)) = parse_range(text) {
        let title = first_quoted(text).unwrap_or_default();
        return Ok(XAxis::Linear { min, max, title });
    }
    Ok(XAxis::Auto {
        title: unquote(text).trim().to_string(),
    })
}

/// `y-axis "金额" 0 --> 100 [grid]`。
fn parse_y_axis(rest: &str, line_no: usize, spec_grid: &mut bool) -> Result<Axis, String> {
    let mut text = rest.trim().to_string();
    let lower = text.to_ascii_lowercase();
    if lower.split_whitespace().any(|word| word == "grid") {
        *spec_grid = true;
        // 摘掉修饰词，别让它干扰数字解析
        text = text
            .split_whitespace()
            .filter(|word| !word.eq_ignore_ascii_case("grid"))
            .collect::<Vec<_>>()
            .join(" ");
    }
    let range = parse_range(&text);
    if range.is_none() && text.contains("-->") {
        return Err(format!(
            "第 {line_no} 行：y 轴范围要写成 min --> max（两边都得是数字）"
        ));
    }
    Ok(Axis {
        title: first_quoted(&text).unwrap_or_default(),
        range,
        grid: false,
    })
}

// ── 序列 ──────────────────────────────────────────────────────────────

/// 一条序列：`bar "名称" [值…] [#颜色] [labels]`，或函数采样 `line (t, 表达式) samples N`。
fn parse_series(kind: SeriesKind, rest: &str, line_no: usize) -> Result<Series, String> {
    let mut text = rest.trim().to_string();
    let mut color: Option<Rgb> = None;
    let mut show_values = false;

    // 尾部修饰词逐个摘除（顺序不限，颜色只认一次）
    loop {
        if color.is_none() {
            if let Some((before, token)) = split_last_token(&text) {
                if let Some(parsed) = parse_color(token) {
                    color = Some(parsed);
                    text = before.to_string();
                    continue;
                }
            }
        }
        if let Some(trimmed) = strip_trailing_word(&text, &["labels"]) {
            show_values = true;
            text = trimmed;
            continue;
        }
        break;
    }

    // 函数采样：`line "名称" (t, 表达式) samples 41 [from a to b]`
    if !text.contains('[') {
        if let Some(open) = find_data_paren(&text) {
            let (name, function) = parse_function_series(&text, open, line_no)?;
            return Ok(Series {
                kind,
                name,
                color,
                show_values,
                function: Some(function),
                ..Default::default()
            });
        }
    }

    // 数据：`[45, 62]` 或 `[(1,2), (3,4)]`
    let inner = bracket_content(&text)
        .ok_or_else(|| format!("第 {line_no} 行：序列缺少数据，写成 [1, 2, 3] 或 [(1,2), (3,4)]"))?;
    // 方括号之后除了已摘除的修饰词，不许再有内容（防止两条序列挤在同一行被悄悄吞掉）。
    // 要看**配对的那个** `]`，不是最后一个——两条序列写一行时最后一个 `]` 在行尾，
    // 拿 rfind 会看不出异常。
    let after = matching_bracket(&text)
        .map(|index| text[index + 1..].trim())
        .unwrap_or("");
    if !after.is_empty() {
        return Err(format!(
            "第 {line_no} 行：方括号后面还有多余内容（{after}）——每条序列要单独一行"
        ));
    }
    let name = text
        .split_once('[')
        .map(|(head, _)| unquote(head).trim().to_string())
        .unwrap_or_default();

    let mut values = Vec::new();
    let mut points = Vec::new();
    let mut labels = Vec::new();
    for item in split_top_level(inner, ',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        if item.starts_with('(') {
            let body = item.trim_start_matches('(').trim_end_matches(')');
            let parts = split_top_level(body, ',');
            if parts.len() != 2 {
                return Err(format!("第 {line_no} 行：坐标对要写成 (x, y)（当前 {item}）"));
            }
            let x = parse_number(parts[0])
                .ok_or_else(|| format!("第 {line_no} 行：坐标对的 x 不是数字（{item}）"))?;
            let y = parse_number(parts[1])
                .ok_or_else(|| format!("第 {line_no} 行：坐标对的 y 不是数字（{item}）"))?;
            points.push((x, y));
            labels.push(None);
        } else {
            // `5 "峰值"`：数值后面可以跟一个引号标签
            let (value_text, label) = split_trailing_quoted(item);
            let value = parse_number(value_text.trim()).ok_or_else(|| {
                format!("第 {line_no} 行：数据里的 {item} 不是数字（函数采样请写成 line \"名\" (t, 表达式)）")
            })?;
            values.push(value);
            labels.push(label);
        }
    }
    if values.is_empty() && points.is_empty() {
        return Err(format!("第 {line_no} 行：序列没有数据"));
    }
    Ok(Series {
        kind,
        name,
        color,
        values,
        points,
        labels,
        show_values,
        function: None,
    })
}

/// 找到函数采样的那个左括号：引号内的括号（序列名 `"sin(t)"`）不算。
fn find_data_paren(text: &str) -> Option<usize> {
    let trimmed = text.trim_start();
    let offset = text.len() - trimmed.len();
    let mut in_quote = false;
    for (index, ch) in trimmed.char_indices() {
        match ch {
            '"' => in_quote = !in_quote,
            '(' if !in_quote => {
                // 只有「(变量, 表达式)」这种形态才当函数采样
                return Some(offset + index);
            }
            _ => {}
        }
    }
    None
}

/// 函数采样：`"名称" (t, 表达式) samples 41 [from a to b]`。
fn parse_function_series(
    text: &str,
    open: usize,
    line_no: usize,
) -> Result<(String, FunctionSeries), String> {
    let name = unquote(&text[..open]).trim().to_string();
    let body = &text[open..];
    // 配对右括号（表达式里可能还有嵌套括号）
    let mut depth = 0usize;
    let mut close = None;
    for (index, ch) in body.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close = Some(index);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close.ok_or_else(|| format!("第 {line_no} 行：函数采样缺少右括号"))?;
    let inner = &body[1..close];
    let tail = body[close + 1..].trim();

    let (variable, expression) = inner
        .split_once(',')
        .ok_or_else(|| format!("第 {line_no} 行：函数采样要写成 (变量, 表达式)"))?;
    let variable = variable.trim().to_string();
    let expression = expression.trim();
    if expression.is_empty() {
        return Err(format!("第 {line_no} 行：函数采样的表达式是空的"));
    }
    if !variable.chars().all(|ch| ch.is_ascii_alphabetic()) || variable.is_empty() {
        return Err(format!(
            "第 {line_no} 行：函数采样的变量名只能是字母（当前 {variable}）"
        ));
    }
    let expr = Expr::parse(expression).map_err(|err| format!("第 {line_no} 行：{err}"))?;

    let mut samples = DEFAULT_SAMPLES;
    let mut range = None;
    let tokens: Vec<&str> = tail.split_whitespace().collect();
    let mut index = 0;
    while index < tokens.len() {
        match tokens[index].to_ascii_lowercase().as_str() {
            "samples" => {
                let value = tokens
                    .get(index + 1)
                    .and_then(|token| token.parse::<usize>().ok())
                    .ok_or_else(|| format!("第 {line_no} 行：samples 后面要跟正整数"))?;
                samples = value.clamp(2, 4000);
                index += 2;
            }
            "from" => {
                let from = tokens
                    .get(index + 1)
                    .and_then(|token| parse_number(token))
                    .ok_or_else(|| format!("第 {line_no} 行：from 后面要跟数字"))?;
                if tokens.get(index + 2).map(|token| token.to_ascii_lowercase()) != Some("to".into())
                {
                    return Err(format!("第 {line_no} 行：from 要与 to 配对（from a to b）"));
                }
                let to = tokens
                    .get(index + 3)
                    .and_then(|token| parse_number(token))
                    .ok_or_else(|| format!("第 {line_no} 行：to 后面要跟数字"))?;
                range = Some((from, to));
                index += 4;
            }
            other => {
                return Err(format!(
                    "第 {line_no} 行：函数采样里不认识 {other}（只支持 samples N 与 from a to b）"
                ));
            }
        }
    }
    Ok((name, FunctionSeries { expr, range, samples }))
}

// ── 杂项 ──────────────────────────────────────────────────────────────

fn parse_legend(rest: &str) -> LegendPos {
    match rest.trim().to_ascii_lowercase().as_str() {
        "bottom" | "top" => LegendPos::Bottom,
        _ => LegendPos::Right,
    }
}

/// 去掉尾部某个词（返回剩余文本）。
fn strip_trailing_word(text: &str, words: &[&str]) -> Option<String> {
    let trimmed = text.trim_end();
    let lower = trimmed.to_ascii_lowercase();
    for word in words {
        if lower.ends_with(word) {
            let cut = trimmed.len() - word.len();
            // 必须是完整单词：前面得是空白或行首
            let head = &trimmed[..cut];
            if head.is_empty() || head.ends_with(char::is_whitespace) {
                return Some(head.trim_end().to_string());
            }
        }
    }
    None
}

fn take_quoted(text: &str) -> Option<(String, &str)> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some((rest[..end].to_string(), &rest[end + 1..]))
}

fn first_quoted(text: &str) -> Option<String> {
    take_quoted(text).map(|(value, _)| value)
}

fn unquote(text: &str) -> &str {
    let trimmed = text.trim();
    trimmed.trim_matches('"')
}

fn bracket_content(text: &str) -> Option<&str> {
    let open = text.find('[')?;
    let close = matching_bracket(text)?;
    if close <= open {
        return None;
    }
    Some(&text[open + 1..close])
}

/// 找到与第一个 `[` 配对的 `]` 的下标。
fn matching_bracket(text: &str) -> Option<usize> {
    let start = text.find('[')?;
    let mut depth = 0usize;
    let mut in_quote = false;
    // 按**字节**下标过滤：`char_indices().skip(start)` 是按字符个数跳的，
    // 前面有中文时会对不上位置（`[` 之前有中文字符就会错位，depth 下溢直接 panic）
    for (index, ch) in text.char_indices() {
        if index < start {
            continue;
        }
        match ch {
            '"' => in_quote = !in_quote,
            '[' if !in_quote => depth += 1,
            ']' if !in_quote => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// 按顶层分隔符切分（引号与括号内的不算）。
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_quote = false;
    for (index, ch) in text.char_indices() {
        match ch {
            '"' => in_quote = !in_quote,
            '(' | '[' | '{' if !in_quote => depth += 1,
            ')' | ']' | '}' if !in_quote => depth = depth.saturating_sub(1),
            ch if ch == separator && depth == 0 && !in_quote => {
                parts.push(&text[start..index]);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// `0 --> 100`。
fn parse_range(text: &str) -> Option<(f64, f64)> {
    let (left, right) = text.split_once("-->")?;
    let min = last_number(left)?;
    let max = first_number(right)?;
    if min.is_finite() && max.is_finite() && max > min {
        Some((min, max))
    } else {
        None
    }
}

fn last_number(text: &str) -> Option<f64> {
    text.split_whitespace()
        .rev()
        .find_map(|token| parse_number(token))
}

fn first_number(text: &str) -> Option<f64> {
    text.split_whitespace().find_map(|token| parse_number(token))
}

fn parse_number(text: &str) -> Option<f64> {
    let trimmed = text.trim().trim_end_matches(|ch: char| ch == ';' || ch == ',');
    if trimmed.is_empty() {
        return None;
    }
    if let Some(percent) = trimmed.strip_suffix('%') {
        return percent.trim().parse::<f64>().ok().map(|value| value / 100.0);
    }
    trimmed.parse::<f64>().ok().filter(|value| value.is_finite())
}

/// 取尾部最后一个空白分隔的记号。
fn split_last_token(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim_end();
    let index = trimmed.rfind(char::is_whitespace)?;
    Some((&trimmed[..index], trimmed[index..].trim()))
}

/// `#rrggbb` / `#rgb` / 少量颜色名。
fn parse_color(token: &str) -> Option<Rgb> {
    let token = token.trim();
    let hex = token.strip_prefix('#')?;
    let parse = |text: &str| u8::from_str_radix(text, 16).ok();
    match hex.len() {
        3 => {
            let mut chars = hex.chars();
            let r = parse(&format!("{c}{c}", c = chars.next()?))?;
            let g = parse(&format!("{c}{c}", c = chars.next()?))?;
            let b = parse(&format!("{c}{c}", c = chars.next()?))?;
            Some(Rgb(r, g, b))
        }
        6 => Some(Rgb(
            parse(&hex[0..2])?,
            parse(&hex[2..4])?,
            parse(&hex[4..6])?,
        )),
        _ => None,
    }
}

/// `5 "峰值"` → (`5`, Some("峰值"))。
fn split_trailing_quoted(item: &str) -> (&str, Option<String>) {
    let trimmed = item.trim();
    if let Some(open) = trimmed.find('"') {
        let rest = &trimmed[open..];
        if let Some((value, _)) = take_quoted(rest) {
            return (trimmed[..open].trim(), Some(value));
        }
    }
    (trimmed, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_band_axis_with_two_series() {
        let spec = parse(
            "xychart\ntitle 季度\nx-axis \"季度\" [Q1, Q2]\ny-axis \"金额\" 0 --> 100\n\
             bar \"营收\" [45, 62] #3498db\nline \"目标\" [50, 55] #e74c3c\nlegend right\n",
        )
        .expect("应能解析");
        assert_eq!(spec.title, "季度");
        match &spec.x {
            Some(XAxis::Band { categories, title }) => {
                assert_eq!(categories, &vec!["Q1".to_string(), "Q2".to_string()]);
                assert_eq!(title, "季度");
            }
            other => panic!("应为类目轴：{other:?}"),
        }
        assert_eq!(spec.series.len(), 2);
        assert_eq!(spec.series[0].kind, SeriesKind::Bar);
        assert_eq!(spec.series[0].color, Some(Rgb(0x34, 0x98, 0xdb)));
        assert_eq!(spec.series[0].values, vec![45.0, 62.0]);
        assert_eq!(spec.legend, Some(LegendPos::Right));
    }

    #[test]
    fn parses_linear_axis_and_points() {
        let spec = parse("xychart\nx-axis \"t\" 0 --> 10\ny-axis 0 --> 20\nline \"f\" [(2,5), (8,15)]\n")
            .expect("应能解析");
        match &spec.x {
            Some(XAxis::Linear { min, max, title }) => {
                assert!((*min - 0.0).abs() < 1e-9 && (*max - 10.0).abs() < 1e-9);
                assert_eq!(title, "t");
            }
            other => panic!("应为数值轴：{other:?}"),
        }
        assert_eq!(spec.series[0].points, vec![(2.0, 5.0), (8.0, 15.0)]);
    }

    #[test]
    fn parses_function_sampling() {
        let spec = parse("xychart\nx-axis \"t\" -6.5 --> 6.5\nline \"sin\" (t, sin(t)) samples 5 from -1 to 1\n")
            .expect("函数采样应能解析");
        let function = spec.series[0].function.as_ref().expect("应有函数");
        assert_eq!(function.samples, 5);
        assert_eq!(function.range, Some((-1.0, 1.0)));
    }

    #[test]
    fn parses_point_labels_and_value_labels() {
        let spec = parse("xychart\nx-axis [A, B]\nbar \"s\" [5 \"峰值\", 6] labels\n").expect("应能解析");
        assert!(spec.series[0].show_values);
        assert_eq!(spec.series[0].labels[0], Some("峰值".to_string()));
        assert_eq!(spec.series[0].labels[1], None);
    }

    #[test]
    fn rejects_plantuml_dialect_with_a_hint() {
        for source in [
            "@startchart\nh-axis [A, B]\nv-axis 0 --> 10\nbar [1, 2]\n@endchart\n",
            "h-axis [A, B]\nv-axis 0 --> 10\nbar [1, 2]\n",
            "xychart\nx-axis [A, B]\npie \"x\" [A: 1]\n",
            "xychart\nx-axis [A, B]\narea \"x\" [1, 2]\n",
            "xychart horizontal\nx-axis [A]\nbar [1]\n",
        ] {
            let error = parse(source).expect_err("PlantUML 写法应被拒绝");
            assert!(
                error.contains("plantuml") && error.contains("第"),
                "错误里要给出指路：{error}"
            );
        }
    }

    #[test]
    fn rejects_trailing_garbage_after_data() {
        let error = parse("xychart\nline \"A\" [1, 2] line \"B\" [3, 4]\n")
            .expect_err("方括号后还有内容应报错");
        assert!(error.contains("单独一行"), "{error}");
    }

    #[test]
    fn rejects_bad_input_with_line_numbers() {
        assert!(parse("xychart\nbar [a, b]\n").is_err());
        assert!(parse("xychart\nx-axis [A]\n").is_err(), "没有序列应报错");
        assert!(parse("xychart\nbogus 1\n").is_err());
        assert!(parse("xychart\nline \"f\" (t, 1/0) samples 5\n").is_err() == false);
    }
}
