//! 绘制：把布局结果写成 SVG。
//!
//! 产出的是普通 SVG，交给 `diagram::rasterize_svg`（resvg）光栅化——也就是说图表与公式、
//! 其它图表共用同一条「SVG → 位图」管线，字体回退、缩放、缓存都不必重做。

use crate::theme::Theme;

use super::layout::{Anchor, Area, ChartLayout, Label, LineSeg, MarkerPoint};
use super::measure::FONT_FAMILY_CSS;
use super::model::{Marker, SeriesKind};

/// 折线线宽
const LINE_STROKE: f32 = 2.0;
/// 轴线线宽
const AXIS_STROKE: f32 = 1.0;
/// 面积图描边宽度
const AREA_STROKE: f32 = 1.6;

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

    // 网格线（画在轴与数据之下）
    for seg in &layout.grid {
        line(&mut out, seg, &theme.rule.css(), AXIS_STROKE);
    }

    // 极坐标形状（饼图扇区、雷达环与多边形）：先填充后描边，填充在数据下面
    for shape in &layout.shapes {
        shape_path(&mut out, shape);
    }

    // 面积填充（在折线之下）
    for area in &layout.areas {
        area_path(&mut out, area);
    }

    // 柱子
    for bar in &layout.bars {
        if bar.rect.w <= 0.0 || bar.rect.h <= 0.0 {
            continue;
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

    // 折线
    for line_item in &layout.lines {
        let path = polyline_path(&line_item.points);
        if path.is_empty() {
            continue;
        }
        out.push_str(&format!(
            r#"<path d="{path}" fill="none" stroke="{}" stroke-width="{LINE_STROKE}" stroke-linejoin="round" stroke-linecap="round"/>"#,
            line_item.color.css()
        ));
    }

    // 散点标记
    for marker in &layout.markers {
        marker_shape(&mut out, marker);
    }

    // 坐标轴
    line(&mut out, &layout.value_axis, &axis_color, AXIS_STROKE);
    line(&mut out, &layout.cat_axis, &axis_color, AXIS_STROKE);
    if let Some(seg) = &layout.value2_axis {
        line(&mut out, seg, &axis_color, AXIS_STROKE);
    }

    // 刻度短线
    for tick in &layout.value_ticks {
        line(&mut out, &tick.mark, &axis_color, AXIS_STROKE);
    }
    for tick in &layout.value2_ticks {
        line(&mut out, &tick.mark, &axis_color, AXIS_STROKE);
    }
    for tick in &layout.cat_ticks {
        line(&mut out, &tick.mark, &axis_color, AXIS_STROKE);
    }

    // 标注（文字 + 箭头）
    for annotation in &layout.annotations {
        if let Some(arrow) = &annotation.arrow {
            arrow_shape(&mut out, arrow, &theme.muted.css());
        }
        text(&mut out, &annotation.label);
    }

    // 文字
    if let Some(title) = &layout.title {
        text(&mut out, title);
    }
    if let Some(title) = &layout.value_title {
        text(&mut out, title);
    }
    if let Some(title) = &layout.cat_title {
        text(&mut out, title);
    }
    if let Some(title) = &layout.value2_title {
        text(&mut out, title);
    }
    for tick in &layout.value_ticks {
        text(&mut out, &tick.label);
    }
    for tick in &layout.value2_ticks {
        text(&mut out, &tick.label);
    }
    for tick in &layout.cat_ticks {
        text(&mut out, &tick.label);
    }
    for label in &layout.texts {
        text(&mut out, label);
    }

    // 图例
    for item in &layout.legend {
        match item.kind {
            SeriesKind::Line | SeriesKind::Area => out.push_str(&format!(
                r#"<line x1="{x1:.2}" y1="{y:.2}" x2="{x2:.2}" y2="{y:.2}" stroke="{color}" stroke-width="{LINE_STROKE}" stroke-linecap="round"/>"#,
                x1 = item.marker.x,
                y = item.marker.y + item.marker.h * 0.5,
                x2 = item.marker.x + item.marker.w,
                color = item.color.css(),
            )),
            SeriesKind::Bar | SeriesKind::Scatter => out.push_str(&format!(
                r#"<rect x="{x:.2}" y="{y:.2}" width="{w:.2}" height="{h:.2}" fill="{fill}"/>"#,
                x = item.marker.x,
                y = item.marker.y,
                w = item.marker.w,
                h = item.marker.h,
                fill = item.color.css(),
            )),
        }
        text(&mut out, &item.label);
    }

    out.push_str("</svg>");
    out
}

/// 一条线段。
fn line(out: &mut String, seg: &LineSeg, stroke: &str, width: f32) {
    out.push_str(&format!(
        r#"<line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{stroke}" stroke-width="{width}"/>"#,
        seg.x1, seg.y1, seg.x2, seg.y2
    ));
}

/// 面积：填充 + 同色描边（描边让上沿清晰，不靠渐变）。
fn area_path(out: &mut String, area: &Area) {
    let points = closed_polygon_points(&area.points);
    if points.is_empty() {
        return;
    }
    out.push_str(&format!(
        r#"<path d="{points}" fill="{}" fill-opacity="{:.2}" stroke="{}" stroke-width="{AREA_STROKE}" stroke-linejoin="round"/>"#,
        area.color.css(),
        super::layout::AREA_OPACITY,
        area.color.css(),
    ));
}

/// 一个填充形状：闭合点序列，可选描边。
fn shape_path(out: &mut String, shape: &super::layout::Shape) {
    let points = closed_polygon_points(&shape.points);
    if points.is_empty() {
        return;
    }
    let fill = match (shape.fill, shape.fill_opacity) {
        (Some(color), opacity) => format!(
            r#" fill="{}" fill-opacity="{:.2}""#,
            color.css(),
            opacity.clamp(0.0, 1.0)
        ),
        (None, _) => r#" fill="none""#.to_string(),
    };
    let stroke = match shape.stroke {
        Some(color) => format!(
            r#" stroke="{}" stroke-width="{:.2}" stroke-linejoin="round""#,
            color.css(),
            shape.stroke_width
        ),
        None => String::new(),
    };
    out.push_str(&format!(
        r#"<path d="{points}"{fill}{stroke}/>"#
    ));
}

/// 多边形点序列 → `M… L… Z`。
fn closed_polygon_points(points: &[(f32, f32)]) -> String {
    let mut path = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        path.push_str(&format!(
            "{}{x:.2},{y:.2} ",
            if index == 0 { "M" } else { "L" }
        ));
    }
    if path.is_empty() {
        return path;
    }
    path.push('Z');
    path
}

/// 折线路径：`M` 起笔，其余 `L`。
fn polyline_path(points: &[(f32, f32)]) -> String {
    let mut path = String::new();
    for (index, (x, y)) in points.iter().enumerate() {
        if !x.is_finite() || !y.is_finite() {
            continue;
        }
        path.push_str(&format!(
            "{}{x:.2},{y:.2} ",
            if index == 0 { "M" } else { "L" }
        ));
    }
    path.trim_end().to_string()
}

/// 散点标记形状。
fn marker_shape(out: &mut String, marker: &MarkerPoint) {
    let size = marker.size;
    let fill = marker.color.css();
    match marker.shape {
        Marker::Circle => out.push_str(&format!(
            r#"<circle cx="{:.2}" cy="{:.2}" r="{:.1}" fill="{fill}"/>"#,
            marker.x,
            marker.y,
            size * 0.55
        )),
        Marker::Square => out.push_str(&format!(
            r#"<rect x="{:.2}" y="{:.2}" width="{:.1}" height="{:.1}" fill="{fill}"/>"#,
            marker.x - size * 0.5,
            marker.y - size * 0.5,
            size,
            size
        )),
        Marker::Triangle => {
            let half = size * 0.62;
            out.push_str(&format!(
                r#"<path d="M{:.2},{:.2} L{:.2},{:.2} L{:.2},{:.2} Z" fill="{fill}"/>"#,
                marker.x,
                marker.y - half,
                marker.x - half,
                marker.y + half * 0.8,
                marker.x + half,
                marker.y + half * 0.8
            ));
        }
        Marker::Diamond => {
            let half = size * 0.62;
            out.push_str(&format!(
                r#"<path d="M{:.2},{:.2} L{:.2},{:.2} L{:.2},{:.2} L{:.2},{:.2} Z" fill="{fill}"/>"#,
                marker.x,
                marker.y - half,
                marker.x + half,
                marker.y,
                marker.x,
                marker.y + half,
                marker.x - half,
                marker.y
            ));
        }
    }
}

/// 标注箭头（带箭头尖）。
fn arrow_shape(out: &mut String, seg: &LineSeg, stroke: &str) {
    out.push_str(&format!(
        r#"<line x1="{:.2}" y1="{:.2}" x2="{:.2}" y2="{:.2}" stroke="{stroke}" stroke-width="1.2" marker-end="url(#chart-arrow)"/>"#,
        seg.x1, seg.y1, seg.x2, seg.y2
    ));
    // 箭头尖：短的两笔，避免依赖 marker 定义（resvg 支持 marker，但自绘更稳）
    let dx = seg.x2 - seg.x1;
    let dy = seg.y2 - seg.y1;
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1.0 {
        return;
    }
    let ux = dx / length;
    let uy = dy / length;
    let tip = (seg.x2, seg.y2);
    let left = (tip.0 - ux * 7.0 - uy * 3.0, tip.1 - uy * 7.0 + ux * 3.0);
    let right = (tip.0 - ux * 7.0 + uy * 3.0, tip.1 - uy * 7.0 - ux * 3.0);
    out.push_str(&format!(
        r#"<path d="M{lx:.2},{ly:.2} L{tx:.2},{ty:.2} L{rx:.2},{ry:.2}" fill="none" stroke="{stroke}" stroke-width="1.2"/>"#,
        lx = left.0,
        ly = left.1,
        tx = tip.0,
        ty = tip.1,
        rx = right.0,
        ry = right.1,
    ));
}

/// 一段文字（`y` 已是基线，不依赖 `dominant-baseline`——resvg 对它的支持容易踩坑）。
fn text(out: &mut String, label: &Label) {
    if label.text.is_empty() {
        return;
    }
    let anchor = match label.anchor {
        Anchor::Start => "start",
        Anchor::Middle => "middle",
        Anchor::End => "end",
    };
    let content = escape(&label.text);
    if label.rotate {
        out.push_str(&format!(
            r#"<text x="{x:.2}" y="{y:.2}" font-size="{size:.1}" fill="{fill}" text-anchor="{anchor}" transform="rotate(-90 {x:.2} {y:.2})">{content}</text>"#,
            x = label.x,
            y = label.y,
            size = label.size,
            fill = label.color.css(),
        ));
    } else {
        out.push_str(&format!(
            r#"<text x="{x:.2}" y="{y:.2}" font-size="{size:.1}" fill="{fill}" text-anchor="{anchor}">{content}</text>"#,
            x = label.x,
            y = label.y,
            size = label.size,
            fill = label.color.css(),
        ));
    }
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
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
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
    fn polyline_path_uses_move_then_lines() {
        assert_eq!(
            polyline_path(&[(0.0, 1.0), (2.0, 3.0)]),
            "M0.00,1.00 L2.00,3.00"
        );
        assert_eq!(polyline_path(&[]), "");
    }

    #[test]
    fn closed_polygon_is_terminated() {
        let path = closed_polygon_points(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)]);
        assert!(path.starts_with('M') && path.ends_with('Z'), "{path}");
        assert_eq!(path.matches('L').count(), 2);
    }
}
