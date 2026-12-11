//! 绘制：把布局结果写成 SVG。
//!
//! 产出的是普通 SVG，交给 `diagram::rasterize_svg`（resvg）光栅化——图表与公式、其它图表
//! 共用同一条「SVG → 位图」管线，字体回退、缩放、缓存都不必重做。

use crate::theme::Theme;

use super::layout::{Anchor, Bar, ChartLayout, Label, LegendItem, LineSeg, Polyline, Tick};
use super::measure::FONT_FAMILY_CSS;
use super::model::SeriesKind;

/// 折线线宽
const LINE_STROKE: f32 = 2.0;
/// 轴线线宽
const AXIS_STROKE: f32 = 1.0;

/// 布局 → SVG 文本。
pub fn render(layout: &ChartLayout, theme: &Theme) -> String {
    let mut out = String::with_capacity(8192);
    out.push_str(&format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0}" height="{h:.0}" viewBox="0 0 {w:.0} {h:.0}" font-family="{FONT_FAMILY_CSS}">"#,
        w = layout.width,
        h = layout.height,
    ));
    out.push_str(&format!(
        r##"<rect x="0" y="0" width="{:.0}" height="{:.0}" fill="#ffffff"/>"##,
        layout.width, layout.height
    ));

    let axis_color = theme.table_border.css();
    let axis_ref = axis_color.as_str();

    // 网格（画在轴与数据之下）
    for seg in &layout.grid {
        let rule = theme.rule.css();
        line(&mut out, seg, &rule, AXIS_STROKE);
    }

    // 柱
    for bar in &layout.bars {
        bar_path(&mut out, bar);
    }

    // 折线
    for polyline in &layout.lines {
        polyline_path(&mut out, polyline);
    }

    // 坐标轴与刻度
    line(&mut out, &layout.value_axis, axis_ref, AXIS_STROKE);
    line(&mut out, &layout.cat_axis, axis_ref, AXIS_STROKE);
    for tick in &layout.value_ticks {
        tick_mark(&mut out, tick, axis_ref);
    }
    for tick in &layout.cat_ticks {
        tick_mark(&mut out, tick, axis_ref);
    }

    // 文字：标题、轴标题、刻度、数据点标签
    if let Some(title) = &layout.title {
        text(&mut out, title);
    }
    if let Some(title) = &layout.value_title {
        text(&mut out, title);
    }
    if let Some(title) = &layout.cat_title {
        text(&mut out, title);
    }
    for tick in &layout.value_ticks {
        if !tick.label.text.is_empty() {
            text(&mut out, &tick.label);
        }
    }
    for tick in &layout.cat_ticks {
        if !tick.label.text.is_empty() {
            text(&mut out, &tick.label);
        }
    }
    for label in &layout.texts {
        if !label.text.is_empty() {
            text(&mut out, label);
        }
    }

    // 图例
    for item in &layout.legend {
        legend_item(&mut out, item);
    }

    out.push_str("</svg>");
    out
}

fn line(out: &mut String, seg: &LineSeg, stroke: &str, width: f32) {
    out.push_str(&format!(
        r#"<line x1="{x1:.2}" y1="{y1:.2}" x2="{x2:.2}" y2="{y2:.2}" stroke="{stroke}" stroke-width="{width}"/>"#,
        x1 = seg.x1,
        y1 = seg.y1,
        x2 = seg.x2,
        y2 = seg.y2,
    ));
}

fn bar_path(out: &mut String, bar: &Bar) {
    if bar.rect.w <= 0.0 || bar.rect.h <= 0.0 {
        return;
    }
    out.push_str(&format!(
        r#"<rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" fill="{fill}"/>"#,
        x = bar.rect.x,
        y = bar.rect.y,
        w = bar.rect.w,
        h = bar.rect.h,
        fill = bar.color.css(),
    ));
}

fn polyline_path(out: &mut String, polyline: &Polyline) {
    let path = polyline_points(&polyline.points);
    if path.is_empty() {
        return;
    }
    out.push_str(&format!(
        r#"<path d="{path}" fill="none" stroke="{stroke}" stroke-width="{LINE_STROKE}" stroke-linejoin="round" stroke-linecap="round"/>"#,
        stroke = polyline.color.css(),
    ));
}

fn tick_mark(out: &mut String, tick: &Tick, stroke: &str) {
    line(out, &tick.mark, stroke, AXIS_STROKE);
}

fn legend_item(out: &mut String, item: &LegendItem) {
    let color = item.color.css();
    match item.kind {
        SeriesKind::Bar => out.push_str(&format!(
            r#"<rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" fill="{color}"/>"#,
            x = item.marker.x,
            y = item.marker.y,
            w = item.marker.w,
            h = item.marker.h,
        )),
        SeriesKind::Line => {
            let y = item.marker.y + item.marker.h * 0.5;
            out.push_str(&format!(
                r#"<line x1="{x1:.2}" y1="{y:.2}" x2="{x2:.2}" y2="{y:.2}" stroke="{color}" stroke-width="{LINE_STROKE}"/>"#,
                x1 = item.marker.x,
                x2 = item.marker.right(),
            ));
            out.push_str(&format!(
                r#"<circle cx="{cx:.2}" cy="{y:.2}" r="{r:.2}" fill="{color}"/>"#,
                cx = item.marker.x + item.marker.w * 0.5,
                r = 2.6,
            ));
        }
    }
    text(out, &item.label);
}

/// 一段文字。旋转的文字用 `transform`，锚点用 `text-anchor`。
fn text(out: &mut String, label: &Label) {
    let anchor = match label.anchor {
        Anchor::Start => "start",
        Anchor::Middle => "middle",
        Anchor::End => "end",
    };
    let transform = if label.rotate {
        format!(r#" transform="rotate(-90 {x:.2} {y:.2})""#, x = label.x, y = label.y)
    } else {
        String::new()
    };
    out.push_str(&format!(
        r#"<text x="{x:.2}" y="{y:.2}" font-size="{size:.2}" fill="{fill}" text-anchor="{anchor}"{transform} xml:space="preserve">{body}</text>"#,
        x = label.x,
        y = label.y,
        size = label.size,
        fill = label.color.css(),
        body = escape(&label.text),
    ));
}

/// 折线点序列 → SVG `d`（三点小数）。
fn polyline_points(points: &[(f32, f32)]) -> String {
    if points.is_empty() {
        return String::new();
    }
    let mut path = String::with_capacity(points.len() * 16);
    for (index, (x, y)) in points.iter().enumerate() {
        let verb = if index == 0 { 'M' } else { 'L' };
        path.push_str(&format!("{verb}{x:.2},{y:.2} "));
    }
    path.trim_end().to_string()
}

/// XML 转义。
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_xml() {
        assert_eq!(escape("a<b&c\"d"), "a&lt;b&amp;c&quot;d");
        assert_eq!(escape("正常文本"), "正常文本");
    }

    #[test]
    fn polyline_uses_move_then_lines() {
        assert_eq!(
            polyline_points(&[(0.0, 1.0), (2.0, 3.0)]),
            "M0.00,1.00 L2.00,3.00"
        );
        assert_eq!(polyline_points(&[]), "");
    }
}
