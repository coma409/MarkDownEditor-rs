//! 语法解析：一份解析器同时吃 Mermaid `xychart` 与 PlantUML `@startchart` 两种写法。
//!
//! Mermaid 那边有权威 EBNF（`packages/diagram-xychart/grammar/xychart.ebnf`）+ 手写
//! lexer/parser；PlantUML 那边是逐行认关键字的命令式解析（`ChartDiagram.java`）。两者
//! 的共同点足够多（`title` / 轴 / `bar` / `line` / `legend` / `grid`），所以这里走
//! 「按行认关键字」这一层：比完整文法实现短得多，又能同时接受两种方言的示例文档。
//!
//! 支持的语句：
//!
//! ```text
//! xychart[-beta] [vertical|horizontal]   图表框架标记（Mermaid）
//! @startchart / @endchart                图表框架标记（PlantUML）
//! title <文本>                            标题
//! x-axis | h-axis  [<标题>] [a, b]        类目轴
//! x-axis | h-axis  [<标题>] min --> max   数值轴
//! y-axis | v-axis  [<标题>] min --> max [spacing N] [grid]
//! y-axis | v-axis  ... ticks [0:"差", 50:"中", 100:"好"]     自定义刻度标签
//! v2-axis <同上>                          副 y 轴（右侧）
//! bar    [<名称>] [45, 62, 58] [#3498db] [v2]
//! line   [<名称>] [(-10,0), (2,10)] [#3498db] [v2]
//! area   [<名称>] [45, 62, 58]            面积图
//! scatter[<名称>] [(1,12), (6,34)] <<square|triangle|diamond>>
//! line   [<名称>] (t, 0.5*t*t) samples 41 [from -10 to 10]     函数采样
//! stackMode grouped|stacked               多序列并排 / 堆叠
//! annotation "峰值" at (Q5, 83) [<<arrow>>]
//! orientation horizontal                  横向图表
//! legend right|bottom|left|top
//! grid
//! ```

use crate::theme::Rgb;

use super::expr::Expr;
use super::model::{
    Annotation, Axis, ChartType, FunctionSeries, LegendPos, Marker, Orientation, PieSpec,
    RadarSeries, Series, SeriesKind, Slice, Spec, StackMode, XAxis,
};

/// 默认采样点数（函数采样没写 `samples N` 时）
const DEFAULT_SAMPLES: usize = 121;

/// 解析图表源码。错误信息带行号，方便直接对着源码改。
pub fn parse(source: &str) -> Result<Spec, String> {
    let mut spec = Spec::default();
    let mut in_style = false;
    // `pie "Air"` 之后紧跟的 `* 名称 : 值` 列表项
    let mut pie_awaits_items = false;

    for (index, raw_line) in source.lines().enumerate() {
        let line_no = index + 1;
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();

        // PlantUML 的 <style> 块：整段跳过（一期不实现样式表）
        if lower.starts_with("<style") {
            in_style = true;
            continue;
        }
        if lower.starts_with("</style") {
            in_style = false;
            continue;
        }
        if in_style {
            continue;
        }
        // 图表框架标记
        if lower == "@startchart" || lower == "@endchart" {
            continue;
        }
        if lower.starts_with("xychart") {
            let horizontal = lower
                .split_whitespace()
                .any(|word| word == "horizontal");
            if horizontal {
                spec.orientation = Orientation::Horizontal;
            }
            continue;
        }
        // 注释（Mermaid `%%`、PlantUML `'`、常见 `//`）
        if line.starts_with('%') || line.starts_with('\'') || line.starts_with("//") {
            continue;
        }
        // 无障碍信息：画面上不体现
        if lower.starts_with("acctitle") || lower.starts_with("accdescr") {
            continue;
        }

        // 饼图的列表项：`* Nitrogen : 78` / `- Oxygen : 21`
        // 顺手也接受单写一行的选项（`labels` / `percent` / `donut 40%`）
        if pie_awaits_items {
            if let Some(item) = strip_list_marker(line) {
                let slice = parse_slice(item, line_no)?;
                if let Some(pie) = spec.polar.pie.as_mut() {
                    pie.slices.push(slice);
                }
                continue;
            }
            if let Some(pie) = spec.polar.pie.as_mut() {
                let mut handled = true;
                for word in line.split_whitespace() {
                    match word.to_ascii_lowercase().as_str() {
                        "labels" => pie.show_labels = true,
                        "percent" => pie.show_percent = true,
                        "donut" => pie.donut = pie.donut.or(Some(0.5)),
                        other if parse_percent(other).is_some() => {
                            pie.donut = Some(parse_percent(other).unwrap_or(0.5));
                        }
                        _ => handled = false,
                    }
                }
                if handled {
                    continue;
                }
            }
            pie_awaits_items = false;
        }

        let (keyword, rest) = split_keyword(line);
        match keyword.as_str() {
            "title" => spec.title = unquote(rest).trim().to_string(),
            "x-axis" | "h-axis" => spec.x = Some(parse_x_axis(rest, &mut spec)?),
            "y-axis" | "v-axis" => spec.y = parse_y_axis(rest, line_no, &mut spec)?,
            "v2-axis" | "y2-axis" => spec.y2 = Some(parse_y_axis(rest, line_no, &mut spec)?),
            "bar" => spec
                .series
                .push(parse_series(SeriesKind::Bar, rest, line_no)?),
            "line" => spec
                .series
                .push(parse_series(SeriesKind::Line, rest, line_no)?),
            "area" => spec
                .series
                .push(parse_series(SeriesKind::Area, rest, line_no)?),
            "scatter" => spec
                .series
                .push(parse_series(SeriesKind::Scatter, rest, line_no)?),
            "legend" => spec.legend = Some(parse_legend(rest)),
            "grid" => spec.grid = true,
            "orientation" => {
                spec.orientation = if rest.to_ascii_lowercase().starts_with("horizontal") {
                    Orientation::Horizontal
                } else {
                    Orientation::Vertical
                };
            }
            "stackmode" => {
                spec.stack = if rest.to_ascii_lowercase().starts_with("stacked") {
                    StackMode::Stacked
                } else {
                    StackMode::Grouped
                };
            }
            "annotation" => spec.annotations.push(parse_annotation(rest, line_no)?),
            "a-axis" | "aaxis" => {
                let categories: Vec<String> = bracket_content(rest)
                    .map(|inner| {
                        split_top_level(inner, ',')
                            .into_iter()
                            .map(|item| unquote(item).trim().to_string())
                            .filter(|item| !item.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if categories.is_empty() {
                    return Err(format!(
                        "第 {line_no} 行：a-axis 需要类目列表，例如 a-axis [Dev, Ops, QA]"
                    ));
                }
                spec.polar.categories = categories;
            }
            "r-axis" | "raxis" => {
                if lower.contains("circle") {
                    spec.polar.circle_grid = true;
                }
                // `grid polygon` 是默认形状，两个关键字都摘掉，免得干扰范围/间距解析
                let text = rest.replace("polygon", " ").replace("circle", " ");
                let mut throwaway = Spec::default();
                spec.polar.radial = parse_y_axis(&text, line_no, &mut throwaway)?;
                // 雷达图的环本来就画，不吃全局 grid 开关
                spec.polar.radial.grid = false;
            }
            "pie" => {
                if spec.polar.pie.is_some() {
                    return Err(format!("第 {line_no} 行：一张图里只能有一个 pie"));
                }
                let pie = parse_pie(rest, line_no)?;
                pie_awaits_items = pie.slices.is_empty();
                spec.polar.pie = Some(pie);
            }
            "radar" => {
                let series = parse_radar(rest, line_no, &mut spec)?;
                spec.polar.radar.push(series);
            }
            "spacing" | "ticks" => {
                return Err(format!(
                    "第 {line_no} 行：独立的 {keyword} 语句无效，请写在对应轴上（如 y-axis 0 --> 100 {keyword} …）"
                ));
            }
            other => {
                return Err(format!("第 {line_no} 行无法识别：{other}（原文：{line}）"));
            }
        }
    }

    match spec.chart_type() {
        ChartType::Cartesian if spec.series.is_empty() => {
            return Err("图表里没有任何数据序列（bar / line / area / scatter）".to_string());
        }
        ChartType::Pie => {
            let pie = spec.polar.pie.as_ref().expect("已判定为饼图");
            if pie.slices.is_empty() {
                return Err("饼图里没有任何扇区数据".to_string());
            }
            if !spec.series.is_empty() {
                return Err("饼图不能和 bar / line / area / scatter 混用".to_string());
            }
        }
        ChartType::Radar => {
            if !spec.series.is_empty() {
                return Err("雷达图不能和 bar / line / area / scatter 混用".to_string());
            }
            if spec.polar.categories.len() < 3 && spec.polar.radar.iter().all(|s| s.values.len() < 3) {
                return Err("雷达图至少需要 3 个类目（a-axis 或每条序列 3 个值）".to_string());
            }
        }
        ChartType::Cartesian => {}
    }
    Ok(spec)
}

/// 拆第一个词作关键字（小写），其余部分为参数。
fn split_keyword(line: &str) -> (String, &str) {
    match line.find(char::is_whitespace) {
        Some(position) => (
            line[..position].to_ascii_lowercase(),
            line[position..].trim_start(),
        ),
        None => (line.to_ascii_lowercase(), ""),
    }
}

/// `x-axis` / `h-axis`。
fn parse_x_axis(rest: &str, spec: &mut Spec) -> Result<XAxis, String> {
    let mut text = rest.trim();
    let mut title = String::new();
    if let Some((quoted, after)) = take_quoted(text) {
        title = quoted;
        text = after.trim_start();
    }
    let (text, grid, _) = strip_axis_modifiers(text)?;
    if grid {
        spec.grid = true;
    }

    if let Some((min, max)) = parse_range(&text) {
        let (min, max) = if min == max { (min, min + 1.0) } else { (min, max) };
        return Ok(XAxis::Linear { min, max, title });
    }
    if let Some(inner) = bracket_content(&text) {
        let categories = split_top_level(inner, ',')
            .into_iter()
            .map(|item| unquote(item).trim().to_string())
            .collect();
        return Ok(XAxis::Band { categories, title });
    }
    // 只有标题（或什么都没写）：数据由序列推断
    let title = if title.is_empty() {
        unquote(&text).trim().to_string()
    } else {
        title
    };
    Ok(XAxis::Auto { title })
}

/// `y-axis` / `v-axis` / `v2-axis`。
fn parse_y_axis(rest: &str, line_no: usize, spec: &mut Spec) -> Result<Axis, String> {
    let mut text = rest.trim();
    let mut title = String::new();
    if let Some((quoted, after)) = take_quoted(text) {
        title = quoted;
        text = after.trim_start();
    }
    // 自定义刻度要先摘出来（里面带引号与冒号，会干扰后续按空白分词）
    let mut custom_ticks = Vec::new();
    if let Some((before, ticks)) = extract_ticks(text, line_no)? {
        custom_ticks = ticks;
        text = before;
    }
    let (text, grid, spacing) = strip_axis_modifiers(&text)?;
    if grid {
        spec.grid = true;
    }
    let range = parse_range(&text);
    if range.is_none() && !text.trim().is_empty() && title.is_empty() {
        // 既没有范围也没有别的数字：当成标题
        title = unquote(&text).trim().to_string();
    }
    if let Some((min, max)) = range {
        if max <= min {
            return Err(format!(
                "第 {line_no} 行：y 轴范围必须递增（当前 {min} --> {max}）"
            ));
        }
    }
    Ok(Axis {
        title,
        range,
        spacing,
        custom_ticks,
        grid,
    })
}

/// 摘出 `ticks [0:"Poor", 50:"Average"]`，返回「去掉它的剩余文本」与解析结果。
fn extract_ticks(text: &str, line_no: usize) -> Result<Option<(&str, Vec<(f64, String)>)>, String> {
    let lower = text.to_ascii_lowercase();
    let Some(position) = lower.find("ticks") else {
        return Ok(None);
    };
    let before_word = &text[..position];
    // 必须是独立词（前面是空白或开头）
    if !before_word.is_empty() && !before_word.ends_with(char::is_whitespace) {
        return Ok(None);
    }
    let after = &text[position + "ticks".len()..];
    let Some(inner) = bracket_content(after) else {
        return Err(format!("第 {line_no} 行：ticks 后面要跟方括号，如 ticks [0:\"差\", 100:\"好\"]"));
    };
    let mut ticks = Vec::new();
    for item in split_top_level(inner, ',') {
        let (value_part, label_part) = item.split_once(':').ok_or_else(|| {
            format!("第 {line_no} 行：自定义刻度要写成 值:\"标签\"（当前 {}）", item.trim())
        })?;
        let value = parse_number(value_part)
            .ok_or_else(|| format!("第 {line_no} 行：自定义刻度的值不是数字（{}）", value_part.trim()))?;
        // 标签必须带引号：`ticks [50:30]` 几乎一定是写错了冒号位置
        let label_text = label_part.trim();
        if !label_text.starts_with('"') {
            return Err(format!(
                "第 {line_no} 行：自定义刻度要写成 值:\"标签\"，标签需要引号（当前 {}）",
                item.trim()
            ));
        }
        ticks.push((value, unquote(label_text).trim().to_string()));
    }
    Ok(Some((before_word, ticks)))
}

/// 去掉轴行尾部的修饰词：`grid` / `spacing N` / `label-top` 之类。
fn strip_axis_modifiers(text: &str) -> Result<(String, bool, Option<f64>), String> {
    let mut grid = false;
    let mut spacing = None;
    let mut kept: Vec<&str> = Vec::new();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut index = 0;
    while index < words.len() {
        let word = words[index].to_ascii_lowercase();
        match word.as_str() {
            "grid" => {
                grid = true;
                index += 1;
            }
            "spacing" => {
                spacing = words.get(index + 1).and_then(|value| parse_number(value));
                index += 2;
            }
            "label-top" | "label-right" | "label-left" | "label-bottom" => index += 1,
            _ => {
                kept.push(words[index]);
                index += 1;
            }
        }
    }
    Ok((kept.join(" "), grid, spacing))
}

/// 一条序列：`bar "名称" [值…] [#颜色] [v2]`，或函数采样 `line (t, 表达式) samples N`。
fn parse_series(kind: SeriesKind, rest: &str, line_no: usize) -> Result<Series, String> {
    let mut text = rest.trim().to_string();
    let mut axis2 = false;
    let mut marker = Marker::Circle;
    let mut color: Option<Rgb> = None;
    let mut show_values = false;

    // 尾部修饰词逐个摘除：颜色只认一次，其余可重复（顺序不限）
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
        if let Some(trimmed) = strip_trailing_word(&text, &["v2"]) {
            axis2 = true;
            text = trimmed;
            continue;
        }
        if let Some(trimmed) = strip_trailing_word(&text, &["labels"]) {
            show_values = true;
            text = trimmed;
            continue;
        }
        if let Some(trimmed) = strip_trailing_word(&text, &["smooth", "curved"]) {
            text = trimmed;
            continue;
        }
        // `marker triangle` 要整对摘掉，否则会只剩一个 `marker` 卡在行尾
        if let Some((head, shape)) = strip_marker_word(&text) {
            marker = shape;
            text = head;
            continue;
        }
        if let Some((head, shape)) = strip_shape_suffix(&text) {
            marker = shape;
            text = head;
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
                axis2,
                marker,
                function: Some(function),
                ..Default::default()
            });
        }
    }

    let Some(bracket) = text.find('[') else {
        return Err(format!(
            "第 {line_no} 行：序列缺少方括号数据，例如 bar [1, 2, 3]"
        ));
    };
    let name = unquote(&text[..bracket]).trim().to_string();
    let after = &text[bracket..];
    let inner = bracket_content(after)
        .ok_or_else(|| format!("第 {line_no} 行：方括号没有闭合"))?;
    // 方括号后面只允许出现已经摘掉的修饰词（颜色 / v2 / labels / 标记形状）。
    // 还有别的东西说明这一行写坏了（常见：把两条序列挤在一行），静默丢弃会让人查半天
    let tail = matching_bracket(after)
        .map(|close| after[close + 1..].trim())
        .unwrap_or("");
    if !tail.is_empty() {
        return Err(format!(
            "第 {line_no} 行：方括号后面还有多余内容「{tail}」——每条序列要单独一行"
        ));
    }

    let mut series = Series {
        kind,
        name,
        color,
        axis2,
        marker,
        show_values,
        ..Default::default()
    };
    if inner.contains('(') {
        for item in split_top_level(inner, ',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            // 逐点标签：`(1,2) "peak"`
            let (item, label) = split_trailing_quoted(item);
            // 括号内的逗号会被 split_top_level 保护住，所以这里拿到的是一整个 (x,y)
            let body = item.trim_start_matches('(').trim_end_matches(')').trim();
            let parts = split_top_level(body, ',');
            if parts.len() < 2 {
                return Err(format!("第 {line_no} 行：坐标对应写成 (x,y)，当前是 {item}"));
            }
            let x = parse_number(parts[0]).ok_or_else(|| {
                format!("第 {line_no} 行：坐标对的 x 不是数字（{}）", parts[0].trim())
            })?;
            let y = parse_number(parts[1]).ok_or_else(|| {
                format!("第 {line_no} 行：坐标对的 y 不是数字（{}）", parts[1].trim())
            })?;
            series.points.push((x, y));
            series.labels.push(label);
        }
    } else {
        for item in split_top_level(inner, ',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            // 逐点标签：`5 "peak"`
            let (item, label) = split_trailing_quoted(item);
            let value = parse_number(item)
                .ok_or_else(|| format!("第 {line_no} 行：数据项不是数字（{item}）"))?;
            series.values.push(value);
            series.labels.push(label);
        }
    }
    if series.values.is_empty() && series.points.is_empty() {
        return Err(format!("第 {line_no} 行：序列没有任何数据"));
    }
    Ok(series)
}

/// 去掉尾部的某个标志词（`v2` / `labels` / `smooth` …），返回剩余文本。
fn strip_trailing_word(text: &str, words: &[&str]) -> Option<String> {
    let trimmed = text.trim_end();
    let lower = trimmed.to_ascii_lowercase();
    for word in words {
        if lower.ends_with(word) {
            let cut = trimmed.len() - word.len();
            let head = &trimmed[..cut];
            if head.is_empty() || head.ends_with(char::is_whitespace) {
                // 整行只有一个词时不允许摘（否则会摘成空串）
                if head.trim().is_empty() {
                    return None;
                }
                return Some(head.trim_end().to_string());
            }
        }
    }
    None
}

/// 散点标记形状后缀：`<<square>>` 或 `marker square`。返回「去掉后缀的文本」与形状。
fn strip_shape_suffix(text: &str) -> Option<(String, Marker)> {
    let trimmed = text.trim_end();
    let lower = trimmed.to_ascii_lowercase();
    // `<<square>>` 形式
    if lower.ends_with(">>") {
        if let Some(start) = lower.rfind("<<") {
            let name = &lower[start + 2..lower.len() - 2];
            if let Some(shape) = shape_from_name(name) {
                let head = trimmed[..start].trim_end();
                if !head.is_empty() {
                    return Some((head.to_string(), shape));
                }
            }
        }
    }
    // `marker square` / 直接写 `square` 形式
    if let Some(cut) = trimmed.rfind(char::is_whitespace) {
        let name = &lower[cut + 1..];
        if let Some(shape) = shape_from_name(name) {
            let head = trimmed[..cut].trim_end();
            if !head.is_empty() {
                return Some((head.to_string(), shape));
            }
        }
    }
    None
}

/// `marker triangle` 形式（两个词一起摘）。返回「去掉后的文本」与形状。
fn strip_marker_word(text: &str) -> Option<(String, Marker)> {
    let trimmed = text.trim_end();
    let cut = trimmed.rfind(char::is_whitespace)?;
    let shape = shape_from_name(&trimmed[cut + 1..].to_ascii_lowercase())?;
    let head = trimmed[..cut].trim_end();
    let head_cut = head.rfind(char::is_whitespace)?;
    if !head[head_cut + 1..].eq_ignore_ascii_case("marker") {
        return None;
    }
    let rest = head[..head_cut].trim_end();
    if rest.is_empty() {
        return None;
    }
    Some((rest.to_string(), shape))
}

fn shape_from_name(name: &str) -> Option<Marker> {
    Some(match name.trim() {
        "circle" => Marker::Circle,
        "square" | "rect" => Marker::Square,
        "triangle" => Marker::Triangle,
        "diamond" => Marker::Diamond,
        _ => return None,
    })
}

/// 找到函数采样的那个左括号：引号内的括号（如序列名 `"sin(t)"`）不算数。
fn find_data_paren(text: &str) -> Option<usize> {
    let trimmed = text.trim_start();
    let offset = text.len() - trimmed.len();
    if trimmed.starts_with('"') {
        // 跳过整个引号段，再找数据括号
        let mut in_quote = false;
        for (index, ch) in trimmed.char_indices() {
            if ch == '"' {
                in_quote = !in_quote;
                continue;
            }
            if !in_quote && ch == '(' {
                return Some(offset + index);
            }
        }
        return None;
    }
    text.find('(')
}

/// 函数采样：`"名称" (t, 表达式) samples 41 [from a to b]`。
///
/// 只解析表达式与采样参数——区间没写时要跟随 x 轴范围，那是布局层才知道的事。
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
        .ok_or_else(|| format!("第 {line_no} 行：函数采样要写成 (t, 表达式)"))?;
    let variable = variable.trim();
    if variable != "t" && variable != "x" {
        return Err(format!(
            "第 {line_no} 行：函数采样的自变量只能是 t 或 x（当前 {variable}）"
        ));
    }
    let expr = Expr::parse(expression.trim())
        .map_err(|err| format!("第 {line_no} 行：表达式解析失败 —— {err}"))?;

    // 尾部：samples N、from a to b
    let mut samples = DEFAULT_SAMPLES;
    let mut range: Option<(f64, f64)> = None;
    let words: Vec<&str> = tail.split_whitespace().collect();
    let mut index = 0;
    while index < words.len() {
        match words[index].to_ascii_lowercase().as_str() {
            "samples" | "sample" | "steps" => {
                if let Some(value) = words.get(index + 1).and_then(|word| word.parse::<usize>().ok())
                {
                    samples = value.clamp(2, 10_000);
                }
                index += 2;
            }
            "from" => {
                let from = words.get(index + 1).and_then(|word| parse_number(word));
                let to = words
                    .get(index + 3)
                    .filter(|_| words.get(index + 2).is_some_and(|w| w.to_ascii_lowercase() == "to"))
                    .and_then(|word| parse_number(word));
                if let (Some(from), Some(to)) = (from, to) {
                    range = Some((from, to));
                }
                index += 4;
            }
            _ => index += 1,
        }
    }

    if let Some((from, to)) = range {
        if !(to > from) {
            return Err(format!(
                "第 {line_no} 行：函数采样区间必须递增（当前 {from} 到 {to}）"
            ));
        }
    }
    Ok((
        name,
        FunctionSeries {
            expr,
            range,
            samples,
        },
    ))
}

/// `annotation "峰值" at (Q5, 83) <<arrow>>`。
fn parse_annotation(rest: &str, line_no: usize) -> Result<Annotation, String> {
    let text = rest.trim();
    let (label, after) = take_quoted(text).unwrap_or_else(|| (unquote(text).to_string(), ""));
    let after = after.trim();
    let arrow = after.to_ascii_lowercase().contains("<<arrow>>");
    let Some(at) = after.to_ascii_lowercase().find("at") else {
        return Err(format!(
            "第 {line_no} 行：标注缺少位置，例如 annotation \"峰值\" at (Q5, 83)"
        ));
    };
    let coordinates = &after[at + 2..];
    let Some(inner) = bracket_content(&coordinates.replace('(', "[").replace(')', "]"))
        .map(|value| value.to_string())
    else {
        return Err(format!("第 {line_no} 行：标注位置要写成 (x, y)"));
    };
    let parts = split_top_level(&inner, ',');
    if parts.len() < 2 {
        return Err(format!("第 {line_no} 行：标注位置要写成 (x, y)"));
    }
    let x = unquote(parts[0]).trim().to_string();
    let y = parse_number(parts[1])
        .ok_or_else(|| format!("第 {line_no} 行：标注的 y 不是数字（{}）", parts[1].trim()))?;
    Ok(Annotation {
        text: label.trim().to_string(),
        x,
        y,
        arrow,
    })
}

fn parse_legend(rest: &str) -> LegendPos {
    let word = rest
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match word.as_str() {
        "bottom" | "top" => LegendPos::Bottom,
        _ => LegendPos::Right,
    }
}

// ── 小工具 ────────────────────────────────────────────────────────────────

/// 若文本以引号开头，取出引号内的内容与余下部分（PlantUML 标题可能带空格与括号）。
fn take_quoted(text: &str) -> Option<(String, &str)> {
    let text = text.trim_start();
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if first != '"' {
        return None;
    }
    for (index, ch) in chars {
        if ch == '"' {
            return Some((text[1..index].to_string(), &text[index + 1..]));
        }
    }
    None
}

/// 去掉最外层引号（没有引号就原样返回）。
fn unquote(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

/// 第一个 `[` 到最后一个 `]` 之间的内容。
fn bracket_content(text: &str) -> Option<&str> {
    let start = text.find('[')?;
    let end = text.rfind(']')?;
    if end <= start {
        return None;
    }
    Some(&text[start + 1..end])
}

/// 按分隔符切分，跳过引号内与括号内的分隔符。
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut in_quote = false;
    let mut start = 0;
    for (index, ch) in text.char_indices() {
        match ch {
            '"' => in_quote = !in_quote,
            '(' if !in_quote => depth += 1,
            ')' if !in_quote => depth -= 1,
            _ => {}
        }
        if ch == separator && !in_quote && depth == 0 {
            out.push(&text[start..index]);
            start = index + ch.len_utf8();
        }
    }
    out.push(&text[start..]);
    out
}

/// `min --> max`。
fn parse_range(text: &str) -> Option<(f64, f64)> {
    let (head, tail) = text.split_once("-->")?;
    let min = last_number(head)?;
    let max = first_number(tail)?;
    Some((min, max))
}

/// 头部最后一个能完整解析的数值（`"t" -10` → `-10`）。
fn last_number(text: &str) -> Option<f64> {
    text.split_whitespace()
        .rev()
        .find_map(|word| word.trim_matches(|ch: char| ch == '"' || ch == ',').parse().ok())
}

/// 尾部第一个数值（`10 spacing 2` 已被剥掉修饰词，这里再兜一层）。
fn first_number(text: &str) -> Option<f64> {
    text.split_whitespace().find_map(parse_number)
}

/// 取开头的数字（允许后面的标签，如 `5 "peak"`）。
fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim().trim_matches(|ch: char| ch == '"' || ch == ',');
    if text.is_empty() {
        return None;
    }
    if let Ok(value) = text.parse::<f64>() {
        return Some(value);
    }
    let end = text
        .find(|ch: char| !(ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+' | 'e' | 'E')))
        .unwrap_or(text.len());
    if end == 0 {
        return None;
    }
    text[..end].parse::<f64>().ok()
}

/// 最后一个空白分隔的词与它前面的内容。
fn split_last_token(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_end();
    let cut = text.rfind(char::is_whitespace)?;
    Some((text[..cut].trim_end(), text[cut..].trim()))
}

/// `#3498db` / `#rgb` / 少量颜色名。
fn parse_color(token: &str) -> Option<Rgb> {
    if let Some(hex) = token.strip_prefix('#') {
        let digits: Vec<u8> = hex
            .chars()
            .map(|ch| ch.to_digit(16).map(|value| value as u8))
            .collect::<Option<Vec<u8>>>()?;
        return match digits.len() {
            3 => Some(Rgb(digits[0] * 17, digits[1] * 17, digits[2] * 17)),
            6 => Some(Rgb(
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
            )),
            _ => None,
        };
    }
    match token.to_ascii_lowercase().as_str() {
        "red" => Some(Rgb(0xc0, 0x39, 0x2b)),
        "green" => Some(Rgb(0x27, 0xae, 0x60)),
        "blue" => Some(Rgb(0x26, 0x8b, 0xd2)),
        "orange" => Some(Rgb(0xe6, 0x7e, 0x22)),
        "purple" => Some(Rgb(0x8e, 0x44, 0xad)),
        "gold" => Some(Rgb(0xf1, 0xc4, 0x0f)),
        "teal" => Some(Rgb(0x16, 0xa0, 0x85)),
        "gray" | "grey" => Some(Rgb(0x95, 0xa5, 0xa6)),
        "black" => Some(Rgb(0x2c, 0x3e, 0x50)),
        _ => None,
    }
}

// ── 饼图 / 雷达图 ──────────────────────────────────────────────────────

/// 去掉列表项前缀（`*` / `-` / `+`），不是列表项返回 `None`。
fn strip_list_marker(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let mut chars = trimmed.chars();
    match chars.next()? {
        '*' | '-' | '+' => {
            let rest = &trimmed[1..];
            if rest.starts_with(char::is_whitespace) || rest.is_empty() {
                Some(rest.trim_start())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// 从首个 `[` 起找配对的 `]`（数据里可能还有括号，逐层计数）。
fn matching_bracket(text: &str) -> Option<usize> {
    let open = text.find('[')?;
    let mut depth = 0usize;
    for (index, ch) in text[open..].char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(open + index);
                }
            }
            _ => {}
        }
    }
    None
}

/// 把数据项尾部的引号标签摘出来：`5 "peak"` → (`5 `, Some("peak"))。
fn split_trailing_quoted(item: &str) -> (&str, Option<String>) {
    let trimmed = item.trim_end();
    if !trimmed.ends_with('"') {
        return (item, None);
    }
    // 从末尾往前找配对的引号
    let bytes = trimmed.as_bytes();
    let mut index = trimmed.len() - 1;
    while index > 0 {
        index -= 1;
        if bytes[index] == b'"' {
            let head = &trimmed[..index];
            if head.ends_with(|ch: char| ch.is_ascii_digit() || ch == '.' || ch == ' ' || ch == ')') {
                let label = trimmed[index + 1..trimmed.len() - 1].to_string();
                return (head, Some(label));
            }
            break;
        }
    }
    (item, None)
}

/// 一个扇区：`Nitrogen: 78` / `78` / `Oxygen : 21 #ff0000`。
fn parse_slice(item: &str, line_no: usize) -> Result<Slice, String> {
    let item = item.trim();
    if item.is_empty() {
        return Err(format!("第 {line_no} 行：饼图的扇区是空的"));
    }
    // 尾部颜色
    let mut color = None;
    let mut body = item;
    if let Some((before, token)) = split_last_token(item) {
        if let Some(parsed) = parse_color(token) {
            color = Some(parsed);
            body = before;
        }
    }
    let (label, value_text) = match body.split_once(':') {
        Some((left, right)) => (unquote(left).trim().to_string(), right.trim()),
        None => (String::new(), body.trim()),
    };
    let value = parse_number(value_text)
        .ok_or_else(|| format!("第 {line_no} 行：扇区「{}」的值不是数字", item))?;
    if value < 0.0 {
        return Err(format!("第 {line_no} 行：饼图不能有负值（{item}）"));
    }
    Ok(Slice {
        label,
        value,
        color,
    })
}

/// `pie "Air" [Nitrogen: 78, Oxygen: 21] labels percent donut 40%`
fn parse_pie(rest: &str, line_no: usize) -> Result<PieSpec, String> {
    let mut text = rest.trim().to_string();
    let mut pie = PieSpec::default();
    if let Some((quoted, after)) = take_quoted(&text) {
        pie.name = quoted.trim().to_string();
        text = after.trim().to_string();
    }
    // 选项（顺序任意）
    let mut remaining = String::new();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut index = 0;
    while index < words.len() {
        let word = words[index].to_ascii_lowercase();
        match word.as_str() {
            "labels" => pie.show_labels = true,
            "percent" => pie.show_percent = true,
            "donut" => {
                let next = words.get(index + 1).copied().unwrap_or_default();
                if let Some(hole) = parse_percent(next) {
                    pie.donut = Some(hole);
                    index += 1;
                } else {
                    pie.donut = Some(0.5);
                }
            }
            _ => {
                remaining.push_str(words[index]);
                remaining.push(' ');
            }
        }
        index += 1;
    }
    let remaining = remaining.trim().to_string();
    if let Some(inner) = bracket_content(&remaining) {
        for item in split_top_level(inner, ',') {
            if item.trim().is_empty() {
                continue;
            }
            pie.slices.push(parse_slice(item, line_no)?);
        }
    } else if !remaining.is_empty() {
        return Err(format!(
            "第 {line_no} 行：pie 的数据要写在方括号里，例如 pie \"占比\" [A: 60, B: 40]"
        ));
    }
    if !pie.slices.is_empty() && pie.slices.iter().all(|slice| slice.value <= 0.0) {
        return Err(format!("第 {line_no} 行：饼图至少要有一个大于 0 的扇区"));
    }
    Ok(pie)
}

/// `40%` → 0.4；`0.4` → 0.4；不是比例时返回 `None`。
fn parse_percent(text: &str) -> Option<f32> {
    let text = text.trim();
    if let Some(number) = text.strip_suffix('%') {
        let value: f32 = number.trim().parse().ok()?;
        return Some((value / 100.0).clamp(0.0, 0.95));
    }
    let value: f32 = text.parse().ok()?;
    if (0.0..=0.95).contains(&value) {
        Some(value)
    } else {
        None
    }
}

/// `radar "Team 1" [4, 3, 5] #3366CC labels` / `radar "Team 2" [QA: 2, Dev: 5]`
fn parse_radar(rest: &str, line_no: usize, spec: &mut Spec) -> Result<RadarSeries, String> {
    let mut text = rest.trim().to_string();
    let mut series = RadarSeries::default();
    if let Some((quoted, after)) = take_quoted(&text) {
        series.name = quoted.trim().to_string();
        text = after.trim().to_string();
    }
    // 尾部修饰词：颜色、labels
    loop {
        if let Some((before, token)) = split_last_token(&text) {
            if let Some(color) = parse_color(token) {
                series.color = Some(color);
                text = before.to_string();
                continue;
            }
            if token.eq_ignore_ascii_case("labels") {
                series.show_labels = true;
                text = before.to_string();
                continue;
            }
        }
        break;
    }

    let Some(inner) = bracket_content(&text) else {
        return Err(format!(
            "第 {line_no} 行：radar 的数据要写在方括号里，例如 radar \"A\" [4, 3, 5]"
        ));
    };
    let mut keys: Vec<String> = Vec::new();
    for item in split_top_level(inner, ',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let (key, value_text) = match item.split_once(':') {
            Some((left, right)) => (Some(unquote(left).trim().to_string()), right.trim()),
            None => (None, item),
        };
        if let Some(key) = &key {
            keys.push(key.clone());
        }
        // 缺值：`-` 或空
        let value = if value_text.is_empty() || value_text == "-" || value_text.eq_ignore_ascii_case("null") {
            None
        } else {
            Some(parse_number(value_text).ok_or_else(|| {
                format!("第 {line_no} 行：radar 的值不是数字（{item}）")
            })?)
        };
        series.values.push(value);
    }
    if series.values.is_empty() {
        return Err(format!("第 {line_no} 行：radar 没有任何值"));
    }
    // 值里带了名字、而 a-axis 没给：就用它们当角度类目
    if spec.polar.categories.is_empty() && !keys.is_empty() && keys.len() == series.values.len() {
        spec.polar.categories = keys;
    }
    Ok(series)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mermaid_band_chart() {
        let spec = parse(
            "xychart-beta\n\
             title \"季度营收\"\n\
             x-axis [Q1, Q2, Q3, Q4]\n\
             y-axis \"Revenue\" 0 --> 100\n\
             bar \"Sales\" [45, 62, 58, 70] #1f77b4\n\
             line \"Target\" [50, 55, 60, 65]\n\
             legend right\n",
        )
        .expect("应能解析 Mermaid 写法");
        assert_eq!(spec.title, "季度营收");
        assert_eq!(spec.series.len(), 2);
        assert_eq!(spec.y.title, "Revenue");
        assert_eq!(spec.y.range, Some((0.0, 100.0)));
        assert_eq!(spec.legend, Some(LegendPos::Right));
        match spec.x.as_ref().expect("应有 x 轴") {
            XAxis::Band { categories, .. } => assert_eq!(categories, &["Q1", "Q2", "Q3", "Q4"]),
            other => panic!("应为类目轴，实际 {other:?}"),
        }
        assert_eq!(spec.series[0].kind, SeriesKind::Bar);
        assert_eq!(spec.series[0].name, "Sales");
        assert_eq!(spec.series[0].values, vec![45.0, 62.0, 58.0, 70.0]);
        assert_eq!(spec.series[0].color, Some(Rgb(0x1f, 0x77, 0xb4)));
    }

    #[test]
    fn parses_numeric_x_axis_with_spacing_and_grid() {
        let spec = parse(
            "xychart\n\
             x-axis \"t\" -10 --> 10 spacing 2 label-right\n\
             v-axis \"f(t)\" -10 --> 50 spacing 10 label-top grid\n\
             line \"Trajectory\" [(-10,0), (2,10), (5,30)] #3498db\n",
        )
        .expect("应能解析 PlantUML 数值轴写法");
        match spec.x.as_ref().expect("应有 x 轴") {
            XAxis::Linear { min, max, title } => {
                assert_eq!((*min, *max), (-10.0, 10.0));
                assert_eq!(title, "t");
            }
            other => panic!("应为数值轴，实际 {other:?}"),
        }
        assert_eq!(spec.y.spacing, Some(10.0));
        assert!(spec.y.grid && spec.grid, "grid 修饰词应置位");
        assert_eq!(spec.series[0].points, vec![(-10.0, 0.0), (2.0, 10.0), (5.0, 30.0)]);
    }

    #[test]
    fn parses_plantuml_startchart_frame() {
        let spec = parse(
            "@startchart\n\
             h-axis [Jan, Feb, Mar]\n\
             v-axis 0 --> 100\n\
             bar \"Revenue\" [45, 62, 58, 70] #3498db\n\
             legend right\n\
             @endchart\n",
        )
        .expect("应能解析 @startchart");
        assert_eq!(spec.series[0].values, vec![45.0, 62.0, 58.0, 70.0]);
    }

    #[test]
    fn infers_axes_when_omitted() {
        let spec = parse("xychart\nline [3, 5, 4]\n").expect("无轴信息也应能解析");
        assert!(spec.x.is_none());
        assert!(spec.y.range.is_none());
        assert_eq!(spec.series[0].values, vec![3.0, 5.0, 4.0]);
    }

    #[test]
    fn keeps_quoted_data_point_labels_out_of_the_way() {
        let spec = parse("xychart\nbar \"销量\" [5 \"peak\", 6, 7]\n").expect("点标签应被忽略");
        assert_eq!(spec.series[0].values, vec![5.0, 6.0, 7.0]);
        assert_eq!(spec.series[0].name, "销量");
    }

    #[test]
    fn parses_area_scatter_and_markers() {
        let spec = parse(
            "xychart\n\
             area \"A\" [1, 2, 3] #4caf50\n\
             scatter \"S\" [(1,12), (6,34)] <<square>>\n\
             scatter \"T\" [(2,20)] marker triangle\n",
        )
        .expect("area / scatter 应能解析");
        assert_eq!(spec.series[0].kind, SeriesKind::Area);
        assert_eq!(spec.series[1].kind, SeriesKind::Scatter);
        assert_eq!(spec.series[1].marker, Marker::Square);
        assert_eq!(spec.series[1].points, vec![(1.0, 12.0), (6.0, 34.0)]);
    }

    #[test]
    fn parses_secondary_axis_flags() {
        let spec = parse(
            "xychart\n\
             x-axis [Q1, Q2]\n\
             v-axis \"Revenue\" 0 --> 100\n\
             v2-axis \"Share %\" 0 --> 50\n\
             bar \"营收\" [45, 62]\n\
             line \"份额\" [15, 20] v2\n",
        )
        .expect("副轴应能解析");
        assert!(spec.uses_secondary_axis());
        assert_eq!(spec.y2.as_ref().expect("应有副轴").range, Some((0.0, 50.0)));
        assert!(spec.series[1].axis2);
        assert!(!spec.series[0].axis2);
    }

    #[test]
    fn parses_stack_mode_and_orientation() {
        let spec = parse(
            "xychart horizontal\nstackMode stacked\nx-axis [A, B]\ny-axis 0 --> 10\nbar [1, 2]\nbar [3, 4]\n",
        )
        .expect("堆叠与横向应能解析");
        assert_eq!(spec.stack, StackMode::Stacked);
        assert_eq!(spec.orientation, Orientation::Horizontal);

        let grouped = parse("xychart\nstackMode grouped\nbar [1]\nbar [2]\n").expect("应能解析");
        assert_eq!(grouped.stack, StackMode::Grouped);
    }

    #[test]
    fn parses_custom_ticks() {
        let spec = parse(
            "xychart\nx-axis [A, B]\nv-axis 0 --> 100 ticks [0:\"差\", 50:\"中\", 100:\"好\"]\nbar [30, 90]\n",
        )
        .expect("自定义刻度应能解析");
        assert_eq!(
            spec.y.custom_ticks,
            vec![
                (0.0, "差".to_string()),
                (50.0, "中".to_string()),
                (100.0, "好".to_string())
            ]
        );
        // 刻度语法不能把范围吃掉
        assert_eq!(spec.y.range, Some((0.0, 100.0)));
    }

    #[test]
    fn parses_annotations() {
        let spec = parse(
            "xychart\nx-axis [Q1, Q2]\ny-axis 0 --> 100\nbar [45, 62]\n\
             annotation \"峰值\" at (Q2, 83) <<arrow>>\n\
             annotation \"目标线\" at (Q1, 60)\n",
        )
        .expect("标注应能解析");
        assert_eq!(spec.annotations.len(), 2);
        assert_eq!(spec.annotations[0].text, "峰值");
        assert_eq!(spec.annotations[0].x, "Q2");
        assert_eq!(spec.annotations[0].y, 83.0);
        assert!(spec.annotations[0].arrow);
        assert!(!spec.annotations[1].arrow);
    }

    #[test]
    fn parses_function_sampling() {
        let spec = parse(
            "xychart\nx-axis \"t\" -10 --> 10\ny-axis -10 --> 50\n\
             line \"抛物线\" (t, 0.5*t*t) samples 5 from -10 to 10\n",
        )
        .expect("函数采样应能解析");
        let function = spec.series[0].function.as_ref().expect("应记录函数采样");
        assert_eq!(function.samples, 5);
        assert_eq!(function.range, Some((-10.0, 10.0)));
        let points = function.expr.sample(-10.0, 10.0, 5);
        assert_eq!(points.len(), 5);
        assert!((points[0].0 + 10.0).abs() < 1e-9);
        assert!((points[2].1 - 0.0).abs() < 1e-9, "t=0 处应为 0");
        assert!((points[4].1 - 50.0).abs() < 1e-9);
    }

    #[test]
    fn function_sampling_tolerates_parens_in_the_name() {
        // 名字里的括号不能被当成数据括号（`line "sin(t)" (t, sin(t))`）
        let spec = parse("xychart\nx-axis -6 --> 6\nline \"sin(t)\" (t, sin(t)) samples 13\n")
            .expect("名字带括号也应能解析");
        assert_eq!(spec.series[0].name, "sin(t)");
        let function = spec.series[0].function.as_ref().expect("应记录函数采样");
        assert_eq!(function.samples, 13);
        assert!(function.range.is_none(), "没写区间时应跟随 x 轴");
        let points = function.expr.sample(-6.0, 6.0, 13);
        assert!(points.iter().all(|(_, y)| y.abs() <= 1.0 + 1e-9));
    }

    #[test]
    fn parses_pie_with_options_and_list_items() {
        let spec = parse("pie \"空气\" [Nitrogen: 78, Oxygen: 21] labels percent donut 40%\n")
            .expect("饼图应能解析");
        let pie = spec.polar.pie.as_ref().expect("应有饼图");
        assert_eq!(pie.name, "空气");
        assert_eq!(pie.slices.len(), 2);
        assert_eq!(pie.slices[0].label, "Nitrogen");
        assert!((pie.slices[0].value - 78.0).abs() < 1e-9);
        assert!(pie.show_labels && pie.show_percent);
        assert!((pie.donut.unwrap() - 0.4).abs() < 1e-6);
        assert_eq!(spec.chart_type(), ChartType::Pie);

        // 列表式：`pie "x"` 后面跟 `* 名称 : 值`
        let listed = parse("pie \"占比\"\n* 甲 : 60\n* 乙 : 40\n").expect("列表式应能解析");
        let pie = listed.polar.pie.as_ref().unwrap();
        assert_eq!(pie.slices.len(), 2);
        assert_eq!(pie.slices[1].label, "乙");
    }

    #[test]
    fn parses_radar_with_a_axis_and_keys() {
        let spec = parse(
            "radar \"Team\" [4, 3, 5] #3366CC labels\nradar \"B\" [QA: 2, Dev: 5, Ops: 3]\n\
             a-axis [Dev, Ops, QA]\nr-axis 0 --> 5 spacing 1 circle\n",
        )
        .expect("雷达图应能解析");
        assert_eq!(spec.polar.radar.len(), 2);
        assert_eq!(spec.polar.radar[0].name, "Team");
        assert!(spec.polar.radar[0].show_labels);
        assert_eq!(spec.polar.radar[0].values.len(), 3);
        assert_eq!(spec.polar.categories, vec!["Dev", "Ops", "QA"]);
        assert!(spec.polar.circle_grid);
        assert_eq!(spec.polar.radial.range, Some((0.0, 5.0)));
        assert_eq!(spec.chart_type(), ChartType::Radar);

        // 没写 a-axis 时，值里的键就是类目
        let keyed = parse("radar \"A\" [QA: 2, Dev: 5, Ops: 3]\n").expect("键应能当类目");
        assert_eq!(keyed.polar.categories, vec!["QA", "Dev", "Ops"]);
    }

    #[test]
    fn parses_point_labels() {
        let spec = parse("xychart\nbar \"s\" [3 \"峰值\", 7] labels\n").expect("点标签应能解析");
        let series = &spec.series[0];
        assert_eq!(series.labels[0].as_deref(), Some("峰值"));
        assert_eq!(series.labels[1], None);
        assert!(series.show_values);
        assert_eq!(series.values, vec![3.0, 7.0]);
    }

    #[test]
    fn rejects_polar_mixing_and_bad_values() {
        assert!(parse("pie \"p\" [A: 1, B: -2]\n").is_err(), "负值应报错");
        assert!(parse("pie \"p\" [A: 0]\n").is_err(), "全零应报错");
        assert!(parse("pie \"p\" [A: 1, B: 2]\nbar [1]\n").is_err(), "混用应报错");
        assert!(parse("radar \"r\" [1, 2]\n").is_err(), "少于 3 个类目应报错");
    }

    #[test]
    fn rejects_trailing_garbage_after_data() {
        // 把两条序列挤到一行：必须报错，不能只认第一条
        let error = parse("xychart\nline \"A\" [1, 2] line \"B\" [3, 4]\n")
            .expect_err("方括号后还有内容应报错");
        assert!(error.contains("第 2 行") && error.contains("单独一行"), "{error}");
        // 正常修饰词不受影响
        assert!(parse("xychart\nbar \"A\" [1, 2] #ff0000 v2 labels\n").is_ok());
    }

    #[test]
    fn rejects_bad_input_with_line_numbers() {
        let err = parse("xychart\nwhatever here\nbar [1]\n").expect_err("未知语句应报错");
        assert!(err.contains("第 2 行"), "{err}");
        let err = parse("xychart\ntitle 空图\n").expect_err("没有序列应报错");
        assert!(err.contains("没有任何数据序列"), "{err}");
        let err = parse("xychart\ny-axis 0 --> 10 ticks [50:30]\nbar [1]\n")
            .expect_err("刻度缺标签应报错");
        assert!(err.contains("值:\"标签\""), "{err}");
        let err = parse("xychart\nline \"f\" (t, sin(t)) from 10 to 0\n").expect_err("区间反了应报错");
        assert!(err.contains("递增"), "{err}");
    }

    #[test]
    fn parses_colors_and_modifiers() {
        assert_eq!(parse_color("#3498db"), Some(Rgb(0x34, 0x98, 0xdb)));
        assert_eq!(parse_color("#abc"), Some(Rgb(0xaa, 0xbb, 0xcc)));
        assert_eq!(parse_color("red"), Some(Rgb(0xc0, 0x39, 0x2b)));
        assert_eq!(parse_color("[1]"), None);
        assert_eq!(split_top_level("a, \"b,c\", (1,2)", ','), vec!["a", " \"b,c\"", " (1,2)"]);
    }
}
